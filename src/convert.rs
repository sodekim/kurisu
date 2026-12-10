//! IR-A -> IR-B. The only A->B conversion point.

use std::collections::BTreeMap;

use crate::diag::{DiagCode, DiagError, Stage};
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::cfg::{BlockId, Cfg, Term};
use crate::ir::region::{Region, RegionArena};
use crate::ir::table::{TypeTable, VarInfo, VarTable};
use crate::ir::value::{
    CtorHead, EffectMask, LocalId, MethodRefForm, Value, ValueArena, ValueId, ValueOp,
};
use crate::model::{ClassRef, TypeRef};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Plan {
    Inline,
    Materialize,
    Phi,
    Emit,
    Drop,
}

pub(crate) fn convert(
    cfg: &Cfg,
    values: &ValueArena,
    types: &TypeTable,
    vars: &VarTable,
    arena: &RegionArena,
    ctor_head: Option<&CtorHead>,
) -> Result<Body, DiagError> {
    let mut converter = Converter::new(cfg, values, types, vars, ctor_head);
    converter.plan_values();
    let mut stmts = Vec::new();
    if let Some(head) = ctor_head {
        let args = head
            .args
            .iter()
            .map(|value| converter.expr(*value))
            .collect::<Result<Vec<_>, _>>()?;
        stmts.push(Stmt::CtorCall {
            target: head.target,
            args,
        });
    }
    for id in 0..converter.values.values.len() {
        if converter.plans.get(id) != Some(&Plan::Phi) {
            continue;
        }
        let value = &converter.values.values[id];
        let local = converter
            .temps
            .get(id)
            .copied()
            .flatten()
            .ok_or_else(|| internal("phi without a target local"))?;
        stmts.push(Stmt::VarDecl {
            local,
            ty: value.ty,
            init: None,
        });
    }
    if !arena.regions.is_empty() {
        let root = crate::ir::RegionId(arena.regions.len() as u32 - 1);
        converter.emit_region(root, arena, &mut stmts)?;
    }
    Ok(Body {
        root: Stmt::Seq(stmts),
        types: converter.types,
        vars: converter.vars,
    })
}

/// Placeholder constructor body: `super()/this()` plus a driver-appended
/// throw. Only zero-argument heads are representable without the value graph
/// from the failed lift; non-empty heads are a class-level failure.
pub(crate) fn ctor_stub(head: &CtorHead) -> Result<Body, DiagError> {
    if !head.args.is_empty() {
        return Err(DiagError::new(
            Stage::Convert,
            DiagCode::CtorUnrepresentable,
            "constructor head has arguments but its body could not be lifted",
        ));
    }
    Ok(Body {
        root: Stmt::Seq(vec![Stmt::CtorCall {
            target: head.target,
            args: Vec::new(),
        }]),
        types: TypeTable::default(),
        vars: VarTable::default(),
    })
}

struct Converter<'a> {
    cfg: &'a Cfg,
    values: &'a ValueArena,
    types: TypeTable,
    vars: VarTable,
    uses: Vec<u32>,
    use_bcis: Vec<Vec<u32>>,
    plans: Vec<Plan>,
    temps: Vec<Option<LocalId>>,
    stores: BTreeMap<u16, Vec<u32>>,
    barriers: Vec<(u32, u32)>,
    next_temp_slot: u16,
    /// Per lambda value: one optional synthetic local per capture value.
    /// Present only when the capture must be evaluated at the creation point
    /// (non-trivial expression, or a local that is reassigned later).
    capture_temps: Vec<Vec<Option<LocalId>>>,
}

