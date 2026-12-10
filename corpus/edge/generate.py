#!/usr/bin/env python3
"""Build the local-only edge corpus for T2 (#39).

The original 91 edge classes named by docs/research/cafebabe-corpus.md were
never committed.  This script rebuilds a reproducible representative set with
the same variant families and exactly 91 class files:

    javac8        26   JDK 8, javac -g
    javac25       26   JDK 25, javac --release 8 -g
    javac8-nodebug 26  JDK 8, javac -g:none
    javac8-extra   5   -parameters, goto_w, unpaired surrogate, annotation
                       defaults, bridge method
    javac7         8   JDK 8, javac -source 7 -target 7 -g (major 51)
    ---------------------------------------------------------------
    total         91

Run from anywhere:

    python corpus/edge/generate.py

The script uses the JDKs pinned by .mise.toml through `mise exec`; it fails
instead of silently using another JDK.  Class files are local-only and
gitignored; sources and this generator are tracked.
"""

from __future__ import annotations

import hashlib
import os
import shutil
import subprocess
import sys
from pathlib import Path

EDGE = Path(__file__).resolve().parent
ROOT = EDGE.parents[1]
CLASSES = EDGE / "classes"
GENERATED = EDGE / "src" / "generated"

JAVA8 = "temurin-8.0.504+1"
JAVA25 = "temurin-25.0.5+8.0.LTS"

WIDE_LOCALS = 300
GOTO_W_BODY = 12_000


def write_generated() -> None:
    GENERATED.mkdir(parents=True, exist_ok=True)
    wide = [
        "package edge;",
        "",
        "public class Wide {",
        "    public static int wide(int seed) {",
        "        int v0 = seed;",
    ]
    wide.extend(f"        int v{i} = 0;" for i in range(1, WIDE_LOCALS))
    wide.extend(f"        v{i} += 1;" for i in range(WIDE_LOCALS))
    wide.append("        return " + " + ".join(f"v{i}" for i in range(WIDE_LOCALS)) + ";")
    wide.extend(["    }", "}", ""])
    (GENERATED / "Wide.java").write_text("\n".join(wide), encoding="utf-8", newline="\n")

    goto = [
        "package edge;",
        "",
        "public class ExtraGotoW {",
        "    public static int big(int x) {",
        "        if (x > 0) {",
    ]
    goto.extend("            x += 1;" for _ in range(GOTO_W_BODY))
    goto.extend(
        [
            "        }",
            "        return x;",
            "    }",
            "}",
            "",
        ]
    )
    (GENERATED / "ExtraGotoW.java").write_text("\n".join(goto), encoding="utf-8", newline="\n")


def run(command: list[str], what: str) -> str:
    completed = subprocess.run(
        command,
        cwd=ROOT,
        text=True,
        encoding="utf-8",
        errors="replace",
        capture_output=True,
    )
    if completed.returncode != 0:
        raise SystemExit(
            f"{what} failed (exit {completed.returncode})\n"
            f"command: {' '.join(command)}\n"
            f"stdout:\n{completed.stdout}\n"
            f"stderr:\n{completed.stderr}"
        )
    return completed.stdout + completed.stderr


def mise(jdk: str, tool: str, args: list[str]) -> list[str]:
    return ["mise", "exec", f"java@{jdk}", "--", tool, *args]


def compile_variant(
    name: str, jdk: str, javac_args: list[str], sources: list[Path]
) -> None:
    out = CLASSES / name
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    if not sources:
        raise SystemExit(f"{name}: no sources")
    run(
        mise(
            jdk,
            "javac",
            [*javac_args, "-encoding", "UTF-8", "-d", str(out), *map(str, sources)],
        ),
        f"javac for {name}",
    )


def class_files(root: Path) -> list[Path]:
    return sorted(root.rglob("*.class"), key=lambda p: p.relative_to(root).as_posix())


def major_version(path: Path) -> int:
    data = path.read_bytes()[:8]
    if len(data) < 8 or data[:4] != b"\xca\xfe\xba\xbe":
        raise SystemExit(f"{path}: not a class file")
    return int.from_bytes(data[6:8], "big")


def tree_checksum(root: Path) -> str:
    digest = hashlib.sha256()
    for path in class_files(root):
        rel = path.relative_to(root).as_posix().encode("utf-8")
        data = path.read_bytes()
        digest.update(rel)
        digest.update(b"\0")
        digest.update(len(data).to_bytes(8, "big"))
        digest.update(data)
    return digest.hexdigest()


def main() -> None:
    if shutil.which("mise") is None:
        raise SystemExit("mise is required; it is the single JDK version source")
    write_generated()

    main_sources = sorted((EDGE / "src" / "main").glob("*.java")) + [
        GENERATED / "Wide.java"
    ]
    extra_sources = sorted((EDGE / "src" / "extra").glob("*.java")) + [
        GENERATED / "ExtraGotoW.java"
    ]
    javac7_names = [
        "Switches",
        "TryFinally",
        "Synchronized",
        "Generics",
        "Enums",
        "Strings",
        "Arrays",
    ]
    javac7_sources = sorted(
        (EDGE / "src" / "main" / f"{name}.java") for name in javac7_names
    ) + [GENERATED / "Wide.java"]

    if CLASSES.exists():
        shutil.rmtree(CLASSES)
    CLASSES.mkdir(parents=True)

    compile_variant("javac8", JAVA8, ["-g"], main_sources)
    compile_variant("javac25", JAVA25, ["--release", "8", "-g"], main_sources)
    compile_variant("javac8-nodebug", JAVA8, ["-g:none"], main_sources)
    compile_variant("javac8-extra", JAVA8, ["-g", "-parameters"], extra_sources)
    compile_variant(
        "javac7", JAVA8, ["-source", "7", "-target", "7", "-g"], javac7_sources
    )

    expected = {
        "javac8": (26, 52),
        "javac25": (26, 52),
        "javac8-nodebug": (26, 52),
        "javac8-extra": (5, 52),
        "javac7": (8, 51),
    }
    total = 0
    for name, (count, major) in expected.items():
        files = class_files(CLASSES / name)
        if len(files) != count:
            raise SystemExit(f"{name}: expected {count} class files, found {len(files)}")
        bad = [(p, major_version(p)) for p in files if major_version(p) != major]
        if bad:
            raise SystemExit(f"{name}: unexpected major versions: {bad[:5]}")
        total += len(files)
        print(f"{name}: {len(files)} classes (major {major})")
    if total != 91:
        raise SystemExit(f"edge corpus: expected 91 class files, found {total}")

    javap = run(
        mise(JAVA8, "javap", ["-c", "-p", str(CLASSES / "javac8-extra" / "edge" / "ExtraGotoW.class")]),
        "javap for ExtraGotoW",
    )
    if "goto_w" not in javap:
        raise SystemExit("ExtraGotoW did not compile to a goto_w instruction")

    digest = tree_checksum(CLASSES)
    print(f"total: {total} classes")
    print(f"tree_sha256: {digest}")


if __name__ == "__main__":
    main()
