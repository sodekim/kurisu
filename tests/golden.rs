//! T1 golden: checked-in body dumps and emitted source for every positive
//! fixture. There is deliberately no `--bless`; a mismatch is a review item,
//! and every body/source is run twice to prove determinism.
//!
//! `tests/golden/<Class>` contains exactly `<index>_<method>.ir` and
//! `<Root>.java` files. Region dumps are local assertions: their snapshots
//! live under `tests/regions/`, outside the T1 golden tree (spec §7.6/§9.3).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use kurisu::{decompile, decompile_with, Artifact, DumpKind, DumpRequest, Options};

mod support;

struct Fixture {
    name: &'static str,
    dir: &'static str,
    source: &'static str,
    main: &'static str,
}

const FIXTURES: &[Fixture] = &[
    Fixture {
        name: "StraightArith",
        dir: "StraightArith",
        source: "StraightArith",
        main: "demo.StraightArith",
    },
    Fixture {
        name: "Branchy",
        dir: "Branchy",
        source: "Branchy",
        main: "Branchy",
    },
    Fixture {
        name: "IfElse",
        dir: "IfElse",
        source: "IfElse",
        main: "demo.IfElse",
    },
    Fixture {
        name: "ShortCircuitTernary",
        dir: "ShortCircuitTernary",
        source: "ShortCircuitTernary",
        main: "demo.ShortCircuitTernary",
    },
    Fixture {
        name: "NestedIf",
        dir: "NestedIf",
        source: "NestedIf",
        main: "demo.NestedIf",
    },
    Fixture {
        name: "SwitchInt",
        dir: "SwitchInt",
        source: "SwitchInt",
        main: "demo.SwitchInt",
    },
    Fixture {
        name: "SwitchString",
        dir: "SwitchString",
        source: "SwitchString",
        main: "demo.SwitchString",
    },
    Fixture {
        name: "MemberInner",
        dir: "MemberInner",
        source: "MemberInner",
        main: "demo.MemberInner$Inner",
    },
    Fixture {
        name: "FieldsStatics",
        dir: "FieldsStatics",
        source: "FieldsStatics",
        main: "demo.FieldsStatics",
    },
    Fixture {
        name: "StringsCesu8",
        dir: "StringsCesu8",
        source: "StringsCesu8",
        main: "demo.StringsCesu8",
    },
    Fixture {
        name: "TypesCasts",
        dir: "TypesCasts",
        source: "TypesCasts",
        main: "demo.TypesCasts",
    },
    Fixture {
        name: "WhileDoFor",
        dir: "WhileDoFor",
        source: "WhileDoFor",
        main: "demo.WhileDoFor",
    },
    Fixture {
        name: "ForEach",
        dir: "ForEach",
        source: "ForEach",
        main: "demo.ForEach",
    },
    Fixture {
        name: "NestedLabeled",
        dir: "NestedLabeled",
        source: "NestedLabeled",
        main: "demo.NestedLabeled",
    },
    Fixture {
        name: "CtorChain",
        dir: "CtorChain",
        source: "CtorChain",
        main: "demo.CtorChain",
    },
    Fixture {
        name: "FieldInitFinal",
        dir: "FieldInitFinal",
        source: "FieldInitFinal",
        main: "demo.FieldInitFinal",
    },
    Fixture {
        name: "Enum",
        dir: "Enum",
        source: "Enum",
        main: "demo.Enum",
    },
    Fixture {
        name: "EnumComplex",
        dir: "Enum",
        source: "EnumComplex",
        main: "demo.EnumComplex",
    },
    Fixture {
        name: "EnumEmpty",
        dir: "Enum",
        source: "EnumEmpty",
        main: "demo.EnumEmpty",
    },
    Fixture {
        name: "CtorHeadLambda",
        dir: "CtorHeadOpaque",
        source: "CtorHeadOpaque",
        main: "demo.CtorHeadOpaque",
    },
    Fixture {
        name: "LambdaCapture",
        dir: "LambdaCapture",
        source: "LambdaCapture",
        main: "demo.LambdaCapture",
    },
    Fixture {
        name: "MethodRefs",
        dir: "MethodRefs",
        source: "MethodRefs",
        main: "demo.MethodRefs",
    },
    Fixture {
        name: "ArraysVarargs",
        dir: "ArraysVarargs",
        source: "ArraysVarargs",
        main: "demo.ArraysVarargs",
    },
    Fixture {
        name: "TryCatch",
        dir: "TryCatch",
        source: "TryCatch",
        main: "demo.TryCatch",
    },
    Fixture {
        name: "TryFinally",
        dir: "TryFinally",
        source: "TryFinally",
        main: "demo.TryFinally",
    },
    Fixture {
        name: "TryNestedReturn",
        dir: "TryNestedReturn",
        source: "TryNestedReturn",
        main: "demo.TryNestedReturn",
    },
    Fixture {
        name: "TryResources",
        dir: "TryResources",
        source: "TryResources",
        main: "demo.TryResources",
    },
    Fixture {
        name: "GenericBridge",
        dir: "GenericBridge",
        source: "GenericBridge",
        main: "demo.GenericBridge",
    },
    Fixture {
        name: "TryResourcesFinally",
        dir: "TryResourcesFinally",
        source: "TryResourcesFinally",
        main: "demo.TryResourcesFinally",
    },
    Fixture {
        name: "TryResourcesMulti",
        dir: "TryResourcesMulti",
        source: "TryResourcesMulti",
        main: "demo.TryResourcesMulti",
    },
    Fixture {
        name: "AssertStatement",
        dir: "AssertStatement",
        source: "AssertStatement",
        main: "demo.AssertStatement",
    },
    Fixture {
        name: "ForInitHeader",
        dir: "ForInitHeader",
        source: "ForInitHeader",
        main: "demo.ForInitHeader",
    },
    Fixture {
        name: "ArrayFrames",
        dir: "ArrayFrames",
        source: "ArrayFrames",
        main: "demo.ArrayFrames",
    },
    Fixture {
        name: "NewArrayOperand",
        dir: "NewArrayOperand",
        source: "NewArrayOperand",
        main: "demo.NewArrayOperand",
    },
    Fixture {
        name: "BlankStaticFinal",
        dir: "BlankStaticFinal",
        source: "BlankStaticFinal",
        main: "demo.BlankStaticFinal",
    },
    Fixture {
        name: "InvokeSpecial",
        dir: "InvokeSpecial",
        source: "InvokeSpecial",
        main: "demo.InvokeSpecial",
    },
    Fixture {
        name: "SyncBlock",
        dir: "SyncBlock",
        source: "SyncBlock",
        main: "demo.SyncBlock",
    },
    Fixture {
        name: "SyncLoopReturn",
        dir: "SyncLoopReturn",
        source: "SyncLoopReturn",
        main: "demo.SyncLoopReturn",
    },
];

