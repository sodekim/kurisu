//! Batch contract: directory/jar inputs, output tree, exit codes 0/4/6/7, the
//! summary line, and the library entry (spec §7.2, ADR 0017).
//!
//! Class-file cases stay in `tests/cli.rs`; every case here needs a real
//! `javac 8` product because a unit is a container of class files.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kurisu::{decompile_unit, decompile_with, Artifact, DiagCode, Options, UnitVerdict};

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

/// ADR 0030 §5 / R15: `decompile_methods` computes the `@Override` boolean on
/// both entries. A single-class input with `-cp` and the batch root/member
/// path must print it through the same `MethodDecl.override_annotation` field.
#[test]
fn override_annotation_is_computed_on_single_and_batch_entries() {
    let work = work_dir("override-entries");
    let classes = compile(
        &work,
        &[
            (
                "demo/Base.java",
                "package demo; public class Base { public int value() { return 1; } }\n",
            ),
            (
                "demo/Child.java",
                "package demo; public class Child extends Base { @Override public int value() { return 2; } }\n",
            ),
        ],
    );
    let bytes = fs::read(classes.join("demo/Child.class")).expect("read Child.class");
    let options = Options {
        classpath: vec![classes.clone()],
        ..Options::default()
    };
    let single = decompile_with(&bytes, &options).expect("single-class decompile");
    let Artifact::Source { text, .. } = single.artifact else {
        panic!("expected a source artifact");
    };
    assert!(
        text.contains("@Override\n    public int value()")
            || text.contains("@Override\n    int value()"),
        "single-class entry must print @Override:\n{text}"
    );

    // Batch root/member path: a member class overrides a sibling member in
    // the same output unit, so the annotation is written on both entries.
    let unit_work = work_dir("override-entries-batch");
    let classes = compile(
        &unit_work,
        &[(
            "demo/Holder.java",
            "package demo; public class Holder { static class Base { int value() { return 1; } } static class Child extends Base { @Override int value() { return 2; } } }\n",
        )],
    );
    let out = unit_work.join("out");
    let options = Options {
        out: Some(out.clone()),
        classpath: vec![classes.clone()],
        ..Options::default()
    };
    decompile_unit(&classes, &options).expect("batch decompile");
    let holder = fs::read_to_string(out.join("demo/Holder.java")).expect("Holder.java");
    assert_eq!(
        holder.matches("@Override").count(),
        1,
        "batch member child must print @Override once:\n{holder}"
    );
    assert!(
        holder.contains("@Override\n        int value()"),
        "batch member child must print @Override on value:\n{holder}"
    );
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

/// ADR 0017 §1/§2, spec §7.2: `inits` decides on the declaration after the
/// local class's report was built. The placeholder must reach that candidate,
/// not the host: `summary.placeholders`, exit 4 and the `error[Unrepresentable]`
/// line all follow the declaration's owner.
#[test]
fn a_late_placeholder_in_an_inlined_local_reaches_its_candidate() {
    let work = work_dir("late-local");
    let classes = compile(
        &work,
        &[(
            "demo/FinalBranch.java",
            r#"package demo;

public class FinalBranch {
    int run() {
        class Local {
            final int x;

            Local(boolean b) {
                if (b) {
                    x = 1;
                } else {
                    x = 2;
                }
            }

            int get() {
                return x;
            }
        }
        return new Local(true).get() + new Local(false).get();
    }
}
"#,
        )],
    );
    let out = work.join("out");
    let options = Options {
        out: Some(out.clone()),
        ..Options::default()
    };
    let batch = decompile_unit(&classes, &options).expect("batch run");
    assert_eq!(batch.exit_code(), 4, "{}", batch.summary);
    assert_eq!(batch.summary.placeholders, 1, "{}", batch.summary);
    assert_eq!(batch.summary.failed, 0, "{}", batch.summary);

    let report_of = |class: &str| {
        batch
            .candidates
            .iter()
            .find(|candidate| candidate.class == class)
            .unwrap_or_else(|| panic!("{class} is a candidate"))
            .report
            .as_ref()
            .unwrap_or_else(|| panic!("{class} was written"))
            .totals
            .placeholders
    };
    // The local class owns the placeholder; the host does not inherit it.
    assert_eq!(report_of("demo/FinalBranch"), 0);
    assert_eq!(report_of("demo/FinalBranch$1Local"), 1);

    let text = fs::read_to_string(out.join("demo/FinalBranch.java")).expect("host file");
    assert!(
        text.contains("throw new UnsupportedOperationException(\"kurisu: Unrepresentable\")"),
        "the local constructor body is the placeholder:\n{text}"
    );

    // The CLI line names the local class's constructor descriptor, and the
    // summary is the same count the library reports.
    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 4);
    let stderr = stderr(&output);
    assert_eq!(
        stderr.matches("error[Unrepresentable]").count(),
        1,
        "one root-cause line:\n{stderr}"
    );
    assert!(
        stderr.contains("<init>(Ldemo/FinalBranch;Z)V"),
        "the line must name the local class's constructor:\n{stderr}"
    );
    assert_eq!(
        summary_line(&stderr).trim(),
        "kurisu: summary: candidates=2 files=1 failed=0 skipped=0 placeholders=1 degraded=0"
    );
}

