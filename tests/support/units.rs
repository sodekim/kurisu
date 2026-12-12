//! Unit fixtures: materialization, packaging and tree walking, shared by the
//! T1 unit golden harness (ADR 0024) and the T0 cross-classfile matrix
//! (ADR 0027).
//!
//! A **unit fixture** lives in `tests/fixtures/units/<Unit>/`:
//!
//! - `src/**/*.java` — compiled into the input unit;
//! - `lib/**/*.java` — compiled into a `-cp` entry (only when present);
//! - `unit.toml` — declares only what deviates from the defaults:
//!   `variants` (`["dir", "jar", "jar-reverse"]`), `classpath` (`["lib"]`) and
//!   `extra_entries` (empty; non-class noise such as `META-INF/MANIFEST.MF`).
//!
//! The fixture only describes the container, never the expectation: the golden
//! tree is the only expected set (ADR 0024 §6). Everything is compiled and
//! packed under a caller-provided work directory; no `.class` or `.jar` is
//! checked in. A missing JDK 8 is a failure, never a skip (spec §9.6).

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde::Deserialize;

use super::{javac8, verify_jdk8};

/// Default `classpath` entries, relative to the fixture directory. An absent
/// directory is not an error: it simply contributes no `-cp` entry.
pub const DEFAULT_CLASSPATH: &[&str] = &["lib"];

/// Default `variants`, in the order the harness exercises them.
pub const DEFAULT_VARIANTS: [Variant; 3] = [Variant::Dir, Variant::Jar, Variant::JarReverse];

/// The three input forms one unit fixture is materialized as (ADR 0024 §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Variant {
    /// `InputKind::Dir`: the compiled classes directory itself.
    Dir,
    /// A jar whose entries follow internal-name byte order.
    Jar,
    /// The same jar with its entries reversed, to prove that the physical
    /// entry order never reaches the output.
    JarReverse,
}

impl Variant {
    pub fn as_str(self) -> &'static str {
        match self {
            Variant::Dir => "dir",
            Variant::Jar => "jar",
            Variant::JarReverse => "jar-reverse",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "dir" => Some(Variant::Dir),
            "jar" => Some(Variant::Jar),
            "jar-reverse" => Some(Variant::JarReverse),
            _ => None,
        }
    }
}

/// `unit.toml`: only the fields a fixture may deviate on (ADR 0024 §6).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct UnitToml {
    /// Input forms to exercise; default [`DEFAULT_VARIANTS`].
    variants: Option<Vec<String>>,
    /// `-cp` entries relative to the fixture; default [`DEFAULT_CLASSPATH`].
    classpath: Option<Vec<String>>,
    /// Non-class entries copied into the unit (dir and every jar), so a
    /// fixture can prove they never change the output.
    #[serde(default)]
    extra_entries: Vec<String>,
}

/// One `[unit.mutate]` block: the deterministic edits a **unit case** applies to
/// its materialized container (ADR 0027 §4). The fixture never describes them,
/// and every pathological sample is derived from the javac 8 output — no
/// `.class` is checked in.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mutation {
    /// Drop entries by unit-relative path (`p/A.class`).
    #[serde(default)]
    pub omit: Vec<String>,
    /// Materialize a container with no entry at all (the empty unit).
    #[serde(default)]
    pub omit_all: bool,
    /// Copy an entry, so two entries claim the same `this_class`.
    #[serde(default)]
    pub duplicate: Vec<EntryMove>,
    /// Rename an entry without touching its bytes (misplaced, multi-release,
    /// renamed to `module-info`/`package-info`).
    #[serde(default)]
    pub relocate: Vec<EntryMove>,
    /// Rewrite the major version at classfile offset 6..8.
    #[serde(default)]
    pub patch_major: Vec<PatchMajor>,
    /// Cut a fixed number of bytes off an entry's tail.
    #[serde(default)]
    pub truncate: Vec<Truncate>,
    /// `via = "jar"` only: break the archive's central directory.
    #[serde(default)]
    pub corrupt_zip: bool,
}

impl Mutation {
    pub fn is_empty(&self) -> bool {
        self.omit.is_empty()
            && !self.omit_all
            && self.duplicate.is_empty()
            && self.relocate.is_empty()
            && self.patch_major.is_empty()
            && self.truncate.is_empty()
            && !self.corrupt_zip
    }
}

