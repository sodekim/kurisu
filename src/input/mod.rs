//! Input units: which classes to decompile, in which order, and what was
//! skipped (spec §5.1, ADR 0014).
//!
//! The unit answers three questions and nothing else: the candidate list in
//! internal-name byte order, the bytes for an owned name, and the entries the
//! structure filter refused. Output roots are chosen later, by the batch layer.

pub(crate) mod sniff;
pub(crate) mod source;

use std::collections::BTreeMap;
use std::fs;
use std::io::BufReader;
use std::path::Path;
use std::rc::Rc;

use zip::ZipArchive;

pub(crate) use sniff::InputKind;
pub(crate) use source::{ClassSource, ClasspathSource, SourceResult, UnitBytes, UnitSource};

use crate::classfile;
use crate::diag::{DiagCode, DiagError, Stage};
use crate::model::{ClassRef, Failure};

use self::sniff::invalid;

/// Why a `.class` entry is (or is not) attempted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CandidateState {
    /// A Java 8 class the pool can resolve by internal name.
    Ready,
    /// Readable, but `major != 52`: a candidate that fails per class.
    UnsupportedVersion,
    /// A `.class` entry whose header could not be read or parsed.
    BrokenHeader,
    /// A later entry claiming an internal name that is already taken.
    Duplicate,
}

/// A diagnostic attached to one input entry. The subject is the class internal
/// name when one is known, otherwise the entry location.
#[derive(Clone, Debug)]
pub(crate) struct InputDiag {
    pub code: DiagCode,
    pub subject: String,
    pub message: String,
}

