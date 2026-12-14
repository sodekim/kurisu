# javac 整树编译门：调用契约、错误分类与 T2 落点

> 票：[#78 javac 整树编译门的错误分类与稳定性](https://github.com/sodekim/kurisu/issues/78)（map [#73](https://github.com/sodekim/kurisu/issues/73)）
> 分支：`research/v03-javac-gate` · 日期：2026-12-14 · 基线：`main@cac8765`
> 环境：Windows x64（codepage 936，`user.language=zh`），Temurin `javac 1.8.0_504` 与 `javac 25.0.5`（mise 管理），JDK 自带 `src.zip` 与 `lib/tools.jar`；全部实验命令与输出见 §7。
> 范围：**只**覆盖 #78 的四个问题——调用契约、错误行解析与错误族、统计口径、T2 集成成本。不碰 map 的 Out of scope（CLI `--verify`、增量重编译、语料扩展、Java 9+ 输出）。

## 结论

1. **调用契约里决定成败的不是 `-source/-target`，而是三条“看不见”的开关**：`-Xmaxerrs 0`（否则默认 100 条后**静默截断**，13k 树上只覆盖 78/1,100 个带错文件）、`-J-Dfile.encoding=UTF-8` + `-J-Dstdout.encoding=UTF-8` + `-J-Dstderr.encoding=UTF-8`（否则诊断里的源码 echo 是 GBK 字节，UTF-8 解析器直接坏掉；JDK 25 单独设 `file.encoding` **无效**）、以及 `@argfile` 的字符集必须与 `file.encoding` 一致（不一致时是 `exit 2` 的 CMDERR，看起来像 harness 崩了而不是代码坏了）。三条都在 §1。

2. **退出码不是文档契约，只能从源码读**：`0/1/2/3/4 = OK/ERROR/CMDERR/SYSERR/ABNORMAL`（`Main.java:91-107`，JDK 8 与 25 逐字相同）。0、1、2、3、4 **五个码全部实测复现**（4 的复现方式是“把 `-J` 写进 argfile”：JDK 8 抛 `AssertionError` → 4，JDK 25 是 `invalid flag` → 2）。门必须把 `2/3/4` 当 **harness 事故**、把 `1` 当**代码缺陷**分开报，否则 `javac: directory not found`（`-d` 不存在，JDK 8 独有）会被读成“输出不可编译”。**§1.2**

3. **`-XDrawDiagnostics` 给出跨版本稳定的 `compiler.err.*` key，但它只打印 basename**（`RawDiagnosticFormatter` 走 `formatSource(d, false, …)` → `getShortName()`），13k 棵树里 `java/util/Date.java` 与 `java/sql/Date.java` 会变成两行一模一样的 `Date.java:2:38:`。**它不能作为整树门的主通道**，只能在单文件/单包窗口里用。§2.2

4. **统计口径被 javac 的 `should-stop-policy-if-error = INIT` 切成两个不相交的区制**：树里只要有 ≥1 条解析错误，javac 在 PARSE 轮结束就停（`JavaCompiler.java:424-433`、`559-562`），**一条语义诊断都不发**；实测 13,000 个文件（1,100 语法错 + 500 语义错）只报出 1,362 条、全部是 `expected/not.stmt/illegal.start.of.expr`，500 个语义错文件一条都没有。反过来把 1,100 个语法错文件从源列表里拿掉，那 500 个文件立刻以 `cannot find symbol` 级联出 1,376 条。**所以“错误数”在区制切换时会跳变，ratchet 不能把它当单调量**。§3.1

5. **错误族只能用 `compiler.err.*` key 标识，不能用文案**：同一个 key 的中文文案在 8 与 25 之间就不同（`premature.eof`：`解析时已到达文件结尾` → `进行语法分析时已到达文件结尾`），英文文案相同但 key 可换（同一段非法代码 8 发 `compiler.err.expected: :`、25 发 `compiler.err.expected2: :, ->`；8 独有 `expected3`、25 新增 `dot.class.expected`、`expected4`）。8 有 323 个 `compiler.err.*` key、25 有 511、交集 283。**§2.5/§2.6**

6. **`javax.tools` 才是主通道**：一个 ~60 行的 Java 探针（`DiagnosticCollector`）在同一次编译里同时给出**完整路径 + 行 + 列 + kind + key**，实测与 CLI 的诊断**逐条等量**（13k 树 1,362 = 1,362；20 文件集 24 = 24；25 上 20 = 20），耗时 1.96s vs CLI 3.49s，峰值 210MB。两个坑：`Diagnostic.getMessage(Locale)` **不覆盖** JVM 默认 locale（要 `-Duser.language=en` 或 `Locale.setDefault`），且默认 `-Xmaxerrs` 100 同样生效（不传就静默截到 100）。§3.4

7. **T2 集成成本很低、但与既有 ADR 冲突**：ADR 0019 §6 与 ADR 0026 都写着“T2 不重编译”，map #73 又要求整树编译门放 T2。`tests/t2.rs` 的 unit 子进程已经把 `out1` 树写好了，重编译只需在 `out1` 上多跑一个进程；更要紧的是 `[timing].peak_rss_kb` 是 unit 子进程自己的 HWM（`peak_rss_kb()` 读 `GetCurrentProcess`），**javac 必须以子进程、不能以 in-process API 跑在 unit 子进程里**，否则 T2 的 RSS 历史被污染。落点：`tests/support/javac_gate/`（新模块，复用 `support::javac8()`）+ `[compile]` 子表 + schema 3 + 修订 ADR 0019 §6 / ADR 0026 §1/§4。§4

8. **不需要新的 T4 层**。门的输入（输出树）、生命周期（单元子进程）、基线形状（每单元一表）都与 T2 完全重合，另起一层要复制语料清单、看门狗、ratchet 三样东西；代价是 10 个单元各多一个进程（实测最大单元 ~3.5s / ~115MB），远小于 T2 现有的一次双跑。

## 0. 方法与一手来源

### 0.1 一手来源

| 类别 | 来源 | 用途 |
| --- | --- | --- |
| 编译器行为 | JDK 8 / JDK 25 的 `src.zip`：`com/sun/tools/javac/{main/Main.java, main/JavaCompiler.java, main/CommandLine.java, main/Option.java, util/Log.java, util/RawDiagnosticFormatter.java, util/AbstractDiagnosticFormatter.java, util/BasicDiagnosticFormatter.java}` | 退出码、`-Xmaxerrs` 默认值与解析、argfile 语法、诊断格式器、`should-stop` 策略 |
| 诊断 key 全集 | 装在机器上的两个 JDK 里的 `com.sun.tools.javac.resources.compiler` `ListResourceBundle`（`ResourceBundle.keySet()` 反射读出，JDK 8 走 `lib/tools.jar`、25 走 `--add-exports jdk.compiler/com.sun.tools.javac.resources=ALL-UNNAMED`），并与上游 (`langtools` 与 `src/jdk.compiler`) 的 `resources/compiler.properties` 对照 | 323 vs 511 vs 283 的 key 差集；`compiler.err.expected{,2,3,4}` 的模板 |
| 工具文档 | `javac -help` / `javac -X`（两个 JDK 的实机输出）；[javac 8 tools 文档](https://docs.oracle.com/javase/8/docs/technotes/tools/windows/javac.html)；[javac 25 man page](https://docs.oracle.com/en/java/javase/25/docs/specs/man/javac.html) | 选项语义、`@argfile` 里禁 `-J`、`-encoding` 缺省用平台转换器 |
| 平台事实 | [JEP 400](https://openjdk.org/jeps/400)（JDK 18 起 `file.encoding` 缺省 UTF-8）、[JEP 247](https://openjdk.org/jeps/247)（JDK 9 起 `--release`） | 解释 8/25 的编码与 flag 分歧 |
| API | [`javax.tools.Diagnostic`](https://docs.oracle.com/javase/8/docs/api/javax/tools/Diagnostic.html)、[`javax.tools.JavaCompiler`](https://docs.oracle.com/javase/8/docs/api/javax/tools/JavaCompiler.html) | `getCode()/getKind()/getLineNumber()/getColumnNumber()` 的契约位 |
| 本地实测 | §7 | 每条行为断言都有实机输出 |

`src.zip` 行号与上游 `openjdk/jdk8u@master`、`openjdk/jdk@master` 对应文件的行号**逐行一致**（8 个文件逐一核对过），本文行号两边都成立。

### 0.2 实验方法

四个窗口，全部在一次性临时目录里（本机为 `%TEMP%\jg`），不进仓库：

- **W1 微型集**（20 个文件，一文件一个缺陷族）：退出码、错误行形状、`-Xmaxerrs`、key 差异、locale、`-XDrawDiagnostics`。
- **W2 形态集**（5 个文件，模拟 kurisu 的真实缺陷形态：`for` 初始化器混排、数组描述符当类型、`new byte[1][][0]`、`.1`）。
- **W3 合成大树**（13,000 文件 / 260 包 × 50 类，1,100 个语法错 + 500 个语义错，布局与规模对齐 `rt` 的 12,980）：时间、峰值 RSS、截断、级联。
- **W4 API 探针**（`GateProbe.java`，60 行，`DiagnosticCollector` + TSV 输出），与 W1/W3 的 CLI 结果逐条对表。

峰值 RSS 用一个轮询 `K32GetProcessMemoryInfo(...).PeakWorkingSetSize` 的 Python 包装测（与 `tests/t2.rs` 的 Windows 实现同一个 API）。

### 0.3 限制

- W3 是合成树，不是 `rt` 的真实输出树：能给出**量级**与**区制**结论，不能代替 v0.3 首次全量运行的真实数字。
- 只测了 Windows。Linux 侧的差异按源码推断并标了“未实测”（§4.5），首次 Linux CI 运行要复核。
- 没有测 `-proc:only`、注解处理器、`module-info`、`--release` 之外的 `-target` 组合；这些不在 v0.3 支持面内。

## 1. javac 调用契约

### 1.1 选项表

ADR 0019 §2 的 canonical 形态是 v0.2 的契约位，本文**不改**它，只补 v0.3 整树门需要的三处，并把原本标成“harness 自由位”的 locale 升为**必须**：

```text
cd <out-tree> && javac \
  -J-Duser.language=en -J-Duser.country=US \
  -J-Dfile.encoding=UTF-8 -J-Dstdout.encoding=UTF-8 -J-Dstderr.encoding=UTF-8 \
  -XDshowSource=false \
  -Xmaxerrs 0 \
  -encoding UTF-8 -source 8 -target 8 -proc:none -implicit:none \
  -sourcepath <empty-dir> -d <fresh-classes-dir> -cp <deps...> @<sources.args>
```

| 项 | 规则 | JDK 8 | JDK 25 | 依据 |
| --- | --- | --- | --- | --- |
| 调用次数 | 一次收全部 `.java` | 不变 | 不变 | ADR 0019 §1 |
| `-d` | 本次新建空目录 | **目录不存在即 `exit 2`**（`javac: directory not found`） | 目录不存在也接受，写入时才建；不建也不报错 | §7.2 |
| `-encoding UTF-8` | 必须 | 同 | 同 | `javac -help`：`Specify character encoding used by source files` |
| `-source 8 -target 8` | 硬门用这个 | 静默接受 | 额外 4 条 `[options]` warning（bootstrap class path 未设、source/target 过时） | §7.3 |
| `--release 8` | 软轴用这个 | **不支持**（`invalid flag`） | 语义正确的形态；出 3 条过时 warning | JEP 247；§7.3 |
| `-proc:none` | 必须 | 同 | 同 | ADR 0019 §2 |
| `-implicit:none` | 必须 | 同 | 同 | ADR 0019 §2；`javac -help` |
| `-sourcepath <empty>` | 必须；这是硬失败来源 | 同 | 同 | ADR 0019 §2 实测 |
| `-cp` | 只放外部依赖 | 同 | 同 | ADR 0019 §3 |
| `@argfile` | 大输出树必须 | 支持，`StreamTokenizer` + `FileReader`；**`-J` 不能写在里面**（写了会 `AssertionError` → **`exit 4`**） | 支持；`-J` 写进去是 `invalid flag` → `exit 2` | `CommandLine.java:58-90`、`Main.java`（`the -J flag should be caught by the launcher`）；javac 8 文档 “The -J options are not allowed in these files” |
| `-Xmaxerrs 0` | **必须**：`n <= 0` 即无上限 | 同 | 同 | `Log.java:271-281`（`n <= 0 ? Integer.MAX_VALUE : n`） |
| `-J-Duser.language=en` | 必须 | 必须（默认 zh） | 必须 | §1.4 |
| `-J-Dfile.encoding=UTF-8` | 必须 | **必需**（PrintStream 用它） | 无害（默认已 UTF-8） | §1.4 |
| `-J-Dstdout.encoding` / `-J-Dstderr.encoding` | 必须 | 未知属性，忽略 | **必需**（`file.encoding` 不再管 PrintStream） | §1.4 |
| `-XDshowSource=false` | 硬门建议 | **生效**，诊断变单行 | **被忽略** | §2.2 |
| `-nowarn` | 软轴建议 | 生效 | 生效（等价 `-Xlint:-options`） | §7.3 |
| 源文件顺序 | 按字节序 | 影响诊断**顺序**，不影响多重集 | 同 | §2.4 |
| cwd | 输出树根，argfile 用相对 `/` 路径 | 同 | 同 | §2.3 |

两条推论：

- **`-d` 必须由 harness 预建**。ADR 0019 §2 已经写了“本次新建的空目录”，但 JDK 8 的失败形态是 `exit 2` 而不是 `exit 1`，落在“harness 事故”桶里（§1.2），必须显式 `create_dir_all`。
- **`-Xmaxerrs 0` 要写进契约表**。ADR 0019 §2 把它留在“harness 自由位”，但默认值 100 是**静默**截断（JDK 8 连标记行都不发），实测 13k 树只覆盖 78/1,100 个带错文件。这已经不是“自由”，是口径本身。

### 1.2 退出码

退出码在 javac 文档里**不承诺**（javac 8 tools 文档没有 “Exit Codes” 小节，`-help` 也不印），唯一的一手来源是 `Main.Result`：

```java
// com/sun/tools/javac/main/Main.java:91-96（JDK 8 与 25 逐字相同）
public enum Result {
    OK(0),        // Compilation completed with no errors.
    ERROR(1),     // Completed but reported errors.
    CMDERR(2),    // Bad command-line arguments
    SYSERR(3),    // System error or resource exhaustion.
    ABNORMAL(4);  // Compiler terminated abnormally
```

映射到 catch 块（`Main.java:539-565`）：`IOException`/`OutOfMemoryError`/`StackOverflowError`/`FatalError`/`AnnotationProcessingError` → `SYSERR(3)`；意外 `Throwable` → `ABNORMAL(4)`，且**如果已经报过错，连 `bugMessage` 都不打**（`if (comp == null || comp.errorCount() == 0 …) bugMessage(ex); return Result.ABNORMAL;`）——即 4 可以是**完全静默**的。命令行解析失败 → `CMDERR(2)`。

4 的一个**可复现**路径：把 `-J` 写进 argfile。JDK 8 的 `Option.J` 只“为自己文档化”，实际由 launcher 实现（源码注释：`This option exists only for the purpose of documenting itself. It's actually implemented by the launcher.`），它的 `process` 直接 `throw new AssertionError("the -J flag should be caught by the launcher.")`（`Option.java:328-333`）—— argfile 展开了但 launcher 已经不在了，于是落到 `Throwable` 分支 → `exit 4`（§7.2）。这也是“`-J` 只能出现在命令行”的硬理由。

实测复现（§7.2）：

| 场景 | 退出码 |
| --- | --- |
| 全部通过 | 0 |
| 有编译错误 | 1 |
| `-d` 目录不存在（JDK 8） | 2 |
| argfile 字符集与 `file.encoding` 不符（`javac: file not found: pkg\?\.java`） | 2 |
| 源文件不存在（`src/q/*.java` 没展开） | 2 |
| `-J-Xmx16m` 编译 13k 文件（OOM） | 3 |
| `-J-Duser.language=en` 写进 argfile | **4**（JDK 8，`AssertionError: the -J flag should be caught by the launcher`）/ 2（JDK 25，`invalid flag`） |
| 打开 `-XDshouldStopPolicyIfError=GENERATE` 后编译带解析错误的树 | **3**（`Fatal Error: Unable to find method byteValue`） |

最后一行是**别去增强错后行为**的实证：把 `should-stop` 推到 `GENERATE` 让 javac 在带错的树上继续跑，JDK 8 会以 `FatalError` 收场。整树门只能在 javac 自己的停止策略下工作。

**门的判据**：`exit == 0` ⇒ 无错误；`exit == 1` ⇒ 有错误、按 §3 统计；`2/3/4` ⇒ harness 事故，硬失败并打印完整命令行 + 末尾 stderr。v0.2 的 `recompile_gate`（`tests/t0_units.rs:534`）现在只断言 `status.success()`，T2 要换成这个三分。

### 1.3 JDK 8 与 JDK 25 的可执行差异

| 项 | JDK 8 | JDK 25 | 影响的契约位 |
| --- | --- | --- | --- |
| `--release` | 不支持 | 支持 | 硬门只能用 `-source/-target`；软轴用 `--release` |
| `-source 8 -target 8` | 无 warning | 4 条 `[options]` warning | 软轴必须 `-nowarn`（或 `-Xlint:-options`），否则 stderr 混进非错误行 |
| `-d` 不存在 | `exit 2` | 静默通过 | harness 预建目录 |
| `-XDshowSource=false` / `-XDdiags=short,-source` | 生效 | 被忽略 | 8 的诊断可以单行，25 不行 |
| `-XDdiagsFormat=…` | 生效（`%c` 出列号） | 需 `-XDdiags.legacy`，且 `%p` 被丢 | 不作为契约 |
| `should-stop` 隐藏开关拼写 | `-XDshouldStopPolicyIfError` | `-XDshould-stop.ifError` | 不作为契约 |
| 截断标记行 | 无 | `only showing the first N errors, of M total; use -Xmaxerrs …`（`compiler.misc.count.error.recompile`） | 软轴可以据此判截断；硬门不可以 |
| `javac -help` 输出流 | **stderr** | stdout | 版本探测别读错流 |
| 诊断解析阶段 | 见 §3.1 | 同机制，收敛更少（W1：24 → 20 条） | 语料数字不可跨轴比较 |
| `-Xmaxerrs 0` | 无上限 | 无上限 | 同 |

`-XD*` 系列一律**不进契约**：两个 JDK 的拼写、生效范围、是否被 `RichDiagnosticFormatter` 吃掉都不一样，写进门的调用参数等于把门绑死在某个 patch 版本上。

### 1.4 locale 与编码

**locale**：默认 `user.language=zh`（本机）。不加 `-J-Duser.language=en` 时诊断是中文——这本身不是问题，问题是**文案会跨版本漂移**（同一个 `compiler.err.premature.eof`：8 是 `解析时已到达文件结尾`、25 是 `进行语法分析时已到达文件结尾`，§7.5）。固定英文是为了让 humans 读日志，**不**是为了让机器识别错误族。加 `-J-Duser.country=US` 是为了避开 `user.country=CN` 时可能选到 `en_CN` 分支（实测英文已够，但多这一个属性零成本）。

**编码**：这里是最容易踩的一条。

| 配置 | JDK 8 诊断里源码 echo 的字节 | JDK 25 |
| --- | --- | --- |
| 默认 | GBK（`int \261\344\301\277 = ;`） | GBK（`stdout.encoding=GBK`，即使 `file.encoding=UTF-8`） |
| 只 `-J-Dfile.encoding=UTF-8` | UTF-8 正确 | **仍是 GBK** |
| 三个属性全给 | UTF-8 正确 | UTF-8 正确 |

`file.encoding` 在 8 上就是 PrintStream 的字符集，所以设它有效；JEP 400 之后 25 的 `file.encoding` 缺省已是 UTF-8，但**标准流编码由 `stdout.encoding`/`stderr.encoding` 决定**（实测 `stdout.encoding = GBK`），必须单独设。三属性并给的写法在两个版本上都成立（8 忽略不认识的两个）。

诊断里的非 ASCII 不是理论风险：javac 每条错误都会 echo 出错那一行源码（`AbstractDiagnosticFormatter.formatSourceLine`），只要该行含非 ASCII，GBK 字节就会进入 stderr。kurisu 的输出树里，字符串常量、注释、非 ASCII 标识符都会命中。

**`@argfile` 的字符集**跟着 `file.encoding` 走（JDK 8 `CommandLine.loadCmdFile` 用 `new FileReader(name)`，即平台默认字符集；25 同源实现）。实测：UTF-8 argfile + 默认 GBK 解码 → `javac: file not found: pkg\?\.java`、`exit 2`；GBK argfile + `file.encoding=UTF-8` → 同样 `exit 2`。**两者必须同源**：我们既然已经把 `file.encoding` 钉死在 UTF-8，argfile 就用 UTF-8 写，JDK 25 缺省也是 UTF-8，两边一致。argfile 语法（`CommandLine.java:58-90`）：`#` 起注释、`"`/`'` 可引、空白分隔，`@@` 转义字面 `@`。

> 注意 JDK 8 的 `wordChars(' ', 255)` 只把 U+0020–U+00FF 当 word 字符。非 ASCII 路径能正常工作，靠的是“解码后逐字符仍被当普通字符且不切分”这一实现细节；**能跑通不等于有保证**。若 v0.3 输出树里出现非 ASCII 类名，argfile 要按 §7.6 的实测结果复核一次。

> 额外一条硬约束：`-J` 系列**只能**出现在命令行，不能进 argfile（§1.2 的 exit 4）。所以 `compile_gate` 写 argfile 时只写源文件路径，所有选项（含 `-J-D…`）留在 `Command` 的参数上。

## 2. 错误输出解析

### 2.1 三种输出形态

| 形态 | 命令 | 一行长什么样 | 有没有路径 | 有没有 key |
| --- | --- | --- | --- | --- |
| 默认 | （无） | `src\p\A.java:4: error: ';' expected` | 有（盘符/目录都在） | 无（本地化文案） |
| `-XDrawDiagnostics` | 隐藏开关 | `A.java:4:18: compiler.err.expected: ';'` | **只有 basename** | 有 |
| `-XDdiagsFormat=…` | 隐藏开关 | `src\p\A.java:4:18:error: ';' expected` | 有（`%f`） | 无 |

默认形态的格式串是 `%f:%l:%_%p%L%m`（`BasicDiagnosticFormatter.java:283`），其中 `%p` 是 `error: ` 前缀，`%L` 是 lint 类别（不是源码行——源码 echo 是 `addSourceLineIfNeeded` 在格式化器外面追加的，`BasicDiagnosticFormatter.java:133-146`，`displaySource` 恒真）。所以：

- 默认形态**每条错误占 2 行**（消息 + echo），语义错误还有 `symbol:`/`location:` 缩进细节行，**占 4–6 行**（§7.7：13k 的树在 JDK 25 上是 4,087 行 stderr / 1,362 条诊断）。
- `-XDshowSource=false` 能在 8 上把它压成 1 行/条（实测 1,362 行 = 1,362 条 + footer），**25 上无效**。
- `-Xdiags:compact` 压不掉 echo（实测与默认逐字节相同，因为 `-Xdiags:` 只往 `diags=` 里塞 `compact`，而 `AbstractDiagnosticFormatter` 只认 `short` / `-source`）。

### 2.2 `-XDrawDiagnostics` 的 basename 陷阱

`RawDiagnosticFormatter.formatDiagnostic` 调 `formatSource(d, false, null)`（`RawDiagnosticFormatter.java:69`），`AbstractDiagnosticFormatter.formatSource(…, fullname=false, …)` 走 `BaseFileObject.getShortName()`（`AbstractDiagnosticFormatter.java:139-149`），**目录部分被丢掉**。JDK 25 的实现逐字相同（`RawDiagnosticFormatter.java:103`）。

实测（§7.8）：

```text
$ (cd tree && javac -XDrawDiagnostics … @sources.args)   # pa/A.java 与 pb/A.java 各一个错
A.java:2:38: compiler.err.expected: ';'
A.java:2:38: compiler.err.expected: ';'
2 errors
```

两行完全一致，**不可能把它们分回 `pa/A.java` 与 `pb/A.java`**。`rt` 的输出树里同 basename 跨包是常态（`java/util/Date.java` 与 `java/sql/Date.java`），所以 `-XDrawDiagnostics` 不能做整树门的主通道。它在单文件/单包窗口、以及“这个 key 到底叫什么”的取证场景里仍然是最方便的工具（这也是本文 §2.5 的取证手段）。

顺带说明它为什么仍然值得引用：该类的 javadoc 自称 “provides a standardized, localize-independent implementation of a diagnostic formatter; as such, this formatter is best suited for testing purposes”（`RawDiagnosticFormatter.java:41-45`）——**这是 javac 自己承认的“给测试用”的形态**，只是它牺牲了路径。

### 2.3 路径形态

诊断里的文件名字段就是 javac 内部 `JavaFileObject.getName()`：

- 传入什么就回显什么，**但分隔符被换成平台分隔符**：传 `src/p/A.java`，Windows 上回显 `src\p\A.java`（§7.1）。
- 因此 **Windows 与 Linux 的 stderr 不可能逐字节一致**；要跨平台可比，只有两条路：
  1. 解析时归一（`\` → `/`）后比较；
  2. 干脆不解析文本（§3.4 的 API 路线）。

**建议把 cwd 设成输出树根、argfile 里写相对路径**（`pa/A.java`）。理由：13k 条绝对路径 `C:\…\target\t2\rt\out1\java\awt\…` 会把 stderr 撑大一个量级；相对路径让日志与 baseline 的 `first` 字段都短且可读；且相对路径里的 `:` 只可能出现在盘符，归一后不会有歧义。实测 `cwd=tree` + 相对 argfile 得到 `pa\A.java:2: error: …`（§7.8）。

### 2.4 诊断的顺序、去重与多重集

- **顺序**：同一输入顺序两次运行，输出逐字节相同（实测 `cmp` 相同）；**argfile 顺序一变，输出顺序就变**（`tac` 后 `cmp` 不同），但**多重集不变**。所以聚合必须自己排序：`(文件字节序, 行, 列, key)`。
- **文件内不保证按列排**：JDK 25 在同一个文件里先报 `2:55 illegal.start.of.type` 再报 `2:53 not.stmt`（§7.9）。不能假设单调。
- **去重**：`Log.shouldReport(file, pos)` 用 `(文件, 位置)` 做集合，**同一个 (文件,pos) 只报一次**（`Log.java:434-442`）。所以“错误数”本质是“不同出错位置的个数”，不是“不同原因的个数”。这一点写进 baseline 的注释，免得后来人对不上号。
- footer `<n> errors` / `<n> warnings` 是 `compiler.misc.count.error{.plural}`，可用；但**它等于打印条数**，在截断时是上界而不是真值（§3.2）。

### 2.5 错误族：用 key，不用文案

`-XDrawDiagnostics` 与 `Diagnostic.getCode()` 给出同一个标识符（`compiler.err.expected`），它的模板在 `compiler.properties` 里：

```properties
compiler.err.expected={0} expected
compiler.err.expected2={0} or {1} expected
compiler.err.expected3={0}, {1}, or {2} expected
compiler.err.expected4={0}, {1}, {2}, or {3} expected
```

即 **“期望什么 token”不在 key 里，在参数里**。key 只区分“几个候选 token”，参数才是 `';'` / `')'` / `<identifier>` / `:` / `'->'`。注意两种形态对同一个参数用的名字不同：raw 形态印 `token.identifier`，英文文案印 `<identifier>`（§7.9 的 `expected: token.identifier` 就是 `<identifier> expected`）。因此：

- **族的第一层 = key**（稳定、可机读）；
- **族的第二层 = key 的 token 参数**，只在 `expected{,2,3,4}` 这几族上需要，来源是文案里 ` expected` 之前的部分（英文固定后缀，可直接切）。

v0.3 已知的四类缺陷在 javac 侧的形状（W2 实测，§7.9）：

| kurisu 缺陷 | javac key | token 参数 | 备注 |
| --- | --- | --- | --- |
| `for` 初始化器多声明/赋值混排（`for (int i = 0, int j = 0; …)`） | `compiler.err.expected` | `<identifier>` | 后续级联 `not.stmt`、`expected ')'`、`expected ';'` |
| 同上，`for (i = 0, int j = 1; …)` | `compiler.err.expected` + `dot.class.expected` | `<identifier>` | 8 还会补一条 `expected3: class, interface, enum` |
| 数组描述符当类型（`[Ljava/lang/String; a = null;`） | `compiler.err.illegal.start.of.expr` | — | 后随 `not.stmt` |
| 多维数组写错（`new byte[1][][0]`） | `compiler.err.expected` | `']'` | 后随 `illegal.start.of.expr` |
| 匿名类 `$N` 印成 `.N`（`o.1 = null;`） | `compiler.err.not.stmt` + `expected ';'` | — | **没有专属 key**：`.N` 的形态与普通垃圾表达式无法区分，只能靠位置/上下文判 |

最后一行是给 spec 的硬信息：匿名类编号被印成 `.N` 这类缺陷**没有独立错误族**，它在统计上和在 G3 的验收里都不能靠“某族归零”来证明，只能靠逐类 verdict 或 T1 golden。

### 2.6 跨 JDK 稳定性

用装在机器上的两个 JDK 的 `compiler` bundle 做 key 全集对比（§0.1）：

```text
compiler.err.* keys   JDK 8.0.504: 323
                      JDK 25.0.5:  511
                      交集:         283   (8 独有 40, 25 独有 228)
```

8 独有的 40 个里 19 个是 `*.not.supported.in.source`（source 级别闸门，25 不再用这条路）；25 独有的 228 个以模块/密封/record/pattern 相关为主。

**key 存在 ≠ 会发**：`expected2`、`expected3`、`dot.class.expected` 在**两个** `compiler.properties` 里都有，但同一段非法代码 8 发 `expected: :`、25 发 `expected2: :, ->`；8 发 `expected3: class, interface, enum`、25 不发。也就是说**语法错误恢复路径变了，映射到哪个 key 也变了**。

W1 的 20 个缺陷族在 8/25 上的对照（§7.9）：

| 维度 | 稳定？ | 证据 |
| --- | --- | --- |
| 五个主族的 key | **稳定** | `expected`、`not.stmt`、`illegal.start.of.expr`、`illegal.start.of.type`、`premature.eof` 两边都在 |
| 同一条错误的 (文件, 行, 列, key) | **大体稳定** | W3 的 13,000 文件树在 8 与 25 上 `(file,line,col,code)` 集合 **diff 为空**（1,362 条逐一相同） |
| 错误**条数** | **不稳定** | W1：8 报 24 条、25 报 20 条（恢复粒度不同） |
| 族间边界 | **不稳定** | `expected` vs `expected2`；8 的 `expected3` 在 25 上消失 |
| 文案 | **不稳定** | 中文 `premature.eof` 文案变了；英文文案本次一致，但 `compiler.properties` 无兼容承诺 |

结论写进 spec：**硬门（JDK 8）的数字进 baseline 并 ratchet；软轴（JDK 25）只跑、只打印、只断言“没有 harness 事故”，数字绝对不与硬门比较**。软轴真正能抓的是“某个 key 在 25 上根本不存在了”“输出在 25 上炸出 exit 2/3”这类**结构性**回归，而不是计数。

## 3. 统计口径

### 3.1 两个不相交的区制（本文最重要的一条）

`should-stop` 的默认策略是 `CompileState.INIT`：

```java
// JavaCompiler.java:424-433
shouldStopPolicyIfError =
    options.isSet("shouldStopPolicy")      ? … : CompileState.INIT;   // 8
shouldStopPolicyIfNoError = CompileState.GENERATE;

// JavaCompiler.java:559-562
CompileState shouldStopPolicy = (errorCount() > 0 || unrecoverableError())
    ? shouldStopPolicyIfError : shouldStopPolicyIfNoError;
return cs.isAfter(shouldStopPolicy);
```

`CompileState` 的序是 `INIT < PARSE < ENTER < PROCESS < ATTR < FLOW < … < GENERATE`，所以“有错时停在 INIT 之后”的含义是：**当前这一轮结束就停**。于是：

- **区制 A（树里解析干净）**：PARSE→ENTER→ATTR→……，语义诊断照常发，级联照常算；第一次出错后停在 ATTR（`ATTR.isAfter(INIT)`），所以 **FLOW 阶段的诊断（`missing return`、`unreachable statement`）永远看不到**，只要树里还有一条 ATTR 错误。
- **区制 B（树里 ≥1 条解析错误）**：PARSE 轮一结束就停，**ATTR 根本不跑**。此时诊断只有 PARSE/ENTER 阶段的 key。
- **区制 A 里还有一层“ENTER 先行”**：`cannot find symbol` 一类由符号解析报出的错误跑在 ENTER（早于 ATTR），它们一旦出现，ATTR 同样不跑。所以 `symbol` 桶会遮住 `semantic` 桶，就像解析错误遮住一切一样。实测见 §3.3。

实测（§7.7）：

```text
# 13,000 文件（1,100 语法错 + 500 语义错），-Xmaxerrs 0
1,362 errors：compiler.err.expected 544 / not.stmt 544 / illegal.start.of.expr 274
带错文件：1,100 —— 正好是那 1,100 个语法错文件，500 个语义错文件一条诊断都没有

# 把 13,000 里的 1,100 个语法错文件从源列表拿掉（11,400 文件，行为保持不变的那 500 个语义错文件仍在）
1,376 errors，全部是 cannot find symbol —— 缺的是被拿掉的那 1,100 个类
```

两条给 spec 的推论：

1. **v0.3 的起点在区制 B**（map：`rt` 1,095 个带错文件 / 12,840 条错误，全部落在这五个 key 上）。所以 **G1–G4 修解析族期间，语义错误数恒为 0**，看不到任何“类型不对”的缺陷。
2. **修完 G2/G3/G4、树变解析干净的那一次运行，会从区制 B 翻到区制 A，语义错误与级联一次性冒出来**。这不是回归，是门第一次能看见它们。baseline 的 `stage` 字段就是为这次翻面准备的（§4.3），翻面必须走“重签 + 人工评审”，不能让它把 ratchet 撞红。

### 3.2 `-Xmaxerrs`

- 默认 **100**（`Log.java:291-293` 的 `getDefaultMaxErrors()`），`-Xmaxerrs n` 里 **`n <= 0` 或非法数字 → `Integer.MAX_VALUE`**（`Log.java:271-281`）。`-Xmaxerrs 0` 是唯一的“无上限”写法；写错成 `-Xmaxerrs 1e9` 会**静默**退回 100。
- 截断是**全局**的（一个计数器），不是每文件。实测 13,000 文件 / 1,362 条真实错误，默认上限下只打印 100 条、覆盖 **78 个文件**（§7.4）——`error_files` 会从 1,100 掉到 78，而**退出码不变**。
- 截断标记只有 JDK 25 有（`only showing the first 100 errors, of 1362 total; use -Xmaxerrs …`，`compiler.properties` 的 `compiler.misc.count.error.recompile`，8 的 properties 里没有这个 key），**JDK 8 上完全静默**。
- 因此：`-Xmaxerrs 0` 进契约，`[compile].maxerrors = 0` 进 baseline 做等式自证（防止有人把 flag 删了又看不出来）。

### 3.3 级联

区制 A 里，一个类没编过会让所有引用它的类报 `cannot find symbol`：把 1,100 个语法错文件从源列表里拿掉的那次运行（11,400 文件）里，**1,376 条诊断全部是 `cannot find symbol`**，而那 500 个语义错文件仍然一条未报（它们的是 ATTR 错，被 ENTER 挡住），写出的 class 文件只有 **2** 个。所以：

- `error_files` 里必须区分“自己坏的”和“被连坐的”，否则修好一个类会让数字**下降**得比预期多，看 delta 时会误判。
- 区分办法只有按族：`cant.resolve*` / `doesnt.exist`（`cannot find symbol` / `package … does not exist`）单独一桶，其余算根因。这不是精确的因果分析，但足以把“级联洪水”和“真的修好了”分开。
- T2 的 `-cp` 恒空（ADR 0026 §2），所以 **jackson-databind 这类单元的输出树天然带 `cannot find symbol`**，它们的数量是语料固有下限，不是 G-ticket 要修的东西。§4.6 给了处置方式。

### 3.4 stderr 还是 `javax.tools`

| 维度 | CLI + 文本解析 | `javax.tools` 探针 |
| --- | --- | --- |
| 文件归属 | 绝对/相对路径都有，但要处理 `\`、`:`、空格、多行 echo | `Diagnostic.getSource().getName()`，与 CLI 同形，一条一行 |
| 错误族 | 默认形态只有文案；`-XDrawDiagnostics` 有 key 但丢路径 | `getCode()` 直接给 `compiler.err.*`，且有 `getKind()` 区分 ERROR/WARNING/NOTE |
| locale | 必须 `-J-Duser.language=en`；否则按文案分类彻底不可行 | 必须 `-Duser.language=en`（`getMessage(Locale)` **不覆盖**，实测传 `Locale.ENGLISH` 仍出中文） |
| 截断 | 默认 100，JDK 8 无标记 | 默认同样 100（实测不传 `-Xmaxerrs` 得 100 条），要显式传 |
| 成本 | 0 新语言、0 新进程 | 一个 ~60 行 `.java`（跑前用硬门 JDK 编一次）+ 一个子进程；13k 树 1.96s / 210MB |
| 平台 | Windows 上分隔符与编码都要归一 | 分隔符同样来自 `File.getPath()`，编码不经过控制台 |
| 一致性 | — | 与 CLI **逐条等量**：1,362 = 1,362（W3）、24 = 24（W1@8）、20 = 20（W1@25） |
| 风险 | 文案一变，族分类静默错位 | 依赖 `ToolProvider.getSystemJavaCompiler()` 非 null（JRE 上为 null，要硬失败）；`com.sun.tools.javac` 的内部字段一概不碰 |

**建议：T2 的统计走 API 探针，CLI 的退出码契约留在 T0/T1 的 fixture 上。**理由：语料是 10 个单元、~14k 文件，文本解析的三种失败模式（多行 echo、basename 歧义、文案漂移）每一种都会让 ratchet 变成噪声；而 fixture 侧的 `recompile_gate` 已经在断言“整树一次 javac 退出 0”，CLI 契约没丢。

若否决“新增 Java 探针”，退路是 CLI + 下面这条正则，并接受 §2.2/§2.6 的两个已知失效：

```text
^\s*(?P<path>.+?):(?P<line>\d+):(?:\d+:)?\s*(?:error|warning):\s*(?P<msg>.*)$
```

不可省的配套：`-J-Duser.language=en`、三个编码属性、`-XDshowSource=false`（8 才有）、`-Xmaxerrs 0`、路径归一、只认 `error:`（`warning:`/`note:` 单独计数）。

## 4. T2 集成

### 4.1 成本

W3（13,000 文件）的实测，热缓存：

| 通道 | 墙钟 | 峰值 RSS | 诊断 |
| --- | --- | --- | --- |
| CLI，JDK 8，`-Xmaxerrs 0` | 3.49s | 115MB | 1,362 |
| CLI，JDK 8，默认上限 | 3.38s | 111MB | 100（78 文件） |
| CLI，JDK 25，`--release 8` | 8.92s | 164MB | 1,362（4,087 行 stderr） |
| API 探针，JDK 8 | 2.73s（编译 1.96s） | 210MB | 1,362 |
| API 探针，JDK 25 | 7.82s（编译 2.17s） | 275MB | 1,362 |

冷缓存第一次跑到 **75.9s**（13k 文件刚落盘），同一命令第二次 3.49s——差 20 倍，全部在文件系统/杀软上。这直接决定看门狗怎么设：ADR 0026 §7 的 1800s 单元看门狗对“整单元 + 重编译”仍然够，但**不要**给重编译单独设一个 10–30s 的短超时。

相对 T2 现有开销（每单元双跑 + 一次 CLI census，`target/t2/<unit>/out1,out2,cli`），一个额外进程是噪声级：最大单元 `rt` 约 13k 文件，3.5s / 115MB。

### 4.2 层与 ADR 冲突

必须明说的冲突：**ADR 0019 §6 写着“T2 不重编译”，ADR 0026 的“考虑过的选项”里也明确拒绝了“T2 重编译输出树”**（理由：重编译门属 T0/T1）。map #73 现在要求整树编译门放 T2。

研究结论：**T2 加，但要改 ADR，而不是绕开它**。理由是 v0.2 之后的输入形态变了：

- ADR 0019 §6 拒绝的具体形态是“T2 重编译”在**逐类语料**时代（一个 classfile 一次调用），那时 T2 根本没有“整棵树”，重编译只能是逐文件、与契约不符。ADR 0026 换成单元级输入之后，T2 **已经**在写 `out1` 整棵树（`run_library(&input, &out1)`），重编译的输入天然存在。
- T0/T1 的 fixture 是 21 个（+5 个边缘变体）**人造形状**，覆盖的是“契约位对不对”；语料级的**缺陷族分布**只有 T2 有。map 要的正是后者（G2/G3/G4 的计数）。

建议的修法（给 spec 票）：

1. 修订 **ADR 0019 §6**：改成“T2 不对输出树做重编译**语义断言**（不跑行为 diff、不查身份）；整树可编译性由 T2 作为**计数维度**统计”。
2. 修订 **ADR 0026 §1/§4**：baseline schema 3，每单元增加一个 `[<unit>.compile]` 子表；§3 的分层 ratchet 增加第三类“编译面计数”。
3. 新增 **ADR 0029**（或并入 v0.3 规格 §9.x）承载 §4.3/§4.4 的字段与口径，因为它引入了新的一手事实（`should-stop` 区制、`-Xmaxerrs 0`、API 探针）。

**不新建 T4 层**：门的输入、生命周期、基线形状都与 T2 重合；另起一层要复制语料清单、看门狗、ratchet 三样东西，而收益只是“T2 的语义不变”。

### 4.3 `[compile]` 表

schema 3，每个 corpus 表下挂一个子表（TOML：`[<unit>.compile]`，与现有的 `[<unit>.diag_codes]` 同层同风格）：

```toml
[jdk8_rt.compile]
jdk        = "1.8.0_504"   # 等式：JDK 身份变了必须重签
exit       = 1             # 等式：只允许 0/1；2/3/4 是 harness 事故，不进 baseline
sources    = 12980         # 等式：== [jdk8_rt].files
maxerrors  = 0             # 等式：必须 0（-Xmaxerrs 0），否则 counts 是上界
stage      = "parse"       # 报告：parse | enter | attr | flow（§3.1 的区制）
errors     = 12840         # ratchet ↓
error_files= 1095          # ratchet ↓
syntax_errors   = 12840    # ratchet ↓
syntax_files    = 1095     # ratchet ↓
symbol_errors   = 0        # ratchet ↓
symbol_files    = 0        # ratchet ↓
semantic_errors = 0        # ratchet ↓
semantic_files  = 0        # ratchet ↓
first      = "java/awt/AWTEvent.java:1842:9: compiler.err.expected: ';'"   # 报告（示例值）

[jdk8_rt.compile.codes]        # 报告；sum == errors（数值为示意）
"compiler.err.expected"        = 9812
"compiler.err.not.stmt"        = 2011
"compiler.err.illegal.start.of.expr" = 1017
```

字段定义与恒等式：

| 字段 | 定义 | 类型 |
| --- | --- | --- |
| `jdk` | 执行重编译的 `javac -version` 第三段（`1.8.0_504` / `25.0.5`） | 等式 |
| `exit` | 退出码；`0` ⇒ `errors == 0`，`1` ⇒ `errors > 0`；其他值不写表、直接失败 | 等式 |
| `sources` | 交给 javac 的 `.java` 数（`out1` 树里的全部 `.java`） | 等式，且 `== [unit].files` |
| `maxerrors` | 实际传给 `-Xmaxerrs` 的值 | 等式（= 0） |
| `stage` | 最高跑到的阶段：`syntax_errors > 0` ⇒ `parse`；否则 `symbol_errors + semantic_errors > 0` ⇒ `attr`；否则 `errors == 0` ⇒ `complete`。可选细化：若 `symbol_errors == 0` 且 `semantic_errors` 全落在 FLOW 专有 key（`missing.ret.stmt`、`unreachable.stmt`）上 ⇒ `flow` | 报告 |
| `errors` | `kind == ERROR` 的诊断条数 | ratchet ↓ |
| `error_files` | 至少一条 ERROR 的源文件数 | ratchet ↓ |
| `syntax_*` / `symbol_*` / `semantic_*` | 按 §4.4 的桶：诊断按 key 归桶（`*_errors`），文件按“桶优先级 syntax > symbol > semantic，取最高优先级的那条诊断”归桶（`*_files`），因此 `syntax_files + symbol_files + semantic_files == error_files` | ratchet ↓（每桶） |
| `first` | 按 `(路径字节序, 行, 列)` 排序后的第一条诊断，`路径:行:列: key[: token]` | 报告 |
| `[compile.codes]` | `key → 条数`（只含 ERROR），`sum == errors` | 报告 |

**为什么 `stage` 是报告而不是等式**：§3.1 的翻面是**好事**，把它做成等式会让“修好了 G2”变成一次红色失败。翻面的处置走 ADR 0026 §6 已有的“重签纪律”：`KURISU_T2_UPDATE=1` + 全量 + 人工评审 + delta 表；`stage` 出现在 delta 里就足以让评审者看到“这次从 parse 翻到 attr 了”。

**为什么 `errors` 也 ratchet 而 `stage` 不**：`errors` 在同一个区制内是单调的（修一个缺陷只会让条数下降或不变）；跨区制时会合法上升，靠重签消化。

### 4.4 解析策略

**主通道（推荐）：`javax.tools` 探针**

```text
tests/support/javac_gate/
  probe/GateProbe.java        # 结账用；运行期编译，不 check in .class
  mod.rs                      # Rust 侧：编译探针、起进程、读 TSV、归桶
```

探针契约（TSV，UTF-8，一行一条诊断）：

```text
<file>\t<line>\t<col>\t<kind>\t<code>\t<english-message>
```

Rust 侧：

1. 用 `support::javac8()` 把 `GateProbe.java` 编进 `target/t2/javac_gate/probe/`（一次测试运行编一次；ADR 0024 §6 的“不 check in `.class`”不变）。
2. 用**同一个 JDK 的 `java`**（`support::jdk_tool("java")` / `support::jdk9_javac()` 的同级 `java`）起探针，`-Duser.language=en`，参数 = 契约位 + `-Xmaxerrs 0` + `@argfile`，`-d` 指向新建空目录，cwd = `out1`。
3. 读 TSV → `kind == "ERROR"` 的行 → 归一 `\` 为 `/` → 归桶 → 计数。
4. `ok=false` ⇔ `errors > 0`；探针崩溃/非 0 退出/TSV 缺失 ⇒ harness 事故（等价于 `exit 2/3/4`）。

归桶表（key 前缀，`compiler.err.` 之后）：

| 桶 | key | 备注 |
| --- | --- | --- |
| `syntax` | `expected`、`expected2`、`expected3`、`expected4`、`illegal.start.of.expr`、`illegal.start.of.type`、`illegal.start.of.stmt`、`not.stmt`、`premature.eof`、`dot.class.expected`、`illegal.char`、`unclosed.*`、`orphaned.*`、`else.without.if`、`catch.without.try`、`finally.without.try` | PARSE/ENTER 阶段发出 |
| `symbol` | `cant.resolve`、`cant.resolve.location`、`cant.resolve.args`、`doesnt.exist`、`cant.access`、`package.clashes.*` | 区分“级联/缺 `-cp`”与真缺陷 |
| `semantic` | `prob.found.req`、`cant.apply.symbol`、`missing.ret.stmt`、`unreachable.stmt`、`non-static.*`、`already.defined`、`cant.assign.*`、`incompatible.*` | ATTR/FLOW 阶段 |
| `other` | 其余 | 计入 `errors`，不进三个桶；`stage` 判据里忽略 |

写死桶表的风险：新 key 落到 `other`。缓解：`other` 计数进 `[compile.codes]`（报告项），第一次出现就在 delta 里露头；桶表一字不改 `stage` 语义。

**token 级族（可选，建议放侧车不放 baseline）**

`expected: ';'` vs `expected: <identifier>` 的区别只有 `getMessage(Locale.ENGLISH)` 里有。建议：**baseline 只到 key**（`[compile.codes]`），token 级族写进 `target/t2/compile/<unit>.tsv` 侧车（列：`file, line, col, key, token`，`token` 由 `^(.*) expected$` 切出，非 `expected*` 留空），与 ADR 0026 §1 的 verdict 侧车同构：**不设门、不入 git、每次运行重写**。G2/G3/G4 的验收读侧车，ratchet 读总数。

理由：token 参数在 8↔25 之间也会变（`expected` vs `expected2`），把它钉进 baseline 等于把两个 JDK 的恢复策略钉在一起；侧车不怕漂。

### 4.5 Windows / Linux 差异

| 项 | Windows | Linux | 处置 |
| --- | --- | --- | --- |
| 路径分隔符 | 诊断里总是 `\` | `/` | 归一后再计数/排序 |
| 编码 | 控制台 GBK；`file.encoding`/`stdout.encoding` 默认非 UTF-8 | 缺省 UTF-8（`LANG` 未设时也可能 ASCII） | 三个属性无条件给 |
| 换行 | `\r\n` | `\n` | 逐行解析前 `trim_end_matches(['\r','\n'])` |
| locale | `zh_CN`（本机） | 取决于 CI 镜像 | `-J-Duser.language=en` 无条件给 |
| `-d` 不存在 | JDK 8 直接 `exit 2` | 同（未实测） | harness 预建 |
| 路径长度 | `MAX_PATH` 260；`rt` 输出树里最深路径接近上限 | 无 | 不新增限制：T2 已经在写这些文件；门用 cwd+相对路径，命令行长度不是瓶颈（argfile 才是） |
| 大小写 | 不敏感，`Foo.java`/`foo.java` 静默互覆 | 敏感 | ADR 0019 §7 已覆盖；门侧不要按 basename 建索引 |

### 4.6 与现有模块的接口

- `tests/support/javac_gate/mod.rs`（新模块）：新增 `pub fn compile_gate(out: &Path, javac: &Path, java: &Path, classpath: &[PathBuf]) -> CompileReport`，内部复用 `units::read_tree`（`units.rs:592`，已是 `pub`）；`slash`（`t0_units.rs:466`）目前是测试文件里的私有函数，要提到 `support` 里共用，否则两套 javac 调用会漂。`CompileReport { jdk, exit, sources, maxerrors, stage, errors, error_files, buckets, codes, first }`。
- `tests/support/mod.rs`：`javac8()` / `jdk_tool("java")` 已有；补一个 `javac_version(javac) -> String`（现有 `verify_jdk8` 只断言含 `1.8`，`[compile].jdk` 要完整版本串）。
- `tests/t2.rs`：
  - `struct UnitBaseline` 加 `#[serde(default)] compile: CompileTable`；
  - `run_unit` 在 `check_write_plan` 之后调 `compile_gate(&out1, …)`，**不在** unit 子进程里跑（保 `[timing].peak_rss_kb` 的口径）；
  - `compare_unit` 增加 `compile` 的比较：等式项（`jdk/exit/sources/maxerrors`）+ ratchet 项（`errors/error_files/三个桶`）；
  - `print_unit_lines` / `print_totals` 增加编译面一行（`compile: errors=… files=… syntax=… symbol=… semantic=… stage=…`），总表把 `errors` 求和后打印，**不设绝对值线**（与 ADR 0026 §5 一致）。
- `tests/t0_units.rs` 的 `recompile_gate` 保持“退出 0 才通过”的 fixture 语义不动；把它的 argfile/cwd 写法与新的 `compile_gate` 统一，避免两套 javac 调用漂移。
- 语料侧：`-cp` 恒空（ADR 0026 §2），所以 `symbol` 桶里会长期有 jackson-databind 的固有下限。**不要**为它开白名单或开关；把第一次全量运行的数字签进 baseline，delta 表里注明“语料固有”。

### 4.7 给 spec 的注意事项

1. 门只能给出**下界证明**：javac 在 `INIT` 停止策略下永远看不到 FLOW 之后的诊断，`missing return` 之类只有在 ATTR 全干净时才出现。写 spec 时不要承诺“门的错误数 = 全部语义缺陷数”。
2. 一个类修好可能让 `errors` **上升**（区制 A 里它的引用者开始报 `cannot find symbol`）。delta 表要按桶看，不要只看总数。
3. `rt` 的 12,840 条错误全部在五个 key 上（§3.1），说明**当前出口的缺陷 100% 是解析形状问题**，这反过来是好事：G2/G3/G4 的判据可以只看 `syntax_files`。
4. 未知/新增 key 落到 `other` 桶时，`[compile.codes]` 的 delta 是唯一信号——评审 delta 表时先看有没有新 key。

## 考虑过的选项

- **门放在 T0/T1 而不是 T2。** 被拒。fixture 是 21 个人造形状，语料级的缺陷族分布只有 T2 有；map 要的 G2/G3/G4 计数必须在 10 个单元上量。
- **新建 T4 层专跑重编译。** 被拒。要复制语料清单、看门狗、ratchet 三样；T2 的 `out1` 树已经把输入准备好了，多一层只买到“T2 语义不动”，而那件事改一句 ADR 就够。
- **用 `-XDrawDiagnostics` 做主通道。** 被拒。basename 歧义在 13k 树上不可恢复（§2.2），`Date.java` 这类同 basename 跨包是 `rt` 的常态。
- **用 `-XDdiagsFormat` 自定义格式拿“路径 + 列”。** 被拒。8 上生效、25 上要 `-XDdiags.legacy` 且 `%p` 被丢；隐藏开关写进契约等于把门锁死在某个 patch 版本。
- **`-Xdiags:compact` 压掉多行 echo。** 被拒。实测逐字节等同默认（`compact` 不碰 `DiagnosticPart.SOURCE`）；`-XDshowSource=false` 才是那个开关，且只有 8 有。
- **`-Xmaxerrs 1000000` 代替 `-Xmaxerrs 0`。** 被拒。`0` 是源码定义的“无上限”，任何正数都是魔法常量，且非法数字会**静默**回落到 100。
- **打开 `-XDshouldStopPolicyIfError=GENERATE` 换取更多诊断。** 被拒。JDK 8 在带解析错误的树上直接 `FatalError` → `exit 3`（§1.2）；这不是配置项，是雷。
- **检索 stderr 里的 `errors` footer 判截断。** 被拒。8 上截断完全静默，footer 等于打印条数；`-Xmaxerrs 0` 才能让 footer 有语义。
- **用 `javax.tools` 之外再加一层“CLI 交叉验证”。** 被拒。两遍 javac 换一个已知等价的校验；等价性在实现期用一次 20 文件集对齐即可（本文 §7.4/§7.9 已做）。
- **把 token 级错误族写进 baseline。** 被拒（降级为侧车）。token 参数在 8↔25 之间会换 key（`expected` ↔ `expected2`），钉进 baseline 等于把两个 JDK 的恢复策略焊死。
- **给软轴（JDK 25）一份独立 baseline 并 ratchet。** 被拒。软轴的价值是“结构上还能不能编译”，不是计数；两份 baseline 会让每次改动都要签两次，且 8/25 的条数本来就不等。
- **保留 `-source 8 -target 8` 作为软轴形态。** 被拒。25 上会额外报 bootstrap classpath 与过时 warning，且语义上不如 `--release 8`（JEP 247）。

## 后果

- `javac` 调用在 ADR 0019 §2 的 9 项契约位之外补 5 项（`cwd = 输出树根`、`-Xmaxerrs 0`、三个编码属性、`-J-Duser.language=en`、`-XDshowSource=false`），其中前 4 项是 v0.3 才被证明必要。
- ADR 0019 §6 与 ADR 0026 §1/§4 必须修订；baseline 升 schema 3；`KURISU_T2_UPDATE=1` 的重签纪律多一个“`stage` 翻面”的评审关注点。
- T2 的运行时间增加约一个 javac 进程/单元（最大单元 ~3.5s），RSS 口径不变（重编译在 unit 子进程之外）。
- 第一次“全量 + 重编译”的运行会给出 10 个单元的真实错误族分布，那是 G2/G3/G4 的起点数字；它也会第一次暴露 jackson 一类单元的 `symbol` 固有下限。
- 新增 `tests/support/javac_gate/probe/GateProbe.java`（运行期编译，不入库 `.class`）与 `tests/support/javac_gate/`；T0/T1 的 `recompile_gate` 与它共用 argfile/cwd 写法。
- 软轴（JDK 25）从“可选诊断”变成“门的一个只读通道”：只断言没有 harness 事故，数字只打印。

## 5. 复现要点

```bash
# 版本
javac -version            # 1.8.0_504 (mise: temurin-8.0.504+1)
javac -version            # 25.0.5     (mise: temurin-25.0.5+8.0.LTS)

# 硬门形态（cwd = 输出树根，sources.args 里是相对路径，UTF-8）
javac -J-Duser.language=en -J-Duser.country=US \
      -J-Dfile.encoding=UTF-8 -J-Dstdout.encoding=UTF-8 -J-Dstderr.encoding=UTF-8 \
      -XDshowSource=false -Xmaxerrs 0 \
      -encoding UTF-8 -source 8 -target 8 -proc:none -implicit:none \
      -sourcepath <empty> -d <fresh> @sources.args

# 软轴形态
javac -J-Duser.language=en \
      -J-Dstdout.encoding=UTF-8 -J-Dstderr.encoding=UTF-8 \
      -nowarn -Xmaxerrs 0 \
      -encoding UTF-8 --release 8 -proc:none -implicit:none \
      -sourcepath <empty> -d <fresh> @sources.args

# key 全集（8：tools.jar 在 classpath；25：需要 add-exports）
java -cp .:<JAVA8_HOME>/lib/tools.jar Keys
java --add-exports jdk.compiler/com.sun.tools.javac.resources=ALL-UNNAMED -cp . Keys

# API 探针（探针输出 TSV；Java 侧必须 -Duser.language=en）
java -Duser.language=en -cp <probe> GateProbe <out.tsv> <sources.args> <javac options…>
```

## 6. 参考

- 票 [#78](https://github.com/sodekim/kurisu/issues/78)、map [#73](https://github.com/sodekim/kurisu/issues/73)
- [ADR 0019 v0.2 输出树整体重编译的调用契约](../adr/0019-recompile-contract.md)（§2 契约位、§6 “T2 不重编译”）
- [ADR 0026 T2 单元级 baseline 与 ratchet](../adr/0026-t2-unit-baseline-ratchet.md)（§2 `-cp` 恒空、§3 分层 ratchet、§4 字段与恒等式、§6 重签纪律、§7 看门狗与 `[timing]`）
- [ADR 0017 多类输入的错误隔离与退出码](../adr/0017-multi-class-error-isolation.md)（产品侧退出码矩阵，与 javac 的 0/1/2/3/4 无关）
- `tests/t2.rs`、`tests/t0_units.rs:534`（`recompile_gate`）、`tests/support/mod.rs`（`javac8`/`jdk_tool`/`jdk9_javac`）、`tests/support/units.rs`（`read_tree`/`slash`）
- JDK 8 / 25 `src.zip`：`com/sun/tools/javac/main/{Main,JavaCompiler,CommandLine,Option}.java`、`util/{Log,RawDiagnosticFormatter,AbstractDiagnosticFormatter,BasicDiagnosticFormatter}.java`
- 上游对照：[`jdk8u` langtools](https://github.com/openjdk/jdk8u/tree/master/langtools/src/share/classes/com/sun/tools/javac)、[`jdk` jdk.compiler](https://github.com/openjdk/jdk/tree/master/src/jdk.compiler/share/classes/com/sun/tools/javac)
- [javac 8 tools 文档](https://docs.oracle.com/javase/8/docs/technotes/tools/windows/javac.html)、[javac 25 man page](https://docs.oracle.com/en/java/javase/25/docs/specs/man/javac.html)
- [JEP 247: Compile for Older Platform Versions](https://openjdk.org/jeps/247)、[JEP 400: UTF-8 by Default](https://openjdk.org/jeps/400)
- [`javax.tools.Diagnostic`](https://docs.oracle.com/javase/8/docs/api/javax/tools/Diagnostic.html)、[`javax.tools.JavaCompiler`](https://docs.oracle.com/javase/8/docs/api/javax/tools/JavaCompiler.html)

## 7. 实测片段

### 7.1 错误行形状与 locale

```text
$ javac -d out8 -encoding UTF-8 -source 8 -target 8 -proc:none -implicit:none -sourcepath empty src/p/A.java
src\p\A.java:4: 错误: 需要';'          # 默认 locale=zh、GBK 控制台
src\p\A.java:5: 错误: 非法的表达式开始
2 个错误

$ javac -J-Duser.language=en ...                     # 传 src/p/A.java，回显被换成 \ 
src\p\A.java:4: error: ';' expected
        int x = 1
                 ^
2 errors                                            # exit=1

$ javac -J-Duser.language=en -XDrawDiagnostics ...
A.java:4:18: compiler.err.expected: ';'
A.java:5:13: compiler.err.illegal.start.of.expr
2 errors

$ javac -J-Duser.language=en -XDdiagsFormat="%f:%l:%c:%p%m" ...
src\p\G2.java:4:18:error: illegal start of expression
```

### 7.2 退出码

```text
$ javac -d o src/pa/Good.java                              -> exit=0，写 o/pa/Good.class
$ javac -d o2 src/pa/Good.java src/pa/Bad.java             -> exit=1，o2 里 0 个 .class
$ javac -d od src/q/F01.java            # od 不存在       -> exit=2  javac: directory not found: od
$ javac @arg-utf8.txt ...               # GBK 解码          -> exit=2  javac: file not found: pkg\?\.java
$ javac @argsJ.txt                      # -J 写进 argfile（JDK 8）
java.lang.AssertionError: the -J flag should be caught by the launcher.
        at com.sun.tools.javac.main.Option$20.process(Option.java:331)   -> exit=4
$ javac25 @argsJ.txt                    # 同上，JDK 25      -> exit=2  error: invalid flag: -J-Duser.language=en
$ javac -J-Xmx16m … @args.txt           # 13k 文件         -> exit=3
$ javac -XDshouldStopPolicyIfError=GENERATE …             -> exit=3  Fatal Error: Unable to find method byteValue
```

### 7.3 `-source 8 -target 8` 与 `--release 8` 的 warning

```text
$ javac25 -source 8 -target 8 …                     # 4 条 warning
warning: [options] bootstrap class path is not set in conjunction with -source 8
warning: [options] source value 8 is obsolete and will be removed in a future release
warning: [options] target value 8 is obsolete and will be removed in a future release
warning: [options] To suppress warnings about obsolete options, use -Xlint:-options.
$ javac25 --release 8 …                             # 3 条 warning（少了 bootstrap 那条）
warning: [options] source value 8 is obsolete and will be removed in a future release
warning: [options] target value 8 is obsolete and will be removed in a future release
warning: [options] To suppress warnings about obsolete options, use -Xlint:-options.
$ javac25 --release 8 -nowarn …                     # 干净
$ javac8  -source 8 -target 8 …                     # 干净
```

### 7.4 `-Xmaxerrs`

```text
# 13,000 文件、1,362 条真实错误
$ javac … @args.txt                       # 默认上限 100
100 errors                               # stderr 100 行，覆盖 78 个文件，exit=1
$ javac -Xmaxerrs 3 …                    # JDK 8：无任何截断标记
3 errors
$ javac25 -Xmaxerrs 3 --release 8 …
3 errors
only showing the first 3 errors, of 20 total; use -Xmaxerrs if you would like to see more
$ javac -Xmaxerrs 0 …                    # 全部 1,362 条
1362 errors
$ javac -Xmaxerrs 0x10 … @args.txt       # 13k 树：非法数字静默回落到 100（无报错、无 warning）
100 errors
$ javac -Xmaxerrs 1e9 … @args.txt        # 同上，仍是 100
```

### 7.5 同一 key 的文案漂移

```text
$ javac8  -XDrawDiagnostics …   # zh
F03.java:2:26: compiler.err.premature.eof         # 解析时已到达文件结尾
$ javac25 -XDrawDiagnostics …   # zh
F03.java:2:26: compiler.err.premature.eof         # 进行语法分析时已到达文件结尾
$ javac8/-25 -Duser.language=en
…                                              # reached end of file while parsing（两边一致）
```

### 7.6 编码与 argfile

```text
$ java -XshowSettings:properties -version          # JDK 8
file.encoding = GBK   sun.jnu.encoding = GBK   user.language = zh
$ java -XshowSettings:properties -version          # JDK 25
file.encoding = UTF-8  native.encoding = GBK  stdout.encoding = GBK  user.language = zh

# 源码含中文标识符，出错行被 echo
$ javac8 …                                         od:  int \261\344\301\277 = ;     (GBK)
$ javac8 -J-Dfile.encoding=UTF-8 …                 od:  int 变量 = ;                 (UTF-8)
$ javac25 …                                        od:  int \261\344\301\277 = ;     (GBK)
$ javac25 -J-Dfile.encoding=UTF-8 …                od:  int \261\344\301\277 = ;     (仍是 GBK)
$ javac25 -J-Dstdout.encoding=UTF-8 -J-Dstderr.encoding=UTF-8 …   od:  int 变量 = ;    (UTF-8)

# argfile 字符集必须与 file.encoding 同源
$ javac8 @arg-utf8.txt                             # file.encoding=GBK
javac: file not found: pkg\?\.java                 exit=2
$ javac8 -J-Dfile.encoding=UTF-8 @arg-gbk.txt
javac: file not found: pkg\??.java                 exit=2
$ javac8 -J-Dfile.encoding=UTF-8 @arg-utf8.txt     # 一致 -> 正常
$ javac25 @arg-utf8.txt                            # 25 的 file.encoding 默认 UTF-8 -> 正常

# argfile 语法：引号、注释、空行
$ cat arg-space.txt →  "sp ace/Ok.java"            # 空格路径可用
$ cat arg-cmt.txt   →  # a comment / 空行 / pkg/类.java
```

### 7.7 区制：解析错误会屏蔽全部语义诊断

```text
$ javac8 src/q/F18.java                     # 只有 missing return
error: missing return statement              exit=1   1 error
$ javac8 src/q/F09.java src/q/F18.java      # F09 是 ATTR 错
error: incompatible types: String cannot be converted to int    exit=1   1 error
#   ^ F18 的 missing return 消失了：ATTR 有错 -> 停在 ATTR，FLOW 不跑

$ javac8 @args.txt        # 13,000 文件（1,100 语法错 + 500 语义错），-Xmaxerrs 0
1362 errors                # 全部是 expected / not.stmt / illegal.start.of.expr
                           # 带错文件 1,100 = 恰好那 1,100 个语法错文件

$ javac8 @args-clean.txt  # 同理但拿掉那 1,100 个语法错文件（11,400 文件）
1376 errors                # 全部 cannot find symbol（缺被拿掉的那些类）
                           # 写出的 .class 只有 2 个
```

### 7.8 路径与 basename

```text
$ (cd tree && javac … -XDrawDiagnostics @sources.args)   # pa/A.java、pb/A.java 各一条
A.java:2:38: compiler.err.expected: ';'
A.java:2:38: compiler.err.expected: ';'
2 errors                                                  # 无法归属

$ (cd tree && javac … @sources.args)                      # 默认形态
pa\A.java:2: error: ';' expected
pb\A.java:2: error: ';' expected
2 errors                                                  # 可归属

$ (cd tree && javac8 … -XDshowSource=false @sources.args) # 单行，无 echo
pa\A.java:2: error: ';' expected
2 errors
```

### 7.9 缺陷形态与 key（W1/W2，两个 JDK）

```text
# F07: for (int i = 0, int j = 0; …)
javac8   F07.java:2:39: compiler.err.expected: token.identifier
         F07.java:2:53: compiler.err.not.stmt
         F07.java:2:56: compiler.err.expected: ')'
         F07.java:2:61: compiler.err.expected: ';'
javac25  F07.java:2:39: compiler.err.expected: token.identifier
         F07.java:2:44: compiler.err.dot.class.expected
         F07.java:2:49: compiler.err.expected: ')'
         F07.java:2:55: compiler.err.illegal.start.of.type
         F07.java:2:53: compiler.err.not.stmt         # 同一文件内不按列排
         F07.java:2:61: compiler.err.expected: ';'

# F06: [I a = null;
javac8/25  compiler.err.illegal.start.of.expr

# K3: new byte[1][][0]
javac8/25  compiler.err.expected: ']'  + compiler.err.illegal.start.of.expr

# F14: switch (1) { case 1 }        （缺冒号）
javac8     compiler.err.expected: :
javac25    compiler.err.expected2: :, ->

# K5: for (i = 0, int j = 1; ; )
javac8     15 errors，含 compiler.err.expected3: class, interface, enum
javac25     9 errors，无 expected3

# 同一 20 文件集的条数
javac8  24 errors     javac25  20 errors

# W3 13,000 文件：API 与 CLI 的诊断条数相等（1,362 = 1,362），
# 且 JDK 8 与 JDK 25 的 (file,line,col,code) 集合 diff 为空
```
