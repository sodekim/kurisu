//! The only module that reads `cafebabe`. Everything above sees `model`.

use std::sync::Arc;

use cafebabe::attributes::{
    AttributeData, CodeData, ExceptionTableEntry, LocalVariableEntry, LocalVariableTypeEntry,
};
use cafebabe::bytecode::{ByteCode, Opcode, PrimitiveArrayType};
use cafebabe::constant_pool::ObjectArrayType;
use cafebabe::constant_pool::{LiteralConstant, Loadable, MemberRef};
use cafebabe::descriptors::{FieldDescriptor as CafeFieldDescriptor, FieldType, ReturnDescriptor};
use cafebabe::{
    parse_class, ClassFile as CafeClassFile, FieldInfo as CafeFieldInfo,
    MethodInfo as CafeMethodInfo,
};

use crate::diag::{DiagCode, DiagError, Stage};
use crate::model::{
    class_name_to_type, parse_field_descriptor, AccessFlags, BinOpKind, BootstrapArg, BootstrapRef,
    ClassFile, ClassRef, CmpKind, CodeView, CondKind, Constant, EnclosingMethod, FrameEntry,
    FrameType, HandlerView, InnerClassEntry, Instr, Instruction, InvokeKind, LocalVarEntry,
    LocalVarTypeEntry, MethodDescriptor, MethodHandleRef, MethodInfo, RefKind, SignatureRef,
    StackMapFrame, SwitchTable, TypeRef, UnOpKind,
};

pub(crate) fn parse(bytes: &[u8]) -> Result<ClassFile, DiagError> {
    if bytes.len() < 8 {
        return Err(invalid("truncated class file header"));
    }
    if bytes.get(0..4) != Some(&[0xca, 0xfe, 0xba, 0xbe]) {
        return Err(invalid("unexpected magic header"));
    }
    let major = u16::from_be_bytes([bytes[6], bytes[7]]);
    if major != 52 {
        return Err(invalid(format!("expected 52, got {major}")));
    }
    let class =
        parse_class(bytes).map_err(|error| invalid(format!("class file parse error: {error}")))?;
    convert_class(&class)
}

fn invalid(message: impl Into<String>) -> DiagError {
    DiagError::new(Stage::Classfile, DiagCode::InvalidClassfile, message)
}

/// Parse a classfile and strip every method body: pool entries are metadata
/// only, and `MethodInfo.code` is filled for `this` alone (ADR 0016 §2/§5).
pub(crate) fn parse_metadata(bytes: &[u8]) -> Result<ClassFile, DiagError> {
    let mut class = parse(bytes)?;
    for method in &mut class.methods {
        if method.code.is_some() {
            let mut stripped = (**method).clone();
            stripped.code = None;
            *method = Arc::new(stripped);
        }
    }
    Ok(class)
}

/// The two fields the input layer needs before it reads a whole class file: the
/// version gate and the identity claim (spec §3.5, ADR 0014 §2).
#[derive(Clone, Debug)]
pub(crate) struct ClassHeader {
    pub major: u16,
    pub this_class: ClassRef,
}

/// Parse only up to `this_class` (magic, constant pool, access flags). Input
/// enumeration must not lift or build IR just to learn an entry's name.
pub(crate) fn header(bytes: &[u8]) -> Result<ClassHeader, DiagError> {
    let input_invalid =
        |message: &str| DiagError::new(Stage::Input, DiagCode::InvalidClassfile, message);
    if bytes.len() < 10 {
        return Err(input_invalid("truncated class file header"));
    }
    if bytes.get(0..4) != Some(&[0xca, 0xfe, 0xba, 0xbe]) {
        return Err(input_invalid("unexpected magic header"));
    }
    let major = u16::from_be_bytes([bytes[6], bytes[7]]);
    let count = usize::from(u16::from_be_bytes([bytes[8], bytes[9]]));
    if count == 0 {
        return Err(input_invalid("empty constant pool"));
    }
    let mut utf8: Vec<Option<&[u8]>> = vec![None; count];
    let mut class_names: Vec<Option<usize>> = vec![None; count];
    let mut position = 10usize;
    let mut index = 1usize;
    while index < count {
        let tag = *bytes
            .get(position)
            .ok_or_else(|| input_invalid("truncated constant pool"))?;
        position += 1;
        match tag {
            1 => {
                let length = usize::from(header_u2(bytes, position)?);
                position += 2;
                let end = position
                    .checked_add(length)
                    .ok_or_else(|| input_invalid("constant pool length overflow"))?;
                let value = bytes
                    .get(position..end)
                    .ok_or_else(|| input_invalid("truncated constant pool entry"))?;
                utf8[index] = Some(value);
                position = end;
            }
            7 => {
                class_names[index] = Some(usize::from(header_u2(bytes, position)?));
                position += 2;
            }
            8 | 16 | 19 | 20 => position += 2,
            15 => position += 3,
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => position += 4,
            5 | 6 => {
                // Eight-byte constants take two constant-pool slots.
                position += 8;
                index += 1;
            }
            other => {
                return Err(input_invalid(&format!("unknown constant pool tag {other}")));
            }
        }
        if position > bytes.len() {
            return Err(input_invalid("truncated constant pool"));
        }
        index += 1;
    }
    let this_index = usize::from(header_u2(bytes, position + 2)?);
    let name_index = class_names
        .get(this_index)
        .copied()
        .flatten()
        .ok_or_else(|| input_invalid("this_class is not a class constant"))?;
    let raw = utf8
        .get(name_index)
        .copied()
        .flatten()
        .ok_or_else(|| input_invalid("this_class name is not a UTF-8 constant"))?;
    let name = cesu8::from_java_cesu8(raw)
        .map_err(|_| input_invalid("this_class name is not valid modified UTF-8"))?;
    Ok(ClassHeader {
        major,
        this_class: ClassRef::new(name.into_owned()),
    })
}

