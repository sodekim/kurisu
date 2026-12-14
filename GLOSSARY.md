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
`<init>` 首条的 `super(...)`/`this(...)` 调用；IR-A 里是 `CtorHead`，IR-B 里是 `Stmt::CtorCall`，每个构造器最多一条且固定在首位（`java/lang/Object` 与简单/提升形态的 enum 例外，见 ADR 0012/0021）。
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
反编译器查询类级元数据的唯一接口；v0.2 由**类池**支撑，未知的**外部类**返回 `None`，需要方法体的兄弟类经 `method_code` 查询。
_Avoid_: 符号表、类加载器

**ClassRef**:
interned 的二进制类名（`pkg/Outer$Inner`），**也承载数组描述符**（`[I`、`[Ljava/lang/String;`）；它只是身份，不承诺有 classfile 元数据。
_Avoid_: 类名、类型引用

**数组类型 (Array Type)**:
由元素类型与维数构成的引用类型；`int[][]` 的元素类型是 `int[]`。源码拼写始终是「元素类型 + 每维一个 `[]`」；描述符只作常量池/帧里的身份，在边界解码一次，不进类型的源码名。
_Avoid_: 数组描述符当类型、`[I`

**继承遍历 (Hierarchy Walk)**:
沿 `super_class` 与 `interfaces` 逐层访问祖先类的过程；受节点上限与防环约束，缺失的祖先按未知处理。它只服务**子类型判定**与**公共上界**，不用于成员重解析。
_Avoid_: 继承链解析、类型层次搜索

**子类型判定 (Subtype Verdict)**:
对「一个类能否赋值给另一个类」的三值回答：`Yes`（可证）、`No`（完整遍历后可证不成立）、`Unknown`（祖先缺失、截断或成环）；只有 `Yes` 才允许省略 **cast**。
_Avoid_: 类型检查、is-a 判断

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

**合并点 (Merge Point)**:
条件表达式或栈 phi 汇合的位置；它的类型取自合并临时量或被赋值局部的 **TypeVar**（`StackMapTable` 或声明证据），不取任何一支。
_Avoid_: 汇合点、join

**公共上界 (Common Supertype)**:
**合并点**在合并类型为 `Object`/`Unknown` 时选出的、可证的极小公共祖先；候选必须**可打印**，否则保留合并类型。
_Avoid_: LUB、最小上界

**可打印类型 (Printable Type)**:
能从当前输出包写出源码名的类型：public 顶层、同包顶层，或按 `enclosing` 链可访问的嵌套类型；用于过滤**公共上界**候选。对**独立回退类**，观察作用域是同包顶层类——宿主链上的 `private` 嵌套类型不可打印（[ADR 0035](docs/adr/0035-standalone-self-containment.md)）。判的是**可见性**，名字拼写对不对由**可拼写**判。
_Avoid_: 可访问类型、可见类型

**可拼写 (Spellable)**:
一个类的源码名能否由 `$` 规则唯一写出：整名必须是合法 Java 标识符，`$` 段按**标记段边界**拆成扁平顶层前缀 + 成员链；只判名字形状，不判可见性与可解析性（[ADR 0033](docs/adr/0033-dotted-or-flat-class-names.md)）。
_Avoid_: 可命名、可打印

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
编译器生成、没有源码对应物的方法（`lambda$...`、`access$...`、bridge、`$deserializeLambda$`、`$closeResource`）；是否声明由**合成成员计划**与引用闭包决定：`access$...` 走**访问器内联**或**访问器保留**，`$deserializeLambda$` 丢弃后由 javac 重新生成，`$closeResource` 按普通方法处理（[ADR 0022](docs/adr/0022-cross-classfile-synthetic-members.md)）。
_Avoid_: 编译器方法、隐藏方法

### 嵌套类与合成成员

