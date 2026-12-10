//! T1 golden: checked-in body dumps, emitted source and the branching
//! fixtures' region dumps. There is deliberately no `--bless`; a mismatch is a
//! review item, and every dump is run twice to prove determinism.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kurisu::{decompile, decompile_with, Artifact, DumpKind, DumpRequest, Options};

const CASES: [(&str, &str, &str, &str); 12] = [
    (
        "FieldsStatics",
        "FieldsStatics",
        "FieldsStatics",
        "demo.FieldsStatics",
    ),
    (
        "LambdaCapture",
        "LambdaCapture",
        "LambdaCapture",
        "demo.LambdaCapture",
    ),
    ("MethodRefs", "MethodRefs", "MethodRefs", "demo.MethodRefs"),
    (
        "StringsCesu8",
        "StringsCesu8",
        "StringsCesu8",
        "demo.StringsCesu8",
    ),
    ("TypesCasts", "TypesCasts", "TypesCasts", "demo.TypesCasts"),
    (
        "ArraysVarargs",
        "ArraysVarargs",
        "ArraysVarargs",
        "demo.ArraysVarargs",
    ),
    ("CtorChain", "CtorChain", "CtorChain", "demo.CtorChain"),
    (
        "FieldInitFinal",
        "FieldInitFinal",
        "FieldInitFinal",
        "demo.FieldInitFinal",
    ),
    ("Enum", "Enum", "Enum", "demo.Enum"),
    ("EnumComplex", "Enum", "EnumComplex", "demo.EnumComplex"),
    ("EnumEmpty", "Enum", "EnumEmpty", "demo.EnumEmpty"),
    (
        "MemberInner",
        "MemberInner",
        "MemberInner",
        "demo.MemberInner$Inner",
    ),
];

const SWITCH: [(&str, &str); 2] = [
    ("SwitchInt", "demo.SwitchInt"),
    ("SwitchString", "demo.SwitchString"),
];

const BRANCHING: [(&str, &str); 3] = [
    ("IfElse", "demo.IfElse"),
    ("ShortCircuitTernary", "demo.ShortCircuitTernary"),
    ("NestedIf", "demo.NestedIf"),
];

const LOOPING: [(&str, &str); 3] = [
    ("WhileDoFor", "demo.WhileDoFor"),
    ("ForEach", "demo.ForEach"),
    ("NestedLabeled", "demo.NestedLabeled"),
];

const SYNC: [(&str, &str); 2] = [
    ("SyncBlock", "demo.SyncBlock"),
    ("SyncLoopReturn", "demo.SyncLoopReturn"),
];

const TRY: [(&str, &str); 4] = [
    ("TryCatch", "demo.TryCatch"),
    ("TryFinally", "demo.TryFinally"),
    ("TryNestedReturn", "demo.TryNestedReturn"),
    ("TryResources", "demo.TryResources"),
];

#[test]
fn golden_body_and_source() {
    let javac = jdk_tool("javac");
    verify_jdk8(&javac);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = root.join("target/golden");
    let _ = fs::remove_dir_all(&work);

    for (name, dir, source, main) in CASES {
        let bytes = compile_fixture(&javac, &root, &work, name, dir, source, main);
        let golden = root.join("tests/golden").join(name);

        let source = decompile_with(&bytes, &Options::default())
            .unwrap_or_else(|error| panic!("{name}: decompile failed: {error:?}"));
        assert_eq!(
            source.exit_code(),
            0,
            "{name}: expected no method placeholder"
        );
        let Artifact::Source {
            text, file_name, ..
        } = source.artifact
        else {
            panic!("{name}: expected source artifact");
        };
        assert_eq!(
            text,
            read_golden(&golden.join(&file_name)),
            "{name}: source golden"
        );
        for forbidden in ["\\u000a", "\\u000d", "\\u005c"] {
            assert!(
                !text.contains(forbidden),
                "{name}: source contains forbidden escape {forbidden}"
            );
        }

        let dump_options = Options {
            dump: Some(DumpRequest {
                kind: DumpKind::Body,
                after: None,
            }),
            ..Options::default()
        };
        let dumped = decompile_with(&bytes, &dump_options)
            .unwrap_or_else(|error| panic!("{name}: body dump failed: {error:?}"));
        let Artifact::Dump {
            text: dump_text, ..
        } = dumped.artifact
        else {
            panic!("{name}: expected dump artifact");
        };
        assert!(
            dump_text.ends_with('\n') && !dump_text.ends_with("\n\n"),
            "{name}: body dump must end with exactly one LF"
        );

        let sections = split_sections(&dump_text, "body");
        let methods: Vec<_> = dumped
            .report
            .methods
            .iter()
            .enumerate()
            .filter(|(_, method)| method.stats.is_some())
            .collect();
        assert_eq!(
            sections.len(),
            methods.len(),
            "{name}: every body method needs one dump section"
        );
        for ((index, method), section) in methods.iter().zip(&sections) {
            let stem = format!("{}_{}", index, method_file_stem(&method.name));
            assert_eq!(
                section,
                &read_golden(&golden.join(format!("{stem}.ir"))),
                "{name}: body golden {stem}"
            );
        }

        let again = decompile_with(&bytes, &Options::default())
            .unwrap_or_else(|error| panic!("{name}: second decompile failed: {error:?}"));
        let Artifact::Source {
            text: source_again, ..
        } = again.artifact
        else {
            panic!("{name}: expected source artifact on the second run");
        };
        assert_eq!(text, source_again, "{name}: source must be deterministic");
        let dumped_again = decompile_with(&bytes, &dump_options)
            .unwrap_or_else(|error| panic!("{name}: second body dump failed: {error:?}"));
        let Artifact::Dump {
            text: dump_again, ..
        } = dumped_again.artifact
        else {
            panic!("{name}: expected dump artifact on the second run");
        };
        assert_eq!(
            dump_text, dump_again,
            "{name}: body dump must be deterministic"
        );
    }
}

