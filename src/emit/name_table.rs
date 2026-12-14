//! Type-name resolution for the straight-line skeleton.
//!
//! The full contract (two passes, single-type imports, bucket conflicts) lands
//! with the output-layer milestone. Until then names are fully qualified, with
//! `java.lang` stripped for readability. That is always legal Java and keeps
//! the skeleton deterministic without an import collector.

use std::collections::BTreeMap;

use crate::diag::{DiagCode, DiagError, Stage};
use crate::ir::body::{Body, Stmt};
use crate::ir::unit::{ClassDecl, Unit};
use crate::model::{ClassRef, TypeRef};

#[derive(Clone, Debug)]
pub(crate) struct NameTable {
    root: ClassRef,
    /// Inline local classes, printed by their `InnerClasses.inner_name`.
    locals: BTreeMap<ClassRef, String>,
    /// Enum constant bodies (ADR 0021): body → host enum. A promoted body has
    /// no source name — its only source form is the constant list entry — so it
    /// is never printed. javac does name one, though: a static member the body
    /// inherits from the host (a constant, a static method, a static field it
    /// writes) gets the body as the fieldref/methodref owner. Those references
    /// are written through the host enum, so `E$1.B` prints `E.B` and
    /// `E$1.helper()` prints `E.helper()` (ADR 0021 §5).
    constant_bodies: BTreeMap<ClassRef, ClassRef>,
}

impl NameTable {
    pub(crate) fn new(unit: &Unit) -> Self {
        let mut locals = BTreeMap::new();
        collect_names(&unit.root, &mut locals);
        let mut constant_bodies = BTreeMap::new();
        collect_constant_bodies(&unit.root, &mut constant_bodies);
        Self {
            root: unit.root.name.clone(),
            locals,
            constant_bodies,
        }
    }

    /// A promoted constant body: an instance member access on it is written
    /// unqualified, because the source has no name for the body (ADR 0021 §2).
    pub(crate) fn is_constant_body(&self, class: &ClassRef) -> bool {
        self.constant_bodies.contains_key(class)
    }

    pub(crate) fn is_root(&self, class: &ClassRef) -> bool {
        class == &self.root
    }

    /// The source spelling of a class reference (ADR 0033 §1–§3).
    ///
    /// The three unit-local facts come first — the root's declared name, a
    /// promoted enum constant body, an inlined local class's `inner_name` — and
    /// everything else is [`ClassRef::source_type_name`]. There is exactly one
    /// spelling rule, and this is the only place a render path should ask.
    pub(crate) fn class_name(&self, class: &ClassRef) -> String {
        debug_assert!(
            !class.as_str().contains('['),
            "a ClassRef must not carry a descriptor: {}",
            class.as_str()
        );
        if class == &self.root {
            // ADR 0033 §2: the root is declared under its binary simple name.
            return class.binary_simple_name().to_string();
        }
        if let Some(host) = self.constant_bodies.get(class) {
            // A constant body is never printed; anything left that names it is
            // expressed through the host enum (ADR 0021 §5).
            return self.class_name(host);
        }
        if let Some(name) = self.locals.get(class) {
            return name.clone();
        }
        let source = class.source_type_name();
        match source.strip_prefix("java.lang.") {
            Some(simple) if !simple.contains('.') => simple.to_string(),
            _ => source,
        }
    }

    pub(crate) fn type_name(&self, ty: &TypeRef) -> String {
        match ty {
            TypeRef::Primitive(primitive) => primitive.name().to_string(),
            TypeRef::Class(class) => {
                // `TypeRef::Class` never carries a descriptor (ADR 0031 decision
                // one); `checked_type_name` is the release-safe entry point.
                debug_assert!(
                    !class.as_str().contains('['),
                    "a TypeRef::Class must not carry a descriptor: {}",
                    class.as_str()
                );
                self.class_name(class)
            }
            TypeRef::Array(element, rank) => {
                let mut text = self.type_name(element);
                for _ in 0..*rank {
                    text.push_str("[]");
                }
                text
            }
            TypeRef::Intersection(parts) => parts
                .iter()
                .map(|part| self.type_name(part))
                .collect::<Vec<_>>()
                .join(" & "),
            TypeRef::Unknown => "Object".to_string(),
        }
    }

