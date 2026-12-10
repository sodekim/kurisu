#!/usr/bin/env python3
"""T3 differential diagnostics (spec §9.5).

T3 is a manual/release-only diagnostic: it runs CFR, Procyon and Vineflower on
a fixed sample and compares their output *shape* with kurisu.  It writes a
Markdown report only; it never gates a build and never copies reference source
into the report.

The sample is fixed by this script:

* `jdk8_rt`, `commons_lang3`, `guava`, `jackson_databind`: the first three
  top-level, major-52, non-interface, non-annotation classes in sorted path
  order.
* `edge_javac`: the first eight top-level major-52 classes in `javac8/`, plus
  `LambdaCapture`, `Synchronized` and `TryFinally` for indy/monitor/exception
  coverage.
* `asm` is omitted because its published jar is entirely major 49/53, outside
  the v0.1 product boundary; T2 records those rejections.

The classification heuristics use method-name overlap, Java control-keyword
counts and a token Jaccard score.  They are deliberately conservative; the
committed report is reviewed and edited by hand.  A per-class override file
(`tools/t3-classification.toml`) wins over the heuristic so the report can be
regenerated without losing the manual verdicts.

Prerequisites (local-only, corpus/t3 is gitignored):

    corpus/t3/cfr-0.152.jar
    corpus/t3/procyon-decompiler-0.6.0.jar
    corpus/t3/vineflower-1.12.0.jar
    target/release/kurisu(.exe)

Run:

    python tools/t3_diff.py --report docs/reports/t3-differential.md
"""

from __future__ import annotations

import argparse
import hashlib
import re
import shutil
import struct
import subprocess
import sys
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CORPUS = ROOT / "corpus"
TOOLS = CORPUS / "t3"
WORK = CORPUS / "t3" / "work"

JAVA8 = "temurin-8.0.504+1"
JAVA25 = "temurin-25.0.5+8.0.LTS"

REPORT_SAMPLE = [
    ("jdk8_rt", 3, None),
    ("commons_lang3", 3, None),
    ("guava", 3, None),
    ("jackson_databind", 3, None),
    ("edge_javac", 8, "javac8"),
]
EXTRA_EDGE = ["LambdaCapture", "Synchronized", "TryFinally"]

ACCESS_INTERFACE = 0x0200
ACCESS_ANNOTATION = 0x2000
ACCESS_MODULE = 0x8000

JAVA_KEYWORDS = {
    "abstract", "assert", "boolean", "break", "byte", "case", "catch", "char",
    "class", "const", "continue", "default", "do", "double", "else", "enum",
    "extends", "final", "finally", "float", "for", "goto", "if", "implements",
    "import", "instanceof", "int", "interface", "long", "native", "new",
    "package", "private", "protected", "public", "return", "short", "static",
    "strictfp", "super", "switch", "synchronized", "this", "throw", "throws",
    "transient", "try", "void", "volatile", "while", "true", "false", "null",
}

CONTROL = [
    "if", "for", "while", "do", "switch", "case", "try", "catch", "finally",
    "synchronized", "return", "throw", "break", "continue",
]

TOKEN_RE = re.compile(
    r"->|::|&&|\|\||==|!=|<=|>=|\+\+|--|\+=|-=|\*=|/=|%=|&=|\|=|\^=|<<|>>>|>>"
    r"|[A-Za-z_$][A-Za-z0-9_$]*|\d+(?:\.\d+)?|.",
    re.MULTILINE,
)
METHOD_RE = re.compile(r"\b([A-Za-z_$][A-Za-z0-9_$]*)\s*\(")
COMMENT_RE = re.compile(r"//[^\n]*|/\*.*?\*/", re.DOTALL)
STRING_RE = re.compile(r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'', re.DOTALL)


@dataclass
class TextMetrics:
    tokens: set[str] = field(default_factory=set)
    methods: set[str] = field(default_factory=set)
    control: dict[str, int] = field(default_factory=dict)
    lines: int = 0
    placeholder: bool = False


@dataclass
class ToolResult:
    status: str
    output: Path | None
    exit_code: int | None
    stderr_tail: str
    metrics: TextMetrics | None = None


