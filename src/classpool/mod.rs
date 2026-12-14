//! The class pool: ordered sources, four-state lookups, run-level negative
//! caches, two LRUs and per-output-unit budgets (spec §5.2, ADR 0016).
//!
//! The pool never decides what to decompile, and it never auto-discovers a JDK.
//! It only answers "metadata for this internal name" and "code for this
//! sibling method". All entries are metadata with `MethodInfo.code` stripped;
//! the class under decompilation is held by the driver and exposed through
//! [`PoolView::this`].

pub(crate) mod shapes;
pub(crate) mod walk;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use crate::classfile;
use crate::diag::{Budget, DiagCode, DiagError, PoolCursor, Stage};
use crate::input::{ClassSource, SourceResult};
use crate::model::{
    AccessFlags, BudgetKind, ClassFile, ClassRef, CodeLookup, CodeUnresolved, Ctx, EnclosingInfo,
    Failure, FieldInfo, MethodDescriptor, MethodInfo, TypeRef,
};

/// One pool answer (ADR 0016 §4).
#[derive(Clone, Debug)]
pub(crate) enum Lookup {
    /// Metadata is available; `MethodInfo.code` is always `None`.
    Loaded(Arc<ClassFile>),
    /// No source has the name; cached for the rest of the run.
    Absent,
    /// A source claimed the name but the bytes are unusable; cached for the
    /// rest of the run.
    Failed(Failure),
    /// The output unit's budget stopped the lookup; never cached run-wide.
    Unavailable(BudgetKind),
}

/// Run-level pool over an ordered source chain.
pub(crate) struct ClassPool {
    unit: Option<Rc<dyn ClassSource>>,
    classpath: Vec<Rc<dyn ClassSource>>,
    budget: Budget,
    meta: RefCell<Lru<ClassRef, Arc<ClassFile>>>,
    code: RefCell<Lru<CodeKey, Arc<crate::model::CodeView>>>,
    absent: RefCell<BTreeSet<ClassRef>>,
    failed: RefCell<BTreeMap<ClassRef, Failure>>,
}

type CodeKey = (ClassRef, Arc<str>, MethodDescriptor);

impl ClassPool {
    pub(crate) fn new(
        unit: Option<Rc<dyn ClassSource>>,
        classpath: Vec<Rc<dyn ClassSource>>,
        budget: Budget,
    ) -> Self {
        Self {
            unit,
            classpath,
            meta: RefCell::new(Lru::new(budget.meta_cache_capacity)),
            code: RefCell::new(Lru::new(budget.code_cache_capacity)),
            absent: RefCell::new(BTreeSet::new()),
            failed: RefCell::new(BTreeMap::new()),
            budget,
        }
    }

    pub(crate) fn budget(&self) -> &Budget {
        &self.budget
    }

    /// Metadata for `name`: the input unit owns its names, then `-cp` entries
    /// in command-line order, then nothing (ADR 0014 §6, ADR 0016 §3).
    pub(crate) fn lookup(
        &self,
        name: &ClassRef,
        cursor: &mut PoolCursor,
        report: &PoolReport,
    ) -> Lookup {
        if name.as_str().starts_with('[') {
            // Array names are not classes: no source may answer (ADR 0016 §2).
            return Lookup::Absent;
        }
        if let Some(kind) = cursor.cached_unavailable(name) {
            return Lookup::Unavailable(kind);
        }
        if let Some(failure) = self.failed.borrow().get(name) {
            return Lookup::Failed(*failure);
        }
        if self.absent.borrow().contains(name) {
            return Lookup::Absent;
        }
        if let Some(meta) = self.meta.borrow_mut().get(name) {
            return Lookup::Loaded(meta);
        }

        if let Some(unit) = &self.unit {
            match unit.bytes(name) {
                SourceResult::Hit(bytes) => {
                    // A unit-owned name never falls back to `-cp`; a failure is
                    // final for this run (ADR 0016 §3).
                    return self.load_unit_entry(name, &bytes);
                }
                SourceResult::Error(failure) => {
                    return self.remember_failure(name, failure);
                }
                SourceResult::Miss => {}
            }
        }

        for source in &self.classpath {
            match source.bytes(name) {
                SourceResult::Miss => continue,
                SourceResult::Error(failure) => {
                    return self.remember_external_failure(name, failure, report);
                }
                SourceResult::Hit(bytes) => {
                    if bytes.len() > self.budget.max_external_class_bytes {
                        return self.remember_external_failure(name, Failure::TooLarge, report);
                    }
                    if !cursor.take_external_load() {
                        cursor.mark_unavailable(name, BudgetKind::ExternalLoads);
                        report.note(
                            DiagCode::PoolLoadExceeded,
                            name.as_str(),
                            format!(
                                "max_external_class_loads={} exhausted; {} stays unresolved",
                                self.budget.max_external_class_loads,
                                name.as_str()
                            ),
                        );
                        return Lookup::Unavailable(BudgetKind::ExternalLoads);
                    }
                    match classfile::parse_metadata(&bytes) {
                        Ok(class) => {
                            let meta = Arc::new(class);
                            self.meta
                                .borrow_mut()
                                .insert(name.clone(), Arc::clone(&meta));
                            return Lookup::Loaded(meta);
                        }
                        Err(_) => {
                            // A failed class does not consume load budget
                            // (ADR 0016 §7).
                            cursor.refund_external_load();
                            return self.remember_external_failure(
                                name,
                                Failure::InvalidClassfile,
                                report,
                            );
                        }
                    }
                }
            }
        }

        self.absent.borrow_mut().insert(name.clone());
        Lookup::Absent
    }

