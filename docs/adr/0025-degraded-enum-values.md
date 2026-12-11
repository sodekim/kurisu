# 降级 enum 的 `$values()` 兼容

状态：已接受（v0.2 规划，2026-12-11）。本 ADR 落定 [map #41](https://github.com/sodekim/kurisu/issues/41) 的票 [#60](https://github.com/sodekim/kurisu/issues/60)。输入是 [ADR 0004](./0004-emit-output-layer.md)（synthetic 字段按引用点保留、`<clinit>` 保留为 `static {}`）、[ADR 0021](./0021-enum-constant-body.md)（提升形态摘除枚举机器码、余下静态初始化保留为 `static {}`，不带 body 的复杂 enum 仍降级），以及 `temurin-25.0.5+8` 的 javac `--release 8` 与 `temurin-8.0.504+1` 的 javac 8 实测。本文只定降级形态的 `$values()` 处置与失败口径，不实现；产品代码不在本票范围。

v0.1 把不带常量体的复杂 enum 降级成 `final class` + `static final` 常量，`<clinit>` 保留为 `static {}`。JDK 9+ 的 `--release 8` 为 major-52 enum 生成 `private static synthetic $values()`，`<clinit>` 里是 `invokestatic $values; putstatic $VALUES`；v0.1 把 `$values` 当 synthetic 丢掉，却保留 `$VALUES = E.$values();`，降级输出不可编译。本 ADR 把 post-8 lowering 在 `<clinit>` 的 `$VALUES` store 处归一到 javac 8 已有的数组组装形态，不保留 helper，也不摘 `$VALUES` 字段。

## 背景

v0.1 的简单 enum 输出 `enum` 语法，整段丢弃 `<clinit>`；带常量体的复杂 enum 由 [ADR 0021](./0021-enum-constant-body.md) 提升为 `enum`，摘除枚举机器码，余下用户静态初始化保留为 `static {}`。只有**不带常量体、又不能按简单 enum 还原**的复杂 enum 走 `final class` 降级，`<clinit>` 里的常量创建与用户静态初始化必须保留。`$VALUES` 与 `$values()` 是这条降级路径上唯一还会被输出引用、却按 synthetic 丢弃的枚举机器码。

`$VALUES` 是 `private static final E[]`，`values()` 读它并 clone；`$values()` 是 post-8 javac 生成的 `private static synthetic E[]`，只负责把常量按声明顺序装进新数组。降级形态不输出 `values()`/`valueOf()`（v0.1 的 Enum 专有 API 调用点按方法级拒绝），所以 javac 输出里 `$VALUES` 的读者始终是被丢弃的生成方法；post-8 的 `$values` 读者则是 `<clinit>` 里那条 `$VALUES` store。

## 事实底座

`temurin-25.0.5+8` 的 `javac --release 8` 与 `temurin-8.0.504+1` 的 `javac 8` 实测（`EnumComplex`、`EnumStaticC`、`EnumOneC`、`EnumEmptyStatic`、300 常量的 `EnumManyC`）：

| 形态 | javac 8 | JDK 9+ `--release 8` |
| --- | --- | --- |
| `$values` 方法 | 不存在 | `private static synthetic E[] $values()` |
| `<clinit>` 的 `$VALUES` store | 数组组装（经临时变量或直接 store） | `invokestatic E.$values` 后 `putstatic $VALUES` |
| `values()` | 读 `$VALUES` 并 clone | 同左 |
| v0.1 输出 | 可编译（`$VALUES` + 数组组装） | 不可编译（`$values` 被丢，调用保留） |

三条事实决定本文：

1. **`$values` 在 lift 之前就被丢掉。** `src/drive.rs::is_dropped_synthetic` 丢弃所有 `ACC_SYNTHETIC`/`ACC_BRIDGE` 方法，`$values` 没有 Body；「按引用点保留 helper」不能直接复用现有 body，必须合成方法体或改管线。
2. **`$VALUES` 被保留有两个引用点。** `<clinit>` 写它，`values()` 方法体读它；`values()` 在 `prepare` 才被丢。删 `$VALUES` 字段不只是删一条 store，还要改 synthetic 字段的引用点规则。
3. **在 store 处内联是类型正确的最小改写。** 把 `$VALUES` store 的右值从 `E.$values()` 换成 `new E[]{ <ACC_ENUM 字段按 classfile 顺序> }` 后，javac 8 重编译通过；0/1/2/300 个常量、空数组、带用户静态初始化的 enum 均验证，`EnumComplex` 重编译后运行 diff 一致。

## 决策

### 1 触发范围

- 只作用于 `ACC_ENUM` 的**降级形态**（`EnumMode::Complex`）。简单 enum 整段丢 `<clinit>`；[ADR 0021](./0021-enum-constant-body.md) 的提升形态摘除机器码、只保留余下静态初始化，两者都不涉及本文。
- 只匹配**生成的** `$values` helper：`ACC_SYNTHETIC`、`static`、无参、返回 `E[]`。非 synthetic 的用户方法即使叫 `$values` 也不改写，按普通方法输出。
- 只改 `<clinit>` 里目标为 synthetic `$VALUES` 字段、右值为该 helper 调用的 store。其他位置的 `$values` 引用不改写（§3）。

### 2 改写规则

- 在 `prepare` 判定 `EnumMode::Complex` 之后、捕获 `static_init` 之前，把匹配的 `<clinit>` store 右值替换为 `new E[]{ <ACC_ENUM 字段按 classfile 顺序> }`。
- 数组元素是 enum 常量字段的静态读；顺序取 classfile 字段表里 `ACC_ENUM` 字段的顺序，与 javac 8 的 `$VALUES` 组装顺序一致。
- `$VALUES` 字段与它的 store 保留；`$values` 继续被 `prepare` 丢弃；`values()`/`valueOf()` 继续被丢，调用点仍按 v0.1 规则方法级拒绝。
- javac 8 的直接数组组装形态不匹配 helper 调用，保持原样；javac 8 的降级输出完全不变。
- 改写是**静默归一**：不记 degraded/warn，不新增 T2 计数，不改变成功线分母。

### 3 失败与诊断

改写后仍有对 synthetic `$values` 的引用时：

- **`<clinit>` 里**：类级 `EmitFailed`。静态初始化没有方法级占位体；给 helper 发占位体会让类初始化在运行期抛异常，比类级失败更糟。
- **普通方法（含构造器）里**：方法级 `Unrepresentable` 占位，类级仍成功，符合 ADR 0015 §9「写出来就算类级成功」。

`<clinit>` 本身不可反编译时沿用既有类级 `EmitFailed`，不进入本文的改写/剩余引用检查。复用现有原因码，不新增 `EnumValuesUnsupported` 一类的专码：javac 输入不会走到这些分支（javac 只在 `<clinit>` 调用一次 `$values`，且形态固定），新增码只会给 T2 增加一个恒为零的计数维度。诊断消息点名 `$values`，让人能直接定位。

### 4 T2 口径与边界

- 维持 ADR 0015 §9 的「写出即类级成功」。整树重编译是 T0/[#53](https://github.com/sodekim/kurisu/issues/53) 与 [#56](https://github.com/sodekim/kurisu/issues/56)/[#59](https://github.com/sodekim/kurisu/issues/59) 的硬门；[#51](https://github.com/sodekim/kurisu/issues/51) 的 baseline 继续按类计数，不新增失败类。本 ADR 只消掉 `$values` 造成的**假成功**，不重开「写出 vs 可编译」的全局口径。
- 本 ADR 不处理 `$SwitchMap` holder、`access$`、`$deserializeLambda$`，也不处理跨 classfile 的 `E.values()`/`valueOf()` 调用点；它们分别归 [#48](https://github.com/sodekim/kurisu/issues/48) 与 [#53](https://github.com/sodekim/kurisu/issues/53)。
- promoted enum 的枚举机器码由 ADR 0021 摘除、余下静态初始化保留为 `static {}`，本 ADR 不改写它；两条路径的唯一交集是「post-8 lowering 的 `$values` 是生成成员」这一分类事实。

### 5 验证

- 现有 javac 8 T1 golden 不动，锁住降级面（`EnumComplex` 等）。
- 新增 `--release 8` soft axis（照 `tests/twr_form_b.rs`，无 JDK 9+ 时跳过）：`EnumComplex` 与 `EnumComplexStatic`（用户静态初始化在 `$VALUES` store 之后）分别用 JDK 9+ `--release 8` 编译、反编译，断言输出不含 `$values` 调用、`$VALUES` 仍在，再用 javac 8 重编译并运行 diff。
- `src/emit` 单测覆盖改写形状；`<clinit>` 外的 `$values` 引用是 javac 不可达形态，失败契约落本文，不为他造 T1 golden。
- T2 预期计数不变；若后续 #51 需要，可在 ratchet 里加输出扫描（不含 `$values` 调用），不在本 ADR。

## 考虑过的选项

- **保留 `$values` helper（按引用点规则输出）。** 被拒。`drive` 在 lift 前就丢弃 synthetic 方法，helper 没有 Body；要保留必须合成方法体或改管线。输出会多一个私有方法，post-8 与 javac 8 形态分叉；helper 一旦反编译失败，方法级占位体会让类初始化抛异常。
- **摘掉 `$VALUES` 字段与 store，只留常量创建与用户静态初始化。** 被拒。会改变现有 javac 8 降级输出与 T1 golden；`$VALUES` 还被（稍后丢弃的）`values()` 读，删字段要改 synthetic 字段引用点规则；javac 8 的数组组装临时变量还要额外清理。超出本票「兼容 post-8」的最小范围。
- **所有保留方法里的 `$values` 调用都改写成数组字面量。** 被拒。对 javac 不可达的非 `<clinit>` 引用，等于默认 helper 在所有位置都等价于常量数组；窄契约只认 `<clinit>` 的 `$VALUES` store，其余引用显式失败，更接近 ADR 0021 §3.5「余下语句还引用被摘除的机器码 → 不提升」的保守口径。
- **为无法改写的路径新增 `EnumValuesUnsupported` 专码。** 被拒。javac 输入不可达，新增码只会给 T2 增加恒零计数；`EmitFailed`/`Unrepresentable` 已能表达类级/方法级失败。
- **T2 加编译检查，把不可编译输出直接算类级失败。** 被拒。整树重编译门归 #53/#56/#59；在 T2 里重复实现会改变 baseline schema 与成功线分母，超出本票。

## 后果

- post-8 的降级 enum 输出变成 `new E[]{...}` 数组组装，javac 8 可重编译，行为与 javac 8 编译同一源码的降级输出一致；javac 8 输入输出不变。
- `$VALUES` 字段保留（在降级形态里是 dead but harmless 的私有字段）；本 ADR 不清理它。
- `<clinit>` 外的 `$values` 引用会显式失败，不再静默输出悬挂调用；类级/方法级的边界与 ADR 0015 §9 一致。
- T2 计数不变；整树重编译的收益由 #53/#56/#59 的门体现，而不是靠 T2 的「写出」口径。
