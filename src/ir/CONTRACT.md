# IR 契约

本文件是 kurisu 反编译管线的施工入口。它定义 **IR-A**、**Region**、**IR-B** 的形状、不变量、生命周期、`Ctx` 接口、错误与预算。任何形状变更先改本文件，再改代码；架构级取舍记录在 [`docs/adr/0001-ir-shape.md`](../../docs/adr/0001-ir-shape.md)。

术语见 [`GLOSSARY.md`](../../GLOSSARY.md)。

## 1. 模块与依赖

单 crate `kurisu`（lib + bin）。模块与依赖方向：

```text
classfile ──► model ──► ir
input ──────► classfile + model + diag
classpool ──► input + classfile + model + diag   # 来源抽象在 input::source；池不看 ir/emit/passes
lift ───────► model + ir + diag
nest ───────► model + ir + diag
analysis ───► ir
structure ──► ir + analysis + diag
lambda ─────► ir + model + diag
convert ────► ir + diag
hierarchy ──► classpool + model   # TypeHierarchy 门面：消费 walker，被 types 调用
types ──────► ir + hierarchy + model + diag   # 只经门面，不直接依赖 classpool
passes ─────► ir + analysis + types + model + diag
assert_sugar ► ir + model   # 类级步骤（全 pass 后、prepare 前），不进 PassId
enum_body ──► ir + model + diag   # 单元级 pass，不进 PassId
local_class ► ir + model + diag   # 单元级 pass，不进 PassId
inits ──────► ir + model + diag
emit ───────► ir + model + diag
emit::enum_guard ──► ir + model + diag   # emit 内的单元级形态复核
diag ───────► ir
main ───────► 全部
```

- `classfile`：`cafebabe` 适配、vendor 补丁、`model::CodeView` 构造、输入枚举用的 `header`（只解析到 `this_class`）。不暴露 `cafebabe` 类型给上层。
- `input`：输入单元（嗅探、枚举、排序、同名、跳过、`-cp` 校验）与 `ClassSource`/`UnitSource`/`ClasspathSource`；不建 IR。
- `classpool`：来源链、四态查找、run 级负缓存、元数据/code 两条 LRU、输出单元级预算、`HierarchyWalker`、`PoolView`（`Ctx` 的唯一产品实现）。
- `model`：描述符、签名、常量、成员/属性视图、`Ctx` trait、`ClassRef`/`TypeRef`/`MethodDescriptor` 等词汇。拥有字符串（`Arc<str>`），不借用输入字节。
- `ir`：本文件定义的全部 IR 数据、`TypeTable`、`VarTable`。不依赖 `cafebabe`/`classfile`。
- `lift`：`CodeView` → `Cfg` + `ValueArena` + `TypeTable`；栈模拟、局部变量 SSA、Phi 插入。构造器另先提取 `CtorHead`（§3.2/§3.5）。
- `nest`：读 `model::nest_plan(&ClassFile)`（纯派生，和 `emit::prepare` 共用同一份 `NestPlan`），把外部实例字段读取改写成 `ValueOp::OuterThis`，丢弃 `<init>` 里的外部实例赋值；把被省略的外部实例参数的使用点改写成 `OuterThis`（`this(...)` 的首个实参丢弃），并在 `super`/`this`/`new` 调用点丢掉访问器构造器的隐藏参数掩码（尾部的标记形参 + `null` 实参 + 同 top-level）；外部实例字段按 `desc == 直接宿主 + final + synthetic` 识别，`this$k` 的名字只作注记，`OuterThis.level` 是宿主链索引（ADR 0034 §1–§3）；不读兄弟 classfile（见 [`docs/adr/0011-nested-class-synthetic-members.md`](../../docs/adr/0011-nested-class-synthetic-members.md) 与 [`docs/adr/0012-constructor-initialization.md`](../../docs/adr/0012-constructor-initialization.md) §7）。
- `analysis`：支配/后支配、自然循环/SCC、def-use、有界复制的 IR-A 图变换 `split`（`Cfg` + `ValueArena` → 新图，由 `structure` 驱动调用，§3.6）；纯函数，无全局状态。
- `structure`：`Cfg` → `RegionArena`；只做图论，不碰表达式。
- `lambda`：识别 lambda 调用点、递归反编译 impl 方法，把 `InvokeKind::Dynamic` 改写成 `ValueOp::Lambda` / `ValueOp::MethodRef`；递归经 `MethodDecompiler` 回调注入，不反向依赖单方法驱动（见 [`docs/adr/0008-lambda-invokedynamic.md`](../../docs/adr/0008-lambda-invokedynamic.md)）。
- `convert`：`RegionArena` + `ValueArena` + `Cfg` → `Body`；唯一的 A→B 转换点。`Cfg` 只用来取 `Value.def_block` 与每块的 `start_pc`（语句落位、`Switch` case 排序，§3.5），不读 `Block.instrs`；见 [`docs/adr/0007-ir-a-write-array-monitor-nodes.md`](../../docs/adr/0007-ir-a-write-array-monitor-nodes.md)、[`docs/adr/0010-bounded-copy-value-ownership.md`](../../docs/adr/0010-bounded-copy-value-ownership.md)。
- `hierarchy`：`TypeHierarchy` 门面（`is_subtype`/`common_supertype`/`printable`）；消费 `classpool::walk::HierarchyWalker` 与 `model` 的类元数据，按输出单元缓存祖先集合，被 `types` 调用；不反向依赖 `types`/`passes`/`emit`。
- `types`：描述符/Signature → `TypeRef`、上下界求解、cast 插入；读写 `TypeTable`；继承判定只经 `hierarchy` 门面，不直接摸池。
- `passes`：IR-B → IR-B；固定顺序，每个 pass 一个文件，按方法跑。
- `assert_sugar`：类级 `assert` 还原步骤（ADR 0030 §3），在 `decompile_methods` 内、全部方法的 pass 链之后、`prepare` 与 `--dump=body` 投影之前跑一次；不属于 `PassId`，不进 `--dump-after`。
- `enum_body`：单元级 pass（`prepare` 之后、`local_class` 之前），把枚举常量体提升进宿主的 `enum_constants`；不进 `PassId`，不进 `--dump-after`。
- `local_class`：单元级 pass（`enum_body` 之后、`inits` 之前），把局部/匿名类内联或回退成独立类；不进 `PassId`，不进 `--dump-after`。
- `inits`：class-level IR-B 折叠，`emit::prepare` 之后、`emit::emit` 之前跑一次：恢复实例字段初值、规范构造器头、修 final 覆盖、处理 enum header（见 [`docs/adr/0012-constructor-initialization.md`](../../docs/adr/0012-constructor-initialization.md)）。
- `emit`：`Body` + `&dyn Ctx` → Java 源码；唯一的语法输出点。`emit::enum_guard` 是 emit 内部的单元级复核：在 `local_class` 之后、`inits`/`emit` 之前，按最终声明形态拒绝不可编译的 `case CONST:`（见 [`src/emit/CONTRACT.md`](../emit/CONTRACT.md) §6）。
- `diag`：`Budget`、`DiagError`、确定性 dump、原因码。

`ir` 的构造器收在 `lift`/`structure`/`convert` 内（`pub(crate)`），外部只读。未来拆 `kurisu-core` 时依赖图不变。

## 2. 生命周期

```text
bytes
  └─ classfile::parse ──► model::ClassFile        （拥有全部字符串）
       └─ lift::lift ───► LiftOutput { cfg, values, types, ctor_head, diags }
            └─ nest::lower ──► Cfg（原地改写外部实例读取）
                 └─ structure::structure ──► StructureOutput { arena, stats }
                      └─ lambda::lower ──► Cfg（原地改写 indy 调用点）
                           └─ convert::convert ──► Body
                                └─ passes::pipeline ──► Body（原地）
                                     └─ assert_sugar::restore ──► 类级 assert 判定与改写
                                          └─ emit::prepare ──► Unit
                                               └─ inits::fold ──► Unit（原地）
                                                    └─ emit::emit ──► String
```

- `model::ClassFile` 与 IR 全 `'static`；不携带输入字节或 `cafebabe` 生命周期。
- `LiftOutput` 之后原始 `CodeView` 可以丢弃；IR 只保留 `bci` 与已解析的类型/常量。`LiftOutput.diags` 承载软约束阶段的非致命诊断（目前是 `DropFrame`），由 `drive` 附上方法索引后并入 `Output.diags`。
- `StructureOutput.arena` 只引用 `BlockId`/`ValueId`；`stats` 是本次结构的回退统计；`convert` 后可以丢弃 `Cfg`/`ValueArena`/`RegionArena`，`Body` 自包含。
- `model::CodeView.frames` 是 `StackMapTable` 的解析结果（帧偏移 + slot 对齐的 locals/stack，只有引用类型有值）：`lift` 只在声明候选为 `Unknown` 的块入口使用它；与声明冲突时整帧丢弃并记 `DropFrame`。帧缺失或解析失败不致命，表为空。
- `model::ClassFile.signature` 是类级泛型签名；`emit::prepare` 原样放进 `ClassDecl.signature`，只供打印，不进类型格。
- `convert` 读 `Cfg` 只取每块的 `start_pc`（`Switch` case 顺序）与 `Value.def_block`（值归哪个块），不读 `Block.instrs`，也不依赖 `CodeView`。
- `lambda::lower` 递归反编译 impl 方法时，经 `MethodDecompiler` 回调重跑整条 `lift → nest → structure → lambda → convert → passes`，拿到的 `Body` 是成品；深度由 `Budget::max_lambda_depth` 兜底。
- `passes` 不重建 `Body`，原地重写；每个 pass 返回 `PassStats`。
- `assert_sugar::restore` 在全部方法的 pass 链之后、`prepare` 与 `--dump=body` 投影之前做**整类判定**（字段身份 + `<clinit>` store 形态 + 每个读点都是可识别 guard + 条件可重构 + detail 是 `AssertionError` 的八个重载之一）；成立才把 guard 换成 `Stmt::Assert` 并删 `<clinit>` 的 `putstatic`，不成立整类保持脱糖、不记诊断。它只改 `Body`，不是 `PassId`；`--dump-after` 快照仍是脱糖 guard。
- `inits` 是 class-level、每 `Unit` 一次；构造器体被拒时，驱动先用 `convert::ctor_stub` 把 `CtorHead` 降成 `CtorCall + throw` 占位体。head 不可得的构造器在 `prepare`/`inits` 走类级失败（ADR 0012 §6）。

## 3. IR-A

### 3.1 Cfg / Block / Term

```rust
use std::ops::Range;
use std::sync::Arc;
use smallvec::SmallVec;
use crate::model::{BootstrapArg, BootstrapRef, CatchKind, ClassRef, Constant, MethodDescriptor, MethodHandleRef, RefKind, SignatureRef, TypeRef};

pub struct Cfg {
    pub blocks: Vec<Block>,
    pub handlers: Vec<ExceptionRange>,
    pub entry: BlockId,
    pub exit: BlockId,
}

pub struct BlockId(pub(crate) u32);

pub struct Block {
    pub id: BlockId,
    pub start_pc: u32,
    pub end_pc: u32,
    pub instrs: Range<usize>,       // model::CodeView 指令下标
    pub trampoline: bool,           // 恰好一条 goto、无语句；E 折叠用
    pub stack_in: Vec<ValueId>,
    pub term: Term,
    pub succ: SmallVec<[BlockId; 2]>,
    pub pred: SmallVec<[BlockId; 4]>,
}

pub enum Term {
    Goto(BlockId),
    Branch { cond: ValueId, if_true: BlockId, if_false: BlockId },
    Switch { key: ValueId, cases: Vec<(i32, BlockId)>, default: BlockId },
    Return(Option<ValueId>),
    Throw(ValueId),
}

pub struct ExceptionRange {
    pub start_pc: u32,
    pub end_pc: u32,
    pub handler: BlockId,
    pub catch: CatchKind,
}
```

`Term` 是边的唯一事实来源；`succ`/`pred` 由 `Cfg::new` 从 `Term` 派生，pass 不得手改。需要 `EdgeKind` 的分析从 `Term::successors()` 迭代，不另存边表。

### 3.2 ValueArena / Value