/// ADR 0021 §6, spec §7.2: a member of a constant body is its own candidate,
/// folded into the body (`enum_constants[*].body.inner`). A late `inits`
/// refusal must reach that member's report — the root must not borrow it.
#[test]
fn a_late_placeholder_in_a_constant_body_member_reaches_its_candidate() {
    let work = work_dir("late-body-member");
    let classes = compile(
        &work,
        &[(
            "demo/BodyFinal.java",
            r#"package demo;

public enum BodyFinal {
    A {
        class Helper {
            final int x;

            Helper(boolean b) {
                if (b) {
                    x = 1;
                } else {
                    x = 2;
                }
            }

            int get() {
                return x;
            }
        }

        @Override
        int value() {
            return new Helper(true).get();
        }
    },
    B;

    int value() {
        return 0;
    }
}
"#,
        )],
    );
    let out = work.join("out");
    let options = Options {
        out: Some(out.clone()),
        ..Options::default()
    };
    let batch = decompile_unit(&classes, &options).expect("batch run");
    assert_eq!(batch.exit_code(), 4, "{}", batch.summary);
    assert_eq!(batch.summary.placeholders, 1, "{}", batch.summary);
    assert_eq!(batch.summary.failed, 0, "{}", batch.summary);

    let report_of = |class: &str| {
        batch
            .candidates
            .iter()
            .find(|candidate| candidate.class == class)
            .unwrap_or_else(|| panic!("{class} is a candidate"))
            .report
            .as_ref()
            .unwrap_or_else(|| panic!("{class} was written"))
            .totals
            .placeholders
    };
    assert_eq!(report_of("demo/BodyFinal"), 0);
    assert_eq!(report_of("demo/BodyFinal$1"), 0);
    assert_eq!(report_of("demo/BodyFinal$1$Helper"), 1);

    let text = fs::read_to_string(out.join("demo/BodyFinal.java")).expect("host file");
    assert!(
        text.contains("class Helper"),
        "the body member is written inside the constant body:\n{text}"
    );
    assert!(
        text.contains("throw new UnsupportedOperationException(\"kurisu: Unrepresentable\")"),
        "the helper constructor body is the placeholder:\n{text}"
    );

    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 4);
    let stderr = stderr(&output);
    assert_eq!(
        stderr.matches("error[Unrepresentable]").count(),
        1,
        "one root-cause line:\n{stderr}"
    );
    assert!(
        stderr.contains("<init>(Ldemo/BodyFinal$1;Z)V"),
        "the line must name the body member's constructor:\n{stderr}"
    );
    assert_eq!(
        summary_line(&stderr).trim(),
        "kurisu: summary: candidates=3 files=1 failed=0 skipped=0 placeholders=1 degraded=0"
    );
}

