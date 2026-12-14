# 构造器、实例初始化块与字段初始化

`#14` 暴露了「构造器不能只靠 `throw` 绕开 `super()`」的硬边界，`#21` 把 `this$k` 与 `OuterThis` 定到了读取点，但构造器本身的源码形态一直空着：隐含/显式 `super()` 与 `this()` 何时补、父类构造器不可访问时怎么降级、javac 把字段初值与实例初始化块揉进 `<init>` 后如何还顺序、`<clinit>` 与 `ConstantValue` 的缝在哪、嵌套类构造器的外部实例参数怎么处理。本 ADR 钉死这些形状。所有 javac 行为都在 `temurin-8.0.504+1`（`-g`）上实测，不是记忆；测试片段见文末。

## 事实底座

| 形态 | 实测结果 |
| --- | --- |
| 字段初值 / 实例块 | 按**文本顺序**粘进每个「直接调 `super`」的 `<init>`；`this()` 委托的构造器不重复粘 |
| `int a = 1` | 只有 `putfield`，没有 `ConstantValue` |
| `final int fc = 7`、`final String fs = "x"` | **同时**有 `ConstantValue` 和构造器 `putfield` |
| 实例块里的 `try/catch` | 异常表范围只覆盖该块 |
| 成员内部类构造器 | `this$k` 的 `putfield` 在 `super` 之前；`super(Outer.this)` 编译成 `aload_1`（直接读外部实例**参数**）；`this(...)` 把外部参数作为第一个实参传下去 |
| 多层嵌套 | `Deep` 只有 `this$1`（立即宿主）字段；`Outer.this` 读 `this$1.this$0`；构造器只收一个外部实例参数 |
| 简单 enum 构造器 | 描述符带 `(String,int)` 合成参数，头是 `super(Enum)`；`this(...)` 委托把这两个 header 参数原样传下去；源码 enum 构造器不能声明它们（javac 报错） |
| 构造器体只有 `throw` | 能编译：javac 自动插隐式 `super()` |
| 私有构造器的嵌套访问 | 生成访问器构造器 `Outer(int, Outer$1)`，标记参数在**最后**，调用点传 `(5, null)`；源码写 `super(5)` 合法 |
| `Outer.this` 出现在 `super(...)` 实参 | 合法源码（实测编译通过） |
| 非 static 成员类的 `new` | 从宿主或宿主子类里写 `new I()`，字节码把 `this` 作为首个外部实参；`o.new I()` 是合法的限定形态（首实参是 `o`） |

三条推论决定了本 ADR 的形状：

1. **`ConstantValue` 不能直接当实例字段初值**：javac 会再发一次 `putfield`，照 ADR 0004 字面写会变成 final 重复赋值，javac 8 直接拒绝。
2. **`super`/`this` 头是字节码里可得的数据**，不是打印期的猜测；保留它之后「父类有没有可访问无参构造器」不再需要 classpath，`#14` 的边界只剩「head 本身畸形」。
3. **实例初始化块的边界已被 javac 抹掉**：只能恢复字段存储；块里的非存储语句留在构造器里，javac 本来就这么复制。

## 决策

### 1 新增 class-level `inits` 阶段

管线变成 `convert → passes → prepare → inits → emit`：

- `passes` 仍是 per-method 的 IR-B 重写；
- `emit::prepare` 保持「输出选择」（过滤、构造器改名、`<clinit>` 转 `static_init`、宿主壳/嵌套展开），不搬初值；
- **`inits`** 是 class-level IR-B 折叠，每 `Unit` 跑一次：恢复实例字段初值、规整构造器头、修 `final` 覆盖、处理 enum header。签名 `inits::fold(&mut Unit) -> Result<(), DiagError>`，依赖 `inits ──► ir + model + diag`。

不放进 `prepare`：恢复会移动语句、改字段声明、丢构造器前缀，是需要独立 golden 的语义变换；不放进 `passes`：它跨方法，必须同时看所有 `<init>`、字段表与 `super_class`。不新增 dump 种类，T1 用 `.java` golden 覆盖。

### 2 构造器头：`Stmt::CtorCall`

