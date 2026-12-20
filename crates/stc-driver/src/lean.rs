//! Selective Lean emission from the same analyzed input as a build.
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
        let output = generate(hir, id, &qualified, with_hir);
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
    let mut files = BTreeMap::new();
    let mut entries = Vec::new();
    let mut rejected = false;
    for (qualified, (span, result)) in functions {
        let requested = selected.contains(&qualified);
        let src = sources.file_path(span.file).unwrap_or_default();
        match result {
            Err(error) => {
                let path = exclusion_path(hir, &qualified, error, sources);
                if command == Command::Verify {
                    println!("{qualified} excluded  {path}");
                } else if requested || roots.is_empty() {
                    eprintln!("{qualified} excluded  {path}");
                }
                rejected |= requested;
            }
            Ok(_) if command == Command::Verify => {
                println!("{qualified} eligible  {src}:{}..{}", span.start, span.end)
            }
            Ok(content) if requested || roots.is_empty() => {
                let module = module(&qualified);
                let path = format!("{}.lean", module.replace('.', "/"));
                entries.push(
                    json!({"name":qualified,"module":module,"path":path,"sha256":digest(&content),
                    "span":{"file":src,"start":span.start,"end":span.end}}),
                );
                files.insert(path, content);
            }
            _ => {}
        }
    }
    if command == Command::Verify {
        return Ok(());
    }
    if rejected {
        return Err("requested POU is ineligible".into());
    }
    if files.is_empty() {
        return Err("no eligible functions to emit".into());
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
    println!("Emitted {} function(s) to {}", entries.len(), out.display());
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
struct Exclusion(Span, String, Option<DefId>);
type Check<T> = Result<T, Exclusion>;
fn exclude<T>(span: Span, reason: &str) -> Check<T> {
    Err(Exclusion(span, reason.into(), None))
}

fn exclusion_path(h: &HirCrate, start: &str, mut error: Exclusion, sources: &SourceMap) -> String {
    let mut chain = vec![start.to_owned()];
    while let Some(id) = error.2 {
        let target = name(h, id);
        if chain.contains(&target) {
            chain.push(target);
            error.1 = "recursive call".into();
            break;
        }
        chain.push(target.clone());
        match generate(h, id, &target, false) {
            Ok(_) => break,
            Err(next) => error = next,
        }
    }
    format!(
        "{}: {} at {}:{}..{}",
        chain.join(" -> "),
        error.1,
        sources.file_path(error.0.file).unwrap_or_default(),
        error.0.start,
        error.0.end
    )
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Scalar {
    Bool,
    Dint,
}
impl Scalar {
    fn lean(self) -> &'static str {
        match self {
            Self::Bool => "Bool",
            Self::Dint => "Int",
        }
    }
    fn core(self) -> &'static str {
        match self {
            Self::Bool => ".bool",
            Self::Dint => ".int 32 true",
        }
    }
    fn zero(self) -> &'static str {
        match self {
            Self::Bool => "false",
            Self::Dint => "0",
        }
    }
}
fn scalar(h: &HirCrate, id: TyId, span: Span) -> Check<Scalar> {
    match h.types.get(id) {
        Ty::Bool => Ok(Scalar::Bool),
        Ty::Int(IntTy {
            signed: true,
            width: 32,
        }) => Ok(Scalar::Dint),
        _ => exclude(span, &format!("unsupported type {}", h.type_name(id))),
    }
}

// Lean quotation preserves ST identifiers even when they are Lean keywords.
// A trailing prime cannot occur in an ST identifier. Avoid shadowing names
// used by emitted expressions, types and the optional interpreter wrapper.
fn binder(name: &str) -> String {
    let suffix = match name {
        "Stc" | "Int" | "Bool" | "decide" | "pure" | "true" | "false" | "hir" | "Except"
        | "Option" => "'",
        _ => "",
    };
    format!("«{name}{suffix}»")
}

