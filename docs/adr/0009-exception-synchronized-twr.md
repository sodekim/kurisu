# 异常、synchronized 与 try-with-resources 还原

`#6` 把异常表钉成 IR-A 的一等公民（`Cfg.handlers` 独立于普通 `succ`），`#7` 定下 `Try` 的边界规则并把 `finally`、部分重叠、共享 handler 留给本票；`#20` 已把 IR-A 的 monitor 节点与 `convert` 直译钉进 [`docs/adr/0007-ir-a-write-array-monitor-nodes.md`](./0007-ir-a-write-array-monitor-nodes.md)，本票只要求 IR-B 上 enter/exit/catch 体用同一个 `LocalId`。本 ADR 只定**源码级识别规则**：什么字节码形态算 `catch` / `finally` / `synchronized` / `try-with-resources`、优先级与嵌套、复制体归属、合成与回退形态。所有形态都用 `javac 1.8.0_504` 与 `JDK 25 --release 8/9` 实测过。

## 决策

### 恢复单元：处理器组

异常表是 `(range, catch, handler)` 三元组的扁平列表，一个源码构造会摊成多条：multi-catch 同 handler 多 type；`try (r) { return ... } catch (IOException)` 的 catch 被切成 `[0,42)` 与 `[44,84)`；`finally` 与 `synchronized` 天然是同 handler 多段（`syncLoop` 3 段 + 自覆盖段）。

- **处理器组（Handler Group）**是识别单元：共享同一 `handler` 块的异常表条目归一组，组内按异常表顺序保留 `kinds`（`Type`/`Any`）与 `covered` 区间集合。
- 分组前丢弃**自覆盖条目**：`handler` 落在该条目自身 `[start_pc, end_pc)` 内的（如 `[17,20) → 17`）。它只让 handler 自身继续受保护，任何 Java 源码都表达不了，且不产生可观察语义（`monitorexit` / `addSuppressed` 在正确持锁/非空时不会抛）。
- 同一 handler 的不同 `kinds` 的 `covered` 必须完全相同，否则按部分重叠处理；`Any` 与 `Type` 混挂同一 handler 也不可表达。两者都归 `TryOverlap` 方法级拒绝。

### 关系判定与嵌套

两两判关系时**不用 pc 区间，用正常可达块集合**：`A` 的块集合 = 从方法入口经普通边（不含异常边）可达、`block.start_pc ∈ covered(A)` 的块；这个集合只用于判包含，不等于 `Try` 的 body（见下节）。这样 `try { synchronized (l) { ... } } catch (RuntimeException e)` 的外层 catch 范围虽然盖住了同步 handler 的入口 pc，也不会误判。

- 真包含 → 嵌套（内层先建，外层 body 扣掉内层已消费的块）；
- 相等且 handler 不同 → 同一 `Try` 的兄弟子句（`try { ... } catch (E e) { } finally { }` 在 catch body 为空时就会退化成相等）；
- 不相交 → 并列；
- 其余（交叠但不包含）→ **部分重叠**，方法级拒绝（`TryOverlap`）。

### 识别优先级

同一 range 会被多个候选同时覆盖（TWR 的 suppression 区间也落在外层用户 catch 的范围里），所以顺序固定，不依赖遍历顺序：

1. **机器码 handler**：TWR 的 suppression handler（`astore s; aload primary; aload s; invoke Throwable.addSuppressed`）、TWR 的 primary 捕获 handler（`astore t; aload t; astore primary; aload t; athrow`）、synchronized 的出口 handler（`astore t; aload lock; monitorexit; aload t; athrow`）。认出来的从用户构造候选里剔除。
2. **finally**，判据见下节 —— `catch (Throwable t) { F; throw t; }` 与 `finally { F }` 的 handler 形状相同，**只能靠「正常导出点是否存在同构复制体」区分**，不能靠形状猜。
3. **typed catch**（`CatchKind::Type` 的组）。
4. **catch-all catch**（其余 `Any` 组），也是 finally 判据不成立时的落点。

### structure 的职责

`structure` 仍然只做图论：

- 区域入口块的 `start_pc` 等于某处理器组的最小 `start_pc` 时**先**建 `Try`（沿用 `#7` 的优先级）。
- `Region::Try.body` 由普通 outside-in 区域递归产出，从组入口到 follow；**body 不被单区间或 covered 集合裁剪**。多段组（`synchronized` / `finally` / TWR）的各段正是靠范围外的收尾块（`monitorexit` 后的 `goto`、finally 复制体、close stub）连成一个区域，`structure` 不认识它们，也不该认识。
- `covered` 只决定「在哪个块开 `Try`」与「哪些 handler 块属于它」；`Region::Try` 不新增字段。
- handler 入口块不进 body（异常边不参与正常可达），各以 handler 块为入口独立递归。
- `follow` = covered 出口块的局部 ipdom；不唯一时封顶到外层区域出口（同 `#7`）。