impl InputDiag {
    pub(crate) fn render(&self) -> String {
        DiagError::new(Stage::Input, self.code, self.message.clone()).render_line(&self.subject)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Candidate {
    /// Unit-relative location: `p/A.class` for a jar entry or a normalized
    /// relative path for a directory.
    pub location: String,
    /// Internal name from `this_class`; `None` when the header is unusable.
    pub class: Option<ClassRef>,
    pub state: CandidateState,
    /// Entry-scoped diagnostics in emission order (`MisplacedClass`, then
    /// `UnsupportedVersion`).
    pub diags: Vec<InputDiag>,
}

/// One input unit: candidates plus the bytes they came from.
pub(crate) struct InputUnit {
    #[allow(dead_code)] // host-shell rules read this in M1
    kind: InputKind,
    candidates: Vec<Candidate>,
    index: BTreeMap<ClassRef, String>,
    unit_diags: Vec<InputDiag>,
    skipped: Vec<String>,
    #[allow(dead_code)] // reported through the unit-level diagnostic; read by tests
    multi_release_ignored: bool,
    /// Bytes read while enumerating the unit, keyed by location. The batch
    /// driver takes them instead of re-reading the entry (follow-up from M0);
    /// taking also drops them, so peak memory is the unit payload once.
    entry_bytes: BTreeMap<String, Rc<Vec<u8>>>,
    bytes: Rc<UnitBytes>,
}

impl InputUnit {
    /// Build the unit for one positional argument. `kind` comes from
    /// [`sniff::detect`]; unit-level failures (unreadable directory, corrupt
    /// jar, empty unit) are `Err` and stop before any per-class work.
    pub(crate) fn build(path: &Path, kind: InputKind) -> Result<Self, DiagError> {
        match kind {
            InputKind::Dir => Self::build_dir(path),
            InputKind::Jar => Self::build_jar(path),
            InputKind::ClassFile => Self::build_classfile(path),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn kind(&self) -> InputKind {
        self.kind
    }

    pub(crate) fn candidates(&self) -> &[Candidate] {
        &self.candidates
    }

    /// Unit-scoped diagnostics, in emission order: multi-release notice, then
    /// skipped-entry notices, then duplicate-entry conflicts.
    pub(crate) fn unit_diagnostics(&self) -> &[InputDiag] {
        &self.unit_diags
    }

    /// `skipped` count for the batch summary (ADR 0017 §3): `module-info`,
    /// `package-info` and dropped duplicate entries. Multi-release entries are
    /// not counted here.
    pub(crate) fn skipped_entries(&self) -> usize {
        self.skipped.len()
    }

    /// True when the unit contains `META-INF/versions/**` entries.
    #[allow(dead_code)] // asserted by the unit tests
    pub(crate) fn multi_release_ignored(&self) -> bool {
        self.multi_release_ignored
    }

    pub(crate) fn source(&self) -> UnitSource {
        UnitSource::new(Rc::clone(&self.bytes), Rc::new(self.index.clone()))
    }

    /// Bytes of one enumerated entry, as read during enumeration. `None` when
    /// the entry could not be read then, or after the batch driver consumed
    /// (and freed) them.
    pub(crate) fn take_entry_bytes(&mut self, location: &str) -> Option<Rc<Vec<u8>>> {
        self.entry_bytes.remove(location)
    }

    /// The same bytes without consuming them; root selection reads headers of
    /// every candidate before the driver takes them (spec §3.4).
    pub(crate) fn candidate_bytes(&self, location: &str) -> Option<Rc<Vec<u8>>> {
        self.entry_bytes.get(location).cloned()
    }

    /// Test-only: how often the container handle was read (enumeration counts
    /// its own reads, a driver re-read would add more).
    #[cfg(test)]
    pub(crate) fn container_reads(&self) -> usize {
        self.bytes.reads()
    }

    fn build_dir(path: &Path) -> Result<Self, DiagError> {
        let locations = collect_dir(path)?;
        let bytes = Rc::new(UnitBytes::open_dir(path));
        let mut raw = Vec::with_capacity(locations.len());
        for location in locations {
            raw.push((location.clone(), read_unit_entry(&bytes, &location)));
        }
        assemble(InputKind::Dir, raw, bytes)
    }

    fn build_jar(path: &Path) -> Result<Self, DiagError> {
        let file = fs::File::open(path)
            .map_err(|error| invalid(format!("cannot read {}: {error}", path.display())))?;
        let mut archive = ZipArchive::new(BufReader::new(file)).map_err(|error| {
            invalid(format!("{} is not a readable jar: {error}", path.display()))
        })?;
        let mut locations = Vec::new();
        for name in archive.file_names() {
            // An entry name that cannot be decoded cannot be addressed by
            // `by_name` either; skip it instead of inventing a spelling.
            let Ok(name) = name else { continue };
            if !name.ends_with(".class") {
                continue;
            }
            locations.push(name.into_owned());
        }
        // Entry name byte order, never the physical order (ADR 0014 §3).
        locations.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
        let mut raw = Vec::with_capacity(locations.len());
        for location in locations {
            let read = match archive.by_name(&location) {
                Ok(mut entry) => {
                    let mut bytes = Vec::new();
                    match std::io::Read::read_to_end(&mut entry, &mut bytes) {
                        Ok(_) => SourceResult::Hit(bytes),
                        Err(_) => SourceResult::Error(Failure::Io),
                    }
                }
                Err(zip::result::ZipError::FileNotFound) => SourceResult::Miss,
                Err(_) => SourceResult::Error(Failure::Io),
            };
            raw.push((location, read));
        }
        let bytes = Rc::new(UnitBytes::open_zip(archive));
        assemble(InputKind::Jar, raw, bytes)
    }

    fn build_classfile(path: &Path) -> Result<Self, DiagError> {
        let bytes = fs::read(path)
            .map_err(|error| invalid(format!("cannot read {}: {error}", path.display())))?;
        let location = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "input.class".to_string());
        let slot = Rc::new(UnitBytes::open_memory(location.clone(), bytes.clone()));
        assemble(
            InputKind::ClassFile,
            vec![(location, SourceResult::Hit(bytes))],
            slot,
        )
    }
}

fn read_unit_entry(bytes: &Rc<UnitBytes>, location: &str) -> SourceResult {
    bytes.read(location)
}

/// Recursively collect `.class` files under `root` in normalized relative path
/// byte order. Symlinks are not followed and nested jars are not descended.
fn collect_dir(root: &Path) -> Result<Vec<String>, DiagError> {
    let mut found = Vec::new();
    let mut stack = vec![std::path::PathBuf::new()];
    while let Some(relative) = stack.pop() {
        let directory = root.join(&relative);
        let entries = fs::read_dir(&directory)
            .map_err(|error| invalid(format!("cannot read {}: {error}", directory.display())))?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                invalid(format!("cannot read {}: {error}", directory.display()))
            })?;
            let file_type = entry.file_type().map_err(|error| {
                invalid(format!("cannot read {}: {error}", directory.display()))
            })?;
            if file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let child = relative.join(&name);
            if file_type.is_dir() {
                stack.push(child);
            } else if file_type.is_file() && name.ends_with(".class") {
                found.push(normalize_location(&child));
            }
        }
    }
    found.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    Ok(found)
}

