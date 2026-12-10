//! Fold `new T()` plus a following `<init>` call into one construction
//! expression.
//!
//! `lift` already folds the javac `new + dup + <init>` stack shape, so this
//! pass mostly normalizes IR-B pairs produced by other paths. The rewrite is
//! deliberately local: the constructor call must be the immediately following
//! statement and its receiver must be the freshly declared object. A pair that
//! does not match is left untouched; the body dump then still shows the
//! separate `new` and constructor call (ADR 0002 §6).

use crate::diag::PassStats;
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::value::LocalId;
use crate::model::{ClassRef, Ctx, InvokeKind};

pub(crate) fn run(body: &mut Body, _ctx: &dyn Ctx) -> PassStats {
    let mut stats = PassStats::default();
    rewrite(&mut body.root, &mut stats);
    stats
}

fn rewrite(stmt: &mut Stmt, stats: &mut PassStats) {
    match stmt {
        Stmt::Seq(items) => {
            for item in items.iter_mut() {
                rewrite(item, stats);
            }
            fold_seq(items, stats);
        }
        Stmt::If { then_, else_, .. } => {
            rewrite(then_, stats);
            if let Some(else_) = else_ {
                rewrite(else_, stats);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    rewrite(stmt, stats);
                }
            }
            if let Some(default) = default {
                rewrite(default, stats);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => rewrite(body, stats),
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                rewrite(stmt, stats);
            }
            rewrite(body, stats);
        }
        Stmt::ForEach { body, .. } => rewrite(body, stats),
        _ => {}
    }
}

fn fold_seq(items: &mut Vec<Stmt>, stats: &mut PassStats) {
    let mut index = 0;
    while index + 1 < items.len() {
        let Some((local, class)) = new_decl(&items[index]) else {
            index += 1;
            continue;
        };
        let Some((args, desc, invoke_ty, invoke_bci)) = ctor_call(&items[index + 1], local, &class)
        else {
            index += 1;
            continue;
        };
        let Some(new_expr) = new_value(&items[index]) else {
            index += 1;
            continue;
        };
        let mut merged_args = Vec::with_capacity(args.len() + 1);
        merged_args.push(new_expr.clone());
        merged_args.extend(args);
        let merged = Expr::new(
            ExprKind::Invoke {
                kind: InvokeKind::Special,
                owner: class,
                name: "<init>".into(),
                desc,
                args: merged_args,
            },
            invoke_ty,
            invoke_bci,
        );
        match &mut items[index] {
            Stmt::VarDecl { init, .. } => *init = Some(merged),
            Stmt::Assign { value, .. } => *value = merged,
            _ => {
                index += 1;
                continue;
            }
        }
        items.remove(index + 1);
        stats.changed = true;
        stats.rewritten = stats.rewritten.saturating_add(1);
        index += 1;
    }
}

fn new_decl(stmt: &Stmt) -> Option<(LocalId, ClassRef)> {
    match stmt {
        Stmt::VarDecl {
            local,
            init:
                Some(Expr {
                    kind: ExprKind::New(class),
                    ..
                }),
            ..
        } => Some((*local, class.clone())),
        Stmt::Assign {
            target: LValue::Local(local),
            op: None,
            value:
                Expr {
                    kind: ExprKind::New(class),
                    ..
                },
        } => Some((*local, class.clone())),
        _ => None,
    }
}

fn new_value(stmt: &Stmt) -> Option<&Expr> {
    match stmt {
        Stmt::VarDecl {
            init: Some(expr), ..
        } => Some(expr),
        Stmt::Assign { value, .. } => Some(value),
        _ => None,
    }
}

type CtorCall = (
    Vec<Expr>,
    crate::model::MethodDescriptor,
    crate::ir::table::TypeVarId,
    u32,
);

fn ctor_call(stmt: &Stmt, local: LocalId, class: &ClassRef) -> Option<CtorCall> {
    let Stmt::Expr(Expr {
        kind:
            ExprKind::Invoke {
                kind: InvokeKind::Special,
                owner,
                name,
                desc,
                args,
            },
        ty,
        bci,
    }) = stmt
    else {
        return None;
    };
    if &**name != "<init>" || owner != class {
        return None;
    }
    let receiver = args.first()?;
    if !matches!(receiver.kind, ExprKind::Local(used) if used == local) {
        return None;
    }
    Some((args[1..].to_vec(), desc.clone(), *ty, *bci))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::Body;
    use crate::ir::table::{TypeTable, VarTable};
    use crate::model::{AccessFlags, ClassFile, MethodDescriptor, TypeRef};

    fn ctx() -> ClassFile {
        ClassFile {
            major: 52,
            signature: None,
            access: AccessFlags::PUBLIC,
            this_class: ClassRef::new("T"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    #[test]
    fn merges_adjacent_new_and_constructor_call() {
        let mut types = TypeTable::default();
        let class = ClassRef::new("T");
        let object = types.add_resolved(TypeRef::Class(class.clone()));
        let local = LocalId::new(1, 0);
        let new = Expr::new(ExprKind::New(class.clone()), object, 0);
        let call = Expr::new(
            ExprKind::Invoke {
                kind: InvokeKind::Special,
                owner: class.clone(),
                name: "<init>".into(),
                desc: MethodDescriptor {
                    params: Vec::new(),
                    ret: TypeRef::void(),
                },
                args: vec![Expr::new(ExprKind::Local(local), object, 0)],
            },
            object,
            3,
        );
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local,
                ty: object,
                init: Some(new),
            },
            Stmt::Expr(call),
        ]);
        let mut body = Body {
            root,
            types,
            vars: VarTable::default(),
        };
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        let Stmt::Seq(items) = &body.root else {
            panic!("expected seq");
        };
        assert_eq!(items.len(), 1);
        let Stmt::VarDecl {
            init: Some(init), ..
        } = &items[0]
        else {
            panic!("expected initialized declaration");
        };
        let ExprKind::Invoke {
            kind, name, args, ..
        } = &init.kind
        else {
            panic!("expected constructor invoke");
        };
        assert_eq!(*kind, InvokeKind::Special);
        assert_eq!(&**name, "<init>");
        assert!(matches!(args[0].kind, ExprKind::New(_)));
    }

    #[test]
    fn keeps_pair_when_constructor_call_is_not_adjacent() {
        let mut types = TypeTable::default();
        let class = ClassRef::new("T");
        let object = types.add_resolved(TypeRef::Class(class.clone()));
        let local = LocalId::new(1, 0);
        let new = Expr::new(ExprKind::New(class.clone()), object, 0);
        let call = Expr::new(
            ExprKind::Invoke {
                kind: InvokeKind::Special,
                owner: class.clone(),
                name: "<init>".into(),
                desc: MethodDescriptor {
                    params: Vec::new(),
                    ret: TypeRef::void(),
                },
                args: vec![Expr::new(ExprKind::Local(local), object, 0)],
            },
            object,
            4,
        );
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local,
                ty: object,
                init: Some(new),
            },
            Stmt::Empty,
            Stmt::Expr(call),
        ]);
        let original = root.clone();
        let mut body = Body {
            root,
            types,
            vars: VarTable::default(),
        };
        let stats = run(&mut body, &ctx());
        assert!(!stats.changed);
        assert_eq!(body.root, original);
    }
}
