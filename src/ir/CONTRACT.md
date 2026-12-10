# IR 契约

本文件是 kurisu 反编译管线的施工入口。它定义 **IR-A**、**Region**、**IR-B** 的形状、不变量、生命周期、`Ctx` 接口、错误与预算。任何形状变更先改本文件，再改代码；架构级取舍记录在 [`docs/adr/0001-ir-shape.md`](../../docs/adr/0001-ir-shape.md)。

术语见 [`GLOSSARY.md`](../../GLOSSARY.md)。

## 1. 模块与依赖

单 crate `kurisu`（lib + bin）。模块与依赖方向：

```text
classfile ──► model ──► ir
lift ───────► model + ir + diag
analysis ───► ir
structure ──► ir + analysis + diag
convert ────► ir + diag
types ──────► ir + model + diag
passes ─────► ir + analysis + types + model + diag
emit ───────► ir + model
diag ───────► ir
main ───────► 全部
```

- `classfile`：`cafebabe` 适配、vendor 补丁、`model::CodeView` 构造。不暴露 `cafebabe` 类型给上层。
- `model`：描述符、签名、常量、成员/属性视图、`Ctx` trait、`ClassRef`/`TypeRef`/`MethodDescriptor` 等词汇。拥有字符串（`Arc<str>`），不借用输入字节。
- `ir`：本文件定义的全部 IR 数据、`TypeTable`、`VarTable`。不依赖 `cafebabe`/`classfile`。
- `lift`：`CodeView` → `Cfg` + `ValueArena` + `TypeTable`；栈模拟、局部变量 SSA、Phi 插入。
- `analysis`：支配/后支配、自然循环/SCC、def-use；纯函数，无全局状态。
- `structure`：`Cfg` → `RegionArena`；只做图论，不碰表达式。
- `convert`：`RegionArena` + `ValueArena` → `Body`；唯一的 A→B 转换点。
- `types`：描述符/Signature → `TypeRef`、上下界求解、cast 插入；读写 `TypeTable`。
- `passes`：IR-B → IR-B；固定顺序，每个 pass 一个文件。
- `emit`：`Body` + `&dyn Ctx` → Java 源码；唯一的语法输出点。
- `diag`：`Budget`、`DiagError`、确定性 dump、原因码。

`ir` 的构造器收在 `lift`/`structure`/`convert` 内（`pub(crate)`），外部只读。未来拆 `kurisu-core` 时依赖图不变。

## 2. 生命周期

```text
bytes
  └─ classfile::parse ──► model::ClassFile        （拥有全部字符串）
       └─ lift::lift ───► LiftOutput { cfg, values, types }
            └─ structure::structure ──► StructureOutput { arena, stats }
                 └─ convert::convert ──► Body
                      └─ passes::pipeline ──► Body（原地）
                           └─ emit::emit ──► String
```

- `model::ClassFile` 与 IR 全 `'static`；不携带输入字节或 `cafebabe` 生命周期。
- `LiftOutput` 之后原始 `CodeView` 可以丢弃；IR 只保留 `bci` 与已解析的类型/常量。
- `StructureOutput.arena` 只引用 `BlockId`/`ValueId`；`stats` 是本次结构的回退统计；`convert` 后可以丢弃 `Cfg`/`ValueArena`/`RegionArena`，`Body` 自包含。
- `passes` 不重建 `Body`，原地重写；每个 pass 返回 `PassStats`。

## 3. IR-A

### 3.1 Cfg / Block / Term

```rust
use std::ops::Range;
use smallvec::SmallVec;
use crate::model::{CatchKind, ClassRef, Constant, MethodDescriptor, TypeRef};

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

pub struct Value {
    pub op: ValueOp,
    pub args: SmallVec<[ValueId; 4]>,
    pub ty: TypeVarId,
    pub bci: u32,
    pub effects: EffectMask,
}

pub enum ValueOp {
    Const(Constant),
    LocalGet(LocalId),
    FieldGet { owner: ClassRef, name: Arc<str>, desc: TypeRef, is_static: bool },
    ArrayLoad,
    Invoke { kind: InvokeKind, owner: ClassRef, name: Arc<str>, desc: MethodDescriptor },
    New(ClassRef),
    Cast(TypeRef),
    BinOp(BinOpKind),
    UnOp(UnOpKind),
    InstanceOf(ClassRef),
    Length,
    Phi(Vec<(BlockId, ValueId)>),
}

pub enum InvokeKind {
    Static,
    Virtual,
    Special,
    Interface,
    Dynamic { bootstrap: BootstrapRef },
}

pub struct EffectMask(u8);
impl EffectMask {
    pub const PURE: Self;      // 可删除、可重排
    pub const MAY_THROW: Self; // 可能抛异常
    pub const READS: Self;     // 读字段/数组
    pub const WRITES: Self;    // 写字段/数组
    pub const CALLS: Self;     // 调用
}
```

