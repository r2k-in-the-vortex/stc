//! Value transfers outside ordinary assignments and call bindings.
use crate::{DefKind, ExprId, HirCrate, StmtKindHir, Ty, TyId};

impl HirCrate {
    pub(crate) fn check_implicit_transfers(&self) -> Result<(), String> {
        self.check_alias_transfers()?;
        let check = |kind: &str, ty: TyId, id: Option<ExprId>| {
            if let Some(value) = id {
                self.check_value_transfer(ty, value)
                    .map_err(|reason| format!("{kind} expression {value:?}: {reason}"))?;
            }
            Ok::<(), String>(())
        };
        for def in &self.defs {
            match &def.kind {
                DefKind::Global { ty, init, .. } => check("global initializer", *ty, *init)?,
                DefKind::Program { var_access, .. } => self.check_access_paths(var_access)?,
                DefKind::Configuration { config } => {
                    self.check_access_paths(&config.var_access)?;
                    for resource in &config.resources {
                        self.check_access_paths(&resource.var_access)?;
                    }
                    for item in &config.config_inits {
                        self.check_config_path(item)?;
                        check("configuration initializer", item.ty, item.init)?;
                    }
                }
                _ => {}
            }
        }
        for field in &self.fields {
            check("field initializer", field.ty, field.init)?;
        }
        for local in &self.locals {
            if let Some(global) = local.external_target
                && !matches!(self.def(global).kind, DefKind::Global {ty,..} if ty == local.ty && ty != self.types.error())
            {
                return Err("VAR_EXTERNAL disagrees with global storage".into());
            }
            check("local initializer", local.ty, local.init)?;
        }
        for param in &self.params {
            check("parameter default", param.ty, param.default)?;
        }
        for stmt in &self.stmts {
            if let StmtKindHir::For {
                var,
                start,
                end,
                step,
                ..
            } = stmt.kind
            {
                let control = self.expr(var);
                if self.writable_type(var) != Some(control.ty)
                    || !matches!(self.types.get(self.scalar_base(control.ty)), Ty::Int(_))
                {
                    return Err("FOR control type disagrees with integer storage".into());
                }
                for (kind, value) in [("FOR start", start), ("FOR end", end), ("FOR step", step)] {
                    check(kind, control.ty, Some(value))?;
                }
            }
        }
        Ok(())
    }
}
