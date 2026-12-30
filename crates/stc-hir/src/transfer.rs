//! D-064 conversion policy shared by semantic analysis and checked HIR consumers.
//! This module classifies *values*. Permission to bind writable storage
//! (e.g. VAR_IN_OUT) cannot be inferred from value convertibility.

use crate::{
    CastKind, CharTy, DateTy, DefId, DefKind, DirectSize, ExprId, ExprKindHir, HirCrate, PlaceHir,
    RealTy, StmtKindHir, StringKind, TimeTy, Ty, TyId,
};
use std::collections::BTreeSet;

/// Result of an assignability query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conversion {
    /// No cast node needed (including a subrange used as its base).
    Exact,
    /// An implicit conversion is allowed.
    Implicit,
    /// Only an explicit conversion is allowed.
    Explicit,
    /// No conversion exists.
    No,
}

impl Conversion {
    // The existing subrange rules accept an inner
    // conversion when the underlying types are compatible.
    fn nested(self, nested: bool) -> Self {
        if nested && self == Self::Exact {
            Self::Implicit
        } else {
            self
        }
    }
}

impl HirCrate {
    /// Classify the value transfer from `src` into `dst`. Literals have
    /// already been adapted by sema where permitted. The result determines
    /// the need for a Cast node, not whether a direct store is safe.
    /// Error types compare as exact during recovery only. Codegen rejects
    /// these before consulting this policy.
    #[must_use]
    pub fn assignability(&self, mut dst: TyId, mut src: TyId) -> Conversion {
        // Each step descends one source type. Avoid recursion on deeply
        // nested subranges and reject malformed cycles in release builds.
        let mut nested = false;
        for _ in 0..self.types.len() {
            if dst == src || src == self.types.error() || dst == self.types.error() {
                return if nested {
                    Conversion::Implicit
                } else {
                    Conversion::Exact
                };
            }
            match (self.types.get(dst), self.types.get(src)) {
                (Ty::Ref(d), Ty::Ref(s)) => {
                    // The pointee stays in place. Only an object upcast can
                    // change its static type without a value conversion.
                    return if self.is_subtype(d.target, s.target) {
                        Conversion::Implicit
                    } else {
                        Conversion::No
                    };
                }
                (Ty::Array(d), Ty::Array(_)) if d.conformant => {
                    return if self.alias_compatible(dst, src) {
                        Conversion::Implicit
                    } else {
                        Conversion::No
                    };
                }
                (_, Ty::Named(def)) => {
                    let DefKind::Subrange { base, .. } = self.defs[def.index()].kind else {
                        return self.direct_conversion(dst, src).nested(nested);
                    };
                    src = base;
                    if let Ty::Named(d) = self.types.get(dst)
                        && let DefKind::Subrange { base, .. } = self.defs[d.index()].kind
                    {
                        dst = base;
                        nested = true;
                    }
                }
                _ => {
                    return self.direct_conversion(dst, src).nested(nested);
                }
            }
        }
        Conversion::No
    }

