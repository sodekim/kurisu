//! Batch contract: directory/jar inputs, output tree, exit codes 0/4/6/7, the
//! summary line, and the library entry (spec §7.2, ADR 0017).
//!
//! Class-file cases stay in `tests/cli.rs`; every case here needs a real
//! `javac 8` product because a unit is a container of class files.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kurisu::{decompile_unit, DiagCode, Options, UnitVerdict};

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

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn work_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/batch-tests")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("cannot create work dir: {error}"));
    dir
}

/// Compile `sources` (`(relative path under src, text)`) into `classes/`.
fn compile(work: &Path, sources: &[(&str, &str)]) -> PathBuf {
    let javac = support::javac8();
    support::verify_jdk8(&javac);
    let mut files = Vec::new();
    for (relative, text) in sources {
        let path = work.join("src").join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .unwrap_or_else(|error| panic!("cannot create source dir: {error}"));
        }
        fs::write(&path, text).unwrap_or_else(|error| panic!("cannot write {relative}: {error}"));
        files.push(path);
    }
    let classes = work.join("classes");
    fs::create_dir_all(&classes)
        .unwrap_or_else(|error| panic!("cannot create classes dir: {error}"));
    let mut command = Command::new(&javac);
    command
        .args(["-J-Duser.language=en", "-encoding", "UTF-8", "-g", "-d"])
        .arg(&classes);
    for file in &files {
        command.arg(file);
    }
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        output.status.success(),
        "javac failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    classes
}

/// The unit used by the positive cases: a top-level class with one member
/// class that reaches a package-private static field of its host.
const SHAPES: &str = r#"package demo;

public class Shapes {
    static int counter;

    class Inner {
        int bump() {
            counter = counter + 1;
            return counter;
        }
    }

    int run() {
        Inner first = new Inner();
        Inner second = new Inner();
        return first.bump() + second.bump();
    }

    public static void main(String[] args) {
        System.out.println(new Shapes().run());
    }
}
"#;

fn compile_shapes(work: &Path) -> PathBuf {
    compile(work, &[("demo/Shapes.java", SHAPES)])
}

fn summary_line(stderr: &str) -> &str {
    stderr
        .lines()
        .find(|line| line.starts_with("kurisu: summary: "))
        .unwrap_or_else(|| panic!("no summary line in stderr:\n{stderr}"))
}

#[test]
fn a_unit_writes_one_file_per_output_root_and_a_summary() {
    let work = work_dir("positive");
    let classes = compile_shapes(&work);
    let out = work.join("out");
    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 0);
    assert!(output.stdout.is_empty(), "a batch never writes stdout");

    let text = fs::read_to_string(out.join("demo/Shapes.java")).expect("Shapes.java");
    assert!(text.contains("class Inner"), "the member folds in:\n{text}");
    assert!(
        !out.join("demo/Shapes$Inner.java").exists(),
        "a folded member gets no file of its own"
    );
    assert_eq!(
        summary_line(&stderr(&output)).trim(),
        "kurisu: summary: candidates=2 files=1 failed=0 skipped=0 placeholders=0 degraded=0"
    );

    // Whole-tree recompile and the same behaviour as the input (ADR 0019 §5).
    let javac = support::javac8();
    let recompiled = work.join("recompiled");
    fs::create_dir_all(&recompiled).expect("recompiled dir");
    let compile_output = Command::new(&javac)
        .args(["-J-Duser.language=en", "-encoding", "UTF-8", "-d"])
        .arg(&recompiled)
        .arg(out.join("demo/Shapes.java"))
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        compile_output.status.success(),
        "the output tree must recompile:\n{}",
        String::from_utf8_lossy(&compile_output.stderr)
    );
    let expected = support::run_java(&support::java8(), &classes, "demo.Shapes");
    let actual = support::run_java(&support::java8(), &recompiled, "demo.Shapes");
    assert_eq!(actual, expected);
}