#[test]
fn branching_region_and_body_goldens() {
    let javac = jdk_tool("javac");
    verify_jdk8(&javac);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = root.join("target/golden-branches");
    let _ = fs::remove_dir_all(&work);

    for (name, main) in BRANCHING.into_iter().chain(LOOPING) {
        let bytes = compile_named_fixture(&javac, &root, &work, name, main);
        let golden = root.join("tests/golden").join(name);

        let output =
            decompile(&bytes).unwrap_or_else(|error| panic!("{name}: decompile failed: {error:?}"));
        assert_eq!(output.exit_code(), 0, "{name}: unexpected placeholder");
        assert_eq!(
            output.report.totals.placeholders, 0,
            "{name}: unexpected placeholder"
        );
        assert_eq!(
            output.report.totals.fallback_none, output.report.totals.methods,
            "{name}: regular fixture must not use D/S fallbacks"
        );
        for method in &output.report.methods {
            if let Some(stats) = &method.stats {
                assert_eq!(
                    stats.fallback_level,
                    kurisu::FallbackLevel::None,
                    "{name}: {} uses a fallback",
                    method.name
                );
                if name == "NestedLabeled" && method.name == "nested" {
                    assert_eq!(stats.labels, 1, "NestedLabeled: expected one label");
                    assert!(
                        stats.escape_edges >= 2,
                        "NestedLabeled: expected labeled break/continue escapes"
                    );
                }
            }
        }

        let mut expected: Vec<String> = Vec::new();
        for (kind, dump_kind, extension) in [
            ("body", DumpKind::Body, "ir"),
            ("region", DumpKind::Region, "region"),
        ] {
            let options = Options {
                dump: Some(DumpRequest {
                    kind: dump_kind,
                    after: None,
                }),
                ..Options::default()
            };
            let first = dump_text(&bytes, &options, name);
            let second = dump_text(&bytes, &options, name);
            assert_eq!(first, second, "{name}: --dump={kind} is not deterministic");
            let sections = split_sections(&first, kind);
            let dumped = decompile_with(
                &bytes,
                &Options {
                    dump: Some(DumpRequest {
                        kind: dump_kind,
                        after: None,
                    }),
                    ..Options::default()
                },
            )
            .unwrap_or_else(|error| panic!("{name}: {kind} dump failed: {error:?}"));
            let methods: Vec<_> = dumped
                .report
                .methods
                .iter()
                .filter(|method| method.stats.is_some())
                .collect();
            assert_eq!(
                sections.len(),
                methods.len(),
                "{name}: every {kind} method needs one dump section"
            );
            for (method, section) in methods.iter().zip(&sections) {
                if method.name == "<init>" || method.name == "<clinit>" {
                    continue;
                }
                let file = format!(
                    "{}_{}.{}",
                    method_index(&dumped, &method.name),
                    method.name,
                    extension
                );
                expected.push(file.clone());
                assert_eq!(
                    section,
                    &read_golden(&golden.join(&file)),
                    "{name}: {kind} golden {file}"
                );
            }
        }

        let mut actual: Vec<String> = fs::read_dir(&golden)
            .unwrap_or_else(|error| {
                panic!(
                    "{name}: cannot read golden directory {}: {error}",
                    golden.display()
                )
            })
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().is_file())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        actual.sort();
        expected.sort();
        assert_eq!(actual, expected, "{name}: stale golden files");
    }
}

