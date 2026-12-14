//! The type hierarchy façade (ADR 0023): three-valued subtyping, the common
//! supertype of two classes and the printable filter for merge points.
//!
//! It is built per output unit: one ancestor cache is shared by every class of
//! the unit, and the pool cursor/report behind the `Ctx` are the unit's. The
//! cache only changes re-read cost; it never changes an answer (ADR 0023 §7).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use crate::classpool::walk::{HierarchyWalker, OBJECT};
use crate::classpool::PoolReport;
use crate::model::{AccessFlags, ClassRef, Ctx, MethodInfo, TypeRef};

/// A three-valued subtype verdict (ADR 0023 §3). Only `Yes` may drop a cast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Yes,
    No,
    Unknown,
}

/// Ancestors of one class, including the class itself.
#[derive(Clone, Debug)]
pub(crate) struct Ancestors {
    pub classes: BTreeSet<ClassRef>,
    pub complete: bool,
}

/// The per-output-unit ancestor cache. A miss walks the hierarchy through the
/// `Ctx`; a hit never re-reads sources.
pub(crate) type AncestorCache = RefCell<BTreeMap<ClassRef, Ancestors>>;

pub(crate) struct TypeHierarchy<'a> {
    ctx: &'a dyn Ctx,
    report: &'a PoolReport,
    cache: &'a AncestorCache,
    max_nodes: usize,
}

impl<'a> TypeHierarchy<'a> {
    pub(crate) fn new(
        ctx: &'a dyn Ctx,
        report: &'a PoolReport,
        cache: &'a AncestorCache,
        max_nodes: usize,
    ) -> Self {
        Self {
            ctx,
            report,
            cache,
            max_nodes,
        }
    }

    /// Can `from` be assigned to `to` without a cast? (ADR 0023 §3)
    pub(crate) fn is_subtype(&self, from: &ClassRef, to: &ClassRef) -> Verdict {
        if from == to {
            return Verdict::Yes;
        }
        if to.as_str() == OBJECT {
            return Verdict::Yes;
        }
        // Arrays stay out of the type face: only `Object` is provable, the rest
        // is unknown (ADR 0023 §3; no array covariance in v0.2).
        if from.as_str().starts_with('[') {
            return Verdict::Unknown;
        }
        if from.as_str() == OBJECT {
            return Verdict::No;
        }
        // Keep the v0.1 single-class behaviour without a pool: the class under
        // decompilation knows its direct supertypes from its own classfile.
        if from == self.ctx.this_class() && self.direct_supertype(from, to) {
            return Verdict::Yes;
        }
        let ancestors = self.ancestors(from);
        if ancestors.classes.contains(to) {
            return Verdict::Yes;
        }
        if ancestors.complete {
            Verdict::No
        } else {
            Verdict::Unknown
        }
    }

    /// The minimal provable common supertype of two distinct classes, after the
    /// printable filter (ADR 0023 §5/§6). `None` keeps the merge-point type.
    pub(crate) fn common_supertype(&self, left: &ClassRef, right: &ClassRef) -> Option<ClassRef> {
        if left == right {
            return Some(left.clone());
        }
        let left_ancestors = self.ancestors(left);
        let right_ancestors = self.ancestors(right);
        if !left_ancestors.complete || !right_ancestors.complete {
            return None;
        }
        let candidates: Vec<ClassRef> = left_ancestors
            .classes
            .intersection(&right_ancestors.classes)
            .cloned()
            .collect();
        let printable: Vec<ClassRef> = candidates
            .into_iter()
            .filter(|candidate| self.printable(candidate))
            .collect();
        if printable.is_empty() {
            return None;
        }
        // A candidate is minimal unless another printable candidate proves it
        // is a supertype. `Unknown` never counts as `Yes`.
        let mut minimal: Vec<ClassRef> = Vec::new();
        for candidate in &printable {
            let shadowed = printable.iter().any(|other| {
                other != candidate && self.is_subtype(other, candidate) == Verdict::Yes
            });
            if !shadowed {
                minimal.push(candidate.clone());
            }
        }
        // One class wins over interfaces; several minimal interfaces (or
        // several minimal classes on a broken graph) go by internal-name bytes.
        let smallest = |classes: &[ClassRef]| -> Option<ClassRef> {
            classes
                .iter()
                .min_by(|left, right| left.as_str().as_bytes().cmp(right.as_str().as_bytes()))
                .cloned()
        };
        let minimal_classes: Vec<ClassRef> = minimal
            .iter()
            .filter(|candidate| !self.is_interface(candidate))
            .cloned()
            .collect();
        smallest(&minimal_classes).or_else(|| smallest(&minimal))
    }

