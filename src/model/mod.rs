//! The classfile vocabulary. `classfile` is the only module that reads
//! `cafebabe`; everything above this module sees owned metadata only.

pub(crate) mod constant;
pub(crate) mod ctx;
pub(crate) mod descriptor;
pub(crate) mod nest_plan;
pub(crate) mod shapes;
pub(crate) mod signature;
pub(crate) mod synthetic;
pub(crate) mod unit_plan;

use std::sync::Arc;

use bitflags::bitflags;

pub(crate) use constant::{format_constant, zero_value, Constant};
pub(crate) use ctx::Ctx;
pub(crate) use ctx::{BudgetKind, CodeLookup, CodeUnresolved, EnclosingInfo, Failure};
pub(crate) use descriptor::{
    class_name_to_type, is_identifier, parse_field_descriptor, ClassRef, MethodDescriptor,
    Primitive, TypeRef,
};
pub(crate) use nest_plan::{is_local_like, nest_plan, type_has_local_like, NestLevel, NestPlan};
pub(crate) use signature::SignatureRef;
#[allow(unused_imports)]
pub(crate) use synthetic::{
    AccessorDisposition, AccessorShape, MemberKey, MethodDecision, SyntheticFamily, SyntheticPlan,
};
#[allow(unused_imports)]
pub(crate) use unit_plan::{Placement, UnitPlan};

bitflags! {
    /// Union of class, field, inner-class and method flags. The same bit means
    /// different things on different declarations; the renderer picks the
    /// keyword by declaration kind.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub(crate) struct AccessFlags: u16 {
        const PUBLIC = 0x0001;
        const PRIVATE = 0x0002;
        const PROTECTED = 0x0004;
        const STATIC = 0x0008;
        const FINAL = 0x0010;
        const SUPER = 0x0020;
        const SYNCHRONIZED = 0x0020;
        const OPEN = 0x0020;
        const BRIDGE = 0x0040;
        const VOLATILE = 0x0040;
        const VARARGS = 0x0080;
        const TRANSIENT = 0x0080;
        const NATIVE = 0x0100;
        const INTERFACE = 0x0200;
        const ABSTRACT = 0x0400;
        const STRICT = 0x0800;
        const SYNTHETIC = 0x1000;
        const ANNOTATION = 0x2000;
        const ENUM = 0x4000;
        const MODULE = 0x8000;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum BinOpKind {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    UShr,
    /// Comparison predicates. They only appear as `If` conditions and as
    /// operands of the short-circuit operators, never as statement values.
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    LogicalAnd,
    LogicalOr,
}

impl BinOpKind {
    pub(crate) fn symbol(self) -> &'static str {
        match self {
            BinOpKind::Add => "+",
            BinOpKind::Sub => "-",
            BinOpKind::Mul => "*",
            BinOpKind::Div => "/",
            BinOpKind::Rem => "%",
            BinOpKind::And => "&",
            BinOpKind::Or => "|",
            BinOpKind::Xor => "^",
            BinOpKind::Shl => "<<",
            BinOpKind::Shr => ">>",
            BinOpKind::UShr => ">>>",
            BinOpKind::Eq => "==",
            BinOpKind::Ne => "!=",
            BinOpKind::Lt => "<",
            BinOpKind::Le => "<=",
            BinOpKind::Gt => ">",
            BinOpKind::Ge => ">=",
            BinOpKind::LogicalAnd => "&&",
            BinOpKind::LogicalOr => "||",
        }
    }

    pub(crate) fn dump_name(self) -> &'static str {
        match self {
            BinOpKind::Add => "add",
            BinOpKind::Sub => "sub",
            BinOpKind::Mul => "mul",
            BinOpKind::Div => "div",
            BinOpKind::Rem => "rem",
            BinOpKind::And => "and",
            BinOpKind::Or => "or",
            BinOpKind::Xor => "xor",
            BinOpKind::Shl => "shl",
            BinOpKind::Shr => "shr",
            BinOpKind::UShr => "ushr",
            BinOpKind::Eq => "eq",
            BinOpKind::Ne => "ne",
            BinOpKind::Lt => "lt",
            BinOpKind::Le => "le",
            BinOpKind::Gt => "gt",
            BinOpKind::Ge => "ge",
            BinOpKind::LogicalAnd => "logical-and",
            BinOpKind::LogicalOr => "logical-or",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum UnOpKind {
    Neg,
    Not,
}

/// The five `long`/`float`/`double` comparison opcodes. The result is an `int`
/// sign (`-1`/`0`/`1`) that only a following `if<cond>` reads; the `L`/`G`
/// suffix is the NaN result, which is why the kind is part of the fact and not
/// just the operand type. `CmpKind::Long` has no NaN case.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum CmpKind {
    /// `lcmp`: sign of `lhs - rhs`, never NaN.
    Long,
    /// `fcmpl` / `dcmpl`: NaN compares as `-1` (`less`).
    FloatL,
    /// `fcmpg` / `dcmpg`: NaN compares as `1` (`greater`).
    FloatG,
    DoubleL,
    DoubleG,
}

impl CmpKind {
    pub(crate) fn dump_name(self) -> &'static str {
        match self {
            CmpKind::Long => "cmp-long",
            CmpKind::FloatL => "cmp-float-l",
            CmpKind::FloatG => "cmp-float-g",
            CmpKind::DoubleL => "cmp-double-l",
            CmpKind::DoubleG => "cmp-double-g",
        }
    }
}

