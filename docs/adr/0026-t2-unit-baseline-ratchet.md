# T2 改为单元级输入后的 baseline 与 ratchet

状态：已接受（v0.2 规划，2026-12-11）。本 ADR 落定 [map #41](https://github.com/sodekim/kurisu/issues/41) 的票 [#51](https://github.com/sodekim/kurisu/issues/51)。输入是 [ADR 0014](./0014-input-unit-model.md)（输入单元）、[0015](./0015-output-unit-local-anon.md)（输出单元与形态阶梯）、[0016](./0016-classpool-read-contract.md)（类池预算）、[0017](./0017-multi-class-error-isolation.md)（批次失败语义与汇总键）、[0019](./0019-recompile-contract.md)（T2 不重编译）、[0021](./0021-enum-constant-body.md)/[0022](./0022-cross-classfile-synthetic-members.md)/[0025](./0025-degraded-enum-values.md)（degraded 形态、holder、enum）、[0024](./0024-t1-unit-golden.md)（T1 golden 与库级按单元入口）、v0.1 规格 §9.4 与附录 B.2/B.3/D.2/D.3、现有 `tests/t2.rs` 与 `corpus/baseline.toml`。本文只定 **T2 的语料形态、baseline schema 与 ratchet 语义**；不改产品代码，也不重开已定前提：map 的四条成功线、Java 8 / major 52、跨 classfile 输入单元、整树重编译门属于 T0/T1。

## 背景

v0.1 的 T2 是「一个 classfile 一个输入」：harness 把语料解包成目录，逐文件调 `decompile_with(&bytes, …)`，逐类双跑、逐类 120s 看门狗，汇总出 `corpus/baseline.toml`（每 corpus 一张计数表 + `failure_codes`/`diag_codes`/`reasons` 三张直方图 + `[timing]`）。它的分母是冻结的：`classes` 22,837、`in_scope` 22,777、`methods` 157,587 在 baseline 里都是等式门——因为 v0.1 已验收、产品不再动。

v0.2 换了两件事，这套口径整体失效：

1. **输入单元**（ADR 0014）：一次运行处理一个 classfile/目录/jar，内部按内部名字节序枚举候选类；`module-info`/`package-info`/multi-release/重复条目不是候选，`$SwitchMap` holder 既不是候选也不是跳过（ADR 0022）。「类」不再是调用单位，一批类的成败必须一起记。
2. **输出单元与形态阶梯**（ADR 0015/0021/0022）：一个最外层类一个 `.java`，成员/局部/匿名类折叠进宿主，不可内联的走**独立回退类**；写出即类级成功，只有「完全没有输出」是失败；`degraded` 另立一栏、不进失败分母。于是「`N` 个类产出 `N` 个文件」不再成立，`files ≤ decompiled`。

同时 v0.2 的成功线是要**动**的：类级失败 18.16% → <5%、方法占位 6.40% → <3%（map #41）。v0.1 的「`methods` 必须相等、所有码计数只降」建立在产品冻结上；一旦开始修 bug，写出面变大、`methods` 变大、`diag_codes`/`degraded` 也跟着变大——照搬会把 ratchet 变成「每次改进重签一遍基线」。

语料还有一处结构性问题被单类口径掩盖：`corpus/edge/classes` 下 5 个变体编译的是**同名** `edge.*` 类（javac8/javac25/javac8-nodebug 各 26 个同名；javac7 的 8 个是其中 8 个的子集）。逐文件语料没问题；作为一个单元，按 ADR 0014 §5 的同名规则要丢 60 个条目、`in_scope` 从 83 掉到 23，且 `javac7/` 的定位串排在 `javac8/` 之前，那 8 个 major 51 的副本会胜出。语料组织必须随输入模型一起改。

## 事实底座

- **v0.1 数字**（`docs/release/v0.1-acceptance.md` §2、`corpus/baseline.toml`）：22,837 个 class 条目、22,777 个 major 52、18,640 个产出源码、4,137 类级失败（18.16%）、`methods` 157,587 / `placeholders` 10,083（6.40%）、D+S 255+1,703（1.2425%）、60 个 `out_of_scope`、0 panic、双跑 22,837/22,837 一致。
- **v0.1 harness 形状**（`tests/t2.rs`）：`t2_full` 每个 corpus 起一个子进程（`t2_corpus_child`，为真实峰值 RSS），子进程逐文件 `decompile_with` 两次比指纹并写 fragment，主测试拼 baseline 后逐表比较；`KURISU_T2_UPDATE=1` 覆盖 baseline。
- **批次汇总键**（ADR 0017 §3）：`candidates`/`files`/`failed`/`skipped`/`placeholders`/`degraded`；`failed` 含写失败与级联失败，`skipped` 不含 holder，`degraded` 按类去重且只数已写出。
- **计数阶梯**（ADR 0014/0017/0022）：`classes` 是单元枚举到的 class 条目（multi-release 整片不进枚举）；`skipped` 是枚举到但结构上不尝试的条目（`module-info`、`package-info`、重复条目）；holder 是索引内非根类；`candidates = classes − skipped − holders`；`out_of_scope` 是按 §12 拒绝的 `UnsupportedVersion`；`in_scope = candidates − out_of_scope`。
- **成功线口径**（map #41、v0.1 规格 §9.4）：类级失败按 major-52 候选算；占位率按有 `Code` 的方法算，且只数写出源码里的方法；D+S 率同分母。
- **T2 不重编译**（ADR 0019 §6）：重编译门属于 T0/T1，T2 不新增身份指标。
- **库级按单元入口**（ADR 0024 §4）：实现票提供「接收已构建输入单元 + `Options`，返回逐候选类 `Report` 与 `Artifact`」的库入口，并与批次写出路径共用单元构建与 `ClassPool`。T2 消费该入口，不自己拼 CLI。
- **语料完整性**（`MANIFEST.toml` 注释、规格附录 D.2）：每个条目有 `source`（归档）的 `sha256`、`tree_sha256` = `sha256(relpath_utf8 || 0 || len_u64_be || bytes …)`（抽取目录内 `.class` 按相对路径排序）、`file_count`。5 个 file 类条目都是 jar；其中 commons-lang3 与 jackson-databind 的 jar 各带一条 `META-INF/versions/9/module-info.class`（v0.1 抽取时排除）。

## 决策

### 1 一个 corpus 条目 = 一个自足输入单元，baseline 只按单元聚合

- 每个 corpus 条目就是一次运行的全部输入：一个 jar（`kind = "file"`）或一个目录（`kind = "generated"`）。单元形态由 `kind` 推导（`file → jar`、`generated → dir`），**不写进 baseline**；语料变了靠 `MANIFEST` 的校验先炸。
- baseline 每个 corpus 一张表，只记单元级计数与直方图。**不记逐类行**：`candidates`/`failed`/`skipped`/`files`/`folded`/`degraded` 只在单元级存在；成员/局部/匿名类会被折叠成别的类的输出，逐类入 baseline 既昂贵又与「一个类一次调用」的旧语义混淆。逐类精确性是 T1（ADR 0024）与 T0（#53）的职责，T2 是统计门。
- **逐类 verdict 侧车**（不设门、不入 git、不参与 ratchet）：每次单元运行把 `(内部名, verdict, 码)` 写到 `target/t2/verdicts/<corpus>.tsv`，按内部名字节序排序、`/` 分隔、TSV 三列。`verdict` 取 `output`（有自己写出的 `.java`）/ `folded`（无自己文件但有输出，折叠进宿主）/ `failed`（无输出）；`码` 列在 `failed` 时是根因码，其余是空串或 degraded 命中的 warn 码（多码以 `,` 连接、按码字典序）。
- **翻转清单**：相邻两次运行按内部名对齐，报 `fixed`（failed → 非 failed）、`broken`（非 failed → failed）、`moved`（非 failed → 非 failed 但 verdict 或码变了）三类，默认各打印最多 20 条加总数。侧车缺失或语料变更时只打印 `n/a`，不是失败。它回答「这次改动具体动了哪些类」，`failed` 的计数门回答「总量有没有回退」。
- 一个 corpus 条目不允许跨变体混装：**`edge_javac` 拆成 5 个条目**——`edge_javac8` 26、`edge_javac25` 26、`edge_javac8_nodebug` 26、`edge_javac8_extra` 5、`edge_javac7` 8，合计仍 91；每个各自一个目录单元、各自 `file_count`/`tree_sha256`。理由见「背景」：混装会按同名规则丢 60 个条目（剩 31 个候选），并让 8 个 major 51 副本胜出，in-scope 覆盖从 83 塌到 23。
- **v0.3 的门依赖不改变单元形态**：编译门的依赖是 `MANIFEST.toml` 的 `[[deps]]` 与条目的 `compile_cp`，只服务可编译性计数，不进单元枚举、不改类池（[ADR 0032](./0032-t2-compile-gate.md) §8）。`MANIFEST.toml` 升 `schema = 3`。

### 2 输入形态：file 类跑 jar、generated 跑目录

- `kind = "file"` 的条目把 `source` 指向的 jar 直接当输入单元（rt/commons/guava/jackson/asm，共 5 个单元）；`kind = "generated"` 把 `subdir` 指向的目录当单元（5 个边缘变体）。T2 因此真的走 jar 枚举与 `this_class` 读取，而不是「解包后的目录」。
- **完整性从单元本身重算**：`file_count` = 单元内 `.class` 条目数（`META-INF/versions/**` 按 ADR 0014 整片不计）；`tree_sha256` 对单元内 `.class` 条目按 entry 名排序算同一个摘要；另校验 `source` 的 `sha256`。解包目录不再是 T2 的输入，`subdir` 对 file 条目退化为「本地抽取位置」的说明（抽取器仍可写，harness 不读）。
- 两条 `META-INF/versions/9/module-info.class` 被整片忽略，各单元一条 `UnsupportedMultiRelease` warn；asm 的顶层 `module-info.class` 是 `UnsupportedEntry` 跳过条目。因此 `commons classes = 403`、`asm classes = 39`，与现有 `file_count` 一致。
- **解压运行的 `-cp` 恒空**：v0.2 不引入兄弟 jar（会改语料组成）。jackson-databind 的缺失依赖走 `ClassPool` 的 `Missing` 负缓存，这是保守面；`-cp` 正例归 #53 的 T0 矩阵。v0.3 起**编译门**可以按单元的 `compile_cp` 拿到依赖，那是第三条 classpath，只服务可编译性计数，不喂给解压运行（[ADR 0032](./0032-t2-compile-gate.md) §8）。
- **语料不变式**（每次运行断言，不靠 baseline）：全语料 `DuplicateClass`、`MissingHost`、`MisplacedClass` 必须为 0；`UnsupportedEntry` 只允许 asm 那 1 条；`UnsupportedMultiRelease` 只允许 commons/jackson 各 1 条。出现即硬失败——它们说明语料装配或同名/宿主解析坏了，不是统计波动。
  - **M5 验收勘误（只改本句的期望值，不改不变式）：**「只允许 asm 那 1 条」只对顶层 `module-info` 成立。rt/commons/guava/jackson 各有 23/18/15/20 个 `package-info.class`，按 ADR 0017 §3 与规格 §9.2 P17 是**每个条目一条** `warn[UnsupportedEntry]`，实测共 77 条。harness 因此断言 `UnsupportedEntry == 单元内按名跳过的条目数`（`DuplicateClass == 0` 时即 `skipped`，期望值由单元清单现场算出），见 `docs/release/v0.2-acceptance.md` §1.1。
- **`MANIFEST.toml` 升 `schema = 2`**：条目 6 → 10（5 jar + 5 边缘变体），`subdir` 对 file 条目可选；5 个新 `tree_sha256` 必须由生成器重算（相对路径基线变了，不能从旧摘要拆）。
- **v0.3 升 `schema = 3`**：新增 `[[deps]]`（`id`/`url`/`sha256`/`license`）与 corpus 条目的 `compile_cp`；`file_count`/`tree_sha256`/`sha256` 三条校验不变（[ADR 0032](./0032-t2-compile-gate.md) §8）。

### 3 baseline 的分层 ratchet 语义

三类数字，三种处置。

**等式（输入形状）**：`rev`、`classes`、`skipped`、`holders`、`candidates`、`out_of_scope`、`in_scope`、`parsed`、`parse_failures`，以及恒为 0 的 `panics`。它们只随语料或单元装配变化。

**≤（固定分母的失败）**：`failed`、`class_failures`。分母被等式锁死，计数比较就是率比较。`sum(failure_codes) == failed` 由恒等式保证，逐码不单独设门——根因构成变化由 `failed` 与 `[failure_codes]` 的 delta 报告呈现。

**率（会增长的分母）**：

- `placeholders / methods` ≤ baseline 率；
- `(fallback_duplication + fallback_dispatcher) / methods` ≤ baseline 率 + 0.5pp（沿用 ADR 0003 与规格 §9.4）；
- `degraded / decompiled` ≤ baseline 率——防作弊：不许靠把失败类全变成独立回退来换 `failed` 下降；
- 分母守卫：`methods ≥ baseline.methods`、`decompiled ≥ baseline.decompiled`。修好一个类级失败会让 `methods` 变大，这是唯一允许的方向。
- 率为 0/0 时记 `0.0`（`asm` 与 `edge_javac7` 的 `in_scope`/`methods` 为 0），与 v0.1 的 `fallback_rate` 一致。

**报告（不设门）**：`files`、`folded`、`[timing]`、`[diag_codes]`、`[degraded_codes]`、`[reasons]`。它们随写出面增长；每次运行打印与 baseline 的 delta，重新生成 baseline 时必须人工评审并在提交说明里带上 delta 表。

**编译面（v0.3 起，第三类）**：等式 `jdk`/`classpath`/`sources`/`maxerrors`；ratchet ↓ `errors`、`error_files` 与 `syntax|symbol|semantic|other` 的 `*_errors`/`*_files`；报告 `stage`/`first`/`ms`/`[compile.codes]`。字段与恒等式见 [ADR 0032](./0032-t2-compile-gate.md) §7。

### 4 schema 2/3 的字段与恒等式

每个 corpus 表：

| 字段 | 定义 | ratchet |
| --- | --- | --- |
| `rev` | manifest 的 `rev` | 等式 |
| `classes` | 单元枚举到的 class 条目数（multi-release 不计） | 等式 |
| `skipped` | 枚举到但不尝试的条目：`module-info`、`package-info`、重复条目 | 等式 |
| `holders` | `$SwitchMap` holder 数（索引内非根类） | 等式 |
| `candidates` | `classes − skipped − holders` | 等式 |
| `out_of_scope` | `UnsupportedVersion` 候选（§12 语义外） | 等式 |
| `in_scope` | `candidates − out_of_scope` | 等式 |
| `decompiled` | `in_scope − class_failures` | 断言；`≥` 由 `class_failures` 蕴含 |
| `class_failures` | `in_scope` 里没有任何输出的候选 | ≤ |
| `failed` | 没有任何输出的候选（含 `out_of_scope`）；= ADR 0017 的 `failed` | ≤ |
| `files` | 写出的 `.java` 数（= 输出单元数，含独立回退类） | 报告 |
| `folded` | `decompiled − files`（折叠进宿主、无自己文件的候选） | 报告（断言） |
| `methods` | 写出候选类里带 `Code` 的方法数（含折叠类） | 分母守卫 `≥` |
| `placeholders` | 同上范围里的占位体数 | 率 |
| `fallback_none` / `fallback_duplication` / `fallback_dispatcher` | 同上范围的方法回退级别计数 | 率（D+S） |
| `degraded` | degraded 形态写出的候选类数（按类去重） | 率（`/decompiled`） |
| `parsed` / `parse_failures` | 全部 class 条目的 cafebabe 解析结果 | 等式 / 恒 0 |
| `panics` | 逐类 panic 数 | 恒 0 |
| `[failure_codes]` | 每失败候选恰好一个根因码 | 报告（`sum == failed`） |
| `[diag_codes]` | 本次运行的全部诊断（warn+error，含单元级） | 报告 |
| `[degraded_codes]` | degraded 候选命中的 `(类, 码)` 对 | 报告 |
| `[reasons]` | 方法级预算/structure 原因 | 报告 |
| `[timing]` | `total_ms`、`peak_rss_kb` | 永不设门 |

每次运行都断言（不只对比 baseline）：

1. `classes == parsed + parse_failures`，`parse_failures == 0`；
2. `classes == skipped + holders + candidates`；
3. `candidates == out_of_scope + in_scope`；
4. `in_scope == decompiled + class_failures`；
5. `failed == out_of_scope + class_failures`；
6. `decompiled == files + folded`；
7. `sum(failure_codes) == failed`；
8. `degraded ≤ sum(degraded_codes)`（一个类可命中多个 warn）；
9. `panics == 0`。

- `failure_codes` 与 `diag_codes` **刻意重叠**：前者是「每个失败候选的根因」这一唯一事实，后者是「本次运行发了哪些诊断」的普查。既有类级原因码（`EmitFailed`、`CtorUnrepresentable`）与批次码（`MissingHost`、`UnsupportedVersion`、`EntryUnreadable`、`InternalPanic`、`WriteFailed`）都进 `failure_codes`，一张表就是失败构成。
- multi-release 条目**不在** `skipped` 里：ADR 0014 §3 规定它们不进枚举，所以只体现为单元级 `UnsupportedMultiRelease`；`skipped` 只数枚举到而不尝试的条目。这是对 ADR 0017 §3 列表的口径收窄，不改其 `skipped` 字段语义。
- **退出码不入表**：它由计数推导（有写失败 7、有 `failed` 6、有占位 4、否则 0），harness 断言批次结果与推导一致；退出码矩阵归 #53。
- `methods` 与 v0.1 同源（只数写出面），但写出面现在包含折叠类——折叠类的方法确实出现在宿主 `.java` 里，必须进分母。
- **不设 `[pool]` 分布段**：类池的 6 个码进 `[diag_codes]`，加载/查询/命中的分布不是门，也不为它单开一节（修订 ADR 0016 §后果）。

**schema 3（v0.3）**：schema 2 的每张表不变，另加每单元一张 `[<unit>.compile]` 与 `[<unit>.compile.codes]`；字段、恒等式与三类处置见 [ADR 0032](./0032-t2-compile-gate.md) §7。

### 5 成功线只是验收线，T2 只做 ratchet

- T2 **不硬断言** `<5%`、`<3%`、`≤1.5%`。首个 v0.2 baseline 的 `class_failures` 仍在两位数百分比，硬断言会让 T2 从第一天就红，并诱导「先做一个通不过的临时门」。
- T2 在汇总行打印三个率（`class_failures/in_scope`、`placeholders/methods`、D+S 率）与对应验收线，供人一眼比对；绝对值由 v0.2 验收文档（仿 `docs/release/v0.1-acceptance.md`）与 #54 的规格 §9.4 管。
- 不加 `KURISU_T2_ACCEPT` 之类的开关：平时没人跑的开关会腐烂。
- 编译面的 v0.3 成功线（非空单元 `exit 0`）同理，只在规格与验收文档判，不在 T2 断言（[ADR 0032](./0032-t2-compile-gate.md) §2）。

### 6 增量 ratchet：按 corpus 子集，类子集不可比

- 全量运行（`cargo test --release --test t2 -- --ignored`）是门。`KURISU_T2_CORPUS=jdk8_rt,guava` 只跑指定单元、只与这些表比较，是开发内环；未知 id 硬失败。
- **子集运行禁止 `KURISU_T2_UPDATE=1`**：harness 直接拒绝，否则一次局部运行会用不完整结果覆盖全量基线。baseline 只能由全量运行生成。
- **不做类级子集**：把 jar 切成「只跑这些类」的子单元会改变宿主/兄弟类可见性（`MissingHost`、`access$`、`$SwitchMap` 还原），数字与全量不可比。写进 ADR 是为了堵住「更快的 T2」这个念头。
- **baseline 再生纪律**：只 `KURISU_T2_UPDATE=1` + 全量；生成后人工评审；单独一个 commit；提交说明带每 corpus 的 delta 表（哪些计数降、哪些升、为什么）。「只降不升」由第 3 节的门具体执行，纪律只兜底。delta 表出现 `stage` 翻面（如 `parse -> attr`）时，`errors` 的上升必须被解释为语义缺陷第一次可见，而不是回归（[ADR 0032](./0032-t2-compile-gate.md) §6）。
- **v0.3 的签名时点与终签线（[ADR 0035](./0035-v03-verification-matrix.md) §1/§4）**：`schema = 3` 在**零修复**时首签（校准仪器，带起点表），之后每个修复族只允许让 8 个编译面计数下降；三条率在中间重签允许越线但必须解释，且**终签不得越过 v0.2 的三条验收线**——这一条只写在验收文档，T2 不硬断言（§5）。

### 7 确定性：单元双跑、单元看门狗、单元计时

- **双跑整个单元**：同一单元跑两次到两个全新 `-o`（`target/t2/<corpus>/out1`、`out2`，每次运行前清空；失败时保留供调试）。比较三项：**有序写出列表**（相对 `-o`、`/` 分隔、按写入计划顺序，契约见 ADR 0024 §5）、每个文件的 `sha256`（按相对路径排序后累积）、全部计数。任一项不同即硬失败。这既保留 v0.1 的「双跑一致」承诺，也覆盖只在 2 万类规模才暴露的 zip 顺序 / `HashMap` 迭代 / 预算缓存问题。
- **看门狗按单元**：整个单元在子进程里跑，默认 1800s（`KURISU_T2_WATCHDOG_SECS` 可调），超时硬失败、不 skip。per-class 120s 随「逐类调用」一起消失，不保留。编译门的子进程在父进程侧、单独 600s 超时（[ADR 0032](./0032-t2-compile-gate.md) §3），不进单元看门狗。
- **`[timing]` 只剩单元级**：首次运行的 `total_ms` 与子进程 `peak_rss_kb`。v0.1 的 `p50/p99/max` 建立在逐类样本上，批次模式没有这个样本面，删掉而不是造一个替代。永不设门。
- 子进程仍按 corpus 起，理由不变：真实峰值 RSS 与单单元隔离（单元构建、看门狗、panic 兜底都在子进程内）。

## 考虑过的选项

- **baseline 按 class 逐行**：被拒。22,837 行、每次真实改进都是数万行 diff；折叠类的 verdict 要另造语义；精确性已有 T1/T0。
- **保留单类口径的 T2 扫**：被拒。单类路径的回归面由 T0/T1 的 v0.1 golden 与 fixture 覆盖；保留要付 2× 成本，且两个口径的数字不可比。
- **一个文件里并存新旧两段**：被拒。跨口径比较会让「18.16% → x%」变成假 ratchet。
- **`edge_javac` 保持一个单元**：被拒。实测会丢 60 个条目、`in_scope` 83 → 23，且 major 51 副本胜出。
- **给 edge 变体改独立包名**：被拒。字节与 `tree_sha256` 全变，破坏 #39 的语料记录。
- **T2 继续跑解包目录**：被拒。map 明确要 jar 级输入；jar 形态还顺带覆盖 MR entry 的处理。
- **两种形态都跑**：被拒。T1 已在 fixture 规模钉了「目录 / 规范序 jar / 逆序 jar 逐字节一致」，T2 再跑一遍是 2× 成本买重复证据。
- **分母用 `candidates` 或 `files`**：被拒。前者让 `asm`/`edge_javac7` 永远 100% 失败；后者把折叠类排除在分母外，把失败率修饰得比实际好看。
- **沿用 v0.1 的全计数门（`methods` 相等、每码 ≤）**：被拒。修好一个类级失败会让这些数合法增长，ratchet 退化成每次重签。
- **全率化**：被拒。`failed` 的分母被等式锁死，率化没有收益，反而给根因迁移开后门。
- **允许类级子集**：被拒。缺宿主/兄弟类会改变语义，产出不可比数字。
- **子集也允许写 baseline**：被拒。一次局部运行会静默覆盖全量基线。
- **T2 硬断言三条成功线**：被拒。首个 v0.2 baseline 达不到，会逼出临时门。
- **加 `KURISU_T2_ACCEPT` 开关**：被拒。平时没人跑的开关会腐烂；验收判据归验收文档与规格 §9.4。
- **T2 重编译输出树**：被拒。ADR 0019 已定 T2 不重编译，重编译门在 T0/T1。
- **保留 per-class 看门狗**：被拒。批次里没有逐类调用点；按单元看门狗 + 双跑足够暴露爆炸点。

## 后果

- `tests/t2.rs` 整体重写：逐文件调用换成「按单元跑两次 + 比较有序列表/文件哈希/计数」；`CorpusBaseline` 换 schema 2；`compare_corpus` 按第 3 节分层；新增 verdict 侧车与翻转报告；`KURISU_T2_CORPUS` 支持逗号分隔且与 `KURISU_T2_UPDATE` 互斥。
- `corpus/MANIFEST.toml` 升 `schema = 2`：6 条 → 10 条，`subdir` 对 file 条目可选，5 个新 `tree_sha256` 由生成器重算。
- `corpus/baseline.toml` 升 `schema = 2`，由 v0.2 实现首次全量运行生成；schema 1 文件不再存在（git 历史与 `docs/release/v0.1-acceptance.md` 保留数字）。
- v0.2 规格 §9.4 与附录 B.2/B.3/D.2/D.3 由 [#54](https://github.com/sodekim/kurisu/issues/54) 按本文重写：删「逐 class 调 `decompile_with`」与 per-class 看门狗，换成本文的单元流程、字段表与分层 ratchet。
- 修订 [ADR 0005](./0005-method-budgets.md) §测量与基线：`reasons` 从计数门改为报告项，per-class 看门狗改为单元看门狗，`[timing]` 去掉按方法的 p50/p99/max。
- 修订 [ADR 0016](./0016-classpool-read-contract.md) §后果：6 个 pool 码进 `diag_codes` 报告项，不设 `[pool]` 分布段。
- GLOSSARY 增加**基线**与**翻转**两条术语；**降级**/**候选类**/**失败类**/**跳过条目**的定义不在此重开。
- 已知风险：rt.jar 作为单个单元会让一次运行持有 19.5k 个候选类的上下文，内存与时间 ×2（双跑）；`files` 写盘在 Windows 上受路径长度限制。两者由 `[timing]`、看门狗与 `WriteFailed` 在首次全量运行时暴露，不设预算门（ADR 0016 的预算按输出单元生效）。
- 本票只出 ADR + 术语 + 票/地图记录；harness 与 manifest 的落地归 v0.2 实现工作，不在本票。

## 参考

- [map #41](https://github.com/sodekim/kurisu/issues/41)
- 票 [#51](https://github.com/sodekim/kurisu/issues/51)
- ADR [0005](./0005-method-budgets.md) / [0014](./0014-input-unit-model.md) / [0015](./0015-output-unit-local-anon.md) / [0016](./0016-classpool-read-contract.md) / [0017](./0017-multi-class-error-isolation.md) / [0019](./0019-recompile-contract.md) / [0022](./0022-cross-classfile-synthetic-members.md) / [0024](./0024-t1-unit-golden.md)
- v0.1 规格 §9.4 与附录 B.2/B.3/D.2/D.3（`docs/spec/decompiler-v0.1.md`）
- `docs/release/v0.1-acceptance.md` §2
- `tests/t2.rs`、`corpus/baseline.toml`、`corpus/MANIFEST.toml`、`corpus/edge/generate.py`
