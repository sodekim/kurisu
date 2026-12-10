#![allow(dead_code)]
//! Throwaway probe for wayfinder #16.
//!
//! Question: do the #7 predicates (postdom follow-node, natural loops,
//! outside-in recursion, E/D/S fallback) structure the CFGs javac 8 actually
//! emits, and does the result compile and run with the same trace?
//!
//! Two corpora:
//! - hand CFGs (`hand_*`) covering the slices named by ADR 0003, including the
//!   failure shapes (irreducible SCC, forward entry into a loop, non-adjacent
//!   switch fallthrough);
//! - javac 8 fixtures (`fixtures/`), lifted with `bytecode.rs`, structured by
//!   the same code, and compared by trace against the original class.

mod analysis;
mod bytecode;
mod emit;
mod ir;
mod structure;

use std::fs;
use std::path::{Path, PathBuf};

use analysis::Analysis;
use ir::{BinOp, BlockId, Cfg, CmpOp, Cond, Expr, Stmt, Term};
use structure::{structure, FallbackLevel};

fn main() {
    let args = parse_args();
    let out = args.out.clone();
    fs::create_dir_all(&out).expect("create out dir");

    let mut report = String::new();
    let mut hand_cfgs = hand_cfgs();
    hand_cfgs.sort_by(|a, b| a.name.cmp(&b.name));

    let mut hand_java = String::new();
    hand_java.push_str("public final class Hand {\n");
    let mut expected = String::new();
    let mut check_java = String::new();
    check_java.push_str("public final class HandCheck {\n  public static void main(String[] args) {\n");
    for cfg in &hand_cfgs {
        let an = Analysis::new(cfg);
        let so = structure(cfg, &an);
        report.push_str(&format!(
            "hand {} blocks={} regions={} labels={} escapes={} fallback={} reasons={} dump={}\n",
            cfg.name,
            so.stats.blocks,
            so.stats.regions,
            so.stats.labels,
            so.stats.escape_edges,
            level_name(so.stats.fallback_level),
            if so.stats.reasons.is_empty() {
                "-".to_string()
            } else {
                so.stats.reasons.join(",")
            },
            so.dump.replace('\n', " ")
        ));
        emit::emit_method(&mut hand_java, cfg, &so);
        append_expected(&mut expected, cfg, &an);
        append_hand_check(&mut check_java, cfg);
    }
    hand_java.push_str(LABELED_BLOCK_METHOD);
    hand_java.push_str("}\n");
    check_java.push_str(LABELED_BLOCK_CHECK);
    check_java.push_str("  }\n}\n");

    write(&out.join("Hand.java"), &hand_java);
    write(&out.join("HandCheck.java"), &check_java);
    write(&out.join("Trace.java"), TRACE_JAVA);
    expected.push_str(LABELED_BLOCK_EXPECTED);
    write(&out.join("expected-hand.txt"), &expected);

    if let Some(dir) = &args.fixtures {
        probe_fixtures(dir, &out, &mut report);
    }

    println!("{report}");
    write(&out.join("report.txt"), &report);
}

struct Args {
    fixtures: Option<PathBuf>,
    out: PathBuf,
}

fn parse_args() -> Args {
    let mut fixtures = None;
    let mut out = PathBuf::from("work/gen");
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--fixtures" => fixtures = Some(PathBuf::from(it.next().expect("--fixtures DIR"))),
            "--out" => out = PathBuf::from(it.next().expect("--out DIR")),
            other => panic!("unknown argument {other:?}"),
        }
    }
    Args { fixtures, out }
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, content).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

fn level_name(level: FallbackLevel) -> &'static str {
    match level {
        FallbackLevel::None => "none",
        FallbackLevel::Duplication => "duplication",
        FallbackLevel::Dispatcher => "dispatcher",
    }
}

