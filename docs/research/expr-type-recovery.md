# 表达式与类型恢复策略比较

> 票：[#4 表达式与类型恢复策略比较](https://github.com/sodekim/kurisu/issues/4)
> 状态：研究结论，作为 [#6 IR 形状](https://github.com/sodekim/kurisu/issues/6) 与 [#8 v0.1 边界](https://github.com/sodekim/kurisu/issues/8) 的输入；本文只回答 #4，不替 #6/#8 拍板。
> 来源快照：
>
> - CFR `c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a`（pom `0.153-SNAPSHOT`）
> - Procyon `fa38a90eb74deaa4906a707fc851609064ad510a`
> - Vineflower `b8273988af850e8cfb234ca08d129058502b032f`（1.12.0）
> - cafebabe `af72a820d5961cc6b1733c10a7f64b2ec28dc5bd`（0.9.0）
> - JVMS / JLS：Java SE 8 版
>
> 引用约定：`文件:行` 指上面 commit 的仓库文件；JVMS/JLS 用节号，完整链接见 §10。

---

## 0. 结论（先看这段）

**表达式恢复的共同本质**：`dup/swap/pop` 不是表达式运算，而是**操作数栈上的别名与重排**；表达式是一张 **DAG**（值可被多次消费），不是树。"`dup` 时深拷贝表达式"是错的，因为被复制的子表达式可能有副作用（`a[i]++`、`f().x++`）。三家反编译器都在不同层次上把 `dup` 归约为"同一个值被使用两次"，再决定是**内联**还是**物化成临时变量**。

**类型恢复的共同本质**：字节码只保留**声明处的源码类型**（描述符 / `Signature`）与**基本块入口的验证类型**（`StackMapTable`），中间值的源码类型必须靠推断。`StackMapTable` 的粒度是验证类型（`boolean/byte/char/short` 全部是 `int`），`LVT` 是可选调试信息且**默认不生成**。三家的差异不在"用不用帧"，而在**推断引擎的形状**：CFR 用共享类型变量 + clash 消解，Procyon 用期望/实际类型双向 worklist，Vineflower 用上下界格 + 不动点。

**给 kurisu v0.1 的推荐（一句话）**：值 DAG + 栈 SSA（`dup` 只增加引用计数）→ 只在"多次使用且非纯"时物化临时变量 → 类型用"描述符 > `Signature` > LVT/LVTT > `StackMapTable` 软约束 > 上下界格求解"的分层策略，缺 LVT 时命名 `var<slot>` 并靠帧 + 数据流补齐引用类型 → 糖还原只做**形状唯一、可判定**的几种，任何一步失败降级为显式临时变量/显式 `if`/匿名类，仍不可表达则**拒绝该方法并报错**，绝不输出不可编译的 Java。

**明确边界（摘要）**：v0.1 不还原自定义 `invokedynamic`、不做泛型类型实参推断、不还原 `try-with-resources`/`synchronized`（依赖 #9）、不处理非 javac 生成的 lambda 协议、不保证混淆/非 Java 语言的模式。详见 §8.7。

---

## 1. 研究范围与方法

只回答 #4 的五个问题：

1. 栈模拟如何生成表达式树（`dup/swap/pop` 折叠、语句边界、条件表达式、短路）；
2. 类型来源与推断（`StackMapTable`、LVT/LVTT、数据流/约束求解、缺 LVT 的策略）；
3. 常见语法糖还原（三元、字符串拼接、自动装箱、增强 `for`、数组初始化、`new + dup + invokespecial`）；
4. `invokedynamic` / lambda metafactory 的还原；
5. 三家做法与取舍。

方法：

- 通读三家源码（不是二手总结），每条结论标注文件路径与行号或方法名；
- 以 JVMS/JLS 原文定义"字节码能提供什么、不能提供什么"；
- 用 **mise 管理的 Temurin 8 (`javac 1.8.0_504`)** 实际编译一组样例，`javap -c -v` 记录 javac 8 的真实形状，避免凭记忆描述（复现脚本见附录 A）。这些形状只用于说明"输入长什么样"，不作为反编译器的权威。

不在本文范围：控制流结构化算法（#3/#7）、IR 的完整模块划分（#6）、最终能力边界（#8）、cafebabe 的缺口清单（#2）。

---

## 2. JVMS 事实底座

这一节只列后面会用到的硬约束。它们决定了"哪些类型信息是免费的、哪些必须推断"。

### 2.1 操作数栈、计算类别与 `dup` 家族

JVMS §2.11.1 Table 2.11.1-B 给出实际类型到计算类型的映射：

| 实际类型 | 计算类型 | 类别 |
| --- | --- | --- |
| `boolean`、`byte`、`char`、`short` | `int` | 1 |
| `int`、`float`、`reference`、`returnAddress` | 同名 | 1 |
| `long`、`double` | 同名 | 2 |

即：**栈上不存在 `boolean/byte/char/short` 的区别**。这是后面"为什么 `StackMapTable` 和栈模拟都给不出窄原始类型"的根源（JVMS §2.11.1，<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-2.html#jvms-2.11.1>）。

`dup` 的语义是"复制栈顶的**值**"，不是复制一条指令或一个语法表达式：

```
..., value →
..., value, value
```

`dup_x1` 插入到两个值之下，`dup_x2` 有两种形式（下面 3 个 category-1，或下面 1 个 category-2），`dup2` 复制 1 个 category-2 或 2 个 category-1，`swap` 交换两个 category-1（JVMS §6.5 `dup`/`dup_x1`/`dup_x2`/`dup2`/`dup2_x1`/`dup2_x2`/`swap`，<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-6.html#jvms-6.5.dup>）。

**推论**：反编译器必须知道栈上每个位置是 category 1 还是 2，才能正确解码 `dup2*`。这个信息只需要"类别"，不需要源码类型——三家都各自维护了一个低层类型/类别模拟（见 §3）。

`pop`/`pop2` 丢弃栈顶值。它对应源码里的"表达式语句"（`obj.m();`、`new T();`）或死代码，不能一律丢弃：被丢弃的值可能带副作用。

### 2.2 `StackMapTable`：基本块入口的验证类型

> "The intent is that a stack map frame must appear at the beginning of each basic block in a method. The stack map frame specifies the verification type of each operand stack entry and of each local variable at the start of each basic block."
> —— JVMS §4.10.1（<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.10.1>）

属性本身：可变长，`number_of_entries` + `stack_map_frame entries[]`；每个帧用 `offset_delta` 编码，第一帧隐式、由方法描述符推出；版本 ≥ 50.0 时缺失该属性等价于 `number_of_entries == 0`（JVMS §4.7.4）。

帧里的类型是**验证类型**，不是 Java 源码类型（JVMS §4.10.1.2）：

- `double/float/int/long` 对应同名验证类型；
- **`byte/char/short/boolean` 全部对应 `int`**；
- 引用类型对应 `class(N, L)`；
- 另有 `top`、`null`、`uninitializedThis`、`uninitialized(Offset)`。

因此 `StackMapTable` 能给：

- 基本块入口处**引用类型**的具体类名（合并点尤其有用）；
- `null`、未初始化对象（`new` 之后、`<init>` 之前）的身份；
- `long/double` 占两个槽位（第二个是 `top`）的边界。

不能给：

- `boolean` / `char` / `byte` / `short` 的区分；
- 局部变量名、变量作用域；
- 每个指令处的类型（只在基本块入口）；
- 对旧版本（≤ 50.0）文件的绝对可信性：Oracle 的兼容性说明指出 50.0 在栈映射不一致时会回退到类型推断验证器，51.0 起不会（JVMS §4.7.4 引用的 JSR 202 说明；CFR 在源码注释里也引用了这段并明确表示"不能盲信"——`cfr/src/org/benf/cfr/reader/entities/attributes/AttributeStackMapTable.java:15-38`）。

cafebabe 0.9.0 完整解析了帧结构，暴露 `VerificationType`（含 `Object { class_name }`、`Uninitialized { code_offset }`）与五种 `StackMapEntry`（`cafebabe/src/attributes.rs:37-72`），所以 v0.1 拿得到这些信息；缺的是"如何用"。

### 2.3 `LocalVariableTable` / `LocalVariableTypeTable`

`LocalVariableTable`（LVT）是**可选**调试属性：

> "It may be used by debuggers to determine the value of a given local variable during the execution of a method."
> —— JVMS §4.7.13

每条记录是 `(start_pc, length, name_index, descriptor_index, index)`：一个**槽位 + PC 区间**上的名字和描述符。注意三点：

1. 它是**区间**，不是"一个变量一条记录"；槽位复用会产生多条记录（不同区间），反编译器必须先做变量分裂（SSA）再谈命名。
2. 描述符是**声明类型**，可以是值的超类型（`Object o = "x"` 的 LVT 是 `Ljava/lang/Object;`）。这对输出有利（照抄声明类型即可编译），对推断是"上界"而非"精确类型"。
3. 它是可选的，且 javac **默认不生成**（见 §2.5）。

`LocalVariableTypeTable`（LVTT）与 LVT 平行，但存的是**签名**（`Signature` 语法）而不是描述符：

> "The LocalVariableTypeTable attribute differs from the LocalVariableTable attribute in that it provides signature information rather than descriptor information. This difference is only significant for variables whose type uses a type variable or parameterized type. Such variables will appear in both tables, while variables of other types will appear only in LocalVariableTable."
> —— JVMS §4.7.14

所以 LVTT **不覆盖所有变量**：只有泛型/类型变量的变量才出现。它的价值是给 `List<Integer>` 这类擦除后只剩 `List` 的变量补上类型实参。

### 2.4 `Signature`

`Signature` 属性出现在 class / field / method 上，记录类签名、方法签名或字段签名，"whose declaration in the Java programming language uses type variables or parameterized types"（JVMS §4.7.9）。关键一句：

> "Oracle's Java Virtual Machine implementation does not check the well-formedness of Signature attributes during class loading or linking."

即：**签名可能是坏的**（混淆器、非 javac 编译器），解析失败必须能降级到擦除类型，而不是 panic。签名文法见 JVMS §4.7.9.1。

### 2.5 `invokedynamic` 与 `LambdaMetafactory`

`invokedynamic` 的操作数是一个 call site specifier：bootstrap 方法句柄 + 方法类型 + 静态参数。解析时 JVM 调用 bootstrap，得到 `CallSite`（JVMS §6.5 `invokedynamic`，<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-6.html#jvms-6.5.invokedynamic>）。

Java 8 的 lambda / 方法引用由 `java.lang.invoke.LambdaMetafactory` 作为 bootstrap 实现。它的 javadoc 明确了两件事：

- 行为 `MethodHandle` 可以比接口方法**多出参数**，这些是 **captured parameters**，由 `invokedynamic` 的调用点参数提供；
- 链接期还有一个 **instantiated method type**，用于在调用时检查参数/返回值（泛型实例化后的类型）。

`metafactory` 的签名是：

```java
CallSite metafactory(MethodHandles.Lookup caller, String invokedName, MethodType invokedType,
                     MethodType samMethodType, MethodHandle implMethod, MethodType instantiatedMethodType)
```

（Java SE 8 `LambdaMetafactory` javadoc，<https://docs.oracle.com/javase/8/docs/api/java/lang/invoke/LambdaMetafactory.html>）

本地 javac 8 实测的 bootstrap 参数正好是 `samMethodType`、`implMethod`、`instantiatedMethodType` 三项（附录 A.9）：

```
BootstrapMethods:
  0: #99 invokestatic java/lang/invoke/LambdaMetafactory.metafactory:(...)
    Method arguments:
      #100 ()V
      #101 invokestatic Shapes.lambda$lambda$0:(Ljava/lang/String;)V
      #100 ()V
```

而捕获的 `String` 出现在 **indy 的描述符** `(Ljava/lang/String;)Ljava/lang/Runnable;` 里，不在 `samMethodType` 里。还原算法必须同时读这两处。

### 2.6 javac 8 的默认产物：缺 LVT 是常态

`javac` 的 `-g` 文档：

> "Generates all debugging information, including local variables. By default, only line number and source file information is generated."
> —— Java SE 8 `javac` 文档（<https://docs.oracle.com/javase/8/docs/technotes/tools/windows/javac.html>）

`-parameters` 才把形参名写进 `MethodParameters`，默认关闭（同上）。本地实测（附录 A）：`-g` 编译有 13 处 LVT、1 处 LVTT；默认编译 LVT/LVTT 均为 0，但 `StackMapTable` 仍有 4 处（分支合并点必需）。

**结论**：v0.1 不能把"有 LVT"当作前提。缺 LVT 时 CFR/Vineflower 只能退化为 `var<slot>`（CFR 的 `VariableNamerDefault` 就是 `"var" + ident`，`cfr/src/org/benf/cfr/reader/bytecode/analysis/variables/VariableNamerDefault.java:23-27`；Vineflower 是 `"var" + index`，`vineflower/src/org/jetbrains/java/decompiler/main/collectors/VarNamesCollector.java:27-29`），Procyon 会按类型/使用语义猜名但没有源码名（§4.5）。

### 2.7 类型来源汇总

| 来源 | 精度 | 覆盖 | 可信度 | 备注 |
| --- | --- | --- | --- | --- |
| 成员描述符（字段/方法/接口方法/`NameAndType`） | 源码声明类型（原始类型可区分 `Z/B/C/S`） | 所有声明与调用点 | 高（JVM 链接时校验） | 擦除后的类型，无泛型实参 |
| `LDC` / `checkcast` / `new` / `anewarray` / `multianewarray` | 常量/显式类型 | 逐指令 | 高 | 数组维度信息完整 |
| `invokedynamic` 描述符 + bootstrap 参数 | 调用点与 SAM/impl 的精确类型 | 逐调用点 | 高 | lambda 的关键 |
| `Signature`（class/field/method） | 泛型声明 | 仅泛型声明 | 中（JVM 不校验） | 解析失败须降级 |
| LVT | 声明类型 + 名字 + 区间 | 仅 `-g` 编译 | 中高（编译器写的） | 可能是值的超类型 |
| LVTT | 泛型签名 | 仅泛型变量 | 中高 | 只覆盖泛型变量 |
| `StackMapTable` | **验证类型** | 仅基本块入口 | 中（≤50 可不可信） | `int` 吃掉四种窄原始类型 |
| 数据流/约束求解 | 推断类型 | 其余全部 | 低（需验证） | 必须能降级 |

---

## 3. 表达式重建：栈、别名与语句边界

### 3.1 关键事实：`dup` 是别名，不是运算

考虑附录 A.1 的 `x = a[i]++`（javac 8）：

```
0: aload_0        // a
1: iload_1        // i
2: dup2           // a, i, a, i
3: iaload         // a, i, a[i]
4: dup_x2         // a[i], a, i, a[i]
5: iconst_1
6: iadd           // a[i], a, i, a[i]+1
7: iastore        // a[i]
8: istore_2       // x = a[i]
```

这里同一个 `a[i]` 值被用了两次：一次作为 `iastore` 的旧值参与加法，一次作为 `x` 的右值。**两次求值不能都展开成 `a[i]`**——第二次必须在 `iastore` 之前求。正确形态是：

```
t = a[i];        // 一次求值
a[i] = t + 1;
x = t;           // 或直接 x = a[i]++（糖）
```

也就是说，`dup_x2` 的还原不是"把 `a[i]` 写两遍"，而是"建立别名，必要时物化"。三家在这一点上一致，只是机制不同。

### 3.2 CFR：`StackEntry` 身份 + 使用计数 + 逐指令语句

**栈模型**：`StackSim` 是不可变链表，每个节点持有一个 `StackEntryHolder`；`StackEntry` 有唯一 id、`StackType`（类别）、一个 `StackSSALabel` 和一个 `InferredJavaType`（`cfr/src/org/benf/cfr/reader/bytecode/analysis/stack/StackEntry.java:28-46`）。

`dup` 的 `StackDelta` 是"消耗栈顶、产出两个同类型"（`OperationFactoryDup.java:15-20`），`StackSim.getChange` 用产出的两个 `StackEntryHolder` 建立两个新值；合并（分支汇合）时 `StackEntry.mergeWith` 把 id 集合并集、使用计数相加（`StackEntry.java:56-65`）。所以一个值在汇合后可以对应多个来源，仍然是一个"值"。

**逐指令语句**：`Op02WithProcessedDataAndRefs.getStatement()` 把每条指令翻译成语句。`dup` 家族直接展开成一串对栈 SSA 标号的赋值：

```java
case DUP: {
    Statement s1 = new AssignmentSimple(loc, getStackLValue(0), getStackRValue(0));
    Statement s2 = new AssignmentSimple(loc, getStackLValue(1), getStackRValue(0));
    return new CompoundStatement(loc, s1, s2);
}
```

（`cfr/src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op02WithProcessedDataAndRefs.java:1323-1332`；`dup_x1`/`dup_x2`/`dup2*` 在 1334-1425，`swap` 在 1318-1322，`pop`/`pop2` 在 1433-1445。）

`POP` 变成 `ExpressionStatement(getStackRValue(0))`，即保留求值、丢弃结果（`:1433-1445`）——这是"表达式语句"的来源。

**折叠**：随后一串 Op03 重写（`LValueProp`、`DupAssigns`、`InlineDeAssigner`、`CondenseConditionals`…）。真正决定"内联还是留临时变量"的是 `StackSSALabel.collectLValueAssignments`：

```java
if (getNumberOfCreators() == 1) {
    if ((rhsAssigned.isSimple() || stackEntry.getUsageCount() == 1)) {
        lValueAssigmentCollector.collect(this, statementContainer, rhsAssigned);
    } else if (stackEntry.getUsageCount() > 1) {
        lValueAssigmentCollector.collectMultiUse(...);
    }
}
```

（`cfr/src/org/benf/cfr/reader/bytecode/analysis/parse/lvalue/StackSSALabel.java:92-102`）

以及 `LValueAssignmentAndAliasCondenser.checkPostConditions` 的黑名单逻辑：使用次数 > 1 且右值"不简单"时，禁止内联，避免把有副作用/昂贵的表达式复制两遍（`cfr/src/org/benf/cfr/reader/bytecode/analysis/parse/utils/LValueAssignmentAndAliasCondenser.java:313-337`，注释里给了 `s0=THING; s1=s0; s2=s1; s3=s1; ...` 的反例）。

**语句边界**：CFR 的边界是"逐指令生成，然后靠重写收敛"。`CodeAnalyser` 的流水线是 Op01（解码）→ Op02（逐指令语句 + 栈信息）→ Op03（基本块 + 重写）→ Op04（结构化）（`cfr/src/org/benf/cfr/reader/bytecode/CodeAnalyser.java:167-239`）。优点是每条指令都有明确位置、错误容易定位；代价是重写 pass 多、顺序敏感。

### 3.3 Procyon：`StackSlot` 定义-使用 + 按需物化 + 合并 DUP 临时变量

**栈模型**：`AstBuilder` 把字节码转成 `ByteCode[]`，每条指令有 `stackBefore`（`StackSlot[]`）。`StackSlot` = `(FrameValue value, ByteCode[] definitions, Variable loadFrom)`（`procyon/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/AstBuilder.java:3915-3955`）。栈上值不是表达式，而是"由哪些指令定义、必要时从哪个临时变量读"。

`createModifiedStack` 对 `dup*` 的处理是**复制栈槽引用**（`AstBuilder.java:2551-2640`）：`dup` 把同一 `FrameValue`/`definitions` 放到两个槽位，不复制表达式。`FrameValue` 只表达验证级别（`Integer/Float/Long/Double/Reference/Null/Uninitialized`，`procyon/.../assembler/ir/FrameValue.java:26-40`），由 `StackMappingVisitor` 在解码时算出。

**物化**：当一个栈值需要跨指令存活（被后续指令读取），`AstBuilder` 为它生成临时 `Variable`，发出 `Store`/`Load`；`stackBefore` 记录 `loadFrom`。DUP 会产生多个临时变量，随后有一个专门 pass：

```java
// Try to use a single temporary variable instead of several, if possible (especially useful for DUP).
```

（`AstBuilder.java:2396`，实现见 2396-2510：要求每个临时变量恰好一次 store、一次 load，才合并成一个。）

**折叠/内联**：`Inlining` 阶段做变量内联与 copy propagation，`canInline` 的规则很干脆：

```java
return aggressive ? notFromMetadata(variable) : variable.isGenerated();
```

（`procyon/.../decompiler/ast/Inlining.java:627-629`）

即：**正常模式只内联编译器生成的临时变量，不动 LVT 里有名字的源码变量**。这保住了可读性（`int x = a + b; return x;` 不会变成 `return a + b;`），也让"哪些是栈临时值"成为一条硬边界。

**语句边界**：`AstBuilder` 为每条指令产生一个 AST `Expression`（`Store`/`Load`/`IfTrue`/`InvokeSpecial`/…），放进 `Block` 的 body；`GotoRemoval`、`Inlining`、`LoopsAndConditions` 再把它们变成 `Loop`/`Condition` 等结构节点（`procyon/.../decompiler/ast/AstCode.java:250-310` 列出虚拟 opcode；`LoopsAndConditions.java` 负责条件/循环）。最终 Java 语句形态由 `AstMethodBodyBuilder` 决定。

**取舍**：Procyon 的栈模型最"省"——只为真正跨指令存活的槽位建临时变量；但 `AstBuilder` 里 DUP/临时变量的合并在 4800 行的单文件里，逻辑相当密集。

### 3.4 Vineflower：每次 push 都落成栈变量 + 两遍化简

**栈模型**：`ExprProcessor` 维护 `ListStack<Exprent>`，但**每次 push 都先发一条赋值**：

```java
int varindex = VarExprent.STACK_BASE + stack.size();
VarExprent var = new VarExprent(varindex, ..., varProcessor);
var.setStack(true);
exprlist.add(new AssignmentExprent(var, exprent, null));
stack.push(var.copy());
```

（`vineflower/src/org/jetbrains/java/decompiler/modules/decompiler/ExprProcessor.java:619-628`）

所以栈里放的是**栈变量引用**，不是任意表达式。`dup` 因此变成"把同一个栈变量再 push 一次"：

```java
case opc_dup:
  pushEx(stack, exprlist, stack.getByOffset(-1).copy());
  break;
```

（`ExprProcessor.java:519-521`；`dup_x1`/`dup_x2`/`dup2*` 用 `insertByOffsetEx` 重排并新建栈变量，`:630-648`。）

**折叠**：`StackVarsProcessor.simplifyStackVars` 基于 SSA（`SSAUConstructorSparseEx`）把栈变量替换回表达式，并用 live set 校验（`StackVarsProcessor.java`）。它对 `dup` 有专门说明：

```java
// To handle stacks created by some duplicated bytecode (dup, dup_x2, etc.) better, we run the
// simplification algorithm in 2 passes.
// The first pass is the classic algorithm, and the second pass is a more aggressive one that allows
// some slightly unsafe operations, such as simplifying across variables.
```

（`StackVarsProcessor.java:164-168`）

第二遍是"尽力而为"：只要第一遍在某个节点上有改动，就取消该节点后续的第二遍，避免制造错误（`:200-212`）。这是三家里对 `dup` 最诚实的处理：**先保守，再激进，激进要有兜底**。

**语句边界**：Vineflower 是"先结构、后表达式"——`MethodProcessor.codeToJava` 先建 CFG，再 `DomHelper.parseGraph` 得到 `RootStatement`（结构化语句树），然后才 `ExprProcessor.processStatement` 往基本块里填表达式（`vineflower/src/org/jetbrains/java/decompiler/main/rels/MethodProcessor.java:98-260`）。语句边界由结构化阶段决定，表达式只是"填进去"，所以它不需要 CFR 那样从逐指令语句重写回结构化形态。

### 3.5 三种"语句边界"定义对比

| | CFR | Procyon | Vineflower |
| --- | --- | --- | --- |
| 初始单位 | 每条指令一条语句（`Op02…getStatement`） | 每条指令一个 AST `Expression` | 每条 push 一条 `AssignmentExprent` 到栈变量 |
| 结构在哪步 | 之后用 Op03/Op04 重写并结构化 | 之后用 `GotoRemoval`/`LoopsAndConditions` 结构化 | **先**结构化（`DomHelper`），再填表达式 |
| 最终边界由谁定 | 重写 pass 收敛 | `AstMethodBodyBuilder` + 内联 | 栈变量化简 + `VarVersionsProcessor` |
| 主要风险 | pass 多、顺序敏感 | 临时变量合并/内联规则密集 | 两遍化简的"激进"分支可能出错 |

**结论**：三家都**不在解析时**决定语句边界，而是先保留细粒度信息，再用一个化简阶段收敛。kurisu 应该照这个结构做 IR，而不是在栈模拟时直接拼 Java 语句。

### 3.6 条件表达式与短路

**三元**：三家的触发形状一致——`if (c) v = a; else v = b;`（或两个 `return`），且两支只有一条赋值/返回、没有其他语句。

- CFR：`CondenseConditionals` 把 `if/else` 的两个赋值合成 `TernaryExpression`（`cfr/.../op3rewriters/CondenseConditionals.java:302`；另有 239、396 处理嵌套条件）。`ConditionalRewriter` 先把前向 `if` 规范化（`ConditionalRewriter.java:52-73`）。
- Procyon：`AstOptimizer` 的 `SimplifyTernaryOperator` 步骤，匹配 `IfTrue` + 两个分支的 `Store`/`Return`，并做布尔特化：`a ? true : b` → `a || b`，`a ? b : false` → `a && b`，`a ? true : false` → `a`，`a ? false : true` → `!a`（`AstOptimizer.java:2031-2160`，注释里直接列出这六条等价式）。
- Vineflower：`IfHelper.collapseTernary`，处理"两个 if 都跳向同一对目标"的菱形，并把条件合并成 `TERNARY` 函数式（`vineflower/.../decompiler/IfHelper.java:420-510`）；开关是 `IFernflowerPreferences.TERNARY_CONDITIONS`（`IfHelper.java:95`）。

**短路**：`&&`/`||` 在字节码里是**两条条件跳转**，不是一条指令。

- CFR：`CondenseConditionals` 把相邻 `if` 合并为 `BoolOp.AND/OR`（`CondenseConditionals.java:16-31` 的注释给出 `if (c1) … if (c2) …` 的合并规则），并在 `BooleanOperation` 上做求值顺序/副作用检查。
- Procyon：`AstOptimizer` 显式匹配"短路的第二条 `IfTrue` 只被第一条引用"，然后造 `LogicalAnd`/`LogicalOr`（`AstOptimizer.java:1700-1760`，注释 `// Try to match short circuit operators`）。
- Vineflower：`IfHelper` 在合并相邻条件时直接造 `BOOLEAN_AND`/`BOOLEAN_OR`（`IfHelper.java:190`、`:250`、`:338`）。

**共同前提**：第二条条件只能从第一条的某个分支到达（单一前驱/单一引用）；否则不能合并，因为原始代码可能不是短路语义。附录 A.7 的 `a && b` 正是 `ifeq` + `ifeq` + `iconst_1/0` 的形状，合并后还要把 `iconst_1/0` 折叠掉。

**注意**：`&`/`|`（非短路）和 `&&`/`||` 在字节码上都可能是"先算两个值再 `iand`/`ior`"，区别在于**是否有控制流**。只看 `iand` 不能判定源码是 `&` 还是 `&&`；有分支才可能是短路。这条规则要写进规格，避免把 `&` 误还原成 `&&`（或反之）改变语义（`&` 两侧一定求值，`&&` 可能跳过）。

---

## 4. 类型来源与推断

### 4.1 三种类型模型

| | CFR | Procyon | Vineflower |
| --- | --- | --- | --- |
| 类型变量 | `InferredJavaType`，多个表达式/LValue **共享同一实例**，类型变化在共享点传播 | 每个 `Expression` 有 `inferredType` + `expectedType` | 每个变量版本（`VarVersionPair`）有 `lowerBounds`/`upperBounds` |
| 冲突处理 | 检测 clash → 尝试消解（共同父类/泛型绑定），失败则拆分生命周期 | 期望类型覆盖/校验，必要时插 cast | 上下界格求 meet/join，冲突报 validation |
| 求解方式 | 随重写增量更新（"type changing boundaries 处新建实例"） | 依赖图 + worklist，直到不动点；环用"忽略单次 load 依赖"打破 | 逐表达式迭代到不动点（`while (!processVarTypes(graph))`） |
| 精度 | 较高（保留泛型绑定尝试） | 高（双向传播） | 高（专门的整数/字符格） |

### 4.2 CFR：共享类型变量 + clash

`InferredJavaType` 的类注释就是设计说明：

> "Multiple expressions / lvalues will have pointers to a single instance of this - at type changing boundaries, we will explicitly create a new one. … we know that c is appropriate to be passed directly to a char function (i.e. a char). So we can update the type which is held by c=b=a=94."

（`cfr/src/org/benf/cfr/reader/bytecode/analysis/types/discovery/InferredJavaType.java:30-44`）

也就是说，`a = 94; b = a; c = b; charFunction(c)` 这样的链条共享一个类型变量，使用点反推定义点。遇到冲突（同一变量既要当 `char` 又要当 `int`）时，`IJTInternal_Clash` 收集候选类型并尝试消解（数组维度、共同父类、泛型参数），失败则交给 `--recovertypeclash` 的"拆分生命周期"策略（`InferredJavaType.java:111-240`；选项定义见 `util/getopt/OptionsImpl.java:448-450`；在失败重试阶梯的第一级 `recover0` 中，检测到 liveness clash 就启用，见 `CodeAnalyser.java:99-108`、`:162`、`:196-220`）。

这套设计的优点是**不需要显式的约束求解器**：类型信息挂在表达式上，重写时随手传播；缺点是"共享"意味着一个错误的使用点会污染整条链，必须靠 clash 检测兜底。

### 4.3 Procyon：期望类型 / 实际类型双向 worklist

`TypeAnalysis` 为每个表达式建依赖（`ExpressionToInfer`），然后：

```java
while (numberOfExpressionsAlreadyInferred < _allExpressions.size()) {
    for (final ExpressionToInfer e : _allExpressions) {
        if (!e.done && dependenciesKnown(e) && singleLoadResolved(e)) {
            runInference(e.expression);
            e.done = true;
        }
    }
    if (noProgress) { /* 忽略单次 load 依赖，或基于部分信息赋值 */ }
    inferTypesForVariables(...);
}
```

（`procyon/.../decompiler/ast/TypeAnalysis.java:345-420`）

关键设计：

- **双向**：`runInference` 同时用 `expectedType`（来自调用参数、返回值、字段类型、数组元素类型）向下约束子表达式，用 `inferredType` 向上汇总；
- **单次 load 变量**（`_singleLoadVariables`）是"临时值"的识别器：一个变量只被 load 一次，就可以把定义处的类型直接给它；
- **环**：`ignoreSingleLoadDependencies` → `assignVariableTypesBasedOnPartialInformation`，两级降级，最后 `verifyResults()` 兜底把 `null` 类型设成 `Object`（`TypeAnalysis.java:393-420`、`:422-500`）；
- **LVT/LVTT 决定是否信任元数据**：

```java
ta._preserveMetadataTypes = localVariableTable != null;
ta._preserveMetadataGenericTypes = localVariableTypeTable != null;
```

（`TypeAnalysis.java:89-90`；`shouldResetVariableType` 在 `:640-680`）

即：**没有 LVT 时，元数据里的变量类型可以被推断结果覆盖**（`reset` 会清掉 `fromMetadata` 的类型）；有 LVT 时保留声明类型。这是对"缺 LVT"最直接的回答：不是"没有名字"，而是"连类型也不再权威"。

`MethodReader` 负责把 LVT/LVTT 读成 `VariableDefinition`，并对没有元数据的变量把 scope 设为 `[-1,-1]`（`procyon/.../assembler/metadata/MethodReader.java:84-155`）。

### 4.4 Vineflower：上下界格 + 不动点

`VarTypeProcessor` 为每个变量版本维护 `lowerBounds` 和 `upperBounds`：

```java
while (!processVarTypes(graph)) {
  // 迭代到没有类型变化
}
```

（`vineflower/.../modules/decompiler/vars/VarTypeProcessor.java:42-46`）

`checkTypeExpr` 对每种表达式产生约束：常量给出下界、`VarExprent` 的使用给出上界、`i2c`/`i2b` 等给出更窄的下界/上界，最后取 `min`/`max`（`VarTypeProcessor.java:124-260`）。数据类型有专门的格，源码注释画得很清楚：

```
//                                  TOP
//                                   |
//                                  int
//                                 /   \
//                              char   short
//                               \    /   |
//                                \  /   byte
//                              shortchar  |
//                                  |     /
//                               bytechar
//                                   |
//                                  BOT
```

（`vineflower/src/org/jetbrains/java/decompiler/struct/gen/VarType.java:292-311`；对象格在同文件 313-330）

这个格解决了一个 CFR/Procyon 都不显式建模的问题：**`char` 和 `int` 的歧义**。`byte`/`short`/`char` 在栈上都是 `int`，但源码里 `char c = 'a'` 和 `int i = 'a'` 是不同的；Vineflower 用 `bytechar`/`shortchar` 这类中间类型表示"暂时分不清"，等使用点足够多再收敛。

`higherInLatticeThan`/`meet` 定义在 `VarType.java:348-480`。

### 4.5 缺 LVT 时三家的策略

| | 名字 | 类型 | 作用域 |
| --- | --- | --- | --- |
| CFR | `var<slot>`（`VariableNamerDefault`） | 描述符 + 使用点推断 + clash 消解；无 LVT 时更依赖使用点 | SSA + 重写决定 |
| Procyon | 语义化命名：优先用写入的字段名/来源参数名/类型名（`list`、`ex`、`array`…），见 `NameVariables.generateNameForVariable`/`getNameForType0`（`procyon/.../languages/java/ast/NameVariables.java:249-352`、`:517-578`） | **不保留元数据类型**（`_preserveMetadataTypes=false`），完全由 `TypeAnalysis` 推断 | 单次 load/生成变量决定 |
| Vineflower | `var<slot>`（`VarNamesCollector`） | 上下界格，LVT 只作为上下界的一部分 | `VarVersionsProcessor` 合并同版本变量 |

三家的共同点：**缺 LVT 时没有源码变量名，类型一定依赖推断**；差别在命名与信任度。CFR/Vineflower 退化为 `var<slot>`；Procyon 仍按类型/使用语义猜名，但不保留元数据类型。Procyon 最激进（不信元数据），Vineflower 最保守（用格保证不会推出矛盾类型），CFR 居中（共享类型变量 + clash 拆分）。

### 4.6 可编译性：声明类型 + cast

反编译器的类型不是"越准越好"，而是"**声明类型必须能覆盖所有赋值，使用点必须能通过 javac**"。三家的做法：

- CFR：`InferredJavaType.useAsWithoutCasting` 在返回值/参数等"类型确定点"反向强制类型（`Op02WithProcessedDataAndRefs.java:1309-1315`），冲突时插入 `CastExpression`；
- Procyon：`TypeAnalysis` 设置 `expectedType`，`AstMethodBodyBuilder` 在实参类型不匹配时插 cast：

```java
if (isCastRequired(pType, aType, true)) {
    arguments.set(i, new CastExpression(_astBuilder.convertType(pType, options), argument));
}
```

（`procyon/.../languages/java/ast/AstMethodBodyBuilder.java:1290-1315`）

- Vineflower：`BoundCheckHelper`/`VarType` 的 `castType` 与 `InvocationExprent.appendParamList` 里的参数适配；类型格保证 `meet` 存在，实在不行走 cast。

**推荐**：kurisu 把"声明类型"与"使用类型"分开存：`upper`（声明/使用要求）与 `lower`（定义给出），求解时优先选满足 `lower ≤ T ≤ upper` 的最具体 `T`；不满足时在**使用点**插 cast（保持声明类型接近源码），而不是把变量类型放宽成 `Object`。这样输出更可读，也更容易通过 javac。

---

## 5. 语法糖还原

下面每种糖给出：javac 8 的真实形状（附录 A）→ 三家的触发条件 → 取舍。

### 5.1 三元

形状（附录 A.6）：

```
iload_0; ifeq L; aload_1; goto M; L: aload_2; M: areturn
```

或赋值版：`if (c) v = a; else v = b;`。

| | 触发 | 保守点 |
| --- | --- | --- |
| CFR | `CondenseConditionals`：两支各一条赋值/返回，且没有其他语句 | 会检查副作用/求值顺序；不满足就保留 `if` |
| Procyon | `SimplifyTernaryOperator`：`IfTrue` + 两个分支的 `Store`/`Return`，标签引用计数为 1 | 布尔特化六条规则，避免生成 `c ? true : b` |
| Vineflower | `IfHelper.collapseTernary`：两个 if 的四个目标成对相同 | 开关可关；嵌套条件可能不合并 |

**建议**：只做"钻石形 + 两支单语句"，其余保留 `if`。不要为了好看把 `if/else` 强行套三元——三元里不能放语句，且会改变求值顺序的可读性。

### 5.2 短路

见 §3.6。补充：合并后要把 `iconst_1/0` + `goto` 的布尔物化消掉，否则会得到 `(a && b) ? true : false` 之类的中间形态。Procyon 的布尔特化（`a ? true : false` → `a`）正是干这个的（`AstOptimizer.java:2100-2160`）。

### 5.3 字符串拼接

Java 8 的形状（附录 A.3）是 `StringBuilder` 链：

```
new StringBuilder; dup; invokespecial <init>; append...; toString
```

| | 触发 | 说明 |
| --- | --- | --- |
| CFR | `StringBuilderRewriter`：`toString()` 的接收者是 `StringBuilder`/`StringBuffer`，向前追溯 `append` 链 | 同时支持 Java 9+ 的 `makeConcatWithConstants`/`makeConcat`（`StringBuilderRewriter.java:39-70`） |
| Procyon | `IntroduceStringConcatenationTransform`：匹配 `StringBuilder` 的 `append` 链与 `toString`，或 `StringConcatFactory` 的 `makeConcat*`（`procyon/.../languages/java/ast/transforms/IntroduceStringConcatenationTransform.java:1-60`） | 识别 `StringBuilder` 链并折叠 |
| Vineflower | `ConcatenationHelper.simplifyStringConcat`：`toString`/`makeConcat*`，处理 recipe 与常量 | 还处理 `"" + x` 的强制字符串化（`ConcatenationHelper.java:70-110`） |

**注意**：`+` 的语义是"从左到右、每步 `String.valueOf`"，而且 `null` 会变成 `"null"`。折叠时必须保留**左结合**与操作数顺序；遇到 `StringBuilder.append(char[])` 等重载要按描述符区分。Java 8 范围内不需要 `makeConcatWithConstants`（9+），但保留识别不亏。

### 5.4 自动装箱 / 拆箱

形状（附录 A.4）：`Integer.valueOf(I)` / `Integer.intValue()`。

| | 机制 |
| --- | --- |
| CFR | `BoxingHelper` 维护 `valueOf`/`xxxValue` 白名单，`PrimitiveBoxingRewriter` 在表达式重写时去掉包装（`cfr/.../op4rewriters/util/BoxingHelper.java:19-56`） |
| Procyon | `AstCode.Box`/`Unbox` 虚拟节点，`TypeAnalysis` 的 `inferTypeForBoxing` 传播（`AstCode.java:305-315`） |
| Vineflower | `InvocationExprent.isBoxingCall` + `canIgnoreBoxing`，在打印参数时省略 `valueOf`/`xxxValue`（`InvocationExprent.java:1194-1222`） |

**坑**：CFR 的 `BoxingHelper` 白名单只有 `Boolean/Byte/Short/Integer/Long/Double`，**没有 `Float`/`Character`**（`BoxingHelper.java:19-38`）。因此 `Character.valueOf('a')`、`Float.valueOf(1f)` 不会被这条路径去掉。这不是"三家都这样"，而是 CFR 的具体缺口；kurisu 应该按 `java.lang.{Boolean,Byte,Short,Character,Integer,Long,Float,Double}.valueOf` 全量建表。

**建议**：只在"包装值立即被拆箱/参与运算/作为原始类型实参"时去掉；`Object o = 1;` 必须保留 `Integer.valueOf(1)`（或至少保留装箱语义），因为去掉后类型变了。判断依据是使用点的 `expectedType`。

### 5.5 增强 `for`

两种形状（附录 A.5）：

- 数组：`astore` 数组副本 → `arraylength` → 索引循环 → `iaload`；
- 集合：`iterator()` → `hasNext()` → `next()`（可能带 `checkcast` + `intValue()`）。

| | 触发 | 安全检查 |
| --- | --- | --- |
| CFR | `IterLoopRewriter`：数组模式与迭代器模式分别匹配 | 注释明确"only safe if NEITHER index / bound / array are assigned to inside the loop"，并自嘲测试很脆弱（`cfr/.../op3rewriters/IterLoopRewriter.java:42-60`） |
| Procyon | `ConvertLoopsTransform` 的 `ForEachStatement` | 用 `DefiniteAssignmentAnalysis` 确认数组/索引在循环体内**确定未赋值**（`ConvertLoopsTransform.java:750-800`） |
| Vineflower | `MergeHelper.matchForEach` | 检查 `iterator()` 接收者、`hasNext/next` 形态，或数组 `arraylength` + 索引形态；显式排除 `java/util/stream`（`vineflower/.../decompiler/MergeHelper.java:588-830`） |

**建议**：v0.1 只做"规范形状 + 循环体内不写被遍历对象/索引/迭代器"的版本；任何不确定就保留显式循环。增强 for 是"好看"而非"必要"，不值得为它冒语义风险。

### 5.6 数组初始化

形状（附录 A.8）：`newarray`/`anewarray` + 一串 `dup; index; value; xastore`。

| | 触发 |
| --- | --- |
| CFR | `AnonymousArray.resugarAnonymousArray`：`array = new T[n]` 后跟连续的 `array[i] = v`，且数组只在此处使用（`cfr/.../op3rewriters/AnonymousArray.java:27-60`） |
| Procyon | `TransformArrayInitializers`：匹配 `Store newArray` + 连续 `StoreElement`，全部元素都被初始化才输出 `InitArray`（`AstOptimizer.java:2679-2790`） |
| Vineflower | `SimplifyExprentsHelper.isArrayInitializer`/`addArrayInitializer`：识别连续赋值并填 `lstArrayElements`（`SimplifyExprentsHelper.java:242-365`） |

**注意**：`new int[3]`（不给元素）和 `new int[]{1,2,3}` 是两种源码形态；只有"所有元素都按 0..n-1 顺序赋值且无其他使用"才能还原成后者。嵌套数组要递归。

### 5.7 `new + dup + invokespecial`

形状（附录 A.10 匿名类）：

```
new T; dup; <args>; invokespecial T.<init>; ...
```

`dup` 的作用是让 `<init>` 消费一个引用、另一个引用留给后续使用。

| | 触发 |
| --- | --- |
| CFR | `CreationCollector.collectCreation/collectConstruction` + `CondenseConstruction`：`lvalue = new T` 与 `lvalue.<init>(...)` 在同一处、且 `lvalue` 只有一个创建点（`cfr/.../parse/utils/CreationCollector.java:74-160`） |
| Procyon | `TransformObjectInitializers`：`Store v = new T` 紧跟 `InvokeSpecial <init>(v, ...)`，且 `v` 只被这样使用 → `InitObject`（`AstOptimizer.java:2534-2572`） |
| Vineflower | `SimplifyExprentsHelper.isConstructorInvocationRemote`：从 `var = new T` 向后找 `<init>`，中途变量未被使用才合并（`SimplifyExprentsHelper.java:868-900`） |

**注意**：`new` 与 `<init>` 之间可以插入参数求值（`new T(f())` 的 `f()` 在 `dup` 之后、`invokespecial` 之前），所以不能要求两条指令相邻；但必须保证中间没有**使用该未初始化引用**的指令（JVM 验证规则保证这一点）。`uninitialized(Offset)` 验证类型正是用来跟踪这个身份的（§2.2）。

### 5.8 自增/复合赋值（与 `dup` 直接相关）

`x++` / `a[i]++` / `o.f++` 的形状见附录 A.1/A.2：`dup`/`dup_x1`/`dup_x2`/`dup2` + 读 + 加 + 写。

| | 机制 |
| --- | --- |
| CFR | `ArithmeticPostMutationOperation`/`ArithmeticPreMutationOperation`/`AssignmentPreMutation`（`cfr/.../parse/expression/`） |
| Procyon | `AstOptimizer.introducePreIncrementOptimization` + `AstCode.PreIncrement/PostIncrement`（`AstOptimizer.java:72`、`AstCode.java:300-310`） |
| Vineflower | `PPandMMHelper`（`MethodProcessor.java:242-250` 调用 `findPPandMM`） |

**建议**：v0.1 可以先输出 `t = a[i]; a[i] = t + 1; x = t;`（可编译、语义正确），把 `++` 作为**可选美化**放到后面。不要为了还原 `++` 而在折叠阶段复制 `a[i]`。

---

## 6. `invokedynamic` 与 lambda

### 6.1 还原所需的信息

一个 `invokedynamic` 调用点提供：

1. call site 描述符（含捕获参数的类型）；
2. bootstrap 方法句柄（类 + 方法名 + 描述符）；
3. 静态 bootstrap 参数（`MethodType`、`MethodHandle`、`Class`、常量）。

对 `LambdaMetafactory.metafactory`，参数是 `(samMethodType, implMethod, instantiatedMethodType)`；`altMetafactory` 在末尾追加 `flags` 以及可选的 markers/bridges（javadoc，§2.4）。

还原步骤（三家一致）：

1. 确认 bootstrap 是 `java/lang/invoke/LambdaMetafactory` 的 `metafactory`/`altMetafactory`；
2. 取 `implMethod`：若是本类的 synthetic 方法 `lambda$...`，反编译其方法体作为 lambda 体；否则是方法引用（`T::m`）；
3. 把 indy 的调用点参数作为**捕获值**，绑定到 impl 方法的前若干个参数；
4. `samMethodType`/`instantiatedMethodType` 决定 lambda 形参类型与返回类型；
5. `altMetafactory` 的 markers 决定交集类型/`Serializable`，bridges 决定桥接方法。

### 6.2 CFR

- 分派只看 **bootstrap 方法名**：`DynamicInvokeType.lookup(methodRef.getName())`（`Op02WithProcessedDataAndRefs.java:405`；`DynamicInvokeType.java:3-26`）。**没有校验声明类**，所以任何名为 `metafactory` 的自定义 bootstrap 都会被误判。这是一个可以明确规避的缺陷。
- 先造 `DynamicInvokation` 表达式（bootstrap + 捕获参数），再由 Op04 的 `LambdaRewriter` 处理：
  - 解析 impl 方法，要求 `ACC_SYNTHETIC`，`lambdaMethod.getAnalysis()` 递归反编译方法体，把捕获值作为替换参数、形参作为 lambda 参数（`cfr/.../op4rewriters/LambdaRewriter.java:172-380`）；
  - 无法解析/递归 → `LambdaExpressionFallback`（输出方法引用或降级形态），递归用 `CannotDelambaException` 兜底（`:340-370`）；
  - 重载歧义时给 lambda 形参加显式类型：`couldBeAmbiguous`（`:187-229`）。
- `altMetafactory` 的 flags/markers/bridges 解析在 `buildInvokeDynamicAltMetaFactoryArgs`（`Op02WithProcessedDataAndRefs.java:552-640`）。

### 6.3 Procyon

`InlineLambdasOptimization`（`AstOptimizer.java:3488-3610`）要求：

- bootstrap 声明类型是 `java/lang/invoke/LambdaMetafactory`，名字 `metafactory`/`altMetafactory`；
- bootstrap 参数 ≥ 3 且第 2 个是 `MethodHandle`；
- 目标方法可解析、**有 body 且是 synthetic**；
- 在函数式接口上按调用点方法名找唯一的抽象、非 static、非 default 方法作为 SAM。

然后在当前方法上下文里反编译目标方法体，构造 `Lambda` 节点，把捕获参数绑定到 lambda 参数（`:3560-3660`）。**方法引用**走另一条路径（`resolvedMethod == null || !isSynthetic` 时不内联，保留调用点，由 Java AST 层输出 `::`）。

### 6.4 Vineflower

在**类级预处理**阶段完成：`LambdaProcessor.processClass` 扫描所有方法的 `invokedynamic`，找到 bootstrap 是 `LambdaMetafactory.metafactory|altMetafactory` 的调用点，为每个调用点创建一个合成的 `ClassNode`（`type == LAMBDA`），记录 `(content_method_handle, lambda_class_name, lambda_method_name, lambda_method_descriptor)`（`vineflower/.../main/rels/LambdaProcessor.java:23-96`）。随后反编译这个合成类的"方法"作为 lambda 体，输出时由 `ClassWriter.classLambdaToJava` 渲染（`NewExprent.java:403-405`）。

- 优点：与类结构解耦，lambda 体可以正常走完整反编译流程；
- 缺点：需要虚构一个类节点，和"单 class 输入"的模型有张力；对方法引用/桥接/序列化的处理分散在多个类里。

### 6.5 对比与坑

| | 识别依据 | lambda 体 | 方法引用 | 兜底 |
| --- | --- | --- | --- | --- |
| CFR | bootstrap **方法名** | 递归反编译 synthetic 方法并内联 | `LambdaExpressionFallback` | 保留 `DynamicInvokation`（不可编译）+ 注释 |
| Procyon | 声明类 + 方法名 + 参数形状 | 反编译 synthetic 方法体，构造 `Lambda` | 不内联，输出 `::` | 保留 indy（不可编译） |
| Vineflower | 声明类 + 方法名 | 合成类节点 + 方法体 | `is_method_reference` 分支 | 保留 indy + 注释 |

**坑**：

1. **捕获顺序**：`implMethod` 若是实例方法，第一个参数是接收者；捕获值从第 0 或第 1 个参数开始，取决于 `implMethod` 的引用类型（`INVOKE_VIRTUAL/INTERFACE/SPECIAL` vs `INVOKE_STATIC`）。CFR 用 `instance` 布尔处理（`LambdaRewriter.java:300-320`）。
2. **`instantiatedMethodType` 与 `samMethodType` 不同**：泛型接口 `Predicate<String>` 的 SAM 是 `(Object)Z`，`instantiatedMethodType` 是 `(String)Z`。lambda 形参类型应取后者，否则会输出 `(Object s) -> ...` 或需要 cast。
3. **重载歧义**：`foo(() -> ...)` 可能匹配多个重载，必须给 lambda 形参显式类型（CFR 的 `couldBeAmbiguous`）。
4. **递归 lambda**：直接/间接递归的 `lambda$` 方法不能内联，必须有 fallback。
5. **`altMetafactory` 的 markers/bridges**：`Serializable` 会变成交集类型 `(Runnable & Serializable)`；v0.1 可以只解析、输出时忽略 marker（会丢语义但可编译），或输出交集 cast。
6. **非 javac 的 lambda 协议**（Kotlin/Scala/RetroLambda/脱糖库）不在 `LambdaMetafactory` 形状内，必须走"未知 bootstrap → 不还原"分支。

---

## 7. 三家总对比

| 维度 | CFR | Procyon | Vineflower |
| --- | --- | --- | --- |
| 总体路线 | 逐指令语句 + 大量 Op03/Op04 重写 | 字节码 → 通用 AST + 优化管线 + 独立类型分析 | 先结构化 CFG，再填表达式 |
| 栈模型 | `StackSim` + `StackEntry` 身份 + 使用计数 | `StackSlot` 定义-使用 + 按需临时变量 | 每次 push 落栈变量 + SSA 化简 |
| `dup` 折叠 | 别名 + 使用计数；`usage>1 && !simple` 禁止内联 | 临时变量合并（一对一 store/load 才合并） | 两遍化简，第二遍"略不安全" |
| 类型来源 | 共享 `InferredJavaType` + clash | 期望/实际类型 worklist + LVT 开关 | 上下界格 + 不动点 |
| `StackMapTable` | 解析但**无消费者**（`AttributeFactory.java:67` 构造，全仓库无 `getStackMapFrames` 调用） | **不解析**（`MetadataReader` 无该 case，落 `BlobAttribute`，`:345-350`） | **不解析**（`StructGeneralAttribute` 未注册，`StructGeneralAttribute.java:34-80`） |
| 泛型 | `Signature` + `GenericTypeBinder` | `Signature` + `TypeReference` | `Signature` + `GenericType` |
| 字符串拼接 | SB/SBUF + `makeConcat*` | SB 链 | SB/SBUF + `makeConcat*` |
| 装箱 | `BoxingHelper`（缺 Float/Character） | `Box`/`Unbox` 节点 | `isBoxingCall` |
| 增强 for | 数组 + 迭代器，带安全检查 | 数组 + 迭代器，带 definite assignment | 数组 + 迭代器，带安全检查 |
| 数组初始化 | 有 | 有 | 有 |
| lambda | 方法名分派 + 内联 + fallback | 声明类 + synthetic + 内联 | 类级合成节点 |
| 输出质量取向 | 高（大量启发式兜底） | 高（保守内联，保留源码变量） | 高（严格 validation） |
| 主要代价 | pass 多、代码量大、顺序敏感；失败后用 10 级重试阶梯放宽选项（`CodeAnalyser.java:196-220`） | 巨型 `AstOptimizer`/`AstBuilder`，规则密集 | 多轮 SSA/validation，性能与复杂度高 |
| 值得借鉴 | 使用计数内联规则；类型 clash 拆分；lambda 歧义处理 | 只内联生成变量；按需物化；definite assignment | 先结构后表达式；上下界格；两遍化简的兜底 |

**取舍的本质**：

- CFR 把复杂度放在**重写规则**上，换来对畸形输入的容忍度；
- Procyon 把复杂度放在**优化管线**上，换来干净的"临时变量 → 表达式"模型；
- Vineflower 把复杂度放在**不变量/验证**上，换来"每一步都可检查"的稳健性。

对 kurisu 这种从零开始、要能解释每个决策的 Rust 项目，**Vineflower 的"先结构后表达式 + 不变量"最适合做骨架，CFR 的"使用计数内联规则"和 Procyon 的"只内联生成变量"最适合做策略**。

---

## 8. kurisu v0.1 推荐策略

前提（来自 #1）：单 `.class`、Java 8（major 52）、cafebabe 解析、栈模拟 + CFG 结构化、javac 8 可重编译、运行时零 JVM 依赖、结构化失败回退 `goto`。

### 8.1 IR 与不变量

**值 DAG + 栈 SSA**：

```rust
struct ValueArena { values: Vec<Value> }

struct Value {
    op: ValueOp,          // Const | LocalGet | FieldGet | ArrayLoad | Invoke | New | Cast | BinOp | ...
    args: SmallVec<[ValueId; 3]>,
    ty: TypeVarId,        // 指向类型变量
    bci: u32,             // 原始字节码偏移，便于诊断/排序
    effects: EffectMask,  // PURE | MAY_THROW | WRITES | CALLS
}
```

不变量：

1. 栈上只放 `ValueId`；`dup*`/`swap`/`pop*` 只改栈形状与 `uses` 计数，**不创建表达式副本**。
2. 每个 `Value` 的 `uses` 是静态计数；`uses == 0` 且 `effects == PURE` 的值可删；`uses == 0` 且非纯 → 变成 `ExprStmt`。
3. `LocalGet` 读的是 SSA 版本（`LocalId { slot, version }`），不是可变槽位；phi 用 `Value::Phi` 表示（汇合点）。
4. 语句 = 有副作用的操作 + 控制转移；纯值不单独成句。
5. 每个 `Value` 的 `bci` 保留，用于稳定排序与错误定位（cafebabe 的 opcode 带绝对偏移，正好用上）。

这套 IR 让 `dup` 的还原变成"后面那个消费者是否允许内联"的问题，而不是"怎么复制一棵树"。

### 8.2 pass 顺序

```
1. parse (cafebabe) → 指令序列 + 异常表 + 属性
2. CFG（指令级：分支目标、异常边、handler 入口）
3. 栈模拟（在汇合点按帧/栈形状合并；dup/swap/pop 只改别名）→ Value DAG
4. 局部变量 SSA（按 slot 分裂，phi 在汇合点）
5. 结构控制流（#3/#7 的算法）→ if/loop/switch/try 骨架
6. 语句形成 + 折叠（§8.3）
7. 粗类型求解（描述符/LVT/帧）→ 供糖判断使用
8. 糖还原（§8.5）
9. 细类型求解 + cast 插入（§8.4）→ 固定点，最多 N 轮
10. 局部变量声明/命名/作用域（LVT 优先，否则 var<slot>）
11. 输出 + javac 8 验证（#12）
```

栈模拟必须在 CFG 之后：分支汇合点的操作数栈要合并（`StackMapTable` 帧正好给出入口形状），否则 `dup` 的别名关系会在汇合处断裂。三家都是先建 CFG 再填栈/表达式（Procyon 的 `StackMappingVisitor` 按 CFG 走；Vineflower 先 `ControlFlowGraph` 再 `ExprProcessor`；CFR 在 Op02 里边发现边建图）。

第 7/9 步分开是刻意的：糖还原需要"元素类型/参数类型"这类粗类型，而最终可编译性需要窄类型（`char`/`boolean`）与 cast。三家其实都这么干（Procyon 的 `AstBuilder` 先给 `FrameValue` 类型，`TypeAnalysis` 后补；Vineflower 在每轮简化后重跑 `VarTypeProcessor`；CFR 的类型变量随重写更新）。

### 8.3 折叠规则

对一个 `Value v`，当它的消费者要把它写进语句时：

```
inline(v) 当且仅当：
  uses(v) == 1
  或 (effects(v) == PURE 且 cost(v) <= INLINE_COST_LIMIT)
且 move_is_legal(v, def_bci, use_bci)

否则 materialize(v)：在 v 的定义点生成
  t<k> = <v>
并把所有 uses 替换为 LocalGet(t<k>)
```

`move_is_legal` 的 v0.1 保守版：

- 同一基本块内；且
- 定义点到使用点之间没有**可能写 v 读取的位置**的语句（调用、字段写、数组写、`monitor`）；且
- 不跨越异常处理边界（`try` 的入口/出口）。

`INLINE_COST_LIMIT` 只用来避免把 `a.b().c().d()` 复制成两份；v0.1 可以设得很小（比如只允许常量、局部变量、字段读）。

**为什么照抄 CFR 的 `usage > 1 && !simple` 规则**：它同时覆盖了两个失败模式——(a) 把有副作用的表达式复制两遍（错），(b) 把昂贵表达式复制两遍（丑/慢）。CFR 的 `checkPostConditions` 注释给出了经典反例（`s0=THING; s1=s0; ...`），值得直接写进规格（`LValueAssignmentAndAliasCondenser.java:313-337`）。

**为什么只内联"生成变量"（Procyon 规则）**：LVT 里有名字的变量是源码变量，内联会丢可读性。kurisu 用 `LocalId` 的 `origin: Source | Synthetic` 区分：`Source` 变量永不内联，只做重命名/合并；`Synthetic`（栈临时、编译器生成的槽位）才参与折叠。

**自增**：先物化（`t = a[i]; a[i] = t + 1; x = t;`），再在糖阶段尝试 `x = a[i]++`。不要在折叠阶段复制 `a[i]`。

### 8.4 类型求解

**分层来源与优先级**（高 → 低）：

1. 描述符（成员引用、`LDC`、`checkcast`、`new`、`anewarray`、indy 描述符/参数）；
2. `Signature`（class/field/method/LVTT），解析失败即丢弃该签名；
3. LVT 描述符（作为 `upper` 与名字来源）；
4. `StackMapTable`（作为 `upper` 的**软约束**，只用于引用类型/`null`/`uninitialized`）；
5. 数据流/上下界求解。

**类型变量**：每个 SSA 版本一个 `TypeVar`，带 `lower: Type`（定义给出）和 `upper: Type`（使用/声明要求）。求解：

```
if lower <= upper:   T = lower                     // 取最具体
elif upper is known: T = upper; cast at uses      // 放宽声明，使用点 cast
else:                T = LUB;   cast at uses      // 兜底
```

为什么用上下界而不是 CFR 的共享类型变量：

- 上下界直接对应用户可验证的条件（声明类型必须覆盖所有赋值、使用点必须匹配），不需要"clash 拆分生命周期"这种重写级操作；
- Vineflower 已经证明它在 Java 8 范围内可行（`VarTypeProcessor` + `VarType` 格）；
- Rust 里实现成 `HashMap<TypeVarId, Bounds>` + 工作队列，比图上的 union-find 更直观。

**窄原始类型**（最关键）：

- `boolean`：值被用于条件跳转、`if`/`while` 条件、`&&`/`||` 操作数、`Z` 类型的参数/返回/字段 → `boolean`；否则 `int`。
- `char`/`byte`/`short`：只有当描述符/LVT/`checkcast`/`i2c`/`i2b`/`i2s` 明确给出，或使用点（参数、字段、返回）要求时，才用窄类型；否则 `int` + 使用点 cast。
- `long`/`double`：注意槽位占 2，SSA 分裂时不要创建 `slot+1` 的伪变量。

**`StackMapTable` 的使用方式**（v0.1 明确建议）：

- 在基本块入口把帧的 locals/stack 作为该点活跃值的 `upper` 候选；
- 只接受引用类型、`null`、`uninitialized`；`int` 不入库（会污染窄类型判断）；
- 与描述符/LVT 冲突时丢弃帧，记一条诊断；
- 帧缺失/解析失败不致命。

这条建议的依据：帧的覆盖范围只有基本块入口（JVMS §4.10.1），粒度是验证类型（§4.10.1.2），而 CFR 明确"不能盲信"（`AttributeStackMapTable.java:15-38`）；同时 Procyon/Vineflower 根本不用它也能工作——所以**它是锦上添花，不是地基**。

**缺 LVT 时**：

- 名字：`var<slot>`；同一 slot 的不同 SSA 版本加后缀（`var2`、`var2_1`）；参数用 `p0..pn` 或 `arg0..`（保持一致即可）。
- 类型：完全走 §8.4 的分层策略；`StackMapTable` 在这里价值最大（引用类型），其次是推断。
- 源码变量不内联（无 LVT 就没有"源码变量"概念，只有 SSA 版本，可以更激进地内联）。

**cast 插入**：在使用点插，不在定义点插。理由：定义点插 cast 会让变量声明变宽（`Object o = (String) x` 不如 `String s = x` 可读），而使用点插 cast 只影响必要处。Procyon 就是在实参处插（`AstMethodBodyBuilder.java:1290-1315`）。

### 8.5 糖还原清单（v0.1）

| 糖 | 做 | 触发条件 | 失败降级 |
| --- | --- | --- | --- |
| 三元 | ✅ | 钻石形、两支单赋值/返回、无额外语句 | 保留 `if/else` |
| 短路 `&&`/`||` | ✅ | 第二条条件的唯一前驱是第一条的某个分支 | 保留嵌套 `if` |
| 字符串拼接 | ✅ | `StringBuilder` 链完整（`new`→`<init>`→`append*`→`toString`） | 保留显式 `StringBuilder` |
| 装箱/拆箱 | ✅ | `valueOf`/`xxxValue` 且使用点允许原始/包装类型 | 保留显式调用 |
| 增强 for（数组） | ✅ | 规范形状 + 循环体内不写数组/索引 | 保留索引循环 |
| 增强 for（集合） | ✅ | 规范形状 + 不写迭代器/集合 | 保留显式迭代器 |
| 数组初始化 | ✅ | 连续 `0..n-1` 赋值、数组无其他使用 | 保留 `new T[n]` + 逐元素赋值 |
| `new + <init>` | ✅ | 同一未初始化值的 `new` 与 `<init>`，中间无使用 | 保留 `new T()` + 单独构造调用 |
| `x++`/`a[i]++`/`o.f++` | ⚠️ 可选 | 物化形态完整、无副作用冲突 | 保留 `t = ...; ... = t + 1` |
| `synchronized` | ❌（#9） | — | 保留 monitor 序列 → **不可编译**，必须报错或 #9 实现 |
| `try-with-resources` | ❌（#9） | — | 保留 try/finally 展开 |
| 字符串 `switch` | ❌ | — | 保留 `$SwitchMap` 形态（通常不可编译）→ 报错 |
| 枚举 `switch` | ❌ | — | 同上 |

**"✅"的含义**：形状判定不依赖全局推断，失败时能安全退回；**不是**"必须做得漂亮"。

### 8.6 lambda

**v0.1 做**：

1. 只识别 `java/lang/invoke/LambdaMetafactory` 的 `metafactory`/`altMetafactory`（校验声明类，不学 CFR 只看方法名）；
2. 读 `samMethodType`、`implMethod`、`instantiatedMethodType`；
3. `implMethod` 是本类 synthetic `lambda$...` → 反编译其方法体，作为 lambda 体；捕获值按 indy 描述符绑定；
4. 否则输出方法引用 `T::m`（若形状匹配）；
5. `altMetafactory`：解析 flags/markers；`Serializable` 用交集类型或忽略 marker（记录诊断）。

**v0.1 不做**：

- 非 `LambdaMetafactory` 的 indy（Kotlin/Scala/RetroLambda/字符串拼接 9+ 以外的自定义 bootstrap）；
- 递归 lambda 的内联（用 fallback：保留对 synthetic 方法的调用 + 注释）；
- 桥接方法的语义还原（保留方法，输出 `@Override` 桥接或忽略）。

**兜底**：raw `invokedynamic` 不是合法 Java 8 源码。所以 lambda 的 fallback **不能是 goto**，只能是：

- (a) 匿名内部类实现函数式接口，方法体调用 `lambda$...`（总是可编译，语义接近）；
- (b) 如果连 SAM 都解析不出 → 拒绝该方法并报错。

推荐 (a)：它把"不可表达"变成"可编译但啰嗦"，符合 v0.1"保证可重编译"的目标。

### 8.7 明确边界（v0.1 不做 / 降级）

**表达式层**：

- 不还原 `a ? b : c` 之外的复杂条件表达式（嵌套三元只在形状明确时做）；
- 不把 `&`/`|` 还原成 `&&`/`||`（反之亦然）——除非有控制流证据；
- 不还原 `assert`（`AssertionError` 模式，交给后续版本）；
- 不还原 `switch` 表达式（Java 14+，超出 8）；
- 不还原 `try-with-resources`、`synchronized`、`finally` 的重复代码（#9）。

**类型层**：

- 不做泛型类型实参推断（只照抄 `Signature`；`new ArrayList<>()` 输出 `new ArrayList()` 或原始类型 + cast）；
- 不做交集类型推断（`Serializable` marker 除外）；
- 不推断 `char`/`byte`/`short` 的精确窄化，除非有描述符/使用点证据；
- 不做跨方法的类型传播（单 class 输入，但被调用方可能不在输入里）；
- 不处理 `MethodParameters`（默认没有；有则用作参数名，属于可选增强）。

**indy 层**：见 §8.6。

**非 javac 产物**：混淆器、Kotlin/Scala、脱糖库、AOP 生成的 class 都不保证；遇到未知模式走"降级/报错"，不猜。

**降级阶梯**（写进规格）：

```
首选形态（糖）
  → 显式但等价（临时变量、显式 if、显式迭代器、显式 StringBuilder、匿名类）
    → 结构回退（goto，仅控制流）
      → 拒绝（报错 + 诊断，绝不输出不可编译的 Java）
```

`goto` 只能救控制流，救不了表达式/类型。这个区分必须在规格里写清楚，否则"保证可重编译"会变成"保证输出点什么"。

### 8.8 验证

- 每个方法输出后跑 `javac --release 8`（或 mise 的 JDK 8）编译；失败即视为 bug，附上 class 文件与输出。
- 对同一批 class，用 CFR/Vineflower 的输出做**人工对照**（不要求字节级一致，只对照结构/类型/糖）。
- 差分测试语料：javac 8 编译的样例（附录 A 的形状）+ 真实 jar（后续）。
- 关键不变量用 debug assert 固化：`uses` 计数一致、SSA 支配关系、类型上下界、每条语句可编译。

### 8.9 与 #6 / #8 的接口

- **#6（IR）**：本文建议的最小 IR 是 `ValueArena + Stack + LocalId(slot, version) + Stmt`；类型变量独立于值（`TypeVarId`），便于第 6/8 步分阶段求解。模块边界建议 `parse → stack_ssa → cfg → structure → fold → types → sugar → emit`，每步输入输出都是可序列化的 IR（便于 dump/测试）。
- **#8（边界）**：本文 §8.5/§8.7 是**输入**不是最终结论；#8 需要决定：`synchronized`/`try-with-resources` 是否进 v0.1、`x++` 是否做、`switch` 字符串是否做。这些决定会反过来影响 §8.2 的 pass 顺序（例如 try-with-resources 需要在结构阶段保留资源变量信息）。

---

## 9. 遗留风险与待验证

1. **`StackMapTable` 的真实价值**：本文建议"软约束"，但没有量化"有帧 vs 无帧"对输出可读性的影响。需要在 cafebabe 语料（#2）上做 A/B：只用描述符+推断 vs 加帧。
2. **上下界求解的收敛性**：Vineflower 用不动点 + validation；kurisu 若在每轮糖还原后重跑，需要证明不会震荡（或限制轮数 + 稳定排序）。
3. **`char`/`boolean` 的输出正确性**：`int` + cast 的策略能编译，但可能改变重载选择（`f(int)` vs `f(char)`）。需要在语料上统计这种风险，必要时在调用点按描述符强制窄类型。
4. **LVT 的区间与 SSA 的对应**：槽位复用 + 区间重叠时，如何把 LVT 记录映射到 SSA 版本，本文只给了原则（按区间包含关系），没有给算法。
5. **lambda 的匿名类兜底**：匿名类要求 SAM 可访问、捕获变量 effectively final；在 Java 8 里对 `this`/局部变量的处理与 lambda 不同，需要验证。
6. **字符串拼接的操作数顺序**：`StringBuilder.append` 链的求值顺序与 `+` 的左结合一致，但 `append(char[])`/`append(Object)` 的重载选择可能改变输出；需要按描述符而不是按值类型选择。
7. **Procyon/CFR 的版本漂移**：本文基于固定 commit；这两者仍在更新，具体行为可能变化（Vineflower 1.12.0 相对稳定）。

---

## 10. 来源

### 规范

- JVMS SE 8 §2.11.1（计算类型表 2.11.1-B）：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-2.html#jvms-2.11.1>
- JVMS SE 8 §4.7.4（`StackMapTable`）：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.4>
- JVMS SE 8 §4.7.9 / §4.7.9.1（`Signature` / 签名文法）：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.9>
- JVMS SE 8 §4.7.13（`LocalVariableTable`）：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.13>
- JVMS SE 8 §4.7.14（`LocalVariableTypeTable`）：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.14>
- JVMS SE 8 §4.10.1（类型检查验证；"帧必须出现在每个基本块开头"）：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.10.1>
- JVMS SE 8 §4.10.1.2（验证类型系统；`byte/char/short/boolean` → `int`）：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.10.1.2>
- JVMS SE 8 §6.5 `dup`/`dup_x1`/`dup_x2`/`dup2`/`swap`/`pop`：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-6.html#jvms-6.5.dup>
- JVMS SE 8 §6.5 `invokedynamic`：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-6.html#jvms-6.5.invokedynamic>
- JLS SE 8 §5.1.7/§5.1.8（装箱/拆箱）、§14.14.2（增强 for）、§15.18.1（字符串拼接）、§15.23/§15.24（`&&`/`||`）、§15.25（三元）：<https://docs.oracle.com/javase/specs/jls/se8/html/jls-15.html>
- Java SE 8 `LambdaMetafactory` javadoc：<https://docs.oracle.com/javase/8/docs/api/java/lang/invoke/LambdaMetafactory.html>
- Java SE 8 `javac` 文档（`-g`、`-parameters`）：<https://docs.oracle.com/javase/8/docs/technotes/tools/windows/javac.html>

### CFR（`c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a`）

- `src/org/benf/cfr/reader/bytecode/CodeAnalyser.java`（Op01→Op04 流水线）
- `src/org/benf/cfr/reader/bytecode/analysis/opgraph/Op02WithProcessedDataAndRefs.java`（逐指令语句、`dup*`/`pop*`、`buildInvokeDynamic`）
- `src/org/benf/cfr/reader/bytecode/analysis/stack/{StackSim,StackEntry,StackEntryHolder}.java`
- `src/org/benf/cfr/reader/bytecode/analysis/parse/lvalue/StackSSALabel.java`
- `src/org/benf/cfr/reader/bytecode/analysis/parse/utils/LValueAssignmentAndAliasCondenser.java`
- `src/org/benf/cfr/reader/bytecode/analysis/parse/utils/CreationCollector.java`
- `src/org/benf/cfr/reader/bytecode/analysis/opgraph/op3rewriters/{CondenseConditionals,ConditionalRewriter,DupAssigns,InlineDeAssigner,IterLoopRewriter,AnonymousArray}.java`
- `src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/{LambdaRewriter,PrimitiveBoxingRewriter}.java`
- `src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/util/BoxingHelper.java`
- `src/org/benf/cfr/reader/bytecode/analysis/parse/rewriters/StringBuilderRewriter.java`
- `src/org/benf/cfr/reader/bytecode/analysis/types/discovery/InferredJavaType.java`
- `src/org/benf/cfr/reader/bytecode/analysis/types/DynamicInvokeType.java`
- `src/org/benf/cfr/reader/entities/attributes/AttributeStackMapTable.java`
- `src/org/benf/cfr/reader/entityfactories/AttributeFactory.java`
- `src/org/benf/cfr/reader/util/getopt/OptionsImpl.java`（`recovertypeclash`）
- `src/org/benf/cfr/reader/bytecode/analysis/variables/VariableNamerDefault.java`

### Procyon（`fa38a90eb74deaa4906a707fc851609064ad510a`）

- `Procyon.CompilerTools/src/main/java/com/strobel/decompiler/ast/AstBuilder.java`（`StackSlot`、DUP 临时变量合并、`createModifiedStack`）
- `.../decompiler/ast/AstOptimizer.java`（`TransformObjectInitializers`、`TransformArrayInitializers`、`SimplifyTernaryOperator`、短路匹配、`InlineLambdas`）
- `.../decompiler/ast/Inlining.java`（`canInline`、copy propagation）
- `.../decompiler/ast/TypeAnalysis.java`（依赖图、worklist、LVT/LVTT 开关）
- `.../decompiler/ast/LoopsAndConditions.java`
- `.../decompiler/ast/AstCode.java`
- `.../decompiler/languages/java/ast/AstMethodBodyBuilder.java`（cast 插入、lambda、`InitObject`）
- `.../decompiler/languages/java/ast/transforms/ConvertLoopsTransform.java`（增强 for + definite assignment）
- `.../assembler/ir/FrameValue.java`、`StackMappingVisitor.java`、`StackMapAnalyzer.java`
- `.../assembler/ir/MetadataReader.java`（属性解析；无 `StackMapTable`）
- `.../assembler/metadata/MethodReader.java`（LVT/LVTT → `VariableDefinition`）
- `.../decompiler/languages/java/ast/{NameVariables,ForEachStatement}.java`

### Vineflower（`b8273988af850e8cfb234ca08d129058502b032f`）

- `src/org/jetbrains/java/decompiler/main/rels/MethodProcessor.java`（`codeToJava` 全流水线）
- `src/org/jetbrains/java/decompiler/main/rels/LambdaProcessor.java`
- `src/org/jetbrains/java/decompiler/modules/decompiler/ExprProcessor.java`（`pushEx`、`insertByOffsetEx`、`dup*`）
- `src/org/jetbrains/java/decompiler/modules/decompiler/StackVarsProcessor.java`（两遍化简）
- `src/org/jetbrains/java/decompiler/modules/decompiler/vars/{VarTypeProcessor,VarProcessor,VarVersionsProcessor}.java`
- `src/org/jetbrains/java/decompiler/struct/gen/{VarType,TypeFamily}.java`（格）
- `src/org/jetbrains/java/decompiler/modules/decompiler/{IfHelper,MergeHelper,ConcatenationHelper,SimplifyExprentsHelper,PPandMMHelper}.java`
- `src/org/jetbrains/java/decompiler/modules/decompiler/exps/{InvocationExprent,NewExprent,FunctionExprent}.java`
- `src/org/jetbrains/java/decompiler/struct/attr/{StructLocalVariableTableAttribute,StructLocalVariableTypeTableAttribute,StructGeneralAttribute}.java`
- `src/org/jetbrains/java/decompiler/main/collectors/VarNamesCollector.java`

### cafebabe（`af72a820d5961cc6b1733c10a7f64b2ec28dc5bd`）

- `src/attributes.rs`（`StackMapEntry`/`VerificationType`、LVT/LVTT、`Signature`）

---

## 附录 A：javac 8 形状复现

环境：mise 管理的 Temurin 8（`javac 1.8.0_504`），`-g` 与默认各编译一次，`javap -p -c -v`。以下片段只保留与本票相关的指令。

被编译的源码（节选）：

```java
static int postIncArray(int[] a, int i) { int x = a[i]++; return x; }
static int postIncField(Box b)          { int x = b.f++; return x; }
static String concat(String s, int i)   { return s + i + "!"; }
static Integer box(int i)               { return i; }
static int unbox(Integer v)             { return v; }
static int sum(int[] a)                 { int s = 0; for (int v : a) s += v; return s; }
static int sumList(List<Integer> xs)    { int s = 0; for (int v : xs) s += v; return s; }
static Object ternary(boolean c, Object a, Object b) { return c ? a : b; }
static boolean shortCircuit(boolean a, boolean b)    { return a && b; }
static int[] arrInit()                  { return new int[] { 1, 2, 3 }; }
static Runnable lambda(String s)        { return () -> System.out.println(s); }
```

### A.1 `a[i]++`

```
0: aload_0; 1: iload_1; 2: dup2; 3: iaload; 4: dup_x2;
5: iconst_1; 6: iadd; 7: iastore; 8: istore_2
```

### A.2 `b.f++`

```
0: aload_0; 1: dup; 2: getfield f; 5: dup_x1;
6: iconst_1; 7: iadd; 8: putfield f; 11: istore_1
```

### A.3 字符串拼接

```
0: new StringBuilder; 3: dup; 4: invokespecial <init>; 
7: aload_0; 8: invokevirtual append(String);
11: iload_1; 12: invokevirtual append(int);
15: ldc "!"; 17: invokevirtual append(String);
20: invokevirtual toString; 23: areturn
```

### A.4 装箱/拆箱

```
box:   iload_0; invokestatic Integer.valueOf:(I)Ljava/lang/Integer;
unbox: aload_0; invokevirtual Integer.intValue:()I
```

### A.5 增强 `for`

数组：

```
2: aload_0; 3: astore_2; 4: aload_2; 5: arraylength; 6: istore_3;
7: iconst_0; 8: istore 4;
10: iload 4; 12: iload_3; 13: if_icmpge 33;
16: aload_2; 17: iload 4; 19: iaload; 20: istore 5; ...
27: iinc 4, 1; 30: goto 10
```

集合：

```
2: aload_0; 3: invokeinterface List.iterator;
8: astore_2; 9: aload_2; 10: invokeinterface Iterator.hasNext;
15: ifeq 38; 18: aload_2; 19: invokeinterface Iterator.next;
24: checkcast Integer; 27: invokevirtual Integer.intValue; 30: istore_3; ... 35: goto 9
```

### A.6 三元

```
0: iload_0; 1: ifeq 8; 4: aload_1; 5: goto 9; 8: aload_2; 9: areturn
```

### A.7 短路 `&&`

```
0: iload_0; 1: ifeq 12; 4: iload_1; 5: ifeq 12;
8: iconst_1; 9: goto 13; 12: iconst_0; 13: ireturn
```

### A.8 数组初始化

```
0: iconst_3; 1: newarray int; 3: dup; 4: iconst_0; 5: iconst_1; 6: iastore;
7: dup; 8: iconst_1; 9: iconst_2; 10: iastore;
11: dup; 12: iconst_2; 13: iconst_3; 14: iastore; 15: areturn
```

### A.9 lambda

```
0: aload_0
1: invokedynamic #15, 0  // run:(Ljava/lang/String;)Ljava/lang/Runnable;
6: areturn

private static void lambda$lambda$0(java.lang.String);  // synthetic
0: getstatic System.out; 3: aload_0; 4: invokevirtual println; 7: return
```

`BootstrapMethods` 的三项参数见 §2.4。

### A.10 匿名类（与 lambda 对照）

```
0: new Shapes$1; 3: dup; 4: aload_0;
5: invokespecial Shapes$1.<init>:(Ljava/lang/String;)V; 8: areturn
```

### A.11 `-g` 与默认的差异

- `-g`：13 处 `LocalVariableTable`，1 处 `LocalVariableTypeTable`（只在 `List<Integer> xs` 上），4 处 `StackMapTable`。
- 默认：0 处 LVT/LVTT，4 处 `StackMapTable`。

`sumList` 的 `-g` 产物中，LVT 给出 `xs: Ljava/util/List;`，LVTT 给出 `xs: Ljava/util/List<Ljava/lang/Integer;>;`。`sum`（数组增强 for）的 `StackMapTable` 里有一个 `full_frame`：locals 是 `[class "[I", int, class "[I", int, int]`——**没有名字，且 `[I` 出现两次**（编译器为增强 for 生成的数组副本），正面说明"帧不能替代 LVT"。

---

## 附录 B：本文没有回答的问题

- 结构化算法怎么选（#3/#7）。
- IR 具体模块划分与所有权（#6）。
- `synchronized`/`try-with-resources`/`finally` 的还原深度（#9）。
- 输出层 import/括号/格式（#11）。
- 验证语料与 CI（#12）。
- cafebabe 在真实语料上的缺口（#2）。
