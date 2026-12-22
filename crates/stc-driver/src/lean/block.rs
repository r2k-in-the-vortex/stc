//! Single-call function blocks. A slot is a scalar leaf of the state,
//! inputs or temporaries. The direct model uses records, the reference
//! program uses local indices in the same explicit layout.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Root {
    Field(FieldId),
    Temp(LocalId),
}
impl Root {
    fn name(self, h: &HirCrate) -> String {
        let sym = match self {
            Self::Field(f) => h.field(f).name,
            Self::Temp(l) => h.local(l).name,
        };
        ident(h.interner.text(sym))
    }
}

// Avoid generated Lean record projections, enum functions and inductive
// recursors without changing the spelling of ordinary application names.
fn ident(name: &str) -> String {
    match name {
        "tag" | "mk" | "rec" | "recOn" | "casesOn" | "below" | "brecOn" | "noConfusion"
        | "noConfusionType" | "ctorIdx" | "sizeOf" | "toCtorIdx" => format!("«{name}'»"),
        _ => binder(name),
    }
}

#[derive(Clone)]
pub(super) struct Slot {
    index: usize,
    nested: bool,
    output: Option<FieldId>,
    root: Root,
    member: Option<FieldId>,
    path: String,
    ty: TyId,
    scalar: Scalar,
    value: i128,
    section: VarSectionKind,
    span: Span,
}

pub(super) fn named(h: &HirCrate, ty: TyId) -> Option<(DefId, &DefKind)> {
    match h.types.get(ty) {
        Ty::Named(id) => Some((*id, &h.defs[id.index()].kind)),
        _ => None,
    }
}
pub(super) fn scalar_base(h: &HirCrate, ty: TyId, span: Span) -> Check<Scalar> {
    match named(h, ty) {
        Some((_, DefKind::Enum { base, .. } | DefKind::Subrange { base, .. })) => {
            scalar(h, *base, span)
        }
        _ => scalar(h, ty, span),
    }
}
fn type_name(h: &HirCrate, id: DefId) -> String {
    let name = h
        .interner
        .text(h.defs[id.index()].name.expect("named type"));
    match name {
        "State" | "Inputs" | "Outputs" | "Repr" | "DecidableEq" | "List" | "Nat" | "init"
        | "outputs" | "step" | "initial" | "encode" | "s" | "hirAt" | "some" | "none" => {
            format!("«{name}'»")
        }
        _ => binder(name),
    }
}
fn lean_type(h: &HirCrate, ty: TyId, span: Span) -> Check<String> {
    match named(h, ty) {
        Some((id, DefKind::Enum { .. } | DefKind::Struct { .. })) => Ok(type_name(h, id)),
        _ => Ok(scalar_base(h, ty, span)?.lean().into()),
    }
}
pub(super) fn declares(slots: &[Slot], ty: TyId) -> bool {
    slots.iter().any(|s| s.ty == ty)
}

pub(super) fn enum_literal(h: &HirCrate, id: DefId, n: i128, span: Span) -> Check<String> {
    if let DefKind::Enum { values, .. } = &h.defs[id.index()].kind
        && let Some(v) = values.iter().find(|v| v.value == n)
    {
        return Ok(format!(
            "{}.{}",
            type_name(h, id),
            ident(h.interner.text(v.name))
        ));
    }
    exclude(span, "value outside closed enumeration")
}

