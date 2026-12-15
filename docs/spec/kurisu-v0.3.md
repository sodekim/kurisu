# kurisu v0.3 反编译器规格

状态：定稿（wayfinder 票 [#90](https://github.com/sodekim/kurisu/issues/90) 的产出，map [#73](https://github.com/sodekim/kurisu/issues/73) 的终点）。
适用：v0.3 的 M0–M6 实现与验收。
规范源：本文件只补 v0.3 的 8 篇 ADR（[0029](../adr/0029-static-init-drop.md)–[0036](../adr/0036-v03-verification-matrix.md)）与两份 `CONTRACT.md` 没有定的施工面（模块、API、CLI、schema、里程碑、验收、发布）；IR 形状、算法取舍、预算数字、验证口径与失败判据以 ADR 与契约为准，本文件不复制它们的推理与常数。

> 这份文件是**施工入口**，不是成品实现。终态是「照图能施工」，实现本身另起 effort。
> v0.2 的规格是 [`kurisu-v0.2.md`](./kurisu-v0.2.md)。本文件与它章节号一一对应：**每章开头有一行「本章是否变化」**，变了的写全，没变的只留不变量清单与指针。v0.2 的单类与批次行为在 v0.3 大体保持，边界见附录 D。
> v0.3 的唯一主题是**输出可信**：把「可整树重编译」从 21 个人造 fixture 扩展到 10 个语料单元，让 Java 8 输出真正可信。语言版本不变（输入 major 52、输出 Java 8 源码、javac 8 硬门）；语料不扩；三条成功率**不设新线**，只修与「不可编译 / 缺类」直接相关的根因。

## 1. 目的、范围与完成定义

**本章：重写。**

### 1.1 目的地

让**一个语料单元的整棵输出树**被 `javac 8` 一次收下，并且不因此牺牲已经达标的三条成功率；把「输出可信」从 fixture 面推进到语料面。

四个可证的面（口径以 §9 与 ADR 0036 为准）：

1. **整树可编译**：可达语料单元的输出树 `errors = 0`（见 §1.2 的两层表述与 M6 修订记录）。这是 v0.3 的头号指标，挂 T2 的 `[compile]` 子表（ADR [0032](../adr/0032-t2-compile-gate.md)），不进 CI。原始目标「8 个非空单元全 0」未在 v0.3 达成：5 个非空单元按 §1.2/§9.4 的「签进 baseline + 验收文档排除」处置，残余修复族 G–M/H′ 移交 v0.4。
2. **行为不变**：fixture 上「原始输入运行结果 = 重编译后运行结果」的既有门不降；语料上仍不承诺全量语义门。
3. **三条率不越线**：类级失败、方法占位、D+S 沿用 v0.2 的三条线，且终签时**不高于 v0.2 终值**（§1.2）。
4. **确定性不变**：同一 commit、同一输入、同一 `-cp` 顺序 → 逐字节同输出树、同 `written` 列表、同 summary。

v0.3 不改变的东西（写死，避免被当成隐含承诺）：语言版本（major 52 进、Java 8 出）、语料组成（10 个单元、22,291 个候选）、CLI 形状、退出码语义、公开 API 形状、`Budget` 字段、CI 的职责、验证层数（**不新建 T4**）。

### 1.2 成功线（验收线，不是 T2 硬门）

口径以 ADR [0026](../adr/0026-t2-unit-baseline-ratchet.md) §3–§4 与 ADR [0032](../adr/0032-t2-compile-gate.md) §2 为准。

| 指标 | v0.3 成功线（M6 修订口径） | 判定层 |
| --- | --- | --- |
| 整树可编译 | 门的判据覆盖 **10 个单元**；`errors = 0` 的断言只对**可达单元**成立：`edge_javac8`、`edge_javac25`、`edge_javac8_extra` 三个非空单元 0 错误，`asm` 与 `edge_javac7` 以 `sources = 0` **vacuously pass**；其余 5 个非空单元（`jdk8_rt`、`guava`、`commons_lang3`、`jackson_databind`、`edge_javac8_nodebug`）把现状签进 baseline 并在验收文档排除，不承诺 0 错误（残余族 G–M/H′ 移交 v0.4） | T2 `[compile]`，M6 判 |
| 类级失败率 | `< 5%` | T2，M6 判 |
| 方法占位率 | `< 3%` | T2，M6 判 |
| D+S 率 | `≤ 1.5%` | T2，M6 判 |
| T0 | 58 条矩阵零失败，**不降** | 每档 CI 硬门 |
| T1 | 38 个单元 registry + 39 个单类 golden，三形态与双跑全绿 | 每档 CI 硬门 |

两条表述纪律：

- **不写「10 个单元 0 错误」**。那是空真：两个空树单元永远不会让这条线变红，写成 10 会让人以为多防了两个单元。正确读法是「门的判据覆盖 10 个，`errors = 0` 只对可达的非空单元成立」。
- **阈值写进规格，实数值不写**。v0.2 的三条终值只在 `docs/release/v0.2-acceptance.md` §4 与 v0.3 验收文档 §5 出现；本文件只留阈值，避免第二份数字来源漂移。

**M6 修订记录（2026-12-15，[#108](https://github.com/sodekim/kurisu/issues/108)）**：本表的两处口径在 v0.3 终签时按实测修订，修订理由与逐项读数记在验收文档 §1/§5/§9：

- **可编译性**：A–F + #109 只能把 3 个非空单元（`edge_javac8`、`edge_javac25`、`edge_javac8_extra`）收到 `errors = 0`；其余 5 个非空单元共 37,518 条错误来自规格 §12 排除或未纳入的族 G–L/M/H′，不属 v0.3 范围。按 ADR 0032 §10 的第二条处置（签进 baseline + 验收文档排除）签，原始「8 个非空单元 0 错误」顺延 v0.4。
- **三条率**：终签三项均满足绝对线（`< 5%` / `< 3%` / `≤ 1.5%`），但三项均高于 v0.2 终值；原因分别是族 E 自足性把 `class_failures` 从 161 抬到 713（净结果仍高于 v0.2 的 405）、写出面分母缩小（`methods` 179,823 → 177,571）以及同一分母效应（`placeholders` 分子 5,349 → 5,303、D+S 分子 2,534 → 2,558）。原「且不高于 v0.2 终值」子项不再作为签字条件，改按 ADR 0036 §4 的「解释过的合法增长」记录为例外；绝对线不许改。

前四条（可编译性与三条率）只在 M6 总验收时判（§10）；T0/T1 是每档的 CI 硬门，任何时候都不得降。T2 平时只做 ratchet，不硬断言绝对值（ADR 0026 §5）。

### 1.3 输入与输出

**不变。** 沿用 v0.2 §1.3 的全文：

- 输入**恰好一个位置参数**，按内容识别为 classfile / 目录 / jar（zip）；`-cp` 可重复，每次一个路径（ADR [0014](../adr/0014-input-unit-model.md) §4/§7）。只接受 `major == 52`。
- 输出：目录/jar 输入 → `-o` 下的输出树，布局 `<out>/<pkg>/<Root>.java`，一个最外层类一个文件（ADR [0015](../adr/0015-output-unit-local-anon.md) §1）。单类输入 → `-o`，或 stdout。
- 编码：UTF-8 无 BOM；LF；文件末尾恰好一个 LF；4 空格缩进；K&R。
- 不做 stdin、一个文件多个顶层类、自动发现 JDK、打包 `rt.jar`。

v0.3 只加一条**只服务门的**输入面（它不改产品或 CLI）：`corpus/MANIFEST.toml` 的 `[[deps]]` 与条目的 `compile_cp`，是编译门的**第三条 classpath**，不喂给解压运行（ADR 0032 §8，§9.4）。

### 1.4 本规格的完成定义

- 这 8 篇 ADR 的每条决策在 §14 有一行落点：ADR → 模块 → 修复族 → 里程碑。
- 每章有明确的「重写 / delta / 不变」标记；标「不变」的章有不变量清单与指针，不留空白。
- 每个里程碑有可执行的验收命令与退出条件（§10）。
- 附录 C 的契约勘误按族分组，每行有责任族与里程碑（契约随**该族的实现提交**落地，不随本规格）。
- 风险（§11）与「先不做」（§12）没有空白项。

## 2. 术语与证据优先级

**本章：delta。** 术语以 [`GLOSSARY.md`](../../GLOSSARY.md) 为唯一词汇表。v0.3 新增的术语只有一条（§2.1）；v0.2 已落地的术语（输入单元、类池、独立回退类、形态阶梯、计算阶梯、候选类、跳过条目、基线、翻转、子类型判定、公共上界、可编译性门、错误族、重签、静态初始化丢弃、可拼写）本文件不复制定义。

### 2.1 新增术语：修复族

**修复族 (Repair Family)**：共享**一份识别判据**与**一份验收读数**的一组修复。它是 v0.3 的施工与重签单位：一个族一个提交节奏、一次全量重签、一张 delta 表。

**不是错误族**。`错误族` 是 javac 诊断的分桶（`syntax` / `symbol` / `semantic` / `other`，ADR 0032 §5）；修复族是「造成这些错的输出缺陷」的分组。两者正交：一个修复族通常同时让 `syntax` 与 `symbol` 两个桶下降（例如数组描述符既让 `';' expected` 消失，也让 `cannot find symbol` 消失）。

施工含义：提交说明、delta 表、§11 的风险归属、§14 的落点矩阵都以修复族为行；`[compile].codes` 不按族分组（它按 javac 的 key 分组，见 ADR 0032 §7）。

### 2.2 证据优先级

**不变。** 沿用 v0.1 §2 的五级（描述符 > LVT > `StackMapTable` > 上下界格 > `Signature`）与 v0.2 §2 的两条定位规则（类身份取 `this_class`；池元数据只是解析证据）。v0.3 只**改一条定位规则的内容**，不改它的位置：

- **帧证据的种类在 `classfile` 边界就定死**：`StackMapTable` 里的 Object 证据可能是数组描述符或类名，`FrameType::Object` 必须携带**已经解码的 `TypeRef`**（ADR [0031](../adr/0031-array-type-shape.md) 决策一）。此后的 `frame_conflicts`、类型格、cast 判定都只看到 `TypeRef`，不再看到描述符字符串。

### 2.3 施工时最容易混的四组 v0.3 区分

| 区分 | 含义 | 施工含义 |
| --- | --- | --- |
| **修复族 / 错误族** | §2.1 | 族是提交与重签的单位；桶是 javac 的读数 |
| **可编译性门 / 重编译门** | 前者对**语料输出树**计数、只 ratchet；后者对**fixture 输出树**断言身份与行为 diff、是 T0/T1 硬门（GLOSSARY） | 门的绿不证明行为等价；重编译门的绿不证明语料面可编译。两套码与两套判据不得互相解释（ADR 0032 §4） |
| **类级失败 / degraded** | 前者无输出（退出 5/6）；后者有输出但更弱（warn、退出 0 贡献） | 静态初始化丢弃与自足性失败**分别**落这两栏，记账规则见 §7.4 与 ADR 0035 §4 |
| **写出面合法增长 / 回退** | 前者是失败转写出（好的）；后者是写出变弱（坏的） | 两者都会让 `methods`/`decompiled` 分母变大，但只有前者可以进 delta 表的「解释过的增长」（ADR 0036 §4） |

## 3. 架构、依赖与公开 API

**本章：delta。** 模块树、依赖方向与公开 API 的形状与 v0.2 §3 **一致**；本节只列 v0.3 的三处增量（版本、一个新 pass 文件、`zero_value` 的归位）与一句「API 零变化」的边界。

### 3.1 crate 与依赖

单 crate 不变（lib + bin），`publish = false`，`edition = "2021"`，`rust-version = "1.100"`；**版本升到 `0.3.0`**。

```toml
[package]
name = "kurisu"
version = "0.3.0"

[dependencies]
cafebabe = "=0.9.0"      # 经 vendor 补丁（v0.1 起）
smallvec = "1.16.6"
cesu8 = "1.1.0"
bitflags = "2.13.2"
zip = { version = "=9.9.0", default-features = false, features = ["deflate"] }

[dev-dependencies]
serde = { version = "1.0.230", features = ["derive"] }
sha2 = "0.11.3"
toml = "1.2.3"
```

- **零新依赖**。编译门用 JDK 自带的 `javax.tools.JavaCompiler`，探针是一个测试期的 `.java` 源文件（ADR 0032 §3），不进 `[dependencies]`；三个 `[dev-dependencies]` 只为读 TOML 与算摘要，v0.3 不改版本。
- `zip` 的特性取舍与「不 vendor、不 patch」的结论不变（v0.2 §3.1）。
- `.mise.toml` 不变：`rust = "1.100.0"`、`java = "temurin-8.0.504+1"`。**v0.3 只跑硬轴**，不用 JDK 25 软轴（ADR 0032 §10）；`--release 8` 的既有 soft axis（`tests/twr_form_b.rs`）保持不动、不扩。
- 产品**零 JVM 运行时依赖**不变：`javac` 只出现在测试 harness，`tools/release_check.sh` 只调用 `cargo test`。

### 3.2 模块树与依赖方向

新增**一个** pass 文件，`inits` 与 `emit` 内部归位一处共享函数，测试面新增编译门 harness。其余模块与依赖方向与 v0.2 §3.2 逐行相同。

```text
src/
  ...                     # 与 v0.2 §3.2 相同的模块树
  model/
    constant.rs           # 新增 zero_value()：TypeRef → Constant 的唯一实现
  passes/
    mod.rs                # PassId::ALL 14 → 15
    string_switch.rs      # 新增：String switch 还原（紧跟 coalesce）
    loop_form.rs          # for 初始化器的 header 形态（不改变体）
  emit/
    name_table.rs         # 类名拼写（嵌套 / 扁平 / 整名非法）
    render.rs             # 静态初始化渲染顺序、数组括号、assert/@Override 打印
  inits.rs                # 接口前缀折叠 + 降级（不再返回类级 EmitFailed）

tests/
  support/
    javac_gate/
      mod.rs              # 调用、超时、harness 事故的判定
      buckets.rs          # 四桶与文件归桶（ADR 0032 §5）
      probe/GateProbe.java # 运行期编译、不入库
    units.rs              # 三形态与双跑（不变）
  t2.rs                   # SCHEMA 升 3、[compile] 子表、侧车
```

依赖方向**零变化**（`classfile ──► model ──► ir`；`passes ──► ir + analysis + types + model + diag`；`emit ──► ir + model`；`inits ──► ir + model + diag`），只多两条实现约束：

- **`zero_value` 落 `model`，不落 `ir`**。签名是 `fn(&TypeRef) -> Constant`，两个类型都在 `model`（`model/descriptor.rs`、`model/constant.rs`）；`model` 不能依赖 `ir`，落 `ir` 等于为「纯 `model → model` 的映射」多开一条反向口子。`emit/mod.rs` 与 `inits.rs` 现有的两份重复实现收成一份，`prepare` 直接复用。
- **`string_switch` 只吃 IR-B**，不碰 `classpool`／`hierarchy`：它的判据全在方法体（父子两层 switch、`hashCode()` 的 selector、`equals` 链），与 `accessors`/`enum_switch` 的跨类判据不同族。

### 3.3 公开 API

**零变化。** `pub use` 面、`decompile`／`decompile_with`／`decompile_unit`／`run_cli` 的签名、`Options` 的字段集、`BatchOutput`／`CandidateReport`／`Summary`／`UnitVerdict` 的形状全部与 v0.2 §3.3 逐字相同。v0.3 不改任何公开类型的字段，也不新增公开函数。

**变化的是数据，不是形状**（写清以免被当成 API 破坏）：

- `PassId::ALL` 从 14 个变成 **15** 个（插入 `StringSwitch`，位置见附录 A.1）；`PassId` 的**枚举成员集合**因此多一个，`--dump-after` 的合法值多一个 `string_switch`。这是 v0.2 §3.3「`PassId::ALL` 扩到 14 个」的同类扩展，不是形状变更。
- `PassReport.passes` 的元素顺序随 `ALL` 变化，`Report`／`Totals` 的字段集不变。相关快照（T1 的 `.ir` golden、`--dump-after` 的既有取值）按 §9.3 的纪律重签。
- `DiagCode` 多一个成员（`StaticInitDropped`，§7.5）。这是 v0.2 §3.3「`DiagCode` 增加 28 个码」的同类扩展。
- `Stage` 多一个成员（`Prepare`，§7.5）：`prepare` 的类级决策此前借用 `Pass`/`Emit` 的落点，静态初始化丢弃需要一个不说谎的 stage。枚举顺序与 `as_str` 的既有 13 个成员不变。
- 编译门**不进库**：`[compile]` 是 T2 harness 的读数，不是 `BatchOutput`／`Summary` 的字段。产品侧没有任何「编译成功/失败」的概念，也不调用 `javac`。

### 3.4 生命周期

**不变。** 单类路径与单元路径与 v0.2 §3.4 逐行相同，v0.3 只在两处内部追加步骤：

```text
单类：bytes → classfile::parse → lift → nest → structure → lambda → convert
     → types::coarse → passes（15） → types::fine → 【类级步骤：assert / @Override 判定】
     → prepare → inits → emit

单元：与 v0.2 §3.4 相同，逐输出单元的 pass 链后同样插入【类级步骤】
```

- **类级步骤不是 pass**，不进 `PassId::ALL`、不进 `--dump-after`；它跑在全部方法的 pass 链之后、`prepare` 与 dump 投影之前（ADR [0030](../adr/0030-sugar-restoration.md) §3/§5）。
- `assert` 的还原是**类级原子**：判定不成立就整类保持脱糖，不存在方法级的部分还原。`@Override` 的判定是只读查询，产出 `MethodId → bool` 随 `MethodOutcome` 交给 `prepare`。
- `local_class` 的形态阶梯新增**自足性前置**（ADR [0035](../adr/0035-standalone-self-containment.md) §2）：内联前置成立就内联，否则只有「打印面自足」时才落档 4，再否则落档 5 `StandaloneIllegal`。
- 一个输出单元处理完即释放完整 `classfile` 与 `PoolCursor`；v0.3 不改变池的驻留策略。

### 3.5 classfile 适配器与版本门

**delta：只改帧解码的**位置**，不改版本门。** 版本门（枚举阶段读 `major`、完整解析前再校验一次 `major == 52`；批次不符走 `UnsupportedVersion`(6)、单类输入走 `InvalidClassfile`(3)）与 v0.2 §3.5 完全一致。

- `FrameType::Object` 携带 **`TypeRef`**，解码发生在 `classfile` 边界（`frame_entry`／`convert_frames`）。`lift` 的 `frame_type_ref` 与 `frame_conflicts` 只看到 `TypeRef`；`TypeRef::Class` **不得**含描述符。
- 帧解码失败不许 `unwrap`：降级为 `TypeRef::Unknown` 并以帧「不存在」参与判定（ADR 0031 决策三），不新增码；内部不变量违反仍落方法级 `Unrepresentable`。
- 数组的 `ClassRef` 只作身份：`nest.level` 对数组返回 `None`，`collect_expr_refs` 不把数组类名放进 `refs.types`（v0.3 顺手对齐，无行为变化）。

## 4. IR 形状与不变量

**本章：delta。** 规范源不变（v0.1 §4.1：IR-A/Region/IR-B/`Ctx`/`DiagCode`/`Budget`/dump 以 `src/ir/CONTRACT.md` 为准；`Unit`/`prepare`/`emit`/名字/渲染以 `src/emit/CONTRACT.md` 为准）。本节按三栏列 v0.3 的增量，**写全是为了让实现能一次对齐**；判据与推理在对应 ADR，本文件不复制。

### 4.1 形状新增（IR-B，3 条）

| 形状 | 内容 | ADR | 责任族 |
| --- | --- | --- | --- |
| `SwitchKey::Str(Arc<str>)` | `SwitchCase.keys` 的第三种 key；`source_text()` 返回带引号转义的字面量，emit 的 `case "…":` 与 dump 同形；`inits` 对 Str key 的 switch 不作枚举还原 | [0030](../adr/0030-sugar-restoration.md) §2 | F 糖 |
| `Stmt::Assert { cond, detail: Option<Expr> }` | 无 detail / 带 detail 两种；dump 词法 `assert c;` / `assert c : d;` | [0030](../adr/0030-sugar-restoration.md) §3 | F 糖 |
| `MethodDecl.override_annotation: bool` | 只决定「打不打一行 `@Override`」，不参与任何表达式/类型/调用目标决策 | [0030](../adr/0030-sugar-restoration.md) §5 | F 糖 |

三条都在 `PassId` 面之外产生：`Str` 由 `string_switch` 写，`Assert` 由类级步骤写，`override_annotation` 由 `prepare` 按类级步骤给的布尔写。

**实现期补充：`MethodDecl.param_slots`（#109）**。`MethodDecl` 的第四个形状增量是 `param_slots: Option<Vec<u16>>`：它只服务局部类构造器捕获折叠后的原始槽位映射（改写后的描述符形参 → 原 JVM 槽位；`None` 按描述符顺序推），不参与任何表达式、类型或调用目标决策。形状与渲染约定以 [`src/emit/CONTRACT.md`](../../src/emit/CONTRACT.md) §2 为准。

### 4.2 不变量变更（不加变体，5 条）

| 不变量 | 从 | 到 | ADR / 票 |
| --- | --- | --- | --- |
| `SwitchCase.keys` 的顺序 | 「int 组升序；一个 switch 只用一种 key kind」 | 三段并存：int 组升序 / `EnumConst` 组保原 key 顺序 / **`Str` 组保源码顺序**；一个 switch 仍只用一种 key kind | 0030 §2 |
| `Stmt::For.init` | 无形态约束 | 两种合法形态互斥：**最长同质声明后缀**（判据是 resolved `TypeRef` 相等，保序）或**表达式列表**；前缀留在循环前；**循环后的写也算引用**；拿不准就保持 `while` | 票 [#80](https://github.com/sodekim/kurisu/issues/80)（无 ADR，判据正文在本行与 §5.1） |
| `ClassDecl.static_init` 的语义 | `Some(body)` 必须能渲染，否则类级失败 | `Some(body)` 可**整块丢弃**：丢块 + blank `static final` 写默认值 + `warn[StaticInitDropped]`；形状仍是 `Option<Body>` | [0029](../adr/0029-static-init-drop.md) §3/§5 |
| `TypeRef` 与描述符 | `TypeRef::Class` 可能承载 `[I` 这类描述符 | `TypeRef::Class` **不含**描述符；数组是 `TypeRef::Array(Box<TypeRef>, u8)` 的一等形态；描述符只在 `classfile` 边界解码一次 | [0031](../adr/0031-array-type-shape.md) 决策一 |
| 独立回退类的打印面 | 只需「原二进制名 + 合成成员可打印」 | 必须**自足**：不得引用只在宿主词法作用域内绑定的名字（宿主链上的 `private` 嵌套类型、宿主方法的类型变量） | [0035](../adr/0035-standalone-self-containment.md) §1/§5 |

`Stmt::Switch`／`Stmt::For`／`ClassDecl` 的**变体集合**不变；变化的只是这些变体上的合法约束。这一点决定了黄金预期面（`body/`）与被更新 golden 的分布（§9.3）。

### 4.3 契约澄清（4 条）

这四条不是新决策，是 v0.3 施工时最容易含混、必须在契约里写死的边界：

| 澄清 | 内容 | 出处 |
| --- | --- | --- |
| **`StaticInitPlan` 不存在** | 不把 `<clinit>` 的写入集提升成 IR/中间节点。写入集只是 `prepare` 内部的局部事实；「有块 / 无块」已能表达全部状态 | 0029 §5 |
| **`zero_value` 唯一实现** | `TypeRef → Constant` 的默认值映射只有一份，落 `model/constant.rs`；`prepare`／`inits`／`render` 三处共用 | 0029 §5 + §3.2 |
| **`@Override` 不在 pass 链** | 判定在 `decompile_methods`（那里有 `Ctx`/`TypeHierarchy`），`prepare` 只消费布尔；预算沿用 `HierarchyWalker` 节点上限，不新增 `Budget` 字段 | 0030 §5 |
| **`assert` 不是 `PassId`** | 它是类级步骤；`--dump-after` 的合法值只多 `string_switch`，不因 `assert` 而变化 | 0030 §3/§6 |

### 4.4 确定性硬规则

**不变，追加两条。** 排序键仍只许 `start_pc`/`bci`/`slot`/`version`/`ValueId`/`BlockId`/`RegionId`/`LabelId`/`DiagCode` 字符串、内部名字节序、条目路径字节序、`-cp` 的 CLI 顺序、输出根内部名字节序、`(code, name)` 诊断排序；`HashMap` 的迭代顺序不得进入输出/诊断/写计划/golden；产品代码不读时钟；缓存淘汰不影响任何输出。

v0.3 追加：

- **`string_switch` 不引入新排序键**：`Str` 组保源码顺序，即「`equals` 链在字节码里的出现顺序」，不是字符串字典序；碰撞链与源码顺序相反的既有事实由 ADR 0030 §2 记录，pass 不许「顺手排好」。
- **编译门不进入确定性面**：`[compile]` 的读数是 harness 的报告（`ms`、`first`、`codes`），不参与输出、诊断、写计划或 golden 的比较；`errors == 0` 的等价性由 §9.4 的恒等式保证，不由排序保证。

## 5. 前端与算法

**本章：delta。** `lift`、`structure`、`lambda`、`convert`、`types` 的算法与不变量在 v0.3 **大体不变**（v0.1 §5.1/§5.3/§5.4/§5.5/§5.6/§5.10），`inits` 的实例面不变（`zero_value` 归位除外）。本节只写 **6 个修复族**（A–F）的落点、判据来源与边界，外加一个零工作项（lambda 体内联）。

### 5.0 修复族清单

| 族 | 名字 | 覆盖 ADR 0036 的哪几族 | 里程碑 |
| --- | --- | --- | --- |
| **A** | 形状与打印（for 初始化器 + 数组与帧） | ① for 初始化器 ② 数组 | M1 |
| **B** | 静态初始化（blank `static final` + 丢弃） | ③ 静态初始化 | M2 |
| **C** | 嵌套外部实例（匿名类内层父类 + 两层以上 `this$k`） | ⑤ 匿名类内层父类 ⑥ 两层 `this$k` | M2 |
| **D** | 类名拼写（嵌套 / 扁平 / 整名非法） | ④ `$N` 拼写 | M3 |
| **E** | 独立回退自足性（含逃逸收窄与捕获遮蔽） | ⑨ 自足性 | M3 |
| **F** | 四项糖（TWR 多资源、`assert`、String switch、`@Override`） | ⑧ 四项糖 | M4 |
| — | lambda 体内联 | ⑦ lambda 体内联 | **零工作**：ADR [0020](../adr/0020-lambda-body-host.md) §5 复核结论不变，v0.3 继续档 4 独立回退 |

ADR 0036 §背景列的八族里，「lambda 体内联」在 v0.3 是**零工作项**（决策已由 [#85](https://github.com/sodekim/kurisu/issues/85) 定为「不内联」），所以 v0.3 的施工面是 **A–F 六族 + 三个非修复档**（仪器、验证矩阵、发布面）。

### 5.1 族 A·for 初始化器（`passes::loop_form`）

- **落点**：`passes/loop_form.rs` 的 `While → for` 判定。IR-B 不加变体（§4.2），只加形态约束。
- **判据**（ADR 0036 §2 P22 的正文，[#80](https://github.com/sodekim/kurisu/issues/80)）：Java 8 的 `ForInit` 只有「一条同类型声明列表」或「表达式列表」两种合法形态；`loop_form` 只把**最长同质后缀**放进 header、前缀原地不动（保序），同质的判据是 resolved `TypeRef` 相等；**循环后的写也算引用**（否则 `for (int i = 0; …)` 之后写 `i` 不合法）；拿不准就保持 `while`。
- **不做**：提升候选的 header 相关性过滤、`int i; for (i = 0; …)` 的声明拆分保 `for`——不影响可编译性，排 v0.4+（§12.2）。
- **失败口径**：非法形态（header 里混了不同类型）落方法级 `Unrepresentable`，不新增码。

### 5.2 族 A·数组与帧（`classfile` ／ `lift` ／ `types` ／ `emit`）

- **落点**：`src/classfile.rs`（`frame_entry`／`convert_frames`）、`src/model/mod.rs`（`FrameType::Object(TypeRef)`）、`src/lift.rs`（`frame_type_ref`／`frame_conflicts` 与两个测试构造点）、`src/model/descriptor.rs`（类名→类型 helper 与 `class_literal_type` 复用）、`src/emit/name_table.rs`（断言 `TypeRef::Class` 不含描述符）、`src/emit/render.rs`（`LValue::Array` 与 `ArrayLoad` 两处括号）。
- **判据**：ADR [0031](../adr/0031-array-type-shape.md) 决策一（单一形态、边界解码一次）与决策二（`new T[n]` 作数组访问操作数加括号：`(new byte[1][])[0] = p`）。`anewarray`／`multianewarray` 继续归一，`ArrayInit` 的 rank-1 规则不变。
- **不做**：多维字面量提升成 `ArrayInit`、store 目标的 cast、`NewArray` 的 opcode tag／`given` 字段、为数组新增 `DiagCode`。
- **失败口径**：帧解码失败降 `TypeRef::Unknown`（不新增码）；内部不变量违反落方法级 `Unrepresentable`。

### 5.3 族 B·静态初始化（`prepare` ／ `inits` ／ `emit::render`）

- **落点**：`prepare` 负责字段初值（`ConstantValue`／默认值／`SugarDiverged`）、`<clinit>` body 的取舍、类级丢块与 `StaticInitDropped`；`inits` 只负责**接口**的前缀折叠与降级；`render` 负责「先把 `static_init` 渲染进临时缓冲，失败就丢两份缓冲、克隆字段表、把 blank final 补默认值、记 warn」。
- **判据**（ADR [0029](../adr/0029-static-init-drop.md) §2–§4）：不做静态上提（`<clinit>` 整体一个 `static {}`）；写入检测下沉到 `<clinit>` 的 `putstatic` 扫描（**地址判据**）；`<clinit>` 占位／渲染失败／接口折不完整统一降级 `StaticInitDropped`；静态初始化**不再构成类级失败**。
- **边界**：`IR` 形状不变、不新增 `StaticInitPlan`；`zero_value` 归位；接口闸门（`interface static initializer could not be folded`）保留为不变量守卫、正常路径不触发。
- **已知盲区**（与 ADR 0012 §7 同性质）：非 javac 的条件写入无确定赋值证明；非 javac 的接口直存乱序时前缀折叠会重排。

### 5.4 族 C·嵌套外部实例（`nest` ／ `model` ／ `local_class`）

- **落点**：`nest`（`CtorHead` 首参与 `super` 头）、`model`（`outer_index()` 与 `outer_field_level()` 两个量、实例字段按 `desc + final + synthetic` 识别）、`local_class`（匿名类的 `new Base(args){}` 与独立回退档 4 的 `this.this$k`）。
- **判据**：
  - **`this$k` 的 `k` 是直接宿主的实例层**（`static` 不推进），`OuterThis` 的 level 仍是链索引；读点折成目标类的 `X.this`、**不串接**（ADR [0034](../adr/0034-nested-outer-instance-levels.md) §1–§3）。
  - **判据统一为目标构造器的隐藏参数掩码**：匿名类写 `new Base(可见实参){}`，成员类写 `super(rest)`，两层以上同判据；`this$k` 的名字只作注记（`javac` 会把源码占用的 `this$0` 改名成 `this$0$`）（ADR 0012 §7 的 v0.3 修订 + ADR 0015 §8 的 v0.3 修订）。
  - **`super` 首参**同宿主或 `is_subtype == Yes` 才丢参；外来实例仍 `CtorUnrepresentable`；单类入口的宿主壳不输出继承关系，子类型分支在壳模式下只认相等。
- **失败与降级**：独立回退遇访问器构造器与 `o.new Inner(...){}` 落档 5 `StandaloneIllegal`（不新增档位、不把 marker 改写成 `Object`）；`expr.super`／头不可打印仍 `CtorUnrepresentable`。
- **不做**：为身份服务的工作（ADR 0019 §6.1–§6.3 的永久接受边界）。

### 5.5 族 D·类名拼写（`emit::name_table`）

- **落点**：`NameTable` 的签名渲染、类字面量、以及 else 分支三处**唯一的拼写函数**；`top_level_simple_name` 删除，声明名与文件名一律**二进制简单名**；`dump`／诊断保留点号视图。
- **判据**（ADR [0033](../adr/0033-dotted-or-flat-class-names.md) §1–§2，#82 + [#92](https://github.com/sodekim/kurisu/issues/92)）：
  1. 空段（相邻 `$`）→ **整名扁平**；
  2. 有以 ASCII 数字开头的段 → 取**最后一个**数字开头段作为顶层边界（`Outer$1Foo$Inner` → `Outer$1Foo.Inner`），之前整段扁平、之后嵌套；
  3. 否则全合法段嵌套、任一段非法整名扁平。
- **拒绝面**：只有「整个二进制简单名本身不是合法标识符」→ 类级 `EmitFailed`，不发明名字、不新增码（ADR 0033 §1 的 #92 修订）。
- **不做**：宿主被内联／缺席时的拼写兜底（那是 javac 的符号错）、`is_local_like` 放宽（保持窄口径）、可视性放宽（归族 E 的拒绝口径）。

### 5.6 族 E·独立回退自足性（`local_class`）

三件事同属一族，因为它们共享**一个打印面**与**一次折叠判定**：

1. **自足性前置**（ADR [0035](../adr/0035-standalone-self-containment.md) §1/§2，#93）：独立回退类的打印面不得引用只在宿主词法作用域内绑定的名字。内联前置成立就内联（使用点下钻到已内联类体、`<clinit>`／`static {}` 算语句位、无使用点 local 内联到方法开头、捕获遮蔽降档保留合成成员），否则类级 `StandaloneIllegal` + **单元内引用闭包**。
2. **逃逸判定收窄**（ADR 0015 §8 的 [#94](https://github.com/sodekim/kurisu/issues/94) 修订）：档 3 的判据收到**打印面**（保留的访问器构造器末位 marker 参数与 `elided_params` 丢掉的外层实例前导参数都不算引用），作用域收为**两层**（只看 `unit.root` 与递归折叠成员类的类级位置）。`LocalAnonEscaped` 与档 3 保留为**防御判据**，明写「javac 8 产物上无可构造的触发面」。
3. **捕获遮蔽**（ADR 0015 §5 与 ADR [0006](../adr/0006-local-naming.md) §1/§4 的 [#95](https://github.com/sodekim/kurisu/issues/95) 修订）：折叠前按**名字**查一次遮蔽（被内联 decl 子树全部 `VarTable.name` + 自身字段名，继承成员是登记盲区）；处置是「改被内联 decl 的冲突变量名（后缀沿用 ADR 0006 §4）→ 冲突名是字段时局部类保留合成捕获成员／匿名类插快照局部」；不改名时一律 warn／degraded、不新增码、不升档 5。

**记账规则**（ADR 0035 §4，v0.3 独有）：自足性失败的类计入**类级失败的分子**（`class_failures`）、**不记 degraded**；因遮蔽而保留合成成员的落 degraded。这两条会在 delta 表里表现为「degraded 降 / failed 升」，与 #82 的拼写 delta **分开记**（ADR 0036 §7）。

**类型变量 v0.3 fail closed**：宿主方法的类型变量在独立回退类的打印面里没有可写的形态，擦除推迟到 v0.4+。

### 5.7 族 F·四项糖（`passes::string_switch` + 类级步骤 + `try_resources`）

统一口径（ADR [0030](../adr/0030-sugar-restoration.md) §0）：**识别不到就保持脱糖，绝不半折**；失败一律静默留脱糖，不加 `DiagCode`、不记 degraded。优先级是施工顺序，每一项的「做」都是「识别并还原」。

| 序 | 糖 | 落点 | 判据来源 | 现状问题 |
| --- | --- | --- | --- | --- |
| P0 | TWR 多资源 | `try_resources`（读点闭包 + 相邻层合并） | ADR 0030 §4，修订 ADR [0009](../adr/0009-exception-synchronized-twr.md) | **唯一在修现存编译错的糖**：现状半折，19 条 javac 错误 |
| P1 | `assert` | `decompile_methods` 内的类级步骤 + `Stmt::Assert` | ADR 0030 §3 | 必须与 `$assertionsDisabled` 字段／`<clinit>` store **类级原子**地做；字段由 `prepare` 规则 A 自然丢弃，故 `--dump=body` 可见而 `--dump-after` 不变 |
| P2 | String switch | 新 pass `string_switch`（紧跟 `Coalesce`） | ADR 0030 §2 | 需要 `SwitchKey::Str`；必须早于 `Names`（要吃掉 `decl M = -1` 与别名链）；`default-only` 不还原 |
| P3 | `@Override` | 类级判定 + `MethodDecl.override_annotation` | ADR 0030 §5，修订 ADR [0023](../adr/0023-inheritance-type-boundary.md) §9 | 只做**祖先成员的只读存在性查询**（三态、只有 `Yes` 打、接口**声明**类不打）；放最后，让它的 diff 唯一成因 |

- **pass 顺序**：`Coalesce → StringSwitch → Accessors → EnumSwitch → TryResources → Finally → Synchronized → Names → NewObject → ShortCircuit → Ternary → StringConcat → LoopForm → ArrayInit → CompoundAssign`（附录 A.1）。
- **不做**：`AutoCloseable` 的继承查询（形态命中意味着 javac 当年已经证明过资源类型；加了会把 TWR 拖进成员/继承解析）、`$closeResource` 认作 TWR、注解输出框架、泛型 `Signature` 恢复、`MethodParameters`。

### 5.8 其余前端

**不变。** `input`、`classpool`、`hierarchy`、`batch`、`accessors`、`enum_switch`、`enum_body`、`ternary`、`coalesce`、`names`（拼写面除外，§5.5）、`new_object`、`short_circuit`、`string_concat`、`array_init`、`compound_assign`、`finally`、`synchronized` 的算法与判据与 v0.2 逐行相同；`local_class` 的形态阶梯 0–6 除了 §5.6 的三个前置之外不变。

## 6. 输出层：类级规则

**本章：delta。** `Unit`／`prepare`／名字解析的两遍结构／import／格式（v0.2 §6）不变；本节只写四处渲染面的变化，其余规则指 v0.2 §6 与 `src/emit/CONTRACT.md`。

### 6.1 静态初始化与 blank `static final`

- **输出顺序不变**：字段仍在前、`static {}` 仍在后。变化的是**计算顺序**：`static_init` 的渲染先算进临时行缓冲与临时 diag 缓冲；`Err` 则丢两份缓冲、克隆字段表并把 blank final 的初值补成默认值（用补过的表渲染字段）、记 `warn[StaticInitDropped]`；`Ok` 则照旧渲染字段、再放块。这是「渲染失败也降级」唯一不撒谎的落地方式（ADR 0029 §5）。
- **blank `static final`**：写入检测是 `<clinit>` 里的 `putstatic` 扫描（地址判据），命中的字段保留 `static final T x;` 声明、写入留在 `static { x = …; }`。**不**写成 `= 0`／`= null`（那是当前 101 个类被 javac 拒的根因）。
- **接口**：前缀折叠，折不动就丢块（接口没有静态初始化块的合法形态）。
- **不做静态上提**：`<clinit>` 整体一个 `static {}`，不把赋值搬回字段声明。

### 6.2 数组的打印

- `TypeRef` 的源码拼写恒为「元素类型 + 每维一个 `[]`」；`TypeRef::Class` 不含描述符，输出里**不许出现** `[I`／`[Ljava.lang.String;` 词样。
- `new T[n]` 作**数组访问的操作数**必须加括号：`(new byte[1][])[0] = p`。`new int[]{1,2}[0]`、`new int[3].length` 不需要（也不是本规则的形状）。
- `anewarray`／`multianewarray` 到源码同形；不加 cast、不加 opcode tag。

### 6.3 类名拼写与文件名

- **引用名**：ADR 0033 §1 的三段判定（§5.5）。
- **声明名与文件名**：一律**二进制简单名**，两者相同（删 `top_level_simple_name`）。整名非法 → 类级 `EmitFailed`。
- `dump` 与诊断仍是**点号视图**（`Outer$1Foo.Inner`），与源码拼写同源但用途不同。
- **不做**：为「宿主被内联/缺席」发明拼写；那是 javac 的符号错。

### 6.4 `@Override`

- 单独一行 `@Override` 放在修饰符之前；`render_method`／`method_signature`／`method_signature_fallback` **共用一处打印**，不许三个地方各拼一遍。
- 只打这一种注解，不引入注解输出框架；`MethodDecl.override_annotation` 是唯一开关。

### 6.5 其余类级规则

**不变。** 成员过滤、字段初值、嵌套类与宿主壳、合成访问器、`$SwitchMap$`、局部/匿名类（自足性前置除外）、`NameTable` 的两遍与 import 规则、`Unit` 的形状、格式（UTF-8/LF/4 空格/K&R）与 `src/emit/CONTRACT.md` §1/§2/§3.1/§3.3/§3.4/§4/§5.8/§7/§8 逐行相同。

## 7. CLI、诊断与退出码

**本章：delta。** CLI 的**用法、行为矩阵、用法错误、退出码归属零变化**；变化只有一处诊断新增与两处 dump 词法。

### 7.1 用法

**不变。** 与 v0.2 §7.1 逐行相同（位置参数、`-o`、`-cp`、`--dump`、`--dump-after`、`--struct-limit`、`--help`／`--version`）。v0.3 **不加任何 flag**：没有 `--verify`、没有 `--recompile`、没有 `--compile`，也没有把编译门暴露成 CLI 的开关（产品保持零 JVM 运行时依赖）。

`--version` 的输出随 `Cargo.toml` 变成 `kurisu 0.3.0`（§10.7 的发布面要求 `tools/release_check.sh` 从 `Cargo.toml` 读版本，不再硬编码）。

### 7.2 行为矩阵

**不变。** 单类 0/2/3/4/5、批次 0/2/3/4/6/7 与 `7 > 6 > 4 > 0` 的聚合规则、summary 行的六个计数与格式、`--dump` 只服务单类、目录/jar 的 `-o` 必填，全部与 v0.2 §7.2 相同（ADR [0017](../adr/0017-multi-class-error-isolation.md)）。

v0.3 只**去掉一个类级失败面**：`<clinit>` 占位／渲染失败不再让类失败，改走 degraded（§7.4）。这是行为矩阵里唯一允许变化的格子。

### 7.3 用法错误

**不变。** 与 v0.2 §7.3 逐行相同（退出 2 的六种用法错误；库层的调用方违约返回 `Err`）。

### 7.4 诊断与汇总行

- `StaticInitDropped` 是 **warn（degraded）**：进 `CandidateReport.degraded`、进 summary 的 `degraded` 计数（按类去重）、进 `[degraded_codes]`；**不进** `[failure_codes]`、不计入类级失败、对退出码无贡献。
- 自足性失败（`StandaloneIllegal`）是 **error**：进 `[failure_codes]`、计入 `class_failures`、**不记 degraded**（ADR 0035 §4）。
- 四项糖的「保持脱糖」**不产生任何诊断**：没有新码、没有 degraded、没有 `skipped` 计数（ADR 0030 §0）。因此 `[diag_codes]` 不因糖而有新键。
- summary 行的六个键与顺序不变（`candidates`/`files`/`failed`/`skipped`/`placeholders`/`degraded`）。

### 7.5 `DiagCode` delta

| 动作 | 码 | 严重度 | 归属 stage | ADR |
| --- | --- | --- | --- | --- |
| **新增 1 个** | `StaticInitDropped` | warn（degraded） | `Prepare`（`prepare` 丢块）／`Inits`（接口前缀折叠不完整）／`Emit`（`render` 渲染失败） | 0029 |

- 总数 **51 → 52**，其余 51 个码的**名字、严重度、stage 归属、退出码贡献全部不变**；无删除、无重命名、无 severity 迁移。
- `Stage` 因此多一个成员 `Prepare`（`as_str` 为 `prepare`），排在 `Pass` 与 `Inits` 之间：`prepare` 的类级决策此前没有名字，丢块需要一个不说谎的落点。接口前缀折叠发生在 `inits`，所以用既有 `Stage::Inits`，不是 `Prepare`——上表这一行的三个归属就是「谁丢的谁记」。
- **不为糖新增码**（ADR 0030 §0），不为数组新增码（ADR 0031 决策三），不为拼写新增拒绝码（ADR 0033 §1 的 #92 修订），不为自足性新增 degraded 码（ADR 0035 §4），不为逃逸收窄新增码（#94）。
- 编译门的四桶与退出码（0/1 代码信号，2/3/4 harness 事故）**不是产品 `DiagCode`**，两者不得互相解释（ADR 0032 §4）。

### 7.6 dump

**delta，两处。**

- `body` section 的语句词法多两种：`case "…":`（`SwitchKey::Str` 的转义字面量）与 `assert c;` / `assert c : d;`（`Stmt::Assert`）。
- `--dump-after` 的合法值多一个 `string_switch`；`PassReport.passes` 的顺序随 `PassId::ALL` 变化（附录 A.1）。
- **`assert` 的可见面是 `--dump=body`，不是 `--dump-after`**：字段由 `prepare` 的规则 A 自然丢弃，所以 `--dump-after` 的既有合法值集合不变（ADR 0030 §3）。
- 其余 dump 规则（`cfg`/`values`/`region`/`body` 的通用格式、`CLI` 只服务单类、单元级 dump 只经库入口）不变。

## 8. 预算与回退

**本章：不变。**

不变量清单（一条不少，判据与常数指原处）：

1. 预算是**纯计数、单方法**的，四条降级链的顺序与阈值不变（ADR [0005](../adr/0005-method-budgets.md)）。
2. `Budget` 的字段集**零变化**：v0.3 不新增、不删除、不改默认值。`@Override` 的祖先遍历沿用 `HierarchyWalker` 的节点上限，不申请新字段（ADR 0030 §5）。
3. `PoolCursor` 的生命周期（每个输出单元新建一次、处理完即丢）与池预算的归属不变（ADR [0016](../adr/0016-classpool-read-contract.md) §6/§7）。
4. 四段降级链（结构 → 复制 → 类型 → dispatcher）与 `FallbackLevel` 的语义不变；`reasons` 仍是报告项（ADR 0005 的 v0.2 修订）。
5. 看门狗仍按**单元**（T2）与**方法**（T1/CI）各一套，阈值与可调环境变量不变。

v0.3 的影响只有一条**推论**：静态初始化丢弃与自足性降级都会**减少**方法级拒绝（类不再整类失败），因此 `placeholders` 的绝对值可能上升——这不是预算变化，是写出面变大（§11 R1/R2），记账归 §9.4，不归本章。

## 9. 验证与回归

**本章：重写。** 四层的**层数不变**（T0/T1/T2/T3，**不新建 T4**，ADR 0032 §1）；变的是每层的内容、计数与门的位置。

### 9.1 四层

| 层 | 位置 | v0.3 变化 |
| --- | --- | --- |
| **T0** | `tests/t0.rs`（单类 `[[case]]`）+ `tests/t0_units.rs`（单元 `[[unit]]`） | `[[case]]` 47 → **53**、`[[unit]]` 40 → **52**；编号矩阵 P1–P35 / N1–N23 共 **58 条**（35 正 / 23 负） |
| **T1** | `tests/golden.rs`（单类）+ `tests/golden_units.rs`（单元） | registry 30 → **38**；单类 golden 33 → **39**（`FIXTURES` 31 → 37） |
| **T2** | `tests/t2.rs`（10 个语料单元） | `schema = 3`；新增 `[<unit>.compile]` 子表；三条率 ratchet 不动 |
| **T3** | 固定抽样跑三家参考实现 | 不变（v0.1 §9.5） |

- **不新建 T4**：编译门是 T2 的一个计数维度，不是第五层（ADR 0032 §1）。
- **CI 与本地/发布前的分工不变**：CI 跑 `cargo test --workspace`（含 T0/T1 硬门）与 fmt/clippy/no-unwrap，**不跑 T2**；T2 是本地/发布前（语料 `local_only = true`）。

### 9.2 T0

- **计数（权威口径）**：矩阵编号 P1–P35 / N1–N23 共 **58 条**，由 **52 条 `[[unit]]` + 6 条 `[[case]]`** 组成，35 正例 / 23 负例。T0 一次完整跑含 **53 条 `[[case]]` + 52 条 `[[unit]]`**（v0.1 的 47 条单类用例不进 P/N 编号）。
  - `tests/t0_units.rs::MATRIX` 40 → **52**：P28–P32（5 正）、P33–P35（3 正，自足性）、N20（1 负）、N21–N23（3 负，自足性）。
  - `tests/t0.rs` 的 `[[case]]` 47 → **53**：P22–P27（6 正，单类）。
  - 正例 21 + 5 + 3 + 6 = 35；负例 19 + 1 + 3 = 23。
  - > **计数勘误（已回写）**：ADR 0036「后果」节曾把两类容器的合计写成 `MATRIX` 的增量（「`tests/t0_units.rs::MATRIX` 40 → 58」）；该句已在 ADR 正文回写为「`MATRIX` 40 → 52、`[[case]]` 47 → 53」，与本节一致。判决与用例文案仍以 ADR 0036 §2 的表为唯一来源。
- **用例来源**：P22–P35 / N20–N23 的文案与容器裁决由 ADR 0036 §2 给出，本规格不复制覆盖描述；P1–P21 / N1–N19 原样保留、只加不改。
- **四条口径**（ADR 0036 §2，原样执行）：每条糖的 fixture 自带「不可还原」方法；病态输入不新增改写种类（`[unit.mutate]` 的七种仍是穷举面）；降级用例的行为门只证**可运行**（`P29` 的 fixture 必须让被丢的副作用不可观察）；红→绿证据放提交说明，**不制造红提交**、**不用 `#[ignore]`**。
- **identity 组的声明耦合**（ADR [0019](../adr/0019-recompile-contract.md) §6.2）：单元用例的 `diagnostics` 出现 §6.1 的**四个 standalone 码**之一（`AnonymousShapeDiverged`／`LocalAnonEscaped`／`LocalClassHostFailed`／`LocalClassInLambda`）时，该用例**必须**声明 `identity` 组，由 `validate_cases` 在清单期断言（违者是矩阵错误，不是运行时失败）。既有触发面是 `AccessorKept`／`LocalInLambda`／`CaptureUnused`／`JarTree` 四条用例。identity 组钉 `N|`／`top`／`anonymous`／`local`／`simple`，条件加 `outer`／`outerSynthetic`；**不钉** `canonical`／类 `modifiers`／类 `isSynthetic`／默认 SUID。矩阵条数不因这条规则变化。

### 9.3 T1

- **增量（名字 + 计数）**：`tests/golden_units.rs::UNITS` 30 → **38**，新增 8 个：
  - 族 D：`DollarNames`
  - 族 B：`StaticInitDropped`
  - 族 C：`AnonInnerBase`、`OuterLevels`
  - 族 F：`OverrideShape`
  - 族 E：`SelfContainedLocal`、`SelfContainedInlinedAnon`、`SelfContainedStaticInit`
  以 `tests/golden_units.rs::UNITS` 为唯一事实；`N20`–`N23` 只进 T0（T1 恒为 exit 0，ADR [0024](../adr/0024-t1-unit-golden.md) §7）。
- **单类 golden**：`tests/golden.rs::FIXTURES` 31 → **37**（P22–P27 各一份 v0.1 风格 golden），golden 目录 33 → **39**。
- **被接受的 v0.1 churn**（ADR 0036 §3）：`SwitchString`（String switch 还原）、`WhileDoFor`（for 头）、`ArraysVarargs`（数组/帧）**必然变化**；`TryResources`／`TryResourcesFinally` 只在「读点闭包」改到单资源形态时变化；`TryResourcesMulti` 是新的必然面。理由：单类与批次共用同一套 pass 与 emitter，另开 fixture 只会得到两份同源 shape。
- **四类变化与责任族的对应**（提交拆分照这张表，**一个提交只准出现一类**）：帧解码 → 族 A；`$` 拼写 → 族 D；静态初始化 → 族 B；糖与形状 → 族 F。逐族的首当其冲 golden 见 ADR 0036 §3 的表。
- **四条纪律**：一个 pass/族一个提交，实现与 golden 同提交（`--bless` 仍不存在）；提交说明列 pass 名 + `out/` 变化文件数 + `body/` 变化 section 数 + 一句话理由；**大面积变化必须过机械谓词**并在提交里贴命令与结果（谓词是临时命令，**不入库**）；`@Override` 放最后，族内顺序为「帧解码 → 拼写 → 静态初始化 → for/括号 → TWR → assert → String switch → @Override」。
- **三形态与双跑保持全量**：`dir` / 规范 entry 序 jar / 逆序 jar + 库双跑 + CLI 对照，对每个单元全量跑；**不缩水**。
- **不做**：`plan.txt` 入 golden、`.class` 集合断言、`B|`/summary 进 T1（ADR 0024 的拒绝清单原样有效）。
- **实现期勘误**：`WhileDoFor` / `TypesMerge` 实测零变化（原 v0.1 fixture 未含触发形状），覆盖由 T0 的 `P22`–`P24` 与新增 T1 单类 golden `ForInitHeader` / `ArrayFrames` / `NewArrayOperand` 承担；`ArraysVarargs` 的变化来自族 F 的 `assert`，不是数组/帧形状。

### 9.4 T2（含语料整树可编译门）

- **语料不变**：10 个自足输入单元、`-cp` 的解压运行**恒空**（ADR 0026 §2）。v0.2 与 v0.3 的解压数字因此可比。
- **`schema = 3`**：`corpus/MANIFEST.toml` 新增 `[[deps]]`（`id`/`url`/`sha256`/`license`）与条目的 `compile_cp`；`corpus/baseline.toml` 每个单元多一张 `[<unit>.compile]` 与 `[<unit>.compile.codes]`。字段、恒等式与三类处置以 ADR 0032 §7 为**唯一来源**，本文件不复制字段表。
- **门的形状**（用户可见的那一层）：
  - 位置：T2 的一个计数维度，跑在**父测试进程**里、单元子进程成功返回之后，对 `out1` 跑**一次**整树 `javac`（`-Xmaxerrs 0`、三个编码属性、预建 `-d`、600s 硬超时）。
  - 读数：`errors`/`error_files` 与四桶的 8 个计数各自 ratchet ↓；`jdk`/`classpath`/`sources`/`maxerrors` 是等式；`stage`/`first`/`ms` 只报告。
  - 每次运行断言（不依赖 baseline）：`sources == [unit].files`、`maxerrors == 0`、`errors == sum([compile.codes])`、`errors == 四桶之和`、`errors == 0 ⇔ exit == 0`、`sources == 0 ⇒ errors == 0 && 四桶全 0`。
  - **空树单元**：`asm` 与 `edge_javac7` 的 `sources = 0`，**不启动 javac**（空 argfile 是 `exit 2`，会被误判成 harness 事故），表形状与其余单元一致。
  - **无白名单、无软轴**（ADR 0032 §10）：到不了 0 的单元只有两条处置——修（开票）或把现状签进 baseline 并在验收文档排除；门不读验收文档。
  - **下界证明（实现期勘误）**：原设想是 `should-stop=INIT` 下 FLOW 之后的诊断看不到、门的错误数是**下界**；JDK 8 的 `javac` 不接受 `-XDshould-stop=INIT`（实测 `shouldStopPolicyIfError=INIT` 会吞掉所有错），门当前跑完整 javac，`stage` / `errors` 的解释以完整 javac 为准。`stage` 翻面（`parse → enter/attr`）时 `errors` 上升是合法的，必须在 delta 表里解释。
- **起点表不复制**：第 1 次签名（零修复）的四桶读数与 6 个首签暴露单元的未知面，落 `docs/release/v0.3-acceptance.md` §4 的起点表；本文件只承诺「可达单元 → 0」这条终点；其余 5 个非空单元的现状按 ADR 0032 §10 签进 baseline 并在验收文档 §7 排除（M6 修订记录见 §1.2）。
- **三条率仍只 ratchet、不硬断言**：`failed`/`class_failures` ≤、`placeholders/methods` ≤、D+S ≤ +0.5pp、`degraded/decompiled` ≤，分母守卫 `methods ≥`、`decompiled ≥`（ADR 0026 §3）。**新增一条只写在验收文档、不进 harness 的线**：终签时三条率必须**各自仍满足 v0.2 的三条线**，且**不高于 v0.2 终值**（ADR 0036 §4）。中间重签允许越线但必须解释；不加容差带、不加第二个 baseline、不加 `KURISU_T2_ACCEPT` 开关。
- **重签纪律**：`schema = 3` 在**零修复**时首签（仪器校准，带起点表）；之后**每个修复族一次全量重签**（全量 + 单独提交 + 人工评审 + delta 表），子集运行**禁止** `KURISU_T2_UPDATE=1`（ADR 0026 §6）。每族的 delta 表只记编译面（`sources`/`errors`/`error_files`/四桶/`stage`），解压面按既有分类另表。
- **开发内环**：`KURISU_T2_CORPUS=a,b` 只跑指定单元、只比这些表，**不写 baseline**、不作任何档的退出条件。
- **侧车**：`target/t2/verdicts/<corpus>.tsv`（既有）与 `target/t2/compile/<unit>.tsv`（token 级，`file/line/col/kind/code/token`）**都不入 git、不设门、每次运行重写**。
- **时间与内存**：`[timing]` 只有 `total_ms`/`peak_rss_kb`；门本身 1–2 分钟（`rt` 热 3.5s / 冷 75.9s，600s 有 8 倍余量）。

### 9.5 T3

**不变**（v0.1 §9.5）：固定抽样、跑三家参考实现、分类同形/结构差异/语义差异/对方失败，只出 Markdown 报告，不设门，不复制代码。v0.3 不新增抽样面。

### 9.6 JDK 矩阵与 CI

- **硬轴不变**：Temurin 8.0.504+1；`javac -source 8 -target 8`；`jdk` 等式把补丁号钉死（变即重签）。**v0.3 只跑硬轴**，不加 JDK 25 的只读通道（ADR 0032 §10）。
- **CI 保持现状**（ADR 0036 §5）：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`tools/check_no_unwrap.py`、`cargo test --workspace`（含 T0/T1 硬门）。不加 T2 job、不把 `local_only` 语料拉进 CI。
- **`tools/release_check.sh` 长两处**：
  1. 版本断言从硬编码 `kurisu 0.1.0` 改为**从 `Cargo.toml` 读**（今天的值已错位，这是既有缺陷）；
  2. 末尾追加**全量 T2 对照**（`cargo test --release --test t2 -- --ignored --nocapture`，**不带** `KURISU_T2_UPDATE`），失败即整体失败；默认跑，只允许 `KURISU_RELEASE_SKIP_T2=1` 显式跳过并在结尾打一行醒目告警。
  - 脚本从约 30 秒变成 5–8 分钟；这是 v0.3 唯一新增的本地/发布前成本。
- **`.mise.toml` 是唯一版本源**。

## 10. 里程碑 M0–M6

**本章：重写。** 依赖图（M0 之后四路并行，M5/M6 串行收口）：

```text
M0 仪器进厂
 ├──► M1 形状与打印（族 A）────┐
 ├──► M2 类级失败面（族 B + C）├──► M5 验证齐套 ──► M6 语料验收与发布
 ├──► M3 独立回退面（族 D + E）┤
 └──► M4 四项糖（族 F）────────┘
```

**通用退出条件**（每档都要满足）：

1. `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`tools/check_no_unwrap.py` 全绿。
2. **T0 的 58 条矩阵不出现新的红**、T1 的三形态与双跑全绿（本档新增用例全绿，且新增用例与实现同提交）。
3. 本档新增/变更的 golden 都过了 §9.3 纪律 3 的机械谓词，并在提交说明里贴了命令与结果。
4. 不把已知失败藏进后续档：任何被降级的行为必须在 `degraded` 或诊断里可见。
5. 成功线（§1.2）只在 M6 判；中间档只要求「不越线」（`≤ baseline` 的 ratchet 不动，越线须在 delta 表解释）。
6. 每族一次**全量重签**（§9.4），delta 表随提交入库说明；子集运行不作退出条件。

### M0 仪器进厂

**交付**（零产品改动）：

- `schema = 3`：`corpus/MANIFEST.toml` 的 `[[deps]]` + `compile_cp`、`corpus/baseline.toml` 的 `[<unit>.compile]` 子表、`tests/t2.rs` 的 `SCHEMA = 3`。
- `tests/support/javac_gate/`：`mod.rs`（调用/超时/事故判定）、`buckets.rs`（四桶与文件归桶）、`probe/GateProbe.java`（运行期编译、`.class` 不入库）。侧车 `target/t2/compile/<unit>.tsv`。
- `tools/release_check.sh`：版本从 `Cargo.toml` 读 + 末尾全量 T2 段 + `KURISU_RELEASE_SKIP_T2`。
- `docs/release/v0.3-acceptance.md` 骨架（已存在）按 ADR 0036 §6 的八节复核一遍。

**验收**：

- **零修复首签**：`KURISU_T2_UPDATE=1 cargo test --release --test t2 -- --ignored --nocapture`（全量、单独提交），起点表（10 个单元的 `sources`/`errors`/`error_files`/四桶/`stage`）写进提交说明与验收文档 §4。
- 再跑一次**不带** `UPDATE` 的全量，对照基线绿（7 条恒等式 + ratchet）。
- 空树单元自证：`asm`/`edge_javac7` 的 `[compile]` 表 `sources = 0`、四桶全 0、`stage = "complete"`，且**没有启动** javac。
- 事故通道：故意删一个 `-d`、故意传坏 argfile，断言 `exit 2/3/4` 被当成 harness 事故（硬失败 + 打印完整命令行），不写 baseline。
- `tools/release_check.sh` 全绿（含新的 T2 段）。

**退出条件**：`schema = 3` 已签、起点表已入档、脚本可一键复现。**本档不许出现任何产品改动**（`git diff --stat src/` 为空）。

### M1 形状与打印（族 A）

**交付**：族 A 的两个子面——for 初始化器的 header 形态（`passes/loop_form.rs`，IR-B 不加变体）与数组/帧（`classfile` 的 `FrameType::Object(TypeRef)` 解码、`lift` 两处、`emit` 的两处括号）。

**并行性**：两个子面模块不重叠，可并行开工；一次全量重签（同一族）。

**验收**：

- T0：`P22`（case）、`P23`/`P24`（case）红→绿；`WhileDoFor`、`ArraysVarargs`、`TypesMerge` 的 golden 按机械谓词变化（新增 `for (` 头、新增括号、无 `[` 描述符词样）。
- T2 `[compile]` delta：`rt` 的 `syntax` 族主导下降；**for 头与数组描述符两条错误族归零**（map 记录的 817 与 349 个带错文件是起点，重叠 88）。
- 三形态与双跑全量绿。
- 机械谓词：`git diff -U0 tests/golden | grep '^+' | grep -v '^+++' | grep -vE 'for \(|\(new '` 只允许空（或逐条解释）。

**退出条件**：两条错误族在 `rt` 上归零；`errors`/`error_files` 与四桶 8 计数只降；不新增 `DiagCode`。

### M2 类级失败面（族 B + C）

**交付**：族 B（静态初始化：`prepare`/`inits`/`render`，`zero_value` 归位，`StaticInitDropped`）与族 C（嵌套外部实例：`CtorHead` 首参、`outer_index`/`outer_field_level`、匿名类 `new Base(){}`）。族内顺序：**匿名类内层父类 → 两层以上 `this$k`**（同判据、后者的样本依赖前者）。

**验收**：

- T0：`P25`/`P29`（族 B）、`P30`/`P31`/`N20`（族 C）红→绿。
- T1：`StaticInitDropped`、`AnonInnerBase`、`OuterLevels` 三个新 registry 项 + 三份 golden；`FieldsStatics`/`Enum`/`EnumComplex` 的 `static {}` 形态变化按族 B 的谓词审。
- T2 `[compile]` delta：`rt` 的 `EmitFailed` 面按 ADR 0029 的根因收敛（101 个「写出但 javac 拒」的 blank final）；`CtorUnrepresentable` 的匿名/两层两类根因行下降。
- **记账**：`StaticInitDropped` 只让 `degraded` 上升；类级失败只降不升（族 C 会让 67 + 5 条根因的类从失败转写出，`methods` 变大）。

**退出条件**：静态初始化不再构成类级失败；两层以上 `this$k` 的两个 JDK 样本转类级成功；`degraded` 的增长全部可归因到 `StaticInitDropped`。

### M3 独立回退面（族 D + E）

**交付**：族 D（`NameTable` 的三处拼写、`top_level_simple_name` 删除、声明名=文件名=二进制简单名）与族 E（自足性前置、逃逸判定收窄到打印面/两层、捕获遮蔽的名字查询与三种处置）。族内顺序：**拼写 → 自足性**（两者共用打印面，先定名字再判引用）。

**验收**：

- T0：`P28`（拼写）、`P33`–`P35` / `N21`–`N23`（自足性）红→绿；`N20` 不回归。
- T1：`DollarNames` + 三个自足性单元进 registry；`JarTree`、`AccessorKept` 的拼写变化按族 D 的谓词审；自足性 golden 断言输出里**不再出现**「独立回退类引用 `Host.Private`」的形态。
- T2 `[compile]` delta：族 D 只记「语法错消失」（不记「文件变绿」）；族 E 的 **degraded 降 / failed 升**单独成族、单独一张表（ADR 0036 §7）。
- 不新增诊断码；`LocalAnonEscaped` 的计数在全量语料上保持 0（javac 8 无可构造触发面）。

**退出条件**：整名扁平的拼写规则通过全部三形态；自足性失败一律落 `StandaloneIllegal` + 单元内引用闭包；捕获遮蔽不产生静默折叠。

### M4 四项糖（族 F）

**交付**：按 P0–P3 顺序——TWR 多资源（读点闭包 + 相邻层合并）→ `assert`（类级原子）→ String switch（`SwitchKey::Str` + 新 pass `string_switch`）→ `@Override`（只读存在性查询）。

**验收**：

- T0：`P26`（TWR）、`P27`（`assert`）、`P32`（`@Override`）红→绿；三条糖的「不可还原」方法在同一 fixture 里保持脱糖且行为一致（ADR 0036 §2 口径 1）。
- T1：`OverrideShape` 新 registry 项；`SwitchString`、`TryResources*` 的 golden 变化；`string_switch` 进 `PassId::ALL` 后 `PassReport` 顺序变化带来的 `.ir` 快照更新。
- T2 `[compile]` delta：TWR 的 19 条 javac 错误是**已知的必消项**；`@Override` 的错打只由门证明（golden 覆盖不到，§11 R9）。
- 机械谓词（各自一条，逐族提交）：`@Override` 的 diff 里除 `@Override` 行外为空；TWR 的 diff 只含 `try (` 资源列表；`assert` 的 diff 只含 `assert ` 语句；String switch 的 diff 只含 `case "…":`。

**退出条件**：四项糖全绿、`--dump-after` 的合法值多一个 `string_switch`、`--dump=body` 可见 `assert` 而 `--dump-after` 不变。

### M5 验证齐套

**交付**：`tests/golden_units.rs::UNITS` 30 → 38、`tests/golden.rs::FIXTURES` 31 → 37、golden 目录 33 → 39、`tests/t0_units.rs::MATRIX` 40 → 52、`tests/t0.rs` 47 → 53、`tests/fixtures/manifest.toml` 的 6 条 `[[case]]` + 12 条 `[[unit]]`。写测试面在本档收口（用例本身已在各族随实现落地）。

**验收**：

- T1：registry 与 `tests/golden/units/` 目录集合相等；三形态（dir / 规范 jar / 逆序 jar）逐字节一致；库双跑与 CLI 树一致；**有序**写出列表一致（集合相等不算）。
- T0：58 条全部可物化并断言（含 `outputs`、诊断多重集、summary 取值、`identity` 的声明耦合）；v0.1 的 53 条 `[[case]]` 同跑。
- 确定性：每个单元的三形态 + 双跑 + CLI 对照全量跑一遍，文件数逐单元记录。
- 全部新增用例的「红→绿」都能指到提交（ADR 0036 §2 口径 4）。

**退出条件**：T0 58 / T1 38+39 齐套且零失败；三形态全量绿。

### M6 语料验收与发布

**交付**：`docs/release/v0.3-acceptance.md` 的终签（八节按 ADR 0036 §6 写全）+ 发布面（§10.7）。

**验收**：

- **全量 T2**：`tools/release_check.sh`（含全量 T2 对照，**不带** `KURISU_T2_UPDATE`）全绿。
- **整树可编译（M6 修订口径，见 §1.2）**：可达的非空单元 `edge_javac8`、`edge_javac25`、`edge_javac8_extra` `errors = 0`、`error_files = 0`、`stage = "complete"`；`asm`/`edge_javac7` `sources = 0` 自证；其余 5 个非空单元（`jdk8_rt`、`guava`、`commons_lang3`、`jackson_databind`、`edge_javac8_nodebug`）以已签 baseline 残余在验收文档 §7 列为例外，原始「8 个非空单元全 0」目标移交 v0.4。
- **三条率（M6 修订口径，见 §1.2）**：各自满足 v0.2 的三条绝对线（`< 5%` / `< 3%` / `≤ 1.5%`）；高于 v0.2 终值的涨幅须逐项归因到写出面合法增长并记入验收文档 §5（不再作为签字否决项）。
- **T0/T1**：58 / 38+39 零失败。
- 验收文档的 §3 重签记录逐族齐全（日期、commit、为什么签、delta 表），§7 已知边界逐条有观测。

**退出条件**：验收文档签名完成；`Cargo.toml` → `0.3.0`；`README.md` 就位；annotated tag `v0.3.0` 打在 `main` 的合并提交上。

### 10.7 发布面（#91）

v0.3 只交付**最小发布面**，其余全部留 v0.4+ 产品化。四条交付：

| # | 交付 | 要求 |
| --- | --- | --- |
| 1 | `README.md` | **中文、指针型**：只写「这是什么、怎么构建、怎么跑、退出码表」；**不复制任何数字**（状态行除外），细节指 `docs/spec/kurisu-v0.3.md` 与 `docs/release/`。退出码表是唯一的表 |
| 2 | `Cargo.toml` → `0.3.0` | 与 tag 同名；`--version` 输出 `kurisu 0.3.0` |
| 3 | annotated tag `v0.3.0` | 打在 `main` 的合并提交上；**不补** `v0.1.0`/`v0.2.0` 历史 tag |
| 4 | `tools/release_check.sh` | 版本断言从 `Cargo.toml` 读（M0 已交付）；本档不新增门、不新增脚本、不新增 CI job |

**不做**（§12.2）：GitHub Release、跨平台预编译二进制、CI release workflow、`CHANGELOG.md`、产品代码 LICENSE、语料下载/校验脚本。分发面在定许可之前不开工。

## 11. 风险清单

**本章：重写。** 15 条，按「会不会直接让终签失败」排序。**R1 是头号风险**：v0.3 可能在「修好了」的同时签不了字。

| # | 风险 | 影响 | 缓解 | 触发信号 | 归属 |
| --- | --- | --- | --- | --- | --- |
| **R1** | **占位率余量只有约 45 个方法**（`docs/release/v0.2-acceptance.md` §7.2） | 任何让写出面变大的族都把绝对占位推高；分母守卫只保 `methods ≥`，不保证率 | 每次重签重算这条线；终签不达标时按 §12 的处置（开票修方法级根因，或缩回该族的写出面），**不许**改线 | `placeholders/methods` 在任一次 delta 表里越过 3% | M2/M3/M6 |
| R2 | 写出面合法增长把 `class_failures` 分子推高：自足性修好后 **degraded 降 / failed 升** | 类级失败率可能不降反升 | 两条记账规则分开成族（ADR 0036 §7）；类级失败线还有余量时不动 | 族 E 的 delta 表里 `failed` 跳升 | M3/M6 |
| R3 | 首签暴露 6 个未知单元的编译面 | 可能揭示超出 for/数组 98.4% 覆盖的新错误族，M1 的「一次清零」假设失效 | M0 的起点表就是风险输入（ADR 0036 §8）；新族按同一判据单独重签 | 起点表里任一新单元的错误族不可归因到 A–F | M0/M1 |
| R4 | 编译门原设计为**下界证明**（`should-stop=INIT`；实现期勘误：JDK 8 不可用，门跑完整 javac，见 §9.4） | `stage` 翻面时 `errors` 合法上升，与 ratchet「只降」冲突 | delta 表把翻面写成「语义缺陷第一次可见」；ADR 0032 §6 的翻面规则优先于 ratchet | 某次重签 `errors` 上升且 `stage` 变了 | M1–M4 |
| R5 | `rt` 13k 文件的整树重编译只在发布前门覆盖 | CI 看不见这条线，回归要等到 M6 | `release_check.sh` 默认跑 T2；跳过必须留告警 | `KURISU_RELEASE_SKIP_T2=1` 出现 | M6 |
| R6 | 大面积 golden churn（33 → 39 单类、30 → 38 单元） | 机械谓词是**临时命令**，漏一条就静默改语义 | 一提交一类（ADR 0036 §3 表）；提交说明必贴谓词命令与结果 | 某提交的 diff 里出现「不属于该族」的形状 | M1–M4 |
| R7 | `string_switch` 插进 `PassId::ALL` 第二位 | 所有 `PassReport` 顺序与 `.ir` golden 变化，容易与真正的形状变化混在一起 | 单独一个提交、单独一次重签；`.ir` 变化只允许 pass section 重排 | `--dump-after` 的既有取值出现内容 diff | M4 |
| R8 | 静态初始化丢弃必然丢副作用 | 行为门只证「可运行」，不证语义保真 | `P29` 的 fixture 让被丢副作用不可观察；验收文档 §7 记录这条偏差 | 有人把 `StaticInitDropped` 的 `stdout` 当语义证据 | M2/M6 |
| R9 | `@Override` 错打只由编译门发现（golden 里 0 个 `@Override`） | 错打会让 javac 报 "method does not override"，M6 才暴露 | `P32` 只证三种祖先形态与「接口声明类不打」；把门的 `symbol` 桶当第二探测器 | M6 的 `semantic` 桶出现 `method.does.not.override.superclass` | M4/M6 |
| R10 | 帧解码改变 `StackMapTable` 的证据面 | `frame_conflicts` 不再对数组帧判冲突 → cast 取舍大面积变化 | ADR 0031 决策三的失败口径；`TypesMerge` 与 `ArraysVarargs` 是主观测面 | 单元 golden 出现非括号/非 `for` 的 cast 变化 | M1 |
| R11 | for 头的「循环后的写也算引用」漏判 | 改成 `for (int i = …)` 后写 `i`，javac 拒 | `P22` 的第二个方法（拿不准就保持 `while`）是唯一防线；补一条单测 | `rt` 的 `cannot find symbol` 在 `i`/`j` 上出现 | M1 |
| R12 | T2 时间从 ~30 秒变成 5–8 分钟 | 本地内环的诱因变成跳过 | 开发内环用 `KURISU_T2_CORPUS`（不写 baseline）；跳过开关留告警 | 有人开始长期带 `SKIP_T2` | M0/M6 |
| R13 | Windows：argfile 相对路径 + `cwd = out1`、`-J` 不进 argfile、`-Duser.language=en`、路径长度 | 门在 Windows 上误报 harness 事故或读不到源 | ADR 0032 §3 的四条实测约束逐条实现；事故通道在 M0 就测 | 门的 `exit 2/3/4` 在 Windows 出现 | M0 |
| R14 | `$` 整名扁平与自足性的交互 | 「拼写对了但宿主不写出」，只剩 javac 符号错兜底 | 族 D 先于族 E（§10-M3）；单元内引用闭包只保证同一次运行 | 输出里有类名但 javac 报 `cannot find symbol` | M3 |
| R15 | `override_annotation` 需要在 `prepare` 前算完，单类与 batch 两条入口都要接 | 漏一条就整批不打 `@Override`，且 golden 只在单类面暴露 | 判定放在 `decompile_methods`（两条入口都经过）；`P32` 走单元容器 | 单元 golden 里 `@Override` 数量为 0 | M4 |

**R1 与 §1.2 的连接**（写进验收文档，防止 M6 的失败被误读成实现缺陷）：终签的第三条线（占位率）**可能因为写出面合法增长而失败**，而这不是 R1 之外的缺陷。处置顺序是：① 确认增长全部来自「失败转写出」；② 若率越线，把该族的写出面缩回（宁可留 degraded），或开票修方法级根因（`DropFrame` → `Unrepresentable` → `CopyBudgetExceeded`），**绝不改线**。

## 12. 先不做

**本章：delta。** v0.2 §12.1/§12.2 的清单**仍然有效**，除非下面 §12.1 明确解除；§12.2 是 v0.3 新排除的项；§12.3 是本 wayfinder effort 不做的事。

### 12.1 v0.2 的「先不做」被解除的部分

只有**四项糖**从 v0.2 §12.1 的清单里**移出**（它们现在是 v0.3 的交付）：String switch 还原、`assert` 还原、TWR 多资源、`@Override` 合成。其余仍然逐条有效，特别是：Java 9+、非 javac 字节码、注解输出、泛型 `Signature` 恢复、实例初始化块重建、`x++` 作值、abrupt finally、`MethodParameters`、`--stats`/`--summary`/`--bless`/`--dump-stmt`/`--verify`/`--recompile`、并行 worker、输出根清理、按文件增量重编译、zip 写入与加密、全语料语义等价、独立回退类的反射身份等价。

### 12.2 v0.3 新增的排除

- **lambda 体局部/匿名类的内联**（含 tier-2 例外）：ADR [0020](../adr/0020-lambda-body-host.md) §5 的 v0.3 复核结论不变，继续档 4 独立回退 + `LocalClassInLambda`（计 degraded，不设下降目标），排 v0.4+。
- **独立回退类的身份还原**：`EnclosingMethod`/`InnerClasses`/`ACC_SYNTHETIC`/`SourceFile` 在 `.java` 层不可声明，身份偏差是**永久接受**的边界（ADR 0019 §6.1–§6.3）；v0.3 不为它做产品工作、不设 standalone 目标、不加 degraded 码。
- **静态前缀上提**（CFR 式）：`<clinit>` 整体一个 `static {}`（ADR 0029 §1）。
- **`StaticInitPlan` 等静态初始化的 IR 节点**：`Option<Body>` + 一处局部事实已经足够。
- **接口静态初始化的整块丢弃**：前缀折叠是它的超集；第一条折不了时自然退化为丢块。
- **CFR 的 `throw` 桩**：javac 8 拒绝「不能正常完成」的静态初始化块。
- **把 TWR 拖进成员/继承解析**：不加 `AutoCloseable` 的继承查询（形态命中本身就是证据）。
- **`for` 初始化器的形状打磨**：提升候选的 header 相关性过滤、`int i; for (i = 0; …)` 的声明拆分保 `for` —— 不影响可编译性。
- **编译门的白名单**：不做「已知不可编译文件」豁免；到不了 0 的单元只有「修」或「签进 baseline + 验收文档排除」两条路。
- **T2 的 JDK 25 只读软轴**：数字与硬轴不可比，加一条只读通道等于多一份「看起来能比其实不能比」的数字。
- **T2 的子集写 baseline**：`KURISU_T2_UPDATE=1` 只允许全量运行。
- **为压率而修与可编译性/缺类无关的失败面**：v0.3 不设新率线（map #73）。
- **新失败率线**（类级失败 < 1%、占位 < 2%）：不在 v0.3。

### 12.3 本 wayfinder effort 不做

v0.3 的成品实现、开 PR、合并 `main`、语料全量验收执行、发布面落地（README 正文 / tag 打点 / 版本提交）。这些属于规格之后的实现 effort。本规格只到「照图能施工」。

## 13. ADR 索引

**本章：重写。** 0001–0036；**0018 号空缺**（未使用）。0029–0036 是本票定稿的 v0.3 决策面。

| ADR | 决策一句话 | 版本 |
| --- | --- | --- |
| [0001 IR 形状与模块边界](../adr/0001-ir-shape.md) | 两段式 IR（IR-A → Region → IR-B）；单 crate 模块树；异常表一等；确定性 dump。 | v0.1 |
| [0002 类型与表达式边界](../adr/0002-type-expression-boundary.md) | 引用取最具体、窄原始只认声明证据；`Signature` 只打印；糖只唯一；降级到方法级拒绝。 | v0.1（0023/0030 交叉引用） |
| [0003 控制流结构化](../adr/0003-control-flow-structuring.md) | ipdom follow + 自然循环 + outside-in；E/D/S 回退。 | v0.1 |
| [0004 输出层](../adr/0004-emit-output-layer.md) | `Unit` 类级根、`prepare` 输出选择、两遍名字解析、单类型 import。 | v0.1 |
| [0005 单方法预算](../adr/0005-method-budgets.md) | 纯计数、单方法、硬上限/软预算、四段降级链；v0.2 修订 `reasons` 为报告项、看门狗改按单元。 | v0.1 / v0.2 修订 |
| [0006 局部命名](../adr/0006-local-naming.md) | `names` 独占命名；`this` > LVT > `p/v/t`；方法内唯一。v0.3 修订 §1/§4（捕获遮蔽的改名后缀与折叠顺序）。 | v0.1 / v0.3 修订 |
| [0007 IR-A 写/数组/monitor](../adr/0007-ir-a-write-array-monitor-nodes.md) | `NewArray`/`FieldPut`/`ArrayStore`/`Monitor` 节点与 `SYNC`。 | v0.1 |
| [0008 lambda 与 invokedynamic](../adr/0008-lambda-invokedynamic.md) | 识别协议、`lambda` stage、捕获替换、匿名类回退。 | v0.1 / v0.2 修订 |
| [0009 异常/synchronized/TWR](../adr/0009-exception-synchronized-twr.md) | 处理器组为识别单元；折叠在 IR-B；失败脱糖；`$closeResource` 不认。v0.3 修订多资源的读点闭包与相邻层合并。 | v0.1 / v0.3 修订 |
| [0010 有界复制](../adr/0010-bounded-copy-value-ownership.md) | 值随块克隆、`def_block` 归属、`Phi` 补项。 | v0.1 |
| [0011 嵌套类与合成成员](../adr/0011-nested-class-synthetic-members.md) | 宿主壳、`this$k` → `Outer.this`；§3/§4/§5/§7 由 0015/0022 在 v0.2 取代或细化。 | v0.1（v0.2 修订） |
| [0012 构造器与初始化](../adr/0012-constructor-initialization.md) | `inits`、显式 `CtorCall`、字段初值、final/enum、`CtorUnrepresentable`。v0.3 修订 §7（隐藏参数掩码）。 | v0.1 / v0.3 修订 |
| [0013 v0.1 施工勘误](../adr/0013-v0.1-implementation-erratum.md) | 加法 IR 形状、Try 不变量松弛、D/finally/TWR 回退边界。 | v0.1 |
| [0014 输入单元模型](../adr/0014-input-unit-model.md) | 一次运行一个单元；身份取 `this_class`；排序/去重/跳过；`-cp` 惰性链；不合成壳。 | v0.2 |
| [0015 输出单元与局部/匿名类](../adr/0015-output-unit-local-anon.md) | 一最外层类一 `.java`；默认内联、独立回退；捕获折叠；形态阶梯 0–6。v0.3 修订 §5/§7/§8/§9（自足性、捕获遮蔽、逃逸收窄、访问器构造器）。 | v0.2 / v0.3 修订 |
| [0016 类池读取契约](../adr/0016-classpool-read-contract.md) | `ClassSource`/`ClassPool`/`PoolView`；只留元数据；四态与负缓存；`method_code`；walker 与预算。v0.3 修订 §5（只读按名枚举祖先成员，供 `@Override`）。 | v0.2 / v0.3 修订 |
| [0017 多类输入错误隔离](../adr/0017-multi-class-error-isolation.md) | 退出码 0/2/3/4/5/6/7 与 `7>6>4>0`；按产物结果；summary 行；写失败与 panic 隔离。 | v0.2 |
| [0019 整树重编译契约](../adr/0019-recompile-contract.md) | 整树一次 javac、全新空 `-d`；契约位；两条 classpath；回退名与跳号；五步门。v0.3 修订 §6.1–§6.3（三级身份偏差、声明耦合、永久接受边界）。 | v0.2 / v0.3 修订 |
| [0020 lambda 体宿主](../adr/0020-lambda-body-host.md) | v0.2/v0.3 都不内联，档 4 独立回退；前缀优先于集合；未来内联的两条硬约束。 | v0.2 / v0.3 复核 |
| [0021 枚举常量体](../adr/0021-enum-constant-body.md) | 带常量体的 enum 提升为 `enum`；常量列表与空 body `{}`；宽提升谓词；两个失败码。 | v0.2 |
| [0022 跨 classfile 合成成员](../adr/0022-cross-classfile-synthetic-members.md) | holder 分类；`access$` 内联/保留；`$SwitchMap` 还原/kept；`SyntheticPlan` 引用闭包。 | v0.2 |
| [0023 继承与类型边界](../adr/0023-inheritance-type-boundary.md) | 合并点证据序；三值子类型判定；极小可打印公共上界。v0.3 修订 §9（`@Override` 的只读存在性查询）。 | v0.2 / v0.3 修订 |
| [0024 T1 单元 golden](../adr/0024-t1-unit-golden.md) | 一单元一 golden（`out/` + `body/`）；三形态与双跑；有序写入计划；T1 只收 exit 0。v0.3 补指针（churn 与四条纪律）。 | v0.2 / v0.3 补注 |
| [0025 降级 enum 的 `$values()`](../adr/0025-degraded-enum-values.md) | 降级 enum 的 `$VALUES` store 内联成 `new E[]{...}`；其余引用显式失败。 | v0.2 |
| [0026 T2 单元 baseline 与 ratchet](../adr/0026-t2-unit-baseline-ratchet.md) | 一 corpus 一条目 = 一个单元；等式/≤/率/报告四层；侧车与翻转；单元看门狗。v0.3 升 schema 3、加重签时点指针。 | v0.2 / v0.3 修订 |
| [0027 T0 跨 classfile fixture](../adr/0027-t0-cross-classfile-fixtures.md) | `schema = 2` + `[[unit]]`；按退出码分档的语义门；病态输入由 javac 产物派生。 | v0.2 |
| [0028 `cmp` 折叠进分支](../adr/0028-cmp-sign-folded-into-branch.md) | `lcmp`/`fcmp*`/`dcmp*` 的符号结果只在分支里消费，`cmp` + `if<cond>` 折回源码比较。 | v0.2（补） |
| [**0029** 静态初始化丢弃](../adr/0029-static-init-drop.md) | 不做静态上提；写入检测下沉到 `<clinit>` 的 `putstatic`；静态初始化永不构成类级失败；接口前缀折叠。 | **v0.3** |
| [**0030** 四项糖的还原形态](../adr/0030-sugar-restoration.md) | 统一「识别不到就保持脱糖」；TWR 读点闭包 + 相邻层合并；`assert` 类级原子；String switch 进 `SwitchKey::Str` + 新 pass；`@Override` 只读查询。 | **v0.3** |
| [**0031** 数组类型的单一形态](../adr/0031-array-type-shape.md) | 数组是 `TypeRef` 的一等形态；描述符只在 `classfile` 边界解码一次；`new T[n]` 作操作数加括号；不新增码。 | **v0.3** |
| [**0032** T2 语料整树可编译门](../adr/0032-t2-compile-gate.md) | 门是 T2 的一个计数维度（不新建 T4）；`javax.tools` 探针一次；四桶与文件归桶；`schema = 3`；`compile_cp` 只服务门；空树 vacuously pass；无白名单。 | **v0.3** |
| [**0033** 类名的源码拼写](../adr/0033-dotted-or-flat-class-names.md) | 标记段边界的三段规则；声明名与文件名一律二进制简单名；唯一落点；拒绝面只留「整名非法」。 | **v0.3**（#92 修订） |
| [**0034** 嵌套外部实例的层级](../adr/0034-nested-outer-instance-levels.md) | `this$k` 的 `k` 是直接宿主的实例层；拆 `outer_index()`/`outer_field_level()`；读点折 `X.this` 不串接；`super` 首参同宿主才丢。 | **v0.3** |
| [**0035** 独立回退的自足性](../adr/0035-standalone-self-containment.md) | 打印面必须自足；独立档以自足为前置；不自足落档 5 `StandaloneIllegal` + 单元内引用闭包；类型变量 fail closed。 | **v0.3** |
| [**0036** v0.3 验证矩阵与重签纪律](../adr/0036-v03-verification-matrix.md) | 编译门先落地、`schema = 3` 零修复首签；T0 58 / T1 38·39；三条率 ratchet 不动、终签不得越线；CI 不变、`release_check.sh` 长 T2 段。 | **v0.3** |

**编号状态**：0029–0036 由本票定稿，无重编、无空缺、无合并。v0.2 §13 索引的 0001–0028 行与本节一致（0028 是 v0.2 的补录，编号顺序不连续于正文但无冲突）。

## 14. 决策落点矩阵

**本章：重写。** 21 张已关闭票 + 本票，到 ADR、修复族、模块、里程碑的落点。

| 票 | 决策 gist | ADR | 修复族 | 模块 | 里程碑 |
| --- | --- | --- | --- | --- | --- |
| [#74](https://github.com/sodekim/kurisu/issues/74) 研究 for 初始化器/数组/多维数组 | 三家靠「header 最多一条声明 / 同类型后缀合并」天然不打印重复类型；数组描述符在常量池边界解码一次；`new T[n]` 作操作数要括号 | —（研究） | A | — | M1 |
| [#75](https://github.com/sodekim/kurisu/issues/75) 研究静态初始化折叠与匿名类内层父类 | 静态前缀上提不是可编译性前提；真问题是 blank `static final` 写入检测不到、`<clinit>` 占位、匿名类 marker；判据改用隐藏参数掩码 | —（研究） | B/C | — | M2 |
| [#76](https://github.com/sodekim/kurisu/issues/76) 研究 lambda 体与两层以上 `this$k` | 三家 lambda 体内联在兄弟匿名类形态全部不可编译；`this$k` 的 `k` 是直接宿主的实例层 | —（研究） | —/C | — | M2 |
| [#77](https://github.com/sodekim/kurisu/issues/77) 研究四项糖 | 四项统一「识别不到就保持脱糖」；TWR 是唯一在修现存编译错的糖；`assert` 必须类级原子；`@Override` 要合成 | —（研究） | F | — | M4 |
| [#78](https://github.com/sodekim/kurisu/issues/78) 研究编译门分类与稳定性 | `-Xmaxerrs 0` + `javax.tools` 探针按 `compiler.err.*` 归 syntax/symbol/semantic 三桶（ADR 0032 补 `other` 兜底）；`should-stop=INIT` 让门只给下界 | —（研究） | —（仪器） | `tests/support` | M0 |
| [#79](https://github.com/sodekim/kurisu/issues/79) 可编译性门与 T2 集成 | 门进 T2 作 `[<unit>.compile]` 子表（schema 3）；8 计数 ratchet；0 错误是验收线；`compile_cp` 是第三条 classpath | 0032 | —（仪器） | `tests/t2.rs` + `corpus` | M0 |
| [#80](https://github.com/sodekim/kurisu/issues/80) for 初始化器的源码形态 | Java 8 的 `ForInit` 只两种合法形态；只把最长同质后缀放 header、前缀保序；循环后的写也算引用；拿不准保持 `while` | —（**无 ADR**：判据正文在 §4.2/§5.1） | A | `passes/loop_form` | M1 |
| [#81](https://github.com/sodekim/kurisu/issues/81) 数组类型打印与多维数组 | 数组是 `TypeRef` 一等形态；帧在 `classfile` 边界解码；`NewArray` 作操作数加括号；不新增 IR/DiagCode | 0031 | A | `classfile`+`lift`+`model`+`emit` | M1 |
| [#82](https://github.com/sodekim/kurisu/issues/82) 匿名类 `$N` 命名与 `$` 启发式 | 票面归因不成立；坏在签名渲染、类字面量、`NameTable` else 三处；`$` 分段全合法才嵌套、否则整名扁平 | 0033 | D | `emit/name_table` | M3 |
| [#83](https://github.com/sodekim/kurisu/issues/83) 静态初始化折叠与 static final 初值 | 不做静态上提；写入检测下沉到 `<clinit>` 的 `putstatic`；`<clinit>` 折不动统一降 degraded | 0029 | B | `prepare`+`inits`+`render` | M2 |
| [#84](https://github.com/sodekim/kurisu/issues/84) 匿名类继承内层父类与访问器构造器 | 判据统一为目标构造器的隐藏参数掩码；匿名写 `new Base(可见实参){}`、成员写 `super(rest)`；外来实例落档 5 | 0012 §7 + 0015 §8（修订） | C | `nest`+`local_class` | M2 |
| [#85](https://github.com/sodekim/kurisu/issues/85) lambda 体内联的契约 | v0.3 不内联，lambda 体宿主一律档 4；`lambda$` 前缀优先于集合；ADR 0020 §5 补两条硬约束 | 0020 §5（修订） | —（零工作） | `local_class` | — |
| [#86](https://github.com/sodekim/kurisu/issues/86) 两层以上 `this$k` 与 `Outer.this` 链 | 拆 `outer_index()`/`outer_field_level()`；外部实例字段按 `desc+final+synthetic` 识别；读点折 `X.this` 不串接 | 0034 | C | `nest`+`model` | M2 |
| [#87](https://github.com/sodekim/kurisu/issues/87) 独立回退类的身份偏差边界 | 身份偏差是**永久接受**边界；三级定门（反射/结构/编号）；T0 从「个案 identity」升级为声明耦合 | 0019 §6.1–§6.3（修订） | —（验证） | `tests/t0_units` | M5 |
| [#88](https://github.com/sodekim/kurisu/issues/88) 四项糖的还原形态与优先级 | 四项全进 v0.3；P0–P3 是施工顺序；TWR 读点闭包禁止半折；`assert` 类级原子；String switch 新 pass；`@Override` 只读查询 | 0030 | F | `passes`+类级步骤 | M4 |
| [#89](https://github.com/sodekim/kurisu/issues/89) 验证矩阵与重签纪律 | 编译门先落地、零修复首签 schema 3；T0 58 / T1 38·39；三条率 ratchet 不动、终签不得越线；`release_check.sh` 长 T2 段 | 0036 | —（验证） | `tests/*`+`corpus`+`tools` | M0/M5/M6 |
| [#91](https://github.com/sodekim/kurisu/issues/91) v0.3 发布面与文档 | 只交付最小发布面：中文指针型 README + `0.3.0` + annotated `v0.3.0` tag；其余留 v0.4+ | —（**无 ADR**：正文在 §10.7） | —（发布） | `README.md`+`Cargo.toml` | M6 |
| [#92](https://github.com/sodekim/kurisu/issues/92) 不可拼写类名的拒绝口径 | 标记段边界；不新增拒绝，只有整名非法仍是类级 `EmitFailed`；可见性归 #93、可解析性归编译门 | 0033 §1（修订） | D | `emit/name_table` | M3 |
| [#93](https://github.com/sodekim/kurisu/issues/93) 独立回退类引用宿主 private 嵌套类型 | 打印面必须**自足**；实测 72 文件/23 宿主；放宽可见性被拒；独立档以自足为前置，否则档 5 + 单元内引用闭包 | 0035 | E | `local_class` | M3 |
| [#94](https://github.com/sodekim/kurisu/issues/94) 逃逸判定的作用域与 8 个 `LocalAnonEscaped` | 判据收为两层、锚点收为打印面；8 例全是判据过宽；收窄后 rt 归零；档 3 与码保留为防御判据 | 0015 §8（修订） | E | `local_class` | M3 |
| [#95](https://github.com/sodekim/kurisu/issues/95) 内联捕获折叠的遮蔽 | 折叠前按名字查一次遮蔽；改名 / 保合成捕获成员 / 插快照局部三种处置；一律 warn/degraded、不新增码 | 0015 §5 + 0006 §1/§4（修订） | E | `local_class`+`names` | M3 |
| [#90](https://github.com/sodekim/kurisu/issues/90) 规格与里程碑收敛 | 本文件 | — | — | `docs/spec` | — |

**无 ADR 的七张票**（#80、#91 与 #74–#78 五张研究票）不占 ADR 号：#80 与 #91 的判据正文分别落 §4.2/§5.1 与 §10.7，研究票的结论落 `docs/research/` 与各 ADR 的事实底座。

## 附录 A：PASSES 注册表（v0.3）

### A.1 逐方法 pass（`PassId::ALL`，**15** 个）

| 顺序 | `PassId` | 字符串 | 职责 | ADR | v0.3 |
| ---: | --- | --- | --- | --- | --- |
| 1 | `Coalesce` | `coalesce` | LVT 区间内多个 `LocalId` 版本合并 | 0002/0006 | 不变 |
| **2** | **`StringSwitch`** | **`string_switch`** | **String switch 还原：父子两层 switch + `hashCode()` selector + `equals` 链 → `SwitchKey::Str`** | **0030 §2** | **新增** |
| 3 | `Accessors` | `accessors` | `access$` 内联 / `$access$NNN` 保留，写回 `SyntheticPlan` | 0022 | 不变 |
| 4 | `EnumSwitch` | `enum_switch` | `$SwitchMap` 还原成 enum case，或 kept/拒绝 | 0022 | 不变 |
| 5 | `TryResources` | `try_resources` | TWR：读点闭包 + 相邻层合并，禁止半折 | 0009 / 0030 §4 | **改** |
| 6 | `Finally` | `finally` | finally 折叠 | 0009 | 不变 |
| 7 | `Synchronized` | `synchronized` | monitor 配对合成 `Stmt::Synchronized` | 0009 | 不变 |
| 8 | `Names` | `names` | 唯一写 `VarTable.name` | 0006 | 不变 |
| 9 | `NewObject` | `new_object` | `new + dup + <init>` 合并 | 0002 | 不变 |
| 10 | `ShortCircuit` | `short_circuit` | 短路运算还原 | 0002 | 不变 |
| 11 | `Ternary` | `ternary` | `?:` 还原（带独立 `TypeVar`） | 0002/0023 | 不变 |
| 12 | `StringConcat` | `string_concat` | `StringBuilder` 链还原 | 0002 | 不变 |
| 13 | `LoopForm` | `loop_form` | `While` → `for`/增强 `for`；header 形态约束 | 0002/0003 + #80 | **改** |
| 14 | `ArrayInit` | `array_init` | 数组初始化语法（rank-1 规则不变） | 0002 | 不变 |
| 15 | `CompoundAssign` | `compound_assign` | 语句位 `x++`/`x += k` | 0002 | 不变 |

- `PassId::ALL` 是唯一注册表；`--help` 的 pass 列表、`--dump-after` 校验、`PassReport` 都读它。
- **`string_switch` 必须早于 `Names`**（它要吃掉 `decl M = -1` 与别名链这些合成变量），且紧跟 `Coalesce`（先让 `coalesce` 收过一次冗余副本）。
- `accessors` 与 `enum_switch` 的相对位置不变（`Coalesce` 之后、`TryResources` 之前，`accessors` 在前）；`CompoundAssign` 仍在最后。
- `passes::pipeline` 的方法级拒绝通道不变：任一 pass 返回 `Err(DiagError)` 即停止后续 pass、落占位体（构造器走 `ctor_stub`）。
- 外层 pass 不进入 `Lambda`/`MethodRef` 的嵌套 body。

### A.2 类级步骤（**不是** `PassId`）

| 步骤 | 位置 | 职责 | ADR |
| --- | --- | --- | --- |
| `assert` 还原 | `decompile_methods` 内、全 pass 链之后、`prepare` 与 `--dump=body` 投影之前 | 整类判定 → guard 换 `Stmt::Assert` → 删 `<clinit>` 的 `putstatic`；字段由规则 A 自然丢弃 | 0030 §3 |
| `@Override` 判定 | `decompile_methods` 内（有 `Ctx`/`TypeHierarchy`） | 只读祖先成员存在性查询，三态；`Yes` 才打；随 `MethodOutcome` 交 `prepare` | 0030 §5 |

两步都**不出现在** `--dump-after`；`--dump-after` 的合法值只多 `string_switch`。

### A.3 单元级 pass 链

```text
每个候选类的 body：PassId::ALL（15 个）
  → 类级步骤（assert 还原 + @Override 判定）
  → prepare（SyntheticPlan + 引用闭包；static_init 取舍与 StaticInitDropped；override_annotation 落 MethodDecl）
  → enum_body（每输出单元一次：分类、挂常量体、摘机器码、归整构造器）
  → local_class（每输出单元一次：分类、宿主、自足性前置、内联、独立回退、捕获折叠）
  → inits（接口前缀折叠与降级）→ emit
```

`enum_body`／`local_class`／类级步骤都不是 `PassId` 成员；`enum_body` 必须先跑，`local_class` 必须跳过已认领的 body（ADR 0021 §7）。v0.3 只插入「类级步骤」这一步，其余顺序与 v0.2 附录 A.2 相同。

## 附录 B：TOML schema（只给差异）

字段定义以 ADR 0026／0027／0032 为唯一来源；本附录只列 v0.2 → v0.3 的键面变化。

### B.1 `tests/fixtures/manifest.toml`

**`schema = 2` 不变。** 只增条目，不改字段：

- 6 条 `[[case]]`：`P22` ForInitHeader、`P23` ArrayFrames、`P24` NewArrayOperand、`P25` BlankStaticFinal、`P26` TryResourcesMulti、`P27` AssertStatement。
- 12 条 `[[unit]]`：`P28` DollarNames、`P29` StaticInitDropped、`P30` AnonInnerBase、`P31` OuterLevels、`P32` OverrideShape、`P33` SelfContainedLocal、`P34` SelfContainedInlinedAnon、`P35` SelfContainedStaticInit、`N20` AnonInnerBaseAccessor、`N21` StandaloneNotSelfContained、`N22` SelfContainedHostPlaceholder、`N23` SelfContainedMultiUse。
- 每条 `[[unit]]` 的 `identity` 按 §9.2 的声明耦合规则填（出现四个 standalone 码之一就必须声明）。
- `[unit.mutate]` 的七种不改（ADR 0027 §4）。

### B.2 `corpus/MANIFEST.toml`（**schema 2 → 3**）

```toml
schema = 3

[[deps]]
id    = "jackson_core"          # 门实际用的 compile_cp 里引用的名字
url   = "…"
source = "downloads/jackson-core-2.17.0.jar"   # corpus/ 下的本地副本
sha256 = "…"
license = "Apache-2.0"

[[corpus]]
id = "jackson_databind"
compile_cp = ["jackson_annotations", "jackson_core"]   # 其余单元为空数组
```

- 三个 `[[deps]]`：`jackson_core`、`jackson_annotations`（供 `jackson_databind`）、`failureaccess`（供 `guava`）；每条 `id`/`url`/`source`/`sha256`/`license` 非空并逐条校验（ADR 0032 §8）。`source` 与 `[[corpus]].source` 同形（`corpus/` 下的相对路径），让「门用哪个 jar」显式可读，不靠 URL 尾段猜。
- `compile_cp` 只服务**编译门**，不进单元枚举、不改类池、不喂给解压运行。
- `file_count`/`tree_sha256`/`sha256(source)` 三条校验不变（ADR 0026 §2）。

### B.3 `corpus/baseline.toml`（**schema 2 → 3**）

- schema 2 的每张表**全部字段不变**（等式/≤/率/报告四层与两侧车照旧）。
- 每个单元新增两张子表：`[<unit>.compile]`（`jdk`/`classpath`/`sources`/`maxerrors`/`errors`/`error_files`/四桶 8 计数/`stage`/`first`/`ms`）与 `[<unit>.compile.codes]`（`compiler.err.*` key → 条数）。字段定义、7 条恒等式与三类处置（等式/ratchet/报告）以 ADR 0032 §7 为准，本附录不复制。
- schema 2 文件不再存在；v0.2 的数字保留在 git 历史与 `docs/release/v0.2-acceptance.md`。

## 附录 C：契约勘误清单（按族分组，随该族的实现提交落地）

**与 v0.2 附录 C 的差异**：v0.2 的清单「随本规格同一提交落地」；v0.3 的清单**随各族的实现提交落地**——ADR 0029 §5、0030 §7、0031 后果节、0033、0035 都明写「本票不改文件」，而且 `src/ir/CONTRACT.md` §9 的变更规则要求「契约与形状同一次提交」。本规格**不改任何契约文件**，只出核对清单。

| 文件 | 位置 | 改动手稿 | 责任族 | 里程碑 |
| --- | --- | --- | --- | --- |
| `src/ir/CONTRACT.md` | §3.2/§3.3 的 `ClassRef` 与类型约定 | 补「数组描述符只作身份，转 `TypeRef` 时在 `classfile` 边界解码一次」；`TypeRef::Class` 不含描述符（ADR 0031 后果节记作 §3.2） | A | M1 |
| `src/ir/CONTRACT.md` | §5.1 `SwitchCase` | 加 `SwitchKey::Str`；`keys` 不变量扩成「int 升序 / `EnumConst` 保序 / `Str` 保源码顺序，一个 switch 只用一种 kind」 | F | M4 |
| `src/ir/CONTRACT.md` | §5.1 `Stmt` | 加 `Assert { cond, detail }` 与 dump 词法 | F | M4 |
| `src/ir/CONTRACT.md` | §5.1 `Stmt::For` | 加 `init` 的两种合法形态与「循环后的写也算引用」 | A | M1 |
| `src/ir/CONTRACT.md` | §5 `MethodDecl` | 加 `override_annotation: bool`（只决定打印，不参与决策） | F | M4 |
| `src/ir/CONTRACT.md` | §5 `ClassDecl.static_init` | 语义补「可整块丢弃 + blank final 补默认值」；明写**不引入** `StaticInitPlan` | B | M2 |
| `src/ir/CONTRACT.md` | §7 `DiagCode` | 新增 `StaticInitDropped`（warn/degraded），总数 52 | B | M2 |
| `src/ir/CONTRACT.md` | §7.0/§7.1 | `Stage` 的归属：`StaticInitDropped` 落 `Prepare`/`Emit` | B | M2 |
| `src/ir/CONTRACT.md` | §8.7 pass 名 | 加 `string_switch`；`PassId::ALL` 顺序 15 个 | F | M4 |
| `src/ir/CONTRACT.md` | §8.8 golden/dump | `case "…":` 与 `assert` 的词法 | F | M4 |
| `src/emit/CONTRACT.md` | §3.2 字段初值 | blank `static final` 由 `<clinit>` 写入满足；渲染失败补默认值并记 warn | B | M2 |
| `src/emit/CONTRACT.md` | §4.2 源码名 | **已落**（ADR 0033 落地时同步：三段拼写规则、声明名 = 文件名 = 二进制简单名、`top_level_simple_name` 已删）——族 D 只做实现核对，不再改契约 | D | M3（核对） |
| `src/emit/CONTRACT.md` | §5.1 类型 | `TypeRef::Class` 不含描述符；数组拼写「元素类型 + 每维 `[]`」 | A | M1 |
| `src/emit/CONTRACT.md` | §5.2 修饰符 / §5.3 声明 | `@Override` 单独一行、在修饰符之前；三处签名打印共用一处 | F | M4 |
| `src/emit/CONTRACT.md` | §5.5 语句 | 删「String switch 由糖降级为 `equals` 链，不进入 `Stmt::Switch`」；补 `case "…":` 与 `assert` | F | M4 |
| `src/emit/CONTRACT.md` | §5.6 表达式 | 数组访问/创建的括号规则；`assert` 字段丢弃由规则 A 自然完成，`prepare` 不特判 | A/F | M1/M4 |
| `src/emit/CONTRACT.md` | §6 失败与降级 | 「不变量违反 → 方法级 `Unrepresentable`」；自足性失败 → 类级 `StandaloneIllegal` | E | M3 |
| `GLOSSARY.md` | 新条目 | 修复族（本规格 §2.1，已在 #90 落地）；实现期补 blank `static final`／静态初始化丢弃的余项（ADR 0029 已落） | — | M0 |
| `docs/adr/*` | 状态与编号注记 | 0029–0036 定稿（本票已改，只改状态与编号注记） | — | — |

除此之外不改契约；ADR 0006/0009/0012/0015/0016/0019/0020/0023/0026/0027/0029/0030/0031/0033/0035 要求的形状与口径按本文件引用执行。

## 附录 D：与 v0.2 的兼容边界

v0.2 附录 D 的「单类逐字节不变」在 v0.3 **不再成立**——四项糖、静态初始化、数组打印、for 头、`$` 拼写都作用在单类路径上，而对应的 v0.1 golden（`SwitchString`/`WhileDoFor`/`ArraysVarargs`/`TryResources*`）**必然变化**（ADR 0036 §3）。v0.3 的承诺改成四条：

1. **CLI 不变**：参数面、用法错误、`--dump`/`--dump-after`/`--struct-limit` 的语义、`--help`/`--version` 的形状（值随版本变）全部与 v0.2 相同；**不加 flag**。
2. **退出码不变**：单类 0/2/3/4/5，批次 0/2/3/4/6/7，`7 > 6 > 4 > 0` 的聚合与 summary 行格式不变。**唯一的格子变化**：`<clinit>` 占位/渲染失败从类级失败（5/6）改为 degraded（0 贡献）。
3. **公开 API 不变**：`decompile`/`decompile_with`/`decompile_unit`/`run_cli` 的签名、`Options`/`BatchOutput`/`CandidateReport`/`Summary`/`UnitVerdict`/`Report`/`Totals`/`MethodReport` 的字段集不变。`PassId::ALL` 多一个成员、`DiagCode` 多一个成员属于同类扩展（v0.2 已有先例），不算形状变更。
4. **单类输入的跨 classfile 边界不变**：**无 `-cp` 的单类输入不引入任何跨 classfile 查询**。糖、静态初始化、数组、for 头、拼写、自足性全部在单文件内可判；`@Override` 的祖先查询与 `access$` 内联仍按 v0.2 的「有 `-cp`／有兄弟类才生效」划开。

**变化面的逐族清单**（单类输出会与 v0.2 不同的地方，全部有 ADR 授权）：

| 族 | 变化的形状 | 首当其冲的 golden |
| --- | --- | --- |
| A | `for (` 头；`(new T[n])[0]` 的括号；数组类型的拼写（不再出现描述符）；帧证据改变导致的 cast 取舍 | `WhileDoFor`、`ArraysVarargs`、`TypesMerge` |
| B | `static { }` 保留；blank `static final` 的声明与写入分家；折不动时丢块 + 默认值 | `FieldsStatics`、`Enum`、`EnumComplex`、`StaticInitDropped`（新） |
| C | 匿名类的 `new Base(args){}`；成员类的 `super(rest)`；两层以上 `this$k` 折 `X.this` | `AnonMemberBase`、`AnonLocalBase`、`OuterLevels`（新） |
| D | 嵌套/扁平的拼写；声明名与文件名改二进制简单名 | `DollarNames`（新）、`JarTree`、`AccessorKept` |
| E | 独立回退的前置与失败口径；捕获遮蔽的改名/保留合成成员 | 三个自足性单元（新）、`FoldLocal`、`FoldAnon` |
| F | `try (…)` 多资源；`assert`；`case "…":`；`@Override` | `SwitchString`、`TryResources*`、`OverrideShape`（新） |

**其余边界（不变）**：

- **T1**：v0.1 的单类 golden 树**布局与注册方式**不变（`tests/golden.rs` 仍是唯一 registry）；内容按上表 churn，churn 的评审纪律见 §9.3。
- **T2**：`schema = 2` 的 baseline 不再存在；v0.2 的数字只在 git 历史与 `docs/release/v0.2-acceptance.md`，不参与任何门。
- **诊断**：v0.1 的 23 个码与 v0.2 的 28 个码（共 51 个）的名字、严重度、stage 归属、退出码贡献全部不变；v0.3 只多 `StaticInitDropped`。
- **`$deserializeLambda$` / `$closeResource` / 注解 / `MethodParameters`**：与 v0.2 同口径（`@Override` 是唯一例外，见 §6.4）。
