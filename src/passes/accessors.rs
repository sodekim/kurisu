//! `accessors`: cross-classfile `access$NNN` call sites (ADR 0022 §3/§4).
//!
//! Three outcomes, in ADR 0022 §4's ladder:
//!
//! | shape | unit boundary | output | diagnostic |
//! | --- | --- | --- | --- |
//! | matched | same output unit, a write result is discarded | member access | — |
//! | matched | other unit, or a write result is used | `$access$NNN` helper | `AccessorKept` |
//! | not matched / owner unavailable | — | placeholder | `AccessorUnresolved` |
//!
//! Visibility is never widened and the original `access$NNN` name never
//! survives into the source: javac rejects it as a compiler-synthesized
//! conflict.

use std::sync::Arc;

use crate::diag::{DiagCode, DiagError, PassStats, Stage};
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::walk::{for_each_expr_mut, stmt_children_mut};
use crate::model::synthetic::{family, SyntheticFamily};
use crate::model::{
    AccessorShape, ClassRef, CodeLookup, Ctx, InvokeKind, MemberKey, MethodDescriptor,
    SyntheticPlan, UnitPlan,
};

pub(crate) fn run(
    body: &mut Body,
    ctx: &dyn Ctx,
    plan: &UnitPlan,
    synth: &mut SyntheticPlan,
    diags: &mut Vec<DiagError>,
) -> Result<PassStats, DiagError> {
    let mut cx = Accessors {
        ctx,
        plan,
        synth,
        caller: ctx.this_class().clone(),
        read_locals: read_locals(&body.root),
        stats: PassStats::default(),
        kept: false,
        error: None,
    };
    rewrite_stmt(&mut body.root, &mut cx);
    if let Some(error) = cx.error.take() {
        return Err(error);
    }
    if cx.kept {
        diags.push(DiagError::new(
            Stage::Pass,
            DiagCode::AccessorKept,
            format!(
                "{} keeps a synthetic accessor as a $access$ helper: the call and the declaration are in different output units, or the write result is used",
                cx.caller.source_name()
            ),
        ));
    }
    let mut stats = cx.stats;
    stats.changed = stats.rewritten > 0;
    Ok(stats)
}

struct Accessors<'a> {
    ctx: &'a dyn Ctx,
    plan: &'a UnitPlan,
    synth: &'a mut SyntheticPlan,
    caller: ClassRef,
    /// Every local the body reads: a materialized temporary that nothing reads
    /// is a discarded result, so a write accessor may inline there.
    read_locals: std::collections::BTreeSet<crate::ir::value::LocalId>,
    stats: PassStats,
    kept: bool,
    error: Option<DiagError>,
}

