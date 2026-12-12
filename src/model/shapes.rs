//! Instruction-stream shape extraction for the two cross-classfile synthetic
//! families (ADR 0022 §1/§2/§5, §11). A sibling method is never lifted into
//! IR-A: the extractors read `CodeView` directly, which is all the class pool
//! promises.
//!
//! The decoders are pure functions over metadata, so they live next to the
//! data and every caller reaches them the same way: `classpool::shapes`
//! re-exports them for the pool, and `passes` uses them without depending on
//! the pool implementation.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::model::synthetic::AccessorShape;
use crate::model::{
    AccessFlags, ClassFile, ClassRef, CodeView, Instr, InvokeKind, MethodDescriptor, TypeRef,
};

/// ADR 0022 §1: synthetic, no interfaces, `Object` superclass, at least one
/// field and every field an `ACC_SYNTHETIC` `[I` `$SwitchMap$…`, at most a
/// `<clinit>` among the methods. javac's extra `EnclosingMethod`/`InnerClasses`
/// entry is the expected shape but not part of the verdict.
pub(crate) fn is_switch_map_holder(class: &ClassFile) -> bool {
    let flags = class.access;
    if !flags.contains(AccessFlags::SYNTHETIC)
        || flags.contains(AccessFlags::INTERFACE)
        || flags.contains(AccessFlags::ENUM)
        || flags.contains(AccessFlags::ANNOTATION)
    {
        return false;
    }
    if class.super_class.as_ref().map(ClassRef::as_str) != Some("java/lang/Object")
        || !class.interfaces.is_empty()
    {
        return false;
    }
    if class.fields.is_empty() {
        return false;
    }
    let int_array = TypeRef::Array(Box::new(TypeRef::int()), 1);
    if !class.fields.iter().all(|field| {
        field.flags.contains(AccessFlags::SYNTHETIC)
            && field.name.starts_with("$SwitchMap$")
            && field.desc == int_array
    }) {
        return false;
    }
    class
        .methods
        .iter()
        .all(|method| &*method.name == "<clinit>")
}

/// Decode one synthetic `access$NNN` body (ADR 0022 §2):
///
/// ```text
/// shape := parameter_load* one_member_access return*
/// ```
///
/// No branch, no exception handler and no second access. The accessed member's
/// owner must be the accessor's declaring class, the receiver of an instance
/// access is parameter 0, and every other parameter is passed through in
/// order. Anything else is "shape not matched".
pub(crate) fn decode_accessor(
    class: &ClassRef,
    desc: &MethodDescriptor,
    code: &CodeView,
) -> Option<AccessorShape> {
    if !code.handlers.is_empty() {
        return None;
    }
    // Parameter index by slot, for a `static` accessor (identity requires
    // `ACC_STATIC`, so slots start at 0).
    let mut slots: BTreeMap<u16, u16> = BTreeMap::new();
    let mut slot = 0u16;
    for (index, param) in desc.params.iter().enumerate() {
        let index = u16::try_from(index).ok()?;
        slots.insert(slot, index);
        slot = slot.checked_add(param.slot_width())?;
    }

    let mut loads: Vec<u16> = Vec::new();
    let mut access: Option<&Instr> = None;
    for instruction in &code.instrs {
        match &instruction.op {
            Instr::Load { slot, .. } if access.is_none() => {
                loads.push(*slots.get(slot)?);
            }
            Instr::FieldGet { .. } | Instr::FieldPut { .. } | Instr::Invoke { .. }
                if access.is_none() =>
            {
                access = Some(&instruction.op);
            }
            Instr::Return => {}
            // A write accessor returns the value it stored, which javac shapes
            // as a `dup_x1` before the `putfield`; `pop`/`swap` are the same
            // kind of pure stack plumbing. None of them can hide a second
            // member access.
            Instr::Dup
            | Instr::DupX1
            | Instr::DupX2
            | Instr::Dup2
            | Instr::Dup2X1
            | Instr::Dup2X2
            | Instr::Swap
            | Instr::Pop
            | Instr::Pop2
            | Instr::Nop => {}
            _ => return None,
        }
    }
    // Parameter loads must cover exactly the formal parameters, in order: a
    // partial load would leave a hole the call site cannot fill, and a
    // reordering would mismatch the member's own signature.
    let expected: Vec<u16> = (0..u16::try_from(desc.params.len()).ok()?).collect();
    if loads != expected {
        return None;
    }
    let args = |from: usize| expected.iter().copied().skip(from).collect::<Vec<_>>();

    match access? {
        Instr::FieldGet {
            owner,
            name,
            desc: field,
            is_static,
        } => {
            if owner != class || desc.ret != *field {
                return None;
            }
            Some(AccessorShape::FieldGet {
                owner: owner.clone(),
                name: name.clone(),
                desc: field.clone(),
                is_static: *is_static,
                args: if *is_static { Vec::new() } else { args(0) },
            })
        }
        Instr::FieldPut {
            owner,
            name,
            desc: field,
            is_static,
        } => {
            if owner != class || desc.ret != *field {
                return None;
            }
            // A write accessor returns the value it stored, so its value
            // parameter is the first non-receiver argument.
            Some(AccessorShape::FieldPut {
                owner: owner.clone(),
                name: name.clone(),
                desc: field.clone(),
                is_static: *is_static,
                args: args(0),
            })
        }
        Instr::Invoke {
            kind,
            owner,
            name,
            desc: invoked,
        } => {
            if owner != class || desc.ret != invoked.ret {
                return None;
            }
            if matches!(kind, InvokeKind::Dynamic { .. }) {
                return None;
            }
            // IR-B spells an instance invoke's receiver as `args[0]`, so the
            // shape keeps every parameter, receiver included.
            if *kind != InvokeKind::Static && expected.is_empty() {
                return None;
            }
            Some(AccessorShape::Invoke {
                kind: kind.clone(),
                owner: owner.clone(),
                name: name.clone(),
                desc: invoked.clone(),
                args: args(0),
            })
        }
        _ => None,
    }
}

