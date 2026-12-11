//! Throwaway prototype for wayfinder ticket #55.
//!
//! Question: can an anonymous/local class body move back into its host method,
//! with the synthetic capture fields and parameters folded away, so the result
//! recompiles with javac 8 and behaves identically at runtime? What is the
//! smallest shape that works, and where is the boundary?
//!
//! The lifter is borrowed from the #15 straight-line prototype: one basic
//! block, no branches, no exceptions. That is enough for the question, because
//! class inlining and capture folding happen on expressions/statements, not on
//! CFG structure. `nest.rs` adds the metadata indexing and the folding rules.
//!
//! This is not product code. The output is a fixture corpus, compiled and run
//! by `check.sh`.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use cafebabe::attributes::{AttributeData, CodeData, LocalVariableEntry};
use cafebabe::bytecode::{Opcode, PrimitiveArrayType};
use cafebabe::constant_pool::{LiteralConstant, Loadable, MemberRef, ObjectArrayType};
use cafebabe::{ClassAccessFlags, FieldAccessFlags, MethodAccessFlags, MethodInfo};

use nest::{ClassPlan, InsertAt, LvtEntry, MethodPlan, NestedPlan, NestedStatus};

mod nest;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

struct Ctx {
    package: String,
    renames: HashMap<String, String>,
}

fn java_type(desc: &str, ctx: &Ctx) -> String {
    let mut rank = 0;
    let mut base = desc;
    while let Some(rest) = base.strip_prefix('[') {
        rank += 1;
        base = rest;
    }
    let suffix = "[]".repeat(rank);
    let primitive = match base {
        "I" => Some("int"),
        "J" => Some("long"),
        "F" => Some("float"),
        "D" => Some("double"),
        "Z" => Some("boolean"),
        "B" => Some("byte"),
        "C" => Some("char"),
        "S" => Some("short"),
        "V" => Some("void"),
        _ => None,
    };
    if let Some(p) = primitive {
        return format!("{p}{suffix}");
    }
    let binary = base
        .strip_prefix('L')
        .and_then(|s| s.strip_suffix(';'))
        .unwrap_or(base);
    format!("{}{suffix}", java_class(binary, ctx))
}

fn java_class(binary: &str, ctx: &Ctx) -> String {
    if let Some(name) = ctx.renames.get(binary) {
        return name.clone();
    }
    let (package, simple) = match binary.rsplit_once('/') {
        Some((p, s)) => (p.replace('/', "."), s.replace('$', ".")),
        None => (String::new(), binary.replace('$', ".")),
    };
    if package.is_empty() || package == ctx.package || package == "java.lang" {
        simple
    } else {
        format!("{package}.{simple}")
    }
}

fn base_desc(desc: &str) -> &str {
    let mut base = desc;
    while let Some(rest) = base.strip_prefix('[') {
        base = rest;
    }
    base
}

fn rank_of(desc: &str) -> usize {
    desc.chars().take_while(|c| *c == '[').count()
}

fn elem_desc(desc: &str) -> String {
    desc.strip_prefix('[').unwrap_or(desc).to_string()
}

fn width_of_ty(desc: &str) -> usize {
    // Only the primitive long/double take two slots; arrays of them are refs.
    match desc {
        "J" | "D" => 2,
        _ => 1,
    }
}

fn desc_end(bytes: &[u8], mut i: usize) -> usize {
    while bytes[i] == b'[' {
        i += 1;
    }
    if bytes[i] == b'L' {
        while bytes[i] != b';' {
            i += 1;
        }
        i + 1
    } else {
        i + 1
    }
}

/// Split a method descriptor into parameter descriptors and the return
/// descriptor (`None` for `void`). cafebabe keeps member-ref descriptors as
/// raw strings, so this is the only descriptor parsing the prototype needs.
fn parse_method_desc(desc: &str) -> (Vec<String>, Option<String>) {
    let bytes = desc.as_bytes();
    assert_eq!(bytes[0], b'(');
    let mut i = 1;
    let mut params = Vec::new();
    while bytes[i] != b')' {
        let start = i;
        i = desc_end(bytes, i);
        params.push(desc[start..i].to_string());
    }
    i += 1;
    if bytes[i] == b'V' {
        (params, None)
    } else {
        let start = i;
        let end = desc_end(bytes, i);
        (params, Some(desc[start..end].to_string()))
    }
}

fn primitive_array_desc(t: PrimitiveArrayType) -> String {
    format!(
        "[{}",
        match t {
            PrimitiveArrayType::Boolean => "Z",
            PrimitiveArrayType::Char => "C",
            PrimitiveArrayType::Float => "F",
            PrimitiveArrayType::Double => "D",
            PrimitiveArrayType::Byte => "B",
            PrimitiveArrayType::Short => "S",
            PrimitiveArrayType::Int => "I",
            PrimitiveArrayType::Long => "J",
        }
    )
}

fn object_array_desc(t: &ObjectArrayType) -> String {
    match t {
        ObjectArrayType::ArrayType(fd) => fd.to_string(),
        ObjectArrayType::BinaryName(name) => format!("L{name};"),
    }
}

// ---------------------------------------------------------------------------
// Values and events
// ---------------------------------------------------------------------------

type ValId = usize;

#[derive(Clone, Debug)]
enum ConstVal {
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Str(String),
    Class(String),
    Null,
}