`args` 的顺序按 `ValueOp` 固定：

| `ValueOp` | `args` |
| --- | --- |
| `Const` / `LocalGet` / `New` | `[]` |
| `FieldGet` | `[target]`（非 static）；static 为 `[]` |
| `ArrayLoad` | `[array, index]` |
| `Invoke` | `[receiver?, arg0, arg1, ...]`（static 无 receiver） |
| `Cast` | `[value]` |
| `BinOp` | `[lhs, rhs]` |
| `UnOp` | `[value]` |
| `InstanceOf` | `[value]` |
| `Length` | `[array]` |
| `Phi` | `[]`（参数在 `ValueOp::Phi` 内） |

### 3.3 类型与局部变量

```rust
pub struct TypeTable { /* vars: Vec<TypeVar> */ }

pub struct TypeVarId(pub(crate) u32);

pub struct TypeVar {
    pub lower: TypeRef,
    pub upper: TypeRef,
    pub resolved: Option<TypeRef>,
}

pub struct LocalId {
    pub slot: u16,
    pub version: u16,
}

pub struct VarTable { /* vars: Vec<VarInfo> */ }

pub struct VarInfo {
    pub local: LocalId,
    pub name: Option<Arc<str>>,     // LVT/LVTT，命名 pass 可覆盖
    pub ty: TypeVarId,
    pub decl_bci: Option<u32>,
    pub range: Option<(u32, u32)>,  // LVT 作用域
    pub is_param: bool,
    pub is_this: bool,
}
```

`TypeRef::Unknown` 合法；`lower`/`upper` 为 `Unknown` 表示尚未收紧。`LocalId.version` 在同一槽位内按定义顺序递增；`this` 与参数是 `version == 0`。

### 3.4 IR-A 不变量

1. `blocks[i].id == BlockId(i)`，按 `start_pc` 升序；`entry`/`exit` 是虚拟块，`entry` 无前驱，`exit` 无后继。
2. `term` 是边的唯一事实来源；`succ`/`pred` 由 `Cfg::new` 派生，只读。
3. `Branch` 的两个目标、`Switch` 的 `cases`/`default` 都是有效块；`Switch.cases` 的 key 唯一且升序。
4. `Return`/`Throw` 的 `succ` 为空；`analysis::postdom` 在分析视图里把无后继块连到 `exit`。
5. `handlers` 的范围对齐块边界（`start_pc`/`end_pc` 都是块首），`handler` 是块入口，`end_pc <= code_len`。
6. `stack_in.len()` 等于块入口栈深；`ValueOp::Phi` 的参数是 `(pred, value)`，`pred` 必须是前驱块。
7. `uses.len() == values.len()`；`uses` 由 def-use 重算，不手工维护。`uses == 0 && PURE` 可删；`uses == 0 && !PURE` 必须转成 `Stmt::Expr`。
8. 每个 `Value.ty` 在 `TypeTable` 内；`TypeRef::Unknown` 合法。
9. `Invoke` 的 `args[0]` 是 receiver（非 static）；`FieldGet` 非 static 时 `args[0]` 是 target。
10. `bci` 是产生该值的字节码绝对偏移；`Phi` 取汇合块入口 pc。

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
        catches: Vec<(CatchKind, RegionId)>,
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
```

`Region` 只持 `BlockId`/`ValueId`/`LabelId`，不持表达式。条件与 selector 在 `convert` 时从 `branch`/`header` 的 `Term` + `ValueArena` 取。

### 4.2 Region 不变量

1. `regions` 是森林/树，无环；每个 `RegionId` 只被父节点引用一次。
2. `Seq` 不直接嵌 `Seq`、不嵌空；单元素 `Seq` 折叠。
3. 每个 Region 引用的块集合等于其作用域；子 Region 的块集合互不相交（`Try` 的 body/catches/finally 各占独立块）。
4. `If.branch` 的 `Term::Branch` 指向 then/else 入口；`then_` 是“不是 `follow` 的那一侧”，`else_` 只在另一侧非空时存在；`follow` 是区域内以区域出口封顶的立即后支配点，两侧都以 `Return`/`Throw` 终止时为 `None`。条件极性由 `convert` 决定，`Region` 不存极性。
5. `Loop.header` 是回边目标且支配所有 latch；`While` 的 `header` 是条件分支且恰好一个后继在循环外；`DoWhile` 没有顶部条件分支且循环体内恰好一个 latch 分支回 `header`，多于一个 latch 时降为 `Infinite`；`Infinite` 的出口只能是 `Break`/`Return`/`Throw`。`follow` 在出口唯一时给出，否则 `None`。
6. `Switch` 只在所有 case/default 目标都能在 `follow` 闭合时生成；`cases` 按 key 升序存，`convert` 按目标 `start_pc` 排序输出；多个 key 指向同一目标时重复 key；`default` 目标等于 `follow` 时为 `None`；case 目标等于 `follow` 时用 `Break` 叶子表示空 case；fallthrough 由 case body 的终结符（`Goto(下一个 case 入口)`）推导，不另存字段。
7. `Break`/`Continue` 的 label 必须指向外层 `Labeled`/`Loop`；`Continue` 只能指向循环；最内层目标用无 label 形式。
8. `Labeled` 只在被 `Break`/`Continue` 引用时生成；label 在源与目标的 LCA 分配，按 Region 树前序首次引用稳定编号。
9. `Return`/`Throw` 只作为 Region 叶子出现；`Seq` 的最后一个元素可以是它们。
10. `Try` 在区域入口与异常范围同 `start_pc` 时优先于同起点的 `Loop`/`If`；异常边不参与支配/后支配/`follow`/`can_close`；body 的块集合限制在 `[start_pc, end_pc)`，正常出口是 `end_pc` 块；范围只允许嵌套或不相交，部分重叠与 `finally_` 匹配归 `#9`。
11. `Dispatch.entry` 必须是 `blocks` 中某个 `Region::Block` 的块；每个 `blocks` 元素都是 `Region::Block`；`Dispatch` 不嵌套；状态编号按 `blocks` 顺序分配，状态转移由这些块的 `Term` 读取，`Dispatch` 的状态图可以有环但 Region 树无环。
12. `Region` 不出现 `LoopKind::For`；`for`/for-each 由 IR-B 的 pass 从 `Stmt::While` 提升。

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
    Switch {
        selector: Expr,
        cases: Vec<SwitchCase>,
        default: Option<Box<Stmt>>,
    },
    Try {
        body: Box<Stmt>,
        catches: Vec<Catch>,
        finally_: Option<Box<Stmt>>,
    },
    Labeled { label: LabelId, body: Box<Stmt> },
    Break(Option<LabelId>),
    Continue(Option<LabelId>),
    Return(Option<Expr>),
    Throw(Expr),
    Synchronized { lock: Expr, body: Box<Stmt> },
    Empty,
}

