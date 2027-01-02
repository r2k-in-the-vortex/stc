//! Storage aliases and the individual transfers inside aggregate initializers.
use crate::{
    CastKind, CharTy, DirectAddress, DirectArea, DirectSize, ExprKindHir, HirCrate, PlaceHir,
    RealTy, Ty, TyId, VarAccessHir,
};

impl HirCrate {
    /// Required direct-address width for a declaration (an INT may use %QW).
    #[must_use]
    pub fn direct_width(&self, ty: TyId) -> Option<u8> {
        Some(match self.types.get(ty) {
            Ty::Bool => 1,
            Ty::Int(i) => i.width,
            Ty::BitString(width) => *width,
            Ty::Char(CharTy::Char) => 8,
            Ty::Char(CharTy::WChar) => 16,
            Ty::Real(RealTy::Real) | Ty::Char(CharTy::UChar) => 32,
            Ty::Real(RealTy::LReal) | Ty::Time(_) | Ty::Date(_) => 64,
            _ => return None,
        })
    }

    fn check_location(&self, ty: TyId, address: &DirectAddress) -> Result<(), String> {
        if address.wildcard {
            return Ok(());
        }
        let size = address.size.unwrap_or(DirectSize::Bit);
        let shape = if size == DirectSize::Bit {
            matches!(address.indices.as_slice(), [_, 0..=7])
        } else {
            address.indices.len() == 1
        };
        if !shape || self.direct_width(ty) != Some(size.width()) {
            return Err("location does not match declared storage".into());
        }
        Ok(())
    }

    pub(crate) fn check_access_paths(&self, paths: &[VarAccessHir]) -> Result<(), String> {
        for path in paths {
            let expr = self.expr(path.place);
            if path.ty != expr.ty
                || path.ty == self.types.error()
                || (!path.read_only && self.write_restriction(path.place).is_some())
            {
                return Err("VAR_ACCESS disagrees with path type or write permission".into());
            }
            if let ExprKindHir::Place(PlaceHir::Direct(address)) = &expr.kind {
                self.check_location(path.ty, address)?;
            } else if self.storage_type(path.place) != Some(path.ty) {
                return Err("VAR_ACCESS disagrees with storage".into());
            }
        }
        Ok(())
    }

    pub(crate) fn field_path_type(
        &self,
        mut owner: crate::DefId,
        path: &[crate::FieldId],
    ) -> Option<TyId> {
        for (index, field) in path.iter().enumerate() {
            let data = self.field(*field);
            let mut remaining = self.defs.len();
            while data.owner != owner {
                remaining = remaining.checked_sub(1)?;
                owner = self.def(owner).base()?;
            }
            if index + 1 == path.len() {
                return Some(data.ty);
            }
            let Ty::Named(next) = self.types.get(data.ty) else {
                return None;
            };
            owner = *next;
        }
        None
    }

    pub(crate) fn check_config_path(&self, item: &crate::ConfigInitHir) -> Result<(), String> {
        if self.field_path_type(item.program, &item.fields) != Some(item.ty)
            || item.ty == self.types.error()
        {
            return Err("VAR_CONFIG disagrees with field type".into());
        }
        if let Some(address) = &item.at {
            self.check_location(item.ty, address)?;
        }
        if item.init.is_some()
            && (self.field_write_restriction(&item.fields).is_some()
                || item
                    .at
                    .as_ref()
                    .is_some_and(|a| a.area == Some(DirectArea::Input)))
        {
            return Err("VAR_CONFIG initializes read-only storage".into());
        }
        Ok(())
    }

    fn decays_to(&self, ty: TyId, target: TyId) -> bool {
        let Ty::Array(array) = self.types.get(ty) else {
            return ty == target;
        };
        if array.conformant {
            return false;
        }
        if array.bounds.len() <= 1 {
            return array.element == target;
        }
        matches!(self.types.get(target), Ty::Array(rest)
            if !rest.conformant && rest.element == array.element && rest.bounds == array.bounds[1..])
    }

    pub(crate) fn check_alias_transfers(&self) -> Result<(), String> {
        for expr in &self.exprs {
            match &expr.kind {
                ExprKindHir::Ref { target } => {
                    if !matches!(self.types.get(expr.ty), Ty::Ref(r) if self.writable_type(*target) == Some(r.target))
                    {
                        return Err("REF target disagrees with writable storage".into());
                    }
                }
                ExprKindHir::AddressOf { target } => {
                    if !matches!(self.types.get(expr.ty), Ty::Ptr(p) if self.writable_type(*target).is_some_and(|ty| self.decays_to(ty,p.target)))
                    {
                        return Err("ADR target disagrees with writable storage".into());
                    }
                }
                ExprKindHir::PointerConversion { operand, to, kind } => {
                    let pair = (self.types.get(self.expr(*operand).ty), self.types.get(*to));
                    if *kind != CastKind::Explicit
                        || *to != expr.ty
                        || !matches!(pair,
                            (Ty::Ptr(p), Ty::Ref(r)) | (Ty::Ref(r), Ty::Ptr(p)) if p.target == r.target
                        )
                    {
                        return Err("pointer conversion changes the target type".into());
                    }
                }
                ExprKindHir::ArrayInit { elements } => {
                    let Ty::Array(array) = self.types.get(expr.ty) else {
                        return Err("array initializer requires array storage".into());
                    };
                    if !array
                        .element_count()
                        .is_some_and(|count| elements.len() as i128 <= count)
                    {
                        return Err("array initializer exceeds storage".into());
                    }
                    for value in elements {
                        self.check_value_transfer(array.element, *value)?;
                    }
                }
                ExprKindHir::StructInit { fields } => {
                    let Ty::Named(owner) = self.types.get(expr.ty) else {
                        return Err("struct initializer requires named storage".into());
                    };
                    for (field, value) in fields {
                        let ty = self
                            .field_path_type(*owner, &[*field])
                            .ok_or("initializer field belongs to different storage")?;
                        self.check_value_transfer(ty, *value)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}
