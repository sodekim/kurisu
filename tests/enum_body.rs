//! M2: enum constant body promotion (spec §10-M2, ADR 0021) and the degraded
//! enum `$values()` normalization (ADR 0025).
//!
//! The nine positive fixtures own their byte-level T1 goldens in
//! `tests/units.rs`; this file pins the *shape* consequences that the goldens
//! cannot state: a claimed body is a successful candidate, a promoted enum
//! prints no enum machinery, the two class-level negatives carry their own
//! reason codes, and both soft axes (`--release 8`) keep working.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kurisu::{decompile_unit, DiagCode, Options, UnitVerdict};

mod support;

const POSITIVE: &[&str] = &[
    "EnumBody",
    "EnumBodyArgs",
    "EnumBodyAbstract",
    "EnumBodyEmpty",
    "EnumBodyMembers",
    "EnumBodyNested",
    "EnumBodyAccess",
    "EnumBodyStatic",
    "EnumBodyNestedEnum",
    "EnumBodyStaticOwner",
];

fn fixture_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/units")
        .join(name)
}

fn work_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/enum-body-tests")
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
    command.args([
        "-J-Duser.language=en",
        "-encoding",
        "UTF-8",
        "-g",
        "-source",
        "8",
        "-target",
        "8",
        "-d",
    ]);
    command.arg(&classes);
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

/// javac 8 or a JDK 9+ `javac --release 8`; `release8` is the soft axis.
fn compile_release8(work: &Path, javac: &Path, sources: &[PathBuf], release8: bool) -> PathBuf {
    let classes = work.join(if release8 {
        "classes-release8"
    } else {
        "classes"
    });
    fs::create_dir_all(&classes).expect("classes dir");
    let mut command = Command::new(javac);
    command.args(["-J-Duser.language=en", "-encoding", "UTF-8", "-g"]);
    if release8 {
        command.args(["--release", "8", "-nowarn"]);
    } else {
        command.args(["-source", "8", "-target", "8"]);
    }
    command.arg("-d").arg(&classes);
    for source in sources {
        command.arg(source);
    }
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("cannot run {}: {error}", javac.display()));
    assert!(
        output.status.success(),
        "{} failed:\n{}",
        javac.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    classes
}

fn read_tree(root: &Path) -> Vec<(String, String)> {
    let mut files = Vec::new();
    fn walk(root: &Path, current: &Path, files: &mut Vec<(String, String)>) {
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
                files.push((
                    relative,
                    fs::read_to_string(&path)
                        .unwrap_or_else(|error| panic!("read {}: {error}", path.display())),
                ));
            }
        }
    }
    walk(root, root, &mut files);
    files.sort();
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

fn recompile(javac: &Path, work: &Path, out: &Path) -> PathBuf {
    let recompiled = work.join("recompiled");
    let _ = fs::remove_dir_all(&recompiled);
    fs::create_dir_all(&recompiled).expect("recompiled dir");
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
        "-d",
    ]);
    command.arg(&recompiled);
    for (relative, _) in read_tree(out) {
        command.arg(out.join(relative));
    }
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        output.status.success(),
        "the output tree must recompile:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    recompiled
}

fn behavior(classpath: &Path, main: &str) -> String {
    support::run_java(&support::java8(), classpath, main)
}

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kurisu"))
}

fn run(args: &[&str]) -> Output {
    bin()
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("cannot run kurisu: {error}"))
}

fn assert_failure(output: &Output, exit: i32, code: &str) {
    assert_eq!(
        output.status.code(),
        Some(exit),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!("[{code}]")),
        "stderr does not contain [{code}]:\n{stderr}"
    );
    assert!(
        output.stdout.is_empty(),
        "a class-level failure must not write stdout"
    );
}

