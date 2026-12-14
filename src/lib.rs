//! kurisu: a Java 8 class-file decompiler.

pub mod diag;

mod analysis;
mod assert_sugar;
mod batch;
mod classfile;
mod classpool;
mod cli;
mod convert;
mod drive;
mod emit;
mod enum_body;
mod hierarchy;
mod inits;
mod input;
mod ir;
mod lambda;
mod lift;
mod local_class;
mod model;
mod nest;
mod passes;
mod structure;
#[cfg(test)]
mod test_support;
mod types;

pub use batch::{decompile_unit, BatchOutput, CandidateReport, Summary, UnitVerdict};
pub use diag::{
    Budget, DiagCode, DiagError, FallbackLevel, PassReport, PassStats, Stage, StructureStats,
};
pub use drive::{
    decompile, decompile_with, Artifact, DumpKind, DumpRequest, MethodReport, Options, Output,
    PassId, Report, Totals,
};

/// Command-line entry point used by the `kurisu` binary: parses `argv`
/// (without the program name) and returns the process exit code. The surface is
/// `Vec<String> -> u8`, so it leaks no crate-internal type; the binary's `main`
/// only adds the top-level panic guard (spec §7).
pub use cli::run as run_cli;
