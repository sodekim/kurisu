//! IR-A -> IR-B. The only A->B conversion point.

use std::collections::{BTreeMap, BTreeSet};

use crate::diag::{DiagCode, DiagError, Stage};
use crate::ir::body::{Body, Catch, Expr, ExprKind, LValue, Resource, Stmt, SwitchCase, SwitchKey};
use crate::ir::cfg::{BlockId, Cfg, Term};
use crate::ir::region::{CatchClause, LoopKind, Region, RegionArena, RegionId};
use crate::ir::table::{TypeTable, VarInfo, VarTable};
use crate::ir::value::{
    CtorHead, EffectMask, LocalId, MethodRefForm, Value, ValueArena, ValueId, ValueOp,
};
use crate::model::{ClassRef, InvokeKind, TypeRef};

/// One emitted `case` group: keys sharing a case body, ordered by target
/// `start_pc` (§4.2 #6). `entry` is `None` for a `Break` leaf (empty case that
/// jumps straight to the follow).
struct SwitchGroup {
    start_pc: u32,
    order_id: u32,
    region: RegionId,
    keys: Vec<i32>,
    entry: Option<BlockId>,
    is_default: bool,
}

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
    let dispatcher = arena
        .regions
        .iter()
        .any(|region| matches!(region, Region::Dispatch { .. }));
    let mut converter = Converter::new(cfg, values, types, vars, ctor_head, dispatcher);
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
    if !dispatcher {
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
    }
    if !arena.regions.is_empty() {
        let root = crate::ir::RegionId(arena.regions.len() as u32 - 1);
        converter.emit_region(root, arena, &mut stmts)?;
    }
    let mut root = Stmt::Seq(stmts);
    hoist_escaping_locals(&mut root);
    Ok(Body {
        root,
        types: converter.types,
        vars: converter.vars,
    })
}

/// `structure` may place a `return` (or its materialized value) just outside
/// the `try` region, while the value's `VarDecl` stays inside it. Java scoping
/// then rejects the output. Any local declared inside a `try` and read outside
/// it is declared before the `try` instead; the inner declaration becomes an
/// assignment. This keeps the region tree's statement placement intact and
/// stays local to the one construct that introduced the block scope.
fn hoist_escaping_locals(stmt: &mut Stmt) {
    let mut reads = std::collections::BTreeSet::new();
    collect_reads(stmt, &mut reads);
    hoist_in_stmt(stmt, &reads);
}

fn hoist_in_stmt(stmt: &mut Stmt, reads: &std::collections::BTreeSet<LocalId>) {
    match stmt {
        Stmt::Seq(stmts) => hoist_in_list(stmts, reads),
        Stmt::If { then_, else_, .. } => {
            hoist_in_stmt(then_, reads);
            if let Some(else_) = else_ {
                hoist_in_stmt(else_, reads);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                hoist_in_list(&mut case.body, reads);
            }
            if let Some(default) = default {
                hoist_in_stmt(default, reads);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => hoist_in_stmt(body, reads),
        Stmt::For {
            init, update, body, ..
        } => {
            for item in init.iter_mut().chain(update.iter_mut()) {
                hoist_in_stmt(item, reads);
            }
            hoist_in_stmt(body, reads);
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            hoist_in_stmt(body, reads);
            for clause in catches.iter_mut() {
                hoist_in_stmt(&mut clause.body, reads);
            }
            if let Some(finally_) = finally_ {
                hoist_in_stmt(finally_, reads);
            }
        }
        _ => {}
    }
}

fn hoist_in_list(stmts: &mut Vec<Stmt>, reads: &std::collections::BTreeSet<LocalId>) {
    for index in 0..stmts.len() {
        hoist_in_stmt(&mut stmts[index], reads);
        let declarations = {
            let Stmt::Try {
                resources,
                body,
                catches,
                finally_,
            } = &stmts[index]
            else {
                continue;
            };
            if !resources.is_empty() || finally_.is_some() {
                continue;
            }
            let mut inside = std::collections::BTreeSet::new();
            collect_decls(body, &mut inside);
            for clause in catches.iter() {
                collect_decls(&clause.body, &mut inside);
            }
            let mut inside_reads = std::collections::BTreeSet::new();
            collect_try_reads(body, catches, &mut inside_reads);
            inside
                .iter()
                .filter(|local| reads.contains(local) && !inside_reads.contains(local))
                .filter_map(|local| decl_info(body, *local).map(|ty| (*local, ty)))
                .collect::<Vec<_>>()
        };
        if declarations.is_empty() {
            continue;
        }
        {
            let Stmt::Try { body, catches, .. } = &mut stmts[index] else {
                continue;
            };
            for (local, _) in &declarations {
                demote_decl(body, *local);
                for clause in catches.iter_mut() {
                    demote_decl(&mut clause.body, *local);
                }
            }
        }
        for (offset, (local, ty)) in declarations.into_iter().enumerate() {
            stmts.insert(
                index + offset,
                Stmt::VarDecl {
                    local,
                    ty,
                    init: None,
                },
            );
        }
    }
}

fn decl_info(stmt: &Stmt, local: LocalId) -> Option<crate::ir::table::TypeVarId> {
    match stmt {
        Stmt::VarDecl {
            local: declared,
            ty,
            ..
        } if *declared == local => Some(*ty),
        Stmt::Seq(stmts) => stmts.iter().find_map(|stmt| decl_info(stmt, local)),
        Stmt::If { then_, else_, .. } => decl_info(then_, local)
            .or_else(|| else_.as_ref().and_then(|else_| decl_info(else_, local))),
        Stmt::Switch { cases, default, .. } => cases
            .iter()
            .find_map(|case| case.body.iter().find_map(|stmt| decl_info(stmt, local)))
            .or_else(|| {
                default
                    .as_ref()
                    .and_then(|default| decl_info(default, local))
            }),
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => decl_info(body, local),
        Stmt::For {
            init, update, body, ..
        } => init
            .iter()
            .chain(update.iter())
            .find_map(|stmt| decl_info(stmt, local))
            .or_else(|| decl_info(body, local)),
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => decl_info(body, local)
            .or_else(|| {
                catches
                    .iter()
                    .find_map(|clause| decl_info(&clause.body, local))
            })
            .or_else(|| {
                finally_
                    .as_ref()
                    .and_then(|finally_| decl_info(finally_, local))
            }),
        _ => None,
    }
}

fn demote_decl(stmt: &mut Stmt, local: LocalId) {
    match stmt {
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                demote_decl(stmt, local);
            }
        }
        Stmt::VarDecl {
            local: declared,
            init,
            ..
        } if *declared == local => {
            if let Some(value) = init.take() {
                *stmt = Stmt::Assign {
                    target: LValue::Local(local),
                    op: None,
                    value,
                };
            } else {
                *stmt = Stmt::Empty;
            }
        }
        Stmt::If { then_, else_, .. } => {
            demote_decl(then_, local);
            if let Some(else_) = else_ {
                demote_decl(else_, local);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    demote_decl(stmt, local);
                }
            }
            if let Some(default) = default {
                demote_decl(default, local);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => demote_decl(body, local),
        Stmt::For {
            init, update, body, ..
        } => {
            for item in init.iter_mut().chain(update.iter_mut()) {
                demote_decl(item, local);
            }
            demote_decl(body, local);
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            demote_decl(body, local);
            for clause in catches.iter_mut() {
                demote_decl(&mut clause.body, local);
            }
            if let Some(finally_) = finally_ {
                demote_decl(finally_, local);
            }
        }
        _ => {}
    }
}

fn collect_decls(stmt: &Stmt, out: &mut std::collections::BTreeSet<LocalId>) {
    match stmt {
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                collect_decls(stmt, out);
            }
        }
        Stmt::VarDecl { local, .. } => {
            out.insert(*local);
        }
        Stmt::ForEach { local, body, .. } => {
            out.insert(*local);
            collect_decls(body, out);
        }
        Stmt::If { then_, else_, .. } => {
            collect_decls(then_, out);
            if let Some(else_) = else_ {
                collect_decls(else_, out);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &case.body {
                    collect_decls(stmt, out);
                }
            }
            if let Some(default) = default {
                collect_decls(default, out);
            }
        }
        Stmt::While { body, .. } | Stmt::DoWhile { body, .. } | Stmt::Labeled { body, .. } => {
            collect_decls(body, out)
        }
        Stmt::For {
            init, update, body, ..
        } => {
            for item in init.iter().chain(update.iter()) {
                collect_decls(item, out);
            }
            collect_decls(body, out);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                out.insert(resource.local);
            }
            collect_decls(body, out);
            for clause in catches {
                out.insert(clause.param);
                collect_decls(&clause.body, out);
            }
            if let Some(finally_) = finally_ {
                collect_decls(finally_, out);
            }
        }
        _ => {}
    }
}

