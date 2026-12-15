# kurisu

Java 8 字节码反编译器：读取单个 classfile、目录或 jar/zip（输入 `major == 52`），输出 Java 8 源码（库 + CLI）。

当前状态：**v0.3（输出可信）已验收**。v0.3 的验收口径、已知例外与残余错误族见 [`docs/release/v0.3-acceptance.md`](docs/release/v0.3-acceptance.md)；完整规格见 [`docs/spec/kurisu-v0.3.md`](docs/spec/kurisu-v0.3.md)。更早版本见 [`docs/spec/kurisu-v0.2.md`](docs/spec/kurisu-v0.2.md) 与 [`docs/release/`](docs/release/)。

## 怎么构建

工具链版本由 [`.mise.toml`](.mise.toml) 固定（Rust 与 JDK 8）。已安装 [mise](https://mise.jdx.dev/) 时：

```bash
mise install
mise x -- cargo build --release
```

可执行文件在 `target/release/kurisu`（Windows 为 `kurisu.exe`）。不带 `mise` 时也可以直接用与 `.mise.toml` 一致的 `cargo` 构建。

测试与检查：

```bash
mise x -- cargo test --workspace
tools/release_check.sh
```

`tools/release_check.sh` 是发布前门：release 构建、CLI 退出码矩阵、无 `unwrap` 检查与全量 T2（含语料整树 `javac` 可编译性门，默认运行；`KURISU_RELEASE_SKIP_T2=1` 显式跳过时会打印告警）。语料按 [`corpus/MANIFEST.toml`](corpus/MANIFEST.toml) 自备（`local_only = true`，不进 CI）。

## 怎么跑

```text
kurisu [OPTIONS] <INPUT>

Arguments:
  <INPUT>                  Java 8 class file (major 52), directory, or jar/zip

Options:
  -o, --out <DIR>          Write <DIR>/<package path>/<Root>.java; create dirs, overwrite
      --dump <KIND>        cfg|values|region|body; write dump to stdout (single class only)
      --dump-after <PASS>  only with --dump=body; one of the PASSES names
  -cp, --classpath <PATH>  Resolution path; repeatable; one path per occurrence
      --struct-limit <N>   test-only; overrides max_struct_depth (not in --help)
  -h, --help               Print help, exit 0
  -V, --version            Print version, exit 0
```

常用形态：

```bash
# 单类输入：给 -o 写文件，不给 -o 写 stdout
kurisu -o out example/Foo.class
kurisu example/Foo.class --dump=body

# 目录 / jar 输入：必须给 -o
kurisu -o out corpus/classes
kurisu -o out app.jar
kurisu -cp libs/dep.jar -o out app.jar
```

目录/jar 模式下诊断与 summary 行只写 stderr，stdout 为空；`--dump` 只服务单类输入。完整行为矩阵、诊断与 dump 规则见 [`docs/spec/kurisu-v0.3.md`](docs/spec/kurisu-v0.3.md) 第 7 章（v0.2 不变部分沿引 [`docs/spec/kurisu-v0.2.md`](docs/spec/kurisu-v0.2.md)）。

## 退出码

| 退出码 | 单类输入 | 目录 / jar 输入 |
| ---: | --- | --- |
| 0 | 成功 | 完成（允许 warn / degraded / 独立回退 / 重复条目丢弃） |
| 2 | 用法错误 | 用法错误 |
| 3 | 输入/版本错误（非 major 52）、读失败、写失败 | 单元级失败（输入单元无效、读取/输出根预检失败；不写任何文件） |
| 4 | 成功，但至少一个方法为占位体 | 完成，但至少一个写出的类含方法占位 |
| 5 | 类级失败，或 panic 兜底（不写文件） | 未隔离阶段的 panic 兜底 |
| 6 | — | 完成，但至少一个候选类没有任何输出（输出树不完整） |
| 7 | — | 至少一个输出文件/包目录写失败（部分输出树） |

目录/jar 完成后的聚合优先级：`7 > 6 > 4 > 0`；3 是处理前中止、不与其它结果并存。解释与边界见 [`docs/spec/kurisu-v0.2.md`](docs/spec/kurisu-v0.2.md) §7.2 与 [`docs/spec/kurisu-v0.3.md`](docs/spec/kurisu-v0.3.md) §7。
