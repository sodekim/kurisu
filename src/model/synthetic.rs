//! `SyntheticPlan`: the one source of "which synthetic members does this
//! output unit print, and in what form" (ADR 0022 §7).
//!
//! `drive` reads it to decide which bodies it never lifts, `prepare` reads it
//! to decide which declarations exist, and the `accessors`/`enum_switch`
//! passes fill it in. A member that is not in the plan is dropped; a body that
//! still references a member the plan did not keep is a method-level
//! `Unrepresentable`, never a dangling call (ADR 0022 §7.3).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::model::{
    AccessFlags, ClassRef, FieldInfo, InvokeKind, MethodDescriptor, MethodInfo, TypeRef,
};

/// One classfile member identity.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct MemberKey {
    pub(crate) owner: ClassRef,
    pub(crate) name: Arc<str>,
    pub(crate) desc: String,
}

impl MemberKey {
    pub(crate) fn new(owner: &ClassRef, name: &str, desc: impl ToString) -> Self {
        Self {
            owner: owner.clone(),
            name: Arc::from(name),
            desc: desc.to_string(),
        }
    }

    pub(crate) fn of_method(owner: &ClassRef, method: &MethodInfo) -> Self {
        Self {
            owner: owner.clone(),
            name: method.name.clone(),
            desc: method.desc.to_string(),
        }
    }

    pub(crate) fn of_field(owner: &ClassRef, field: &FieldInfo) -> Self {
        Self {
            owner: owner.clone(),
            name: field.name.clone(),
            desc: field.desc.to_descriptor(),
        }
    }
}

/// The `index`-th helper name for an accessor called `name` (ADR 0022 §4):
/// `access$000` → `$access$000`, `$access$001`, `$access$002`, … The trailing
/// number is incremented, keeping its width; a name without one grows the
/// index as a suffix so the order stays deterministic either way.
fn helper_name(name: &str, index: u32) -> String {
    if index == 0 {
        return format!("${name}");
    }
    let digits = name.len() - name.trim_end_matches(|ch: char| ch.is_ascii_digit()).len();
    if digits == 0 {
        return format!("${name}{index}");
    }
    let (stem, number) = name.split_at(name.len() - digits);
    match number.parse::<u64>() {
        Ok(value) => format!(
            "${stem}{:0width$}",
            value.saturating_add(u64::from(index)),
            width = digits
        ),
        Err(_) => format!("${name}{index}"),
    }
}

/// The single member access of a synthetic `access$NNN` body (ADR 0022 §2).
/// Parameter positions are call-site argument indices: the receiver of an
/// instance access is index 0, exactly as the accessor's own `arg0`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum AccessorShape {
    FieldGet {
        owner: ClassRef,
        name: Arc<str>,
        desc: TypeRef,
        is_static: bool,
        args: Vec<u16>,
    },
    FieldPut {
        owner: ClassRef,
        name: Arc<str>,
        desc: TypeRef,
        is_static: bool,
        args: Vec<u16>,
    },
    Invoke {
        kind: InvokeKind,
        owner: ClassRef,
        name: Arc<str>,
        desc: MethodDescriptor,
        args: Vec<u16>,
    },
}

impl AccessorShape {
    #[allow(dead_code)]
    pub(crate) fn owner(&self) -> &ClassRef {
        match self {
            AccessorShape::FieldGet { owner, .. }
            | AccessorShape::FieldPut { owner, .. }
            | AccessorShape::Invoke { owner, .. } => owner,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn name(&self) -> &Arc<str> {
        match self {
            AccessorShape::FieldGet { name, .. }
            | AccessorShape::FieldPut { name, .. }
            | AccessorShape::Invoke { name, .. } => name,
        }
    }

    /// `putfield`/`putstatic`: the accessor returns the value it stored, so a
    /// call in an expression position can only be kept, not inlined.
    pub(crate) fn writes(&self) -> bool {
        matches!(self, AccessorShape::FieldPut { .. })
    }

    pub(crate) fn args(&self) -> &[u16] {
        match self {
            AccessorShape::FieldGet { args, .. }
            | AccessorShape::FieldPut { args, .. }
            | AccessorShape::Invoke { args, .. } => args,
        }
    }
}

/// What the unit does with one synthetic `access$` accessor.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum AccessorDisposition {
    /// Every call site was rewritten to a member access: drop the method.
    Inlined,
    /// At least one call site kept the call: declare `$access$NNN`.
    Kept {
        helper: Arc<str>,
        shape: AccessorShape,
    },
}

/// The plan's answer for one method declaration.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MethodDecision {
    /// An ordinary (or user-named) method: declare it as it is.
    Declare,
    /// A synthetic method the unit prints, renamed and re-bodied from its
    /// shape (`$access$NNN`).
    Helper,
    /// A synthetic accessor constructor a cross-unit call site kept: the
    /// marker parameter is printed as `Object` and the body delegates
    /// (ADR 0015 §7).
    AccessorCtor,
    /// A synthetic method the unit never prints.
    Drop,
}