/// `duplicate` / `relocate`: one entry path to another.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryMove {
    pub from: String,
    pub to: String,
}

/// `patch_major`: one entry and the major version it claims.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchMajor {
    pub entry: String,
    pub major: u16,
}

/// `truncate`: one entry and how many bytes to drop from its tail.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Truncate {
    pub entry: String,
    pub bytes: usize,
}

/// One materialized unit fixture.
pub struct Unit {
    pub name: String,
    /// `tests/fixtures/units/<Unit>`.
    pub fixture: PathBuf,
    /// The per-run scratch directory (`target/.../<Unit>`).
    pub work: PathBuf,
    /// The compiled `src` tree; also the `dir` variant.
    pub classes: PathBuf,
    /// Compiled `-cp` entries in declared order.
    pub classpath: Vec<PathBuf>,
    /// The input path of each declared variant, in declaration order.
    pub variants: Vec<(Variant, PathBuf)>,
    /// Non-class entries copied into `classes` (and thus every jar).
    pub extra_entries: Vec<String>,
    /// The compiled `src` tree *before* a unit case's mutations (ADR 0027 §4).
    /// The behaviour baseline always comes from javac's own output: a relocated
    /// entry is the same class, only its path lies, and the JVM cannot load it
    /// by name from a container whose entry paths are wrong.
    pub pristine: Option<PathBuf>,
}

impl Unit {
    /// The input path of one variant.
    pub fn input(&self, variant: Variant) -> &Path {
        &self
            .variants
            .iter()
            .find(|(candidate, _)| *candidate == variant)
            .unwrap_or_else(|| {
                panic!(
                    "{}: variant {} is not materialized",
                    self.name,
                    variant.as_str()
                )
            })
            .1
    }

    /// Every declared variant with its input path.
    pub fn inputs(&self) -> impl Iterator<Item = (Variant, &Path)> {
        self.variants
            .iter()
            .map(|(variant, path)| (*variant, path.as_path()))
    }
}

/// `tests/fixtures/units/<Unit>`.
pub fn fixture_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/units")
        .join(name)
}

/// Materialize one fixture into a fresh `work` directory.
///
/// `work` is wiped first, then filled with `classes/`, one `cp/<index>/` per
/// compiled classpath directory and one jar per jar variant. Everything is
/// derived from the fixture, so two runs of the same input are identical.
pub fn materialize(name: &str, work: &Path) -> Unit {
    let fixture = fixture_dir(name);
    assert!(
        fixture.is_dir(),
        "{}: missing unit fixture {}",
        name,
        fixture.display()
    );
    let config = read_unit_toml(name, &fixture);
    let variants = resolve_variants(name, &config);
    let (classpath_entries, explicit) = match &config.classpath {
        Some(entries) => (entries.clone(), true),
        None => (
            DEFAULT_CLASSPATH
                .iter()
                .map(|entry| entry.to_string())
                .collect(),
            false,
        ),
    };

    reset_dir(work);
    let classes = work.join("classes");
    fs::create_dir_all(&classes)
        .unwrap_or_else(|error| panic!("{}: cannot create {}: {error}", name, classes.display()));

    let classpath = build_classpath(name, &fixture, work, &classpath_entries, explicit);
    let sources = source_files(&fixture.join("src"));
    assert!(
        !sources.is_empty(),
        "{}: {} holds no Java sources",
        name,
        fixture.join("src").display()
    );
    javac(name, &sources, &classes, &classpath);

    for entry in &config.extra_entries {
        copy_extra_entry(name, &fixture, &classes, entry);
    }

    let mut inputs = Vec::with_capacity(variants.len());
    for variant in variants {
        let path = match variant {
            Variant::Dir => classes.clone(),
            Variant::Jar => pack_jar(name, &classes, work, "unit.jar", false),
            Variant::JarReverse => pack_jar(name, &classes, work, "unit-reverse.jar", true),
        };
        inputs.push((variant, path));
    }

    Unit {
        name: name.to_string(),
        fixture,
        work: work.to_path_buf(),
        classes,
        classpath,
        variants: inputs,
        extra_entries: config.extra_entries,
        pristine: None,
    }
}