/// Structural fixtures whose region dumps are checked against local
/// snapshots. They are deliberately not part of the T1 golden tree.
const REGION_SNAPSHOTS: &[&str] = &[
    "IfElse",
    "ShortCircuitTernary",
    "NestedIf",
    "WhileDoFor",
    "ForEach",
    "NestedLabeled",
    "SwitchInt",
    "SwitchString",
    "TryCatch",
    "TryFinally",
    "TryNestedReturn",
    "TryResources",
    "SyncBlock",
    "SyncLoopReturn",
];

#[test]
fn golden_body_and_source_for_every_fixture() {
    let javac = support::jdk_tool("javac");
    support::verify_jdk8(&javac);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = root.join("target/golden");
    let _ = fs::remove_dir_all(&work);

    for fixture in FIXTURES {
        let bytes = compile_fixture(&javac, &root, &work, fixture);
        let golden = root.join("tests/golden").join(fixture.name);

        let output = decompile(&bytes)
            .unwrap_or_else(|error| panic!("{}: decompile failed: {error:?}", fixture.name));
        assert_eq!(
            output.exit_code(),
            0,
            "{}: expected no method placeholder",
            fixture.name
        );
        assert_eq!(
            output.report.totals.placeholders, 0,
            "{}: unexpected placeholder",
            fixture.name
        );
        assert_eq!(
            output.report.totals.fallback_none, output.report.totals.methods,
            "{}: regular fixture must not use D/S fallbacks",
            fixture.name
        );

        let Artifact::Source {
            text, file_name, ..
        } = &output.artifact
        else {
            panic!("{}: expected source artifact", fixture.name);
        };
        assert_eq!(
            *text,
            read_golden(&golden.join(file_name)),
            "{}: source golden",
            fixture.name
        );
        assert_single_trailing_lf(text, &format!("{}: source", fixture.name));
        for forbidden in ["\\u000a", "\\u000d", "\\u005c"] {
            assert!(
                !text.contains(forbidden),
                "{}: source contains forbidden escape {forbidden}",
                fixture.name
            );
        }

        let dump_options = Options {
            dump: Some(DumpRequest {
                kind: DumpKind::Body,
                after: None,
            }),
            ..Options::default()
        };
        let body_text = dump_text(&bytes, &dump_options, fixture.name);
        assert_no_diagnostics(&body_text, fixture.name, "body");
        assert_single_trailing_lf(&body_text, &format!("{}: body dump", fixture.name));

        let sections = split_sections(&body_text, "body");
        let methods = dumped_methods(&bytes, &dump_options, fixture.name);
        assert_eq!(
            sections.len(),
            methods.len(),
            "{}: every body method needs one dump section",
            fixture.name
        );

        let mut expected_files = vec![file_name.clone()];
        for ((index, method), section) in methods.iter().zip(&sections) {
            let stem = format!("{}_{}", index, method_file_stem(&method.name));
            let file = format!("{stem}.ir");
            expected_files.push(file.clone());
            let golden_text = read_golden(&golden.join(&file));
            assert_eq!(
                section, &golden_text,
                "{}: body golden {file}",
                fixture.name
            );
            assert_single_trailing_lf(&golden_text, &format!("{}: {file}", fixture.name));
        }

        let again = decompile_with(&bytes, &Options::default())
            .unwrap_or_else(|error| panic!("{}: second decompile failed: {error:?}", fixture.name));
        let Artifact::Source {
            text: source_again, ..
        } = again.artifact
        else {
            panic!(
                "{}: expected source artifact on the second run",
                fixture.name
            );
        };
        assert_eq!(
            *text, source_again,
            "{}: source must be deterministic",
            fixture.name
        );
        assert_eq!(
            body_text,
            dump_text(&bytes, &dump_options, fixture.name),
            "{}: body dump must be deterministic",
            fixture.name
        );

        expected_files.sort();
        assert_no_stale_files(&golden, &expected_files, fixture.name);
    }
}