fn probe_fixtures(dir: &Path, out: &Path, report: &mut String) {
    let mut classes = Vec::new();
    collect_class_files(dir, &mut classes);
    classes.sort();
    for path in classes {
        // One fixture class keeps the generated output and the harness in
        // lockstep; Harness/Trace are the driver, not the corpus.
        if path.file_stem().and_then(|s| s.to_str()) != Some("Fixtures") {
            continue;
        }
        let bytes = fs::read(&path).expect("read class");
        let class = bytecode::lift_class(&bytes)
            .unwrap_or_else(|e| panic!("lift {}: {e}", path.display()));
        let mut rendered = Vec::new();
        for cfg in &class.methods {
            let an = Analysis::new(cfg);
            let so = structure(cfg, &an);
            report.push_str(&format!(
                "fixture {} blocks={} regions={} labels={} escapes={} fallback={} reasons={} dump={}\n",
                cfg.name,
                so.stats.blocks,
                so.stats.regions,
                so.stats.labels,
                so.stats.escape_edges,
                level_name(so.stats.fallback_level),
                if so.stats.reasons.is_empty() {
                    "-".to_string()
                } else {
                    so.stats.reasons.join(",")
                },
                so.dump.replace('\n', " ")
            ));
            rendered.push((cfg.clone(), so));
        }
        let source = bytecode::emit_class(&class.package, &class.simple_name, &rendered);
        let mut path = out.to_path_buf();
        if !class.package.is_empty() {
            path = path.join(class.package.replace('.', "/"));
        }
        write(&path.join(format!("{}.java", class.simple_name)), &source);
    }
}

fn collect_class_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_class_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("class") {
                out.push(path);
            }
        }
    }
}

fn append_expected(out: &mut String, cfg: &Cfg, _an: &Analysis) {
    for args in grid(cfg.params) {
        let trace = cfg
            .interpret(&args, 20_000)
            .map(|tags| {
                tags.iter()
                    .map(|t| format!("{t},"))
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_else(|| "LOOP".to_string());
        let a = args
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(" ");
        out.push_str(&format!("{} {} | {}\n", cfg.name, a, trace));
    }
}

fn append_hand_check(out: &mut String, cfg: &Cfg) {
    match cfg.params {
        1 => {
            out.push_str(&format!(
                "    for (int p0 : new int[]{{-2,-1,0,1,2,3,4}}) {{\n      Trace.reset(); Hand.{}(p0);\n      System.out.println(\"{} \" + p0 + \" | \" + Trace.text());\n    }}\n",
                cfg.name, cfg.name
            ));
        }
        2 => {
            out.push_str(&format!(
                "    for (int p0 : new int[]{{-1,0,1,2,3}}) for (int p1 : new int[]{{-2,0,2}}) {{\n      Trace.reset(); Hand.{}(p0, p1);\n      System.out.println(\"{} \" + p0 + \" \" + p1 + \" | \" + Trace.text());\n    }}\n",
                cfg.name, cfg.name
            ));
        }
        _ => panic!("hand cfg {} has an unsupported parameter count", cfg.name),
    }
}

fn grid(params: usize) -> Vec<Vec<i32>> {
    match params {
        1 => vec![-2, -1, 0, 1, 2, 3, 4].into_iter().map(|p| vec![p]).collect(),
        2 => {
            let mut out = Vec::new();
            for p in [-1, 0, 1, 2, 3] {
                for q in [-2, 0, 2] {
                    out.push(vec![p, q]);
                }
            }
            out
        }
        _ => panic!("grid for {params} params"),
    }
}

const LABELED_BLOCK_METHOD: &str = r#"
  static void labeled_block_probe(int p0) {
    L0: {
      if (p0 > 0) {
        break L0;
      }
      Trace.add(1);
    }
    Trace.add(2);
    return;
  }
"#;

const LABELED_BLOCK_CHECK: &str = r#"    for (int p0 : new int[] {-2, -1, 0, 1, 2, 3, 4}) {
      Trace.reset();
      Hand.labeled_block_probe(p0);
      System.out.println("labeled_block_probe " + p0 + " | " + Trace.text());
    }
"#;

const LABELED_BLOCK_EXPECTED: &str = r#"labeled_block_probe -2 | 1,2,
labeled_block_probe -1 | 1,2,
labeled_block_probe 0 | 1,2,
labeled_block_probe 1 | 2,
labeled_block_probe 2 | 2,
labeled_block_probe 3 | 2,
labeled_block_probe 4 | 2,
"#;

const TRACE_JAVA: &str = r#"public final class Trace {
  private static final StringBuilder SB = new StringBuilder();
  public static void reset() { SB.setLength(0); }
  public static void add(int v) { SB.append(v).append(','); }
  public static String text() { return SB.toString(); }
}
"#;