fn generate(h: &HirCrate, id: DefId, qualified: &str, with_hir: bool) -> Check<String> {
    let def = &h.defs[id.index()];
    let DefKind::Function {
        result: Some(result),
        params,
        body: Some(body),
    } = &def.kind
    else {
        return exclude(
            def.span,
            "only leaf functions with a result and body are supported",
        );
    };
    let body = &h.bodies[body.index()];
    let output = binder(h.interner.text(def.name.expect("named function")));
    let ctx = Context {
        h,
        body,
        params,
        output: &output,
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
        if ty == Scalar::Dint {
            writeln!(bindings, "  let {arg} ← Stc.Application.input {arg}").unwrap();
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
    if !with_hir {
        return Ok(format!("{direct}\nend {namespace}\n"));
    }
    let mut text = format!(
        "{direct}\n-- Optional compiler verification. Application proofs use run.\ndef s : Stc.Syntax.Span := ⟨⟨0⟩, 0, 0⟩\n\ndef hir : Stc.Hir.Function :=\n  ⟨{qualified:?}, some ({}), [{}], [{}],\n    {core}, s⟩\n",
        result.core(),
        core_params.join(", "),
        locals.join(", ")
    );
    if result == Scalar::Dint
        && params.len() == 1
        && scalar(h, h.param(params[0]).ty, def.span)? == Scalar::Dint
    {
        let arg = binder(h.interner.text(h.param(params[0]).name));
        writeln!(text, "\ndef core ({arg} : Int) : Option (Except Stc.Application.Trap Int) := Stc.Application.runDInt hir {arg}").unwrap();
    }
    writeln!(text, "\nend {namespace}").unwrap();
    Ok(text)
}

struct Context<'a> {
    h: &'a HirCrate,
    body: &'a Body,
    params: &'a [ParamId],
    output: &'a str,
}

type Pair = (String, String);
impl Context<'_> {
    fn place(&self, id: ExprId) -> Check<Pair> {
        let e = self.h.expr(id);
        let ExprKindHir::Place(p) = &e.kind else {
            return exclude(e.span, "expected scalar variable");
        };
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

    fn expr(&self, id: ExprId, depth: usize) -> Check<Pair> {
        let e = self.h.expr(id);
        if depth > 128 {
            return exclude(e.span, "expression nesting limit");
        }
        let ty = scalar(self.h, e.ty, e.span)?;
        let next = |id| self.expr(id, depth + 1);
        match &e.kind {
            ExprKindHir::Literal(l) => {
                let (d, n) = match l.value {
                    ConstValue::Bool(b) => (b.to_string(), i128::from(b)),
                    ConstValue::Int(n) if i32::try_from(n).is_ok() => (format!("({n} : Int)"), n),
                    _ => return exclude(e.span, "unsupported literal"),
                };
                Ok((d, format!(".literal ⟨{}, {n}⟩ s", ty.core())))
            }
            ExprKindHir::Place(_) => {
                let (d, c) = self.place(id)?;
                Ok((d, format!(".var ({c}) s")))
            }
            ExprKindHir::Unary { op, operand } => {
                let (v, c) = next(*operand)?;
                let (d, op) = match op {
                    UnOp::Plus => (v, "pos"),
                    UnOp::Neg => (format!("(← Stc.Application.neg {v})"), "neg"),
                    UnOp::Not => (format!("(!{v})"), "not"),
                };
                Ok((d, format!(".unary .{op} ({c}) s")))
            }
            ExprKindHir::Binary { op, lhs, rhs } => {
                let (a, ac) = next(*lhs)?;
                let (b, bc) = next(*rhs)?;
                let (d, op) = binary(*op, ty, a, b, e.span)?;
                Ok((d, format!(".binary .{op} ({ac}) ({bc}) s")))
            }
            ExprKindHir::Call { callee, .. } => {
                let target = match callee {
                    CalleeHir::Function(id) | CalleeHir::Fb { def: id, .. } => Some(*id),
                    _ => None,
                };
                Err(Exclusion(
                    e.span,
                    "calls require a later phase".into(),
                    target,
                ))
            }
            _ => exclude(e.span, "unsupported expression or conversion"),
        }
    }

    fn block(&self, ids: &[StmtId], level: usize) -> Check<Pair> {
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
                StmtKindHir::Empty => core.push(".empty s".into()),
                _ => return exclude(stmt.span, "unsupported statement"),
            }
        }
        if direct.is_empty() {
            writeln!(direct, "{indent}pure ()").unwrap();
        }
        Ok((direct, format!("[{}]", core.join(", "))))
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
            CheckedInt::Mod => return exclude(span, "MOD is outside the scalar subset"),
        };
        return Ok((format!("(← Stc.Application.{method} {a} {b})"), method));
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
