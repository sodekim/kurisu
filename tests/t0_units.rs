//! T0 cross-classfile matrix (ADR 0027, spec §9.2).
//!
//! One `[[unit]]` row is one input unit plus a set of assertions. The tiers are
//! fixed by the exit code (ADR 0027 §3):
//!
//! - **0 / 4**: exit code, empty stdout, diagnostic multiset, summary, the
//!   whole-tree recompile gate (ADR 0019 §2–§5) and — when the row declares
//!   `stdout` — the `B|` sequence of the original *and* the recompiled run;
//! - **6 / 7**: exit code, empty stdout, diagnostics, summary, the exact output
//!   file set, and no recompile (an incomplete tree is not a recompile object);
//! - **3**: exit code, empty stdout, diagnostics, **no** summary, no output tree;
//! - **2**: exit code, empty stdout, no summary.
//!
//! Only `severity[Code]` is locked; `stage`, `subject`, the message and the line
//! order are implementation details (ADR 0027 §5). A missing JDK 8 is a failure,
//! never a skip (spec §9.6).

use std::any::Any;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

mod support;
use support::units::{self, materialize_mutated, Mutation, Unit, Variant};

/// The 29 positive + 23 negative rows of ADR 0027 §6 / ADR 0036 §2, in
/// declaration order (52 units; the six single-class [[case]] rows P22-P27
/// complete the 58 numbered matrix entries).
const MATRIX: &[&str] = &[
    // Positive (exit 0/4).
    "FoldLocal",
    "FoldAnon",
    "FoldMember",
    "AccessorInline",
    "AccessorKept",
    "EnumSwitchCross",
    "EnumBodySwitch",
    "LocalInLambda",
    "CaptureUnused",
    "CpExternal",
    "CpExternalNoCp",
    "JarTree",
    "Placeholder",
    "EnumSwitchDegraded",
    "DupEntry",
    "Misplaced",
    "MultiRelease",
    "UnsupportedEntry",
    "ExtraEntries",
    "InnerSuper",
    "CompareWide",
    "StaticInitDropped",
    "AnonInnerBase",
    "OuterLevels",
    // M4, family F: `@Override` existence query and printing (ADR 0030 §5).
    "OverrideShape",
    // M3, family D: the `$` source-spelling rule (ADR 0033).
    "DollarNames",
    // M3, family E: standalone self-containment (ADR 0035).
    "SelfContainedLocal",
    "SelfContainedInlinedAnon",
    "SelfContainedStaticInit",
    // Negative / abnormal (exit 2/3/6/7).
    "NoSuchPath",
    "EmptyUnit",
    "BadZip",
    "CpInvalid",
    "CpIsFile",
    "OutRootFail",
    "OnlySynthetic",
    "OnlyHolder",
    "MissingHostMember",
    "MissingHostLocal",
    "EnumBodyUnhosted",
    "Version53",
    "Truncated",
    "Cascade",
    "AllVersion53",
    "WriteDirSquat",
    "DirNoOut",
    "DirDump",
    "CpNoValue",
    "AnonInnerBaseAccessor",
    "StandaloneNotSelfContained",
    "SelfContainedHostPlaceholder",
    "SelfContainedMultiUse",
];

/// The summary keys, in the one order the contract fixes (ADR 0017 §3).
const SUMMARY_KEYS: [&str; 6] = [
    "candidates",
    "files",
    "failed",
    "skipped",
    "placeholders",
    "degraded",
];

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    #[serde(default)]
    unit: Vec<Case>,
}

/// One `[[unit]]` declaration (ADR 0027 §2).
#[derive(Deserialize)]
struct Case {
    name: String,
    unit: Option<String>,
    input: Option<String>,
    via: Option<String>,
    classpath: Option<String>,
    #[serde(default = "default_out")]
    out: bool,
    main: Option<String>,
    stdout: Option<String>,
    identity: Option<String>,
    exit: i32,
    outputs: Option<Vec<String>>,
    diagnostics: Option<Vec<String>>,
    summary: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    prepare: Vec<String>,
    #[serde(default)]
    mutate: Option<Mutation>,
}