#[test]
fn the_library_entry_reports_writes_verdicts_and_the_same_summary() {
    let work = work_dir("library");
    let classes = compile_shapes(&work);
    let out = work.join("out");
    let options = Options {
        out: Some(out.clone()),
        ..Options::default()
    };
    let batch = decompile_unit(&classes, &options)
        .unwrap_or_else(|error| panic!("decompile_unit failed: {}", error.render_line("unit")));
    assert_eq!(batch.writes, ["demo/Shapes.java"]);
    assert_eq!(batch.summary.candidates, 2);
    assert_eq!(batch.summary.files, 1);
    assert_eq!(batch.summary.failed, 0);
    assert_eq!(batch.summary.skipped, 0);
    assert_eq!(
        batch
            .candidates
            .iter()
            .map(|candidate| (candidate.class.as_str(), candidate.verdict))
            .collect::<Vec<_>>(),
        [
            ("demo/Shapes", UnitVerdict::Output),
            ("demo/Shapes$Inner", UnitVerdict::Folded),
        ]
    );
    for candidate in &batch.candidates {
        assert_eq!(candidate.file.as_deref(), Some("demo/Shapes.java"));
        assert!(candidate.report.is_some());
        assert!(candidate.failure.is_none());
    }

    // The CLI prints the same summary the library returns.
    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_eq!(
        summary_line(&stderr(&output)),
        format!("kurisu: summary: {}", batch.summary)
    );
}

#[test]
fn a_missing_out_option_is_a_library_error() {
    let work = work_dir("no-out");
    let classes = compile_shapes(&work);
    let error = decompile_unit(&classes, &Options::default())
        .expect_err("decompile_unit must require Options.out");
    assert_eq!(error.code, DiagCode::InvalidClassfile);
}

#[test]
fn class_failures_are_reports_not_library_errors() {
    let work = work_dir("reports");
    let classes = compile_shapes(&work);
    // Drop the host: the member class has nowhere to live.
    fs::remove_file(classes.join("demo/Shapes.class")).expect("remove host");
    let options = Options {
        out: Some(work.join("out")),
        ..Options::default()
    };
    let batch = decompile_unit(&classes, &options).expect("a class failure stays in the report");
    assert_eq!(batch.exit_code(), 6);
    assert_eq!(batch.summary.failed, 1);
    let candidate = &batch.candidates[0];
    assert_eq!(candidate.class, "demo/Shapes$Inner");
    assert_eq!(candidate.verdict, UnitVerdict::Failed);
    assert_eq!(candidate.failure, Some(DiagCode::MissingHost));
    assert!(candidate.file.is_none());
    assert!(candidate.report.is_none());
}

#[test]
fn a_member_without_its_host_exits_6() {
    let work = work_dir("missing-host-member");
    let classes = compile_shapes(&work);
    fs::remove_file(classes.join("demo/Shapes.class")).expect("remove host");
    let out = work.join("out");
    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 6);
    let stderr = stderr(&output);
    assert!(stderr.contains("error[MissingHost]"), "{stderr}");
    assert_eq!(
        summary_line(&stderr).trim(),
        "kurisu: summary: candidates=1 files=0 failed=1 skipped=0 placeholders=0 degraded=0"
    );
}

#[test]
fn a_written_class_with_a_placeholder_exits_4() {
    let work = work_dir("placeholder");
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/java/MethodTooLarge/MethodTooLarge.java");
    let text = fs::read_to_string(&source).expect("read MethodTooLarge fixture");
    let classes = compile(&work, &[("demo/MethodTooLarge.java", &text)]);
    let out = work.join("out");
    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 4);
    assert!(out.join("demo/MethodTooLarge.java").is_file());
    let summary = summary_line(&stderr(&output)).trim().to_string();
    assert!(summary.contains("files=1"), "{summary}");
    assert!(summary.contains("failed=0"), "{summary}");
    assert!(!summary.contains("placeholders=0"), "{summary}");
}

#[test]
fn a_version_53_candidate_exits_6() {
    let work = work_dir("version-53");
    let classes = compile_shapes(&work);
    patch_major(&classes.join("demo/Shapes.class"), 53);
    let out = work.join("out");
    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 6);
    let stderr = stderr(&output);
    assert!(stderr.contains("error[UnsupportedVersion]"), "{stderr}");
    assert!(!out.join("demo/Shapes$Inner.java").exists());
    assert_eq!(
        summary_line(&stderr).trim(),
        "kurisu: summary: candidates=2 files=0 failed=2 skipped=0 placeholders=0 degraded=0"
    );
}