fn header_u2(bytes: &[u8], position: usize) -> Result<u16, DiagError> {
    let slice = bytes.get(position..position + 2).ok_or_else(|| {
        DiagError::new(
            Stage::Input,
            DiagCode::InvalidClassfile,
            "truncated class file header",
        )
    })?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

fn convert_class(class: &CafeClassFile<'_>) -> Result<ClassFile, DiagError> {
    if class.major_version != 52 {
        return Err(invalid(format!("expected 52, got {}", class.major_version)));
    }
    let access = flags(class.access_flags.bits());
    let this_class = ClassRef::new(class.this_class.to_string());
    let super_class = class
        .super_class
        .as_ref()
        .map(|name| ClassRef::new(name.to_string()));
    let interfaces = class
        .interfaces
        .iter()
        .map(|name| ClassRef::new(name.to_string()))
        .collect();

    let fields = class
        .fields
        .iter()
        .map(convert_field)
        .collect::<Result<Vec<_>, _>>()?;

    let mut inner_classes = Vec::new();
    let mut enclosing = None;
    let mut source_file = None;
    let mut signature = None;
    let mut bootstrap_methods = Vec::new();
    for attribute in &class.attributes {
        match &attribute.data {
            AttributeData::Signature(raw) => signature = Some(SignatureRef::new(&**raw)),
            AttributeData::BootstrapMethods(entries) => {
                for entry in entries {
                    bootstrap_methods.push(convert_bootstrap(entry)?);
                }
            }
            AttributeData::InnerClasses(entries) => {
                for entry in entries {
                    inner_classes.push(InnerClassEntry {
                        inner: ClassRef::new(entry.inner_class_info.to_string()),
                        outer: entry
                            .outer_class_info
                            .as_ref()
                            .map(|name| ClassRef::new(name.to_string())),
                        inner_name: entry.inner_name.as_ref().map(|name| Arc::from(&**name)),
                        flags: flags(entry.access_flags.bits()),
                    });
                }
            }
            AttributeData::EnclosingMethod { class_name, method } => {
                enclosing = Some(EnclosingMethod {
                    class: ClassRef::new(class_name.to_string()),
                    method: method
                        .as_ref()
                        .map(|name_and_type| -> Result<_, DiagError> {
                            Ok((
                                Arc::from(&*name_and_type.name),
                                MethodDescriptor::parse(&name_and_type.descriptor)
                                    .map_err(invalid)?,
                            ))
                        })
                        .transpose()?,
                });
            }
            AttributeData::SourceFile(name) => source_file = Some(Arc::from(&**name)),
            _ => {}
        }
    }
    let methods = class
        .methods
        .iter()
        .map(|method| convert_method(method, &bootstrap_methods))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ClassFile {
        major: class.major_version,
        access,
        this_class,
        super_class,
        interfaces,
        signature,
        fields: fields.into_iter().map(Arc::new).collect(),
        methods: methods.into_iter().map(Arc::new).collect(),
        inner_classes,
        enclosing,
        source_file,
    })
}

fn convert_field(field: &CafeFieldInfo<'_>) -> Result<crate::model::FieldInfo, DiagError> {
    let desc = type_from_field(&field.descriptor);
    let mut signature = None;
    let mut constant = None;
    for attribute in &field.attributes {
        match &attribute.data {
            AttributeData::Signature(raw) => signature = Some(SignatureRef::new(&**raw)),
            AttributeData::ConstantValue(literal) => {
                constant = Some(constant_from_literal(literal))
            }
            _ => {}
        }
    }
    Ok(crate::model::FieldInfo {
        flags: flags(field.access_flags.bits()),
        name: Arc::from(&*field.name),
        desc,
        signature,
        constant,
    })
}

fn convert_method(
    method: &CafeMethodInfo<'_>,
    bootstraps: &[BootstrapRef],
) -> Result<MethodInfo, DiagError> {
    let desc = method_descriptor(&method.descriptor)?;
    let mut signature = None;
    let mut exceptions = Vec::new();
    let mut code = None;
    for attribute in &method.attributes {
        match &attribute.data {
            AttributeData::Signature(raw) => signature = Some(SignatureRef::new(&**raw)),
            AttributeData::Exceptions(names) => {
                exceptions = names.iter().map(|name| ClassRef::new(&**name)).collect();
            }
            AttributeData::Code(data) => {
                code = Some(convert_code(
                    data,
                    &desc,
                    method.access_flags.bits(),
                    bootstraps,
                )?)
            }
            _ => {}
        }
    }
    Ok(MethodInfo {
        flags: flags(method.access_flags.bits()),
        name: Arc::from(&*method.name),
        desc,
        signature,
        exceptions,
        code,
    })
}

fn convert_code(
    code: &CodeData<'_>,
    desc: &MethodDescriptor,
    access: u16,
    bootstraps: &[BootstrapRef],
) -> Result<CodeView, DiagError> {
    let bytecode = code
        .bytecode
        .as_ref()
        .ok_or_else(|| invalid("bytecode was not parsed"))?;
    let instrs = convert_instructions(bytecode, code.code.len(), bootstraps)?;
    let mut lvt = Vec::new();
    let mut lvtt = Vec::new();
    let mut frames = Vec::new();
    for attribute in &code.attributes {
        match &attribute.data {
            AttributeData::LocalVariableTable(entries) => {
                for entry in entries {
                    lvt.push(local_var(entry));
                }
            }
            AttributeData::LocalVariableTypeTable(entries) => {
                for entry in entries {
                    lvtt.push(local_var_type(entry));
                }
            }
            AttributeData::StackMapTable(entries) => frames = convert_frames(entries, desc, access),
            _ => {}
        }
    }
    Ok(CodeView {
        max_stack: code.max_stack,
        max_locals: code.max_locals,
        code_len: code.code.len() as u32,
        instrs,
        handlers: code.exception_table.iter().map(convert_handler).collect(),
        lvt,
        lvtt,
        frames,
    })
}

