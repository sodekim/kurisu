//! Output-unit assembly and the only syntax emission point.

pub(crate) mod name_table;
mod render;

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::diag::{DiagCode, DiagError, Stage};
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::table::TypeTable;
use crate::ir::unit::{ClassDecl, FieldDecl, FieldInit, MethodDecl, MethodId, Unit};
use crate::ir::value::{CtorTarget, LocalId};
use crate::model::{
    AccessFlags, ClassFile, ClassRef, Constant, Ctx, FieldInfo, InvokeKind, MethodInfo, NestPlan,
    Primitive, TypeRef,
};

#[derive(Clone, Debug, Default)]
pub(crate) struct EmitOutput {
    pub source: String,
    pub diags: Vec<DiagError>,
}

pub(crate) fn prepare(
    class: &ClassFile,
    nest: &NestPlan,
    bodies: &[Option<Body>],
) -> Result<Unit, DiagError> {
    if nest.local_or_anonymous {
        return Err(DiagError::new(
            Stage::Emit,
            DiagCode::EmitFailed,
            "local and anonymous class inputs are not supported",
        ));
    }
    if nest.is_member() {
        return Err(DiagError::new(
            Stage::Emit,
            DiagCode::EmitFailed,
            "member class inputs (host shell) are not supported yet",
        ));
    }
    let mut diags = Vec::new();
    let static_writes = collect_static_writes(class, bodies);
    let enum_mode = enum_mode(class, bodies);
    let referenced = collect_field_references(class, bodies);
    let mut fields = Vec::new();
    for field in &class.fields {
        if enum_mode == EnumMode::Simple && &*field.name == "$VALUES" {
            continue;
        }
        if field.flags.contains(AccessFlags::SYNTHETIC)
            && !referenced.contains(&(field.name.to_string(), field.desc.to_descriptor()))
        {
            continue;
        }
        fields.push(FieldDecl {
            info: field.clone(),
            init: static_init_expr(field, class, &static_writes, &mut diags)?,
        });
    }

    let mut methods = Vec::new();
    let mut static_init = None;
    for (index, method) in class.methods.iter().enumerate() {
        if &*method.name == "<clinit>" {
            if enum_mode == EnumMode::Simple {
                // The whole `<clinit>` is the constant array assembly that the
                // `enum` keyword re-creates.
                continue;
            }
            if let Some(body) = bodies.get(index).and_then(Option::as_ref) {
                static_init = Some(body.clone());
            } else if method.code.is_some() {
                // Dropping `<clinit>` would silently change class
                // initialization; there is no method-level placeholder form
                // for a static initializer.
                return Err(DiagError::new(
                    Stage::Emit,
                    DiagCode::EmitFailed,
                    "static initializer could not be decompiled",
                ));
            }
            continue;
        }
        if is_dropped_method(method) {
            continue;
        }
        if enum_mode != EnumMode::NotEnum && is_generated_enum_method(method, class) {
            continue;
        }
        let body = bodies.get(index).cloned().flatten();
        let simple_ctor = enum_mode == EnumMode::Simple && &*method.name == "<init>";
        methods.push(MethodDecl {
            id: MethodId(index as u16),
            info: method.clone(),
            body,
            elided_params: if simple_ctor { 2 } else { 0 },
            enum_header: simple_ctor,
            stub: None,
        });
    }

    Ok(Unit {
        package: class.package().map(Arc::from),
        root: ClassDecl {
            name: class.this_class.clone(),
            flags: class.access,
            super_: class.super_class.clone(),
            interfaces: class.interfaces.clone(),
            signature: class.signature.clone(),
            fields,
            methods,
            static_init,
            inner: Vec::new(),
        },
        diags,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EnumMode {
    NotEnum,
    Simple,
    Complex,
}

fn enum_mode(class: &ClassFile, bodies: &[Option<Body>]) -> EnumMode {
    if !class.access.contains(AccessFlags::ENUM) {
        return EnumMode::NotEnum;
    }
    if is_simple_enum(class, bodies) {
        EnumMode::Simple
    } else {
        EnumMode::Complex
    }
}

/// ADR 0012 §8 / emit contract §5.4: constants without arguments, a `<clinit>`
/// that only assembles them plus `$VALUES`, and `(String, int)` constructor
/// headers that are referenced nowhere else.
fn is_simple_enum(class: &ClassFile, bodies: &[Option<Body>]) -> bool {
    if class.access.contains(AccessFlags::ABSTRACT) {
        return false;
    }
    if !class
        .super_class
        .as_ref()
        .is_some_and(|super_| super_.as_str() == "java/lang/Enum")
    {
        return false;
    }
    if class
        .methods
        .iter()
        .any(|method| method.flags.contains(AccessFlags::ABSTRACT) && !is_dropped_method(method))
    {
        return false;
    }
    let Some(clinit) = class
        .methods
        .iter()
        .position(|method| &*method.name == "<clinit>")
    else {
        return false;
    };
    let Some(Some(body)) = bodies.get(clinit) else {
        return false;
    };
    let Stmt::Seq(stmts) = &body.root else {
        return false;
    };
    let constants: Vec<&Arc<FieldInfo>> = class
        .fields
        .iter()
        .filter(|field| field.flags.contains(AccessFlags::ENUM))
        .collect();
    let mut seen = vec![false; constants.len()];
    for stmt in stmts {
        match stmt {
            Stmt::Return(None) | Stmt::Empty | Stmt::VarDecl { .. } => {}
            Stmt::Assign {
                target: LValue::Array { .. },
                ..
            } => {}
            Stmt::Assign {
                target:
                    LValue::Field {
                        target: None,
                        owner,
                        name,
                        desc,
                        is_static: true,
                    },
                value,
                ..
            } => {
                if owner != &class.this_class {
                    return false;
                }
                if &**name == "$VALUES" {
                    continue;
                }
                let Some(position) = constants
                    .iter()
                    .position(|field| field.name == *name && field.desc == *desc)
                else {
                    return false;
                };
                if seen[position] {
                    return false;
                }
                seen[position] = true;
                if !enum_constant_init(value, class, constants[position], position) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    if seen.iter().any(|seen| !seen) {
        return false;
    }
    for (index, method) in class.methods.iter().enumerate() {
        if &*method.name != "<init>" || is_dropped_method(method) {
            continue;
        }
        if method.desc.params.len() < 2
            || method.desc.params[0] != TypeRef::Class(ClassRef::new("java/lang/String"))
            || method.desc.params[1] != TypeRef::int()
        {
            return false;
        }
        // A rejected constructor body has no value graph left; the stub body
        // is a bare `super()`/`this()` (or no body at all), so the header
        // reference check has nothing to inspect. The `<clinit>` shape and the
        // descriptor still identify the enum.
        let Some(Some(body)) = bodies.get(index) else {
            continue;
        };
        let Stmt::Seq(stmts) = &body.root else {
            return false;
        };
        let stub_body =
            stmts.len() == 1 && matches!(&stmts[0], Stmt::CtorCall { args, .. } if args.is_empty());
        let head_ok = stub_body
            || match stmts.first() {
                Some(Stmt::CtorCall {
                    target: CtorTarget::Super,
                    args,
                }) => args.len() == 2 && is_header_param(args, 2),
                Some(Stmt::CtorCall {
                    target: CtorTarget::This,
                    args,
                }) => args.len() >= 2 && is_header_param(args, 2),
                _ => false,
            };
        if !head_ok {
            return false;
        }
        if !stub_body
            && stmts
                .iter()
                .skip(1)
                .any(|stmt| stmt_uses_slot(stmt, 1) || stmt_uses_slot(stmt, 2))
        {
            return false;
        }
    }
    true
}

fn is_header_param(args: &[Expr], count: usize) -> bool {
    (0..count).all(|offset| {
        matches!(
            args.get(offset).map(|arg| &arg.kind),
            Some(ExprKind::Local(LocalId { slot, version: 0 })) if *slot == offset as u16 + 1
        )
    })
}

fn enum_constant_init(value: &Expr, class: &ClassFile, field: &FieldInfo, position: usize) -> bool {
    let ExprKind::Invoke {
        kind,
        owner,
        name,
        desc,
        args,
    } = &value.kind
    else {
        return false;
    };
    if *kind != InvokeKind::Special
        || owner != &class.this_class
        || &**name != "<init>"
        || desc.params.len() != 2
        || args.len() != 3
    {
        return false;
    }
    matches!(&args[0].kind, ExprKind::New(owner) if owner == &class.this_class)
        && matches!(&args[1].kind, ExprKind::Const(Constant::String(text)) if **text == *field.name)
        && matches!(&args[2].kind, ExprKind::Const(Constant::Int(ordinal)) if *ordinal == position as i32)
}

fn stmt_uses_slot(stmt: &Stmt, slot: u16) -> bool {
    match stmt {
        Stmt::Seq(stmts) => stmts.iter().any(|stmt| stmt_uses_slot(stmt, slot)),
        Stmt::VarDecl { init, .. } => init.as_ref().is_some_and(|expr| expr_uses_slot(expr, slot)),
        Stmt::Assign { target, value, .. } => {
            lvalue_uses_slot(target, slot) || expr_uses_slot(value, slot)
        }
        Stmt::CtorCall { args, .. } => args.iter().any(|arg| expr_uses_slot(arg, slot)),
        Stmt::Expr(expr) => expr_uses_slot(expr, slot),
        Stmt::If { cond, then_, else_ } => {
            expr_uses_slot(cond, slot)
                || stmt_uses_slot(then_, slot)
                || else_
                    .as_ref()
                    .is_some_and(|stmt| stmt_uses_slot(stmt, slot))
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            expr_uses_slot(selector, slot)
                || cases
                    .iter()
                    .any(|case| case.body.iter().any(|stmt| stmt_uses_slot(stmt, slot)))
                || default
                    .as_ref()
                    .is_some_and(|stmt| stmt_uses_slot(stmt, slot))
        }
        Stmt::While { cond, body } => expr_uses_slot(cond, slot) || stmt_uses_slot(body, slot),
        Stmt::DoWhile { body, cond } => stmt_uses_slot(body, slot) || expr_uses_slot(cond, slot),
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            init.iter().any(|stmt| stmt_uses_slot(stmt, slot))
                || cond.as_ref().is_some_and(|expr| expr_uses_slot(expr, slot))
                || update.iter().any(|stmt| stmt_uses_slot(stmt, slot))
                || stmt_uses_slot(body, slot)
        }
        Stmt::ForEach { iterable, body, .. } => {
            expr_uses_slot(iterable, slot) || stmt_uses_slot(body, slot)
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            resources
                .iter()
                .any(|resource| expr_uses_slot(&resource.init, slot))
                || stmt_uses_slot(body, slot)
                || catches
                    .iter()
                    .any(|clause| stmt_uses_slot(&clause.body, slot))
                || finally_
                    .as_ref()
                    .is_some_and(|stmt| stmt_uses_slot(stmt, slot))
        }
        Stmt::Labeled { body, .. } => stmt_uses_slot(body, slot),
        Stmt::Break(_) | Stmt::Continue(_) => false,
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => expr_uses_slot(expr, slot),
        Stmt::Return(Some(expr)) => expr_uses_slot(expr, slot),
        Stmt::Throw(expr) => expr_uses_slot(expr, slot),
        Stmt::Return(None) | Stmt::Empty => false,
    }
}

fn lvalue_uses_slot(target: &LValue, slot: u16) -> bool {
    match target {
        LValue::Local(local) => local.slot == slot,
        LValue::Field { target, .. } => target
            .as_ref()
            .is_some_and(|expr| expr_uses_slot(expr, slot)),
        LValue::Array { array, index } => {
            expr_uses_slot(array, slot) || expr_uses_slot(index, slot)
        }
    }
}

fn expr_uses_slot(expr: &Expr, slot: u16) -> bool {
    match &expr.kind {
        ExprKind::Local(local) => local.slot == slot,
        ExprKind::FieldGet { target, .. } => target
            .as_ref()
            .is_some_and(|expr| expr_uses_slot(expr, slot)),
        ExprKind::ArrayLoad { array, index } => {
            expr_uses_slot(array, slot) || expr_uses_slot(index, slot)
        }
        ExprKind::Invoke { args, .. } => args.iter().any(|arg| expr_uses_slot(arg, slot)),
        ExprKind::NewArray { dims, .. } => dims.iter().any(|dim| expr_uses_slot(dim, slot)),
        ExprKind::ArrayInit { values, .. } => {
            values.iter().any(|value| expr_uses_slot(value, slot))
        }
        ExprKind::Cast { value, .. } => expr_uses_slot(value, slot),
        ExprKind::BinOp { lhs, rhs, .. } => expr_uses_slot(lhs, slot) || expr_uses_slot(rhs, slot),
        ExprKind::UnOp { value, .. } => expr_uses_slot(value, slot),
        ExprKind::InstanceOf { value, .. } => expr_uses_slot(value, slot),
        ExprKind::Length(value) => expr_uses_slot(value, slot),
        ExprKind::Ternary { cond, then_, else_ } => {
            expr_uses_slot(cond, slot) || expr_uses_slot(then_, slot) || expr_uses_slot(else_, slot)
        }
        ExprKind::Lambda { captures, .. } => {
            captures.iter().any(|capture| expr_uses_slot(capture, slot))
        }
        ExprKind::MethodRef { receiver, .. } => receiver
            .as_ref()
            .is_some_and(|receiver| expr_uses_slot(receiver, slot)),
        ExprKind::Const(_) | ExprKind::New(_) => false,
    }
}

/// `values()` / `valueOf()` are recreated by the `enum` keyword; they are
/// never printed from the classfile copy.
fn is_generated_enum_method(method: &MethodInfo, class: &ClassFile) -> bool {
    if !method.flags.contains(AccessFlags::STATIC) {
        return false;
    }
    let array = TypeRef::Array(Box::new(TypeRef::Class(class.this_class.clone())), 1);
    match &*method.name {
        "values" => method.desc.params.is_empty() && method.desc.ret == array,
        "valueOf" => {
            method.desc.params.len() == 1
                && method.desc.params[0] == TypeRef::Class(ClassRef::new("java/lang/String"))
                && method.desc.ret == TypeRef::Class(class.this_class.clone())
        }
        _ => false,
    }
}

fn collect_field_references(
    class: &ClassFile,
    bodies: &[Option<Body>],
) -> BTreeSet<(String, String)> {
    let mut refs = BTreeSet::new();
    for body in bodies.iter().flatten() {
        collect_field_refs_in(&body.root, class, &mut refs);
    }
    refs
}

fn collect_field_refs_in(stmt: &Stmt, class: &ClassFile, refs: &mut BTreeSet<(String, String)>) {
    match stmt {
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                collect_field_refs_in(stmt, class, refs);
            }
        }
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                collect_expr_field_refs(init, class, refs);
            }
        }
        Stmt::Assign { target, value, .. } => {
            if let LValue::Field {
                owner, name, desc, ..
            } = target
            {
                if owner == &class.this_class {
                    refs.insert((name.to_string(), desc.to_descriptor()));
                }
            }
            if let LValue::Array { array, index } = target {
                collect_expr_field_refs(array, class, refs);
                collect_expr_field_refs(index, class, refs);
            }
            collect_expr_field_refs(value, class, refs);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                collect_expr_field_refs(arg, class, refs);
            }
        }
        Stmt::Expr(expr) => collect_expr_field_refs(expr, class, refs),
        Stmt::If { cond, then_, else_ } => {
            collect_expr_field_refs(cond, class, refs);
            collect_field_refs_in(then_, class, refs);
            if let Some(else_) = else_ {
                collect_field_refs_in(else_, class, refs);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            collect_expr_field_refs(selector, class, refs);
            for case in cases {
                for stmt in &case.body {
                    collect_field_refs_in(stmt, class, refs);
                }
            }
            if let Some(default) = default {
                collect_field_refs_in(default, class, refs);
            }
        }
        Stmt::While { cond, body } => {
            collect_expr_field_refs(cond, class, refs);
            collect_field_refs_in(body, class, refs);
        }
        Stmt::DoWhile { body, cond } => {
            collect_field_refs_in(body, class, refs);
            collect_expr_field_refs(cond, class, refs);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for stmt in init {
                collect_field_refs_in(stmt, class, refs);
            }
            if let Some(cond) = cond {
                collect_expr_field_refs(cond, class, refs);
            }
            for stmt in update {
                collect_field_refs_in(stmt, class, refs);
            }
            collect_field_refs_in(body, class, refs);
        }
        Stmt::ForEach { iterable, body, .. } => {
            collect_expr_field_refs(iterable, class, refs);
            collect_field_refs_in(body, class, refs);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                collect_expr_field_refs(&resource.init, class, refs);
            }
            collect_field_refs_in(body, class, refs);
            for clause in catches {
                collect_field_refs_in(&clause.body, class, refs);
            }
            if let Some(finally_) = finally_ {
                collect_field_refs_in(finally_, class, refs);
            }
        }
        Stmt::Labeled { body, .. } => collect_field_refs_in(body, class, refs),
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => {
            collect_expr_field_refs(expr, class, refs);
        }
        Stmt::Return(Some(expr)) => collect_expr_field_refs(expr, class, refs),
        Stmt::Throw(expr) => collect_expr_field_refs(expr, class, refs),
        Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn collect_expr_field_refs(expr: &Expr, class: &ClassFile, refs: &mut BTreeSet<(String, String)>) {
    match &expr.kind {
        ExprKind::FieldGet {
            target,
            owner,
            name,
            desc,
            ..
        } => {
            if owner == &class.this_class {
                refs.insert((name.to_string(), desc.to_descriptor()));
            }
            if let Some(target) = target {
                collect_expr_field_refs(target, class, refs);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            collect_expr_field_refs(array, class, refs);
            collect_expr_field_refs(index, class, refs);
        }
        ExprKind::Invoke { args, .. } => {
            for arg in args {
                collect_expr_field_refs(arg, class, refs);
            }
        }
        ExprKind::NewArray { dims, .. } => {
            for dim in dims {
                collect_expr_field_refs(dim, class, refs);
            }
        }
        ExprKind::ArrayInit { values, .. } => {
            for value in values {
                collect_expr_field_refs(value, class, refs);
            }
        }
        ExprKind::Cast { value, .. } => collect_expr_field_refs(value, class, refs),
        ExprKind::BinOp { lhs, rhs, .. } => {
            collect_expr_field_refs(lhs, class, refs);
            collect_expr_field_refs(rhs, class, refs);
        }
        ExprKind::UnOp { value, .. } => collect_expr_field_refs(value, class, refs),
        ExprKind::InstanceOf { value, .. } => collect_expr_field_refs(value, class, refs),
        ExprKind::Length(value) => collect_expr_field_refs(value, class, refs),
        ExprKind::Ternary { cond, then_, else_ } => {
            collect_expr_field_refs(cond, class, refs);
            collect_expr_field_refs(then_, class, refs);
            collect_expr_field_refs(else_, class, refs);
        }
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                collect_expr_field_refs(capture, class, refs);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                collect_expr_field_refs(receiver, class, refs);
            }
        }
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) => {}
    }
}

