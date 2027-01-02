//! Checked call boundaries. Bindings retain the original writable place.
//! The resolved formal and its destination uniquely determine copy-back.

use crate::{
    ArgDirection, ArgHir, CalleeHir, ConstValue, Conversion, DefId, DefKind, DirectAddress,
    DirectArea, DirectSize, ExprId, ExprKindHir, HirCrate, ParamId, PlaceHir, StmtId, StmtKindHir,
    Ty, TyId,
};
use std::collections::BTreeSet;

/// Why a storage path cannot be used as a writable alias.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteRestriction {
    /// The path passes through a constant declaration.
    Constant,
    /// The path refers to the input process image.
    Input,
}

/// Type-level plan for an output binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputTransfer {
    /// Formal storage type.
    pub src: TyId,
    /// Actual destination type.
    pub dst: TyId,
    /// Compatible for direct binding if the backend can address the place.
    pub direct: bool,
}

impl HirCrate {
    /// Resolve formal-to-actual assignment without casting the destination.
    #[must_use]
    pub fn output_transfer(&self, arg: &ArgHir) -> Option<OutputTransfer> {
        if arg.direction != ArgDirection::Output || arg.value.is_some() {
            return None;
        }
        let src = match (arg.formal, arg.field) {
            (Some(id), None) if self.param(id).direction == ArgDirection::Output => {
                self.param(id).ty
            }
            (None, Some(id)) if self.field(id).direction() == Some(ArgDirection::Output) => {
                self.field(id).ty
            }
            _ => return None,
        };
        let target = arg.target?;
        let dst = self.writable_type(target)?;
        if src == self.types.error()
            || (arg.negated && src != self.types.bool())
            || !matches!(
                self.assignability(dst, src),
                Conversion::Exact | Conversion::Implicit
            )
        {
            return None;
        }
        Some(OutputTransfer {
            src,
            dst,
            direct: src == dst && !self.individual_bit(target),
        })
    }

    /// Writable aliases preserve constraints and representation. A conformant
    /// descriptor abstracts bounds, never the element representation or rank.
    #[must_use]
    pub fn alias_compatible(&self, formal: TyId, actual: TyId) -> bool {
        formal == actual
            || matches!((self.types.get(formal), self.types.get(actual)),
            (Ty::Array(f), Ty::Array(a)) if f.conformant && f.element == a.element
                && f.bounds.len() == a.bounds.len())
    }

    fn address(&self, id: ExprId) -> Option<&DirectAddress> {
        match &self.expr(id).kind {
            ExprKindHir::Place(PlaceHir::Direct(a)) => Some(a),
            ExprKindHir::Place(PlaceHir::Global(def)) => match &self.def(*def).kind {
                DefKind::Global { at, .. } => at.as_ref(),
                _ => None,
            },
            ExprKindHir::Place(PlaceHir::Field { field, .. }) => self.field(*field).at.as_ref(),
            _ => None,
        }
    }

    fn individual_bit(&self, id: ExprId) -> bool {
        matches!(
            self.expr(id).kind,
            ExprKindHir::Place(PlaceHir::BitField { .. })
        ) || self.address(id).is_some_and(|a| {
            a.size == Some(DirectSize::Bit) || (a.size.is_none() && a.indices.len() == 2)
        })
    }

    /// Check a path of fields, including constant ancestors of the leaf.
    #[must_use]
    pub fn field_write_restriction(&self, fields: &[crate::FieldId]) -> Option<WriteRestriction> {
        fields.iter().find_map(|id| {
            let field = self.field(*id);
            if field.constant {
                Some(WriteRestriction::Constant)
            } else if field
                .at
                .as_ref()
                .is_some_and(|a| a.area == Some(DirectArea::Input))
            {
                Some(WriteRestriction::Input)
            } else {
                None
            }
        })
    }

