# 控制流结构化与可编译回退

`#3` 比较了 CFR、Procyon、Vineflower、Krakatau 的结构化算法，推荐“后支配 follow-node + 自然循环 + 有界拆分”；`#6` 把 IR 钉成两段式并让 `structure` 只读 IR-A、产出纯控制 `Region` 树，但把算法、识别谓词与回退边界留给本票。Java 没有可编译的 `goto`，所以回退不能是“输出伪码”，必须是合法的 labeled `break`/`continue`、labeled block 或 dispatcher。本 ADR 记录 `#7` 的选型、识别条件、E/D/S 回退分层与度量方式。

本 ADR 原编号 `0002`，合并到 `main` 时 `#8` 的 `0002-type-expression-boundary.md` 已先落地，故重编号为 `0003`。

## 决策

### 算法骨架

- `structure` 只读 IR-A，**outside-in 区域递归**（显式栈），产出 `StructureOutput`（`RegionArena` + `StructureStats`）；只做图论，不碰表达式。
- `analysis` 全图各算一次 `idom`/`ipdom`（Cooper-Harvey-Kennedy，RPO + 反向图 + 虚拟出口）。区域内的 follow 用**以区域出口封顶的局部后支配**，不直接拿全局 `ipdom`。
- 自然循环由回边 `latch → header` 且 `header` 支配 `latch` 识别；循环体 = 被 `header` 支配且能到达 `latch` 的块；按 header 的支配深度建循环森林。SCC 入口数 > 1 判不可归约。
- label 在 Region 树建完后单独一趟物化：在源与目标的 LCA 分配，只在被 `Break`/`Continue` 引用时生成，按 Region 树前序首次引用稳定编号；最内层目标用无 label 的 `break`/`continue`。

### 识别谓词与输出形态

**`If`**
- 每个 `Term::Branch` 产一个 `If`，不做 `&&`/`||`/`?:` 合并（归 `#8`）。
- `follow` = 当前区域内以区域出口封顶的 `ipdom(branch)`；`then_` 取“不是 follow 的那一侧”，`else_` 在另一侧非空时存在。
- 条件极性（`if (c)` 还是 `if (!c)`）由 `convert` 读 `Term::Branch` 决定，`Region` 不存极性。
- 两侧都以 `Return`/`Throw` 终止、无共同 follow 时 `follow = None`；`if_true == if_false` 退化为 `Seq`。
- 闭合判定：一侧可闭合 = 单入口，且所有出口 ⊆ {`follow`, 外层逃逸, `Return`/`Throw`}。

**循环**
- `While`：`header` 是回边目标且支配所有 latch；`header.term` 是 `Branch`，恰好一个后继在循环外（即 `follow`），另一个在循环内；循环体单入口。
- `DoWhile`：`header` 无顶部条件分支；循环体内**恰好一个** latch 的 `Term::Branch` 一边回 `header`、一边出循环。多于一个 latch 就降为 `Infinite`，因为 `Region::Loop` 不存 latch，`convert` 必须能唯一找到它。
- `Infinite`：其余情况；出口只能是 `Break`/`Return`/`Throw`。`follow` 在所有 `Break` 目标唯一时给出，否则 `None` 并给每个 `Break` 物化 label。
- 到 `header` 的边是 continue，到 `follow` 的边是 break；其余边按 E/D/S 处理。

**`Switch`**
- 只在所有 case/default 目标都能在 `follow` 闭合时生成 `Region::Switch`；`follow = ipdom(header)` 封顶到区域出口。
- `cases` 按 key 升序存，`convert` 按目标 `start_pc` 排序输出；多个 key 指向同一目标时重复 key；`default` 目标等于 `follow` 时为 `None`，否则按目标 bci 落在任意位置；case 目标等于 `follow` 时用 `Break` 叶子表示空 case。
- fallthrough 不另存字段：case body 的终结符是 `Goto(下一个 case 入口)` 就是 fallthrough，是 `Goto(follow)` 就补 `break`；跳到非相邻 case 时先按 bci 重排，重排后仍非相邻就进 D/S。
- 闭合失败**不**降级成 if 链（那需要 structure 造比较值，违反只读），直接进 D/S。
- `tableswitch`/`lookupswitch` 在 Region 层无差别；String/enum switch 按 javac 脱糖形态输出，不还原糖。

