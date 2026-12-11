# 单方法预算与降级边界

`#6` 把 `Budget` 挂进 `diag` 并要求“预算默认值显式化”，但数值只是起点；`#7` 定了 E/D/S 三层回退与 `StructureStats`，把“预算耗尽直接 S”写成触发条件却没给常数；`#12` 定了 `--struct-limit` 必须存在（test-only）并把语义留给本票；`#17` 定了占位体形态与退出码。本 ADR 记录 `#18` 的预算常数、计数形态、每个阈值的落点、test-only 开关与测量方式。数值起点取自 `research/rust-prior-art` §7.3（ddc / jcdc 的量级），用 kurisu 的语料基线校准。

## 决策

### 预算形态：纯计数、单方法

- 所有预算都是 `usize` 计数，**产品代码不读时钟**。`Instant` 只允许出现在诊断日志与测试 harness；T1 的双跑逐字节、T2 基线可比都依赖这一点，ddc 把方法级 wall-clock deadline 换成确定性计数正是为了 worker 竞争下不翻转形状。
- 预算按方法：`structure` 入口用 `Budget::cursor(entry_blocks)` 造一次 `BudgetCursor`，`n = Cfg.blocks.len()`（含虚拟 entry/exit 与 handler 块）。`n` 在入口冻结，D 复制产生的块只消耗 `work_left`，**不抬高天花板**——否则 split 可以给自己挣预算。
- 不设类级或全局预算：类级预算会让“同一方法在类里的位置”改变输出形状；总成本是方法数 × 方法预算，线性可控。类级只有 harness 的外部看门狗。
- 不新增 values 预算：value 数 ≤ 指令数（`dup` 只加引用），已被 64KB 方法体上界覆盖。
- `visit` = 一次区域出栈并尝试识别；`work` = 一次块或边的检查；克隆按「被复制块数 + 重定向边数」计费。

### 常数表

| 字段 | 默认值 | 计量 | 来源 |
| --- | --- | --- | --- |
| `max_blocks_per_method` | **4096** | lift 后、structure 前的块数 | research §7.3；ddc 在 ≥2100 块直接 stub |
| `max_struct_depth` | **256** | Region 树深度 | `#6` 既定；jcdc 的 64 是防自引用递归，不是同一件事 |
| `max_lambda_depth` | 8 | `lambda` 阶段递归反编译 impl 方法的深度 | ADR 0008 起点，待 T2 校准 |
| `visit_per_block` / `visit_base` | **8 / 128** | 区域出栈次数 = `8n + 128` | research §7.3 / ddc `8n+128` |
| `work_per_block` / `work_base` | **128 / 600_000** | 块/边检查次数 = `600_000 + 128n` | research §7.3 / ddc `600000+128n` |
| `max_copy_blocks` | 64 | 累计克隆块数 | `#7` 既定 |
| `max_split_rounds` | 5 | split 轮数 | `#7` 既定 |
| `max_type_rounds` | 8 | 类型求解轮 | `#6`/`#8` 既定，本票不改 |
| `max_sugar_rounds` | 8 | 糖判断轮 | `#6`/`#8` 既定，本票不改 |
| `max_inline_cost` | 8 | 内联代价 | `#6` 既定，本票不改 |
| `max_method_bytes` | 65535 | JVM `code_length` 上限 | 不是策略，是硬约束 |

### 每个阈值的落点

| 阈值 | 触发点 | 落点 | 退出码 |
| --- | --- | --- | --- |
| `max_blocks_per_method` | lift 后、structure 前 | 不进结构化，直接占位体 | 4 |
| `max_struct_depth` | 区域递归中 | 该区域 → dispatcher；被降的是方法级区域且方法有 handler → 占位体 | 0 / 4 |
| `visit` 耗尽 | structure 中途 | 方法级 dispatcher（同 guard） | 0 / 4 |
| `work` 耗尽 | structure / split 计费 | 方法级 dispatcher（同 guard） | 0 / 4 |
| `max_copy_blocks` / `max_split_rounds` | `analysis::split` | 该区域 D→S（`#7` 既定） | 0 |
| `max_type_rounds` / `max_sugar_rounds` / `max_inline_cost` | types / passes | 既有降级阶梯（`#8`），不改 | 0 |
| `max_lambda_depth` | `lambda` 阶段递归 impl 方法 | 该调用点走到第 3 档：方法级占位体 + `Unrepresentable` | 4 |

降级链因此是四段：E 结构化逃逸（不计回退）→ D 有界复制 → S dispatcher → 占位体。E/D/S 都是 exit 0，只有占位体是 4。

### 方法级 dispatcher 的可靠性边界

整方法 `while(true) { switch (state) }` 会抹掉原方法的所有异常范围：javac 照样接受，语义却静默变了。所以**只有 `handlers.is_empty()` 的方法允许整方法 dispatcher**；有异常表就退占位体，码 `StructDispatchUnsound`。区域内的 dispatcher（`Try` body 里的子区域）不受此限，外层 `Try` 仍然包着它。

monitor 不需要单独 guard：裸 `MonitorEnter`/`MonitorExit` 在 emit 层本就不支持（`src/emit/CONTRACT.md`），自然落到占位体。