impl ConstVal {
    fn ty(&self) -> String {
        match self {
            ConstVal::Int(_) => "I".to_string(),
            ConstVal::Long(_) => "J".to_string(),
            ConstVal::Float(_) => "F".to_string(),
            ConstVal::Double(_) => "D".to_string(),
            ConstVal::Str(_) => "Ljava/lang/String;".to_string(),
            ConstVal::Class(_) => "Ljava/lang/Class;".to_string(),
            ConstVal::Null => "Ljava/lang/Object;".to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BinKind {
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
}

impl BinKind {
    fn prec(self) -> u8 {
        match self {
            BinKind::Add | BinKind::Sub => 11,
            BinKind::Mul | BinKind::Div | BinKind::Rem => 12,
            BinKind::Shl | BinKind::Shr | BinKind::UShr => 10,
            BinKind::And => 7,
            BinKind::Xor => 6,
            BinKind::Or => 5,
        }
    }

    fn text(self) -> &'static str {
        match self {
            BinKind::Add => "+",
            BinKind::Sub => "-",
            BinKind::Mul => "*",
            BinKind::Div => "/",
            BinKind::Rem => "%",
            BinKind::And => "&",
            BinKind::Or => "|",
            BinKind::Xor => "^",
            BinKind::Shl => "<<",
            BinKind::Shr => ">>",
            BinKind::UShr => ">>>",
        }
    }

    fn non_assoc(self) -> bool {
        matches!(
            self,
            BinKind::Sub
                | BinKind::Div
                | BinKind::Rem
                | BinKind::Shl
                | BinKind::Shr
                | BinKind::UShr
        )
    }
}

#[derive(Clone, Debug)]
enum Op {
    Const(ConstVal),
    LocalGet {
        slot: u16,
        version: u32,
    },
    FieldGet {
        is_static: bool,
        owner: String,
        name: String,
    },
    ArrayLoad,
    Length,
    Invoke {
        owner: String,
        name: String,
        is_static: bool,
        params: Vec<String>,
    },
    New {
        owner: String,
        init: Option<Vec<ValId>>,
        params: Vec<String>,
    },
    /// A folded synthetic capture (left over from `this.val$x` / `this.this$0`).
    Capture(usize),

    NewArray,
    Cast(String),
    Bin(BinKind),
    Un,
    InstanceOf(String),
}

#[derive(Clone, Debug)]
struct Value {
    op: Op,
    args: Vec<ValId>,
    ty: String,
    bci: usize,
}

#[derive(Clone, Debug)]
enum EventKind {
    StoreLocal {
        slot: u16,
        value: ValId,
    },
    PutStatic {
        owner: String,
        name: String,
        desc: String,
        value: ValId,
    },
    PutField {
        target: ValId,
        name: String,
        desc: String,
        value: ValId,
    },
    ArrayStore {
        array: ValId,
        index: ValId,
        elem: String,
        value: ValId,
    },
    Call {
        value: ValId,
    },
    CtorChain {
        is_super: bool,
        args: Vec<ValId>,
        params: Vec<String>,
    },
    Return(Option<ValId>),
}

#[derive(Clone, Debug)]
struct Event {
    bci: usize,
    kind: EventKind,
}

#[derive(Clone, Debug)]
struct Lifted {
    values: Vec<Value>,
    events: Vec<Event>,
    warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// Stack simulation
// ---------------------------------------------------------------------------

struct Sim<'a> {
    values: Vec<Value>,
    stack: Vec<ValId>,
    events: Vec<Event>,
    slot_ty: Vec<Option<String>>,
    slot_version: Vec<u32>,
    slot_defined: Vec<bool>,
    lvt: &'a [&'a LocalVariableEntry<'a>],
    is_static: bool,
    warnings: Vec<String>,
}

impl<'a> Sim<'a> {
    fn new(max_locals: usize, lvt: &'a [&'a LocalVariableEntry<'a>], is_static: bool) -> Self {
        Sim {
            values: Vec::new(),
            stack: Vec::new(),
            events: Vec::new(),
            slot_ty: vec![None; max_locals],
            slot_version: vec![0; max_locals],
            slot_defined: vec![false; max_locals],
            lvt,
            is_static,
            warnings: Vec::new(),
        }
    }

    fn declare_slot(&mut self, slot: u16, ty: String) {
        let i = slot as usize;
        if i < self.slot_ty.len() {
            self.slot_ty[i] = Some(ty);
            self.slot_defined[i] = true;
        }
    }

    fn width(&self, id: ValId) -> usize {
        width_of_ty(&self.values[id].ty)
    }

    fn def(&mut self, op: Op, args: Vec<ValId>, ty: impl Into<String>, bci: usize) -> ValId {
        let id = self.values.len();
        self.values.push(Value {
            op,
            args,
            ty: ty.into(),
            bci,
        });
        id
    }

    fn push(&mut self, id: ValId) {
        self.stack.push(id);
    }

    fn pop(&mut self) -> Result<ValId, String> {
        self.stack
            .pop()
            .ok_or_else(|| "operand stack underflow".to_string())
    }

    fn pop2(&mut self) -> Result<Vec<ValId>, String> {
        let a = self.pop()?;
        let b = self.pop()?;
        Ok(vec![b, a])
    }

    fn local_load(&mut self, slot: u16, bci: usize) -> Result<ValId, String> {
        let i = slot as usize;
        if i >= self.slot_ty.len() || !self.slot_defined[i] {
            return Err(format!("read of undefined local slot {slot} at bci {bci}"));
        }
        let ty = self.slot_ty[i]
            .clone()
            .or_else(|| {
                self.lvt
                    .iter()
                    .find(|e| e.index == slot)
                    .map(|e| e.descriptor.to_string())
            })
            .unwrap_or_else(|| "I".to_string());
        let version = self.slot_version[i];
        Ok(self.def(Op::LocalGet { slot, version }, Vec::new(), ty, bci))
    }

    fn local_store(&mut self, slot: u16, value: ValId, bci: usize) -> Result<(), String> {
        let i = slot as usize;
        if i >= self.slot_ty.len() {
            return Err(format!(
                "store to local slot {slot} beyond max_locals at bci {bci}"
            ));
        }
        let version = self.slot_version[i] + 1;
        self.slot_version[i] = version;
        self.slot_defined[i] = true;
        if self.slot_ty[i].is_none() {
            self.slot_ty[i] = Some(self.values[value].ty.clone());
        }
        self.events.push(Event {
            bci,
            kind: EventKind::StoreLocal { slot, value },
        });
        Ok(())
    }

    fn discard(&mut self, value: ValId, bci: usize) {
        if matches!(self.values[value].op, Op::Invoke { .. }) {
            self.events.push(Event {
                bci,
                kind: EventKind::Call { value },
            });
        }
    }
}

fn lift<'a>(
    m: &'a MethodInfo<'a>,
    code: &'a CodeData<'a>,
    this_binary: &'a str,
) -> Result<Lifted, String> {
    let bytecode = code.bytecode.as_ref().ok_or("missing parsed bytecode")?;
    let lvt: Vec<&LocalVariableEntry> = code
        .attributes
        .iter()
        .find_map(|a| match &a.data {
            AttributeData::LocalVariableTable(entries) => Some(entries.iter().collect::<Vec<_>>()),
            _ => None,
        })
        .unwrap_or_default();

    let is_static = m.access_flags.contains(MethodAccessFlags::STATIC);
    let mut sim = Sim::new(code.max_locals as usize, &lvt, is_static);

    let mut slot: u16 = 0;
    if !is_static {
        sim.declare_slot(0, format!("L{this_binary};"));
        slot = 1;
    }
    for param in &m.descriptor.parameters {
        sim.declare_slot(slot, param.to_string());
        slot += width_of_ty(&param.to_string()) as u16;
    }

    for (bci, opcode) in &bytecode.opcodes {
        simulate(&mut sim, opcode, *bci, this_binary)?;
    }

    Ok(Lifted {
        values: sim.values,
        events: sim.events,
        warnings: sim.warnings,
    })
}

fn simulate(sim: &mut Sim, opcode: &Opcode, bci: usize, this_binary: &str) -> Result<(), String> {
    use Opcode::*;

    // Constants that need no stack input.
    let const_val = match opcode {
        IconstM1 => Some(ConstVal::Int(-1)),
        Iconst0 => Some(ConstVal::Int(0)),
        Iconst1 => Some(ConstVal::Int(1)),
        Iconst2 => Some(ConstVal::Int(2)),
        Iconst3 => Some(ConstVal::Int(3)),
        Iconst4 => Some(ConstVal::Int(4)),
        Iconst5 => Some(ConstVal::Int(5)),
        Bipush(v) => Some(ConstVal::Int(*v as i32)),
        Sipush(v) => Some(ConstVal::Int(*v as i32)),
        Lconst0 => Some(ConstVal::Long(0)),
        Lconst1 => Some(ConstVal::Long(1)),
        Fconst0 => Some(ConstVal::Float(0.0)),
        Fconst1 => Some(ConstVal::Float(1.0)),
        Fconst2 => Some(ConstVal::Float(2.0)),
        Dconst0 => Some(ConstVal::Double(0.0)),
        Dconst1 => Some(ConstVal::Double(1.0)),
        AconstNull => Some(ConstVal::Null),
        Ldc(l) | LdcW(l) | Ldc2W(l) => Some(const_from_loadable(l)?),
        _ => None,
    };
    if let Some(cv) = const_val {
        let ty = cv.ty();
        let id = sim.def(Op::Const(cv), Vec::new(), ty, bci);
        sim.push(id);
        return Ok(());
    }

    // Integer/float/long/double arithmetic and shifts. `pop2` already yields
    // the operands in [lhs, rhs] order.
    if let Some((kind, ty)) = binop_of(opcode) {
        let args = sim.pop2()?;
        let id = sim.def(Op::Bin(kind), args, ty, bci);
        sim.push(id);
        return Ok(());
    }

    match opcode {
        Nop => {}

        Iload(slot) | Fload(slot) | Dload(slot) | Lload(slot) | Aload(slot) => {
            let id = sim.local_load(*slot, bci)?;
            sim.push(id);
        }
        Istore(slot) | Fstore(slot) | Dstore(slot) | Lstore(slot) | Astore(slot) => {
            let value = sim.pop()?;
            sim.local_store(*slot, value, bci)?;
        }
        Iinc(slot, delta) => {
            let current = sim.local_load(*slot, bci)?;
            let k = sim.def(
                Op::Const(ConstVal::Int(*delta as i32)),
                Vec::new(),
                "I",
                bci,
            );
            let added = sim.def(Op::Bin(BinKind::Add), vec![current, k], "I", bci);
            sim.local_store(*slot, added, bci)?;
        }

        Ineg | Lneg | Fneg | Dneg => {
            let value = sim.pop()?;
            let ty = match opcode {
                Ineg => "I",
                Lneg => "J",
                Fneg => "F",
                _ => "D",
            };
            let id = sim.def(Op::Un, vec![value], ty, bci);
            sim.push(id);
        }

        I2b => cast(sim, "B", bci),
        I2c => cast(sim, "C", bci),
        I2s => cast(sim, "S", bci),
        I2l => cast(sim, "J", bci),
        I2f => cast(sim, "F", bci),
        I2d => cast(sim, "D", bci),
        L2i => cast(sim, "I", bci),
        L2f => cast(sim, "F", bci),
        L2d => cast(sim, "D", bci),
        F2i => cast(sim, "I", bci),
        F2l => cast(sim, "J", bci),
        F2d => cast(sim, "D", bci),
        D2i => cast(sim, "I", bci),
        D2l => cast(sim, "J", bci),
        D2f => cast(sim, "F", bci),

        Getstatic(m) => {
            let desc = m.name_and_type.descriptor.to_string();
            let id = sim.def(
                Op::FieldGet {
                    is_static: true,
                    owner: m.class_name.to_string(),
                    name: m.name_and_type.name.to_string(),
                },
                Vec::new(),
                desc,
                bci,
            );
            sim.push(id);
        }
        Getfield(m) => {
            let target = sim.pop()?;
            let desc = m.name_and_type.descriptor.to_string();
            let id = sim.def(
                Op::FieldGet {
                    is_static: false,
                    owner: m.class_name.to_string(),
                    name: m.name_and_type.name.to_string(),
                },
                vec![target],
                desc,
                bci,
            );
            sim.push(id);
        }
        Putstatic(m) => {
            let value = sim.pop()?;
            sim.events.push(Event {
                bci,
                kind: EventKind::PutStatic {
                    owner: m.class_name.to_string(),
                    name: m.name_and_type.name.to_string(),
                    desc: m.name_and_type.descriptor.to_string(),
                    value,
                },
            });
        }
        Putfield(m) => {
            let value = sim.pop()?;
            let target = sim.pop()?;
            sim.events.push(Event {
                bci,
                kind: EventKind::PutField {
                    target,
                    name: m.name_and_type.name.to_string(),
                    desc: m.name_and_type.descriptor.to_string(),
                    value,
                },
            });
        }

        Invokestatic(m) => invoke(sim, m, false, bci, this_binary)?,
        Invokevirtual(m) | Invokeinterface(m, _) => invoke(sim, m, true, bci, this_binary)?,
        Invokespecial(m) => {
            if m.name_and_type.name == "<init>" {
                let (params, _) = parse_method_desc(&m.name_and_type.descriptor);
                let mut args = Vec::new();
                for _ in &params {
                    args.push(sim.pop()?);
                }
                args.reverse();
                let receiver = sim.pop()?;
                if matches!(sim.values[receiver].op, Op::New { .. }) {
                    let mut init_params = Vec::new();
                    for param in &params {
                        init_params.push(param.clone());
                    }
                    if let Op::New { init, params, .. } = &mut sim.values[receiver].op {
                        *init = Some(args.clone());
                        *params = init_params;
                    }
                    // Init arguments become real uses of the new object. The
                    // duplicated copy left by `dup` stays on the stack; the
                    // receiver popped by <init> is consumed.
                    sim.values[receiver].args = args;
                } else if let Op::LocalGet {
                    slot: 0,
                    version: 0,
                } = sim.values[receiver].op
                {
                    if sim.is_static {
                        return Err("constructor chaining call inside a static method".to_string());
                    }
                    sim.events.push(Event {
                        bci,
                        kind: EventKind::CtorChain {
                            is_super: m.class_name != this_binary,
                            args,
                            params,
                        },
                    });
                    // `this` stays on stack? No: aload_0 pushed it, and the
                    // invokespecial consumed it.
                } else {
                    return Err(format!(
                        "<init> on a receiver that is neither `new` nor `this` (bci {bci})"
                    ));
                }
            } else {
                invoke(sim, m, true, bci, this_binary)?;
            }
        }
        Invokedynamic(_) => {
            return Err(format!(
                "invokedynamic (lambda / indy) unsupported at bci {bci}"
            ))
        }

        New(owner) => {
            let id = sim.def(
                Op::New {
                    owner: owner.to_string(),
                    init: None,
                    params: Vec::new(),
                },
                Vec::new(),
                format!("L{};", owner),
                bci,
            );
            sim.push(id);
        }
        Newarray(t) => {
            let count = sim.pop()?;
            let ty = primitive_array_desc(*t);
            let id = sim.def(Op::NewArray, vec![count], ty, bci);
            sim.push(id);
        }
        Anewarray(t) => {
            let count = sim.pop()?;
            let elem = object_array_desc(t);
            let ty = format!("[{elem}");
            let id = sim.def(Op::NewArray, vec![count], ty, bci);
            sim.push(id);
        }
        Multianewarray(t, dims) => {
            let mut args = Vec::new();
            for _ in 0..*dims {
                args.push(sim.pop()?);
            }
            args.reverse();
            let ty = object_array_desc(t);
            let id = sim.def(Op::NewArray, args, ty, bci);
            sim.push(id);
        }

        Iaload | Laload | Faload | Daload | Aaload | Baload | Caload | Saload => {
            let index = sim.pop()?;
            let array = sim.pop()?;
            let elem = {
                let t = &sim.values[array].ty;
                if t.starts_with('[') {
                    elem_desc(t)
                } else {
                    match opcode {
                        Laload => "J".to_string(),
                        Faload => "F".to_string(),
                        Daload => "D".to_string(),
                        Aaload => "Ljava/lang/Object;".to_string(),
                        _ => "I".to_string(),
                    }
                }
            };
            let id = sim.def(Op::ArrayLoad, vec![array, index], elem, bci);
            sim.push(id);
        }
        Iastore | Lastore | Fastore | Dastore | Aastore | Bastore | Castore | Sastore => {
            let value = sim.pop()?;
            let index = sim.pop()?;
            let array = sim.pop()?;
            let array_ty = sim.values[array].ty.clone();
            let elem = if array_ty.starts_with('[') {
                elem_desc(&array_ty)
            } else {
                sim.values[value].ty.clone()
            };
            sim.events.push(Event {
                bci,
                kind: EventKind::ArrayStore {
                    array,
                    index,
                    elem,
                    value,
                },
            });
        }
        Arraylength => {
            let array = sim.pop()?;
            let id = sim.def(Op::Length, vec![array], "I", bci);
            sim.push(id);
        }

        Checkcast(t) => {
            let value = sim.pop()?;
            let to = object_array_desc(t);
            let id = sim.def(Op::Cast(to.clone()), vec![value.clone()], to, bci);
            sim.push(id);
        }
        Instanceof(t) => {
            let value = sim.pop()?;
            let id = sim.def(Op::InstanceOf(object_array_desc(t)), vec![value], "Z", bci);
            sim.push(id);
        }

        Dup => dup(sim, "dup")?,
        Dup2 => dup(sim, "dup2")?,
        DupX1 => dup(sim, "dup_x1")?,
        DupX2 => dup(sim, "dup_x2")?,
        Dup2X1 => dup(sim, "dup2_x1")?,
        Dup2X2 => dup(sim, "dup2_x2")?,
        Swap => {
            let a = sim.pop()?;
            let b = sim.pop()?;
            sim.push(a);
            sim.push(b);
        }
        Pop => {
            let value = sim.pop()?;
            sim.discard(value, bci);
        }
        Pop2 => {
            let value = sim.pop()?;
            if sim.width(value) == 1 {
                let second = sim.pop()?;
                sim.discard(second, bci);
            }
            sim.discard(value, bci);
        }

        Ireturn | Lreturn | Freturn | Dreturn | Areturn => {
            let value = sim.pop()?;
            sim.events.push(Event {
                bci,
                kind: EventKind::Return(Some(value)),
            });
        }
        Return => {
            sim.events.push(Event {
                bci,
                kind: EventKind::Return(None),
            });
        }

        // Branches, switches, exceptions, monitors and anything else are
        // outside the straight-line gate.
        Goto(_) | Ifeq(_) | Ifne(_) | Iflt(_) | Ifge(_) | Ifgt(_) | Ifle(_) | IfIcmpeq(_)
        | IfIcmpne(_) | IfIcmplt(_) | IfIcmpge(_) | IfIcmpgt(_) | IfIcmple(_) | IfAcmpeq(_)
        | IfAcmpne(_) | Ifnull(_) | Ifnonnull(_) | Tableswitch(_) | Lookupswitch(_) | Jsr(_)
        | Ret(_) => return Err(format!("branching control flow at bci {bci}")),

        Athrow => return Err(format!("athrow at bci {bci} (no straight-line gate)")),
        Monitorenter | Monitorexit => return Err(format!("monitor at bci {bci}")),
        Dcmpg | Dcmpl | Fcmpg | Fcmpl | Lcmp => {
            return Err(format!(
                "comparison feed at bci {bci} (needs branch context)"
            ))
        }

        Breakpoint | Impdep1 | Impdep2 => return Err(format!("reserved opcode at bci {bci}")),

        other => return Err(format!("unsupported opcode {other:?} at bci {bci}")),
    }

    Ok(())
}

fn binop_of(opcode: &Opcode) -> Option<(BinKind, &'static str)> {
    use Opcode::*;
    Some(match opcode {
        Iadd => (BinKind::Add, "I"),
        Isub => (BinKind::Sub, "I"),
        Imul => (BinKind::Mul, "I"),
        Idiv => (BinKind::Div, "I"),
        Irem => (BinKind::Rem, "I"),
        Iand => (BinKind::And, "I"),
        Ior => (BinKind::Or, "I"),
        Ixor => (BinKind::Xor, "I"),
        Ishl => (BinKind::Shl, "I"),
        Ishr => (BinKind::Shr, "I"),
        Iushr => (BinKind::UShr, "I"),
        Ladd => (BinKind::Add, "J"),
        Lsub => (BinKind::Sub, "J"),
        Lmul => (BinKind::Mul, "J"),
        Ldiv => (BinKind::Div, "J"),
        Lrem => (BinKind::Rem, "J"),
        Land => (BinKind::And, "J"),
        Lor => (BinKind::Or, "J"),
        Lxor => (BinKind::Xor, "J"),
        Lshl => (BinKind::Shl, "J"),
        Lshr => (BinKind::Shr, "J"),
        Lushr => (BinKind::UShr, "J"),
        Fadd => (BinKind::Add, "F"),
        Fsub => (BinKind::Sub, "F"),
        Fmul => (BinKind::Mul, "F"),
        Fdiv => (BinKind::Div, "F"),
        Frem => (BinKind::Rem, "F"),
        Dadd => (BinKind::Add, "D"),
        Dsub => (BinKind::Sub, "D"),
        Dmul => (BinKind::Mul, "D"),
        Ddiv => (BinKind::Div, "D"),
        Drem => (BinKind::Rem, "D"),
        _ => return None,
    })
}

fn cast(sim: &mut Sim, to: &str, bci: usize) {
    let value = sim.pop().unwrap();
    let id = sim.def(Op::Cast(to.to_string()), vec![value], to, bci);
    sim.push(id);
}

fn const_from_loadable(loadable: &Loadable) -> Result<ConstVal, String> {
    match loadable {
        Loadable::LiteralConstant(LiteralConstant::Integer(v)) => Ok(ConstVal::Int(*v)),
        Loadable::LiteralConstant(LiteralConstant::Long(v)) => Ok(ConstVal::Long(*v)),
        Loadable::LiteralConstant(LiteralConstant::Float(v)) => Ok(ConstVal::Float(*v)),
        Loadable::LiteralConstant(LiteralConstant::Double(v)) => Ok(ConstVal::Double(*v)),
        Loadable::LiteralConstant(LiteralConstant::String(v)) => Ok(ConstVal::Str(v.to_string())),
        Loadable::LiteralConstant(LiteralConstant::StringBytes(_)) => {
            Err("StringBytes constant (CESU-8) unsupported".to_string())
        }
        Loadable::ClassInfo(name) => Ok(ConstVal::Class(name.to_string())),
        Loadable::MethodHandle(_) => Err("method-handle constant unsupported".to_string()),
        Loadable::MethodType(_) => Err("method-type constant unsupported".to_string()),
        Loadable::Dynamic(_) => Err("dynamic constant unsupported".to_string()),
    }
}

fn invoke(
    sim: &mut Sim,
    m: &MemberRef,
    has_receiver: bool,
    bci: usize,
    _this_binary: &str,
) -> Result<(), String> {
    let (params, ret) = parse_method_desc(&m.name_and_type.descriptor);
    let mut args = Vec::new();
    for _ in &params {
        args.push(sim.pop()?);
    }
    args.reverse();
    if has_receiver {
        let receiver = sim.pop()?;
        let mut all = vec![receiver];
        all.extend(args);
        let value = sim.def(
            Op::Invoke {
                owner: m.class_name.to_string(),
                name: m.name_and_type.name.to_string(),
                is_static: false,
                params: params.clone(),
            },
            all,
            ret.clone().unwrap_or_else(|| "V".to_string()),
            bci,
        );
        if ret.is_some() {
            sim.push(value);
        } else {
            sim.events.push(Event {
                bci,
                kind: EventKind::Call { value },
            });
        }
    } else {
        let value = sim.def(
            Op::Invoke {
                owner: m.class_name.to_string(),
                name: m.name_and_type.name.to_string(),
                is_static: true,
                params,
            },
            args,
            ret.clone().unwrap_or_else(|| "V".to_string()),
            bci,
        );
        if ret.is_some() {
            sim.push(value);
        } else {
            sim.events.push(Event {
                bci,
                kind: EventKind::Call { value },
            });
        }
    }
    Ok(())
}

fn dup(sim: &mut Sim, kind: &str) -> Result<(), String> {
    match kind {
        "dup" => {
            let a = *sim.stack.last().ok_or("dup on empty stack")?;
            sim.push(a);
        }
        "dup2" => {
            let a = sim.pop()?;
            if sim.width(a) == 2 {
                sim.push(a);
                sim.push(a);
            } else {
                let b = sim.pop()?;
                sim.push(b);
                sim.push(a);
                sim.push(b);
                sim.push(a);
            }
        }
        "dup_x1" => {
            let v1 = sim.pop()?;
            let v2 = sim.pop()?;
            sim.push(v1);
            sim.push(v2);
            sim.push(v1);
        }
        "dup_x2" => {
            let v1 = sim.pop()?;
            let v2 = sim.pop()?;
            if sim.width(v2) == 2 {
                sim.push(v1);
                sim.push(v2);
                sim.push(v1);
            } else {
                let v3 = sim.pop()?;
                sim.push(v1);
                sim.push(v3);
                sim.push(v2);
                sim.push(v1);
            }
        }
        "dup2_x1" => {
            let v1 = sim.pop()?;
            if sim.width(v1) == 2 {
                let v2 = sim.pop()?;
                sim.push(v1);
                sim.push(v2);
                sim.push(v1);
            } else {
                let v2 = sim.pop()?;
                let v3 = sim.pop()?;
                sim.push(v2);
                sim.push(v1);
                sim.push(v3);
                sim.push(v2);
                sim.push(v1);
            }
        }
        "dup2_x2" => {
            let v1 = sim.pop()?;
            if sim.width(v1) == 2 {
                let v2 = sim.pop()?;
                if sim.width(v2) == 2 {
                    sim.push(v1);
                    sim.push(v2);
                    sim.push(v1);
                } else {
                    let v3 = sim.pop()?;
                    sim.push(v1);
                    sim.push(v3);
                    sim.push(v2);
                    sim.push(v1);
                }
            } else {
                let v2 = sim.pop()?;
                if sim.width(v2) == 2 {
                    sim.push(v2);
                    sim.push(v1);
                    sim.push(v2);
                    sim.push(v1);
                } else {
                    let v3 = sim.pop()?;
                    if sim.width(v3) == 2 {
                        sim.push(v2);
                        sim.push(v1);
                        sim.push(v3);
                        sim.push(v2);
                        sim.push(v1);
                    } else {
                        let v4 = sim.pop()?;
                        sim.push(v2);
                        sim.push(v1);
                        sim.push(v4);
                        sim.push(v3);
                        sim.push(v2);
                        sim.push(v1);
                    }
                }
            }
        }
        other => return Err(format!("unknown dup form {other}")),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Emission
// ---------------------------------------------------------------------------

struct Emitter<'a> {
    ctx: &'a Ctx,
    values: &'a [Value],
    events: &'a [Event],
    uses: Vec<u32>,
    is_temp: Vec<bool>,
    temp_name: Vec<Option<String>>,
    next_value: usize,
    temp_counter: usize,
    lvt: &'a [LvtEntry],
    is_static: bool,
    param_ty: HashMap<u16, String>,
    param_name: HashMap<u16, String>,
    slot_name: HashMap<u16, String>,
    declared: HashSet<u16>,
    out: String,
    temps_made: usize,
    indent: String,
    captures: &'a [nest::CaptureRef],
    anon_bodies: &'a HashMap<ValId, String>,
    local_decls: &'a [nest::LocalDecl],
    written_decls: Vec<bool>,
}

impl<'a> Emitter<'a> {
    fn indent(&self) -> String {
        self.indent.clone()
    }

    fn write_local_decls(&mut self, phase: DeclPhase, bci: usize) {
        for (i, decl) in self.local_decls.iter().enumerate() {
            if self.written_decls[i] {
                continue;
            }
            let hit = match (phase, decl.at) {
                (DeclPhase::Start, InsertAt::Start) => true,
                (DeclPhase::Before, InsertAt::Bci(at)) => at <= bci,
                (DeclPhase::AfterSuper, InsertAt::AfterSuper) => true,
                (DeclPhase::End, _) => true,
                _ => false,
            };
            if hit {
                self.written_decls[i] = true;
                let text = decl.text.clone();
                self.out.push_str(&text);
                self.out.push('\n');
            }
        }
    }

    fn compute_uses(&mut self) {
        let mut uses = vec![0u32; self.values.len()];
        for value in self.values {
            for arg in &value.args {
                uses[*arg] += 1;
            }
        }
        for event in self.events {
            match &event.kind {
                EventKind::StoreLocal { value, .. } => uses[*value] += 1,
                EventKind::PutStatic { value, .. } => uses[*value] += 1,
                EventKind::PutField { target, value, .. } => {
                    uses[*target] += 1;
                    uses[*value] += 1;
                }
                EventKind::ArrayStore {
                    array,
                    index,
                    value,
                    ..
                } => {
                    uses[*array] += 1;
                    uses[*index] += 1;
                    uses[*value] += 1;
                }
                EventKind::Call { value } => uses[*value] += 1,
                EventKind::CtorChain { args, .. } => {
                    for arg in args {
                        uses[*arg] += 1;
                    }
                }
                EventKind::Return(value) => {
                    if let Some(v) = value {
                        uses[*v] += 1;
                    }
                }
            }
        }
        self.uses = uses;
    }

    fn decide_temps(&mut self) {
        self.is_temp = self
            .values
            .iter()
            .enumerate()
            .map(|(id, v)| self.uses[id] > 1 && !matches!(v.op, Op::Const(_) | Op::LocalGet { .. }))
            .collect();
        self.temps_made = self.is_temp.iter().filter(|b| **b).count();
    }

    fn local_decl_type(&self, slot: u16, bci: usize, fallback: &str) -> String {
        self.lvt
            .iter()
            .find(|e| {
                e.slot == slot
                    && (e.start as usize) <= bci
                    && bci < e.start as usize + e.length as usize
            })
            .map(|e| e.desc.clone())
            .unwrap_or_else(|| fallback.to_string())
    }

    fn local_name(&mut self, slot: u16, bci: usize) -> String {
        if let Some(name) = self.slot_name.get(&slot) {
            return name.clone();
        }
        let name = if slot == 0 && !self.is_static {
            "this".to_string()
        } else if let Some(name) = self.param_name.get(&slot) {
            name.clone()
        } else {
            self.lvt
                .iter()
                .find(|e| {
                    e.slot == slot
                        && (e.start as usize) <= bci
                        && bci < e.start as usize + e.length as usize
                })
                .or_else(|| self.lvt.iter().find(|e| e.slot == slot))
                .map(|e| e.name.clone())
                .unwrap_or_else(|| format!("v{slot}"))
        };
        self.slot_name.insert(slot, name.clone());
        name
    }

    fn prec_of(&self, id: ValId) -> u8 {
        match &self.values[id].op {
            Op::Const(_)
            | Op::LocalGet { .. }
            | Op::FieldGet { .. }
            | Op::ArrayLoad
            | Op::Length
            | Op::Invoke { .. }
            | Op::New { .. }
            | Op::NewArray
            | Op::Capture(_) => 15,
            Op::Cast(_) => 13,
            Op::Un => 14,
            Op::InstanceOf(_) => 9,
            Op::Bin(kind) => kind.prec(),
        }
    }

    fn operand(&self, id: ValId, required: u8) -> String {
        let text = self.expr(id, None);
        if self.prec_of(id) < required {
            format!("({text})")
        } else {
            text
        }
    }

    /// Arguments and assignments need the *target* type, not the value type:
    /// javac folds `(char) 33` into an int constant, so a `char` parameter is
    /// the only evidence that the source wrote a char.
    fn argument(&self, id: ValId, expected: Option<&str>) -> String {
        self.expr(id, expected)
    }

    fn needs_narrowing_cast(&self, id: ValId, expected: Option<&str>) -> Option<String> {
        let expected = expected?;
        if !matches!(expected, "B" | "C" | "S") {
            return None;
        }
        if self.values[id].ty != "I" {
            return None;
        }
        match self.values[id].op {
            Op::Const(ConstVal::Int(_)) => Some(expected.to_string()),
            _ => None,
        }
    }

    fn expr(&self, id: ValId, expected: Option<&str>) -> String {
        if let Some(name) = &self.temp_name[id] {
            return name.clone();
        }
        if let Some(target) = self.needs_narrowing_cast(id, expected) {
            if let Op::Const(cv) = &self.values[id].op {
                let literal = self.const_text(cv, None);
                return format!("({}) {literal}", java_type(&target, self.ctx));
            }
        }
        match &self.values[id].op {
            Op::Const(cv) => self.const_text(cv, expected),
            Op::LocalGet { slot, .. } => {
                if *slot == 0 && !self.is_static {
                    "this".to_string()
                } else {
                    self.slot_name
                        .get(slot)
                        .cloned()
                        .or_else(|| self.param_name.get(slot).cloned())
                        .unwrap_or_else(|| format!("v{slot}"))
                }
            }
            Op::FieldGet {
                is_static,
                owner,
                name,
            } => {
                if *is_static {
                    format!("{}.{}", java_class(owner, self.ctx), name)
                } else {
                    format!("{}.{}", self.expr(self.values[id].args[0], None), name)
                }
            }
            Op::ArrayLoad => {
                let args = &self.values[id].args;
                format!(
                    "{}[{}]",
                    self.operand(args[0], 15),
                    self.expr(args[1], None)
                )
            }
            Op::Length => {
                let array = self.values[id].args[0];
                format!("{}.length", self.operand(array, 15))
            }
            Op::Invoke {
                owner,
                name,
                is_static,
                params,
            } => {
                let args = &self.values[id].args;
                if *is_static {
                    let rendered: Vec<String> = args
                        .iter()
                        .enumerate()
                        .map(|(i, a)| self.argument(*a, params.get(i).map(|s| s.as_str())))
                        .collect();
                    format!(
                        "{}.{}({})",
                        java_class(owner, self.ctx),
                        name,
                        rendered.join(", ")
                    )
                } else {
                    let receiver = self.operand(args[0], 15);
                    let rendered: Vec<String> = args[1..]
                        .iter()
                        .enumerate()
                        .map(|(i, a)| self.argument(*a, params.get(i).map(|s| s.as_str())))
                        .collect();
                    format!("{}.{}({})", receiver, name, rendered.join(", "))
                }
            }
            Op::Capture(index) => match self.captures.get(*index) {
                Some(nest::CaptureRef {
                    text: nest::CaptureText::This { owner },
                    ..
                }) => format!("{owner}.this"),
                Some(nest::CaptureRef {
                    text: nest::CaptureText::Local { name },
                    ..
                }) => name.clone(),
                None => format!("capture{index}"),
            },
            Op::New { owner, params, .. } => {
                let args = &self.values[id].args;
                let rendered: Vec<String> = args
                    .iter()
                    .enumerate()
                    .map(|(i, a)| self.argument(*a, params.get(i).map(|s| s.as_str())))
                    .collect();
                let body = self.anon_bodies.get(&id).map(String::as_str).unwrap_or("");
                format!(
                    "new {}({}){body}",
                    java_class(owner, self.ctx),
                    rendered.join(", ")
                )
            }
            Op::NewArray => {
                let ty = &self.values[id].ty;
                let rank = rank_of(ty);
                let base = base_desc(ty);
                let mut text = format!("new {}", java_type(base, self.ctx));
                for dim in &self.values[id].args {
                    text.push_str(&format!("[{}]", self.expr(*dim, None)));
                }
                for _ in self.values[id].args.len()..rank {
                    text.push_str("[]");
                }
                text
            }
            Op::Cast(to) => {
                let inner = self.values[id].args[0];
                format!("({}) {}", java_type(to, self.ctx), self.operand(inner, 14))
            }
            Op::Un => {
                let inner = self.values[id].args[0];
                format!("-{}", self.operand(inner, 14))
            }
            Op::InstanceOf(ty) => {
                let inner = self.values[id].args[0];
                format!(
                    "{} instanceof {}",
                    self.operand(inner, 9),
                    java_type(ty, self.ctx)
                )
            }
            Op::Bin(kind) => {
                let args = &self.values[id].args;
                let prec = kind.prec();
                let lhs = self.operand(args[0], prec);
                let rhs_id = args[1];
                let child_prec = self.prec_of(rhs_id);
                let child_kind = match &self.values[rhs_id].op {
                    Op::Bin(k) => Some(*k),
                    _ => None,
                };
                let need_parens = child_prec < prec
                    || (child_prec == prec && (kind.non_assoc() || child_kind != Some(*kind)));
                let rhs = self.expr(rhs_id, None);
                let rhs = if need_parens { format!("({rhs})") } else { rhs };
                format!("{lhs} {} {rhs}", kind.text())
            }
        }
    }

    fn const_text(&self, cv: &ConstVal, expected: Option<&str>) -> String {
        const_text(cv, self.ctx, expected)
    }

    fn flush_temps(&mut self, limit: usize) {
        while self.next_value < self.values.len() {
            let id = self.next_value;
            if self.values[id].bci > limit {
                break;
            }
            self.next_value += 1;
            if !self.is_temp[id] {
                continue;
            }
            let ty = self.values[id].ty.clone();
            // Build the expression before naming this temp, otherwise `expr`
            // would return the temp's own name.
            let text = self.expr(id, Some(&ty));
            let name = format!("t{}", self.temp_counter);
            self.temp_counter += 1;
            self.temp_name[id] = Some(name.clone());
            let line = format!(
                "{}{} {} = {};",
                self.indent(),
                java_type(&ty, self.ctx),
                name,
                text
            );
            self.out.push_str(&line);
            self.out.push('\n');
        }
    }

    fn emit(&mut self) {
        self.compute_uses();
        self.decide_temps();
        let events = self.events.to_vec();
        self.write_local_decls(DeclPhase::Start, 0);
        for event in &events {
            self.write_local_decls(DeclPhase::Before, event.bci);
            self.flush_temps(event.bci);
            self.emit_event(&event.kind);
            if matches!(event.kind, EventKind::CtorChain { .. }) {
                self.write_local_decls(DeclPhase::AfterSuper, event.bci);
            }
        }
        self.write_local_decls(DeclPhase::End, 0);
        // Unused temps are dead values; the prototype just drops them.
    }

    fn emit_event(&mut self, kind: &EventKind) {
        let indent = self.indent();
        match kind {
            EventKind::StoreLocal { slot, value } => {
                let bci = self.values[*value].bci;
                let name = self.local_name(*slot, bci);
                let fallback = self.values[*value].ty.clone();
                let ty = self.local_decl_type(*slot, bci, &fallback);
                let is_param = self.param_ty.contains_key(slot);
                if !is_param && !self.declared.contains(slot) {
                    let text = self.expr(*value, Some(&ty));
                    let line = format!("{indent}{} {name} = {text};", java_type(&ty, self.ctx));
                    self.out.push_str(&line);
                    self.out.push('\n');
                    self.declared.insert(*slot);
                } else {
                    let text = self.expr(*value, Some(&ty));
                    let line = format!("{indent}{name} = {text};");
                    self.out.push_str(&line);
                    self.out.push('\n');
                }
            }
            EventKind::PutStatic {
                owner,
                name,
                desc,
                value,
            } => {
                let text = self.expr(*value, Some(desc));
                let line = format!(
                    "{indent}{}.{} = {};",
                    java_class(owner, self.ctx),
                    name,
                    text
                );
                self.out.push_str(&line);
                self.out.push('\n');
            }
            EventKind::PutField {
                target,
                name,
                desc,
                value,
                ..
            } => {
                let recv = self.operand(*target, 15);
                let text = self.expr(*value, Some(desc));
                let line = format!("{indent}{recv}.{name} = {text};");
                self.out.push_str(&line);
                self.out.push('\n');
            }
            EventKind::ArrayStore {
                array,
                index,
                elem,
                value,
            } => {
                let text = self.expr(*value, Some(elem));
                let line = format!(
                    "{indent}{}[{}] = {};",
                    self.operand(*array, 15),
                    self.expr(*index, None),
                    text
                );
                self.out.push_str(&line);
                self.out.push('\n');
            }
            EventKind::Call { value } => {
                let text = self.expr(*value, None);
                let line = format!("{indent}{text};");
                self.out.push_str(&line);
                self.out.push('\n');
            }
            EventKind::CtorChain {
                is_super,
                args,
                params,
            } => {
                let rendered: Vec<String> = args
                    .iter()
                    .enumerate()
                    .map(|(i, a)| self.argument(*a, params.get(i).map(|s| s.as_str())))
                    .collect();
                let target = if *is_super { "super" } else { "this" };
                let line = format!("{indent}{target}({});", rendered.join(", "));
                self.out.push_str(&line);
                self.out.push('\n');
            }
            EventKind::Return(value) => {
                if let Some(value) = value {
                    let text = self.expr(*value, None);
                    let line = format!("{indent}return {text};");
                    self.out.push_str(&line);
                    self.out.push('\n');
                } else {
                    let line = format!("{indent}return;");
                    self.out.push_str(&line);
                    self.out.push('\n');
                }
            }
        }
    }
}

fn const_text(cv: &ConstVal, ctx: &Ctx, expected: Option<&str>) -> String {
    if expected == Some("Z") {
        match cv {
            ConstVal::Int(0) => return "false".to_string(),
            ConstVal::Int(1) => return "true".to_string(),
            _ => {}
        }
    }
    match cv {
        ConstVal::Int(v) => v.to_string(),
        ConstVal::Long(v) => format!("{v}L"),
        ConstVal::Float(v) => float32_literal(*v),
        ConstVal::Double(v) => float64_literal(*v),
        ConstVal::Str(v) => escape_java_string(v),
        ConstVal::Class(binary) => format!("{}.class", java_class(binary, ctx)),
        ConstVal::Null => "null".to_string(),
    }
}

fn float32_literal(v: f32) -> String {
    if v.is_nan() {
        return "Float.NaN".to_string();
    }
    if v.is_infinite() {
        let sign = if v > 0.0 { "POSITIVE" } else { "NEGATIVE" };
        return format!("Float.{sign}_INFINITY");
    }
    format!("{v:?}f")
}

fn float64_literal(v: f64) -> String {
    if v.is_nan() {
        return "Double.NaN".to_string();
    }
    if v.is_infinite() {
        let sign = if v > 0.0 { "POSITIVE" } else { "NEGATIVE" };
        return format!("Double.{sign}_INFINITY");
    }
    format!("{v:?}")
}

fn escape_java_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---------------------------------------------------------------------------
// Rendering a plan (host + inlined nested classes)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum DeclPhase {
    Start,
    Before,
    AfterSuper,
    End,
}

fn render_fields(fields: &[nest::FieldPlan], ctx: &Ctx, indent: &str) -> String {
    let mut out = String::new();
    for field in fields {
        let mut mods = Vec::new();
        if field.access.contains(FieldAccessFlags::PUBLIC) {
            mods.push("public");
        }
        if field.access.contains(FieldAccessFlags::PROTECTED) {
            mods.push("protected");
        }
        if field.access.contains(FieldAccessFlags::PRIVATE) {
            mods.push("private");
        }
        if field.access.contains(FieldAccessFlags::STATIC) {
            mods.push("static");
        }
        if field.access.contains(FieldAccessFlags::FINAL) {
            mods.push("final");
        }
        if field.access.contains(FieldAccessFlags::VOLATILE) {
            mods.push("volatile");
        }
        if field.access.contains(FieldAccessFlags::TRANSIENT) {
            mods.push("transient");
        }
        let init = field
            .constant
            .as_ref()
            .map(|cv| format!(" = {}", const_text(cv, ctx, Some(&field.desc))))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "{indent}{}{} {}{init};",
            if mods.is_empty() {
                String::new()
            } else {
                format!("{} ", mods.join(" "))
            },
            java_type(&field.desc, ctx),
            field.name
        );
    }
    out
}