    fn load_unit_entry(&self, name: &ClassRef, bytes: &[u8]) -> Lookup {
        match classfile::parse_metadata(bytes) {
            Ok(class) => {
                let meta = Arc::new(class);
                self.meta
                    .borrow_mut()
                    .insert(name.clone(), Arc::clone(&meta));
                Lookup::Loaded(meta)
            }
            Err(_) => self.remember_failure(name, Failure::InvalidClassfile),
        }
    }

    fn remember_failure(&self, name: &ClassRef, failure: Failure) -> Lookup {
        self.failed.borrow_mut().insert(name.clone(), failure);
        Lookup::Failed(failure)
    }

    fn remember_external_failure(
        &self,
        name: &ClassRef,
        failure: Failure,
        report: &PoolReport,
    ) -> Lookup {
        let code = match failure {
            Failure::TooLarge => DiagCode::ExternalClassTooLarge,
            Failure::InvalidClassfile | Failure::Io => DiagCode::ExternalClassInvalid,
        };
        report.note(
            code,
            name.as_str(),
            format!(
                "classpath class {} could not be used ({})",
                name.as_str(),
                failure_name(failure)
            ),
        );
        self.remember_failure(name, failure)
    }

    /// Method body of a sibling class: every query counts against
    /// `max_sibling_code_fetches`, cache hits included (ADR 0016 §7).
    pub(crate) fn method_code(
        &self,
        owner: &ClassRef,
        name: &str,
        desc: &MethodDescriptor,
        cursor: &mut PoolCursor,
        report: &PoolReport,
    ) -> CodeLookup {
        if !cursor.take_code_fetch() {
            report.note(
                DiagCode::PoolCodeFetchExceeded,
                owner.as_str(),
                format!(
                    "max_sibling_code_fetches={} exhausted; {}.{name}{desc} stays unresolved",
                    self.budget.max_sibling_code_fetches,
                    owner.as_str()
                ),
            );
            return CodeLookup::Unresolved(CodeUnresolved::Budget(BudgetKind::SiblingCodeFetches));
        }
        let key = (owner.clone(), Arc::<str>::from(name), desc.clone());
        if let Some(code) = self.code.borrow_mut().get(&key) {
            return CodeLookup::Found(code);
        }
        let meta = match self.lookup(owner, cursor, report) {
            Lookup::Loaded(meta) => meta,
            Lookup::Absent => {
                return CodeLookup::Unresolved(CodeUnresolved::ClassAbsent);
            }
            Lookup::Failed(failure) => {
                return CodeLookup::Unresolved(CodeUnresolved::ClassFailed(failure));
            }
            Lookup::Unavailable(kind) => {
                return CodeLookup::Unresolved(CodeUnresolved::Budget(kind));
            }
        };
        let Some(method) = meta.method_info(name, desc) else {
            return CodeLookup::Unresolved(CodeUnresolved::MethodMissing);
        };
        if method
            .flags
            .intersects(AccessFlags::ABSTRACT | AccessFlags::NATIVE)
        {
            return CodeLookup::NoCode;
        }
        let bytes = match self.fetch_bytes(owner) {
            Ok(bytes) => bytes,
            Err(failure) => {
                return CodeLookup::Unresolved(CodeUnresolved::ClassFailed(failure));
            }
        };
        let Ok(class) = classfile::parse(&bytes) else {
            return CodeLookup::Unresolved(CodeUnresolved::ClassFailed(Failure::InvalidClassfile));
        };
        let Some(method) = class.method_info(name, desc) else {
            return CodeLookup::Unresolved(CodeUnresolved::MethodMissing);
        };
        let Some(code) = method.code.clone() else {
            return CodeLookup::NoCode;
        };
        let code = Arc::new(code);
        self.code.borrow_mut().insert(key, Arc::clone(&code));
        CodeLookup::Found(code)
    }