- IR-A 加 `CtorHead { target: CtorTarget, args: Vec<ValueId> }`，`CtorTarget { Super, This }`；`lift` 在 body 提升之前先做一次受限扫描（直线、限定 opcode 集合）填它，body 提升失败时 head 仍可交给 `convert::ctor_stub`。
- IR-B 加 `Stmt::CtorCall { target: CtorTarget, args: Vec<Expr> }`。每个构造器 `Body` **恰一条**，且是 `root` 的第一条语句；pass 不得移动、复制、删除；非构造器 body 不得出现。`super_class == None`（`java/lang/Object`）与简单 enum（§8 删除 head）例外。
- emit 一律显式打印 `super(args)` / `this(args)`，空参也写 `super();`，**永不依赖隐式 super**。合成的默认构造器照常输出，不去推断「源码原本没有构造器」。

理由：隐式 `super()` 的可用性依赖父类无参构造器，单类输入拿不到这个事实（`#14`）；显式化之后「可重编译」不再依赖 `Ctx` 的 classpath，也不再和 `new` 合并规则抢 `Invoke(Special, "<init>")`。

### 3 实例字段初值：只恢复字段存储

对每个**直接调 `super`** 的构造器（`CtorCall.target == Super`）：

1. 取 head 之后**最长**的前导 `this.field = expr` 语句串。可上提的条件：`Stmt::Assign` 的目标是本类字段、接收者恰好是 `this`；RHS 不引用 slot 0 之外的 `LocalId`（构造器参数/局部），可含常量、`this` 字段、静态成员、`OuterThis`、方法调用；字段按 classfile 顺序**严格递增**。
2. 多个直接调 `super` 的构造器取公共前缀（结构等价 + `LocalId` 对角一致）。
3. 公共前缀上提到对应字段的 `FieldDecl.init`，并从每个构造器的 body 里删掉；其余语句原样留在各自构造器。`FieldDecl.init` 是 `FieldInit { expr, types }`：`expr` 的 `TypeVarId` 指着 `types`（源构造器 `Body.types` 的克隆），所以类级表达式不带悬空 id，也不需要把表达式重新编号进另一张表。

**不重建实例初始化块**。纯赋值的块内容会自然变成字段初值；非存储语句（`try`、`synchronized`、方法调用等）留在每个直接调 `super` 的构造器里——javac 本来就把同一段粘进每个构造器，复制是语义正确的。前缀为空、字段顺序不递增、语句不是顶层 `Assign` → 不恢复，不记诊断。

顺序与边界：字段声明顺序仍是 classfile 顺序，上提的初值按该顺序执行，与原始赋值序一致；执行点都在 `super` 之后、构造器体之前，`this` 逃逸与异常表范围不变（`Try`/`Synchronized` 是整条语句，不会进入前缀）。

### 4 静态侧维持 ADR 0004

- static 字段只写 `ConstantValue` 初值：`prepare` 把它折成 `FieldDecl.init`；其余 `<clinit>` 语句按原顺序留在一个 `static {}`。
- 接口字段缺 `ConstantValue` 时补零值/`null` + `Unrepresentable`（沿用）。
- 手写 classfile 若同一 static 字段既有 `ConstantValue` 又有 `<clinit>` 赋值：保留赋值、声明不带初值（`final` 静态字段在 `<clinit>` 里赋一次合法），记 `SugarDiverged`；javac 不会两者并出。

不做静态前缀上提：`<clinit>` 是单方法、顺序可观察、块边界完全不可恢复；`static final` 常量本来就有 `ConstantValue`，非编译期常量的 `static final` 留在 `static {}` 里赋值也合法。

### 5 实例 `ConstantValue` 与 `final` 覆盖

- **实例字段忽略 `constant_value`**：非静态 `ConstantValue` 没有 JVM 语义，值只从恢复出的存储来。
- `final` 实例字段的覆盖在 `inits` 里修：
  - 字段有 `FieldDecl.init`：任何构造器体不得再赋值，否则该构造器退占位体（`Unrepresentable`）；委托 `this(...)` 的构造器同样不得赋值。
  - 字段无 `FieldDecl.init`：每个恢复出的直接调 `super` 的构造器必须在 body **顶层**（不在 `If`/`Loop`/`Try`/`Switch`/`Block` 里）恰好赋值一次。缺一次 → 在 head 之后补 `this.f = 0/null;`（JVM 默认值，语义等价，不记诊断）；多于一次或赋值不在顶层 → 该构造器退占位体（`Unrepresentable`）。
  - 「必须赋值」对委托 `this(...)` 的构造器与占位体豁免；「已有初值不得再赋值」对所有构造器生效（违反者退占位体）。全部构造器都是占位体时，blank final 合法（构造器不正常完成）。
