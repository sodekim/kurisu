//! Region tree -> Java source. The emitter is deliberately thin: all control
//! decisions were made by `structure`; this file only spells them.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::ir::{BlockId, Cfg, Cond, Stmt, Term};
use crate::structure::{
    LoopKind, RegionArena, RegionId, RegionKind, StructureOutput,
};

pub fn emit_method(out: &mut String, cfg: &Cfg, so: &StructureOutput) {
    let params = (0..cfg.params)
        .map(|i| format!("int p{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let _ = writeln!(out, "  static void {}({}) {{", cfg.name, params);
    let mut slots = cfg.used_slots();
    slots.retain(|s| (*s as usize) >= cfg.params);
    for slot in slots {
        let _ = writeln!(out, "    int v{slot} = 0;");
    }
    let mut e = Emitter {
        cfg,
        arena: &so.arena,
        out,
    };
    e.region(so.root, 2);
    let _ = writeln!(out, "  }}");
    let _ = writeln!(out);
}

struct Emitter<'a> {
    cfg: &'a Cfg,
    arena: &'a RegionArena,
    out: &'a mut String,
}

impl<'a> Emitter<'a> {
    fn line(&mut self, indent: usize, text: &str) {
        let _ = writeln!(self.out, "{}{}", "  ".repeat(indent), text);
    }

    fn open(&mut self, indent: usize, text: &str) {
        let _ = writeln!(self.out, "{}{} {{", "  ".repeat(indent), text);
    }

    fn close(&mut self, indent: usize) {
        self.line(indent, "}");
    }

    fn block_stmts(&mut self, b: BlockId, indent: usize) {
        for s in &self.cfg.block(b).stmts {
            let line = match s {
                Stmt::Trace(e) => format!("Trace.add({});", e.java()),
                Stmt::Assign(slot, e) => format!("v{slot} = {};", e.java()),
            };
            self.line(indent, &line);
        }
    }

    fn region(&mut self, id: RegionId, indent: usize) {
        match &self.arena.node(id).kind {
            RegionKind::Empty => {}
            RegionKind::Block(b) => self.block_stmts(*b, indent),
            RegionKind::Seq(items) => {
                let items = items.clone();
                let mut i = 0;
                while i < items.len() {
                    if i + 1 < items.len() {
                        if let Some((init, header, body, update, follow, label)) =
                            self.for_pattern(items[i], items[i + 1])
                        {
                            self.emit_for(init, header, &body, update, follow, label, indent);
                            i += 2;
                            continue;
                        }
                    }
                    self.region(items[i], indent);
                    i += 1;
                }
            }
            RegionKind::If {
                branch,
                then_,
                else_,
                follow,
            } => {
                self.block_stmts(*branch, indent);
                let Term::Branch {
                    cond,
                    if_true,
                    if_false: _,
                } = &self.cfg.block(*branch).term
                else {
                    panic!("If branch block has a non-branch term");
                };
                let cond = match follow {
                    Some(f) if f == if_true => cond.negate(),
                    _ => cond.clone(),
                };
                self.open(indent, &format!("if ({})", cond.java()));
                self.region(*then_, indent + 1);
                if let Some(e) = else_ {
                    self.line(indent, "} else {");
                    self.region(*e, indent + 1);
                }
                self.close(indent);
            }
            RegionKind::Loop {
                kind,
                header,
                body,
                follow,
            } => match kind {
                LoopKind::While => {
                    let Term::Branch {
                        cond,
                        if_true,
                        if_false,
                    } = &self.cfg.block(*header).term
                    else {
                        panic!("While header is not a branch");
                    };
                    let body_entry = match follow {
                        Some(f) if f == if_true => *if_false,
                        Some(f) if f == if_false => *if_true,
                        _ => panic!("While header has no outside successor"),
                    };
                    let cond = if body_entry == *if_true {
                        cond.clone()
                    } else {
                        cond.negate()
                    };
                    self.open(indent, &format!("while ({})", cond.java()));
                    self.region(*body, indent + 1);
                    self.close(indent);
                }
                LoopKind::Infinite => {
                    self.open(indent, "while (true)");
                    self.region(*body, indent + 1);
                    self.close(indent);
                }
                LoopKind::DoWhile => {
                    let latch = self.find_latch(*body, *header);
                    self.open(indent, "do");
                    self.region(*body, indent + 1);
                    let Term::Branch {
                        cond,
                        if_true,
                        if_false,
                    } = &self.cfg.block(latch).term
                    else {
                        panic!("DoWhile latch is not a branch");
                    };
                    let cond = if *if_true == *header {
                        cond.clone()
                    } else if *if_false == *header {
                        cond.negate()
                    } else {
                        panic!("DoWhile latch does not branch to the header");
                    };
                    self.line(indent, &format!("}} while ({});", cond.java()));
                }
            },
            RegionKind::Switch {
                header,
                cases,
                default,
                follow,
            } => {
                self.block_stmts(*header, indent);
                let Term::Switch { key, .. } = &self.cfg.block(*header).term else {
                    panic!("Switch header is not a switch");
                };
                self.open(indent, &format!("switch ({})", key.java()));
                self.switch_body(*header, cases, default, *follow, indent + 1);
                self.close(indent);
            }
            RegionKind::Labeled { label, body } => {
                match &self.arena.node(*body).kind {
                    RegionKind::Loop { .. } | RegionKind::Switch { .. } => {
                        let _ = write!(self.out, "{}L{}: ", "  ".repeat(indent), label);
                        // The indentation the nested emitter writes lands after
                        // the label on the same line; extra whitespace is
                        // legal Java and keeps this branch tiny.
                        self.region(*body, indent);
                    }
                    _ => panic!("labeled region is not a loop or switch"),
                }
            }
            RegionKind::Break(l) => {
                let line = match l {
                    Some(l) => format!("break L{l};"),
                    None => "break;".to_string(),
                };
                self.line(indent, &line);
            }
            RegionKind::Continue(l) => {
                let line = match l {
                    Some(l) => format!("continue L{l};"),
                    None => "continue;".to_string(),
                };
                self.line(indent, &line);
            }
            RegionKind::Return => self.line(indent, "return;"),
            RegionKind::Throw => self.line(indent, "throw new RuntimeException();"),
            RegionKind::Dispatch { entry, blocks } => {
                self.dispatch(*entry, blocks, indent);
            }
        }
    }

    fn stmt_text(&self, s: &Stmt) -> String {
        match s {
            Stmt::Trace(e) => format!("Trace.add({})", e.java()),
            Stmt::Assign(slot, e) => format!("v{slot} = {}", e.java()),
        }
    }

    /// `for` is IR-B sugar over a While whose body tail is the unique update
    /// block. #7 keeps `LoopKind::For` out of Region, so the probe detects the
    /// shape here, at emission time, exactly as the planned `passes` would.
    fn for_pattern(
        &self,
        init_id: RegionId,
        loop_id: RegionId,
    ) -> Option<(BlockId, BlockId, Vec<RegionId>, BlockId, Option<BlockId>, Option<u32>)> {
        let RegionKind::Block(init) = &self.arena.node(init_id).kind else {
            return None;
        };
        let (loop_id, label) = match &self.arena.node(loop_id).kind {
            RegionKind::Labeled { label, body } => (*body, Some(*label)),
            _ => (loop_id, None),
        };
        let RegionKind::Loop {
            kind: LoopKind::While,
            header,
            body,
            follow,
        } = &self.arena.node(loop_id).kind
        else {
            return None;
        };
        if !matches!(self.cfg.block(*init).term, Term::Goto(_)) {
            return None;
        }
        let Term::Goto(init_target) = self.cfg.block(*init).term else {
            return None;
        };
        if init_target != *header {
            return None;
        }
        let body_items = match &self.arena.node(*body).kind {
            RegionKind::Seq(items) => items.clone(),
            _ => return None,
        };
        if body_items.len() < 2 {
            return None;
        }
        let last = self.arena.node(*body_items.last()?);
        if !matches!(last.kind, RegionKind::Continue(None)) {
            return None;
        }
        let RegionKind::Block(update) = self.arena.node(body_items[body_items.len() - 2]).kind else {
            return None;
        };
        let Term::Goto(update_target) = self.cfg.block(update).term else {
            return None;
        };
        if update_target != *header {
            return None;
        }
        // javac merges a short while body and its latch into one block; a
        // naive tail promotion would move the whole body into the for-update
        // clause. Only promote a distinct, assignment-only latch with a real
        // body in front of it.
        if !self.cfg.block(update).stmts.iter().all(|s| matches!(s, Stmt::Assign(..))) {
            return None;
        }
        let mut without_update = body_items[..body_items.len() - 2].to_vec();
        if without_update.is_empty() {
            return None;
        }
        without_update.shrink_to_fit();
        Some((*init, *header, without_update, update, *follow, label))
    }

    fn emit_for(
        &mut self,
        init: BlockId,
        header: BlockId,
        body: &[RegionId],
        update: BlockId,
        follow: Option<BlockId>,
        label: Option<u32>,
        indent: usize,
    ) {
        let init_text = self
            .cfg
            .block(init)
            .stmts
            .iter()
            .map(|s| self.stmt_text(s))
            .collect::<Vec<_>>()
            .join(", ");
        let update_text = self
            .cfg
            .block(update)
            .stmts
            .iter()
            .map(|s| self.stmt_text(s))
            .collect::<Vec<_>>()
            .join(", ");
        let Term::Branch {
            cond,
            if_true,
            if_false,
        } = &self.cfg.block(header).term
        else {
            panic!("for header is not a branch");
        };
        let body_entry = match follow {
            Some(f) if f == *if_true => *if_false,
            Some(f) if f == *if_false => *if_true,
            _ => panic!("for header has no outside successor"),
        };
        let cond = if body_entry == *if_true {
            cond.clone()
        } else {
            cond.negate()
        };
        if let Some(label) = label {
            let _ = write!(self.out, "{}L{}: ", "  ".repeat(indent), label);
        }
        self.open(
            indent,
            &format!("for ({}; {}; {})", init_text, cond.java(), update_text),
        );
        for r in body {
            self.region(*r, indent + 1);
        }
        self.close(indent);
    }

    fn find_latch(&self, id: RegionId, header: BlockId) -> BlockId {
        fn walk(
            cfg: &Cfg,
            arena: &RegionArena,
            id: RegionId,
            header: BlockId,
            seen: &mut std::collections::BTreeSet<RegionId>,
            out: &mut Option<BlockId>,
        ) {
            if !seen.insert(id) || out.is_some() {
                return;
            }
            match &arena.node(id).kind {
                RegionKind::Block(b) => {
                    if let Term::Branch {
                        if_true, if_false, ..
                    } = &cfg.block(*b).term
                    {
                        if *if_true == header || *if_false == header {
                            *out = Some(*b);
                        }
                    }
                }
                RegionKind::Seq(items) => {
                    for r in items {
                        walk(cfg, arena, *r, header, seen, out);
                    }
                }
                RegionKind::If {
                    then_, else_, ..
                } => {
                    walk(cfg, arena, *then_, header, seen, out);
                    if let Some(e) = else_ {
                        walk(cfg, arena, *e, header, seen, out);
                    }
                }
                RegionKind::Loop { body, .. } => {
                    walk(cfg, arena, *body, header, seen, out)
                }
                RegionKind::Switch {
                    cases, default, ..
                } => {
                    for (_, r) in cases {
                        walk(cfg, arena, *r, header, seen, out);
                    }
                    if let Some(d) = default {
                        walk(cfg, arena, *d, header, seen, out);
                    }
                }
                RegionKind::Labeled { body, .. } => {
                    walk(cfg, arena, *body, header, seen, out)
                }
                _ => {}
            }
        }
        let mut found = None;
        let mut seen = std::collections::BTreeSet::new();
        walk(self.cfg, self.arena, id, header, &mut seen, &mut found);
        found.unwrap_or_else(|| panic!("DoWhile body has no latch to header {}", header.0))
    }

    fn switch_body(
        &mut self,
        header: BlockId,
        cases: &[(i32, RegionId)],
        default: &Option<RegionId>,
        follow: Option<BlockId>,
        indent: usize,
    ) {
        #[derive(Default)]
        struct Group {
            keys: Vec<i32>,
            is_default: bool,
            region: Option<RegionId>,
        }
        let mut groups: BTreeMap<BlockId, Group> = BTreeMap::new();
        let fallback_start = follow.unwrap_or(BlockId(usize::MAX));
        for (key, region) in cases {
            let start = self.arena.first_block(*region).unwrap_or(fallback_start);
            let g = groups.entry(start).or_default();
            g.keys.push(*key);
            g.region = Some(*region);
        }
        if let Some(d) = default {
            let start = self.arena.first_block(*d).unwrap_or(fallback_start);
            let g = groups.entry(start).or_default();
            g.is_default = true;
            g.region = Some(*d);
        }
        let _ = header;
        for (_, mut g) in groups {
            g.keys.sort_unstable();
            for k in &g.keys {
                self.line(indent, &format!("case {k}:"));
            }
            if g.is_default {
                self.line(indent, "default:");
            }
            if let Some(r) = g.region {
                self.region(r, indent + 1);
            }
        }
    }

    fn dispatch(&mut self, entry: BlockId, blocks: &[BlockId], indent: usize) {
        self.line(indent, &format!("int state = {};", entry.0));
        self.open(indent, "while (true)");
        self.open(indent + 1, "switch (state)");
        for b in blocks {
            self.line(indent + 2, &format!("case {}:", b.0));
            let block = self.cfg.block(*b);
            for s in &block.stmts {
                let line = match s {
                    Stmt::Trace(e) => format!("Trace.add({});", e.java()),
                    Stmt::Assign(slot, e) => format!("v{slot} = {};", e.java()),
                };
                self.line(indent + 3, &line);
            }
            match &block.term {
                Term::Goto(t) => {
                    self.line(indent + 3, &format!("state = {};", t.0));
                    self.line(indent + 3, "continue;");
                }
                Term::Branch {
                    cond,
                    if_true,
                    if_false,
                } => {
                    self.line(
                        indent + 3,
                        &format!(
                            "state = ({}) ? {} : {};",
                            cond.java(),
                            if_true.0,
                            if_false.0
                        ),
                    );
                    self.line(indent + 3, "continue;");
                }
                Term::Switch {
                    key,
                    cases,
                    default,
                } => {
                    self.line(indent + 3, &format!("switch ({}) {{", key.java()));
                    for (k, t) in cases {
                        self.line(indent + 4, &format!("case {k}: state = {}; break;", t.0));
                    }
                    self.line(indent + 4, &format!("default: state = {};", default.0));
                    self.line(indent + 3, "}");
                    self.line(indent + 3, "continue;");
                }
                Term::Return => self.line(indent + 3, "return;"),
                Term::Throw => self.line(indent + 3, "throw new RuntimeException();"),
            }
        }
        self.line(indent + 2, "default:");
        self.line(indent + 3, "throw new IllegalStateException();");
        self.close(indent + 1);
        self.close(indent);
    }

    #[allow(dead_code)]
    fn cond_negated(c: &Cond) -> String {
        c.negate().java()
    }
}
