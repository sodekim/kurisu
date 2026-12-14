# `for` 初始化器、数组类型与多维数组的输出形态

> 票：[#74 参考实现：for 初始化器、数组类型与多维数组](https://github.com/sodekim/kurisu/issues/74)（map [#73](https://github.com/sodekim/kurisu/issues/73)）
> 分支：`research/v03-emitter-shapes` · 日期：2026-12-14 · 基线：`main@cac8765`（v0.2）
> 参考实现快照（行号以此为准）：
>
> - CFR `0.152` @ `c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a`
> - Procyon `0.6.0` @ `fa38a90eb74deaa4906a707fc851609064ad510a`
> - Vineflower `1.12.0` @ `b8273988af850e8cfb234ca08d129058502b032f`
> - JLS / JVMS：Java SE 8 版
>
> 引用约定：`文件:行` 指上面 commit 的仓库文件，路径相对各仓库根；JLS/JVMS 用节号；§5 是本地实验（只验证机制，不作为权威）。没有复制参考实现代码，算法一律用自然语言重写。完整链接见 §6。

---

## 结论

1. **三个症状落在两条规则上，不是三个独立缺陷族。** `for` 初始化器的症状全部是「`Stmt::For.init` 允许任意语句列表」这一个缺口；数组类型与 `new ... = ...` 是「`ClassRef` 可以持数组描述符、打印面却不认」这一个缺口的两种表现。修规则比逐族打补丁小。
2. **Java 8 的 `ForInit` 只有两种合法形态**：`StatementExpressionList` 或**一条** `LocalVariableDeclaration`（后者只有一个类型 + 若干 declarator）；`ForUpdate` 只允许 `StatementExpressionList`，声明永远非法。`for (int i = 0, int j = n; ...)`、`for (int i = 0, long k = 1L; ...)`、`for (i = 0, int j = 0; ...)` 都是语法错误（JLS 8 §14.14.1、§14.4；javac 8 实测 `error: <identifier> expected` / `not a statement`）。**没有一个合法写法能表达「同一 init 里两种类型」**，遇到这种形态只能拆到 `for` 外或退回 `while`。
3. **三个参考实现都不会打印重复类型，因为它们的 init 形状本身就装不下多条声明。** CFR 的 init 是**一个** `AssignmentSimple`；Vineflower 是**一个** init exprent（`initExprent.get(0)`）；Procyon 的 init 是语句列表，但它只在「同类型后缀」上合成**一条** `VariableDeclarationStatement`，前缀留在 `for` 外。Procyon 是唯一能原样输出 `for (int i = 0, j = n; ...)` 的一家（§5.3）。
4. **数组类型在三家都是「常量池/描述符边界解码一次」**：CFR 的 `ConstantPoolEntryClass` 对以 `[` 开头的名字走描述符解析；Vineflower 的 `VarType` 把描述符折成 `base + arrayDim`；Procyon 的每次 class 常量查找都走 `parseTypeDescriptor`。它们的类型模型里**根本不存在「类名是 `[I`」这种状态**。kurisu 的漏点在 `StackMapTable` 边界：`FrameType::Object(ClassRef)` 原样保存 `[I`，`frame_type_ref` 直接把它包成 `TypeRef::Class`（§5.2 有复现）。
5. **多维数组的创建/存储不需要新 IR 形状**（ADR 0007 的 `NewArray { array, given }` + `1 <= dims <= rank` 已经够用），缺的是一条打印规则：`new T[n]` 后面接 `[i]` 时必须加括号。JLS 15.10.1 的语法是 `new Type DimExprs [Dims]`，`Dims` 之后不可能再有 `DimExpr`，所以 `new byte[1][][0] = p` 解析不出来；`(new byte[1][])[0] = p` 合法且语义不变（§5.4 实测）。Vineflower 与 Procyon 都有一条显式「数组创建作为下标目标要加括号」的规则，CFR 靠 SSA 冷凝器不让创建进 lvalue 位置。
6. **落点**：`loop_form` 增加「init 同质性 + 同类型后缀」规则并修一处作用域判定（`lvalue_reads(LValue::Local)` 恒 `false` 会让循环变量在循环后被写时失去作用域，§5.5 有复现）；`emit` 把 init 从「逐条渲染再 join」改成「一条类型 + 多 declarator」并拒绝非法形态；`model`/`lift` 让 `FrameType::Object` 持 `TypeRef`；`LValue::Array`/`ArrayLoad` 对 `NewArray` 操作数加括号。四处都是小改，但 `For.init` 的不变量与输出合法性属于契约面，建议按 ADR 0004 的既有约定新开一条 ADR（不新增 IR 变体，见 §4.6）。

---

## 1. Problem

map #73 的整树编译门给出的事实（release 构建，`main@cac8765`）：

| 单元 | 输出文件 | 带 `javac` 错误的文件 | 错误数 |
| --- | ---: | ---: | ---: |
| `rt` | 12,980 | 1,095（8.4%） | 12,840 |
| `guava` | 718 | 11（1.5%） | 100 |
| `commons_lang3` | 236 | 1（0.4%） | 4 |

`rt` 的错误族集中：`for` 初始化器多声明/赋值混排 **817** 个文件；数组描述符当类型 **349** 个文件；两者重叠 88；合计 1,078/1,095 = **98.4%**。剩余 17 个是匿名类 `$N` 被打印成 `.N`、多维数组 `new byte[1][][0] = …` 等。

票 #74 要回答三件事：

1. `for` 的初始化器里有多个声明（同类型/不同类型）、赋值与声明混排时，参考实现输出什么形态；作用域、求值顺序、名字冲突怎么处理；javac 的语法限制是什么。
2. `ClassRef` 的数组描述符如何打印成源码类型；cast、字段/方法签名、局部变量声明是否同一路径。
3. `new byte[1][]`、`new byte[1][][0] = p1` 这类形态在 IR/emit 里应长什么样。

范围严格按票面：只研究这三种形态，不扩展到 v0.3 的 Out of scope（注解、`x++` 作值、abrupt finally、Java 9+ 等）。

---

## 2. Findings

### 2.1 `for` 初始化器：Java 8 只允许两种形态

JLS 8 §14.14.1 的语法（[§14.14.1](https://docs.oracle.com/javase/specs/jls/se8/html/jls-14.html#jls-14.14.1)）：

```text
ForInit:   StatementExpressionList | LocalVariableDeclaration
ForUpdate: StatementExpressionList
```

`LocalVariableDeclaration` 是「一个 `UnannType` + 一个 `VariableDeclaratorList`」（JLS 8 §14.4），所以**一条声明里的所有 declarator 共享同一个类型**。两点直接结论：

- `for (int i = 0, j = n; ...)` 合法（一个类型，两个 declarator）；
- `for (int i = 0, int j = n; ...)`、`for (int i = 0, long k = 1L; ...)` 非法（重复类型 / 两个类型）；
- `for (i = 0, int j = 0; ...)`、`for (int i = 0, i = 1; ...)` 非法（声明只能整条出现，且不能出现在表达式列表里）；
- `ForUpdate` 永远不能声明变量。

javac 8 的实测错误（§5.1 的命令）：

```text
error: <identifier> expected      at  for (int i = 0, int j = n; ...)
error: not a statement
error: ')' expected
error: ';' expected

error: '.class' expected          at  for (i = 0, int j = 0; ...)
error: not a statement
error: illegal start of expression
```

也就是说，**「同一 init 里两种类型」在 Java 8 里没有任何合法写法**，只能把其中一部分挪到 `for` 前面，或整段退回 `while`。

作用域（JLS 8 §6.3）：`ForInit` 声明的变量，作用域是它自己的 initializer、右侧其余 declarator、`Expression`/`ForUpdate` 与循环体。把声明挪到 `for` 之前是**放宽**作用域；把循环前的声明挪进 init 是**收窄**作用域——后者只有在循环之后不再引用该变量时才是安全的（见 §2.4）。

求值顺序（§14.14.1.1）：表达式列表从左到右求值；声明「按一条出现在块里的局部变量声明语句执行」，declarator 也自左向右。因此**前缀外提、后缀留在 header** 是保序的；把后缀单独外提（跨过前缀）会改顺序。

### 2.2 kurisu 的 `For.init` 现状

IR-B 的形状是 `Stmt::For { init: Vec<Stmt>, cond, update: Vec<Stmt>, body }`（`src/ir/body.rs:58-63`），契约只说「`init`/`update` 逐条渲染」（`src/emit/CONTRACT.md:290`），没有同质性约束。

`loop_form` 的 `try_for` 会**无条件**把紧邻 `while` 之前的 `VarDecl`（只要循环后不读）和 `Assign` 扫进 `init`（`src/passes/loop_form.rs:243-256`），**不检查类型，也不检查这些声明是否与循环有关**。`emit` 再把每个 `VarDecl` 各渲染一次 `Type name = init`，用 `", "` 连接（`src/emit/render.rs:1477-1529`、`for_clause_text` 在 `1905-1936`）。于是：

```java
for (int i = 0, j = n; i < j; i++, j--) { ... }      // 源码
```

被写成（§5.1 实测）：

```java
for (int i = 0, int j = n; !(i >= j); j += -1) { ... }
```

两条声明是同一个 `TypeRef` 时都重复类型；两条类型不同（`int` + `long`，§5.1 的 `ForDiffTypes`）时同样重复类型且根本无法合法化：

```java
for (int i = 0, long k = 1L; !(i >= n); i++) { ... }
```

`for_clause_text` 对 `VarDecl` 无条件写类型，是这条缺陷的最后一环；`init` 由 pass 生成、不由源码语法约束，所以它没有「一条声明」的概念。

### 2.3 参考实现的 init 形态

| | init 的数据形状 | 多声明时 | 不同类型时 | 声明+赋值混排 | 观察到的输出 |
| --- | --- | --- | --- | --- | --- |
| CFR 0.152 | **一个** `AssignmentSimple`（`ForStatement.java:22`） | 不合并：只把**循环变量**那一条搬进 header，其余留在 `for` 前 | 留在外面 | 赋值进 header，声明留在外面 | `int i = 0; for (int j = n; i < j; ++i, --j)` |
| Procyon 0.6 | 语句列表（`ForStatement.java:25,60`） | **同类型后缀**合成一条 `VariableDeclarationStatement`（多 declarator） | 切到下一个同类型后缀；样本里因前置声明打断收集，直接保留 `while` | init 只收紧邻的赋值语句，前置声明打断收集 → 保留 `while` | `for (int i = 0, j = n; i < j; ++i, --j)` |
| Vineflower 1.12 | **一个** init exprent（`DoStatement.java:129-134`，`initExprent.get(0)`） | 不合并：只搬紧邻的一个赋值，其余留在外面 | 不形成 `for`，保留 `while` | 不形成 `for`，保留 `while` | `int i = 0; for (int j = n; i < j; j--)` |

#### CFR

- `ForStatement` 持有 `AssignmentSimple initial` + `List<AbstractAssignmentExpression> assignments`（`ForStatement.java:22-23`），dump 时 `initial` 只打一次，`assignments` 用逗号连接（`ForStatement.java:48-60`）。
- `StructuredFor.dump` 只在 `isCreator` 为真时把它打成声明 `Type name = value`；否则打赋值（`StructuredFor.java:61-84`）。`markCreator` / `canDefine` / `findCreatedHere` 都只接受**一个**被创建的 `LValue`（`StructuredFor.java:139-164`）。
- 哪个赋值能搬进 header 由 `findMovableAssignment` 决定：只沿**单一前驱链**回溯，且右值用到的版本在 header 处必须仍有效（`WhileRewriter.java:281-308`）；`WhileRewriter.java:247-255` 只搬这一条，其余一律 `nopOut`。
- 实测（§5.3）：`twoDecls` → `int i = 0; for (int j = n; i < j; ++i, --j)`。**CFR 会移动声明位置**：`ForDiffTypes` 里源码顺序是 `int i = 0; long k = 1L;`，CFR 输出 `long k = 1L; for (int i = 0; …)`，把 `k` 提到了 `i` 之前。对常量无害，但对有副作用的 initializer 就是重排；`isMovableUnder` 只守循环变量自己的赋值，不守别的声明。这条**不要照抄**。

#### Procyon

- `ForStatement` 的 initializer 是 `Statement` 子节点集合（`ForStatement.java:25,60-66`），打印时 `writeCommaSeparatedList(node.getInitializers())`（`JavaOutputVisitor.java:2744-2763`）。
- `ConvertLoopsTransform` 只在循环**紧邻前面**收集 `ExpressionStatement` 形态的赋值，且要求与条件/更新相关（`ConvertLoopsTransform.java:285-320`）；遇到第一条不相关的语句就停，`initializers` 为空则**不造 `for`**（`ConvertLoopsTransform.java:321-324`）。
- 形成 `for` 之后，`canInlineInitializerDeclarations` 找「同类型后缀」：每个 init 必须是对简单标识符的赋值；变量必须有一条**可在循环处移动**的 `VariableDeclarationStatement`；变量名不重复；**类型必须相等**，一变就把候选起点重置（`ConvertLoopsTransform.java:426-496`）。随后把前缀原地留在 `for` 前，后缀合成**一条** `VariableDeclarationStatement`，每个 `name = value` 变成一个 `VariableInitializer`（`ConvertLoopsTransform.java:350-390`）。
- 这条规则天然保序（前缀原地、后缀按原顺序成一个 declarator 列表），也天然只能产生一种类型。实测能原样还原 `for (int i = 0, j = n; …)`（§5.3）。

#### Vineflower

- `DoStatement.Type.FOR` 的三个槽 `initExprent` / `conditionExprent` / `incExprent` 都是「列表但只用下标 0」（`DoStatement.java:21-30,37`），dump 直接 `initExprent.get(0)`（`DoStatement.java:129-145`）。
- for 化在 `MergeHelper`：`initDoExprent` 只能取**紧邻前驱基本块的最后一条** exprent，且必须是 `AssignmentExprent`（`MergeHelper.java:388-402`）；只有这样才能 `hasinit`。`MergeHelper.java:460-476` 再检查 init 变量确实出现在条件或更新里，然后 `setLooptype(Type.FOR)` 并搬这一条。
- 因此 VF 的 header 最多一条赋值；前面还有别的声明时，它要么只搬一条（`twoDecls`），要么根本不造 `for`（`ForDiffTypes`、`hoistMixed`）。实测见 §5.3。

### 2.4 作用域与 kurisu 的第二条同源缺陷

`loop_form` 在决定「这个 `VarDecl` 能不能搬进 header」时用 `used_after`，它数的是**读**（`src/passes/loop_form.rs:681-686`），而 `lvalue_reads(LValue::Local(_))` 恒为 `false`（`src/passes/loop_form.rs:760-768`）——也就是说**循环之后对该变量的写不算「用过」**。于是下面这段可以编译的源码：

```java
int i = 0;
while (i < n) { i++; }
i = 5;              // 循环后写，无人读
return 0;
```

被输出成（§5.5 实测）：

```java
for (int i = 0; !(i >= n); i++) { }
i = 5;
return 0;
```

javac：`error: cannot find symbol — variable i`。这不是「重复类型」的变体，而是**作用域收窄**：声明进了 `for`，后面的写还在块里。`emit` 无法补救，必须由 `loop_form` 的「用过」判定把写也算进去（把 `LValue::Local` 的比较改成 `true` 即可；对 `ForEach` 的两处 `used_after` 也只是更保守，不会错）。

名字冲突不是问题：`names` 保证方法内变量名唯一（`src/passes/names.rs:1-8`，`used.insert` 在 `:81`），放宽作用域不会撞名；收窄作用域才会（上面这条）。

### 2.5 数组类型：描述符可以出现在哪些「类型位置」

JVMS 8 §4.4.1 明确写着：`anewarray` / `multianewarray`（以及任何 `CONSTANT_Class`）可以引用数组「类」，**这时类的名字就是数组描述符**。§4.7.4 的 `Object_variable_info` 指向 `CONSTANT_Class`，所以 `StackMapTable` 的 Object 类型同样可能带描述符。javac 8 自己就这么发（§5.2 的 `javap`）：

```text
StackMapTable: number_of_entries = 2
  frame_type = 252 /* append */
    locals = [ class "[I" ]
```

所以「`ClassRef` 里可能是 `[I`」是事实，不是构造错误。ADR 0007 也正是这么定义 `ClassRef` 的（`src/model/descriptor.rs:7-9`；`Invoke.owner` 拿 `[I` 的 `clone` 调用）。但这只允许作为**身份**（owner、`Ctx` 查询键、import 收集的输入），不能进**打印的类型**。

`TypeRef` 已经有独立的数组变体（`src/model/descriptor.rs:127-133`，`Array(base, rank)`），打印时补 `[]`（`:196-206`）。所以正确形态是：**任何来源的「类常量」在变成 `TypeRef` 时都要先解描述符**，`TypeRef::Class` 的名字里不允许出现 `[`。

### 2.6 kurisu 的漏点：`StackMapTable` 边界没有解码

调用链是：

1. `classfile::frame_entry` 把 `VerificationType::Object { class_name }` 原样塞进 `FrameType::Object(ClassRef::new(class_name))`（`src/classfile.rs:436-447`）；
2. `lift::frame_type_ref` 把它直接包成 `TypeRef::Class`（`src/lift.rs:2290-2296`）；
3. `refine_var` / `refine_value` 用这个类型填**尚未解析**的 `TypeVar`（`src/lift.rs:1549-1671`、`2255-2289`）；
4. `NameTable` 对 `TypeRef::Class` 走 `ClassRef::source_name()`（`src/emit/name_table.rs:79-84`），`[I` 原样、`[Ljava/lang/String;` 变成 `[Ljava.lang.String;`。

同一份代码里已经有正确写法：`class_literal_type` 对以 `[` 开头的名字调 `parse_field_descriptor`（`src/classfile.rs:886-895`）。帧这边漏了这一步。

复现（§5.2）：无 LVT 的 class 里 `int[] x = b ? null : p;`，`aconst_null` 的类型变量是开放的（`src/lift.rs:768-777`）——三元汇合时被帧里的 `[I` 填上，于是输出 `[I t0;`、`([I) (...)`，`body` dump 直接显示 `decl x3.0 : [I`。同一份源码加 `-g`（有 LVT）就不再复现，这与语料里 349 个文件只占 2.7% 的比例吻合：`refine_*` 只在类型变量尚未解析时才生效（`src/lift.rs:2255-2274`），而 LVT 通常先给出类型。

### 2.7 参考实现：在边界解码一次

- **CFR**：`ConstantPoolEntryClass.convertFromString` 对以 `[` 开头的名字调 `ConstantPoolUtils.decodeTypeTok`（`ConstantPoolEntryClass.java:50-56`、`ConstantPoolUtils.java:66-108`），得到 `JavaArrayTypeInstance`；后者 dump 成「底层类型 + 每个维度一个 `[]`」（`JavaArrayTypeInstance.java:110-136`）。`StackMapTable` 虽然被解析，但源码注释写明「Currently unused」（`AttributeStackMapTable.java:52-56`），所以 CFR 没有这条泄漏面。
- **Vineflower**：`VarType(String signature)` 直接数 `[` 得到 `arrayDim`，剥掉后只剩 base kind 与类名（`VarType.java:88-127`）；类型模型里没有「名字带 `[` 的对象类型」。`ExprProcessor` 的 `new`/`anewarray`/`multianewarray` 也从描述符算 rank（`ExprProcessor.java:506-518`）。
- **Procyon**：`MetadataParser.parseTypeDescriptor` 对 `[` 开头走签名解析（`MetadataParser.java:120-128`）；`ClassFileReader` 的每一次 class 常量查找（`Scope.lookupType`）都从这条入口走（`ClassFileReader.java:1487-1495`）；`ArrayType` 的名字是「元素名 + `[]`」，内部名才是 `[` + 元素内部名（`ArrayType.java:34,61-64`）。

三家是同一个模式：**数组是类型模型里的一等形态，描述符只活在常量池/元数据边界**。这正是 kurisu 的 `TypeRef::Array` 想要的约束，只是帧边界破例了。

### 2.8 多维数组创建与存储

IR-A/IR-B 的形状已经够用，不需要新变体：

- `ValueOp::NewArray { array: TypeRef }`，`args.len()` 就是「给了几维」，`1 <= args.len() <= rank`（ADR 0007；`src/ir/CONTRACT.md` §3.2）。
- IR-B `ExprKind::NewArray { elem: TypeRef, dims: Vec<Expr> }`，`elem` 是**完整数组类型**（`Array(base, rank)`），打印 `new base[d0]…[dk-1]` 再补 `rank-k` 个 `[]`（`src/ir/body.rs:218-221`、`src/emit/render.rs:2436-2447`）。`anewarray [B` 因此是 `elem = byte[][]`、`dims = [1]` → `new byte[1][]`，与三家一致。
- 数组存储是 `LValue::Array { array, index }`（`src/ir/body.rs:179-182`），打印 `array[index]`（`src/emit/render.rs:2027-2052`）。

问题只在打印优先级。`lvalue_text` 用 `PREC_POSTFIX` 渲染 array 操作数，而 `ExprKind::NewArray` 也返回 `PREC_POSTFIX`（`render.rs:2436-2447`），于是没有括号：

```text
new byte[1][]  +  [0]  =  new byte[1][][0]
```

再拼上 ` = p1` 就是语料里的那条。`ArrayLoad` 的 rvalue 路径同样（`render.rs:2354-2358`），所以 `(new int[3])[0]` 也会被写成 `new int[3][0]`。

语法依据是 JLS 15.10.1：`new PrimitiveType DimExprs [Dims]` —— 尺寸维度只能是一段连续前缀，`Dims` 之后不能再出现 `[expr]`。注意与两种合法形态区分：

- `new int[]{1, 2}[0]` **合法**：带初始化列表的创建是一个完整 primary，后面的 `[0]` 是数组访问；
- `(new int[3])[0]` **合法**（§5.4 实测）；`new int[3][0]` 作为数组访问的写法**不合法**（它会被读成一次 2 维创建）。

三家都有显式规则：

- **Vineflower**：`ArrayExprent.toJava` 在 `array.getPrecedence() > getPrecedence()` 时加括号，但对 `NewExprent` 有一条 `canSkipParenEnclose`：只有「直接数组初始化」或「有显式元素」才跳过括号（`ArrayExprent.java:73-104`）。也就是 `new T[]{...}[i]` 不加、`new T[n]` 加。
- **Procyon**：中心化括号 pass 的 `visitIndexerExpression` 对 `ArrayCreationExpression` 目标显式加括号，除非它有非空 initializer（`InsertParenthesesVisitor.java:166-176`，注释里就写着 `(new int[1])[0]`）。
- **CFR**：`ArrayIndex.dumpInner` 反而**故意**对 `AbstractNewArray` 用最高优先级、不加括号，为的是 `new int[3].length` 不加多余括号（`ArrayIndex.java:60-73`）；它靠 SSA 冷凝器禁止把数组创建重排进 lvalue（`LValueAssignmentAndAliasCondenser.java:441-455` 的注释与 `!array instanceof LValueExpression` 检查），以及 `AnonymousArray` 把「一次定长创建 + 连续 `0..n-1` store」折成 `new T[]{...}`（`AnonymousArray.java:27-99,116-140`，匹配条件是 `numSizedDims == 1`，所以多维字面量也能逐层折）。对 kurisu 来说，CFR 的做法依赖一个我们没有的冷凝器不变量，不如直接加括号。

多维创建的打印形态三家一致：CFR `NewObjectArray` 打「被分配切片的类型 + 已给维度 + 剩余 `[]`」（`NewObjectArray.java:61-69`）；VF `NewExprent` 按 `newType.arrayDim` 循环、前 `lstDims.size()` 个打尺寸（`NewExprent.java:495-505`）；Procyon `MultiANewArray` 从操作数类型算 rank、`dimensions` 进 `getDimensions()`、剩余进 `additionalArraySpecifiers`（`AstMethodBodyBuilder.java:836-858,967-980`）。没有一家把 `ClassRef` 当类型打印。

---

## 3. Per-implementation：边界与可借鉴/不可借鉴

### 3.1 CFR 0.152

- **优点**：init 的数据形状决定了它不可能打印重复类型；数组类型在常量池入口就解码；多维「尺寸维度 + 空维度」分两段打印，`dims <= rank` 天然支持。
- **不可照抄**：为了只保留一条 init，CFR 会把循环变量之外的声明**挪到 header 前面**，在 `ForDiffTypes` 里实际把 `long k` 提到了 `int i` 之前（`WhileRewriter.java:281-308` 只守循环变量的 SSA）。kurisu 若照抄，会在 initializer 有依赖/副作用时改语义；用「前缀外提、后缀留 header」就不会。
- **可借鉴**：`for` 化只搬**一条**声明/赋值这个上限，是「同质 init」规则的保守版本；对 817 个文件里的同类型多声明，CFR 会退化成 `int i = 0; for (int j = n; …)`（合法但不是原形），Procyon 的形态更接近源码。

### 3.2 Procyon 0.6.0

- **优点**：唯一能还原 `for (int i = 0, j = n; …)` 的实现；它的 `canInlineInitializerDeclarations` 把「同类型、可移动、名字不重复、前缀外提」四件事写全了（`ConvertLoopsTransform.java:426-496`），是 kurisu 规则最直接的原型。
- **边界**：同类型判定用的是 `Variable` 的 `TypeReference` 相等；类型不同就重置候选起点，最终只把最后一段同类型后缀写进 header，其余留在外面。它**不会**为了让更多 init 进 header 而做类型提升/合并，这正是 kurisu 应该有的边界。
- **注意**：Procyon 的 init 列表里只有 `ExpressionStatement`（赋值），声明是之后由 `VariableDeclarationStatement` 合成的（`ConvertLoopsTransform.java:350-390`）；所以「声明+赋值混排」在它这里根本到不了打印阶段。

### 3.3 Vineflower 1.12.0

- **优点**：把「init 只有一个 exprent」写死在数据结构里（`DoStatement.java:21-30,129-145`），从根上排除非法形态；对拿不准的形状直接保留 `while`（`ForDiffTypes`、`hoistMixed` 的实测）。
- **边界**：正因为只搬一条，它会把 `for (int i = 0, j = n; …)` 退化成 `int i = 0; for (int j = n; …)`，丢一点形状；对 v0.3 的编译门足够，但不是 kurisu 想要的最终形态。
- **可借鉴**：「拿不准就不造 `for`」是比「造一个非法 `for`」更好的失败方向，可作为 kurisu 同质规则的第二档。

---

## 4. Recommendation（落到 kurisu 的 IR-B/emit 面）

### 4.1 `loop_form`：先把「用过」算对

`used_after` 必须把**写**也算作引用，否则 §2.4 的 `cannot find symbol` 无法在 pass 层挡住。具体是把 `lvalue_reads` 里 `LValue::Local(_) => false` 改成「等于目标 `local` 时为 `true`」（或另加 `writes_local`），并把函数改名为 `lvalue_refs` 之类以免语义漂移（`src/passes/loop_form.rs:760-768`，调用点在 `:79-81`、`:117`、`:243-256`）。这只是让 hoist 更保守，不会引入新的形态。

### 4.2 `loop_form`：只把「同质后缀」放进 `For.init`

在 `try_for` 算出 `init` 候选之后、构造 `Stmt::For` 之前：

1. 求**最长可打印后缀** `split`：
   - `init[split..]` 全是 `VarDecl` 且它们的 `types.resolved(ty)` **两两相等**；或
   - `init[split..]` 全不是 `VarDecl`（只有 `Assign`，`Expr` 理论上不可达但可接受）。
2. 只把 `init[split..]` drain 进 `For.init`，`init[..split]` 留在原位置（`for` 之前）。`split == 0` 就是今天的整段搬入；单条语句永远自成一个同质后缀，所以 `split` 总是存在。

这条规则同时解决 §2.2 的重复类型与 §2.4 的作用域收窄，并且：

- **保序**：前缀原地、后缀按原顺序进 header（JLS 14.14.1.1 的左到右不变量）。
- **保作用域**：后缀里的声明仍然只在 `for` 内可见（和原来一样）；前缀里的声明被放宽到外层块，但 `used_after` 已经保证循环后不再引用（§4.1 之后连写也算），`names` 保证不会撞名。
- **不引入类型提升**：只认相等，不做 `int`→`long` 之类兼容合并；类型不同就切到下一个后缀。
- **与参考实现对齐**：同类型多声明 → `for (int i = 0, j = n; …)`（Procyon）；不同类型 → `int i = 0; for (long k = 1L; …)` 或退回 `while`（CFR/VF 各自的选择之一）。
- **不做的事**：不搬「与循环无关、但恰好在前面」的声明进 header。`try_for` 现在的扫描对 `VarDecl` 没有相关性检查（`loop_form.rs:243-256`），`ForDiffTypes` 的 `long k` 就是这样进去的；有了同质规则它会留在外面，但更稳的是顺手加一条「只搬条件/更新/体里用到的局部」的过滤——这条属于同一区域的加固，可独立决定。

### 4.3 `emit`：一条类型 + 多 declarator，其余形态拒收

把 `Stmt::For` 的渲染从「逐条 `for_clause_text` 再 `join(", ")`」改成 `for_init_text(&[Stmt])`：

- 空 → `""`；
- 全 `VarDecl`：取第一个的类型（`debug_assert` 其余相等），输出 `T a = e0, b = e1, c`；每个 declarator 复用现有的名字/初值渲染，**类型只出现一次**；
- 不含 `VarDecl`：逐条渲染 `Assign`/`Expr`，用 `", "` 连接（即今天的行为）；
- 出现「`VarDecl` 在非声明之后」或「两个不同 `TypeRef`」：返回 `DiagError::Unrepresentable`（方法级占位），**绝不**打印非法文本。这是防御性分支，正常不可达。

`update` 侧单独一个 `for_update_text`，只接受 `Assign`/`Expr`，`VarDecl` 一律 `Unrepresentable`（JLS 的 `ForUpdate` 没有声明形态；`try_for` 也不会产生）。

现有 `for_clause_text`（`src/emit/render.rs:1905-1980`）可以拆成「declarator 渲染」与「表达式渲染」两个小函数复用；`Stmt::For` 的 line 组装（`render.rs:1526-1530`）不变。

### 4.4 数组类型：帧边界解码，`TypeRef::Class` 不允许描述符

两种实现强度，建议按 B 做（更符合仓库「一个事实一个落点」的写法）：

- **A（最小）**：`lift::frame_type_ref` 遇到 `ClassRef` 以 `[` 开头时走 `parse_field_descriptor`（`src/classfile.rs:886-895` 已有同一逻辑可复用），解析失败则放弃这条帧证据（`frame_type_ref` 返回 `None`，不影响方法其余部分）。
- **B（结构性，推荐）**：把 `model::FrameType::Object(ClassRef)` 改成 `FrameType::Object(TypeRef)`（`src/model/mod.rs` 的 `FrameType`），在 `classfile::frame_entry` 里解码一次（`src/classfile.rs:436-447`），`lift::frame_type_ref` 直接返回克隆（`src/lift.rs:2290-2296`）。代价是 `model`/`classfile`/`lift` 三处 + 两个测试的构造点（`src/lift.rs:3018-3063`）；收益是「帧的 Object 类型是类型，不是类名」成为模型不变量，`TypeRef::Class` 里出现 `[` 在帧来源上不可能。

无论 A/B，都在 `NameTable::type_name`/`class_name`（`src/emit/name_table.rs:54-104`）加一条 `debug_assert!(!class.as_str().starts_with('['))`，让 T0/T1 直接暴露回归；不要在 release 里静默解码（那会让同一条事实有两个落点）。`ClassRef` 本身仍允许数组名（ADR 0007 的 `Invoke.owner`、`classpool` 的 `[` 早退、`hierarchy` 的 `[` 特判都依赖它），约束只加在「从 `ClassRef` 转 `TypeRef`」与「打印类型」两处。

### 4.5 store 目标：`NewArray` 作为数组操作数必须加括号

改动点在两个渲染函数：

- `lvalue_text` 的 `LValue::Array`（`src/emit/render.rs:2027-2052`）：array 操作数是 `ExprKind::NewArray` 时用 `(...)` 包住，`ExprKind::ArrayInit` 不包（`new T[]{...}[i]` 合法且更易读）；
- `expr_text` 的 `ExprKind::ArrayLoad`（`src/emit/render.rs:2354-2358`）：同样规则，保证 rvalue 侧也不会打印 `new int[3][0]`。

语义：当这个数组创建**只**被这次 store 使用时，`(new byte[1][])[0] = p;` 与字节码等价（创建、存、丢弃）；当它还有别的用途时，它本应按 ADR 0002 §3 / ADR 0007 的规则被物化成临时变量（两个 use 以上），括号规则只是兜底。**不要**顺手把多维数组字面量提升成 `ArrayInit`：`array_init` 现在只处理 `elem.rank() == 1`（`src/passes/array_init.rs:70-95`），扩到多维是形状优化，不是 v0.3 的编译门需要的东西。

### 4.6 契约与 ADR

- `src/ir/CONTRACT.md` §5.1：给 `Stmt::For` 加不变量——`init` 要么全是同一 `TypeRef` 的 `VarDecl`，要么不含 `VarDecl`；`update` 不含 `VarDecl`。
- `src/emit/CONTRACT.md` §5.5：`For` 一行从「`init`/`update` 逐条渲染」改成「同质 init 合并为一条声明 + 多 declarator；否则表达式列表」；§5.6 补「`new T[n]` 作为数组操作数必须加括号，`new T[]{...}` 不必」。
- **ADR：建议新开一条（0029 起）**，而不是改 ADR 0013。理由：形状没有新增变体（`For` 仍是 `Vec<Stmt>`），变的是两条**不变量**（`For.init` 同质性、`TypeRef::Class` 不含描述符）和一条**打印规则**（数组创建的括号），属于 ADR 0004 后果里写的「输出层形状变更需要新的 ADR」；ADR 0013 是 v0.1 施工期的加法勘误，语义不同。ADR 内容可以很短：三节对应 §4.2、§4.4、§4.5，加一节「不新增 `DiagCode`、不新增 IR 变体、T2 计数只降」。

### 4.7 失败口径

- **非法的 `For.init`**：`loop_form` 不产生（主保证）；`emit` 命中时返回 `Unrepresentable`（方法占位，仍可编译、计数可见），不返回 `EmitFailed`（那会让整类无输出，代价过大），也不打印非法文本。
- **帧里的数组描述符**：解码成功即正常类型；描述符本身非法（截断等）按软证据丢弃该帧（`DropFrame`），不升级为方法失败——帧本来就是可选的。
- **`new` 作 store 目标**：加括号后总是可打印，不需要失败分支；若未来 `convert` 决定物化，也应保持「一个值两个 use 以上必须物化」的既有口径（ADR 0002 §3）。
- **不新增 `DiagCode`**。这三条要么是正常形态，要么是内部不变量违反（用既有的 `Unrepresentable` 兜底）。

### 4.8 验证（给实现票的最小清单）

T0/T1（`cargo test`）：

- `ForInitSameType`：`for (int i = 0, j = n; i < j; i++, j--)`，golden 必须是 `for (int i = 0, j = n; …)`（一条声明、两个 declarator）。
- `ForInitMixedType`：`int i = 0; long k = 1L; while (i < n) { total += (int) k; i++; }`，golden 必须是合法形态（`int i = 0; for (long k = 1L; …)` 或 `while`），并过 javac。
- `ForInitDeclAssign`：`int total = 0; int i = 0; total = 1; while (i < n) …`，golden 只允许「全是声明」或「全是表达式」。
- `ForScopeWriteAfter`：§5.5 的 `writeAfter`，golden 里循环变量必须仍在循环后可见（或整段退回 `while`）。
- `ArrayFrameType`：`javac -g:none` 的 `int[] x = b ? null : p;`、`String[][] y = b ? null : q;`、`(int[]) o`、`int[].class`、`instanceof int[]`；golden 里不允许出现 `[I`/`[Ljava` 字样，且过 javac。
- `NewArrayStoreTarget`：单元级直接喂 `LValue::Array { array: NewArray, .. }` 的 body（或已有 golden 里出现该形态时）；golden 必须是 `(new byte[1][])[0] = p;`。
- `ArrayLiteralDims`：`new byte[1][]`、`new byte[1][0]`、`new byte[1][][]`、`new byte[][][]{{p},{p}}`（可编译性 + 打印形态）。

T2（整树编译门，新层）：

- 断言 `rt` 的 817 / 349 / 88 三个文件族归零；per-file 计数只降不升；本票不设新率线（map 的决定）。
- 全树 `javac` 的其余错误族（匿名类 `.N` 等）按各自票处理，不在本票的验收里。

### 4.9 明确不做

- 不为「不同类型 init」做类型提升或重新声明（Java 语法不允许，语义也会变）。
- 不复制 CFR 的「移动声明到 header 前」策略（会重排 initializer）。
- 不把多维数组字面量提升成 `ArrayInit`（`array_init` 仍是 rank-1 规则）。
- 不改 `ClassRef` 的「可持数组名」定义（ADR 0007 的 owner 用途仍需要）。
- 不新增 IR 变体、不新增 `DiagCode`、不碰 v0.4 的注解/泛型/实例初始化块。

---

## 5. 本地实验

环境：Windows x64；Temurin 8.0.504+1（javac 8、CFR 0.152、Procyon 0.6.0）；Temurin 25.0.5+8.0.LTS（Vineflower 1.12.0 需要 17+）。fixture 目录在临时目录，不进仓库。

### 5.1 for 形态

源码（`ForShapes.java` / `ForShapes3.java` / `ForDiffTypes.java`，节选）：

```java
for (int i = 0, j = n; i < j; i++, j--) { total += i; }

int total = 0; int i = 0; total = 1;
while (i < n) { total += i; i++; }

int total = 0; int i = 0; long k = 1L;
while (i < n) { total += (int) k; i++; }
```

命令：

```text
javac -g -d classes-* src/*.java
kurisu classes-* -o out-*
javac -J-Duser.language=en -J-Duser.country=US -d recomp out-*/ForShapes3.java
```

kurisu 输出（`out-f3/ForShapes3.java`，原样）：

```java
for (int v1 = 0, int v2 = 1; !(v2 >= p0); v2++) { … }
for (int v1 = 5, int v2 = 0, int v3 = 1; !(v2 >= p0); v2++) { … }
```

`out-fd/ForDiffTypes.java`：

```java
for (int i = 0, long k = 1L; !(i >= n); i++) { … }
```

javac 8 拒绝（`recomp-f3` / `recomp-fd`）：

```text
out-f3\ForShapes3.java:20: error: <identifier> expected
out-f3\ForShapes3.java:20: error: not a statement
out-fd\ForDiffTypes.java:9: error: <identifier> expected
```

`hoistMixed`（`int i=0; long unused=4L; int total=0; while…`）里 `long unused` 被 javac 自己消掉，没有进入 init，所以没有产生「三类型」样本；能产生两种类型的样本是 `ForDiffTypes`。

### 5.2 数组描述符

源码（`CondLeak.java`）：

```java
static int use(boolean b, int[] p) {
    int[] x = b ? null : p;
    return x.length;
}
```

```text
javac -g:none -d classes-nd3 src/CondLeak.java   # 关键：没有 LVT
kurisu classes-nd3 -o out-nd3
```

kurisu 输出：

```java
static int use(boolean p0, int[] p1) {
    [I t0;
    t0 = ([I) (!p0 ? p1 : null);
    [I v0 = t0;
    return v0.length;
}
```

`--dump=body` 的同一方法：

```text
body use (boolean, int[]) -> int access=static
  seq
    decl x3.0 : [I
    assign x3.0
      cast [I  ty=[I  bci=1
        ternary  ty=int[]  bci=1
          …
    decl x2.0 : [I
      local x3.0  ty=[I  bci=9
```

同一源码加 `-g`（有 LVT）就不再复现，输出 `int[] t0;`、`int[] x = t0;`——说明触发条件是「该局部没有 LVT、类型只由帧给出」。`javap -v` 的帧证据：

```text
frame_type = 252 /* append */
  locals = [ class "[I" ]
```

三个参考实现对同一 class（无 LVT 版）都输出 `int[]`：CFR `int[] nArray2 = bl ? null : nArray;`，VF `int[] var2 = var0 ? null : var1;`，Procyon `((int[])(b ? null : array)).length`。

### 5.3 三家对 for 的实测输出

`ForShapes.twoDecls`（源码 `for (int i = 0, j = n; …)`）：

```java
// CFR
int i = 0;
for (int j = n; i < j; ++i, --j) { … }

// Vineflower
int i = 0;
for (int j = n; i < j; j--) { … }

// Procyon
for (int i = 0, j = n; i < j; ++i, --j) { … }
```

`ForShapes3.declThenAssign` / `ForDiffTypes`：

```java
// CFR（ForDiffTypes）
int total = 0;
long k = 1L;
for (int i = 0; i < n; ++i) { total += (int)k; }

// Vineflower（ForDiffTypes）与 Procyon（ForDiffTypes）：不形成 for，保留 while
int i = 0;
long k = 1L;
while (i < n) { … }
```

CFR 在 `ForDiffTypes` 里把 `long k` 提到了 `int i` 之前，是 §3.1 提到的重排证据。

### 5.4 多维创建/存储

源码（`StoreTarget.java`，节选）：

```java
static byte[][] ret(byte[] p) { return new byte[][] { p }; }
static byte[][][] deep(byte[] p) { return new byte[][][] { { p }, { p } }; }
static byte[][][] multi(int n) { byte[][][] m = new byte[1][]; m[0] = new byte[n][0]; return m; }
```

三家的输出（节选）：

```java
// CFR
return new byte[][]{byArray};
return new byte[][][]{new byte[][]{byArray}, new byte[][]{byArray}};

// Vineflower
return new byte[][]{var0};
return new byte[][][]{{var0}, {var0}};

// Procyon
return new byte[][] { array };
return new byte[][][] { { array }, { array } };
```

`new byte[1][][0] = p` 的语法验证（`byte[] p` 形参）：

```text
// (new byte[1][])[0] = p;      → 编译通过（exit 0）
// new byte[1][][0] = p;        → error: ']' expected
//                                 error: not a statement
//                                 error: illegal start of expression
```

即 `(new byte[1][])[0] = p;` 是合法语句，而 `new byte[1][][0] = p;` 连语法都过不去；同一份 `<expression>[0]` 里，`new int[]{1,2}[0]` 与 `(new int[3])[0]` 也都编译通过（javac 8 实测）。

kurisu 的字符串拼装路径（由源码直接推出，无需构造 IR）：`NewArray { elem: Array(byte,2), dims:[1] }` → `new byte[1][]`（`render.rs:2436-2447`）；`LValue::Array` 再追加 `[0]`（`render.rs:2052`），拼成 `new byte[1][][0]`，随后是 ` = p1`。这与 map 记录的语料文本逐字符一致。

### 5.5 作用域收窄

源码（`ForScope.java`）：

```java
static int writeAfter(int n) {
    int i = 0;
    while (i < n) { i++; }
    i = 5;
    return 0;
}
```

kurisu 输出：

```java
static int writeAfter(int n) {
    for (int i = 0; !(i >= n); i++) {
    }
    i = 5;
    return 0;
}
```

javac：`error: cannot find symbol — variable i`。触发点是 `used_after` 只数读（§2.4）。

### 5.6 实验限制

- 没有 `rt.jar`，无法在 1,095 个文件上复算；§5 的样本是按语料错误族的形态手工构造的最小样本。
- `new byte[1][][0] = p` 的**来源**没有构造出来：javac 8 的数组字面量必然同时有「元素 store」和「消费」两个 use，按 ADR 0002 §3 会物化成临时变量；推测语料里的残余来自某个 pass 之后的单用途化，但本票只回答形态与打印规则，来源不影响规则（括号对单 use 形态语义等价）。
- Procyon 的官方 CLI jar 在本地是 404 页面（554 字节），实验用 GitHub release 重新下载的 `procyon-cli.jar`（2,004,704 字节）；源码快照仍是 `fa38a90`。
- CFR 的目录输入在 Windows 上会报「拒绝访问」；实验统一先 `jar cf` 再喂 jar。

---

## 6. Sources

### 6.1 源码快照

| 项目 | 版本 | commit | 本文使用的文件 |
| --- | --- | --- | --- |
| [leibnitz27/cfr](https://github.com/leibnitz27/cfr) | `0.152` | [`c414525`](https://github.com/leibnitz27/cfr/tree/c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a) | `bytecode/analysis/parse/statement/ForStatement.java`、`structured/statement/StructuredFor.java`、`opgraph/op3rewriters/WhileRewriter.java`、`entities/constantpool/ConstantPoolEntryClass.java`、`entities/constantpool/ConstantPoolUtils.java`、`bytecode/analysis/types/JavaArrayTypeInstance.java`、`parse/expression/NewObjectArray.java`、`NewPrimitiveArray.java`、`ArrayIndex.java`、`opgraph/op3rewriters/AnonymousArray.java`、`parse/utils/LValueAssignmentAndAliasCondenser.java`、`entities/attributes/AttributeStackMapTable.java` |
| [mstrobel/procyon](https://github.com/mstrobel/procyon) | `v0.6.0` | [`fa38a90`](https://github.com/mstrobel/procyon/tree/fa38a90eb74deaa4906a707fc851609064ad510a) | `Procyon.CompilerTools/.../languages/java/ast/ForStatement.java`、`JavaOutputVisitor.java`、`ast/transforms/ConvertLoopsTransform.java`、`ast/InsertParenthesesVisitor.java`、`ast/AstMethodBodyBuilder.java`、`assembler/metadata/MetadataParser.java`、`assembler/metadata/ClassFileReader.java`、`assembler/metadata/ArrayType.java` |
| [Vineflower/vineflower](https://github.com/Vineflower/vineflower) | `1.12.0` | [`b827398`](https://github.com/Vineflower/vineflower/tree/b8273988af850e8cfb234ca08d129058502b032f) | `modules/decompiler/stats/DoStatement.java`、`modules/decompiler/MergeHelper.java`、`modules/decompiler/ExprProcessor.java`、`modules/decompiler/exps/NewExprent.java`、`modules/decompiler/exps/ArrayExprent.java`、`struct/gen/VarType.java` |
| kurisu | `0.2.0` | `cac8765`（本文基线） | `src/ir/body.rs`、`src/emit/render.rs`、`src/emit/name_table.rs`、`src/passes/loop_form.rs`、`src/passes/array_init.rs`、`src/classfile.rs`、`src/lift.rs`、`src/model/descriptor.rs`、`src/model/mod.rs`、`src/ir/CONTRACT.md`、`src/emit/CONTRACT.md` |

### 6.2 一手规范

- JLS 8 §14.14.1（basic for、`ForInit`/`ForUpdate`、初始化求值顺序）：<https://docs.oracle.com/javase/specs/jls/se8/html/jls-14.html#jls-14.14.1>
- JLS 8 §14.4（`LocalVariableDeclaration`：一个 `UnannType` + `VariableDeclaratorList`）：<https://docs.oracle.com/javase/specs/jls/se8/html/jls-14.html#jls-14.4>
- JLS 8 §6.3（`ForInit` 变量作用域）、§6.4（遮蔽）：<https://docs.oracle.com/javase/specs/jls/se8/html/jls-6.html>
- JLS 8 §15.10.1（数组创建语法 `DimExprs [Dims]`）、§15.10.3（数组访问）：<https://docs.oracle.com/javase/specs/jls/se8/html/jls-15.html#jls-15.10.1>
- JVMS 8 §4.4.1（`CONSTANT_Class_info` 可以表示数组类，名字是描述符）：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.4.1>
- JVMS 8 §4.7.4（`Object_variable_info` → `CONSTANT_Class`）：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.4>
- kurisu ADR：[0004 输出层](https://github.com/sodekim/kurisu/blob/main/docs/adr/0004-emit-output-layer.md)、[0007 写操作/数组创建/monitor](https://github.com/sodekim/kurisu/blob/main/docs/adr/0007-ir-a-write-array-monitor-nodes.md)、[0013 v0.1 施工勘误](https://github.com/sodekim/kurisu/blob/main/docs/adr/0013-v0.1-implementation-erratum.md)；map [#73](https://github.com/sodekim/kurisu/issues/73)

### 6.3 本地实验材料

- fixture 源码与命令见 §5；目录是临时目录，不提交。
- `javac` 8 的英文错误通过 `-J-Duser.language=en -J-Duser.country=US` 得到。
- Procyon CLI：<https://github.com/mstrobel/procyon/releases/download/v0.6.0/procyon-decompiler-0.6.0.jar>（本地下载 2,004,704 字节）。CFR：<https://repo1.maven.org/maven2/org/benf/cfr/0.152/cfr-0.152.jar>。Vineflower：<https://repo1.maven.org/maven2/org/vineflower/vineflower/1.12.0/vineflower-1.12.0.jar>。
