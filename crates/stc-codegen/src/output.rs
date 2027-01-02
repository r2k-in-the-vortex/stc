//! D-301: capture scalar destinations once, and convert before committing.
use crate::CodegenError;
use crate::expr::{BodyInfo, Res, storage_to_value, to_storage, value_bits};
use crate::ir::{Function, Value};
use crate::layout::ScalarKind;
use crate::place::ResolvedPointer;
use crate::unit::Lowerer;
use stc_hir::{ArgHir, ExprId, ExprKindHir, PlaceHir, TyId};
use stc_span::Span;

/// Address of the containing storage. A selected bit must be merged with
/// the *current* word after the call, since another output may share it.
pub(crate) struct OutputAddress {
    pub pointer: ResolvedPointer,
    ty: TyId,
    bit: Option<u16>,
}

impl OutputAddress {
    pub fn addressable(&self) -> bool {
        self.bit.is_none() && self.pointer.direct.is_none()
    }
}

impl Lowerer<'_> {
    /// An alias needs independently addressable storage, including whole
    /// process-image values. Packed bits cannot be passed as pointers.
    pub(crate) fn alias_address(
        &mut self,
        f: &mut Function,
        info: &BodyInfo,
        id: ExprId,
    ) -> Res<Value> {
        let addr = self.output_address(f, info, id)?;
        let kind = self.types.scalar_kind(addr.ty, self.hir.expr(id).span)?;
        if addr.bit.is_some() || (addr.pointer.direct.is_some() && kind == ScalarKind::Bool) {
            return Err(CodegenError::internal("packed bit passed as VAR_IN_OUT"));
        }
        Ok(addr.pointer.pointer)
    }

    pub(crate) fn output_address(
        &mut self,
        f: &mut Function,
        info: &BodyInfo,
        id: ExprId,
    ) -> Res<OutputAddress> {
        let (base, bit) = match self.hir.expr(id).kind {
            ExprKindHir::Place(PlaceHir::BitField { base, bit }) => (base, Some(bit)),
            _ => (id, None),
        };
        let expr = self.hir.expr(base).clone();
        let ty = expr.ty;
        let pointer = match expr.kind {
            ExprKindHir::Place(PlaceHir::Direct(address)) => {
                Self::reject_input_write(&address, expr.span)?;
                let kind = self.types.scalar_kind(ty, expr.span)?;
                ResolvedPointer {
                    pointer: self.image_service_pointer(f, info, &address, kind)?,
                    direct: Some(address),
                }
            }
            ExprKindHir::Place(PlaceHir::Deref(reference)) => ResolvedPointer {
                pointer: self.deref_pointer(f, info, reference, expr.span)?,
                direct: None,
            },
            _ => {
                if let Some(ptr) = self.pointer_place_address(f, info, base)? {
                    ResolvedPointer {
                        pointer: ptr,
                        direct: None,
                    }
                } else {
                    let path = self
                        .collect_place(base)
                        .ok_or_else(|| CodegenError::internal("expected an output place"))?;
                    self.resolve_place_pointer(f, info, &path)?
                        .ok_or_else(|| CodegenError::internal("scalar output has no address"))?
                }
            }
        };
        Ok(OutputAddress { pointer, ty, bit })
    }

    pub(crate) fn read_output(
        &mut self,
        f: &mut Function,
        addr: &OutputAddress,
        span: Span,
    ) -> Res<Value> {
        let raw = self.read_leaf(f, &addr.pointer, addr.ty)?;
        let kind = self.types.scalar_kind(addr.ty, span)?;
        if let Some(bit) = addr.bit
            && kind != ScalarKind::Bool
        {
            let bits = value_bits(kind);
            let masked = f.binop("and", &raw, &Value::int(bits, 1i128 << bit));
            return Ok(f.icmp("ne", &masked, &Value::int(bits, 0)));
        }
        Ok(storage_to_value(f, &raw, kind))
    }

    pub(crate) fn commit_output(
        &mut self,
        f: &mut Function,
        info: &BodyInfo,
        arg: &ArgHir,
        value: Value,
        addr: Option<&OutputAddress>,
    ) -> Res<()> {
        let target = arg
            .target
            .ok_or_else(|| CodegenError::internal("missing output destination"))?;
        let span = self.hir.expr(target).span;
        let transfer = self
            .hir
            .output_transfer(arg)
            .ok_or_else(|| CodegenError::internal("invalid output transfer"))?;
        let (src, dst) = (transfer.src, transfer.dst);
        let mut value = match (
            self.types.facts(src)?.scalar(),
            self.types.facts(dst)?.scalar(),
        ) {
            (Some(from), Some(to)) => self.cast_value(f, value, from, to, span)?,
            _ if src == dst => value,
            _ => self.lower_aggregate_cast(f, info, value, src, dst, None, span)?,
        };
        if arg.negated {
            value = f.binop("xor", &value, &Value::bool(true));
        }
        if let Some(addr) = addr {
            let kind = self.types.scalar_kind(addr.ty, span)?;
            let raw = if let Some(bit) = addr.bit
                && kind != ScalarKind::Bool
            {
                let old = self.read_leaf(f, &addr.pointer, addr.ty)?;
                let bits = value_bits(kind);
                let mask = Value::int(bits, 1i128 << bit);
                let clear = f.binop("and", &old, &Value::int(bits, !(1i128 << bit)));
                let set = f.binop("or", &clear, &mask);
                f.select(&value, &set, &clear)
            } else {
                to_storage(f, &value, kind)
            };
            return self.write_leaf(f, &addr.pointer, addr.ty, raw);
        }
        self.write_place(f, info, target, value)
    }
}