    /// Re-read the bytes for a name the pool already resolved. Budgets are not
    /// charged twice; only the external byte ceiling still applies.
    fn fetch_bytes(&self, name: &ClassRef) -> Result<Vec<u8>, Failure> {
        if let Some(unit) = &self.unit {
            match unit.bytes(name) {
                SourceResult::Hit(bytes) => return Ok(bytes),
                SourceResult::Error(failure) => return Err(failure),
                SourceResult::Miss => {}
            }
        }
        for source in &self.classpath {
            match source.bytes(name) {
                SourceResult::Miss => continue,
                SourceResult::Error(failure) => return Err(failure),
                SourceResult::Hit(bytes) => {
                    if bytes.len() > self.budget.max_external_class_bytes {
                        return Err(Failure::TooLarge);
                    }
                    return Ok(bytes);
                }
            }
        }
        Err(Failure::Io)
    }
}

fn failure_name(failure: Failure) -> &'static str {
    match failure {
        Failure::InvalidClassfile => "invalid classfile",
        Failure::TooLarge => "over the external byte ceiling",
        Failure::Io => "io error",
    }
}

/// Diagnostics collected for one output unit: deduplicated by `(code, name)`
/// and rendered in `(code, name)` order (ADR 0016 §9).
#[derive(Default)]
pub(crate) struct PoolReport {
    entries: RefCell<BTreeMap<(DiagCode, String), String>>,
}

impl PoolReport {
    pub(crate) fn note(&self, code: DiagCode, name: &str, message: String) {
        self.entries
            .borrow_mut()
            .entry((code, name.to_string()))
            .or_insert(message);
    }

    #[allow(dead_code)]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.borrow().is_empty()
    }

    pub(crate) fn diagnostics(&self) -> Vec<DiagError> {
        let mut entries = self
            .entries
            .borrow()
            .iter()
            .map(|((code, name), message)| (*code, name.clone(), message.clone()))
            .collect::<Vec<_>>();
        entries
            .sort_by(|left, right| (left.0.as_str(), &left.1).cmp(&(right.0.as_str(), &right.1)));
        entries
            .into_iter()
            .map(|(code, name, message)| {
                DiagError::new(Stage::Pool, code, message).with_subject(name)
            })
            .collect()
    }
}

/// `Ctx` backed by the pool: `this` answers from the complete classfile the
/// pipeline holds, everything else from pool metadata (ADR 0016 §5).
pub(crate) struct PoolView<'a> {
    this: &'a ClassFile,
    pool: &'a ClassPool,
    /// Shared across every class of one output unit (ADR 0016 §7): the pool
    /// budget and the unit-scoped `Unavailable` cache end with the unit.
    cursor: Rc<RefCell<PoolCursor>>,
    report: Rc<PoolReport>,
}

impl<'a> PoolView<'a> {
    pub(crate) fn new(this: &'a ClassFile, pool: &'a ClassPool) -> Self {
        Self {
            this,
            pool,
            cursor: Rc::new(RefCell::new(PoolCursor::new(pool.budget()))),
            report: Rc::new(PoolReport::default()),
        }
    }

    /// A view over the same unit-scoped cursor and report.
    pub(crate) fn shared(
        this: &'a ClassFile,
        pool: &'a ClassPool,
        cursor: Rc<RefCell<PoolCursor>>,
        report: Rc<PoolReport>,
    ) -> Self {
        Self {
            this,
            pool,
            cursor,
            report,
        }
    }

    /// Diagnostics gathered for this output unit, ordered `(code, name)`.
    pub(crate) fn diagnostics(&self) -> Vec<DiagError> {
        self.report.diagnostics()
    }

    /// The unit-scoped report a hierarchy walk records into. It is the same
    /// report whose diagnostics end up on the class after the pipeline.
    pub(crate) fn report(&self) -> &PoolReport {
        &self.report
    }

    fn with_meta<T>(
        &self,
        class: &ClassRef,
        read: impl FnOnce(&ClassFile) -> Option<T>,
    ) -> Option<T> {
        if class == &self.this.this_class {
            return read(self.this);
        }
        let mut cursor = self.cursor.borrow_mut();
        match self.pool.lookup(class, &mut cursor, &self.report) {
            Lookup::Loaded(meta) => read(&meta),
            _ => None,
        }
    }