/// Materialize one fixture and apply a unit case's mutations to the container of
/// `variant` (ADR 0027 §4). The order is fixed: `omit`/`omit_all` → `duplicate`
/// → `relocate` → `patch_major` → `truncate` → `corrupt_zip`.
///
/// The edits are applied to the compiled `classes` tree first and, for a jar
/// variant, the jar is packed from the edited tree and then corrupted if asked:
/// a jar is only ever a container of javac's bytes.
pub fn materialize_mutated(name: &str, work: &Path, variant: Variant, mutation: &Mutation) -> Unit {
    let unit = materialize(name, work);
    if mutation.is_empty() {
        return unit;
    }
    let mut unit = unit;
    let pristine = work.join("pristine");
    let _ = fs::remove_dir_all(&pristine);
    copy_tree(&unit.classes, &pristine);
    unit.pristine = Some(pristine);
    let target = unit.input(variant).to_path_buf();
    assert!(
        !(mutation.omit_all && !mutation.omit.is_empty()),
        "{name}: omit_all already leaves no entry to omit"
    );
    edit_tree(name, &unit.classes, mutation);
    match variant {
        Variant::Dir => assert!(
            !mutation.corrupt_zip,
            "{name}: corrupt_zip needs via = \"jar\""
        ),
        Variant::Jar | Variant::JarReverse => {
            let reverse = variant == Variant::JarReverse;
            assert!(
                !mutation.corrupt_zip || !mutation.omit_all,
                "{name}: a corrupt jar still needs a central directory"
            );
            pack_tree(name, &unit.classes, &target, reverse, false);
            if mutation.corrupt_zip {
                corrupt_zip(name, &target);
            }
        }
    }
    unit
}

fn entry_path(name: &str, classes: &Path, entry: &str) -> PathBuf {
    let path = classes.join(entry);
    assert!(
        path.is_file(),
        "{name}: entry {entry} must exist in the unit"
    );
    path
}

/// The dir-level half of [`materialize_mutated`], in the fixed order.
fn edit_tree(name: &str, classes: &Path, mutation: &Mutation) {
    if mutation.omit_all {
        let _ = fs::remove_dir_all(classes);
        fs::create_dir_all(classes).unwrap_or_else(|error| {
            panic!("{name}: cannot recreate {}: {error}", classes.display())
        });
    }
    for entry in &mutation.omit {
        let path = entry_path(name, classes, entry);
        fs::remove_file(&path)
            .unwrap_or_else(|error| panic!("{name}: cannot remove {}: {error}", path.display()));
    }
    for move_ in &mutation.duplicate {
        let source = entry_path(name, classes, &move_.from);
        let destination = classes.join(&move_.to);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|error| {
                panic!("{name}: cannot create {}: {error}", parent.display())
            });
        }
        fs::copy(&source, &destination).unwrap_or_else(|error| {
            panic!(
                "{name}: cannot copy {} to {}: {error}",
                source.display(),
                destination.display()
            )
        });
    }
    for move_ in &mutation.relocate {
        let source = entry_path(name, classes, &move_.from);
        let destination = classes.join(&move_.to);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|error| {
                panic!("{name}: cannot create {}: {error}", parent.display())
            });
        }
        fs::rename(&source, &destination).unwrap_or_else(|error| {
            panic!(
                "{name}: cannot move {} to {}: {error}",
                source.display(),
                destination.display()
            )
        });
    }
    for patch in &mutation.patch_major {
        let path = entry_path(name, classes, &patch.entry);
        let mut bytes = fs::read(&path)
            .unwrap_or_else(|error| panic!("{name}: cannot read {}: {error}", path.display()));
        assert_eq!(
            &bytes[..4],
            [0xCA, 0xFE, 0xBA, 0xBE],
            "{name}: {} is not a class file",
            path.display()
        );
        bytes[6..8].copy_from_slice(&patch.major.to_be_bytes());
        fs::write(&path, bytes)
            .unwrap_or_else(|error| panic!("{name}: cannot write {}: {error}", path.display()));
    }
    for truncate in &mutation.truncate {
        let path = entry_path(name, classes, &truncate.entry);
        let bytes = fs::read(&path)
            .unwrap_or_else(|error| panic!("{name}: cannot read {}: {error}", path.display()));
        assert!(
            bytes.len() > truncate.bytes,
            "{name}: {truncate:?} cuts more bytes than the entry holds",
        );
        let keep = bytes.len() - truncate.bytes;
        fs::write(&path, &bytes[..keep])
            .unwrap_or_else(|error| panic!("{name}: cannot write {}: {error}", path.display()));
    }
}

