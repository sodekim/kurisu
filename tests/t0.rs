//! T0 fixture harness: javac 8 -> run -> decompile -> javac 8 -> run -> diff.
//!
//! A missing JDK 8 is a test failure, never a skip (spec §9.2/§9.6).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kurisu::PassId;
use serde::Deserialize;

mod support;

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    case: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    kind: String,
    src: String,
    main: Option<String>,
    stdout: Option<String>,
    exit: i32,
    code: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    /// Compile the fixture with `-g` (the default) or with `-g:none`. A frame's
    /// array descriptor only reaches the output when there is no
    /// `LocalVariableTable` to override it (ADR 0031), so `P23` needs the
    /// no-debug build. The field is additive: absent means `-g`, and the
    /// manifest schema stays 2.
    #[serde(default = "default_true")]
    debug: bool,
}

fn default_true() -> bool {
    true
}

#[test]
fn t0_fixtures() {
    let javac = support::jdk_tool("javac");
    let java = support::jdk_tool("java");
    support::verify_jdk8(&javac);

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures = root.join("tests/fixtures");
    let manifest_path = fixtures.join("manifest.toml");
    let text = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", manifest_path.display()));
    let manifest: Manifest = toml::from_str(&text)
        .unwrap_or_else(|error| panic!("invalid {}: {error}", manifest_path.display()));
    assert_eq!(manifest.schema, 2, "unsupported fixture schema");
    assert!(!manifest.case.is_empty(), "fixture manifest is empty");

    let bin = env!("CARGO_BIN_EXE_kurisu");
    let work_root = root.join("target/t0");
    let _ = fs::remove_dir_all(&work_root);

    let mut seen = std::collections::BTreeSet::new();
    for case in &manifest.case {
        assert!(
            seen.insert(case.name.clone()),
            "duplicate fixture case {}",
            case.name
        );
        assert!(
            matches!(case.kind.as_str(), "semantic" | "reject" | "classfail"),
            "{}: unknown kind {}",
            case.name,
            case.kind
        );
        let source = fixtures.join(&case.src);
        assert!(
            source.is_file(),
            "{}: missing source {}",
            case.name,
            source.display()
        );
        match case.kind.as_str() {
            "semantic" => {
                assert!(
                    case.main.is_some(),
                    "{}: semantic case needs main",
                    case.name
                );
                assert!(
                    case.stdout.is_some(),
                    "{}: semantic case needs stdout",
                    case.name
                );
                assert_eq!(
                    case.exit, 0,
                    "{}: semantic case must expect exit 0",
                    case.name
                );
            }
            "reject" => {
                assert_eq!(
                    case.exit, 4,
                    "{}: reject case must expect exit 4",
                    case.name
                );
                assert!(
                    case.code.as_deref().is_some_and(|code| !code.is_empty()),
                    "{}: reject case needs code",
                    case.name
                );
            }
            "classfail" => {
                assert_eq!(
                    case.exit, 5,
                    "{}: classfail case must expect exit 5",
                    case.name
                );
            }
            _ => unreachable!(),
        }
    }

    for case in &manifest.case {
        let work = work_root.join(&case.name);
        match case.kind.as_str() {
            "semantic" => run_semantic(case, &fixtures, &work, &javac, &java, bin),
            "reject" => run_reject(case, &fixtures, &work, bin),
            "classfail" => run_classfail(case, &fixtures, &work, bin),
            _ => unreachable!(),
        }
    }
}