#[test]
fn a_unit_of_only_version_53_classes_exits_6() {
    let work = work_dir("all-version-53");
    let classes = compile_shapes(&work);
    for name in ["Shapes.class", "Shapes$Inner.class"] {
        patch_major(&classes.join("demo").join(name), 53);
    }
    let out = work.join("out");
    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 6);
    assert_eq!(
        summary_line(&stderr(&output)).trim(),
        "kurisu: summary: candidates=2 files=0 failed=2 skipped=0 placeholders=0 degraded=0"
    );
}

#[test]
fn a_truncated_class_exits_6_and_the_rest_is_written() {
    let work = work_dir("truncated");
    let classes = compile(&work, &[
        ("demo/Shapes.java", SHAPES),
        (
            "demo/Neighbour.java",
            "package demo;\n\npublic class Neighbour {\n    int value() {\n        return 5;\n    }\n}\n",
        ),
    ]);
    truncate_tail(&classes.join("demo/Shapes.class"), 12);
    let out = work.join("out");
    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 6);
    let stderr = stderr(&output);
    assert!(stderr.contains("error[InvalidClassfile]"), "{stderr}");
    assert!(
        out.join("demo/Neighbour.java").is_file(),
        "the rest still writes"
    );
    assert_eq!(
        summary_line(&stderr).trim(),
        "kurisu: summary: candidates=3 files=1 failed=2 skipped=0 placeholders=0 degraded=0"
    );
}

#[test]
fn a_host_failure_cascades_without_a_second_diagnostic() {
    let work = work_dir("cascade");
    let classes = compile(
        &work,
        &[(
            "demo/Cascade.java",
            r#"package demo;

class CascadeHost {
    class Base {
        int base;

        Base(int base) {
            this.base = base;
        }
    }
}

public class Cascade extends CascadeHost.Base {
    Cascade(CascadeHost outer, int base) {
        outer.super(base);
    }

    class Member {
        int value() {
            return 7;
        }
    }
}
"#,
        )],
    );
    let out = work.join("out");
    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 6);
    let stderr = stderr(&output);
    assert_eq!(
        stderr.matches("error[").count(),
        1,
        "one root cause line:\n{stderr}"
    );
    assert!(stderr.contains("error[CtorUnrepresentable]"), "{stderr}");
    assert!(stderr.contains(" demo/Cascade bci="), "{stderr}");
    assert!(!stderr.contains("Cascade$Member"), "{stderr}");
    assert!(out.join("demo/CascadeHost.java").is_file());
    assert_eq!(
        summary_line(&stderr).trim(),
        "kurisu: summary: candidates=4 files=1 failed=2 skipped=0 placeholders=0 degraded=0"
    );
}

#[test]
fn a_write_failure_exits_7() {
    let work = work_dir("write-dir-squat");
    let classes = compile_shapes(&work);
    let out = work.join("out");
    fs::create_dir_all(&out).expect("out dir");
    fs::write(out.join("demo"), b"squatter").expect("squat the package directory");
    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 7);
    let stderr = stderr(&output);
    assert!(stderr.contains("error[WriteFailed]"), "{stderr}");
    let summary = summary_line(&stderr).trim().to_string();
    assert!(summary.contains("files=0"), "{summary}");
    assert!(summary.contains("failed=2"), "{summary}");
}

#[test]
fn a_local_class_without_its_host_exits_6() {
    let work = work_dir("local-only");
    let classes = compile(
        &work,
        &[(
            "demo/OnlyLocal.java",
            r#"package demo;

public class OnlyLocal {
    int run() {
        class Local {
            int value() {
                return 3;
            }
        }
        return new Local().value();
    }
}
"#,
        )],
    );
    // M1b resolves the host; with the host absent the class has no place to
    // live and is a class-level failure (ADR 0015 §9).
    let only = work.join("only");
    fs::create_dir_all(&only).expect("only dir");
    fs::copy(
        classes.join("demo/OnlyLocal$1Local.class"),
        only.join("OnlyLocal$1Local.class"),
    )
    .expect("copy local class");
    let output = run(&[
        &only.to_string_lossy(),
        "-o",
        &work.join("out").to_string_lossy(),
    ]);
    assert_exit(&output, 6);
    let stderr = stderr(&output);
    assert!(stderr.contains("error[LocalClassUnhosted]"), "{stderr}");
    assert_eq!(
        summary_line(&stderr).trim(),
        "kurisu: summary: candidates=1 files=0 failed=1 skipped=0 placeholders=0 degraded=0"
    );
}

