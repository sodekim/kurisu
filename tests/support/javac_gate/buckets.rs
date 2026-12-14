//! The error families and the regime (spec §9.4, ADR 0032 §5–§6).
//!
//! Everything here is a pure function of the `compiler.err.*` key, because the
//! message text is not stable across patches and the buckets are a ratchet:
//! the key is the only thing safe to compare between two runs.
//!
//! Two readings have to be kept apart:
//!
//! - **The bucket of a diagnostic** is its key's family (§5's table).
//! - **The bucket of a file** is the family of its earliest blocking
//!   diagnostic, `syntax > symbol > semantic > other`: a parse error hides
//!   everything, an `ENTER` error hides `ATTR`/`FLOW` errors. Reading a file
//!   as "semantic" when its first problem is syntax would point the fix at the
//!   wrong layer.

use std::collections::BTreeMap;

use super::{Bucket, Buckets, Stage};

const PREFIX: &str = "compiler.err.";

/// `PARSE`/`ENTER` diagnostics (ADR 0032 §5).
const SYNTAX_RULES: &[&str] = &[
    "expected",
    "expected2",
    "expected3",
    "expected4",
    "illegal.start.of.expr",
    "illegal.start.of.type",
    "illegal.start.of.stmt",
    "not.stmt",
    "premature.eof",
    "dot.class.expected",
    "illegal.char",
    "unclosed.",
    "orphaned.",
    "else.without.if",
    "catch.without.try",
    "finally.without.try",
    "variable.not.allowed",
];

/// Missing dependencies and cascade (`ENTER`), not a defect of the output.
const SYMBOL_RULES: &[&str] = &[
    "cant.resolve*",
    "doesnt.exist",
    "cant.access",
    "package.clashes.",
];

/// `ATTR`/`FLOW` diagnostics.
const SEMANTIC_RULES: &[&str] = &[
    "prob.found.req",
    "cant.apply.symbol",
    "missing.ret.stmt",
    "unreachable.stmt",
    "non-static.",
    "already.defined",
    "cant.assign.",
    "incompatible.",
];

/// The two codes that mean javac reached `FLOW` (§6).
const FLOW_CODES: &[&str] = &[
    "compiler.err.missing.ret.stmt",
    "compiler.err.unreachable.stmt",
];

/// The family of one `compiler.err.*` key. An unknown key is `other`, never a
/// failure: javac adds and removes keys across patch releases, and the `other`
/// bucket surfaces an unknown family as a visible count instead (ADR 0032 §5).
pub fn classify(code: &str) -> Bucket {
    let Some(key) = code.strip_prefix(PREFIX) else {
        return Bucket::Other;
    };
    if matches_any(key, SYNTAX_RULES) {
        Bucket::Syntax
    } else if matches_any(key, SYMBOL_RULES) {
        Bucket::Symbol
    } else if matches_any(key, SEMANTIC_RULES) {
        Bucket::Semantic
    } else {
        Bucket::Other
    }
}

/// `Bucket` is ordered by blocking strength, so a file's family is the minimum
/// of its diagnostics' families.
pub fn file_bucket<'a>(codes: impl IntoIterator<Item = &'a str>) -> Option<Bucket> {
    codes.into_iter().map(classify).min()
}

/// The javac phase this run actually reached (ADR 0032 §6).
///
/// The gate only proves a lower bound: `should-stop=INIT` means nothing after
/// `FLOW` is ever reported, so `complete` says "javac accepted the tree", not
/// "no semantic defect exists".
pub fn stage(buckets: &Buckets, codes: &BTreeMap<String, u64>) -> Stage {
    if buckets.syntax.errors > 0 {
        return Stage::Parse;
    }
    if buckets.symbol.errors > 0 {
        return Stage::Enter;
    }
    if buckets.semantic.errors > 0 {
        // `missing return`/`unreachable` are FLOW's own diagnostics; anything
        // else in the semantic family stopped at ATTR.
        let flow_only = codes
            .keys()
            .filter(|code| classify(code) == Bucket::Semantic)
            .all(|code| FLOW_CODES.contains(&code.as_str()));
        return if flow_only { Stage::Flow } else { Stage::Attr };
    }
    if buckets.other.errors > 0 {
        return Stage::Other;
    }
    Stage::Complete
}

/// The sidecar's token column: the subject of a `… expected` message, empty
/// for every other family (ADR 0032 §5). Kept out of the baseline on purpose:
/// JDK 8 and 25 swap `expected`/`expected2` for the same source.
pub fn token(message: &str) -> &str {
    message.strip_suffix(" expected").unwrap_or("")
}

fn matches_any(key: &str, rules: &[&str]) -> bool {
    rules.iter().any(|rule| matches_rule(key, rule))
}

fn matches_rule(key: &str, rule: &str) -> bool {
    if let Some(prefix) = rule.strip_suffix('*') {
        return key.starts_with(prefix);
    }
    if let Some(prefix) = rule.strip_suffix('.') {
        return key.starts_with(prefix);
    }
    if key == rule {
        return true;
    }
    // javac reuses a key with a numeric suffix for a message variant
    // (`prob.found.req.1`); the family does not change with the variant.
    match key
        .strip_prefix(rule)
        .and_then(|rest| rest.strip_prefix('.'))
    {
        Some(suffix) => !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_key_variants_keep_their_family() {
        assert_eq!(classify("compiler.err.prob.found.req.1"), Bucket::Semantic);
        assert_eq!(
            classify("compiler.err.cant.resolve.location.args"),
            Bucket::Symbol
        );
        assert_eq!(classify("compiler.err.expected2"), Bucket::Syntax);
        assert_eq!(classify("compiler.err.unclosed.comment"), Bucket::Syntax);
    }

    #[test]
    fn a_key_outside_the_prefix_is_other() {
        assert_eq!(classify("compiler.note.deprecated.filename"), Bucket::Other);
        assert_eq!(classify(""), Bucket::Other);
    }
}
