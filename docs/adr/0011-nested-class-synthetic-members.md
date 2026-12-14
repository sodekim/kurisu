# 嵌套类与合成成员还原：宿主壳、`this$k` 与 `access$`

[lambda 与 invokedynamic 还原](https://github.com/sodekim/kurisu/issues/10) 把 `this$0`、`access$...`、成员嵌套类与 `val$x` 划出作用域，交给本票；[原型：cafebabe 到 Java 骨架的端到端管线](https://github.com/sodekim/kurisu/issues/14) 又暴露了第二条硬边界：单 class 输入下，类自身签名引用自己的嵌套类型时单文件无法编译。本 ADR 在「单个 `.class` 输入」不变的前提下，钉死成员嵌套类的输出形态，以及 `this$k`、`access$...`、`$assertionsDisabled`、`$SwitchMap$...`、`val$x` 各自保留、改写还是拒绝。所有 javac 行为都在 `temurin-8.0.504+1` 上实测（`-g`），不是记忆。

> 编号说明：合并进 `main` 时 `0010` 已被 [有界复制的复制语义与语句归属](./0010-bounded-copy-value-ownership.md) 占用，本 ADR 由 `0010` 顺延为 `0011`，正文与契约里的引用都已改为 `0011`。
>
> **v0.2 修订（[ADR 0015](./0015-output-unit-local-anon.md)）**：§3 的“局部/匿名类一律类级拒绝”与 §4 的“不读宿主 classfile”只保留给 v0.1 单类输入；v0.2 在宿主同输入单元时内联或独立回退。事实表原写“局部/匿名类无 `InnerClasses` 自条目”，javac 8 实测有自条目，已按 ADR 0015 修正。

## 事实底座

| 形态 | 实测结果 |
| --- | --- |
| 成员类自身 flags | `Outer$Inner.class` 的 `access_flags` 只有 `ACC_SUPER`；`private`/`static`/`protected` 只在 `InnerClasses.inner_class_access_flags` |
| 宿主链 | `Outer$Inner$Deep.class` 的 `InnerClasses` 同时含 `Inner of Outer`、`Deep of Inner`、`Deeper of Deep`——链可从输入类自身推出，不用猜 `$` |
| 外部实例字段 | 名是 `this$<k>`，指向直接宿主；`k` 是直接宿主的**实例层**（`static` 层级不推进，见 [ADR 0034](./0034-nested-outer-instance-levels.md)；本例无 static，`Outer`=0、`Inner`=1）；修饰符 `final` + **包级**（`final p.Outer this$0;`），跨类直读不需要 accessor |
| 构造器 | `Inner(Outer)`，`putfield this$0` 在 `invokespecial Object.<init>` **之前**；LVT 里外部实例参数与字段同名（`this$k`） |
| 私有实例读（内→外） | `getfield this$0; invokestatic Outer.access$000(Outer)I` |
| 私有实例写 | `invokestatic Outer.access$002(Outer, I)I`（访问器返回写入值） |
| 私有实例方法 | `invokestatic Outer.access$100(Outer)V` |
| 私有静态字段读 / 静态方法（内→外） | `access$200()` / `access$300()`，无 receiver |
| 反向（外→内的私有读/写） | `Inner2.access$400(Inner2)I` / `access$502(Inner2, I)I`，访问器定义在**成员所属类** `Inner2` |
| `$assertionsDisabled` | 在**使用 `assert` 的类自己**里（`Outer`、`Inner` 各一份），`<clinit>` 里赋值 |
| `$SwitchMap$...` | 在**合成类 `<Top>$1`**（本例 `Outer$1`，`ACC_SYNTHETIC` + `EnclosingMethod: q.Outer`），**不在**使用 switch 的类里 |
| 局部类 | 有 `InnerClasses` 自条目（`inner_name` 非空、`outer_class_info_index == 0`），`EnclosingMethod` 给宿主方法；`this$1` 与捕获值赋值在 `super()` 之前（ADR 0015 事实校正） |
| 匿名类 | 有 `InnerClasses` 自条目（`inner_name_index == 0`、`outer == 0`），`EnclosingMethod` 给宿主方法；捕获值是 `val$local` 字段 + 构造器参数，赋值同样在 `super()` 之前（ADR 0015 事实校正） |

三条推论决定了本 ADR 的形状：

1. **源码修饰符只能从 `InnerClasses` 取**，classfile 自身 flags 丢了可见性。
2. **`access$NNN` 的调用点与定义永远不在同一个 classfile**，单类输入下「内联成 `outer.member`」不可达——目标名只存在于访问器体里。
3. **`$SwitchMap$...` 的持有者是另一个合成类**，单类输入下既不可保留、也不可重建初始化。

## 决策

### 1 成员嵌套类作输入：宿主壳

输入类是成员嵌套类（`InnerClasses` 自条目给出 `outer_class_info` + `inner_name`，且无 `EnclosingMethod`）时，`Unit.root` 是宿主链顶端的**宿主壳**，输入类作为成员嵌套类挂在壳的 `inner` 里，逐层递归。输出文件名随之取壳的简单名：`Outer$Inner` 输入 → `Outer.java`。

壳只含**输出所需的最小声明**：

- 宿主链上每一层的类声明与输入类本身；
- 被输入类引用的宿主字段：`private <desc> <name>;`，`static` 按引用点定，`final` 丢弃（真实初值在宿主的 `<clinit>` 里，不可得），有 `ConstantValue` 时才写初值；
- 被输入类引用的宿主方法：`private <ret> <name>(<params>)` + `stub: Some(Unrepresentable)`，emit 打印占位体。API 面（名字、描述符、static）已知，方法体未知——与「调用外部库方法」同一类事实，用占位体而不是伪造 `return`；
- 被引用的兄弟嵌套类型以**桩**声明在所属类里：`interfaces` 出现处 → `interface`，其余 → `class`；类型参数按引用点实参个数合成 `T0..Tn-1`（无边界）；无成员、无体。

壳类的类头不可知，一律包级 `class`，不输出 `public`/`final`/`abstract`；输入类自己的修饰符取 `InnerClasses.inner_class_access_flags`。壳是**部分视图**：它只保证「输入类引用到的形状可编译」，不是原宿主类的等价物。

### 2 顶层类作输入：桩进 `inner`

输入类是顶层类时它自己即 `root`。被签名/体引用、且属于输入类自身嵌套类型的类，按 §1 的桩规则进 `inner`（`HashMap.Node<K,V>` 那一类）。嵌套类的**方法体不可得**（兄弟 classfile 不读，见 §3），所以桩就是它的全部输出。

### 3 局部类与匿名类作输入：类级拒绝

> **v0.2 修订（[ADR 0015](./0015-output-unit-local-anon.md)）**：宿主与类同输入单元时不再拒绝；本节描述的是 v0.1 单类/宿主缺席时的行为。

v0.1 把 `InnerClasses` 自条目 `outer_class_info_index == 0`、带 `EnclosingMethod` 的类（局部/匿名）一律类级 `EmitFailed`。它们没有可用源码名；捕获值与外部实例的赋值都在 `super()` 之前（源码不可表达）；`val$x`、`this$1` 这类字段也不存在合法的源码对应物。降级成成员类能把文件编出来，但「捕获从哪来」在单元里根本不存在，等价性无从谈起。

### 4 不读宿主 classfile

> **v0.2 修订（[ADR 0015](./0015-output-unit-local-anon.md)）**：v0.2 的 ClassPool 可按需读兄弟 classfile；本节保留为 v0.1 单类输入的限制。

v0.1 不因为 `access$` 去读同目录的 `Outer.class`：地图 Notes 已把输入钉成单个 `.class`，`Ctx` 也不承担 classpath 解析。代价写进规格——私有跨类访问的方法会成片拒绝。跨 classfile 解析（访问器体、`$SwitchMap` 持有者）留给 v0.2。

### 5 合成访问器表外：方法级拒绝

`access$NNN` 调用点只在「访问器定义与调用点同属本单元、且访问器体可解析为单条 `getfield`/`putfield`/`invoke*`」时才内联成 `owner.member`；否则**方法级拒绝**，新原因码 `NestUnresolved`（error、退出码 4）。javac 8 把访问器定义在私有成员所属类、调用点放在另一个 classfile，单类输入下这条永远走拒绝分支。

两条配套规则：输入类自己持有的 `access$NNN` 定义照旧按合成方法丢弃——单元里没有调用点，是死方法；被拒方法只留诊断，不在语句树/golden 里保留 `access$` 调用点。

> **v0.2 修订（[ADR 0022](./0022-cross-classfile-synthetic-members.md)）**：本节只保留给「类池解析不到访问器」的情形。跨 classfile 时先内联成成员访问，内联不可行则保留调用并配改名的 `$access$NNN` helper；原名字 `access$NNN` 在源码里与 javac 合成方法硬冲突，不可原样保留。

### 6 外部实例字段 `this$k`

类级判定，全中才还原：`InnerClasses` 自条目给出 `outer_class_info` + `inner_name` + 非 `static`；字段名 `this$<k>` 且 `k` 与宿主链层级一致；字段类型 == 链上第 `k` 层类；修饰符 `final + synthetic`。

还原动作：

- 读取点折叠为 `X.this`：`this$1.this$0` → `Outer.this`，`this$1` → `Inner.this`；接收者必须是 `this` 根链（javac 8 实测都是）。
- `<init>` 里的 `putfield this$k` 丢弃——它本来就在 `super()` 之前，丢掉正好消掉源码不可表达的顺序。
- 构造器描述符的首个外部实例参数在**渲染时省略**，但**不重编号槽位**：`LocalId` 是 `(slot, version)`，重编号会波及其它局部变量。`MethodDecl` 加 `elided_params: u8`，`VarTable` 里该槽位留作死变量。

例外：任一条件不满足 → 该类**不还原**，保留 `this$k` 字段与构造器参数；此时 `putfield` 从 `super()` 之前**搬到之后**（`final` 字段在构造器内赋值合法），记 `SugarDiverged`。

> **v0.2 修订（成员类内层父类，[ADR 0012 §7](./0012-constructor-initialization.md)）**：字段条件的前提是**存在** `this$<k>` 字段。javac（以及剥过无用字段的 jar 工具链）会在类只把外层实例转发给 `super(...)`/`this(...)`、自身从不保留它时，把字段整个删掉：此时没有任何 `putfield` 可丢，构造器描述符首参仍是**直接宿主**的实例。这种「零字段、只有转发」的形态按**已还原**处理（同样省略参数、同样把读取折叠成 `OuterThis`），招牌是「类里一个 `this$` 开头的字段都没有、且每个 `<init>` 的首参都是直接宿主类型」；否则仍不还原。
>
> **v0.3 修订（[ADR 0034](./0034-nested-outer-instance-levels.md)）**：本节「字段名 `this$<k>` 且 `k` 与宿主链层级一致」里的 `k` 不是链索引，而是**直接宿主的实例层**（`static` 成员层级不推进）：`Outer$Mid$Leaf` 是 `this$1`、`Outer$B$C$D` 是 `this$2`、`static` 宿主（`Stat$Mid$Leaf`、`TreeMap$AscendingSubMap$AscendingEntrySetView`）是 `this$0`。字段仍指向直接宿主；识别、折叠与失败口径以 0033 为准，`OuterThis { level }` 仍是链索引。

落点：新增 IR-A→IR-A 阶段 `nest`（`lift → nest → structure → lambda → convert`），把读取改写成 `ValueOp::OuterThis { level }`；IR-B 加 `ExprKind::OuterThis { level }`，emit 渲染 `Outer.this`（`Stmt::Expr` 位置按 IR-B 不变量 3 物化）。`this` 仍是 `LocalGet(slot 0)`，`OuterThis` 从不表示 `this`。

### 7 synthetic 过滤：引用点规则；`$SwitchMap` 修正

`prepare` 的 `ACC_SYNTHETIC` 例外从「按名字枚举」改成**引用点规则**：单元内定义的 synthetic 字段，只要被任一 `Body`（含 `<clinit>`）或签名引用就保留，否则丢弃。覆盖 `$assertionsDisabled`（本类定义 + 有引用 → 保留字段与其 `<clinit>` 赋值），也让「某个 assert 方法被拒」不会产生「字段被丢但 `<clinit>` 还在赋值」的悬空。

`access$...`、`lambda$...`、`$deserializeLambda$`、bridge 不走引用点规则：它们是实现细节的入口，一律丢弃（调用点见 §5）。

`$SwitchMap$...` 按 JDK 8 产物**不在输入类里**：引用它的方法级拒绝 `NestUnresolved`。这修正两处既有说法——ADR 0002 §10 的「保留降级形态 `switch ($SwitchMap[x.ordinal()])`，把 synthetic 静态字段一起输出」与 `src/emit/CONTRACT.md` §3.1 的同名行，在单类输入下都不成立。若某个非 javac 产物把 `$SwitchMap` 定义在输入类自身，则按引用点规则保留。

> **v0.2 修订（[ADR 0022](./0022-cross-classfile-synthetic-members.md)）**：持有者按 `SwitchMapHolder` 识别、留在类池索引里但不是候选类；枚举 switch 从它 `<clinit>` 还原，还原不了才拒绝，绝不输出数组访问或 holder 类。

### 8 bridge 与既有过滤的兜底

`ACC_BRIDGE` 丢弃（ADR 0004）、桥接按 ADR 0008 的 `FLAG_BRIDGES` 相容性判定——沿用，不重开。只加一条兜底：任何 `Methodref`/`Fieldref` 指向被 `prepare` 丢弃的成员时，引用它的方法级拒绝 `Unrepresentable`，绝不输出指向不存在成员的调用。

## 阶梯

| 输入/形态 | 输出 | 诊断 | 退出码 |
| --- | --- | --- | --- |
| 顶层类 | 输入类 + 被引用的嵌套类型桩 | — | 0 |
| 成员嵌套类，`this$k` 条件满足 | 宿主壳 + 嵌套类，`this$k` 还原为 `X.this` | — | 0 |
| 成员嵌套类，`this$k` 条件不满足 | 同上，但保留 `this$k` 字段与参数（`super()` 后赋值） | `SugarDiverged` | 0 |
| 私有跨类访问（`access$`） | 方法占位体 | `NestUnresolved` | 4 |
| enum `switch`（`$SwitchMap`） | 方法占位体 | `NestUnresolved` | 4 |
| 局部类 / 匿名类作输入 | 无输出 | `EmitFailed` | 5 |
| 调用点指向被丢弃成员 | 方法占位体 | `Unrepresentable` | 4 |

## 考虑过的选项

- **平铺：输入类作顶层类（名含 `$`）+ 同文件包级壳。** 被拒。二进制名相同，但 `Outer.this` 不可表达、跨顶层类的私有访问非法、`InnerClasses` 属性消失（反射不等价），可读性也差。
- **成员嵌套类输入一律拒绝。** 被拒。地图 Destination 明确要求 v0.1 含内部类；壳方案不需要任何兄弟 classfile，拒绝等于无谓放弃。
- **读宿主 classfile 解析 `access$` 体。** 被拒（§4）。会把「单 `.class` 输入」悄悄改成「单文件 + 兄弟元数据」，`Ctx` 第一次承担文件系统职责，而它只解决 `access$`，解决不了 `$SwitchMap`。
- **在壳里造 `access$NNN` 桩让调用方方法通过。** 被拒。能编译但调用方语义坏了却不报，只有 T2/T3 运行 diff 能抓到，与「拒绝是显式终态」冲突。
- **丢弃 `access$` 调用。** 被拒。`putfield` 场景会悄悄丢写。
- **`$SwitchMap` 保留降级形态。** 被拒（§7）。持有者是另一个 classfile；在壳里造一个空数组桩会让 `iaload` 变成 NPE 或错分支。
- **局部类降级为成员类。** 被拒（§3）。捕获值的来源在单元里不存在。
- **`this$k` 一律保留、不还原 `Outer.this`。** 被拒。这是有意的 desugared 形态，但它把可读性最好的还原面白白丢掉；条件判定全部来自输入类自身，不欠外部信息。只在条件不满足时退到它。
- **重编号局部变量槽位以删除外部实例参数。** 被拒。`LocalId` 是 `(slot, version)`，重编号会让所有下游表的身份漂移；渲染时省略参数就够了。

## 后果

- 输出文件名会随宿主壳改变（`Outer$Inner` → `Outer.java`）；`emit::file_name` 规则不变。
- 单类输入下**私有跨类访问与 enum `switch` 的方法会成片拒绝**；这是「不读兄弟 classfile」的直接代价，由 fixtures 与 T2 统计记账（归 [#12](https://github.com/sodekim/kurisu/issues/12)）。
- 壳是部分视图：`public`/`final`/`abstract` 等类级修饰符、静态初始化、未引用的成员都不在输出里；引用方需把壳与输入类当成一个整体看。
- `nest` 阶段的引入让管线多一段 IR-A→IR-A；它只改写 `this$k` 读取与 `<init>` 的外部实例赋值，不碰控制流。
- 新原因码 `NestUnresolved`（error、退出码 4）；类级拒绝继续用 `EmitFailed`（退出码 5）。
- 与既有契约的差异：`prepare` 多收一个 `model::NestPlan`；`MethodDecl` 加 `elided_params` / `stub`；IR-A 加 `ValueOp::OuterThis`、IR-B 加 `ExprKind::OuterThis`；`DiagCode` 加 `NestUnresolved`。
- ADR 0002 §10 已加修正标注；`src/emit/CONTRACT.md` §3.1 与 §3.4 已按 §7 重写。

施工从 `src/emit/CONTRACT.md` §2–§3 与 `src/ir/CONTRACT.md` §3.2/§5.2 开始；验证 fixtures 归 [#12](https://github.com/sodekim/kurisu/issues/12)（成员类 `this$0`/`Outer.this`、静态嵌套类、私有跨类访问 → 拒绝、enum `switch` → 拒绝、局部类输入 → 类级失败、匿名类输入 → 类级失败）。
