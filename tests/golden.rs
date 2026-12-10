//! T1 golden: checked-in body dumps and emitted source for the two class-level
//! fixtures. There is deliberately no `--bless`; a mismatch is a review item.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kurisu::{decompile_with, Artifact, DumpKind, DumpRequest, Options};

const CASES: [(&str, &str); 2] = [
    ("FieldsStatics", "demo.FieldsStatics"),
    ("StringsCesu8", "demo.StringsCesu8"),
];

#[test]
fn golden_body_and_source() {
    let javac = jdk_tool("javac");
    verify_jdk8(&javac);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = root.join("target/golden");
    let _ = fs::remove_dir_all(&work);

    for (name, main) in CASES {
        let source_path = root
            .join("tests/fixtures/java")
            .join(name)
            .join(format!("{name}.java"));
        let classes = work.join(name).join("classes");
        fs::create_dir_all(&classes)
            .unwrap_or_else(|error| panic!("{name}: cannot create {}: {error}", classes.display()));
        let output = Command::new(&javac)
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
        let bytes = fs::read(&class_file)
            .unwrap_or_else(|error| panic!("{name}: cannot read class file: {error}"));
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

        let sections = split_body_sections(&dump_text);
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

fn split_body_sections(text: &str) -> Vec<String> {
    let mut sections = Vec::new();
    let mut current = String::new();
    for line in text.split_inclusive('\n') {
        if line.starts_with("body ") && !current.is_empty() {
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
