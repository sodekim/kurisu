//! The thing under test: #7's outside-in region recursion.
//!
//! Shape follows `src/ir/CONTRACT.md` §4 closely enough to be falsifiable:
//! `If` gets a postdominated follow, `Loop` kinds are derived from the header
//! and the unique latch, `Switch` closes every case at the switch follow, and
//! E escapes become `Break`/`Continue` with labels materialized lazily.
//!
//! What the probe intentionally does not implement: `Try`, arbitrary forward
//! gotos via `Labeled`, and D (block duplication). Those are reported as
//! dispatcher cases instead; the point is to find out where the #7 predicates
//! actually break, not to paper over the gaps.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::analysis::Analysis;
use crate::ir::{BlockId, Cfg, Term};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RegionId(pub usize);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoopKind {
    While,
    DoWhile,
    Infinite,
}

#[derive(Clone, Debug)]
pub enum RegionKind {
    Empty,
    Block(BlockId),
    Seq(Vec<RegionId>),
    If {
        branch: BlockId,
        then_: RegionId,
        else_: Option<RegionId>,
        follow: Option<BlockId>,
    },
    Loop {
        kind: LoopKind,
        header: BlockId,
        body: RegionId,
        follow: Option<BlockId>,
    },
    Switch {
        header: BlockId,
        cases: Vec<(i32, RegionId)>,
        default: Option<RegionId>,
        follow: Option<BlockId>,
    },
    Labeled {
        label: u32,
        body: RegionId,
    },
    Break(Option<u32>),
    Continue(Option<u32>),
    Return,
    Throw,
    Dispatch {
        entry: BlockId,
        blocks: Vec<BlockId>,
    },
}

#[derive(Clone, Debug)]
pub struct RegionNode {
    pub kind: RegionKind,
}

#[derive(Default, Clone, Debug)]
pub struct RegionArena {
    pub nodes: Vec<RegionNode>,
    pub next_label: u32,
}

impl RegionArena {
    pub fn node(&self, id: RegionId) -> &RegionNode {
        &self.nodes[id.0]
    }

    pub fn push(&mut self, kind: RegionKind) -> RegionId {
        let id = RegionId(self.nodes.len());
        self.nodes.push(RegionNode { kind });
        id
    }

    pub fn alloc_label(&mut self) -> u32 {
        let l = self.next_label;
        self.next_label += 1;
        l
    }

    pub fn first_block(&self, id: RegionId) -> Option<BlockId> {
        match &self.node(id).kind {
            RegionKind::Block(b) => Some(*b),
            RegionKind::Seq(items) => items.iter().find_map(|r| self.first_block(*r)),
            RegionKind::If { branch, .. } => Some(*branch),
            RegionKind::Loop { header, .. } => Some(*header),
            RegionKind::Switch { header, .. } => Some(*header),
            RegionKind::Labeled { body, .. } => self.first_block(*body),
            RegionKind::Dispatch { entry, .. } => Some(*entry),
            RegionKind::Empty
            | RegionKind::Break(_)
            | RegionKind::Continue(_)
            | RegionKind::Return
            | RegionKind::Throw => None,
        }
    }

    pub fn collect_blocks(&self, id: RegionId, seen: &mut BTreeSet<RegionId>, out: &mut Vec<BlockId>) {
        if !seen.insert(id) {
            return;
        }
        match &self.node(id).kind {
            RegionKind::Block(b) => out.push(*b),
            RegionKind::Seq(items) => {
                for r in items {
                    self.collect_blocks(*r, seen, out);
                }
            }
            RegionKind::If {
                branch,
                then_,
                else_,
                ..
            } => {
                out.push(*branch);
                self.collect_blocks(*then_, seen, out);
                if let Some(e) = else_ {
                    self.collect_blocks(*e, seen, out);
                }
            }
            RegionKind::Loop { kind, header, body, .. } => {
                // While keeps the header outside the body; DoWhile/Infinite
                // emit the header as the body's first block.
                if *kind == LoopKind::While {
                    out.push(*header);
                }
                self.collect_blocks(*body, seen, out);
            }
            RegionKind::Switch {
                header,
                cases,
                default,
                ..
            } => {
                out.push(*header);
                for (_, r) in cases {
                    self.collect_blocks(*r, seen, out);
                }
                if let Some(d) = default {
                    self.collect_blocks(*d, seen, out);
                }
            }
            RegionKind::Labeled { body, .. } => self.collect_blocks(*body, seen, out),
            RegionKind::Dispatch { blocks, .. } => out.extend(blocks),
            RegionKind::Empty
            | RegionKind::Break(_)
            | RegionKind::Continue(_)
            | RegionKind::Return
            | RegionKind::Throw => {}
        }
    }