fn default_out() -> bool {
    true
}

#[test]
fn t0_unit_matrix() {
    let javac = support::javac8();
    let java = support::java8();
    support::verify_jdk8(&javac);

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures = root.join("tests/fixtures");
    let manifest_path = fixtures.join("manifest.toml");
    let text = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", manifest_path.display()));
    let manifest: Manifest = toml::from_str(&text)
        .unwrap_or_else(|error| panic!("invalid {}: {error}", manifest_path.display()));
    assert_eq!(manifest.schema, 2, "unsupported fixture schema");

    // The declaration set *is* the matrix: an added, dropped, renamed or
    // reordered row is a reviewed contract change, not a silent edit.
    let declared: Vec<&str> = manifest
        .unit
        .iter()
        .map(|case| case.name.as_str())
        .collect();
    assert_eq!(
        declared, MATRIX,
        "tests/fixtures/manifest.toml [[unit]] must be exactly ADR 0027 §6"
    );
    validate_cases(&manifest.unit, &fixtures);

    let work_root = root.join("target/t0-units");
    let _ = fs::remove_dir_all(&work_root);
    fs::create_dir_all(&work_root)
        .unwrap_or_else(|error| panic!("cannot create {}: {error}", work_root.display()));

    // One failing row must not hide the other 35: run every case, then fail once
    // with the whole list. The default hook would print each caught panic.
    let hook = panic::take_hook();
    panic::set_hook(Box::new(|_| {}));
    let mut failures = Vec::new();
    for case in &manifest.unit {
        let work = work_root.join(&case.name);
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            run_case(case, &fixtures, &work, &javac, &java)
        }));
        match outcome {
            Ok(()) => println!("ok   {}", case.name),
            Err(payload) => {
                failures.push(format!("{}:\n{}", case.name, panic_message(&*payload)));
            }
        }
    }
    panic::set_hook(hook);

    assert!(
        failures.is_empty(),
        "{} of {} T0 unit cases failed:\n\n{}",
        failures.len(),
        manifest.unit.len(),
        failures.join("\n\n")
    );
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else {
        "panicked with a non-string payload".to_string()
    }
}

