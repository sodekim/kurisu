# 静态初始化丢弃与 blank `static final` 的写入检测

状态：已接受（v0.3 规划，2026-12-14；编号由 [#90](https://github.com/sodekim/kurisu/issues/90) 定稿）。本 ADR 落定 [map #73](https://github.com/sodekim/kurisu/issues/73) 的票 [#83](https://github.com/sodekim/kurisu/issues/83)。输入是研究 [#75](https://github.com/sodekim/kurisu/issues/75) 的结论、[ADR 0004](./0004-emit-output-layer.md)（`<clinit>` 保留为 `static {}`）、[ADR 0012](./0012-constructor-initialization.md) §4（不做静态前缀上提）、[ADR 0015](./0015-output-unit-local-anon.md)/[0022](./0022-cross-classfile-synthetic-members.md)（degraded 先例）、JLS 8 / JVMS 8 与本地 javac 8 实测。本文只做决策，不实现；结论落 ADR 本稿与 v0.3 规格锚点。

## 背景

`static final` 字段的初值有两种编译结果：`expr` 是编译期常量时字段带 `ConstantValue`；否则字段没有 `ConstantValue`，`<clinit>` 里有一条 `putstatic`。后者是合法源码：JLS 8.3.1.2 允许 blank final，§16 只要求每个正常完成的路径上恰好赋值一次。所以缺 `ConstantValue` 不是「数据缺失」，反编译器不需要为它造值；它只需要保证**每条 `putstatic` 都变成源码里的某条赋值**。

kurisu 现状有两个缺陷，都出在「`<clinit>` 里的赋值能不能被看见 / 被打印」上：

1. **写入检测走 IR-B，而且只认四种语句。** `src/emit/mod.rs` 的 `collect_static_writes` 从 IR-B body 走 `Seq`/`Assign`/`If`/`Switch`，不进 `Try`/`Loop`/`Block`/`Labeled`；`<clinit>` body 是占位时写入集直接为空。于是 101 个 rt 类（如 `com/sun/java/util/jar/pack/BandStructure`）的 blank `static final` 在声明处被写成 `= 0/null`，块里却还有对它的 `putstatic`，javac 8 报 `cannot assign a value to final variable`——文件写出但不可编译。
2. **`<clinit>` 不可打印就是类级失败。** `prepare` 在 body 占位且方法有 `Code` 时返回 `EmitFailed`（rt 上 15 个类），并连坐引用它的宿主；接口 `<clinit>` 折不动时 `inits` 也返回类级失败。

v0.2 验收 §7.1 把 107 条根因归到 `EmitFailed` 的统计口径需要重读：`static_init_expr` 的兜底是 error 级 `Unrepresentable`，但**不阻写文件**；真正的类级失败是 `<clinit>` 占位那 15 个类与接口折叠失败，其余是级联。语料实数由 [#89](https://github.com/sodekim/kurisu/issues/89) 重签，本文只定形态与方向。

## 事实底座

- **JVMS 8 §5.5 / §4.7.2**：`ConstantValue` 只在 `<clinit>` 之前赋予静态字段，只是赋值捷径；没有它不影响类的合法性。
- **三家参考实现都不为这类字段造值**：CFR 把 `<clinit>` 开头连续的纯赋值上提，遇第一条非赋值即停；Vineflower 只上提「可独立重排」的赋值；Procyon 一次都不上提，`<clinit>` 原样进 `static {}`（研究 #75 §1、§3.1）。上提只影响「能不能把块整块省掉」，是整洁度，不是可编译性前提。
- **「先赋值后抛出」「赋值在 `try` 里」「经 `Unsafe`/`MethodHandles.Lookup` 赋值」在参考实现里没有特殊分支**：保持语句序，语义（含「初始化失败后字段已写的值」）自己就成立。`Unsafe`/`Lookup`/`BeanUtil` 家族在字节码里就是普通 `putstatic`，没有按类名特判的理由（研究 §1.5、§3.3）。
- **javac 8 拒绝不能正常完成的静态初始化块**：`static { throw ...; }` 报 `initializer must be able to complete normally`。CFR 的 `throw` 桩在 `<clinit>` 位置不可编译，不能作为降级模板（研究 §3.3）。
- **接口体不接受初始化块**（JLS 8 §9.1.3；§8.7 的 `static {}` 只属于类体）：接口字段的顶层直存必须折回声明，否则无法表达。这不是「上提」，是接口的可编译性要求。
- **rt.jar 实测（`main@cac8765`，debug）**：`<clinit>` 占位 → `EmitFailed` 15 个类（真类级失败）；blank final 的假「未写入」→ `= 0/null` 兜底 101 个类（写出但 javac 拒）。样本：`BandStructure.BYTE1` 声明在第 28 行被写成 `null`，第 573 行的 `static {}` 仍给它赋值（研究 §3.4）。

## 决策

### 1 不做静态上提

- `static` 字段的声明初值**只来自 `ConstantValue`**；`<clinit>` 整体保留为一个 `static {}`，语句序原样，尾部 `return` 不打印。
- 字段声明与静态初始化块的原始混排不可恢复，也不假装恢复：javac 已把它们合并进单个 `<clinit>`；我们只保证语句序与执行点不变。
- `ConstantValue` 与 `<clinit>` 赋值并存（只可能来自手写 classfile）保持 ADR 0012 §4 的现状：保留赋值、声明不带初值、记 `SugarDiverged`。
- **接口例外**：接口字段的顶层直存必须折回声明（`inits::promote_interface_static_init`）。这是决策 4 的前缀折叠，不是上提。
- enum 的 `<clinit>` 去留已由 ADR 0021/0025 决定：简单 enum 整段丢弃，提升/降级 enum 的剩余静态初始化仍是 `static {}`；本文的写入检测与降级规则对它们同样适用。
- `try`/`catch`（含 `NoSuchFieldError`）没有特殊处理：它就是块里的一条语句，保持位置即可保住「先写后抛」的语义。

### 2 写入检测下沉到 classfile

- `prepare` 直接扫 `<clinit>` 的 `Code`：`class.methods["<clinit>"].code.instrs` 里的 `Instr::FieldPut { is_static: true, owner == this_class, name, desc }`。字段**曾是某条 `putstatic` 的目标**即算「写过」，不判路径、不看嵌套、不做确定赋值证明。
- 删除 IR-B 的 `collect_static_writes_in` walker。判据的理由：事实在字节码层，与 lift/structure 是否成功无关（占位时也看得见）；IR-B walker 是同一事实的第二套不完整模型，补 `Try`/`Loop`/`Block`/`Labeled` 只推迟下一次漏。
- **盲区**：非 javac 手写类若只有「有条件、非每路径」的 store，输出可能被 javac 拒。javac 产出的 classfile 不会出现这种静态 final（javac 自己会拒），所以语料安全；v0.3 不做确定赋值证明，接受与 ADR 0012 §7 同性质的非 javac 盲区。

### 3 静态初始化永不构成类级失败

- 两种「不可打印」都降级：`<clinit>` body 是占位（lift/structure 拒了），或 body 在但渲染期报错（引用了被 `prepare` 丢弃的成员、不可渲染的常量等）。
- 降级形态：**丢弃整个 `static {}`**；所有 `static final` 且 `init.is_none()` 的字段在声明处写 JVM 默认值（`0`/`null`）；非 `final` 静态字段保持无初值；已有 `ConstantValue` 初值的字段不动。
- 记**一条** degraded 码 `StaticInitDropped`（每类一条，消息带原因与被默认化的字段数）；丢块路径下不再逐字段记 `Unrepresentable`——一条根因只报一次。
- 真无写入的 blank `static final`（没有 `ConstantValue`，也没有任何 `putstatic`；只可能来自非 javac 输入）保留现有兜底：声明处 `= 0/null` + error `Unrepresentable`，类写出。修好检测后这个兜底就是「真的没写过」，默认值是唯一可编译的形态。
- 空 `<clinit>`（只有 `return`）不算降级，照旧打印空块——它与源码里一个空 `static {}` 同义。
- **为什么不维持类级失败**：可重编译是硬门，丢块 + 默认值一定可编译；类级失败还会连坐宿主。**为什么不抄 CFR 的 `throw` 桩**：javac 8 拒绝不能正常完成的静态块（见事实底座）。
- 语义代价（类初始化副作用丢失、值变默认）由 `StaticInitDropped` 显式记录，不静默；与 ADR 0004 的让步链（可重编译 > 语义等价）和 ADR 0015/0022 的 degraded 先例一致。

### 4 接口：前缀折叠，折不动就丢

- 接口 `<clinit>` 只能折叠：按语句序折**开头连续**的「顶层直存本类字段」；遇到第一条不能折的语句（`try`/`loop`/目标不是本类字段/字段已有初值）就停。
- 已折的字段保留真值；剩余语句丢弃；未折到的 `static final` 与无初值字段写默认值；记一条 `StaticInitDropped`。
- 第一条就折不了时，退化为整块丢弃（默认值兜底）。保留 `ConstantValue` + store 并存的手写形态停在那个字段：保留 `ConstantValue`，丢剩余。
- 折叠按块内顺序处理、按声明顺序生效；javac 产出的接口 `<clinit>` 与字段声明顺序一致，所以顺序不动。非 javac 的乱序输入会重排，接受为已知盲区（现状已有同样行为）。
- `inits` 之后接口的 `static_init` 恒为 `None`；`render` 的接口闸门（`interface static initializer could not be folded`）保留为不变量守卫，正常路径不触发。

### 5 渲染顺序与模块分工

- **IR 形状不变**：`ClassDecl.static_init` 仍是 `Option<Body>`，不新增 `StaticInitPlan` 节点。写入集只是 `prepare` 内部的局部事实，不跨模块传类型；「有块/无块」已经能表达全部状态，计划节点只会把同一事实存两遍。
- `prepare`：字段初值（`ConstantValue`/默认值/`SugarDiverged`）、`<clinit>` body 的取舍、class 级丢块与 `StaticInitDropped`。
- `inits`：只负责接口的前缀折叠与降级，不碰 class 侧。
- `render`：把 `static_init` 的**渲染计算**提前到字段之前（输出顺序不变：字段仍在前、`static {}` 仍在后）。先渲染进临时行缓冲与临时 diag 缓冲；`Err` 则丢弃两份缓冲、克隆字段表并把 blank final 的初值补成默认值（用补过的表渲染字段）、记 `StaticInitDropped`；`Ok` 则照旧渲染字段、再放块。这是「渲染失败也降级」唯一不撒谎的落地方式——`FieldDecl.init` 在 `prepare` 已定死，块失败后不能再回头改字段，除非字段还没渲染。
- `zero_value` 从 `emit::mod` 提到共享位置（`model` 或 `ir`），供 `prepare`/`inits`/`render` 三处共用。

## 考虑过的选项

- **静态前缀上提（CFR 式）**：被拒。只省一个块，收益是整洁度；CFR 的规则会被自身 hoist 的局部声明打断，Vineflower 要处理前向引用限定与多赋值，成本不抵收益；ADR 0012 §4 的结论在 v0.3 仍成立。
- **补 IR-B walker 的 `Try`/`Loop`/`Block`/`Labeled`**：被拒。检的是同一个字节码事实的第二套模型；body 占位时仍然看不见。
- **`<clinit>` 占位维持类级失败**：被拒。可重编译硬门下手里的降级一定可编译；类级失败还连坐宿主。
- **CFR 的 `throw` 桩**：被拒。javac 8 拒绝「不能正常完成」的静态初始化块。
- **blank final 留空声明、靠隐式默认**：被拒。javac 拒绝未赋值的 blank final。
- **接口整块丢弃**：被拒。前缀折叠是它的超集：能折的真值保留，第一条折不了时自然退化。
- **新增 `StaticInitPlan` IR 节点**：被拒。`Option<Body>` + 一处局部事实已经足够；计划节点会把「哪些已上提、哪些保留」变成需要维护的第二真相。
- **按原因拆多个诊断码（class/interface/render）**：被拒。降级语义相同；单码 + 消息带原因，`[diag_codes]` 少一个噪点。

## 后果

- 新原因码 `DiagCode::StaticInitDropped`：degraded（warn、`is_degraded`、不计入类级失败率、exit 0 贡献）。
- `src/emit/mod.rs`：`collect_static_writes` 改扫 classfile（签名可保持不变，删 `collect_static_writes_in`）；`static_init_expr` 增加「块已丢」分支；`prepare` 的 `<clinit>` body 缺失分支不再返回 `EmitFailed`；`zero_value` 移出。
- `src/inits.rs`：`promote_interface_static_init` 改前缀折叠 + 降级，不再返回类级 `EmitFailed`。
- `src/emit/render.rs`：`render_class_inner` 调整 `static_init`/字段的计算顺序；接口闸门保留为不变量。
- 失败面：rt 上 101 个「写出但 javac 拒」消掉该根因（是否还带别的方法级缺陷不属于本文）；15 个占位类与接口折不动的类转为写出 + degraded；类级失败率下降。
- 验证：T0 加 javac 产出的形态 fixture（顶层直存、赋值后按条件抛出、`try`/`catch` 两支内赋值、loop 内赋值、`if`/`else` 双支、接口多字段直存）；降级路径用单元测试构造 `ClassDecl`/`Body`（T0 的物化变更造不出「body 占位」或「删 `ConstantValue`」）；`FieldsStatics` 的 `.ir` golden 不变。语料实数、`[diag_codes]` 与 baseline 重签归 #89，整树编译门归 #78/#79。
- v0.2 验收 §7.1 的 107/116 口径按研究 #75 §0.4/§3.4 重读：`Unrepresentable` 是 error 但不阻写文件，真实类级失败是占位与接口折叠那部分。
- 已知盲区（新增两条，均与 ADR 0012 §7 同性质）：非 javac 条件写入无确定赋值证明；非 javac 接口直存乱序时前缀折叠会重排。

## 规格锚点

v0.3 规格 [`kurisu-v0.3.md`](../spec/kurisu-v0.3.md) §6.1（静态初始化与 blank `static final` 的类级规则）、§5.3（族 B 的落点）、§4.2（`ClassDecl.static_init` 的语义不变量）与 §7.5（`StaticInitDropped`）。GLOSSARY 增补 **blank `static final`** 与**静态初始化丢弃 (Static Init Drop)**，并修订**字段初值**与**初始化折叠**两条。