/// One `$SwitchMap$…` assignment of a holder's `<clinit>`: `k → (E, C)`.
pub(crate) type SwitchMap = BTreeMap<i32, (ClassRef, Arc<str>)>;

/// Decode the `$SwitchMap$…` assignments a holder's `<clinit>` performs
/// (ADR 0022 §5 condition 2):
///
/// ```text
/// getstatic H.S ; getstatic E.C ; invokevirtual E.ordinal()I ; iconst k ; iastore
/// ```
///
/// Every assignment may sit in its own `try { } catch (NoSuchFieldError) { }`,
/// so `goto`, `astore` and `return` between assignments are allowed, as is the
/// array creation prologue. Anything else — a second access shape, a value the
/// pattern does not explain — makes the whole decode fail (`None`).
///
/// The glue is checked, not just tolerated: every `goto` must land on the start
/// of an assignment this decode found, or on a `return`. That is javac's shape
/// (each `try` block jumps past its handler) and nothing else; a non-javac
/// `<clinit>` that jumps into the middle of a pattern, out of the method or into
/// an unexplained block is rejected rather than mis-decoded into a mapping that
/// would silently print the wrong `case` labels.
pub(crate) fn decode_switch_map(code: &CodeView, field: &str) -> Option<SwitchMap> {
    let mut map: SwitchMap = BTreeMap::new();
    let mut index = 0usize;
    let mut assignments = 0usize;
    // `pc`s a `goto` may target: the boundary of a decoded assignment, or a
    // `return` (javac's last assignment jumps past its handler to it).
    let mut boundaries: BTreeSet<u32> = BTreeSet::new();
    let mut jumps: Vec<u32> = Vec::new();
    while let Some(instruction) = code.instrs.get(index) {
        let Instr::FieldGet {
            name,
            desc,
            is_static: true,
            ..
        } = &instruction.op
        else {
            if prologue(&instruction.op, field) {
                index += 1;
                continue;
            }
            return None;
        };
        if &**name != field || *desc != TypeRef::Array(Box::new(TypeRef::int()), 1) {
            return None;
        }
        let Instr::FieldGet {
            owner,
            name: constant,
            desc: constant_desc,
            is_static: true,
        } = &code.instrs.get(index + 1)?.op
        else {
            return None;
        };
        if *constant_desc != TypeRef::Class(owner.clone()) {
            return None;
        }
        let ordinal = &code.instrs.get(index + 2)?.op;
        if !matches!(
            ordinal,
            Instr::Invoke {
                kind: InvokeKind::Virtual,
                name,
                desc,
                ..
            } if &**name == "ordinal" && desc.to_string() == "()I"
        ) {
            return None;
        }
        let Instr::Iconst(key) = code.instrs.get(index + 3)?.op else {
            return None;
        };
        if !matches!(code.instrs.get(index + 4)?.op, Instr::ArrayStore) {
            return None;
        }
        if key == 0 {
            // javac numbers from 1; 0 means "no mapping" (ADR 0022 §5).
            return None;
        }
        if map.insert(key, (owner.clone(), constant.clone())).is_some() {
            return None;
        }
        boundaries.insert(instruction.pc);
        assignments += 1;
        index += 5;
    }
    if assignments == 0 {
        return None;
    }
    for instruction in &code.instrs {
        match instruction.op {
            Instr::Return => {
                boundaries.insert(instruction.pc);
            }
            Instr::Goto(target) => jumps.push(u32::try_from(target).ok()?),
            _ => {}
        }
    }
    if jumps.iter().any(|target| !boundaries.contains(target)) {
        return None;
    }
    Some(map)
}

