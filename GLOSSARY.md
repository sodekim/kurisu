# Kurisu

Kurisu 是一个把 Java 8 `.class` 反编译成可重编译 Java 源码的 Rust 工具。这个上下文描述它的反编译管线、中间表示与输出契约。

## 语言

### IR

**IR-A**:
基本块 CFG、Value DAG 与栈 SSA 组成的机器相关中间表示，保留字节码偏移，供结构化、类型求解与诊断使用。
_Avoid_: 字节码 IR、低级 IR

**IR-B**:
Region 转换后的 Java 形状语句树，表达式已内联或物化为临时变量，供 pass 与 emitter 使用。
_Avoid_: AST、HIR

**Value DAG**:
以 **ValueId** 为节点、以使用关系为边的有向无环值图；`dup` 只增加引用，不复制节点。
_Avoid_: 表达式树、E-graph

**栈 SSA**:
操作数栈只保存 **ValueId**，局部变量按 **LocalId** 的版本区分，控制流汇合点用 Phi 合并。
_Avoid_: 栈机 IR、寄存器 IR

**Region**:
CFG 结构化后的带类型控制树（`Seq` / `If` / `Loop` / `Switch` / `Try` / `Dispatch` / `Labeled` / 跳转），只描述控制，不持表达式。
_Avoid_: 区域图、语句图

**结构化逃逸**:
结构化时把跨区域的合法边表达为 labeled `break`/`continue` 或 labeled block；不复制代码，不计入回退。
_Avoid_: goto、跳转补丁

**有界复制**:
在块数预算内克隆入口或目标块，把多入口、跳进区域内部的边变成单入口；语义不变，计入回退。
_Avoid_: 代码展开、无限复制

**复制块**:
有界复制克隆出的块副本：与被克隆块共享同一段字节码区间，但持有自己的一组值，在输出里独立发一遍语句。
_Avoid_: 影子块、副本块、缓存块

**dispatcher**:
方法级状态机：`while(true)` + `switch(state)` 把任意控制流降级成可编译 Java；是最后手段。
_Avoid_: 状态机回退、switch 展开

**BlockResult**:
`convert` 阶段的块视图，由语句列表与终结符组成；它不进入最终 **IR-B**。
_Avoid_: 基本块、语句块

**构造器头 (Constructor Head)**:
`<init>` 首条的 `super(...)`/`this(...)` 调用；IR-A 里是 `CtorHead`，IR-B 里是 `Stmt::CtorCall`，每个构造器最多一条且固定在首位（`java/lang/Object` 与简单 enum 例外）。
_Avoid_: super 调用、初始化调用

**处理器组 (Handler Group)**:
共享同一 `handler` 块的异常表条目集合；它的 covered 区间集合与 kinds 列表是 **IR** 中 `try`/`catch`/`finally`/`synchronized`/TWR 的识别单元。
_Avoid_: 异常表项、handler 记录

### 类型与元数据

**TypeVar**:
**IR** 中的类型变量，带上下界与可选解；类型求解在值图之外独立进行，因此可以分阶段细化。
_Avoid_: 类型标注、推断类型

**TypeTable**:
**TypeVar** 的存储，是 **IR-A** 与 **IR-B** 共享的类型面。
_Avoid_: 类型环境、类型池

**Ctx**:
反编译器查询类级元数据的唯一接口；外部类信息未知时返回 `None`，不承诺 classpath 解析。
_Avoid_: 符号表、类池

**ClassRef**:
interned 的二进制类名（`pkg/Outer$Inner`），**也承载数组描述符**（`[I`、`[Ljava/lang/String;`）；它只是身份，不承诺有 classfile 元数据。
_Avoid_: 类名、类型引用

**VarTable**:
方法作用域内局部变量版本的表，以 **LocalId** 为键。
_Avoid_: 局部变量表、槽位表

**LocalId**:
由槽位与 SSA 版本组成的局部变量身份；**LVT** 只为它提供命名与作用域注记，不定义身份。
_Avoid_: 槽位、变量号

