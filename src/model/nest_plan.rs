//! `InnerClasses` / `EnclosingMethod` are read exactly once, here. Both the
//! `nest` stage and `emit::prepare` consume the derived plan.

use std::sync::Arc;

use crate::model::{ClassFile, ClassRef};

#[derive(Clone, Debug, Default)]
pub(crate) struct NestPlan {
    /// Host chain from the top-level class down to the input class. Empty for
    /// a top-level input.
    pub host_chain: Vec<ClassRef>,
    /// `InnerClasses.inner_name` for a member class, if present.
    pub inner_name: Option<Arc<str>>,
    /// True when the input class is anonymous or local (no self entry with an
    /// outer class, but an `EnclosingMethod` exists).
    pub local_or_anonymous: bool,
}

impl NestPlan {
    pub(crate) fn is_nested(&self) -> bool {
        !self.host_chain.is_empty()
    }

    pub(crate) fn is_member(&self) -> bool {
        self.is_nested() && !self.local_or_anonymous
    }
}

pub(crate) fn nest_plan(class: &ClassFile) -> NestPlan {
    let mut plan = NestPlan::default();
    let self_entry = class
        .inner_classes
        .iter()
        .find(|entry| entry.inner == class.this_class);
    match self_entry {
        Some(entry) => {
            plan.inner_name = entry.inner_name.clone();
            if let Some(outer) = &entry.outer {
                plan.host_chain = host_chain(class, outer);
            } else if class.enclosing.is_some() {
                plan.local_or_anonymous = true;
            }
        }
        None => {
            if class.enclosing.is_some() {
                plan.local_or_anonymous = true;
            }
        }
    }
    plan
}

fn host_chain(class: &ClassFile, outer: &ClassRef) -> Vec<ClassRef> {
    // Walk outward through the InnerClasses table. The table is a flat list;
    // for an input class it normally contains its whole host chain.
    let mut chain = vec![outer.clone()];
    let mut current = outer.clone();
    let mut guard = 0;
    while guard < 64 {
        guard += 1;
        let Some(entry) = class
            .inner_classes
            .iter()
            .find(|entry| entry.inner == current)
        else {
            break;
        };
        let Some(next) = &entry.outer else {
            break;
        };
        if chain.contains(next) {
            break;
        }
        chain.push(next.clone());
        current = next.clone();
    }
    chain.reverse();
    chain.push(class.this_class.clone());
    chain.pop();
    chain
}