    fn direct_conversion(&self, dst: TyId, src: TyId) -> Conversion {
        let dst_ty = self.types.get(dst);
        let src_ty = self.types.get(src);
        if matches!(src_ty, Ty::Null) {
            return if self.is_reference_like(dst) || matches!(dst_ty, Ty::Ptr(_)) {
                Conversion::Implicit
            } else {
                Conversion::No
            };
        }
        // A reference to a class/FB object converts to an interface at run
        // time: the referenced object's descriptor is checked for interface
        // membership, and a null or incompatible object yields the null
        // interface (D-150, Q-152, Q-171).
        if let (Ty::Named(dst_def), Ty::Ref(reference)) = (dst_ty, src_ty)
            && matches!(self.defs[dst_def.index()].kind, DefKind::Interface { .. })
            && self.is_object_type(reference.target)
        {
            return Conversion::Implicit;
        }
        if let Ty::Named(dst_def) = dst_ty
            && let DefKind::Subrange { base, .. } = self.defs[dst_def.index()].kind
            && matches!(src_ty, Ty::Int(_))
        {
            let base = self.scalar_base(base);
            if !matches!(self.types.get(base), Ty::Int(_)) {
                return Conversion::No;
            }
            return self.direct_conversion(base, src).nested(true);
        }
        if self.is_class_like(dst) || self.is_class_like(src) {
            return if self.is_subtype(dst, src) {
                Conversion::Implicit
            } else {
                Conversion::No
            };
        }
        match (dst_ty, src_ty) {
            (Ty::Int(dst), Ty::Int(src)) => {
                // D-306. Every value of the source must fit, irrespective of this operand.
                if dst.width == 0 || src.width == 0 {
                    Conversion::No
                } else if dst == src {
                    Conversion::Exact
                } else if dst.width > src.width && (dst.signed || !src.signed) {
                    Conversion::Implicit
                } else {
                    Conversion::Explicit
                }
            }
            (Ty::Real(_), Ty::Int(_)) => Conversion::Implicit,
            (Ty::Real(RealTy::LReal), Ty::Real(RealTy::Real)) => Conversion::Implicit,
            (Ty::Real(RealTy::Real), Ty::Real(RealTy::LReal)) => Conversion::Explicit,
            (Ty::Real(_), Ty::Real(_)) => Conversion::Exact,
            (Ty::Int(_), Ty::Real(_)) => Conversion::Explicit,
            (Ty::BitString(dst), Ty::BitString(src)) => {
                if dst == src {
                    Conversion::Exact
                } else if dst > src {
                    Conversion::Implicit
                } else {
                    Conversion::Explicit
                }
            }
            (Ty::String(dst), Ty::String(src)) => {
                if dst.kind == src.kind {
                    Conversion::Implicit
                } else {
                    Conversion::Explicit
                }
            }
            (Ty::Char(dst), Ty::Char(src)) => {
                if dst == src {
                    Conversion::Exact
                } else {
                    Conversion::Explicit
                }
            }
            (Ty::Time(TimeTy::LTime), Ty::Time(TimeTy::Time)) => Conversion::Implicit,
            (Ty::Time(TimeTy::Time), Ty::Time(TimeTy::LTime)) => Conversion::Explicit,
            (Ty::Time(_), Ty::Time(_)) => Conversion::Exact,
            (Ty::Date(dst), Ty::Date(src)) => {
                if dst == src {
                    Conversion::Exact
                } else if matches!(
                    (src, dst),
                    (DateTy::Date, DateTy::LDate)
                        | (DateTy::Tod, DateTy::LTod)
                        | (DateTy::DateTime, DateTy::LDateTime)
                ) {
                    Conversion::Implicit
                } else {
                    Conversion::Explicit
                }
            }
            (Ty::Ptr(dst), Ty::Ptr(src)) => {
                if dst.target == src.target {
                    Conversion::Exact
                } else {
                    Conversion::No
                }
            }
            (Ty::Array(dst), Ty::Array(src)) => {
                if dst == src {
                    Conversion::Exact
                } else {
                    Conversion::No
                }
            }
            _ => Conversion::No,
        }
    }

    /// Returns `true` for a conversion the explicit-conversion functions allow.
    #[must_use]
    pub fn can_convert(&self, dst: TyId, src: TyId) -> bool {
        !matches!(self.assignability(dst, src), Conversion::No)
            || self.numeric_to_numeric(dst, src)
            || self.int_to_bit(dst, src)
            || self.bit_to_int(dst, src)
            || self.enum_to_base(dst, src)
            || self.base_to_enum(dst, src)
            || self.bool_numeric(dst, src)
    }

    fn bool_numeric(&self, dst: TyId, src: TyId) -> bool {
        matches!(
            (
                self.types.get(self.scalar_base(dst)),
                self.types.get(self.scalar_base(src))
            ),
            (Ty::Int(_) | Ty::BitString(_), Ty::Bool) | (Ty::Bool, Ty::Int(_) | Ty::BitString(_))
        )
    }

    fn numeric_to_numeric(&self, dst: TyId, src: TyId) -> bool {
        let dst = self.scalar_base(dst);
        let src = self.scalar_base(src);
        matches!(
            (self.types.get(dst), self.types.get(src)),
            (Ty::Int(_), Ty::Int(_))
                | (Ty::Real(_), Ty::Real(_))
                | (Ty::Int(_), Ty::Real(_))
                | (Ty::Real(_), Ty::Int(_))
        )
    }

    fn int_to_bit(&self, dst: TyId, src: TyId) -> bool {
        matches!(
            (
                self.types.get(self.scalar_base(dst)),
                self.types.get(self.scalar_base(src))
            ),
            (Ty::BitString(_), Ty::Int(_))
        )
    }