- `final` 字段同时有 `FieldDecl.init` 与恢复出来的赋值（手写 classfile）→ 该构造器退占位体，不输出重复赋值。

### 6 构造器失败阶梯

| 情形 | 输出 | 诊断 | 退出码 |
| --- | --- | --- | --- |
| body 完整恢复 | 正常构造器（`CtorCall` + 恢复后的语句） | — | 0 |
| body 被拒（structure/convert/lambda/passes） | `CtorCall` + `throw new UnsupportedOperationException("kurisu: <code>")` | 原拒绝码 | 4 |
| head 不可得，`super_ == None` | 无 head 的占位体 | 原拒绝码 | 4 |
| head 不可得，父类在单元内 | 补无参桩构造器后 `super()` + throw | 原拒绝码 | 4 |
| head 不可得，父类在单元外 | 类级失败 | `CtorUnrepresentable` | 5 |
| head 不可打印（实参不可渲染） | 类级失败 | `CtorUnrepresentable` | 5 |
| 父类是非 static 成员类，且 `super(...)` 首参不是**本类自己的外层实例**（`expr.super(...)` 形态） | 类级失败 | `CtorUnrepresentable` | 5 |

- 占位体由 `convert::ctor_stub(&CtorHead)` 生成（仍是唯一 A→B 点），`MethodDecl.stub` 只携带原因码；`inits` 不折叠占位体。
- **构造器头不可打印**包括：实参引用了被 `prepare` 丢弃的成员、无法渲染的常量、或 `CtorCall` 在 `inits` 之后仍缺失（非 Object/非简单 enum）。emit 打印 `CtorCall` 时遇到不可渲染实参，直接返回类级 `EmitFailed` + `CtorUnrepresentable`，不得退回普通方法的占位体——没有真实 super 实参的构造器没法凭空变合法。
- `java/lang/Object` 自己：`super_ == None`，构造器可以没有 head，占位体只写 `throw`。

### 7 嵌套类与访问器构造器

**外部实例参数。** ADR 0011 §6 的还原条件满足时，`nest` 额外做三件事：

1. 被省略的外部实例参数的所有使用点改写成 `OuterThis { level }`，`level` 就是参数类型在宿主链上的**链索引**（`this$k` 的 `k` 是实例层，两者只在没有 static 前缀时相等，见 [ADR 0034](./0034-nested-outer-instance-levels.md)）；这样 `super(Outer.this)` 保留成合法源码，`Outer.this` 出现在 super 实参里已实测合法。
2. `this(...)` 委托的**第一个实参**若是该参数，直接丢掉（javac 会重新插入外部实例）；若第一个实参不是它，说明是手写形态，该构造器退占位体。
3. 恢复失败时参数不省略、不改写；`putfield this$k` 按 ADR 0011 搬到 `super` 之后，它的 RHS 依赖参数，自然进不了 §3 的前缀，留在构造器里。

**访问器构造器。** `ACC_SYNTHETIC` 的 `<init>` 在 `prepare` 丢弃（源码无对应物）。`nest` 在 `super`/`this`/`new` 调用点上，把目标描述符尾部形如 `<目标类二进制名>$<数字>` 的标记参数及其 `null` 实参一起丢掉，指向真实构造器；目标在单元外且标记参数不匹配 → `super` 走类级 `CtorUnrepresentable`，`new` 走方法级 `Unrepresentable`。

**宿主壳与桩。** 桩类为单元内每个被引用的构造器描述符（`super` 与 `new`）声明桩构造器（`stub: Some(Unrepresentable)`、`body: None`），参数按源码可见形态：丢掉尾部访问器标记参数；非 static 成员类再丢掉首个外部实例参数（`elided_params = 1`）。这样 `super(args)` 与 `new S(args)` 可编译。宿主壳类作为父类时同规则。

**限定形态。** v0.1 不支持 `expr.super(...)` 与 `expr.new Inner(...)`：

