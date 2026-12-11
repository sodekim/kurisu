//! The ordered write plan and the atomic writer (spec §6, ADR 0017 §5, ADR
//! 0019 §7).
//!
//! One `.java` per output unit, `<out>/<pkg>/<Root>.java`. Files are written
//! "same-directory temp file + rename", a target that is a symlink is refused,
//! and a target path that the file system maps onto a file this run already
//! wrote is a `WriteFailed` that keeps the first writer.

use std::fs;
use std::path::{Path, PathBuf};

use crate::diag::{DiagCode, DiagError, Stage};
use crate::model::ClassRef;

/// The single ordering key of the write plan: the output root's internal name
/// in byte order (ADR 0024 §5). A standalone fallback root carries the host
/// name as a prefix, so its host always sorts first.
pub(crate) fn order_key(root: &ClassRef) -> &[u8] {
    root.as_str().as_bytes()
}

/// Preflight the output root: create it when missing and prove it is a
/// writable directory (ADR 0017 §5). Failing here is a unit-level 3, before
/// any class is processed.
pub(crate) fn preflight(out: &Path) -> Result<(), DiagError> {
    fs::create_dir_all(out).map_err(|error| {
        DiagError::new(
            Stage::Input,
            DiagCode::InvalidClassfile,
            format!("cannot create output root {}: {error}", out.display()),
        )
    })?;
    if !out.is_dir() {
        return Err(DiagError::new(
            Stage::Input,
            DiagCode::InvalidClassfile,
            format!("output root {} is not a directory", out.display()),
        ));
    }
    let probe = out.join(format!(".kurisu-probe-{}.tmp", std::process::id()));
    fs::write(&probe, b"").map_err(|error| {
        DiagError::new(
            Stage::Input,
            DiagCode::InvalidClassfile,
            format!("output root {} is not writable: {error}", out.display()),
        )
    })?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

/// Why one file could not be written. The batch reports it as `WriteFailed`
/// with the target path in the message.
#[derive(Debug)]
pub(crate) struct WriteError {
    pub(crate) path: PathBuf,
    pub(crate) reason: String,
}

impl WriteError {
    fn new(path: PathBuf, reason: impl Into<String>) -> Self {
        Self {
            path,
            reason: reason.into(),
        }
    }
}

/// Sequential writer for one run. The caller feeds units in plan order; the
/// writer keeps the identity (device + inode) of every file it wrote so a
/// second unit that the file system maps onto the same file is refused.
pub(crate) struct Writer {
    out: PathBuf,
    /// Files written by this run, in plan order.
    written: Vec<Written>,
    /// Output roots whose own write failed; a fallback root depends on it.
    failed_roots: Vec<ClassRef>,
    writes: Vec<String>,
}

struct Written {
    identity: Option<PathBuf>,
}

/// Target-file identity, taken from the file system rather than from a case or
/// Unicode table: the file system decides what "the same path" means
/// (ADR 0019 §7). `canonicalize` resolves case-insensitive and Unicode-normal
/// spellings to the stored file, which is exactly the comparison this rule
/// needs.
fn identity(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path).ok()
}

impl Writer {
    pub(crate) fn new(out: PathBuf) -> Self {
        Self {
            out,
            written: Vec::new(),
            failed_roots: Vec::new(),
            writes: Vec::new(),
        }
    }

    /// Successful relative paths in write order (`/` separated).
    pub(crate) fn writes(&self) -> &[String] {
        &self.writes
    }

    /// True when this unit depends on an output root whose write already
    /// failed: the dependent file is skipped instead of producing half a tree
    /// (ADR 0017 §5).
    pub(crate) fn depends_on_failed_root(&self, root: &ClassRef) -> bool {
        let name = root.as_str();
        self.failed_roots.iter().any(|failed| {
            name.len() > failed.as_str().len()
                && name.as_bytes().starts_with(failed.as_str().as_bytes())
                && name.as_bytes().get(failed.as_str().len()) == Some(&b'$')
        })
    }

    pub(crate) fn fail_root(&mut self, root: &ClassRef) {
        self.failed_roots.push(root.clone());
    }