fn collect_try_reads(
    body: &Stmt,
    catches: &[crate::ir::body::Catch],
    out: &mut std::collections::BTreeSet<LocalId>,
) {
    collect_reads(body, out);
    for clause in catches {
        collect_reads(&clause.body, out);
    }
}

fn collect_reads(stmt: &Stmt, out: &mut std::collections::BTreeSet<LocalId>) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                collect_reads(stmt, out);
            }
        }
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                collect_expr_reads(init, out);
            }
        }
        Stmt::Assign { target, value, .. } => {
            match target {
                LValue::Local(_) => {}
                LValue::Field { target, .. } => {
                    if let Some(target) = target {
                        collect_expr_reads(target, out);
                    }
                }
                LValue::Array { array, index } => {
                    collect_expr_reads(array, out);
                    collect_expr_reads(index, out);
                }
            }
            collect_expr_reads(value, out);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                collect_expr_reads(arg, out);
            }
        }
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => {
            collect_expr_reads(expr, out)
        }
        Stmt::Assert { cond, detail } => {
            collect_expr_reads(cond, out);
            if let Some(detail) = detail {
                collect_expr_reads(detail, out);
            }
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => collect_expr_reads(expr, out),
        Stmt::Synchronized { lock, body } => {
            collect_expr_reads(lock, out);
            collect_reads(body, out);
        }
        Stmt::If { cond, then_, else_ } => {
            collect_expr_reads(cond, out);
            collect_reads(then_, out);
            if let Some(else_) = else_ {
                collect_reads(else_, out);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            collect_expr_reads(selector, out);
            for case in cases {
                for stmt in &case.body {
                    collect_reads(stmt, out);
                }
            }
            if let Some(default) = default {
                collect_reads(default, out);
            }
        }
        Stmt::While { cond, body } => {
            collect_expr_reads(cond, out);
            collect_reads(body, out);
        }
        Stmt::DoWhile { body, cond } => {
            collect_reads(body, out);
            collect_expr_reads(cond, out);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for item in init.iter().chain(update.iter()) {
                collect_reads(item, out);
            }
            if let Some(cond) = cond {
                collect_expr_reads(cond, out);
            }
            collect_reads(body, out);
        }
        Stmt::ForEach { iterable, body, .. } => {
            collect_expr_reads(iterable, out);
            collect_reads(body, out);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                collect_expr_reads(&resource.init, out);
            }
            collect_try_reads(body, catches, out);
            if let Some(finally_) = finally_ {
                collect_reads(finally_, out);
            }
        }
        Stmt::Labeled { body, .. } => collect_reads(body, out),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn collect_expr_reads(expr: &Expr, out: &mut std::collections::BTreeSet<LocalId>) {
    match &expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {}
        ExprKind::Local(local) => {
            out.insert(*local);
        }
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                collect_expr_reads(target, out);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            collect_expr_reads(array, out);
            collect_expr_reads(index, out);
        }
        ExprKind::Invoke { args, .. } => {
            for arg in args {
                collect_expr_reads(arg, out);
            }
        }
        ExprKind::NewArray { dims, .. } => {
            for dim in dims {
                collect_expr_reads(dim, out);
            }
        }
        ExprKind::ArrayInit { values, .. } => {
            for value in values {
                collect_expr_reads(value, out);
            }
        }
        ExprKind::Lambda {
            params: _,
            body,
            captures,
            anon: _,
        } => {
            for capture in captures {
                collect_expr_reads(capture, out);
            }
            collect_reads(&body.root, out);
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                collect_expr_reads(receiver, out);
            }
        }
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => collect_expr_reads(value, out),
        ExprKind::BinOp { lhs, rhs, .. } => {
            collect_expr_reads(lhs, out);
            collect_expr_reads(rhs, out);
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            collect_expr_reads(cond, out);
            collect_expr_reads(then_, out);
            collect_expr_reads(else_, out);
        }
    }
}

