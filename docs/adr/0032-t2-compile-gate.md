# T2 的语料整树可编译门：调用、错误族与 ratchet

状态：已接受（v0.3 规划，2026-12-14）。本 ADR 落定 [map #73](https://github.com/sodekim/kurisu/issues/73) 的票 [#79](https://github.com/sodekim/kurisu/issues/79)。输入是 [#78 研究](../../docs/research/v03-javac-gate.md)（分支 `research/v03-javac-gate`，commit `3e2efd5`）、[ADR 0019](./0019-recompile-contract.md)（整树重编译契约）、[ADR 0026](./0026-t2-unit-baseline-ratchet.md)（T2 单元级 baseline 与 ratchet）、[ADR 0014](./0014-input-unit-model.md)/[0015](./0015-output-unit-local-anon.md)/[0017](./0017-multi-class-error-isolation.md)，以及本机 `temurin-8.0.504+1` 上对 `jackson-databind 2.17.0` 与 `guava 33.0.0-jre` 输出树的实测。本文只定**门的判据、调用、计数口径与 baseline 形状**；不实现，不改产品代码。

固定前提：v0.2 的整树重编译契约（ADR 0019 §2 的九项契约位）、T2 的单元级双跑与 baseline/ratchet 分层（ADR 0026）、语料仍是 10 个输入单元（map #73）、Java 8 / major 52。

本文值得单独立 ADR：baseline schema、ratchet 分层与依赖进 manifest 都难逆；「门是计数面不是 0 线」「两处 `-cp` 不同」「未知 key 只报告不失败」无上下文会困惑；T2 对 T4、探针对 CLI、给依赖对空 `-cp` 都是真实取舍。

## 背景

v0.2 把「可整树重编译」锁在 21 个 fixture 上（T0/T1），T2 明确写着「不重编译」（ADR 0019 §6、ADR 0026 的「考虑过的选项」）。v0.3 要的是一件 T0/T1 结构上给不出的东西：**10 个真实语料单元的输出树里，javac 到底还拒绝哪些文件、按哪个错误族分布**。fixture 只覆盖人造形状；只有语料有缺陷族分布。

直接搬 T0 的 `recompile_gate` 不行：它断言「整树 exit 0」，而 v0.2 的起点是 `rt` 1,095 个文件带错。门必须先是**计数面**，然后才是**验收线**。这带来四个必须先落定的问题：门放在哪层、用什么统计、baseline 长什么样、成功线怎么判。

## 事实底座

来源：#78 研究（JDK 8 `javac` 源码 + `temurin-8.0.504+1` 实测），以及本次在 `main@cac8765` 的 release 构建上对 jackson / guava 输出树的实测。

| 事实 | 证据 |
| --- | --- |
| 诊断默认上限 100，截断在 JDK 8 上完全静默 | `Log.getDefaultMaxErrors()`；13,000 文件树默认上限只覆盖 78/1,100 个带错文件 |
| `-Xmaxerrs 0` 是唯一的无上限写法 | `Log.java:271-281`：`n <= 0 → Integer.MAX_VALUE`；写错成 `1e9` 静默退回 100 |
| 诊断会 echo 出错行源码，编码必须三个属性一起给 | JDK 8 走 `file.encoding`，JDK 25 走 `stdout.encoding`/`stderr.encoding`（JEP 400） |
| 默认形态有路径、没 key；`-XDrawDiagnostics` 有 key、只印 basename | `BasicDiagnosticFormatter` 的 `%f:%l:%_%p%L%m`；`RawDiagnosticFormatter` → `getShortName()`；`rt` 里 `java/util/Date.java` 与 `java/sql/Date.java` 是常态 |
| 树里有解析错误时 javac 在 PARSE 轮后停（`should-stop=INIT`），语义诊断一条不出 | `JavaCompiler.java:424-433/559-562`；13,000 文件的合成树 1,362 条诊断全是解析族，500 个语义错文件零诊断 |
| `javax.tools` 探针同时给路径、行、列、kind 与 `compiler.err.*` key，且与 CLI 逐条等量 | 13,000 文件 1,362 = 1,362；20 文件集 24 = 24；编译 1.96s / 210MB |
| 退出码 0/1/2/3/4 是 `Main.Result` 的 OK/ERROR/CMDERR/SYSERR/ABNORMAL | JDK 8 与 25 逐字相同；`-d` 目录不存在在 8 上是 `exit 2` |
| 空源列表是 `exit 2`（"no source files" + usage），与命令行错误不可分 | 本机实测 |
| `jackson_databind` 输出 457 个文件，javac 报 242 条错、24 个带错文件、5 个 key，全部解析族 | 本机实测：`expected 179 / not.stmt 52 / illegal.start.of.expr 8 / variable.not.allowed 2 / dot.class.expected 1` |
| `jackson_databind` 的 239/457 个输出文件引用 `com.fasterxml.jackson.core.*` 类型，95 个引用 `com.fasterxml.jackson.annotation.*` | 本机 grep；抽样 `JsonParser.Feature` 出现在参数与返回类型上，不是字符串 |
| `guava` 的 2 个输出文件引用 `failureaccess` 的 `InternalFutureFailureAccess`；`com.google.appengine.*` 只是 `Class.forName` 字符串 | 本机 grep（`AbstractFuture`、`Futures`） |
| `asm` 与 `edge_javac7` 的 `in_scope = 0`，输出 0 个 `.java` | `corpus/baseline.toml` |

三条推论：

1. **门只能是「先计数、后验收」**。v0.2 的起点是 8.4% 带错文件，把 `exit 0` 写成 T2 断言会让门从第一天红；而 v0.3 要能验收，就必须有一条到 0 的路径。
2. **「10 个单元 0 错误」按 `-cp` 恒空不可达**。解析族一修好、树翻到 ATTR，jackson 那 239 个文件的 `cannot find symbol` 会一次性冒出来——它们是**语料固有**（兄弟 jar 没进语料），不是缺陷。要让成功线成立，编译门必须能拿到单元自己的依赖；而**解压面**（类池、`-cp` 恒空）不能跟着变，否则 T2 的解压数字与 v0.2 不可比。
3. **统计主通道只能是 `javax.tools` 探针**。要同时拿到「路径 + key」，CLI 的三条形态各缺一半；文本解析的三种失败模式（多行 echo、basename 歧义、文案漂移）每一种都会让 ratchet 变噪声。

## 决策

### 1 门的位置：T2 的一个计数维度，不新建 T4

- `[<unit>.compile]` 是每个语料表下的子表，与 `[<unit>.diag_codes]` 同层同风格；baseline 升 `schema = 3`。
- 不新建 T4。门的输入（`out1`）、生命周期（每单元一次）、语料清单、看门狗、ratchet 都与 T2 重合；另起一层要复制这四样，收益只是「不改 T2 的语义」——而那句话改 ADR 0019 §6 一句就够。
- 门在 T2 里**只做计数**：不跑行为 diff、不查 `EnclosingMethod`/`SourceFile`、不锁类集合。那些是 T0/T1 的硬门（ADR 0019 §4/§5）。

### 2 判据分层：T2 只 ratchet，0 错误是验收线

- T2 的失败只来自三类：等式（输入形状）、ratchet（计数不回退）、恒等式（本次运行的内部一致）。**不硬断言 v0.3 的成功线**，沿用 ADR 0026 §5 的理由：首个 baseline 一定不是 0，硬断言会逼出临时门。
- v0.3 的成功线写在本规格与验收文档，由末档里程碑判；`sources = 0` 的单元（`asm`、`edge_javac7`）不计入「非空」。**实现期修订（2026-12-15，[#108](https://github.com/sodekim/kurisu/issues/108)）**：原线「非空单元全部 `exit 0`」实测不可达（5 个非空单元残余 37,518 条错误，来自 §12 排除/未纳入的族 G–M/H′）；M6 按 §10 的第二条处置签字：`edge_javac8`/`edge_javac25`/`edge_javac8_extra` 三个非空单元 `errors = 0`，`asm`/`edge_javac7` vacuously pass，其余 5 个非空单元把现状签进 baseline 并在验收文档 §7 排除。
- 单元翻面（解析族清零、语义族冒出）会让 `errors` 合法上升，走 ADR 0026 §6 的重签纪律，不是回归。

### 3 调用：`javax.tools` 探针，父进程一次，600s

- **主通道**：`tests/support/javac_gate/probe/GateProbe.java`（运行期用 JDK 8 编一次，`.class` 不入库）。参数由 Rust 侧传：

```text
-Xmaxerrs 0 -proc:none -implicit:none -encoding UTF-8
-source 8 -target 8 -sourcepath <empty> -d <fresh> [-cp <compile_cp>] @<sources.args>
```

外加 JVM 侧 `-Duser.language=en`（`Diagnostic.getMessage(Locale)` 不覆盖 JVM 默认 locale，实测传 `Locale.ENGLISH` 仍出中文）。

- **`-d` 必须预建**：JDK 8 上目录不存在是 `exit 2`，会被误读成「输出不可编译」（本次实测踩到）。
- **cwd = `out1`，argfile 写相对 `/` 路径**：13k 条绝对路径会把日志撑大一个量级；`-J` 系列只走命令行、绝不进 argfile（JDK 8 抛 `AssertionError` → `exit 4`）。
- **位置**：跑在 T2 的**父测试进程**里，单元子进程成功返回之后。探针 JVM 实测 210MB，放子进程里会污染 `[timing].peak_rss_kb`（`GetCurrentProcess`）的口径。
- **次数**：只跑一次，在 `out1` 上。`file_hashes(out1) == file_hashes(out2)` 已是等式门；同样的字节编第二遍不会给出新信息。
- **超时**：门的子进程单独 600s 硬超时（`KURISU_T2_COMPILE_TIMEOUT_SECS` 可调）。13k 树冷缓存首次 75.9s、热 3.5s，600s 有 8 倍余量；**不要**给重编译设 10–30s 的短超时。
- **成本**：`rt` 约 3.5s / 115MB（热），全量 10 单元 1–2 分钟，相对 T2 现有每单元双跑 + CLI census 是噪声级。

### 4 退出码：0/1 是代码信号，2/3/4 是 harness 事故

- 探针用 `CompilationTask.call()` 的布尔结果与诊断集合；`errors == 0 ⇔ exit == 0`、`errors > 0 ⇔ exit == 1`，是**每次运行都断言的恒等式**，不是 baseline 等式。票里问的「三者都锁」落在这里：错误数决定退出码，退出码不单独进 baseline；带错文件数与错误数各自 ratchet。
- 探针崩溃、`ToolProvider.getSystemJavaCompiler()` 为 null、`-d` 预建失败、argfile 写坏、超时：一律 harness 事故，**硬失败并打印完整命令行**，绝不写 baseline、绝不当成「输出不可编译」。
- 这条三分与产品退出码（ADR 0017 的 0/4/6/7）无关，两套码不得互相解释。

### 5 错误族：四桶、文件归桶优先级、key 稳定

- 每条 `kind == ERROR` 的诊断按 `compiler.err.*` key 归桶（`compiler.err.` 之后的部分）：

| 桶 | key（代表） | 说明 |
| --- | --- | --- |
| `syntax` | `expected{,2,3,4}`、`illegal.start.of.{expr,type,stmt}`、`not.stmt`、`premature.eof`、`dot.class.expected`、`illegal.char`、`unclosed.*`、`orphaned.*`、`else.without.if`、`catch.without.try`、`finally.without.try`、`variable.not.allowed` | PARSE/ENTER 阶段发出 |
| `symbol` | `cant.resolve*`、`doesnt.exist`、`cant.access`、`package.clashes.*` | 区分「缺依赖/连坐」与真缺陷 |
| `semantic` | `prob.found.req`、`cant.apply.symbol`、`missing.ret.stmt`、`unreachable.stmt`、`non-static.*`、`already.defined`、`cant.assign.*`、`incompatible.*` | ATTR/FLOW 阶段 |
| `other` | 其余 | 计入总数，不进三桶；`stage` 判据里当「有错但无族」 |

- **文件归桶**：一个文件只归一个桶，优先级 `syntax > symbol > semantic > other`。依据是 javac 的停止策略：解析错遮住一切、符号错（ENTER）遮住语义错（ATTR/FLOW）；文件归到「最早遮住其它诊断」的那一族，读数的人才知道它坏在哪一层。
- **`other` 桶不是可选项**：没有它，任一未知 key 会让 `sum(*_files) == error_files` 当场不成立；有了它，未知 key 只以「`other_errors` 从 0 变正」的形式在 delta 里露头。未知 key **不失败**（javac 的 key 会跨补丁版本增删），只进报告。
- **计数单位是「不同出错位置」**：`Log.shouldReport` 用 `(文件, 位置)` 去重，所以「错误数」是位置数，不是原因数。baseline 注释要写这一句。
- **token 级族只进侧车**：`target/t2/compile/<unit>.tsv`，列 `file, line, col, kind, code, token`（`token` 由英文文案 `^(.*) expected$` 切出，非 `expected*` 留空）。它是 G2/G3/G4 的验收读数面，**不设门、不入 git、每次运行重写**。理由：token 参数在 8↔25 之间会换 key（`expected` ↔ `expected2`），钉进 baseline 等于把两个 JDK 的恢复策略焊死。

### 6 区制（stage）与翻面

- `stage` 记本次运行实际到达的 javac 阶段：`syntax_errors > 0 → parse`；否则 `symbol_errors > 0 → enter`；否则 `semantic_errors > 0 → attr`（若语义族全落在 `missing.ret.stmt`/`unreachable.stmt` 上记 `flow`）；`errors == 0 → complete`；只有 `other` 错 → `other`。
- `stage` 是**报告项**，不是等式：翻面是好事，不是回归。但它是翻面评审的关键证据——delta 表里出现 `stage: parse -> attr` 时，`errors` 上升必须被解释为「语义缺陷第一次可见」。
- **实现期勘误（2026-12-15）**：原设计假定 `should-stop=INIT` 下 FLOW 之后的诊断看不到、门只给**下界证明**；JDK 8 的 `javac` 不接受 `-XDshould-stop=INIT`（实测 `shouldStopPolicyIfError=INIT` 会吞掉所有错），门当前跑完整 javac，`stage` 是「错误最早出现的阶段」而不是「停止点」，`errors` 也不是严格下界。规格与验收文档不得承诺「门的错误数 = 全部语义缺陷数」或「下界证明已实现」。

### 7 schema 3：字段、恒等式与三类处置

```toml
[jackson_databind.compile]
jdk        = "1.8.0_504"
classpath  = ["jackson_annotations", "jackson_core"]
sources    = 457
maxerrors  = 0
errors     = 242
error_files= 24
syntax_errors   = 242
syntax_files    = 24
symbol_errors   = 0
symbol_files    = 0
semantic_errors = 0
semantic_files  = 0
other_errors    = 0
other_files     = 0
stage      = "parse"
first      = "com/fasterxml/jackson/databind/PropertyNamingStrategies.java:147: <identifier> expected"
ms         = 2100

[jackson_databind.compile.codes]
"compiler.err.expected" = 179
"compiler.err.not.stmt" = 52
"compiler.err.illegal.start.of.expr" = 8
"compiler.err.variable.not.allowed" = 2
"compiler.err.dot.class.expected" = 1
```

| 字段 | 定义 | 处置 |
| --- | --- | --- |
| `jdk` | 执行门的 `javac -version` 第三段（`1.8.0_504`） | 等式 |
| `classpath` | 门实际用的 `compile_cp` 的 dep id 列表，按 id 排序 | 等式 |
| `sources` | 交给 javac 的 `.java` 数（`out1` 树全部） | 等式，且 `== [unit].files` |
| `maxerrors` | 实际传给 `-Xmaxerrs` 的值 | 等式（必须 0） |
| `errors` / `error_files` | `kind == ERROR` 的诊断条数 / 至少一条 ERROR 的源文件数 | ratchet ↓ |
| `{syntax,symbol,semantic,other}_{errors,files}` | §5 的桶计数 | 各 ratchet ↓ |
| `stage` | §6 | 报告 |
| `first` | 按 `(路径字节序, 行, 列)` 排序的第一条诊断 | 报告 |
| `ms` | 门的墙钟 | 报告 |
| `[compile.codes]` | `key → 条数`（只含 ERROR） | 报告（`sum == errors`） |

每次运行断言（不依赖 baseline）：

1. `sources == [unit].files`；
2. `maxerrors == 0`；
3. `errors == sum([compile.codes])`；
4. `errors == syntax_errors + symbol_errors + semantic_errors + other_errors`；
5. `error_files == syntax_files + symbol_files + semantic_files + other_files`；
6. `errors == 0 ⇔ exit == 0`；
7. `sources == 0 ⇒ errors == 0 && 四桶全 0`。

Ratchet：`errors`、`error_files` 与四桶的 8 个计数各自 `≤ baseline`；等式项变动必须重签。

### 8 依赖：`compile_cp` 是第三条 classpath，只服务门

- **解压面不变**：T2 的解压运行仍 `-cp` 恒空（ADR 0026 §2），类池的 `Missing` 负缓存仍是保守面；v0.2 与 v0.3 的解压数字因此可比。
- **门面新增**：`corpus/MANIFEST.toml` 升 `schema = 3`，新增 `[[deps]]`（`id`、`url`、`sha256`、`license` 仍必填并逐条校验；另带本地副本相对路径 `source`，与 `[[corpus]].source` 同形，位于 `corpus/` 下，让「门用哪个 jar」显式可读，不靠 URL 尾段猜）与 corpus 条目的 `compile_cp = [id...]`。当前需要：`jackson_databind → jackson_core 2.17.0 + jackson_annotations 2.17.0`、`guava → failureaccess 1.0.1`；其余单元空。
- 三条 classpath 的分工：javac 契约侧（ADR 0019 §3）、运行时侧（ADR 0019 §3）、**门的依赖侧（本文）**。后两者不得混用。
- 这解决了 v0.3 成功线的可达性：带依赖后，`symbol` 桶只剩真缺陷（缺类、错名），而「缺类」正是 v0.3 的主题之一。

### 9 空树单元：`sources = 0` 是 vacuously pass

- `asm`（38 个 major 49 全 `out_of_scope`）与 `edge_javac7`（8 个 major 51）产出 0 个 `.java`。它们照样有 `[<unit>.compile]` 子表：`sources = 0`、`errors = 0`、四桶全 0、`stage = complete`、`classpath = []`，**不启动 javac**（空 argfile 是 `exit 2`，会被误判成 harness 事故），不生成侧车。
- 表形状对 10 个单元一致；`sources == 0` 与 `files == 0` 两条等式自证「这个单元没有可编译输出」。

### 10 无白名单、无软轴

- **不做「已知不可编译文件」白名单**。baseline 本身就是「当前接受的状态」；再开一份能让门变绿的清单，会重演 ADR 0019 拒绝身份白名单的理由。某单元到不了 0 的处置只有两条：修（开票），或把现状签进 baseline（ratchet 保证不回退）。验收线的任何排除写在规格/验收文档里，门不读它。（M6 实际采用了第二条处置：5 个非空单元的残余写入验收文档 §7 并排除，见 §2 的实现期修订。）
- **v0.3 只跑硬轴（JDK 8）**。JDK 25 的数字与 8 不可比（同一 20 文件集 24 对 20 条、`expected` vs `expected2` 换族），加一条只读通道等于每单元多一个进程、多一份「看起来能比其实不能比」的数字。`jdk` 等式把硬轴钉死，补丁号一变就重签、重看数字。

### 11 与既有 ADR 的关系

- **ADR 0019**：§6 改成「T2 不对输出树做重编译**语义断言**；整树可编译性作为计数维度，口径见本文」。§2 的九项契约位不动——`-Xmaxerrs 0`、locale、编码是诊断测量口径，不是编译语义；只加一句指针。
- **ADR 0026**：§2（解压面 `-cp` 恒空、门面 `compile_cp`）、§3（ratchet 增第三类「编译面计数」）、§4（schema 3 = schema 2 字段不变 + `[<unit>.compile]` 子表）、§5（0 错误线只在规格与验收文档判）、§6（重签纪律增加「`stage` 翻面」关注点）、§7（门的超时在父进程侧）。
- **ADR 0014/0015/0017**：输入单元、输出单元、退出码矩阵不变；门的依赖侧不改类池行为。

### 12 落点

- **v0.3 规格**（由 #90 收敛，`docs/spec/kurisu-v0.3.md`）：§9.4（T2）新增「可编译性门」小节，正文只写用户可见判定与验收线，字段与口径以本文为准、留指针不复制表。
- **harness**：`tests/support/javac_gate/{mod.rs,probe/GateProbe.java}`、`tests/t2.rs` 的 `CompileTable` 与父进程调用、`corpus/MANIFEST.toml` schema 3。落地归 v0.3 实现工作，不在本票。
- **GLOSSARY**：新增 `可编译性门`、`错误族`、`区制`、`编译门依赖`，修订 `基线`、`重编译门`。

## 考虑过的选项

- **门放 T0/T1 而不是 T2**。被拒。fixture 是 21 个人造形状；语料级缺陷族分布只有 T2 有。
- **新建 T4 层专跑重编译**。被拒。要复制语料清单、看门狗、ratchet 三样；`out1` 已经把输入准备好了。
- **用 CLI + 文本解析作主通道**。被拒。默认形态没有 key，`-XDrawDiagnostics` 只有 basename，`-XDdiagsFormat` 只在 8 上生效；三种失败模式都会让 ratchet 变噪声。CLI 契约留在 T0 fixture 上。
- **把 `exit` 写进 baseline 等式**。被拒。退出码由 `errors` 唯一决定，等式只会让翻面那次重签多一条红；每次运行断言恒等式更准。
- **只设三桶、未知 key 归入 `semantic`**。被拒。未知 key 直接改三桶的语义；`other` 桶让「有未知东西」变成一个可见信号。
- **把 token 级族写进 baseline**。被拒（降级为侧车）。token 参数在 8↔25 之间会换 key。
- **给门开「已知不可编译文件」白名单**。被拒。见 §10。
- **解压面也带依赖（改 ADR 0026 §2 的 `-cp` 恒空）**。被拒。会让 v0.2/v0.3 的解压数字不可比，并把类池语义与可编译性混在一起。
- **成功线改成分桶（syntax+semantic 0，symbol 只 ratchet）**。被拒。`cannot find symbol` 正是「缺类」的唯一信号，把它变成永久噪声与 v0.3 主题相冲。
- **门在单元子进程里跑**。被拒。探针 JVM 210MB 会污染 `[timing].peak_rss_kb`。
- **双跑都编译**。被拒。`file_hashes` 等式已覆盖确定性。
- **`-XDshouldStopPolicyIfError=GENERATE` 换取更多诊断**。被拒。JDK 8 在带解析错误的树上直接 `FatalError` → `exit 3`。
- **给 JDK 25 一份只读软轴**。被拒（v0.3）。数字不可比；现代 Java 是 v0.4。
- **`-Xmaxerrs` 用大正数代替 0**。被拒。`0` 是源码定义的无上限；非法数字静默回落 100。

## 后果

- `corpus/baseline.toml` 升 `schema = 3`：每单元多一个 `[<unit>.compile]` 与 `[<unit>.compile.codes]`；首次全量运行给出 10 个单元的真实错误族分布，那是 G2/G3/G4 的起点数字。
- `corpus/MANIFEST.toml` 升 `schema = 3`：新增 `[[deps]]` 与 `compile_cp`；三个依赖 jar 只服务编译门。
- `tests/t2.rs` 增加 `CompileTable`、父进程侧的 `compile_gate` 调用、单元行/汇总行/delta 表的编译面；新增 `tests/support/javac_gate/` 与运行期编译的探针。
- T2 运行时间增加约一个 javac 进程/单元（最大单元 ~3.5s），RSS 口径不变。
- 第一次「全量 + 重编译」会暴露 jackson/guava 的真实 `symbol` 面（带依赖后应当归零）；若不为零，那是缺陷，不是语料固有。
- 翻面是计划内事件：解析族清零的那次运行 `errors` 会合法上升，`stage` 从 `parse` 变 `attr`，走重签。
- 产品零改动：不改 CLI、不新增退出码、不新增诊断码。

## 实测片段

### A. jackson 输出树的错误族（`main@cac8765` release 构建）

```text
$ kurisu.exe -o out jackson-databind-2.17.0.jar
kurisu: summary: candidates=736 files=457 failed=5 skipped=20 placeholders=216 degraded=2

$ (cd out && javac -J-Duser.language=en -J-Dfile.encoding=UTF-8 -J-Dstdout.encoding=UTF-8 \
    -J-Dstderr.encoding=UTF-8 -encoding UTF-8 -source 8 -target 8 -proc:none -implicit:none \
    -sourcepath sp -d ../d -Xmaxerrs 0 @sources.args)
com\fasterxml\jackson\databind\PropertyNamingStrategies.java:147: error: <identifier> expected
                for (int upperCount = 0, int i = 0; !(i >= length); i++) {
242 errors                                   # exit 1，24 个带错文件

$ ... -XDrawDiagnostics @sources.args | grep -o 'compiler\.err\.[a-zA-Z0-9._]*' | sort | uniq -c
    179 compiler.err.expected
     52 compiler.err.not.stmt
      8 compiler.err.illegal.start.of.expr
      2 compiler.err.variable.not.allowed
      1 compiler.err.dot.class.expected
```

### B. 依赖缺口（同一棵树）

```text
$ grep -rl 'com\.fasterxml\.jackson\.core\.' --include='*.java' out | wc -l
239
$ grep -rl 'com\.fasterxml\.jackson\.annotation\.' --include='*.java' out | wc -l
95
$ grep -rn 'InternalFutureFailureAccess' --include='*.java' guava-out | head -1
AbstractFuture.java:3:public abstract class AbstractFuture<V> extends
  com.google.common.util.concurrent.internal.InternalFutureFailureAccess implements ...
```

解析族一清零，这些引用就会变成 `cannot find symbol`；`compile_cp` 是让它们消失、只留下真缺陷的唯一办法。

### C. 空源列表与缺失 `-d`

```text
$ javac -d out @empty.args
javac: no source files ...                  # exit 2
$ javac -d missing-dir src/A.java
javac: directory not found: missing-dir     # exit 2
```

两条都长得像 harness 事故；`sources = 0` 的单元必须绕开 javac，`-d` 必须预建。

## 参考

- [map #73](https://github.com/sodekim/kurisu/issues/73)、票 [#79](https://github.com/sodekim/kurisu/issues/79)、研究票 [#78](https://github.com/sodekim/kurisu/issues/78)
- `docs/research/v03-javac-gate.md`（分支 `research/v03-javac-gate`，commit `3e2efd5`）
- [ADR 0014](./0014-input-unit-model.md) / [0015](./0015-output-unit-local-anon.md) / [0017](./0017-multi-class-error-isolation.md) / [0019](./0019-recompile-contract.md) / [0026](./0026-t2-unit-baseline-ratchet.md)
- JDK 8 源码：`com/sun/tools/javac/main/{Main,JavaCompiler,CommandLine,Option}.java`、`util/{Log,RawDiagnosticFormatter,AbstractDiagnosticFormatter,BasicDiagnosticFormatter}.java`
- [`javax.tools.JavaCompiler`](https://docs.oracle.com/javase/8/docs/api/javax/tools/JavaCompiler.html)、[`javax.tools.Diagnostic`](https://docs.oracle.com/javase/8/docs/api/javax/tools/Diagnostic.html)
- `tests/t2.rs`、`tests/t0_units.rs`（`recompile_gate`）、`corpus/baseline.toml`、`corpus/MANIFEST.toml`
