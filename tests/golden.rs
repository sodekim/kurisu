//! T1 golden checks for the branching fixtures.
//!
//! Region and body dumps are byte-compared against `tests/golden`. There is no
//! bless mode: a golden change is a review decision. Dumps are also run twice
//! and must be identical (IR contract §8).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FIXTURES: [&str; 3] = ["IfElse", "ShortCircuitTernary", "NestedIf"];

#[test]
fn t1_branching_goldens() {
    let javac = jdk_tool("javac");
    verify_jdk8(&javac);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let bin = env!("CARGO_BIN_EXE_kurisu");
    let work_root = root.join("target/golden");
    let _ = fs::remove_dir_all(&work_root);

    for fixture in FIXTURES {
        let source = root
            .join("tests/fixtures/java")
            .join(fixture)
            .join(format!("{fixture}.java"));
        let classes = work_root.join(fixture).join("classes");
        fs::create_dir_all(&classes)
            .unwrap_or_else(|error| panic!("{fixture}: cannot create output: {error}"));
        let compile = Command::new(&javac)
            .args(["-J-Duser.language=en", "-encoding", "UTF-8", "-g", "-d"])
            .arg(&classes)
            .arg(&source)
            .output()
            .unwrap_or_else(|error| panic!("{fixture}: cannot run javac: {error}"));
        assert!(
            compile.status.success(),
            "{fixture}: javac 8 failed:\n{}",
            String::from_utf8_lossy(&compile.stderr)
        );
        let class_file = classes.join("demo").join(format!("{fixture}.class"));
        let bytes = fs::read(&class_file)
            .unwrap_or_else(|error| panic!("{fixture}: cannot read class: {error}"));
        let output = kurisu::decompile(&bytes)
            .unwrap_or_else(|error| panic!("{fixture}: decompile failed: {error:?}"));
        assert_eq!(output.exit_code(), 0, "{fixture}: unexpected placeholder");
        assert_eq!(
            output.report.totals.placeholders, 0,
            "{fixture}: unexpected placeholder"
        );
        assert_eq!(
            output.report.totals.fallback_none, output.report.totals.methods,
            "{fixture}: regular fixture must not use D/S fallbacks"
        );
        for method in &output.report.methods {
            if let Some(stats) = &method.stats {
                assert_eq!(
                    stats.fallback_level,
                    kurisu::FallbackLevel::None,
                    "{fixture}: {} uses a fallback",
                    method.name
                );
            }
        }
        let golden_dir = root.join("tests/golden").join(fixture);
        let mut expected: Vec<String> = Vec::new();

        for (kind, extension) in [("body", "ir"), ("region", "region")] {
            let first = run_dump(bin, &class_file, kind);
            let second = run_dump(bin, &class_file, kind);
            assert_eq!(
                first, second,
                "{fixture}: --dump={kind} is not deterministic"
            );
            for (index, section) in split_sections(&first, kind).into_iter().enumerate() {
                let name = section_name(&section, kind)
                    .unwrap_or_else(|| panic!("{fixture}: malformed {kind} section"));
                if name == "<init>" || name == "<clinit>" {
                    continue;
                }
                let file = format!("{index}_{name}.{extension}");
                expected.push(file.clone());
                let path = golden_dir.join(&file);
                let golden = fs::read_to_string(&path).unwrap_or_else(|error| {
                    panic!("{fixture}: missing golden {}\n{error}", path.display())
                });
                assert_eq!(
                    section, golden,
                    "{fixture}: {kind} golden differs for {}\n--- actual ---\n{section}\n--- golden ---\n{golden}",
                    path.display()
                );
            }
        }

        let mut actual: Vec<String> = fs::read_dir(&golden_dir)
            .unwrap_or_else(|error| {
                panic!(
                    "{fixture}: cannot read golden directory {}: {error}",
                    golden_dir.display()
                )
            })
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().is_file())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        actual.sort();
        expected.sort();
        assert_eq!(
            actual, expected,
            "{fixture}: golden directory contains stale files"
        );
    }
}

fn run_dump(bin: &str, class_file: &Path, kind: &str) -> String {
    let output: Output = Command::new(bin)
        .arg(format!("--dump={kind}"))
        .arg(class_file)
        .output()
        .unwrap_or_else(|error| panic!("cannot run kurisu: {error}"));
    assert_eq!(
        output.status.code(),
        Some(0),
        "--dump={kind} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn split_sections(text: &str, kind: &str) -> Vec<String> {
    let prefix = format!("{kind} ");
    let mut sections: Vec<String> = Vec::new();
    let mut current = String::new();
    for line in text.split_inclusive('\n') {
        if line.starts_with(&prefix) && !current.is_empty() {
            sections.push(std::mem::take(&mut current));
        }
        current.push_str(line);
    }
    if !current.is_empty() {
        sections.push(current);
    }
    sections
}

fn section_name<'a>(section: &'a str, kind: &str) -> Option<&'a str> {
    section.strip_prefix(kind)?.split_whitespace().next()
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
    let output = Command::new(javac)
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
