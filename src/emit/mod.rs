//! Output-unit assembly and the only syntax emission point.

pub(crate) mod name_table;
mod render;

use std::sync::Arc;

use crate::diag::{DiagCode, DiagError, Stage};
use crate::ir::body::{Body, Expr, ExprKind};
use crate::ir::table::TypeTable;
use crate::ir::unit::{ClassDecl, FieldDecl, FieldInit, MethodDecl, MethodId, Unit};
use crate::model::{AccessFlags, ClassFile, Ctx, FieldInfo, MethodInfo, NestPlan};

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
    let mut fields = Vec::new();
    for field in &class.fields {
        if field.flags.contains(AccessFlags::SYNTHETIC) {
            continue;
        }
        fields.push(FieldDecl {
            info: field.clone(),
            init: static_init_expr(field, &mut diags)?,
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
            signature: None,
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
    diags: &mut Vec<DiagError>,
) -> Result<Option<FieldInit>, DiagError> {
    if !field.flags.contains(AccessFlags::STATIC) {
        return Ok(None);
    }
    let Some(constant) = &field.constant else {
        return Ok(None);
    };
    let mut types = TypeTable::default();
    let ty = types.add_resolved(field.desc.clone());
    let expr = Expr::new(ExprKind::Const(constant.clone()), ty, 0);
    if constant.java_literal().is_some() {
        Ok(Some(FieldInit {
            expr,
            types: Arc::new(types),
        }))
    } else {
        diags.push(DiagError::new(
            Stage::Emit,
            DiagCode::Unrepresentable,
            format!("field {} has an unrepresentable constant", field.name),
        ));
        Ok(None)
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
