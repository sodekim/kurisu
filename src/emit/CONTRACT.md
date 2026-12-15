# 输出层契约

本文件是 kurisu 输出层的施工入口。它定义 **`ir::Unit`**（IR-B 的类级根）、`emit::prepare` 的组装规则、`emit::emit` 的名字解析与渲染规则、失败与降级。形状变更先改本文件，再改代码；架构取舍见 [`docs/adr/0004-emit-output-layer.md`](../../docs/adr/0004-emit-output-layer.md)。

IR-A/IR-B 的方法体形状仍以 [`src/ir/CONTRACT.md`](../ir/CONTRACT.md) 为准；本文件只补类级输出单元与语法渲染。

## 1. 模块与入口

`emit` 是唯一的语法输出点：

```text
model::ClassFile + model::NestPlan + [Option<Body>]
  └─ emit::prepare ──► Unit
       └─ inits::fold ──► Unit（原地）
            └─ emit::emit(&Unit, &dyn Ctx) ──► EmitOutput
```

```rust
pub fn prepare(
    class: &model::ClassFile,
    nest: &model::NestPlan,
    synth: &SyntheticPlan,
    bodies: &[Option<Body>],
    overrides: &BTreeMap<MethodId, bool>,
) -> Result<Unit, DiagError>;
pub fn emit(unit: &Unit, ctx: &dyn Ctx) -> Result<EmitOutput, DiagError>;
pub fn file_name(unit: &Unit) -> String;
// inits 模块：inits::fold(&mut Unit) -> Result<(), DiagError>，prepare 之后跑一次。
```

- `bodies` 与 classfile 方法表**同序**；`bodies[i]` 是第 `i` 个方法的 `Body`，`None` 表示 abstract/native/无 Code。`prepare` 用下标构造 `MethodId(u16)`。交到 `prepare` 之前，`decompile_methods` 已经跑过类级 `assert` 还原（ADR 0030 §3）：判定成立时 guard 已换成 `Stmt::Assert`、`<clinit>` 的 `putstatic` 已删；`prepare` 不识别也不特判 `$assertionsDisabled`。
- `overrides` 是 `decompile_methods` 的类级 `@Override` 存在性判定结果（`MethodId → bool`，ADR 0030 §5 / ADR 0023 §9.1）；`prepare` 只把对应方法的 `MethodDecl.override_annotation` 写成该布尔，不做任何祖先查询。单类与 batch（含成员类、局部/匿名类、枚举常量体）的全部入口都传同一张表。
- `model::nest_plan(&ClassFile) -> NestPlan` 是纯派生（`InnerClasses` / `EnclosingMethod` 的唯一读点），`nest` 阶段与 `prepare` 共用同一份，不各自解析属性；形状见 [`docs/adr/0011-nested-class-synthetic-members.md`](../../docs/adr/0011-nested-class-synthetic-members.md)。
- `prepare` 做「输出选择」：过滤、构造器改名、`<clinit>` 转 `static_init`（打印不出来时整块丢弃、blank final 补默认、记 `StaticInitDropped`）、宿主壳与嵌套展开。它不打印；实例初值恢复与构造器头规整不在这里，归 `inits`（[ADR 0012](../../docs/adr/0012-constructor-initialization.md)、[ADR 0029](../../docs/adr/0029-static-init-drop.md)）。
- `inits` 是 class-level IR-B 折叠：恢复实例字段初值、规范构造器头、修 final 覆盖、处理 enum header；接口的静态初始化做**前缀折叠**，折不动就丢块并补默认值（ADR 0029 §4）。
- `emit` 只读 `Unit` 与 `Ctx`，不读 `model::ClassFile`、不读字节码。
- `file_name` 返回 `format!("{}.java", <root.name 的简单名>)`；目录由 CLI 按 `package` 决定，不在 emit 内。
- 模块依赖图不变：`emit ──► ir + model`。

## 2. Unit

```rust
pub struct Unit {
    pub package: Option<Arc<str>>,
    pub root: ClassDecl,
    pub diags: Vec<DiagError>,      // 组装期非致命诊断，emit 合并进 EmitOutput
}

pub struct ClassDecl {
    pub name: ClassRef,              // 二进制名，嵌套类含 `$`
    pub inner_name: Option<Arc<str>>, // 源码简单名；Shell 与顶层为 None
    pub kind: ClassKind,             // v0.2：TopLevel/Member/Local/Anonymous/EnumConstantBody
    pub standalone: bool,            // v0.2：独立回退类根
    pub captures: Vec<CaptureBinding>,
    pub initializer: Option<Body>,   // 匿名类 super(...) 之后 / 常量体的残余 <init> 语句
    pub flags: AccessFlags,
    pub super_: Option<ClassRef>,
    pub interfaces: Vec<ClassRef>,
    pub signature: Option<SignatureRef>,
    pub fields: Vec<FieldDecl>,
    pub methods: Vec<MethodDecl>,
    pub static_init: Option<Body>,
    pub inner: Vec<ClassDecl>,
    pub enum_constants: Vec<EnumConstantDecl>, // 非空 = 提升枚举（§5.4）
}

pub struct FieldDecl {
    pub info: Arc<FieldInfo>,        // 不含 CodeView；含 flags、name、desc、signature、constant_value
    pub init: Option<FieldInit>,     // 声明初值（static 或实例）；见 §3.2 与 ADR 0012
}

pub struct FieldInit {
    pub expr: Expr,
    pub types: Arc<TypeTable>,       // 该表达式的 TypeVar 空间
}

pub struct MethodDecl {
    pub id: MethodId,
    pub info: Arc<MethodInfo>,       // 不含 CodeView；含 flags、name、desc、signature
    pub body: Option<Body>,
    pub elided_params: u8,           // 渲染时跳过的前导合成参数：外部实例（1）或简单 enum header（2）
    pub enum_header: bool,           // true = elided_params 里含 (String,int) enum header
    pub accessor_marker: bool,       // true = 保留的合成访问器构造器：末位 marker 参数印成 Object（ADR 0015 §7）
    pub override_annotation: bool,   // 唯一开关：true 才在修饰符前单独打印一行 @Override（ADR 0030 §5）
    pub stub: Option<DiagCode>,      // Some 时方法体是占位体，携带该原因码
    pub param_slots: Option<Vec<u16>>, // 描述符被改写成源码可见形参时的「描述符形参 → 原槽位」映射；None 按描述符顺序推
}

pub struct MethodId(pub u16);        // classfile 方法表索引
```