fn method_mods(m: &MethodPlan) -> Vec<&'static str> {
    let mut mods = Vec::new();
    if m.access.contains(MethodAccessFlags::PUBLIC) {
        mods.push("public");
    }
    if m.access.contains(MethodAccessFlags::PROTECTED) {
        mods.push("protected");
    }
    if m.access.contains(MethodAccessFlags::PRIVATE) {
        mods.push("private");
    }
    if m.is_static {
        mods.push("static");
    }
    if m.access.contains(MethodAccessFlags::FINAL) {
        mods.push("final");
    }
    if m.access.contains(MethodAccessFlags::ABSTRACT) {
        mods.push("abstract");
    }
    if m.access.contains(MethodAccessFlags::NATIVE) {
        mods.push("native");
    }
    mods
}

fn run_emitter(
    m: &MethodPlan,
    ctx: &Ctx,
    captures: &[nest::CaptureRef],
    local_decls: &[nest::LocalDecl],
    anon_bodies: &HashMap<ValId, String>,
    indent: &str,
) -> Result<String, String> {
    let mut param_ty = HashMap::new();
    let mut param_name = HashMap::new();
    for p in &m.params {
        param_ty.insert(p.slot, p.ty.clone());
        param_name.insert(p.slot, p.name.clone());
    }
    let mut emitter = Emitter {
        ctx,
        values: &m.lifted.values,
        events: &m.lifted.events,
        uses: Vec::new(),
        is_temp: Vec::new(),
        temp_name: vec![None; m.lifted.values.len()],
        next_value: 0,
        temp_counter: 0,
        lvt: &m.lvt,
        is_static: m.is_static,
        param_ty,
        param_name,
        slot_name: HashMap::new(),
        declared: HashSet::new(),
        out: String::new(),
        temps_made: 0,
        indent: indent.to_string(),
        captures,
        anon_bodies,
        local_decls,
        written_decls: vec![false; local_decls.len()],
    };
    emitter.emit();
    Ok(emitter.out)
}