/// JVM conditional branch predicates. `target` is the branch-taken edge.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum CondKind {
    Eq,
    Ne,
    Lt,
    Ge,
    Gt,
    Le,
    ICmpEq,
    ICmpNe,
    ICmpLt,
    ICmpGe,
    ICmpGt,
    ICmpLe,
    ACmpEq,
    ACmpNe,
    IsNull,
    NonNull,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum InvokeKind {
    Static,
    Virtual,
    Special,
    Interface,
    /// The bootstrap is boxed to keep `InvokeKind` (and every `ExprKind`)
    /// small; the shape is otherwise the contract's `BootstrapRef` by value.
    Dynamic {
        bootstrap: Box<BootstrapRef>,
    },
}

impl InvokeKind {
    pub(crate) fn dump_name(&self) -> &'static str {
        match self {
            InvokeKind::Static => "static",
            InvokeKind::Virtual => "virtual",
            InvokeKind::Special => "special",
            InvokeKind::Interface => "interface",
            InvokeKind::Dynamic { .. } => "dynamic",
        }
    }

    pub(crate) fn is_static_like(&self) -> bool {
        matches!(self, InvokeKind::Static | InvokeKind::Dynamic { .. })
    }
}

/// `REF_*` reference kinds of a `CONSTANT_MethodHandle` (JVMS 4.4.8). Field
/// kinds are not part of the vocabulary: a field handle can never be a
/// lambda `implMethod` (ADR 0008 §1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RefKind {
    InvokeStatic,
    InvokeVirtual,
    InvokeSpecial,
    InvokeInterface,
    NewInvokeSpecial,
}

impl RefKind {
    pub(crate) fn dump_name(self) -> &'static str {
        match self {
            RefKind::InvokeStatic => "invokestatic",
            RefKind::InvokeVirtual => "invokevirtual",
            RefKind::InvokeSpecial => "invokespecial",
            RefKind::InvokeInterface => "invokeinterface",
            RefKind::NewInvokeSpecial => "newinvokespecial",
        }
    }
}

/// `implMethod` key of an `invokedynamic` lambda site (ADR 0020 §2): the owner,
/// name and descriptor of the synthetic method a lambda body lives in. The plan
/// keeps these keys instead of the method bodies that carry them.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) struct ImplMethod {
    pub owner: ClassRef,
    pub name: Arc<str>,
    /// Rendered descriptor; the key compares textually.
    pub desc: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct MethodHandleRef {
    pub kind: RefKind,
    pub owner: ClassRef,
    pub name: Arc<str>,
    pub desc: MethodDescriptor,
}

/// The three `LambdaMetafactory` bootstrap arguments plus the generic literal
/// vocabulary. `Other` covers argument kinds v0.1 does not model (field
/// handles, long/float/double literals); such a bootstrap is never recognized
/// as a lambda call site.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum BootstrapArg {
    MethodType(MethodDescriptor),
    MethodHandle(MethodHandleRef),
    Class(ClassRef),
    Int(i32),
    String(Arc<str>),
    Other,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct BootstrapRef {
    pub owner: ClassRef,
    pub name: Arc<str>,
    pub desc: MethodDescriptor,
    pub args: Vec<BootstrapArg>,
}