    /// Walk projections without crossing a dereference. Rebinding a handle
    /// and writing through it affect different storage.
    #[must_use]
    pub fn write_restriction(&self, mut id: ExprId) -> Option<WriteRestriction> {
        for _ in 0..self.exprs.len() {
            if self
                .address(id)
                .is_some_and(|a| a.area == Some(DirectArea::Input))
            {
                return Some(WriteRestriction::Input);
            }
            let ExprKindHir::Place(place) = &self.expr(id).kind else {
                return None;
            };
            match place {
                PlaceHir::Global(def)
                    if matches!(self.def(*def).kind, DefKind::Global { constant: true, .. }) =>
                {
                    return Some(WriteRestriction::Constant);
                }
                PlaceHir::Field { field, .. } if self.field(*field).constant => {
                    return Some(WriteRestriction::Constant);
                }
                PlaceHir::InstanceField { fields, .. } => {
                    return self.field_write_restriction(fields);
                }
                PlaceHir::Field { base, .. }
                | PlaceHir::Index { base, .. }
                | PlaceHir::BitField { base, .. } => id = *base,
                _ => return None,
            }
        }
        None
    }

    pub(crate) fn storage_type(&self, mut id: ExprId) -> Option<TyId> {
        let ty = self.expr(id).ty;
        if ty == self.types.error() {
            return None;
        }
        for _ in 0..self.exprs.len() {
            let ExprKindHir::Place(place) = &self.expr(id).kind else {
                return None;
            };
            if self.place_type(place) != Some(self.expr(id).ty) {
                return None;
            }
            match place {
                PlaceHir::Field { base, .. }
                | PlaceHir::Index { base, .. }
                | PlaceHir::BitField { base, .. } => id = *base,
                _ => return Some(ty),
            }
        }
        None
    }

    pub(crate) fn writable_type(&self, id: ExprId) -> Option<TyId> {
        if self.write_restriction(id).is_some() {
            return None;
        }
        self.storage_type(id)
    }

    /// Verify the resolved call after all potential method bodies are known.
    ///
    /// # Errors
    /// Returns the offending argument (if present) and the broken contract.
    pub fn check_call_transfers(
        &self,
        callee: &CalleeHir,
        args: &[ArgHir],
    ) -> Result<(), (Option<usize>, &'static str)> {
        let (owner, params, fields) = match *callee {
            CalleeHir::Function(def)
            | CalleeHir::Method { def, .. }
            | CalleeHir::SuperMethod { def, .. }
            | CalleeHir::InterfaceMethod { method: def, .. } => match &self.def(def).kind {
                DefKind::Function { params, .. } | DefKind::Method { params, .. } => {
                    (def, params.as_slice(), &[][..])
                }
                _ => return Err((None, "invalid callable definition")),
            },
            CalleeHir::Fb { def, .. } => match &self.def(def).kind {
                DefKind::FunctionBlock { fields, .. } => (def, &[][..], fields.as_slice()),
                _ => return Err((None, "invalid function block")),
            },
            CalleeHir::SuperBody { .. } if !args.is_empty() => {
                return Err((None, "unexpected SUPER arguments"));
            }
            CalleeHir::SuperBody { .. }
            | CalleeHir::StdFunction(_)
            | CalleeHir::Conversion { .. } => return Ok(()),
        };
        let mut seen = BTreeSet::new();
        let mut writes = Vec::new();
        for (index, arg) in args.iter().enumerate() {
            let err = |msg| (Some(index), msg);
            let ty = match (arg.formal, arg.field) {
                (Some(p), None)
                    if params.contains(&p)
                        && self.param(p).owner == owner
                        && self.param(p).direction == arg.direction =>
                {
                    self.param(p).ty
                }
                (None, Some(f))
                    if fields.contains(&f)
                        && self.field(f).owner == owner
                        && self.field(f).direction() == Some(arg.direction) =>
                {
                    self.field(f).ty
                }
                _ => return Err(err("argument has wrong formal or direction")),
            };
            if !seen.insert((arg.formal, arg.field)) {
                return Err(err("duplicate formal binding"));
            }
            let (place, converted) = match arg.direction {
                ArgDirection::Output => {
                    let transfer = self
                        .output_transfer(arg)
                        .ok_or_else(|| err("invalid or read-only output destination"))?;
                    let converted = transfer.src != transfer.dst;
                    if converted
                        && let Some(p) = arg.formal
                        && !self.definite_output(callee, owner, p)
                    {
                        return Err(err(
                            "converted output must be assigned on every return path of every implementation",
                        ));
                    }
                    (arg.target.expect("verified output"), converted)
                }
                direction => {
                    let Some(value) = arg.value else {
                        return Err(err("missing input value"));
                    };
                    if arg.negated || arg.target.is_some() {
                        return Err(err("unexpected output binding"));
                    }
                    if direction == ArgDirection::Input {
                        self.check_value_transfer(ty, value).map_err(err)?;
                        continue;
                    }
                    if !self
                        .writable_type(value)
                        .is_some_and(|actual| self.alias_compatible(ty, actual))
                        || self.individual_bit(value)
                    {
                        return Err(err(
                            "VAR_IN_OUT requires compatible, writable, independently addressable storage",
                        ));
                    }
                    (value, false)
                }
            };
            if writes.iter().any(|&(other, converted_other)| {
                (converted || converted_other) && self.overlap(place, other)
            }) {
                return Err(err("converted output overlaps another writable argument"));
            }
            writes.push((place, converted));
        }
        if params.iter().any(|&p| {
            self.param(p).direction != ArgDirection::Output
                && self.param(p).default.is_none()
                && !seen.contains(&(Some(p), None))
        }) || fields.iter().any(|&f| {
            self.field(f).direction() == Some(ArgDirection::InOut)
                && !seen.contains(&(None, Some(f)))
        }) {
            return Err((None, "missing required argument"));
        }
        Ok(())
    }