- `new` 一个非 static 成员类时，首个外部实例实参若恰好是 `this`，丢掉后正常渲染 `new Inner(rest)`（宿主或宿主子类里 `new I()` 已实测合法）；其余（`Outer.this.new Inner(...)`、`o.new Inner(...)`）→ 方法级 `Unrepresentable`。
- 输入类的 `InnerClasses` 显示父类是非 static 成员类时，先看 `super(...)` 的**首参**：
  - 首参恰是**本类自己的外层实例**（`this$k` 已折叠成 `OuterThis`，且它指向的类就是父类要求的那个外层类）→ 丢掉首参，写 `super(rest)`；javac 重编译时会重新插入外层实例。`Sub extends Base` 与 `Base` 同属一个 `Outer` 时源码就是这么写的。
  - 其余（限定实例，即真正的 `expr.super(...)`）→ 类级 `CtorUnrepresentable`。
  检测只读输入类自己的 `InnerClasses`，不读父类 classfile；非 javac 产物漏条目是已知盲区，漏判时按未识别形态保留类级失败。
- **v0.2 修订（构造器内层父类）**：本条原写「父类是非 static 成员类 → 类级 `CtorUnrepresentable`」。那只对**另一个外层实例**成立；同一外层实例的普通 `super(args)` 合法，因此判定从「类级一刀切」改成「按 `CtorHead` 首参是否为本类外层实例」。#69 的 §7 里 rt/guava 的 162 条 `extends a non-static member class` 就是这批被误拒的正常形态。
- 判据细化（实现时实测的三支）：① 首参是 `OuterThis` 且**等于**父类要求的外层类 → 丢首参；② 首参是 `OuterThis` 且**是**父类要求外层类的子类型（`class C extends A { class D extends A.B { ... } }`，javac 8 实测 `super(...)` 合法）→ 同样丢首参，判据取 `TypeHierarchy::is_subtype == Yes`，`Unknown` 不收；③ javac 删掉 `this$k` 字段、构造器只把首参转发给 `super`（jar 工具链剥无用字段后的 `final class LocalCache$EntryIterator` 形态）→ 按 ADR 0011 §6 的「零字段」修订处理，参数照常省略。**不做**的：另一个外层实例（真正的 `expr.super`）、以及 `Outer$Mid$Leaf` 这类两层以上嵌套——后者的 `this$k` 命名约定（`this$0` 是直接宿主，与深度无关）还没对齐，仍是类级失败。
- **v0.3 修订（[ADR 0034](./0034-nested-outer-instance-levels.md)）**：单类入口的宿主壳不输出继承关系，② 的子类型分支在壳模式下不生效（只认相等），落 `CtorUnrepresentable`；batch 入口照常。`this$k` 的实例层法则、深链读点的折叠与两个 JDK 样本的判据见 ADR 0034。
- 已知盲区只影响「按源码重编译」，不会输出非法 Java：不能表达的形态一律落在上面的拒绝档。

> **v0.3 修订（#84，匿名类与访问器构造器）**：本节的判据从「实参形状 + `this$k` 名字」收敛成一条**目标构造器隐藏参数掩码**，并推广到匿名类。
>
> 1. **外部实例字段按类型识别**：`this$k` 字段的判据是「`desc` == 宿主链上的某一层、`final` + `synthetic`」，名字 `this$k` 不参与。`k` 是 enclosing-type 链长（`static` 断链归零、同名冲突继续加 `$`），只作注记；`OuterThis.level` 是宿主链下标（0 = 最外层），两者不是一回事。本节第 1 条「`level` 对应 `this$k` 的 `k`」作废。
> 2. **两层以上**：`Outer$Mid$Leaf extends Outer$Mid$Base` 与单层同判据——首参是 `OuterThis` 且类型等于目标类要求的外层实例、或 `TypeHierarchy::is_subtype == Yes` 的子类型 → `super(rest)`。本节「两层以上仍是类级失败」作废。
> 3. **访问器 marker 按形状识别**：`super`/`this`/`new` 的尾部形参是 local/anonymous-like 的 `$<数字>` 名、实参是 `null`、且 `top_level(marker) == top_level(target)` → 裁掉形参与实参。删掉「目标必须是非 static 成员类」与「输入不是 local/anonymous」两个闸门：javac 的 marker 类名取**最外层类**（`Pattern$1` 的 marker 就是 `Pattern$1`，`ProcessBuilder$Redirect$1` 的是 `ProcessBuilder$1`），不是目标类自己。裁剪时在构造器上记 `accessor_trimmed`。
> 4. **匿名类**：`nest` 只负责裁 marker；匿名类的可见实参表由 `local_class` 决定——`new Base(可见实参) { ... }`，本类外层实例一律省略。首参不是本类外层实例（`o.new Inner(...) { }`）→ 不进内联，落 ADR 0015 §8 档 5。
> 5. **失败口径**：独立回退类的构造器头曾裁掉 marker（父类构造器是访问器构造器）→ 档 5 `StandaloneIllegal`，不把 marker 类型改写成 `Object`（`super` 位置没有接受 marker 的源码构造器）；`expr.super(...)` 与头不可打印（phi、不可渲染实参）仍为 `CtorUnrepresentable`。
> 6. **归因更正**：本节 ③ 写「javac 删掉 `this$k` 字段」；本仓库实测的 javac 8（Temurin `1.8.0_504`）与 `javac 25 --release 8` 在等价 fixture 上都写 `this$0` + `putfield`。该形态仍须支持（guava `LocalCache$EntryIterator`），但来源应归给非本仓库 javac 8 的工具链。

