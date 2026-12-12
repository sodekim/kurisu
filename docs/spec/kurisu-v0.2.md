# kurisu v0.2 反编译器规格

状态：定稿（wayfinder 票 [#54](https://github.com/sodekim/kurisu/issues/54) 的产出，map [#41](https://github.com/sodekim/kurisu/issues/41) 的终点）。
适用：v0.2 的 M0–M5 实现与验收。
规范源：本文件只补 v0.2 的 13 篇 ADR（0014–0017、0019–0027；0018 空缺）与两份 `CONTRACT.md` 没有定的施工面（模块、API、CLI、schema、里程碑、验收）；IR 形状、算法取舍、预算数字与失败口径以 ADR 与契约为准，本文件不复制它们的推理与常数。

> 这份文件是**施工入口**，不是成品实现。终态是「照图能施工」，实现本身另起 effort。
> v0.1 的规格是 [`decompiler-v0.1.md`](./decompiler-v0.1.md)。本文件与它章节号一一对应：**每章开头有一行「本章是否变化」**，变了的写全，没变的只留不变量清单与指针。v0.1 的单类行为在 v0.2 保持不变，边界见附录 D。

## 1. 目的、范围与完成定义

**本章：重写。**

### 1.1 目的地

把 **Java 8（major 52）的跨 classfile 输入单元**——单个 classfile、目录或 jar——反编译成**一棵按包路径布局的输出树**，满足：

1. **可整树重编译**：`javac 8` 一次收下全部 `.java`（硬门，ADR [0019](../adr/0019-recompile-contract.md) §1–§2）。
2. **语义等价**：fixture 上「原始输入运行结果 = 重编译后运行结果」；语料上不承诺全量语义门，只做差分统计。
3. **行为可读**：能还原的糖按既有 ADR 还原；还原不了的保留显式等价形态或独立回退类，不输出只「看起来像」的代码。
4. **确定性**：同一 commit、同一输入、同一 `-cp` 顺序 → 逐字节同输出；输出不依赖文件系统遍历顺序、zip 物理 entry 顺序与写入顺序。
5. **零 JVM 运行时依赖**：产品不启动 JVM；JDK 只出现在测试 harness。
6. **失败显式**：方法失败出占位体 + 原因码；类失败无输出；单元级失败在动手前中止；批次用 0/4/6/7 区分「完成」「占位」「有类没写出」「有文件没写成」。

v0.2 的唯一主题是**跨 classfile 输入单元**。它带来的能力面是：目录/jar 输入、显式可重复 `-cp`、局部/匿名类还原、`access$` 与 `$SwitchMap` 的跨类解析、继承链可见、enum switch 与 enum 常量体还原。语言版本不变：输入 major 52、输出 Java 8 源码、javac 8 硬门。

### 1.2 成功线（验收线，不是 T2 硬门）

口径以 ADR [0026](../adr/0026-t2-unit-baseline-ratchet.md) §4 的定义为准：类级失败率 = `class_failures / in_scope`；占位率与 D+S 率的分母是写出面（含折叠类）的 `methods`；`degraded` 单独成栏、不进失败率分母。

| 指标 | v0.1 实测 | v0.2 成功线 |
| --- | --- | --- |
| 类级失败率 | 4,137 / 22,777 = 18.16% | **< 5%** |
| 方法占位率 | 10,083 / 157,587 = 6.40% | **< 3%** |
| D+S 率 | (255 + 1,703) / 157,587 = 1.2425% | **≤ 1.5%** |
| T0 语义门 | `semantic_fail == 0` | **零失败，不降** |

四条成功线里，前三条（类级失败率、占位率、D+S 率）只在 M5 总验收时判（§10）；T0 语义门是每档的 CI 硬门，任何时候都不得降。T2 平时只做 ratchet，不硬断言绝对值（ADR 0026 §5）。

### 1.3 输入与输出

- 输入：**恰好一个位置参数**，按内容识别为 classfile / 目录 / jar（zip）；`-cp` 可重复，每次一个路径（ADR [0014](../adr/0014-input-unit-model.md) §4/§7）。只接受 `major == 52`。
- 输出：目录/jar 输入 → `-o` 下的输出树，布局 `<out>/<pkg>/<Root>.java`，一个最外层类一个文件（ADR [0015](../adr/0015-output-unit-local-anon.md) §1）。单类输入 → `-o`，或 stdout。
- 编码：UTF-8 无 BOM；LF；文件末尾恰好一个 LF；4 空格缩进；K&R。
- 不做 stdin、一个文件多个顶层类、自动发现 JDK、打包 `rt.jar`。

### 1.4 本规格的完成定义

- 这 13 篇 ADR 的每条决策在 §14 有一行落点：ADR → 模块 → 里程碑。
- 契约勘误（附录 C）随本规格落地。
- 每个里程碑有可执行的验收命令与退出码断言（§10）。
- 风险（§11）与「先不做」（§12）没有空白项。

## 2. 术语与证据优先级

**本章：部分变化。**术语以 [`GLOSSARY.md`](../../GLOSSARY.md) 为唯一词汇表；v0.2 新增的术语（输入单元、类池、独立回退类、形态阶梯、切换映射持有者、候选类、跳过条目、基线、翻转、子类型判定、公共上界）已随各 ADR 落地，本规格不复制定义。

施工时最容易混的六组 v0.2 区分：

| 区分 | 含义 | 施工含义 |
| --- | --- | --- |
| **输入单元 / 类来源** | 位置参数给出的类容器 / 解析链上的字节提供者 | 单元回答「反编译谁」并决定顺序与过滤；来源回答「字节从哪来」；`-cp` 只是来源 |
| **输入单元 / 输出单元** | 一次运行吃进的容器 / 一个 `.java` 承载的最外层类 | 「单元里的类数」≠「写出的 root 数」≠「折叠的嵌套数」，三者分开计（ADR 0017 §3） |
| **候选类 / 跳过条目 / holder** | 进入反编译尝试的 class 条目 / 结构上不尝试的条目 / 索引内非根类 | 候选进 `candidates`、跳过进 `skipped`、holder 不进任何汇总栏（ADR 0022 §1） |
| **内联 / 独立回退 / 类级失败** | 局部/匿名类进宿主 / 同包顶层原名类 / 无输出 | 形态阶梯 0–6（§5.4）；独立回退是 **degraded**，不是失败 |
| **降级 / 类级失败** | 合法但更弱的 Java 形态 / 占位体或无输出 | degraded 不进失败率分母；占位体退出 4；类级失败退出 5（单类）/6（批次） |
| **method_code / Ctx 直查** | 兄弟类方法体按需读取 / 只查 `owner` 本身 | `Ctx` 不自动沿父类找成员；继承遍历只经 `HierarchyWalker`，预算归属唯一（ADR 0016 §5–§6） |

**证据优先级**沿用 v0.1 §2 的五级（描述符 > LVT > `StackMapTable` > 上下界格 > `Signature`），补两条 v0.2 的定位规则：

1. **类身份取 `this_class`**，条目路径只用来定位字节（ADR 0014 §2）；路径错位记 `MisplacedClass` 并按 `this_class` 写出。
2. **池元数据只是解析证据**：`pool` 返回的 `MethodInfo.code` 恒为 `None`，方法体只能经 `method_code` 取 `CodeView`；pass 不得把外部 `MethodInfo` 当事实源（ADR 0016 §5）。

## 3. 架构、依赖与公开 API

**本章：重写。**

### 3.1 crate 与依赖

单 crate 不变（lib + bin），`publish = false`，`edition = "2021"`，`rust-version = "1.100"`；版本升到 `0.2.0`。

```toml
[package]
name = "kurisu"
version = "0.2.0"
edition = "2021"
rust-version = "1.100"
publish = false

[dependencies]
cafebabe = "=0.9.0"      # 经 vendor 补丁（v0.1 起）
smallvec = "1.16.6"
cesu8 = "1.1.0"
bitflags = "2.13.2"
zip = { version = "=9.9.0", default-features = false, features = ["deflate"] }

[workspace]
members = ["vendor/cafebabe"]
default-members = [".", "vendor/cafebabe"]

[patch.crates-io]
cafebabe = { path = "vendor/cafebabe" }
```

- **新增 `zip = "=9.9.0"`**：只读 jar/zip 的枚举与单 entry 读取。`default-features = false, features = ["deflate"]`——只要 stored 与 deflate 解压，**不**启用 bzip2/zstd/lzma/aes-crypto/`time`（本产品不读 entry 时间、不写 zip、不解密）。实现票按 9.9.0 的实际特性名核对一次并写进 `Cargo.lock`。
- **不 vendor、不 patch `zip`**：只用公开 API（`ZipArchive::new`／`by_name`／`len`／`entries`）。ZIP 解析的边界情况（data descriptor、UTF-8 flag、ZIP64、坏中央目录）交给上游，比自研 200 行更可靠。
- **版本精确钉住**（`=9.9.0`）与 `cafebabe` 同风格；升级走普通提交并重跑 T0/T1/T2。实现期核对：`9.9.0` 存在，`deflate` 在 9.9.0 展开为 `deflate-zopfli` + `deflate-flate2-zlib-rs`（只影响依赖树，仍不启用 bzip2/zstd/lzma/aes-crypto/`time`）。
- 其余依赖与「不引入 `anyhow`/`clap`/`rayon`/`serde_json`」的结论不变（v0.1 §3.1）。
- `.mise.toml` 不变：`rust = "1.100.0"`、`java = "temurin-8.0.504+1"`；JDK 25 软轴用 `mise exec java@temurin-25.0.5+8.0.LTS -- <cmd>` 显式调用。CI 缺 JDK 8 失败，不 skip。

### 3.2 模块树与依赖方向

新增四个模块面（`input`、`classpool`、`hierarchy`、`batch`）、四个 IR-B pass，其余沿用 v0.1 §3.3：

```text
src/
  lib.rs
  main.rs                 # 只转发 argv（M0 过渡：CLI 在 src/cli.rs，M1 随 batch 收回）
  cli.rs                  # CLI 解析与单类/过渡单元驱动（M0 过渡模块）
  drive.rs                # 单类入口 + 单类流水线 + Report（v0.1 语义）
  input/
    mod.rs                # InputUnit / InputKind / 枚举 / 排序 / 同名 / 跳过 / 单元级诊断
    sniff.rs              # is_dir / CAFEBABE / 尾部 EOCD
    source.rs             # ClassSource / UnitSource / ClasspathSource / SourceResult
  classpool/
    mod.rs                # ClassPool / PoolView / Lookup / PoolReport / 输出单元预算
    walk.rs               # HierarchyWalker（节点上限、防环、未知）
    shapes.rs             # is_switch_map_holder / AccessorShape / SwitchMapShape
  hierarchy.rs            # TypeHierarchy 门面：is_subtype / common_supertype / printable
  batch/
    mod.rs                # 批入口：逐候选驱动、summary、退出码聚合、panic 隔离
    roots.rs              # 根选择、UnitPlan、形态阶梯调度、宿主解析
    write.rs              # 有序写计划、原子写、覆盖 / 符号链接 / 同 run 路径唯一
  classfile.rs  model/  ir/
  lift.rs  nest.rs  analysis.rs  structure.rs  lambda.rs  convert.rs  types.rs
  passes/
    ...                   # v0.1 的 12 个
    accessors.rs          # access$ 内联 / $access$NNN 保留
    enum_switch.rs        # $SwitchMap 还原
    local_class.rs        # 局部/匿名类内联、独立回退、捕获折叠
    enum_body.rs          # 枚举常量体提升
  inits.rs
  emit/
  diag.rs
```

依赖方向（新增行加粗，其余与 v0.1 §3.3 一致）：

```text
classfile ──► model ──► ir
input ──────► classfile + model + diag
classpool ──► input + classfile + model + diag  # 来源抽象在 input::source；不看 ir / emit / passes
hierarchy ──► classpool + model + diag
lift / nest / analysis / structure / lambda / convert / types ──► 同 v0.1
types ──────► ir + model + hierarchy + diag     # 只经门面，不直接摸 pool
passes ─────► ir + analysis + types + model + diag
inits ──────► ir + model + diag
emit ───────► ir + model
batch ──────► input + classpool + hierarchy + drive + emit + inits + diag
main ───────► lib（drive + batch + diag 的公开面）
```

- **来源抽象在 `input`**（实现期修正）：`ClassSource`/`UnitSource`/`ClasspathSource` 属于输入面，池只消费它的 `bytes()`，所以实际方向是 `classpool ──► input`，不是池自持来源接口。`src/ir/CONTRACT.md` §1 同步记了这一行。
- **`hierarchy` 独立成模块**（ADR [0023](../adr/0023-inheritance-type-boundary.md) §7 留的两选一）：它消费 `classpool` 的 walker 与 `model` 的 `class_flags`/`enclosing`/`package_of`，被 `types` 调用。放进 `types` 会让 `types` 反向依赖 pool，破坏上表。
- **批次是独立模块**（ADR [0017](../adr/0017-multi-class-error-isolation.md) §8 要求批次是新路径）：`drive.rs` 只保留单类入口与单类流水线；`batch` 负责根选择、写盘与聚合，不改变 `Output::exit_code()` 对单类的语义。
- **`accessors` / `enum_switch` 不直接依赖 `classpool`**：它们只吃 `&dyn Ctx`、`&UnitPlan`、`&mut SyntheticPlan`（ADR 0022 §11）；形状提取器本身在 `classpool::shapes`，pass 通过 `method_code` 拿 `CodeView`。
- 单元级 pass 链固定为 `passes（逐方法）→ prepare → enum_body → local_class → inits → emit`（ADR 0015 §11、ADR 0021 §7）。`enum_body`/`local_class` 不是 `PassId` 成员，不进 `--dump-after`。

### 3.3 公开 API

v0.1 的窄公开面不变（`diag` + `drive` 的入口/报告类型），新增一个批量入口与四类报告；`input`、`classpool`、`hierarchy`、`batch` 的实现细节全部 `pub(crate)`。

```rust
// lib.rs
pub mod diag;

mod analysis; mod batch; mod classfile; mod classpool; mod convert; mod drive;
mod emit; mod hierarchy; mod inits; mod input; mod ir; mod lambda; mod lift;
mod model; mod nest; mod passes; mod structure; mod types;

pub use diag::{
    Budget, DiagCode, DiagError, FallbackLevel, PassReport, PassStats, Stage, StructureStats,
};
pub use drive::{
    decompile, decompile_with, Artifact, DumpKind, DumpRequest, MethodReport, Options, Output,
    PassId, Report, Totals,
};
pub use batch::{decompile_unit, BatchOutput, CandidateReport, Summary, UnitVerdict};

// 单类：v0.1 语义与签名不变
pub fn decompile(bytes: &[u8]) -> Result<Output, DiagError>;
pub fn decompile_with(bytes: &[u8], opts: &Options) -> Result<Output, DiagError>;

// 批量：一次运行一个输入单元，负责写盘并返回有序写出列表
pub fn decompile_unit(input: &Path, opts: &Options) -> Result<BatchOutput, DiagError>;

// bin 的唯一入口：argv（不含程序名）→ 进程退出码；不泄漏 crate 内类型。
// `main` 只额外负责大栈 worker 与 panic 兜底（§7.2）。
pub fn run_cli(arguments: Vec<String>) -> u8;

impl BatchOutput {
    /// 批次退出码 `7 > 6 > 4 > 0`；与 CLI 同源，库消费者不必复刻。
    pub fn exit_code(&self) -> u8;
}

#[derive(Clone, Debug)]
pub struct Options {
    pub budget: Budget,
    pub dump: Option<DumpRequest>,
    pub out: Option<PathBuf>,        // 批次必填；单类忽略（单类 -o 仍由 CLI 处理）
    pub classpath: Vec<PathBuf>,     // -cp，CLI 顺序即优先级；默认空
}
impl Default for Options { /* Budget::default() + dump: None + out: None */ }

pub struct BatchOutput {
    pub candidates: Vec<CandidateReport>, // 候选类内部名字节序
    pub writes: Vec<String>,              // 相对 out、`/` 分隔、按写入计划顺序
    pub summary: Summary,                 // 与 stderr 的 summary 行同源
}

pub struct CandidateReport {
    pub class: String,             // 内部名（`/` 分隔）
    pub verdict: UnitVerdict,      // Output（有自己的 .java）/ Folded / Failed
    pub file: Option<String>,      // verdict != Failed 时的输出文件，相对 out
    pub failure: Option<DiagCode>, // Failed 的根因码
    pub degraded: Vec<DiagCode>,   // 命中的 warn 码，去重、按码字典序
    pub report: Option<Report>,    // v0.1 的逐方法报告；Failed 时 None
    pub dump: Option<Artifact>,    // Options.dump 的逐类产物；无 dump 请求或 Failed 时 None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitVerdict { Output, Folded, Failed }

pub struct Summary {
    pub candidates: u32, pub files: u32, pub failed: u32,
    pub skipped: u32, pub placeholders: u32, pub degraded: u32,
}
```

语义：

- `Err(DiagError)` 只表示**单元级/输出根预检/类级**失败：单元构建失败、`-cp` 无效、输出根不可写、单类的类级失败。方法级占位仍在 `Ok` 的 `diags` 里。
- `run_cli(Vec<String>) -> u8` 是 bin 的唯一入口：argv 不含程序名，返回进程退出码，不泄漏 crate 内类型；`main` 只额外加 panic 兜底与大栈 worker。`BatchOutput::exit_code()` 与 CLI 使用同一条 `7 > 6 > 4 > 0` 规则，避免库消费者复刻。
- `decompile_unit` **必须**给 `Options.out`；缺失是调用方违约（库层返回 `Err`，不是 CLI 的退出 2）。单类入口忽略 `out`。
- `Options.classpath` 是 §3.3 的勘误补漏：`decompile_unit(input, opts)` 没有第二个参数，`-cp` 只能挂在 `Options` 上；单类入口同样读它（未给 `-cp` 时输出与 v0.1 逐字节相同）。
- `decompile_unit` 与 CLI 共用同一条「临时文件 + rename」写盘路径与同一份写出计划（ADR 0024 §5）；`writes` 只含**成功写出**的文件，写失败不进列表（失败由 `CandidateReport.failure = Some(WriteFailed)` 与 `failed` 计数表达）。
- `summary` 的六个计数就是 ADR 0017 §3 的定义；CLI 只负责把它渲染成 stderr 末行，不另算一份。
- `Options.dump = Body` 在 `decompile_unit` 上生效：每个候选类的 dump 走同一个 `Report`/`Artifact` 面（ADR 0024 §4），不复制任何解析逻辑；结果落在 `CandidateReport.dump`（`Some(Artifact::Dump { .. })`，与单类入口逐字节同源）。批次**照常写盘**：dump 是附加产物，不替代输出树（ADR 0024 §5 的双跑与三形态依赖这一点）。CLI 的 `--dump` 仍只服务单类。
- `Report`/`Totals`/`MethodReport`/`PassId` 形状不变；`PassId::ALL` 扩到 14 个（附录 A）。
- `InputUnit`、`ClassSource`、`ClassPool`、`PoolView`、`TypeHierarchy`、`UnitPlan`、`SyntheticPlan` 都是 `pub(crate)`；**外部 harness**（`tests/`）走 `decompile_unit` 与 CLI，不直接拼装池。crate 内单测按模块边界测池（四态、LRU、预算、环/上限），用测试专用的最小 classfile 构造器与实现 `ClassSource` 的测试替身，不受此限。
- 新入口的名字若在实现期想改，只允许改 `batch` 里的四个类型名与一个函数名，且同一次提交更新本规格与 `docs/release`；不影响 `decompile*`。

### 3.4 生命周期

单类路径（v0.1 不变）：

```text
bytes → classfile::parse → lift → nest → structure → lambda → convert
     → types::coarse → passes → types::fine → prepare → inits → emit
```

单元路径（新增）：

```text
位置参数
  └─ input::sniff ──► InputKind（classfile / dir / jar）
       └─ input::build ──► InputUnit { 名字 → 条目索引, 跳过条目 + 单元级诊断 }
            └─ batch::roots ──► UnitPlan { 类 → 输出单元, 真实声明, holder, 形态档 }
                 └─ 逐输出单元：
                      ClassPool + PoolView{this, pool}
                        └─ drive 的单类流水线（this 走完整 classfile，兄弟类走池）
                             └─ prepare → enum_body → local_class → inits → emit
                                  └─ batch::write 有序计划 → 原子写
                                       └─ batch::mod summary / 退出码聚合
```

- 一个**输出单元**处理完（root 解析 → emit）即释放它的完整 `classfile` 与 `PoolCursor`；池只留剥掉 code 的元数据（ADR 0016 §2/§7）。
- 根选择在读任何类体之前完成：它只消费 `InnerClasses`/`EnclosingMethod`/flags 与 `$SwitchMap` holder 的形状判定（ADR 0022 §1）。
- 写入顺序 = 输出根内部名字节序（ADR 0024 §5）；独立回退类的原名以宿主名为前缀，天然宿主先于依赖。

### 3.5 classfile 适配器与版本门

沿用 v0.1 §3.6，补一条版本门的位置：

- 单元枚举阶段只解析到「常量池头部 + `this_class`」判身份；`major` 在枚举时就读（offset 6..8），用于「候选 vs 跳过」。
- 完整解析（建模、进 IR）前再校验一次 `major == 52`：批次里不符走 `UnsupportedVersion`（6），单类输入仍走 `InvalidClassfile`（3）。
- `classfile` 仍是 `cafebabe` 的唯一读点；`input`/`classpool` 只见 `model::ClassFile`。

## 4. IR 形状与不变量

**本章：delta。**规范源不变（v0.1 §4.1：IR-A/Region/IR-B/`Ctx`/`DiagCode`/`Budget`/dump 以 `src/ir/CONTRACT.md` 为准；`Unit`/`prepare`/`emit`/名字/渲染以 `src/emit/CONTRACT.md` 为准）。本节只列 v0.2 的**增量形状**，写全是为了让实现能一次对齐；形状的推理在对应 ADR。

### 4.1 必须落地的增量

**IR-A / `Ctx`**

- `Ctx` 的类级查询推广为带 `class` 参数、返回 owned 快照：`super_class(class)`、`interfaces(class)`、`class_flags(class)`、`field(class, …)`、`method(class, …)`、`ctor(class, …)`、`enclosing(class)`、`is_nested(class)`、`package_of(class)`；保留 `this_class`/`source_level`/`class_ref`（ADR 0016 §5）。
- 新增 `fn method_code(&self, owner, name, desc) -> CodeLookup`；`CodeLookup = Found(Arc<CodeView>) | NoCode | Unresolved(CodeUnresolved)`，`CodeUnresolved = ClassAbsent | ClassFailed(Failure) | MethodMissing | Budget(BudgetKind)`。**不得**用裸 `Option`（ADR 0016 §5）。
- `MethodInfo.code` 只为 `this` 填充；池返回的 `MethodInfo` 恒 `code: None`。

**IR-B**

- `ClassDecl` 增加：`kind: ClassKind`（`TopLevel` / `Member` / `Local` / `Anonymous` / `EnumConstantBody`）、`initializer: Option<Body>`（匿名类与常量体在 `super` 之后的残余语句）、`enum_constants: Vec<EnumConstantDecl>`（空表示非提升形态）、`standalone: bool`（独立回退标记）。
- `Body` 增加 `nested: Vec<ClassDecl>`（方法体里的局部类声明）。
- `ExprKind` 增加 `NewAnon { base, args, class }` 与 `Capture { index }`（或等价的 `ClassId` 引用）；`Capture` 的替换复用 lambda 的 captures 约定。
- `EnumConstantDecl { field: Arc<FieldInfo>, args: Vec<Expr>, body: Option<ClassDecl> }`。
- `MethodDecl` 增加 `accessor_marker: bool`：保留的合成访问器构造器（末位 marker 参数打印成 `Object`、调用点传 `null`），与 `enum_header` 互斥（ADR 0015 §7）。
- `Stmt::Switch` 的 `SwitchCase.keys: Vec<SwitchKey>`，`SwitchKey = Int(i32) | EnumConst(Arc<str>)`；不新增 `Stmt::EnumSwitch`。不变量从「key 唯一且升序」改成「key 唯一；int 组升序；enum 组按原 key 顺序；一个 switch 只用一种 key」（ADR 0022 §11）。
- 新增 `HostMethod { owner, name, desc }`、`CaptureBinding`、`CaptureSource`；`LambdaBody`/`ExprKind::Lambda` 携带 `HostMethod`（ADR 0020 §2）。

**中间契约（`model`）**

- `NestPlan` 保留；新增同层的 `SyntheticPlan`（每个 `access$` 方法的处置、`$deserializeLambda$` 丢弃、kept 形态要保留的 `$SwitchMap$` 字段、各 pass 认领的合成成员）与 `UnitPlan`（类 → 输出单元、是否真实声明、是否 holder、形态档）。
- `prepare` 的签名改为 `prepare(class, nest, synth, bodies)`；它只消费计划，不自己猜家族语义（ADR 0022 §7）。

**`diag`**

- `Stage` 增加 `Input` 与 `Pool`；枚举顺序定为 `Input, Classfile, Model, Lift, Nest, Structure, Lambda, Convert, Types, Pool, Pass, Inits, Emit`（`Pool` 在 `Pass` 前，因为类型求解与 pass 都会查池；顺序只影响 dump/调试显示）。
- `Budget` 增加 6 个输出单元级字段（§8）；新增 `PoolCursor`，每个输出单元新建一次、处理完即丢。
- `DiagCode` 增加 28 个码（§7.5），并删除从未发布的 `EnumConstantHostUnsupported`。

### 4.2 确定性硬规则（在 v0.1 §4.4 上扩展）

排序键只许 `start_pc`/`bci`/`slot`/`version`/`ValueId`/`BlockId`/`RegionId`/`LabelId`/`DiagCode` 字符串，**v0.2 增补**：内部名字节序、条目路径字节序、`-cp` 的 CLI 顺序、输出根内部名字节序、`(code, name)` 诊断排序。

- `HashMap` 的迭代顺序不得进入输出、诊断、写计划或 golden。
- 产品代码不读时钟；`zip` 的 entry 时间不得进入任何决策（因此不启用 `time` 特性）。
- 缓存淘汰（LRU）只影响重读成本，不影响任何输出（ADR 0016 §10）。
- 同一输入 + 同一 `-cp` 顺序 + 同一 commit → 逐字节同输出树、同 `writes` 列表、同 summary。

### 4.3 本规格的契约勘误

见**附录 C**（文件 / 位置 / 改动的唯一清单），随本规格同一提交落地。

## 5. 前端与算法

**本章：delta。**`lift`、`structure`、`lambda`、`convert`、`inits` 的算法与不变量**不变**（v0.1 §5.1/§5.3/§5.4/§5.5/§5.6/§5.10）；本节写 v0.2 新增与改变的六个面。

### 5.1 输入单元

- **一次运行一个输入单元**；`InputKind ∈ {Classfile, Dir, Jar}` 由内容嗅探决定（`is_dir()` → 目录；头部 `CAFEBABE` → classfile；尾部 EOCD → jar；都不匹配 = 3）。扩展名只用于报错文案；不加 `--as`。
- **类身份取 `this_class`**；条目路径只定位字节，不符记 warn `MisplacedClass`（含两个定位）并按 `this_class` 写出。
- **发现规则**：

| 候选 | 收 | 跳过 / 诊断 | 顺序 |
| --- | --- | --- | --- |
| 目录 | 递归收 `.class`，不跟随符号链接，不下降嵌套 jar | 其它文件不收、不复制、不诊断 | 规范化相对路径字节序 |
| jar / zip | 收 `.class` entry | 非 class entry 不收、不复制、不诊断 | entry 名字节序（不用物理顺序） |
| `META-INF/versions/**` | — | 整片忽略，单元级一条 warn `UnsupportedMultiRelease` | — |
| `module-info.class` / `package-info.class` | — | 按名跳过，各一条 warn `UnsupportedEntry` | — |
| `major != 52` | — | 逐类跳过，`UnsupportedVersion`（error）；单类输入沿用 `InvalidClassfile` + 3 | — |
| 空单元 | — | 输入错误 3 | — |

- **空单元 = 结构过滤后没有任何候选类**：空目录、只含 `module-info`/`package-info`/multi-release 条目、**只含 `$SwitchMap` holder**（ADR 0022 §1）都是 3。版本不符的条目**仍是候选**，全部不符走批次 6，不是 3。
- **顺序与同名**：排序键 = 内部名字节序，同名以定位串字节序破平；两条自称同一内部名时保留排序在前者，其余跳过并记 error `DuplicateClass`（报两个定位），批次继续。构建是三步：排序候选 → 逐条读头部取 `this_class` → 按身份建索引并解决冲突。
- **`-cp` 链**：解析顺序固定为「单元索引 → `-cp` 按 CLI 先后 → 到此为止」，不自动发现 JDK。`-cp` 惰性按名拼路径（目录 `<dir>/<内部名>.class`、jar entry `<内部名>.class`），命中即止，不枚举；单元静默覆盖 `-cp`；`-cp` 内同名不检测。
- **`-cp` 条目校验**（进任何逐类处理之前统一做）：必须存在，且是目录或尾部有 EOCD 的 jar/zip；**单个 `.class` 不接受**。任一无效 = 3。
- 单元级 vs 逐类失败的分界照 ADR 0014 §12：单元级 = 「这份输入根本不是我们理解的那个东西」，逐类 = 「输入是我们理解的，但其中某些类不可处理」。

### 5.2 类池

- 结构：`UnitSource`（单元索引）+ 每个 `-cp` 一个 `ClasspathSource` → `ClassPool` → `PoolView` → `&dyn Ctx`。**没有 JDK source**。
- **池里永远只有元数据**：所有条目是剥掉 `MethodInfo.code` 的 `Arc<ClassFile>`；当前 root 由驱动单独持有完整 classfile，经 `PoolView.this` 提供 code。兄弟类需要方法体时走 `method_code`，从同一来源重读、解析、取 `CodeView` 进 8 条 LRU。
- **四态**：`Loaded` / `Absent` / `Failed(Failure)` / `Unavailable(BudgetKind)`。`Absent`/`Failed` 进 run 级负缓存、不淘汰、不再打 IO 也不重复诊断；`Unavailable` 只做本输出单元的临时负缓存，单元结束即丢。
- **单元拥有的坏类不回退 `-cp`**（`Failed`）；`-cp` 先命中的坏字节不跳下一个条目（`Failed`）。`-cp` 的 `Failed` 每个输出单元每名字一条 warn（`ExternalClassInvalid`/`ExternalClassTooLarge`）；单元自有的失败由逐类诊断覆盖，池不重复报。
- **数组类名**（`[I`、`[Ljava/lang/String;`）一律 `Absent`，不查来源。
- **继承遍历**只经 `HierarchyWalker`：每步查 `super`/`interfaces`，visited 命中 → `HierarchyCycle`、节点数达上限 → `HierarchyTruncated`，缺失/失败按未知处理且不诊断。超限/成环只降级为「剩余祖先未知」，不升级为方法占位或类失败。
- **预算按输出单元**，不 per-run、不 per-method（§8）。

### 5.3 根选择与输出单元

- `Unit.root` = **最外层可还原类**：顶层输入时是它自己；**单类输入的成员嵌套类**仍是宿主壳（v0.1 行为，ADR 0011 §1）；批次里宿主存在则折叠进 `ClassDecl.inner`。
- 局部/匿名类不进 `inner`：局部类进宿主 `Body.nested`，匿名类进 `ExprKind::NewAnon`（或其类声明的 `initializer`）。
- **分类分三步，顺序固定**：先认 `SwitchMapHolder`（ADR 0022 §1：`ACC_SYNTHETIC`、超类 `Object`、无 `<init>`、字段全部 `$SwitchMap$*` `[I`）；再按 `InnerClasses` 自条目分成员/局部/匿名（ADR 0015 §3：`inner_name_index == 0` 匿名；否则 `outer_class_info_index == 0` 局部；否则成员）；最后在**进形态阶梯之前**认领枚举常量体（ADR 0021 §4：匿名自条目 + `EnclosingMethod` 指向 `ACC_ENUM` 类且 `method_index == 0` + 超类是该 enum + `<clinit>` 里有 `new <body>` 赋给 `ACC_ENUM` 字段 + 同单元），被认领的 body 不再进 §5.4 的阶梯。`$<n>` 编号永不作判据。
- **holder 的处置**：留在索引里（`<clinit>` 是还原的唯一事实源）、不是候选类、不是输出根、永不产出、不进任何汇总栏；单元里只有 holder → 3；单类输入恰好是 holder → v0.1 的 `EmitFailed`（5）。
- **单类输入的形态**：顶层 → 自己；成员 → 宿主壳；局部/匿名 → 无宿主，类级失败（5）。
- **批次的形态**：成员类宿主存在 → 折叠；宿主缺席 → `MissingHost`（成员）/ `LocalClassUnhosted`（局部匿名）（ADR 0015 §9、ADR 0027 §6）；宿主单元类级失败 → 随宿主失败、不单独写。
- **`UnitPlan`** 由 `batch::roots` 产出：类 → 输出单元、真实声明（含宿主壳）、holder、形态档；`prepare`/`accessors`/`local_class` 只消费它，不重新判定。

### 5.4 局部/匿名类：`local_class` pass

> 形态阶梯、插入点、捕获折叠、独立回退形态的完整口径见 ADR [0015](../adr/0015-output-unit-local-anon.md)；lambda 宿主按 ADR [0020](../adr/0020-lambda-body-host.md)；枚举常量体不进本阶梯（ADR [0021](../adr/0021-enum-constant-body.md)）。下面只写施工要点。

**分类与宿主**

- 分类只看 `InnerClasses` 自条目（§5.3）；宿主先信 `EnclosingMethod`，方法找不到时按确定性顺序扫宿主所有方法取第一个含目标类型 `new`/类型引用的方法。`method_index == 0` 时同时扫 `<init>` 与 `<clinit>`。
- 宿主方法与被内联类必须同单元、同包；跨包（非 javac 产物）→ 类级失败。宿主只在 `-cp` 里 → `LocalClassUnhosted`。
- **lambda 体宿主**：`EnclosingMethod` 指向 `lambda$...` 时查 `HostMethod → LambdaBody` 扁平映射（按 `invokedynamic` 的 `implMethod` 建，不解析名字）；未命中时用「宿主类内 + `ACC_SYNTHETIC` + 有 `Code` + 名字以 `lambda$` 开头」兜底。命中或不命中都走档 4，记 `LocalClassInLambda`。

**内联**

- 默认内联：局部类 → 宿主 `Body.nested`；匿名类 → `new Base(args) { … }`。
- 插入点：所有引用的**最低公共 block**，插在第一个引用之前；无引用时 `<init>` 在 `CtorCall` 之后、`<clinit>` 与普通方法在第一条语句之前；同 block 多类按依赖拓扑排序，成环则整体走独立回退。内联名 = `InnerClasses.inner_name`（缺失或非法标识符 → 独立回退或类级失败，不发明名字）。
- 匿名类形状：单使用点、单构造器、无 `this(...)` 委托才内联；`super(args)` 只留在 `new Base(args)`，其后的残余语句成为 `initializer`（不为空才输出块）；多接口或「超类 + 接口」→ 基类歧义，走独立回退。
- 捕获折叠：`<init>` 入口的 `this.<field> = <param>`（字段是 `final + synthetic`）配对全部调用点实参；可安全重复求值的来源（`this$k`、有效 final 局部、常量、`final` 字段、class literal）直接折叠；**快照来源**（可变字段、方法调用、可能抛异常的数组读、多调用点不一致）局部类保留合成字段/参数、匿名类插 `final` 快照局部，记 `CaptureDiverged`。

**独立回退类**（同包顶层，原名）

- 名字 = 原二进制名（`Outer$1` / `Outer$1Local`），`NameTable` 把整名当顶层简单名；包级可见；不改 visibility。
- 保留合成捕获字段与构造参数（描述符顺序）、`this$k` 字段（读改写为 `this.this$k`）；构造器先 `super`/`this`，捕获赋值搬到 `super` 之后；匿名类保留单个构造器、`super` 后的语句放构造器体（不用初始化块）；访问器构造器的 marker 参数类型改写为 `Object`、调用点传 `null`。
- 语法合法性：类体里有 Java 8 局部/匿名类不允许的 static 成员 → 独立回退；独立形态也非法（非静态成员类基类、带捕获局部类基类、非法标识符）→ `StandaloneIllegal`。传递提升：独立类的 `this$k`/基类指向被内联的局部/匿名类型时，链上被内联者也要提升；链上任一环非法 → 类级失败。

**形态阶梯**（ADR 0015 §8，按 ADR 0020 §4 / ADR 0021 §8 修订）

| 档 | 条件 | 输出 | 诊断 | 类级失败 | 退出码 |
| --- | --- | --- | --- | --- | --- |
| 0 内联干净 | 同单元同包、方法可结构化、无逃逸、捕获全折叠 | 宿主 `.java` | — | 否 | 0 |
| 1 内联 + 快照 | 捕获不可安全重复求值 | 宿主 `.java` | `CaptureDiverged`（warn） | 否 | 0 |
| 2 宿主方法失败 | 宿主方法不可结构化/占位 | 宿主 + 独立 `.java` | `LocalClassHostFailed`（warn） | 否 | 4（宿主占位） |
| 3 逃逸提升 | 局部/匿名类型出现在宿主类级签名或其他输出单元 | 独立 `.java` + 引用点改成命名类 | `LocalAnonEscaped`（warn） | 否 | 0 |
| 4 形态回退 | 无使用点/多使用点/多构造器/`this(...)`/基类歧义/lambda 宿主 | 独立 `.java` | `AnonymousShapeDiverged` / `LocalClassInLambda`（warn） | 否 | 0 |
| 5 类级失败 | 宿主缺席/跨包/宿主单元失败/独立形态非法 | 无输出 | `LocalClassUnhosted` / `StandaloneIllegal`（error） | 是 | 5 单类 / 6 批次 |
| 6 批次宿主缺席 | 成员类宿主不在批次输入里 | 无输出 | `MissingHost`（error） | 是 | 6 |

- 独立回退类本身仍按本表递归（它的方法里的局部/匿名类可以内联，也可以再回退）。
- 档 2 的 4 来自宿主方法占位；宿主方法本来就被丢弃（synthetic/accessor）而没有占位时，独立类是死代码，退出 0。
- 枚举常量体不走本表（§5.5）。

### 5.5 枚举常量体：`enum_body` pass

> 完整判定、提升谓词、失败口径见 ADR [0021](../adr/0021-enum-constant-body.md)。

- **触发**：输入单元里至少有一个可分类的 body。不带 body 的简单 enum 走 v0.1 的 `enum` 语法；不带 body 的复杂 enum 继续 `final class` 降级；带 body 的 enum **提升**为 `enum` 语法，无视它是否抽象/带构造实参/有额外静态初始化。
- **常量列表**：顺序 = `ACC_ENUM` 字段顺序；`NAME(args)`，有 body 时 `NAME(args) { … }`，**空 body 也打印 `{}`**；实参来自 `<clinit>` 的构造调用，去掉 `String` 名字与 `int` ordinal。
- **body**：按成员顺序渲染字段、实例初始化块、方法、成员内部类；不打印类级修饰符与构造器；`<init>` 里 `super` 之后的前导连续字段存储按 `inits` 上提，其余成 `initializer`；body 里声明的局部/匿名类按 §5.4 递归，宿主方法是 body 自己的方法。
- **提升谓词**（宽口径）：`<clinit>` 可反编译；摘除枚举机器码（`ACC_ENUM` 字段的构造调用、`$VALUES` 存储与其服务的临时量/`anewarray`/`aastore`/`$values()` 调用）；每个 `ACC_ENUM` 字段恰有一条机器码存储、owner 是 `E` 或已分类 body、名字与 ordinal 对上；余下语句按原顺序保留为 `static {}`；余下语句若引用被摘除的临时量/`$VALUES`/`$values` → 不提升。post-8 的 `$values()` lowering 与 javac 8 的数组组装同样按机器码处理。
- **构造器归整**：丢 `ACC_SYNTHETIC` 的 marker shim；源码构造器去掉描述符前导 `(String,int)`、丢 `super(Enum)`、`this(...)` 丢前两实参；`this(...)` 指向 shim（非 javac 形态）→ 类级失败。
- **失败码**：`EnumConstantBodyUnsupported`（宿主可写出但无法提升：body 缺席、`<clinit>` 不可反编译或不属于可识别机器码、余下语句依赖机器码、body 形态不可表达）、`EnumConstantBodyUnhosted`（body 在单元里但宿主不在）。被吸收的 body 按**已写出**计类级成功，不计 degraded、不进失败率分母。
- 提升后不输出 `$VALUES`/`$values()`/`values()`/`valueOf()`；`E` 与 body 在同一个顶层类，`access$` 按同一顶层类内联。

### 5.6 合成成员：`accessors` 与 `enum_switch`

> 完整形状匹配、失败阶梯、`SyntheticPlan` 见 ADR [0022](../adr/0022-cross-classfile-synthetic-members.md)。

**`accessors`**（`PassId::ALL` 中 `Coalesce` 之后、`EnumSwitch` 之前）

- 身份：`ACC_SYNTHETIC` + `ACC_STATIC` + 名字以 `access$` 开头；非合成、只是名字像的方法一律是普通方法，永不丢弃。
- 形状（在 `CodeView` 指令流上直接匹配，不把外部方法 lift 成 IR）：参数载入* + 一条成员访问（`get/putfield`、`get/putstatic`、`invoke*`）+ 返回*；无分支/异常处理器/第二条访问；被访问成员 owner == 访问器声明类；实例 receiver 是第 0 个参数；写访问器返回写入值。
- 内联条件：形状命中 + 调用方与声明类同一输出单元 + 被访问成员是同单元的**真实声明**（含宿主壳）+ 写访问器结果被丢弃。
- 不能内联但形状命中 → 保留调用 + 改名 helper `$access$NNN`（`$` + 原名，冲突时确定性递增），记 `AccessorKept`（degraded）；形状不命中或 owner 不可用/是桩 → 方法占位 `AccessorUnresolved`（4）。**绝不**放宽成员可见性、**绝不**在源码里保留 `access$NNN`。

**`enum_switch`**（紧随 `accessors`）

- 匹配 selector：`FieldGet{ H, $SwitchMap$*, [I] }[ Invoke{ recv: V, owner: E, "ordinal"()I } ]`。
- 还原条件：`H` 在池里 `Loaded` 且 `method_code(H, "<clinit>", "()V") == Found`；`<clinit>` 析出 `k → (E, C)`（允许每条赋值各包一层 `try/catch NoSuchFieldError`，允许组间 `goto`/`astore`/`return`）；每个被用到的 key 恰出现一次且映射同一常量、常量互不重复；每个常量所属类 == `E`；无 key 0；**且 `E` 在输出里是 `enum` 形态（简单或提升）**——`E` 是降级 `final class` 时 `case CONST:` 不可编译，按 ADR 0021 §10 方法级拒绝。
- 命中后 `SwitchCase.keys` 换成 `EnumConst(C)`、selector 换成 `V`，`default` 与 fallthrough 原样；多余的赋值忽略。还原只读 holder 的 `<clinit>`，不查 `E` 的字段顺序。
- 还原失败且 map 的声明类是本次运行写出的真实类 → 保留 int switch + 字段，记 `EnumSwitchKept`（degraded）；否则方法级 `EnumSwitchUnresolved`（4）。**绝不**输出 `1.$SwitchMap$...`、**绝不**输出 holder 类。
- `UnitPlan.simple_enums` 只是元数据近似，最终形态由 `emit` 按 lifted `<clinit>` 决定。所以 `local_class` 之后、`inits`/`emit` 之前还有一次**单元级校验**（`emit::refuse_degraded_enum_switches`，与 `close_references` 同模式）：遍历声明树（含 `inner`、`Stmt::LocalClass`、`NewAnon`、lambda body）里带 `EnumConst` key 的 `Stmt::Switch`，按 selector 的 `TypeRef::Class` 取 `E`；`E` 属于本单元且不打印成 `enum` 形态 → 方法占位 + `EnumSwitchUnresolved`；落在 `<clinit>`/`initializer` 里 → 类级 `EmitFailed`。两条路径都不得产出不可编译的 `case CONST:`。

**其余合成方法**

- `$deserializeLambda$`：维持丢弃 + `SugarDiverged`（javac 会按源码里的可序列化 lambda 重生成，手写声明硬冲突）。
- `$closeResource`：不认 TWR；major 52 不会出现；真遇到按普通 `private static` 方法处理（被引用就声明），不加诊断。
- `prepare` 的合成过滤从「按名字丢」改成「`SyntheticPlan` + 引用闭包」：任何保留下来的 body 引用本类未声明的成员 → 方法级 `Unrepresentable`，绝不输出悬空调用。

### 5.7 降级 enum 的 `$values()` 归一

> ADR [0025](../adr/0025-degraded-enum-values.md)。

- 只作用于 `EnumMode::Complex`：在 `prepare` 判定 Complex 之后、捕获 `static_init` 之前，把 `<clinit>` 里「目标为 synthetic `$VALUES`、右值为生成的 `$values()` 调用」的 store 右值替换为 `new E[]{ <ACC_ENUM 字段按 classfile 顺序> }`。
- `$VALUES` 与 store 保留；`$values` 继续被丢；`values()`/`valueOf()` 继续被丢、调用点仍方法级拒绝。javac 8 的数组组装形态不匹配，输出不变。
- 静默归一，不记 degraded、不新增 T2 计数。改写后仍有 `$values` 引用：`<clinit>` 里 → 类级 `EmitFailed`；普通方法/构造器里 → 方法级 `Unrepresentable`。

### 5.8 类型与继承

> 完整证据序、三值判定、公共上界、可打印性见 ADR [0023](../adr/0023-inheritance-type-boundary.md)。

- **合并点（三元/phi）**：绝不取某一支的类型。顺序为：两支相同 → 用它；一支 `Unknown`（典型 `null`）→ 用另一支；合并临时量/被赋值局部的 `TypeVar` 已解、非 `Unknown`/`void`、非 `Object` → 用它；合并类型是 `Object`/`Unknown` 且两支都是 `TypeRef::Class` → 公共上界；其余 → 保留合并类型，无则 `Object`。原始类型同样按合并点的 `int` 走，不截窄。`passes::ternary` 给 Ternary 一个**独立** `TypeVar`，不写回被赋值的源码变量。
- **子类型判定**：`Verdict ∈ {Yes, No, Unknown}`；快路径（`from == to`、`to == Object`、`from == this` 且 `to` 是直接父类/接口、`Object → 非 Object` 为 `No`、数组只对 `Object` 为 `Yes`）不查池；其余取祖先集合（含自身）：命中 `Yes`，`complete && 未命中` `No`，否则 `Unknown`。`needs_cast` 只在 `Yes` 时省略 cast；`checkcast` 一律保留。
- **公共上界**：仅在合并类型是 `Object`/`Unknown` 且两支类型不同时；取祖先集合交集 → **可打印性过滤**（public 顶层 / 同包顶层 / 按 `enclosing` 链可访问；匿名不可打印；`Object` 恒可打印）→ 极小化（类优先、多个极小接口按内部名字节序取最小）；不可证/无候选 → 保留合并类型。祖先集合 `complete == false` 一律不细化。
- **`TypeHierarchy`** 门面按输出单元构建，暴露 `is_subtype`/`common_supertype`/`printable`；缓存祖先集合（`BTreeSet` + `complete`），淘汰只影响成本。不新增 `Budget` 字段；截断/成环复用 `HierarchyTruncated`/`HierarchyCycle`。
- 明确不做：窄原始、装箱门、数组协变、`@Override`、`MethodParameters`、泛型实参推断、成员重解析（ADR 0023 §9）。

### 5.9 其余前端

**不变**，按 v0.1 §5 与两份 `CONTRACT.md` 执行。只有三处 v0.2 触点：

1. `nest` 不再拒绝 `access$`/`$SwitchMap` 引用（这两类引用由 §5.6 的两个 pass 决定还原/保留/拒绝）；只有「引用未被消费」才出方法级 error。
2. `passes::pipeline` 增加方法级拒绝通道：某个 pass 返回 `Err(DiagError)` 时停止后续 pass，驱动用现有 `stub_method` 落占位（构造器走 `ctor_stub`）。
3. `prepare` 的合成过滤与两次名字解析按 §5.6 的 `SyntheticPlan` 与 §6 的渲染规则更新；`NameTable` 把独立回退类的 `$` 名当扁平顶层简单名。

## 6. 输出层：类级规则

**本章：重写。**

- **一个最外层类一个 `.java`**：包目录由 `Unit.package` 决定（点分 → 路径，默认包写在 `-o` 根），文件名 = 根类简单名 + `.java`；**独立回退类**是独立的输出单元，文件名 = 原二进制名 + `.java`，同包。`inner` 递归承载成员类。
- **不为输入单元建子目录**：`-o` 是唯一输出根，`fx.jar` 不会产出 `out/fx/…`。
- **`-o` 的覆盖策略**：已存在的普通 `.java` 覆盖；**不清理**上一次运行留下的其它文件（陈旧文件保留，不删除、不改名——目录不是清单，清单就是「一文件一顶层类」）；本次 run 内两个输出单元落到同一目标路径（文件系统归一后，含大小写不敏感与 Unicode 归一）→ 后者 `WriteFailed`、保留先写者、批次 7（ADR 0019 §7）。
- **成员的渲染**：成员顺序 = classfile 顺序；修饰符显式；简单 enum / **提升 enum** / 复杂 enum 降级；`@interface` 空元素集；注解零输出；`TYPE_USE` 与 diamond 不还原。
- **enum 提升形态**：`enum E { A(args) { … }, B; … }`；常量体只渲染类体（不带 header/名字/修饰符/构造器）；`static {}` 在常量与字段之后、方法之前；空 body 打印 `{}`。
- **独立回退类**：按 §5.4 的固定形态渲染；`this$k` 读改写为 `this.this$k`；访问器 helper 名为 `$access$NNN`。
- **访问器内联**：写成 `recv.field` / `recv.method(args)` / `owner.field`（静态）；不产生新的中间变量，不回放宽可见性。
- **`$SwitchMap`**：还原后只出现 `switch (e) { case CONST: … }`（case 用简单名，JLS 不允许限定）；kept 形态保留 int switch 与自类 map 字段。
- **import**：不 import `java.lang.*`、同包、本类及嵌套类；其余单类型 import；简单名分桶冲突 → 整桶 FQN；无 `import static`、无通配符；按 FQN 字典序。
- **`$` 名**：优先 `Ctx::enclosing`/`InnerClasses`；无信息时按 `$` 启发式，每段须合法标识符；独立回退类不拆 `$`。
- **格式**：UTF-8 无 BOM、LF、4 空格、K&R、不折行、文件末尾单 LF。
- **方法级失败** → 占位体 `throw new UnsupportedOperationException("kurisu: <DiagCode>");`；构造器占位体保留 `CtorCall`；类级失败 → 无输出。
- **未解析类**：按 `ClassRef` 打印 FQN，不触发新查询，不打印 `@Override`；不新增 import 推断。
- 其余类级规则（默认包跨包引用、非法成员/类型名、修饰符矛盾、Java 9+ 接口私有方法、根类 synthetic、无法形成合法编译单元 → 类级 `EmitFailed`）不变（v0.1 §6）。

## 7. CLI、诊断与退出码

**本章：重写。**

### 7.1 用法

```text
kurisu [OPTIONS] <INPUT>

Arguments:
  <INPUT>                  Java 8 class file (major 52), directory, or jar/zip

Options:
  -o, --out <DIR>          Write <DIR>/<package path>/<Root>.java; create dirs, overwrite
      --dump <KIND>        cfg|values|region|body; write dump to stdout (single class only)
      --dump-after <PASS>  only with --dump=body; one of the PASSES names
  -cp, --classpath <PATH>  Resolution path; repeatable; one path per occurrence
      --struct-limit <N>   test-only; overrides max_struct_depth (not in --help)
  -h, --help               Print help, exit 0
  -V, --version            Print version, exit 0
```

- 恰好一个位置参数；支持 `--` 结束选项；不读 stdin；不接受多个输入。
- `--help`/`--version` 短路：不要求输入，忽略其它参数，退出 0；`--version` 输出 `kurisu 0.2.0`。
- `-cp` 只接受 `-cp <path>`、`--classpath <path>`、`--classpath=<path>`；**每次一个路径**，不做 `:`/`;` 切分（分隔符随平台变）。缺值或空串 = 2。
- 输入识别按内容（§5.1）；扩展名只用于报错文案；不加 `--as`、不加 `--host-shell`。
- 目录/jar：**必须**给 `-o`；与 `--dump` 同用 = 2。单类：无 `-o` 写 stdout，保持 v0.1。
- `--dump` 与 `-o` 互斥；`--dump-after` 只与 `--dump=body` 合法；`--struct-limit` 同 v0.1。

### 7.2 行为矩阵

**单类输入**（v0.1 语义不变）：

| 场景 | stdout | 文件 | 退出码 |
| --- | --- | --- | --- |
| 成功，无 `-o`，无 dump | 源码 | — | 0 |
| 成功，`-o DIR` | 空 | `<DIR>/<pkg>/<Root>.java` | 0 |
| 成功，`--dump` | dump | — | 0 |
| 部分方法占位（有无 `-o` 同理） | 源码/dump | 源码（含占位体） | 4 |
| 类级失败 | 空 | 不写 | 5 |
| 输入/版本错误、非 52 | 空 | 不写 | 3 |
| 写失败 | 空 | 不写（或旧文件保留） | 3 |
| 用法错误 | 空 | 不写 | 2 |
| panic 兜底 | 空 | 不写 | 5 |

**目录/jar 输入**（批次）：

| 场景 | stdout | 文件 | 退出码 |
| --- | --- | --- | --- |
| 完成（允许 warn / degraded / 独立回退 / 重复条目丢弃） | 空 | 输出树 | 0 |
| 完成，至少一个写出的类含方法占位 | 空 | 输出树 | 4 |
| 完成，至少一个候选类没有任何输出 | 空 | 输出树（不完整） | 6 |
| 完成，至少一个输出文件/包目录写失败 | 空 | 部分输出树 | 7 |
| 单元级失败（读不到/不是 class、目录、zip/目录不可读/zip 损坏/空单元/`-cp` 无效/输出根预检失败） | 空 | **不写任何文件** | 3 |
| 用法错误（未知选项/缺 `-o`/`--dump` 同用/`-o` 指向文件/`-cp` 缺值） | 空 | 不写 | 2 |
| 未隔离阶段 panic（单元构建、输出根预检、汇总） | 空 | 视阶段 | 5 |

- **优先级**：批次完成后 `7 > 6 > 4 > 0`。3 提前中止，不与其它结果并存；2 在处理前。
- **退出码按产物结果，不按诊断电平**：`DuplicateClass` 是 error 但保留项已写出 → 0；`MisplacedClass` 是 warn 且按 `this_class` 写出 → 0；`UnsupportedVersion`/`InvalidClassfile`/`MissingHost`/`LocalClassUnhosted`/`StandaloneIllegal`/`EnumConstantBody*`/`EntryUnreadable`/`InternalPanic` 让候选无输出 → 6。
- **5 的类级失败是单类专属**：目录/jar 下一个文件都没写出也走 6（输入单元已被理解，只是每个类都没产出）；5 在批次只表示未隔离阶段的 panic。
- **3 只在处理前中止**：输出根 `-o` 在逐类处理前创建/验证，失败是 3；处理中某个包目录或文件写失败是 7，即使本次实际写出 0 个文件也不改判。
- 批次模式**总是**打印 summary（即使全 0 失败）；单类不打印；3 与 2 不打印。
- 目录/jar 的 stdout 始终为空；诊断与 summary 只写 stderr；不引入 `--summary`/`--stats`/`summary.txt`。

### 7.3 用法错误

stderr：

```text
kurisu: <message>
Try 'kurisu --help' for more information.
```

退出 2。触发：未知 flag、缺输入、多余位置参数、`--dump` 重复、未知 kind、未知 pass、`--dump-after` 缺少 `--dump=body`、`--dump` + `-o`、`--struct-limit` 非十进制非负整数、`--out` 存在但不是目录、目录/jar 缺 `-o`、目录/jar + `--dump`、`-cp` 缺值或空串。

### 7.4 诊断与汇总行

方法级/类级诊断行沿用 v0.1 §7.4 的形状：

```text
<severity>[<DiagCode>] <stage> <name><desc> bci=<n> block=<b#>: <message>
```

- 缺失定位写 `bci=-`、`block=-`；类级与单元级诊断用类名/条目定位；`message` 不进 golden。
- 排序：**单元级诊断先于逐类诊断**；逐类按候选类内部名字节序流式输出，类内按 v0.1 的 `(方法声明顺序, bci, DiagCode)`。
- **失败按根因报一行**：宿主类级失败只报宿主自己的 error，随宿主失败的成员/局部/匿名类计入 `failed` 但不再逐个打诊断；`MissingHost`/`LocalClassUnhosted` 是各自独立的根因，仍每类一行；写失败只在失败的目标文件上报 `WriteFailed`。
- 处理顺序保证宿主先于依赖类（写入计划按输出根内部名字节序，独立回退名以宿主名为前缀）；宿主写失败后依赖类不再写出。
- 批次 stderr 末行固定：

```text
kurisu: summary: candidates=<n> files=<n> failed=<n> skipped=<n> placeholders=<n> degraded=<n>
```

- summary 只写 stderr，不写 stdout、不写文件；计数定义见 ADR 0017 §3：`candidates` 含版本不符/损坏/`MissingHost`/级联失败，`skipped` 含 `module-info`/`package-info`/重复条目（multi-release 不进枚举、不计 `skipped`），holder 不进任何一栏，`failed` 含写失败，`degraded` 只数已写出且按类去重，`placeholders` 只数已写出源码。
- stderr 不含时间戳、颜色、进度条，也不自动拼输入文件的绝对路径。

### 7.5 退出码与 `DiagCode` 归属

| 码 | 含义 | stdout/文件 |
| --- | --- | --- |
| 0 | 全部候选完成（允许 warn/degraded/独立回退） | 源码、dump 或输出树 |
| 2 | 用法错误 | 空 |
| 3 | 单元级/输入/版本/输出根预检失败；处理前中止 | 空 |
| 4 | 完成，但至少一个写出的方法占位 | 源码/dump/输出树（含占位体） |
| 5 | 单类类级失败；或未隔离阶段的 panic | 空 |
| 6 | 批次完成，但至少一个候选类无任何输出 | 输出树（不完整） |
| 7 | 批次完成，但至少一个输出文件/包目录写失败 | 部分输出树 |

**码表**（v0.1 的 23 个 + v0.2 的 28 个；`EnumConstantHostUnsupported` 已由 ADR 0021 §6 删除，从未发布）：

| `DiagCode` | stage | 严重度 | 退出码 | 归属 |
| --- | --- | --- | --- | --- |
| `InvalidClassfile` | Classfile | error | 3 单类 / 6 批次 | v0.1 |
| `UnsupportedBytecode` | Lift | error | 4 | v0.1 |
| `StructIrreducible` | Structure | warn | 0 | v0.1 |
| `StructDepthExceeded` | Structure | warn | 0 | v0.1 |
| `StructTargetInterior` | Structure | warn | 0 | v0.1 |
| `StructJumpIntoLoop` | Structure | warn | 0 | v0.1 |
| `TryOverlap` | Structure | error | 4 | v0.1 |
| `SyncUnpaired` | Pass | error | 4 | v0.1 |
| `CopyBudgetExceeded` | Structure | warn | 0 | v0.1 |
| `CopyRejected` | Structure | warn | 0 | v0.1 |
| `MethodTooLarge` | Structure | error | 4 | v0.1 |
| `StructVisitExceeded` | Structure | warn | 0 | v0.1 |
| `StructWorkExceeded` | Structure | warn | 0 | v0.1 |
| `StructDispatchUnsound` | Structure | error | 4 | v0.1 |
| `TypeSolveDiverged` | Types | warn | 0（连带方法失败才 4） | v0.1 |
| `DropFrame` | Lift | warn | 0 | v0.1 |
| `CoalesceFailed` | Pass | warn | 0 | v0.1 |
| `NestUnresolved` | Nest/Emit | error | 4 | v0.1 |
| `TypeWidened` | Types | warn | 0 | v0.1 |
| `SugarDiverged` | Pass/Emit | warn | 0 | v0.1 |
| `Unrepresentable` | Lift/Convert/Pass/Emit | error | 4 | v0.1 |
| `CtorUnrepresentable` | Inits/Emit | error | 5 单类 / 6 批次 | v0.1 |
| `EmitFailed` | Emit | error | 4 方法级 / 5 单类 / 6 批次 | v0.1 |
| `MisplacedClass` | Input | warn | 0 | 0014/0017 |
| `DuplicateClass` | Input | error | 0 | 0014/0017 |
| `UnsupportedMultiRelease` | Input | warn | 0 | 0014/0017 |
| `UnsupportedEntry` | Input | warn | 0 | 0014/0017 |
| `UnsupportedVersion` | Input | error | 6 | 0014/0017 |
| `MissingHost` | Input | error | 6 | 0014/0015/0017 |
| `EntryUnreadable` | Input | error | 6 | 0017 |
| `WriteFailed` | Input | error | 7 | 0017/0019 |
| `InternalPanic` | Input | error | 6 | 0017 |
| `LocalClassUnhosted` | Emit | error | 5 单类 / 6 批次 | 0015/0027 |
| `StandaloneIllegal` | Emit | error | 5 单类 / 6 批次 | 0015 |
| `EnumConstantBodyUnsupported` | Emit | error | 5 单类 / 6 批次 | 0021 |
| `EnumConstantBodyUnhosted` | Emit | error | 5 单类 / 6 批次 | 0021 |
| `ExternalClassInvalid` | Pool | warn | 0 | 0016 |
| `ExternalClassTooLarge` | Pool | warn | 0 | 0016 |
| `PoolLoadExceeded` | Pool | warn | 0 | 0016 |
| `PoolCodeFetchExceeded` | Pool | warn | 0 | 0016 |
| `HierarchyTruncated` | Pool | warn | 0 | 0016 |
| `HierarchyCycle` | Pool | warn | 0 | 0016 |
| `LocalClassHostFailed` | Pass | warn | 0（宿主占位 4） | 0015 |
| `LocalAnonEscaped` | Pass | warn | 0 | 0015 |
| `AnonymousShapeDiverged` | Pass | warn | 0 | 0015 |
| `LocalClassInLambda` | Pass | warn | 0 | 0020 |
| `CaptureDiverged` | Pass | warn | 0 | 0015 |
| `AccessorKept` | Pass | warn | 0 | 0022 |
| `EnumSwitchKept` | Pass | warn | 0 | 0022 |
| `AccessorUnresolved` | Pass | error | 4 | 0022 |
| `EnumSwitchUnresolved` | Pass | error | 4 | 0022 |

- 退出 4 的判定：`Output.diags` 里存在「退出码 4」的 error 级诊断；只有 warn → 0。
- 退出 5 的判定：单类 `decompile*` 返回 `Err` 且 code 为 `EmitFailed`/`CtorUnrepresentable`/`LocalClassUnhosted`/`StandaloneIllegal`/`EnumConstantBody*`，或 panic 兜底。
- 一个阈值一个码（ADR 0005 先例）；kept 形态与 `CaptureDiverged` 只记 degraded，不进失败率分母。
- 新增码必须同时更新附录 C 的契约勘误与本节表；本规格不重定义 v0.1 的 23 个码。

### 7.6 dump

- CLI `--dump=cfg|values|region|body` 只服务**单类输入**（目录/jar + `--dump` = 2）；格式以契约 §8 为准，`--dump-after` 只与 body 同用。
- 批次的逐类 dump 只经库入口（`decompile_unit` + `Options.dump`），CLI 不暴露；`tests/golden/units/<Unit>/body/` 由它生成（ADR 0024 §4）。
- enum case 的 dump 词法按实测口径：int 组打十进制（`case 7:`），enum 组打常量简单名（`case RED:`）；一个 switch 只用一种 key。实现勘误登记于 [#61](https://github.com/sodekim/kurisu/issues/61)：早期 ADR 0022 §11 的 `i:<n>` 写法未采用，改为本条实测词法，不是静默改口。
- dump 不带诊断文案；stderr 仍输出诊断；dump 以单个 LF 结尾；T1 只比 `--dump=body` 与 `.java`。

## 8. 预算与回退

**本章：delta。**方法级预算（`max_blocks_per_method`、`max_struct_depth`、visit/work、`max_copy_blocks`/`max_split_rounds`、`max_type_rounds`、`max_sugar_rounds`、`max_inline_cost`、`max_lambda_depth`）的常数与语义**不变**，以 ADR 0005 为唯一来源；本节只加**输出单元级**的池预算。

- 纯计数、不读时钟；`PoolCursor` 每个输出单元新建一次、处理完即丢；总成本 = 输出单元数 × 单元预算，线性可控。
- 预算按输出单元而不是 per-run（靠前的单元不能吃掉靠后的），也不是 per-method（继承/类型信息跨方法共用）。

| 字段 | 默认值 | 计量 | 作用域 | 耗尽/超限 | 码 |
| --- | --- | --- | --- | --- | --- |
| `max_external_class_loads` | 2048 | `-cp` 来源首次解析的类数（缓存/负缓存命中不计） | 每输出单元 | 新查找 → `Unavailable` | `PoolLoadExceeded`（warn） |
| `max_sibling_code_fetches` | 256 | 经池取 code 的查询次数（`owner != this`，缓存命中也计） | 每输出单元 | → `Unavailable` | `PoolCodeFetchExceeded`（warn） |
| `max_external_class_bytes` | 16 MiB | 单个 `-cp` entry 解压后字节数 | 每条 | → `Failed(TooLarge)` | `ExternalClassTooLarge`（warn） |
| `max_hierarchy_nodes` | 256 | 一次 `HierarchyWalker` 访问的节点数 | 每查询 | 停止遍历 | `HierarchyTruncated`（warn） |
| `meta_cache_capacity` | 4096 | `Loaded` 元数据条目数 | run | LRU 淘汰 | — |
| `code_cache_capacity` | 8 | `CodeView` 条目数 | run | LRU 淘汰 | — |

- 单元来源（输入单元自己的类）不计 `max_external_class_loads`，仍占 `meta_cache_capacity`；`max_external_class_bytes` 只对 `-cp` 生效，输入本身不设字节门。
- `Failed` 不消耗 load 预算；`Absent` 负缓存命中免费；`Unavailable` 不写 run 级负缓存。
- 预算耗尽时调用方看到 `Unavailable`：需要该数据的变换按方法级 error 处理（§5.6），否则只是元数据未知、少一点糖，不占位。
- **回退链**不变：E 结构化逃逸（不计回退）→ D 有界复制 → S dispatcher → 占位体；D/S 与占位仍按 v0.1 口径计数。v0.2 新增的 degraded（独立回退、kept 形态、`CaptureDiverged`）**不进失败率分母**，单独记 `degraded`。
- 统计：`StructureStats.reasons`/`PassStats` 不变；新增码进 T2 的 `[diag_codes]` 与 `[degraded_codes]`；`[timing]` 只记单元级 `total_ms`/`peak_rss_kb`。
- 常数是起点：T2 出现真实降级再调，改常数走普通提交、不改 ADR。

## 9. 验证与回归

**本章：重写。**

### 9.1 四层

| 层 | v0.2 范围 | 何时跑 | 门 |
| --- | --- | --- | --- |
| **T0** | v0.1 的 47 条单类 case 原样 + 40 条跨 classfile 单元 case（21 正例 / 19 负例；P20 `InnerSuper` 在 [ADR 0012 §7](../adr/0012-constructor-initialization.md) 修订后补入，P21 `CompareWide` 随 [ADR 0028](../adr/0028-cmp-sign-folded-into-branch.md) 补入） | CI，硬门 | 退出码、诊断多重集、summary 形状、整树重编译、`B\|` 行为 diff；`semantic_fail == 0` |
| **T1** | v0.1 单类 golden 原样 + `tests/golden/units/<Unit>/{out,body}` | CI，硬门 | 三形态逐字节一致、库双跑一致、有序写出列表一致、字节一致 |
| **T2** | 10 个自足输入单元（5 jar + 5 边缘变体） | 本地/发布前 | 单元级恒等式、`failed`/`class_failures` ≤、三条率 ≤、无 panic、单元双跑一致 |
| **T3** | 抽样对比 CFR/Procyon/Vineflower | 手动/发布前 | 只出报告，不设门 |

### 9.2 T0

- 清单：`tests/fixtures/manifest.toml` 升 `schema = 2`；v0.1 的 `[[case]]` **原样保留**，新增 `[[unit]]`（ADR [0027](../adr/0027-t0-cross-classfile-fixtures.md) 是声明面的规范源）。runner：v0.1 `tests/t0.rs` 不动，新增 `tests/t0_units.rs`；物化/编译/打包/树走查在 `tests/support/units.rs`（与 T1 共用）。
- 探针：放 `tests/fixtures/probes/<Unit>.java`，编译到独立 classes 目录，只作 `main` 与观察者，**永不反编译**；只经方法调用观察，不读 `static final` 常量（编译期内联会掩盖差异）。
- 断言顺序固定：CLI 退出码 → stdout 空 → 诊断多重集 → `outputs`（若声明）→ summary 行 → 重编译门。

| 退出 | 断言 |
| --- | --- |
| 0 / 4 | 退出码；stdout 空；诊断多重集；summary（格式 + 声明时的取值）；**整树重编译**；ADR 0019 §4 三条后置断言；声明 `stdout` 时比 `B\|` 序列 |
| 6 / 7 | 退出码；stdout 空；诊断多重集；summary；`outputs` 精确集合；**不重编译** |
| 3 | 退出码；stdout 空；**无 summary**；诊断多重集（只有中止的那一条 `error`，不保留已收集的条目 warn；中止消息点名被跳过的条目，ADR 0017 §4）；输出树为空或不存在；不重编译 |
| 2 | 退出码；stdout 空；**无 summary**；不重编译 |

**重编译门**（契约位逐条满足，ADR 0019 §2）：

```text
javac -encoding UTF-8 -source 8 -target 8 -proc:none -implicit:none \
      -sourcepath <空目录> -d <全新 class 目录> -cp <本次运行的 -cp 原样> @<sources.args>
```

- `-cp` 用本次运行给 kurisu 的 `-cp` 原样（`classpath = "unit"`）；`classpath = "none"` 的用例把 `lib/` **只**放进重编译 `-cp`，制造缺失类降级（ADR 0027 §2）。

1. `javac` 退出 0（失败附 stderr 末尾若干行，`-J-Duser.language=en`）。
2. 每个输出 `.java` 的顶层类在 `-d` 下有对应 `.class`。
3. 每个独立回退类（文件名简单名含 `$`）的 `.class` **没有 `EnclosingMethod`**，且 `SourceFile` 指向自己的 `.java`。
4. 声明 `main`/`stdout` 的 fixture：运行时 `-cp` = 重编译 class 目录 + `lib` + 探针目录，退出 0，`B|` 序列与 `stdout` 文件逐行相等。
5. 纯库 fixture（无入口）：只做 1–3。

- `javac`/`java` 命令行里都不得出现输入单元路径；只对完整树（0/4）做重编译与运行。
- 源文件集合 = `-o` 下全部 `.java`，一个不少、一个不多；参数顺序按相对路径字节序。
- **矩阵**（名单以 ADR 0027 §6 为准，此处是施工核对清单）：

| # | 用例 | via · cp | exit | 覆盖要点 |
| --- | --- | --- | --- | --- |
| P1 | FoldLocal | dir · unit | 0 | 方法内局部类捕获参数 + 私有字段，宿主折叠 |
| P2 | FoldAnon | dir · unit | 0 | 匿名类继承带构造实参的基类 + 实例初始化块 + `this$0` |
| P3 | FoldMember | dir · unit | 0 | 成员嵌套类完整宿主（实例 + 静态），全部折叠 |
| P4 | AccessorInline | dir · unit | 0 | `access$` 内联，输出无 `access$` |
| P5 | AccessorKept | dir · unit | 0 | lambda 体匿名类读宿主私有字段 → 独立回退 + `$access$NNN`；degraded=1；identity 组 |
| P6 | EnumSwitchCross | dir · unit | 0 | 跨类 enum switch 还原；holder 不产出、不计 skipped |
| P7 | EnumBodySwitch | dir · unit | 0 | 常量体提升 + 跨类 switch 同现 |
| P8 | LocalInLambda | dir · unit | 0 | lambda 体局部类 → 独立回退；degraded=1 |
| P9 | CaptureUnused | dir · unit | 0 | 未实例化局部类保留 `val$a`；实测 `CaptureDiverged` + `AnonymousShapeDiverged`，degraded=2 |
| P10 | CpExternal | dir · unit | 0 | `-cp` 元数据可见：三元公共上界取外部祖先 |
| P11 | CpExternal（同 unit） | dir · none | 0 | 去掉 `-cp` 后缺失类降级仍整树重编译、行为一致 |
| P12 | JarTree | jar · unit | 0 | 多顶层 + 成员/局部/匿名折叠 + 独立回退 + 外部依赖；重编译主场 |
| P13 | Placeholder | dir · unit | 4 | 方法占位、树完整、重编译通过 |
| P14 | DupEntry | dir · unit | 0 | `DuplicateClass`、保留排序在前者、其余计 skipped |
| P15 | Misplaced | dir · unit | 0 | `MisplacedClass`、按 `this_class` 写出 |
| P16 | MultiRelease | dir · unit | 0 | `UnsupportedMultiRelease`，整片忽略 |
| P17 | UnsupportedEntry | dir · unit | 0 | `module-info`/`package-info` 按名跳过各一条 |
| P18 | ExtraEntries | dir · unit | 0 | 非 class 噪声不改变输出；T0-only，显式声明 `outputs` |
| P19 | EnumSwitchDegraded | dir · unit | 4 | 降级 enum 的两个 `case CONST:` 都退占位（`EnumSwitchUnresolved` ×2）；树完整、重编译、行为一致 |
| N1 | NoSuchPath | `{work}/missing` | 3 | 无 summary、无产物 |
| N2 | EmptyUnit | unit + `omit_all` | 3 | 空单元 |
| N3 | BadZip | jar + `corrupt_zip` | 3 | 坏 zip |
| N4 | CpInvalid | `-cp {work}/missing-deps` | 3 | `-cp` 不存在 |
| N5 | CpIsFile | `-cp …/FoldLocal.class` | 3 | 单 `.class` 不作条目 |
| N6 | OutRootFail | `prepare` 阻塞 `-o` | 3 | 输出根预检失败 |
| N7 | OnlySynthetic | 全部 `relocate` 成 `module-info` | 3 | 结构过滤后零候选 |
| N8 | OnlyHolder | `omit` 掉除 holder 外全部 | 3 | holder-only 单元 |
| N9 | MissingHostMember | `omit` 宿主，留成员类 | 6 | `MissingHost`、`outputs = []` |
| N10 | MissingHostLocal | `omit` 宿主，留局部类 | 6 | `LocalClassUnhosted` |
| N11 | Version53 | `patch_major` | 6 | `UnsupportedVersion`，其余照写 |
| N12 | Truncated | `truncate` | 6 | `InvalidClassfile`，其余照写 |
| N13 | Cascade | 宿主类级失败 + 成员类 | 6 | 只有宿主一行根因诊断 |
| N14 | AllVersion53 | 全部 `patch_major` | 6 | 不是 3 |
| N15 | WriteDirSquat | 目标 `.java` 被目录占位 | 7 | `WriteFailed`、无产物 |
| N16 | DirNoOut | `out = false` | 2 | 目录缺 `-o` |
| N17 | DirDump | `-o` + `--dump=body` | 2 | 批次与 dump 互斥 |
| N18 | CpNoValue | `-cp` 缺值 | 2 | 用法错误 |

- **病态输入一律由 javac 8 产物派生**：`[unit.mutate]` 的 `omit`/`omit_all`/`duplicate`/`relocate`/`patch_major`/`truncate`/`corrupt_zip`，顺序固定；仓库不签入任何 `.class`。
- 诊断锁 `severity[Code]` 多重集（不锁 stage/subject/message/行序）；summary 未声明时只锁行形，取值由实现期首跑填齐并评审；跨类顺序与 subject 由批次聚合层的结构化诊断单测断言。
- **不进 T0 矩阵**：平台敏感的目标符号链接写失败、大小写/Unicode 归一冲突（CI 只有 Linux）；构造脆弱或与占位门重复的 `EnumSwitchUnresolved`/`AccessorUnresolved`/`StandaloneIllegal` 负例。

### 9.3 T1

- 布局：`tests/golden/units/<Unit>/{out,body}`（ADR [0024](../adr/0024-t1-unit-golden.md)）。`out/` 是字面输出树（递归文件集完全相等 + 原始字节相等，UTF-8 无 BOM、LF、单尾 LF）；`body/<internal-name>/<index>_<method>.ir` 只收**实际产出 body section** 的候选类。
- v0.1 的 `tests/golden/<Class>/` 原样保留；`tests/golden.rs` 不动，新增 `tests/golden_units.rs`（显式 registry，golden 目录集合必须与 registry 完全相等）。
- fixture：`tests/fixtures/units/<Unit>/{src,lib,unit.toml}`；`unit.toml` 只声明 `variants`（默认 `["dir","jar","jar-reverse"]`）、`classpath`（默认 `["lib"]`）、`extra_entries`；不写期望文件集/计数/退出码。
- **三形态**：目录、规范 entry 序 jar、逆序 jar 必须对同一 golden 逐字节一致（`out/` 与 `body/`）。
- **双跑**：用批次库入口跑两次到两个全新 `-o`，比较「有序相对路径列表 + 每文件字节 + dump 文本」；另外跑一次 CLI，断言 exit 0 / stdout 空 / stderr 不含 `error[`，并与库树逐字节比较。
- **写入计划**：按输出根内部名字节序；独立回退根以宿主名为前缀，天然宿主先于依赖（作为不变量断言，不引入第二套排序键）；写失败的文件不进列表。
- T1 只收 exit 0 的 unit（退出码 4/6/7 与 2/3 的断言归 T0）；不锁重编译后的 `.class` 集合；无 `--bless`，golden 变更人工评审。
- 覆盖清单（ADR 0015 §12 + 0021 §9 + 0020 §6 + 0022 §13）按里程碑拆：M1 收内联/独立回退/accessor/switch；M2 收 enum body；M3 收三元/公共上界；M4 起三形态与双跑全量。

### 9.4 T2

- **语料 = 10 个自足输入单元**：5 个 jar（rt、commons-lang3、guava、jackson-databind、asm）+ 5 个边缘变体（javac8/javac25/javac8-nodebug/javac8-extra/javac7）；`corpus/MANIFEST.toml` 升 `schema = 2`，`kind=file` 跑真 jar、`kind=generated` 跑目录，完整性从单元内 `.class` 条目重算（`file_count` + `tree_sha256` + `sha256(source)`）。
- **`-cp` 恒空**；缺失依赖走池的 `Missing` 负缓存。语料不变式每次断言：全语料 `DuplicateClass`/`MissingHost`/`MisplacedClass` 必须 0；`UnsupportedEntry` 按 §9.2 P17 每个按名跳过的条目一条（M5 实测 77 = 76 个 `package-info` + asm 的 1 个 `module-info`；`DuplicateClass == 0` 时即等于 `skipped`，期望值由单元清单现场算出，见 `docs/release/v0.2-acceptance.md` §1.1）；`UnsupportedMultiRelease` 只允许 commons/jackson 各 1 条。出现即硬失败。
- **baseline `schema = 2`**，每个 corpus 只一张单元级表；字段表、恒等式与分层 ratchet 以 ADR [0026](../adr/0026-t2-unit-baseline-ratchet.md) §3–§4 为唯一来源。摘要：
  - **等式**（输入形状）：`rev`/`classes`/`skipped`/`holders`/`candidates`/`out_of_scope`/`in_scope`/`parsed`/`parse_failures`/`panics == 0`；
  - **≤**（分母被锁死）：`failed`、`class_failures`；
  - **率**：`placeholders/methods`、`(fallback_duplication + fallback_dispatcher)/methods`（+0.5pp 容差）、`degraded/decompiled`，分母守卫 `methods ≥`、`decompiled ≥`；
  - **报告**：`files`/`folded`/`[timing]`/`[diag_codes]`/`[degraded_codes]`/`[reasons]`。
- **逐类 verdict 侧车**：`target/t2/verdicts/<corpus>.tsv`（内部名、verdict、码），不入 git、不设门；相邻两次按内部名对齐报 `fixed`/`broken`/`moved`（各默认最多 20 条 + 总数）。
- **双跑整个单元**（两个全新 `-o`）比较有序写出列表 + 文件哈希 + 计数；**看门狗按单元**（默认 1800s，`KURISU_T2_WATCHDOG_SECS` 可调，超时硬失败）；每 corpus 起一个子进程（真实峰值 RSS）。`[timing]` 只有 `total_ms`/`peak_rss_kb`。
- **增量**：`KURISU_T2_CORPUS=a,b` 只跑指定单元、只比这些表；**子集运行禁止 `KURISU_T2_UPDATE=1`**，baseline 只能由全量运行生成并人工评审（单独 commit + delta 表）。不做类级子集。
- **成功线不在这里硬断言**：T2 汇总行打印三个率与验收线供比对；绝对值归 §1.2 与 M5 验收。退出码不入表（由计数推导，harness 断言一致）。

### 9.5 T3

不变（v0.1 §9.5）：固定抽样、跑三家参考实现、分类同形/结构差异/语义差异/对方失败，只出 Markdown 报告，不设门，不复制代码。

### 9.6 JDK 矩阵与 CI

- 硬门：Temurin 8.0.504+1 `javac -source 8 -target 8`；T0/T1。
- 软轴：JDK 25 `--release 8` 重编译同一批输出（TWR 形态 B、post-8 的 `$values()` lowering、indy 字符串拼接差异在这里暴露），只做诊断，不设硬门；缺 JDK 9+ 时该组跳过（照 `tests/twr_form_b.rs`）。
- CI（`ubuntu-latest`）：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`tools/check_no_unwrap.py`、`cargo test --workspace`、T0、T1；缺 JDK 8 失败不 skip；T2/T3 不进 CI。`.mise.toml` 是唯一版本源。

## 10. 里程碑 M0–M5

**本章：重写。**依赖图（M3 与 M2 可交换，其余按序）：

```text
M0 ──► M1 ──┬──► M2 ──┐
            └──► M3 ──┴──► M4 ──► M5
```

通用退出条件（每档都要满足）：

1. `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`tools/check_no_unwrap.py` 全绿。
2. **v0.1 的单类 T0 与 T1 逐字节不变**（唯一例外是 §5.8 的三元/phi 修正，允许更新 golden 并在提交说明里写明）。
3. 本档新增的 T0/T1 用例全绿；本档支持面过整树重编译门。
4. 不把已知失败藏进后续档：任何被降级的行为必须在 `degraded` 或诊断里可见。
5. 成功线（§1.2）只在 M5 判；中间档只要求「不回退」。

### M0 输入单元与类池

交付：`input`（嗅探、枚举、排序、同名、跳过、`-cp` 校验）、`classpool`（来源链、四态、负缓存、预算、`PoolCursor`）、`Ctx` 池化（带 class 参数 + `method_code`）、`Stage::Input/Pool`、`Budget` 6 字段、CLI 单入口识别与 `-cp`。

本档的过渡语义（**脚手架，非对外承诺**，写进提交说明与本节）：目录/jar 已能被识别、枚举与逐类送入 v0.1 单类路径；输出树**不承诺可整树编译**；v0.2 的 6/7 与 summary 随 M1 落地；目录/jar 的退出码暂按逐候选最坏结果（`5 > 4 > 0`）聚合，写失败沿用单类的 3。

**实现期修正（#62）**：内层类**不作根选择、不折叠进宿主，但会作为独立候选逐类送入单类路径**（原写「暂不计候选」，照字面做会让成员/局部/匿名类整片丢失）；`$SwitchMap` holder 同理暂按普通候选处理，§5.1 的「只含 holder 仍是 3」与 `skipped` 栏随 M1 的 holder 识别生效。M1 的 `local_class`/根选择把它们收回宿主。

验收：

- `cargo test --workspace`；池单测覆盖四态、LRU 淘汰、预算耗尽与恢复、环/节点上限、单元坏类不回退 `-cp`、`-cp` 坏类不跳下一个。
- 单元单测覆盖：排序（内部名字节序）、同名（保留首个 + `DuplicateClass`）、错位（`MisplacedClass`）、multi-release/module-info/package-info 跳过、空单元、`-cp` 条目校验（目录/jar 通过、单 `.class` 拒绝）。
- CLI：`--help`/`--version` 0；缺输入、未知 flag、`-cp` 缺值、`-o` 指向文件 2；缺文件、坏 zip、空目录、坏 `-cp` 3；单类 0/4/5 不变。
- v0.1 T0 47 条与 T1 单类 golden 全绿（证明「未给 `-cp` 的单类逐字节不变」）。

### M1 输出树与失败语义

交付：`batch/{mod,roots,write}`（根选择、`UnitPlan`、有序写计划、原子写、summary、`7>6>4>0` 聚合、逐类 `catch_unwind`）、`local_class`（内联 + 独立回退 + 捕获折叠 + 形态阶梯 + lambda 宿主档 4）、`accessors` + `enum_switch` + `SyntheticPlan`、`prepare` 的引用闭包、ADR 0019 §7 的同 run 目标路径唯一。

验收：

- **首个可整树重编译的输出树**：`FoldLocal`/`FoldAnon`/`FoldMember`/`AccessorInline`/`AccessorKept`/`LocalInLambda`/`CaptureUnused`/`JarTree` 八个 unit 过 ADR 0019 §5 五步门 + 三条回退断言。
- 退出码 0/4/6/7 与 summary 行（`MissingHostMember`/`MissingHostLocal`/`Version53`/`Truncated`/`Cascade`/`AllVersion53`/`WriteDirSquat` 七条负例）。
- `$SwitchMap` 还原（`EnumSwitchCross`，无 enum body）与 holder 不产出；`EnumSwitchKept` 负例（非 javac 自类 map）。
- 独立回退类的 `this.this$k`、`$access$NNN`、marker 改写各一条 T1 golden；`identity` 组（`AccessorKept`）落 T0。
- 写入计划单测：宿主先于独立回退类；同 run 路径冲突（大小写/Unicode 归一，平台分支）→ `WriteFailed`。

### M2 枚举

交付：`enum_body`（提升谓词、常量列表、body 渲染、构造器归整、`EnumMode::Promoted`）、`$values()` 归一（ADR 0025）。

验收：

- ADR 0021 §9 的九个正例（`EnumBody`/`EnumBodyArgs`/`EnumBodyAbstract`/`EnumBodyEmpty`/`EnumBodyMembers`/`EnumBodyNested`/`EnumBodyAccess`/`EnumBodyStatic`/`EnumBodyNestedEnum`）T1 golden。
- 三个负例：`EnumBodyUnhosted`（5 + `EnumConstantBodyUnhosted`）、`EnumBodyMissingBody`（5 + `EnumConstantBodyUnsupported`）、`EnumBodyNotPromotable`（余下语句依赖机器码临时量，单元级）。
- `enum_body_release8` soft axis：JDK 9+ `--release 8` 的 `$values()` lowering 同样提升，输出与 javac 8 fixture 等价。
- 降级 enum 的 `--release 8` soft axis：输出不含 `$values` 调用、`$VALUES` 仍在、javac 8 重编译 + 运行 diff 一致。
- T2 pilot 的实测口径（详见 `docs/release/v0.2-acceptance.md` §5.2）：13 个宿主从降级的 `final class` 变为 `enum` 语法，66 个常量体被吸收，50 个 `E$N.java` 垃圾文件消失。这些宿主在 M2 之前就已经写出（属**假成功**，不是类级失败），所以 M2 的收益是形态正确与垃圾文件消失，不是「从失败转成功」；被吸收的 body 计为已写出、degraded 不增加。

### M3 类型

交付：`hierarchy.rs` 的 `TypeHierarchy`、`passes::ternary` 的独立 `TypeVar`、`types` 的合并点证据序与 `needs_cast` 三值判定、公共上界 + 可打印性。

验收：

- ADR 0023 §10 的 T0 形状：混合引用三元（`String`/`Integer`）、数组三元、`Base`/`Derived` 两个顺序、三级继承链 cast 省略（单元内与 `-cp`）、同一输入无 `-cp` 的 cast 保留对照、`Object` 上下文接口/抽象类公共上界、跨包 package-private 候选过滤、300 层链截断（单测）。
- 单类**无 `-cp`** 的回归 fixture：一个两支同类型的正常三元必须逐字节同 v0.1（证明只改两支类型不同的形状）；两支不同的形状更新 golden 并写评审说明。
- T1 golden 钉住公共上界选择与 cast 省略；不新增诊断码。

### M4 验证齐套

交付：`tests/golden_units.rs` + `tests/support/units.rs` 的三形态与双跑、`tests/t0_units.rs` 的 40 条矩阵、`manifest.toml` 的 `schema = 2` 落齐（含 `summary` 取值）、写入计划与平台不变量单测。

验收：

- T1：registry 与 `tests/golden/units/` 目录集合相等；三形态（dir / 规范 jar / 逆序 jar）逐字节一致；库双跑与 CLI 树一致；**有序**写出列表一致（集合相等不算）。
- T0：40 条 `[[unit]]` 全部可物化并断言（含 `outputs`、诊断多重集、summary 取值）；v0.1 的 47 条 `[[case]]` 同跑。
- 平台不变量：目标 `.java` 符号链接/junction 拒绝写入、同 run 大小写/Unicode NFC/NFD 归一冲突 → `WriteFailed` 且保留先写者（单测，不进 T0）；归一逻辑可注入，所以 Linux CI 能跑同一条件。
- 所有 `summary` 取值由首跑填入并人工评审（评审记录进提交说明）。

### M5 语料与验收

交付：`tests/t2.rs` 重写（单元双跑、schema 2、侧车与翻转报告、单元看门狗）、`corpus/MANIFEST.toml` 升 `schema = 2`（10 条）、`corpus/baseline.toml` 升 `schema = 2` 首份全量、`docs/release/v0.2-acceptance.md`。

验收：

- 全量 T2（`cargo test --release --test t2 -- --ignored`）：9 条恒等式全成立、`panics == 0`、`parse_failures == 0`、单元双跑一致、`failed`/`class_failures` 与三条率 ≤ baseline、 `degraded/decompiled` ≤ baseline。
- **四条成功线**（§1.2）达标。
- 语料不变式：`DuplicateClass`/`MissingHost`/`MisplacedClass` 全 0；`UnsupportedEntry` 等于单元内按名跳过的条目数（M5 实测 77 = 76 个 `package-info` + asm 的 1 个 `module-info`，见 `docs/release/v0.2-acceptance.md` §1.1）；`UnsupportedMultiRelease` 只有 2 条。
- 验收文档按 v0.1 先例记录：数字、语料、口径、已知偏差（独立回退的身份偏差、局部类编号漂移）、未达标项与收窄计划。
- 规格 §14 的落点逐条有实现/测试；§11 风险有观测结果；§12 清单无遗漏。

## 11. 风险清单

**本章：重写。**

| # | 风险 | 影响 | 缓解 | 触发信号 | 归属 |
| --- | --- | --- | --- | --- | --- |
| R1 | 大 jar 的枚举成本（每条 entry 读头部取 `this_class`） | 单单元耗时线性上升 | 不设预算门；T2 只报告 `total_ms`/`peak_rss_kb`；单元看门狗兜底 | T2 超时或峰值异常 | M0/M5 |
| R2 | 独立回退类的身份偏差（匿名/局部身份、`EnclosingMethod`、编号漂移） | 反射语义变化 | 行为是硬门、身份是声明式期望；`degraded` 单列；identity 组只声明重编译后期望 | identity 组失败或 `degraded` 激增 | M1/M5 |
| R3 | 整树单次重编译是唯一契约，增量不支持 | 用户按文件重编译时静默覆盖回退类 | 文档写死契约；`@argfile`；三条后置断言；不提供 `--verify` | 用户报告的 `NoSuchMethodError`/类错位 | M1/M4 |
| R4 | javac 编号与回退名协作依赖跳号行为 | 重编译后类名变化 | 不在输出阶段模拟编号；后置断言兜底；不要求精确类集合 | 后置断言失败 | M1/M4 |
| R5 | 同 run 目标路径归一冲突（Windows/macOS 大小写、Unicode） | 静默丢类 | `WriteFailed` + 7、保留先写者；平台分支单测 | 7 在 CI 之外出现 | M1/M4 |
| R6 | 枚举提升宽谓词误摘/残留引用 | 静默改语义或不可编译 | 五条提升条件逐条校验；余下语句引用被摘除成员即不提升；两个负例 | `EnumConstantBodyUnsupported` 上升或重编译失败 | M2 |
| R7 | `access$` 形状不命中（非 javac 访问器体） | 方法占位 | 形状不命中 → `AccessorUnresolved`（4）；不猜体、不放宽可见性 | `AccessorUnresolved` 计数 | M1/M5 |
| R8 | `$SwitchMap` 映射不全或 key 冲突 | 方法占位（绝不输出数组访问） | 还原条件逐条校验；未消费引用即拒绝；kept 只限自类真实声明 | `EnumSwitchUnresolved`/`EnumSwitchKept` 计数 | M1/M5 |
| R9 | 局部类插入点/捕获快照语义 | 不可编译或求值次数变化 | 最低公共 block + 首个引用；快照来源不搬表达式；`CaptureDiverged` | T0 行为 diff 或重编译失败 | M1/M4 |
| R10 | 池预算过紧导致静默降级 | 输出少糖、`EnumSwitchUnresolved` 上升 | 预算按输出单元；`Unavailable` 不写 run 级负缓存；耗尽有 warn 码 | `PoolLoadExceeded`/`PoolCodeFetchExceeded` 上升 | M0/M5 |
| R11 | `zip` 依赖与畸形 jar（ZIP64/坏中央目录/超大 entry） | 崩溃或内存放大 | 只读 + 精简特性；EOCD 嗅探；16 MiB 单类门；坏条目逐类失败 | 3/6 在真实 jar 上误报 | M0/M5 |
| R12 | T2 改口径后 baseline 反复重签 | ratchet 失效 | 等式锁输入形状、率带 0.5pp 容差、`degraded/decompiled` 防作弊；子集不得写 baseline | `KURISU_T2_UPDATE=1` 频繁出现 | M5 |
| R13 | T0 的 `summary` 取值依赖实现首跑 | 猜测值变成假门 | 首版只锁行形；取值首跑后填入并人工评审 | summary 用例反复改动 | M4 |
| R14 | 三元/phi 修正改变单类输出 | 既有 golden 变化 | 只改两支类型不同的形状；无 `-cp` 回归 fixture 钉住不变面；golden 变更写评审说明 | 单类 T1 出现非预期 diff | M3 |
| R15 | 批次内存与路径长度（rt.jar 19.5k 候选、Windows `MAX_PATH`） | 峰值 RSS 上升、写失败 | 池只留元数据 + LRU；`[timing]` 观测；写失败 `WriteFailed` 隔离 | 峰值异常或 7 在 Windows 出现 | M1/M5 |

## 12. 先不做

**本章：重写。**12.1 是产品面，12.2 是验证/工具面，12.3 是本 wayfinder effort 不做的事。

### 12.1 v0.2 产品先不做

- **语言与版本**：Java 9+（major 53+、records、sealed、switch 表达式、modules、nestmates、文本块）；Kotlin/Scala 等非 javac 字节码；混淆与去混淆；`jsr`/`ret`；一个文件多个顶层类；stdin。
- **输入**：`META-INF/versions/**` 的版本叠加（整片忽略）；资源文件复制；目录内嵌套 jar；符号链接跟随；`--as class|dir|jar`；单 `.class` 作 `-cp` 条目；`-cp` 内的同名冲突检测与错位类识别；自动发现 JDK、打包 `rt.jar`。
- **输出/嵌套**：lambda 体宿主的**内联**（v0.2 只做独立回退；契约留给后续，ADR 0020 §5）；枚举常量体的独立回退类；`$SwitchMap` holder 的任何产出；`$deserializeLambda$` 的还原；`$closeResource` 认作 TWR；放宽成员可见性换取 `access$` 内联；部分 enum switch 还原；限定 `new`（`expr.new Inner(...)`）与限定 `super`（`expr.super(...)`）；实例初始化块的块边界重建（匿名类/常量体的必要合成除外）。
- **类型**：泛型实参推断、交集/capture/通配符进格、`MethodParameters` 参数名、`@Override`、注解/类型注解输出、数组协变、nullness、`Signature` 进格、成员重解析。
- **表达式/糖（输出保真主动清单）**：String switch 还原、`assert` 还原、实例初始化块重建、注解输出、TWR 多资源、`x++` 作值、`a[i]++`/`o.f++` 非语句位、abrupt finally 折叠、`MethodHandle`/`MethodType` 源码位置常量、非 javac indy 协议。按 T2 计数在 v0.2 之后逐个收窄。
- **CLI/输出**：`--stats`、`--summary`、`--bless`、`--dump-stmt`、`--verify`/`--recompile`、输出格式选项、源文件清单/`recompile.args` 文件、`summary.txt`、并行 worker、性能与吞吐门、输出根清理陈旧文件。
- **重编译**：按文件 / 按输出单元 / 部分输出树的增量重编译；把输入单元放进 javac 或运行时 `-cp` 「补齐」失败类。
- **zip**：写 zip、加密/分卷 zip、entry 时间参与任何决策。
- **语义承诺**：全语料语义等价、非 javac 字节码、降级 enum 的 `values()`/`valueOf()` 调用点、独立回退类的反射身份等价。

### 12.2 验证与工具先不做

- 类级 T2 子集（会改变宿主/兄弟类可见性，数字不可比）。
- T2 重编译输出树（重编译门属 T0/T1）。
- 平台敏感用例进 T0（符号链接写失败、大小写/Unicode 冲突）。
- 重编译后类集合的精确断言（javac 会重生成 `$SwitchMap`/bridge/访问器/`$values`）。
- 白名单式的身份 diff 豁免（用声明式 identity 组替代）。
- 在 T2 里跑「jar 自带的测试」。

### 12.3 本 wayfinder effort 不做

v0.2 的成品实现、开 PR、合并 `main`、性能打磨、真实语料全量跑。这些属于规格之后的实现 effort。

## 13. ADR 索引

**本章：重写。**0001–0027，其中 0014–0027 是 v0.2 的决策面；**0018 号空缺**（未使用）。

| ADR | 决策一句话 | 版本 |
| --- | --- | --- |
| [0001 IR 形状与模块边界](../adr/0001-ir-shape.md) | 两段式 IR（IR-A → Region → IR-B）；单 crate 模块树；异常表一等；确定性 dump。 | v0.1 |
| [0002 类型与表达式边界](../adr/0002-type-expression-boundary.md) | 引用取最具体、窄原始只认声明证据；`Signature` 只打印；糖只唯一；降级到方法级拒绝。 | v0.1（§1/§13 有 v0.2 交叉引用） |
| [0003 控制流结构化](../adr/0003-control-flow-structuring.md) | ipdom follow + 自然循环 + outside-in；E/D/S 回退。 | v0.1 |
| [0004 输出层](../adr/0004-emit-output-layer.md) | `Unit` 类级根、`prepare` 输出选择、两遍名字解析、单类型 import。 | v0.1 |
| [0005 单方法预算](../adr/0005-method-budgets.md) | 纯计数、单方法、硬上限/软预算、四段降级链；v0.2 修订 `reasons` 为报告项、看门狗改按单元。 | v0.1 / v0.2 修订 |
| [0006 局部命名](../adr/0006-local-naming.md) | `names` 独占命名；`this` > LVT > `p/v/t`；方法内唯一。 | v0.1 |
| [0007 IR-A 写/数组/monitor](../adr/0007-ir-a-write-array-monitor-nodes.md) | `NewArray`/`FieldPut`/`ArrayStore`/`Monitor` 节点与 `SYNC`。 | v0.1 |
| [0008 lambda 与 invokedynamic](../adr/0008-lambda-invokedynamic.md) | 识别协议、`lambda` stage、捕获替换、匿名类回退；`$deserializeLambda$` 丢弃理由更新。 | v0.1 / v0.2 修订 |
| [0009 异常/synchronized/TWR](../adr/0009-exception-synchronized-twr.md) | 处理器组为识别单元；折叠在 IR-B；失败脱糖；`$closeResource` 不认。 | v0.1 |
| [0010 有界复制](../adr/0010-bounded-copy-value-ownership.md) | 值随块克隆、`def_block` 归属、`Phi` 补项。 | v0.1 |
| [0011 嵌套类与合成成员](../adr/0011-nested-class-synthetic-members.md) | 宿主壳、`this$k` → `Outer.this`；§3/§4/§5/§7 由 0015/0022 在 v0.2 取代或细化。 | v0.1（v0.2 修订） |
| [0012 构造器与初始化](../adr/0012-constructor-initialization.md) | `inits`、显式 `CtorCall`、字段初值、final/enum、`CtorUnrepresentable`。 | v0.1 |
| [0013 v0.1 施工勘误](../adr/0013-v0.1-implementation-erratum.md) | 加法 IR 形状、Try 不变量松弛、D/finally/TWR 回退边界。 | v0.1 |
| [0014 输入单元模型](../adr/0014-input-unit-model.md) | 一次运行一个单元；身份取 `this_class`；排序/去重/跳过；`-cp` 惰性链；空单元与单元级失败；不合成壳。 | **v0.2** |
| [0015 输出单元与局部/匿名类](../adr/0015-output-unit-local-anon.md) | 一最外层类一 `.java`；默认内联、独立回退；捕获折叠；形态阶梯 0–6；degraded 口径。 | **v0.2** |
| [0016 类池读取契约](../adr/0016-classpool-read-contract.md) | `ClassSource`/`ClassPool`/`PoolView`；只留元数据；四态与负缓存；`method_code`；walker 与预算。 | **v0.2** |
| [0017 多类输入错误隔离](../adr/0017-multi-class-error-isolation.md) | 退出码 0/2/3/4/5/6/7 与 `7>6>4>0`；按产物结果；summary 行；写失败隔离；逐类 panic 隔离。 | **v0.2** |
| [0019 整树重编译契约](../adr/0019-recompile-contract.md) | 整树一次 javac、全新空 `-d`；契约位；两条 classpath；回退名与跳号；五步门；身份偏差；同 run 路径唯一。 | **v0.2** |
| [0020 lambda 体宿主](../adr/0020-lambda-body-host.md) | v0.2 不内联，档 4 独立回退；`HostMethod` 映射不解析名字；捕获不折叠；未来内联契约。 | **v0.2** |
| [0021 枚举常量体](../adr/0021-enum-constant-body.md) | 带常量体的 enum 提升为 `enum`；常量列表与空 body `{}`；宽提升谓词；两个失败码。 | **v0.2** |
| [0022 跨 classfile 合成成员](../adr/0022-cross-classfile-synthetic-members.md) | holder 分类；`access$` 内联/`$access$NNN` 保留；`$SwitchMap` 还原/kept；`SyntheticPlan` 引用闭包。 | **v0.2** |
| [0023 继承与类型边界](../adr/0023-inheritance-type-boundary.md) | 合并点证据序；三值子类型判定；极小可打印公共上界；`@Override`/`MethodParameters`/泛型不做。 | **v0.2** |
| [0024 T1 单元 golden](../adr/0024-t1-unit-golden.md) | 一单元一 golden（`out/` + `body/`）；三形态与双跑；有序写入计划；库级按单元入口；T1 只收 exit 0。 | **v0.2** |
| [0025 降级 enum 的 `$values()`](../adr/0025-degraded-enum-values.md) | 降级 enum 的 `$VALUES` store 内联成 `new E[]{...}`；其余引用显式失败；静默归一。 | **v0.2** |
| [0026 T2 单元 baseline 与 ratchet](../adr/0026-t2-unit-baseline-ratchet.md) | 一 corpus 一条目 = 一个单元；schema 2；等式/≤/率/报告四层；侧车与翻转；单元看门狗；成功线不是 T2 门。 | **v0.2** |
| [0027 T0 跨 classfile fixture](../adr/0027-t0-cross-classfile-fixtures.md) | `schema = 2` + `[[unit]]`；按退出码分档的语义门；病态输入由 javac 产物派生；19 正 + 19 负。 | **v0.2** |

## 14. 决策落点矩阵

**本章：重写。**票号到 ADR、模块、里程碑的落点；图上的 18 张决策票全部关闭，本表是它们的施工索引。

| 票 | 决策 gist | ADR | 模块 | 里程碑 |
| --- | --- | --- | --- | --- |
| [#42](https://github.com/sodekim/kurisu/issues/42) 研究 ClassPool | 有序 source 链 + 按名单层缓存；库类只留元数据；缺类负缓存不中止；`$SwitchMap`/`access$` 必须读兄弟体 | 0016 | `classpool` | M0 |
| [#43](https://github.com/sodekim/kurisu/issues/43) 研究 CLI/布局/多类错误 | 三家都没有单入口识别与失败清单；`-cp` 互不兼容；输出共同点是 `<out>/<pkg>/<Root>.java` | 0014/0017/0019 | `input`/`batch` | M0/M1 |
| [#44](https://github.com/sodekim/kurisu/issues/44) 研究局部/匿名类还原 | 非自包含；`InnerClasses` 自条目分类；`EnclosingMethod` 宿主；捕获按构造器首段 + 调用点配对；最大边界是 lambda 体与枚举常量体 | 0015/0020/0021 | `passes` | M1/M2 |
| [#45](https://github.com/sodekim/kurisu/issues/45) 输入单元模型 | 单元只枚举/给字节/记跳过；身份取 `this_class`；排序与同名；`-cp` 惰性；`MissingHost` 不合成壳 | 0014 | `input` | M0 |
| [#46](https://github.com/sodekim/kurisu/issues/46) ClassPool 契约 | 四态 + 负缓存；预算按输出单元；`Stage::Pool` + 6 码；`HierarchyWalker` | 0016 | `classpool` | M0 |
| [#47](https://github.com/sodekim/kurisu/issues/47) 输出单元与形态 | 一最外层类一文件；默认内联；独立回退类；捕获折叠；插入点；形态阶梯 | 0015 | `batch/roots` + `passes/local_class` | M1 |
| [#48](https://github.com/sodekim/kurisu/issues/48) 跨类合成成员 | `access$` 内联/改名保留；`$SwitchMap` 还原/kept；holder 非候选；`SyntheticPlan` | 0022 | `passes/{accessors,enum_switch}` + `classpool/shapes` | M1 |
| [#49](https://github.com/sodekim/kurisu/issues/49) 多类错误隔离 | 6/7 与 `7>6>4>0`；按产物结果；summary 行；写失败与 panic 隔离 | 0017 | `batch/{mod,write}` + `diag` | M0/M1 |
| [#50](https://github.com/sodekim/kurisu/issues/50) 继承链边界 | 只服务 cast 省略与公共上界；三值；合并点证据序；可打印性 | 0023 | `hierarchy` + `types` | M3 |
| [#51](https://github.com/sodekim/kurisu/issues/51) T2 单元 baseline | 一 corpus 一单元；schema 2；四层 ratchet；侧车与翻转；单元看门狗 | 0026 | `tests/t2.rs` + `corpus` | M5 |
| [#52](https://github.com/sodekim/kurisu/issues/52) T1 单元 golden | `out/` + `body/`；三形态；双跑；写入计划；库级按单元入口 | 0024 | `tests/golden_units.rs` + `tests/support/units.rs` | M4 |
| [#53](https://github.com/sodekim/kurisu/issues/53) T0 跨 classfile 矩阵 | `schema = 2` + `[[unit]]`；按退出码分档的门；病态输入由 javac 产物派生；19+19 | 0027 | `tests/t0_units.rs` + `manifest.toml` | M4 |
| [#54](https://github.com/sodekim/kurisu/issues/54) 规格与里程碑 | 本文件 | — | `docs/spec` | — |
| [#55](https://github.com/sodekim/kurisu/issues/55) 原型：内联回宿主 | 15 宿主/16 嵌套类全内联、16 捕获折叠、重编译 trace 一致；边界清单 | 0015 | `passes/local_class` | M1 |
| [#56](https://github.com/sodekim/kurisu/issues/56) 原型：jar 输入整树重编译 | 整树单次编译是硬要求；回退类原名可行；`-cp` 与身份偏差的实测 | 0015/0019/0022 | `batch/write` + `tests/support` | M1/M4 |
| [#57](https://github.com/sodekim/kurisu/issues/57) lambda 体宿主 | v0.2 不内联；`implMethod` 建映射；档 4 + `LocalClassInLambda`；整组内联留后 | 0020 | `passes/local_class` | M1 |
| [#58](https://github.com/sodekim/kurisu/issues/58) 枚举常量体 | 带 body 的 enum 提升；宽谓词；空 body `{}`；两个失败码 | 0021 | `passes/enum_body` | M2 |
| [#59](https://github.com/sodekim/kurisu/issues/59) 整树重编译契约 | 契约位与 harness 自由位；两条 classpath；回退名与跳号；五步门；身份偏差；路径唯一 | 0019 | `batch/write` + `tests/support` | M1/M4 |
| [#60](https://github.com/sodekim/kurisu/issues/60) 降级 enum `$values()` | `$VALUES` store 处内联成 `new E[]{...}`；其余引用显式失败 | 0025 | `emit/prepare` | M2 |

## 附录 A：PASSES 注册表（v0.2）

### A.1 逐方法 pass（`PassId::ALL`，14 个）

| 顺序 | `PassId` | 字符串 | 职责 | ADR |
| --- | --- | --- | --- | --- |
| 1 | `Coalesce` | `coalesce` | LVT 区间内多个 `LocalId` 版本合并 | 0002/0006 |
| 2 | `Accessors` | `accessors` | `access$` 内联 / `$access$NNN` 保留，写回 `SyntheticPlan` | 0022 |
| 3 | `EnumSwitch` | `enum_switch` | `$SwitchMap` 还原成 enum case，或 kept/拒绝 | 0022 |
| 4 | `TryResources` | `try_resources` | TWR 合成 `Stmt::Try.resources` | 0009 |
| 5 | `Finally` | `finally` | finally 折叠 | 0009 |
| 6 | `Synchronized` | `synchronized` | monitor 配对合成 `Stmt::Synchronized` | 0009 |
| 7 | `Names` | `names` | 唯一写 `VarTable.name` | 0006 |
| 8 | `NewObject` | `new_object` | `new + dup + <init>` 合并 | 0002 |
| 9 | `ShortCircuit` | `short_circuit` | 短路运算还原 | 0002 |
| 10 | `Ternary` | `ternary` | `?:` 还原（带独立 `TypeVar`） | 0002/0023 |
| 11 | `StringConcat` | `string_concat` | `StringBuilder` 链还原 | 0002 |
| 12 | `LoopForm` | `loop_form` | `While` → `for`/增强 `for` | 0002/0003 |
| 13 | `ArrayInit` | `array_init` | 数组初始化语法 | 0002 |
| 14 | `CompoundAssign` | `compound_assign` | 语句位 `x++`/`x += k` | 0002 |

- `PassId::ALL` 是唯一注册表；`--help` 的 pass 列表、`--dump-after` 校验、`PassReport` 都读它。
- `accessors` 与 `enum_switch` 位于 `Coalesce` 之后、`TryResources` 之前（`accessors` 在前）；`CompoundAssign` 仍在最后，访问器内联产生的 `f += 1` 形状还能继续折叠（ADR 0022 §11）。
- `passes::pipeline` 增加方法级拒绝通道：任一 pass 返回 `Err(DiagError)` 即停止后续 pass、落占位体（构造器走 `ctor_stub`）。
- 外层 pass 不进入 `Lambda`/`MethodRef` 的嵌套 body。

### A.2 单元级 pass 链

```text
每个候选类的 body：PassId::ALL（14 个）
  → prepare（SyntheticPlan + 引用闭包；声明先存在，enum_body/local_class 才有东西可接）
  → enum_body（每个输出单元一次：分类 body、挂常量体、摘机器码、归整构造器）
  → local_class（每个输出单元一次：分类、宿主、内联、独立回退、捕获折叠）
  → inits → emit
```

`enum_body` 与 `local_class` 不是 `PassId` 成员，不出现在 `--dump-after`；`enum_body` 必须先跑，`local_class` 必须跳过已认领的 body（ADR 0021 §7）。

## 附录 B：TOML schema（只给差异）

字段定义以 ADR 0026 / ADR 0027 为唯一来源；本附录只列 `schema = 1 → 2` 的键面变化，避免第二份字段说明。

### B.1 `tests/fixtures/manifest.toml`

```toml
schema = 2

# v0.1 的 [[case]] 原样保留（kind = semantic | reject | classfail）

[[unit]]
name = "AccessorKept"           # 唯一
unit = "units/AccessorKept"     # 与 input 互斥
via = "dir"                     # dir | jar
classpath = "unit"              # unit | none
out = true                      # false = 不传 -o
main = "probe.AccessorKept"     # 可选；缺省 probe.<Unit 目录名>
stdout = "units/AccessorKept/expected.txt"            # B| 行，可选
identity = "units/AccessorKept/expected-identity.txt" # N|/R| 行，可选
exit = 0
outputs = []                    # 省略 = 不锁；[] = 空；非空 = 精确集合
diagnostics = ["warn[AccessorKept]"]                 # severity[Code] 多重集
summary = "candidates=2 files=2 failed=0 skipped=0 placeholders=0 degraded=1"
args = []                       # 追加 CLI 参数，支持 {work}/{out}/{classes}/{lib}
prepare = []                    # file:<path> / dir:<path>
[unit.mutate]                   # omit / omit_all / duplicate / relocate / patch_major / truncate / corrupt_zip
```

### B.2 `corpus/MANIFEST.toml`

- `schema = 2`；条目 6 → **10**（5 个 `kind = "file"` 真 jar + 5 个 `kind = "generated"` 边缘变体：`edge_javac8` 26 / `edge_javac25` 26 / `edge_javac8_nodebug` 26 / `edge_javac8_extra` 5 / `edge_javac7` 8）。
- `subdir` 对 `file` 条目可选（只作本地抽取位置说明，harness 不读）；`file_count`/`tree_sha256` 从**单元内** `.class` 条目重算（multi-release 不计）；`sha256(source)` 仍校验。
- 5 个新 `tree_sha256` 由生成器重算，不能从旧摘要拆。

### B.3 `corpus/baseline.toml`

- `schema = 2`；每个 corpus 只一张单元级表，字段与恒等式见 ADR 0026 §4（`rev`/`classes`/`skipped`/`holders`/`candidates`/`out_of_scope`/`in_scope`/`decompiled`/`class_failures`/`failed`/`files`/`folded`/`methods`/`placeholders`/`fallback_*`/`degraded`/`parsed`/`parse_failures`/`panics` + `[failure_codes]`/`[diag_codes]`/`[degraded_codes]`/`[reasons]`/`[timing]`）。
- schema 1 文件不再存在；v0.1 的数字保留在 git 历史与 `docs/release/v0.1-acceptance.md`。

## 附录 C：契约勘误清单（随本规格落地）

| 文件 | 位置 | 改动 |
| --- | --- | --- |
| `src/model/ctx.rs` / `src/ir/CONTRACT.md` §6 | `Ctx` | 类级查询推广为带 `class` 参数、owned 快照；新增 `method_code` + `CodeLookup`/`CodeUnresolved`；写明 `MethodInfo.code` 只为 `this` 填充 |
| `src/ir/CONTRACT.md` §7 | `Stage` | 增加 `Input`、`Pool`；顺序 `Input, Classfile, Model, Lift, Nest, Structure, Lambda, Convert, Types, Pool, Pass, Inits, Emit` |
| `src/ir/CONTRACT.md` §7 | `DiagCode` | 新增 28 码（见 §7.5 表）；删除从未发布的 `EnumConstantHostUnsupported` |
| `src/ir/CONTRACT.md` §7 | `Budget` | 新增 6 个输出单元级字段与默认值；新增 `PoolCursor` |
| `src/ir/CONTRACT.md` §5 | IR-B 形状 | `ClassDecl.kind/initializer/enum_constants/standalone`；`Body.nested`；`ExprKind::NewAnon`/`Capture`；`EnumConstantDecl`；`SwitchCase.keys`/`SwitchKey`；`HostMethod`/`CaptureBinding`/`CaptureSource` |
| `src/ir/CONTRACT.md` §5 | 中间契约 | `UnitPlan`、`SyntheticPlan` 进 `model`；`prepare(class, nest, synth, bodies)` |
| `src/ir/CONTRACT.md` §5 | `MethodDecl` | 新增 `accessor_marker`：保留的合成访问器构造器，末位 marker 参数印成 `Object` |
| `src/ir/CONTRACT.md` §8.8 | dump | enum case 词法按实测：int 组十进制、enum 组常量简单名；单元级 dump 只经库入口，不出现在 CLI |
| 规格 §3.3 | `CandidateReport` | 增加附加 `dump: Option<Artifact>`：`Options.dump` 的逐类产物，批次仍照常写盘（ADR 0024 §4） |
| `src/emit/CONTRACT.md` §3.1/§3.3/§3.4 | 渲染 | 独立回退类（原名、`this.this$k`、marker → `Object`）、enum 常量体（类体 + `initializer`）、`$access$NNN` helper、`NameTable` 的 `$` 扁平名 |
| `src/emit/CONTRACT.md` §6 | 引用闭包 | 合成成员的声明集合由 `SyntheticPlan` 决定；任何 body 引用未声明成员 → 方法级 `Unrepresentable` |

除此之外不改契约；ADR 0015/0016/0017/0019/0021/0022/0023/0025/0026/0027 要求的形状与口径按本文引用执行。

## 附录 D：与 v0.1 的兼容边界

「单类输入保持 v0.1 行为」在 v0.2 精确化为两层：

1. **未给 `-cp` 的单类输入**：输出与 v0.1 **逐字节相同**，唯一例外是 ADR 0023 §2 的两支类型不同的三元/phi 形状（v0.1 可能取到较窄的一支，产出不可编译或运行期 CCE）。
2. **给了 `-cp` 的单类输入**：走 v0.2 的池判据（ADR 0022 §3）——`access$` 可能内联、`$SwitchMap` 可能还原、宿主壳可能补出成员桩、嵌套类型判定可能更准；输出**可能**与 v0.1 不同，退出码语义不变。

其余边界：

- **退出码**：单类仍是 0/2/3/4/5；6 与 7 只在批次出现；单类的写失败仍是 3、panic 仍是 5。
- **CLI**：新增 `-cp`；单类的 `-o`/stdout/`--dump`/`--dump-after`/`--struct-limit` 行为不变；目录/jar 的 `-o` 必填、`--dump` 禁用。
- **T1**：v0.1 单类 golden 与 `tests/golden.rs` 原样保留；单元 golden 走新树。
- **T2**：v0.1 的 schema 1 baseline 不再存在；旧数字只作历史记录，不参与任何门。
- **诊断**：v0.1 的 23 个码名、stage、严重度、退出码不变；v0.2 的 28 个新码见 §7.5。
- **`$deserializeLambda$` / `$closeResource` / `@Override` / 注解 / `MethodParameters`**：与 v0.1 同口径，不受 v0.2 影响。
