//! `enum_switch`: restore `switch (map[e.ordinal()])` to `switch (e) { case
//! RED: … }` from the holder's `<clinit>` (ADR 0022 §5/§6).
//!
//! The pass never prints `$SwitchMap$…` and never prints the holder class. A
//! map it cannot restore is either kept as an int switch with its own field
//! declaration (`EnumSwitchKept`, only when the field is a real declaration of
//! this run) or refused with a method-level `EnumSwitchUnresolved`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::diag::{DiagCode, DiagError, PassStats, Stage};
use crate::ir::body::{Body, Expr, ExprKind, Stmt, SwitchKey};
use crate::ir::value::LocalId;
use crate::ir::walk::{for_each_expr, for_each_stmt, stmt_children_mut};
use crate::model::{
    AccessFlags, ClassRef, CodeLookup, Ctx, MemberKey, MethodDescriptor, SyntheticPlan, TypeRef,
    UnitPlan,
};

const ORDINAL: &str = "()I";

pub(crate) fn run(
    body: &mut Body,
    ctx: &dyn Ctx,
    plan: &UnitPlan,
    synth: &mut SyntheticPlan,
    diags: &mut Vec<DiagError>,
) -> Result<PassStats, DiagError> {
    let mut cx = Switches {
        ctx,
        plan,
        synth,
        stats: PassStats::default(),
        kept: false,
    };
    let bindings = map_bindings(&body.root);
    restore_switches(&mut body.root, &bindings, &mut cx)?;
    prune_map_locals(&mut body.root);
    cx.check_remaining(&body.root)?;
    if cx.kept {
        diags.push(DiagError::new(
            Stage::Pass,
            DiagCode::EnumSwitchKept,
            format!(
                "{} keeps a $SwitchMap$ field and its int switch: the mapping is not restorable",
                ctx.this_class().source_name()
            ),
        ));
    }
    let mut stats = cx.stats;
    stats.changed = stats.rewritten > 0;
    Ok(stats)
}

struct Switches<'a> {
    ctx: &'a dyn Ctx,
    plan: &'a UnitPlan,
    synth: &'a mut SyntheticPlan,
    stats: PassStats,
    kept: bool,
}

impl Switches<'_> {
    /// `H` in the pool with a decodable `<clinit>`, or a failed decode.
    fn map_for(
        &mut self,
        holder: &ClassRef,
        field: &str,
        desc: &str,
    ) -> Option<BTreeMap<i32, (ClassRef, Arc<str>)>> {
        let key = MemberKey::new(holder, field, desc);
        if let Some(cached) = self.synth.switch_map_shape(&key) {
            return cached.clone();
        }
        let clinit = MethodDescriptor::parse("()V").ok()?;
        let decoded = match self.ctx.method_code(holder, "<clinit>", &clinit) {
            CodeLookup::Found(code) => crate::model::shapes::decode_switch_map(&code, field),
            _ => None,
        };
        self.synth.note_switch_map_shape(key, decoded.clone());
        decoded
    }

    /// ADR 0022 §5: `E` must print as `enum` syntax. A class of this run only
    /// qualifies when it is a simple enum; an external class is trusted when
    /// its own flags say `enum` and print `case CONST:` compiles against `-cp`.
    fn enum_form_ok(&self, enum_class: &ClassRef) -> bool {
        if self.plan.is_real(enum_class) {
            return self.plan.is_simple_enum(enum_class);
        }
        self.ctx
            .class_flags(enum_class)
            .is_some_and(|flags| flags.contains(AccessFlags::ENUM))
    }

    /// Keep the map (int switch + field) when the declaration is real,
    /// otherwise refuse the method (ADR 0022 §6).
    fn keep_or_refuse(
        &mut self,
        owner: &ClassRef,
        name: &str,
        desc: &str,
    ) -> Result<(), DiagError> {
        let field = TypeRef::Array(Box::new(TypeRef::int()), 1);
        if self.plan.is_real(owner) && self.ctx.field(owner, name, &field).is_some() {
            self.synth
                .keep_switch_map(MemberKey::new(owner, name, desc));
            self.kept = true;
            return Ok(());
        }
        Err(DiagError::new(
            Stage::Pass,
            DiagCode::EnumSwitchUnresolved,
            format!(
                "enum switch map {}.{name} is not a declaration this run writes out",
                owner.source_name()
            ),
        ))
    }

    /// Any map reference the restoration did not consume is a method-level
    /// refusal or a kept self-map (ADR 0022 §5).
    fn check_remaining(&mut self, root: &Stmt) -> Result<(), DiagError> {
        let mut found: Vec<(ClassRef, Arc<str>, String)> = Vec::new();
        for_each_stmt(root, &mut |stmt| {
            for_each_expr(stmt, &mut |expr| {
                if let ExprKind::FieldGet {
                    owner,
                    name,
                    desc,
                    is_static: true,
                    ..
                } = &expr.kind
                {
                    if name.starts_with("$SwitchMap$") {
                        found.push((owner.clone(), name.clone(), desc.to_descriptor()));
                    }
                }
            });
            if let Stmt::Assign {
                target:
                    crate::ir::LValue::Field {
                        owner,
                        name,
                        desc,
                        is_static: true,
                        ..
                    },
                ..
            } = stmt
            {
                if name.starts_with("$SwitchMap$") {
                    found.push((owner.clone(), name.clone(), desc.to_descriptor()));
                }
            }
        });
        for (owner, name, desc) in found {
            self.keep_or_refuse(&owner, &name, &desc)?;
        }
        Ok(())
    }
}