**源码变量**:
有 **LVT** 区间覆盖的变量，代表源码中真实存在过的变量；输出时只可重命名与合并，永不内联。
_Avoid_: 调试变量、具名变量

**合成变量**:
由物化产生的变量，没有 **LVT** 来源，只为让表达式可重编译而存在；参与折叠。
_Avoid_: 临时变量、栈变量

**变量合并**:
把一条 **LVT** 记录覆盖的多个 **LocalId** 版本折回一个可赋值变量的变换。
_Avoid_: 变量折叠、槽位回收

**目标类型**:
使用点（实参、赋值、返回、数组元素、三元支）要求值满足的类型；**cast** 只在值不能隐式转换时朝它插入。
_Avoid_: 期望类型、推断类型

### lambda 与 invokedynamic

**lambda 调用点**:
bootstrap 为 `LambdaMetafactory` 的 `invokedynamic` 调用点；其余 `invokedynamic` 不是。
_Avoid_: indy、动态调用

**impl 方法**:
lambda 调用点绑定的实现方法：本类的 `lambda$...` 合成方法，或外部目标方法（方法引用）。
_Avoid_: 目标方法、被调方法

**捕获值**:
lambda 调用点从外层带进 lambda 体的值；实例 impl 的接收者算第 0 个。
_Avoid_: 自由变量、闭包变量

**lambda 体**:
impl 方法反编译后的 **IR-B** 语句树，有自己的类型表与变量表，与外层方法互相独立。
_Avoid_: 闭包体、函数体

**方法引用形态**:
`Type::m`、`expr::m`、`Type::new`、`super::m` 四种源码形态的判定结果，由 bootstrap 参数唯一确定。
_Avoid_: 方法指针、lambda 简写

**合成方法**:
编译器生成、没有源码对应物的方法（`lambda$...`、`access$...`、bridge、`$deserializeLambda$`）；输出默认丢弃。`access$...` 的定义侧随所属类丢弃，调用点无法在单元内解析时方法级拒绝（[ADR 0011](docs/adr/0011-nested-class-synthetic-members.md)）。
_Avoid_: 编译器方法、隐藏方法

### 嵌套类与合成成员

**成员嵌套类 (Member Class)**:
在 **InnerClasses** 里带 `outer_class_info` + `inner_name`、且没有 `EnclosingMethod` 的嵌套类；它的宿主在编译期已知，可以还原成宿主壳里的成员类。
_Avoid_: 内部类、嵌套类

**宿主链 (Host Chain)**:
从顶层类到成员嵌套类的外层类序列，由 **InnerClasses** 的自条目递归得出；`this$k` 的 `k` 就是被引用宿主在链上的层级。
_Avoid_: 外部类链、外层类

**宿主壳 (Host Shell)**:
为让成员嵌套类独自成文而合成的顶层类声明；只含输出所需的最小成员与嵌套类型桩，是部分视图，不是宿主类的等价物。
_Avoid_: 外层桩、合成外层类

**外部实例字段 (Outer Instance Field)**:
javac 为成员嵌套类生成、指向外层实例的 `this$k` 字段；`final`、包级、`synthetic`，读取点可折叠为 `X.this`。
_Avoid_: this$0 字段、外部引用

**访问器构造器 (Accessor Constructor)**:
javac 为嵌套类访问私有构造器生成的 `ACC_SYNTHETIC` `<init>`，末尾带 `<Owner>$<数字>` 标记参数；输出丢弃，调用点丢掉标记参数后指向真实构造器。
_Avoid_: 合成构造器、桥接构造器

### 输入单元

**输入单元 (InputUnit)**:
一次调用里由单个位置参数给出的类容器，形态为 classfile、目录或 jar；它全量枚举要反编译的类并给出确定顺序，记录被跳过的条目与原因，回答「反编译谁」。
_Avoid_: 输入集、source、classpath unit

**输入单元形态 (InputKind)**:
**输入单元**的三种形态 classfile / 目录 / jar；宿主壳合成只对 classfile 形态生效，目录与 jar 形态永不合成。
_Avoid_: 输入类型、source kind

