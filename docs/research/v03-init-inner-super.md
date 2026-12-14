# 静态初始化折叠与匿名类继承内层父类：CFR / Vineflower / Procyon

> 对应 wayfinder 研究票 [#75](https://github.com/sodekim/kurisu/issues/75)，父图 [#73](https://github.com/sodekim/kurisu/issues/73)。范围两件事：**（A）`static final` 字段既无 `ConstantValue` 又不在 `<clinit>` 里直存时的初值恢复**；**（B）匿名类/成员类继承内层父类时的构造器头（外层实例首参、访问器构造器 marker、两层以上嵌套的兄弟父类）**。结论落到 kurisu 的 `inits` / `local_class` / `CtorCall` 三个面上，并给出失败口径建议。
>
> 依据：三份源码的固定快照 + JVMS 8 / JLS 8 + javac 8 源码与本地 `javac` 实验 + `rt.jar` 全量实测。没有复制参考实现代码；算法描述用自然语言重写。每条事实在句末给 primary source。

## 结论

1. **`static final` 缺 `ConstantValue` 不是错误，也不需要"恢复初值"。** JVMS 5.5 里 `ConstantValue` 只是"在 `<clinit>` 之前先赋值一次"的优化；没有它的 `static final` 字段只要是**在 `<clinit>` 里被赋值**就是合法源码（JLS 8.3.1.2 blank final + §16 确定性赋值）。三个参考实现都不为这类字段凭空造值：它们做的是**把 `<clinit>` 里的赋值搬回字段声明（可选）**，搬不动的就留在 `static {}` 里。真正决定可编译性的只有一件事：**每个 blank `static final` 必须恰好被赋值一次，并且赋值语句被真正打印出来**。
2. **参考实现的静态上提全是"前缀"规则，而且只是整洁度，不是正确性需求。** CFR 只把 `<clinit>` **开头连续的纯赋值**按声明顺序上提，遇到第一条非赋值语句就停（[`StaticLifter.java:28`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/StaticLifter.java#L28)、[`:64`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/StaticLifter.java#L64)）；Vineflower 更宽，只要求"独立可重排"（[`InitializerProcessor.java:162`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/InitializerProcessor.java#L162)、[`:414`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/InitializerProcessor.java#L414)）；**Procyon 一次都不上提**，`<clinit>` 原样进 `static {}`（实测 §3.1）。三者对"赋值留在 `static {}` 里"这条路径的可编译性没有任何依赖。
3. **三者都不处理 `NoSuchFieldError`/`ExceptionInInitializerError`，也没有任何静态初始化专用降级。** 源码里这两个异常名只出现在枚举 switch 重写（`SwitchEnumRewriter` / `EclipseEnumSwitchRewriteTransform`），与 `<clinit>` 无关（实测 §3.3）。"先赋值后抛出""赋值在 `try` 里""经 `Unsafe`/`MethodHandles.Lookup` 赋值"这三种形态在参考实现里都没有特殊分支：**保持语句序即可**，语义（包括"初始化失败后字段已写的值"）自己就保住了。
4. **`<clinit>` 反编译失败时，三个参考实现都只降级方法体，不降级类，但输出不一定可编译。** Vineflower 写 `// $VF: Couldn't be decompiled` 注释并丢掉整个块（方法级：[`ClassWriter.java:333`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java#L333)，类级：[`ClassWriter.java:163`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java#L163)）；CFR 写 `throw new IllegalStateException("Decompilation failed")` 桩（[`StructuredFakeDecompFailure.java:21`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/structured/statement/StructuredFakeDecompFailure.java#L21)）。**CFR 的 throw 桩放进 `static {}` 是不可编译的**——javac 8 对静态初始化块要求"必须能正常完成"（实测 §3.3），所以这个先例不能照抄。
5. **构造器头的判据不是实参表达式，而是"目标构造器的隐藏参数掩码"。** 三个实现都先确定 `super(...)`/`new T(...)` 目标构造器**哪几个形参是编译器合成的**，打印时按索引跳过它们，剩下的实参原样打印。CFR 用 `MethodPrototype.hide/isHiddenArg`（[`:165`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/types/MethodPrototype.java#L165)、[`:181`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/types/MethodPrototype.java#L181)）；Vineflower 用 `ExprUtil.getSyntheticParametersMask`（[`:33`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/exps/ExprUtil.java#L33)、[`:38`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/exps/ExprUtil.java#L38)）；Procyon 在 `adjustArgumentsForMethodCall` 里直接按类型特征裁（[`AstMethodBodyBuilder.java:1219`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstMethodBodyBuilder.java#L1219)）。
6. **匿名类最终写成 `new Base(可见实参) { … }`：外层实例和访问器 marker 都不出现在源码实参里。** 三个实现都是这个概念（实测输出见 §3.2：`new SPrivBase(this.outerState)`、`new IBase(this.outerState)`、`new IPrivBase(this.outerState)`、`new Redirect()`、`new CharProperty()`）。kurisu 的 `local_class` 已经按"可见实参"建模（`src/local_class.rs:1302` 的 `insert_anonymous` + `anonymous_parts`），缺的只是 marker 没被摘掉。
7. **`this$k` 的 `k` 不是宿主在宿主链上的下标。** javac 用 `Lower.outerThisName` 按"字段类型自己的 enclosing-type 链长度"命名（[`Lower.java:1516`](https://github.com/openjdk/jdk8u/blob/67589cfc730eb1314350da1f01787345e067bd02/langtools/src/share/classes/com/sun/tools/javac/comp/Lower.java#L1516)）：**中间隔一个 `static` 嵌套层时 `k` 会被压回 0**。`java.util.TreeMap$AscendingSubMap$AscendingEntrySetView`（`AscendingSubMap` 是 static）字段就是 `this$0`，`javax.swing.Box$Filler$AccessibleBoxFiller`、`ConcurrentSkipListMap$SubMap$SubMapEntryIterator` 同理（实测 §2.6）。所以 kurisu 现在"字段名必须等于 `this$<chain.len()-2>`"的判据（`src/model/nest_plan.rs:178` 的 `can_restore`）会把这一族整体判死——这正是 4 条 `extends a non-static member class` 的根因。
8. **三个参考实现识别"构造器首参是外层实例"靠的是结构，不是名字**：构造函数把首参存进一个 `final`/`synthetic` 字段（CFR `Op04StructuredStatement.removeInnerClassOuterThis`、Procyon `IntroduceOuterClassReferencesTransform`），或者干脆由捕获折叠算出参数掩码（Vineflower）。Procyon 的判据最直白也最适合抄：**"字段是 synthetic、字段类型等于本类的直接外层类型"**（[`IntroduceOuterClassReferencesTransform.java:299`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/IntroduceOuterClassReferencesTransform.java#L299)、[`:332`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/IntroduceOuterClassReferencesTransform.java#L332)）。
9. **访问器 marker 的判据也是形状，不是名字。** CFR：`ACC_SYNTHETIC` + 非 public + `this(...)` 委托 + 恰好比被委托构造器多一个尾部形参且该形参类型是内部类（[`CodeAnalyserWholeClass.java:187`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/CodeAnalyserWholeClass.java#L187)）；Procyon：尾部形参的类型 `isAnonymous()`（[`AstMethodBodyBuilder.java:1247`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstMethodBodyBuilder.java#L1247)）。javac 的 marker 类型名是 `<最外层类>$<n>`，**不是 `<目标类>$<n>`**，所以 kurisu 现在 `marker_matches` 的前缀判据只能命中"目标自己就是最外层类"的少数形态（`src/nest.rs:620`）；再加 `!plan.local_or_anonymous` 的闸门（`src/nest.rs:595`），匿名类这条整族 47 个类全部落 `CtorUnrepresentable`。
10. **"`this$k` 被删、只把参数转发给 `super`" 的形态在语料里真实存在，但本机 javac 复现不出来。** guava `LocalCache$EntryIterator` 没有任何 `this$k` 字段，构造器只有 `aload_1 → super`（实测 §2.5）；我用 javac 8 与 `javac 25 --release 8` 构造的等价 fixture（含 `final`、含隐式 `super()`、含泛型父类）**都会写 `this$0` + `putfield`**。所以 ADR 0012 §7 ③ 把该形态归给 javac 这一步没有实证；形态本身必须支持，但归因建议改写成"非本仓库 javac 8 产出的 classfile"。
11. **不同外层实例的匿名类（`o.new Inner(x){}`）没有可编译的源码形态，三个参考实现都会输出坏代码**：CFR 写 `new Other.Inner(other, o.q){…}`、Vineflower 写 `new Other.Inner(o, o.q){…}`（实测 §3.2），都不是合法 Java（应为 `o.new Inner(o.q){…}`，但匿名类的 `new` 限定形态在 `ADR 0012 §7` 里仍是拒绝档）。kurisu 保持拒绝是对的，本条只确认边界。
12. **kurisu 现状（本机 debug 构建，`main@cac8765`，`rt.jar` 全量）四族实测**：`<clinit>` 占位 → `EmitFailed` 15 个类（真类级失败）；`static final` 无检测到写入 → `= 0/null` 兜底 101 个类（**文件写出但 javac 拒绝**）；匿名类 marker → `unresolved accessor constructor` 47 个类（类级失败）；两层以上兄弟父类 → `extends a non-static member class` 4 个类（类级失败）。合计 `failed=322 / files=12980`。**v0.2 验收 §7.1 把 107 条归到 `EmitFailed` 的统计口径需要重读**：在 `main` 上这条诊断是非致命的（类照样写出），真正的类级失败是 `<clinit>` 占位那 15 个。
13. **落点**：静态侧修"写检测"和"`<clinit>` 占位不再类级失败"两处（§5.1）；构造器头侧把外层字段判据从名字改成描述符、把 marker 判据从名字改成形状并放开匿名类（§5.2）。**不做**静态上提（§5.1 R3）、不改 `perform` 面的糖。

## 0. 快照、术语与实验方法

### 0.1 快照

| 项目 | 版本/提交 | 使用的源码 |
| --- | --- | --- |
| CFR | 0.152，tag `0.152` = [`68477be`](https://github.com/leibnitz27/cfr/tree/68477be3ff7171ee17ddd1a26064b9b253f1604f) | [`cfr-0.152-sources.jar`](https://repo1.maven.org/maven2/org/benf/cfr/0.152/cfr-0.152-sources.jar)，SHA-256 `7b6e7e20…` |
| Vineflower | 1.12.0，tag `1.12.0` = [`b827398`](https://github.com/Vineflower/vineflower/tree/b8273988af850e8cfb234ca08d129058502b032f) | [`vineflower-1.12.0-sources.jar`](https://repo1.maven.org/maven2/org/vineflower/vineflower/1.12.0/vineflower-1.12.0-sources.jar)，SHA-256 `9ac4120c…` |
| Procyon | 0.6.0，tag `v0.6.0` = [`05ff703`](https://github.com/mstrobel/procyon/tree/05ff703eafbbbc6afa0484946f5a3f2c83d773bb) | [`procyon-compilertools-0.6.0-sources.jar`](https://repo1.maven.org/maven2/org/bitbucket/mstrobel/procyon-compilertools/0.6.0/procyon-compilertools-0.6.0-sources.jar)，SHA-256 `f02fa994…` |
| javac 8 | Temurin `1.8.0_504`（`jdk8u504-b01`） | [`openjdk/jdk8u`](https://github.com/openjdk/jdk8u) `67589cfc730eb1314350da1f01787345e067bd02` 的 `Lower.java` |
| kurisu | `main@cac8765`（v0.2） | 本机 `cargo build`（debug） |

三个 SHA-256 前缀与 [`local-anon.md`](local-anon.md) §0.1 记录的同一批 jar 一致，所以行号可以互相引用。Procyon 0.6.0 的 CLI 工件（`procyon-decompiler`）在 Maven Central 上没有 0.6.0，本次用 `procyon-compilertools` + `procyon-core/expressions/reflection` 0.6.0 以 `Decompiler.decompile(path, …)` 驱动；引擎与 CLI 相同。

### 0.2 术语

- **字段初值**（`FieldDecl.init`）：写在字段声明上的初始化表达式（GLOSSARY）。
- **blank `static final`**：`static final` 且**没有** `ConstantValue`、因而必须在 `static {}` 里赋值一次的字段。它是 JLS 8.3.1.2 的合法形态，不是"数据缺失"。
- **static 折叠**：把 `<clinit>` 里的 `putstatic` 搬回字段声明、并从块里删掉的变换。本文按参考实现的叫法称**上提（lift）**。
- **外层实例参数**：非 static 成员类的构造器首参（`this$k` 字段的来源）；匿名类的首参是它**自己**的外层实例（捕获）。
- **兄弟父类**：父类与子类同属一个外层类；`Outer$Mid$Leaf extends Outer$Mid$Base` 是两层以上的形态。
- **访问器构造器 / marker**：javac 为跨类访问私有构造器生成的 `ACC_SYNTHETIC` 构造器，尾部多一个 marker 形参；marker 类名是 `<最外层类>$<n>`（GLOSSARY 已记录）。

### 0.3 实验方法

1. **fixture**（javac 8 `-g -source 8 -target 8`，另用 Temurin 25 `--release 8 -g` 复跑一遍确认不是 javac 版本差异）：
   - `fx/Statics`：`static final` 六连（直算 / 空白 + 直存 / 赋值后抛 `if` / `try/catch` 里赋值 / 常量赋值）；
   - `fx/Anons`：匿名类继承四种父类（static 嵌套公开 ctor / static 嵌套私有 ctor / 成员类公开 ctor / 成员类私有 ctor）+ 实例初始化块 + 静态方法里的匿名类；
   - `fx/Nest`：`static class Mid { class Base; class LeafFwd extends Base; class LeafUse; class PrivBase; class SubPriv }` 与 `class MidInner { class Base2; class Leaf2; class LeafOuterInner }`；
   - `fx/Other` + `fx/UseOther`：`o.new Inner(x){}` 的限定形态。
   fixture 源码不提交（与 `local-anon.md` 一致，只保留结论与复现要点）。
2. **三个反编译器**：对 fixture jar（宿主齐备）与 `rt.jar` 的定向子集 jar（`probe2.jar`，含 `TreeMap$*`、`ProcessBuilder$*`、`Pattern$*`、`Box$*`、`Unsafe`、`MethodHandles$*` 与宿主）各跑一遍；另对**单独一个 classfile**（宿主缺席）跑，观察"外来 nest"行为。
3. **javac 8 反证**：`javac` 编译生成的源码形态（`super(1)`、`static {}` 只有 throw 等）以确认哪些形态真的可编译。
4. **kurisu 实测**：`kurisu <rt.jar> -o …` 全量跑一次（`candidates=19124 files=12980 failed=322`），按诊断族聚合；再对 `fx/classes` 目录跑一次，观察匿名类失败的宿主侧表现。
5. **字节码取证**：`javap -p -c -v` 取描述符、`inner_classes` 表与 `this$k` 字段名。

### 0.4 限制

- 参考实现的结论固定在 §0.1 快照；CFR 的上提规则带 `liftconstructorinit` 开关（默认 true），Vineflower 的 `hideEmptySuper` 也受偏好开关控制，默认值随版本可能变。
- `rt.jar` 实测是本机 debug 构建，计数与 v0.2 验收（release）有 ±5% 差异；结论只看**族**与**因果**，不看绝对值。
- 没有覆盖 Kotlin/Scala/混淆产物、Java 9+ nestmates、records/sealed；这些在 v0.3 的 out of scope 里。
- `javac 25 --release 8` 只用来确认形态不是"javac 8 特有"，不代表 v0.3 支持 modern javac 的产量。

## 1. `static final` 的初值：参考实现到底在做什么

### 1.1 缺 `ConstantValue` 只是"少了一条赋值捷径"

JVMS 8 §5.5 的类初始化步骤里，`ConstantValue` 属性的值在 `<clinit>` **之前**赋给静态字段；§4.7.2 明确它只对 `static` 字段有意义。于是同一个源码 `static final X f = expr` 有两种编译结果：

- `expr` 是编译期常量（含 `String` 字面量与 `static final` 的常量传播）→ 字段带 `ConstantValue`；
- 否则 → 字段没有 `ConstantValue`，`<clinit>` 里有一条 `putstatic`。

后者对源码完全合法：JLS 8.3.1.2 允许 blank final，§16 只要求"在每个正常完成的路径上恰好赋值一次"。**推论**：反编译器不需要"恢复初值"这回事，它只需要**保证 `putstatic` 变成源码里的某条赋值**。这也是三个参考实现的共同前提——它们没有"给字段造初值"的路径，只有"把赋值搬去声明处（可选）"。

### 1.2 CFR：前缀上提，遇非赋值即停

`StaticLifter.liftStatics`（[`StaticLifter.java:28`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/StaticLifter.java#L28)）的规则，逐条对应源码：

1. 候选集 = **声明顺序**的 `static`、非 `synthetic`、且 `getInitialValue() == null`（即无 `ConstantValue`）的字段；
2. 取 `<clinit>` 的语句块（`MiscStatementTools.getBlockStatements`），**分析不出块就直接放弃**；
3. 从块首逐条前进：跳过注释，遇到第一条**不是 `StructuredAssignment`** 的语句 `break`；
4. 每条赋值的左值必须是 `StaticVariable`，必须能按"名字 + 类型"在该类里解析到字段（`NoSuchFieldException` → 停），并且必须是候选集里的**下一个**字段（顺序不符 → 停）；
5. 命中则 `field.setInitialValue(rhs)` 并 `nopOut()` 掉这条赋值。

常量、直接方法调用、静态字段读都算赋值，所以它们都能被上提；`if`/`try`/局部变量声明都不行。实测（§3.1）：

- `WithIf`：`A = compute(); C = mk(); if (C == null) throw …; D = 1;` → 上提 `A`、`C`，`if` 与 `D` 留在 `static {}`；
- `WithTry`：`try` 前面有一条**被 CFR 自身上提（hoist）到块首的局部声明 `int v;`**，于是第一条语句不是赋值，**一条都没上提**；
- 因此"上提多少"取决于 CFR 自己的局部声明摆位，而不是源码顺序——这也是它只当整洁度处理的原因。

开关：`liftconstructorinit` 默认 true（[`OptionsImpl.java:352`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/getopt/OptionsImpl.java#L352)），调用点在 [`CodeAnalyserWholeClass.java:63`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/CodeAnalyserWholeClass.java#L63)，注释写明动机是"看起来更整洁"以及"接口在 Java 7 不允许 `<clinit>`"（[`:369`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/CodeAnalyserWholeClass.java#L369)）。

### 1.3 Vineflower：按"独立性"上提，不是严格前缀

`InitializerProcessor.extractStaticInitializers`（[`:162`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/InitializerProcessor.java#L162)）只看 `<clinit>` 的**第一条数据语句**里的 exprent 列表，逐条尝试，判定交给 `isExprentIndependent`（[`:414`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/InitializerProcessor.java#L414)）：

- RHS 里除 `this`/`X.this` 外不得出现局部变量（所以 `D = v` 永不独立）；
- 引用本类字段时：该字段不能是"被赋值多次"的（`multiAssign`）；本类静态字段**声明在更后面**时不拒绝，而是把引用**限定**成 `Class.field`（避开字段初始化器的前向引用限制）；
- 已经判断为不可上提的字段（`notInlined`）会让依赖它的后续赋值一起失败。

`inlineInitializers`（接口与 enum）不要求独立，强制上提。**前提**是 `<clinit>` 反编译成功（`method.root != null`），否则整个 `extractStaticInitializers` 都不会被调用（[`:29`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/InitializerProcessor.java#L29)）。

实测（§3.1）：`Statics` 上提 `A`、`B`、`C` 三条（第四条是 `if`，不是同一列表），`D/E/F` 留在 `static {}`；`WithTry` 上提 `A`（`int v;` 不是赋值 exprent，不打断）。

### 1.4 Procyon：不上提

`AstBuilder` 里字段初值只有一个来源：`ConstantValue`（`FieldDefinition` 的 initializer）。`<clinit>` 原样变成 `static {}`。实测（§3.1）`Statics` 的六个字段全部保持空白，块内语句顺序与字节码一致。这是最保守、也最贴近"只保证可编译"的做法。

### 1.5 失败口径：三者都不因 `<clinit>` 降级类

| 实现 | `<clinit>` 反编译失败时 | 输出可编译吗 |
| --- | --- | --- |
| CFR | 方法体换成 `/* This method has failed to decompile … */` + `throw new IllegalStateException("Decompilation failed");`（[`StructuredFakeDecompFailure.java:21`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/structured/statement/StructuredFakeDecompFailure.java#L21)） | **否**。javac 8 对静态初始化块要求"必须能正常完成"，`static { throw …; }` 直接报 `initializer must be able to complete normally`（实测 §3.3）；而且原来那些 blank final 也全没赋值 |
| Vineflower | 丢掉 `<clinit>` 整个方法，只留 `// $VF: Couldn't be decompiled` 注释（方法级 [`ClassWriter.java:333`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java#L333)，类级 [`ClassWriter.java:163`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java#L163)）；`InitializerProcessor` 在此之前已经跳过静态上提 | **否**（blank final 悬空） |
| Procyon | 没有静态初始化专用分支；方法级失败走通用异常路径，字段同样不赋值（具体产出未逐路径验证） | **否** |

**"先赋值后抛出""赋值在 `try` 里""经 `Unsafe`/`MethodHandles.Lookup` 赋值"在三个实现里都没有分支。** 源码检索：`NoSuchFieldError`/`ExceptionInInitializerError` 只出现在枚举 switch 重写（CFR `SwitchEnumRewriter`、Procyon `EclipseEnumSwitchRewriterTransform`），与 `<clinit>` 无关（实测 §3.3 的 grep）。原因是这三类形态在**保持语句序**的前提下语义自动正确：

- `static { F = mk(); throw new E(); }` 打印成同样的两条语句，`F` 在异常抛出前已写，`ExceptionInInitializerError` 的成因不变；
- `try { … } catch …` 打印成 `try/catch`，`F` 的确定性赋值由 javac 重新核验；
- `Unsafe`/`MethodHandles.Lookup` 写字段（`sun/misc/Unsafe.theUnsafe`、`MethodHandles$Lookup.PUBLIC_LOOKUP`）在字节码里就是普通的 `putstatic`，源码写成 `static {}` 里的赋值即可；**如果整个类里根本没有对某字段的 `putstatic`**（native 初始化或反射写），三个实现都只能留下一行空声明，输出不一定可编译。

### 1.6 对 kurisu 的直接含义

`src/emit/mod.rs:2199` 的 `static_init_expr` 已经有"无 `ConstantValue` 且无 `<clinit>` 写入 → `= 0/null` + `Unrepresentable`"的兜底。问题不在兜底本身，而在**"写入"是怎么判断的**：

- `collect_static_writes`（`src/emit/mod.rs:2299`）只从 IR-B 的 `<clinit>` body 走 `Seq` / `Assign` / `If` / `Switch`（`collect_static_writes_in`，`:2312`），**`Try` / `Loop` / `Block` / `Labeled` 不进去**；
- `<clinit>` body 被拒（占位）时 `bodies[index]` 是 `None`，`writes` 自然为空 → 整个类的 blank final 全部被当成"没写过"。

两个后果在 `rt.jar` 上都实测到了（§3.4）：101 个类拿到 `= 0/null` 而块里其实还有赋值（不可编译），15 个类直接 `EmitFailed`（`<clinit>` 无法打印，见 `src/emit/mod.rs:669`）。

## 2. 继承内层父类的构造器头

### 2.1 字节码形态（javac 8 实测）

`javac 8 -g` 编译 §0.3 的 fixture 后，`javap` 得到的 `super` 头与源码形态一一对应：

| 源码 | 构造器描述符 | `super` 头 | 外层实例参数来源 |
| --- | --- | --- | --- |
| `new SBase(){}`（static 嵌套、公开 ctor） | `(Anons)` | `SBase.<init>()` | 无（首参只是匿名类自己的外层捕获） |
| `new SPrivBase(x){}`（static 嵌套、私有 ctor） | `(Anons, int)` | `SPrivBase.<init>(int, Anons$1)` | 无；尾部是 marker |
| `new IBase(x){}`（成员类、公开 ctor） | `(Anons, int)` | `IBase.<init>(Anons, int)` | 首参 = 匿名类自己的外层实例 |
| `new IPrivBase(x){}`（成员类、私有 ctor） | `(Anons, int)` | `IPrivBase.<init>(Anons, int, Anons$1)` | 首参外层 + 尾部 marker |
| `o.new Inner(x){}`（另一个外层实例） | `(UseOther, Other, int)` | `Other$Inner.<init>(Other, int)` | 第 2 参是限定 `new` 的目标外层 |
| `class LeafFwd extends Base { LeafFwd(){ super(1); } }`（`Mid` static） | `(Nest$Mid)` | `Base.<init>(Mid, int)`，字段 `this$0` | 首参 = 本类外层，**字段名是 `this$0`** |
| `class Leaf2 extends Base2 { … }`（`MidInner` 非 static） | `(Nest$MidInner)` | `Base2.<init>(MidInner, int)`，字段 `this$1` | 首参 = 本类外层，字段名 `this$1` |
| `class SubPriv extends PrivBase { SubPriv(){ super(1); } }` | `(Nest$Mid)` | `PrivBase.<init>(Mid, int, Nest$1)` | 首参外层 + 尾部 marker |

rt.jar 里同族代表：`java/util/regex/Pattern$1`（`super CharProperty.<init>(Pattern$1)`，marker-only，无外层）、`java/lang/ProcessBuilder$Redirect$1`（`super Redirect.<init>(ProcessBuilder$1)`）、`java/util/TreeMap$AscendingSubMap$AscendingEntrySetView`（`super EntrySetView.<init>(NavigableSubMap)`，字段 `this$0`）、`javax/swing/Box$Filler$AccessibleBoxFiller`（`super AccessibleAWTComponent.<init>(Component)`，字段 `this$0`）。

### 2.2 统一判据：目标构造器的隐藏参数掩码

三个实现的做法可以归一成一句话：**打印 `super(...)`/`new T(...)` 时，先解析目标构造器的形参表，按索引跳过编译器合成的形参，剩下的实参原样打印。** 差别只在"怎么算出哪些是合成的"。

**CFR。** 分两步：

1. 找出访问器构造器并按原型记"隐藏尾参"：`removeInnerClassSyntheticConstructorFriends`（[`CodeAnalyserWholeClass.java:187`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/CodeAnalyserWholeClass.java#L187)）要求**四条同时成立**——`ACC_SYNTHETIC`、不是 public、存在 `this(...)` 委托（`ConstructorUtils.getDelegatingPrototype`）、自己的形参恰好多一个且多出来的是**最后一个**、该形参类型 `getInnerClassHereInfo().isInnerClass()`；成立则 `prototype.hide(最后一个下标)` 且 `method.hideSynthetic()`（该构造器整体不打印）。
2. 找出"非 static 成员类的构造器首参"并隐藏：`removeInnerClassOuterThis`（[`:248`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/CodeAnalyserWholeClass.java#L248)）要求**所有非委托构造器**都满足"首参被存进同一个 `final` 字段"（`Op04StructuredStatement.findInnerClassOuterThis`），且该字段的类型是"本类的传递内部类祖先"（`isTransitiveInnerClassOf`）；成立则把字段标记为隐藏、`prototype.hide(0)`、把构造器里对该参数的使用替换成字段（[`Op04StructuredStatement.java:884`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op04StructuredStatement.java#L884)）。
3. 打印时按掩码跳过：匿名类走 `ClassFileDumperAnonymousInner.dumpWithArgs`（[`:23`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/entities/classfilehelpers/ClassFileDumperAnonymousInner.java#L23)）里的 `if (usedMethod != null && usedMethod.isHiddenArg(i)) continue;`；匿名类的 `super(...)` 语句本身则由 `AnonymousClassConstructorRewriter` 直接 `nopOut` 掉（[`AnonymousClassConstructorRewriter.java:41`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/AnonymousClassConstructorRewriter.java#L41)）。

**Vineflower。**

1. 匿名类的构造器里，首条 `super`/`this` 调用被从 body 里摘掉（`NestedClassProcessor`，[`:659-666`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L659)），捕获折叠把"字段 ← 参数"的配对删掉，于是匿名构造器的可见参数表就等于源码 `new Base(...)` 的实参表。
2. 打印调用时按目标类的 `synthParameters` 掩码跳过：`ExprUtil.getSyntheticParametersMask`（[`:33`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/exps/ExprUtil.java#L33)、[`:38`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/exps/ExprUtil.java#L38)）——目标类在本次反编译集合里就用它算好的掩码；不在集合里但目标是"非 static 的成员类"时，掩码退化成"只有第 0 个参数"，且 staticness 从 `InnerClasses` 条目读（[`:62-74`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/exps/ExprUtil.java#L62)，注释点明 Java 9+ 的类 flags 不可靠）。
3. `InitializerProcessor.hideEmptySuper`（[`:99`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/InitializerProcessor.java#L99)）把"全参数都是合成参数"的 `super()`/`this()` 直接不打印。

**Procyon。**

1. 构造器里 `this.<synthetic 字段> = <参数>`：若字段是 `synthetic` 且**字段类型等价于本类的直接外层类型**，就把该参数从构造器声明里删掉、删掉这条赋值、其余使用点换成 `Outer.this`（[`IntroduceOuterClassReferencesTransform.java:299`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/IntroduceOuterClassReferencesTransform.java#L299)、[`:325`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/IntroduceOuterClassReferencesTransform.java#L325)、[`:332`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/IntroduceOuterClassReferencesTransform.java#L332)）。
2. 打印构造器调用时，对"目标是嵌套类、且目标是**没有 flags 的 `synthetic`** 构造器"（即 javac 访问器构造器）：先**从尾部往前**去掉类型是匿名类的形参（marker 的宽度），再在目标类非 static 时去掉第 0 个（外层实例），最后把剩下的参数按目标构造器自己的形参表重排（[`AstMethodBodyBuilder.java:1219`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstMethodBodyBuilder.java#L1219)、[`:1247`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstMethodBodyBuilder.java#L1247)、[`:1256`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstMethodBodyBuilder.java#L1256)）。

**三者共有的关键性质**：判据全是**形状/类型**，没有一个用 `this$k` 的名字或 marker 类的名字。CFR 唯一用到名字的地方是 `marker` 的 `InnerClasses` 分类，以及"目标构造器的原型"（名字 + 描述符）查表；Procyon 只用 `isSynthetic` + 类型等价；Vineflower 用计算出的掩码。这就是它们能同时吃下 `this$0`/`this$1`/`this$2` 的原因。

### 2.3 匿名类：实参表 = 匿名构造器的可见形参

三者都输出 `new Base(可见实参){…}`，**外层实例与 marker 都不出现在源码实参里**。实测（§3.2）：

```java
// fx.Anons，宿主齐备时三者一致
return new SPrivBase(this.outerState) { int extra = 3; };   // static 嵌套 + 私有 ctor（marker 被吞）
return new IBase(this.outerState)     { int extra = 4; };   // 成员类（外层被吞）
return new IPrivBase(this.outerState) { int extra = 5; };   // 成员类 + 私有 ctor（外层与 marker 都被吞）

// rt.jar 定向子集（宿主齐备）
return new Pattern.CharProperty() { boolean isSatisfiedBy(int v) { … } };   // Vineflower 限定类型名；CFR 同形，写 `new CharProperty()`
public static final ProcessBuilder.Redirect PIPE = new ProcessBuilder.Redirect() { … };   // Vineflower
```

这条规则对 kurisu 特别友好：`local_class::anonymous_parts` 已经只把 `CtorCall.args` 当"可见实参"，`insert_anonymous` 也已经对"基类是非 static 成员类"丢掉首参（`src/local_class.rs:1325`）。**匿名类路径其实不需要理解 marker**——它只需要 marker 不要卡在更早的 `nest` 阶段（§5.2 R6）。

### 2.4 成员类：`super(可见实参)`，外层实例隐式

成员类（非匿名）的 `super(...)` 语句会保留在构造器里，但实参同样按目标构造器的掩码裁剪。实测（宿主齐备，三个实现一致）：

```java
// fx.Nest$MidInner$Leaf2（外层 this$1）
Leaf2() { super(MidInner.this.n); }

// fx.Nest$Mid$LeafFwd（外层 this$0，static 中间层）
LeafFwd() { super(1); }

// fx.Nest$Mid$SubPriv（父类私有 ctor，head 里带 marker）
SubPriv() { super(1); }

// rt.jar：TreeMap$AscendingSubMap$AscendingEntrySetView
final class AscendingEntrySetView extends NavigableSubMap.EntrySetView {
    AscendingEntrySetView() { }          // CFR：构造器保留、super(...) 整条不打印
}
```

javac 接受这些形态（fixture 源码原样编译通过），因为 `super` 的外层实例是**由编译器按本类的外层实例隐式补的**：JLS 8.8.7.1 里显式 `super(...)` 的实参只是目标构造器的源码形参，enclosing instance 不在其中。

### 2.5 "`this$k` 字段被删、只把参数转发给 `super`"

形态本身：`com.google.common.cache.LocalCache$EntryIterator`（guava 33.0.0-jre，major 52）没有 `this$0` 字段，构造器体只有 `aload_0; aload_1; invokespecial LocalCache$HashIterator.<init>(LocalCache); return`（实测 §3.5）。

三个实现的结果并不一致，但都不需要本类的字段：

- **CFR**：本类无字段 → `removeInnerClassOuterThis` 因为找不到 `this.this$k = p0` 的存而提前 return（它不隐藏 0 号参数），于是把外层参数原样打印进构造器签名。实测 guava 全文输出 `final class EntryIterator extends HashIterator<Map.Entry<K, V>> { EntryIterator(LocalCache this$0) { } … }`：可编译，但多一个源码里不存在的形参（`super()` 整条不打印，外层实例由 javac 隐式补）。
- **Vineflower**：捕获折叠 + 掩码，把这个"只有合成参数"的构造器整个省掉。实测输出 `final class EntryIterator extends LocalCache<K, V>.HashIterator<Entry<K, V>> { … }`，没有构造器。
- **Procyon**：`adjustArgumentsForMethodCall` 的"目标是非 static 成员类 → 去掉第 0 个实参"只需要**目标类型**，不需要本类字段，所以 `super()` 的实参同样为空（规则见 §2.2；本次没有在 guava 上跑通整类实验）。

所以判据应当挂在**目标构造器**上：外层实例是否隐式，由"目标是哪个类的构造器"决定；本类有没有 `this$k` 字段只决定"构造器签名里那个参数能不能删"。kurisu 的 `forwards_only`（`src/model/nest_plan.rs:208`）已经是这个思路，保留它。

**归因更正**：ADR 0012 §7 ③ 写"javac 删掉 `this$k` 字段"。本机 javac 8（`1.8.0_504`）与 `javac 25 --release 8` 在四种等价 fixture（`final`/非 `final`、显式 `super()`/隐式、泛型父类/普通父类）上**都生成 `this$0` + `putfield`**（§3.6）。所以 guava 这个 classfile 不是本机 javac 8 的产物（可能是新版本 javac 或别的工具链），形态必须支持，但"javac 会删字段"这句没有实证。

### 2.6 两层以上：`this$k` 的 `k` 不是链下标

javac 的命名规则在 `Lower.outerThisName`（[`Lower.java:1516`](https://github.com/openjdk/jdk8u/blob/67589cfc730eb1314350da1f01787345e067bd02/langtools/src/share/classes/com/sun/tools/javac/comp/Lower.java#L1516)）：

```java
Type t = type.getEnclosingType();          // type = 外层实例的类型
int nestingLevel = 0;
while (t.hasTag(CLASS)) { t = t.getEnclosingType(); nestingLevel++; }
Name result = names.fromString("this" + '$' + nestingLevel);
while (owner.members().lookup(result).scope != null)  // 冲突就继续加 $
    result = names.fromString(result + '$');
```

`type.getEnclosingType()` 只在**该层是 inner（非 static）**时非空，所以 `k` = "外层类型自己的 enclosing-type 链长"，等价于**沿 enclosing-type 链数的宿主深度**——中间隔一层 `static` 嵌套就断链，`k` 归零。实测：

| 类 | 外层链 | 字段 | 备注 |
| --- | --- | --- | --- |
| `Nest$Mid$LeafFwd` | `Nest`(static `Mid`) | `this$0 : Mid` | `Mid` 是 static → 0 |
| `Nest$MidInner$Leaf2` | `Nest` → `MidInner` | `this$1 : MidInner` | 全 inner → 1 |
| `Elide$Holder$C4` | `Elide` → `Holder` | `this$1 : Holder` | 全 inner → 1 |
| `TreeMap$AscendingSubMap$AscendingEntrySetView` | `TreeMap`(static `AscendingSubMap`) | `this$0 : AscendingSubMap` | static 断链 |
| `Box$Filler$AccessibleBoxFiller` | `Box`(static `Filler`) | `this$0 : Filler` | static 断链 |
| `ConcurrentSkipListMap$SubMap$SubMapEntryIterator` | `ConcurrentSkipListMap`(static `SubMap`) | `this$0 : SubMap` | static 断链 |

**还有第二个不稳定因素**：同名冲突时 javac 会继续追加 `$`（`this$0$`）。所以 `this$k` 只能当注释用，不能当键。

kurisu 现在的两处判据都把它当键：`can_restore`（`src/model/nest_plan.rs:178-199`）要求字段名等于 `this$<chain.len()-2>`；`rewrite_outer_reads`（`src/nest.rs:135`）与 `drop_outer_stores`（`src/nest.rs:195`）同样按名字过滤。三处叠加的结果就是 4 个 rt 类（`AscendingEntrySetView`、`AccessibleBoxFiller`、`SubMapEntryIterator` 等）在 `drop_super_inner_arg`（`src/nest.rs:290`）里因为"首参不是 `OuterThis`"被判 `CtorUnrepresentable`。

### 2.7 不同外层实例：没有可编译形态，三者都输出坏代码

`o.new Inner(x) {}` 的字节码是 `Other$Inner.<init>(Other, int)`，其中 `Other` 是 `o`。源码必须是 `o.new Inner(x) {}`（限定类实例创建表达式）。实测（§3.2）：CFR 输出 `new Other.Inner(other, o.q){…}`，Vineflower 输出 `new Other.Inner(o, o.q){…}`，两者都不是合法 Java（匿名类不是"内部类的成员"，不能写成 `new Other.Inner(outer, arg)`）。Procyon 输出 `new Other.Inner(o, o.q){}` 同病。**结论**：这条形态没有可照抄的"正确输出"；kurisu 继续类级拒绝（ADR 0012 §7 的 `expr.new`/`expr.super` 档）是合理的边界，不属于本票要修的部分。

## 3. 实验记录

以下命令在 `%TEMP%` 下执行，fixture 与产物不入库；这里只贴与结论相关的片段。

### 3.1 静态初值

`javac 8 -g -source 8 -target 8` 编译 `fx.Statics`（`A=compute()`、`B`/`C`/`D` 空白、`E=7`、`F=compute()`，块内依次是直存、赋值后 `if` 抛、`try/catch`、常量赋值）：

- `javap` 确认：除 `E`（常量赋值仍无 `ConstantValue`，因为它在 `static {}` 里而不是声明处）外全部无 `ConstantValue`，`<clinit>` 有各自的 `putstatic`。
- **CFR 0.152**（`--outputdir`）：`Statics` **一条都没上提**——CFR 把 `int v;` 提到了块首（`static { int v; A = …`），第一条不是赋值，`liftStatic` 直接停（`StaticLifter.java:64` 的 `break` 分支）。`WithIf`/`WithTry` 的精简 fixture 则分别上提了 2 条 / 0 条。
- **Vineflower 1.12.0**：`Statics` 上提 `A`、`B`、`C`（`static final int A = compute();` 等），`static {}` 只留 `if` 之后的语句；`WithTry` 上提 `A`。
- **Procyon 0.6.0**：六个字段全部空白，`static {}` 保持原序。
- kurisu（debug）：同一 fixture 输出"字段全空白 + 单个 `static {}`"，可编译；与 Procyon 一致。

### 3.2 构造器头

宿主齐备（fixture jar / `probe2.jar`）时，三个实现输出 §2.3、§2.4 的形态；宿主缺席（只喂 `Pattern$1.class`）时：

- CFR：`class ProcessBuilder.Redirect.1 extends ProcessBuilder.Redirect { ProcessBuilder.Redirect.1() { super(null); } }` ——marker 原样打印成 `null`；
- Vineflower：`class Pattern$1 extends Pattern$CharProperty { Pattern$1(int a,int b){ super(null); … } }`（marker 原样）、`Box$Filler$AccessibleBoxFiller` 则打印 `super(var1)`（外层实例原样）；
- Procyon：`class ProcessBuilder$Redirect$1 extends Redirect { … }`，**整个构造器不打印**（隐式 `super()`），对私有父 ctor 不可编译。

也就是说：**匿名类的实参裁剪发生在"宿主在作用域内、匿名类被认出并内联"之后**，宿主缺席时只剩单类视图，实参原样打印；成员类 `super` 头上的 marker 掩码则要求**目标类**在作用域内。两者都落在类池查询上，对 kurisu 的 `-cp` 策略有直接含义（§5.2 R6、R7）。

### 3.3 `<clinit>` 降级的可编译性反证

```java
public class Ok {
    static final int A;
    static final String B;
    static { throw new IllegalStateException("decompilation failed"); }
}
```
`javac 8` 报 `initializer must be able to complete normally`（JLS 8.7 对静态初始化块的要求）。所以 §1.5 表里 CFR 的 throw 桩在 `<clinit>` 位置上不可编译，不能作为 kurisu 的降级模板。

`grep -r "NoSuchFieldError\|ExceptionInInitializerError"` 在三份源码里只命中枚举 switch 重写（CFR `SwitchEnumRewriter.java:134`、Procyon `EclipseEnumSwitchRewriterTransform.java:417`）。

### 3.4 kurisu 全量 `rt.jar`

命令：`kurisu <jre>/lib/rt.jar -o <tmp>`，本机 debug 构建，`main@cac8765`。汇总行 `candidates=19124 files=12980 failed=322 skipped=23 placeholders=4750 degraded=1176`。按诊断聚合：

| 诊断（错误级别） | 类数 | 写出文件？ | 含义 |
| --- | ---: | --- | --- |
| `static initializer could not be decompiled`（`EmitFailed`） | 15 | 否 | `<clinit>` body 是占位（`src/emit/mod.rs:667-676`） |
| `static final field X has no ConstantValue and no static initializer assignment`（`Unrepresentable`） | 101 | **是** | `= 0/null` 兜底（`src/emit/mod.rs:2243`） |
| `constructor head targets X through an unresolved accessor constructor`（`CtorUnrepresentable`） | 47 | 否 | 匿名类的 `super` 头带 marker（`src/nest.rs:73-80`） |
| `X extends a non-static member class; only expr.super(...) is legal`（`CtorUnrepresentable`） | 4 | 否 | 两层以上/静态链的 `this$k`（`src/nest.rs:320-334`） |

致命码的并集只有 115 个类，其余 207 个失败是宿主级联（与 ADR 0017 的模型一致）。

**101 个"写出但不可编译"的实证**（`com/sun/java/util/jar/pack/BandStructure.java`）：第 28 行 `static final Coding BYTE1 = null;`，第 573 行 `BandStructure.BYTE1 = …;` 在 `static {}` 里——javac 报 `cannot assign a value to final variable BYTE1`。根因是 `collect_static_writes_in` 没进 `Try`/`Loop`/`Block`/`Labeled`，或 `<clinit>` body 已是占位。

**匿名类失败对宿主的影响**（`fx/classes` 实测）：

```java
Object a2() { return new fx.Anons$2(this, this.outerState); }   // 也是二进制作类型名
Object a3() { return new fx.Anons.IBase(this.outerState) { … }; }  // 无 marker 时正常内联
```

`Anons$2`/`Anons$4`（带 marker）在 `nest` 阶段就类级失败，宿主的调用点退化成 `new <二进制名>(<合成实参>)`——既不可编译也带捕获实参。修 marker 之后这两处会变成 §2.3 的正确形态。

### 3.5 无字段的转发形态

`javap -p -c com.google.common.cache.LocalCache$EntryIterator`（guava 33.0.0-jre）：无 `this$0` 字段，构造器 `(LocalCache)` 体只有 `aload_0; aload_1; invokespecial LocalCache$HashIterator.<init>(LocalCache); return`；`InnerClasses` 自条目为 `final … of class LocalCache`（非 static）。

对整包跑 CFR 与 Vineflower（`guava-33.0.0-jre.jar`，宿主齐备）：

- CFR：`final class EntryIterator extends HashIterator<Map.Entry<K, V>> { EntryIterator(LocalCache this$0) { } … }`——参数被原样打印（`removeInnerClassOuterThis` 找不到存而放弃），可编译但多一个形参；
- Vineflower：`final class EntryIterator extends LocalCache<K, V>.HashIterator<Entry<K, V>> { public Entry<K, V> next() { … } }`——构造器整个省掉。

Procyon 的整类实验没有做成（把 jar 直接喂给 `Decompiler.decompile(path)` 不产生输出，要用 CLI 才能处理 jar），本节只按 §2.2 的源码规则描述它。

### 3.6 javac 忠实度对照

对 `fx6.Elide`（`final`/非 `final`、显式 `super()`/隐式、泛型父类）与 `fx.Nest` 用 javac 8 与 `javac 25 --release 8` 各编译一次：**全部**生成 `this$0`（或 `this$1`）+ `putfield`，没有一例省字段。见 §2.5 的归因更正。

## 4. 失败口径对照

| 形态 | CFR | Vineflower | Procyon | kurisu（现状） |
| --- | --- | --- | --- | --- |
| blank `static final` + `<clinit>` 可反编译 | 上提前缀，其余留块 | 上提"独立"赋值，其余留块 | 全部留块 | 全部留块（`= 0/null` 只在检测不到写入时加） |
| 写入检测不到（嵌套 `try`/`loop`/占位） | 上提失败 → 留块（可能块没了） | 留块 | 留块 | **加 `= 0/null` → 与块内赋值冲突 → 不可编译** |
| `<clinit>` body 不可反编译 | `throw` 桩（不可编译） | 丢块 + 注释（不可编译） | 丢块 | **类级失败** `EmitFailed` |
| 字段真无 `putstatic`（native/反射） | 空声明（不可编译） | 空声明（不可编译） | 空声明（不可编译） | `= 0/null`（可编译，语义按默认值） |
| 匿名类 `super` 头带 marker | 目标构造器在域内 → 吞掉 | 同上（掩码） | 尾部匿名类型形参 → 吞掉 | **类级失败**（marker 名前缀不匹配 + 匿名闸门） |
| 成员类 `super` 首参 = 本类外层 | 存字段 → 隐藏 0 号 | 掩码隐藏 0 号 | 字段类型等价 → 删参数 | 仅当字段名 = `this$<level>` 时成功 |
| 两层以上 + static 中间层 | 正常 | 正常 | 正常 | **类级失败** |
| `o.new Inner(x){}` | 坏代码 | 坏代码 | 坏代码 | 类级失败（合理） |

**读法**：参考实现在"类级失败 vs 坏代码"之间一律选"坏代码"——它们不为可编译性负责。kurisu 的契约相反（**可重编译是硬门**，绝不输出不可编译代码），所以不能照抄它们的降级，只能照抄它们的**判据**。这正是两份既有 ADR 的立场（ADR 0004 的"拒绝"档、ADR 0012 §6 的失败阶梯）。

## 5. 落到 kurisu

### 5.1 静态侧

**R1（必须）把"写入检测"下沉到不受结构化影响的层。** 现状 `collect_static_writes` 走 IR-B（`src/emit/mod.rs:2299`），只认 `Seq`/`Assign`/`If`/`Switch`。改成从 IR-A / 字节码扫 `putstatic`（或至少在 IR-B 里补 `Try`/`Loop`/`Block`/`Labeled`）即可消掉 101 个类的假"未写入"。收益：那 101 个类从"写出但 javac 拒绝"变成可编译；`= 0/null` 兜底退回它真正的语义（字段真的没有任何写入）。

**R2（必须）`<clinit>` 占位不再单独构成类级失败。** 现状会直接 `EmitFailed`（`src/emit/mod.rs:669`），把 15 个类判死，并连坐宿主。可选降级（按 ADR 0004「降级」的既有定义）：

- 输出不带 `static {}`、把该类的 blank `static final` 全部写成声明处默认值（`0`/`null`），记一个新的 degraded 码（例如 `StaticInitDropped`），**不**记类级失败；
- 代价是"类初始化副作用丢失 + 值变成默认值"，必须显式记降级，不能静默。

需要否掉的两个替代方案：`throw` 桩（javac 拒绝静态初始化块不能正常完成，§3.3）、留空声明（javac 拒绝 blank final 未赋值）。**静态上提（R3）不是必需项**：`static {}` 里赋值本来就合法，上提只影响"能不能把块整块省掉"，是整洁度。

**R3（建议不做）不做静态上提。** 理由：CFR 的前缀规则会被自身 hoist 的局部声明打断（§3.1），Vineflower 的独立性判据要处理前向引用限定（`Class.field`）与多赋值，两者都在"上提顺序 = 声明顺序"的假设上加了约束；收益只是更接近源码，而 v0.3 的口径是可编译性。ADR 0012 §4「不做静态前缀上提」的结论在 v0.3 仍然成立。

**R4（口径）接口常量与 `SugarDiverged` 不动。** `promote_interface_static_init`（`src/inits.rs:152`）与"`ConstantValue` + `<clinit>` 同时存在 → 保留赋值"（`src/emit/mod.rs:2213`）已是正确方向，本票不涉及。

### 5.2 构造器头侧

**R5（必须）外层实例字段按"类型 + flags"识别，丢掉 `this$k` 名字判据。** 三处要一起改：

- `src/model/nest_plan.rs:178` 的 `can_restore`：把 `*field.name == format!("this${level}")` 换成"字段 `desc == TypeRef::Class(host)` 且 `final` + `synthetic`"（CFR/Procyon 的判据，§2.2）；
- `src/nest.rs:135` 的 `rewrite_outer_reads`：已经按 `desc == host` 匹配，把 `this${level}` 的名字过滤去掉即可；
- `src/nest.rs:195` 的 `drop_outer_stores`：同样按 `desc` 找字段。

`OuterThis { level }` 的 `level` 语义保持不变（`$` 链下标，`needs_outer` 打印用 `enclosing_class(&class.name, level)`，`src/emit/render.rs:2099` 已经按名字还原），所以这条改动不影响打印。收益：4 个 rt 类 + 我 fixture 里的 `LeafFwd` 全部转正，且 ADR 0012 §7 里"两层以上嵌套的 `this$k` 命名约定还没对齐"这句可以直接销账。

**R6（必须）访问器 marker 判据改成形状，并对 local/anonymous 开放。** 两处：

- `src/nest.rs:595` 的 `accessor_marker`：删掉 `!plan.local_or_anonymous` 这个闸门（它把整族匿名类推给了 `local_class`，而 `local_class` 并不处理 marker）；判据改为"尾部形参类型是 local/anonymous-like，且它的 top-level 与目标的 top-level 相同，且实参是 `null`"——与 Procyon 的"尾部形参类型 `isAnonymous()`"（§2.2）同构，比现在的 `<目标类>$<数字>` 前缀判据（`src/nest.rs:620`）宽，因为 marker 类名按 javac 规则取最外层类（实测：`Pattern$1`、`ProcessBuilder$1`、`Anons$1`、`Nest$1`）。
- 更强但更贵的版本（CFR 口径）：要求"目标构造器是 `ACC_SYNTHETIC` 且非 public，并且它委托 `this(...)` 到少一个尾参的构造器"。这条需要目标 classfile 在**类池**里，属可选加固；v0.3 用形状版即可，因为"尾部 + null + 同 top-level + local/anonymous 名"在 rt/guava 上没有反例。

修完之后匿名类的两条路径都自然成立：

- 内联（tier 0/1）：`anonymous_parts` 拿到 `super_args` 去掉 marker 后的实参，`insert_anonymous` 再对非 static 成员基类丢首参 → `new Base(可见实参){}`，与 §2.3 一致；
- 独立回退（tier 3/4）：类体保留构造器时 `super(realArgs, null)` → 需要 marker 类型可命名的场景**仍然是类级失败**（ADR 0015 §7 把 marker 改写成 `Object` 的那条只覆盖 `new` 调用点，不覆盖 `super`）。建议在回退判定里直接排除"基类构造器是访问器构造器且宿主不可内联"的类，落 `CtorUnrepresentable`，与今天一致，只是**内联路径不再被它拖死**。

**R7（口径）`o.new Inner(...){}` 保持类级拒绝。** §2.7 证明没有可编译形态可抄。

**R8（口径）`Leaf` 转发形态（无 `this$k`）按现有 `forwards_only` 保留。** `src/model/nest_plan.rs:208` 的 `forwards_only` 已经覆盖 guava 形态；改 R5 时注意不要因为"必须找到字段"而回退它。

### 5.3 失败口径建议（形态 → 输出 → 诊断）

| 形态 | 建议输出 | 诊断 | 类级失败 |
| --- | --- | --- | --- |
| blank `static final` 在 `<clinit>` 有写入（任意嵌套） | 字段无初值 + `static {}` 保留赋值 | — | 否 |
| blank `static final` 确实无写入 | 声明处 JVM 默认值 | `Unrepresentable`（现行为） | 否 |
| `<clinit>` body 占位 | 无 `static {}`，blank final 全部默认值 | 新码 `StaticInitDropped`（degraded） | **否（改动点）** |
| 匿名类 `super` 头带 marker、宿主可内联 | `new Base(可见实参){}` | — | 否 |
| 同上、宿主不可内联 | 无输出 | `CtorUnrepresentable` | 是 |
| 成员类 `super` 首参 = 本类外层（含 static 中间层、子类型） | `super(rest)` | — | 否 |
| 首参是别处的实例（`expr.super`）或 `o.new Inner(){}` | 无输出 | `CtorUnrepresentable` / 方法级 `Unrepresentable` | 是 / 否（按 ADR 0012 §7） |

### 5.4 触及的模块与 ADR

| 面 | 文件 | 现状锚点 |
| --- | --- | --- |
| 静态写检测 / 兜底 | `src/emit/mod.rs` | `collect_static_writes`（`:2299`）、`static_init_expr`（`:2199`）、`<clinit>` 占位失败（`:667`） |
| 静态侧语义 | `src/inits.rs` | 只做接口常量提升（`:152`）；ADR 0012 §4 的分工不变 |
| 外层实例判据 | `src/model/nest_plan.rs` | `can_restore`（`:178`）、`forwards_only`（`:208`）、`outer_level`（`:69`） |
| 外层实例改写 / marker | `src/nest.rs` | `rewrite_outer_reads`（`:108`）、`drop_outer_stores`（`:195`）、`drop_super_inner_arg`（`:290`）、`trim_accessor_head`（`:346`）、`accessor_marker`（`:595`）、`marker_matches`（`:620`） |
| 匿名类内联 | `src/local_class.rs` | `insert_anonymous`（`:1302`）、`anonymous_parts`（`:1595`） |
| 打印 | `src/emit/render.rs` | `enclosing_class`（`:2099`）、`OuterThis`（`:2132`）、blank final 的 `static {}` 赋值必须用简单名（`:617`） |
| ADR | `0012` §4（静态侧分工）、§7（构造器头/嵌套类/访问器构造器）、`0015` §7/§8（形态阶梯）、`0021` §5（enum 构造器与常量体的头） | 需回写：§7 的 `this$k` 命名段与"javac 删字段"归因、§4 的 `<clinit>` 失败口径 |

**需要新 ADR 或改 ADR 的两处**（本票不改，只登记）：

1. **静态初始化的失败口径**：ADR 0012 §4 只说了"不做静态前缀上提"，没说"`<clinit>` 占位时类怎么降级"。R2 引入新的 degraded 码与"类仍然写出"的语义，属于输出契约变更，建议在 v0.3 规格里开一节（或写 ADR 0029「静态初始化失败的降级」）。
2. **`this$k` 命名与判据**：ADR 0012 §7 与 GLOSSARY 的「外部实例字段」条目把 `k` 说成"宿主链层级"，与 javac 实际规则（enclosing-type 链、static 断链、冲突加 `$`）不符；同时判据应从名字改为类型。建议在同一处修订里把"`this$k` 只作注记、不作键"写死。

### 5.5 与既有 ADR 的冲突提示

- **ADR 0012 §4**：「不做静态前缀上提」与本文 R3 一致；但该节没有覆盖 `<clinit>` 占位降级，R2 是对它的**补充**而非推翻。
- **ADR 0012 §7**：现行文字"两层以上嵌套仍是类级失败"在 R5 之后不再成立（`Outer$Mid$Leaf extends Outer$Mid$Base` 会变成普通 `super(rest)`）；"javac 删掉 `this$k` 字段"的归因建议改写。
- **ADR 0015 §7/§8**：独立回退类的 marker 处理不变；R6 只影响"内联前是否先摘 marker"，形态阶梯（§8 表）的档位与码不需要改。
- **ADR 0021 §5**：enum 构造器头与常量体 `super(...)` 不走本票的两条新判据（常具体的 `super` 由 `enum_body` 丢弃），`trim_accessor_head` 里的 `is_enclosing` 例外（`src/nest.rs:648`）保持不变。

## 6. 未覆盖与待验证

1. **`this$k` 渠道之外的形态**：ecj / ProGuard 产物、Kotlin 内部类（`Outer$Inner` 但带 `this$0` 的不同命名）未测；只覆盖了 javac 家族与 guava 的无字段样本。
2. **R2 的整树重编译后果**：`<clinit>` 丢掉后，`static final` 的值变成默认值，若被其它类的编译期常量内联（`ConstantValue` 传播）可能与实际运行不一致；这属于语义 diff 面，建议在 T2 的 verdict 侧车观察，不入 v0.3 门。
3. **marker 类作为独立候选**：`ProcessBuilder$1` 这类 `ACC_SYNTHETIC` 的 marker 类在 rt.jar 里存在；本次实测它没有被写进输出树（`rt_out` 无该文件）。整树重编译时 javac 会为内联后的匿名类重新生成同名 marker，是否会在"输出树里也有一个同名类"的情况下撞名，需要在 G2/G3 的整树门上专门验（本次没有构造出该场景）。
4. **CFR 的 `removeInnerClassSyntheticConstructorFriends` 是否要求目标类在域内**：本次只在"宿主齐备/缺席"两个极端观察，没有验证"目标在 `-cp`、宿主在输入"的中间态。
5. **`<clinit>` 占位的具体成因**：15 个类的占位原因各不相同（如 `java/lang/Integer` 的数组字面量前缀在 `-cp` 可解析时反而退化，`ProcessEnvironment` 是独立成因），本文只把它们归为"body 被拒"，没有逐个追到 pass 级根因；若要收窄这 15 个类，需要单开方法级票。
