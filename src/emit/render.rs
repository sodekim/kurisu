//! Java 8 source rendering for the straight-line skeleton.

use std::collections::{BTreeMap, BTreeSet};

use crate::diag::{DiagCode, DiagError, Stage};
use crate::emit::name_table::NameTable;
use crate::emit::EmitOutput;
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::table::{TypeTable, VarTable};
use crate::ir::unit::{ClassDecl, FieldDecl, MethodDecl, Unit};
use crate::ir::value::{CtorTarget, ErasedSam, LocalId, MethodRefForm};
use crate::model::signature;
use crate::model::Ctx;
use crate::model::{
    format_constant, AccessFlags, BinOpKind, ClassRef, Constant, MethodDescriptor, TypeRef,
    UnOpKind,
};

pub(crate) fn render(unit: &Unit, _ctx: &dyn Ctx) -> Result<EmitOutput, DiagError> {
    let table = NameTable::new(unit);
    let mut diags = Vec::new();
    let mut lines = Vec::new();
    if let Some(package) = &unit.package {
        lines.push(format!("package {package};"));
        lines.push(String::new());
    }
    render_class(&unit.root, &table, 0, &mut lines, &mut diags, None).map_err(|error| {
        // `Err` is class-level: the public contract allows only `EmitFailed`
        // and `CtorUnrepresentable`. A method-level code that escaped while
        // rendering a class-level construct (a field initializer, a `static`
        // block) is an emit failure, not a class-level `Unrepresentable`.
        if error.code == DiagCode::CtorUnrepresentable || error.code == DiagCode::EmitFailed {
            error
        } else {
            DiagError::new(
                Stage::Emit,
                DiagCode::EmitFailed,
                format!("class rendering failed: {}", error.message),
            )
        }
    })?;
    let mut source = lines.join("\n");
    while source.ends_with("\n\n") {
        source.pop();
    }
    if !source.ends_with('\n') {
        source.push('\n');
    }
    Ok(EmitOutput { source, diags })
}

fn render_class(
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
    lines: &mut Vec<String>,
    diags: &mut Vec<DiagError>,
    captures: Option<&CaptureMap<'_>>,
) -> Result<(), DiagError> {
    // `emit` walks the whole declaration tree; every diagnostic and every
    // class-level refusal names the declaration it came from so the batch
    // layer can route it to that candidate (spec §7.2). A nested class tags
    // its own diagnostics first, so the outer call never overwrites it.
    let start = diags.len();
    let result = render_class_inner(class, table, indent, lines, diags, captures);
    for diag in &mut diags[start..] {
        diag.set_owner(class.name.clone());
    }
    result.map_err(|error| error.for_class(class.name.clone()))
}

fn render_class_inner(
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
    lines: &mut Vec<String>,
    diags: &mut Vec<DiagError>,
    captures: Option<&CaptureMap<'_>>,
) -> Result<(), DiagError> {
    if class.flags.contains(AccessFlags::MODULE) {
        return Err(DiagError::new(
            Stage::Emit,
            DiagCode::EmitFailed,
            "module-info classes are not supported",
        ));
    }
    let is_annotation = class.flags.contains(AccessFlags::ANNOTATION);
    if is_annotation {
        // Annotation uses are not emitted in v0.1; the annotation type keeps
        // the empty-element-set form so the declaration itself compiles.
        let pad = "    ".repeat(indent);
        let mut header = format!(
            "{pad}{}@interface {}",
            interface_modifiers(class, indent > 0),
            source_simple_name(class)
        );
        if let Some(raw) = &class.signature {
            if let Ok(sig) = signature::parse_class(raw.as_str()) {
                header.push_str(&signature::render_type_params(
                    &sig.type_params,
                    &class_spelling(table),
                ));
            }
        }
        header.push_str(" {");
        lines.push(header);
        lines.push(format!("{pad}}}"));
        return Ok(());
    }
    let is_interface = class.flags.contains(AccessFlags::INTERFACE);
    if is_interface {
        if class
            .methods
            .iter()
            .any(|method| method.info.flags.contains(AccessFlags::PRIVATE))
        {
            return Err(DiagError::new(
                Stage::Emit,
                DiagCode::EmitFailed,
                "Java 9+ private interface methods are not supported",
            ));
        }
        if class
            .methods
            .iter()
            .any(|method| &*method.info.name == "<init>")
        {
            return Err(DiagError::new(
                Stage::Emit,
                DiagCode::EmitFailed,
                "interface constructors are not legal Java",
            ));
        }
        if class.static_init.is_some() {
            return Err(DiagError::new(
                Stage::Emit,
                DiagCode::EmitFailed,
                "interface static initializer could not be folded into field initializers",
            ));
        }
    }
    let is_enum = class.flags.contains(AccessFlags::ENUM);
    // The one fact `enum_guard` also reads: a promoted constant list or an
    // elided `(String, int)` header means `enum` syntax (ADR 0021 §7).
    let simple_enum = class.prints_as_enum();
    let pad = "    ".repeat(indent);
    let mut class_params: Vec<signature::TypeParam> = Vec::new();
    let mut type_params = String::new();
    let mut super_text: Option<String> = None;
    let mut interfaces_text: Vec<String> = class
        .interfaces
        .iter()
        .map(|interface| table.class_name(interface))
        .collect();
    if let Some(raw) = &class.signature {
        match signature::parse_class(raw.as_str()) {
            Ok(sig)
                if signature::validate_class(&sig, class.super_.as_ref(), &class.interfaces) =>
            {
                type_params =
                    signature::render_type_params(&sig.type_params, &class_spelling(table));
                class_params = sig.type_params.clone();
                if !is_enum {
                    if let Some(super_) = &class.super_ {
                        if super_.as_str() != "java/lang/Object" {
                            super_text =
                                Some(signature::render_type(&sig.super_, &class_spelling(table)));
                        }
                    }
                }
                interfaces_text = sig
                    .interfaces
                    .iter()
                    .map(|ty| signature::render_type(ty, &class_spelling(table)))
                    .collect();
            }
            Ok(_) => diags.push(DiagError::new(
                Stage::Emit,
                DiagCode::Unrepresentable,
                "class signature does not match the class descriptor; falling back",
            )),
            Err(message) => diags.push(DiagError::new(
                Stage::Emit,
                DiagCode::Unrepresentable,
                format!("class signature is malformed ({message}); falling back"),
            )),
        }
    }
    if super_text.is_none() && !is_enum && !is_interface {
        if let Some(super_) = &class.super_ {
            if super_.as_str() != "java/lang/Object" {
                super_text = Some(table.class_name(super_));
            }
        }
    }
    let mut header = String::new();
    header.push_str(&pad);
    if simple_enum {
        header.push_str(&enum_modifiers(class));
    } else if is_enum {
        header.push_str(&downgraded_enum_modifiers(class));
    } else if is_interface {
        header.push_str(&interface_modifiers(class, indent > 0));
        header.push_str("interface ");
    } else if class.kind == crate::ir::unit::ClassKind::Local && !class.standalone {
        header.push_str(&local_class_modifiers(class));
        header.push_str("class ");
    } else {
        header.push_str(&class_modifiers(class, indent > 0));
        header.push_str("class ");
    }
    header.push_str(&source_simple_name(class));
    header.push_str(&type_params);
    if let Some(super_text) = super_text {
        header.push_str(" extends ");
        header.push_str(&super_text);
    }
    if !interfaces_text.is_empty() {
        if is_interface {
            header.push_str(" extends ");
        } else {
            header.push_str(" implements ");
        }
        header.push_str(&interfaces_text.join(", "));
    }
    header.push_str(" {");
    lines.push(header);

    let mut members: Vec<Vec<String>> = Vec::new();
    let mut enum_constant_count = 0;
    if simple_enum {
        if !class.enum_constants.is_empty() {
            // A promoted enum prints `NAME(args) { ... }` from the claimed
            // constant list (ADR 0021 §2/§7).
            enum_constant_count = class.enum_constants.len();
            members.push(render_enum_constants(class, table, indent + 1, diags)?);
        } else {
            let constants: Vec<&FieldDecl> = class
                .fields
                .iter()
                .filter(|field| field.info.flags.contains(AccessFlags::ENUM))
                .collect();
            enum_constant_count = constants.len();
            if !constants.is_empty() {
                let constant_pad = "    ".repeat(indent + 1);
                let mut lines = Vec::new();
                let last = constants.len().saturating_sub(1);
                for (index, field) in constants.iter().enumerate() {
                    let terminator = if index == last { ";" } else { "," };
                    lines.push(format!("{constant_pad}{}{terminator}", field.info.name));
                }
                members.push(lines);
            }
        }
    }
    // ADR 0029 §5 / spec §6.1: compute the static initializer first, into a
    // temporary line buffer and a temporary diagnostic buffer. On failure drop
    // both, clone the field table and default every blank final; the output
    // order stays fields-then-block, so the rollback is invisible in the text.
    let rollback = static_init_with_rollback(class, table, indent + 1, &class_params, captures);
    let fields = rollback.dropped_fields.as_deref().unwrap_or(&class.fields);
    for field in fields {
        if simple_enum && field.info.flags.contains(AccessFlags::ENUM) {
            continue;
        }
        let (field_lines, field_diags) =
            render_field(field, class, table, indent + 1, &class_params, captures)?;
        diags.extend(field_diags);
        members.push(field_lines);
    }
    if let Some(diag) = rollback.drop_diag {
        diags.push(diag);
    }
    if let Some((init_lines, init_diags)) = rollback.output {
        diags.extend(init_diags);
        members.push(init_lines);
    }
    for method in &class.methods {
        let (method_lines, method_diags) =
            render_method(method, class, table, indent + 1, &class_params, captures)?;
        diags.extend(method_diags);
        members.push(method_lines);
    }
    for inner in &class.inner {
        let mut nested = Vec::new();
        render_class(inner, table, indent + 1, &mut nested, diags, None)?;
        members.push(nested);
    }
    if simple_enum && enum_constant_count == 0 && !members.is_empty() {
        // A member declaration after an empty constant list needs the
        // separating `;` of `EnumBodyDeclarations`.
        members.insert(0, vec![format!("{};", "    ".repeat(indent + 1))]);
    }
    for (index, member) in members.into_iter().enumerate() {
        if index > 0 {
            lines.push(String::new());
        }
        lines.extend(member);
    }
    lines.push(format!("{pad}}}"));
    Ok(())
}

/// The promoted constant list: `NAME`, `NAME(args)` or `NAME(args) { ... }`,
/// with the empty body printed as `{}` so the constant keeps its own class
/// identity (ADR 0021 §2).
fn render_enum_constants(
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
    diags: &mut Vec<DiagError>,
) -> Result<Vec<String>, DiagError> {
    let pad = "    ".repeat(indent);
    let mut lines = Vec::new();
    let last = class.enum_constants.len().saturating_sub(1);
    for (index, constant) in class.enum_constants.iter().enumerate() {
        let terminator = if index == last { ";" } else { "," };
        let mut text = format!("{pad}{}", constant.field.name);
        if !constant.args.is_empty() {
            let mut args = Vec::with_capacity(constant.args.len());
            for arg in &constant.args {
                let ty = constant.types.resolved(arg.ty);
                args.push(expr_text(
                    arg,
                    &constant.types,
                    None,
                    None,
                    class,
                    table,
                    &ty,
                    PREC_TERNARY,
                    diags,
                    None,
                )?);
            }
            text.push('(');
            text.push_str(&args.join(", "));
            text.push(')');
        }
        let Some(body) = &constant.body else {
            text.push_str(terminator);
            lines.push(text);
            continue;
        };
        let members = render_constant_body_members(body, table, indent + 1, diags)?;
        if members.is_empty() {
            text.push_str(" {}");
            text.push_str(terminator);
            lines.push(text);
            continue;
        }
        lines.push(format!("{text} {{"));
        for (index, member) in members.into_iter().enumerate() {
            if index > 0 {
                lines.push(String::new());
            }
            lines.extend(member);
        }
        lines.push(format!("{pad}}}{terminator}"));
    }
    Ok(lines)
}

/// The members of one `{ ... }` constant body, in classfile order: fields, the
/// instance initializer block, methods, member classes. No header, no
/// constructor (ADR 0021 §2).
fn render_constant_body_members(
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
    diags: &mut Vec<DiagError>,
) -> Result<Vec<Vec<String>>, DiagError> {
    // A constant body has no `render_class` call of its own: tag its
    // diagnostics here, the same single-source rule as a rendered class.
    let start = diags.len();
    let result = render_constant_body_members_inner(class, table, indent, diags);
    for diag in &mut diags[start..] {
        diag.set_owner(class.name.clone());
    }
    result.map_err(|error| error.for_class(class.name.clone()))
}

fn render_constant_body_members_inner(
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
    diags: &mut Vec<DiagError>,
) -> Result<Vec<Vec<String>>, DiagError> {
    let mut members: Vec<Vec<String>> = Vec::new();
    // A constant body's members are rendered in classfile order (fields,
    // instance initializer, static initializer), so the block is computed
    // first and rolled back exactly like the class path (ADR 0029 §5).
    let rollback = static_init_with_rollback(class, table, indent, &[], None);
    let fields = rollback.dropped_fields.as_deref().unwrap_or(&class.fields);
    for field in fields {
        let (lines, field_diags) = render_field(field, class, table, indent, &[], None)?;
        diags.extend(field_diags);
        members.push(lines);
    }
    if let Some(diag) = rollback.drop_diag {
        diags.push(diag);
    }
    if let Some(initializer) = &class.initializer {
        let mut lines = vec![format!("{}{{", "    ".repeat(indent))];
        render_body_stmts(
            initializer,
            class,
            table,
            indent + 1,
            &mut lines,
            diags,
            None,
            None,
            &[],
        )?;
        lines.push(format!("{}}}", "    ".repeat(indent)));
        members.push(lines);
    }
    if let Some((lines, init_diags)) = rollback.output {
        diags.extend(init_diags);
        members.push(lines);
    }
    for method in &class.methods {
        let (lines, method_diags) = render_method(method, class, table, indent, &[], None)?;
        diags.extend(method_diags);
        members.push(lines);
    }
    for inner in &class.inner {
        let mut nested = Vec::new();
        render_class(inner, table, indent, &mut nested, diags, None)?;
        members.push(nested);
    }
    Ok(members)
}

fn class_modifiers(class: &ClassDecl, nested: bool) -> String {
    let mut parts = Vec::new();
    if nested {
        if class.flags.contains(AccessFlags::PUBLIC) {
            parts.push("public");
        } else if class.flags.contains(AccessFlags::PROTECTED) {
            parts.push("protected");
        } else if class.flags.contains(AccessFlags::PRIVATE) {
            parts.push("private");
        }
        if class.flags.contains(AccessFlags::STATIC) {
            parts.push("static");
        }
    } else if class.flags.contains(AccessFlags::PUBLIC) {
        parts.push("public");
    }
    if class.flags.contains(AccessFlags::ABSTRACT) {
        parts.push("abstract");
    } else if class.flags.contains(AccessFlags::FINAL) {
        parts.push("final");
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("{} ", parts.join(" "))
    }
}

