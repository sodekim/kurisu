# cafebabe vendoring

- Upstream: <https://github.com/staktrace/cafebabe>
- Version: `0.9.0` (crates.io)
- License: 0BSD (see `LICENSE`)
- Vendored: 2026-12, as the single classfile parser read by `src/classfile.rs`.

This is not a fork. Only the two patches below are applied; the public API is
unchanged. Re-evaluate switching back to crates.io once `0.9.1` is released.

## Patch 1 — malformed `NameAndType` descriptor

Backport of upstream `af72a820`: validate that the `NameAndType` descriptor is
a valid UTF-8 constant pool entry during constant pool validation. Before this
patch a `Utf8Bytes` descriptor (modified UTF-8 that decodes to an unpaired
surrogate) passed validation and `ConstantPoolEntry::name_and_type()` panicked
in `utf8()`. Malformed input now returns `ParseError`.

Files: `src/constant_pool.rs`, `src/constant_pool/tests.rs`.

## Patch 2 — oversized `tableswitch` / `lookupswitch`

Compute `tableswitch` ranges in `i64` (an i32 subtraction previously overflowed
for corrupt bounds), and compare the implied entry count with `code.len() / 4`
(`tableswitch`) or `code.len() / 8` (`lookupswitch`) before calling
`Vec::with_capacity`. Oversized tables now return `ParseError` instead of
attempting a giant allocation.

Files: `src/bytecode.rs`.

## Tests

`cargo test -p cafebabe` covers both patches (see `src/bytecode.rs` and
`src/lib.rs`, `#[cfg(test)] mod vendor_patch_tests`, plus the updated
`constant_pool` validation test).