/// The known synthetic families (ADR 0022 §7.1). A user method that merely
/// looks synthetic has none of these flags and is never dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SyntheticFamily {
    Accessor,
    LambdaImpl,
    Bridge,
    DeserializeLambda,
    /// Any other `ACC_SYNTHETIC`/`ACC_BRIDGE` member: v0.1 dropped these and
    /// v0.2 keeps that shape (`$closeResource` never appears at major 52).
    Other,
}

/// The family a method belongs to, or `None` for an ordinary method.
pub(crate) fn family(method: &MethodInfo) -> Option<SyntheticFamily> {
    let name = &*method.name;
    if name.starts_with("access$")
        && method.flags.contains(AccessFlags::SYNTHETIC)
        && method.flags.contains(AccessFlags::STATIC)
    {
        return Some(SyntheticFamily::Accessor);
    }
    if !method
        .flags
        .intersects(AccessFlags::SYNTHETIC | AccessFlags::BRIDGE)
    {
        return None;
    }
    if name.starts_with("lambda$") {
        return Some(SyntheticFamily::LambdaImpl);
    }
    if name == "$deserializeLambda$" {
        return Some(SyntheticFamily::DeserializeLambda);
    }
    if method.flags.contains(AccessFlags::BRIDGE) {
        return Some(SyntheticFamily::Bridge);
    }
    Some(SyntheticFamily::Other)
}

/// Whether `drive` skips lifting this method at all. A body is lifted only if
/// the unit can print it; every synthetic family is either dropped or printed
/// from its shape (ADR 0022 §7).
pub(crate) fn body_unused(method: &MethodInfo) -> bool {
    family(method).is_some()
}

/// One holder `<clinit>` decode: `k → (E, C)`, or a decode that failed.
pub(crate) type SwitchMapShape = Option<BTreeMap<i32, (ClassRef, Arc<str>)>>;

/// Unit-scoped synthetic-member facts, filled by the passes and consumed by
/// `prepare` (ADR 0022 §7.2). The shape caches live here too so one holder or
/// accessor is decoded once per unit, not once per caller.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SyntheticPlan {
    accessors: BTreeMap<MemberKey, AccessorDisposition>,
    /// `$SwitchMap$` fields a real class of this run keeps (ADR 0022 §6).
    switch_maps: BTreeSet<MemberKey>,
    /// Decoded accessor shapes, by member identity.
    shapes: BTreeMap<MemberKey, AccessorShape>,
    /// Accessors whose shape did not match or whose body was unavailable.
    unresolved: BTreeSet<MemberKey>,
    /// Holder `<clinit>` decodes, by `$SwitchMap$…` field identity.
    switch_map_shapes: BTreeMap<MemberKey, SwitchMapShape>,
    /// Synthetic accessor constructors a call site outside the declaring
    /// class's own nest keeps (ADR 0015 §7).
    kept_ctors: BTreeSet<MemberKey>,
}

impl SyntheticPlan {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[allow(dead_code)]
    pub(crate) fn accessor(&self, key: &MemberKey) -> Option<&AccessorDisposition> {
        self.accessors.get(key)
    }

    /// Record that every call site of `key` was rewritten.
    pub(crate) fn inline_accessor(&mut self, key: MemberKey) {
        self.accessors
            .entry(key)
            .or_insert(AccessorDisposition::Inlined);
    }