    fn definite_output(&self, callee: &CalleeHir, def: DefId, param: ParamId) -> bool {
        let DefKind::Method { params, .. } = &self.def(def).kind else {
            return self.writes_output(def, param);
        };
        if matches!(callee, CalleeHir::SuperMethod { .. }) {
            return self.writes_output(def, param);
        }
        let Some(index) = params.iter().position(|&p| p == param) else {
            return false;
        };
        let Some(targets) = self.method_targets(callee, def) else {
            return false;
        };
        !targets.is_empty() && targets.into_iter().all(|m| {
            matches!(&self.def(m).kind, DefKind::Method{params,..} if self.writes_output(m,params[index]))
        })
    }

    /// Reachable virtual implementations, matching prototypes by signature.
    pub(crate) fn method_targets(&self, callee: &CalleeHir, def: DefId) -> Option<BTreeSet<DefId>> {
        let DefKind::Method {
            owner,
            params,
            result,
            ..
        } = &self.def(def).kind
        else {
            return None;
        };
        let signature = |p: &ParamId| (self.param(*p).direction, self.param(*p).ty);
        let mut targets = BTreeSet::new();
        // Vtables include inherited implementations. Match interface prototypes
        // by name and signature, since their slot numbers are independent.
        for (i, d) in self.defs.iter().enumerate() {
            let (DefKind::Class {
                vtable,
                is_abstract: false,
                ..
            }
            | DefKind::FunctionBlock {
                vtable,
                is_abstract: false,
                ..
            }) = &d.kind
            else {
                continue;
            };
            let class = DefId::new(u32::try_from(i).expect("definition limit"));
            let reachable = match *callee {
                CalleeHir::InterfaceMethod { interface, .. } => {
                    self.implements_interface(class, interface)
                }
                _ => {
                    // An inherited method can be invoked on a more specific
                    // receiver. Sibling overrides are unreachable in that case.
                    let root = match *callee {
                        CalleeHir::Method { receiver, .. } => {
                            match self.types.get(self.expr(receiver).ty) {
                                Ty::Named(id) => *id,
                                _ => *owner,
                            }
                        }
                        _ => *owner,
                    };
                    let mut current = Some(class);
                    for _ in 0..self.defs.len() {
                        if current == Some(root) {
                            break;
                        }
                        let Some(id) = current else { break };
                        current = self.def(id).base();
                    }
                    current == Some(root)
                }
            };
            if !reachable {
                continue;
            }
            let method = vtable.iter().copied().find(|&m| {
                self.def(m).name == self.def(def).name &&
                matches!(&self.def(m).kind, DefKind::Method{params:other,result:r,..} if result==r && params.iter().map(signature).eq(other.iter().map(signature)))
            })?;
            targets.insert(method);
        }
        Some(targets)
    }