fn normalize_location(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn is_multi_release(location: &str) -> bool {
    location.starts_with("META-INF/versions/")
}

fn is_skipped_name(location: &str) -> bool {
    let name = location.rsplit('/').next().unwrap_or(location);
    name == "module-info.class" || name == "package-info.class"
}

/// Turn raw entries into candidates: read headers, sort by internal name, then
/// resolve same-name conflicts in favour of the entry sorted first.
fn assemble(
    kind: InputKind,
    raw: Vec<(String, SourceResult)>,
    bytes: Rc<UnitBytes>,
) -> Result<InputUnit, DiagError> {
    let mut unit_diags = Vec::new();
    let mut skipped = Vec::new();
    let mut multi_release_ignored = false;
    let mut entry_bytes = BTreeMap::new();
    let mut candidates = Vec::new();
    for (location, read) in raw {
        if is_multi_release(&location) {
            multi_release_ignored = true;
            continue;
        }
        if is_skipped_name(&location) {
            let code = DiagCode::UnsupportedEntry;
            unit_diags.push(InputDiag {
                code,
                subject: location.clone(),
                message: format!("{location} is skipped by name"),
            });
            skipped.push(location);
            continue;
        }
        match read {
            SourceResult::Hit(raw) => {
                let raw = Rc::new(raw);
                match classfile::header(&raw) {
                    Ok(header) => {
                        let mut diags = Vec::new();
                        let mut state = CandidateState::Ready;
                        if header.major != 52 {
                            state = CandidateState::UnsupportedVersion;
                            diags.push(InputDiag {
                                code: DiagCode::UnsupportedVersion,
                                subject: header.this_class.as_str().to_string(),
                                message: format!(
                                    "{location} has major {}, expected 52",
                                    header.major
                                ),
                            });
                        } else if kind != InputKind::ClassFile {
                            let expected = format!("{}.class", header.this_class.as_str());
                            if expected != location {
                                diags.push(InputDiag {
                                    code: DiagCode::MisplacedClass,
                                    subject: header.this_class.as_str().to_string(),
                                    message: format!(
                                        "entry {location} declares {}, writing it as {}",
                                        header.this_class.as_str(),
                                        expected
                                    ),
                                });
                            }
                        }
                        candidates.push(Candidate {
                            location: location.clone(),
                            class: Some(header.this_class),
                            state,
                            diags,
                        });
                    }
                    Err(error) => candidates.push(Candidate {
                        location: location.clone(),
                        class: None,
                        state: CandidateState::BrokenHeader,
                        diags: vec![InputDiag {
                            code: DiagCode::InvalidClassfile,
                            subject: location.clone(),
                            message: error.message,
                        }],
                    }),
                }
                entry_bytes.insert(location, raw);
            }
            SourceResult::Error(failure) => candidates.push(Candidate {
                location: location.clone(),
                class: None,
                state: CandidateState::BrokenHeader,
                diags: vec![InputDiag {
                    code: DiagCode::EntryUnreadable,
                    subject: location.clone(),
                    message: format!("{location} could not be read ({})", failure_name(failure)),
                }],
            }),
            SourceResult::Miss => candidates.push(Candidate {
                location: location.clone(),
                class: None,
                state: CandidateState::BrokenHeader,
                diags: vec![InputDiag {
                    code: DiagCode::EntryUnreadable,
                    subject: location.clone(),
                    message: format!("{location} disappeared after enumeration"),
                }],
            }),
        }
    }

    // Internal-name byte order; ties broken by location bytes.
    candidates.sort_by(|left, right| {
        let left_key = (
            left.class.as_ref().map(ClassRef::as_str).unwrap_or(""),
            &left.location,
        );
        let right_key = (
            right.class.as_ref().map(ClassRef::as_str).unwrap_or(""),
            &right.location,
        );
        left_key.cmp(&right_key)
    });

    let mut kept: BTreeMap<ClassRef, String> = BTreeMap::new();
    let mut duplicate_diags = Vec::new();
    for candidate in &mut candidates {
        let Some(class) = candidate.class.clone() else {
            continue;
        };
        match kept.get(&class) {
            Some(first) => {
                candidate.state = CandidateState::Duplicate;
                duplicate_diags.push(InputDiag {
                    code: DiagCode::DuplicateClass,
                    subject: class.as_str().to_string(),
                    message: format!(
                        "{} and {} both declare {}; keeping the first",
                        first,
                        candidate.location,
                        class.as_str()
                    ),
                });
                skipped.push(candidate.location.clone());
            }
            None => {
                kept.insert(class.clone(), candidate.location.clone());
            }
        }
    }
    unit_diags.extend(duplicate_diags);

    if multi_release_ignored {
        // One unit-level notice for the whole `META-INF/versions/**` tree.
        unit_diags.insert(
            0,
            InputDiag {
                code: DiagCode::UnsupportedMultiRelease,
                subject: "META-INF/versions".to_string(),
                message: "multi-release entries are ignored entirely".to_string(),
            },
        );
    }

    let index = candidates
        .iter()
        .filter(|candidate| candidate.state == CandidateState::Ready)
        .filter_map(|candidate| {
            let class = candidate.class.clone()?;
            Some((class, candidate.location.clone()))
        })
        .collect::<BTreeMap<_, _>>();

    if candidates.is_empty() {
        // The unit-level abort is one line, so the entry diagnostics that were
        // already collected (module-info/package-info/multi-release) would be
        // lost; name the skipped entries in the message instead (ADR 0017 §4).
        let mut message = String::from("input contains no Java 8 classes");
        if !skipped.is_empty() {
            message.push_str(&format!(
                " ({} skipped: {})",
                skipped.len(),
                skipped.join(", ")
            ));
        }
        return Err(invalid(&message));
    }

    Ok(InputUnit {
        kind,
        candidates,
        index,
        unit_diags,
        skipped,
        multi_release_ignored,
        entry_bytes,
        bytes,
    })
}

fn failure_name(failure: Failure) -> &'static str {
    match failure {
        Failure::InvalidClassfile => "invalid classfile",
        Failure::TooLarge => "too large",
        Failure::Io => "io error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classfile;
    use crate::test_support::{class_bytes, scratch, write_zip};
    use std::fs;
    use std::path::Path;

    fn write_class(root: &Path, location: &str, internal: &str) {
        let path = root.join(location);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|error| panic!("mkdir: {error}"));
        }
        fs::write(&path, class_bytes(internal, 52))
            .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
    }

    fn build_dir(root: &Path) -> InputUnit {
        InputUnit::build(root, InputKind::Dir)
            .unwrap_or_else(|error| panic!("dir unit: {}", error.message))
    }

    fn build_jar(path: &Path) -> InputUnit {
        InputUnit::build(path, InputKind::Jar)
            .unwrap_or_else(|error| panic!("jar unit: {}", error.message))
    }

    fn names(unit: &InputUnit) -> Vec<String> {
        unit.candidates()
            .iter()
            .map(|candidate| {
                candidate
                    .class
                    .as_ref()
                    .map(|class| class.as_str().to_string())
                    .unwrap_or_default()
            })
            .collect()
    }

    #[test]
    fn header_reads_identity_and_version_without_a_full_parse() {
        let header = classfile::header(&class_bytes("demo/Outer$Inner", 52))
            .unwrap_or_else(|error| panic!("header: {}", error.message));
        assert_eq!(header.major, 52);
        assert_eq!(header.this_class.as_str(), "demo/Outer$Inner");

        let older = classfile::header(&class_bytes("demo/Old", 51));
        assert_eq!(
            older.map(|header| header.major).unwrap_or(52),
            51,
            "the version gate must read major"
        );

        assert!(classfile::header(b"not a class").is_err());
        let mut truncated = class_bytes("demo/A", 52);
        truncated.truncate(11);
        assert!(classfile::header(&truncated).is_err());
    }

    #[test]
    fn candidates_sort_by_internal_name_and_reports_misplaced_paths() {
        let dir = scratch("input/sort-misplaced");
        write_class(&dir, "demo/Two.class", "demo/Two");
        write_class(&dir, "demo/One.class", "demo/One");
        write_class(&dir, "m/Moved.class", "demo/Three");
        let unit = build_dir(&dir);
        assert_eq!(names(&unit), ["demo/One", "demo/Three", "demo/Two"]);

        let moved = &unit.candidates()[1];
        assert_eq!(moved.state, CandidateState::Ready);
        assert_eq!(moved.diags.len(), 1);
        assert_eq!(moved.diags[0].code, DiagCode::MisplacedClass);
        assert_eq!(moved.diags[0].subject, "demo/Three");
        assert!(unit.candidates()[0].diags.is_empty());
    }

    #[test]
    fn duplicate_entries_keep_the_first_and_report_the_conflict() {
        let dir = scratch("input/duplicate");
        write_class(&dir, "a/X.class", "demo/X");
        write_class(&dir, "b/X.class", "demo/X");
        let unit = build_dir(&dir);
        assert_eq!(names(&unit), ["demo/X", "demo/X"]);
        assert_eq!(unit.candidates()[0].state, CandidateState::Ready);
        assert_eq!(unit.candidates()[0].location, "a/X.class");
        assert_eq!(unit.candidates()[1].state, CandidateState::Duplicate);
        assert_eq!(unit.candidates()[1].location, "b/X.class");

        let duplicates = unit
            .unit_diagnostics()
            .iter()
            .filter(|diag| diag.code == DiagCode::DuplicateClass)
            .collect::<Vec<_>>();
        assert_eq!(duplicates.len(), 1);
        assert_eq!(duplicates[0].subject, "demo/X");
        assert!(duplicates[0].message.contains("a/X.class"));
        assert!(duplicates[0].message.contains("b/X.class"));
        assert_eq!(unit.skipped_entries(), 1);

        // The dropped entry never enters the source index.
        let source = unit.source();
        assert!(matches!(
            source.bytes(&ClassRef::new("demo/X")),
            SourceResult::Hit(_)
        ));
    }

    #[test]
    fn skip_set_ignores_multi_release_module_and_package_info() {
        let dir = scratch("input/skip-set");
        write_class(&dir, "module-info.class", "module-info");
        write_class(&dir, "p/package-info.class", "p/package-info");
        write_class(&dir, "META-INF/versions/9/p/A.class", "p/A");
        write_class(&dir, "p/A.class", "p/A");
        let unit = build_dir(&dir);
        assert_eq!(names(&unit), ["p/A"]);
        assert!(unit.multi_release_ignored());
        assert_eq!(unit.skipped_entries(), 2);
        assert_eq!(
            unit.unit_diagnostics()
                .iter()
                .map(|diag| diag.code)
                .collect::<Vec<_>>(),
            [
                DiagCode::UnsupportedMultiRelease,
                DiagCode::UnsupportedEntry,
                DiagCode::UnsupportedEntry
            ]
        );
        assert_eq!(unit.unit_diagnostics()[1].subject, "module-info.class");
        assert_eq!(unit.unit_diagnostics()[2].subject, "p/package-info.class");
    }

    #[test]
    fn empty_unit_is_an_input_error() {
        let dir = scratch("input/empty");
        fs::write(
            dir.join("module-info.class"),
            class_bytes("module-info", 52),
        )
        .unwrap_or_else(|error| panic!("write: {error}"));
        let error = InputUnit::build(&dir, InputKind::Dir)
            .err()
            .unwrap_or_else(|| panic!("an empty unit must fail"));
        assert_eq!(error.code, DiagCode::InvalidClassfile);
        assert_eq!(error.stage, Stage::Input);
        // The entry diagnostics of the abort are one line: the skipped entries
        // must still be named, or a user cannot tell an empty directory from a
        // directory that only held `module-info.class` (ADR 0017 §4).
        assert!(
            error.message.contains("module-info.class"),
            "the abort message names the skipped entries: {}",
            error.message
        );

        let empty = scratch("input/empty-dir");
        assert!(InputUnit::build(&empty, InputKind::Dir).is_err());
    }

    #[test]
    fn version_mismatch_is_still_a_candidate_but_is_not_indexed() {
        let dir = scratch("input/version");
        let path = dir.join("Old.class");
        fs::write(&path, class_bytes("demo/Old", 53))
            .unwrap_or_else(|error| panic!("write: {error}"));
        let unit = build_dir(&dir);
        assert_eq!(names(&unit), ["demo/Old"]);
        assert_eq!(
            unit.candidates()[0].state,
            CandidateState::UnsupportedVersion
        );
        assert_eq!(
            unit.candidates()[0].diags[0].code,
            DiagCode::UnsupportedVersion
        );
        // Not owned: `-cp` may still resolve the name (ADR 0016 §3).
        assert!(matches!(
            unit.source().bytes(&ClassRef::new("demo/Old")),
            SourceResult::Miss
        ));
    }

    #[test]
    fn broken_entry_is_still_a_candidate() {
        let dir = scratch("input/broken");
        fs::create_dir_all(dir.join("p")).unwrap_or_else(|error| panic!("mkdir: {error}"));
        fs::write(dir.join("p/Bad.class"), b"not a classfile")
            .unwrap_or_else(|error| panic!("write: {error}"));
        let unit = build_dir(&dir);
        assert_eq!(unit.candidates().len(), 1);
        assert_eq!(unit.candidates()[0].state, CandidateState::BrokenHeader);
        assert_eq!(
            unit.candidates()[0].diags[0].code,
            DiagCode::InvalidClassfile
        );
    }

    #[test]
    fn jar_candidates_follow_entry_names_not_physical_order() {
        let dir = scratch("input/jar-order");
        let path = dir.join("unit.jar");
        let b = class_bytes("demo/B", 52);
        let a = class_bytes("demo/A", 52);
        write_zip(&path, &[("demo/B.class", &b), ("demo/A.class", &a)]);
        let unit = build_jar(&path);
        assert_eq!(names(&unit), ["demo/A", "demo/B"]);
        assert_eq!(unit.kind(), InputKind::Jar);
    }

    #[test]
    fn jar_skip_set_matches_the_directory_rules() {
        let dir = scratch("input/jar-skip");
        let path = dir.join("unit.jar");
        let a = class_bytes("p/A", 52);
        let info = class_bytes("p/package-info", 52);
        let versioned = class_bytes("p/A", 52);
        write_zip(
            &path,
            &[
                ("p/A.class", &a),
                ("p/package-info.class", &info),
                ("META-INF/versions/9/p/A.class", &versioned),
            ],
        );
        let unit = build_jar(&path);
        assert_eq!(names(&unit), ["p/A"]);
        assert_eq!(
            unit.unit_diagnostics()
                .iter()
                .map(|diag| diag.code)
                .collect::<Vec<_>>(),
            [
                DiagCode::UnsupportedMultiRelease,
                DiagCode::UnsupportedEntry
            ]
        );
    }

    #[test]
    fn unit_source_serves_owned_names_only() {
        let dir = scratch("input/source");
        write_class(&dir, "p/A.class", "p/A");
        let unit = build_dir(&dir);
        let source = unit.source();
        assert!(matches!(
            source.bytes(&ClassRef::new("p/A")),
            SourceResult::Hit(_)
        ));
        assert!(matches!(
            source.bytes(&ClassRef::new("p/Nope")),
            SourceResult::Miss
        ));
    }

    #[test]
    fn classpath_entries_must_be_a_directory_or_jar() {
        let dir = scratch("input/classpath");
        let jar = dir.join("deps.jar");
        let a = class_bytes("p/A", 52);
        write_zip(&jar, &[("p/A.class", &a)]);
        let single = dir.join("A.class");
        fs::write(&single, &a).unwrap_or_else(|error| panic!("write: {error}"));
        let garbage = dir.join("garbage.jar");
        fs::write(&garbage, b"not a zip").unwrap_or_else(|error| panic!("write: {error}"));

        assert!(
            ClasspathSource::open(&dir).is_ok(),
            "a directory is an entry"
        );
        assert!(ClasspathSource::open(&jar).is_ok(), "a jar is an entry");
        for invalid in [&single, &garbage, &dir.join("missing.jar")] {
            let error = ClasspathSource::open(invalid)
                .err()
                .unwrap_or_else(|| panic!("{} must be rejected", invalid.display()));
            assert_eq!(error.code, DiagCode::InvalidClassfile);
            assert_eq!(error.stage, Stage::Input);
        }
    }

    #[test]
    fn classpath_source_looks_names_up_lazily() {
        let dir = scratch("input/classpath-dir");
        write_class(&dir, "p/A.class", "p/A");
        let source =
            ClasspathSource::open(&dir).unwrap_or_else(|error| panic!("open: {}", error.message));
        assert!(matches!(
            source.bytes(&ClassRef::new("p/A")),
            SourceResult::Hit(_)
        ));
        assert!(matches!(
            source.bytes(&ClassRef::new("p/B")),
            SourceResult::Miss
        ));
    }

    #[test]
    fn classfile_unit_has_one_candidate_and_no_misplaced_check() {
        let dir = scratch("input/classfile");
        let path = dir.join("Whatever.class");
        fs::write(&path, class_bytes("p/A", 52)).unwrap_or_else(|error| panic!("write: {error}"));
        let unit = InputUnit::build(&path, InputKind::ClassFile)
            .unwrap_or_else(|error| panic!("classfile unit: {}", error.message));
        assert_eq!(names(&unit), ["p/A"]);
        assert!(
            unit.candidates()[0].diags.is_empty(),
            "a single classfile is its own identity"
        );
        assert!(matches!(
            unit.source().bytes(&ClassRef::new("p/A")),
            SourceResult::Hit(_)
        ));
    }

    #[test]
    fn candidates_reuse_the_bytes_read_at_enumeration() {
        let dir = scratch("input/reuse-dir");
        write_class(&dir, "p/A.class", "p/A");
        let original = fs::read(dir.join("p/A.class")).expect("read class");
        let mut unit = build_dir(&dir);
        let reads = unit.container_reads();
        assert_eq!(reads, 1, "enumeration reads each entry once");

        // Changing the entry behind the unit must not change its answer: the
        // driver gets the bytes enumeration already read (M0 follow-up).
        fs::write(dir.join("p/A.class"), b"changed on disk").expect("rewrite class");
        let bytes = unit
            .take_entry_bytes("p/A.class")
            .expect("enumerated bytes");
        assert_eq!(&*bytes, &original);
        assert_eq!(unit.container_reads(), reads, "no second read");
        assert!(
            unit.take_entry_bytes("p/A.class").is_none(),
            "an entry is handed out once, then freed"
        );
    }

    #[test]
    fn jar_candidate_bytes_do_not_go_through_the_container() {
        let dir = scratch("input/reuse-jar");
        let path = dir.join("unit.jar");
        write_zip(&path, &[("p/A.class", &class_bytes("p/A", 52))]);
        let mut unit = build_jar(&path);
        assert_eq!(
            unit.container_reads(),
            0,
            "the jar is read while enumerating"
        );
        let bytes = unit
            .take_entry_bytes("p/A.class")
            .expect("enumerated bytes");
        assert_eq!(&*bytes, &class_bytes("p/A", 52));
        assert_eq!(unit.container_reads(), 0, "taking is not a read");
        let _ = unit.source().bytes(&ClassRef::new("p/A"));
        assert_eq!(
            unit.container_reads(),
            1,
            "only the pool's lazy lookup reads again"
        );
    }

    #[test]
    fn a_garbage_jar_is_an_input_error() {
        let dir = scratch("input/garbage-jar");
        let path = dir.join("unit.jar");
        fs::write(&path, b"not a zip at all").unwrap_or_else(|error| panic!("write: {error}"));
        let error = InputUnit::build(&path, InputKind::Jar)
            .err()
            .unwrap_or_else(|| panic!("a garbage jar must fail"));
        assert_eq!(error.code, DiagCode::InvalidClassfile);
    }
}