    fn enclosing_of(class: &ClassFile, target: &ClassRef) -> Option<EnclosingInfo> {
        if let Some(enclosing) = &class.enclosing {
            let name = class
                .inner_classes
                .iter()
                .find(|entry| &entry.inner == target)
                .and_then(|entry| entry.inner_name.clone());
            return Some(EnclosingInfo {
                outer: enclosing.class.clone(),
                name,
            });
        }
        class
            .inner_classes
            .iter()
            .find(|entry| &entry.inner == target)
            .and_then(|entry| {
                entry.outer.as_ref().map(|outer| EnclosingInfo {
                    outer: outer.clone(),
                    name: entry.inner_name.clone(),
                })
            })
    }
}

impl Ctx for PoolView<'_> {
    fn this_class(&self) -> &ClassRef {
        &self.this.this_class
    }

    fn source_level(&self) -> u32 {
        52
    }

    fn class_ref(&self, internal_name: &str) -> ClassRef {
        ClassRef::new(internal_name)
    }

    fn super_class(&self, class: &ClassRef) -> Option<ClassRef> {
        self.with_meta(class, |meta| meta.super_class.clone())
    }

    fn interfaces(&self, class: &ClassRef) -> Vec<ClassRef> {
        self.with_meta(class, |meta| Some(meta.interfaces.clone()))
            .unwrap_or_default()
    }

    fn class_flags(&self, class: &ClassRef) -> Option<AccessFlags> {
        if class == &self.this.this_class {
            return Some(self.this.access);
        }
        if let Some(entry) = self
            .this
            .inner_classes
            .iter()
            .find(|entry| &entry.inner == class)
        {
            return Some(entry.flags);
        }
        self.with_meta(class, |meta| Some(meta.access))
    }

    fn field(&self, owner: &ClassRef, name: &str, desc: &TypeRef) -> Option<FieldInfo> {
        self.with_meta(owner, |meta| {
            meta.field_info(name, desc).map(|field| (**field).clone())
        })
    }

    fn method(&self, owner: &ClassRef, name: &str, desc: &MethodDescriptor) -> Option<MethodInfo> {
        self.with_meta(owner, |meta| {
            meta.method_info(name, desc)
                .map(|method| (**method).clone())
        })
    }

    fn methods_named(&self, owner: &ClassRef, name: &str) -> Vec<MethodInfo> {
        self.with_meta(owner, |meta| {
            Some(
                meta.methods
                    .iter()
                    .filter(|method| &*method.name == name)
                    .map(|method| {
                        let mut info = (**method).clone();
                        info.code = None;
                        info
                    })
                    .collect(),
            )
        })
        .unwrap_or_default()
    }

    fn ctor(&self, owner: &ClassRef, desc: &MethodDescriptor) -> Option<MethodInfo> {
        self.method(owner, "<init>", desc)
    }

    fn enclosing(&self, class: &ClassRef) -> Option<EnclosingInfo> {
        self.with_meta(class, |meta| Self::enclosing_of(meta, class))
    }

    fn is_nested(&self, class: &ClassRef) -> bool {
        self.enclosing(class).is_some()
    }

    fn package_of(&self, class: &ClassRef) -> String {
        class.package().unwrap_or_default()
    }

    fn method_code(&self, owner: &ClassRef, name: &str, desc: &MethodDescriptor) -> CodeLookup {
        if owner == &self.this.this_class {
            let Some(method) = self
                .this
                .methods
                .iter()
                .find(|method| &*method.name == name && &method.desc == desc)
            else {
                return CodeLookup::Unresolved(CodeUnresolved::MethodMissing);
            };
            return match &method.code {
                Some(code) => CodeLookup::Found(Arc::new(code.clone())),
                None => CodeLookup::NoCode,
            };
        }
        let mut cursor = self.cursor.borrow_mut();
        self.pool
            .method_code(owner, name, desc, &mut cursor, &self.report)
    }
}

/// Minimal LRU: `entries` is ordered least- to most-recently used. Eviction only
/// changes re-read cost, never output (ADR 0016 §10).
struct Lru<K, V> {
    capacity: usize,
    entries: Vec<(K, V)>,
}