    /// Is `method` declared by `declaring` an override of an ancestor method?
    /// (ADR 0030 §5, ADR 0023 §9.1)
    ///
    /// This is a read-only existence query: it never produces a binding and
    /// only `Yes` may print `@Override`. Interfaces are excluded as the
    /// declaration class, and any unresolved, truncated or cyclic ancestor
    /// degrades the whole query to `Unknown` (which prints nothing).
    #[cfg(test)]
    pub(crate) fn overrides(&self, declaring: &ClassRef, method: &MethodInfo) -> Verdict {
        self.overrides_with(declaring, method, &|_| true)
    }

    /// Same query with an ancestor-scope predicate. The batch layer restricts
    /// ancestors to the same output unit (or classes outside the input unit)
    /// because a failed or missing sibling class is not printed in the
    /// decompiled tree; a printed `@Override` must be provable there.
    pub(crate) fn overrides_with(
        &self,
        declaring: &ClassRef,
        method: &MethodInfo,
        ancestor_allowed: &dyn Fn(&ClassRef) -> bool,
    ) -> Verdict {
        if &*method.name == "<init>"
            || &*method.name == "<clinit>"
            || method
                .flags
                .intersects(AccessFlags::STATIC | AccessFlags::PRIVATE)
            || method_signature_has_vars(method)
        {
            return Verdict::No;
        }
        let Some(flags) = self.ctx.class_flags(declaring) else {
            return Verdict::Unknown;
        };
        if flags.contains(AccessFlags::INTERFACE) {
            return Verdict::No;
        }
        let ancestors = self.ancestors(declaring);
        if !ancestors.complete {
            return Verdict::Unknown;
        }
        for ancestor in &ancestors.classes {
            if ancestor == declaring || !ancestor_allowed(ancestor) {
                continue;
            }
            // Annotation types lose their element methods in the printed
            // `@interface` form; never synthesize `@Override` against them.
            if self
                .ctx
                .class_flags(ancestor)
                .is_some_and(|flags| flags.contains(AccessFlags::ANNOTATION))
            {
                continue;
            }
            for candidate in self.ctx.methods_named(ancestor, &method.name) {
                if candidate
                    .flags
                    .intersects(AccessFlags::STATIC | AccessFlags::PRIVATE | AccessFlags::FINAL)
                {
                    continue;
                }
                if !self.override_visible(declaring, ancestor, &candidate) {
                    continue;
                }
                if candidate.desc == method.desc {
                    return Verdict::Yes;
                }
                if candidate.desc.params == method.desc.params
                    && self.return_covariant(&method.desc.ret, &candidate.desc.ret) == Verdict::Yes
                {
                    return Verdict::Yes;
                }
            }
        }
        Verdict::No
    }

    fn override_visible(
        &self,
        declaring: &ClassRef,
        ancestor: &ClassRef,
        candidate: &MethodInfo,
    ) -> bool {
        if candidate.flags.contains(AccessFlags::PUBLIC) {
            return true;
        }
        if self.ctx.package_of(declaring) == self.ctx.package_of(ancestor) {
            return true;
        }
        candidate.flags.contains(AccessFlags::PROTECTED)
            && self.is_subtype(declaring, ancestor) == Verdict::Yes
    }

    fn return_covariant(&self, declared: &TypeRef, ancestor: &TypeRef) -> Verdict {
        if declared == ancestor {
            return Verdict::Yes;
        }
        match (declared, ancestor) {
            (TypeRef::Class(from), TypeRef::Class(to)) => self.is_subtype(from, to),
            (TypeRef::Array(_, _), TypeRef::Class(to)) if to.as_str() == OBJECT => Verdict::Yes,
            _ => Verdict::No,
        }
    }