/// ADR 0021 §6: an absorbed body is a successful candidate written inside the
/// enum's file, never degraded, and the promoted enum prints no enum machinery.
#[test]
fn a_constant_body_is_absorbed_into_a_promoted_enum() {
    for name in POSITIVE {
        let work = work_dir(&format!("shape-{name}"));
        let classes = compile_sources(&work, &fixture_dir(name).join("src"));
        let out = work.join("out");
        let batch = decompile(&classes, &out);
        assert_eq!(batch.exit_code(), 0, "{name}: {}", batch.summary);
        assert_eq!(batch.summary.failed, 0, "{name}: {}", batch.summary);
        assert_eq!(batch.summary.placeholders, 0, "{name}: {}", batch.summary);
        assert_eq!(batch.summary.degraded, 0, "{name}: {}", batch.summary);

        let host_file = format!("demo/{name}.java");
        for candidate in &batch.candidates {
            assert_ne!(
                candidate.verdict,
                UnitVerdict::Failed,
                "{name}: {} failed",
                candidate.class
            );
            if candidate.class.starts_with(&format!("demo/{name}$")) {
                // Every body of this fixture is claimed by the enum.
                assert_eq!(
                    candidate.verdict,
                    UnitVerdict::Folded,
                    "{name}: body {} must be folded",
                    candidate.class
                );
                assert_eq!(
                    candidate.file.as_deref(),
                    Some(host_file.as_str()),
                    "{name}: body {} must be written into the enum file",
                    candidate.class
                );
                assert!(
                    candidate.degraded.is_empty(),
                    "{name}: body {} must not be degraded",
                    candidate.class
                );
            }
        }

        let source = fs::read_to_string(out.join(&host_file))
            .unwrap_or_else(|error| panic!("{name}: cannot read host source: {error}"));
        // `EnumBodyNestedEnum` is an outer class holding a nested enum `Kind`.
        let printed = if *name == "EnumBodyNestedEnum" {
            "enum Kind".to_string()
        } else {
            format!("enum {name}")
        };
        assert!(
            source.contains(&printed),
            "{name} must print `{printed}`:\n{source}"
        );
        assert!(
            !source.contains("$VALUES") && !source.contains("$values"),
            "{name} must not print the enum machinery:\n{source}"
        );
        // ADR 0021 §5: a constant body has no source name, so not even a
        // field/method owner may print it (`E$1.B`, `E$1.helper()`).
        assert!(
            !source.contains(&format!("{name}$")),
            "{name} must not print a constant body name:\n{source}"
        );
        // The output tree is the recompile gate of this milestone.
        recompile(&support::javac8(), &work, &out);
    }
}

