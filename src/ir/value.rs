//! IR-A value graph: one node per bytecode result, shared by reference.

use std::sync::Arc;

use bitflags::bitflags;
use smallvec::SmallVec;

pub(crate) use crate::model::{
    BinOpKind, ClassRef, CmpKind, Constant, InvokeKind, MethodDescriptor, TypeRef, UnOpKind,
};

use crate::ir::body::Body;
use crate::ir::cfg::BlockId;
use crate::ir::table::TypeVarId;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct ValueId(pub(crate) u32);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct LocalId {
    pub slot: u16,
    pub version: u16,
}

impl LocalId {
    pub(crate) fn new(slot: u16, version: u16) -> Self {
        Self { slot, version }
    }
}

bitflags! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) struct EffectMask: u8 {
        const PURE = 0x00;
        const MAY_THROW = 0x01;
        const READS = 0x02;
        const WRITES = 0x04;
        const CALLS = 0x08;
        const SYNC = 0x10;
    }
}

impl EffectMask {
    /// Barrier for moving an expression to its use point. Local definitions
    /// are `WRITES` too, which is deliberately stricter than ADR 0002 §3 but
    /// keeps the straight-line skeleton obviously order-preserving; the
    /// same-slot read hazard is additionally handled for `LocalGet`.
    pub(crate) fn move_barrier(self) -> bool {
        self.intersects(EffectMask::CALLS | EffectMask::WRITES | EffectMask::SYNC)
    }

