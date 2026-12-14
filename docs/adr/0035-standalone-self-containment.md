# 独立回退类的自足性：宿主词法作用域依赖

状态：草稿（v0.3 规划，2026-12-14）。本 ADR 落定 [map #73](https://github.com/sodekim/kurisu/issues/73) 的票 [#93](https://github.com/sodekim/kurisu/issues/93)；编号 0035（main 上 0029–0034 已被其它 v0.3 票占用），最终索引仍待 [#90](https://github.com/sodekim/kurisu/issues/90) 复核。

[独立回退类引用宿主 private 嵌套类型](https://github.com/sodekim/kurisu/issues/93) 要回答的是：局部类/匿名类落成**独立回退类**之后，它的打印面（声明头、字段与方法签名、body 里打印出来的类型名）引用了**只在宿主词法作用域里才可见的名字**时，输出层怎么办。[ADR 0033](./0033-dotted-or-flat-class-names.md) 的后果节把 `ReduceOps$NReducingSink` 13 例记成「拼写修好但 private 访问仍阻塞」，本文实测**样本量不成立**——rt 里同一形态是 **72 个文件**，而且这批里还有第二层坏因：宿主方法的类型变量。本文把「独立回退类必须自足」钉成一条不变量，定三档处置（内联 / 拒绝放宽可见性 / 残余类级失败），并说清它与 [ADR 0015](./0015-output-unit-local-anon.md) 形态阶梯、[ADR 0020](./0020-lambda-body-host.md) 类型变量擦除、[ADR 0022](./0022-cross-classfile-synthetic-members.md) 可见性拒绝口径的关系。本票只做决策，不写实现。

## 事实底座

全部在 `temurin-8.0.504+1` 上实测；输入是 `$JAVA8_HOME/jre/lib/rt.jar`（19,502 个 class 条目），二进制为 `main@c96aa0e` 的 release 构建，输出 12,980 个文件、322 个类级失败、1,176 个 degraded。拼写规则按 ADR 0033 的字符规则，在 `ReduceOps` 的 14 个文件上手工套用（`ReduceOps.10ReducingSink` → `ReduceOps$10ReducingSink`）后交给 javac 8 验证。

### 1 样本量：72 个文件，不是 13 个

独立回退类的识别口径：输出文件声明的顶层类名，最后一个 `$` 段以数字开头（局部/匿名类的独立形态）。引用口径：文件里出现 `<宿主根类 FQN>.<成员>`。访问标志取自宿主的 `InnerClasses.inner_class_access_flags`（不是类自己的 `access_flags`——JVMS 不把 `private`/`protected` 写进类级 flags）。

| 项 | 数 |
| --- | --- |
| 输出树里的独立回退文件 | 768 |
| 其中引用了宿主根类 `private` 嵌套类型的文件 | **72**（9.4%） |

23 个宿主：`RuntimeBuiltinLeafInfoImpl` 26、`ReduceOps` 13、`MatchOps` 4、`SliceOps` 4，`WindowsComboBoxUI`/`DialogCallbackHandler`/`ReflectionNavigator`/`BindingID`/`MetroConfigLoader`/`ThreadLocalCoders` 各 2，其余 13 个宿主各 1。形态：匿名 55、局部 17。嵌套类型带 `private` 的典型 flags：`0x40A`（`private static abstract class`）、`0x60A`（`private static interface`）、`0x0A`（`private static`）、`0x12`（`private final`）。

放置码分布（同一 run 的诊断）：

| 档 | 码 | 数 | 子形态 |
| --- | --- | --- | --- |
| 4 | `AnonymousShapeDiverged` | 61 | 匿名 43 + 局部 17 + 匿名且 2 个 `new` 1 |
| 3 | `LocalAnonEscaped` | 8 | 匿名，1 个 `new` 6 + 0 个 `new` 2 |
| 2 | `LocalClassHostFailed` | 3 | 匿名，0 个 `new` |

也就是说：**多数不是「多使用点」**。宿主文件里恰好 1 个 `new` 的有 66 个，0 个的 5 个，2 个的 1 个。`ReduceOps` 的 13 个放置码是档 4 的「无使用点」——真实使用点在**宿主方法里已内联的匿名类体**内，而 `local_class::collect_call_sites` 只下钻 `NewAnon.args`，不下钻 `NewAnon{class}` 与 `Stmt::LocalClass{body}`（`for_each_expr_child` 的 `NewAnon` 分支只遍历实参）。

引用是双向的：**67/72 的宿主文件反过来引用了这个独立类**（`ReduceOps.java` 引用 13 个名字共 26 次，出现在已内联匿名类的 `makeSink()` 返回类型与 `new` 实参里）。所以「类级失败」不是本地损失。

### 2 第二层坏因：宿主类型变量

13 个 `ReduceOps$NReducingSink` 的 `extends`/`implements` 里出现的 `U`、`T`、`I`、`R` 不是自己的类型参数，而是宿主**方法**的类型变量（JDK 8 源码：`public static <T, U> TerminalOp<T, U> makeRef(U seed, …)`；`MatchOps` 的 4 个 sink 同形，`<T>`）。独立成顶层类后这些名字没有声明处。

手工套用 ADR 0033 拼写后，javac 8 的实测（英文 locale）：

```text
ReduceOps$1ReducingSink.java:3: error: Box has private access in ReduceOps
ReduceOps$1ReducingSink.java:3: error: cannot find symbol
  symbol: class U
MatchOps$1MatchSink.java:3: error: BooleanTerminalSink has private access in MatchOps
MatchOps$1MatchSink.java:3: error: cannot find symbol
  symbol: class T
```

原 classfile 能编译，只因为这两个名字都绑在 `ReduceOps` 的词法作用域里：`private` 嵌套类型按 JLS 6.6.1 只在**声明它的最外层类的 body** 内可见；类型变量只在声明它的方法/类体内可见。独立顶层类的词法作用域是它自己。

### 3 语料边界与 8 例逃逸的成因

- 本 ADR 只复测 rt（guava 的 jar 不在本 worktree 的 `corpus/downloads/`，未复测；[#82](https://github.com/sodekim/kurisu/issues/82) 的 guava delta 里没有 private 嵌套访问的阻塞项）。
- **8 例 `LocalAnonEscaped` 全是判据过宽（[#94](https://github.com/sodekim/kurisu/issues/94)），没有一例是真逃逸。** 逐例命中点都是某个**折叠成员类**保留下来的访问器构造器的**末位 marker 参数**（`marker=true`，target 恰在末位）：

  | 目标 | 命中点 |
  | --- | --- |
  | `WindowsComboBoxUI$1` | `WindowsComboBoxRenderer(WindowsComboBoxUI$1)` |
  | `JAXPValidatorComponent$1` | `SAX2XNI(…, JAXPValidatorComponent$1)`、`XNI2SAX(…, JAXPValidatorComponent$1)` |
  | `PrefixArray$1` | `NamespaceEntry(PrefixArray$1)`、`PrefixEntry(PrefixArray$1)` |
  | `NimbusStyle$1` | `RuntimeState(NimbusStyle, int, String, NimbusStyle$1)`、`Values(NimbusStyle$1)` |
  | `RevocationChecker$1` | `RevocationProperties(RevocationChecker$1)` |
  | `FilePane$1` | `Handler(FilePane, FilePane$1)`、`DetailsTableRowSorter$SorterModelWrapper(…, FilePane$1)` |
  | `DialogCallbackHandler$1` | `ConfirmationInfo(DialogCallbackHandler$1)` |
  | `LoaderHandler$1` | `Loader(URL[], ClassLoader, LoaderHandler$1)` |

  marker 类型是 javac 为私有构造器合成的标记（标记类恰好是外层类的第一个匿名类），`render_params` 把它印成 `Object`、调用点传 `null`，所以宿主的打印面从来不出现 `$1`。`WindowsComboBoxUI$1` 此前「触发点对不上」的疑问因此有解：命中在成员类 `WindowsComboBoxRenderer` 的 marker 上，与它的 `<clinit>` 字段初始化器无关。
- **15 行复现**（javac 8）：`static final Runnable R = new Runnable(){…};` + `static class Box { private Box(int v){} }` + 外层 `new Box(1)` → javac 生成 `Box(int, M$1)`，marker 类型就是那个真实匿名类；`main@a6f3287` 的二进制对它报 `LocalAnonEscaped`。
- **收窄后的预演测量**（`main@a6f3287` + 临时判据，未提交的构建；rt 全量）：files 12,980 → 12,904、failed 322 → 321、degraded 1,176 → 1,138；`LocalAnonEscaped` 124 → **0**、`StandaloneIllegal` 1 → 0、`AnonymousShapeDiverged` 549 → 588、`LocalClassHostFailed` 92 → 101、`CaptureDiverged` 12 → 15。8 例在收窄后的**当前代码**落点：4 例直接内联、2 例档 4、2 例档 2；其中 `WindowsComboBoxUI$1` 在决策 §3 第 2 条（`<clinit>` 是语句位）落成后应归档 0/1。
- **结论**：收窄后的档 3 在 javac 8 产物上**没有可构造的真实触发面**——访问器 marker 是 javac 唯一能把局部/匿名类型名写进别类类级签名的合成签名，而它不打印。档 3 与 `LocalAnonEscaped` 保留为防御判据，T0 不为它造正例（[ADR 0015](./0015-output-unit-local-anon.md) §8 的 v0.3 修订）。

## 决策

### 1 不变量：独立回退类的打印面必须自足

**自足性**：独立回退类的打印面不得引用只在**宿主词法作用域**内绑定的名字。两类绑定：

1. **`private` 嵌套类型**（本文）——包括宿主链上任一层声明的 `private` 成员类型，以及它自己的泛型实参；
2. **宿主方法/类的类型变量**（[ADR 0020](./0020-lambda-body-host.md) 的 `LambdaGenericCapture` #17，v0.3 口径见 §5）。

判定（§1 只落第 1 类）：

- 扫描面 = **打印面**：声明头（`extends`/`implements`）、字段类型、方法参数/返回类型、这些类型里的泛型实参，以及 body 里经 `NameTable` 打印出来的每个类型名（`new`、`checkcast`、类字面量、静态成员访问、`catch`）。
  - **参数面不是描述符面**（[#94](https://github.com/sodekim/kurisu/issues/94)）：`render_params` 只从 `elided_params` 往后印（被还原的外层实例前导参数不打印），保留下来的访问器构造器的末位 marker 参数印成 `Object`（调用点传 `null`，ADR 0015 §7）。这两处**不算**依赖；同一个打印面口径也用于 ADR 0015 §8 档 3 与 §7 的传递提升，一个字面判据只该有一个答案。
- 判据：每个 `TypeRef::Class` 沿 `enclosing` 链查 `InnerClasses.inner_class_access_flags`，链上任一层含 `ACC_PRIVATE` → 不自足。观察作用域等价于「同包顶层类」：`private` 恒非法；`protected` 同包合法。
- 元数据不可得（外部类）→ **视为可打印**（fail-open）。原字节码能编译的唯一解释是它当初在宿主词法作用域里，而「宿主作用域」与「同包顶层作用域」的差异集只有宿主链上的 `private`（以及跨包 `protected`，语料 0 例、登记为已知盲区）。
- 落点：`local_class::illegal_standalone` 增加一条 type-access 判据（`host_meta` 已经在那里），与现有的 `bad_super` 同一层；不新增 `DiagCode`。

`可打印类型`（[ADR 0023](./0023-inheritance-type-boundary.md) §6）的观察作用域因此分成两个：公共上界候选仍按「当前输出单元」判；独立回退类按「同包顶层类」判。

### 2 形态阶梯：独立档以自足为前置

| 处置 | 条件 | 输出 |
| --- | --- | --- |
| 内联 | 不自足，但内联前置成立（宿主同单元同包、宿主方法体在且非占位、形状合法、捕获可折叠或可按档 1 保留） | 宿主 `.java` 内的声明/`new` |
| 类级失败 | 不自足，且内联前置不成立 | 无输出，`StandaloneIllegal` |

- **不是「先形态后合法性」**：`place_one` 现在是「按形态选档，再检查独立是否非法」；新口径是**独立合法性先判**——独立档不成立时**不能退回**独立档，只能内联或失败。
- **拒绝放宽可见性**（ADR 0015 §7 / ADR 0022 §4 的拒绝口径继续有效，且理由增加两条，见「考虑过的选项」）。
- **残余档**：`StandaloneIllegal`（既有码），类级、无输出、单类退出 5 / 批次退出 6。
- **单元内引用闭包**：独立类被丢弃时，若**同一输出单元**（同一次 `local_class` 调用）里还写着它的名字，该单元一起失败、同一个码——绝不输出悬空引用。跨单元悬空引用是**既有盲区**（今天任何 `EmitFailed` 的根类都有），本 ADR 不新增 batch 级机制。
- **无使用点的形态**：local 类在宿主方法体在且形状合法时**内联成一条声明**（ADR 0015 §4 的「无引用 → 方法体开头」），捕获按档 1 保留合成字段/参数；匿名类没有 `new` 表达式位，无使用点 → 档 5。这一条让「死代码」不占残余档，也避免闭包误伤宿主。

### 3 内联可达性：两条并入本 ADR 的机制

1. **使用点下钻**：`new` 出现在同一输出单元内、**已放置或待放置且最终内联**的类体（`NewAnon{class}`、`Stmt::LocalClass{body}`）里时，算宿主方法体的使用点。放置顺序沿用现有 outermost-first，内侧读外侧的最终 `Placement`；跨类体的引用仍以宿主方法体里的**引用语句**为插入锚点——声明插在该语句所在 block、首个引用之前，保证支配（ADR 0015 §4 的 LCA 规则不变）。若外侧类最终独立，`forced` 传递提升仍把内侧一起独立（既有不变），此时本条不成立、内侧按本 ADR 判自足性。
2. **`<clinit>`/`static {}` 是语句位**：静态初始化块里 `new` 的匿名类可以内联，快照局部插在 `static {}` 里。[ADR 0015](./0015-output-unit-local-anon.md) §5 的「字段初始化器里的匿名类直接走独立回退」收窄为**实例**字段初始化器（且只在需要快照局部时）。

这两条不改变档位的定义，只改变「档 4 的触发面」：它们把一批本来因为看不见使用点而被推到档 4 的类拉回档 0/1。

### 4 失败口径与记账

- **类级**，不是方法级：这类缺陷在类的签名/父类型里，方法级占位救不回来。`StandaloneIllegal`，不新增原因码；计入**类级失败分母**（它确实无输出），不记 degraded。
- 退出码沿用现有矩阵：单类 5、批次 6；批次里单元内闭包会让宿主单元也成为一个失败类，两个都记 6、都进 failed 分母。
- **T2**：这批类现在记的是档 4/3/2 的 warn（degraded）。修完之后能内联的 warn 消失、`degraded` 下降；不能内联的转类级失败、`failed` 上升。v0.3 不设新率线，这个净变化只报告、不设门、不新增 ratchet 维度；`[compile]` 的 `private access` 族应归零（内联）或转 failed（残余）。
- 13 个 `ReduceOps` 文件不得再记成 #82 的 delta——它们属于本 ADR 的形态面。
- 单类输入恰好是这种类时，按既有口径（`LocalClassUnhosted` / `StandaloneIllegal`）走，不发明新行为。

### 5 类型变量：v0.3 fail closed，擦除推迟

自足性判据包含「类内未声明的类型变量」这一子句：残余档（内联不可达）遇到宿主类型变量时落 `StandaloneIllegal`，不输出未声明的 `T`/`U`。

这是对 [ADR 0020](./0020-lambda-body-host.md) `LambdaGenericCapture`（#17）的**时间线修订**，不是目标形态修订：擦除仍是合法路径，只是推迟到 v0.4+。理由：v0.3 的硬门是「绝不输出不可编译的代码」与 0 错误验收线，而擦除在 v0.3 没有实现；内联优先之后这类残余在语料里几乎被吃掉。

### 6 验证面

**T0（identity 组不变，矩阵只加构造）**：

| 用例 | 期望 |
| --- | --- |
| local 类 `extends` 宿主 `private static` 嵌套类型，单使用点在宿主方法体 | 内联；宿主 + 无独立文件；整树 javac 通过 |
| `ReduceOps` 形：使用点在宿主方法里已内联的匿名类体内 | 内联（§3 第 1 条） |
| `static {}` 里 `new` 的匿名类 `extends` 宿主 `private` 嵌套类型 | 内联进 `static {}`（§3 第 2 条） |
| 宿主**类级签名**真引用该类型（逃逸为真）+ 内联不可达 | 宿主单元与该类一起 `StandaloneIllegal`，退出 6，无悬空引用 |
| 宿主方法占位 + 无使用点的匿名类 | 该匿名类 `StandaloneIllegal`，宿主不受影响 |
| 匿名类多使用点 + `private` 父类型 | 该匿名类 `StandaloneIllegal` |

**T1 golden**：一个 fixture 钉住内联形态——local 类声明位置（首个引用所在 block 之前）、匿名类体内的 `new`、捕获遮蔽降档成保留字段/参数、`static {}` 内联；断言输出里不再出现「独立回退类引用 `Host.Private`」的形态。

**T2**：只记 delta（见 §4）；不新增维度、不设门。

## 与既有 ADR 的关系

- **[ADR 0015](./0015-output-unit-local-anon.md) §7/§8**：独立回退形态新增「自足」前置。§7 的「保留合成捕获成员/访问器调用」不变；§8 的档 4 不再是「形态不合法也能兜底」的档——不自足且内联不成立 → 档 5。§5 的字段初始化器规则按本文 §3 收窄。§9 的 `StandaloneIllegal` 触发面加两条（`private` 嵌套类型、宿主类型变量）。
- **[ADR 0015](./0015-output-unit-local-anon.md) §8 档 3 与 §7 传递提升**：两处判据沿用本文 §1 的**打印面**（[#94](https://github.com/sodekim/kurisu/issues/94)）——marker 参数与被 `elided_params` 丢掉的前导参数不算依赖，body 内局部类的类级签名不算逃逸。
- **[ADR 0015](./0015-output-unit-local-anon.md) §4**：插入点的 LCA/首引用规则不变，只把「引用」的判定扩到类体内部（仍以宿主方法体的语句为锚点）。
- **[ADR 0022](./0022-cross-classfile-synthetic-members.md) §4**：「绝不放宽成员可见性换取内联」的**类型**版本：`private` 嵌套类型的可见性也是 API 面，独立回退类不能靠放宽它来编译。
- **[ADR 0020](./0020-lambda-body-host.md) #17**：时间线修订（§5）；擦除的目标形态不变。
- **[ADR 0023](./0023-inheritance-type-boundary.md) §6**：`可打印类型` 的观察作用域补一句「独立回退类按同包顶层类判」（本文 §1）。
- **[ADR 0033](./0033-dotted-or-flat-class-names.md)**：后果节的 13 例纠正为 72 例，指向本文；拼写规则不变，本文只接它的后果。
- **[ADR 0019](./0019-recompile-contract.md) §4/§6**：名字恒定与身份断言不变——内联的类不是输出单元，不产生 `N|` 行。
- **[ADR 0032](./0032-t2-compile-gate.md)**：T2 只记计数与错误族，本文不新增维度。

## 考虑过的选项

- **放宽 `private` 嵌套类型为包级（(b) 可见性）。** 拒绝，三条：① 改宿主单元的源码 API 面（ADR 0015 §7 / ADR 0022 §4）；② **不充分**——17 个 sink 还带未声明的宿主类型变量，放宽可见性后仍然不编译；③ 反射可观察（`getModifiers`），与 #87「能收敛的只有内联率」的边界不一致。要它成立还得再加一套类型变量擦除，等于两个形态机制换一批文件。
- **只失败、不内联。** 拒绝。67/72 的宿主文件引用这些类（`ReduceOps.java` 26 处），类级失败会顺着宿主单元往上炸：先炸 67 个宿主，再炸引用这些宿主的外部类；rt 的编译面只会更差。
- **保留现状（继续写不可编译的独立类）。** 拒绝。与「绝不输出不可编译的代码」和 0 错误验收线正面冲突。
- **全量用 `可打印类型`（含跨包 `protected`）判。** 拒绝。要把判据推到类池查询，并先定 fail-open/fail-closed；语料里这一支 0 例，收益为零。
- **把 `private` 嵌套类 de-nest 成顶层类、再让独立类按扁平名引用。** 拒绝。宿主的每一处引用都要重写，成员类的二进制身份（`InnerClasses`、nesting、`getDeclaringClass`）跟着变，等于在输出层重做一遍嵌套模型。
- **把独立类塞回宿主当成员类。** 拒绝（ADR 0015 已拒过反方向）：二进制名会多一层前缀，`Outer$Outer$1Local`。
- **v0.3 就做类型变量擦除。** 拒绝。是另一套形态机制（签名改写 + 擦除后的成员访问要重新求解），与本文的处置不共享实现，收益被内联吃掉。

## 后果

- rt 的 72 个文件迁出独立档：能内联的进宿主 `.java`、`degraded` 下降；不能内联的转类级失败、`failed` 上升（322 起算，具体数由实现票与 T2 记）。
- 影响面**超出这 72 个**：凡「使用点在类体内 / 静态块里 / 无使用点」的 local/anon，档位都会变；T2 的 `AnonymousShapeDiverged`/`LocalAnonEscaped`/`LocalClassHostFailed` 构成会整体移动，T1 golden 需要重签（归 [#89](https://github.com/sodekim/kurisu/issues/89) 与实现票）。
- `local_class` 多一条 type-access 判据 + 两处内联可达性规则；`place_one` 的判定顺序从「先形态后合法性」改成「先独立合法性」。
- 本文不定的两个边界各有归属：逃逸判定的作用域（含 8 例重判）已由 [#94](https://github.com/sodekim/kurisu/issues/94) 收口（§3）；内联捕获折叠的遮蔽（改名还是保留合成成员）仍归 [#95](https://github.com/sodekim/kurisu/issues/95)。
- 规格 [#90](https://github.com/sodekim/kurisu/issues/90) 以本文为「独立回退形态与失败口径」章节的锚点。

## 来源

- 票 [#93](https://github.com/sodekim/kurisu/issues/93)；map [#73](https://github.com/sodekim/kurisu/issues/73)；[#82](https://github.com/sodekim/kurisu/issues/82) 的 resolution 与 [ADR 0033](./0033-dotted-or-flat-class-names.md)（本票的前置）；[#84](https://github.com/sodekim/kurisu/issues/84)、[#85](https://github.com/sodekim/kurisu/issues/85)、[#87](https://github.com/sodekim/kurisu/issues/87) 的独立回退边界；[#94](https://github.com/sodekim/kurisu/issues/94) 的逃逸判据作用域与 8 例重判（§3）。
- 代码：`src/local_class.rs`（`place_one`、`illegal_standalone`、`collect_call_sites`、`class_level_escape`、`insert_local_class`）、`src/emit/name_table.rs`、`src/model/nest_plan.rs`、`src/emit/render.rs`。
- 实测：`temurin-8.0.504+1` 的 `javac`/`javap`；`src.zip` 的 `java/util/stream/ReduceOps.java`；`rt.jar` 全量批跑 + 输出树扫描（72 例清单与 23 个宿主）。