    pub fn dump(&self, id: RegionId, seen: &mut BTreeSet<RegionId>, out: &mut String, indent: usize) {
        let pad = "  ".repeat(indent);
        if !seen.insert(id) {
            out.push_str(&format!("{pad}<shared r{}>\n", id.0));
            return;
        }
        match &self.node(id).kind {
            RegionKind::Empty => out.push_str(&format!("{pad}Empty\n")),
            RegionKind::Block(b) => out.push_str(&format!("{pad}Block({})\n", b.0)),
            RegionKind::Seq(items) => {
                out.push_str(&format!("{pad}Seq[\n"));
                for r in items {
                    self.dump(*r, seen, out, indent + 1);
                }
                out.push_str(&format!("{pad}]\n"));
            }
            RegionKind::If {
                branch,
                then_,
                else_,
                follow,
            } => {
                out.push_str(&format!(
                    "{pad}If(br={}, follow={})[\n",
                    branch.0,
                    opt_block(*follow)
                ));
                self.dump(*then_, seen, out, indent + 1);
                if let Some(e) = else_ {
                    out.push_str(&format!("{pad} else\n"));
                    self.dump(*e, seen, out, indent + 1);
                }
                out.push_str(&format!("{pad}]\n"));
            }
            RegionKind::Loop {
                kind,
                header,
                body,
                follow,
            } => {
                out.push_str(&format!(
                    "{pad}Loop({:?}, h={}, follow={})[\n",
                    kind,
                    header.0,
                    opt_block(*follow)
                ));
                self.dump(*body, seen, out, indent + 1);
                out.push_str(&format!("{pad}]\n"));
            }
            RegionKind::Switch {
                header,
                cases,
                default,
                follow,
            } => {
                out.push_str(&format!(
                    "{pad}Switch(h={}, follow={})[\n",
                    header.0,
                    opt_block(*follow)
                ));
                for (k, r) in cases {
                    out.push_str(&format!("{pad} case {k}:\n"));
                    self.dump(*r, seen, out, indent + 1);
                }
                if let Some(d) = default {
                    out.push_str(&format!("{pad} default:\n"));
                    self.dump(*d, seen, out, indent + 1);
                }
                out.push_str(&format!("{pad}]\n"));
            }
            RegionKind::Labeled { label, body } => {
                out.push_str(&format!("{pad}Labeled(L{label})[\n"));
                self.dump(*body, seen, out, indent + 1);
                out.push_str(&format!("{pad}]\n"));
            }
            RegionKind::Break(l) => out.push_str(&format!("{pad}Break({})\n", opt_label(*l))),
            RegionKind::Continue(l) => out.push_str(&format!("{pad}Continue({})\n", opt_label(*l))),
            RegionKind::Return => out.push_str(&format!("{pad}Return\n")),
            RegionKind::Throw => out.push_str(&format!("{pad}Throw\n")),
            RegionKind::Dispatch { entry, blocks } => {
                out.push_str(&format!(
                    "{pad}Dispatch(entry={}, blocks={})\n",
                    entry.0,
                    blocks.len()
                ));
            }
        }
    }

    /// Can this region's last statement complete normally? Used only to avoid
    /// emitting an unreachable trailing `break` after an If whose both arms
    /// already terminate.
    pub fn can_complete(&self, id: RegionId) -> bool {
        match &self.node(id).kind {
            RegionKind::Empty | RegionKind::Block(_) => true,
            RegionKind::Seq(items) => items.last().map(|r| self.can_complete(*r)).unwrap_or(true),
            RegionKind::If {
                then_, else_, ..
            } => {
                self.can_complete(*then_)
                    || else_.map(|e| self.can_complete(e)).unwrap_or(true)
            }
            RegionKind::Loop { follow, .. } => follow.is_some(),
            RegionKind::Switch { follow, .. } => follow.is_some(),
            RegionKind::Labeled { body, .. } => self.can_complete(*body),
            RegionKind::Break(_)
            | RegionKind::Continue(_)
            | RegionKind::Return
            | RegionKind::Throw
            | RegionKind::Dispatch { .. } => false,
        }
    }
}

fn opt_block(b: Option<BlockId>) -> String {
    b.map(|b| b.0.to_string()).unwrap_or_else(|| "-".to_string())
}