    fn writes_output(&self, def: DefId, param: ParamId) -> bool {
        let (DefKind::Function {
            body: Some(body), ..
        }
        | DefKind::Method {
            body: Some(body), ..
        }) = self.def(def).kind
        else {
            return false;
        };
        let body = &self.bodies[body.index()];
        if body
            .locals
            .iter()
            .filter_map(|&id| self.local(id).init)
            .any(|init| self.independent(init, param).is_none())
        {
            return false;
        }
        let mut budget = self.stmts.len();
        self.writes_on_all_paths(&body.stmts, param, &mut budget) == Some(true)
    }

    // Only follow paths on which the result is still undefined. None means
    // an early exit, a read before definition, or an unproven path. A loop
    // may execute zero times and cannot establish a value after the loop.
    fn writes_on_all_paths(
        &self,
        stmts: &[StmtId],
        param: ParamId,
        budget: &mut usize,
    ) -> Option<bool> {
        for &id in stmts {
            *budget = budget.checked_sub(1)?;
            let defined = match &self.stmt(id).kind {
                StmtKindHir::Assign { place, value }
                | StmtKindHir::RefAssign { place, value }
                | StmtKindHir::Attempt { place, value } => {
                    self.independent(*value, param)?;
                    if matches!(self.expr(*place).kind,ExprKindHir::Place(PlaceHir::Param(p)) if p==param)
                    {
                        return Some(true);
                    }
                    self.independent(*place, param)?;
                    false
                }
                StmtKindHir::If { arms, else_body } => {
                    let mut all = self.writes_on_all_paths(else_body, param, budget)?;
                    for (cond, body) in arms {
                        self.independent(*cond, param)?;
                        all &= self.writes_on_all_paths(body, param, budget)?;
                    }
                    all
                }
                StmtKindHir::Case {
                    selector,
                    arms,
                    else_body,
                } => {
                    self.independent(*selector, param)?;
                    let mut all = self.writes_on_all_paths(else_body, param, budget)?;
                    for arm in arms {
                        all &= self.writes_on_all_paths(&arm.body, param, budget)?;
                    }
                    all
                }
                StmtKindHir::Call { call } => {
                    self.independent(*call, param)?;
                    false
                }
                StmtKindHir::For {
                    var,
                    start,
                    end,
                    step,
                    body,
                } => {
                    for e in [var, start, end, step] {
                        self.independent(*e, param)?;
                    }
                    self.writes_on_all_paths(body, param, budget)?;
                    false
                }
                StmtKindHir::While { cond, body } | StmtKindHir::Repeat { cond, body } => {
                    self.independent(*cond, param)?;
                    self.writes_on_all_paths(body, param, budget)?;
                    false
                }
                StmtKindHir::Return | StmtKindHir::Exit | StmtKindHir::Continue => return None,
                StmtKindHir::Empty => false,
            };
            if defined {
                return Some(true);
            }
        }
        Some(false)
    }

    fn independent(&self, root: ExprId, param: ParamId) -> Option<()> {
        let mut work = vec![root];
        let mut seen = BTreeSet::new();
        while let Some(id) = work.pop() {
            if !seen.insert(id) {
                continue;
            }
            match &self.expr(id).kind {
                ExprKindHir::Place(PlaceHir::Param(p)) if *p == param => return None,
                ExprKindHir::Place(
                    PlaceHir::Field { base, .. }
                    | PlaceHir::BitField { base, .. }
                    | PlaceHir::Deref(base),
                ) => work.push(*base),
                ExprKindHir::Place(PlaceHir::Index { base, indices }) => {
                    work.push(*base);
                    work.extend(indices);
                }
                ExprKindHir::Binary { lhs, rhs, .. } => work.extend([*lhs, *rhs]),
                ExprKindHir::Unary { operand, .. }
                | ExprKindHir::Cast { operand, .. }
                | ExprKindHir::PointerConversion { operand, .. }
                | ExprKindHir::Ref { target: operand }
                | ExprKindHir::AddressOf { target: operand } => work.push(*operand),
                ExprKindHir::ArrayInit { elements } => work.extend(elements),
                ExprKindHir::StructInit { fields } => work.extend(fields.iter().map(|(_, v)| *v)),
                ExprKindHir::Call { callee, args } => {
                    match callee {
                        CalleeHir::Method { receiver, .. }
                        | CalleeHir::SuperMethod { receiver, .. }
                        | CalleeHir::InterfaceMethod { receiver, .. } => work.push(*receiver),
                        CalleeHir::Fb { instance, .. } | CalleeHir::SuperBody { instance, .. } => {
                            work.push(*instance)
                        }
                        _ => {}
                    }
                    for arg in args {
                        work.extend(arg.value);
                        work.extend(arg.target);
                    }
                }
                _ => {}
            }
        }
        Some(())
    }