impl Accessors<'_> {
    /// Rewrite every expression in the statement tree; `Stmt::Expr` call sites
    /// are handled by the statement walk so a write accessor can become an
    /// assignment.
    fn rewrite_exprs(&mut self, stmt: &mut Stmt) {
        let mut failed = false;
        let cx = &mut *self;
        for_each_expr_mut(stmt, &mut |expr| {
            if failed {
                return;
            }
            if let Err(error) = cx.rewrite_read(expr) {
                cx.error = Some(error);
                failed = true;
            }
        });
    }

    /// `recv.field` / `owner.field` / `recv.m(args)`: a read-or-invoke accessor
    /// in any expression position.
    fn rewrite_read(&mut self, expr: &mut Expr) -> Result<(), DiagError> {
        let ExprKind::Invoke {
            kind,
            owner,
            name,
            desc,
            args,
        } = &expr.kind
        else {
            return Ok(());
        };
        if *kind != InvokeKind::Static || !name.starts_with("access$") {
            return Ok(());
        }
        let owner = owner.clone();
        let name = name.clone();
        let desc = desc.clone();
        let args = args.clone();
        let Some(shape) = self.resolve(&owner, &name, &desc)? else {
            return Ok(());
        };
        if shape.writes() {
            // The write's result is used: keeping the call is the only shape
            // that preserves it (ADR 0022 §4).
            self.keep_call(&owner, &name, &desc, &shape, expr)?;
            return Ok(());
        }
        if !self.plan.same_output_unit(&self.caller, &owner) {
            self.keep_call(&owner, &name, &desc, &shape, expr)?;
            return Ok(());
        }
        self.inline(expr, &name, &desc, &shape, &args)?;
        self.synth
            .inline_accessor(MemberKey::new(&owner, &name, &desc));
        self.stats.rewritten = self.stats.rewritten.saturating_add(1);
        Ok(())
    }

    /// A statement-position call site: a write accessor whose result is
    /// discarded becomes `recv.field = value;`. `coalesce` usually leaves the
    /// result in a materialized temporary, so a `VarDecl` whose local nothing
    /// reads counts as discarded too.
    fn rewrite_statement(&mut self, stmt: &mut Stmt) -> Result<(), DiagError> {
        let (expr, discarded) = match stmt {
            Stmt::Expr(expr) => (expr, true),
            Stmt::VarDecl {
                local,
                init: Some(expr),
                ..
            } => (expr, !self.read_locals.contains(local)),
            _ => return Ok(()),
        };
        if !discarded {
            return Ok(());
        }
        let ExprKind::Invoke {
            kind: InvokeKind::Static,
            owner,
            name,
            desc,
            args,
        } = &expr.kind
        else {
            return Ok(());
        };
        if !name.starts_with("access$") {
            return Ok(());
        }
        let owner = owner.clone();
        let name = name.clone();
        let desc = desc.clone();
        let args = args.clone();
        let Some(shape) = self.resolve(&owner, &name, &desc)? else {
            return Ok(());
        };
        if !shape.writes() || !self.plan.same_output_unit(&self.caller, &owner) {
            // Nothing here differs from the expression-position rule.
            return Ok(());
        }
        // Only a `putfield`/`putstatic` accessor can keep a write, and the
        // shape check above already established that it is one.
        let AccessorShape::FieldPut {
            name: field,
            desc: field_desc,
            is_static,
            ..
        } = &shape
        else {
            return Ok(());
        };
        let args = map_args(&shape, &args, &name)?;
        let (receiver, value) = if *is_static {
            (None, args[0].clone())
        } else {
            (Some(args[0].clone()), args[1].clone())
        };
        let target = LValue::Field {
            target: receiver,
            owner: owner.clone(),
            name: field.clone(),
            desc: field_desc.clone(),
            is_static: *is_static,
        };
        *stmt = Stmt::Assign {
            target,
            op: None,
            value,
        };
        self.stats.rewritten = self.stats.rewritten.saturating_add(1);
        self.synth
            .inline_accessor(MemberKey::new(&owner, &name, &desc));
        Ok(())
    }

    /// Resolve the accessor's identity and shape, or record a placeholder.
    /// `Ok(None)` is an ordinary method that merely looks like an accessor.
    fn resolve(
        &mut self,
        owner: &ClassRef,
        name: &str,
        desc: &MethodDescriptor,
    ) -> Result<Option<AccessorShape>, DiagError> {
        let key = MemberKey::new(owner, name, desc);
        if let Some(shape) = self.synth.shape(&key) {
            return Ok(Some(shape.clone()));
        }
        if self.synth.is_unresolved(&key) {
            return Err(self.unresolved(owner, name));
        }
        let Some(method) = self.ctx.method(owner, name, desc) else {
            self.synth.note_unresolved(key);
            return Err(self.unresolved(owner, name));
        };
        match family(&method) {
            Some(SyntheticFamily::Accessor) => {}
            // A user method that happens to be named `access$…` is ordinary
            // (ADR 0022 §2).
            _ => return Ok(None),
        }
        let shape = match self.ctx.method_code(owner, name, desc) {
            CodeLookup::Found(code) => crate::model::shapes::decode_accessor(owner, desc, &code),
            _ => None,
        };
        match shape {
            Some(shape) => {
                self.synth.note_shape(key, shape.clone());
                Ok(Some(shape))
            }
            None => {
                self.synth.note_unresolved(key);
                Err(self.unresolved(owner, name))
            }
        }
    }

    fn inline(
        &mut self,
        expr: &mut Expr,
        name: &Arc<str>,
        desc: &MethodDescriptor,
        shape: &AccessorShape,
        args: &[Expr],
    ) -> Result<(), DiagError> {
        let args = map_args(shape, args, name)?;
        let ty = expr.ty;
        let bci = expr.bci;
        let kind = match shape {
            AccessorShape::FieldGet {
                owner,
                name: field,
                desc: field_desc,
                is_static,
                ..
            } => {
                let _ = desc;
                ExprKind::FieldGet {
                    target: (!*is_static).then(|| Box::new(args[0].clone())),
                    owner: owner.clone(),
                    name: field.clone(),
                    desc: field_desc.clone(),
                    is_static: *is_static,
                }
            }
            // A write accessor in a value position is kept, never inlined.
            AccessorShape::FieldPut { .. } => return Ok(()),
            AccessorShape::Invoke {
                kind,
                owner,
                name,
                desc,
                ..
            } => ExprKind::Invoke {
                kind: kind.clone(),
                owner: owner.clone(),
                name: name.clone(),
                desc: desc.clone(),
                args,
            },
        };
        expr.kind = kind;
        expr.ty = ty;
        expr.bci = bci;
        Ok(())
    }

    /// Rename the call site to the helper name the plan allocated.
    fn keep_call(
        &mut self,
        owner: &ClassRef,
        name: &Arc<str>,
        desc: &MethodDescriptor,
        shape: &AccessorShape,
        expr: &mut Expr,
    ) -> Result<(), DiagError> {
        let key = MemberKey::new(owner, name, desc);
        let plan = self.plan;
        let helper = self
            .synth
            .keep_accessor(key, shape.clone(), &mut |candidate| {
                plan.method_taken(owner, candidate, &desc.to_string())
            });
        if let ExprKind::Invoke { name, .. } = &mut expr.kind {
            *name = helper;
        }
        self.kept = true;
        Ok(())
    }

    fn unresolved(&self, owner: &ClassRef, name: &str) -> DiagError {
        DiagError::new(
            Stage::Pass,
            DiagCode::AccessorUnresolved,
            format!(
                "accessor {}.{name} has no inlinable shape",
                owner.source_name()
            ),
        )
    }
}