impl<'a> Converter<'a> {
    fn new(
        cfg: &'a Cfg,
        values: &'a ValueArena,
        types: &TypeTable,
        vars: &VarTable,
        ctor_head: Option<&'a CtorHead>,
    ) -> Self {
        let mut use_bcis = vec![Vec::new(); values.values.len()];
        for value in &values.values {
            for arg in &value.args {
                push_use(&mut use_bcis, *arg, value.bci);
            }
            if let ValueOp::Phi(args) = &value.op {
                for (_, arg) in args {
                    push_use(&mut use_bcis, *arg, value.bci);
                }
            }
        }
        for block in &cfg.blocks {
            match &block.term {
                Term::Return(Some(value))
                | Term::Throw(value)
                | Term::Branch { cond: value, .. } => {
                    push_use(&mut use_bcis, *value, block.end_pc);
                }
                _ => {}
            }
        }
        if let Some(head) = ctor_head {
            for arg in &head.args {
                push_use(&mut use_bcis, *arg, 0);
            }
        }
        let mut stores: BTreeMap<u16, Vec<u32>> = BTreeMap::new();
        let mut barriers = Vec::new();
        for (id, value) in values.values.iter().enumerate() {
            if let ValueOp::LocalPut(local) = &value.op {
                stores.entry(local.slot).or_default().push(value.bci);
            }
            if value.effects.move_barrier() {
                barriers.push((value.bci, id as u32));
            }
        }
        for entries in stores.values_mut() {
            entries.sort_unstable();
            entries.dedup();
        }
        barriers.sort_unstable();
        let next_temp_slot = vars
            .vars
            .iter()
            .map(|info| info.local.slot)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        Self {
            cfg,
            values,
            types: types.clone(),
            vars: vars.clone(),
            uses: values.uses.clone(),
            use_bcis,
            plans: vec![Plan::Inline; values.values.len()],
            temps: vec![None; values.values.len()],
            stores,
            barriers,
            next_temp_slot,
            capture_temps: vec![Vec::new(); values.values.len()],
        }
    }

    fn plan_values(&mut self) {
        for id in 0..self.values.values.len() {
            let value = &self.values.values[id];
            let uses = self.uses.get(id).copied().unwrap_or(0);
            let plan = match &value.op {
                ValueOp::Phi(_) => {
                    if uses == 0 {
                        Plan::Drop
                    } else {
                        Plan::Phi
                    }
                }
                ValueOp::LocalPut(_)
                | ValueOp::FieldPut { .. }
                | ValueOp::ArrayStore
                | ValueOp::MonitorEnter
                | ValueOp::MonitorExit => Plan::Emit,
                ValueOp::Invoke { .. } if value.effects == EffectMask::PURE => Plan::Drop,
                ValueOp::Invoke { .. } if self.is_void(value.ty) => {
                    if uses == 0 {
                        Plan::Emit
                    } else {
                        Plan::Materialize
                    }
                }
                ValueOp::LocalGet(local) => {
                    if uses == 0 {
                        Plan::Drop
                    } else if self.local_read_crosses_store(id, local.slot, value.bci) {
                        Plan::Materialize
                    } else {
                        Plan::Inline
                    }
                }
                _ if uses == 0 => {
                    if value.effects == EffectMask::PURE {
                        Plan::Drop
                    } else {
                        Plan::Materialize
                    }
                }
                ValueOp::Const(_) => Plan::Inline,
                _ if uses == 1 && self.move_is_legal(id) => Plan::Inline,
                _ if is_cheap(&value.op) && value.effects == EffectMask::PURE => Plan::Inline,
                _ => Plan::Materialize,
            };
            self.plans[id] = plan;
            if matches!(plan, Plan::Materialize | Plan::Phi) {
                self.materialize(id);
            }
        }
        self.plan_capture_temps();
    }

    /// A captured value is evaluated once, at the lambda creation point
    /// (ADR 0008 §4). Local reads can be substituted as long as the local is
    /// not written again; anything else must be materialized into a synthetic
    /// temporary declared right before the lambda's own declaration.
    fn plan_capture_temps(&mut self) {
        for id in 0..self.values.values.len() {
            if !matches!(self.values.values[id].op, ValueOp::Lambda(_)) {
                continue;
            }
            let bci = self.values.values[id].bci;
            let args = self.values.values[id].args.clone();
            let mut temps = Vec::with_capacity(args.len());
            let mut needed = false;
            for arg in &args {
                if self.capture_needs_temp(*arg, bci) {
                    let local = self.new_temp(*arg);
                    temps.push(Some(local));
                    needed = true;
                } else {
                    temps.push(None);
                }
            }
            if needed {
                self.capture_temps[id] = temps;
                if self.plans.get(id) != Some(&Plan::Materialize) {
                    self.plans[id] = Plan::Materialize;
                    self.materialize(id);
                }
            }
        }
    }