fn hand_cfgs() -> Vec<Cfg> {
    vec![
        diamond(),
        no_else(),
        nested_if(),
        while_loop(),
        do_while(),
        switch_fallthrough(),
        switch_nonadjacent(),
        nested_labeled(),
        irreducible(),
        forward_into_loop(),
        infinite_break(),
        multi_exit_loop(),
    ]
}

fn p(i: u16) -> Expr {
    Expr::Param(i)
}

fn v(i: u16) -> Expr {
    Expr::Local(i)
}

fn i(n: i32) -> Expr {
    Expr::Int(n)
}

fn bin(op: BinOp, a: Expr, b: Expr) -> Expr {
    Expr::Bin(op, Box::new(a), Box::new(b))
}

fn add(a: Expr, b: Expr) -> Expr {
    bin(BinOp::Add, a, b)
}

fn sub(a: Expr, b: Expr) -> Expr {
    bin(BinOp::Sub, a, b)
}

fn mul(a: Expr, b: Expr) -> Expr {
    bin(BinOp::Mul, a, b)
}

fn cmp(op: CmpOp, a: Expr, b: Expr) -> Cond {
    Cond::Cmp(op, a, b)
}

fn trace(e: Expr) -> Stmt {
    Stmt::Trace(e)
}

fn assign(slot: u16, e: Expr) -> Stmt {
    Stmt::Assign(slot, e)
}

fn b(id: usize) -> BlockId {
    BlockId(id)
}

fn goto(t: usize) -> Term {
    Term::Goto(b(t))
}

fn branch(cond: Cond, t: usize, f: usize) -> Term {
    Term::Branch {
        cond,
        if_true: b(t),
        if_false: b(f),
    }
}

fn def(stmts: Vec<Stmt>, term: Term) -> (Vec<Stmt>, Term) {
    (stmts, term)
}

fn diamond() -> Cfg {
    Cfg::from_defs(
        "diamond",
        1,
        vec![
            def(vec![], branch(cmp(CmpOp::Gt, p(0), i(0)), 1, 2)),
            def(vec![trace(i(1))], goto(3)),
            def(vec![trace(i(2))], goto(3)),
            def(vec![trace(i(9))], Term::Return),
        ],
    )
}

fn no_else() -> Cfg {
    Cfg::from_defs(
        "no_else",
        1,
        vec![
            def(vec![], branch(cmp(CmpOp::Eq, p(0), i(0)), 1, 2)),
            def(vec![trace(i(1))], goto(2)),
            def(vec![trace(i(9))], Term::Return),
        ],
    )
}

fn nested_if() -> Cfg {
    Cfg::from_defs(
        "nested_if",
        2,
        vec![
            def(vec![], branch(cmp(CmpOp::Gt, p(0), i(0)), 1, 2)),
            def(vec![], branch(cmp(CmpOp::Gt, p(1), i(0)), 3, 4)),
            def(vec![trace(i(3))], goto(6)),
            def(vec![trace(i(1))], goto(5)),
            def(vec![trace(i(2))], goto(5)),
            def(vec![trace(i(4))], goto(6)),
            def(vec![trace(i(9))], Term::Return),
        ],
    )
}

fn while_loop() -> Cfg {
    Cfg::from_defs(
        "while_loop",
        1,
        vec![
            def(vec![assign(1, i(0))], goto(1)),
            def(vec![], branch(cmp(CmpOp::Lt, v(1), p(0)), 2, 4)),
            def(vec![trace(v(1))], goto(3)),
            def(vec![assign(1, add(v(1), i(1)))], goto(1)),
            def(vec![trace(i(99))], Term::Return),
        ],
    )
}

fn do_while() -> Cfg {
    Cfg::from_defs(
        "do_while",
        1,
        vec![
            def(vec![assign(1, i(0))], goto(1)),
            def(vec![trace(v(1))], goto(2)),
            def(vec![assign(1, add(v(1), i(1)))], branch(cmp(CmpOp::Lt, v(1), p(0)), 1, 3)),
            def(vec![trace(i(99))], Term::Return),
        ],
    )
}