    /// The release-safe spelling of a type from the classfile boundary.
    ///
    /// A `TypeRef::Class` whose name is still a descriptor (`[I`,
    /// `[Ljava.lang.String;`) is an internal invariant violation: ADR 0031
    /// decision three turns it into a method-level `Unrepresentable` (a
    /// compilable placeholder body) rather than printing `[I x;`.
    pub(crate) fn checked_type_name(&self, ty: &TypeRef) -> Result<String, DiagError> {
        if carries_descriptor(ty) {
            return Err(DiagError::new(
                Stage::Emit,
                DiagCode::Unrepresentable,
                format!(
                    "type name still carries a field descriptor: {}",
                    ty.source_name()
                ),
            ));
        }
        Ok(self.type_name(ty))
    }
}

/// Whether any `TypeRef::Class` in `ty` still names an array descriptor.
fn carries_descriptor(ty: &TypeRef) -> bool {
    match ty {
        TypeRef::Class(class) => class.as_str().contains('['),
        TypeRef::Array(element, _) => carries_descriptor(element),
        TypeRef::Intersection(parts) => parts.iter().any(carries_descriptor),
        TypeRef::Primitive(_) | TypeRef::Unknown => false,
    }
}

fn collect_constant_bodies(decl: &ClassDecl, bodies: &mut BTreeMap<ClassRef, ClassRef>) {
    for constant in &decl.enum_constants {
        if let Some(body) = &constant.body {
            bodies.insert(body.name.clone(), decl.name.clone());
            // The body is a declaration of its own: a nested enum of a member
            // class it holds keeps its own constant bodies.
            collect_constant_bodies(body, bodies);
        }
    }
    for inner in &decl.inner {
        collect_constant_bodies(inner, bodies);
    }
}

fn collect_names(decl: &ClassDecl, locals: &mut BTreeMap<ClassRef, String>) {
    collect_names_with_prefix(decl, locals, None);
}

fn collect_names_with_prefix(
    decl: &ClassDecl,
    locals: &mut BTreeMap<ClassRef, String>,
    prefix: Option<&str>,
) {
    let mut child_prefix = prefix.map(str::to_string);
    if let Some(name) = &decl.inner_name {
        let is_local = decl.kind == crate::ir::unit::ClassKind::Local && !decl.standalone;
        if is_local || prefix.is_some() {
            let spelling = match prefix {
                Some(prefix) => format!("{prefix}.{name}"),
                None => name.to_string(),
            };
            locals.insert(decl.name.clone(), spelling.clone());
            child_prefix = Some(spelling);
        }
    }
    for inner in &decl.inner {
        collect_names_with_prefix(inner, locals, child_prefix.as_deref());
    }
    // A promoted constant body is a declaration of this unit too (ADR 0021 §7):
    // its local classes are printed by their `inner_name` like any other.
    for constant in &decl.enum_constants {
        if let Some(body) = &constant.body {
            collect_names_with_prefix(body, locals, child_prefix.as_deref());
        }
    }
    for method in &decl.methods {
        if let Some(body) = &method.body {
            collect_body_names(&body.root, locals);
        }
    }
    if let Some(initializer) = &decl.initializer {
        collect_body_names(&initializer.root, locals);
    }
}

fn collect_body_names(stmt: &Stmt, locals: &mut BTreeMap<ClassRef, String>) {
    match stmt {
        Stmt::LocalClass(class) => collect_names(class, locals),
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                collect_body_names(stmt, locals);
            }
        }
        Stmt::If { then_, else_, .. } => {
            collect_body_names(then_, locals);
            if let Some(else_) = else_ {
                collect_body_names(else_, locals);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &case.body {
                    collect_body_names(stmt, locals);
                }
            }
            if let Some(default) = default {
                collect_body_names(default, locals);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::For { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => collect_body_names(body, locals),
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            collect_body_names(body, locals);
            for clause in catches {
                collect_body_names(&clause.body, locals);
            }
            if let Some(finally_) = finally_ {
                collect_body_names(finally_, locals);
            }
        }
        _ => {}
    }
}

#[allow(dead_code)]
fn _body(_: &Body) {}
