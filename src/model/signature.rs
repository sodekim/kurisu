//! Raw generic signatures. v0.1 stores the JVMS 4.7.9.1 string and only uses
//! it for declaration printing; the type solver never sees it. Parsing and
//! rendering land with the type/sugar milestone.

use std::sync::Arc;

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct SignatureRef(pub Arc<str>);

impl SignatureRef {
    pub(crate) fn new(raw: impl Into<Arc<str>>) -> Self {
        Self(raw.into())
    }
}
