# v0.2 输出单元划分与局部/匿名类形态

[#47](https://github.com/sodekim/kurisu/issues/47) 要回答的是 v0.2 最核心的算法形状：一个输出 `.java` 承载什么，局部类与匿名类内联回宿主还是独立成文，宿主方法失败时怎么回退，捕获值写成什么源码形态。v0.1 的 `Unit` 是「一个 classfile 一个根」：顶层类作输入时它自己就是 `root`，成员嵌套类输入时合成**宿主壳**，局部/匿名类输入一律类级拒绝（[ADR 0011](./0011-nested-class-synthetic-members.md) §3）。v0.2 改成跨 classfile 输入单元之后，这条拒绝路径必须拆成「有宿主则还原、无宿主/宿主不可还原则回退或失败」的**形态阶梯**。输入单元的形态、枚举与排序见 [ADR 0014](./0014-input-unit-model.md)；本文只定它之上的输出划分。

本 ADR 的输入是研究票 [#44](https://github.com/sodekim/kurisu/issues/44)（[`docs/research/local-anon.md`](../research/local-anon.md)）与 [#43](https://github.com/sodekim/kurisu/issues/43)（[`docs/research/cli-layout.md`](../research/cli-layout.md)），以及 `temurin-8.0.504+1` 上的 javac 8 / `javap` 实测。本文只定形状与口径，不实现；产品代码不在本票范围。

> **与 ADR 0011 的关系**：本文取代 ADR 0011 §3（局部/匿名类输入一律类级拒绝）与 §4（不读宿主 classfile）在 v0.2 的适用范围；ADR 0011 的成员嵌套类宿主壳、`this$k` → `X.this`、`access$`/`$SwitchMap` 规则继续有效。ADR 0011 事实表里「局部类无 `InnerClasses` 自条目」不成立，本文 §事实底座 给出实测。

## 事实底座

| 形态 | javac 8 实测 |
| --- | --- |
| 局部类自条目 | `Outer$1Local.class` 的 `InnerClasses` 有自己的 entry：`Local=class p/Outer$1Local`，`inner_name != 0`、`outer_class_info_index == 0` |
| 匿名类自条目 | `Outer$1.class` 的自条目是 `class p/Outer$1`：`inner_name_index == 0`、`outer_class_info_index == 0` |
| 成员类自条目 | `Outer$Inner.class` 的自条目带 `outer_class_info = Outer`；与局部/匿名的 `outer == 0` 可区分 |
| 宿主方法 | 实例方法/构造器体里的局部类，`EnclosingMethod` 指向具体 `<name><desc>`；实例初始化块、字段初始化器、静态初始化块的 `method_index == 0`，`<init>` 与 `<clinit>` 都可能 |
| lambda 宿主 | lambda 体里的局部/匿名类，`EnclosingMethod` 指向 `Outer.lambda$...` 合成方法，而不是外层源码方法 |
| 枚举常量体 | `enum E { A { ... } }` 的 `E$1` 是匿名类，`EnclosingMethod` 指向枚举类且 `method_index == 0`，超类是 `E`；它不是方法局部/匿名类 |
| `static` 标志 | 静态字段初始化器里的匿名类自条目带 `static`；局部类自条目不带 `static`，即使声明在静态方法里 |
| 访问器构造器 | `Priv(int, Priv$1)` 的 marker 类型可以是某个匿名类；调用点传 `null`，构造器忽略 marker |
| 捕获成员 | `this$k` / `val$x` 是 `final + synthetic` 字段；`<init>` 首段的 `this.<field> = <param>` 在 `super(...)` 之前；实参在各 `new` 调用点 |

三条推论决定了本文：

1. **输出单元的边界由最外层可还原类决定，不由输入 classfile 决定。** 一个 `.java` 只放一个顶层类；成员类递归折叠，局部/匿名类进宿主的方法体或表达式，而不是 `ClassDecl.inner`。
2. **局部/匿名类不是自包含输入单元。** 宿主 classfile 必须与它在同一个输入单元、同一个包，且宿主单元能写出来；只在 `-cp` 里或宿主缺席时，源码形态无法成立。
3. **内联不可行时，唯一既保类又保二进制名的形态是同包顶层类。** 名字用原二进制名（`$` 在 Java 标识符里合法），保留合成捕获成员与访问器调用；这就是**独立回退类**。

## 决策

### 1 输出单元：一个最外层类一个 `.java`

- `Unit.root` 是**最外层可还原类**：顶层输入时就是它自己；成员嵌套类的**单类输入**仍是宿主壳（v0.1 行为，ADR 0011 §1），批次里宿主存在则折叠。成员嵌套类放进 `ClassDecl.inner` 递归。
- 局部/匿名类不放进 `ClassDecl.inner`：局部类进宿主 `Body` 的嵌套声明列表；匿名类进 `ExprKind::NewAnon`，或作为匿名类的必要初始化块挂在该类声明的 `initializer` 上。
- 一个 `.java` = 一个顶层类。包目录由 `Unit.package` 决定，文件名 = 根类简单名 + `.java`；独立回退类也是独立的 `Unit`，文件名 = 原二进制名 + `.java`。
- 完整输入单元（宿主和全部后代 classfile 都在）按这个根折叠；不按输入 classfile 各写一份。
- **单类输入保持 v0.1 行为**：顶层类 → 自己；成员类 → 宿主壳；局部/匿名类单独输入 → 无宿主，类级失败（退出码 5）。
- **批次（目录/jar）**：成员类宿主存在 → 折叠；成员类宿主缺席 → 跳过并记 `MissingHost`，不合成部分宿主壳（单类输入除外）；局部/匿名类宿主缺席 → 类级失败（§9）。
- 独立回退类与宿主单元同时写出；它不是宿主 `.java` 的第二个顶层类。

### 2 默认内联，独立只作回退

局部/匿名类默认**内联回宿主**：

- 局部类 → 宿主 body 里的 `class Name { ... }`；
- 匿名类 → `new Base(args) { ... }`。

内联要求全部成立：宿主 classfile 在输入单元、宿主与类同包、宿主单元能写出、宿主方法能结构化、类型没有逃逸出宿主单元、捕获可折叠（§5）、类体满足 Java 8 局部/匿名类语法（§7 的 static 限制）。任一条不成立 → 走独立回退（§7）；独立形态也非法或宿主缺席 → 类级失败（§9）。

不默认独立成 `Outer$1.java`：局部/匿名类在宿主词法作用域外没有可用源码名，独立顶层类写不出 `Outer.this` 与捕获；这正是 v0.1 拒绝它们的原因，也是研究 #44 结论 1 的实测结果。

### 3 分类与宿主解析

- **分类只看 `InnerClasses` 自条目**：`inner_name_index == 0` 是匿名；否则 `outer_class_info_index == 0` 是局部；否则是成员。名字 `$<数字>` 只作辅助启发式（`access$` marker、诊断、缺失元数据的兜底），不是唯一判据。
- **宿主先信 `EnclosingMethod`**：`class_index` 给宿主类，`method_index` 给宿主方法的名字与描述符；方法找不到时，按确定性顺序扫描宿主所有方法，取第一个包含对目标类型的 `new`/类型引用的方法（Vineflower 的回退）。
- `method_index == 0` 时同时扫 `<init>` 与 `<clinit>`，按使用点决定归属；不要只扫构造器。构造器体内声明的局部类指向 `<init>` 且 `method_index != 0`，仍按构造器体插入。
- 宿主方法与类必须同包；跨包（非 javac 产物）→ 类级失败。
- **lambda 体宿主不在 v0.2 内联**：`EnclosingMethod` 指向 `lambda$...` 时按“宿主不可用”处理，走独立回退或失败；`lambda$... -> LambdaBody` 映射另开票。
- **枚举常量匿名体不是本票的宿主**：检测到宿主是枚举常量体（匿名、超类是枚举、`<clinit>` 里 `new` + enum 常量字段）→ 类级失败 `EnumConstantHostUnsupported`；enum 常量体还原另开票。
- 宿主 absent、只在 `-cp` 里、或宿主单元类级失败 → 类级失败；不做宿主壳（ADR 0011 的宿主壳只服务成员嵌套类输入）。
- 宿主单元类级失败时，它的局部/匿名类随之失败，不单独写独立类。

### 4 局部类插入点

- 取所有引用该局部类型的语句的**最低公共 block**；在该 block 内插在第一个引用之前。保证“声明支配所有使用点”，不会在兄弟分支里先使用后声明。
- 无引用 → 方法体开头：`<init>` 在 `CtorCall` 之后（`super`/`this` 必须先），`<clinit>` 在开头，普通方法在第一条语句之前。
- 同一个 block 里多个局部类按依赖拓扑排序（`A` 引用 `B` 时 `B` 先声明）；循环依赖 → 这些类走独立回退（Java 源码不允许前向引用形成的环）。
- 局部类声明不能出现在表达式里；字段初始化器里的匿名类走表达式路径，局部类只进 `<init>`/`<clinit>` 的 body。
- 内联名 = `InnerClasses.inner_name`。缺失或不是合法 Java 标识符 → 不发明名字，走独立回退（二进制名合法时）或类级失败。局部类名参与 `NameTable` 的遮蔽分桶；被遮蔽的类型打印 FQN，不改局部类名。

### 5 捕获折叠

对每个局部/匿名类 `C`：

1. 扫描 `C.<init>` 入口基本块，匹配 `this.<field> = <param>`，其中 `<field>` 是 `C` 自己的 `final + synthetic` 字段；记录“字段 ← 参数下标”。
2. 扫描宿主 body（含嵌套局部类 body）里所有 `new C(...)`，把每个参数下标映射到调用点实参；lambda 体宿主不在 v0.2 内联，见 §3。
3. 所有构造器与所有调用点必须给出一致映射；不一致按“快照来源”处理。
4. 折叠成功的字段：删除字段声明、构造器里的赋值、构造器参数、调用点实参；把 `C` body 里的 `this.<field>` 读替换成宿主表达式。

**可安全重复求值的来源**直接折叠：

- `this$k` → `Outer.this` / `Inner.this`（复用既有 `OuterThis` 通路，不做字符串匹配）；
- 有效 final 的宿主局部 → 宿主变量名（无 LVT 时用宿主生成的 `varN` 名）；
- `final`/常量宿主字段、`static final` 常量、class literal → 限定字段 / 常量 / `X.class`。

**快照来源**（可变宿主字段、方法调用、可能抛异常的数组读、不一致的多调用点）不直接搬进类体：

- **局部类**：保留合成字段与构造参数（仍内联）；每个调用点继续传实参，保证每次实例化的快照值；记 `CaptureDiverged`。
- **匿名类**：在 `new` 前插一个 `final <type> <name> = <expr>;` 快照局部，类体里把捕获读替换成该局部；字段初始化器里的匿名类没有语句位置可插，走独立回退。
- 字段初始化器里的匿名类在 `local_class` pass 里按「`<init>`/`<clinit>` 前导字段存储的 RHS」识别；需要快照局部时不要在构造函数里插语句（那会阻止 `inits` 上提），直接走独立回退。
- 宿主局部在输出里被重新赋值（不是有效 final）：局部类按快照保留字段/参数；匿名类用快照局部。

> **v0.3 修订（#93）**：「字段初始化器」这条只管**实例**字段初始化器。`<clinit>`/`static {}` 里的 `new` 是合法的语句位——那里创建的匿名类可以内联，快照局部插在 `static {}` 里，不受本条限制（[ADR 0035](./0035-standalone-self-containment.md) §3）。

> **v0.3 修订（#95）：捕获遮蔽**。折叠后印成裸标识符的宿主表达式，会被类体内同名绑定捕获，所以折叠前必须查一次遮蔽，绝不静默折叠。
>
> - **哪些源会裸印**：只有宿主**局部变量/参数**（`ExprKind::Local`，且不是宿主 `this`）。`this$k` 折成的 `X.this` 与宿主实例字段折成的 `X.this.f` 都是限定的，天然免疫。实测最大的危险不是源码遮蔽，而是**位置派生名撞车**：javac 默认不带 LVT，宿主参数与类体形参可能同时叫 `p0`，而类型恰好兼容时 `javac` 静默通过、语义错。
> - **判据**：按**名字**取保守超集，不做作用域链分析（手法与 [ADR 0006](./0006-local-naming.md) §5「变量不遮蔽类型名」同构；作用域在糖与 hoist 之后还会变）。集合 = 被内联 decl 子树（各方法 body、`initializer`、`static_init`、嵌套局部类）里全部 `VarTable.name` + 该类**自身**字段名。**继承成员（祖先字段）不查**，登记为已知盲区。
> - **处置（组合，优先级降序）**：① **改名**——改**被内联 decl** 的冲突变量名，后缀沿用 ADR 0006 §4（真名先占位，`_2`/`_3` 顺延），顺序按类内 `(slot, version)`；不改宿主变量名，不改任何字段名。② 冲突名是**类自身字段**（字段名是二进制契约）时按形态分流：**局部类**保留合成捕获字段/参数（本节的快照形态，`CaptureDiverged` warn，仍内联）；**匿名类**插快照局部（`cap$<slot>`，生成名同时避开类内绑定集合与字段名，插在 `new` 前）。
> - **失败口径**：一律 warn + **degraded**，不进类级失败分母、不新增 `DiagCode`、不升档 5。捕获遮蔽是**内联形状**问题，不属于 [ADR 0035](./0035-standalone-self-containment.md) 的**自足性**，不参与独立档判定；§2 的「捕获可折叠或可按档 1 保留」已经覆盖它。
> - **顺序**：改名发生在该类的折叠完成时、放置**内层**类之前——内层折叠会快照宿主的 `VarTable`，晚改会脱同步。
> - **规格指针**：规格 [#90](https://github.com/sodekim/kurisu/issues/90) 以本段为「捕获折叠与遮蔽」的锚点；golden 重签走 [#89](https://github.com/sodekim/kurisu/issues/89)。

折叠后类体的 `this$k` 读取按既有 `OuterThis` 渲染；独立回退形态另按 §7 改写成 `this.this$k`。

### 6 匿名类形状

- 基类型取唯一的直接超类或唯一接口。多接口、或“超类 + 接口”同时存在 → 基类歧义，走独立回退；独立命名类可以 `extends` + `implements` 完整表达。
- 只有**单使用点、单构造器、无 `this(...)` 委托**才内联。多使用点/多构造器/`this(...)` → 独立回退；复制类体会改变类的身份，不做。
- `super(args)` 的实参只留在 `new Base(args)`；`super` 调用本身删除。`super` 之后的残余语句成为匿名类的实例初始化块 `{ ... }`；残余为空时不输出块。
- 这是**匿名类形状的必要合成**，不是普通类的实例初始化块重建：ADR 0012 的“不重建块边界”继续适用于普通类；匿名类没有源码构造器，残余语句只能落成初始化块。
- 初始化块里不出现 `super`；基类构造实参只属于 `new Base(args)`。
- 枚举常量匿名体不走本路径（§3）。

> **v0.2 修订（#64 修复回合，M1b）**：两条内联形态的补丁。① 基类是**非静态成员类**时，外部实例实参在 `new Inner(args) { ... }` 里是隐式的：字节码 `super(outer, args)` 的第一个实参丢弃，只写出 `args`。② 基类是**局部/匿名类**时没有内联形态——宿主拼不出它的源码名（它是另一份同包独立 `.java`）——按 §8 档 4 独立回退，并由 §7 的传递提升把基类一起提升；这一档记 `AnonymousShapeDiverged`，不是 `StandaloneIllegal`。

> **v0.3 修订（#84，访问器构造器与限定外层实例）**：匿名类的 `new Base(args)` 实参分两步取：① `nest` 已按目标构造器的隐藏参数掩码裁掉访问器 marker；② 基类是**非静态成员类**时，再丢掉「本类外层实例」首参。首参的判定与 ADR 0012 §7 同源——它必须绑定到本类的词法外层实例（构造器首参，调用点实参是宿主 `this`/其子类型），且类型等于基类要求的外层类或 `Verdict::Yes` 子类型；不是（`o.new Inner(...) { }`）→ 不进内联，档 5 `StandaloneIllegal`。基类构造器是访问器构造器、而该类又不能内联时，同样档 5——独立顶层类写不出私有父构造器的 `super`。

### 7 独立回退类：固定形态

> **v0.2 修订（[ADR 0022](./0022-cross-classfile-synthetic-members.md)）**：「按引用点保留对应 `access$` 方法」不可行——javac 8 拒绝用户声明的 `access$NNN`（与它合成的访问器硬冲突）。ADR 0022 §4 改为保留调用 + 改名为 `$access$NNN` 的 helper；owner 不在输出单元时方法级 `AccessorUnresolved`。

独立回退类是同包顶层类：

- **名字**：源码名 = 原二进制名（`Outer$1Local` / `Outer$1`）；`NameTable` 不再把 `$` 当嵌套分隔，整名当作一个顶层简单名。
- **可见性**：包级（局部/匿名类本来就是包级）；不为了跨包而改 `public`。跨包引用 → 引用方类级失败。
- **成员**：保留合成捕获字段（`final`、包级）与构造参数（原描述符顺序）；保留 `this$k` 字段；`Outer.this` / `Inner.this` 读改写为 `this.this$k`。不改字段类型、不丢合成成员。
- **构造器**：`super(...)`/`this(...)` 先；捕获赋值搬到 `super` 之后（`final` 字段在构造器内赋值合法）；局部类保留原构造器集合；匿名类保留单个构造器，`super` 后的语句放构造器体（不用初始化块）。
- **访问器**：`access$` 只在调用点的顶层宿主与访问器 owner 是同一个顶层类（或嵌套关系）时内联成直接成员访问；否则保留调用，并在 owner 的输出单元按引用点保留对应 `access$` 方法。访问器构造器保留，但 marker 参数类型统一改写成 `Object`，调用点传 `null`（marker 本来就被忽略），避免依赖 marker 类。owner 不在输出单元或跨包不可访问 → 方法级 `NestUnresolved`。
- **语法合法性**：内联前要求类体没有 Java 8 局部/匿名类不允许的 static 成员/静态初始化块；有则走独立回退，独立形态也非法 → 类级失败。基类是非静态成员类时，顶层类写不出限定 `super()` → 类级失败；基类是局部/匿名类时按下面的传递提升一起写出（`#64` 修订）。
- **传递提升**：独立类的 `this$k`/基类若指向另一个未内联的局部/匿名类型，该宿主也要提升；链上有一个写不出来就类级失败。

  > **v0.3 修订（#94）**：提升要判的是「这个类型名会不会被印出来」——与档 3 同一个**打印面**口径（[ADR 0035](./0035-standalone-self-containment.md) §1）。会打印的捕获字段（`this$0`/`this$1` 与 `val$x`）照算；保留下来的访问器构造器的末位 marker 参数、以及被 `elided_params` 丢掉的外层实例前导参数都不算。
- 独立回退只依赖已写出的宿主单元；宿主单元类级失败时，局部/匿名类随宿主失败，不单独写。

> **v0.3 修订（#93）**：本节列的是独立形态的**内容**规则，它现在还有一个**前置**——自足：[ADR 0035](./0035-standalone-self-containment.md)。打印面引用只在宿主词法作用域内可见的名字（宿主链上的 `private` 嵌套类型、宿主方法的类型变量）时，独立形态不成立；内联不可达就落档 5 `StandaloneIllegal`，且宿主单元里还写着它就一起失败。

### 8 形态阶梯

| 档 | 条件 | 输出 | 诊断 | 类级失败 | 退出码 |
| --- | --- | --- | --- | --- | --- |
| 0 内联干净 | 宿主同单元同包、方法可结构化、无逃逸、捕获全折叠 | 宿主 `.java` 内声明/`new` 表达式 | — | 否 | 0 |
| 1 内联 + 快照 | 捕获不可安全重复求值，按 §5 保留字段/参数或插快照局部 | 宿主 `.java` | `CaptureDiverged`（warn） | 否 | 0 |
| 2 宿主方法失败 | 宿主方法不可结构化/占位 | 宿主 `.java`（方法占位）+ 独立 `.java` | `LocalClassHostFailed`（warn） | 否 | 4（宿主占位） |
| 3 逃逸提升 | 局部/匿名类型的名字出现在**输出单元的打印类级签名**里：根类或折叠成员类的字段类型、`extends`/`implements`、方法参数/返回（按打印面计，[ADR 0035](./0035-standalone-self-containment.md) §1） | 独立 `.java` + 宿主/同包引用点改成命名类 | `LocalAnonEscaped`（warn） | 否 | 0 |
| 4 形态回退 | 无使用点、多使用点/多构造器/`this(...)`/基类歧义/lambda 宿主 | 独立 `.java` | `AnonymousShapeDiverged` / `LocalClassInLambda`（warn） | 否 | 0 |
| 5 类级失败 | 宿主缺席/跨包/宿主单元失败/独立形态非法/枚举常量体宿主 | 无输出 | `LocalClassUnhosted` / `StandaloneIllegal` / `EnumConstantHostUnsupported`（error） | 是 | 5 单类 / 6 批次 |
| 6 批次宿主缺席 | 成员类宿主不在批次输入里（单类输入除外） | 无输出 | `MissingHost`（error） | 是 | 6 |

> **v0.2 修订（[ADR 0021](./0021-enum-constant-body.md) §8）**：档 5 不再有「枚举常量体宿主」这个触发面——§9 的 `EnumConstantHostUnsupported` 已删除，改由 `EnumConstantBodyUnsupported` / `EnumConstantBodyUnhosted` 承担（ADR 0021 §6）；带常量体的 enum 由 ADR 0021 提升为 `enum` 语法，不进本表。档 5 剩下的触发面是「宿主缺席/跨包/宿主单元失败/独立形态非法」，码为 `LocalClassUnhosted` / `StandaloneIllegal`。

- 独立回退类本身仍按本表递归：它的方法里的局部/匿名类可以内联，也可以再回退。
- 档 2 的退出码 4 来自宿主方法占位；如果宿主方法本来就被丢弃（synthetic/access$ 等）而没有占位，独立类是死代码，退出 0。
- `CaptureDiverged` 只表示源码形状保留合成成员，不表示失败；`LocalAnonEscaped`/`AnonymousShapeDiverged`/`LocalClassInLambda` 同理。

> **v0.3 修订（#84）**：档 5 的触发面增加两条：① 独立回退类的构造器头曾裁掉访问器 marker（基类构造器私有，独立顶层类写不出 `super`）；② 匿名类基类要求的外层实例不是本类外层实例（`o.new Inner(...) { }`）。两条都落 `StandaloneIllegal`，不新增档位，也不把 marker 改写成 `Object`。

> **v0.3 修订（#93，[ADR 0035](./0035-standalone-self-containment.md)）**：档 4 新增前置——**独立回退形态必须自足**。打印面引用只在宿主词法作用域内可见的名字（宿主链上的 `private` 嵌套类型、宿主方法的类型变量）时，档 4 不成立：内联前置成立就落档 0/1，否则落档 5 `StandaloneIllegal`；宿主单元里还写着该类的名字就一起失败。绝不放宽可见性换取独立形态，也不保留不可编译的输出。

> **v0.3 修订（#94）**：档 3 的判据收窄到**打印面**、作用域收为**两层**。① **打印面**：保留的访问器构造器的末位 marker 参数（印成 `Object`，调用点传 `null`）与 `elided_params` 丢掉的外层实例前导参数都**不算**引用——它们从不进入源码，判据与 [ADR 0035](./0035-standalone-self-containment.md) §1 的自足性扫描面同源。② **两层**：只看 `unit.root` 与递归折叠成员类（`root.inner`）的类级位置；**body 里某个局部类的类级签名提到它不算逃逸**——那个名字写成内联名或写成同包顶层扁平名都合法，旧 `class_in_stmt` 分支在语义上没有合法触发面、rt 全量 0 命中，删除。③ 真逃逸意味着内联不可能、只能独立；独立形态不自足再落档 5（ADR 0035 §2）。跨输出单元的引用仍是既有盲区（ADR 0035 §2 的单元内引用闭包只管同一次 `local_class` 调用），本文不闭合。rt 全量实测与 125/125 的命中形态见 [ADR 0035](./0035-standalone-self-containment.md) §3：javac 8 产物里访问器 marker 是唯一能把局部/匿名类型名写进别类类级签名的合成签名，所以档 3 在 javac 8 输入上没有可构造的真实触发面，保留为防御判据、不为它造正例。

### 9 失败口径、诊断与退出码

- **写出来就算类级成功**（内联或独立回退）；只有“该类完全没有输出”算类级失败。独立回退/保留合成成员记 warn，另在汇总里单列 **degraded** 计数；degraded 不进失败率分母。
- 批次里 `MissingHost` 跳过算类级失败；单类输入的宿主壳行为保持 v0.1。
- 新增原因码：
  - `LocalClassHostFailed`（warn）：宿主方法失败，类已独立写出；
  - `LocalAnonEscaped`（warn）：局部/匿名类型的名字出现在输出单元的打印类级签名里（档 3），已提升为独立顶层类；javac 8 输入上没有可构造的触发面，见 §8 的 v0.3 修订（#94）；
  - `AnonymousShapeDiverged`（warn）：无使用点/多使用点/多构造器/`this(...)`/基类歧义，已独立写出；
  - `LocalClassInLambda`（warn）：lambda 体宿主，v0.2 不内联，已独立写出；
  - `CaptureDiverged`（warn）：捕获按快照保留合成字段/参数；
  - `MissingHost`（error）：批次里成员类宿主缺席，跳过；
  - `LocalClassUnhosted`（error）：局部/匿名类宿主缺席、只在 `-cp` 或跨包；
  - `StandaloneIllegal`（error）：独立顶层形态也无法表达（非静态成员类基类、无法一起提升的局部/匿名类基类、非法标识符、打印面依赖宿主词法作用域——`private` 嵌套类型或宿主类型变量，见 [ADR 0035](./0035-standalone-self-containment.md) 等）；
  - `EnumConstantHostUnsupported`（error）：宿主是枚举常量匿名体，v0.2 不处理。
- 退出码沿用 v0.1 的单类 0/3/4/5；批次新增 6（至少一个类完全没写出），其余沿用 cli-layout 研究的方向。独立回退本身不新增退出码。批次 6 的触发口径、写失败 7、汇总行与诊断聚合由 [ADR 0017](./0017-multi-class-error-isolation.md) 落定；本文的形态阶梯与 degraded 口径不变。
- T2 指标：类级失败 = 无输出的类；独立回退与 `CaptureDiverged` 记 degraded；方法占位仍按 v0.1 口径；新增 warn 按既有 D+S 统计，不设豁免。

### 10 与既有 ADR / v0.1 的关系

- **ADR 0011 §3/§4 由本文取代（v0.2）**：局部/匿名类不再一律类级拒绝，也不再禁止读宿主 classfile；成员嵌套类的宿主壳、`this$k`、`access$` 规则继续有效。
- **ADR 0011 事实表修正**：局部/匿名类有 `InnerClasses` 自条目（`outer_class_info_index == 0`）；`static` 只在静态上下文的匿名类自条目上出现，局部类没有。分类以自条目为准。
- **ADR 0012 的“不重建实例初始化块”继续适用于普通类**；本文只为匿名类合成 `super` 后的必要初始化块（§6）。
- **v0.1 单类输入不变**：顶层类、成员类宿主壳、局部/匿名类退出码 5 的行为保持；v0.2 的新行为只对目录/jar 等跨 classfile 输入单元生效。
- **ADR 0011 的访问器构造器规则在独立回退形态扩展**：marker 参数类型改写为 `Object`，调用点传 `null`；内联形态仍按原规则丢弃 marker。

### 11 落点（IR 与管线）

- `src/ir/unit.rs`：`ClassDecl` 增加 `kind: ClassKind`（`TopLevel`/`Member`/`Local`/`Anonymous`）与 `initializer: Option<Body>`（匿名类 `super` 后残余语句）；`Body` 增加 `nested: Vec<ClassDecl>`（局部类声明）；`ExprKind` 增加 `NewAnon { base, args, class }` 与 `Capture { index }`（或等价的 `ClassId` 引用）。独立回退类保留 `Local`/`Anonymous` kind，另带 `standalone` 标记（或等价的 `Unit` 级标记）：渲染按顶层类输出，但仍保留合成成员/构造器语义。
- 新增 `HostMethod` / `CaptureBinding` / `CaptureSource`；`ClassDecl.captures` 只放局部/匿名类的绑定。
- 新增 IR-B pass `local_class`，位置在 `passes` 之后、`emit::prepare`/`inits` 之前（`inits` 之后字段初值会提前上提，`New` 可能已进 `FieldInit`；提前跑才能统一处理）。pass 递归进入 `Body.nested`、`NewAnon.class`、`initializer`。
- `nest` 不再把“输入体内引用局部/匿名类型”一律拒绝；`prepare` 删除 `local_or_anonymous` 早退；`check_class_signature` 对单元内可还原的局部/匿名类型改走提升/回退，不再直接 `EmitFailed`。
- `emit/render.rs`：把现有 lambda 的匿名类渲染抽成可复用的 `render_anon_class(base, args, body)`；`NewAnon` 与 tier-2 lambda 共用。`Capture` 的替换复用 lambda 的 captures 约定。
- `NameTable`：独立回退类的 `$` 名按顶层简单名处理；局部类名进入遮蔽分桶；被遮蔽类型打印 FQN。
- `access$` pass：跨 classfile 解析定义/调用点；只在同一顶层类内联，否则保留调用与定义；访问器构造器 marker 改写为 `Object`。

  > **v0.2 修订（[ADR 0022](./0022-cross-classfile-synthetic-members.md) §3/§4）**：pass 名为 `accessors`（`PassId::ALL` 中 `Coalesce` 之后）；保留档的声明名改为 `$access$NNN`，并由 `SyntheticPlan` 通知 `prepare`；`$SwitchMap` 由 `enum_switch` pass 还原。
- 新诊断码落在 `src/diag.rs`；warn/error 电平与退出码按 §8/§9。

### 12 验证与后续票

T1 golden 至少覆盖：

- 实例/静态方法、构造器、实例初始化块、静态初始化块里的局部类；
- 匿名类实现接口、继承类、带基类构造实参、带实例初始化块；
- 捕获 `this$k`、局部、final 字段、可变字段/方法调用（快照）、无 LVT；
- 插入点：首次引用/公共 block/无引用/同 block 多类依赖；
- 逃逸提升、宿主方法失败独立回退、宿主缺席跳过、跨包失败；
- lambda 体宿主（v0.2 独立回退）、枚举常量体宿主（类级失败）；
- `access$` 内联/保留、访问器构造器 marker 改写；
- 捕获遮蔽（#95）：局部类形参撞宿主参数名 → 改名；匿名类同形 → 改名；局部类**字段**撞名 → 保留合成成员 + `CaptureDiverged`；匿名类字段撞名 → 快照局部；
- 成员类 + 局部类嵌套在宿主壳里的组合。

T2 按 jar 级输入重跑，观察 `EmitFailed`/`CtorUnrepresentable` 的下降与新的 degraded 计数；T0 加跨 classfile fixture 与整体 javac 8 重编译门。

后续票：

- lambda 体宿主的 `lambda$... -> LambdaBody` 映射与内联（本文 §3 排除）；
- enum 常量匿名体的还原（本文 §3 排除）；
- `access$`/`$SwitchMap` 的跨 classfile 解析由 [#48](https://github.com/sodekim/kurisu/issues/48) 接；输出目录/T1/T2 的组织分别由 [#52](https://github.com/sodekim/kurisu/issues/52)/[#51](https://github.com/sodekim/kurisu/issues/51) 接；原型 [#55](https://github.com/sodekim/kurisu/issues/55) 以本文为输入。

## 考虑过的选项

- **一个输入 classfile 一个 `.java`，局部/匿名类独立成文。** 被拒。独立顶层类写不出 `Outer.this` 与捕获构造参数；研究 #44 的三家实现在只给 `Outer$1.class` 时都产出不可编译源码。
- **只做内联，任何条件不满足就类级失败。** 被拒。v0.2 的成功线是类级失败 <5%；宿主方法失败/逃逸/形态异常会把整类丢掉，且研究 #44 明确建议不要“失败即丢类”。
- **为局部/匿名类也合成宿主壳。** 被拒。宿主壳的方法体未知，局部类的捕获/`access$` 无法安放；研究 #44 结论 1 要求宿主与内层 classfile 同单元。宿主壳只保留给成员类输入。
- **把独立类降级成宿主壳里的成员类。** 被拒。成员类的二进制名会变成 `Outer$Outer$1Local`，隐式 outer this 语义也与局部类不同；源码重编译会改变类身份。
- **匿名类保留合成捕获字段/参数。** 被拒。源码的匿名类不能声明构造参数，`new Base(args)` 只能带基类实参；保留字段/参数无法表达。
- **多接口取第一个、多使用点复制类体。** 被拒。多接口会丢实现，复制会改变类身份；独立命名类能完整表达，回退更安全。
- **把任何捕获表达式搬进类体/字段初始化器。** 被拒。会改变求值次数/顺序（快照语义），`f()` 可能被执行多次或延后。
- **把枚举常量匿名体当普通匿名类处理。** 被拒。`class E$1 extends E` 不可编译；枚举常量体属于 enum 渲染，不能混进本阶梯。
- **一律方法开头插入局部类。** 被拒。局部类可能捕获方法开头尚未声明的局部变量，源码不可编译；必须用“最低公共 block + 首个引用”。
- **独立回退类改可见性/改名字以跨包。** 被拒。会改变 API/二进制名；跨包引用按类级失败处理。
- **保留访问器构造器的 marker 类型类。** 被拒。marker 类型可能是某个匿名类，输出它会拖出额外类；marker 本来被忽略，改写成 `Object` 并传 `null` 更小、更稳。
- **逃逸按 classfile 签名判（保留渲染器的丢弃位）。** 被拒（#94）。签名里的 `TypeRef` 不等于会打印出来的名字：保留下来的访问器构造器末位 marker 印成 `Object`、`elided_params` 丢掉的外层实例前导参数不打印。rt 全量 125 次命中 100% 落在这两处，按签名判会给 124 个类记假逃逸、把 6 个宿主单元一起拖去独立档。
- **保留「body 内局部类的类级签名」这一层。** 被拒（#94）。那个引用写内联名或写同包顶层扁平名都合法，这一层没有合法触发面（rt 0 命中），而且它与放置顺序耦合：同 depth 按名字排序会让判定随兄弟类改名而变。
- **删掉档 3 与 `LocalAnonEscaped`。** 被拒（#94）。javac 8 上确实没有触发面，但删码要动 [#87](https://github.com/sodekim/kurisu/issues/87) 冻结的四码绑定与 [#89](https://github.com/sodekim/kurisu/issues/89) 的矩阵；留一条不可达的防御判据比改三份冻结口径便宜，且「绝不输出不可编译的代码」是 v0.3 硬线。

## 后果

- 输出树可能出现额外的独立回退 `.java`；每个文件仍只含一个顶层类，“一 root 一文件”不变。
- 宿主 `.java` 可能保留 `access$` 方法与访问器构造器（引用点规则），这是 v0.1 没有的输出面；它们带 `synthetic` 语义，但源码可编译。
- `NameTable` 必须把 `$` 名当扁平顶层名，不能按嵌套拆分；局部类名进入遮蔽分桶。
- 新诊断与 degraded 计数进入 T2 汇总；类级失败只统计“无输出”，独立回退不算失败，但会单独报告。
- 研究 #44 的“宿主方法失败保留类体”在 v0.2 落成独立顶层类；lambda 体与枚举常量体两条边界暂不闭合，分别另开票。
- [#55](https://github.com/sodekim/kurisu/issues/55) 的原型可以直接按 §2/§4/§6 做第一次内联；[#48](https://github.com/sodekim/kurisu/issues/48) 需要先实现 `access$` 的跨 classfile 解析与保留策略，独立回退才能完整。

## 实测片段

用 `temurin-8.0.504+1` 的 `javac -g -source 8 -target 8` 编译，`javap -v` 确认：

```java
class Outer {
    Runnable anonField = new Runnable() { public void run() {} };
    static Runnable sAnonField = new Runnable() { public void run() {} };

    void makeLocal(final int a) {
        class Local { int v() { return a; } }
        System.out.println(new Local().v());
    }

    Runnable lambda() {
        return () -> {
            class InLambda { int v() { return 1; } }
            System.out.println(new InLambda().v());
        };
    }
}
```

```text
Outer$1:        EnclosingMethod: p.Outer (method_index=0)
                InnerClasses:  class p/Outer$1
Outer$2:        EnclosingMethod: p.Outer (method_index=0)
                InnerClasses:  static class p/Outer$2
Outer$1Local:   EnclosingMethod: p.Outer.makeLocal
                InnerClasses:  Local=class p/Outer$1Local
Outer$1InLambda:EnclosingMethod: p.Outer.lambda$lambda$0
                InnerClasses:  InLambda=class p/Outer$1InLambda
E$1:            EnclosingMethod: p.E (method_index=0)
                superclass E; InnerClasses: static class p/E$1
Priv:           Priv(int, Priv$1); marker 参数在最后，调用点传 null
                （Priv 是另一组私有构造器 fixture，不在上面的 Outer 片段里）
```

`Outer$2` 的 `static` 标志来自静态字段初始化器；局部类 `Outer$1Local` 的自条目不带 `static`，即使声明在静态方法里。这两条是“不要照抄 classfile flags”的直接依据。