/// ADR 0021 + ADR 0022 §6, P7 legal side: a **promoted** enum (constant bodies)
/// prints `enum` syntax, so `case CONST:` is legal again — both when the enum is
/// the output root (the T0 fixture `EnumBodySwitch`, cross-class switch) and
/// when it is a nested enum inside another class's file.
#[test]
fn a_promoted_enum_restores_the_case_labels() {
    let work = work_dir("promoted-switch-top");
    let classes = compile_sources(&work, &fixture_dir("EnumBodySwitch").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    assert_eq!(batch.summary.placeholders, 0, "{}", batch.summary);
    assert_eq!(batch.summary.degraded, 0, "{}", batch.summary);
    let source = fs::read_to_string(out.join("demo/EnumBodySwitch.java")).expect("switch source");
    assert!(
        source.contains("case LOW:") && source.contains("case HIGH:"),
        "the cross-class switch on a promoted enum keeps its case labels:\n{source}"
    );
    assert!(
        !source.contains("$SwitchMap$"),
        "a promoted enum never prints the switch map:\n{source}"
    );

    let work = work_dir("promoted-switch-nested");
    let classes = compile_sources(&work, &fixture_dir("EnumBodyNestedEnum").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    assert_eq!(batch.summary.placeholders, 0, "{}", batch.summary);
    assert_eq!(batch.summary.degraded, 0, "{}", batch.summary);
    let source = fs::read_to_string(out.join("demo/EnumBodyNestedEnum.java")).expect("host source");
    assert!(
        source.contains("case SMALL:") && source.contains("case LARGE:"),
        "a switch on a nested promoted enum keeps its case labels:\n{source}"
    );
    assert!(
        !source.contains("$SwitchMap$"),
        "a nested promoted enum never prints the switch map:\n{source}"
    );
}

/// ADR 0021 §4: an anonymous class in a promoted enum's `static {}` is not a
/// constant body. It walks the ADR 0015 ladder, finds no host method to inline
/// into, and is written as a same-package top-level class; the enum still
/// promotes and the whole tree recompiles and behaves the same.
#[test]
fn an_anonymous_class_in_a_promoted_static_block_stays_a_standalone_class() {
    let work = work_dir("promoted-static-anon");
    let classes = compile_sources(&work, &fixture_dir("EnumBodyStaticAnon").join("src"));
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    assert_eq!(batch.summary.candidates, 3, "{}", batch.summary);
    assert_eq!(batch.summary.files, 2, "{}", batch.summary);
    assert_eq!(batch.summary.failed, 0, "{}", batch.summary);
    assert_eq!(batch.summary.placeholders, 0, "{}", batch.summary);
    assert_eq!(batch.summary.degraded, 1, "{}", batch.summary);

    let host = fs::read_to_string(out.join("demo/EnumBodyStaticAnon.java")).expect("host source");
    assert!(
        host.contains("enum EnumBodyStaticAnon"),
        "the enum still promotes:\n{host}"
    );
    assert!(
        host.contains("static {") && host.contains("new demo.EnumBodyStaticAnon$2()"),
        "the static block names the standalone class:\n{host}"
    );
    let standalone =
        fs::read_to_string(out.join("demo/EnumBodyStaticAnon$2.java")).expect("standalone source");
    assert!(
        standalone.contains("class EnumBodyStaticAnon$2 implements Runnable"),
        "the anonymous class is a same-package top-level class:\n{standalone}"
    );

    let recompiled = recompile(&support::javac8(), &work, &out);
    let expected = behavior(&classes, "demo.EnumBodyStaticAnon");
    let actual = behavior(&recompiled, "demo.EnumBodyStaticAnon");
    assert_eq!(actual, expected, "the promoted enum behaves the same");
}

/// ADR 0021 §9 negative: a single-class input of `E$1.class` has no host enum.
#[test]
fn an_unhosted_constant_body_is_a_class_level_failure() {
    let work = work_dir("negative-unhosted");
    let classes = compile_sources(&work, &fixture_dir("EnumBody").join("src"));
    let body = classes.join("demo/EnumBody$1.class");
    let output = run(&[body.to_str().expect("path")]);
    assert_failure(&output, 5, DiagCode::EnumConstantBodyUnhosted.as_str());
}

/// ADR 0021 §9 negative: a single-class input of `E.class` without its body.
#[test]
fn a_missing_constant_body_is_a_class_level_failure() {
    let work = work_dir("negative-missing-body");
    let classes = compile_sources(&work, &fixture_dir("EnumBody").join("src"));
    let host = classes.join("demo/EnumBody.class");
    let output = run(&[host.to_str().expect("path")]);
    assert_failure(&output, 5, DiagCode::EnumConstantBodyUnsupported.as_str());
}

/// ADR 0021 §6: a member enum whose own host is missing cannot be written, but
/// the enum itself *is* in the input unit. Its constant body keeps
/// `EnumConstantBodyUnhosted`, and the message must say why the host has no
/// place to live instead of claiming the host is absent.
#[test]
fn a_body_of_an_unwritable_host_enum_names_the_real_reason() {
    let work = work_dir("negative-unwritable-host");
    let classes = compile_sources(&work, &fixture_dir("EnumBodyNestedEnum").join("src"));
    // Drop the outer class: `Kind` loses its host and `Kind$1` loses its enum.
    let input = work.join("input");
    fs::create_dir_all(input.join("demo")).expect("input dir");
    for entry in fs::read_dir(classes.join("demo")).expect("classes dir") {
        let path = entry.expect("entry").path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("file name");
        if name == "EnumBodyNestedEnum.class" {
            continue;
        }
        fs::copy(&path, input.join("demo").join(name))
            .unwrap_or_else(|error| panic!("copy {}: {error}", path.display()));
    }
    let out = work.join("out");
    let output = run(&[
        "-o",
        out.to_str().expect("out"),
        input.to_str().expect("path"),
    ]);
    assert_failure(&output, 6, DiagCode::EnumConstantBodyUnhosted.as_str());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("is in the input unit but cannot be written"),
        "the message must name the real reason:\n{stderr}"
    );
    assert!(
        stderr.contains("its own host demo/EnumBodyNestedEnum is not in the input unit"),
        "the message must carry the missing host chain:\n{stderr}"
    );
    assert!(
        !stderr.contains("is not in the input unit, so constant body"),
        "the host enum is in the unit, so it must not be called absent:\n{stderr}"
    );
}

fn u2(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

/// Every `Fieldref`/`Methodref` whose member name is in `names`, as
/// `(name, constant-pool index)`. The classfile is javac 8 output, so a plain
/// constant-pool walk is enough to find the two references the test patches.
fn named_member_refs(bytes: &[u8], names: &[&str]) -> Vec<(String, u16)> {
    assert_eq!(&bytes[..4], [0xCA, 0xFE, 0xBA, 0xBE]);
    let count = u2(bytes, 8);
    let mut utf8: BTreeMap<u16, String> = BTreeMap::new();
    let mut name_and_type: BTreeMap<u16, u16> = BTreeMap::new();
    let mut members: Vec<(u16, u16)> = Vec::new();
    let mut at = 10;
    let mut index: u16 = 1;
    while index < count {
        let tag = bytes[at];
        at += 1;
        match tag {
            1 => {
                let len = u2(bytes, at) as usize;
                at += 2;
                let text = std::str::from_utf8(&bytes[at..at + len])
                    .unwrap_or_else(|error| panic!("constant pool utf8: {error}"));
                utf8.insert(index, text.to_string());
                at += len;
            }
            3 | 4 => at += 4,
            5 | 6 => {
                at += 8;
                index += 1;
            }
            7 | 8 | 16 | 19 | 20 => at += 2,
            9..=11 => {
                members.push((index, u2(bytes, at + 2)));
                at += 4;
            }
            12 => {
                name_and_type.insert(index, u2(bytes, at));
                at += 4;
            }
            15 => at += 3,
            17 | 18 => at += 4,
            other => panic!("unexpected constant-pool tag {other}"),
        }
        index += 1;
    }
    let mut found = Vec::new();
    for (member, nat) in members {
        let Some(name_index) = name_and_type.get(&nat) else {
            continue;
        };
        let Some(name) = utf8.get(name_index) else {
            continue;
        };
        if names.contains(&name.as_str()) {
            found.push((name.clone(), member));
        }
    }
    found
}

/// ADR 0021 §9 `EnumBodyNotPromotable`, the literal "a remaining statement
/// still reads the removed machinery" shape: the user `static {}` reads the
/// enum's own `ARR` field inside an `if` body. The test patches that `getstatic`
/// to `$VALUES`, so promoting would drop the field the kept statement names.
#[test]
fn a_remaining_statement_that_reads_the_removed_machinery_is_not_promotable() {
    let work = work_dir("negative-reads-machinery");
    let classes = compile_sources(&work, &fixture_dir("EnumBodyStaticIf").join("src"));
    let host = classes.join("demo/EnumBodyStaticIf.class");
    let mut bytes = fs::read(&host).unwrap_or_else(|error| panic!("read host: {error}"));
    let refs = named_member_refs(&bytes, &["ARR", "$VALUES"]);
    let index_of = |name: &str| {
        refs.iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, index)| *index)
    };
    let arr = index_of("ARR").expect("the enum declares ARR");
    let values = index_of("$VALUES").expect("javac emits the $VALUES field");
    let pattern = [0xB2, (arr >> 8) as u8, arr as u8];
    let positions: Vec<usize> = bytes
        .windows(3)
        .enumerate()
        .filter(|(_, window)| window == &pattern)
        .map(|(at, _)| at)
        .collect();
    assert_eq!(
        positions.len(),
        1,
        "the fixture must have exactly one `getstatic ARR` (the if body)"
    );
    let at = positions[0];
    bytes[at + 1..at + 3].copy_from_slice(&values.to_be_bytes());
    fs::write(&host, &bytes).unwrap_or_else(|error| panic!("write patched host: {error}"));

    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 6, "{}", batch.summary);
    let host = batch
        .candidates
        .iter()
        .find(|candidate| candidate.class == "demo/EnumBodyStaticIf")
        .expect("the enum is a candidate");
    assert_eq!(host.verdict, UnitVerdict::Failed);
    assert_eq!(host.failure, Some(DiagCode::EnumConstantBodyUnsupported));
    assert!(
        !out.join("demo/EnumBodyStaticIf.java").exists(),
        "an un-promotable enum writes no file"
    );

    let output = run(&[&classes.to_string_lossy(), "-o", &out.to_string_lossy()]);
    assert_failure(&output, 6, "EnumConstantBodyUnsupported");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("reads the enum machinery"),
        "the reason must name the removed machinery:\n{stderr}"
    );
}

