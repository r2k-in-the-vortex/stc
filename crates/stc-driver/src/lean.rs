//! Selective Lean emission from the same analyzed input as a build.
mod block;
use crate::cli::Command;
use serde_json::json;
use stc_hir::*;
use stc_span::{FileId, SourceMap, Span};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::Path,
};

fn digest(input: &str) -> String {
    stc_got::Digest32::from_bytes(stc_got::sha256::sha256(input.as_bytes())).to_hex()
}

fn name(h: &HirCrate, id: DefId) -> String {
    let def = &h.defs[id.index()];
    let path = h.def_path(id).unwrap_or_default().join(".");
    if def.package == h.root_package {
        path
    } else {
        format!("{}.{}", h.packages[def.package.index()].name, path)
    }
    .to_ascii_uppercase()
}

fn module(name: &str) -> String {
    format!(
        "Generated.{}",
        name.split('.')
            .map(|part| {
                let safe = part
                    .bytes()
                    .map(|b| match b {
                        b'A'..=b'Z' | b'0'..=b'9' => char::from(b).to_string(),
                        _ => format!("_{b:02X}"),
                    })
                    .collect::<String>();
                format!("P_{safe}")
            })
            .collect::<Vec<_>>()
            .join(".")
    )
}

pub(crate) fn run(
    command: Command,
    roots: &[String],
    with_hir: bool,
    hir: &HirCrate,
    sources: &SourceMap,
    root: &Path,
) -> u8 {
    match execute(command, roots, with_hir, hir, sources, root) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("stc: {message}");
            1
        }
    }
}

fn execute(
    command: Command,
    roots: &[String],
    with_hir: bool,
    hir: &HirCrate,
    sources: &SourceMap,
    root: &Path,
) -> Result<(), String> {
    // As for LLVM, recovery HIR and unchecked transfers cannot be emitted.
    // Eligibility is a separate per-POU question on a well-formed project.
    hir.check_codegen_invariants()?;
    let mut functions = BTreeMap::new();
    for (index, def) in hir.defs.iter().enumerate() {
        // Synthetic standard blocks have no source declaration. They are
        // dependencies of user code, never independent selection roots.
        if def.span.start == def.span.end && matches!(def.kind, DefKind::FunctionBlock { .. }) {
            continue;
        }
        if !matches!(
            def.kind,
            DefKind::Function { .. }
                | DefKind::FunctionBlock { .. }
                | DefKind::Program { .. }
                | DefKind::Method { .. }
        ) {
            continue;
        }
        let id = DefId::new(index as u32);
        let qualified = name(hir, id);
        let output = generate(hir, id, &qualified);
        if functions
            .insert(qualified.clone(), (def.span, output))
            .is_some()
        {
            return Err(format!("ambiguous POU {qualified}"));
        }
    }
    let mut selected = BTreeSet::new();
    for root in roots {
        let key = root.to_ascii_uppercase();
        let candidates: Vec<_> = functions
            .keys()
            .filter(|n| {
                **n == key || (!key.contains('.') && n.rsplit('.').next() == Some(key.as_str()))
            })
            .collect();
        match candidates.as_slice() {
            [key] => {
                selected.insert((*key).clone());
            }
            [] => return Err(format!("unknown POU {root}")),
            _ => return Err(format!("ambiguous POU {root}, use a qualified name")),
        }
    }
    let mut included = Vec::new();
    let mut rejected = false;
    let mut eligible = BTreeSet::new();
    for (qualified, (span, _)) in &functions {
        if !roots.is_empty() && !selected.contains(qualified) {
            continue;
        }
        let src = sources.file_path(span.file).unwrap_or_default();
        match closure(&functions, qualified, sources, &eligible) {
            Err(path) => {
                if command == Command::Verify {
                    println!("{qualified} excluded  {path}");
                } else {
                    eprintln!("{qualified} excluded  {path}");
                }
                rejected |= selected.contains(qualified);
            }
            Ok(order) => {
                eligible.extend(order.iter().cloned());
                if command == Command::Verify {
                    println!("{qualified} eligible  {src}:{}..{}", span.start, span.end)
                } else {
                    included.extend(order);
                }
            }
        }
    }
    let mut files = BTreeMap::new();
    let mut entries = Vec::new();
    for qualified in included {
        let (span, Ok(unit)) = &functions[&qualified] else {
            unreachable!()
        };
        let src = sources.file_path(span.file).unwrap_or_default();
        // Only reference emission needs a complete index table per root.
        let order = if with_hir && !unit.calls.is_empty() {
            closure(&functions, &qualified, sources, &BTreeSet::new())?
        } else {
            vec![qualified.clone()]
        };
        let content = unit.render(&functions, &order, with_hir);
        let module = module(&qualified);
        let path = format!("{}.lean", module.replace('.', "/"));
        entries.push(
            json!({"name":qualified,"module":module,"path":path,"sha256":digest(&content),
            "dependencies":unit.dependencies(),
            "span":{"file":src,"start":span.start,"end":span.end}}),
        );
        files.insert(path, content);
    }
    if command == Command::Verify {
        return Ok(());
    }
    if rejected {
        return Err("requested POU is ineligible".into());
    }
    if files.is_empty() {
        return Err("no eligible functions or function blocks to emit".into());
    }
    let inputs: Vec<_> = (0..sources.len())
        .map(|i| {
            let file = sources
                .file(FileId::new(i as u32))
                .expect("source map index");
            json!({"file":file.path(),"sha256":digest(file.text())})
        })
        .collect();
    let manifest = json!({
        "format": "stc-lean",
        "formatVersion": 1,
        "withHir": with_hir,
        "compiler": env!("CARGO_PKG_VERSION"),
        "semanticsVersion": CORE_DUMP_SEMANTICS_VERSION,
        "hirSha256": digest(&dump_hir(hir)),
        "inputs": inputs,
        "functions": entries,
    });
    let out = root.join("target/stc/lean");
    publish(&out, files, &manifest)
        .map_err(|error| format!("cannot publish {}: {error}", out.display()))?;
    println!("Emitted {} POU(s) to {}", entries.len(), out.display());
    Ok(())
}