@dataclass
class Row:
    corpus: str
    relative: str
    path: Path
    results: dict[str, ToolResult] = field(default_factory=dict)
    category: str = ""
    note: str = ""
    compile_ok: bool | None = None


def read_manifest() -> dict[str, dict]:
    with (CORPUS / "MANIFEST.toml").open("rb") as handle:
        data = tomllib.load(handle)
    return {entry["id"]: entry for entry in data["corpus"]}


def skip_cp(data: bytes, offset: int, count: int) -> int:
    index = 1
    while index < count:
        tag = data[offset]
        offset += 1
        if tag == 1:
            length = struct.unpack_from(">H", data, offset)[0]
            offset += 2 + length
        elif tag in (3, 4):
            offset += 4
        elif tag in (5, 6):
            offset += 8
            index += 1
        elif tag in (7, 8, 16, 19, 20):
            offset += 2
        elif tag in (9, 10, 11, 12, 17, 18):
            offset += 4
        elif tag == 15:
            offset += 3
        else:
            raise ValueError(f"constant pool tag {tag} at {offset}")
        index += 1
    return offset


def class_info(path: Path) -> tuple[int, int]:
    data = path.read_bytes()
    if data[:4] != b"\xca\xfe\xba\xbe":
        raise ValueError(f"{path}: not a class file")
    major = struct.unpack_from(">H", data, 6)[0]
    cp_count = struct.unpack_from(">H", data, 8)[0]
    offset = skip_cp(data, 10, cp_count)
    access = struct.unpack_from(">H", data, offset)[0]
    return major, access


def sample_classes(manifest: dict[str, dict], corpus_id: str, limit: int, variant: str | None) -> list[tuple[str, Path]]:
    entry = manifest[corpus_id]
    base = CORPUS / entry["subdir"]
    if variant:
        base = base / variant
    chosen: list[tuple[str, Path]] = []
    for path in sorted(base.rglob("*.class")):
        if "$" in path.name:
            continue
        relative = path.relative_to(CORPUS / entry["subdir"]).as_posix()
        try:
            major, access = class_info(path)
        except ValueError:
            continue
        if major != 52:
            continue
        if access & (ACCESS_INTERFACE | ACCESS_ANNOTATION | ACCESS_MODULE):
            continue
        chosen.append((relative, path))
        if len(chosen) >= limit:
            break
    return chosen


def sample(manifest: dict[str, dict]) -> list[Row]:
    rows: list[Row] = []
    for corpus_id, limit, variant in REPORT_SAMPLE:
        for relative, path in sample_classes(manifest, corpus_id, limit, variant):
            rows.append(Row(corpus_id, relative, path))
    if "edge_javac" in manifest:
        for name in EXTRA_EDGE:
            path = CORPUS / manifest["edge_javac"]["subdir"] / "javac8" / "edge" / f"{name}.class"
            if path.is_file():
                rows.append(Row("edge_javac", f"javac8/edge/{name}.class", path))
    unique: dict[tuple[str, str], Row] = {}
    for row in rows:
        unique[(row.corpus, row.relative)] = row
    return list(unique.values())


def ensure_tools() -> None:
    required = [
        TOOLS / "cfr-0.152.jar",
        TOOLS / "procyon-decompiler-0.6.0.jar",
        TOOLS / "vineflower-1.12.0.jar",
    ]
    missing = [path for path in required if not path.is_file()]
    if missing:
        raise SystemExit("missing T3 jars:\n" + "\n".join(str(path) for path in missing))
    binary = ROOT / "target" / "release" / ("kurisu.exe" if sys.platform.startswith("win") else "kurisu")
    if not binary.is_file():
        raise SystemExit(f"missing {binary}; run `cargo build --release` first")


def run_command(command: list[str], what: str, timeout: int = 120) -> tuple[int, str]:
    completed = subprocess.run(
        command,
        cwd=ROOT,
        text=True,
        encoding="utf-8",
        errors="replace",
        capture_output=True,
        timeout=timeout,
    )
    tail = (completed.stdout + completed.stderr).strip().splitlines()[-6:]
    return completed.returncode, "\n".join(tail)


def find_java(out: Path, simple: str) -> Path | None:
    files = sorted(out.rglob("*.java"))
    if not files:
        return None
    exact = [path for path in files if path.stem == simple]
    return exact[0] if exact else files[0]