```rust
pub struct ValueArena {
    pub values: Vec<Value>,
    pub uses: Vec<u32>,             // 与 values 等长，由 def-use 重算
}

pub struct ValueId(pub(crate) u32);

pub struct CtorHead {
    pub target: CtorTarget,
    pub desc: MethodDescriptor,     // 目标构造器描述符；nest 用它删访问器标记参数
    pub args: Vec<ValueId>,
}

pub enum CtorTarget { Super, This }

pub struct Value {
    pub op: ValueOp,
    pub args: SmallVec<[ValueId; 4]>,
    pub ty: TypeVarId,
    pub bci: u32,
    pub def_block: BlockId,
    pub effects: EffectMask,
}

pub enum ValueOp {
    Const(Constant),
    LocalGet(LocalId),
    LocalPut(LocalId),              // 局部写：args = [value]；v0.1 的语句落位节点
    Caught,                         // 处理器入口栈上的异常对象；只被 astore 的 LocalPut 消费
    OuterThis { level: u32 },       // 外部实例：level 是宿主链索引，0 = 顶层类（不是 this$k 的 k）
    FieldGet { owner: ClassRef, name: Arc<str>, desc: TypeRef, is_static: bool },
    FieldPut { owner: ClassRef, name: Arc<str>, desc: TypeRef, is_static: bool },
    ArrayLoad,
    ArrayStore,
    NewArray { array: TypeRef },   // 数组类型含元素类型与维数；args 是已给定的维度
    Invoke { kind: InvokeKind, owner: ClassRef, name: Arc<str>, desc: MethodDescriptor },
    New(ClassRef),
    Cast(TypeRef),
    BinOp(BinOpKind),
    UnOp(UnOpKind),
    Cmp { kind: CmpKind },          // lcmp/fcmpl/fcmpg/dcmpl/dcmpg：只允许被紧随的 if<cond> 折叠
    InstanceOf(TypeRef),
    Length,
    MonitorEnter,
    MonitorExit,
    Lambda(Arc<LambdaBody>),
    MethodRef(Arc<MethodRefInfo>),
    Phi(Vec<(BlockId, ValueId)>),
}

pub enum InvokeKind {
    Static,
    Virtual,
    Special,
    Interface,
    Dynamic { bootstrap: Box<BootstrapRef> }, // 装箱只为尺寸；形状仍是 §3.2 的 BootstrapRef
}

pub struct LambdaBody {
    pub params: Vec<LocalId>,   // lambda 形参，属 body.vars
    pub body: Body,             // 成品 IR-B，已跑完自身的 passes
    pub markers: Vec<ClassRef>, // FLAG_MARKERS；只生成 Intersection cast
    pub anon: Option<ErasedSam>,// 第 2 档（ADR 0008 §6）：渲染成匿名类
}

// ADR 0008 §6 第 2 档：bridge 与 instantiatedMethodType 不相容时，
// lambda 语法承载不了该调用点，改用匿名类。`name` 是 bootstrap
// `invokedName`（SAM 名），`desc` 是擦除的 `samMethodType`；匿名方法的签名
// 必须逐字用它，不能换成 instantiatedMethodType（那只是重载，匿名类仍抽象）。
pub struct ErasedSam {
    pub name: Arc<str>,
    pub desc: MethodDescriptor,
}

pub struct MethodRefInfo {
    pub form: MethodRefForm,
    pub owner: ClassRef,
    pub name: Arc<str>,         // 构造器引用写 "<init>"
    pub desc: MethodDescriptor,
    pub markers: Vec<ClassRef>, // 同上
}

pub enum MethodRefForm { Type, Ctor, Bound, Super }

// 以下四个是 model 的词汇（常量池 / bootstrap 视图），ir 只引用不定义。
pub struct BootstrapRef {
    pub owner: ClassRef,
    pub name: Arc<str>,
    pub desc: MethodDescriptor,
    pub args: Vec<BootstrapArg>,
}

pub enum BootstrapArg {
    MethodType(MethodDescriptor),
    MethodHandle(MethodHandleRef),
    Class(ClassRef),
    Int(i32),
    String(Arc<str>),
    Other,                      // v0.1 不建模的实参（字段 handle、long/float/double 字面量）；出现即不识别
}

pub struct MethodHandleRef {
    pub kind: RefKind,
    pub owner: ClassRef,
    pub name: Arc<str>,
    pub desc: MethodDescriptor,
}

pub enum RefKind { InvokeStatic, InvokeVirtual, InvokeSpecial, InvokeInterface, NewInvokeSpecial }

pub struct EffectMask(u8);
impl EffectMask {
    pub const PURE: Self;      // 可删除、可重排
    pub const MAY_THROW: Self; // 可能抛异常
    pub const READS: Self;     // 读字段/数组
    pub const WRITES: Self;    // 写字段/数组
    pub const CALLS: Self;     // 调用
    pub const SYNC: Self;      // monitor：进入/退出临界区
}
```

`args` 的顺序按 `ValueOp` 固定：

| `ValueOp` | `args` |
| --- | --- |
| `Const` / `LocalGet` / `OuterThis` / `New` | `[]` |
| `LocalPut` | `[value]` |
| `Caught` | `[]` |
| `FieldGet` | `[target]`（非 static）；static 为 `[]` |
| `FieldPut` | `[target, value]`（非 static）；static 为 `[value]` |
| `ArrayLoad` | `[array, index]` |
| `ArrayStore` | `[array, index, value]` |
| `NewArray` | `[dim0, dim1, ...]`（已给定的维度长度，按维序，`1 <= len <= rank`） |
| `MonitorEnter` / `MonitorExit` | `[lock]` |
| `Invoke` | `[receiver?, arg0, arg1, ...]`（static 无 receiver） |
| `Cast` | `[value]` |
| `BinOp` | `[lhs, rhs]` |
| `UnOp` | `[value]` |
| `Cmp` | `[lhs, rhs]` |
| `InstanceOf` | `[value]` |
| `Length` | `[array]` |
| `Lambda` | 捕获值，按 indy 描述符顺序；实例 impl 的 `args[0]` 是接收者 |
| `MethodRef` | `Bound`/`Super` 时恰为 `[receiver]`；`Type`/`Ctor` 为 `[]` |
| `Phi` | `[]`（参数在 `ValueOp::Phi` 内） |

`effects` 位（未列出的 `ValueOp` 保持既有取值）：

| `ValueOp` | `effects` |
| --- | --- |
| `LocalPut` | `WRITES`（局部定义点；不可删除、不可越过重排） |
| `NewArray` | `MAY_THROW`（`NegativeArraySizeException` / `OOME`） |
| `FieldPut` | `WRITES \| MAY_THROW`（非 static 的 `NPE`；静态写还可能触发类初始化） |
| `ArrayStore` | `WRITES \| MAY_THROW`（`NPE` / `AIOOBE` / `ArrayStoreException`） |
| `MonitorEnter` / `MonitorExit` | `SYNC \| MAY_THROW`（`NPE` / `IllegalMonitorStateException`） |
| `Lambda` / `MethodRef` | `CALLS`（创建点求值捕获值并分配对象；不可删、不可重排） |

约定：

