//! IR-B: Java-shaped statements and expression trees.

use std::sync::Arc;

pub(crate) use crate::model::{
    BinOpKind, ClassRef, Constant, InvokeKind, MethodDescriptor, TypeRef, UnOpKind,
};

use crate::ir::region::{CatchKinds, LabelId};
use crate::ir::table::{TypeTable, TypeVarId, VarTable};
use crate::ir::unit::ClassDecl;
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
        /// `Some(op)` is a compound assignment (`x += k`, `x++`).
        op: Option<BinOpKind>,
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
    While {
        cond: Expr,
        body: Box<Stmt>,
    },
    DoWhile {
        body: Box<Stmt>,
        cond: Expr,
    },
    For {
        init: Vec<Stmt>,
        cond: Option<Expr>,
        update: Vec<Stmt>,
        body: Box<Stmt>,
    },
    ForEach {
        local: LocalId,
        ty: TypeVarId,
        iterable: Expr,
        body: Box<Stmt>,
    },
    /// `try`/`catch`/`finally`/try-with-resources (ADR 0009). `resources`
    /// empty is a plain `try`; `catches` is in exception-table order;
    /// `finally_` exists only after the `finally` pass folded a catch-all
    /// clause.
    Try {
        resources: Vec<Resource>,
        body: Box<Stmt>,
        catches: Vec<Catch>,
        finally_: Option<Box<Stmt>>,
    },
    Labeled {
        label: LabelId,
        body: Box<Stmt>,
    },
    Break(Option<LabelId>),
    Continue(Option<LabelId>),
    MonitorEnter(Expr),
    MonitorExit(Expr),
    /// `synchronized (lock) { body }`, synthesized by the `synchronized`
    /// pass from a paired `MonitorEnter`/`MonitorExit` + catch-all shape
    /// (IR contract §5.4 invariant 8). `emit` never renders a bare monitor.
    Synchronized {
        lock: Expr,
        body: Box<Stmt>,
    },
    Return(Option<Expr>),
    Throw(Expr),
    /// Java's `assert cond;` / `assert cond : detail;` restored by the
    /// class-level step (ADR 0030 §3). `detail` is the AssertionError
    /// constructor argument printed by its original static type.
    Assert {
        cond: Expr,
        detail: Option<Expr>,
    },
    Empty,
    /// A local class declaration inlined into this body (ADR 0015 §4). The
    /// position is decided by `local_class` (lowest common block, first
    /// reference) and the class carries its folded captures.
    LocalClass(Box<ClassDecl>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SwitchCase {
    /// Keys sharing one case body; unique. `Int` groups stay ascending, an
    /// `EnumConst` group keeps the original key order, a `Str` group keeps the
    /// source order (`equals`-chain order), and one switch uses one key kind
    /// only (ADR 0022 §11, ADR 0030 §2). Empty for a `default:`-only group.
    pub keys: Vec<SwitchKey>,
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

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum SwitchKey {
    /// A `tableswitch`/`lookupswitch` key, produced by `convert`.
    Int(i32),
    /// An enum constant restored by `enum_switch` (ADR 0022 §5): `case RED:`.
    /// The name is the constant's simple name, which is all JLS allows.
    EnumConst(Arc<str>),
    /// A string literal restored by `string_switch` (ADR 0030 §2):
    /// `case "…":`. The payload is the unquoted value.
    Str(Arc<str>),
}

impl SwitchKey {
    /// The `case` label text: a decimal literal, the constant's simple name
    /// (JLS only allows the simple name, never a qualified one), or a quoted
    /// string literal with the same escaping as `Constant::String`. `dump`
    /// prints the same text.
    pub(crate) fn source_text(&self) -> String {
        match self {
            SwitchKey::Int(key) => key.to_string(),
            SwitchKey::EnumConst(name) => name.to_string(),
            SwitchKey::Str(value) => crate::model::constant::quote_string(value),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn as_enum_const(&self) -> Option<&Arc<str>> {
        match self {
            SwitchKey::Int(_) | SwitchKey::Str(_) => None,
            SwitchKey::EnumConst(name) => Some(name),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Catch {
    pub kinds: CatchKinds,
    /// The catch parameter local. It is declared by the clause itself; the
    /// declaring `LocalPut` of the handler block is not emitted as a statement.
    pub param: LocalId,
    pub body: Box<Stmt>,
}

/// One declared resource of a `try (...)` header. The local is declared by
/// the header, so it never gets a `VarDecl` of its own.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Resource {
    pub local: LocalId,
    pub ty: TypeVarId,
    pub init: Expr,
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
    OuterThis {
        level: u32,
    },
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
    /// `new T[] { values... }` restored by `array_init`.
    ArrayInit {
        elem: TypeRef,
        values: Vec<Expr>,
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
        /// `Some` = ADR 0008 §6 tier 2: render an anonymous class instead of
        /// lambda syntax (`new Iface() { public Erased sam(...) { ... } }`).
        anon: Option<crate::ir::value::ErasedSam>,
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
    /// `new Base(args) { ... }`: an inlined anonymous class (ADR 0015 §6).
    /// `args` are the base-constructor arguments after capture substitution;
    /// `class.initializer` holds the statements after `super(...)`.
    NewAnon {
        base: ClassRef,
        args: Vec<Expr>,
        class: Box<ClassDecl>,
    },
    /// One captured value of an inlined local/anonymous class, resolved by the
    /// enclosing `ClassDecl.captures`.
    Capture {
        index: u32,
    },
}

impl Expr {
    pub(crate) fn new(kind: ExprKind, ty: TypeVarId, bci: u32) -> Self {
        Self { kind, ty, bci }
    }
}

#[cfg(test)]
mod tests {
    use super::SwitchKey;

    #[test]
    fn string_keys_use_the_source_literal_and_escapes() {
        let key = SwitchKey::Str(std::sync::Arc::from("a\n\"b\\c"));
        assert_eq!(key.source_text(), "\"a\\n\\\"b\\\\c\"");
        assert_eq!(key.as_enum_const(), None);
        let unicode = SwitchKey::Str(std::sync::Arc::from("a\u{e9}"));
        assert_eq!(unicode.source_text(), "\"a\\u00e9\"");
    }
}
