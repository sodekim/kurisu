//! IR-B pass registry. `PassId::ALL` is the single source of truth for the
//! pipeline, CLI `--dump-after` validation and `PassReport`.

mod accessors;
mod array_init;
mod coalesce;
mod compound_assign;
mod enum_switch;
mod finally;
mod loop_form;
mod names;
mod new_object;
mod short_circuit;
mod string_concat;
mod string_switch;
mod synchronized;
mod ternary;
mod try_resources;

use crate::diag::{DiagError, PassReport};
use crate::ir::Body;
use crate::model::{Ctx, SyntheticPlan, UnitPlan};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PassId {
    Coalesce,
    StringSwitch,
    Accessors,
    EnumSwitch,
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
    pub const ALL: [PassId; 15] = [
        PassId::Coalesce,
        PassId::StringSwitch,
        PassId::Accessors,
        PassId::EnumSwitch,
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
            PassId::StringSwitch => "string_switch",
            PassId::Accessors => "accessors",
            PassId::EnumSwitch => "enum_switch",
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

/// Run `PassId::ALL` over one body.
///
/// A pass can refuse the method: `Err` stops the pipeline there and the driver
/// writes a placeholder (spec §5.9, ADR 0022 §11). `after` snapshots the body
/// for `--dump-after` and is never set for the unit-level passes.
pub(crate) fn pipeline(
    body: &mut Body,
    ctx: &dyn Ctx,
    after: Option<PassId>,
    unit: &UnitPlan,
    synth: &mut SyntheticPlan,
) -> Result<(PassReport, Vec<DiagError>, Option<Body>), DiagError> {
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
            PassId::StringSwitch => string_switch::run(body),
            PassId::Accessors => accessors::run(body, ctx, unit, synth, &mut diags)?,
            PassId::EnumSwitch => enum_switch::run(body, ctx, unit, synth, &mut diags)?,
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
            PassId::Synchronized => synchronized::run(body),
        };
        report.passes.push((pass.name(), stats));
        if Some(pass) == after {
            snapshot = Some(body.clone());
        }
    }
    Ok((report, diags, snapshot))
}

#[cfg(test)]
mod tests {
    use super::PassId;

    #[test]
    fn pass_registry_has_fifteen_with_string_switch_second() {
        assert_eq!(PassId::ALL.len(), 15);
        assert_eq!(PassId::ALL[0], PassId::Coalesce);
        assert_eq!(PassId::ALL[1], PassId::StringSwitch);
        assert_eq!(PassId::ALL[2], PassId::Accessors);
        let names: Vec<&str> = PassId::ALL.iter().map(|pass| pass.name()).collect();
        assert_eq!(
            names,
            vec![
                "coalesce",
                "string_switch",
                "accessors",
                "enum_switch",
                "try_resources",
                "finally",
                "synchronized",
                "names",
                "new_object",
                "short_circuit",
                "ternary",
                "string_concat",
                "loop_form",
                "array_init",
                "compound_assign",
            ]
        );
        assert_eq!(
            PassId::from_name("string_switch"),
            Some(PassId::StringSwitch)
        );
    }
}
