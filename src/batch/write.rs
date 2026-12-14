//! The ordered write plan and the atomic writer (spec §6, ADR 0017 §5, ADR
//! 0019 §7).
//!
//! One `.java` per output unit, `<out>/<pkg>/<Root>.java`. Files are written
//! "same-directory temp file + rename", a target that is a symlink is refused,
//! and a target path that the file system maps onto a file this run already
//! wrote is a `WriteFailed` that keeps the first writer.

use crate::diag::{DiagCode, DiagError, Stage};
use crate::model::ClassRef;
use std::fs;
use std::path::{Path, PathBuf};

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

/// How the target file system decides that two path spellings name the same
/// file: case folding (`Foo.java`/`foo.java`) and Unicode normalization
/// (`café` as NFC or NFD) belong to the volume, not to a table in kurisu
/// (ADR 0019 §7, spec §9.2 R5).
///
/// The trait is the seam: a real run asks the file system, and a platform whose
/// file system happens not to fold can still test the same-run collision rule
/// by injecting a folding double.
pub(crate) trait TargetIdentity {
    /// The identity of `path` on the target file system, or `None` when this
    /// spelling cannot name a file this run could have written.
    fn identity(&self, path: &Path) -> Option<PathBuf>;
}

/// The real answer: `canonicalize` resolves case-insensitive and
/// Unicode-normalizing spellings to the stored file.
struct FileSystemIdentity;

impl TargetIdentity for FileSystemIdentity {
    fn identity(&self, path: &Path) -> Option<PathBuf> {
        fs::canonicalize(path).ok()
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
    identity: Box<dyn TargetIdentity>,
}

struct Written {
    identity: Option<PathBuf>,
}

impl Writer {
    pub(crate) fn new(out: PathBuf) -> Self {
        Self::with_identity(out, Box::new(FileSystemIdentity))
    }

    /// The writer with an injected identity rule. Only a platform-independent
    /// test needs this: real runs always ask the file system (spec §9.2).
    pub(crate) fn with_identity(out: PathBuf, identity: Box<dyn TargetIdentity>) -> Self {
        Self {
            out,
            written: Vec::new(),
            failed_roots: Vec::new(),
            writes: Vec::new(),
            identity,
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
            #[cfg(windows)]
            if is_reparse_point(&metadata) {
                // `is_symlink` is not enough on Windows: a directory junction
                // is a reparse point but not a symlink, and it would otherwise
                // be refused only as "a directory" (ADR 0019 §7).
                return Err(WriteError::new(
                    final_path,
                    "the target is a reparse point (symbolic link or junction)",
                ));
            }
            if metadata.is_dir() {
                return Err(WriteError::new(final_path, "the target is a directory"));
            }
        }
        // The identity is asked of every spelling, not only of an existing
        // file: a file system that folds names answers for a spelling whose
        // file it created under another one (spec §9.2 R5).
        if let Some(identity) = self.identity.identity(&final_path) {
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
            identity: self.identity.identity(&final_path),
        });
        self.writes.push(relative.to_string());
        Ok(())
    }
}

