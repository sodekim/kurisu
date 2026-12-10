//! IR-B: Java-shaped statements and expression trees.

use std::sync::Arc;

pub(crate) use crate::model::{
    BinOpKind, ClassRef, Constant, InvokeKind, MethodDescriptor, TypeRef, UnOpKind,
};

use crate::ir::table::{TypeTable, TypeVarId, VarTable};
use crate::ir::value::{CtorTarget, LocalId};

#[derive(Clone, Debug)]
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
    Switch {
        selector: Expr,
        cases: Vec<SwitchCase>,
        default: Option<Box<Stmt>>,
    },
    MonitorEnter(Expr),
    MonitorExit(Expr),
    Return(Option<Expr>),
    Throw(Expr),
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SwitchCase {
    /// Keys sharing one case body; unique and ascending. Empty for a
    /// `default:`-only group.
    pub keys: Vec<i32>,
    pub body: Vec<Stmt>,
    /// `false` makes `emit` append `break;` when the body can complete
    /// normally; the flag is derived from the case-body terminators, not
    /// stored in `Region` (IR contract §4.2 invariant 6).
    pub falls_through: bool,
    /// This group also carries the `default:` label. Used when the default
    /// body is not the last group, or when it shares a body with case keys;
    /// `Stmt::Switch.default` is the last-`group`-only form of the same fact.
    pub is_default: bool,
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