### 原因码

新增四个，同时进 `src/ir/CONTRACT.md` §7 枚举与 §7.2 归属表：

| 码 | 场景 | 严重度 | 退出码 |
| --- | --- | --- | --- |
| `MethodTooLarge` | 块数超硬上限 | error | 4 |
| `StructVisitExceeded` | visit 耗尽但 dispatcher 成功 | warn | 0 |
| `StructWorkExceeded` | work 耗尽但 dispatcher 成功 | warn | 0 |
| `StructDispatchUnsound` | 预算降级要整方法 dispatch，但方法有 handler | error | 4 |

一个阈值一个码，T2 直方图才能按 reason 分开数、收窄循环才能取最大 reason。`StructDispatchUnsound` 与触发它的预算码会同时出现在 stderr：一个记原因，一个记后果。`StructDepthExceeded` / `CopyBudgetExceeded` 保留原语义。

### test-only 开关

`--struct-limit=<n>` 只覆盖 `max_struct_depth`（绝对深度，不是比例），`n=0` 让任何要建区域的块立刻超限。它不进 `--help`，意图就是让正常方法也能被压进回退；其余预算不开口子，单测直接构造 `Budget`。

两条 fixture 规矩：强制回退的 T0 用例必须是 handler-free 方法、期望退出码 0；另一个「有 handler + `--struct-limit=0`」的用例期望 4，专测 `StructDispatchUnsound`。

### 测量与基线

- 时间只做报告不做门：T2 harness 记每方法 `structure` 墙钟（p50/p99/max）与每段语料的进程峰值 RSS，写进 `corpus/baseline.toml` 的 `[timing]`，不参与 ratchet；per-class 120s 外部看门狗到点算**测试失败**，说明计数预算漏了爆炸点，按 bug 修。
- 超限次数进基线：每个阈值的触发次数从 `StructureStats.reasons` 落进 `corpus/baseline.toml`，ratchet 是「计数必须相等或更低」。同一 commit + 同一语料 + 纯计数预算 = 逐方法结果相同，所以这条比 `#7` 的 D+S 0.5pp 更严也更简单；两者不冲突，分别管预算分布与回退率。
- v0.1 不做 per-method 内存插桩（Rust 稳定版没有便宜的 per-method 分配计数），内存上界靠 4096 块 × 64KB 方法体这条结构上界。

> **v0.2 修订（[ADR 0026](./0026-t2-unit-baseline-ratchet.md) §3/§7）**：T2 改为单元级输入后，`reasons` 是报告项（分母随写出面增长，逐码计数不再执行本节「计数必须相等或更低」的门），看门狗从 per-class 120s 改为按单元，`[timing]` 只留 `total_ms` 与 `peak_rss_kb`。

## 考虑过的选项

- **墙钟 deadline 或墙钟兜底**：被拒。ddc 的教训是 worker 竞争下同一输入会输出翻转；kurisu 的 golden 与基线都需要逐字节可比。
- **只保留块数上限与深度，不要 visit/work**：被拒。深度只抓深嵌套，抓不住宽方法的二次方膨胀；work 是确定性的总闸。
- **类级预算**：被拒。会让方法在类里的位置改变输出形状。
- **票面原措辞「原因注释 + 空体（非 void 补默认 return）」**：被拒。注释违反 `#17`「emit 不带诊断文案」，空体 + 默认 return 会把失败吞成静默错值；`#17` 的 `throw new UnsupportedOperationException("kurisu: <CODE>")` 在运行时是响的。
- **`research/rust-prior-art` §7.3 的「平坦 goto 体（每块一个标签 + goto）」**：被拒。Java 没有 goto，`#7` 的 E/D/S 就是它的可编译等价物。
- **照 ddc 在 ≥2100 块直接 stub**：被拒。2100 以下的大方法用 dispatcher 还能保住语义；硬上限放到 4096，被拒的是病态输入而不是“大”。
- **有 handler 也整方法 dispatch（逐 case 包 try）**：v0.1 被拒。要按块重放异常范围，属于 `#9` 的复杂度；先诚实地占位。
- **阈值走环境变量或 Cargo feature**：被拒。预算数值只活在 `diag::Budget::default()` 与契约表里；调数值是普通提交，不触发 ADR 变更。
- **把时间也放进 ratchet**：被拒。机器噪声会让门变成 flaky；时间只报告。

## 后果

- `src/ir/CONTRACT.md` §7：`Budget` 拆成硬上限与软预算 rate 字段，新增 `BudgetCursor` 与 `Budget::cursor`、预算归属表、方法级 dispatcher 的 handler guard；`DiagCode` 加四码，§7.2 加四行；§8.6 补 `--struct-limit` 的 test-only 位置。
- T0 需要两条新 fixture：handler-free 方法 + `--struct-limit=0`（期望 0），带 handler 方法 + `--struct-limit=0`（期望 4）。
- T2 的 `corpus/baseline.toml` 增加每阈值触发计数与 `[timing]` 段；schema 本身仍由 `#13` 收口。
- `#13` 的规格章节直接引用本 ADR 的常数表，不再重写数字。
- 硬上限将来若要抬高，是改常数；要改变“超限产出什么”才是改本 ADR。