/// Break the central directory while keeping the trailing EOCD: the sniffer still
/// classifies the file as a jar, and the archive reader has to report the damage
/// as the unit-level failure (ADR 0014 §2, ADR 0027 §4).
fn corrupt_zip(name: &str, path: &Path) {
    let mut bytes = fs::read(path)
        .unwrap_or_else(|error| panic!("{name}: cannot read {}: {error}", path.display()));
    let eocd = bytes
        .windows(4)
        .rposition(|window| window == b"PK\x05\x06")
        .unwrap_or_else(|| panic!("{name}: {} has no EOCD record", path.display()));
    assert!(
        eocd + 22 <= bytes.len(),
        "{name}: {} has a truncated EOCD record",
        path.display()
    );
    let central = u32::from_le_bytes(
        bytes[eocd + 16..eocd + 20]
            .try_into()
            .expect("central directory offset"),
    ) as usize;
    assert!(
        central + 4 <= bytes.len() && &bytes[central..central + 4] == b"PK\x01\x02",
        "{name}: {} has no central directory to damage",
        path.display()
    );
    bytes[central..central + 4].copy_from_slice(b"XXXX");
    fs::write(path, bytes)
        .unwrap_or_else(|error| panic!("{name}: cannot write {}: {error}", path.display()));
}

fn resolve_variants(name: &str, config: &UnitToml) -> Vec<Variant> {
    let declared = match &config.variants {
        Some(declared) => declared,
        None => return DEFAULT_VARIANTS.to_vec(),
    };
    let mut variants = Vec::with_capacity(declared.len());
    for text in declared {
        let variant = Variant::parse(text)
            .unwrap_or_else(|| panic!("{name}: unknown variant {text:?}: dir|jar|jar-reverse"));
        assert!(
            !variants.contains(&variant),
            "{name}: variant {} declared twice",
            variant.as_str()
        );
        variants.push(variant);
    }
    assert!(!variants.is_empty(), "{name}: variants must not be empty");
    variants
}

fn read_unit_toml(name: &str, fixture: &Path) -> UnitToml {
    let path = fixture.join("unit.toml");
    if !path.is_file() {
        return UnitToml::default();
    }
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: cannot read {}: {error}", name, path.display()));
    toml::from_str(&text)
        .unwrap_or_else(|error| panic!("{}: invalid {}: {error}", name, path.display()))
}

/// Compile each declared `-cp` directory. An explicit entry must exist; a
/// default entry may be absent (that is how "no `-cp` at all" is spelled).
fn build_classpath(
    name: &str,
    fixture: &Path,
    work: &Path,
    entries: &[String],
    explicit: bool,
) -> Vec<PathBuf> {
    let mut classpath = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let path = fixture.join(entry);
        if path.is_dir() {
            let sources = source_files(&path);
            if sources.is_empty() {
                continue;
            }
            let destination = work.join("cp").join(index.to_string());
            fs::create_dir_all(&destination).unwrap_or_else(|error| {
                panic!("{}: cannot create {}: {error}", name, destination.display())
            });
            javac(name, &sources, &destination, &[]);
            classpath.push(destination);
        } else if path.is_file() {
            let known = path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    extension.eq_ignore_ascii_case("jar") || extension.eq_ignore_ascii_case("zip")
                });
            assert!(
                known,
                "{}: classpath entry {} must be a directory or a jar",
                name,
                path.display()
            );
            classpath.push(path);
        } else {
            assert!(
                !explicit,
                "{}: declared classpath entry {} does not exist",
                name,
                path.display()
            );
        }
    }
    classpath
}

