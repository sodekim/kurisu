//! The compile gate's invocation seam (spec §9.4, ADR 0032 §3–§5).
//!
//! Four things are asserted here and nowhere else, all cheap enough for the
//! normal test run:
//!
//! 1. exit `0`/`1` is a **reading** (`errors == 0 ⇔ exit == 0`), never a panic;
//! 2. exit `2`/`3`/`4` — and every other way the instrument can break — is a
//!    **harness incident**: a hard failure that carries the complete command
//!    line and never becomes a number in the baseline (ADR 0032 §4);
//! 3. an empty tree (`sources = 0`) never launches `javac`, because an empty
//!    argfile is `exit 2` and would be misread as an incident (ADR 0032 §9);
//! 4. the error family and the regime come from the `compiler.err.*` key, not
//!    from the message text (ADR 0032 §5–§6).
//!
//! The gate itself runs in T2's parent process (`tests/t2.rs`); this file only
//! drives the same seam with hand-made trees.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use support::javac_gate::{self, Bucket, Counts, Outcome, Spec, Stage, Toolchain};

const GATE_TIMEOUT: Duration = Duration::from_secs(120);

/// A fresh work directory under `target/t2/gate-tests/`.
fn work(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/t2/gate-tests")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)
        .unwrap_or_else(|error| panic!("cannot create {}: {error}", dir.display()));
    dir
}

fn toolchain(name: &str) -> (PathBuf, Toolchain) {
    let work = work(name);
    let tools = Toolchain::prepare(&work.join("toolchain"));
    (work, tools)
}

fn write_tree(root: &Path, files: &[(&str, &str)]) {
    for (relative, text) in files {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .unwrap_or_else(|error| panic!("cannot create {}: {error}", parent.display()));
        }
        fs::write(&path, text)
            .unwrap_or_else(|error| panic!("cannot write {}: {error}", path.display()));
    }
}

fn slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn spec(work: &Path, out: &Path, sidecar: &Path) -> Spec {
    Spec {
        out: out.to_path_buf(),
        dest: work.join("dest"),
        sourcepath: work.join("sourcepath"),
        dep_jars: Vec::new(),
        sources_list: work.join("sources.args"),
        timeout: GATE_TIMEOUT,
        sidecar: Some(sidecar.to_path_buf()),
    }
}

#[test]
fn clean_tree_is_a_zero_reading() {
    let (work, tools) = toolchain("clean");
    let out = work.join("out");
    write_tree(
        &out,
        &[(
            "p/A.java",
            "package p;\n\npublic class A {\n    int x = 1;\n}\n",
        )],
    );
    let sidecar = work.join("compile.tsv");
    let report = javac_gate::compile_tree(&tools, &spec(&work, &out, &sidecar));

    assert_eq!(report.outcome, Outcome::Clean, "{:?}", report.outcome);
    assert_eq!(report.sources, 1);
    assert_eq!(report.maxerrors, 0);
    assert_eq!(report.errors, 0);
    assert_eq!(report.error_files, 0);
    assert_eq!(report.exit, 0);
    assert_eq!(report.stage, Stage::Complete);
    assert_eq!(report.first, "");
    assert_eq!(report.codes, BTreeMap::new());
    assert_eq!(report.buckets.syntax, Counts::default());
    assert_eq!(report.buckets.symbol, Counts::default());
    assert_eq!(report.buckets.semantic, Counts::default());
    assert_eq!(report.buckets.other, Counts::default());
    assert!(
        report.jdk.starts_with("1.8.0_"),
        "the gate pins the JDK 8 patch axis, got {:?}",
        report.jdk
    );
    assert!(
        report.command.contains("-Xmaxerrs"),
        "the report always carries the complete command line: {:?}",
        report.command
    );
    let sidecar_text = fs::read_to_string(&sidecar)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", sidecar.display()));
    assert_eq!(sidecar_text, "", "a clean tree writes an empty sidecar");
}