    fn capture_needs_temp(&self, arg: ValueId, lambda_bci: u32) -> bool {
        let Some(value) = self.values.get(arg) else {
            return true;
        };
        match &value.op {
            ValueOp::Const(_) => false,
            ValueOp::LocalGet(local) => self
                .stores
                .get(&local.slot)
                .is_some_and(|stores| stores.iter().any(|store| *store > lambda_bci)),
            _ => true,
        }
    }

    fn new_temp(&mut self, value: ValueId) -> LocalId {
        let local = LocalId::new(self.next_temp_slot, 0);
        self.next_temp_slot = self.next_temp_slot.saturating_add(1);
        let ty = self
            .values
            .get(value)
            .map(|value| value.ty)
            .unwrap_or_else(|| crate::ir::TypeVarId(0));
        let bci = self.values.get(value).map(|value| value.bci);
        self.vars.insert(VarInfo {
            local,
            name: None,
            ty,
            decl_bci: bci,
            range: None,
            is_param: false,
            is_this: false,
            synthetic: true,
        });
        local
    }

    fn materialize(&mut self, id: usize) {
        let local = LocalId::new(self.next_temp_slot, 0);
        self.next_temp_slot = self.next_temp_slot.saturating_add(1);
        let ty = self.values.values[id].ty;
        self.vars.insert(VarInfo {
            local,
            name: None,
            ty,
            decl_bci: Some(self.values.values[id].bci),
            range: None,
            is_param: false,
            is_this: false,
            synthetic: true,
        });
        self.temps[id] = Some(local);
    }

    fn is_void(&self, ty: crate::ir::TypeVarId) -> bool {
        self.types.resolved(ty).is_void()
    }

    fn local_read_crosses_store(&self, id: usize, slot: u16, bci: u32) -> bool {
        let last_use = self
            .use_bcis
            .get(id)
            .into_iter()
            .flatten()
            .copied()
            .max()
            .unwrap_or(bci);
        self.stores.get(&slot).is_some_and(|stores| {
            stores
                .iter()
                .any(|store| *store > bci && *store <= last_use)
        })
    }

    fn move_is_legal(&self, id: usize) -> bool {
        let value = &self.values.values[id];
        let Some(use_bcis) = self.use_bcis.get(id) else {
            return false;
        };
        match use_bcis.as_slice() {
            [use_bci] => {
                if *use_bci < value.bci {
                    return false;
                }
                !self.barriers.iter().any(|(bci, barrier)| {
                    *barrier != id as u32 && *bci > value.bci && *bci < *use_bci
                })
            }
            _ => false,
        }
    }

    fn expr(&self, id: ValueId) -> Result<Expr, DiagError> {
        if let Some(local) = self
            .temps
            .get(id.0 as usize)
            .copied()
            .flatten()
            .filter(|_| {
                matches!(
                    self.plans.get(id.0 as usize),
                    Some(Plan::Materialize | Plan::Phi)
                )
            })
        {
            let ty = self.values.values[id.0 as usize].ty;
            return Ok(Expr::new(
                ExprKind::Local(local),
                ty,
                self.values.values[id.0 as usize].bci,
            ));
        }
        self.build_expr(id)
    }