fn render_method(
    m: &MethodPlan,
    ctx: &Ctx,
    captures: &[nest::CaptureRef],
    local_decls: &[nest::LocalDecl],
    anon_bodies: &HashMap<ValId, String>,
    member_indent: &str,
) -> Result<String, String> {
    if m.is_initializer || m.is_clinit {
        return Err("initializer rendered separately".to_string());
    }
    let mut out = String::new();
    let mods = method_mods(m);
    let name = if m.is_ctor {
        m.display_ctor.clone().unwrap_or_else(|| "?".to_string())
    } else {
        m.name.clone()
    };
    let ret = if m.is_ctor {
        String::new()
    } else {
        format!(
            "{} ",
            m.ret
                .as_deref()
                .map(|r| java_type(r, ctx))
                .unwrap_or_else(|| "void".to_string())
        )
    };
    let params: Vec<String> = m
        .params
        .iter()
        .map(|p| format!("{} {}", java_type(&p.ty, ctx), p.name))
        .collect();
    let _ = writeln!(
        out,
        "{member_indent}{}{ret}{name}({}) {{",
        if mods.is_empty() {
            String::new()
        } else {
            format!("{} ", mods.join(" "))
        },
        params.join(", ")
    );
    let body_indent = format!("{member_indent}    ");
    if m.access.contains(MethodAccessFlags::ABSTRACT)
        || m.access.contains(MethodAccessFlags::NATIVE)
    {
        let _ = writeln!(out, "{member_indent}}}");
        return Ok(out);
    }
    out.push_str(&run_emitter(
        m,
        ctx,
        captures,
        local_decls,
        anon_bodies,
        &body_indent,
    )?);
    let _ = writeln!(out, "{member_indent}}}");
    Ok(out)
}

