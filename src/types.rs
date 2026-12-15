//! Type solving and use-site casts (ADR 0002 §1/§2/§7/§8/§13).
//!
//! Evidence priority: descriptors (already resolved by `lift`) > LVT range >
//! StackMapTable (soft, applied in `lift`) > the lattice in `TypeTable` >
//! `Signature` (print-only, never consulted here). This module is the only
//! writer of `TypeVar.resolved` after `lift`.

use std::collections::BTreeMap;

use crate::diag::{Budget, DiagCode, DiagError, Stage};
use crate::hierarchy::{TypeHierarchy, Verdict};
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::table::{TypeTable, VarInfo, VarTable};
use crate::ir::value::LocalId;
use crate::model::{Constant, Primitive, TypeRef};

/// Which evidence a local variable's declaration carries.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DeclEvidence {
    /// `this` or a parameter descriptor.
    Parameter,
    /// An LVT/LVTT record covers the version.
    Lvt,
    /// Materialized temporary; no source declaration.
    Synthetic,
}

impl DeclEvidence {
    fn of(info: &VarInfo) -> Self {
        if info.is_this || info.is_param {
            DeclEvidence::Parameter
        } else if info.range.is_some() {
            DeclEvidence::Lvt
        } else {
            DeclEvidence::Synthetic
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct UseFlags {
    /// Boolean context: `if` condition, `&&`/`||` operand, `!`.
    boolean: u32,
    /// Numeric context: arithmetic, shift, numeric assignment.
    numeric: u32,
    /// Reference context: receiver, array, `instanceof`, throw.
    reference: u32,
}

impl UseFlags {
    fn record(&mut self, target: Context) {
        match target {
            Context::Boolean => self.boolean = self.boolean.saturating_add(1),
            Context::Numeric => self.numeric = self.numeric.saturating_add(1),
            Context::Reference => self.reference = self.reference.saturating_add(1),
            Context::Any => {}
        }
    }
}

/// A switch whose groups carry `EnumConst` keys is an enum switch.
fn enum_keyed(cases: &[crate::ir::body::SwitchCase]) -> bool {
    cases.iter().any(|case| {
        case.keys
            .iter()
            .any(|key| matches!(key, crate::ir::SwitchKey::EnumConst(_)))
    })
}

/// A switch whose groups carry `Str` keys selects on a `String`.
fn string_keyed(cases: &[crate::ir::body::SwitchCase]) -> bool {
    cases.iter().any(|case| {
        case.keys
            .iter()
            .any(|key| matches!(key, crate::ir::SwitchKey::Str(_)))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    Any,
    Boolean,
    Numeric,
    Reference,
}

impl Context {
    fn of(ty: &TypeRef) -> Self {
        match ty {
            TypeRef::Primitive(Primitive::Boolean) => Context::Boolean,
            TypeRef::Primitive(
                Primitive::Byte
                | Primitive::Char
                | Primitive::Short
                | Primitive::Int
                | Primitive::Long
                | Primitive::Float
                | Primitive::Double,
            ) => Context::Numeric,
            TypeRef::Class(_) | TypeRef::Array(_, _) => Context::Reference,
            TypeRef::Intersection(_) => Context::Reference,
            TypeRef::Primitive(Primitive::Void) | TypeRef::Unknown => Context::Any,
        }
    }
}

/// Coarse solve: decide declaration types for every `VarInfo`.
pub(crate) fn coarse(
    body: &mut Body,
    desc: &crate::model::MethodDescriptor,
    budget: &Budget,
) -> Vec<DiagError> {
    let mut diags = Vec::new();
    let mut changed = true;
    let mut rounds = 0u32;
    while changed {
        if rounds >= budget.max_type_rounds {
            diags.push(DiagError::new(
                Stage::Types,
                DiagCode::TypeSolveDiverged,
                format!(
                    "type solution did not converge in {} rounds",
                    budget.max_type_rounds
                ),
            ));
            break;
        }
        rounds = rounds.saturating_add(1);
        changed = false;
        let uses = collect_uses(body, Context::of(&desc.ret));
        for index in 0..body.vars.vars.len() {
            let Some(info) = body.vars.vars.get(index).cloned() else {
                continue;
            };
            let candidate = solve_var(&info, &body.types, &uses, &mut diags);
            if let Some(var) = body.types.vars.get_mut(info.ty.0 as usize) {
                if var.resolved.as_ref() != Some(&candidate) {
                    var.resolved = Some(candidate);
                    changed = true;
                }
            }
        }
    }
    refine_expr_types(body);
    diags
}

fn refine_expr_types(body: &mut Body) {
    let mut types = std::mem::take(&mut body.types);
    refine_stmt(&mut body.root, &mut types);
    body.types = types;
}

fn refine_stmt(stmt: &mut Stmt, types: &mut TypeTable) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                refine_stmt(stmt, types);
            }
        }
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                refine_expr(init, types);
            }
        }
        Stmt::Assign {
            target,
            op: _,
            value,
        } => {
            refine_lvalue(target, types);
            refine_expr(value, types);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                refine_expr(arg, types);
            }
        }
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => refine_expr(expr, types),
        Stmt::Assert { cond, detail } => {
            refine_expr(cond, types);
            if let Some(detail) = detail {
                refine_expr(detail, types);
            }
        }
        Stmt::If { cond, then_, else_ } => {
            refine_expr(cond, types);
            refine_stmt(then_, types);
            if let Some(else_) = else_ {
                refine_stmt(else_, types);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            refine_expr(selector, types);
            for case in cases {
                for stmt in &mut case.body {
                    refine_stmt(stmt, types);
                }
            }
            if let Some(default) = default {
                refine_stmt(default, types);
            }
        }
        Stmt::While { cond, body } => {
            refine_expr(cond, types);
            refine_stmt(body, types);
        }
        Stmt::DoWhile { body, cond } => {
            refine_stmt(body, types);
            refine_expr(cond, types);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                refine_stmt(stmt, types);
            }
            if let Some(cond) = cond {
                refine_expr(cond, types);
            }
            refine_stmt(body, types);
        }
        Stmt::ForEach { iterable, body, .. } => {
            refine_expr(iterable, types);
            refine_stmt(body, types);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                refine_expr(&mut resource.init, types);
            }
            refine_stmt(body, types);
            for clause in catches {
                refine_stmt(&mut clause.body, types);
            }
            if let Some(finally_) = finally_ {
                refine_stmt(finally_, types);
            }
        }
        Stmt::Labeled { body, .. } => refine_stmt(body, types),
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => refine_expr(expr, types),
        Stmt::Synchronized { lock, body } => {
            refine_expr(lock, types);
            refine_stmt(body, types);
        }
        Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn refine_lvalue(target: &mut LValue, types: &mut TypeTable) {
    match target {
        LValue::Local(_) => {}
        LValue::Field { target, .. } => {
            if let Some(target) = target {
                refine_expr(target, types);
            }
        }
        LValue::Array { array, index } => {
            refine_expr(array, types);
            refine_expr(index, types);
        }
    }
}

fn refine_expr(expr: &mut Expr, types: &mut TypeTable) {
    match &mut expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {
        }
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                refine_expr(target, types);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            refine_expr(array, types);
            refine_expr(index, types);
        }
        ExprKind::Invoke { args, .. } => {
            for arg in args {
                refine_expr(arg, types);
            }
        }
        ExprKind::NewArray { dims, .. } => {
            for dim in dims {
                refine_expr(dim, types);
            }
        }
        ExprKind::ArrayInit { values, .. } => {
            for value in values {
                refine_expr(value, types);
            }
        }
        ExprKind::Cast { value, .. } => refine_expr(value, types),
        ExprKind::BinOp { op, lhs, rhs } => {
            refine_expr(lhs, types);
            refine_expr(rhs, types);
            let result = match op {
                crate::model::BinOpKind::Eq
                | crate::model::BinOpKind::Ne
                | crate::model::BinOpKind::Lt
                | crate::model::BinOpKind::Le
                | crate::model::BinOpKind::Gt
                | crate::model::BinOpKind::Ge
                | crate::model::BinOpKind::LogicalAnd
                | crate::model::BinOpKind::LogicalOr => TypeRef::boolean(),
                crate::model::BinOpKind::Shl
                | crate::model::BinOpKind::Shr
                | crate::model::BinOpKind::UShr => {
                    let left = types.resolved(lhs.ty);
                    if matches!(left, TypeRef::Primitive(Primitive::Long)) {
                        TypeRef::Primitive(Primitive::Long)
                    } else {
                        TypeRef::int()
                    }
                }
                _ => promote(&types.resolved(lhs.ty), &types.resolved(rhs.ty)),
            };
            set_expr_type(expr, types, result);
        }
        ExprKind::UnOp { op, value } => {
            refine_expr(value, types);
            let result = match op {
                crate::model::UnOpKind::Not => TypeRef::boolean(),
                crate::model::UnOpKind::Neg => promote(&types.resolved(value.ty), &TypeRef::int()),
            };
            set_expr_type(expr, types, result);
        }
        ExprKind::InstanceOf { value, .. } => {
            refine_expr(value, types);
            set_expr_type(expr, types, TypeRef::boolean());
        }
        ExprKind::Length(value) => {
            refine_expr(value, types);
            set_expr_type(expr, types, TypeRef::int());
        }
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                refine_expr(capture, types);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                refine_expr(receiver, types);
            }
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            refine_expr(cond, types);
            refine_expr(then_, types);
            refine_expr(else_, types);
            let left = types.resolved(then_.ty);
            let right = types.resolved(else_.ty);
            let result = if left == right {
                left
            } else if left.is_unknown() {
                right
            } else if right.is_unknown() {
                left
            } else if Context::of(&left) == Context::Numeric {
                promote(&left, &right)
            } else {
                TypeRef::object()
            };
            set_expr_type(expr, types, result);
        }
    }
}