fn interface_modifiers(class: &ClassDecl, nested: bool) -> String {
    let mut parts = Vec::new();
    if nested {
        if class.flags.contains(AccessFlags::PUBLIC) {
            parts.push("public");
        } else if class.flags.contains(AccessFlags::PROTECTED) {
            parts.push("protected");
        } else if class.flags.contains(AccessFlags::PRIVATE) {
            parts.push("private");
        }
        if class.flags.contains(AccessFlags::STATIC) {
            parts.push("static");
        }
    } else if class.flags.contains(AccessFlags::PUBLIC) {
        parts.push("public");
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("{} ", parts.join(" "))
    }
}

fn source_simple_name(class: &ClassDecl) -> String {
    if class.standalone {
        return class.name.binary_simple_name().to_string();
    }
    match &class.inner_name {
        Some(name) => name.to_string(),
        // ADR 0033 §2: the declared name is the binary simple name.
        None => class.name.binary_simple_name().to_string(),
    }
}

/// ADR 0033 §3: signature rendering takes the unit's spelling function as a
/// closure, so `model` never depends on `emit`.
fn class_spelling(table: &NameTable) -> impl Fn(&ClassRef) -> String + '_ {
    move |class| table.class_name(class)
}

/// Java 8 local classes may be `final`/`abstract`, but never carry a
/// visibility or `static` modifier.
fn local_class_modifiers(class: &ClassDecl) -> String {
    if class.flags.contains(AccessFlags::ABSTRACT) {
        "abstract ".to_string()
    } else if class.flags.contains(AccessFlags::FINAL) {
        "final ".to_string()
    } else {
        String::new()
    }
}

/// `enum` replaces `final`/`abstract` in the class header.
fn enum_modifiers(class: &ClassDecl) -> String {
    let mut parts = Vec::new();
    for (flag, text) in [
        (AccessFlags::PUBLIC, "public"),
        (AccessFlags::PROTECTED, "protected"),
        (AccessFlags::PRIVATE, "private"),
        (AccessFlags::STATIC, "static"),
    ] {
        if class.flags.contains(flag) {
            parts.push(text);
        }
    }
    parts.push("enum");
    format!("{} ", parts.join(" "))
}

/// Complex enums are downgraded to a plain `final class`; they no longer
/// extend `java.lang.Enum` and keep their `(String, int, ...)` constructors.
fn downgraded_enum_modifiers(class: &ClassDecl) -> String {
    let mut parts = Vec::new();
    for (flag, text) in [
        (AccessFlags::PUBLIC, "public"),
        (AccessFlags::PROTECTED, "protected"),
        (AccessFlags::PRIVATE, "private"),
        (AccessFlags::STATIC, "static"),
    ] {
        if class.flags.contains(flag) {
            parts.push(text);
        }
    }
    parts.push("final");
    parts.push("class");
    format!("{} ", parts.join(" "))
}

fn render_field(
    field: &FieldDecl,
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
    class_params: &[signature::TypeParam],
    captures: Option<&CaptureMap<'_>>,
) -> Result<(Vec<String>, Vec<DiagError>), DiagError> {
    let mut diags = Vec::new();
    let mut mods = Vec::new();
    for (flag, text) in [
        (AccessFlags::PUBLIC, "public"),
        (AccessFlags::PROTECTED, "protected"),
        (AccessFlags::PRIVATE, "private"),
        (AccessFlags::STATIC, "static"),
        (AccessFlags::FINAL, "final"),
        (AccessFlags::TRANSIENT, "transient"),
        (AccessFlags::VOLATILE, "volatile"),
    ] {
        if field.info.flags.contains(flag) {
            mods.push(text);
        }
    }
    let pad = "    ".repeat(indent);
    let mut line = pad.clone();
    if !mods.is_empty() {
        line.push_str(&mods.join(" "));
        line.push(' ');
    }
    let mut rendered = table.checked_type_name(&field.info.desc)?;
    if let Some(raw) = &field.info.signature {
        match signature::parse_field(raw.as_str()) {
            Ok(sig) if signature::validate_field(&sig, &field.info.desc, class_params) => {
                rendered = signature::render_type(&sig, &class_spelling(table));
            }
            Ok(_) => diags.push(DiagError::new(
                Stage::Emit,
                DiagCode::Unrepresentable,
                format!(
                    "field signature of {} does not match its descriptor; falling back",
                    field.info.name
                ),
            )),
            Err(message) => diags.push(DiagError::new(
                Stage::Emit,
                DiagCode::Unrepresentable,
                format!(
                    "field signature of {} is malformed ({message}); falling back",
                    field.info.name
                ),
            )),
        }
    }
    line.push_str(&rendered);
    line.push(' ');
    line.push_str(&field.info.name);
    if let Some(init) = &field.init {
        let expr = expr_text(
            &init.expr,
            &init.types,
            None,
            captures,
            class,
            table,
            &field.info.desc,
            PREC_TERNARY,
            &mut diags,
            None,
        )?;
        line.push_str(" = ");
        line.push_str(&init_expr(&expr, &pad));
    }
    line.push(';');
    Ok((vec![line], diags))
}

/// The rollback state of one class-level static initializer (ADR 0029 §5):
/// rendered lines on success, or defaulted fields plus the single
/// `StaticInitDropped` diagnostic on failure.
struct StaticInitRollback {
    output: Option<(Vec<String>, Vec<DiagError>)>,
    dropped_fields: Option<Vec<FieldDecl>>,
    drop_diag: Option<DiagError>,
}

fn static_init_with_rollback(
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
    class_params: &[signature::TypeParam],
    captures: Option<&CaptureMap<'_>>,
) -> StaticInitRollback {
    let mut rollback = StaticInitRollback {
        output: None,
        dropped_fields: None,
        drop_diag: None,
    };
    let Some(static_init) = &class.static_init else {
        return rollback;
    };
    match render_static_init(
        static_init,
        class,
        table,
        indent,
        None,
        class_params,
        captures,
    ) {
        Ok(rendered) => rollback.output = Some(rendered),
        Err(error) => {
            let mut fields = class.fields.clone();
            let defaulted = super::default_blank_static_finals(&mut fields);
            rollback.dropped_fields = Some(fields);
            rollback.drop_diag = Some(
                DiagError::new(
                    Stage::Emit,
                    DiagCode::StaticInitDropped,
                    format!(
                        "the static initializer of {} could not be rendered ({}); dropped the block and default-initialized {defaulted} blank final field(s)",
                        class.name.source_name(),
                        error.message
                    ),
                )
                .for_class(class.name.clone()),
            );
        }
    }
    rollback
}

fn render_static_init(
    body: &Body,
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
    method_index: Option<usize>,
    class_params: &[signature::TypeParam],
    captures: Option<&CaptureMap<'_>>,
) -> Result<(Vec<String>, Vec<DiagError>), DiagError> {
    let mut diags = Vec::new();
    let pad = "    ".repeat(indent);
    // A blank `static final` field may only be assigned by its simple name in
    // a static initializer (JLS 16); `Owner.FIELD = ...` does not compile.
    let blank_finals: BTreeSet<&str> = class
        .fields
        .iter()
        .filter(|field| {
            field
                .info
                .flags
                .contains(AccessFlags::STATIC | AccessFlags::FINAL)
                && field.init.is_none()
        })
        .map(|field| &*field.info.name)
        .collect();
    let mut lines = vec![format!("{pad}static {{")];
    match &body.root {
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                // A `<clinit>` ends with the JVM's `return`; it has no Java
                // statement form inside a static initializer.
                if matches!(stmt, Stmt::Return(None)) {
                    continue;
                }
                render_stmt(
                    stmt,
                    body,
                    class,
                    table,
                    indent + 1,
                    Some(&blank_finals),
                    &mut lines,
                    &mut diags,
                    method_index,
                    captures,
                    class_params,
                )?;
            }
        }
        stmt => {
            if !matches!(stmt, Stmt::Return(None)) {
                render_stmt(
                    stmt,
                    body,
                    class,
                    table,
                    indent + 1,
                    Some(&blank_finals),
                    &mut lines,
                    &mut diags,
                    method_index,
                    None,
                    class_params,
                )?;
            }
        }
    }
    lines.push(format!("{pad}}}"));
    Ok((lines, diags))
}

fn render_method(
    method: &MethodDecl,
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
    class_params: &[signature::TypeParam],
    captures: Option<&CaptureMap<'_>>,
) -> Result<(Vec<String>, Vec<DiagError>), DiagError> {
    let pad = "    ".repeat(indent);
    let mut diags = Vec::new();
    let (signature, signature_diags) =
        method_signature(method, class, table, indent, class_params)?;
    diags.extend(
        signature_diags
            .into_iter()
            .map(|diag| diag.for_method(usize::from(method.id.0))),
    );

    let is_interface = class.flags.contains(AccessFlags::INTERFACE);
    let is_abstract = method.info.flags.contains(AccessFlags::ABSTRACT)
        || method.info.flags.contains(AccessFlags::NATIVE)
        || (is_interface && method.body.is_none() && method.stub.is_none());
    if is_abstract {
        return Ok((vec![format!("{signature};")], diags));
    }

    let mut body_lines = Vec::new();
    if let Some(code) = method.stub {
        body_lines.extend(placeholder(&pad, method, class, table, code)?);
    } else if let Some(body) = &method.body {
        match render_body_stmts(
            body,
            class,
            table,
            indent + 1,
            &mut body_lines,
            &mut diags,
            Some(usize::from(method.id.0)),
            captures,
            class_params,
        ) {
            Ok(()) => {}
            Err(error) => {
                let code = error.code;
                diags.push(error.for_method(usize::from(method.id.0)));
                body_lines.clear();
                body_lines.extend(placeholder(&pad, method, class, table, code)?);
            }
        }
    } else {
        let code = DiagCode::Unrepresentable;
        diags.push(
            DiagError::new(
                Stage::Emit,
                code,
                "method has no body but is not abstract or native",
            )
            .for_method(usize::from(method.id.0)),
        );
        body_lines.extend(placeholder(&pad, method, class, table, code)?);
    }

    let mut lines = vec![format!("{signature} {{")];
    lines.extend(body_lines);
    lines.push(format!("{pad}}}"));
    Ok((lines, diags))
}

fn method_signature(
    method: &MethodDecl,
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
    class_params: &[signature::TypeParam],
) -> Result<(String, Vec<DiagError>), DiagError> {
    let pad = "    ".repeat(indent);
    let mut diags = Vec::new();
    let visible = usize::from(method.elided_params);
    // Enum constructors hide the synthesized `(String, int)` header from the
    // source signature; complex enums keep it in the descriptor.
    let signature_offset =
        if class.flags.contains(AccessFlags::ENUM) && &*method.info.name == "<init>" {
            2
        } else {
            0
        };
    let varargs = method.info.flags.contains(AccessFlags::VARARGS);
    let name = if &*method.info.name == "<init>" {
        source_simple_name(class)
    } else {
        method.info.name.to_string()
    };

    if let Some(raw) = &method.info.signature {
        let visible_desc = visible_descriptor(&method.info.desc, signature_offset);
        match signature::parse_method(raw.as_str()) {
            Ok(sig) if signature::validate_method(&sig, &visible_desc, class_params) => {
                let mut line = pad.clone();
                line.push_str(&method_annotation_prefix(method, &pad));
                line.push_str(&method_modifiers(method, class));
                line.push_str(&signature::render_type_params(
                    &sig.type_params,
                    &class_spelling(table),
                ));
                // A constructor omits its return type; every other method,
                // including a void one, must spell it. Otherwise a generic
                // `void add(T)` signature becomes `add(T)`.
                let constructor = &*method.info.name == "<init>";
                if !constructor
                    || !matches!(
                        &sig.ret,
                        signature::TypeSig::Primitive(crate::model::Primitive::Void)
                    )
                {
                    line.push_str(&signature::render_type(&sig.ret, &class_spelling(table)));
                    line.push(' ');
                }
                line.push_str(&name);
                line.push('(');
                match render_params_with_types(
                    method,
                    table,
                    &sig.params,
                    visible,
                    signature_offset,
                ) {
                    Ok(rendered) => {
                        line.push_str(&rendered);
                    }
                    Err(error) => {
                        diags.push(error);
                        let mut fallback = pad.clone();
                        fallback
                            .push_str(&method_signature_fallback(method, class, table, indent)?);
                        return Ok((fallback, diags));
                    }
                }
                line.push(')');
                let throws: Vec<String> = if sig.throws.is_empty() {
                    method
                        .info
                        .exceptions
                        .iter()
                        .map(|class| table.class_name(class))
                        .collect()
                } else {
                    sig.throws
                        .iter()
                        .map(|ty| signature::render_type(ty, &class_spelling(table)))
                        .collect()
                };
                if !throws.is_empty() {
                    line.push_str(" throws ");
                    line.push_str(&throws.join(", "));
                }
                return Ok((line, diags));
            }
            Ok(_) => diags.push(DiagError::new(
                Stage::Emit,
                DiagCode::Unrepresentable,
                format!(
                    "method signature of {} does not match its descriptor; falling back",
                    method.info.name
                ),
            )),
            Err(message) => diags.push(DiagError::new(
                Stage::Emit,
                DiagCode::Unrepresentable,
                format!(
                    "method signature of {} is malformed ({message}); falling back",
                    method.info.name
                ),
            )),
        }
    }

    let mut line = pad;
    line.push_str(&method_signature_fallback(method, class, table, indent)?);
    let _ = varargs;
    Ok((line, diags))
}

fn render_params_with_types(
    method: &MethodDecl,
    table: &NameTable,
    types: &[signature::TypeSig],
    visible: usize,
    signature_offset: usize,
) -> Result<String, DiagError> {
    let mut params = Vec::new();
    let mut slot = if method.info.flags.contains(AccessFlags::STATIC) {
        0
    } else {
        1
    };
    let varargs = method.info.flags.contains(AccessFlags::VARARGS);
    let last = method.info.desc.params.len().saturating_sub(1);
    for (index, param) in method.info.desc.params.iter().enumerate() {
        let param_slot = descriptor_param_slot(method, index, slot);
        if index >= visible {
            let name = param_name(method, param_slot, index)?;
            let signature_index = index.saturating_sub(signature_offset);
            let mut text = if index < signature_offset {
                table.checked_type_name(param)?
            } else {
                match types.get(signature_index) {
                    Some(ty) => signature::render_type(ty, &class_spelling(table)),
                    None => table.checked_type_name(param)?,
                }
            };
            if varargs
                && index == last
                && types.len() > signature_index
                && index >= signature_offset
            {
                if let Some(signature::TypeSig::Array(elem)) = types.get(signature_index) {
                    text = format!(
                        "{}...",
                        signature::render_type(elem, &class_spelling(table))
                    );
                } else {
                    text.push_str("...");
                }
            }
            params.push(format!("{text} {name}"));
        }
        slot = slot.saturating_add(param.slot_width());
    }
    Ok(params.join(", "))
}