fn render_static_block(
    m: &MethodPlan,
    ctx: &Ctx,
    local_decls: &[nest::LocalDecl],
) -> Result<String, String> {
    let empty = HashMap::new();
    let mut out = String::new();
    out.push_str("    static {\n");
    out.push_str(&run_emitter(m, ctx, &[], local_decls, &empty, "        ")?);
    out.push_str("    }\n");
    Ok(out)
}

fn render_nested_text(plan: &NestedPlan, ctx: &Ctx) -> Result<String, String> {
    if let NestedStatus::Unsupported(reason) = &plan.status {
        return Err(reason.clone());
    }
    let empty: HashMap<ValId, String> = HashMap::new();
    let name = plan.display.clone();
    if plan.kind == nest::NestKind::Anonymous {
        let mut out = String::from(" {\n");
        out.push_str(&render_fields(&plan.fields, ctx, "            "));
        if let Some(init) = &plan.initializer {
            if !init.lifted.events.is_empty() {
                out.push_str("            {\n");
                out.push_str(&run_emitter(
                    init,
                    ctx,
                    &plan.captures,
                    &[],
                    &empty,
                    "                ",
                )?);
                out.push_str("            }\n");
            }
        }
        for m in &plan.methods {
            out.push_str(&render_method(
                m,
                ctx,
                &plan.captures,
                &[],
                &empty,
                "            ",
            )?);
        }
        out.push_str("        }");
        Ok(out)
    } else {
        let mut out = String::new();
        let mut header = format!("        class {name}");
        if let Some(super_class) = &plan.super_class {
            if super_class != "java/lang/Object" {
                header.push_str(&format!(" extends {}", java_class(super_class, ctx)));
            }
        }
        if !plan.interfaces.is_empty() {
            let names: Vec<String> = plan.interfaces.iter().map(|i| java_class(i, ctx)).collect();
            header.push_str(&format!(" implements {}", names.join(", ")));
        }
        let _ = writeln!(out, "{header} {{");
        out.push_str(&render_fields(&plan.fields, ctx, "            "));
        for m in &plan.methods {
            out.push_str(&render_method(
                m,
                ctx,
                &plan.captures,
                &[],
                &empty,
                "            ",
            )?);
        }
        out.push_str("        }");
        Ok(out)
    }
}