fn convert_frames(
    raw: &[cafebabe::attributes::StackMapEntry<'_>],
    desc: &MethodDescriptor,
    access: u16,
) -> Vec<StackMapFrame> {
    use cafebabe::attributes::StackMapEntry;

    let mut locals: Vec<FrameEntry> = Vec::new();
    if access & 0x0008 == 0 {
        locals.push(FrameEntry {
            ty: FrameType::Other,
            slots: 1,
        });
    }
    for param in &desc.params {
        // The implicit initial frame (JVMS 8 §4.7.4) holds every parameter: a
        // reference — class *or* array — is evidence from the first instruction
        // on, a primitive is not. `Long`/`Double` still take two slots.
        let (ty, slots) = match param {
            TypeRef::Primitive(primitive) => (
                FrameType::Other,
                u8::try_from(primitive.slot_width()).unwrap_or(2),
            ),
            reference => (FrameType::Object(reference.clone()), 1),
        };
        locals.push(FrameEntry { ty, slots });
    }

    let mut frames = Vec::with_capacity(raw.len());
    let mut offset: i64 = -1;
    for entry in raw {
        let (delta, full_locals, full_stack) = match entry {
            StackMapEntry::Same { offset_delta } => (*offset_delta, None, None),
            StackMapEntry::SameLocals1StackItem {
                offset_delta,
                stack,
            } => (*offset_delta, None, Some(vec![frame_type(stack)])),
            StackMapEntry::Chop {
                offset_delta,
                chop_count,
            } => (*offset_delta, Some(Chop(*chop_count)), None),
            StackMapEntry::Append {
                offset_delta,
                locals: appended,
            } => (*offset_delta, Some(Append(appended)), None),
            StackMapEntry::FullFrame {
                offset_delta,
                locals: frame_locals,
                stack,
            } => (
                *offset_delta,
                Some(Full(frame_locals)),
                Some(stack.iter().map(frame_type).collect()),
            ),
        };
        offset = offset.saturating_add(i64::from(delta)).saturating_add(1);
        let Ok(offset) = u32::try_from(offset) else {
            return frames;
        };
        match full_locals {
            Some(Chop(count)) => {
                for _ in 0..count {
                    locals.pop();
                }
            }
            Some(Append(entries)) => {
                for entry in entries {
                    locals.push(frame_entry(entry));
                }
            }
            Some(Full(entries)) => {
                locals = entries.iter().map(frame_entry).collect();
            }
            None => {}
        }
        let stack = full_stack.unwrap_or_default();
        frames.push(StackMapFrame {
            offset,
            locals: locals.clone(),
            stack,
        });
    }
    frames
}

enum LocalsUpdate<'a> {
    Chop(u16),
    Append(&'a [cafebabe::attributes::VerificationType<'a>]),
    Full(&'a [cafebabe::attributes::VerificationType<'a>]),
}

use LocalsUpdate::{Append, Chop, Full};

fn frame_entry(value: &cafebabe::attributes::VerificationType<'_>) -> FrameEntry {
    use cafebabe::attributes::VerificationType;
    let (ty, slots) = match value {
        VerificationType::Long | VerificationType::Double => (FrameType::Other, 2),
        VerificationType::Object { class_name } => {
            // `Object_variable_info` points at a `CONSTANT_Class`, which may be
            // an array class. Decode once, here (ADR 0031 decision one).
            match class_name_to_type(class_name.as_ref()) {
                TypeRef::Unknown => (FrameType::Other, 1),
                ty => (FrameType::Object(ty), 1),
            }
        }
        VerificationType::Null => (FrameType::Null, 1),
        _ => (FrameType::Other, 1),
    };
    FrameEntry { ty, slots }
}

fn frame_type(value: &cafebabe::attributes::VerificationType<'_>) -> FrameType {
    frame_entry(value).ty
}

fn convert_instructions(
    bytecode: &ByteCode<'_>,
    code_len: usize,
    bootstraps: &[BootstrapRef],
) -> Result<Vec<Instruction>, DiagError> {
    let mut out = Vec::with_capacity(bytecode.opcodes.len());
    for (index, (offset, opcode)) in bytecode.opcodes.iter().enumerate() {
        let next = bytecode
            .opcodes
            .get(index + 1)
            .map(|(offset, _)| *offset)
            .unwrap_or(code_len);
        let len = next.saturating_sub(*offset) as u32;
        let pc = *offset as u32;
        let op = resolve_jump(convert_opcode(opcode, bootstraps)?, pc)?;
        out.push(Instruction { pc, len, op });
    }
    Ok(out)
}