    /// Can this type be named from the current output package? (ADR 0023 §6)
    pub(crate) fn printable(&self, class: &ClassRef) -> bool {
        if class.as_str() == OBJECT {
            return true;
        }
        let Some(flags) = self.ctx.class_flags(class) else {
            return false;
        };
        let this_class = self.ctx.this_class().clone();
        let this_package = self.ctx.package_of(&this_class);
        // Walk the `enclosing` chain. A missing link (flags of the outer class
        // unavailable) or a cycle is not printable; an anonymous level is not
        // printable either.
        let mut chain: Vec<(ClassRef, AccessFlags)> = vec![(class.clone(), flags)];
        let mut seen: BTreeSet<ClassRef> = BTreeSet::new();
        seen.insert(class.clone());
        let mut current = class.clone();
        while let Some(enclosing) = self.ctx.enclosing(&current) {
            if enclosing.name.is_none() || !seen.insert(enclosing.outer.clone()) {
                return false;
            }
            let Some(outer_flags) = self.ctx.class_flags(&enclosing.outer) else {
                return false;
            };
            chain.push((enclosing.outer.clone(), outer_flags));
            current = enclosing.outer;
        }
        let Some(outermost) = chain.last() else {
            return false;
        };
        if outermost.0 == this_class {
            // Same `.java`: access inside one output unit is unrestricted.
            return true;
        }
        let outer_package = self.ctx.package_of(&outermost.0);
        if !outermost.1.contains(AccessFlags::PUBLIC) && outer_package != this_package {
            return false;
        }
        for (node, node_flags) in chain.iter().take(chain.len().saturating_sub(1)) {
            if self.ctx.package_of(node) == this_package {
                if node_flags.contains(AccessFlags::PRIVATE) {
                    return false;
                }
            } else if !node_flags.contains(AccessFlags::PUBLIC) {
                // `protected` is not printable across packages: the current
                // class is not necessarily a subtype.
                return false;
            }
        }
        true
    }

    fn ancestors(&self, class: &ClassRef) -> Ancestors {
        if class.as_str() == OBJECT {
            let mut classes = BTreeSet::new();
            classes.insert(class.clone());
            return Ancestors {
                classes,
                complete: true,
            };
        }
        if class.as_str().starts_with('[') {
            let mut classes = BTreeSet::new();
            classes.insert(class.clone());
            return Ancestors {
                classes,
                complete: false,
            };
        }
        if let Some(cached) = self.cache.borrow().get(class) {
            return cached.clone();
        }
        let walk = HierarchyWalker::new(self.ctx, self.max_nodes).ancestors(class, self.report);
        let complete = walk.is_complete();
        let mut classes = BTreeSet::new();
        classes.insert(class.clone());
        classes.extend(walk.ancestors);
        let ancestors = Ancestors { classes, complete };
        self.cache
            .borrow_mut()
            .insert(class.clone(), ancestors.clone());
        ancestors
    }

    fn direct_supertype(&self, from: &ClassRef, to: &ClassRef) -> bool {
        self.ctx.super_class(from).as_ref() == Some(to)
            || self
                .ctx
                .interfaces(from)
                .iter()
                .any(|interface| interface == to)
    }

    fn is_interface(&self, class: &ClassRef) -> bool {
        self.ctx
            .class_flags(class)
            .is_some_and(|flags| flags.contains(AccessFlags::INTERFACE))
    }
}

/// A declaring method whose own generic signature mentions type variables
/// cannot be safely matched against erased ancestor methods: javac checks
/// the source signature, not the erased descriptor. Missing or unparsable
/// signatures are also treated as unsafe (conservative, never prints).
fn method_signature_has_vars(method: &MethodInfo) -> bool {
    let Some(raw) = &method.signature else {
        return false;
    };
    let Ok(sig) = crate::model::signature::parse_method(raw.as_str()) else {
        return true;
    };
    !sig.type_params.is_empty()
        || sig.params.iter().any(type_sig_has_vars)
        || type_sig_has_vars(&sig.ret)
        || sig.throws.iter().any(type_sig_has_vars)
}

fn type_sig_has_vars(ty: &crate::model::signature::TypeSig) -> bool {
    use crate::model::signature::TypeSig;
    match ty {
        TypeSig::Var(_) => true,
        TypeSig::Array(elem) => type_sig_has_vars(elem),
        TypeSig::Class(class) => {
            class
                .segments
                .iter()
                .any(|segment| segment.args.iter().any(type_arg_has_vars))
                || class.args.iter().any(type_arg_has_vars)
        }
        TypeSig::Primitive(_) => false,
    }
}