fn visible_descriptor(desc: &MethodDescriptor, elided: usize) -> MethodDescriptor {
    MethodDescriptor {
        params: desc.params.iter().skip(elided).cloned().collect(),
        ret: desc.ret.clone(),
    }
}

/// The single `@Override` print site shared by `method_signature` and
/// `method_signature_fallback` (and therefore by `render_method`). The caller
/// has already emitted the leading indent; this adds the annotation line and
/// the indent for the modifiers line that follows (ADR 0030 §5, spec §6.4).
fn method_annotation_prefix(method: &MethodDecl, pad: &str) -> String {
    if method.override_annotation {
        format!("@Override\n{pad}")
    } else {
        String::new()
    }
}

fn method_signature_fallback(
    method: &MethodDecl,
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
) -> Result<String, DiagError> {
    let pad = "    ".repeat(indent);
    let mut line = method_annotation_prefix(method, &pad);
    line.push_str(&method_modifiers(method, class));
    if &*method.info.name == "<init>" {
        line.push_str(&source_simple_name(class));
    } else {
        line.push_str(&table.checked_type_name(&method.info.desc.ret)?);
        line.push(' ');
        line.push_str(&method.info.name);
    }
    line.push('(');
    line.push_str(&render_params(method, table)?);
    line.push(')');
    if !method.info.exceptions.is_empty() {
        line.push_str(" throws ");
        line.push_str(
            &method
                .info
                .exceptions
                .iter()
                .map(|class| table.class_name(class))
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    Ok(line)
}

fn method_modifiers(method: &MethodDecl, class: &ClassDecl) -> String {
    let mut parts = Vec::new();
    for (flag, text) in [
        (AccessFlags::PUBLIC, "public"),
        (AccessFlags::PROTECTED, "protected"),
        (AccessFlags::PRIVATE, "private"),
        (AccessFlags::STATIC, "static"),
        (AccessFlags::FINAL, "final"),
        (AccessFlags::ABSTRACT, "abstract"),
        (AccessFlags::SYNCHRONIZED, "synchronized"),
        (AccessFlags::NATIVE, "native"),
        (AccessFlags::STRICT, "strictfp"),
    ] {
        if method.info.flags.contains(flag) {
            parts.push(text);
        }
    }
    if class.flags.contains(AccessFlags::INTERFACE) {
        // Interface members are implicitly public; a method with a body and
        // no static/abstract flag is a Java 8 default method.
        if !parts
            .iter()
            .any(|part| matches!(*part, "public" | "protected" | "private"))
        {
            parts.insert(0, "public");
        }
        let is_static = method.info.flags.contains(AccessFlags::STATIC);
        let is_abstract = method.info.flags.contains(AccessFlags::ABSTRACT)
            || method.info.flags.contains(AccessFlags::NATIVE);
        if !is_static && !is_abstract {
            let insert_at = usize::from(
                parts
                    .first()
                    .is_some_and(|part| matches!(*part, "public" | "protected" | "private")),
            );
            parts.insert(insert_at, "default");
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("{} ", parts.join(" "))
    }
}

fn render_params(method: &MethodDecl, table: &NameTable) -> Result<String, DiagError> {
    let mut params = Vec::new();
    let mut slot = if method.info.flags.contains(AccessFlags::STATIC) {
        0
    } else {
        1
    };
    let visible = usize::from(method.elided_params);
    let marker = method
        .accessor_marker
        .then(|| method.info.desc.params.len().saturating_sub(1));
    for (index, param) in method.info.desc.params.iter().enumerate() {
        let param_slot = descriptor_param_slot(method, index, slot);
        if index >= visible {
            let name = param_name(method, param_slot, index)?;
            // A kept accessor constructor's marker parameter is spelled
            // `Object` so the marker type never reaches the source.
            let ty = if Some(index) == marker {
                TypeRef::object()
            } else {
                param.clone()
            };
            let mut text = format!("{} {name}", table.checked_type_name(&ty)?);
            if method.info.flags.contains(AccessFlags::VARARGS)
                && index + 1 == method.info.desc.params.len()
            {
                let element = param.element_type().unwrap_or_else(|| param.clone());
                text = format!("{}... {name}", table.checked_type_name(&element)?);
            }
            params.push(text);
        }
        slot = slot.saturating_add(param.slot_width());
    }
    Ok(params.join(", "))
}

/// The JVM slot a descriptor parameter is named from. A rewritten descriptor
/// (local class capture folding) records the original slots in `param_slots`;
/// otherwise the descriptor's own order derives them from `sequential`.
fn descriptor_param_slot(method: &MethodDecl, index: usize, sequential: u16) -> u16 {
    method
        .param_slots
        .as_ref()
        .and_then(|slots| slots.get(index))
        .copied()
        .unwrap_or(sequential)
}

fn param_name(method: &MethodDecl, slot: u16, index: usize) -> Result<String, DiagError> {
    let Some(body) = &method.body else {
        return Ok(format!("p{index}"));
    };
    body.vars
        .vars
        .iter()
        .find(|info| info.is_param && info.local.slot == slot)
        .and_then(|info| info.name.as_ref())
        .map(|name| name.to_string())
        .ok_or_else(|| {
            DiagError::new(
                Stage::Emit,
                DiagCode::EmitFailed,
                format!("parameter {index} has no name"),
            )
        })
}

fn placeholder(
    pad: &str,
    method: &MethodDecl,
    class: &ClassDecl,
    table: &NameTable,
    code: DiagCode,
) -> Result<Vec<String>, DiagError> {
    let mut lines = Vec::new();
    if &*method.info.name == "<init>" {
        if let Some(body) = &method.body {
            if let Some(Stmt::CtorCall { target, args }) = body.root.root_first() {
                let target = match target {
                    CtorTarget::Super => "super",
                    CtorTarget::This => "this",
                };
                let mut rendered = Vec::with_capacity(args.len());
                for arg in args {
                    let text = expr_text(
                        arg,
                        &body.types,
                        Some(&body.vars),
                        None,
                        class,
                        table,
                        &TypeRef::void(),
                        PREC_TERNARY,
                        &mut Vec::new(),
                        None,
                    )
                    .map_err(|error| {
                        DiagError::new(
                            Stage::Emit,
                            DiagCode::CtorUnrepresentable,
                            format!(
                                "constructor of {} could not print its head: {}",
                                class.name.source_name(),
                                error.message
                            ),
                        )
                    })?;
                    rendered.push(text);
                }
                lines.push(format!("{pad}    {target}({});", rendered.join(", ")));
            }
        }
    }
    lines.push(format!(
        "{pad}    throw new UnsupportedOperationException(\"kurisu: {}\");",
        code.as_str()
    ));
    Ok(lines)
}

#[allow(clippy::too_many_arguments)]
fn render_body_stmts(
    body: &Body,
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
    out: &mut Vec<String>,
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
    captures: Option<&CaptureMap<'_>>,
    class_params: &[signature::TypeParam],
) -> Result<(), DiagError> {
    match &body.root {
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                render_stmt(
                    stmt,
                    body,
                    class,
                    table,
                    indent,
                    None,
                    out,
                    diags,
                    method_index,
                    captures,
                    class_params,
                )?;
            }
            Ok(())
        }
        stmt => render_stmt(
            stmt,
            body,
            class,
            table,
            indent,
            None,
            out,
            diags,
            method_index,
            captures,
            class_params,
        ),
    }
}

/// The printed declaration type of a local. LVTT is declaration-site
/// evidence and may name a type variable (`TT;`); validate it against the
/// class signature's erasure, not against an empty parameter list.
fn render_local_type(
    body: &Body,
    table: &NameTable,
    ty: crate::ir::table::TypeVarId,
    class_params: &[signature::TypeParam],
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
    name: &str,
) -> Result<String, DiagError> {
    let resolved = body.types.resolved(ty);
    let mut rendered = table.checked_type_name(&resolved)?;
    if let Some(raw) = body.types.get(ty).and_then(|var| var.signature.as_ref()) {
        match signature::parse_field(raw.as_str()) {
            Ok(sig) if signature::validate_field(&sig, &resolved, class_params) => {
                rendered = signature::render_type(&sig, &class_spelling(table));
            }
            Ok(_) => diags.push(
                DiagError::new(
                    Stage::Emit,
                    DiagCode::Unrepresentable,
                    format!("local signature of {name} does not match its type; falling back"),
                )
                .for_optional_method(method_index),
            ),
            Err(message) => diags.push(
                DiagError::new(
                    Stage::Emit,
                    DiagCode::Unrepresentable,
                    format!("local signature of {name} is malformed ({message}); falling back"),
                )
                .for_optional_method(method_index),
            ),
        }
    }
    Ok(rendered)
}

#[allow(clippy::too_many_arguments)]
fn render_stmt(
    stmt: &Stmt,
    body: &Body,
    class: &ClassDecl,
    table: &NameTable,
    indent: usize,
    blank_static_finals: Option<&BTreeSet<&str>>,
    out: &mut Vec<String>,
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
    captures: Option<&CaptureMap<'_>>,
    class_params: &[signature::TypeParam],
) -> Result<(), DiagError> {
    let pad = "    ".repeat(indent);
    // A `<clinit>` ends with the JVM's `return`, which has no statement form
    // inside `static {}`. `render_static_init` skips a top-level one, but
    // structure folds the terminal return into a branch when the method's last
    // block is a merge point, so skip it wherever it lands. It is always the
    // method's terminal instruction, so no statement can follow it in the same
    // scope (ADR 0029 §1: the block keeps statement order, minus `return`).
    if blank_static_finals.is_some() && matches!(stmt, Stmt::Return(None)) {
        return Ok(());
    }
    match stmt {
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                render_stmt(
                    stmt,
                    body,
                    class,
                    table,
                    indent,
                    blank_static_finals,
                    out,
                    diags,
                    method_index,
                    captures,
                    class_params,
                )?;
            }
            Ok(())
        }
        Stmt::VarDecl { local, ty, init } => {
            let name = local_name(body, *local)?;
            let rendered =
                render_local_type(body, table, *ty, class_params, diags, method_index, &name)?;
            let mut line = format!("{pad}{rendered} {name}");
            if let Some(init) = init {
                line.push_str(" = ");
                let init = expr_text(
                    init,
                    &body.types,
                    Some(&body.vars),
                    captures,
                    class,
                    table,
                    &body.types.resolved(*ty),
                    PREC_TERNARY,
                    diags,
                    method_index,
                )?;
                line.push_str(&init_expr(&init, &pad));
            }
            line.push(';');
            out.push(line);
            Ok(())
        }
        Stmt::Assign { target, op, value } => {
            let target = lvalue_text(
                target,
                body,
                class,
                table,
                blank_static_finals,
                diags,
                method_index,
                captures,
            )?;
            let value = expr_text(
                value,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &body.types.resolved(value.ty),
                PREC_TERNARY,
                diags,
                method_index,
            )?;
            let value = init_expr(&value, &pad);
            out.push(format!("{pad}{};", assign_text(&target, *op, &value)));
            Ok(())
        }
        Stmt::CtorCall { target, args } => {
            let name = match target {
                CtorTarget::Super => "super",
                CtorTarget::This => "this",
            };
            let args = args
                .iter()
                .map(|arg| {
                    expr_text(
                        arg,
                        &body.types,
                        Some(&body.vars),
                        captures,
                        class,
                        table,
                        &TypeRef::void(),
                        PREC_TERNARY,
                        diags,
                        method_index,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            out.push(format!("{pad}{name}({});", args.join(", ")));
            Ok(())
        }
        Stmt::Expr(expr) => {
            let value = expr_text(
                expr,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &TypeRef::void(),
                PREC_TERNARY,
                diags,
                method_index,
            )?;
            out.push(format!("{pad}{};", init_expr(&value, &pad)));
            Ok(())
        }
        Stmt::If { cond, then_, else_ } => {
            let cond = expr_text(
                cond,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &TypeRef::boolean(),
                PREC_TERNARY,
                diags,
                method_index,
            )?;
            out.push(format!("{pad}if ({cond}) {{"));
            render_stmt(
                then_,
                body,
                class,
                table,
                indent + 1,
                blank_static_finals,
                out,
                diags,
                method_index,
                captures,
                class_params,
            )?;
            if let Some(else_) = else_ {
                out.push(format!("{pad}}} else {{"));
                render_stmt(
                    else_,
                    body,
                    class,
                    table,
                    indent + 1,
                    blank_static_finals,
                    out,
                    diags,
                    method_index,
                    captures,
                    class_params,
                )?;
            }
            out.push(format!("{pad}}}"));
            Ok(())
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            let selector = expr_text(
                selector,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &body.types.resolved(selector.ty),
                PREC_TERNARY,
                diags,
                method_index,
            )?;
            out.push(format!("{pad}switch ({selector}) {{"));
            for case in cases {
                if case.is_default {
                    out.push(format!("{pad}    default:"));
                }
                for key in &case.keys {
                    out.push(format!("{pad}    case {}:", key.source_text()));
                }
                for stmt in &case.body {
                    render_stmt(
                        stmt,
                        body,
                        class,
                        table,
                        indent + 2,
                        blank_static_finals,
                        out,
                        diags,
                        method_index,
                        captures,
                        class_params,
                    )?;
                }
                if !case.falls_through && stmt_list_completes(&case.body) {
                    out.push(format!("{pad}        break;"));
                }
            }
            if let Some(default) = default {
                out.push(format!("{pad}    default:"));
                render_stmt(
                    default,
                    body,
                    class,
                    table,
                    indent + 2,
                    blank_static_finals,
                    out,
                    diags,
                    method_index,
                    captures,
                    class_params,
                )?;
            }
            out.push(format!("{pad}}}"));
            Ok(())
        }
        Stmt::While {
            cond,
            body: loop_body,
        } => {
            let cond = expr_text(
                cond,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &TypeRef::boolean(),
                PREC_TERNARY,
                diags,
                method_index,
            )?;
            out.push(format!("{pad}while ({cond}) {{"));
            render_stmt(
                loop_body,
                body,
                class,
                table,
                indent + 1,
                blank_static_finals,
                out,
                diags,
                method_index,
                captures,
                class_params,
            )?;
            out.push(format!("{pad}}}"));
            Ok(())
        }
        Stmt::DoWhile {
            body: loop_body,
            cond,
        } => {
            out.push(format!("{pad}do {{"));
            render_stmt(
                loop_body,
                body,
                class,
                table,
                indent + 1,
                blank_static_finals,
                out,
                diags,
                method_index,
                captures,
                class_params,
            )?;
            let cond = expr_text(
                cond,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &TypeRef::boolean(),
                PREC_TERNARY,
                diags,
                method_index,
            )?;
            out.push(format!("{pad}}} while ({cond});"));
            Ok(())
        }
        Stmt::For {
            init,
            cond,
            update,
            body: loop_body,
        } => {
            let init = for_init_text(
                init,
                body,
                class,
                table,
                blank_static_finals,
                diags,
                method_index,
                captures,
            )?;
            let cond = match cond {
                Some(cond) => expr_text(
                    cond,
                    &body.types,
                    Some(&body.vars),
                    captures,
                    class,
                    table,
                    &TypeRef::boolean(),
                    PREC_TERNARY,
                    diags,
                    method_index,
                )?,
                None => String::new(),
            };
            let update = for_update_text(
                update,
                body,
                class,
                table,
                blank_static_finals,
                diags,
                method_index,
                captures,
            )?;
            out.push(format!("{pad}for ({init}; {cond}; {update}) {{"));
            render_stmt(
                loop_body,
                body,
                class,
                table,
                indent + 1,
                blank_static_finals,
                out,
                diags,
                method_index,
                captures,
                class_params,
            )?;
            out.push(format!("{pad}}}"));
            Ok(())
        }
        Stmt::ForEach {
            local,
            ty,
            iterable,
            body: loop_body,
        } => {
            let name = local_name(body, *local)?;
            let iterable = expr_text(
                iterable,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &body.types.resolved(iterable.ty),
                PREC_TERNARY,
                diags,
                method_index,
            )?;
            let element_ty =
                render_local_type(body, table, *ty, class_params, diags, method_index, &name)?;
            out.push(format!("{pad}for ({element_ty} {name} : {iterable}) {{"));
            render_stmt(
                loop_body,
                body,
                class,
                table,
                indent + 1,
                blank_static_finals,
                out,
                diags,
                method_index,
                captures,
                class_params,
            )?;
            out.push(format!("{pad}}}"));
            Ok(())
        }
        Stmt::Labeled {
            label,
            body: labeled,
        } => {
            let is_loop = matches!(
                &**labeled,
                Stmt::While { .. } | Stmt::DoWhile { .. } | Stmt::For { .. } | Stmt::ForEach { .. }
            );
            if is_loop {
                let start = out.len();
                render_stmt(
                    labeled,
                    body,
                    class,
                    table,
                    indent,
                    blank_static_finals,
                    out,
                    diags,
                    method_index,
                    captures,
                    class_params,
                )?;
                if let Some(line) = out.get_mut(start) {
                    let rest = line.trim_start_matches(&pad);
                    *line = format!("{pad}{}: {rest}", label_name(*label));
                }
            } else {
                out.push(format!("{pad}{}: {{", label_name(*label)));
                render_stmt(
                    labeled,
                    body,
                    class,
                    table,
                    indent + 1,
                    blank_static_finals,
                    out,
                    diags,
                    method_index,
                    captures,
                    class_params,
                )?;
                out.push(format!("{pad}}}"));
            }
            Ok(())
        }
        Stmt::Break(label) => {
            out.push(match label {
                Some(label) => format!("{pad}break {};", label_name(*label)),
                None => format!("{pad}break;"),
            });
            Ok(())
        }
        Stmt::Continue(label) => {
            out.push(match label {
                Some(label) => format!("{pad}continue {};", label_name(*label)),
                None => format!("{pad}continue;"),
            });
            Ok(())
        }
        Stmt::Try {
            resources,
            body: try_body,
            catches,
            finally_,
        } => {
            let mut header = String::new();
            if !resources.is_empty() {
                let mut declared = Vec::with_capacity(resources.len());
                for resource in resources {
                    let name = local_name(body, resource.local)?;
                    let init = expr_text(
                        &resource.init,
                        &body.types,
                        Some(&body.vars),
                        captures,
                        class,
                        table,
                        &body.types.resolved(resource.ty),
                        PREC_TERNARY,
                        diags,
                        method_index,
                    )?;
                    declared.push(format!(
                        "{} {name} = {init}",
                        table.checked_type_name(&body.types.resolved(resource.ty))?
                    ));
                }
                header = format!(" ({})", declared.join("; "));
            }
            out.push(format!("{pad}try{header} {{"));
            render_stmt(
                try_body,
                body,
                class,
                table,
                indent + 1,
                blank_static_finals,
                out,
                diags,
                method_index,
                captures,
                class_params,
            )?;
            for clause in catches {
                let name = local_name(body, clause.param)?;
                let kinds = match &clause.kinds {
                    crate::ir::region::CatchKinds::Any => "Throwable".to_string(),
                    crate::ir::region::CatchKinds::Types(types) => types
                        .iter()
                        .map(|class| table.class_name(class))
                        .collect::<Vec<_>>()
                        .join(" | "),
                };
                out.push(format!("{pad}}} catch ({kinds} {name}) {{"));
                render_stmt(
                    &clause.body,
                    body,
                    class,
                    table,
                    indent + 1,
                    blank_static_finals,
                    out,
                    diags,
                    method_index,
                    captures,
                    class_params,
                )?;
            }
            if let Some(finally_) = finally_ {
                out.push(format!("{pad}}} finally {{"));
                render_stmt(
                    finally_,
                    body,
                    class,
                    table,
                    indent + 1,
                    blank_static_finals,
                    out,
                    diags,
                    method_index,
                    captures,
                    class_params,
                )?;
            }
            out.push(format!("{pad}}}"));
            Ok(())
        }
        Stmt::Synchronized {
            lock,
            body: sync_body,
        } => {
            let lock = expr_text(
                lock,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &body.types.resolved(lock.ty),
                PREC_TERNARY,
                diags,
                method_index,
            )?;
            out.push(format!("{pad}synchronized ({lock}) {{"));
            render_stmt(
                sync_body,
                body,
                class,
                table,
                indent + 1,
                blank_static_finals,
                out,
                diags,
                method_index,
                captures,
                class_params,
            )?;
            out.push(format!("{pad}}}"));
            Ok(())
        }
        Stmt::MonitorEnter(_) | Stmt::MonitorExit(_) => Err(DiagError::new(
            Stage::Emit,
            DiagCode::SyncUnpaired,
            "monitor operation was not paired into synchronized",
        )),
        Stmt::Return(value) => {
            match value {
                Some(value) => {
                    let text = expr_text(
                        value,
                        &body.types,
                        Some(&body.vars),
                        captures,
                        class,
                        table,
                        &TypeRef::void(),
                        PREC_TERNARY,
                        diags,
                        method_index,
                    )?;
                    out.push(format!("{pad}return {};", init_expr(&text, &pad)));
                }
                None => out.push(format!("{pad}return;")),
            }
            Ok(())
        }
        Stmt::Throw(value) => {
            let text = expr_text(
                value,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &TypeRef::void(),
                PREC_TERNARY,
                diags,
                method_index,
            )?;
            out.push(format!("{pad}throw {};", init_expr(&text, &pad)));
            Ok(())
        }
        Stmt::Assert { cond, detail } => {
            let cond = expr_text(
                cond,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &TypeRef::boolean(),
                PREC_TERNARY,
                diags,
                method_index,
            )?;
            let cond = init_expr(&cond, &pad);
            match detail {
                Some(detail) => {
                    let expected = body.types.resolved(detail.ty);
                    let detail = expr_text(
                        detail,
                        &body.types,
                        Some(&body.vars),
                        captures,
                        class,
                        table,
                        &expected,
                        PREC_TERNARY,
                        diags,
                        method_index,
                    )?;
                    let detail = init_expr(&detail, &pad);
                    out.push(format!("{pad}assert {cond} : {detail};"));
                }
                None => out.push(format!("{pad}assert {cond};")),
            }
            Ok(())
        }
        Stmt::LocalClass(class) => {
            let map = class_capture_map(class);
            render_class(class, table, indent, out, diags, Some(&map))
        }
        Stmt::Empty => Ok(()),
    }
}

fn class_capture_map(class: &ClassDecl) -> CaptureMap<'_> {
    let mut indexed = BTreeMap::new();
    for (index, binding) in class.captures.iter().enumerate() {
        indexed.insert(
            u32::try_from(index).unwrap_or(u32::MAX),
            Capture {
                expr: &binding.source,
                types: binding.types.as_ref(),
                vars: Some(binding.vars.as_ref()),
            },
        );
    }
    CaptureMap {
        map: BTreeMap::new(),
        anon: None,
        indexed,
    }
}

/// Whether a statement list can complete normally (JLS 14.21). Used to keep
/// the `break;` that a non-falling `SwitchCase` needs off an unreachable
/// position after `return`/`throw`/`break`/`continue`.
fn stmt_list_completes(stmts: &[Stmt]) -> bool {
    stmts.last().is_none_or(stmt_completes)
}

fn stmt_completes(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Seq(stmts) => stmt_list_completes(stmts),
        Stmt::If {
            then_,
            else_: Some(else_),
            ..
        } => stmt_completes(then_) || stmt_completes(else_),
        // JLS 14.21: with a `finally`, completion needs the `finally` to
        // complete and the body or some clause to complete (an uncaught try
        // body with no clauses cannot complete normally, but a finally that
        // returns swallows that).
        Stmt::Synchronized { body, .. } => stmt_completes(body),
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => match finally_ {
            Some(finally_) => {
                stmt_completes(finally_)
                    && (catches.is_empty()
                        || stmt_completes(body)
                        || catches.iter().any(|clause| stmt_completes(&clause.body)))
            }
            None => {
                stmt_completes(body) || catches.iter().any(|clause| stmt_completes(&clause.body))
            }
        },
        Stmt::Switch { cases, default, .. } => switch_completes(cases, default.as_deref()),
        Stmt::Return(_) | Stmt::Throw(_) | Stmt::Break(_) | Stmt::Continue(_) => false,
        _ => true,
    }
}