/// Reject a malformed declaration before anything is materialized: the tier
/// rules of ADR 0027 §2/§3 are part of the matrix, not of the runner.
fn validate_cases(cases: &[Case], fixtures: &Path) {
    let mut seen = std::collections::BTreeSet::new();
    for case in cases {
        let name = &case.name;
        assert!(seen.insert(name.clone()), "duplicate unit case {name}");
        assert!(
            case.unit.is_some() != case.input.is_some(),
            "{name}: exactly one of `unit` and `input` is required"
        );
        if let Some(via) = &case.via {
            assert!(
                matches!(via.as_str(), "dir" | "jar"),
                "{name}: unknown via {via:?}: dir|jar"
            );
        }
        if let Some(classpath) = &case.classpath {
            assert!(
                matches!(classpath.as_str(), "unit" | "none"),
                "{name}: unknown classpath {classpath:?}: unit|none"
            );
        }
        assert!(
            matches!(case.exit, 0 | 2 | 3 | 4 | 6 | 7),
            "{name}: unsupported exit code {}",
            case.exit
        );
        match case.exit {
            2 => assert!(case.outputs.is_none(), "{name}: exit 2 declares no outputs"),
            3 | 6 | 7 => assert!(
                case.outputs.is_some(),
                "{name}: exit {} must declare outputs",
                case.exit
            ),
            _ => {}
        }
        assert!(
            case.main.is_none() || case.stdout.is_some(),
            "{name}: `main` needs a `stdout` behaviour file"
        );
        if case.stdout.is_some() {
            assert!(
                case.unit.is_some(),
                "{name}: a behaviour case needs a unit fixture"
            );
        }
        // Declaration coupling (ADR 0019 §6.2): a case whose diagnostics name
        // a standalone fallback shape must declare an identity group.
        let standalone = case
            .diagnostics
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .any(|entry| is_standalone_diag(entry));
        if standalone {
            assert!(
                case.identity.is_some(),
                "{name}: a standalone fallback diagnostic requires an identity group (ADR 0019 §6.2)"
            );
        }
        if case.identity.is_some() {
            assert!(
                case.stdout.is_some(),
                "{name}: the identity group rides on a behaviour case"
            );
        }
        if let Some(stdout) = &case.stdout {
            let path = fixtures.join(stdout);
            let text = fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{name}: cannot read {}: {error}", path.display()));
            assert!(
                !text.is_empty() && text.lines().all(|line| line.starts_with("B|")),
                "{name}: {} holds only `B|` behaviour lines",
                path.display()
            );
        }
        if let Some(identity) = &case.identity {
            let path = fixtures.join(identity);
            let text = fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{name}: cannot read {}: {error}", path.display()));
            assert!(
                !text.is_empty()
                    && text
                        .lines()
                        .all(|line| line.starts_with("N|") || line.starts_with("R|")),
                "{name}: {} holds only `N|`/`R|` identity lines",
                path.display()
            );
            validate_identity_group(name, &text, &path);
        }
        if let Some(summary) = &case.summary {
            assert!(
                summary_shape(summary),
                "{name}: declared summary {summary:?} is not \
                 `candidates=<n> files=<n> failed=<n> skipped=<n> placeholders=<n> degraded=<n>`"
            );
        }
    }
}

/// The four standalone fallback codes of ADR 0019 §6.1: naming any of them in
/// `diagnostics` couples the case to an identity group (ADR 0019 §6.2).
const STANDALONE_CODES: [&str; 4] = [
    "AnonymousShapeDiverged",
    "LocalAnonEscaped",
    "LocalClassHostFailed",
    "LocalClassInLambda",
];

fn is_standalone_diag(entry: &str) -> bool {
    let Some(open) = entry.find('[') else {
        return false;
    };
    let Some(code) = entry
        .get(open + 1..)
        .and_then(|rest| rest.strip_suffix(']'))
    else {
        return false;
    };
    STANDALONE_CODES.contains(&code)
}

/// The identity group pins `N|`, `top`, `anonymous`, `local`, `simple`, and
/// adds `outer`/`outerSynthetic` together when the fallback class keeps a
/// `this$k` field (ADR 0019 §6.2).
fn validate_identity_group(name: &str, text: &str, path: &Path) {
    assert!(
        text.lines().any(|line| line.starts_with("N|")),
        "{name}: {} must pin an `N|` line",
        path.display()
    );
    let mut keys = std::collections::BTreeSet::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("R|") {
            let Some((key, value)) = rest.split_once('=') else {
                panic!("{name}: {}: `R|` line has no `=`: {line:?}", path.display());
            };
            assert!(
                !value.is_empty(),
                "{name}: {}: empty value in {line:?}",
                path.display()
            );
            assert!(
                keys.insert(key.to_string()),
                "{name}: {}: duplicate `R|{key}`",
                path.display()
            );
        }
    }
    for required in ["top", "anonymous", "local", "simple"] {
        assert!(
            keys.contains(required),
            "{name}: {} must pin `R|{required}=`",
            path.display()
        );
    }
    assert_eq!(
        keys.contains("outer"),
        keys.contains("outerSynthetic"),
        "{name}: {} pins `outer` and `outerSynthetic` together",
        path.display()
    );
    for key in &keys {
        assert!(
            matches!(
                key.as_str(),
                "top" | "anonymous" | "local" | "simple" | "outer" | "outerSynthetic"
            ),
            "{name}: {} pins an unpinned identity field {key:?}",
            path.display()
        );
    }
}

