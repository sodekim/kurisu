//! E/S/D fallback assertions (spec §9.3).
//!
//! E (labeled escape) is not a fallback; D (bounded copy) and S (dispatcher)
//! are counted. The sources are ordinary javac 8 output, so the fixtures also
//! run through T0.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use kurisu::{decompile, Artifact, FallbackLevel};

mod support;

fn compile(name: &str, source: &str) -> (PathBuf, Vec<u8>) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = root.join("target/fallback-levels").join(name);
    let _ = fs::remove_dir_all(&work);
    let classes = work.join("classes");
    fs::create_dir_all(&classes).unwrap_or_else(|error| panic!("cannot create work dir: {error}"));
    let source_path = root.join("tests/fixtures/java").join(name).join(source);
    let javac = support::javac8();
    support::verify_jdk8(&javac);
    let output = Command::new(&javac)
        .args(["-encoding", "UTF-8", "-g", "-d"])
        .arg(&classes)
        .arg(&source_path)
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        output.status.success(),
        "{name}: javac failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let class_file = classes.join("demo").join(format!("{name}.class"));
    let bytes = fs::read(&class_file).unwrap_or_else(|error| panic!("cannot read class: {error}"));
    (class_file, bytes)
}

#[test]
fn labeled_escape_is_not_a_fallback() {
    let (_class, bytes) = compile("NestedLabeled", "NestedLabeled.java");
    let output = decompile(&bytes).expect("labeled escape is a normal output");
    assert_eq!(
        output.report.totals.fallback_none,
        output.report.totals.methods
    );
    assert_eq!(output.report.totals.fallback_duplication, 0);
    assert_eq!(output.report.totals.fallback_dispatcher, 0);
    assert!(
        output
            .report
            .methods
            .iter()
            .filter_map(|method| method.stats.as_ref())
            .any(|stats| stats.escape_edges > 0),
        "NestedLabeled must exercise an E escape edge"
    );
}

#[test]
fn bounded_copy_fixture_reports_duplication() {
    let (_class, bytes) = compile("FallbackDuplication", "FallbackDuplication.java");
    let output = decompile(&bytes).expect("bounded copy still exits 0");
    assert_eq!(output.exit_code(), 0);
    assert!(output.report.totals.fallback_duplication >= 1);
    let method = output
        .report
        .methods
        .iter()
        .find(|method| method.name == "scan")
        .expect("scan method");
    let stats = method.stats.as_ref().expect("scan has code");
    assert_eq!(stats.fallback_level, FallbackLevel::Duplication);
    assert!(stats.copied_blocks > 0);
    assert_source_golden("FallbackDuplication", &output);
}

#[test]
fn dispatcher_fixture_reports_dispatcher() {
    let (_class, bytes) = compile("FallbackDispatcher", "FallbackDispatcher.java");
    let output = decompile(&bytes).expect("dispatcher still exits 0");
    assert_eq!(output.exit_code(), 0);
    assert!(output.report.totals.fallback_dispatcher >= 1);
    let method = output
        .report
        .methods
        .iter()
        .find(|method| method.name == "walk")
        .expect("walk method");
    let stats = method.stats.as_ref().expect("walk has code");
    assert_eq!(stats.fallback_level, FallbackLevel::Dispatcher);
    assert!(stats.dispatchers > 0);
    assert_source_golden("FallbackDispatcher", &output);
}

fn assert_source_golden(name: &str, output: &kurisu::Output) {
    let Artifact::Source { text, .. } = &output.artifact else {
        panic!("{name}: expected source artifact");
    };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name)
        .join(format!("{name}.java"));
    let expected = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    assert_eq!(text, &expected, "{name}: source golden");
}