/// JLS 14.21 for a rendered `switch`: without a `default` it can be skipped;
/// with one it completes normally only when some label path reaches the end
/// of the switch or an exiting `break`. A non-falling case whose body
/// completes normally gets a `break;` from the renderer, so it exits too.
fn switch_completes(cases: &[crate::ir::body::SwitchCase], default: Option<&Stmt>) -> bool {
    let has_default = default.is_some() || cases.iter().any(|case| case.is_default);
    if !has_default {
        return true;
    }
    let default_exits = default.is_some_and(stmt_exits_switch_normally);
    let mut any = default_exits;
    let mut next = default_exits;
    for (index, case) in cases.iter().enumerate().rev() {
        let exits = if case.falls_through {
            if index + 1 == cases.len() {
                default.is_none_or(|_| default_exits)
            } else {
                next
            }
        } else {
            case.body.last().is_none_or(stmt_exits_switch_normally)
                || case.body.iter().any(stmt_has_switch_break)
        };
        any |= exits;
        next = exits;
    }
    any
}

/// The statement ends by leaving the switch: either it completes normally
/// (the renderer appends a `break;` when the case does not fall through) or
/// an explicit `break` inside it exits this switch.
fn stmt_exits_switch_normally(stmt: &Stmt) -> bool {
    stmt_completes(stmt) || stmt_has_switch_break(stmt)
}

/// A `break` in `stmt` that targets the enclosing switch. Breaks caught by a
/// nested loop or switch are not counted; labeled breaks are left out.
fn stmt_has_switch_break(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Break(None) => true,
        Stmt::Break(Some(_)) => false,
        Stmt::Seq(stmts) => stmts.iter().any(stmt_has_switch_break),
        Stmt::If { then_, else_, .. } => {
            stmt_has_switch_break(then_) || else_.as_deref().is_some_and(stmt_has_switch_break)
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            stmt_has_switch_break(body)
                || catches
                    .iter()
                    .any(|clause| stmt_has_switch_break(&clause.body))
                || finally_.as_deref().is_some_and(stmt_has_switch_break)
        }
        Stmt::Synchronized { body, .. } | Stmt::Labeled { body, .. } => stmt_has_switch_break(body),
        // A break inside a nested loop/switch/local class targets that
        // construct (or another method), not this switch.
        _ => false,
    }
}

fn label_name(label: crate::ir::region::LabelId) -> String {
    format!("L{}", label.0)
}

fn array_base_rank(ty: &TypeRef) -> (&TypeRef, u8) {
    let mut base = ty;
    let mut rank = 0u8;
    while let TypeRef::Array(inner, dimensions) = base {
        rank = rank.saturating_add(*dimensions);
        base = inner;
    }
    (base, rank)
}

fn assign_text(target: &str, op: Option<BinOpKind>, value: &str) -> String {
    let Some(op) = op else {
        return format!("{target} = {value}");
    };
    if matches!(value, "1" | "1L") {
        match op {
            BinOpKind::Add => return format!("{target}++"),
            BinOpKind::Sub => return format!("{target}--"),
            _ => {}
        }
    }
    format!("{target} {}= {value}", op.symbol())
}

