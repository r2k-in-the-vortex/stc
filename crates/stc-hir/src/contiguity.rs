//! D-304. Track requirements on storage identity without changing the HIR.
use crate::{
    ArgDirection, CalleeHir, DefKind, ExprId, ExprKindHir, FieldId, HirCrate, ParamId, PlaceHir,
    Ty, TyId,
};
use stc_span::Span;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Formal {
    Parameter(ParamId),
    Field(FieldId),
}

#[derive(Clone, Copy)]
enum Storage {
    Split,
    Forwarded(Formal),
    Contiguous,
}

impl HirCrate {
    /// Returns `true` when a persistent declaration of `ty` is one root.
    ///
    /// Mirrors the codegen root model (D-131): structs without `OVERLAP`
    /// recurse per field; arrays recurse per element; objects are not roots.
    #[must_use]
    pub fn is_single_root_ty(&self, ty: TyId) -> bool {
        let mut current = ty;
        for _ in 0..self.types.len() {
            match self.types.get(current) {
                Ty::Error
                | Ty::Bool
                | Ty::Int(_)
                | Ty::Real(_)
                | Ty::BitString(_)
                | Ty::Time(_)
                | Ty::Date(_)
                | Ty::Char(_)
                | Ty::String(_)
                | Ty::Ref(_)
                | Ty::Ptr(_)
                | Ty::Null => return true,
                Ty::Array(array) => current = array.element,
                Ty::Named(def) => match &self.defs[def.index()].kind {
                    DefKind::Alias { target } => current = *target,
                    DefKind::Struct { overlap, .. } => return *overlap,
                    DefKind::Class { .. }
                    | DefKind::Interface { .. }
                    | DefKind::FunctionBlock { .. }
                    | DefKind::Program { .. } => return false,
                    _ => return true,
                },
                Ty::Generic(_) => return true,
            }
        }
        false
    }

    /// True for an actual known to reside in separate host roots. Formal
    /// storage is decided at the caller, including for an FB's in-out field.
    #[must_use]
    pub fn is_split_place(&self, id: ExprId) -> bool {
        matches!(self.alias_storage(id), Storage::Split)
    }

    fn alias_storage(&self, mut id: ExprId) -> Storage {
        for _ in 0..self.exprs.len() {
            let expr = self.expr(id);
            if self.is_single_root_ty(expr.ty) {
                return Storage::Contiguous;
            }
            let ExprKindHir::Place(place) = &expr.kind else {
                return Storage::Contiguous;
            };
            match *place {
                PlaceHir::Field { base, field } => {
                    if self.field(field).direction() == Some(ArgDirection::InOut) {
                        return if matches!(
                            self.expr(base).kind,
                            ExprKindHir::Place(PlaceHir::This(_))
                        ) {
                            Storage::Forwarded(Formal::Field(field))
                        } else {
                            // Another FB's field has no active invocation binding.
                            Storage::Split
                        };
                    }
                    id = base;
                }
                PlaceHir::Index { base, .. } => id = base,
                PlaceHir::Param(param) if self.param(param).direction == ArgDirection::InOut => {
                    return Storage::Forwarded(Formal::Parameter(param));
                }
                PlaceHir::Global(_) | PlaceHir::This(_) | PlaceHir::InstanceField { .. } => {
                    return Storage::Split;
                }
                // A dereference starts a fresh storage path. Transient
                // aggregates and by-value parameters have a local base.
                _ => return Storage::Contiguous,
            }
        }
        Storage::Split
    }

    /// Return the exact split actuals that would have to supply an address.
    /// A reverse graph handles mutual recursion and arbitrary declaration order.
    #[must_use]
    pub fn split_address_violations(&self) -> Vec<Span> {
        let mut callers: BTreeMap<Formal, Vec<(Storage, Span)>> = BTreeMap::new();
        let mut required = Vec::new();
        let mut failures = Vec::new();
        for expr in &self.exprs {
            match &expr.kind {
                ExprKindHir::AddressOf { target } | ExprKindHir::Ref { target } => {
                    let ty = self.expr(*target).ty;
                    // Object references use the existing handle convention.
                    if self.is_class_like(ty) {
                        continue;
                    }
                    match self.alias_storage(*target) {
                        Storage::Forwarded(formal) => required.push(formal),
                        // Direct ADR/REF cases retain their existing diagnostics.
                        // Here we check requirements flowing across a call.
                        Storage::Split | Storage::Contiguous => {}
                    }
                }
                ExprKindHir::Call { callee, args } => {
                    for arg in args
                        .iter()
                        .filter(|arg| arg.direction == ArgDirection::InOut)
                    {
                        let Some(actual) = arg.value else { continue };
                        let storage = self.alias_storage(actual);
                        if matches!(storage, Storage::Contiguous) {
                            continue;
                        }
                        let mut bind = |formal| {
                            callers
                                .entry(formal)
                                .or_default()
                                .push((storage, self.expr(actual).span))
                        };
                        if let Some(field) = arg.field {
                            bind(Formal::Field(field));
                            continue;
                        }
                        let Some(param) = arg.formal else { continue };
                        match *callee {
                            CalleeHir::Method { def, .. }
                            | CalleeHir::InterfaceMethod { method: def, .. } => {
                                let DefKind::Method { params, .. } = &self.def(def).kind else {
                                    continue;
                                };
                                let Some(index) = params.iter().position(|p| *p == param) else {
                                    continue;
                                };
                                let targets = self.method_targets(callee, def).unwrap_or_default();
                                if targets.is_empty() {
                                    bind(Formal::Parameter(param));
                                }
                                for implementation in targets {
                                    if let DefKind::Method { params, .. } =
                                        &self.def(implementation).kind
                                        && let Some(id) = params.get(index)
                                    {
                                        bind(Formal::Parameter(*id));
                                    }
                                }
                            }
                            // A SUPER call deliberately bypasses virtual dispatch.
                            _ => bind(Formal::Parameter(param)),
                        }
                    }
                }
                _ => {}
            }
        }
        while let Some(formal) = required.pop() {
            // Removing consumed edges also bounds traversal of recursive calls.
            for (storage, span) in callers.remove(&formal).into_iter().flatten() {
                match storage {
                    Storage::Forwarded(parent) => required.push(parent),
                    Storage::Split => failures.push(span),
                    Storage::Contiguous => {}
                }
            }
        }
        failures.sort_by_key(|span| (span.file, span.start, span.end));
        failures.dedup();
        failures
    }
}