- `root` 是输入类；输入是成员嵌套类时 `root` 是**宿主壳**、输入类在 `inner` 里（§3.3）。`inner` 只装要输出的嵌套成员类与桩，递归。一个 Unit 对应一个 `.java` 文件、一个顶层类；多个 package-private 顶层类不在 v0.1。
- `ClassDecl.name` 是二进制名（`pkg/Outer$Inner` 的 `ClassRef`）；`inner_name` 是 `InnerClasses.inner_name`，`emit` 由它打印嵌套类与构造器的源码名。宿主壳与顶层类为 `None`。
- `fields` / `methods` 保持 classfile 顺序；`inner` 保持 `InnerClasses` 属性顺序，壳与桩按二进制名插入（§3.3）。
- `static_init` 是 `<clinit>` 的 IR-B 体，输出为 `static { ... }`，位置在字段之后、方法之前；`<clinit>` 本身不作为方法输出。它可以被整块丢弃（`None` 就是「没有块」）；丢块的三种原因统一记 `StaticInitDropped`（ADR 0029 §3）。
- `MethodDecl.body == None` 只允许 abstract/native 或 `stub.is_some()`；普通方法缺体由 `prepare` 记 `Unrepresentable` 并降级（见 §6）。
- `MethodDecl.override_annotation` 只决定打印不打印 `@Override` 行，不参与任何表达式、类型或调用目标决策；它是打印的唯一开关（判别式只查它，不查方法名/描述符）。打印位置固定为修饰符之前的单独一行，`method_signature`／`method_signature_fallback`（`render_method` 走前者）共用一处前缀打印。
- `elided_params` 只对还原后的成员内部类构造器（外部实例，1）与简单 enum 构造器（`(String,int)` header，2）非零：它省略前导参数，但**不重编号槽位**（`LocalId` 身份不变）。「还原后」含 ADR 0011 §6 的两种形态：`this$k` 字段可折叠，以及 javac 删掉字段、构造器只把首参转发给 `super`/`this`（后者的函数体里对该参数的读取已由 `nest` 折成 `OuterThis`）。
- `param_slots` 只对**局部类构造器捕获折叠**（`local_class::fold_captures` 改写描述符）非 `None`：javac 把合成捕获参数放在声明形参之后，所以折叠按 `capture_param_map` 给出的描述符下标逐个删除捕获参数，并同步记录剩余形参的原始槽位。渲染形参名必须按这张表取 `VarTable` 的 `is_param` 条目，不能从 `slot = 1` 按改写后的描述符顺序推；函数体引用本来就用 `LocalId` 原槽位，身份不变。
- `stub.is_some()` 表示方法体是占位体：非构造器打印固定 `throw new UnsupportedOperationException("kurisu: <Code>")`；构造器的占位体由驱动用 `convert::ctor_stub` 造好（`CtorCall + Throw`），emit **只**从 `body` 取那条 `CtorCall` 渲染 head，然后打印同一条固定 `throw`——不逐句打印 `body`，也不打印 `Throw` 之外的东西；head 的目标或实参不可渲染时按类级 `CtorUnrepresentable` 失败（ADR 0012 §6）。
- `FieldDecl.init` 承载声明初值：`prepare` 填 static/接口字段（来自 `constant_value`、零值补全或丢块后的默认值），`inits` 填实例字段与折回声明的接口字段，`emit` 在静态初始化渲染失败时用克隆字段表补默认值。emit 只打印 `init`，不再直接读 `FieldInfo.constant_value`（§3.2）。

## 3. prepare

### 3.1 成员过滤

`prepare(class, nest, synth, bodies)` 只把「要输出」的成员放进 `Unit`。过滤不是按名字的允许清单：合成成员的身份只在 `model::synthetic` 判一次（`family`），处置只从 `SyntheticPlan` 读一次（ADR 0022 §7）。

- **规则 A（引用点规则）**：输入类自带的 `ACC_SYNTHETIC` 字段，只要被任一 `Body`（含 `<clinit>`）或签名引用就保留，否则丢弃；`<clinit>` 里对保留字段的赋值同步保留。`SyntheticPlan` 列出的 kept `$SwitchMap$` 字段无条件保留。`assert` 类级步骤删掉 `<clinit>` store 并把 guard 换成 `Stmt::Assert` 后，`$assertionsDisabled` 因无引用点由本规则自然丢弃，`prepare` 不特判。
- **规则 B（合成方法由计划处置）**：方法名像合成成员但**没有** `ACC_SYNTHETIC`/`ACC_BRIDGE` 的是普通方法，永不丢弃；有标志的按 `SyntheticFamily` 分派——`access$` 内联后丢弃或改名 `$access$NNN` 保留，`lambda$`/bridge/`$deserializeLambda$` 丢弃，跨单元的访问器构造器按 `AccessorCtor` 保留。

| 输入 | 处理 |
| --- | --- |
| `ACC_SYNTHETIC` / `ACC_BRIDGE` 方法（`lambda$`、`$deserializeLambda$`、bridge） | 丢弃（规则 B） |
| `ACC_SYNTHETIC` `static` `access$...`，调用点全被内联 | 丢弃（规则 B）；`accessors` 写回 `Inline` |
| 同上，存在跨输出单元或被 used 的写调用 | 改名 `$access$NNN` 并按形状重建方法体（`Helper`） |
| `ACC_SYNTHETIC` 字段（`$assertionsDisabled`；非 javac 产物定义在本类的 `$SwitchMap`） | 有引用点或计划列出时保留（规则 A），否则丢弃 |
| `this$k` 外部实例字段 | `nest` 已按 [ADR 0011](../../docs/adr/0011-nested-class-synthetic-members.md) 处理：还原则由 `prepare` 丢弃，不还原则按普通字段保留 |
| `$VALUES` 字段、`values()` / `valueOf()` / `$values()` 方法 | 简单枚举与提升枚举丢弃；复杂枚举降级时只丢生成方法，保留 `$VALUES`（见 §5.4） |
| 枚举常量体（匿名、`EnclosingMethod` 指向带 `ACC_ENUM` 的宿主且 `method_index == 0`） | 不进入 `local_class`；由 `enum_body` 认领为宿主的 `enum_constants`（§5.4、ADR 0021） |
| `<clinit>` | 转 `static_init`，不进入 `methods` |
| `<init>` | 进入 `methods`，标记为构造器；emit 用所属 `ClassDecl` 的简单名渲染 |
| `ACC_SYNTHETIC` `<init>`（访问器构造器），调用点在本类 nest 内 | 丢弃；调用点在 `nest` 里改写成真实构造器（ADR 0012 §7） |
| 同上，调用点在**其他输出单元** | 保留：末位 marker 参数印成 `Object`、方法体 `this(其余实参)`、调用点传 `null`（ADR 0015 §7） |
| `ACC_SYNTHETIC` 类 | 不进入 `inner`；根类为 synthetic 时 `EmitFailed` |
| 局部类 / 匿名类作输入 | 类级 `EmitFailed`（§3.3） |

私有/包级成员是否输出由 v0.1 规格定；`Unit` 不区分可见性，`emit` 也不做二次可见性过滤。

### 3.2 字段初值

初值分三条路，`inits` 只动实例侧（[ADR 0012](../../docs/adr/0012-constructor-initialization.md) §3–§5）：

- **static**：`prepare` 把 `FieldInfo.constant_value` 写成 `FieldDecl.init`；其余静态初始化留在 `static_init`（ADR 0004）。写入检测是 `<clinit>` 的 `putstatic` 地址扫描（`Instr::FieldPut { is_static: true, owner == this_class }`），不判路径、不看嵌套，也不走 IR-B。静态 `final` 字段既无 `ConstantValue` 又无 `putstatic` 时，补零值/`null` 到 `init` 并记 `Unrepresentable`（真没写过）。若 `ConstantValue` 与 `<clinit>` 赋值并存（只手写 classfile），`init` 留空、保留 `<clinit>` 的赋值，记 `SugarDiverged`。
- **接口字段**：必须有初值。`inits` 把 `<clinit>` 开头连续的顶层直存折回声明；第一条折不动就停，剩余语句丢弃，未折到的字段补零值/`null` 到 `init`，记一条 `StaticInitDropped`。接口的 `static_init` 在 `inits` 之后恒为 `None`；emit 的接口闸门（`interface static initializer could not be folded`）只是不变量守卫。
- **静态初始化丢弃**（ADR 0029 §3）：`static_init` 打印不出来（body 占位、渲染失败、引用了被丢弃的成员）时丢整块，`static final` 且 `init.is_none()` 的字段补 JVM 默认值，非 `final` 静态字段保持无初值，已有 `ConstantValue` 不动；每类记一条 `warn[StaticInitDropped]`，不逐字段记 `Unrepresentable`。它进 `CandidateReport.degraded` 与 `[degraded_codes]`，不进 `[failure_codes]`、不计类级失败、对退出码无贡献。
- **实例**：忽略 `constant_value`（javac 对 `final` 常量也会同时发 `putfield`），只把 `inits` 恢复出的存储写成 `FieldDecl.init`；`FieldInit.types` 用源构造器 `Body.types` 的克隆。

