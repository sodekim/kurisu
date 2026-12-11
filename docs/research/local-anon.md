# 局部类与匿名类的还原：CFR / Vineflower / Procyon

> 对应 wayfinder 研究票 [#44](https://github.com/sodekim/kurisu/issues/44)。范围：三个参考实现如何把 `Outer$1`、`Outer$1Local` 这类 classfile 还原成源码中的匿名类表达式与局部类声明；结尾给出 kurisu v0.2 的落点建议。
>
> 依据：三份源码的固定快照 + Java 8 JVMS + 本地 javac 8 实验（§0.3）。没有复制参考实现代码；算法描述用自然语言和伪代码重写。每条结论在句末给出 primary source。实验只用于确认源码路径在实际 fixture 上的表现，不替代源码结论。

## 结论

1. **局部/匿名类不是自包含的输入单元。** 三者都要求宿主类与嵌套类在同一个反编译输入里（同一目录/jar，或同一轮 whole-class 分析）；只给内层 classfile、把宿主放在 `-cp`/`-e` 里不够。宿主缺席时，三者都只能输出不可编译的近似：CFR 打印 `class Outer.1`，Vineflower/Procyon 打印 `class Outer$1` 但保留 `Outer.this` 或 `this$0`（实验 §3.2）。
2. **分类靠 `InnerClasses`，宿主方法靠 `EnclosingMethod` 或“调用点反查”，不靠字节码偏移。** `EnclosingMethod` 只有宿主类、方法名和描述符，没有偏移（JVMS 8 §4.7.7）；因此“插入到源码哪一行”只能由宿主方法里的首次/最后一次类型引用来推断。CFR 完全不使用 `EnclosingMethod.method`，直接以 `new`/class literal 的使用点为锚；Vineflower 先信 `EnclosingMethod`，方法找不到时回退到“包含 `new` 的方法”；Procyon 把 `EnclosingMethod` 解析成 `MethodDefinition` 并挂到该方法的 `declaredTypes`。
3. **捕获折叠的统一骨架是“构造函数首段赋值 + 调用点实参”配对，而不是名字匹配。** 三者都扫描 `<init>` 里 `this.<synthetic final field> = <parameter>` 的赋值，得到“字段 ← 参数”掩码；再扫描宿主的 `new C(...)`，把参数映射到调用点实参；然后删字段、删构造参数、删赋值，把类体里的字段读替换成宿主变量/`Outer.this`。名字 `this$0`、`val$x` 只是辅助启发式（Vineflower 的 `possiblySyntheticField` 会用名字含 `$` + final + private 兜底），不是主判据。
4. **匿名类变成 `new Base(args) { ... }` 时，基类型取“第一个接口，否则超类”。** 三者一致（CFR `getAnonymousTypeBase`、Vineflower `anonymousClassType`、Procyon `AstMethodBodyBuilder`）。构造器里的 `super(...)`/`this(...)` 被删掉，`super` 之后的语句变成实例初始化块；只有非捕获的基类构造实参留在 `new Base(args)` 里。
5. **局部类变成方法内声明时，“插在哪”有三种策略。** CFR 把局部类当作一个 sentinel 局部变量，在第一次使用它的块作用域里定义；Vineflower 找“第一个引用该类型的语句”，在它前面插入一个 `classDef` 伪变量；Procyon 用数据流找“尽可能晚”的声明点，能下沉到子块就下沉。没有引用时，CFR 直接丢弃，Vineflower/Procyon 退回方法开头/首块。
6. **三者都不是“失败即整体报错”。** CFR 的匿名类使用点如果没被分析到，类不会被内联；Vineflower 明确在宿主方法失败时输出 `$VF: Couldn't set local class definition...` 注释并丢掉类体；Procyon 在 `EnclosingMethod` 不可解析时会把局部类降级成成员类或直接丢失。对 kurisu 的要求更高（输出必须可编译），不能照抄“丢弃/输出注释”的回退。
7. **与 lambda 的交叉是最大坑。** javac 把 lambda 体编译成合成方法 `lambda$...`，lambda 体里的局部类的 `EnclosingMethod` 指向这个合成方法，而不是源码里包含 lambda 表达式的方法（实验 §3.8 的 `Outer$1InLambda` 明确指向 `Outer.lambda$lambdaAnon$0`）。反编译器把 lambda 内联回表达式之后，必须把局部类的宿主重新映射到 lambda 体；CFR/Vineflower 在本实验里都没能折叠这类局部类的捕获，Procyon 0.6 甚至丢掉了类体。
8. **对 kurisu v0.2 的最小可行路线**：输入单元先建 host/child 索引；把 `local_or_anonymous` 从“直接 `EmitFailed`”改为“有宿主则还原、无宿主则独立顶层类回退”；在 IR-B 增加 `NestedClass`（本地/匿名）与 `Capture` 占位，复用现有 `ExprKind::Lambda.captures` 的替换模型；新增一个 IR-B pass 负责插入点和匿名表达式折叠；宿主方法失败时保留类体、降级为顶层类，而不是丢类。

## 0. 快照、术语与实验方法

### 0.1 快照

| 项目 | 版本/提交 | 使用的源码 |
| --- | --- | --- |
| CFR | 0.152，tag `0.152` = [`68477be`](https://github.com/leibnitz27/cfr/tree/68477be3ff7171ee17ddd1a26064b9b253f1604f) | [`cfr-0.152-sources.jar`](https://repo1.maven.org/maven2/org/benf/cfr/0.152/cfr-0.152-sources.jar)，SHA-256 `7b6e7e20…651a3` |
| Vineflower | 1.12.0，tag `1.12.0` = [`b827398`](https://github.com/Vineflower/vineflower/tree/b8273988af850e8cfb234ca08d129058502b032f) | [`vineflower-1.12.0-sources.jar`](https://repo1.maven.org/maven2/org/vineflower/vineflower/1.12.0/vineflower-1.12.0-sources.jar)，SHA-256 `9ac4120c…98da9` |
| Procyon | 0.6.0，tag `v0.6.0` = [`05ff703`](https://github.com/mstrobel/procyon/tree/05ff703eafbbbc6afa0484946f5a3f2c83d773bb) | [`procyon-compilertools-0.6.0-sources.jar`](https://repo1.maven.org/maven2/org/bitbucket/mstrobel/procyon-compilertools/0.6.0/procyon-compilertools-0.6.0-sources.jar)，SHA-256 `f02fa994…519c4` |

三个 jar 本体在 `corpus/t3/`（`cfr-0.152.jar`、`vineflower-1.12.0.jar`、`procyon-decompiler-0.6.0.jar`）。Vineflower 1.12.0 需要 Java 17+ 运行，实验用 Temurin 25 启动；输入 class 仍是 javac 8 的 major 52。

### 0.2 术语

- **本地类（local class）**：在方法/构造器/初始化块里用 `class Name {}` 声明，有源码名字。
- **匿名类（anonymous class）**：`new Base(args) { ... }`，没有源码名字。
- **宿主（host）**：词法上直接包含该声明的类；**宿主方法（host method）**：直接包含该声明的方法/构造器；若声明位于初始化块，`EnclosingMethod.method_index` 为 0（JVMS 8 §4.7.7）。
- **捕获（capture）**：局部/匿名类从宿主词法作用域带走的值。javac 8 的常见形态：
  - 外部实例：`this$0`（多层嵌套是 `this$1`、`this$2`……）；
  - 捕获局部变量：`val$x`；
  - 捕获宿主字段/方法结果：通常也落成 `val$x` 或直接走 `access$` 访问器。
- **合成参数（synthetic parameter）**：编译器追加在构造器参数表前面的捕获实参；源码层不可见。

### 0.3 实验方法

用 Temurin `javac 1.8.0_504`、`-g -source 8 -target 8` 编译 fixture，分别用三个参考 jar 反编译整个 jar（保证宿主和全部 `Outer$*.class` 都在输入里）。fixture 覆盖：

1. 实例方法里的匿名类（捕获局部、`this`、静态字段）；
2. 匿名类实现接口、匿名类继承带构造实参的类 + 实例初始化块；
3. 实例方法/静态方法里的局部类；
4. 匿名类在字段初始化器/静态字段初始化器；
5. 局部类在实例初始化块/静态初始化块；
6. lambda 体内的局部类和匿名类；
7. 未被引用的局部类；
8. 只把 `Outer$1.class` 作为输入（宿主不在输入里）；
9. 把 `Outer$1Local.class` 的 `EnclosingMethod` 改成不存在的方法；
10. 用 ASM 生成一个含 `jsr/ret` 的宿主方法，并让该方法引用局部类，制造“宿主方法不可结构化”。

实验的命令和关键输出抄在 §3；fixture 源码不提交（研究笔记只保留结论和复现要点）。参考实现的算法结论仍以 §1/§2 的源码为准，实验只回答“这条路径在 0.152/1.12.0/0.6.0 上是否真的走通”。

### 0.4 限制

- 实验是**定向 fixture**，不是语料统计。每个形状只验证“源码里写的路径是否真的走通”，不能给出 CFR/Vineflower/Procyon 在 T2 语料上的成功率。
- 三个版本固定在 §0.1 的快照；结论不保证适用于更早/更晚版本。参考实现的启发式会随版本变化（尤其 Vineflower 的 `NestedClassProcessor` 和 Procyon 的 AST transform 顺序）。
- `jsr/ret` fixture 是 ASM 生成的病态字节码，只用于触发“宿主方法失败”；javac 8 正常输出不会包含 `jsr`。
- 没有覆盖 Kotlin/Scala/混淆器产物、Java 9+ nestmates、records/sealed；这些都在 v0.2 的 out-of-scope 里。
- 源码结论以固定 commit 的行为为准；实验输出只作为“该路径在 0.152/1.12.0/0.6.0 上是否可用”的佐证。

## 1. 元数据：能拿到什么，拿不到什么

### 1.1 `InnerClasses` 提供分类，不提供位置

JVMS 8 §4.7.6 规定：

- `inner_name_index == 0` 当且仅当该类是匿名类；
- `outer_class_info_index == 0` 表示该类不是某个类/接口的成员，即顶层类、局部类或匿名类。

因此“匿名 vs 局部”可以由自身那条 `InnerClasses` entry 直接判定：`inner_name_index == 0` 是匿名，否则看 `outer_class_info_index == 0` 是局部。三者都利用了这个事实：

- CFR 在 `AttributeInnerClasses` 里用 `innerNameIdx == 0` 标记匿名，用 `outerClassType == null` 标记 method-scoped，并以 `markMethodScoped` 把信息挂到类型上（[CFR `AttributeInnerClasses.java:80`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/entities/attributes/AttributeInnerClasses.java#L80)、[`InnerClassInfo.java:26`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/types/InnerClassInfo.java#L26)）。
- Vineflower 先按 `simpleNameIdx == 0 ? ANONYMOUS : outerNameIdx == 0 ? LOCAL : MEMBER` 分类，再用嵌套类自己的 `EnclosingMethod` 修正（[`ClassesProcessor.java:160`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassesProcessor.java#L160)）。
- Procyon 在自身 `InnerClasses` entry 的 short name 为空时设 `Flags.ANONYMOUS`，否则把 short name 设为 `simpleName`（[`ClassFileReader.java:824`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/assembler/metadata/ClassFileReader.java#L824)）。

注意：`InnerClasses` 的 entry 可以出现在宿主、内层类、甚至无关类里；JVMS 明确说 JVM 不检查一致性。三者都只信“自身那条 entry”或做交叉校验（Vineflower 的 `verify-anonymous-classes` 是可选开启的，默认 false，[`ClassesProcessor.java:99`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassesProcessor.java#L99)）。

### 1.2 `EnclosingMethod` 只给宿主方法，不给偏移

JVMS 8 §4.7.7：

- `class_index` 指向词法上最内层的外围类；
- `method_index` 是宿主方法/构造器的名字和类型，**没有字节码偏移**；
- 如果声明位于实例/静态初始化块、字段初始化器，`method_index` 必须为 0。

所以任何“把局部类插到源码某个位置”的算法，都必须从宿主方法的**类型引用**反推位置；`EnclosingMethod` 最多告诉你“去哪个方法里找”。

三者的使用程度差别很大：

- **CFR 基本不用 `method_index`。** `AttributeEnclosingMethod` 只被解析成 class/method 两个索引（[`AttributeEnclosingMethod.java`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/entities/attributes/AttributeEnclosingMethod.java)）；全仓唯一使用它的逻辑是 `isInferredAnonymousStatic`，而且只用 `class_index` 判断匿名类是否静态（[`ClassFile.java:806`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/entities/ClassFile.java#L806)）。局部类的位置由 `new`/class literal 的使用点决定（§2.1）。
- **Vineflower 先用 `EnclosingMethod` 的 name+desc 建 `ClassNode.enclosingMethod`**（[`ClassesProcessor.java:684`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassesProcessor.java#L684)），但 `method_index == 0` 时该字段为 null；如果方法名在宿主 wrapper 里找不到，它会回退到“扫描所有方法，找包含 `new` 的那个”（[`NestedClassProcessor.java:411`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L411)）。
- **Procyon 最依赖 `EnclosingMethod`。** `ClassFileReader.readClass` 读到属性后解析方法引用，把当前类型加入 `resolvedMethod.getDeclaredTypesInternal()`，并 `setDeclaringMethod(method)`（[`ClassFileReader.java:619`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/assembler/metadata/ClassFileReader.java#L619)）。`method_index == 0` 时 `setDeclaringMethod(null)`，`TypeDefinition.isLocalClass()` 就变成 false（[`TypeDefinition.java:435`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/assembler/metadata/TypeDefinition.java#L435)），后续会被降级成成员类或丢失（§3.7）。

## 2. 算法步骤逐项

先给一个三者共有的抽象流程，后面逐项对照实现差异：

```
for each classfile C in input unit:
    kind[C] = classify(C)                 // anonymous / local / member
    if kind[C] in {anonymous, local}:
        host[C] = enclosing_method(C)     // EnclosingMethod.method, may be null
        if host[C] == null or not found:
            host[C] = scan_methods_for_new_or_class_literal(C)
        captures[C] = scan_ctor_assignments(C) ∩ scan_call_site_args(C)
        rewrite_body(C, captures[C])      // this$0 -> Outer.this, val$x -> host var
        rewrite_call_sites(C, captures[C]) // drop synthetic args
        if kind[C] == anonymous:
            replace `new C(args)` with `new base(real_args) { C_body }`
        else:
            insert `class Name { C_body }` at placement(host[C], C)
```

### 2.1 找宿主方法与插入位置

#### CFR：使用点即锚点，`EnclosingMethod` 不参与

CFR 的局部类不是靠“宿主方法里找一个 class 声明语句”来插入的，而是把类型本身当成一个 **sentinel 局部变量**：

- 当 `ConstructorInvokationSimple` 发现构造的是 method-scoped 非匿名类时，它 `collectUsedLValues` 一个 `SentinelLocalClassLValue`，效果等同于“此处读了这个局部类”（[`ConstructorInvokationSimple.java:103`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/parse/expression/ConstructorInvokationSimple.java#L103)）。class literal 也走同一路径（`Literal.java`）。
- `LocalClassScopeDiscoverImpl` 把 sentinel 当普通 lvalue 收集，走 CFR 现有的作用域发现/定义点合并逻辑（[`LocalClassScopeDiscoverImpl.java:102`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/parse/utils/scope/LocalClassScopeDiscoverImpl.java#L102)）。
- 作用域机制最终在合适 block 里生成一个 `StructuredDefinition`；它的 `dump()` 对 sentinel 调用 `classFile.dumpAsInlineClass(dumper)`，把类体直接打印在当前位置（[`StructuredDefinition.java:40`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/structured/statement/StructuredDefinition.java#L40)、[`Block.java:505`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/structured/statement/Block.java#L505)）。
- 因为 sentinel 的“定义”就是类体本身，CFR 不需要 `EnclosingMethod` 来定位；它只需要宿主方法的字节码里出现 `new`/class literal。宿主方法就是“包含该 sentinel 的方法”。
- 这也解释了为什么 `EnclosingMethod` 指错方法时 CFR 仍能还原：实验 §3.3 把 `Outer$1Local` 的 `EnclosingMethod` 改成 `goneLocal`，CFR 输出不变。

**插入点**：sentinel 走普通局部变量作用域合并，最终落在“所有使用点的公共 block”的最后一个 block 位置。通俗地说，CFR 选的是“第一次使用该类型的块作用域”，如果多个分支都用，会提升到公共父块。它不做 Procyon 那种“尽可能晚”的下沉。

**没有引用时**：sentinel 不会出现，宿主类 dump 时又显式跳过 method-scoped 类（[`ClassFile.java:1150`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/entities/ClassFile.java#L1150)），所以类被**完全丢弃**。实验 §3.4 的 `Unused$1NeverUsed` 在 CFR 输出里消失。

#### Vineflower：`EnclosingMethod` → 首个引用语句 → 方法首块

Vineflower 的局部类声明是一个合成的 `VarExprent`（`classDef=true`），它的 `toJava()` 直接调用 `ClassWriter.writeClass(child, ...)` 打印整个类（[`VarExprent.java:127`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/exps/VarExprent.java#L127)）。

插入流程：

1. `NestedClassProcessor.processClass` 对每个 `LOCAL` 子类，若 `enclosingMethod` 能在 wrapper 里找到，调用 `setLocalClassDefinition(enclosingMethodWrapper, child)`（[`NestedClassProcessor.java:97`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L97)）。
2. `setLocalClassDefinition` 用 `getDefStatement(root, classType)` 在方法语句树里找“引用该类型的语句”；如果找到多个分支都引用，返回它们的公共父语句。然后在 `findFirstBlock` 得到的第一个可插入 block 里，从前往后找第一个 `searchForClass(expr, classType)` 的表达式，把 `classDef` 插在它前面（[`NestedClassProcessor.java:961`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L961)）。
3. 如果 `getDefStatement` 返回 null（类没有被任何语句引用），`statement = root.getFirst()`，即退回方法首块（[`NestedClassProcessor.java:974`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L974)）。实验 §3.4 中它把未引用类放在方法末尾，但类体确实存在。
4. 如果 `enclosingMethod` 为空或方法不存在，`computeLocalVarsAndDefinitions` 会扫描所有宿主方法里的 `new`，把 `nestedClassNode.enclosingMethod` 重写成真正包含 `new` 的方法（[`NestedClassProcessor.java:411`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L411)）。这是它比 Procyon 稳的关键回退。

#### Procyon：数据流找“尽可能晚”的声明点

Procyon 的局部类声明挂在 `MethodDeclaration.getDeclaredTypes()` 上（`AstBuilder.createMethod` 只加入非匿名 declared type，[`AstBuilder.java:754`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstBuilder.java#L754)）。`DeclareLocalClassesTransform` 负责把声明从方法的 declaredTypes 里挪到语句树：

1. 收集方法体里所有 `TypeDeclaration`，先全部移除（[`DeclareLocalClassesTransform.java:61`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/DeclareLocalClassesTransform.java#L61)）。
2. 对每个类调用 `declareTypeInBlock`，用 `findDeclarationPoint` 在 block 的语句序列里找引用该类型的语句；如果引用可以下沉到子块，就递归进子块；如果多个引用跨兄弟块，就返回 false，在父块声明（[`DeclareLocalClassesTransform.java:182`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/DeclareLocalClassesTransform.java#L182)）。
3. 如果一个引用点都找不到（未使用类），第一轮 `declareTypeInBlock` 返回 false；外层循环把 `firstUndeclared` 直接插到方法体第一条语句之前（[`DeclareLocalClassesTransform.java:101`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/DeclareLocalClassesTransform.java#L101)）。
4. 如果 `DeclareLocalClassesTransform` 因任何原因没跑到，`JavaOutputVisitor.writeMethodBody` 会把 `declaredTypes` 统一印在方法体开头（[`JavaOutputVisitor.java:489`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/JavaOutputVisitor.java#L489)）；这算一个兜底，不是主路径。

Procyon 的 `findDeclarationPoint` 是全篇最精细的插入算法：它要求声明点之后的所有路径都不再引用该类型，才允许把声明下沉到子块；否则在更高层声明。这保证生成的 Java 在任何分支上都先声明后使用。

### 2.2 捕获值折叠

#### 共同骨架

对每个局部/匿名类 `C`：

1. 扫描 `C.<init>` 的入口基本块，匹配 `this.<field> = <param>`，其中 `<field>` 是 `C` 自己的、`final` + `synthetic` 的字段；记录 `field ← param_index`。
2. 扫描宿主中所有 `new C(args)`，把每个 `param_index` 映射到实际实参表达式。
3. 如果所有构造器和所有调用点对同一字段给出一致的映射，且实参是“无副作用的值”（`LocalGet` / `OuterThis` / `FieldGet` 等），就：
   - 删除字段声明；
   - 删除构造器里的赋值语句；
   - 从构造器参数表和 `new C(...)` 实参表里删掉对应项；
   - 把 `C` 方法体里的 `this.<field>` 读替换成宿主表达式（局部变量名、`Outer.this`、宿主字段表达式）。
4. 任何一步不一致（多个调用点传不同值、实参有副作用、字段不是 synthetic final、构造器有 `this(...)` 委托……），保守回退：保留字段和构造参数，让输出仍然是合法 Java（至少字段和参数能对上）。

#### CFR

CFR 有两套入口，按类的形状分流：

- **非静态成员类/匿名类的外部实例（`this$0`）**：`removeInnerClassOuterThis` 要求所有非委托构造器都把“第一个计算参数”赋给同一个 synthetic final 字段，且字段类型是当前类的传递内部类；然后把字段隐藏、改名为 `Outer.this`（method-scoped 类改成 `this`）、隐藏构造参数 0，并把构造器里对参数 0 的引用替换成字段引用（[`CodeAnalyserWholeClass.java:248`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/CodeAnalyserWholeClass.java#L248)、[`Op04StructuredStatement.java:866`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op04StructuredStatement.java#L866)）。
- **局部类的捕获（`val$x`）**：`removeMethodScopedSyntheticConstructorOuterArgs` 汇总 `classFile.getMethodUsages()`（宿主里所有 `new` 调用），对每个构造参数收集所有调用点实参；只有 `captures.size() == 1` 且实参是 `LValueExpression` 时才折叠。`getInnerClassOuterArgName` 允许局部变量（用变量名）和宿主字段（用字段名）作为捕获名（[`Op04StructuredStatement.java:915`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op04StructuredStatement.java#L915)）。
- **匿名类的捕获**：`removeAnonymousSyntheticConstructorOuterArgs` 只在“匿名类只有一个使用点”时工作；它把构造器参数和 `ConstructorInvokationAnonymousInner` 的实参逐项对齐，跳过 `this`，对每个 `LValueExpression` 做同样的 `hideField`（[`Op04StructuredStatement.java:1014`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op04StructuredStatement.java#L1014)）。
- `hideField` 的匹配器是 `InnerClassConstructorRewriter`：在构造器语句流里找第一条 `this.<synthetic final field> = <param>`，nop 掉，然后把字段 `overrideName` 成捕获变量名、`markHidden()`，并 `prototype.hide(x)`（[`InnerClassConstructorRewriter.java:38`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/InnerClassConstructorRewriter.java#L38)）。

CFR 的判据是 **synthetic + final + 构造器赋值**，名字不参与主判据；它允许捕获宿主字段（`FieldVariable` 的 name 作为 overrideName），比 Vineflower 的 `VarExprent` 限制更宽。

#### Vineflower

Vineflower 把捕获折叠拆成“建掩码”和“重写方法体”两段：

- `getMaskLocalVars` 对每个构造器调用 `getEnclosingVarField`：看入口基本块里是否有 `this.<field> = <param>`，字段必须是当前类的 local field，且 `fd.isSynthetic()`，或者 `SYNTHETIC_NOT_SET` 选项下满足“名字含 `$` + final + private”的启发式（[`NestedClassProcessor.java:738`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L738)、[`:782`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L782)）。
- `computeLocalVarsAndDefinitions` 再扫描宿主所有 `NewExprent`：对每个 `new C(...)`，用构造器描述符取掩码，把每个实参（必须是 `VarExprent`）和字段配成 `VarFieldPair`；同一构造器多个调用点的掩码做交集，不同就置 null（[`NestedClassProcessor.java:355`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L355)、[`:426`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L426)）。
- 交集通过的字段写进 `nestedNode.mapFieldsToVars`；构造器 wrapper 的 `synthParameters` 记录要隐藏的参数位置（[`NestedClassProcessor.java:474`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L474)）。
- `insertLocalVars` 重写子类方法体：参数读 → 新建宿主 `VarExprent`；字段读 → `mapFieldsToVars` 里的宿主变量；`this` 捕获 → `Outer.this`（`parent.simpleName + ".this"`）；最后把字段加入 `hiddenMembers`（[`NestedClassProcessor.java:514`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L514)）。

Vineflower 只接受 `VarExprent` 实参，所以“捕获宿主字段”不会折叠；而 `mergeListSignatures` 从参数表末尾往前比，第一个参数（outer this）不参与普通捕获交集，由 `thisVars` 单独处理。这是它和 CFR 的一个实质差异。

#### Procyon

Procyon 的捕获折叠在 AST 层，入口是 `RewriteLocalClassesTransform`：它收集每个局部/匿名类型的 `ObjectCreationExpression` 列表，然后调用 `LocalClassHelper.replaceClosureMembers(context, declaration, instantiations)`（[`RewriteLocalClassesTransform.java:38`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/RewriteLocalClassesTransform.java#L38)）。

`ClosureRewriterPhaseOneVisitor` 遍历声明里的构造器：

- 只看构造器方法；
- 匹配 `this.<field> = <identifier(param)>`，字段 `resolvedField.isSynthetic()`；
- 用参数位置映射到 `originalArguments`（第一个 `new` 的实参表；如果构造器参数比实参多，按差值调整索引）；
- 如果实参是 `ThisReferenceExpression`（outer this），只把参数标记为删除，不替换，留给后面的 `IntroduceOuterClassReferencesTransform`；
- 如果实参无副作用（`IdentifierExpression`、常量、`this`/`super`、`null`、`ClassOf`），把字段引用替换成该实参；否则把字段保留为可见字段，并把实参写进字段的初始化器（`_initializers`）；
- 删除构造器里的赋值、参数声明，以及所有实例化里对应位置的实参（[`LocalClassHelper.java:130`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/LocalClassHelper.java#L130)）。

`IntroduceOuterClassReferencesTransform` 负责 `this$0`：

- PhaseOne 找构造器里 `this.<synthetic field> = <param>`，字段类型等于当前类的 declaring type；记录 `_outerClassFields`，删除赋值和参数；
- 之后把 `this.this$0.field` 这种成员访问改写成 `Outer.this.field`；如果外层是匿名类，类型名取 base/interface 的简单名（[`IntroduceOuterClassReferencesTransform.java:300`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/IntroduceOuterClassReferencesTransform.java#L300)）。

Procyon 的“实参有副作用”策略值得借鉴：它不硬删字段，而是把字段提升为可见成员并在字段初始化器里求值，从而保持求值次数/顺序。这比 CFR “只接受 LValueExpression，否则不折叠”更接近源码语义。

### 2.3 匿名类 → `new X() { ... }`

#### 基类型选择

三者都是“有接口取第一个接口，否则取超类”：

- CFR：`getAnonymousTypeBase` 看 `ClassSignature.getInterfaces()`，空则 `getSuperClass()`，否则 `getInterfaces().get(0)`（[`ClassFile.java:1439`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/entities/ClassFile.java#L1439)）。
- Vineflower：分类为 `ANONYMOUS` 时设 `anonymousClassType = new VarType(cl.getInterface(0), true)`，没有接口则 `cl.superClass`（[`ClassesProcessor.java:317`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassesProcessor.java#L317)）。
- Procyon：`AstMethodBodyBuilder` 对 `resolvedType.isAnonymous()` 取 `getExplicitInterfaces().get(0)`，否则 `getBaseType()`（[`AstMethodBodyBuilder.java:1125`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstMethodBodyBuilder.java#L1125)）。

这是一个 **启发式**，不是验证：Java 源码的匿名类只能有一个直接超类或一个直接接口，所以“第一个接口/超类”通常正确；但如果 classfile 是多接口/多超类（非 javac 产物、混淆器、或 `InnerClasses` 损坏），CFR/Procyon 会静默取第一个，Vineflower 只有在 `--verify-anonymous-classes` 开启时才会检查并降级为 `LOCAL`（[`ClassesProcessor.java:358`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassesProcessor.java#L358)）。

#### 表达式渲染

- CFR：`ConstructorInvokationAnonymousInner.dumpInner` 走 `ClassFileDumperAnonymousInner.dumpWithArgs`。它先打印 `new <base>`，再打印非隐藏的构造实参（`usedMethod.isHiddenArg(i)` 跳过捕获参数），然后 `{` + 字段 + 非构造方法 + 命名的内部类 + `}`；构造器只在“非空初始化块”时打印（[`ClassFileDumperAnonymousInner.java:27`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/entities/classfilehelpers/ClassFileDumperAnonymousInner.java#L27)）。
- Vineflower：`NewExprent` 在构造时检查 `mapRootClasses` 里目标类型是否为 `ANONYMOUS`/`LAMBDA`，是则 `anonymous=true`；`toJava` 打印 `new <anonymousClassType>(args)`，再调用 `ClassWriter.writeClass(child)` 追加类体（[`NewExprent.java:60`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/exps/NewExprent.java#L60)、[`:329`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/modules/decompiler/exps/NewExprent.java#L329)）。`ClassWriter.writeClassDefinition` 对 `ANONYMOUS` 只输出 `" {"`，不输出 `class` 名字（[`ClassWriter.java:650`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java#L650)）。
- Procyon：`AstMethodBodyBuilder` 创建 `AnonymousObjectCreationExpression`，它的 `JavaOutputVisitor` 打印 `new <type>(args)` 后直接打印 `TypeDeclaration`（`{...}`），没有 `class` 关键字（[`AnonymousObjectCreationExpression.java:22`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AnonymousObjectCreationExpression.java#L22)、[`JavaOutputVisitor.java:2534`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/JavaOutputVisitor.java#L2534)）。

#### 构造器 → 初始化块

匿名类的构造器在源码里不存在；`super(...)` 之后的语句必须变成实例初始化块（`{ ... }`）：

- CFR 的 `AnonymousClassConstructorRewriter` 把匿名类构造器里第一条 `super(...)` nop 掉；`ClassFileDumperAnonymousInner` 在打印匿名类时对构造器只打印“非空初始化块”，不打印 `Name(...)`（[`AnonymousClassConstructorRewriter.java:22`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/AnonymousClassConstructorRewriter.java#L22)）。
- Vineflower 的 `ClassWriter.writeMethod` 对 `ANONYMOUS` 类的 `<init>` 把 `name` 设为空、`dInit=true`，按初始化块输出（[`ClassWriter.java:1175`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java#L1175)）。
- Procyon 的 `IntroduceInitializersTransform`/`LocalClassHelper.IntroduceInitializersVisitor` 把 `super` 调用之后的语句搬进 `InstanceInitializer`（[`IntroduceInitializersTransform.java:218`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/transforms/IntroduceInitializersTransform.java#L218)）。

这里有一个容易踩的坑：**基类构造实参必须保留在 `new Base(args)` 里，不能跟着 `super(...)` 一起删掉**。CFR 在“匿名类继承带参构造器 + 实例初始化块”的 fixture 上输出了 `super(b);`（未定义的 `b`）到初始化块里，属于已知失败边界（实验 §3.5）。Vineflower/Procyon 在该 fixture 上正确。

### 2.4 局部类 → 方法内声明

局部类的源码形态是 `class Name implements ... { ... }`，位置在宿主方法的语句序列里。三者的差异集中在“选择哪个 block”和“类体里捕获怎么改写”：

- **CFR**：`StructuredDefinition.dump` 直接调用 `dumpAsInlineClass`，因此“声明”就是类体本身；`ClassFileDumperNormal` 的 INLINE_CLASS 模式不打印 `static`（`dumpableAccessFlagsInlineClass` 去掉了 `ACC_STATIC`），并打印 `class Name`（[`ClassFileDumperNormal.java:16`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/entities/classfilehelpers/ClassFileDumperNormal.java#L16)）。局部类的 `final`/`abstract` 保留；`synthetic` 字段在折叠后隐藏。
- **Vineflower**：局部类也用 `writeClass` 打印；`writeClassDefinition` 对 `LOCAL` 只允许 `abstract`/`final` 标志（Java 16 之前），会去掉 `static` 等编译器 bug 标志（[`ClassesProcessor.java:330`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassesProcessor.java#L330) 会清洗局部类允许的 flag；[`ClassWriter.java:820`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java#L820) 只是给局部类加 synthetic 注释）。声明位置由 `setLocalClassDefinition` 的合成 `VarExprent` 决定。
- **Procyon**：`LocalTypeDeclarationStatement` 包装 `TypeDeclaration`，由 `DeclareLocalClassesTransform` 插入；`MethodDeclaration.getDeclaredTypes()` 在 `JavaOutputVisitor.writeMethodBody` 里作为兜底打印。局部类的 `static` 标志不会出现在源码（`Flags` 清洗），但 `static` 方法里的局部类仍然是非静态内部类，捕获通过合成参数/字段完成。

一个共同限制：**局部类声明不能出现在表达式中**。因此匿名类可以出现在字段初始化器、`return` 表达式、实参里；局部类只能出现在 block 语句位置。三者的处理也反映了这一点：匿名类走表达式路径，局部类走语句/声明路径。

### 2.5 宿主方法不可结构化/无法定位时的回退

这是票面重点，分三种情况：

#### A. 宿主类不在输入单元

- **CFR**：仍按“输入类自己是顶层类”打印。`JavaRefTypeInstance.getShortName` 对 inner class 把 `$` 替换成 `.`（[`JavaRefTypeInstance.java:523`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/types/JavaRefTypeInstance.java#L523)），所以 `Outer$1` 被打印成 `class Outer.1`，不是合法 Java 标识符；`Outer$1Local` 打印成 `class Outer.1Local`。实验 §3.2 确认。
- **Vineflower**：打印 `class Outer$1`（合法标识符），但保留 `this$0`/`val$x` 字段和构造参数，类体里的 `Outer.this`/`access$000(this.this$0)` 在顶层类里不合法；实验 §3.2。
- **Procyon**：匿名类打印 `class Outer$1`，局部类打印 `class Local`（用 `InnerClasses.inner_name`），但 `Outer.this` 在顶层类里不合法；实验 §3.2。

结论：**只把内层 classfile 作为输入、把宿主放进 external classpath，不能恢复源码形态**。CFR 加了 `--extraclasspath` 也不改变输出；Vineflower 加 `-e=classes.jar` 也不改变；Procyon 0.6 的 CLI 帮助里没有 classpath 选项（`-cp` 是 constant pool 显示，不是 classpath），所以本次实验没有等价的“用外部宿主恢复”路径；这不等于其程序化 API 不支持，只是 CLI 不可复现。

#### B. `EnclosingMethod` 缺失/指向不存在的方法

- **CFR**：不受影响，因为它不用 `method_index`，仍以 `new`/class literal 使用点为锚（实验 §3.3，改 `goneLocal` 后输出不变）。
- **Vineflower**：`getWithKey(enclosingMethod)` 找不到时，在扫描 `new` 时把 `enclosingMethod` 重写成真实方法（[`NestedClassProcessor.java:411`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L411)）。实验 §3.3 中 `goneLocal` 仍被正确放回 `makeLocal`。
- **Procyon**：`method.resolve()` 为 null 时，`setDeclaringMethod` 仍保留未解析的 `MethodReference`，但 `checkEnclosingMethodAttributes` 不会把它加入宿主的 `declaredTypes`；结果宿主方法里没有这个 declared type，类体被丢弃，`new Local(a)` 变成对不存在类的调用（实验 §3.3）。这是 Procyon 0.6 的硬失败边界。

#### C. 宿主方法存在但反编译失败

- **Vineflower**：`ClassWrapper` 对方法失败会设置 `method.decompileError`；`ClassWriter` 的 `invokeProcessors` 写 `$VF: Couldn't be decompiled` 注释和字节码桩（[`ClassWriter.java:75`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java#L75)）；`setLocalClassDefinition` 在 `root == null` 时只加 `$VF: Couldn't set local class definition as local class statement was null` 并把 `addErrorComment` 置 true（[`NestedClassProcessor.java:961`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L961)）。实验 §3.6 的 `jsr` fixture 精确复现：宿主方法变桩，局部类体消失。
- **CFR**：`CodeAnalyser.getAnalysis` 捕获运行时异常，返回 `AnalysisResultFromException`，里面是 `StructuredFakeDecompFailure` 和注释（[`CodeAnalyser.java:166`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/CodeAnalyser.java#L166)、[`AnalysisResultFromException.java`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/AnalysisResultFromException.java)）。匿名类的 `AnonymousClassUsage` 只在成功分析时 `useNotes()`；失败时使用点不生效，类不会被内联。局部类的 sentinel 也不会生成。实验 §3.6 中 CFR 对 `jsr` 仍“结构化”了一个错误结果，所以局部类还在；真正的结构失败会更糟。
- **Procyon**：`AstMethodBodyBuilder` 对方法体异常有兜底：`createErrorBlock` 输出 `This method could not be decompiled.` 注释和原始字节码，并追加 `throw new IllegalStateException("An error occurred while decompiling this method.")`（[`AstMethodBodyBuilder.java:95`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstMethodBodyBuilder.java#L95)、[`:166`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstMethodBodyBuilder.java#L166)）。但局部类声明挂在 `MethodDeclaration.declaredTypes` 上；如果方法体为 null，`writeMethodBody` 直接打印 `;`，declaredTypes 不打印（[`JavaOutputVisitor.java:489`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/JavaOutputVisitor.java#L489)）。所以 Procyon 在宿主失败时也会丢类，只是没有 Vineflower 那样的显式注释。

#### D. 没有被引用的局部类

- **CFR**：丢类（§2.1）。
- **Vineflower**：`getDefStatement == null` → `root.getFirst()`，类体保留（§2.1，实验 §3.4）。
- **Procyon**：`firstUndeclared` 插到方法第一条语句之前，类体保留（§2.1，实验 §3.4）。

#### E. `EnclosingMethod.method_index == 0`（初始化块/字段初始化器）

JVMS 明确允许 method_index 为 0（实例/静态初始化块、字段初始化器）。三者的处理：

- **CFR**：仍以使用点为锚，局部类会被插到 `<init>`/`<clinit>` 的结构化体里；实验 §3.7 中实例初始化块/静态初始化块里的 `L`/`S` 都正确输出在构造器/静态块内。
- **Vineflower**：`ClassNode.enclosingMethod` 为 null；`checkNotFoundClasses` 尝试用 `EnclosingMethod` 补，但方法名为 null，补不上；类从当前 nested 移除后又被 `insertNestedClass` 加回外层，但 `setLocalClassDefinition` 不会调用，最后类体不打印。实验 §3.7 输出 `new InitHost$1L(this)` 但没有 `class L`，不可编译。
- **Procyon**：`setDeclaringMethod(null)` → `isLocalClass() == false`；`populateDeclaringType` 把它挂成外部类的成员类；捕获不做 closure 重写。实验 §3.7 输出成员类 `class L`/`class S`；实例初始化块里的 `new L()` 可以编译，但静态块里的 `new S()` 引用非静态成员类，不可编译。

**建议 kurisu**：把“初始化块”视为宿主方法（`<init>`/`<clinit>`）并把局部类插进对应 `Body`；不要依赖 `EnclosingMethod.method` 非空。匿名类在字段初始化器里本来就走表达式路径，不受影响。

### 2.6 与 lambda/方法引用的交叉

javac 8 的 lambda 体是宿主类里的一个合成方法（`lambda$method$0`），lambda 体里的局部类的 `EnclosingMethod` 指向这个合成方法。实验 §3.8 的 `Outer$1InLambda` 用 `javap -v` 确认：`EnclosingMethod: #... // p.Outer.lambda$lambdaAnon$0`。

这意味着：

1. **宿主方法解析必须支持“合成 lambda 方法 → 逻辑宿主方法”的映射。** Vineflower 在 `LambdaProcessor` 里把 lambda 节点挂在包含 `invokedynamic` 的方法下，并设置 `node_lambda.enclosingMethod` 为该方法（[`LambdaProcessor.java:84`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/LambdaProcessor.java#L84)）；它还会在 `ClassesProcessor` 里对匿名类清空 `enclosingMethod`，注释写明“anonymous classes inside lambdas report the outer method as the enclosing method；清掉它，稍后设成 lambda 方法”（[`ClassesProcessor.java:303`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassesProcessor.java#L303)）。但注释也标了 `FIXME`，说明这条映射并不完全可靠。
2. **局部类的声明必须能落在 lambda 体内部。** Vineflower 用 `getWrapper()` 沿 `LAMBDA` 节点向上找到宿主类 wrapper，再按 `lambda$...` 方法键找到合成方法的 `MethodWrapper`，所以 `classDef` 能插进 lambda 体（`ClassNode.getWrapper`，[`ClassesProcessor.java:707`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassesProcessor.java#L707)）。实验 §3.8 中 `class InLambda` 确实在 lambda 体内，但捕获没折叠。
3. **捕获空间变了。** lambda 体的“宿主局部变量”是 lambda 的捕获变量，而不是外层方法的原始 `LocalId`。CFR 的 `removeMethodScopedSyntheticConstructorOuterArgs` 按 `classFile.getMethodUsages()` 汇总，难以处理 lambda 体里的 `new`；Procyon 的 `RewriteLocalClassesTransform` 只收集 AST 里的 local type declaration，lambda 体被 `LambdaTransform` 内联后，局部类声明随合成方法一起丢失。三者在“lambda 体内局部类 + 捕获”上都有实际缺陷：
   - CFR：类体在 lambda 内，但构造器仍无参、`val$q` 未折叠，`new InLambda(Outer.this, q)` 与 `InLambda()` 不匹配（不可编译）；
   - Vineflower：类体在 lambda 内，但 `val$q` 字段/构造参数未折叠，构造器 `InLambda(int var2) { this.val$q = var2; }` 引用未声明字段（不可编译）；
   - Procyon：类体丢失，只剩 `new InLambda()`（不可编译）。
4. **方法引用**不产生 lambda 体方法（`is_method_reference = true`），因此不会引入“lambda 体内局部类”问题；但方法引用本身可能引用局部类的成员（如 `Local::method`），此时局部类仍必须在输入单元里，且 `MethodRef` 的 owner 是局部类，需要走与 `new` 相同的 in-unit 判定（§4）。

## 3. 失败边界与实验结果

### 3.1 实验矩阵（javac 8，整 jar 输入）

| fixture | CFR 0.152 | Vineflower 1.12.0 | Procyon 0.6.0 |
| --- | --- | --- | --- |
| 实例方法匿名类，捕获局部 + `this` + 静态字段 | 正确 | 正确 | 正确 |
| 匿名类实现接口，带捕获 | 正确 | 正确 | 正确 |
| 匿名类继承带参类 + 实例初始化块 | **错误**：初始化块里出现 `super(b);`，`b` 未定义 | 正确 | 正确 |
| 实例方法局部类，捕获局部 + `this` | 正确 | 正确 | 正确 |
| 静态方法局部类，捕获局部 | **未折叠**：保留 `val$a` 字段和构造参数（仍可编译） | 正确 | 正确 |
| 匿名类在字段/静态字段初始化器 | 正确 | 正确 | 正确 |
| 局部类在实例/静态初始化块 | 正确 | **类体丢失**：只剩 `new InitHost$1L(this)` | **降级为成员类**：静态块里的 `new S()` 不可编译 |
| 局部类在 lambda 体内，捕获 lambda 参数 | **捕获未折叠**，构造调用不匹配 | **捕获未折叠**，`val$q` 字段未声明 | **类体丢失**，`new InLambda()` 无定义 |
| 匿名类在 lambda 体内 | 匿名类正确；其内部的局部类见上一行 | 同左 | 匿名类外形在，但把 `InLambda` 的 `val$q` 字段并进了匿名类 |
| 未引用局部类 | **类被丢弃** | 类体保留（方法末尾） | 类体保留（方法开头） |
| 只输入 `Outer$1.class`，宿主不在输入 | `class Outer.1`（非法标识符） | `class Outer$1`，`Outer.this` 非法 | `class Outer$1`，`Outer.this` 非法 |
| 只输入 `Outer$1Local.class`，宿主不在输入 | `class Outer.1Local`（非法） | `class Outer$1Local`，`Outer.this` 非法 | `class Local`，`Outer.this` 非法 |
| `EnclosingMethod` 指向不存在的方法 | 不受影响，仍正确 | 回退到 `new` 所在方法，正确 | **类体丢失**，`new Local(a)` 无定义 |
| 宿主方法含 `jsr/ret`（不可结构化） | 结构化成错误代码，但局部类保留（可编译） | **宿主方法变桩 + 类体丢失**（`$VF` 注释） | 结构化成错误代码，类体保留（可编译，语义错） |

说明：`jsr/ret` fixture 用 ASM 生成，主要为了触发 Vineflower 的 `ExprProcessor` 异常；它不代表真实 javac 8 输出，但正好覆盖“宿主方法失败”路径。CFR 在这个 fixture 上没有抛异常，而是把 `jsr` 当普通跳转处理，所以它的“失败”边界更多来自 `AnalysisResultFromException` 的异常路径，而不是这个 fixture。

### 3.2 宿主缺席

只给 `Outer$1.class` 时：

- CFR：
  ```
  class Outer.1 implements Runnable {
      final /* synthetic */ int val$x;
      ...
  }
  ```
  `Outer.1` 不是合法 Java 类型名；CFR 在 `getShortName` 里把 inner class 的 `$` 替换成 `.`（[`JavaRefTypeInstance.java:523`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/bytecode/analysis/types/JavaRefTypeInstance.java#L523)）。
- Vineflower：
  ```
  class Outer$1 implements Runnable {
     Outer$1(Outer this$0, int var2, int var3) { ... }
     public void run() { ... Outer.access$000(this.this$0) ... }
  }
  ```
  名字合法，但 `this$0`/`access$000` 是合成成员，`Outer` 在输入里不存在，`Outer.this` 也不在合法上下文。
- Procyon：
  ```
  class Outer$1 implements Runnable { final /* synthetic */ int val$x; ... }
  class Local implements Callable<Integer> { ... Outer.access$000(Outer.this) ... }
  ```
  同样保留合成成员和 `Outer.this`。

加 `--extraclasspath`/`-e` 不会改变结果（实验已做）；这说明“外部 classpath 只提供类型信息，不提供宿主源码上下文”。v0.2 的 `-cp` 也只能用于类型解析/访问器内联，不能单独完成局部类还原。

### 3.3 `EnclosingMethod` 错误/缺失

把 `Outer$1Local.class` 的 `EnclosingMethod.method` 从 `makeLocal` 改成不存在的 `goneLocal`：

- CFR 输出不变（仍把 `class Local` 放在 `makeLocal` 的 `new Local()` 前）。
- Vineflower 输出不变；`computeLocalVarsAndDefinitions` 在扫描 `new` 时把 `enclosingMethod` 改回真实方法（[`NestedClassProcessor.java:411`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L411)）。
- Procyon 的 `makeLocal` 变成 `final Local l = new Local(a); return l;`，但 `class Local` 不见了。原因是 `checkEnclosingMethodAttributes` 只在 `resolvedMethod != null` 时把类型加入宿主的 `declaredTypes`（[`ClassFileReader.java:704`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/assembler/metadata/ClassFileReader.java#L704)）。

### 3.4 未引用局部类

`Unused.m()` 里声明 `class NeverUsed` 但从不实例化：

- CFR 输出只有 `System.out.println("hi");`，`NeverUsed` 消失。
- Vineflower 在 `println` 之后输出 `class NeverUsed { int v() { return 1; } }`。
- Procyon 在方法开头输出 `class NeverUsed { ... }`，然后 `println`。

这条边界说明：**“插入点”不是纯格式问题，而是“类是否存在于输出”的问题**。v0.2 如果要求 jar 级输出覆盖所有输入类，不能采用 CFR 的“无引用即丢”。

### 3.5 匿名类继承带参构造器 + 初始化块

fixture：

```java
class Base { Base(int b) {...} }
new Base(n + 1) {
    { System.out.println("init " + n); }
    public String toString() { return "v" + b + n; }
};
```

- CFR：`new Base(n + 1){ { super(b); ... } }`，`super` 出现在初始化块里且 `b` 是未定义标识符。
- Vineflower：`new Base(n + 1) { { System.out.println(...); } ... }`，正确。
- Procyon：同上，正确。

CFR 的问题来自它把匿名类构造器只当“初始化块”输出、又保留了 `super` 调用；`AnonymousClassConstructorRewriter` 只 nop 第一条 `super`，但在 `super` 之前有 `this$0`/字段赋值或初始化器提取时，`super` 可能不在它以为的位置。对 kurisu 的教训：**匿名类构造器的 `super` 调用必须与“基类实参”分开处理；基类实参只出现在 `new Base(args)`，初始化块里不能出现 `super`。**

### 3.6 宿主方法失败

ASM 生成的 `Bad.m()` 含 `jsr/ret`，并 `new Bad$1Local(5)`：

- CFR：输出 `class Local` + `Local local = new Local(5);`，但 `m()` 的 `jsr` 语义丢失，返回 null；仍可编译。
- Vineflower：
  ```
  // $VF: Couldn't set local class definition as local class statement was null
  public Object m() {
     // $VF: Couldn't be decompiled
     // java.lang.IndexOutOfBoundsException ...
  }
  ```
  局部类体没有输出，宿主方法也没有代码。
- Procyon：输出 `class Local { int v() { return 5; } }` + `new Local()`，把捕获常量折叠进方法体；可编译但语义错。

### 3.7 初始化块里的局部类

fixture：

```java
class InitHost {
    { class L { int v() { return 1; } } System.out.println(new L().v()); }
    static { class S { int v() { return 2; } } System.out.println(new S().v()); }
}
```

`javap` 确认两个类的 `EnclosingMethod` 都是 `InitHost.<init>`/`<clinit>` 但 `method_index == 0`：

- CFR：类 `L`/`S` 分别在构造器和静态块内，正确。
- Vineflower：构造器里 `new InitHost$1L(this).v()`，静态块里 `new InitHost$1S().v()`，但没有类体。
- Procyon：`class L`/`class S` 作为 `InitHost` 的成员类输出；`L` 在构造器里可用，`S` 在静态块里 `new S()` 不可编译。

### 3.8 lambda 体内的局部类/匿名类

fixture：

```java
public Runnable lambdaAnon(final int q) {
    Runnable r = () -> {
        class InLambda { int v() { return q + field; } }
        Runnable anon = new Runnable() {
            public void run() { System.out.println(new InLambda().v()); }
        };
        anon.run();
    };
    return r;
}
```

`javap -v Outer$1InLambda.class` 显示 `EnclosingMethod: p.Outer.lambda$lambdaAnon$0`。三者输出：

- CFR：
  ```java
  class InLambda {
      final /* synthetic */ int val$q;
      InLambda() { this.val$q = n; }
      int v() { return this.val$q + Outer.this.field; }
  }
  ...
  new InLambda(Outer.this, q).v();
  ```
  类体被放进了 lambda 体，但 `val$q` 没折叠、构造器无参，调用点却传两个实参，不可编译。
- Vineflower：
  ```java
  System.out.println(new InLambda(q).v());
  class InLambda {
      InLambda(int var2) { this.val$q = var2; }
      int v() { return this.val$q + Outer.this.field; }
  }
  ```
  类体在 lambda 体内，但 `val$q` 字段声明被当作 synthetic 隐藏，构造器/字段引用还在，不可编译。日志有 `Descriptor and signature parameter counts mismatch: p/Outer$1InLambda <init>(Lp/Outer;I)V`。
- Procyon：
  ```java
  final Runnable anon = new Runnable() {
      final /* synthetic */ int val$q;
      public void run() { System.out.println(new InLambda().v()); }
  };
  ```
  `class InLambda` 的类体完全消失，`new InLambda()` 无定义。

这条边界的原因是：lambda 体被内联回表达式后，局部类的“宿主方法”从合成 `lambda$...` 方法变成了 lambda 体，但捕获参数属于 lambda 体而不是外层方法；参考实现没有把这两层映射干净。kurisu 的 `Body.nested` + lambda body 嵌套模型必须在 `lambda` stage 记录 `lambda$... -> LambdaBody` 映射（§4.3）。

### 3.9 其它已知边界

- **多个构造器/多个实例化点**：CFR 的匿名类只支持一个使用点；局部类要求所有调用点实参一致（`captures.size() == 1`）。Vineflower 用交集，任何不一致都置 null 并保留字段。Procyon 以第一个实例化的实参表为 `originalArguments`，并按位置删除所有实例化的实参，存在“多个构造器/多个点捕获不同”时错删的风险。
- **构造器委托 `this(...)`**：CFR 的 `removeInnerClassOuterThis` 跳过 delegating 构造器，但要求所有非委托构造器都赋值；Procyon 的 phase one 只看构造器里的赋值，不特别处理 `this(...)`；Vineflower 用 `getMaskLocalVars` 逐构造器建掩码再合并。
- **捕获实参有副作用**：CFR 只接受 `LValueExpression`；Vineflower 只接受 `VarExprent`；Procyon 会把字段提升为可见成员并在字段初始化器求值（[`LocalClassHelper.java:264`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/LocalClassHelper.java#L264)）。后者的语义最稳。
- **没有 LVT/变量名**：三者都会退回 `varN` 或 `val$x`。只要字段/构造参数不删，输出仍可编译；如果字段被隐藏但名字没替换，就会产生未声明引用（Vineflower 在 lambda fixture 中正是这样）。
- **枚举匿名常量体**：enum constant 的 `{ ... }` 是匿名类，但它们不是方法局部/匿名类；CFR 有 `EnumClassRewriter`、Vineflower 有 `EnumProcessor`、Procyon 有 `EnumRewriterTransform`，不要和本票的恢复路径混在一起。`$SwitchMap$...` 是合成 holder，也不是源码局部类。
- **`access$` 访问器**：局部/匿名类访问宿主私有成员时，javac 8 会生成 `access$000` 静态方法。三者都要在整类/整单元分析后内联；Vineflower 有 `NestedMemberAccess`，CFR 有 `SyntheticAccessorRewriter`，Procyon 有 `RemoveHiddenMembersTransform`/`IntroduceOuterClassReferencesTransform`。v0.2 的 ClassPool 必须能跨类解析并内联这些访问器，否则局部类还原后仍会留下 `Outer.access$000(...)`。

## 4. 对 kurisu v0.2 的落点建议

kurisu v0.1 已经有意把局部/匿名类输入判为 `EmitFailed`（[`src/emit/mod.rs:30`](https://github.com/sodekim/kurisu/blob/main/src/emit/mod.rs)），并在 `nest::reject_unresolved_refs` 里拒绝 body 中的 local-like 引用（[`src/nest.rs:635`](https://github.com/sodekim/kurisu/blob/main/src/nest.rs)）。v0.2 要把这条“拒绝路径”改成“有宿主则还原、无宿主则独立回退”。

### 4.1 数据模型：新增 `NestedClass`，不要复用 `ClassDecl.inner`

建议在 `src/ir/unit.rs` 增加：

```rust
pub(crate) enum ClassKind {
    TopLevel,
    Member { host: ClassRef, inner_name: Arc<str> },
    Local { host: HostMethod, inner_name: Option<Arc<str>> },
    Anonymous { host: Option<HostMethod>, base: ClassRef },
}

pub(crate) struct HostMethod {
    pub owner: ClassRef,
    pub id: MethodId,          // host class's methods[id]
}

pub(crate) struct CaptureBinding {
    pub field: Arc<FieldInfo>, // synthetic final field in C
    pub param: u16,            // constructor parameter index in C.<init>
    pub source: CaptureSource,
}

pub(crate) enum CaptureSource {
    HostLocal(LocalId),        // val$x
    HostThis { level: u32 },   // this$k -> Outer.this
    HostField { owner: ClassRef, name: Arc<str>, desc: TypeRef },
}
```

`ClassDecl` 增加 `kind: ClassKind` 与 `captures: Vec<CaptureBinding>`；`ClassDecl.inner` 继续只放成员类，局部/匿名类放到**宿主 body 的嵌套列表**（见 4.2），不要塞进 `ClassDecl.inner`，否则 `emit::prepare_host_shell` 的成员类语义会被污染。

`Body` 增加：

```rust
pub(crate) struct Body {
    pub root: Stmt,
    pub types: TypeTable,
    pub vars: VarTable,
    pub nested: Vec<ClassDecl>,   // 局部类声明；lambda body 也可以有
}
```

`ExprKind` 增加：

```rust
LocalClass(ClassId),     // 仅作为 Stmt 用，或 Stmt::LocalClass(ClassId)
NewAnon {
    base: ClassRef,
    args: Vec<Expr>,      // 只含非捕获的基类构造实参
    class: ClassId,       // 指向 Body.nested / ClassDecl 表
},
Capture {
    index: u32,           // 指向所属 ClassDecl.captures
},
```

`Capture` 只在 nested class 的 body 里合法；它的求值空间是**宿主 body**，和现有 `ExprKind::Lambda.captures` 的约定一致（[`src/ir/body.rs`](https://github.com/sodekim/kurisu/blob/main/src/ir/body.rs) 的 `Lambda` 注释已经写明 captures 用外层 body 的变量/类型空间）。这样 `emit/render.rs` 可以复用 lambda 的 captures 替换逻辑，不需要新造一套作用域。

### 4.2 pass 顺序

建议新增一个 IR-B pass `local_class`，位置在 `passes` 之后、`emit::prepare` 之前：

1. **输入单元索引（model/ClassPool 层）**：解析每个 classfile 的 `InnerClasses` 自身 entry 与 `EnclosingMethod`，建：
   - `children[host_class] -> Vec<ClassRef>`（所有局部/匿名/成员）；
   - `host_method[(host_class, name, desc)] -> Vec<ClassRef>`；
   - `anonymous_base[C]`（第一个接口或超类）；
   - `unresolved[C]`（宿主不在单元/方法找不到）。
2. **宿主解析**：
   - 优先 `EnclosingMethod`；
   - 方法找不到/为空时，扫描宿主所有方法的 body 中的 `New(C)`、`Cast(C)`、`InstanceOf(C)`、`Const(Class(C))`，取第一个包含 `C` 的方法（Vineflower 的回退，[`NestedClassProcessor.java:411`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/rels/NestedClassProcessor.java#L411)）；
   - `method_index == 0` 时按初始化块归属映射到 `<init>`/`<clinit>`；
   - 仍找不到 → 标记 `Unhosted`，走 4.4 的独立顶层类回退。
3. **捕获绑定**：在 `nest`/`local_class` 里扫描 `C.<init>` 的入口块（IR-A 或 IR-B 均可；IR-A 的 `FieldPut`/`LocalGet` 更直接），建 `CaptureBinding`；再扫描宿主（以及 lambda body）里的 `New(C)` 实参，要求所有站点一致。`this$k` 复用现有 `ValueOp::OuterThis`/`ExprKind::OuterThis` 通路，不要新造 `this$0` 字符串匹配。
4. **类体重写**：把 `C` body 里 `FieldGet(this, capture_field)` 改成 `ExprKind::Capture{index}`；`this$k` 已经是 `OuterThis`；删除 capture 字段、构造器赋值、构造参数；构造调用点删掉对应实参。
5. **插入**：
   - 匿名类：在宿主 body 的 IR-B 里找 `New(C)` + 紧随其后的构造调用，替换成 `ExprKind::NewAnon { base, args, class }`；把 `C` 的构造器 `super` 之后的语句搬成 `C` 的 initializer 字段/`Stmt`（v0.2 可以先用一个 `ClassDecl.initializer: Option<Body>`，不要依赖实例初始化块输出）。
   - 局部类：在宿主 body 里用 Procyon 的 `findDeclarationPoint` 思路选 block：找所有引用 `C` 的语句；取最深公共 block；若引用跨兄弟分支则父 block；插在第一个引用之前。无引用时插到方法首块（Vineflower/Procyon 的做法），不要丢类。
6. **命名**：局部类用 `InnerClasses.inner_name`；匿名类不需要名字；缺失时用 `Local1`/`Anon1`。不要把 `Outer$1` 当源码名。
7. **访问器内联**：局部类 body 里的 `access$xxx(host)` 必须在第 4 步之前或之后内联成宿主字段/方法访问，否则 `Capture` 替换后仍留静态调用。复用 v0.2 的 `access$` pass；如果宿主不可解析，保留访问器调用并标记 `SugarDiverged`。

### 4.3 与现有 v0.1 模块的接口

- `src/model/nest_plan.rs`：现在 `local_or_anonymous: bool` 只用于拒绝（[`nest_plan.rs:33`](https://github.com/sodekim/kurisu/blob/main/src/model/nest_plan.rs)）。建议改成 `kind: NestKind`，并增加 `host: Option<HostMethod>`、`anonymous_base: Option<ClassRef>`、`captures`。`is_local_like` 保留为“名称启发式”用于 `access$` marker/诊断，但**不要**作为是否局部/匿名的唯一判据；以 `InnerClasses` 自身 entry + `EnclosingMethod` 为准。
- `src/model/ctx.rs`：`Ctx::enclosing` 已经返回 `EnclosingInfo { outer, name }`，但没有宿主方法；增加 `host_method(class) -> Option<HostMethod>`；v0.2 的 `ClassPool` 实现它。
- `src/nest.rs`：把 `reject_unresolved_refs` 从“任何 local-like 引用都拒绝”改为“目标在 unit 内则放行，交给 `local_class`”；`lower` 继续负责成员类的 `this$k`，新增的 capture 绑定放在 `local_class`，避免 nest 阶段依赖 IR-B 语句树。
- `src/emit/mod.rs`：删除 `if nest.local_or_anonymous { EmitFailed }` 的早退；改成 `prepare_local_or_anonymous`，在 `prepare_host_shell` 之前/之后接入。`MethodDecl.elided_params` 已经能表达“隐藏构造参数”，复用给 capture 参数（[`src/ir/unit.rs`](https://github.com/sodekim/kurisu/blob/main/src/ir/unit.rs)）。
- `src/emit/render.rs`：`render_anonymous_lambda` 已经有“把 lambda 体渲染成匿名类”的逻辑（[`render.rs:2398`](https://github.com/sodekim/kurisu/blob/main/src/emit/render.rs)）；把它抽成 `render_anon_class(base, args, class_body)`，`NewAnon` 和 tier-2 lambda 共用。`Capture` 的替换复用 lambda 的 `captures` 位置替换。
- `src/lambda.rs`：`build_lambda` 递归反编译 lambda body；在 `LambdaBody`/`Body.nested` 里保留 lambda 体内的局部类。解析宿主时，如果 `EnclosingMethod` 指向 `lambda$...`，先把该合成方法映射到 `LambdaBody`，再把局部类挂到 `LambdaBody` 的 `nested`，不要挂到外层方法。
- `src/diag.rs`：新增诊断码：
  - `LocalClassUnhosted`（宿主不在输入单元，已降级为顶层类）；
  - `LocalClassHostFailed`（宿主方法失败，类体保留但宿主占位）；
  - `CaptureDiverged`（捕获不一致，保留合成字段/参数）；
  - `AnonymousBaseAmbiguous`（多接口/多超类，按第一个接口/超类猜）。
  区分 `SugarDiverged`（可编译但源码形状不同）和 `EmitFailed`（不可编译）；类级失败预算不应因局部类回退而回升。

### 4.4 无宿主/宿主失败的回退

参考实现的回退不可直接照抄（CFR 丢类、Vineflower 丢类+注释、Procyon 丢类/降级成员）。kurisu 的契约是“输出可编译”，建议：

1. **宿主已知、方法体失败**：保留局部/匿名类体，把它作为**独立顶层类**输出，名字用二进制名（`Outer$1Local`，`$` 在 Java 标识符里合法），保留 `this$0`/`val$x` 字段与构造参数；把类体里的 `Outer.this` 改写成 `this.this$0` 或字段名。这样 jar 级输出仍有这个类，且可编译；诊断记 `LocalClassHostFailed`/`SugarDiverged`。这比“丢类”更符合 v0.2 的类级失败目标。
2. **宿主不在输入单元**：同样走独立顶层类回退；不要输出 `Outer.1` 这种非法名。若局部类名来自 `InnerClasses.inner_name`，顶层类可用 `Outer$1Local`（保持唯一），不要用 `Local`（会与同包其他类冲突）。
3. **`EnclosingMethod` 不可解析**：先按 4.2 的“扫描 `new`”回退；仍找不到再走独立顶层类。不要像 Procyon 那样把局部类降级成成员类——成员类语义（`this$0` 是否隐式、构造器是否带 outer 参数）与局部类不同，容易生成静态上下文里的非法 `new S()`。
4. **无引用局部类**：插到宿主方法首块（Procyon/Vineflower），不要丢；如果宿主方法也失败，走独立顶层类。
5. **匿名类无使用点**：匿名类没有源码声明形式，无法独立成类；只能输出一个带合成名的顶层类（`Outer$1`）并保留 `this$0`/`val$x` 字段，或者记 `EmitFailed`。建议优先顶层类，保证类覆盖；如果该类从未被实例化，它的方法仍可能被反射/序列化使用。

### 4.5 验证与 fixture

v0.2 的 T1 golden 至少覆盖：

- 实例方法/静态方法/构造器/静态初始化块里的局部类；
- 匿名类实现接口、继承类、带基类构造实参、带实例初始化块；
- 捕获 `this`、局部变量、宿主字段、多层 `this$1`；
- 多个构造器、多个实例化点、捕获不一致；
- lambda 体内局部类/匿名类、方法引用指向局部类成员；
- 未引用局部类、宿主缺失、`EnclosingMethod` 指向不存在方法、初始化块宿主（`method_index == 0`）；
- 枚举匿名常量体、`$SwitchMap` holder（确认不被误判为局部/匿名类）。

T2 应该能看到 `EmitFailed` 3,580 的大头下降；但要新增一个“局部类回退计数”，避免把“降级成顶层类”当成完全成功。重编译门（javac 8）必须包含 `Outer.java` + 所有回退顶层类，且不能有 `Outer.1`/`Outer.this`/未声明 `val$x`。

### 4.6 不要做什么

- 不要用 `$<digits>` 名字作为唯一分类依据；`InnerClasses` + `EnclosingMethod` 才是元数据。名字只用于 `access$` marker、匿名类命名兜底和诊断。
- 不要把 `this$0`/`val$x` 当普通字段输出后就算完成；那会留下合成成员和错误的构造参数，源码不可读，且 `Outer.this` 在顶层类里不可编译。
- 不要把匿名类的 `super(...)` 留在初始化块里；基类实参只属于 `new Base(args)`。
- 不要在没有宿主时输出 `Outer.1`；CFR 的这个行为是 v0.2 必须避免的。
- 不要在宿主方法失败时静默丢类；Vineflower 的注释+丢类对“类级覆盖率”是负分。

## 5. 来源

### 5.1 规范

- JVMS 8 §4.7.6 `InnerClasses`：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.6>
  - `inner_name_index == 0` ⇔ 匿名类；`outer_class_info_index == 0` ⇔ 非成员（顶层/局部/匿名）。
- JVMS 8 §4.7.7 `EnclosingMethod`：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.7>
  - `method_index` 只给宿主方法名字和类型，没有偏移；初始化块/字段初始化器时为 0。
- JLS 8 §14.3（局部类声明）、§15.9.5（匿名类）：<https://docs.oracle.com/javase/specs/jls/se8/html/jls-14.html#jls-14.3>、<https://docs.oracle.com/javase/specs/jls/se8/html/jls-15.html#jls-15.9.5>

### 5.2 CFR 0.152（`68477be`）

- 分类：`AttributeInnerClasses.java`、`InnerClassInfo.java`、`JavaRefTypeInstance.java`
- `EnclosingMethod` 的唯一使用：`ClassFile.java:806` `isInferredAnonymousStatic`
- 匿名类基类型：`ClassFile.java:1439` `getAnonymousTypeBase`
- 匿名类输出：`ClassFileDumperAnonymousInner.java`、`ConstructorInvokationAnonymousInner.java`、`AnonymousClassConstructorRewriter.java`
- `this$0` 折叠：`CodeAnalyserWholeClass.java:248` `removeInnerClassOuterThis`、`Op04StructuredStatement.java:866/884`
- 局部/匿名捕获：`Op04StructuredStatement.java:915` `removeMethodScopedSyntheticConstructorOuterArgs`、`:1014` `removeAnonymousSyntheticConstructorOuterArgs`、`InnerClassConstructorRewriter.java`
- 局部类插入：`SentinelLocalClassLValue.java`、`LocalClassScopeDiscoverImpl.java`、`StructuredDefinition.java`、`Block.java:505`
- 方法级类不参与类级 dump：`ClassFile.java:1150`
- 失败路径：`CodeAnalyser.java:166`、`AnalysisResultFromException.java`
- 源码根：<https://github.com/leibnitz27/cfr/tree/68477be3ff7171ee17ddd1a26064b9b253f1604f>

### 5.3 Vineflower 1.12.0（`b827398`）

- 分类/匿名校验/`EnclosingMethod`：`ClassesProcessor.java:160/313/358/684`、`StructEnclosingMethodAttribute.java`
- lambda 映射：`LambdaProcessor.java:84`、`ClassesProcessor.java:303`
- 局部类插入：`NestedClassProcessor.java:961` `setLocalClassDefinition`、`:974` 无引用回退、`:411` 宿主回退
- 捕获掩码：`NestedClassProcessor.java:738` `getMaskLocalVars`、`:782` `getEnclosingVarField`、`:355/426` 交集、`:514` `insertLocalVars`
- 匿名类输出：`NewExprent.java:60/329`、`ClassWriter.java:650/1175`
- 失败输出：`ClassWriter.java:75`、`NestedClassProcessor.java:961`
- 源码根：<https://github.com/Vineflower/vineflower/tree/b8273988af850e8cfb234ca08d129058502b032f>

### 5.4 Procyon 0.6.0（`05ff703`）

- `EnclosingMethod` 解析：`ClassFileReader.java:619`、`:704` `checkEnclosingMethodAttributes`
- 分类：`ClassFileReader.java:824` `populateDeclaringType`、`:979` `populateAnonymousInnerTypes`；`TypeDefinition.java:427/435`
- AST 挂载：`AstBuilder.java:644/754`
- 匿名类表达式：`AstMethodBodyBuilder.java:291/1125`、`AnonymousObjectCreationExpression.java`、`JavaOutputVisitor.java:2534`
- 局部类插入：`DeclareLocalClassesTransform.java:61/101/182/256`
- 捕获折叠：`RewriteLocalClassesTransform.java:38`、`LocalClassHelper.java:46/130`、`IntroduceOuterClassReferencesTransform.java:300`
- 初始化块：`IntroduceInitializersTransform.java:218`
- 源码根：<https://github.com/mstrobel/procyon/tree/05ff703eafbbbc6afa0484946f5a3f2c83d773bb>

### 5.5 实验材料

- 参考 jar：`corpus/t3/cfr-0.152.jar`（SHA-256 `f686e8f3…65b2`）、`corpus/t3/vineflower-1.12.0.jar`（`1dfcfe97…b9d`）、`corpus/t3/procyon-decompiler-0.6.0.jar`（`821da960…1b779`）。
- 源码 jar：见 §0.1。
- javac：Temurin 8.0.504+1（`javac 1.8.0_504`）。
- 实验命令（可复现）：
  ```sh
  javac -g -source 8 -target 8 -d classes src/p/*.java
  jar cf classes.jar -C classes .
  java -jar cfr-0.152.jar classes.jar --outputdir out/cfr
  java -jar vineflower-1.12.0.jar classes.jar out/vf       # Java 17+
  java -jar procyon-decompiler-0.6.0.jar -o out/procyon classes.jar
  ```
- `jsr/ret` fixture 用 ASM 9.7 生成，只用于触发宿主方法失败；不进入仓库。