    fn bit_to_int(&self, dst: TyId, src: TyId) -> bool {
        matches!(
            (
                self.types.get(self.scalar_base(dst)),
                self.types.get(self.scalar_base(src))
            ),
            (Ty::Int(_), Ty::BitString(_))
        )
    }

    fn enum_to_base(&self, dst: TyId, src: TyId) -> bool {
        let src_base = self.scalar_base(src);
        src_base != src
            && matches!(
                (self.types.get(dst), self.types.get(src_base)),
                (Ty::Int(_) | Ty::BitString(_), Ty::Int(_) | Ty::BitString(_))
            )
    }

    fn base_to_enum(&self, dst: TyId, src: TyId) -> bool {
        let dst_base = self.scalar_base(dst);
        dst_base != dst
            && matches!(
                (self.types.get(dst_base), self.types.get(src)),
                (Ty::Int(_) | Ty::BitString(_), Ty::Int(_) | Ty::BitString(_))
            )
    }

    /// Follows subrange/enum/named-value definitions to their base type.
    #[must_use]
    pub fn scalar_base(&self, ty: TyId) -> TyId {
        let mut current = ty;
        let mut visited = BTreeSet::new();
        loop {
            if !visited.insert(current) {
                return ty;
            }
            let Ty::Named(def) = self.types.get(current) else {
                return current;
            };
            let base = match &self.defs[def.index()].kind {
                DefKind::Subrange { base, .. }
                | DefKind::Enum { base, .. }
                | DefKind::NamedValue { base, .. } => *base,
                _ => return current,
            };
            current = base;
        }
    }

    /// Returns `true` for class/interface references, `REF_TO`, and `NULL`.
    #[must_use]
    pub fn is_reference_like(&self, ty: TyId) -> bool {
        match self.types.get(ty) {
            Ty::Ref(_) | Ty::Null => true,
            Ty::Named(def) => matches!(
                &self.defs[def.index()].kind,
                DefKind::Class { .. } | DefKind::Interface { .. }
            ),
            _ => false,
        }
    }

    /// Returns `true` for class, FB, and interface types.
    #[must_use]
    pub fn is_class_like(&self, ty: TyId) -> bool {
        match self.types.get(ty) {
            Ty::Named(def) => matches!(
                self.defs[def.index()].kind,
                DefKind::Class { .. } | DefKind::Interface { .. } | DefKind::FunctionBlock { .. }
            ),
            _ => false,
        }
    }

    /// Returns `true` for class and function-block object types.
    #[must_use]
    pub fn is_object_type(&self, ty: TyId) -> bool {
        matches!(
            self.types.get(ty),
            Ty::Named(def)
                if matches!(
                    self.defs[def.index()].kind,
                    DefKind::Class { .. } | DefKind::FunctionBlock { .. }
                )
        )
    }

    /// True when the source object is assignable by subtyping.
    #[must_use]
    pub fn is_subtype(&self, dst: TyId, src: TyId) -> bool {
        if dst == src {
            return true;
        }
        let (Ty::Named(dst_def), Ty::Named(src_def)) = (self.types.get(dst), self.types.get(src))
        else {
            return false;
        };
        match &self.defs[dst_def.index()].kind {
            DefKind::Interface { .. } => self.implements_interface(*src_def, *dst_def),
            DefKind::Class { .. } | DefKind::FunctionBlock { .. } => {
                let mut current = Some(*src_def);
                let mut visited = BTreeSet::new();
                while let Some(next) = current {
                    if next == *dst_def {
                        return true;
                    }
                    if !visited.insert(next) {
                        return false;
                    }
                    current = self.defs[next.index()].base();
                }
                false
            }
            _ => false,
        }
    }

    pub(crate) fn implements_interface(&self, def: DefId, interface: DefId) -> bool {
        let mut visited = BTreeSet::new();
        let mut stack = vec![def];
        while let Some(next) = stack.pop() {
            if !visited.insert(next) {
                continue;
            }
            match &self.defs[next.index()].kind {
                DefKind::Class { interfaces, .. } | DefKind::FunctionBlock { interfaces, .. } => {
                    for candidate in interfaces {
                        if *candidate == interface {
                            return true;
                        }
                        stack.push(*candidate);
                    }
                }
                DefKind::Interface { extends, .. } => {
                    for candidate in extends {
                        if *candidate == interface {
                            return true;
                        }
                        stack.push(*candidate);
                    }
                }
                _ => {}
            }
            if let Some(base) = self.defs[next.index()].base() {
                stack.push(base);
            }
        }
        false
    }
}

