//! Mini IR-A for the structuring probe.
//!
//! Deliberately smaller than `src/ir/CONTRACT.md`: ints only, no ValueArena,
//! no Phi, no TypeTable. `structure` must only need graph + block terms, and
//! this module keeps that boundary honest. Expressions are opaque Java-shaped
//! int expressions because the probe still has to compile its output.

use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub usize);

impl BlockId {
    pub fn label(self) -> String {
        format!("B{}", self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

impl BinOp {
    pub fn java(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl CmpOp {
    pub fn java(self) -> &'static str {
        match self {
            CmpOp::Eq => "==",
            CmpOp::Ne => "!=",
            CmpOp::Lt => "<",
            CmpOp::Le => "<=",
            CmpOp::Gt => ">",
            CmpOp::Ge => ">=",
        }
    }

    pub fn negate(self) -> CmpOp {
        match self {
            CmpOp::Eq => CmpOp::Ne,
            CmpOp::Ne => CmpOp::Eq,
            CmpOp::Lt => CmpOp::Ge,
            CmpOp::Le => CmpOp::Gt,
            CmpOp::Gt => CmpOp::Le,
            CmpOp::Ge => CmpOp::Lt,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Expr {
    Int(i32),
    /// Method parameter, Java name `p<slot>`.
    Param(u16),
    /// Local variable, Java name `v<slot>`.
    Local(u16),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
}

impl Expr {
    pub fn java(&self) -> String {
        match self {
            Expr::Int(v) => {
                if *v == i32::MIN {
                    "(-2147483648)".to_string()
                } else {
                    v.to_string()
                }
            }
            Expr::Param(slot) => format!("p{slot}"),
            Expr::Local(slot) => format!("v{slot}"),
            Expr::Bin(op, lhs, rhs) => {
                format!("({} {} {})", lhs.java(), op.java(), rhs.java())
            }
            Expr::Neg(inner) => format!("(-{})", inner.java()),
        }
    }

    pub fn slots(&self, out: &mut BTreeSet<u16>) {
        match self {
            Expr::Int(_) => {}
            Expr::Param(slot) | Expr::Local(slot) => {
                out.insert(*slot);
            }
            Expr::Bin(_, a, b) => {
                a.slots(out);
                b.slots(out);
            }
            Expr::Neg(a) => a.slots(out),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Cond {
    Cmp(CmpOp, Expr, Expr),
    /// `expr != 0`, used for `ifeq/ifne`-style branches.
    Truthy(Expr),
}

impl Cond {
    pub fn java(&self) -> String {
        match self {
            Cond::Cmp(op, a, b) => format!("({} {} {})", a.java(), op.java(), b.java()),
            Cond::Truthy(e) => format!("({} != 0)", e.java()),
        }
    }

    pub fn negate(&self) -> Cond {
        match self {
            Cond::Cmp(op, a, b) => Cond::Cmp(op.negate(), a.clone(), b.clone()),
            Cond::Truthy(e) => Cond::Cmp(CmpOp::Eq, e.clone(), Expr::Int(0)),
        }
    }

    pub fn slots(&self, out: &mut BTreeSet<u16>) {
        match self {
            Cond::Cmp(_, a, b) => {
                a.slots(out);
                b.slots(out);
            }
            Cond::Truthy(e) => e.slots(out),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Stmt {
    /// `Trace.add(expr);`
    Trace(Expr),
    /// `v<slot> = expr;`
    Assign(u16, Expr),
}

impl Stmt {
    pub fn java(&self) -> String {
        match self {
            Stmt::Trace(e) => format!("Trace.add({});", e.java()),
            Stmt::Assign(slot, e) => format!("v{slot} = {};", e.java()),
        }
    }

    pub fn slots(&self, out: &mut BTreeSet<u16>) {
        match self {
            Stmt::Trace(e) => e.slots(out),
            Stmt::Assign(slot, e) => {
                out.insert(*slot);
                e.slots(out);
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum Term {
    Goto(BlockId),
    Branch {
        cond: Cond,
        if_true: BlockId,
        if_false: BlockId,
    },
    Switch {
        key: Expr,
        cases: Vec<(i32, BlockId)>,
        default: BlockId,
    },
    Return,
    Throw,
}

impl Term {
    pub fn successors(&self) -> Vec<BlockId> {
        match self {
            Term::Goto(t) => vec![*t],
            Term::Branch {
                if_true, if_false, ..
            } => vec![*if_true, *if_false],
            Term::Switch {
                cases: cs, default, ..
            } => {
                let mut out: Vec<BlockId> =
                    cs.iter().map(|(_, t)| *t).chain(std::iter::once(*default)).collect();
                out.sort_unstable();
                out.dedup();
                out
            }
            Term::Return | Term::Throw => Vec::new(),
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Term::Return | Term::Throw)
    }
}

#[derive(Clone, Debug)]
pub struct Block {
    pub id: BlockId,
    pub start_pc: u32,
    pub stmts: Vec<Stmt>,
    pub term: Term,
    pub succ: Vec<BlockId>,
    pub pred: Vec<BlockId>,
}

#[derive(Clone, Debug)]
pub struct Cfg {
    pub name: String,
    pub params: usize,
    pub blocks: Vec<Block>,
    pub entry: BlockId,
}

impl Cfg {
    pub fn from_defs(name: &str, params: usize, defs: Vec<(Vec<Stmt>, Term)>) -> Cfg {
        let mut cfg = Cfg {
            name: name.to_string(),
            params,
            blocks: defs
                .into_iter()
                .enumerate()
                .map(|(i, (stmts, term))| Block {
                    id: BlockId(i),
                    start_pc: i as u32,
                    stmts,
                    succ: term.successors(),
                    term,
                    pred: Vec::new(),
                })
                .collect(),
            entry: BlockId(0),
        };
        cfg.reindex();
        cfg
    }

    pub fn reindex(&mut self) {
        for b in &mut self.blocks {
            b.pred.clear();
        }
        for i in 0..self.blocks.len() {
            let succ = self.blocks[i].succ.clone();
            for s in succ {
                self.blocks[s.0].pred.push(BlockId(i));
            }
        }
        for b in &mut self.blocks {
            b.pred.sort_unstable();
            b.pred.dedup();
        }
    }

    pub fn block(&self, id: BlockId) -> &Block {
        &self.blocks[id.0]
    }

    pub fn used_slots(&self) -> BTreeSet<u16> {
        let mut out = BTreeSet::new();
        for b in &self.blocks {
            for s in &b.stmts {
                s.slots(&mut out);
            }
            match &b.term {
                Term::Goto(_) | Term::Return | Term::Throw => {}
                Term::Branch { cond, .. } => cond.slots(&mut out),
                Term::Switch { key, .. } => key.slots(&mut out),
            }
        }
        out
    }

    /// Deterministic trace used as the semantic reference for the hand CFGs.
    /// `None` means the step budget was exhausted (the CFG loops forever).
    pub fn interpret(&self, args: &[i32], budget: usize) -> Option<Vec<i32>> {
        let mut locals = vec![0i32; self.blocks.iter().map(max_slot).max().unwrap_or(0) + 1];
        for (i, a) in args.iter().enumerate() {
            if i < locals.len() {
                locals[i] = *a;
            }
        }
        let mut trace = Vec::new();
        let mut cur = self.entry;
        for _ in 0..budget {
            let b = self.block(cur);
            for s in &b.stmts {
                match s {
                    Stmt::Trace(e) => trace.push(eval_expr(e, &locals)),
                    Stmt::Assign(slot, e) => {
                        let v = eval_expr(e, &locals);
                        locals[*slot as usize] = v;
                    }
                }
            }
            match &b.term {
                Term::Goto(t) => cur = *t,
                Term::Branch {
                    cond,
                    if_true,
                    if_false,
                } => {
                    cur = if eval_cond(cond, &locals) {
                        *if_true
                    } else {
                        *if_false
                    };
                }
                Term::Switch { key, cases, default } => {
                    let k = eval_expr(key, &locals);
                    cur = cases
                        .iter()
                        .find(|(key, _)| *key == k)
                        .map(|(_, t)| *t)
                        .unwrap_or(*default);
                }
                Term::Return | Term::Throw => return Some(trace),
            }
        }
        None
    }
}

fn max_slot(b: &Block) -> usize {
    let mut slots = BTreeSet::new();
    for s in &b.stmts {
        s.slots(&mut slots);
    }
    match &b.term {
        Term::Goto(_) | Term::Return | Term::Throw => {}
        Term::Branch { cond, .. } => cond.slots(&mut slots),
        Term::Switch { key, .. } => {
            key.slots(&mut slots);
        }
    }
    slots.into_iter().max().map(|s| s as usize).unwrap_or(0)
}

pub fn eval_expr(e: &Expr, locals: &[i32]) -> i32 {
    match e {
        Expr::Int(v) => *v,
        Expr::Param(slot) | Expr::Local(slot) => locals[*slot as usize],
        Expr::Bin(op, a, b) => {
            let a = eval_expr(a, locals);
            let b = eval_expr(b, locals);
            match op {
                BinOp::Add => a.wrapping_add(b),
                BinOp::Sub => a.wrapping_sub(b),
                BinOp::Mul => a.wrapping_mul(b),
                // The fixtures never divide by a dynamic zero; use saturating
                // semantics only to keep the interpreter panic-free.
                BinOp::Div => {
                    if b == 0 {
                        0
                    } else {
                        a.wrapping_div(b)
                    }
                }
                BinOp::Rem => {
                    if b == 0 {
                        0
                    } else {
                        a.wrapping_rem(b)
                    }
                }
            }
        }
        Expr::Neg(a) => eval_expr(a, locals).wrapping_neg(),
    }
}

pub fn eval_cond(c: &Cond, locals: &[i32]) -> bool {
    match c {
        Cond::Cmp(op, a, b) => {
            let a = eval_expr(a, locals);
            let b = eval_expr(b, locals);
            match op {
                CmpOp::Eq => a == b,
                CmpOp::Ne => a != b,
                CmpOp::Lt => a < b,
                CmpOp::Le => a <= b,
                CmpOp::Gt => a > b,
                CmpOp::Ge => a >= b,
            }
        }
        Cond::Truthy(e) => eval_expr(e, locals) != 0,
    }
}
