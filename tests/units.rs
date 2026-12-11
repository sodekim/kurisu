//! M1b unit gate: local/anonymous classes inline into their host, fall back to
//! same-package top-level classes, and the whole output tree recompiles once
//! with `javac 8` (ADR 0015, ADR 0019 §5, spec §10-M1).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use kurisu::{decompile_unit, DiagCode, Options, UnitVerdict};

mod support;

const UNITS: &[(&str, u32)] = &[
    ("FoldLocal", 0),
    ("FoldStatic", 0),
    ("FoldAnon", 0),
    ("FoldMember", 0),
    ("InsertionLca", 0),
    ("InsertionSlots", 0),
    ("AnonMemberBase", 0),
    ("AnonLocalBase", 2),
    ("LambdaPromote", 2),
    ("LocalInLambda", 1),
    ("CaptureUnused", 2),
    ("JarTree", 0),
    // M1c: cross-classfile synthetic members (ADR 0022). The count is the
    // number of degraded *codes* across candidates; `summary.degraded` counts
    // written classes, and the dedicated tests pin that number too.
    ("AccessorInline", 0),
    ("AccessorKept", 2),
    ("EnumSwitchCross", 0),
    ("EnumSwitchKept", 1),
    ("AccessorCtor", 2),
    // M2: enum constant body promotion (ADR 0021). A claimed body is written
    // inside its enum's file, so it never counts as degraded.
    ("EnumBody", 0),
    ("EnumBodyArgs", 0),
    ("EnumBodyAbstract", 0),
    ("EnumBodyEmpty", 0),
    ("EnumBodyMembers", 0),
    ("EnumBodyNested", 0),
    ("EnumBodyAccess", 0),
    ("EnumBodyStatic", 0),
    ("EnumBodyNestedEnum", 0),
    // ADR 0021 §5: a body inherits the host's static members, but javac writes
    // the body as the field/method owner. The output names the host enum.
    ("EnumBodyStaticOwner", 0),
    // M3: merge-point evidence and the type hierarchy (ADR 0023).
    ("TypesMerge", 0),
];

fn fixture_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/units")
        .join(name)
}

fn work_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/unit-tests")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("cannot create work dir: {error}"));
    dir
}

fn source_files(root: &Path, out: &mut Vec<PathBuf>) {
    for entry in
        fs::read_dir(root).unwrap_or_else(|error| panic!("read {}: {error}", root.display()))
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

fn compile_sources(work: &Path, source_root: &Path) -> PathBuf {
    let javac = support::javac8();
    support::verify_jdk8(&javac);
    let classes = work.join("classes");
    fs::create_dir_all(&classes).expect("classes dir");
    let mut files = Vec::new();
    source_files(source_root, &mut files);
    files.sort();
    let mut command = Command::new(&javac);
    command
        .args([
            "-J-Duser.language=en",
            "-encoding",
            "UTF-8",
            "-g",
            "-source",
            "8",
            "-target",
            "8",
            "-d",
        ])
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

fn jar_classes(work: &Path, classes: &Path) -> PathBuf {
    let jar = work.join("unit.jar");
    let output = Command::new(support::jdk_tool("jar"))
        .arg("cf")
        .arg(&jar)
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
    jar
}

fn read_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    fn walk(root: &Path, current: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(current).unwrap_or_else(|error| panic!("read: {error}")) {
            let entry = entry.unwrap_or_else(|error| panic!("entry: {error}"));
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, files);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("java") {
                let relative = path
                    .strip_prefix(root)
                    .expect("under root")
                    .to_string_lossy()
                    .replace('\\', "/");
                files.insert(
                    relative,
                    fs::read(&path).unwrap_or_else(|error| panic!("read: {error}")),
                );
            }
        }
    }
    walk(root, root, &mut files);
    files
}

fn decompile(input: &Path, out: &Path) -> kurisu::BatchOutput {
    let options = Options {
        out: Some(out.to_path_buf()),
        ..Options::default()
    };
    decompile_unit(input, &options)
        .unwrap_or_else(|error| panic!("decompile_unit failed: {}", error.render_line("unit")))
}