    fn storage_path(&self, mut id: ExprId) -> Option<Vec<ExprId>> {
        let mut path = Vec::new();
        while path.len() < self.exprs.len() {
            path.push(id);
            if self.address(id).is_some() {
                return Some(path);
            }
            id = match &self.expr(id).kind {
                ExprKindHir::Place(
                    PlaceHir::Field { base, .. }
                    | PlaceHir::Index { base, .. }
                    | PlaceHir::BitField { base, .. }
                    | PlaceHir::Deref(base),
                ) => *base,
                ExprKindHir::Place(_) => return Some(path),
                _ => return None,
            };
        }
        None
    }

    // Known paths overlap if one contains the other or if their statically
    // identified storage intersects. Unknown runtime indices are not proof.
    fn overlap(&self, a: ExprId, b: ExprId) -> bool {
        let (Some(left), Some(right)) = (self.storage_path(a), self.storage_path(b)) else {
            return false;
        };
        for (&l, &r) in left.iter().rev().zip(right.iter().rev()) {
            if let (Some(a), Some(b)) = (self.address(l), self.address(r)) {
                let range = |a: &DirectAddress| {
                    let width = u64::from(a.size?.width());
                    let start = match a.indices.as_slice() {
                        [i] => u64::from(*i) * width,
                        [byte, bit] => u64::from(*byte) * 8 + u64::from(*bit),
                        _ => return None,
                    };
                    Some(start..start + width)
                };
                if let (Some(x), Some(y)) = (range(a), range(b)) {
                    return a.area == b.area && x.start < y.end && y.start < x.end;
                }
            }
            let (ExprKindHir::Place(p), ExprKindHir::Place(q)) =
                (&self.expr(l).kind, &self.expr(r).kind)
            else {
                return false;
            };
            match (p, q) {
                (PlaceHir::Field { field: f, .. }, PlaceHir::Field { field: g, .. }) if f != g => {
                    let owner = self.field(*f).owner;
                    return owner == self.field(*g).owner
                        && matches!(self.def(owner).kind, DefKind::Struct { overlap: true, .. });
                }
                (PlaceHir::Index { indices: x, .. }, PlaceHir::Index { indices: y, .. }) => {
                    let constant = |id| match &self.expr(id).kind {
                        ExprKindHir::Literal(lit) if matches!(lit.value, ConstValue::Int(_)) => {
                            Some(&lit.value)
                        }
                        _ => None,
                    };
                    if x.len() != y.len()
                        || !x
                            .iter()
                            .zip(y)
                            .all(|(&i, &j)| constant(i).is_some() && constant(i) == constant(j))
                    {
                        return false;
                    }
                }
                (PlaceHir::Field { .. }, PlaceHir::Field { .. })
                | (PlaceHir::Deref(_), PlaceHir::Deref(_)) => {}
                (PlaceHir::BitField { bit: i, .. }, PlaceHir::BitField { bit: j, .. })
                    if i == j => {}
                _ if p != q => return false,
                _ => {}
            }
        }
        // A dereference is not a component of the handle itself.
        let longer = if left.len() > right.len() {
            &left
        } else {
            &right
        };
        !longer
            .iter()
            .take(left.len().abs_diff(right.len()))
            .any(|&id| matches!(self.expr(id).kind, ExprKindHir::Place(PlaceHir::Deref(_))))
    }
}