### finally

只有五条全满足才折叠，否则保留 javac 的脱糖形态：

1. 该 `Try` 恰有一个 `catch_all` 子句；
2. handler 体恰为 `F + throw(t)`，`t` 全文只被这个 `throw` 用一次；
3. `F` 的所有路径正常完成（不含 `return`/`throw`/`break`/`continue`）；
4. try body 的**每个**终结符（`Return`/`Throw`/`Break`/`Continue` 与正常落入 follow）前紧邻一段与 `F` 同构的语句序列；
5. `F` 与各复制体不超过预算条数（常数归 `#18`）。

同构比较是结构等价 + `ValueId` 对角合一：复制体是同一段字节码的另一份实例，值 id 必然不同；`LocalId` 必须相同。折叠结果 `Try { body 去掉复制体, catches: [], finally_: F }`，嵌套 finally 由内向外折。

**故意不支持 abrupt finally**（`try { return n; } finally { return -n; }` 这类，handler 不以 `athrow` 收尾）：不在 canonical 内，保留脱糖形态即可，语义本来就对，语料里也罕见。

### synchronized

javac 的块级同步形态固定为 IR-B 上的：

```text
Seq[ VarDecl(saved, init), MonitorEnter(saved),
     Try { body, catches: [Any → Seq[MonitorExit(saved), Throw(t)]] } ]
```

折叠条件：`saved` 只有一个定义、全部使用点都是 monitor；`Try` body 的每个终结符前紧邻 `MonitorExit(saved)`；catch 体恰为那两条；三处 lock 是同一个 `LocalId`（不是重新求值的表达式——`synchronized (this.lock)` 重读字段会改变语义）。满足则折叠为 `Synchronized { lock: init, body' }`，把 `init` 放回 `lock`（求值点不变、仍是单次求值）；`saved` 还有别的使用点时保留声明，写 `synchronized (saved)`。方法级 `ACC_SYNCHRONIZED` 只由 emit 打修饰符，不参与 body 折叠。

### try-with-resources

major 52 里至少两代形态，都要认：

- **A（javac 7/8）**：`aconst_null; astore primary`；body；每个出口 `if (r != null) { if (primary != null) try { r.close() } catch (Throwable s) { primary.addSuppressed(s) } else r.close() }`；body 的 `catch Throwable t` 把 `t` 存进 `primary` 后重抛；异常在时再走一份同样的 close 序列。
- **B（javac 9+ `--release 8`，JDK 25 实测）**：没有 `primary` 局部；close 在 handler 里，抑制挂在入站异常 `t` 上；初始化表达式可证非 null 时省掉 null 检查。

判据四项，**不要求 body 捕获 handler 存在**（空 body 的 TWR 只有 close 的 suppression 区间）：

1. 有一个资源局部，在 header 处单次赋值；
2. 所有 close 都解析为资源类型上的 `close()V`；
3. 存在 `Throwable.addSuppressed(Throwable)` 抑制段，其 primary 是专用局部（A）或入站异常（B）；
4. 相关异常表项全部落在 A/B 的枚举形态内。

四项齐 → 合成 `try (R r = init) { body }`；缺一项 → 整个 TWR 落脱糖形态，**不认半套**（半套会产出引用不存在 primary 的源码）。`$closeResource` 形态不认：major 52 下 JDK 25 实测不产生；真遇到走脱糖，归地图「合成成员过滤与保留」的雾。

### 多资源折叠（v0.3 修订）

> **v0.3 修订（[ADR 0029](./0029-sugar-restoration.md) §4）**：javac 的多资源是**每资源一层 try**，`try (a; b)` 在字节码里没有对应物，所以「多资源识别」实际是「逐层折、再合并」。v0.2 的实现只折内层、外层留脱糖，收尾语句仍读着已经出作用域的内层资源；整树重编译的 19 条 javac 错误全部来自这个半折形态。本节补三条不变量，取代「外层 body 恰好只有那个内层 `Try` 时做一次扁平化」的单一规则。

1. **分层独立全中**：每个资源层各自满足上面的四项判据；某层不齐只影响该层，不外溢成「整个多资源都不折」。
2. **读点闭包**：折叠前必须证明被折掉的资源局部与 primary 局部，在折叠段之外**没有任何读取点**（含该层 `catches`/`finally_`、外层 `Seq` 的剩余语句、外层 body 的收尾）。成立才折，否则该层保持脱糖——这是「不认半套」对多资源的具体判据。
3. **相邻层合并成一条 header**：折出 `Try { resources: [r1], body: B }` 后，若 `B` 恰为 `Try { resources: rs, catches: [], finally_: None }`（可隔一层单元素 `Seq`），则 `resources.extend(rs)`、`body = 内层 body`，递归到不动点，输出 `try (r1; r2) { … }`。内层带 catch/finally、或 body 不是恰好那个 `Try` 时不合并，保留嵌套（合法源码，语义等价）。