#[test]
fn syntax_errors_land_in_the_syntax_bucket() {
    let (work, tools) = toolchain("syntax");
    let out = work.join("out");
    write_tree(
        &out,
        &[(
            "p/A.java",
            "package p;\n\npublic class A {\n    int x = ;\n}\n",
        )],
    );
    let report = javac_gate::compile_tree(&tools, &spec(&work, &out, &work.join("compile.tsv")));

    assert_eq!(report.outcome, Outcome::Errors, "{:?}", report.outcome);
    assert_eq!(report.exit, 1, "compilation errors are exit 1");
    assert_eq!(report.errors, 1);
    assert_eq!(report.error_files, 1);
    assert_eq!(
        report.buckets.syntax,
        Counts {
            errors: 1,
            files: 1
        }
    );
    assert_eq!(report.stage, Stage::Parse);
    assert_eq!(
        report.first, "p/A.java:4: illegal start of expression",
        "`first` is `path:line: message`, slash-normalised"
    );
    assert_eq!(
        report.codes.get("compiler.err.illegal.start.of.expr"),
        Some(&1),
        "codes keep the full compiler.err.* key"
    );
}

#[test]
fn missing_symbols_land_in_the_symbol_bucket_and_enter_regime() {
    let (work, tools) = toolchain("symbol");
    let out = work.join("out");
    write_tree(
        &out,
        &[(
            "p/A.java",
            "package p;\n\npublic class A {\n    missing.Type field;\n}\n",
        )],
    );
    let report = javac_gate::compile_tree(&tools, &spec(&work, &out, &work.join("compile.tsv")));

    assert_eq!(report.outcome, Outcome::Errors, "{:?}", report.outcome);
    assert_eq!(report.buckets.syntax.errors, 0);
    assert_eq!(report.buckets.symbol.errors, 1);
    assert_eq!(report.buckets.symbol.files, 1);
    assert_eq!(report.stage, Stage::Enter);
    assert!(
        report
            .codes
            .keys()
            .all(|code| javac_gate::buckets::classify(code) == Bucket::Symbol),
        "one unresolved type has symbol-only codes: {:?}",
        report.codes
    );
}

#[test]
fn an_empty_tree_never_launches_javac() {
    let (work, tools) = toolchain("empty");
    let out = work.join("empty-out");
    fs::create_dir_all(&out)
        .unwrap_or_else(|error| panic!("cannot create {}: {error}", out.display()));
    let sidecar = work.join("compile.tsv");
    fs::write(&sidecar, "stale\n").unwrap_or_else(|error| panic!("cannot write: {error}"));
    let report = javac_gate::compile_tree(&tools, &spec(&work, &out, &sidecar));

    assert_eq!(report.outcome, Outcome::Clean, "{:?}", report.outcome);
    assert_eq!(report.sources, 0);
    assert_eq!(report.errors, 0);
    assert_eq!(report.error_files, 0);
    assert_eq!(report.buckets.syntax, Counts::default());
    assert_eq!(report.buckets.symbol, Counts::default());
    assert_eq!(report.buckets.semantic, Counts::default());
    assert_eq!(report.buckets.other, Counts::default());
    assert_eq!(report.stage, Stage::Complete);
    assert_eq!(report.first, "");
    assert_eq!(report.ms, 0, "the clock only runs around a real javac");
    assert_eq!(report.command, "", "nothing was launched");
    assert!(
        !sidecar.exists(),
        "an empty tree writes no sidecar (ADR 0032 §9)"
    );
}

#[test]
fn a_missing_destination_directory_is_a_command_incident() {
    let (work, tools) = toolchain("missing-dest");
    let out = work.join("out");
    write_tree(
        &out,
        &[(
            "p/A.java",
            "package p;\n\npublic class A {\n    int x = 1;\n}\n",
        )],
    );
    let list = work.join("sources.args");
    fs::write(&list, "p/A.java\n").unwrap_or_else(|error| panic!("cannot write: {error}"));
    let dest = work.join("never-created");
    let options: Vec<String> = vec![
        "-Xmaxerrs".to_string(),
        "0".to_string(),
        "-encoding".to_string(),
        "UTF-8".to_string(),
        "-d".to_string(),
        slash(&dest),
    ];
    let report = javac_gate::invoke(
        &tools,
        &out,
        tools.probe_classes(),
        &list,
        &options,
        GATE_TIMEOUT,
    );

    let message = report
        .incident_message()
        .unwrap_or_else(|| panic!("a missing -d is an incident, got {:?}", report.outcome));
    let Outcome::Incident { code, .. } = report.outcome else {
        panic!("a missing -d is an incident, got {:?}", report.outcome);
    };
    assert_eq!(code, 2, "javac's own `-d` failure is CMDERR 2: {message}");
    assert!(
        message.contains("-d"),
        "the incident carries the complete command line:\n{message}"
    );
    assert!(
        message.contains("never-created"),
        "the incident names the offending argument:\n{message}"
    );
    assert!(
        message.contains("harness incident"),
        "the incident says what it is:\n{message}"
    );
}