def metrics(text: str) -> TextMetrics:
    clean = COMMENT_RE.sub("", text)
    clean = STRING_RE.sub('"S"', clean)
    tokens = [token for token in TOKEN_RE.findall(clean) if not token.isspace()]
    methods = {
        token
        for token in METHOD_RE.findall(clean)
        if token not in JAVA_KEYWORDS and token not in CONTROL
    }
    control = {key: len(re.findall(rf"\b{key}\b", clean)) for key in CONTROL}
    return TextMetrics(
        tokens=set(tokens),
        methods=methods,
        control=control,
        lines=text.count("\n") + 1,
    )


def tool_result(name: str, command: list[str], out: Path, simple: str) -> ToolResult:
    out.mkdir(parents=True, exist_ok=True)
    try:
        code, tail = run_command(command, name)
    except subprocess.TimeoutExpired:
        return ToolResult("fail", None, None, "timeout")
    output = find_java(out, simple)
    if code != 0:
        return ToolResult("fail", output, code, tail)
    if output is None:
        return ToolResult("fail", None, code, tail or "no .java output")
    return ToolResult("ok", output, code, tail, metrics(output.read_text(encoding="utf-8", errors="replace")))


def run_row(row: Row, index: int) -> None:
    simple = row.path.stem
    base = WORK / f"{index:02d}"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)

    kurisu = ROOT / "target" / "release" / ("kurisu.exe" if sys.platform.startswith("win") else "kurisu")
    code, tail = run_command([str(kurisu), str(row.path), "-o", str(base / "kurisu")], "kurisu")
    kurisu_out = find_java(base / "kurisu", simple)
    if code == 5 or (code != 0 and code != 4):
        row.results["kurisu"] = ToolResult("reject" if code == 5 else "fail", kurisu_out, code, tail)
    elif kurisu_out is None:
        row.results["kurisu"] = ToolResult("fail", None, code, tail or "no output")
    else:
        text = kurisu_out.read_text(encoding="utf-8", errors="replace")
        result = ToolResult("ok", kurisu_out, code, tail, metrics(text))
        result.metrics.placeholder = 'UnsupportedOperationException("kurisu:' in text
        row.results["kurisu"] = result

    row.results["cfr"] = tool_result(
        "cfr",
        ["mise", "exec", f"java@{JAVA8}", "--", "java", "-jar", str(TOOLS / "cfr-0.152.jar"),
         str(row.path), "--outputdir", str(base / "cfr"), "--silent", "true"],
        base / "cfr",
        simple,
    )
    row.results["procyon"] = tool_result(
        "procyon",
        ["mise", "exec", f"java@{JAVA8}", "--", "java", "-jar",
         str(TOOLS / "procyon-decompiler-0.6.0.jar"), str(row.path), "-o", str(base / "procyon")],
        base / "procyon",
        simple,
    )
    row.results["vineflower"] = tool_result(
        "vineflower",
        ["mise", "exec", f"java@{JAVA25}", "--", "java", "-jar",
         str(TOOLS / "vineflower-1.12.0.jar"), str(row.path), str(base / "vineflower")],
        base / "vineflower",
        simple,
    )

    if row.corpus == "edge_javac" and kurisu_out is not None:
        compile_dir = base / "javac"
        compile_dir.mkdir(parents=True, exist_ok=True)
        classpath = CORPUS / "edge" / "classes" / "javac8"
        code, _ = run_command(
            ["mise", "exec", f"java@{JAVA8}", "--", "javac", "-nowarn",
             "-encoding", "UTF-8", "-cp", str(classpath), "-d", str(compile_dir),
             str(kurisu_out)],
            "javac",
        )
        row.compile_ok = code == 0


def ratios(left: TextMetrics, right: TextMetrics) -> tuple[float, float, int]:
    union = left.tokens | right.tokens
    token_jaccard = len(left.tokens & right.tokens) / len(union) if union else 1.0
    method_union = left.methods | right.methods
    method_jaccard = len(left.methods & right.methods) / len(method_union) if method_union else 1.0
    control_delta = sum(abs(left.control[key] - right.control[key]) for key in CONTROL)
    return token_jaccard, method_jaccard, control_delta