/// Everything one case needs, resolved once the unit is materialized.
struct Paths {
    work: PathBuf,
    out: PathBuf,
    classes: Option<PathBuf>,
    /// Compiled `lib/` entries; empty when the fixture has no `lib`.
    classpath: Vec<PathBuf>,
}

fn run_case(case: &Case, fixtures: &Path, work: &Path, javac: &Path, java: &Path) {
    let name = &case.name;
    let variant = Variant::parse(case.via.as_deref().unwrap_or("dir"))
        .unwrap_or_else(|| panic!("{name}: unknown via {:?}", case.via));
    let unit = case.unit.as_deref().map(|dir| {
        let fixture = Path::new(dir)
            .file_name()
            .unwrap_or_else(|| panic!("{name}: unit {dir:?} has no fixture name"))
            .to_string_lossy()
            .into_owned();
        materialize_mutated(
            &fixture,
            work,
            variant,
            case.mutate.as_ref().unwrap_or(&Mutation::default()),
        )
    });

    let paths = Paths {
        work: work.to_path_buf(),
        out: work.join("out"),
        classes: unit.as_ref().map(|unit| unit.classes.clone()),
        classpath: unit
            .as_ref()
            .map(|unit| unit.classpath.clone())
            .unwrap_or_default(),
    };
    // `input` is a literal path (ADR 0027 §2: "path itself must not exist"), but
    // its placeholders still refer to the materialized unit.
    let input = match (case.input.as_deref(), &unit) {
        (Some(text), _) => PathBuf::from(substitute(name, text, &paths)),
        (None, Some(unit)) => unit.input(variant).to_path_buf(),
        (None, None) => unreachable!("a case has one of unit and input"),
    };

    fs::create_dir_all(work)
        .unwrap_or_else(|error| panic!("{name}: cannot create {}: {error}", work.display()));
    for prepare in &case.prepare {
        prepare_path(name, prepare, &paths);
    }

    let mut args: Vec<OsString> = Vec::new();
    if case.classpath.as_deref().unwrap_or("unit") == "unit" {
        for entry in &paths.classpath {
            args.push(OsString::from("-cp"));
            args.push(entry.clone().into_os_string());
        }
    }
    for argument in &case.args {
        args.push(OsString::from(substitute(name, argument, &paths)));
    }
    args.push(input.clone().into_os_string());
    if case.out && !args_declare_out(&case.args) {
        args.push(OsString::from("-o"));
        args.push(paths.out.clone().into_os_string());
    }
    let borrowed: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    let output = units::run_cli(&borrowed);
    let stderr = support::normalize(&String::from_utf8_lossy(&output.stderr));
    let stdout = support::normalize(&String::from_utf8_lossy(&output.stdout));

    assert_eq!(
        output.status.code(),
        Some(case.exit),
        "{name}: kurisu {args:?}\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.is_empty(),
        "{name}: a batch never writes stdout:\n{stdout}"
    );
    assert!(
        !stderr.contains("kurisu: internal error (panic)"),
        "{name}: internal panic\n{stderr}"
    );

    // Diagnostics: only the `severity[Code]` multiset is contract (ADR 0027 §5).
    if let Some(expected) = &case.diagnostics {
        let mut expected = expected.clone();
        expected.sort();
        let mut actual = diagnostic_multiset(&stderr);
        actual.sort();
        assert_eq!(
            actual, expected,
            "{name}: diagnostic multiset differs\nstderr:\n{stderr}"
        );
    }

    // Outputs: the exact set when declared; 2/3 must leave no tree at all.
    if let Some(expected) = &case.outputs {
        let mut expected = expected.clone();
        expected.sort();
        assert_eq!(
            units::relative_files(&paths.out),
            expected,
            "{name}: output file set differs"
        );
    }
    if matches!(case.exit, 2 | 3) {
        assert!(
            units::relative_files(&paths.out).is_empty(),
            "{name}: exit {} writes no output tree",
            case.exit
        );
    }

    // Summary: shape always, exact values only when declared.
    let summaries: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("kurisu: summary: "))
        .collect();
    match case.exit {
        0 | 4 | 6 | 7 => {
            assert_eq!(
                summaries.len(),
                1,
                "{name}: exactly one summary line, stderr:\n{stderr}"
            );
            let fields = summaries[0]
                .strip_prefix("kurisu: summary: ")
                .expect("the prefix was matched");
            assert!(
                summary_shape(fields),
                "{name}: summary line shape is wrong: {fields:?}"
            );
            // Visible with `--nocapture`: the first run's values are what the
            // manifest's `summary` fields are filled from (ADR 0027 §5).
            println!("summary {name}: {fields}");
            if let Some(expected) = &case.summary {
                assert_eq!(
                    fields, expected,
                    "{name}: summary differs from the declared values"
                );
            }
        }
        2 | 3 => assert!(
            summaries.is_empty(),
            "{name}: exit {} has no summary line, stderr:\n{stderr}",
            case.exit
        ),
        other => panic!("{name}: unsupported exit {other}"),
    }

    match case.exit {
        0 | 4 => {
            let unit = unit.as_ref().expect("0/4 cases declare a unit");
            let recompiled = recompile_gate(case, unit, &paths, javac);
            behaviour_gate(case, unit, &paths, &recompiled, java, fixtures);
        }
        6 | 7 => {}
        _ => {}
    }
}

