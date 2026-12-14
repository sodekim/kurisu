//! `InnerClasses` / `EnclosingMethod` are read exactly once, here. Both the
//! `nest` stage and `emit::prepare` consume the derived plan, so the host
//! chain, the `this$k` decision and the member-class table have one source.

use std::sync::Arc;

use crate::model::{AccessFlags, ClassFile, ClassRef, TypeRef};

/// One nesting level, in host-chain order (outermost first).
#[derive(Clone, Debug)]
pub(crate) struct NestLevel {
    pub class: ClassRef,
    /// `InnerClasses.inner_name`; `None` for a local/anonymous class or when
    /// the entry is absent.
    pub inner_name: Option<Arc<str>>,
    /// `InnerClasses.inner_class_access_flags`. Empty when unknown: the
    /// classfile's own flags lose visibility and staticness.
    pub flags: AccessFlags,
    pub outer: Option<ClassRef>,
}

impl NestLevel {
    pub(crate) fn is_static(&self) -> bool {
        self.flags.contains(AccessFlags::STATIC)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct NestPlan {
    /// Host chain from the top-level class down to the input class, input
    /// included. Empty for a top-level input.
    pub chain: Vec<NestLevel>,
    /// Input is a local or anonymous class (only `EnclosingMethod`, no
    /// usable `inner_name`).
    pub local_or_anonymous: bool,
    /// A non-static member input whose enclosing instance is recoverable: the
    /// `this$k` field satisfies every ADR 0011 §6 condition, or javac elided
    /// the field and every constructor only forwards the instance to
    /// `super(...)`/`this(...)`. `nest` folds the reads into `OuterThis` and
    /// `emit` elides the leading parameter either way.
    pub restored: bool,
    /// The input is a non-static member class but `this$k` could not be
    /// recovered; the field and constructor parameter stay (`SugarDiverged`).
    pub restore_rejected: bool,
    /// Every member/linked nesting entry from `InnerClasses`, for classifying
    /// referenced types (`new` targets, sibling stubs, local classes).
    pub members: Vec<NestLevel>,
}

impl NestPlan {
    pub(crate) fn is_nested(&self) -> bool {
        !self.chain.is_empty()
    }

    pub(crate) fn is_member(&self) -> bool {
        self.is_nested() && !self.local_or_anonymous
    }

    pub(crate) fn input(&self) -> Option<&NestLevel> {
        self.chain.last()
    }

    pub(crate) fn input_depth(&self) -> usize {
        self.chain.len().saturating_sub(1)
    }

    /// `this$k` level of the omitted external-instance parameter: the
    /// immediate host's index in the host chain.
    pub(crate) fn outer_level(&self) -> Option<u32> {
        if !self.restored {
            return None;
        }
        self.chain.len().checked_sub(2).map(|level| level as u32)
    }

    pub(crate) fn level(&self, class: &ClassRef) -> Option<&NestLevel> {
        self.chain
            .iter()
            .chain(self.members.iter())
            .find(|level| &level.class == class)
    }

    /// A member class with an enclosing instance (not `static`, has `outer`).
    pub(crate) fn is_non_static_member(&self, class: &ClassRef) -> bool {
        self.member_outer(class).is_some()
    }

    /// The class whose instance `class` takes as its first constructor
    /// argument: set exactly for a non-static member class. `nest` uses it to
    /// decide whether a `super(...)` head's first argument is implicit or
    /// needs the qualified `expr.super(...)` form (ADR 0012 §7).
    pub(crate) fn member_outer(&self, class: &ClassRef) -> Option<&ClassRef> {
        self.members
            .iter()
            .find(|level| &level.class == class && level.outer.is_some() && !level.is_static())
            .and_then(|level| level.outer.as_ref())
    }
}

/// javac names local and anonymous classes `<Enclosing>$<digits>...`; a
/// member class name cannot start with a digit.
pub(crate) fn is_local_like(class: &ClassRef) -> bool {
    let simple = class.binary_simple_name();
    match simple.rsplit_once('$') {
        Some((_, suffix)) => suffix
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_digit()),
        None => false,
    }
}

pub(crate) fn type_has_local_like(ty: &TypeRef) -> bool {
    match ty {
        TypeRef::Class(class) => is_local_like(class),
        TypeRef::Array(element, _) => type_has_local_like(element),
        TypeRef::Intersection(types) => types.iter().any(type_has_local_like),
        TypeRef::Primitive(_) | TypeRef::Unknown => false,
    }
}

pub(crate) fn nest_plan(class: &ClassFile) -> NestPlan {
    let mut plan = NestPlan {
        members: class
            .inner_classes
            .iter()
            .map(|entry| NestLevel {
                class: entry.inner.clone(),
                inner_name: entry.inner_name.clone(),
                flags: entry.flags,
                outer: entry.outer.clone(),
            })
            .collect(),
        ..NestPlan::default()
    };

    if let Some(self_entry) = class
        .inner_classes
        .iter()
        .find(|entry| entry.inner == class.this_class)
    {
        if let Some(outer) = &self_entry.outer {
            let mut chain = levels_for(class, outer);
            chain.push(NestLevel {
                class: class.this_class.clone(),
                inner_name: self_entry.inner_name.clone(),
                flags: self_entry.flags,
                outer: Some(outer.clone()),
            });
            plan.chain = chain;
            plan.restored = can_restore(class, &plan);
            plan.restore_rejected = wants_restore(&plan) && !plan.restored;
        } else if class.enclosing.is_some() {
            plan.local_or_anonymous = true;
        }
    } else if class.enclosing.is_some() {
        plan.local_or_anonymous = true;
    }

    plan
}

/// A non-static member input needs its enclosing instance.
fn wants_restore(plan: &NestPlan) -> bool {
    plan.chain
        .last()
        .is_some_and(|input| input.outer.is_some() && !input.is_static())
}

/// ADR 0011 §6: the `this$<depth-1>` field must carry the immediate host's
/// type and be `final` + `synthetic`; every other condition is metadata the
/// input classfile owns, so no sibling classfile is read.
///
/// javac elides the field entirely when the class only forwards its enclosing
/// instance to `super(...)`/`this(...)` (`final class Sub extends Base`, both
/// member classes of one outer). Nothing is stored then, so the parameter is
/// purely passing through and the source form elides it the same way.
fn can_restore(class: &ClassFile, plan: &NestPlan) -> bool {
    if !wants_restore(plan) {
        return false;
    }
    let Some(level) = plan.chain.len().checked_sub(2) else {
        return false;
    };
    let Some(host) = plan.chain.get(level) else {
        return false;
    };
    let name = format!("this${level}");
    if !class
        .fields
        .iter()
        .any(|field| field.name.starts_with("this$"))
    {
        return forwards_only(class, host);
    }
    class.fields.iter().any(|field| {
        *field.name == name
            && field.desc == crate::model::TypeRef::Class(host.class.clone())
            && field.flags.contains(AccessFlags::FINAL)
            && field.flags.contains(AccessFlags::SYNTHETIC)
    })
}

/// No enclosing-instance field at all: every constructor still takes the
/// immediate host's instance as its first descriptor parameter (the same
/// assumption the `new` call sites already make), and the class keeps nothing
/// of it. A classfile with no such constructor keeps its parameter.
fn forwards_only(class: &ClassFile, host: &NestLevel) -> bool {
    let host = crate::model::TypeRef::Class(host.class.clone());
    let mut any = false;
    for method in class
        .methods
        .iter()
        .filter(|method| &*method.name == "<init>")
    {
        any = true;
        if method.desc.params.first() != Some(&host) {
            return false;
        }
    }
    any
}

/// Walk outward from `outer`, returning the chain outermost-first.
fn levels_for(class: &ClassFile, outer: &ClassRef) -> Vec<NestLevel> {
    let mut levels = Vec::new();
    let mut current = Some(outer.clone());
    let mut guard = 0;
    while let Some(class_ref) = current {
        guard += 1;
        if guard > 64 {
            break;
        }
        let entry = class
            .inner_classes
            .iter()
            .find(|entry| entry.inner == class_ref);
        let (inner_name, flags, next) = match entry {
            Some(entry) => (entry.inner_name.clone(), entry.flags, entry.outer.clone()),
            None => (None, AccessFlags::empty(), None),
        };
        levels.push(NestLevel {
            class: class_ref,
            inner_name,
            flags,
            outer: next.clone(),
        });
        if next
            .as_ref()
            .is_some_and(|next| levels.iter().any(|level| &level.class == next))
        {
            break;
        }
        current = next;
    }
    levels.reverse();
    levels
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EnclosingMethod, FieldInfo, InnerClassEntry, MethodDescriptor, MethodInfo};
    use std::sync::Arc;