实例恢复规则：

- 对每个**直接调 `super`** 的构造器，取其 head 之后最长的前导 `this.field = expr` 语句串：RHS 不得引用 slot 0 之外的 `LocalId`（构造器参数/局部），字段按 classfile 顺序严格递增；多个构造器取公共前缀。
- 公共前缀上提到字段声明；其余语句原样留在各构造器。**不重建实例初始化块**：非存储语句（`try`/`synchronized`/调用等）留在每个直接调 `super` 的构造器里，javac 本来就这么复制。
- 前缀为空、字段顺序不递增、或语句不是顶层 `Assign` → 不恢复，不记诊断；执行点与顺序不变，语义由此保证。
- `final` 实例字段的覆盖：有 `FieldDecl.init` 时，任何构造器体不得再赋值（违反者退占位体）；无 `FieldDecl.init` 时，每个恢复出的直接调 `super` 的构造器必须在 body **顶层**恰好赋值一次（委托 `this(...)` 的构造器与占位体豁免）。缺一次 → 在 head 之后补 `this.f = 0/null;`（语义等价，不记诊断；`Expr` 用所属构造器 `Body.types` 里追加的已解 `TypeVar`）；多于一次或赋值不在顶层 → 该构造器退 `CtorCall + throw` 占位体（`Unrepresentable`）。

### 3.3 嵌套类、宿主壳与桩

**成员嵌套类作输入**（`InnerClasses` 自条目给出 `outer_class_info` + `inner_name`，且无 `EnclosingMethod`）：`Unit.root` 是宿主链顶端的**宿主壳**，输入类挂在壳的 `inner` 里逐层递归；文件名取壳的简单名（`Outer$Inner` 输入 → `Outer.java`）。

- 壳只含输出所需的最小声明：宿主链上每一层的类声明、输入类、被输入类引用的宿主字段（`private <desc> <name>;`，`static` 按引用点定，`final` 丢弃，有 `ConstantValue` 才写初值）与方法（`private <ret> <name>(<params>)` + `stub: Some(Unrepresentable)`）。
- 桩/壳类为单元内每个被引用的构造器描述符声明桩构造器（`stub: Some(Unrepresentable)`、`body: None`），参数按源码可见形态：丢掉尾部访问器标记参数；非 static 成员类再丢掉首个外部实例参数（`elided_params = 1`）。两组隐藏参数按目标构造器的形状识别（尾部 `<top-level>$<digits>` 标记形参 + 非 static 成员类的首参），`this$k` 的名字不参与；这样 `super(args)` 与 `new S(args)` 可编译（ADR 0012 §7、ADR 0034 §1）。
- **壳不输出继承关系**：`shell_class` 的 `super_: None`，因为壳的类头不可知。因此「父类要求的外层实例是 `super` 首参的子类型」分支在单类入口（`hosts_in_emit_unit = false`）不生效，只认**相等**；子类型分支只在 batch 入口（宿主随输出单元写出）可用（ADR 0034 §4）。
- 被引用的兄弟嵌套类型（宿主链上任一类的成员）以**桩**声明在所属类里：`interfaces` 出现处 → `interface`，其余 → `class`；类型参数按引用点实参个数合成 `T0..Tn-1`（无边界）；无成员、无体。
- 壳类的类头不可知 → 一律包级 `class`，不输出 `public`/`final`/`abstract`；输入类自己的修饰符取 `InnerClasses.inner_class_access_flags`（§5.2）。
- 壳是**部分视图**：只保证「输入类引用到的形状可编译」，不是宿主类的等价物。

**顶层类作输入**：输入类即 `root`；被签名/体引用、且属于输入类自身嵌套类型的类，按同一桩规则进 `inner`（`HashMap.Node<K,V>` 那一类）。嵌套类的方法体不可得，桩就是它的全部输出。

**局部类 / 匿名类作输入**（无 `InnerClasses` 自条目、只有 `EnclosingMethod`）：单类输入仍是类级 `EmitFailed`（v0.1 行为）。批次里由单元级 `local_class` 接管（§3.5）。

**输入类体内引用局部/匿名类**（无 `InnerClasses` 自条目、`inner_name == None`，如 `Outer$1`）：该方法级 `NestUnresolved`；该类型出现在签名/字段类型里则类级 `EmitFailed`。单类输入不读兄弟 classfile，拿不到匿名/局部类的体，不能像成员嵌套类那样发桩（ADR 0011 §7/§8 的引用点延伸）。