fn root_place(h: &HirCrate, id: ExprId) -> Check<(Root, Option<FieldId>)> {
    let e = h.expr(id);
    match &e.kind {
        ExprKindHir::Place(PlaceHir::Local(l)) => Ok((Root::Temp(*l), None)),
        ExprKindHir::Place(PlaceHir::Field { base, field }) => match h.expr(*base).kind {
            ExprKindHir::Place(PlaceHir::This(_)) => Ok((Root::Field(*field), None)),
            ExprKindHir::Place(PlaceHir::Field { field: f, .. }) => {
                Ok((Root::Field(f), Some(*field)))
            }
            ExprKindHir::Place(PlaceHir::Local(l)) => Ok((Root::Temp(l), Some(*field))),
            _ => exclude(e.span, "indirect FB field"),
        },
        _ => exclude(e.span, "nonlocal or indirect variable access"),
    }
}
pub(super) fn place(h: &HirCrate, slots: &[Slot], id: ExprId) -> Check<Pair> {
    let key = root_place(h, id)?;
    if let Some(slot) = slots
        .iter()
        .find(|s| !s.nested && (s.root, s.member) == key)
    {
        return Ok((slot.path.clone(), format!(".local {}", slot.index)));
    }
    composition::output_place(h, slots, id)
}

pub(super) fn tag(h: &HirCrate, ty: TyId, v: &str) -> String {
    if let Some((id, DefKind::Enum { .. })) = named(h, ty) {
        format!("({}.tag {v})", type_name(h, id))
    } else {
        v.into()
    }
}

fn literal(value: &ConstValue, span: Span) -> Check<i128> {
    match value {
        ConstValue::Bool(b) => Ok(i128::from(*b)),
        ConstValue::Int(n) | ConstValue::Enum { value: n, .. } => Ok(*n),
        _ => exclude(span, "unsupported scalar constant"),
    }
}

impl Context<'_> {
    pub(super) fn case_stmt(
        &mut self,
        selector: ExprId,
        arms: &[CaseArmHir],
        otherwise: &[StmtId],
        level: usize,
    ) -> Check<Pair> {
        let indent = "  ".repeat(level);
        let (v, c) = self.expr(selector, 0)?;
        let ty = self.h.expr(selector).ty;
        let value = if self.scalar(ty, self.h.expr(selector).span)? == Scalar::Bool {
            format!("Stc.Sem.boolPayload {v}")
        } else {
            tag(self.h, ty, &v)
        };
        let mut direct = format!("{indent}let selector' := {value}\n");
        let mut cases = Vec::new();
        for (i, arm) in arms.iter().enumerate() {
            let mut labels = Vec::new();
            let mut conditions = Vec::new();
            for label in &arm.labels {
                let n = literal(&label.lower, label.span)?;
                let upper = if let Some(upper) = &label.upper {
                    let hi = literal(upper, label.span)?;
                    if hi < n {
                        return exclude(label.span, "descending CASE range");
                    }
                    conditions.push(format!(
                        "(selector' ≥ ({n} : Int) ∧ selector' ≤ ({hi} : Int))"
                    ));
                    format!("some ({hi})")
                } else {
                    conditions.push(format!("selector' = ({n} : Int)"));
                    "none".into()
                };
                labels.push(format!("⟨{n}, {upper}, s⟩"));
            }
            let (body, code) = self.block(&arm.body, level + 1)?;
            let prefix = if i == 0 { "" } else { "else " };
            writeln!(
                direct,
                "{indent}{prefix}if decide ({}) then",
                conditions.join(" ∨ ")
            )
            .unwrap();
            direct.push_str(&body);
            cases.push(format!(".mk [{}] {code} s", labels.join(", ")));
        }
        let (d, cs) = self.block(otherwise, level + 1)?;
        if !otherwise.is_empty() {
            writeln!(direct, "{indent}else").unwrap();
            direct.push_str(&d);
        }
        Ok((direct, format!(".case ({c}) [{}] {cs} s", cases.join(", "))))
    }
}