不加 `AutoCloseable` 的继承查询：形态命中意味着 javac 当年已经证明过资源类型；加了会把 TWR 从形状判定拖进成员/继承解析，超出 [ADR 0023](./0023-inheritance-type-boundary.md) §9 的界。

### 输出形态与合成顺序

- `Stmt::Try` 加 `resources: Vec<Resource>`（空即普通 `try`），不新增变体：`catches`/`finally_` 的语义与遍历完全一样，新增变体会让每个 walk `Try` 的 pass 两处维护。
- `Resource { local: LocalId, ty: TypeVarId, init: Expr }`；资源局部由 try 头部声明，不产 `VarDecl`，作用域限定在 try 体内（命名归 `#19`）。
- 用户的 catch/finally 在字节码里是 TWR 的**外层**组，自然产出 `Try { body: Try { resources, ... }, catches }`；外层 body 恰好只有那个内层 `Try` 时做一次扁平化，输出 `try (r) {...} catch {...} finally {...}`，否则保留嵌套（语义等价）。
- 合成 pass 顺序固定 **TWR → finally → synchronized**，各自 innermost-first：TWR 的 close/抑制 stub 夹在 finally 的 body 里，先折 finally 会把识别窗口打散。

### 回退地板

任何 handler 体都能写成 `catch (Throwable t) { ... }`，finally 的内联复制体留在原地语义就正确。因此 **catch/finally/TWR 识别失败一律退回脱糖形态**，不拒绝方法：

```text
// finally 不折
try { ... } catch (Throwable t) { F; throw t; }

// TWR 不折（形态 A）
primary = null;
try { body } catch (Throwable t) { primary = t; throw t; }
if (r != null) { if (primary != null) { try { r.close(); } catch (Throwable s) { primary.addSuppressed(s); } } else { r.close(); } }
```

只有两类情形没有任何 Java 构造能表达，走**方法级拒绝**（占位体 + 原因码，类的其余成员照常输出）：

- **异常范围部分重叠**（`TryOverlap`，`Stage::Structure`）；
- **`monitorenter`/`monitorexit` 配不成 `synchronized`**（`SyncUnpaired`，`Stage::Pass`；emit 契约里「未合成 Synchronized 时降级 + `Unrepresentable`」同步改为该码）。

### 诊断与统计

- 新增两个 `DiagCode`：`TryOverlap`、`SyncUnpaired`；码字符串与 dump 归属仍归 `#17`。
- TWR/finally 不合成**不是错误**：只记 pass 统计，stderr 不刷 warn——JDK 9+ 编出的 major 52 语料里形态差异是常态。
- `PassStats` 加 `skipped: u32`：`rewritten` 记成功折叠数，`skipped` 记落脱糖数，供 T2 直方图收窄。
- `FallbackLevel` 不变：finally/TWR 脱糖不是 E/D/S 结构回退，混进去会让 `#7` 的回退率指标失真。

## 考虑过的选项

- **逐条异常表项恢复**：被拒。multi-catch 会变成两个 catch，TWR 的 catch 会被切成两半，finally/同步的多段范围无法合成。
- **用支配关系圈构造的 extent**：被拒。`finallyBreak` 里 `continue` 的目标块仍被 try 入口支配，图论会把整个循环圈进来；收尾块只能靠指令级比对识别。
- **把收尾块识别放进 structure**：被拒。违反 `#7` 的「structure 只做图论」，且 structure 拿不到 `MonitorExit`/`addSuppressed` 这些节点。
- **折叠 abrupt finally**：被拒。handler 不以 `athrow` 收尾时无法与 `catch (Throwable)` 区分，保留脱糖形态成本更低、语义更稳。
- **TWR 只认 javac 8 的形态 A**：被拒。JDK 9+ `--release 8` 编出的 major 52 语料很常见，只认 A 会让 TWR 大量落脱糖。
- **TWR 新增 `Stmt::TryWithResources` 变体**：被拒。`catches`/`finally_` 逻辑重复，walk `Try` 的 pass 两处维护容易漏。
- **脱糖时 stderr 报 warn**：被拒。形态差异是常态，会把 stderr 淹掉；用 pass 统计收窄。

## 后果