// Only replace our own generated directory. Never interpret paths read from
// the old manifest as files to delete.
fn publish(
    out: &Path,
    files: BTreeMap<String, String>,
    manifest: &serde_json::Value,
) -> std::io::Result<()> {
    let dir = out.join("Generated");
    let metadata = out.join("manifest.json");
    if dir.is_symlink()
        || metadata.is_symlink()
        || ((metadata.try_exists()? || (dir.try_exists()? && fs::read_dir(&dir)?.next().is_some()))
            && fs::read_to_string(&metadata)
                .ok()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                .is_none_or(|v| v["format"] != "stc-lean" || v["formatVersion"] != 1))
    {
        return Err(std::io::Error::other(
            "refusing to replace an unmanaged Generated directory",
        ));
    }
    fs::create_dir_all(out)?;
    let stage = out.join(format!(".staging-{}", std::process::id()));
    fs::create_dir(&stage)?;
    let write = || -> std::io::Result<()> {
        for (path, content) in files {
            let file = stage.join(path);
            fs::create_dir_all(file.parent().expect("module directory"))?;
            fs::write(file, content)?;
        }
        fs::write(stage.join("manifest.json"), format!("{manifest:#}\n"))?;
        // Editors may hold a Windows directory handle without delete sharing.
        // Keep the directory and the ownership manifest throughout replacement.
        install_modules(&stage.join("Generated"), &dir)?;
        fs::rename(stage.join("manifest.json"), metadata)
    };
    let result = write();
    let _ = fs::remove_dir_all(stage);
    result
}

fn install_modules(stage: &Path, dest: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(dest)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_symlink() {
            return Err(std::io::Error::other("symlink in generated Lean tree"));
        }
        if !stage.join(entry.file_name()).try_exists()? {
            if ty.is_dir() {
                fs::remove_dir_all(entry.path())?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
    }
    for entry in fs::read_dir(stage)? {
        let entry = entry?;
        let target = dest.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            install_modules(&entry.path(), &target)?;
        } else {
            fs::rename(entry.path(), target)?;
        }
    }
    Ok(())
}

#[derive(Debug)]
struct Exclusion(Span, String, Vec<String>);
impl Exclusion {
    fn through(mut self, h: &HirCrate, id: DefId) -> Self {
        self.2.push(name(h, id));
        self
    }
}
type Check<T> = Result<T, Exclusion>;
fn exclude<T>(span: Span, reason: &str) -> Check<T> {
    Err(Exclusion(span, reason.into(), Vec::new()))
}

type Functions = BTreeMap<String, (Span, Check<Unit>)>;

struct Call {
    inlined: bool,
    target: String,
    adapter: Option<String>,
}

