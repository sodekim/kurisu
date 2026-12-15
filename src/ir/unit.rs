//! IR-B class-level root.

use std::sync::Arc;

use crate::diag::DiagCode;
use crate::ir::body::{Body, Expr};
use crate::ir::table::{TypeTable, VarTable};
use crate::model::{AccessFlags, ClassRef, FieldInfo, MethodInfo, SignatureRef};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct MethodId(pub u16);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum ClassKind {
    /// A top-level class of the input unit.
    #[default]
    TopLevel,
    /// A member class folded into the host's `inner`.
    Member,
    /// A local class inlined into a host body (`Stmt::LocalClass`).
    Local,
    /// An anonymous class inlined into a `new Base(args) { ... }` expression.
    Anonymous,
    /// The `{ ... }` after one enum constant (ADR 0021). It has no source
    /// name, no captures and no constructor: the residual `<init>` statements
    /// become `initializer`.
    EnumConstantBody,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Unit {
    pub package: Option<Arc<str>>,
    pub root: ClassDecl,
    pub diags: Vec<crate::diag::DiagError>,
}

/// One captured value of an inlined local/anonymous class (ADR 0015 §5).
/// `source` lives in the *enclosing* body's type and variable space; the
/// nested class body refers to it through `ExprKind::Capture { index }`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CaptureBinding {
    pub source: Expr,
    pub types: Arc<TypeTable>,
    pub vars: Arc<VarTable>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ClassDecl {
    pub name: ClassRef,
    pub kind: ClassKind,
    /// `InnerClasses.inner_name` for a member-nested declaration; `None` for
    /// the host shell and top-level classes. `name` stays the binary name.
    pub inner_name: Option<Arc<str>>,
    /// A local/anonymous class written as a same-package top-level class under
    /// its original binary name (ADR 0015 §7).
    pub standalone: bool,
    /// Captured values, by `ExprKind::Capture` index.
    pub captures: Vec<CaptureBinding>,
    /// Statements after `super(...)` of an inlined anonymous class (§6).
    pub initializer: Option<Body>,
    pub flags: AccessFlags,
    pub super_: Option<ClassRef>,
    pub interfaces: Vec<ClassRef>,
    pub signature: Option<SignatureRef>,
    pub fields: Vec<FieldDecl>,
    pub methods: Vec<MethodDecl>,
    pub static_init: Option<Body>,
    pub inner: Vec<ClassDecl>,
    /// A promoted enum's constant list (ADR 0021 §7); empty means the class is
    /// not in the promoted form.
    pub enum_constants: Vec<EnumConstantDecl>,
}

impl ClassDecl {
    /// Whether `emit` writes this declaration with `enum` syntax: an enum that
    /// carries the elided `(String, int)` constructor header (ADR 0012 §8) or a
    /// promoted constant list (ADR 0021 §7).
    ///
    /// This is the single source of that fact: `emit::render` decides the class
    /// header and the constant list from it, `inits` decides the constructor
    /// head treatment from it, and `emit::enum_guard` refuses `case CONST:`
    /// labels that its declaration does not print as `enum` (spec §5.6).
    pub(crate) fn prints_as_enum(&self) -> bool {
        self.flags.contains(AccessFlags::ENUM)
            && (!self.enum_constants.is_empty()
                || self.methods.iter().any(|method| method.enum_header))
    }
}

/// One `NAME(args) { ... }` entry of a promoted enum's constant list.
#[derive(Clone, Debug)]
pub(crate) struct EnumConstantDecl {
    /// The `ACC_ENUM` field this constant is stored into: name and descriptor
    /// come from the classfile, never from the source.
    pub field: Arc<FieldInfo>,
    /// Construction arguments with the `(String, int)` header removed; their
    /// `TypeVarId`s belong to `types`.
    pub args: Vec<Expr>,
    /// The `<clinit>` type space the arguments were lifted from.
    pub types: Arc<TypeTable>,
    /// The constant body; `None` for a constant without `{ ... }`.
    pub body: Option<ClassDecl>,
}

#[derive(Clone, Debug)]
pub(crate) struct FieldDecl {
    pub info: Arc<FieldInfo>,
    pub init: Option<FieldInit>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FieldInit {
    pub expr: Expr,
    pub types: Arc<TypeTable>,
}

#[derive(Clone, Debug)]
pub(crate) struct MethodDecl {
    pub id: MethodId,
    pub info: Arc<MethodInfo>,
    pub body: Option<Body>,
    pub elided_params: u8,
    pub enum_header: bool,
    /// A kept synthetic accessor constructor: its last parameter prints as
    /// `Object` and the call sites pass `null` (ADR 0015 §7).
    pub accessor_marker: bool,
    /// Print one `@Override` line before the modifiers. This is the only
    /// switch for the annotation and never participates in expression, type
    /// or call-target decisions (ADR 0030 §5).
    pub override_annotation: bool,
    pub stub: Option<DiagCode>,
    /// Original JVM slot of each descriptor parameter when the descriptor was
    /// rewritten to the source-visible parameter list (local class capture
    /// folding). `None` derives the slots from the descriptor starting after
    /// `this` (or at 0 for static methods); the mapping keeps `LocalId`
    /// identities valid because the body was never renumbered.
    pub param_slots: Option<Vec<u16>>,
}

impl PartialEq for EnumConstantDecl {
    fn eq(&self, other: &Self) -> bool {
        self.field.name == other.field.name
            && self.field.desc == other.field.desc
            && self.args == other.args
            && self.types == other.types
            && self.body == other.body
    }
}

impl PartialEq for FieldDecl {
    fn eq(&self, other: &Self) -> bool {
        self.info.name == other.info.name
            && self.info.desc == other.info.desc
            && self.info.flags == other.info.flags
            && self.init == other.init
    }
}

impl PartialEq for MethodDecl {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.info.name == other.info.name
            && self.info.desc == other.info.desc
            && self.info.flags == other.info.flags
            && self.body == other.body
            && self.elided_params == other.elided_params
            && self.enum_header == other.enum_header
            && self.accessor_marker == other.accessor_marker
            && self.override_annotation == other.override_annotation
            && self.stub == other.stub
            && self.param_slots == other.param_slots
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::{Expr, ExprKind};
    use crate::ir::table::TypeTable;
    use crate::ir::table::TypeVarId;
    use crate::model::{AccessFlags, Constant, FieldInfo, TypeRef};

    fn constant(types: Arc<TypeTable>) -> EnumConstantDecl {
        EnumConstantDecl {
            field: Arc::new(FieldInfo {
                flags: AccessFlags::empty(),
                name: Arc::from("A"),
                desc: TypeRef::int(),
                signature: None,
                constant: None,
            }),
            args: vec![Expr::new(
                ExprKind::Const(Constant::Int(1)),
                TypeVarId(0),
                0,
            )],
            types,
            body: None,
        }
    }

    /// The arguments' `TypeVarId`s only mean something inside `types`; two
    /// constants with the same syntax but different type spaces are not equal.
    #[test]
    fn enum_constant_equality_includes_the_type_table() {
        let mut one = TypeTable::default();
        one.add(TypeRef::int(), TypeRef::int());
        let mut two = TypeTable::default();
        two.add(TypeRef::int(), TypeRef::int());
        two.add(TypeRef::int(), TypeRef::int());

        assert_ne!(
            constant(Arc::new(one.clone())),
            constant(Arc::new(two)),
            "the type table is part of the constant's fact"
        );
        assert_eq!(
            constant(Arc::new(one.clone())),
            constant(Arc::new(one)),
            "same field, args and types are equal"
        );
    }
}