- `src/ir/CONTRACT.md`：`Region::Try.catches` 改 `CatchClause { kinds: CatchKinds, body }`；§4.2 不变量 10 换成处理器组/正常可达块集合/follow 语言；§5.1 `Stmt::Try.resources` 与 `Resource`；§5.4 不变量 7/8 与 resources 不变量；§7 两个 `DiagCode` 与 `PassStats.skipped`；§8 body dump 加 resources 行（文案归 `#17`）。
- `src/emit/CONTRACT.md`：monitor 行改 `SyncUnpaired`；`Try` 行加 `try (R r = init)` 形态；方法级降级触发条件同步。
- `#20`（已落，ADR 0007）：IR-A `ValueOp::MonitorEnter/Exit` 与 `convert` 直译；本票只要求 IR-B 上 enter/exit/catch 体用同一 `LocalId`。
- `#17`：resources 的 dump 文案与两个码字符串。
- `#19`：资源局部与脱糖形态里合成局部的命名/作用域。
- `#12`：T1 断言点必须覆盖 typed/multi-catch/顺序、finally 的四类出口与嵌套、TWR 的 A 形态（单/多/空 body/带 catch/带 finally）与至少一条 B 形态、synchronized 的块/嵌套/循环出口/`return`/各类锁/空 body/双向嵌套，以及 `TryOverlap`/`SyncUnpaired` 两条拒绝路径；形态 B 与畸形 class 的生产方式归 `#12`。
- `#13`：本 ADR 与 `src/ir/CONTRACT.md` 的改动一起收敛进 v0.1 规格。

## 施工记录（#30）

实现 `structure`/`finally`/`try_resources` 时确认了两条本 ADR 隐含、但值得写下来的后果：

- **一个处理器组只在最早的 `start_pc` 处开一个 `Try`。** 同一 handler 保护多段代码时（TWR 的 suppression handler 在正常路径与异常路径各有一份 close），后续段不会另开 `Try`。因此 TWR 判据 3 按「抑制段存在」判，而不是要求每份拷贝都带抑制；`try_resources` 的粘合语句匹配也允许两种 if 极性（javac 依块序把 `r == null` 或 `r != null` 放在 then 侧，rethrow 可能落在任一支）。
- **handler 入口的局部状态只取所有覆盖块一致的版本。** handler 可由范围内任意抛出点进入；跨路径合并会造出只在某一条路径上存在、且 Java 作用域已经结束的局部（嵌套 handler 的 catch 参数是典型）。`StackMapTable` 帧只补类型，不决定版本。
- `finally` 的复制体比较忽略 `bci`/`TypeVarId`、合成临时变量按出现顺序配对：每份拷贝是同一段字节码的另一份实例，源码变量由 `coalesce` 保证同一 `LocalId`。
- A 形态脱糖时两条编译器生成的 catch 子句若无法折成 `try (...)`，必须合成一条 catch-all：两个 `Throwable` 子句不是合法 Java，而 ADR 原文的脱糖示意（catch-all 段落在 `try` 之后）在字节码里是同一 Try 的第二个子句。

## 施工记录（#31）

- **锁身份不能按「enter 与 exit 用同一个 `LocalId`」直判。** javac 的 `dup; astore saved; monitorenter` 让 enter 用 `dup` 留下的原值、exit 用 saved 副本；块级形态里两者必然是两个 `LocalId`。实现改为：`saved` 的初始化表达式与 `MonitorEnter` 操作数相同（同一值），且 body/catch 的所有 exit 都是 `MonitorExit(saved)`；三处 lock 指的是同一个锁对象，不是同一个槽位。
- **saved 在 monitor 之外还有读时保留声明。** `convert` 在 try/follow 汇合处可能留下 saved 槽位的纯拷贝（嵌套 `synchronized` 外层有 catch 时可见）。此时按 ADR 原文写 `synchronized (saved)` 并保留 `saved = init`；只有所有读都是 monitor 操作数时才把 `init` 放回头部并删掉声明。`monitorenter` 与 `try` 之间无初值的 `VarDecl`（源码局部首次赋值在同步块内）上提到块前，运行期无影响。
- **循环内 early `return` 的尾部块并入循环体。** 自然循环只收能回到 latch 的块，`if (c) return x;` 的返回尾巴会被漏掉；`structure` 在唯一 follow（或 `while` 头部的循环外分支）之前，把被头部支配、不再回到头部、只通向 `Return`/`Throw` 的非 trampoline 块补进循环体。`throw` 仍由 catch 出口负责，不需要内联 `MonitorExit`。
- 只有 `throw`、没有正常出口的 synchronized 形态（异常表唯一项自覆盖 handler）仍无法建 `Try`，按未配对 monitor 走方法级 `SyncUnpaired`；这是 #31 的有意拒绝面，未新增契约形状。
