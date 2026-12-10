# 原型：分支与循环的结构化

> wayfinder 票：[#16 原型：分支与循环的结构化](https://github.com/sodekim/kurisu/issues/16)
> 依据：#7 控制流结构化选型、#6 IR 形状。
> 一次性原型，不合并、不进产品树。分支 `prototype/structuring`。

## 要回答的问题

把 #7 的选型真的跑起来：**后支配 follow-node + 自然循环 + outside-in 区域递归 + E/D/S 回退**，对 javac 8 实际产出的 `if/else`、`while`、`do-while`、`for`、`switch`、嵌套循环 CFG 做结构化，输出能被 `javac 8` 重新编译的 Java，并确认：

1. `follow` 谓词在真实 CFG 上是否够用；
2. E（labeled `break`/`continue`）能不能覆盖 javac 的跳出边；
3. S（dispatcher）作为安全网是否真的能编译并保持语义；
4. D 没实现时，哪些形状必然掉到 S。

## 运行

```bash
# 需要 mise 提供 JDK 8、cargo，Git Bash
./check.sh
```

`check.sh` 依次：

1. 用 javac 8 编译 `fixtures/`（8 个 fixture 方法 + harness + Trace）；
2. `cargo run` 把 12 个手写 CFG 和 8 个 javac fixture 方法结构化，生成 `work/gen/` 下的 Java；
3. 用 javac 8 编译生成的 `Hand.java`、`HandCheck.java`、`fixtures/Fixtures.java`；
4. 同一组输入分别跑**原始 fixture 类**和**反编译出的 Fixtures 类**，逐行 diff trace（60 例）；
5. 跑 Rust CFG 解释器和反编译出的 `Hand`，逐行 diff trace（115 例）；
6. 断言 8 个 fixture 全部 `fallback=none`（T1 零 S 的预演）。

产物在 `work/`（已 gitignore）：`report.txt` 是每个方法的 Region dump、labels、回退级别；`work/gen/` 是生成的 Java。

## 语料

**手写 CFG（12 个，覆盖 ADR 0003 点名的切片 + 失败形状）**

| 方法 | 形状 | 预期/实测 |
| --- | --- | --- |
| `diamond` | if/else | none |
| `no_else` | 单臂 if | none |
| `nested_if` | 嵌套 if | none |
| `while_loop` | while + 计数 | none |
| `do_while` | do-while + 计数 | none |
| `switch_fallthrough` | switch fallthrough + default | none |
| `nested_labeled` | 嵌套循环 + labeled `break`/`continue` | none |
| `infinite_break` | `while(true)` + 单一 break 出口 | none |
| `irreducible` | 双入口不可归约 SCC | dispatcher / `struct.irreducible` |
| `forward_into_loop` | 前向跳进循环体（同属双入口 SCC） | dispatcher / `struct.irreducible` |
| `switch_nonadjacent` | case 跳到非相邻 case 入口 | dispatcher / `struct.unresolved_edge` |
| `multi_exit_loop` | do-while 形状但有两个外部出口 | dispatcher / `struct.multi_exit_infinite` |

**javac 8 fixture（`fixtures/fixtures/Fixtures.java`，8 个方法）**

`diamond`、`noElse`、`nestedIf`、`whileLoop`、`doWhile`、`forLoop`（含 `continue`/`break`）、`switchFall`（含 fallthrough）、`nestedLabeled`（`outer:` for + `continue outer` / `break outer`）。字节码由 `bytecode.rs` 直接提成同一套 mini IR-A：

- 只收 static、void、int 参数、int 局部变量；
- 要求每个基本块边界操作数栈为空（真实反编译需要栈 SSA/Phi，这里不验证那层）；
- 只允许 `Trace.add(int)` 一种调用；
- 异常表非空直接报错（try/catch 不在 #16 范围）。

## 结果

- **8/8 fixture 方法结构化，`fallback=none`；60/60 trace 一致。** `if`、`while`、`do-while`、`for`、`switch`、labeled `break`/`continue` 都在生成代码里出现并被 javac 8 接受。
- **12 个手写 CFG 中 8 个结构化；4 个走 dispatcher，115/115 trace 一致。** dispatcher 的 `while(true)+switch(state)` 形态确实能编译、能运行。
- `nestedLabeled` fixture 生成 `L0: for (...) { ... break L0; ... }`；`forLoop` 生成 `for (v1 = 0; (v1 < p0); v1 = (v1 + 1)) { ... }`；`switchFall` 的 case 0 无 break、case 1 有 break，default 按目标 bci 排在中间。
- 手写 `nested_labeled` 生成 `continue L0;` / `break L0;`，验证了 E 的 labeled 形态。
- Region dump 见 `work/report.txt`；例如：

```text
hand nested_labeled ... fallback=none:
Seq[ Block(0)
  Labeled(L0)[ Loop(While, h=1, follow=9)[ Seq[
    Block(2)
    Loop(While, h=3, follow=8)[ If(br=4, follow=3)[
      Continue(L0)
      else If(br=5, follow=3)[ Break(L0) else Seq[Block(6), Block(7)] ]
    ] ]
    Block(8) Continue(-)
  ] ] ]
  Block(9) Return ]
```

## 结论

### 算法骨架成立，但 #7 的 `follow` 规则需要一处实质修正

**F1（必须改规格）：`follow` 不能只用“全局 ipdom 封顶到区域出口”。**

`forLoop` fixture 里第一条 `if (i == 2) continue;` 的字节码是：

```text
2: iload_1; iconst_2; if_icmpne 15
12: goto 27          // continue → update
15: ...              // 其余循环体，含 break → 33
27: iinc 1, 1; goto 2
```

分支 block 的全局 `ipdom` 是 33（循环出口，在循环体区域外），按 #7 封顶后 `follow = 2`（循环头）。这样两条臂都会走到 update block 27，结构化时 27 被两边各认领一次，直接 `struct.block_claimed_twice`。真正的 join 是 27：一条臂直接到 27，另一条臂在区域内也能到 27（中途可以 `break` 到外层的 33）。本原型把规则补成：

1. `ipdom` 在当前区域内 → 用它；
2. 否则，尝试分支的两个直接目标 `t`：若另一条臂能在**当前区域内**到达 `t`（不穿过外层循环头/出口），且所有离开该臂区域的边都在 `{t, 外层逃逸, Return/Throw}` 内，则 `follow = t`；
3. 再退到区域出口（循环头）。

这不是换算法族，而是把 #7 的 “`can_close` 闭合判定”从**事后校验**提前到**选 follow**，并且承认 `follow` 可以是区域内某个 block，而不只是全局 ipdom 或区域出口。建议在 ADR 0003 / `src/ir/CONTRACT.md` 里把这条写成显式规则，并补一个 `for`-continue fixture。

**F2（必须改实现细节）：E 解析要折叠空 Goto trampoline。**

javac 对 `continue outer` / `break outer` 会产出一个空 block，只含 `goto`（fixture 里是 `21: goto 49`、`31: goto 55`）。直接对 trampoline 做 E 解析会得到 `struct.unresolved_edge`；折叠“空语句 + `Goto`”的链到真正的 follow/header 后，`nestedLabeled` 就能结构化。折叠掉的 block 不在 Region 树里，覆盖检查要把它们标记为已消费。建议写进 E 的契约。

**F3（必须改实现细节）：DoWhile 要接受自环 header。**

javac 会把小的 `do { ... } while (c);` 的循环体和条件合进同一个基本块，back edge 变成 `header → header`（fixture `doWhile`）。这时 `header.term` 是 `Branch`，但 `body entry == header`；按 While 处理会得到空 body。规则应是：`Branch` header、一个后继在循环内且等于 header 本身 → `DoWhile`（条件在底部），不是 `While`。另外，DoWhile 的 follow 必须来自 latch 的唯一外部目标；若循环还有别的外部目标（`multi_exit_loop`），本原型判 S；ADR 的“label per break”没有实现，这是 D 之外的另一处缺口。

**F4（必须改实现细节）：`for` 提升不能把 body 吞进 update 子句。**

javac 对短 `while` 会把 `Trace.add(i); iinc; goto header` 合进一个 latch block。按“body 尾部 block 就是 update”提升会生成：

```java
for (v1 = 0; (v1 < p0); Trace.add(v1), v1 = (v1 + 1)) {
}
```

trace 仍然对，但 body 空了，可读性完全失真。规则：只提升**与 body 分离、且语句全是赋值**的 latch，且去掉 update 后 body 非空；`Labeled` 要提升成 `L0: for (...)`，否则 labeled `continue`/`break` 的语义会丢。`Stmt::For` 的提升归 `passes`（#8），Region 保持 `While` 是对的。

### E / S 验证到位，D 仍未验证

- **E（labeled `break`/`continue`）成立。** 手写 `nested_labeled` 的 `continue L0`/`break L0`、fixture `nestedLabeled` 的 `break L0` 都被 javac 8 接受；label 物化在循环/`for` 上，不需要额外的 labeled block。
- **labeled block 的形态可用，但本语料没有触发。** `Hand.labeled_block_probe` 是手写的 `L0: { ... break L0; ... }`，用于证明该形态可编译、可运行；结构化语料里没有一条边需要它。按 #7 的 E，循环和 switch 已经提供 break target；labeled block 更像是 D 或任意前向 goto 的载体，建议保留形态但不要写进“常规 if 回退”。
- **S（dispatcher）是可信安全网。** 4 个手写失败形状全部走 `while(true)+switch(state)`，编译、运行、trace 全对。它应当从实现第一天就在（#7 的实施顺序第 3 步），不需要等 D。
- **D 没有实现，因此无法验证 `analysis::split` 的 Phi/SSA 重映射。** 本语料里 4 个 S 正是 D 的目标：双入口 SCC、前向跳进循环体、非相邻 switch fallthrough、多出口 do-while。前两者在图上其实是同一个失败模式：前向入口破坏自然循环后，“不可归约 SCC”和“跳进循环体”都只是“多入口环”。D 的 split 是共同解。ADR 里分开命名是源码意图，不是图论区别。
- **`while(true)` 不是独立回退层。** 本原型里 `Infinite` 只在出口唯一时结构化；多出口直接 S。若采纳 ADR 的“每个 Break 物化 label”，还需要能表达“跳到 loop 外不同点”的 labeled block 嵌套，代价明显高于 dispatcher；建议在 v0.1 先保持“唯一 follow，否则 S”，并把这条写进回退边界。

### 失败模式清单

| 触发 | 本原型结果 | 依据 |
| --- | --- | --- |
| 双入口/不可归约 SCC | S，`struct.irreducible` | D 未实现 |
| 前向跳进循环体 | S，`struct.irreducible` | 同上；图上与不可归约同类 |
| 非相邻 case fallthrough | S，`struct.unresolved_edge` | 未实现按 bci 重排 |
| do-while 多外部出口 | S，`struct.multi_exit_infinite` | 未实现每 Break 的 label |
| `for` continue 的局部 join | 修复后 none | F1；不修则 claimed_twice |
| javac 空 Goto trampoline | 修复后 none | F2；不修则 unresolved_edge |
| 自环 header 的 do-while | 修复后 none | F3；不修则空 body |
| `while` header 带语句 | S，`struct.while_header_statements` | 未做 `while(true)+if+break` 形态 |
| switch 共享 case 目标 | 未测 | Region 用例可共享 RegionId；覆盖检查按 RegionId 去重 |
| try/catch/finally | 直接拒绝，不进 lifter | #16 范围外 |

### 对规格的落点

1. **ADR 0003 / #7**：补 F1 的局部 `follow` 规则（`can_close` 前置）、F2 的空 Goto 折叠、F3 的自环 DoWhile 与“DoWhile 单外部目标”、F4 的 `for` 提升守卫。算法族不变。
2. **`src/ir/CONTRACT.md` §4**：`If` 的 `follow` 注释从“区域内以区域出口封顶的 ipdom”改成“区域内局部 join；全局 ipdom 在区域外时按 can_close 选目标”；E 明确“空 Goto 链折叠后再解析”。
3. **T1 fixture 清单**（交给 #12/#13 的落地）：加 `for`-continue（update join）、自环 do-while、labeled `break outer`/`continue outer` 的 trampoline、非相邻 switch fallthrough、前向跳进循环体。每条都配期望 `fallback_level` 与 `reason`。
4. **D（split）的验收**：不能只看“S 变少”，要单独验证 Phi 重映射；本原型没有覆盖这一层，实施顺序里 D 仍应排在 E/S 之后。

## 局限

- lifter 只覆盖 int、static、void、空栈块边界、`Trace.add`；没有栈 SSA/Phi、类型、字段、数组、异常。它证明的是 CFG 结构，不是完整 Java。
- `tableswitch`/`lookupswitch` 只覆盖小 tableswitch（fixture）和手写 switch；String/enum switch 的脱糖形态未覆盖。
- 每个方法的局部变量统一初始化为 0（`int vN = 0;`），避免 definite-assignment 问题；真实实现应由 IR-B 的类型/变量层决定。
- 生成代码保留 `int v1 = 0; v1 = 0;` 这类冗余，不影响编译与 trace，未做清理。
- 覆盖检查会把折叠掉的空 trampoline 标成已消费，因此 Region 树的 block 集合 + 折叠集合才等于 CFG；真实契约若要求“Region 覆盖全部块”，需要为折叠块定义归属（归 E 边或 D 结果）。

## 文件

```text
prototype/structuring/
  Cargo.toml
  check.sh                 # 复现入口
  fixtures/fixtures/       # javac 8 fixture + harness + Trace
  src/ir.rs                # mini IR-A：Cfg/Block/Term/Expr/Cond/Stmt
  src/analysis.rs          # idom/ipdom、自然循环、SCC 入口
  src/structure.rs         # outside-in Region 递归、E label、S dispatcher
  src/emit.rs              # Region -> Java，`for` 提升，labeled block 形态
  src/bytecode.rs          # cafebabe -> mini IR-A（fixture 子集）
  src/main.rs              # 手写 CFG、fixture 驱动、report
```