#[test]
fn region_dumps_are_local_and_deterministic() {
    let javac = support::jdk_tool("javac");
    support::verify_jdk8(&javac);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = root.join("target/golden-regions");
    let _ = fs::remove_dir_all(&work);

    for name in REGION_SNAPSHOTS {
        let fixture = FIXTURES
            .iter()
            .find(|fixture| fixture.name == *name)
            .unwrap_or_else(|| panic!("{name}: missing fixture"));
        let bytes = compile_fixture(&javac, &root, &work, fixture);
        let snapshots = root.join("tests/regions").join(name);
        let options = Options {
            dump: Some(DumpRequest {
                kind: DumpKind::Region,
                after: None,
            }),
            ..Options::default()
        };
        let text = dump_text(&bytes, &options, name);
        assert_no_diagnostics(&text, name, "region");
        assert_single_trailing_lf(&text, &format!("{name}: region dump"));
        assert!(text.contains(" seq\n"), "{name}: region dump has no seq");

        let sections = split_sections(&text, "region");
        let methods = dumped_methods(&bytes, &options, name);
        assert_eq!(
            sections.len(),
            methods.len(),
            "{name}: every region method needs one dump section"
        );

        let mut expected_files = Vec::new();
        for ((index, method), section) in methods.iter().zip(&sections) {
            let file = format!("{}_{}.region", index, method_file_stem(&method.name));
            expected_files.push(file.clone());
            let golden_text = read_golden(&snapshots.join(&file));
            assert_eq!(section, &golden_text, "{name}: region snapshot {file}");
            assert_single_trailing_lf(&golden_text, &format!("{name}: {file}"));
        }
        expected_files.sort();
        assert_no_stale_files(&snapshots, &expected_files, name);

        assert_eq!(
            text,
            dump_text(&bytes, &options, name),
            "{name}: region dump must be deterministic"
        );
    }
}