fn set_expr_type(expr: &mut Expr, types: &mut TypeTable, result: TypeRef) {
    if types.resolved(expr.ty) != result {
        let id = types.add_resolved(result);
        expr.ty = id;
    }
}

fn promote(left: &TypeRef, right: &TypeRef) -> TypeRef {
    use Primitive::*;
    let rank = |ty: &TypeRef| match ty {
        TypeRef::Primitive(Double) => 4,
        TypeRef::Primitive(Float) => 3,
        TypeRef::Primitive(Long) => 2,
        TypeRef::Primitive(Byte | Short | Char | Int | Boolean) => 1,
        _ => 0,
    };
    let left_rank = rank(left);
    let right_rank = rank(right);
    if left_rank == 0 || right_rank == 0 {
        return TypeRef::int();
    }
    match left_rank.max(right_rank) {
        4 => TypeRef::Primitive(Double),
        3 => TypeRef::Primitive(Float),
        2 => TypeRef::Primitive(Long),
        _ => TypeRef::int(),
    }
}

/// Fine solve: resolve remaining unknowns and insert use-site casts.
pub(crate) fn fine(
    body: &mut Body,
    desc: &crate::model::MethodDescriptor,
    hierarchy: &TypeHierarchy,
) -> Vec<DiagError> {
    let mut diags = Vec::new();
    {
        let mut walker = Walker {
            types: &mut body.types,
            vars: &body.vars,
            hierarchy,
        };
        let root = &mut body.root;
        let ret = desc.ret.clone();
        walker.stmt(root, &ret);
    }
    let mut sanitize_diags = sanitize(body);
    diags.append(&mut sanitize_diags);
    diags
}

fn solve_var(
    info: &VarInfo,
    types: &TypeTable,
    uses: &BTreeMap<LocalId, UseFlags>,
    diags: &mut Vec<DiagError>,
) -> TypeRef {
    let current = types.resolved(info.ty);
    let flags = uses.get(&info.local).copied().unwrap_or_default();
    let evidence = DeclEvidence::of(info);

    if matches!(current, TypeRef::Primitive(Primitive::Boolean)) && flags.numeric > 0 {
        diags.push(DiagError::new(
            Stage::Types,
            DiagCode::TypeWidened,
            format!(
                "boolean local x{}.{} is used in a numeric context; widened to int",
                info.local.slot, info.local.version
            ),
        ));
        return TypeRef::int();
    }

    if evidence == DeclEvidence::Synthetic
        && matches!(
            current,
            TypeRef::Primitive(Primitive::Byte | Primitive::Short | Primitive::Char)
        )
    {
        diags.push(DiagError::new(
            Stage::Types,
            DiagCode::TypeWidened,
            format!(
                "narrow local x{}.{} has no declaration evidence; widened to int",
                info.local.slot, info.local.version
            ),
        ));
        return TypeRef::int();
    }

    current
}

// ---------------------------------------------------------------------------
// Use-site evidence for the boolean/narrow rules.

fn collect_uses(body: &Body, ret: Context) -> BTreeMap<LocalId, UseFlags> {
    let mut uses = BTreeMap::new();
    walk_uses_stmt(&body.root, ret, &body.types, &body.vars, &mut uses);
    uses
}

fn walk_uses_stmt(
    stmt: &Stmt,
    expected: Context,
    types: &TypeTable,
    vars: &VarTable,
    uses: &mut BTreeMap<LocalId, UseFlags>,
) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                walk_uses_stmt(stmt, expected, types, vars, uses);
            }
        }
        Stmt::VarDecl { ty, init, .. } => {
            let target = Context::of(&types.resolved(*ty));
            if let Some(init) = init {
                walk_uses_expr(init, target, uses);
            }
        }
        Stmt::Assign { target, op, value } => {
            let expected = lvalue_context(target, types, vars);
            walk_uses_expr(value, expected, uses);
            if op.is_some() {
                walk_uses_lvalue_read(target, types, vars, uses);
            } else {
                walk_uses_lvalue(target, uses);
            }
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                walk_uses_expr(arg, Context::Any, uses);
            }
        }
        Stmt::Expr(expr) => walk_uses_expr(expr, Context::Any, uses),
        Stmt::If { cond, then_, else_ } => {
            walk_uses_expr(cond, Context::Boolean, uses);
            walk_uses_stmt(then_, expected, types, vars, uses);
            if let Some(else_) = else_ {
                walk_uses_stmt(else_, expected, types, vars, uses);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            // `tableswitch`/`lookupswitch` select on an int; a restored enum
            // switch selects on the enum's own type, and a string switch on a
            // `String` reference.
            let context = if enum_keyed(cases) {
                Context::Any
            } else if string_keyed(cases) {
                Context::Reference
            } else {
                Context::Numeric
            };
            walk_uses_expr(selector, context, uses);
            for case in cases {
                for stmt in &case.body {
                    walk_uses_stmt(stmt, expected, types, vars, uses);
                }
            }
            if let Some(default) = default {
                walk_uses_stmt(default, expected, types, vars, uses);
            }
        }
        Stmt::While { cond, body } => {
            walk_uses_expr(cond, Context::Boolean, uses);
            walk_uses_stmt(body, expected, types, vars, uses);
        }
        Stmt::DoWhile { body, cond } => {
            walk_uses_stmt(body, expected, types, vars, uses);
            walk_uses_expr(cond, Context::Boolean, uses);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for stmt in init.iter().chain(update.iter()) {
                walk_uses_stmt(stmt, expected, types, vars, uses);
            }
            if let Some(cond) = cond {
                walk_uses_expr(cond, Context::Boolean, uses);
            }
            walk_uses_stmt(body, expected, types, vars, uses);
        }
        Stmt::ForEach { iterable, body, .. } => {
            walk_uses_expr(iterable, Context::Reference, uses);
            walk_uses_stmt(body, expected, types, vars, uses);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                let target = Context::of(&types.resolved(resource.ty));
                walk_uses_expr(&resource.init, target, uses);
                if let Some(flags) = uses.get_mut(&resource.local) {
                    let _ = flags;
                }
            }
            walk_uses_stmt(body, expected, types, vars, uses);
            for clause in catches {
                walk_uses_stmt(&clause.body, expected, types, vars, uses);
            }
            if let Some(finally_) = finally_ {
                walk_uses_stmt(finally_, expected, types, vars, uses);
            }
        }
        Stmt::Labeled { body, .. } => walk_uses_stmt(body, expected, types, vars, uses),
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => {
            walk_uses_expr(expr, Context::Reference, uses)
        }
        Stmt::Synchronized { lock, body } => {
            walk_uses_expr(lock, Context::Reference, uses);
            walk_uses_stmt(body, expected, types, vars, uses);
        }
        Stmt::Return(Some(expr)) => walk_uses_expr(expr, expected, uses),
        Stmt::Return(None) | Stmt::Empty => {}
        Stmt::Throw(expr) => walk_uses_expr(expr, Context::Reference, uses),
        Stmt::Assert { cond, detail } => {
            walk_uses_expr(cond, Context::Boolean, uses);
            if let Some(detail) = detail {
                walk_uses_expr(detail, Context::Any, uses);
            }
        }
    }
}

fn walk_uses_lvalue_read(
    target: &LValue,
    types: &TypeTable,
    vars: &VarTable,
    uses: &mut BTreeMap<LocalId, UseFlags>,
) {
    if let LValue::Local(local) = target {
        if let Some(info) = vars.get(*local) {
            uses.entry(*local)
                .or_default()
                .record(Context::of(&types.resolved(info.ty)));
        }
        return;
    }
    walk_uses_lvalue(target, uses);
}

fn walk_uses_lvalue(target: &LValue, uses: &mut BTreeMap<LocalId, UseFlags>) {
    match target {
        // A write target is not a read; it stays in the map only so a later
        // read of the same version is recorded.
        LValue::Local(_) => {}
        LValue::Field { target, .. } => {
            if let Some(target) = target {
                walk_uses_expr(target, Context::Reference, uses);
            }
        }
        LValue::Array { array, index } => {
            walk_uses_expr(array, Context::Reference, uses);
            walk_uses_expr(index, Context::Numeric, uses);
        }
    }
}

