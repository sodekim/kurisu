# 控制流结构化算法比较

> 对应 wayfinder 研究票 [#3](https://github.com/sodekim/kurisu/issues/3)。范围：CFR、Procyon、Vineflower、Krakatau 如何把 Java 字节码 CFG 结构化回 Java 控制流；结尾给出 kurisu v0.1 的算法、数据结构与回退边界。
>
> 依据：四份源码的固定快照 + 官方文档（§8）。没有做运行时实测；这一限制在 §7 说明。

## 结论摘要

1. 四者都不是教科书式区间分析（interval analysis），也都不是 relooper。共同底座是「回边 + 支配关系」；差异在“如何把区域嵌套成树”。
2. **支配树**：Procyon、Vineflower、Krakatau 显式使用；CFR 没有，靠回跳启发式 + 块标识 + 图重写。
3. **后支配**：只有 Vineflower 真正把（扩展）后支配当作切分区域的依据；Procyon 用支配边界，Krakatau 用支配闭集 + 最小割，CFR 用局部模式。
4. `if/else`、`while/for`、`switch`、`try/catch` 四家都能还原；**`finally` 是分水岭**：CFR 与 Vineflower 专门做重复块识别，Procyon 有启发式修剪，Krakatau 没有 `finally` 节点。
5. **失败回退**：CFR 与 Procyon 会输出字面 `goto`（或 `** GOTO` 伪码），不可编译；Vineflower 用节点复制 + 错误注释/桩；Krakatau 用代码复制并靠断言兜底。只有 Vineflower 把“输出必须可编译”贯彻到底。
6. **kurisu 推荐**：后支配 follow-node 驱动的区域递归 + 自然循环支配树 + 有界不可归约拆分；失败区域降级为 `while(true)` + labeled `break/continue`，最后手段才用状态机。不要输出字面 `goto`——Java 没有可编译的 `goto`。

## 1. 快照与对象

| 项目 | 快照 | 许可 | 本文使用的文档 |
| --- | --- | --- | --- |
| CFR | [`c414525`](https://github.com/leibnitz27/cfr/tree/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a) | MIT（[LICENSE](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/LICENSE)） | [README](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/README.md) |
| Procyon | [`fa38a90`](https://github.com/mstrobel/procyon/tree/fa38a90eb74deaa4906a707fc851609064ad510a) | Apache-2.0（[License.txt](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/License.txt)） | [Java Decompiler wiki](https://github.com/mstrobel/procyon/wiki/Java-Decompiler) |
| Vineflower | [`b827398`](https://github.com/Vineflower/vineflower/tree/b8273988af850e8cfb234ca08d129058502b032f) | Apache-2.0（[LICENSE.md](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/LICENSE.md)） | [ARCHITECTURE.md](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/ARCHITECTURE.md) |
| Krakatau v1（Python 反编译器） | [`7022dbe`](https://github.com/Storyyeller/Krakatau/tree/7022dbec4f3fea8423994b28b9410f8586129ce4) | GPL-3.0（[LICENSE.TXT](https://github.com/Storyyeller/Krakatau/blob/7022dbec4f3fea8423994b28b9410f8586129ce4/LICENSE.TXT)） | [README](https://github.com/Storyyeller/Krakatau/blob/7022dbec4f3fea8423994b28b9410f8586129ce4/README.md) |
| Krakatau v2（Rust 重写） | [`b2362f6`](https://github.com/Storyyeller/Krakatau/tree/b2362f6296e1fdf7d0e04ca957f5a26bc45490e2) | MIT / Apache-2.0 | [README](https://github.com/Storyyeller/Krakatau/blob/b2362f6296e1fdf7d0e04ca957f5a26bc45490e2/README.md) |

v2 只有汇编/反汇编；README 明确写着 “The v2 decompiler is still a work in progress. For decompilation, you currently need to use Krakatau v1.” 因此 Krakatau 的结构化分析全部基于 v1 的 `Krakatau/java/structuring.py`。

## 2. 术语

- **结构化（structuring）**：把任意 CFG（含 `goto`）转换成只用 Java 控制流语句（`if`、`while`、`for`、`switch`、`try`、labeled `break/continue`）表示的树。
- **不可归约（irreducible）**：存在多入口的循环（SCC 有多个入口），无法直接映射成单入口的 Java 循环。
- **follow node**：条件分支各路径的汇合点；经典做法取分支节点的立即后支配点（immediate postdominator）。
- **自然循环**：回边 `latch → header` 且 `header` 支配 `latch`；循环体 = 被 `header` 支配且能到达 `latch` 的节点集合。
- **区域（region）**：单入口、单出口（或出口可枚举）的子图；结构化就是递归地把区域映射成语句。
- **labeled break/continue**：`break label;` / `continue label;`，Java 中唯一可编译的“定向跳转”形式。

## 3. 总览

### 3.1 算法族

| | 支配树 | 支配边界 | 后支配 | 区间分析 | 约束/最小割 | relooper |
| --- | --- | --- | --- | --- | --- | --- |
| CFR | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| Procyon | ✓ | ✓ | ✗ | ✗ | ✗ | ✗ |
| Vineflower | ✓（异常过滤） | ✗ | ✓ | ✗ | ✗ | ✗ |
| Krakatau v1 | ✓ | ✗ | ✗ | ✗ | ✓（min vertex cut） | ✗ |

说明：

- CFR 的 `Interval*` 类（`ExceptionAggregator` 等）处理的是**异常表字节区间**，不是区间分析；全仓没有 `DominatorTree`/`DominanceFrontier` 类，`grep -i dominat` 只命中两处表达式优化的注释。
- 四份源码里都检索不到 `Cifuentes`、`Ramsey`、`relooper`、`interval analysis` 的引用；它们实现的是各自工程化的图算法，而不是某篇论文的直译。
- “区间分析”指反复折叠单入口无环子图为区间、再做循环/条件识别（Cifuentes 路线的常见描述）。Vineflower 的递归子图解析在**效果**上接近，但机制是后支配集合 + `GeneralStatement`，不是 interval collapsing。

### 3.2 构造覆盖

| 构造 | CFR | Procyon | Vineflower | Krakatau v1 |
| --- | --- | --- | --- | --- |
| `if/else` | ✓ | ✓ | ✓ | ✓ |
| `while` | ✓ | ✓ | ✓ | ✓ |
| `for` | ✓ | ✓（Java AST 阶段） | ✓ | ✗（只输出 while） |
| for-each | ✓ | ✓ | ✓ | ✗ |
| `do-while` | ✓ | ✓ | ✓ | ✗ |
| `tableswitch`/`lookupswitch` | ✓ | ✓ | ✓ | ✓ |
| labeled `break/continue` | ✓（失败时 `** break/continue`） | ✓（失败时 `goto`） | ✓ | ✓ |
| `try/catch` | ✓ | ✓ | ✓ | ✓（catch 类型集） |
| `finally` | ✓（专门分析） | ✓（启发式） | ✓（三档策略） | ✗（无 finally 节点） |
| 失败时输出可编译 | ✗ | ✗ | ✓（注释/桩） | ✓（复制策略） |

### 3.3 规模、Java 8 适用性

| | 结构化相关代码量（快照实测） | Java 8 | 主要限制 |
| --- | --- | --- | --- |
| CFR | `opgraph`+`structured`+`parse` 共 394 个文件、约 57k 行（含表达式模型与语言特性重写，不只是结构化核心）；`CodeAnalyser` 流水线约 1,050 行 | 强：lambda/`invokedynamic`、String/enum switch、try-with-resources 都有专门 rewriter | 失败输出是伪码，不可编译；启发式/选项极多 |
| Procyon | `LoopsAndConditions` 1,055 行、`GotoRemoval` 989 行、`AstBuilder` 4,815 行 | 较强：wiki 声称支持 lambda 与方法引用；对非 javac 编译器输出较差 | 仍是实验性项目；失败时保留字面 `goto` |
| Vineflower | `decompose`+`stats`+`flow` 29 个文件、6,854 行；全项目 276 个文件、63,821 行 | 最强：活跃维护，IntelliJ 长期使用 | SSA/exprent 耦合深，难以在 v0.1 复刻 |
| Krakatau v1 | `structuring.py` 1,254 行、`setree.py` 63 行、`astgen.py` 322 行 | 弱：Python 2.7；README 明确不支持 lambda 等 Java 8 特性 | 算法最清晰，但不可直接用于 Java 8 产品 |

## 4. 逐个实现

### 4.1 CFR

**算法族：回跳启发式 + 块标识 + 图重写，没有支配树。**

- 主流程在 [`CodeAnalyser`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/CodeAnalyser.java)：`Op01/02/03` 图 → 一串 `op3rewriters`（循环、条件、break、switch、try、finally）→ `Op03SimpleStatement.createInitialStructuredBlock()` → `Op04StructuredStatement.buildNestedBlocks()` → `op4rewriters`（语言特性重写）。最终树不是从支配关系推导的，而是按语句携带的 `blockMembership` 集合“入块/出块”组装。
- [`Op03SimpleStatement.createInitialStructuredBlock`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op03SimpleStatement.java) 的注释写得很直白：语句已经被标好“在哪些块里”，现在只需建立偏序；[`buildNestedBlocks`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op04StructuredStatement.java) 用栈按 membership 进出块。因此 CFR 的正确性依赖前面那些重写器把块边界标对，而不是依赖图论上的支配性质。
- **循环**：`LoopIdentifier.identifyLoops1()` 收集回跳与前向跳，注释是 “Find simple loops. Identify distinct set of backjumps ... p must be a direct parent of all of (b1,b2)”；然后 `considerAsWhileLoopStart()` / `considerAsDoLoopStart()` 分别尝试 while / do；重叠循环由 `fixLoopOverlaps()` 改写成 `while (true)` + `continue`（[`LoopIdentifier.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op3rewriters/LoopIdentifier.java)）。
- **条件**：`ConditionalRewriter.identifyNonjumpingConditionals()` 只处理“前向 if / 前向跳”（`IsForwardIf`），用 `BlockType.SIMPLE_IF_TAKEN` / `SIMPLE_IF_ELSE` 标块，再交给 tree 组装；本质是局部模式匹配，不是 follow-node 计算（[`ConditionalRewriter.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op3rewriters/ConditionalRewriter.java)、[`BlockType.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/parse/utils/BlockType.java)）。
- **switch**：`RawSwitchStatement` 保存解码后的 switch；`SwitchReplacer.replaceRawSwitches()` 把 raw switch 变成 `SwitchStatement` 并建立 case 块；`rebuildSwitches()` 处理 case 顺序、fallthrough 和“跳到 switch 末尾”的 goto；String switch 与 enum switch 另有 `SwitchStringRewriter` / `SwitchEnumRewriter`（[`SwitchReplacer.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op3rewriters/SwitchReplacer.java)）。
- **labeled break/continue**：`ClassifyGotos` 先判断 goto 是否只是“离开 try/catch”，`BreakRewriter` 把可归约的 goto 改成 break/continue；`Op04StructuredStatement.insertLabelledBlocks()` 把需要 `break label` 的块包成 labeled block。`StructuredBreak.dump()` 会输出 `break label;`，块标签由 `BlockIdentifier` 在“被外部引用”（`hasForeignReferences`）时打印（[`ClassifyGotos.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op3rewriters/ClassifyGotos.java)、[`StructuredBreak.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/structured/statement/StructuredBreak.java)）。
- **try/catch/finally**：`TryStatement` + `CatchStatement` 先建结构；`FinallyRewriter.identifyFinally()` 调用 `FinalAnalyzer`：只考虑带 `Throwable` handler 的 try，构造 finally catch body，再沿 peer tries 合并；成功则生成 `FinallyStatement` / `StructuredFinally`，失败则保留普通 catch（handler 里自然包含 rethrow）（[`FinallyRewriter.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op3rewriters/FinallyRewriter.java)、[`FinalAnalyzer.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/parse/utils/finalhelp/FinalAnalyzer.java)、[`StructuredTry.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/structured/statement/StructuredTry.java)）。
- **失败回退**：`isFullyStructured()` 递归检查；失败时加 `DecompilerComment.UNABLE_TO_STRUCTURE`（“Unable to fully structure code”），并保留 `UnstructuredGoto`（输出 `** GOTO <label>`）、`UnstructuredBreak`（`** break;`）、`UnstructuredContinue`（`** continue;`）。这些都不是合法 Java；反编译异常时还会输出 `throw new IllegalStateException("Decompilation failed")` 桩（[`DecompilerComment.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/util/DecompilerComment.java)、[`UnstructuredGoto.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/structured/statement/UnstructuredGoto.java)、[`StructuredFakeDecompFailure.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/structured/statement/StructuredFakeDecompFailure.java)）。
- **不可归约**：`fixLoopOverlaps()` 把重叠循环改成 `while (true)` + continue；`JumpsIntoLoopCloneRewriter` 复制代码；`--forcetopsort` 打开“激进块排序”作为兜底（`DecompilerComment.AGGRESSIVE_TOPOLOGICAL_SORT`）。这些是工程补丁，不是系统性的不可归约处理。
- **Java 8**：`LambdaRewriter`、`SwitchStringRewriter`、`SwitchEnumRewriter`、`TryResourcesTransformerJ7/J9` 等专门处理 Java 7/8 语法糖；README 声称能处理到 Java 14 的很多特性，但实现语言仍是 Java 6（[`README.md`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/README.md)、[`LambdaRewriter.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/LambdaRewriter.java)）。

### 4.2 Procyon

**算法族：支配 + 支配边界（ILSpy 血统），先建 IR/CFG 再做循环和条件，最后用 goto 消除器收尾。**

- 源码头部写明 “based on Mono.Cecil ... and ILSpy/ICSharpCode”；wiki 也说 “inspired by (and borrowed heavily from) ILSpy and Mono.Cecil”（[`AstBuilder.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/AstBuilder.java)、[wiki](https://github.com/mstrobel/procyon/wiki/Java-Decompiler)）。
- [`AstOptimizer.optimize()`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/AstOptimizer.java) 的顺序是：`findLoops(block)` → `findConditions(block)` → `GotoRemoval.removeGotos()`；`LoopsAndConditions` 每次从 AST 重新构建 CFG，再 `computeDominance()` + `computeDominanceFrontier()`（[`LoopsAndConditions.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/LoopsAndConditions.java)、[`ControlFlowGraph.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/assembler/flowanalysis/ControlFlowGraph.java)）。
- **循环**：`findLoops()` 把“支配边界包含自身”的节点当作循环头（`node.getDominanceFrontier().contains(node)`）；`findLoopContents()` 从所有满足 `head.dominates(predecessor)` 的后继边出发，反向收集被 `head` 支配的节点，得到自然循环体。识别前条件/后条件循环；失败则回退 `while (true) { ... }`。
- **条件**：`findConditions()` 按支配树 DFS；switch 用 `matchLast(block, AstCode.Switch, ...)` 建 `Switch`/`CaseBlock`；if 用 `matchLastAndBreak(block, AstCode.IfTrue, ...)`，两侧 body 由 `findDominatedNodes(scope, target)` 拉取；`hasSingleEdgeEnteringBlock` 作为单入口约束。没有显式计算后支配，follow node 是隐式地用支配集和块顺序实现的。
- **switch**：`AstBuilder` 把 `SwitchInfo` 变成 `AstCode.Switch` 与分支目标；`findConditions` 建 `CaseBlock`，补显式 `LoopOrSwitchBreak`；`reorderCaseBlocks()` 按字节码偏移重排，并处理 case 顺序与 fallthrough（[`LoopsAndConditions.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/LoopsAndConditions.java)）。
- **for / for-each**：IR 层只有 `Loop`；到 Java AST 阶段才由 [`ConvertLoopsTransform`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/ConvertLoopsTransform.java) 把 `while` 提升为 `for` / foreach。
- **labeled break/continue**：`GotoRemoval` 把剩余 `Goto` 的 `AstCode` 改成 `LoopContinue`（`continue`）或 `LoopOrSwitchBreak`（`break`）；带 label 的 `break`/`continue` 在 `AstMethodBodyBuilder` 里生成，`BreakTargetRelocation` 负责把 label 挪到正确位置。改不掉的 `AstCode.Goto` 会变成 `GotoStatement`，输出器打印字面 `goto label;`（[`GotoRemoval.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/GotoRemoval.java)、[`AstMethodBodyBuilder.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstMethodBodyBuilder.java)、[`BreakTargetRelocation.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/BreakTargetRelocation.java)、[`GotoStatement.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/GotoStatement.java)、[`JavaOutputVisitor.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/JavaOutputVisitor.java)）。
- **try/catch/finally**：`AstBuilder` 从异常表构建 `TryCatchBlock`（含 `_finallyBlock`）；`finallyOnly` 参数区分普通 catch 与 finally handler；`trimAggressiveFinallyBlocks()`、`alignFinallyBlocksWithSiblingCatchBlocks()` 负责修剪/对齐；try-with-resources 由 `TryWithResourcesTransform` / `NewTryWithResourcesTransform` 还原（[`AstBuilder.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/AstBuilder.java)、[`TryCatchBlock.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/TryCatchBlock.java)、[`TryWithResourcesTransform.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/TryWithResourcesTransform.java)）。
- **失败回退**：`GotoRemoval` 不能消化的 goto 原样留下；`AstMethodBodyBuilder` 的 `LoopOrSwitchBreak` 在 `label != null` 时也直接产生 `GotoStatement`。所以 Procyon 的最终输出可能包含非法 Java `goto`。没有全局“不可归约”检测，靠 `while (true)` + goto/break 兜底。
- **Java 8**：wiki 把 “Java 8 Lambdas and method references” 列为强项，同时承认 Eclipse 等非 javac 编译器可能产出较差结果；实现需要 Java 7 运行。

### 4.3 Vineflower

**算法族：后支配 + 强连通分量驱动的 inside-out 语句图解析（`DomHelper`），先把基本块变成语句，再自内向外识别 Do/Switch/If/Sequence/Catch/CatchAll。**

- 官方 [`ARCHITECTURE.md`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/ARCHITECTURE.md) 把流程写得很清楚：CFG → 基本块 → “Control flow to structured statement” 由 `DomHelper` 和 `FastExtendedPostdominanceHelper` 完成；语句从简单到复杂自内向外构建；`DomHelper` 在整体无法解析时会把图切成子图递归；如果递归完仍不能解析，则尝试拆分不可归约代码，失败就抛解析错误。ARCHITECTURE 还列出识别顺序：`DoStatement` → `SwitchStatement` → `IfStatement` → `SequenceStatement` → `CatchStatement` → `CatchAllStatement`。
- **后支配**：[`DomHelper.calcPostDominators()`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/decompose/DomHelper.java) 用强连通分量算后支配树；[`FastExtendedPostdominanceHelper`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/decompose/FastExtendedPostdominanceHelper.java) 计算“扩展后支配集”，用来决定把哪个子图切出来递归。`DominatorEngine` 主要服务异常范围过滤（`DominatorTreeExceptionFilter`）。
- **循环**：`DoStatement.isHead()` 先把自环/continue 边识别成循环，初始类型一律 `INFINITE`（`while (true)`）；随后 [`MergeHelper.enhanceLoops()`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/MergeHelper.java) 的 `matchWhile()` 从入口处的 if 找退出条件，提升为 `WHILE`，再 `matchForEach()` / `matchFor()`；`makeDoWhileLoops()` 是独立的后处理，把尾部 if 识别成 `DO_WHILE`。
- **条件 / switch**：`IfStatement.isHead()` 要求块尾是 `IF` 且后继 ≤2（或用 `DecHelper.isChoiceStatement` 处理复合条件）；`SwitchStatement.isHead()` 要求块尾是 `SWITCH` 且通过 `DecHelper.isChoiceStatement` 的检查（[`IfStatement.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/stats/IfStatement.java)、[`SwitchStatement.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/stats/SwitchStatement.java)）。
- **labeled break/continue**：[`LabelHelper`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/LabelHelper.java) 统一处理 label：`identifyLabels()` / `setExplicitEdges()` 把边标成 labeled，输出层打印 `label<id>:`，`break/continue` 带上 `label<id>`；`InlineSingleBlocksHelper` 再把不必要的 label 折叠掉。
- **try/catch/finally**：[`FinallyProcessor`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/FinallyProcessor.java) 是四者中最完整的 finally 处理：识别 `CatchAllStatement` 的重复 finally 块；完全一致就折叠为 `finally`；不一致时要么插入合成布尔信号量（`$VF: Could not verify finally blocks...`），要么保留为 catch-all 并加 `$VF: Could not inline inconsistent finally blocks` 注释。try-with-resources 由 `TryWithResourcesProcessor` 还原。
- **不可归约**：`DomHelper.processStatement()` 对 `reducibility` 最多尝试 5 轮；每轮用 [`IrreducibleCFGDeobfuscator.splitIrreducibleNode()`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/deobfuscator/IrreducibleCFGDeobfuscator.java) 复制“最小的语句”并改接前驱边，从而把多入口区域拆成单入口；成功时加注释 `$VF: Irreducible bytecode was duplicated to produce valid code`，超过 5 个节点仍失败则加 `$VF: Irreducible bytecode has more than 5 nodes in sequence and was not entirely decomposed`。整体解析失败会抛 `RuntimeException("parsing failure!")`，上游最终输出 `// $VF: Couldn't be decompiled` 的桩（[`DomHelper.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/decompose/DomHelper.java)、[`ClassWriter.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java)）。
- **Java 8**：Vineflower 是 Fernflower 的活跃 fork，Java 8 支持最完整；输出中不会出现 `goto`（没有对应的语句类型），最差情况是错误注释/桩。

### 4.4 Krakatau v1

**算法族：支配闭集 + 约束系统 + 最小割的区域构造。**

- [`structuring.py`](https://github.com/Storyyeller/Krakatau/blob/7022dbec4f3fea8423994b28b9410f8586129ce4/Krakatau/java/structuring.py) 的模块注释按顺序列出九步：预处理（去自环、保证每条边只有一种入边类型）→ 结构化循环（保证每个循环单入口，可能指数级复制代码）→ 结构化异常（为每种 throw 类型建 dummy 节点）→ 结构化条件（switch 目标排序、必要时建 dummy 节点）→ 创建约束（`WhileCon` / `TryCon` / scope）→ 合并异常 → 并行化异常（**未实现**）→ 补全 scope（减少后继数）→ 加 break scope（把多余后继表示成 labeled break）。
- **循环**：`structureLoops()` 用 Tarjan SCC；对每个强连通分量要求恰好一个入口：`entries = [n for n in scc if not scc_set.issuperset(n.predecessors)]`，随后 `assert len(entries) == 1`。模块注释说明前面的单入口化“may result in exponential code duplication in pathological cases”；也就是说不可归约不是靠报错拒绝，而是靠复制消除多入口。`structure()` 还会把唯一的 `return` 块复制到各前驱，进一步减少后继。
- **异常**：`structureExceptions()` 为每个 `OnException` 节点的每个 handler / catch 类型集合建 dummy 节点，并把 handler 入边从图中移除；`SETry` 只保存 try、catch 类型集合与 catch body；catch 类型用 `ExceptionSet` 计算覆盖，未实现多 catch 合并。
- **条件 / switch**：`structureConditionals()` 要求 “a proper switch block must be dominated by its entry point”，并检查非循环前驱是否被某个目标支配；switch 目标按 fallthrough 排序。`SESwitch` 为每个 case 再包一层 scope，以便任意位置都能用 labeled break。
- **树/scope 组装**：`createConstraints()` 生成 while/if/switch/try/scope 约束；`orderConstraints()` 建约束树；`mergeExceptions()` 扩展/合并 try 约束；`completeScopes()` 用 **最小点割**（`_mincut`，Edmonds-Karp 的变体）决定 scope 边界；`addBreakScopes()` 增加额外 labeled scope，`constraintsToSETree()` 输出 `SEWhile` / `SEIf` / `SESwitch` / `SETry` / `SEScope`。
- **输出**：`setree.py` → [`astgen.py`](https://github.com/Storyyeller/Krakatau/blob/7022dbec4f3fea8423994b28b9410f8586129ce4/Krakatau/java/astgen.py) → [`ast.py`](https://github.com/Storyyeller/Krakatau/blob/7022dbec4f3fea8423994b28b9410f8586129ce4/Krakatau/java/ast.py)。`ast.py` 的 `JumpStatement` 打印 `break label;` / `continue label;`，`StatementBlock` 打印 `label: { ... }`；没有 `goto` 语句。**没有 `for` / for-each**，所有循环都输出 `while`；**没有 `finally` 节点**，`grep -i finally` 在 `Krakatau/java/` 只命中保留字列表。
- **Java 8**：README 明确 “the Krakatau decompiler does not support some Java 8+ features such as lambdas, so it works best on older code”，且 v1 只支持 Python 2.7；v2 的 Rust 重写没有移植 decompiler。它适合作为算法参考，不适合作为 Java 8 产品实现。

## 5. 构造级对比

### 5.1 `if/else`

| | 识别 | 输出 |
| --- | --- | --- |
| CFR | `ConditionalRewriter`：前向 if + `SIMPLE_IF_TAKEN/ELSE` 块 | `StructuredIf`：`if (c) { } else { }`；无 else 时省略 |
| Procyon | `findConditions()`：块尾 `IfTrue` + 支配集拉取两侧 body | `Condition` 节点 + true/false `Block`；Java AST 输出 `if/else` |
| Vineflower | `IfStatement.isHead()`：块尾 `IF`，`DecHelper` 处理复合条件 | `IfStatement`；`ifstat` 为空时只输出 `if`（或 `break/continue`） |
| Krakatau | `structureConditionals()` 建 `ifinfos` | `SEIf` 两个 scope；`astgen` 输出 `if/else` |

### 5.2 `while` / `for` / for-each

| | while | for | for-each |
| --- | --- | --- | --- |
| CFR | `considerAsWhileLoopStart` → `WhileStatement` | `WhileRewriter.rewriteWhilesAsFors()` | `IterLoopRewriter` 的数组/iterator 两条路径 |
| Procyon | 前条件 `LoopType.PreCondition` | Java AST 阶段 `ConvertLoopsTransform` | 同左（`LanguageFeature.FOR_EACH_LOOPS`） |
| Vineflower | `MergeHelper.matchWhile()` 从入口 if 提升 | `matchFor()` | `matchForEach()` |
| Krakatau | `SEWhile`（唯一循环形态） | ✗ | ✗ |

### 5.3 `do-while`

- CFR：`LoopIdentifier.considerAsDoLoopStart()`，成功后由 `StructuredDo` 输出 `do { } while (...)`。
- Procyon：`findLoops()` 的第二遍 `isPostCondition` 把尾部条件转成 `LoopType.PostCondition`。
- Vineflower：单独的 `makeDoWhileLoops()` / `matchDoWhile()` 后处理，要求尾部 if 的 break/continue 边形成“回到循环头”的路径。
- Krakatau：没有 do-while；统一输出 `while`。

### 5.4 `tableswitch` / `lookupswitch`

- 四者都在解码阶段把 `tableswitch` / `lookupswitch` 统一成“case 值 → 目标”的表；区别只是细节保留程度：CFR 的 `RawSwitchStatement`、Procyon 的 `SwitchInfo` 会保留 `lowValue` / `keys`，Krakatau 的 `ssa_jumps.Switch` 只保留 `(value, target)` 表与 `reverse` 映射。结构化阶段不再区分两种指令。
- CFR：`RawSwitchStatement` + `SwitchReplacer`；case 顺序、fallthrough、`default` 通过块连续性检查（`blockIsContiguous`）处理。
- Procyon：`SwitchInfo.hasKeys()/getLowValue()/getKeys()`；`reorderCaseBlocks()` 按偏移排序并修正 fallthrough。
- Vineflower：`SwitchStatement` + `DecHelper.isChoiceStatement`；`LabelHelper.hideDefaultSwitchEdges()` 隐藏空的 default 边。
- Krakatau：`ssa_jumps.Switch` 保存 keys；`SESwitch.ordered_keysets` 由 reverse map 推 case 值；fallthrough 依赖 scope 顺序。

### 5.5 labeled `break` / `continue`

- CFR：`ClassifyGotos` + `BreakRewriter` 把 goto 改写成 `StructuredBreak` / `StructuredContinue`；需要跨层时 `insertLabelledBlocks()` 生成 `label:`，`StructuredBreak.dump()` 输出 `break label;`。失败时输出 `** break;` / `** continue;`（不可编译）。
- Procyon：`GotoRemoval` 改成 `LoopContinue` / `LoopOrSwitchBreak`；`BreakTargetRelocation` 处理 label 位置；不能结构化时保留 `goto label;`（不可编译）。
- Vineflower：`LabelHelper.identifyLabels()` + `InlineSingleBlocksHelper`；所有 break/continue 先显式带 label，再逐步去掉不必要的；输出 `label<id>:` / `break label<id>;`，始终合法。
- Krakatau：`addBreakScopes()` 为“多余后继”增加 labeled scope；`astgen` 的 `StatementBlock` / `JumpStatement` 输出 `label: { }` / `break label;` / `continue label;`，始终合法。

### 5.6 `try` / `catch` / `finally`

- CFR：异常表先聚合成 `ExceptionGroup`（`ExceptionAggregator` 的区间处理是字节范围，不是区间分析）；`TryStatement`/`CatchStatement` 建结构；`FinalAnalyzer` 用“Throwable handler + 各出口重复代码”识别 finally，peer tries 一起合并。失败时保留 catch(Throwable) + rethrow。
- Procyon：`AstBuilder` 从异常表建 `TryCatchBlock`，`_finallyBlock` 单独存放；`trimAggressiveFinallyBlocks()` / `alignFinallyBlocksWithSiblingCatchBlocks()` 做启发式整理。没有 Vineflower 那样的“信号量”兜底。
- Vineflower：`CatchStatement` + `CatchAllStatement`；`FinallyProcessor` 三档：完全等价 → 折叠成 `finally`；可验证 → 折叠；不一致 → 保留 catch-all 或插合成布尔信号量。try-with-resources 单独还原。
- Krakatau：`structureExceptions()` 建 dummy 节点，`SETry` 只有 try + catch 列表；没有 `finally` 节点，javac 的 finally 会以 catch-all handler 的形态出现（重复代码 + rethrow），不会输出 `finally` 关键字。

## 6. 对 kurisu 的推荐

### 6.1 算法：后支配 follow-node + 自然循环 + 有界拆分

推荐分四层，而不是照搬任何一家：

1. **规范化 CFG**：合并线性块、删除不可达、把异常边单独标记（`ExceptionRange` 一等公民）、给每个方法加虚拟出口。`cafebabe` 只给指令与偏移，CFG 需要自己按跳转目标、`tableswitch` 的 padding、异常表范围构建。
2. **支配/后支配**：用 Cooper-Harvey-Kennedy 迭代算 `idom`（RPO + 交集），在“反向图 + 虚拟出口”上算 `ipdom`。方法体 ≤64KB，O(V·E) 的迭代足够；不需要 Lengauer-Tarjan。全图算一次用于循环与全局判断；区域内的 follow node 要以**区域出口**为汇合点做局部后支配（或采用 Vineflower 的扩展后支配集合），不能直接拿全图 `ipdom` 当区域 follow。
3. **循环森林**：回边 `(latch → header)` 且 `header dominates latch` → 自然循环；用 `header` 支配的节点集合 + 反向可达得到 body；按 header 的支配深度建嵌套森林。SCC 入口数 >1 视为不可归约，进入 §6.3。
4. **区域递归**（自外向内的“结构化驱动器”，配一个显式栈避免深递归）：
   - 当前区域入口是循环头 → 先结构循环体，再按条件位置分类 `while` / `do-while` / `for` / `while(true)`；
   - 入口是分支 → `follow = ipdom(branch)`；若两侧都能在 `follow` 前单入口闭合，生成 `if/else`；否则进入回退；
   - 入口是 `switch` → 以 `follow` 为 break 目标，按 case 目标与 fallthrough 生成 `Switch`；
   - 入口落在异常表范围内 → 先建 `Try` 区域（body 正常结构，handler 分别结构），finally 单独走 §6.3 的等价匹配；
   - 否则顺序走到下一个分支/循环头/汇合点，生成 `Seq`。

这个组合的依据：

- Procyon 证明“支配边界 + 支配集”足以识别循环与条件，而且核心只有约 1k 行（[`LoopsAndConditions.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/LoopsAndConditions.java)）。
- Vineflower 的 ARCHITECTURE 与 `DomHelper` 证明“后支配 + 自内向外 + 子图递归”是工业级鲁棒路线；我们保留它的 follow-node/子图思想，但去掉 SSA/exprent 那一层。
- Krakatau 的 `addBreakScopes` 证明“为多余后继加 labeled scope”可以系统化地消灭 goto；这比 CFR 的零散 `BreakRewriter` 更容易做对。
- CFR 证明纯块标识 + 局部模式匹配的代价：需要 57k 行重写器，仍然会在失败时输出伪码；不值得在 v0.1 复刻。

### 6.2 数据结构

建议 Rust 结构（示意，不是最终 API）：

```rust
struct Cfg {
    blocks: Vec<Block>,
    edges: Vec<Edge>,                 // 或每块内 SmallVec<EdgeId>
    handlers: Vec<ExceptionRange>,    // 异常表项，一等公民
    entry: BlockId,
    exit: BlockId,                    // 虚拟出口
}

struct Block {
    id: BlockId,
    start_pc: u32,
    end_pc: u32,
    instrs: std::ops::Range<usize>,    // cafebabe code 的下标区间
    succ: SmallVec<[EdgeId; 2]>,
    pred: SmallVec<[EdgeId; 2]>,
}

enum EdgeKind {
    Goto,
    BranchTrue,
    BranchFalse,
    SwitchCase(i32),
    SwitchDefault,
    Exception(CatchKind),              // handler 入口
}

struct ExceptionRange {
    start_pc: u32,
    end_pc: u32,
    handler: BlockId,
    catch: CatchKind,                  // Type(cp_idx) | Any
}

struct DomTree { idom: Vec<Option<BlockId>>, children: Vec<Vec<BlockId>>, rpo: Vec<BlockId> }

struct Loop {
    header: BlockId,
    body: FixedBitSet,                 // 或 BitSet
    latches: SmallVec<[BlockId; 2]>,
    exits: Vec<EdgeId>,
    parent: Option<LoopId>,
}

enum Region {
    Block(BlockId),
    Seq(Vec<RegionId>),
    If { cond: CondId, then_: RegionId, else_: Option<RegionId> },
    Loop { kind: LoopKind, cond: Option<CondId>, init: Option<ExprId>,
           update: Option<ExprId>, body: RegionId },
    Switch { selector: ExprId, cases: Vec<(i32, RegionId)>, default: Option<RegionId> },
    Try { body: RegionId, catches: Vec<(CatchKind, RegionId)>, finally_: Option<RegionId> },
    Labeled { label: LabelId, body: RegionId },
    Break(Option<LabelId>),
    Continue(Option<LabelId>),
    Return(Option<ExprId>),
    Throw(ExprId),
}

struct RegionArena {
    regions: Vec<Region>,
    labels: LabelAllocator,            // 仅在“被引用”时才输出 label
}
```

要点：

- **Region 树是唯一事实来源**。CFR 同时维护 block 图与 structured 树，靠 `informBlockHeirarchy` 反复对齐，这是复杂度的重要来源；kurisu 应在 CFG 上分析、一次性生成 Region 树，输出器只读树。
- `ExceptionRange` 必须是独立结构，不能只折成边；`try` 的源级边界来自异常表，不是支配关系。
- label 按需分配（CFR 的 `hasForeignReferences`、Krakatau 的 `addBreakScopes` 都是这个思路），避免输出满屏 `label0:`。
- 循环/区域用 `FixedBitSet`，不要 `HashSet`；顺序与集合运算的确定性会影响 golden test。

### 6.3 回退边界（明确判定）

| 情况 | 判定 | 回退 | 依据 |
| --- | --- | --- | --- |
| 不可归约循环 | SCC 入口数 > 1 | 复制入口块；总复制量 ≤ 2×原块数（或 ≤64 块） | Vineflower 最多 5 轮节点复制；Krakatau 直接复制但最坏指数 |
| 条件分支两侧不能单入口闭合 | `can_close(then, follow)` / `can_close(else, follow)` 失败 | 该区域包 `while (true)` + labeled `break/continue` | CFR `UnstructuredWhile`、Procyon 的 `while(true)` 回退 |
| 前向跳到某区域末尾/follow | 目标是 LCA 区域的出口边界 | `label: { ... break label; ... }` | CFR `insertLabelledBlocks`、Krakatau `addBreakScopes` |
| 前向跳到区域内部（非入口、非末尾） | 目标不是任何外层区域的 follow | 有界复制目标块；超出阈值 → dispatcher | Vineflower 节点复制 |
| 跳进循环体（前向入环） | 目标在循环 body 内且不是 header | 有界复制循环入口/目标块，把循环变单入口；超出阈值 → dispatcher | Vineflower 节点复制、Krakatau 单入口化 |
| finally 重复块不等价 | 逐块指纹/表达式指纹不一致 | 保留 `catch (Throwable)` + rethrow 的等价形态 | CFR 的保守分支；Vineflower 保留 catch-all / semaphore |
| 异常表重叠/共享 handler | handler 多入口或范围交叉 | 不折叠 try；按 handler 区域分别输出 | Krakatau dummy 节点、Vineflower `ExceptionRangeCFG` |
| 区域树深度/规模超限 | 深度 > 64 或方法 > 64KB | 方法级 dispatcher | JVM 方法体限制 + 可读性边界 |
| 以上都失败 | — | 状态机：`while (true) { switch (pc) { ... } }` | 最后手段，保证语义与可编译性 |

**关于“回退 goto”的重要澄清**：Java 源码没有可编译的 `goto`（`goto` 是保留字）。地图 #1 写的“识别失败回退 `goto` 保证可重编译”在字面上不成立；CFR 的 `** GOTO` 与 Procyon 的 `goto label;` 都不可编译。建议把这条解释为“goto 等价物”：优先 labeled `break/continue`，最后用状态机 dispatcher。真正要保证的契约是“输出能被 javac 8 编译且行为等价”，而不是“输出看起来像 goto”。

### 6.4 v0.1 实施顺序

1. **CFG + 支配/后支配 + 自然循环**：先只支持 `if`、`while`、`goto`/条件跳转；用 javac 8 编译的小样本做 golden test。
2. **Region 树 + 输出器**：`if/else`、`while`、`do-while`、`for`、`switch`；先不做 label。
3. **异常区域**：`try/catch`；`finally` 只做“重复块完全一致”的折叠，其余保留 catch-all 形态。
4. **label 与回退**：labeled `break/continue`、`label:` 块、`while(true)` 区域级降级；在语料上统计触发率。
5. **不可归约**：有界入口复制；用人工构造的不可归约 class（或汇编）做单测。
6. **dispatcher**：最后实现；只作为安全网，不要让它成为常规路径。

验收门槛建议：用 `mise` 管理的 JDK 8 编译语料 → 反编译 → 再 `javac 8` 编译 → 运行/反射对比；不要求字节级一致。

### 6.5 坑清单（Java 8 相关）

1. **String / enum switch 是 javac 的 desugaring**：String switch 是 `hashCode()` 的 switch + 每个 case 内的 `equals()` 校验；enum switch 是合成 `$SwitchMap$...` 数组。结构化层看到的是普通 switch；v0.1 先输出 desugared 形式（可编译），把糖还原留给后续 pass。
2. **`finally` 的重复块**：javac 在每个出口复制 finally；含 `return/break/continue` 时复制品会带不同的跳转尾部。必须做“忽略跳转偏移的块指纹”比较，否则会错误折叠。
3. **try-with-resources**：Java 7+ 是嵌套 try/finally + `addSuppressed`；v0.1 可以不还原成 `try (...)`，但必须保证 desugared 输出语义正确。
4. **`synchronized`**：`monitorenter`/`monitorexit` + catch-all handler。Java 源码里没有 `monitorexit` 语句，所以不能“用 try/finally 代替”；必须识别成 `synchronized` 块，否则只能像 CFR 那样把 monitor 指令转成注释（丢语义，会改变行为）。v0.1 应把“识别不了 synchronized”当成硬错误/降级标记，而不是静默输出。
5. **`&&` / `||` / `?:`**：字节码里是多个分支，不是单个条件；结构化阶段可以先输出嵌套 if（可编译、语义对），表达式层再做布尔合并。
6. **循环条件位置**：`while` 条件可能在顶部、底部（do-while）或中间（`while(true)` + break）；循环旋转/`for(;;)` 都要覆盖。
7. **switch fallthrough**：case 的顺序就是源码顺序；空 case 表示落到下一个 case；`default` 可能不在最后；`tableswitch` 的 padding 与 `lookupswitch` 的 key 顺序要按字节码偏移处理。
8. **异常表**：范围可重叠、handler 可共享；`catch` 类型集合需要求覆盖（Krakatau 的 `ExceptionSet` 是参考），不能假设“一个 handler 一个类型”。
9. **label 作用域**：`break label` 只能跳出**外层** labeled 语句；`continue label` 只能指向循环。label 分配要在 LCA 层做，否则输出不可编译。
10. **`StackMapTable`**：javac 8 默认生成，JVM verifier 依赖它；可用来校验基本块边界与类型合并，但不要拿它当结构化输入。
11. **偏移 vs 指令下标**：`cafebabe` 提供绝对偏移；跳转目标、异常表范围、switch 的 default 都要换算成 block id；注意 `wide`、`tableswitch` 对齐、`goto_w`。
12. **确定性**：块排序、label 编号、case 顺序必须稳定；否则 golden test 会随机失败，也会让 diff 不可读。

## 7. 关键限制

- **没有运行时实测**：以上结论来自源码阅读与官方文档，没有用四款反编译器对同一批 Java 8 class 做输出对比。若要用于 v0.1 的验收，建议补一轮“同一语料四家输出 + javac 重编译率”的实测。
- **Krakatau 的 finally 行为是从 AST/结构代码推断的**：`Krakatau/java/` 没有 `finally` 关键字（只有保留字表），`SETry` 只有 try/catch；因此判断它“不输出 finally”有较强依据，但具体输出形态（catch(Throwable) + rethrow 还是重复块）没有实测确认。
- **“四者都不用区间分析/relooper”是源码检索结论**：检索不到相关引用；不排除作者在其他文档/论文中讨论过。本文的断言限定在“快照中的实现”。
- **快照会漂移**：CFR/Procyon/Vineflower 都在更新；本文的路径与行号以 §1 的 commit 为准。
- **地图 #1 的 `goto` 措辞需要澄清**：见 §6.3 的“重要澄清”。这是研究结论与地图文本的冲突，不是本票能单方面修改的内容。

## 8. 来源

### CFR（`c414525`）

- 流水线与失败判定：[`CodeAnalyser.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/CodeAnalyser.java)
- 块组装：[`Op03SimpleStatement.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op03SimpleStatement.java)、[`Op04StructuredStatement.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op04StructuredStatement.java)、[`Op03Blocks.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op03Blocks.java)
- 循环/条件/switch/break/finally：[`LoopIdentifier.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op3rewriters/LoopIdentifier.java)、[`ConditionalRewriter.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op3rewriters/ConditionalRewriter.java)、[`SwitchReplacer.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op3rewriters/SwitchReplacer.java)、[`ClassifyGotos.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op3rewriters/ClassifyGotos.java)、[`FinallyRewriter.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op3rewriters/FinallyRewriter.java)、[`FinalAnalyzer.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/parse/utils/finalhelp/FinalAnalyzer.java)
- 结构语句与失败输出：[`StructuredTry.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/structured/statement/StructuredTry.java)、[`StructuredBreak.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/structured/statement/StructuredBreak.java)、[`UnstructuredGoto.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/structured/statement/UnstructuredGoto.java)、[`StructuredFakeDecompFailure.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/structured/statement/StructuredFakeDecompFailure.java)、[`DecompilerComment.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/util/DecompilerComment.java)
- Java 8 重写器：[`LambdaRewriter.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/LambdaRewriter.java)、[`SwitchStringRewriter.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/SwitchStringRewriter.java)、[`SwitchEnumRewriter.java`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/SwitchEnumRewriter.java)
- 文档：[`README.md`](https://github.com/leibnitz27/cfr/blob/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a/README.md)

### Procyon（`fa38a90`）

- 循环/条件：[`LoopsAndConditions.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/LoopsAndConditions.java)
- IR 构建：[`AstBuilder.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/AstBuilder.java)
- goto 消除与优化顺序：[`GotoRemoval.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/GotoRemoval.java)、[`AstOptimizer.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/AstOptimizer.java)
- 支配计算：[`ControlFlowGraph.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/assembler/flowanalysis/ControlFlowGraph.java)
- 输出与 label：[`AstMethodBodyBuilder.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstMethodBodyBuilder.java)、[`JavaOutputVisitor.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/JavaOutputVisitor.java)、[`GotoStatement.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/GotoStatement.java)、[`BreakTargetRelocation.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/BreakTargetRelocation.java)
- for/foreach：[`ConvertLoopsTransform.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/ConvertLoopsTransform.java)
- try/finally：[`TryCatchBlock.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/TryCatchBlock.java)、[`TryWithResourcesTransform.java`](https://github.com/mstrobel/procyon/blob/fa38a90eb74deaa4906a707fc851609064ad510a/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/TryWithResourcesTransform.java)
- 文档：[Java Decompiler wiki](https://github.com/mstrobel/procyon/wiki/Java-Decompiler)

### Vineflower（`b827398`）

- 官方架构说明：[`ARCHITECTURE.md`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/ARCHITECTURE.md)
- 图解析：[`DomHelper.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/decompose/DomHelper.java)、[`FastExtendedPostdominanceHelper.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/decompose/FastExtendedPostdominanceHelper.java)、[`DominatorEngine.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/decompose/DominatorEngine.java)、[`DominatorTreeExceptionFilter.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/decompose/DominatorTreeExceptionFilter.java)
- 语句识别：[`DoStatement.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/stats/DoStatement.java)、[`IfStatement.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/stats/IfStatement.java)、[`SwitchStatement.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/stats/SwitchStatement.java)
- 循环细化/标签/finally：[`MergeHelper.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/MergeHelper.java)、[`LabelHelper.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/LabelHelper.java)、[`FinallyProcessor.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/FinallyProcessor.java)、[`CatchAllStatement.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/stats/CatchAllStatement.java)
- 不可归约：[`IrreducibleCFGDeobfuscator.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/deobfuscator/IrreducibleCFGDeobfuscator.java)
- 失败输出：[`MethodProcessor.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/MethodProcessor.java)、[`ClassWriter.java`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java)

### Krakatau v1（`7022dbe`）

- 结构化主流程：[`structuring.py`](https://github.com/Storyyeller/Krakatau/blob/7022dbec4f3fea8423994b28b9410f8586129ce4/Krakatau/java/structuring.py)
- 结构树与输出：[`setree.py`](https://github.com/Storyyeller/Krakatau/blob/7022dbec4f3fea8423994b28b9410f8586129ce4/Krakatau/java/setree.py)、[`astgen.py`](https://github.com/Storyyeller/Krakatau/blob/7022dbec4f3fea8423994b28b9410f8586129ce4/Krakatau/java/astgen.py)、[`ast.py`](https://github.com/Storyyeller/Krakatau/blob/7022dbec4f3fea8423994b28b9410f8586129ce4/Krakatau/java/ast.py)
- CFG/异常：[`cfg.py`](https://github.com/Storyyeller/Krakatau/blob/7022dbec4f3fea8423994b28b9410f8586129ce4/Krakatau/java/cfg.py)、[`exceptionset.py`](https://github.com/Storyyeller/Krakatau/blob/7022dbec4f3fea8423994b28b9410f8586129ce4/Krakatau/ssa/exceptionset.py)
- 文档：[`README.md`](https://github.com/Storyyeller/Krakatau/blob/7022dbec4f3fea8423994b28b9410f8586129ce4/README.md)
- v2 状态说明：[`README.md`（v2）](https://github.com/Storyyeller/Krakatau/blob/b2362f6296e1fdf7d0e04ca957f5a26bc45490e2/README.md)