fn type_arg_has_vars(arg: &crate::model::signature::TypeArg) -> bool {
    use crate::model::signature::TypeArg;
    match arg {
        TypeArg::Any => false,
        TypeArg::Exact(ty) | TypeArg::Extends(ty) | TypeArg::Super(ty) => type_sig_has_vars(ty),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classpool::PoolReport;
    use crate::test_support::MapCtx;

    fn hierarchy<'a>(
        ctx: &'a MapCtx,
        report: &'a PoolReport,
        cache: &'a AncestorCache,
    ) -> TypeHierarchy<'a> {
        TypeHierarchy::new(ctx, report, cache, 256)
    }

    fn class(name: &str) -> ClassRef {
        ClassRef::new(name)
    }

    #[test]
    fn subtype_uses_the_ancestor_set_and_stays_three_valued() {
        let mut ctx = MapCtx::new("demo/A");
        ctx.see_super("demo/A", Some("demo/Base"));
        ctx.see_super("demo/Base", Some(OBJECT));
        ctx.see_super("demo/Derived", Some("demo/A"));
        ctx.see_super("demo/Unrelated", Some(OBJECT));
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let hierarchy = hierarchy(&ctx, &report, &cache);

        assert_eq!(
            hierarchy.is_subtype(&class("demo/A"), &class("demo/A")),
            Verdict::Yes
        );
        assert_eq!(
            hierarchy.is_subtype(&class("demo/A"), &class("demo/Base")),
            Verdict::Yes
        );
        assert_eq!(
            hierarchy.is_subtype(&class("demo/A"), &class(OBJECT)),
            Verdict::Yes
        );
        assert_eq!(
            hierarchy.is_subtype(&class("demo/Derived"), &class("demo/Base")),
            Verdict::Yes
        );
        assert_eq!(
            hierarchy.is_subtype(&class("demo/A"), &class("demo/Derived")),
            Verdict::No
        );
        assert_eq!(
            hierarchy.is_subtype(&class(OBJECT), &class("demo/A")),
            Verdict::No
        );
        assert_eq!(
            hierarchy.is_subtype(&class("demo/A"), &class("demo/Unrelated")),
            Verdict::No
        );
        assert_eq!(
            hierarchy.is_subtype(&class("[I"), &class(OBJECT)),
            Verdict::Yes
        );
        assert_eq!(
            hierarchy.is_subtype(&class("[I"), &class("java/lang/Cloneable")),
            Verdict::Unknown
        );
        // Missing metadata behind a named ancestor: the direct answer is Yes,
        // everything past it is unknown.
        assert_eq!(
            hierarchy.is_subtype(&class("demo/Ghost"), &class("demo/Missing")),
            Verdict::Unknown
        );
    }

    #[test]
    fn common_supertype_takes_the_minimal_printable_ancestor() {
        let mut ctx = MapCtx::new("demo/A");
        for (name, super_name) in [
            ("demo/IOException", "demo/Exception"),
            ("demo/SQLException", "demo/Exception"),
            ("demo/Exception", OBJECT),
            ("java/lang/String", OBJECT),
            ("java/lang/Integer", OBJECT),
            ("java/io/Serializable", OBJECT),
            ("java/lang/Comparable", OBJECT),
            ("demo/ArrayList", "demo/AbstractList"),
            ("demo/LinkedList", "demo/AbstractList"),
            ("demo/AbstractList", OBJECT),
        ] {
            ctx.see_super(name, Some(super_name));
            ctx.see_flags(name, AccessFlags::PUBLIC | AccessFlags::SUPER);
        }
        ctx.see_interfaces(
            "java/lang/String",
            &["java/io/Serializable", "java/lang/Comparable"],
        );
        ctx.see_interfaces(
            "java/lang/Integer",
            &["java/io/Serializable", "java/lang/Comparable"],
        );
        ctx.see_flags(
            "java/io/Serializable",
            AccessFlags::PUBLIC | AccessFlags::INTERFACE,
        );
        ctx.see_flags(
            "java/lang/Comparable",
            AccessFlags::PUBLIC | AccessFlags::INTERFACE,
        );
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let hierarchy = hierarchy(&ctx, &report, &cache);

        assert_eq!(
            hierarchy.common_supertype(&class("demo/IOException"), &class("demo/SQLException")),
            Some(class("demo/Exception"))
        );
        assert_eq!(
            hierarchy.common_supertype(&class("demo/ArrayList"), &class("demo/LinkedList")),
            Some(class("demo/AbstractList"))
        );
        // Two minimal interfaces: internal-name byte order picks Serializable.
        assert_eq!(
            hierarchy.common_supertype(&class("java/lang/String"), &class("java/lang/Integer")),
            Some(class("java/io/Serializable"))
        );
    }

    #[test]
    fn a_class_beats_an_interface_at_the_same_depth() {
        let mut ctx = MapCtx::new("demo/A");
        ctx.see_super("demo/Animal", Some(OBJECT));
        ctx.see_super("demo/Runnable", Some(OBJECT));
        ctx.see_super("demo/Dog", Some("demo/Animal"));
        ctx.see_super("demo/Cat", Some("demo/Animal"));
        ctx.see_interfaces("demo/Dog", &["demo/Runnable"]);
        ctx.see_interfaces("demo/Cat", &["demo/Runnable"]);
        ctx.see_flags("demo/Animal", AccessFlags::PUBLIC | AccessFlags::SUPER);
        ctx.see_flags("demo/Dog", AccessFlags::PUBLIC | AccessFlags::SUPER);
        ctx.see_flags("demo/Cat", AccessFlags::PUBLIC | AccessFlags::SUPER);
        ctx.see_flags(
            "demo/Runnable",
            AccessFlags::PUBLIC | AccessFlags::INTERFACE,
        );
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let hierarchy = hierarchy(&ctx, &report, &cache);
        assert_eq!(
            hierarchy.common_supertype(&class("demo/Dog"), &class("demo/Cat")),
            Some(class("demo/Animal"))
        );
    }

    /// The literal diamond: `C extends B implements I` while `B implements I`
    /// is legal Java. `I` is met twice, but only once on each path, so it is a
    /// revisit, not a cycle: no `HierarchyCycle`, the ancestor set stays
    /// complete, and a negative answer is still provable (ADR 0016 §6, ADR
    /// 0023 §3).
    #[test]
    fn a_literal_diamond_is_a_revisit_not_a_cycle() {
        let mut ctx = MapCtx::new("demo/C");
        ctx.see_super("demo/C", Some("demo/B"));
        ctx.see_interfaces("demo/C", &["demo/I"]);
        ctx.see_super("demo/B", Some(OBJECT));
        ctx.see_interfaces("demo/B", &["demo/I"]);
        ctx.see_super("demo/I", Some(OBJECT));
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let hierarchy = hierarchy(&ctx, &report, &cache);

        assert_eq!(
            hierarchy.is_subtype(&class("demo/C"), &class("demo/I")),
            Verdict::Yes,
            "the second path to the interface still proves the subtype"
        );
        assert_eq!(
            hierarchy.is_subtype(&class("demo/C"), &class("demo/Unrelated")),
            Verdict::No,
            "a diamond stays complete, so a negative is still a proof"
        );
        assert_eq!(
            hierarchy.common_supertype(&class("demo/B"), &class("demo/C")),
            Some(class("demo/B")),
            "the class ancestor wins over the revisited interface"
        );
        assert!(
            report.diagnostics().is_empty(),
            "a diamond must not record a cycle: {:?}",
            report.diagnostics()
        );
    }

    #[test]
    fn an_incomplete_side_keeps_the_merge_type() {
        let mut ctx = MapCtx::new("demo/A");
        ctx.see_super("demo/Ghost", Some("demo/GhostBase"));
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let hierarchy = hierarchy(&ctx, &report, &cache);
        assert_eq!(
            hierarchy.common_supertype(&class("demo/Ghost"), &class(OBJECT)),
            None
        );
    }

    #[test]
    fn printable_filters_by_package_and_enclosing_chain() {
        let mut ctx = MapCtx::new("demo/A");
        ctx.see_super("demo/A", Some(OBJECT));
        ctx.see_super("demo/PublicTop", Some(OBJECT));
        ctx.see_flags("demo/PublicTop", AccessFlags::PUBLIC | AccessFlags::SUPER);
        ctx.see_super("demo/PackageTop", Some(OBJECT));
        ctx.see_flags("demo/PackageTop", AccessFlags::SUPER);
        ctx.see_super("other/PackageTop", Some(OBJECT));
        ctx.see_flags("other/PackageTop", AccessFlags::SUPER);
        ctx.see_super("other/PublicTop", Some(OBJECT));
        ctx.see_flags("other/PublicTop", AccessFlags::PUBLIC | AccessFlags::SUPER);
        ctx.see_flags("demo/Outer", AccessFlags::PUBLIC | AccessFlags::SUPER);
        ctx.see_enclosing("demo/Outer$Public", "demo/Outer", Some("Public"));
        ctx.see_flags("demo/Outer$Public", AccessFlags::PUBLIC);
        ctx.see_enclosing("demo/Outer$Private", "demo/Outer", Some("Private"));
        ctx.see_flags("demo/Outer$Private", AccessFlags::PRIVATE);
        ctx.see_enclosing("demo/Outer$Anon", "demo/Outer", None);
        ctx.see_flags("demo/Outer$Anon", AccessFlags::SUPER);
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let hierarchy = hierarchy(&ctx, &report, &cache);

        assert!(hierarchy.printable(&class(OBJECT)));
        assert!(hierarchy.printable(&class("demo/PackageTop")));
        assert!(!hierarchy.printable(&class("other/PackageTop")));
        assert!(hierarchy.printable(&class("other/PublicTop")));
        assert!(hierarchy.printable(&class("demo/Outer$Public")));
        assert!(!hierarchy.printable(&class("demo/Outer$Private")));
        assert!(!hierarchy.printable(&class("demo/Outer$Anon")));
        assert!(!hierarchy.printable(&class("demo/Missing")));
    }

    #[test]
    fn a_missing_metadata_side_is_never_a_proof() {
        let mut ctx = MapCtx::new("demo/A");
        ctx.see_super("demo/A", Some("demo/Base"));
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let hierarchy = hierarchy(&ctx, &report, &cache);
        assert_eq!(
            hierarchy.is_subtype(&class("demo/A"), &class("demo/Base")),
            Verdict::Yes,
            "the direct supertype is local evidence"
        );
        assert_eq!(
            hierarchy.is_subtype(&class("demo/A"), &class("demo/Object2")),
            Verdict::Unknown,
            "a missing grandparent is unknown, not No"
        );
        assert!(!hierarchy.printable(&class("demo/Base")));
    }

    fn method(name: &str, desc: &str, flags: AccessFlags) -> MethodInfo {
        MethodInfo {
            flags,
            name: std::sync::Arc::from(name),
            desc: crate::model::MethodDescriptor::parse(desc).expect("descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: None,
        }
    }

    #[test]
    fn override_query_is_three_valued_and_conservative() {
        let mut ctx = MapCtx::new("demo/Child");
        ctx.see_super("demo/Child", Some("demo/Base"));
        ctx.see_super("demo/Base", Some(OBJECT));
        ctx.see_flags("demo/Child", AccessFlags::PUBLIC | AccessFlags::SUPER);
        ctx.see_flags("demo/Base", AccessFlags::PUBLIC | AccessFlags::SUPER);
        ctx.see_method("demo/Base", "value", "()I", AccessFlags::PUBLIC);
        ctx.see_method(
            "demo/Base",
            "covariant",
            "()Ljava/lang/Object;",
            AccessFlags::PUBLIC,
        );
        ctx.see_method(
            "demo/Base",
            "overload",
            "(Ljava/lang/String;)I",
            AccessFlags::PUBLIC,
        );
        ctx.see_method(
            "demo/Base",
            "finalMethod",
            "()V",
            AccessFlags::PUBLIC | AccessFlags::FINAL,
        );
        ctx.see_method(
            "demo/Base",
            "staticMethod",
            "()V",
            AccessFlags::PUBLIC | AccessFlags::STATIC,
        );
        ctx.see_method(
            "demo/Base",
            "privateMethod",
            "()V",
            AccessFlags::PUBLIC | AccessFlags::PRIVATE,
        );
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let overrides_hierarchy = hierarchy(&ctx, &report, &cache);
        let child = class("demo/Child");

        assert_eq!(
            overrides_hierarchy.overrides(&child, &method("value", "()I", AccessFlags::empty())),
            Verdict::Yes
        );
        assert_eq!(
            overrides_hierarchy.overrides(
                &child,
                &method("covariant", "()Ljava/lang/String;", AccessFlags::empty())
            ),
            Verdict::Yes,
            "covariant return matches through Verdict::Yes"
        );
        assert_eq!(
            overrides_hierarchy
                .overrides(&child, &method("overload", "(I)I", AccessFlags::empty())),
            Verdict::No,
            "parameters must match descriptor by descriptor"
        );
        for excluded in ["finalMethod", "staticMethod", "privateMethod"] {
            assert_eq!(
                overrides_hierarchy
                    .overrides(&child, &method(excluded, "()V", AccessFlags::empty())),
                Verdict::No,
                "{excluded} cannot be overridden"
            );
        }
        assert_eq!(
            overrides_hierarchy
                .overrides(&child, &method("staticMethod", "()V", AccessFlags::STATIC)),
            Verdict::No
        );
        assert_eq!(
            overrides_hierarchy.overrides(
                &child,
                &method("privateMethod", "()V", AccessFlags::PRIVATE)
            ),
            Verdict::No
        );
        assert_eq!(
            overrides_hierarchy.overrides(&child, &method("<init>", "()V", AccessFlags::empty())),
            Verdict::No
        );
        assert_eq!(
            overrides_hierarchy.overrides(&child, &method("missing", "()V", AccessFlags::empty())),
            Verdict::No
        );

        // Interface declaration classes never get the annotation.
        ctx.see_flags("demo/Iface", AccessFlags::PUBLIC | AccessFlags::INTERFACE);
        ctx.see_super("demo/Iface", Some(OBJECT));
        ctx.see_interfaces("demo/Iface", &["demo/SuperIface"]);
        ctx.see_flags(
            "demo/SuperIface",
            AccessFlags::PUBLIC | AccessFlags::INTERFACE,
        );
        ctx.see_super("demo/SuperIface", Some(OBJECT));
        ctx.see_method(
            "demo/SuperIface",
            "tag",
            "()Ljava/lang/String;",
            AccessFlags::PUBLIC,
        );
        let overrides_hierarchy = hierarchy(&ctx, &report, &cache);
        assert_eq!(
            overrides_hierarchy.overrides(
                &class("demo/Iface"),
                &method("tag", "()Ljava/lang/String;", AccessFlags::empty())
            ),
            Verdict::No
        );

        // A missing ancestor branch degrades the whole query to Unknown.
        let mut broken = MapCtx::new("demo/Child");
        broken.see_super("demo/Child", Some("demo/Missing"));
        broken.see_flags("demo/Child", AccessFlags::PUBLIC | AccessFlags::SUPER);
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let overrides_hierarchy = hierarchy(&broken, &report, &cache);
        assert_eq!(
            overrides_hierarchy.overrides(
                &class("demo/Child"),
                &method("value", "()I", AccessFlags::empty())
            ),
            Verdict::Unknown
        );
    }

    #[test]
    fn override_query_skips_generic_declarers_annotations_and_out_of_scope_ancestors() {
        let mut ctx = MapCtx::new("demo/Child");
        ctx.see_super("demo/Child", Some("demo/Base"));
        ctx.see_super("demo/Base", Some(OBJECT));
        ctx.see_flags("demo/Child", AccessFlags::PUBLIC | AccessFlags::SUPER);
        ctx.see_flags("demo/Base", AccessFlags::PUBLIC | AccessFlags::SUPER);
        ctx.see_method(
            "demo/Base",
            "get",
            "()Ljava/lang/Object;",
            AccessFlags::PUBLIC,
        );
        ctx.see_flags(
            "demo/Ann",
            AccessFlags::PUBLIC | AccessFlags::INTERFACE | AccessFlags::ANNOTATION,
        );
        ctx.see_interfaces("demo/Child", &["demo/Ann"]);
        ctx.see_super("demo/Ann", Some(OBJECT));
        ctx.see_method(
            "demo/Ann",
            "value",
            "()Ljava/lang/String;",
            AccessFlags::PUBLIC,
        );
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let overrides_hierarchy = hierarchy(&ctx, &report, &cache);

        // The candidate's generic signature is fine: P32's covariant bridge
        // declaring method itself has no type variables.
        let bridge = method("get", "()Ljava/lang/String;", AccessFlags::empty());
        assert_eq!(
            overrides_hierarchy.overrides(&class("demo/Child"), &bridge),
            Verdict::Yes
        );

        // A declaring method whose own signature mentions a type variable is
        // not provable from erased descriptors.
        let mut generic_declarer = method("get", "()Ljava/lang/Object;", AccessFlags::empty());
        generic_declarer.signature = Some(crate::model::SignatureRef::new("()TT;"));
        assert_eq!(
            overrides_hierarchy.overrides(&class("demo/Child"), &generic_declarer),
            Verdict::No
        );

        // Annotation types are skipped even when their element matches.
        assert_eq!(
            overrides_hierarchy.overrides(
                &class("demo/Child"),
                &method("value", "()Ljava/lang/String;", AccessFlags::empty())
            ),
            Verdict::No
        );

        // The batch scope refuses a sibling ancestor outside the output unit.
        let scoped =
            overrides_hierarchy.overrides_with(&class("demo/Child"), &bridge, &|ancestor| {
                ancestor.as_str() == "demo/Iface"
            });
        assert_eq!(scoped, Verdict::No);
    }

    #[test]
    fn override_query_honours_interface_methods_and_visibility() {
        let mut ctx = MapCtx::new("demo/Impl");
        ctx.see_super("demo/Impl", Some(OBJECT));
        ctx.see_interfaces("demo/Impl", &["demo/Iface"]);
        ctx.see_super("demo/Iface", Some(OBJECT));
        ctx.see_flags("demo/Impl", AccessFlags::PUBLIC | AccessFlags::SUPER);
        ctx.see_flags("demo/Iface", AccessFlags::PUBLIC | AccessFlags::INTERFACE);
        ctx.see_method(
            "demo/Iface",
            "name",
            "()Ljava/lang/String;",
            AccessFlags::PUBLIC | AccessFlags::ABSTRACT,
        );
        ctx.see_super("demo/SamePkg", Some(OBJECT));
        ctx.see_flags("demo/SamePkg", AccessFlags::PUBLIC | AccessFlags::SUPER);
        ctx.see_method("demo/SamePkg", "pkg", "()V", AccessFlags::empty());
        ctx.see_super("demo/Child", Some("demo/SamePkg"));
        ctx.see_flags("demo/Child", AccessFlags::PUBLIC | AccessFlags::SUPER);
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let overrides_hierarchy = hierarchy(&ctx, &report, &cache);

        assert_eq!(
            overrides_hierarchy.overrides(
                &class("demo/Impl"),
                &method("name", "()Ljava/lang/String;", AccessFlags::empty())
            ),
            Verdict::Yes,
            "a public interface method is an override target"
        );
        assert_eq!(
            overrides_hierarchy.overrides(
                &class("demo/Child"),
                &method("pkg", "()V", AccessFlags::empty())
            ),
            Verdict::Yes,
            "a package-private method in the same package is visible"
        );

        let mut other = MapCtx::new("other/Child");
        other.see_super("other/Child", Some("demo/SamePkg"));
        other.see_flags("other/Child", AccessFlags::PUBLIC | AccessFlags::SUPER);
        other.see_super("demo/SamePkg", Some(OBJECT));
        other.see_flags("demo/SamePkg", AccessFlags::PUBLIC | AccessFlags::SUPER);
        other.see_method("demo/SamePkg", "pkg", "()V", AccessFlags::empty());
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let overrides_hierarchy = hierarchy(&other, &report, &cache);
        assert_eq!(
            overrides_hierarchy.overrides(
                &class("other/Child"),
                &method("pkg", "()V", AccessFlags::empty())
            ),
            Verdict::No,
            "a package-private method of another package is not inherited"
        );
    }

    #[test]
    fn a_300_level_chain_truncates_instead_of_guessing() {
        let mut ctx = MapCtx::new("demo/C0");
        let mut previous = OBJECT.to_string();
        for level in (0..300).rev() {
            let name = format!("demo/C{level}");
            ctx.see_super(&name, Some(&previous));
            previous = name;
        }
        let report = PoolReport::default();
        let cache = AncestorCache::default();
        let hierarchy = hierarchy(&ctx, &report, &cache);
        assert_eq!(
            hierarchy.is_subtype(&class("demo/C0"), &class("demo/C255")),
            Verdict::Yes,
            "the ceiling still proves everything it visited"
        );
        assert_eq!(
            hierarchy.is_subtype(&class("demo/C0"), &class("demo/C256")),
            Verdict::Unknown,
            "past the ceiling is unknown, not No"
        );
        let codes = report
            .diagnostics()
            .iter()
            .map(|diag| diag.code)
            .collect::<Vec<_>>();
        assert_eq!(codes, [crate::diag::DiagCode::HierarchyTruncated]);
    }
}
