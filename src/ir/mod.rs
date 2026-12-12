//! The two-stage IR. `ir` owns data shapes only; constructors live in
//! `lift`/`structure`/`convert`.
#![allow(unused_imports)] // the re-export surface is shared by later milestones

pub(crate) mod body;
pub(crate) mod cfg;
pub(crate) mod region;
pub(crate) mod table;
pub(crate) mod unit;
pub(crate) mod value;
pub(crate) mod walk;

pub(crate) use body::{Body, Catch, Expr, ExprKind, LValue, Resource, Stmt, SwitchKey};
pub(crate) use cfg::{Block, BlockId, CatchKind, Cfg, ExceptionRange, Term};
pub(crate) use region::{
    CatchClause, CatchKinds, LabelAllocator, LabelId, Region, RegionArena, RegionId,
};
pub(crate) use table::{TypeTable, TypeVar, TypeVarId, VarInfo, VarTable};
pub(crate) use unit::{ClassDecl, FieldDecl, FieldInit, MethodDecl, MethodId, Unit};
pub(crate) use value::{
    CtorHead, CtorTarget, EffectMask, InvokeKind, LambdaBody, LocalId, MethodRefForm,
    MethodRefInfo, Value, ValueArena, ValueId, ValueOp,
};