**成员嵌套类 (Member Class)**:
在 **InnerClasses** 自条目里带 `outer_class_info` + `inner_name`、且没有 `EnclosingMethod` 的嵌套类；它的宿主在编译期已知，可以还原成宿主壳里的成员类。与**局部类**/**匿名类** 的 `outer_class_info_index == 0` 相对。
_Avoid_: 内部类、嵌套类

**宿主链 (Host Chain)**:
从顶层类到成员嵌套类（以及**局部类**/**匿名类**所在宿主类）的外层类序列，由 **InnerClasses** 的自条目递归得出；`this$k` 的 `k` 是直接宿主的**实例层**，不是宿主链下标（`static` 层级不推进，见 ADR 0034）。
_Avoid_: 外部类链、外层类

**宿主壳 (Host Shell)**:
为让成员嵌套类独自成文而合成的顶层类声明；只服务成员嵌套类输入，不用于**局部类**/**匿名类**；批次里成员类宿主缺席时跳过并记 `MissingHost`。
_Avoid_: 外层桩、合成外层类

**外部实例字段 (Outer Instance Field)**:
javac 为成员嵌套类生成、指向外层实例的 `this$k` 字段；`final`、包级、`synthetic`，读取点可折叠为 `X.this`。字段按**类型**识别：`desc` 指向宿主链上的某一层，名字 `this$k` 只作注记、不作键。`k` 是直接宿主的**实例层**（从最外层算 0，`static` 成员层级不推进），不是宿主链下标——`this$0` 只是 `k=0` 的拼写，深链是 `this$1`/`this$2`；源码占用同名时 javac 在尾部加 `$` 改名（`this$0$`）。类只把外层实例转发给 `super(...)`/`this(...)`、自己从不保留时，有的工具链会把字段整个删掉，构造器首参仍在；本仓库实测的 javac 8/25 都会保留字段。
_Avoid_: this$0 字段、外部引用

**隐藏参数掩码 (Hidden Parameter Mask)**:
目标构造器形参表里由编译器合成、源码不写的形参集合：非 static 成员类的首参（外层实例）与访问器构造器的尾参（marker）。打印 `super(...)`/`new T(...)` 时按它跳过来自调用方的对应实参；判据只看目标构造器的形状与类型，不看实参表达式，也不看 `this$k` 的名字。
_Avoid_: 合成参数、隐藏实参

**访问器构造器 (Accessor Constructor)**:
javac 为嵌套类访问私有构造器生成的 `ACC_SYNTHETIC` `<init>`，末尾带标记参数；标记**类**由 javac 命名为 `<最外层类>$<数字>`（不是目标类自己），所以同一个嵌套里的私有构造器共用同一族标记。**局部类内联**时丢弃；**独立回退类**作为被调用方时按引用点保留并把 marker 类型改写为 `Object`、调用点传 `null`，作为**子类**时（`super` 头带 marker）没有源码形态，落类级失败。
_Avoid_: 合成构造器、桥接构造器

**访问器内联 (Accessor Inlining)**:
把 `access$NNN` 调用点按访问器体的单条成员访问改写成 `recv.field` / `recv.method(args)`；要求成员声明类与调用方在同一**输出单元**、且是真实声明（含**宿主壳**）。写访问器只在结果被丢弃时内联（[ADR 0022](docs/adr/0022-cross-classfile-synthetic-members.md)）。
_Avoid_: 访问器消除、内联优化

**访问器保留 (Accessor Retention)**:
形状命中但不能**访问器内联**、且成员声明类在本次运行被写出时，保留访问器调用并配一个改名为 `$access$NNN` 的静态包级 helper（体由形状直接写成单条成员访问）；是**降级**形态，记 `AccessorKept`。原名字 `access$NNN` 在源码里不可编译，所以不能原样保留（[ADR 0022](docs/adr/0022-cross-classfile-synthetic-members.md)）。
_Avoid_: 保留合成方法、访问器桩

### 局部类与匿名类

**局部类 (Local Class)**:
在方法、构造器或初始化块里声明、`inner_name` 非空且 `outer_class_info_index == 0` 的嵌套类；源码形态是**宿主方法** body 里的 `class Name {}`。
_Avoid_: 方法内类、内部类

**匿名类 (Anonymous Class)**:
`inner_name_index == 0` 的嵌套类；源码形态是 `new Base(args) { ... }`，只有基类构造实参进入 `new`。
_Avoid_: 匿名内部类、无名类

**宿主方法 (Host Method)**:
**EnclosingMethod** 指向的方法/构造器，是**局部类**/**匿名类** 的词法宿主；`method_index == 0` 表示声明在初始化块或字段初始化器里，归到 `<init>`/`<clinit>`；指向 `lambda$...` 合成方法时，宿主类是 **lambda 体宿主**。
_Avoid_: 外围方法、声明方法