#[derive(Clone, Debug)]
pub(crate) struct FieldInfo {
    pub flags: AccessFlags,
    pub name: Arc<str>,
    pub desc: TypeRef,
    #[allow(dead_code)]
    pub signature: Option<SignatureRef>,
    pub constant: Option<Constant>,
}

#[derive(Clone, Debug)]
pub(crate) struct MethodInfo {
    pub flags: AccessFlags,
    pub name: Arc<str>,
    pub desc: MethodDescriptor,
    #[allow(dead_code)]
    pub signature: Option<SignatureRef>,
    #[allow(dead_code)]
    pub exceptions: Vec<ClassRef>,
    pub code: Option<CodeView>,
}

#[derive(Clone, Debug)]
pub(crate) struct CodeView {
    #[allow(dead_code)]
    pub max_stack: u16,
    pub max_locals: u16,
    pub code_len: u32,
    pub instrs: Vec<Instruction>,
    pub handlers: Vec<HandlerView>,
    pub lvt: Vec<LocalVarEntry>,
    #[allow(dead_code)]
    pub lvtt: Vec<LocalVarTypeEntry>,
    /// `StackMapTable` frames, soft evidence only (ADR 0002 §2). Missing or
    /// malformed frames are not an error; the table is simply empty.
    pub frames: Vec<StackMapFrame>,
}

#[derive(Clone, Debug)]
pub(crate) struct StackMapFrame {
    pub offset: u32,
    pub locals: Vec<FrameEntry>,
    pub stack: Vec<FrameType>,
}

impl StackMapFrame {
    /// Reference type at a local slot, if the frame names one. `Long`/`Double`
    /// entries occupy two slots and map to `None` like the other primitives.
    pub(crate) fn local(&self, slot: u16) -> Option<&FrameType> {
        let mut cursor = 0u16;
        for entry in &self.locals {
            if cursor == slot {
                return Some(&entry.ty);
            }
            cursor = cursor.saturating_add(u16::from(entry.slots));
        }
        None
    }
}

#[derive(Clone, Debug)]
pub(crate) enum FrameType {
    /// Primitive, uninitialized, or top: no reference evidence.
    Other,
    /// `null` is compatible with any reference declaration.
    Null,
    /// Reference evidence, already decoded at the classfile boundary (ADR
    /// 0031 decision one): `Object_variable_info` names a `CONSTANT_Class`,
    /// which may be an array class (`[I`, `[Ljava/lang/String;`), so this is a
    /// `TypeRef` and never a `ClassRef` that still carries a descriptor.
    Object(TypeRef),
}

#[derive(Clone, Debug)]
pub(crate) struct FrameEntry {
    pub ty: FrameType,
    pub slots: u8,
}

#[derive(Clone, Debug)]
pub(crate) struct Instruction {
    pub pc: u32,
    /// Number of bytes in the original instruction, derived from adjacent
    /// offsets by the adapter.
    #[allow(dead_code)]
    pub len: u32,
    pub op: Instr,
}

#[derive(Clone, Debug)]
pub(crate) struct HandlerView {
    pub start_pc: u32,
    #[allow(dead_code)]
    pub end_pc: u32,
    #[allow(dead_code)]
    pub handler_pc: u32,
    #[allow(dead_code)]
    pub catch_type: Option<ClassRef>,
}

#[derive(Clone, Debug)]
pub(crate) struct LocalVarEntry {
    pub slot: u16,
    pub name: Arc<str>,
    pub ty: TypeRef,
    pub start_pc: u32,
    pub length: u32,
}

