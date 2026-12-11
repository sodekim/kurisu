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
    pub stub: Option<DiagCode>,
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
            && self.stub == other.stub
    }
}