**lambda 体宿主 (Lambda Body Host)**:
**宿主方法**是合成 `lambda$...` 方法的**局部类**/**匿名类**；它的词法宿主是一个 **lambda 体**，不是外层源码方法。v0.2 不内联，走**独立回退类**。
_Avoid_: lambda 内类、闭包宿主

**局部类内联 (Inline Restoration)**:
把**局部类**/**匿名类** 的 classfile 还原成**宿主方法** body 里的声明或 `new` 表达式；要求宿主与它在同一输入单元、同包，且宿主单元能写出。
_Avoid_: 展开、折叠

**独立回退类 (Standalone Fallback Class)**:
无法**局部类内联**时，用原二进制名写成的同包顶层类；保留合成捕获成员与访问器调用，是**降级**形态，不是类级失败。名字由原二进制名决定，在**整树重编译**下与 javac 的生成名协作。
_Avoid_: 独立类、顶层回退

**打印面 (Printed Face)**:
一个输出单元在源码里真正拼出来的名字集合：声明头、字段与方法签名，以及 body 里打印出来的类型位置。判**可打印类型**/**自足性**/**逃逸提升**一律按打印面计——classfile 里存在但源码从不打印的位置（如保留的**访问器构造器**标记参数、被还原的外层实例前导参数）不算（[ADR 0035](docs/adr/0035-standalone-self-containment.md) §1）。
_Avoid_: 签名面、描述符面

**自足性 (Self-containment)**:
**独立回退类**的打印面不引用只在宿主词法作用域内绑定的名字——宿主链上的 `private` 嵌套类型、宿主方法的类型变量；不自足的类不能落独立回退档，只能**局部类内联**还原或类级失败（[ADR 0035](docs/adr/0035-standalone-self-containment.md)）。
_Avoid_: 可访问性、可见性

**逃逸提升 (Escape Promotion)**:
局部/匿名类型的名字出现在输出单元的**打印面**的类级位置上（根类或折叠成员类的字段、`extends`/`implements`、方法参数/返回）时，它不能被**局部类内联**还原，只能提升成**独立回退类**；这是**形态阶梯**的档 3（`LocalAnonEscaped`）。body 里的类型位置不算逃逸（内联名与同包顶层扁平名都合法）；javac 8 输入上没有可构造的真实触发面（[ADR 0015](docs/adr/0015-output-unit-local-anon.md) §8）。
_Avoid_: 逃逸（裸称）、结构化逃逸、逃逸提升当档 4

**身份偏差 (Identity Divergence)**:
重编译后类的二进制身份与原始 classfile 的差异：匿名/局部身份、`EnclosingMethod`、`getSimpleName`、生成名编号与合成标志；**独立回退类**下这是已知后果，行为一致时允许存在。
_Avoid_: 身份漂移、反射差异

**捕获折叠 (Capture Folding)**:
把构造器首段 `final + synthetic` 字段赋值与各调用点实参配对，删字段/参数并把读替换成宿主表达式；不可安全重复求值时保留快照成员。
_Avoid_: 闭包折叠、捕获消除