fn render_unit(plan: &ClassPlan, base_ctx: &Ctx) -> Result<String, String> {
    let mut ctx = Ctx {
        package: base_ctx.package.clone(),
        renames: base_ctx.renames.clone(),
    };
    for nested in &plan.nested {
        if nested.kind == nest::NestKind::Local {
            ctx.renames
                .insert(nested.binary.clone(), nested.display.clone());
        }
    }
    let ctx = &ctx;
    if let Some(reason) = &plan.skip {
        return Err(reason.clone());
    }
    let mut local_decls: HashMap<String, Vec<nest::LocalDecl>> = HashMap::new();
    let mut anon_bodies: HashMap<String, HashMap<ValId, String>> = HashMap::new();
    for nested in &plan.nested {
        let text = render_nested_text(nested, ctx)?;
        if nested.kind == nest::NestKind::Anonymous {
            let site = nested
                .anon_site
                .as_ref()
                .ok_or_else(|| format!("{}: no anon site", nested.binary))?;
            anon_bodies
                .entry(site.method.clone())
                .or_default()
                .insert(site.value, text);
        } else {
            let insertion = nested
                .insertion
                .as_ref()
                .ok_or_else(|| format!("{}: no insertion point", nested.binary))?;
            let (method, at) = match insertion {
                nest::Insertion::BeforeBci { method, bci } => (method.clone(), InsertAt::Bci(*bci)),
                nest::Insertion::AfterSuper { method } => (method.clone(), InsertAt::AfterSuper),
                nest::Insertion::Start { method } => (method.clone(), InsertAt::Start),
            };
            local_decls
                .entry(method)
                .or_default()
                .push(nest::LocalDecl { text, at });
        }
    }
    for decls in local_decls.values_mut() {
        decls.sort_by_key(|d| match d.at {
            InsertAt::Start => 0,
            InsertAt::AfterSuper => 1,
            InsertAt::Bci(bci) => 2 + bci,
        });
    }

    let mut out = String::new();
    if !plan.package.is_empty() {
        let _ = writeln!(out, "package {};\n", plan.package);
    }
    let mut mods = Vec::new();
    if plan.access.contains(ClassAccessFlags::PUBLIC) {
        mods.push("public");
    }
    if plan.access.contains(ClassAccessFlags::ABSTRACT) {
        mods.push("abstract");
    }
    if plan.access.contains(ClassAccessFlags::FINAL) {
        mods.push("final");
    }
    let is_interface = plan.access.contains(ClassAccessFlags::INTERFACE);
    let kind = if is_interface { "interface" } else { "class" };
    let mut header = format!(
        "{}{kind} {}",
        if mods.is_empty() {
            String::new()
        } else {
            format!("{} ", mods.join(" "))
        },
        plan.display
    );
    if !is_interface {
        if let Some(super_class) = &plan.super_class {
            if super_class != "java/lang/Object" {
                header.push_str(&format!(" extends {}", java_class(super_class, ctx)));
            }
        }
    }
    if !plan.interfaces.is_empty() {
        let names: Vec<String> = plan.interfaces.iter().map(|i| java_class(i, ctx)).collect();
        header.push_str(&format!(" implements {}", names.join(", ")));
    }
    let _ = writeln!(out, "{header} {{");
    out.push_str(&render_fields(&plan.fields, ctx, "    "));

    let empty: HashMap<ValId, String> = HashMap::new();
    for m in &plan.methods {
        let decls = local_decls.get(&m.key).cloned().unwrap_or_default();
        let bodies = anon_bodies.get(&m.key).cloned().unwrap_or_default();
        out.push_str(&render_method(m, ctx, &[], &decls, &bodies, "    ")?);
    }
    if let Some(clinit) = &plan.clinit {
        let decls = local_decls.get(&clinit.key).cloned().unwrap_or_default();
        out.push_str(&render_static_block(clinit, ctx, &decls)?);
    }
    let _ = &empty;
    out.push_str("}\n");
    Ok(out)
}

