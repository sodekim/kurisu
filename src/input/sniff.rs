//! Content-based input sniffing (spec §5.1, ADR 0014 §4).
//!
//! Extensions are only used in messages: a directory is a directory, a
//! `CAFEBABE` head is a classfile, and a trailing ZIP EOCD record is a jar. A
//! renamed jar or a class file without an extension is recognised just the
//! same.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::diag::{DiagCode, DiagError, Stage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InputKind {
    ClassFile,
    Dir,
    Jar,
}

impl InputKind {
    #[allow(dead_code)]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            InputKind::ClassFile => "class file",
            InputKind::Dir => "directory",
            InputKind::Jar => "jar",
        }
    }
}

/// Longest comment an EOCD record can carry, plus the record itself.
const EOCD_WINDOW: usize = 65_535 + 22;

const EOCD_SIGNATURE: [u8; 4] = [b'P', b'K', 5, 6];

pub(crate) fn invalid(message: impl Into<String>) -> DiagError {
    DiagError::new(Stage::Input, DiagCode::InvalidClassfile, message)
}

/// Classify the positional argument by content (ADR 0014 §4).
pub(crate) fn detect(path: &Path) -> Result<InputKind, DiagError> {
    let metadata = fs::metadata(path)
        .map_err(|error| invalid(format!("cannot read {}: {error}", path.display())))?;
    if metadata.is_dir() {
        return Ok(InputKind::Dir);
    }
    if !metadata.is_file() {
        return Err(invalid(format!(
            "{} is neither a directory nor a class file",
            path.display()
        )));
    }
    let mut file = fs::File::open(path)
        .map_err(|error| invalid(format!("cannot read {}: {error}", path.display())))?;
    let mut magic = [0u8; 4];
    let read = file.read(&mut magic).unwrap_or(0);
    if read == 4 && magic == [0xca, 0xfe, 0xba, 0xbe] {
        return Ok(InputKind::ClassFile);
    }
    if tail_has_eocd(&mut file)
        .map_err(|error| invalid(format!("cannot read {}: {error}", path.display())))?
    {
        return Ok(InputKind::Jar);
    }
    Err(invalid(format!(
        "{} is neither a Java class file, a directory nor a jar",
        path.display()
    )))
}

/// True when the file ends with a ZIP EOCD record, read from the tail only.
pub(crate) fn tail_has_eocd(file: &mut fs::File) -> std::io::Result<bool> {
    let length = file.metadata()?.len();
    let window = u64::try_from(EOCD_WINDOW).unwrap_or(u64::MAX);
    let start = length.saturating_sub(window);
    file.seek(SeekFrom::Start(start))?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)?;
    Ok(has_eocd(&tail))
}

/// True when `bytes` ends with a ZIP end-of-central-directory record (allowing
/// a trailing comment). A jar with a prepended header still matches as long as
/// the record is inside the window.
pub(crate) fn has_eocd(bytes: &[u8]) -> bool {
    let start = bytes.len().saturating_sub(EOCD_WINDOW);
    bytes[start..]
        .windows(EOCD_SIGNATURE.len())
        .any(|window| window == EOCD_SIGNATURE)
}