/// The instructions a holder's `<clinit>` may carry outside an assignment:
/// the array creation prologue, and the `goto`/`astore`/`return` glue the
/// per-assignment `try` blocks leave behind.
fn prologue(op: &Instr, field: &str) -> bool {
    match op {
        Instr::Goto(_) | Instr::Store { .. } | Instr::Return | Instr::AconstNull => true,
        Instr::ArrayLength | Instr::NewArray { .. } => true,
        Instr::FieldPut {
            name,
            is_static: true,
            ..
        } => &**name == field,
        Instr::Invoke {
            kind: InvokeKind::Static,
            name,
            ..
        } => &**name == "values",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Instruction, Primitive};

    fn code(instrs: Vec<Instr>) -> CodeView {
        CodeView {
            max_stack: 4,
            max_locals: 4,
            code_len: 0,
            instrs: instrs
                .into_iter()
                .enumerate()
                .map(|(index, op)| Instruction {
                    pc: index as u32,
                    len: 1,
                    op,
                })
                .collect(),
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        }
    }

    fn load(slot: u16) -> Instr {
        Instr::Load {
            slot,
            ty: TypeRef::Class(ClassRef::new("demo/O")),
        }
    }

    fn desc(text: &str) -> MethodDescriptor {
        MethodDescriptor::parse(text).expect("test descriptor")
    }

    #[test]
    fn field_read_and_write_shapes_are_recognised() {
        let owner = ClassRef::new("demo/O");
        let read = code(vec![
            load(0),
            Instr::FieldGet {
                owner: owner.clone(),
                name: Arc::from("f"),
                desc: TypeRef::int(),
                is_static: false,
            },
            Instr::Return,
        ]);
        let shape = decode_accessor(&owner, &desc("(Ldemo/O;)I"), &read).expect("read shape");
        assert_eq!(
            shape,
            AccessorShape::FieldGet {
                owner: owner.clone(),
                name: Arc::from("f"),
                desc: TypeRef::int(),
                is_static: false,
                args: vec![0],
            }
        );

        let write = code(vec![
            load(0),
            load(1),
            Instr::FieldPut {
                owner: owner.clone(),
                name: Arc::from("f"),
                desc: TypeRef::int(),
                is_static: false,
            },
            Instr::Return,
        ]);
        let shape = decode_accessor(&owner, &desc("(Ldemo/O;I)I"), &write).expect("write shape");
        assert!(shape.writes());
        assert_eq!(shape.args(), &[0, 1]);
    }

    #[test]
    fn a_shape_outside_the_grammar_is_not_a_match() {
        let owner = ClassRef::new("demo/O");
        // A second member access.
        let twice = code(vec![
            load(0),
            Instr::FieldGet {
                owner: owner.clone(),
                name: Arc::from("f"),
                desc: TypeRef::int(),
                is_static: false,
            },
            Instr::FieldGet {
                owner: owner.clone(),
                name: Arc::from("g"),
                desc: TypeRef::int(),
                is_static: false,
            },
            Instr::Return,
        ]);
        assert!(decode_accessor(&owner, &desc("(Ldemo/O;)I"), &twice).is_none());

        // A parameter the body never loads.
        let partial = code(vec![
            load(0),
            Instr::FieldGet {
                owner: owner.clone(),
                name: Arc::from("f"),
                desc: TypeRef::int(),
                is_static: false,
            },
            Instr::Return,
        ]);
        assert!(decode_accessor(&owner, &desc("(Ldemo/O;I)I"), &partial).is_none());

        // A branch.
        let mut branchy = twice;
        branchy.instrs[1].op = Instr::Branch {
            kind: crate::model::CondKind::Eq,
            target: 4,
        };
        assert!(decode_accessor(&owner, &desc("(Ldemo/O;)I"), &branchy).is_none());
        let _ = Primitive::Long;
    }

    #[test]
    fn switch_map_assignments_decode_through_their_try_blocks() {
        let holder = ClassRef::new("demo/Outer$1");
        let color = ClassRef::new("demo/Color");
        let field = "$SwitchMap$demo$Color";
        let get_map = Instr::FieldGet {
            owner: holder.clone(),
            name: Arc::from(field),
            desc: TypeRef::Array(Box::new(TypeRef::int()), 1),
            is_static: true,
        };
        let constant = |name: &str| Instr::FieldGet {
            owner: color.clone(),
            name: Arc::from(name),
            desc: TypeRef::Class(color.clone()),
            is_static: true,
        };
        let ordinal = Instr::Invoke {
            kind: InvokeKind::Virtual,
            owner: color.clone(),
            name: Arc::from("ordinal"),
            desc: desc("()I"),
        };
        let shaper = code(vec![
            Instr::Invoke {
                kind: InvokeKind::Static,
                owner: color.clone(),
                name: Arc::from("values"),
                desc: desc("()[Ldemo/Color;"),
            },
            Instr::ArrayLength,
            Instr::NewArray {
                array: TypeRef::int(),
                given: 1,
            },
            Instr::FieldPut {
                owner: holder.clone(),
                name: Arc::from(field),
                desc: TypeRef::Array(Box::new(TypeRef::int()), 1),
                is_static: true,
            },
            get_map.clone(),
            constant("RED"),
            ordinal.clone(),
            Instr::Iconst(1),
            Instr::ArrayStore,
            // javac jumps past the handler to the next assignment.
            Instr::Goto(11),
            Instr::Store {
                slot: 0,
                ty: TypeRef::Class(ClassRef::new("java/lang/NoSuchFieldError")),
            },
            get_map.clone(),
            constant("GREEN"),
            ordinal,
            Instr::Iconst(2),
            Instr::ArrayStore,
            Instr::Return,
        ]);
        let map = decode_switch_map(&shaper, field).expect("map");
        assert_eq!(map.len(), 2);
        assert_eq!(map[&1].1.as_ref(), "RED");
        assert_eq!(map[&2].1.as_ref(), "GREEN");
        // A different map name has no assignments here.
        assert!(decode_switch_map(&shaper, "$SwitchMap$demo$Other").is_none());

        // The glue is checked: a jump into an assignment, onto the handler or
        // outside the method is not javac's shape (ADR 0022 §5 condition 2).
        for target in [12i32, 10, 0, 99, -1] {
            let mut broken = shaper.clone();
            assert!(
                matches!(broken.instrs[9].op, Instr::Goto(11)),
                "the fixture keeps its jump at index 9"
            );
            broken.instrs[9].op = Instr::Goto(target);
            assert!(
                decode_switch_map(&broken, field).is_none(),
                "a goto to {target} is not a decoded assignment boundary"
            );
        }

        // A `return` is a boundary too: the last assignment of a real holder
        // jumps over its handler to the method's exit.
        let mut last = shaper.clone();
        last.instrs[9].op = Instr::Goto(16);
        assert!(decode_switch_map(&last, field).is_some());
    }
}
