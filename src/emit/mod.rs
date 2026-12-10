//! Output-unit assembly and the only syntax emission point.

pub(crate) mod name_table;
mod render;

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::diag::{DiagCode, DiagError, Stage};
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::table::TypeTable;
use crate::ir::unit::{ClassDecl, FieldDecl, FieldInit, MethodDecl, MethodId, Unit};
use crate::model::{
    AccessFlags, ClassFile, Constant, Ctx, FieldInfo, MethodInfo, NestPlan, Primitive, TypeRef,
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
    let referenced_fields = collect_field_refs(class, bodies);
    let mut fields = Vec::new();
    for field in &class.fields {
        if field.flags.contains(AccessFlags::SYNTHETIC)
            && !referenced_fields.contains(&field_key(class, &field.name, &field.desc))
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
        let body = bodies.get(index).cloned().flatten();
        methods.push(MethodDecl {
            id: MethodId(index as u16),
            info: method.clone(),
            body,
            elided_params: 0,
            enum_header: false,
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
        TypeRef::Class(_) | TypeRef::Array(_, _) | TypeRef::Unknown => Constant::Null,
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

fn collect_field_refs(class: &ClassFile, bodies: &[Option<Body>]) -> BTreeSet<(String, String)> {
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
            collect_lvalue_field_refs(target, class, refs);
            collect_expr_field_refs(value, class, refs);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                collect_expr_field_refs(arg, class, refs);
            }
        }
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => {
            collect_expr_field_refs(expr, class, refs)
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => {
            collect_expr_field_refs(expr, class, refs)
        }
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
            for stmt in init.iter().chain(update.iter()) {
                collect_field_refs_in(stmt, class, refs);
            }
            if let Some(cond) = cond {
                collect_expr_field_refs(cond, class, refs);
            }
            collect_field_refs_in(body, class, refs);
        }
        Stmt::ForEach { iterable, body, .. } => {
            collect_expr_field_refs(iterable, class, refs);
            collect_field_refs_in(body, class, refs);
        }
        Stmt::Labeled { body, .. } => collect_field_refs_in(body, class, refs),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn collect_lvalue_field_refs(
    target: &LValue,
    class: &ClassFile,
    refs: &mut BTreeSet<(String, String)>,
) {
    match target {
        LValue::Local(_) => {}
        LValue::Field {
            target,
            owner,
            name,
            desc,
            ..
        } => {
            if owner == &class.this_class {
                refs.insert(field_key(class, name, desc));
            }
            if let Some(target) = target {
                collect_expr_field_refs(target, class, refs);
            }
        }
        LValue::Array { array, index } => {
            collect_expr_field_refs(array, class, refs);
            collect_expr_field_refs(index, class, refs);
        }
    }
}

fn collect_expr_field_refs(expr: &Expr, class: &ClassFile, refs: &mut BTreeSet<(String, String)>) {
    match &expr.kind {
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) => {}
        ExprKind::FieldGet {
            target,
            owner,
            name,
            desc,
            ..
        } => {
            if owner == &class.this_class {
                refs.insert(field_key(class, name, desc));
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
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => collect_expr_field_refs(value, class, refs),
        ExprKind::BinOp { lhs, rhs, .. } => {
            collect_expr_field_refs(lhs, class, refs);
            collect_expr_field_refs(rhs, class, refs);
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            collect_expr_field_refs(cond, class, refs);
            collect_expr_field_refs(then_, class, refs);
            collect_expr_field_refs(else_, class, refs);
        }
    }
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
