//! TWR form B: JDK 9+ `--release 8` emits a different try-with-resources
//! desugaring than javac 8 (no `primary` local, suppression on the inbound
//! exception). The shape is a soft axis in spec §9.6, so this test looks for a
//! JDK 9+ `javac` and skips when none is installed; a JDK 8 compile/run of the
//! recompiled output is still mandatory.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tool_in_home(home: &Path, tool: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    };
    let candidate = home.join("bin").join(exe);
    candidate.is_file().then_some(candidate)
}

/// A JDK 9+ `javac` must understand `--release`. `JAVA9_HOME` wins, then the
/// mise installs, then whatever `javac` is on PATH.
fn jdk9_javac() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for key in ["JAVA9_HOME", "JDK9_HOME", "JAVA_HOME_25", "JAVA_25_HOME"] {
        if let Some(home) = env::var_os(key) {
            if let Some(javac) = tool_in_home(&PathBuf::from(home), "javac") {
                candidates.push(javac);
            }
        }
    }
    // Toolchain directories that may hold a newer JDK: the mise data dir and
    // the siblings of the active `JAVA_HOME`.
    let mut install_dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = env::var_os("MISE_DATA_DIR") {
        install_dirs.push(PathBuf::from(dir).join("installs/java"));
    }
    if let Some(appdata) = env::var_os("LOCALAPPDATA") {
        install_dirs.push(PathBuf::from(appdata).join("mise/installs/java"));
    }
    if let Some(home) = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME")) {
        install_dirs.push(PathBuf::from(home).join(".mise/installs/java"));
    }
    if let Some(home) = env::var_os("JAVA_HOME") {
        if let Some(parent) = PathBuf::from(home).parent() {
            install_dirs.push(parent.to_path_buf());
        }
    }
    for installs in install_dirs {
        if let Ok(entries) = fs::read_dir(&installs) {
            for entry in entries.flatten() {
                if let Some(javac) = tool_in_home(&entry.path(), "javac") {
                    candidates.push(javac);
                }
            }
        }
    }
    candidates.push(PathBuf::from(if cfg!(windows) {
        "javac.exe"
    } else {
        "javac"
    }));
    candidates.into_iter().find(|javac| {
        let output = Command::new(javac).arg("-version").output();
        let Ok(output) = output else {
            return false;
        };
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        // "javac 25.0.5" / "javac 1.8.0_504": the leading run of the version
        // token is the feature release.
        let version = text
            .split_whitespace()
            .find_map(|word| {
                word.split('.')
                    .next()
                    .and_then(|major| major.parse::<u32>().ok())
            })
            .unwrap_or(0);
        version >= 9
    })
}

fn javac8() -> PathBuf {
    if let Some(home) = env::var_os("JAVA_HOME") {
        if let Some(javac) = tool_in_home(&PathBuf::from(home), "javac") {
            return javac;
        }
    }
    PathBuf::from(if cfg!(windows) { "javac.exe" } else { "javac" })
}

fn java8() -> PathBuf {
    if let Some(home) = env::var_os("JAVA_HOME") {
        if let Some(java) = tool_in_home(&PathBuf::from(home), "java") {
            return java;
        }
    }
    PathBuf::from(if cfg!(windows) { "java.exe" } else { "java" })
}

#[test]
fn form_b_try_with_resources_is_recognized() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = root.join("target/twr-form-b");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).unwrap_or_else(|error| panic!("cannot create work dir: {error}"));
    let source = root.join("tests/fixtures/java/TryResourcesB/TryResourcesB.java");

    let Some(jdk9) = jdk9_javac() else {
        eprintln!("skipping TWR form B: no JDK 9+ javac found (spec §9.6 soft axis)");
        return;
    };
    let classes = work.join("classes");
    fs::create_dir_all(&classes).unwrap_or_else(|error| panic!("cannot create classes: {error}"));
    let output = Command::new(&jdk9)
        .args([
            "-g",
            "--release",
            "8",
            "-nowarn",
            "-encoding",
            "UTF-8",
            "-d",
        ])
        .arg(&classes)
        .arg(&source)
        .output()
        .unwrap_or_else(|error| panic!("cannot run {}: {error}", jdk9.display()));
    assert!(
        output.status.success(),
        "{} --release 8 failed:\n{}",
        jdk9.display(),
        String::from_utf8_lossy(&output.stderr)
    );

    let class_file = classes.join("demo/TryResourcesB.class");
    let bytes =
        fs::read(&class_file).unwrap_or_else(|error| panic!("cannot read class file: {error}"));
    let decompiled =
        kurisu::decompile(&bytes).unwrap_or_else(|error| panic!("decompile failed: {error:?}"));
    assert_eq!(decompiled.exit_code(), 0, "unexpected placeholder");
    let kurisu::Artifact::Source { text, .. } = &decompiled.artifact else {
        panic!("expected source artifact");
    };
    assert!(
        text.matches("try (").count() >= 2,
        "form B must synthesize try-with-resources headers:\n{text}"
    );
    assert!(
        !text.contains("primary"),
        "form B has no primary local:\n{text}"
    );

    let decoded = work.join("decoded");
    fs::create_dir_all(&decoded).unwrap_or_else(|error| panic!("cannot create decoded: {error}"));
    let generated = decoded.join("demo/TryResourcesB.java");
    fs::create_dir_all(generated.parent().unwrap_or(&decoded)).ok();
    fs::write(&generated, text).unwrap_or_else(|error| panic!("cannot write source: {error}"));

    let recompiled = work.join("recompiled");
    fs::create_dir_all(&recompiled)
        .unwrap_or_else(|error| panic!("cannot create classes: {error}"));
    let compile = Command::new(javac8())
        .args(["-encoding", "UTF-8", "-d"])
        .arg(&recompiled)
        .arg(&generated)
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac 8: {error}"));
    assert!(
        compile.status.success(),
        "generated source failed javac 8:\n{}\n--- source ---\n{text}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let run = |classpath: &Path| {
        let output = Command::new(java8())
            .arg("-cp")
            .arg(classpath)
            .arg("demo.TryResourcesB")
            .output()
            .unwrap_or_else(|error| panic!("cannot run java: {error}"));
        assert!(
            output.status.success(),
            "java demo.TryResourcesB failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    assert_eq!(
        run(&classes),
        run(&recompiled),
        "form B recompiled output must match the original"
    );
}