fn convert_opcode(opcode: &Opcode<'_>, bootstraps: &[BootstrapRef]) -> Result<Instr, DiagError> {
    Ok(match opcode {
        Opcode::Nop => Instr::Nop,
        Opcode::AconstNull => Instr::AconstNull,
        Opcode::IconstM1 => Instr::Iconst(-1),
        Opcode::Iconst0 => Instr::Iconst(0),
        Opcode::Iconst1 => Instr::Iconst(1),
        Opcode::Iconst2 => Instr::Iconst(2),
        Opcode::Iconst3 => Instr::Iconst(3),
        Opcode::Iconst4 => Instr::Iconst(4),
        Opcode::Iconst5 => Instr::Iconst(5),
        Opcode::Lconst0 => Instr::Lconst(0),
        Opcode::Lconst1 => Instr::Lconst(1),
        Opcode::Fconst0 => Instr::Fconst(0.0),
        Opcode::Fconst1 => Instr::Fconst(1.0),
        Opcode::Fconst2 => Instr::Fconst(2.0),
        Opcode::Dconst0 => Instr::Dconst(0.0),
        Opcode::Dconst1 => Instr::Dconst(1.0),
        Opcode::Bipush(value) => Instr::Iconst(i32::from(*value)),
        Opcode::Sipush(value) => Instr::Iconst(i32::from(*value)),
        Opcode::Ldc(value) | Opcode::LdcW(value) | Opcode::Ldc2W(value) => loadable(value)?,
        Opcode::Iload(slot) => load(*slot, TypeRef::Primitive(crate::model::Primitive::Int)),
        Opcode::Lload(slot) => load(*slot, TypeRef::Primitive(crate::model::Primitive::Long)),
        Opcode::Fload(slot) => load(*slot, TypeRef::Primitive(crate::model::Primitive::Float)),
        Opcode::Dload(slot) => load(*slot, TypeRef::Primitive(crate::model::Primitive::Double)),
        Opcode::Aload(slot) => load(*slot, TypeRef::object()),
        Opcode::Istore(slot) => store(*slot, TypeRef::Primitive(crate::model::Primitive::Int)),
        Opcode::Lstore(slot) => store(*slot, TypeRef::Primitive(crate::model::Primitive::Long)),
        Opcode::Fstore(slot) => store(*slot, TypeRef::Primitive(crate::model::Primitive::Float)),
        Opcode::Dstore(slot) => store(*slot, TypeRef::Primitive(crate::model::Primitive::Double)),
        Opcode::Astore(slot) => store(*slot, TypeRef::object()),
        Opcode::Iinc(slot, incr) => Instr::Iinc {
            slot: *slot,
            incr: *incr,
        },
        Opcode::Pop => Instr::Pop,
        Opcode::Pop2 => Instr::Pop2,
        Opcode::Dup => Instr::Dup,
        Opcode::DupX1 => Instr::DupX1,
        Opcode::DupX2 => Instr::DupX2,
        Opcode::Dup2 => Instr::Dup2,
        Opcode::Dup2X1 => Instr::Dup2X1,
        Opcode::Dup2X2 => Instr::Dup2X2,
        Opcode::Swap => Instr::Swap,
        Opcode::Iadd => Instr::BinOp(BinOpKind::Add),
        Opcode::Ladd => Instr::BinOp(BinOpKind::Add),
        Opcode::Fadd => Instr::BinOp(BinOpKind::Add),
        Opcode::Dadd => Instr::BinOp(BinOpKind::Add),
        Opcode::Isub => Instr::BinOp(BinOpKind::Sub),
        Opcode::Lsub => Instr::BinOp(BinOpKind::Sub),
        Opcode::Fsub => Instr::BinOp(BinOpKind::Sub),
        Opcode::Dsub => Instr::BinOp(BinOpKind::Sub),
        Opcode::Imul => Instr::BinOp(BinOpKind::Mul),
        Opcode::Lmul => Instr::BinOp(BinOpKind::Mul),
        Opcode::Fmul => Instr::BinOp(BinOpKind::Mul),
        Opcode::Dmul => Instr::BinOp(BinOpKind::Mul),
        Opcode::Idiv => Instr::BinOp(BinOpKind::Div),
        Opcode::Ldiv => Instr::BinOp(BinOpKind::Div),
        Opcode::Fdiv => Instr::BinOp(BinOpKind::Div),
        Opcode::Ddiv => Instr::BinOp(BinOpKind::Div),
        Opcode::Irem => Instr::BinOp(BinOpKind::Rem),
        Opcode::Lrem => Instr::BinOp(BinOpKind::Rem),
        Opcode::Frem => Instr::BinOp(BinOpKind::Rem),
        Opcode::Drem => Instr::BinOp(BinOpKind::Rem),
        Opcode::Iand => Instr::BinOp(BinOpKind::And),
        Opcode::Land => Instr::BinOp(BinOpKind::And),
        Opcode::Ior => Instr::BinOp(BinOpKind::Or),
        Opcode::Lor => Instr::BinOp(BinOpKind::Or),
        Opcode::Ixor => Instr::BinOp(BinOpKind::Xor),
        Opcode::Lxor => Instr::BinOp(BinOpKind::Xor),
        Opcode::Ishl => Instr::BinOp(BinOpKind::Shl),
        Opcode::Lshl => Instr::BinOp(BinOpKind::Shl),
        Opcode::Ishr => Instr::BinOp(BinOpKind::Shr),
        Opcode::Lshr => Instr::BinOp(BinOpKind::Shr),
        Opcode::Iushr => Instr::BinOp(BinOpKind::UShr),
        Opcode::Lushr => Instr::BinOp(BinOpKind::UShr),
        Opcode::Ineg => Instr::UnOp(UnOpKind::Neg),
        Opcode::Lneg => Instr::UnOp(UnOpKind::Neg),
        Opcode::Fneg => Instr::UnOp(UnOpKind::Neg),
        Opcode::Dneg => Instr::UnOp(UnOpKind::Neg),
        Opcode::I2l => Instr::Convert {
            to: TypeRef::Primitive(crate::model::Primitive::Long),
        },
        Opcode::I2f => Instr::Convert {
            to: TypeRef::Primitive(crate::model::Primitive::Float),
        },
        Opcode::I2d => Instr::Convert {
            to: TypeRef::Primitive(crate::model::Primitive::Double),
        },
        Opcode::L2i => Instr::Convert {
            to: TypeRef::Primitive(crate::model::Primitive::Int),
        },
        Opcode::L2f => Instr::Convert {
            to: TypeRef::Primitive(crate::model::Primitive::Float),
        },
        Opcode::L2d => Instr::Convert {
            to: TypeRef::Primitive(crate::model::Primitive::Double),
        },
        Opcode::F2i => Instr::Convert {
            to: TypeRef::Primitive(crate::model::Primitive::Int),
        },
        Opcode::F2l => Instr::Convert {
            to: TypeRef::Primitive(crate::model::Primitive::Long),
        },
        Opcode::F2d => Instr::Convert {
            to: TypeRef::Primitive(crate::model::Primitive::Double),
        },
        Opcode::D2i => Instr::Convert {
            to: TypeRef::Primitive(crate::model::Primitive::Int),
        },
        Opcode::D2l => Instr::Convert {
            to: TypeRef::Primitive(crate::model::Primitive::Long),
        },
        Opcode::D2f => Instr::Convert {
            to: TypeRef::Primitive(crate::model::Primitive::Float),
        },
        Opcode::I2b => Instr::Narrow {
            to: crate::model::Primitive::Byte,
        },
        Opcode::I2c => Instr::Narrow {
            to: crate::model::Primitive::Char,
        },
        Opcode::I2s => Instr::Narrow {
            to: crate::model::Primitive::Short,
        },
        Opcode::Lcmp => Instr::Cmp(CmpKind::Long),
        Opcode::Fcmpl => Instr::Cmp(CmpKind::FloatL),
        Opcode::Fcmpg => Instr::Cmp(CmpKind::FloatG),
        Opcode::Dcmpl => Instr::Cmp(CmpKind::DoubleL),
        Opcode::Dcmpg => Instr::Cmp(CmpKind::DoubleG),
        Opcode::Getstatic(reference) => field(reference, true, false)?,
        Opcode::Putstatic(reference) => field(reference, true, true)?,
        Opcode::Getfield(reference) => field(reference, false, false)?,
        Opcode::Putfield(reference) => field(reference, false, true)?,
        Opcode::Invokevirtual(reference) => invoke(reference, InvokeKind::Virtual)?,
        Opcode::Invokespecial(reference) => invoke(reference, InvokeKind::Special)?,
        Opcode::Invokestatic(reference) => invoke(reference, InvokeKind::Static)?,
        Opcode::Invokeinterface(reference, _) => invoke(reference, InvokeKind::Interface)?,
        Opcode::Invokedynamic(indy) => {
            let bootstrap = bootstraps
                .get(usize::from(indy.attr_index))
                .cloned()
                .ok_or_else(|| invalid("invokedynamic bootstrap index is out of bounds"))?;
            Instr::InvokeDynamic {
                name: Arc::from(&*indy.name_and_type.name),
                desc: MethodDescriptor::parse(&indy.name_and_type.descriptor).map_err(invalid)?,
                bootstrap,
            }
        }
        Opcode::New(name) => Instr::New(ClassRef::new(&**name)),
        Opcode::Newarray(kind) => Instr::NewArray {
            array: TypeRef::Array(Box::new(primitive_array_type(*kind)), 1),
            given: 1,
        },
        Opcode::Anewarray(kind) => {
            let element = type_from_object_array(kind);
            // `anewarray [I` appends one dimension to an already-array
            // element type; keep the canonical `Array(base, rank)` shape
            // instead of nesting `Array(Array(Int, 1), 1)`.
            let array = match element {
                TypeRef::Array(base, rank) => TypeRef::Array(base, rank.saturating_add(1)),
                other => TypeRef::Array(Box::new(other), 1),
            };
            Instr::NewArray { array, given: 1 }
        }
        Opcode::Multianewarray(kind, dims) => Instr::NewArray {
            array: type_from_object_array(kind),
            given: *dims,
        },
        Opcode::Arraylength => Instr::ArrayLength,
        Opcode::Aaload => Instr::ArrayLoad {
            elem: TypeRef::Unknown,
        },
        Opcode::Baload => Instr::ArrayLoad {
            elem: TypeRef::Primitive(crate::model::Primitive::Byte),
        },
        Opcode::Caload => Instr::ArrayLoad {
            elem: TypeRef::Primitive(crate::model::Primitive::Char),
        },
        Opcode::Saload => Instr::ArrayLoad {
            elem: TypeRef::Primitive(crate::model::Primitive::Short),
        },
        Opcode::Iaload => Instr::ArrayLoad {
            elem: TypeRef::Primitive(crate::model::Primitive::Int),
        },
        Opcode::Laload => Instr::ArrayLoad {
            elem: TypeRef::Primitive(crate::model::Primitive::Long),
        },
        Opcode::Faload => Instr::ArrayLoad {
            elem: TypeRef::Primitive(crate::model::Primitive::Float),
        },
        Opcode::Daload => Instr::ArrayLoad {
            elem: TypeRef::Primitive(crate::model::Primitive::Double),
        },
        Opcode::Aastore
        | Opcode::Bastore
        | Opcode::Castore
        | Opcode::Sastore
        | Opcode::Iastore
        | Opcode::Lastore
        | Opcode::Fastore
        | Opcode::Dastore => Instr::ArrayStore,
        Opcode::Checkcast(kind) => Instr::CheckCast(type_from_object_array(kind)),
        Opcode::Instanceof(kind) => Instr::InstanceOf(type_from_object_array(kind)),
        Opcode::Monitorenter => Instr::MonitorEnter,
        Opcode::Monitorexit => Instr::MonitorExit,
        Opcode::Ireturn
        | Opcode::Lreturn
        | Opcode::Freturn
        | Opcode::Dreturn
        | Opcode::Areturn
        | Opcode::Return => Instr::Return,
        Opcode::Athrow => Instr::Throw,
        Opcode::Ifeq(target) => branch(CondKind::Eq, *target),
        Opcode::Ifne(target) => branch(CondKind::Ne, *target),
        Opcode::Iflt(target) => branch(CondKind::Lt, *target),
        Opcode::Ifge(target) => branch(CondKind::Ge, *target),
        Opcode::Ifgt(target) => branch(CondKind::Gt, *target),
        Opcode::Ifle(target) => branch(CondKind::Le, *target),
        Opcode::IfIcmpeq(target) => branch(CondKind::ICmpEq, *target),
        Opcode::IfIcmpne(target) => branch(CondKind::ICmpNe, *target),
        Opcode::IfIcmplt(target) => branch(CondKind::ICmpLt, *target),
        Opcode::IfIcmpge(target) => branch(CondKind::ICmpGe, *target),
        Opcode::IfIcmpgt(target) => branch(CondKind::ICmpGt, *target),
        Opcode::IfIcmple(target) => branch(CondKind::ICmpLe, *target),
        Opcode::IfAcmpeq(target) => branch(CondKind::ACmpEq, *target),
        Opcode::IfAcmpne(target) => branch(CondKind::ACmpNe, *target),
        Opcode::Ifnull(target) => branch(CondKind::IsNull, *target),
        Opcode::Ifnonnull(target) => branch(CondKind::NonNull, *target),
        Opcode::Goto(target) => Instr::Goto(*target),
        Opcode::Tableswitch(table) => Instr::Switch(SwitchTable {
            cases: table
                .jumps
                .iter()
                .enumerate()
                .map(|(index, offset)| (table.low.saturating_add(index as i32), *offset))
                .collect(),
            default: table.default,
        }),
        Opcode::Lookupswitch(table) => Instr::Switch(SwitchTable {
            cases: table
                .match_offsets
                .iter()
                .map(|(key, offset)| (*key, *offset))
                .collect(),
            default: table.default,
        }),
        Opcode::Jsr(_) => Instr::Jsr,
        Opcode::Ret(_) => Instr::Ret,
        Opcode::Breakpoint | Opcode::Impdep1 | Opcode::Impdep2 => {
            Instr::Unsupported("reserved opcode")
        }
    })
}