    /// Record that `key` needs the `$access$NNN` helper, and return its name.
    /// The first name nothing claims wins, in the fixed `$access$000`,
    /// `$access$001`, … order: `taken` covers the owner's own declarations, and
    /// the names already handed to other accessors of this unit are reserved
    /// too (ADR 0022 §4).
    pub(crate) fn keep_accessor(
        &mut self,
        key: MemberKey,
        shape: AccessorShape,
        taken: &mut dyn FnMut(&str) -> bool,
    ) -> Arc<str> {
        if let Some(AccessorDisposition::Kept { helper, .. }) = self.accessors.get(&key) {
            return helper.clone();
        }
        let mut index = 0u32;
        let helper: Arc<str> = loop {
            let candidate = helper_name(&key.name, index);
            let claimed = taken(&candidate)
                || self
                    .accessors
                    .values()
                    .any(|disposition| match disposition {
                        AccessorDisposition::Kept { helper, .. } => helper.as_ref() == candidate,
                        AccessorDisposition::Inlined => false,
                    });
            if !claimed {
                break Arc::from(candidate.as_str());
            }
            index = index.saturating_add(1);
        };
        self.accessors.insert(
            key,
            AccessorDisposition::Kept {
                helper: helper.clone(),
                shape,
            },
        );
        helper
    }

    /// Keep a synthetic accessor constructor: the caller cannot reach the
    /// private constructor from another output unit.
    pub(crate) fn keep_ctor(&mut self, key: MemberKey) {
        self.kept_ctors.insert(key);
    }

    #[allow(dead_code)]
    pub(crate) fn keeps_ctor(&self, key: &MemberKey) -> bool {
        self.kept_ctors.contains(key)
    }

    /// Keep a `$SwitchMap$…` field declared in its real class.
    pub(crate) fn keep_switch_map(&mut self, key: MemberKey) {
        self.switch_maps.insert(key);
    }

    pub(crate) fn keeps_switch_map(&self, key: &MemberKey) -> bool {
        self.switch_maps.contains(key)
    }

    #[allow(dead_code)]
    pub(crate) fn switch_maps(&self) -> impl Iterator<Item = &MemberKey> {
        self.switch_maps.iter()
    }

    /// The decision for one declared method (ADR 0022 §7.1).
    pub(crate) fn decision(&self, owner: &ClassRef, method: &MethodInfo) -> MethodDecision {
        match family(method) {
            None => MethodDecision::Declare,
            Some(SyntheticFamily::Accessor) => {
                match self.accessors.get(&MemberKey::of_method(owner, method)) {
                    Some(AccessorDisposition::Kept { .. }) => MethodDecision::Helper,
                    _ => MethodDecision::Drop,
                }
            }
            Some(_) if &*method.name == "<init>" => {
                if self
                    .kept_ctors
                    .contains(&MemberKey::of_method(owner, method))
                {
                    MethodDecision::AccessorCtor
                } else {
                    MethodDecision::Drop
                }
            }
            Some(_) => MethodDecision::Drop,
        }
    }

    /// The helper name and shape of an accessor the unit prints.
    pub(crate) fn helper(
        &self,
        owner: &ClassRef,
        method: &MethodInfo,
    ) -> Option<(&Arc<str>, &AccessorShape)> {
        match self.accessors.get(&MemberKey::of_method(owner, method)) {
            Some(AccessorDisposition::Kept { helper, shape }) => Some((helper, shape)),
            _ => None,
        }
    }

    /// The decoded shape of an accessor, once its body has been read.
    pub(crate) fn shape(&self, key: &MemberKey) -> Option<&AccessorShape> {
        self.shapes.get(key)
    }

    pub(crate) fn note_shape(&mut self, key: MemberKey, shape: AccessorShape) {
        self.shapes.insert(key, shape);
    }

    pub(crate) fn is_unresolved(&self, key: &MemberKey) -> bool {
        self.unresolved.contains(key)
    }

    pub(crate) fn note_unresolved(&mut self, key: MemberKey) {
        self.unresolved.insert(key);
    }

    /// The holder `<clinit>` decode for one `$SwitchMap$…` field.
    pub(crate) fn switch_map_shape(&self, key: &MemberKey) -> Option<&SwitchMapShape> {
        self.switch_map_shapes.get(key)
    }

    pub(crate) fn note_switch_map_shape(&mut self, key: MemberKey, shape: SwitchMapShape) {
        self.switch_map_shapes.insert(key, shape);
    }