    /// Write one output unit. `relative` is `/` separated and already carries
    /// the package path.
    pub(crate) fn write(&mut self, relative: &str, text: &str) -> Result<(), WriteError> {
        let final_path = self.out.join(relative);
        let directory = match final_path.parent() {
            Some(directory) => directory.to_path_buf(),
            None => self.out.clone(),
        };
        fs::create_dir_all(&directory).map_err(|error| {
            WriteError::new(
                final_path.clone(),
                format!("cannot create {}: {error}", directory.display()),
            )
        })?;

        if let Ok(metadata) = fs::symlink_metadata(&final_path) {
            if metadata.file_type().is_symlink() {
                return Err(WriteError::new(final_path, "the target is a symbolic link"));
            }
            if metadata.is_dir() {
                return Err(WriteError::new(final_path, "the target is a directory"));
            }
            if let Some(identity) = identity(&final_path) {
                if self
                    .written
                    .iter()
                    .any(|w| w.identity.as_ref() == Some(&identity))
                {
                    return Err(WriteError::new(
                        final_path,
                        "another output unit of this run already wrote this path",
                    ));
                }
            }
        }

        let file_name = match final_path.file_name().and_then(std::ffi::OsStr::to_str) {
            Some(name) => name.to_string(),
            None => {
                return Err(WriteError::new(
                    final_path,
                    "the target has no usable file name",
                ))
            }
        };
        let temp_path = directory.join(format!(".{}.{}.tmp", file_name, std::process::id()));
        if let Err(error) = fs::write(&temp_path, text) {
            let _ = fs::remove_file(&temp_path);
            return Err(WriteError::new(final_path, error.to_string()));
        }
        if let Err(error) = fs::rename(&temp_path, &final_path) {
            let _ = fs::remove_file(&temp_path);
            return Err(WriteError::new(final_path, error.to_string()));
        }
        self.written.push(Written {
            identity: identity(&final_path),
        });
        self.writes.push(relative.to_string());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("kurisu-batch-write")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn hosts_are_ordered_before_standalone_fallbacks() {
        let host = ClassRef::new("p/Outer");
        let first_fallback = ClassRef::new("p/Outer$1");
        let second_fallback = ClassRef::new("p/Outer$2Local");
        let other = ClassRef::new("p/Other");
        let mut roots = vec![
            other.clone(),
            second_fallback.clone(),
            first_fallback.clone(),
            host.clone(),
        ];
        roots.sort_by(|left, right| order_key(left).cmp(order_key(right)));
        assert_eq!(roots, vec![other, host, first_fallback, second_fallback]);
    }

    #[test]
    fn an_existing_file_from_an_earlier_run_is_overwritten() {
        let dir = scratch("overwrite");
        let mut first = Writer::new(dir.clone());
        first.write("p/A.java", "class A {}\n").expect("first run");
        // A second run starts with an empty plan: the leftover file is
        // covered by the ordinary overwrite rule (ADR 0017 §5).
        let mut second = Writer::new(dir.clone());
        second
            .write("p/A.java", "class A { int x; }\n")
            .expect("a later run may overwrite");
        let text = fs::read_to_string(dir.join("p/A.java")).expect("read back");
        assert!(text.contains("int x"));
        assert_eq!(second.writes(), ["p/A.java"]);
    }

    #[test]
    fn writing_the_same_target_twice_in_one_run_is_a_write_failure() {
        let dir = scratch("same-run");
        let mut writer = Writer::new(dir.clone());
        writer
            .write("p/A.java", "class A {}\n")
            .expect("first write");
        let error = writer
            .write("p/A.java", "class A { int x; }\n")
            .expect_err("the second write must be refused");
        assert_eq!(error.path, dir.join("p/A.java"));
        let text = fs::read_to_string(dir.join("p/A.java")).expect("read back");
        assert_eq!(text, "class A {}\n", "the first writer wins");
    }

    /// The collision is decided by the target file system, not by a case
    /// table: on a case-insensitive volume `Foo.java` and `foo.java` are one
    /// file, on a case-sensitive one they are two.
    #[test]
    fn case_only_path_differences_follow_the_file_system() {
        let dir = scratch("case-collision");
        let mut writer = Writer::new(dir.clone());
        writer
            .write("p/Foo.java", "class Foo {}\n")
            .expect("first write");
        let result = writer.write("p/foo.java", "class foo {}\n");

        if cfg!(any(windows, target_os = "macos")) {
            let error = result.expect_err("case-insensitive file systems collide");
            assert_eq!(error.path, dir.join("p/foo.java"));
        } else {
            result.expect("case-sensitive file systems keep both files");
            assert!(dir.join("p/Foo.java").is_file());
            assert!(dir.join("p/foo.java").is_file());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_target_is_refused() {
        let dir = scratch("symlink");
        fs::create_dir_all(dir.join("p")).expect("package dir");
        let outside = dir.join("outside.java");
        fs::write(&outside, "class Outside {}\n").expect("outside file");
        let target = dir.join("p/A.java");
        std::os::unix::fs::symlink(&outside, &target).expect("symlink");

        let mut writer = Writer::new(dir.clone());
        let error = writer
            .write("p/A.java", "class A {}\n")
            .expect_err("a symlinked target must be refused");
        assert_eq!(error.path, target);
        let text = fs::read_to_string(&outside).expect("read through the link");
        assert_eq!(text, "class Outside {}\n", "nothing may be written outside");
        assert!(writer.writes().is_empty());
    }

    #[test]
    fn a_package_directory_that_cannot_be_created_is_a_write_failure() {
        let dir = scratch("dir-squat");
        fs::write(dir.join("p"), b"not a directory").expect("squat the package path");
        let mut writer = Writer::new(dir.clone());
        let error = writer
            .write("p/A.java", "class A {}\n")
            .expect_err("a package directory squatter must fail the write");
        assert_eq!(error.path, dir.join("p/A.java"));
        assert!(writer.writes().is_empty());
    }

    #[test]
    fn temp_files_do_not_survive_a_write() {
        let dir = scratch("temp-cleanup");
        let mut writer = Writer::new(dir.clone());
        writer.write("p/A.java", "class A {}\n").expect("write");
        let mut names: Vec<String> = fs::read_dir(dir.join("p"))
            .expect("package dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        assert_eq!(names, ["A.java"]);
    }

    #[test]
    fn preflight_creates_and_proves_the_output_root() {
        let dir = scratch("preflight");
        let out = dir.join("nested/out");
        preflight(&out).expect("a fresh root is created");
        assert!(out.is_dir());
        assert!(fs::read_dir(&out).expect("read out").next().is_none());

        let file = dir.join("not-a-dir");
        fs::write(&file, b"x").expect("file");
        let error = preflight(&file).expect_err("a file is not a root");
        assert_eq!(error.code, DiagCode::InvalidClassfile);
    }
}