fn resolve_jump(op: Instr, pc: u32) -> Result<Instr, DiagError> {
    let resolve = |target: i32| -> Result<i32, DiagError> {
        let target = i64::from(pc) + i64::from(target);
        i32::try_from(target).map_err(|_| {
            DiagError::new(
                crate::diag::Stage::Classfile,
                crate::diag::DiagCode::InvalidClassfile,
                format!("branch at pc {pc} resolves outside the code array"),
            )
        })
    };
    Ok(match op {
        Instr::Branch { kind, target } => Instr::Branch {
            kind,
            target: resolve(target)?,
        },
        Instr::Goto(target) => Instr::Goto(resolve(target)?),
        Instr::Switch(table) => {
            let mut cases = Vec::with_capacity(table.cases.len());
            for (key, target) in table.cases {
                cases.push((key, resolve(target)?));
            }
            Instr::Switch(SwitchTable {
                cases,
                default: resolve(table.default)?,
            })
        }
        other => other,
    })
}

fn branch(kind: CondKind, target: i32) -> Instr {
    Instr::Branch { kind, target }
}

fn load(slot: u16, ty: TypeRef) -> Instr {
    Instr::Load { slot, ty }
}

fn store(slot: u16, ty: TypeRef) -> Instr {
    Instr::Store { slot, ty }
}

