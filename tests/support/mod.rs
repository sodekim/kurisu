//! Shared JDK discovery for the integration harnesses.
//!
//! `.mise.toml` is the single version source; tests use `JAVA_HOME` first and
//! fail rather than skip when JDK 8 is missing (spec §9.6).

#![allow(dead_code)]

pub mod javac_gate;
pub mod units;

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn jdk_tool(tool: &str) -> PathBuf {
    let executable = if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    };
    if let Some(home) = env::var_os("JAVA_HOME") {
        let candidate = PathBuf::from(home).join("bin").join(&executable);
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(executable)
}

pub fn javac8() -> PathBuf {
    jdk_tool("javac")
}

pub fn java8() -> PathBuf {
    jdk_tool("java")
}

pub fn verify_jdk8(javac: &Path) {
    let output = Command::new(javac)
        .arg("-version")
        .output()
        .unwrap_or_else(|error| {
            panic!("JDK 8 is required but {} failed: {error}", javac.display())
        });
    let version = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        version.contains("1.8"),
        "JDK 8 is required, but {} reports:\n{version}",
        javac.display()
    );
}

pub fn run_java(java: &Path, classpath: &Path, main: &str) -> String {
    run_java_paths(java, classpath.as_os_str(), main)
}

pub fn run_java_paths(java: &Path, classpath: &std::ffi::OsStr, main: &str) -> String {
    let output = Command::new(java)
        .arg("-cp")
        .arg(classpath)
        .arg(main)
        .output()
        .unwrap_or_else(|error| panic!("cannot run java for {main}: {error}"));
    assert!(
        output.status.success(),
        "java {main} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n")
}

pub fn join_classpath(paths: &[PathBuf]) -> std::ffi::OsString {
    env::join_paths(paths).expect("classpath entries")
}

fn tool_in_home(home: &Path, tool: &str) -> Option<PathBuf> {
    let executable = if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    };
    let candidate = home.join("bin").join(executable);
    candidate.is_file().then_some(candidate)
}

/// A JDK 9+ `javac` for the soft `--release 8` axis. Returns `None` when no
/// such toolchain is installed; the caller may skip that diagnostic axis.
pub fn jdk9_javac() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for key in ["JAVA9_HOME", "JDK9_HOME", "JAVA_HOME_25", "JAVA_25_HOME"] {
        if let Some(home) = env::var_os(key) {
            if let Some(javac) = tool_in_home(&PathBuf::from(home), "javac") {
                candidates.push(javac);
            }
        }
    }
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
        if let Ok(entries) = std::fs::read_dir(&installs) {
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
        let Ok(output) = Command::new(javac).arg("-version").output() else {
            return false;
        };
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        text.split_whitespace()
            .find_map(|word| {
                word.split('.')
                    .next()
                    .and_then(|major| major.parse::<u32>().ok())
            })
            .is_some_and(|version| version >= 9)
    })
}
