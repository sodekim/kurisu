//! Bytecode -> mini IR-A, only for the fixture subset.
//!
//! The probe needs *real* javac 8 CFGs, not hand-drawn lookalikes. This lifter
//! is intentionally narrow: int-only static methods, empty operand stack at
//! every block boundary, no exceptions, no fields, no arrays, and the only
//! call allowed is `Trace.add(int)`. Anything else fails loudly instead of
//! silently changing the experiment.

use std::collections::{BTreeMap, BTreeSet};

use cafebabe::attributes::AttributeData;
use cafebabe::bytecode::{JumpOffset, Opcode};
use cafebabe::descriptors::{FieldType, ReturnDescriptor};
use cafebabe::{parse_class, MethodInfo};

use crate::ir::{BinOp, BlockId, Block, Cfg, CmpOp, Cond, Expr, Stmt, Term};

pub struct LiftedClass {
    pub package: String,
    pub simple_name: String,
    pub methods: Vec<Cfg>,
}

pub fn lift_class(bytes: &[u8]) -> Result<LiftedClass, String> {
    let class = parse_class(bytes).map_err(|e| format!("parse: {e}"))?;
    let full = class.this_class.to_string();
    let (package, simple_name) = match full.rsplit_once('/').or_else(|| full.rsplit_once('.')) {
        Some((p, s)) => (p.to_string(), s.to_string()),
        None => (String::new(), full),
    };
    let mut methods = Vec::new();
    for method in &class.methods {
        if method.name == "<init>" || method.name == "<clinit>" {
            continue;
        }
        if !method.access_flags.contains(cafebabe::MethodAccessFlags::STATIC) {
            return Err(format!("method {} is not static", method.name));
        }
        let code = method
            .attributes
            .iter()
            .find_map(|a| match &a.data {
                AttributeData::Code(c) => Some(c),
                _ => None,
            })
            .ok_or_else(|| format!("method {} has no Code", method.name))?;
        if !code.exception_table.is_empty() {
            return Err(format!(
                "method {} has an exception table; try/catch is out of #16 scope",
                method.name
            ));
        }
        methods.push(lift_method(method, code)?);
    }
    Ok(LiftedClass {
        package,
        simple_name,
        methods,
    })
}