#[allow(clippy::too_many_arguments)]
fn for_init_text(
    init: &[Stmt],
    body: &Body,
    class: &ClassDecl,
    table: &NameTable,
    blank_static_finals: Option<&BTreeSet<&str>>,
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
    captures: Option<&CaptureMap<'_>>,
) -> Result<String, DiagError> {
    if init.is_empty() {
        return Ok(String::new());
    }
    let declarations = init
        .iter()
        .filter(|stmt| matches!(stmt, Stmt::VarDecl { .. }))
        .count();
    if declarations == init.len() {
        // One `LocalVariableDeclaration` (JLS 8 §14.4): a single type followed
        // by the declarator list, so the type is printed exactly once. Two
        // different types have no source form and must not be merged.
        let ty = match init.first() {
            Some(Stmt::VarDecl { ty, .. }) => body.types.resolved(*ty),
            _ => TypeRef::Unknown,
        };
        let uniform = init.iter().all(|stmt| {
            matches!(stmt, Stmt::VarDecl { ty: other, .. } if body.types.resolved(*other) == ty)
        });
        if !uniform {
            return Err(for_clause_error(
                "for initializer declares more than one type",
            ));
        }
        let mut text = table.checked_type_name(&ty)?;
        let declarators = init
            .iter()
            .map(|stmt| {
                for_declarator_text(stmt, body, class, table, diags, method_index, captures)
            })
            .collect::<Result<Vec<_>, _>>()?;
        text.push(' ');
        text.push_str(&declarators.join(", "));
        return Ok(text);
    }
    if declarations == 0 {
        let clauses = init
            .iter()
            .map(|stmt| {
                for_expr_clause_text(
                    stmt,
                    body,
                    class,
                    table,
                    blank_static_finals,
                    diags,
                    method_index,
                    captures,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(clauses.join(", "));
    }
    Err(for_clause_error(
        "for initializer mixes declarations and expressions",
    ))
}

#[allow(clippy::too_many_arguments)]
fn for_update_text(
    update: &[Stmt],
    body: &Body,
    class: &ClassDecl,
    table: &NameTable,
    blank_static_finals: Option<&BTreeSet<&str>>,
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
    captures: Option<&CaptureMap<'_>>,
) -> Result<String, DiagError> {
    let clauses = update
        .iter()
        .map(|stmt| {
            for_expr_clause_text(
                stmt,
                body,
                class,
                table,
                blank_static_finals,
                diags,
                method_index,
                captures,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(clauses.join(", "))
}

fn for_clause_error(message: &str) -> DiagError {
    DiagError::new(Stage::Emit, DiagCode::Unrepresentable, message)
}

/// One declarator of a `for` header: `name` or `name = init`.
#[allow(clippy::too_many_arguments)]
fn for_declarator_text(
    stmt: &Stmt,
    body: &Body,
    class: &ClassDecl,
    table: &NameTable,
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
    captures: Option<&CaptureMap<'_>>,
) -> Result<String, DiagError> {
    let Stmt::VarDecl { local, ty, init } = stmt else {
        return Err(for_clause_error("not a declarator"));
    };
    let name = local_name(body, *local)?;
    let Some(init) = init else {
        return Ok(name);
    };
    let value = expr_text(
        init,
        &body.types,
        Some(&body.vars),
        captures,
        class,
        table,
        &body.types.resolved(*ty),
        PREC_TERNARY,
        diags,
        method_index,
    )?;
    Ok(format!("{name} = {value}"))
}

/// One entry of a `ForInit`/`ForUpdate` expression list.
#[allow(clippy::too_many_arguments)]
fn for_expr_clause_text(
    stmt: &Stmt,
    body: &Body,
    class: &ClassDecl,
    table: &NameTable,
    blank_static_finals: Option<&BTreeSet<&str>>,
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
    captures: Option<&CaptureMap<'_>>,
) -> Result<String, DiagError> {
    match stmt {
        Stmt::VarDecl { .. } => Err(for_clause_error(
            "declaration cannot be rendered in an expression list",
        )),
        Stmt::Assign { target, op, value } => {
            let target = lvalue_text(
                target,
                body,
                class,
                table,
                blank_static_finals,
                diags,
                method_index,
                captures,
            )?;
            let value = expr_text(
                value,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &body.types.resolved(value.ty),
                PREC_TERNARY,
                diags,
                method_index,
            )?;
            Ok(assign_text(&target, *op, &value))
        }
        Stmt::Expr(expr) => expr_text(
            expr,
            &body.types,
            Some(&body.vars),
            captures,
            class,
            table,
            &TypeRef::void(),
            PREC_TERNARY,
            diags,
            method_index,
        ),
        _ => Err(for_clause_error(
            "statement cannot be rendered in a for clause",
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn lvalue_text(
    target: &LValue,
    body: &Body,
    class: &ClassDecl,
    table: &NameTable,
    blank_static_finals: Option<&BTreeSet<&str>>,
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
    captures: Option<&CaptureMap<'_>>,
) -> Result<String, DiagError> {
    match target {
        LValue::Local(local) => local_name(body, *local),
        LValue::Field {
            target,
            owner,
            name,
            is_static,
            ..
        } => {
            if *is_static {
                if table.is_root(owner)
                    && blank_static_finals.is_some_and(|blank| blank.contains(&&**name))
                {
                    return Ok(name.to_string());
                }
                return Ok(format!("{}.{}", table.class_name(owner), name));
            }
            let target = target
                .as_ref()
                .ok_or_else(|| internal("instance field write without a target"))?;
            let target = expr_text(
                target,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &body.types.resolved(target.ty),
                PREC_POSTFIX,
                diags,
                method_index,
            )?;
            Ok(format!("{target}.{name}"))
        }
        LValue::Array { array, index } => {
            let array = expr_text(
                array,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &body.types.resolved(array.ty),
                array_operand_precedence(array),
                diags,
                method_index,
            )?;
            let index = expr_text(
                index,
                &body.types,
                Some(&body.vars),
                captures,
                class,
                table,
                &body.types.resolved(index.ty),
                PREC_TERNARY,
                diags,
                method_index,
            )?;
            Ok(format!("{array}[{index}]"))
        }
    }
}

/// Indent continuation lines of a possibly multi-line expression (block
/// lambdas) to the statement's pad.
fn init_expr(text: &str, pad: &str) -> String {
    if text.contains('\n') {
        text.replace('\n', &format!("\n{pad}"))
    } else {
        text.to_string()
    }
}

fn local_name(body: &Body, local: LocalId) -> Result<String, DiagError> {
    body.vars
        .get(local)
        .and_then(|info| info.name.as_ref())
        .map(|name| name.to_string())
        .ok_or_else(|| {
            DiagError::new(
                Stage::Emit,
                DiagCode::EmitFailed,
                format!("local x{}.{} has no name", local.slot, local.version),
            )
        })
}

const PREC_TERNARY: u8 = 2;
const PREC_LOR: u8 = 3;
const PREC_LAND: u8 = 4;
const PREC_BOR: u8 = 5;
const PREC_BXOR: u8 = 6;
const PREC_BAND: u8 = 7;
const PREC_EQ: u8 = 8;
const PREC_REL: u8 = 9;
const PREC_SHIFT: u8 = 10;
const PREC_ADD: u8 = 11;
const PREC_MUL: u8 = 12;
const PREC_UNARY: u8 = 14;
const PREC_POSTFIX: u8 = 15;
const PREC_ATOM: u8 = 16;

/// The minimum precedence of an array-access operand.
///
/// `new T[n]` is an array creation, not a primary: JLS 8 §15.10.1 puts `Dims`
/// before the trailing brackets, so `new byte[1][]` followed by `[0]` would read
/// `new byte[1][][0]` and be rejected. `(new byte[1][])[0]` is the legal form.
/// `new T[]{...}[i]` (`ArrayInit`) and `new int[3].length` are primaries and
/// stay unparenthesized (ADR 0031 decision two).
fn array_operand_precedence(array: &Expr) -> u8 {
    if matches!(array.kind, ExprKind::NewArray { .. }) {
        PREC_ATOM
    } else {
        PREC_POSTFIX
    }
}

/// The enclosing class at `level` (0 = top-level) of a member-nested binary
/// name. `nest` only emits `OuterThis` for member classes, whose binary names
/// encode the host chain with `$`.
fn enclosing_class(current: &ClassRef, level: u32) -> ClassRef {
    let name = current.as_str();
    let (package, simple) = match name.rfind('/') {
        Some(index) => (&name[..=index], &name[index + 1..]),
        None => ("", name),
    };
    let mut segments = simple.split('$');
    let mut out = String::from(package);
    if let Some(first) = segments.next() {
        out.push_str(first);
    }
    for _ in 0..level {
        match segments.next() {
            Some(segment) => {
                out.push('$');
                out.push_str(segment);
            }
            None => break,
        }
    }
    ClassRef::new(out)
}

/// Whether `expr` denotes the instance of an enum constant body, whose member
/// accesses are written unqualified. A `checkcast` to the body type and a
/// capture bound to the body instance both still denote that instance.
fn receiver_is_constant_body(
    expr: &Expr,
    class: &ClassDecl,
    table: &NameTable,
    captures: Option<&CaptureMap<'_>>,
) -> bool {
    match &expr.kind {
        ExprKind::OuterThis { level } => {
            table.is_constant_body(&enclosing_class(&class.name, *level))
        }
        ExprKind::Cast {
            value,
            to: TypeRef::Class(cast_to),
        } => {
            table.is_constant_body(cast_to)
                && receiver_is_constant_body(value, class, table, captures)
        }
        ExprKind::Cast { value, .. } => receiver_is_constant_body(value, class, table, captures),
        ExprKind::Capture { index } => captures
            .and_then(|map| map.capture(*index))
            .is_some_and(|capture| receiver_is_constant_body(capture.expr, class, table, captures)),
        _ => false,
    }
}

/// One captured lambda value: the expression lives in the enclosing body's
/// type and variable space, the nested body stays self-contained.
#[derive(Clone, Copy)]
struct Capture<'a> {
    expr: &'a Expr,
    types: &'a TypeTable,
    vars: Option<&'a VarTable>,
}

impl Capture<'_> {
    /// Capture expressions are a `Local` or a `Const` (ADR 0008 §4): every
    /// non-trivial value is materialized at the creation point.
    fn is_enclosing_this(&self) -> bool {
        let ExprKind::Local(local) = &self.expr.kind else {
            return false;
        };
        match self.vars {
            Some(vars) => vars.get(*local).is_some_and(|info| info.is_this),
            None => local.slot == 0 && local.version == 0,
        }
    }
}

/// Captured locals of one nested body, plus the tier 2 anonymous-class
/// context. `anon` is inherited by nested lambdas: inside an anonymous class
/// an unqualified `this`/`super` names the anonymous instance, so the captured
/// enclosing instance prints as `Outer.this` (and a super call as
/// `Outer.super.m()`), ADR 0008 §6.
struct CaptureMap<'a> {
    map: BTreeMap<LocalId, Capture<'a>>,
    anon: Option<String>,
    /// Local/anonymous class captures, keyed by `ExprKind::Capture.index`.
    indexed: BTreeMap<u32, Capture<'a>>,
}

impl<'a> CaptureMap<'a> {
    fn get(&self, local: LocalId) -> Option<&Capture<'a>> {
        self.map.get(&local)
    }

    fn capture(&self, index: u32) -> Option<&Capture<'a>> {
        self.indexed.get(&index)
    }

    fn anon_class(&self) -> Option<&str> {
        self.anon.as_deref()
    }
}

#[allow(clippy::too_many_arguments)]
fn expr_text(
    expr: &Expr,
    types: &TypeTable,
    vars: Option<&VarTable>,
    captures: Option<&CaptureMap<'_>>,
    class: &ClassDecl,
    table: &NameTable,
    expected: &TypeRef,
    min_precedence: u8,
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
) -> Result<String, DiagError> {
    if matches!(expected, TypeRef::Primitive(crate::model::Primitive::Char)) {
        if let ExprKind::Const(Constant::Int(value)) = &expr.kind {
            if (0..=0xffff).contains(value) {
                let text = char::from_u32(*value as u32)
                    .and_then(|value| format_constant(&Constant::Char(value)))
                    .unwrap_or_else(|| format!("'\\u{value:04x}'"));
                return Ok(text);
            }
        }
    }
    let (text, precedence) = expr_text_inner(
        expr,
        types,
        vars,
        captures,
        class,
        table,
        diags,
        method_index,
    )?;
    if precedence < min_precedence {
        Ok(format!("({text})"))
    } else {
        Ok(text)
    }
}

#[allow(clippy::too_many_arguments)]
fn expr_text_inner(
    expr: &Expr,
    types: &TypeTable,
    vars: Option<&VarTable>,
    captures: Option<&CaptureMap<'_>>,
    class: &ClassDecl,
    table: &NameTable,
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
) -> Result<(String, u8), DiagError> {
    let child = |expr: &Expr, min: u8, diags: &mut Vec<DiagError>| -> Result<String, DiagError> {
        expr_text(
            expr,
            types,
            vars,
            captures,
            class,
            table,
            &types.resolved(expr.ty),
            min,
            diags,
            method_index,
        )
    };
    match &expr.kind {
        ExprKind::Const(Constant::Class(ty)) => {
            // ADR 0033 §3: a class literal is a *source type name*, so it goes
            // through the name table, not through the constant-pool literal
            // (`Constant::java_literal` keeps the dotted dump spelling).
            let text = table.checked_type_name(ty)?;
            Ok((format!("{text}.class"), PREC_ATOM))
        }
        ExprKind::Const(constant) => {
            let text = format_constant(constant).ok_or_else(|| {
                DiagError::new(
                    Stage::Emit,
                    DiagCode::Unrepresentable,
                    "constant cannot be rendered in source",
                )
            })?;
            Ok((text, PREC_ATOM))
        }
        ExprKind::Local(local) => {
            if let Some(capture) = captures.and_then(|map| map.get(*local)) {
                if let Some(anon) = captures.and_then(|map| map.anon_class()) {
                    if capture.is_enclosing_this() {
                        return Ok((format!("{anon}.this"), PREC_POSTFIX));
                    }
                }
                return expr_text_inner(
                    capture.expr,
                    capture.types,
                    capture.vars,
                    None,
                    class,
                    table,
                    diags,
                    method_index,
                );
            }
            if let Some(name) = vars
                .and_then(|vars| vars.get(*local))
                .and_then(|info| info.name.as_ref())
            {
                return Ok((name.to_string(), PREC_ATOM));
            }
            // A recovered field initializer carries no `VarTable`; its only
            // legal local is `this` (slot 0, version 0).
            if vars.is_none() && local.slot == 0 && local.version == 0 {
                return Ok(("this".to_string(), PREC_ATOM));
            }
            Err(DiagError::new(
                Stage::Emit,
                DiagCode::EmitFailed,
                format!("local x{}.{} has no name", local.slot, local.version),
            ))
        }
        ExprKind::OuterThis { level } => {
            let target = enclosing_class(&class.name, *level);
            if table.is_constant_body(&target) {
                // The enclosing instance is a constant body, which has no
                // source name: a bare `this` would name the anonymous instance
                // instead (ADR 0021 §7).
                return Err(DiagError::new(
                    Stage::Emit,
                    DiagCode::Unrepresentable,
                    format!(
                        "the enclosing instance of an enum constant body has no source name ({} level {level})",
                        class.name.as_str()
                    ),
                )
                .for_optional_method(method_index));
            }
            Ok((format!("{}.this", table.class_name(&target)), PREC_POSTFIX))
        }
        ExprKind::FieldGet {
            target,
            owner,
            name,
            is_static,
            ..
        } => {
            if *is_static {
                Ok((
                    format!("{}.{}", table.class_name(owner), name),
                    PREC_POSTFIX,
                ))
            } else {
                let target = target
                    .as_ref()
                    .ok_or_else(|| internal("instance field read without a target"))?;
                // A constant body's instance is referenced implicitly from a
                // nested class: `helper` resolves to the enclosing body instance
                // (ADR 0021 §7).
                if receiver_is_constant_body(target, class, table, captures) {
                    return Ok((name.to_string(), PREC_ATOM));
                }
                let text = child(target, PREC_POSTFIX, diags)?;
                Ok((format!("{text}.{name}"), PREC_POSTFIX))
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            let array = child(array, array_operand_precedence(array), diags)?;
            let index = child(index, PREC_TERNARY, diags)?;
            Ok((format!("{array}[{index}]"), PREC_POSTFIX))
        }
        ExprKind::Invoke {
            kind,
            owner,
            name,
            args,
            ..
        } => {
            if matches!(kind, crate::ir::InvokeKind::Dynamic { .. }) {
                return Err(DiagError::new(
                    Stage::Emit,
                    DiagCode::Unrepresentable,
                    "unresolved invokedynamic call site",
                ));
            }
            if *kind == crate::ir::InvokeKind::Special && &**name == "<init>" {
                if let Some(first) = args.first() {
                    if let ExprKind::New(class) = &first.kind {
                        let rest = args[1..]
                            .iter()
                            .map(|arg| child(arg, PREC_TERNARY, diags))
                            .collect::<Result<Vec<_>, _>>()?;
                        return Ok((
                            format!("new {}({})", table.class_name(class), rest.join(", ")),
                            PREC_POSTFIX,
                        ));
                    }
                }
                return Err(DiagError::new(
                    Stage::Emit,
                    DiagCode::Unrepresentable,
                    "constructor invocation is not attached to a new expression",
                ));
            }
            if *kind == crate::ir::InvokeKind::Special && &**name != "<init>" {
                let rest = args[1..]
                    .iter()
                    .map(|arg| child(arg, PREC_TERNARY, diags))
                    .collect::<Result<Vec<_>, _>>()?;
                let this_receiver = receiver_is_own_this(args.first(), vars, captures);
                if owner == &class.name
                    || (!this_receiver && !receiver_is_captured_this(captures, args.first()))
                {
                    // `invokespecial` is also the bytecode for private method
                    // calls: on another instance of this class, on a sibling
                    // nested class, or through an inlined synthetic accessor.
                    // Those are ordinary receiver calls, not `super` calls
                    // (JLS 15.12.4.9).
                    let receiver = args
                        .first()
                        .ok_or_else(|| internal("instance invoke without a receiver"))?;
                    if receiver_is_constant_body(receiver, class, table, captures) {
                        return Ok((format!("{name}({})", rest.join(", ")), PREC_POSTFIX));
                    }
                    let receiver = child(receiver, PREC_POSTFIX, diags)?;
                    return Ok((
                        format!("{receiver}.{name}({})", rest.join(", ")),
                        PREC_POSTFIX,
                    ));
                }
                // A tier 2 body lives in an anonymous class, where `super`
                // is the SAM interface; qualify with the enclosing class.
                if let Some(anon) = captures.and_then(|map| map.anon_class()) {
                    if receiver_is_captured_this(captures, args.first()) {
                        return Ok((
                            format!("{anon}.super.{name}({})", rest.join(", ")),
                            PREC_POSTFIX,
                        ));
                    }
                }
                // A default method of a direct superinterface is invoked as
                // `Interface.super.m()`, not as a bare `super.m()`.
                if class.interfaces.iter().any(|interface| interface == owner) {
                    return Ok((
                        format!(
                            "{}.super.{name}({})",
                            table.class_name(owner),
                            rest.join(", ")
                        ),
                        PREC_POSTFIX,
                    ));
                }
                return Ok((format!("super.{name}({})", rest.join(", ")), PREC_POSTFIX));
            }
            if *kind == crate::ir::InvokeKind::Static {
                let args = args
                    .iter()
                    .map(|arg| child(arg, PREC_TERNARY, diags))
                    .collect::<Result<Vec<_>, _>>()?;
                return Ok((
                    format!("{}.{}({})", table.class_name(owner), name, args.join(", ")),
                    PREC_POSTFIX,
                ));
            }
            let receiver = args
                .first()
                .ok_or_else(|| internal("instance invoke without a receiver"))?;
            let rest = args[1..]
                .iter()
                .map(|arg| child(arg, PREC_TERNARY, diags))
                .collect::<Result<Vec<_>, _>>()?;
            if receiver_is_constant_body(receiver, class, table, captures) {
                return Ok((format!("{name}({})", rest.join(", ")), PREC_POSTFIX));
            }
            let receiver = child(receiver, PREC_POSTFIX, diags)?;
            Ok((
                format!("{receiver}.{name}({})", rest.join(", ")),
                PREC_POSTFIX,
            ))
        }
        ExprKind::New(class) => Ok((format!("new {}()", table.class_name(class)), PREC_POSTFIX)),
        ExprKind::NewArray { elem, dims } => {
            let (base, rank) = array_base_rank(elem);
            let mut text = format!("new {}", table.checked_type_name(base)?);
            for dim in dims {
                text.push('[');
                text.push_str(&child(dim, PREC_TERNARY, diags)?);
                text.push(']');
            }
            for _ in dims.len()..usize::from(rank) {
                text.push_str("[]");
            }
            Ok((text, PREC_POSTFIX))
        }
        ExprKind::ArrayInit { elem, values } => {
            let (base, _) = array_base_rank(elem);
            let values = values
                .iter()
                .map(|value| child(value, PREC_TERNARY, diags))
                .collect::<Result<Vec<_>, _>>()?;
            Ok((
                format!(
                    "new {}[] {{ {} }}",
                    table.checked_type_name(base)?,
                    values.join(", ")
                ),
                PREC_POSTFIX,
            ))
        }
        ExprKind::Cast { value, to } => {
            let value = child(value, PREC_UNARY, diags)?;
            Ok((
                format!("({}) {value}", table.checked_type_name(to)?),
                PREC_UNARY,
            ))
        }
        ExprKind::BinOp { op, lhs, rhs } => {
            let precedence = binop_precedence(*op);
            let lhs = child(lhs, precedence, diags)?;
            let rhs = child(rhs, precedence.saturating_add(1), diags)?;
            Ok((format!("{lhs} {} {rhs}", op.symbol()), precedence))
        }
        ExprKind::UnOp { op, value } => {
            let value = child(value, PREC_UNARY, diags)?;
            let symbol = match op {
                UnOpKind::Neg => "-",
                UnOpKind::Not => "!",
            };
            Ok((format!("{symbol}{value}"), PREC_UNARY))
        }
        ExprKind::InstanceOf { value, ty } => {
            let value = child(value, PREC_REL, diags)?;
            Ok((
                format!("{value} instanceof {}", table.checked_type_name(ty)?),
                PREC_REL,
            ))
        }
        ExprKind::Length(value) => {
            let value = child(value, PREC_POSTFIX, diags)?;
            Ok((format!("{value}.length"), PREC_POSTFIX))
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            let cond = child(cond, PREC_LOR, diags)?;
            let then_ = child(then_, PREC_TERNARY + 1, diags)?;
            let else_ = child(else_, PREC_TERNARY, diags)?;
            Ok((format!("{cond} ? {then_} : {else_}"), PREC_TERNARY))
        }
        ExprKind::Lambda {
            params,
            body,
            captures: values,
            anon,
        } => {
            let anon_context = captures.and_then(|map| map.anon_class());
            if let Some(anon) = anon {
                let target = types.resolved(expr.ty);
                render_anonymous_lambda(
                    params,
                    body,
                    values,
                    anon,
                    &target,
                    types,
                    vars,
                    class,
                    table,
                    diags,
                    method_index,
                )
            } else {
                render_lambda(
                    params,
                    body,
                    values,
                    anon_context,
                    types,
                    vars,
                    class,
                    table,
                    diags,
                    method_index,
                )
            }
        }
        ExprKind::MethodRef {
            form,
            owner,
            name,
            receiver,
            ..
        } => match form {
            MethodRefForm::Type => {
                Ok((format!("{}::{name}", table.class_name(owner)), PREC_POSTFIX))
            }
            MethodRefForm::Ctor => Ok((format!("{}::new", table.class_name(owner)), PREC_POSTFIX)),
            MethodRefForm::Bound => {
                let receiver = receiver
                    .as_ref()
                    .ok_or_else(|| internal("bound method reference without a receiver"))?;
                Ok((
                    format!("{}::{name}", child(receiver, PREC_POSTFIX, diags)?),
                    PREC_POSTFIX,
                ))
            }
            MethodRefForm::Super => match captures.and_then(|map| map.anon_class()) {
                Some(anon) => Ok((format!("{anon}.super::{name}"), PREC_POSTFIX)),
                None => Ok((format!("super::{name}"), PREC_POSTFIX)),
            },
        },
        ExprKind::Capture { index } => {
            let capture = captures
                .and_then(|map| map.capture(*index))
                .ok_or_else(|| {
                    DiagError::new(
                        Stage::Emit,
                        DiagCode::Unrepresentable,
                        "captured value has no enclosing binding",
                    )
                    .for_optional_method(method_index)
                })?;
            expr_text_inner(
                capture.expr,
                capture.types,
                capture.vars,
                None,
                class,
                table,
                diags,
                method_index,
            )
        }
        ExprKind::NewAnon {
            base,
            args,
            class: inner,
        } => {
            let args = args
                .iter()
                .map(|arg| child(arg, PREC_TERNARY, diags))
                .collect::<Result<Vec<_>, _>>()?;
            render_new_anon(base, &args, inner, table, diags, method_index)
        }
    }
}

fn render_new_anon(
    base: &ClassRef,
    args: &[String],
    class: &ClassDecl,
    table: &NameTable,
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
) -> Result<(String, u8), DiagError> {
    let captures = class_capture_map(class);
    let mut members: Vec<String> = Vec::new();
    for field in &class.fields {
        let (lines, field_diags) = render_field(field, class, table, 2, &[], Some(&captures))?;
        diags.extend(field_diags);
        members.extend(lines);
    }
    if let Some(initializer) = &class.initializer {
        let mut lines = Vec::new();
        render_body_stmts(
            initializer,
            class,
            table,
            2,
            &mut lines,
            diags,
            method_index,
            Some(&captures),
            &[],
        )?;
        members.push("        {".to_string());
        members.extend(lines);
        members.push("        }".to_string());
    }
    for method in &class.methods {
        let (lines, method_diags) = render_method(method, class, table, 2, &[], Some(&captures))?;
        diags.extend(method_diags);
        members.extend(lines);
    }
    for inner in &class.inner {
        let mut nested = Vec::new();
        render_class(inner, table, 2, &mut nested, diags, None)?;
        members.extend(nested);
    }
    let mut text = format!("new {}({}) {{", table.class_name(base), args.join(", "));
    for member in members {
        text.push('\n');
        text.push_str(&member);
    }
    text.push_str("\n    }");
    Ok((text, PREC_POSTFIX))
}

/// Render a lambda expression. Captured values are substituted by position:
/// the nested body's `is_this`/`is_param` locals that are not SAM parameters
/// correspond one-for-one, in slot order, to the enclosing capture list.
#[allow(clippy::too_many_arguments)]
fn render_lambda(
    params: &[LocalId],
    body: &Body,
    values: &[Expr],
    anon: Option<&str>,
    types: &TypeTable,
    vars: Option<&VarTable>,
    class: &ClassDecl,
    table: &NameTable,
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
) -> Result<(String, u8), DiagError> {
    let map = capture_map(params, body, values, types, vars, anon, method_index)?;
    let params_text = params
        .iter()
        .map(|param| local_name(body, *param))
        .collect::<Result<Vec<_>, _>>()?
        .join(", ");
    if let Some(value) = expression_lambda_body(body) {
        let text = expr_text(
            value,
            &body.types,
            Some(&body.vars),
            Some(&map),
            class,
            table,
            &body.types.resolved(value.ty),
            PREC_TERNARY,
            diags,
            method_index,
        )?;
        return Ok((format!("({params_text}) -> {text}"), PREC_TERNARY));
    }
    let mut lines = Vec::new();
    render_body_stmts(
        body,
        class,
        table,
        0,
        &mut lines,
        diags,
        method_index,
        Some(&map),
        &[],
    )?;
    let mut text = format!("({params_text}) -> {{\n");
    for line in lines {
        text.push_str("    ");
        text.push_str(&line);
        text.push('\n');
    }
    text.push('}');
    Ok((text, PREC_ATOM))
}

/// Map the nested body's captured `is_this`/`is_param` locals (not SAM
/// parameters, slot order) onto the enclosing capture expressions by position.
#[allow(clippy::too_many_arguments)]
fn capture_map<'a>(
    params: &[LocalId],
    body: &'a Body,
    values: &'a [Expr],
    types: &'a TypeTable,
    vars: Option<&'a VarTable>,
    anon: Option<&str>,
    method_index: Option<usize>,
) -> Result<CaptureMap<'a>, DiagError> {
    let mut captured: Vec<LocalId> = body
        .vars
        .vars
        .iter()
        .filter(|info| (info.is_param || info.is_this) && !params.contains(&info.local))
        .map(|info| info.local)
        .collect();
    captured.sort_by_key(|local| local.slot);
    if captured.len() != values.len() {
        return Err(DiagError::new(
            Stage::Emit,
            DiagCode::Unrepresentable,
            "lambda capture list does not match the nested body's locals",
        )
        .for_optional_method(method_index));
    }
    let mut map = BTreeMap::new();
    for (local, value) in captured.iter().zip(values.iter()) {
        map.insert(
            *local,
            Capture {
                expr: value,
                types,
                vars,
            },
        );
    }
    Ok(CaptureMap {
        map,
        anon: anon.map(str::to_string),
        indexed: BTreeMap::new(),
    })
}

/// True when `receiver` is the current instance (`this`), so an
/// `invokespecial` on it can be a `super` call rather than a private-method
/// call on some other object.
fn receiver_is_own_this(
    receiver: Option<&Expr>,
    vars: Option<&VarTable>,
    captures: Option<&CaptureMap<'_>>,
) -> bool {
    let Some(Expr {
        kind: ExprKind::Local(local),
        ..
    }) = receiver
    else {
        return false;
    };
    if captures.and_then(|map| map.get(*local)).is_some() {
        // A captured enclosing `this` is not the current instance.
        return false;
    }
    vars.and_then(|table| table.get(*local))
        .is_some_and(|info| info.is_this || info.name.as_deref() == Some("this"))
        || (vars.is_none() && local.slot == 0 && local.version == 0)
}

/// True when `receiver` is the nested body's captured enclosing instance; a
/// `super` invocation always targets that instance.
fn receiver_is_captured_this(captures: Option<&CaptureMap<'_>>, receiver: Option<&Expr>) -> bool {
    let Some(captures) = captures else {
        return false;
    };
    let Some(ExprKind::Local(local)) = receiver.map(|expr| &expr.kind) else {
        return false;
    };
    captures.get(*local).is_some_and(Capture::is_enclosing_this)
}

/// Render a tier 2 (ADR 0008 §6) lambda as an inline anonymous class:
///
/// ```text
/// new Iface() {
///     public ErasedRet sam(ErasedArgs a0) {
///         InstantiatedArgs p0 = (InstantiatedArgs) a0;
///         ... inlined body ...
///     }
/// }
/// ```
///
/// The method signature is the erased `samMethodType`; anything else would be
/// a mere overload and leave the anonymous class abstract. The body is
/// inlined, so the synthetic `lambda$...` method stays dropped.
#[allow(clippy::too_many_arguments)]
fn render_anonymous_lambda(
    params: &[LocalId],
    body: &Body,
    values: &[Expr],
    anon: &ErasedSam,
    target: &TypeRef,
    types: &TypeTable,
    vars: Option<&VarTable>,
    class: &ClassDecl,
    table: &NameTable,
    diags: &mut Vec<DiagError>,
    method_index: Option<usize>,
) -> Result<(String, u8), DiagError> {
    if !matches!(target, TypeRef::Class(_)) {
        return Err(DiagError::new(
            Stage::Emit,
            DiagCode::Unrepresentable,
            "anonymous-class fallback target is not a named class type",
        )
        .for_optional_method(method_index));
    }
    if anon.desc.params.len() != params.len() {
        return Err(DiagError::new(
            Stage::Emit,
            DiagCode::Unrepresentable,
            "anonymous-class fallback SAM arity does not match the lambda body",
        )
        .for_optional_method(method_index));
    }
    diags.push(
        DiagError::new(
            Stage::Emit,
            DiagCode::SugarDiverged,
            "lambda call site with an incompatible FLAG_BRIDGES entry rendered as an anonymous-class fallback (ADR 0008 §6 tier 2)",
        )
        .for_optional_method(method_index),
    );

    let anon_class = table.class_name(&class.name);
    let map = capture_map(
        params,
        body,
        values,
        types,
        vars,
        Some(&anon_class),
        method_index,
    )?;

    // SAM argument names must not shadow a nested body local or a captured
    // outer local (both are referenced by name inside the anonymous method).
    let mut taken: BTreeSet<String> = body
        .vars
        .vars
        .iter()
        .filter_map(|info| info.name.as_ref().map(|name| name.to_string()))
        .collect();
    for value in values {
        if let ExprKind::Local(local) = &value.kind {
            if let Some(name) = vars
                .and_then(|vars| vars.get(*local))
                .and_then(|info| info.name.as_ref())
            {
                taken.insert(name.to_string());
            }
        }
    }
    let mut argument_names = Vec::with_capacity(params.len());
    for index in 0..params.len() {
        let mut name = format!("a{index}");
        while taken.contains(&name) {
            name.push('_');
        }
        taken.insert(name.clone());
        argument_names.push(name);
    }

    let parameters = anon
        .desc
        .params
        .iter()
        .zip(&argument_names)
        .map(|(ty, name)| Ok(format!("{} {name}", table.checked_type_name(ty)?)))
        .collect::<Result<Vec<_>, DiagError>>()?
        .join(", ");
    let mut preamble = Vec::with_capacity(params.len());
    for (index, local) in params.iter().enumerate() {
        let info = body
            .vars
            .get(*local)
            .ok_or_else(|| internal("anonymous-class SAM parameter is not in the nested body"))?;
        let name = info
            .name
            .as_ref()
            .ok_or_else(|| internal("anonymous-class SAM parameter has no name"))?
            .to_string();
        let ty = render_local_type(body, table, info.ty, &[], diags, method_index, &name)?;
        preamble.push(format!("{ty} {name} = ({ty}) {};", argument_names[index]));
    }

    let mut lines = Vec::new();
    render_body_stmts(
        body,
        class,
        table,
        2,
        &mut lines,
        diags,
        method_index,
        Some(&map),
        &[],
    )?;

    let mut text = format!("new {}() {{\n", table.checked_type_name(target)?);
    text.push_str(&format!(
        "    public {} {}({parameters}) {{\n",
        table.checked_type_name(&anon.desc.ret)?,
        anon.name
    ));
    for line in preamble {
        text.push_str("        ");
        text.push_str(&line);
        text.push('\n');
    }
    for line in lines {
        text.push_str(&line);
        text.push('\n');
    }
    text.push_str("    }\n}");
    Ok((text, PREC_POSTFIX))
}

/// The expression lambda form: `Seq([Return(Some(e))])`, or a void SAM's
/// `Seq([Expr(e)])` (ADR 0008 §7).
fn expression_lambda_body(body: &Body) -> Option<&Expr> {
    let Stmt::Seq(items) = &body.root else {
        return None;
    };
    match items.as_slice() {
        [Stmt::Return(Some(value))] | [Stmt::Expr(value)] => Some(value),
        // A void SAM body keeps the JVM's trailing `return`.
        [Stmt::Expr(value), Stmt::Return(None)] => Some(value),
        _ => None,
    }
}

fn binop_precedence(op: BinOpKind) -> u8 {
    match op {
        BinOpKind::Or => PREC_BOR,
        BinOpKind::Xor => PREC_BXOR,
        BinOpKind::And => PREC_BAND,
        BinOpKind::Shl | BinOpKind::Shr | BinOpKind::UShr => PREC_SHIFT,
        BinOpKind::Add | BinOpKind::Sub => PREC_ADD,
        BinOpKind::Mul | BinOpKind::Div | BinOpKind::Rem => PREC_MUL,
        BinOpKind::Eq | BinOpKind::Ne => PREC_EQ,
        BinOpKind::Lt | BinOpKind::Le | BinOpKind::Gt | BinOpKind::Ge => PREC_REL,
        BinOpKind::LogicalAnd => PREC_LAND,
        BinOpKind::LogicalOr => PREC_LOR,
    }
}

fn internal(message: impl Into<String>) -> DiagError {
    DiagError::new(Stage::Emit, DiagCode::EmitFailed, message)
}

trait RootFirst {
    fn root_first(&self) -> Option<&Stmt>;
}

impl RootFirst for Stmt {
    fn root_first(&self) -> Option<&Stmt> {
        match self {
            Stmt::Seq(stmts) => stmts.first(),
            other => Some(other),
        }
    }
}

#[allow(dead_code)]
fn _class_ref(_: &ClassRef) {}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ir::table::VarInfo;
    use crate::ir::unit::{ClassKind, MethodId};
    use crate::ir::value::LocalId;
    use crate::model::{ClassFile, MethodInfo};

    fn ctx() -> ClassFile {
        ClassFile {
            major: 52,
            access: AccessFlags::PUBLIC,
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

    fn unit_with(body: Body) -> Unit {
        let method = MethodDecl {
            id: MethodId(0),
            info: Arc::new(MethodInfo {
                flags: AccessFlags::STATIC,
                name: Arc::from("f"),
                desc: MethodDescriptor::parse("()V").expect("descriptor"),
                signature: None,
                exceptions: Vec::new(),
                code: None,
            }),
            body: Some(body),
            elided_params: 0,
            enum_header: false,
            accessor_marker: false,
            override_annotation: false,
            stub: None,
            param_slots: None,
        };
        Unit {
            package: None,
            root: ClassDecl {
                name: ClassRef::new("T"),
                kind: ClassKind::TopLevel,
                inner_name: None,
                standalone: false,
                captures: Vec::new(),
                initializer: None,
                flags: AccessFlags::PUBLIC,
                super_: Some(ClassRef::new("java/lang/Object")),
                interfaces: Vec::new(),
                signature: None,
                fields: Vec::new(),
                methods: vec![method],
                static_init: None,
                inner: Vec::new(),
                enum_constants: Vec::new(),
            },
            diags: Vec::new(),
        }
    }

    fn field(
        flags: AccessFlags,
        name: &str,
        desc: TypeRef,
        constant: Option<Constant>,
    ) -> FieldDecl {
        FieldDecl {
            info: Arc::new(crate::model::FieldInfo {
                flags,
                name: Arc::from(name),
                desc,
                signature: None,
                constant,
            }),
            init: None,
        }
    }

    /// `static { monitor_enter(1); }`: the renderer refuses a bare monitor
    /// (`SyncUnpaired`), which is the shortest deterministic static-initializer
    /// rendering failure.
    fn unprintable_static_init() -> Body {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        Body {
            root: Stmt::Seq(vec![
                Stmt::MonitorEnter(Expr::new(ExprKind::Const(Constant::Int(1)), int, 0)),
                Stmt::Return(None),
            ]),
            types,
            vars: VarTable::default(),
        }
    }

    fn render_test_unit() -> Unit {
        let mut unit = unit_with(body(Stmt::Empty));
        unit.root.fields = vec![
            field(
                AccessFlags::STATIC | AccessFlags::FINAL,
                "COMPUTED",
                TypeRef::int(),
                None,
            ),
            field(
                AccessFlags::STATIC | AccessFlags::FINAL,
                "TAG",
                TypeRef::Class(ClassRef::new("java/lang/String")),
                None,
            ),
            field(AccessFlags::STATIC, "flow", TypeRef::int(), None),
        ];
        unit
    }

    fn local(local: LocalId, ty: crate::ir::table::TypeVarId) -> Expr {
        Expr::new(ExprKind::Local(local), ty, 0)
    }

    fn decl(local: LocalId, ty: crate::ir::table::TypeVarId, init: Option<Expr>) -> Stmt {
        Stmt::VarDecl { local, ty, init }
    }

    fn assign(target: LocalId, value: Expr) -> Stmt {
        Stmt::Assign {
            target: LValue::Local(target),
            op: None,
            value,
        }
    }

    fn body(root: Stmt) -> Body {
        Body {
            root,
            types: TypeTable::default(),
            vars: VarTable::default(),
        }
    }

    /// Names come from the `names` pass (ADR 0006); a body under test declares
    /// its own so the renderer can print them.
    fn named(mut body: Body, locals: &[(LocalId, &str)]) -> Body {
        for (local, name) in locals {
            let ty = body.types.add_resolved(TypeRef::int());
            body.vars.insert(VarInfo {
                local: *local,
                name: Some(Arc::from(*name)),
                ty,
                decl_bci: Some(0),
                range: None,
                is_param: false,
                is_this: false,
                synthetic: false,
            });
        }
        body
    }

    /// `ForInit` is optional: an empty list prints nothing between the
    /// parentheses (`for (; cond; update)`).
    #[test]
    fn an_empty_initializer_prints_nothing() {
        let mut body = body(Stmt::Seq(Vec::new()));
        let int = body.types.add_resolved(TypeRef::int());
        let i = LocalId::new(1, 0);
        body.root = Stmt::Seq(vec![Stmt::For {
            init: Vec::new(),
            cond: Some(Expr::new(
                ExprKind::BinOp {
                    op: BinOpKind::Lt,
                    lhs: Box::new(local(i, int)),
                    rhs: Box::new(Expr::new(ExprKind::Const(Constant::Int(3)), int, 0)),
                },
                int,
                0,
            )),
            update: vec![assign(
                i,
                Expr::new(
                    ExprKind::BinOp {
                        op: BinOpKind::Add,
                        lhs: Box::new(local(i, int)),
                        rhs: Box::new(Expr::new(ExprKind::Const(Constant::Int(1)), int, 0)),
                    },
                    int,
                    0,
                ),
            )],
            body: Box::new(Stmt::Seq(Vec::new())),
        }]);
        let unit = unit_with(named(body, &[(i, "i")]));
        let output = render(&unit, &ctx()).expect("render");
        assert!(
            output.source.contains("for (; i < 3;"),
            "expected an empty initializer, got:\n{}",
            output.source
        );
    }

    /// JLS 8 §14.4: one `LocalVariableDeclaration` prints its type once and
    /// then the declarator list; a declarator may omit the initializer.
    #[test]
    fn one_type_covers_every_declarator() {
        let mut body = body(Stmt::Seq(Vec::new()));
        let int = body.types.add_resolved(TypeRef::int());
        let i = LocalId::new(1, 0);
        let j = LocalId::new(2, 0);
        body.root = Stmt::Seq(vec![Stmt::For {
            init: vec![
                decl(
                    i,
                    int,
                    Some(Expr::new(ExprKind::Const(Constant::Int(0)), int, 0)),
                ),
                decl(j, int, None),
            ],
            cond: None,
            update: Vec::new(),
            body: Box::new(Stmt::Seq(Vec::new())),
        }]);
        let unit = unit_with(named(body, &[(i, "i"), (j, "j")]));
        let output = render(&unit, &ctx()).expect("render");
        assert!(
            output.source.contains("for (int i = 0, j; ; ) {"),
            "expected one type for the declarator list, got:\n{}",
            output.source
        );
    }

    /// A header mixing a declaration and an expression has no legal source
    /// form: the method degrades, it never prints the mix.
    #[test]
    fn a_mixed_initializer_is_a_method_placeholder() {
        let mut body = body(Stmt::Seq(Vec::new()));
        let int = body.types.add_resolved(TypeRef::int());
        let i = LocalId::new(1, 0);
        body.root = Stmt::Seq(vec![Stmt::For {
            init: vec![
                decl(
                    i,
                    int,
                    Some(Expr::new(ExprKind::Const(Constant::Int(0)), int, 0)),
                ),
                assign(i, Expr::new(ExprKind::Const(Constant::Int(1)), int, 0)),
            ],
            cond: None,
            update: Vec::new(),
            body: Box::new(Stmt::Seq(Vec::new())),
        }]);
        let unit = unit_with(named(body, &[(i, "i")]));
        let output = render(&unit, &ctx()).expect("render");
        assert!(
            output
                .diags
                .iter()
                .any(|diag| diag.code == DiagCode::Unrepresentable),
            "expected Unrepresentable, got {:?}",
            output.diags
        );
        assert!(
            output.source.contains("UnsupportedOperationException"),
            "the method body must be a placeholder:\n{}",
            output.source
        );
        assert!(
            !output.source.contains("for ("),
            "no illegal header may be printed:\n{}",
            output.source
        );
    }

    /// Two declared types cannot share one header; the second declaration is
    /// the violation, not a reason to print `int i = 0, long k = 1L`.
    #[test]
    fn two_declared_types_are_a_method_placeholder() {
        use crate::model::Primitive;
        let mut body = body(Stmt::Seq(Vec::new()));
        let int = body.types.add_resolved(TypeRef::int());
        let long = body.types.add_resolved(TypeRef::Primitive(Primitive::Long));
        let i = LocalId::new(1, 0);
        let k = LocalId::new(2, 0);
        body.root = Stmt::Seq(vec![Stmt::For {
            init: vec![
                decl(
                    i,
                    int,
                    Some(Expr::new(ExprKind::Const(Constant::Int(0)), int, 0)),
                ),
                decl(
                    k,
                    long,
                    Some(Expr::new(ExprKind::Const(Constant::Long(1)), long, 0)),
                ),
            ],
            cond: None,
            update: Vec::new(),
            body: Box::new(Stmt::Seq(Vec::new())),
        }]);
        let unit = unit_with(named(body, &[(i, "i"), (k, "k")]));
        let output = render(&unit, &ctx()).expect("render");
        assert!(
            output
                .diags
                .iter()
                .any(|diag| diag.code == DiagCode::Unrepresentable),
            "expected Unrepresentable, got {:?}",
            output.diags
        );
        assert!(
            !output.source.contains("for ("),
            "no illegal header may be printed:\n{}",
            output.source
        );
    }

    fn new_array(
        elem: TypeRef,
        dims: Vec<i32>,
        ty: crate::ir::table::TypeVarId,
        int: crate::ir::table::TypeVarId,
    ) -> Expr {
        Expr::new(
            ExprKind::NewArray {
                elem,
                dims: dims
                    .into_iter()
                    .map(|dim| Expr::new(ExprKind::Const(Constant::Int(dim)), int, 0))
                    .collect(),
            },
            ty,
            0,
        )
    }

    /// JLS 8 §15.10.1: `new T[n]` is not a primary, so an array access on it
    /// needs parentheses. `new byte[1][]` + `[0]` would read `new byte[1][][0]`.
    #[test]
    fn a_new_array_operand_is_parenthesized() {
        use crate::model::Primitive;
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let byte_1 = TypeRef::Array(Box::new(TypeRef::Primitive(Primitive::Byte)), 1);
        let byte_2 = TypeRef::Array(Box::new(TypeRef::Primitive(Primitive::Byte)), 2);
        let byte_1_ty = types.add_resolved(byte_1.clone());
        let byte_2_ty = types.add_resolved(byte_2.clone());
        let p = LocalId::new(1, 0);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: p,
                ty: byte_1_ty,
                init: None,
            },
            Stmt::Assign {
                target: LValue::Array {
                    array: Box::new(new_array(byte_2, vec![1], byte_2_ty, int)),
                    index: Box::new(Expr::new(ExprKind::Const(Constant::Int(0)), int, 0)),
                },
                op: None,
                value: local(p, byte_1_ty),
            },
        ]);
        let mut body = body(root);
        body.types = types;
        let unit = unit_with(named(body, &[(p, "p")]));
        let output = render(&unit, &ctx()).expect("render");
        assert!(
            output.source.contains("(new byte[1][])[0] = p;"),
            "expected a parenthesized array creation, got:\n{}",
            output.source
        );
    }

    /// The read form takes the same rule.
    #[test]
    fn a_new_array_read_operand_is_parenthesized() {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let int_1 = TypeRef::Array(Box::new(TypeRef::int()), 1);
        let int_1_ty = types.add_resolved(int_1);
        let v = LocalId::new(1, 0);
        let root = Stmt::Seq(vec![Stmt::VarDecl {
            local: v,
            ty: int,
            init: Some(Expr::new(
                ExprKind::ArrayLoad {
                    array: Box::new(new_array(
                        TypeRef::Array(Box::new(TypeRef::int()), 1),
                        vec![3],
                        int_1_ty,
                        int,
                    )),
                    index: Box::new(Expr::new(ExprKind::Const(Constant::Int(0)), int, 0)),
                },
                int,
                0,
            )),
        }]);
        let mut body = body(root);
        body.types = types;
        let unit = unit_with(named(body, &[(v, "v")]));
        let output = render(&unit, &ctx()).expect("render");
        assert!(
            output.source.contains("int v = (new int[3])[0];"),
            "expected a parenthesized array creation, got:\n{}",
            output.source
        );
    }

    /// An array initializer is a primary: no parentheses (ADR 0031 §二).
    #[test]
    fn an_array_initializer_operand_is_not_parenthesized() {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let int_1_ty = types.add_resolved(TypeRef::Array(Box::new(TypeRef::int()), 1));
        let v = LocalId::new(1, 0);
        let root = Stmt::Seq(vec![Stmt::VarDecl {
            local: v,
            ty: int,
            init: Some(Expr::new(
                ExprKind::ArrayLoad {
                    array: Box::new(Expr::new(
                        ExprKind::ArrayInit {
                            elem: TypeRef::Array(Box::new(TypeRef::int()), 1),
                            values: vec![
                                Expr::new(ExprKind::Const(Constant::Int(1)), int, 0),
                                Expr::new(ExprKind::Const(Constant::Int(2)), int, 0),
                            ],
                        },
                        int_1_ty,
                        0,
                    )),
                    index: Box::new(Expr::new(ExprKind::Const(Constant::Int(0)), int, 0)),
                },
                int,
                0,
            )),
        }]);
        let mut body = body(root);
        body.types = types;
        let unit = unit_with(named(body, &[(v, "v")]));
        let output = render(&unit, &ctx()).expect("render");
        assert!(
            output.source.contains("new int[] { 1, 2 }[0]"),
            "an initializer is a primary and needs no parentheses, got:\n{}",
            output.source
        );
    }

    /// `.length` binds tighter than a creation already does.
    #[test]
    fn a_length_on_a_new_array_is_not_parenthesized() {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let int_1_ty = types.add_resolved(TypeRef::Array(Box::new(TypeRef::int()), 1));
        let v = LocalId::new(1, 0);
        let root = Stmt::Seq(vec![Stmt::VarDecl {
            local: v,
            ty: int,
            init: Some(Expr::new(
                ExprKind::Length(Box::new(new_array(
                    TypeRef::Array(Box::new(TypeRef::int()), 1),
                    vec![3],
                    int_1_ty,
                    int,
                ))),
                int,
                0,
            )),
        }]);
        let mut body = body(root);
        body.types = types;
        let unit = unit_with(named(body, &[(v, "v")]));
        let output = render(&unit, &ctx()).expect("render");
        assert!(
            output.source.contains("new int[3].length"),
            "a creation is a primary for `.length`, got:\n{}",
            output.source
        );
    }

    /// A `TypeRef::Class` that still carries a descriptor is an internal
    /// invariant violation: release degrades the method, it never prints `[I`.
    #[test]
    fn a_descriptor_type_name_is_a_method_placeholder() {
        let mut types = TypeTable::default();
        let descriptor = types.add_resolved(TypeRef::Class(ClassRef::new("[I")));
        let v = LocalId::new(1, 0);
        let root = Stmt::Seq(vec![Stmt::VarDecl {
            local: v,
            ty: descriptor,
            init: None,
        }]);
        let mut body = body(root);
        body.types = types;
        let unit = unit_with(named(body, &[(v, "a")]));
        let output = render(&unit, &ctx()).expect("render");
        assert!(
            output
                .diags
                .iter()
                .any(|diag| diag.code == DiagCode::Unrepresentable),
            "expected Unrepresentable, got {:?}",
            output.diags
        );
        assert!(
            !output.source.contains("[I"),
            "a descriptor must never be printed:\n{}",
            output.source
        );
        assert!(
            output.source.contains("UnsupportedOperationException"),
            "the method body must be a placeholder:\n{}",
            output.source
        );
    }

    /// `ForUpdate` is a `StatementExpressionList`: a declaration there is not
    /// a statement.
    #[test]
    fn a_declaration_in_the_update_is_a_method_placeholder() {
        let mut body = body(Stmt::Seq(Vec::new()));
        let int = body.types.add_resolved(TypeRef::int());
        let i = LocalId::new(1, 0);
        body.root = Stmt::Seq(vec![Stmt::For {
            init: Vec::new(),
            cond: Some(Expr::new(ExprKind::Const(Constant::Int(1)), int, 0)),
            update: vec![decl(i, int, None)],
            body: Box::new(Stmt::Seq(Vec::new())),
        }]);
        let unit = unit_with(named(body, &[(i, "i")]));
        let output = render(&unit, &ctx()).expect("render");
        assert!(
            output
                .diags
                .iter()
                .any(|diag| diag.code == DiagCode::Unrepresentable),
            "expected Unrepresentable, got {:?}",
            output.diags
        );
        assert!(
            !output.source.contains("for ("),
            "no illegal header may be printed:\n{}",
            output.source
        );
    }

    /// ADR 0029 §5 / spec §6.1: a `static {}` that fails while rendering is
    /// not a class-level failure. Both scratch buffers are dropped, the field
    /// table is cloned with the blank finals defaulted, and the class is
    /// written field-first — the block never reaches the output.
    #[test]
    fn a_static_initializer_that_fails_to_render_is_dropped() {
        let mut unit = render_test_unit();
        unit.root.static_init = Some(unprintable_static_init());
        let output = render(&unit, &ctx()).expect("the class is written");
        assert!(
            !output.source.contains("static {"),
            "the dropped block must not be printed:\n{}",
            output.source
        );
        assert!(
            output.source.contains("static final int COMPUTED = 0;"),
            "the blank final gets the JVM default:\n{}",
            output.source
        );
        assert!(
            output.source.contains("static final String TAG = null;"),
            "every reference blank final is defaulted:\n{}",
            output.source
        );
        assert!(
            output.source.contains("static int flow;"),
            "a non-final static keeps its blank declaration:\n{}",
            output.source
        );
        let dropped: Vec<&DiagError> = output
            .diags
            .iter()
            .filter(|diag| diag.code == DiagCode::StaticInitDropped)
            .collect();
        assert_eq!(dropped.len(), 1, "one root cause, one diagnostic");
        assert_eq!(dropped[0].stage, Stage::Emit);
        assert_eq!(
            dropped[0].owner(),
            Some(&ClassRef::new("T")),
            "render diagnostics name the declaration they belong to"
        );
        assert!(
            dropped[0].message.contains("default-initialized 2"),
            "the message counts the defaulted fields: {}",
            dropped[0].message
        );
        assert!(
            !output.source.contains("SyncUnpaired") && !output.source.contains("monitor operation"),
            "the failed buffer is discarded, not printed:\n{}",
            output.source
        );
    }

    /// Spec §6.1: the block still renders after the fields in the output, even
    /// though it is computed first.
    #[test]
    fn fields_render_before_the_static_block() {
        let mut unit = render_test_unit();
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        unit.root.static_init = Some(Body {
            root: Stmt::Seq(vec![
                Stmt::Assign {
                    op: None,
                    target: LValue::Field {
                        target: None,
                        owner: ClassRef::new("T"),
                        name: Arc::from("COMPUTED"),
                        desc: TypeRef::int(),
                        is_static: true,
                    },
                    value: Expr::new(ExprKind::Const(Constant::Int(3)), int, 0),
                },
                Stmt::Return(None),
            ]),
            types,
            vars: VarTable::default(),
        });
        let output = render(&unit, &ctx()).expect("render");
        let field_line = output
            .source
            .find("static final int COMPUTED;")
            .expect("the blank final keeps a blank declaration");
        let block = output
            .source
            .find("static {")
            .expect("the block survives a printable body");
        assert!(
            field_line < block,
            "fields precede the block:\n{}",
            output.source
        );
        assert!(
            !output.source.contains("COMPUTED = 0"),
            "a printable block keeps the write:\n{}",
            output.source
        );
    }

    /// A rewritten local-class constructor descriptor keeps the original
    /// slots: the visible parameter must take its name from the mapped slot,
    /// not from the sequential `slot = 1` position that belonged to a dropped
    /// capture parameter.
    #[test]
    fn render_params_follows_the_original_slot_mapping() {
        let mut body = body(Stmt::Seq(Vec::new()));
        let int = body.types.add_resolved(TypeRef::int());
        for (slot, name) in [(1u16, "this$0"), (2u16, "value")] {
            body.vars.insert(VarInfo {
                local: LocalId::new(slot, 0),
                name: Some(Arc::from(name)),
                ty: int,
                decl_bci: None,
                range: None,
                is_param: true,
                is_this: false,
                synthetic: false,
            });
        }
        let mut unit = unit_with(body);
        unit.root.methods[0] = MethodDecl {
            id: MethodId(0),
            info: Arc::new(MethodInfo {
                flags: AccessFlags::empty(),
                name: Arc::from("<init>"),
                desc: MethodDescriptor::parse("(I)V").expect("descriptor"),
                signature: None,
                exceptions: Vec::new(),
                code: None,
            }),
            body: Some(unit.root.methods[0].body.take().expect("body")),
            elided_params: 0,
            enum_header: false,
            accessor_marker: false,
            override_annotation: false,
            stub: None,
            param_slots: Some(vec![2]),
        };
        let table = NameTable::new(&unit);
        let rendered = render_params(&unit.root.methods[0], &table).expect("render params");
        assert_eq!(rendered, "int value");
    }

    /// A switch whose every path returns cannot complete normally (JLS
    /// 14.21), so a case ending in it must not get a `break;` on an
    /// unreachable position.
    #[test]
    fn a_nested_switch_that_always_returns_does_not_complete_normally() {
        let mut body = body(Stmt::Seq(Vec::new()));
        let int = body.types.add_resolved(TypeRef::int());
        let selector = Expr::new(ExprKind::Local(LocalId::new(1, 0)), int, 0);
        let ret = |value: i32| {
            Stmt::Return(Some(Expr::new(
                ExprKind::Const(Constant::Int(value)),
                int,
                0,
            )))
        };
        let inner = Stmt::Switch {
            selector,
            cases: vec![crate::ir::body::SwitchCase {
                keys: vec![crate::ir::body::SwitchKey::Int(5)],
                body: vec![ret(50)],
                is_default: false,
                falls_through: false,
            }],
            default: Some(Box::new(ret(51))),
        };
        assert!(!stmt_completes(&inner));
    }

    #[test]
    fn a_private_invokespecial_in_a_nested_class_is_a_receiver_call() {
        let mut inner_body = body(Stmt::Seq(Vec::new()));
        let inner_ty = inner_body
            .types
            .add_resolved(TypeRef::Class(ClassRef::new("T$Inner")));
        let void = inner_body.types.add_resolved(TypeRef::void());
        let this = LocalId::new(0, 0);
        inner_body.vars.insert(VarInfo {
            local: this,
            name: Some(Arc::from("this")),
            ty: inner_ty,
            decl_bci: Some(0),
            range: None,
            is_param: false,
            is_this: true,
            synthetic: false,
        });
        let invoke = Expr::new(
            ExprKind::Invoke {
                kind: crate::ir::InvokeKind::Special,
                owner: ClassRef::new("T$Inner"),
                name: Arc::from("add"),
                desc: MethodDescriptor::parse("()V").expect("descriptor"),
                args: vec![Expr::new(ExprKind::Local(this), inner_ty, 0)],
            },
            void,
            0,
        );
        inner_body.root = Stmt::Seq(vec![Stmt::Expr(invoke)]);
        let method = MethodDecl {
            id: MethodId(0),
            info: Arc::new(MethodInfo {
                flags: AccessFlags::empty(),
                name: Arc::from("m"),
                desc: MethodDescriptor::parse("()V").expect("descriptor"),
                signature: None,
                exceptions: Vec::new(),
                code: None,
            }),
            body: Some(inner_body),
            elided_params: 0,
            enum_header: false,
            accessor_marker: false,
            override_annotation: false,
            stub: None,
            param_slots: None,
        };
        let mut unit = unit_with(body(Stmt::Empty));
        unit.root.inner.push(ClassDecl {
            name: ClassRef::new("T$Inner"),
            kind: ClassKind::Member,
            inner_name: Some(Arc::from("Inner")),
            standalone: false,
            captures: Vec::new(),
            initializer: None,
            flags: AccessFlags::empty(),
            super_: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            signature: None,
            fields: Vec::new(),
            methods: vec![method],
            static_init: None,
            inner: Vec::new(),
            enum_constants: Vec::new(),
        });
        let output = render(&unit, &ctx()).expect("render");
        assert!(
            output.source.contains("this.add();"),
            "expected a receiver call, got:\n{}",
            output.source
        );
        assert!(!output.source.contains("super.add()"));
    }
}