/// Jump table of a `tableswitch`/`lookupswitch`. `cases` is sorted by key and
/// the keys are unique; every target and `default` is an absolute code offset
/// (the adapter resolves the relative jump offsets).
#[derive(Clone, Debug)]
pub(crate) struct SwitchTable {
    pub cases: Vec<(i32, i32)>,
    pub default: i32,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct LocalVarTypeEntry {
    pub slot: u16,
    pub name: Arc<str>,
    pub signature: SignatureRef,
    pub start_pc: u32,
    pub length: u32,
}

/// Straight-line bytecode vocabulary. Control-flow opcodes are kept as
/// explicit variants so `lift` can reject them with a precise `bci`; later
/// milestones replace the rejection with CFG construction.
#[derive(Clone, Debug)]
pub(crate) enum Instr {
    Nop,
    AconstNull,
    Iconst(i32),
    Lconst(i64),
    Fconst(f32),
    Dconst(f64),
    Ldc(Constant),
    Load {
        slot: u16,
        ty: TypeRef,
    },
    Store {
        slot: u16,
        ty: TypeRef,
    },
    Iinc {
        slot: u16,
        incr: i16,
    },
    Pop,
    Pop2,
    Dup,
    DupX1,
    DupX2,
    Dup2,
    Dup2X1,
    Dup2X2,
    Swap,
    BinOp(BinOpKind),
    UnOp(UnOpKind),
    /// Widening/narrowing primitive conversion (`i2l`, `i2f`, ...). `to` is
    /// the JVM result type; `int`-narrowing (`i2b`/`i2c`/`i2s`) stays int and
    /// is represented as `Narrow`.
    Convert {
        to: TypeRef,
    },
    Narrow {
        to: Primitive,
    },
    /// `lcmp` / `fcmpl` / `fcmpg` / `dcmpl` / `dcmpg`. Pushes an `int` sign that
    /// javac only ever feeds to a following `if<cond>`; `lift` folds the pair
    /// back into one source comparison (see `lift::cmp_predicate`).
    Cmp(CmpKind),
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
    ArrayLoad {
        elem: TypeRef,
    },
    ArrayStore,
    NewArray {
        array: TypeRef,
        given: u8,
    },
    ArrayLength,
    New(ClassRef),
    Invoke {
        kind: InvokeKind,
        owner: ClassRef,
        name: Arc<str>,
        desc: MethodDescriptor,
    },
    CheckCast(TypeRef),
    InstanceOf(TypeRef),
    MonitorEnter,
    MonitorExit,
    Return,
    Throw,
    Branch {
        kind: CondKind,
        target: i32,
    },
    Goto(i32),
    /// `tableswitch`/`lookupswitch`; both opcodes carry the same fact, only
    /// the encoding differs, so `lift` sees one shape (ADR 0003).
    Switch(SwitchTable),
    Jsr,
    Ret,
    InvokeDynamic {
        name: Arc<str>,
        desc: MethodDescriptor,
        bootstrap: BootstrapRef,
    },
    /// Valid Java 8 bytecode whose source form is not expressible in v0.1
    /// (for example a `MethodHandle` constant loaded by `ldc`).
    Unrepresentable(&'static str),
    Unsupported(&'static str),
}

#[derive(Clone, Debug)]
pub(crate) struct InnerClassEntry {
    pub inner: ClassRef,
    pub outer: Option<ClassRef>,
    pub inner_name: Option<Arc<str>>,
    #[allow(dead_code)]
    pub flags: AccessFlags,
}

#[derive(Clone, Debug)]
pub(crate) struct EnclosingMethod {
    #[allow(dead_code)]
    pub class: ClassRef,
    #[allow(dead_code)]
    pub method: Option<(Arc<str>, MethodDescriptor)>,
}

#[derive(Clone, Debug)]
pub(crate) struct ClassFile {
    #[allow(dead_code)]
    pub major: u16,
    pub access: AccessFlags,
    pub this_class: ClassRef,
    pub super_class: Option<ClassRef>,
    pub interfaces: Vec<ClassRef>,
    /// Generic class signature, print-only (ADR 0002 §11).
    pub signature: Option<SignatureRef>,
    pub fields: Vec<Arc<FieldInfo>>,
    pub methods: Vec<Arc<MethodInfo>>,
    pub inner_classes: Vec<InnerClassEntry>,
    pub enclosing: Option<EnclosingMethod>,
    #[allow(dead_code)]
    pub source_file: Option<Arc<str>>,
}

impl ClassFile {
    pub(crate) fn package(&self) -> Option<String> {
        self.this_class.package()
    }

    #[allow(dead_code)]
    pub(crate) fn field_info(&self, name: &str, desc: &TypeRef) -> Option<&Arc<FieldInfo>> {
        self.fields
            .iter()
            .find(|field| &*field.name == name && &field.desc == desc)
    }

    #[allow(dead_code)]
    pub(crate) fn method_info(
        &self,
        name: &str,
        desc: &MethodDescriptor,
    ) -> Option<&Arc<MethodInfo>> {
        self.methods
            .iter()
            .find(|method| &*method.name == name && &method.desc == desc)
    }
}