/// ADR 0021 §9 negative: the constant creation is no longer recognisable as
/// enum machinery (here: the first constant's ordinal disagrees with its field
/// position), so the enum stays un-promoted and fails as a unit.
#[test]
fn a_non_promotable_constant_list_is_a_unit_failure() {
    let work = work_dir("negative-not-promotable");
    let classes = compile_sources(&work, &fixture_dir("EnumBody").join("src"));
    let host = classes.join("demo/EnumBody.class");
    let mut bytes = fs::read(&host).unwrap_or_else(|error| panic!("read host: {error}"));
    // `<clinit>` creates the first constant with `iconst_0` right before its
    // `invokespecial`; an `iconst_1` there makes the ordinal check fail. The
    // byte pair is unique in this fixture, and the length stays the same.
    let needle = [0x03u8, 0xb7];
    let mut patched = 0;
    for index in 0..bytes.len().saturating_sub(2) {
        if bytes[index..index + 2] == needle {
            bytes[index] = 0x04;
            patched += 1;
        }
    }
    assert_eq!(
        patched, 1,
        "the fixture must have one constant creation to patch"
    );
    fs::write(&host, &bytes).unwrap_or_else(|error| panic!("write host: {error}"));

    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 6, "{}", batch.summary);
    let host = batch
        .candidates
        .iter()
        .find(|candidate| candidate.class == "demo/EnumBody")
        .expect("the enum is a candidate");
    assert_eq!(host.verdict, UnitVerdict::Failed);
    assert_eq!(host.failure, Some(DiagCode::EnumConstantBodyUnsupported));
    assert!(
        host.degraded.is_empty() && host.report.is_none(),
        "a failed enum is not degraded and has no method report"
    );
    assert!(
        !out.join("demo/EnumBody.java").exists(),
        "a failed unit writes no file"
    );
}

