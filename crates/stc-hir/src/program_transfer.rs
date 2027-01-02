//! D-300. PROGRAM connections keep their syntactic order. The read operand
//! carries any required conversion, leaving the write operand a place.

use crate::{
    ArgDirection, BindingHir, CastKind, DefId, DefKind, ExprId, ExprKindHir, HirCrate, PlaceHir,
};

impl BindingHir {
    /// Read this value before writing the destination.
    #[must_use]
    pub fn value(&self) -> ExprId {
        if self.output {
            self.target
        } else {
            self.source
        }
    }

    /// The place that receives the checked value.
    #[must_use]
    pub fn destination(&self) -> ExprId {
        if self.output {
            self.source
        } else {
            self.target
        }
    }
}

impl HirCrate {
    /// Check the PROGRAM side of a connection, including selectors within
    /// an input or output. Only the root field determines its direction.
    #[must_use]
    pub fn program_formal_matches(&self, program: DefId, mut id: ExprId, output: bool) -> bool {
        let DefKind::Program { fields, .. } = &self.def(program).kind else {
            return false;
        };
        let direction = if output {
            ArgDirection::Output
        } else {
            ArgDirection::Input
        };
        for _ in 0..self.exprs.len() {
            let ExprKindHir::Place(place) = &self.expr(id).kind else {
                return false;
            };
            if self.place_type(place) != Some(self.expr(id).ty) {
                return false;
            }
            match *place {
                PlaceHir::Field { base, field } if matches!(self.expr(base).kind, ExprKindHir::Place(PlaceHir::This(p)) if p == program) =>
                {
                    return self.field(field).owner == program
                        && fields.contains(&field)
                        && self.field(field).direction() == Some(direction);
                }
                PlaceHir::Field { base, .. }
                | PlaceHir::Index { base, .. }
                | PlaceHir::BitField { base, .. } => id = base,
                _ => return false,
            }
        }
        false
    }

    pub(crate) fn check_program_transfers(&self) -> Result<(), String> {
        for def in &self.defs {
            let DefKind::Configuration { config } = &def.kind else {
                continue;
            };
            for instance in config
                .resources
                .iter()
                .flat_map(|resource| &resource.programs)
            {
                for (index, binding) in instance.bindings.iter().enumerate() {
                    // The left side of an output connection has no source
                    // syntax for a cast. Only sema can insert one here.
                    let formal = match self.expr(binding.target).kind {
                        ExprKindHir::Cast {
                            operand,
                            kind: CastKind::Implicit,
                            ..
                        } if binding.output => operand,
                        _ => binding.target,
                    };
                    if !self.program_formal_matches(instance.program, formal, binding.output) {
                        return Err(format!(
                            "PROGRAM binding {index}: invalid formal or direction"
                        ));
                    }
                    let dst = self.writable_type(binding.destination()).ok_or_else(|| {
                        format!("PROGRAM binding {index}: invalid or read-only destination")
                    })?;
                    self.check_value_transfer(dst, binding.value())
                        .map_err(|reason| format!("PROGRAM binding {index}: {reason}"))?;
                }
            }
        }
        Ok(())
    }
}