fn static_init_expr(
    field: &FieldInfo,
    class: &ClassFile,
    writes: &BTreeSet<(String, String)>,
    diags: &mut Vec<DiagError>,
) -> Result<Option<FieldInit>, DiagError> {
    if !field.flags.contains(AccessFlags::STATIC) {
        // Instance `ConstantValue` has no JVM meaning; instance initializers
        // are recovered by `inits` from constructor stores (ADR 0012).
        return Ok(None);
    }
    let written = writes.contains(&field_key(class, &field.name, &field.desc));
    if let Some(constant) = &field.constant {
        if written {
            // Hand-written class files only: javac never emits both.
            diags.push(DiagError::new(
                Stage::Emit,
                DiagCode::SugarDiverged,
                format!(
                    "static field {} has both ConstantValue and a <clinit> assignment; keeping the assignment",
                    field.name
                ),
            ));
            return Ok(None);
        }
        let mut types = TypeTable::default();
        let ty = types.add_resolved(field.desc.clone());
        let constant = coerce_field_constant(&field.desc, constant);
        let expr = if constant.java_literal().is_some() {
            Expr::new(ExprKind::Const(constant), ty, 0)
        } else {
            diags.push(DiagError::new(
                Stage::Emit,
                DiagCode::Unrepresentable,
                format!("field {} has an unrepresentable constant", field.name),
            ));
            Expr::new(ExprKind::Const(Constant::Null), ty, 0)
        };
        return Ok(Some(FieldInit {
            expr,
            types: Arc::new(types),
        }));
    }
    if field.flags.contains(AccessFlags::FINAL) && !written {
        // A static final with neither ConstantValue nor a <clinit> store is
        // not legal source on its own; the JVM default keeps it compilable.
        diags.push(DiagError::new(
            Stage::Emit,
            DiagCode::Unrepresentable,
            format!(
                "static final field {} has no ConstantValue and no static initializer assignment",
                field.name
            ),
        ));
        let mut types = TypeTable::default();
        let ty = types.add_resolved(field.desc.clone());
        let expr = Expr::new(ExprKind::Const(zero_value(&field.desc)), ty, 0);
        return Ok(Some(FieldInit {
            expr,
            types: Arc::new(types),
        }));
    }
    Ok(None)
}