impl HirCrate {
    /// Check a crate about to cross the codegen boundary. Structural
    /// invariants also hold during error recovery. Transfer invariants
    /// require fully resolved assignments and are mandatory in release.
    ///
    /// # Errors
    /// Returns the first structural, assignment or call transfer violation.
    pub fn check_codegen_invariants(&self) -> Result<(), String> {
        self.check_invariants()?;
        for (_, ty) in self.types.iter() {
            if let Ty::Named(def) = ty
                && def.index() >= self.defs.len()
            {
                return Err(format!("invalid named type definition {}", def.raw()));
            }
        }
        self.check_program_transfers()?;
        self.check_implicit_transfers()?;
        if let Some(span) = self.split_address_violations().first() {
            return Err(format!(
                "split aggregate requires a contiguous address at {span:?}"
            ));
        }
        for (index, stmt) in self.stmts.iter().enumerate() {
            if let StmtKindHir::Assign { place, value } | StmtKindHir::RefAssign { place, value } =
                stmt.kind
            {
                self.check_assignment(place, value)
                    .map_err(|reason| format!("assignment {index}: {reason}"))?;
            }
        }
        for (index, expr) in self.exprs.iter().enumerate() {
            if let ExprKindHir::Call { callee, args } = &expr.kind {
                self.check_call_transfers(callee, args)
                    .map_err(|(_, reason)| format!("call {index}: {reason}"))?;
            }
        }
        Ok(())
    }