lambda 回退产生的匿名类只作为方法体里的表达式内联，**不**进入 `inner`。递归深度由 `Budget::max_lambda_depth`（[预算、递归上限与单方法性能边界](https://github.com/sodekim/kurisu/issues/18)，默认 8）兜底；超限的调用点走拒绝档 `Unrepresentable`（[ADR 0008](../../docs/adr/0008-lambda-invokedynamic.md) §6），不截断子树、不记 `StructDepthExceeded`。

### 3.4 合成访问器与 `$SwitchMap$`

`access$NNN` 调用点的三档由 `accessors` pass（IR-B）决定，`prepare` 只消费计划（ADR 0022 §3/§4）：

- **内联**：访问器与调用方在同一输出单元 → 渲染成 `recv.field` / `owner.field` / `recv.m(args)`，不新增中间变量、**不放宽可见性**。
- **保留**：形状命中但调用方在别的输出单元（独立回退类）或写访问器的结果被使用 → 调用点与声明同时改名 `$access$NNN`（`$` + 原名，冲突时 `$access$NNN1`、`$access$NNN2`…递增），`degraded` 记 `AccessorKept`。源码里绝不出现原 `access$NNN`：javac 8 把它当作 compiler-synthesized 冲突硬报错。
- **拒绝**：形状不命中、owner 不可用或是桩 → 方法级 `AccessorUnresolved`。

`$SwitchMap$...` 引用由 `enum_switch` 决定：holder 的 `<clinit>` 可还原 → `switch (e) { case CONST: … }`（case 用简单名）；不可还原但 map 是本次写出的真实声明 → 保留 int switch 与自类 map 字段（`EnumSwitchKept`）；否则方法级 `EnumSwitchUnresolved`。holder 类永不输出。

兜底（引用闭包）：`prepare` 结束时任何保留 body 指向本类未声明成员 → 方法级 `Unrepresentable` 占位，绝不输出指向不存在成员的调用。继承来的成员（`getfield` 的 owner 是子类）不算悬空。

### 3.5 局部/匿名类（批次）

`local_class` 先把每个局部/匿名类准备成 `ClassDecl`（`emit::prepare_local_decl`，跳过 `check_class_signature` 的关键字面判定），再按 ADR 0015 决定形态：

- **内联可达性**（ADR 0035 §3）：使用点下钻到同一输出单元里已内联/待内联的类体（`NewAnon.class`、`Stmt::LocalClass.body`）；`<clinit>`/`static {}` 是语句位（`ClassDecl.static_init`）；无使用点的局部类在宿主方法体开头内联成声明（含捕获时按档 1 保留合成成员）；匿名类没有 `new` 表达式位。
- **内联局部类**：`Stmt::LocalClass` 放在宿主 body 的最低公共 block（无引用时在方法体开头，构造器在 `CtorCall` 之后）；类名 = `InnerClasses.inner_name`；`NameTable` 注册它（其成员类 `<LocalName>.<Member>`），引用打印简单名。
- **内联匿名类**：`ExprKind::NewAnon` 渲染成 `new Base(args) { ... }`；`args` 是目标构造器的**源码可见实参**：`nest` 已按隐藏参数掩码裁掉尾部访问器 marker，`local_class` 再丢掉非 static 成员基类的首个外层实例实参（ADR 0034 §1、ADR 0015 §8 v0.3）。`initializer` 在类体内打印成实例初始化块；构造器被删除。基类型取唯一超类或唯一接口。
- **捕获**：`ClassDecl.captures` 按 `ExprKind::Capture` 下标解析；`this$k` 捕获渲染为 `Outer.this`（`OuterThis`），其余源表达式沿用外层 body 的类型/变量空间。
- **捕获遮蔽**（ADR 0015 §5 #95）：折叠前按名字查一次——被内联 decl 子树（各方法 body、`initializer`、`static_init`、嵌套局部类）全部 `VarTable.name` + 自身字段名；继承成员不查（登记盲区）。只有裸印的宿主局部/参数算冲突（`X.this`/`X.this.f` 限定免疫）。处置优先级：① 冲突名是变量时改**被内联 decl** 的变量名，后缀沿用 ADR 0006 §4（真名先占位，`_2`/`_3` 顺延，顺序按类内 `(slot, version)`），不改宿主变量名、不改字段名；② 冲突名是类自身字段时，局部类保留合成捕获字段/参数（档 1），匿名类在 `new` 前插快照局部 `cap$<slot>`（名字同时避开类内绑定集合与字段名）。走 ② 时记 `warn[CaptureDiverged]`、不新增码、不升档 5、不进类级失败分母。
- **独立回退类**：`Unit.root.standalone = true`，文件名/顶层名 = 原二进制简单名（`Outer$1Local`），包级可见；保留合成捕获字段/构造参数，`this.this$k` 原样打印。`NameTable` 对未内联的 `$` 名按 ADR 0033 的字符规则拼写：拆不动的整名扁平（`pkg.Flat$Name`），绝不把数字段当嵌套类名。独立回退的构造器头曾裁掉访问器 marker（类的 `super` 调用描述符尾形参是 `<top-level>$<digits>` 且目标同 top-level）或基类要求的外层实例不是本类词法外层（`o.new Inner(...) { }`）时没有源码形态，落档 5 `StandaloneIllegal`：不新增档位，也不把 marker 改写成 `Object`（ADR 0015 §8 v0.3）。
- **自足性前置**（ADR 0035 §1/§2/§5）：独立回退类的**打印面**必须自足——声明头（`extends`/`implements`）、字段类型、方法参数/返回/`throws`、这些类型里的泛型实参，以及 body 里经 `NameTable` 打印的每个类型名（`new`、`cast`、类字面量、静态成员访问、`catch`、局部声明类型）都不得引用只在宿主词法作用域内可见的名字。判据：每个 `TypeRef::Class` 沿 `InnerClasses` 的 enclosing 链查 `inner_class_access_flags`，链上任一层 `PRIVATE` 即不自足；元数据缺失 fail-open。`TypeSig::Var` 不在声明自身的 `type_params`/`class_params` 里即不自足（fail closed，`signature::erasure` 的未知 Var→`Object` 不能让它蒙混过关）。打印面参数口径排除 `elided_params` 丢掉的前导参数与保留访问器构造器的末位 marker 参数（后者印成 `Object`）。不自足时不落独立档：内联前置成立（宿主同单元同包、方法体在且非占位、形状合法、捕获可折叠或可按档 1 保留）就内联，否则类级 `StandaloneIllegal`（计入类级失败分母，**不记 degraded**）。**单元内引用闭包**：被丢弃的类若仍被同一次 `local_class` 调用的宿主单元（根类、折叠成员、内联/独立候选）打印其名字，整个单元一起失败同一个码，绝不输出悬空引用。
- **逃逸判定**（ADR 0015 §8 #94）：档 3 只看**打印面**、作用域收为**两层**——`unit.root` 与递归折叠成员类（`root.inner`）的类级位置；method body 里某个局部/匿名类的类级签名提到它不算逃逸。保留的访问器构造器末位 marker 参数与被 `elided_params` 丢掉的外层实例前导参数不算引用。`LocalAnonEscaped` 与档 3 保留为防御判据（javac 8 产物上没有可构造的触发面）。
- 局部/匿名类不进入 `inner`；成员类仍按 §3.3 折叠。宿主写失败时依赖它的独立回退类不写（ADR 0019 §7）。

## 4. 名字解析

### 4.1 两遍

`emit` 先遍历 `Unit` 收集所有类型引用（`ClassRef`、`TypeRef`、`Signature` 内的类型、`Constant::Class`、`FieldDecl.init.expr` 与 `FieldInit.types` 的已解 `TypeVar`），建 `NameTable`，再打印。`NameTable` 是纯函数，输入只有 `Unit`；`emit::render` 收到的 `Ctx` 形参不参与名字解析（ADR 0033）。

### 4.2 源码名

- `ClassRef` 的源码名 = 包 + 简单名。简单名按 `$` 切分，判定顺序固定：**首段为空或首段之后有空段** → 整名扁平；否则若有**以 ASCII 数字开头的段**（javac 局部/匿名标记），取**最后一个**这样的段作顶层名边界，前缀用 `$` 连接、其余用 `.` 连接（`Outer$1Foo$Inner` → `Outer$1Foo.Inner`，`Outer$1Foo$1Bar` → 整名扁平）；否则首段之后每段都是合法标识符 → 嵌套（`a.b.Outer.Inner`），任一段非法 → 整名扁平。规则只有一份实现（`ClassRef::source_type_name`），`NameTable`、签名渲染、类字面量都走它；`NameTable` 不再单判 `is_local_like`（ADR 0033）。
- unit-local 事实覆盖规则：根类用声明名，内联局部类用 `inner_name` 裸名（其成员类用 `<局部名>.<成员名>` 链），枚举常量体不打印（下一条）。
- 整个二进制简单名不是合法标识符 → 类级 `EmitFailed`，不发明名字（ADR 0015 §4 / ADR 0019 §4）。
- 拼写不查「本次运行写了哪些类」：名字层是 `Unit` 上的纯函数，无跨 unit 元数据；可见性（ADR 0023）与可解析性（ADR 0032 编译门）都不在拼写谓词里。整名不是合法标识符是唯一的拼写拒绝；宿主被内联/宿主缺席不新增拒绝（ADR 0033 §1）。
- 签名与类字面量必须经 `NameTable`：签名渲染收一个 `&dyn Fn(&ClassRef) -> String`；类字面量在 `render.rs` 特判 `Constant::Class`。`Constant::java_literal` 只服务 `dump`。
- `inner_name` 为 `None` 的匿名类没有嵌套源码名，只能扁平出现（根或独立回退类）；它出现在签名/字段里时按 §3.3 的 `is_local_like` 门判级。
- `dump` 与诊断用点号视图（`ClassRef::source_name()`）：那是调试拼写，不是源码拼写。
- 声明名与文件名一律二进制简单名（`TopDollar$Bar.java` / `class TopDollar$Bar`）；`top_level_simple_name` 已删除。
- 枚举常量体（ADR 0021 §5）没有源码名，只有「常量列表里的一段类体」这个形态：`NameTable` 把 body 映射到它的宿主 enum，任何位置都不打印 `p/E$1` 这类名字。唯一可表达的引用是 static 成员 owner——javac 把「body 继承自宿主的 static 成员」的 `getstatic`/`putstatic`/`invokestatic` owner 写成 body——它打印宿主名（`E$1.B` → `E.B`、`E$1.helper()` → `E.helper()`、`E$1.counter` → `E.counter`）；实例成员走「未限定」形态（§5.4）。
- 已知盲区（ADR 0033「已知盲区」有实测与票号）：`Outer$A$B` 段内 `$` 贪心拆成 `Outer.A.B`；成员挂在**被内联**的局部/匿名宿主下时边界拼写没有可解析的顶层类（javac 符号错；不新增拒绝，真出现时靠提升宿主）；外部真顶层 `$` 类会被当成成员链拆开。

### 4.3 import

- 不 import：`java.lang.*`、当前包类型、本类及其嵌套类。
- 其余被引用类型各生成一条单类型 import；嵌套类型 import 完整源码名（`import java.util.Map.Entry;`），正文用 `Entry`。
- 简单名分桶；桶内出现多个不同 FQN，或与本类/嵌套类简单名冲突 → 该桶**全部**用 FQN、不 import。宁可多写前缀，不冒歧义。
- 不生成 `import static`；静态成员一律 `Owner.member`。
- 不生成通配符 import。
- import 按 FQN 字典序输出；`package` 与 import 组之间、import 组与类之间各一个空行。
- 默认包：本类在默认包、引用命名包 → FQN（合法）；本类在命名包、引用默认包类 → 类级引用 `EmitFailed`，仅方法体引用则该方法降级。

### 4.4 标识符

- 合法 Java 8 标识符（含 Unicode 字母、`$`）直接输出；Java 8 关键字与 `_` 不能作名字（`_` 在 Java 8 只是告警，Java 9+ 是关键字，留着会打死 JDK 25 软轴）。
- 成员名/类型名非法或撞关键字 → 不偷偷改名，类级 `EmitFailed`（改名会改变二进制契约）。
- 局部变量名由 `names` pass 定（[`docs/adr/0006-local-naming.md`](../../docs/adr/0006-local-naming.md)）：`emit` **不改名、不做缺省命名**；`VarTable.name` 缺失是内部错误，不是降级输入，也不在打印前做补名。
- `names` 保证名字方法内全局唯一（`this`、参数、源码变量、合成变量同一命名空间），并避让本方法会打印的类型简单名——变量名会遮蔽类型名，`String.valueOf(x)` 这类限定名会解析到变量。

## 5. 渲染

### 5.1 类型

- `TypeRef` 渲染：基本类型、类、数组。类名走 §4 的 `NameTable`。
- **`TypeRef::Class` 不含描述符**：数组是 `TypeRef::Array(Box<TypeRef>, u8)` 的一等形态，源码拼写恒为「元素类型 + 每维一个 `[]`」，输出里不出现 `[I`、`[Ljava.lang.String;`（[ADR 0031](../../docs/adr/0031-array-type-shape.md) 决策一）。描述符只在 `classfile` 边界解码一次（`model::descriptor::class_name_to_type`）。
- 类型打印走 `NameTable::checked_type_name`：`TypeRef::Class` 仍带描述符是内部不变量违反，release 落方法级 `Unrepresentable`（可编译的占位体），**绝不**打印 `[I x;`；`debug_assert` 只是调试兜底。`type_name` 保留给确定不含描述符的路径。
- 声明处的泛型打印优先用 `TypeVar.signature` / `FieldInfo.signature` / `MethodInfo.signature` / `ClassDecl.signature`；`TypeVar.resolved` 始终是擦除类型，`TypeRef::Parameterized` 不得出现在 `resolved`/`lower`/`upper`，emit 遇到时回退 raw 并记 `Unrepresentable`。`SignatureRef` 由 `model` 拥有，`ir` 不解析签名（见 [#8](https://github.com/sodekim/kurisu/issues/8)）。
- `Signature` 存在时渲染完整类型语法：类型参数（含 `T extends A & B` 多边界）、类型变量、参数化类型、`?` / `? extends` / `? super`、数组、嵌套类型、varargs（`ACC_VARARGS` + 描述符）、泛型 `throws`。
- `Signature` 解析失败或与描述符参数个数对不上 → 回退描述符（擦除），记 `Unrepresentable`（非致命）。
- 不渲染 `TYPE_USE` 类型注解；不还原 diamond；`new` 表达式不还原类型实参，输出 raw。
- 通配符与类型变量的 `Signature` 内嵌 `$` 同样走 §4.2 的嵌套展开。

### 5.2 修饰符

显式输出所有 flag；隐含修饰符不省略。

| 声明 | 关键字 |
| --- | --- |
| 顶层类 | `public` / `final` / `abstract` |
| 嵌套成员类 | 另加 `private` / `protected` / `static`，取自 `InnerClasses.inner_class_access_flags`，不取 classfile `access_flags`（javac 8 后者只有 `ACC_SUPER`） |
| `interface` | 关键字替代 `abstract`；`extends` 来自 `interfaces` |
| `enum` | 关键字替代 `final`/`abstract`；隐式 `extends java.lang.Enum` 不输出 |
| `@interface` | 关键字替代 `interface`/`abstract`；隐式 `extends java.lang.annotation.Annotation` 不输出 |
| 字段 | `public` / `protected` / `private` / `static` / `final` / `transient` / `volatile` |
| 接口字段 | 显式 `public static final` |
| 枚举常量 | 不加 `static final`；简单枚举按 `CONST` 渲染（复杂枚举走 §5.4 降级） |
| 方法 | `public` / `protected` / `private` / `static` / `final` / `abstract` / `synchronized` / `native` / `strictfp`；`override_annotation` 为 true 时前面另起一行 `@Override`（不加在接口声明类上，不加到构造器） |
| 接口方法 | 显式 `public` + `abstract` / `default` / `static` |
| 构造器 | `public` / `protected` / `private` / `strictfp`；无返回类型 |

- `ACC_SUPER` 不输出；`ACC_SYNTHETIC` / `ACC_BRIDGE` 已在 `prepare` 过滤。
- 宿主壳与桩的类头不可知 → 包级 `class`，不输出 `public`/`final`/`abstract`（§3.3）。
- `ACC_VARARGS` → 最后一个参数渲染 `Type... name`。
- `final + abstract`、`abstract + static`（类）、构造器带 `static`/`final`/`abstract`/`native`/`synchronized` → `EmitFailed`。
- Java 9+ 的 `private` 接口方法在 Java 8 不可表达 → `EmitFailed`。
- `abstract` / `native` 方法无体；其余方法必须有体，缺体 → 降级 + `Unrepresentable`。

### 5.3 声明

- `class`：`[修饰符] class Name[<TypeParams>] [extends Super] [implements A, B] { ... }`；`java.lang.Object` 不写 `extends`。
- `interface`：`[修饰符] interface Name[<TypeParams>] [extends A, B] { ... }`；`super_ == Object` 不输出，`interfaces` 用 `extends`。
- `enum`：`[修饰符] enum Name [implements ...] { CONST1, CONST2; ... }`；隐式 `extends java.lang.Enum` 不输出；`values()` / `valueOf()` / `$VALUES` 已过滤。
- `@interface`：`[修饰符] @interface Name { Type element(); }`；隐式 `extends Annotation` 不输出；v0.1 忽略 `AnnotationDefault`，元素输出为必填。
- 构造器：`Name(params) [throws ...] { ... }`；首条语句总是 `super(...)` / `this(...)`（`Stmt::CtorCall`），空参也显式写 `super();`；只有 `super_ == None`（`java/lang/Object`）与简单 enum 的构造器可以没有 head。
- 嵌套类：按 `inner` 递归输出在所属类体内；`static` 按 `ClassFlags` 输出。
- 字段：`[修饰符] Type name [= init];`；`FieldDecl.init` 存在时打印其 `expr`；接口字段的常量必须存在。
- 方法：`[@Override\n<indent>][修饰符] [<TypeParams>] ReturnType name(params) [throws ...] { ... }`；`@Override` 单独一行放在修饰符之前，`ReturnType` 为 `void` 时不写 `return` 值。
- `static_init`：`static { ... }`。

### 5.4 枚举

枚举有四种形态，`prepare` 用 `EnumMode` 区分：`NotEnum`、`Simple`、`Promoted`、`Complex`。

- 「**提升枚举**」（`Promoted`）：输入单元里至少有一个可分类的常量体，`enum_body` 成功认领（ADR 0021）。类头 `enum`；`enum_constants` 打印 `NAME`、`NAME(args)` 或 `NAME(args) { ... }`（空 body 打印 `{}`）；`$VALUES`、`values()`、`valueOf()`、`$values()` 都不输出（`enum` 关键字重新生成）；`<clinit>` 摘除枚举机器码后余下语句作为 `static {}`，位置在常量与字段之后、方法之前；构造器丢弃 `ACC_SYNTHETIC` marker shim，其余源码构造器 `elided_params = 2`、`enum_header = true`，`inits` 丢 `super(Enum)`、`this(...)` 去前两实参。提升不看 abstract、构造实参与用户静态初始化——只看常量体（ADR 0021 §1）。
- 常量体本身按 `{ ... }` 渲染：字段、实例初始化块（`initializer`）、方法、成员内部类，不打印类头/构造器/修饰符；`inits` 把 `<init>` 前导连续字段存储上提到字段声明。常量体实例没有源码名，嵌套类对它的成员访问打印为未限定形式（`helper` 而不是 `X.this.helper`）；static 成员（继承自宿主的常量、static 方法、被写的 static 字段）打印宿主 enum 名，绝不打印 body 名（§4.2、ADR 0021 §5）。

- 「简单枚举」：枚举常量**不带参数**，且 `<clinit>` 只包含枚举常量的 `new` + `putstatic` 与 `$VALUES` 组装，没有其他静态初始化 → 输出 `enum` 语法，过滤 `$VALUES`、`values()`、`valueOf()` 与整个 `<clinit>`。`prepare` 判定简单枚举时同时检查构造器头；head 不是 `Enum.<init>(String,int)` 或 header 参数在别处被引用 → 直接按复杂枚举输出，不拒绝。判为简单时，构造器省略前导 `(String,int)` header（`elided_params = 2`、`enum_header = true`），丢掉 `super(Enum)` 与 `this(...)` 的前两个实参。
- 「复杂枚举」：枚举常量带参数、`<clinit>` 含其他静态初始化、或有抽象方法 → 降级为 `final class`：
  - 枚举常量字段改为 `public static final Name CONST;`（无初值），`<clinit>` 作为 `static {}` 输出；
  - 类头不输出 `extends java.lang.Enum`；构造器保留 `(String,int,...)` 参数（对齐 `<clinit>` 的 `new E("A",0,...)`），首条 `super(Enum)` 替换为 `super()`；
  - `name()` / `ordinal()` / `values()` / `valueOf()` 及其他 `Enum` 专有 API 的调用点所在方法降级为 `throw` + `Unrepresentable`；
  - 成员签名（字段/方法/接口）引用 `java.lang.Enum` 或 `Enum<...>` 时类级 `EmitFailed`；降级类自己的 `super_` 不输出，不算引用。
- 降级后不再继承 `java.lang.Enum`，`name()`/`ordinal()`/`switch` 语义会丢；这是有意的可编译优先降级，语义由验证层记账。
- JDK 9+ `--release 8` 的 `private static synthetic E[] $values()` 不是源码成员：`prepare` 在 `EnumMode::Complex` 下把 `<clinit>` 里 `$VALUES = E.$values()` 的右值换成 `new E[]{ CONST… }`（`ACC_ENUM` 字段顺序），`$VALUES` 与 store 保留（ADR 0025）。`<clinit>` 里其余的 `$values` 引用是类级 `EmitFailed`；普通方法里的引用是方法级 `Unrepresentable` 占位。javac 8 的直接数组组装形态不改写。
- 复杂枚举的 `$VALUES` 字段按 §3.1 规则 A 保留：`<clinit>` 仍引用它，删掉字段会让 `static {}` 指向不存在的成员。`values()`/`valueOf()`/`$values()` 仍丢弃，调用点按方法级 `Unrepresentable` 处理。
- 提升失败（`<clinit>` 不属于可识别机器码、常量创建/名字/序号不匹配、余下语句仍引用被摘除的机器码、body 形态不可表达）是宿主类的 `EnumConstantBodyUnsupported`；body 在单元里而宿主不在单元是 `EnumConstantBodyUnhosted`。两种都让宿主无输出，body 随之级联失败（ADR 0021 §6）。单类输入只给 `E.class`（body 缺席）是 `EnumConstantBodyUnsupported`，只给 `E$1.class` 是 `EnumConstantBodyUnhosted`。
- enum 构造器的 `Signature` 不含合成 `(String, int)` header（javac 只记录源码形参）；渲染时按 §5.3 打印 `elided_params` 之后的形参，复杂枚举的 header 形参回退描述符类型。

### 5.5 语句

| `Stmt` | 输出 |
| --- | --- |
| `Seq` | 逐条，按缩进 |
| `Block { label, stmts }` | `label: { ... }` 或 `{ ... }` |
| `VarDecl` | `Type name [= init];` |
| `Assign { target, op: None }` | `target = value;` |
| `Assign { target, op: Some }` | `target op= value;` |
| `CtorCall { Super, args }` | `super(args);`；空参写 `super();` |
| `CtorCall { This, args }` | `this(args);` |
| `Expr` | `expr;` |
| `MonitorEnter` / `MonitorExit` | 未合成 `Synchronized` 时降级为占位体 + `SyncUnpaired` |
| `If` | `if (cond) { ... } else { ... }`；单语句也带块 |
| `While` / `DoWhile` / `For` | Java 8 对应语法；`For` 的 `init` 全为 `VarDecl` 时合并成一条声明（类型只打一次，`T a = e0, b = e1, c`），不含 `VarDecl` 时打成表达式列表，混排或两种类型 → 方法级 `Unrepresentable`；`update` 只接受 `Assign`/`Expr`（`VarDecl` → 方法级 `Unrepresentable`）；空 `init` 打 `for (; cond; update)` |
| `ForEach` | `for (Type name : iterable) { ... }`；由 `loop_form` 从规范数组/`Iterator` 循环提升 |
| `Switch` | `switch (selector) { case k: ... }`；`falls_through == false` 时补 `break;`。int key 打十进制，`SwitchKey::EnumConst` 打常量简单名（`case RED:`，不允许限定名），`SwitchKey::Str` 打带引号转义的字面量（`case "…":`，与 dump 同形） |
| `Try` | `try { ... } catch (Type e) { ... } finally { ... }`；`resources` 非空时写成 `try (Type r = init; ...) { ... }` |
| `Labeled` | `label: { ... }` 或 `label: while (...) ...` |
| `Break` / `Continue` | `break [label];` / `continue [label];` |
| `Return` | `return [expr];` |
| `Throw` | `throw expr;` |
| `Assert` | `assert cond;` / `assert cond : detail;`；由类级步骤写入，不是 `PassId`，`--dump-after` 看不到它 |
| `Synchronized` | `synchronized (lock) { ... }` |
| `Empty` | 空语句，不输出 |

String switch 由 `string_switch` 还原成 `SwitchKey::Str`（`case "…":`，ADR 0030 §2）；emit 只按 `SwitchKey::source_text()` 打印，不在 render 里把 int key 换成字符串。

### 5.6 表达式

| `ExprKind` | 输出 |
| --- | --- |
| `Const` | §5.7 |
| `Local` | `NameTable` 的变量名 |
| `OuterThis` | `X.this`：`level` 是**宿主链索引**，0 = 顶层类、`n` = 链上第 `n` 层（不是 `this$k` 的 `k`，后者是直接宿主的实例层）；名字走 §4.2 的嵌套展开 |
| `FieldGet` | `owner.name`；static 也用 `Owner.name`（[ADR 0006](../../docs/adr/0006-local-naming.md) §6） |
| `ArrayLoad` | `array[index]`；数组操作数是 `NewArray` 时加括号（`(new int[3])[0]`），`ArrayInit`（`new int[]{1,2}[0]`）与 `.length`（`new int[3].length`）不加（[ADR 0031](../../docs/adr/0031-array-type-shape.md) 决策二） |
| `Invoke` | `target.name(args)`；`InvokeKind::Dynamic` 未还原时降级 |
| `Lambda` | `params -> expr` 或 `params -> { ... }`；形参一律省略类型、统一带括号（`()` / `(a)` / `(a, b)`），体形态由 `body.root` 派生：`Seq([Return(Some(e))])` 与 void 的 `Seq([Expr(e)])`/`Seq([Expr(e), Return(None)])` 用表达式形态，其余用块形态。`captures` 按位置替换嵌套 body 里被捕获的 `this`/形参局部；捕获表达式用外层 `TypeTable`/`VarTable` 渲染，体本身仍用嵌套 body 的表 |
| `MethodRef` | `<form>`：`Type` → `Owner::name`，`Ctor` → `Owner::new`，`Bound` → `<receiver>::name`，`Super` → `super::name` |
| `New` | 只在 `<init>` 合并中使用；单独出现 → 降级 |
| `NewArray` | `new elem[dims...]`（见下） |
| `ArrayInit` | `new elem[] { v0, v1, ... }`；由 `array_init` 提升的初始化列表 |
| `Cast` | `(Type) value`；`value` 是 cast 优先级以下时加括号 |
| `BinOp` / `UnOp` | 按优先级与结合性最小括号；不确定时多一组括号 |
| `InstanceOf` | `value instanceof Type` |
| `Length` | `array.length` |
| `Ternary` | `cond ? then : else`，嵌套时加括号 |

- `new` 合并：`Invoke { kind: Special, name: "<init>", owner: Foo, args }` 的 receiver 是 `New(Foo)` → `new Foo(args)`；构造器头只由 `Stmt::CtorCall` 渲染（§5.5），`Invoke(Special)` 不再兼职 `super`/`this`；其余 `Invoke(Special)` → `target.m(args)`。
- 非 static 成员类的 `new`：`nest` 已把首个外部实例实参处理掉，emit 只看到普通的 `new Foo(rest)`。首实参不是 `this` 的限定形态（`Outer.this.new Inner(...)`、`o.new Inner(...)`）v0.1 不支持，方法级 `Unrepresentable`（ADR 0012 §7）。
- `NewArray { elem: TypeRef, dims: Vec<Expr> }`：`elem` 是数组类型（`TypeRef::Array(base, rank)`），`dims.len() <= rank`；渲染 `new base[d0]...[dk-1]` 再补 `rank - k` 个 `[]`。v0.1 支持 `1 <= dims.len() <= rank`：全给定与部分给定都渲染（`new int[n][]` 是 `anewarray [I` 的正常产物，见 [`docs/adr/0007-ir-a-write-array-monitor-nodes.md`](../../docs/adr/0007-ir-a-write-array-monitor-nodes.md)）；`dims.len() == 0` 或 `> rank` 不会出现在 IR-B（`lift` 记 `UnsupportedBytecode`）。`ArrayInit { elem, values }` 只表示一维初始化列表，`emit` 渲染 `new base[] { ... }`；它由 `array_init` 从常量长度分配与连续 `0..n-1` store 提升，不属于 `lift`/`convert` 的直接输出。
- `InstanceOf.ty` 是 `TypeRef`，支持数组；基本类型 `instanceof` 不合法 → 降级。
- 匿名类只作为 lambda 的第 2 档回退形态出现（`ExprKind::Lambda.anon = Some`）：`new <函数式接口>() { ... }`，匿名方法的签名取**擦除的 `samMethodType`**（不能用 `instantiatedMethodType`，否则只是重载、匿名类仍抽象），body 开头补 `Type p0 = (Type) arg0;` 前奏 cast；该档记 `SugarDiverged`。匿名方法内是匿名类作用域：嵌套 body 的 `this` 捕获打印 `<外层类>.this`，`super.m()` / `super::m` 打印 `<外层类>.super.m()` / `<外层类>.super::m`，该限定随嵌套 lambda/方法引用继承。其余场合的匿名类不在 v0.1，降级/失败。详见 [`docs/adr/0008-lambda-invokedynamic.md`](../../docs/adr/0008-lambda-invokedynamic.md) §6。
- **实参位置的 cast**：`Lambda` / `MethodRef` 作为 `Invoke`（含 `new` 的构造器）实参时，`emit` 一律包 `(Iface)`，`Iface` 是调用点返回类型；赋值右值、返回、三元支、字段初值不加。
- **交集 cast**：`TypeRef::Intersection` 只用于 lambda 的 `(Runnable & Serializable)` 形态，渲染为 `(A & B) value`，只打印、不进类型格。
- `assert` 的 `$assertionsDisabled` 字段丢弃由 §3.1 规则 A 自然完成，`prepare` 不特判，也不新增 `SyntheticPlan` 指令。

### 5.7 字面量

- 字符串：`StringBytes` 按 CESU-8 解码为 UTF-16 code unit 序列（代理对各段合并）；转义 `\"`、`\\`、`\n`、`\r`、`\t`、`\b`、`\f`，其余 `< 0x20` 或 `> 0x7E` 用 `\uXXXX`（固定 4 位小写 hex）。禁止 `\u000a` / `\u000d` / `\u005c`。未配对代理照常 `\uXXXX`。解码失败回退 `null` + `Unrepresentable`。
- `char`：单引号 + 同样的转义集。
- `int`：十进制；`long` 加 `L`。`Long.MIN_VALUE` 输出 `-9223372036854775808L`。
- `float` / `double`：十进制 + `f`/`d` 后缀；`NaN`、`Infinity` 输出 `Float.NaN` / `Double.POSITIVE_INFINITY` 等；负零输出 `-0.0` / `-0.0f`。
- `boolean` / `null` 直出。
- `Class(TypeRef)`：`Foo.class` / `String[].class` / `int.class`。
- `MethodType` / `MethodHandle` 常量只作 bootstrap 实参被消费；它们出现在源码位置时以「无法渲染的常量」计，方法级降级（见 [`docs/adr/0008-lambda-invokedynamic.md`](../../docs/adr/0008-lambda-invokedynamic.md)）。

### 5.8 格式

- UTF-8 无 BOM；LF；4 空格缩进、无 tab；K&R 大括号。
- 每语句一行；不折行，长行允许。
- 类成员之间一个空行；方法体内不加空行。
- `package` 与 import 组之间、import 组与类之间各一个空行。
- 无尾随空格；文件末尾恰好一个 LF。
- 成员顺序保持 classfile 顺序；`static_init` 在字段之后、方法之前。块的**计算**先于字段（先渲染进临时行缓冲与临时 diag 缓冲），失败就丢两份缓冲、克隆字段表并补默认值，所以输出顺序不因降级而变。
- 让步链：**可重编译 > 语义等价 > 可读 > 格式**。任何格式规则与可编译冲突时，可编译优先。

## 6. 失败与降级

```rust
pub struct EmitOutput {
    pub source: String,
    pub diags: Vec<DiagError>,
}
```

- **引用闭包的覆盖范围**：`close_references` 走查每个方法体（含 lambda 体，`ir::walk::for_each_body_stmt`）与 `decl.static_init`；`<clinit>` 没有占位体形态，悬空引用整块丢弃并记 `StaticInitDropped`（ADR 0029 §3），不是类级失败。
- `decl.initializer`（内联匿名类 `super(...)` 之后的语句、常量体的残余 `<init>`）**不需要**第二次走查，不是漏项：它的语句就是被 demote 之前的 `<init>` 体（或匿名类的 `<init>` 体），而那个方法体在 `prepare` 时已经被 `close_references` 走过一遍；demote 只搬语句、不引入新引用（M4c 收窄口径，取代 #68 里「单元级兜底」的写法）。
- body 里的局部/匿名类声明同样不在 `close_references` 里走查：它们是独立的 `ClassDecl`（各自一份 classfile），分别走自己的 `close_references`，`local_class` 只决定它们挂在哪里。顺序上是「`prepare` → `enum_body` → `local_class` → `inits`/`emit`」；任何新增的走查都必须证明自己覆盖的是新语句，而不是已走查语句的搬运。
- **自足性失败**（ADR 0035 §2）：独立回退类的打印面引用宿主词法作用域内绑定的名字（宿主链上的 `private` 嵌套类型、宿主方法的类型变量）且内联前置不成立 → 类级 `StandaloneIllegal`（不是 `EmitFailed`、不记 degraded）；同一次 `local_class` 调用里仍打印该名字的宿主/候选一起失败同一个码。
- **类级失败**：`prepare`、`inits` 或 `emit` 返回 `Err(DiagError { code: EmitFailed, ... })`。触发条件：默认包跨包类级引用、匿名类出现在签名、非法成员/类型名、修饰符矛盾、Java 9+ 接口私有方法、根类 synthetic、`module-info`、无法形成合法编译单元、单类输入的局部类/匿名类、构造器头不可得/不可打印（`CtorUnrepresentable`）、父类是非 static 成员类且 `super(...)` 首参不是本类自己的外层实例（`expr.super(...)` 不可表达，ADR 0012 §7；单类入口的壳不输出继承关系，子类型分支在壳模式下只认相等，ADR 0034 §4）。**静态初始化的不可打印与接口折叠不完整不在其中**：它们是 `StaticInitDropped` 的 degraded 面（ADR 0029 §3/§4）。批次里局部/匿名类的形态失败由 `local_class` 记 `LocalClassUnhosted`/`StandaloneIllegal`（类级，退出 6），不是 `EmitFailed`。
- **方法级降级**：方法体替换为 `throw new UnsupportedOperationException("kurisu: <DiagCode>");`（占位体格式以 [#17](https://github.com/sodekim/kurisu/issues/17) 为准），保留签名与修饰符，记 `DiagError { code: <DiagCode>, bci: None }`，继续输出。触发条件：`InvokeKind::Dynamic` 未还原（含 lambda 走到阶梯最后一档，`Unrepresentable`）、未配成 `Synchronized` 的 monitor（`SyncUnpaired`）、无法渲染的常量、`NewArray` 的 `dims` 长度越界（正常不可达，`lift` 已拒）、`InstanceOf` 基本类型、输入体内引用的局部/匿名类不在单元内（`NestUnresolved`）、访问器形状不命中或 owner 不可用（`AccessorUnresolved`）、`$SwitchMap$` 不可还原且不是本次写出的真实声明（`EnumSwitchUnresolved`）、调用点指向被丢弃成员（`Unrepresentable`）、`TypeRef::Class` 仍带数组描述符（内部不变量违反，`Unrepresentable`）。`prepare` 的引用闭包产生的占位同样计入本次批量汇总的 `placeholders`。构造器的占位体必须保留 `CtorCall`（head + `throw`）；`CtorCall` 实参不可渲染时不能退回普通占位体，按类级 `CtorUnrepresentable` 失败（ADR 0012 §6）。
- **成员级降级**：复杂枚举按 §5.4 降级；坏 `Signature` 回退擦除；缺初值补零值。都记 `Unrepresentable`，不阻断。静态初始化丢弃是**类级 degraded**（每类一条 `StaticInitDropped`），不是方法级占位。
- `DiagCode` 复用 `src/ir/CONTRACT.md` §7；`Stage::Emit` 标记输出层诊断。
- 库层不 panic；`emit` 的所有 `unwrap`/`expect` 只允许在测试。

## 7. 不变量

1. `emit` 只读 `Unit` 与 `Ctx`；不读 `model::ClassFile`、不读字节码、不查 classpath。
2. 确定性：同一 `Unit` + `Ctx` 两次输出逐字节相同；不输出时间戳、绝对路径、哈希序。
3. 两遍：先建 `NameTable`，再打印；import 集合只由 `NameTable` 决定。
4. 输出是合法 UTF-8；文件末尾恰好一个 LF。
5. 所有渲染出的类型名解析到 Java 8 合法源码名；无法解析时按 §6 降级/失败，不输出猜测的名字。数组恒为「元素类型 + `[]`」，描述符不落纸。
6. `Unit` 的成员顺序是 classfile 顺序；`emit` 不重排。
7. `emit` 不做命名算法：名字由 `names` pass 定（[`docs/adr/0006-local-naming.md`](../../docs/adr/0006-local-naming.md)），`emit` 不改名、不补名。

## 8. 变更规则

- 先改本文件，再改代码；输出层形状或渲染范围的变更需要新的 ADR。
- 新增 `Stmt` / `ExprKind` 变体必须同时更新本文件的渲染表、`emit` 与 dump。
- 数组创建的部分维度渲染由 [`docs/adr/0007-ir-a-write-array-monitor-nodes.md`](../../docs/adr/0007-ir-a-write-array-monitor-nodes.md) 从「只支持 `dims.len() == rank`」放宽为 `1 <= dims.len() <= rank`。
- `prepare` 的过滤规则变化必须同步更新 golden 与 `Unit` 的 dump 期望。
- 新增 Java 语法（Java 9+）不在本契约内；`source_level` 固定 52。
- `Lambda` / `MethodRef` 的渲染、实参位置 cast、交集 cast、匿名类回退与 `MethodType` / `MethodHandle` 的降级记录在 [`docs/adr/0008-lambda-invokedynamic.md`](../../docs/adr/0008-lambda-invokedynamic.md)。
- 宿主壳、嵌套类桩、`OuterThis` 渲染、`access$` 拒绝与 `$SwitchMap` 修正记录在 [`docs/adr/0011-nested-class-synthetic-members.md`](../../docs/adr/0011-nested-class-synthetic-members.md)。
- `Stmt::CtorCall`、`FieldDecl.init`、`inits` 折叠、构造器占位体与 enum header 记录在 [`docs/adr/0012-constructor-initialization.md`](../../docs/adr/0012-constructor-initialization.md)。