**`Try`**
- 区域入口块的 `start_pc` 等于某异常范围的 `start_pc` 时，**先**建 `Try`（优先于同起点的 `Loop`/`If`）。
- 异常边不参与支配/后支配/`follow`/`can_close`；body 的块集合限制在 `[start_pc, end_pc)`，各 handler 以 handler 块为入口独立递归；`Try` 对外的正常出口是 `end_pc` 块。
- body 内的 `Return`/`Throw`/跨范围 `break`/`continue` 照常走叶子或 E；handler 内跳到 Try 外仍是普通边，按 E/D/S 处理。
- 范围只允许嵌套或不相交；部分重叠、共享 handler、`finally` 匹配归 `#9`；`finally_` 在 `#9` 给出匹配前恒为 `None`。

**`for` / for-each**
- `structure` 只产 `While`/`DoWhile`/`Infinite`；从 `Region::LoopKind` 删除 `For`，`Stmt::For` 保留。
- `for` 与 for-each 由 IR-B 的 `passes` 从 `Stmt::While` 提升；结构层不做 init/update 判断，避免表达式感知。

### 回退边界：E / D / S

Java 的合法定向跳转只有 `break`/`continue` 到外层标签或循环头：labeled block + `break` 只能到达块的**末尾**，`while(true)` + `continue` 只能回到**顶部**，两者都表达不了“跳到区域内任意块”。因此不设“区域级 `while(true)`”独立降级层；`while(true)` 只是 `LoopKind::Infinite` 的正常形态。

| 层级 | 触发 | 手段 | 是否计入回退 |
| --- | --- | --- | --- |
| **E 结构化逃逸** | 边目标正好是当前区域 LCA 的出口或外层循环头 | labeled `break`/`continue`、labeled block | 否 |
| **D 有界复制** | 入边进入区域内部、前向跳进循环体、不可归约 SCC 多入口 | 克隆入口/目标块，把多入口变成单入口 | 是 |
| **S dispatcher** | 剩余任意目标边、D 超预算、区域深度超限 | 方法级 `while(true) { switch (state) { ... } }` | 是 |

**D 的实现约束**
- D 是 `structure` 之前的 IR-A 图变换（`analysis::split`），输入输出都是 IR-A；重建时重编号，保持 `blocks[i].id == BlockId(i)`，`BlockId` 在 `Term`/`Phi`/`handlers` 中同步重映射。
- 克隆一个块，重定向一条边，并给后继的 `Phi` 补 `(clone, 与原作者 pred 相同的值)` 项，不新增值。（值的身份由 [ADR 0010](0010-bounded-copy-value-ownership.md) 定案：克隆块连同块内值一起克隆，补项取克隆值；本句的「不新增值」已作废。）
- v0.1 只实现快路径：目标块自身无 `Phi`；目标块自带 `Phi` 时直接进 S。
- 预算沿用 `Budget.max_copy_blocks = 64`，最多 `max_split_rounds = 5` 轮；候选按 `(start_pc, BlockId)` 确定性选取。
- 禁止克隆 handler 入口与异常范围边界上的块（重复的 `start_pc` 会破坏 Try 边界识别）；monitor 配对不因克隆改变——克隆在重定向路径上执行同一段指令，动态配对不变。
- 复制不改变语义：每条路径仍只执行一次克隆块，异常范围按 pc 匹配，克隆块沿用原 `start_pc`/`instrs`。

**S 的实现约束**
- 新增纯控制节点 `Region::Dispatch { entry: BlockId, blocks: Vec<RegionId> }`；每个 `blocks` 元素是 `Region::Block`，`entry` 是其中之一。
- 状态编号按 `blocks` 顺序分配；状态转移从这些块的 `Term` 读取；`Dispatch` 的状态图可以有环，Region 树仍无环。
- `convert` 把 `Dispatch` 降级为现有 `Stmt`：`While(true)` + `Switch(state)` + `Assign` + `Continue`，**不新增 `Stmt` 变体**。
- state 变量的 `LocalId`、`VarTable` 条目、`Phi` 在 case 入口的物化，都是 `convert` 的职责，归 `#8`/`#13` 细化。
- S 是最后手段，语义精确且必定可编译；只有 S 也无法降级时才返回 `DiagError`，stub/空体策略归 `#18`。

**触发判定**
1. `can_close` 失败：目标在 LCA 出口/外层循环头 → E；否则 D → S。
2. 入边进入区域内部或跳进循环体：D → S。
3. 不可归约 SCC（入口数 > 1）：D → S。
4. 预算/深度超限：直接 S。
5. S 仍失败：`DiagError`（`#18`）。

### 度量与收窄

