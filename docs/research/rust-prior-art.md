# Rust 反编译先例的工程与测试做法

> 研究票：[#5 Rust 反编译先例的工程与测试做法](https://github.com/sodekim/kurisu/issues/5)
> 核对日期：2026-12-10。
> 方法：浅克隆下列仓库（HEAD 见文末来源表），直接读源码、README、`docs/` 与 CI 配置；不采信二手总结。
> `git clone` 直连失败后经代理 `http://127.0.0.1:7897` 完成。

## 0. 结论速览

1. **先把"机器相关前端"与"机器无关 IR/结构化/发射"的契约钉死，再谈拆 crate。** `jcdc`/`ddc` 的 `jdc-core` 把 `Cfg`/`BlockResult`/`VarTable`/`Ctx` 写成显式契约（`docs/CONTRACT.md`），才能让 JVM 与 DEX 两个前端共用同一条结构化和发射管线。kurisu 只有一个前端，但同样是"类文件解析 → CFG → 栈模拟 → 结构 → 表达式/语句 → 打印"，契约先写、crate 后拆。
2. **javac 必须当"重编译 + 运行比对"的门槛，不能只当 parse 门。** ddc 自己记录：parse 门全绿的语料里仍有"多 handler 异常路由"这类语义错误，只有全 classpath 编译电池才暴露（[docs/benchmarks.md](https://github.com/ejfkdev/ddc/blob/661b72e/docs/benchmarks.md)）。jcdc/droidsaw 的做法是 `javac → 反编译 → javac → 运行输出比对` 的 fixture ratchet。
3. **大语料门槛基本都不在 CI 里。** ddc 的 39 个 APK、jcdc 的 JDK 6–26 features/corpus、droidsaw 的 javac+d8 fixture 都需要本地 SDK/JDK；公开仓库的 CI 只跑 `cargo test`（ddc、jcdc）或根本没有 CI 配置（droidsaw）。所以 kurisu 的小 fixture 门槛要进 CI，大语料门槛要写成可复现脚本 + 固定版本 + 基线文件，别假装 CI 在跑。
4. **回退必须回退到"合法源文"。** ddc 方法过大时输出 `/* body elided */` 注释体、结构化超预算时退化为 `goto`；jcdc 的 `RawGoto` 打成 `break L<n>` 却没有发射标签，留下 60/43 个文件的未定义标签（[docs/VERIFICATION.md](https://github.com/ejfkdev/jcdc/blob/f1e721ab/docs/VERIFICATION.md)）。kurisu 计划里的"失败回退 `goto`"必须同时实现标签物化，并用 javac 门证明。
5. **预算用确定性步数，不用墙钟。** ddc 把方法级 wall-clock deadline 换成了 `8n+128` 次访问 / `600000+128n` 工作量的确定性预算，并把 ≥2100 块的方法直接 stub，理由是 worker 竞争下墙钟会让同一输入输出翻转（[method.rs#L712-L770](https://github.com/ejfkdev/ddc/blob/661b72e/crates/ddc-dec/src/method.rs#L712-L770)）。

## 1. 先校准可比性

| 项目 | 输入 → 输出 | Rust 实现？ | 规模（src 行数） | 与 kurisu 的相关性 |
| --- | --- | --- | --- | --- |
| `ejfkdev/ddc` | DEX/APK → Java | 是，前端 Rust，核心 `jdc-core` | 47,796（`ddc-dec` 31,035，其中 `passes.rs` 14,065） | 高：javac 验证流程最完整、最成体系 |
| `ejfkdev/jcdc` | `.class`/jar → Java | 是，`classfile`+`jvm`+`decompiler`+`jdc-core` | 42,076（`decompiler` 37,194；`jdc-core` 21,610） | **最高**：同一目标机器（JVM class 文件）、同一输出语言、同一验证目标 |
| `droidsaw/droidsaw`（含 `droidsaw-dex`） | DEX/Hermes/APK → Java/JS + 审计 | 是 | `droidsaw-dex` 64,343；`droidsaw-common` 17,316 | 中：IR/预算/ratchet/字节级往返，但目标是分析而非"可重编译源码" |
| `Bkm016/pervius` | `.class`/jar → Java（GUI） | **否**：反编译由 Vineflower（JVM）完成 | UI+bridge 约 11k + 20MB vendored egui | 低：不是 Rust 反编译器的工程先例 |

**必须先纠正一个前提**：票面把 `pervius` 当作"Java 反编译器"先例，但它自身不做反编译。`crates/pervius-java-bridge/src/decompiler.rs` 开头写明"Vineflower 反编译器集成"，第 507 行起是 `java -jar vineflower.jar <jar> <cache_dir>` 的子进程调用；类文件解析用 `ristretto_classfile 0.30`（[Cargo.toml](https://github.com/Bkm016/pervius/blob/0173198/crates/pervius-java-bridge/Cargo.toml)）。它值得看的只有两件事：`javax.tools.JavaCompiler` 的编译回写桥（`classforge/`），以及按内容哈希做的反编译缓存。把它当反编译算法/IR 先例会得出错误结论。

真正与 kurisu 同题的是 `jcdc`（ddc 同作者的 JVM class 反编译器）。它不在票面清单里，但提供了唯一一份"Rust 写的、面向 `.class`、以可重编译为硬门槛"的完整样本，因此本笔记把它作为主要一手来源之一。

## 2. crate/模块划分、依赖与 IR 组织

### 2.1 ddc：前端 / 核心 / CLI 三层，核心在外部 crate

Workspace 只有三个成员（[Cargo.toml](https://github.com/ejfkdev/ddc/blob/661b72e/Cargo.toml)）：

| crate | 职责 | 依赖 |
| --- | --- | --- |
| `ddc-dex` | DEX 容器解析、全部 Dalvik opcode、code_item/try/catch、注解 | **零依赖**（`[dependencies]` 为空） |
| `ddc-dec` | 寄存器 lift、方法定点、pass、类/成员渲染 | `ddc-dex`、`jdc-core 0.2.17`、`cure-* 0.4.3` |
| `ddc-cli` | CLI、ZIP/APK、AXML、manifest、查询子命令、HTTP/MCP | `anyhow`、`serde`、`memmap2`、`mimalloc` 等 |

机器无关的部分没有放在 ddc 仓库里，而是独立发布为 `jdc-core`：

```text
ddc-dex (machine-specific)               jdc-core (machine-neutral)
────────────────────────                 ─────────────────────────
DEX parsing                              cfg::Cfg             blocks + edges
Dalvik decode                            ir::BlockResult      stmts + term
register→IR lifting (expr/phi)     ───►  structure/sese       region tree
machine idioms (ctor fold, SB, …)        convert::Converter   Stmt tree
refinement passes (copy fwd, types)      emit::Printer        Java source
```

来源：[docs/architecture.md](https://github.com/ejfkdev/ddc/blob/661b72e/docs/architecture.md)。

组织上的关键点：

- **IR 是"块结果 + 终结符"而不是"指令列表"**：每个块给 `stmts` 和 `term`（条件/switch/return/throw）。`return`/`throw` 只出现在终结符里，语句树里不重复。这个约定后来被写成 jcdc/jdc-core 的硬契约（见 2.2）。
- **前端保留机器习语**：构造器折叠、d8 的 `StringBuilder.append` 链、`fill-array-data`、monitor 模式都在 `ddc-dec/lift.rs`/`passes.rs`，core 不认识 DEX。
- **零依赖解析器**是可行的：`ddc-dex` 3,086 行、无外部 crate。对 kurisu 的启示是 `cafebabe` 之外不要再叠一层解析框架。

代价：`ddc-dec/src/passes.rs` 长到 14,065 行（220 余个顶层函数），其中大量是 Java 名字冲突/遮蔽/桥接方法的语料补丁（`member_collision_renames`、`field_deshadow_renames`、`root_pkg_relocation`、`fw_shadow_relocation`）。这不是 IR 设计，而是"让 javac 接受"的补丁层，见第 6 节。

### 2.2 jcdc + jdc-core：契约先行的同题样本

`jcdc` 四个 crate（[Cargo.toml](https://github.com/ejfkdev/jcdc/blob/f1e721ab/Cargo.toml)）：

| crate | 职责 | 规模 |
| --- | --- | --- |
| `jcdc-classfile` | class 文件常量池、属性、指令解码 | 2,853 |
| `jcdc-jvm` | `ClassPool`、类型/描述符/签名、JDK 版本特性 | 1,008 |
| `jcdc-decompiler` | 前端：block、builder、method、varalloc、classdec、emit | 37,194 |
| `jcdc-cli` | CLI | 1,096 |

`jdc-core`（sibling path 依赖，不在本仓库）21,610 行：

| 模块 | 行数 | 职责 |
| --- | --- | --- |
| `structure.rs` | 8,112 | walk 结构化器、支配/后支配、try/switch/loop 区域 |
| `emit.rs` | 4,428 | Java 打印器（唯一的语法输出点） |
| `sese.rs` | 3,347 | SESE/支配树结构化器（`JCDC_SESE` 门控） |
| `convert.rs` | 2,242 | Region → `Stmt` 树 |
| `analysis` / `rename` / `var` | ~1,000 | 控制流谓词、重命名、变量表 |

`jdc-core/docs/CONTRACT.md` 是这套划分的核心资产，值得 kurisu 直接借其**契约形状**（不是代码）：

- **CFG 不变量**：`block.id == blocks` 下标；`succ[0]` 是 fall-through、`succ[1]` 是 taken；`pred`/`handlers` 由 `from_blocks` 派生；异常范围按"块首偏移落在 `[start,end)` 且有指令"归属。
- **BlockResult 义务**：`return`/`throw` 必须在 `term`，不能在 `stmts`；`Stmt::ExprStmt` 只放 Java 合法的语句表达式（裸字段读、cast、`Outer.this` 必须先物化成临时变量）；语句树必须是"Java 形状"。
- **`Ctx` 是唯一的元数据面**：类名、`source_level`（52 = Java 8）、嵌套关系、类型图查询、字段/方法标志、构造器元数、SAM 返回、`nested_method`（lambda/匿名类/局部类体反编译）。core 不读常量池、不读 `Signature`、不读 `InnerClasses`。
- **post-convert 义务**：catch 参数绑定、共享 refinement pass、前端习语（TWR、d8 StringBuilder、`access$`、enum switch map）留在前端。
- **三条保证**：无机器知识、确定性（同输入同输出）、失败容错（未知元数据退化为裸名/擦除类型/`/* unavailable */`）。

一个可以直接抄的结构决策：`source_level: u32` 放在 core 的入口，打印器据此决定能发什么语法。kurisu v0.1 固定 Java 8（major 52），这个参数现在就可以钉住。

代价（要避开）：`classdec.rs` 20,088 行 + `method.rs` 12,678 行，占 `decompiler` crate 的 88%；`method.rs` 里约 30 个 pass 平铺直调（`cleanup` → `booleanize` → `infer_var_types` → `cast_generic_locals` → `dedupe` → `hoist` → `prune` → …，见 [method.rs#L727-L835](https://github.com/ejfkdev/jcdc/blob/f1e721ab/crates/decompiler/src/method.rs#L727-L835)）。这是"能跑"的形态，不是"能长期维护"的形态。

### 2.3 droidsaw：按格式分 crate，算法层参数化

- 仓库拆分：`droidsaw`（CLI/MCP）+ `droidsaw-dex` + `droidsaw-hermes` + `droidsaw-apk` + `droidsaw-common` + `droidsaw-cli-contract`，构建时必须六个仓库并排（[CLAUDE.md](https://github.com/droidsaw/droidsaw/blob/50eb045/CLAUDE.md)）。这是发布/复用驱动的拆分，不是 v0.1 该模仿的起点。
- `droidsaw-common` 放与格式无关的算法：`graph/`（dominators/loops/irreducible/rpo）、`ssa/`（Braun on-the-fly SSA）、`region/`（`Region<BId, C>` + `StmtBackend` trait）、`budget`、`signature`。
- **IR 形状**：`Region` 是带类型的树（`Sequence`/`If`/`Loop`/`Switch`/`Try`/`BlockOps`/`Jump`），构建时强制不变量（`Sequence` 不直接嵌套 `Sequence`、不直接包含 `Empty`；树引用的块集合等于作用域集合）。`region/mod.rs` 的文档把不变量写在类型定义旁边。
- **每个算法都有 naive oracle**：`ssa/naive_oracle.rs`、`region/naive_oracle.rs`、`graph/naive_oracle.rs`，生产实现与朴素实现在 fuzz 里做差分。这是 droidsaw 最值得借鉴的测试工程手法，比它的形式化证明更实用。

依赖克制：`droidsaw-dex` 只有 `scroll`、`thiserror`、`adler2`、`sha1`、`serde`、`rustc-hash`（[Cargo.toml](https://github.com/droidsaw/droidsaw-dex/blob/7ab1497/Cargo.toml)）。

### 2.4 pervius：没有反编译 IR

- 结构是 egui 桌面应用：`src/ui/*` + 10 个 UI/工具 crate；核心 bridge 只做 Java 进程编排、缓存、Maven 依赖下载。
- 反编译输出由 Vineflower 产生，pervius 不解析字节码做反编译；`ristretto_classfile` 只用于读 class 结构。
- `classforge/`（Java + ASM + `javax.tools`）做两件事：重算 `StackMapTable`/`max_stack`/`max_locals`，以及把编辑后的源码用 `javax.tools.JavaCompiler` 编回 class（[ClassForge.java](https://github.com/Bkm016/pervius/blob/0173198/classforge/src/main/java/pervius/asm/ClassForge.java)、[SourceCompiler.java](https://github.com/Bkm016/pervius/blob/0173198/classforge/src/main/java/pervius/compile/SourceCompiler.java)）。这是"编辑-编译"闭环，不是"反编译-差分"闭环。

结论：pervius 不能提供 crate/IR/pass 的经验；只能借两个小模式（内容哈希缓存、测试期用 JDK 编译器而不是自带 JVM）。

### 2.5 对 kurisu 的判断

- **v0.1 不拆 crate。** ddc/jcdc/droidsaw-dex 的拆分分别发生在 47.8k/42k/64k 行量级，且动因各不相同（复用核心、双前端、发布矩阵）；jcdc 的 sibling path 依赖还让 CI 必须先 clone 第二个仓库（[ci.yml](https://github.com/ejfkdev/jcdc/blob/f1e721ab/.github/workflows/ci.yml)）。kurisu v0.1 规模预计 10–20k 行、单机器、单 bin，拆 crate 只增加版本与路径摩擦。
- **但模块边界和契约要现在就定。** 建议的单 crate 模块树：

```text
src/
  lib.rs
  classfile/     # cafebabe 适配：ClassFile -> model；越界索引容错
  model/         # 描述符、类型、常量、属性、签名、访问标志
  ir/            # Cfg, Block, BlockResult, VarTable, Expr, Stmt
  lift/          # 指令 -> 每块表达式（操作数栈模拟）
  structure/     # Cfg -> Region（失败时返回 StructError，不 panic）
  convert/       # Region -> Stmt
  passes/        # 有序、命名、纯函数的树变换
  emit/          # 唯一打印 Java 的地方
  diag/          # 预算、深度上限、IR dump、原因码
```

依赖方向单向：`classfile → model → ir → (lift|structure|convert|passes) → emit`。用 `pub(crate)` 把 `ir` 的构造器收在 `lift`/`structure` 里，外部只能读。这样未来要拆 `kurisu-core` 时是机械操作。

- **只在出现第二个前端或 core 被外部复用时才拆。** 判断信号：core 模块 > 15k 行、需要独立版本节奏、或要被第二个输入格式复用。ddc 拆 `jdc-core` 的真实理由是"JVM 和 DEX 两个前端共用"，不是"代码多"。

## 3. pass 切分与错误恢复

### 3.1 ddc：四段式 + 四级恢复阶梯

Pass 切分（[docs/architecture.md](https://github.com/ejfkdev/ddc/blob/661b72e/docs/architecture.md)）：

1. `lift.rs`：寄存器抽象成 per-register 视图（`Live`/`Pending`/`PendingCall`）。非纯值在块出口物化；只有纯值、局部变量、未完成的 `new` 能跨块传播。
2. `method.rs`：定点迭代 + 合并 phi；写回按 pc 排序，引用兄弟 phi 的值先快照到临时变量。
3. `passes.rs`：catch 参数绑定、三元折叠、StringBuilder 链 → `+`、`synchronized` 恢复、单次使用临时变量前推、证据驱动类型推断、布尔化、声明清理。
4. `classdec.rs`：类头/字段/方法签名/嵌套类渲染；匿名/局部/lambda 类各自成文件。

错误恢复的四个层级：

| 层级 | 机制 | 依据 |
| --- | --- | --- |
| 输入 | 越界索引返回哨兵而不是报错；坏 DEX 图像跳过并 stderr 提示 | `docs/architecture.md`、`docs/validation.md` 第 7 条 bug |
| 方法 | 结构性预算：`walk_visit_budget = 8n+128`、`work_budget = 600000+128n`；≥2100 块直接 stub（带注释） | `method.rs#L712-L770` |
| 类 | 指令数 > 16k 的类放进独立线程，10s 看门狗；超时丢弃该类并继续 | `classdec.rs#L48-L110` |
| 运行 | 单类失败不终止整轮；最终汇总失败类 | 同上 + `ddc-cli/src/main.rs` |

关键教训写在注释里：方法级 wall-clock deadline 会让"边界大方法"在 worker 竞争下随机变成完整体或爆炸体，所以改成确定性 work budget；类级 10s 看门狗只作为挂死保险，不参与正常输出的形状。

### 3.2 jcdc：结构化器双实现 + 长 pass 链

管线（[crates/decompiler/src/lib.rs](https://github.com/ejfkdev/jcdc/blob/f1e721ab/crates/decompiler/src/lib.rs)）：`classfile parse → CFG → per-block expression building → control flow structuring → statement conversion → refinement passes → Java emission`。

- 结构化有两个实现：默认 `walk`（启发式）和 `JCDC_SESE=1` 的 SESE（真后支配 + 每块恰好结构化一次）。两个路径都被测试覆盖（`CONTRACT.md` §6）。
- 失败恢复：递归深度 64 直接 `Err`（防止自引用 lambda 无限递归）；失败块在方法头加 `$JCDC: n block(s) failed to decompile`；`demote_undefined_label_jumps` 尝试把无定义标签的跳转降级。
- **反例**：`Stmt::Goto(id)` 打印成 `break L{id}`，但 `pending_labels` 的标签发射是死代码。VERIFICATION.md 用正则统计全量 `rt.jar`：walk 60 个文件、SESE 43 个文件含未定义标签，共同 26 个。这是"goto 回退"不完整的直接证据，也是 kurisu 必须用 javac 门覆盖回退路径的原因。

### 3.3 droidsaw：unrecognized 是"注释 + 原始字节码"

`droidsaw-dex/src/emit.rs#L4332-L4420`：识别失败的区域输出 `// region #N: bytecode signature unrecognized` 加 closest/ambiguous 原因，再附原始字节码注释。它明确"不猜"，但输出不是保证可编译的 Java。`budget.rs` 把内存/步数/墙钟三种预算统一成 `Budget::charge`，耗尽返回 `BudgetExhausted` 并沿 `?` 传播。

对 kurisu 的启示是**原因码**和**预算传播**，不是它的输出形态：kurisu 的目标是"javac 可重编译"，所以失败区域必须退化成合法语句（`goto` + 标签，或空语句 + 原因注释），不能只留注释。

### 3.4 归纳：恢复的四个层级与三条铁律

| 层级 | 失败对象 | ddc | jcdc | droidsaw | kurisu 建议 |
| --- | --- | --- | --- | --- | --- |
| L1 输入 | 文件/图像 | 哨兵 + 跳过坏图像 | 解析错误 `Err` | 类型化错误 + 预算 | 解析错误直接返回，不产出半成品 |
| L2 方法 | 单个方法体 | 预算 + stub 注释体 | 深度上限 + 失败块注释 | unrecognized + 原始字节码 | 预算 + `goto` 体 + 原因注释 |
| L3 类 | 单个类 | 10s 看门狗，丢弃该类 | 单方法失败不影响类 | 单类失败进诊断 | 单方法失败不影响类 |
| L4 运行 | 整批 | 汇总失败类，继续 | 逐类继续 | 逐命令继续 | v0.1 单类，退出码 + 诊断 |

三条铁律：

1. **回退路径必须是合法源文。** `goto` 回退 = 目标块必须有标签，且标签作用域正确；否则 javac 门必红。
2. **预算用确定性计数。** 块数、访问次数、工作量，不用 `Instant::now()` 做正常路径判定。
3. **失败局部化且带原因。** 一个方法失败不能让类失败，一个类失败不能让进程失败；原因要能打到 stderr 或注释里。

## 4. javac 差分验证：流程、语料与 CI

### 4.1 ddc：parse 门 + 全 classpath 编译电池，两个强度

**parse 门**（只验证语法）：

```sh
javac -XDshould-stop.ifNoError=PARSE -XDshould-stop.ifError=PARSE <files>
```

`docs/validation.md` 用它跑 39 个真实 APK：6.4 GB、5,409,658 个类、4,102,812 个 `.java`，4,102,811 个 parse 干净（1 个 QQ long-literal 错误）。`docs/benchmarks.md` 明确写："这个门停在 parser，不做类型检查、不解析符号、不保证对着 classpath 能编译。"

**全 classpath 编译电池**（质量指标 E1）：

- classpath = `android-37` 的 `android.jar` + optional 库 + 可选第三方 jar（`tests/scripts/quality-report.sh`）。
- 反编译整棵目录 → `javac -Xmaxerrs 500000 -cp "$CP" -d ... @filelist` → 按错误来源分类：`env:missing-package`（SDK 外类，不计）、phantom class（R8 删了定义但保留引用，语料下限）、其余算 ddc 自身。
- 四个公开语料（reqable/weibo/lark/weixin）共 474,206 文件、8,633 个可归因错误；输出行数 S1 比原始少 15.8%（`docs/quality.md`）。
- 其他指标：S2 结构简化（AST 节点/决策点前后比）、D1 确定性（两次全量运行 byte-identical，0 diff）、P1 墙钟（`--fast` 跳过 cure 约省一半）。

**这套电池抓到了 parse 门抓不到的东西**（`docs/benchmarks.md`）：一个从首个版本就存在的多 handler 异常路由 bug——每个多 handler 方法的 catch 都执行第一个 handler 的代码。parse 门全绿，只有完整编译+语义检查才暴露。另有三个"javac 盲区"的值丢失缺陷靠人读反汇编发现。

**CI 现实**：`.github/workflows/ci.yml` 只做三 OS 的 `cargo build --release --locked` + `cargo test --release --locked` + `--version` 冒烟，加一个 musl 静态链接检查。没有 javac、没有 APK 语料。质量脚本需要本机 Android SDK 和本地 APK（`tests/scripts/quality-report.sh` 里 `JAVA_HOME`、`AJ` 都是硬编码的本机路径）。README 的 "cargo test # 101 tests" 是唯一的常规回归门。

### 4.2 droidsaw：fixture ratchet，javac → d8 → 反编译 → javac → java

`droidsaw-dex/tests/fixture_ratchet.rs` 的流程（每个 fixture）：

1. `javac` 编译 `src.java`（`--release 8`，推荐 javac ≥17）。
2. `d8` 转 DEX（Android build-tools，经 `ANDROID_HOME`/`PATH` 发现）。
3. `droidsaw_dex::decompile_class` 反编译。
4. 重新 `javac` 反编译产物。
5. `java` 运行原始类与重编译类，比较 stdout 与 `expected.txt`。

状态机：`CompilePass` / `CompileFail` / `SemanticFail` / `ResourceLimitExceeded`；`tests/fixtures/manifest.toml` 固定每个 fixture 的基线状态（`status = "compile_pass"` 或 `compile_fail`）。ratchet 规则：`semantic_fail` 必须为 0，`compile_fail` 只能单调下降，`compile_pass → compile_fail` 翻转即失败（README §Correctness、`fixture_ratchet.rs` 头注释）。

现状：40 个 fixture，39 pass / 1 compile_fail / 0 semantic_fail。另有一个按 APK 的 `UNRECOGNIZED_REGION` ratchet，基线是每个文件内容的 SHA-256（`tests/baselines/unrecognized.toml`），每个 APK 只与自己的基线比，APK 轮换时显式失败而不是静默重设。

**两个执行细节值得抄**：

- 缺工具时 `skipped_outcome` + `eprintln`，不硬失败；但这意味着 CI 没装 Android SDK 时整个 ratchet 是"跳过"而不是"通过"。kurisu 不应复制这一点：JDK 是唯一外部依赖，缺了就应该 fail。
- 每 fixture 120s 墙钟上限；`java` 子进程单独 20s；fixture 串行执行，因为 harness 用 `setrlimit(RLIMIT_AS)`（进程级）。kurisu 的 fixture 都是小类，不需要 rlimit，可以并行。

**CI 现实**：`droidsaw` 与 `droidsaw-dex` 的公开仓库里都没有 `.github/workflows` 目录（2026-12-10 核对）。README 里的五道门（字节级往返、fixture ratchet、fuzz、跨工具差分、Kani/Lean）都是本地/发布流程。

### 4.3 jcdc：三层验证，运行语义是硬标准

`scripts/verify.py` 三种模式（[docs/VERIFICATION.md](https://github.com/ejfkdev/jcdc/blob/f1e721ab/docs/VERIFICATION.md)）：

1. **features（最强）**：对 `corpus/features/src/feat/*.java` 的每个特性文件，用对应版本 `javac --release N` 编译 → 运行原始类记录 stdout → `jcdc` 反编译 → 用同版本 javac 重编译 → 运行 → diff stdout。判定 = 重编译成功 **且** stdout 完全一致。覆盖 jsr/ret、增强 for、协变返回、枚举、泛型桥、内部/匿名/局部类、lambda、方法引用、字符串拼接 indy、TWR（J7/J11 两种形态）、synchronized、assert、record、sealed、switch 表达式、var、文本块。
2. **corpus（真实源码回归）**：从各 JDK 的 `src.zip` 取源码族（`AbstractCollection` 家族、`Base64`、`Hashtable`、`Class`/`Character`、`KeyStore` 等），用该版本 javac `-g` 编译 → 反编译整族 → `--patch-module java.base=decomp` 重编译 → `javap -p -c` 逐方法比较。recompile 是硬标准，bytecode equal 只统计。
3. **smoke**：5,528 个类批量反编译，要求零 panic、零挂死、零失败；另有 `rt.jar` 全量 12,609 类双管线冒烟。

结果（[QUALITY_REPORT.md](https://github.com/ejfkdev/jcdc/blob/f1e721ab/QUALITY_REPORT.md)）：

| 层 | 结果 |
| --- | --- |
| 可重编译 | FULL corpus 616/616；wide corpus 120/120；census 6/6；rt.jar 12,609/12,609 双管线 |
| 运行语义 | features 56/56 输出逐字节一致（jdk8/9/11/17/21/26）；随机化差分 900 轮 × 9 组合全部一致 |
| 字节码一致 | methods_equal 6,222/8,926（69.7%），差异归因为 javac 跨版本代码生成（循环合并、布局轮转）而非语义偏差 |

**CI 现实**：`.github/workflows/ci.yml` 只做 `cargo build --workspace --all-targets`、`cargo test --workspace`、可选 clippy；CI 还要 `git clone` sibling `jdc-core`。JDK 6–26 语料在 `corpus/jdks/`（本地下载，`MANIFEST.json` 记录），不在仓库里。

### 4.4 共同模式与坑

| 门槛 | 能抓什么 | 抓不到什么 | 成本 |
| --- | --- | --- | --- |
| javac parse（`-XDshould-stop...`） | 语法、括号/标签/字面量形状 | 类型、符号解析、异常路由、值丢失 | 秒级/千文件 |
| javac 全 classpath 编译 | 名字解析、重载、override、final 赋值、不可达语句、异常类型 | 运行期语义（分支走错、值错） | 分钟级/万文件 |
| 反编译→重编译→运行 diff | 行为等价（fixture 范围内） | 未覆盖的输入/状态；并发/时序 | 每 fixture 秒级 |
| javap 字节码归一化 diff | 结构性偏差、归因线索 | 语义等价但形状不同的合法输出 | 中 |
| 双跑 byte diff | 非确定性（HashMap 顺序、时间戳、线程调度） | 正确性 | 低 |

四条结论：

1. **只用 parse 门会自欺。** ddc 的多 handler bug 是反例。
2. **运行 diff 是唯一能证明"语义等价"的门**，但只对 fixture 覆盖的路径成立；fixture 矩阵要按语言特性设计，不是按代码行数。
3. **字节码一致率不能当门。** jcdc 的 ~70% 是 javac 代码生成差异，不是缺陷；当诊断指标，设基线观察漂移即可。
4. **语料必须固定版本 + 校验和。** ddc 的 APK 版本+MD5 写在 `docs/validation.md`；jcdc 的 JDK 清单在 `corpus/jdks/MANIFEST.json`；droidsaw 的 APK/文件基线是 SHA-256。kurisu 应照此写 `corpus/MANIFEST.toml`，大文件不进 git。

## 5. 性能与可读性取舍

| 项目 | 性能数据 | 可读性手段 | 取舍 |
| --- | --- | --- | --- |
| ddc | 39 APK 全量反编译峰值 31 MB–3.1 GB；质量语料 474k 文件；cure 后处理约 2× 时间 | cure 源码级简化：拷贝内联、三元化、死存储清除、while→for-each、StringBuilder 链 → `+`；输出行数 −15.8% | 先保证编译，再用后处理换可读性；`--fast` 提供关掉的开关 |
| jcdc | `rt.jar` 12,609 类约 2.3s（18 核）、峰值 424–978 MB；Java 28 镜像 27,766 类约 4.7s | booleanize、类型推断、泛型 witness cast、diamond 折叠、局部类提升、TWR/finally 去重 | 结构忠实优先，泛型/命名长尾靠 pass 逐步收敛；字节码形状不作为目标 |
| droidsaw | 未给出源码反编译的墙钟指标；预算三件套（内存/步数/墙钟） | Region/sugar 分层；unrecognized 显式标注而不是猜 | 分析吞吐优先；输出是 JSON/源码混合，不保证可编译 |
| pervius | 反编译是外部 JVM 进程，性能由 Vineflower 决定 | 无 | 不可比 |

三个可迁移的判断：

- **确定性优先于峰值性能。** ddc 的输出头不带时间戳（`// Decompiled by ...` + `// From: dex N`），为了两次运行可 diff；jcdc 宣称 schedule-independent output。kurisu 的 provenance 头也应无时间戳。
- **源码级后处理是第二阶段的事。** cure 的成本约等于反编译本身，且会掩盖 IR 层的结构问题（ddc 自己 retired 了 4 个 IR pass，改由 cure 吸收，源码 −360 行）。v0.1 不做。
- **性能优化要等语料。** jcdc 的 `rt.jar`、ddc 的 39 APK 都是在功能稳定后才用来定位热点（ddc 的 `DDC_PHASES`/`DDC_BUCKETS`）。v0.1 单类输入不需要吞吐指标，只需要单方法的时间/内存上界。

## 6. 明确不值得照搬的部分

| # | 不照搬 | 依据 |
| --- | --- | --- |
| 1 | ddc `passes.rs` 的 14k 行命名/遮蔽/重定位启发式（`member_collision_renames`、`field_deshadow_renames`、`root_pkg_relocation`、`fw_shadow_relocation`） | 这些是 39 个 APK 语料逼出来的补丁，每条都带"第 N 次证伪"注释；没有同规模语料就无法验证，且会把 IR 层问题伪装成命名问题 |
| 2 | ddc 的 cure 源码后处理进 v0.1 | 约 2× 时间换 −15.8% 行；v0.1 应先在 IR 层把结构做对 |
| 3 | ddc 把大语料当唯一质量门、CI 不跑 javac | 本地脚本依赖硬编码 Android SDK 路径（`tests/scripts/quality-report.sh`），换机器即失效 |
| 4 | jcdc 的 20k 行 `classdec.rs` / 12.7k 行 `method.rs` 单文件 | 88% 的代码在两个文件里，定位和 review 成本高 |
| 5 | jcdc 的 ~30 个扁平 pass 直调链 | pass 间顺序耦合，回归时无法二分；应按"结构合法化 / 类型 / 命名 / 清理"分组，每组有独立入口和测试 |
| 6 | jcdc 的 BFS 近似直接后支配者（`immediate_postdom` 用最近公共后代） | VERIFICATION.md 自己承认"在不对称分支下必错"，并记录了六轮修补都未能同时通过 features 与全量冒烟；kurisu 要么用真后支配/SESE，要么把近似限制在可证明的形态 |
| 7 | jcdc 的 sibling path 依赖（`jdc-core = { path = "../jdc-core" }`） | 单仓库开发期没必要；CI 被迫 clone 第二个仓库，发布要按 tag 对齐 |
| 8 | jcdc 的 `RawGoto` 无标签回退 | `pending_labels` 是死代码，全量 `rt.jar` 有 60/43 个文件未定义标签；回退必须配套标签发射 |
| 9 | droidsaw 的 `Stmt::Unrecognized` 注释输出 | 与"javac 可重编译"目标冲突；kurisu 的失败区域必须退化为合法语句 |
| 10 | droidsaw 的六仓库拆分 + Kani/Lean 形式化 | 对 v0.1 是过度工程；预算与 fixture ratchet 足够 |
| 11 | pervius 的 Vineflower 外部 JVM 依赖 | 与 kurisu "运行时零 JVM 依赖"的约束直接冲突；只可借测试期的 `javax.tools` 桥接思路 |

## 7. 对 kurisu 的工程结构与验证策略建议

### 7.1 工程结构

**单 crate `kurisu`（lib + bin），内部按 2.5 的模块树分层。** 依据：ddc/jcdc/droidsaw 都在 40k 行以上才拆；kurisu v0.1 的输入是单个 `.class`，没有第二个前端，拆 crate 的收益是负的。

**先写契约，再写实现。** 建议在 `src/ir/mod.rs` 的文档注释里固定四条（照抄 jdc-core 的形状，不抄代码）：

1. `Cfg`：`block.id == index`；`succ[0]` fall-through、`succ[1]` taken；异常范围按块首偏移归属；`pred`/`handlers` 由构造器派生，pass 不得手改。
2. `BlockResult`：`stmts` 不含终结符；`return`/`throw` 在 `term`；`Stmt::ExprStmt` 只放合法语句表达式。
3. `VarTable`：每个 `Expr::Local` 必须有条目；名字在方法作用域内唯一；类型允许近似（`TypeRef::Unknown`）。
4. `Ctx`：类名、`source_level = 52`、父类/接口查询、字段/方法标志、构造器元数、嵌套关系。打印器只通过 `Ctx` 取元数据。

**pass 的组织方式**：每个 pass 一个文件或一个 `mod`，签名统一为 `fn run(body: &mut Stmt, ctx: &dyn Ctx) -> PassStats`，按固定顺序在一个 `pipeline()` 函数里调用，并允许 `--dump-after=<pass>` 输出中间树。这样既避免 jcdc 的 12k 行单文件，也避免 ddc 的 14k 行 grab-bag。

**依赖**：沿用 issue #1 的决定 `cafebabe 0.9.0`；除它之外只加 `anyhow`（错误上下文），CLI 参数用手写解析；若确需 clap，也只用它，不引入更大的 CLI 框架。不引入 `jdc-core`（它绑定 JVM 的栈语义和 Java 全版本特性，且版本节奏在外部）。

### 7.2 验证策略（三层，门槛强度递减）

**T0 — fixture ratchet（进 CI，硬门）**

目录：

```text
tests/fixtures/
  manifest.toml          # name, source, expected_stdout, status
  java/<Name>/src.java
  java/<Name>/expected.txt
scripts/verify-fixtures.sh
```

每个 fixture 的流程与 droidsaw/jcdc 一致：

```sh
# 1. 原始编译（JDK 8，mise 管理）
javac --release 8 -g -d out tests/fixtures/java/<Name>/src.java
# 2. 记录原始行为
java -cp out <Main> > out.txt
# 3. 反编译
kurisu out/<Name>.class -o dec
# 4. 重编译反编译产物
javac --release 8 -d out2 dec/<Name>.java
# 5. 运行并比对
java -cp out2 <Main> > dec.txt
diff out.txt dec.txt
```

状态：`compile_pass` / `compile_fail` / `semantic_fail`；`semantic_fail` 必须为 0，`compile_pass` 不许下降。与 droidsaw 不同的是：**JDK 缺失时脚本必须失败**，不 skip。

fixture 矩阵按 issue #1 的 v0.1 范围设计（Java 8，major 52），至少覆盖：

- 直线/算术/字符串常量、字段读写、静态初始化；
- if/else、嵌套 if、短路 `&&`/`||`、三元；
- while/do-while/for/foreach、嵌套循环、labeled break/continue；
- switch（int、String）、fall-through；
- try/catch/finally、多 catch、嵌套 try、try 内 return、异常表多 handler；
- synchronized 块/方法；
- lambda、方法引用、`invokedynamic` 字符串拼接；
- 内部类、匿名类、局部类、枚举、泛型 + 桥接方法、varargs、数组；
- 构造器链 `this(...)`/`super(...)`、final 字段赋值。

**T1 — IR/语句树 golden（进 CI，快）**

对每个 fixture，反编译时 `--dump-stmt` 输出稳定文本，与 `tests/golden/<Name>.stmt` 比对。用途：javac 门只能告诉你"错/对"，golden 能在结构变形的第一时间指出是哪个 pass 改了树。同时做双跑 byte diff（确定性）。

**T2 — 语料门槛（本地/定期，不进 CI）**

- 小语料：`corpus/jdk8/` 放 20–50 个有源码的 JDK 8 类（`java.util` 子集），用 `javac --release 8` 重编译整目录，统计错误数，基线写 `corpus/baseline.toml`。
- 大语料：`rt.jar` 或自有 jar，批量反编译 + `javac -Xmaxerrs` 重编译，只记录数字与首错，不做合并门。语料版本和 SHA-256 写 `corpus/MANIFEST.toml`，大文件不进 git。
- 依据：ddc 39 APK / jcdc JDK 6–26 都不在仓库、不在 CI；把大语料塞进 CI 会让每次提交等几十分钟。

**T3 — 差分诊断（不设门）**

- 对重编译产物做 `javap -p -c` 归一化比较（去 slot/标签/分支极性），把一致率当趋势指标。jcdc 的 69.7% 说明这个数字低是正常的，不能当失败。
- 对 3–5 个类做随机化行为差分（随机方法调用序列 + 随机参数），只在上线前跑。jcdc 的 900 轮随机操作是模板。

**CI 形态**（GitHub Actions）：

```yaml
jobs:
  test:
    - cargo fmt --check
    - cargo clippy -- -D warnings   # 可先 advisory
    - cargo test
  fixtures:
    - 安装 JDK 8（mise 或 actions/setup-java temurin 8）
    - bash scripts/verify-fixtures.sh
```

只跑 T0+T1。T2 用 `scripts/corpus-check.sh` 在本地/发布前跑，README 记录最近一次结果和 commit。

### 7.3 错误恢复设计

| 失败点 | 输出 | 退出码 | 诊断 |
| --- | --- | --- | --- |
| 类文件解析失败 | 不写输出文件 | 非 0 | `error: parse <path>: <reason>` |
| 单方法 CFG 构建失败 | 方法体 = 原因注释 + 空体（非 void 补 `return <default>`，并在类头标注 degraded） | 0（类级） | stderr + `--stats` |
| 单方法结构化超预算 | 方法体 = `goto` 体（标签物化）；超绝对上限则原因注释 + 空体 | 0 | 原因码 |
| 单方法类型/表达式失败 | 尽量保留已构建语句；失败表达式用 `/* unsupported: <opcode> */` 占位并降级 | 0 | 原因码 |
| 输出写入失败 | 不覆盖已有文件 | 非 0 | `error: write ...` |

预算建议（基于 ddc/jcdc 的量级，可按 fixture 调）：

- `MAX_BLOCKS_PER_METHOD = 4096`（超过直接降级，不进入结构化）；
- `structure_visit_budget = 8 * blocks + 128`；
- `structure_work_budget = 600_000 + 128 * blocks`；
- `MAX_STRUCT_DEPTH = 256`（jcdc 用 64 防自引用，kurisu 的嵌套是语法树深度，可放宽但要防栈溢出）；
- 所有预算都是 `usize` 计数，不读时钟。

`goto` 回退的实现要点：

1. 结构化失败的方法，从 CFG 重新生成"每块一个标签 + 块内语句 + 末尾 `goto`"的平坦体；
2. 标签必须在方法体内有定义，名字用 `L<block_id>` 且避开局部变量名；
3. 只有真正需要跳转的块才发标签（可用性分析：目标块被至少一个 `goto` 引用）；
4. fixture 里至少有一个"强制结构化失败"的用例（例如人为降低预算），断言输出仍能 javac 通过。

### 7.4 v0.1 不做清单

- 源码级 simplify/format（cure 类后处理）；
- 局部变量/参数的可读命名策略（issue #1 的 Not yet specified，单独票）；
- 泛型 `Signature` 的完整还原（先保留擦除类型 + 原始签名注释）；
- jar/目录批量、多类输入；
- 性能指标与并行；
- fuzz/Kani/形式化证明（保留 `cargo test` 的 panic 冒烟即可）；
- 混淆/去混淆、Java 9+ 特性。

### 7.5 落地检查表

- [ ] `src/ir/` 的契约文档（`Cfg`/`BlockResult`/`VarTable`/`Ctx`）先于实现合并；
- [ ] `emit` 是唯一 `String` 拼接 Java 的地方，且只通过 `Ctx` 取元数据；
- [ ] 20+ 个 fixture 覆盖 7.2 的矩阵，`manifest.toml` 有 status；
- [ ] `scripts/verify-fixtures.sh` 在 JDK 缺失时非 0 退出；
- [ ] `compile_pass` ratchet + `semantic_fail == 0` 写进 CI；
- [ ] `--dump-stmt` 与双跑 byte diff 进 CI；
- [ ] goto 回退有独立 fixture；
- [ ] 预算是确定性计数，`grep -r "Instant::now" src/` 只出现在诊断/日志；
- [ ] 输出头无时间戳，两次运行 byte-identical；
- [ ] `corpus/MANIFEST.toml` 记录语料版本 + SHA-256，大文件不进 git。

## 8. 来源

所有结论均来自下列仓库的一手文件；行号/链接以表中的 commit 为准。

| 仓库 | 核对 commit | 关键文件 |
| --- | --- | --- |
| [ejfkdev/ddc](https://github.com/ejfkdev/ddc) | `661b72e`（2026-11-05，v0.1.35） | `Cargo.toml`、`docs/architecture.md`、`docs/validation.md`、`docs/quality.md`、`docs/benchmarks.md`、`crates/ddc-dec/src/method.rs`、`classdec.rs`、`passes.rs`、`.github/workflows/ci.yml`、`tests/scripts/quality-report.sh` |
| [ejfkdev/jcdc](https://github.com/ejfkdev/jcdc) | `f1e721ab`（2026-11-08，v0.1.5） | `Cargo.toml`、`docs/VERIFICATION.md`、`QUALITY_REPORT.md`、`scripts/verify.py`、`crates/decompiler/src/lib.rs`、`method.rs`、`classdec.rs`、`.github/workflows/ci.yml` |
| [ejfkdev/jdc-core](https://github.com/ejfkdev/jdc-core) | `d2f047b`（2026-11-02，0.2.19） | `docs/CONTRACT.md`、`src/lib.rs`、`structure.rs`、`sese.rs`、`convert.rs`、`emit.rs` |
| [droidsaw/droidsaw](https://github.com/droidsaw/droidsaw) | `50eb045`（2026-06-11，v2.0.0） | `README.md` §Architecture/§Correctness、`CLAUDE.md` |
| [droidsaw/droidsaw-dex](https://github.com/droidsaw/droidsaw-dex) | `7ab1497`（2026-06-11，v2.0.0） | `README.md`、`src/lib.rs`、`src/emit.rs`、`tests/fixture_ratchet.rs`、`tests/fixtures/manifest.toml` |
| [droidsaw/droidsaw-common](https://github.com/droidsaw/droidsaw-common) | `04eeb3d`（2026-06-11，v2.0.0） | `src/region/mod.rs`、`src/ssa/mod.rs`、`src/budget.rs` |
| [Bkm016/pervius](https://github.com/Bkm016/pervius) | `0173198`（2026-07-08，v0.2.1） | `crates/pervius-java-bridge/src/decompiler.rs`、`Cargo.toml`、`classforge/src/main/java/pervius/asm/ClassForge.java`、`classforge/src/main/java/pervius/compile/SourceCompiler.java` |

**本次核对的限制**：

- 各仓库为浅克隆，只看了 HEAD 可见的文件；历史提交里的设计讨论未逐条追溯。
- ddc 的 39 APK、jcdc 的 JDK 6–26、droidsaw 的 F-Droid 语料都不在仓库内，无法复核其绝对数字；本笔记只复核方法、代码路径与公开记录。
- `droidsaw-fixture-harness` 仓库不可公开访问（`Repository not found`），fixture ratchet 的 harness 内部实现只能从 `tests/fixture_ratchet.rs` 的调用面推断。
- pervius 的 Vineflower/Kotlin 输出、classforge 的 ASM 细节只读了入口与协议注释，未逐行审计。