fn loadable(value: &Loadable<'_>) -> Result<Instr, DiagError> {
    match value {
        Loadable::LiteralConstant(literal) => Ok(Instr::Ldc(constant_from_literal(literal))),
        Loadable::ClassInfo(name) => Ok(Instr::Ldc(Constant::Class(class_literal_type(name)))),
        Loadable::MethodHandle(handle) => match method_handle_ref(handle)? {
            Some(handle) => Ok(Instr::Ldc(Constant::MethodHandle(handle))),
            None => Ok(Instr::Unrepresentable("field method handle constant")),
        },
        Loadable::MethodType(desc) => Ok(Instr::Ldc(Constant::MethodType(
            MethodDescriptor::parse(desc).map_err(invalid)?,
        ))),
        Loadable::Dynamic(_) => Ok(Instr::Unrepresentable("dynamic constant")),
    }
}

fn convert_bootstrap(
    entry: &cafebabe::attributes::BootstrapMethodEntry<'_>,
) -> Result<BootstrapRef, DiagError> {
    let method = &entry.method;
    let mut args = Vec::with_capacity(entry.arguments.len());
    for argument in &entry.arguments {
        args.push(convert_bootstrap_arg(argument)?);
    }
    Ok(BootstrapRef {
        owner: ClassRef::new(method.class_name.to_string()),
        name: Arc::from(&*method.member_ref.name),
        desc: MethodDescriptor::parse(&method.member_ref.descriptor).map_err(invalid)?,
        args,
    })
}

fn convert_bootstrap_arg(
    argument: &cafebabe::constant_pool::BootstrapArgument<'_>,
) -> Result<BootstrapArg, DiagError> {
    use cafebabe::constant_pool::BootstrapArgument;
    Ok(match argument {
        BootstrapArgument::LiteralConstant(LiteralConstant::Integer(value)) => {
            BootstrapArg::Int(*value)
        }
        BootstrapArgument::LiteralConstant(LiteralConstant::String(value)) => {
            BootstrapArg::String(Arc::from(&**value))
        }
        BootstrapArgument::LiteralConstant(_) => BootstrapArg::Other,
        BootstrapArgument::ClassInfo(name) => BootstrapArg::Class(ClassRef::new(&**name)),
        BootstrapArgument::MethodType(desc) => {
            BootstrapArg::MethodType(MethodDescriptor::parse(desc).map_err(invalid)?)
        }
        BootstrapArgument::MethodHandle(handle) => match method_handle_ref(handle)? {
            Some(handle) => BootstrapArg::MethodHandle(handle),
            None => BootstrapArg::Other,
        },
    })
}

/// A `CONSTANT_MethodHandle` in the five reference kinds a lambda call site
/// can carry. Field kinds return `None`: they are not part of the vocabulary.
fn method_handle_ref(
    handle: &cafebabe::constant_pool::MethodHandle<'_>,
) -> Result<Option<MethodHandleRef>, DiagError> {
    let Some(kind) = ref_kind(handle.kind) else {
        return Ok(None);
    };
    Ok(Some(MethodHandleRef {
        kind,
        owner: ClassRef::new(handle.class_name.to_string()),
        name: Arc::from(&*handle.member_ref.name),
        desc: MethodDescriptor::parse(&handle.member_ref.descriptor).map_err(invalid)?,
    }))
}