fn recompile(work: &Path, out: &Path) -> PathBuf {
    let javac = support::javac8();
    let recompiled = work.join("recompiled");
    let _ = fs::remove_dir_all(&recompiled);
    fs::create_dir_all(&recompiled).expect("recompiled dir");
    let mut sources = Vec::new();
    let tree = read_tree(out);
    for relative in tree.keys() {
        sources.push(out.join(relative));
    }
    let output = Command::new(&javac)
        .args([
            "-J-Duser.language=en",
            "-encoding",
            "UTF-8",
            "-source",
            "8",
            "-target",
            "8",
            "-proc:none",
            "-d",
        ])
        .arg(&recompiled)
        .args(&sources)
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        output.status.success(),
        "the output tree must recompile:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    recompiled
}

/// ADR 0019 §5 steps 2–3: every `.java` has its top-level class, and every
/// standalone fallback class is a real top-level class (no `EnclosingMethod`,
/// `SourceFile` naming its own file).
fn assert_recompile_contract(out: &Path, recompiled: &Path) {
    let tree = read_tree(out);
    for relative in tree.keys() {
        let stem = relative.strip_suffix(".java").expect("a source file");
        let class_file = recompiled.join(format!("{stem}.class"));
        assert!(
            class_file.is_file(),
            "missing top-level class for {relative}: {}",
            class_file.display()
        );
    }
    for relative in tree.keys() {
        let stem = relative.strip_suffix(".java").expect("a source file");
        let simple = stem.rsplit('/').next().unwrap_or(stem);
        if !simple.contains('$') {
            continue;
        }
        let class_file = recompiled.join(format!("{stem}.class"));
        let bytes = fs::read(&class_file)
            .unwrap_or_else(|error| panic!("read {}: {error}", class_file.display()));
        assert!(
            !bytes
                .windows(b"EnclosingMethod".len())
                .any(|window| window == b"EnclosingMethod"),
            "{relative} must be a top-level class, not a local/anonymous one"
        );
        let source_name = format!("{simple}.java");
        assert!(
            bytes
                .windows(source_name.len())
                .any(|window| window == source_name.as_bytes()),
            "{relative} must name itself in SourceFile"
        );
    }
}

fn behavior(java: &Path, classpath: &Path, main: &str) -> String {
    support::run_java(java, classpath, main)
}

/// B7's fixture: one host whose four methods each use a local class in one of
/// the expression slots that run before the statement body. Every slot test
/// compiles and decompiles it in its own work dir, so the cases stay independent
/// under the parallel harness.
struct InsertionSlots {
    work: PathBuf,
    classes: PathBuf,
    out: PathBuf,
    host: String,
    degraded: u32,
}

