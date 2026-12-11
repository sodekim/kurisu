//! Unit-level guard for restored `case CONST:` labels (spec §5.6, ADR 0021
//! §10, ADR 0022 §5).
//!
//! `enum_switch` decides from `UnitPlan.simple_enums`, which `batch::roots`
//! fills from a *metadata* approximation of the enum form (`prints_as_enum`).
//! The declaration `emit` finally prints is decided later, from the lifted
//! `<clinit>` (`emit::is_simple_enum`), so the two facts can disagree: an enum
//! with a user static initializer is written as a degraded `final class`, and a
//! `switch (e) { case RED: … }` over it is not compilable Java.
//!
//! This guard runs after `local_class` — the last pass that moves declarations
//! between output units — and before `inits`/`emit`. It re-checks every switch
//! that already carries `EnumConst` keys against the shape the enum class will
//! actually print. The mechanism mirrors `close_references`: a method body that
//! cannot stand becomes a placeholder and reports a `(method, reason)` pair. A
//! `<clinit>` or an anonymous class's `initializer` has no placeholder form, so
//! those are class-level failures.

use std::collections::BTreeSet;

use crate::diag::{DiagCode, DiagError, Stage};
use crate::ir::body::{Body, ExprKind, Stmt, SwitchKey};
use crate::ir::unit::{ClassDecl, Unit};
use crate::ir::walk::{for_each_expr, for_each_expr_mut, for_each_stmt, stmt_children_mut};
use crate::model::{ClassRef, TypeRef, UnitPlan};

/// One refused `case CONST:` label.
pub(crate) struct RefusedSwitch {
    /// The class whose declaration held the switch.
    pub(crate) class: ClassRef,
    /// The classfile method index, or `None` for a class-level failure (a
    /// `<clinit>` or an anonymous `initializer` has no placeholder form).
    pub(crate) method: Option<usize>,
    pub(crate) diag: DiagError,
}

/// Every enum class this unit's declaration tree holds, and which of them print
/// as `enum` syntax. A class of this run that this unit does not declare is
/// still reachable through `UnitPlan`.
#[derive(Default)]
struct Shapes {
    declared: BTreeSet<ClassRef>,
    enums: BTreeSet<ClassRef>,
}

impl Shapes {
    /// Whether `enum_class` is written with `enum` syntax, so `case CONST:` is
    /// legal. A class this unit declares is checked from its final declaration
    /// (the exact fact `emit` renders from); another class of the run falls back
    /// to the plan, and anything else is an external class the compiler resolves
    /// from `-cp`.
    fn prints_as_enum(&self, enum_class: &ClassRef, plan: &UnitPlan) -> bool {
        if self.declared.contains(enum_class) {
            return self.enums.contains(enum_class);
        }
        if plan.is_real(enum_class) {
            return plan.is_simple_enum(enum_class);
        }
        true
    }
}

/// Refuse every restored enum switch whose enum class does not print as `enum`
/// syntax. Method-level refusals already have their placeholder written into
/// the declaration; the returned pairs let the caller count and report them.
pub(crate) fn refuse_degraded_enum_switches(
    unit: &mut Unit,
    plan: &UnitPlan,
) -> Vec<RefusedSwitch> {
    let mut shapes = Shapes::default();
    collect_shapes(&unit.root, &mut shapes);
    let mut refused = Vec::new();
    check_class(&mut unit.root, &shapes, plan, &mut refused);
    refused
}

fn collect_shapes(decl: &ClassDecl, shapes: &mut Shapes) {
    shapes.declared.insert(decl.name.clone());
    if prints_as_enum(decl) {
        shapes.enums.insert(decl.name.clone());
    }
    for inner in &decl.inner {
        collect_shapes(inner, shapes);
    }
    for constant in &decl.enum_constants {
        if let Some(body) = &constant.body {
            collect_shapes(body, shapes);
        }
    }
    for body in decl_bodies(decl) {
        for_each_nested_decl(body, &mut |nested| collect_shapes(nested, shapes));
    }
}

