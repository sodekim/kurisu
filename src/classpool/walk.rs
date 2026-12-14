//! Explicit hierarchy traversal: node ceiling and cycle detection on top of the
//! direct `Ctx` queries (ADR 0016 §6, ADR 0023 §3).
//!
//! Passes never write `while let Some(super)` loops: every traversal goes
//! through this walker so the visit count and cycle guard live in one place.
//! Over-limit and cycles only downgrade to "the remaining ancestors are
//! unknown"; they never make a method a placeholder or a class fail.
//!
//! A node that is met again through a different path is a **revisit** (a
//! diamond), not a cycle: only a node on the current traversal path closes a
//! loop. Revisits are skipped silently and never mark the ancestor set
//! incomplete (ADR 0016 §6 implementation erratum).

use std::collections::BTreeSet;

use crate::classpool::PoolReport;
use crate::diag::DiagCode;
use crate::model::{ClassRef, Ctx};

/// The JVM root. It is a known terminal: its own parents are never queried.
pub(crate) const OBJECT: &str = "java/lang/Object";

/// Result of one walk. `ancestors` excludes the start class. A referenced name
/// stays in `ancestors` even when its metadata is unavailable: the bytecode
/// reference is still evidence for a direct answer, while `unknown` keeps the
/// rest of the path honest.
#[derive(Clone, Debug, Default)]
pub(crate) struct Walk {
    pub ancestors: Vec<ClassRef>,
    pub truncated: bool,
    pub cycle: bool,
    /// A referenced supertype had no usable metadata, so the rest of that
    /// branch (and therefore the whole walk) is unknown.
    pub unknown: bool,
}

impl Walk {
    pub(crate) fn is_complete(&self) -> bool {
        !self.truncated && !self.cycle && !self.unknown
    }
}

pub(crate) struct HierarchyWalker<'a> {
    ctx: &'a dyn Ctx,
    limit: usize,
}

enum Step {
    Enter(ClassRef),
    Leave(ClassRef),
}

impl<'a> HierarchyWalker<'a> {
    pub(crate) fn new(ctx: &'a dyn Ctx, limit: usize) -> Self {
        Self { ctx, limit }
    }