struct Unit {
    direct: String,
    reference: String,
    calls: Vec<Call>,
    wrapper: Option<String>,
    fb: bool,
    children: BTreeSet<String>,
}

// Use an explicit traversal stack. A long chain of acyclic functions need
// not fit on the host call stack. The first failing path explains the root.
fn closure(
    functions: &Functions,
    root: &str,
    sources: &SourceMap,
    eligible: &BTreeSet<String>,
) -> Result<Vec<String>, String> {
    let mut done = BTreeSet::new();
    let mut active = BTreeSet::new();
    let mut path = Vec::new();
    let mut stack = vec![(root, false)];
    let mut order = Vec::new();
    while let Some((key, exit)) = stack.pop() {
        if exit {
            order.push(key.to_owned());
            active.remove(key);
            path.pop();
            done.insert(key);
            continue;
        }
        if done.contains(key) || eligible.contains(key) {
            continue;
        }
        path.push(key);
        let Some((span, item)) = functions.get(key) else {
            return Err(format!("{}: unavailable function", path.join(" -> ")));
        };
        let failure = |pos: Span, reason: &str, nested: &[String]| {
            format!(
                "{}: {} at {}:{}..{}",
                path.iter()
                    .copied()
                    .chain(nested.iter().rev().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join(" -> "),
                reason,
                sources.file_path(pos.file).unwrap_or_default(),
                pos.start,
                pos.end
            )
        };
        if !active.insert(key) {
            return Err(failure(*span, "recursive call", &[]));
        }
        let unit = item.as_ref().map_err(|e| failure(e.0, &e.1, &e.2))?;
        stack.push((key, true));
        for child in unit.children.iter().rev() {
            stack.push((child, false));
        }
        for call in unit.calls.iter().rev().filter(|call| !call.inlined) {
            stack.push((&call.target, false));
        }
    }
    Ok(order)
}

impl Unit {
    fn dependencies(&self) -> BTreeSet<&str> {
        self.calls
            .iter()
            .filter(|c| !c.inlined)
            .map(|c| c.target.as_str())
            .chain(self.children.iter().map(String::as_str))
            .collect()
    }

    fn render(&self, functions: &Functions, order: &[String], with_hir: bool) -> String {
        let root = order.last().unwrap();
        let namespace = module(root);
        let mut text = String::new();
        for dep in self.dependencies() {
            writeln!(text, "import {}", module(dep)).unwrap();
        }
        text.push_str(&self.direct);
        if with_hir {
            text.push_str(&self.reference);
            if !self.calls.is_empty() {
                // Link a table local to this root. Imported HIR bodies take
                // their callee indices as arguments, so unrelated roots and
                // diamond-shaped imports cannot change a call's destination.
                let keys = std::iter::once(root)
                    .chain(
                        order[..order.len() - 1]
                            .iter()
                            .filter(|k| !functions[*k].1.as_ref().unwrap().fb),
                    )
                    .collect::<Vec<_>>();
                let indices: BTreeMap<_, _> = keys
                    .iter()
                    .enumerate()
                    .skip(usize::from(self.fb))
                    .map(|(i, k)| (*k, i - usize::from(self.fb)))
                    .collect();
                let mut helpers = Vec::new();
                let mut adapters = Vec::new();
                for key in &keys {
                    let unit = functions[*key].1.as_ref().unwrap();
                    let prefix = if *key == root {
                        String::new()
                    } else {
                        format!("{}.", module(key))
                    };
                    let mut body = format!(
                        "{prefix}{}",
                        if unit.calls.is_empty() {
                            "hir"
                        } else {
                            "hirAt"
                        }
                    );
                    for (i, call) in unit.calls.iter().enumerate() {
                        let target = indices[&call.target];
                        let idx = if call.adapter.is_some() {
                            adapters.push(format!("{prefix}adapter{i} {target}"));
                            indices.len() + adapters.len() - 1
                        } else {
                            target
                        };
                        write!(body, " {idx}").unwrap();
                    }
                    if *key == root {
                        let ty = if self.fb { "Program" } else { "Function" };
                        writeln!(text, "\ndef hir : Stc.Hir.{ty} := {body}").unwrap();
                    } else {
                        helpers.push(body);
                    }
                }
                helpers.extend(adapters);
                writeln!(
                    text,
                    "\ndef helpers : List Stc.Hir.Function := [{}]",
                    helpers.join(", ")
                )
                .unwrap();
            }
            if let Some(arg) = &self.wrapper {
                let run = if self.calls.is_empty() {
                    "runDInt hir"
                } else {
                    "runComposed hir helpers"
                };
                writeln!(text, "\ndef core ({arg} : Int) : Option (Except Stc.Application.Trap Int) := Stc.Application.{run} {arg}").unwrap();
            }
        }
        writeln!(text, "\nend {namespace}").unwrap();
        text
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Scalar {
    Bool,
    Int(u8, bool),
    Bits(u8),
}
impl Scalar {
    const DINT: Self = Self::Int(32, true);
    fn lean(self) -> &'static str {
        if self == Self::Bool { "Bool" } else { "Int" }
    }
    fn core(self) -> String {
        match self {
            Self::Bool => ".bool".into(),
            Self::Int(w, s) => format!(".int {w} {s}"),
            Self::Bits(w) => format!(".bits {w}"),
        }
    }
    fn operation(self, method: &str) -> String {
        if self == Self::DINT {
            format!("Stc.Application.{method}")
        } else {
            format!("(Stc.Hir.Ty{}).layout.{method}", self.core())
        }
    }
    fn zero(self) -> &'static str {
        if self == Self::Bool { "false" } else { "0" }
    }

    // Both expression casts and resolved call outputs must convert the
    // value in the direct step and change its type in the scalar HIR.
    fn cast(self, to: Self, kind: CastKind, (v, c): Pair, span: Span) -> Check<Pair> {
        match (self, to, kind) {
            (Self::Int(..), Self::Int(..), _) => (),
            (Self::Bits(_), Self::Bits(_), CastKind::Implicit) => (),
            _ => return exclude(span, "unsupported scalar conversion"),
        }
        let kind = match kind {
            CastKind::Implicit => "implicit",
            CastKind::Explicit => "explicit",
        };
        Ok((
            format!(
                "(← Stc.Application.cast ({}) ({}) {v})",
                self.core(),
                to.core()
            ),
            format!(".cast ({c}) ({}) .{kind} s", to.core()),
        ))
    }
}
fn scalar(h: &HirCrate, id: TyId, span: Span) -> Check<Scalar> {
    match *h.types.get(id) {
        Ty::Bool => Ok(Scalar::Bool),
        Ty::Int(IntTy {
            width: w @ (8 | 16 | 32 | 64),
            signed,
        }) => Ok(Scalar::Int(w, signed)),
        Ty::BitString(w @ (8 | 16 | 32 | 64)) => Ok(Scalar::Bits(w)),
        _ => exclude(span, &format!("unsupported type {}", h.type_name(id))),
    }
}

// Lean quotation preserves ST identifiers even when they are Lean keywords.
// A trailing prime cannot occur in an ST identifier. Avoid shadowing names
// used by emitted expressions, types and the optional interpreter wrapper.
fn binder(name: &str) -> String {
    let suffix = match name {
        "Stc" | "Int" | "Bool" | "decide" | "pure" | "true" | "false" | "hir" | "Except"
        | "Option" | "Generated" | "helpers" => "'",
        _ => "",
    };
    format!("«{name}{suffix}»")
}

fn generate(h: &HirCrate, id: DefId, qualified: &str) -> Check<Unit> {
    let def = &h.defs[id.index()];
    if matches!(def.kind, DefKind::FunctionBlock { .. }) {
        return block::generate_fb(h, id, qualified);
    }
    let DefKind::Function {
        result: Some(result),
        params,
        body: Some(body),
    } = &def.kind
    else {
        return exclude(
            def.span,
            "expected a function with a result and body or an ordinary function block",
        );
    };
    let body = &h.bodies[body.index()];
    let output = binder(h.interner.text(def.name.expect("named function")));
    let mut ctx = Context {
        h,
        body,
        params,
        output: &output,
        calls: Vec::new(),
        slots: None,
        children: &[],
        remaining_calls: 0,
    };
    let result = scalar(h, *result, def.span)?;
    let namespace = module(qualified);
    let mut direct = format!("import Stc.Application\n\nnamespace {namespace}\n\ndef run");
    let mut core_params = Vec::new();
    let mut bindings = String::new();
    for p in params {
        let p = h.param(*p);
        if p.direction != ArgDirection::Input || p.default.is_some() {
            return exclude(p.span, "only required VAR_INPUT parameters are supported");
        }
        let ty = scalar(h, p.ty, p.span)?;
        let arg = binder(h.interner.text(p.name));
        write!(direct, " ({arg} : {})", ty.lean()).unwrap();
        if ty == Scalar::DINT {
            writeln!(bindings, "  let {arg} ← Stc.Application.input {arg}").unwrap();
        } else if ty != Scalar::Bool {
            writeln!(
                bindings,
                "  let {arg} ← Stc.Application.checkInput ({}) {arg}",
                ty.core()
            )
            .unwrap();
        }
        core_params.push(format!(
            "⟨{:?}, {}, s⟩",
            h.interner.text(p.name).to_ascii_uppercase(),
            ty.core()
        ));
    }
    writeln!(
        direct,
        " : Except Stc.Application.Trap {} := do\n{bindings}  let mut {output} : {} := {}",
        result.lean(),
        result.lean(),
        result.zero()
    )
    .unwrap();
    let mut locals = Vec::new();
    for l in &body.locals {
        let l = h.local(*l);
        let local = binder(h.interner.text(l.name));
        if l.external_target.is_some() || l.retain == RetainPolicy::Retain {
            return exclude(l.span, "external or retained local");
        }
        let ty = scalar(h, l.ty, l.span)?;
        writeln!(direct, "  let mut {local} : {} := {}", ty.lean(), ty.zero()).unwrap();
    }
    for l in &body.locals {
        let l = h.local(*l);
        let local = binder(h.interner.text(l.name));
        let init = if let Some(e) = l.init {
            let (d, c) = ctx.expr(e, 0)?;
            writeln!(direct, "  {local} := {d}").unwrap();
            format!("some ({c})")
        } else {
            "none".into()
        };
        locals.push(format!(
            "⟨{:?}, {}, {init}, s⟩",
            h.interner.text(l.name).to_ascii_uppercase(),
            scalar(h, l.ty, l.span)?.core()
        ));
    }
    let (stmts, core) = ctx.block(&body.stmts, 1)?;
    writeln!(direct, "{stmts}  return {output}").unwrap();
    let calls = ctx.calls;
    let mut reference = "\n-- Optional compiler verification. Application proofs use run.\ndef s : Stc.Syntax.Span := ⟨⟨0⟩, 0, 0⟩\n".to_owned();
    for (i, call) in calls.iter().enumerate() {
        if let Some(body) = &call.adapter {
            writeln!(
                reference,
                "\ndef adapter{i} (target : Nat) : Stc.Hir.Function :=\n  {body}"
            )
            .unwrap();
        }
    }
    let decl = if calls.is_empty() {
        "hir".into()
    } else {
        let names = (0..calls.len())
            .map(|i| format!("idx{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        format!("hirAt ({names} : Nat)")
    };
    writeln!(reference, "\ndef {decl} : Stc.Hir.Function :=\n  ⟨{qualified:?}, some ({}), [{}], [{}],\n    {core}, s⟩", result.core(), core_params.join(", "), locals.join(", ")).unwrap();
    let wrapper = if result == Scalar::DINT
        && params.len() == 1
        && scalar(h, h.param(params[0]).ty, def.span)? == Scalar::DINT
    {
        Some(binder(h.interner.text(h.param(params[0]).name)))
    } else {
        None
    };
    Ok(Unit {
        direct,
        reference,
        calls,
        wrapper,
        fb: false,
        children: BTreeSet::new(),
    })
}

struct Context<'a> {
    h: &'a HirCrate,
    body: &'a Body,
    params: &'a [ParamId],
    output: &'a str,
    slots: Option<&'a [block::Slot]>,
    children: &'a [block::Child],
    remaining_calls: usize,
    calls: Vec<Call>,
}

type Pair = (String, String);
impl Context<'_> {
    fn scalar(&self, ty: TyId, span: Span) -> Check<Scalar> {
        if self.slots.is_some() {
            block::scalar_base(self.h, ty, span)
        } else {
            scalar(self.h, ty, span)
        }
    }
    fn place(&self, id: ExprId) -> Check<Pair> {
        let e = self.h.expr(id);
        let ExprKindHir::Place(p) = &e.kind else {
            return exclude(e.span, "expected scalar variable");
        };
        if let Some(slots) = self.slots {
            return block::place(self.h, slots, id);
        }
        match p {
            PlaceHir::Param(p) => {
                if let Some(i) = self.params.iter().position(|x| x == p) {
                    return Ok((
                        binder(self.h.interner.text(self.h.param(*p).name)),
                        format!(".param {i}"),
                    ));
                }
            }
            PlaceHir::Local(l) => {
                if let Some(i) = self.body.locals.iter().position(|x| x == l) {
                    return Ok((
                        binder(self.h.interner.text(self.h.local(*l).name)),
                        format!(".local {i}"),
                    ));
                }
            }
            PlaceHir::Result(owner) if *owner == self.body.owner => {
                return Ok((self.output.into(), ".result".into()));
            }
            _ => {}
        }
        exclude(e.span, "nonlocal or indirect variable access")
    }

    fn expr(&mut self, id: ExprId, depth: usize) -> Check<Pair> {
        let e = self.h.expr(id);
        if depth > 128 {
            return exclude(e.span, "expression nesting limit");
        }
        let ty = self.scalar(e.ty, e.span)?;
        if let Some(slots) = self.slots
            && let Some((_, DefKind::Enum { .. })) = block::named(self.h, e.ty)
            && (!block::declares(slots, e.ty)
                || !matches!(e.kind, ExprKindHir::Place(_) | ExprKindHir::Literal(_)))
        {
            return exclude(e.span, "unsupported enumeration expression");
        }
        match &e.kind {
            ExprKindHir::Literal(l) => {
                let (d, n) = match l.value {
                    ConstValue::Bool(b) => (b.to_string(), i128::from(b)),
                    ConstValue::Int(n) => (format!("({n} : Int)"), n),
                    ConstValue::Enum { def, value } if self.slots.is_some() => {
                        (block::enum_literal(self.h, def, value, e.span)?, value)
                    }
                    _ => return exclude(e.span, "unsupported literal"),
                };
                Ok((d, format!(".literal ⟨{}, {n}⟩ s", ty.core())))
            }
            ExprKindHir::Place(PlaceHir::Global(g)) => {
                let DefKind::Global {
                    constant: true,
                    init: Some(init),
                    at: None,
                    io: None,
                    ..
                } = self.h.defs[g.index()].kind
                else {
                    return exclude(e.span, "nonlocal or indirect variable access");
                };
                if !matches!(self.h.expr(init).kind, ExprKindHir::Literal(_)) {
                    return exclude(e.span, "unresolved global constant");
                }
                self.expr(init, depth + 1)
            }
            ExprKindHir::Place(_) => {
                let (d, c) = self.place(id)?;
                Ok((d, format!(".var ({c}) s")))
            }
            ExprKindHir::Unary { op, operand } => {
                let (v, c) = self.expr(*operand, depth + 1)?;
                let (d, op) = match op {
                    UnOp::Plus => (v, "pos"),
                    UnOp::Neg => (format!("(← {} {v})", ty.operation("neg")), "neg"),
                    UnOp::Not if ty != Scalar::Bool => {
                        (format!("(Stc.Sem.bitNotVal ({}) {v})", ty.core()), "not")
                    }
                    UnOp::Not => (format!("(!{v})"), "not"),
                };
                Ok((d, format!(".unary .{op} ({c}) s")))
            }
            ExprKindHir::Binary { op, lhs, rhs } => {
                let (a, ac) = self.expr(*lhs, depth + 1)?;
                let (b, bc) = self.expr(*rhs, depth + 1)?;
                let (a, b) = if self.slots.is_some()
                    && matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
                {
                    (
                        block::tag(self.h, self.h.expr(*lhs).ty, &a),
                        block::tag(self.h, self.h.expr(*rhs).ty, &b),
                    )
                } else {
                    (a, b)
                };
                let (d, op) = binary(*op, ty, a, b, e.span)?;
                Ok((d, format!(".binary .{op} ({ac}) ({bc}) s")))
            }
            ExprKindHir::Cast { operand, kind, .. } => self.convert(*operand, ty, *kind, depth),
            ExprKindHir::Call { callee, args } => {
                if let CalleeHir::Conversion { .. } = callee
                    && let [arg] = args.as_slice()
                    && let Some(value) = arg.value
                {
                    return self.convert(value, ty, CastKind::Explicit, depth);
                }
                self.call(callee, args, ty, e.span, depth)
            }
            _ => exclude(e.span, "unsupported expression or conversion"),
        }
    }

    fn convert(
        &mut self,
        operand: ExprId,
        to: Scalar,
        kind: CastKind,
        depth: usize,
    ) -> Check<Pair> {
        let e = self.h.expr(operand);
        let src = self.scalar(e.ty, e.span)?;
        let (v, c) = self.expr(operand, depth + 1)?;
        let v = block::tag(self.h, e.ty, &v);
        src.cast(to, kind, (v, c), e.span)
    }

    fn call(
        &mut self,
        callee: &CalleeHir,
        args: &[ArgHir],
        result: Scalar,
        span: Span,
        depth: usize,
    ) -> Check<Pair> {
        let mut actuals = Vec::new();
        let mut core = Vec::new();
        for (arg, value) in ArgHir::inputs(args) {
            if arg.negated || arg.target.is_some() || arg.field.is_some() {
                return exclude(arg.span, "only input bindings are supported");
            }
            if let Some((_, DefKind::Enum { .. })) = block::named(self.h, self.h.expr(value).ty) {
                return exclude(arg.span, "enumeration argument to scalar helper");
            }
            let (v, c) = self.expr(value, depth + 1)?;
            actuals.push((v, self.scalar(self.h.expr(value).ty, arg.span)?));
            core.push(c);
        }
        if actuals.len() != args.len() {
            return exclude(span, "all arguments must be supplied inputs");
        }
        let core = core.join(", ");
        match callee {
            CalleeHir::StdFunction(id) => {
                let kind = self.h.std_fns[id.index()].kind;
                let op = match (kind, args.len()) {
                    (StdFnKind::Abs, 1) => "abs",
                    (StdFnKind::Min, 2) => "min",
                    (StdFnKind::Max, 2) => "max",
                    (StdFnKind::Limit, 3) => "limit",
                    (StdFnKind::Sel, 3) => "sel",
                    (StdFnKind::Mux, 2..) => "mux",
                    _ => return exclude(span, "unsupported standard function or arity"),
                };
                let values = actuals
                    .into_iter()
                    .map(|(v, t)| {
                        if t == Scalar::Bool {
                            format!("(Stc.Sem.Value.boolValue {v})")
                        } else {
                            format!("⟨{}, {v}⟩", t.core())
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let value = format!("(← Stc.Application.standard .{op} [{values}])");
                let value = if result == Scalar::Bool {
                    format!("({value} != 0)")
                } else {
                    value
                };
                Ok((value, format!(".call (.std .{op} s) [{core}] s")))
            }
            CalleeHir::Function(id) => {
                let DefKind::Function { params, .. } = &self.h.defs[id.index()].kind else {
                    return exclude(span, "unknown function");
                };
                let mut order = Vec::new();
                for p in params {
                    let Some(i) = args.iter().position(|arg| arg.formal == Some(*p)) else {
                        return exclude(span, "omitted or default argument");
                    };
                    order.push(i);
                }
                if args.len() != order.len() {
                    return exclude(span, "unexpected function argument");
                }
                let target = name(self.h, *id);
                let idx = self.calls.len();
                let run = format!("{}.run", module(&target));
                // Call expressions are evaluated in source order, not formal
                // order. Use the same forwarding pattern as the core dump.
                let (direct, adapter) = if order.is_sorted() {
                    let mut call = run;
                    for (v, _) in actuals {
                        write!(call, " {v}").unwrap();
                    }
                    (format!("(← {call})"), None)
                } else {
                    let mut bindings = String::new();
                    let mut inputs = Vec::new();
                    for (i, (v, t)) in actuals.iter().enumerate() {
                        write!(bindings, "let a{i}' := {v}; ").unwrap();
                        inputs.push(format!("⟨\"ARG{i}\", {}, s⟩", t.core()));
                    }
                    let mut call = run;
                    let mut refs = Vec::new();
                    for i in order {
                        write!(call, " a{i}'").unwrap();
                        refs.push(format!(".var (.param {i}) s"));
                    }
                    let body = format!(
                        "⟨\"__ARGS_{idx}\", some ({}), [{}], [], [.assign ⟨.result, s⟩ (.call (.function target s) [{}] s) s], s⟩",
                        result.core(),
                        inputs.join(", "),
                        refs.join(", ")
                    );
                    (format!("(← do {bindings}{call})"), Some(body))
                };
                self.calls.push(Call {
                    target,
                    adapter,
                    inlined: false,
                });
                Ok((direct, format!(".call (.function idx{idx} s) [{core}] s")))
            }
            _ => exclude(span, "unsupported call target"),
        }
    }

    fn block(&mut self, ids: &[StmtId], level: usize) -> Check<Pair> {
        let (direct, core) = self.statements(ids, level)?;
        Ok((direct, format!("[{}]", core.join(", "))))
    }
    fn statements(&mut self, ids: &[StmtId], level: usize) -> Check<(String, Vec<String>)> {
        let mut direct = String::new();
        let mut core = Vec::new();
        let indent = "  ".repeat(level);
        for id in ids {
            let stmt = self.h.stmt(*id);
            if level > 64 {
                return exclude(stmt.span, "statement nesting limit");
            }
            match &stmt.kind {
                StmtKindHir::Assign { place, value } => {
                    if matches!(
                        self.h.expr(*place).kind,
                        ExprKindHir::Place(PlaceHir::Param(_))
                    ) {
                        return exclude(stmt.span, "assignment to parameter");
                    }
                    if let Some(slots) = self.slots {
                        block::assign(
                            self,
                            slots,
                            *place,
                            *value,
                            &indent,
                            &mut direct,
                            &mut core,
                        )?;
                        continue;
                    }
                    let (dest, key) = self.place(*place)?;
                    let (d, c) = self.expr(*value, 0)?;
                    writeln!(direct, "{indent}{dest} := {d}").unwrap();
                    core.push(format!(".assign ⟨{key}, s⟩ ({c}) s"));
                }
                StmtKindHir::If { arms, else_body } => {
                    let mut cases = Vec::new();
                    for (i, (cond, body)) in arms.iter().enumerate() {
                        let (d, c) = self.expr(*cond, 0)?;
                        let (ds, cs) = self.block(body, level + 1)?;
                        let prefix = if i == 0 { "" } else { "else " };
                        writeln!(direct, "{indent}{prefix}if {d} then").unwrap();
                        direct.push_str(&ds);
                        cases.push(format!(".mk ({c}) {cs} s"));
                    }
                    let (ds, cs) = self.block(else_body, level + 1)?;
                    if !else_body.is_empty() {
                        writeln!(direct, "{indent}else").unwrap();
                        direct.push_str(&ds);
                    }
                    core.push(format!(".ifThenElse [{}] {cs} s", cases.join(", ")));
                }
                StmtKindHir::Case {
                    selector,
                    arms,
                    else_body,
                } => {
                    let (d, c) = self.case_stmt(*selector, arms, else_body, level)?;
                    direct.push_str(&d);
                    core.push(c);
                }
                StmtKindHir::Call { call } if self.slots.is_some() => {
                    self.invoke(*call, &indent, &mut direct, &mut core)?;
                }
                StmtKindHir::Empty => core.push(".empty s".into()),
                _ => return exclude(stmt.span, "unsupported statement"),
            }
        }
        if direct.is_empty() {
            writeln!(direct, "{indent}pure ()").unwrap();
        }
        Ok((direct, core))
    }
}

fn binary(
    op: BinOp,
    ty: Scalar,
    a: String,
    b: String,
    span: Span,
) -> Check<(String, &'static str)> {
    if let Some(decisive) = op.short_circuit(ty == Scalar::Bool) {
        // Keep RHS binds inside a new do block so Lean cannot hoist a trap.
        return Ok(if decisive {
            (
                format!("(← if {a} then pure true else (do return {b}))"),
                "or",
            )
        } else {
            (
                format!("(← if {a} then (do return {b}) else pure false)"),
                "and",
            )
        });
    }
    if let Some(kind) = op.checked_int() {
        let method = match kind {
            CheckedInt::Add => "add",
            CheckedInt::Sub => "sub",
            CheckedInt::Mul => "mul",
            CheckedInt::Div => "div",
            CheckedInt::Mod => "mod",
        };
        return Ok((format!("(← {} {a} {b})", ty.operation(method)), method));
    }
    if let Scalar::Bits(_) = ty {
        let (method, op) = match op {
            BinOp::And => ("bitAndVal", "and"),
            BinOp::Or => ("bitOrVal", "or"),
            BinOp::Xor => ("bitXorVal", "xor"),
            _ => return exclude(span, "unsupported bit string operation"),
        };
        return Ok((format!("(Stc.Sem.{method} ({}) {a} {b})", ty.core()), op));
    }
    let (sign, op) = match op {
        BinOp::Eq => ("=", "eq"),
        BinOp::Ne => ("≠", "ne"),
        BinOp::Lt => ("<", "lt"),
        BinOp::Le => ("≤", "le"),
        BinOp::Gt => (">", "gt"),
        BinOp::Ge => ("≥", "ge"),
        BinOp::Xor => return Ok((format!("({a} ^^ {b})"), "xor")),
        _ => return exclude(span, "unsupported scalar operation"),
    };
    Ok((format!("(decide ({a} {sign} {b}))"), op))
}