    fn build_expr(&self, id: ValueId) -> Result<Expr, DiagError> {
        let Some(value) = self.values.get(id) else {
            return Err(internal("missing value"));
        };
        let arg_expr = |index: usize| -> Result<Expr, DiagError> {
            let arg = value
                .args
                .get(index)
                .copied()
                .ok_or_else(|| internal("missing value argument"))?;
            self.expr(arg)
        };
        let kind = match &value.op {
            ValueOp::Const(constant) => ExprKind::Const(constant.clone()),
            ValueOp::LocalGet(local) => ExprKind::Local(*local),
            ValueOp::LocalPut(_) => return Err(internal("local write used as an expression")),
            ValueOp::FieldGet {
                owner,
                name,
                desc,
                is_static,
            } => ExprKind::FieldGet {
                target: if *is_static {
                    None
                } else {
                    Some(Box::new(arg_expr(0)?))
                },
                owner: owner.clone(),
                name: name.clone(),
                desc: desc.clone(),
                is_static: *is_static,
            },
            ValueOp::FieldPut { .. } => return Err(internal("field write used as an expression")),
            ValueOp::ArrayLoad => ExprKind::ArrayLoad {
                array: Box::new(arg_expr(0)?),
                index: Box::new(arg_expr(1)?),
            },
            ValueOp::ArrayStore => return Err(internal("array write used as an expression")),
            ValueOp::NewArray { array } => {
                let dims = value
                    .args
                    .iter()
                    .map(|arg| self.expr(*arg))
                    .collect::<Result<Vec<_>, _>>()?;
                ExprKind::NewArray {
                    elem: array.clone(),
                    dims,
                }
            }
            ValueOp::Invoke {
                kind,
                owner,
                name,
                desc,
            } => {
                let args = value
                    .args
                    .iter()
                    .map(|arg| {
                        let expr = self.expr(*arg)?;
                        Ok(match self.arg_cast_target(*arg) {
                            Some(target) => {
                                let ty = expr.ty;
                                let bci = expr.bci;
                                Expr::new(
                                    ExprKind::Cast {
                                        value: Box::new(expr),
                                        to: target,
                                    },
                                    ty,
                                    bci,
                                )
                            }
                            None => expr,
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                ExprKind::Invoke {
                    kind: kind.clone(),
                    owner: owner.clone(),
                    name: name.clone(),
                    desc: desc.clone(),
                    args,
                }
            }
            ValueOp::New(class) => ExprKind::New(class.clone()),
            ValueOp::Cast(to) => {
                let inner = arg_expr(0)?;
                // The use-site re-cast to the first bound of an intersection
                // cast is redundant: the intersection type already satisfies it.
                if let ExprKind::Cast {
                    to: TypeRef::Intersection(parts),
                    ..
                } = &inner.kind
                {
                    if parts.first().is_some_and(|first| first == to) {
                        return Ok(inner);
                    }
                }
                // javac lowers `(Runnable & Serializable) () -> ...` to an
                // indy typed Runnable plus a `checkcast Serializable`. Printing
                // that as `(Serializable) lambda` names no functional
                // interface, so the two casts become one intersection cast.
                let to = match &inner.kind {
                    ExprKind::Lambda { .. } | ExprKind::MethodRef { .. }
                        if self.types.resolved(inner.ty) != *to =>
                    {
                        TypeRef::Intersection(vec![self.types.resolved(inner.ty), to.clone()])
                    }
                    _ => to.clone(),
                };
                ExprKind::Cast {
                    value: Box::new(inner),
                    to,
                }
            }
            ValueOp::BinOp(op) => ExprKind::BinOp {
                op: *op,
                lhs: Box::new(arg_expr(0)?),
                rhs: Box::new(arg_expr(1)?),
            },
            ValueOp::UnOp(op) => ExprKind::UnOp {
                op: *op,
                value: Box::new(arg_expr(0)?),
            },
            ValueOp::InstanceOf(ty) => ExprKind::InstanceOf {
                value: Box::new(arg_expr(0)?),
                ty: ty.clone(),
            },
            ValueOp::Length => ExprKind::Length(Box::new(arg_expr(0)?)),
            ValueOp::MonitorEnter | ValueOp::MonitorExit => {
                return Err(internal("monitor used as an expression"))
            }
            ValueOp::Lambda(lambda) => {
                let captures = value
                    .args
                    .iter()
                    .enumerate()
                    .map(|(index, arg)| {
                        let temp = self
                            .capture_temps
                            .get(id.0 as usize)
                            .and_then(|temps| temps.get(index))
                            .copied()
                            .flatten();
                        match temp {
                            Some(local) => {
                                let ty = self
                                    .values
                                    .get(*arg)
                                    .map(|value| value.ty)
                                    .unwrap_or(value.ty);
                                let bci = self
                                    .values
                                    .get(*arg)
                                    .map(|value| value.bci)
                                    .unwrap_or(value.bci);
                                Ok(Expr::new(ExprKind::Local(local), ty, bci))
                            }
                            None => self.expr(*arg),
                        }
                    })
                    .collect::<Result<Vec<_>, DiagError>>()?;
                let expr = Expr::new(
                    ExprKind::Lambda {
                        params: lambda.params.clone(),
                        body: Box::new(lambda.body.clone()),
                        captures,
                    },
                    value.ty,
                    value.bci,
                );
                let markers = lambda.markers.clone();
                return Ok(self.apply_markers(expr, &markers));
            }
            ValueOp::MethodRef(info) => {
                let receiver = if matches!(info.form, MethodRefForm::Bound | MethodRefForm::Super) {
                    Some(Box::new(arg_expr(0)?))
                } else {
                    None
                };
                let method_ref = Expr::new(
                    ExprKind::MethodRef {
                        form: info.form,
                        owner: info.owner.clone(),
                        name: info.name.clone(),
                        desc: info.desc.clone(),
                        receiver,
                    },
                    value.ty,
                    value.bci,
                );
                return Ok(self.apply_markers(method_ref, &info.markers));
            }
            ValueOp::Phi(_) => {
                return Err(DiagError::new(
                    Stage::Convert,
                    DiagCode::Unrepresentable,
                    "phi value on the straight-line path",
                ))
            }
        };
        Ok(Expr::new(kind, value.ty, value.bci))
    }

    /// `FLAG_MARKERS` needs the print-only intersection cast even outside
    /// argument positions; without it the serialization marker is lost.
    fn apply_markers(&self, expr: Expr, markers: &[ClassRef]) -> Expr {
        if markers.is_empty() {
            return expr;
        }
        let mut parts = vec![self.types.resolved(expr.ty)];
        parts.extend(markers.iter().map(|marker| TypeRef::Class(marker.clone())));
        let ty = expr.ty;
        let bci = expr.bci;
        Expr::new(
            ExprKind::Cast {
                value: Box::new(expr),
                to: TypeRef::Intersection(parts),
            },
            ty,
            bci,
        )
    }

    /// Argument positions of an `Invoke` need an explicit `(Iface)` cast for
    /// lambdas and method references (ADR 0008 §8); markers already produced
    /// an intersection cast and are left alone.
    fn arg_cast_target(&self, arg: ValueId) -> Option<TypeRef> {
        let value = self.values.get(arg)?;
        match &value.op {
            ValueOp::Lambda(lambda) if lambda.markers.is_empty() => {
                Some(self.types.resolved(value.ty))
            }
            ValueOp::MethodRef(info) if info.markers.is_empty() => {
                Some(self.types.resolved(value.ty))
            }
            _ => None,
        }
    }

    fn emit_region(
        &mut self,
        region_id: crate::ir::RegionId,
        arena: &RegionArena,
        out: &mut Vec<Stmt>,
    ) -> Result<(), DiagError> {
        let Some(region) = arena.get(region_id) else {
            return Err(internal("missing region"));
        };
        match region {
            Region::Seq(children) => {
                for child in children {
                    self.emit_region(*child, arena, out)?;
                }
                Ok(())
            }
            Region::Block(block) => self.emit_block(*block, out),
            Region::If {
                branch,
                then_,
                else_,
                follow: _,
            } => self.emit_if(*branch, *then_, *else_, arena, out),
            Region::Return(value) => {
                let expr = match value {
                    Some(value) => Some(self.expr(*value)?),
                    None => None,
                };
                out.push(Stmt::Return(expr));
                Ok(())
            }
            Region::Throw(value) => {
                out.push(Stmt::Throw(self.expr(*value)?));
                Ok(())
            }
        }
    }

    fn emit_if(
        &mut self,
        branch: BlockId,
        then_: crate::ir::RegionId,
        else_: Option<crate::ir::RegionId>,
        arena: &RegionArena,
        out: &mut Vec<Stmt>,
    ) -> Result<(), DiagError> {
        let Some(block) = self.cfg.block(branch) else {
            return Err(internal("missing if branch block"));
        };
        let Term::Branch {
            cond,
            if_true,
            if_false,
        } = block.term.clone()
        else {
            return Err(internal("if region does not start at a branch"));
        };
        self.emit_block_values(branch, out)?;
        self.emit_edge_assignments(branch, out)?;
        let then_entry = self.region_entry(then_, arena)?;
        let mut condition = self.expr(cond)?;
        if then_entry == if_false {
            condition = Expr::new(
                ExprKind::UnOp {
                    op: crate::model::UnOpKind::Not,
                    value: Box::new(condition.clone()),
                },
                condition.ty,
                condition.bci,
            );
        } else if then_entry != if_true {
            return Err(internal("if arm does not match a branch edge"));
        }
        let mut then_stmts = Vec::new();
        self.emit_region(then_, arena, &mut then_stmts)?;
        let else_stmts = match else_ {
            Some(region) => {
                let mut stmts = Vec::new();
                self.emit_region(region, arena, &mut stmts)?;
                Some(Box::new(Stmt::Seq(stmts)))
            }
            None => None,
        };
        out.push(Stmt::If {
            cond: condition,
            then_: Box::new(Stmt::Seq(then_stmts)),
            else_: else_stmts,
        });
        Ok(())
    }

    fn region_entry(
        &self,
        region_id: crate::ir::RegionId,
        arena: &RegionArena,
    ) -> Result<BlockId, DiagError> {
        let Some(region) = arena.get(region_id) else {
            return Err(internal("missing region"));
        };
        match region {
            Region::Block(block) => Ok(*block),
            Region::Seq(children) => children
                .first()
                .ok_or_else(|| internal("empty region seq"))
                .and_then(|child| self.region_entry(*child, arena)),
            Region::If { branch, .. } => Ok(*branch),
            Region::Return(_) | Region::Throw(_) => {
                Err(internal("terminal region cannot be an if arm"))
            }
        }
    }

    fn emit_block(&mut self, block_id: BlockId, out: &mut Vec<Stmt>) -> Result<(), DiagError> {
        let Some(block) = self.cfg.block(block_id) else {
            return Err(internal("missing block"));
        };
        self.emit_block_values(block_id, out)?;
        self.emit_edge_assignments(block_id, out)?;
        match &block.term {
            Term::Return(value) => {
                let expr = match value {
                    Some(value) => Some(self.expr(*value)?),
                    None => None,
                };
                out.push(Stmt::Return(expr));
            }
            Term::Throw(value) => out.push(Stmt::Throw(self.expr(*value)?)),
            Term::Goto(_) => {}
            Term::Branch { cond, .. } => {
                // Degenerate `if_true == if_false` is a Seq in the Region
                // tree. Keep the condition's evaluation by emitting an empty
                // `if` rather than dropping a possibly effectful test.
                out.push(Stmt::If {
                    cond: self.expr(*cond)?,
                    then_: Box::new(Stmt::Empty),
                    else_: None,
                });
            }
        }
        Ok(())
    }

    fn emit_block_values(
        &mut self,
        block_id: BlockId,
        out: &mut Vec<Stmt>,
    ) -> Result<(), DiagError> {
        let mut ids: Vec<(u32, u32)> = self
            .values
            .values
            .iter()
            .enumerate()
            .filter(|(_, value)| value.def_block == block_id)
            .map(|(index, value)| (value.bci, index as u32))
            .collect();
        ids.sort_unstable();
        for (_, id) in ids {
            let id = ValueId(id);
            let value = self
                .values
                .get(id)
                .ok_or_else(|| internal("missing value"))?;
            match self.plans.get(id.0 as usize).copied().unwrap_or(Plan::Drop) {
                Plan::Inline | Plan::Drop | Plan::Phi => {}
                Plan::Materialize => {
                    let local = self
                        .temps
                        .get(id.0 as usize)
                        .copied()
                        .flatten()
                        .ok_or_else(|| internal("materialized value has no local"))?;
                    if let ValueOp::Lambda(_) = &value.op {
                        let temps = self
                            .capture_temps
                            .get(id.0 as usize)
                            .cloned()
                            .unwrap_or_default();
                        for (index, temp) in temps.iter().enumerate() {
                            let Some(temp) = temp else { continue };
                            let arg = value
                                .args
                                .get(index)
                                .copied()
                                .ok_or_else(|| internal("lambda capture is missing"))?;
                            let arg_value = self
                                .values
                                .get(arg)
                                .ok_or_else(|| internal("lambda capture has no value"))?;
                            out.push(Stmt::VarDecl {
                                local: *temp,
                                ty: arg_value.ty,
                                init: Some(self.build_expr(arg)?),
                            });
                        }
                    }
                    out.push(Stmt::VarDecl {
                        local,
                        ty: value.ty,
                        init: Some(self.build_expr(id)?),
                    });
                }
                Plan::Emit => self.emit_value(id, value, out)?,
            }
        }
        Ok(())
    }

    fn emit_edge_assignments(
        &mut self,
        block_id: BlockId,
        out: &mut Vec<Stmt>,
    ) -> Result<(), DiagError> {
        let Some(block) = self.cfg.block(block_id) else {
            return Err(internal("missing block"));
        };
        let mut successors: Vec<BlockId> = block.succ.iter().copied().collect();
        successors.sort_unstable();
        successors.dedup();
        for successor in successors {
            for (id, value) in self.values.values.iter().enumerate() {
                if value.def_block != successor {
                    continue;
                }
                if self.plans.get(id) != Some(&Plan::Phi) {
                    continue;
                }
                let ValueOp::Phi(args) = &value.op else {
                    continue;
                };
                let incoming = args
                    .iter()
                    .find(|(pred, _)| *pred == block_id)
                    .map(|(_, value)| *value)
                    .ok_or_else(|| internal("phi is missing an incoming edge"))?;
                let local = self
                    .temps
                    .get(id)
                    .copied()
                    .flatten()
                    .ok_or_else(|| internal("phi has no target local"))?;
                out.push(Stmt::Assign {
                    target: LValue::Local(local),
                    value: self.expr(incoming)?,
                });
            }
        }
        Ok(())
    }

    fn emit_value(&self, id: ValueId, value: &Value, out: &mut Vec<Stmt>) -> Result<(), DiagError> {
        match &value.op {
            ValueOp::LocalPut(local) => {
                let ty = self
                    .vars
                    .get(*local)
                    .map(|info| info.ty)
                    .unwrap_or(value.ty);
                let stored = value
                    .args
                    .first()
                    .copied()
                    .ok_or_else(|| internal("local write has no value"))?;
                out.push(Stmt::VarDecl {
                    local: *local,
                    ty,
                    init: Some(self.expr(stored)?),
                });
            }
            ValueOp::FieldPut {
                owner,
                name,
                desc,
                is_static,
            } => {
                let (target, value_arg) = if *is_static {
                    (None, value.args.first().copied())
                } else {
                    (
                        Some(
                            self.expr(
                                value
                                    .args
                                    .first()
                                    .copied()
                                    .ok_or_else(|| internal("field write has no target"))?,
                            )?,
                        ),
                        value.args.get(1).copied(),
                    )
                };
                let stored = value_arg.ok_or_else(|| internal("field write has no value"))?;
                out.push(Stmt::Assign {
                    target: LValue::Field {
                        target,
                        owner: owner.clone(),
                        name: name.clone(),
                        desc: desc.clone(),
                        is_static: *is_static,
                    },
                    value: self.expr(stored)?,
                });
            }
            ValueOp::ArrayStore => {
                let array = value
                    .args
                    .first()
                    .copied()
                    .ok_or_else(|| internal("array store has no array"))?;
                let index = value
                    .args
                    .get(1)
                    .copied()
                    .ok_or_else(|| internal("array store has no index"))?;
                let stored = value
                    .args
                    .get(2)
                    .copied()
                    .ok_or_else(|| internal("array store has no value"))?;
                out.push(Stmt::Assign {
                    target: LValue::Array {
                        array: Box::new(self.expr(array)?),
                        index: Box::new(self.expr(index)?),
                    },
                    value: self.expr(stored)?,
                });
            }
            ValueOp::MonitorEnter => {
                let lock = value
                    .args
                    .first()
                    .copied()
                    .ok_or_else(|| internal("monitor enter has no lock"))?;
                out.push(Stmt::MonitorEnter(self.expr(lock)?));
            }
            ValueOp::MonitorExit => {
                let lock = value
                    .args
                    .first()
                    .copied()
                    .ok_or_else(|| internal("monitor exit has no lock"))?;
                out.push(Stmt::MonitorExit(self.expr(lock)?));
            }
            ValueOp::Invoke { .. } => {
                out.push(Stmt::Expr(self.build_expr(id)?));
            }
            _ => {
                return Err(internal(format!(
                    "value op {:?} cannot be emitted as a statement",
                    value.op
                )))
            }
        }
        Ok(())
    }
}

fn push_use(use_bcis: &mut [Vec<u32>], id: ValueId, bci: u32) {
    if let Some(entry) = use_bcis.get_mut(id.0 as usize) {
        entry.push(bci);
    }
}

fn is_cheap(op: &ValueOp) -> bool {
    matches!(op, ValueOp::Const(_) | ValueOp::LocalGet(_))
}

fn internal(message: impl Into<String>) -> DiagError {
    DiagError::new(Stage::Convert, DiagCode::Unrepresentable, message)
}
