//! IR-B: Java-shaped statements and expression trees.

use std::sync::Arc;

pub(crate) use crate::model::{
    BinOpKind, ClassRef, Constant, InvokeKind, MethodDescriptor, TypeRef, UnOpKind,
};

use crate::ir::table::{TypeTable, TypeVarId, VarTable};
use crate::ir::value::{CtorTarget, LocalId, MethodRefForm};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Body {
    pub root: Stmt,
    pub types: TypeTable,
    pub vars: VarTable,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Stmt {
    Seq(Vec<Stmt>),
    VarDecl {
        local: LocalId,
        ty: TypeVarId,
        init: Option<Expr>,
    },
    Assign {
        target: LValue,
        value: Expr,
    },
    CtorCall {
        target: CtorTarget,
        args: Vec<Expr>,
    },
    Expr(Expr),
    If {
        cond: Expr,
        then_: Box<Stmt>,
        else_: Option<Box<Stmt>>,
    },
    MonitorEnter(Expr),
    MonitorExit(Expr),
    Return(Option<Expr>),
    Throw(Expr),
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LValue {
    Local(LocalId),
    Field {
        target: Option<Expr>,
        owner: ClassRef,
        name: Arc<str>,
        desc: TypeRef,
        is_static: bool,
    },
    Array {
        array: Box<Expr>,
        index: Box<Expr>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Expr {
    pub kind: ExprKind,
    pub ty: TypeVarId,
    pub bci: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ExprKind {
    Const(Constant),
    Local(LocalId),
    FieldGet {
        target: Option<Box<Expr>>,
        owner: ClassRef,
        name: Arc<str>,
        desc: TypeRef,
        is_static: bool,
    },
    ArrayLoad {
        array: Box<Expr>,
        index: Box<Expr>,
    },
    Invoke {
        kind: InvokeKind,
        owner: ClassRef,
        name: Arc<str>,
        desc: MethodDescriptor,
        args: Vec<Expr>,
    },
    New(ClassRef),
    NewArray {
        elem: TypeRef,
        dims: Vec<Expr>,
    },
    Cast {
        value: Box<Expr>,
        to: TypeRef,
    },
    BinOp {
        op: BinOpKind,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    UnOp {
        op: UnOpKind,
        value: Box<Expr>,
    },
    InstanceOf {
        value: Box<Expr>,
        ty: TypeRef,
    },
    Length(Box<Expr>),
    /// A lambda expression. `params` are the SAM parameters in `body.vars`;
    /// `captures` are the captured value expressions, in the *enclosing*
    /// body's type/variable space (the nested body stays self-contained), and
    /// correspond in order to the captured `is_this`/`is_param` locals of
    /// `body` that are not in `params`. `emit` substitutes them by position
    /// (ADR 0008 §4); nothing else may walk `body`.
    Lambda {
        params: Vec<LocalId>,
        body: Box<Body>,
        captures: Vec<Expr>,
    },
    MethodRef {
        form: MethodRefForm,
        owner: ClassRef,
        name: Arc<str>,
        desc: MethodDescriptor,
        receiver: Option<Box<Expr>>,
    },
    Ternary {
        cond: Box<Expr>,
        then_: Box<Expr>,
        else_: Box<Expr>,
    },
}

impl Expr {
    pub(crate) fn new(kind: ExprKind, ty: TypeVarId, bci: u32) -> Self {
        Self { kind, ty, bci }
    }
}
