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
lambda ─────► ir + model + diag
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
- `lambda`：识别 lambda 调用点、递归反编译 impl 方法，把 `InvokeKind::Dynamic` 改写成 `ValueOp::Lambda` / `ValueOp::MethodRef`；递归经 `MethodDecompiler` 回调注入，不反向依赖单方法驱动（见 [`docs/adr/0005-lambda-invokedynamic.md`](../../docs/adr/0005-lambda-invokedynamic.md)）。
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
                 └─ lambda::lower ──► Cfg（原地改写 indy 调用点）
                      └─ convert::convert ──► Body
                           └─ passes::pipeline ──► Body（原地）
                                └─ emit::emit ──► String
```

- `model::ClassFile` 与 IR 全 `'static`；不携带输入字节或 `cafebabe` 生命周期。
- `LiftOutput` 之后原始 `CodeView` 可以丢弃；IR 只保留 `bci` 与已解析的类型/常量。
- `StructureOutput.arena` 只引用 `BlockId`/`ValueId`；`stats` 是本次结构的回退统计；`convert` 后可以丢弃 `Cfg`/`ValueArena`/`RegionArena`，`Body` 自包含。
- `lambda::lower` 递归反编译 impl 方法时，经 `MethodDecompiler` 回调重跑整条 `lift → structure → lambda → convert → passes`，拿到的 `Body` 是成品；深度由 `Budget::max_lambda_depth` 兜底。
- `passes` 不重建 `Body`，原地重写；每个 pass 返回 `PassStats`。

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
    Lambda(Arc<LambdaBody>),
    MethodRef(Arc<MethodRefInfo>),
    Phi(Vec<(BlockId, ValueId)>),
}

pub enum InvokeKind {
    Static,
    Virtual,
    Special,
    Interface,
    Dynamic { bootstrap: BootstrapRef },
}

pub struct LambdaBody {
    pub params: Vec<LocalId>,   // lambda 形参，属 body.vars
    pub body: Body,             // 成品 IR-B，已跑完自身的 passes
}

