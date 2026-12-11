//! Nested-class indexing, host resolution and capture folding.
//!
//! This is the part the ticket is actually about: given real javac 8
//! classfiles, can the bodies of `Outer$1` / `Outer$1Local` move back into the
//! host method, with the synthetic capture fields/parameters folded away?
//!
//! The prototype deliberately keeps two things narrow:
//! - the host of a local/anonymous class must be a top-level class in the same
//!   input unit (the recursive nested-host case is reported, not inlined);
//! - the host method body is straight-line (the lifter in `main.rs`).
//!
//! Everything else is driven by the classfile metadata, not by names:
//! `InnerClasses` decides the kind, `EnclosingMethod` (or a scan for the first
//! `new`) decides the host, and the constructor prologue
//! `this.<final synthetic field> = <param>` plus the call-site arguments decide
//! the capture source.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use cafebabe::attributes::{AttributeData, LocalVariableEntry};
use cafebabe::descriptors::ReturnDescriptor;
use cafebabe::{
    parse_class, ClassAccessFlags, ClassFile, FieldAccessFlags, MethodAccessFlags, MethodInfo,
};

use crate::{lift, width_of_ty, ConstVal, Event, EventKind, Lifted, Op, ValId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NestKind {
    TopLevel,
    Member,
    Local,
    Anonymous,
}

#[derive(Debug)]
pub(crate) struct Meta {
    pub binary: String,
    pub package: String,
    pub simple: String,
    pub kind: NestKind,
    pub host: Option<String>,
    pub host_method: Option<(String, String)>,
    pub inner_name: Option<String>,
}

impl Meta {
    fn display(&self) -> String {
        match self.kind {
            NestKind::TopLevel | NestKind::Member => self.simple.clone(),
            NestKind::Local => self
                .inner_name
                .clone()
                .unwrap_or_else(|| self.simple.clone()),
            NestKind::Anonymous => format!("<anon of {}>", self.simple),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum CaptureText {
    /// `this$k`: the enclosing instance. `owner` is the source-visible class
    /// name (`AnonCapture`), rendered as `AnonCapture.this`.
    This { owner: String },
    /// `val$x`: an effectively-final host local (or parameter).
    Local { name: String },
}

#[derive(Clone, Debug)]
pub(crate) struct CaptureRef {
    pub field: String,
    pub text: CaptureText,
}

#[derive(Clone, Debug)]
pub(crate) struct LvtEntry {
    pub slot: u16,
    pub name: String,
    pub desc: String,
    pub start: u16,
    pub length: u16,
}

#[derive(Clone, Debug)]
pub(crate) struct ParamView {
    pub slot: u16,
    pub ty: String,
    pub name: String,
}

#[derive(Debug)]
pub(crate) struct FieldPlan {
    pub name: String,
    pub desc: String,
    pub access: FieldAccessFlags,
    pub constant: Option<ConstVal>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InsertAt {
    Start,
    AfterSuper,
    Bci(usize),
}

#[derive(Clone, Debug)]
pub(crate) struct LocalDecl {
    pub text: String,
    pub at: InsertAt,
}

#[derive(Debug)]
pub(crate) struct MethodPlan {
    pub key: String,
    pub name: String,
    pub access: MethodAccessFlags,
    pub is_static: bool,
    pub is_ctor: bool,
    pub is_clinit: bool,
    pub is_initializer: bool,
    pub params: Vec<ParamView>,
    pub ret: Option<String>,
    pub lvt: Vec<LvtEntry>,
    pub lifted: Lifted,
    pub display_ctor: Option<String>,
}

#[derive(Debug)]
pub(crate) enum Insertion {
    BeforeBci { method: String, bci: usize },
    AfterSuper { method: String },
    Start { method: String },
}

#[derive(Debug)]
pub(crate) struct AnonSite {
    pub method: String,
    pub value: ValId,
}

#[derive(Debug)]
pub(crate) enum NestedStatus {
    Inline { folded: usize, kept: usize },
    Unsupported(String),
}

#[derive(Debug)]
pub(crate) struct NestedPlan {
    pub binary: String,
    pub display: String,
    pub kind: NestKind,
    pub base: Option<String>,
    pub super_class: Option<String>,
    pub interfaces: Vec<String>,
    pub fields: Vec<FieldPlan>,
    pub methods: Vec<MethodPlan>,
    pub initializer: Option<MethodPlan>,
    pub captures: Vec<CaptureRef>,
    pub insertion: Option<Insertion>,
    pub anon_site: Option<AnonSite>,
    pub status: NestedStatus,
}

#[derive(Debug)]
pub(crate) struct ClassPlan {
    pub binary: String,
    pub package: String,
    pub display: String,
    pub access: ClassAccessFlags,
    pub super_class: Option<String>,
    pub interfaces: Vec<String>,
    pub fields: Vec<FieldPlan>,
    pub methods: Vec<MethodPlan>,
    pub clinit: Option<MethodPlan>,
    pub nested: Vec<NestedPlan>,
    pub skip: Option<String>,
}

pub(crate) struct Unit {
    pub classes: BTreeMap<String, &'static ClassFile<'static>>,
    pub metas: BTreeMap<String, Meta>,
    pub warnings: Vec<String>,
}

pub(crate) fn load_unit(dir: &Path) -> Result<Unit, String> {
    let mut paths = Vec::new();
    collect_class_files(dir, &mut paths)?;
    paths.sort();
    if paths.is_empty() {
        return Err(format!("no .class files under {}", dir.display()));
    }
    let mut classes = BTreeMap::new();
    let mut warnings = Vec::new();
    for path in paths {
        let bytes: &'static [u8] = Box::leak(
            fs::read(&path)
                .map_err(|e| format!("read {}: {e}", path.display()))?
                .into_boxed_slice(),
        );
        let class: ClassFile<'static> =
            parse_class(bytes).map_err(|e| format!("parse {}: {e}", path.display()))?;
        let class: &'static ClassFile<'static> = Box::leak(Box::new(class));
        let binary = class.this_class.to_string();
        if class.major_version != 52 {
            warnings.push(format!(
                "{binary}: major {} (expected 52, javac 8)",
                class.major_version
            ));
        }
        if classes.insert(binary.clone(), class).is_some() {
            return Err(format!("duplicate class {binary}"));
        }
    }
    let mut metas = BTreeMap::new();
    for (binary, class) in &classes {
        metas.insert(binary.clone(), meta_of(binary, class));
    }
    Ok(Unit {
        classes,
        metas,
        warnings,
    })
}

fn collect_class_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read dir {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("read dir {}: {e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            collect_class_files(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "class") {
            out.push(path);
        }
    }
    Ok(())
}

fn meta_of(binary: &str, class: &ClassFile) -> Meta {
    let (package, simple) = match binary.rsplit_once('/') {
        Some((p, s)) => (p.replace('/', "."), s.to_string()),
        None => (String::new(), binary.to_string()),
    };
    let mut self_entry: Option<(Option<String>, Option<String>)> = None;
    let mut enclosing: Option<(String, Option<(String, String)>)> = None;
    for attr in &class.attributes {
        match &attr.data {
            AttributeData::InnerClasses(entries) => {
                for entry in entries {
                    if &*entry.inner_class_info == binary {
                        self_entry = Some((
                            entry.outer_class_info.as_ref().map(|s| s.to_string()),
                            entry.inner_name.as_ref().map(|s| s.to_string()),
                        ));
                    }
                }
            }
            AttributeData::EnclosingMethod { class_name, method } => {
                enclosing = Some((
                    class_name.to_string(),
                    method
                        .as_ref()
                        .map(|m| (m.name.to_string(), m.descriptor.to_string())),
                ));
            }
            _ => {}
        }
    }
    let kind = match &self_entry {
        None => NestKind::TopLevel,
        Some((_, None)) => NestKind::Anonymous,
        Some((None, Some(_))) => NestKind::Local,
        Some((Some(_), Some(_))) => NestKind::Member,
    };
    let (host, host_method, inner_name) = match (&kind, enclosing) {
        (NestKind::Local | NestKind::Anonymous, Some((host, method))) => (
            Some(host),
            method,
            self_entry.as_ref().and_then(|e| e.1.clone()),
        ),
        (NestKind::Local | NestKind::Anonymous, None) => {
            (None, None, self_entry.as_ref().and_then(|e| e.1.clone()))
        }
        _ => (None, None, self_entry.as_ref().and_then(|e| e.1.clone())),
    };
    Meta {
        binary: binary.to_string(),
        package,
        simple,
        kind,
        host,
        host_method,
        inner_name,
    }
}

struct LiftedMethod {
    method: &'static MethodInfo<'static>,
    is_static: bool,
    lvt: Vec<LvtEntry>,
    params: Vec<ParamView>,
    lifted: Lifted,
}

impl LiftedMethod {
    fn key(&self) -> String {
        method_key(
            self.method.name.as_ref(),
            &self.method.descriptor.to_string(),
        )
    }

    fn plan(&self, display_ctor: Option<String>) -> MethodPlan {
        MethodPlan {
            key: self.key(),
            name: self.method.name.to_string(),
            access: self.method.access_flags,
            is_static: self.is_static,
            is_ctor: self.method.name == "<init>",
            is_clinit: self.method.name == "<clinit>",
            is_initializer: false,
            params: self.params.clone(),
            ret: return_type(self.method),
            lvt: self.lvt.clone(),
            lifted: clone_lifted(&self.lifted),
            display_ctor,
        }
    }
}

fn clone_lifted(l: &Lifted) -> Lifted {
    Lifted {
        values: l.values.clone(),
        events: l.events.clone(),
        warnings: l.warnings.clone(),
    }
}

fn method_key(name: &str, desc: &str) -> String {
    format!("{name}\u{0}{desc}")
}

fn return_type(method: &MethodInfo) -> Option<String> {
    match &method.descriptor.return_type {
        ReturnDescriptor::Void => None,
        ReturnDescriptor::Return(fd) => Some(fd.to_string()),
    }
}

fn lvt_of(method: &MethodInfo) -> Vec<LvtEntry> {
    method
        .attributes
        .iter()
        .find_map(|a| match &a.data {
            AttributeData::Code(code) => code.attributes.iter().find_map(|ca| match &ca.data {
                AttributeData::LocalVariableTable(entries) => Some(entries),
                _ => None,
            }),
            _ => None,
        })
        .map(|entries: &Vec<LocalVariableEntry>| {
            entries
                .iter()
                .map(|e| LvtEntry {
                    slot: e.index,
                    name: e.name.to_string(),
                    desc: e.descriptor.to_string(),
                    start: e.start_pc,
                    length: e.length,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn params_of(method: &MethodInfo, lvt: &[LvtEntry]) -> Vec<ParamView> {
    let mut slot = if method.access_flags.contains(MethodAccessFlags::STATIC) {
        0
    } else {
        1
    };
    let mut out = Vec::new();
    for param in &method.descriptor.parameters {
        let ty = param.to_string();
        let name = lvt
            .iter()
            .find(|e| e.slot == slot && e.start == 0)
            .map(|e| e.name.clone())
            .unwrap_or_else(|| format!("arg{slot}"));
        out.push(ParamView {
            slot,
            ty: ty.clone(),
            name,
        });
        slot += width_of_ty(&ty) as u16;
    }
    out
}

fn code_of<'a>(method: &'a MethodInfo<'a>) -> Option<&'a cafebabe::attributes::CodeData<'a>> {
    method.attributes.iter().find_map(|a| match &a.data {
        AttributeData::Code(code) => Some(code),
        _ => None,
    })
}

fn lift_methods(
    class: &'static ClassFile<'static>,
    binary: &str,
) -> Result<Vec<LiftedMethod>, String> {
    let mut out = Vec::new();
    for method in &class.methods {
        if method.access_flags.contains(MethodAccessFlags::ABSTRACT)
            || method.access_flags.contains(MethodAccessFlags::NATIVE)
        {
            continue;
        }
        let Some(code) = code_of(method) else {
            continue;
        };
        if !code.exception_table.is_empty() {
            return Err(format!(
                "{binary}.{}{}: exception table (out of prototype scope)",
                method.name, method.descriptor
            ));
        }
        let lvt = lvt_of(method);
        let params = params_of(method, &lvt);
        let lifted = lift(method, code, binary)
            .map_err(|e| format!("{binary}.{}{}: {e}", method.name, method.descriptor))?;
        out.push(LiftedMethod {
            method,
            is_static: method.access_flags.contains(MethodAccessFlags::STATIC),
            lvt,
            params,
            lifted,
        });
    }
    Ok(out)
}

fn mentions(values: &[crate::Value], id: ValId, target: &str) -> bool {
    let value = &values[id];
    match &value.op {
        Op::New { owner, .. } if owner == target => true,
        Op::Invoke { owner, .. } if owner == target => true,
        Op::FieldGet { owner, .. } if owner == target => true,
        Op::Cast(ty) | Op::InstanceOf(ty) => crate::base_desc(ty) == format!("L{target};"),
        _ => value.args.iter().any(|a| mentions(values, *a, target)),
    }
}

fn event_mentions(lifted: &Lifted, event: &Event, target: &str) -> bool {
    let check = |id: &ValId| mentions(&lifted.values, *id, target);
    match &event.kind {
        EventKind::StoreLocal { value, .. } => check(value),
        EventKind::PutStatic { value, .. } => check(value),
        EventKind::PutField {
            target: t, value, ..
        } => check(t) || check(value),
        EventKind::ArrayStore {
            array,
            index,
            value,
            ..
        } => check(array) || check(index) || check(value),
        EventKind::Call { value } => check(value),
        EventKind::CtorChain { args, .. } => args.iter().any(check),
        EventKind::Return(value) => value.as_ref().is_some_and(check),
    }
}

fn method_mentions(method: &LiftedMethod, target: &str) -> bool {
    method
        .lifted
        .events
        .iter()
        .any(|e| event_mentions(&method.lifted, e, target))
}

fn param_index_of_slot(params: &[String], is_static: bool, target_slot: u16) -> Option<usize> {
    let mut slot = if is_static { 0 } else { 1 };
    for (index, param) in params.iter().enumerate() {
        if slot == target_slot {
            return Some(index);
        }
        slot += width_of_ty(param) as u16;
    }
    None
}

fn is_this(values: &[crate::Value], id: ValId) -> bool {
    matches!(values[id].op, Op::LocalGet { slot: 0, .. })
}

fn value_uses(lifted: &Lifted, target: ValId) -> usize {
    let mut uses = 0;
    for value in &lifted.values {
        uses += value.args.iter().filter(|a| **a == target).count();
    }
    for event in &lifted.events {
        let check = |id: &ValId| usize::from(*id == target);
        uses += match &event.kind {
            EventKind::StoreLocal { value, .. } => check(value),
            EventKind::PutStatic { value, .. } => check(value),
            EventKind::PutField {
                target: t, value, ..
            } => check(t) + check(value),
            EventKind::ArrayStore {
                array,
                index,
                value,
                ..
            } => check(array) + check(index) + check(value),
            EventKind::Call { value } => check(value),
            EventKind::CtorChain { args, .. } => args.iter().map(check).sum(),
            EventKind::Return(value) => value.as_ref().map_or(0, check),
        };
    }
    uses
}

fn lvt_name(lvt: &[LvtEntry], slot: u16) -> Option<String> {
    lvt.iter()
        .find(|e| e.slot == slot && e.start == 0)
        .or_else(|| lvt.iter().find(|e| e.slot == slot))
        .map(|e| e.name.clone())
}

fn rewrite_capture_reads(lifted: &mut Lifted, fields: &[(String, usize)]) -> Result<usize, String> {
    let mut hits = Vec::new();
    for (id, value) in lifted.values.iter().enumerate() {
        if let Op::FieldGet {
            is_static: false,
            name,
            ..
        } = &value.op
        {
            if let Some((_, capture)) = fields.iter().find(|(f, _)| f == name) {
                let Some(base) = value.args.first() else {
                    continue;
                };
                if is_this(&lifted.values, *base) {
                    hits.push((id, *capture));
                }
            }
        }
    }
    for (id, capture) in &hits {
        lifted.values[*id].op = Op::Capture(*capture);
        lifted.values[*id].args.clear();
    }
    Ok(hits.len())
}

/// A kept capture is still assigned from the constructor prologue, but the
/// bytecode assignment sits before `super(...)`; source must put it after.
fn move_kept_capture_assignments(lifted: &mut Lifted, fields: &[String]) {
    if fields.is_empty() {
        return;
    }
    let events = std::mem::take(&mut lifted.events);
    let mut moved = Vec::new();
    let mut out = Vec::new();
    let mut seen_chain = false;
    for event in events {
        let is_kept = matches!(
            &event.kind,
            EventKind::PutField { target, name, .. }
                if is_this(&lifted.values, *target) && fields.iter().any(|f| f == name)
        );
        if is_kept && !seen_chain {
            moved.push(event);
        } else {
            if matches!(event.kind, EventKind::CtorChain { .. }) {
                seen_chain = true;
            }
            out.push(event);
        }
    }
    if moved.is_empty() {
        lifted.events = out;
        return;
    }
    let chain = out
        .iter()
        .position(|e| matches!(e.kind, EventKind::CtorChain { .. }))
        .unwrap_or(out.len().saturating_sub(1));
    let tail = out.split_off((chain + 1).min(out.len()));
    out.extend(moved);
    out.extend(tail);
    lifted.events = out;
}

fn remove_capture_prologue(lifted: &mut Lifted, fields: &[String]) {
    let mut remove = Vec::new();
    for (index, event) in lifted.events.iter().enumerate() {
        if let EventKind::PutField {
            target,
            name,
            value,
            ..
        } = &event.kind
        {
            if is_this(&lifted.values, *target)
                && fields.iter().any(|f| f == name)
                && matches!(lifted.values[*value].op, Op::LocalGet { .. })
            {
                remove.push(index);
            }
        }
    }
    for index in remove.into_iter().rev() {
        lifted.events.remove(index);
    }
}

fn capture_source(
    host_method: &LiftedMethod,
    value: ValId,
    host_simple: &str,
) -> Result<CaptureText, String> {
    let v = &host_method.lifted.values[value];
    match v.op {
        Op::LocalGet { slot: 0, .. } if !host_method.is_static => Ok(CaptureText::This {
            owner: host_simple.to_string(),
        }),
        Op::LocalGet { slot, .. } => {
            let name = lvt_name(&host_method.lvt, slot)
                .or_else(|| {
                    host_method
                        .params
                        .iter()
                        .find(|p| p.slot == slot)
                        .map(|p| p.name.clone())
                })
                .unwrap_or_else(|| format!("v{slot}"));
            let stores = host_method
                .lifted
                .events
                .iter()
                .filter(|e| matches!(&e.kind, EventKind::StoreLocal { slot: s, .. } if *s == slot))
                .count();
            if stores > 1 {
                return Err(format!("host local {name} is reassigned"));
            }
            Ok(CaptureText::Local { name })
        }
        _ => Err("capture argument is not a local or this".to_string()),
    }
}

pub(crate) fn plan_unit(unit: &Unit) -> Vec<ClassPlan> {
    let mut plans = Vec::new();
    for (binary, meta) in &unit.metas {
        if meta.kind != NestKind::TopLevel {
            continue;
        }
        let children: Vec<&Meta> = unit
            .metas
            .values()
            .filter(|m| m.host.as_deref() == Some(binary.as_str()))
            .collect();
        if children.is_empty() {
            continue;
        }
        let class = unit.classes[binary];
        plans.push(plan_top_level(unit, binary, class, &children));
    }
    plans
}

fn plan_top_level(
    unit: &Unit,
    binary: &str,
    class: &'static ClassFile<'static>,
    children: &[&Meta],
) -> ClassPlan {
    let meta = &unit.metas[binary];

    // Report out-of-scope hosts before lifting; their bodies may contain
    // invokedynamic (lambda) that the straight-line prototype cannot lift.
    if class.access_flags.contains(ClassAccessFlags::ENUM) {
        return skipped_plan(
            binary,
            meta,
            children,
            "EnumConstantHostUnsupported: enum host is out of prototype scope".to_string(),
        );
    }
    if let Some(child) = children.iter().find(|c| {
        c.host_method
            .as_ref()
            .is_some_and(|(name, _)| name.starts_with("lambda$"))
    }) {
        return skipped_plan(
            binary,
            meta,
            children,
            format!(
                "LocalClassInLambda: {} is hosted by a lambda body",
                child.binary
            ),
        );
    }

    let mut methods = match lift_methods(class, binary) {
        Ok(m) => m,
        Err(reason) => {
            return skipped_plan(
                binary,
                meta,
                children,
                format!("host lift failed: {reason}"),
            );
        }
    };

    let mut nested = Vec::new();
    for child in children {
        match plan_nested(unit, child, meta, &mut methods) {
            Ok(plan) => nested.push(plan),
            Err(reason) => nested.push(NestedPlan {
                binary: child.binary.clone(),
                display: child.display(),
                kind: child.kind,
                base: None,
                super_class: None,
                interfaces: Vec::new(),
                fields: Vec::new(),
                methods: Vec::new(),
                initializer: None,
                captures: Vec::new(),
                insertion: None,
                anon_site: None,
                status: NestedStatus::Unsupported(reason),
            }),
        }
    }

    let skip = if nested
        .iter()
        .any(|n| matches!(n.status, NestedStatus::Unsupported(_)))
    {
        Some("at least one nested class is not inlinable".to_string())
    } else {
        None
    };

    let mut out_methods = Vec::new();
    let mut clinit = None;
    for m in methods {
        let is_clinit = m.method.name == "<clinit>";
        let mut plan = m.plan(if m.method.name == "<init>" {
            Some(meta.simple.clone())
        } else {
            None
        });
        if is_clinit {
            plan.lifted
                .events
                .retain(|e| !matches!(e.kind, EventKind::Return(_)));
            clinit = Some(plan);
        } else {
            out_methods.push(plan);
        }
    }

    ClassPlan {
        binary: binary.to_string(),
        package: meta.package.clone(),
        display: meta.simple.clone(),
        access: class.access_flags,
        super_class: class.super_class.as_ref().map(|s| s.to_string()),
        interfaces: class.interfaces.iter().map(|s| s.to_string()).collect(),
        fields: field_plans(class, false),
        methods: out_methods,
        clinit,
        nested,
        skip,
    }
}

fn skipped_plan(binary: &str, meta: &Meta, children: &[&Meta], reason: String) -> ClassPlan {
    ClassPlan {
        binary: binary.to_string(),
        package: meta.package.clone(),
        display: meta.simple.clone(),
        access: ClassAccessFlags::empty(),
        super_class: None,
        interfaces: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        clinit: None,
        nested: children
            .iter()
            .map(|child| NestedPlan {
                binary: child.binary.clone(),
                display: child.display(),
                kind: child.kind,
                base: None,
                super_class: None,
                interfaces: Vec::new(),
                fields: Vec::new(),
                methods: Vec::new(),
                initializer: None,
                captures: Vec::new(),
                insertion: None,
                anon_site: None,
                status: NestedStatus::Unsupported(reason.clone()),
            })
            .collect(),
        skip: Some(reason),
    }
}

fn field_plans(class: &ClassFile, keep_synthetic: bool) -> Vec<FieldPlan> {
    class
        .fields
        .iter()
        .filter(|f| keep_synthetic || !f.access_flags.contains(FieldAccessFlags::SYNTHETIC))
        .map(|f| FieldPlan {
            name: f.name.to_string(),
            desc: f.descriptor.to_string(),
            access: f.access_flags,
            constant: f.attributes.iter().find_map(|a| match &a.data {
                AttributeData::ConstantValue(lit) => crate::const_from_loadable(
                    &cafebabe::constant_pool::Loadable::LiteralConstant(lit.clone()),
                )
                .ok(),
                _ => None,
            }),
        })
        .collect()
}

fn plan_nested(
    unit: &Unit,
    meta: &Meta,
    host: &Meta,
    host_methods: &mut Vec<LiftedMethod>,
) -> Result<NestedPlan, String> {
    if meta.kind == NestKind::Member {
        return Err("member class (out of prototype scope)".to_string());
    }
    if meta.kind == NestKind::TopLevel {
        return Err("not a nested class".to_string());
    }
    let class = unit.classes[&meta.binary];
    if class.access_flags.contains(ClassAccessFlags::ENUM) {
        return Err("enum nested class".to_string());
    }
    if meta.kind == NestKind::Anonymous && meta.host_method.is_none() {
        let host_meta = meta.host.as_deref().and_then(|h| unit.metas.get(h));
        if host_meta.is_some_and(|h| {
            unit.classes[&h.binary]
                .access_flags
                .contains(ClassAccessFlags::ENUM)
        }) {
            return Err("EnumConstantHostUnsupported".to_string());
        }
    }
    if meta
        .host
        .as_deref()
        .and_then(|h| unit.metas.get(h))
        .is_some_and(|h| h.kind != NestKind::TopLevel)
    {
        return Err("nested host (host is itself a local/anonymous class)".to_string());
    }
    // A class that itself hosts local/anonymous classes needs the recursive
    // case; the prototype reports it instead of leaving dangling references.
    if unit
        .metas
        .values()
        .any(|m| m.host.as_deref() == Some(meta.binary.as_str()))
    {
        return Err("nested host: this class hosts its own local/anonymous class".to_string());
    }
    let mut child_methods = lift_methods(class, &meta.binary)?;

    // 1. Resolve the host method: EnclosingMethod first, then the method whose
    //    body mentions the child type.
    let Some(host_index) = resolve_host_method(meta, host_methods, &meta.binary) else {
        return Err("LocalClassUnhosted: no host method in the input unit".to_string());
    };
    if host_methods[host_index].method.name.starts_with("lambda$") {
        return Err("LocalClassInLambda: lambda body hosts are out of v0.2 scope".to_string());
    }

    // 2. Analyse every constructor's prologue. All data is owned so the child
    //    method bodies can be rewritten afterwards.
    struct CtorAnalysis {
        index: usize,
        desc: String,
        params: Vec<String>,
        is_super: bool,
        super_args: Vec<ValId>,
        super_params: Vec<String>,
        prologue: Vec<(String, u16)>,
    }
    let ctor_indices: Vec<usize> = child_methods
        .iter()
        .enumerate()
        .filter(|(_, m)| m.method.name == "<init>")
        .map(|(i, _)| i)
        .collect();
    if ctor_indices.is_empty() {
        return Err("nested class has no constructor".to_string());
    }
    let mut ctors: Vec<CtorAnalysis> = Vec::new();
    for index in ctor_indices {
        let ctor = &child_methods[index];
        let Some(chain) = ctor
            .lifted
            .events
            .iter()
            .position(|e| matches!(e.kind, EventKind::CtorChain { .. }))
        else {
            return Err("constructor has no super/this call".to_string());
        };
        let (is_super, super_args, super_params) = match &ctor.lifted.events[chain].kind {
            EventKind::CtorChain {
                is_super,
                args,
                params,
            } => (*is_super, args.clone(), params.clone()),
            _ => unreachable!(),
        };
        let mut prologue = Vec::new();
        for event in &ctor.lifted.events[..chain] {
            let EventKind::PutField {
                target,
                name,
                value,
                ..
            } = &event.kind
            else {
                continue;
            };
            if !is_this(&ctor.lifted.values, *target) {
                continue;
            }
            let Some(field) = class.fields.iter().find(|f| f.name == *name) else {
                continue;
            };
            if !field.access_flags.contains(FieldAccessFlags::FINAL)
                || !field.access_flags.contains(FieldAccessFlags::SYNTHETIC)
            {
                continue;
            }
            let Op::LocalGet { slot, .. } = ctor.lifted.values[*value].op else {
                continue;
            };
            if value_uses(&ctor.lifted, *value) != 1 {
                return Err(format!("capture {name} is used more than once in <init>"));
            }
            prologue.push((name.to_string(), slot));
        }
        ctors.push(CtorAnalysis {
            index,
            desc: ctor.method.descriptor.to_string(),
            params: ctor
                .method
                .descriptor
                .parameters
                .iter()
                .map(|p| p.to_string())
                .collect(),
            is_super,
            super_args,
            super_params,
            prologue,
        });
    }
    let delegating = ctors.iter().any(|c| !c.is_super);
    let mut bindings: Vec<Binding> = Vec::new();
    for ctor in &ctors {
        for (field, slot) in &ctor.prologue {
            bindings.push(Binding {
                ctor: ctor.desc.clone(),
                field: field.clone(),
                param_slot: *slot,
            });
        }
    }
    if delegating && !bindings.is_empty() {
        return Err("CaptureViaThisDelegation: capture forwarded through this(...)".to_string());
    }
    let mut seen_fields = Vec::new();
    for binding in &bindings {
        if seen_fields.contains(&binding.field) {
            return Err(format!(
                "capture {} is bound by more than one constructor (out of scope)",
                binding.field
            ));
        }
        seen_fields.push(binding.field.clone());
    }

    // 3. Call sites. A local class name is only in scope in its host method, so
    //    every `new` must be there.
    let mut sites: Vec<Site> = Vec::new();
    for (mi, host_method) in host_methods.iter().enumerate() {
        for (vi, value) in host_method.lifted.values.iter().enumerate() {
            if let Op::New {
                owner,
                init: Some(_),
                params,
            } = &value.op
            {
                if owner == &meta.binary {
                    sites.push(Site {
                        method: mi,
                        value: vi,
                        ctor: format!(
                            "({})V",
                            params
                                .iter()
                                .map(|p| p.as_str())
                                .collect::<Vec<_>>()
                                .join("")
                        ),
                        args: value.args.clone(),
                    });
                }
            }
        }
    }
    if sites.is_empty() && meta.kind == NestKind::Anonymous {
        return Err("anonymous class has no instantiation site".to_string());
    }
    if sites.iter().any(|s| s.method != host_index) {
        return Err("call site outside the resolved host method".to_string());
    }

    // 4. Fold or keep each capture field.
    let mut captures: Vec<CaptureRef> = Vec::new();
    let mut folded_fields: Vec<String> = Vec::new();
    let mut kept_fields: Vec<String> = Vec::new();
    let mut removed_slots: Vec<u16> = Vec::new();
    for binding in &bindings {
        let ctor = ctors
            .iter()
            .find(|c| c.desc == binding.ctor)
            .ok_or_else(|| "binding for unknown constructor".to_string())?;
        let param_index = param_index_of_slot(&ctor.params, false, binding.param_slot)
            .ok_or_else(|| "capture parameter slot not in descriptor".to_string())?;
        let mut sources = Vec::new();
        for site in &sites {
            if site.ctor != binding.ctor {
                return Err("multiple constructors are out of prototype scope".to_string());
            }
            let arg = *site
                .args
                .get(param_index)
                .ok_or_else(|| "call site has fewer arguments than the constructor".to_string())?;
            sources.push(capture_source(
                &host_methods[site.method],
                arg,
                &host.simple,
            )?);
        }
        if sources.is_empty() {
            // Never instantiated: keep the synthetic field/parameter. The
            // class body is still emitted as-is.
            kept_fields.push(binding.field.clone());
            continue;
        }
        let first = &sources[0];
        let same = sources.iter().all(|s| match (s, first) {
            (CaptureText::This { owner: a }, CaptureText::This { owner: b }) => a == b,
            (CaptureText::Local { name: a }, CaptureText::Local { name: b }) => a == b,
            _ => false,
        });
        if !same {
            kept_fields.push(binding.field.clone());
            continue;
        }
        captures.push(CaptureRef {
            field: binding.field.clone(),
            text: first.clone(),
        });
        folded_fields.push(binding.field.clone());
        removed_slots.push(binding.param_slot);
    }

    let is_anon = meta.kind == NestKind::Anonymous;
    if is_anon && ctors.len() > 1 {
        return Err(
            "anonymous class has multiple constructors (javac cannot produce this)".to_string(),
        );
    }
    if is_anon && sites.len() > 1 {
        return Err(
            "anonymous class has multiple instantiation sites (javac cannot produce this)"
                .to_string(),
        );
    }
    if is_anon && !kept_fields.is_empty() {
        return Err("anonymous capture cannot be kept as a field/parameter".to_string());
    }
    if !is_anon {
        for site in &sites {
            let ctor = ctors
                .iter()
                .find(|c| c.desc == site.ctor)
                .ok_or_else(|| "site for unknown constructor".to_string())?;
            let removed_indices: Vec<usize> = bindings
                .iter()
                .filter(|b| b.ctor == site.ctor && folded_fields.contains(&b.field))
                .filter_map(|b| param_index_of_slot(&ctor.params, false, b.param_slot))
                .collect();
            if removed_indices.is_empty() {
                continue;
            }
            let kept_params: Vec<String> = ctor
                .params
                .iter()
                .enumerate()
                .filter(|(i, _)| !removed_indices.contains(i))
                .map(|(_, p)| p.clone())
                .collect();
            let kept_args: Vec<ValId> = site
                .args
                .iter()
                .enumerate()
                .filter(|(i, _)| !removed_indices.contains(i))
                .map(|(_, a)| *a)
                .collect();
            let value = &mut host_methods[site.method].lifted.values[site.value];
            value.op = Op::New {
                owner: meta.binary.clone(),
                init: Some(kept_args.clone()),
                params: kept_params,
            };
            value.args = kept_args;
        }
    }

    // 5. Rewrite the child's own bodies. Capture reads become `Capture`; the
    //    prologue assignments disappear. For anonymous classes the
    //    constructor is not emitted, so its parameter list is left alone here.
    let rewrite: Vec<(String, usize)> = captures
        .iter()
        .enumerate()
        .map(|(i, c)| (c.field.clone(), i))
        .collect();
    for m in child_methods.iter_mut() {
        if m.method.name == "<init>" {
            remove_capture_prologue(&mut m.lifted, &folded_fields);
            move_kept_capture_assignments(&mut m.lifted, &kept_fields);
        }
        rewrite_capture_reads(&mut m.lifted, &rewrite)
            .map_err(|e| format!("rewrite {}.{}: {e}", meta.binary, m.method.name))?;
        if m.lifted.values.iter().any(|v| {
            matches!(&v.op, Op::Invoke { owner, name, .. }
                if owner == &host.binary && name.starts_with("access$"))
        }) {
            return Err(
                "NeedsAccessor: class body calls a synthetic access$ method (#48)".to_string(),
            );
        }
    }

    let has_static = class.fields.iter().any(|f| {
        f.access_flags.contains(FieldAccessFlags::STATIC)
            && !(f.access_flags.contains(FieldAccessFlags::FINAL)
                && f.attributes
                    .iter()
                    .any(|a| matches!(a.data, AttributeData::ConstantValue(_))))
    }) || class
        .methods
        .iter()
        .any(|m| m.access_flags.contains(MethodAccessFlags::STATIC) && m.name != "<clinit>")
        || class.methods.iter().any(|m| m.name == "<clinit>");
    if has_static {
        return Err("static member in local/anonymous class (illegal in Java 8)".to_string());
    }

    // 6. Build the plan.
    let base = if is_anon {
        Some(anonymous_base(class)?)
    } else {
        None
    };
    let mut methods: Vec<MethodPlan> = Vec::new();
    let mut initializer = None;
    if is_anon {
        let ctor = &ctors[0];
        let ctor_method = &child_methods[ctor.index];
        let chain = ctor_method
            .lifted
            .events
            .iter()
            .position(|e| matches!(e.kind, EventKind::CtorChain { .. }))
            .ok_or_else(|| "anonymous constructor lost its super call".to_string())?;
        let site = &sites[0];
        let host_method = &host_methods[site.method];
        let mut base_args = Vec::new();
        let mut base_params = Vec::new();
        for (i, arg) in ctor.super_args.iter().enumerate() {
            let Op::LocalGet { slot, .. } = ctor_method.lifted.values[*arg].op else {
                return Err("super argument is not a direct constructor parameter".to_string());
            };
            let param_index = param_index_of_slot(&ctor.params, false, slot)
                .ok_or_else(|| "super argument slot not in constructor descriptor".to_string())?;
            let call_arg = *site
                .args
                .get(param_index)
                .ok_or_else(|| "call site missing a super argument".to_string())?;
            let is_implicit_outer = i == 0
                && base
                    .as_deref()
                    .and_then(|b| unit.metas.get(b))
                    .is_some_and(|b| {
                        b.kind == NestKind::Member && b.host.as_deref() == Some(&host.binary)
                    })
                && matches!(
                    host_method.lifted.values[call_arg].op,
                    Op::LocalGet { slot: 0, .. }
                );
            if is_implicit_outer {
                continue;
            }
            base_args.push(call_arg);
            base_params.push(ctor.super_params[i].clone());
        }
        let base = base.clone().unwrap();
        let value = &mut host_methods[site.method].lifted.values[site.value];
        value.op = Op::New {
            owner: base.clone(),
            init: Some(base_args.clone()),
            params: base_params,
        };
        value.args = base_args;
        value.ty = format!("L{base};");
        let mut init_lifted = clone_lifted(&ctor_method.lifted);
        init_lifted.events = init_lifted.events[chain + 1..]
            .iter()
            .filter(|e| !matches!(e.kind, EventKind::Return(_)))
            .cloned()
            .collect();
        initializer = Some(MethodPlan {
            key: method_key("<init>", &ctor.desc),
            name: "<init>".to_string(),
            access: ctor_method.method.access_flags,
            is_static: false,
            is_ctor: true,
            is_clinit: false,
            is_initializer: true,
            params: Vec::new(),
            ret: None,
            lvt: ctor_method.lvt.clone(),
            lifted: init_lifted,
            display_ctor: None,
        });
    }

    for m in &child_methods {
        if m.method.name == "<init>" {
            if is_anon {
                continue;
            }
            let mut plan = m.plan(Some(meta.display()));
            plan.params = filter_params(&m.method, &m.lvt, &removed_slots)?;
            if !removed_slots.is_empty() {
                ensure_no_removed_slots(&plan.lifted, &removed_slots)?;
            }
            methods.push(plan);
        } else if !m.method.access_flags.contains(MethodAccessFlags::SYNTHETIC) {
            methods.push(m.plan(None));
        }
    }

    let fields = field_plans(class, true)
        .into_iter()
        .filter(|f| !folded_fields.contains(&f.name))
        .collect();

    let insertion = if is_anon {
        None
    } else {
        Some(insertion_for(host_methods, host_index, &meta.binary))
    };
    let anon_site = if is_anon {
        Some(AnonSite {
            method: host_methods[sites[0].method].key(),
            value: sites[0].value,
        })
    } else {
        None
    };

    Ok(NestedPlan {
        binary: meta.binary.clone(),
        display: meta.display(),
        kind: meta.kind,
        base,
        super_class: class.super_class.as_ref().map(|s| s.to_string()),
        interfaces: class.interfaces.iter().map(|s| s.to_string()).collect(),
        fields,
        methods,
        initializer,
        captures,
        insertion,
        anon_site,
        status: NestedStatus::Inline {
            folded: folded_fields.len(),
            kept: kept_fields.len(),
        },
    })
}

fn filter_params(
    method: &MethodInfo,
    lvt: &[LvtEntry],
    removed_slots: &[u16],
) -> Result<Vec<ParamView>, String> {
    Ok(params_of(method, lvt)
        .into_iter()
        .filter(|p| !removed_slots.contains(&p.slot))
        .collect())
}

fn ensure_no_removed_slots(lifted: &Lifted, removed: &[u16]) -> Result<(), String> {
    for (id, value) in lifted.values.iter().enumerate() {
        if let Op::LocalGet { slot, .. } = value.op {
            if removed.contains(&slot) && value_uses(lifted, id) > 0 {
                return Err(format!(
                    "capture parameter slot {slot} is still referenced after folding"
                ));
            }
        }
    }
    Ok(())
}

fn insertion_for(host_methods: &[LiftedMethod], method_index: usize, target: &str) -> Insertion {
    let method = &host_methods[method_index];
    let key = method.key();
    if let Some(bci) = method
        .lifted
        .events
        .iter()
        .find(|e| event_mentions(&method.lifted, e, target))
        .map(|e| e.bci)
    {
        Insertion::BeforeBci { method: key, bci }
    } else if method.method.name == "<init>" {
        Insertion::AfterSuper { method: key }
    } else {
        Insertion::Start { method: key }
    }
}

fn anonymous_base(class: &ClassFile) -> Result<String, String> {
    let super_class = class.super_class.as_ref().map(|s| s.to_string());
    match (super_class.as_deref(), class.interfaces.len()) {
        (Some("java/lang/Object"), 1) => Ok(class.interfaces[0].to_string()),
        (Some(super_name), 0) => Ok(super_name.to_string()),
        _ => Err("ambiguous anonymous base (super + interfaces)".to_string()),
    }
}

fn resolve_host_method(meta: &Meta, host_methods: &[LiftedMethod], target: &str) -> Option<usize> {
    if let Some((name, desc)) = &meta.host_method {
        if let Some(index) = host_methods.iter().position(|m| {
            m.method.name.as_ref() == name && m.method.descriptor.to_string() == *desc
        }) {
            return Some(index);
        }
    }
    let candidates: Vec<usize> = host_methods
        .iter()
        .enumerate()
        .filter(|(_, m)| method_mentions(m, target))
        .map(|(i, _)| i)
        .collect();
    if candidates.len() == 1 {
        return Some(candidates[0]);
    }
    None
}

struct Binding {
    ctor: String,
    field: String,
    param_slot: u16,
}

struct Site {
    method: usize,
    value: ValId,
    ctor: String,
    args: Vec<ValId>,
}
