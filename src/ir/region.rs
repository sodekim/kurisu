//! Control tree. Only the shapes produced by the straight-line skeleton are
//! constructed here; the control-flow milestone fills in the remaining
//! variants and their invariants.

use std::collections::BTreeSet;

use crate::ir::cfg::{BlockId, Cfg, Term};
use crate::ir::value::ValueId;
use crate::model::ClassRef;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct RegionId(pub(crate) u32);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct LabelId(pub(crate) u32);

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub(crate) struct LabelAllocator {
    pub next: u32,
}

impl LabelAllocator {
    pub(crate) fn alloc(&mut self) -> LabelId {
        let id = LabelId(self.next);
        self.next += 1;
        id
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LoopKind {
    While,
    DoWhile,
    Infinite,
}

#[derive(Clone, Debug)]
pub(crate) enum Region {
    Block(BlockId),
    Seq(Vec<RegionId>),
    If {
        branch: BlockId,
        then_: RegionId,
        else_: Option<RegionId>,
        follow: Option<BlockId>,
    },
    /// Multi-way branch (IR contract §4.2 invariant 6). `cases` is sorted by
    /// key; two keys may share a region. `default` is `None` when the default
    /// target is the follow (an absent `default:` clause). A case whose target
    /// is the follow is a `Break` leaf: an empty case that leaves the switch.
    Switch {
        header: BlockId,
        cases: Vec<(i32, RegionId)>,
        default: Option<RegionId>,
        follow: Option<BlockId>,
    },
    Loop {
        kind: LoopKind,
        header: BlockId,
        body: RegionId,
        follow: Option<BlockId>,
    },
    /// Exception construct boundary. `structure` only builds the boundary:
    /// `body` is the ordinary outside-in region of the handler group's entry
    /// (never clipped to the covered ranges), each clause body starts at its
    /// handler entry block, and `finally_` is always `None` here — the IR-B
    /// `finally` pass turns a catch-all clause into `Stmt::Try.finally_`
    /// (ADR 0009).
    Try {
        body: RegionId,
        catches: Vec<CatchClause>,
        finally_: Option<RegionId>,
    },
    /// Whole-region fallback (ADR 0003): a state machine over blocks that
    /// outside-in structuring could not close. `blocks` are `Region::Block`
    /// leaves in state order; `entry` is one of them. `convert` lowers this to
    /// `while (true) { switch (state) { ... } }` with existing `Stmt`s.
    Dispatch {
        entry: BlockId,
        blocks: Vec<RegionId>,
    },
    Labeled {
        label: LabelId,
        body: RegionId,
    },
    /// Leaves the innermost `Switch`/`Loop`; `None` is unlabeled.
    Break(Option<LabelId>),
    Continue(Option<LabelId>),
    #[allow(dead_code)] // terminal leaves; block handlers emit returns directly.
    Return(Option<ValueId>),
    #[allow(dead_code)]
    Throw(ValueId),
}

#[derive(Clone, Debug)]
pub(crate) struct CatchClause {
    pub kinds: CatchKinds,
    pub body: RegionId,
}

/// The exception type list of one handler group, in exception-table order.
/// `Any` is a `catch_all` clause; a handler cannot mix both (ADR 0009).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CatchKinds {
    Any,
    /// Same handler, one entry per type: a multi-catch when there are several.
    Types(Vec<ClassRef>),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RegionArena {
    pub regions: Vec<Region>,
    pub labels: LabelAllocator,
}

impl RegionArena {
    pub(crate) fn push(&mut self, region: Region) -> RegionId {
        let id = RegionId(self.regions.len() as u32);
        self.regions.push(region);
        id
    }

    pub(crate) fn get(&self, id: RegionId) -> Option<&Region> {
        self.regions.get(id.0 as usize)
    }

    /// First block of a region (`Seq` takes its first child). `None` for a
    /// leaf that holds no block.
    pub(crate) fn entry(&self, id: RegionId) -> Option<BlockId> {
        match self.get(id)? {
            Region::Block(block) => Some(*block),
            Region::Seq(children) => children.first().and_then(|child| self.entry(*child)),
            Region::If { branch, .. } => Some(*branch),
            Region::Switch { header, .. } => Some(*header),
            Region::Loop { header, .. } => Some(*header),
            Region::Try { body, .. } => self.entry(*body),
            Region::Dispatch { entry, .. } => Some(*entry),
            Region::Labeled { body, .. } => self.entry(*body),
            Region::Break(_) | Region::Continue(_) | Region::Return(_) | Region::Throw(_) => None,
        }
    }

    /// Blocks a region can leave through when it completes normally. An empty
    /// set means every path ends in `return`/`throw`/`break`; a single block
    /// is the join the region falls out to. `convert` uses this to derive
    /// `SwitchCase::falls_through` from the case-body terminators instead of
    /// storing a second fact (IR contract §4.2 invariant 6).
    pub(crate) fn exits(&self, cfg: &Cfg, id: RegionId) -> Result<BTreeSet<BlockId>, &'static str> {
        let mut exits = BTreeSet::new();
        self.collect_exits(cfg, id, &mut exits)?;
        Ok(exits)
    }

    fn collect_exits(
        &self,
        cfg: &Cfg,
        id: RegionId,
        exits: &mut BTreeSet<BlockId>,
    ) -> Result<(), &'static str> {
        match self.get(id).ok_or("missing region")? {
            Region::Block(block) => {
                let block = cfg.block(*block).ok_or("missing block")?;
                match &block.term {
                    Term::Goto(target) => {
                        exits.insert(*target);
                    }
                    Term::Branch {
                        if_true, if_false, ..
                    } => {
                        exits.insert(*if_true);
                        exits.insert(*if_false);
                    }
                    Term::Switch { cases, default, .. } => {
                        exits.insert(*default);
                        for (_, target) in cases {
                            exits.insert(*target);
                        }
                    }
                    Term::Return(_) | Term::Throw(_) => {}
                }
            }
            Region::Seq(children) => {
                if let Some(last) = children.last() {
                    self.collect_exits(cfg, *last, exits)?;
                }
            }
            Region::If {
                branch,
                then_,
                else_,
                follow,
            } => {
                if let Some(follow) = follow {
                    exits.insert(*follow);
                    return Ok(());
                }
                self.collect_exits(cfg, *then_, exits)?;
                match else_ {
                    Some(else_) => self.collect_exits(cfg, *else_, exits)?,
                    None => {
                        // The missing arm is the branch edge that leaves the
                        // region directly.
                        let block = cfg.block(*branch).ok_or("missing if branch block")?;
                        let then_entry = self.entry(*then_).ok_or("if arm has no entry block")?;
                        if let Term::Branch {
                            if_true, if_false, ..
                        } = &block.term
                        {
                            let other = if then_entry == *if_true {
                                *if_false
                            } else {
                                *if_true
                            };
                            exits.insert(other);
                        } else {
                            return Err("if region does not start at a branch");
                        }
                    }
                }
            }
            Region::Switch {
                cases,
                default,
                follow,
                ..
            } => {
                if let Some(follow) = follow {
                    exits.insert(*follow);
                    return Ok(());
                }
                let mut unique = BTreeSet::new();
                for (_, region) in cases {
                    unique.insert(*region);
                }
                if let Some(default) = default {
                    unique.insert(*default);
                }
                for region in unique {
                    self.collect_exits(cfg, region, exits)?;
                }
            }
            Region::Loop { body, follow, .. } => {
                if let Some(follow) = follow {
                    exits.insert(*follow);
                    return Ok(());
                }
                self.collect_exits(cfg, *body, exits)?;
            }
            Region::Try {
                body,
                catches,
                finally_,
            } => {
                // A try has no stored follow (ADR 0009): its normal exit is
                // the union of what the body and each clause body leave into.
                // A folded `finally_` decides the exit on its own.
                if let Some(finally_) = finally_ {
                    self.collect_exits(cfg, *finally_, exits)?;
                    return Ok(());
                }
                self.collect_exits(cfg, *body, exits)?;
                for clause in catches {
                    self.collect_exits(cfg, clause.body, exits)?;
                }
            }
            Region::Labeled { body, .. } => self.collect_exits(cfg, *body, exits)?,
            // A dispatcher's state graph is internal; it never falls out into
            // the surrounding region.
            Region::Dispatch { .. } => {}
            Region::Break(_) | Region::Continue(_) | Region::Return(_) | Region::Throw(_) => {}
        }
        Ok(())
    }
}