**捕获遮蔽 (Capture Shadowing)**:
**捕获折叠**后印成裸名的宿主局部/参数，被类体内同名**参数、局部变量或字段**捕获。按名字保守判定（含类自身字段，不含继承成员）；处置是改类内变量名，或字段撞名时保留合成捕获成员（局部类）/插快照局部（匿名类），全部记 **degraded**（[ADR 0015](docs/adr/0015-output-unit-local-anon.md) §5）。
_Avoid_: 名字冲突、命名冲突

**形态阶梯 (Shape Ladder)**:
局部/匿名类的输出优先级：**局部类内联** → **独立回退类** → 类级失败；每一档对应固定诊断与退出码。**枚举常量匿名体**不走这条阶梯。
_Avoid_: 回退链、降级顺序

**枚举常量匿名体 (Enum Constant Body)**:
`enum` 常量后面的 `{ ... }` 对应的匿名类；源码形态是 enum 常量列表里的 `NAME(args) { ... }`，不是**局部类**/**匿名类** 的还原目标，宿主 enum 不在**输入单元**时类级失败（[ADR 0021](docs/adr/0021-enum-constant-body.md)）。
_Avoid_: 枚举匿名类、常量类

**枚举常量体提升 (Enum Constant Body Promotion)**:
把带**枚举常量匿名体**的复杂 enum 从 v0.1 的降级形态恢复成 `enum` 语法；常量体写回常量列表，`<clinit>` 里的**枚举机器码**被摘除，其余静态初始化保留为 `static {}`（[ADR 0021](docs/adr/0021-enum-constant-body.md)）。
_Avoid_: enum 还原、枚举语法化

**枚举机器码 (Enum Machinery)**:
javac 为 `enum` 生成的、源码里没有直接对应物的成员与初始化步骤：常量创建、`$VALUES`、`$values()`、生成的 `values()`/`valueOf()`；简单与提升形态不输出这些成员，**降级枚举**只保留源码可表达的常量创建。
_Avoid_: 枚举样板、合成 enum 成员

**降级枚举 (Degraded Enum)**:
不带**枚举常量匿名体**、因而不能恢复成 `enum` 语法的复杂 enum；按 `final class` + `static final` 常量写出，`values()`/`valueOf()` 等 Enum 专有 API 的调用点按方法级拒绝。
_Avoid_: 降级 enum、enum 降级

**切换映射持有者 (Switch Map Holder)**:
javac 为枚举 switch 生成的 `ACC_SYNTHETIC` 顶层类，只有 `$SwitchMap$...` 字段与 `<clinit>`，编号与匿名类/枚举常量体共用；它留在**类池**索引里但不是**候选类**、永不产出（[ADR 0022](docs/adr/0022-cross-classfile-synthetic-members.md)）。
_Avoid_: SwitchMap 类、map 类

**枚举 switch 还原 (Enum Switch Restoration)**:
从**切换映射持有者**的 `<clinit>` 反推 `k → Enum.CONST`，把 `switch (map[e.ordinal()])` 改写成 `switch (e) { case CONST: ... }`；映射不全时方法级拒绝，绝不输出数组访问（[ADR 0022](docs/adr/0022-cross-classfile-synthetic-members.md)）。
_Avoid_: enum switch 糖、switch map 展开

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

**类池 (ClassPool)**:
run 级、由有序**类来源**支撑的查找与缓存：按内部名懒加载元数据，记录缺失与失败，并给跨类查询提供方法体；它不决定反编译谁，也不自动发现 JDK。
_Avoid_: 类加载器、classpath 索引

**外部类 (External Class)**:
不在当前**输入单元**内、只能经 `-cp` **类来源**解析的类；只保留元数据，方法体按需读取。
_Avoid_: 库类、依赖类

### 多类失败

**错误隔离 (Error Isolation)**:
单元级失败在反编译前中止（退出 3、不写文件）与逐类失败只跳过并继续批次的边界；前者是「输入不是我们理解的东西」，后者是「输入对但某些类不可处理」。
_Avoid_: 失败隔离、容错

**候选类 (Candidate Class)**:
**输入单元**中通过结构过滤、进入反编译尝试的 class 条目；版本不符或头部损坏的条目也算候选，计入失败。**切换映射持有者**不是候选类。
_Avoid_: 输入类、待处理类

**失败类 (Failed Class)**:
最终没有任何输出文件的**候选类**；包括自身失败、随宿主级联失败、以及输出写入失败。
_Avoid_: 错误类、坏类

**跳过条目 (Skipped Entry)**:
**输入单元**里结构上不尝试反编译的 class 条目：`module-info`、`package-info`、`META-INF/versions/**` 与重复条目。
_Avoid_: 忽略类、非目标类

**批次汇总 (Batch Summary)**:
目录/jar 批次结束时写在 stderr 最后一行的固定 `key=value` 计数，含候选类、写出文件、失败类、跳过条目、方法占位与 degraded。
_Avoid_: 统计报表、summary.txt

**写失败 (Write Failure)**:
批次处理中某个输出文件或包目录创建/写入失败；逐文件隔离，记 `WriteFailed`，最终退出 7，不回滚已写文件。
_Avoid_: IO 错误、输出错误

**目标路径冲突 (Target Path Conflict)**:
同一 run 内两个**输出单元**经目标文件系统归一后落到同一路径（大小写不敏感或 Unicode 归一）；后者算**写失败**、不覆盖先写者（[ADR 0019](docs/adr/0019-recompile-contract.md)）。
_Avoid_: 文件名冲突、覆盖


### 输出契约

**输出树 (Output Tree)**:
一次运行在 `-o` 下写出的全部 `.java` 文件与包目录，布局为 `<pkg>/<Root>.java`；一个最外层类一个文件，**独立回退类**也在同一棵树里，不为**输入单元**建子目录。
_Avoid_: 输出目录、产物目录

**输出单元 (Unit)**:
**IR-B** 的类级根，承载一个 `.java` 的输出：一个最外层类及其成员嵌套类、方法体里的**局部类**/**匿名类**；方法体仍是 **Body**。**独立回退类**是单独的**输出单元**。
_Avoid_: 编译单元 AST、类模型