/// Try fixtures keep the full T1 surface: `region`, `body` and the emitted
/// source, each byte-compared and each dump run twice for determinism.
#[test]
fn try_region_body_and_source_goldens() {
    full_surface_goldens("golden-try", &TRY, |name, text| {
        if name == "TryCatch" {
            assert!(
                text.contains("catch (IllegalStateException | IllegalArgumentException"),
                "TryCatch: the multi-catch alternation must be kept"
            );
        }
        if name == "TryFinally" {
            assert!(
                text.matches("} finally {").count() >= 3,
                "TryFinally: the folded finally bodies must be emitted: {text}"
            );
        }
        if name == "TryResources" {
            assert!(
                text.matches("try (").count() >= 2,
                "TryResources: try-with-resources headers must be emitted: {text}"
            );
        }
    });
}

/// Synchronized fixtures keep the full T1 surface: `region`, `body` and the
/// emitted source, each byte-compared and each dump run twice for
/// determinism. No fixture may fall back to a bare monitor or a placeholder.
#[test]
fn sync_region_body_and_source_goldens() {
    full_surface_goldens("golden-sync", &SYNC, |name, text| {
        assert!(
            text.contains("synchronized ("),
            "{name}: synchronized blocks must be emitted"
        );
        assert!(
            !text.contains("monitorenter") && !text.contains("monitorexit"),
            "{name}: bare monitor operations must not be emitted"
        );
        assert!(
            !text.contains("kurisu: SyncUnpaired"),
            "{name}: a paired block must not degrade"
        );
    });
}

/// Switch fixtures keep the full T1 surface: `region`, `body` and the emitted
/// source, each byte-compared and each dump run twice for determinism. The
/// string fixture's `.java` golden is what proves the javac `equals` if-chain
/// is kept instead of a reconstructed `switch` on `String`.
#[test]
fn switch_region_body_and_source_goldens() {
    full_surface_goldens("golden-switch", &SWITCH, |name, text| {
        if name == "SwitchString" {
            assert!(
                text.contains(".equals("),
                "{name}: the javac equals if-chain must be kept"
            );
            assert!(
                text.contains(".hashCode()"),
                "{name}: the desugared hash switch must be kept"
            );
        }
    });
}

