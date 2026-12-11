//! Explicit hierarchy traversal: node ceiling and cycle detection on top of the
//! pool's direct queries (ADR 0016 §6).
//!
//! Passes never write `while let Some(super)` loops: every traversal goes
//! through this walker so the visit count and cycle guard live in one place.
//! Over-limit and cycles only downgrade to "the remaining ancestors are
//! unknown"; they never make a method a placeholder or a class fail.

use std::collections::BTreeSet;

use crate::classpool::{ClassPool, Lookup, PoolReport};
use crate::diag::{DiagCode, PoolCursor};
use crate::model::ClassRef;

/// Result of one walk. `ancestors` excludes the start class and is deduplicated
/// in visit order.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)] // consumed by `hierarchy` in M3; M0 pins the walk contract
pub(crate) struct Walk {
    pub ancestors: Vec<ClassRef>,
    pub truncated: bool,
    pub cycle: bool,
}

#[allow(dead_code)]
impl Walk {
    pub(crate) fn is_complete(&self) -> bool {
        !self.truncated && !self.cycle
    }
}

#[allow(dead_code)] // `hierarchy` (M3) drives this; tests pin M0 behaviour
pub(crate) struct HierarchyWalker<'a> {
    pool: &'a ClassPool,
}

#[allow(dead_code)]
impl<'a> HierarchyWalker<'a> {
    pub(crate) fn new(pool: &'a ClassPool) -> Self {
        Self { pool }
    }

    /// Visit `root` and its supertypes breadth-first (super first, then the
    /// declared interface order). Missing or failed ancestors are unknown and
    /// silent; a cycle or the node ceiling stops the walk and records a warn.
    pub(crate) fn ancestors(
        &self,
        root: &ClassRef,
        cursor: &mut PoolCursor,
        report: &PoolReport,
    ) -> Walk {
        let limit = self.pool.budget().max_hierarchy_nodes;
        let mut walk = Walk::default();
        let mut visited = BTreeSet::new();
        let mut queue = std::collections::VecDeque::new();
        queue.push_back(root.clone());
        let mut nodes = 0usize;
        while let Some(current) = queue.pop_front() {
            if nodes >= limit {
                walk.truncated = true;
                report.note(
                    DiagCode::HierarchyTruncated,
                    root.as_str(),
                    format!(
                        "max_hierarchy_nodes={limit} reached while walking {}",
                        root.as_str()
                    ),
                );
                break;
            }
            if !visited.insert(current.clone()) {
                walk.cycle = true;
                report.note(
                    DiagCode::HierarchyCycle,
                    root.as_str(),
                    format!(
                        "hierarchy of {} reaches {} twice; the rest stays unknown",
                        root.as_str(),
                        current.as_str()
                    ),
                );
                break;
            }
            nodes += 1;
            if &current != root {
                walk.ancestors.push(current.clone());
            }
            let meta = match self.pool.lookup(&current, cursor, report) {
                Lookup::Loaded(meta) => meta,
                _ => continue,
            };
            if let Some(super_class) = &meta.super_class {
                queue.push_back(super_class.clone());
            }
            for interface in &meta.interfaces {
                queue.push_back(interface.clone());
            }
        }
        walk
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classpool::{ClassPool, PoolReport};
    use crate::diag::Budget;
    use crate::input::{ClassSource, SourceResult};
    use crate::model::ClassRef;
    use crate::test_support::{class_bytes, class_bytes_with};
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::rc::Rc;

    struct FakeSource {
        entries: BTreeMap<String, Vec<u8>>,
        reads: RefCell<Vec<String>>,
    }

    impl ClassSource for FakeSource {
        fn bytes(&self, name: &ClassRef) -> SourceResult {
            self.reads.borrow_mut().push(name.as_str().to_string());
            match self.entries.get(name.as_str()) {
                Some(bytes) => SourceResult::Hit(bytes.clone()),
                None => SourceResult::Miss,
            }
        }
    }

    fn pool(classes: &[(&str, &str)], budget: Budget) -> ClassPool {
        let entries = classes
            .iter()
            .map(|(name, super_name)| {
                let bytes = if super_name.is_empty() {
                    class_bytes(name, 52)
                } else {
                    class_bytes_with(name, 52, super_name, &[])
                };
                (name.to_string(), bytes)
            })
            .collect();
        let source = Rc::new(FakeSource {
            entries,
            reads: RefCell::new(Vec::new()),
        });
        ClassPool::new(Some(source as Rc<dyn ClassSource>), Vec::new(), budget)
    }

    #[test]
    fn walk_follows_super_chain_and_treats_missing_ancestors_as_unknown() {
        let pool = pool(
            &[("demo/A", "demo/B"), ("demo/B", "java/lang/Object")],
            Budget::default(),
        );
        let walker = HierarchyWalker::new(&pool);
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();
        let walk = walker.ancestors(&ClassRef::new("demo/A"), &mut cursor, &report);
        assert_eq!(
            walk.ancestors
                .iter()
                .map(|class| class.as_str().to_string())
                .collect::<Vec<_>>(),
            ["demo/B", "java/lang/Object"]
        );
        assert!(walk.is_complete());
        assert!(report.is_empty(), "missing metadata is silent");
    }

    #[test]
    fn walk_stops_on_a_cycle() {
        // javac cannot build this shape, which is why the fixture builder is
        // hand-rolled.
        let pool = pool(
            &[("demo/A", "demo/B"), ("demo/B", "demo/A")],
            Budget::default(),
        );
        let walker = HierarchyWalker::new(&pool);
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();
        let walk = walker.ancestors(&ClassRef::new("demo/A"), &mut cursor, &report);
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
        let pool = pool(
            &[
                ("demo/A", "demo/B"),
                ("demo/B", "demo/C"),
                ("demo/C", "demo/D"),
                ("demo/D", "java/lang/Object"),
            ],
            Budget {
                max_hierarchy_nodes: 2,
                ..Budget::default()
            },
        );
        let walker = HierarchyWalker::new(&pool);
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();
        let walk = walker.ancestors(&ClassRef::new("demo/A"), &mut cursor, &report);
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
