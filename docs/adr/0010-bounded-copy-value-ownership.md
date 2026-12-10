# 有界复制的复制语义与语句归属

[#7](https://github.com/sodekim/kurisu/issues/7) 把 D 有界复制定为 IR-A 的 `analysis::split` 快路径（克隆入口/目标块、重编号、重定向边、给后继 `Phi` 补项），但没有定**值**的归属。它写的是「克隆一个块…不新增值」，而 [#20](https://github.com/sodekim/kurisu/issues/20) 的后果又写「`convert` 按块发语句的正确性依赖 D 克隆块时一并克隆其值」——两句互相矛盾，起因是语句落位规则：`Value.bci ∈ [Block.start_pc, Block.end_pc)`（`src/ir/CONTRACT.md` §3.5）。克隆块与被克隆块的区间完全相同，所以「同一条语句发两遍」是这条规则的算术后果，不是实现疏漏：任何让克隆块沿用原区间的方案都必须换掉归属事实本身。本 ADR 记录 [#22](https://github.com/sodekim/kurisu/issues/22) 的定案：值随块克隆，归属由 `Value.def_block` 承载，并钉死克隆的边界、预算口径与 D→S 的回退落点。

## 决策

**值随块克隆，归属由 `def_block` 承载。** 克隆块 `C'` 块内定义的每个值都拿新 `ValueId`，`def_block = C'`；`op`、`ty`（同一个 `TypeVarId`，不复制类型约束）、`bci`、`effects` 与原值相同或共享，只有 `args` 里的块内引用改指克隆。语句归属从「`bci` 落在区间」改成「`def_block == 本块`」，`bci` 退为块内排序键：`(bci, ValueId)` 不变，而且不再有区间歧义。`bci` 保留原偏移，既不做复制标记，也不给克隆块合成 pc。

**为什么不是「只克隆控制、值共享」。** ADR 0003 的原文是这条路线，它在同一份 ADR 里也把 `Phi` 补项写成「与原作者 pred 相同的值」，内部自洽；但它与 ADR 0002 §3 的 `move_is_legal` 冲突：`move_is_legal` 的 v0.1 版本要求「同一基本块内」，所以克隆块定义的值一旦被使用就是**跨块**使用，必然物化成临时变量，而这个临时变量在克隆块与原块里各要一份声明。同一 `LocalId` 声明在两处，下游消费者就拿不到它，`convert` 必须把声明提升到 LCA（`VarDecl { init: None }`）再在两个副本各发一次 `Assign`。这条代价落在 `convert` + IR-B + golden 三层，还要额外引入「哪个块是副本」这个新事实，`coalesce`/`names` 也得面对同一 `LocalId` 两处声明。值克隆把全部复杂度关在 `analysis::split` 里，`convert` 只多一条「按 `def_block` 分组」，IR-B、`emit` 与既有 golden 都不动。

**克隆的边界：`Term` 改指克隆，后继 `Phi` 只补项。** 被重定向的是**进入** `C'` 的那条边，`C'` 的出边与 `C` 相同，所以 `C'` 的 `Branch.cond`、`Switch.key`、`Return(Some(v))`、`Throw(v)` 一律换成 `clone_of(v)`（`def_block(v) == C` 取克隆，否则取原值），目标块不变。后继 `D` 的 `stack_in` 分三种：

| `D.stack_in[i]` | 处理 |
| --- | --- |
| `Phi` | 补一项 `(C', clone_of(C 那一项的值))`，不新增值 |
| 非 `Phi`，值定义在 `C` 之外 | 克隆仍提供同一个值，各前驱一致，不动 |
| 非 `Phi`，值定义在 `C` 之内 | 前驱不再一致，**v0.1 拒绝**，该区域 D→S |

第三行是唯一需要「新 `Phi` + 支配域内使用点重写」的情形：那是一次局部 SSA 重建（使用点按支配域切分，`Term` 与 `stack_in` 一起改），失败模式多而收益小——javac 的块边界上极少带非 `Phi` 的活值（`stack_in` 多数为空）。它是 v0.2 的事，不是 v0.1 快路径。

**`uses` 重算不做额外约束。** `split` 返回前重算 def-use。克隆值继承块内使用，所以不会有克隆值凭空变成 `uses == 0` 被死值规则吃掉；`uses == 0` 的 effect-only 节点在原块与克隆块**各落一次语句**，这正是复制的语义。未被克隆的外部值因补项多一次使用，可能从「单次使用内联」翻成「多次使用物化」：允许。它只改输出形状、不改语义，而禁止它等于让分析 pass 去猜 `convert` 的成本模型。

**预算：`max_copy_blocks` 数去重后的被克隆块数。** 一轮 = 一次完整的 `structure` 尝试 + 一次 `split` 应用；同一个块在整次 `structure` 里最多克隆一次（按 `start_pc` 记账，克隆块与原块同区间，重编号不影响记账），克隆值不计费——值数上界由「每副本不超过该块的值数、副本不超过上限」隐含，`visit`/`work` 已按「克隆块数 + 重定向边数」计费。`max_split_rounds` 数轮而不是候选尝试次数。这样 `max_copy_blocks = 64` 与 `max_split_rounds = 5` 各自都有意义：不能因为一轮只克隆一个块，就让 5 轮把 64 卡死。

**D→S：该区域进 `Dispatch`，过滤不重试。** 候选先剔除不可克隆的块（虚拟块、handler 入口、`start_pc`/`end_pc` 与异常范围边界重合、`stack_in` 含 `Phi`、克隆值流向非 `Phi` 槽位），再按 `(start_pc, BlockId)` 升序取。被剔除的候选不换目标重试；应用后重跑仍无法闭合、或预算耗尽，都落到「该区域进 `Region::Dispatch`」，不升级成整方法 dispatcher（那是 `work`/`visit` 耗尽与深度超限的落点，且受「方法有 handler 就退占位体」的 guard 约束），已进 `Dispatch` 的块不再作为候选。理由是别在 D 上做组合搜索把预算烧在无收益的克隆组合上：S 已是安全网，D 只做快路径。

**新增 `DiagCode::CopyRejected`。** 它是 warn、退出码 0，与 S 的原因码**成对出现**，沿用 `StructDispatchUnsound` 与触发它的预算码并排的既有做法。不加这个码的话，「这条 S 本该由 D 救但被快路径拒了」和「这条 S 本来就该 S」会混进同一个 reason，`#18` 按 reason 取最大项收窄循环时看不出来。不拆成多个码：预算耗尽已有 `CopyBudgetExceeded`，语义不安全的那几种拒绝理由不需要分开计。

## 考虑过的选项

- **只克隆控制、值共享（ADR 0003 的「不新增值」）**：被拒。跨块一律物化，克隆块定义的值必然需要在 `convert` 里做声明提升；代价落在三层且要新增「块是副本」的事实，见上。
- **`Block.defs: Range<ValueId>`（`lift` 按块连续分配）**：被拒，延续 [#20](https://github.com/sodekim/kurisu/issues/20) 的理由。它给 `lift` 加了分配顺序约束，而且克隆要往区间里插值；`def_block` 只是一个指向，不约束任何分配顺序。
- **`ValueArena` 的并行数组 `block_of: Vec<BlockId>`**：被拒。`uses` 是因为要被 def-use 反复重算才做成并行数组；`def_block` 是定义时写一次的事实，多一个与 `values` 必须等长同步的数组只是多一处能漂的地方。
- **克隆块分配合成 pc（`code_len` 之后的偏移），让区间规则继续成立**：被拒。会打坏 `Region::Switch` 里 `convert` 按目标 `start_pc` 排序输出 case、打坏 Try 的「`start_pc` 落在异常范围内即被覆盖」判定（克隆块会掉出 try），并让 `--dump=cfg` 的 `pc=` 变成假数，与不变量 10「`bci` 是字节码绝对偏移」冲突。
- **克隆值打「复制标记」字段，而不是 `def_block`**：被拒。克隆块在后续轮次里仍可能成为克隆目标（`C'` → `C''`），两态标记分不出三层以上；要分清就得再存副本序号，等于把 `def_block` 拆成两个必须互相一致的事实。
- **后继 `stack_in` 非 `Phi` 槽位时建新 `Phi` + 支配域重写**：v0.1 被拒，见上表第三行。不是永远不做，是 v0.2 的局部 SSA 重建。
- **`max_copy_blocks` 按克隆值数计**：被拒。ADR 0005 的常数表已经写「累计克隆块数」，改口径要连带改那张表；而值数上界由块体大小隐含，不需要新字段。
- **一轮只克隆一个块（把 `max_split_rounds` 当初创上限）**：被拒。5 轮会把克隆数卡在 5，`max_copy_blocks = 64` 永远不生效。
- **D 拒绝后换块重试、或做多轮组合搜索**：被拒。见「过滤不重试」。
- **把 D 拒绝并入 S 的原因码，不加 `CopyRejected`**：被拒。`#18` 的收窄循环按 reason 计数，混在一起的码无法支撑「哪些 S 边值得补 D」的判断。
- **`--dump=cfg` 给克隆块加 `copy=of b<n>` 标记**：被拒。那需要一个 `Block.copy_of` 字段，而除了 dump 没人读它；同 `pc=` 的 `b10` 与 `b3` 已经是克隆的证据，`--dump=values` 的 `blk=` 给出归属。

## 后果

- `src/ir/CONTRACT.md`：§1/§2 的 `analysis` 与 `convert` 描述；§3.2 `Value.def_block` 与克隆取值；§3.4 不变量 1/7/10 与新增 14（并把原先误置在 §3.5 之后的 12/13 归位）；§3.5 归属规则改写；新增 §3.6；§7 `DiagCode::CopyRejected`；§7.0 计数口径；§7.2 一行；§8.3 `blk=` 列；§9 指向本 ADR。
- `GLOSSARY.md`：新增 **复制块**。
- 本 ADR **取代** [`docs/adr/0003-control-flow-structuring.md`](0003-control-flow-structuring.md) 里「`Phi` 补项取与原作者 pred 相同的值，不新增值」与 [`docs/adr/0007-ir-a-write-array-monitor-nodes.md`](0007-ir-a-write-array-monitor-nodes.md) 后果里「`convert` 按块发语句的正确性依赖 D 克隆块时一并克隆其值」的两句描述；两处各加一行指向本 ADR 的注记，正文不改写。
- 没有新增 `Region` 形状、没有新增预算字段、没有改模块依赖图；`StructureStats` 字段不变，`CopyRejected` 的次数走 `reasons`。
- [v0.1 规格与里程碑收敛](https://github.com/sodekim/kurisu/issues/13) 的规格章节直接引用本 ADR，不再重写克隆语义。D 的 T1 fixture 至少覆盖两条：目标块无 `Phi`、后继 `Phi` 补项后重编译通过；克隆值流向非 `Phi` 槽位 → 该区域 `Dispatch` 且 `CopyRejected` 出现在 stderr。
- 实施顺序里 D 仍排在 E/S 之后（原型结论：D 与「不可归约」和「跳进循环体」是同一个失败模式，但验收要单独看 `Phi` 补项与 `def_block` 重映射）。