fn ref_kind(kind: cafebabe::constant_pool::ReferenceKind) -> Option<RefKind> {
    use cafebabe::constant_pool::ReferenceKind;
    Some(match kind {
        ReferenceKind::InvokeStatic => RefKind::InvokeStatic,
        ReferenceKind::InvokeVirtual => RefKind::InvokeVirtual,
        ReferenceKind::InvokeSpecial => RefKind::InvokeSpecial,
        ReferenceKind::InvokeInterface => RefKind::InvokeInterface,
        ReferenceKind::NewInvokeSpecial => RefKind::NewInvokeSpecial,
        ReferenceKind::GetField
        | ReferenceKind::GetStatic
        | ReferenceKind::PutField
        | ReferenceKind::PutStatic => return None,
    })
}

fn field(reference: &MemberRef<'_>, is_static: bool, is_put: bool) -> Result<Instr, DiagError> {
    let desc = parse_field_descriptor(&reference.name_and_type.descriptor).map_err(invalid)?;
    let owner = ClassRef::new(reference.class_name.to_string());
    let name = Arc::from(&*reference.name_and_type.name);
    Ok(if is_put {
        Instr::FieldPut {
            owner,
            name,
            desc,
            is_static,
        }
    } else {
        Instr::FieldGet {
            owner,
            name,
            desc,
            is_static,
        }
    })
}

fn invoke(reference: &MemberRef<'_>, kind: InvokeKind) -> Result<Instr, DiagError> {
    Ok(Instr::Invoke {
        kind,
        owner: ClassRef::new(reference.class_name.to_string()),
        name: Arc::from(&*reference.name_and_type.name),
        desc: MethodDescriptor::parse(&reference.name_and_type.descriptor).map_err(invalid)?,
    })
}

fn class_literal_type(name: &str) -> TypeRef {
    class_name_to_type(name)
}

fn primitive_array_type(kind: PrimitiveArrayType) -> TypeRef {
    use crate::model::Primitive;
    let primitive = match kind {
        PrimitiveArrayType::Boolean => Primitive::Boolean,
        PrimitiveArrayType::Char => Primitive::Char,
        PrimitiveArrayType::Float => Primitive::Float,
        PrimitiveArrayType::Double => Primitive::Double,
        PrimitiveArrayType::Byte => Primitive::Byte,
        PrimitiveArrayType::Short => Primitive::Short,
        PrimitiveArrayType::Int => Primitive::Int,
        PrimitiveArrayType::Long => Primitive::Long,
    };
    TypeRef::Primitive(primitive)
}

fn type_from_object_array(kind: &ObjectArrayType<'_>) -> TypeRef {
    match kind {
        ObjectArrayType::ArrayType(descriptor) => type_from_field(descriptor),
        ObjectArrayType::BinaryName(name) => TypeRef::Class(ClassRef::new(&**name)),
    }
}

fn type_from_field(descriptor: &CafeFieldDescriptor<'_>) -> TypeRef {
    let base = match &descriptor.field_type {
        FieldType::Byte => TypeRef::Primitive(crate::model::Primitive::Byte),
        FieldType::Char => TypeRef::Primitive(crate::model::Primitive::Char),
        FieldType::Double => TypeRef::Primitive(crate::model::Primitive::Double),
        FieldType::Float => TypeRef::Primitive(crate::model::Primitive::Float),
        FieldType::Integer => TypeRef::Primitive(crate::model::Primitive::Int),
        FieldType::Long => TypeRef::Primitive(crate::model::Primitive::Long),
        FieldType::Short => TypeRef::Primitive(crate::model::Primitive::Short),
        FieldType::Boolean => TypeRef::Primitive(crate::model::Primitive::Boolean),
        FieldType::Object(name) => TypeRef::Class(ClassRef::new(&**name)),
    };
    if descriptor.dimensions == 0 {
        base
    } else {
        TypeRef::Array(Box::new(base), descriptor.dimensions)
    }
}

fn method_descriptor(
    descriptor: &cafebabe::descriptors::MethodDescriptor<'_>,
) -> Result<MethodDescriptor, DiagError> {
    let params = descriptor.parameters.iter().map(type_from_field).collect();
    let ret = match &descriptor.return_type {
        ReturnDescriptor::Void => TypeRef::void(),
        ReturnDescriptor::Return(field) => type_from_field(field),
    };
    Ok(MethodDescriptor { params, ret })
}

fn constant_from_literal(literal: &LiteralConstant<'_>) -> Constant {
    match literal {
        LiteralConstant::Integer(value) => Constant::Int(*value),
        LiteralConstant::Float(value) => Constant::Float(*value),
        LiteralConstant::Long(value) => Constant::Long(*value),
        LiteralConstant::Double(value) => Constant::Double(*value),
        LiteralConstant::String(value) => Constant::String(Arc::from(&**value)),
        LiteralConstant::StringBytes(bytes) => decode_string_bytes(bytes),
    }
}

/// Decode a JVM `CONSTANT_Utf8` value that is used as a Java string literal.
///
/// `cesu8` handles the normal case (including CESU-8 surrogate pairs and the
/// modified NUL encoding). Unpaired surrogates are valid UTF-16 constants but
/// not valid UTF-8, so they fall back to a permissive MUTF-8 decoder that keeps
/// each code unit. Well-formedness is still checked; only genuinely malformed
/// bytes become `StringRaw` (and therefore `Unrepresentable` downstream).
fn decode_string_bytes(bytes: &[u8]) -> Constant {
    if let Ok(text) = cesu8::from_java_cesu8(bytes) {
        return Constant::String(Arc::from(&*text));
    }
    match decode_utf16_units(bytes) {
        Some(units) => Constant::StringUtf16(Arc::from(units.into_boxed_slice())),
        None => Constant::StringRaw(Arc::from(bytes)),
    }
}