// ---------------------------------------------------------------------------
// Driver
// ---------------------------------------------------------------------------

struct Args {
    input: PathBuf,
    out: PathBuf,
    dump: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut input = None;
    let mut out = None;
    let mut dump = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-i" | "--in" => {
                input = Some(PathBuf::from(args.next().ok_or("--in needs a directory")?))
            }
            "-o" | "--out" => {
                out = Some(PathBuf::from(args.next().ok_or("--out needs a directory")?))
            }
            "--dump" => dump = true,
            "-h" | "--help" => {
                println!("usage: local-anon-inline --in CLASSES_DIR --out DIR [--dump]");
                std::process::exit(0);
            }
            other if input.is_none() => input = Some(PathBuf::from(other)),
            other => return Err(format!("unexpected argument {other:?}")),
        }
    }
    Ok(Args {
        input: input.ok_or("usage: local-anon-inline --in CLASSES_DIR --out DIR")?,
        out: out.ok_or("--out DIR is required")?,
        dump,
    })
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode, String> {
    let args = parse_args()?;
    let unit = nest::load_unit(&args.input)?;
    for warning in &unit.warnings {
        eprintln!("warning: {warning}");
    }
    let plans = nest::plan_unit(&unit);
    let mut failed = 0usize;
    let mut written = 0usize;
    for plan in &plans {
        let ctx = Ctx {
            package: plan.package.clone(),
            renames: HashMap::new(),
        };
        println!(
            "class {} nested={} {}",
            plan.binary,
            plan.nested.len(),
            plan.skip
                .as_ref()
                .map(|s| format!("skip={s}"))
                .unwrap_or_default()
        );
        for nested in &plan.nested {
            let status = match &nested.status {
                NestedStatus::Inline { folded, kept } => {
                    format!("inline folded={folded} kept={kept}")
                }
                NestedStatus::Unsupported(reason) => format!("unsupported {reason}"),
            };
            println!(
                "  {} kind={:?} name={} base={:?} captures={} {}",
                nested.binary,
                nested.kind,
                nested.display,
                nested.base,
                nested.captures.len(),
                status
            );
            if let NestedStatus::Inline { .. } = nested.status {
                if nested.kind == nest::NestKind::Local {
                    if let Some(insertion) = &nested.insertion {
                        println!("    insertion={insertion:?}");
                    }
                }
            }
        }
        if plan.skip.is_some() {
            failed += 1;
            continue;
        }
        match render_unit(plan, &ctx) {
            Ok(text) => {
                let dir = if plan.package.is_empty() {
                    args.out.clone()
                } else {
                    args.out.join(plan.package.replace('.', "/"))
                };
                fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
                let path = dir.join(format!("{}.java", plan.display));
                fs::write(&path, &text).map_err(|e| format!("write {}: {e}", path.display()))?;
                if args.dump {
                    eprintln!("---- {} ----\n{text}", path.display());
                }
                written += 1;
            }
            Err(reason) => {
                println!("  render-failed: {reason}");
                failed += 1;
            }
        }
    }
    // Local/anonymous classes whose host was not written (missing host or a
    // host that is itself nested) are reported, not silently dropped.
    for (binary, meta) in &unit.metas {
        if !matches!(meta.kind, nest::NestKind::Local | nest::NestKind::Anonymous) {
            continue;
        }
        let planned = plans.iter().any(|p| {
            p.binary == meta.host.clone().unwrap_or_default()
                && p.nested.iter().any(|n| &n.binary == binary)
        });
        if !planned {
            println!(
                "orphan {} kind={:?} host={:?}",
                binary, meta.kind, meta.host
            );
            failed += 1;
        }
    }
    println!("written={written} failed={failed}");
    Ok(if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(4)
    })
}
