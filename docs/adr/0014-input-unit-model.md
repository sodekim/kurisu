# 输入单元：单类、目录与 jar 的统一模型

状态：已接受（v0.2 规划，2026-12-11）。本 ADR 落定 [map #41](https://github.com/sodekim/kurisu/issues/41) 的票 [#45](https://github.com/sodekim/kurisu/issues/45)，事实底座来自 #42/#43/#44 三份研究（`docs/research/classpool.md`、`docs/research/cli-layout.md`、`docs/research/local-anon.md`）。它只定义**输入**模型：`-o` 之上的输出单元划分归 [#47](https://github.com/sodekim/kurisu/issues/47)，ClassPool 的缓存与预算归 [#46](https://github.com/sodekim/kurisu/issues/46)，批量失败语义与退出码归 [#49](https://github.com/sodekim/kurisu/issues/49)。不重开已定前提：跨 classfile、显式 `-cp`（可重复、不自动发现 JDK）、单入口自动识别 class/目录/jar、单类输入保持 v0.1 行为、输入锁 major 52。

## 背景

v0.1 的输入是「恰好一个 classfile 路径」：`src/main.rs` 直接 `fs::read`，`src/drive.rs` 的 `decompile_with(&bytes, …)` 只认一份字节；类身份来自 `this_class`，文件名只在诊断里出现。v0.2 要把同一条管线抬到目录与 jar，必须先回答「一次运行里有哪些类、谁先谁后、字节从哪来、同名怎么办」。

三份研究的共同结论是：参考实现都没有把「枚举」和「解析」分成两层——CFR 把输入 jar 塞进 classpath 再后写覆盖，Vineflower 用 own/library 两层 unit 但库类不读方法体，Procyon 没有 `-cp` 选项、目录直接当类名加载失败；三家都依赖 zip 与文件系统的天然顺序，也都没有失败清单。kurisu 需要一份能被 ClassPool、验证与 CLI 共用的**确定**输入模型，而不是三套各自识别的入口。

## 事实底座

- **身份**：`this_class` 才是类的名字，条目路径可能与之不符（重命名、裁剪、构建脚本就地拷贝），`META-INF/versions/<N>/a/B.class` 与 `a/B.class` 也可能同名。三家对错位类的处理各不相同（CFR 的 `ClassRenamer`/relocator、Vineflower 的 `badlyPlacedClasses`、Procyon 的 `_knownMappings`），说明这是常态而非脏数据。
- **确定性**：`listFiles()` 与 zip 物理 entry 顺序都不稳定；`docs/determinism-audit.md` 要求输出不依赖文件系统顺序。
- **v0.1 边界**：单嵌套类输入的宿主壳（ADR [0011](./0011-nested-class-synthetic-members.md) §1）是「单元里只有内层」的唯一出路，必须保留；研究 #44 又定了「局部/匿名类的宿主必须与内层 classfile 同在一个输入单元」。
- **`-cp` 的现实**：`-cp` 是解析面，不是产出面；Vineflower 的 `$SwitchMap` 还原失败正说明「库类元数据」与「本次要反编译的类」不是一回事。

## 决策

### 1 一次运行一个输入单元，`-cp` 是解析链而不是单元

- **输入单元 (InputUnit)**：单个位置参数给出的类容器；三种形态由 **InputKind** 区分（classfile / 目录 / jar）。它负责三件事：全量枚举本次要反编译的类并给出确定顺序、按类名给出字节、记录被跳过的条目与原因。它**不**判定谁是输出根。
- **类来源 (ClassSource)**：解析链上有序的字节提供者，即输入单元或某个 `-cp` 条目；按类名取字节。
- 单元回答「反编译谁」，来源回答「字节从哪来」。单类输入就是「恰好一个类、形态为 classfile 的单元」，v0.1 行为不变。

> **v0.2 修订（[ADR 0023](./0023-inheritance-type-boundary.md) §2）**：单类输入未给 `-cp` 时仍逐字节保持 v0.1；唯一例外是三元/phi 两支类型不同的形状，v0.2 以合并点类型为准。

分层理由是枚举与解析的失败面不同：单元的冲突要报给用户、顺序要进 golden；`-cp` 只是按名找字节，枚举整条 classpath 会把大 jar 的成本换成一丁点对脏 `-cp` 的宽容。分层也让 `-cp` 保持惰性（#46 的缓存与预算才有意义）。

### 2 类身份取 `this_class`

条目的路径只用来**定位字节**，身份以类自述的 `this_class` 为准；路径与类名不符时按 `this_class` 登记，并记一条 warn 级 `MisplacedClass`（含两个定位）。推论：

- 目录结构不必等于包结构（`classes/WEB-INF/classes/p/A.class` 也能认），输出定位完全由类元数据决定，不需要「剥根前缀」这个概念。
- 同名判定、`META-INF/versions/**` 的归属、输出文件名都只有一条规则，不产生「排序键」与「身份」分家的状态。
- 代价：单元枚举时每条候选 entry 都要解析到 `this_class`（常量池头部，不建 IR），是最小必要的解析。v0.2 的吞吐不设门，这个成本记入 map 的「未定」雾。

### 3 发现规则

| 候选 | 收 | 跳过 / 诊断 | 顺序 |
| --- | --- | --- | --- |
| 目录 | 递归收 `.class`；不跟随符号链接；不下降到目录里的嵌套 jar | 其它文件不收、不复制、不诊断 | 规范化相对路径字节序 |
| jar / zip | 收 `.class` entry | 非 class entry 不收、不复制、不诊断 | entry 名字节序（不用 zip 物理顺序） |
| `META-INF/versions/**` | — | 整片忽略，单元级一条 warn `UnsupportedMultiRelease` | — |
| `module-info.class`、`package-info.class` | — | 按名跳过，各一条 warn（前者恒为 major ≥ 53；后者输出只能是 `interface package-info`，不可编译，且注解不在 v0.2） | — |
| `major != 52` 的类 | — | 逐类跳过，error 级诊断（单类输入例外：沿用 v0.1 的 `InvalidClassfile` + 退出 3） | — |
| 空单元（一个可反编译类都没有） | — | 输入错误，退出 3 | — |

被跳过的条目既不进枚举，也不进查找表，也不参与同名判定。

> 空单元的判定以 [ADR 0017](./0017-multi-class-error-isolation.md) §2 为准：`major != 52` 的条目算**候选类**，全部版本不符走批次 6，不算空单元；只有结构过滤后没有任何候选类（空目录、只有 `module-info`/`package-info`/multi-release 条目）才是空单元（3）。

> **v0.2 修订（[ADR 0022](./0022-cross-classfile-synthetic-members.md) §1）**：`SwitchMapHolder` 留在索引里但不是候选类；只有 holder 的单元也算空单元（3），单类输入是 holder 时沿用 v0.1 的 `EmitFailed`（5）。

### 4 输入识别按内容

位置参数先做文件系统判断（`is_dir()` → 目录形态）；普通文件读头部 `CAFEBABE` → classfile，读尾部 EOCD 找 ZIP 签名 → jar/zip（改名的 jar、带前置头的自解压 jar 都能认）；都不匹配即输入错误（3）。扩展名只用于报错文案。v0.2 **不加** `--as class|dir|jar`：内容嗅探已覆盖 class/jar 的全部合法形态，识别不出就是输入错误；等真出现反例再开逃生口。

### 5 顺序与去重

- 排序键 = **内部名字节序**（输出与诊断都以类名为轴，用路径排会让同一 jar 改名后产出顺序变化）；同名时用定位串字节序打破平局。
- 两条条目自称同一个内部名：**保留排序在前的**，其余跳过，记一条 error 级 `DuplicateClass`（报两个定位），批次继续、不中止。
- 单元构建是三步：排序候选 → 逐条读头部取 `this_class` → 按身份建索引并解决冲突。
- 诊断按同一排序输出；`HashMap` 的迭代顺序不得进入任何输出。

### 6 `-cp` 如何并入同一命名空间

- 解析顺序固定为「输入单元的索引 → `-cp` 条目按命令行先后 → 到此为止」（不自动发现 JDK，不打包 `rt.jar`）。
- `-cp` 查找是**惰性**的：按名字拼路径（目录 `<dir>/<内部名>.class`、jar entry `<内部名>.class`），命中即止，不枚举。因此 `-cp` 上的错位类不可见，`-cp` 内部的同名冲突**不检测**（先命中的先赢）——这是与单元有意的不对称：单元必须枚举才能确定产出，`-cp` 只是找字节。
- 单元覆盖 `-cp` 静默（不记诊断）。
- `-cp` 条目在进入任何逐类处理之前统一校验：必须存在，且是目录、或尾部有 ZIP EOCD 的 jar/zip；**单个 `.class` 文件不接受**当 `-cp` 条目（「目录里放一个类」表达同一件事）。任一 `-cp` 条目无效 = 输入错误（3）。
- 查不到的类 = `Missing` 负缓存，不是错误；缺类时的降级规则归 #46/#48。

### 7 `-cp` 语法

可重复，**每次只带一个路径**，不做 `:`/`;` 分隔符切分（分隔符随平台变，脚本与 golden 会跟着平台漂）。接受 `-cp <path>`、`--classpath <path>`、`--classpath=<path>`，与 v0.1 的 `-o/--out`、`--out=` 风格一致。`-cp` 缺值或空串 = 用法错误（2）。

### 8 单元与 `-o` 的对应

- 一次运行只有**一个输出根**，就是 `-o`；布局 `<out>/<pkg>/<Root>.java`；**不**为单元建子目录（`fx.jar` 不会产出 `out/fx/…`）。
- 目录/jar 单元**必须**给 `-o`，缺失 = 用法错误（2）；`--dump` 仍只服务单类输入，目录/jar + `--dump` = 用法错误（2）。
- 单类输入保持 v0.1：无 `-o` 写 stdout。`-o` 指向已存在的文件 = 2；已存在的目录按 v0.1 覆盖。
- 两个类映射到同一个 `<pkg>/<Root>.java` 不归本 ADR（输入模型保证类名唯一，冲突只可能来自根折叠，归 #47）。

### 9 枚举与根选择分家

输入单元只给出：有哪些类（确定顺序）、每个类的字节怎么取、哪些条目被跳过及原因。谁是输出根由输出阶段从类元数据（`InnerClasses`/`EnclosingMethod`）推导，归 #47。推论：「单元里的类数」≠「写出的 root 数」≠「折叠的嵌套数」，报告要分开计（措辞归 #49）。这也给 #44 的约束留了正确位置：宿主必须与内层同单元，是输出阶段对单元名字集合做的校验，不是输入阶段的过滤。

> **v0.2 修订（[ADR 0022](./0022-cross-classfile-synthetic-members.md) §1）**：根选择多一类非根类 `SwitchMapHolder`；它不属于「跳过条目」，不参与同名判定以外的任何输入层规则。

### 10 缺失宿主：跳过并报错，绝不合成壳

目录/jar 单元里出现 `p/A$In.class` 而 `p/A.class` 不在单元内时——即使 `-cp` 上能找到 `A` 也不算，宿主不在单元里就无法把内层折叠进一个我们会写出的文件——逐类跳过，记 error 级 `MissingHost`，不写任何文件，绝不输出 `p/A$In.java`，也绝不合成宿主壳。壳只是「部分视图」，在单类输入里它是唯一能保证可编译的手段；在自足单元里合成壳等于把「缺零件」伪装成「壳就是宿主」，同一份 jar 还会出现两套语义。

### 11 宿主壳按 InputKind 判定

宿主壳合成**仅**对 `InputKind::ClassFile` 生效；目录与 jar 形态永不合成，哪怕该 jar 里恰好只有 `A$In.class` 一个类。不新增 `--host-shell`：v0.2 的真实需求只有「v0.1 的单类行为不变」，用显式开关把容器的巧合变成语义不划算。`InputKind` 因此是单元的字段，而不是从枚举大小反推。

### 12 单元级失败与逐类失败的分界

| 类别 | 情形 | 处理 |
| --- | --- | --- |
| 单元级 | 位置参数读不到；既非目录也非 classfile/zip；目录不可读；zip 无 EOCD 或中央目录损坏；单元里一个可反编译类都没有；任一 `-cp` 条目无效 | 进入反编译之前中止，退出 3，不写任何文件 |
| 逐类 | `major != 52`；条目解析失败（损坏/截断的 classfile）；同名冲突（保留首个）；`module-info`/`package-info` 跳过；`MisplacedClass`；`MissingHost` | 记诊断、跳过该类、批次继续；逐类的具体退出码归 #49 |

原则一句话：**单元级 = 「这份输入根本不是我们理解的那个东西」；逐类 = 「输入是我们理解的东西，但其中某些类不可处理」**。这样「一个坏 class 不毁整批」得到保证（对照 Vineflower 扫描期整批崩），而「给错路径 / 给错文件类型」仍然立刻失败、不留半套输出。

> **v0.2 修订（[ADR 0015](./0015-output-unit-local-anon.md) §9、[ADR 0027](./0027-t0-cross-classfile-fixtures.md) §6）**：上一段对内层类宿主缺席的码按内层类种类细分——**成员嵌套类**记 `MissingHost`，**局部/匿名类**记 `LocalClassUnhosted`。两者的跳过语义、不写文件、不合成壳的规则与退出码（批次 6、单类 5）不变。

## 后果

- 落点：新增输入模型模块（单元构建、`ClassSource` 抽象两件），`src/main.rs` 的 CLI 面接 `-cp` 与目录/jar 判定，`src/drive.rs` 的入口保留 `decompile_with(&bytes, …)` 作为单类路径（v0.1 语义不变），批量路径在单元之上逐类调用它。
- 下游消费：#46 拿 `ClassSource` 链与惰性查找；#47 拿单元名字集合做根推导；#49 拿失败分界并把逐类诊断收敛成退出码与清单；#52/#53 拿排序与跳过规则写 golden 与 fixture。
- 明确不做：multi-release 版本叠加（整片忽略）、资源文件复制、目录内嵌套 jar、符号链接跟随、`--as`、单 `.class` 作 `-cp`、`--host-shell`。
- 新增诊断（`MisplacedClass`、`DuplicateClass`、`UnsupportedMultiRelease`、`UnsupportedEntry`、`MissingHost`、`UnsupportedVersion`）的最终命名与严重度归 #49 统一收敛；本 ADR 只钉住它们的存在与归类。
- 逐类的具体退出码、批次汇总与上述诊断的最终命名/严重度已由 [ADR 0017](./0017-multi-class-error-isolation.md) 落定。
- 大 jar 的枚举成本（每条 entry 读头部取 `this_class`）仍属 map 的「未定」雾，本 ADR 不设预算门。