fn lvalue_context(target: &LValue, types: &TypeTable, vars: &VarTable) -> Context {
    match target {
        LValue::Local(local) => vars
            .get(*local)
            .map(|info| Context::of(&types.resolved(info.ty)))
            .unwrap_or(Context::Any),
        LValue::Field { desc, .. } => Context::of(desc),
        LValue::Array { array, .. } => types
            .resolved(array.ty)
            .element_type()
            .map(|element| Context::of(&element))
            .unwrap_or(Context::Any),
    }
}

fn walk_uses_expr(expr: &Expr, expected: Context, uses: &mut BTreeMap<LocalId, UseFlags>) {
    match &expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(_) | ExprKind::OuterThis { .. } => {}
        ExprKind::Local(local) => uses.entry(*local).or_default().record(expected),
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                walk_uses_expr(target, Context::Reference, uses);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            walk_uses_expr(array, Context::Reference, uses);
            walk_uses_expr(index, Context::Numeric, uses);
        }
        ExprKind::Invoke {
            kind, args, desc, ..
        } => {
            let mut offset = 0usize;
            if *kind != crate::model::InvokeKind::Static {
                if let Some(receiver) = args.first() {
                    walk_uses_expr(receiver, Context::Reference, uses);
                }
                offset = 1;
            }
            for (index, arg) in args.iter().skip(offset).enumerate() {
                let param = desc
                    .params
                    .get(index)
                    .map(Context::of)
                    .unwrap_or(Context::Any);
                walk_uses_expr(arg, param, uses);
            }
        }
        ExprKind::New(_) => {}
        ExprKind::NewArray { dims, .. } => {
            for dim in dims {
                walk_uses_expr(dim, Context::Numeric, uses);
            }
        }
        ExprKind::ArrayInit { elem, values } => {
            let element = elem
                .element_type()
                .map(|element| Context::of(&element))
                .unwrap_or(Context::Any);
            for value in values {
                walk_uses_expr(value, element, uses);
            }
        }
        ExprKind::Cast { value, .. } => {
            walk_uses_expr(value, Context::Any, uses);
        }
        ExprKind::BinOp { op, lhs, rhs } => {
            use crate::model::BinOpKind::*;
            let context = match op {
                LogicalAnd | LogicalOr => Context::Boolean,
                Eq | Ne | Lt | Le | Gt | Ge => Context::Any,
                Add | Sub | Mul | Div | Rem | And | Or | Xor | Shl | Shr | UShr => Context::Numeric,
            };
            walk_uses_expr(lhs, context, uses);
            walk_uses_expr(rhs, context, uses);
        }
        ExprKind::UnOp { op, value } => {
            let context = match op {
                crate::model::UnOpKind::Not => Context::Boolean,
                crate::model::UnOpKind::Neg => Context::Numeric,
            };
            walk_uses_expr(value, context, uses);
        }
        ExprKind::InstanceOf { value, .. } => {
            walk_uses_expr(value, Context::Reference, uses);
        }
        ExprKind::Length(value) => walk_uses_expr(value, Context::Reference, uses),
        ExprKind::Ternary { cond, then_, else_ } => {
            walk_uses_expr(cond, Context::Boolean, uses);
            walk_uses_expr(then_, expected, uses);
            walk_uses_expr(else_, expected, uses);
        }
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                walk_uses_expr(capture, Context::Any, uses);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                walk_uses_expr(receiver, Context::Reference, uses);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Fine pass: casts and boxing restoration.

struct Walker<'a, 'h> {
    types: &'a mut TypeTable,
    vars: &'a VarTable,
    hierarchy: &'a TypeHierarchy<'h>,
}

impl<'a, 'h> Walker<'a, 'h> {
    fn stmt(&mut self, stmt: &mut Stmt, ret: &TypeRef) {
        match stmt {
            Stmt::LocalClass(_) => {}
            Stmt::Seq(stmts) => {
                for stmt in stmts {
                    self.stmt(stmt, ret);
                }
            }
            Stmt::VarDecl { ty, init, .. } => {
                let target = self.types.resolved(*ty);
                if let Some(init) = init {
                    self.expr(init, &target);
                }
            }
            Stmt::Assign {
                target,
                op: _,
                value,
            } => {
                let expected = self.lvalue_type(target);
                self.expr(value, &expected);
                self.lvalue(target);
            }
            Stmt::CtorCall { args, .. } => {
                for arg in args {
                    self.expr_any(arg);
                }
            }
            Stmt::Expr(expr) => self.expr_any(expr),
            Stmt::If { cond, then_, else_ } => {
                let boolean = TypeRef::boolean();
                self.expr(cond, &boolean);
                self.stmt(then_, ret);
                if let Some(else_) = else_ {
                    self.stmt(else_, ret);
                }
            }
            Stmt::Switch {
                selector,
                cases,
                default,
            } => {
                // A restored enum or string switch selects on its own value
                // type, not on an int (ADR 0022 §11, ADR 0030 §2).
                let expected = if enum_keyed(cases) || string_keyed(cases) {
                    self.types.resolved(selector.ty)
                } else {
                    TypeRef::int()
                };
                self.expr(selector, &expected);
                for case in cases {
                    for stmt in &mut case.body {
                        self.stmt(stmt, ret);
                    }
                }
                if let Some(default) = default {
                    self.stmt(default, ret);
                }
            }
            Stmt::While { cond, body } => {
                self.expr(cond, &TypeRef::boolean());
                self.stmt(body, ret);
            }
            Stmt::DoWhile { body, cond } => {
                self.stmt(body, ret);
                self.expr(cond, &TypeRef::boolean());
            }
            Stmt::For {
                init,
                cond,
                update,
                body,
            } => {
                for stmt in init.iter_mut().chain(update.iter_mut()) {
                    self.stmt(stmt, ret);
                }
                if let Some(cond) = cond {
                    self.expr(cond, &TypeRef::boolean());
                }
                self.stmt(body, ret);
            }
            Stmt::ForEach { iterable, body, .. } => {
                self.expr_any(iterable);
                self.stmt(body, ret);
            }
            Stmt::Try {
                resources,
                body,
                catches,
                finally_,
            } => {
                for resource in resources {
                    let target = self.types.resolved(resource.ty);
                    self.expr(&mut resource.init, &target);
                }
                self.stmt(body, ret);
                for clause in catches {
                    self.stmt(&mut clause.body, ret);
                }
                if let Some(finally_) = finally_ {
                    self.stmt(finally_, ret);
                }
            }
            Stmt::Labeled { body, .. } => self.stmt(body, ret),
            Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => self.expr_any(expr),
            Stmt::Synchronized { lock, body } => {
                self.expr_any(lock);
                self.stmt(body, ret);
            }
            Stmt::Return(value) => {
                if let Some(value) = value {
                    let target = ret.clone();
                    self.expr(value, &target);
                }
            }
            Stmt::Throw(expr) => self.expr_any(expr),
            Stmt::Assert { cond, detail } => {
                let boolean = TypeRef::boolean();
                self.expr(cond, &boolean);
                if let Some(detail) = detail {
                    self.expr_any(detail);
                }
            }
            Stmt::Empty => {}
        }
    }

    fn lvalue_type(&self, target: &LValue) -> TypeRef {
        match target {
            LValue::Local(local) => self
                .vars
                .get(*local)
                .map(|info| self.types.resolved(info.ty))
                .unwrap_or(TypeRef::Unknown),
            LValue::Field { desc, .. } => desc.clone(),
            LValue::Array { array, .. } => self
                .types
                .resolved(array.ty)
                .element_type()
                .unwrap_or(TypeRef::Unknown),
        }
    }

    fn lvalue(&mut self, target: &mut LValue) {
        match target {
            LValue::Local(_) => {}
            LValue::Field { target, .. } => {
                if let Some(target) = target {
                    self.expr_any(target);
                }
            }
            LValue::Array { array, index } => {
                self.expr_any(array);
                let int = TypeRef::int();
                self.expr(index, &int);
            }
        }
    }

    fn expr_any(&mut self, expr: &mut Expr) {
        let any = TypeRef::Unknown;
        self.expr(expr, &any);
    }

    fn expr(&mut self, expr: &mut Expr, target: &TypeRef) {
        self.retype_children(expr);
        self.coerce(expr, target);
    }