/// `emit::render` prints `enum Name { … }` exactly when `ClassDecl::prints_as_enum`
/// holds: the class is an enum that either carries the elided `(String, int)`
/// header (ADR 0012 §8) or a promoted constant list (ADR 0021 §7). Reading the
/// declaration directly keeps this guard and the renderer on one fact.
fn prints_as_enum(decl: &ClassDecl) -> bool {
    decl.prints_as_enum()
}

/// The bodies a declaration owns, without entering nested classes.
fn decl_bodies(decl: &ClassDecl) -> Vec<&Body> {
    let mut bodies: Vec<&Body> = decl
        .methods
        .iter()
        .filter_map(|method| method.body.as_ref())
        .collect();
    bodies.extend(decl.static_init.as_ref());
    bodies.extend(decl.initializer.as_ref());
    bodies
}

/// Visit the local and anonymous classes a body declares, nested lambda bodies
/// included (each with its own type and variable space).
fn for_each_nested_decl<'a>(body: &'a Body, f: &mut dyn FnMut(&'a ClassDecl)) {
    let mut nested: Vec<&Body> = Vec::new();
    for_each_stmt(&body.root, &mut |stmt| {
        if let Stmt::LocalClass(decl) = stmt {
            f(decl);
        }
        for_each_expr(stmt, &mut |expr| match &expr.kind {
            ExprKind::NewAnon { class, .. } => f(class),
            ExprKind::Lambda { body, .. } => nested.push(body),
            _ => {}
        });
    });
    for body in nested {
        for_each_nested_decl(body, f);
    }
}

fn check_class(
    decl: &mut ClassDecl,
    shapes: &Shapes,
    plan: &UnitPlan,
    refused: &mut Vec<RefusedSwitch>,
) {
    let class = decl.name.clone();
    let has_superclass = decl.super_.is_some();
    for method in &mut decl.methods {
        let Some(body) = method.body.as_ref() else {
            continue;
        };
        let Some(enum_class) = refused_switch(body, shapes, plan) else {
            continue;
        };
        let index = usize::from(method.id.0);
        let name = method.info.name.to_string();
        // A constructor keeps its head; one without a head is a class-level
        // failure (ADR 0012 §6).
        if let Err(error) = super::refuse_body(
            &class,
            has_superclass,
            method,
            DiagCode::EnumSwitchUnresolved,
        ) {
            refused.push(RefusedSwitch {
                class: class.clone(),
                method: None,
                diag: error,
            });
            return;
        }
        refused.push(RefusedSwitch {
            class: class.clone(),
            method: Some(index),
            diag: DiagError::new(
                Stage::Pass,
                DiagCode::EnumSwitchUnresolved,
                format!(
                    "{name} restores an enum switch on {}, which is written as a degraded class",
                    enum_class.source_name()
                ),
            )
            .for_method(index),
        });
    }
    // A `<clinit>` or an anonymous class's `initializer` has no placeholder
    // form, so the class cannot be written at all (the same rule spec §5.7 uses
    // for an unnormalizable `$VALUES` reference).
    for (kind, body) in [
        ("static initializer", decl.static_init.as_ref()),
        ("instance initializer", decl.initializer.as_ref()),
    ] {
        let Some(body) = body else {
            continue;
        };
        let Some(enum_class) = refused_switch(body, shapes, plan) else {
            continue;
        };
        refused.push(RefusedSwitch {
            class: class.clone(),
            method: None,
            diag: DiagError::new(
                Stage::Emit,
                DiagCode::EmitFailed,
                format!(
                    "the {kind} restores an enum switch on {}, which is written as a degraded class",
                    enum_class.source_name()
                ),
            ),
        });
    }
    for inner in &mut decl.inner {
        check_class(inner, shapes, plan, refused);
    }
    for constant in &mut decl.enum_constants {
        if let Some(body) = &mut constant.body {
            check_class(body, shapes, plan, refused);
        }
    }
    for method in &mut decl.methods {
        if let Some(body) = method.body.as_mut() {
            check_nested(&mut body.root, shapes, plan, refused);
        }
    }
    if let Some(body) = decl.static_init.as_mut() {
        check_nested(&mut body.root, shapes, plan, refused);
    }
    if let Some(body) = decl.initializer.as_mut() {
        check_nested(&mut body.root, shapes, plan, refused);
    }
}