/// `{work}`, `{out}`, `{classes}` and `{lib}` (ADR 0027 §2).
fn substitute(name: &str, text: &str, paths: &Paths) -> String {
    let mut value = text
        .replace("{work}", &slash(&paths.work))
        .replace("{out}", &slash(&paths.out));
    if let Some(classes) = &paths.classes {
        value = value.replace("{classes}", &slash(classes));
    }
    if value.contains("{lib}") {
        let lib = paths
            .classpath
            .first()
            .unwrap_or_else(|| panic!("{name}: {{lib}} used by a unit without lib/"));
        value = value.replace("{lib}", &slash(lib));
    }
    if value.contains('{') || value.contains('}') {
        panic!("{name}: unknown placeholder in {text:?}");
    }
    value
}

fn slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn args_declare_out(args: &[String]) -> bool {
    args.iter()
        .any(|argument| argument == "-o" || argument == "--out" || argument.starts_with("--out="))
}

/// `file:<path>` / `dir:<path>` fixtures created before the run (ADR 0027 §2).
fn prepare_path(name: &str, prepare: &str, paths: &Paths) {
    let (kind, raw) = prepare
        .split_once(':')
        .unwrap_or_else(|| panic!("{name}: prepare entry {prepare:?} needs a file:/dir: prefix"));
    let target = PathBuf::from(substitute(name, raw, paths));
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .unwrap_or_else(|error| panic!("{name}: cannot create {}: {error}", parent.display()));
    }
    match kind {
        "file" => {
            fs::write(&target, b"").unwrap_or_else(|error| {
                panic!("{name}: cannot create {}: {error}", target.display())
            });
        }
        "dir" => {
            fs::create_dir_all(&target).unwrap_or_else(|error| {
                panic!("{name}: cannot create {}: {error}", target.display())
            });
        }
        other => panic!("{name}: unknown prepare kind {other:?}: file|dir"),
    }
}

fn diagnostic_multiset(stderr: &str) -> Vec<String> {
    let mut diags = Vec::new();
    for line in stderr.lines() {
        let severity = if line.starts_with("error[") {
            "error"
        } else if line.starts_with("warn[") {
            "warn"
        } else {
            continue;
        };
        let rest = &line[severity.len() + 1..];
        let Some(end) = rest.find(']') else {
            continue;
        };
        diags.push(format!("{severity}[{}]", &rest[..end]));
    }
    diags
}