pub(super) fn assign(
    ctx: &mut Context<'_>,
    slots: &[Slot],
    dest: ExprId,
    val: ExprId,
    indent: &str,
    d: &mut String,
    c: &mut Vec<String>,
) -> Check<()> {
    let h = ctx.h;
    let e = h.expr(dest);
    let (root, member) = root_place(h, dest)?;
    if !slots.iter().any(|s| s.root == root && !s.nested) {
        return exclude(e.span, "direct child field write");
    }
    if slots
        .iter()
        .any(|s| s.root == root && s.section == VarSectionKind::Input)
    {
        return exclude(e.span, "assignment to input");
    }
    if let Some((_, DefKind::Struct { .. })) = named(h, e.ty) {
        let (src, fields) = composition::record(h, slots, val, None)?;
        writeln!(d, "{indent}{} := {src}", root.name(h)).unwrap();
        for (s, j) in slots.iter().filter(|s| s.root == root).zip(fields) {
            c.push(format!(
                ".assign ⟨.local {}, s⟩ (.var (.local {j}) s) s",
                s.index
            ));
        }
        return Ok(());
    }
    let (name, key) = ctx.place(dest)?;
    let (v, rhs) = ctx.expr(val, 0)?;
    if let Some(member) = member {
        let var = root.name(h);
        let field = ident(h.interner.text(h.field(member).name));
        writeln!(d, "{indent}{var} := {{ {var} with {field} := {v} }}").unwrap();
    } else {
        writeln!(d, "{indent}{name} := {v}").unwrap();
    }
    c.push(format!(".assign ⟨{key}, s⟩ ({rhs}) s"));
    check_range(h, e.ty, e.span, (&name, &key), indent, d, c)
}

fn check_range(
    h: &HirCrate,
    ty: TyId,
    span: Span,
    (name, key): (&str, &str),
    indent: &str,
    d: &mut String,
    c: &mut Vec<String>,
) -> Check<()> {
    if let Some((_, DefKind::Subrange { lower, upper, .. })) = named(h, ty) {
        writeln!(
            d,
            "{indent}if {name} < ({lower} : Int) ∨ {name} > ({upper} : Int) then throw .range"
        )
        .unwrap();
        // The scalar core has no standalone trap statement. A failed
        // narrowing raises RANGE on exactly the out-of-bounds branch.
        let ty = scalar_base(h, ty, span)?.core();
        let bad = format!(
            ".binary .or (.binary .lt (.var ({key}) s) (.literal ⟨{ty}, {lower}⟩ s) s) (.binary .gt (.var ({key}) s) (.literal ⟨{ty}, {upper}⟩ s) s) s"
        );
        let trap = format!(
            ".cast (.cast (.literal ⟨.int 32 true, 256⟩ s) (.int 8 false) .explicit s) ({ty}) .explicit s"
        );
        c.push(format!(
            ".ifThenElse [.mk ({bad}) [.assign ⟨{key}, s⟩ ({trap}) s] s] [] s"
        ));
    }
    Ok(())
}

fn init_scalar(h: &HirCrate, ty: TyId, expr: Option<ExprId>, span: Span) -> Check<(String, i128)> {
    let n = match expr {
        Some(id) => match &h.expr(id).kind {
            ExprKindHir::Literal(l) => literal(&l.value, span)?,
            _ => return exclude(span, "nonconstant FB initializer"),
        },
        None => match named(h, ty) {
            Some((
                _,
                DefKind::Enum {
                    default: Some(sym),
                    values,
                    ..
                },
            )) if !values.iter().any(|v| v.name == *sym && v.value == 0) => {
                return exclude(
                    span,
                    "nonzero enumeration default is not applied by instance startup",
                );
            }
            Some((
                _,
                DefKind::Subrange {
                    default: Some(value),
                    ..
                },
            )) if *value != 0 => {
                return exclude(
                    span,
                    "nonzero subrange default is not applied by instance startup",
                );
            }
            _ => 0,
        },
    };
    let d = match named(h, ty) {
        Some((id, DefKind::Enum { .. })) => enum_literal(h, id, n, span)?,
        Some((_, DefKind::Subrange { lower, upper, .. })) if n < *lower || n > *upper => {
            return exclude(span, "default outside subrange");
        }
        _ if scalar_base(h, ty, span)? == Scalar::Bool => (n != 0).to_string(),
        _ => format!("({n} : Int)"),
    };
    Ok((d, n))
}