/// Class-file `ConstantValue` attributes store booleans as integers. Render
/// them as Java booleans so the field initializer is assignable.
fn coerce_field_constant(desc: &TypeRef, constant: &Constant) -> Constant {
    match (desc, constant) {
        (TypeRef::Primitive(Primitive::Boolean), Constant::Int(value)) => {
            Constant::Boolean(*value != 0)
        }
        _ => constant.clone(),
    }
}

fn zero_value(desc: &TypeRef) -> Constant {
    match desc {
        TypeRef::Primitive(Primitive::Boolean) => Constant::Boolean(false),
        TypeRef::Primitive(Primitive::Char) => Constant::Char('\0'),
        TypeRef::Primitive(Primitive::Long) => Constant::Long(0),
        TypeRef::Primitive(Primitive::Float) => Constant::Float(0.0),
        TypeRef::Primitive(Primitive::Double) => Constant::Double(0.0),
        TypeRef::Primitive(_) => Constant::Int(0),
        TypeRef::Class(_) | TypeRef::Array(_, _) | TypeRef::Intersection(_) | TypeRef::Unknown => {
            Constant::Null
        }
    }
}

fn field_key(class: &ClassFile, name: &str, desc: &TypeRef) -> (String, String) {
    (
        format!("{}::{name}", class.this_class.as_str()),
        desc.to_descriptor(),
    )
}