fn copy_extra_entry(name: &str, fixture: &Path, classes: &Path, entry: &str) {
    let source = fixture.join(entry);
    assert!(
        source.is_file(),
        "{name}: extra entry {} must be a file in the fixture",
        source.display()
    );
    assert!(
        !entry.ends_with(".class"),
        "{name}: extra entry {entry} must not be a class file"
    );
    let target = classes.join(entry);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .unwrap_or_else(|error| panic!("{name}: cannot create {}: {error}", parent.display()));
    }
    fs::copy(&source, &target)
        .unwrap_or_else(|error| panic!("{name}: cannot copy {}: {error}", source.display()));
}

/// Recursively collect `*.java` files under `root`, sorted by path bytes so the
/// javac argument list is deterministic.
pub fn source_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_sources(root, &mut files);
    files.sort_by(|left, right| {
        left.as_os_str()
            .as_encoded_bytes()
            .cmp(right.as_os_str().as_encoded_bytes())
    });
    files
}

fn collect_sources(current: &Path, files: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(current) {
        Ok(entries) => entries,
        Err(error) => panic!("cannot read {}: {error}", current.display()),
    };
    for entry in entries {
        let entry = entry.unwrap_or_else(|error| panic!("entry: {error}"));
        let path = entry.path();
        if path.is_dir() {
            collect_sources(&path, files);
        } else if path.extension().and_then(|extension| extension.to_str()) == Some("java") {
            files.push(path);
        }
    }
}

/// Compile `sources` with JDK 8 into `destination`, with `-cp classpath`.
pub fn javac(name: &str, sources: &[PathBuf], destination: &Path, classpath: &[PathBuf]) {
    let javac = javac8();
    verify_jdk8(&javac);
    fs::create_dir_all(destination)
        .unwrap_or_else(|error| panic!("{name}: cannot create {}: {error}", destination.display()));
    let mut command = Command::new(&javac);
    command.args([
        "-J-Duser.language=en",
        "-encoding",
        "UTF-8",
        "-g",
        "-source",
        "8",
        "-target",
        "8",
        "-d",
    ]);
    command.arg(destination);
    if !classpath.is_empty() {
        command.arg("-cp").arg(
            std::env::join_paths(classpath)
                .unwrap_or_else(|error| panic!("{name}: invalid classpath: {error}")),
        );
    }
    for source in sources {
        command.arg(source);
    }
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{name}: cannot run {}: {error}", javac.display()));
    assert!(
        output.status.success(),
        "{name}: javac failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// All files under `root` as `relative `/` path -> raw bytes`, sorted by path.
pub fn read_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut tree = BTreeMap::new();
    if !root.is_dir() {
        return tree;
    }
    walk_files(root, root, &mut tree);
    tree
}

fn walk_files(root: &Path, current: &Path, tree: &mut BTreeMap<String, Vec<u8>>) {
    let entries = match fs::read_dir(current) {
        Ok(entries) => entries,
        Err(error) => panic!("cannot read {}: {error}", current.display()),
    };
    for entry in entries {
        let entry = entry.unwrap_or_else(|error| panic!("entry: {error}"));
        let path = entry.path();
        if path.is_dir() {
            walk_files(root, &path, tree);
        } else {
            let relative = relative_path(root, &path);
            let bytes = fs::read(&path)
                .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
            tree.insert(relative, bytes);
        }
    }
}

/// The `/` separated path of `path` under `root`.
pub fn relative_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or_else(|_| panic!("{} is not under {}", path.display(), root.display()))
        .to_string_lossy()
        .replace('\\', "/")
}

/// Sorted relative file paths under `root` — the shape a golden holds.
pub fn relative_files(root: &Path) -> Vec<String> {
    read_tree(root).into_keys().collect()
}

/// Assert that `actual` and `expected` hold exactly the same files with exactly
/// the same bytes. Both directions are checked, so an extra and a missing file
/// are distinct failures.
pub fn assert_same_tree(actual: &Path, expected: &Path, what: &str) {
    let actual_tree = read_tree(actual);
    let expected_tree = read_tree(expected);
    let actual_paths: Vec<&String> = actual_tree.keys().collect();
    let expected_paths: Vec<&String> = expected_tree.keys().collect();
    assert_eq!(
        actual_paths,
        expected_paths,
        "{what}: file sets differ\nactual root: {}\nexpected root: {}",
        actual.display(),
        expected.display()
    );
    for (relative, expected_bytes) in &expected_tree {
        assert_eq!(
            &actual_tree[relative],
            expected_bytes,
            "{what}: {relative} differs from {}",
            expected.join(relative).display()
        );
    }
}