/// Placeholder constructor body: `super()/this()` plus a driver-appended
/// throw. Only zero-argument heads are representable without the value graph
/// from the failed lift; non-empty heads are a class-level failure, except for
/// enum heads, which `inits` removes or reduces to `super()`.
pub(crate) fn ctor_stub(head: &CtorHead, enum_class: bool) -> Result<Body, DiagError> {
    // An enum head is `super(Enum.<init>(String,int))`; `inits` removes it
    // (simple enum) or replaces it with `super()` (complex enum), so the
    // placeholder never needs to render its arguments.
    if !head.args.is_empty() && !enum_class {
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

/// Placeholder constructor body built from the recovered value graph, so a
/// rejected body still prints its real `super(...)`/`this(...)` arguments.
pub(crate) fn ctor_stub_from_values(
    head: &CtorHead,
    values: &ValueArena,
    types: &TypeTable,
    vars: &VarTable,
) -> Result<Body, DiagError> {
    let cfg = Cfg {
        blocks: Vec::new(),
        handlers: Vec::new(),
        entry: BlockId(0),
        exit: BlockId(0),
    };
    let converter = Converter::new(&cfg, values, types, vars, Some(head), false);
    let args = head
        .args
        .iter()
        .map(|value| converter.expr(*value))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Body {
        root: Stmt::Seq(vec![Stmt::CtorCall {
            target: head.target,
            args,
        }]),
        types: converter.types,
        vars: converter.vars,
    })
}

fn is_expression_op(op: &ValueOp) -> bool {
    !matches!(
        op,
        ValueOp::Phi(_)
            | ValueOp::LocalPut(_)
            | ValueOp::FieldPut { .. }
            | ValueOp::ArrayStore
            | ValueOp::MonitorEnter
            | ValueOp::MonitorExit
    )
}

struct Converter<'a> {
    cfg: &'a Cfg,
    values: &'a ValueArena,
    types: TypeTable,
    vars: VarTable,
    uses: Vec<u32>,
    use_bcis: Vec<Vec<u32>>,
    /// `new T` values whose only use is the receiver of a `<init>` call.
    /// Java evaluates the receiver before the constructor arguments, so such a
    /// value may be inlined across the argument-evaluation barriers.
    ctor_receivers: Vec<bool>,
    plans: Vec<Plan>,
    temps: Vec<Option<LocalId>>,
    stores: BTreeMap<u16, Vec<u32>>,
    barriers: Vec<(u32, u32)>,
    /// Values reachable from the constructor head. They must render inside the
    /// `super(...)`/`this(...)` call, so they may never be materialized into a
    /// temporary declared after the head.
    head_values: BTreeSet<ValueId>,
    next_temp_slot: u16,
    /// Per lambda value: one optional synthetic local per capture value.
    /// Present only when the capture must be evaluated at the creation point
    /// (non-trivial expression, or a local that is reassigned later).
    capture_temps: Vec<Vec<Option<LocalId>>>,
    suppressed_terms: Vec<BlockId>,
    /// Handler-block `LocalPut`s that declare a catch parameter; the clause
    /// declares the local itself, so the store is not emitted as a statement.
    suppressed_values: std::collections::BTreeSet<u32>,
    declared: std::collections::BTreeSet<LocalId>,
    parameter_slots: std::collections::BTreeSet<u16>,
    /// A whole-method dispatcher needs every value that crosses a case
    /// boundary to live in a method-scoped temporary.
    dispatcher: bool,
    use_blocks: Vec<BTreeSet<BlockId>>,
}