struct Binding {
    ty: TyId,
    name: String,
    init: String,
    section: VarSectionKind,
    span: Span,
    child_type: Option<String>,
}

fn declarations(h: &HirCrate, bindings: &[Binding], slots: &[Slot]) -> Check<String> {
    let mut result = String::new();
    let mut seen = BTreeSet::new();
    let mut names = BTreeSet::new();
    for slot in slots {
        if let Some((id, DefKind::Enum { values, .. })) = named(h, slot.ty)
            && seen.insert(id)
        {
            let name = type_name(h, id);
            if !names.insert(name.clone()) {
                return exclude(slot.span, "ambiguous type name");
            }
            writeln!(result, "inductive {name} where").unwrap();
            let mut tags = BTreeSet::new();
            for v in values {
                if !tags.insert(v.value) {
                    return exclude(v.span, "duplicate enumeration encoding");
                }
                writeln!(result, "  | {}", ident(h.interner.text(v.name))).unwrap();
            }
            writeln!(
                result,
                "  deriving Repr, DecidableEq\n\ndef {name}.tag : {name} → Int"
            )
            .unwrap();
            for v in values {
                writeln!(
                    result,
                    "  | .{} => {}",
                    ident(h.interner.text(v.name)),
                    v.value
                )
                .unwrap();
            }
            result.push('\n');
        }
    }
    for b in bindings {
        if let Some((id, DefKind::Struct { fields, .. })) = named(h, b.ty)
            && seen.insert(id)
        {
            let name = type_name(h, id);
            if !names.insert(name.clone()) {
                return exclude(b.span, "ambiguous type name");
            }
            writeln!(result, "structure {name} where").unwrap();
            for field in fields {
                let f = h.field(*field);
                writeln!(
                    result,
                    "  {} : {}",
                    ident(h.interner.text(f.name)),
                    lean_type(h, f.ty, f.span)?
                )
                .unwrap();
            }
            result.push_str("  deriving Repr, DecidableEq\n\n");
        }
    }
    for (name, sections) in [
        ("Inputs", &[VarSectionKind::Input][..]),
        ("State", &[VarSectionKind::Output, VarSectionKind::Var][..]),
        ("Outputs", &[VarSectionKind::Output][..]),
    ] {
        writeln!(result, "structure {name} where").unwrap();
        for b in bindings.iter().filter(|b| sections.contains(&b.section)) {
            let ty = match &b.child_type {
                Some(ty) => ty.clone(),
                None => lean_type(h, b.ty, b.span)?,
            };
            writeln!(result, "  {} : {}", b.name, ty).unwrap();
        }
        result.push_str("  deriving Repr, DecidableEq\n\n");
    }
    Ok(result)
}
fn state(b: &Binding) -> bool {
    matches!(b.section, VarSectionKind::Output | VarSectionKind::Var)
}
fn direct(h: &HirCrate, bindings: &[Binding], slots: &[Slot], stmts: &str) -> Check<String> {
    let mut out = declarations(h, bindings, slots)?;
    let init = bindings
        .iter()
        .filter(|b| state(b))
        .map(|b| b.init.clone())
        .collect::<Vec<_>>()
        .join(", ");
    let outputs = bindings
        .iter()
        .filter(|b| b.section == VarSectionKind::Output)
        .map(|b| format!("st.{}", b.name))
        .collect::<Vec<_>>()
        .join(", ");
    let out_arg = if outputs.is_empty() { "_" } else { "st" };
    let state_arg = if init.is_empty() { "_" } else { "st'" };
    let input_arg = if bindings.iter().any(|b| b.section == VarSectionKind::Input) {
        "i'"
    } else {
        "_"
    };
    writeln!(out, "def init : State := ⟨{init}⟩").unwrap();
    writeln!(
        out,
        "\ndef outputs ({out_arg} : State) : Outputs := ⟨{outputs}⟩"
    )
    .unwrap();
    writeln!(out, "\ndef step ({state_arg} : State) ({input_arg} : Inputs) : Except Stc.Application.Trap State := do").unwrap();
    for b in bindings {
        let rhs = match b.section {
            VarSectionKind::Input => format!("i'.{}", b.name),
            VarSectionKind::Temp => format!("({} : {})", b.init, lean_type(h, b.ty, b.span)?),
            _ => format!("st'.{}", b.name),
        };
        let mutable = if b.section == VarSectionKind::Input {
            ""
        } else {
            "mut "
        };
        writeln!(out, "  let {mutable}{} := {rhs}", b.name).unwrap();
    }
    for s in slots {
        if s.nested || s.section == VarSectionKind::Temp {
            continue;
        }
        let path = &s.path;
        match named(h, s.ty) {
            Some((_, DefKind::Enum { .. })) => continue,
            Some((_, DefKind::Subrange { lower, upper, .. })) => {
                writeln!(
                    out,
                    "  if {path} < ({lower} : Int) ∨ {path} > ({upper} : Int) then throw .range"
                )
                .unwrap();
            }
            _ if s.scalar == Scalar::Bool => (),
            _ if s.scalar == Scalar::DINT => {
                writeln!(out, "  let _ ← Stc.Application.input {path}").unwrap()
            }
            _ => writeln!(
                out,
                "  let _ ← Stc.Application.checkInput ({}) {path}",
                s.scalar.core()
            )
            .unwrap(),
        }
    }
    out.push_str(stmts);
    let values = bindings
        .iter()
        .filter(|b| state(b))
        .map(|b| b.name.clone())
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(out, "  return ⟨{values}⟩").unwrap();
    Ok(out)
}
fn reference(h: &HirCrate, slots: &[Slot], qualified: &str, core: &str, calls: &[Call]) -> String {
    let mut result = "\n-- Optional compiler verification. Slots are inputs, outputs, state and temporaries.\ndef s : Stc.Syntax.Span := ⟨⟨0⟩, 0, 0⟩\n".to_owned();
    let mut locals = Vec::new();
    let mut initial = Vec::new();
    let mut encode = Vec::new();
    for (i, s) in slots.iter().enumerate() {
        let ty = s.scalar.core();
        locals.push(format!("⟨\"V{i}\", {ty}, none, s⟩"));
        let default = format!("⟨{ty}, {}⟩", s.value);
        initial.push(default.clone());
        if s.section == VarSectionKind::Temp {
            encode.push(default);
            continue;
        }
        let base = if s.section == VarSectionKind::Input {
            "i"
        } else {
            "st"
        };
        let path = format!("{base}.{}", s.path);
        let v = if s.scalar == Scalar::Bool {
            format!("Stc.Sem.boolPayload {path}")
        } else if s.nested && matches!(named(h, s.ty), Some((_, DefKind::Enum { .. }))) {
            format!("{path}.tag")
        } else {
            tag(h, s.ty, &path)
        };
        encode.push(format!("⟨{ty}, {v}⟩"));
    }
    let state_arg = if slots
        .iter()
        .any(|s| matches!(s.section, VarSectionKind::Output | VarSectionKind::Var))
    {
        "st"
    } else {
        "_"
    };
    let input_arg = if slots.iter().any(|s| s.section == VarSectionKind::Input) {
        "i"
    } else {
        "_"
    };
    writeln!(
        result,
        "\ndef initial : List Stc.Sem.Value := [{}]",
        initial.join(", ")
    )
    .unwrap();
    writeln!(
        result,
        "\ndef encode ({state_arg} : State) ({input_arg} : Inputs) : List Stc.Sem.Value := [{}]",
        encode.join(", ")
    )
    .unwrap();
    for (i, call) in calls.iter().enumerate() {
        if let Some(body) = &call.adapter {
            writeln!(
                result,
                "\ndef adapter{i} (target : Nat) : Stc.Hir.Function :=\n  {body}"
            )
            .unwrap();
        }
    }
    let decl = if calls.is_empty() {
        result.push_str("\ndef helpers : List Stc.Hir.Function := []\n");
        "hir".into()
    } else {
        let names = (0..calls.len())
            .map(|i| format!("idx{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        format!("hirAt ({names} : Nat)")
    };
    writeln!(
        result,
        "\ndef {decl} : Stc.Hir.Program :=\n  ⟨{qualified:?}, [{}],\n    {core}, s⟩",
        locals.join(", ")
    )
    .unwrap();
    result
}
mod composition;
pub(super) use composition::Child;

struct Layout {
    slots: Vec<Slot>,
    bindings: Vec<Binding>,
    children: Vec<Child>,
    body: BodyId,
}

// Both a diamond of declarations and repeated calls can expand exponentially
// even in an acyclic graph. Bound each expansion independently per root.
const MAX_EXPANSION: usize = 16_384;

fn layout(
    h: &HirCrate,
    id: DefId,
    offset: usize,
    depth: usize,
    remaining: &mut usize,
) -> Check<Layout> {
    let def = &h.defs[id.index()];
    let DefKind::FunctionBlock {
        base: None,
        body: Some(body),
        fields,
        interfaces,
        methods,
        is_abstract: false,
        ..
    } = &def.kind
    else {
        return exclude(def.span, "inherited, abstract or missing FB body");
    };
    if !interfaces.is_empty() || !methods.is_empty() {
        return exclude(def.span, "methods and interfaces");
    }
    if depth > 32 || def.span.start == def.span.end {
        return exclude(def.span, "recursive, deeply nested or standard FB");
    }
    let body_id = *body;
    let body = &h.bodies[body.index()];
    let mut children = Vec::new();
    let mut bindings = Vec::new();
    let mut slots = Vec::new();
    let mut roots = fields.iter().map(|id| Root::Field(*id)).collect::<Vec<_>>();
    roots.sort_by_key(|r| match r {
        Root::Field(f) => match h.field(*f).section {
            VarSectionKind::Input => 0,
            VarSectionKind::Output => 1,
            _ => 2,
        },
        _ => 3,
    });
    roots.extend(body.locals.iter().map(|l| Root::Temp(*l)));
    for root in roots {
        let (ty, section, init, span) = match root {
            Root::Field(f) => {
                let field = h.field(f);
                if field.retain == RetainPolicy::Retain
                    || field.at.is_some()
                    || field.io.is_some()
                    || !matches!(
                        field.section,
                        VarSectionKind::Input | VarSectionKind::Output | VarSectionKind::Var
                    )
                {
                    return exclude(field.span, "unsupported FB storage");
                }
                (field.ty, field.section, field.init, field.span)
            }
            Root::Temp(l) => {
                let local = h.local(l);
                if !local.is_temp
                    || local.external_target.is_some()
                    || local.retain == RetainPolicy::Retain
                {
                    return exclude(local.span, "non-temporary FB local");
                }
                (local.ty, VarSectionKind::Temp, local.init, local.span)
            }
        };
        if let Some((target, DefKind::FunctionBlock { .. })) = named(h, ty) {
            let Root::Field(field) = root else {
                return exclude(span, "temporary FB instance");
            };
            if section != VarSectionKind::Var || init.is_some() {
                return exclude(
                    span,
                    "only persistent VAR instances without instance overrides",
                );
            }
            if *remaining == 0 {
                return exclude(span, "FB instance expansion limit");
            }
            *remaining -= 1;
            let child = Child::new(h, field, target, offset + slots.len(), depth + 1, remaining)?;
            child.append(h, &mut slots, &mut bindings);
            children.push(child);
            continue;
        }
        let name = root.name(h);
        let mut add = |member, path, ty, init| -> Check<String> {
            let scalar = scalar_base(h, ty, span)?;
            // Root calls supply all inputs. Nested instances retain omitted
            // inputs, so only root inputs can ignore defaults. Other slots
            // carry the instance defaults or fresh VAR_TEMP values.
            let (d, value) = if section == VarSectionKind::Input && depth == 0 {
                (String::new(), 0)
            } else {
                init_scalar(h, ty, init, span)?
            };
            slots.push(Slot {
                index: offset + slots.len(),
                nested: false,
                output: None,
                root,
                member,
                path,
                ty,
                scalar,
                value,
                section,
                span,
            });
            if section == VarSectionKind::Input
                && depth > 0
                && matches!(named(h, ty), Some((_, DefKind::Enum { .. })))
            {
                return Ok(format!("{}.{d}", module(&super::name(h, id))));
            }
            Ok(d)
        };
        let initial = if let Some((_, DefKind::Struct { fields, overlap })) = named(h, ty) {
            if *overlap || fields.is_empty() {
                return exclude(span, "overlapping or empty structure");
            }
            let initial = match init.map(|id| &h.expr(id).kind) {
                Some(ExprKindHir::StructInit { fields }) => fields.as_slice(),
                None => &[],
                _ => return exclude(span, "unsupported structure initializer"),
            };
            let mut values = Vec::new();
            for field in fields {
                let f = h.field(*field);
                let expr = initial
                    .iter()
                    .find(|(id, _)| id == field)
                    .map(|(_, expr)| *expr);
                // Match RootLeaf::fb_initializer per persistent leaf, including
                // explicit zero overrides. Plain temporaries use local storage
                // initialization, which does not inherit member defaults.
                let expr = if section != VarSectionKind::Temp {
                    expr.or(f.init)
                } else if f.init.is_some() && expr.is_none() {
                    let (_, value) = init_scalar(h, f.ty, f.init, f.span)?;
                    if value != 0 {
                        return exclude(
                            f.span,
                            "nonzero structure field default is not applied to VAR_TEMP",
                        );
                    }
                    None
                } else {
                    expr
                };
                let path = format!("{name}.{}", ident(h.interner.text(f.name)));
                values.push(add(Some(*field), path, f.ty, expr)?);
            }
            format!("⟨{}⟩", values.join(", "))
        } else {
            add(None, name.clone(), ty, init)?
        };
        bindings.push(Binding {
            child_type: None,
            ty,
            name,
            init: initial,
            section,
            span,
        });
    }
    Ok(Layout {
        slots,
        bindings,
        children,
        body: body_id,
    })
}

pub(super) fn generate_fb(h: &HirCrate, id: DefId, qualified: &str) -> Check<Unit> {
    let mut remaining = MAX_EXPANSION;
    let layout = layout(h, id, 0, 0, &mut remaining)?;
    let body = &h.bodies[layout.body.index()];
    let Layout {
        bindings,
        slots,
        children,
        ..
    } = layout;
    let mut ctx = Context {
        h,
        body,
        params: &[],
        output: "",
        calls: Vec::new(),
        slots: Some(&slots),
        children: &children,
        remaining_calls: MAX_EXPANSION,
    };
    let (stmts, core) = ctx.block(&body.stmts, 1)?;
    let direct = format!(
        "import Stc.Application\n\nnamespace {}\n\n{}",
        module(qualified),
        direct(h, &bindings, &slots, &stmts)?
    );
    let reference = reference(h, &slots, qualified, &core, &ctx.calls);
    Ok(Unit {
        direct,
        reference,
        calls: ctx.calls,
        wrapper: None,
        fb: true,
        children: children.iter().map(|c| name(h, c.target)).collect(),
    })
}
