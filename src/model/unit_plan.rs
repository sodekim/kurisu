//! `UnitPlan`: which class lands in which `.java` file (spec §5.3, ADR 0022
//! §3). The cross-classfile passes and `prepare` both consume it; neither
//! re-derives root selection.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::ClassRef;

/// One class's placement in the output tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placement {
    /// The class's file is already certain: it is the root or a folded member.
    Fixed,
    /// A local/anonymous class (or a member of one): its file depends on the
    /// `local_class` inline/standalone decision, which runs after the
    /// per-method passes. Cross-classfile rewrites stay conservative here.
    Deferred,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct UnitPlan {
    /// class -> output root, for classes whose file is already certain.
    fixed: BTreeMap<ClassRef, ClassRef>,
    /// class -> planned output root, `Deferred` ones included.
    planned: BTreeMap<ClassRef, (ClassRef, Placement)>,
    /// `$SwitchMap$` holders: indexed, never candidates, never written.
    pub(crate) holders: BTreeSet<ClassRef>,
    /// Classes of this run that print as `enum` syntax, so `case CONST:` is
    /// legal for them (ADR 0022 §5 condition 6).
    pub(crate) simple_enums: BTreeSet<ClassRef>,
    /// Enums this unit promotes to `enum` syntax because at least one constant
    /// body of theirs is in the input unit (ADR 0021 §1). `prepare` reads this
    /// to select `EnumMode::Promoted`; `enum_body` is the pass that implements
    /// it.
    pub(crate) promoted_enums: BTreeSet<ClassRef>,
    /// Declared method signatures per class, for the deterministic
    /// `$access$NNN` helper naming of ADR 0022 §4.
    methods: BTreeMap<ClassRef, BTreeSet<(String, String)>>,
}

impl UnitPlan {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// A single-class input: the class is the whole output unit.
    pub(crate) fn single(class: &ClassRef) -> Self {
        let mut plan = Self::new();
        plan.fixed.insert(class.clone(), class.clone());
        plan.planned
            .insert(class.clone(), (class.clone(), Placement::Fixed));
        plan
    }

    /// Record one declared method signature of `class`.
    pub(crate) fn add_method(&mut self, class: &ClassRef, name: &str, desc: &str) {
        self.methods
            .entry(class.clone())
            .or_default()
            .insert((name.to_string(), desc.to_string()));
    }

    /// A helper name must not shadow a method the owner already declares with
    /// the same signature (ADR 0022 §4).
    pub(crate) fn method_taken(&self, class: &ClassRef, name: &str, desc: &str) -> bool {
        self.methods
            .get(class)
            .is_some_and(|methods| methods.contains(&(name.to_string(), desc.to_string())))
    }

    pub(crate) fn add_fixed(&mut self, class: &ClassRef, root: &ClassRef) {
        self.fixed.insert(class.clone(), root.clone());
        self.planned
            .insert(class.clone(), (root.clone(), Placement::Fixed));
    }

    pub(crate) fn add_deferred(&mut self, class: &ClassRef, root: &ClassRef) {
        self.planned
            .insert(class.clone(), (root.clone(), Placement::Deferred));
    }

    /// The `.java` file of a class whose placement is already decided.
    pub(crate) fn fixed_unit(&self, class: &ClassRef) -> Option<&ClassRef> {
        self.fixed.get(class)
    }

    #[allow(dead_code)]
    pub(crate) fn placement(&self, class: &ClassRef) -> Option<Placement> {
        self.planned.get(class).map(|(_, placement)| *placement)
    }

    /// Both classes land in the same `.java` and that file is already known.
    /// Same file means same top-level class body, which is exactly the scope
    /// private members are accessible in, so an inlined member access is
    /// always legal there.
    pub(crate) fn same_output_unit(&self, left: &ClassRef, right: &ClassRef) -> bool {
        match (self.fixed_unit(left), self.fixed_unit(right)) {
            (Some(one), Some(two)) => one == two,
            _ => false,
        }
    }

    /// A class this run writes out in some form (folded or standalone).
    pub(crate) fn is_real(&self, class: &ClassRef) -> bool {
        self.planned.contains_key(class)
    }

    #[allow(dead_code)]
    pub(crate) fn is_holder(&self, class: &ClassRef) -> bool {
        self.holders.contains(class)
    }

    pub(crate) fn is_simple_enum(&self, class: &ClassRef) -> bool {
        self.simple_enums.contains(class)
    }

    /// This enum has a constant body in the unit, so `enum_body` promotes it
    /// (ADR 0021 §1). A metadata fact: the pass still decides whether the
    /// promotion holds.
    pub(crate) fn is_promoted_enum(&self, class: &ClassRef) -> bool {
        self.promoted_enums.contains(class)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_stable_members_share_an_output_unit() {
        let root = ClassRef::new("demo/Outer");
        let member = ClassRef::new("demo/Outer$In");
        let local = ClassRef::new("demo/Outer$1Local");
        let mut plan = UnitPlan::new();
        plan.add_fixed(&root, &root);
        plan.add_fixed(&member, &root);
        plan.add_deferred(&local, &root);

        assert!(plan.same_output_unit(&root, &member));
        assert!(plan.same_output_unit(&member, &root));
        // A local class may still become its own file, so it never inlines a
        // private member access across the classfile boundary.
        assert!(!plan.same_output_unit(&local, &root));
        assert!(!plan.same_output_unit(&root, &local));
        assert!(plan.is_real(&local));
        assert_eq!(plan.placement(&local), Some(Placement::Deferred));
        assert_eq!(plan.placement(&member), Some(Placement::Fixed));
    }

    #[test]
    fn a_single_class_input_is_its_own_unit() {
        let class = ClassRef::new("demo/Only");
        let plan = UnitPlan::single(&class);
        assert!(plan.same_output_unit(&class, &class));
        assert!(plan.is_real(&class));
        assert!(!plan.is_holder(&class));
    }
}