/// Assert the output contract for one source file: UTF-8 without BOM, LF line
/// endings and exactly one trailing LF (spec §1.3).
pub fn assert_source_encoding(relative: &str, bytes: &[u8]) {
    assert!(
        !bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
        "{relative}: must not start with a UTF-8 BOM"
    );
    let text = std::str::from_utf8(bytes)
        .unwrap_or_else(|error| panic!("{relative}: not valid UTF-8: {error}"));
    assert!(
        !text.contains('\r'),
        "{relative}: line endings must be LF, not CRLF/CR"
    );
    assert!(
        text.ends_with('\n') && !text.ends_with("\n\n"),
        "{relative}: must end with exactly one LF"
    );
}

/// The class-level attribute names of a parsed classfile, plus the value of
/// `SourceFile` when present.
///
/// The post-assertions of ADR 0019 §4/§5 are about **attributes**, not about
/// bytes: a `Utf8` entry that happens to spell `EnclosingMethod` (a string
/// constant, a method name) must not be mistaken for the attribute, and a
/// standalone class whose `SourceFile` names another file must be caught even
/// though the bytes contain its own name somewhere.
#[derive(Debug, Default)]
pub struct ClassHeader {
    pub attributes: Vec<String>,
    pub source_file: Option<String>,
    pub this_class: Option<String>,
}

/// Parse a classfile just far enough to read its class attributes.
pub fn class_header(bytes: &[u8]) -> ClassHeader {
    let mut reader = Reader { bytes, pos: 0 };
    assert_eq!(reader.u4(), 0xCAFE_BABE, "classfile magic");
    let _minor = reader.u2();
    let major = reader.u2();
    assert_eq!(major, 52, "the fixture compiles to Java 8");
    let count = reader.u2() as usize;
    let mut utf8: Vec<Option<String>> = vec![None; count];
    let mut class_names: Vec<Option<u16>> = vec![None; count];
    let mut index = 1;
    while index < count {
        let tag = reader.u1();
        match tag {
            1 => {
                let length = reader.u2() as usize;
                let text = std::str::from_utf8(reader.take(length))
                    .unwrap_or_else(|error| panic!("constant pool Utf8: {error}"));
                utf8[index] = Some(text.to_string());
            }
            7 => class_names[index] = Some(reader.u2()),
            8 | 16 | 19 | 20 => {
                let _ = reader.u2();
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => {
                let _ = reader.u4();
            }
            5 | 6 => {
                let _ = reader.u8();
                index += 1; // Long/Double take two constant-pool slots.
            }
            15 => {
                let _ = reader.u1();
                let _ = reader.u2();
            }
            other => panic!("unknown constant-pool tag {other}"),
        }
        index += 1;
    }
    let name = |index: u16| -> String {
        utf8.get(index as usize)
            .and_then(Option::as_ref)
            .cloned()
            .unwrap_or_else(|| panic!("constant-pool index {index} is not a Utf8"))
    };
    let _access = reader.u2();
    let this_class = class_names
        .get(reader.u2() as usize)
        .and_then(|index| *index)
        .map(name);
    let _super = reader.u2();
    let interfaces = reader.u2();
    reader.take(interfaces as usize * 2);
    for _ in 0..2 {
        let members = reader.u2();
        for _ in 0..members {
            reader.take(6);
            let attributes = reader.u2();
            for _ in 0..attributes {
                let _ = reader.u2();
                let length = reader.u4() as usize;
                reader.take(length);
            }
        }
    }
    let mut header = ClassHeader {
        this_class,
        ..ClassHeader::default()
    };
    let attributes = reader.u2();
    for _ in 0..attributes {
        let attribute = name(reader.u2());
        let length = reader.u4() as usize;
        let body = reader.take(length);
        if attribute == "SourceFile" {
            let index = u16::from_be_bytes([body[0], body[1]]);
            header.source_file = Some(name(index));
        }
        header.attributes.push(attribute);
    }
    header
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn u1(&mut self) -> u8 {
        let value = self.bytes[self.pos];
        self.pos += 1;
        value
    }

    fn u2(&mut self) -> u16 {
        u16::from_be_bytes([self.u1(), self.u1()])
    }

    fn u4(&mut self) -> u32 {
        u32::from_be_bytes([self.u1(), self.u1(), self.u1(), self.u1()])
    }

    fn u8(&mut self) -> u64 {
        u64::from_be_bytes([
            self.u1(),
            self.u1(),
            self.u1(),
            self.u1(),
            self.u1(),
            self.u1(),
            self.u1(),
            self.u1(),
        ])
    }

    fn take(&mut self, length: usize) -> &'a [u8] {
        let start = self.pos;
        self.pos += length;
        &self.bytes[start..self.pos]
    }
}