fn opt_label(l: Option<u32>) -> String {
    l.map(|l| format!("L{l}")).unwrap_or_else(|| "-".to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallbackLevel {
    None,
    Duplication,
    Dispatcher,
}

#[derive(Clone, Debug)]
pub struct StructureStats {
    pub blocks: u32,
    pub regions: u32,
    pub labels: u32,
    pub escape_edges: u32,
    pub copied_blocks: u32,
    pub dispatchers: u32,
    pub fallback_level: FallbackLevel,
    pub reasons: Vec<String>,
}

#[derive(Debug)]
pub struct StructureOutput {
    pub arena: RegionArena,
    pub root: RegionId,
    pub stats: StructureStats,
    pub dump: String,
}

#[derive(Clone, Debug)]
enum StopKind {
    RegionEnd,
    LoopHeader,
}

#[derive(Clone, Debug)]
struct Ctx {
    scope: BTreeSet<BlockId>,
    stop: Option<BlockId>,
    cap: Option<BlockId>,
    stop_kind: StopKind,
    /// The loop header whose body starts here; do not rebuild that loop.
    own_header: Option<BlockId>,
    /// DoWhile condition block. Its branch is the loop condition, not an If.
    do_latch: Option<BlockId>,
    /// In a switch case, the next case entry (legal fallthrough).
    fallthrough: Option<BlockId>,
    key: usize,
}

impl Ctx {
    fn root(scope: BTreeSet<BlockId>) -> Ctx {
        Ctx {
            scope,
            stop: None,
            cap: None,
            stop_kind: StopKind::RegionEnd,
            own_header: None,
            do_latch: None,
            fallthrough: None,
            key: 0,
        }
    }
}

#[derive(Clone, Debug)]
struct Enclosing {
    node: RegionId,
    break_follow: Option<BlockId>,
    continue_header: Option<BlockId>,
    breakable: bool,
    is_loop: bool,
}

#[derive(Debug)]
struct Fallback {
    reason: &'static str,
}

type SResult<T> = Result<T, Fallback>;

fn fallback<T>(reason: &'static str) -> SResult<T> {
    Err(Fallback { reason })
}

pub fn structure(cfg: &Cfg, an: &Analysis) -> StructureOutput {
    if let Some((jump_into_loop, _scc)) = an.multi_entry_cycle() {
        let reason = if jump_into_loop {
            "struct.jump_into_loop"
        } else {
            "struct.irreducible"
        };
        return dispatcher_output(cfg, an, vec![reason.to_string()]);
    }

    let mut s = Structurer {
        cfg,
        an,
        arena: RegionArena::default(),
        owner: vec![None; cfg.blocks.len()],
        owned: vec![false; cfg.blocks.len()],
        enclosing: Vec::new(),
        labels: HashMap::new(),
        keys: 1,
        escape_edges: 0,
    };
    let root_scope = an.reachable.clone();
    match s.region(cfg.entry, &Ctx::root(root_scope)) {
        Ok(root) => {
            let mut seen = BTreeSet::new();
            let mut covered = Vec::new();
            s.arena.collect_blocks(root, &mut seen, &mut covered);
            if let Some(dup) = first_duplicate(&covered) {
                panic!("region tree covers block {} twice", dup.0);
            }
            let missing: Vec<BlockId> = cfg
                .blocks
                .iter()
                .map(|b| b.id)
                .filter(|b| an.reachable.contains(b) && !s.owned[b.0])
                .collect();
            if !missing.is_empty() {
                panic!(
                    "region tree missed blocks: {:?}",
                    missing.iter().map(|b| b.0).collect::<Vec<_>>()
                );
            }
            let mut dump = String::new();
            let mut dump_seen = BTreeSet::new();
            s.arena.dump(root, &mut dump_seen, &mut dump, 0);
            StructureOutput {
                stats: StructureStats {
                    blocks: an.reachable.len() as u32,
                    regions: s.arena.nodes.len() as u32,
                    labels: s.arena.next_label,
                    escape_edges: s.escape_edges,
                    copied_blocks: 0,
                    dispatchers: 0,
                    fallback_level: FallbackLevel::None,
                    reasons: Vec::new(),
                },
                root,
                arena: s.arena,
                dump,
            }
        }
        Err(f) => dispatcher_output(cfg, an, vec![f.reason.to_string()]),
    }
}

fn dispatcher_output(cfg: &Cfg, an: &Analysis, mut reasons: Vec<String>) -> StructureOutput {
    reasons.sort();
    reasons.dedup();
    let mut arena = RegionArena::default();
    let blocks: Vec<BlockId> = an.rpo.clone();
    let root = arena.push(RegionKind::Dispatch {
        entry: cfg.entry,
        blocks: blocks.clone(),
    });
    let mut dump = String::new();
    let mut seen = BTreeSet::new();
    arena.dump(root, &mut seen, &mut dump, 0);
    StructureOutput {
        arena,
        root,
        stats: StructureStats {
            blocks: an.reachable.len() as u32,
            regions: 1,
            labels: 0,
            escape_edges: 0,
            copied_blocks: 0,
            dispatchers: 1,
            fallback_level: FallbackLevel::Dispatcher,
            reasons,
        },
        dump,
    }
}

fn first_duplicate(blocks: &[BlockId]) -> Option<BlockId> {
    let mut seen = BTreeSet::new();
    for b in blocks {
        if !seen.insert(*b) {
            return Some(*b);
        }
    }
    None
}

struct Structurer<'a> {
    cfg: &'a Cfg,
    an: &'a Analysis,
    arena: RegionArena,
    owner: Vec<Option<usize>>,
    owned: Vec<bool>,
    enclosing: Vec<Enclosing>,
    labels: HashMap<usize, u32>,
    keys: usize,
    escape_edges: u32,
}

impl<'a> Structurer<'a> {
    fn new_key(&mut self) -> usize {
        let k = self.keys;
        self.keys += 1;
        k
    }

    fn claim(&mut self, b: BlockId, key: usize) -> SResult<()> {
        if self.owned[b.0] {
            return fallback("struct.block_claimed_twice");
        }
        self.owned[b.0] = true;
        self.owner[b.0] = Some(key);
        Ok(())
    }

    fn block_node(&mut self, b: BlockId, key: usize) -> SResult<RegionId> {
        self.claim(b, key)?;
        Ok(self.arena.push(RegionKind::Block(b)))
    }

    fn region(&mut self, entry: BlockId, ctx: &Ctx) -> SResult<RegionId> {
        let mut elems: Vec<RegionId> = Vec::new();
        let mut cur = entry;
        loop {
            if Some(cur) == ctx.stop {
                break;
            }
            if Some(cur) == ctx.do_latch {
                elems.push(self.block_node(cur, ctx.key)?);
                break;
            }
            if !ctx.scope.contains(&cur) {
                let jump = self.resolve_jump(cur, ctx)?;
                elems.push(jump);
                break;
            }
            if self.owned[cur.0] {
                return fallback("struct.block_claimed_twice");
            }
            if Some(cur) != ctx.own_header && self.is_enclosing_header(cur) {
                let jump = self.resolve_jump(cur, ctx)?;
                elems.push(jump);
                break;
            }

            let is_own_header = Some(cur) == ctx.own_header;
            if !is_own_header && self.an.loop_for_header(cur).is_some() {
                let (loop_node, follow) = self.build_loop(cur, ctx)?;
                elems.push(loop_node);
                if let Some(f) = self.after_construct(follow, ctx, &mut elems, true)? {
                    cur = f;
                    continue;
                }
                break;
            }

            match self.cfg.block(cur).term.clone() {
                Term::Goto(t) => {
                    elems.push(self.block_node(cur, ctx.key)?);
                    if Some(t) == ctx.stop {
                        if matches!(ctx.stop_kind, StopKind::LoopHeader) {
                            let jump = self.resolve_jump(t, ctx)?;
                            elems.push(jump);
                        }
                        break;
                    }
                    if Some(t) == ctx.fallthrough {
                        break;
                    }
                    if self.is_enclosing_header(t) {
                        let jump = self.resolve_jump(t, ctx)?;
                        elems.push(jump);
                        break;
                    }
                    if ctx.scope.contains(&t) {
                        cur = t;
                        continue;
                    }
                    let jump = self.resolve_jump(t, ctx)?;
                    elems.push(jump);
                    break;
                }
                Term::Return => {
                    elems.push(self.block_node(cur, ctx.key)?);
                    elems.push(self.arena.push(RegionKind::Return));
                    break;
                }
                Term::Throw => {
                    elems.push(self.block_node(cur, ctx.key)?);
                    elems.push(self.arena.push(RegionKind::Throw));
                    break;
                }
                Term::Branch { .. } => {
                    let (node, follow) = self.build_if(cur, ctx)?;
                    let falls = self
                        .arena
                        .can_complete(node);
                    elems.push(node);
                    if let Some(f) = self.after_construct(follow, ctx, &mut elems, falls)? {
                        cur = f;
                        continue;
                    }
                    break;
                }
                Term::Switch { .. } => {
                    let (node, follow) = self.build_switch(cur, ctx)?;
                    elems.push(node);
                    if let Some(f) = self.after_construct(follow, ctx, &mut elems, true)? {
                        cur = f;
                        continue;
                    }
                    break;
                }
            }
        }
        Ok(self.seq(elems))
    }

    /// After an If/Loop/Switch: continue at the follow, stop, or materialize
    /// the escape at the construct's tail. The latter is what makes an If whose
    /// both arms end at an outer loop follow compile to a `break` after the
    /// `if`, not a fall-through into the next case/iteration.
    fn after_construct(
        &mut self,
        follow: Option<BlockId>,
        ctx: &Ctx,
        elems: &mut Vec<RegionId>,
        can_complete: bool,
    ) -> SResult<Option<BlockId>> {
        let Some(f) = follow else {
            return Ok(None);
        };
        if Some(f) == ctx.stop
            || Some(f) == ctx.own_header
            || Some(f) == ctx.do_latch
            || Some(f) == ctx.fallthrough
        {
            return Ok(None);
        }
        if ctx.scope.contains(&f) {
            return Ok(Some(f));
        }
        if !can_complete {
            return Ok(None);
        }
        let jump = self.resolve_jump(f, ctx)?;
        elems.push(jump);
        Ok(None)
    }

    fn is_enclosing_header(&self, b: BlockId) -> bool {
        self.enclosing
            .iter()
            .any(|e| e.is_loop && e.continue_header == Some(b))
    }

    fn seq(&mut self, elems: Vec<RegionId>) -> RegionId {
        let mut flat = Vec::new();
        for id in elems {
            match &self.arena.node(id).kind {
                RegionKind::Seq(items) => flat.extend(items.iter().copied()),
                RegionKind::Empty => {}
                _ => flat.push(id),
            }
        }
        if flat.is_empty() {
            self.arena.push(RegionKind::Empty)
        } else if flat.len() == 1 {
            flat[0]
        } else {
            self.arena.push(RegionKind::Seq(flat))
        }
    }

    fn boundary(&self, b: BlockId, ctx: &Ctx) -> bool {
        self.is_enclosing_header(b)
            || Some(b) == ctx.own_header
            || Some(b) == ctx.do_latch
    }

    fn arm_scope(
        &self,
        start: BlockId,
        follow: Option<BlockId>,
        parent: &BTreeSet<BlockId>,
        ctx: &Ctx,
    ) -> BTreeSet<BlockId> {
        let mut out = BTreeSet::new();
        let mut stack = vec![start];
        while let Some(b) = stack.pop() {
            if Some(b) == follow || !parent.contains(&b) || out.contains(&b) {
                continue;
            }
            if b != start && self.boundary(b, ctx) {
                continue;
            }
            out.insert(b);
            for s in &self.cfg.block(b).succ {
                stack.push(*s);
            }
        }
        out
    }

    /// When the global ipdom is outside the current region (typical for a
    /// `continue` whose update block is the only local join), pick the branch
    /// target that the other arm can actually reach without first leaving the
    /// region. This is the probe's one structural heuristic beyond #7's
    /// "ipdom capped to the region exit"; the for-loop continue fixture is why
    /// it exists.
    fn canonical_target(&self, start: BlockId) -> (BlockId, Vec<BlockId>) {
        let mut effective = start;
        let mut chain = Vec::new();
        for _ in 0..8 {
            let b = self.cfg.block(effective);
            if !b.stmts.is_empty() {
                break;
            }
            let Term::Goto(next) = b.term else {
                break;
            };
            if next == effective || chain.contains(&effective) {
                break;
            }
            chain.push(effective);
            effective = next;
        }
        (effective, chain)
    }

    fn mark_chain_owned(&mut self, chain: &[BlockId]) {
        for b in chain {
            if !self.owned[b.0] {
                self.owned[b.0] = true;
            }
        }
    }

    fn join_follow(
        &self,
        _branch: BlockId,
        if_true: BlockId,
        if_false: BlockId,
        ctx: &Ctx,
    ) -> Option<BlockId> {
        for (candidate, other) in [(if_true, if_false), (if_false, if_true)] {
            let (candidate, _) = self.canonical_target(candidate);
            let (other, _) = self.canonical_target(other);
            if !ctx.scope.contains(&candidate) {
                continue;
            }
            if self.reaches_within(other, candidate, ctx) {
                return Some(candidate);
            }
        }
        ctx.cap
    }

    fn reaches_within(&self, start: BlockId, target: BlockId, ctx: &Ctx) -> bool {
        let mut seen = BTreeSet::new();
        let mut stack = vec![start];
        while let Some(b) = stack.pop() {
            if !ctx.scope.contains(&b) || !seen.insert(b) {
                continue;
            }
            for s in &self.cfg.block(b).succ {
                if *s == target {
                    return true;
                }
                if ctx.scope.contains(s) && !self.boundary(*s, ctx) {
                    stack.push(*s);
                }
            }
        }
        false
    }

    fn build_if(&mut self, branch: BlockId, ctx: &Ctx) -> SResult<(RegionId, Option<BlockId>)> {
        let Term::Branch {
            cond: _,
            if_true,
            if_false,
        } = self.cfg.block(branch).term.clone()
        else {
            return fallback("struct.not_a_branch");
        };
        if if_true == if_false {
            return fallback("struct.degenerate_branch");
        }
        let follow = match self.an.ipdom_of(branch) {
            Some(x) if ctx.scope.contains(&x) => Some(x),
            _ => self.join_follow(branch, if_true, if_false, ctx),
        };
        if follow == Some(branch) {
            return fallback("struct.self_follow");
        }

        let make_arm = |this: &mut Self, target: BlockId| -> SResult<Option<RegionId>> {
            let (canonical, chain) = this.canonical_target(target);
            if Some(canonical) == follow {
                this.mark_chain_owned(&chain);
                return Ok(None);
            }
            if Some(canonical) == ctx.do_latch {
                return fallback("struct.do_latch_arm");
            }
            if this.boundary(canonical, ctx) || !ctx.scope.contains(&canonical) {
                let jump = this.resolve_jump(canonical, ctx)?;
                this.mark_chain_owned(&chain);
                return Ok(Some(jump));
            }
            let scope = this.arm_scope(canonical, follow, &ctx.scope, ctx);
            if scope.is_empty() {
                return fallback("struct.empty_arm_scope");
            }
            let key = this.new_key();
            let arm_ctx = Ctx {
                scope: scope.clone(),
                stop: follow,
                cap: follow,
                stop_kind: StopKind::RegionEnd,
                own_header: None,
                do_latch: None,
                fallthrough: None,
                key,
            };
            this.mark_chain_owned(&chain);
            let r = this.region(canonical, &arm_ctx)?;
            for b in &scope {
                if !this.owned[b.0] {
                    return fallback("struct.arm_left_block_unstructured");
                }
            }
            Ok(Some(r))
        };

        let (then_target, else_target) = match follow {
            Some(f) if f == if_true => (if_false, None),
            Some(f) if f == if_false => (if_true, None),
            _ => (if_true, Some(if_false)),
        };
        let then_ = make_arm(self, then_target)?.ok_or(Fallback {
            reason: "struct.empty_then_arm",
        })?;
        let else_ = match else_target {
            Some(t) => make_arm(self, t)?,
            None => None,
        };
        self.claim(branch, ctx.key)?;
        let node = self.arena.push(RegionKind::If {
            branch,
            then_,
            else_: else_,
            follow,
        });
        Ok((node, follow))
    }

    fn build_loop(&mut self, header: BlockId, _ctx: &Ctx) -> SResult<(RegionId, Option<BlockId>)> {
        let info = self
            .an
            .loop_for_header(header)
            .expect("loop header checked")
            .clone();
        for b in &info.blocks {
            if self.owned[b.0] {
                return fallback("struct.loop_block_owned");
            }
        }
        let header_stmts_empty = self.cfg.block(header).stmts.is_empty();

        enum Shape {
            While {
                body_entry: BlockId,
                follow: BlockId,
            },
            DoWhile {
                latch: BlockId,
                follow: BlockId,
            },
            Infinite {
                follow: Option<BlockId>,
            },
        }

        let shape = match self.cfg.block(header).term.clone() {
            Term::Return | Term::Throw => return fallback("struct.terminal_loop_header"),
            Term::Branch {
                if_true, if_false, ..
            } => {
                let inside: Vec<BlockId> = [if_true, if_false]
                    .into_iter()
                    .filter(|t| info.blocks.contains(t))
                    .collect();
                let outside: Vec<BlockId> = [if_true, if_false]
                    .into_iter()
                    .filter(|t| !info.blocks.contains(t))
                    .collect();
                if inside.len() == 1 && outside.len() == 1 && inside[0] == header {
                    // javac lays a do-while body and its condition out in the
                    // same basic block when the body is small; the back edge is
                    // then a self-loop. Emit it as DoWhile (condition at the
                    // bottom), which is what the bytecode does.
                    Shape::DoWhile {
                        latch: header,
                        follow: outside[0],
                    }
                } else if inside.len() == 1 && outside.len() == 1 {
                    if !header_stmts_empty {
                        return fallback("struct.while_header_statements");
                    }
                    Shape::While {
                        body_entry: inside[0],
                        follow: outside[0],
                    }
                } else if inside.len() == 2 {
                    Shape::Infinite {
                        follow: self.unique_external(&info.blocks)?,
                    }
                } else {
                    return fallback("struct.loop_header_unclosable");
                }
            }
            _ => {
                let latch_branch = if info.latches.len() == 1 {
                    match self.cfg.block(info.latches[0]).term.clone() {
                        Term::Branch {
                            if_true, if_false, ..
                        } => Some((info.latches[0], if_true, if_false)),
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some((latch, t, f)) = latch_branch {
                    let externals = self.external_targets(&info.blocks);
                    if t == header && !info.blocks.contains(&f) && externals.len() == 1 {
                        Shape::DoWhile { latch, follow: f }
                    } else if f == header && !info.blocks.contains(&t) && externals.len() == 1 {
                        Shape::DoWhile { latch, follow: t }
                    } else {
                        Shape::Infinite {
                            follow: self.unique_external(&info.blocks)?,
                        }
                    }
                } else {
                    Shape::Infinite {
                        follow: self.unique_external(&info.blocks)?,
                    }
                }
            }
        };

        let content = self.arena.push(RegionKind::Empty);
        let (body_ctx, body_entry, kind, follow) = match shape {
            Shape::While {
                body_entry,
                follow,
            } => {
                let scope: BTreeSet<BlockId> = info
                    .blocks
                    .iter()
                    .copied()
                    .filter(|b| *b != header)
                    .collect();
                (
                    Ctx {
                        scope,
                        stop: Some(header),
                        cap: Some(header),
                        stop_kind: StopKind::LoopHeader,
                        own_header: None,
                        do_latch: None,
                        fallthrough: None,
                        key: self.new_key(),
                    },
                    body_entry,
                    LoopKind::While,
                    Some(follow),
                )
            }
            Shape::Infinite { follow } => (
                Ctx {
                    scope: info.blocks.clone(),
                    stop: None,
                    cap: Some(header),
                    stop_kind: StopKind::RegionEnd,
                    own_header: Some(header),
                    do_latch: None,
                    fallthrough: None,
                    key: self.new_key(),
                },
                header,
                LoopKind::Infinite,
                follow,
            ),
            Shape::DoWhile { latch, follow } => (
                Ctx {
                    scope: info.blocks.clone(),
                    stop: None,
                    cap: Some(latch),
                    stop_kind: StopKind::RegionEnd,
                    own_header: Some(header),
                    do_latch: Some(latch),
                    fallthrough: None,
                    key: self.new_key(),
                },
                header,
                LoopKind::DoWhile,
                Some(follow),
            ),
        };

        self.enclosing.push(Enclosing {
            node: content,
            break_follow: follow,
            continue_header: Some(header),
            breakable: true,
            is_loop: true,
        });
        let body = self.region(body_entry, &body_ctx);
        self.enclosing.pop();
        let body = body?;
        if kind == LoopKind::While {
            self.claim(header, body_ctx.key)?;
        }
        for b in &info.blocks {
            if !self.owned[b.0] {
                return fallback("struct.loop_left_block_unstructured");
            }
        }
        self.arena.nodes[content.0].kind = RegionKind::Loop {
            kind,
            header,
            body,
            follow,
        };
        let node = self.wrap_label(content);
        Ok((node, follow))
    }

    fn external_targets(&self, blocks: &BTreeSet<BlockId>) -> BTreeSet<BlockId> {
        let mut ext = BTreeSet::new();
        for b in blocks {
            for s in &self.cfg.block(*b).succ {
                if !blocks.contains(s) {
                    ext.insert(*s);
                }
            }
        }
        ext
    }

    fn unique_external(&self, blocks: &BTreeSet<BlockId>) -> SResult<Option<BlockId>> {
        let ext = self.external_targets(blocks);
        match ext.len() {
            0 => Ok(None),
            1 => Ok(Some(*ext.iter().next().expect("one"))),
            _ => fallback("struct.multi_exit_infinite"),
        }
    }

    fn build_switch(&mut self, header: BlockId, ctx: &Ctx) -> SResult<(RegionId, Option<BlockId>)> {
        let Term::Switch {
            key: _,
            cases,
            default,
        } = self.cfg.block(header).term.clone()
        else {
            return fallback("struct.not_a_switch");
        };
        let follow = match self.an.ipdom_of(header) {
            Some(x) if ctx.scope.contains(&x) => Some(x),
            Some(_) => ctx.cap,
            None => None,
        };

        let mut all_targets: Vec<BlockId> = cases.iter().map(|(_, t)| *t).collect();
        all_targets.push(default);
        all_targets.sort_unstable();
        all_targets.dedup();
        let body_targets: Vec<BlockId> = all_targets
            .into_iter()
            .filter(|t| Some(*t) != follow)
            .collect();
        for t in &body_targets {
            if !ctx.scope.contains(t) {
                return fallback("struct.switch_target_outside_region");
            }
            if self.boundary(*t, ctx) {
                return fallback("struct.switch_target_is_boundary");
            }
        }
        let order: Vec<BlockId> = body_targets.clone();

        let mut case_blocks: BTreeMap<BlockId, BTreeSet<BlockId>> = BTreeMap::new();
        for (i, target) in order.iter().enumerate() {
            let next = order.get(i + 1).copied();
            let mut set = BTreeSet::new();
            let mut stack = vec![*target];
            while let Some(b) = stack.pop() {
                if Some(b) == follow || Some(b) == next {
                    continue;
                }
                if !ctx.scope.contains(&b) {
                    continue;
                }
                if order.iter().any(|t| *t == b) && b != *target {
                    continue;
                }
                if b != *target && self.boundary(b, ctx) {
                    continue;
                }
                if !set.insert(b) {
                    continue;
                }
                for s in &self.cfg.block(b).succ {
                    stack.push(*s);
                }
            }
            if set.is_empty() {
                return fallback("struct.empty_case");
            }
            case_blocks.insert(*target, set);
        }

        let mut seen: BTreeMap<BlockId, BlockId> = BTreeMap::new();
        for (target, blocks) in &case_blocks {
            for b in blocks {
                if let Some(prev) = seen.insert(*b, *target) {
                    if prev != *target {
                        return fallback("struct.case_overlap");
                    }
                }
            }
        }

        let content = self.arena.push(RegionKind::Empty);
        self.enclosing.push(Enclosing {
            node: content,
            break_follow: follow,
            continue_header: None,
            breakable: true,
            is_loop: false,
        });

        let mut rendered: BTreeMap<BlockId, RegionId> = BTreeMap::new();
        for (i, target) in order.iter().enumerate() {
            let next = order.get(i + 1).copied();
            let key = self.new_key();
            let case_ctx = Ctx {
                scope: case_blocks[target].clone(),
                stop: None,
                cap: follow.or(ctx.cap),
                stop_kind: StopKind::RegionEnd,
                own_header: None,
                do_latch: None,
                fallthrough: next,
                key,
            };
            let r = self.region(*target, &case_ctx)?;
            for b in &case_blocks[target] {
                if !self.owned[b.0] {
                    return fallback("struct.case_left_block_unstructured");
                }
            }
            rendered.insert(*target, r);
        }
        self.enclosing.pop();

        let mut case_values = Vec::new();
        for (k, t) in &cases {
            if Some(*t) == follow {
                let br = self.arena.push(RegionKind::Break(None));
                case_values.push((*k, br));
            } else {
                case_values.push((*k, rendered[&(*t)]));
            }
        }
        case_values.sort_by_key(|(k, _)| *k);
        let default_region = if Some(default) == follow {
            None
        } else {
            Some(rendered[&default])
        };
        self.claim(header, ctx.key)?;
        self.arena.nodes[content.0].kind = RegionKind::Switch {
            header,
            cases: case_values,
            default: default_region,
            follow,
        };
        let node = self.wrap_label(content);
        Ok((node, follow))
    }

    fn resolve_jump(&mut self, target: BlockId, _ctx: &Ctx) -> SResult<RegionId> {
        // Fold empty Goto trampolines first: javac emits them for `continue`
        // to a for-loop update and for `break` to an outer label. The
        // trampoline carries no statements, so folding it into the escape is
        // semantics-preserving.
        let mut effective = target;
        let mut chain = Vec::new();
        for _ in 0..8 {
            let b = self.cfg.block(effective);
            if !b.stmts.is_empty() {
                break;
            }
            let Term::Goto(next) = b.term else {
                break;
            };
            if next == effective || chain.contains(&effective) {
                break;
            }
            chain.push(effective);
            effective = next;
        }

        let jump = self.resolve_escape(effective);
        if jump.is_some() {
            for b in chain {
                if !self.owned[b.0] {
                    self.owned[b.0] = true;
                }
            }
        }
        jump.ok_or(Fallback {
            reason: "struct.unresolved_edge",
        })
    }

    fn resolve_escape(&mut self, target: BlockId) -> Option<RegionId> {
        for i in (0..self.enclosing.len()).rev() {
            if self.enclosing[i].break_follow == Some(target) {
                let need_label = self.enclosing[i + 1..].iter().any(|e| e.breakable);
                let label = if need_label {
                    Some(self.label_for(self.enclosing[i].node))
                } else {
                    None
                };
                self.escape_edges += 1;
                return Some(self.arena.push(RegionKind::Break(label)));
            }
        }
        for i in (0..self.enclosing.len()).rev() {
            if self.enclosing[i].is_loop && self.enclosing[i].continue_header == Some(target) {
                let need_label = self.enclosing[i + 1..].iter().any(|e| e.is_loop);
                let label = if need_label {
                    Some(self.label_for(self.enclosing[i].node))
                } else {
                    None
                };
                self.escape_edges += 1;
                return Some(self.arena.push(RegionKind::Continue(label)));
            }
        }
        None
    }

    fn label_for(&mut self, node: RegionId) -> u32 {
        if let Some(l) = self.labels.get(&node.0) {
            return *l;
        }
        let l = self.arena.alloc_label();
        self.labels.insert(node.0, l);
        l
    }

    fn wrap_label(&mut self, content: RegionId) -> RegionId {
        match self.labels.get(&content.0).copied() {
            Some(label) => self.arena.push(RegionKind::Labeled {
                label,
                body: content,
            }),
            None => content,
        }
    }
}