**组装 (prepare)**:
把 `model` 元数据与方法体折成 **输出单元** 的步骤，负责成员过滤、构造器改名与 `<clinit>` 折叠，不打印。
_Avoid_: 后处理、emit 预处理

**初始化折叠 (inits)**:
`prepare` 之后、`emit` 之前跑一次的 class-level **IR-B** 步骤，把各直接 `super` 构造器共享的前导字段存储搬回字段声明、修 `final` 覆盖、规整构造器头与 enum header；不重建实例初始化块，也不做静态上提。接口字段的顶层直存折回声明是唯一例外——接口没有静态初始化块，那是可编译性要求（[ADR 0029](docs/adr/0029-static-init-drop.md)）。
_Avoid_: 初值恢复、构造器预处理

**字段初值**:
写在字段声明上的初始化表达式。实例字段的初值由**初始化折叠**从前导字段存储恢复；static 字段的初值只来自 **ConstantValue**，不从 `<clinit>` 上提。无 `ConstantValue` 的 **blank `static final`** 由 `static {}` 里的赋值满足；`<clinit>` 不可打印时按**静态初始化丢弃**写默认值。
_Avoid_: 字段默认值、常量初值

**blank `static final`**:
`static final` 且没有 `ConstantValue` 的字段；按 JLS 8.3.1.2 是合法源码，只要在 `<clinit>` 的正常完成路径上恰好赋值一次。它不是「数据缺失」，反编译器不需要为它造初值，只需要让每条 `putstatic` 变成源码里的赋值（[ADR 0029](docs/adr/0029-static-init-drop.md)）。
_Avoid_: 空白常量、缺 ConstantValue 的常量