    fn class(inner_classes: Vec<InnerClassEntry>, fields: Vec<Arc<FieldInfo>>) -> ClassFile {
        ClassFile {
            major: 52,
            access: AccessFlags::empty(),
            signature: None,
            this_class: ClassRef::new("demo/O$I"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            fields,
            methods: Vec::new(),
            inner_classes,
            enclosing: None,
            source_file: None,
        }
    }

    fn self_entry(flags: AccessFlags) -> InnerClassEntry {
        InnerClassEntry {
            inner: ClassRef::new("demo/O$I"),
            outer: Some(ClassRef::new("demo/O")),
            inner_name: Some(Arc::from("I")),
            flags,
        }
    }

    fn outer_field() -> Arc<FieldInfo> {
        Arc::new(FieldInfo {
            flags: AccessFlags::FINAL | AccessFlags::SYNTHETIC,
            name: Arc::from("this$0"),
            desc: TypeRef::Class(ClassRef::new("demo/O")),
            signature: None,
            constant: None,
        })
    }

    #[test]
    fn member_chain_and_this_field_restore() {
        let plan = nest_plan(&class(
            vec![self_entry(AccessFlags::empty())],
            vec![outer_field()],
        ));
        assert!(plan.is_member());
        assert_eq!(plan.chain.len(), 2);
        assert_eq!(plan.chain[0].class.as_str(), "demo/O");
        assert_eq!(plan.chain[1].inner_name.as_deref(), Some("I"));
        assert!(plan.restored);
        assert!(!plan.restore_rejected);
        assert_eq!(plan.outer_level(), Some(0));
    }

    #[test]
    fn missing_this_field_keeps_the_field_and_parameter() {
        let plan = nest_plan(&class(vec![self_entry(AccessFlags::empty())], Vec::new()));
        assert!(!plan.restored);
        assert!(plan.restore_rejected);
        assert_eq!(plan.outer_level(), None);
    }

    #[test]
    fn a_missing_this_field_restores_a_forwarding_member_class() {
        // `final class Sub extends Base` where the class never keeps its
        // enclosing instance: javac emits no `this$0` field at all, but every
        // constructor still takes `O` first.
        let mut class = class(vec![self_entry(AccessFlags::empty())], Vec::new());
        class.methods = vec![
            Arc::new(MethodInfo {
                flags: AccessFlags::empty(),
                name: Arc::from("<init>"),
                desc: MethodDescriptor::parse("(Ldemo/O;I)V").expect("descriptor"),
                signature: None,
                exceptions: Vec::new(),
                code: None,
            }),
            Arc::new(MethodInfo {
                flags: AccessFlags::empty(),
                name: Arc::from("<init>"),
                desc: MethodDescriptor::parse("(Ldemo/O;)V").expect("descriptor"),
                signature: None,
                exceptions: Vec::new(),
                code: None,
            }),
        ];
        let plan = nest_plan(&class);
        assert!(plan.restored);
        assert!(!plan.restore_rejected);
        assert_eq!(plan.outer_level(), Some(0));
    }

    #[test]
    fn a_constructor_without_the_enclosing_instance_keeps_the_rejection() {
        let mut class = class(vec![self_entry(AccessFlags::empty())], Vec::new());
        class.methods = vec![Arc::new(MethodInfo {
            flags: AccessFlags::empty(),
            name: Arc::from("<init>"),
            desc: MethodDescriptor::parse("(I)V").expect("descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: None,
        })];
        let plan = nest_plan(&class);
        assert!(!plan.restored);
        assert!(plan.restore_rejected);
    }

    #[test]
    fn deep_chain_uses_the_immediate_host_level() {
        let mut class = class(vec![self_entry(AccessFlags::empty())], Vec::new());
        class.this_class = ClassRef::new("demo/O$M$D");
        class.inner_classes = vec![
            InnerClassEntry {
                inner: ClassRef::new("demo/O$M$D"),
                outer: Some(ClassRef::new("demo/O$M")),
                inner_name: Some(Arc::from("D")),
                flags: AccessFlags::empty(),
            },
            InnerClassEntry {
                inner: ClassRef::new("demo/O$M"),
                outer: Some(ClassRef::new("demo/O")),
                inner_name: Some(Arc::from("M")),
                flags: AccessFlags::empty(),
            },
        ];
        class.fields = vec![Arc::new(FieldInfo {
            flags: AccessFlags::FINAL | AccessFlags::SYNTHETIC,
            name: Arc::from("this$1"),
            desc: TypeRef::Class(ClassRef::new("demo/O$M")),
            signature: None,
            constant: None,
        })];
        let plan = nest_plan(&class);
        assert_eq!(plan.chain.len(), 3);
        assert_eq!(plan.input_depth(), 2);
        assert_eq!(plan.outer_level(), Some(1));
        assert!(plan.restored);
    }

    #[test]
    fn static_member_has_no_enclosing_instance() {
        let plan = nest_plan(&class(vec![self_entry(AccessFlags::STATIC)], Vec::new()));
        assert!(plan.is_member());
        assert!(!plan.restored);
        assert!(!plan.restore_rejected);
    }

    #[test]
    fn enclosing_method_without_a_self_entry_is_local() {
        let mut class = class(Vec::new(), Vec::new());
        class.enclosing = Some(EnclosingMethod {
            class: ClassRef::new("demo/O"),
            method: None,
        });
        let plan = nest_plan(&class);
        assert!(plan.local_or_anonymous);
        assert!(!plan.is_member());
    }

    #[test]
    fn non_static_member_superclass_needs_qualified_super() {
        let mut class = class(vec![self_entry(AccessFlags::empty())], vec![outer_field()]);
        class.super_class = Some(ClassRef::new("demo/P$Base"));
        class.inner_classes.push(InnerClassEntry {
            inner: ClassRef::new("demo/P$Base"),
            outer: Some(ClassRef::new("demo/P")),
            inner_name: Some(Arc::from("Base")),
            flags: AccessFlags::empty(),
        });
        let plan = nest_plan(&class);
        assert!(plan.is_non_static_member(&ClassRef::new("demo/P$Base")));
        assert_eq!(
            plan.member_outer(&ClassRef::new("demo/P$Base"))
                .map(ClassRef::as_str),
            Some("demo/P")
        );
        // The input's own enclosing instance is `demo/O`, so the target's
        // required `demo/P` cannot be supplied implicitly.
        assert_eq!(plan.chain[0].class.as_str(), "demo/O");
    }
}
