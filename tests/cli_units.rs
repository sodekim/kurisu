//! CLI contract for directory and jar inputs (spec §7.2, M0 matrix).
//!
//! The input unit is recognised by content, `-cp` is repeatable, directory and
//! jar modes never write stdout, and the unit-level failures stop before any
//! file is written. Class-file cases stay in `tests/cli.rs`; these need a real
//! `javac 8` because the payload must be a valid class file.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

mod support;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kurisu"))
}

fn run(args: &[&str]) -> Output {
    bin()
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("cannot run kurisu: {error}"))
}

fn assert_exit(output: &Output, expected: i32) {
    assert_eq!(
        output.status.code(),
        Some(expected),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn work_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/cli-unit-tests")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("cannot create work dir: {error}"));
    dir
}

/// Compile two classes of one package into `classes/`, returning the directory.
fn compile_classes(work: &Path) -> PathBuf {
    let javac = support::javac8();
    support::verify_jdk8(&javac);
    let source_dir = work.join("src/demo");
    fs::create_dir_all(&source_dir)
        .unwrap_or_else(|error| panic!("cannot create source dir: {error}"));
    fs::write(
        source_dir.join("One.java"),
        "package demo;\n\npublic class One {\n    public static int value() {\n        return Two.value() + 1;\n    }\n}\n",
    )
    .unwrap_or_else(|error| panic!("cannot write One.java: {error}"));
    fs::write(
        source_dir.join("Two.java"),
        "package demo;\n\npublic class Two {\n    public static int value() {\n        return 41;\n    }\n}\n",
    )
    .unwrap_or_else(|error| panic!("cannot write Two.java: {error}"));
    let classes = work.join("classes");
    fs::create_dir_all(&classes)
        .unwrap_or_else(|error| panic!("cannot create classes dir: {error}"));
    let output = Command::new(&javac)
        .args(["-J-Duser.language=en", "-encoding", "UTF-8", "-g", "-d"])
        .arg(&classes)
        .arg(source_dir.join("One.java"))
        .arg(source_dir.join("Two.java"))
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        output.status.success(),
        "javac failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    classes
}

fn pack_jar(work: &Path, classes: &Path) -> PathBuf {
    let jar_tool = support::jdk_tool("jar");
    let path = work.join("unit.jar");
    let output = Command::new(&jar_tool)
        .arg("cf")
        .arg(&path)
        .arg("-C")
        .arg(classes)
        .arg(".")
        .output()
        .unwrap_or_else(|error| panic!("cannot run jar: {error}"));
    assert!(
        output.status.success(),
        "jar failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    path
}

/// A left-deep expression over 300 locals is the `edge.Wide` shape that needs
/// more than Windows' 1 MiB main-thread stack. Compile it here so the test does
/// not depend on the local-only edge corpus.
fn compile_wide(work: &Path) -> PathBuf {
    let javac = support::javac8();
    support::verify_jdk8(&javac);
    let source_dir = work.join("src/demo");
    fs::create_dir_all(&source_dir)
        .unwrap_or_else(|error| panic!("cannot create source dir: {error}"));
    let mut source = String::from(
        "package demo;\n\npublic class Wide {\n    public static int wide(int seed) {\n        int v0 = seed;\n",
    );
    for index in 1..300 {
        source.push_str(&format!("        int v{index} = 0;\n"));
    }
    for index in 0..300 {
        source.push_str(&format!("        v{index} += 1;\n"));
    }
    let sum = (0..300)
        .map(|index| format!("v{index}"))
        .collect::<Vec<_>>()
        .join(" + ");
    source.push_str(&format!("        return {sum};\n    }}\n}}\n"));
    let source_path = source_dir.join("Wide.java");
    fs::write(&source_path, source)
        .unwrap_or_else(|error| panic!("cannot write Wide.java: {error}"));

    let classes = work.join("classes");
    fs::create_dir_all(&classes).unwrap_or_else(|error| panic!("cannot create classes: {error}"));
    let output = Command::new(&javac)
        .args(["-g", "-source", "8", "-target", "8", "-d"])
        .arg(&classes)
        .arg(&source_path)
        .output()
        .unwrap_or_else(|error| panic!("cannot run {}: {error}", javac.display()));
    assert!(
        output.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    classes
}

#[test]
fn a_deep_expression_does_not_overflow_the_main_thread_stack() {
    let work = work_dir("deep-stack");
    let classes = compile_wide(&work);
    let out = work.join("out");
    let classes_arg = classes.to_string_lossy();
    let out_arg = out.to_string_lossy();
    let output = run(&[&classes_arg, "-o", &out_arg]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr
            .lines()
            .last()
            .is_some_and(|line| line.starts_with("kurisu: summary: ")),
        "the batch must always print its summary; stderr:\n{stderr}"
    );
    assert!(out.join("demo/Wide.java").is_file());
}

#[test]
fn directory_input_writes_a_tree_and_keeps_stdout_empty() {
    let work = work_dir("dir-ok");
    let classes = compile_classes(&work);
    let out = work.join("out");
    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 0);
    assert!(output.stdout.is_empty(), "dir mode never writes stdout");
    let one = out.join("demo/One.java");
    let two = out.join("demo/Two.java");
    for path in [&one, &two] {
        assert!(path.is_file(), "missing {}", path.display());
    }
    let text = fs::read_to_string(&one).unwrap_or_else(|error| panic!("read One.java: {error}"));
    assert!(text.contains("class One"), "{text}");
    assert!(!text.contains("MisplacedClass"));
}

#[test]
fn jar_input_is_recognised_by_content_and_writes_a_tree() {
    let work = work_dir("jar-ok");
    let classes = compile_classes(&work);
    let jar = pack_jar(&work, &classes);
    let out = work.join("out");
    let output = run(&[&jar.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 0);
    assert!(output.stdout.is_empty(), "jar mode never writes stdout");
    assert!(out.join("demo/One.java").is_file());
    assert!(out.join("demo/Two.java").is_file());
}

#[test]
fn a_renamed_jar_is_still_a_jar() {
    let work = work_dir("jar-renamed");
    let classes = compile_classes(&work);
    let jar = pack_jar(&work, &classes);
    let renamed = work.join("unit.pkg");
    fs::rename(&jar, &renamed).unwrap_or_else(|error| panic!("rename: {error}"));
    let out = work.join("out");
    let output = run(&[&renamed.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 0);
    assert!(out.join("demo/One.java").is_file());
}

#[test]
fn directory_input_needs_an_output_root() {
    let work = work_dir("dir-no-out");
    let classes = compile_classes(&work);
    let output = run(&[&classes.to_string_lossy()]);
    assert_exit(&output, 2);
    assert!(output.stdout.is_empty());
}

#[test]
fn directory_input_rejects_dump() {
    let work = work_dir("dir-dump");
    let classes = compile_classes(&work);
    let output = run(&[
        "--dump=body",
        &classes.to_string_lossy(),
        "-o",
        &work.join("out").to_string_lossy(),
    ]);
    assert_exit(&output, 2);
    assert!(output.stdout.is_empty());
}

#[test]
fn empty_directory_is_an_input_error() {
    let work = work_dir("dir-empty");
    let empty = work.join("classes");
    fs::create_dir_all(&empty).unwrap_or_else(|error| panic!("mkdir: {error}"));
    let output = run(&[
        &empty.to_string_lossy(),
        "-o",
        &work.join("out").to_string_lossy(),
    ]);
    assert_exit(&output, 3);
    assert!(output.stdout.is_empty());
    assert!(
        !work.join("out").exists(),
        "no tree on a unit-level failure"
    );
}

#[test]
fn garbage_zip_is_an_input_error() {
    let work = work_dir("jar-garbage");
    let path = work.join("unit.jar");
    fs::write(&path, b"definitely not a zip").unwrap_or_else(|error| panic!("write: {error}"));
    let output = run(&[
        &path.to_string_lossy(),
        "-o",
        &work.join("out").to_string_lossy(),
    ]);
    assert_exit(&output, 3);
    assert!(output.stdout.is_empty());
}

#[test]
fn invalid_classpath_entry_is_an_input_error() {
    let work = work_dir("cp-invalid");
    let classes = compile_classes(&work);
    let single = classes.join("demo/One.class");
    let output = run(&[
        "-cp",
        &single.to_string_lossy(),
        &classes.to_string_lossy(),
        "-o",
        &work.join("out").to_string_lossy(),
    ]);
    assert_exit(&output, 3);
    assert!(output.stdout.is_empty());
}

#[test]
fn a_valid_classpath_entry_is_accepted() {
    let work = work_dir("cp-valid");
    let classes = compile_classes(&work);
    let out = work.join("out");
    let output = run(&[
        "-cp",
        &classes.to_string_lossy(),
        "--classpath",
        &classes.to_string_lossy(),
        &classes.to_string_lossy(),
        "-o",
        &out.to_string_lossy(),
    ]);
    assert_exit(&output, 0);
    assert!(out.join("demo/One.java").is_file());
}

#[test]
fn classpath_may_repeat_and_may_be_empty_of_entries() {
    let work = work_dir("cp-repeat");
    let classes = compile_classes(&work);
    let out = work.join("out");
    let output = run(&[
        &classes.to_string_lossy(),
        "-cp",
        &classes.to_string_lossy(),
        "-o",
        &out.to_string_lossy(),
    ]);
    assert_exit(&output, 0);
    assert!(out.join("demo/Two.java").is_file());
}