fn summary_shape(fields: &str) -> bool {
    let parts: Vec<&str> = fields.split(' ').collect();
    parts.len() == SUMMARY_KEYS.len()
        && parts.iter().zip(SUMMARY_KEYS).all(|(part, key)| {
            part.strip_prefix(key)
                .and_then(|rest| rest.strip_prefix('='))
                .is_some_and(|value| {
                    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
                })
        })
}

/// ADR 0019 §2–§3, ADR 0027 §3: one `javac` call takes the whole tree, into a
/// fresh `-d`, with the contract flags, the run's dependencies on `-cp`, an
/// empty `-sourcepath` and the source list through an `@argfile`.
fn recompile_gate(case: &Case, unit: &Unit, paths: &Paths, javac: &Path) -> PathBuf {
    let name = &case.name;
    let tree = units::read_tree(&paths.out);
    let mut sources: Vec<String> = Vec::new();
    for relative in tree.keys() {
        if relative.ends_with(".java") {
            sources.push(relative.clone());
        } else {
            panic!("{name}: the output tree holds a non-source file: {relative}");
        }
    }
    assert!(
        !sources.is_empty(),
        "{name}: a complete tree has at least one source file"
    );

    let recompiled = paths.work.join("recompiled");
    let sourcepath = paths.work.join("recompile-sourcepath");
    for dir in [&recompiled, &sourcepath] {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir)
            .unwrap_or_else(|error| panic!("{name}: cannot create {}: {error}", dir.display()));
    }
    let mut arguments = String::new();
    for relative in &sources {
        arguments.push('"');
        arguments.push_str(&slash(&paths.out.join(relative)));
        arguments.push_str("\"\n");
    }
    let arguments_file = paths.work.join("sources.args");
    fs::write(&arguments_file, arguments).unwrap_or_else(|error| {
        panic!("{name}: cannot write {}: {error}", arguments_file.display())
    });

    let mut command = Command::new(javac);
    command.args([
        "-J-Duser.language=en",
        "-encoding",
        "UTF-8",
        "-source",
        "8",
        "-target",
        "8",
        "-proc:none",
        "-implicit:none",
        "-sourcepath",
    ]);
    command.arg(&sourcepath);
    command.arg("-d").arg(&recompiled);
    if !paths.classpath.is_empty() {
        command
            .arg("-cp")
            .arg(support::join_classpath(&paths.classpath));
    }
    command.arg(format!("@{}", slash(&arguments_file)));
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{name}: cannot run {}: {error}", javac.display()));
    let stderr = support::normalize(&String::from_utf8_lossy(&output.stderr));
    assert!(
        output.status.success(),
        "{name}: the output tree must recompile as a whole\njavac:\n{stderr}"
    );

    // The input unit and the output root never join either classpath.
    let classpath: Vec<String> = paths.classpath.iter().map(|entry| slash(entry)).collect();
    for entry in &classpath {
        assert!(
            !entry.contains(&slash(&paths.out)) && !path_inside(unit, entry),
            "{name}: the recompile classpath must not contain the unit or the output root: {entry}"
        );
    }

    // ADR 0019 §4/§5 post-assertions: the top-level class of every file exists,
    // and a standalone fallback class really is a top-level class named after
    // its own file.
    for relative in &sources {
        let stem = relative.strip_suffix(".java").expect("a .java file");
        let class_file = recompiled.join(format!("{stem}.class"));
        assert!(
            class_file.is_file(),
            "{name}: missing top-level class for {relative}: {}",
            class_file.display()
        );
    }
    for relative in &sources {
        let stem = relative.strip_suffix(".java").expect("a .java file");
        let simple = stem.rsplit('/').next().unwrap_or(stem);
        if !simple.contains('$') {
            continue;
        }
        let class_file = recompiled.join(format!("{stem}.class"));
        let bytes = fs::read(&class_file).unwrap_or_else(|error| {
            panic!("{name}: cannot read {}: {error}", class_file.display())
        });
        let header = units::class_header(&bytes);
        assert!(
            !header
                .attributes
                .iter()
                .any(|attribute| attribute == "EnclosingMethod"),
            "{name}: {relative} must be a top-level class, not a local/anonymous one (attributes: {:?})",
            header.attributes
        );
        let source_name = format!("{simple}.java");
        assert_eq!(
            header.source_file.as_deref(),
            Some(source_name.as_str()),
            "{name}: {relative} must name itself in SourceFile"
        );
    }
    recompiled
}