/// Copy every file of `source` under `target`, preserving relative paths.
pub fn copy_tree(source: &Path, target: &Path) {
    for (relative, bytes) in read_tree(source) {
        let path = target.join(&relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .unwrap_or_else(|error| panic!("cannot create {}: {error}", parent.display()));
        }
        fs::write(&path, bytes)
            .unwrap_or_else(|error| panic!("cannot write {}: {error}", path.display()));
    }
}

/// The `kurisu` binary under test.
pub fn kurisu() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_kurisu"))
}

/// Run the CLI with the given arguments.
pub fn run_cli(args: &[&std::ffi::OsStr]) -> Output {
    let binary = kurisu();
    Command::new(&binary)
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("cannot run {}: {error}", binary.display()))
}

/// Pack the files of `classes` into a jar with a fixed timestamp.
///
/// Entries are sorted by their `/` separated path bytes (which equal the
/// internal-name bytes for class entries), or reversed with
/// `reverse = true`; the jar's physical order is therefore a declaration, not
/// a filesystem artifact. Stored (uncompressed) entries keep the writer small
/// and need no extra dependency.
pub fn pack_jar(
    name: &str,
    classes: &Path,
    work: &Path,
    file_name: &str,
    reverse: bool,
) -> PathBuf {
    let path = work.join(file_name);
    pack_tree(name, classes, &path, reverse, true);
    path
}

/// Pack `classes` into `path`. `require_nonempty` is what a fixture wants (an
/// empty jar would hide a broken fixture); a mutation may legitimately leave the
/// container empty, and then it is still written as a valid empty archive.
fn pack_tree(name: &str, classes: &Path, path: &Path, reverse: bool, require_nonempty: bool) {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for (relative, bytes) in read_tree(classes) {
        entries.push((relative, bytes));
    }
    assert!(
        !require_nonempty || !entries.is_empty(),
        "{name}: no entry to pack into {}",
        path.display()
    );
    if reverse {
        entries.reverse();
    }
    write_zip(path, &entries)
        .unwrap_or_else(|error| panic!("{name}: cannot write {}: {error}", path.display()));
}

fn write_zip(path: &Path, entries: &[(String, Vec<u8>)]) -> std::io::Result<()> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    for (name, data) in entries {
        let crc = crc32(data);
        let size = u32::try_from(data.len()).expect("entry size fits in u32");
        let offset = u32::try_from(out.len()).expect("archive offset fits in u32");
        let name_length = u16::try_from(name.len()).expect("entry name fits in u16");

        push_u32(&mut out, 0x0403_4b50);
        push_u16(&mut out, 20);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0x0021);
        push_u32(&mut out, crc);
        push_u32(&mut out, size);
        push_u32(&mut out, size);
        push_u16(&mut out, name_length);
        push_u16(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        push_u32(&mut central, 0x0201_4b50);
        push_u16(&mut central, 20);
        push_u16(&mut central, 20);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0x0021);
        push_u32(&mut central, crc);
        push_u32(&mut central, size);
        push_u32(&mut central, size);
        push_u16(&mut central, name_length);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u32(&mut central, 0);
        push_u32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let central_offset = u32::try_from(out.len()).expect("central directory offset fits in u32");
    let central_size = u32::try_from(central.len()).expect("central directory size fits in u32");
    let count = u16::try_from(entries.len()).expect("entry count fits in u16");
    out.extend_from_slice(&central);
    push_u32(&mut out, 0x0605_4b50);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, count);
    push_u16(&mut out, count);
    push_u32(&mut out, central_size);
    push_u32(&mut out, central_offset);
    push_u16(&mut out, 0);
    fs::write(path, out)
}

