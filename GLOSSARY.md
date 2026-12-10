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
CFG 结构化后的带类型控制树（`Seq` / `If` / `Loop` / `Switch` / `Try` / `Labeled` / 跳转），只描述控制，不持表达式。
_Avoid_: 区域图、语句图

**BlockResult**:
`convert` 阶段的块视图，由语句列表与终结符组成；它不进入最终 **IR-B**。
_Avoid_: 基本块、语句块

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

**VarTable**:
方法作用域内局部变量版本的表，以 **LocalId** 为键。
_Avoid_: 局部变量表、槽位表

**LocalId**:
由槽位与 SSA 版本组成的局部变量身份；**LVT** 只为它提供命名与作用域注记，不定义身份。
_Avoid_: 槽位、变量号

### 输出契约

**输出单元 (Unit)**:
**IR-B** 的类级根，承载一个编译单元的包、顶层类及其字段/方法声明、静态初始化与嵌套类；方法体仍是 **Body**。
_Avoid_: 编译单元 AST、类模型

**组装 (prepare)**:
把 `model` 元数据与方法体折成 **输出单元** 的步骤，负责成员过滤、构造器改名与 `<clinit>` 折叠，不打印。
_Avoid_: 后处理、emit 预处理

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

**降级 (degraded)**:
输出层无法表达某构造时，退到合法但语义更弱的 Java 8 形态（如 `throw` 方法体、`static final` 常量替代枚举），并记录诊断；不静默丢弃。
_Avoid_: 回退、忽略