fn path_inside(unit: &Unit, entry: &str) -> bool {
    for (_, input) in unit.inputs() {
        let input = slash(input);
        if entry.contains(&input) {
            return true;
        }
    }
    false
}

/// ADR 0019 §5 step 4, ADR 0027 §5: the unchanged `B|` surface of the original
/// unit and of the recompiled tree, plus the identity group of the recompiled
/// tree only.
fn behaviour_gate(
    case: &Case,
    unit: &Unit,
    paths: &Paths,
    recompiled: &Path,
    java: &Path,
    fixtures: &Path,
) {
    let name = &case.name;
    let Some(expected_file) = &case.stdout else {
        return; // A pure library fixture: steps 1–3 are the whole gate.
    };
    let expected_path = fixtures.join(expected_file);
    let expected: Vec<String> = fs::read_to_string(&expected_path)
        .unwrap_or_else(|error| panic!("{name}: cannot read {}: {error}", expected_path.display()))
        .lines()
        .map(str::to_string)
        .collect();

    let probe_source = fixtures.join("probes").join(format!("{}.java", unit.name));
    assert!(
        probe_source.is_file(),
        "{name}: missing probe {}",
        probe_source.display()
    );
    let probes = paths.work.join("probes");
    // The baseline is the compiled fixture, never the mutated container: a
    // relocated entry is the same class under a lying path (ADR 0027 §4), and a
    // broken entry has no behaviour to compare against in the first place.
    let baseline = unit.pristine.as_deref().unwrap_or(&unit.classes);
    let mut probe_classpath = vec![baseline.to_path_buf()];
    probe_classpath.extend(unit.classpath.iter().cloned());
    units::javac("probe", &[probe_source], &probes, &probe_classpath);

    let main = case
        .main
        .clone()
        .unwrap_or_else(|| format!("probe.{}", unit.name));
    let identity_allowed = case.identity.is_some();

    let mut original_classpath = vec![baseline.to_path_buf()];
    original_classpath.extend(unit.classpath.iter().cloned());
    original_classpath.push(probes.clone());
    let original =
        support::run_java_paths(java, &support::join_classpath(&original_classpath), &main);
    let (original_behaviour, _) = behaviour_rows(name, &original, identity_allowed, "original");
    assert_eq!(
        original_behaviour,
        expected,
        "{name}: the original unit's `B|` lines differ from {}",
        expected_path.display()
    );

    let mut recompiled_classpath = vec![recompiled.to_path_buf()];
    recompiled_classpath.extend(unit.classpath.iter().cloned());
    recompiled_classpath.push(probes);
    assert!(
        !recompiled_classpath
            .iter()
            .any(|entry| path_inside(unit, &slash(entry))),
        "{name}: the input unit path must not be on the recompiled runtime classpath"
    );
    let actual =
        support::run_java_paths(java, &support::join_classpath(&recompiled_classpath), &main);
    let (actual_behaviour, actual_identity) =
        behaviour_rows(name, &actual, identity_allowed, "recompiled");
    assert_eq!(
        actual_behaviour,
        expected,
        "{name}: the recompiled tree's `B|` lines differ from {}",
        expected_path.display()
    );

    if let Some(identity_file) = &case.identity {
        let identity_path = fixtures.join(identity_file);
        let expected: Vec<String> = fs::read_to_string(&identity_path)
            .unwrap_or_else(|error| {
                panic!("{name}: cannot read {}: {error}", identity_path.display())
            })
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(
            actual_identity,
            expected,
            "{name}: the identity group of the recompiled tree differs from {}",
            identity_path.display()
        );
    }
}

