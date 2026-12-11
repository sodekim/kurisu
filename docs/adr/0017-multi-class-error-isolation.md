# 多类输入的错误隔离与退出码

状态：已接受（v0.2 规划，2026-12-11）。本 ADR 落定 [map #41](https://github.com/sodekim/kurisu/issues/41) 的票 [#49](https://github.com/sodekim/kurisu/issues/49)，事实底座来自 [ADR 0014](./0014-input-unit-model.md)（输入单元的分界）、[ADR 0015](./0015-output-unit-local-anon.md)（输出单元、形态阶梯与批次 6）、[`docs/research/cli-layout.md`](../research/cli-layout.md) §4/§6.4 与 v0.1 规格 §7.2。本文只定**失败语义、诊断聚合与 CLI 退出码**；输入发现、输出布局、局部/匿名类形态不在这里重开。

固定前提：跨 classfile 输入单元、显式可重复 `-cp`、单入口自动识别 class/目录/jar、单类输入保持 v0.1 行为、Java 8 / major 52。ADR 0014 的「单元级失败退出 3 且不写文件」与 ADR 0015 的「写出来就算类级成功、批次新增 6」保持有效；本文只把它们收敛成一张可施工的矩阵。

## 背景

v0.1 的退出码是单类语义：0 成功、2 用法错误、3 输入/版本错误或写失败、4 方法占位、5 类级失败。v0.2 一次运行处理目录或 jar，`decompile_with(&bytes, …)` 的「一个输入一个类级结果」不再够用：一个坏 class 不能毁整批，但「批次完成」也不能掩盖「有类没写出来」。

ADR 0014 已经把失败分成两层：**单元级**（位置参数读不到、不是 classfile/zip、目录不可读、zip 损坏、空单元、`-cp` 无效）在反编译前中止、退出 3、不写文件；**逐类**（major≠52、条目损坏、同名冲突、`module-info`/`package-info`、`MissingHost`、`MisplacedClass`）记诊断、跳过、批次继续，具体退出码留给本票。ADR 0015 又引入了批次 6（至少一个类完全没写出）与 degraded 计数，但没有定义 6 与 4 的优先级、写失败怎么隔离、stderr 要不要汇总。

参考实现没有可照搬的答案：CFR 的运行期失败一律退出 0；Vineflower 扫描期坏 class 整批中止；Procyon 逐 entry 打栈后继续、退出 0；三家都没有「失败清单 + 非 0 退出码」。kurisu 需要自己定义一张**产物结果驱动**的矩阵，而不是复制 0/1 二值。

## 事实底座

- **v0.1 矩阵**（`docs/spec/decompiler-v0.1.md` §7.2）：0 成功；2 用法；3 输入/版本错误或写失败；4 方法占位（仍写完整源码）；5 类级失败（不写）；panic 兜底 5。`-o` 已存在目录覆盖，写入走同目录临时文件 + rename。
- **当前代码**：`Output::exit_code()` 只把方法级 error 折成 4，类级失败以 `Err` 返回、CLI 再把非 `InvalidClassfile` 的类级失败折成 5（`src/drive.rs`、`src/main.rs`）。这是一条**单类**聚合路径，批次不能直接复用。
- **ADR 0014 的分界**：单元级 = 「这份输入根本不是我们理解的那个东西」；逐类 = 「输入是我们理解的东西，但其中某些类不可处理」。被跳过的条目既不进枚举，也不进查找表，也不参与同名判定。
- **ADR 0015 的口径**：写出就算类级成功；只有「该类完全没有输出」算类级失败；独立回退/`CaptureDiverged` 记 warn + degraded，不进失败率分母；`MissingHost` 跳过算类级失败；宿主失败时局部/匿名类随宿主失败。
- **研究的落点**：目录/jar 的 entry 解析失败只影响该类；写文件用临时文件 + rename；诊断/失败清单按输入顺序稳定输出；不要在没有产物时返回 0。

## 决策

### 1 退出码矩阵：单类与批次分开

| 码 | 含义 | 单类输入 | 目录/jar |
| --- | --- | --- | --- |
| 0 | 完成；允许 warn、degraded、独立回退、重复条目丢弃 | 是 | 是 |
| 2 | 用法错误（未知选项、缺 `-o`、`--dump` 与批次同用、`-o` 指向文件等） | 是 | 是 |
| 3 | 输入单元/解析面不可用，或输出根预检失败；**处理前中止、不写任何文件** | 是 | 是 |
| 4 | 完成，但至少一个写出的类含方法占位体 | 是 | 是 |
| 5 | 类级失败（单类）；或未隔离的顶层 panic（任何模式） | 是 | 仅 panic |
| 6 | 批次完成，但至少一个候选类没有任何输出 | **否** | 是 |
| 7 | 批次完成，但至少一个输出文件/包目录写失败 | **否** | 是 |

- **5 的类级失败是单类专属，6 是批次专属。** 目录/jar 下即使一个文件都没写出，也走 6：输入单元已经被理解，只是每个类都没产出。这样 CI 能区分「路径/格式给错」（3）与「输入对但全部失败」（6）。
- **5 的 panic 兜底是 v0.1 的例外**：批次里单元构建、输出根预检、汇总等未隔离阶段的 panic 仍返回 5（内部错误），不归 6；逐类 panic 才走 `InternalPanic` + 6。
- **3 只在处理前中止。** 位置参数不可读、既不是目录也不是 classfile/zip、目录不可读、zip 无 EOCD/中央目录损坏、单元里没有任何候选类、任一 `-cp` 条目无效、输出根 `-o` 预检失败都在这一档。3 保证没有产物。
- **7 与 3 的分界是「预检」还是「逐文件」。** 输出根 `-o` 在开始处理前创建/验证，失败是 3；处理过程中某个包目录或 `.java` 文件创建/写入失败是 7，即使它是本次第一个失败、实际写出 0 个文件，也不改判 3。
- **优先级**：批次完成后的多种结果同时出现时取 `7 > 6 > 4 > 0`。有任一写失败 → 7；否则有任一候选类无输出 → 6；否则有任一方法占位 → 4；否则 0。3 提前中止，不会与其他结果并存。
- **2 不变**：v0.1 的用法错误清单原样保留；ADR 0014 新增的「目录/jar 缺 `-o`」「目录/jar + `--dump`」「`-cp` 缺值/空串」都归 2。
- **0 允许非致命诊断**：degraded、`DuplicateClass`、`MisplacedClass`、`UnsupportedMultiRelease`、`CaptureDiverged` 等都不单独抬高退出码。

### 2 失败判定按产物结果，不按诊断电平

退出码只回答「有没有本该写出的产物缺失或写失败」，不看诊断是 warn 还是 error。`DuplicateClass` 是 error（丢了一个重复条目），但保留项已经写出，所以退出 0；`MisplacedClass` 是 warn，类按 `this_class` 正常写出，也是 0。反过来，`UnsupportedVersion`、`InvalidClassfile`、`MissingHost` 都让候选类没有输出，计入 6。

| 情形 | 归类 | 产物 | 批次退出贡献 |
| --- | --- | --- | --- |
| 位置参数读不到 / 不是目录、classfile、zip / 目录不可读 / zip 损坏 / 任一 `-cp` 无效 | 单元级 | 无 | 3（处理前中止） |
| 单元里没有任何候选类（空目录、只有 `module-info`/`package-info`/multi-release 条目） | 单元级 | 无 | 3 |
| `-o` 已存在但不是目录 | 用法错误 | 无 | 2 |
| 输出根 `-o` 预检失败（不存在且创建失败，或目录不可写） | 输出根预检 | 无 | 3 |
| 批次候选类 `major != 52` | 逐类失败 | 跳过该类 | 6 |
| 批次候选类损坏/截断 | 逐类失败 | 跳过该类 | 6 |
| 枚举后读取该类字节失败 | 逐类失败 | 跳过该类 | 6 |
| `MissingHost`（成员/局部/匿名类宿主不在单元内） | 逐类失败 | 跳过该类 | 6 |
| 宿主类级失败，随宿主失败的成员/局部/匿名类 | 级联失败 | 随宿主不写 | 6（逐个计入失败） |
| 同名冲突：保留首个，其余条目丢弃 | 跳过条目 | 保留项写出 | 0 |
| `MisplacedClass`（条目路径与 `this_class` 不符） | 诊断 warn | 按 `this_class` 写出 | 0 |
| `META-INF/versions/**` | 跳过条目（**不计 `skipped`**，只报一条单元级 `UnsupportedMultiRelease`） | 忽略 | 0 |
| `module-info.class`、`package-info.class` | 跳过条目（warn `UnsupportedEntry`） | 忽略 | 0 |
| 非 class 文件 | 不收、不诊断 | 无 | 0 |
| 方法占位体 | 方法级降级 | 写出完整源码 | 4 |
| 独立回退 / `CaptureDiverged` 等 degraded 形态 | warn | 写出 | 0（计入 degraded） |
| 输出文件/包目录写失败 | 写失败 | 该文件未写出 | 7 |
| 批次逐类捕获的 panic | 逐类失败 | 跳过该类 | 6 |
| 单类输入 `major != 52` / 损坏 | 输入/版本错误 | 无 | 3（v0.1 的 `InvalidClassfile`） |
| 单类输入类级失败 | 类级失败 | 无 | 5 |
| 单类输入写失败 | 写失败 | 无（或旧文件保留） | 3（v0.1 文案） |

- **空单元的定义是「没有任何候选类」**，不是「所有候选类都失败」。一个 jar 里有 100 个 major-53 class、没有 major-52，仍然有 100 个候选类，走 6；一个空目录或只含 `module-info.class` 的目录走 3。这是对 ADR 0014「一个可反编译类都没有」的操作化定义：版本不符的条目仍是候选类，只是逐类失败。
- **候选类 = 通过结构过滤、真正进入反编译尝试的 class 条目。** `module-info`/`package-info`/multi-release/重复条目不是候选类；`major != 52`、头部损坏、`MissingHost`、随宿主级联的类都是候选类。
- **`DuplicateClass` 的严重度与退出码分离是刻意的**：诊断电平表达「这条输入有冲突」，退出码表达「本次有没有产物缺失」。两者混在一起会让一个已经完整写出的批次因为重复条目变红。

### 3 失败计数与批次汇总

批次结束时在 stderr 最后一行输出固定格式的汇总：

```text
kurisu: summary: candidates=<n> files=<n> failed=<n> skipped=<n> placeholders=<n> degraded=<n>
```

| 字段 | 定义 |
| --- | --- |
| `candidates` | 结构过滤后真正尝试反编译的候选类数；含 `major != 52`、损坏条目、`MissingHost`、随宿主级联的类 |
| `files` | 实际成功写出的 `.java` 文件数 |
| `failed` | 完全没有任何输出文件的候选类数；含自身失败、级联失败与写失败 |
| `skipped` | 有意不尝试的 class 条目数：`module-info`、`package-info`、重复条目。multi-release 版本条目**不**计入：整片多版本切片只报一条单元级 `UnsupportedMultiRelease`（规格 §9.2 P16、`manifest.toml` 的 `MultiRelease` 行为 `skipped=0`） |
| `placeholders` | 写出源码中的方法占位体数量 |
| `degraded` | 以 degraded 形态写出的候选类数，按类去重；含独立回退、保留合成捕获成员、`CaptureDiverged` 等 warn 档，不含方法占位 |

> **v0.2 修订（[ADR 0022](./0022-cross-classfile-synthetic-members.md) §10）**：`degraded` 也含 `AccessorKept`（保留访问器调用 + `$access$NNN` helper）与 `EnumSwitchKept`（保留 int switch + 自类 map 字段）；`skipped` 不含 `SwitchMapHolder`（它是索引内的非根类，不参与任何汇总栏）。

- 每个候选类最终要么有输出、要么在 `failed` 里；`candidates - failed` 是有输出的候选类数。`files` 通常小于它，因为成员/局部/匿名类会折叠进宿主文件。
- `failed` 包含写失败：一个类的源码已经生成但文件没写成功，仍然「没有任何输出」。
- `degraded` 只统计**已写出**的类；源码生成后写失败的类不重复计入 degraded。
- `placeholders` 只统计**已写出**的源码；失败类的占位体不计。
- 批次模式**总是**打印汇总，即使全成功（全 0 失败）。单类输入不打印汇总，保持 v0.1 的静默。
- 单元级 3 与用法错误 2 不打印汇总：批次处理没有开始。
- 汇总只写 stderr，不写 stdout，不写文件；不引入 `--summary` / `--stats` / `summary.txt`。stdout 在目录/jar 模式始终为空。

### 4 诊断聚合与顺序

- **单元级诊断先于逐类诊断**（如 `UnsupportedMultiRelease`），逐类诊断按 ADR 0014 的确定顺序（类内部名字节序；同名以定位串打破平局）流式输出。
- **exit 3 不保留已收集的条目诊断**（M4c 决定）：单元级中止是「处理前」的一行错误，进程还没进入批次输出阶段，所以 `warn[UnsupportedEntry]`/`UnsupportedMultiRelease` 这类已经收集的 warn 不打印——否则 3 会出现「warn 说完就错误退出」的半截输出，与「3 没有产物」的口径冲突。信息不丢：中止消息里点名被跳过的条目（`input contains no Java 8 classes (2 skipped: module-info.class, p/package-info.class)`），T0 的 `OnlySynthetic` 仍只锁一条 `error[InvalidClassfile]`。
- 最后一行是批次汇总；之前是诊断行。没有单独的失败清单文件。
- **失败按根因报一行**：宿主类级失败只报宿主自己的 error；随宿主失败的成员/局部/匿名类计入 `failed`，不再逐个打诊断。`MissingHost` 是各自独立的根因（宿主本来就不在单元里），仍每类一行。写失败只在失败的目标文件上报 `WriteFailed`；因宿主写失败而不再写的依赖类计入 `failed`，不重复报。
- 处理顺序保证宿主先于依赖类：宿主写失败后，依赖类不再写出，也不产生独立文件。
- 诊断行沿用 v0.1 的 `severity[Code] stage subject bci=… block=…: message` 形状；不含时间戳、颜色、进度条，也不自动拼接输入文件的绝对路径。
- 单类输入的 stderr 行为不变：诊断照旧，没有汇总行。

### 5 写失败隔离与输出目录策略

- **输出根预检**：目录/jar 在开始逐类处理前创建 `-o`（若不存在）并验证为可写目录；失败 → 3、不写文件。`-o` 已存在但是普通文件 → 2（ADR 0014）。
- **逐文件原子写**：每个 `.java` 先写同目录临时文件，再 rename 到目标；失败删除临时文件，记 `WriteFailed`，继续处理其余类，最终 7。已成功写出的文件不回滚、不删除。
- **覆盖策略**：已存在的普通 `.java` 文件按 v0.1 覆盖。
- **目标路径异常**：目标是目录、只读文件、或无法创建 → 该文件 `WriteFailed`，继续，最终 7。
- **符号链接**：目标 `.java` 是符号链接时拒绝写入并记 `WriteFailed`，不跟随，避免写出 `-o` 之外。`-o` 本身是指向目录的符号链接时允许（用户显式指定的输出根），其余路径规则不变。
- **不做全批回滚**：跨文件的「宿主没写出、独立类已写出」由处理顺序避免（宿主先于依赖类）；一旦宿主失败，依赖类不再写。已经写出的独立根保持原样。
- **7 不因「本次一个文件都没写出」改判 3**：3 只用于处理前中止；逐文件写失败无论第几个都是 7。

### 6 panic 隔离

- 批次逐类处理用 `catch_unwind`（`AssertUnwindSafe`）兜住单个类的 panic，记 error `InternalPanic`，跳过该类，继续批次，最终 6。panic hook 仍按 v0.1 静默，只输出诊断行。
- 单类输入保持 v0.1：顶层 `catch_unwind` 兜底，输出 `kurisu: internal error (panic): …`，退出 5。
- 隔离不改变质量门：T2 的 `panics == 0` 仍然成立；`InternalPanic` 计入失败与 `failed`，不是「忽略」。
- 逐类隔离只包围单类反编译，不包围单元构建、输出根预检与汇总；这些阶段的 panic 仍走顶层兜底，退出 5（任何模式）。

### 7 诊断码、严重度与触发

| 码 | 电平 | 触发 | 批次退出 |
| --- | --- | --- | --- |
| `MisplacedClass` | warn | 条目路径与 `this_class` 不符；类按 `this_class` 写出 | 0 |
| `DuplicateClass` | error | 两条条目自称同一内部名；保留排序在前者，其余跳过 | 0 |
| `UnsupportedMultiRelease` | warn | 单元含 `META-INF/versions/**`；整片忽略，一条单元级诊断 | 0 |
| `UnsupportedEntry` | warn | `module-info.class` / `package-info.class` 按名跳过，各一条诊断 | 0 |
| `UnsupportedVersion` | error | 批次候选类 `major != 52`；跳过该类 | 6 |
| `MissingHost` | error | 成员/局部/匿名类的宿主不在输入单元内；跳过该类 | 6 |
| `InvalidClassfile` | error | 批次候选类损坏/截断；单类输入仍按 v0.1 退 3 | 6 |
| `EntryUnreadable` | error | 枚举后读取该类字节失败 | 6 |
| `WriteFailed` | error | 输出文件或包目录创建/写入失败 | 7 |
| `InternalPanic` | error | 批次逐类捕获的 panic | 6 |

- 这些码的最终命名与严重度由本文钉住；落点是 `src/diag.rs` 与新批次聚合层。
- `UnsupportedVersion` 只在批次出现；单类输入的非 52 继续用 `InvalidClassfile` + 3，保持 v0.1 不变。
- `WriteFailed` 与 `InternalPanic` 只在批次出现；单类输入分别保持 v0.1 的 `cannot write` + 3 与顶层 panic + 5。
- `EntryUnreadable` 与 `InvalidClassfile` 分开：前者是字节取不到（I/O 竞态/权限），后者是字节拿到了但 class 结构不合法；两者的原因码不同，T2 才能区分。
- `DuplicateClass` 是 error 但不抬高退出码，理由见 §2。

### 8 单类输入不变

单类输入继续走 v0.1 矩阵：0 成功、2 用法、3 输入/版本错误或写失败、4 方法占位、5 类级失败、panic 5。没有汇总行，没有 6/7，`--dump` 行为不变。批次的聚合逻辑必须是 CLI/批次层的新路径，不能改变 `Output::exit_code()` 对单类的语义。

### 9 与既有 ADR 的关系

- **ADR 0014**：单元级 3 与逐类跳过的分界不变；本文补上逐类的退出码与汇总。
- **ADR 0015**：批次 6 保留；`MissingHost` 算类级失败、degraded 不进失败率分母的口径不变；本文补上 6 与 4 的优先级、写失败 7 与诊断粒度。
- **ADR 0011/0012**：类级失败原因码（`EmitFailed`、`CtorUnrepresentable`）继续按原语义映射；批次里它们让候选类无输出，计入 6。
- **map #41 的 fog**：输出目录的覆盖/冲突/符号链接策略由本文 §5 收口，不再单开票。
- **#51**：T2 的 `failed` / `degraded` / `placeholders` 计数以本文定义为准；#52/#53 用本文的汇总键与诊断顺序写 golden/fixture；#54 的 v0.2 规格直接引用本文的矩阵。

## 考虑过的选项

- **批次复用 5**：被拒。5 是「单类、无输出」；批次里其他类可能已经写出，5 无法表达部分成功。
- **批次全失败时退回 3**：被拒。3 表示输入单元本身不可用；「输入对但每个类都失败」是 6，CI 需要区分。
- **写失败复用 3**：被拒。3 的保证是「处理前中止、不写任何文件」；逐文件写失败时已经可能有产物。
- **写失败复用 6**：被拒。磁盘/权限问题与反编译失败混在一起，CI 无法区分。
- **按诊断严重度决定退出码**：被拒。`DuplicateClass` 是 error 但类已写出；让批次变红会惩罚一个完整产物。
- **只在失败时打印汇总**：被拒。没有 `--stats`，全成功批次也需要一行覆盖信息。
- **汇总写文件（`summary.txt` / `--summary`）**：被拒。会污染输出目录，也越过 map 排除的统计特性；stderr 一行足够。
- **每个级联失败类都打一行诊断**：被拒。大 jar 里一个宿主失败会刷出大量重复行；`failed` 计数已经保留审计信息。
- **遇到第一个类失败/写失败就中止批次**：被拒。票的核心是「一个坏 class 不毁整批」。
- **回滚已写文件**：被拒。逐文件原子写已经避免半截文件；跨文件回滚成本高，且不符合「尽量继续」。
- **跟随输出符号链接**：被拒。可能写出 `-o` 之外；拒绝并记 `WriteFailed` 更可控。
- **把 `EntryUnreadable` 折进 `InvalidClassfile`**：被拒。I/O 失败与结构非法是不同根因，T2 需要分开计。
- **批次不隔离 panic**：被拒。一个类的产品 bug 会毁整批；逐类隔离 + `InternalPanic` 保留可见性。

## 后果

- CLI 新增**批次聚合层**：单类继续用现有 `Output::exit_code()`；批次按 `7 > 6 > 4 > 0` 聚合，并输出汇总行。
- `src/diag.rs` 新增 `MisplacedClass`、`DuplicateClass`、`UnsupportedMultiRelease`、`UnsupportedEntry`、`UnsupportedVersion`、`MissingHost`、`EntryUnreadable`、`WriteFailed`、`InternalPanic`；输入单元/条目级诊断使用新增 `Stage::Input`（单类既有 `Stage` 不变）；`src/ir/CONTRACT.md` §7 与 v0.2 规格的码表同步更新。
- 输出层新增「逐文件临时文件 + rename」的批次写路径与逐类 `catch_unwind`；单类路径不改。
- T0/T1 增加批次退出码矩阵、汇总行、写失败与符号链接用例；T2 的 `failed` / `degraded` / `placeholders` 直接取汇总口径。
- 目录/jar 的 stdout 保持为空；所有汇总与诊断在 stderr。
- 本票只改文档，不改产品代码；实现归后续 effort。

## 参考

- [map #41](https://github.com/sodekim/kurisu/issues/41)
- 票 [#49](https://github.com/sodekim/kurisu/issues/49)
- [ADR 0014 输入单元模型](./0014-input-unit-model.md)
- [ADR 0015 输出单元与局部/匿名类形态](./0015-output-unit-local-anon.md)
- [`docs/research/cli-layout.md`](../research/cli-layout.md)
- v0.1 规格 §7.2（`docs/spec/decompiler-v0.1.md`）