/// Local and anonymous classes are declarations of this unit too, wherever the
/// `local_class` pass put them.
fn check_nested(
    stmt: &mut Stmt,
    shapes: &Shapes,
    plan: &UnitPlan,
    refused: &mut Vec<RefusedSwitch>,
) {
    if let Stmt::LocalClass(decl) = stmt {
        check_class(decl, shapes, plan, refused);
        return;
    }
    for_each_expr_mut(stmt, &mut |expr| match &mut expr.kind {
        ExprKind::NewAnon { class, .. } => check_class(class, shapes, plan, refused),
        ExprKind::Lambda { body, .. } => check_nested(&mut body.root, shapes, plan, refused),
        _ => {}
    });
    for child in stmt_children_mut(stmt) {
        check_nested(child, shapes, plan, refused);
    }
}

/// The enum class of the first `EnumConst` switch in `body` that cannot print
/// the label, if any. Nested lambda bodies carry their own type space and are
/// checked here too.
fn refused_switch(body: &Body, shapes: &Shapes, plan: &UnitPlan) -> Option<ClassRef> {
    let mut found = None;
    let mut lambdas: Vec<&Body> = Vec::new();
    for_each_stmt(&body.root, &mut |stmt| {
        if found.is_some() {
            return;
        }
        if let Stmt::Switch {
            selector, cases, ..
        } = stmt
        {
            if !cases.iter().any(|case| {
                case.keys
                    .iter()
                    .any(|key| matches!(key, SwitchKey::EnumConst(_)))
            }) {
                return;
            }
            let TypeRef::Class(enum_class) = body.types.resolved(selector.ty) else {
                return;
            };
            if !shapes.prints_as_enum(&enum_class, plan) {
                found = Some(enum_class);
            }
        }
        for_each_expr(stmt, &mut |expr| {
            if let ExprKind::Lambda { body, .. } = &expr.kind {
                lambdas.push(body);
            }
        });
    });
    if found.is_some() {
        return found;
    }
    for lambda in lambdas {
        if let Some(enum_class) = refused_switch(lambda, shapes, plan) {
            return Some(enum_class);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::{Expr, SwitchCase};
    use crate::ir::table::{TypeTable, VarTable};
    use crate::ir::unit::{ClassKind, MethodDecl, MethodId};
    use crate::ir::value::LocalId;
    use crate::model::{AccessFlags, MethodDescriptor, MethodInfo};
    use std::sync::Arc;

    fn method_info(name: &str, desc: &str, flags: AccessFlags) -> Arc<MethodInfo> {
        Arc::new(MethodInfo {
            flags,
            name: Arc::from(name),
            desc: MethodDescriptor::parse(desc).expect("test descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: None,
        })
    }

    fn decl(name: &str, flags: AccessFlags) -> ClassDecl {
        ClassDecl {
            name: ClassRef::new(name),
            kind: ClassKind::TopLevel,
            inner_name: None,
            standalone: false,
            captures: Vec::new(),
            initializer: None,
            flags,
            super_: None,
            interfaces: Vec::new(),
            signature: None,
            fields: Vec::new(),
            methods: Vec::new(),
            static_init: None,
            inner: Vec::new(),
            enum_constants: Vec::new(),
        }
    }

    /// A declaration of `name` whose only method either prints the simple
    /// `enum` header (`enum_header`) or the degraded `final class` form.
    fn enum_decl(name: &str, enum_header: bool) -> ClassDecl {
        let mut decl = decl(name, AccessFlags::ENUM);
        decl.methods.push(MethodDecl {
            id: MethodId(0),
            info: method_info("<init>", "(Ljava/lang/String;I)V", AccessFlags::PRIVATE),
            body: None,
            elided_params: if enum_header { 2 } else { 0 },
            enum_header,
            accessor_marker: false,
            stub: None,
        });
        decl
    }

    /// `switch (local) { case RED: }` — the shape `enum_switch` leaves behind.
    fn restored_switch(selector_ty: TypeRef) -> Body {
        let mut types = TypeTable::default();
        let selector = types.add_resolved(selector_ty);
        let key = types.add_resolved(TypeRef::int());
        Body {
            root: Stmt::Switch {
                selector: Expr::new(
                    ExprKind::Local(LocalId {
                        slot: 0,
                        version: 0,
                    }),
                    selector,
                    0,
                ),
                cases: vec![SwitchCase {
                    keys: vec![SwitchKey::EnumConst(Arc::from("RED"))],
                    body: vec![Stmt::Expr(Expr::new(
                        ExprKind::Const(crate::model::Constant::Int(1)),
                        key,
                        1,
                    ))],
                    falls_through: false,
                    is_default: false,
                }],
                default: None,
            },
            types,
            vars: VarTable::default(),
        }
    }

    fn switch_class(enum_class: &str) -> ClassDecl {
        let mut class = decl("demo/Use", AccessFlags::empty());
        class.methods.push(MethodDecl {
            id: MethodId(0),
            info: method_info("pick", "(Ldemo/Color;)I", AccessFlags::empty()),
            body: Some(restored_switch(TypeRef::Class(ClassRef::new(enum_class)))),
            elided_params: 0,
            enum_header: false,
            accessor_marker: false,
            stub: None,
        });
        class
    }

    /// The same declaration as `switch_class`, but the restored switch lives in
    /// a constructor whose body starts with a `super(...)` call.
    fn ctor_switch_class(enum_class: &str, head: bool) -> ClassDecl {
        let mut class = decl("demo/Use", AccessFlags::empty());
        class.super_ = Some(ClassRef::new("demo/Base"));
        let mut body = restored_switch(TypeRef::Class(ClassRef::new(enum_class)));
        let mut stmts = Vec::new();
        if head {
            let int = body.types.add_resolved(TypeRef::int());
            stmts.push(Stmt::CtorCall {
                target: crate::ir::value::CtorTarget::Super,
                args: vec![Expr::new(
                    ExprKind::Const(crate::model::Constant::Int(1)),
                    int,
                    0,
                )],
            });
        }
        stmts.push(body.root);
        body.root = Stmt::Seq(stmts);
        class.methods.push(MethodDecl {
            id: MethodId(0),
            info: method_info("<init>", "(I)V", AccessFlags::PUBLIC),
            body: Some(body),
            elided_params: 0,
            enum_header: false,
            accessor_marker: false,
            stub: None,
        });
        class
    }

    /// The metadata approximation said "simple enum"; the declaration says
    /// otherwise, and the label has to go (B1).
    #[test]
    fn a_degraded_enum_refuses_a_restored_switch_even_when_the_plan_says_enum() {
        let mut unit = Unit {
            package: Some(Arc::from("demo")),
            root: switch_class("demo/Color"),
            diags: Vec::new(),
        };
        unit.root.inner.push(enum_decl("demo/Color", false));
        let mut plan = UnitPlan::new();
        plan.add_fixed(&ClassRef::new("demo/Color"), &ClassRef::new("demo/Color"));
        plan.simple_enums.insert(ClassRef::new("demo/Color"));

        let refused = refuse_degraded_enum_switches(&mut unit, &plan);
        assert_eq!(refused.len(), 1, "the switch is refused");
        assert_eq!(refused[0].class, ClassRef::new("demo/Use"));
        assert_eq!(refused[0].method, Some(0));
        assert_eq!(refused[0].diag.code, DiagCode::EnumSwitchUnresolved);
        let method = &unit.root.methods[0];
        assert!(method.body.is_none(), "the body becomes a placeholder");
        assert_eq!(method.stub, Some(DiagCode::EnumSwitchUnresolved));
    }

    /// The same unit with the enum shape `render` needs keeps the labels.
    #[test]
    fn an_enum_form_class_keeps_the_restored_switch() {
        let mut unit = Unit {
            package: Some(Arc::from("demo")),
            root: switch_class("demo/Color"),
            diags: Vec::new(),
        };
        unit.root.inner.push(enum_decl("demo/Color", true));
        let mut plan = UnitPlan::new();
        plan.add_fixed(&ClassRef::new("demo/Color"), &ClassRef::new("demo/Color"));

        assert!(refuse_degraded_enum_switches(&mut unit, &plan).is_empty());
        assert!(unit.root.methods[0].body.is_some());
    }

    /// A class of the run that this unit does not declare is decided by the
    /// plan; an external class is trusted (the compiler resolves it from `-cp`).
    #[test]
    fn only_classes_of_the_run_are_checked() {
        let mut unit = Unit {
            package: Some(Arc::from("demo")),
            root: switch_class("demo/Color"),
            diags: Vec::new(),
        };
        let mut plan = UnitPlan::new();
        assert!(
            refuse_degraded_enum_switches(&mut unit, &plan).is_empty(),
            "a pool-only enum is the compiler's business"
        );

        plan.add_fixed(&ClassRef::new("demo/Color"), &ClassRef::new("demo/Color"));
        let refused = refuse_degraded_enum_switches(&mut unit, &plan);
        assert_eq!(refused.len(), 1, "the plan says degraded: refuse");
    }

    /// `<clinit>` and an anonymous `initializer` have no placeholder form, so a
    /// refused switch there is a class-level `EmitFailed`.
    #[test]
    fn a_refused_switch_in_an_initializer_fails_the_class() {
        let mut unit = Unit {
            package: Some(Arc::from("demo")),
            root: decl("demo/Use", AccessFlags::empty()),
            diags: Vec::new(),
        };
        unit.root.inner.push(enum_decl("demo/Color", false));
        unit.root.static_init = Some(restored_switch(TypeRef::Class(ClassRef::new("demo/Color"))));
        let mut plan = UnitPlan::new();
        plan.add_fixed(&ClassRef::new("demo/Color"), &ClassRef::new("demo/Color"));

        let refused = refuse_degraded_enum_switches(&mut unit, &plan);
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].method, None);
        assert_eq!(refused[0].diag.code, DiagCode::EmitFailed);
    }

    /// ADR 0012 §6: a constructor refused here keeps its `CtorCall`, so the
    /// placeholder still calls the base constructor (#65).
    #[test]
    fn a_refused_constructor_keeps_its_head() {
        let mut unit = Unit {
            package: Some(Arc::from("demo")),
            root: ctor_switch_class("demo/Color", true),
            diags: Vec::new(),
        };
        unit.root.inner.push(enum_decl("demo/Color", false));
        let mut plan = UnitPlan::new();
        plan.add_fixed(&ClassRef::new("demo/Color"), &ClassRef::new("demo/Color"));

        let refused = refuse_degraded_enum_switches(&mut unit, &plan);
        assert_eq!(refused.len(), 1, "the switch is refused");
        assert_eq!(refused[0].method, Some(0));
        assert_eq!(refused[0].diag.code, DiagCode::EnumSwitchUnresolved);

        let method = &unit.root.methods[0];
        assert_eq!(method.stub, Some(DiagCode::EnumSwitchUnresolved));
        let body = method
            .body
            .as_ref()
            .expect("the placeholder body keeps the head");
        let Stmt::Seq(stmts) = &body.root else {
            panic!("the placeholder body is a statement sequence");
        };
        assert_eq!(stmts.len(), 1, "only the head survives: {stmts:?}");
        assert!(
            matches!(
                &stmts[0],
                Stmt::CtorCall { target: crate::ir::value::CtorTarget::Super, args }
                    if args.len() == 1
            ),
            "the head is `super(1)`: {stmts:?}"
        );
    }

    /// A constructor with no head cannot become a method-level placeholder: the
    /// declaration has no constructor invocation to print (ADR 0012 §6).
    #[test]
    fn a_refused_constructor_without_a_head_fails_the_class() {
        let mut unit = Unit {
            package: Some(Arc::from("demo")),
            root: ctor_switch_class("demo/Color", false),
            diags: Vec::new(),
        };
        unit.root.inner.push(enum_decl("demo/Color", false));
        let mut plan = UnitPlan::new();
        plan.add_fixed(&ClassRef::new("demo/Color"), &ClassRef::new("demo/Color"));

        let refused = refuse_degraded_enum_switches(&mut unit, &plan);
        let class_level = refused
            .iter()
            .find(|refused| refused.method.is_none())
            .expect("a headless constructor is a class-level failure");
        assert_eq!(class_level.class, ClassRef::new("demo/Use"));
        assert_eq!(class_level.diag.code, DiagCode::CtorUnrepresentable);
    }
}