- 效果位是内联屏障的来源：`move_is_legal` 的屏障 = `CALLS | WRITES | SYNC`，与 [`docs/adr/0002-type-expression-boundary.md`](../../docs/adr/0002-type-expression-boundary.md) §3 的「调用、字段写、数组写、monitor」一一对应。
- `NewArray.array` 是**完整**数组类型（`TypeRef::Array(base, rank)`，`rank >= 1`），`args.len() <= rank`；三种 opcode 在 `lift` 归一：`newarray` → `rank = 1`，`anewarray C` → `rank = 1 + rank(C)`（`C` 可以是数组类，`anewarray [I` 就是源码的 `new int[n][]`），`multianewarray C k` → `rank = rank(C)`、`k` 取指令第三字节。
- `FieldPut.desc` 来自常量池的字段引用，是结构事实；`ArrayStore` 不存元素类型，元素目标类型由 `args[0].ty` 求（ADR 0002 §13 的 cast 目标表），节点上再存一份就是第二个事实源。
- `MonitorEnter`/`MonitorExit` 的 `ty` 解析为 void；`convert` 只做直译产出 `Stmt::MonitorEnter`/`MonitorExit`，`Stmt::Synchronized` 仍由 IR-B pass 合成（§5.4 不变量 8），配对、优先级与回退归 [#9](https://github.com/sodekim/kurisu/issues/9)。锁操作数有 1 次 enter + 1..n 次 exit（`uses >= 2`），按 ADR 0002 §3 必然物化成临时变量，所以配对的锁身份是 `ExprKind::Local(LocalId)` 相等。
- `InstanceOf` 收 `TypeRef`（`instanceof` 的操作数可以是数组类型），`args` 仍为 `[value]`，effects 不变。
- `OuterThis { level }` 只由 `nest` 产出，是 `PURE` 值；`level` 是宿主链**索引**（0 = 最外层类，`n` = 链上第 `n` 层），**不是** `this$k` 的 `k`：后者是直接宿主的**实例层**（`static` 层级不推进），只作注释与诊断（ADR 0034 §1）。`this` 仍是 `LocalGet(slot 0)`，`OuterThis` 从不表示 `this`。
- `ClassRef` 承载任意内部二进制名，**含数组描述符**（`[I`、`[Ljava/lang/String;`）：`int[] a; a.clone()` 编出 `invokevirtual [I.clone`，`Invoke.owner` 就是数组类名。`Ctx` 对数组名一律返回 `None` 元数据；`emit` 的 `NameTable` 与 import 收集只收可打印类型引用，数组 `ClassRef` 不进。
- **数组描述符只作身份，`TypeRef::Class` 不含描述符**（[ADR 0031](../../docs/adr/0031-array-type-shape.md) 决策一）：数组是 `TypeRef::Array(Box<TypeRef>, u8)` 的一等形态。描述符在 `classfile` 边界解码一次（`model::descriptor::class_name_to_type`），`FrameType::Object` 携带的是解码后的 `TypeRef`；`ClassRef` → 类型的每一处转换都必须走这条单一路径，不得把 `ClassRef` 直接包成 `TypeRef::Class`（含 `Invoke.owner` 当接收者类型用的场合）。解码失败降 `TypeRef::Unknown`，不 `unwrap`、不新增码。

`ValueOp::Cmp { kind }` 是 `lcmp`/`fcmpl`/`fcmpg`/`dcmpl`/`dcmpg` 的符号结果：`args = [lhs, rhs]`、`ty` 解析为 `int`、`PURE`。它**只**服务于紧随其后的 `if<cond>`：`lift` 在 `condition_value` 里把 `cmp` + `if<cond>` 折回一个源码比较（`BinOp`，必要时包一层 `UnOp(Not)`），谓词按 `CmpKind` 的 NaN 语义选（`cmpg` 的 NaN 是 `1`、`cmpl` 是 `-1`）。折完之后 `Cmp` 节点 `uses == 0`，按 §3.4 不变量 7 作为死 `PURE` 值丢弃；**任何仍有 use 的 `Cmp` 都是方法级 `UnsupportedBytecode`（"comparison result escapes a branch"）**，绝不进 IR-B——源码里没有 `-1/0/1` 这个表达式的对应物。

`ValueOp::Phi` 同时承载两类汇合：局部变量版本与操作数栈槽。栈 `Phi` 的 `def_block` 是汇合块，`args` 的每条 `(pred, value)` 是沿该前驱边进入汇合点的值；`convert` 把它物化成合成临时变量，并在每条前驱边上发一次 `Assign`。局部变量汇合另在汇合块落一条 `LocalPut(phi_local)`，后续 `LocalGet` 读该版本。

`Lambda` / `MethodRef` 只由 `lambda` 阶段产出，`lift` 只记录 `InvokeKind::Dynamic`。捕获值与接收者放进 `args` 而非 `LambdaBody`，是为了让 def-use 的 `uses` 计数看得到它们，避免被 §3.4 的死值规则删除。

`def_block` 是值的归属块，也是 §3.5 语句落位的唯一依据：`lift` 按 `bci ∈ [start_pc, end_pc)` 填，`analysis::split` 给克隆值填克隆块（§3.6）。`bci` 落在块区间内只是**必要**条件——克隆块与被克隆块区间相同。克隆值与原值共享 `op`、`ty`（同一个 `TypeVarId`，不复制类型约束）、`bci` 与 `effects`，只有 `args` 里的块内引用与 `def_block` 不同。

### 3.3 类型与局部变量

```rust
pub struct TypeTable { /* vars: Vec<TypeVar> */ }

pub struct TypeVarId(pub(crate) u32);

pub struct TypeVar {
    pub lower: TypeRef,
    pub upper: TypeRef,
    pub resolved: Option<TypeRef>,
    pub signature: Option<SignatureRef>,   // 声明处的泛型签名，只供打印
}

pub struct LocalId {
    pub slot: u16,
    pub version: u16,
}

pub struct VarTable { /* vars: Vec<VarInfo> */ }

pub struct VarInfo {
    pub local: LocalId,
    pub name: Option<Arc<str>>,     // LVT/LVTT 名；names pass 之后必有且方法内唯一
    pub ty: TypeVarId,
    pub decl_bci: Option<u32>,
    pub range: Option<(u32, u32)>,  // LVT 作用域
    pub is_param: bool,
    pub is_this: bool,
    pub synthetic: bool,            // `convert` 物化出的临时变量；`names` 命名 `t<k>`
}
```

`TypeRef::Unknown` 合法；`lower`/`upper` 为 `Unknown` 表示尚未收紧。`LocalId.version` 在同一槽位内按定义顺序递增；`this` 与参数是 `version == 0`。

`TypeVar.signature` 只在声明位置（方法返回/参数、字段、局部变量）携带泛型签名，供 `emit` 打印；它**不参与** `lower`/`upper` 的比较与 LUB。`SignatureRef` 由 `model` 拥有（原始字符串或其解析结果），`ir` 不解析签名。`model::TypeRef` 的 `Parameterized { raw, args }` 变体只表示可打印的泛型实参，**不得**出现在 `lower`/`upper`/`resolved` 里——求解格一律用擦除类型。同一待遇的还有 `Intersection(Vec<TypeRef>)`：只用于 lambda 的交集 cast（`(Runnable & Serializable)`），只打印、不进格。

`VarInfo.range` 是 LVT 证据，不新增字段：`coalesce` pass 用它把同一区间的多个 `LocalId` 版本合并成一个可赋值变量，`names` pass 在其后运行并填 `name`；`range.is_some()` 即「源码变量」，永不内联。命名规则（证据优先级、位置名、唯一性、声明落点）以 [`docs/adr/0006-local-naming.md`](../../docs/adr/0006-local-naming.md) 为准。

### 3.4 IR-A 不变量

1. `blocks[i].id == BlockId(i)`，按 `(start_pc, BlockId)` 升序——`analysis::split` 克隆出的块与被克隆块同 `start_pc`，排在它之后；`entry`/`exit` 是虚拟块，`entry` 无前驱，`exit` 无后继。
2. `term` 是边的唯一事实来源；`succ`/`pred` 由 `Cfg::new` 派生，只读。
3. `Branch` 的两个目标、`Switch` 的 `cases`/`default` 都是有效块；`Switch.cases` 的 key 唯一且升序。
4. `Return`/`Throw` 的 `succ` 为空；`analysis::postdom` 在分析视图里把无后继块连到 `exit`。
5. `handlers` 的范围对齐块边界（`start_pc`/`end_pc` 都是块首），`handler` 是块入口，`end_pc <= code_len`。
6. `stack_in.len()` 等于块入口栈深；`ValueOp::Phi` 的参数是 `(pred, value)`，`pred` 必须是前驱块。
7. `uses.len() == values.len()`；`uses` 由 def-use 重算（`analysis::split` 返回前必须重算一次），不手工维护，且**计入** `Term` 的引用（分支条件、`return`/`throw` 值、`switch` key）与后继块 `stack_in` 的引用。`uses == 0 && PURE` 可删；`uses == 0 && !PURE` 必须落成语句，形态由 `ValueOp` 决定（§3.5）。
8. 每个 `Value.ty` 在 `TypeTable` 内；`TypeRef::Unknown` 合法。
9. `Invoke` 的 `args[0]` 是 receiver（非 static）；`FieldGet` 非 static 时 `args[0]` 是 target。
10. `bci` 是产生该值的字节码绝对偏移；`Phi` 取汇合块入口 pc。值的归属由 `def_block` 决定，`bci` 只做块内排序与区间必要条件（§3.5）。
11. 非 `PURE` 的值不重排、不丢弃；`FieldPut`/`ArrayStore`/`MonitorEnter`/`MonitorExit` 是 effect-only 节点，`ty` 解析为 void，从不被内联进消费者表达式。
12. `ValueOp::Lambda.body` 是成品 IR-B（它自己的那一趟 `passes` 已经跑完）；外层 `passes` 只读不改，遇到 `Lambda` 透传不递归。`LambdaBody.params` 属 `body.vars`，与外层 `VarTable` 无关。`ExprKind::Lambda.captures` 是**外层**空间的表达式：`body` 里被捕获的 `is_this`/`is_param` 局部（不在 `params` 内，按 slot 升序）与 `captures` 一一对应，`emit` 按位置替换后打印；捕获值的物化只发生在外层，`body` 内部不得前奏赋值。`LambdaBody.anon` / `ExprKind::Lambda.anon` 只在第 2 档（[ADR 0008](../../docs/adr/0008-lambda-invokedynamic.md) §6）为 `Some`；此时 `markers` 必须为空（Java 8 不能对匿名类写交集 cast），`emit` 输出 `new Iface() { public <擦除返回> <SAM 名>(...) { … } }` 并记 `SugarDiverged`。
13. `ValueOp::MethodRef` 的 `args` 在 `Bound`/`Super` 时恰为 `[receiver]`，`Type`/`Ctor` 为 `[]`；`name` 为构造器引用时写 `"<init>"`。`markers` 非空时 `convert` 把创建点包成 `TypeRef::Intersection` 的 cast（只打印）。
14. `def_block` 必须是有效块；`analysis::split` 重建图时把它与 `Term`、`Phi`、`handlers`、`stack_in` 一起按新的 `BlockId` 重映射。

### 3.5 语句落位与死值

`convert` 把值图折成语句时，位置由值的归属块与 `bci` 共同决定：

- **块归属**：`Value.def_block == Block.id`（不变量 14）。`lift` 按 `bci ∈ [Block.start_pc, Block.end_pc)` 填它；`Phi` 的 `bci` 是汇合块入口 pc（不变量 10），归属汇合块；`stack_in` 里的值归定义它的前驱块；有界复制克隆出的值归克隆块（§3.6）。
- **块内顺序**：`(bci, ValueId)` 升序。
- `bci` 落在块区间内是**必要**条件而非充分条件：克隆块与被克隆块的 `start_pc..end_pc` 相同，只有 `def_block` 能区分两者。
- 为此 `convert` 只读 `Cfg` 的块表（`def_block` 归属、`start_pc` 排序），不读 `Block.instrs`，也不依赖 `CodeView`。

死值与 effect-only 值的落法：

| 情形 | 落法 |
| --- | --- |
| `LocalPut` | 首次定义 `Stmt::VarDecl { init: Some(value) }`；`coalesce` 之后可落 `Stmt::Assign { target: LValue::Local }` |
| `FieldPut` / `ArrayStore` | `Stmt::Assign { target: LValue::Field / LValue::Array, op: None }` |
| `MonitorEnter` / `MonitorExit` | `Stmt::MonitorEnter` / `MonitorExit` |
| `uses == 0` 的 void `Invoke` | `Stmt::Expr(invoke)`（方法调用是合法 StatementExpression） |
| `uses == 0` 的 `NewArray` 或任何返回非 void 的 effectful 值 | 物化：合成临时变量 + `Stmt::VarDecl { init: Some(..) }` |

- 数组创建不是 Java 的 StatementExpression（`new int[5];` 不可编译），死数组创建只能物化，不能进 `Stmt::Expr`；也不丢——它可能是方法里唯一的 `NegativeArraySizeException` / `OOME` 来源。
- 内联与否走 [`docs/adr/0002-type-expression-boundary.md`](../../docs/adr/0002-type-expression-boundary.md) §3，屏障是 `CALLS | WRITES | SYNC`。

构造器头的落位是 `convert` 的第一步：`CtorHead` 降成 `Stmt::CtorCall` 并固定为构造器 body 的第一条语句，不参与 `(bci, ValueId)` 排序。head 实参及其子树必须内联进 `CtorCall`，不得物化成声明在 head 之后的临时变量（Java 不允许 `super(...)` 之前有语句）；无法内联的实参使构造器不可表达。`CtorHead` 只由 `lift` 填（构造器里首个以 `this`（slot 0）为接收者的 `invokespecial <init>`）；`lift` 在 body 提升之前先做一次受限的 head 扫描，使 body 提升失败时 head 仍可交给 `convert::ctor_stub`。`CtorTarget` 在 IR-A/IR-B 共用。

### 3.6 有界复制与 `analysis::split`

D 层回退（**有界复制**）是一次 IR-A 图变换：克隆一个块、把一条边重定向到克隆块，让区域重新变成单入口。输入输出都是 `Cfg` + `ValueArena`，不碰 `Region`；取舍见 [`docs/adr/0010-bounded-copy-value-ownership.md`](../../docs/adr/0010-bounded-copy-value-ownership.md)，分层见 [`docs/adr/0003-control-flow-structuring.md`](../../docs/adr/0003-control-flow-structuring.md)。

**轮协议。** 一轮 = 一次完整的 `structure` 尝试 + 一次 `split` 应用。该轮内所有需要 D 的区域各出一个请求，按 `(target.start_pc, target.BlockId)` 升序合并去重后一次性应用；**同一个块在整次 `structure` 里最多被克隆一次**（按 `start_pc` 记账——克隆块与被克隆块同区间，重编号不影响记账）。应用后重跑下一轮，最多 `max_split_rounds` 轮、累计 `max_copy_blocks` 个克隆块。某个区域在一轮结束仍未闭合、且本轮没有为它产生新克隆时，该区域进 `Region::Dispatch`，后续轮次不再为它请求 split。

**候选过滤。** 选候选前先剔除不可克隆的块：

- 虚拟块 `entry` / `exit`；
- handler 入口块；
- `start_pc` 或 `end_pc` 与任一 `ExceptionRange` 边界重合的块（重复的 `start_pc` 会破坏 §4.2 不变量 10 的 Try 边界识别）；
- `stack_in` 含 `Phi` 的块（v0.1 快路径）；
- 有「块内定义的值流向非 `Phi` 的 `stack_in` 槽位」的块（见下）。

过滤后按 `(start_pc, BlockId)` 升序取候选。被剔除的候选**不重试、不换目标**：该区域直接走 D→S。

**克隆单位。** 克隆块 `C'` 复制 `C` 的 `start_pc` / `end_pc` / `instrs`，`stack_in` 原样（`C` 无 `Phi` 时各前驱的值本来就一致），`Term` 是 `C` 的副本。块内定义的**每个值都克隆出新 `ValueId`**：

| 字段 | 克隆值取值 |
| --- | --- |
| `def_block` | `C'` |
| `op` / `ty` / `bci` / `effects` | 与原值相同（`ty` 共享同一个 `TypeVarId`，不复制类型约束） |
| `args` | 指向块内的值改指其克隆，块外的值不变 |

克隆值按原 `ValueId` 升序追加到 arena 末尾，因此 `C'` 的块内 `(bci, ValueId)` 顺序与 `C` 一致。`clone_of(v)` 的定义：`def_block(v) == C` 时取 `v` 的克隆，否则取 `v` 本身。

**`Term` 重映射。** 被重定向的是**进入** `C'` 的那条边，`C'` 的出边与 `C` 相同，因此 `C'` 的 `Branch.cond`、`Switch.key`、`Return(Some(v))`、`Throw(v)` 一律换成 `clone_of(v)`，目标块不变。

**后继 `Phi` 补项。** 对 `C` 的每个后继 `D`：

- `D.stack_in[i]` 是 `Phi`：补一项 `(C', clone_of(C 那一项的值))`，不新增值；
- `D.stack_in[i]` 是非 `Phi` 值且定义在 `C` 之外：克隆仍提供同一个值，前驱保持一致，不动；
- `D.stack_in[i]` 是非 `Phi` 值且定义在 `C` 之内：克隆后前驱不再一致，**v0.1 拒绝**——那需要在 `D` 建新 `Phi` 并重写其支配域内的使用点，属于 v0.2 的局部 SSA 重建。

**`uses` 重算。** `split` 返回前重算 def-use（不变量 7）。克隆值继承块内使用，所以不会有克隆值凭空变成 `uses == 0`；`uses == 0` 的 effect-only 节点在 `C` 与 `C'` 各落一次语句（落法见上文表格）。未被克隆的外部值会因补项**多一次使用**，可能从内联翻成物化：允许，golden 变更须在提交说明里标注为 D 相关。

**重编号。** 重建后保持 `blocks[i].id == BlockId(i)`、按 `(start_pc, BlockId)` 升序，克隆块紧跟在被克隆块之后；`BlockId` 同时重映射 `Term`、`Phi`、`handlers`、`stack_in` 与 `Value.def_block`。

**拒绝即 S。** 候选被过滤光、应用后重跑仍无法闭合、或预算耗尽，都落到「该区域进 `Region::Dispatch`」，记 `CopyRejected` 或 `CopyBudgetExceeded`，退出码 0；不升级成整方法 dispatcher，已进 `Dispatch` 的块不再作为候选（落点表见 §7.0）。

## 4. Region

### 4.1 形状

```rust
pub struct RegionArena {
    pub regions: Vec<Region>,
    pub labels: LabelAllocator,
}

pub struct RegionId(pub(crate) u32);
pub struct LabelId(pub(crate) u32);

pub enum Region {
    Block(BlockId),
    Seq(Vec<RegionId>),
    If {
        branch: BlockId,
        then_: RegionId,
        else_: Option<RegionId>,
        follow: Option<BlockId>,
    },
    Loop {
        kind: LoopKind,
        header: BlockId,
        body: RegionId,
        follow: Option<BlockId>,
    },
    Switch {
        header: BlockId,
        cases: Vec<(i32, RegionId)>,
        default: Option<RegionId>,
        follow: Option<BlockId>,
    },
    Try {
        body: RegionId,
        catches: Vec<CatchClause>,
        finally_: Option<RegionId>,
    },
    Dispatch {
        entry: BlockId,
        blocks: Vec<RegionId>,   // 每个元素必须是 Region::Block
    },
    Labeled { label: LabelId, body: RegionId },
    Break(Option<LabelId>),
    Continue(Option<LabelId>),
    Return(Option<ValueId>),
    Throw(ValueId),
}

pub enum LoopKind { While, DoWhile, Infinite }

pub struct CatchClause {
    pub kinds: CatchKinds,
    pub body: RegionId,
}

pub enum CatchKinds {
    Any,
    Types(Vec<ClassRef>),   // 异常表顺序；同一 handler 的多个类型合并成一条 multi-catch
}
```

`Region` 只持 `BlockId`/`ValueId`/`LabelId`，不持表达式。条件与 selector 在 `convert` 时从 `branch`/`header` 的 `Term` + `ValueArena` 取。

### 4.2 Region 不变量

1. `regions` 是森林/树，无环；每个 `RegionId` 只被父节点引用一次。唯一例外是 `Switch.cases`：多个 key 指向同一 case body 时共享同一个 `RegionId`（`convert` 按 `RegionId` 分组合并 keys，`dump_region` 也按 `RegionId` 合并打印），语义上仍是一棵每个 body 只有一个父的树。
2. `Seq` 不直接嵌 `Seq`、不嵌空；单元素 `Seq` 折叠。
3. 每个 Region 引用的块集合等于其作用域；子 Region 的块集合互不相交（`Try` 的 body/catches/finally 各占独立块）。例外是 `If` 的两臂：javac 会让两臂共用一个 `return`/`throw` 收尾块，`||` 形状里 then 体也被复制一份，因此两臂可以各持同一块的副本（两臂是各自的 Java 块作用域，副本不产生重复声明）；`structure` 按块记账只在 case body 上强制执行，因为同一 switch 的所有 case 共用一个 Java 块作用域。
4. `If.branch` 的 `Term::Branch` 指向 then/else 入口；`then_` 是“不是 `follow` 的那一侧”，`else_` 只在另一侧非空时存在；`follow` 是区域内以区域出口封顶的立即后支配点，两侧都以 `Return`/`Throw` 终止时为 `None`。条件极性由 `convert` 决定，`Region` 不存极性。
5. `Loop.header` 是回边目标且支配所有 latch；`While` 的 `header` 是条件分支且恰好一个后继在循环外；`DoWhile` 没有顶部条件分支且循环体内恰好一个 latch 分支回 `header`，多于一个 latch 时降为 `Infinite`；`Infinite` 的出口只能是 `Break`/`Return`/`Throw`。`follow` 在出口唯一时给出，否则 `None`。
6. `Switch` 只在所有 case/default 目标都能在 `follow` 闭合时生成；`cases` 按 key 升序存，`convert` 按目标 `start_pc` 排序输出；多个 key 指向同一区域时共享同一个 `RegionId`（见不变量 1），`convert` 把它们合并成一个 `SwitchCase.keys`；`default` 目标等于 `follow` 时为 `None`；case 目标等于 `follow` 时用 `Break` 叶子表示空 case；fallthrough 由 case body 的终结符推导（`Goto(下一个 case 入口)` 或 `If.follow = 该入口` 为 fallthrough，`Goto(follow)`/`Return`/`Throw` 为补 `break`），不另存字段。

   `follow` 的首选仍是「以区域出口封顶的 `ipdom(header)`」，`Some(boundary)` 表示封顶到区域出口。javac 常见形态里部分 case body 以 `Return`/`Throw` 结束，此时 `ipdom(header)` 是虚拟出口，真正的汇合只是「所有 case body 的共同正常出口」；`structure` 用一趟可回滚的探测结构化求这个汇合点（用于生成案例里的 `switch { … }` 之后继续的语句），探测不到就退回区域出口。case body 只能从 `follow` 或按 `start_pc` 排序的「下一个 case body 入口」离开；其余情形（跳进别的 case、跳到 follow 之外、多出口）都属于 D/S 边界（[#37](https://github.com/sodekim/kurisu/issues/37)），当前显式拒绝而不是造 if 链。
7. `Break`/`Continue` 的 label 必须指向外层 `Labeled`/`Loop`；`Continue` 只能指向循环；最内层目标用无 label 形式。
8. `Labeled` 只在被 `Break`/`Continue` 引用时生成；label 在源与目标的 LCA 分配，按 Region 树前序首次引用稳定编号。
9. `Return`/`Throw` 只作为 Region 叶子出现；`Seq` 的最后一个元素可以是它们。
10. `Try` 在区域入口与某处理器组的最小 `start_pc` 相同时建立，优先于同起点的 `Loop`/`If`；异常边不参与支配/后支配/`follow`/`can_close`。处理器组是共享同一 `handler` 块的异常表条目，自覆盖条目（`handler` 落在自身 `[start_pc, end_pc)` 内）在分组前丢弃；同一 handler 的不同 `kinds` 的 covered 必须相同，`Any` 与 `Type` 不得混挂。组间关系按正常可达块集合判：真包含 → 嵌套，相等 → 同 Try 兄弟子句，不相交 → 并列，其余（部分重叠）→ `TryOverlap` 方法级拒绝。
11. `Try.body` 由普通 outside-in 区域递归从组入口产出，**不被单区间或 covered 集合裁剪**——多段组的各段靠范围外的收尾块（`monitorexit` 后的 `goto`、finally 复制体、close stub）连成一个区域，`structure` 不识别它们；`covered` 只决定入口与 handler 归属。
12. `Try` 的 follow 取 covered 出口块的局部 ipdom，不唯一时封顶到外层区域出口。
13. `Dispatch.entry` 必须是 `blocks` 中某个 `Region::Block` 的块；每个 `blocks` 元素都是 `Region::Block`；`Dispatch` 不嵌套；状态编号按 `blocks` 顺序分配，状态转移由这些块的 `Term` 读取，`Dispatch` 的状态图可以有环但 Region 树无环。
14. `Region` 不出现 `LoopKind::For`；`for`/for-each 由 IR-B 的 pass 从 `Stmt::While` 提升。

## 5. IR-B

### 5.1 Body / Stmt / LValue

```rust
pub struct Body {
    pub root: Stmt,
    pub types: TypeTable,
    pub vars: VarTable,
}

pub enum Stmt {
    Seq(Vec<Stmt>),
    Block { label: Option<LabelId>, stmts: Vec<Stmt> },
    VarDecl { local: LocalId, ty: TypeVarId, init: Option<Expr> },
    Assign { target: LValue, op: Option<BinOpKind>, value: Expr },
    CtorCall { target: CtorTarget, args: Vec<Expr> },
    Expr(Expr),
    MonitorEnter(Expr),
    MonitorExit(Expr),
    If { cond: Expr, then_: Box<Stmt>, else_: Option<Box<Stmt>> },
    While { cond: Expr, body: Box<Stmt> },
    DoWhile { body: Box<Stmt>, cond: Expr },
    For {
        init: Vec<Stmt>,
        cond: Option<Expr>,
        update: Vec<Stmt>,
        body: Box<Stmt>,
    },
    ForEach {
        local: LocalId,
        ty: TypeVarId,
        iterable: Expr,
        body: Box<Stmt>,
    },
    Switch {
        selector: Expr,
        cases: Vec<SwitchCase>,
        default: Option<Box<Stmt>>,
    },
    Try {
        resources: Vec<Resource>,
        body: Box<Stmt>,
        catches: Vec<Catch>,
        finally_: Option<Box<Stmt>>,
    },
    Labeled { label: LabelId, body: Box<Stmt> },
    Break(Option<LabelId>),
    Continue(Option<LabelId>),
    Return(Option<Expr>),
    Throw(Expr),
    /// `assert cond;` / `assert cond : detail;`，只由 `assert_sugar` 的
    /// 类级步骤写入；`detail` 是 AssertionError 构造函数的实参。
    Assert { cond: Expr, detail: Option<Expr> },
    Synchronized { lock: Expr, body: Box<Stmt> },
    Empty,
}

pub struct SwitchCase {
    pub keys: Vec<SwitchKey>,    // 共享同一 body 的 case 合并；空 = 只有 default 标签
    pub body: Vec<Stmt>,
    pub falls_through: bool,     // false 时 emit 补 break
    pub is_default: bool,        // 该组同时带 default: 标签（default 不在最后或与 case 共 body）
}

// v0.2：`convert` 只产出 `Int`；`enum_switch` 把整组换成 `EnumConst`
// （ADR 0022 §11）；`string_switch` 把整组换成 `Str`（ADR 0030 §2）。
pub enum SwitchKey {
    Int(i32),
    EnumConst(Arc<str>),         // 常量简单名；`case RED:` 不允许限定名
    Str(Arc<str>),               // 字符串值；`source_text()` 引号转义为 `case "…":`
}

pub struct Catch {
    pub kinds: CatchKinds,
    pub param: LocalId,
    pub body: Box<Stmt>,
}

pub struct Resource {
    pub local: LocalId,
    pub ty: TypeVarId,
    pub init: Expr,
}

pub enum LValue {
    Local(LocalId),
    Field {
        target: Option<Expr>,
        owner: ClassRef,
        name: Arc<str>,
        desc: TypeRef,
        is_static: bool,
    },
    Array { array: Box<Expr>, index: Box<Expr> },
}
```

`CtorCall` 是构造器首条的 `super(...)`/`this(...)`；`CtorTarget` 复用 §3.2 的定义。

`Stmt::Assert { cond, detail }` 是 `assert cond;` / `assert cond : detail;` 的节点，只由 `assert_sugar::restore` 在类级步骤写入（全 pass 链之后、`prepare` 与 `--dump=body` 投影之前），不是 `PassId`、不进 `--dump-after`。判定是整类原子：字段身份（本类声明 `static final synthetic boolean $assertionsDisabled`）、`<clinit>` 的 store 形态可证（`!Class.desiredAssertionStatus()`）、该类每个读点都落在 guard 里、guard 失败分支恰为一条 `Throw(new AssertionError(...))`、条件可整体重构、detail 是八个重载之一；任一不成立整类保持脱糖且零诊断。成立时同时删 `<clinit>` 里对应的 `putstatic`；`$assertionsDisabled` 字段本身不单独删，由 `emit::prepare` 规则 A（无引用点）自然丢弃。dump 词法：行 `assert`，随后 `cond` 前缀子节点，带 detail 时再一个 `detail` 前缀子节点。

### 5.2 Expr

```rust
pub struct Expr {
    pub kind: ExprKind,
    pub ty: TypeVarId,
    pub bci: u32,
}

pub enum ExprKind {
    Const(Constant),
    Local(LocalId),
    OuterThis { level: u32 },
    FieldGet {
        target: Option<Box<Expr>>,
        owner: ClassRef,
        name: Arc<str>,
        desc: TypeRef,
        is_static: bool,
    },
    ArrayLoad { array: Box<Expr>, index: Box<Expr> },
    Invoke {
        kind: InvokeKind,
        owner: ClassRef,
        name: Arc<str>,
        desc: MethodDescriptor,
        args: Vec<Expr>,
    },
    New(ClassRef),
    NewArray { elem: TypeRef, dims: Vec<Expr> },
    /// `new T[] { v0, v1, ... }` restored by the `array_init` pass.
    ArrayInit { elem: TypeRef, values: Vec<Expr> },
    Cast { value: Box<Expr>, to: TypeRef },
    BinOp { op: BinOpKind, lhs: Box<Expr>, rhs: Box<Expr> },
    UnOp { op: UnOpKind, value: Box<Expr> },
    InstanceOf { value: Box<Expr>, ty: TypeRef },
    Length(Box<Expr>),
    Lambda {
        params: Vec<LocalId>,        // SAM 形参，属 body.vars
        body: Box<Body>,             // 成品 IR-B，外层 pass 不进入
        captures: Vec<Expr>,         // 捕获值，属**外层** body 的类型/变量空间
        anon: Option<ErasedSam>,     // Some = 第 2 档，渲染成匿名类
    },
    MethodRef {
        form: MethodRefForm,
        owner: ClassRef,
        name: Arc<str>,
        desc: MethodDescriptor,
        receiver: Option<Box<Expr>>,
    },
    Ternary { cond: Box<Expr>, then_: Box<Expr>, else_: Box<Expr> },
}
```

`Expr` 是嵌套树，不是 arena。`convert` 负责从 `ValueArena` 内联或物化临时变量；物化后的临时变量是 `ExprKind::Local(LocalId)`，由 `VarDecl`/`Assign` 定义。

`NewArray.elem` 是数组类型（`TypeRef::Array(base, rank)`），`dims.len() <= rank`；渲染为 `new base[d0]...[dk-1]` 再补 `rank - k` 个 `[]`。`ArrayInit.elem` 同样是完整数组类型，`values` 是 `new T[] { ... }` 的元素；它只由 `array_init` 从常量长度分配加连续 `0..n-1` store 提升，`emit` 不自行构造。`InstanceOf.ty` 收 `TypeRef`，因为 `instanceof` 的操作数可以是数组类型。

`Constant` 是 `model` 的常量视图，v0.1 至少覆盖 `Int(i32)`、`Long(i64)`、`Float(f32)`、`Double(f64)`、`String(Arc<str>)`、`Char(char)`、`Boolean(bool)`、`Null`、`Class(TypeRef)`、`MethodType(MethodDescriptor)`、`MethodHandle(MethodHandleRef)`。后两种只作为 bootstrap 实参被消费；它们出现在源码位置（`LDC`）时输出侧无法表达 → 方法级 `Unrepresentable`（见 [`docs/adr/0008-lambda-invokedynamic.md`](../../docs/adr/0008-lambda-invokedynamic.md)）。

`Unit` 是 IR-B 的类级根（`package` + `ClassDecl` 树 + `static_init` + 嵌套类），形状与组装规则见 [`src/emit/CONTRACT.md`](../emit/CONTRACT.md) §2–§3；`Body` 仍是方法体。`emit` 只吃 `Unit` + `Ctx`。`ClassDecl` 的 `FieldDecl.init: Option<FieldInit>` 承载声明初值（static 来自 `ConstantValue`，实例来自 `inits` 恢复），`FieldInit { expr, types }` 自带 `TypeTable`，避免类级表达式带悬空的 `TypeVarId`；规则见 ADR 0012 §3–§5。

`ClassDecl.static_init: Option<Body>` 仍是 `<clinit>` 的整体：**不做静态上提**（不把赋值搬回字段声明），也**不引入** `StaticInitPlan` 节点。`prepare` 在打印不出来时把它整块置 `None`，`inits` 只把接口的顶层直存折回声明，`emit` 在渲染失败时把它当没有处理。块被丢弃后，没有初值的 `static final` 由 `prepare`/`inits`/`render` 补 JVM 默认值（`model::zero_value` 是唯一映射），写检测是 `<clinit>` 的 `putstatic` 地址扫描（ADR 0029 §1–§5）。

### 5.3 BlockResult

```rust
pub struct BlockResult {
    pub block: BlockId,
    pub stmts: Vec<Stmt>,
    pub term: Term,
}
```

`BlockResult` 是 `convert` 的内部中间视图：按块攒语句与终结符，再包成 `Block`/`Seq`；它不进入 `Body`，`structure` 也不产出它（`structure` 在 `convert` 之前运行）。

### 5.4 IR-B 不变量

1. `Body.root` 是 `Stmt::Seq`。
2. `Return`/`Throw` 只在 `Stmt` 层；`ExprKind` 没有 return/throw。
3. `Stmt::Expr` 只放合法 Java 语句表达式：方法调用、`new`（类实例创建）、自增/自减。裸字段读、裸 cast、`Outer.this` 必须先物化为临时变量；**数组创建不是语句表达式**，`NewArray` 落到语句位时一律物化成 `VarDecl`（§3.5）。
4. 每个 `LocalId` 在 `VarTable` 中恰好一条；`names` pass 之后每个 `LocalId` 都有 `name`，且在方法作用域内唯一（含 `this`、参数与合成变量，见 [`docs/adr/0006-local-naming.md`](../../docs/adr/0006-local-naming.md)）。
5. `Stmt::Assign` 的 `target` 与 `value` 类型兼容，由 types pass 保证；`op: Some` 表示复合赋值。
6. `Stmt::Switch` 的 keys 唯一；int 组内升序（`convert` 排好序），`EnumConst` 组按原 key 顺序，`Str` 组保源码顺序（`equals` 链在字节码里的出现顺序，不按字典序重排）；一个 switch 只用一种 key（`Int`、`EnumConst` 或 `Str`，混用非法）；case 顺序按源码/字节码顺序；`falls_through == false` 时 emit 补 `break`（body 以 `return`/`throw` 等不能正常结束时 emit 不补，见 JLS 14.21）。`default` 体只有一种表达：默认体是最后一组且没有 case key 时用 `Stmt::Switch.default`，否则该组 `SwitchCase.is_default = true`（`default:` 标签与它的 keys 同组输出，`default: case 5:` 非法形态不出现两次 body）；同一 `Stmt::Switch` 里不得同时出现 `default` 与 `is_default`。
7. `Stmt::Try` 的 catches 按异常表顺序；`resources` 按源码顺序；`finally_` 只在折叠成功后存在。
8. `Stmt::Synchronized` 只能由 pass 从 `MonitorEnter`/`MonitorExit` + catch-all 合成；enter/exit 与 catch 体必须用同一个 `LocalId`；emit 输出 `synchronized`，不输出裸 monitor。
9. `Stmt::Try.resources` 非空时，每个 `Resource.local` 只在 try body 内可见、不产 `VarDecl`，且 `resources` 为空等价于普通 `try`。
10. `Expr.bci` 是源值/指令偏移；合成节点取最小子节点 bci，未知为 `0`。
11. `Stmt::Block.label` 与 `Stmt::Labeled` 不嵌套同 label；`Labeled` 是通用形式。
12. `ExprKind::Lambda.body` 是成品 IR-B：外层 pass 不进入、不改写；它的 `TypeTable`/`VarTable` 与外层独立。`ExprKind::Lambda.anon` 是第 2 档（ADR 0008 §6）的只读标记，由 `lambda` 阶段写入、`convert` 原样搬运，`emit` 据此改印匿名类；任何 pass 不得改写它。
13. `ExprKind::MethodRef` 的 `receiver` 仅在 `Bound`/`Super` 时存在，且必须是可命名的接收者表达式。
14. 构造器 `Body` 恰有一条 `CtorCall` 且为 `root` 的第一条语句；`Super` 只在 `ClassDecl.super_` 存在时出现，`This` 指向本类。`super_ == None`（`java/lang/Object`）与简单 enum 的 `super(Enum)`（由 `inits` 删除）允许没有 `CtorCall`；非构造器 body 不得出现；pass 不得移动、复制或删除它。
15. `FieldDecl.init` 的 `FieldInit.types` 只服务该表达式；static 初值只来自 `ConstantValue`/零值补全，实例初值由 `inits` 恢复，表达式不得引用 slot 0 之外的 `LocalId`，可含 `OuterThis`。实例初值按 classfile 字段顺序执行，顺序必须与原始前导赋值序一致。
16. `Stmt::For.init` 只有两种合法形态，互斥：① 全是 `VarDecl`，且两两 `resolved` 的 `TypeRef` 相等（JLS 8 §14.4 的「一个类型 + 一个 declarator 列表」；`TypeVarId` 相等不代表文本相等）；② 完全不含 `VarDecl`（`StatementExpressionList`）。混排或两种类型非法。
17. `Stmt::For.init` 允许为空（`for (; cond; update)`）；`loop_form` 实际不产生空 `init`。`Stmt::For.update` 不含 `VarDecl`（JLS 8 §14.14.1 的 `ForUpdate` 是 `StatementExpressionList`）。
18. `ClassDecl.static_init` 可整块丢弃；丢弃后 `static final` 且 `init.is_none()` 的字段必须补上 JVM 默认值（非 `final` 静态字段保持无初值）。接口在 `inits` 之后 `static_init` 恒为 `None`。不新增计划节点：块的「有/无」加一份局部写入集已经表达全部状态（ADR 0029 §5）。
19. `Stmt::For` 的唯一生产者是 `loop_form`：它只把 `While` 之前的**最长同质后缀**放进 `init`，前缀原地保序留在 `for` 之前；**循环之后对该变量的写也算引用**（`used_after` 数读与写），拿不准就保持 `while`；运行在它之后的 pass 必须保持 16/17 两条。

### 5.5 IR-B v0.2 局部/匿名类增量

`local_class`（单元级 pass，不进 `PassId`/`--dump-after`）在 `passes` 之后、`inits`/`emit` 之前消费并写入下列形状（ADR 0015 §11、ADR 0020 §4）：

```rust
pub enum ClassKind { TopLevel, Member, Local, Anonymous, EnumConstantBody }

pub struct ClassDecl {
    // v0.1 字段不变，另加：
    pub kind: ClassKind,
    pub standalone: bool,              // 独立回退：同包顶层、原二进制名
    pub captures: Vec<CaptureBinding>,
    pub initializer: Option<Body>,     // 内联匿名类 super(...) 之后的语句
    pub enum_constants: Vec<EnumConstantDecl>, // 非空 = 提升形态（ADR 0021）
}

pub struct EnumConstantDecl {         // 一个 `NAME(args) { ... }`
    pub field: Arc<FieldInfo>,        // 常量列表的顺序与名字来源
    pub args: Vec<Expr>,              // 去掉 (String, int) header 的构造实参
    pub types: Arc<TypeTable>,        // args 的类型空间 = 宿主 <clinit> 的表
    pub body: Option<ClassDecl>,      // 常量体；`None` = 无 `{ ... }`
}

pub struct CaptureBinding {            // source 属外层 body 的类型/变量空间
    pub source: Expr,
    pub types: Arc<TypeTable>,
    pub vars: Arc<VarTable>,
}

pub enum Stmt { /* v0.1 */, LocalClass(Box<ClassDecl>) }
pub enum ExprKind { /* v0.1 */,
    NewAnon { base: ClassRef, args: Vec<Expr>, class: Box<ClassDecl> },
    Capture { index: u32 },            // 由所属 ClassDecl.captures 解析
}
```

- 局部类内联为宿主 body 的 `Stmt::LocalClass`（最低公共 block、首个引用前）；匿名类内联为 `ExprKind::NewAnon`，`class.initializer` 承载 `super(...)` 后的残余语句。
- `Capture` 只在被内联的局部/匿名类 body 中出现，按所属 `ClassDecl.captures` 的下标解析；捕获源保留在外层 body 的 `TypeTable`/`VarTable` 里（`CaptureBinding` 自带两者），因此嵌套类 body 仍自包含。`local_class` 的**捕获遮蔽**（ADR 0015 §5 #95）是 `names` 之后唯一允许写 `VarTable.name` 的地方：折叠前按名字查被内联 decl 子树的全部 `VarTable.name` + 自身字段名，变量冲突改名（后缀 ADR 0006 §4）、字段冲突走档 1 快照（局部类保留合成成员、匿名类插 `cap$<slot>` 局部），不改名时记 `CaptureDiverged`，不新增码、不升档 5。
- `standalone == true` 时该 `ClassDecl` 是独立输出单元根：保留合成捕获字段/构造参数、`this$k` 读原样保留（渲染为 `this.this$k`），`NameTable` 把整名当顶层简单名。
- `local_class` 之后仍走 `inits`/`emit`；`NewAnon`/`LocalClass`/`Capture` 不进入方法级 pass，任何 pass 不得在 `local_class` 之前构造它们。
- `MethodDecl` 的 v0.2 增量只有 `accessor_marker: bool`：`true` 表示这是保留下来的合成访问器构造器，末位 marker 参数打印成 `Object`、调用点传 `null`（ADR 0015 §7）。它与 `enum_header` 互斥，`prepare` 只在 `MethodDecision::Helper` 且方法是 `<init>` 时置位（§5.6）。
- `MethodDecl` 的 v0.3 增量是 `override_annotation: bool` 与 `param_slots: Option<Vec<u16>>`：
  - `override_annotation: bool`：只决定打印不打印一行 `@Override`，不参与任何表达式、类型或调用目标决策；判定来自 `decompile_methods` 的类级只读存在性查询（`MethodId → bool` 随 `MethodOutcome` 交给 `prepare`），它是打印的唯一开关。
  - `param_slots: Option<Vec<u16>>`：只服务**局部类捕获折叠后的原始槽位映射**（`local_class::fold_captures` 改写构造器描述符后，记录「描述符形参 → 原槽位」）；`None` 表示按描述符顺序推。函数体引用仍用 `LocalId` 原始槽位，它不参与任何表达式、类型或调用目标决策。
  形状、语义与打印位置以 [`src/emit/CONTRACT.md`](../emit/CONTRACT.md) §2/§5.2/§5.3 为准。

**枚举常量体增量（ADR 0021 §7）**。`enum_body`（单元级 pass，不进 `PassId`/`--dump-after`）在 `local_class` 之前跑，把一个已被分类的 body 声明写进宿主的 `enum_constants`：

- `ClassKind::EnumConstantBody`：body 没有源码名、没有 captures、不打印 header；`initializer` 承载其 `<init>` 去掉 `super(...)` 后的残余语句（由 `inits` 的 `demote_constant_body_ctor` 填入，`enum_body` 只挂声明），`super_`/`interfaces` 恒为空，`<init>` 在 `inits` 里被丢弃。
- `enum_constants` 非空就是**提升形态**：常量列表按 `ACC_ENUM` 字段顺序打印，`args` 来自 `<clinit>` 的构造调用（去掉 `String`/`int`），`body` 是那段 `{ ... }`。`EnumConstantDecl.field` 决定名字与顺序；`args` 的 `TypeVarId` 属 `types`（宿主的 `<clinit>` 表），不是常量体自己的表。
- 被认领的 body 不再进入 `local_class` 的候选集；body 方法里的局部/匿名类照常由 `local_class` 放进 body 声明的 `methods`/`initializer`。
- `enum_constants` 为空表示不是提升形态；简单 enum 与降级 enum 都保持这个形态。

### 5.6 IR-B v0.2 合成成员增量

`accessors` / `enum_switch`（`PassId::ALL` 第 3、4 个）只读两个单元级事实、不自己判定（ADR 0022 §3/§7）：

```rust
// model::unit_plan：根选择产出，pass 与 prepare 只消费
pub struct UnitPlan { /* class → 输出单元 / Deferred、holder、simple enum、方法签名表 */ }

// model::synthetic：pass 填充，prepare 消费
pub struct SyntheticPlan { /* accessor 处置、$access$NNN 名、kept $SwitchMap$ 字段、
                              kept 访问器构造器、形状缓存 */ }
```

- `accessors` 把同输出单元的 `access$NNN` 调用点改写成 `FieldGet`/`Invoke`/`Stmt::Assign`；跨单元或写结果被使用时把调用名改成 `$access$NNN` 并写回 `SyntheticPlan`；形状不命中或 owner 不可用 → 方法级 `AccessorUnresolved`。
- `enum_switch` 把 `ArrayLoad{ FieldGet{H, $SwitchMap$*, [I]}, Invoke{V.ordinal} }` 选中的 switch 整组换成 `EnumConst`、selector 换成 `V`；不可还原且 map 是本次写出的真实声明 → 保留 int switch + 字段（`EnumSwitchKept`），否则方法级 `EnumSwitchUnresolved`。
- `string_switch`（`PassId::ALL` 第 2 个，紧跟 `coalesce`、早于 `names`）只吃 IR-B：识别 `decl S = <selector>`、`decl M = -1`、别名链、第一层 `Local(S).hashCode()` switch 与第二层 switch；把第二层 selector 换回 `Local(S)`、`Int` key 换 `Str`、删 prelude 与第一层 switch；`default-only`、缺映射、非 Local selector 保持脱糖且零诊断。
- 两个 pass 都是**可能拒绝方法**的 pass：`passes::pipeline` 返回 `Err(DiagError)` 时停止后续 pass，驱动用 `stub_method`/`ctor_stub` 落占位（§7.2）。重建占位体的方法不再跑后续 pass。
- 外层 pass 不进入 `ExprKind::Lambda`/`MethodRef` 的嵌套 body；lambda 体是成品 IR-B，由驱动单独跑一遍 `PassId::ALL`。
- `prepare` 的合成过滤只读 `SyntheticPlan`：`Helper` 的方法改名 `$access$NNN` 并按形状重建方法体，`AccessorCtor` 保留合成构造器（末位 marker 参数印成 `Object`），其余合成成员丢弃；保留 body 引用本类未声明成员 → 方法级 `Unrepresentable`。

## 6. Ctx

`model` 定义 `Ctx`，`ir`/`passes`/`emit` 只通过它取类级元数据。v0.2 起 `Ctx` 是**类池视图**：`this` 走驱动持有的完整 classfile，其余类走池里的元数据；方法体只能经 `method_code` 取（ADR 0016 §5）。

```rust
pub(crate) trait Ctx {
    fn this_class(&self) -> &ClassRef;
    fn source_level(&self) -> u32;                                  // 固定 52
    fn class_ref(&self, internal_name: &str) -> ClassRef;
    fn super_class(&self, class: &ClassRef) -> Option<ClassRef>;
    fn interfaces(&self, class: &ClassRef) -> Vec<ClassRef>;
    fn class_flags(&self, class: &ClassRef) -> Option<AccessFlags>;
    fn field(&self, owner: &ClassRef, name: &str, desc: &TypeRef) -> Option<FieldInfo>;
    fn method(&self, owner: &ClassRef, name: &str, desc: &MethodDescriptor) -> Option<MethodInfo>;
    fn methods_named(&self, owner: &ClassRef, name: &str) -> Vec<MethodInfo>;
    fn ctor(&self, owner: &ClassRef, desc: &MethodDescriptor) -> Option<MethodInfo>;
    fn enclosing(&self, class: &ClassRef) -> Option<EnclosingInfo>;
    fn is_nested(&self, class: &ClassRef) -> bool;
    fn package_of(&self, class: &ClassRef) -> String;
    fn method_code(&self, owner: &ClassRef, name: &str, desc: &MethodDescriptor) -> CodeLookup;
}

pub(crate) enum CodeLookup {
    Found(Arc<CodeView>),       // 方法存在且有 Code
    NoCode,                     // 方法存在，但 abstract/native
    Unresolved(CodeUnresolved), // 类或方法不可用
}

pub(crate) enum CodeUnresolved {
    ClassAbsent,
    ClassFailed(Failure),
    MethodMissing,
    Budget(BudgetKind),
}

pub(crate) enum Failure { InvalidClassfile, TooLarge, Io }
pub(crate) enum BudgetKind { ExternalLoads, SiblingCodeFetches }
```

约定：

- 类级查询带 `class` 参数并返回 **owned 快照**（`Option<ClassRef>` / `Vec<ClassRef>` / `Option<FieldInfo>` / `Option<MethodInfo>` / `Option<EnclosingInfo>` / `String`）；`this_class`/`source_level`/`class_ref` 保留。不得从缓存里借出引用。
- 外部类信息未知时返回 `None` / 空；调用者必须显式处理，不得假定 classpath。
- `class_ref` 负责 intern；相同 internal name 返回相等的 `ClassRef`。
- `source_level` 固定 `52`；emit 不得输出 Java 9+ 语法。
- `Ctx` 只查 `owner` 本身，**不自动沿父类找成员**；继承遍历只经 `classpool::HierarchyWalker`，预算与防环因此只有一处。M3 起 walker 的查询也走 `Ctx`；只有当前路径上的命中算环，diamond 的 revisit 只跳过（ADR 0016 §6.1）。
- `methods_named` 是 v0.3 追加的**只读按名枚举**（ADR 0016 §5 修订，ADR 0023 §9.1）：返回 owned 快照、`code` 恒 `None`；只服务 `@Override` 的祖先方法存在性判定，不产生绑定，也不进入任何表达式/类型决策。它不给默认实现：`PoolView` 与两个测试 fake（`ClassFile`、`MapCtx`）都显式实现，缺能力不能静默返回空表。祖先不可用（`Absent`/`Failed`/`Unavailable`/截断）时返回空集，由查方按 `Unknown` 处理（不打 `@Override`）。
- `MethodInfo.code` 只为 `this` 填充；池返回的 `MethodInfo` 恒 `code: None`。需要兄弟类方法体必须走 `method_code`，并用 `CodeLookup` 区分「类缺失 / 字节不可用 / 无 Code / 方法不存在 / 预算耗尽」；不得用裸 `Option` 表达。
- 产品实现只有 `classpool::PoolView`（`this` + 池视图）；测试 fake 继续实现 `Ctx`（`#[cfg(test)]` 下 `ClassFile` 的 this-only 视图就是 fake）。
- lambda 的 SAM 名与签名来自 bootstrap 参数（`invokedName`、`samMethodType`、`instantiatedMethodType`），不需要 `Ctx` 查询；原 `sam` 方法已删除。
- 所有 pass/emit 接收 `&dyn Ctx`。
- `hierarchy::TypeHierarchy` 是类型面唯一的继承门面：按输出单元构建（共享祖先缓存 `BTreeSet` + `complete`），暴露 `is_subtype`（`Yes`/`No`/`Unknown`）、`common_supertype`、`printable`；`types::fine` 消费它，`passes`/`emit` 不直接使用。

## 7. 错误与预算

```rust
pub struct Budget {
    // 硬上限：超过即不进结构化，直接占位体
    pub max_blocks_per_method: usize,  // 4096
    pub max_struct_depth: usize,       // 256
    pub max_lambda_depth: usize,       // 8：`lambda` 阶段递归反编译深度，超限的调用点走拒绝档
    pub max_method_bytes: u32,         // 65535（JVM 上限，不是策略）

    // 软预算：按入口块数 n 计算，超限降级为 dispatcher
    pub visit_per_block: usize,        // 8
    pub visit_base: usize,             // 128
    pub work_per_block: usize,         // 128
    pub work_base: usize,              // 600_000

    // 有界复制
    pub max_copy_blocks: usize,        // 64
    pub max_split_rounds: u32,         // 5

    // 类型与糖
    pub max_type_rounds: u32,          // 8
    pub max_sugar_rounds: u32,         // 8
    pub max_inline_cost: u32,          // 8

    // 输出单元级池预算（ADR 0016 §7；按输出单元重置，纯计数）
    pub max_external_class_loads: usize,   // 2048：-cp 首次解析的类数
    pub max_sibling_code_fetches: usize,   // 256：经池取 code 的查询次数（缓存命中也计）
    pub max_external_class_bytes: usize,   // 16 MiB：单个 -cp entry 解压后字节数
    pub max_hierarchy_nodes: usize,        // 256：一次 HierarchyWalker 访问的节点数
    pub meta_cache_capacity: usize,        // 4096：Loaded 元数据 LRU 容量
    pub code_cache_capacity: usize,        // 8：CodeView LRU 容量
}

pub struct BudgetCursor {
    pub visits_left: usize,   // visit_base + visit_per_block * n
    pub work_left: usize,     // work_base + work_per_block * n
}

/// 每个输出单元新建一次、处理完即丢（ADR 0016 §4/§7）。
pub(crate) struct PoolCursor {
    external_loads_left: usize,       // max_external_class_loads
    sibling_code_fetches_left: usize, // max_sibling_code_fetches
    unavailable: BTreeMap<ClassRef, BudgetKind>, // 本单元内的临时负缓存
}

impl PoolCursor {
    pub(crate) fn new(budget: &Budget) -> Self;
    pub(crate) fn take_external_load(&mut self) -> bool;  // false = 预算耗尽
    pub(crate) fn refund_external_load(&mut self);        // Failed 不消耗 load 预算
    pub(crate) fn take_code_fetch(&mut self) -> bool;
    pub(crate) fn cached_unavailable(&self, class: &ClassRef) -> Option<BudgetKind>;
    pub(crate) fn mark_unavailable(&mut self, class: &ClassRef, kind: BudgetKind);
}

impl Budget {
    /// `n` 是 structure 入口的 `Cfg.blocks.len()`（含虚拟 entry/exit 与 handler 块）。
    pub fn cursor(&self, entry_blocks: usize) -> BudgetCursor;
}

pub struct DiagError {
    pub stage: Stage,
    pub code: DiagCode,
    pub block: Option<BlockId>,
    pub bci: Option<u32>,
    pub message: String,
}

pub enum Stage {
    Input, Classfile, Model, Lift, Nest, Structure, Lambda, Convert, Types, Pool, Pass, Prepare,
    Inits, Emit,
}

pub enum DiagCode {
    InvalidClassfile,
    UnsupportedBytecode,
    StructIrreducible,
    StructDepthExceeded,
    StructTargetInterior,
    StructJumpIntoLoop,
    TryOverlap,
    SyncUnpaired,
    CopyBudgetExceeded,
    CopyRejected,
    MethodTooLarge,
    StructVisitExceeded,
    StructWorkExceeded,
    StructDispatchUnsound,
    TypeSolveDiverged,
    DropFrame,
    CoalesceFailed,
    NestUnresolved,
    TypeWidened,
    SugarDiverged,
    Unrepresentable,
    CtorUnrepresentable,
    EmitFailed,
    // v0.3 静态初始化（spec §7.5；ADR 0029 §3）
    StaticInitDropped,
    // v0.2 输入单元与类池（spec §7.5）
    MisplacedClass,
    DuplicateClass,
    UnsupportedMultiRelease,
    UnsupportedEntry,
    UnsupportedVersion,
    EntryUnreadable,
    ExternalClassInvalid,
    ExternalClassTooLarge,
    PoolLoadExceeded,
    PoolCodeFetchExceeded,
    HierarchyTruncated,
    HierarchyCycle,
}

pub struct PassStats {
    pub changed: bool,
    pub rewritten: u32,
    pub skipped: u32,
    pub budget_hit: Option<DiagCode>,
}

pub struct PassReport {
    pub passes: Vec<(&'static str, PassStats)>,
}

pub struct StructureOutput {
    pub arena: RegionArena,
    pub stats: StructureStats,
}

pub struct StructureStats {
    pub blocks: u32,
    pub regions: u32,
    pub labels: u32,
    pub escape_edges: u32,
    pub copied_blocks: u32,
    pub dispatchers: u32,
    pub fallback_level: FallbackLevel,
    pub reasons: Vec<(DiagCode, u32)>,   // 按 code 字符串升序
}

pub enum FallbackLevel { None, Duplication, Dispatcher }
```

约定：

- 库层不 panic；`unwrap`/`expect` 只在测试与 vendor 补丁。
- `Budget` 由 `diag` 拥有，沿 stage/pass 传递；`budget_hit` 记录原因，不静默丢弃。
- 结构化失败必须产出合法 `Region`（回退）或返回 `DiagError`，不得 panic。
- `DiagCode` 是稳定字符串码，用于 stderr、统计、占位体与 golden；`DiagError.message` 不是契约，可随时改文案。

### 7.0 预算形态与落点

- **纯计数**：所有预算都是 `usize` 计数，产品代码不读时钟；`Instant` 只允许出现在诊断日志与测试 harness。同一 commit + 同一输入必须逐字节同输出，预算判定也不例外。
- **按方法**：`structure` 入口用 `Budget::cursor(n)` 造一次 `BudgetCursor`，`n = Cfg.blocks.len()`（含虚拟 entry/exit 与 handler 块）。`n` 在入口冻结；D 复制产生的块只消耗 `work_left`，不抬高天花板。不设类级或全局预算。
- **计量**：`visit` = 一次区域出栈并尝试识别；`work` = 一次块或边的检查；克隆按「被复制块数 + 重定向边数」计费。`max_copy_blocks` 数**去重后的被克隆块数**（同一个块在整次 `structure` 里最多克隆一次，克隆值不计费），`max_split_rounds` 数「一次 `structure` 尝试 + 一次 `split` 应用」的轮数。
- **四段降级链**：E 结构化逃逸（不计回退）→ D 有界复制 → S dispatcher → 占位体。E/D/S 都是退出码 0，只有占位体是 4。

| 阈值 | 触发点 | 落点 | 退出码 |
| --- | --- | --- | --- |
| `max_blocks_per_method` | lift 后、structure 前 | 不进结构化，直接占位体 | 4 |
| `max_struct_depth` | 区域递归中 | 该区域 → dispatcher；被降的是方法级区域且方法有 handler → 占位体 | 0 / 4 |
| `visits_left` 耗尽 | structure 中途 | 方法级 dispatcher（同 guard） | 0 / 4 |
| `work_left` 耗尽 | structure / split 计费 | 方法级 dispatcher（同 guard） | 0 / 4 |
| `max_copy_blocks` / `max_split_rounds` | `analysis::split` | 该区域 D→S | 0 |
| `max_type_rounds` / `max_sugar_rounds` / `max_inline_cost` | types / passes | 既有降级阶梯（`#8`） | 0 |

- **方法级 dispatcher 的 guard**：整方法 `while(true) { switch (state) }` 会抹掉原方法的所有异常范围，因此只在 `handlers.is_empty()` 时允许；有异常表就退占位体，码 `StructDispatchUnsound`。`Try` body 内的子区域 dispatcher 不受此限。
- monitor 不单独 guard：裸 `MonitorEnter`/`MonitorExit` 在 emit 层本就不支持，自然落到占位体。
- 常数、来源与取舍见 [`docs/adr/0005-method-budgets.md`](../../docs/adr/0005-method-budgets.md)。

### 7.1 诊断落点与行格式

诊断只有一个人类可读落点：**stderr**。dump 与 emit 产物都不带诊断文案——dump 是 golden 的输入，掺日志会让 golden 依赖文案；emit 是唯一语法输出点，不兼职日志。

方法彻底失败时，emit 输出**占位体**，只含稳定码：

```java
static int sumTo(int n) {
  throw new UnsupportedOperationException("kurisu: Unrepresentable");
}
```

占位体不含 `bci`、`block`、`message`：否则 bci 一挪，`.java` golden 就跟着漂。

stderr 每行一条：

```text
error[Unrepresentable] convert sumTo(I)I bci=44 block=b7: cannot express dup_x1 pair as value
warn[CopyBudgetExceeded] structure foo()V bci=12 block=b3: max_copy_blocks=64 exhausted, regressed to dispatcher
warn[CopyRejected] structure bar()V bci=31 block=b9: cloned target's value feeds a non-Phi stack slot, region regressed to dispatcher
```

格式：`<severity>[<DiagCode>] <stage> <name><desc> bci=<n> block=<b#>: <message>`，缺失的定位信息写 `bci=-`、`block=-`；方法用原始描述符（`sumTo(I)I`），与 `javap` 对照方便。

- `severity` 是导出量，不在码表里：导致该方法占位体或类级失败的写 `error`，降级但仍产出完整结构的写 `warn`。
- 不写时间戳、绝对路径、源码行列；输入只写文件 basename。
- 排序 `(方法声明顺序, bci 升序, DiagCode 字典序)`；同一 `(stage, code, bci, block)` 只打一次。
- 只有 `DiagCode` 与字段布局是契约；`message` 只供人读，不进任何 golden。

### 7.2 退出码

| 码 | 含义 | stdout |
| --- | --- | --- |
| 0 | 全部方法产出，**含结构化回退**（labeled `break`/`continue`、dispatcher） | 源码或 dump |
| 2 | 用法错误：未知 flag/值、`--dump` 重复、`--dump-after` 与 `cfg\|values\|region` 同用、未知 pass 名 | 空 |
| 3 | 输入错误：读不到文件、`InvalidClassfile` | 空 |
| 4 | 部分方法占位：`UnsupportedBytecode`、`Unrepresentable`、`NestUnresolved`、单方法 `EmitFailed` | 源码（含占位体）或 dump |
| 5 | 类级失败：类级 `EmitFailed`（含 `CtorUnrepresentable`）、panic 兜底 | 空 |

- **结构化回退是 0**：回退是既定策略，产物可编译且语义正确；回退形态只进 `PassReport`、stderr 的 `warn` 与基线计数，不进退出码。
- **4 与 5 的分界是「有没有输出」**：4 是方法级占位、仍产出源码（输入超出支持面但方法可局部放弃）；5 是类级失败、无输出（整类无法表达，含局部/匿名类输入、构造器头不可得）。
- `TypeSolveDiverged` 默认 `warn`（保留上界渲染，让 javac 判），只有真导致该方法 `EmitFailed` 才计 4。
- 退出码只增不改：已分配的码不得改含义。

码到严重度与退出码的归属：

| `DiagCode` | 默认严重度 | 退出码 |
| --- | --- | --- |
| `InvalidClassfile` | error | 3 |
| `UnsupportedBytecode` | error | 4 |
| `Unrepresentable` | error | 4 |
| `EmitFailed` | error | 4（单方法）/ 5（类级） |
| `StructIrreducible` | warn | 0 |
| `StructDepthExceeded` | warn | 0 |
| `StructTargetInterior` | warn | 0 |
| `StructJumpIntoLoop` | warn | 0 |
| `CopyBudgetExceeded` | warn | 0 |
| `CopyRejected` | warn | 0 |
| `MethodTooLarge` | error | 4 |
| `StructVisitExceeded` | warn | 0 |
| `StructWorkExceeded` | warn | 0 |
| `StructDispatchUnsound` | error | 4 |
| `TypeSolveDiverged` | warn | 0，只有连带 `EmitFailed` 才 4 |
| `DropFrame` | warn | 0 |
| `CoalesceFailed` | warn | 0 |
| `TypeWidened` | warn | 0 |
| `SugarDiverged` | warn | 0 |
| `StaticInitDropped` | warn（degraded） | 0，计 degraded，不计类级失败 |
| `NestUnresolved` | error | 4 |
| `CtorUnrepresentable` | error | 5 |
| `MisplacedClass` | warn | 0 |
| `DuplicateClass` | error | 0（保留项已写出） |
| `UnsupportedMultiRelease` | warn | 0 |
| `UnsupportedEntry` | warn | 0 |
| `UnsupportedVersion` | error | 6（批次；单类沿用 `InvalidClassfile` + 3） |
| `EntryUnreadable` | error | 6 |
| `ExternalClassInvalid` | warn | 0 |
| `ExternalClassTooLarge` | warn | 0 |
| `PoolLoadExceeded` | warn | 0 |
| `PoolCodeFetchExceeded` | warn | 0 |
| `HierarchyTruncated` | warn | 0 |
| `HierarchyCycle` | warn | 0 |

新增码必须同时进本节枚举与本表，否则算契约缺口。

### 7.3 v0.2 输入与池的落点

- `Stage::Input` 承载单元级与条目级诊断（输入识别、枚举、跳过、`-cp` 校验）；`Stage::Pool` 承载池诊断。`Stage` 顺序为 `Input, Classfile, Model, Lift, Nest, Structure, Lambda, Convert, Types, Pool, Pass, Prepare, Inits, Emit`，与严重度/退出码无关，只影响 dump 与调试显示。`Prepare` 承载 `prepare` 的类级决策（v0.3 起：静态初始化丢弃）。
- 池诊断按 `(code, name)` 去重排序后并入该输出单元的诊断；元数据探测本身不产生诊断（ADR 0016 §9）。
- 预算字段的作用域是**输出单元**：`PoolCursor` 每个输出单元新建一次；`Unavailable` 只在该单元内负缓存，`Absent`/`Failed` 是 run 级负缓存且不淘汰。
- 批次退出码（0/4/6/7、`7 > 6 > 4 > 0`）与 summary 行由批次层聚合，不改 `Output::exit_code()` 对单类的语义；M0 的过渡实现只做 0/4/5。

- `StructureStats` 是每方法统计；语料聚合由 T2 报告负责，回退率的分母是“有 `Code` 的方法”。
- `fallback_level` 取该方法用到的最高级别；`escape_edges` 不计入回退率。
- `reasons` 按 `DiagCode` 的稳定字符串升序，重复原因累加。
- `Dispatch` 的 IR-B 降级用现有 `Stmt`（`While(true)` + `Switch` + `Assign` + `Continue`），不新增 `Stmt` 变体。

## 8. dump 与 golden

`diag::dump_cfg` / `dump_values` / `dump_region` / `dump_body` 输出确定性文本。不 derive serde；`Debug` 仅供开发调试。格式只保证**构建内确定性**（同 commit、同输入、两次运行逐字节相同），不承诺跨版本兼容，也不加版本行。

### 8.1 通用规则

- 纯 ASCII：字符串与标识符里的非 ASCII 一律 `\uXXXX` 转义。
- 缩进 2 空格一级；行尾无空白；`LF`；输出以单个换行结束。
- 不输出时间戳、绝对路径、内存地址、哈希。
- 头行：`<kind> <name> (<params>) -> <ret> access=<flags>  <kind-specific counts>`。`access` 按 JVM 标志位序（`public private protected static final synchronized bridge varargs native abstract strict synthetic`），无标志写 `access=-`。
- 字段之间两个空格分隔，不做列对齐。
- **结构性缺失不打印；值是集合的属性一律打印，空集写 `[]`。**

身份词法：

| 对象 | 写法 | 例 |
| --- | --- | --- |
| Block | `b<n>` | `b12` |
| Region | `r<n>` | `r4` |
| Label | `lbl<n>` | `lbl1` |
| Value（仅 cfg/values） | `v<n>` | `v7` |
| TypeVar（仅未解时露出） | `?t<n>` | `?t3` |
| Local | `x<slot>.<version>` | `x1.0` |
| 常量 | Java 字面量 | `0`、`"abc"` |

`L<n>` 不用于 block：会与 label 混淆。

类型：已解一律写 emit 的 Java 源形态（`int`、`int[]`、`java.lang.String`、`java.util.Map.Entry`），内部名 `java/util/Map$Entry` 不出现；未解写 `?t<n>`，并在头行之后跟一个 `types` 区块，只列正文出现的未解 TypeVar，按 id 升序：

```text
  types
    t3 ?  lower=?  upper=java.lang.Object
```

已解类型不进 `types` 区块：正文已写清楚，重复即两处会漂移的事实。

常量：

| 常量 | 写法 |
| --- | --- |
| int | 十进制，无后缀 |
| long | 十进制 + `L` |
| float | 最短可往返十进制 + 强制小数点 + `f`：`1.0f`、`0.5f` |
| double | 最短可往返十进制 + 强制小数点：`1.0`、`0.5` |
| float/double 特殊值 | `NaNf`/`Infinityf`/`-Infinityf`、`NaN`/`Infinity`/`-Infinity`（emit 的 `Float.NaN` 是另一个渲染器的事） |
| char | `'a'`、`'\n'`、`'\u0000'` |
| String | 双引号；`\"` `\\` `\n` `\r` `\t` `\b` `\f`；其余非 ASCII 与不可打印字节写 `\uXXXX`（CESU-8 代理对写两个 `\uXXXX`）；不截断 |
| null | `null` |
| class literal | `java.lang.String.class` |
| MethodHandle / MethodType | `methodhandle(invokeStatic java/lang/Object.toString:()Ljava/lang/String;)`、`methodtype(()->void)` |

浮点用自写的最短可往返十进制，不依赖 `Debug`，避免跨平台与 Rust 版本漂移。

排序（所有 dump 共用）：blocks/values/regions/types 按 id；vars 按 `(slot, version)`；边按 `(from, kind, to)`；switch cases 按 key 顺序（int 组升序，`EnumConst`/`Str` 组按原 key/源码顺序）；labels 按分配顺序。

### 8.2 cfg

```text
cfg sumTo (int) -> int access=static  blocks=6 entry=b0 exit=b5
  handlers
    pc=8..14 -> catch java.lang.Exception at b4
    pc=0..14 -> catch_all at b4
  b0 entry  preds=[] succs=[b1] stack_in=[]
    goto b1
  b1 pc=0..8  preds=[b0,b3] succs=[b2,b5] stack_in=[]
    branch v4  if_true=b2 if_false=b5
  b5 exit  preds=[b1,b3] succs=[] stack_in=[]
```

- 每块两行：块头 + 终结符（缩进 4 空格）。虚拟块写 `entry`/`exit` 代替 `pc=..`。
- `preds`/`succs`/`stack_in` 总是打印，空写 `[]`。
- `handlers` 是独立表；`pc=` 是半开区间 `[start_pc, end_pc)`，与异常表一致；`catch_all` 与带类型的 catch 分开写。
- **不含字节码指令**：`ir` 看不到 `CodeView`，`Block.instrs` 只是指令下标区间；要看指令用 `javap -c`。为它新增 `diag ──► model` 依赖边不值得（§9 要求 ADR）。
- 终结符渲染：`goto b<n>`、`branch v<n>  if_true=b<a> if_false=b<b>`、`switch v<n>  cases=[0->b2, 1->b4] default=b5`、`return`、`return v<n>`、`throw v<n>`。

### 8.3 values

```text
values sumTo (int) -> int access=static  count=14
  v0  const 0  ty=int  uses=1  bci=0  blk=b1
  v7  invoke virtual java.io.PrintStream.println(int) -> void  ty=void  uses=0  bci=20  blk=b2  args=[v1,v2]  eff=calls
  v9  phi  ty=?t3  uses=2  bci=8  blk=b3  args=[b2->v5,b3->v7]
```

- 一行一个 value，按 id 升序；列序固定为 `v<id>  op  ty=<type>  uses=<n>  bci=<n>  blk=b<k>  args=[..]  eff=<mask>`。`blk=` 是 `Value.def_block`，§3.5 的唯一归属依据：克隆块与被克隆块同 `bci`，只有它能把两者分开。
- `eff=` 只在非 `PURE` 时出现，位按 `may_throw, reads, writes, calls, sync` 顺序用 `|` 连接。
- `args` 在该 `ValueOp` 形状上没有参数时省略（`Const`/`LocalGet`/`New`）——这是 8.1「结构性缺失不打印」，不是空集。
- `ValueOp` 渲染：`const <literal>`、`local x1.0`、`localput x1.0`、`outer-this <level>`、`fieldget <static|virtual> <owner>.<name> : <type>`、`fieldput <static|virtual> <owner>.<name> : <type>`、`arrayload`、`arraystore`、`newarray <array-type>`（给了几维由 `args=` 的长度表达）、`invoke <static|virtual|special|interface> <owner>.<name>(<params>) -> <ret>`、`new <class>`、`cast <type>`、`binop <op>`、`unop <op>`、`cmp <cmp-long|cmp-float-l|cmp-float-g|cmp-double-l|cmp-double-g>`、`instanceof <type>`、`length`、`monitor-enter`、`monitor-exit`、`lambda params=[x0.0,x1.0]`、`methodref <type|ctor|bound|super> <owner>.<name>(<params>) -> <ret>`、`phi`。
- `invoke dynamic` 的调用点文本是 `invoke dynamic <bootstrap>`，bootstrap 按下面的形态渲染：

```text
bootstrap invokestatic java/lang/invoke/LambdaMetafactory.metafactory:(...) args=[methodtype(()->void), methodhandle(invokespecial Shapes.lambda$lambda$0:()V), methodtype(()->void)]
```

  `BootstrapArg` 依次渲染为 `methodtype(<desc>)`、`methodhandle(<kind> <owner>.<name><desc>)`、`class <owner>`、`int <n>`、`"<string>"`、`other`；`kind` 用 `invokestatic`/`invokevirtual`/`invokespecial`/`invokeinterface`/`newinvokespecial`。

### 8.4 region

```text
region sumTo (int) -> int access=static  regions=8 labels=1
  r0 seq
    r1 block b0
    r2 loop kind=for header=b1 follow=b5
      r3 seq
        r4 block b2
        r5 if branch=b3 follow=b4
          then r6 block b2
    r7 return v12
```

- 结构行 `r<id> <kind> [attrs]`，子行缩进一级。
- `If` 子行加 `then`/`else` 前缀（`else` 缺失时不打印）；`Loop` 的 body 直接缩进，不加前缀；`Try` 用 `body`/`catch <type>:`/`finally:` 前缀；`Switch` 写 `r<n> switch header=b<a> follow=b<b|->`，子行用 `case <keys>:`/`default:` 前缀，共享同一 body 的 keys 逗号连接且 body 只打印一次；`Labeled` 写 `r<n> labeled label=lbl<m>` 后接缩进的 body。
- `break`/`continue` 的 label、`return`/`throw` 的 value 内联在同一行。

### 8.5 body

```text
body sumTo (int) -> int access=static
  seq
    decl x1.0 : int
      const 0  bci=0
    for
      init
        decl x2.0 : int
          const 0  bci=1
      cond
        binop lt  ty=int  bci=4
          local x2.0
          local x0.0
      step
        assign x2.0
          binop add  ty=int  bci=16
            local x2.0
            const 1
      body
        assign x1.0
          binop add  ty=int  bci=12
            local x1.0
            local x2.0
    return
      local x1.0  bci=18
```

- IR-B 不携带 `RegionId`，所以 body dump **没有 `r#`**：只有 `x<slot>.<ver>`、`lbl<n>`、类型与 `bci`。
- `case <keys>` 的 key 文案：int 组打十进制整数（与 v0.1 逐字节相同），`EnumConst` 组打常量简单名（`RED`），`Str` 组打带引号转义的字面量（与 `Constant::String` 同形）；一个 switch 只用一种 key。
- `Stmt` 渲染：`seq`；`block label=lbl<m>`；`decl x<n>.<v> : <type>`（初始化表达式直接缩进）；`switch` 的 `case <keys>:` 与 `default:` 行按 case 组顺序，`is_default` 组先打印 `default:` 再打印它的 `case <keys>:`；`assign <target>`（复合赋值加 `op=<op>`，右值直接缩进），`<target>` 三种形态：`x<n>.<v>`（局部变量）、`field <static|virtual> <owner>.<name> : <type>`（非 static 时 target 表达式作为紧跟的子节点、在右值之前）、`array`（子节点按固定位置依次是 array、index、value，不加上下文前缀行）；`expr`；`ctor-call super`/`ctor-call this`（实参按顺序缩进）；`monitor-enter`/`monitor-exit`；`if`（`cond`/`then`/`else` 前缀）；`while`（`cond`/`body`）；`do-while`（`body`/`cond`）；`for`（`init`/`cond`/`step`/`body`）；`foreach x<n>.<v> : <type>`（`iterable`/`body` 前缀）；`switch`（`selector` 与 `case <keys>:`/`default:`）；`try`（`resource x<n>.<v> : <type>` 逐条、`body`/`catch <type> (x<n>):`/`finally:`，resource 行的确切文案归 #17）；`labeled lbl<m>`；`break [lbl<m>]`；`continue [lbl<m>]`；`return`/`return <expr>`；`throw <expr>`；`assert`（`cond` 前缀 + 可选 `detail` 前缀，源码词法 `assert c;` / `assert c : d;`）；`synchronized`（`lock`/`body`）；`empty`。
- 表达式节点行 `<kind> [<attrs>]  ty=<type>  bci=<n>`；`invoke` 的 receiver 与实参都作为子节点按顺序缩进；`bci=` 只挂在表达式节点，合成节点写 `bci=0`，`Stmt` 行不带该字段。
- `outer-this <level>  ty=<type>  bci=<n>` 是 `ExprKind::OuterThis` 的表达式节点行。
- `lambda` 行写 `lambda params=[x0.0,x1.0]  ty=<type>  bci=<n>`；空形参写 `params=[]`。第 2 档（`anon` 为 `Some`）在 `params=[...]` 之后加 ` fallback=anonymous`，第 1 档不变。随后每个捕获值一条 `capture` 前缀行 + 捕获表达式子节点（捕获表达式属**外层** body），最后 `body` 前缀行下缩进成品 IR-B 的语句树。外层 pass 不进入该子树。
- `methodref` 行写 `methodref <type|ctor|bound|super> <owner>.<name>(<params>) -> <ret>`；`bound`/`super` 的 receiver 作为唯一子节点缩进。

### 8.6 CLI

- `--dump=cfg|values|region|body`：写 stdout 并**替代**源码输出；只接受一次，重复指定是用法错误；不提供输出文件参数。
- `--dump-after=<pass>`：只与 `--dump=body` 合法；值域是 §8.7 的 pass 名集合；与 `cfg|values|region` 同用、或名字未知，都是用法错误（退出码 2，stderr 列出合法值）。
- `--struct-limit=<n>`：**test-only**，把 `max_struct_depth` 覆盖成 `n`（绝对深度，`n=0` 让任何要建区域的块立刻超限）。不进 `--help`，只写在本文与测试文档里；`n` 不是十进制非负整数是用法错误。其余预算只能由库 API 设。
- 不提供 `--dump-stmt`、`--stats`、`--bless`。

### 8.7 pass 名

- `passes` 模块持有唯一一张注册表 `PassId::ALL`（v0.3 为 15 个：`coalesce`、`string_switch`、`accessors`、`enum_switch`、`try_resources`、`finally`、`synchronized`、`names`、`new_object`、`short_circuit`、`ternary`、`string_concat`、`loop_form`、`array_init`、`compound_assign`）；`--help`、`--dump-after` 校验与 `PassReport` 都读它，不另写第二份。
- 变量相关的固定顺序：`coalesce` → `string_switch` → `accessors`/`enum_switch` → … → `names` → 其余糖 passes；`string_switch` 必须早于 `names`（要吃掉 `decl M = -1` 与别名链）且紧跟 `coalesce`。`names` 是唯一写 `VarTable.name` 的 pass，跑完每个 `LocalId` 必有名（[`docs/adr/0006-local-naming.md`](../../docs/adr/0006-local-naming.md)）。
- pass 名与 Rust 标识符逐字相同（`snake_case`），不做 kebab 转换。
- **半公开**：文档与 `--help` 列出当前集合，但不承诺稳定；改名不需要别名或兼容层，改名 PR 须写明哪个 pass 改了名，因为 golden 变更必须能追溯到 pass。
- `--dump-after` 的合法值集合随 `PassId::ALL`；v0.3 在 `coalesce` 之后多一个 `string_switch`。
- `assert` 还原是类级步骤，不是 pass：不进 `PassId::ALL`，`--dump-after` 的合法值集合不因它变化；它的可见面是 `--dump=body`。

### 8.8 golden

- dump 的 switch 词法只按实测输出锁定：int 组打十进制（`case 7:`），`EnumConst` 组打常量简单名（`case RED:`），`Str` 组打引号转义字面量（`case "…":`），逗号分隔、不限定；`source_text()` 是唯一来源。
- dump 的 `Stmt::Assert` 词法：行 `assert`，随后 `cond` 前缀与可选 `detail` 前缀子节点；与 `--dump=body` 同形，`--dump-after` 仍打脱糖 guard。
- 单元级 dump 只经库入口（`decompile_unit` + `Options.dump`），CLI 不暴露；逐类产物挂在 `CandidateReport.dump`（`Artifact::Dump`），批次照常写盘；`tests/golden/units/<Unit>/body/` 由它生成（ADR 0024 §4）。
- T1 硬门只比两份产物，都逐字节：`--dump=body` 的 stdout → `tests/golden/<Class>/<index>_<method>.ir`（`<index>` 是 classfile 方法表索引，重载不冲突）；emit 的源码 → `tests/golden/<Class>/<Root>.java`（每个输出单元一份，`<Root>` 是输出根类简单名）。
- `cfg` / `values` 只用于开发调试与单测里的局部断言（某几行存在、顺序正确），不做全量快照，不进 `tests/golden/`。
- `region` 快照不在本契约内：`docs/adr/0001-ir-shape.md` 允许 `Region` 独立 golden，是否要、放哪里，由 [控制流结构化选型与可编译回退边界](https://github.com/sodekim/kurisu/issues/7) 决定。
- `--dump-after=<pass>` 只做调试，不进 golden。
- golden 变更必须人工评审；CI 不提供 `--bless`；格式不版本化（见本章开头）。

## 9. 变更规则

- 先改本文件，再改代码；不兼容的形状变更新增 ADR。
- 输出层（`Unit`、`prepare`、`emit`、名字解析、渲染表）以 [`src/emit/CONTRACT.md`](../emit/CONTRACT.md) 为准；IR-B 的类级根是 `Unit`，方法体仍是 `Body`。
- 新增 `Stmt`/`Expr`/`ValueOp` 变体必须同时更新 emit、passes 与 dump。
- dump 行格式或诊断行格式的变更，先改 §7/§8，再改代码与 golden；改了格式必须在 PR 里说明是格式变更还是语义变更。
- 新增 `DiagCode` 必须同时更新 §7 的枚举与 §7.2 的退出码归属。
- 模块依赖图变更需要 ADR。
- 本次 `Region` 形状变更（新增 `Dispatch`、删除 `LoopKind::For`）记录在 [`docs/adr/0003-control-flow-structuring.md`](../../docs/adr/0003-control-flow-structuring.md)。
- 本次 IR-A 补洞（`NewArray`/`FieldPut`/`ArrayStore`/`MonitorEnter`/`MonitorExit`、`InstanceOf` 收 `TypeRef`、`ClassRef` 含数组二进制名、`EffectMask::SYNC`、`convert` 补 `&Cfg` 入参与 §3.5 落位规则）记录在 [`docs/adr/0007-ir-a-write-array-monitor-nodes.md`](../../docs/adr/0007-ir-a-write-array-monitor-nodes.md)。
- `ValueOp::LocalPut` 与 `VarInfo.synthetic` 是 v0.1 施工时补上的局部写形状：没有 `LocalPut` 时，栈 SSA 的 `LocalGet` 版本变化无法落成语句。它是契约缺口填充（不是重开既有决策）：`convert` 负责落成 `VarDecl`/`Assign`，`names` 用 `synthetic` 区分 `t<k>` 与 `v<n>`。
- `Value.def_block`、§3.5 的归属规则与 `analysis::split` 的复制语义记录在 [`docs/adr/0010-bounded-copy-value-ownership.md`](../../docs/adr/0010-bounded-copy-value-ownership.md)；它取代 ADR 0003 与 ADR 0007 里关于「克隆值 / 不新增值」的两句旧描述。
- `ValueOp::Lambda` / `MethodRef`、`ExprKind::Lambda` / `MethodRef`、`TypeRef::Intersection`、`Budget::max_lambda_depth` 与 `Ctx::sam` 的删除记录在 [`docs/adr/0008-lambda-invokedynamic.md`](../../docs/adr/0008-lambda-invokedynamic.md)。
- `ValueOp::Cmp`、`lift::cmp_predicate` 的 NaN 折叠表、`cmp` 符号逃逸的方法级拒绝与 `short_circuit::negate` 的按类型否定记录在 [`docs/adr/0028-cmp-sign-folded-into-branch.md`](../../docs/adr/0028-cmp-sign-folded-into-branch.md)。
- `ValueOp::OuterThis` / `ExprKind::OuterThis`、`nest` 阶段与 `DiagCode::NestUnresolved` 记录在 [`docs/adr/0011-nested-class-synthetic-members.md`](../../docs/adr/0011-nested-class-synthetic-members.md)。
- `CtorHead`/`CtorTarget`/`Stmt::CtorCall`、`FieldDecl.init`、`inits` 阶段与 `DiagCode::CtorUnrepresentable` 记录在 [`docs/adr/0012-constructor-initialization.md`](../../docs/adr/0012-constructor-initialization.md)。
- `Stmt::ForEach` 是 [#28](https://github.com/sodekim/kurisu/issues/28) 的加法形状：`structure` 只产 `LoopKind::While`，`loop_form` 从规范数组/`Iterator` 形状提升，emit 与 body dump 同步渲染；`Region` 仍不出现 `LoopKind::For`。
- `ForEach`/`ArrayInit`/`Caught`/`LocalPut` 与 Try 不变量松弛的单一落点见 [`docs/adr/0013-v0.1-implementation-erratum.md`](../../docs/adr/0013-v0.1-implementation-erratum.md)。
- `Ctx` 方法只增不改；新增方法要给默认实现或同步更新所有实现。

### 9.1 #30 施工补充（异常、finally、TWR）

以下是 [#30](https://github.com/sodekim/kurisu/issues/30) 落地的加法形状与实现约定，均不改既有字段：

- **`ValueOp::Caught`**（IR-A 加法）。`lift` 把异常表 handler 入口作为普通块纳入 CFG，入口栈是 `[Caught]`（`ty` 为 catch 类型，catch_all 为 `java/lang/Throwable`，多类型时退 `Throwable`）。javac 的 handler 以 `astore` 开头，所以它恰好被一条 `LocalPut` 消费；`convert` 把这条 `LocalPut` 当作 `catch` 参数声明（见下），不落语句，值本身没有表达式形态。
- **handler 入口的局部状态**：只取「所有覆盖块（不含其它 handler 入口）命名同一版本」的槽位，其余为未定义。handler 由任意抛出点进入，跨路径合并会造出只在某条路径存在、且 Java 作用域已经结束的局部（例如嵌套 handler 的 catch 参数）。`StackMapTable` 帧只用于补类型。
- **`Region::Try` 的来源**：处理器组（共享 handler 的异常表条目，自覆盖条目先丢弃）。组内 `Any` 条目可以有多段（`finally`/`synchronized` 在循环里的多段），typed 条目按 kind 合并后各 kind 的 covered 必须相同（multi-catch）；`Any` 与 typed 不混挂。组间关系按正常可达块集合判真包含/相等/不相交，其余 `TryOverlap`。`structure` 在 `min_start_pc` 处建 `Region::Try`，`body` 由普通 outside-in 递归产出、不裁剪；`follow` 取 covered 出口的局部 ipdom（单出口穿过「只被 covered 块到达」的收尾块与终止尾块）。同一入口的多个组按 covered 从小到大嵌套（内层先建，外层 body = 内层 `Try` + 从它的 follow 起的外层尾部）。`finally_` 在 `structure` 里恒为 `None`，折叠归 IR-B。
- **`Region::Try` 的 handler 边界只在其组的最早 start_pc 处出现一次**。同一 handler 保护多段代码时（TWR 的 suppression handler 在正常路径与异常路径各有一份），后续段不另开 `Try`——这正是 ADR 0009「structure 不识别收尾块、只建边界」的后果；TWR 的判据因此按「抑制段存在」而非「每份拷贝都带抑制」判，见 `try_resources`。
- **`Stmt::Try` 的降级**：`Region::Try` 的每个 `CatchClause` 对应一个 `Catch`；handler 入口块的 `LocalPut`（`astore`）就是 `Catch.param` 的声明，不落语句；`Region::Try.finally_` 为 `None` 时 `Stmt::Try.finally_` 也为 `None`。catch 类型 `CatchKinds::Any` 打印为 `Throwable`。
- **`finally` pass**：仅当 Try 恰有一个 catch_all 子句（且在最后）、子句体为 `F; throw t`（`t` 不在 `F` 读）、`F` 正常完成、try body 的每个 `Return`/`Break`/`Continue` 前有 `F` 的结构同构拷贝（`Throw` 豁免：异常路径由 catch-all 跑 `F`）、正常落出前的那份拷贝也在、且 `F` 在预算内时折叠；否则保留脱糖形态并记 `PassStats.skipped`。同构比较忽略 `bci`/`TypeVarId`，合成临时变量按出现顺序配对，源码变量必须同一 `LocalId`（`coalesce` 已跑过）。
- **`try_resources` pass**：认 A（javac 7/8：`primary` 局部 + 抑制段）与 B（JDK 9+ `--release 8`：无 `primary`，抑制挂在入站异常）两形态，四项判据齐才合成 `Stmt::Try.resources`；缺一项整体保留脱糖形态并记 `PassStats.skipped`。A 形态若两条编译器生成的 catch 子句无法折成 `try (...)`，合成一条 catch-all（`primary = t` + 收尾体 + `throw t`）——两个 `Throwable` 子句不是合法 Java。`$closeResource` 不识别。
- **`convert` 的两处作用域修正**（`Region` 语句落位带来的后果）：① `Try` 内声明、`Try` 外读取的局部提升为 `Try` 前的裸声明，内部声明改成赋值；② 从未被读取的槽位写入（含只为它存在的 phi）不再落语句，避免把 catch 参数这类作用域已结束的局部带出子句。
- **dump 文案**：`region` 的 Try 行是 `try entry=b<n>`，子行 ` body` / ` catch [<kinds>]:` / ` finally:`；`body` 的 Try 是 `try`，资源行 ` resource x<n>.<v> : <type>`，子句行 ` catch [<kinds>] (x<n>.<v>):`。两处文案与 §8.4/§8.5 的原句一致到语义粒度，逐字节以 `tests/golden/` 为准。
