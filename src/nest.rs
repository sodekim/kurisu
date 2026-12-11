//! Nested-class lowering.
//!
//! `model::nest_plan` is the single `InnerClasses` / `EnclosingMethod` reader.
//! This stage consumes the same plan that `emit::prepare` later uses:
//!
//! - `this$k` reads become `ValueOp::OuterThis`;
//! - a recovered non-static member class drops the external-instance `putfield`
//!   and renders the constructor without its leading parameter (slots keep
//!   their identity);
//! - `this(...)` delegations drop the external-instance argument;
//! - accessor-constructor marker parameters (`<Owner>$<n>`) and their `null`
//!   arguments are trimmed at `super`/`this`/`new` call sites.
//!
//! The IR-B call-site checks (`access$`, `$SwitchMap`, local/anonymous class
//! references) live in the second half of this module and run after `passes`.

use crate::diag::{DiagCode, DiagError, Stage};
use crate::ir::cfg::Cfg;
use crate::ir::value::{
    CtorHead, CtorTarget, EffectMask, InvokeKind, LocalId, ValueArena, ValueOp,
};

use crate::model::{nest_plan, ClassFile, ClassRef, Constant, MethodInfo, NestPlan, TypeRef};

pub(crate) fn plan(class: &ClassFile) -> NestPlan {
    nest_plan(class)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn lower(
    cfg: &Cfg,
    class: &ClassFile,
    method: &MethodInfo,
    values: &mut ValueArena,
    ctor_head: &mut Option<CtorHead>,
    plan: &NestPlan,
    allow_local: bool,
    synth: &mut crate::model::SyntheticPlan,
) -> Result<(), DiagError> {
    let is_ctor = &*method.name == "<init>";
    if plan.restored {
        let level = if is_ctor {
            let Some(level) = plan.outer_level() else {
                return Err(internal("restored member class has no host level"));
            };
            // Rewrite the parameter first: a constructor may read the
            // enclosing instance parameter directly (`aload_1`), and the
            // `this$k` chain then starts from that `OuterThis`.
            rewrite_external_param_reads(values, level);
            Some(level)
        } else {
            None
        };
        rewrite_outer_reads(class, values, plan)?;
        if let Some(level) = level {
            drop_outer_stores(class, values, plan, level)?;
            drop_delegated_external_arg(values, ctor_head, level)?;
        }
    }
    if let Some(head) = ctor_head.as_mut() {
        let target = match head.target {
            CtorTarget::Super => class.super_class.clone(),
            CtorTarget::This => Some(class.this_class.clone()),
        };
        if let Some(target) = target {
            let verdict = trim_accessor_head(values, head, &target, plan, class)?;
            if verdict == Verdict::Mismatch {
                return Err(DiagError::new(
                    Stage::Nest,
                    DiagCode::CtorUnrepresentable,
                    format!(
                        "constructor head targets {} through an unresolved accessor constructor",
                        target.source_name()
                    ),
                ));
            }
        }
    }
    for id in 0..values.values.len() {
        reject_unresolved_refs(class, values, id, plan, allow_local)?;
        rewrite_accessor_invoke(class, values, id, plan, synth)?;
    }

    let extra: Vec<_> = ctor_head
        .as_ref()
        .map(|head| head.args.clone())
        .unwrap_or_default();
    values.uses = crate::analysis::compute_uses(cfg, values, &extra);
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Verdict {
    Untouched,
    Trimmed,
    Mismatch,
}

/// `this$k` (or `this$1.this$0`) reads become `OuterThis`. The receiver must
/// be the `this` root that belongs to the field's owner; anything else would
/// silently drop the field later, so it is a method-level rejection.
fn rewrite_outer_reads(
    class: &ClassFile,
    values: &mut ValueArena,
    plan: &NestPlan,
) -> Result<(), DiagError> {
    for id in 0..values.values.len() {
        let (owner, name, desc, bci) = match &values.values[id].op {
            ValueOp::FieldGet {
                owner,
                name,
                desc,
                is_static: false,
            } => (
                owner.clone(),
                name.clone(),
                desc.clone(),
                values.values[id].bci,
            ),
            _ => continue,
        };
        let Some(depth) = plan.chain.iter().position(|level| level.class == owner) else {
            continue;
        };
        if depth == 0 {
            continue;
        }
        let level = depth - 1;
        if *name != format!("this${level}") {
            continue;
        }
        let Some(host) = plan.chain.get(level) else {
            continue;
        };
        if desc != TypeRef::Class(host.class.clone()) {
            continue;
        }
        let target_ok = values.values[id]
            .args
            .first()
            .and_then(|target| values.get(*target))
            .is_some_and(|target| match &target.op {
                ValueOp::LocalGet(local) => {
                    local.slot == 0 && local.version == 0 && depth == plan.input_depth()
                }
                ValueOp::OuterThis { level: seen } => *seen as usize == depth,
                _ => false,
            });
        if !target_ok {
            return Err(DiagError::new(
                Stage::Nest,
                DiagCode::Unrepresentable,
                format!(
                    "external instance read {} on a receiver that is not this, in {}",
                    name,
                    class.this_class.source_name()
                ),
            )
            .at_bci(bci));
        }
        let value = &mut values.values[id];
        value.op = ValueOp::OuterThis {
            level: level as u32,
        };
        value.args.clear();
        value.effects = EffectMask::PURE;
    }
    Ok(())
}

/// The omitted constructor parameter keeps its slot (`LocalId` identity
/// never changes); every use prints as `Outer.this`.
fn rewrite_external_param_reads(values: &mut ValueArena, level: u32) {
    for value in &mut values.values {
        if let ValueOp::LocalGet(LocalId {
            slot: 1,
            version: 0,
        }) = value.op
        {
            value.op = ValueOp::OuterThis { level };
            value.args.clear();
            value.effects = EffectMask::PURE;
        }
    }
}

/// The `putfield this$k` before `super()` disappears: `convert` already
/// prints the `CtorCall` first, so a retained store lands after `super()`.
fn drop_outer_stores(
    class: &ClassFile,
    values: &mut ValueArena,
    plan: &NestPlan,
    level: u32,
) -> Result<(), DiagError> {
    let name = format!("this${level}");
    let Some(host) = plan.chain.get(level as usize) else {
        return Ok(());
    };
    let expected = TypeRef::Class(host.class.clone());
    for id in 0..values.values.len() {
        let matches = matches!(
            &values.values[id].op,
            ValueOp::FieldPut {
                owner,
                name: field,
                desc,
                is_static: false,
            } if owner == &class.this_class
                && **field == name
                && desc == &expected
        );
        if !matches {
            continue;
        }
        let target_ok = values.values[id]
            .args
            .first()
            .and_then(|target| values.get(*target))
            .is_some_and(|target| {
                matches!(
                    target.op,
                    ValueOp::LocalGet(LocalId {
                        slot: 0,
                        version: 0
                    })
                )
            });
        if !target_ok {
            return Err(DiagError::new(
                Stage::Nest,
                DiagCode::Unrepresentable,
                "external instance assignment does not target this",
            ));
        }
        // Effect-only nodes must land as statements; a pure zero constant
        // with no uses is dropped by `convert`'s dead-value rule.
        let value = &mut values.values[id];
        value.op = ValueOp::Const(Constant::Int(0));
        value.args.clear();
        value.effects = EffectMask::PURE;
    }
    Ok(())
}

/// `this(...)` re-inserts the enclosing instance when recompiled, so javac's
/// first argument disappears from the source form.
fn drop_delegated_external_arg(
    values: &ValueArena,
    ctor_head: &mut Option<CtorHead>,
    level: u32,
) -> Result<(), DiagError> {
    let Some(head) = ctor_head.as_mut() else {
        return Ok(());
    };
    if head.target != CtorTarget::This || head.args.is_empty() {
        return Ok(());
    }
    let first = head.args[0];
    let is_external = values.get(first).is_some_and(
        |value| matches!(value.op, ValueOp::OuterThis { level: seen } if seen == level),
    );
    if is_external {
        head.args.remove(0);
        if !head.desc.params.is_empty() {
            head.desc.params.remove(0);
        }
        return Ok(());
    }
    Err(DiagError::new(
        Stage::Nest,
        DiagCode::Unrepresentable,
        "this(...) delegation does not pass the enclosing instance first",
    ))
}

/// Trim a trailing accessor-constructor marker from a `super(...)`/`this(...)`
/// head. `Mismatch` means the target lives outside the unit and the trailing
/// marker does not describe it; `super` then fails class-level.
fn trim_accessor_head(
    values: &mut ValueArena,
    head: &mut CtorHead,
    target: &ClassRef,
    plan: &NestPlan,
    class: &ClassFile,
) -> Result<Verdict, DiagError> {
    let Some(last) = head.desc.params.last().cloned() else {
        return Ok(Verdict::Untouched);
    };
    if !marker_matches(&last, target) {
        // ADR 0021 §7: a constant body's `super(...)` targets its enclosing
        // enum, which the body's own `NestPlan` cannot see (it has no chain).
        if marker_like(&last) && !in_unit(plan, target) && !is_enclosing(class, target) {
            return Ok(Verdict::Mismatch);
        }
        return Ok(Verdict::Untouched);
    }
    let Some(last_arg) = head.args.last().copied() else {
        return Ok(Verdict::Mismatch);
    };
    if !is_null(values, last_arg) {
        return Ok(Verdict::Mismatch);
    }
    head.desc.params.pop();
    head.args.pop();
    Ok(Verdict::Trimmed)
}

/// Trim the marker parameter and its `null` argument from one `new T(...)`
/// call site. A mismatch is a method-level rejection (ADR 0012 §7).
fn rewrite_accessor_invoke(
    class: &ClassFile,
    values: &mut ValueArena,
    id: usize,
    plan: &NestPlan,
    synth: &mut crate::model::SyntheticPlan,
) -> Result<(), DiagError> {
    // `access$NNN` call sites are not decided here: `accessors` owns the
    // inline / keep / refuse ladder (ADR 0022 §3/§4).
    if let ValueOp::Invoke { name, .. } = &values.values[id].op {
        if name.starts_with("access$") {
            return Ok(());
        }
    }
    let (owner, desc, args_len) = match &values.values[id].op {
        ValueOp::Invoke {
            kind: InvokeKind::Special,
            owner,
            name,
            desc,
        } if &**name == "<init>" => (owner.clone(), desc.clone(), values.values[id].args.len()),
        _ => return Ok(()),
    };
    // A non-static member class constructor takes the enclosing instance as
    // its first descriptor parameter. From inside the unit, javac passes
    // `this`; every other receiver shape needs `expr.new`, which v0.1 rejects.
    if plan.is_non_static_member(&owner) && !desc.params.is_empty() {
        if args_len < 2 {
            return Err(DiagError::new(
                Stage::Nest,
                DiagCode::Unrepresentable,
                format!("new {} lacks its enclosing instance", owner.source_name()),
            ));
        }
        let receiver = values.values[id].args[1];
        let receiver_is_this = values.get(receiver).is_some_and(|value| {
            matches!(
                value.op,
                ValueOp::LocalGet(LocalId {
                    slot: 0,
                    version: 0
                })
            )
        });
        if !receiver_is_this {
            return Err(DiagError::new(
                Stage::Nest,
                DiagCode::Unrepresentable,
                format!(
                    "qualified new {} needs `expr.new`, which v0.1 cannot express",
                    owner.source_name()
                ),
            ));
        }
        let value = &mut values.values[id];
        if let ValueOp::Invoke { desc, .. } = &mut value.op {
            desc.params.remove(0);
        }
        value.args.remove(1);
    }

    let (last, last_arg) = {
        let value = &values.values[id];
        let ValueOp::Invoke { desc, .. } = &value.op else {
            return Ok(());
        };
        let Some(last) = desc.params.last().cloned() else {
            return Ok(());
        };
        let last_arg = value.args.last().copied();
        (last, last_arg)
    };
    let Some(last_arg) = last_arg else {
        return Ok(());
    };
    if !marker_like(&last) {
        return Ok(());
    }
    let own_nest = in_unit(plan, &owner)
        || owner == class.this_class
        || is_enclosing(class, &owner)
        || is_nested_in(class, &owner);
    if !is_null(values, last_arg) {
        if !own_nest {
            return Err(DiagError::new(
                Stage::Nest,
                DiagCode::Unrepresentable,
                format!(
                    "new {} passes a non-null accessor marker argument",
                    owner.source_name()
                ),
            ));
        }
        return Ok(());
    }
    // The constructor belongs to the caller's own nest: the source form uses
    // the private constructor directly, so the marker goes away (ADR 0015 §7).
    if own_nest && marker_matches(&last, &owner) {
        let value = &mut values.values[id];
        if let ValueOp::Invoke { desc, .. } = &mut value.op {
            desc.params.pop();
        }
        value.args.pop();
        return Ok(());
    }
    // A caller in another output unit cannot name the marker type, but it can
    // still call the constructor if the marker is spelled `Object` and the
    // argument is `null` (ADR 0015 §7). The plan keeps that constructor.
    synth.keep_ctor(crate::model::MemberKey::new(&owner, "<init>", &desc));
    Ok(())
}

fn is_null(values: &ValueArena, id: crate::ir::value::ValueId) -> bool {
    values
        .get(id)
        .is_some_and(|value| matches!(value.op, ValueOp::Const(Constant::Null)))
}

/// Body-level reference rules: `$SwitchMap$...` holders and local/anonymous
/// classes stay outside the unit, so the method cannot be expressed.
fn reject_unresolved_refs(
    _class: &ClassFile,
    values: &ValueArena,
    id: usize,
    _plan: &NestPlan,
    allow_local: bool,
) -> Result<(), DiagError> {
    let bci = values.values[id].bci;
    let reject = |what: &str| {
        DiagError::new(
            Stage::Nest,
            DiagCode::NestUnresolved,
            format!("{what} is outside the single-class input unit"),
        )
        .at_bci(bci)
    };
    match &values.values[id].op {
        ValueOp::FieldGet {
            owner, name, desc, ..
        }
        | ValueOp::FieldPut {
            owner, name, desc, ..
        } => {
            // `$SwitchMap$…` references are `enum_switch`'s job: restore,
            // keep, or refuse the method (ADR 0022 §5/§6).
            if name.starts_with("$SwitchMap$") {
                return Ok(());
            }
            if crate::model::is_local_like(owner) && !allow_local {
                return Err(reject(&format!(
                    "local/anonymous class {}",
                    owner.source_name()
                )));
            }
            if crate::model::type_has_local_like(desc) && !allow_local {
                return Err(reject("a local/anonymous field type"));
            }
        }
        ValueOp::Invoke {
            kind,
            owner,
            name,
            desc,
        } => {
            if matches!(kind, InvokeKind::Dynamic { .. }) {
                return Ok(());
            }
            if name.starts_with("access$") {
                return Ok(());
            }
            if crate::model::is_local_like(owner) && !allow_local {
                return Err(reject(&format!(
                    "local/anonymous class {}",
                    owner.source_name()
                )));
            }
            if (desc.params.iter().any(crate::model::type_has_local_like)
                || crate::model::type_has_local_like(&desc.ret))
                && !allow_local
            {
                return Err(reject("a local/anonymous type in an invoked descriptor"));
            }
        }
        ValueOp::New(class) => {
            if crate::model::is_local_like(class) && !allow_local {
                return Err(reject(&format!(
                    "local/anonymous class {}",
                    class.source_name()
                )));
            }
        }
        ValueOp::NewArray { array } => {
            if crate::model::type_has_local_like(array) && !allow_local {
                return Err(reject("a local/anonymous array type"));
            }
        }
        ValueOp::Cast(ty) | ValueOp::InstanceOf(ty) => {
            if crate::model::type_has_local_like(ty) && !allow_local {
                return Err(reject("a local/anonymous cast type"));
            }
        }
        ValueOp::Const(Constant::Class(ty))
            if crate::model::type_has_local_like(ty) && !allow_local =>
        {
            return Err(reject("a local/anonymous class literal"));
        }
        _ => {}
    }
    Ok(())
}

/// `<Owner>$<digits>` — javac's synthetic accessor-constructor marker.
fn marker_matches(param: &TypeRef, owner: &ClassRef) -> bool {
    let TypeRef::Class(class) = param else {
        return false;
    };
    let Some(suffix) = class.as_str().strip_prefix(owner.as_str()) else {
        return false;
    };
    suffix.strip_prefix('$').is_some_and(|digits| {
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    })
}

/// Any class whose binary name ends in a `$<digits>` segment looks like a
/// local/anonymous or accessor-marker type.
fn marker_like(param: &TypeRef) -> bool {
    let TypeRef::Class(class) = param else {
        return false;
    };
    let simple = class.binary_simple_name();
    let Some((_, suffix)) = simple.rsplit_once('$') else {
        return false;
    };
    !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
}

/// `target` is the class that lexically encloses `class`, and `class` is an
/// enum constant body (ADR 0021 §7: the body's own `NestPlan` cannot see its
/// host, and its `super(...)` head is dropped by `enum_body` anyway).
fn is_enclosing(class: &ClassFile, target: &ClassRef) -> bool {
    if crate::enum_body::constant_body_host(class).is_none() {
        return false;
    }
    class
        .enclosing
        .as_ref()
        .is_some_and(|enclosing| &enclosing.class == target)
}

/// `owner` is a local/anonymous class named `<class>$<digits>…` declared inside
/// an enum constant body, so its constructor is part of the same source nest
/// (ADR 0021 §7).
fn is_nested_in(class: &ClassFile, owner: &ClassRef) -> bool {
    if crate::enum_body::constant_body_host(class).is_none() {
        return false;
    }
    let Some(tail) = owner.as_str().strip_prefix(class.this_class.as_str()) else {
        return false;
    };
    tail.strip_prefix('$').is_some_and(|digits| {
        digits
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_digit())
    })
}

/// Whether `target` is declared inside the output unit (input class, a host
/// level, or a member class nested in one of them).
fn in_unit(plan: &NestPlan, target: &ClassRef) -> bool {
    let mut current = target.clone();
    for _ in 0..64 {
        if plan.chain.iter().any(|level| level.class == current) {
            return true;
        }
        let Some(level) = plan.level(&current) else {
            return false;
        };
        let Some(outer) = level.outer.clone() else {
            return false;
        };
        current = outer;
    }
    false
}

fn internal(message: impl Into<String>) -> DiagError {
    DiagError::new(Stage::Nest, DiagCode::Unrepresentable, message)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ir::cfg::BlockId;
    use crate::ir::value::{Value, ValueId};
    use crate::model::{MethodDescriptor, TypeRef};

    fn value(op: ValueOp, args: &[ValueId], ty: TypeRef, bci: u32) -> Value {
        let mut types = crate::ir::table::TypeTable::default();
        let ty = types.add_resolved(ty);
        Value {
            op,
            args: args.iter().copied().collect(),
            ty,
            bci,
            def_block: BlockId(0),
            effects: EffectMask::PURE,
        }
    }

    fn class_file() -> ClassFile {
        ClassFile {
            major: 52,
            access: crate::model::AccessFlags::empty(),
            signature: None,
            this_class: ClassRef::new("demo/T"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    fn arena(values: Vec<Value>) -> ValueArena {
        let mut arena = ValueArena::default();
        for value in values {
            arena.push(value);
        }
        arena
    }

    #[test]
    fn this_delegation_drops_the_enclosing_instance_argument() {
        let values = arena(vec![
            value(ValueOp::OuterThis { level: 0 }, &[], TypeRef::object(), 0),
            value(ValueOp::Const(Constant::Int(4)), &[], TypeRef::int(), 1),
        ]);
        let mut head = Some(CtorHead {
            target: CtorTarget::This,
            desc: MethodDescriptor::parse("(Ldemo/Outer;I)V").expect("descriptor"),
            args: vec![ValueId(0), ValueId(1)],
        });
        drop_delegated_external_arg(&values, &mut head, 0).expect("drop");
        let head = head.expect("head");
        assert_eq!(head.args, vec![ValueId(1)]);
        assert_eq!(head.desc.params, vec![TypeRef::int()]);
    }

    /// `demo/Outer` itself: the marker test's `super(...)` target's enclosing
    /// information is irrelevant, so the classfile only needs an identity.
    fn outer_class() -> crate::model::ClassFile {
        crate::model::ClassFile {
            major: 52,
            access: crate::model::AccessFlags::empty(),
            this_class: ClassRef::new("demo/Outer"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            signature: None,
            fields: Vec::new(),
            methods: Vec::new(),
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    #[test]
    fn accessor_constructor_marker_and_null_argument_are_trimmed() {
        let mut values = arena(vec![
            value(ValueOp::Const(Constant::Int(5)), &[], TypeRef::int(), 0),
            value(ValueOp::Const(Constant::Null), &[], TypeRef::object(), 1),
        ]);
        let mut head = CtorHead {
            target: CtorTarget::Super,
            desc: MethodDescriptor::parse("(ILdemo/Outer$1;)V").expect("descriptor"),
            args: vec![ValueId(0), ValueId(1)],
        };
        let verdict = trim_accessor_head(
            &mut values,
            &mut head,
            &ClassRef::new("demo/Outer"),
            &NestPlan::default(),
            &outer_class(),
        )
        .expect("trim");
        assert_eq!(verdict, Verdict::Trimmed);
        assert_eq!(head.args, vec![ValueId(0)]);
        assert_eq!(head.desc.params, vec![TypeRef::int()]);
    }

    #[test]
    fn new_call_site_trims_the_accessor_marker_and_null() {
        let mut arena = arena(vec![
            value(
                ValueOp::New(ClassRef::new("demo/T")),
                &[],
                TypeRef::object(),
                0,
            ),
            value(ValueOp::Const(Constant::Int(5)), &[], TypeRef::int(), 1),
            value(ValueOp::Const(Constant::Null), &[], TypeRef::object(), 2),
        ]);
        let call = arena.push(value(
            ValueOp::Invoke {
                kind: InvokeKind::Special,
                owner: ClassRef::new("demo/T"),
                name: Arc::from("<init>"),
                desc: MethodDescriptor::parse("(ILdemo/T$1;)V").expect("descriptor"),
            },
            &[ValueId(0), ValueId(1), ValueId(2)],
            TypeRef::object(),
            3,
        ));
        let mut synth = crate::model::SyntheticPlan::new();
        rewrite_accessor_invoke(
            &class_file(),
            &mut arena,
            call.0 as usize,
            &NestPlan::default(),
            &mut synth,
        )
        .expect("trim");
        let ValueOp::Invoke { desc, .. } = &arena.values[call.0 as usize].op else {
            panic!("invoke");
        };
        assert_eq!(desc.params, vec![TypeRef::int()]);
        assert_eq!(
            &arena.values[call.0 as usize].args[..],
            &[ValueId(0), ValueId(1)]
        );
    }

    #[test]
    fn new_of_a_member_class_drops_the_this_enclosing_argument() {
        let mut plan = NestPlan::default();
        plan.members.push(crate::model::NestLevel {
            class: ClassRef::new("demo/T$Inner"),
            inner_name: Some(Arc::from("Inner")),
            flags: crate::model::AccessFlags::empty(),
            outer: Some(ClassRef::new("demo/T")),
        });
        let mut arena = arena(vec![
            value(
                ValueOp::New(ClassRef::new("demo/T$Inner")),
                &[],
                TypeRef::object(),
                0,
            ),
            value(
                ValueOp::LocalGet(LocalId::new(0, 0)),
                &[],
                TypeRef::object(),
                1,
            ),
            value(ValueOp::Const(Constant::Int(5)), &[], TypeRef::int(), 2),
        ]);
        let call = arena.push(value(
            ValueOp::Invoke {
                kind: InvokeKind::Special,
                owner: ClassRef::new("demo/T$Inner"),
                name: Arc::from("<init>"),
                desc: MethodDescriptor::parse("(Ldemo/T;I)V").expect("descriptor"),
            },
            &[ValueId(0), ValueId(1), ValueId(2)],
            TypeRef::object(),
            3,
        ));
        let mut synth = crate::model::SyntheticPlan::new();
        rewrite_accessor_invoke(
            &class_file(),
            &mut arena,
            call.0 as usize,
            &plan,
            &mut synth,
        )
        .expect("drop enclosing arg");
        let ValueOp::Invoke { desc, .. } = &arena.values[call.0 as usize].op else {
            panic!("invoke");
        };
        assert_eq!(desc.params, vec![TypeRef::int()]);
        assert_eq!(
            &arena.values[call.0 as usize].args[..],
            &[ValueId(0), ValueId(2)]
        );
    }

    #[test]
    fn switch_map_and_local_class_references_are_nest_unresolved() {
        let plan = NestPlan::default();
        let mut arena = arena(vec![
            value(
                ValueOp::FieldGet {
                    owner: ClassRef::new("demo/T$1"),
                    name: Arc::from("$SwitchMap$demo$Color"),
                    desc: TypeRef::int(),
                    is_static: true,
                },
                &[],
                TypeRef::int(),
                0,
            ),
            value(
                ValueOp::New(ClassRef::new("demo/T$1Local")),
                &[],
                TypeRef::object(),
                1,
            ),
        ]);
        // A `$SwitchMap$…` reference is legal now: `enum_switch` decides
        // whether it is restored, kept or refused (ADR 0022 §5).
        reject_unresolved_refs(&class_file(), &arena, 0, &plan, false)
            .expect("a switch map reference is not a nest rejection");
        assert_eq!(
            reject_unresolved_refs(&class_file(), &arena, 1, &plan, false)
                .expect_err("local")
                .code,
            DiagCode::NestUnresolved
        );
        let _ = &mut arena;
    }
}
