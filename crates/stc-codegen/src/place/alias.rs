//! D-304. Internal aggregate VAR_IN_OUT arguments carry two SSA pointers.
//! Exactly one is non-null. Neither the view nor its table may escape.
use super::*;

impl Lowerer<'_> {
    pub(crate) fn uses_alias_view(&self, ty: TyId) -> Res<bool> {
        Ok(!self.types.is_single_root(ty)?
            && !self.types.facts(ty)?.is_object()
            && !matches!(
                self.types.category(ty)?,
                TypeCategory::Array {
                    conformant: true,
                    ..
                }
            ))
    }

    pub(crate) fn alias_type() -> IrType {
        IrType::Agg("{ ptr, ptr }".into())
    }

    pub(super) fn alias_cursor(
        &mut self,
        f: &mut Function,
        info: &BodyInfo,
        actual: ExprId,
    ) -> Res<Cursor> {
        let ty = self.hir.expr(actual).ty;
        Ok(if self.types.facts(ty)?.scalar().is_some() {
            let pointer = self.alias_address(f, info, actual)?;
            Cursor::Contiguous {
                ty,
                pointer,
                direct: None,
                dim: 0,
            }
        } else if let Some(pointer) = self.pointer_place_address(f, info, actual)? {
            Cursor::Contiguous {
                ty,
                pointer,
                direct: None,
                dim: 0,
            }
        } else {
            let path = self
                .collect_place(actual)
                .ok_or_else(|| CodegenError::internal("alias requires a place"))?;
            self.walk_place_cursor(f, info, &path)?
                .ok_or_else(|| CodegenError::internal("alias has no storage"))?
        })
    }

    fn alias_leaves(&self, ty: TyId) -> Res<Vec<crate::types::RootLeaf>> {
        self.types.root_leaves(ty, "ALIAS", RetainPolicy::None)
    }

    pub(super) fn alias_ordinal(&self, ty: TyId, prefix: &[RootSegment]) -> Res<usize> {
        self.alias_leaves(ty)?
            .iter()
            .position(|leaf| leaf.segments.starts_with(prefix))
            .ok_or_else(|| CodegenError::internal("missing aggregate alias field"))
    }

    /// Existing instance tables can be sliced when their layout is exactly
    /// the expected traversal order. Otherwise gather pointers, never values.
    pub(super) fn alias_table(
        &mut self,
        f: &mut Function,
        info: &BodyInfo,
        ty: TyId,
        cursor: &Cursor,
    ) -> Res<Value> {
        let leaves = self.alias_leaves(ty)?;
        let existing = match cursor {
            Cursor::Table {
                table,
                segments,
                ordinals,
                ..
            } => Some((table, segments, ordinals.clone())),
            Cursor::Object {
                object, segments, ..
            } => Some((
                &object.table,
                segments,
                self.object_ordinals_for(object.def)?,
            )),
            _ => None,
        };
        if let Some((table, prefix, ordinals)) = existing {
            let ordinal = |leaf: &crate::types::RootLeaf| {
                let mut path = prefix.clone();
                path.extend_from_slice(&leaf.segments);
                ordinals.get(&path).copied().map(|v| v as usize)
            };
            if let Some(first) = leaves.first().and_then(ordinal)
                && leaves
                    .iter()
                    .enumerate()
                    .all(|(i, l)| ordinal(l) == Some(first + i))
            {
                return Ok(f.gep("ptr", table, &[format!("i64 {first}")], true));
            }
        }
        let table = f.entry_alloca(&format!("[{} x ptr]", leaves.len()));
        for (i, leaf) in leaves.iter().enumerate() {
            let addr = self.cursor_leaf_pointer(
                f,
                info,
                cursor,
                &leaf.segments,
                leaf.class_handle.is_some(),
            )?;
            self.write_record_entry_cursor(f, &table, i, &addr.pointer);
        }
        Ok(table)
    }

    pub(crate) fn aggregate_alias(
        &mut self,
        f: &mut Function,
        info: &BodyInfo,
        actual: ExprId,
    ) -> Res<Value> {
        let ty = self.hir.expr(actual).ty;
        let cursor = self.alias_cursor(f, info, actual)?;
        let (base, table) = match cursor {
            Cursor::Alias { base, table, .. } => (base, table),
            Cursor::Contiguous { pointer, .. } => (pointer, Value::null_ptr()),
            _ => (Value::null_ptr(), self.alias_table(f, info, ty, &cursor)?),
        };
        let view = Self::alias_type();
        let value = f.insert_value_at(&Value::zero(view.clone()), &base, &[0], view.clone());
        Ok(f.insert_value_at(&value, &table, &[1], view))
    }

    /// Never dereference the inactive table. A speculative GEP from a null
    /// contiguous base is discarded on the split edge.
    pub(super) fn alias_leaf(
        f: &mut Function,
        base: &Value,
        contiguous: Value,
        slot: Value,
    ) -> Value {
        let split = f.icmp("eq", base, &Value::null_ptr());
        let previous = f.current_label().to_owned();
        let lookup = f.next_block_label();
        let join = f.next_block_label();
        f.cond_branch(&split, &lookup, &join);
        f.start_block(&lookup);
        let indirect = f.load(IrType::Ptr, &slot, Some(8));
        f.branch(&join);
        f.start_block(&join);
        f.phi(IrType::Ptr, &[(contiguous, previous), (indirect, lookup)])
    }

    /// Project both representations with a single checked index. Subtrees
    /// occupy consecutive entries in the type's leaf traversal.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn alias_step(
        &mut self,
        f: &mut Function,
        info: &BodyInfo,
        ty: TyId,
        base: Value,
        table: Value,
        dim: usize,
        step: &PlaceStep,
        last: bool,
        span: Span,
    ) -> Res<Cursor> {
        let (next, dim, pointer, slot) = match step {
            PlaceStep::Field(field) => {
                let prefix = [RootSegment::Field(*field)];
                let index = self.alias_ordinal(ty, &prefix)?;
                let slot = f.gep("ptr", &table, &[format!("i64 {index}")], false);
                let pointer = self.aggregate_pointer(f, ty, &base, &prefix)?;
                (self.hir.field(*field).ty, 0, pointer, slot)
            }
            PlaceStep::Index(index) => {
                let bound = self.array_dim_at(ty, dim)?;
                let delta = self.bounds_checked_index(f, info, *index, &bound, span)?;
                let (next, next_dim) = self.array_advance(ty, dim)?;
                let (element, dims, _) = self.types.array_info(ty)?;
                let stride = dims
                    .iter()
                    .skip(dim + 1)
                    .try_fold(self.alias_leaves(element)?.len() as u64, |size, d| {
                        size.checked_mul(d.length)
                    })
                    .ok_or_else(|| CodegenError::internal("alias array stride overflow"))?;
                let pointer = f.gep(
                    &self.array_tail_type(ty, dim)?,
                    &base,
                    &["i64 0".into(), format!("i64 {delta}")],
                    false,
                );
                let offset = f.binop(
                    "mul",
                    &Value {
                        ty: IrType::Int(64),
                        repr: delta,
                    },
                    &Value::int(64, i128::from(stride)),
                );
                let slot = f.gep("ptr", &table, &[offset.render()], false);
                (next, next_dim, pointer, slot)
            }
        };
        if dim == 0 && self.types.is_single_root(next)? {
            let pointer = Self::alias_leaf(f, &base, pointer, slot);
            return self.value_cursor(f, info, next, pointer, last, 0, span);
        }
        let split = f.icmp("eq", &base, &Value::null_ptr());
        let base = f.select(&split, &Value::null_ptr(), &pointer);
        let table = f.select(&split, &slot, &Value::null_ptr());
        Ok(Cursor::Alias {
            ty: next,
            base,
            table,
            dim,
        })
    }

    /// Aggregate FB in-outs retain an optional contiguous address before
    /// the invocation table. Number slots from the end, base class first,
    /// so SUPER sees the same offsets. Persistent records have no prefix.
    pub(crate) fn fb_alias_fields(&self, def: DefId) -> Res<Vec<FieldId>> {
        let mut fields = Vec::new();
        for leaf in &self
            .objects
            .get(&def)
            .ok_or_else(|| CodegenError::internal("missing FB layout"))?
            .leaves
        {
            if let Some(RootSegment::Field(field)) = leaf.segments.first()
                && fields.last() != Some(field)
                && self.hir.field(*field).direction() == Some(stc_hir::ArgDirection::InOut)
                && self.uses_alias_view(self.hir.field(*field).ty)?
            {
                fields.push(*field);
            }
        }
        Ok(fields)
    }

    pub(crate) fn fb_invocation_table(
        &self,
        f: &mut Function,
        def: DefId,
        table: &Value,
        record: &Value,
        n: usize,
    ) -> Res<Value> {
        let fields = self.fb_alias_fields(def)?;
        let storage = f.entry_alloca(&format!("[{} x ptr]", n + fields.len()));
        let local = f.gep("ptr", &storage, &[format!("i64 {}", fields.len())], true);
        for i in 0..fields.len() {
            let base = Self::fb_alias_base(f, record, table, i);
            let dest = f.gep("ptr", &local, &[format!("i64 -{}", i + 1)], true);
            f.store(&base, &dest, Some(8));
        }
        Ok(local)
    }

    fn fb_alias_base(f: &mut Function, record: &Value, table: &Value, index: usize) -> Value {
        let persistent = Self::object_table_pointer(f, record);
        let active = f.icmp("ne", table, &persistent);
        let prefix = f.gep("ptr", table, &[format!("i64 -{}", index + 1)], false);
        // Read a valid entry even for an unbound method invocation.
        let slot = f.select(&active, &prefix, table);
        let value = f.load(IrType::Ptr, &slot, Some(8));
        f.select(&active, &value, &Value::null_ptr())
    }

    pub(super) fn fb_alias_cursor(
        &mut self,
        f: &mut Function,
        info: &BodyInfo,
        path: &PlacePath,
    ) -> Res<Option<Cursor>> {
        let (PlaceBase::This(owner), Some(PlaceStep::Field(field))) =
            (&path.base, path.steps.first())
        else {
            return Ok(None);
        };
        let data = self.hir.field(*field);
        if data.direction() != Some(stc_hir::ArgDirection::InOut)
            || !self.uses_alias_view(data.ty)?
        {
            return Ok(None);
        }
        let (Some(record), Some(fields)) = (&info.handle, &info.fields) else {
            return Ok(None);
        };
        let Some(index) = self
            .fb_alias_fields(*owner)?
            .iter()
            .position(|x| x == field)
        else {
            return Ok(None);
        };
        let base = Self::fb_alias_base(f, record, &fields.pointer, index);
        let start = fields
            .ordinals
            .iter()
            .filter(|(path, _)| path.first() == Some(&RootSegment::Field(*field)))
            .map(|(_, n)| *n)
            .min()
            .ok_or_else(|| CodegenError::internal("FB alias has no leaf addresses"))?;
        let slot = f.gep("ptr", &fields.pointer, &[format!("i64 {start}")], true);
        let split = f.icmp("eq", &base, &Value::null_ptr());
        let table = f.select(&split, &slot, &Value::null_ptr());
        Ok(Some(Cursor::Alias {
            ty: data.ty,
            base,
            table,
            dim: 0,
        }))
    }
}