**静态初始化丢弃 (Static Init Drop)**:
`<clinit>` 无法打印（body 占位、渲染失败、接口无法完全折叠）时的**降级**形态：丢掉整个 `static {}`，把没有初值的 `static final` 字段写成 JVM 默认值，记 `StaticInitDropped`；类照常写出，类初始化的副作用与真值丢失。接口的折叠是**前缀**形式：能折的顶层直存折回声明，其余丢弃（[ADR 0029](docs/adr/0029-static-init-drop.md)）。
_Avoid_: 静态初始化回退、clinit 删除

**实例初始化块**:
javac 把类体里的 `{ ... }` 与字段初值按文本顺序合并进每个直接调 `super` 的构造器；v0.1 不重建普通类的块边界，只恢复字段存储；v0.2 只为**匿名类**合成 `super` 之后的必要初始化块。
_Avoid_: 初始化块、非静态块

**NameTable**:
打印前建立的名字解析表，把类型引用映射到源码名与 import 集合；它是名字冲突与全限定名回退的唯一事实来源。
_Avoid_: 符号表、import 列表

**可重编译**:
输出必须能被 javac 8 接受；这是硬门槛，不是「看起来像 Java」。
_Avoid_: 可解析、语法正确

**整树重编译 (Whole-tree Recompile)**:
把一次运行写出的全部 `.java` 交给同一次 `javac` 调用、输出到全新 class 目录的重编译方式；按文件或按 root 的增量重编译不在支持面内（[ADR 0019](docs/adr/0019-recompile-contract.md)）。
_Avoid_: 全量编译、增量编译（用于指代本概念时）

**重编译门 (Recompile Gate)**:
验证层对**输出树**执行**整树重编译**、断言每个输出单元的顶层类与**独立回退类**身份、并对带入口的 fixture 比较行为 diff 的硬门；T0/T1 的硬门，T2 的**可编译性门**不是它，只计数不断言身份。
_Avoid_: 编译检查、构建验证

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
确定性的资源上限，只按计数判定、不读时钟；方法级预算约束结构化与类型求解，输出单元级预算约束**类池**的跨类解析。
_Avoid_: 超时、资源限制

**软预算**:
超限后仍产出可编译方法体的预算（深度、访问次数、工作量、复制块数），降级记入**回退级别**。
_Avoid_: 警告阈值、软限制

**硬上限**:
超限即放弃该方法体的预算（方法块数），直接输出**占位体**；它是支持面边界，不是回退。
_Avoid_: 绝对上限、最大限制

**降级 (degraded)**:
输出层无法表达某构造时，退到合法但语义更弱或形状更粗糙的 Java 8 形态（如 `throw` 方法体、`static final` 常量替代枚举、**独立回退类**、保留合成捕获成员、**访问器保留**、kept 的 `$SwitchMap` 形态、**静态初始化丢弃**），并记录诊断；不静默丢弃。
_Avoid_: 回退、忽略

### 语料与基线

**基线 (Baseline)**:
按**输入单元**聚合的 T2 计数快照，用来判定「不回退」；它不是 golden，不记逐类 verdict；编译面以 `[compile]` 子表只记计数与**错误族**，不做行为或身份判定，也不做绝对值判定（[ADR 0032](docs/adr/0032-t2-compile-gate.md)）。
_Avoid_: 期望值、golden、阈值表

**翻转 (Verdict Flip)**:
同一单元相邻两次运行里某个**候选类**的结果从有输出变成无输出（或相反），或输出形态与 degraded 码发生变化；只作报告，不设门。
_Avoid_: 回归、差异

