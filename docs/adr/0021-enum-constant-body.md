# v0.2 枚举常量体的还原

状态：已接受（v0.2 规划，2026-12-11）。本 ADR 落定 [map #41](https://github.com/sodekim/kurisu/issues/41) 的票 [#58](https://github.com/sodekim/kurisu/issues/58)，输入是 [ADR 0015](./0015-output-unit-local-anon.md)（输出单元与形态阶梯）、研究 [#44](../research/local-anon.md) §3.9，以及 `temurin-8.0.504+1` 的 javac 8 / `temurin-25.0.5+8.0.LTS --release 8` 与 T2 语料的实测。本文只定形状、口径与落点，不实现；产品代码不在本票范围。

[ADR 0015](./0015-output-unit-local-anon.md) §3 把「宿主是枚举常量匿名体」一律判成类级失败 `EnumConstantHostUnsupported`，并把还原另开本票。本 ADR 取代那条分支：**带常量体的复杂 enum 恢复成 `enum` 语法，常量体写回常量列表**；不带常量体的复杂 enum 继续 v0.1 的 `final class` 降级，本 ADR 不扩大该前提。

## 背景

v0.1 只支持「简单 enum」——常量不带参数、`<clinit>` 只组装常量与 `$VALUES`——其余复杂 enum 一律降级成 `final class` + `static final` 常量。一旦 enum 带常量体，`<clinit>` 里出现 `new E$1(...)`，而 `E$1` 以局部/匿名类身份被 `nest` 拒绝，`<clinit>` 无法反编译，**整个 enum 类级失败**，不只是 body 失败：

```text
$ kurisu p/E1.class
error[EmitFailed] emit E1 bci=- block=-: static initializer could not be decompiled
```

常量体不是方法局部/匿名类：`class E$1 extends E` 不可编译，E 的构造器私有，body 也没有源码构造器。它唯一合法的源码形态是常量的 `{ ... }`，也就是必须由 enum 语法承载。v0.2 的输入单元把 `E` 与 `E$1` 放进同一次运行，这才第一次具备还原它的条件。

## 事实底座

javac 8 与 JDK 9+ `--release 8`（major 52）实测，T2 语料（`jdk8_rt` + commons-lang3 3.14.0 + guava 33.0.0-jre + jackson-databind 2.17.0，21,694 个 major-52 类）静态分类：

| 形态 | 实测 |
| --- | --- |
| `E$k` 元数据 | `ACC_FINAL, ACC_SUPER, ACC_ENUM`；超类是 `E`；`EnclosingMethod: E` 且 `method_index == 0`；`InnerClasses` 自条目匿名、带 `static` |
| enum 类标志 | 有常量体时不带 `ACC_FINAL`；抽象方法存在时带 `ACC_ABSTRACT` |
| 常量创建 | `E.<clinit>` 里 `new E$1; dup; ldc "A"; iconst_0; <args>; invokespecial E$1.<init>:(String,int,<args>); putstatic A`；无 body 的常量是 `new E(...)`。body 调用点**没有** marker 实参 |
| marker 构造器 | `E(String,int,<args>,E$1)` 是 `ACC_SYNTHETIC` shim，body 的 `<init>` 调 `E.<init>(String,int,<args>,null)`；shim 再转调源码构造器 `E(String,int,<args>)` |
| 源码构造器 | 描述符带前导 `(String,int)`；`this(...)` 委托显式转发 `p0,p1`；enum 构造器隐式 private |
| body `<init>` | `super(String,int,<args>,null)` 之后是字段初值与实例初始化块语句，按源码文本顺序；body 没有源码构造器，实例初始化块合法 |
| body 成员 | 字段、方法、`static final` 常量、成员内部类都合法；`static` 非（常量变量）成员在 Java 8 非法，javac 不产 |
| 空常量体 | `A {}` 也生成 `E$1`；`A` 与 `A {}` 的类身份不同 |
| 私有访问 | body 访问 enum 私有静态成员经 `access$100` 一类的访问器；enum 与 body 在同一个顶层类 |
| `$VALUES` 组装 | javac 8 直接 `anewarray`/`aastore`/`putstatic`；JDK 9+ `--release 8` 生成 `private static synthetic $values()`，`<clinit>` 里 `invokestatic $values` 后 `putstatic $VALUES` |
| `$SwitchMap` holder | `ACC_SYNTHETIC`、超类 `Object`、字段 `$SwitchMap$...`、`EnclosingMethod` 指向宿主类且 `method_index == 0`；与 body 共用 `$<n>` 编号（`E4$1`/`E4$2` 是 body，`E4$3` 是 holder） |
| 语料计数 | 38 个带 body 的 enum、141 个 body 类；其中 36/38 是抽象 enum（每常量实现抽象方法），141/141 个 body 有方法、0 个有字段；176 个 `$SwitchMap` holder；约 11/38 的 enum 在 `<clinit>` 里还有用户静态初始化 |

三条事实决定本文：

1. **body 的源码形态是 enum 常量列表的一部分，不是 `new` 表达式。** 它不进 ADR 0015 的形态阶梯，也没有独立回退类。
2. **body 与 enum 必须在同一个输入单元。** body 的常量实参、marker、header 与 `<clinit>` 机器码都在 enum 的 classfile 里；只看 `E$1` 无法还原。
3. **分类必须结构化。** body、`$SwitchMap` holder、静态字段初始化器匿名类在元数据上都是「匿名 + 类级 `EnclosingMethod`」；`$<n>` 编号共用，名字不作判据。

## 决策

### 1 提升范围：带常量体的复杂 enum 走 `enum` 语法

- 触发条件是「**输入单元里至少有一个可分类的 body**」，不是「enum 很复杂」：
  - 不带常量体的简单 enum：沿用 v0.1 的 `enum` 语法；
  - 不带常量体的复杂 enum：沿用 v0.1 的 `final class` 降级；
  - 带常量体的 enum：**提升 (promotion)** 为 `enum` 语法，在 §3 谓词成立时无视它是否抽象、是否有构造实参、是否有额外静态初始化。这是本 ADR 对「复杂 enum 降级」前提的唯一例外。
- 提升后的 enum 支持抽象方法、每常量实现、`(String,int,...)` 构造器实参、字段初值、实例初始化块、用户静态初始化与抽象 enum。
- 提升只由「常量体是否存在」触发；一个带构造实参但没有 body 的 enum 仍按 v0.1 降级，不因本 ADR 升级。这样 v0.2 不改变既有降级面的输出。

### 2 常量列表的源码形态

- 常量顺序 = classfile 里 `ACC_ENUM` 字段的顺序；常量名 = 字段名；源码不发明名字。
- 常量实参来自该常量在 `<clinit>` 里的构造调用，去掉 `String` 名字与 `int` ordinal 两个实参；其余实参按原顺序打印，可以是字面量、字段读、方法调用等任意 `Expr`。
- 有 body：`NAME(args) { ... }`；无 body：`NAME(args)`；`args` 为空时省略括号。
- **空 body 打印 `{}`**：`A {}` 与 `A` 的类身份不同，保留花括号才能让重编译后的 `getClass()`、序列化与反射身份不变。无 body 的常量绝不补 `{}`。
- body 的类体按成员顺序渲染：字段、实例初始化块、方法、成员内部类；不打印 `class`/名字/`final`/`static`/`enum` 等类级修饰符，不打印构造器。
- body 的 `<init>` 不渲染成构造器：`super` 之后的字段存储按 `inits` 上提到字段声明；其余残余语句成为 body 的实例初始化块（复用 `ClassDecl.initializer`）。只上提**前导连续**的字段存储，因此字段初值与块语句的相对顺序不变；body 里不出现 `super` 与 marker。
- body 的字段/方法保留原修饰符（`private` 方法、`static final` 常量等）；`@Override` 等注解不输出（v0.2 注解零输出）。
- body 里声明的成员内部类随 body 递归；body 方法里的局部/匿名类按 ADR 0015 的阶梯处理，宿主方法是 body 自己的方法。

### 3 提升谓词：宽口径摘除枚举机器码

对宿主 enum `E`：

1. **`<clinit>` 必须可反编译**。不可反编译 → 不提升（§6）。
2. 识别并移除**枚举机器码**：
   - 对 `E` 自己的 `ACC_ENUM` 字段的存储，右值是 `new E(...)` 或 `new E$k(...)` 的构造调用；
   - 对 `E.$VALUES` 的存储，以及为它服务的临时变量声明、`anewarray`/`aastore` 序列、`$values()` 调用；
   - 只被上述机器码使用的临时变量声明。
3. 每个 `ACC_ENUM` 字段必须恰有一条机器码存储；构造调用的 owner 必须是 `E` 或 `E` 的一个已分类 body，`String` 名字等于字段名，`int` ordinal 等于字段位置。任一条不成立 → 不提升。
4. 余下语句按原顺序保留为 enum 的 `static {}`；`inits` 的静态侧仍不上提（ADR 0004），所以字段声明保持无初值、赋值留在块里。
5. 若余下任一语句读取被移除语句声明的局部变量或 `$VALUES`，或引用了不再存在的机器码临时变量，→ 不提升。否则移除是安全的：枚举常量在 JLS 里先于其他静态初始化执行，`values()` 也已经由重编译后的 enum 自行生成。
6. 不管 `$VALUES` 是 javac 8 的数组组装还是 post-8 的 `$values()` 调用，都按机器码处理；`$values` 与 `values()`/`valueOf()`/`$VALUES` 一样视为生成成员，提升后不输出。`$values` 的所有引用点都在被移除的机器码里；若余下语句还引用它，按第 5 条拒绝。

构造器归整：

- 丢弃 `ACC_SYNTHETIC` 的 marker shim；源码构造器保留；
- 每个源码构造器去掉描述符前导 `(String,int)`（`elided_params = 2`、`enum_header = true`），`super(Enum)` 整条丢弃，`this(...)` 丢掉前两个实参；构造器体其余语句按 `inits` 规则处理；
- 若某个 `this(...)` 指向被丢弃的 shim（非 javac 形态），类级失败。

### 4 分类：body、holder 与其它匿名类

body 判定是结构化的，全部成立才算：

1. body 类自己的 `InnerClasses` 自条目匿名（`inner_name_index == 0`）；
2. `EnclosingMethod.class` 是 `ACC_ENUM` 的 `E`，且 `method_index == 0`；
3. body 的超类恰好是 `E`（不是 Object、不是 Runnable）；
4. `E` 的 `<clinit>` 里有一条 `new <body>` 赋给 `E` 的 `ACC_ENUM` 字段；
5. `E` 与 body 都在同一个输入单元里（§5）。

- `$SwitchMap$...` holder 一律不是 body：它超类是 `Object`、带 `$SwitchMap$` 的 synthetic 静态字段、类本身 `ACC_SYNTHETIC`。holder 的还原/丢弃归 [#48](https://github.com/sodekim/kurisu/issues/48)；enum 提升既不吸收 holder，也不把它写进常量列表。
- 静态字段初始化器里的匿名类、方法里的匿名类也不是 body：它们的 `EnclosingMethod` 或超类不满足第 2/3 条，继续走 ADR 0015 的阶梯。
- **`$<n>` 编号永不作为判据**：javac 的匿名/局部/body/holder 共用同一计数序列，body 会把 holder 推到 `$k+1`，holder 也可能与方法里的匿名类交错；不能假定 body 一定占 `$1`。
- body 分类先于 ADR 0015 §3 的「枚举常量体宿主」检查；被认领的 body 不再进入局部/匿名类的宿主解析，也不再产生 `EnumConstantHostUnsupported`。

### 5 输出单元、宿主与不变量

- body 属于宿主 enum 的**输出单元**：一个 `.java` 仍是「一个最外层类」，body 是 enum 常量列表里的一段类体，不是嵌套成员、不是局部类、不是独立顶层类。
- 宿主 `E` 必须在本输入单元的枚举范围内（同包、可写出）。只出现在 `-cp` 里的 `E` 不够；body 绝不合成宿主壳，也不走 ADR 0015 的独立回退类。
- 单类输入保持 v0.1 的失败语义与退出码：只给 `E$1.class` → 无宿主，类级失败；只给 `E.class` 而 body classfile 缺席 → 不能提升，类级失败。目录/jar 输入同理。原因码换成 §6 的两个新码，失败/退出码行为不变。
- 宿主 `E` 因任何原因类级失败（`CtorUnrepresentable`、别的 `EmitFailed` 等）时，body 随宿主失败，不单独写出，也不单独报 body 诊断。
- body 的类型不进入源码名字表：`p/E$1` 不能被打印；若某个保留方法的签名或主体仍引用 body 类型而无法表达，按方法级 `Unrepresentable` 处理（不留 `E$1` 字面量）。

### 6 失败、诊断与退出码

- 提升成功即类级成功；被吸收的 body 的源码写在宿主 `.java` 里，**按已写出计类级成功**，不单列为 degraded、不进入类级失败分母，也不增加方法占位（T2 要按“已吸收”映射，而不是按“无独立文件”判失败）。
- 新增原因码，均 error：
  - `EnumConstantBodyUnsupported`：宿主 enum 在单元里且自身可写出，但无法提升——body classfile 缺席、`<clinit>` 不可反编译或不属于可识别机器码、余下语句依赖被移除的机器码、body 形态不可表达。宿主自身类级失败时只报宿主的原因码，body 随之失败（§5）。
  - `EnumConstantBodyUnhosted`：body 在单元里但宿主 enum 不在单元（缺席、只在 `-cp`、被跳过），或单类输入只给了 body。
- ADR 0015 §9 的 `EnumConstantHostUnsupported` 在本 ADR 生效后删除；T2 汇总里的旧计数迁移到上面两个码。
- 退出码沿用 ADR 0015 §8/§9：单类 5，批次 6。body 不产生独立退出码。
- body 内部的方法失败仍只产生方法占位，不影响类级成功；与 ADR 0015 §9 的「写出来就算类级成功」一致。

### 7 IR 与管线落点

- `src/ir/unit.rs`：`ClassDecl` 增加 `enum_constants: Vec<EnumConstantDecl>`；`EnumConstantDecl { field: Arc<FieldInfo>, args: Vec<Expr>, body: Option<ClassDecl> }`；`ClassKind` 增加 `EnumConstantBody`（无源码名、无 captures），body 复用 `initializer: Option<Body>`。`enum_constants` 为空表示不是提升形态。
- 新增 IR-B pass `enum_body`，顺序固定为 `passes → prepare → enum_body → local_class → inits → emit`：
  - `prepare` 必须先跑：它才是造 `ClassDecl`/`MethodDecl` 的那一步，`enum_body` 认领的 body 声明、`local_class` 要搬的局部/匿名类都只存在于 `Unit` 里；在 `prepare` 之前插 pass 没有声明可改（M2 实测顺序；实现勘误登记于 [#61](https://github.com/sodekim/kurisu/issues/61)：早期写的 `passes → enum_body → local_class → prepare` 顺序不成立，本条为修正后的实际链）。
  - `enum_body` 在每个输出单元上跑：用输入单元的 classfile 元数据分类 body、把 body 解出的 `ClassDecl` 挂进宿主 `enum_constants`、重写常量实参、摘除 `<clinit>` 机器码、归整构造器头、把余下静态初始化放回 `ClassDecl.static_init`；
  - `local_class` 之后再把 body 的 `initializer`、`Body.nested`、成员内部类递归处理；它必须跳过已认领的 body，不能把 `new E$k` 当匿名类；
  - `prepare` 的 `EnumMode` 增加提升形态（`Simple` / `Promoted` / `Complex` / `NotEnum`）：`enum_constants` 非空即 `Promoted`；`inits` 对 `Promoted` 与简单 enum 一样去掉 header，并额外允许带实参的构造器。
- `nest` 不再把「`E` 的 `<clinit>` 引用 `E$k`」当局部/匿名引用拒绝；`prepare` 删除 `local_or_anonymous` 早退对 enum body 的适用；引用在 `enum_body` 被认领后消失。
- `emit/render.rs`：抽出「只渲染类体、不带 header」的 helper，`NewAnon`、lambda 匿名类与 `EnumConstantBody` 共用；常量列表按 `enum_constants` 打印，`static_init` 在常量与字段之后、方法之前。
- `NameTable`：body 的二进制名只用于类型解析，永不打印；若保留成员仍引用 body 类型，方法级 `Unrepresentable`（§5）。
- `access$`：body 与宿主在同一顶层类，按 ADR 0011/ADR 0015 §7 的同一顶层类规则内联；跨顶层类的访问器调用仍按引用点保留。

### 8 与既有 ADR / 前提的关系

- **取代 ADR 0015 §3 的枚举常量体分支**：不再「检测到即 `EnumConstantHostUnsupported`」；分类、归属与失败口径按本文。
- **取代 ADR 0015 §6 最后一条**「枚举常量匿名体不走本路径」：它仍不走 `new Base(...) {}` 路径，但改由 enum 常量列表承载。
- **取代 ADR 0015 §8 形态阶梯的 tier 5 枚举行**与 §9 的 `EnumConstantHostUnsupported`：形态阶梯 0–6 档不适用于 body；body 的失败口径见 §6。
- **ADR 0015 §12 的后续票**「enum 常量匿名体的还原」由本文关闭；§12 里「枚举常量体宿主（类级失败）」的 T1 覆盖改成提升与两类负例。
- **ADR 0011** 的 `this$k`、`access$` 与访问器构造器规则继续有效；enum body 没有 `this$k`（枚举常量体是静态上下文），body 里内层类的 `this$k` 指向 body 实例，按既有规则折叠。
- **ADR 0012** 的「不重建普通类实例初始化块」继续适用于普通类；body 的实例初始化块是 `super` 后残余语句的必要落点，与 ADR 0015 §6 对匿名类的处理同源。
- **ADR 0014** 的宿主必须同输入单元、`-cp` 不产出、单类输入保持 v0.1 的规则继续适用。
- **不重开**：简单 enum 的 `enum` 语法；不带 body 的复杂 enum 的 `final class` 降级；Java 8 / major 52。

### 9 验证

T1 golden（`tests/fixtures/java/…` + `tests/golden/…`）：

| fixture | 覆盖 |
| --- | --- |
| `EnumBody` | 0 参 enum、body + bodyless 混合、具体方法覆盖、body 字段初值与实例初始化块 |
| `EnumBodyArgs` | 每常量不同构造实参（含 `<clinit>` 内计算的非字面量）、两个构造器 + `this(...)` 委托、body + bodyless |
| `EnumBodyAbstract` | 抽象 enum、全部常量有 body、`abstract void f();` 保留 |
| `EnumBodyEmpty` | `A {}` 与 `B;` 并存，空 body 花括号保留 |
| `EnumBodyMembers` | body 里的成员内部类、`static final String`、字段初始化器匿名类（`E$1$1`） |
| `EnumBodyNested` | body 方法里的局部类与匿名类（`E$1$1L`/`E$1$1`），按 ADR 0015 阶梯 |
| `EnumBodyAccess` | body 经 `access$100` 访问 enum 私有静态成员，访问器同顶层类内联 |
| `EnumBodyStatic` | body + 用户静态初始化（表/映射构建），验证宽谓词的 `static {}` 保留与顺序 |
| `EnumBodyNestedEnum` | `Outer` 里的嵌套 enum 带 body，`Outer.java` 内联 `enum E { A {...} }`，`Outer$E$1` 被吸收 |

负例（类级失败）：

| fixture | 断言 |
| --- | --- |
| `EnumBodyUnhosted` | 单类输入只给 `E$1.class`，退出 5，`EnumConstantBodyUnhosted` |
| `EnumBodyMissingBody` | 单类输入只给 `E.class`、body 缺席，退出 5，`EnumConstantBodyUnsupported` |
| `EnumBodyNotPromotable` | 构造一个余下语句依赖机器码临时变量的 classfile（T0/单元级，非 T1 golden），`EnumConstantBodyUnsupported` |

非 golden 断言：

- `enum_body_switch_map`：带 body 的 enum 同时有自身/他 enum 的 `switch`。断言 `E` 是 `enum`、body 挂在该常量上、`E$3`（holder）不被当作 body；`switch` 本身还原成 `switch` 还是方法级拒绝归 #48，不锁 T1 golden。
- `enum_body_release8`：同一 fixture 用 JDK 9+ `--release 8` 编译（照 `tests/twr_form_b.rs` 的 soft axis，无 JDK 9+ 时跳过），断言 `$values()` lowering 同样提升为 enum，输出与 javac 8 fixture 等价。

T0（跨 classfile fixture 矩阵归 [#53](https://github.com/sodekim/kurisu/issues/53)）：`EnumBodyMain` 的 `main()` 覆盖 `values()`、`valueOf()`、`name()`、`ordinal()`、`switch`、`getClass()` 与 body 方法；反编译产物经 javac 8 重编译后运行，输出与原始编译一致。

T2：重跑后观察两个新原因码的计数与 `EnumConstantHostUnsupported` 清零；带 body 的 enum 从类级失败转为成功；被吸收的 body 按“已写出”计入类级成功，degraded 不增加。

### 10 后续

- [#48](https://github.com/sodekim/kurisu/issues/48) 的 enum switch 还原以「`E` 被提升为 `enum`」为输入；若 `E` 是降级形态（不带 body 的复杂 enum），`switch` 必须方法级拒绝，不能输出 `switch` 或 `1.$SwitchMap$...`。
- **不带 body 的复杂 enum** 的降级路径仍有 post-8 `$values()` 悬挂引用问题（`$VALUES = E.$values();`，而 `$values` 被当 synthetic 丢掉）；本 ADR 只规定提升形态丢整段 `<clinit>`，该缺陷单独开票，wire 到 [#51](https://github.com/sodekim/kurisu/issues/51) 与 [#56](https://github.com/sodekim/kurisu/issues/56)。
- `EnumConstantBody` 的源码名、body 内成员内部类的名字表细节由实现票补齐；不影响本 ADR 的形状。

## 考虑过的选项

- **维持降级，body 写成 `class E`（去 `final`）+ `static {}` 里的 `new E(...) {}`。** 被拒。每处 `switch(E)`、`ordinal()`、`name()` 的调用点都会方法级拒绝，`E` 重编译后不再是 enum；语料 36/38 是抽象 enum，这正是最需要 enum 语义的形态。它还要求修 post-8 `$values()` 的降级悬挂引用，成本并不更低。
- **维持现状，body 宿主类级失败。** 被拒。语料 38 个 enum + 141 个 body 全丢；这些 enum 的方法与所有引用点都不可用。
- **提升谓词只接受纯机器码 `<clinit>`。** 被拒。约 11/38 的 enum 在 `<clinit>` 里还有用户静态初始化（`KnownOIDs`、`UnicodeProp` 等），窄口径会连这些 enum 一起丢；宽口径把余下语句留在 `static {}` 里，语义等价且不引入降级形态。
- **把 body 做成独立回退类。** 被拒。`class E$1 extends E` 写不出来（E 构造器私有、body 没有源码构造器）；`E$1` 的源码名在宿主词法作用域外也不存在。
- **靠 `$<n>` 或 `$SwitchMap$` 字段名分类。** 被拒。body、holder、静态字段匿名类共用编号；实测 `E4$1`/`E4$2` 是 body、`E4$3` 是 holder，holder 还会与方法里的匿名类交错，不能假定 body 一定占 `$1`。
- **空 body 省略花括号。** 被拒。会少一个类，改变常量身份；`A {}` 是合法且必要的源码形态。
- **提升后保留 `$values` 方法或 `$VALUES` 字段。** 被拒。enum 关键字会重新生成它们；保留会与重编译后的成员冲突或留下指向合成成员的调用。
- **把不带 body 的复杂 enum 也一并提升。** 被拒。超出本票；会改变 v0.1 既有降级面的输出与 T2 基线，另开票处理。

## 后果

- 带常量体的 enum 从「类级失败」变成「enum 语法 + 常量体」；`values()`/`valueOf()`/`name()`/`ordinal()`/`switch` 在重编译后恢复。
- 输出里可能出现 enum 体里的 `static {}`（宽谓词保留的用户静态初始化），这是 v0.1 没有的输出面；源码合法、顺序与 JLS 一致。
- `EnumConstantHostUnsupported` 从诊断表消失，T2 汇总与既有 golden 需要迁移到 `EnumConstantBodyUnsupported`/`EnumConstantBodyUnhosted`。
- `$SwitchMap` holder 与 body 的区分成为 enum 提升的硬前提；#48 必须按结构而不是编号处理 holder。
- 重编译后的 body 类名可能重新编号（`E$1`、`E$2` 的顺序由 javac 重新决定），与 ADR 0015 对内联匿名类的既有口径一致；不作为失败。
- 不带 body 的复杂 enum 仍降级，其 post-8 `$values()` 兼容单独跟踪；本 ADR 不改变该路径。