/// Static field stores in `<clinit>`, keyed like `field_key`; nested
/// statements (`if`, `switch`) are walked so a conditional store still blanks
/// a `final` field's declaration initializer.
fn collect_static_writes(class: &ClassFile, bodies: &[Option<Body>]) -> BTreeSet<(String, String)> {
    let mut writes = BTreeSet::new();
    for (index, method) in class.methods.iter().enumerate() {
        if &*method.name != "<clinit>" {
            continue;
        }
        if let Some(body) = bodies.get(index).and_then(Option::as_ref) {
            collect_static_writes_in(&body.root, class, &mut writes);
        }
    }
    writes
}

fn collect_static_writes_in(
    stmt: &Stmt,
    class: &ClassFile,
    writes: &mut BTreeSet<(String, String)>,
) {
    match stmt {
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                collect_static_writes_in(stmt, class, writes);
            }
        }
        Stmt::Assign {
            target:
                LValue::Field {
                    target: None,
                    owner,
                    name,
                    desc,
                    is_static: true,
                },
            ..
        } if owner == &class.this_class => {
            writes.insert(field_key(class, name, desc));
        }
        Stmt::If { then_, else_, .. } => {
            collect_static_writes_in(then_, class, writes);
            if let Some(else_) = else_ {
                collect_static_writes_in(else_, class, writes);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &case.body {
                    collect_static_writes_in(stmt, class, writes);
                }
            }
            if let Some(default) = default {
                collect_static_writes_in(default, class, writes);
            }
        }
        _ => {}
    }
}