    /// Visit `root` and its supertypes depth-first (super first, then the
    /// declared interface order). Missing or failed ancestors are unknown and
    /// silent; a cycle or the node ceiling stops the walk and records a warn.
    pub(crate) fn ancestors(&self, root: &ClassRef, report: &PoolReport) -> Walk {
        let mut walk = Walk::default();
        let mut path: BTreeSet<ClassRef> = BTreeSet::new();
        let mut done: BTreeSet<ClassRef> = BTreeSet::new();
        let mut stack = vec![Step::Enter(root.clone())];
        let mut nodes = 0usize;
        while let Some(step) = stack.pop() {
            match step {
                Step::Leave(node) => {
                    path.remove(&node);
                    done.insert(node);
                }
                Step::Enter(node) => {
                    if path.contains(&node) {
                        walk.cycle = true;
                        report.note(
                            DiagCode::HierarchyCycle,
                            root.as_str(),
                            format!(
                                "hierarchy of {} reaches {} twice; the rest stays unknown",
                                root.as_str(),
                                node.as_str()
                            ),
                        );
                        break;
                    }
                    if done.contains(&node) {
                        // A diamond: the same ancestor reached through another
                        // path. Skip the revisit; it is not a cycle.
                        continue;
                    }
                    if nodes >= self.limit {
                        walk.truncated = true;
                        report.note(
                            DiagCode::HierarchyTruncated,
                            root.as_str(),
                            format!(
                                "max_hierarchy_nodes={} reached while walking {}",
                                self.limit,
                                root.as_str()
                            ),
                        );
                        break;
                    }
                    nodes += 1;
                    if &node != root {
                        walk.ancestors.push(node.clone());
                    }
                    if node.as_str() == OBJECT {
                        // Known terminal: do not ask for Object's own parents,
                        // and never let its absent metadata mark the walk
                        // unknown.
                        done.insert(node);
                        continue;
                    }
                    let super_class = self.ctx.super_class(&node);
                    let interfaces = self.ctx.interfaces(&node);
                    if super_class.is_none() {
                        // Every non-Object class has a super. A missing one
                        // means the metadata is not usable: unknown, silent.
                        walk.unknown = true;
                    }
                    path.insert(node.clone());
                    stack.push(Step::Leave(node));
                    for interface in interfaces.iter().rev() {
                        stack.push(Step::Enter(interface.clone()));
                    }
                    if let Some(super_class) = super_class {
                        stack.push(Step::Enter(super_class));
                    }
                }
            }
        }
        walk
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classpool::PoolReport;
    use crate::diag::Budget;
    use crate::test_support::MapCtx;

    fn make_ctx(supers: &[(&str, Option<&str>)], interfaces: &[(&str, &[&str])]) -> MapCtx {
        let mut ctx = MapCtx::new("demo/A");
        for (name, super_name) in supers {
            ctx.see_super(name, *super_name);
        }
        for (name, ifaces) in interfaces {
            ctx.see_interfaces(name, ifaces);
        }
        ctx
    }

    fn do_walk(ctx: &MapCtx, root: &str, limit: usize) -> (Walk, PoolReport) {
        let report = PoolReport::default();
        let walker = HierarchyWalker::new(ctx, limit);
        let walk = walker.ancestors(&ClassRef::new(root), &report);
        (walk, report)
    }

    #[test]
    fn walk_follows_super_chain_and_treats_missing_ancestors_as_unknown() {
        let ctx = make_ctx(&[("demo/A", Some("demo/B")), ("demo/B", Some(OBJECT))], &[]);
        let (walk, report) = do_walk(&ctx, "demo/A", Budget::default().max_hierarchy_nodes);
        assert_eq!(
            walk.ancestors
                .iter()
                .map(|class| class.as_str().to_string())
                .collect::<Vec<_>>(),
            ["demo/B", "java/lang/Object"]
        );
        assert!(walk.is_complete());
        assert!(report.is_empty(), "missing metadata is silent");

        // A referenced ancestor without metadata is still named, but the path
        // behind it is unknown.
        let ctx = make_ctx(&[("demo/A", Some("demo/B"))], &[]);
        let (walk, report) = do_walk(&ctx, "demo/A", Budget::default().max_hierarchy_nodes);
        assert_eq!(
            walk.ancestors
                .iter()
                .map(|class| class.as_str().to_string())
                .collect::<Vec<_>>(),
            ["demo/B"]
        );
        assert!(walk.unknown);
        assert!(!walk.is_complete());
        assert!(report.is_empty());
    }

    #[test]
    fn a_diamond_is_a_revisit_not_a_cycle() {
        let ctx = make_ctx(
            &[
                ("demo/A", Some(OBJECT)),
                ("demo/I1", Some(OBJECT)),
                ("demo/I2", Some(OBJECT)),
                ("demo/J", Some(OBJECT)),
            ],
            &[
                ("demo/A", &["demo/I1", "demo/I2"]),
                ("demo/I1", &["demo/J"]),
                ("demo/I2", &["demo/J"]),
            ],
        );
        let (walk, report) = do_walk(&ctx, "demo/A", Budget::default().max_hierarchy_nodes);
        let names = walk
            .ancestors
            .iter()
            .map(|class| class.as_str().to_string())
            .collect::<Vec<_>>();
        assert_eq!(names, ["java/lang/Object", "demo/I1", "demo/J", "demo/I2"]);
        assert!(!walk.cycle, "a shared ancestor is not a cycle");
        assert!(!walk.truncated);
        assert!(
            walk.is_complete(),
            "a diamond does not make the set incomplete"
        );
        assert!(report.is_empty(), "a diamond is silent");
    }

    #[test]
    fn walk_stops_on_a_cycle_on_the_current_path() {
        // javac cannot build this shape, which is why the fake context is
        // hand-rolled.
        let ctx = make_ctx(
            &[("demo/A", Some("demo/B")), ("demo/B", Some("demo/A"))],
            &[],
        );
        let (walk, report) = do_walk(&ctx, "demo/A", Budget::default().max_hierarchy_nodes);
        assert_eq!(
            walk.ancestors
                .iter()
                .map(|class| class.as_str().to_string())
                .collect::<Vec<_>>(),
            ["demo/B"]
        );
        assert!(walk.cycle);
        assert!(!walk.is_complete());
        let codes = report
            .diagnostics()
            .iter()
            .map(|diag| diag.code)
            .collect::<Vec<_>>();
        assert_eq!(codes, [DiagCode::HierarchyCycle]);
    }

    #[test]
    fn walk_stops_at_the_node_ceiling() {
        let ctx = make_ctx(
            &[
                ("demo/A", Some("demo/B")),
                ("demo/B", Some("demo/C")),
                ("demo/C", Some("demo/D")),
                ("demo/D", Some(OBJECT)),
            ],
            &[],
        );
        let (walk, report) = do_walk(&ctx, "demo/A", 2);
        assert_eq!(
            walk.ancestors
                .iter()
                .map(|class| class.as_str().to_string())
                .collect::<Vec<_>>(),
            ["demo/B"]
        );
        assert!(walk.truncated);
        assert!(!walk.is_complete());
        let codes = report
            .diagnostics()
            .iter()
            .map(|diag| diag.code)
            .collect::<Vec<_>>();
        assert_eq!(codes, [DiagCode::HierarchyTruncated]);
    }
}