#[test]
fn an_unreadable_source_list_is_a_system_incident() {
    let (work, tools) = toolchain("missing-list");
    let out = work.join("out");
    write_tree(
        &out,
        &[(
            "p/A.java",
            "package p;\n\npublic class A {\n    int x = 1;\n}\n",
        )],
    );
    let list = work.join("never-written.args");
    let options: Vec<String> = vec![
        "-Xmaxerrs".to_string(),
        "0".to_string(),
        "-d".to_string(),
        slash(&work.join("dest")),
    ];
    fs::create_dir_all(work.join("dest"))
        .unwrap_or_else(|error| panic!("cannot create dest: {error}"));
    let report = javac_gate::invoke(
        &tools,
        &out,
        tools.probe_classes(),
        &list,
        &options,
        GATE_TIMEOUT,
    );

    let Outcome::Incident { code, .. } = report.outcome else {
        panic!(
            "an unreadable argfile is an incident, got {:?}",
            report.outcome
        );
    };
    assert_eq!(code, 3, "the probe could not read its own input: SYSERR 3");
}

#[test]
fn an_argfile_naming_a_missing_source_is_a_command_incident() {
    let (work, tools) = toolchain("bad-argfile");
    let out = work.join("out");
    write_tree(
        &out,
        &[(
            "p/A.java",
            "package p;\n\npublic class A {\n    int x = 1;\n}\n",
        )],
    );
    let list = work.join("bad.args");
    fs::write(&list, "p/Missing.java\n").unwrap_or_else(|error| panic!("cannot write: {error}"));
    let dest = work.join("dest");
    fs::create_dir_all(&dest).unwrap_or_else(|error| panic!("cannot create dest: {error}"));
    let options: Vec<String> = vec![
        "-Xmaxerrs".to_string(),
        "0".to_string(),
        "-d".to_string(),
        slash(&dest),
    ];
    let report = javac_gate::invoke(
        &tools,
        &out,
        tools.probe_classes(),
        &list,
        &options,
        GATE_TIMEOUT,
    );

    let Outcome::Incident { code, .. } = report.outcome else {
        panic!(
            "a source javac cannot read is a harness incident, never a compile error \
             (got {:?})",
            report.outcome
        );
    };
    assert_eq!(
        code, 2,
        "javac CLI calls an unreadable source a command error"
    );
}

#[test]
fn a_broken_probe_is_an_abnormal_incident() {
    let (work, tools) = toolchain("broken-probe");
    let out = work.join("out");
    write_tree(
        &out,
        &[(
            "p/A.java",
            "package p;\n\npublic class A {\n    int x = 1;\n}\n",
        )],
    );
    let list = work.join("sources.args");
    fs::write(&list, "p/A.java\n").unwrap_or_else(|error| panic!("cannot write: {error}"));
    let dest = work.join("dest");
    fs::create_dir_all(&dest).unwrap_or_else(|error| panic!("cannot create dest: {error}"));
    let empty_classes = work.join("empty-classes");
    fs::create_dir_all(&empty_classes)
        .unwrap_or_else(|error| panic!("cannot create probe dir: {error}"));
    let options: Vec<String> = vec![
        "-Xmaxerrs".to_string(),
        "0".to_string(),
        "-d".to_string(),
        slash(&dest),
    ];
    let report = javac_gate::invoke(&tools, &out, &empty_classes, &list, &options, GATE_TIMEOUT);

    let message = report
        .incident_message()
        .unwrap_or_else(|| panic!("a broken probe is an incident, got {:?}", report.outcome));
    let Outcome::Incident { code, .. } = report.outcome else {
        panic!("a broken probe is an incident, got {:?}", report.outcome);
    };
    assert_eq!(
        code, 4,
        "a missing `GATE end` marker is ABNORMAL 4, never a reading: {message}"
    );
}

// ---------------------------------------------------------------------------
// The pure rules (ADR 0032 §5–§6): keys, not messages
// ---------------------------------------------------------------------------