/// A standalone fallback runs `inits`/`emit` on its own `Unit`. Those
/// diagnostics used to be dropped, so a late refusal turned exit 4 into exit 0
/// and the candidate's report said `placeholders=0` (spec §7.2).
#[test]
fn a_late_placeholder_in_a_standalone_fallback_reaches_its_candidate() {
    let work = work_dir("late-standalone");
    let classes = compile(
        &work,
        &[(
            "demo/LambdaStandalone.java",
            r#"package demo;

public class LambdaStandalone {
    Runnable run(boolean flag) {
        return () -> {
            class Local {
                final int x;

                Local(boolean b) {
                    if (b) {
                        x = 1;
                    } else {
                        x = 2;
                    }
                }

                int get() {
                    return x;
                }
            }
            System.out.println(new Local(flag).get());
        };
    }
}
"#,
        )],
    );
    let out = work.join("out");
    let options = Options {
        out: Some(out.clone()),
        ..Options::default()
    };
    let batch = decompile_unit(&classes, &options).expect("batch run");
    assert_eq!(batch.exit_code(), 4, "{}", batch.summary);
    assert_eq!(batch.summary.placeholders, 1, "{}", batch.summary);
    assert_eq!(batch.summary.degraded, 1, "{}", batch.summary);

    let local = batch
        .candidates
        .iter()
        .find(|candidate| candidate.class == "demo/LambdaStandalone$1Local")
        .expect("the local class is a candidate");
    assert_eq!(local.verdict, UnitVerdict::Output);
    assert_eq!(
        local
            .report
            .as_ref()
            .expect("the fallback was written")
            .totals
            .placeholders,
        1
    );
    let root = batch
        .candidates
        .iter()
        .find(|candidate| candidate.class == "demo/LambdaStandalone")
        .expect("the host is a candidate");
    assert_eq!(
        root.report
            .as_ref()
            .expect("the host was written")
            .totals
            .placeholders,
        0
    );
    assert!(
        out.join("demo/LambdaStandalone$1Local.java").is_file(),
        "the fallback class keeps its own file"
    );

    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 4);
    let stderr = stderr(&output);
    assert!(stderr.contains("warn[LocalClassInLambda]"), "{stderr}");
    assert!(stderr.contains("error[Unrepresentable]"), "{stderr}");
    assert!(stderr.contains("final field x"), "{stderr}");
}

/// ADR 0021 §6 (f): a body whose host enum is not a usable class of the unit
/// is `EnumConstantBodyUnhosted`, never `LocalClassUnhosted`. The three host
/// shapes are absent, `-cp`-only and unreadable.
#[test]
fn a_constant_body_without_a_usable_host_is_unhosted() {
    let work = work_dir("unhosted-body");
    let classes = compile(
        &work,
        &[(
            "demo/BodyFinal.java",
            r#"package demo;

public enum BodyFinal {
    A {
        @Override
        int value() {
            return 1;
        }
    },
    B;

    int value() {
        return 0;
    }
}
"#,
        )],
    );
    // Only the constant body's classfile: no host enum in the unit.
    let only_body = work.join("only-body/demo");
    fs::create_dir_all(&only_body).expect("only-body dir");
    fs::copy(
        classes.join("demo/BodyFinal$1.class"),
        only_body.join("BodyFinal$1.class"),
    )
    .expect("copy body class");
    let body_dir = work.join("only-body");
    let out = work.join("out-absent");
    let output = run(&[&body_dir.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_unhosted_stderr(&output);

    // The host is reachable, but only through `-cp`: it is not in the unit.
    let out = work.join("out-cp");
    let output = run(&[
        &body_dir.to_string_lossy(),
        "-o",
        &out.to_string_lossy(),
        "-cp",
        &classes.to_string_lossy(),
    ]);
    assert_exit(&output, 6);
    assert_unhosted_stderr(&output);

    // The host is in the unit but its classfile is unreadable.
    let broken = work.join("broken-host/demo");
    fs::create_dir_all(&broken).expect("broken dir");
    fs::copy(
        classes.join("demo/BodyFinal$1.class"),
        broken.join("BodyFinal$1.class"),
    )
    .expect("copy body class");
    let mut bytes = fs::read(classes.join("demo/BodyFinal.class")).expect("read host");
    bytes.truncate(64);
    fs::write(broken.join("BodyFinal.class"), bytes).expect("write broken host");
    let broken_dir = work.join("broken-host");
    let out = work.join("out-broken");
    let output = run(&[&broken_dir.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_exit(&output, 6);
    let stderr = stderr(&output);
    assert!(
        stderr.contains("error[EnumConstantBodyUnhosted]"),
        "{stderr}"
    );
    assert!(
        stderr.contains("is not a usable class of the input unit"),
        "the message must not claim the host is absent or writable:\n{stderr}"
    );
    assert!(
        !stderr.contains("error[LocalClassUnhosted]"),
        "a constant body is never a local class:\n{stderr}"
    );
}

fn assert_unhosted_stderr(output: &Output) {
    assert_exit(output, 6);
    let stderr = stderr(output);
    assert!(
        stderr.contains("error[EnumConstantBodyUnhosted]"),
        "{stderr}"
    );
    assert!(
        stderr.contains("is not a usable class of the input unit"),
        "the host enum is absent, so the message must say so:\n{stderr}"
    );
    assert!(
        !stderr.contains("error[LocalClassUnhosted]"),
        "a constant body is never a local class:\n{stderr}"
    );
    assert_eq!(
        summary_line(&stderr).trim(),
        "kurisu: summary: candidates=1 files=0 failed=1 skipped=0 placeholders=0 degraded=0"
    );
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