fn run_semantic(case: &Case, fixtures: &Path, work: &Path, javac: &Path, java: &Path, bin: &str) {
    let source = fixtures.join(&case.src);
    let classes = work.join("classes");
    let deps = work.join("deps");
    let recompiled = work.join("recompiled");
    let decoded = work.join("decoded");
    let decoded_again = work.join("decoded-again");
    for dir in [&classes, &deps, &recompiled, &decoded, &decoded_again] {
        fs::create_dir_all(dir).unwrap_or_else(|error| {
            panic!("{}: cannot create {}: {error}", case.name, dir.display())
        });
    }
    let output = Command::new(javac)
        .args([
            "-J-Duser.language=en",
            "-encoding",
            "UTF-8",
            debug_flag(case),
            "-d",
        ])
        .arg(&classes)
        .arg(&source)
        .output()
        .unwrap_or_else(|error| panic!("{}: cannot run javac: {error}", case.name));
    assert!(
        output.status.success(),
        "{}: javac failed:\n{}",
        case.name,
        String::from_utf8_lossy(&output.stderr)
    );

    let main = case.main.as_deref().unwrap_or_default();
    // The recompile classpath holds every class outside the input unit:
    // `Root.class` and `Root$*.class` would duplicate the generated sources.
    copy_dependencies(&classes, &deps, main, &case.name);
    let classpath = support::join_classpath(&[recompiled.clone(), deps.clone()]);
    let original = support::run_java(java, &classes, main);
    let expected = fs::read_to_string(fixtures.join(case.stdout.as_deref().unwrap_or_default()))
        .unwrap_or_else(|error| panic!("{}: cannot read expected stdout: {error}", case.name));
    assert_eq!(
        support::normalize(&original),
        support::normalize(&expected),
        "{}: original class output differs from expected.txt",
        case.name
    );

    let class_file = classes.join(main.replace('.', "/")).with_extension("class");
    let first = Command::new(bin)
        .args(&case.args)
        .arg(&class_file)
        .arg("-o")
        .arg(&decoded)
        .output()
        .unwrap_or_else(|error| panic!("{}: cannot run kurisu: {error}", case.name));
    assert_eq!(
        first.status.code(),
        Some(case.exit),
        "{}: kurisu exit {expected:?}\nstdout:\n{}\nstderr:\n{}",
        case.name,
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr),
        expected = case.exit
    );
    assert!(
        first.stdout.is_empty(),
        "{}: -o must keep stdout empty",
        case.name
    );

    let package = main.rsplit_once('.').map(|(package, _)| package);
    let root = unit_root(main);
    let root = root.rsplit('.').next().unwrap_or(&root);
    let generated = match package {
        Some(package) => decoded
            .join(package.replace('.', "/"))
            .join(format!("{root}.java")),
        None => decoded.join(format!("{root}.java")),
    };
    assert!(
        generated.is_file(),
        "{}: expected generated file {}",
        case.name,
        generated.display()
    );
    let generated_text = fs::read_to_string(&generated)
        .unwrap_or_else(|error| panic!("{}: cannot read generated source: {error}", case.name));
    assert!(
        generated_text.ends_with('\n') && !generated_text.ends_with("\n\n"),
        "{}: generated source must end with exactly one LF",
        case.name
    );
    // ADR 0031 decision one: no array descriptor may reach the source text.
    for word in ["[I", "[Ljava"] {
        assert!(
            !generated_text.contains(word),
            "{}: generated source contains the array descriptor {word}:\n{generated_text}",
            case.name
        );
    }

    let compile = Command::new(javac)
        .args(["-J-Duser.language=en", "-encoding", "UTF-8", "-d"])
        .arg(&recompiled)
        .args(["-cp"])
        .arg(&deps)
        .arg(&generated)
        .output()
        .unwrap_or_else(|error| panic!("{}: cannot recompile: {error}", case.name));
    assert!(
        compile.status.success(),
        "{}: generated source failed javac 8:\n{}\n--- source ---\n{}",
        case.name,
        String::from_utf8_lossy(&compile.stderr),
        generated_text
    );

    let decompiled = support::run_java_paths(java, &classpath, main);
    assert_eq!(
        support::normalize(&original),
        support::normalize(&decompiled),
        "{}: recompiled output differs from the original class",
        case.name
    );

    let second = Command::new(bin)
        .args(&case.args)
        .arg(&class_file)
        .arg("-o")
        .arg(&decoded_again)
        .output()
        .unwrap_or_else(|error| panic!("{}: cannot run kurisu twice: {error}", case.name));
    assert_eq!(
        second.status.code(),
        Some(case.exit),
        "{}: second run",
        case.name
    );
    let generated_again = match package {
        Some(package) => decoded_again
            .join(package.replace('.', "/"))
            .join(format!("{root}.java")),
        None => decoded_again.join(format!("{root}.java")),
    };
    let again = fs::read_to_string(&generated_again)
        .unwrap_or_else(|error| panic!("{}: cannot read second source: {error}", case.name));
    assert_eq!(
        generated_text, again,
        "{}: two runs must be byte-identical",
        case.name
    );

    for kind in ["cfg", "values", "region", "body"] {
        let first = run_dump(bin, &class_file, kind, None, &case.args);
        assert_eq!(
            first.status.code(),
            Some(0),
            "{}: --dump={kind}\n{}",
            case.name,
            String::from_utf8_lossy(&first.stderr)
        );
        let text = String::from_utf8_lossy(&first.stdout).into_owned();
        assert!(
            !text.is_empty(),
            "{}: --dump={kind} produced no output",
            case.name
        );
        assert!(
            text.ends_with('\n') && !text.ends_with("\n\n"),
            "{}: --dump={kind} must end with exactly one LF",
            case.name
        );
        for marker in ["error[", "warn["] {
            assert!(
                !text.contains(marker),
                "{}: --dump={kind} must not contain diagnostic text {marker}",
                case.name
            );
        }
        let second = run_dump(bin, &class_file, kind, None, &case.args);
        assert_eq!(
            text,
            String::from_utf8_lossy(&second.stdout),
            "{}: --dump={kind} must be deterministic",
            case.name
        );
    }

    for pass in PassId::ALL {
        let after = run_dump(bin, &class_file, "body", Some(pass.name()), &case.args);
        assert_eq!(
            after.status.code(),
            Some(0),
            "{}: --dump-after={} failed: {}",
            case.name,
            pass.name(),
            String::from_utf8_lossy(&after.stderr)
        );
        let first = String::from_utf8_lossy(&after.stdout).into_owned();
        assert!(
            first.contains("body "),
            "{}: --dump-after={} produced no body",
            case.name,
            pass.name()
        );
        let second = run_dump(bin, &class_file, "body", Some(pass.name()), &case.args);
        assert_eq!(
            first,
            String::from_utf8_lossy(&second.stdout),
            "{}: --dump-after={} must be deterministic",
            case.name,
            pass.name()
        );
    }

    let usage = Command::new(bin)
        .arg("--dump=cfg")
        .arg("-o")
        .arg(&decoded)
        .arg(&class_file)
        .output()
        .unwrap_or_else(|error| panic!("{}: cannot run kurisu: {error}", case.name));
    assert_eq!(
        usage.status.code(),
        Some(2),
        "{}: --dump with -o must be a usage error",
        case.name
    );
}

