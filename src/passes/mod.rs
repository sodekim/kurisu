//! IR-B pass registry. The straight-line milestone only needs `names`; the
//! other passes are registered so CLI validation, `--dump-after` and
//! `PassReport` already read the single source of truth.

mod array_init;
mod coalesce;
mod compound_assign;
mod finally;
mod loop_form;
mod names;
mod new_object;
mod short_circuit;
mod string_concat;
mod ternary;
mod try_resources;

use crate::diag::{DiagError, PassReport, PassStats};
use crate::ir::Body;
use crate::model::Ctx;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PassId {
    Coalesce,
    TryResources,
    Finally,
    Synchronized,
    Names,
    NewObject,
    ShortCircuit,
    Ternary,
    StringConcat,
    LoopForm,
    ArrayInit,
    CompoundAssign,
}

impl PassId {
    pub const ALL: [PassId; 12] = [
        PassId::Coalesce,
        PassId::TryResources,
        PassId::Finally,
        PassId::Synchronized,
        PassId::Names,
        PassId::NewObject,
        PassId::ShortCircuit,
        PassId::Ternary,
        PassId::StringConcat,
        PassId::LoopForm,
        PassId::ArrayInit,
        PassId::CompoundAssign,
    ];

    pub fn name(self) -> &'static str {
        match self {
            PassId::Coalesce => "coalesce",
            PassId::TryResources => "try_resources",
            PassId::Finally => "finally",
            PassId::Synchronized => "synchronized",
            PassId::Names => "names",
            PassId::NewObject => "new_object",
            PassId::ShortCircuit => "short_circuit",
            PassId::Ternary => "ternary",
            PassId::StringConcat => "string_concat",
            PassId::LoopForm => "loop_form",
            PassId::ArrayInit => "array_init",
            PassId::CompoundAssign => "compound_assign",
        }
    }

    pub fn from_name(name: &str) -> Option<PassId> {
        PassId::ALL.into_iter().find(|pass| pass.name() == name)
    }
}

/// Name the locals of a constructor placeholder body. It never runs the full
/// pipeline (there is no body to rewrite), but `emit` still needs a name for
/// every head argument.
pub(crate) fn name_stub(body: &mut Body, ctx: &dyn Ctx) {
    names::run(body, ctx);
}

pub(crate) fn pipeline(
    body: &mut Body,
    ctx: &dyn Ctx,
    after: Option<PassId>,
) -> (PassReport, Vec<DiagError>, Option<Body>) {
    let mut report = PassReport::default();
    let mut diags = Vec::new();
    let mut snapshot = None;
    for pass in PassId::ALL {
        let stats = match pass {
            PassId::Coalesce => {
                let (stats, pass_diags) = coalesce::run(body);
                diags.extend(pass_diags);
                stats
            }
            PassId::TryResources => try_resources::run(body),
            PassId::Finally => finally::run(body),
            PassId::Names => names::run(body, ctx),
            PassId::NewObject => new_object::run(body, ctx),
            PassId::ShortCircuit => short_circuit::run(body, ctx),
            PassId::Ternary => ternary::run(body, ctx),
            PassId::StringConcat => string_concat::run(body, ctx),
            PassId::LoopForm => loop_form::run(body, ctx),
            PassId::ArrayInit => array_init::run(body, ctx),
            PassId::CompoundAssign => compound_assign::run(body, ctx),
            // Registered but owned by a later ticket (#31); a no-op is the
            // honest shape until the corresponding pass is implemented.
            PassId::Synchronized => PassStats::default(),
        };
        report.passes.push((pass.name(), stats));
        if Some(pass) == after {
            snapshot = Some(body.clone());
        }
    }
    (report, diags, snapshot)
}
