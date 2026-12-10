//! IR-A construction for straight-line methods.

use smallvec::SmallVec;

use crate::diag::{Budget, DiagCode};
use crate::ir::cfg::{Block, BlockId, Cfg, Term};
use crate::ir::table::{TypeTable, TypeVarId, VarInfo, VarTable};
use crate::ir::value::{
    CtorHead, CtorTarget, EffectMask, InvokeKind, LocalId, Value, ValueArena, ValueId, ValueOp,
};
use crate::model::{
    AccessFlags, BinOpKind, ClassFile, ClassRef, CodeView, Constant, Instr, Instruction,
    MethodInfo, Primitive, TypeRef,
};

#[derive(Clone, Debug)]
pub(crate) struct LiftOutput {
    pub cfg: Cfg,
    pub values: ValueArena,
    pub types: TypeTable,
    pub vars: VarTable,
    pub ctor_head: Option<CtorHead>,
}

#[derive(Clone, Debug)]
pub(crate) struct LiftError {
    pub code: DiagCode,
    pub bci: Option<u32>,
    pub message: String,
    pub ctor_head: Option<CtorHead>,
}

impl LiftError {
    fn new(code: DiagCode, bci: Option<u32>, message: impl Into<String>) -> Self {
        Self {
            code,
            bci,
            message: message.into(),
            ctor_head: None,
        }
    }

    fn with_head(mut self, head: &Option<CtorHead>) -> Self {
        self.ctor_head = head.clone();
        self
    }
}

pub(crate) fn lift(
    class: &ClassFile,
    method: &MethodInfo,
    budget: &Budget,
) -> Result<LiftOutput, LiftError> {
    let Some(code) = &method.code else {
        return Err(LiftError::new(
            DiagCode::UnsupportedBytecode,
            None,
            "method has no Code attribute",
        ));
    };
    if code.code_len > budget.max_method_bytes {
        return Err(LiftError::new(
            DiagCode::MethodTooLarge,
            None,
            format!(
                "code length {} exceeds max_method_bytes {}",
                code.code_len, budget.max_method_bytes
            ),
        ));
    }

    let mut lifter = Lifter::new(class, method, code);
    let mut ctor_head = None;
    for (index, instruction) in code.instrs.iter().enumerate() {
        if let Err(error) = lifter.step(instruction, &mut ctor_head) {
            return Err(error.with_head(&ctor_head));
        }
        if lifter.term.is_some() && index + 1 != code.instrs.len() {
            return Err(LiftError::new(
                DiagCode::UnsupportedBytecode,
                Some(instruction.pc),
                "unreachable instructions after a return or throw",
            )
            .with_head(&ctor_head));
        }
    }
    let term = match lifter.term.take() {
        Some(term) => term,
        None => {
            return Err(LiftError::new(
                DiagCode::UnsupportedBytecode,
                code.instrs.last().map(|instruction| instruction.pc),
                "method has no final return or throw",
            )
            .with_head(&ctor_head))
        }
    };

    lifter.finish(term, ctor_head)
}

struct Lifter<'a> {
    class: &'a ClassFile,
    method: &'a MethodInfo,
    code: &'a CodeView,
    values: ValueArena,
    types: TypeTable,
    vars: VarTable,
    stack: Vec<ValueId>,
    current_local: Vec<Option<LocalId>>,
    term: Option<Term>,
}

impl<'a> Lifter<'a> {
    fn new(class: &'a ClassFile, method: &'a MethodInfo, code: &'a CodeView) -> Self {
        let mut types = TypeTable::default();
        let mut vars = VarTable::default();
        let slots = usize::from(code.max_locals.max(1));
        let mut current_local = vec![None; slots];
        let this_type = types.add_resolved(TypeRef::Class(class.this_class.clone()));

        if !method.flags.contains(AccessFlags::STATIC) {
            let local = LocalId::new(0, 0);
            let lvt = lvt_for(code, 0, 0);
            vars.insert(VarInfo {
                local,
                name: lvt.map(|entry| entry.name.clone()),
                ty: this_type,
                decl_bci: None,
                range: lvt_range(lvt),
                is_param: false,
                is_this: true,
                synthetic: false,
            });
            if let Some(slot) = current_local.get_mut(0) {
                *slot = Some(local);
            }
        }

        let mut slot = if method.flags.contains(AccessFlags::STATIC) {
            0
        } else {
            1
        };
        for (index, param) in method.desc.params.iter().enumerate() {
            let ty = types.add_resolved(param.clone());
            let local = LocalId::new(slot, 0);
            let lvt = lvt_for(code, slot, 0);
            vars.insert(VarInfo {
                local,
                name: lvt.map(|entry| entry.name.clone()),
                ty,
                decl_bci: None,
                range: lvt_range(lvt),
                is_param: true,
                is_this: false,
                synthetic: false,
            });
            if let Some(entry) = current_local.get_mut(usize::from(slot)) {
                *entry = Some(local);
            }
            slot = slot.saturating_add(param.slot_width());
            let _ = index;
        }

        Self {
            class,
            method,
            code,
            values: ValueArena::default(),
            types,
            vars,
            stack: Vec::new(),
            current_local,
            term: None,
        }
    }