fn debug_flag(case: &Case) -> &'static str {
    if case.debug {
        "-g"
    } else {
        "-g:none"
    }
}

fn run_dump(
    bin: &str,
    class_file: &Path,
    kind: &str,
    after: Option<&str>,
    args: &[String],
) -> Output {
    let mut command = Command::new(bin);
    command.args(args);
    command.arg(format!("--dump={kind}"));
    if let Some(pass) = after {
        command.arg(format!("--dump-after={pass}"));
    }
    command
        .arg(class_file)
        .output()
        .unwrap_or_else(|error| panic!("cannot run kurisu dump: {error}"))
}

fn run_reject(case: &Case, fixtures: &Path, work: &Path, bin: &str) {
    let (class_file, _) = compile_single(case, fixtures, work, "reject");
    let output = Command::new(bin)
        .args(&case.args)
        .arg(&class_file)
        .output()
        .unwrap_or_else(|error| panic!("{}: cannot run kurisu: {error}", case.name));
    assert_eq!(output.status.code(), Some(case.exit), "{}: exit", case.name);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let code = case.code.as_deref().unwrap_or_default();
    assert!(
        stderr.contains(&format!("[{code}]")),
        "{}: stderr does not contain [{code}]:\n{stderr}",
        case.name
    );

    // A dump replaces source output but not diagnostics: stdout stays dump
    // text, stderr keeps the stable line.
    let dump = Command::new(bin)
        .args(&case.args)
        .arg("--dump=body")
        .arg(&class_file)
        .output()
        .unwrap_or_else(|error| panic!("{}: cannot run kurisu dump: {error}", case.name));
    assert_eq!(
        dump.status.code(),
        Some(case.exit),
        "{}: --dump=body exit",
        case.name
    );
    let text = String::from_utf8_lossy(&dump.stdout);
    assert!(
        text.ends_with('\n') && !text.ends_with("\n\n"),
        "{}: --dump=body must end with exactly one LF",
        case.name
    );
    for marker in ["error[", "warn["] {
        assert!(
            !text.contains(marker),
            "{}: --dump=body must not contain diagnostic text {marker}",
            case.name
        );
    }
    let dump_stderr = String::from_utf8_lossy(&dump.stderr);
    assert!(
        dump_stderr.contains(&format!("[{code}]")),
        "{}: dump stderr does not contain [{code}]:\n{dump_stderr}",
        case.name
    );
}