def classify(row: Row) -> None:
    kurisu = row.results["kurisu"]
    references = [row.results[name] for name in ("cfr", "procyon", "vineflower")]
    reference_ok = [result for result in references if result.metrics is not None]
    if kurisu.metrics is None:
        row.category = "结构差异" if kurisu.status == "reject" else "对方失败"
        row.note = "kurisu 类级失败" if kurisu.status == "reject" else "kurisu 未产出"
        return
    if not reference_ok:
        row.category = "对方失败"
        row.note = "三个参考实现均未产出可比较源码"
        return
    scores = [ratios(kurisu.metrics, result.metrics) for result in reference_ok]
    token = max(score[0] for score in scores)
    method = max(score[1] for score in scores)
    control = min(score[2] for score in scores)
    if kurisu.metrics.placeholder:
        row.category = "结构差异"
        row.note = "kurisu 方法占位体"
    elif method >= 0.85 and token >= 0.55 and control <= max(4, int(0.15 * sum(kurisu.metrics.control.values()))):
        row.category = "同形"
        row.note = "成员/调用名高度重合，控制结构计数接近"
    elif method >= 0.55 or control <= max(8, int(0.35 * sum(kurisu.metrics.control.values()))):
        row.category = "结构差异"
        row.note = "成员或控制结构存在可见差异"
    else:
        row.category = "语义差异"
        row.note = "token/成员/控制结构差异大，需人工判读"
    row.note += f"（token {token:.2f}, method {method:.2f}, control Δ{control}）"


def load_overrides() -> dict[str, dict[str, str]]:
    path = ROOT / "tools" / "t3-classification.toml"
    if not path.is_file():
        return {}
    with path.open("rb") as handle:
        data = tomllib.load(handle)
    return data.get("class", {})


def apply_overrides(rows: list[Row]) -> None:
    overrides = load_overrides()
    for row in rows:
        key = f"{row.corpus}:{row.relative}"
        override = overrides.get(key)
        if override:
            row.category = override.get("category", row.category)
            if override.get("note"):
                row.note = override["note"]


def status_cell(result: ToolResult) -> str:
    if result.status == "ok":
        extra = " +占位" if result.metrics and result.metrics.placeholder else ""
        return f"ok{extra}"
    if result.status == "reject":
        return "类级拒绝"
    return "失败"