#[test]
fn error_families_follow_the_compiler_err_key() {
    use javac_gate::buckets::classify;
    for code in [
        "compiler.err.expected",
        "compiler.err.expected2",
        "compiler.err.expected4",
        "compiler.err.illegal.start.of.expr",
        "compiler.err.illegal.start.of.type",
        "compiler.err.not.stmt",
        "compiler.err.premature.eof",
        "compiler.err.unclosed.str.lit",
        "compiler.err.dot.class.expected",
        "compiler.err.illegal.char",
        "compiler.err.orphaned.else",
        "compiler.err.else.without.if",
        "compiler.err.catch.without.try",
        "compiler.err.finally.without.try",
        "compiler.err.variable.not.allowed",
    ] {
        assert_eq!(classify(code), Bucket::Syntax, "{code}");
    }
    for code in [
        "compiler.err.cant.resolve",
        "compiler.err.cant.resolve.location",
        "compiler.err.cant.resolve.location.args",
        "compiler.err.doesnt.exist",
        "compiler.err.cant.access",
        "compiler.err.package.clashes.with.class.of.same.name",
    ] {
        assert_eq!(classify(code), Bucket::Symbol, "{code}");
    }
    for code in [
        "compiler.err.prob.found.req",
        "compiler.err.cant.apply.symbol",
        "compiler.err.missing.ret.stmt",
        "compiler.err.unreachable.stmt",
        "compiler.err.non-static.cant.be.ref",
        "compiler.err.already.defined",
        "compiler.err.cant.assign.val.to.final.var",
        "compiler.err.incompatible.thrown.types.in.mref",
    ] {
        assert_eq!(classify(code), Bucket::Semantic, "{code}");
    }
    for code in [
        "compiler.err.error.reading.file",
        "compiler.err.unknown.family",
        "compiler.err",
        "not.a.compiler.err.key",
    ] {
        assert_eq!(classify(code), Bucket::Other, "{code}");
    }
}

#[test]
fn a_file_takes_its_earliest_blocking_family() {
    use javac_gate::buckets::file_bucket;
    assert_eq!(
        file_bucket([
            "compiler.err.cant.resolve",
            "compiler.err.expected",
            "compiler.err.prob.found.req",
        ]),
        Some(Bucket::Syntax)
    );
    assert_eq!(
        file_bucket(["compiler.err.prob.found.req", "compiler.err.cant.access"]),
        Some(Bucket::Symbol)
    );
    assert_eq!(
        file_bucket([
            "compiler.err.error.reading.file",
            "compiler.err.already.defined"
        ]),
        Some(Bucket::Semantic)
    );
    assert_eq!(
        file_bucket(["compiler.err.error.reading.file"]),
        Some(Bucket::Other)
    );
    assert_eq!(file_bucket([]), None);
}

#[test]
fn the_regime_is_the_last_phase_javac_reached() {
    use javac_gate::buckets::stage;
    let counts = |syntax: u64, symbol: u64, semantic: u64, other: u64| {
        let mut buckets = javac_gate::Buckets::default();
        buckets.syntax.errors = syntax;
        buckets.symbol.errors = symbol;
        buckets.semantic.errors = semantic;
        buckets.other.errors = other;
        buckets
    };
    let mut codes = BTreeMap::new();
    assert_eq!(stage(&counts(1, 1, 1, 1), &codes), Stage::Parse);
    assert_eq!(stage(&counts(0, 1, 1, 1), &codes), Stage::Enter);
    codes.insert("compiler.err.missing.ret.stmt".to_string(), 1);
    assert_eq!(stage(&counts(0, 0, 1, 0), &codes), Stage::Flow);
    codes.insert("compiler.err.prob.found.req".to_string(), 1);
    assert_eq!(stage(&counts(0, 0, 2, 0), &codes), Stage::Attr);
    assert_eq!(stage(&counts(0, 0, 0, 1), &codes), Stage::Other);
    assert_eq!(stage(&counts(0, 0, 0, 0), &codes), Stage::Complete);
}

#[test]
fn the_sidecar_token_is_cut_from_an_expected_message_only() {
    use javac_gate::buckets::token;
    assert_eq!(token("<identifier> expected"), "<identifier>");
    assert_eq!(token("';' expected"), "';'");
    assert_eq!(token("illegal start of expression"), "");
    assert_eq!(
        token("class, interface, or enum expected"),
        "class, interface, or enum"
    );
}
