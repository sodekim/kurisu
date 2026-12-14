//! M3 gate: merge-point evidence and the type hierarchy (ADR 0023 §10).
//!
//! The observable surfaces are the emitted source and the recompile gate:
//! redundant class→class casts disappear only when the hierarchy proves the
//! subtype, the common supertype stays `Object` when no printable candidate
//! exists, and the same input without `-cp` keeps the v0.1 casts.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use kurisu::{decompile, decompile_unit, decompile_with, Artifact, Options};

mod support;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn work_dir(name: &str) -> PathBuf {
    let dir = root().join("target/types-tests").join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("cannot create work dir: {error}"));
    dir
}

fn source_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|error| panic!("read {}: {error}", dir.display()))
    {
        let entry = entry.unwrap_or_else(|error| panic!("entry: {error}"));
        let path = entry.path();
        if path.is_dir() {
            source_files(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("java") {
            out.push(path);
        }
    }
}

fn compile(src: &Path, classes: &Path) {
    let javac = support::javac8();
    support::verify_jdk8(&javac);
    fs::create_dir_all(classes).expect("classes dir");
    let mut files = Vec::new();
    source_files(src, &mut files);
    files.sort();
    let output = Command::new(&javac)
        .args(["-J-Duser.language=en", "-encoding", "UTF-8", "-g", "-d"])
        .arg(classes)
        .args(&files)
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        output.status.success(),
        "fixture must compile:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn types_merge_classes(name: &str) -> PathBuf {
    let work = work_dir(name);
    let classes = work.join("classes");
    compile(
        &root().join("tests/fixtures/units/TypesMerge/src"),
        &classes,
    );
    classes
}

fn source_of(output: kurisu::Output) -> String {
    match output.artifact {
        Artifact::Source { text, .. } => text,
        other => panic!("unexpected artifact: {other:?}"),
    }
}

fn unit_source(input: &Path, out: &Path, classpath: &[PathBuf], model: &str) -> String {
    let options = Options {
        out: Some(out.to_path_buf()),
        classpath: classpath.to_vec(),
        ..Options::default()
    };
    let batch = decompile_unit(input, &options)
        .unwrap_or_else(|error| panic!("decompile_unit failed: {}", error.render_line("unit")));
    assert_eq!(batch.exit_code(), 0, "{model}: {}", batch.summary);
    fs::read_to_string(out.join("demo/TypesMerge.java"))
        .unwrap_or_else(|error| panic!("read emitted source: {error}"))
}

#[test]
fn the_unit_sees_the_hierarchy_and_drops_redundant_casts() {
    let classes = types_merge_classes("unit");
    let out = work_dir("unit-out");
    let text = unit_source(&classes, &out, &[], "unit");

    // Base/Derived in both branch orders: the merge point is `Base`, and
    // `Derived <: Base` is provable inside the unit.
    assert!(!text.contains("(demo.Base)"), "no Base cast:\n{text}");
    // Three-level chain: `Leaf <: Mid <: Top`.
    assert!(!text.contains("(demo.Top)"), "no Top cast:\n{text}");
    assert!(
        text.contains("return !b ? derived : base;")
            && text.contains("return !b ? base : derived;"),
        "both Base/Derived orders stay cast-free:\n{text}"
    );
    // Arrays do not covary: the String[] arm still gets the array cast, but
    // the merge type is Object[], never the narrower arm.
    assert_eq!(
        text.matches("(Object[]) strings").count(),
        2,
        "both array orders keep exactly the array cast:\n{text}"
    );
    assert!(
        !text.contains("(String[]) objects"),
        "never narrow the Object[] arm:\n{text}"
    );
    // Mixed reference arms with an Object merge point stay cast-free.
    assert!(
        text.contains("return !b ? Integer.valueOf(1) : \"s\";"),
        "mixed String/Integer arms:\n{text}"
    );
    // A cross-package package-private ancestor is not printable, so the
    // common supertype stays `Object` and no type reference leaks into the
    // source.
    assert!(
        text.contains("return !b ? other : a;") && !text.contains("PackageBase"),
        "package-private candidates are filtered:\n{text}"
    );
}

#[test]
fn the_same_input_without_a_classpath_keeps_the_v01_casts() {
    let classes = types_merge_classes("single");
    let work = work_dir("single-out");
    // One class only, no `-cp`: the hierarchy cannot see Base/Top/Leaf.
    let unit = work.join("unit");
    fs::create_dir_all(unit.join("demo")).expect("unit dir");
    fs::copy(
        classes.join("demo/TypesMerge.class"),
        unit.join("demo/TypesMerge.class"),
    )
    .expect("copy root class");

    let without = unit_source(&unit, &work.join("out-none"), &[], "none");
    assert!(
        without.contains("(demo.Base) derived"),
        "without -cp the Derived arm needs its v0.1 cast:\n{without}"
    );
    assert!(
        without.contains("(demo.Top) leaf"),
        "without -cp the Leaf arm needs its v0.1 cast:\n{without}"
    );

    // The very same input with `-cp` proves the chain and drops the casts.
    let with = unit_source(
        &unit,
        &work.join("out-cp"),
        std::slice::from_ref(&classes),
        "cp",
    );
    assert!(
        !with.contains("(demo.Base)") && !with.contains("(demo.Top)"),
        "with -cp the chain is provable:\n{with}"
    );
}

#[test]
fn a_single_class_keeps_the_v01_bytes_for_equal_arm_ternaries() {
    // `ShortCircuitTernary.label` is the regression fixture: both arms are
    // `String`, so ADR 0023 §2 rule 1 keeps the v0.1 bytes.
    let work = work_dir("short-circuit");
    let classes = work.join("classes");
    compile(
        &root().join("tests/fixtures/java/ShortCircuitTernary"),
        &classes,
    );
    let bytes = fs::read(classes.join("demo/ShortCircuitTernary.class")).expect("class bytes");
    let actual = source_of(decompile_with(&bytes, &Options::default()).expect("single class"));
    let expected = fs::read_to_string(
        root().join("tests/golden/ShortCircuitTernary/ShortCircuitTernary.java"),
    )
    .expect("golden");
    assert_eq!(actual, expected, "equal-arm ternaries stay byte-identical");
}

#[test]
fn decompile_with_and_decompile_agree_on_the_single_class() {
    // Sanity: the batch face of the same bytes (no `-cp`) keeps the casts too.
    let classes = types_merge_classes("agree");
    let bytes = fs::read(classes.join("demo/TypesMerge.class")).expect("class bytes");
    let direct = source_of(decompile(&bytes).expect("decompile"));
    let with = source_of(decompile_with(&bytes, &Options::default()).expect("decompile_with"));
    assert_eq!(direct, with);
    assert!(direct.contains("(demo.Base) derived"));
}