**类来源 (ClassSource)**:
解析链上有序的字节提供者，即**输入单元**或某个 `-cp` 条目；按类名取字节，回答「字节从哪来」。
_Avoid_: classpath、loader、解析器

### 输出契约

**输出单元 (Unit)**:
**IR-B** 的类级根，承载一个编译单元的包、顶层类及其字段/方法声明、静态初始化与嵌套类；方法体仍是 **Body**。
_Avoid_: 编译单元 AST、类模型

**组装 (prepare)**:
把 `model` 元数据与方法体折成 **输出单元** 的步骤，负责成员过滤、构造器改名与 `<clinit>` 折叠，不打印。
_Avoid_: 后处理、emit 预处理

**初始化折叠 (inits)**:
`prepare` 之后、`emit` 之前跑一次的 class-level **IR-B** 步骤，把各直接 `super` 构造器共享的前导字段存储搬回字段声明、修 `final` 覆盖、规整构造器头与 enum header；不重建实例初始化块。
_Avoid_: 初值恢复、构造器预处理

**字段初值**:
写在字段声明上的初始化表达式。实例字段的初值由**初始化折叠**从前导字段存储恢复；static 字段的初值来自 **ConstantValue**，不在 `<clinit>` 里重复搬运。
_Avoid_: 字段默认值、常量初值

**实例初始化块**:
javac 把类体里的 `{ ... }` 与字段初值按文本顺序合并进每个直接调 `super` 的构造器；v0.1 不重建块边界，只恢复字段存储。
_Avoid_: 初始化块、非静态块

**NameTable**:
打印前建立的名字解析表，把类型引用映射到源码名与 import 集合；它是名字冲突与全限定名回退的唯一事实来源。
_Avoid_: 符号表、import 列表

**可重编译**:
输出必须能被 javac 8 接受；这是硬门槛，不是「看起来像 Java」。
_Avoid_: 可解析、语法正确

**goto 等价物**:
Java 没有可编译的 `goto`；结构化失败时用 labeled `break`/`continue`、labeled block 或 dispatcher 表达跳转。
_Avoid_: goto 回退、标签跳转

**desugared**:
保留 javac 脱糖后的形状（如 String switch、try-with-resources、增强 `for`），不强行还原源码糖。
_Avoid_: 未优化、原始字节码

**拒绝**:
方法体无法表达为合法 Java 时的终态：emit 输出可编译的**占位体**并报诊断，绝不输出不可编译的代码。
_Avoid_: 失败、fallback、stub

**dump**:
由 `diag` 按固定排序生成的确定性文本视图，分 cfg/values/region/body 四种；服务 golden 与调试，不是序列化格式，不承诺跨版本兼容。
_Avoid_: 序列化、快照文件、`--dump-stmt`

**占位体**:
方法无法反编译时用来代替其方法体的固定形态代码，只携带一个稳定原因码。
_Avoid_: 空方法、stub

**原因码**:
稳定的字符串标识，是诊断唯一的机器可读身份；人类可读文案随它出现，但不受契约约束。
_Avoid_: 错误信息、错误号

**回退级别**:
方法结构化时用到的最深降级手段：**有界复制** 或 **dispatcher**；**结构化逃逸** 不计入。
_Avoid_: 降级等级、失败率

**预算**:
单方法的确定性资源上限，只按计数判定、不读时钟；分**软预算**与**硬上限**。
_Avoid_: 超时、资源限制

**软预算**:
超限后仍产出可编译方法体的预算（深度、访问次数、工作量、复制块数），降级记入**回退级别**。
_Avoid_: 警告阈值、软限制

**硬上限**:
超限即放弃该方法体的预算（方法块数），直接输出**占位体**；它是支持面边界，不是回退。
_Avoid_: 绝对上限、最大限制

**降级 (degraded)**:
输出层无法表达某构造时，退到合法但语义更弱的 Java 8 形态（如 `throw` 方法体、`static final` 常量替代枚举），并记录诊断；不静默丢弃。
_Avoid_: 回退、忽略
