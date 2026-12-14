# lambda 体内联与两层以上嵌套 `this$k`：CFR / Vineflower / Procyon

> 对应 wayfinder 研究票 [#76](https://github.com/sodekim/kurisu/issues/76)，父 map [#73](https://github.com/sodekim/kurisu/issues/73)。范围只有两件：lambda body 里的局部/匿名类怎么内联（变量空间、捕获、宿主、嵌套 lambda），以及两层以上 `this$k` / `Outer.this` 链怎么命名与折叠；结尾给出这两块在 kurisu v0.3 的形态规则、边界与失败口径建议，落点是 `src/lambda.rs`、`src/local_class.rs`、`src/model/nest_plan.rs`、`src/nest.rs`、`src/emit/render.rs` 与 ADR 0011 / 0012 §7 / 0015 §8 / 0020。
>
> 依据：三份固定快照的源码 + JVMS 8 / JLS 8 + Temurin `javac 1.8.0_504` 的本地实验。没有复制参考实现代码；算法只做自然语言与结构描述，每条事实在句末给出文件路径+行号或 URL。实验只回答“这条源码路径在 0.152 / 1.12.0 / 0.6.0 上是否走通”，不替代源码结论。

## 结论

1. **`lambda$...` 合成方法本身在三个参考实现里都被内联成 `lambda` 表达式，没有谁把它当方法输出。** CFR 在 `LambdaRewriter` 里取 impl 方法的分析结果、替换参数、`hideSynthetic`；Vineflower 把每个 lambda 建模成一个伪 `ClassNode`，渲染时直接取 impl 方法的 root；Procyon 在 `LambdaTransform` 里克隆合成方法的 body 并替换 method group，最后由 `RemoveHiddenMembersTransform` 删除合成方法（[§1](#1-lambda-体内联的共同骨架)）。
2. **变量空间不是共享表，三者各有一套桥接方式。** CFR 把 impl 参数替换成 indy 捕获实参 / 新建的 lambda 参数局部变量，在外层方法空间里重建；Vineflower 让每个 lambda body 保留独立 `VarProcessor`，用 `setInheritedName` 把捕获参数名映射到外层；Procyon 克隆合成方法的 body，只把 SAM 参数标识符改成 closure argument。三者都假设 impl 参数 = `[receiver] + captures + SAM 参数`，捕获数由参数个数差算出，不读名字（[§2](#2-变量空间与捕获)）。
3. **lambda 体里的局部/匿名类没有 lambda 专用的宿主模型。** CFR 按 `new` 使用点在“当前 body”的最低公共 block 放声明（匿名类被内联后可能落进匿名类的方法体）；Vineflower 把声明挂在合成 `lambda$...` 的 `MethodWrapper` 上，随 lambda body 一起打印；Procyon 把 local type 挂在合成 `MethodDeclaration.declaredTypes` 上，而内联只克隆 body，类声明因此丢失（[§3](#3-lambda-体里的局部类与匿名类)）。
4. **实验里唯一“三者中至少两个能产出可编译源码”的 lambda 体局部类形态，是声明和 `new` 都在 lambda body 内、且 `new` 不在嵌套匿名类的方法里。** 这种形态 CFR 与 Vineflower 都能把 `this`/捕获局部折叠干净；Procyon 仍然丢类。只要 `new` 落在同一 lambda 内的匿名类方法里，三家全部不可编译或丢类（[§5.1](#51-lambda-体局部类)）。
5. **`this$k` 的 `k` 不是“宿主链深度”，而是宿主在“实例层链”上的层级：字段永远指向直接宿主，`k` 只统计带外部实例的层级；static 成员层级不推进 `k`。** javac 8 实测：非 static 的 `Outer$Mid$Leaf` 用 `this$1`，`Outer$B$C$D` 用 `this$2`；但 `Outer$StaticMid$Leaf` 用 `this$0`，JDK 的 `TreeMap$AscendingSubMap(static)$AscendingEntrySetView` 和 `Box$Filler(static)$AccessibleBoxFiller` 也都是 `this$0`。三个参考实现完全不看 `this$k` 的名字，而是按构造器首段的 `this.<field> = <param>` 赋值 + 字段类型结构性识别（[§4](#4-两层以上-thisk-与-outerthis)）。
6. **深链折叠的输出是“目标类的 `X.this`”，不是逐级串接。** CFR 用 `rewriteLeftNestedSyntheticOuterRefs` 反复剥掉左值里的外层字段，Vineflower 沿 `child.parent` 链把每个祖先的 synthetic 字段替换成以“字段所属类的外层类”命名的变量；两者对 `Outer$B$C$D` 都输出 `Outer.this` / `B.this` / `C.this`，不会输出 `B.this.Outer.this`。Procyon 的替换依赖当前 AST 的 enclosing 链：整棵 `Outer` 作为 root 时同样正确；把 `Outer$Mid$Leaf` 当独立 root 时会残留 `Mid.this.this$0`（[§4.4](#44-procyon)）。
7. **`super` 头：同一个外层实例（含其子类型）时三家都丢掉隐藏首参、写 `super(rest)`。** `Outer$Mid$Leaf extends Outer$Mid$Base` 且两者同属 `Mid` 时就是普通 `extends Base` + `super(...)`；基类要求的实例是宿主的外层（`T$Sub$SubEntry extends T$EntrySet`）时实测也仍是普通 `super()`。只有“另一个外层实例”才需要 `expr.super(...)`：Vineflower 有 `writeQualifiedSuper`，Procyon 会把 `super` 的 target 设成首参；CFR 的 `super(` 打印器没有这个形态，继续输出会丢掉限定。kurisu 现在的 `CtorUnrepresentable` 与这个边界一致（[§4.5](#45-super-头)）。
8. **三家的降级都不是编译安全的，不能照抄进 kurisu 的重编译门。** CFR 的 `CannotDelambaException` 回退成指向已被隐藏的 `lambda$...` 的方法引用或 `arg -> this.lambda$...(args)`；Vineflower 在 body 失败时打 `$VF` 注释，`setLocalClassDefinition` 找不到 root 时直接丢类；Procyon 找不到 method declaration 时保留 method group，而合成方法随后被删除。对 kurisu，lambda 体宿主应继续走 ADR 0020 §8 的档 4 独立回退；`this$k` 恢复失败应保留字段/参数（可编译的 `SugarDiverged`）；`expr.super` 继续 `CtorUnrepresentable`（[§6](#6-对-kurisu-v03-的落点)）。

## 0. 快照、术语与实验方法

### 0.1 快照

| 项目 | 版本/提交 | 使用的源码 |
| --- | --- | --- |
| CFR | 0.152，tag `0.152` = [`68477be`](https://github.com/leibnitz27/cfr/tree/68477be3ff7171ee17ddd1a26064b9b253f1604f) | [`cfr-0.152-sources.jar`](https://repo1.maven.org/maven2/org/benf/cfr/0.152/cfr-0.152-sources.jar)，SHA-256 `7b6e7e20…651a3` |
| Vineflower | 1.12.0，tag `1.12.0` = [`b827398`](https://github.com/Vineflower/vineflower/tree/b8273988af850e8cfb234ca08d129058502b032f) | [`vineflower-1.12.0-sources.jar`](https://repo1.maven.org/maven2/org/vineflower/vineflower/1.12.0/vineflower-1.12.0-sources.jar)，SHA-256 `9ac4120c…98da9` |
| Procyon | 0.6.0，tag `v0.6.0` = [`05ff703`](https://github.com/mstrobel/procyon/tree/05ff703eafbbbc6afa0484946f5a3f2c83d773bb) | [`procyon-compilertools-0.6.0-sources.jar`](https://repo1.maven.org/maven2/org/bitbucket/mstrobel/procyon-compilertools/0.6.0/procyon-compilertools-0.6.0-sources.jar)，SHA-256 `f02fa994…519c4` |

jar 本体在本地临时目录（`corpus/t3/` 是 v0.2 研究时的本地副本，不进仓库）。Vineflower 1.12.0 用 Temurin 25 启动，输入仍是 javac 8 的 major 52。Procyon 的 `procyon-decompiler-0.6.0.jar` 本地副本只有 554 字节（下载占位页），所以改用 `procyon-compilertools-0.6.0.jar` + `procyon-core-0.6.0.jar` 的公开 API `Decompiler.decompile(internalName, output)` 逐类反编译；这与 CLI 共用同一套 AST/Transform 管线，但没有 CLI 的 jar 级驱动（见 §0.4）。

### 0.2 术语

沿用 `GLOSSARY.md` 的 **lambda 调用点**、**impl 方法**、**捕获值**、**lambda 体**、**宿主方法**、**局部类**、**匿名类**、**独立回退类**、**捕获折叠**。

本文另用两个限定词：

- **实例层（instance level）**：从最外层类（0）沿宿主链向下数，只有带外部实例的层级计数；`static` 成员层级不推进。`this$k` 的 `k` 就是这个实例层。
- **链索引（chain index）**：宿主链数组里从最外层（0）开始的 0-based 下标，包含 static 层级。`OuterThis { level }` 的打印需要的是链索引，不是 `this$k` 的 `k`。

### 0.3 实验方法

`javac -g -source 8 -target 8` 编译下列 fixture，再整 jar/目录交给三个参考实现：

| fixture | 形态 | 用来回答 |
| --- | --- | --- |
| `LH` | lambda 里声明局部类，但 `new` 在同一个 lambda 的匿名类 `run()` 里；另有嵌套 lambda、lambda 里匿名类 | lambda 体局部类的宿主/插入点/捕获，和“使用点在兄弟匿名类”边界 |
| `LH2` | lambda 里声明并直接 `new` 局部类；局部类捕获 lambda 参数、外层局部常量、`this`；嵌套 lambda 里同样 | 干净形态的变量空间与捕获折叠 |
| `LN` | 成员类 `M` 的 lambda 里声明局部类，读 `a`（两层 `this$1.this$0`） | lambda 里的深链 `Outer.this` |
| `Outer` / `Sib` | 两层成员类；`Leaf extends Base`（同宿主） | 两层 `this$1` / `this$0`，兄弟父类 `super` 头 |
| `Deep` | 三层成员类 `B.C.D`；`C.Leaf extends C.Base` | 三层 `this$2`、`Outer.this`/`B.this`/`C.this` |
| `Stat` | `static class Mid { class Leaf { ... } }` | static 宿主：`Leaf.this$0` 而不是 `this$1` |
| `T` | `class Sub { class SubEntry extends EntrySet }`，`EntrySet` 是 `T` 的成员 | 基类宿主是“外层的外层”时的 `super` 头 |
| `Deep2` | 局部类同时捕获 `this$2` 和 `val$q` | 字段声明顺序 / 构造器首参顺序 |
| JDK 样本 | `TreeMap$AscendingSubMap$AscendingEntrySetView`、`Box$Filler$AccessibleBoxFiller` | v0.2 验收 §7.1 的真实 static 宿主样本 |

实验命令（可复现）：

```sh
javac -g -source 8 -target 8 -d classes src/demo/*.java
jar cf classes.jar -C classes .
java -jar cfr-0.152.jar classes.jar --outputdir out/cfr
mise x java@temurin-25 -- java -jar vineflower-1.12.0.jar classes.jar out/vf
# Procyon：见 §0.1 的 API 调用；每个类一次
javac -source 8 -target 8 -d out/recompiled out/<tool>/demo/*.java   # 编译门复现
```

### 0.4 限制

- 这是**定向 fixture**，不是语料统计。它只回答“源码里写的路径在这三个版本上是否走通”，不能给出 T2 成功率。
- 结论固定在 §0.1 的快照；参考实现的启发式会随版本变化（尤其 Vineflower 的 `NestedClassProcessor` 与 Procyon 的 AST transform 顺序）。
- Procyon 的逐类 `Decompiler.decompile` 与 CLI 的 jar 级输出在“嵌套类是否作为独立 root”上可能不同。本文对 Procyon 的结论因此分两种：整棵 `Outer` 作为 root 的嵌套输出，以及单个 `Outer$...` 独立 root 的输出；两者都标注了实测（§4.4、§5.1）。
- 没有覆盖 Java 9+ nestmates、records/sealed、Kotlin/Scala/混淆器产物；这些都在 v0.3 的 out-of-scope 里。
- 没有覆盖 `lambda$...` 的非常规 javac 版本；结论只对 javac 8 的命名/参数顺序成立。

## 1. lambda 体内联的共同骨架

三者识别 lambda 的方式相同：bootstrap 是 `java/lang/invoke/LambdaMetafactory` 的 `metafactory` / `altMetafactory`，取 `samMethodType`（第 0 个静态参数）、`implMethod`（第 1 个）、`instantiatedMethodType`（第 2 个）；嵌套 lambda 是同一机制的另一个调用点，名字可能是 `lambda$null$N`、`lambda$new$N`、`lambda$static$N`，不能从名字反推层级。

| 参考实现 | 识别点 | body 来源 | 合成方法的归宿 |
| --- | --- | --- | --- |
| CFR | `LambdaRewriter.rewriteDynamicExpression`，要求 impl 方法与当前类同类且 `ACC_SYNTHETIC` | `lambdaMethod.getAnalysis()`，随后 linearise | `lambdaMethod.hideSynthetic()` |
| Vineflower | `LambdaProcessor.processClass` 扫每个方法的 `invokedynamic`，按 bootstrap 常量建伪 `ClassNode(Type.LAMBDA)` | 伪节点 `lambdaInformation.content_method_key` 对应的 `MethodWrapper.root` | `NestedClassProcessor.processClass` 把 content method 放进宿主 wrapper 的 hidden members |
| Procyon | `LambdaTransform.visitMethodGroupExpression`，要求 resolved method `isSynthetic()` 且有 `DynamicCallSite` | 预建的 `MethodDeclaration` 的 `body.clone()` | `RemoveHiddenMembersTransform.visitMethodDeclaration` 删除 hidden synthetic |

来源：

- CFR：[`LambdaRewriter.java:293`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/LambdaRewriter.java#L293)（impl handle 的 reference kind 决定 `instance`）、`:309`（参数个数校验）、`:340`（同类 + synthetic 才内联）、`:351`（取 body）、`:398`（隐藏合成方法）、`:444`（失败则 fallback）；[`Method.java:217`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/entities/Method.java#L217)（`hideSynthetic`）。
- Vineflower：[`LambdaProcessor.java:40`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/LambdaProcessor.java#L40)（bootstrap 常量识别）、`:84`（伪节点、`enclosingMethod`）、`:95`（`mapMethodsLambda`）；[`ClassesProcessor.java:642`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassesProcessor.java#L642)（lambda 节点的构造）、`:707`（`getWrapper` 回到宿主类）；[`NestedClassProcessor.java:48`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L48)（隐藏 content method）。
- Procyon：[`LambdaTransform.java:57`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/LambdaTransform.java#L57)（method group + synthetic + call site）、`:76`（`inlineLambda`）、`:248`（替换并递归）；[`RemoveHiddenMembersTransform.java:124`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/RemoveHiddenMembersTransform.java#L124)（删除 hidden synthetic）、[`AstBuilder.java:934`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstBuilder.java#L934)（合成成员的 hidden 判定）。

**单表达式 lambda 的特例**：CFR 在 linearise 后如果只剩 `return expr;`，把 `expr` 直接当 lambda 表达式体（[`LambdaRewriter.java:400`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/LambdaRewriter.java#L400)）；Vineflower 在 `INLINE_SIMPLE_LAMBDAS` 下对单表达式 body 做同样的事（[`ClassWriter.java:299`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java#L299)）；Procyon 在 `body.getStatements().size()==1` 且语句是 `ExpressionStatement`/`ReturnStatement` 时把表达式设为 body（[`LambdaTransform.java:166`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/LambdaTransform.java#L166)）。这只影响文本形态，不改变“合成方法不输出”的事实。

## 2. 变量空间与捕获

### 2.1 参数顺序与捕获数

javac 8 的 impl 方法签名固定是：

```text
[receiver (impl 是实例方法时)] + [捕获值...] + [SAM 参数...]
```

三个参考实现都按这个顺序切分，而不是按名字：

- CFR：`curriedArgs` 是 indy 调用点带进来的实参（实例 impl 时第 0 个是 receiver）；`lambdaFnArgTypes` 是 impl 描述符；内联时跳过 receiver，把剩余 curried args 作为 impl 参数的前缀，再为 SAM 参数新建局部变量（[`LambdaRewriter.java:355`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/LambdaRewriter.java#L355)、`:364`、`:380`）。
- Vineflower：`vars_count = impl.params.length - sam.params.length`；前 `vars_count` 个参数按捕获处理，后面的才是 lambda 参数（[`NestedClassProcessor.java:129`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L129)）。
- Procyon：`parametersToSkip = closureArguments.size()`，前 N 个 `ParameterDeclaration` 不进入 lambda 形参（[`LambdaTransform.java:178`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/LambdaTransform.java#L178)）。

### 2.2 CFR：在外层方法空间里重建

CFR 没有“lambda 作用域”这个对象；它把 impl 方法的结构化 body linearise 后，整体重写进当前 `Method` 的语句空间：

1. 为每个 impl 参数准备替换表达式：curried arg 必须是 `LValueExpression` 或 `NewObjectArray`，否则抛 `CannotDelambaException`（[`LambdaRewriter.java:240`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/LambdaRewriter.java#L240)）；SAM 参数则新建 `LocalVariable`，名字沿用 impl 方法原型里的名字（`:364`）。
2. 参数个数必须一致，否则 fallback（`:380`）。
3. 用 `LambdaInternalRewriter` 把 body 里所有原参数 `LValue` 换成替换表达式（`:382`、`:392`）。
4. `lambdaMethod.hideSynthetic()`（`:398`），单表达式折叠（`:400`）。
5. 把 lambda 方法里的局部类“归属”复制给外层方法（`:429`，`Method.copyLocalClassesFrom` 在 [`Method.java:206`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/entities/Method.java#L206)）；这只是类型命名/归属，**不是**把声明搬到外层——声明仍按 `new` 的使用点放（§3.1）。
6. 用 `LocalDeclarationRemover` 去掉 body 里的局部声明，随后由 `StructuredScope` 重新做作用域分析（`:434`、`:436`）。

因此 CFR 的“变量空间”= 外层方法的变量表 + 为 SAM 参数新造的局部变量；捕获值是**表达式替换**，没有单独的捕获对象。嵌套 lambda 的 body 在自己的 `Method` 上已经走完同一套重写，外层再内联时是普通表达式。

边界：捕获实参不是 `LValue`（例如方法调用结果）时 CFR 不内联，走 fallback；嵌套 lambda 的 arity 不一致同样 fallback（`:440`）。

### 2.3 Vineflower：每个 lambda body 一个独立 `VarProcessor`

Vineflower 把 lambda 当伪类节点，body 是一个独立 `MethodWrapper`，有自己的变量表；它不把两个表合并，而是**把捕获参数重命名成外层方法里的名字**：

- `setLambdaVars` 先收集外层方法已经用过的名字，避免遮蔽（[`NestedClassProcessor.java:146`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L146)）。
- 对 impl body 的每个局部变量，若名字与外层冲突，用 `enclosingCollector.getFreeName` 改名（`:160`）。
- 遍历外层 body 的 `NewExprent`，找到类型等于本 lambda 的 indy：前 `vars_count` 个实参若是 `VarExprent`，把 impl 参数版本映射到该实参的变量版本，`setInheritedName` / `setVarSource` / `setVarLVT`（`:184`、`:196`、`:233`）；不是 `VarExprent` 的捕获只分配一个自由名字，不替换表达式。
- `this` 指针只在 `LAMBDA_TO_ANONYMOUS_CLASS` 模式显式命名为 `Outer.this`（`:140`）；默认 lambda 模式下 body 的 `this` 就是外层类的 `this`，打印时按当前上下文写成 `Outer.this`（实验 §5）。

因此 Vineflower 的变量空间是**两个表 + 名字桥**：body 内部的局部版本、类型、LVT 仍属于 lambda 方法，但名字与外层一致；捕获值以标识符形式出现在 lambda 表达式里。

边界：捕获实参不是 `VarExprent` 时（常量、复杂表达式）不会发生表达式替换，body 里会保留一个没有来源的参数名；javac 8 的 indy 捕获通常都是局部变量或 `this`，所以这条路径在真实 javac 输出上很少触发。

### 2.4 Procyon：克隆 body + 标识符替换

Procyon 的 lambda body 就是合成方法的 `MethodDeclaration.body`：

- `LambdaTransform` 先为所有 `MethodDeclaration` 建 `MEMBER_REFERENCE -> MethodDeclaration` 索引（[`LambdaTransform.java:41`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/LambdaTransform.java#L41)）。
- 命中 synthetic impl 后，`body = declaration.getBody().clone()`（`:83`），把 SAM 形参按位置与 `closureArguments` 配对；只有 closure arg 是 `IdentifierExpression` 时才把参数名替换成它的标识符（`:98`、`:109`、`:127`）。
- 克隆体设为 `LambdaExpression` 的 body；单表达式折叠（`:166`）；原 body `remove()`（`:164`）；method group 替换成 lambda（`:248`），并递归处理 body 里的嵌套 lambda（`:249`）。

因此 Procyon 的变量空间是**一份克隆的表达式树**；SAM 参数名被改成外层标识符，捕获的 `this`/字段访问保持原样（因为它们本来就在同一个类的词法上下文里）。没有变量表合并，也没有捕获对象。

边界：closure arg 不是简单标识符时（cast、字段、方法调用），参数名不会被替换，lambda body 里会留下未声明的名字；这比前两家更脆。

### 2.5 对照表

| | 变量空间 | `this` | 捕获值 | 嵌套 lambda |
| --- | --- | --- | --- | --- |
| CFR | 外层方法空间 + 新 SAM 局部变量 | receiver 由 curried arg 第 0 项替换 | 表达式替换；只接受 `LValue`/new-array | 内层 body 已在独立 `Method` 上重写，外层再内联 |
| Vineflower | 独立 lambda 变量表 + 名字桥 | 默认是外层 `this`；匿名模式命名 `Outer.this` | 参数名继承；只接受 `VarExprent` | `LambdaProcessor` 按 `enclosingMethod` 建父子节点 |
| Procyon | 克隆的表达式树 | 原样（同一类词法上下文） | 只改 `IdentifierExpression` 形参 | `lambda.acceptVisitor(this)` 递归 |

## 3. lambda 体里的局部类与匿名类

### 3.1 CFR：按使用点放，声明跟着 `new` 走

CFR 不读局部类的 `EnclosingMethod` 来决定插入点；它把局部类建模成一个 sentinel 局部变量，在**第一个使用它的块作用域**里定义（[`LocalClassScopeDiscoverImpl.java:107`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/parse/utils/scope/LocalClassScopeDiscoverImpl.java#L107)、`Op04StructuredStatement.discoverLocalClassScopes` 在 [`Op04StructuredStatement.java:844`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op04StructuredStatement.java#L844)）。

- `LH2`（`new Direct()` 直接在 lambda body 里）：`class Direct` 被放在 lambda body 的 block 开头，捕获 `q`、`5`、`LH2.this.field` 全部折叠，构造器无参，调用 `new Direct()`；输出可编译。
- `LH`（`new InLambda()` 在 lambda 里的匿名类 `run()` 里）：CFR 先把匿名类内联成 `new Runnable(){...}`，`new InLambda` 落到匿名类的 `run` 方法体里，于是 `class InLambda` 被放在 `run()` 的内部。捕获折叠这时按 `classFile.getMethodUsages()` 的“单个匿名类使用点”路径处理，而调用点在另一个 classfile（`LH$1.run`），结果构造器参数被隐藏、字段赋值/调用点实参没有同步：

  ```java
  class InLambda {
      final /* synthetic */ int val$q;
      InLambda() { this.val$q = n; }        // n 未声明
      int v() { return this.val$q + LH.this.field; }
  }
  ...
  new InLambda(LH.this, q).v();             // 与无参构造器不匹配
  ```

  不可编译（`javac` 报 `cannot find symbol: n` 与构造器参数不匹配）。CFR 的捕获折叠以当前 classfile 的用法表为准（局部类 `getMethodUsages()`、匿名类 `getAnonymousUsages()`；[`Op04StructuredStatement.java:915`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op04StructuredStatement.java#L915)、[`:1014`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op04StructuredStatement.java#L1014)）；调用点在另一个 classfile 时，配对不完整，就得到上面的半折叠形态。

- `LN`（lambda 在成员类 `M` 里，局部类读 `a`）：`class L` 在 lambda body 里，`this$1.this$0` 折叠成 `LN.this.a`；输出可编译。说明 CFR 的深链折叠在 lambda body 里也能工作，失败点是“使用点在另一个 classfile”，不是 lambda 本身。

### 3.2 Vineflower：声明挂在合成方法上，随 lambda body 打印

Vineflower 用 `EnclosingMethod` 找到局部类的宿主方法；宿主是 `lambda$...` 时，`MethodWrapper` 属于外层类，但它的 root 就是 lambda body 的语句树。`setLocalClassDefinition` 在这个 root 里找“第一个引用该类型的语句”，把 `classDef` 伪变量插在它前面；`getDefStatement` 返回 null（完全找不到语句）时退回 root 的第一块，找到 block 但没有可命中的引用表达式时追加到该 block 的末尾（[`NestedClassProcessor.java:961`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L961)、`:974`、`:993`）。

- `LH2`：`class Direct` 在 lambda body 里、`new Direct()` 之前；捕获 `this$0` 与 `val$q` 都被 `insertLocalVars` 折掉（`this$0` 命名成 `LH2.this`，`val$q` 命名成外层 `q`），输出可编译。
- `LH`：`class InLambda` 的宿主是 `lambda$lambdaAnon$0`，但唯一引用它的 `new InLambda()` 在匿名类 `LH$1.run` 的方法体里。`getDefStatement`/`searchForClass` 只看当前语句树，不进匿名类方法的 `NewExprent` 子节点；找到的 block 里没有可命中的引用表达式，`addIndex` 走到末尾，`class InLambda` 被追加到 lambda block 的最后，排在 `anon.run()` 之后（`setLocalClassDefinition` 只在 `getDefStatement` 完全找不到语句时退回 root 的第一块，见 `:975`）：

  ```java
  Runnable anon = new Runnable() {
      public void run() { System.out.println(new InLambda(q).v()); }
  };
  anon.run();

  class InLambda {
      InLambda(int var2) { this.val$q = var2; }
      int v() { return this.val$q + LH.this.field; }
  }
  ```

  `InLambda` 在 lambda block 里的声明晚于匿名类表达式，匿名类方法看不到它；同时 `val$q` 字段声明被当作 synthetic 隐藏，`this.val$q` 引用没有声明。输出不可编译。这与 v0.2 研究 [#44](https://github.com/sodekim/kurisu/issues/44) 的 §3.8 结论一致，只是现在能定位到 `setLocalClassDefinition` 的搜索范围。

- `LN`：局部类在 lambda body 里且直接 `new`，`this$1.this$0` 折叠成 `LN.this.a`，输出可编译。

### 3.3 Procyon：local type 挂在方法声明上，克隆 body 时丢失

Procyon 的 `AstBuilder.createMethod` 把 `method.getDeclaredTypes()` 里的非匿名 local type 挂到 `MethodDeclaration.declaredTypes`，而不是 body（[`AstBuilder.java:754`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstBuilder.java#L754)）；`LambdaTransform` 只 `declaration.getBody().clone()`（[`LambdaTransform.java:83`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/LambdaTransform.java#L83)），不复制 `declaredTypes`。合成方法随后被 `RemoveHiddenMembersTransform` 删除（[`RemoveHiddenMembersTransform.java:124`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/RemoveHiddenMembersTransform.java#L124)），local type 声明随之消失。

- `LH2`：`LH2.java` 里只剩 `new Direct()`，`class Direct` 不见了；单独输出的 `LH2$1Direct.java` 是顶层 `class Direct`，`LH2.this` 非法。不可编译。
- `LH`：同 `LH2`，`class InLambda` 丢失，`new InLambda()` 无定义；另外匿名类的 `val$q` 被并进匿名类（[#44](https://github.com/sodekim/kurisu/issues/44) §3.8 已记录）。
- `LN`：同 `LH2`，局部类丢失。

`DeclareLocalClassesTransform` 只处理 `method.getDeclaredTypes()`（[`DeclareLocalClassesTransform.java:60`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/DeclareLocalClassesTransform.java#L60)），所以即使 body 里还留着类型引用，也不会有声明可插。

### 3.4 三种放置策略的对照

| | 宿主方法怎么选 | 声明放哪 | 捕获折叠 | lambda body 局部类结果 |
| --- | --- | --- | --- | --- |
| CFR | 不读 `EnclosingMethod`，按 `new` 使用点 | 使用点所在 body 的最低公共 block | 构造器首段赋值 + 调用点实参；匿名类需单个使用点 | 直接 `new` 可编译；兄弟匿名类里 `new` 不可编译 |
| Vineflower | `EnclosingMethod` → 合成方法 wrapper | 合成方法 root 里第一个引用该类型之前；找不到命中表达式就追加到块末尾 | `getMaskLocalVars` + 调用点 Var 映射；跨构造器/调用点取交集 | 直接 `new` 可编译；兄弟匿名类里 `new` 声明越界 |
| Procyon | `EnclosingMethod` → 合成方法 `MethodDeclaration.declaredTypes` | `DeclareLocalClassesTransform` 在 body 里找最晚 block | `RewriteInnerClassConstructorCalls` / `IntroduceOuterClassReferences` | 类声明丢失 |

## 4. 两层以上 `this$k` 与 `Outer.this`

### 4.1 javac 8 的字段事实

先给结论：**字段永远指向直接宿主；字段名里的 `k` 是直接宿主的“实例层”（从最外层 0 开始，static 成员层级不推进）**。不是“嵌套深度”，也不是“与深度无关的 `this$0`”。

`javac -g -source 8 -target 8` 实测：

| 源码结构 | 直接宿主 | 叶子类的字段 | 构造器首参 |
| --- | --- | --- | --- |
| `Outer { class Mid { class Leaf } }`（均非 static） | `Mid` | `this$1:Mid` | `(Mid)` |
| `Outer { class B { class C { class D } } }` | `C` | `this$2:C` | `(C)` |
| `Outer { static class Mid { class Leaf } }` | `Mid`（static） | `this$0:Mid` | `(Mid)` |
| `TreeMap { static class AscendingSubMap { class AscendingEntrySetView } }` | `AscendingSubMap`（static） | `this$0:AscendingSubMap` | `(AscendingSubMap)` |
| `Box { static class Filler { class AccessibleBoxFiller } }` | `Filler`（static） | `this$0:Filler` | `(Filler)` |
| `Deep2 { class B { class C { m(int q) { class D } } } }` | `C` | `val$q:I` + `this$2:C`（字段声明顺序） | `(C,int)`（首参是 `C`，然后 `q`） |

两个容易看错的点：

1. **字段声明顺序 ≠ 构造器参数顺序。** `Deep2$B$C$1D` 的类体字段是 `val$q` 在前、`this$2` 在后；构造器描述符是 `(Deep2$B$C,int)`，外部实例永远第一。捕获折叠必须按构造器参数下标建映射，不能按字段顺序。
2. **`this$k` 的字段声明在该字段所属的类自己身上，`k` 由字段目标的实例层决定。** `D` 自己声明 `this$2`（不是从 `C` 继承）；`Leaf` 自己声明 `this$0`（static 宿主）。读取 `this.this$k` 时 Fieldref owner 就是声明类；读祖先字段（`this$2.this$1`）时 owner 是祖先类。按“字段名+字段类型”识别时，先看接收者是不是 `this` 链上的对应实例，再看声明类的这条字段。

`this$k` 的命名规则可以写成：

```text
k(host) = (host 链上从最外层到 host（含）之间的非 static 层级数) - 1
```

- `Mid`（非 static，链 `[Outer,Mid]`）：非 static 层数 2，`k=1`。
- `C`（链 `[Outer,B,C]`）：3 − 1 = 2。
- `Mid`（static，链 `[Outer,Mid]`）：只有 `Outer` 是非 static，1 − 1 = 0。
- 顶层类自身不作为字段目标，不参与。

> **与现有文档的冲突（只记录，不在本票改）**：`GLOSSARY.md` 的“外部实例字段”写“`this$0` 指向**直接**宿主，与嵌套深度无关”；“指向直接宿主”正确，但“`this$0`”作为固定名不成立——非 static 的深链是 `this$1`/`this$2`。ADR 0012 §7 也用“`this$0` 是直接宿主，与深度无关”解释“两层以上还没对齐”，这个前提需要修正；真正没对齐的是 **static 中间层**，不是所有两层以上嵌套。详见 §6.4。

### 4.2 CFR

CFR 的识别完全是结构性的：

- `InnerClassConstructorRewriter` 在 `<init>` 的 linearised 语句里找第一条 `this.<field> = <param>`，要求字段 `ACC_SYNTHETIC + ACC_FINAL`；它只看“首段赋值”，不看字段名（[`InnerClassConstructorRewriter.java:33`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/InnerClassConstructorRewriter.java#L33)）。
- 成员类还原：`removeInnerClassOuterThis` 要求所有非 delegating 构造器都赋值到同一个字段，否则不还原；成功后 `prototype.hide(0)`、把字段标记为 synthetic outer ref、把字段名覆盖成**字段类型的 raw short name + `.this`**；方法作用域的外部类型（匿名类）则覆盖成 `this`（[`CodeAnalyserWholeClass.java:248`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/CodeAnalyserWholeClass.java#L248)、`:311`、`:335`、`:338`、`:343`）。
- 读取点：`FieldVariable.dumpInner` 在“outer ref 且 receiver 是 this”时省掉 receiver，直接打印字段名（即 `Mid.this` / `Outer.this`）；`rewriteLeftNestedSyntheticOuterRefs` 反复把左值里的 outer ref 替换成它的 receiver，于是 `this.this$1.this$0` 塌成 `this`，最终只打印最外层字段名 `Outer.this`（[`FieldVariable.java:127`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/parse/lvalue/FieldVariable.java#L127)、`:156`）。
- 匿名/局部类：`removeAnonymousSyntheticConstructorOuterArgs` 只在匿名类只有一个 `getAnonymousUsages()` 使用点时折叠；`removeMethodScopedSyntheticConstructorOuterArgs` 按所有 `getMethodUsages()` 使用点聚合，捕获值只有一个来源才 hide（[`Op04StructuredStatement.java:1014`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op04StructuredStatement.java#L1014)、`:915`、`:1026`）。**同一个 classfile 内**多个使用点/多个构造器不一致时保留字段/参数，输出仍可编译（只是“字节码味”）；使用点在另一个 classfile 时正是 §3.1 的失败形态。

CFR 不按 `this$k` 的名字判断层级，所以 static 宿主、任意深度都不是问题；它的问题是跨 classfile 的使用点（§3.1）。

### 4.3 Vineflower

Vineflower 同样不看字段名：

- `getMaskLocalVars` 对每个嵌套类的每个构造器，按“首段 `this.<synthetic field> = <param>`”建“字段 ← 参数”掩码（[`NestedClassProcessor.java:738`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L738)、`:782`）。`possiblySyntheticField` 的兜底是“名字含 `$` + final + private”，不是 `this$k` 正则（`:868`）。
- `computeLocalVarsAndDefinitions` 把每个 `new` 调用点的实参映射回掩码，跨调用点/构造器用 `mergeListSignatures` 取交集；不一致的槽位置 `null`，字段/参数保留（[`:327`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L327)、`:426`、`:872`）。
- `insertLocalVars` 把 `FieldExprent` 读替换成 `VarExprent`：对 MEMBER 子类，变量名是 `parent.simpleName + ".this"`（`parent` 是字段所属类的外层）；对 LOCAL/ANONYMOUS 子类，先用外层方法里对应实参的名字，若参数是 `this` 同样命名成 `Outer.this`（[`:544`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L544)、`:552`、`:586`、`:596`、`:607`）。
- 祖先链：`for (ClassNode classNode = child; classNode != null; classNode = classNode.parent)` 把每一级祖先的 `mapFieldsToVars` 都加入映射，所以 `this$2.this$1.this$0` 的每一段都能替换成对应类的 `X.this`（`:576`）。
- 字段隐藏：`child.getWrapper().getHiddenMembers().add(fieldKey)`（`:615`）；输出时不再打印 `this$k` 字段。

因此 Vineflower 对 `Deep` 输出 `Deep.this.a + B.this.b + C.this.c`，对 `Stat` 输出 `Mid.this.mid`，都不依赖 `k` 的名字。

### 4.4 Procyon

Procyon 的 `IntroduceOuterClassReferencesTransform` 在当前 AST 的 enclosing 链上替换：

- `visitMemberReferenceExpression` 对每个 `MemberReferenceExpression` 调用 `tryIntroduceOuterClassReference`；当字段是 synthetic、receiver 是 `this`、当前类是 inner class 时，把 `this.this$k` 换成 `new ThisReferenceExpression(outerType)`，`outerType` 取**字段类型**的简单名（[`IntroduceOuterClassReferencesTransform.java:110`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/IntroduceOuterClassReferencesTransform.java#L110)、`:150`、`:176`）。
- 递归只处理“member reference 的 parent 也是 member reference”的直接嵌套（`:144`）；它没有沿 `parent` 类链去解析祖先的 `this$k`。
- 所以：整棵 `Outer` 作为 root 时，AST 里 `Mid`/`Leaf` 是嵌套类型，`Outer.this`/`Mid.this` 能正确解析（实验 `Outer.java`）；把 `Outer$Mid$Leaf` 当独立 root 时，当前类型的 enclosing 链只有 `Mid`，`Mid.this` 之后的 `this$0` 属于 `Mid`，没有对应的 AST 节点，输出 `Mid.this.this$0.field`（实验）。
- `RewriteInnerClassConstructorCalls` 负责 `new`/`super` 的隐藏首参：`new` 时若 `createdType` 是 inner 且首参类型被 `isEnclosedBy(createdType, argumentType)` 覆盖，删掉首参（receiver 是 `this`）或删首参并 `setTarget`（限定 `new`）；`super` 同理，非 `this` 时把 target 设成首参（[`RewriteInnerClassConstructorCalls.java:40`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/RewriteInnerClassConstructorCalls.java#L40)、`:89`、`:110`）。

结论：Procyon 的深链折叠是“当前 root 的 AST 能覆盖整条 enclosing 链”时成立；它不做跨 root 的字段链解析。kurisu 的输出单元本来就把整条宿主链放在一个 `Unit` 里，所以这一点反而比 Procyon 的逐类输出更有优势。

### 4.5 `super` 头

对一个**非 static 成员类**父类，构造器的第一个描述符参数是父类要求的外部实例；源码层是否出现取决于它是谁的实例：

| 形态 | 源码 | 参考实现 | kurisu 现状 |
| --- | --- | --- | --- |
| 父类与子类同属一个外层（`Outer$Mid$Leaf extends Outer$Mid$Base`） | `class Leaf extends Base { Leaf() { super(); } }` | CFR/VF 删除隐藏首参后 `super()`；Procyon `setTarget` 后同样 | 已支持：`drop_super_inner_arg` 首参是 `OuterThis` 且等于/是父类要求外层类的子类型时删掉 |
| 父类要求的是宿主的**外层**（`T$Sub$SubEntry extends T$EntrySet`） | `class SubEntry extends EntrySet { SubEntry() { super(); } }` | 三家都写普通 `extends EntrySet` + `super()`；实测 javac 8 接受 | 已支持：首参 `OuterThis{0}` 指向 `T`，`member_outer(EntrySet)=T`，相等删除 |
| 另一个外层实例（真正的 `expr.super(...)`） | `a.super();` | Vineflower `writeQualifiedSuper`；Procyon 把 `super` 的 target 设为 `a`；CFR 的 `SuperFunctionInvokation` 只打印 `super(`，没有限定形 | 仍 `CtorUnrepresentable`（ADR 0012 §7 的已知边界，v0.3 可继续保留） |
| 父类 `static` / 顶层 | `class Leaf extends Top` | `super(rest)` | 普通路径 |

CFR 的 `SuperFunctionInvokation.dumpInner` 对构造器只输出 `super(`，并跳过 hidden args（[`SuperFunctionInvokation.java:74`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/parse/expression/SuperFunctionInvokation.java#L74)）；Vineflower 在 `InvocationExprent.toJava` 里用 `TextUtil.writeQualifiedSuper` 打印 `Outer.this.super`（[`InvocationExprent.java:696`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/exps/InvocationExprent.java#L696)、[`TextUtil.java:22`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/util/TextUtil.java#L22)）；Procyon 在 `visitSuperReferenceExpression` 里删首参并 `setTarget`（[`RewriteInnerClassConstructorCalls.java:89`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/RewriteInnerClassConstructorCalls.java#L89)）。

### 4.6 深链实验输出

`Deep`（`Deep$B$C$D` 读 `a+b+c`，`C$Leaf extends C$Base`）：

- CFR：`Deep.this.a + B.this.b + C.this.c`；`class Leaf extends Base`、`Leaf() { }`；整文件编译通过。
- Vineflower：同一表达式；`class Leaf extends Deep.B.C.Base`（合法的全限定形式）；编译通过。
- kurisu（v0.2）：`Deep.this.a + demo.Deep.B.this.b + demo.Deep.B.C.this.c`；编译通过。

`Stat`（static 宿主）：

- CFR/VF：`Mid.this.mid`，编译通过。
- kurisu：`warn[SugarDiverged] ... keeps its this$k field`，输出保留 `this$0` 字段/参数，`this.this$0.mid`；编译通过但没还原。

JDK 样本：

- `TreeMap$AscendingSubMap$AscendingEntrySetView`：`javap` 显示 `this$0:AscendingSubMap`；kurisu 当前报 `CtorUnrepresentable`（“extends a non-static member class”）。
- `Box$Filler$AccessibleBoxFiller`：`this$0:Filler`；同样 `CtorUnrepresentable`。

这两个样本与 `Stat` 是同一根因：`NestPlan` 按链下标（`chain.len()-2`）算 `this$k`，static 层级占了下标。

## 5. 实验矩阵与降级边界

### 5.1 lambda 体局部类

| fixture | CFR 0.152 | Vineflower 1.12.0 | Procyon 0.6.0 | kurisu v0.2 |
| --- | --- | --- | --- | --- |
| `LH2`：声明 + `new` 都在 lambda body | 正确：`class Direct` 在 lambda 内，捕获全折，编译通过 | 正确：同左，`this$0`/`val$q` 折掉，编译通过 | 类声明丢失（`LH2.java` 只剩 `new Direct()`；独立文件 `LH2$1Direct.java` 的 `LH2.this` 非法） | 独立回退 `LH2$1Direct.java`，`LocalClassInLambda`，编译通过 |
| `LH`：`new` 在同一 lambda 的匿名类 `run()` | 不可编译：构造器无参、`this.val$q = n`、调用点传两参 | 不可编译：类声明在 `anon.run()` 之后；`val$q` 字段被隐藏 | 类声明丢失，`new InLambda()` 无定义 | 独立回退 `LH$1InLambda.java`/`LH$1.java`，编译通过 |
| `LN`：lambda 在成员类 `M` 里，局部类读 `a` | 正确：`LN.this.a`，编译通过 | 正确：`LN.this.a`，编译通过 | 类声明丢失 | 独立回退 `LN$M$1L.java`，构造点传 `this`（`M`），编译通过 |
| `LH2` 的嵌套 lambda | 正确 | 正确 | 类声明丢失 | 独立回退，编译通过 |

“编译通过”指把该工具输出中的 `LH*.java`（或 `LN*.java`）单独交给 `javac -source 8 -target 8`。`LH` 的 CFR/VF 输出各有一个明确的编译错误（`n` 未声明/构造器参数不匹配；`InLambda` 不在作用域 + `val$q` 未声明），不是我们的判断口径差异。

### 5.2 深链 / static 宿主

| fixture | CFR | Vineflower | Procyon（整 root） | kurisu v0.2 |
| --- | --- | --- | --- | --- |
| `Outer$Mid$Leaf`（非 static 两层） | `Outer.this.field + Mid.this.mfield` | 同左 | 同左 | 已还原，编译通过 |
| `Deep$B$C$D`（非 static 三层） | `Deep/B/C.this` | 同左 | 同左 | 已还原，编译通过 |
| `Sib$Mid$Leaf extends Sib$Mid$Base` | `extends Base` + `super()` | `extends Sib.Mid.Base` + `super()` | 同左 | 已支持，编译通过 |
| `Stat$Mid$Leaf`（static 宿主） | `Mid.this.mid` | 同左 | 同左 | `SugarDiverged`，保留字段/参数，编译通过 |
| `T$Sub$SubEntry extends T$EntrySet`（父类宿主是外层） | `extends EntrySet` + `super()` | `extends T.EntrySet` + `super()` | 同左 | 已支持，编译通过 |
| JDK `AscendingEntrySetView` / `AccessibleBoxFiller` | 正确（按结构折叠） | 正确 | 正确（整 `TreeMap`/`Box` root） | `CtorUnrepresentable` |

### 5.3 失败与降级对照

| 触发 | CFR | Vineflower | Procyon | 可否编译 |
| --- | --- | --- | --- | --- |
| impl 方法找不到 / 不同类 / 非 synthetic | 走 `LambdaExpressionFallback`；输出 `Type::method` 或 `arg -> this.lambda$...(captures,arg)`（[`LambdaExpressionFallback.java:132`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/parse/expression/LambdaExpressionFallback.java#L132)） | bootstrap 仍建 lambda 伪节点；content method 的 wrapper 缺失时 `classLambdaToJava` 直接返回，lambda 体为空/不完整（`ClassWriter.java:177`） | 保持 method group，随后合成方法被删（`LambdaTransform.java:76`、`RemoveHiddenMembersTransform.java:124`） | 否（CFR 会输出指向隐藏方法的引用） |
| lambda body 分析失败 | `CannotDelambaException` → fallback（[`LambdaRewriter.java:440`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/LambdaRewriter.java#L440)） | `methodWrapper.decompileError` → lambda 里打 `$VF` 注释/`throw`（[`ClassWriter.java:325`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java#L325)） | `declaration == null` 时 `inlineLambda` 直接返回，method group 留在原处 | 否 |
| 局部类在 lambda body，`new` 在兄弟匿名类 | 构造器/调用点不一致（§3.1） | 声明越界 + 捕获只折第一个（§3.2） | 类丢失（§3.3） | 否 |
| 局部类在 lambda body，直接 `new`，捕获是 lambda 参数 | 正确 | 正确 | 类丢失 | CFR/VF 是，Procyon 否 |
| 局部类在 lambda body，捕获实参不是 `LValue`（CFR）/不是 `VarExprent`（VF）/不是 `IdentifierExpression`（Procyon） | fallback | 参数名无来源 | 参数名无来源 | 否 |
| 未引用局部类 | 丢弃 | 保留，位置取决于语句树（#44 §3.1 观察到末尾） | 放方法开头 | CFR 丢类，其余不一定 |
| 宿主方法不可结构化 | 结构化成错误代码，类可能保留 | `$VF` 注释，可能丢类 | 结构化成错误代码 | 视情况，均非“编译安全” |

结论：参考实现的降级目标是**可读性/不崩溃**，不是“输出必须过 javac”。kurisu 的重编译门不能沿用这些回退；只能沿用它们的**识别与折叠规则**，失败时落到自己的独立回退/占位。

## 6. 对 kurisu v0.3 的落点

### 6.1 lambda：v0.3 继续独立回退，不内联

**建议：v0.3 不实现 lambda body 内联。** 保持 ADR 0020 §1/§4 的档 4：所有 `EnclosingMethod` 指向 lambda body 的局部/匿名类，用原二进制名写成同包顶层类，记 `LocalClassInLambda`（warn），类级成功、退出 0；不折叠捕获，保留 `this$k`/`val$x` 字段与构造参数，`this$k` 读写成 `this.this$k`；宿主 `.java` 里的 lambda 表达式与独立 `.java` 同时写出。

理由（全部来自上面的实验）：

- CFR/VF 唯一能编译的 lambda 体局部类形态（声明 + `new` 都在 lambda body）**不需要内联也能编译**：独立回退保留构造参数/字段，语义与字节码一致；内联只改变输出形态，不增加“写出类”的数量。v0.3 没有“folded 比例”的新线，内联的收益是 0。
- 一旦 `new` 在兄弟匿名类里（`LH` 形态），三家参考实现全部不可编译或丢类；kurisu 的独立回退是唯一实测可编译的输出。这个形态在真实语料里并不罕见（lambda 里的匿名 `Runnable`/`Comparator`）。
- Procyon 连“干净形态”都丢类，说明 lambda 体局部类的宿主模型不是“把 body 内联”就自然得到的；CFR/VF 也各自依赖不同的“同一个 classfile 的调用点”假设。

**如果 #85 仍决定内联**，下面是参考实现验证过的契约（与 ADR 0020 §5 一致，但补上实验发现的硬约束）：

1. **身份**：现有 `UnitPlan.lambda_hosts: BTreeSet<ImplMethod>` 只能回答“这个方法是不是某个 lambda 的 impl”，不能回答“它对应哪个 `LambdaBody`”。`ExprKind::Lambda` 没有 impl 身份（`src/ir/body.rs:251`），`LambdaBody` 也没有 `HostMethod`（`src/ir/value.rs:174`）。内联前必须在 `lambda` stage 把 `ImplMethod` 记到 `LambdaBody`（或 `ExprKind::Lambda`），由 `local_class` 建 `ImplMethod -> &Body` 映射；不能只靠 `lambda$` 前缀。
2. **变量空间**：宿主 body 是 `LambdaBody.body`，它的 `VarTable`/`TypeTable` 是局部类的变量空间；lambda 参数是 `LambdaBody.params` 里的 `is_param` 局部；捕获值是 `ExprKind::Lambda.captures` 的表达式，渲染时由活动的 `CaptureMap` 解析，不做急切替换。
3. **`this$k`**：源表达式必须从宿主 body 的 captured-`this` 局部出发，按宿主链层级取；不能硬写 `Outer.this`。lambda 可能包在匿名类/成员类里，`Outer.this` 会指错层（ADR 0020 §5 的实测）。
4. **插入点**：局部类声明放在 `LambdaBody.body` 里、支配所有使用点的**最低公共 block**；如果某个使用点在“会被内联进同一 lambda body 的匿名类方法”里，声明必须放在 lambda body 的 block 层，不能放进匿名类的方法体。CFR/VF 在 `LH` 上失败正是这条的反例。
5. **整组**：同一个 lambda body 里的局部/匿名类必须整组内联或整组独立；任何独立兄弟（或独立类的方法引用）都会让候选类在词法作用域外不可见，必须一起提升（ADR 0020 §5）。
6. **失败**：任何一条不成立就回独立回退，仍记 `LocalClassInLambda`；不新增“内联失败”码。捕获来源不一致时，独立形态保留字段/参数即可，不触发 `CaptureDiverged`（v0.2 的 lambda 路径本来就不折叠）。
7. **命名兜底**：`lambda$...` 前缀只作映射未命中时的兜底，不作主判据；嵌套 lambda 各自有 `ImplMethod`，不要从 `lambda$null$N` 解码层级。

### 6.2 `this$k` / `Outer.this`：形态规则

**事实规则**（§4.1）：

- 字段永远指向直接宿主；`k` = 直接宿主的实例层，static 成员层级不推进。
- 字段声明在该字段所属的类自己身上；读取 `this.this$k` 时 Fieldref owner 就是声明类，读祖先字段时 owner 是祖先类。识别时看“当前类自己的 `final + synthetic` 字段 + 接收者是不是 `this` 链上的对应实例”，不看字段名的 `k` 是否等于链下标。
- 构造器首参永远是直接宿主实例，之后才是捕获局部；字段声明顺序可能把 `val$x` 放在 `this$k` 前面，不能按字段顺序推参数顺序。
- `Outer.this` / `B.this` / `C.this` 按**目标类**打印；深链塌缩成目标类，不逐级串接。

**建议的代码形状**（研究结论，不是实现票）：

1. 在 `NestPlan` 里增加两个互相独立的量：
   - `outer_index()`：直接宿主在 `chain` 里的**链索引**（现有 `outer_level()` 的语义），给 `OuterThis { level }` 和 `enclosing_class()` 用；
   - `outer_field_level()`：直接宿主的**实例层** `k`，给 `this$k` 字段名用。
2. `instance_level(index)` = `chain[0..=index]` 里 `!level.is_static()` 的个数减 1（顶层类算非 static；`NestLevel.flags` 来自 `InnerClasses`，static 成员会带 `ACC_STATIC`，见 `src/model/nest_plan.rs:143`）。
   - `Outer$Mid$Leaf`：`outer_index=1`，`outer_field_level=1`（`this$1`）；
   - `Outer$B$C$D`：`outer_index=2`，`outer_field_level=2`（`this$2`）；
   - `Stat$Mid$Leaf`：`outer_index=1`，`outer_field_level=0`（`this$0`）；
   - `TreeMap$AscendingSubMap$AscendingEntrySetView`：`outer_index=1`，`outer_field_level=0`。
3. `can_restore` 的字段条件改成 `field.name == format!("this${outer_field_level}")`，类型仍是 `chain[outer_index]`；不要再写 `chain.len()-2` 当字段名。
4. `nest::rewrite_outer_reads` 的字段名检查改成 `this$<instance_level(target_index)>`，赋给 `OuterThis` 的 `level` 仍是 `target_index`；`drop_outer_stores` 用 `outer_field_level`；`drop_delegated_external_arg`/`drop_super_inner_arg` 继续用 `OuterThis` 的链索引。
5. `emit/render.rs` 的 `enclosing_class(current, level)` 继续按 `$` 段下标解析（`src/emit/render.rs:2099`），不要改成实例层；`OuterThis.level` 的文档注释也要改成“链索引”，不要再写“`this$k` 的 k”。

### 6.3 `super` 与降级口径

- **同宿主/宿主外层**：沿用 ADR 0012 §7 的 `CtorHead` 首参判定——首参是 `OuterThis` 且等于父类要求的类，或是其子类型（`hierarchy.is_subtype == Yes`），删首参、写 `super(rest)`；`Sib`/`Deep`/`T` 三个实验都通过。
- **外来实例**：继续类级 `CtorUnrepresentable`。参考实现里只有 Vineflower/Procyon 能表达 `expr.super(...)`，CFR 不能；v0.3 若不做 `expr.super`，保持现状即可（这也是 ADR 0012 §7 的既有边界）。
- **恢复失败**：`this$k` 字段缺失/类型不符/多构造器不一致 → 保留字段与参数，记 `SugarDiverged`；输出仍是合法顶层/成员类（`Stat` 实验），不要升级成 `CtorUnrepresentable`。
- **外部实例读取的 receiver 不是 `this` 链**：保持 `nest` 的方法级 `Unrepresentable`（`src/nest.rs:156`），不要静默丢字段。
- **static 宿主修复后的预期**：`Stat` 从 `SugarDiverged` 变为 clean fold；`AscendingEntrySetView`/`AccessibleBoxFiller` 从 `CtorUnrepresentable` 变为成功（前提是 subtype 判定可用；`AccessibleBoxFiller` 的父类要求 `Component`，`Filler` 是 `Component` 子类，`hierarchy` 为 Yes）。这两个样本正好覆盖 #86 点名的两个 JDK 类。

### 6.4 与现有 ADR / 文档的冲突

- **ADR 0012 §7**：「`Outer$Mid$Leaf` 这类两层以上嵌套——后者的 `this$k` 命名约定（`this$0` 是直接宿主，与深度无关）还没对齐」。前半句把范围说宽了（非 static 两层已经工作，`Deep`/`Outer` 实验）；括号里的前提不准确（`k` 是实例层，static 才导致 `this$0`）。建议修订为“static 中间层的 `this$k` 下标未按实例层计算”。
- **`GLOSSARY.md` 的“外部实例字段”**：「`this$0` 指向**直接**宿主，与嵌套深度无关」。应改为“字段指向直接宿主；字段名 `this$k` 的 `k` 是直接宿主的实例层，static 成员层级不推进”。
- **ADR 0011 §6**：「字段名 `this$<k>` 且 `k` 与宿主链层级一致」需要补“实例层”；现有 `can_restore` 的实现就是这个说法的一个错误实例。
- **ADR 0020 §2**：「`lambda$` 前缀只是兜底，不是主判据」；代码 `src/local_class.rs:426` 的 `is_lambda_host` 先判断前缀再查 `lambda_hosts`，实际是前缀优先。对 javac 8 不会出错（`lambda$` 只给 lambda 合成方法），但和 ADR 的文字相反；若保持“只对 javac 8 输入”，应在代码/ADR 里写明这个前提，或把顺序改成先查集合。
- **ADR 0020 §5**：现有契约已经覆盖变量空间/捕获/整组；本文补充两条实验硬约束：声明必须放在 lambda body 的 LCA（不能进匿名类方法体），以及“`new` 在兄弟匿名类”时不要内联。

### 6.5 模块落点

| 模块 | 现状 | 建议 |
| --- | --- | --- |
| `src/lambda.rs` | `ImplMethod` 只用于识别；`LambdaBody` 无宿主身份（`src/ir/value.rs:174`） | v0.3 不改；若 #85 内联，在 `LambdaBody`/`ExprKind::Lambda` 记录 `ImplMethod`，供 `local_class` 建映射 |
| `src/local_class.rs`（票面写作 `src/passes/local_class.rs`） | `is_lambda_host` 前缀优先；lambda 宿主一律 `standalone`（`:273`）；`apply` 是 unit pass | v0.3 不改；把前缀判断改成集合优先（或写清 javac-only）；内联时把插入点限定在 `LambdaBody.body` 的 LCA |
| `src/model/nest_plan.rs` | `can_restore` 用 `this${chain.len()-2}`（`:188`）；`outer_level()` 同时承担“字段 k”和“`OuterThis` 链索引” | 拆成 `outer_index` / `outer_field_level`；字段名用实例层，`OuterThis` 用链索引 |
| `src/nest.rs` | `rewrite_outer_reads` 用 `depth-1` 当字段名（`:135`）；`drop_outer_stores` 用 `level`（`:201`） | 字段名改用 `instance_level(target_index)`；`OuterThis` 仍用 target index |
| `src/emit/render.rs` | `enclosing_class` 按 `$` 段下标（`:2099`）；`OuterThis.level` 渲染 `X.this` | 保持链索引语义，只改注释；不要把它当 `this$k` 的 k |
| `src/emit/name_table.rs` | `demo.Deep.B.this` 这类全限定名在遮蔽时出现 | 不需要改；深链修复后 `NameTable` 会自然选择可打印名 |

### 6.6 建议的 fixture / 验证矩阵

T1（javac 8 源码 fixture，整树重编译门）：

| fixture | 形态 | v0.3 期望 |
| --- | --- | --- |
| `NestedStaticHost` | `Stat { static Mid { Leaf } }` | 成员类折叠成功；无 `this$0` 字段；`Mid.this.mid`；不出现 `SugarDiverged` |
| `NestedDeep` | `Deep { B { C { D, Base, Leaf extends Base } } }` | `Deep.this`/`B.this`/`C.this`；`super()`；无 `this$k` 残留 |
| `NestedAncestorBase` | `T { EntrySet; Sub { SubEntry extends EntrySet } }` | 普通 `extends EntrySet` + `super()`；不出现 `CtorUnrepresentable` |
| `LambdaDirectLocal` | `LH2` 的 `Direct` | v0.3 独立 `LH2$1Direct.java` + `LocalClassInLambda`；整树 javac 通过 |
| `LambdaLocalInAnon` | `LH` 的 `InLambda` | 独立回退；不尝试内联；整树 javac 通过（参考实现在这里失败） |
| `LambdaDeepThis` | `LN` 的 `L` | 独立回退；`new L(this)` 实参正确；整树 javac 通过 |
| `NestedForeignSuper` | `class D extends B.Base` 且 `B` 不是 `D` 的外层实例 | `CtorUnrepresentable`（类级失败），不输出非法 `super` |

T0（ASM/手写）只需要 `NestedForeignSuper` 或“`this$k` 字段缺失但首参存在”的变体；其余都能用 javac 8 产出。

T2 观察：

- `SugarDiverged` 中由 `this$k` 名字不匹配产生的那部分应下降（`Stat` 形态）。
- `CtorUnrepresentable` 中 `TreeMap$AscendingSubMap$AscendingEntrySetView`/`Box$Filler$AccessibleBoxFiller` 两条应消失；若还有其他 `this$k` 形态，先看字段名/类型再决定是否新票。
- `LocalClassInLambda` 在 v0.3 不内联时应保持现状（不计入类级失败、计入 degraded）；不要为了让这个计数下降而冒险内联。

## 7. 复现实验

### 7.1 `this$k` 的 javap 证据

```java
public class Deep {
    int a = 1;
    class B { int b = 2;
        class C { int c = 3;
            class D { int f() { return a + b + c; } }
            class Base { int base() { return a + c; } }
            class Leaf extends Base { int g() { return a + b + c + base(); } }
        }
    }
}
```

```text
Deep$B      : final Deep this$0
Deep$B$C    : final Deep$B this$1
Deep$B$C$D  : final Deep$B$C this$2
Deep$B$C$Base: final Deep$B$C this$2
Deep$B$C$Leaf: final Deep$B$C this$2; extends Deep$B$C$Base
```

`D.f()` 的字节码是 `this.this$2.this$1.this$0.a`、`this.this$2.this$1.b`、`this.this$2.c`；三家用 `Outer.this`/`B.this`/`C.this` 输出，说明它们按字段类型折叠，不按 `k` 名。

```java
public class Stat {
    int top = 1;
    static class Mid { int mid = 2; class Leaf { int f() { return mid; } } }
}
```

```text
Stat$Mid$Leaf: final Stat$Mid this$0   (不是 this$1)
```

### 7.2 lambda 体局部类

```java
public class LH2 {
    int field = 1;
    Runnable direct(final int q) {
        final int outerLocal = 5;
        return () -> {
            class Direct { int v() { return q + outerLocal + field; } }
            System.out.println(new Direct().v());
        };
    }
}
```

- javap：`LH2$1Direct` 字段 `val$q`、`this$0`；`<init>(LH2,int)`；`EnclosingMethod: LH2.lambda$direct$0`。
- CFR：`class Direct` 在 lambda body 内，`Direct()` 无参，`v()` 返回 `q + 5 + LH2.this.field`。
- Vineflower：同一形态，`Direct` 无字段，`v()` 返回 `q + 5 + LH2.this.field`。
- Procyon：`LH2.java` 里 `Direct` 声明丢失；独立 `LH2$1Direct.java` 的 `LH2.this` 非法。
- kurisu v0.2：`LH2$1Direct.java` + `new demo.LH2$1Direct(this, q)`，`LocalClassInLambda`，整树编译通过。

```java
public class LH {
    int field = 1;
    Runnable lambdaAnon(final int q) {
        return () -> {
            class InLambda { int v() { return q + field; } }
            Runnable anon = new Runnable() {
                public void run() { System.out.println(new InLambda().v()); }
            };
            anon.run();
        };
    }
}
```

- javap：`LH$1InLambda` 的 `EnclosingMethod: LH.lambda$lambdaAnon$0`；字段 `val$q`、`this$0`；`<init>(LH,int)`。
- CFR：`class InLambda` 被放进 `LH$1.run`，构造器无参、`this.val$q = n`，调用点 `new InLambda(LH.this, q)`；不可编译。
- Vineflower：`class InLambda` 排在 `anon.run()` 之后，`val$q` 字段未声明；不可编译。
- Procyon：`class InLambda` 丢失；不可编译。
- kurisu v0.2：独立 `LH$1InLambda.java`，`new demo.LH$1InLambda(this, q)`；整树编译通过。

### 7.3 编译门复现

```sh
# CFR
javac -J-Duser.language=en -source 8 -target 8 -d out-cfr <cfr-output>/demo/LH.java
# Vineflower
javac -J-Duser.language=en -source 8 -target 8 -d out-vf <vf-output>/demo/LH.java
# Procyon：LH.java 里的 new InLambda() 无声明；LH$1InLambda.java 里的 LH.this 不是 enclosing class
```

`Deep`、`Stat`、`T` 的 CFR/VF 输出分别单独编译通过；`LH`/`LH2` 的 CFR/VF 只有 `LH2` 通过。

## 8. 来源

### 8.1 规范

- JVMS 8 §4.7.6 `InnerClasses`：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.6>（`inner_name_index == 0` ⇔ 匿名；`outer_class_info_index == 0` ⇔ 非成员）。
- JVMS 8 §4.7.7 `EnclosingMethod`：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.7>（只给宿主方法的名字与描述符，没有偏移；初始化块为 0）。
- JLS 8 §8.8.7.1（superclass 构造器调用与限定 `super`）、§15.9.2（匿名类）、§15.11.2（`ExpressionName.super`）：<https://docs.oracle.com/javase/specs/jls/se8/html/jls-8.html#jls-8.8.7.1>、<https://docs.oracle.com/javase/specs/jls/se8/html/jls-15.html#jls-15.9.2>、<https://docs.oracle.com/javase/specs/jls/se8/html/jls-15.html#jls-15.11.2>。
- JLS 8 §6.3（局部类声明的 scope 是块的剩余部分，不含前面的语句）：<https://docs.oracle.com/javase/specs/jls/se8/html/jls-6.html#jls-6.3>。

### 8.2 CFR 0.152（`68477be`）

- lambda 识别/内联/fallback：`LambdaRewriter.java:240/293/309/340/351/355/364/380/398/400/429/434/440`。
- 合成方法隐藏：`Method.java:217`；local class 归属复制：`Method.java:206`。
- lambda body 参数替换：`LambdaRewriter.java:382/392`。
- fallback 打印：`LambdaExpressionFallback.java:132`。
- 成员类外部实例：`CodeAnalyserWholeClass.java:248/311/335/338/343`；`Op04StructuredStatement.java:866/884/915/1014/1026/1063/1080`；`InnerClassConstructorRewriter.java:33`。
- 深链折叠：`FieldVariable.java:127/156`；`SyntheticOuterRefRewriter.java:44`。
- 局部类插入：`LocalClassScopeDiscoverImpl.java:95/107`；`Op04StructuredStatement.java:844`。
- `super`：`SuperFunctionInvokation.java:74`；`ConstructorInvokationSimple.java:60`；`RedundantSuperRewriter.java:33`。
- 源码根：<https://github.com/leibnitz27/cfr/tree/68477be3ff7171ee17ddd1a26064b9b253f1604f>

### 8.3 Vineflower 1.12.0（`b827398`）

- lambda 节点/隐藏：`LambdaProcessor.java:40/84/95`；`ClassesProcessor.java:642/707`；`NestedClassProcessor.java:48`。
- lambda 变量：`NestedClassProcessor.java:111/129/140/146/160/184/196/233`。
- body 渲染：`ClassWriter.java:177/217/299/325`；`NewExprent.java:44/61/399`。
- 局部类插入：`NestedClassProcessor.java:961/974/993`。
- 外部实例/捕获：`NestedClassProcessor.java:327/426/514/544/552/576/586/596/607/615/738/782/868/872`。
- `super` 限定：`InvocationExprent.java:696/761/782`；`TextUtil.java:22`。
- 源码根：<https://github.com/Vineflower/vineflower/tree/b8273988af850e8cfb234ca08d129058502b032f>

### 8.4 Procyon 0.6.0（`05ff703`）

- lambda：`LambdaTransform.java:41/57/76/83/98/109/127/145/164/166/178/194/248/249`；`AstBuilder.java:934`；`RemoveHiddenMembersTransform.java:124`。
- local type 挂载：`AstBuilder.java:644/754`；`DeclareLocalClassesTransform.java:60/101`。
- 外部实例：`IntroduceOuterClassReferencesTransform.java:110/144/150/176/234`；`RewriteInnerClassConstructorCalls.java:40/89/110`。
- transform 顺序：`TransformationPipeline.java:30/50/53/54/55/74`。
- 源码根：<https://github.com/mstrobel/procyon/tree/05ff703eafbbbc6afa0484946f5a3f2c83d773bb>

### 8.5 实验材料

- javac：Temurin `javac 1.8.0_504`（`temurin-8.0.504+1`）；Vineflower 启动用 Temurin 25。
- fixture 源码与 class 只在本地（不提交）；`Deep`/`Stat`/`T`/`LH`/`LH2`/`LN` 的源码见 §7。
- 参考 jar：`cfr-0.152.jar`、`vineflower-1.12.0.jar`、`procyon-compilertools-0.6.0.jar` + `procyon-core-0.6.0.jar`；版本/校验和见 §0.1。
- 实验命令见 §0.3、§7.3；Procyon 用 `Decompiler.decompile` 逐类输出，属于 API 驱动，不是 0.6.0 的 CLI jar。