**重签 (Re-sign)**:
用一次**全量**运行重新产生**基线**并单独提交、人工评审的动作；`schema` 变化后的首次签名也是重签（没有旧基线可回退时仍要带起点表）。重签允许计数合法上升，但必须在提交说明的 delta 表里解释；v0.3 起的签名时点与终签三条线见 [ADR 0036](docs/adr/0036-v03-verification-matrix.md)，baseline 再生纪律见 [ADR 0026](docs/adr/0026-t2-unit-baseline-ratchet.md)。
_Avoid_: 更新基线、bless、刷新期望

### 验证

**单元 fixture (Unit Fixture)**:
描述一个**输入单元**里有哪几类的源码 fixture（`src` 加可选 `lib`），可被物化成目录或 jar；T0 与 T1 共用同一目录，各自留显式清单。它只描述容器，不描述期望（[ADR 0024](docs/adr/0024-t1-unit-golden.md)、[ADR 0027](docs/adr/0027-t0-cross-classfile-fixtures.md)）。
_Avoid_: 测试用例、样例工程

**单元用例 (Unit Case)**:
声明在一个**单元 fixture** 上的一组断言：形态（目录/jar）、`-cp` 取用、期望退出码、输出文件集、诊断多重集、行为行与身份组；它是 T0 跨 classfile 矩阵的一行（[ADR 0027](docs/adr/0027-t0-cross-classfile-fixtures.md)）。
_Avoid_: 测试项、fixture case

**行为行 (Behavior Line)**:
fixture 运行输出中以 `B|` 开头的行，是**重编译门**唯一参与 diff 的表面；`N|`（二进制名）与 `R|`（反射身份）行只在用例声明身份组时允许出现。
_Avoid_: 输出文本、日志行

**物化变更 (Fixture Mutation)**:
物化时对 javac 产物做的确定性改写：剔除/复制/重定位条目、改 major、截断、损坏 zip；只声明在**单元用例**上，不进单元 fixture 本身（[ADR 0027](docs/adr/0027-t0-cross-classfile-fixtures.md)）。
_Avoid_: 预处理、样本篡改

**可编译性门 (Compile Gate)**:
T2 对每个**输入单元**的**输出树**执行一次**整树重编译**、按**错误族**计数的验证面；只做 ratchet，不做行为或身份判定（[ADR 0032](docs/adr/0032-t2-compile-gate.md)）。
_Avoid_: 编译门、T2 重编译门、编译检查

**错误族 (Error Family)**:
javac 诊断按 `compiler.err.*` key 归入 syntax / symbol / semantic / other 四桶的分类单位；一条诊断算一个不同出错位置，key 跨版本稳定、文案不稳定。
_Avoid_: 错误类型、错误类别、诊断族

**修复族 (Repair Family)**:
共享**一份识别判据**与**一份验收读数**的一组输出修复；v0.3 的施工与重签单位（一个族一个提交节奏、一次全量**重签**、一张 delta 表），也是提交说明、风险归属与决策落点矩阵的行单位（[规格](docs/spec/kurisu-v0.3.md) §2.1）。它**不是**错误族：族是「造成这些错的输出缺陷」，桶是 javac 的读数；一个修复族通常同时让两个桶下降。
_Avoid_: 错误族、修复批次、工作流

**区制 (Regime)**:
一次**整树重编译**实际到达的 javac 阶段（`parse` / `enter` / `attr` / `flow` / `complete`）；解析族有错时语义族一条不出，所以族计数只在同一区制内可比（[ADR 0032](docs/adr/0032-t2-compile-gate.md)）。
_Avoid_: 阶段、停止阶段、phase

**编译门依赖 (Compile Classpath)**:
只服务**可编译性门**的 per-unit 依赖 jar 清单（`MANIFEST.toml` 的 `compile_cp`），与 ADR 0019 §3 的 javac classpath、运行时 classpath 并列为第三条；不喂给解压运行。
_Avoid_: 依赖清单、第三方依赖