fn run_classfail(case: &Case, fixtures: &Path, work: &Path, bin: &str) {
    let (class_file, _) = compile_single(case, fixtures, work, "classfail");
    let output = Command::new(bin)
        .args(&case.args)
        .arg(&class_file)
        .output()
        .unwrap_or_else(|error| panic!("{}: cannot run kurisu: {error}", case.name));
    assert_eq!(output.status.code(), Some(case.exit), "{}: exit", case.name);
    assert!(
        output.stdout.is_empty(),
        "{}: class-level failure must not write stdout",
        case.name
    );
}

fn compile_single(case: &Case, fixtures: &Path, work: &Path, label: &str) -> (PathBuf, PathBuf) {
    let javac = support::jdk_tool("javac");
    support::verify_jdk8(&javac);
    let source = fixtures.join(&case.src);
    let classes = work.join(format!("classes-{label}"));
    fs::create_dir_all(&classes).unwrap_or_else(|error| {
        panic!(
            "{}: cannot create {}: {error}",
            case.name,
            classes.display()
        )
    });
    let output = Command::new(&javac)
        .args([
            "-J-Duser.language=en",
            "-encoding",
            "UTF-8",
            debug_flag(case),
            "-d",
        ])
        .arg(&classes)
        .arg(&source)
        .output()
        .unwrap_or_else(|error| panic!("{}: cannot run javac: {error}", case.name));
    assert!(
        output.status.success(),
        "{}: javac failed:\n{}",
        case.name,
        String::from_utf8_lossy(&output.stderr)
    );
    let main = case.main.clone().unwrap_or_else(|| {
        source
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    });
    let class_file = classes.join(main.replace('.', "/")).with_extension("class");
    (class_file, classes)
}

fn copy_dependencies(classes: &Path, deps: &Path, main: &str, case: &str) {
    let root = unit_root(main).replace('.', "/");
    let mut pending = vec![classes.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = fs::read_dir(&dir)
            .unwrap_or_else(|error| panic!("{case}: cannot read {}: {error}", dir.display()));
        for entry in entries {
            let entry = entry.unwrap_or_else(|error| panic!("{case}: {error}"));
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("class") {
                continue;
            }
            let relative = path.strip_prefix(classes).unwrap_or_else(|_| {
                panic!("{case}: {} escaped {}", path.display(), classes.display())
            });
            let stem = relative.with_extension("");
            let stem = stem.to_string_lossy().replace('\\', "/");
            if stem == root
                || stem
                    .strip_prefix(&root)
                    .is_some_and(|rest| rest.starts_with('$'))
            {
                continue;
            }
            let target = deps.join(relative);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).unwrap_or_else(|error| {
                    panic!("{case}: cannot create {}: {error}", parent.display())
                });
            }
            fs::copy(&path, &target).unwrap_or_else(|error| {
                panic!(
                    "{case}: cannot copy {} to {}: {error}",
                    path.display(),
                    target.display()
                )
            });
        }
    }
}

/// The output unit's root class. For a member-class input (`Outer$Inner`) the
/// emitted file is `Outer.java` and `Outer`/`Outer$*` stay out of the
/// recompile classpath; a top-level input is its own root.
fn unit_root(main: &str) -> String {
    match main.rsplit_once('.') {
        Some((package, simple)) => {
            format!("{package}.{}", simple.split('$').next().unwrap_or(simple))
        }
        None => main.split('$').next().unwrap_or(main).to_string(),
    }
}