    fn retype_children(&mut self, expr: &mut Expr) {
        // The Ternary arm refines its own `TypeVar` in place; copy the id
        // before the `kind` borrow so the arm can write it back.
        let own_ty = expr.ty;
        match &mut expr.kind {
            ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
            ExprKind::Const(_)
            | ExprKind::Local(_)
            | ExprKind::New(_)
            | ExprKind::OuterThis { .. } => {}
            ExprKind::FieldGet { target, .. } => {
                if let Some(target) = target {
                    self.expr_any(target);
                }
            }
            ExprKind::ArrayLoad { array, index } => {
                self.expr_any(array);
                let int = TypeRef::int();
                self.expr(index, &int);
            }
            ExprKind::Invoke {
                kind,
                owner,
                desc,
                args,
                ..
            } => {
                let mut offset = 0usize;
                if *kind != crate::model::InvokeKind::Static {
                    if let Some(receiver) = args.first_mut() {
                        // The owner is a `ClassRef` identity and may name an
                        // array class (`[B.clone()`), so it must be decoded
                        // before it becomes a coercion target (ADR 0031).
                        let owner_ty = crate::model::class_name_to_type(owner.as_str());
                        self.expr(receiver, &owner_ty);
                    }
                    offset = 1;
                }
                for (index, arg) in args.iter_mut().skip(offset).enumerate() {
                    let param = desc.params.get(index).cloned().unwrap_or(TypeRef::Unknown);
                    self.expr(arg, &param);
                }
            }
            ExprKind::NewArray { dims, .. } => {
                let int = TypeRef::int();
                for dim in dims {
                    self.expr(dim, &int);
                }
            }
            ExprKind::ArrayInit { elem, values } => {
                let element = elem.element_type().unwrap_or(TypeRef::Unknown);
                for value in values {
                    self.expr(value, &element);
                }
            }
            ExprKind::Cast { value, .. } => {
                let any = TypeRef::Unknown;
                self.expr(value, &any);
            }
            ExprKind::BinOp { lhs, rhs, .. } => {
                let any = TypeRef::Unknown;
                self.expr(lhs, &any);
                self.expr(rhs, &any);
            }
            ExprKind::UnOp { value, .. } => {
                let any = TypeRef::Unknown;
                self.expr(value, &any);
            }
            ExprKind::InstanceOf { value, .. } => {
                let any = TypeRef::Unknown;
                self.expr(value, &any);
            }
            ExprKind::Length(value) => {
                let any = TypeRef::Unknown;
                self.expr(value, &any);
            }
            ExprKind::Lambda { captures, .. } => {
                for capture in captures {
                    self.expr_any(capture);
                }
            }
            ExprKind::MethodRef {
                owner, receiver, ..
            } => {
                if let Some(receiver) = receiver {
                    let owner_ty = crate::model::class_name_to_type(owner.as_str());
                    self.expr(receiver, &owner_ty);
                }
            }
            ExprKind::Ternary { cond, then_, else_ } => {
                let boolean = TypeRef::boolean();
                self.expr(cond, &boolean);
                let merge = self.merge_point(own_ty, then_, else_);
                if let Some(var) = self.types.vars.get_mut(own_ty.0 as usize) {
                    var.resolved = Some(merge.clone());
                }
                self.expr(then_, &merge);
                self.expr(else_, &merge);
            }
        }
    }

    /// Evidence order for a merge point (ADR 0023 §2). The result is written
    /// to the Ternary's own `TypeVar`; the assigned local is never touched.
    fn merge_point(
        &self,
        own_ty: crate::ir::table::TypeVarId,
        then_: &Expr,
        else_: &Expr,
    ) -> TypeRef {
        let first = self.merge_branch(then_);
        let second = self.merge_branch(else_);
        // 1. Both arms solved and equal (non-Unknown/void): use it.
        if !first.is_unknown() && !second.is_unknown() && !first.is_void() && !second.is_void() {
            if first == second {
                return first;
            }
        } else if first.is_unknown() != second.is_unknown() {
            // 2. One arm unknown (typically `null`): use the other.
            let other = if first.is_unknown() { &second } else { &first };
            if !other.is_unknown() && !other.is_void() {
                return other.clone();
            }
        }
        // 3. The merge temporary/assigned local's TypeVar.
        let seed = self.merge_arm(own_ty);
        let seed = (!seed.is_unknown()).then_some(seed);
        if let Some(seed) = &seed {
            if !seed.is_void() && seed != &TypeRef::object() {
                return seed.clone();
            }
        }
        let merge = seed.unwrap_or(TypeRef::Unknown);
        // 4. `Object`/`Unknown` merge point with two classes: common supertype.
        if merge.is_unknown() || merge == TypeRef::object() {
            if let (TypeRef::Class(left), TypeRef::Class(right)) = (&first, &second) {
                if left != right {
                    if let Some(common) = self.hierarchy.common_supertype(left, right) {
                        return TypeRef::Class(common);
                    }
                }
            }
        }
        // 5. Keep the merge point; primitives still promote instead of
        // narrowing, everything else falls back to `Object`.
        if !merge.is_unknown() && !merge.is_void() {
            return merge;
        }
        match (Context::of(&first), Context::of(&second)) {
            (Context::Numeric, Context::Numeric) => promote(&first, &second),
            _ => TypeRef::object(),
        }
    }

    /// A branch type. A `null` literal is unknown even when its `TypeVar`
    /// carries an `Object` upper bound, so rule 2 can pick the other arm.
    fn merge_branch(&self, expr: &Expr) -> TypeRef {
        if matches!(expr.kind, ExprKind::Const(Constant::Null)) {
            return TypeRef::Unknown;
        }
        self.merge_arm(expr.ty)
    }

    /// A branch/merge type that keeps `Unknown` unknown: `TypeTable::resolved`
    /// never returns `Unknown` (it falls back to `int` for printing), which
    /// would make a `null` arm look like a primitive here.
    fn merge_arm(&self, id: crate::ir::table::TypeVarId) -> TypeRef {
        if let Some(var) = self.types.get(id) {
            if let Some(resolved) = &var.resolved {
                if !resolved.is_unknown() {
                    return resolved.clone();
                }
            }
            if !var.lower.is_unknown() {
                return var.lower.clone();
            }
            if !var.upper.is_unknown() && !var.upper.is_void() {
                return var.upper.clone();
            }
        }
        TypeRef::Unknown
    }

    fn coerce(&mut self, expr: &mut Expr, target: &TypeRef) {
        self.retype_constant(expr, target);
        if target.is_unknown() || target.is_void() {
            return;
        }
        if self.restore_boxing(expr, target) {
            return;
        }
        let source = self.types.resolved(expr.ty);
        if source.is_unknown() {
            let id = self.types.add_resolved(target.clone());
            expr.ty = id;
            return;
        }
        if needs_cast(&source, target, expr, self.hierarchy) {
            let to = target.clone();
            let id = self.types.add_resolved(to.clone());
            let kind = ExprKind::Cast {
                value: Box::new(expr.clone()),
                to,
            };
            *expr = Expr::new(kind, id, expr.bci);
        }
    }

    /// Turn a boolean literal stored in an int slot into `0`/`1` and an int
    /// literal stored in a boolean slot into `true`/`false`. Narrow int
    /// literals that fit the target take the target type, so no cast is added.
    fn retype_constant(&mut self, expr: &mut Expr, target: &TypeRef) {
        let mut replacement: Option<(Constant, TypeRef)> = None;
        if let ExprKind::Const(constant) = &expr.kind {
            match (constant, target) {
                (Constant::Boolean(value), TypeRef::Primitive(Primitive::Int)) => {
                    replacement = Some((Constant::Int(i32::from(*value)), TypeRef::int()));
                }
                (Constant::Int(value @ (0 | 1)), TypeRef::Primitive(Primitive::Boolean)) => {
                    replacement = Some((Constant::Boolean(*value == 1), TypeRef::boolean()));
                }
                (
                    Constant::Int(value),
                    TypeRef::Primitive(
                        primitive @ (Primitive::Byte | Primitive::Short | Primitive::Char),
                    ),
                ) if is_int_literal_in_range(*value, *primitive) => {
                    replacement = Some((constant.clone(), TypeRef::Primitive(*primitive)));
                }
                _ => {}
            }
        }
        if let Some((constant, ty)) = replacement {
            let id = self.types.add_resolved(ty);
            expr.kind = ExprKind::Const(constant);
            expr.ty = id;
        }
    }