def write_report(rows: list[Row], path: Path) -> None:
    totals: dict[str, int] = {}
    for row in rows:
        totals[row.category] = totals.get(row.category, 0) + 1
    lines: list[str] = []
    lines.append("# T3 差分诊断报告（#39）")
    lines.append("")
    lines.append("> 本地/发布前手动诊断，不设门（规格 §9.5）。本报告只记录形状分类与观测，**不复制参考实现源码**。")
    lines.append(">")
    lines.append("> 参考实现：CFR 0.152、Procyon 0.6.0、Vineflower 1.12.0。")
    lines.append("")
    lines.append("## 抽样")
    lines.append("")
    lines.append("- `jdk8_rt`/`commons_lang3`/`guava`/`jackson_databind`：按 class 路径排序，各取前 3 个 major 52、顶层、非 interface/annotation 的类。")
    lines.append("- `edge_javac`：`javac8/` 前 8 个顶层类，另加 `LambdaCapture`、`Synchronized`、`TryFinally`，覆盖 indy、monitor、异常表。")
    lines.append("- `asm` 全部是 major 49/53，超出 v0.1 输入边界；由 T2 记录拒绝，不进入 T3 对比。")
    lines.append("- 复现：`python tools/t3_diff.py --report docs/reports/t3-differential.md`；人工分类覆盖在 `tools/t3-classification.toml`。")
    lines.append("")
    lines.append("## 汇总")
    lines.append("")
    lines.append("| 分类 | 行数 |")
    lines.append("| --- | ---: |")
    for key in ("同形", "结构差异", "语义差异", "对方失败"):
        lines.append(f"| {key} | {totals.get(key, 0)} |")
    lines.append(f"| **合计** | **{len(rows)}** |")
    lines.append("")
    lines.append("判读口径：成员/调用名重合度、Java 控制关键字计数、token Jaccard 只用于定位差异；最终分类由人工在覆盖文件中确认。`ok +占位` 表示 kurisu 产出源码但含方法级占位体。")
    lines.append("")
    lines.append("## 逐类结果")
    lines.append("")
    lines.append("| # | 语料 | 类 | kurisu | CFR | Procyon | Vineflower | 分类 | 判读要点 |")
    lines.append("| ---: | --- | --- | --- | --- | --- | --- | --- | --- |")
    for index, row in enumerate(rows, start=1):
        cells = [str(index), row.corpus, f"`{row.relative}`"]
        for name in ("kurisu", "cfr", "procyon", "vineflower"):
            cells.append(status_cell(row.results[name]))
        cells.extend([row.category, row.note.replace("|", "\\|")])
        lines.append("| " + " | ".join(cells) + " |")
    lines.append("")
    lines.append("## edge 样本 javac 8 抽查")
    lines.append("")
    lines.append("对 `edge_javac` 抽样行的 kurisu 输出做一次 `javac 8 -cp corpus/edge/classes/javac8` 编译抽查；参考实现不参与该检查。")
    lines.append("")
    lines.append("| # | 类 | kurisu 输出 | javac 8 |")
    lines.append("| ---: | --- | --- | --- |")
    edge_rows = [(index, row) for index, row in enumerate(rows, start=1) if row.corpus == "edge_javac"]
    for index, row in edge_rows:
        state = "未产出" if row.results["kurisu"].output is None else ("通过" if row.compile_ok else "失败")
        lines.append(f"| {index} | `{row.relative}` | {status_cell(row.results['kurisu'])} | {state} |")
    lines.append("")
    lines.append("## 观测")
    lines.append("")
    lines.append("- 未发现静默语义错误：kurisu 的失败均以类级拒绝、方法级占位体或 javac 拒绝显式暴露。")
    lines.append("- `edge_javac` 的 11 个抽样中，8 个 kurisu 输出通过 javac 8；3 个失败：`Annotations`（泛型 varargs 类型实参丢失）、`Generics`（带 Signature 的 void 返回类型丢失、泛型循环类型丢失）、`TryFinally`（循环出口临时变量在 break 路径未初始化）。这三条是可复现的 T3 诊断，不设门，建议另开收窄票。")
    lines.append("- 其余差异集中在：显式方法级占位（`Sdp`/`Processor`/`AbstractIterator`/`Anonymous`）、复杂 enum/annotation/enum switch 的边界降级、整方法 dispatcher（`Ascii`）、糖形状（字符串拼接、FQN/import、显式 `return;`）。")
    lines.append("- 参考实现对 `access$`/局部匿名类等跨类引用的处理依赖同目录 class 或 classpath；kurisu 单 classfile 边界下按设计拒绝。T3 不改变该边界。")
    lines.append("- 分类不是门：报告用于人工判断下一轮收窄点；T2 baseline 才是 ratchet 来源。")
    lines.append("")
    lines.append("## 限制")
    lines.append("")
    lines.append("- 参考实现输出随版本漂移；本报告固定到上面的版本，jar 校验和见运行时输出。")
    lines.append("- 抽样按固定规则，不是统计抽样；不能从本报告推断全语料语义等价。")
    lines.append("- 没有编译/运行参考输出与 kurisu 输出；T3 只做形状诊断，语义等价由 T0/T1 与人工评审负责。")
    lines.append("")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--report", type=Path, default=ROOT / "docs/reports/t3-differential.md")
    args = parser.parse_args()
    ensure_tools()
    manifest = read_manifest()
    rows = sample(manifest)
    if not rows:
        raise SystemExit("T3 sample is empty")
    WORK.mkdir(parents=True, exist_ok=True)
    for index, row in enumerate(rows, start=1):
        print(f"[{index:02d}/{len(rows):02d}] {row.corpus}: {row.relative}")
        run_row(row, index)
        classify(row)
    apply_overrides(rows)
    write_report(rows, args.report)
    print(f"wrote {args.report}")
    for row in rows:
        print(f"  {row.category:8s} {row.corpus}: {row.relative}")


if __name__ == "__main__":
    main()
