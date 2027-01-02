//! Nested instances use the child's own direct step. Scalar HIR has no FB
//! instruction, so each instance has a disjoint interval of absolute locals
//! and each invocation expands its body against that interval.
use super::*;

pub(in crate::lean) struct Child {
    field: FieldId,
    pub(super) target: DefId,
    layout: Layout,
}

fn field_name(h: &HirCrate, id: FieldId) -> String {
    Root::Field(id).name(h)
}

fn memory(h: &HirCrate, id: FieldId) -> String {
    format!("«{}'inputs»", h.interner.text(h.field(id).name))
}

impl Child {
    pub(super) fn new(
        h: &HirCrate,
        field: FieldId,
        target: DefId,
        offset: usize,
        depth: usize,
        remaining: &mut usize,
    ) -> Check<Self> {
        let layout =
            layout(h, target, offset, depth, remaining).map_err(|err| err.through(h, target))?;
        Ok(Self {
            field,
            target,
            layout,
        })
    }

    pub(super) fn append(&self, h: &HirCrate, slots: &mut Vec<Slot>, bindings: &mut Vec<Binding>) {
        let prefix = module(&name(h, self.target));
        let var = field_name(h, self.field);
        let mem = memory(h, self.field);
        let f = h.field(self.field);
        let inputs = self
            .layout
            .bindings
            .iter()
            .filter(|b| b.section == VarSectionKind::Input)
            .map(|b| b.init.as_str())
            .collect::<Vec<_>>();
        for (name, ty, init) in [
            (var.clone(), "State", format!("{prefix}.init")),
            (mem.clone(), "Inputs", format!("⟨{}⟩", inputs.join(", "))),
        ] {
            bindings.push(Binding {
                ty: f.ty,
                name,
                init,
                section: VarSectionKind::Var,
                span: f.span,
                child_type: Some(format!("{prefix}.{ty}")),
            });
        }
        for mut s in self.layout.slots.iter().cloned() {
            s.output = match (s.section, s.root) {
                (VarSectionKind::Output, Root::Field(field)) => Some(field),
                _ => None,
            };
            let base = if s.section == VarSectionKind::Input {
                &mem
            } else {
                &var
            };
            s.path = format!("{base}.{}", s.path);
            s.root = Root::Field(self.field);
            s.nested = true;
            if s.section != VarSectionKind::Temp {
                s.section = VarSectionKind::Var;
            }
            slots.push(s);
        }
    }
}

// Each generated module declares its own named enums. Bridge the same
// resolved ST type by constructor, never by an unchecked integer cast.
fn bridge(h: &HirCrate, ty: TyId, value: String, destination: &str) -> String {
    let Some((id, DefKind::Enum { values, .. })) = named(h, ty) else {
        return value;
    };
    let mut result = format!("(match {value} with");
    for v in values {
        let ctor = ident(h.interner.text(v.name));
        write!(
            result,
            " | .{ctor} => {destination}{}.{ctor}",
            type_name(h, id)
        )
        .unwrap();
    }
    format!("{result})")
}

fn output_key(h: &HirCrate, id: ExprId) -> Check<(Root, FieldId, Option<FieldId>)> {
    let e = h.expr(id);
    let ExprKindHir::Place(PlaceHir::Field { base, field }) = e.kind else {
        return exclude(e.span, "unsupported child output");
    };
    let (root, member) = root_place(h, base)?;
    Ok(match member {
        None => (root, field, None),
        Some(output) => (root, output, Some(field)),
    })
}

pub(super) fn output_place(h: &HirCrate, slots: &[Slot], id: ExprId) -> Check<Pair> {
    let (root, output, member) = output_key(h, id)?;
    let Some(s) = slots
        .iter()
        .find(|s| s.root == root && s.output == Some(output) && s.member == member)
    else {
        return exclude(h.expr(id).span, "only child outputs are readable");
    };
    Ok((
        bridge(h, s.ty, s.path.clone(), ""),
        format!(".local {}", s.index),
    ))
}

pub(super) fn record(
    h: &HirCrate,
    slots: &[Slot],
    id: ExprId,
    destination: Option<&str>,
) -> Check<(String, Vec<usize>)> {
    let e = h.expr(id);
    let (root, output) = root_place(h, id)?;
    let DefKind::Struct { fields, .. } = named(h, e.ty)
        .ok_or_else(|| Exclusion(e.span, "expected record".into(), Vec::new()))?
        .1
    else {
        return exclude(e.span, "expected record");
    };
    let mut values = Vec::new();
    let mut indices = Vec::new();
    for field in fields {
        let Some(s) = slots.iter().find(|s| {
            s.root == root
                && s.output == output
                && s.member == Some(*field)
                && s.nested == output.is_some()
        }) else {
            return exclude(e.span, "unavailable record field");
        };
        values.push(bridge(h, s.ty, s.path.clone(), destination.unwrap_or("")));
        indices.push(s.index);
    }
    let value = if destination.is_none() && output.is_none() {
        root.name(h)
    } else {
        format!("⟨{}⟩", values.join(", "))
    };
    Ok((value, indices))
}