pub struct SwitchCase {
    pub keys: Vec<i32>,          // 共享同一 body 的 case 合并
    pub body: Vec<Stmt>,
    pub falls_through: bool,     // false 时 emit 补 break
}

pub struct Catch {
    pub catch: CatchKind,
    pub param: LocalId,
    pub body: Box<Stmt>,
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
    Cast { value: Box<Expr>, to: TypeRef },
    BinOp { op: BinOpKind, lhs: Box<Expr>, rhs: Box<Expr> },
    UnOp { op: UnOpKind, value: Box<Expr> },
    InstanceOf { value: Box<Expr>, ty: ClassRef },
    Length(Box<Expr>),
    Ternary { cond: Box<Expr>, then_: Box<Expr>, else_: Box<Expr> },
}
```

`Expr` 是嵌套树，不是 arena。`convert` 负责从 `ValueArena` 内联或物化临时变量；物化后的临时变量是 `ExprKind::Local(LocalId)`，由 `VarDecl`/`Assign` 定义。

### 5.3 BlockResult

```rust
pub struct BlockResult {
    pub block: BlockId,
    pub stmts: Vec<Stmt>,
    pub term: Term,
}
```

`BlockResult` 只由 `convert` 产出，供 `structure` 包裹成 `Block`/`Seq`；不进入 `Body`。

### 5.4 IR-B 不变量

1. `Body.root` 是 `Stmt::Seq`。
2. `Return`/`Throw` 只在 `Stmt` 层；`ExprKind` 没有 return/throw。
3. `Stmt::Expr` 只放合法 Java 语句表达式：方法调用、`new`、自增/自减。裸字段读、裸 cast、`Outer.this` 必须先物化为临时变量。
4. 每个 `LocalId` 在 `VarTable` 中恰好一条；`name` 在方法作用域内唯一（命名 pass 后）。
5. `Stmt::Assign` 的 `target` 与 `value` 类型兼容，由 types pass 保证；`op: Some` 表示复合赋值。
6. `Stmt::Switch` 的 keys 唯一；case 顺序按源码/字节码顺序；`falls_through == false` 时 emit 补 `break`。
7. `Stmt::Try` 的 catches 按异常表顺序；`finally_` 只在折叠成功后存在。
8. `Stmt::Synchronized` 只能由 pass 从 `MonitorEnter`/`MonitorExit` + catch-all 合成；emit 输出 `synchronized`，不输出裸 monitor。
9. `Expr.bci` 是源值/指令偏移；合成节点取最小子节点 bci，未知为 `0`。
10. `Stmt::Block.label` 与 `Stmt::Labeled` 不嵌套同 label；`Labeled` 是通用形式。

## 6. Ctx

`model` 定义 `Ctx`，`ir`/`passes`/`emit` 只通过它取类级元数据。

```rust
pub trait Ctx {
    fn this_class(&self) -> &ClassRef;
    fn source_level(&self) -> u32;                  // 固定 52
    fn super_class(&self) -> Option<&ClassRef>;
    fn interfaces(&self) -> &[ClassRef];
    fn class_flags(&self, class: &ClassRef) -> Option<AccessFlags>;
    fn field(&self, owner: &ClassRef, name: &str, desc: &TypeRef) -> Option<FieldInfo>;
    fn method(&self, owner: &ClassRef, name: &str, desc: &MethodDescriptor) -> Option<MethodInfo>;
    fn ctor(&self, owner: &ClassRef, desc: &MethodDescriptor) -> Option<MethodInfo>;
    fn enclosing(&self, class: &ClassRef) -> Option<EnclosingInfo>;
    fn is_nested(&self, class: &ClassRef) -> bool;
    fn sam(&self, iface: &ClassRef) -> Option<SamInfo>;
    fn package_of(&self, class: &ClassRef) -> &str;
    fn class_ref(&self, internal_name: &str) -> ClassRef;
}
```

约定：

- 外部类信息未知时返回 `None`；调用者必须显式处理，不得假定 classpath。
- `class_ref` 负责 intern；相同 internal name 返回相等的 `ClassRef`。
- `source_level` 固定 `52`；emit 不得输出 Java 9+ 语法。
- `sam` 在 v0.1 返回 `None`，留给 `#10`（lambda 与 invokedynamic）。
- 所有 pass/emit 接收 `&dyn Ctx`，测试用 fake 实现。