    pub(crate) fn dump_names(self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if self.contains(EffectMask::MAY_THROW) {
            names.push("may_throw");
        }
        if self.contains(EffectMask::READS) {
            names.push("reads");
        }
        if self.contains(EffectMask::WRITES) {
            names.push("writes");
        }
        if self.contains(EffectMask::CALLS) {
            names.push("calls");
        }
        if self.contains(EffectMask::SYNC) {
            names.push("sync");
        }
        names
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CtorTarget {
    Super,
    This,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CtorHead {
    pub target: CtorTarget,
    /// Descriptor of the targeted constructor. Kept so `nest` can drop
    /// accessor-constructor marker parameters from the head.
    pub desc: MethodDescriptor,
    pub args: Vec<ValueId>,
}

#[derive(Clone, Debug)]
pub(crate) struct Value {
    pub op: ValueOp,
    pub args: SmallVec<[ValueId; 4]>,
    pub ty: TypeVarId,
    pub bci: u32,
    pub def_block: BlockId,
    pub effects: EffectMask,
}

#[derive(Clone, Debug)]
pub(crate) enum ValueOp {
    Const(Constant),
    LocalGet(LocalId),
    /// A local write. This closes the contract's local-store gap: SSA
    /// versions need a definition node, and `convert` turns it into a
    /// `VarDecl` (first definition) or `Assign`. `args = [value]`.
    ///
    /// `effects = WRITES` so the dead-value rule never drops it and so no
    /// other expression moves across the definition point.
    LocalPut(LocalId),
    /// An enclosing instance (`X.this`). `level` is the host-chain index
    /// (0 = the outermost class), **not** `this$k`'s `k`: that `k` is the
    /// immediate host's instance level, where a `static` nesting level does
    /// not advance the count (ADR 0034 §1). Produced only by `nest`; never
    /// represents `this` itself.
    OuterThis {
        level: u32,
    },
    /// The exception object pushed by the JVM when a handler block is entered.
    /// It sits on the handler block's entry stack, so the leading `astore`
    /// lowers to `LocalPut(param)`: `convert` turns that store into the catch
    /// clause parameter instead of a statement. The value is never inlined
    /// and has no expression form of its own.
    Caught,
    FieldGet {
        owner: ClassRef,
        name: Arc<str>,
        desc: TypeRef,
        is_static: bool,
    },
    FieldPut {
        owner: ClassRef,
        name: Arc<str>,
        desc: TypeRef,
        is_static: bool,
    },
    ArrayLoad,
    ArrayStore,
    NewArray {
        array: TypeRef,
    },
    Invoke {
        kind: InvokeKind,
        owner: ClassRef,
        name: Arc<str>,
        desc: MethodDescriptor,
    },
    New(ClassRef),
    Cast(TypeRef),
    BinOp(BinOpKind),
    UnOp(UnOpKind),
    /// `lcmp`/`fcmp*`/`dcmp*`: `args = [lhs, rhs]`, `ty = int`, `PURE`. The
    /// node exists only inside the lift of one `cmp`+`if<cond>` pair; `lift`
    /// rewrites the branch condition into a `BinOp` over the same operands, so
    /// a `Cmp` that still has a use at the end of `lift` is an escape and the
    /// method is refused (a comparison result is not a Java expression).
    Cmp {
        kind: CmpKind,
    },
    InstanceOf(TypeRef),
    Length,
    MonitorEnter,
    MonitorExit,
    /// Merge at a control-flow join. `args` holds one `(predecessor, value)`
    /// per incoming edge. The same node merges local-variable versions and
    /// operand-stack slots; `convert` lowers it to a synthetic local with one
    /// assignment per predecessor edge.
    Lambda(Arc<LambdaBody>),
    MethodRef(Arc<MethodRefInfo>),
    Phi(Vec<(BlockId, ValueId)>),
}

/// A recognized lambda call site. `params` are the SAM parameters in the
/// nested body's `VarTable`; `markers` carries the `FLAG_MARKERS` list, which
/// `convert` turns into the print-only `TypeRef::Intersection` cast. `anon` is
/// `Some` only for the ADR 0008 §6 tier 2 anonymous-class fallback.
#[derive(Clone, Debug)]
pub(crate) struct LambdaBody {
    pub params: Vec<LocalId>,
    pub body: Body,
    pub markers: Vec<ClassRef>,
    pub anon: Option<ErasedSam>,
}

/// Tier 2 (ADR 0008 §6): a call site whose `FLAG_BRIDGES` list cannot be
/// expressed by lambda syntax, rendered as an anonymous class instead. `name`
/// is the bootstrap `invokedName` (the SAM method name) and `desc` the erased
/// `samMethodType`; the anonymous method must spell that erased signature, not
/// `instantiatedMethodType`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ErasedSam {
    pub name: Arc<str>,
    pub desc: MethodDescriptor,
}

#[derive(Clone, Debug)]
pub(crate) struct MethodRefInfo {
    pub form: MethodRefForm,
    pub owner: ClassRef,
    pub name: Arc<str>,
    pub desc: MethodDescriptor,
    pub markers: Vec<ClassRef>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MethodRefForm {
    Type,
    Ctor,
    Bound,
    Super,
}

impl MethodRefForm {
    pub(crate) fn dump_name(self) -> &'static str {
        match self {
            MethodRefForm::Type => "type",
            MethodRefForm::Ctor => "ctor",
            MethodRefForm::Bound => "bound",
            MethodRefForm::Super => "super",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ValueArena {
    pub values: Vec<Value>,
    pub uses: Vec<u32>,
}

impl ValueArena {
    pub(crate) fn push(&mut self, value: Value) -> ValueId {
        let id = ValueId(self.values.len() as u32);
        self.values.push(value);
        self.uses.push(0);
        id
    }

    pub(crate) fn get(&self, id: ValueId) -> Option<&Value> {
        self.values.get(id.0 as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::EffectMask;

    #[test]
    fn sync_is_an_inline_barrier() {
        assert!(EffectMask::SYNC.move_barrier());
        assert!(EffectMask::CALLS.move_barrier());
        assert!(!EffectMask::READS.move_barrier());
        assert_eq!(EffectMask::SYNC.dump_names(), vec!["sync"]);
        assert_eq!(
            (EffectMask::SYNC | EffectMask::MAY_THROW).dump_names(),
            vec!["may_throw", "sync"]
        );
    }
}