/// Map the accessor body's parameter positions onto the call site arguments.
fn map_args(shape: &AccessorShape, args: &[Expr], name: &str) -> Result<Vec<Expr>, DiagError> {
    shape
        .args()
        .iter()
        .map(|index| {
            args.get(usize::from(*index)).cloned().ok_or_else(|| {
                DiagError::new(
                    Stage::Pass,
                    DiagCode::AccessorUnresolved,
                    format!("accessor {name} reads a parameter the call site does not pass"),
                )
            })
        })
        .collect()
}

/// Every local the body reads.
fn read_locals(root: &Stmt) -> std::collections::BTreeSet<crate::ir::value::LocalId> {
    let mut locals = std::collections::BTreeSet::new();
    crate::ir::walk::for_each_stmt(root, &mut |stmt| {
        crate::ir::walk::for_each_expr(stmt, &mut |expr| {
            if let ExprKind::Local(local) = &expr.kind {
                locals.insert(*local);
            }
        });
    });
    locals
}

/// Rewrite the statement tree: statement-position call sites first (a write
/// accessor becomes an assignment), then every expression slot of that
/// statement, then the child statements.
fn rewrite_stmt(stmt: &mut Stmt, cx: &mut Accessors<'_>) {
    if cx.error.is_some() {
        return;
    }
    if let Err(error) = cx.rewrite_statement(stmt) {
        cx.error = Some(error);
        return;
    }
    cx.rewrite_exprs(stmt);
    if cx.error.is_some() {
        return;
    }
    for child in stmt_children_mut(stmt) {
        rewrite_stmt(child, cx);
        if cx.error.is_some() {
            return;
        }
    }
}
