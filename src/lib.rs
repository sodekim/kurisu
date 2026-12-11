//! kurisu: a Java 8 class-file decompiler.

pub mod diag;

mod analysis;
mod classfile;
mod classpool;
mod cli;
mod convert;
mod drive;
mod emit;
mod inits;
mod input;
mod ir;
mod lambda;
mod lift;
mod model;
mod nest;
mod passes;
mod structure;
#[cfg(test)]
mod test_support;
mod types;

pub use diag::{
    Budget, DiagCode, DiagError, FallbackLevel, PassReport, PassStats, Stage, StructureStats,
};
pub use drive::{
    decompile, decompile_with, Artifact, DumpKind, DumpRequest, MethodReport, Options, Output,
    PassId, Report, Totals,
};

/// Binary entry point. The CLI lives in the library because the transitional
/// unit driver needs crate-internal input/pool types; `batch` (M1) takes this
/// over and this re-export goes away.
#[doc(hidden)]
pub use cli::run as run_cli;
