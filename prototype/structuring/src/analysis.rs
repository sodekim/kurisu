//! Graph analyses the probe needs, kept as close to `analysis` in the IR
//! contract as the mini IR allows: idom / ipdom, natural loops, SCC entry
//! counts. Nothing here reads expressions.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::ir::{BlockId, Cfg, Term};

#[derive(Debug, Clone)]
pub struct LoopInfo {
    pub header: BlockId,
    pub blocks: BTreeSet<BlockId>,
    pub latches: Vec<BlockId>,
}

#[derive(Debug, Clone)]
pub struct Scc {
    pub blocks: BTreeSet<BlockId>,
    /// Every edge from outside the SCC into it: `(pred, target)`.
    pub external_entry_edges: Vec<(BlockId, BlockId)>,
    pub has_cycle: bool,
}

pub struct Analysis {
    pub reachable: BTreeSet<BlockId>,
    pub rpo: Vec<BlockId>,
    pub rpo_index: HashMap<BlockId, usize>,
    pub idom: Vec<Option<BlockId>>,
    pub ipdom: Vec<Option<BlockId>>,
    pub loops: BTreeMap<BlockId, LoopInfo>,
    pub loop_header: BTreeSet<BlockId>,
    pub sccs: Vec<Scc>,
}

impl Analysis {
    pub fn new(cfg: &Cfg) -> Analysis {
        let reachable = reachable(cfg);
        let rpo = rpo(cfg, &reachable);
        let rpo_index: HashMap<BlockId, usize> =
            rpo.iter().enumerate().map(|(i, b)| (*b, i)).collect();
        let idom = compute_idom(cfg, &rpo, &rpo_index, &reachable);
        let ipdom = compute_ipdom(cfg, &reachable);
        let loops = natural_loops(cfg, &idom, &reachable);
        let loop_header = loops.keys().copied().collect();
        let sccs = sccs(cfg, &reachable);
        Analysis {
            reachable,
            rpo,
            rpo_index,
            idom,
            ipdom,
            loops,
            loop_header,
            sccs,
        }
    }

    pub fn dominates(&self, a: BlockId, b: BlockId) -> bool {
        if a == b {
            return true;
        }
        if !self.reachable.contains(&b) {
            return false;
        }
        let mut cur = b;
        loop {
            match self.idom[cur.0] {
                Some(parent) if parent == a => return true,
                Some(parent) if parent == cur => return false,
                Some(parent) => cur = parent,
                None => return false,
            }
        }
    }

    pub fn ipdom_of(&self, b: BlockId) -> Option<BlockId> {
        self.ipdom[b.0]
    }

    pub fn loop_for_header(&self, h: BlockId) -> Option<&LoopInfo> {
        self.loops.get(&h)
    }

    /// The SCC that makes outside-in recursion impossible: a cyclic SCC with
    /// more than one entry edge. The ADR's `D` split is the only way past it;
    /// this probe reports it and dispatches.
    pub fn irreducible_scc(&self) -> Option<&Scc> {
        self.sccs
            .iter()
            .find(|s| s.has_cycle && s.external_entry_edges.len() > 1)
    }

    /// A cyclic SCC with more than one entry: either irreducible, or a
    /// forward jump into a loop body. `analysis::split` (D) is designed for
    /// the latter; without D both are dispatcher cases.
    pub fn multi_entry_cycle(&self) -> Option<(bool, &Scc)> {
        for scc in &self.sccs {
            if scc.has_cycle && scc.external_entry_edges.len() > 1 {
                let jump_into_loop = self.loops.keys().any(|header| {
                    scc.blocks.contains(header)
                        && scc
                            .external_entry_edges
                            .iter()
                            .any(|(_, target)| *target != *header)
                });
                return Some((jump_into_loop, scc));
            }
        }
        None
    }
}

fn reachable(cfg: &Cfg) -> BTreeSet<BlockId> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![cfg.entry];
    while let Some(b) = stack.pop() {
        if !seen.insert(b) {
            continue;
        }
        for s in &cfg.block(b).succ {
            stack.push(*s);
        }
    }
    seen
}

fn rpo(cfg: &Cfg, reachable: &BTreeSet<BlockId>) -> Vec<BlockId> {
    fn visit(
        cfg: &Cfg,
        b: BlockId,
        reachable: &BTreeSet<BlockId>,
        seen: &mut BTreeSet<BlockId>,
        post: &mut Vec<BlockId>,
    ) {
        if !reachable.contains(&b) || !seen.insert(b) {
            return;
        }
        for s in &cfg.block(b).succ {
            visit(cfg, *s, reachable, seen, post);
        }
        post.push(b);
    }
    let mut seen = BTreeSet::new();
    let mut post = Vec::new();
    visit(cfg, cfg.entry, reachable, &mut seen, &mut post);
    post.reverse();
    post
}

