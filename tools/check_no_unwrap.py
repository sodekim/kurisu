#!/usr/bin/env python3
"""Fail when product code (src/, before any #[cfg(test)] module) uses
`unwrap()`/`Option::expect` or a panic-family macro (`panic!`,
`unreachable!`, `todo!`, `unimplemented!`). Tests and vendor/ are excluded.

`src/model/signature.rs` has a custom `expect(byte)` parser method; that is
not `Option::expect`, so byte-literal calls are ignored.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PATTERN = re.compile(r"\.unwrap\(\)|\.expect\(|\b(?:panic|unreachable|todo|unimplemented)!\(")
CUSTOM = re.compile(r"(?:\.|self\.|parser\.)expect\(")


def main() -> int:
    findings: list[str] = []
    for path in sorted((ROOT / "src").rglob("*.rs")):
        lines = path.read_text(encoding="utf-8").splitlines()
        cut = len(lines)
        for index, line in enumerate(lines):
            if line.strip().startswith("#[cfg(test)]"):
                cut = index
                break
        for index, line in enumerate(lines[:cut], start=1):
            match = PATTERN.search(line)
            if not match:
                continue
            # The signature parser's own expect(byte) method is not the
            # Option/Result combinator.
            if ".expect(b'" in line or "self.expect(" in line or "parser.expect(" in line:
                continue
            findings.append(f"{path.relative_to(ROOT)}:{index}: {line.strip()}")
    if findings:
        print("product code uses unwrap/expect/panic-family:", file=sys.stderr)
        print("\n".join(findings), file=sys.stderr)
        return 1
    print("product code: no unwrap()/expect()/panic-family")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