### 8 enum 构造器

- **简单 enum**（ADR 0004 §5.4 的判定，`prepare` 同时看构造器头）：构造器省略前导 `(String, int)` header（`elided_params = 2`、`enum_header = true`），丢掉 `super(Enum)` 整条，`this(...)` 委托丢掉前两个实参。head 不是 `Enum.<init>(String,int)`、或 header 参数在别处被引用（非 javac 产物）→ `prepare` 直接按复杂枚举输出，不拒绝。
- **复杂 enum**（降级 `final class`）：类头不输出 `extends java.lang.Enum`；构造器保留 `(String,int,...)` 参数（对齐 `<clinit>` 的 `new E("A",0,...)`），只把 `super(Enum)` 换成 `super()`。成员签名引用 `Enum<...>` 仍按 ADR 0004 类级失败。
- enum 构造器的占位体沿用 §6：简单 enum 丢 head，复杂 enum 用 `super()`。

### 9 stub 语义

`MethodDecl.stub: Some(code)` 表示方法体是占位体：

- 非构造器：`body: None`，emit 打印固定 `throw`（ADR 0004）。
- 构造器：`body: Some(Seq[CtorCall, Throw])`，由驱动在拒绝时用 `convert::ctor_stub` 造好；emit 只从 `body` 取 `CtorCall` 渲染 head，随后打印与 `stub` 码同源的固定 `throw`，剩下的语句不逐句打印。`inits` 不折叠占位体，final 覆盖对占位体豁免。head 的目标或实参不可渲染（含悬空引用）→ 类级 `CtorUnrepresentable`，不再退回「只写 `throw`」。

## 考虑过的选项

- **恢复放进 `emit::prepare`**：被拒。`prepare` 的契约是选择；恢复移动语句、改字段声明，值得独立 golden 缝。
- **不恢复，实例初始化全留构造器**：被拒。`int a = 1;` 会变成「字段无初值 + 每个构造器开头 `a = 1`」，可读性白丢。
- **完整语句恢复（穿插实例块）**：被拒。javac 已抹掉块边界，要恢复就得发明块划分启发式；收益主要是外观，代价是新的类体顺序 IR。
- **单实例块（字段之后一个 `{ ... }`）**：被拒。最省事但把最常见的 `int x = 1;` 变丑。
- **静态前缀上提**：被拒。`<clinit>` 顺序可观察、块边界不可恢复；`ConstantValue` 已覆盖常量。
- **实例 `ConstantValue` 当声明初值、删掉匹配存储**：被拒。需要「匹配常量 + 证明可删 + 顺序不变」，而 §3 恢复出的存储天然就是同一段源码。
- **final 未赋值就类级失败**：被拒。补 JVM 默认值语义等价，代价只是手写输入上多一条显式赋值。
- **构造器 stub 只写 `throw`、靠隐式 super**：被拒。这正是 `#14` 的硬边界。
- **只在完整 lift 成功时保留 head**：被拒。lift 失败的方法会成片无法产出构造器；head 预扫描能把损失限制在畸形 class。
- **不省略外部实例参数**：被拒。参数保留在签名里会让 `super(Outer.this)`/`this(...)` 都编不过（源码里没有这个形参）。
- **支持限定 `new` / 限定 `super`**：被拒（v0.1）。要新增表达式/头节点的限定形态与接收者渲染；先按拒绝档保证可编译，v0.2 再补。
- **简单 enum 不输出构造器**：被拒。带字段初值或显式参数的 enum 会丢语义。

## 后果

