//! CLI contract checks that do not need a valid class file.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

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
        .join("target/cli-tests")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("cannot create work dir: {error}"));
    dir
}

#[test]
fn help_and_version_short_circuit() {
    let help = run(&["--help", "--nope"]);
    assert_exit(&help, 0);
    let help_wins = run(&["--dump=nope", "--help"]);
    assert_exit(&help_wins, 0);
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("Usage: kurisu"));
    assert!(help_text.contains("-cp, --classpath <PATH>"), "{help_text}");
    assert!(help_text.contains("directory, or jar/zip"), "{help_text}");
    assert!(!help_text.contains("--struct-limit"));
    assert!(!help_text.contains("--bless"));

    let version = run(&["--version", "ignored"]);
    assert_exit(&version, 0);
    assert_eq!(
        String::from_utf8_lossy(&version.stdout),
        format!("kurisu {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn usage_errors_exit_2() {
    for arguments in [
        vec!["--nope"],
        vec![],
        vec!["one.class", "two.class"],
        vec!["--dump=cfg", "--dump=body", "x.class"],
        vec!["--dump=nope", "x.class"],
        vec!["--dump=cfg", "--dump-after=names", "x.class"],
        vec!["--dump=body", "--dump-after=nope", "x.class"],
        vec!["--dump=body", "-o", "out", "x.class"],
        vec!["--struct-limit=x", "x.class"],
        vec!["--struct-limit=-1", "x.class"],
        vec!["-o"],
        vec!["-cp"],
        vec!["-cp", "", "x.class"],
        vec!["--classpath=", "x.class"],
    ] {
        let output = run(&arguments);
        assert_exit(&output, 2);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Try 'kurisu --help'"),
            "arguments {arguments:?}"
        );
        assert!(
            output.stdout.is_empty(),
            "usage errors must not write stdout: {arguments:?}"
        );
    }
}

#[test]
fn missing_input_file_exits_3() {
    let output = run(&["definitely-not-here.class"]);
    assert_exit(&output, 3);
    assert!(output.stdout.is_empty());
}

#[test]
fn non_52_class_exits_3() {
    let dir = work_dir("non-52");
    let path = dir.join("Old.class");
    fs::write(&path, [0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 51])
        .unwrap_or_else(|error| panic!("cannot write class: {error}"));
    let output = run(&[&path.to_string_lossy()]);
    assert_exit(&output, 3);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("[InvalidClassfile]"), "{stderr}");
    assert!(stderr.contains("expected 52, got 51"), "{stderr}");
    assert!(output.stdout.is_empty());
}

#[test]
fn out_must_be_a_directory() {
    let dir = work_dir("out-file");
    let file = dir.join("not-a-dir");
    fs::write(&file, b"x").unwrap_or_else(|error| panic!("cannot write file: {error}"));
    let output = run(&["-o", &file.to_string_lossy(), "missing.class"]);
    assert_exit(&output, 2);
}

#[test]
fn double_dash_ends_options() {
    let output = run(&["--", "--help"]);
    assert_exit(&output, 3);
    assert!(output.stdout.is_empty());
}