fn insertion_slots(work_name: &str) -> InsertionSlots {
    let work = work_dir(work_name);
    let classes = compile_sources(&work, &fixture_dir("InsertionSlots").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    assert_eq!(batch.summary.failed, 0, "{}", batch.summary);
    assert_eq!(batch.summary.placeholders, 0, "{}", batch.summary);
    let host = fs::read_to_string(out.join("demo/InsertionSlots.java")).expect("host source");
    InsertionSlots {
        work,
        classes,
        out,
        host,
        degraded: batch.summary.degraded,
    }
}

impl InsertionSlots {
    /// ADR 0015 §8 tier 0: this fixture has a clean inline shape for every class.
    fn assert_clean(&self) {
        assert_eq!(self.degraded, 0, "every slot must inline cleanly");
    }

    /// A declaration the header expression reads must come first; the output must
    /// also compile with `javac 8` and behave like the input (ADR 0019 §5).
    fn assert_declared_before(&self, declaration: &str, first_use: &str) {
        let decl = self
            .host
            .find(declaration)
            .unwrap_or_else(|| panic!("{declaration} must be inlined:\n{}", self.host));
        let use_at = self
            .host
            .find(first_use)
            .unwrap_or_else(|| panic!("{first_use} must be emitted:\n{}", self.host));
        assert!(
            decl < use_at,
            "{declaration} must be declared before `{first_use}`:\n{}",
            self.host
        );
    }

    fn assert_round_trip(&self) {
        let java = support::java8();
        let recompiled = recompile(&self.work, &self.out);
        assert_recompile_contract(&self.out, &recompiled);
        let expected = behavior(&java, &self.classes, "demo.InsertionSlots");
        let actual = behavior(&java, &recompiled, "demo.InsertionSlots");
        assert_eq!(actual, expected, "the recompiled tree must behave the same");
    }
}

#[test]
fn every_unit_passes_the_whole_tree_gate() {
    let java = support::java8();
    for (name, expected_degraded) in UNITS {
        let work = work_dir(name);
        let source_root = fixture_dir(name).join("src");
        let classes = compile_sources(&work, &source_root);
        let input = if *name == "JarTree" {
            jar_classes(&work, &classes)
        } else {
            classes.clone()
        };
        let out = work.join("out");
        let batch = decompile(&input, &out);
        assert_eq!(batch.exit_code(), 0, "{name} must exit 0");
        assert_eq!(batch.summary.failed, 0, "{name}: {}", batch.summary);
        assert_eq!(batch.summary.placeholders, 0, "{name}: {}", batch.summary);
        let degraded: Vec<&str> = batch
            .candidates
            .iter()
            .flat_map(|candidate| candidate.degraded.iter().map(|code| code.as_str()))
            .collect();
        assert_eq!(
            degraded.len(),
            *expected_degraded as usize,
            "{name}: degraded {degraded:?}\n{}",
            batch.summary
        );
        for candidate in &batch.candidates {
            assert!(
                candidate.verdict != UnitVerdict::Failed,
                "{name}: {} failed",
                candidate.class
            );
        }

        // Second run must be byte-identical (ADR 0024 §5 determinism).
        let out2 = work.join("out2");
        let batch2 = decompile(&input, &out2);
        assert_eq!(batch.writes, batch2.writes, "{name}: write list");
        assert_eq!(read_tree(&out), read_tree(&out2), "{name}: second run");

        assert_unit_golden(name, &out);
        let recompiled = recompile(&work, &out);
        assert_recompile_contract(&out, &recompiled);
        let main = format!("demo.{name}");
        let expected = behavior(&java, &classes, &main);
        let actual = behavior(&java, &recompiled, &main);
        assert_eq!(actual, expected, "{name}: behavior");
    }
}

/// T1-style byte locks for the unit tree, including the standalone fallback
/// forms that are part of the M1b contract (`this.this$k`, kept capture
/// fields). A missing golden directory is a broken lock, never a silent skip,
/// and an output file without a golden is just as broken.
fn assert_unit_golden(unit: &str, out: &Path) {
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden/units")
        .join(unit)
        .join("out");
    assert!(
        golden.is_dir(),
        "{unit}: the unit golden directory {} is missing",
        golden.display()
    );
    let actual = read_tree(out);
    let expected = read_tree(&golden);
    assert_eq!(
        actual.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>(),
        "{unit}: the golden tree and the output tree must hold the same files"
    );
    for (relative, expected) in expected {
        assert_eq!(
            String::from_utf8_lossy(&actual[&relative]),
            String::from_utf8_lossy(&expected),
            "{unit}: golden {relative}"
        );
    }
}

/// B1: a local/anonymous class in a `static` method has no enclosing instance;
/// slot 0 is an ordinary parameter and must be written as one, never `X.this`.
#[test]
fn a_static_host_passes_slot_zero_as_a_parameter() {
    let work = work_dir("static-capture");
    let classes = compile_sources(&work, &fixture_dir("FoldStatic").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    let host = fs::read_to_string(out.join("demo/FoldStatic.java")).expect("host source");
    assert!(!host.contains("FoldStatic.this"), "{host}");
    assert!(
        !host.contains("this.this$") && !host.contains("this$0"),
        "a static host has no enclosing instance:\n{host}"
    );
    assert_eq!(host.matches("a + FoldStatic.base").count(), 2, "{host}");
}

/// B2: one local class used from two `switch` branches and another used from a
/// `try` body and its `catch` body is declared in the lowest common block.
#[test]
fn a_local_class_is_declared_in_the_lowest_common_block() {
    let work = work_dir("insertion-lca");
    let classes = compile_sources(&work, &fixture_dir("InsertionLca").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    let host = fs::read_to_string(out.join("demo/InsertionLca.java")).expect("host source");
    let probe = host.find("class Probe").expect("Probe is inlined");
    let switch = host.find("switch (k)").expect("the switch survives");
    assert!(
        probe < switch,
        "Probe must be declared before the switch:\n{host}"
    );
    let guard = host.find("class Guard").expect("Guard is inlined");
    let try_block = host.find("try {").expect("the try survives");
    assert!(
        guard < try_block,
        "Guard must be declared before the try:\n{host}"
    );
}

/// B7: a local class used only in a `for` initializer is still used. Before the
/// fix the header slot was invisible to the reference walk, the class looked
/// unused and came out as a standalone top-level class (degraded) instead of an
/// inline declaration.
#[test]
fn a_local_class_used_only_by_a_for_header_still_inlines() {
    let fixture = insertion_slots("insertion-for-header-only");
    fixture.assert_clean();
    fixture.assert_declared_before("class Tally", "new Tally().value()");
    fixture.assert_round_trip();
}

/// B7: a `for` initializer evaluates before the loop body, so a declaration in
/// the body does not cover it — `for (int i = new Probe().value(); ...)` read a
/// class the body declared after it, and javac 8 rejected the output with
/// `cannot find symbol: class Probe`.
#[test]
fn a_local_class_in_a_for_initializer_is_declared_before_the_for() {
    let fixture = insertion_slots("insertion-for-init");
    fixture.assert_declared_before("class Probe", "for (int i = new Probe(");
    fixture.assert_round_trip();
}

/// B7: the updater runs after every body pass but before the body declares
/// anything on the first iteration, so it needs the same treatment as the
/// initializer.
#[test]
fn a_local_class_in_a_for_updater_is_declared_before_the_for() {
    let fixture = insertion_slots("insertion-for-update");
    fixture.assert_declared_before("class Stepper", "for (int i = 0;");
    fixture.assert_round_trip();
}

/// B7: a try-with-resources initializer evaluates before the try body, so the
/// declaration belongs before the `try`, never inside the body that runs after
/// it.
#[test]
fn a_local_class_in_a_resource_initializer_is_declared_before_the_try() {
    let fixture = insertion_slots("insertion-try-resource");
    fixture.assert_declared_before("class Reserve", "try (Reserve resource = new Reserve())");
    fixture.assert_round_trip();
}

/// B7, anonymous side: an anonymous class constructed in a `for` initializer
/// had no call site at all while the header slot was invisible, so it was
/// written standalone instead of inlined.
#[test]
fn an_anonymous_class_in_a_for_header_still_inlines() {
    let work = work_dir("anon-for-header");
    let classes = compile_sources(&work, &fixture_dir("AnonHeader").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    assert_eq!(batch.summary.failed, 0, "{}", batch.summary);
    assert_eq!(batch.summary.degraded, 0, "{}", batch.summary);
    let host = fs::read_to_string(out.join("demo/AnonHeader.java")).expect("host source");
    assert!(host.contains("Base() {"), "{host}");
    assert!(
        !host.contains("$1"),
        "no standalone anonymous class:\n{host}"
    );
    let java = support::java8();
    let recompiled = recompile(&work, &out);
    let expected = behavior(&java, &classes, "demo.AnonHeader");
    let actual = behavior(&java, &recompiled, "demo.AnonHeader");
    assert_eq!(actual, expected, "the recompiled tree must behave the same");
}

/// B3: the enclosing instance of a non-static member base class is implicit in
/// `new Inner(args) { ... }`, so the bytecode argument is dropped.
#[test]
fn an_anonymous_class_of_a_member_base_drops_the_enclosing_instance() {
    let work = work_dir("anon-member-base");
    let classes = compile_sources(&work, &fixture_dir("AnonMemberBase").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    let host = fs::read_to_string(out.join("demo/AnonMemberBase.java")).expect("host source");
    assert!(host.contains("Inner(4) {"), "{host}");
    assert!(!host.contains("Inner(this, 4)"), "{host}");
}

/// B6: a local base class is written as its own same-package top-level class,
/// so the anonymous class that extends it is promoted with it instead of
/// inlining `new Base(this, k) { ... }`, which javac 8 rejects with a `this$0`
/// clash against the base class' own capture field.
#[test]
fn an_anonymous_class_of_a_local_base_is_promoted_with_it() {
    let work = work_dir("anon-local-base");
    let classes = compile_sources(&work, &fixture_dir("AnonLocalBase").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    let anon = batch
        .candidates
        .iter()
        .find(|candidate| candidate.class == "demo/AnonLocalBase$1")
        .expect("the anonymous class is a candidate");
    assert_eq!(anon.verdict, UnitVerdict::Output);
    assert!(
        anon.degraded.contains(&DiagCode::AnonymousShapeDiverged),
        "{:?}",
        anon.degraded
    );
    let base = fs::read_to_string(out.join("demo/AnonLocalBase$1Base.java"))
        .expect("the local base is standalone");
    assert!(base.contains("this$0"), "{base}");
    assert!(base.contains("val$k"), "{base}");
    let promoted = fs::read_to_string(out.join("demo/AnonLocalBase$1.java"))
        .expect("the anonymous class is standalone too");
    assert!(
        promoted.contains("extends demo.AnonLocalBase$1Base"),
        "{promoted}"
    );
    assert!(promoted.contains("super.seed()"), "{promoted}");
    let host = fs::read_to_string(out.join("demo/AnonLocalBase.java")).expect("host source");
    assert!(
        host.contains("new demo.AnonLocalBase$1(this, k)"),
        "the host instantiates the promoted anonymous class by name:\n{host}"
    );
    assert!(
        !host.contains("new demo.AnonLocalBase$1Base(this, k) {"),
        "no anonymous class extends an inlined local base:\n{host}"
    );
}

/// B4: a lambda body promotes the whole `extends` chain, so the subclass is a
/// same-package top-level class and never `StandaloneIllegal`.
#[test]
fn a_lambda_host_promotes_the_whole_extends_chain() {
    let work = work_dir("lambda-promote");
    let classes = compile_sources(&work, &fixture_dir("LambdaPromote").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    assert_eq!(batch.summary.failed, 0, "{}", batch.summary);
    let sub = fs::read_to_string(out.join("demo/LambdaPromote$1Sub.java"))
        .expect("the subclass is promoted");
    assert!(sub.contains("extends demo.LambdaPromote$1Base"), "{sub}");
    assert!(
        out.join("demo/LambdaPromote$1Base.java").is_file(),
        "the base class is promoted too"
    );
}

#[test]
fn local_in_lambda_keeps_this_capture_and_reports_degraded() {
    let work = work_dir("lambda-detail");
    let classes = compile_sources(&work, &fixture_dir("LocalInLambda").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0);
    let candidate = batch
        .candidates
        .iter()
        .find(|candidate| candidate.class == "demo/LocalInLambda$1InLambda")
        .expect("the lambda-body local class is a candidate");
    assert_eq!(candidate.verdict, UnitVerdict::Output);
    assert!(candidate.degraded.contains(&DiagCode::LocalClassInLambda));
    let standalone = fs::read_to_string(out.join("demo/LocalInLambda$1InLambda.java"))
        .expect("standalone source");
    assert!(standalone.contains("this.this$0"), "{standalone}");
    assert!(standalone.contains("val$q"), "{standalone}");
    let host = fs::read_to_string(out.join("demo/LocalInLambda.java")).expect("host source");
    assert!(
        host.contains("demo.LocalInLambda$1InLambda"),
        "the host calls the flat standalone name:\n{host}"
    );
}

#[test]
fn capture_divergence_and_unused_capture_have_degraded_forms() {
    let work = work_dir("capture-detail");
    let classes = compile_sources(&work, &fixture_dir("CaptureUnused").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0);
    let codes: Vec<&str> = batch
        .candidates
        .iter()
        .flat_map(|candidate| candidate.degraded.iter().map(|code| code.as_str()))
        .collect();
    assert!(codes.contains(&"CaptureDiverged"), "{codes:?}");
    assert!(codes.contains(&"AnonymousShapeDiverged"), "{codes:?}");
    let multi = fs::read_to_string(out.join("demo/CaptureUnused$1Multi.java"))
        .expect("multi-constructor fallback");
    assert!(multi.contains("val$a"), "{multi}");
    assert!(multi.contains("this$0"), "{multi}");
}

#[test]
fn a_local_class_without_its_host_is_unhosted() {
    let work = work_dir("missing-host");
    let classes = compile_sources(&work, &fixture_dir("FoldLocal").join("src"));
    let unit = work.join("unit");
    fs::create_dir_all(&unit).expect("unit dir");
    let local = classes.join("demo/FoldLocal$1Local.class");
    assert!(local.is_file(), "javac names the local class");
    fs::copy(&local, unit.join("FoldLocal$1Local.class")).expect("copy local");
    let out = work.join("out");
    let batch = decompile(&unit, &out);
    assert_eq!(batch.exit_code(), 6);
    let candidate = &batch.candidates[0];
    assert_eq!(candidate.failure, Some(DiagCode::LocalClassUnhosted));
    assert_eq!(candidate.verdict, UnitVerdict::Failed);
}

#[test]
fn an_illegal_standalone_shape_is_a_class_failure() {
    let work = work_dir("illegal");
    let classes = compile_sources(&work, &fixture_dir("NegativeIllegal").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 6);
    let candidate = batch
        .candidates
        .iter()
        .find(|candidate| candidate.class == "demo/Illegal$1Local")
        .expect("the local class is a candidate");
    assert_eq!(candidate.verdict, UnitVerdict::Failed);
    assert_eq!(candidate.failure, Some(DiagCode::StandaloneIllegal));
    assert!(
        out.join("demo/Illegal.java").is_file(),
        "the host is still written"
    );
    assert!(!out.join("demo/Illegal$1Local.java").exists());
}

#[test]
fn a_failed_host_write_keeps_its_standalone_fallback_out() {
    let work = work_dir("host-write-failure");
    let classes = compile_sources(&work, &fixture_dir("LocalInLambda").join("src"));
    let out = work.join("out");
    fs::create_dir_all(&out).expect("out dir");
    fs::write(out.join("demo"), b"squatter").expect("squat package dir");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 7);
    let candidate = batch
        .candidates
        .iter()
        .find(|candidate| candidate.class == "demo/LocalInLambda$1InLambda")
        .expect("the fallback class is a candidate");
    assert_eq!(candidate.verdict, UnitVerdict::Failed);
    assert_eq!(candidate.failure, Some(DiagCode::WriteFailed));
    assert!(!out.join("demo/LocalInLambda$1InLambda.java").exists());
}

/// M1c, ADR 0022 §3: every `access$` call site inside one output unit becomes a
/// member access, so the host source never mentions an accessor at all.
#[test]
fn accessor_call_sites_inside_one_output_unit_are_inlined() {
    let work = work_dir("accessor-inline");
    let classes = compile_sources(&work, &fixture_dir("AccessorInline").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    assert_eq!(batch.summary.degraded, 0, "{}", batch.summary);
    assert_eq!(
        read_tree(&out).keys().collect::<Vec<_>>(),
        vec!["demo/AccessorInline.java"],
        "a member class folds into its host; nothing else is written"
    );
    let host = fs::read_to_string(out.join("demo/AccessorInline.java")).expect("host source");
    assert!(
        !host.contains("access$"),
        "an inlined accessor must leave no call behind:\n{host}"
    );
    for expected in [
        "AccessorInline.this.count",
        "AccessorInline.this.count = value;",
        "AccessorInline.tag",
        "AccessorInline.total",
        "AccessorInline.this.bump()",
        "AccessorInline.addStatic(x)",
    ] {
        assert!(host.contains(expected), "missing {expected:?}:\n{host}");
    }

    let recompiled = recompile(&work, &out);
    let java = support::java8();
    let expected = behavior(&java, &classes, "demo.AccessorInline");
    assert_eq!(
        behavior(&java, &recompiled, "demo.AccessorInline"),
        expected
    );
}

/// M1c, ADR 0022 §4: a lambda-body class is written as a standalone class, so
/// its `access$` call sites keep the call under a `$access$NNN` helper.
#[test]
fn a_standalone_class_keeps_its_accessor_under_a_helper_name() {
    let work = work_dir("accessor-kept");
    let classes = compile_sources(&work, &fixture_dir("AccessorKept").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    assert_eq!(batch.summary.degraded, 1, "{}", batch.summary);
    let fallback = fs::read_to_string(out.join("demo/AccessorKept$1Reader.java"))
        .expect("the standalone class is written");
    assert!(
        fallback.contains("demo.AccessorKept.$access$000(this.this$0)"),
        "the call site must use the renamed helper:\n{fallback}"
    );
    assert!(
        !fallback.contains(".access$000("),
        "the original accessor name is not compilable:\n{fallback}"
    );
    let host = fs::read_to_string(out.join("demo/AccessorKept.java")).expect("host source");
    assert!(
        host.contains("static int $access$000(AccessorKept p0)"),
        "the host declares the helper (ADR 0015 §7):\n{host}"
    );
    let degraded: Vec<&str> = batch
        .candidates
        .iter()
        .flat_map(|candidate| candidate.degraded.iter().map(|code| code.as_str()))
        .collect();
    assert!(degraded.contains(&"AccessorKept"), "degraded: {degraded:?}");

    let recompiled = recompile(&work, &out);
    assert_recompile_contract(&out, &recompiled);
    let java = support::java8();
    let expected = behavior(&java, &classes, "demo.AccessorKept");
    assert_eq!(behavior(&java, &recompiled, "demo.AccessorKept"), expected);
}

/// M1c, ADR 0022 §5: a switch over `$SwitchMap$…` in another class becomes
/// `switch (color) { case RED: … }`, and the holder is not written out, not a
/// candidate and not a skipped entry (ADR 0022 §1).
#[test]
fn a_cross_class_enum_switch_is_restored_and_its_holder_never_appears() {
    let work = work_dir("enum-switch-cross");
    let classes = compile_sources(&work, &fixture_dir("EnumSwitchCross").join("src"));
    let holder = classes.join("demo/EnumSwitchCross$1.class");
    assert!(
        holder.is_file(),
        "javac must have produced the real holder classfile"
    );
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    assert_eq!(batch.summary.skipped, 0, "a holder is not a skipped entry");
    assert_eq!(
        batch.summary.candidates, 3,
        "Color, EnumSwitchCross and the folded member class: {}",
        batch.summary
    );
    assert!(
        !batch
            .candidates
            .iter()
            .any(|candidate| candidate.class.ends_with("$1")),
        "the holder is not a candidate"
    );
    let tree = read_tree(&out);
    assert!(
        !tree.keys().any(|file| file.ends_with("$1.java")),
        "the holder is never written: {:?}",
        tree.keys().collect::<Vec<_>>()
    );
    let host = fs::read_to_string(out.join("demo/EnumSwitchCross.java")).expect("host source");
    assert!(
        host.contains("switch (color) {") && host.contains("case RED:"),
        "the switch must select on the enum:\n{host}"
    );
    assert!(
        !host.contains("$SwitchMap$") && !host.contains("ordinal()"),
        "a restored switch never reads the map:\n{host}"
    );
    let recompiled = recompile(&work, &out);
    let java = support::java8();
    let expected = behavior(&java, &classes, "demo.EnumSwitchCross");
    assert_eq!(
        behavior(&java, &recompiled, "demo.EnumSwitchCross"),
        expected
    );
}

/// M1c B1, ADR 0021 §10: an enum this run writes as a degraded `final class`
/// must not take `case CONST:` labels. Both switch shapes are covered: one in a
/// member class of the enum (same output unit) and one in its own class (the
/// cross-unit case).
#[test]
fn a_degraded_enum_refuses_the_restored_switch() {
    let work = work_dir("enum-switch-degraded");
    let classes = compile_sources(&work, &fixture_dir("EnumSwitchDegraded").join("src"));
    // The holder exists, so the switch really reads a map (the restoration is
    // possible in principle, and only the degraded enum form forbids it).
    assert!(
        classes.join("demo/Color$1.class").is_file(),
        "javac must have produced the holder classfile"
    );
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 4, "{}", batch.summary);
    assert!(batch.summary.degraded == 0, "{}", batch.summary);
    let codes: Vec<&str> = batch
        .candidates
        .iter()
        .flat_map(|candidate| {
            candidate
                .report
                .iter()
                .flat_map(|report| report.methods.iter())
                .filter_map(|method| method.stub.map(|code| code.as_str()))
        })
        .collect();
    assert!(
        codes
            .iter()
            .filter(|code| **code == "EnumSwitchUnresolved")
            .count()
            == 2,
        "both switches must be refused: {codes:?}"
    );
    let tree = read_tree(&out);
    for (relative, bytes) in &tree {
        let text = String::from_utf8_lossy(bytes);
        assert!(
            !text.contains("case RED") && !text.contains("case GREEN"),
            "{relative} must not restore a case label of a degraded enum:\n{text}"
        );
        assert!(
            !text.contains("$SwitchMap$"),
            "{relative} must not print the map field:\n{text}"
        );
    }
    // The degraded enum itself still prints as a `final class`, and the whole
    // tree still compiles: that is exactly why the labels had to go.
    let color = fs::read_to_string(out.join("demo/Color.java")).expect("enum source");
    assert!(color.contains("public final class Color {"), "{color}");
    let recompiled = recompile(&work, &out);
    assert_recompile_contract(&out, &recompiled);
}

/// M1c, ADR 0022 §6: a map that is not restorable but is a real declaration of
/// this run keeps the int switch and its field, and the class is degraded.
#[test]
fn an_unrestorable_self_map_is_kept_and_reported_as_degraded() {
    let work = work_dir("enum-switch-kept");
    let classes = compile_sources(&work, &fixture_dir("EnumSwitchKept").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    assert_eq!(batch.summary.degraded, 1, "{}", batch.summary);
    assert_eq!(batch.summary.placeholders, 0, "{}", batch.summary);
    let host = fs::read_to_string(out.join("demo/EnumSwitchKept.java")).expect("host source");
    assert!(
        host.contains("private static final int[] $SwitchMap$demo$Color;"),
        "the map field is kept in its real class:\n{host}"
    );
    assert!(
        host.contains("switch (t0[color.ordinal()])") && host.contains("case 1:"),
        "the int switch survives:\n{host}"
    );
    let degraded: Vec<&str> = batch
        .candidates
        .iter()
        .flat_map(|candidate| candidate.degraded.iter().map(|code| code.as_str()))
        .collect();
    assert!(
        degraded.contains(&"EnumSwitchKept"),
        "degraded: {degraded:?}"
    );
    let recompiled = recompile(&work, &out);
    let java = support::java8();
    let expected = behavior(&java, &classes, "demo.EnumSwitchKept");
    assert_eq!(
        behavior(&java, &recompiled, "demo.EnumSwitchKept"),
        expected
    );
}

/// M1c, ADR 0022 §1: a unit whose only classfile is a holder is an input-level
/// failure (exit 3), and the holder as a single-class input keeps the v0.1
/// class-level failure (exit 5).
#[test]
fn a_holder_input_is_a_unit_error_or_a_class_failure() {
    let work = work_dir("holder-only");
    let classes = compile_sources(&work, &fixture_dir("EnumSwitchCross").join("src"));
    let holder = classes.join("demo/EnumSwitchCross$1.class");
    let bytes = fs::read(&holder).expect("holder bytes");

    // Single-class input: the v0.1 rule still applies (EnclosingMethod makes it
    // a local/anonymous class, so `EmitFailed` and exit 5).
    let error = kurisu::decompile(&bytes).expect_err("a holder is not an output unit");
    assert_eq!(error.code, DiagCode::EmitFailed);

    // A unit that holds nothing but the holder is an empty unit.
    let only = work.join("only-holder");
    fs::create_dir_all(only.join("demo")).expect("holder dir");
    fs::copy(&holder, only.join("demo/EnumSwitchCross$1.class")).expect("copy holder");
    let out = work.join("only-holder-out");
    let error = decompile_unit(
        &only,
        &kurisu::Options {
            out: Some(out.clone()),
            ..kurisu::Options::default()
        },
    )
    .expect_err("a holder-only unit is an input error");
    assert_eq!(error.code, DiagCode::InvalidClassfile);
    assert!(
        !out.exists(),
        "an input-level failure never writes an output tree"
    );

    // The process exit codes are part of the contract (spec §7.5): 3 for the
    // unit, 5 for the single class.
    let binary = std::process::Command::new(env!("CARGO_BIN_EXE_kurisu"))
        .arg("-o")
        .arg(&out)
        .arg(&only)
        .output()
        .expect("run kurisu");
    assert_eq!(binary.status.code(), Some(3), "holder-only unit");
    assert!(binary.stdout.is_empty(), "a unit error writes no stdout");
    let binary = std::process::Command::new(env!("CARGO_BIN_EXE_kurisu"))
        .arg(&holder)
        .output()
        .expect("run kurisu");
    assert_eq!(binary.status.code(), Some(5), "holder as a single class");
}

/// M1b handoff, ADR 0015 §7: a standalone class calling a member class's
/// private constructor keeps the accessor constructor, with the marker
/// parameter printed as `Object` and the call site passing `null`.
#[test]
fn a_standalone_class_keeps_the_accessor_constructor_with_an_object_marker() {
    let work = work_dir("accessor-ctor");
    let classes = compile_sources(&work, &fixture_dir("AccessorCtor").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    assert_eq!(batch.summary.placeholders, 0, "{}", batch.summary);
    let host = fs::read_to_string(out.join("demo/AccessorCtor.java")).expect("host source");
    assert!(
        host.contains("Box(int p0, Object p1) {"),
        "the marker parameter is spelled `Object`:\n{host}"
    );
    assert!(
        host.contains("this(p0);"),
        "the kept constructor delegates to the real one:\n{host}"
    );
    let fallback = fs::read_to_string(out.join("demo/AccessorCtor$1Maker.java"))
        .expect("the standalone class is written");
    assert!(
        fallback.contains("new demo.AccessorCtor.Box(7, null)"),
        "the call site passes `null` for the marker:\n{fallback}"
    );
    let recompiled = recompile(&work, &out);
    let java = support::java8();
    let expected = behavior(&java, &classes, "demo.AccessorCtor");
    assert_eq!(behavior(&java, &recompiled, "demo.AccessorCtor"), expected);
}