- 管线多一段 class-level `inits`；`src/ir/CONTRACT.md` 加 `inits` 模块、`CtorHead`/`CtorTarget`、`Stmt::CtorCall`、`FieldDecl.init`/`FieldInit`、`DiagCode::CtorUnrepresentable` 与 dump 行 `ctor-call`；生命周期图加 `prepare → inits → emit`。
- `src/emit/CONTRACT.md`：`FieldDecl.init`/`FieldInit`、`MethodDecl.enum_header`、`elided_params` 语义扩展、`ACC_SYNTHETIC` `<init>` 过滤、§3.2 重写、桩构造器、§5.3/§5.4/§5.5 渲染、`CtorUnrepresentable` 与占位体规则。
- ADR 0004 §3.2 的「实例初始化留在构造器体，prepare 不搬」由本 ADR 修订：实例初值改由 `inits` 恢复；static 侧不变。
- `#14` 的隐式 `super()` 边界在**正常路径**消失；残余只在「构造器头本身不可得/不可打印」与「父类是非 static 成员类」两种输入，均类级 `CtorUnrepresentable`。
- 已知限制（v0.1）：限定 `new`（`expr.new Inner(...)`）方法级拒绝；限定 `super`（`expr.super(...)`）类级拒绝；实例初始化块不重建；非 javac 的 `InnerClasses` 漏条目可能漏判父类形态。
- 新原因码 `CtorUnrepresentable`（error、退出码 5）。`SugarDiverged` 只用于 `this$k` 恢复失败与 static `ConstantValue`+赋值并存，不用于 final 补零。
- T1 断言清单（归实现/`#12` 已定的策略）：多构造器共享字段初值、`this()` 链不重复、实例块 `try` 边界、`final int fc = 7` 不重复赋值、`super(Base(int))`、父类无参不可访问的恶意输入 → `CtorUnrepresentable`、`java/lang/Object`、简单/复杂 enum、成员内部类 `super(Outer.this)` 与 `this(...)`、多层 `this$1.this$0`、访问器构造器 `Outer(int, Outer$1)`、宿主子类 `new I()`、`o.new I()` → 方法级拒绝、parent-inner `expr.super` → 类级拒绝、构造器 body 被拒仍保留 head。
- 施工从 `src/ir/CONTRACT.md` §3.2/§5.1/§5.4 与 `src/emit/CONTRACT.md` §1–§3、§5.3–§5.6、§6 开始。

## 实测片段

```java
class Base { Base(int x) { } }

class Probe extends Base {
    static final int SC = 5;
    static int sa = 1;
    final int fc = 7;
    int a = 1;
    int b = a + 1;
    { b = 3; }
    final int c;
    { try { c = Integer.parseInt("4"); } catch (NumberFormatException e) { throw e; } }

    Probe() { super(9); a = 10; }
    Probe(int x) { this(); b = x; }
}
```

`javap -v -p`：`SC`/`fc` 有 `ConstantValue`，`fc` 仍有 `putfield`；`<clinit>` 里只有 `sa`/`sb`；实例块 `try` 的异常表范围只覆盖 `putfield c`；`Probe(int)` 只有 `this()` + 自己的语句。

```java
class Outer { int x = 5; class Inner extends Base2 { Inner() { super(Outer.this.x); } } }
class Base2 { Base2(int x) {} }
```

`Outer$Inner` 构造器：`putfield this$0` → `aload_1; getfield Outer.x` → `invokespecial Base2.<init>(I)`；源码 `super(Outer.this.x)` 编译通过。

```java
class Outer6 {
    private Outer6(int x) {}
    static class N extends Outer6 { N() { super(5); } }
}
```

`Outer6$N` 的 super 调用指向合成访问器 `Outer6.<init>(ILOuter6$1;)`，实参 `(5, null)`；`Outer6` 里同时存在 `private Outer6(int)` 与 `Outer6(int, Outer6$1)`。

```java
enum E { A, B; int v; E() { v = 1; } }
```

构造器描述符 `(Ljava/lang/String;I)V`，头是 `Enum.<init>(String,int)`；源码 `E(String n, int o)` 被 javac 拒绝。

```java
class O7 {
    class I { }
    class Sub extends O7 { void f() { new I(); } }
    class Other { void g(O7 o) { o.new I(); } }
}
```

`Sub.f` 的 `new I` 把 `this` 当首个外部实参；`Other.g` 的 `o.new I()` 把 `o` 当首个外部实参，并在前面插 `getClass()` 空检查。