    /// Restore implicit boxing/unboxing when the use-site declaration gives
    /// exactly one wrapper type (ADR 0002 §8).
    fn restore_boxing(&mut self, expr: &mut Expr, target: &TypeRef) -> bool {
        if let ExprKind::Invoke {
            kind: crate::model::InvokeKind::Static,
            owner,
            name,
            args,
            desc,
        } = &expr.kind
        {
            if &**name == "valueOf"
                && args.len() == 1
                && desc.params.len() == 1
                && boxed_primitive(target) == Some(primitive_of(&desc.params[0]))
                && wrapper_of(primitive_of(&desc.params[0]))
                    .is_some_and(|wrapper| wrapper == owner.as_str())
            {
                let kind = std::mem::replace(&mut expr.kind, ExprKind::Const(Constant::Null));
                if let ExprKind::Invoke { mut args, .. } = kind {
                    let mut value = args.remove(0);
                    let id = self.types.add_resolved(target.clone());
                    value.ty = id;
                    *expr = value;
                    return true;
                }
            }
        }

        if let ExprKind::Invoke {
            kind: crate::model::InvokeKind::Virtual | crate::model::InvokeKind::Special,
            owner,
            name,
            args,
            desc,
        } = &expr.kind
        {
            let unboxed = unbox_method(owner.as_str(), name);
            let want = match target {
                TypeRef::Primitive(primitive) => Some(*primitive),
                _ => None,
            };
            if args.len() == 1 {
                if let (Some(unboxed), Some(want)) = (unboxed, want) {
                    if unboxed == want
                        && unboxed == primitive_of(&desc.ret)
                        && matches!(
                            self.types.resolved(args[0].ty),
                            TypeRef::Class(class) if class == *owner
                        )
                    {
                        let kind =
                            std::mem::replace(&mut expr.kind, ExprKind::Const(Constant::Null));
                        if let ExprKind::Invoke { mut args, .. } = kind {
                            let mut receiver = args.remove(0);
                            let id = self.types.add_resolved(TypeRef::Primitive(unboxed));
                            receiver.ty = id;
                            *expr = receiver;
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

fn is_int_literal_in_range(value: i32, primitive: Primitive) -> bool {
    match primitive {
        Primitive::Byte => i8::try_from(value).is_ok(),
        Primitive::Short => i16::try_from(value).is_ok(),
        Primitive::Char => u16::try_from(value).is_ok(),
        _ => false,
    }
}

fn primitive_of(ty: &TypeRef) -> Primitive {
    match ty {
        TypeRef::Primitive(primitive) => *primitive,
        _ => Primitive::Void,
    }
}

fn needs_cast(source: &TypeRef, target: &TypeRef, expr: &Expr, hierarchy: &TypeHierarchy) -> bool {
    if source == target {
        return false;
    }
    if let ExprKind::Cast { to, .. } = &expr.kind {
        if to == target || widens_target(to, target) {
            return false;
        }
        // An intersection type is already a subtype of each of its bounds.
        if let TypeRef::Intersection(parts) = to {
            if parts.iter().any(|part| part == target)
                || matches!(target, TypeRef::Class(class) if class.as_str() == "java/lang/Object")
            {
                return false;
            }
        }
    }
    if matches!(expr.kind, ExprKind::Const(Constant::Null))
        && matches!(target, TypeRef::Class(_) | TypeRef::Array(_, _))
    {
        return false;
    }
    match (source, target) {
        (TypeRef::Primitive(from), TypeRef::Primitive(to)) => {
            if matches!(expr.kind, ExprKind::Const(_)) && is_constant_compatible(expr, *to) {
                return false;
            }
            !widens(*from, *to)
        }
        (TypeRef::Primitive(from), TypeRef::Class(_)) => {
            if boxed_primitive(target) == Some(*from) {
                return false;
            }
            !matches!(target, TypeRef::Class(class) if class.as_str() == "java/lang/Object")
        }
        (TypeRef::Class(_), TypeRef::Primitive(to)) => !matches!(
            unboxed_primitive(source),
            Some(primitive) if primitive == *to
        ),
        (TypeRef::Class(_), TypeRef::Class(to)) => {
            if to.as_str() == "java/lang/Object" {
                return false;
            }
            if let TypeRef::Class(from) = source {
                if hierarchy.is_subtype(from, to) == Verdict::Yes {
                    return false;
                }
            }
            true
        }
        (TypeRef::Array(_, _), TypeRef::Class(to)) => to.as_str() != "java/lang/Object",
        (TypeRef::Class(_), TypeRef::Array(_, _)) => true,
        (TypeRef::Array(_, _), TypeRef::Array(_, _)) => true,
        (TypeRef::Primitive(_), TypeRef::Array(_, _))
        | (TypeRef::Array(_, _), TypeRef::Primitive(_)) => true,
        (TypeRef::Intersection(_), _) | (_, TypeRef::Intersection(_)) => false,
        (TypeRef::Unknown, _) | (_, TypeRef::Unknown) => false,
    }
}

fn widens_target(from: &TypeRef, to: &TypeRef) -> bool {
    match (from, to) {
        (TypeRef::Primitive(from), TypeRef::Primitive(to)) => widens(*from, *to),
        (TypeRef::Class(_), TypeRef::Class(to)) => to.as_str() == "java/lang/Object",
        _ => false,
    }
}

fn widens(from: Primitive, to: Primitive) -> bool {
    use Primitive::*;
    from == to
        || matches!(
            (from, to),
            (Byte, Short | Int | Long | Float | Double)
                | (Short, Int | Long | Float | Double)
                | (Char, Int | Long | Float | Double)
                | (Int, Long | Float | Double)
                | (Long, Float | Double)
                | (Float, Double)
        )
}

fn is_constant_compatible(expr: &Expr, primitive: Primitive) -> bool {
    let ExprKind::Const(constant) = &expr.kind else {
        return false;
    };
    match (constant, primitive) {
        (Constant::Int(value), Primitive::Byte) => i8::try_from(*value).is_ok(),
        (Constant::Int(value), Primitive::Short) => i16::try_from(*value).is_ok(),
        (Constant::Int(value), Primitive::Char) => u16::try_from(*value).is_ok(),
        (Constant::Int(_), Primitive::Int) => true,
        (Constant::Char(_), Primitive::Char) => true,
        (Constant::Char(_), Primitive::Int) => true,
        (Constant::Boolean(_), Primitive::Boolean) => true,
        _ => false,
    }
}

fn boxed_primitive(ty: &TypeRef) -> Option<Primitive> {
    let TypeRef::Class(class) = ty else {
        return None;
    };
    Some(match class.as_str() {
        "java/lang/Integer" => Primitive::Int,
        "java/lang/Long" => Primitive::Long,
        "java/lang/Boolean" => Primitive::Boolean,
        "java/lang/Character" => Primitive::Char,
        "java/lang/Byte" => Primitive::Byte,
        "java/lang/Short" => Primitive::Short,
        "java/lang/Float" => Primitive::Float,
        "java/lang/Double" => Primitive::Double,
        _ => return None,
    })
}

fn wrapper_of(primitive: Primitive) -> Option<&'static str> {
    Some(match primitive {
        Primitive::Int => "java/lang/Integer",
        Primitive::Long => "java/lang/Long",
        Primitive::Boolean => "java/lang/Boolean",
        Primitive::Char => "java/lang/Character",
        Primitive::Byte => "java/lang/Byte",
        Primitive::Short => "java/lang/Short",
        Primitive::Float => "java/lang/Float",
        Primitive::Double => "java/lang/Double",
        Primitive::Void => return None,
    })
}

fn unboxed_primitive(ty: &TypeRef) -> Option<Primitive> {
    boxed_primitive(ty)
}

fn unbox_method(owner: &str, name: &str) -> Option<Primitive> {
    Some(match (owner, name) {
        ("java/lang/Integer", "intValue") => Primitive::Int,
        ("java/lang/Long", "longValue") => Primitive::Long,
        ("java/lang/Boolean", "booleanValue") => Primitive::Boolean,
        ("java/lang/Character", "charValue") => Primitive::Char,
        ("java/lang/Byte", "byteValue") => Primitive::Byte,
        ("java/lang/Short", "shortValue") => Primitive::Short,
        ("java/lang/Float", "floatValue") => Primitive::Float,
        ("java/lang/Double", "doubleValue") => Primitive::Double,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Unknown sanitising.

/// Clear `TypeRef::Unknown` from every type-bearing IR-B node. `TypeVar`
/// resolution already falls back; this handles the direct `TypeRef` fields.
pub(crate) fn sanitize(body: &mut Body) -> Vec<DiagError> {
    let mut diags = Vec::new();
    sanitize_stmt(&mut body.root, &mut diags);
    diags
}

fn sanitize_stmt(stmt: &mut Stmt, diags: &mut Vec<DiagError>) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                sanitize_stmt(stmt, diags);
            }
        }
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                sanitize_expr(init, diags);
            }
        }
        Stmt::Assign {
            target,
            op: _,
            value,
        } => {
            sanitize_lvalue(target, diags);
            sanitize_expr(value, diags);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                sanitize_expr(arg, diags);
            }
        }
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => {
            sanitize_expr(expr, diags)
        }
        Stmt::Assert { cond, detail } => {
            sanitize_expr(cond, diags);
            if let Some(detail) = detail {
                sanitize_expr(detail, diags);
            }
        }
        Stmt::If { cond, then_, else_ } => {
            sanitize_expr(cond, diags);
            sanitize_stmt(then_, diags);
            if let Some(else_) = else_ {
                sanitize_stmt(else_, diags);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            sanitize_expr(selector, diags);
            for case in cases {
                for stmt in &mut case.body {
                    sanitize_stmt(stmt, diags);
                }
            }
            if let Some(default) = default {
                sanitize_stmt(default, diags);
            }
        }
        Stmt::While { cond, body } => {
            sanitize_expr(cond, diags);
            sanitize_stmt(body, diags);
        }
        Stmt::DoWhile { body, cond } => {
            sanitize_stmt(body, diags);
            sanitize_expr(cond, diags);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                sanitize_stmt(stmt, diags);
            }
            if let Some(cond) = cond {
                sanitize_expr(cond, diags);
            }
            sanitize_stmt(body, diags);
        }
        Stmt::ForEach { iterable, body, .. } => {
            sanitize_expr(iterable, diags);
            sanitize_stmt(body, diags);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                sanitize_expr(&mut resource.init, diags);
            }
            sanitize_stmt(body, diags);
            for clause in catches {
                sanitize_stmt(&mut clause.body, diags);
            }
            if let Some(finally_) = finally_ {
                sanitize_stmt(finally_, diags);
            }
        }
        Stmt::Labeled { body, .. } => sanitize_stmt(body, diags),
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => sanitize_expr(expr, diags),
        Stmt::Synchronized { lock, body } => {
            sanitize_expr(lock, diags);
            sanitize_stmt(body, diags);
        }
        Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn sanitize_lvalue(target: &mut LValue, diags: &mut Vec<DiagError>) {
    match target {
        LValue::Local(_) => {}
        LValue::Field { target, desc, .. } => {
            if desc.is_unknown() {
                *desc = TypeRef::object();
                push_unknown(diags);
            }
            if let Some(target) = target {
                sanitize_expr(target, diags);
            }
        }
        LValue::Array { array, index } => {
            sanitize_expr(array, diags);
            sanitize_expr(index, diags);
        }
    }
}

fn sanitize_expr(expr: &mut Expr, diags: &mut Vec<DiagError>) {
    match &mut expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {
        }
        ExprKind::FieldGet { target, desc, .. } => {
            if desc.is_unknown() {
                *desc = TypeRef::object();
                push_unknown(diags);
            }
            if let Some(target) = target {
                sanitize_expr(target, diags);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            sanitize_expr(array, diags);
            sanitize_expr(index, diags);
        }
        ExprKind::Invoke { args, .. } => {
            for arg in args {
                sanitize_expr(arg, diags);
            }
        }
        ExprKind::NewArray { elem, dims } => {
            let replacement = sanitize_type(elem.clone());
            if replacement != *elem {
                *elem = replacement;
                push_unknown(diags);
            }
            for dim in dims {
                sanitize_expr(dim, diags);
            }
        }
        ExprKind::ArrayInit { elem, values } => {
            let replacement = sanitize_type(elem.clone());
            if replacement != *elem {
                *elem = replacement;
                push_unknown(diags);
            }
            for value in values {
                sanitize_expr(value, diags);
            }
        }
        ExprKind::Cast { value, to } => {
            let replacement = sanitize_type(to.clone());
            if replacement != *to {
                *to = replacement;
                push_unknown(diags);
            }
            sanitize_expr(value, diags);
        }
        ExprKind::BinOp { lhs, rhs, .. } => {
            sanitize_expr(lhs, diags);
            sanitize_expr(rhs, diags);
        }
        ExprKind::UnOp { value, .. } => sanitize_expr(value, diags),
        ExprKind::InstanceOf { value, ty } => {
            let replacement = sanitize_type(ty.clone());
            if replacement != *ty {
                *ty = replacement;
                push_unknown(diags);
            }
            sanitize_expr(value, diags);
        }
        ExprKind::Length(value) => sanitize_expr(value, diags),
        ExprKind::Ternary { cond, then_, else_ } => {
            sanitize_expr(cond, diags);
            sanitize_expr(then_, diags);
            sanitize_expr(else_, diags);
        }
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                sanitize_expr(capture, diags);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                sanitize_expr(receiver, diags);
            }
        }
    }
}

fn sanitize_type(ty: TypeRef) -> TypeRef {
    match ty {
        TypeRef::Unknown => TypeRef::object(),
        TypeRef::Array(elem, rank) => match sanitize_type(*elem) {
            TypeRef::Primitive(Primitive::Void) => TypeRef::object(),
            elem => TypeRef::Array(Box::new(elem), rank),
        },
        other => other,
    }
}

fn push_unknown(diags: &mut Vec<DiagError>) {
    diags.push(DiagError::new(
        Stage::Types,
        DiagCode::TypeWidened,
        "unresolved type fell back to Object",
    ));
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ir::table::{TypeTable, VarTable};
    use crate::ir::TypeVarId;
    use crate::model::{ClassFile, ClassRef, MethodDescriptor};

    fn class() -> ClassFile {
        ClassFile {
            major: 52,
            access: crate::model::AccessFlags::PUBLIC,
            signature: None,
            this_class: ClassRef::new("T"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    fn local(slot: u16, version: u16, name: &str, range: Option<(u32, u32)>) -> VarInfo {
        VarInfo {
            local: LocalId::new(slot, version),
            name: Some(Arc::from(name)),
            ty: TypeVarId(0),
            decl_bci: Some(0),
            range,
            is_param: false,
            is_this: false,
            synthetic: range.is_none(),
        }
    }

    fn body_with(vars: Vec<(VarInfo, TypeRef)>) -> Body {
        let mut types = TypeTable::default();
        let mut infos = VarTable::default();
        for (mut info, ty) in vars {
            let id = types.add_resolved(ty);
            info.ty = id;
            infos.insert(info);
        }
        Body {
            root: Stmt::Seq(Vec::new()),
            types,
            vars: infos,
        }
    }

    fn void_desc() -> MethodDescriptor {
        MethodDescriptor {
            params: Vec::new(),
            ret: TypeRef::void(),
        }
    }

    #[test]
    fn narrow_primitive_without_declaration_is_widened() {
        let mut body = body_with(vec![(
            local(1, 0, "c", None),
            TypeRef::Primitive(Primitive::Char),
        )]);
        let diags = coarse(&mut body, &void_desc(), &Budget::default());
        let info = body.vars.vars.first().cloned().expect("var");
        assert_eq!(body.types.resolved(info.ty), TypeRef::int());
        assert!(diags.iter().any(|diag| diag.code == DiagCode::TypeWidened));
    }

    #[test]
    fn narrow_primitive_with_lvt_keeps_type() {
        let mut body = body_with(vec![(
            local(1, 0, "c", Some((0, 4))),
            TypeRef::Primitive(Primitive::Char),
        )]);
        let diags = coarse(&mut body, &void_desc(), &Budget::default());
        let info = body.vars.vars.first().cloned().expect("var");
        assert_eq!(
            body.types.resolved(info.ty),
            TypeRef::Primitive(Primitive::Char)
        );
        assert!(diags.is_empty());
    }

    #[test]
    fn boolean_used_numerically_is_widened() {
        let mut body = body_with(vec![(local(1, 0, "b", Some((0, 4))), TypeRef::boolean())]);
        let id = body.types.add_resolved(TypeRef::boolean());
        let expr_ty = body.types.add_resolved(TypeRef::boolean());
        body.root = Stmt::Seq(vec![Stmt::Return(Some(Expr::new(
            ExprKind::BinOp {
                op: crate::model::BinOpKind::Add,
                lhs: Box::new(Expr::new(ExprKind::Local(LocalId::new(1, 0)), expr_ty, 0)),
                rhs: Box::new(Expr::new(ExprKind::Const(Constant::Int(1)), id, 0)),
            },
            id,
            0,
        )))]);
        let diags = coarse(&mut body, &void_desc(), &Budget::default());
        let info = body.vars.vars.first().cloned().expect("var");
        assert_eq!(body.types.resolved(info.ty), TypeRef::int());
        assert!(diags.iter().any(|diag| diag.code == DiagCode::TypeWidened));
    }

    #[test]
    fn a_boolean_returned_from_an_int_method_is_widened() {
        let mut body = body_with(vec![(local(1, 0, "b", Some((0, 4))), TypeRef::boolean())]);
        let expr_ty = body.types.add_resolved(TypeRef::boolean());
        body.root = Stmt::Seq(vec![Stmt::Return(Some(Expr::new(
            ExprKind::Local(LocalId::new(1, 0)),
            expr_ty,
            2,
        )))]);
        let desc = MethodDescriptor {
            params: Vec::new(),
            ret: TypeRef::int(),
        };
        let diags = coarse(&mut body, &desc, &Budget::default());
        let info = body.vars.vars.first().cloned().expect("var");
        assert_eq!(body.types.resolved(info.ty), TypeRef::int());
        assert!(diags.iter().any(|diag| diag.code == DiagCode::TypeWidened));
    }

    #[test]
    fn a_boolean_used_only_in_boolean_contexts_stays_boolean() {
        let mut body = body_with(vec![(local(1, 0, "b", Some((0, 4))), TypeRef::boolean())]);
        let cond_ty = body.types.add_resolved(TypeRef::boolean());
        body.root = Stmt::Seq(vec![Stmt::If {
            cond: Expr::new(ExprKind::Local(LocalId::new(1, 0)), cond_ty, 1),
            then_: Box::new(Stmt::Return(None)),
            else_: None,
        }]);
        let diags = coarse(&mut body, &void_desc(), &Budget::default());
        let info = body.vars.vars.first().cloned().expect("var");
        assert_eq!(body.types.resolved(info.ty), TypeRef::boolean());
        assert!(!diags.iter().any(|diag| diag.code == DiagCode::TypeWidened));
    }

    #[test]
    fn a_reference_declaration_keeps_the_most_specific_lower_bound() {
        let mut body = body_with(Vec::new());
        let id = body.types.add(
            TypeRef::Class(ClassRef::new("java/lang/String")),
            TypeRef::object(),
        );
        body.vars.insert(VarInfo {
            local: LocalId::new(1, 0),
            name: Some(Arc::from("s")),
            ty: id,
            decl_bci: Some(0),
            range: None,
            is_param: false,
            is_this: false,
            synthetic: false,
        });
        let _ = coarse(&mut body, &void_desc(), &Budget::default());
        assert_eq!(
            body.types.resolved(id),
            TypeRef::Class(ClassRef::new("java/lang/String"))
        );
    }

    #[test]
    fn type_solve_diverges_when_round_budget_is_zero() {
        let mut body = body_with(Vec::new());
        let budget = Budget {
            max_type_rounds: 0,
            ..Budget::default()
        };
        let diags = coarse(&mut body, &void_desc(), &budget);
        assert!(diags
            .iter()
            .any(|diag| diag.code == DiagCode::TypeSolveDiverged));
        let _ = void_desc();
    }

    #[test]
    fn null_does_not_get_a_cast() {
        let ctx = class();
        let report = crate::classpool::PoolReport::default();
        let cache = crate::hierarchy::AncestorCache::default();
        let hierarchy = TypeHierarchy::new(&ctx, &report, &cache, 256);
        let mut body = body_with(Vec::new());
        let string = TypeRef::Class(ClassRef::new("java/lang/String"));
        let null_ty = body.types.add(TypeRef::Unknown, TypeRef::object());
        let mut null = Expr::new(ExprKind::Const(Constant::Null), null_ty, 0);
        let mut walker = Walker {
            types: &mut body.types,
            vars: &body.vars,
            hierarchy: &hierarchy,
        };
        walker.expr(&mut null, &string);
        assert!(matches!(null.kind, ExprKind::Const(Constant::Null)));
    }

    #[test]
    fn unknown_never_reaches_a_direct_type_field() {
        let mut body = body_with(Vec::new());
        let id = body.types.add_resolved(TypeRef::int());
        body.root = Stmt::Seq(vec![Stmt::VarDecl {
            local: LocalId::new(0, 0),
            ty: id,
            init: Some(Expr::new(
                ExprKind::Cast {
                    value: Box::new(Expr::new(ExprKind::Const(Constant::Int(0)), id, 0)),
                    to: TypeRef::Unknown,
                },
                id,
                0,
            )),
        }]);
        let diags = sanitize(&mut body);
        assert!(!diags.is_empty());
        if let Stmt::VarDecl {
            init:
                Some(Expr {
                    kind: ExprKind::Cast { to, .. },
                    ..
                }),
            ..
        } = &body.root
        {
            assert!(!to.is_unknown());
        } else if let Stmt::Seq(stmts) = &body.root {
            if let Some(Stmt::VarDecl {
                init:
                    Some(Expr {
                        kind: ExprKind::Cast { to, .. },
                        ..
                    }),
                ..
            }) = stmts.first()
            {
                assert!(!to.is_unknown());
            }
        }
    }

    #[test]
    fn value_of_is_implicit_at_a_wrapper_use_site() {
        let ctx = class();
        let report = crate::classpool::PoolReport::default();
        let cache = crate::hierarchy::AncestorCache::default();
        let hierarchy = TypeHierarchy::new(&ctx, &report, &cache, 256);
        let mut body = body_with(Vec::new());
        let int_id = body.types.add_resolved(TypeRef::int());
        let integer_id = body
            .types
            .add_resolved(TypeRef::Class(ClassRef::new("java/lang/Integer")));
        let mut expr = Expr::new(
            ExprKind::Invoke {
                kind: crate::model::InvokeKind::Static,
                owner: ClassRef::new("java/lang/Integer"),
                name: Arc::from("valueOf"),
                desc: MethodDescriptor {
                    params: vec![TypeRef::int()],
                    ret: TypeRef::Class(ClassRef::new("java/lang/Integer")),
                },
                args: vec![Expr::new(ExprKind::Const(Constant::Int(3)), int_id, 0)],
            },
            integer_id,
            0,
        );
        let target = TypeRef::Class(ClassRef::new("java/lang/Integer"));
        let mut walker = Walker {
            types: &mut body.types,
            vars: &body.vars,
            hierarchy: &hierarchy,
        };
        walker.expr(&mut expr, &target);
        assert!(matches!(expr.kind, ExprKind::Const(Constant::Int(3))));
    }

    #[test]
    fn value_of_is_kept_when_the_target_is_not_the_wrapper() {
        let ctx = class();
        let report = crate::classpool::PoolReport::default();
        let cache = crate::hierarchy::AncestorCache::default();
        let hierarchy = TypeHierarchy::new(&ctx, &report, &cache, 256);
        let mut body = body_with(Vec::new());
        let int_id = body.types.add_resolved(TypeRef::int());
        let integer_id = body
            .types
            .add_resolved(TypeRef::Class(ClassRef::new("java/lang/Integer")));
        let mut expr = Expr::new(
            ExprKind::Invoke {
                kind: crate::model::InvokeKind::Static,
                owner: ClassRef::new("java/lang/Integer"),
                name: Arc::from("valueOf"),
                desc: MethodDescriptor {
                    params: vec![TypeRef::int()],
                    ret: TypeRef::Class(ClassRef::new("java/lang/Integer")),
                },
                args: vec![Expr::new(ExprKind::Const(Constant::Int(3)), int_id, 0)],
            },
            integer_id,
            0,
        );
        let target = TypeRef::object();
        let mut walker = Walker {
            types: &mut body.types,
            vars: &body.vars,
            hierarchy: &hierarchy,
        };
        walker.expr(&mut expr, &target);
        assert!(matches!(expr.kind, ExprKind::Invoke { .. }));
    }

    #[test]
    fn int_value_out_of_char_range_gets_a_cast() {
        let ctx = class();
        let report = crate::classpool::PoolReport::default();
        let cache = crate::hierarchy::AncestorCache::default();
        let hierarchy = TypeHierarchy::new(&ctx, &report, &cache, 256);
        let mut body = body_with(Vec::new());
        let int_id = body.types.add_resolved(TypeRef::int());
        let mut value = Expr::new(ExprKind::Const(Constant::Int(-1)), int_id, 0);
        let target = TypeRef::Primitive(Primitive::Char);
        let mut walker = Walker {
            types: &mut body.types,
            vars: &body.vars,
            hierarchy: &hierarchy,
        };
        walker.expr(&mut value, &target);
        assert!(matches!(value.kind, ExprKind::Cast { .. }));
    }

    #[test]
    fn int_literal_in_char_range_needs_no_cast() {
        let ctx = class();
        let report = crate::classpool::PoolReport::default();
        let cache = crate::hierarchy::AncestorCache::default();
        let hierarchy = TypeHierarchy::new(&ctx, &report, &cache, 256);
        let mut body = body_with(Vec::new());
        let int_id = body.types.add_resolved(TypeRef::int());
        let mut value = Expr::new(ExprKind::Const(Constant::Int(65)), int_id, 0);
        let target = TypeRef::Primitive(Primitive::Char);
        let mut walker = Walker {
            types: &mut body.types,
            vars: &body.vars,
            hierarchy: &hierarchy,
        };
        walker.expr(&mut value, &target);
        assert!(matches!(value.kind, ExprKind::Const(Constant::Int(65))));
    }

    fn merge_ternary(
        ctx: &crate::test_support::MapCtx,
        first: TypeRef,
        second: TypeRef,
        merge: TypeRef,
    ) -> (Body, crate::ir::table::TypeVarId) {
        let report = crate::classpool::PoolReport::default();
        let cache = crate::hierarchy::AncestorCache::default();
        let hierarchy = TypeHierarchy::new(ctx, &report, &cache, 256);
        let mut types = TypeTable::default();
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let first_ty = types.add_resolved(first);
        let second_ty = types.add_resolved(second);
        let merge_ty = types.add_resolved(merge);
        let expr = Expr::new(
            ExprKind::Ternary {
                cond: Box::new(Expr::new(
                    ExprKind::Const(Constant::Boolean(true)),
                    bool_ty,
                    0,
                )),
                then_: Box::new(Expr::new(ExprKind::Local(LocalId::new(1, 0)), first_ty, 1)),
                else_: Box::new(Expr::new(ExprKind::Local(LocalId::new(2, 0)), second_ty, 2)),
            },
            merge_ty,
            0,
        );
        let mut body = Body {
            root: Stmt::Return(Some(expr)),
            types,
            vars: VarTable::default(),
        };
        fine(&mut body, &void_desc(), &hierarchy);
        let ty = match &body.root {
            Stmt::Return(Some(Expr {
                kind: ExprKind::Ternary { .. },
                ty,
                ..
            })) => *ty,
            other => panic!("unexpected root: {other:?}"),
        };
        (body, ty)
    }

    #[test]
    fn a_ternary_merge_point_takes_the_minimal_class_supertype() {
        let mut ctx = crate::test_support::MapCtx::new("demo/Root");
        for name in ["demo/Animal", "demo/Dog", "demo/Cat"] {
            ctx.see_flags(
                name,
                crate::model::AccessFlags::PUBLIC | crate::model::AccessFlags::SUPER,
            );
        }
        ctx.see_super("demo/Animal", Some("java/lang/Object"));
        ctx.see_super("demo/Dog", Some("demo/Animal"));
        ctx.see_super("demo/Cat", Some("demo/Animal"));
        let (body, ty) = merge_ternary(
            &ctx,
            TypeRef::Class(ClassRef::new("demo/Dog")),
            TypeRef::Class(ClassRef::new("demo/Cat")),
            TypeRef::object(),
        );
        assert_eq!(
            body.types.resolved(ty),
            TypeRef::Class(ClassRef::new("demo/Animal"))
        );
    }

    #[test]
    fn a_ternary_null_arm_uses_the_known_arm() {
        let ctx = crate::test_support::MapCtx::new("demo/Root");
        let report = crate::classpool::PoolReport::default();
        let cache = crate::hierarchy::AncestorCache::default();
        let hierarchy = TypeHierarchy::new(&ctx, &report, &cache, 256);
        let mut types = TypeTable::default();
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let base = TypeRef::Class(ClassRef::new("demo/Base"));
        let base_ty = types.add_resolved(base.clone());
        let null_ty = types.add(TypeRef::Unknown, TypeRef::object());
        let merge_ty = types.add_resolved(TypeRef::object());
        let expr = Expr::new(
            ExprKind::Ternary {
                cond: Box::new(Expr::new(
                    ExprKind::Const(Constant::Boolean(true)),
                    bool_ty,
                    0,
                )),
                then_: Box::new(Expr::new(ExprKind::Const(Constant::Null), null_ty, 1)),
                else_: Box::new(Expr::new(ExprKind::Local(LocalId::new(2, 0)), base_ty, 2)),
            },
            merge_ty,
            0,
        );
        let mut body = Body {
            root: Stmt::Return(Some(expr)),
            types,
            vars: VarTable::default(),
        };
        fine(&mut body, &void_desc(), &hierarchy);
        match &body.root {
            Stmt::Return(Some(Expr {
                kind: ExprKind::Ternary { .. },
                ty,
                ..
            })) => assert_eq!(body.types.resolved(*ty), base),
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn a_ternary_merge_point_takes_a_minimal_interface_without_a_shared_class() {
        let mut ctx = crate::test_support::MapCtx::new("demo/Root");
        ctx.see_flags(
            "demo/Marker",
            crate::model::AccessFlags::PUBLIC | crate::model::AccessFlags::INTERFACE,
        );
        ctx.see_super("demo/Marker", Some("java/lang/Object"));
        for name in ["demo/RunnableDog", "demo/RunnableCat"] {
            ctx.see_flags(
                name,
                crate::model::AccessFlags::PUBLIC | crate::model::AccessFlags::SUPER,
            );
            ctx.see_super(name, Some("java/lang/Object"));
            ctx.see_interfaces(name, &["demo/Marker"]);
        }
        let (body, ty) = merge_ternary(
            &ctx,
            TypeRef::Class(ClassRef::new("demo/RunnableDog")),
            TypeRef::Class(ClassRef::new("demo/RunnableCat")),
            TypeRef::object(),
        );
        assert_eq!(
            body.types.resolved(ty),
            TypeRef::Class(ClassRef::new("demo/Marker"))
        );
    }

    #[test]
    fn a_ternary_merge_point_keeps_object_when_the_only_candidate_is_unprintable() {
        let mut ctx = crate::test_support::MapCtx::new("demo/Root");
        ctx.see_flags(
            "demo/CrossA",
            crate::model::AccessFlags::PUBLIC | crate::model::AccessFlags::SUPER,
        );
        ctx.see_flags(
            "demo/CrossB",
            crate::model::AccessFlags::PUBLIC | crate::model::AccessFlags::SUPER,
        );
        ctx.see_flags("other/PackageBase", crate::model::AccessFlags::SUPER);
        ctx.see_flags(
            "other/PublicA",
            crate::model::AccessFlags::PUBLIC | crate::model::AccessFlags::SUPER,
        );
        ctx.see_flags(
            "other/PublicB",
            crate::model::AccessFlags::PUBLIC | crate::model::AccessFlags::SUPER,
        );
        ctx.see_super("demo/CrossA", Some("other/PublicA"));
        ctx.see_super("demo/CrossB", Some("other/PublicB"));
        ctx.see_super("other/PublicA", Some("other/PackageBase"));
        ctx.see_super("other/PublicB", Some("other/PackageBase"));
        ctx.see_super("other/PackageBase", Some("java/lang/Object"));
        let (body, ty) = merge_ternary(
            &ctx,
            TypeRef::Class(ClassRef::new("demo/CrossA")),
            TypeRef::Class(ClassRef::new("demo/CrossB")),
            TypeRef::object(),
        );
        assert_eq!(body.types.resolved(ty), TypeRef::object());
    }

    #[test]
    fn a_ternary_merge_point_uses_the_known_arm_and_keeps_equal_arms() {
        let ctx = crate::test_support::MapCtx::new("demo/Root");
        let base = TypeRef::Class(ClassRef::new("demo/Base"));
        let (body, ty) = merge_ternary(&ctx, TypeRef::Unknown, base.clone(), TypeRef::object());
        assert_eq!(body.types.resolved(ty), base);

        let derived = TypeRef::Class(ClassRef::new("demo/Derived"));
        let (body, ty) = merge_ternary(&ctx, derived.clone(), derived.clone(), TypeRef::object());
        assert_eq!(body.types.resolved(ty), derived);
    }

    #[test]
    fn a_string_keyed_switch_selects_on_the_string_not_an_enum() {
        let ctx = class();
        let report = crate::classpool::PoolReport::default();
        let cache = crate::hierarchy::AncestorCache::default();
        let hierarchy = TypeHierarchy::new(&ctx, &report, &cache, 256);
        let string = TypeRef::Class(ClassRef::new("java/lang/String"));
        let mut body = body_with(vec![(local(1, 0, "s", Some((0, 8))), string.clone())]);
        let selector_ty = body.vars.vars[0].ty;
        let int_ty = body.types.add_resolved(TypeRef::int());
        let cases = vec![crate::ir::body::SwitchCase {
            keys: vec![crate::ir::SwitchKey::Str(Arc::from("a"))],
            body: vec![Stmt::Return(Some(Expr::new(
                ExprKind::Const(Constant::Int(1)),
                int_ty,
                1,
            )))],
            falls_through: false,
            is_default: false,
        }];
        assert!(!enum_keyed(&cases));
        assert!(string_keyed(&cases));
        body.root = Stmt::Seq(vec![Stmt::Switch {
            selector: Expr::new(ExprKind::Local(LocalId::new(1, 0)), selector_ty, 0),
            cases,
            default: None,
        }]);
        fine(&mut body, &void_desc(), &hierarchy);
        let Stmt::Seq(stmts) = &body.root else {
            panic!("switch root must stay a sequence");
        };
        let Stmt::Switch { selector, .. } = &stmts[0] else {
            panic!("expected a switch");
        };
        assert!(matches!(selector.kind, ExprKind::Local(_)));
        assert_eq!(body.types.resolved(selector.ty), string);
    }

    #[test]
    fn narrowing_int_local_to_char_parameter_gets_a_cast() {
        let ctx = class();
        let report = crate::classpool::PoolReport::default();
        let cache = crate::hierarchy::AncestorCache::default();
        let hierarchy = TypeHierarchy::new(&ctx, &report, &cache, 256);
        let mut body = body_with(vec![(local(1, 0, "n", Some((0, 4))), TypeRef::int())]);
        let local_ty = body.types.add_resolved(TypeRef::int());
        let mut value = Expr::new(ExprKind::Local(LocalId::new(1, 0)), local_ty, 0);
        let target = TypeRef::Primitive(Primitive::Char);
        let mut walker = Walker {
            types: &mut body.types,
            vars: &body.vars,
            hierarchy: &hierarchy,
        };
        walker.expr(&mut value, &target);
        assert!(matches!(value.kind, ExprKind::Cast { .. }));
    }
}