/// The selector a `$SwitchMap$` switch reads: the map's array expression is
/// either the field read itself or a single-definition local holding it
/// (`coalesce` materializes it on the way in).
fn switch_pattern(
    selector: &Expr,
    bindings: &BTreeMap<LocalId, (ClassRef, Arc<str>, String)>,
) -> Option<(ClassRef, Arc<str>, String, ClassRef, Expr)> {
    let ExprKind::ArrayLoad { array, index } = &selector.kind else {
        return None;
    };
    let (holder, field, desc) = match &array.kind {
        ExprKind::FieldGet {
            target: None,
            owner,
            name,
            desc,
            is_static: true,
        } => (owner.clone(), name.clone(), desc.clone()),
        ExprKind::Local(local) => {
            let (holder, name, _) = bindings.get(local)?;
            (
                holder.clone(),
                name.clone(),
                TypeRef::Array(Box::new(TypeRef::int()), 1),
            )
        }
        _ => return None,
    };
    if !field.starts_with("$SwitchMap$") || desc != TypeRef::Array(Box::new(TypeRef::int()), 1) {
        return None;
    }
    let ExprKind::Invoke {
        owner: enum_class,
        name,
        desc: ordinal,
        args,
        ..
    } = &index.kind
    else {
        return None;
    };
    if &**name != "ordinal" || ordinal.to_string() != ORDINAL || args.len() != 1 {
        return None;
    }
    Some((
        holder,
        field.clone(),
        field.to_string(),
        enum_class.clone(),
        args[0].clone(),
    ))
}

/// Locals that hold a `$SwitchMap$…` array and are defined exactly once: the
/// switch selector can then be matched through the temporary.
fn map_bindings(root: &Stmt) -> BTreeMap<LocalId, (ClassRef, Arc<str>, String)> {
    let mut seen: BTreeMap<LocalId, (ClassRef, Arc<str>, String)> = BTreeMap::new();
    let mut defined: BTreeSet<LocalId> = BTreeSet::new();
    let mut tainted: BTreeSet<LocalId> = BTreeSet::new();
    for_each_stmt(root, &mut |stmt| {
        let (local, init) = match stmt {
            Stmt::VarDecl {
                local,
                init: Some(init),
                ..
            } => (*local, init),
            Stmt::Assign {
                target: crate::ir::LValue::Local(local),
                op: None,
                value,
            } => (*local, value),
            _ => return,
        };
        if !defined.insert(local) {
            tainted.insert(local);
            return;
        }
        if let ExprKind::FieldGet {
            target: None,
            owner,
            name,
            desc,
            is_static: true,
        } = &init.kind
        {
            if name.starts_with("$SwitchMap$")
                && *desc == TypeRef::Array(Box::new(TypeRef::int()), 1)
            {
                seen.insert(local, (owner.clone(), name.clone(), name.to_string()));
            }
        }
    });
    for local in tainted {
        seen.remove(&local);
    }
    seen
}