fn lift_method(
    method: &MethodInfo,
    code: &cafebabe::attributes::CodeData,
) -> Result<Cfg, String> {
    if method.descriptor.return_type != ReturnDescriptor::Void {
        return Err(format!("method {} must return void", method.name));
    }
    for p in &method.descriptor.parameters {
        if p.dimensions != 0 || p.field_type != FieldType::Integer {
            return Err(format!(
                "method {} must take only int parameters",
                method.name
            ));
        }
    }
    let params = method.descriptor.parameters.len();
    if code.max_locals as usize > 64 {
        return Err(format!("method {} has too many locals", method.name));
    }
    let bytecode = code
        .bytecode
        .as_ref()
        .ok_or_else(|| format!("method {} has no decoded bytecode", method.name))?;
    let opcodes = &bytecode.opcodes;
    if opcodes.is_empty() {
        return Err(format!("method {} has empty code", method.name));
    }
    let off_index: BTreeMap<usize, usize> = opcodes
        .iter()
        .enumerate()
        .map(|(i, (off, _))| (*off, i))
        .collect();

    let mut leaders: BTreeSet<usize> = BTreeSet::new();
    leaders.insert(0);
    for (i, (off, op)) in opcodes.iter().enumerate() {
        let add_target = |rel: JumpOffset, leaders: &mut BTreeSet<usize>| -> Result<(), String> {
            let target = *off as i64 + rel as i64;
            if target < 0 || !off_index.contains_key(&(target as usize)) {
                return Err(format!(
                    "method {} jump at {off} targets non-instruction {target}",
                    method.name
                ));
            }
            leaders.insert(target as usize);
            Ok(())
        };
        match op {
            Opcode::Goto(rel)
            | Opcode::Jsr(rel) => {
                add_target(*rel, &mut leaders)?;
                if i + 1 < opcodes.len() {
                    leaders.insert(opcodes[i + 1].0);
                }
            }
            Opcode::Ifeq(rel)
            | Opcode::Ifne(rel)
            | Opcode::Iflt(rel)
            | Opcode::Ifge(rel)
            | Opcode::Ifgt(rel)
            | Opcode::Ifle(rel)
            | Opcode::IfIcmpeq(rel)
            | Opcode::IfIcmpne(rel)
            | Opcode::IfIcmplt(rel)
            | Opcode::IfIcmpge(rel)
            | Opcode::IfIcmpgt(rel)
            | Opcode::IfIcmple(rel) => {
                add_target(*rel, &mut leaders)?;
                if i + 1 < opcodes.len() {
                    leaders.insert(opcodes[i + 1].0);
                }
            }
            Opcode::Tableswitch(table) => {
                add_target(table.default, &mut leaders)?;
                for rel in &table.jumps {
                    add_target(*rel, &mut leaders)?;
                }
                if i + 1 < opcodes.len() {
                    leaders.insert(opcodes[i + 1].0);
                }
            }
            Opcode::Lookupswitch(table) => {
                add_target(table.default, &mut leaders)?;
                for (_, rel) in &table.match_offsets {
                    add_target(*rel, &mut leaders)?;
                }
                if i + 1 < opcodes.len() {
                    leaders.insert(opcodes[i + 1].0);
                }
            }
            Opcode::Return | Opcode::Athrow => {
                if i + 1 < opcodes.len() {
                    leaders.insert(opcodes[i + 1].0);
                }
            }
            _ => {}
        }
    }

    let leaders: Vec<usize> = leaders.into_iter().collect();
    let leader_block: BTreeMap<usize, BlockId> = leaders
        .iter()
        .enumerate()
        .map(|(i, off)| (*off, BlockId(i)))
        .collect();

    let mut blocks = Vec::new();
    for (bi, start) in leaders.iter().enumerate() {
        let start_i = off_index[start];
        let end_i = if bi + 1 < leaders.len() {
            off_index[&leaders[bi + 1]]
        } else {
            opcodes.len()
        };
        let (stmts, term) = lift_block(
            method,
            opcodes,
            start_i,
            end_i,
            &leader_block,
            params,
        )?;
        blocks.push(Block {
            id: BlockId(bi),
            start_pc: *start as u32,
            stmts,
            succ: term.successors(),
            term,
            pred: Vec::new(),
        });
    }
    let mut cfg = Cfg {
        name: method.name.to_string(),
        params,
        blocks,
        entry: BlockId(0),
    };
    cfg.reindex();
    Ok(cfg)
}