fn dumped_methods(
    bytes: &[u8],
    options: &Options,
    name: &str,
) -> Vec<(usize, kurisu::MethodReport)> {
    let dumped = decompile_with(bytes, options)
        .unwrap_or_else(|error| panic!("{name}: dump failed: {error:?}"));
    dumped
        .report
        .methods
        .iter()
        .enumerate()
        .filter(|(_, method)| method.stats.is_some())
        .map(|(index, method)| (index, method.clone()))
        .collect()
}

/// P23 (ADR 0031): an array descriptor in a frame only reaches the output
/// without a `LocalVariableTable`, matching the T0 `debug = false` case.
fn debug_flag(fixture: &Fixture) -> &'static str {
    if fixture.name == "ArrayFrames" {
        "-g:none"
    } else {
        "-g"
    }
}

fn compile_fixture(javac: &Path, root: &Path, work: &Path, fixture: &Fixture) -> Vec<u8> {
    let source_path = root
        .join("tests/fixtures/java")
        .join(fixture.dir)
        .join(format!("{}.java", fixture.source));
    let classes = work.join(fixture.name).join("classes");
    fs::create_dir_all(&classes).unwrap_or_else(|error| {
        panic!(
            "{}: cannot create {}: {error}",
            fixture.name,
            classes.display()
        )
    });
    let output = Command::new(javac)
        .args([
            "-J-Duser.language=en",
            "-encoding",
            "UTF-8",
            debug_flag(fixture),
            "-d",
        ])
        .arg(&classes)
        .arg(&source_path)
        .output()
        .unwrap_or_else(|error| panic!("{}: cannot run javac: {error}", fixture.name));
    assert!(
        output.status.success(),
        "{}: javac failed:\n{}",
        fixture.name,
        String::from_utf8_lossy(&output.stderr)
    );
    let class_file = classes
        .join(fixture.main.replace('.', "/"))
        .with_extension("class");
    fs::read(&class_file)
        .unwrap_or_else(|error| panic!("{}: cannot read class file: {error}", fixture.name))
}

fn dump_text(bytes: &[u8], options: &Options, name: &str) -> String {
    let dumped = decompile_with(bytes, options)
        .unwrap_or_else(|error| panic!("{name}: dump failed: {error:?}"));
    let Artifact::Dump { text, .. } = dumped.artifact else {
        panic!("{name}: expected dump artifact");
    };
    text
}

fn split_sections(text: &str, kind: &str) -> Vec<String> {
    let prefix = format!("{kind} ");
    let mut sections = Vec::new();
    let mut current = String::new();
    for line in text.split_inclusive('\n') {
        if line.starts_with(&prefix) && !current.is_empty() {
            sections.push(normalize_section(&current));
            current.clear();
        }
        current.push_str(line);
    }
    if !current.is_empty() {
        sections.push(normalize_section(&current));
    }
    sections
}

fn normalize_section(raw: &str) -> String {
    let mut text = raw.trim_end_matches('\n').to_string();
    text.push('\n');
    text
}

fn method_file_stem(name: &str) -> String {
    name.trim_matches(|ch| ch == '<' || ch == '>').to_string()
}

fn read_golden(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read golden {}: {error}", path.display()))
}

fn assert_single_trailing_lf(text: &str, what: &str) {
    assert!(
        text.ends_with('\n') && !text.ends_with("\n\n"),
        "{what} must end with exactly one LF"
    );
}

fn assert_no_diagnostics(text: &str, name: &str, kind: &str) {
    for marker in ["error[", "warn["] {
        assert!(
            !text.contains(marker),
            "{name}: {kind} dump contains diagnostic text {marker}"
        );
    }
}

fn assert_no_stale_files(dir: &Path, expected: &[String], name: &str) {
    let mut actual: Vec<String> = fs::read_dir(dir)
        .unwrap_or_else(|error| {
            panic!(
                "{name}: cannot read golden directory {}: {error}",
                dir.display()
            )
        })
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    actual.sort();
    assert_eq!(actual, expected, "{name}: stale golden files");
}