pub struct MethodRefInfo {
    pub form: MethodRefForm,
    pub owner: ClassRef,
    pub name: Arc<str>,         // 构造器引用写 "<init>"
    pub desc: MethodDescriptor,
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
| `Lambda` | 捕获值，按 indy 描述符顺序；实例 impl 的 `args[0]` 是接收者 |
| `MethodRef` | `Bound`/`Super` 时恰为 `[receiver]`；`Type`/`Ctor` 为 `[]` |
| `Phi` | `[]`（参数在 `ValueOp::Phi` 内） |

`Lambda` / `MethodRef` 只由 `lambda` 阶段产出，`lift` 只记录 `InvokeKind::Dynamic`。捕获值与接收者放进 `args` 而非 `LambdaBody`，是为了让 def-use 的 `uses` 计数看得到它们，避免被 §3.4 的死值规则删除。

> 已知缺口：`NewArray`、`FieldPut` / `ArrayStore`、monitor 指令没有对应的 `ValueOp`，而 `convert` 只读 `Region` + `ValueArena`。这些节点与 convert 规则由 [IR-A 写操作、数组创建与 monitor 节点补洞](https://github.com/sodekim/kurisu/issues/20) 补齐；输出层只依赖 IR-B 的 `ExprKind::NewArray`。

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
    pub name: Option<Arc<str>>,     // LVT/LVTT，命名 pass 可覆盖
    pub ty: TypeVarId,
    pub decl_bci: Option<u32>,
    pub range: Option<(u32, u32)>,  // LVT 作用域
    pub is_param: bool,
    pub is_this: bool,
}
```

`TypeRef::Unknown` 合法；`lower`/`upper` 为 `Unknown` 表示尚未收紧。`LocalId.version` 在同一槽位内按定义顺序递增；`this` 与参数是 `version == 0`。

`TypeVar.signature` 只在声明位置（方法返回/参数、字段、局部变量）携带泛型签名，供 `emit` 打印；它**不参与** `lower`/`upper` 的比较与 LUB。`SignatureRef` 由 `model` 拥有（原始字符串或其解析结果），`ir` 不解析签名。`model::TypeRef` 的 `Parameterized { raw, args }` 变体只表示可打印的泛型实参，**不得**出现在 `lower`/`upper`/`resolved` 里——求解格一律用擦除类型。同一待遇的还有 `Intersection(Vec<TypeRef>)`：只用于 lambda 的交集 cast（`(Runnable & Serializable)`），只打印、不进格。

`VarInfo.range` 是 LVT 证据，不新增字段：`coalesce` pass 用它把同一区间的多个 `LocalId` 版本合并成一个可赋值变量，命名 pass 在其后运行；`range.is_some()` 即「源码变量」，永不内联。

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
11. `ValueOp::Lambda.body` 是成品 IR-B（它自己的那一趟 `passes` 已经跑完）；外层 `passes` 只读不改，遇到 `Lambda` 透传不递归。`LambdaBody.params` 属 `body.vars`，与外层 `VarTable` 无关。
12. `ValueOp::MethodRef` 的 `args` 在 `Bound`/`Super` 时恰为 `[receiver]`，`Type`/`Ctor` 为 `[]`；`name` 为构造器引用时写 `"<init>"`。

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
    NewArray { elem: TypeRef, dims: Vec<Expr> },
    Cast { value: Box<Expr>, to: TypeRef },
    BinOp { op: BinOpKind, lhs: Box<Expr>, rhs: Box<Expr> },
    UnOp { op: UnOpKind, value: Box<Expr> },
    InstanceOf { value: Box<Expr>, ty: TypeRef },
    Length(Box<Expr>),
    Lambda { params: Vec<LocalId>, body: Box<Body> },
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

`NewArray.elem` 是数组类型（`TypeRef::Array(base, rank)`），`dims.len() <= rank`；渲染为 `new base[d0]...[dk-1]` 再补 `rank - k` 个 `[]`。`InstanceOf.ty` 收 `TypeRef`，因为 `instanceof` 的操作数可以是数组类型。

`Constant` 是 `model` 的常量视图，v0.1 至少覆盖 `Int(i32)`、`Long(i64)`、`Float(f32)`、`Double(f64)`、`String(Arc<str>)`、`Char(char)`、`Boolean(bool)`、`Null`、`Class(TypeRef)`、`MethodType(MethodDescriptor)`、`MethodHandle(MethodHandleRef)`。后两种只作为 bootstrap 实参被消费；它们出现在源码位置（`LDC`）时输出侧无法表达 → 方法级 `Unrepresentable`（见 [`docs/adr/0005-lambda-invokedynamic.md`](../../docs/adr/0005-lambda-invokedynamic.md)）。

`Unit` 是 IR-B 的类级根（`package` + `ClassDecl` 树 + `static_init` + 嵌套类），形状与组装规则见 [`src/emit/CONTRACT.md`](../emit/CONTRACT.md) §2–§3；`Body` 仍是方法体。`emit` 只吃 `Unit` + `Ctx`。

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
11. `ExprKind::Lambda.body` 是成品 IR-B：外层 pass 不进入、不改写；它的 `TypeTable`/`VarTable` 与外层独立。
12. `ExprKind::MethodRef` 的 `receiver` 仅在 `Bound`/`Super` 时存在，且必须是可命名的接收者表达式。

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
    fn package_of(&self, class: &ClassRef) -> &str;
    fn class_ref(&self, internal_name: &str) -> ClassRef;
}
```

约定：

- 外部类信息未知时返回 `None`；调用者必须显式处理，不得假定 classpath。
- `class_ref` 负责 intern；相同 internal name 返回相等的 `ClassRef`。
- `source_level` 固定 `52`；emit 不得输出 Java 9+ 语法。
- lambda 的 SAM 名与签名来自 bootstrap 参数（`invokedName`、`samMethodType`、`instantiatedMethodType`），不需要 `Ctx` 查询；原 `sam` 方法已删除。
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
    pub max_lambda_depth: usize,   // 8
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
    DropFrame,
    CoalesceFailed,
    TypeWidened,
    SugarDiverged,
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
- `DiagCode` 是稳定字符串码，用于 stderr、统计、占位体与 golden；`DiagError.message` 不是契约，可随时改文案。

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
warn[CopyBudgetExceeded] structure foo()V bci=12 block=b3: max_copy_blocks=64 exhausted, regressed to labeled-goto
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
| 4 | 部分方法占位：`UnsupportedBytecode`、`Unrepresentable`、单方法 `EmitFailed` | 源码（含占位体）或 dump |
| 5 | 内部错误：类级 `EmitFailed`、panic 兜底 | 空 |

- **结构化回退是 0**：回退是既定策略，产物可编译且语义正确；回退形态只进 `PassReport`、stderr 的 `warn` 与基线计数，不进退出码。
- **4 与 5 的分界是「谁错」**：输入超出支持面是 4（可预期，有占位体）；kurisu 自己 emit 出非法 Java 或 panic 是 5（bug）。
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
| `TypeSolveDiverged` | warn | 0，只有连带 `EmitFailed` 才 4 |
| `DropFrame` | warn | 0 |
| `CoalesceFailed` | warn | 0 |
| `TypeWidened` | warn | 0 |
| `SugarDiverged` | warn | 0 |

新增码必须同时进本节枚举与本表，否则算契约缺口。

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

排序（所有 dump 共用）：blocks/values/regions/types 按 id；vars 按 `(slot, version)`；边按 `(from, kind, to)`；switch cases 按 key 升序；labels 按分配顺序。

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
  v0  const 0  ty=int  uses=1  bci=0
  v7  invoke virtual java.io.PrintStream.println(int) -> void  ty=void  uses=0  bci=20  args=[v1,v2]  eff=calls
  v9  phi  ty=?t3  uses=2  bci=8  args=[b2->v5,b3->v7]
```

- 一行一个 value，按 id 升序；列序固定为 `v<id>  op  ty=<type>  uses=<n>  bci=<n>  args=[..]  eff=<mask>`。
- `eff=` 只在非 `PURE` 时出现，位按 `may_throw, reads, writes, calls` 顺序用 `|` 连接。
- `args` 在该 `ValueOp` 形状上没有参数时省略（`Const`/`LocalGet`/`New`）——这是 8.1「结构性缺失不打印」，不是空集。
- `ValueOp` 渲染：`const <literal>`、`local x1.0`、`fieldget <static|virtual> <owner>.<name> : <type>`、`arrayload`、`invoke <static|virtual|special|interface> <owner>.<name>(<params>) -> <ret>`、`new <class>`、`cast <type>`、`binop <op>`、`unop <op>`、`instanceof <class>`、`length`、`phi`、`lambda params=[x0.0,x1.0]`、`methodref <type|ctor|bound|super> <owner>.<name>(<params>) -> <ret>`。
- `invoke dynamic` 的调用点文本是 `invoke dynamic <bootstrap>`，bootstrap 按下面的形态渲染：

```text
bootstrap invokestatic java/lang/invoke/LambdaMetafactory.metafactory:(...) args=[methodtype(()->void), methodhandle(invokespecial Shapes.lambda$lambda$0:()V), methodtype(()->void)]
```

  `BootstrapArg` 依次渲染为 `methodtype(<desc>)`、`methodhandle(<kind> <owner>.<name><desc>)`、`class <owner>`、`int <n>`、`"<string>"`；`kind` 用 `invokestatic`/`invokevirtual`/`invokespecial`/`invokeinterface`/`newinvokespecial`。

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
- `If` 子行加 `then`/`else` 前缀（`else` 缺失时不打印）；`Loop` 的 body 直接缩进，不加前缀；`Try` 用 `body`/`catch <type>:`/`finally:` 前缀；`Switch` 用 `case <key>:`/`default:` 前缀；`Labeled` 写 `r<n> labeled label=lbl<m>` 后接缩进的 body。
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
- `Stmt` 渲染：`seq`；`block label=lbl<m>`；`decl x<n>.<v> : <type>`（初始化表达式直接缩进）；`assign <target>`（复合赋值加 `op=<op>`，右值直接缩进）；`expr`；`monitor-enter`/`monitor-exit`；`if`（`cond`/`then`/`else` 前缀）；`while`（`cond`/`body`）；`do-while`（`body`/`cond`）；`for`（`init`/`cond`/`step`/`body`）；`switch`（`selector` 与 `case <keys>:`/`default:`）；`try`（`body`/`catch <type> (x<n>):`/`finally:`）；`labeled lbl<m>`；`break [lbl<m>]`；`continue [lbl<m>]`；`return`/`return <expr>`；`throw <expr>`；`synchronized`（`lock`/`body`）；`empty`。
- 表达式节点行 `<kind> [<attrs>]  ty=<type>  bci=<n>`；`invoke` 的 receiver 与实参都作为子节点按顺序缩进；`bci=` 只挂在表达式节点，合成节点写 `bci=0`，`Stmt` 行不带该字段。
- `lambda` 行写 `lambda params=[x0.0,x1.0]`，其 body 直接缩进（它是成品 IR-B，缩进规则与 `body` 头行之下相同）；空形参写 `params=[]`。
- `methodref` 行写 `methodref <type|ctor|bound|super> <owner>.<name>(<params>) -> <ret>`；`bound`/`super` 的 receiver 作为唯一子节点缩进。

### 8.6 CLI

- `--dump=cfg|values|region|body`：写 stdout 并**替代**源码输出；只接受一次，重复指定是用法错误；不提供输出文件参数。
- `--dump-after=<pass>`：只与 `--dump=body` 合法；值域是 §8.7 的 pass 名集合；与 `cfg|values|region` 同用、或名字未知，都是用法错误（退出码 2，stderr 列出合法值）。
- 不提供 `--dump-stmt`、`--stats`、`--bless`。

### 8.7 pass 名

- `passes` 模块持有唯一一张注册表 `PASSES: &[&str]`；`--help`、`--dump-after` 校验与 `PassReport` 都读它，不另写第二份。
- pass 名与 Rust 标识符逐字相同（`snake_case`），不做 kebab 转换。
- **半公开**：文档与 `--help` 列出当前集合，但不承诺稳定；改名不需要别名或兼容层，改名 PR 须写明哪个 pass 改了名，因为 golden 变更必须能追溯到 pass。

### 8.8 golden

- T1 硬门只比两份产物，都逐字节：`--dump=body` 的 stdout → `tests/golden/<class>/<method>.ir`；emit 的源码 → `tests/golden/<class>/<method>.java`。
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
- `ValueOp::Lambda` / `MethodRef`、`ExprKind::Lambda` / `MethodRef`、`TypeRef::Intersection`、`Budget::max_lambda_depth` 与 `Ctx::sam` 的删除记录在 [`docs/adr/0005-lambda-invokedynamic.md`](../../docs/adr/0005-lambda-invokedynamic.md)。
- `Ctx` 方法只增不改；新增方法要给默认实现或同步更新所有实现。