fn push_u16(buffer: &mut Vec<u8>, value: u16) {
    buffer.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(buffer: &mut Vec<u8>, value: u32) {
    buffer.extend_from_slice(&value.to_le_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                0xEDB8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    crc ^ 0xFFFF_FFFF
}

fn reset_dir(path: &Path) {
    let _ = fs::remove_dir_all(path);
    fs::create_dir_all(path)
        .unwrap_or_else(|error| panic!("cannot create {}: {error}", path.display()));
}

/// One `body ` section of a class dump, with the classfile method-table index
/// it belongs to (ADR 0024 §3).
#[derive(Clone, Debug)]
pub struct BodySection {
    /// Index in the class's own method table; overloads are told apart by it.
    pub index: usize,
    /// `method_file_stem` of the method name (`<init>` -> `init`).
    pub method: String,
    /// Section text, normalized to exactly one trailing LF.
    pub text: String,
}

/// Split one candidate's `Options.dump = Body` artifact into its per-method
/// sections, in method-table order.
///
/// The dump text is a projection of the same IR the `.java` comes from; the
/// harness only slices it by the documented `body ` prefix. Every section is
/// matched to the `Report` method it came from, and every method that produced
/// a body section must be represented (a silent loss is a broken lock).
pub fn body_sections(candidate: &kurisu::CandidateReport) -> Vec<BodySection> {
    let Some(kurisu::Artifact::Dump { text, .. }) = candidate.dump.as_ref() else {
        return Vec::new();
    };
    let Some(report) = candidate.report.as_ref() else {
        return Vec::new();
    };
    let mut sections = Vec::new();
    let mut cursor = 0usize;
    for raw in split_sections(text, "body") {
        let name = section_method_name(&raw).unwrap_or_else(|| {
            panic!(
                "{}: body dump section without a `body <name> (` header",
                candidate.class
            )
        });
        let mut found = None;
        for (index, method) in report.methods.iter().enumerate().skip(cursor) {
            // A placeholder and a code-less method never produce a body
            // section; everything else is in method-table order.
            if &*method.name == name && method.stub.is_none() && method.stats.is_some() {
                found = Some(index);
                break;
            }
        }
        let index = found.unwrap_or_else(|| {
            panic!(
                "{}: no body-producing method matches dump section {name:?}",
                candidate.class
            )
        });
        cursor = index + 1;
        sections.push(BodySection {
            index,
            method: method_file_stem(name),
            text: raw,
        });
    }
    let expected = report
        .methods
        .iter()
        .filter(|method| method.stub.is_none() && method.stats.is_some())
        .count();
    assert_eq!(
        sections.len(),
        expected,
        "{}: {} dump sections for {expected} body-producing methods",
        candidate.class,
        sections.len()
    );
    sections
}

/// Split a dump text into sections whose first line starts with `<kind> `.
///
/// Text before the first section (there is none for a body dump) is ignored;
/// an empty dump produces no section at all.
pub fn split_sections(text: &str, kind: &str) -> Vec<String> {
    let prefix = format!("{kind} ");
    let mut sections = Vec::new();
    let mut current: Option<String> = None;
    for line in text.split_inclusive('\n') {
        if line.starts_with(&prefix) {
            if let Some(done) = current.take() {
                sections.push(normalize_section(&done));
            }
            current = Some(line.to_string());
        } else if let Some(buffer) = current.as_mut() {
            buffer.push_str(line);
        }
    }
    if let Some(done) = current {
        sections.push(normalize_section(&done));
    }
    sections
}

fn normalize_section(raw: &str) -> String {
    let mut text = raw.trim_end_matches('\n').to_string();
    text.push('\n');
    text
}

fn section_method_name(section: &str) -> Option<&str> {
    let rest = section.strip_prefix("body ")?;
    let end = rest.find(" (")?;
    Some(&rest[..end])
}

/// v0.1's method-file stem: `<init>` becomes `init`, `<clinit>` becomes
/// `clinit`, everything else is unchanged.
pub fn method_file_stem(name: &str) -> String {
    name.trim_matches(|ch| ch == '<' || ch == '>').to_string()
}