fn is_dropped_method(method: &MethodInfo) -> bool {
    if method.flags.contains(AccessFlags::SYNTHETIC) || method.flags.contains(AccessFlags::BRIDGE) {
        return true;
    }
    let name = &*method.name;
    name.starts_with("access$") || name.starts_with("lambda$") || name == "$deserializeLambda$"
}

pub(crate) fn file_name(unit: &Unit) -> String {
    format!("{}.java", unit.root.name.top_level_simple_name())
}

pub(crate) fn emit(unit: &Unit, ctx: &dyn Ctx) -> Result<EmitOutput, DiagError> {
    render::render(unit, ctx)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
    use crate::ir::table::{TypeTable, VarTable};
    use crate::ir::unit::FieldInit;
    use crate::model::{
        ClassRef, Constant, FieldInfo, MethodDescriptor, NestPlan, SignatureRef, TypeRef,
    };

    fn int_field(flags: AccessFlags, name: &str, constant: Option<Constant>) -> Arc<FieldInfo> {
        Arc::new(FieldInfo {
            flags,
            name: Arc::from(name),
            desc: TypeRef::int(),
            signature: None,
            constant,
        })
    }

    fn method(name: &str, desc: &str, flags: AccessFlags) -> Arc<MethodInfo> {
        Arc::new(MethodInfo {
            flags,
            name: Arc::from(name),
            desc: MethodDescriptor::parse(desc).expect("test descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: None,
        })
    }

    fn sample_class(fields: Vec<Arc<FieldInfo>>, methods: Vec<Arc<MethodInfo>>) -> ClassFile {
        ClassFile {
            major: 52,
            access: AccessFlags::PUBLIC,
            signature: None,
            this_class: ClassRef::new("demo/T"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            fields,
            methods,
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    fn putstatic_body(name: &str, value: i32) -> Body {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        Body {
            root: Stmt::Seq(vec![
                Stmt::Assign {
                    op: None,
                    target: LValue::Field {
                        target: None,
                        owner: ClassRef::new("demo/T"),
                        name: Arc::from(name),
                        desc: TypeRef::int(),
                        is_static: true,
                    },
                    value: Expr::new(ExprKind::Const(Constant::Int(value)), int, 0),
                },
                Stmt::Return(None),
            ]),
            types,
            vars: VarTable::default(),
        }
    }

    fn constant_int(init: &Option<FieldInit>) -> Option<i32> {
        match init {
            Some(FieldInit { expr, .. }) => match &expr.kind {
                ExprKind::Const(Constant::Int(value)) => Some(*value),
                _ => None,
            },
            None => None,
        }
    }

    #[test]
    fn synthetic_accessor_constructor_is_dropped() {
        let class = sample_class(
            Vec::new(),
            vec![
                method("<init>", "()V", AccessFlags::PUBLIC),
                method("<init>", "(ILdemo/T$1;)V", AccessFlags::SYNTHETIC),
            ],
        );
        let unit = prepare(&class, &NestPlan::default(), &[]).expect("prepare");
        let ctors: Vec<_> = unit
            .root
            .methods
            .iter()
            .filter(|method| &*method.info.name == "<init>")
            .collect();
        assert_eq!(ctors.len(), 1, "only the real constructor is kept");
        assert_eq!(ctors[0].info.desc.params.len(), 0);
    }

    #[test]
    fn static_constant_value_becomes_a_field_initializer() {
        let class = sample_class(
            vec![
                int_field(
                    AccessFlags::STATIC | AccessFlags::FINAL,
                    "MAX",
                    Some(Constant::Int(7)),
                ),
                int_field(AccessFlags::STATIC, "counter", None),
            ],
            Vec::new(),
        );
        let unit = prepare(&class, &NestPlan::default(), &[]).expect("prepare");
        assert_eq!(constant_int(&unit.root.fields[0].init), Some(7));
        assert!(unit.root.fields[1].init.is_none());
        assert!(unit.diags.is_empty());
    }

    #[test]
    fn incompatible_signatures_fall_back_to_the_descriptor() {
        let field = Arc::new(FieldInfo {
            flags: AccessFlags::STATIC,
            name: Arc::from("BAD"),
            desc: TypeRef::int(),
            signature: Some(SignatureRef::new("Ljava/lang/String;")),
            constant: None,
        });
        let method = Arc::new(MethodInfo {
            flags: AccessFlags::PUBLIC | AccessFlags::ABSTRACT,
            name: Arc::from("m"),
            desc: MethodDescriptor::parse("()V").expect("descriptor"),
            signature: Some(SignatureRef::new("(Ljava/lang/String;)V")),
            exceptions: Vec::new(),
            code: None,
        });
        let class = sample_class(vec![field], vec![method]);
        let unit = prepare(&class, &NestPlan::default(), &[]).expect("prepare");
        let output = emit(&unit, &class).expect("emit");
        assert!(output.source.contains("static int BAD;"));
        assert!(output.source.contains("public abstract void m();"));
        assert!(output
            .diags
            .iter()
            .any(|diag| diag.code == DiagCode::Unrepresentable && diag.stage == Stage::Emit));
    }

    #[test]
    fn unrepresentable_static_constant_falls_back_to_null() {
        let field = Arc::new(FieldInfo {
            flags: AccessFlags::STATIC | AccessFlags::FINAL,
            name: Arc::from("BAD"),
            desc: TypeRef::Class(ClassRef::new("java/lang/String")),
            signature: None,
            constant: Some(Constant::StringRaw(Arc::from(
                vec![0x80u8].into_boxed_slice(),
            ))),
        });
        let class = sample_class(vec![field], Vec::new());
        let unit = prepare(&class, &NestPlan::default(), &[]).expect("prepare");
        match &unit.root.fields[0].init {
            Some(FieldInit { expr, .. }) => {
                assert!(matches!(expr.kind, ExprKind::Const(Constant::Null)))
            }
            None => panic!("expected a null fallback initializer"),
        }
        assert!(unit
            .diags
            .iter()
            .any(|diag| diag.code == DiagCode::Unrepresentable));
    }

    #[test]
    fn instance_constant_value_is_ignored() {
        let class = sample_class(
            vec![int_field(
                AccessFlags::PRIVATE | AccessFlags::FINAL,
                "value",
                Some(Constant::Int(5)),
            )],
            Vec::new(),
        );
        let unit = prepare(&class, &NestPlan::default(), &[]).expect("prepare");
        assert!(unit.root.fields[0].init.is_none());
    }

    #[test]
    fn clinit_becomes_static_init_and_keeps_assignments() {
        let class = sample_class(
            vec![
                int_field(
                    AccessFlags::STATIC | AccessFlags::FINAL,
                    "MAX",
                    Some(Constant::Int(7)),
                ),
                int_field(AccessFlags::STATIC, "flow", None),
            ],
            vec![
                method("<clinit>", "()V", AccessFlags::STATIC),
                method("main", "()V", AccessFlags::PUBLIC | AccessFlags::STATIC),
            ],
        );
        let bodies = vec![Some(putstatic_body("flow", 3)), None];
        let unit = prepare(&class, &NestPlan::default(), &bodies).expect("prepare");
        assert!(unit.root.static_init.is_some());
        assert!(unit
            .root
            .methods
            .iter()
            .all(|method| &*method.info.name != "<clinit>"));
        assert_eq!(constant_int(&unit.root.fields[0].init), Some(7));
        assert!(unit.root.fields[1].init.is_none());
    }

    #[test]
    fn static_final_without_constant_or_assignment_is_zero_filled() {
        let class = sample_class(
            vec![int_field(
                AccessFlags::STATIC | AccessFlags::FINAL,
                "MISSING",
                None,
            )],
            Vec::new(),
        );
        let unit = prepare(&class, &NestPlan::default(), &[]).expect("prepare");
        assert_eq!(constant_int(&unit.root.fields[0].init), Some(0));
        assert!(unit
            .diags
            .iter()
            .any(|diag| diag.code == DiagCode::Unrepresentable));
    }

    #[test]
    fn static_boolean_constant_value_renders_as_a_boolean() {
        let field = Arc::new(FieldInfo {
            flags: AccessFlags::STATIC | AccessFlags::FINAL,
            name: Arc::from("ENABLED"),
            desc: TypeRef::boolean(),
            signature: None,
            constant: Some(Constant::Int(1)),
        });
        let class = sample_class(vec![field], Vec::new());
        let unit = prepare(&class, &NestPlan::default(), &[]).expect("prepare");
        match &unit.root.fields[0].init {
            Some(FieldInit { expr, .. }) => {
                assert!(matches!(
                    expr.kind,
                    ExprKind::Const(Constant::Boolean(true))
                ))
            }
            None => panic!("expected a boolean initializer"),
        }
    }

    #[test]
    fn static_final_assigned_in_clinit_keeps_the_static_block() {
        let class = sample_class(
            vec![int_field(
                AccessFlags::STATIC | AccessFlags::FINAL,
                "COMPUTED",
                None,
            )],
            vec![method("<clinit>", "()V", AccessFlags::STATIC)],
        );
        let bodies = vec![Some(putstatic_body("COMPUTED", 3))];
        let unit = prepare(&class, &NestPlan::default(), &bodies).expect("prepare");
        assert!(unit.root.fields[0].init.is_none());
        assert!(unit.root.static_init.is_some());
        assert!(unit.diags.is_empty());
    }

    #[test]
    fn static_constant_value_plus_clinit_write_records_sugar_diverged() {
        let class = sample_class(
            vec![int_field(
                AccessFlags::STATIC | AccessFlags::FINAL,
                "X",
                Some(Constant::Int(7)),
            )],
            vec![method("<clinit>", "()V", AccessFlags::STATIC)],
        );
        let bodies = vec![Some(putstatic_body("X", 3))];
        let unit = prepare(&class, &NestPlan::default(), &bodies).expect("prepare");
        assert!(unit.root.fields[0].init.is_none());
        assert!(unit.root.static_init.is_some());
        assert!(unit
            .diags
            .iter()
            .any(|diag| diag.code == DiagCode::SugarDiverged));
    }
}