fn lift_block(
    method: &MethodInfo,
    opcodes: &[(usize, Opcode)],
    start: usize,
    end: usize,
    leader_block: &BTreeMap<usize, BlockId>,
    params: usize,
) -> Result<(Vec<Stmt>, Term), String> {
    let mut stack: Vec<Expr> = Vec::new();
    let mut stmts = Vec::new();
    let mut term = None;
    let next_off = opcodes.get(end).map(|(off, _)| *off);

    for i in start..end {
        let (off, op) = &opcodes[i];
        let local = |slot: u16| -> Expr {
            if (slot as usize) < params {
                Expr::Param(slot)
            } else {
                Expr::Local(slot)
            }
        };
        let pop = |stack: &mut Vec<Expr>| -> Result<Expr, String> {
            stack.pop().ok_or_else(|| {
                format!("method {}: operand stack underflow at {off}", method.name)
            })
        };
        match op {
            Opcode::Nop | Opcode::Breakpoint => {}
            Opcode::IconstM1 => stack.push(Expr::Int(-1)),
            Opcode::Iconst0 => stack.push(Expr::Int(0)),
            Opcode::Iconst1 => stack.push(Expr::Int(1)),
            Opcode::Iconst2 => stack.push(Expr::Int(2)),
            Opcode::Iconst3 => stack.push(Expr::Int(3)),
            Opcode::Iconst4 => stack.push(Expr::Int(4)),
            Opcode::Iconst5 => stack.push(Expr::Int(5)),
            Opcode::Bipush(v) => stack.push(Expr::Int(*v as i32)),
            Opcode::Sipush(v) => stack.push(Expr::Int(*v as i32)),
            Opcode::Iload(slot) => stack.push(local(*slot)),
            Opcode::Istore(slot) => {
                let e = pop(&mut stack)?;
                stmts.push(Stmt::Assign(*slot, e));
            }
            Opcode::Iinc(slot, delta) => {
                stmts.push(Stmt::Assign(
                    *slot,
                    Expr::Bin(
                        BinOp::Add,
                        Box::new(local(*slot)),
                        Box::new(Expr::Int(*delta as i32)),
                    ),
                ));
            }
            Opcode::Iadd | Opcode::Isub | Opcode::Imul | Opcode::Idiv | Opcode::Irem => {
                let b = pop(&mut stack)?;
                let a = pop(&mut stack)?;
                let op = match op {
                    Opcode::Iadd => BinOp::Add,
                    Opcode::Isub => BinOp::Sub,
                    Opcode::Imul => BinOp::Mul,
                    Opcode::Idiv => BinOp::Div,
                    Opcode::Irem => BinOp::Rem,
                    _ => unreachable!(),
                };
                stack.push(Expr::Bin(op, Box::new(a), Box::new(b)));
            }
            Opcode::Ineg => {
                let a = pop(&mut stack)?;
                stack.push(Expr::Neg(Box::new(a)));
            }
            Opcode::I2b | Opcode::I2c | Opcode::I2s => {}
            Opcode::Invokestatic(mref) => {
                let class = mref.class_name.to_string();
                let name = mref.name_and_type.name.to_string();
                let desc = mref.name_and_type.descriptor.to_string();
                if !class.ends_with("Trace") || name != "add" || desc != "(I)V" {
                    return Err(format!(
                        "method {}: unsupported call at {off}: {class}.{name}{desc}",
                        method.name
                    ));
                }
                let arg = pop(&mut stack)?;
                stmts.push(Stmt::Trace(arg));
            }
            Opcode::Ifeq(rel)
            | Opcode::Ifne(rel)
            | Opcode::Iflt(rel)
            | Opcode::Ifge(rel)
            | Opcode::Ifgt(rel)
            | Opcode::Ifle(rel) => {
                let a = pop(&mut stack)?;
                let op = match op {
                    Opcode::Ifeq(_) => CmpOp::Eq,
                    Opcode::Ifne(_) => CmpOp::Ne,
                    Opcode::Iflt(_) => CmpOp::Lt,
                    Opcode::Ifge(_) => CmpOp::Ge,
                    Opcode::Ifgt(_) => CmpOp::Gt,
                    Opcode::Ifle(_) => CmpOp::Le,
                    _ => unreachable!(),
                };
                let target = jump_target(*off, *rel, leader_block)?;
                let fall = next_off.ok_or_else(|| {
                    format!("method {}: branch at {off} has no fallthrough", method.name)
                })?;
                term = Some(Term::Branch {
                    cond: Cond::Cmp(op, a, Expr::Int(0)),
                    if_true: target,
                    if_false: leader_block[&fall],
                });
            }
            Opcode::IfIcmpeq(rel)
            | Opcode::IfIcmpne(rel)
            | Opcode::IfIcmplt(rel)
            | Opcode::IfIcmpge(rel)
            | Opcode::IfIcmpgt(rel)
            | Opcode::IfIcmple(rel) => {
                let b = pop(&mut stack)?;
                let a = pop(&mut stack)?;
                let op = match op {
                    Opcode::IfIcmpeq(_) => CmpOp::Eq,
                    Opcode::IfIcmpne(_) => CmpOp::Ne,
                    Opcode::IfIcmplt(_) => CmpOp::Lt,
                    Opcode::IfIcmpge(_) => CmpOp::Ge,
                    Opcode::IfIcmpgt(_) => CmpOp::Gt,
                    Opcode::IfIcmple(_) => CmpOp::Le,
                    _ => unreachable!(),
                };
                let target = jump_target(*off, *rel, leader_block)?;
                let fall = next_off.ok_or_else(|| {
                    format!("method {}: branch at {off} has no fallthrough", method.name)
                })?;
                term = Some(Term::Branch {
                    cond: Cond::Cmp(op, a, b),
                    if_true: target,
                    if_false: leader_block[&fall],
                });
            }
            Opcode::Goto(rel) => {
                let target = jump_target(*off, *rel, leader_block)?;
                term = Some(Term::Goto(target));
            }
            Opcode::Jsr(_) => {
                return Err(format!("method {}: jsr is unsupported", method.name));
            }
            Opcode::Tableswitch(table) => {
                let key = pop(&mut stack)?;
                let default = jump_target(*off, table.default, leader_block)?;
                let cases = table
                    .jumps
                    .iter()
                    .enumerate()
                    .map(|(i, rel)| {
                        Ok((
                            table.low + i as i32,
                            jump_target(*off, *rel, leader_block)?,
                        ))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                term = Some(Term::Switch {
                    key,
                    cases,
                    default,
                });
            }
            Opcode::Lookupswitch(table) => {
                let key = pop(&mut stack)?;
                let default = jump_target(*off, table.default, leader_block)?;
                let mut cases = table
                    .match_offsets
                    .iter()
                    .map(|(k, rel)| Ok((*k, jump_target(*off, *rel, leader_block)?)))
                    .collect::<Result<Vec<_>, String>>()?;
                cases.sort_by_key(|(k, _)| *k);
                term = Some(Term::Switch {
                    key,
                    cases,
                    default,
                });
            }
            Opcode::Return => term = Some(Term::Return),
            Opcode::Athrow => term = Some(Term::Throw),
            other => {
                return Err(format!(
                    "method {}: unsupported opcode at {off}: {other:?}",
                    method.name
                ))
            }
        }
    }

    if !stack.is_empty() {
        return Err(format!(
            "method {}: block ending at {} leaves {} value(s) on the stack; \
             the probe only handles empty-stack block boundaries",
            method.name,
            opcodes[end - 1].0,
            stack.len()
        ));
    }
    let term = match term {
        Some(t) => t,
        None => {
            let fall = next_off.ok_or_else(|| {
                format!(
                    "method {}: block ending at {} falls off the code",
                    method.name,
                    opcodes[end - 1].0
                )
            })?;
            Term::Goto(leader_block[&fall])
        }
    };
    Ok((stmts, term))
}

fn jump_target(
    op_off: usize,
    rel: JumpOffset,
    leader_block: &BTreeMap<usize, BlockId>,
) -> Result<BlockId, String> {
    let target = op_off as i64 + rel as i64;
    leader_block
        .get(&(target as usize))
        .copied()
        .ok_or_else(|| format!("jump at {op_off} to non-leader {target}"))
}

/// Render the lifted class into a Java source file body (package + class with
/// all fixture methods). `emit_method` is shared with the hand-CFG output.
pub fn emit_class(
    package: &str,
    simple_name: &str,
    methods: &[(Cfg, crate::structure::StructureOutput)],
) -> String {
    let mut out = String::new();
    if !package.is_empty() {
        out.push_str(&format!("package {package};\n\n"));
    }
    out.push_str(&format!("public final class {simple_name} {{\n"));
    for (cfg, so) in methods {
        crate::emit::emit_method(&mut out, cfg, so);
    }
    out.push_str("}\n");
    out
}