    #[allow(dead_code)]
    pub(crate) fn is_empty(&self) -> bool {
        self.accessors.is_empty() && self.switch_maps.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn method(name: &str, desc: &str, flags: AccessFlags) -> MethodInfo {
        MethodInfo {
            flags,
            name: Arc::from(name),
            desc: MethodDescriptor::parse(desc).expect("test descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: None,
        }
    }

    #[test]
    fn a_user_method_named_like_an_accessor_is_never_dropped() {
        let plain = method("access$000", "(Ldemo/O;)I", AccessFlags::STATIC);
        assert_eq!(family(&plain), None);
        assert_eq!(
            SyntheticPlan::new().decision(&ClassRef::new("demo/O$I"), &plain),
            MethodDecision::Declare
        );
        assert!(!body_unused(&plain));
    }

    #[test]
    fn a_synthetic_accessor_starts_dropped_and_turns_into_a_helper() {
        let mut plan = SyntheticPlan::new();
        let owner = ClassRef::new("demo/O");
        let accessor = method(
            "access$000",
            "(Ldemo/O;)I",
            AccessFlags::STATIC | AccessFlags::SYNTHETIC,
        );
        assert_eq!(family(&accessor), Some(SyntheticFamily::Accessor));
        assert!(body_unused(&accessor));
        assert_eq!(plan.decision(&owner, &accessor), MethodDecision::Drop);

        let shape = AccessorShape::FieldGet {
            owner: owner.clone(),
            name: Arc::from("f"),
            desc: TypeRef::int(),
            is_static: false,
            args: vec![0],
        };
        let helper = plan.keep_accessor(
            MemberKey::of_method(&owner, &accessor),
            shape,
            &mut |name| name == "$access$000",
        );
        assert_eq!(&*helper, "$access$001", "the trailing number increments");
        assert_eq!(plan.decision(&owner, &accessor), MethodDecision::Helper);
        assert!(plan.helper(&owner, &accessor).is_some());
    }

    /// ADR 0022 §4: `$access$000`, `$access$001`, … — the number grows, it is
    /// not appended. A name without a trailing number grows a suffix instead.
    #[test]
    fn helper_names_follow_the_incrementing_order() {
        assert_eq!(helper_name("access$000", 0), "$access$000");
        assert_eq!(helper_name("access$000", 1), "$access$001");
        assert_eq!(helper_name("access$012", 2), "$access$014");
        assert_eq!(helper_name("access$999", 1), "$access$1000");
        assert_eq!(helper_name("access$foo", 1), "$access$foo1");
    }

    /// The reserved-name check must see the names already handed out to other
    /// accessors, not only the owner's declared methods (B6).
    #[test]
    fn two_accessors_never_share_a_helper_name() {
        let mut plan = SyntheticPlan::new();
        let owner = ClassRef::new("demo/O");
        let shape = AccessorShape::FieldGet {
            owner: owner.clone(),
            name: Arc::from("f"),
            desc: TypeRef::int(),
            is_static: false,
            args: vec![0],
        };
        let first = method(
            "access$000",
            "(Ldemo/O;)I",
            AccessFlags::STATIC | AccessFlags::SYNTHETIC,
        );
        let second = method(
            "access$001",
            "(Ldemo/O;)I",
            AccessFlags::STATIC | AccessFlags::SYNTHETIC,
        );
        // The owner already declares `$access$000`.
        let mut taken = |name: &str| name == "$access$000";
        let one = plan.keep_accessor(
            MemberKey::of_method(&owner, &first),
            shape.clone(),
            &mut taken,
        );
        let two = plan.keep_accessor(MemberKey::of_method(&owner, &second), shape, &mut taken);
        assert_eq!(&*one, "$access$001");
        assert_eq!(&*two, "$access$002", "the first helper's name is taken");
    }

    #[test]
    fn accessors_of_different_classes_do_not_share_a_disposition() {
        let mut plan = SyntheticPlan::new();
        let one = ClassRef::new("demo/O");
        let two = ClassRef::new("demo/P");
        let accessor = method(
            "access$100",
            "(Ldemo/O;)V",
            AccessFlags::STATIC | AccessFlags::SYNTHETIC,
        );
        plan.inline_accessor(MemberKey::of_method(&one, &accessor));
        assert_eq!(plan.decision(&one, &accessor), MethodDecision::Drop);
        assert!(plan
            .accessor(&MemberKey::of_method(&two, &accessor))
            .is_none());
    }
}