fn switch_fallthrough() -> Cfg {
    Cfg::from_defs(
        "switch_fallthrough",
        1,
        vec![
            def(
                vec![],
                Term::Switch {
                    key: p(0),
                    cases: vec![(0, b(1)), (1, b(2)), (2, b(3))],
                    default: b(4),
                },
            ),
            def(vec![trace(i(10))], goto(2)),
            def(vec![trace(i(20))], goto(5)),
            def(vec![trace(i(30))], goto(5)),
            def(vec![trace(i(40))], goto(5)),
            def(vec![trace(i(99))], Term::Return),
        ],
    )
}

fn switch_nonadjacent() -> Cfg {
    Cfg::from_defs(
        "switch_nonadjacent",
        1,
        vec![
            def(
                vec![],
                Term::Switch {
                    key: p(0),
                    cases: vec![(0, b(1)), (1, b(2)), (2, b(3))],
                    default: b(4),
                },
            ),
            def(vec![trace(i(10))], goto(3)),
            def(vec![trace(i(20))], goto(5)),
            def(vec![trace(i(30))], goto(5)),
            def(vec![trace(i(40))], goto(5)),
            def(vec![trace(i(99))], Term::Return),
        ],
    )
}

fn nested_labeled() -> Cfg {
    Cfg::from_defs(
        "nested_labeled",
        1,
        vec![
            def(vec![assign(1, i(0))], goto(1)),
            def(vec![], branch(cmp(CmpOp::Lt, v(1), p(0)), 2, 9)),
            def(vec![assign(2, i(0))], goto(3)),
            def(vec![], branch(cmp(CmpOp::Lt, v(2), p(0)), 4, 8)),
            def(
                vec![assign(1, add(v(1), i(1)))],
                branch(cmp(CmpOp::Eq, add(v(1), v(2)), i(2)), 1, 5),
            ),
            def(
                vec![],
                branch(cmp(CmpOp::Gt, mul(v(1), v(2)), i(3)), 9, 6),
            ),
            def(vec![trace(add(mul(v(1), i(10)), v(2)))], goto(7)),
            def(vec![assign(2, add(v(2), i(1)))], goto(3)),
            def(vec![assign(1, add(v(1), i(1)))], goto(1)),
            def(vec![trace(i(99))], Term::Return),
        ],
    )
}

fn irreducible() -> Cfg {
    Cfg::from_defs(
        "irreducible",
        2,
        vec![
            def(vec![], branch(cmp(CmpOp::Gt, p(0), i(0)), 1, 3)),
            def(vec![assign(2, add(v(2), i(1))), trace(v(2))], goto(2)),
            def(vec![], branch(cmp(CmpOp::Lt, v(2), p(1)), 1, 4)),
            def(vec![trace(i(0))], goto(2)),
            def(vec![trace(i(9))], Term::Return),
        ],
    )
}

fn forward_into_loop() -> Cfg {
    Cfg::from_defs(
        "forward_into_loop",
        2,
        vec![
            def(vec![assign(2, i(0))], goto(1)),
            def(vec![], branch(cmp(CmpOp::Gt, p(0), i(0)), 3, 2)),
            def(vec![], goto(4)),
            def(vec![trace(i(100)), assign(2, add(v(2), i(1)))], goto(4)),
            def(vec![], branch(cmp(CmpOp::Lt, v(2), p(1)), 3, 5)),
            def(vec![trace(i(99))], Term::Return),
        ],
    )
}

fn multi_exit_loop() -> Cfg {
    Cfg::from_defs(
        "multi_exit_loop",
        1,
        vec![
            def(vec![assign(1, i(0))], goto(1)),
            def(vec![assign(1, add(v(1), i(1)))], goto(2)),
            def(vec![], branch(cmp(CmpOp::Lt, v(1), p(0)), 3, 4)),
            def(vec![], branch(cmp(CmpOp::Eq, v(1), i(2)), 5, 1)),
            def(vec![trace(i(1))], goto(6)),
            def(vec![trace(i(2))], goto(6)),
            def(vec![trace(i(99))], Term::Return),
        ],
    )
}

fn infinite_break() -> Cfg {
    Cfg::from_defs(
        "infinite_break",
        1,
        vec![
            def(vec![assign(1, p(0))], goto(1)),
            def(vec![assign(1, sub(v(1), i(1)))], goto(2)),
            def(vec![], branch(cmp(CmpOp::Gt, v(1), i(0)), 3, 4)),
            def(vec![trace(v(1))], goto(1)),
            def(vec![trace(i(99))], Term::Return),
        ],
    )
}
