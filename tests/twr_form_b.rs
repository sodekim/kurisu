//! TWR form B: JDK 9+ `--release 8` emits a different try-with-resources
//! desugaring than javac 8 (no `primary` local, suppression on the inbound
//! exception). The shape is a soft axis in spec §9.6, so this test looks for a
//! JDK 9+ `javac` and skips when none is installed; a JDK 8 compile/run of the
//! recompiled output is still mandatory.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

mod support;

/// A JDK 9+ `javac` must understand `--release`. `JAVA9_HOME` wins, then the
/// mise installs, then whatever `javac` is on PATH.
#[test]
fn form_b_try_with_resources_is_recognized() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = root.join("target/twr-form-b");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).unwrap_or_else(|error| panic!("cannot create work dir: {error}"));
    let source = root.join("tests/fixtures/java/TryResourcesB/TryResourcesB.java");

    let Some(jdk9) = support::jdk9_javac() else {
        eprintln!("skipping TWR form B: no JDK 9+ javac found (spec §9.6 soft axis)");
        return;
    };
    let classes = work.join("classes");
    fs::create_dir_all(&classes).unwrap_or_else(|error| panic!("cannot create classes: {error}"));
    let output = Command::new(&jdk9)
        .args([
            "-g",
            "--release",
            "8",
            "-nowarn",
            "-encoding",
            "UTF-8",
            "-d",
        ])
        .arg(&classes)
        .arg(&source)
        .output()
        .unwrap_or_else(|error| panic!("cannot run {}: {error}", jdk9.display()));
    assert!(
        output.status.success(),
        "{} --release 8 failed:\n{}",
        jdk9.display(),
        String::from_utf8_lossy(&output.stderr)
    );

    let class_file = classes.join("demo/TryResourcesB.class");
    let bytes =
        fs::read(&class_file).unwrap_or_else(|error| panic!("cannot read class file: {error}"));
    let decompiled =
        kurisu::decompile(&bytes).unwrap_or_else(|error| panic!("decompile failed: {error:?}"));
    assert_eq!(decompiled.exit_code(), 0, "unexpected placeholder");
    let kurisu::Artifact::Source { text, .. } = &decompiled.artifact else {
        panic!("expected source artifact");
    };
    assert!(
        text.matches("try (").count() >= 2,
        "form B must synthesize try-with-resources headers:\n{text}"
    );
    assert!(
        !text.contains("primary"),
        "form B has no primary local:\n{text}"
    );

    let decoded = work.join("decoded");
    fs::create_dir_all(&decoded).unwrap_or_else(|error| panic!("cannot create decoded: {error}"));
    let generated = decoded.join("demo/TryResourcesB.java");
    fs::create_dir_all(generated.parent().unwrap_or(&decoded)).ok();
    fs::write(&generated, text).unwrap_or_else(|error| panic!("cannot write source: {error}"));

    let recompiled = work.join("recompiled");
    fs::create_dir_all(&recompiled)
        .unwrap_or_else(|error| panic!("cannot create classes: {error}"));
    let compile = Command::new(support::javac8())
        .args(["-encoding", "UTF-8", "-d"])
        .arg(&recompiled)
        .arg(&generated)
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac 8: {error}"));
    assert!(
        compile.status.success(),
        "generated source failed javac 8:\n{}\n--- source ---\n{text}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let run = |classpath: &Path| {
        let output = Command::new(support::java8())
            .arg("-cp")
            .arg(classpath)
            .arg("demo.TryResourcesB")
            .output()
            .unwrap_or_else(|error| panic!("cannot run java: {error}"));
        assert!(
            output.status.success(),
            "java demo.TryResourcesB failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    assert_eq!(
        run(&classes),
        run(&recompiled),
        "form B recompiled output must match the original"
    );
}
