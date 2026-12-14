//! Byte providers on the resolution chain (ADR 0014 §1/§6, ADR 0016 §1).
//!
//! A [`ClassSource`] answers "bytes for this internal name" and nothing else.
//! The input unit owns the names it enumerated; `-cp` entries are looked up
//! lazily by path, never enumerated.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use zip::ZipArchive;

use crate::diag::DiagError;
use crate::input::sniff::{self, invalid};
use crate::model::{ClassRef, Failure};

/// One source's answer for a class name.
#[derive(Debug)]
pub(crate) enum SourceResult {
    Hit(Vec<u8>),
    Miss,
    Error(Failure),
}

impl SourceResult {
    fn from_io(error: std::io::Error) -> Self {
        if error.kind() == std::io::ErrorKind::NotFound {
            SourceResult::Miss
        } else {
            SourceResult::Error(Failure::Io)
        }
    }
}

pub(crate) trait ClassSource {
    fn bytes(&self, name: &ClassRef) -> SourceResult;
}

/// Container handle for an input unit: a directory root or an open jar.
pub(crate) struct UnitBytes {
    root: UnitRoot,
    /// Test-only counter proving that a read goes through this handle (the
    /// batch driver takes the bytes read while enumerating instead).
    #[cfg(test)]
    reads: std::cell::Cell<usize>,
}

enum UnitRoot {
    Dir(PathBuf),
    Zip(RefCell<ZipArchive<BufReader<fs::File>>>),
    /// A single classfile input: no container to seek in, just the bytes.
    Memory {
        location: String,
        bytes: Vec<u8>,
    },
}

impl UnitBytes {
    pub(crate) fn open_dir(root: &Path) -> Self {
        Self {
            root: UnitRoot::Dir(root.to_path_buf()),
            #[cfg(test)]
            reads: std::cell::Cell::new(0),
        }
    }

    pub(crate) fn open_zip(archive: ZipArchive<BufReader<fs::File>>) -> Self {
        Self {
            root: UnitRoot::Zip(RefCell::new(archive)),
            #[cfg(test)]
            reads: std::cell::Cell::new(0),
        }
    }

    pub(crate) fn open_memory(location: String, bytes: Vec<u8>) -> Self {
        Self {
            root: UnitRoot::Memory { location, bytes },
            #[cfg(test)]
            reads: std::cell::Cell::new(0),
        }
    }

    #[cfg(test)]
    pub(crate) fn reads(&self) -> usize {
        self.reads.get()
    }

    /// Read one enumerated entry by its unit location (`p/A.class`, `/`
    /// separated).
    pub(crate) fn read(&self, location: &str) -> SourceResult {
        #[cfg(test)]
        self.reads.set(self.reads.get() + 1);
        match &self.root {
            UnitRoot::Dir(root) => read_path(&root.join(location)),
            UnitRoot::Zip(archive) => {
                let mut archive = archive.borrow_mut();
                let read = match archive.by_name(location) {
                    Ok(mut entry) => {
                        let mut bytes = Vec::new();
                        match entry.read_to_end(&mut bytes) {
                            Ok(_) => SourceResult::Hit(bytes),
                            Err(_) => SourceResult::Error(Failure::Io),
                        }
                    }
                    Err(zip::result::ZipError::FileNotFound) => SourceResult::Miss,
                    Err(_) => SourceResult::Error(Failure::Io),
                };
                read
            }
            UnitRoot::Memory {
                location: stored,
                bytes,
            } => {
                if stored == location {
                    SourceResult::Hit(bytes.clone())
                } else {
                    SourceResult::Miss
                }
            }
        }
    }
}

fn read_path(path: &Path) -> SourceResult {
    match fs::read(path) {
        Ok(bytes) => SourceResult::Hit(bytes),
        Err(error) => SourceResult::from_io(error),
    }
}

/// The input unit as a [`ClassSource`]: only names from the unit index are
/// owned, and everything else is a `Miss` so the pool falls through to `-cp`.
#[derive(Clone)]
pub(crate) struct UnitSource {
    bytes: Rc<UnitBytes>,
    index: Rc<BTreeMap<ClassRef, String>>,
}

impl UnitSource {
    pub(crate) fn new(bytes: Rc<UnitBytes>, index: Rc<BTreeMap<ClassRef, String>>) -> Self {
        Self { bytes, index }
    }

    pub(crate) fn read_location(&self, location: &str) -> SourceResult {
        self.bytes.read(location)
    }
}

impl ClassSource for UnitSource {
    fn bytes(&self, name: &ClassRef) -> SourceResult {
        match self.index.get(name) {
            Some(location) => self.read_location(location),
            None => SourceResult::Miss,
        }
    }
}

/// One `-cp` entry: a directory or a jar/zip, opened once and read lazily.
pub(crate) struct ClasspathSource {
    root: UnitRoot,
}

impl ClasspathSource {
    /// Validate and open one `-cp` entry before any per-class work (ADR 0014
    /// §6): it must exist and be a directory or a jar with an EOCD record. A
    /// single `.class` file is not a valid entry.
    pub(crate) fn open(path: &Path) -> Result<Self, DiagError> {
        if path.is_dir() {
            return Ok(Self {
                root: UnitRoot::Dir(path.to_path_buf()),
            });
        }
        if !path.is_file() {
            return Err(invalid(format!(
                "classpath entry {} is not a directory or jar",
                path.display()
            )));
        }
        let mut file = fs::File::open(path)
            .map_err(|error| invalid(format!("cannot read {}: {error}", path.display())))?;
        let tail_is_zip = sniff::tail_has_eocd(&mut file)
            .map_err(|error| invalid(format!("cannot read {}: {error}", path.display())))?;
        if !tail_is_zip {
            return Err(invalid(format!(
                "classpath entry {} is not a directory or jar",
                path.display()
            )));
        }
        let archive = ZipArchive::new(BufReader::new(file)).map_err(|error| {
            invalid(format!(
                "classpath entry {} is not a readable jar: {error}",
                path.display()
            ))
        })?;
        Ok(Self {
            root: UnitRoot::Zip(RefCell::new(archive)),
        })
    }
}

impl ClassSource for ClasspathSource {
    fn bytes(&self, name: &ClassRef) -> SourceResult {
        let entry = format!("{}.class", name.as_str());
        match &self.root {
            UnitRoot::Dir(root) => read_path(&root.join(&entry)),
            UnitRoot::Zip(archive) => {
                let mut archive = archive.borrow_mut();
                let read = match archive.by_name(&entry) {
                    Ok(mut entry) => {
                        let mut bytes = Vec::new();
                        match entry.read_to_end(&mut bytes) {
                            Ok(_) => SourceResult::Hit(bytes),
                            Err(_) => SourceResult::Error(Failure::Io),
                        }
                    }
                    Err(zip::result::ZipError::FileNotFound) => SourceResult::Miss,
                    Err(_) => SourceResult::Error(Failure::Io),
                };
                read
            }
            // Classpath entries are never built from memory.
            UnitRoot::Memory { .. } => SourceResult::Miss,
        }
    }
}