#[test]
fn a_local_class_folds_into_its_host() {
    let work = work_dir("local-present");
    let classes = compile(
        &work,
        &[(
            "demo/LocalRef.java",
            r#"package demo;

public class LocalRef {
    int run() {
        class Local {
            int value() {
                return 3;
            }
        }
        return new Local().value();
    }
}
"#,
        )],
    );
    let out = work.join("out");
    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    // The local class is a candidate of its host's output unit and folds in.
    let summary = summary_line(&stderr(&output)).trim().to_string();
    assert!(summary.contains("candidates=2"), "{summary}");
    assert!(summary.contains("files=1"), "{summary}");
    assert!(summary.contains("degraded=0"), "{summary}");
    let text = fs::read_to_string(out.join("demo/LocalRef.java")).expect("host file");
    assert!(
        text.contains("class Local"),
        "the local class folds in:\n{text}"
    );
    assert!(!out.join("demo/LocalRef$1Local.java").exists());
}

#[test]
fn writes_follow_output_root_byte_order() {
    let work = work_dir("write-order");
    let classes = compile(&work, &[
        ("demo/B.java", "package demo;\n\npublic class B {\n    int value() {\n        return 2;\n    }\n}\n"),
        ("demo/A.java", SHAPES.replace("Shapes", "A").as_str()),
    ]);
    let out = work.join("out");
    let options = Options {
        out: Some(out),
        ..Options::default()
    };
    let batch = decompile_unit(&classes, &options).expect("batch run");
    assert_eq!(batch.writes, ["demo/A.java", "demo/B.java"]);
}