    fn step(
        &mut self,
        instruction: &Instruction,
        ctor_head: &mut Option<CtorHead>,
    ) -> Result<(), LiftError> {
        let bci = instruction.pc;
        match &instruction.op {
            Instr::Nop => {}
            Instr::AconstNull => {
                let ty = self.types.add(TypeRef::Unknown, TypeRef::object());
                self.push(
                    ValueOp::Const(Constant::Null),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Iconst(value) => {
                let ty = self.types.add_resolved(TypeRef::int());
                self.push(
                    ValueOp::Const(Constant::Int(*value)),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Lconst(value) => {
                let ty = self.types.add_resolved(TypeRef::Primitive(Primitive::Long));
                self.push(
                    ValueOp::Const(Constant::Long(*value)),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Fconst(value) => {
                let ty = self
                    .types
                    .add_resolved(TypeRef::Primitive(Primitive::Float));
                self.push(
                    ValueOp::Const(Constant::Float(*value)),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Dconst(value) => {
                let ty = self
                    .types
                    .add_resolved(TypeRef::Primitive(Primitive::Double));
                self.push(
                    ValueOp::Const(Constant::Double(*value)),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Ldc(constant) => {
                if matches!(constant, Constant::StringRaw(_)) {
                    return Err(LiftError::new(
                        DiagCode::Unrepresentable,
                        Some(bci),
                        "string constant is not representable in source",
                    ));
                }
                let ty = self.constant_type(constant);
                self.push(
                    ValueOp::Const(constant.clone()),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Load { slot, ty: hint } => {
                let local = self.current_local(*slot).ok_or_else(|| {
                    LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(bci),
                        format!("read of uninitialized local slot {slot}"),
                    )
                })?;
                let ty = self
                    .vars
                    .get(local)
                    .map(|info| self.types.resolved(info.ty))
                    .filter(|ty| !ty.is_unknown())
                    .unwrap_or_else(|| hint.clone());
                let ty = self.types.add_resolved(ty);
                self.push(
                    ValueOp::LocalGet(local),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Store { slot, ty: hint } => {
                let value = self.pop(Some(bci))?;
                let stored = self.value_type(value);
                let next_pc = bci.saturating_add(instruction.len);
                let declared = self
                    .lvt_type(*slot, next_pc)
                    .or_else(|| self.lvt_type(*slot, bci))
                    .unwrap_or_else(|| {
                        if stored.is_unknown() || stored.is_void() {
                            hint.clone()
                        } else {
                            stored
                        }
                    });
                self.store_local(*slot, value, declared, bci, next_pc);
            }
            Instr::Iinc { slot, incr } => {
                let local = self.current_local(*slot).ok_or_else(|| {
                    LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(bci),
                        format!("increment of uninitialized local slot {slot}"),
                    )
                })?;
                let int_ty = self.types.add_resolved(TypeRef::int());
                // `iinc` is an abstract read-add-write; it does not touch the
                // operand stack, so these nodes are created without pushing.
                let read = self.create(
                    ValueOp::LocalGet(local),
                    SmallVec::new(),
                    int_ty,
                    bci,
                    EffectMask::PURE,
                );
                let amount = self.create(
                    ValueOp::Const(Constant::Int(i32::from(*incr))),
                    SmallVec::new(),
                    int_ty,
                    bci,
                    EffectMask::PURE,
                );
                let sum = self.create(
                    ValueOp::BinOp(BinOpKind::Add),
                    SmallVec::from_slice(&[read, amount]),
                    int_ty,
                    bci,
                    EffectMask::PURE,
                );
                self.store_local(
                    *slot,
                    sum,
                    TypeRef::int(),
                    bci,
                    bci.saturating_add(instruction.len),
                );
            }
            Instr::Pop => {
                self.pop(Some(bci))?;
            }
            Instr::Pop2 => {
                if self.is_category2(self.peek(Some(bci))?) {
                    self.pop(Some(bci))?;
                } else {
                    self.pop(Some(bci))?;
                    self.pop(Some(bci))?;
                }
            }
            Instr::Dup => {
                let value = self.peek(Some(bci))?;
                self.stack.push(value);
            }
            Instr::DupX1 => {
                let v1 = self.pop(Some(bci))?;
                let v2 = self.pop(Some(bci))?;
                self.stack.push(v1);
                self.stack.push(v2);
                self.stack.push(v1);
            }
            Instr::DupX2 => {
                let v1 = self.pop(Some(bci))?;
                let v2 = self.pop(Some(bci))?;
                if self.is_category2(v2) {
                    self.stack.push(v1);
                    self.stack.push(v2);
                    self.stack.push(v1);
                } else {
                    let v3 = self.pop(Some(bci))?;
                    self.stack.push(v1);
                    self.stack.push(v3);
                    self.stack.push(v2);
                    self.stack.push(v1);
                }
            }
            Instr::Dup2 => {
                let v1 = self.peek(Some(bci))?;
                if self.is_category2(v1) {
                    self.stack.push(v1);
                } else {
                    let a = self.pop(Some(bci))?;
                    let b = self.pop(Some(bci))?;
                    self.stack.push(b);
                    self.stack.push(a);
                    self.stack.push(b);
                    self.stack.push(a);
                }
            }
            Instr::Dup2X1 => {
                let v1 = self.peek(Some(bci))?;
                if self.is_category2(v1) {
                    let v1 = self.pop(Some(bci))?;
                    let v2 = self.pop(Some(bci))?;
                    self.stack.push(v1);
                    self.stack.push(v2);
                    self.stack.push(v1);
                } else {
                    let v1 = self.pop(Some(bci))?;
                    let v2 = self.pop(Some(bci))?;
                    let v3 = self.pop(Some(bci))?;
                    self.stack.push(v2);
                    self.stack.push(v1);
                    self.stack.push(v3);
                    self.stack.push(v2);
                    self.stack.push(v1);
                }
            }
            Instr::Dup2X2 => {
                let v1 = self.peek(Some(bci))?;
                if self.is_category2(v1) {
                    let v1 = self.pop(Some(bci))?;
                    let v2 = self.pop(Some(bci))?;
                    self.stack.push(v1);
                    self.stack.push(v2);
                    self.stack.push(v1);
                } else {
                    let v1 = self.pop(Some(bci))?;
                    let v2 = self.pop(Some(bci))?;
                    if self.is_category2(v2) {
                        let v3 = self.pop(Some(bci))?;
                        self.stack.push(v2);
                        self.stack.push(v1);
                        self.stack.push(v3);
                        self.stack.push(v2);
                        self.stack.push(v1);
                    } else {
                        let v3 = self.pop(Some(bci))?;
                        let v4 = self.pop(Some(bci))?;
                        self.stack.push(v2);
                        self.stack.push(v1);
                        self.stack.push(v4);
                        self.stack.push(v3);
                        self.stack.push(v2);
                        self.stack.push(v1);
                    }
                }
            }
            Instr::Swap => {
                let v1 = self.pop(Some(bci))?;
                let v2 = self.pop(Some(bci))?;
                self.stack.push(v1);
                self.stack.push(v2);
            }
            Instr::BinOp(op) => {
                let rhs = self.pop(Some(bci))?;
                let lhs = self.pop(Some(bci))?;
                let ty = self.value_type(lhs);
                let effects = if matches!(op, BinOpKind::Div | BinOpKind::Rem) {
                    EffectMask::MAY_THROW
                } else {
                    EffectMask::PURE
                };
                let ty = self.types.add_resolved(ty);
                self.push(
                    ValueOp::BinOp(*op),
                    SmallVec::from_slice(&[lhs, rhs]),
                    ty,
                    bci,
                    effects,
                );
            }
            Instr::UnOp(op) => {
                let value = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(self.value_type(value));
                self.push(
                    ValueOp::UnOp(*op),
                    SmallVec::from_slice(&[value]),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Convert { to } => {
                let value = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(to.clone());
                self.push(
                    ValueOp::Cast(to.clone()),
                    SmallVec::from_slice(&[value]),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Narrow { to } => {
                let value = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(TypeRef::int());
                self.push(
                    ValueOp::Cast(TypeRef::Primitive(*to)),
                    SmallVec::from_slice(&[value]),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::FieldGet {
                owner,
                name,
                desc,
                is_static,
            } => {
                let args = if *is_static {
                    SmallVec::new()
                } else {
                    let target = self.pop(Some(bci))?;
                    SmallVec::from_slice(&[target])
                };
                let ty = self.types.add_resolved(desc.clone());
                self.push(
                    ValueOp::FieldGet {
                        owner: owner.clone(),
                        name: name.clone(),
                        desc: desc.clone(),
                        is_static: *is_static,
                    },
                    args,
                    ty,
                    bci,
                    EffectMask::READS,
                );
            }
            Instr::FieldPut {
                owner,
                name,
                desc,
                is_static,
            } => {
                let value = self.pop(Some(bci))?;
                let args = if *is_static {
                    SmallVec::from_slice(&[value])
                } else {
                    let target = self.pop(Some(bci))?;
                    SmallVec::from_slice(&[target, value])
                };
                let ty = self.types.add_resolved(TypeRef::void());
                self.create(
                    ValueOp::FieldPut {
                        owner: owner.clone(),
                        name: name.clone(),
                        desc: desc.clone(),
                        is_static: *is_static,
                    },
                    args,
                    ty,
                    bci,
                    EffectMask::WRITES | EffectMask::MAY_THROW,
                );
            }
            Instr::ArrayLoad { elem } => {
                let index = self.pop(Some(bci))?;
                let array = self.pop(Some(bci))?;
                let ty = match elem {
                    TypeRef::Unknown => self
                        .value_type(array)
                        .element()
                        .cloned()
                        .unwrap_or(TypeRef::object()),
                    other => other.clone(),
                };
                let ty = self.types.add_resolved(ty);
                self.push(
                    ValueOp::ArrayLoad,
                    SmallVec::from_slice(&[array, index]),
                    ty,
                    bci,
                    EffectMask::READS | EffectMask::MAY_THROW,
                );
            }
            Instr::ArrayStore => {
                let value = self.pop(Some(bci))?;
                let index = self.pop(Some(bci))?;
                let array = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(TypeRef::void());
                self.create(
                    ValueOp::ArrayStore,
                    SmallVec::from_slice(&[array, index, value]),
                    ty,
                    bci,
                    EffectMask::WRITES | EffectMask::MAY_THROW,
                );
            }
            Instr::NewArray { array, given } => {
                let count = usize::from(*given);
                if count == 0 || count > usize::from(array.rank()) {
                    return Err(LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(bci),
                        format!(
                            "array creation gives {count} dimensions for rank {}",
                            array.rank()
                        ),
                    ));
                }
                let mut dims = self.pop_many(count, bci)?;
                dims.reverse();
                let ty = self.types.add_resolved(array.clone());
                self.push(
                    ValueOp::NewArray {
                        array: array.clone(),
                    },
                    SmallVec::from_vec(dims),
                    ty,
                    bci,
                    EffectMask::MAY_THROW,
                );
            }
            Instr::ArrayLength => {
                let array = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(TypeRef::int());
                self.push(
                    ValueOp::Length,
                    SmallVec::from_slice(&[array]),
                    ty,
                    bci,
                    EffectMask::READS | EffectMask::MAY_THROW,
                );
            }
            Instr::New(owner) => {
                let ty = self.types.add_resolved(TypeRef::Class(owner.clone()));
                self.push(
                    ValueOp::New(owner.clone()),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::MAY_THROW,
                );
            }
            Instr::Invoke {
                kind,
                owner,
                name,
                desc,
            } => {
                let mut args = self.pop_many(desc.params.len(), bci)?;
                args.reverse();
                if *kind != InvokeKind::Static {
                    let receiver = self.pop(Some(bci))?;
                    if *kind == InvokeKind::Special
                        && &**name == "<init>"
                        && ctor_head.is_none()
                        && self.is_this_receiver(receiver)
                        && (owner == &self.class.this_class
                            || self.class.super_class.as_ref() == Some(owner))
                    {
                        let target = if owner == &self.class.this_class {
                            CtorTarget::This
                        } else {
                            CtorTarget::Super
                        };
                        let mut head_args = SmallVec::<[ValueId; 4]>::new();
                        head_args.extend(args.iter().copied());
                        *ctor_head = Some(CtorHead {
                            target,
                            args: head_args.into_vec(),
                        });
                        return Ok(());
                    }
                    let mut invoke_args = SmallVec::<[ValueId; 4]>::new();
                    invoke_args.push(receiver);
                    invoke_args.extend(args.iter().copied());
                    // `new + dup + <init>` is folded into the invoke value:
                    // the value is the created object, so it takes the
                    // receiver's type instead of the descriptor's `void`.
                    let folded_new = *kind == InvokeKind::Special
                        && &**name == "<init>"
                        && matches!(
                            self.values.get(receiver).map(|value| &value.op),
                            Some(ValueOp::New(_))
                        );
                    let ty = match self.values.get(receiver) {
                        Some(value) if folded_new => value.ty,
                        _ => self.types.add_resolved(desc.ret.clone()),
                    };
                    let invoke = self.create(
                        ValueOp::Invoke {
                            kind: *kind,
                            owner: owner.clone(),
                            name: name.clone(),
                            desc: desc.clone(),
                        },
                        invoke_args,
                        ty,
                        bci,
                        EffectMask::CALLS,
                    );
                    if !desc.ret.is_void() {
                        self.stack.push(invoke);
                    }
                    if *kind == InvokeKind::Special && &**name == "<init>" {
                        // Fold `new + dup + <init>` into the invoke value: the
                        // duplicate object reference on the stack becomes the
                        // invocation's result, so the new expression has one
                        // definition site. The dedicated `new_object` pass
                        // later owns richer shapes.
                        for entry in &mut self.stack {
                            if *entry == receiver {
                                *entry = invoke;
                            }
                        }
                    }
                } else {
                    let ty = self.types.add_resolved(desc.ret.clone());
                    let result = self.create(
                        ValueOp::Invoke {
                            kind: *kind,
                            owner: owner.clone(),
                            name: name.clone(),
                            desc: desc.clone(),
                        },
                        SmallVec::from_vec(args),
                        ty,
                        bci,
                        EffectMask::CALLS,
                    );
                    if !desc.ret.is_void() {
                        self.stack.push(result);
                    }
                }
            }
            Instr::CheckCast(target) => {
                let value = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(target.clone());
                self.push(
                    ValueOp::Cast(target.clone()),
                    SmallVec::from_slice(&[value]),
                    ty,
                    bci,
                    EffectMask::MAY_THROW,
                );
            }
            Instr::InstanceOf(target) => {
                let value = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(TypeRef::boolean());
                self.push(
                    ValueOp::InstanceOf(target.clone()),
                    SmallVec::from_slice(&[value]),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::MonitorEnter | Instr::MonitorExit => {
                let lock = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(TypeRef::void());
                let op = if matches!(instruction.op, Instr::MonitorEnter) {
                    ValueOp::MonitorEnter
                } else {
                    ValueOp::MonitorExit
                };
                self.create(
                    op,
                    SmallVec::from_slice(&[lock]),
                    ty,
                    bci,
                    EffectMask::SYNC | EffectMask::MAY_THROW,
                );
            }
            Instr::Return => {
                let value = if self.method.desc.ret.is_void() {
                    None
                } else {
                    Some(self.pop(Some(bci))?)
                };
                if !self.stack.is_empty() {
                    return Err(LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(bci),
                        format!(
                            "operand stack is not empty at return ({} values left)",
                            self.stack.len()
                        ),
                    ));
                }
                self.term = Some(Term::Return(value));
            }
            Instr::Throw => {
                let value = self.pop(Some(bci))?;
                if !self.stack.is_empty() {
                    return Err(LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(bci),
                        format!(
                            "operand stack is not empty at throw ({} values left)",
                            self.stack.len()
                        ),
                    ));
                }
                self.term = Some(Term::Throw(value));
            }
            Instr::Branch => {
                return Err(self.unsupported(bci, "conditional branches are not supported yet"))
            }
            Instr::Goto => return Err(self.unsupported(bci, "goto is not supported yet")),
            Instr::Switch => return Err(self.unsupported(bci, "switch is not supported yet")),
            Instr::Jsr => return Err(self.unsupported(bci, "jsr is not supported")),
            Instr::Ret => return Err(self.unsupported(bci, "ret is not supported")),
            Instr::InvokeDynamic => {
                return Err(self.unsupported(bci, "invokedynamic is not supported yet"))
            }
            Instr::Unrepresentable(what) => {
                return Err(LiftError::new(
                    DiagCode::Unrepresentable,
                    Some(bci),
                    format!("{what} is not representable in source"),
                ))
            }
            Instr::Unsupported(what) => {
                return Err(self.unsupported(bci, format!("{what} is not supported")))
            }
        }
        Ok(())
    }

    fn finish(mut self, term: Term, ctor_head: Option<CtorHead>) -> Result<LiftOutput, LiftError> {
        if self.code.handlers.is_empty() {
            // Straight-line path only. A method with handlers is rejected in
            // the control-flow milestone; the check lives here (rather than in
            // `lift`) so a constructor head discovered above survives for
            // `convert::ctor_stub`.
        } else {
            return Err(LiftError::new(
                DiagCode::UnsupportedBytecode,
                self.code.handlers.first().map(|handler| handler.start_pc),
                "exception tables are not supported yet",
            )
            .with_head(&ctor_head));
        }
        let body = BlockId(1);
        let entry = BlockId(0);
        let exit = BlockId(2);
        let blocks = vec![
            Block {
                id: entry,
                start_pc: 0,
                end_pc: 0,
                stack_in: Vec::new(),
                term: Term::Goto(body),
                succ: SmallVec::new(),
                pred: SmallVec::new(),
            },
            Block {
                id: body,
                start_pc: 0,
                end_pc: self.code.code_len,
                stack_in: Vec::new(),
                term,
                succ: SmallVec::new(),
                pred: SmallVec::new(),
            },
            Block {
                id: exit,
                start_pc: self.code.code_len,
                end_pc: self.code.code_len,
                stack_in: Vec::new(),
                term: Term::Return(None),
                succ: SmallVec::new(),
                pred: SmallVec::new(),
            },
        ];
        let cfg = Cfg::new(blocks, Vec::new(), entry, exit);
        self.recompute_uses(&cfg, ctor_head.as_ref());
        Ok(LiftOutput {
            cfg,
            values: self.values,
            types: self.types,
            vars: self.vars,
            ctor_head,
        })
    }

    fn recompute_uses(&mut self, cfg: &Cfg, ctor_head: Option<&CtorHead>) {
        let extra: Vec<ValueId> = ctor_head.map(|head| head.args.clone()).unwrap_or_default();
        self.values.uses = crate::analysis::compute_uses(cfg, &self.values, &extra);
    }

    fn unsupported(&self, bci: u32, message: impl Into<String>) -> LiftError {
        LiftError::new(DiagCode::UnsupportedBytecode, Some(bci), message)
    }

    fn constant_type(&mut self, constant: &Constant) -> TypeVarId {
        match constant {
            Constant::Int(_) => self.types.add_resolved(TypeRef::int()),
            Constant::Long(_) => self.types.add_resolved(TypeRef::Primitive(Primitive::Long)),
            Constant::Float(_) => self
                .types
                .add_resolved(TypeRef::Primitive(Primitive::Float)),
            Constant::Double(_) => self
                .types
                .add_resolved(TypeRef::Primitive(Primitive::Double)),
            Constant::String(_) | Constant::StringUtf16(_) => self
                .types
                .add_resolved(TypeRef::Class(ClassRef::new("java/lang/String"))),
            Constant::Class(_) => self
                .types
                .add_resolved(TypeRef::Class(ClassRef::new("java/lang/Class"))),
            Constant::Null => self.types.add(TypeRef::Unknown, TypeRef::object()),
            Constant::StringRaw(_) => self.types.add(TypeRef::Unknown, TypeRef::object()),
            Constant::Char(_) => self.types.add_resolved(TypeRef::Primitive(Primitive::Char)),
            Constant::Boolean(_) => self.types.add_resolved(TypeRef::boolean()),
        }
    }

    fn value_type(&self, value: ValueId) -> TypeRef {
        self.values
            .get(value)
            .map(|value| self.types.resolved(value.ty))
            .unwrap_or(TypeRef::Unknown)
    }

    fn push(
        &mut self,
        op: ValueOp,
        args: SmallVec<[ValueId; 4]>,
        ty: TypeVarId,
        bci: u32,
        effects: EffectMask,
    ) -> ValueId {
        let id = self.create(op, args, ty, bci, effects);
        self.stack.push(id);
        id
    }

    fn create(
        &mut self,
        op: ValueOp,
        args: SmallVec<[ValueId; 4]>,
        ty: TypeVarId,
        bci: u32,
        effects: EffectMask,
    ) -> ValueId {
        self.values.push(Value {
            op,
            args,
            ty,
            bci,
            def_block: BlockId(1),
            effects,
        })
    }

    fn pop(&mut self, bci: Option<u32>) -> Result<ValueId, LiftError> {
        self.stack.pop().ok_or_else(|| {
            LiftError::new(
                DiagCode::UnsupportedBytecode,
                bci,
                "operand stack underflow",
            )
        })
    }

    fn peek(&self, bci: Option<u32>) -> Result<ValueId, LiftError> {
        self.stack.last().copied().ok_or_else(|| {
            LiftError::new(
                DiagCode::UnsupportedBytecode,
                bci,
                "operand stack underflow",
            )
        })
    }

    fn pop_many(&mut self, count: usize, bci: u32) -> Result<Vec<ValueId>, LiftError> {
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            values.push(self.pop(Some(bci))?);
        }
        Ok(values)
    }

    fn is_category2(&self, value: ValueId) -> bool {
        matches!(
            self.value_type(value),
            TypeRef::Primitive(Primitive::Long | Primitive::Double)
        )
    }

    fn is_this_receiver(&self, value: ValueId) -> bool {
        matches!(
            self.values.get(value).map(|value| &value.op),
            Some(ValueOp::LocalGet(local)) if local.slot == 0 && local.version == 0
        )
    }

    fn current_local(&self, slot: u16) -> Option<LocalId> {
        self.current_local.get(usize::from(slot)).copied().flatten()
    }

    fn store_local(&mut self, slot: u16, value: ValueId, ty: TypeRef, bci: u32, next_pc: u32) {
        let next_version = self
            .current_local(slot)
            .map(|local| local.version.saturating_add(1))
            .unwrap_or(0);
        let local = LocalId::new(slot, next_version);
        let lvt = lvt_for(self.code, slot, next_pc).or_else(|| lvt_for(self.code, slot, bci));
        let ty = self.types.add_resolved(ty);
        if self.vars.index_of(local).is_none() {
            self.vars.insert(VarInfo {
                local,
                name: lvt.map(|entry| entry.name.clone()),
                ty,
                decl_bci: Some(bci),
                range: lvt_range(lvt),
                is_param: false,
                is_this: false,
                synthetic: false,
            });
        }
        if let Some(entry) = self.current_local.get_mut(usize::from(slot)) {
            *entry = Some(local);
        }
        self.values.push(Value {
            op: ValueOp::LocalPut(local),
            args: SmallVec::from_slice(&[value]),
            ty: self.types.add_resolved(TypeRef::void()),
            bci,
            def_block: BlockId(1),
            effects: EffectMask::WRITES,
        });
    }

    fn lvt_type(&self, slot: u16, bci: u32) -> Option<TypeRef> {
        lvt_for(self.code, slot, bci).map(|entry| entry.ty.clone())
    }
}

fn lvt_for(code: &CodeView, slot: u16, bci: u32) -> Option<&crate::model::LocalVarEntry> {
    code.lvt.iter().find(|entry| {
        entry.slot == slot
            && entry.start_pc <= bci
            && bci < entry.start_pc.saturating_add(entry.length)
    })
}

fn lvt_range(entry: Option<&crate::model::LocalVarEntry>) -> Option<(u32, u32)> {
    entry.map(|entry| (entry.start_pc, entry.start_pc.saturating_add(entry.length)))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::convert;
    use crate::diag::Budget;
    use crate::ir::body::{Body, ExprKind, LValue, Stmt};
    use crate::model::{
        AccessFlags, ClassFile, CodeView, Instruction, LocalVarEntry, MethodDescriptor,
    };
    use crate::passes;
    use crate::structure::{self, StructureOutput};

    fn instruction(pc: u32, op: Instr) -> Instruction {
        Instruction { pc, len: 1, op }
    }

    fn method(name: &str, desc: &str, flags: AccessFlags, code: CodeView) -> MethodInfo {
        MethodInfo {
            flags,
            name: Arc::from(name),
            desc: MethodDescriptor::parse(desc).expect("test descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: Some(code),
        }
    }

    fn class(method: MethodInfo) -> ClassFile {
        ClassFile {
            major: 52,
            access: AccessFlags::PUBLIC,
            this_class: ClassRef::new("T"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: vec![Arc::new(method)],
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    fn convert_for(class: &ClassFile, method: &MethodInfo) -> (LiftOutput, StructureOutput, Body) {
        let lifted = lift(class, method, &Budget::default()).expect("lift");
        let structured = structure::structure(&lifted.cfg);
        let mut body = convert::convert(
            &lifted.cfg,
            &lifted.values,
            &lifted.types,
            &lifted.vars,
            &structured.arena,
            lifted.ctor_head.as_ref(),
        )
        .expect("convert");
        passes::pipeline(&mut body, class);
        (lifted, structured, body)
    }

    #[test]
    fn lift_records_uses_def_block_and_bci() {
        let int = TypeRef::int();
        let code = CodeView {
            max_stack: 2,
            max_locals: 2,
            code_len: 8,
            instrs: vec![
                instruction(
                    0,
                    Instr::Load {
                        slot: 0,
                        ty: int.clone(),
                    },
                ),
                instruction(1, Instr::Iconst(1)),
                instruction(2, Instr::BinOp(BinOpKind::Add)),
                instruction(
                    3,
                    Instr::Store {
                        slot: 1,
                        ty: int.clone(),
                    },
                ),
                instruction(
                    4,
                    Instr::Load {
                        slot: 1,
                        ty: int.clone(),
                    },
                ),
                instruction(
                    5,
                    Instr::Load {
                        slot: 1,
                        ty: int.clone(),
                    },
                ),
                instruction(6, Instr::BinOp(BinOpKind::Add)),
                instruction(7, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: vec![
                LocalVarEntry {
                    slot: 0,
                    name: Arc::from("x"),
                    ty: int.clone(),
                    start_pc: 0,
                    length: 8,
                },
                LocalVarEntry {
                    slot: 1,
                    name: Arc::from("y"),
                    ty: int.clone(),
                    start_pc: 4,
                    length: 4,
                },
            ],
            lvtt: Vec::new(),
        };
        let method = method("f", "(I)I", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        assert_eq!(lifted.values.values.len(), 7);
        assert_eq!(lifted.values.uses, vec![1, 1, 1, 0, 1, 1, 1]);
        for value in &lifted.values.values {
            assert_eq!(value.def_block, BlockId(1));
        }
        let bcis: Vec<u32> = lifted.values.values.iter().map(|value| value.bci).collect();
        assert_eq!(bcis, vec![0, 1, 2, 3, 4, 5, 6]);
        assert!(matches!(lifted.values.values[3].op, ValueOp::LocalPut(_)));
        assert_eq!(lifted.ctor_head, None);

        let (_, structured, body) = convert_for(&class, &method);
        assert_eq!(structured.stats.regions, 2);
        assert_eq!(
            body.vars
                .get(LocalId::new(1, 0))
                .and_then(|info| info.name.as_deref()),
            Some("y")
        );
        match &body.root {
            Stmt::Seq(stmts) => {
                assert_eq!(stmts.len(), 2);
                assert!(matches!(stmts[0], Stmt::VarDecl { .. }));
                assert!(matches!(stmts[1], Stmt::Return(Some(_))));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn field_put_becomes_an_assignment() {
        let code = CodeView {
            max_stack: 2,
            max_locals: 1,
            code_len: 4,
            instrs: vec![
                instruction(
                    0,
                    Instr::Load {
                        slot: 0,
                        ty: TypeRef::object(),
                    },
                ),
                instruction(1, Instr::Iconst(1)),
                instruction(
                    2,
                    Instr::FieldPut {
                        owner: ClassRef::new("T"),
                        name: Arc::from("f"),
                        desc: TypeRef::int(),
                        is_static: false,
                    },
                ),
                instruction(3, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
        };
        let method = method("set", "()V", AccessFlags::empty(), code);
        let class = class(method.clone());
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => {
                assert_eq!(stmts.len(), 2);
                match &stmts[0] {
                    Stmt::Assign {
                        target:
                            LValue::Field {
                                name, is_static, ..
                            },
                        value,
                    } => {
                        assert_eq!(&**name, "f");
                        assert!(!is_static);
                        assert!(matches!(value.kind, ExprKind::Const(Constant::Int(1))));
                    }
                    other => panic!("unexpected statement: {other:?}"),
                }
                assert!(matches!(stmts[1], Stmt::Return(None)));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn array_store_becomes_an_assignment() {
        let code = CodeView {
            max_stack: 3,
            max_locals: 1,
            code_len: 6,
            instrs: vec![
                instruction(0, Instr::Iconst(2)),
                instruction(
                    1,
                    Instr::NewArray {
                        array: TypeRef::Array(Box::new(TypeRef::int()), 1),
                        given: 1,
                    },
                ),
                instruction(2, Instr::Iconst(0)),
                instruction(3, Instr::Iconst(5)),
                instruction(4, Instr::ArrayStore),
                instruction(5, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
        };
        let method = method("a", "()V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => {
                assert!(matches!(
                    stmts.first(),
                    Some(Stmt::Assign {
                        target: LValue::Array { .. },
                        ..
                    })
                ));
                assert!(matches!(stmts.last(), Some(Stmt::Return(None))));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn monitors_are_translated_before_emit() {
        let code = CodeView {
            max_stack: 1,
            max_locals: 1,
            code_len: 6,
            instrs: vec![
                instruction(
                    0,
                    Instr::Load {
                        slot: 0,
                        ty: TypeRef::object(),
                    },
                ),
                instruction(1, Instr::MonitorEnter),
                instruction(
                    2,
                    Instr::Load {
                        slot: 0,
                        ty: TypeRef::object(),
                    },
                ),
                instruction(3, Instr::MonitorExit),
                instruction(4, Instr::Nop),
                instruction(5, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
        };
        let method = method("m", "()V", AccessFlags::empty(), code);
        let class = class(method.clone());
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => {
                assert!(matches!(stmts.first(), Some(Stmt::MonitorEnter(_))));
                assert!(matches!(stmts.get(1), Some(Stmt::MonitorExit(_))));
                assert!(matches!(stmts.last(), Some(Stmt::Return(None))));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn iinc_writes_a_local_without_leaving_a_stack_value() {
        let int = TypeRef::int();
        let code = CodeView {
            max_stack: 1,
            max_locals: 1,
            code_len: 2,
            instrs: vec![
                instruction(0, Instr::Iinc { slot: 0, incr: 1 }),
                instruction(1, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: vec![LocalVarEntry {
                slot: 0,
                name: Arc::from("x"),
                ty: int,
                start_pc: 0,
                length: 2,
            }],
            lvtt: Vec::new(),
        };
        let method = method("inc", "(I)V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        assert!(lifted
            .cfg
            .block(BlockId(1))
            .is_some_and(|block| { matches!(block.term, Term::Return(None)) }));
        assert_eq!(lifted.values.values.len(), 4);
        assert_eq!(lifted.values.uses, vec![1, 1, 1, 0]);
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => {
                assert!(matches!(stmts.first(), Some(Stmt::VarDecl { .. })));
                assert!(matches!(stmts.last(), Some(Stmt::Return(None))));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn multi_dimension_array_keeps_dimension_order() {
        let array = TypeRef::Array(Box::new(TypeRef::int()), 2);
        let code = CodeView {
            max_stack: 2,
            max_locals: 1,
            code_len: 5,
            instrs: vec![
                instruction(0, Instr::Iconst(2)),
                instruction(1, Instr::Iconst(3)),
                instruction(2, Instr::NewArray { array, given: 2 }),
                instruction(3, Instr::Pop),
                instruction(4, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
        };
        let method = method("arr", "()V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        let new_array = lifted
            .values
            .values
            .iter()
            .find(|value| matches!(value.op, ValueOp::NewArray { .. }))
            .expect("array value");
        assert_eq!(new_array.args.len(), 2);
        assert_eq!(lifted.values.values[new_array.args[0].0 as usize].bci, 0);
        assert_eq!(lifted.values.values[new_array.args[1].0 as usize].bci, 1);
    }

    #[test]
    fn branch_is_a_method_level_rejection() {
        let code = CodeView {
            max_stack: 1,
            max_locals: 1,
            code_len: 2,
            instrs: vec![instruction(0, Instr::Branch), instruction(1, Instr::Return)],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
        };
        let method = method("b", "()V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let error = lift(&class, &method, &Budget::default()).expect_err("branch must fail");
        assert_eq!(error.code, DiagCode::UnsupportedBytecode);
        assert_eq!(error.bci, Some(0));
    }

    #[test]
    fn constructor_head_is_captured() {
        let code = CodeView {
            max_stack: 1,
            max_locals: 1,
            code_len: 3,
            instrs: vec![
                instruction(
                    0,
                    Instr::Load {
                        slot: 0,
                        ty: TypeRef::object(),
                    },
                ),
                instruction(
                    1,
                    Instr::Invoke {
                        kind: InvokeKind::Special,
                        owner: ClassRef::new("java/lang/Object"),
                        name: Arc::from("<init>"),
                        desc: MethodDescriptor::parse("()V").expect("descriptor"),
                    },
                ),
                instruction(2, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
        };
        let method = method("<init>", "()V", AccessFlags::PUBLIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        let head = lifted.ctor_head.as_ref().expect("head");
        assert_eq!(head.target, CtorTarget::Super);
        assert!(head.args.is_empty());
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => {
                assert!(matches!(
                    stmts.first(),
                    Some(Stmt::CtorCall {
                        target: CtorTarget::Super,
                        ..
                    })
                ));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn malformed_string_constant_is_unrepresentable() {
        let code = CodeView {
            max_stack: 1,
            max_locals: 0,
            code_len: 2,
            instrs: vec![
                instruction(
                    0,
                    Instr::Ldc(Constant::StringRaw(Arc::from(
                        vec![0x80u8].into_boxed_slice(),
                    ))),
                ),
                instruction(1, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
        };
        let method = method("bad", "()V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let error = lift(&class, &method, &Budget::default()).expect_err("malformed string");
        assert_eq!(error.code, DiagCode::Unrepresentable);
        assert_eq!(error.bci, Some(0));
    }

    #[test]
    fn static_field_read_and_write_are_translated() {
        let field = |bci: u32, put: bool| {
            instruction(
                bci,
                if put {
                    Instr::FieldPut {
                        owner: ClassRef::new("T"),
                        name: Arc::from("counter"),
                        desc: TypeRef::int(),
                        is_static: true,
                    }
                } else {
                    Instr::FieldGet {
                        owner: ClassRef::new("T"),
                        name: Arc::from("counter"),
                        desc: TypeRef::int(),
                        is_static: true,
                    }
                },
            )
        };
        let code = CodeView {
            max_stack: 1,
            max_locals: 0,
            code_len: 6,
            instrs: vec![
                field(0, false),
                instruction(1, Instr::Iconst(1)),
                instruction(2, Instr::BinOp(BinOpKind::Add)),
                field(3, true),
                field(4, false),
                instruction(5, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
        };
        let method = method("bump", "()I", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        let put = lifted
            .values
            .values
            .iter()
            .find(|value| {
                matches!(
                    value.op,
                    ValueOp::FieldPut {
                        is_static: true,
                        ..
                    }
                )
            })
            .expect("static field put");
        assert_eq!(put.args.len(), 1);
        assert_eq!(put.bci, 3);
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => {
                match stmts.first() {
                    Some(Stmt::Assign {
                        target:
                            LValue::Field {
                                name,
                                is_static: true,
                                target: None,
                                ..
                            },
                        value,
                    }) => {
                        assert_eq!(&**name, "counter");
                        assert!(matches!(
                            &value.kind,
                            ExprKind::BinOp {
                                op: BinOpKind::Add,
                                lhs,
                                rhs
                            } if matches!(lhs.kind, ExprKind::FieldGet { is_static: true, .. })
                                && matches!(rhs.kind, ExprKind::Const(Constant::Int(1)))
                        ));
                    }
                    other => panic!("unexpected first statement: {other:?}"),
                }
                match stmts.last() {
                    Some(Stmt::Return(Some(value))) => {
                        assert!(matches!(
                            value.kind,
                            ExprKind::FieldGet {
                                is_static: true,
                                ..
                            }
                        ));
                    }
                    other => panic!("unexpected last statement: {other:?}"),
                }
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn instance_field_read_keeps_this_as_the_target() {
        let code = CodeView {
            max_stack: 1,
            max_locals: 1,
            code_len: 3,
            instrs: vec![
                instruction(
                    0,
                    Instr::Load {
                        slot: 0,
                        ty: TypeRef::object(),
                    },
                ),
                instruction(
                    1,
                    Instr::FieldGet {
                        owner: ClassRef::new("T"),
                        name: Arc::from("value"),
                        desc: TypeRef::int(),
                        is_static: false,
                    },
                ),
                instruction(2, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
        };
        let method = method("getValue", "()I", AccessFlags::empty(), code);
        let class = class(method.clone());
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => match stmts.last() {
                Some(Stmt::Return(Some(value))) => match &value.kind {
                    ExprKind::FieldGet {
                        target: Some(target),
                        name,
                        is_static: false,
                        ..
                    } => {
                        assert_eq!(&**name, "value");
                        assert!(matches!(
                            &target.kind,
                            ExprKind::Local(local) if local.slot == 0 && local.version == 0
                        ));
                    }
                    other => panic!("unexpected field read: {other:?}"),
                },
                other => panic!("unexpected last statement: {other:?}"),
            },
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn object_creation_value_is_typed_as_the_created_class() {
        let code = CodeView {
            max_stack: 2,
            max_locals: 1,
            code_len: 5,
            instrs: vec![
                instruction(0, Instr::New(ClassRef::new("T"))),
                instruction(1, Instr::Dup),
                instruction(
                    2,
                    Instr::Invoke {
                        kind: InvokeKind::Special,
                        owner: ClassRef::new("T"),
                        name: Arc::from("<init>"),
                        desc: MethodDescriptor::parse("()V").expect("descriptor"),
                    },
                ),
                instruction(
                    3,
                    Instr::Store {
                        slot: 0,
                        ty: TypeRef::object(),
                    },
                ),
                instruction(4, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
        };
        let method = method("make", "()V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        let created = lifted
            .values
            .values
            .iter()
            .find(|value| {
                matches!(
                    &value.op,
                    ValueOp::Invoke { kind: InvokeKind::Special, name, .. } if &**name == "<init>"
                )
            })
            .expect("constructor invoke");
        assert_eq!(
            lifted.types.resolved(created.ty),
            TypeRef::Class(ClassRef::new("T"))
        );
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => match stmts.first() {
                Some(Stmt::VarDecl {
                    init: Some(init), ..
                }) => match &init.kind {
                    ExprKind::Invoke {
                        kind: InvokeKind::Special,
                        name,
                        args,
                        ..
                    } => {
                        assert_eq!(&**name, "<init>");
                        assert!(matches!(
                            args.first().map(|arg| &arg.kind),
                            Some(ExprKind::New(class)) if class.as_str() == "T"
                        ));
                    }
                    other => panic!("unexpected initializer: {other:?}"),
                },
                other => panic!("unexpected first statement: {other:?}"),
            },
            other => panic!("unexpected root: {other:?}"),
        }
    }
}