fn full_surface_goldens(work_name: &str, cases: &[(&str, &str)], extra: impl Fn(&str, &str)) {
    let javac = jdk_tool("javac");
    verify_jdk8(&javac);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = root.join("target").join(work_name);
    let _ = fs::remove_dir_all(&work);

    for (name, main) in cases {
        let (name, main) = (*name, *main);
        let bytes = compile_named_fixture(&javac, &root, &work, name, main);
        let golden = root.join("tests/golden").join(name);

        let output =
            decompile(&bytes).unwrap_or_else(|error| panic!("{name}: decompile failed: {error:?}"));
        assert_eq!(output.exit_code(), 0, "{name}: unexpected placeholder");
        assert_eq!(
            output.report.totals.placeholders, 0,
            "{name}: unexpected placeholder"
        );
        assert_eq!(
            output.report.totals.fallback_none, output.report.totals.methods,
            "{name}: regular fixture must not use D/S fallbacks"
        );
        for method in &output.report.methods {
            if let Some(stats) = &method.stats {
                assert_eq!(
                    stats.fallback_level,
                    kurisu::FallbackLevel::None,
                    "{name}: {} uses a fallback",
                    method.name
                );
            }
        }

        let Artifact::Source {
            text, file_name, ..
        } = &output.artifact
        else {
            panic!("{name}: expected source artifact");
        };
        assert_eq!(
            *text,
            read_golden(&golden.join(file_name)),
            "{name}: source golden"
        );
        extra(name, text);

        let mut expected: Vec<String> = vec![file_name.clone()];
        for (kind, dump_kind, extension) in [
            ("body", DumpKind::Body, "ir"),
            ("region", DumpKind::Region, "region"),
        ] {
            let options = Options {
                dump: Some(DumpRequest {
                    kind: dump_kind,
                    after: None,
                }),
                ..Options::default()
            };
            let first = dump_text(&bytes, &options, name);
            let second = dump_text(&bytes, &options, name);
            assert_eq!(first, second, "{name}: --dump={kind} is not deterministic");
            let sections = split_sections(&first, kind);
            let dumped = decompile_with(&bytes, &options)
                .unwrap_or_else(|error| panic!("{name}: {kind} dump failed: {error:?}"));
            let methods: Vec<_> = dumped
                .report
                .methods
                .iter()
                .filter(|method| method.stats.is_some())
                .collect();
            assert_eq!(
                sections.len(),
                methods.len(),
                "{name}: every {kind} method needs one dump section"
            );
            for (method, section) in methods.iter().zip(&sections) {
                if method.name == "<init>" || method.name == "<clinit>" {
                    continue;
                }
                let file = format!(
                    "{}_{}.{}",
                    method_index(&dumped, &method.name),
                    method.name,
                    extension
                );
                expected.push(file.clone());
                assert_eq!(
                    section,
                    &read_golden(&golden.join(&file)),
                    "{name}: {kind} golden {file}"
                );
            }
        }

        let again = decompile_with(&bytes, &Options::default())
            .unwrap_or_else(|error| panic!("{name}: second decompile failed: {error:?}"));
        let Artifact::Source {
            text: source_again, ..
        } = again.artifact
        else {
            panic!("{name}: expected source artifact on the second run");
        };
        assert_eq!(
            *text, source_again,
            "{name}: emitted source must be deterministic"
        );

        let mut actual: Vec<String> = fs::read_dir(&golden)
            .unwrap_or_else(|error| {
                panic!(
                    "{name}: cannot read golden directory {}: {error}",
                    golden.display()
                )
            })
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().is_file())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        actual.sort();
        expected.sort();
        assert_eq!(actual, expected, "{name}: stale golden files");
    }
}

fn compile_fixture(
    javac: &Path,
    root: &Path,
    work: &Path,
    name: &str,
    dir: &str,
    source: &str,
    main: &str,
) -> Vec<u8> {
    let source_path = root
        .join("tests/fixtures/java")
        .join(dir)
        .join(format!("{source}.java"));
    let classes = work.join(name).join("classes");
    fs::create_dir_all(&classes)
        .unwrap_or_else(|error| panic!("{name}: cannot create {}: {error}", classes.display()));
    let output = Command::new(javac)
        .args(["-J-Duser.language=en", "-encoding", "UTF-8", "-g", "-d"])
        .arg(&classes)
        .arg(&source_path)
        .output()
        .unwrap_or_else(|error| panic!("{name}: cannot run javac: {error}"));
    assert!(
        output.status.success(),
        "{name}: javac failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let class_file = classes.join(main.replace('.', "/")).with_extension("class");
    fs::read(&class_file).unwrap_or_else(|error| panic!("{name}: cannot read class file: {error}"))
}

/// Fixtures whose source file is named after the fixture directory.
fn compile_named_fixture(
    javac: &Path,
    root: &Path,
    work: &Path,
    name: &str,
    main: &str,
) -> Vec<u8> {
    compile_fixture(javac, root, work, name, name, name, main)
}

fn dump_text(bytes: &[u8], options: &Options, name: &str) -> String {
    let dumped = decompile_with(bytes, options)
        .unwrap_or_else(|error| panic!("{name}: dump failed: {error:?}"));
    let Artifact::Dump { text, .. } = dumped.artifact else {
        panic!("{name}: expected dump artifact");
    };
    text
}

fn method_index(output: &kurisu::Output, name: &str) -> usize {
    output
        .report
        .methods
        .iter()
        .position(|method| method.name == name)
        .unwrap_or_else(|| panic!("missing method {name}"))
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

fn jdk_tool(tool: &str) -> PathBuf {
    let test_binary = if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    };
    if let Some(home) = env::var_os("JAVA_HOME") {
        let candidate = PathBuf::from(home).join("bin").join(&test_binary);
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(test_binary)
}

fn verify_jdk8(javac: &Path) {
    let output: Output = Command::new(javac)
        .arg("-version")
        .output()
        .unwrap_or_else(|error| {
            panic!(
                "JDK 8 is required but {} could not be executed: {error}",
                javac.display()
            )
        });
    let version = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        version.contains("1.8"),
        "JDK 8 is required, but {} reports:\n{}",
        javac.display(),
        version
    );
}