impl<K: PartialEq, V: Clone> Lru<K, V> {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Vec::new(),
        }
    }

    fn get(&mut self, key: &K) -> Option<V> {
        let position = self
            .entries
            .iter()
            .position(|(candidate, _)| candidate == key)?;
        let entry = self.entries.remove(position);
        let value = entry.1.clone();
        self.entries.push(entry);
        Some(value)
    }

    fn insert(&mut self, key: K, value: V) {
        if self.capacity == 0 {
            return;
        }
        if let Some(position) = self
            .entries
            .iter()
            .position(|(candidate, _)| candidate == &key)
        {
            self.entries.remove(position);
        } else if self.entries.len() >= self.capacity {
            self.entries.remove(0);
        }
        self.entries.push((key, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::Budget;
    use crate::model::{CodeLookup, CodeUnresolved};
    use crate::test_support::{class_bytes, class_bytes_with, method, RETURN_ONE};
    use std::cell::RefCell;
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

    fn source(entries: &[(&str, Vec<u8>)]) -> Rc<FakeSource> {
        let entries = entries
            .iter()
            .map(|(name, bytes)| (name.to_string(), bytes.clone()))
            .collect();
        Rc::new(FakeSource {
            entries,
            reads: RefCell::new(Vec::new()),
        })
    }

    fn read_count(source: &Rc<FakeSource>, name: &str) -> usize {
        source
            .reads
            .borrow()
            .iter()
            .filter(|read| read.as_str() == name)
            .count()
    }

    fn classpath(sources: &[Rc<FakeSource>]) -> Vec<Rc<dyn ClassSource>> {
        sources
            .iter()
            .map(|source| Rc::clone(source) as Rc<dyn ClassSource>)
            .collect()
    }

    fn locate<'a>(
        pool: &'a ClassPool,
        cursor: &'a mut PoolCursor,
        report: &'a PoolReport,
        name: &str,
    ) -> Lookup {
        pool.lookup(&ClassRef::new(name), cursor, report)
    }

    fn is_loaded(lookup: &Lookup) -> bool {
        matches!(lookup, Lookup::Loaded(_))
    }

    #[test]
    fn lookup_reports_the_four_states() {
        let sibling = class_bytes_with(
            "demo/A",
            52,
            "java/lang/Object",
            &[method("value", "()I", Some(RETURN_ONE))],
        );
        let unit = source(&[("demo/A", sibling), ("demo/Bad", b"junk".to_vec())]);
        let cp = source(&[("demo/Ext", class_bytes("demo/Ext", 52))]);
        let pool = ClassPool::new(
            Some(Rc::clone(&unit) as Rc<dyn ClassSource>),
            classpath(&[Rc::clone(&cp)]),
            Budget::default(),
        );
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();

        assert!(is_loaded(&locate(&pool, &mut cursor, &report, "demo/A")));
        assert!(matches!(
            locate(&pool, &mut cursor, &report, "demo/Missing"),
            Lookup::Absent
        ));
        assert!(matches!(
            locate(&pool, &mut cursor, &report, "demo/Bad"),
            Lookup::Failed(Failure::InvalidClassfile)
        ));
        assert!(is_loaded(&locate(&pool, &mut cursor, &report, "demo/Ext")));
        // Array names never reach a source (ADR 0016 §2).
        assert!(matches!(
            locate(&pool, &mut cursor, &report, "[Ljava/lang/String;"),
            Lookup::Absent
        ));
        assert_eq!(read_count(&unit, "[Ljava/lang/String;"), 0);
        assert!(report.is_empty(), "a failed unit entry is not pool noise");
    }

    #[test]
    fn metadata_never_carries_method_code() {
        let sibling = class_bytes_with(
            "demo/A",
            52,
            "java/lang/Object",
            &[method("value", "()I", Some(RETURN_ONE))],
        );
        let unit = source(&[("demo/A", sibling)]);
        let pool = ClassPool::new(
            Some(Rc::clone(&unit) as Rc<dyn ClassSource>),
            Vec::new(),
            Budget::default(),
        );
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();
        let Lookup::Loaded(meta) = locate(&pool, &mut cursor, &report, "demo/A") else {
            panic!("expected a loaded class");
        };
        assert!(
            meta.methods.iter().all(|method| method.code.is_none()),
            "pool entries are metadata only"
        );
    }

    #[test]
    fn load_budget_stops_new_external_classes_and_recovers_next_unit() {
        let cp = source(&[
            ("demo/A", class_bytes("demo/A", 52)),
            ("demo/B", class_bytes("demo/B", 52)),
        ]);
        let budget = Budget {
            max_external_class_loads: 1,
            ..Budget::default()
        };
        let pool = ClassPool::new(None, classpath(&[Rc::clone(&cp)]), budget);

        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();
        assert!(is_loaded(&locate(&pool, &mut cursor, &report, "demo/A")));
        assert!(matches!(
            locate(&pool, &mut cursor, &report, "demo/B"),
            Lookup::Unavailable(BudgetKind::ExternalLoads)
        ));
        assert!(
            report
                .diagnostics()
                .iter()
                .any(|diag| diag.code == DiagCode::PoolLoadExceeded),
            "budget hits are visible"
        );
        // The unit-scoped `Unavailable` cache stops the second read.
        assert!(matches!(
            locate(&pool, &mut cursor, &report, "demo/B"),
            Lookup::Unavailable(BudgetKind::ExternalLoads)
        ));
        assert_eq!(read_count(&cp, "demo/B"), 1);

        // A new output unit starts from a fresh budget.
        let mut next = PoolCursor::new(pool.budget());
        assert!(is_loaded(&locate(&pool, &mut next, &report, "demo/B")));
        assert_eq!(read_count(&cp, "demo/B"), 2);
    }

    #[test]
    fn failed_external_classes_do_not_consume_load_budget() {
        let cp = source(&[
            ("demo/Bad", b"junk".to_vec()),
            ("demo/A", class_bytes("demo/A", 52)),
        ]);
        let budget = Budget {
            max_external_class_loads: 1,
            ..Budget::default()
        };
        let pool = ClassPool::new(None, classpath(&[Rc::clone(&cp)]), budget);
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();
        assert!(matches!(
            locate(&pool, &mut cursor, &report, "demo/Bad"),
            Lookup::Failed(Failure::InvalidClassfile)
        ));
        assert!(
            is_loaded(&locate(&pool, &mut cursor, &report, "demo/A")),
            "a failed class hands its load budget back"
        );
        let codes = report
            .diagnostics()
            .iter()
            .map(|diag| diag.code)
            .collect::<Vec<_>>();
        assert_eq!(codes, [DiagCode::ExternalClassInvalid]);
    }

    #[test]
    fn negative_caches_are_run_level() {
        let unit = source(&[
            ("demo/A", class_bytes("demo/A", 52)),
            ("demo/Bad", b"junk".to_vec()),
        ]);
        let cp = source(&[("demo/Ext", class_bytes("demo/Ext", 52))]);
        let pool = ClassPool::new(
            Some(Rc::clone(&unit) as Rc<dyn ClassSource>),
            classpath(&[Rc::clone(&cp)]),
            Budget::default(),
        );
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();

        assert!(matches!(
            locate(&pool, &mut cursor, &report, "demo/Missing"),
            Lookup::Absent
        ));
        assert_eq!(read_count(&unit, "demo/Missing"), 1);
        assert_eq!(read_count(&cp, "demo/Missing"), 1);
        assert!(matches!(
            locate(&pool, &mut cursor, &report, "demo/Missing"),
            Lookup::Absent
        ));
        assert_eq!(read_count(&unit, "demo/Missing"), 1);
        assert_eq!(read_count(&cp, "demo/Missing"), 1);

        assert!(matches!(
            locate(&pool, &mut cursor, &report, "demo/Bad"),
            Lookup::Failed(Failure::InvalidClassfile)
        ));
        assert!(matches!(
            locate(&pool, &mut cursor, &report, "demo/Bad"),
            Lookup::Failed(Failure::InvalidClassfile)
        ));
        assert_eq!(read_count(&unit, "demo/Bad"), 1);
    }

    #[test]
    fn metadata_cache_is_lru_bounded() {
        let unit = source(&[
            ("demo/A", class_bytes("demo/A", 52)),
            ("demo/B", class_bytes("demo/B", 52)),
            ("demo/C", class_bytes("demo/C", 52)),
        ]);
        let budget = Budget {
            meta_cache_capacity: 2,
            ..Budget::default()
        };
        let pool = ClassPool::new(
            Some(Rc::clone(&unit) as Rc<dyn ClassSource>),
            Vec::new(),
            budget,
        );
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();
        for name in ["demo/A", "demo/B", "demo/A", "demo/C"] {
            assert!(is_loaded(&locate(&pool, &mut cursor, &report, name)));
        }
        // The `demo/A` hit moved A ahead of B, so C evicted B.
        assert_eq!(read_count(&unit, "demo/A"), 1);
        assert_eq!(read_count(&unit, "demo/B"), 1);
        assert_eq!(read_count(&unit, "demo/C"), 1);
        assert!(is_loaded(&locate(&pool, &mut cursor, &report, "demo/B")));
        assert_eq!(read_count(&unit, "demo/B"), 2, "the LRU victim is re-read");

        let uncached = ClassPool::new(
            Some(Rc::clone(&unit) as Rc<dyn ClassSource>),
            Vec::new(),
            Budget {
                meta_cache_capacity: 0,
                ..Budget::default()
            },
        );
        let mut cursor = PoolCursor::new(uncached.budget());
        let report = PoolReport::default();
        assert!(is_loaded(&locate(
            &uncached,
            &mut cursor,
            &report,
            "demo/C"
        )));
        assert!(is_loaded(&locate(
            &uncached,
            &mut cursor,
            &report,
            "demo/C"
        )));
        assert_eq!(read_count(&unit, "demo/C"), 3);
    }

    #[test]
    fn a_failed_unit_class_does_not_fall_back_to_the_classpath() {
        let unit = source(&[("demo/X", b"junk".to_vec())]);
        let cp = source(&[("demo/X", class_bytes("demo/X", 52))]);
        let pool = ClassPool::new(
            Some(Rc::clone(&unit) as Rc<dyn ClassSource>),
            classpath(&[Rc::clone(&cp)]),
            Budget::default(),
        );
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();
        assert!(matches!(
            locate(&pool, &mut cursor, &report, "demo/X"),
            Lookup::Failed(Failure::InvalidClassfile)
        ));
        assert_eq!(read_count(&cp, "demo/X"), 0);
    }

    #[test]
    fn a_failed_classpath_entry_does_not_try_the_next_one() {
        let first = source(&[("demo/X", b"junk".to_vec())]);
        let second = source(&[("demo/X", class_bytes("demo/X", 52))]);
        let pool = ClassPool::new(
            None,
            classpath(&[Rc::clone(&first), Rc::clone(&second)]),
            Budget::default(),
        );
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();
        assert!(matches!(
            locate(&pool, &mut cursor, &report, "demo/X"),
            Lookup::Failed(Failure::InvalidClassfile)
        ));
        assert_eq!(read_count(&first, "demo/X"), 1);
        assert_eq!(read_count(&second, "demo/X"), 0);
        let codes = report
            .diagnostics()
            .iter()
            .map(|diag| diag.code)
            .collect::<Vec<_>>();
        assert_eq!(codes, [DiagCode::ExternalClassInvalid]);
    }

    #[test]
    fn oversized_external_classes_fail_with_too_large() {
        let cp = source(&[("demo/Big", class_bytes("demo/Big", 52))]);
        let budget = Budget {
            max_external_class_bytes: 8,
            max_external_class_loads: 1,
            ..Budget::default()
        };
        let pool = ClassPool::new(None, classpath(&[Rc::clone(&cp)]), budget);
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();
        assert!(matches!(
            locate(&pool, &mut cursor, &report, "demo/Big"),
            Lookup::Failed(Failure::TooLarge)
        ));
        let codes = report
            .diagnostics()
            .iter()
            .map(|diag| diag.code)
            .collect::<Vec<_>>();
        assert_eq!(codes, [DiagCode::ExternalClassTooLarge]);
    }

    #[test]
    fn method_code_distinguishes_every_outcome() {
        let sibling = class_bytes_with(
            "demo/Sib",
            52,
            "java/lang/Object",
            &[
                method("value", "()I", Some(RETURN_ONE)),
                method("abstractValue", "()I", None),
            ],
        );
        let unit = source(&[("demo/Sib", sibling)]);
        let pool = ClassPool::new(
            Some(Rc::clone(&unit) as Rc<dyn ClassSource>),
            Vec::new(),
            Budget::default(),
        );
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();
        let owner = ClassRef::new("demo/Sib");
        let value = MethodDescriptor::parse("()I").unwrap_or_else(|_| panic!("descriptor"));

        let CodeLookup::Found(code) =
            pool.method_code(&owner, "value", &value, &mut cursor, &report)
        else {
            panic!("expected a body");
        };
        assert_eq!(code.code_len, 2);
        // The second query is answered from the code cache.
        let reads_after_found = read_count(&unit, "demo/Sib");
        assert!(matches!(
            pool.method_code(&owner, "value", &value, &mut cursor, &report),
            CodeLookup::Found(_)
        ));
        assert_eq!(read_count(&unit, "demo/Sib"), reads_after_found);

        assert!(matches!(
            pool.method_code(&owner, "abstractValue", &value, &mut cursor, &report),
            CodeLookup::NoCode
        ));
        assert!(matches!(
            pool.method_code(&owner, "missing", &value, &mut cursor, &report),
            CodeLookup::Unresolved(CodeUnresolved::MethodMissing)
        ));
        assert!(matches!(
            pool.method_code(
                &ClassRef::new("demo/Nope"),
                "value",
                &value,
                &mut cursor,
                &report
            ),
            CodeLookup::Unresolved(CodeUnresolved::ClassAbsent)
        ));

        let starved = ClassPool::new(
            Some(Rc::clone(&unit) as Rc<dyn ClassSource>),
            Vec::new(),
            Budget {
                max_sibling_code_fetches: 0,
                ..Budget::default()
            },
        );
        let mut starved_cursor = PoolCursor::new(starved.budget());
        let starved_report = PoolReport::default();
        assert!(matches!(
            starved.method_code(
                &owner,
                "value",
                &value,
                &mut starved_cursor,
                &starved_report
            ),
            CodeLookup::Unresolved(CodeUnresolved::Budget(BudgetKind::SiblingCodeFetches))
        ));
        assert!(starved_report
            .diagnostics()
            .iter()
            .any(|diag| diag.code == DiagCode::PoolCodeFetchExceeded));
    }

    #[test]
    fn pool_reports_are_deduplicated_and_sorted_by_code_and_name() {
        let first = source(&[("demo/Z", b"junk".to_vec()), ("demo/A", b"junk".to_vec())]);
        let pool = ClassPool::new(None, classpath(&[Rc::clone(&first)]), Budget::default());
        let mut cursor = PoolCursor::new(pool.budget());
        let report = PoolReport::default();
        for name in ["demo/Z", "demo/A", "demo/Z"] {
            assert!(matches!(
                locate(&pool, &mut cursor, &report, name),
                Lookup::Failed(_)
            ));
        }
        let names = report
            .diagnostics()
            .iter()
            .map(|diag| diag.render_subject().unwrap_or("").to_string())
            .collect::<Vec<_>>();
        assert_eq!(names, ["demo/A", "demo/Z"], "sorted by code then name");
    }

    #[test]
    fn view_answers_this_from_the_classfile_and_siblings_from_the_pool() {
        let this = class_bytes_with(
            "demo/A",
            52,
            "demo/Base",
            &[method("m", "()I", Some(RETURN_ONE))],
        );
        let class = crate::classfile::parse(&this).unwrap_or_else(|_| panic!("this parse"));
        let base = class_bytes_with(
            "demo/Base",
            52,
            "java/lang/Object",
            &[method("value", "()I", Some(RETURN_ONE))],
        );
        let cp = source(&[("demo/Base", base)]);
        let pool = ClassPool::new(None, classpath(&[Rc::clone(&cp)]), Budget::default());
        let view = PoolView::new(&class, &pool);
        let this_class = ClassRef::new("demo/A");
        let base_class = ClassRef::new("demo/Base");
        let value = MethodDescriptor::parse("()I").unwrap_or_else(|_| panic!("descriptor"));

        assert_eq!(view.this_class(), &this_class);
        assert_eq!(view.super_class(&this_class), Some(base_class.clone()));
        assert_eq!(
            view.super_class(&base_class),
            Some(ClassRef::new("java/lang/Object"))
        );
        assert!(view.class_flags(&base_class).is_some());
        assert!(view.method(&base_class, "value", &value).is_some());
        assert!(
            view.method(&base_class, "value", &value)
                .map(|method| method.code.is_none())
                .unwrap_or(false),
            "sibling metadata never carries code"
        );
        assert!(matches!(
            view.method_code(&base_class, "value", &value),
            CodeLookup::Found(_)
        ));
        assert!(matches!(
            view.method_code(&this_class, "m", &value),
            CodeLookup::Found(_)
        ));
        assert_eq!(view.package_of(&this_class), "demo");
        assert_eq!(view.source_level(), 52);
        assert!(view.diagnostics().is_empty());

        let own = view.methods_named(&this_class, "m");
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].desc, value);
        assert!(
            own[0].code.is_none(),
            "methods_named strips code for this too"
        );
        let sibling = view.methods_named(&base_class, "value");
        assert_eq!(sibling.len(), 1);
        assert_eq!(sibling[0].name.as_ref(), "value");
        assert!(sibling[0].code.is_none());
        assert!(view
            .methods_named(&ClassRef::new("demo/Absent"), "value")
            .is_empty());

        let this_only = <crate::model::ClassFile as Ctx>::methods_named(&class, &this_class, "m");
        assert_eq!(this_only.len(), 1);
        assert!(this_only[0].code.is_none());
        assert!(
            <crate::model::ClassFile as Ctx>::methods_named(&class, &base_class, "value")
                .is_empty()
        );
    }
}