/// Windows: a symbolic link or a junction is a reparse point. `is_symlink`
/// reports only the former, so the attribute bit is the honest test.
#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // `FILE_ATTRIBUTE_REPARSE_POINT` (winnt.h).
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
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

    /// A file system that folds names but is not the one CI runs on: the writer
    /// takes the fold as an injected rule, so the same-run collision can be
    /// pinned on every platform (spec §9.2 R5).
    struct FoldingIdentity {
        lower_case: bool,
        decompose: bool,
    }

    impl FoldingIdentity {
        fn case() -> Self {
            Self {
                lower_case: true,
                decompose: false,
            }
        }

        fn unicode() -> Self {
            Self {
                lower_case: false,
                decompose: true,
            }
        }
    }

    /// One canonical decomposition, enough to spell `café` both ways: a
    /// normalizing volume stores `e` + U+0301 whichever form it is given.
    fn normalize(text: &str) -> String {
        text.chars()
            .map(|ch| match ch {
                '\u{e9}' => "e\u{301}".to_string(),
                other => other.to_string(),
            })
            .collect()
    }

    impl TargetIdentity for FoldingIdentity {
        fn identity(&self, path: &Path) -> Option<PathBuf> {
            let mut folded = PathBuf::new();
            for component in path.components() {
                let mut text = component.as_os_str().to_string_lossy().into_owned();
                if self.lower_case {
                    text = text.to_lowercase();
                }
                if self.decompose {
                    text = normalize(&text);
                }
                folded.push(text);
            }
            Some(folded)
        }
    }

    #[test]
    fn a_case_folding_file_system_refuses_a_same_run_collision() {
        let dir = scratch("injected-case");
        let mut writer = Writer::with_identity(dir.clone(), Box::new(FoldingIdentity::case()));
        writer
            .write("p/Foo.java", "class Foo {}\n")
            .expect("first write");
        let error = writer
            .write("p/foo.java", "class foo {}\n")
            .expect_err("a case-folding volume has one file, not two");
        assert_eq!(error.path, dir.join("p/foo.java"));
        assert_eq!(
            fs::read_to_string(dir.join("p/Foo.java")).expect("first file"),
            "class Foo {}\n",
            "the first writer keeps the file"
        );
        assert_eq!(writer.writes(), ["p/Foo.java"]);
    }

    #[test]
    fn a_normalizing_file_system_refuses_a_same_run_collision() {
        let dir = scratch("injected-unicode");
        let mut writer = Writer::with_identity(dir.clone(), Box::new(FoldingIdentity::unicode()));
        let composed = "p/caf\u{e9}.java";
        let decomposed = "p/cafe\u{301}.java";
        assert_ne!(composed.as_bytes(), decomposed.as_bytes());
        writer
            .write(composed, "class Cafe {}\n")
            .expect("first write");
        let error = writer
            .write(decomposed, "class Cafe2 {}\n")
            .expect_err("an NFC/NFD pair is one file on a normalizing volume");
        assert_eq!(error.path, dir.join(decomposed));
        assert_eq!(
            fs::read_to_string(dir.join(composed)).expect("first file"),
            "class Cafe {}\n",
            "the first writer keeps the file"
        );
        assert_eq!(writer.writes(), [composed]);
    }

    /// Windows: a junction is a reparse point but not a symlink, so it needs
    /// its own refusal branch. Creating one needs no privilege; when the
    /// platform refuses to create it there is nothing to test.
    #[cfg(windows)]
    #[test]
    fn a_windows_junctioned_target_is_refused() {
        let dir = scratch("junction");
        fs::create_dir_all(dir.join("p")).expect("package dir");
        let outside = dir.join("outside");
        fs::create_dir_all(&outside).expect("outside dir");
        let target = dir.join("p/A.java");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&target)
            .arg(&outside)
            .output();
        let Ok(status) = status else {
            return;
        };
        if !status.status.success() {
            // No junction support on this volume (or no cmd): nothing to test.
            return;
        }
        let mut writer = Writer::new(dir.clone());
        let error = writer
            .write("p/A.java", "class A {}\n")
            .expect_err("a junction target must be refused");
        assert_eq!(error.path, target);
        assert!(writer.writes().is_empty());
        assert!(
            fs::read_dir(&outside)
                .expect("outside dir")
                .next()
                .is_none(),
            "nothing may be written through the junction"
        );
    }

    /// Windows: a file symlink needs a privilege or developer mode; the test
    /// runs where the platform allows it and says nothing where it does not.
    #[cfg(windows)]
    #[test]
    fn a_windows_symlinked_target_is_refused() {
        let dir = scratch("win-symlink");
        fs::create_dir_all(dir.join("p")).expect("package dir");
        let outside = dir.join("outside.java");
        fs::write(&outside, "class Outside {}\n").expect("outside file");
        let target = dir.join("p/A.java");
        if std::os::windows::fs::symlink_file(&outside, &target).is_err() {
            return;
        }
        let mut writer = Writer::new(dir.clone());
        let error = writer
            .write("p/A.java", "class A {}\n")
            .expect_err("a symlinked target must be refused");
        assert_eq!(error.path, target);
        assert_eq!(
            fs::read_to_string(&outside).expect("read through the link"),
            "class Outside {}\n"
        );
        assert!(writer.writes().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_target_is_refused_unix() {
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
