//! IR-B class-level root.

use std::sync::Arc;

use crate::diag::DiagCode;
use crate::ir::body::{Body, Expr};
use crate::ir::table::TypeTable;
use crate::model::{AccessFlags, ClassRef, FieldInfo, MethodInfo, SignatureRef};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct MethodId(pub u16);

#[derive(Clone, Debug)]
pub(crate) struct Unit {
    pub package: Option<Arc<str>>,
    pub root: ClassDecl,
    pub diags: Vec<crate::diag::DiagError>,
}

#[derive(Clone, Debug)]
pub(crate) struct ClassDecl {
    pub name: ClassRef,
    /// `InnerClasses.inner_name` for a member-nested declaration; `None` for
    /// the host shell and top-level classes. `name` stays the binary name.
    pub inner_name: Option<Arc<str>>,
    pub flags: AccessFlags,
    pub super_: Option<ClassRef>,
    pub interfaces: Vec<ClassRef>,
    #[allow(dead_code)]
    pub signature: Option<SignatureRef>,
    pub fields: Vec<FieldDecl>,
    pub methods: Vec<MethodDecl>,
    pub static_init: Option<Body>,
    #[allow(dead_code)]
    pub inner: Vec<ClassDecl>,
}

#[derive(Clone, Debug)]
pub(crate) struct FieldDecl {
    pub info: Arc<FieldInfo>,
    pub init: Option<FieldInit>,
}

#[derive(Clone, Debug)]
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
    #[allow(dead_code)]
    pub enum_header: bool,
    pub stub: Option<DiagCode>,
}