/// Drop a map temporary the restoration consumed: its definition reads the
/// field, so leaving it in would print the map.
fn prune_map_locals(root: &mut Stmt) {
    let mut readers: BTreeSet<LocalId> = BTreeSet::new();
    for_each_stmt(root, &mut |stmt| {
        for_each_expr(stmt, &mut |expr| {
            if let ExprKind::Local(local) = &expr.kind {
                readers.insert(*local);
            }
        });
    });
    crate::ir::walk::for_each_stmt_mut(root, &mut |stmt| {
        let dead = match stmt {
            Stmt::VarDecl {
                local,
                init: Some(init),
                ..
            }
            | Stmt::Assign {
                target: crate::ir::LValue::Local(local),
                op: None,
                value: init,
            } => {
                !readers.contains(local)
                    && matches!(
                        &init.kind,
                        ExprKind::FieldGet {
                            name,
                            is_static: true,
                            ..
                        } if name.starts_with("$SwitchMap$")
                    )
            }
            _ => false,
        };
        if dead {
            *stmt = Stmt::Empty;
        }
    });
}

fn restore_switches(
    stmt: &mut Stmt,
    bindings: &BTreeMap<LocalId, (ClassRef, Arc<str>, String)>,
    cx: &mut Switches<'_>,
) -> Result<(), DiagError> {
    if let Stmt::Switch {
        selector, cases, ..
    } = stmt
    {
        if let Some((holder, field, field_desc, enum_class, receiver)) =
            switch_pattern(selector, bindings)
        {
            if let Some(map) = cx.map_for(&holder, &field, &field_desc) {
                if let Some(constants) = restored_keys(cases, &map, &enum_class, cx) {
                    for case in cases.iter_mut() {
                        for key in case.keys.iter_mut() {
                            let SwitchKey::Int(number) = *key else {
                                continue;
                            };
                            if let Some((_, constant)) = constants.get(&number) {
                                *key = SwitchKey::EnumConst(constant.clone());
                            }
                        }
                    }
                    *selector = receiver;
                    cx.stats.rewritten = cx.stats.rewritten.saturating_add(1);
                }
            }
        }
    }
    for child in stmt_children_mut(stmt) {
        restore_switches(child, bindings, cx)?;
    }
    Ok(())
}

/// Every used key must map to a constant of `E`, no constant may appear twice,
/// no key may be 0, and `E` must print as `enum` syntax. `None` is "not
/// restorable".
fn restored_keys(
    cases: &[crate::ir::body::SwitchCase],
    map: &BTreeMap<i32, (ClassRef, Arc<str>)>,
    enum_class: &ClassRef,
    cx: &Switches<'_>,
) -> Option<BTreeMap<i32, (ClassRef, Arc<str>)>> {
    if !cx.enum_form_ok(enum_class) {
        return None;
    }
    let mut used: BTreeMap<i32, (ClassRef, Arc<str>)> = BTreeMap::new();
    let mut constants: BTreeSet<Arc<str>> = BTreeSet::new();
    for case in cases {
        for key in &case.keys {
            let number = match key {
                SwitchKey::Int(number) => *number,
                // A switch already carries enum or string keys: nothing to restore.
                SwitchKey::EnumConst(_) | SwitchKey::Str(_) => return None,
            };
            if number == 0 {
                return None;
            }
            let (owner, constant) = map.get(&number)?;
            if owner != enum_class || !constants.insert(constant.clone()) {
                return None;
            }
            used.insert(number, (owner.clone(), constant.clone()));
        }
    }
    if used.is_empty() {
        return None;
    }
    Some(used)
}