impl Context<'_> {
    pub(in crate::lean) fn invoke(
        &mut self,
        id: ExprId,
        indent: &str,
        d: &mut String,
        c: &mut Vec<String>,
    ) -> Check<()> {
        let h = self.h;
        let e = h.expr(id);
        let ExprKindHir::Call {
            callee: CalleeHir::Fb { instance, def },
            args,
        } = &e.kind
        else {
            return exclude(e.span, "unsupported statement");
        };
        let (Root::Field(field), None) = root_place(h, *instance)? else {
            return exclude(e.span, "indirect FB invocation");
        };
        let Some(child) = self
            .children
            .iter()
            .find(|ch| ch.field == field && ch.target == *def)
        else {
            return exclude(e.span, "unknown child instance");
        };
        let prefix = module(&name(h, *def));
        let var = field_name(h, field);
        let mem = memory(h, field);
        let slots = self.slots.unwrap();
        let leaves = &child.layout.slots;
        for arg in ArgHir::fb_inputs(args) {
            let (ArgDirection::Input, Some(fid), Some(value)) =
                (arg.direction, arg.field, arg.value)
            else {
                return exclude(arg.span, "unsupported child input");
            };
            let ty = h.field(fid).ty;
            let key = field_name(h, fid);
            let mut dest = leaves.iter().filter(|s| s.root == Root::Field(fid));
            let namespace = format!("{prefix}.");
            if matches!(named(h, ty), Some((_, DefKind::Struct { .. }))) {
                let (v, src) = record(h, slots, value, Some(&namespace))?;
                writeln!(d, "{indent}{mem} := {{ {mem} with {key} := {v} }}").unwrap();
                for (s, j) in dest.zip(src) {
                    c.push(format!(
                        ".assign ⟨.local {}, s⟩ (.var (.local {j}) s) s",
                        s.index
                    ));
                }
            } else {
                let (v, rhs) = self.expr(value, 0)?;
                let v = bridge(h, ty, v, &namespace);
                writeln!(d, "{indent}{mem} := {{ {mem} with {key} := {v} }}").unwrap();
                let index = dest.next().unwrap().index;
                let local = format!(".local {index}");
                c.push(format!(".assign ⟨{local}, s⟩ ({rhs}) s"));
                check_range(
                    h,
                    ty,
                    arg.span,
                    (&format!("{mem}.{key}"), &local),
                    indent,
                    d,
                    c,
                )?;
            }
        }
        writeln!(d, "{indent}{var} ← {prefix}.step {var} {mem}").unwrap();
        if self.remaining_calls == 0 {
            return exclude(e.span, "FB invocation expansion limit");
        }
        let body = &h.bodies[child.layout.body.index()];
        let mut nested = Context {
            h,
            body,
            params: &[],
            output: "",
            slots: Some(leaves),
            children: &child.layout.children,
            remaining_calls: self.remaining_calls - 1,
            calls: std::mem::take(&mut self.calls),
        };
        let first = nested.calls.len();
        let (_, core) = nested
            .statements(&body.stmts, 1)
            .map_err(|err| err.through(h, *def))?;
        // Child helpers participate in the flat reference table, but the
        // direct dependency edge is to the child, not its transitive callees.
        self.remaining_calls = nested.remaining_calls;
        self.calls = nested.calls;
        for call in &mut self.calls[first..] {
            call.inlined = true;
        }
        c.extend(core);
        // At entry each child's temporaries already have their defaults.
        // Restore them after each successful invocation for repeated calls.
        for s in leaves
            .iter()
            .filter(|s| !s.nested && s.section == VarSectionKind::Temp)
        {
            c.push(format!(
                ".assign ⟨.local {}, s⟩ (.literal ⟨{}, {}⟩ s) s",
                s.index,
                s.scalar.core(),
                s.value
            ));
        }
        let mut targets = Vec::new();
        for arg in ArgHir::fb_outputs(args) {
            let Some(target) = arg.target else { continue };
            let (root, None) = root_place(h, target)? else {
                return exclude(arg.span, "simple scalar output target required");
            };
            if targets.contains(&root) {
                return exclude(arg.span, "aliased output targets");
            }
            targets.push(root);
            let Some(t) = slots.iter().find(|s| {
                s.root == root
                    && !s.nested
                    && s.member.is_none()
                    && s.section != VarSectionKind::Input
            }) else {
                return exclude(arg.span, "unsupported output target");
            };
            let Some(s) = leaves.iter().find(|s| {
                s.section == VarSectionKind::Output
                    && s.member.is_none()
                    && Some(s.root) == arg.field.map(Root::Field)
            }) else {
                return exclude(arg.span, "scalar output required");
            };
            // Output bindings retain a writable place rather than a Cast
            // expression. Use the same formal-to-actual plan as commit_output.
            let Some(transfer) = h.output_transfer(arg) else {
                return exclude(arg.span, "invalid output transfer");
            };
            if (transfer.src, transfer.dst) != (s.ty, t.ty) {
                return exclude(arg.span, "output transfer disagrees with storage");
            }
            let mut v = bridge(h, s.ty, format!("{var}.{}", s.path), "");
            let mut rhs = format!(".var (.local {}) s", s.index);
            if s.scalar != t.scalar {
                (v, rhs) = s
                    .scalar
                    .cast(t.scalar, CastKind::Implicit, (v, rhs), arg.span)?;
            }
            if arg.negated {
                v = format!("(!{v})");
                rhs = format!(".unary .not ({rhs}) s");
            }
            let local = format!(".local {}", t.index);
            writeln!(d, "{indent}{} := {v}", t.path).unwrap();
            c.push(format!(".assign ⟨{local}, s⟩ ({rhs}) s"));
            check_range(h, t.ty, arg.span, (&t.path, &local), indent, d, c)?;
        }
        Ok(())
    }
}