fn decode_utf16_units(bytes: &[u8]) -> Option<Vec<u16>> {
    let mut units = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let first = *bytes.get(index)?;
        match first {
            0x00..=0x7f => {
                units.push(u16::from(first));
                index += 1;
            }
            0xc0 => {
                if *bytes.get(index + 1)? != 0x80 {
                    return None;
                }
                units.push(0);
                index += 2;
            }
            0xc1..=0xdf => {
                let second = *bytes.get(index + 1)?;
                if !is_continuation(second) {
                    return None;
                }
                let unit = (u16::from(first & 0x1f) << 6) | u16::from(second & 0x3f);
                if unit < 0x80 {
                    return None;
                }
                units.push(unit);
                index += 2;
            }
            0xe0..=0xef => {
                let second = *bytes.get(index + 1)?;
                let third = *bytes.get(index + 2)?;
                if !is_continuation(second) || !is_continuation(third) {
                    return None;
                }
                let unit = (u16::from(first & 0x0f) << 12)
                    | (u16::from(second & 0x3f) << 6)
                    | u16::from(third & 0x3f);
                if unit < 0x800 {
                    return None;
                }
                units.push(unit);
                index += 3;
            }
            _ => return None,
        }
    }
    Some(units)
}

fn is_continuation(byte: u8) -> bool {
    byte & 0xc0 == 0x80
}

fn convert_handler(entry: &ExceptionTableEntry<'_>) -> HandlerView {
    HandlerView {
        start_pc: u32::from(entry.start_pc),
        end_pc: u32::from(entry.end_pc),
        handler_pc: u32::from(entry.handler_pc),
        catch_type: entry.catch_type.as_ref().map(|name| ClassRef::new(&**name)),
    }
}

fn local_var(entry: &LocalVariableEntry<'_>) -> LocalVarEntry {
    LocalVarEntry {
        slot: entry.index,
        name: Arc::from(&*entry.name),
        ty: type_from_field(&entry.descriptor),
        start_pc: u32::from(entry.start_pc),
        length: u32::from(entry.length),
    }
}

fn local_var_type(entry: &LocalVariableTypeEntry<'_>) -> LocalVarTypeEntry {
    LocalVarTypeEntry {
        slot: entry.index,
        name: Arc::from(&*entry.name),
        signature: SignatureRef::new(&*entry.signature),
        start_pc: u32::from(entry.start_pc),
        length: u32::from(entry.length),
    }
}

fn flags(bits: u16) -> AccessFlags {
    AccessFlags::from_bits_truncate(bits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cafebabe::constant_pool::LiteralConstant;

    fn decode(bytes: &[u8]) -> Constant {
        constant_from_literal(&LiteralConstant::StringBytes(bytes))
    }

    #[test]
    fn decodes_cesu8_surrogate_pairs_to_scalars() {
        // U+10401 encoded as a CESU-8 surrogate pair.
        assert_eq!(
            decode(&[0xed, 0xa0, 0x81, 0xed, 0xb0, 0x81]),
            Constant::String(Arc::from("\u{10401}"))
        );
    }

    #[test]
    fn decodes_unpaired_surrogates_as_utf16_units() {
        assert_eq!(
            decode(&[0xed, 0xa0, 0x80]),
            Constant::StringUtf16(Arc::from(vec![0xd800].into_boxed_slice()))
        );
        assert_eq!(
            decode(&[0x41, 0xed, 0xbf, 0xbf]),
            Constant::StringUtf16(Arc::from(vec![0x41, 0xdfff].into_boxed_slice()))
        );
    }

    #[test]
    fn decodes_modified_utf8_nul() {
        assert_eq!(
            decode(&[0x61, 0xc0, 0x80, 0x62]),
            Constant::String(Arc::from("a\u{0}b"))
        );
    }

    #[test]
    fn malformed_string_bytes_fall_back_to_raw() {
        let constant = decode(&[0x80, 0x41]);
        assert!(matches!(constant, Constant::StringRaw(_)));
        assert!(constant.java_literal().is_none());
    }

    /// `Object_variable_info` names a `CONSTANT_Class`, and JVMS 8 §4.4.1 lets
    /// that be an array class. The descriptor is decoded here, once.
    #[test]
    fn an_array_frame_entry_decodes_its_descriptor() {
        use cafebabe::attributes::VerificationType;

        let entry = frame_entry(&VerificationType::Object {
            class_name: std::borrow::Cow::Borrowed("[I"),
        });
        assert_eq!(entry.slots, 1);
        assert!(
            matches!(
                entry.ty,
                FrameType::Object(TypeRef::Array(ref element, 1))
                    if **element == TypeRef::Primitive(crate::model::Primitive::Int)
            ),
            "expected an int[] frame, got {:?}",
            entry.ty
        );

        let entry = frame_entry(&VerificationType::Object {
            class_name: std::borrow::Cow::Borrowed("[[Ljava/lang/String;"),
        });
        assert!(matches!(entry.ty, FrameType::Object(TypeRef::Array(_, 2))));

        // A plain class name stays a class.
        let entry = frame_entry(&VerificationType::Object {
            class_name: std::borrow::Cow::Borrowed("java/lang/String"),
        });
        assert!(matches!(entry.ty, FrameType::Object(TypeRef::Class(_))));

        // A truncated descriptor loses this one entry, not the frame.
        let entry = frame_entry(&VerificationType::Object {
            class_name: std::borrow::Cow::Borrowed("[Ljava/lang/String"),
        });
        assert!(matches!(entry.ty, FrameType::Other));
        assert_eq!(entry.slots, 1);
    }
}
