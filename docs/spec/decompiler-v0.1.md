# kurisu v0.1 反编译器规格

状态：定稿（wayfinder 票 [#13](https://github.com/sodekim/kurisu/issues/13) 的产出）。
适用：v0.1 的 M0–M5 实现与验收。

> v0.2 的规格见 [`kurisu-v0.2.md`](./kurisu-v0.2.md)。本文件描述的单类行为在 v0.2 保持不变，兼容边界（含唯一例外）见 v0.2 规格附录 D。
规范源：本文件补 ADR 与 `CONTRACT.md` 没有定的施工面（公开 API、CLI、依赖、里程碑、schema）；IR 形状、算法取舍与预算数字以 ADR 和两份契约为准，本文件不复制它们的推理与常数。

> 这份文件是**施工入口**，不是成品实现。终态是“照图能施工”，实现本身另起 effort。

## 1. 目的、范围与完成定义

### 1.1 目的地

把**一个** Java 8 `.class`（major 52）反编译成**一个** `.java` 文件，满足：

1. **可重编译**：`javac 8` 接受输出（硬门）。
2. **语义等价**：fixture 上“原始 class 运行结果 = 重编译后运行结果”；语料上不承诺全量语义门，只做差分诊断。
3. **可读**：能还原的糖按 [ADR 0002](../adr/0002-type-expression-boundary.md) §6 还原；还原不了的保留显式等价形态，不输出只“看起来像”的代码。
4. **确定性**：同一输入、同一 commit 两次运行逐字节相同。
5. **零 JVM 运行时依赖**：产品不启动 JVM；JDK 只出现在测试 harness。
6. **失败显式**：方法失败输出占位体 + 原因码；类失败无输出 + 退出码 5；不静默输出错代码。

### 1.2 输入与输出

- 输入：恰好一个 classfile 路径；只接受 `major_version == 52`。其它版本是输入错误（退出码 3），不做兼容读取。
- 输出：一个 `.java` 文件（`-o`）或 stdout；或四种 dump 之一（`--dump`）。
- 编码：UTF-8 无 BOM；LF；文件末尾恰好一个 LF；4 空格缩进；K&R。
- 不做 stdin、多文件、目录、jar、classpath 解析。

### 1.3 本规格的完成定义

- 21 条已关闭决策（见 §14）每条有唯一落点：ADR、模块、验收项。
- 契约勘误（§4.3）随本规格落地。
- 每个里程碑有可执行的验收命令与退出码断言。
- 风险（§11）与“先不做”（§12）没有空白项。

## 2. 术语与证据优先级

术语以 [`GLOSSARY.md`](../../GLOSSARY.md) 为唯一词汇表。施工时最容易混的六组区分：

| 区分 | 含义 | 施工含义 |
| --- | --- | --- |
| **IR-A / IR-B** | 机器相关 CFG + Value DAG + 栈 SSA / Java 形状语句树 | `structure` 只读 IR-A；`convert` 是唯一 A→B 点；`passes` 只跑 IR-B→IR-B |
| **源码变量 / 合成变量** | 有 LVT 区间 / 由物化产生 | 源码变量永不内联；`coalesce` 只合并源码变量；合成变量名 `t<k>` |
| **结构化逃逸 / 有界复制 / dispatcher** | E / D / S 三层回退 | E 不计回退；D、S 计入 `FallbackLevel`；三者都是退出码 0 |
| **占位体 / 脱糖形态** | 方法级拒绝 / 合法但更弱的 Java 形态 | 占位体退出码 4；脱糖不改变退出码，只记 pass 统计 |
| **处理器组 / 异常表项** | 共享同一 handler 的条目集合 / 单条三元组 | 识别单元是处理器组；`structure` 只做图论，折叠在 IR-B |
| **TypeVar / TypeRef** | 带上下界与可选解的类型变量 / 可打印类型 | `resolved` 永远是擦除类型；`Parameterized`/`Intersection` 只打印、不进格 |

**证据优先级**（[ADR 0002](../adr/0002-type-expression-boundary.md) §15）：

1. 描述符（成员引用、`LDC`、`checkcast`、`new`、`anewarray`、indy 描述符）——声明类型与使用点目标类型。
2. LVT 描述符——槽位声明类型、名字、区间。
3. `StackMapTable` 帧——软约束，只补 `Unknown`，不收窄/放宽声明；帧里的 `int` 不入格。
4. 上下界格——中间值的最低可编译类型。
5. `Signature`——旁路，只供声明打印，不参与 LUB。

`TypeRef::Unknown` 永不出现在输出里：引用落 `Object`，原始落 `int`，并记诊断。

## 3. 架构、依赖与公开 API

### 3.1 单 crate 与元数据

单 crate `kurisu`（lib + bin），`publish = false`，`version = "0.1.0"`，`edition = "2021"`，`rust-version = "1.100"`。

```toml
[package]
name = "kurisu"
version = "0.1.0"
edition = "2021"
rust-version = "1.100"
publish = false

[dependencies]
cafebabe = "=0.9.0"      # 经 vendor 补丁
smallvec = "1.16.6"
cesu8 = "1.1.0"
bitflags = "2.13.2"

[dev-dependencies]
serde = { version = "1.0.230", features = ["derive"] }
sha2 = "0.11.3"          # T2 manifest/tree checksums only
toml = "1.2.3"

[workspace]
members = ["vendor/cafebabe"]
default-members = [".", "vendor/cafebabe"]

[patch.crates-io]
cafebabe = { path = "vendor/cafebabe" }
```

- **cafebabe 0.9.0 + vendor 补丁**：`vendor/cafebabe` 保留 0BSD 许可与 `UPSTREAM.md`；两个补丁：
  1. backport `af72a820`：`NameAndType` descriptor 先确认是有效字符串，避免 `utf8()` panic；
  2. `tableswitch`/`lookupswitch` 的 `Vec::with_capacity` 前把数量与 `code.len()/4`、`code.len()/8` 对照，超出返回 `ParseError`。
  不整体 fork，不改公开 API；上游发布 0.9.1 后重新评估切回 crates.io。
- **smallvec**：IR 的 `SmallVec` 形状（`Block.succ/pred`、`Value.args`）。
- **cesu8**：`Constant::String` 的 `StringBytes` 解码；解码失败回退 `Unrepresentable`，不 `unwrap`。
- **bitflags**：`model::AccessFlags` 与 `EffectMask`。允许 cafebabe 自带 `bitflags 1.3.2` 与直接依赖 `2.13.2` 共存；不为了省一次编译改版本。
- **不引入 `anyhow`、`clap`、`rayon`、`serde_json`**：库返回 `DiagError`；CLI 手写参数解析；v0.1 单线程；dev 只加 `serde`/`toml` 读 manifest/baseline，另加 `sha2` 校验 T2 的 manifest 归档与 class 树（§9.4、附录 D）。
- **`[workspace]`** 只包含根 crate 与 `vendor/cafebabe`，让 `cargo test --workspace` 同时覆盖 vendor 补丁测试；不改变“单 crate”的公开面。
- `[profile.release]` 保持默认 `panic = "unwind"`；不设 `abort`。panic 在 CLI 边界 `catch_unwind` 兜底（§7.5）。

### 3.2 工具链

`.mise.toml`：

```toml
[tools]
rust = "1.100.0"
java = "temurin-8.0.504+1"
```

- JDK 8 是硬门；JDK 25 软轴用 `mise exec java@temurin-25.0.5+8.0.LTS -- <cmd>` 显式调用，不改默认 `java` 工具位。
- 所有 `javac` 调用带 `-encoding UTF-8`；Windows 默认 GBK 不算环境差异。
- CI 缺 JDK 8 必须失败，不 skip。

### 3.3 模块树与依赖方向

```text
src/
  lib.rs
  main.rs                 # CLI
  drive.rs                # 单方法递归 + 类级流水线 + Report 聚合
  classfile.rs            # cafebabe 适配、vendor 边界、CodeView
  model/
    mod.rs                # ClassFile、成员/属性视图
    descriptor.rs         # FieldDescriptor / MethodDescriptor
    signature.rs          # JVMS 4.7.9.1 解析与打印模型
    constant.rs           # Constant、BootstrapArg、MethodHandleRef
    ctx.rs                # Ctx trait
    nest_plan.rs          # NestPlan（InnerClasses / EnclosingMethod 唯一读点）
  ir/
    mod.rs
    cfg.rs                # Cfg/Block/Term/ExceptionRange
    value.rs              # ValueArena/Value/ValueOp/EffectMask/LambdaBody/MethodRefInfo
    region.rs             # Region/RegionArena/LabelAllocator
    body.rs               # Body/Stmt/Expr/LValue
    unit.rs               # Unit/ClassDecl/FieldDecl/MethodDecl
    table.rs              # TypeTable/TypeVar/VarTable/VarInfo
  lift.rs
  nest.rs
  analysis.rs             # idom/ipdom/自然循环/SCC/def-use/split
  structure.rs
  lambda.rs
  convert.rs
  types.rs
  passes/
    mod.rs                # PassId + 注册表 + pipeline
    coalesce.rs
    try_resources.rs
    finally.rs
    synchronized.rs
    names.rs
    new_object.rs
    short_circuit.rs
    ternary.rs
    string_concat.rs
    loop_form.rs
    array_init.rs
    compound_assign.rs
  inits.rs
  emit/
    mod.rs                # prepare / emit / file_name
    name_table.rs
    render.rs
  diag.rs                 # Budget/DiagError/DiagCode/Stage/dump/StructureStats
```

依赖方向（与 [`src/ir/CONTRACT.md`](../../src/ir/CONTRACT.md) §1 一致）：

```text
classfile ──► model ──► ir
lift ───────► model + ir + diag
nest ───────► model + ir + diag
analysis ───► ir
structure ──► ir + analysis + diag
lambda ─────► ir + model + diag
convert ────► ir + diag
types ──────► ir + model + diag
passes ─────► ir + analysis + types + model + diag
inits ──────► ir + model + diag
emit ───────► ir + model
diag ───────► ir
drive ──────► 全部 stage
main ───────► lib（drive + diag 的公开面）
```

- `ir` 的构造器收在 `lift`/`structure`/`convert`/`inits` 内，`pub(crate)`；外部只读。
- `model::Ctx` 是唯一类级元数据查询面；`emit` 只吃 IR-B + `Ctx`。
- `analysis::split` 是 `structure` 驱动的 IR-A 图变换；不单独暴露。
- `drive` 是唯一知道“单方法完整流水线”的地方；`lambda` 通过 `MethodDecompiler` 回调递归，不反向依赖 `drive`。

### 3.4 公开 API

窄公开面：只有 `diag` 与 `drive` 的入口/报告类型是 `pub`；`model`/`ir`/各 stage 全部 `pub(crate)`。T0/T1 走 CLI，T2 用 `decompile_with` 拿 `Report`。

```rust
// lib.rs
pub mod diag;

mod classfile; mod model; mod ir; mod lift; mod nest; mod analysis;
mod structure; mod lambda; mod convert; mod types; mod passes;
mod inits; mod emit; mod drive;

pub use diag::{
    Budget, DiagCode, DiagError, FallbackLevel, PassReport, PassStats, Stage, StructureStats,
};
pub use drive::{
    decompile, decompile_with, Artifact, DumpKind, DumpRequest, MethodReport, Options, Output,
    PassId, Report, Totals,
};

pub fn decompile(bytes: &[u8]) -> Result<Output, DiagError>;                  // 默认 Options
pub fn decompile_with(bytes: &[u8], opts: &Options) -> Result<Output, DiagError>;

#[derive(Clone, Debug)]
pub struct Options {
    pub budget: Budget,
    pub dump: Option<DumpRequest>,
}
impl Default for Options { /* Budget::default() + dump: None */ }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DumpRequest {
    pub kind: DumpKind,
    pub after: Option<PassId>,   // 只在 kind == Body 时可为 Some
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DumpKind { Cfg, Values, Region, Body }

pub struct Output {
    pub artifact: Artifact,
    pub diags: Vec<DiagError>,
    pub report: Report,
}

pub enum Artifact {
    Source { text: String, file_name: String, package: Option<String> },
    Dump { kind: DumpKind, text: String },
}

pub struct Report {
    pub methods: Vec<MethodReport>,   // classfile 方法表顺序
    pub passes: PassReport,           // 类级聚合
    pub totals: Totals,
}

pub struct MethodReport {
    pub name: String,
    pub desc: String,
    pub stats: Option<StructureStats>, // abstract/native 为 None
    pub stub: Option<DiagCode>,
}

pub struct Totals {
    pub methods: u32,                  // 有 Code 的方法数
    pub placeholders: u32,
    pub fallback_none: u32,
    pub fallback_duplication: u32,
    pub fallback_dispatcher: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassId {
    Coalesce, TryResources, Finally, Synchronized, Names,
    NewObject, ShortCircuit, Ternary, StringConcat, LoopForm,
    ArrayInit, CompoundAssign,
}
impl PassId {
    pub const ALL: [PassId; 12];
    pub fn name(self) -> &'static str;
    pub fn from_name(s: &str) -> Option<PassId>;
}
```

语义：

- `Err(DiagError)` 只表示**类级/输入级**失败：`InvalidClassfile`、类级 `EmitFailed`、`CtorUnrepresentable`。方法级占位仍在 `Ok(Output)` 的 `diags` 里（退出码 4）。
- `Output.artifact` 恰好一个：有 dump 请求时是 `Dump`，否则是 `Source`。
- `Source.text` 以单个 LF 结尾；`file_name` 是根类简单名 + `.java`；`package` 是点分名（默认包为 `None`）。
- `Output.diags` 已按契约排序、去重；包含方法级错误与所有 warn。
- `Report.methods` 与方法表同序；`stats` 只对有 `Code` 的方法有值；`stub` 记录占位原因码。
- `decompile_with` 不返回“用法错误”；`--dump-after`/`--struct-limit` 的合法性由 CLI 校验。`DumpRequest.after` 与 `kind != Body` 的组合是调用方违约；库层忽略 `after`，CLI 保证不产生该组合。
- `PassId::ALL` 是 `PASSES` 注册表的唯一来源；`name()` 与 Rust 标识符逐字相同（`snake_case`）；改名不承诺兼容层。

### 3.5 生命周期

```text
bytes
  └─ classfile::parse ──► model::ClassFile
       └─ lift::lift ───► LiftOutput { cfg, values, types, ctor_head }
            └─ nest::lower ──► Cfg（原地改写 this$k / 访问器构造器参数）
                 └─ structure::structure ──► StructureOutput { arena, stats }
                      └─ lambda::lower ──► Cfg（原地改写 indy 调用点）
                           └─ convert::convert ──► Body
                                └─ types::coarse ──► Body（粗解）
                                     └─ passes::pipeline ──► Body（原地）
                                          └─ types::fine ──► Body（细解 + cast）
                                               └─ emit::prepare ──► Unit
                                                    └─ inits::fold ──► Unit（原地）
                                                         └─ emit::emit ──► EmitOutput
```

- `classfile` 之后原始 `CodeView` 可丢弃；IR 只保留 `bci` 与已解析类型/常量。
- `convert` 读 `Cfg` 只取 `start_pc` 与 `Value.def_block`，不读 `Block.instrs`。
- `lambda::lower` 递归 impl 方法时重跑整条 `lift → nest → structure → lambda → convert → types → passes`，深度 8。
- `types` 是 stage，不是 pass：`types::coarse` 在糖前，`types::fine` 在糖后；`--dump-after` 只覆盖 IR-B pass，不覆盖 types。
- `inits` 是 class-level、每 `Unit` 一次；构造器体被拒时先用 `convert::ctor_stub` 把 `CtorHead` 降成 `CtorCall + throw`。

### 3.6 classfile 适配器与 vendor 边界

- `classfile` 是 `cafebabe` 的唯一读点；上层看不到 `cafebabe` 类型。
- 适配器输出：`model::CodeView`（opcode + 绝对偏移 + 指令下标区间）、描述符、`Signature` 原始串、`StackMapTable` 帧、LVT/LVTT、异常表、`InnerClasses`/`EnclosingMethod`、bootstrap 参数。
- `cafebabe` 不提供指令长度/绝对目标/StackMap pc；adapter 用相邻 offset 与属性自补。
- `StringBytes` 用 `cesu8` 解码为 UTF-16 code unit；未配对代理照常 `\uXXXX`；解码失败回退 `null` + `Unrepresentable`。
- `Signature` 由 `model::signature` 按 JVMS 4.7.9.1 自写解析；`cafebabe` 只给原始串。
- 版本门在 parse 前/后都可，但必须在任何 IR 构造前：`major != 52` → `InvalidClassfile`（3），报文含 `expected 52, got <n>`。

## 4. IR 形状与不变量

### 4.1 规范源

- IR-A / Region / IR-B / `Ctx` / `DiagCode` / `Budget` / dump：以 [`src/ir/CONTRACT.md`](../../src/ir/CONTRACT.md) 为准。
- `Unit` / `prepare` / `emit` / 名字解析 / 渲染：以 [`src/emit/CONTRACT.md`](../../src/emit/CONTRACT.md) 为准。
- 取舍与理由：ADR 0001–0012（§13）。
- 本规格只补 ADR 没定的施工面与 §4.3 的四处勘误；不重开形状决策。

### 4.2 必须落地的形状清单

**IR-A**

- `Cfg { blocks, handlers, entry, exit }`；`blocks[i].id == BlockId(i)`；`Term` 是边唯一事实来源；`succ`/`pred` 由 `Cfg::new` 派生。
- `ValueArena { values, uses }`；`Value { op, args, ty, bci, def_block, effects }`；`uses` 由 def-use 重算并计入 `Term`/`stack_in`。
- `ValueOp` 含 `NewArray`、`FieldPut`、`ArrayStore`、`MonitorEnter/Exit`、`Lambda`、`MethodRef`、`OuterThis`、`Phi`；`EffectMask::SYNC`。
- `CtorHead { target, args }`、`CtorTarget { Super, This }`；`lift` 在 body 提升前做受限 head 扫描。
- `TypeTable`/`TypeVar { lower, upper, resolved, signature }`；`VarTable`/`VarInfo { local, name, ty, decl_bci, range, is_param, is_this }`。

**Region**

- `Region::{Block, Seq, If, Loop, Switch, Try, Dispatch, Labeled, Break, Continue, Return, Throw}`；`LoopKind::{While, DoWhile, Infinite}`；不出现 `LoopKind::For`。
- `Try.catches: Vec<CatchClause { kinds: CatchKinds, body }>`；`CatchKinds::{Any, Types}`；`Dispatch { entry, blocks }`。
- `Region` 只持 `BlockId`/`ValueId`/`LabelId`，不持表达式。

**IR-B**

- `Body { root, types, vars }`；`Stmt`/`Expr`/`LValue` 以契约 §5.1/§5.2 为准；`Stmt::CtorCall`、`Stmt::MonitorEnter/Exit`、`Stmt::Synchronized`、`Stmt::Try.resources`。
- `ExprKind::{Lambda, MethodRef, OuterThis, NewArray, Ternary}`；`TypeRef::{Parameterized, Intersection}` 只用于打印。
- `Unit { package, root: ClassDecl, diags }`；`ClassDecl.inner` 递归；`FieldDecl.init: Option<FieldInit>`；`MethodDecl { elided_params, enum_header, stub }`。

### 4.3 本规格的契约勘误

随本规格同一提交修改：

1. **`src/emit/CONTRACT.md` §3.3**：删除“lambda 回退匿名类递归深度 v0.1 起点 16；超限记 `StructDepthExceeded` 并截断该子树”。
   改为：lambda 回退匿名类只作为方法体表达式内联，不进入 `inner`；递归深度由 `Budget::max_lambda_depth`（ADR 0005，默认 8）兜底，超限的调用点走拒绝档 `Unrepresentable`（[ADR 0008](../adr/0008-lambda-invokedynamic.md) §6），不截断子树、不记 `StructDepthExceeded`。
2. **`src/ir/CONTRACT.md` §7 `Stage`**：增加 `Nest`、`Lambda`、`Types` 三个变体。
   理由：流水线有 `nest`/`lambda`/`types` 三个 stage，但枚举没有对应项；`NestUnresolved`、lambda 诊断与 `TypeSolveDiverged` 目前无 stage 可写。`Stage` 顺序按流水线：`Classfile, Model, Lift, Nest, Structure, Lambda, Convert, Types, Pass, Inits, Emit`。
3. **`src/ir/CONTRACT.md` §8.8 golden 路径**：`<method>.java` 与“一个 Unit 一个 .java”冲突；改为 `.ir` 按方法（带方法表索引），`.java` 按输出单元（`<Root>.java`）。
4. **ADR 0011 §7/§8 的引用点延伸**（Q12 确认，不改 21 条决策）：输入类体内引用局部/匿名类（无 `InnerClasses` 自条目、`inner_name == None`，如 `Outer$1`）时，该方法级 `NestUnresolved`（error，4）；该类型出现在签名/字段类型里则类级 `EmitFailed`（5）。`src/emit/CONTRACT.md` §3.3/§6 同步补这一句。
5. **ADR 0009 的 synchronized 锁身份**（施工记录 #31）：§5.9 的“三处 lock 同一 `LocalId`”按上文修正为“同一锁对象；enter 与 saved 初始化同值，exit/handler 用同一 saved `LocalId`”。不改折叠条件。

除此之外不改契约；ADR 0008/0009/0010/0011/0012 要求的形状已经在两份契约里，施工时按契约执行，不重开。

### 4.4 确定性硬规则

- 排序键只许 `start_pc`/`bci`/`slot`/`version`/`ValueId`/`BlockId`/`RegionId`/`LabelId`/`DiagCode` 字符串；禁 HashMap 迭代序、地址、时间、pass 内插入顺序。
- 产品代码不读时钟；`Instant` 只在 harness/日志。
- 自写浮点最短往返格式化，不依赖 `Debug`。
- 同一输入两次输出逐字节一致；T1 双跑、T2 逐类双跑。
- 命名不依赖输入路径、文件 basename、`SourceFile`。

## 5. 前端与算法

### 5.1 lift

- 栈模拟：操作数栈只存 `ValueId`；`dup` 只加引用，不复制节点；`uses` 由 def-use 重算。
- 局部变量 SSA：`LocalId { slot, version }`；控制流汇合处插入 `Phi`；`this`/参数 `version == 0`。
- `CtorHead`：构造器里首个以 `this`（slot 0）为接收者的 `invokespecial <init>`；body 提升失败时 head 仍交给 `convert::ctor_stub`。
- 帧：`StackMapTable` 只补 `Unknown`、`null`、`uninitialized`；不收窄/放宽声明；帧里的 `int` 不入格；冲突丢帧 + `DropFrame`。
- LVT：`VarInfo.range` 是原始证据；`coalesce` 在命名前合并版本。
- 异常表：`Cfg.handlers` 独立于 `succ`；异常边不参与支配/循环/follow。
- 指令：`newarray`/`anewarray`/`multianewarray` 归一为 `NewArray`；`putfield`/`putstatic` → `FieldPut`；`array*store` → `ArrayStore`；`monitorenter/exit` → `MonitorEnter/Exit`；`instanceof` 收 `TypeRef`。
- `UnsupportedBytecode`：`jsr`/`ret`、非法 `newarray` 维度等；`MethodHandle`/`MethodType` 出现在源码位置 → 方法级 `Unrepresentable`（ADR 0008）。

细则：[`src/ir/CONTRACT.md`](../../src/ir/CONTRACT.md) §3、[ADR 0007](../adr/0007-ir-a-write-array-monitor-nodes.md)、[ADR 0010](../adr/0010-bounded-copy-value-ownership.md)。

### 5.2 nest

- 读 `model::nest_plan(&ClassFile)`（`InnerClasses`/`EnclosingMethod` 唯一读点），与 `emit::prepare` 共用同一份。
- 成员嵌套类输入的宿主链：`Unit.root` 是宿主壳；`this$k` 读取折叠为 `ValueOp::OuterThis { level }`；`<init>` 里的外部实例 `putfield` 丢弃；构造器首个外部实例参数渲染时省略但**不重编号槽位**。
- `this(...)` 委托的首个实参若是该外部实例参数，直接丢掉；否则该构造器退占位体。
- `this$k` 还原条件不满足 → 该类不还原，保留 `this$k` 字段与构造器参数，`putfield` 从 `super()` 前搬到之后，记 `SugarDiverged`（ADR 0011 §6）。
- 访问器构造器：`super`/`this`/`new` 调用点丢掉尾部 `<目标类>$<数字>` 标记参数及其 `null` 实参；目标在单元外且标记参数不匹配 → `super` 类级 `CtorUnrepresentable`，`new` 方法级 `Unrepresentable`。
- `access$NNN` 调用点：只有定义与调用点同属本单元且体可解析为单条 `getfield`/`putfield`/`invoke*` 才内联；否则方法级 `NestUnresolved`。
- `$SwitchMap$...`：JDK 8 持有者在合成类 `<Top>$1`，单类输入不可得 → 方法级 `NestUnresolved`；非 javac 产物若把它定义在输入类自身，按引用点规则保留。
- 输入类体内引用局部/匿名类（`Outer$1` 等）：方法级 `NestUnresolved`；签名/字段类型引用 → 类级 `EmitFailed`。
- 不读兄弟 classfile；不因 `access$` 去读宿主。

细则：[ADR 0011](../adr/0011-nested-class-synthetic-members.md)、[ADR 0012](../adr/0012-constructor-initialization.md) §7。

### 5.3 analysis

- `idom`/`ipdom`：Cooper-Harvey-Kennedy，RPO + 反向图 + 虚拟出口；每个方法全图各算一次。
- 自然循环：回边 `latch → header` 且 `header` 支配 `latch`；循环体 = 被 header 支配且能到 latch 的块；按 header 支配深度建循环森林。
- SCC 入口数 > 1 判不可归约。
- `split`：克隆块 + 重定向边；克隆值拿新 `ValueId`、`def_block = C'`，`op/ty/bci/effects` 共享；`Term` 改指克隆；后继 `Phi` 只补项；非 `Phi` 槽位源在块内 → 拒绝进 S。
- `uses` 重算；候选按 `(start_pc, BlockId)` 确定性选取；一轮 = 一次 `structure` + 一次 `split`；`max_split_rounds`/`max_copy_blocks` 见 ADR 0005。
- 过滤：虚拟块、handler 入口、异常范围边界重合、`stack_in` 含 `Phi`、非 `Phi` 槽位源在块内。

细则：[ADR 0003](../adr/0003-control-flow-structuring.md)、[ADR 0010](../adr/0010-bounded-copy-value-ownership.md)、契约 §3.6。

### 5.4 structure

- outside-in 区域递归（显式栈）；只做图论，不碰表达式。
- `If`：每个 `Term::Branch` 一个；`follow` 是区域内以区域出口封顶的局部 `ipdom(branch)`；两侧都以 `Return`/`Throw` 终止且无共同 follow 时 `follow = None`；`if_true == if_false` 退化 `Seq`。
- `While`：header 是回边目标且支配所有 latch；header 是 `Branch` 且恰一后继在循环外；循环体单入口。
- `DoWhile`：header 无顶部条件；循环体内恰一个 latch 分支回 header；多于一个 latch 降 `Infinite`。
- `Infinite`：其余；出口只能 `Break`/`Return`/`Throw`；`follow` 唯一时给出。
- `Switch`：所有 case/default 目标能在 follow 闭合；`cases` 按 key 升序；`convert` 按目标 `start_pc` 排序；fallthrough 由 case body 终结符推导；闭合失败直接 D/S，不造 if 链。
- `Try`：区域入口 `start_pc` 等于某处理器组最小 `start_pc` 时先建；异常边不参与支配/follow；`body` 不被区间裁剪；`follow` 取 covered 出口的局部 ipdom。
- E：目标在 LCA 出口/外层循环头 → labeled `break`/`continue`/labeled block；label 在 LCA 分配，只被引用时生成，按前序首次引用编号。
- D：见 §5.3；预算耗尽/无法闭合 → 该区域 `Dispatch`。
- S：`Region::Dispatch { entry, blocks }`；`convert` 降级为 `While(true)` + `Switch(state)` + `Assign` + `Continue`；不新增 `Stmt` 变体。
- 三条实测谓词：**局部 join**（follow 以区域出口封顶）、**空 `Goto` 折叠**（单后继空块并入前驱）、**自环 `do-while`**（latch 分支回 header）；`for` 提升另加守卫（init/update 形状成立、循环变量不被体改写）。
- 触发顺序：`can_close` 失败 → E 或 D/S；入边进区域内部/跳进循环体 → D→S；不可归约 → D→S；预算/深度超限 → S；S 仍失败 → `DiagError`。
- `StructureStats { blocks, regions, labels, escape_edges, copied_blocks, dispatchers, fallback_level, reasons }`；E 不计回退，D/S 计入。

细则：[ADR 0003](../adr/0003-control-flow-structuring.md) §识别谓词/回退边界；契约 §4。

### 5.5 lambda

- 只认 `java/lang/invoke/LambdaMetafactory` 的 `metafactory`/`altMetafactory`，且 bootstrap 参数形状/`flags` 合法；否则不识别。
- 新 stage `lambda`：`lift → nest → structure → lambda → convert`；把 `InvokeKind::Dynamic` 改写为 `ValueOp::Lambda`/`MethodRef`；body 是递归反编译出的成品 IR-B。
- 捕获值放 `ValueOp::Lambda.args`，实例 impl 的 `args[0]` 是接收者；内联用替换，不用体内前奏赋值；effectively-final 需要时物化一次性合成临时变量。
- 方法引用形态由 `implMethod` 引用种类 + 形参个数判定：`Type`/`Ctor`/`Bound`/`Super`；不自洽 → 不识别。
- 阶梯：lambda/方法引用 → 匿名类回退（仅 `FLAG_BRIDGES` 不相容）→ 拒绝（`Unrepresentable`，4）。javac 8 输入第 1 档覆盖全部形状。
- 匿名类回退：方法签名取擦除的 `samMethodType`，body 前奏 cast 到实例化形参类型并内联，`this` 捕获打印 `Outer.this`，记 `SugarDiverged`（warn，退出码 0）；无 body（方法引用）、body 反编译失败、或 `FLAG_MARKERS` 非空时仍到第 3 档。
- 序列化：`FLAG_MARKERS` 非空 → `(A & B)` 交集 cast（`TypeRef::Intersection` 只打印）；`$deserializeLambda$` 丢弃 + `SugarDiverged`。
- `Ctx::sam` 已删除；SAM 名/擦除签名/实例化签名都来自 bootstrap。
- `Budget::max_lambda_depth`（ADR 0005）；超限调用点走第 3 档，不截断子树、不记 `StructDepthExceeded`。

细则：[ADR 0008](../adr/0008-lambda-invokedynamic.md)。

### 5.6 convert

- 唯一 A→B 点；输入 `RegionArena + ValueArena + Cfg`。
- 语句归属：`Value.def_block == Block.id`；块内顺序 `(bci, ValueId)`；`bci` 只做排序键，`def_block` 是归属事实（D 克隆块同区间）。
- 死值/effect-only：`FieldPut`/`ArrayStore` → `Stmt::Assign(LValue::Field/Array)`；`MonitorEnter/Exit` → 直接语句；`uses == 0` 的 void `Invoke` → `Stmt::Expr`；`uses == 0` 的 `NewArray`/非 void effectful → 物化临时变量 + `VarDecl`。
- 内联/物化：`uses == 1 && move_is_legal` 或 `PURE && cost <= max_inline_cost` 才内联；源码变量永不内联；屏障 `CALLS | WRITES | SYNC`；跨块物化。
- `LocalGet` **不跨同槽位 store 内联**：定义点到使用点之间出现同一 `slot` 的任何 store，一律物化。这是原型 #15 实测的语义边界（内联会把旧版本读到 store 之后，编译不可见但运行结果错）。
- 构造器：`CtorHead` 降成 `Stmt::CtorCall`，固定为 body 第一条；`convert::ctor_stub` 生成 `CtorCall + throw`；`super_ == None`（Object）与简单 enum 可无 head。
- `Dispatch`：降级为现有 `Stmt`，物化 state 变量与 case 入口 `Phi`；不新增 `Stmt`。
- `expr` 的 `Ternary`/`Cast`/`Local`/`Const` 等按契约 §5.2；`Stmt::Expr` 只放合法 Java 语句表达式。

细则：[ADR 0007](../adr/0007-ir-a-write-array-monitor-nodes.md)、[ADR 0010](../adr/0010-bounded-copy-value-ownership.md)、契约 §3.5/§5.4。

### 5.7 types

- 引用类型取可证的最具体（`lower` 与 `upper` 可比较取 lower，否则 upper + 使用点 cast）；窄原始（`boolean`/`char`/`byte`/`short`）只认声明证据；没有证据用 `int`。
- `boolean` 要求所有使用点都是布尔语境；有一个算术/`int` 使用点就退回 `int`。
- 帧软约束；`TypeRef::Unknown` 不输出；泛型只打印、不进格；`Signature` 与描述符不兼容时丢弃签名 + `Unrepresentable`。
- cast 只在不能隐式转换时插，朝使用点目标类型：变量声明/赋值、实参、返回、字段写、数组 store、三元支；宽化/向上转型不插。
- 常量窄化只在目标类型明确时使用；不按值猜窄类型（`i2c`/`i2b`/`i2s` 不是声明证据）。
- 装箱/拆箱：使用点声明类型唯一给出包装类型才还原；`==`/`equals` 两侧不还原。
- `coalesce`：同一 LVT 记录覆盖的多个 `LocalId` 版本折成一个可赋值变量；类型可统一、使用在支配范围内、区间外无读；失败 → 每版本独立命名 + `CoalesceFailed`。
- 轮次：`max_type_rounds`（ADR 0005）；不收敛保留当前形态 + `TypeSolveDiverged`（warn）。
- 糖后细解定声明、插 cast；`types` 是唯一写 `TypeVar.resolved` 的地方。

细则：[ADR 0002](../adr/0002-type-expression-boundary.md) §1–§15。

### 5.8 passes

注册表与顺序（附录 A 是唯一名单）：

```text
coalesce → try_resources → finally → synchronized → names
         → new_object → short_circuit → ternary → string_concat
         → loop_form → array_init → compound_assign
```

- `coalesce`：LVT 版本合并，在 `names` 前。
- `try_resources`/`finally`/`synchronized`：脱糖/合成归一化；三者严格按此序、innermost-first；放在 `names` 前，让 `names` 看到最终类型集合（`try (R r = …)` 的 `R` 也要避让）。
- `names`：唯一写 `VarTable.name` 的 pass；`this` > LVT > `p<i>` > `v<seq>` > `t<k>`；方法内全局唯一；后缀 `_2` 起；javac 合成名照抄；非法名降级位置名；不遮蔽类型简单名；声明位置归 `convert`。
- `new_object`：`new + dup + <init>` 合并；失败保留 `new T()` + 单独构造调用。
- `short_circuit`：`&&`/`||` 形状唯一才合并；失败保留嵌套 `if`。
- `ternary`：钻石形、两支单赋值/单返回才合并；失败保留 `if/else`。
- `string_concat`：完整 `StringBuilder` 链且无别名逃逸；失败保留显式 `StringBuilder`。
- `loop_form`：`While` → `for`/增强 `for`（数组/集合规范形状）；失败保留索引/`Iterator` 循环。
- `array_init`：连续 `0..n-1` 赋值且数组无其他使用；失败保留 `new T[n]` + 逐元素赋值。
- `compound_assign`：语句位 `x++`/`x += k`；`x++` 作值不还原；`a[i]++`/`o.f++` 仅语句位且无别名冲突。
- 每个 pass 返回 `PassStats { changed, rewritten, skipped, budget_hit }`；`--dump-after` 只在 pass 后 dump。
- 外层 pass 不进入 `ExprKind::Lambda.body`/`MethodRef` 嵌套 body；嵌套 body 自己那趟已跑完。

细则：[ADR 0002](../adr/0002-type-expression-boundary.md) §6/§9、[ADR 0006](../adr/0006-local-naming.md)、[ADR 0009](../adr/0009-exception-synchronized-twr.md) §输出形态与合成顺序。

### 5.9 异常、synchronized 与 TWR

- 识别单元是**处理器组**：共享同一 `handler` 块的条目；分组前丢弃自覆盖条目；同一 handler 的不同 `kinds` 的 covered 必须相同，`Any` 与 `Type` 不混挂。
- 关系判定用正常可达块集合，不用 pc 区间：真包含 → 嵌套；相等且 handler 不同 → 同 Try 兄弟子句；不相交 → 并列；其余 → `TryOverlap`（4）。
- 优先级：机器码 handler（TWR suppression/primary、synchronized 出口）→ finally → typed catch → catch-all。
- `structure` 只建 `Try` 边界；body 不被 covered 裁剪；handler 入口不进 body；`follow` 取 covered 出口局部 ipdom。
- `finally` 五条全满足才折：单 catch-all、handler 体 `F + throw(t)`、`F` 正常完成、每个终结符前有同构复制体、预算内；否则保留 `catch (Throwable t) { F; throw t; }`。abrupt finally 不折。
- `synchronized` 折叠条件：`saved` 单定义、所有使用点都是 monitor、body 每个终结符前有 `MonitorExit(saved)`、catch 体恰两条；`saved` 的初始化表达式与 `MonitorEnter` 操作数是同一个值，body/catch 的所有 exit 都是 `MonitorExit(saved)`。**勘误（ADR 0009 施工记录 #31）**：javac 的 `dup; astore saved; monitorenter` 让 enter 用原值、exit 用 saved 副本，因此“三处 lock 同一 `LocalId`”不可实现；三处指同一锁对象，enter 与 saved 初始化同值，exit 与 handler 用 `saved` 的同一 `LocalId`。
- TWR 认 A（javac 7/8）与 B（JDK 9+ `--release 8`）两形态；四项齐才合成 `try (R r = init)`；缺一项整体脱糖，不认半套；`$closeResource` 不认。**实现边界（ADR 0013 §3）**：v0.1 只折单资源 A/B；多资源嵌套 A 形态的外层 cleanup 与内层 primary 交叉时保留脱糖形态，单资源 A/B 与 TWR+finally 有 T0/T1 覆盖。
- 合成 pass 顺序 TWR → finally → synchronized；外层用户 catch/finally 在内层 `Try` 外，必要时扁平化。
- 回退地板：catch/finally/TWR 识别失败一律脱糖，不拒绝；只有 `TryOverlap`（structure）与 `SyncUnpaired`（pass）方法级拒绝。

细则：[ADR 0009](../adr/0009-exception-synchronized-twr.md)。

### 5.10 inits

- 管线 `convert → passes → prepare → inits → emit`；`inits::fold(&mut Unit)` 每 Unit 一次。
- 构造器头一律显式 `Stmt::CtorCall`（`super`/`this`，空参写 `super();`）；`super_ == None` 与简单 enum 例外。
- 实例字段初值：对每个直接调 `super` 的构造器，取 head 后最长前导 `this.field = expr` 串，RHS 不引用 slot 0 之外的 `LocalId`，字段按 classfile 顺序严格递增；多构造器取公共前缀上提到 `FieldDecl.init`；其余语句留在各构造器。
- **不重建实例初始化块**；非存储语句按 javac 的复制留在每个直接调 `super` 的构造器里。
- 实例 `ConstantValue` 忽略；`final` 覆盖按 ADR 0012 §5 修：有初值不得再赋值；无初值时每个直接 `super` 构造器顶层恰赋值一次；缺一次补 `0/null`，多一次/不在顶层退占位体。
- 静态侧维持 ADR 0004：`ConstantValue` 写字段初值；其余 `<clinit>` 语句保留为 `static {}`；不静态前缀上提。
- enum：简单 enum 省略 `(String,int)` header、丢 `super(Enum)`、`this(...)` 丢前两个实参；复杂 enum 降级 `final class`，构造器保留 `(String,int,...)`、`super(Enum)` 换 `super()`。
- 非 static 成员类的 `new`：首实参是 `this` 时丢掉后 `new Inner(rest)`；其余限定形态（`Outer.this.new Inner(...)`、`o.new Inner(...)`）方法级 `Unrepresentable`。输入类的 `InnerClasses` 显示父类是非 static 成员类时，构造器合法形态是 `expr.super(...)`，类级 `CtorUnrepresentable`。
- 构造器失败阶梯按 ADR 0012 §6；head 不可得/不可打印、父类是非 static 成员类（`expr.super(...)`）→ 类级 `CtorUnrepresentable`（5）。

细则：[ADR 0012](../adr/0012-constructor-initialization.md)。

### 5.11 emit

- `emit::prepare(class, nest, bodies) -> Result<Unit, DiagError>` 负责输出选择：过滤 synthetic/bridge/`access$`/`$VALUES`/`values()`/`valueOf()`；`<clinit>` → `static_init`；`<init>` → 构造器；宿主壳/嵌套展开；`ACC_SYNTHETIC` `<init>` 丢弃。
- `ACC_SYNTHETIC` 字段按**引用点规则**保留：被任一 `Body`（含 `<clinit>`）或签名引用才保留，否则丢弃；`access$...`/`lambda$...`/`$deserializeLambda$`/bridge 一律丢弃。任何 `Methodref`/`Fieldref` 指向被丢弃成员时，引用它的方法级 `Unrepresentable`，绝不输出指向不存在成员的调用。
- `emit::emit(&Unit, &dyn Ctx) -> Result<EmitOutput, DiagError>`：两遍名字解析（先 `NameTable`，再打印）；只读 `Unit` + `Ctx`。
- import：不 import `java.lang.*`、同包、本类及嵌套类；其余单类型 import；简单名分桶冲突 → 整桶 FQN；无 `import static`、无通配符；按 FQN 字典序。
- `$` 展开优先 `Ctx::enclosing`/`InnerClasses`；无信息时按 `$` 启发式，每段须合法标识符；仍失败 → `Unrepresentable`/类级 `EmitFailed`。
- 渲染 Java 8：完整 `Signature` 类型语法、显式修饰符、简单 enum / 复杂 enum 降级、`@interface` 空元素集；注解零输出；`TYPE_USE` 与 diamond 不还原。
- 字符串/char 转义按 CESU-8 → UTF-16；`\uXXXX` 固定 4 位小写；禁止 `\u000a`/`\u000d`/`\u005c`。
- 格式：UTF-8 无 BOM、LF、4 空格、K&R、不折行、文件末尾单 LF；成员顺序 classfile。
- 方法级失败 → 占位体 `throw new UnsupportedOperationException("kurisu: <DiagCode>");`；构造器占位体保留 `CtorCall`；类级失败 → `Err`，无输出。
- `emit` 不改名、不补名、不推断类型、不插 cast；`VarTable.name` 缺失是内部错误。

细则：[ADR 0004](../adr/0004-emit-output-layer.md)、[`src/emit/CONTRACT.md`](../../src/emit/CONTRACT.md)。

## 6. 输出层：类级规则

- 一个 `Unit` 一个 `.java` 文件、一个顶层类；`Unit.root` 是输入类或成员嵌套类输入的宿主壳；`inner` 递归。
- `file_name` = 根类简单名 + `.java`；包目录由 CLI 按 `Unit.package` 生成（点分 → 路径）；默认包写在 `-o` 根。
- 成员嵌套类输入：输出文件名随宿主壳（`Outer$Inner` → `Outer.java`）；壳是部分视图，不输出未知类修饰符/未引用成员。
- 顶层类输入：自身嵌套类型按桩进 `inner`；桩只含被引用的字段/方法/构造器，方法体是占位体。
- 成员嵌套类引用但体不可得：按桩输出（ADR 0011 §2）；局部/匿名类引用：方法级 `NestUnresolved`（§4.3 第 3 条）。
- 复杂 enum 降级为 `final class` + `static final` 常量；`name()`/`ordinal()`/`values()` 等 `Enum` 专有 API 调用点方法级 `Unrepresentable`；签名引用 `java.lang.Enum`/`Enum<...>` 类级 `EmitFailed`。
- 默认包跨包引用：命名包类引用默认包类类级 `EmitFailed`；默认包类引用命名包类用 FQN（合法）。
- 非法成员/类型名、修饰符矛盾、Java 9+ 接口私有方法、根类 synthetic、`module-info`、无法形成合法编译单元 → 类级 `EmitFailed`（5）。

## 7. CLI、诊断与退出码

### 7.1 用法

```text
kurisu [OPTIONS] <INPUT.class>

Arguments:
  <INPUT.class>            Java 8 class file (major 52)

Options:
  -o, --out <DIR>          Write <DIR>/<package path>/<Root>.java; create dirs, overwrite
      --dump <KIND>        cfg|values|region|body; write dump to stdout
      --dump-after <PASS>  only with --dump=body; one of the PASSES names
      --struct-limit <N>   test-only; overrides max_struct_depth (not in --help)
  -h, --help               Print help, exit 0
  -V, --version            Print version, exit 0
```

- 恰好一个输入；支持 `--` 结束选项；不读 stdin；不接受多个输入。
- `--help`/`--version` 短路：不要求输入，忽略其它参数，退出 0。`--version` 输出一行 `kurisu <version>`（v0.1 为 `kurisu 0.1.0`）。
- `--dump` 与 `-o` 互斥；`--dump` 写 stdout 且替代源码输出。
- `--dump-after` 只与 `--dump=body` 合法；值必须存在于 `PassId::ALL`。
- `--struct-limit` 只覆盖 `max_struct_depth`；`0` 合法；非法十进制非负整数是用法错误。
- `--dump-after` 与 `--dump` 的 kind 大小写敏感，只接受小写。

### 7.2 行为矩阵

| 场景 | stdout | 文件 | 退出码 |
| --- | --- | --- | --- |
| 成功，无 `-o`，无 dump | 源码 | — | 0 |
| 成功，`-o DIR` | 空 | `<DIR>/<pkg>/<Root>.java` | 0 |
| 成功，`--dump` | dump | — | 0 |
| 部分方法占位，无 `-o` | 源码（含占位体） | — | 4 |
| 部分方法占位，`-o` | 空 | 源码（含占位体） | 4 |
| 部分方法占位，`--dump` | dump | — | 4 |
| 类级失败 | 空 | 不写 | 5 |
| 输入/版本错误 | 空 | 不写 | 3 |
| 用法错误 | 空 | 不写 | 2 |
| panic 兜底 | 空 | 不写 | 5 |

- `-o DIR`：`DIR` 存在但不是目录 → 用法错误 2；不存在则在写入时创建（含包目录）；文件已存在则覆盖，无提示。
- 写入走同目录临时文件 + rename；失败删除临时文件，退出 3，`kurisu: cannot write <path>: <err>`。
- 退出 5 不写文件、不产生 stdout；退出 4 仍写完整源码（含占位体）。
- 退出码 3 覆盖“读不到输入文件、写不出输出文件、`InvalidClassfile`、非 52 版本”；这是对 #17 “输入错误” 的唯一扩展（`-o` 是 #13 新增的 CLI 面，写失败没有独立码），不新增退出码。
- 所有 stderr 不含时间戳、绝对路径、颜色、进度条。

### 7.3 用法错误

stderr：

```text
kurisu: <message>
Try 'kurisu --help' for more information.
```

退出 2。触发：未知 flag、缺输入、多余位置参数、`--dump` 重复、未知 kind、未知 pass、`--dump-after` 缺少 `--dump=body`、`--dump` + `-o`、`--struct-limit` 非十进制非负整数、`--out` 存在但不是目录。

### 7.4 诊断行

方法级/类级诊断按 [`src/ir/CONTRACT.md`](../../src/ir/CONTRACT.md) §7.1：

```text
<severity>[<DiagCode>] <stage> <name><desc> bci=<n> block=<b#>: <message>
```

- 缺失定位写 `bci=-`、`block=-`；方法名用原始描述符；`message` 不进 golden。
- 排序 `(方法声明顺序, bci 升序, DiagCode 字典序)`；同一 `(stage, code, bci, block)` 只打一次。
- 输入错误：`error[InvalidClassfile] classfile <basename> bci=- block=-: <message>`。
- 类级失败：`error[<DiagCode>] <stage> <class> bci=- block=-: <message>`。
- panic：`kurisu: internal error (panic): <payload>`，退出 5；不带 `DiagCode`，不进 golden。

### 7.5 退出码与 `DiagCode` 归属

| 码 | 含义 | stdout/文件 |
| --- | --- | --- |
| 0 | 全部方法产出，含 E/D/S 回退 | 源码或 dump |
| 2 | 用法错误 | 空 |
| 3 | 文件/输入错误：读不到、写不出、`InvalidClassfile`、非 52 | 空 |
| 4 | 部分方法占位 | 源码（含占位体）或 dump |
| 5 | 类级失败/panic 兜底 | 空 |

| `DiagCode` | 默认 stage | 严重度 | 退出码 |
| --- | --- | --- | --- |
| `InvalidClassfile` | Classfile | error | 3 |
| `UnsupportedBytecode` | Lift | error | 4 |
| `StructIrreducible` | Structure | warn | 0 |
| `StructDepthExceeded` | Structure | warn | 0 |
| `StructTargetInterior` | Structure | warn | 0 |
| `StructJumpIntoLoop` | Structure | warn | 0 |
| `TryOverlap` | Structure | error | 4 |
| `SyncUnpaired` | Pass | error | 4 |
| `CopyBudgetExceeded` | Structure | warn | 0 |
| `CopyRejected` | Structure | warn | 0 |
| `MethodTooLarge` | Structure | error | 4 |
| `StructVisitExceeded` | Structure | warn | 0 |
| `StructWorkExceeded` | Structure | warn | 0 |
| `StructDispatchUnsound` | Structure | error | 4 |
| `TypeSolveDiverged` | Types | warn | 0，连带方法 `EmitFailed` 才 4 |
| `DropFrame` | Lift | warn | 0 |
| `CoalesceFailed` | Pass | warn | 0 |
| `NestUnresolved` | Nest/Emit | error | 4 |
| `TypeWidened` | Types | warn | 0 |
| `SugarDiverged` | Pass/Emit | warn | 0 |
| `Unrepresentable` | Lift/Convert/Pass/Emit | error | 4 |
| `CtorUnrepresentable` | Inits/Emit | error | 5 |
| `EmitFailed` | Emit | error | 4（方法级）/ 5（类级） |

- 退出 4 的判定：`Output.diags` 中存在上述“退出码 4”的 error 级诊断；只有 warn → 0。
- 退出 5 的判定：`decompile*` 返回 `Err` 且 code 为 `EmitFailed`/`CtorUnrepresentable`；panic 兜底单独处理。
- `StructDispatchUnsound` 与触发它的预算码同时出现：一个记原因，一个记后果。
- 新增码必须同时更新契约 §7 枚举与 §7.2 归属表；本规格不新增 `DiagCode`。

### 7.6 dump

- `--dump=cfg|values|region|body`：stdout，替代源码；格式以契约 §8 为准（缩进树、`b/r/lbl/v/?t/x<slot>.<ver>` 词法、Java 源名类型、未解 `?t#`、Java 字面量常量）。
- `--dump-after=<pass>`：只与 body 同用；输出该 pass 后的 body；pass 名见附录 A。
- T1 golden 只比 `--dump=body` 与 `.java`；`cfg`/`values`/`region` 只调试/局部断言，不进 `tests/golden/`。
- dump 不带诊断文案；stderr 仍输出诊断；dump 以单个 LF 结尾。
- `--dump` + `-o` 是用法错误；dump 不写文件。

## 8. 预算与回退

常数表以 [ADR 0005](../adr/0005-method-budgets.md) 为唯一来源；本规格不复制数字。`Budget::default()` 必须逐项等于该表。

- **纯计数、单方法**：产品代码不读时钟；`n = Cfg.blocks.len()`（含虚拟 entry/exit 与 handler 块）；`n` 在入口冻结；D 克隆块只消耗 `work_left`，不抬高天花板。
- **硬上限**：`max_blocks_per_method` 超限 → 不进结构化，直接占位体（`MethodTooLarge`，4）。
- **软预算**：`max_struct_depth`、`visit`、`work` 超限 → 方法级 dispatcher；方法有 handler 时退占位体（`StructDispatchUnsound`，4）。`max_copy_blocks`/`max_split_rounds` 超限 → 该区域 D→S（0）。`max_type_rounds`/`max_sugar_rounds`/`max_inline_cost` → 既有降级（0）。
- **lambda 深度**：`max_lambda_depth` 超限 → 该调用点拒绝（`Unrepresentable`，4）；不截断子树。
- **四段降级链**：E 结构化逃逸（不计回退）→ D 有界复制 → S dispatcher → 占位体。E/D/S 退出 0；占位体 4。
- **方法级 dispatcher guard**：整方法 `while(true) { switch }` 会抹掉异常范围，只在 `handlers.is_empty()` 允许；否则占位体 + `StructDispatchUnsound`。`Try` body 内的子区域 dispatcher 不受此限。
- **`--struct-limit=<n>`**：test-only，只覆盖 `max_struct_depth`；不进 `--help`；`n=0` 让任何要建区域的块立刻超限；其余预算只能由库 API 设。
- **统计**：`StructureStats.reasons` 按 `DiagCode` 字符串升序；`fallback_level` 取最高；`escape_edges` 不计回退率；`PassStats.skipped` 记脱糖。
- **时间**：只报告不设门；T2 记 p50/p99/max 与峰值 RSS 到 baseline `[timing]`；per-class 120s 看门狗到点算测试失败（说明计数预算漏了爆炸点）。
- **ratchet**：每个阈值触发次数进 baseline，计数必须相等或更低；T1 常规 fixture 零 S；T2 D+S 率不比 baseline 高 0.5pp。

## 9. 验证与回归

### 9.1 四层

| 层 | 范围 | 何时跑 | 门 |
| --- | --- | --- | --- |
| **T0 fixture ratchet** | 24 个自写正例 + 负例，javac 8 原始编译 → 运行 → 反编译 → 重编译 → 运行 diff | CI，硬门 | `semantic_fail == 0`；`compile_pass` 不下降；缺 JDK 直接失败 |
| **T1 golden** | `--dump=body` 的 `.ir` 与 emit 的 `.java`，逐字节 | CI，硬门 | 双跑一致；变更需人工评审；无 `--bless` |
| **T2 语料统计** | `cfr_tests/src_8` + `rt.jar` + 91 边缘 class，共 22,837 | 本地/发布前 | 解析零失败、无 panic、`class_failures`/阈值计数 ≤ baseline、D+S ≤ baseline + 0.5pp |
| **T3 差分诊断** | CFR/Procyon/Vineflower 在抽样上对比 | 手动/发布前 | 只出诊断报告，不设门；不复制代码 |

### 9.2 T0

- 每个正例：`javac 8 -g -d out <src>` → `java -cp out <Main>` 记 stdout → `kurisu out/<Main>.class -o dec` → `javac 8 -cp <外部依赖目录> -d out2 dec/<Root>.java` → `java -cp out2 <Main>` → diff。
- `Root` 是输出根类简单名：顶层输入 `Root == Main`；成员嵌套类输入 `Root` 是宿主壳简单名（如 `Outer$Inner` → `Outer`），`Main` 仍是 `Outer$Inner`。
- **重编译 classpath 只放输入 unit 之外的类**：输出会引用其它 fixture 顶层类/嵌套类；输入 unit 自身的 `Root.class`/`Root$*.class` 不放进 classpath，避免与生成的同名源码重复。
- 重编译必须带 `-encoding UTF-8`；缺外部依赖时 harness 失败，不 skip。
- 负例：`reject` 期望退出 4 + `code`；`classfail` 期望 5、stdout/文件为空。
- 报告状态：`compile_pass`、`compile_fail`、`semantic_fail`；`semantic_fail` 必须 0；`compile_fail` 只用于预期外失败，负例不混入。
- 正例矩阵（24）：

| # | fixture | 覆盖 |
| --- | --- | --- |
| 1 | StraightArith | 直线算术、局部变量、返回 |
| 2 | FieldsStatics | 字段读写、`<clinit>`、`ConstantValue` |
| 3 | StringsCesu8 | 字符串常量、CESU-8/代理对、转义 |
| 4 | IfElse | if/else、无 else |
| 5 | ShortCircuitTernary | 短路 `&&` / 逻辑或、`?:` |
| 6 | NestedIf | 嵌套 if、局部 join |
| 7 | WhileDoFor | while/do-while/for、`break`/`continue` |
| 8 | ForEach | 数组/集合增强 for |
| 9 | NestedLabeled | 嵌套循环 + labeled `break`/`continue`（E） |
| 10 | SwitchInt | int switch、fallthrough、default |
| 11 | SwitchString | String switch 脱糖为 `equals` if 链 |
| 12 | TryCatch | typed/multi-catch、顺序 |
| 13 | TryFinally | finally 四类出口、嵌套 |
| 14 | TryNestedReturn | try 内 return、嵌套 try、异常表多 handler |
| 15 | SyncBlock | synchronized 块、空 body |
| 16 | SyncLoopReturn | synchronized 循环出口/return、各种锁 |
| 17 | LambdaCapture | 非捕获/this 捕获/局部捕获 lambda |
| 18 | MethodRefs | `Type::m`/`expr::m`/`Type::new`/`super::m` |
| 19 | MemberInner | 成员嵌套类作输入、宿主壳、`this$0`/`Outer.this` |
| 20 | Enum | 简单 enum、`$VALUES`/`values()`/`valueOf()` 过滤 |
| 21 | GenericBridge | 泛型 Signature、bridge 丢弃 |
| 22 | ArraysVarargs | 数组创建/部分维度、varargs、数组 store |
| 23 | CtorChain | `this(...)`/`super(...)`、多构造器共享初值 |
| 24 | FieldInitFinal | 实例字段初值、`final` 覆盖、实例块非存储语句 |

负例（不计入 24）：`TryOverlap`、`SyncUnpaired`、`AccessBridge`、`EnumSwitch`、`LocalAnonRef`、`LocalClassInput`、`AnonymousInput`、`CtorHeadOpaque`、`MethodTooLarge`、`UnsupportedBytecode`、`DispatchUnsound`（有 handler + `--struct-limit=0`）、`MethodHandleLdc`。另加 `--struct-limit=0` 无 handler 的正例（期望 0）。

### 9.3 T1

- 路径：`tests/golden/<Class>/<index>_<method>.ir`（classfile 方法表索引，重载不冲突）与 `tests/golden/<Class>/<Root>.java`（每个输出单元一份，`<Root>` 是输出根类简单名）。
- 只比 `--dump=body` 与 `.java`；`cfg`/`values`/`region` 只做局部断言。
- golden 变更必须人工评审；CI 不提供 `--bless`；提交说明写清哪个 pass/ADR 导致变化。
- 同一 fixture 双跑逐字节一致；`names` 在同一进程跑两遍逐字节一致（单测）。
- T1 常规 fixture `fallback_level == None`；E/S/D 各一条专用 fixture 断言级别与 reason；`--struct-limit=0` 的 handler-free 用例期望 0，有 handler 用例期望 4 + `StructDispatchUnsound`。

### 9.4 T2

- 语料：四个常用库（commons-lang3 3.14.0、guava 33.0.0-jre、jackson-databind 2.17.0、asm 9.6，合计 3,244）+ JDK 8 `rt.jar`（19,502）+ 91 个边缘 class = 22,837；`corpus/MANIFEST.toml` 记录 license/attribution/rev/checksum；`corpus/` 除 `MANIFEST.toml`/`baseline.toml` 与 `edge/` 生成器/源码外 gitignore。**勘误（#39）**：本规格早期把 3,244 写成 `cfr_tests/src_8`；该目录实际只有 297 个 `.java`，研究笔记的 3,244 是上述四库 jar，逐 jar 计数为 403 + 2,018 + 784 + 39。详见附录 D。
- 流程：逐 class 调 `decompile_with`；per-class 120s 看门狗；记录 `Report`；聚合 baseline；任何 panic 算失败。语料同时做 cafebabe 解析门（`parsed`/`parse_failures`），以产品 `decompile_with` 结果做 `class_failures` ratchet；major ≠ 52 的输入按 §12 计入 `out_of_scope`，不伪造成功。
- 门：cafebabe 解析 22,837/22,837（`parse_failures == 0`）；无 panic；`class_failures`、`out_of_scope`、每个阈值触发计数 ≤ baseline；D+S 率不比 baseline 高 0.5pp；T1 不新增 S。
- 时间只报告；`[timing]` 不参与 ratchet。
- 收窄循环：每次发布取 T2 中 count 最大的 reason，补一个 fixture、实现对应模式；baseline 只降不升。

### 9.5 T3

- 抽样固定（按 class 名排序取前 N，N 在 harness 里定），分别跑 CFR/Procyon/Vineflower 与 kurisu；分类：同形、结构差异、语义差异、对方失败。
- 只出 Markdown 报告，不设门；不复制参考实现代码；参考实现只用于人工判读。

### 9.6 JDK 矩阵与 CI

- 硬门：Temurin 8.0.504+1 `javac -source 8 -target 8`（或 `--release 8` 若可用）；T0/T1。
- 软轴：JDK 25 `--release 8` 重编译同一批输出；只做诊断，不设硬门（TWR 形态 B、indy 字符串拼接等差异在这里暴露）。
- CI：`cargo fmt --check`、`cargo clippy -- -D warnings`、`cargo test`、T0、T1；缺 JDK 8 失败；T2/T3 不进 CI。
- `.mise.toml` 是唯一版本源；CI 用同一份。

## 10. 里程碑 M0–M5

```text
M0 ──► M1 ──► M2 ──┐
                ├──► M4 ──► M5
          M3 ───┘
```

M2/M3 都只依赖 M1；发布顺序固定 M2 → M3，但可并行开发、合并顺序可换。M4 依赖 M2 + M3；M5 依赖 M4。

### M0 地基

交付：crate/模块树、vendor cafebabe + 两补丁、`classfile` adapter、`model`（描述符/Signature/常量/成员/`Ctx`/`NestPlan`）、`diag`（Budget/DiagCode/Stage/dump 骨架）、CLI 参数与退出码、`.mise.toml`、CI（fmt/clippy/test）、fixture/corpus 骨架与 fixture/corpus 两份 TOML schema。

验收：

- `cargo build --all-targets`、`cargo test`、`cargo clippy -- -D warnings`、`cargo fmt --check` 绿。
- CLI：`--help`/`--version` 0；未知 flag/缺输入/`--dump-after` 误用 2；缺文件/非 52 3。
- 24 个 fixture class 解析零失败；`Ctx` 元数据抽查（`this_class`/`super`/`interfaces`/字段/方法/嵌套）正确。
- vendor 补丁测试：畸形 `NameAndType` 返回 `Err` 不 panic；超大 `tableswitch`/`lookupswitch` 返回 `Err`。
- T0 harness 对 1 个 smoke fixture 跑通（解析 + 退出码）。

### M1 直线

交付：`lift`（栈模拟、局部 SSA、Phi、`CtorHead`）、`analysis`（idom/ipdom/def-use）、最小 `structure`/`convert`（Seq/Block）、`nest`/`lambda` 先以 no-op 占位、`types` 最小直映、`Unit`/`prepare`/`emit` 类骨架 + 直线体、`--dump=cfg/values/body`。

验收：

- `prototype/straight-line-expr` 的 9 类 48 方法：javac 8 重编译 + 运行 diff 一致。
- 24 fixture 的直线方法 T0 通过；`--dump=body` 与 `.java` 双跑逐字节一致。
- 1 条方法级占位 fixture 退出 4；`<clinit>`/字段初值 smoke 通过。
- `uses`/`def_block`/`bci` 落位单测；`FieldPut`/`ArrayStore`/`Monitor` 直译单测。

### M2 控制流

交付：`structure`（If/Loop/Switch/Try 边界）、E 逃逸、S `Dispatch`、D `split`、`convert` 控制语句、`--dump=region`、`StructureStats`、预算 cursor/上限、T2 pilot。

验收：

- `prototype/structuring` 的 8 个 javac fixture 全部 `fallback=none`、60/60 trace；12 个手写 CFG 8 个结构化 + 4 个 dispatcher、115/115 trace。
- T1 常规 fixture 零 S；E/S/D 各一条 golden；`fallback_level`/`reason` 断言。
- `--struct-limit=0`（无 handler）0；（有 handler）4 + `StructDispatchUnsound`。
- D：目标块无 `Phi` + 后继 `Phi` 补项重编译通过；非 `Phi` 槽位 → `Dispatch` + `CopyRejected`。
- T2 pilot（约 1k class）无 panic、生成 baseline v0；`corpus/baseline.toml` 首次落盘。

### M3 类型与表达式

交付：`types` 粗解/细解、cast 目标表、`coalesce`、`names`、全部糖 pass、`--dump-after`。

验收：

- ADR 0002 §6 的 8 个 ✅ + 1 个 ⚠️ 正例与降级例全部有 T1 golden。
- 引用最具体/窄原始只认声明证据/`boolean` 全使用点/帧软约束/装箱门各正反例。
- 输出无 `TypeRef::Unknown`；`Signature` 只打印、不进格。
- `names` 双跑逐字节一致；`_2`/`t<k>`/类型名避让/非法名降级各单测。
- `DropFrame`/`CoalesceFailed`/`TypeWidened`/`SugarDiverged` 各一条诊断断言。
- `x++` 作值、`a[i]++` 非语句位、`assert` 保留 `if (!c) throw` 的降级例。

### M4 类级语义

交付：`nest`、`lambda`、`inits`、`prepare` 完整过滤/宿主壳、`emit` 完整渲染（import/泛型/enum/注解丢弃）、异常/sync/TWR pass、构造器、嵌套输入、类级失败。

验收：

- 24 fixture 全量 T0：javac 8 重编译 + 运行 diff 全过；JDK 25 `--release 8` 软轴一致。
- ADR 0009：typed/multi-catch、finally 四类出口与嵌套、TWR A/B、synchronized 块/嵌套/循环/return/各种锁/空体/双向嵌套；`TryOverlap`/`SyncUnpaired` 两条拒绝。
- ADR 0011/0012：成员嵌套输入宿主壳、`this$0`/`Outer.this`、`access$`/enum switch 拒绝、局部/匿名类输入 5、输入体内引用局部/匿名类 4、构造器头/字段初值/final/enum/访问器构造器/限定 new/super。
- ADR 0008：六类 lambda + 非 javac indy 拒绝；方法引用、序列化、嵌套、捕获。
- 退出码 4/5 矩阵；5 不写文件、4 写占位源码；`CtorUnrepresentable` 类级 5。
- `NameTable`/import/泛型/enum/UTF-8/CESU-8/格式 golden。

### M5 语料硬化

交付：T2 全语料、`corpus/baseline.toml`、T3 差分、CI 加固、风险收口、文档。

验收：

- T2 22,837/22,837 parser 成功零失败（`parse_failures == 0`）、无 panic、per-class 120s 看门狗。
- `class_failures`、每个阈值触发计数 ≤ baseline；D+S 率 ≤ baseline + 0.5pp；T1 不新增 S。
- 全语料双跑逐字节一致（或逐类一致）；T3 差分报告生成、不设门。
- `cargo build --release` + CLI 退出码矩阵 + `--help`/`--version` 复验。
- 产品代码无 `unwrap`/`expect`（测试与 vendor 除外）；`clippy -D warnings` 绿。
- 规格 §14 的 21 条落点全部有实现/测试；§11 风险有观测结果；§12 清单无遗漏。

## 11. 风险清单

| # | 风险 | 影响 | 缓解 | 触发信号 | 归属 |
| --- | --- | --- | --- | --- | --- |
| R1 | 单类输入下 `access$`/`$SwitchMap`/局部匿名类引用只能拒绝 | 语料占位率高、语义丢失 | 显式 `NestUnresolved`；不伪造宿主成员；T2 计数；v0.2 跨 classfile | T2 `NestUnresolved` 计数上升 | M4/M5 |
| R2 | 有异常表的方法不能整方法 dispatcher | 大方法/畸形 CFG 落占位体（4） | `StructDispatchUnsound` guard；预算尽量不触发；v0.2 per-case try | `--struct-limit=0` 有 handler 用例 4 | M2/M5 |
| R3 | D 有界复制未在原型验证 | `Phi` 补项/`def_block` 出错 → 静默错或 S 爆炸 | M2 专项 fixture（无 Phi/补项/非 Phi 拒绝）；`CopyRejected`；T2 计数 | D 相关 golden 变化/T2 `CopyRejected` 上升 | M2 |
| R4 | 类型/糖形状误判（窄原始、`boolean`、装箱、`x++`、数组 store） | javac 能编译但语义错 | ADR 0002 保守规则；T0 运行 diff；T3 差分；不输出 `Unknown` | T0 `semantic_fail`/T3 语义差异 | M3/M5 |
| R5 | 真实语料回退率高于原型 | 可读性差、S 泛滥 | T2 baseline + reason 直方图 + 按最大 reason 收窄；v0.1 只防回退 | T2 D+S 超 baseline 0.5pp | M2/M5 |
| R6 | `emit` 名字解析/import/嵌套名/`$` 启发式 | 输出不可编译或类级 5 | `NameTable` 分桶 FQN；`names` 避让；`InnerClasses` 优先；非法名类级失败 | T0 `compile_fail`/T1 变红 | M4 |
| R7 | 构造器/字段初值/final/enum/嵌套壳边界 | 类级 5 或构造器占位 | ADR 0012 阶梯 + fixture；限定 new/super 明确拒绝；宿主壳部分视图文档化 | T0 负例命中/类级 5 计数 | M4 |
| R8 | 确定性漂移（HashMap、时钟、浮点、并发 worker） | golden/baseline 不可比 | 固定排序键；无时钟预算；自写浮点；双跑；T2 按类排序、无共享状态 | 双跑 diff 非空 | M1/M2/M5 |
| R9 | `Signature` 与描述符不一致 | 泛型输出不可编译或退化 | 描述符为准；Signature 只打印；失败回退擦除 + `Unrepresentable` | T0 泛型 fixture 失败 | M4 |
| R10 | Java 9+ `--release 8` 形态（TWR B / indy 字符串拼接） | TWR 脱糖/方法拒绝 | TWR A/B 都认；非 `LambdaMetafactory` indy 拒绝；JDK 25 软轴 | JDK 25 软轴差异 | M4 |
| R11 | cafebabe vendor 漂移/恶意 class panic/大分配 | CLI 崩溃/DoS | vendor 两补丁；`catch_unwind` 兜底 5；畸形输入测试；跟踪 0.9.1 | M0 补丁测试/T2 panic | M0/M5 |
| R12 | 预算常数过紧/过松 | 占位或 S 过多 | ADR 0005 起点；T2 计数校准；改常数不触发 ADR | T2 计数异常 | M2/M5 |
| R13 | 语料许可/署名/本地文件混入 git | 合规风险 | `MANIFEST.toml` 记 license/attribution/rev/checksum；`corpus/` gitignore | `git status` 出现语料 | M0/M5 |
| R14 | CI 缺 JDK 8 / Windows 编码 | T0/T1 flaky 或误报 | `.mise.toml` 单一版本源；缺 JDK 失败不 skip；UTF-8/LF；`-encoding UTF-8` | CI 环境差异 | M0 |

## 12. 先不做

### 12.1 v0.1 产品先不做

- **输入单元**：jar/目录/多类/项目级反编译、classpath 解析、stdin；`access$`/`$SwitchMap`/`$closeResource` 的跨 classfile 解析。
- **语言与版本**：Java 9+（records、sealed、switch 表达式、modules、文本块）、Kotlin/Scala 等其它 JVM 语言、混淆与去混淆、`jsr`/`ret`、major ≠ 52、`module-info`、多个顶层类。
- **嵌套/构造**：局部类/匿名类作输入；输入类体内引用局部/匿名类（方法级 `NestUnresolved`，签名引用类级 5）；限定 `new`（`expr.new Inner(...)`）与限定 `super`（`expr.super(...)`）；实例初始化块的块边界重建；静态前缀上提到字段。
- **类型**：泛型实参推断、交集/capture/通配符进类型格、`MethodParameters` 参数名、注解/类型注解输出、数组协变推断、nullness、raw `@SuppressWarnings`、`Signature` 进格。
- **表达式/糖**：String switch 还原（保留 `equals` if 链）、enum switch 还原（`$SwitchMap` 拒绝）、`assert` 还原（保留 `if (!c) throw`）、`x++` 作值、`a[i]++`/`o.f++` 非语句位、abrupt finally 折叠、实例 `ConstantValue` 初值、`MethodHandle`/`MethodType` 源码位置常量、非 javac indy 协议。
- **CLI/输出**：`--stats`、`--bless`、`--dump-stmt`、输出格式选项、性能/吞吐指标、并行 worker；`cfg`/`values`/`region` 全量 golden；dump 跨版本兼容；`Debug` 当契约。
- **语义承诺**：全语料语义等价、混淆/非 javac 字节码、复杂 enum 的 `name()`/`ordinal()` 语义、字符串 switch 的原始语法。

每条的落点：能脱糖的保留显式等价形态；不能表达的走方法级 `Unrepresentable`/`NestUnresolved` 或类级 `EmitFailed`；不输出指向不存在成员的调用。

### 12.2 本 wayfinder effort 不做

v0.1 成品实现、开 PR、合并 main、性能打磨、真实语料全量跑。这些属于规格之后的实现 effort。

## 13. ADR 索引

| ADR | 决策一句话 |
| --- | --- |
| [0001 IR 形状与模块边界](../adr/0001-ir-shape.md) | 两段式 IR（IR-A → Region → IR-B）；单 crate 模块树；异常表一等；类型/变量独立；确定性 dump。 |
| [0002 类型与表达式边界](../adr/0002-type-expression-boundary.md) | 引用取最具体、窄原始只认声明证据；Signature 只打印；糖只唯一；降级阶梯到方法级拒绝。 |
| [0003 控制流结构化](../adr/0003-control-flow-structuring.md) | ipdom follow + 自然循环 + outside-in；E/D/S 回退；`LoopKind::For` 移出 Region。 |
| [0004 输出层](../adr/0004-emit-output-layer.md) | `Unit` 类级根、`prepare` 输出选择、两遍名字解析、单类型 import、Java 8 渲染范围。 |
| [0005 单方法预算](../adr/0005-method-budgets.md) | 纯计数、单方法、硬上限/软预算、四段降级链、handler guard 与四个原因码。 |
| [0006 局部命名](../adr/0006-local-naming.md) | `names` 独占命名；`this` > LVT > `p/v/t`；方法内唯一；`_2` 后缀；不遮蔽类型名；确定性。 |
| [0007 IR-A 写/数组/monitor](../adr/0007-ir-a-write-array-monitor-nodes.md) | `NewArray`/`FieldPut`/`ArrayStore`/`Monitor` 节点、`SYNC`、`convert` 补 `&Cfg`、死值落法。 |
| [0008 lambda 与 invokedynamic](../adr/0008-lambda-invokedynamic.md) | 识别协议、`lambda` stage、捕获替换、方法引用形态、匿名类回退、交集 cast、删 `Ctx::sam`。 |
| [0009 异常/synchronized/TWR](../adr/0009-exception-synchronized-twr.md) | 处理器组为识别单元；structure 只做图论；折叠在 IR-B；失败脱糖；`TryOverlap`/`SyncUnpaired` 拒绝。 |
| [0010 有界复制](../adr/0010-bounded-copy-value-ownership.md) | 值随块克隆、`def_block` 归属、`Phi` 补项、非 `Phi` 槽位拒绝、预算口径、`CopyRejected`。 |
| [0011 嵌套类与合成成员](../adr/0011-nested-class-synthetic-members.md) | 成员嵌套输入宿主壳、`this$k` → `Outer.this`、`access$`/`$SwitchMap` 拒绝、局部/匿名输入类级失败。 |
| [0012 构造器与初始化](../adr/0012-constructor-initialization.md) | `inits` 阶段、显式 `CtorCall`、字段初值、final 覆盖、enum header、访问器构造器、`CtorUnrepresentable`。 |
| [0013 v0.1 施工勘误](../adr/0013-v0.1-implementation-erratum.md) | 加法 IR 形状（`ForEach`/`ArrayInit`/`Caught`/`LocalPut`）、Try 不变量松弛、D/finally/TWR 回退边界。 |

## 14. 决策落点矩阵

| 票 | 决策 gist | ADR | 模块 | 验收 |
| --- | --- | --- | --- | --- |
| #2 cafebabe 语料 | 0.9.0 + 薄 adapter + vendor 两补丁；不整体 fork | 0001 | `classfile` | M0 解析零失败 + 补丁测试 |
| #3 结构化算法 | 后支配 follow + 自然循环 + 有界拆分；无区间分析/relooper | 0003 | `structure`/`analysis` | M2 8 fixture + 12 手写 CFG |
| #4 表达式/类型策略 | 值 DAG + 栈 SSA；类型证据序；糖唯一才还原 | 0002 | `lift`/`types`/`convert` | M1/M3 T1 + 运行 diff |
| #5 Rust 先例 | 先钉契约；javac 重编译+运行；回退物化标签 | 0001/0003 | 全 stage | M0 契约 + §9 T0/T1 |
| #6 IR 形状/模块 | 两段式 IR；单 crate；异常表一等；类型/变量独立；确定性 | 0001 | `ir` | M1 不变量单测 + M2 Region golden |
| #7 控制流选型 | E/D/S 三层；`Region::Dispatch`；`StructureStats`；T1 零 S | 0003 | `structure`/`convert` | M2 §9.3 专用 fixture |
| #8 类型/表达式 v0.1 | 引用最具体、窄原始声明证据；Signature 注记；降级到 stub | 0002 | `types`/`passes` | M3 类型/糖矩阵（ADR 0002 §6） |
| #9 异常/sync/TWR | 处理器组；图论/折叠分离；失败脱糖；两条拒绝 | 0009 | `structure`/`passes`/`emit` | M4 §9.2 12–16 fixture |
| #10 lambda/indy | `lambda` stage；捕获替换；方法引用；序列化交集；拒绝档 | 0008 | `lambda`/`convert`/`emit` | M4 六类 lambda + 非 javac 反例 |
| #11 输出层 | `Unit`/`prepare`；两遍名字；import 策略；Java 8 渲染 | 0004 | `emit` | M4 NameTable/import/enum golden |
| #12 验证策略 | T0–T3；24 fixture；语料本地；javac 8 硬 + JDK 25 软 | —（§9） | `tests/`/CI | M0 harness + M5 T2 |
| #14 骨架原型 | 单类 parse→骨架→javac 可行；两条硬边界 | 0011/0012 | `classfile`/`emit` | M0 解析 + M4 构造器/嵌套 |
| #15 直线原型 | 栈模拟→DAG→表达式→源码成立；三条边界 | 0002/0007 | `lift`/`convert`/`types` | M1 9 类 48 方法 |
| #16 结构化原型 | 8 fixture 全结构化；E/S 验证、D 未验证；补三谓词 | 0003/0010 | `structure`/`analysis` | M2 60/60 + 115/115 |
| #17 dump/诊断 | 缩进树；stderr + 0/2/3/4/5；占位体原因码；T1 只比 body/.java | 0001/0005 | `diag` | M0 dump 骨架 + M2 region/body |
| #18 预算 | 纯计数、单方法、硬上限/软预算、四码 | 0005 | `diag`/`structure`/`analysis` | M2 预算 fixture + M5 baseline |
| #19 命名 | `names` 独占；this>LVT>p/v/t；唯一；`_2`；避让类型名 | 0006 | `passes` | M3 命名单测 + T1 |
| #20 IR-A 写/数组/monitor | `NewArray`/`FieldPut`/`ArrayStore`/`Monitor`；`SYNC`；`&Cfg` | 0007 | `lift`/`convert` | M1 直译单测 + M3 数组 fixture |
| #21 嵌套/合成 | 宿主壳、`Outer.this`、`access$`/`$SwitchMap` 拒绝、局部/匿名输入 5 | 0011 | `nest`/`emit` | M4 嵌套/负例 |
| #22 D 复制语义 | 值随块克隆、`def_block`、`Phi` 补项、非 Phi 拒绝、`CopyRejected` | 0010 | `analysis`/`structure`/`convert` | M2 D 专项 |
| #23 构造器/初始化 | `inits`、显式 `CtorCall`、字段初值、final/enum、`CtorUnrepresentable` | 0012 | `inits`/`convert`/`emit` | M4 构造器/字段/负例 |

补充边界（非 21 条决策，Q12 确认）：输入类体内引用局部/匿名类 → 方法级 `NestUnresolved`（4）；签名引用 → 类级 `EmitFailed`（5）。落点 `nest`/`emit`，验收 M4 负例 `LocalAnonRef`/`LocalClassInput`/`AnonymousInput`。

## 附录 A：`PASSES` 注册表

| 顺序 | `PassId` | 字符串 | 职责 | ADR |
| --- | --- | --- | --- | --- |
| 1 | `Coalesce` | `coalesce` | LVT 区间内多个 `LocalId` 版本合并 | 0002/0006 |
| 2 | `TryResources` | `try_resources` | TWR 合成 `Stmt::Try.resources` | 0009 |
| 3 | `Finally` | `finally` | finally 折叠 | 0009 |
| 4 | `Synchronized` | `synchronized` | monitor 配对合成 `Stmt::Synchronized` | 0009 |
| 5 | `Names` | `names` | 唯一写 `VarTable.name` | 0006 |
| 6 | `NewObject` | `new_object` | `new + dup + <init>` 合并 | 0002 |
| 7 | `ShortCircuit` | `short_circuit` | 短路运算还原 | 0002 |
| 8 | `Ternary` | `ternary` | `?:` 还原 | 0002 |
| 9 | `StringConcat` | `string_concat` | `StringBuilder` 链还原 | 0002 |
| 10 | `LoopForm` | `loop_form` | `While` → `for`/增强 `for` | 0002/0003 |
| 11 | `ArrayInit` | `array_init` | 数组初始化语法 | 0002 |
| 12 | `CompoundAssign` | `compound_assign` | 语句位 `x++`/`x += k` | 0002 |

- `PassId::ALL` 是唯一注册表；`--help` 的 pass 列表、`--dump-after` 校验、`PassReport` 都读它。
- `names` 在 `coalesce` 后、糖前；异常合成三个 pass 在 `names` 前（§5.8 理由）。
- `types::coarse` 在 `passes` 前、`types::fine` 在 `passes` 后；两者不是 pass，不出现在 `--dump-after`。
- 外层 pass 不进入 `Lambda`/`MethodRef` 嵌套 body。

## 附录 B：TOML schema

### B.1 `tests/fixtures/manifest.toml`

```toml
schema = 1

[[case]]
name = "StraightArith"
kind = "semantic"            # semantic | reject | classfail
src = "java/StraightArith/src.java"
main = "StraightArith"       # semantic 必填
stdout = "java/StraightArith/expected.txt"  # semantic 必填
exit = 0                     # 反编译器期望退出码
code = ""                    # reject/classfail 可选，断言 DiagCode
```

- `semantic`：原始编译 → 运行记 stdout → 反编译 → `javac 8 -cp out` 重编译 → 运行 diff。
- `reject`：期望退出 4 且 `code` 命中；不要求编译。
- `classfail`：期望退出 5、stdout/文件为空。
- 报告状态 `compile_pass`/`compile_fail`/`semantic_fail`；`semantic_fail` 必须 0。

### B.2 `corpus/MANIFEST.toml`

```toml
schema = 1

[[corpus]]
id = "cfr_tests_src_8"
kind = "git"                 # git | zip | file
url = "https://github.com/leibnitz27/cfr_tests"
rev = "<40-hex sha>"
subdir = "src_8"
license = "MIT"              # 以仓库 LICENSE 为准
attribution = "CFR test suite"
local_only = true
file_count = 3244
sha256 = ""                  # zip/file 必填；git 可空

[[corpus]]
id = "jdk8_rt"
kind = "file"
url = "<本地 JDK 8 rt.jar 路径或下载源>"
rev = "<jdk build>"
license = "GPLv2+CE"
attribution = "OpenJDK 8"
local_only = true
file_count = 19502
sha256 = "<rt.jar sha256>"
```

- `corpus/` 除 `MANIFEST.toml`、`baseline.toml` 与 `edge/`（生成器 + 源码）外全部 gitignore。
- T2 缺任何 corpus 条目/校验失败必须失败，不 skip。
- #39 的实现扩展（`source`、`tree_sha256`、`note`、`kind = "generated"`）见附录 D。

### B.3 `corpus/baseline.toml`

```toml
schema = 1

[cfr_tests_src_8]
rev = "<40-hex sha>"
classes = 3244
class_failures = 0           # 类级失败（Err）数
methods = 0                  # 解析成功类中有 Code 的方法数
placeholders = 0
fallback_none = 0
fallback_duplication = 0
fallback_dispatcher = 0

[cfr_tests_src_8.reasons]    # DiagCode -> 次数，按码字典序；只写非零
StructWorkExceeded = 3
CopyRejected = 1

[cfr_tests_src_8.timing]     # 只报告，不参与 ratchet
p50_ms = 0
p99_ms = 0
max_ms = 0
peak_rss_kb = 0
```

- ratchet：`classes`/`methods` 必须相等；`class_failures`、`placeholders`、三个 `fallback_*`、`reasons` 每项计数 ≤ baseline；`timing` 不设门。
- 每个 corpus 一个顶级表；新增 corpus 时必须同时加 `MANIFEST.toml` 与 baseline 段。
- baseline 由 T2 harness 生成，人工评审后提交；不得手写伪造。
- #39 的实现扩展（`rev`、`parsed`、`parse_failures`、`in_scope`、`out_of_scope`、`decompiled`、`panics`、`failure_codes`、`diag_codes`）见附录 D。

## 附录 C：契约勘误清单（随本规格落地）

| 文件 | 位置 | 改动 |
| --- | --- | --- |
| `src/emit/CONTRACT.md` | §3.3 | 删 16/`StructDepthExceeded`/截断子树；改 8/`Unrepresentable`/拒绝 |
| `src/emit/CONTRACT.md` | §3.3/§6 | 补“输入体内引用局部/匿名类 → 方法级 `NestUnresolved`；签名引用 → 类级 `EmitFailed`” |
| `src/ir/CONTRACT.md` | §7 `Stage` | 增加 `Nest`、`Lambda`、`Types` |
| `src/ir/CONTRACT.md` | §8.8 | `.ir` 按方法（带索引）；`.java` 按输出单元 |

除此之外不改契约。ADR 0008/0009/0010/0011/0012 要求的形状已在两份契约中；本规格的施工按契约执行。

## 附录 D：T2 语料与 baseline 勘误（#39 收口）

### D.1 语料来源

- 规格 §9.4 早期写「`cfr_tests` 的 `src_8`（3,244）」。复核（#39）：`cfr_tests` 的 `src_8` 只有 297 个 `.java`；与 `src_6` 支撑源码一起用 JDK 8 编译得到 2,315 个 class。研究笔记 `docs/research/cafebabe-corpus.md` 的 3,244 是四个库 jar（commons-lang3 3.14.0 403 + guava 33.0.0-jre 2,018 + jackson-databind 2.17.0 784 + asm 9.6 39）。T2 按四库组成执行，`corpus/MANIFEST.toml` 的注释与 attribution 记录同一勘误。
- 语料总数为 22,837：19,502（rt.jar）+ 3,244（四库）+ 91（边缘）。其中 60 个不是 major 52（13 个 rt.jar 的 major 45 RMI stub/tie、38 个 asm major 49、1 个 asm module-info major 53、8 个边缘 javac7 major 51），按 §12 由产品拒绝并计入 `out_of_scope`。
- 91 个边缘 class 的原始文件未提交；`corpus/edge/generate.py` 用固定 JDK/参数重建 26 + 26 + 26 + 5 + 8 = 91 的代表性集合；源与生成器入库，class 文件不入库。它不是原 91 个文件的逐字节副本。

### D.2 `MANIFEST.toml` 扩展

在附录 B.2 的字段之外，每个条目可带：

- `source`：本地归档相对 `corpus/` 的路径；T2 校验其 SHA-256。
- `tree_sha256`：抽取目录内所有 `.class` 按相对路径排序后的
  `sha256(relpath_utf8 || 0x00 || len_u64_be || file_bytes ...)`；T2 每次校验。
- `note`：来源、MR 元数据剔除、major 分布、生成器说明。
- `kind = "generated"`：本地生成语料；`source`/`sha256` 为空，`rev` 指向生成器版本。

### D.3 `baseline.toml` 扩展

在附录 B.3 的字段之外，每个 corpus 表增加：

- `rev`：manifest 的版本/构建标识。
- `parsed`：cafebabe 解析成功数；必须等于 `classes`。
- `parse_failures`：解析失败数；必须为 0。
- `in_scope`：major 52 的 class 数。
- `out_of_scope`：按 §12 拒绝的非 major-52 class 数。
- `decompiled`：`decompile_with` 返回 `Ok` 的 class 数。
- `panics`：必须为 0。
- `failure_codes`：类级 `Err` 的 `DiagCode` 直方图。
- `diag_codes`：`Ok` 输出中方法级/类级 `DiagCode` 直方图（含 warning）。

ratchet 扩展为：`classes`/`methods`/`parsed`/`parse_failures`/`in_scope`/`out_of_scope` 必须相等；`class_failures`、`placeholders`、三个 `fallback_*`、`failure_codes`、`diag_codes`、`reasons` 每项计数 ≤ baseline；`timing` 仍不设门。

### D.4 T2 口径

「22,837/22,837 解析」指 cafebabe 的 parser 结果，不是「22,837 个都产出源码」。产品结果分开记录：22,777 个 major-52 输入中 `decompiled` 与 `class_failures` 相加等于 `in_scope`；60 个 `out_of_scope` 是 §12 的预期拒绝。`class_failures` 由 baseline ratchet 管，不以 0 为门。

### D.5 边缘语料变体

`javac8` 26（JDK 8 `-g`）、`javac25` 26（JDK 25 `--release 8 -g`）、`javac8-nodebug` 26（`-g:none`）、`javac8-extra` 5（`-parameters`、`goto_w`、未配对代理对、注解默认值、bridge）、`javac7` 8（`-source 7 -target 7 -g`，major 51）。生成器在 26/26/26/5/8 或 `goto_w` 缺失时失败，不静默降级。