- `structure::structure` 返回 `StructureOutput { arena, stats }`；`StructureStats` 是每方法统计，字段见 `src/ir/CONTRACT.md` §7。
- 回退率 = 用到 D 或 S 的方法数 / 有 `Code` 的方法数；分母排除 abstract/native。另报 S 率与 escape 率（可读性）。
- T1：每个回退层级/原因各一个 fixture，golden 断言 `fallback_level` 与 `reason`；T1 的常规 fixture 上 S 必须为 0，S 的专用 fixture（不可归约/畸形 CFG）单独标注期望级别。
- T2：语料出直方图，存 `corpus/baseline.toml`（存储归 `#18`）；v0.1 不设硬百分比门，只设“D+S 不得比 baseline 回退超过 0.5pp”。
- 收窄循环：每次发布取 T2 里 count 最大的 reason，补一个 fixture、实现对应模式；baseline 只降不升。

### 实施顺序

1. `analysis`：`idom`/`ipdom`、自然循环、SCC 入口数、`follow`/`can_close` 工具与手写 CFG 单测。
2. `structure`：`Seq`/`Block`/`If`/`While`/`Infinite` + E 逃逸与 label 分配，Region dump 可 golden。
3. `structure` + `convert`：`Region::Dispatch` 与最小降级（`Stmt::While/Switch/Assign/Continue`），让任何方法从这一刻起都有可编译出口。
4. `DoWhile` + `Switch`（顺序、fallthrough、default）。
5. `Try` 边界 + `catch`（`finally` 等 `#9`）。
6. D 的有界复制快路径。
7. T1 每层/每原因 fixture、T2 直方图与 baseline 收窄。

## 考虑过的选项

- **Procyon 式支配 + 支配边界、无显式后支配**：被拒。follow 隐式地由支配集和块顺序实现，区域内的汇合点难以封顶，回退判定会退化成启发式。
- **Vineflower 式 SCC + 扩展后支配、inside-out 语句图**：被拒。对畸形 CFG 更鲁棒，但 label 作用域与 Java 词法嵌套的判断被推后，且与 SSA/表达式层耦合；outside-in 更适合“先定区域、再定 label”的契约。
- **区间分析 / relooper / Cifuentes 路线**：被拒。四份工业实现都没有采用，javac 8 的输出也不需要；引入新失败模式而不增加覆盖面。
- **四层线性回退（E → 区域级 `while(true)` → D → S）**：被拒。`while(true)` 单独不增加表达能力，不能把任意目标边变成合法跳转；它只是 E 的载体或 S 的外壳。
- **dispatcher 作为 `convert` 的旁路结果**：被拒。`Region` 不再覆盖所有方法，回退路径无法独立 golden，违反 ADR 0001 的“Region 可独立 golden”。
- **`structure` 直接产出 `LoopKind::For`**：被拒。要判断 init/update 的语句形态，违反“structure 只做图论”；`For` 是 IR-B 的糖。
- **在 `structure` 内部复制块、不做 SSA 重映射**：被拒。克隆块的 `stack_in` 与后继 `Phi` 会错；D 必须是 IR-A 图变换。
- **`Switch` 闭合失败时降级为 if 链**：被拒。需要 structure 造 `==` 比较值，违反只读；直接 D/S。
- **`Try` 在 Loop/If 之后建**：被拒。javac 的异常范围可以从循环头开始，后建会把 try 错放进循环体内。
- **v0.1 设硬性 D+S 百分比门**：被拒。还没有语料数据，先设“T1 零 S + T2 防回退”，等基线稳定后再谈上限。

## 后果

- `src/ir/CONTRACT.md`：§2 生命周期改为 `StructureOutput`；§4 新增 `Dispatch`、删除 `LoopKind::For`、补 If/Loop/Switch/Try/Dispatch 不变量；§7 新增 `StructureStats`、`FallbackLevel`、`StructTargetInterior`、`StructJumpIntoLoop` 与 `max_split_rounds`。
- `#16` 的原型切片：手写 CFG 覆盖 diamond if/else、无 else、嵌套 if、`while`、`do-while`、switch fallthrough、嵌套循环 + labeled `break/continue`、双入口不可归约 SCC、前向跳进区域内部、多出口 `while(true)`；再加 6–8 个 javac 8 fixture 做同构验证。异常/try 不在 `#16` 范围，D 快路径可选，S 骨架必须在。
- `#9` 接管 `finally` 匹配、部分重叠的异常范围、共享 handler；`#8` 接管条件合并、`for` 提升与 `Phi` 物化；`#18` 接管预算常数、stub/空体与基线存储；`#17` 接管 dump 文本与原因码序列化。
- D 的 `analysis::split` 是新增的 IR-A 变换；v0.1 快路径覆盖不了的目标块 `Phi` 直接进 S，S 始终是安全网。
- Region 可以独立 golden，包括 `Dispatch`；`convert` 之后 `Cfg`/`ValueArena`/`RegionArena` 仍可丢弃。