## 7. 错误与预算

```rust
pub struct Budget {
    pub max_struct_depth: usize,   // 256
    pub max_copy_blocks: usize,    // 64
    pub max_split_rounds: u32,     // 5
    pub max_type_rounds: u32,      // 8
    pub max_sugar_rounds: u32,     // 8
    pub max_inline_cost: u32,      // 8
    pub max_method_bytes: u32,     // 65535
}

pub struct DiagError {
    pub stage: Stage,
    pub code: DiagCode,
    pub block: Option<BlockId>,
    pub bci: Option<u32>,
    pub message: String,
}

pub enum Stage { Classfile, Model, Lift, Structure, Convert, Pass, Emit }

pub enum DiagCode {
    InvalidClassfile,
    UnsupportedBytecode,
    StructIrreducible,
    StructDepthExceeded,
    StructTargetInterior,
    StructJumpIntoLoop,
    CopyBudgetExceeded,
    TypeSolveDiverged,
    Unrepresentable,
    EmitFailed,
}

pub struct PassStats {
    pub changed: bool,
    pub rewritten: u32,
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
- `DiagCode` 是稳定字符串码，用于统计与 golden。
- `StructureStats` 是每方法统计；语料聚合由 T2 报告负责，回退率的分母是“有 `Code` 的方法”。
- `fallback_level` 取该方法用到的最高级别；`escape_edges` 不计入回退率。
- `reasons` 按 `DiagCode` 的稳定字符串升序，重复原因累加。
- `Dispatch` 的 IR-B 降级用现有 `Stmt`（`While(true)` + `Switch` + `Assign` + `Continue`），不新增 `Stmt` 变体。

## 8. dump 与 golden

- `diag::dump_cfg` / `dump_values` / `dump_region` / `dump_body` 输出确定性文本。
- 排序：blocks/values/regions/types 按 id；vars 按 `(slot, version)`；边按 `(from, kind, to)`；switch cases 按 key 升序；labels 按分配顺序。
- 不输出时间戳与绝对路径。
- CLI：`--dump=cfg|values|region|body`，`--dump-after=<pass>`。
- golden：`tests/golden/<class>/<method>.ir` 与 `.java`，`assert_eq!` 文本比对。
- 不 derive serde；`Debug` 仅供开发调试。

## 9. 变更规则

- 先改本文件，再改代码；不兼容的形状变更新增 ADR。
- 新增 `Stmt`/`Expr`/`ValueOp` 变体必须同时更新 emit、passes 与 dump。
- 模块依赖图变更需要 ADR。
- 本次 `Region` 形状变更（新增 `Dispatch`、删除 `LoopKind::For`）记录在 [`docs/adr/0002-control-flow-structuring.md`](../../docs/adr/0002-control-flow-structuring.md)。
- `Ctx` 方法只增不改；新增方法要给默认实现或同步更新所有实现。