/// ADR 0021 §9 `enum_body_release8`: a JDK 9+ `--release 8` enum promotes to
/// the same source as the javac 8 build (its `$values()` lowering is machinery
/// too). Soft axis: skipped when no JDK 9+ `javac` is installed.
#[test]
fn a_release8_enum_promotes_identically() {
    let Some(jdk9) = support::jdk9_javac() else {
        eprintln!("skipping enum_body_release8: no JDK 9+ javac found (spec §9.6 soft axis)");
        return;
    };
    let src = "tests/fixtures/units/EnumBody/src/demo/EnumBody.java";
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = work_dir("release8-promotion");
    let javac8 = support::javac8();
    support::verify_jdk8(&javac8);
    let source = root.join(src);
    let classes8 = compile_release8(&work, &javac8, std::slice::from_ref(&source), false);
    let classes9 = compile_release8(&work, &jdk9, &[source], true);
    let out8 = work.join("out8");
    let out9 = work.join("out9");
    let batch8 = decompile(&classes8, &out8);
    let batch9 = decompile(&classes9, &out9);
    assert_eq!(batch8.exit_code(), 0, "{}", batch8.summary);
    assert_eq!(batch9.exit_code(), 0, "{}", batch9.summary);
    let text8 = fs::read_to_string(out8.join("demo/EnumBody.java")).expect("javac 8 output");
    let text9 = fs::read_to_string(out9.join("demo/EnumBody.java")).expect("release 8 output");
    assert!(
        text9.contains("enum EnumBody"),
        "the release 8 build must promote too:\n{text9}"
    );
    assert_eq!(
        text8.replace("\r\n", "\n"),
        text9.replace("\r\n", "\n"),
        "both javac builds must promote to the same source"
    );
}

/// ADR 0025: a degraded enum compiled by JDK 9+ `--release 8` normalizes the
/// `$values()` store to the array literal javac 8 writes, keeps `$VALUES`, and
/// recompiles and behaves like the original. Soft axis, like the promotion one.
#[test]
fn a_release8_degraded_enum_normalizes_values() {
    let Some(jdk9) = support::jdk9_javac() else {
        eprintln!("skipping degraded $values: no JDK 9+ javac found (spec §9.6 soft axis)");
        return;
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let sources: Vec<PathBuf> = ["EnumComplex", "EnumComplexStatic"]
        .iter()
        .map(|name| root.join(format!("tests/fixtures/java/Enum/{name}.java")))
        .collect();
    let work = work_dir("release8-degraded-values");
    let classes = compile_release8(&work, &jdk9, &sources, true);
    let out = work.join("out");
    let batch = decompile(&classes, &out);
    assert_eq!(batch.exit_code(), 0, "{}", batch.summary);
    assert_eq!(batch.summary.failed, 0, "{}", batch.summary);
    for name in ["EnumComplex", "EnumComplexStatic"] {
        let source = fs::read_to_string(out.join(format!("demo/{name}.java")))
            .unwrap_or_else(|error| panic!("{name}: cannot read output: {error}"));
        assert!(
            !source.contains("$values"),
            "{name}: the helper must not survive:\n{source}"
        );
        assert!(
            source.contains("$VALUES"),
            "{name}: the field and its store must stay:\n{source}"
        );
        assert!(
            source.contains(&format!("$VALUES = new {name}[]")),
            "{name}: the store must be normalized to an array literal:\n{source}"
        );
        assert!(
            source.contains(&format!("final class {name}")),
            "{name} stays a degraded final class:\n{source}"
        );
        let recompiled = recompile(&support::javac8(), &work, &out);
        assert_eq!(
            behavior(&classes, &format!("demo.{name}")),
            behavior(&recompiled, &format!("demo.{name}")),
            "{name}: the recompiled tree must behave the same"
        );
    }
}