    fn check_assignment(&self, place: ExprId, value: ExprId) -> Result<(), &'static str> {
        let destination = self.expr(place);
        let ExprKindHir::Place(_) = &destination.kind else {
            return Err("destination is not a place");
        };
        if self.writable_type(place) != Some(destination.ty) {
            return Err("destination type disagrees with storage");
        }
        self.check_value_transfer(destination.ty, value)
    }

    pub(crate) fn check_value_transfer(
        &self,
        dst: TyId,
        mut value: ExprId,
    ) -> Result<(), &'static str> {
        // The outer transfer has already been resolved. Any conversion
        // required by the matrix must now be explicit in the HIR.
        if self.assignability(dst, self.expr(value).ty) != Conversion::Exact {
            return Err("missing or incompatible value conversion");
        }
        if dst == self.types.error() {
            return Err("unresolved destination");
        }
        for _ in 0..self.exprs.len() {
            let expr = self.expr(value);
            if expr.ty == self.types.error() {
                return Err("unresolved value");
            }
            match &expr.kind {
                ExprKindHir::Cast { operand, to, kind } => {
                    if expr.ty != *to {
                        return Err("cast result type disagrees with target");
                    }
                    let from = self.expr(*operand).ty;
                    let allowed = match kind {
                        CastKind::Implicit => self.assignability(*to, from) == Conversion::Implicit,
                        CastKind::Explicit => self.can_convert(*to, from),
                    };
                    if !allowed {
                        return Err("illegal cast operand or conversion kind");
                    }
                    value = *operand;
                }
                ExprKindHir::Error => return Err("error expression"),
                ExprKindHir::Place(p) if self.place_type(p) != Some(expr.ty) => {
                    return Err("source type disagrees with storage");
                }
                _ => return Ok(()),
            }
        }
        Err("cyclic cast")
    }

    pub(crate) fn place_type(&self, place: &PlaceHir) -> Option<TyId> {
        Some(match place {
            PlaceHir::Local(id) => self.local(*id).ty,
            PlaceHir::Param(id) => self.param(*id).ty,
            PlaceHir::Global(id) => match self.def(*id).kind {
                DefKind::Global { ty, .. } => ty,
                _ => return None,
            },
            PlaceHir::Result(id) => match self.def(*id).kind {
                DefKind::Function { result, .. } | DefKind::Method { result, .. } => result?,
                _ => return None,
            },
            PlaceHir::Field { base, field } => {
                let Ty::Named(owner) = self.types.get(self.expr(*base).ty) else {
                    return None;
                };
                self.field_path_type(*owner, &[*field])?
            }
            PlaceHir::InstanceField {
                program, fields, ..
            } => self.field_path_type(*program, fields)?,
            PlaceHir::This(id) => {
                return self
                    .types
                    .iter()
                    .find_map(|(ty, t)| (*t == Ty::Named(*id)).then_some(ty));
            }
            PlaceHir::BitField { .. } => self.types.bool(),
            PlaceHir::Direct(address) => match address.size? {
                DirectSize::Bit => self.types.bool(),
                DirectSize::Byte => self.types.bit_string(8),
                DirectSize::Word => self.types.bit_string(16),
                DirectSize::DWord => self.types.bit_string(32),
                DirectSize::LWord => self.types.bit_string(64),
            },
            PlaceHir::Deref(base) => match self.types.get(self.expr(*base).ty) {
                Ty::Ref(r) => r.target,
                Ty::Ptr(p) => p.target,
                _ => return None,
            },
            PlaceHir::Index { base, .. } => match self.types.get(self.expr(*base).ty) {
                Ty::Array(a) => a.element,
                Ty::Ptr(p) => p.target,
                Ty::String(s) => self.types.char_ty(match s.kind {
                    StringKind::Sbcs => CharTy::Char,
                    StringKind::Dbcs => CharTy::WChar,
                    StringKind::Unicode => CharTy::UChar,
                }),
                _ => return None,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_direction_and_mode() {
        let hir = HirCrate::new("test", "");
        let t = &hir.types;
        let dint = t.int(true, 32);
        let real = t.real(RealTy::Real);
        let byte = t.bit_string(8);
        let word = t.bit_string(16);
        for (dst, src, expected) in [
            (dint, dint, Conversion::Exact),
            (dint, t.int(false, 32), Conversion::Explicit),
            (real, dint, Conversion::Implicit),
            (dint, real, Conversion::Explicit),
            (word, byte, Conversion::Implicit),
            (byte, word, Conversion::Explicit),
            (t.bool(), dint, Conversion::No),
            (dint, t.bool(), Conversion::No),
        ] {
            assert_eq!(hir.assignability(dst, src), expected);
        }
        assert!(hir.can_convert(dint, t.bool()));
    }

    #[test]
    fn transfer_modes_distinguish_values_from_descriptors() {
        use crate::{ArrayBoundTy, ArrayTy, RefTy};

        let mut hir = HirCrate::new("test", "");
        let t = &mut hir.types;
        let int = t.int(true, 16);
        let flag = t.bool();
        let text = t.string(StringKind::Sbcs, 10);
        let wide = t.string(StringKind::Dbcs, 10);
        let ref_int = t.intern(Ty::Ref(RefTy { target: int }));
        let ref_flag = t.intern(Ty::Ref(RefTy { target: flag }));
        let dint = t.int(true, 32);
        let ref_dint = t.intern(Ty::Ref(RefTy { target: dint }));
        let array = |element, conformant| {
            Ty::Array(ArrayTy {
                element,
                bounds: vec![ArrayBoundTy { lower: 1, upper: 2 }],
                conformant,
            })
        };
        let fixed = t.intern(array(int, false));
        let flags = t.intern(array(flag, false));
        let open = t.intern(array(int, true));
        let dints = t.intern(array(dint, false));
        let matrix = t.intern(Ty::Array(ArrayTy {
            element: int,
            bounds: vec![ArrayBoundTy { lower: 1, upper: 2 }; 2],
            conformant: false,
        }));
        for (dst, src, expected) in [
            (wide, text, Conversion::Explicit),
            (
                t.time(TimeTy::Time),
                t.time(TimeTy::LTime),
                Conversion::Explicit,
            ),
            (
                t.date(DateTy::Date),
                t.date(DateTy::LDate),
                Conversion::Explicit,
            ),
            (ref_int, t.null(), Conversion::Implicit),
            (int, t.null(), Conversion::No),
            (ref_flag, ref_int, Conversion::No),
            (ref_dint, ref_int, Conversion::No),
            (open, matrix, Conversion::No),
            (open, dints, Conversion::No),
            (open, fixed, Conversion::Implicit),
            (fixed, open, Conversion::No),
            (open, flags, Conversion::No),
            (fixed, flags, Conversion::No),
        ] {
            assert_eq!(hir.assignability(dst, src), expected);
        }
    }

    #[test]
    fn invalid_named_type_is_rejected_before_conversion_resolution() {
        let mut hir = HirCrate::new("test", "");
        hir.named_type(DefId::new(99));
        assert!(hir.check_codegen_invariants().is_err());
    }
}