impl<'a> Converter<'a> {
    fn new(
        cfg: &'a Cfg,
        values: &'a ValueArena,
        types: &TypeTable,
        vars: &VarTable,
        ctor_head: Option<&'a CtorHead>,
        dispatcher: bool,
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
                | Term::Branch { cond: value, .. }
                | Term::Switch { key: value, .. } => {
                    push_use(&mut use_bcis, *value, block.end_pc);
                }
                _ => {}
            }
        }
        let mut ctor_receivers = vec![false; values.values.len()];
        for value in &values.values {
            if let ValueOp::Invoke {
                kind: InvokeKind::Special,
                name,
                ..
            } = &value.op
            {
                if &**name == "<init>" {
                    if let Some(receiver) = value.args.first() {
                        if matches!(
                            values.get(*receiver).map(|value| &value.op),
                            Some(ValueOp::New(_))
                        ) {
                            if let Some(slot) = ctor_receivers.get_mut(receiver.0 as usize) {
                                *slot = true;
                            }
                        }
                    }
                }
            }
        }
        let mut head_values = BTreeSet::new();
        if let Some(head) = ctor_head {
            for arg in &head.args {
                // The head is evaluated before any body statement, so the head
                // use sits at the value's own definition point.
                let bci = values.get(*arg).map(|value| value.bci).unwrap_or(0);
                push_use(&mut use_bcis, *arg, bci);
            }
            let mut stack = head.args.clone();
            while let Some(id) = stack.pop() {
                if !head_values.insert(id) {
                    continue;
                }
                if let Some(value) = values.get(id) {
                    stack.extend(value.args.iter().copied());
                    if let ValueOp::Phi(args) = &value.op {
                        stack.extend(args.iter().map(|(_, arg)| *arg));
                    }
                }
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
        let parameter_slots: std::collections::BTreeSet<u16> = vars
            .vars
            .iter()
            .filter(|info| info.is_param || info.is_this)
            .map(|info| info.local.slot)
            .collect();
        let mut use_blocks: Vec<BTreeSet<BlockId>> = vec![BTreeSet::new(); values.values.len()];
        for value in &values.values {
            for arg in &value.args {
                if let Some(slot) = use_blocks.get_mut(arg.0 as usize) {
                    slot.insert(value.def_block);
                }
            }
            if let ValueOp::Phi(args) = &value.op {
                for (pred, arg) in args {
                    if let Some(slot) = use_blocks.get_mut(arg.0 as usize) {
                        slot.insert(*pred);
                    }
                }
            }
        }
        for block in &cfg.blocks {
            match &block.term {
                Term::Return(Some(value))
                | Term::Throw(value)
                | Term::Branch { cond: value, .. }
                | Term::Switch { key: value, .. } => {
                    if let Some(slot) = use_blocks.get_mut(value.0 as usize) {
                        slot.insert(block.id);
                    }
                }
                Term::Goto(_) | Term::Return(None) => {}
            }
            for value in &block.stack_in {
                if let Some(slot) = use_blocks.get_mut(value.0 as usize) {
                    slot.insert(block.id);
                }
            }
        }
        Self {
            cfg,
            values,
            types: types.clone(),
            vars: vars.clone(),
            uses: values.uses.clone(),
            use_bcis,
            ctor_receivers,
            plans: vec![Plan::Inline; values.values.len()],
            temps: vec![None; values.values.len()],
            stores,
            barriers,
            head_values,
            next_temp_slot,
            capture_temps: vec![Vec::new(); values.values.len()],
            suppressed_terms: Vec::new(),
            suppressed_values: std::collections::BTreeSet::new(),
            declared: std::collections::BTreeSet::new(),
            parameter_slots,
            dispatcher,
            use_blocks,
        }
    }

    /// Values that no emitted statement can observe. A local write whose local
    /// is never read is dead when its value is pure; the chain then makes a
    /// phi that only fed that write dead as well. This is what keeps a join's
    /// leftover `carry the catch parameter into a local` phi out of the
    /// output: the parameter's Java scope ends with its clause, so the
    /// assignment would not compile.
    fn dead_values(&self) -> std::collections::BTreeSet<u32> {
        let mut read_slots: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
        for value in &self.values.values {
            if let ValueOp::LocalGet(local) = &value.op {
                read_slots.insert(local.slot);
            }
        }
        let mut dead: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
        for (index, value) in self.values.values.iter().enumerate() {
            if let ValueOp::LocalPut(local) = &value.op {
                if !read_slots.contains(&local.slot) && self.arg_is_pure(value) {
                    dead.insert(index as u32);
                }
            }
        }
        loop {
            let mut live_uses = vec![0u32; self.values.values.len()];
            let mut add = |id: ValueId| {
                if !dead.contains(&id.0) {
                    if let Some(slot) = live_uses.get_mut(id.0 as usize) {
                        *slot = slot.saturating_add(1);
                    }
                }
            };
            for (index, value) in self.values.values.iter().enumerate() {
                if dead.contains(&(index as u32)) {
                    continue;
                }
                for arg in &value.args {
                    add(*arg);
                }
                if let ValueOp::Phi(args) = &value.op {
                    for (_, arg) in args {
                        add(*arg);
                    }
                }
            }
            for block in &self.cfg.blocks {
                match &block.term {
                    Term::Return(Some(value))
                    | Term::Throw(value)
                    | Term::Branch { cond: value, .. }
                    | Term::Switch { key: value, .. } => add(*value),
                    _ => {}
                }
                for value in &block.stack_in {
                    add(*value);
                }
            }
            let mut changed = false;
            for (index, value) in self.values.values.iter().enumerate() {
                if dead.contains(&(index as u32)) || value.effects != EffectMask::PURE {
                    continue;
                }
                if live_uses.get(index).copied().unwrap_or(0) == 0 {
                    dead.insert(index as u32);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        dead
    }

    fn crosses_block(&self, id: usize) -> bool {
        let Some(value) = self.values.values.get(id) else {
            return false;
        };
        self.use_blocks
            .get(id)
            .is_some_and(|blocks| blocks.iter().any(|block| *block != value.def_block))
    }

    fn plan_values(&mut self) {
        let dead = self.dead_values();
        for id in 0..self.values.values.len() {
            if dead.contains(&(id as u32)) {
                self.plans[id] = Plan::Drop;
                continue;
            }
            let value = &self.values.values[id];
            let uses = self.uses.get(id).copied().unwrap_or(0);
            let head_value =
                self.head_values.contains(&ValueId(id as u32)) && is_expression_op(&value.op);
            if self.dispatcher
                && !head_value
                && self.crosses_block(id)
                && is_expression_op(&value.op)
            {
                self.plans[id] = Plan::Materialize;
                self.materialize(id);
                continue;
            }
            let plan = match &value.op {
                // A head argument is printed inside the `super(...)` call; a
                // temporary for it would have to be declared before the head,
                // which Java does not allow.
                _ if head_value => Plan::Inline,
                ValueOp::Phi(_) => {
                    if uses == 0 {
                        Plan::Drop
                    } else {
                        Plan::Phi
                    }
                }
                ValueOp::LocalPut(local)
                    if !self.local_is_read(*local) && self.arg_is_pure(value) =>
                {
                    // A store nobody reads is dead. Its value may be a phi that
                    // only exists because two blocks disagreed on a slot; that
                    // disagreement can name a local whose Java scope already
                    // ended (a catch parameter), so emitting it would not even
                    // compile.
                    Plan::Drop
                }
                ValueOp::LocalPut(_)
                | ValueOp::FieldPut { .. }
                | ValueOp::ArrayStore
                | ValueOp::MonitorEnter
                | ValueOp::MonitorExit => Plan::Emit,
                // The catch parameter store is dropped by the `try` emitter and
                // the value itself never has an expression form.
                ValueOp::Caught => Plan::Drop,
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
                // A `new` used only as the receiver of its `<init>` renders as
                // `new T(args...)`. The receiver is evaluated before the
                // arguments, so the argument-evaluation barriers do not apply.
                _ if uses == 1 && self.ctor_receivers.get(id).copied().unwrap_or(false) => {
                    Plan::Inline
                }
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

    /// Whether any value reads the slot `local` lives in. The check is by
    /// slot, not by version: versions of one slot share the emitted variable
    /// whenever `coalesce` merges them, and a store to one version still
    /// defines what another version's read observes at run time.
    fn local_is_read(&self, local: LocalId) -> bool {
        self.values.values.iter().any(|value| match &value.op {
            ValueOp::LocalGet(used) => used.slot == local.slot,
            ValueOp::Phi(args) => args.iter().any(|(_, arg)| {
                self.values.get(*arg).is_some_and(
                    |arg| matches!(&arg.op, ValueOp::LocalGet(used) if used.slot == local.slot),
                )
            }),
            _ => false,
        })
    }

    fn arg_is_pure(&self, value: &Value) -> bool {
        value.args.iter().all(|arg| {
            self.values
                .get(*arg)
                .is_some_and(|arg| arg.effects == EffectMask::PURE)
        })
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
            ValueOp::OuterThis { level } => ExprKind::OuterThis { level: *level },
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
            // `lift` folds every comparison into the branch that reads it; a
            // `Cmp` reaching convert would print either a nonexistent operator
            // or a call, so it is an invariant break, never a value.
            ValueOp::Cmp { .. } => {
                return Err(internal("comparison result reached the output tree"))
            }
            ValueOp::InstanceOf(ty) => ExprKind::InstanceOf {
                value: Box::new(arg_expr(0)?),
                ty: ty.clone(),
            },
            ValueOp::Length => ExprKind::Length(Box::new(arg_expr(0)?)),
            ValueOp::MonitorEnter | ValueOp::MonitorExit => {
                return Err(internal("monitor used as an expression"))
            }
            ValueOp::Caught => return Err(internal("caught exception used as an expression")),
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
                        anon: lambda.anon.clone(),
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
            Region::Switch {
                header,
                cases,
                default,
                follow,
            } => self.emit_switch(*header, cases, default, follow, arena, out),
            Region::Loop {
                kind,
                header,
                body,
                follow,
            } => self.emit_loop(*kind, *header, *body, *follow, arena, out),
            Region::Try {
                body,
                catches,
                finally_,
            } => self.emit_try(*body, catches, finally_, arena, out),
            Region::Dispatch { entry, blocks } => self.emit_dispatch(*entry, blocks, arena, out),
            Region::Labeled { label, body } => {
                let saved = self.declared.clone();
                let mut stmts = Vec::new();
                let result = self.emit_region(*body, arena, &mut stmts);
                self.declared = saved;
                result?;
                let inner = if stmts.len() == 1 {
                    stmts.pop().unwrap_or(Stmt::Empty)
                } else {
                    Stmt::Seq(stmts)
                };
                out.push(Stmt::Labeled {
                    label: *label,
                    body: Box::new(inner),
                });
                Ok(())
            }
            Region::Break(label) => {
                out.push(Stmt::Break(*label));
                Ok(())
            }
            Region::Continue(label) => {
                out.push(Stmt::Continue(*label));
                Ok(())
            }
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

    /// `Region::Dispatch` -> `while (true) { switch (state) { ... } }`.
    /// No new `Stmt` variants: state transitions are `Assign` + `Continue`,
    /// and terminators keep their `Return`/`Throw`. Every local that may be
    /// observed from another case is declared before the loop so the switch's
    /// Java scopes do not hide it.
    fn emit_dispatch(
        &mut self,
        entry: BlockId,
        blocks: &[RegionId],
        arena: &RegionArena,
        out: &mut Vec<Stmt>,
    ) -> Result<(), DiagError> {
        let mut states: BTreeMap<BlockId, i32> = BTreeMap::new();
        for (index, region) in blocks.iter().enumerate() {
            let Some(Region::Block(block)) = arena.get(*region) else {
                return Err(internal("dispatch contains a non-block region"));
            };
            states.insert(*block, index as i32);
        }
        if !states.contains_key(&entry) {
            return Err(internal("dispatch entry is not one of its blocks"));
        }

        let captured_slots = self.captured_slots();
        let mut locals = self.vars.vars.clone();
        locals.sort_by_key(|info| (info.local.slot, info.local.version));
        for info in locals {
            if info.is_param || info.is_this {
                continue;
            }
            if self.declared.insert(info.local) {
                // Java's switch dataflow does not connect the read in one
                // case label to the store in another. Zero-initialize every
                // local except a lambda/method-ref capture, which must stay
                // effectively final (assigned exactly once in its case).
                let init = (info.synthetic || !captured_slots.contains(&info.local.slot))
                    .then(|| self.zero_expr(info.ty));
                out.push(Stmt::VarDecl {
                    local: info.local,
                    ty: info.ty,
                    init,
                });
            }
        }

        let int_ty = self.types.add_resolved(crate::model::TypeRef::Primitive(
            crate::model::Primitive::Int,
        ));
        let state = self.new_synthetic_local(int_ty, 0);
        let entry_index = states.get(&entry).copied().unwrap_or(0);
        out.push(Stmt::VarDecl {
            local: state,
            ty: int_ty,
            init: Some(Expr::new(
                ExprKind::Const(crate::model::Constant::Int(entry_index)),
                int_ty,
                0,
            )),
        });
        self.declared.insert(state);

        // A Phi in the entry block may still carry the virtual entry's edge;
        // that edge has no case to release it, so assign it before the loop.
        for (id, value) in self.values.values.iter().enumerate() {
            if value.def_block != entry {
                continue;
            }
            if self.plans.get(id) != Some(&Plan::Phi) {
                continue;
            }
            let ValueOp::Phi(args) = &value.op else {
                continue;
            };
            let Some((_, incoming)) = args
                .iter()
                .find(|(pred, _)| !states.contains_key(pred))
                .copied()
            else {
                continue;
            };
            let local = self
                .temps
                .get(id)
                .copied()
                .flatten()
                .ok_or_else(|| internal("dispatch phi has no target local"))?;
            out.push(Stmt::Assign {
                target: LValue::Local(local),
                op: None,
                value: self.expr(incoming)?,
            });
        }

        let mut cases = Vec::with_capacity(blocks.len());
        for (index, region) in blocks.iter().enumerate() {
            let Some(Region::Block(block)) = arena.get(*region) else {
                return Err(internal("dispatch contains a non-block region"));
            };
            let block = *block;
            let mut body = Vec::new();
            self.emit_block_values(block, &mut body)?;
            self.emit_edge_assignments(block, &mut body)?;
            let term = self
                .cfg
                .block(block)
                .map(|block| block.term.clone())
                .ok_or_else(|| internal("dispatch block is missing"))?;
            match term {
                Term::Goto(target) => {
                    body.extend(self.dispatch_transition(target, &states, state, int_ty)?);
                }
                Term::Branch {
                    cond,
                    if_true,
                    if_false,
                } => {
                    let then_ =
                        Stmt::Seq(self.dispatch_transition(if_true, &states, state, int_ty)?);
                    let else_ =
                        Stmt::Seq(self.dispatch_transition(if_false, &states, state, int_ty)?);
                    body.push(Stmt::If {
                        cond: self.expr(cond)?,
                        then_: Box::new(then_),
                        else_: Some(Box::new(else_)),
                    });
                }
                Term::Switch {
                    key,
                    cases: switch_cases,
                    default,
                } => {
                    let selector = self.expr(key)?;
                    let mut grouped: BTreeMap<u32, (BlockId, Vec<i32>)> = BTreeMap::new();
                    for (key, target) in switch_cases {
                        grouped
                            .entry(target.0)
                            .or_insert_with(|| (target, Vec::new()))
                            .1
                            .push(key);
                    }
                    let mut rendered = Vec::with_capacity(grouped.len());
                    for (_, (target, keys)) in grouped {
                        let body = self.dispatch_transition(target, &states, state, int_ty)?;
                        rendered.push(SwitchCase {
                            keys: keys.iter().copied().map(SwitchKey::Int).collect(),
                            body,
                            falls_through: true,
                            is_default: false,
                        });
                    }
                    let default = Some(Box::new(Stmt::Seq(
                        self.dispatch_transition(default, &states, state, int_ty)?,
                    )));
                    body.push(Stmt::Switch {
                        selector,
                        cases: rendered,
                        default,
                    });
                }
                Term::Return(value) => {
                    let expr = match value {
                        Some(value) => Some(self.expr(value)?),
                        None => None,
                    };
                    body.push(Stmt::Return(expr));
                }
                Term::Throw(value) => body.push(Stmt::Throw(self.expr(value)?)),
            }
            cases.push(SwitchCase {
                keys: vec![SwitchKey::Int(index as i32)],
                body,
                falls_through: true,
                is_default: false,
            });
        }

        let ty = self.types.add_resolved(crate::model::TypeRef::boolean());
        let always = Expr::new(
            ExprKind::Const(crate::model::Constant::Boolean(true)),
            ty,
            0,
        );
        out.push(Stmt::While {
            cond: always,
            body: Box::new(Stmt::Switch {
                selector: Expr::new(ExprKind::Local(state), int_ty, 0),
                cases,
                default: None,
            }),
        });
        Ok(())
    }

    fn dispatch_transition(
        &mut self,
        target: BlockId,
        states: &BTreeMap<BlockId, i32>,
        state: LocalId,
        int_ty: crate::ir::table::TypeVarId,
    ) -> Result<Vec<Stmt>, DiagError> {
        if target == self.cfg.exit {
            return Ok(vec![Stmt::Return(None)]);
        }
        let Some(index) = states.get(&target).copied() else {
            return Err(internal(format!(
                "dispatch edge to b{} is outside the state set",
                target.0
            )));
        };
        Ok(vec![
            Stmt::Assign {
                target: LValue::Local(state),
                op: None,
                value: Expr::new(
                    ExprKind::Const(crate::model::Constant::Int(index)),
                    int_ty,
                    0,
                ),
            },
            Stmt::Continue(None),
        ])
    }

    fn captured_slots(&self) -> BTreeSet<u16> {
        let mut slots = BTreeSet::new();
        for value in &self.values.values {
            if !matches!(value.op, ValueOp::Lambda(_) | ValueOp::MethodRef(_)) {
                continue;
            }
            let mut pending: Vec<ValueId> = value.args.iter().copied().collect();
            let mut seen = BTreeSet::new();
            while let Some(id) = pending.pop() {
                if !seen.insert(id.0) {
                    continue;
                }
                let Some(arg) = self.values.get(id) else {
                    continue;
                };
                if let ValueOp::LocalGet(local) = &arg.op {
                    slots.insert(local.slot);
                }
                pending.extend(arg.args.iter().copied());
            }
        }
        slots
    }

    /// Java's definite-assignment analysis does not follow values across
    /// `switch` case labels inside a loop, so dispatcher locals start at their
    /// type's zero value; every real assignment still happens before use.
    fn zero_expr(&self, ty: crate::ir::table::TypeVarId) -> Expr {
        let resolved = self.types.resolved(ty);
        let constant = match &resolved {
            crate::model::TypeRef::Primitive(crate::model::Primitive::Boolean) => {
                crate::model::Constant::Boolean(false)
            }
            crate::model::TypeRef::Primitive(crate::model::Primitive::Long) => {
                crate::model::Constant::Long(0)
            }
            crate::model::TypeRef::Primitive(crate::model::Primitive::Float) => {
                crate::model::Constant::Float(0.0)
            }
            crate::model::TypeRef::Primitive(crate::model::Primitive::Double) => {
                crate::model::Constant::Double(0.0)
            }
            crate::model::TypeRef::Primitive(crate::model::Primitive::Void) => {
                crate::model::Constant::Int(0)
            }
            crate::model::TypeRef::Primitive(_) => crate::model::Constant::Int(0),
            _ => crate::model::Constant::Null,
        };
        Expr::new(ExprKind::Const(constant), ty, 0)
    }

    fn new_synthetic_local(&mut self, ty: crate::ir::table::TypeVarId, bci: u32) -> LocalId {
        let local = LocalId::new(self.next_temp_slot, 0);
        self.next_temp_slot = self.next_temp_slot.saturating_add(1);
        self.vars.insert(VarInfo {
            local,
            name: None,
            ty,
            decl_bci: Some(bci),
            range: None,
            is_param: false,
            is_this: false,
            synthetic: true,
        });
        local
    }

    /// `Region::Try` -> `Stmt::Try`. `structure` only builds the boundary, so
    /// this is a straight lowering: the body region, one clause per handler
    /// group (the leading `astore` of each handler block declares the catch
    /// parameter instead of producing a statement), and a `finally_` only if
    /// an earlier stage already folded it.
    fn emit_try(
        &mut self,
        body: RegionId,
        catches: &[CatchClause],
        finally_: &Option<RegionId>,
        arena: &RegionArena,
        out: &mut Vec<Stmt>,
    ) -> Result<(), DiagError> {
        let saved = self.declared.clone();
        let mut body_stmts = Vec::new();
        let result = self.emit_region(body, arena, &mut body_stmts);
        self.declared = saved;
        result?;
        let mut clauses = Vec::with_capacity(catches.len());
        for clause in catches {
            let handler = self.region_entry(clause.body, arena)?;
            let (param, store) = self.catch_param(handler)?;
            let saved = self.declared.clone();
            self.suppressed_values.insert(store);
            let mut clause_stmts = Vec::new();
            let result = self.emit_region(clause.body, arena, &mut clause_stmts);
            self.suppressed_values.remove(&store);
            self.declared = saved;
            result?;
            clauses.push(Catch {
                kinds: clause.kinds.clone(),
                param,
                body: Box::new(Stmt::Seq(clause_stmts)),
            });
        }
        let finally_body = match finally_ {
            Some(region) => {
                let saved = self.declared.clone();
                let mut stmts = Vec::new();
                let result = self.emit_region(*region, arena, &mut stmts);
                self.declared = saved;
                result?;
                Some(Box::new(Stmt::Seq(stmts)))
            }
            None => None,
        };
        out.push(Stmt::Try {
            resources: Vec::<Resource>::new(),
            body: Box::new(Stmt::Seq(body_stmts)),
            catches: clauses,
            finally_: finally_body,
        });
        Ok(())
    }

    /// The catch parameter of a handler block is the local its leading
    /// `astore` writes; `lift` lowered that `astore` to `LocalPut(param)` with
    /// the `ValueOp::Caught` entry value as its operand.
    fn catch_param(&self, handler: BlockId) -> Result<(LocalId, u32), DiagError> {
        let caught = self
            .cfg
            .block(handler)
            .and_then(|block| block.stack_in.first().copied())
            .ok_or_else(|| internal("catch handler has no caught exception on its stack"))?;
        let mut best: Option<(u32, u32, LocalId)> = None;
        for (index, value) in self.values.values.iter().enumerate() {
            if value.def_block != handler {
                continue;
            }
            let ValueOp::LocalPut(local) = &value.op else {
                continue;
            };
            if value.args.first().copied() != Some(caught) {
                continue;
            }
            let key = (value.bci, index as u32);
            if best.is_none_or(|(bci, id, _)| key < (bci, id)) {
                best = Some((key.0, key.1, *local));
            }
        }
        match best {
            Some((_, id, local)) => Ok((local, id)),
            None => Err(internal(
                "catch handler does not store the caught exception into a local",
            )),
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
        let saved = self.declared.clone();
        let mut then_stmts = Vec::new();
        self.emit_region(then_, arena, &mut then_stmts)?;
        self.declared = saved.clone();
        let else_stmts = match else_ {
            Some(region) => {
                let mut stmts = Vec::new();
                self.emit_region(region, arena, &mut stmts)?;
                self.declared = saved;
                Some(Box::new(Stmt::Seq(stmts)))
            }
            None => {
                self.declared = saved;
                None
            }
        };
        out.push(Stmt::If {
            cond: condition,
            then_: Box::new(Stmt::Seq(then_stmts)),
            else_: else_stmts,
        });
        Ok(())
    }

    /// `Region::Switch` -> `Stmt::Switch`. Case bodies are ordered by target
    /// `start_pc` (IR contract §4.2 invariant 6); keys sharing one body merge
    /// into one `SwitchCase`; a `Break` leaf is an empty case. The default
    /// body keeps its bytecode position: it is a group with `is_default` when
    /// it sits between case groups or shares a case body, and
    /// `Stmt::Switch.default` only when it is the last group and has no keys.
    fn emit_switch(
        &mut self,
        header: BlockId,
        cases: &[(i32, RegionId)],
        default: &Option<RegionId>,
        follow: &Option<BlockId>,
        arena: &RegionArena,
        out: &mut Vec<Stmt>,
    ) -> Result<(), DiagError> {
        let block = self
            .cfg
            .block(header)
            .ok_or_else(|| internal("missing switch header block"))?;
        let Term::Switch { key, .. } = block.term.clone() else {
            return Err(internal("switch region does not start at a switch"));
        };
        self.emit_block_values(header, out)?;
        self.emit_edge_assignments(header, out)?;
        let selector = self.expr(key)?;

        let mut grouped: BTreeMap<RegionId, Vec<i32>> = BTreeMap::new();
        for (case, region) in cases {
            grouped.entry(*region).or_default().push(*case);
        }
        if let Some(default) = default {
            grouped.entry(*default).or_default();
        }
        let follow_pc = follow
            .and_then(|follow| self.cfg.block(follow))
            .map(|block| block.start_pc)
            .unwrap_or(u32::MAX);
        let mut ordered: Vec<SwitchGroup> = Vec::new();
        for (region, mut keys) in grouped {
            keys.sort_unstable();
            keys.dedup();
            // A case whose target is the follow is a `Break` leaf: it carries
            // no block of its own and sorts at the follow.
            let entry = match arena.get(region) {
                Some(Region::Break(_)) => None,
                _ => Some(self.region_entry(region, arena)?),
            };
            let start_pc = match entry {
                Some(entry) => self
                    .cfg
                    .block(entry)
                    .map(|block| block.start_pc)
                    .unwrap_or(u32::MAX),
                None => follow_pc,
            };
            let order_id = entry.map(|entry| entry.0).unwrap_or(u32::MAX);
            ordered.push(SwitchGroup {
                start_pc,
                order_id,
                region,
                keys,
                entry,
                is_default: *default == Some(region),
            });
        }
        ordered.sort_by_key(|group| (group.start_pc, group.order_id));

        // The `default` field is the last-group-and-no-keys spelling of the
        // same fact; everything else keeps the default label in its group.
        let field_default = match ordered.last() {
            Some(group) if group.is_default && group.keys.is_empty() => Some(group.region),
            _ => None,
        };

        let mut switch_cases = Vec::with_capacity(ordered.len());
        let mut default_body = None;
        for (position, group) in ordered.iter().enumerate() {
            let next_entry = ordered.get(position + 1).and_then(|next| next.entry);
            let exits = arena
                .exits(self.cfg, group.region)
                .map_err(|message| internal(format!("switch case body: {message}")))?;
            if exits.len() > 1 {
                return Err(DiagError::new(
                    Stage::Convert,
                    DiagCode::Unrepresentable,
                    "switch case body leaves to several blocks",
                ));
            }
            let falls_through = match exits.iter().next() {
                None => false,
                Some(exit) if Some(*exit) == next_entry => true,
                Some(exit) if Some(*exit) == *follow => false,
                Some(exit) => {
                    return Err(DiagError::new(
                        Stage::Convert,
                        DiagCode::Unrepresentable,
                        format!(
                            "switch case body leaves to b{} instead of the follow or the next case",
                            exit.0
                        ),
                    ))
                }
            };
            let mut body = Vec::new();
            // A `Break` leaf is an empty case that leaves the switch; the
            // `break;` is supplied by the switch renderer, not the case body.
            if !matches!(arena.get(group.region), Some(Region::Break(_))) {
                self.emit_region(group.region, arena, &mut body)?;
            }
            if Some(group.region) == field_default {
                default_body = Some(Box::new(Stmt::Seq(body)));
                continue;
            }
            switch_cases.push(SwitchCase {
                keys: group.keys.iter().copied().map(SwitchKey::Int).collect(),
                body,
                falls_through,
                is_default: group.is_default,
            });
        }

        out.push(Stmt::Switch {
            selector,
            cases: switch_cases,
            default: default_body,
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
            Region::Switch { header, .. } => Ok(*header),
            Region::Loop { header, .. } => Ok(*header),
            Region::Try { body, .. } => self.region_entry(*body, arena),
            Region::Dispatch { entry, .. } => Ok(*entry),
            Region::Labeled { body, .. } => self.region_entry(*body, arena),
            Region::Break(_) | Region::Continue(_) | Region::Return(_) | Region::Throw(_) => {
                Err(internal("terminal region cannot be an arm"))
            }
        }
    }

    fn emit_loop(
        &mut self,
        kind: LoopKind,
        header: BlockId,
        body: crate::ir::RegionId,
        _follow: Option<BlockId>,
        arena: &RegionArena,
        out: &mut Vec<Stmt>,
    ) -> Result<(), DiagError> {
        match kind {
            LoopKind::While => {
                let Some(block) = self.cfg.block(header) else {
                    return Err(internal("missing while header"));
                };
                let Term::Branch {
                    cond,
                    if_true,
                    if_false,
                } = block.term.clone()
                else {
                    return Err(internal("while header is not a branch"));
                };
                let body_entry = self.region_entry(body, arena)?;
                let cond = if body_entry == if_true {
                    self.expr(cond)?
                } else if body_entry == if_false {
                    negate(self.expr(cond)?)
                } else {
                    return Err(internal("while body does not match a header edge"));
                };
                let saved = self.declared.clone();
                let mut header_stmts = Vec::new();
                self.emit_block_values(header, &mut header_stmts)?;
                // A header can be the source edge of a join outside the loop
                // (an exit phi). Its edge assignment must run on every
                // iteration before the exit test, not only on the paths that
                // leave through a `break`.
                self.emit_edge_assignments(header, &mut header_stmts)?;
                if header_stmts.is_empty() {
                    let mut stmts = Vec::new();
                    let result = self.emit_region(body, arena, &mut stmts);
                    self.declared = saved;
                    result?;
                    out.push(Stmt::While {
                        cond,
                        body: Box::new(Stmt::Seq(stmts)),
                    });
                    return Ok(());
                }
                // A javac header can carry statements before its condition.
                // Keep them inside the loop and spell the exit as a guard so
                // they still run on every iteration.
                let condition_bci = cond.bci;
                let guard = Stmt::If {
                    cond: negate(cond),
                    then_: Box::new(Stmt::Break(None)),
                    else_: None,
                };
                header_stmts.push(guard);
                let result = self.emit_region(body, arena, &mut header_stmts);
                self.declared = saved;
                result?;
                let ty = self.types.add_resolved(crate::model::TypeRef::boolean());
                let always = Expr::new(
                    ExprKind::Const(crate::model::Constant::Boolean(true)),
                    ty,
                    condition_bci,
                );
                out.push(Stmt::While {
                    cond: always,
                    body: Box::new(Stmt::Seq(header_stmts)),
                });
                Ok(())
            }
            LoopKind::DoWhile => {
                let latch = self
                    .find_latch(body, arena, header)?
                    .ok_or_else(|| internal("do-while body has no latch to its header"))?;
                self.suppressed_terms.push(latch);
                let saved = self.declared.clone();
                let mut stmts = Vec::new();
                let result = self.emit_region(body, arena, &mut stmts);
                self.declared = saved;
                self.suppressed_terms.pop();
                result?;
                let Some(block) = self.cfg.block(latch) else {
                    return Err(internal("missing do-while latch"));
                };
                let Term::Branch {
                    cond,
                    if_true,
                    if_false,
                } = block.term.clone()
                else {
                    return Err(internal("do-while latch is not a branch"));
                };
                let cond = if if_true == header {
                    self.expr(cond)?
                } else if if_false == header {
                    negate(self.expr(cond)?)
                } else {
                    return Err(internal("do-while latch does not branch to the header"));
                };
                out.push(Stmt::DoWhile {
                    body: Box::new(Stmt::Seq(stmts)),
                    cond,
                });
                Ok(())
            }
            LoopKind::Infinite => {
                let saved = self.declared.clone();
                let mut stmts = Vec::new();
                let result = self.emit_region(body, arena, &mut stmts);
                self.declared = saved;
                result?;
                let ty = self.types.add_resolved(crate::model::TypeRef::boolean());
                let cond = Expr::new(
                    ExprKind::Const(crate::model::Constant::Boolean(true)),
                    ty,
                    0,
                );
                out.push(Stmt::While {
                    cond,
                    body: Box::new(Stmt::Seq(stmts)),
                });
                Ok(())
            }
        }
    }

    fn find_latch(
        &self,
        region: crate::ir::RegionId,
        arena: &RegionArena,
        header: BlockId,
    ) -> Result<Option<BlockId>, DiagError> {
        let Some(region) = arena.get(region) else {
            return Err(internal("missing do-while body region"));
        };
        match region {
            Region::Block(block) => {
                let Some(block) = self.cfg.block(*block) else {
                    return Err(internal("missing do-while latch block"));
                };
                if let Term::Branch {
                    if_true, if_false, ..
                } = &block.term
                {
                    if *if_true == header || *if_false == header {
                        return Ok(Some(block.id));
                    }
                }
                Ok(None)
            }
            Region::Seq(children) => {
                for child in children {
                    if let Some(found) = self.find_latch(*child, arena, header)? {
                        return Ok(Some(found));
                    }
                }
                Ok(None)
            }
            Region::If { then_, else_, .. } => {
                if let Some(found) = self.find_latch(*then_, arena, header)? {
                    return Ok(Some(found));
                }
                match else_ {
                    Some(else_) => self.find_latch(*else_, arena, header),
                    None => Ok(None),
                }
            }
            Region::Loop { body, .. } => self.find_latch(*body, arena, header),
            Region::Try {
                body,
                catches,
                finally_,
            } => {
                if let Some(found) = self.find_latch(*body, arena, header)? {
                    return Ok(Some(found));
                }
                for clause in catches {
                    if let Some(found) = self.find_latch(clause.body, arena, header)? {
                        return Ok(Some(found));
                    }
                }
                match finally_ {
                    Some(finally_) => self.find_latch(*finally_, arena, header),
                    None => Ok(None),
                }
            }
            Region::Labeled { body, .. } => self.find_latch(*body, arena, header),
            Region::Dispatch { .. } => Ok(None),
            Region::Switch { cases, default, .. } => {
                let mut seen = Vec::new();
                for (_, region) in cases {
                    if seen.contains(region) {
                        continue;
                    }
                    seen.push(*region);
                    if let Some(found) = self.find_latch(*region, arena, header)? {
                        return Ok(Some(found));
                    }
                }
                match default {
                    Some(default) => self.find_latch(*default, arena, header),
                    None => Ok(None),
                }
            }
            Region::Break(_) | Region::Continue(_) | Region::Return(_) | Region::Throw(_) => {
                Ok(None)
            }
        }
    }

    fn emit_block(&mut self, block_id: BlockId, out: &mut Vec<Stmt>) -> Result<(), DiagError> {
        let Some(block) = self.cfg.block(block_id) else {
            return Err(internal("missing block"));
        };
        self.emit_block_values(block_id, out)?;
        self.emit_edge_assignments(block_id, out)?;
        if self.suppressed_terms.contains(&block_id) {
            return Ok(());
        }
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
            Term::Switch { .. } => return Err(internal("switch block is not a switch region")),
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
            if self.suppressed_values.contains(&id) {
                continue;
            }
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
                            if self.dispatcher {
                                out.push(Stmt::Assign {
                                    target: LValue::Local(*temp),
                                    op: None,
                                    value: self.build_expr(arg)?,
                                });
                            } else {
                                out.push(Stmt::VarDecl {
                                    local: *temp,
                                    ty: arg_value.ty,
                                    init: Some(self.build_expr(arg)?),
                                });
                            }
                        }
                    }
                    if self.dispatcher {
                        out.push(Stmt::Assign {
                            target: LValue::Local(local),
                            op: None,
                            value: self.build_expr(id)?,
                        });
                    } else {
                        out.push(Stmt::VarDecl {
                            local,
                            ty: value.ty,
                            init: Some(self.build_expr(id)?),
                        });
                    }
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
                    op: None,
                    value: self.expr(incoming)?,
                });
            }
        }
        Ok(())
    }

    fn emit_value(
        &mut self,
        id: ValueId,
        value: &Value,
        out: &mut Vec<Stmt>,
    ) -> Result<(), DiagError> {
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
                let is_parameter = self
                    .vars
                    .get(*local)
                    .is_some_and(|info| info.is_param || info.is_this)
                    || self.parameter_slots.contains(&local.slot);
                let expression = self.expr(stored)?;
                if is_parameter || !self.declared.insert(*local) {
                    out.push(Stmt::Assign {
                        target: LValue::Local(*local),
                        op: None,
                        value: expression,
                    });
                } else {
                    out.push(Stmt::VarDecl {
                        local: *local,
                        ty,
                        init: Some(expression),
                    });
                }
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
                    op: None,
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
                    op: None,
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

fn negate(expr: Expr) -> Expr {
    let ty = expr.ty;
    let bci = expr.bci;
    Expr::new(
        ExprKind::UnOp {
            op: crate::model::UnOpKind::Not,
            value: Box::new(expr),
        },
        ty,
        bci,
    )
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