fn compute_idom(
    cfg: &Cfg,
    rpo: &[BlockId],
    rpo_index: &HashMap<BlockId, usize>,
    reachable: &BTreeSet<BlockId>,
) -> Vec<Option<BlockId>> {
    let n = cfg.blocks.len();
    let mut idom = vec![None; n];
    idom[cfg.entry.0] = Some(cfg.entry);
    loop {
        let mut changed = false;
        for &b in rpo.iter().skip(1) {
            let preds: Vec<BlockId> = cfg
                .block(b)
                .pred
                .iter()
                .copied()
                .filter(|p| reachable.contains(p) && idom[p.0].is_some())
                .collect();
            if preds.is_empty() {
                continue;
            }
            let mut new = preds[0];
            for p in preds.iter().skip(1) {
                new = intersect(&idom, rpo_index, *p, new);
            }
            if idom[b.0] != Some(new) {
                idom[b.0] = Some(new);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    idom
}

fn intersect(
    idom: &[Option<BlockId>],
    rpo_index: &HashMap<BlockId, usize>,
    mut a: BlockId,
    mut b: BlockId,
) -> BlockId {
    while a != b {
        while rpo_index[&a] > rpo_index[&b] {
            a = idom[a.0].expect("idom chain");
        }
        while rpo_index[&b] > rpo_index[&a] {
            b = idom[b.0].expect("idom chain");
        }
    }
    a
}

/// Postdominance on the reverse graph plus a virtual exit. Terminal blocks get
/// an edge to the virtual node. The reverse graph's adjacency is the original
/// predecessor list; its predecessor list (used by the idom intersection) is
/// the original successor list plus the virtual exit for terminals.
fn compute_ipdom(cfg: &Cfg, reachable: &BTreeSet<BlockId>) -> Vec<Option<BlockId>> {
    let n = cfg.blocks.len();
    let exit = n; // virtual
    let mut rev_adj: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
    let mut rev_pred: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
    for b in reachable {
        let succ = &cfg.block(*b).succ;
        if succ.is_empty() {
            rev_adj[exit].push(b.0);
            rev_pred[b.0].push(exit);
        }
        for s in succ {
            if reachable.contains(s) {
                // Reverse edge: s -> b.
                rev_adj[s.0].push(b.0);
                // In the reverse graph, s is a predecessor of b.
                rev_pred[b.0].push(s.0);
            }
        }
    }
    // RPO over the reverse graph starting at the virtual exit.
    let mut rpo_rev = Vec::new();
    let mut seen = BTreeSet::new();
    fn dfs_rev(node: usize, adj: &[Vec<usize>], seen: &mut BTreeSet<usize>, post: &mut Vec<usize>) {
        if !seen.insert(node) {
            return;
        }
        for p in &adj[node] {
            dfs_rev(*p, adj, seen, post);
        }
        post.push(node);
    }
    dfs_rev(exit, &rev_adj, &mut seen, &mut rpo_rev);
    rpo_rev.reverse();
    let index: HashMap<usize, usize> = rpo_rev.iter().enumerate().map(|(i, b)| (*b, i)).collect();

    let mut idom_rev: Vec<Option<usize>> = vec![None; n + 1];
    idom_rev[exit] = Some(exit);
    loop {
        let mut changed = false;
        for &b in rpo_rev.iter().skip(1) {
            let preds: Vec<usize> = rev_pred[b]
                .iter()
                .copied()
                .filter(|p| idom_rev[*p].is_some())
                .collect();
            if preds.is_empty() {
                continue;
            }
            let mut new = preds[0];
            for p in preds.iter().skip(1) {
                new = intersect_rev(&idom_rev, &index, *p, new);
            }
            if idom_rev[b] != Some(new) {
                idom_rev[b] = Some(new);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut ipdom = vec![None; n];
    for b in 0..n {
        ipdom[b] = match idom_rev[b] {
            Some(x) if x != exit => Some(BlockId(x)),
            _ => None,
        };
    }
    ipdom
}

fn intersect_rev(
    idom: &[Option<usize>],
    index: &HashMap<usize, usize>,
    mut a: usize,
    mut b: usize,
) -> usize {
    while a != b {
        while index[&a] > index[&b] {
            a = idom[a].expect("idom chain");
        }
        while index[&b] > index[&a] {
            b = idom[b].expect("idom chain");
        }
    }
    a
}

fn natural_loops(
    cfg: &Cfg,
    idom: &[Option<BlockId>],
    reachable: &BTreeSet<BlockId>,
) -> BTreeMap<BlockId, LoopInfo> {
    let dominates = |a: BlockId, b: BlockId| {
        if a == b {
            return true;
        }
        if !reachable.contains(&b) {
            return false;
        }
        let mut cur = b;
        loop {
            match idom[cur.0] {
                Some(parent) if parent == a => return true,
                Some(parent) if parent == cur => return false,
                Some(parent) => cur = parent,
                None => return false,
            }
        }
    };

    let mut loops: BTreeMap<BlockId, LoopInfo> = BTreeMap::new();
    for b in reachable {
        for s in &cfg.block(*b).succ {
            if !reachable.contains(s) || !dominates(*s, *b) {
                continue;
            }
            let header = *s;
            let entry = loops.entry(header).or_insert_with(|| LoopInfo {
                header,
                blocks: BTreeSet::new(),
                latches: Vec::new(),
            });
            entry.blocks.insert(header);
            entry.latches.push(*b);
            // Reverse reachability from the latch, stopping at the header.
            let mut stack = vec![*b];
            let mut seen = BTreeSet::new();
            while let Some(x) = stack.pop() {
                if x == header || !seen.insert(x) {
                    continue;
                }
                entry.blocks.insert(x);
                for p in &cfg.block(x).pred {
                    if reachable.contains(p) {
                        stack.push(*p);
                    }
                }
            }
        }
    }
    for loop_info in loops.values_mut() {
        loop_info.latches.sort_unstable();
        loop_info.latches.dedup();
    }
    loops
}

fn sccs(cfg: &Cfg, reachable: &BTreeSet<BlockId>) -> Vec<Scc> {
    // Iterative Tarjan, deterministic by block id.
    struct Tarjan {
        index: usize,
        indices: HashMap<BlockId, usize>,
        low: HashMap<BlockId, usize>,
        on_stack: BTreeSet<BlockId>,
        stack: Vec<BlockId>,
        out: Vec<Vec<BlockId>>,
    }
    fn strong_connect(cfg: &Cfg, v: BlockId, t: &mut Tarjan) {
        t.indices.insert(v, t.index);
        t.low.insert(v, t.index);
        t.index += 1;
        t.stack.push(v);
        t.on_stack.insert(v);
        for w in cfg.block(v).succ.clone() {
            if !t.indices.contains_key(&w) {
                strong_connect(cfg, w, t);
                let low_w = t.low[&w];
                let low_v = t.low[&v];
                t.low.insert(v, low_v.min(low_w));
            } else if t.on_stack.contains(&w) {
                let idx_w = t.indices[&w];
                let low_v = t.low[&v];
                t.low.insert(v, low_v.min(idx_w));
            }
        }
        if t.low[&v] == t.indices[&v] {
            let mut comp = Vec::new();
            loop {
                let w = t.stack.pop().expect("tarjan stack");
                t.on_stack.remove(&w);
                comp.push(w);
                if w == v {
                    break;
                }
            }
            comp.sort_unstable();
            t.out.push(comp);
        }
    }

    let mut t = Tarjan {
        index: 0,
        indices: HashMap::new(),
        low: HashMap::new(),
        on_stack: BTreeSet::new(),
        stack: Vec::new(),
        out: Vec::new(),
    };
    for b in reachable {
        if !t.indices.contains_key(b) {
            strong_connect(cfg, *b, &mut t);
        }
    }

    let mut result = Vec::new();
    for comp in t.out {
        let blocks: BTreeSet<BlockId> = comp.iter().copied().collect();
        let has_cycle = blocks.len() > 1 || {
            let b = comp[0];
            cfg.block(b).succ.contains(&b)
        };
        let mut entry_edges = BTreeSet::new();
        for b in &blocks {
            for p in &cfg.block(*b).pred {
                if !blocks.contains(p) && reachable.contains(p) {
                    entry_edges.insert((*p, *b));
                }
            }
        }
        if blocks.contains(&cfg.entry) {
            entry_edges.insert((cfg.entry, cfg.entry));
        }
        result.push(Scc {
            blocks,
            external_entry_edges: entry_edges.into_iter().collect(),
            has_cycle,
        });
    }
    result.sort_by_key(|s| s.blocks.iter().next().copied());
    result
}

/// Does `b`'s term target `t` exactly? Used by the structurer for switch
/// fallthrough bookkeeping.
pub fn term_goto_target(term: &Term) -> Option<BlockId> {
    match term {
        Term::Goto(t) => Some(*t),
        _ => None,
    }
}