/// Split a probe's stdout into behaviour and identity lines. An undeclared
/// prefix is a fixture violation, never a line to whitelist (ADR 0019 §6).
fn behaviour_rows(
    name: &str,
    stdout: &str,
    identity_allowed: bool,
    run: &str,
) -> (Vec<String>, Vec<String>) {
    let mut behaviour = Vec::new();
    let mut identity = Vec::new();
    for line in stdout.lines() {
        if line.is_empty() {
            continue;
        }
        if line.starts_with("B|") {
            behaviour.push(line.to_string());
        } else if line.starts_with("N|") || line.starts_with("R|") {
            assert!(
                identity_allowed,
                "{name}: the {run} run printed an identity line without an identity group: {line}"
            );
            identity.push(line.to_string());
        } else {
            panic!("{name}: the {run} run printed an unprefixed line: {line:?}");
        }
    }
    (behaviour, identity)
}

/// P32 (ADR 0030 §5, ADR 0023 §9.1): `@Override` is visible on the source only
/// where the ancestor existence query is Yes; the three covered shapes print
/// it, and interface declaration classes and non-overrides stay bare.
#[test]
fn p32_override_shape_prints_yes_only() {
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/t0-p32");
    let _ = fs::remove_dir_all(&work);
    let fixture = units::materialize("OverrideShape", &work);
    let out = work.join("out");
    let mut args: Vec<OsString> = Vec::new();
    for entry in &fixture.classpath {
        args.push(OsString::from("-cp"));
        args.push(entry.clone().into_os_string());
    }
    args.push(fixture.classes.clone().into_os_string());
    args.push(OsString::from("-o"));
    args.push(out.clone().into_os_string());
    let borrowed: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    let output = units::run_cli(&borrowed);
    assert_eq!(
        output.status.code(),
        Some(0),
        "kurisu failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(out.join("demo/OverrideShape.java"))
        .unwrap_or_else(|error| panic!("cannot read generated source: {error}"));
    let lines: Vec<&str> = text.lines().collect();
    let mut annotated = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if line.trim() != "@Override" {
            continue;
        }
        let next = lines.get(index + 1).map(|next| next.trim()).unwrap_or("");
        assert!(
            !next.is_empty() && next != "@Override",
            "the annotation must occupy its own line"
        );
        annotated.push(next);
    }
    assert_eq!(
        annotated.len(),
        4,
        "expected exactly the four Yes methods to carry @Override:\n{text}"
    );
    assert!(
        annotated.iter().any(|line| line.contains("int value()")),
        "concrete parent override must print @Override:\n{text}"
    );
    assert!(
        annotated
            .iter()
            .any(|line| line.contains("public String name()")),
        "interface implementation must print @Override:\n{text}"
    );
    assert!(
        annotated
            .iter()
            .any(|line| line.contains("public String tag()")),
        "overridden interface default must print @Override on the class side only:\n{text}"
    );
    assert!(
        annotated
            .iter()
            .any(|line| line.contains("public String get()")),
        "generic bridge covariant return must print @Override:\n{text}"
    );
    for absent in ["overload", "helper", "secret", "default String tag()"] {
        assert!(
            !annotated.iter().any(|line| line.contains(absent)),
            "{absent} is not an override (or is an interface declaration) and must stay bare:\n{text}"
        );
    }
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("@Override") && line.trim() != "@Override"),
        "@Override must be printed on its own line:\n{text}"
    );
}
