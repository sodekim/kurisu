# 继承信息在类型求解中的边界

状态：已接受（v0.2 规划，2026-12-11）。本 ADR 落定 [map #41](https://github.com/sodekim/kurisu/issues/41) 的票 [#50](https://github.com/sodekim/kurisu/issues/50)，输入是 [ADR 0002](./0002-type-expression-boundary.md)（v0.1 类型面）、[ADR 0014](./0014-input-unit-model.md)（输入单元）、[ADR 0015](./0015-output-unit-local-anon.md)（输出单元）、[ADR 0016](./0016-classpool-read-contract.md)（ClassPool 契约）与研究 [#42](../research/classpool.md)。本文只定「父类/接口在类型面用到什么程度」与降级口径，不实现；产品代码不在本票范围。不重开：ADR 0016 的四态/预算/缺失类静默、ADR 0015 的输出形态、Java 8 / major 52、不自动发现 JDK。

## 背景

v0.1 的 `Ctx` 只有 `impl Ctx for ClassFile`，`super_class()`/`interfaces()` 是 self 方法；类型面只有一处跨类判断：`types::needs_cast` 的 class→class 分支，且只认 `this_class` 的直接父类/接口（`is_supertype`），其余一律插 cast。三元/phi 的类型取某一支（`passes::ternary` 用 `then_.ty`，`types::refine_expr` 从两支重算），合并点 `TypeVar` 里的 `StackMapTable` 证据被丢弃。

v0.1 实测（`temurin-8.0.504+1` 编译，本票基线的二进制）：

- `b ? "s" : Integer.valueOf(1)` → `!b ? 1 : (Integer) "s"`，javac 拒绝（String 不能转 Integer）。
- `b ? objectArray : stringArray` → `(String[]) objectArray`，取 `Object[]` 分支时 CCE。
- `b ? base : derived` → `(Derived) base`，取 `Base` 分支时 CCE。
- `javap` 显示合并点临时量的类型是上下文声明/期望类型：返回 `List` 时为 `List`、返回 `CharSequence` 时为 `CharSequence`、形参 `I` 时为 `I`、上下文 `Object` 时为 `Object`（即使两支有公共类 `AbstractList`）。所以合并点类型是**声明证据**，不是「分支的公共上界」。

v0.1 还有三条明确边界：`@Override` 零输出；`MethodParameters` 不读；`Signature` 只打印不进格。本 ADR 不改变这三条。

> **v0.3 修订（[ADR 0030](./0030-sugar-restoration.md) §5）**：「`@Override` 零输出」被 §9.1 收窄成「只合成 `@Override` 这一种注解，且只是祖先方法的存在性查询」；成员重解析、注解输出框架、`MethodParameters` 与泛型实参推断仍不做。

> 与 ADR 0014/0022 的「单类输入未给 `-cp` 时逐字节保持 v0.1」的关系：本 ADR 的唯一例外是 §2 中**两支类型不同**的三元/phi 形状——v0.1 取某一支，可能取到较窄的一支，产出不可编译或运行期 CCE 的代码。两支类型相同的形状（含声明父类、两支同为 `Derived` 的常见形状）逐字节不变。

## 决策

### 1 继承信息只服务两处

类池/继承遍历在类型面只有两个消费点：

1. **子类型判定**：`needs_cast` 的 class→class 分支，可证 `source <: target` 时省略 cast。
2. **公共上界**：三元/phi 的合并类型为 `Object`/`Unknown` 时，尝试更具体的公共上界。

明确不做：

- 不把继承信息放进 `TypeVar.lower/upper` 的偏序或 `TypeTable::resolved`；格仍按结构相等，`is_subtype` 只在消费点调用。
- 不用继承收窄窄原始（描述符/LVT 仍是唯一声明证据）。
- 不改装箱门（目标类型仍来自声明）。
- 不做数组协变（数组→数组仍按 v0.1 插 cast）。
- 不用继承做成员查找/重解析（`Ctx.field/method/ctor` 仍只直查；字节码描述符是权威）。v0.3 的唯一例外是 `@Override` 的只读存在性查询（§9.1）：它不产生绑定，也不参与任何表达式或类型决策。
- 不做 `MethodParameters`、泛型实参推断与注解输出（`@Override` 由 §9.1 单列）。
- 不把 `Signature` 放进格（ADR 0002 §11）。

### 2 合并点的证据优先级（v0.1 类型面修正）

三元/phi 的类型按以下顺序确定，**绝不取某一支的类型**：

1. 两支都已解且相同（非 `Unknown`/`void`）：用它。这一条保住 v0.1 在「两支同为 `Derived`、合并类型是 `Base`」这类形状上的正确输出。
2. 一支 `Unknown`（典型是 `null`）：用另一支；两支都 `Unknown` 时跳到第 3 条（有已知合并类型就用它，否则落 `Object`）。
3. 合并临时量/被赋值局部的 `TypeVar` 已解、非 `Unknown`/`void`、且不是 `Object`：用它。
4. 合并类型是 `Object` 或 `Unknown`，且两支都是 `TypeRef::Class`：用 §5 的公共上界；不可证则保留合并类型（`Object`）或落 `Object`。
5. 其余（原始/数组/交集/参数化混合）：保留合并类型；没有则 `Object`。

规则适用于引用与原始类型：原始合并点（`char` 对 `int`）也以合并临时量的 `int` 为准，避免把 `int` 截成 `char`。这是 v0.1 的修正，不是新能力。

实现口径：`passes::ternary` 折叠时给 Ternary 一个**独立** `TypeVar`，初值取被赋值局部的已解类型；`types::fine` 只在 Ternary 自己的 `TypeVar` 上细化，不回写被赋值的源码变量（源码变量仍按 LVT/描述符声明）。

后果：单类输入且无 `-cp` 时，两支类型相同的三元/phi 逐字节不变；两支类型不同的形状从「可能取到较窄的一支」变成「按合并点类型可编译」。

### 3 子类型判定：三值、证据与快路径

```rust
enum Verdict { Yes, No, Unknown }
fn is_subtype(&self, from: &ClassRef, to: &ClassRef) -> Verdict
```

- `from == to` → `Yes`。
- `to == java/lang/Object` → `Yes`（JVM 根；不查池）。
- `from == this_class` 且 `to` 是 `this` 的直接父类或直接接口 → `Yes`（本地元数据，不查池；保住 v0.1 的单类行为）。
- `from == java/lang/Object` → 祖先集合 `{Object}`、完整；`to` 不是 `Object` 时回答 `No`。
- `from` 是数组描述符（`[` 开头）：只对 `to == Object` 回答 `Yes`；其余 `Unknown`（数组不进类型面）。
- 其余：取 `from` 的祖先集合（含自身，`BTreeSet<ClassRef>`）。目标在集合里 → `Yes`；集合 `complete && 目标不在` → `No`；否则 `Unknown`。
- 祖先集合由 `HierarchyWalker` 逐步驱动（ADR 0016 §6）：`super_class`/`interfaces` 只经 `Ctx` 直查；每个节点计数；`max_hierarchy_nodes` 超限 → `complete=false`；**当前遍历路径**命中 → 成环，`complete=false`；同一祖先经另一条路径再次到达（diamond revisit，含 `C extends B, I` 且 `B implements I` 的字面形状）只跳过该节点，不报环、不清 `complete`；`Absent`/`Failed`/`Unavailable` → 该分支未知，`complete=false`。`java/lang/Object` 是已知终点，不查它的父类。

`needs_cast` 的 class→class 分支改为：`is_subtype(from, to) == Yes` 时不插 cast；`No`/`Unknown` 维持 v0.1（除 `to == Object`、`from == to` 等既有快路径）。字节码里的 `checkcast` 一律保留，不由继承删除。数组、原始、装箱、`Intersection`、`Unknown` 的既有分支不变；不扩展现有 cast 的 `widens_target` 检查。

### 4 未知的语义

`Unknown` 不猜：cast 照 v0.1 插，公共上界不细化，`@Override` 不打印；**不新增诊断**（ADR 0016 §8 的静默规则）。类型判定本身只消费既有 pool 码 `HierarchyTruncated`/`HierarchyCycle`（每输出单元每类一条）；只有「因缺类做不成某个变换」才由各自的方法级码负责。

### 5 公共上界：极小、可打印、确定性

触发：合并类型是 `Object` 或 `Unknown`，两支都是 `TypeRef::Class`，且两支类型不同（相同已在 §2 第 1 条处理）。合并类型是 `Base`/`List`/`CharSequence` 等非 `Object` 已知类型时不细化——那是上下文声明，优先于任何推断。

算法：

1. 取两支的祖先集合；任一 `complete == false` → 不细化，保留合并类型。
2. 候选 = 两个集合的交集（含 `Object`；交集为空时落 `Object`）。
3. **可打印性过滤**（§6）先于极小化；过滤后为空 → `Object`。
4. 极小化：候选 `C` 非极小，当且仅当存在候选 `D != C` 使 `is_subtype(D, C) == Yes`；`Unknown` 不算 `Yes`。极小的类在单继承下唯一；类与接口不可比时**类优先**；多个极小接口按内部名字节序取最小。
5. 结果写进 Ternary 自己的 `TypeVar`；不可证/无候选 → 保留合并类型（`Object`）。

例子（以下都假设合并类型是 `Object`/`Unknown`，且祖先元数据可见）：`IOException`/`SQLException` → `Exception`；`ArrayList`/`LinkedList` → `AbstractList`；`String`/`Integer` → `Serializable`（`java/io` 字节序在 `java/lang` 前）；两个 `Runnable` 实现类 → `Runnable`；`Dog`/`Cat extends Animal` 且都 `implements Runnable` → `Animal`（类优先）。没有对应祖先元数据时这些例子一律 `Unknown`，保留合并类型。

### 6 可打印类型

公共上界候选必须能在当前输出包里写出源码名：

- 顶层类：`class_flags` 有 `ACC_PUBLIC`，或 `package_of(candidate) == package_of(this_class)`。
- 嵌套类：`enclosing` 链必须可得（缺失即不可打印）；匿名类（`enclosing(candidate).name == None`）一律不可打印；其余按链检查：
  - 最外层就是 `this_class`（同一输出单元、同一 `.java`）→ 可打印（同一文件的访问不受限）；
  - 否则最外层按顶层规则可打印，且从最外层到候选的每一层：同包时拒绝 `ACC_PRIVATE`；跨包时要求 `ACC_PUBLIC`。`protected` 跨包按不可打印处理（当前类不一定是子类）。
- `java/lang/Object` 恒可打印。
- 任何 `class_flags`/`enclosing` 缺失 → 不可打印，候选淘汰；全淘汰 → `Object`。

过滤先于极小化：去掉不可打印的极小类后，可打印的接口/父类可以顶上。

### 7 门面、预算与确定性

- 新增 `TypeHierarchy`（`src/types` 或独立 `src/hierarchy`），按**输出单元**构建，持有 `&dyn Ctx` 与 `HierarchyWalker`；暴露 `is_subtype`、`common_supertype`、`printable`。`drive` 在组装 `PoolView` 后创建，`types::fine` 多收一个参数；`passes` 不直接使用，`Ctx` 形状不变（ADR 0016 §5 的「只直查」）。
- 门面按输出单元缓存祖先集合（`BTreeSet<ClassRef>` + `complete`）、子类型判定与公共上界结果；容量是实现细节、淘汰只影响成本，不影响输出。不新增 `Budget` 字段，复用 `max_hierarchy_nodes` 的每次遍历上限与 `max_external_class_loads` 的既有加载预算；截断/成环的集合标记 `complete=false` 后复用，不反复 IO。
- 单线程，内部可变用 `RefCell`/`Cell`；不引入锁。
- 确定性：祖先集合用 `BTreeSet`；候选与诊断按内部名字节序；`HashMap` 迭代顺序不得进入输出或诊断排序；缓存淘汰不影响结果。
- 诊断：沿用 ADR 0016 的 `HierarchyTruncated`/`HierarchyCycle`，每输出单元每类去重；类型判定不新增码。

### 8 Ctx 与成员签名

- `Ctx` 仍只做直查；ADR 0016 §5 的带 `class` 参数、owned 返回实现后，`TypeHierarchy` 用 `super_class(class)`/`interfaces(class)`/`class_flags(class)`/`enclosing(class)`/`package_of(class)`。
- 字段/方法/构造器的**描述符**仍是类型面的权威：调用点、字段读写、`super(...)` 的实参类型都来自字节码引用，不沿父类重解析成员。继承信息不改变签名打印；`Signature` 仍只打印。
- 不读 `MethodParameters`；参数名仍是 LVT 优先、`p0..pn` 兜底（ADR 0006）。
- 不输出 `@Override`（注解输出不在 v0.2；`analyseOverrides` 类能力留到注解立项之后）。

> **v0.3 修订（[ADR 0030](./0030-sugar-restoration.md) §5）**：`@Override` 改为合成，但只此一种注解，且判定是只读的祖先成员存在性查询（§9.1）；注解输出框架、成员重解析仍不做。

### 9 明确不做与降级表

| 能力 | v0.2 | 降级/理由 |
| --- | --- | --- |
| class→class cast 省略 | ✅ 可证 `Yes` | `No`/`Unknown` 照 v0.1 |
| 公共上界 | ✅ 仅 `Object`/`Unknown` | 不可证 → 合并类型/`Object` |
| 窄原始 | ❌ 不变 | 描述符/LVT 是唯一声明证据 |
| 装箱门 | ❌ 不变 | 目标类型来自声明 |
| 数组协变 | ❌ 不变 | 数组→数组仍插 cast |
| `@Override` | ❌ v0.2 / ✅ v0.3（仅存在性查询） | v0.2 不做注解输出；v0.3 只合成这一种，判定见 §9.1 |
| `MethodParameters` | ❌ | javac 8 默认不写；本票不做，未来需要另开票 |
| 泛型实参推断/继承绑定 | ❌ | `Signature` 只打印（ADR 0002 §11） |
| 成员重解析 | ❌ | 字节码描述符权威；`Ctx` 只直查（`@Override` 的存在性查询不算，见 §9.1） |

| 情形 | 结果 |
| --- | --- |
| `Absent`/`Failed`/`Unavailable`/截断/成环 | `Unknown`：不省 cast、不细化公共上界、保留 v0.1 |
| 合并类型非 `Object` 已知类型 | 原样使用，不查层次 |
| 两支非 `Class`（数组/原始/交集/参数化） | 保留合并类型；无则 `Object` |
| 公共上界候选不可打印/不完整 | 保留合并类型（`Object`） |
| 单类输入无 `-cp` | 两支类型相同的形状逐字节同 v0.1；两支类型不同的形状按 §2 修正 |

### 9.1 `@Override`：存在性查询（v0.3 修订）

`@Override` 是 `RetentionPolicy.SOURCE`，classfile 里没有 `java/lang/Override`，只能从继承关系合成。v0.3 做它，但**只做存在性查询**，判定条件与三态口径见 [ADR 0030](./0030-sugar-restoration.md) §5（本 ADR 不重复）。

划界（本 ADR 的承诺从 v0.1/v0.2 延续下来）：

- **存在性查询 ≠ 成员解析**。查询只回答「祖先里有没有一个方法与该签名构成 override」，产出是一个布尔；它不产生绑定、不改调用目标、不改字段/方法描述符、不进 `TypeVar` 的格，也不让 `Signature` 进格。
- **`Ctx` 只多一条只读面**（按名枚举某类的方法，owned 快照、不含 code，[ADR 0016](./0016-classpool-read-contract.md) §5 修订）；继承遍历仍由 `HierarchyWalker` 驱动，节点上限与防环不动，不新增 `Budget` 字段。
- **三值语义**：`Yes` 才打；`No` 与 `Unknown` 都静默漏打。`Unknown` 永不产生注解（ADR 0023 §4 的「未知走保守输出」在此收窄为「不打」）。
- **不做的部分**：注解输出框架、`MethodParameters`、泛型实参推断与任何形式的成员重绑定。接口里声明的方法一律不打（少打但合法）。

### 10 验证与落点

- T0（#53）：混合引用三元（`String`/`Integer`）、数组三元（两个分支顺序）、`Base`/`Derived` 两个顺序、三级继承链 cast 省略（单元内或 `-cp`）、同一输入无 `-cp` 的 cast 保留对照、`Object` 上下文接口/抽象类公共上界、跨包 package-private 候选过滤、300 层链截断（单测）。每个正例仍走「javac 8 编译 → 运行记 stdout → 反编译 → 重编译 → 运行 diff」。
- T1 golden 钉住上述形状与公共上界选择；T2 不新增 diag 码/指标，jar 语料自然覆盖 cast 省略；`HierarchyTruncated`/`HierarchyCycle` 的 ratchet 在 #51 重录 baseline 时按「每输出单元每类一条」计，不能被查询次数放大。
- **正向 LUB 选择在源码文本上不可观测**：`Ternary` 两支的合并类型只在 `emit::expr_static_type`/`TypeTable` 里存在，源码既不打印类型变量也不打印 LUB，两个候选上界只要都「可赋值」就产出同一份 `.java`。所以「取外部祖先/取更近的公共上界」不能用 golden 断言，只能由 IR 级单测钉住（`TypeTable` 的已解类型 + `Lub` 选择），T1 只能反向确认「不出现不该有的 `cast`」。验收口径同此。
- 单类输入的无 `-cp` 回归 fixture 必须钉住一个两支同类型的正常三元，证明 §2 只改两支类型不同的形状。
- 落点：`src/types` 的 `needs_cast`/Ternary 分支、`passes::ternary` 的类型种子、新增 `TypeHierarchy`、`drive` 的组装；`src/ir/CONTRACT.md` 只加注释级说明，不改 `TypeVar`/`TypeRef` 形状。
- 本票只写 ADR/GLOSSARY；产品代码不在本票范围，规格并入 #54，不毕业新票。

## 考虑过的选项

- **总是从两支重算公共上界**：被拒。会丢掉 `StackMapTable` 已给的 `Base`/`List`/`CharSequence`，且无 `-cp` 时退化。
- **分支优先 + 只修编译错误**：被拒。CCE 仍在（背景实测）。
- **未知→乐观（省 cast）**：被拒。推断类型偏宽时可能产出不可编译 Java。
- **未知→方法失败**：被拒。缺 `-cp` 是预期状态，违反 ADR 0016 §8。
- **公共上界只看接口**：被拒。`StackMapTable` 的 `Object` 是声明上下文，不代表没有公共类；`ArrayList`/`LinkedList` 的 `AbstractList` 必须可被选中。
- **公共上界覆盖非 `Object` 声明**：被拒。`Base`/`List` 是源码声明证据，优先于推断。
- **把 `is_subtype` 放进 `Ctx`**：被拒。会绕开 ADR 0016 的显式 walker 与预算归属。
- **新增 `Budget` 字段/`TypeLubFallback` 码**：被拒。缓存只影响成本；未知是静默降级，不是新诊断。
- **数组协变/`@Override`/泛型一并做**：被拒。超出 v0.2 类型面，分别归后续票/注解立项。

## 后果

- v0.1 的三元/phi 类型缺陷在 v0.2 修好；这是本 ADR 唯一的既有输出变化，只落在两支类型不同的形状上。
- 单类无 `-cp` 的 cast 行为与正常三元逐字节不变；给了 `-cp` 才可能出现更少 cast、更具体的公共上界。
- T2 的 `diag_codes` 不新增条目；`D+S` 与类级失败率目标不受影响；T0 语义门只增不减。
- GLOSSARY 新增 **子类型判定**、**公共上界**、**合并点**、**可打印类型**，修订 **继承遍历**。
- ADR 0002 §1/§13、ADR 0014 §1、ADR 0016 §8 加指向本文的交叉引用；ADR 0022 的「单类无 `-cp` 逐字节」表述按本文 §2 的缺陷例外理解。

## 来源

- map #41、票 #50；ADR 0002、0014、0015、0016；研究 #42 [`docs/research/classpool.md`](../research/classpool.md)。
- `src/types.rs`（`needs_cast`/`refine_expr`/Ternary）、`src/passes/ternary.rs`、`src/lift.rs`（handler/merge）、`src/model/ctx.rs`、`src/ir/CONTRACT.md` §6。
- javac 8 / `javap` 实测：合并点类型与分支类型的三组探针（`String`/`Integer`、`Object[]`/`String[]`、`Base`/`Derived`、`List`/`CharSequence`/`I` 上下文）。