#[test]
fn a_misplaced_entry_is_a_warning_and_still_written() {
    let work = work_dir("misplaced");
    let classes = compile_shapes(&work);
    let unit = work.join("unit/elsewhere");
    fs::create_dir_all(&unit).expect("create dir");
    fs::copy(classes.join("demo/Shapes.class"), unit.join("Moved.class")).expect("copy class");
    let out = work.join("out");
    let output = run(&[&unit.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 0);
    let stderr = stderr(&output);
    assert!(stderr.contains("warn[MisplacedClass]"), "{stderr}");
    assert!(!stderr.contains("error["), "{stderr}");
    assert!(
        out.join("demo/Shapes.java").is_file(),
        "written by this_class"
    );
    assert!(!out.join("elsewhere/Moved.java").exists());
    assert_eq!(
        summary_line(&stderr).trim(),
        "kurisu: summary: candidates=1 files=1 failed=0 skipped=0 placeholders=0 degraded=0"
    );
}

#[test]
fn a_duplicate_entry_is_dropped_without_changing_the_exit_code() {
    let work = work_dir("duplicate");
    let classes = compile_shapes(&work);
    let unit = work.join("unit");
    for location in ["a/Shapes.class", "b/Shapes.class"] {
        let path = unit.join(location);
        fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        fs::copy(classes.join("demo/Shapes.class"), &path).expect("copy class");
    }
    let out = work.join("out");
    let output = run(&[&unit.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 0);
    let stderr = stderr(&output);
    assert!(stderr.contains("error[DuplicateClass]"), "{stderr}");
    assert_eq!(
        summary_line(&stderr).trim(),
        "kurisu: summary: candidates=1 files=1 failed=0 skipped=1 placeholders=0 degraded=0"
    );
}

#[test]
fn a_single_class_keeps_the_v0_1_surface() {
    let work = work_dir("single-class");
    let classes = compile(&work, &[(
        "demo/Plain.java",
        "package demo;\n\npublic class Plain {\n    int add(int a, int b) {\n        return a + b;\n    }\n}\n",
    )]);
    let class = classes.join("demo/Plain.class");
    let output = run(&[&class.to_string_lossy()]);
    assert_exit(&output, 0);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("class Plain"),
        "a single class still writes its source to stdout"
    );
    let stderr = stderr(&output);
    assert!(
        !stderr.contains("warn["),
        "no classpath, no warnings:\n{stderr}"
    );
    assert!(
        !stderr.contains("summary"),
        "single-class input prints no summary:\n{stderr}"
    );
}

/// Pack a compiled tree into a jar under the test work directory. The same
/// harness packs every T1/T0 unit, so a batch-level jar case exercises the
/// exact container the fixtures use (spec §9.3, ADR 0024 §5).
fn pack_jar(work: &Path, classes: &Path, file_name: &str, reverse: bool) -> PathBuf {
    support::units::pack_jar("batch", classes, work, file_name, reverse)
}

/// A jar input is not a second code path: the same tree, in entry order and
/// reversed, must produce the same files and the same summary as the
/// directory (spec §9.2, ADR 0015 §1).
#[test]
fn a_jar_input_writes_the_directory_tree_and_summary() {
    let work = work_dir("jar-positive");
    let classes = compile_shapes(&work);
    let dir_out = work.join("dir-out");
    let dir_run = run(&[&classes.to_string_lossy(), "-o", &dir_out.to_string_lossy()]);
    assert_exit(&dir_run, 0);

    for (jar_name, reverse) in [("unit.jar", false), ("unit-reverse.jar", true)] {
        let jar = pack_jar(&work, &classes, jar_name, reverse);
        let out = work.join(format!("out-{jar_name}"));
        let output = run(&[&jar.to_string_lossy(), "-o", &out.to_string_lossy()]);
        assert_exit(&output, 0);
        assert!(output.stdout.is_empty(), "a batch never writes stdout");
        assert_eq!(
            support::units::read_tree(&out),
            support::units::read_tree(&dir_out),
            "{jar_name}: the container must not change a byte"
        );
        assert_eq!(
            summary_line(&stderr(&output)),
            summary_line(&stderr(&dir_run)),
            "{jar_name}: the summary is the same unit"
        );
    }
}

/// Exit 6 from a jar: a class the run cannot accept is reported, the rest of
/// the unit's tree rules still hold, and the summary counts the jar's entries.
#[test]
fn a_jar_with_an_unsupported_class_exits_6() {
    let work = work_dir("jar-version");
    let classes = compile_shapes(&work);
    patch_major(&classes.join("demo/Shapes.class"), 53);
    let jar = pack_jar(&work, &classes, "unit.jar", false);
    let out = work.join("out");
    let output = run(&[&jar.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 6);
    assert!(output.stdout.is_empty());
    let stderr = stderr(&output);
    assert!(stderr.contains("error[UnsupportedVersion]"), "{stderr}");
    assert_eq!(
        summary_line(&stderr).trim(),
        "kurisu: summary: candidates=2 files=0 failed=2 skipped=0 placeholders=0 degraded=0"
    );
}

/// Exit 7 from a jar: the target file cannot be written, so no unit of the run
/// has a file and the summary says so (ADR 0017 §5).
#[test]
fn a_jar_with_a_squatted_target_exits_7() {
    let work = work_dir("jar-write-failure");
    let classes = compile_shapes(&work);
    let jar = pack_jar(&work, &classes, "unit.jar", false);
    let out = work.join("out");
    fs::create_dir_all(out.join("demo/Shapes.java")).expect("squat the target");
    let output = run(&[&jar.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 7);
    let stderr = stderr(&output);
    assert!(stderr.contains("error[WriteFailed]"), "{stderr}");
    let summary = summary_line(&stderr).trim().to_string();
    assert!(summary.contains("files=0"), "{summary}");
    assert!(summary.contains("failed=2"), "{summary}");
    assert!(
        out.join("demo/Shapes.java").is_dir(),
        "the squatter keeps its place"
    );
}

fn patch_major(path: &Path, major: u16) {
    let mut bytes =
        fs::read(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    assert_eq!(&bytes[..4], [0xca, 0xfe, 0xba, 0xbe]);
    bytes[6..8].copy_from_slice(&major.to_be_bytes());
    fs::write(path, bytes).unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
}

fn truncate_tail(path: &Path, cut: usize) {
    let bytes = fs::read(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let keep = bytes.len().saturating_sub(cut);
    fs::write(path, &bytes[..keep])
        .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
}
