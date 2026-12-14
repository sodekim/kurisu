# `for` 初始化器的源码形态

状态：草稿（v0.3 规格；编号与章节待 [#90](https://github.com/sodekim/kurisu/issues/90) 收敛）。本 ADR 落定 `Stmt::For.init` 的合法形态、同质切分规则、作用域守卫与 `emit` 的失败口径。输入是 JLS 8 的 `ForInit` 语法、[#74](https://github.com/sodekim/kurisu/issues/74) 的参考实现结论、[ADR 0002](./0002-type-expression-boundary.md)（方法级拒绝、绝不输出不可编译的代码）、[ADR 0004](./0004-emit-output-layer.md)（输出层形状变更需要新 ADR）、[ADR 0006](./0006-local-naming.md)（名字只由 `names` 写）与 `src/ir/CONTRACT.md` §5.1。产品改动只在 `loop_form`、`emit` 与两份契约。

## 背景

JLS 8 §14.14.1 把 `ForInit` 定成两种形态：`StatementExpressionList` 或一条 `LocalVariableDeclaration`；后者是一个类型 + 一个 declarator 列表（§14.4），所以**同一 init 里的所有声明共享一个类型**，而 `ForUpdate` 根本不允许声明。javac 8 对 `for (int i = 0, int j = n; …)`（重复类型）、`for (int i = 0, long k = 1L; …)`（两种类型）、`for (i = 0, int j = 0; …)`（声明混进表达式列表）分别报 `<identifier> expected` / `not a statement` / `.class expected`。

`rt` 的整树编译门把这族错误定位到 817 个文件。根因不在源码语法，而在 `loop_form::try_for`：它把紧邻 `while` 之前的一串 `VarDecl`/`Assign` 无条件扫进 `Stmt::For.init`（`src/passes/loop_form.rs:243-256`），`emit` 再把每条 `VarDecl` 各渲染一次 `Type name = init`、用 `", "` 连接（`src/emit/render.rs:1477-1529`、`for_clause_text` 在 `1905-1980`），于是 IR-B 里允许的「任意语句列表」被原样打印成非法 Java。

`Stmt::For` 的形状本身不用改：`init`/`update` 都是 `Vec<Stmt>`（`src/ir/body.rs:58-63`），`loop_form` 是唯一生产者，`update` 只可能是 `Assign`。需要定的是**不变量**与**切分规则**。

同一段代码里还有一条同源的作用域缺陷：`used_after` 只数读，`lvalue_reads(LValue::Local)` 恒 `false`（`src/passes/loop_form.rs:681-686`、`760-768`），所以循环后对声明变量的**写**不算「用过」。`int i = 0; while (i < n) { i++; } i = 5;` 会被提升成 `for (int i = 0; …) { } i = 5;`，javac 报 `cannot find symbol`（[#74](https://github.com/sodekim/kurisu/issues/74) §5.5 有复现）。

参考实现的形态各不相同：CFR 的 init 是一个 `AssignmentSimple`，但为了只留一条会把 header 声明挪到循环前、重排 initializer；Vineflower 的 init 只取一个 exprent，拿不准就保留 `while`；Procyon 是唯一还原 `for (int i = 0, j = n; …)` 的一家，靠「同类型后缀合成一条声明、前缀外提」且天然保序。

## 决策

**`loop_form` 只把「最长同质后缀」放进 `For.init`。** 在 `try_for` 算出 `init` 候选之后、构造 `Stmt::For` 之前，从候选末尾向前求一个 `split`：末尾是 `VarDecl` 时，向左扩到所有 `resolved` 类型与之相等的 `VarDecl`；末尾不是 `VarDecl` 时，向左扩到所有不是 `VarDecl` 的语句。只把 `init[split..]` drain 进 `For.init`，`init[..split]` 留在原位置（`for` 之前）。单条语句永远自成一个同质后缀，所以 `split` 总存在、`init` 总非空。

同质判据用 **resolved `TypeRef` 的结构相等**：`TypeTable::resolved` 永不漏 `Unknown`（引用回退 `Object`、其余回退 `int`），所以「相等 ⇒ 打印文本相同」是必然的，反向只是少合并一次，仍然合法。`loop_form` 因此要把 `&TypeTable` 穿过 `rewrite`/`promote_seq`/`try_*`（在 `run` 里拆 `body` 的借用）。候选扫描本身不变，**不检查声明与循环的相关性**。

**前缀原地、后缀按原顺序进 header，不允许重排。** 前缀语句留在它们原来的块位置，作用域与提升前完全一致；后缀整体进入 `for` 头，相对顺序不变。JLS §14.14.1.1 的求值顺序（表达式列表从左到右，declarator 也自左向右）因此保持。**不做类型提升**（`int`→`long` 会改语义），**不抄 CFR 的「把后面的声明提前到 header 前」**（会重排 initializer 的副作用）。

**循环后的写也算引用。** `used_after` 的判据从「读」扩到「读或写」：`lvalue_reads` 对 `LValue::Local(t)` 返回 `t == local`（函数改名以免语义漂移）。因此「声明被循环后写」时该声明不搬、整段不提升、循环保持 `while`——`while` 是 `loop_form` 的前态，不提升不是失败，也不需要 `emit` 做任何重写。这条修正同样作用于 `try_array_foreach`/`try_collection_foreach` 的 `used_after`，方向只会更保守。

**IR-B 不变量。** `src/ir/CONTRACT.md` §5.1 增三条：① `For.init` 要么全是 `VarDecl` 且 `resolved` 类型两两相等，要么完全不含 `VarDecl`；② `For.update` 不含 `VarDecl`；③ `init` 允许为空（`emit` 打 `for (; cond; update)`，`loop_form` 实际不产生）。只有 `loop_form` 产 `Stmt::For`；运行在它之后的 pass 必须保持这三条。

**`emit` 一条类型 + 多个 declarator，其余形态拒收。** 把 `For` 的 init 渲染从「逐条 `for_clause_text` 再 `join(", ")`」改成 `for_init_text(&[Stmt])`：空 → `""`；全 `VarDecl` → `T a = e0, b = e1, c`，类型只出现一次（`debug_assert` 其余相等）；不含 `VarDecl` → 逐条 `Assign`/`Expr` 用 `", "` 连接；出现「`VarDecl` 与非声明混排」或「两个不同 `TypeRef`」→ `DiagError::new(Stage::Emit, DiagCode::Unrepresentable, …)`，方法级占位，**绝不打印非法文本**。`update` 走单独的 `for_update_text`，只接受 `Assign`/`Expr`，`VarDecl` 一律 `Unrepresentable`。

**命名与作用域归 `names`，`loop_form` 不命名。** `loop_form` 只搬语句，不重命名、不合成新名字：提升沿用原 `LocalId` 与 `names` 已经定下的名字（ADR 0006 是名字的唯一写者），方法内名字唯一所以不会与循环体的源码变量冲突；进 header 的声明作用域收窄与今天相同，由「写也算引用」的 `used_after` 挡住循环后的引用。

**失败口径不扩容。** 不新增 `DiagCode`、不新增 IR 变体、不用 `EmitFailed`（类级无输出代价过大）、不用 `while` 重写来「救」非法形态。非法 init 只在内部不变量违反时出现，`Unrepresentable` 的爆炸半径（一个方法）正合适。

## 考虑过的选项

- **整段同质才进 header，否则整段留外、`for (; cond; update)`**：被拒。会把 `long k = 1L; for (; i < n; i++)` 这种本可还原成 `for (int i = 0; …)` 的形状丢掉；同质后缀是唯一既保序又最大化 `for` 形态的规则。
- **header 最多一条声明/赋值（CFR/Vineflower 的上限）**：被拒。对同类型多声明（本族的大头 `for (int p = 0, i = 0; …)`）会退化成 `int p = 0; for (int i = 0; …)`，合法但不是源码形状。
- **退回 `while` / 在 `emit` 里把非法 `for` 重写成 `while`**：被拒。`loop_form` 的前态就是 `while`，不提升已经是最小代价；让 `emit` 重写语句树会越过「只渲染 IR-B」的边界。
- **类型提升（`int` + `long` 合并成 `long`）**：被拒。Java 语法不允许两种类型，提升还会改赋值与重载解析的语义。
- **照抄 CFR 的「header 声明提前」**：被拒。CFR 在 `ForDiffTypes` 里把 `long k` 提到 `int i` 之前，会重排 initializer 的副作用。
- **新增 `ForInit` 枚举（`Decl { ty, decls } | Exprs(Vec<Stmt>)`）**：被拒。`Stmt::For` 在 21 个文件里有 73 处引用，新枚举要求所有遍历 `init` 的点改成新形状，换来的只是「唯一生产者 + 唯一消费者」的一条不变量；ADR 0002/0013 的先例是「不新增变体、把不变量写进契约」。
- **保留 `Vec<Stmt>` 但在 `emit` 里切分**：被拒。`emit` 拿不到切分策略需要的「哪些语句留在 `for` 前」，要做到就得在渲染时向前吐语句，等于把 pass 决策复制到输出层。
- **提升候选的相关性过滤（只搬 header 相关的声明）**：被拒（v0.4+）。只改形状、不改合法性，超出 map 的「只修与不可编译/缺类直接相关的根因」。
- **声明拆分保 `for`（`int i; for (i = 0; …)`）**：被拒。为形状多引入一条拆声明规则，还把变量作用域放宽到整个块，收益只有 `for` 外观。
- **新增 `DiagCode::ForInitUnrepresentable`**：被拒。为一条不可达分支扩容原因码，与 ADR 0028 的「不新增」口径一致。

## 后果

- `src/ir/CONTRACT.md` §5.1：`Stmt::For` 增三条不变量（同质 init、`update` 无声明、`init` 可空），并写明「只有 `loop_form` 产 `Stmt::For`」。
- `src/emit/CONTRACT.md` §5.5：`For` 一行从「`init`/`update` 逐条渲染」改成「同质 init 合并为一条声明 + 多 declarator；否则表达式列表」；补一句 `update` 不含声明。
- `src/passes/loop_form.rs`：`try_for` 增切分；`used_after`/`lvalue_reads` 改判据；`rewrite`/`promote_seq` 穿 `&TypeTable`。
- `src/emit/render.rs`：`for_clause_text` 拆成 declarator 渲染与表达式渲染，新增 `for_init_text` / `for_update_text`；`Stmt::For` 的组装行不变。
- 测试：T0 单类 4 条（`ForInitSameType`、`ForInitMixedType`、`ForInitDeclAssign`、`ForScopeWriteAfter`），配 `.java` golden；其中混合与作用域两条再配 body dump golden，钉住「前缀留在 `for` 前、init 只剩后缀」与「退回 `while`」。没有现有 `.java`/`.ir` golden 覆盖多声明 init 或循环后写，所以**现有 golden 的预期变化为零**；任何差异都先定位、不允许顺手重签。
- T2：`rt` 的 `for` 初始化器族（817 个文件）归零是方向；`[compile]` 门的定义与 baseline 重签归 [#79](https://github.com/sodekim/kurisu/issues/79)/[#89](https://github.com/sodekim/kurisu/issues/89)，本 ADR 不设新率线。
- 不新增 IR 变体、不新增 `DiagCode`、不碰 Java 9+ 与其余糖；数组类型与多维数组的输出形态归 [#81](https://github.com/sodekim/kurisu/issues/81) 的独立 ADR。
- 本 ADR 只覆盖 `for` 初始化器。编号 0029 是 `main` 上 0028 之后的下一号，若与其它 v0.3 ADR 撞号，由 [#90](https://github.com/sodekim/kurisu/issues/90) 统一收敛。