/// P27 (ADR 0030 §3): the class-level step makes `assert` visible through
/// `--dump=body` and the emitted source, while `--dump-after` stays on the
/// desugared guard and the pass registry keeps its v0.2 value set.
#[test]
fn p27_assert_statement_restores_assert() {
    let javac = support::jdk_tool("javac");
    support::verify_jdk8(&javac);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures = root.join("tests/fixtures");
    let work = root.join("target/t0-p27");
    let _ = fs::remove_dir_all(&work);
    let classes = work.join("classes");
    let decoded = work.join("decoded");
    for dir in [&classes, &decoded] {
        fs::create_dir_all(dir)
            .unwrap_or_else(|error| panic!("cannot create {}: {error}", dir.display()));
    }
    let source = fixtures.join("java/AssertStatement/AssertStatement.java");
    let compile = Command::new(&javac)
        .args(["-J-Duser.language=en", "-encoding", "UTF-8", "-g", "-d"])
        .arg(&classes)
        .arg(&source)
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        compile.status.success(),
        "javac failed:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let class_file = classes.join("demo/AssertStatement.class");
    let bin = env!("CARGO_BIN_EXE_kurisu");

    let body = Command::new(bin)
        .args(["--dump=body"])
        .arg(&class_file)
        .output()
        .unwrap_or_else(|error| panic!("cannot run kurisu dump: {error}"));
    assert_eq!(
        body.status.code(),
        Some(0),
        "--dump=body failed:\n{}",
        String::from_utf8_lossy(&body.stderr)
    );
    let body_text = String::from_utf8_lossy(&body.stdout).into_owned();
    let assert_lines: Vec<&str> = body_text
        .lines()
        .filter(|line| line.trim_start().starts_with("assert"))
        .filter(|line| !line.contains("$assertionsDisabled"))
        .collect();
    assert!(
        !assert_lines.is_empty(),
        "--dump=body must contain assert statements:\n{body_text}"
    );
    assert!(
        !body_text.contains("$assertionsDisabled"),
        "--dump=body must not keep the synthetic assert field:\n{body_text}"
    );

    let after = Command::new(bin)
        .args(["--dump=body", "--dump-after=compound_assign"])
        .arg(&class_file)
        .output()
        .unwrap_or_else(|error| panic!("cannot run kurisu --dump-after: {error}"));
    assert_eq!(
        after.status.code(),
        Some(0),
        "--dump-after failed:\n{}",
        String::from_utf8_lossy(&after.stderr)
    );
    let after_text = String::from_utf8_lossy(&after.stdout).into_owned();
    assert!(
        after_text.contains("$assertionsDisabled"),
        "--dump-after must keep the desugared guard:\n{after_text}"
    );
    assert!(
        !after_text
            .lines()
            .any(|line| line.trim_start().starts_with("assert")),
        "--dump-after must not contain assert statements:\n{after_text}"
    );

    let unknown = Command::new(bin)
        .args(["--dump=body", "--dump-after=assert"])
        .arg(&class_file)
        .output()
        .unwrap_or_else(|error| panic!("cannot run kurisu --dump-after=assert: {error}"));
    assert_eq!(
        unknown.status.code(),
        Some(2),
        "assert is not a PassId; --dump-after=assert must be a usage error"
    );

    let emitted = Command::new(bin)
        .arg(&class_file)
        .arg("-o")
        .arg(&decoded)
        .output()
        .unwrap_or_else(|error| panic!("cannot run kurisu: {error}"));
    assert_eq!(
        emitted.status.code(),
        Some(0),
        "kurisu failed:\n{}",
        String::from_utf8_lossy(&emitted.stderr)
    );
    let generated = fs::read_to_string(decoded.join("demo/AssertStatement.java"))
        .unwrap_or_else(|error| panic!("cannot read generated source: {error}"));
    assert!(
        generated.contains("assert "),
        "generated source must contain assert:\n{generated}"
    );
    assert!(
        !generated.contains("$assertionsDisabled"),
        "generated source must drop the synthetic field:\n{generated}"
    );
}
