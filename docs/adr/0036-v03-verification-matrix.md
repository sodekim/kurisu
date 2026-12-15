# v0.3 的验证矩阵与重签纪律

状态：已接受（v0.3 规划，2026-12-14）。本 ADR 落定 [map #73](https://github.com/sodekim/kurisu/issues/73) 的票 [#89](https://github.com/sodekim/kurisu/issues/89)「v0.3 验证矩阵与 golden/baseline 重签」。输入是 [ADR 0019](./0019-recompile-contract.md)（整树重编译契约与 §6.1–§6.3 身份边界，v0.3 修订来自票 [#87](https://github.com/sodekim/kurisu/issues/87)）、[ADR 0024](./0024-t1-unit-golden.md)（T1 单元 golden）、[ADR 0026](./0026-t2-unit-baseline-ratchet.md)（T2 分层 ratchet）、[ADR 0027](./0027-t0-cross-classfile-fixtures.md)（T0 矩阵）、[ADR 0029](./0029-static-init-drop.md)（静态初始化丢弃）、[ADR 0030](./0030-sugar-restoration.md)（四项糖）、[ADR 0031](./0031-array-type-shape.md)（数组形态）、[ADR 0032](./0032-t2-compile-gate.md)（可编译性门）、[ADR 0033](./0033-dotted-or-flat-class-names.md)（`$` 拼写）、[ADR 0034](./0034-nested-outer-instance-levels.md)（嵌套外部实例），以及 v0.2 在 `main@cac8765` 上的矩阵实测。并发落定的 [#92](https://github.com/sodekim/kurisu/issues/92)（ADR 0033 §1 修订）与 [#93](https://github.com/sodekim/kurisu/issues/93)（ADR 0035 自足性）已在 §2/§3/§7 并入。

> **编号**：0029–0036 已由规格票 [#90](https://github.com/sodekim/kurisu/issues/90) 定稿；本 ADR 占 **0036**，无重编。

本文只定**证据的组织方式**：哪些修复族用什么容器证明、T0/T1 的增量、`schema = 3` 什么时候签、大面积 golden 变化怎么评审、三条率怎么算「不回退」、哪些门进 CI、验收文档长什么样。判据、字段与产物形态分别属于上面各篇 ADR，本文不重开。

## 背景

v0.2 的验证矩阵有三块：T0 的 47 条单类 + 40 条单元（21 正 / 19 负）、T1 的 33 个单类 golden 目录 + 30 个单元 registry、T2 的 10 个语料单元与 `schema = 2` 基线。v0.3 要在这三块上回答一个新问题：**8 个修复族（for 初始化器、数组、`$N` 拼写、静态初始化、匿名类内层父类、lambda 体内联、两层 `this$k`、四项糖）各自凭什么算修好了，而整体又凭什么算没修坏。**（并发落定的第九族「自足性」由 [#93](https://github.com/sodekim/kurisu/issues/93) 带来，验证清单按同一判据在 §2 并入。）

三个事实让这件事不能只靠「多加几条用例」解决：

1. **v0.3 的头号指标不在合入门里。** 编译门挂 T2（ADR 0032 §1），T2 不进 CI（规格 §9.6、语料条目 `local_only = true`）。CI 里唯一的可编译性证据是 T0 的 22 条 exit 0/4 用例 —— 它们全是几十行的人造 fixture。
2. **有的修复族只有语料面才看得见。** `@Override` 错打会让 javac 报 "method does not override"，而 golden 只有 33 个小类、0 个文件含 `@Override`；错误打的唯一大规模探测器是编译门。帧解码（ADR 0031）同理：它是 `StackMapTable` 面的变化，不是某个 fixture 的专属形状。
3. **修复会让写出面合法增长。** 静态初始化的 15 个类、匿名类内层父类的 67 条根因、两层 `this$k` 的 5 条都从「类级失败」变成「写出」，`methods`/`decompiled` 分母跟着变大，占位率的余量只有 45 个方法（v0.2 验收 §7.2）。ratchet 与验收线在这里会打架。

于是本票要定的不是「哪条用例」，而是四件事的次序：**仪器什么时候进厂、每族的证据长在哪一层、大面积变化怎么证明只改了预期形状、哪条线在终签时必须仍然成立。**

## 事实底座

| 事实 | 证据 |
| --- | --- |
| v0.2 T0 是 47 条单类（38 `semantic` / 6 `reject` / 3 `classfail`）+ 40 条单元（21 正 / 19 负）；其中 21 条 exit 0/4 走整树重编译与行为 diff | `tests/fixtures/manifest.toml`、`tests/t0_units.rs::MATRIX`、规格 §9.2 |
| v0.2 T1 是 33 个单类 golden 目录（`tests/golden.rs` 的 `FIXTURES` 31 条 + `FallbackDispatcher`/`FallbackDuplication` 两条由专用测试断言）+ 30 个单元 registry | `tests/golden/`、`tests/golden_units.rs::UNITS` |
| v0.2 编译面起点（release 构建）：`rt` 12,980 文件 / 1,095 带错 / 12,840 条 error；`guava` 718/11/100；`commons_lang3` 236/1/4；`jackson_databind` 457/24/242 | map #73「已知可编译性基线」；ADR 0032「实测片段 A」 |
| `rt` 的 1,095 个带错文件里 98.4% 由 for 初始化器（817 文件）与数组描述符（349 文件）覆盖，两者重叠 88 | map #73 |
| 10 个语料单元里 **8 个非空**（rt、commons、guava、jackson、edge_javac8、edge_javac25、edge_javac8_nodebug、edge_javac8_extra）；`asm`（major 49）与 `edge_javac7`（major 51）产出 0 个 `.java` | `corpus/baseline.toml`、ADR 0032 §9 |
| CI 只跑 `cargo test --workspace`（含 T0/T1 硬门），不跑 T2；5 个 jar 与 5 个边缘变体都标 `local_only = true` | `.github/workflows/ci.yml`、`corpus/MANIFEST.toml` |
| 占位率余量 45 个方法（179,823 个方法里 5,349 个占位，线是 5,394） | v0.2 验收 §7.2 |
| `@Override` 在 90 个 golden `.java` 里出现 0 次；语料级错打只能由 javac 发现 | `grep -r '@Override' tests/golden/` |
| `release_check.sh` 现有约 16 条检查（CLI 退出码矩阵为主），跑完约 30 秒 | `tools/release_check.sh` |
| 编译门成本：`rt` 热 3.5s / 115MB，冷 75.9s；全量 10 单元 1–2 分钟 | ADR 0032 §3 |

## 决策

### 1 编译门先落地，`schema = 3` 在零修复时首签

- **`schema = 3`（[`corpus/baseline.toml`](../../corpus/baseline.toml)）、`MANIFEST.toml` 升 3 与 `[<unit>.compile]` 子表（ADR 0032 §7/§8）作为 v0.3 第一档交付**，与任何 emitter 修复分开。首签时产品代码零改动，签进来的数字就是「仪器校准结果」。
- 首签的提交说明带**起点表**：4 个已实测单元（rt/guava/commons/jackson）+ 6 个首次暴露的单元（asm 与 edge_javac7 的 `sources = 0`，其余 4 个 edge 变体）的 `sources`/`errors`/`error_files`/四桶/`stage`。这张表是后续每一次 delta 的基准，也是验收文档 §4 的起点。
- 首签**没有旧的编译面可比**：`schema = 3` 是编译面第一次出现，所以它的 delta 只有「新增」一项；它仍是一次**重签**（GLOSSARY），按 ADR 0026 §6 的全量 + 人工评审 + 单独提交执行，子集运行一律拒绝。
- 之后**每个修复族只允许让 8 个计数下降**；`stage` 从 `parse` 翻到 `enter`/`attr` 时，`errors` 的合法上升按 ADR 0032 §6 重签，并在 delta 表写明「语义缺陷第一次可见」。
- 起点数字同时抄进 `docs/release/v0.3-acceptance.md` §4，让「1,095 → 0」在文档里可读，而不是只存在于某个提交说明里。

**为什么不是修完再签**：ratchet 没有起点就只能空转，翻转清单（ADR 0026 §1）没有前像就无从对齐；并且「1,095 → 0」这条叙事在修完再签时只剩终点，验收文档无法证明任何一步是真的。

### 2 T0 矩阵 40 → 52：两条判据与逐族归处

**判据**（施工时照这两句分流，不再逐例讨论）：

1. **单类 `[[case]]`**：该族的判据落在「一个 classfile 的字节 → 一个 `.java`」，且 `semantic`/`reject`/`classfail` 的既有断言面（退出码、`--dump` 确定性、行为 diff、单文件重编译）足够证明；失败或降级的主体**就是那个可单类输入的顶层类**。
2. **单元 `[[unit]]`**：需要兄弟/宿主/祖先类才能判断；或失败/降级的主体是匿名/局部类（单类路径拒绝这类输入，ADR 0015 §1）；或需要断言 `warn`/`error` 码与 `outputs` 集合。单类 `[[case]]` 没有诊断字段，所以凡「降级要可见」的族一律落单元。

| # | 用例 / unit | 容器 | exit | 组成与覆盖 |
| --- | --- | --- | --- | --- |
| P22 | ForInitHeader | case · dir | 0 | 两条同类型声明合进 header（`for (int i = 0, j = 0; …)`）；不同类型/赋值混排只把头内**同质后缀**留在 header、前缀留在循环前（保序、不打印重复类型）；循环后的写也算引用；拿不准时保持 `while`（fixture 第二个方法），行为一致（#80 的 `loop_form` 判据） |
| P23 | ArrayFrames | case · dir | 0 | `StackMapTable` 的 Object 帧携带数组描述符：合并点 `Object[] local = cond ? new String[1] : new Integer[1]`；输出只许 `java.lang.String[]` 形态，不许出现 `[Ljava.lang.String;`（ADR 0031 决策一） |
| P24 | NewArrayOperand | case · dir | 0 | `new T[n]` 作数组访问操作数要加括号：`(new byte[1][])[0] = p`；`anewarray`/`multianewarray` 归一、不新增 IR（ADR 0031 决策二） |
| P25 | BlankStaticFinal | case · dir | 0 | blank `static final` 字段由 `static {}` 的 `putstatic` 命中（地址判据，ADR 0029 §2）；声明保留 `static final T x;`、写入留在 `static { x = …; }`；修复前写成 `= 0` 被 javac 拒（101 个类的根因） |
| P26 | TryResourcesMulti | case · dir | 0 | 相邻两层 TWR 合并成一条 `try (A a = …; B b = …)`；**不半折**（现况的 19 条 javac 错误）；fixture 第二个方法含非资源资源的 `try`，必须保持 `try/finally` 且行为一致（ADR 0030 §4） |
| P27 | AssertStatement | case · dir | 0 | `assert cond : msg` 与 `$assertionsDisabled` 字段、`<clinit>` store 类级原子地还原/丢弃；`--dump=body` 可见、`--dump-after` 不变（ADR 0030 §3） |
| P28 | DollarNames | unit · dir | 0 | ADR 0033 §1 的三段判定：空段 → 整名扁平；有以 ASCII 数字开头的段 → 取**最后一个**作顶层边界（`Outer$1Foo$Inner` → `Outer$1Foo.Inner`）；否则全合法段嵌套、任一段非法整名扁平；源码名自带 `$` 的顶层类（`A$B`）；声明名与文件名一律二进制简单名（ADR 0033 §2） |
| P29 | StaticInitDropped | unit · dir | 0 | `<clinit>` 折不动 → 丢掉整块、blank `static final` 写默认值、`warn[StaticInitDropped]`；含接口常量 `static {}` 无法完全折叠的形态（ADR 0029 §4）；类照常写出、整树重编译、行为门只证**可运行**（ADR 0029 §3） |
| P30 | AnonInnerBase | unit · dir | 0 | 匿名类继承**非 static 成员类**：`new Base(args){}`；访问器 marker 按目标构造器的隐藏参数掩码裁掉；基类外层实例首参丢弃 → `super(rest)`（ADR 0015 §8 v0.3 修订 / #84） |
| P31 | OuterLevels | unit · dir | 0 | 两层以上嵌套：`this$k` 的 `k` 是**直接宿主的实例层**（static 不推进），读点折成目标类 `X.this`、不串接；含一个静态宿主样本（`this$0`）与一个非 static 深链样本（`this$1`/`this$2`）（ADR 0034 §2/§3） |
| P32 | OverrideShape | unit · dir | 0 | 祖先成员的只读存在性查询三态；只有 `Yes` 打 `@Override`；接口**声明**类不打；覆盖非抽象父方法、接口方法、泛型 bridge 三种形态各一条（ADR 0030 §5 / ADR 0023 §9.1） |
| N20 | AnonInnerBaseAccessor | unit · dir | 6 | `other.new Inner(...) { }`：匿名类基类要求的外层实例不是本类词法外层 → 不进内联，档 5 `StandaloneIllegal`、`outputs` 精确集合、其余类照写（ADR 0015 §8 v0.3 修订 / #84） |

矩阵因此是本票的 **52 条（32 正例 / 20 负例）**。既有 40 条（P1–P21、N1–N19）原样保留，只加不改。

**并入两票已落定的验证面**（并发会话在本文成稿期间关闭，各自的结论已把验证面「交 #89」，此处按 §2 的同一判据并入）：

- [#92](https://github.com/sodekim/kurisu/issues/92)（拼写）：ADR 0033 §1 已就地修订为**标记段边界**规则，拒绝面**只保留「整名非法 → 类级 `EmitFailed`」一条**，不新增 `NameUnspellable`。`DollarNames`（P28）的覆盖随之扩到三段判定；**T0 不加负例**（「宿主被内联/宿主缺席」在没有拒绝面之后没有可断言的对象）；拼写纯函数用例归 `model` 单测，不进矩阵。
- [#93](https://github.com/sodekim/kurisu/issues/93)（自足性，[ADR 0035](./0035-standalone-self-containment.md)）：独立回退不得引用只在宿主词法作用域里绑定的名字，不自足时只能内联或类级 `StandaloneIllegal`。它的六条单元用例并入矩阵：

| # | 用例 | exit | 覆盖 |
| --- | --- | --- | --- |
| P33 | SelfContainedLocal | 0 | 局部类继承宿主 `private static` 嵌套类型、唯一使用点在方法体 → 内联 |
| P34 | SelfContainedInlinedAnon | 0 | 使用点在**已内联的匿名类体**里（ReduceOps 形）→ 内联 |
| P35 | SelfContainedStaticInit | 0 | `static {}` 里 `new` 的匿名类 → 内联进 `static {}` |
| N21 | StandaloneNotSelfContained | 6 | 宿主类级签名真逃逸 + 不可内联 → 宿主与该类一起 `StandaloneIllegal` |
| N22 | SelfContainedHostPlaceholder | 6 | 宿主方法占位 + 无使用点匿名类 → 该类失败、宿主不受影响 |
| N23 | SelfContainedMultiUse | 6 | 匿名类多使用点 + `private` 父类型 → 该类失败 |

**v0.3 矩阵因此是 58 条（35 正例 / 23 负例）**；P33–P35 / N21–N23 的用例文案以 [ADR 0035](./0035-standalone-self-containment.md) 与 #93 的结论为准，本文只负责编号与容器。

**四条口径**：

- **每条糖的 fixture 自带「不可还原」方法**：TWR 的非资源资源、String switch 的非模式形态（含 `default-only`）与可还原形态放在同一个 fixture/unit 里，各自一段 `B|` 输出。`#88` 的「识别不到就保持脱糖，绝不半折」因此由行为 diff 直接证明，不另开用例。
- **病态输入不新增改写种类**：`[unit.mutate]` 的七种（`omit`/`omit_all`/`duplicate`/`relocate`/`patch_major`/`truncate`/`corrupt_zip`）仍是穷举面（ADR 0027 §4）。`$` **整名非法**这条负例在 javac 8 产物上不可达——entry 级改写不改 `this_class` 的常量池名字，所以造不出「源码不可拼写」的类；#92 已定「拒绝面只保留整名非法」，因此矩阵本来也不需要它（见上）。
- **降级用例的行为门只证「可运行」，不证「语义保真」**（ADR 0029 的后果：丢块必然丢副作用）。`P29` 的 fixture 必须让被丢的副作用不可观察（初始化只写无人读的字段、抛异常的分支不触发），因此它的 `stdout` 只证明「降级后整树仍能编译、能跑」。这条写进验收文档 §7 的偏差清单，防止以后被当成「丢块无害」的证据。
- **红→绿证据在提交说明里**：fixture + 实现 + golden 同一个提交（一个族一个提交）；说明里贴两段输出——把实现回退后同一条用例的失败（T0 的退出码/重编译首行、编译门的 `errors`/`first`）与带实现后的通过。**不制造红提交**（每次提交都要能绿），**不用 `#[ignore]` 挂新增用例**（ADR 0026 §5 拒绝过这类平时不跑的开关）。

### 3 T1：registry 30 → 38、单类 golden 33 → 39，以及大面积变化的四条纪律

**增量**：`P28`–`P32` 五个 exit 0 单元与自足性的 `P33`–`P35` 三个 exit 0 单元进 `tests/golden_units.rs::UNITS`（30 → **38**），每个新增单类 case 各带一份 v0.1 风格 golden（33 → **39** 个目录，`tests/golden.rs::FIXTURES` 31 → **37**）。`N20`–`N23` 只进 T0 —— T1 恒为 exit 0（ADR 0024 §7）。#92 对 `DollarNames` 的扩展**不新增登记**（同一 unit 多一个「独立回退的局部宿主 + 它的成员类 + 同包兄弟类引用」的形态）；#93 的 T1 golden 钉住内联形态（声明位置、匿名类体内的 `new`、捕获遮蔽降档、`static {}` 内联），断言不再出现「独立回退类引用 `Host.Private`」。

> **计数勘误**：本票第一轮口头给的「单类 golden 33 → 38」把 §2 表里的 6 条单类用例（P22–P27）算成了 5 条；以本节与 §2 表为准，是 33 → 39。

**v0.1 单类 golden 的 churn 被接受**：`SwitchString`（String switch 还原）、`WhileDoFor`（for 头）、`ArraysVarargs`（数组/帧）**必然变化**；`TryResources`/`TryResourcesFinally` 只在「读点闭包」改到单资源形态时变化（`TryResourcesMulti` 是新的必然面）。理由：它们与批次路径共用同一套 pass 与 emitter，另开 fixture 只会得到两份同源 shape；ADR 0024 §1「v0.1 树不动」指的是**布局与注册方式**不动，不是「内容冻结」。

**四类变化与责任 pass 的对应**（提交拆分照这张表，一个提交只准出现一类）：

| 变化类 | 责任 | 首当其冲的 golden |
| --- | --- | --- |
| 帧解码（`FrameType::Object(TypeRef)`） | ADR 0031 决策一 | `ArraysVarargs`、`WhileDoFor`、`TypesMerge`，以及所有含引用数组合并点的单元 |
| `$` 拼写（嵌套/扁平、声明名与文件名） | ADR 0033 | `DollarNames`（新）、`JarTree`、`AccessorKept` |
| 静态初始化（`static {}` 保留、blank final 写入检测、丢弃降级） | ADR 0029 | `FieldsStatics`、`Enum`/`EnumComplex`（枚举机器码摘除后的剩余 `static {}`）、`StaticInitDropped`（新） |
| 糖与形状（for 头、括号、TWR 合并、assert、String switch、`@Override`） | ADR 0030 / #80 / ADR 0031 决策二 | `WhileDoFor`、`ArraysVarargs`、`SwitchString`、`TryResources*`、所有含 `override` 的单元 |

**四条纪律**：

1. **一个 pass/族一个提交**，实现与 golden 同提交，**禁止先落实现后 bless**（`--bless` 仍不存在，ADR 0024 §7）。
2. 提交说明必列：pass 名、`out/` 变化文件数、`body/` 变化 section 数、一句话「为什么这些文件该变」。
3. **大面积变化必须过机械谓词**，并在提交里贴命令与结果。例：`@Override` 提交里
   `git diff -U0 tests/golden | grep '^+' | grep -v '^+++' | grep -v '@Override'` 必须为空；其它族同理只允许该 pass 的可识别形状（新增括号、`for (` 头、`try (` 资源列表、`assert ` 语句）。谓词是临时命令，不入库——它随 pass 死掉，入库就变成需要维护的工具。
4. **`@Override` 放最后**（P3 本来就是施工顺序的末位，#88），让它的 diff 唯一成因；其余族按「帧解码 → 拼写 → 静态初始化 → for/括号 → TWR → assert → String switch」。

**三形态与双跑保持全量**（`dir` / 规范 entry 序 jar / 逆序 jar + 库双跑 + CLI 对照）。缩水不省时间：fixture 是几十行的小单元，成本线性；而容器形态与写入顺序是 v0.2 唯一证明「输入顺序无关」的面（ADR 0024 §5），砍掉一个形态就在确定性上留一个洞。

**不做**：`plan.txt` 入 golden、`.class` 集合断言、`B|`/summary 进 T1（ADR 0024 的拒绝清单原样有效，v0.3 不重开）。

### 4 三条率：ratchet 不动，终签不得越线

- T2 的分层 ratchet **原样保留**（ADR 0026 §3）：`failed`/`class_failures` ≤、`placeholders/methods` ≤、D+S ≤ +0.5pp、`degraded/decompiled` ≤，分母守卫 `methods ≥`、`decompiled ≥`。写出面合法增长由守卫吸收，不需要新机制。
- **新增一条只写在验收文档、不写进 harness 的线**：终签时 `class_failures/in_scope`、`placeholders/methods`、`(fallback_duplication+fallback_dispatcher)/methods` **必须仍各自满足 v0.2 的三条线（< 5% / < 3% / ≤ 1.5%）**。T2 不硬断言（ADR 0026 §5 的理由不变），由末档里程碑与验收文档判。
- **中间重签允许越线，但必须解释**：delta 表要写「哪一族让分母/分子动了多少、为什么这是合法的增长」。占位率的余量只有 45 个方法，所以每次重签都要重算这条线；越线且解释不了 = 这一族没修完。
- **不加容差带、不加第二个 baseline（v0.2 冻结值）、不加 `KURISU_T2_ACCEPT` 开关**。第二条基线会让「v0.2 的数字」与「当前基线」两个事实源漂移；容差带会让「不回退」变成「回退一点点也算」。

### 5 CI 与本地/发布前：CI 不变，`release_check.sh` 长出 T2 段

- **CI 保持现状**：`cargo test --workspace`（含 T0/T1 硬门 + fmt/clippy/no-unwrap）。不加 T2 job，不把 `local_only` 的 100MB 语料拉进 CI。理由：CI 的职责是「合入前不许坏」，编译门的职责是「发布前证明输出可信」；把 1.6GB 峰值 RSS 与语料下载搬进 CI 只会让合入门变成半个发布流程。
- **`tools/release_check.sh` 末尾追加一步全量 T2 对照**：`cargo test --release --test t2 -- --ignored --nocapture`（**不带** `KURISU_T2_UPDATE`），失败即整体失败。默认跑；只允许 `KURISU_RELEASE_SKIP_T2=1` 显式跳过，跳过时脚本在结尾打一行醒目告警。
- **与 #91「验收门不新增」的关系**：不新增门、不新增脚本、不新增 CI job，只让唯一的发布前门覆盖 v0.3 的头号指标。跳过开关不是「平时没人跑的开关」（ADR 0026 §5 拒绝的形态）：默认路径会跑，跳过是使用者的显式选择并留下告警。
- **成本**：脚本从约 30 秒变成 5–8 分钟（T2 现有双跑 + 编译门 1–2 分钟）。相对「发布前靠记忆手跑」，这是净收益。

### 6 `docs/release/v0.3-acceptance.md` 的骨架与口径

八节，顺序即叙事顺序；**不复制 v0.2 的任何数字**，只引 `docs/release/v0.2-acceptance.md` 的节号，v0.2 文档保持原样不修订。

1. **结论摘要**：四条线（8 个非空单元 0 错误、三条率不越 v0.2 线、T0 零失败、T1 三形态全绿）+ 与 v0.2 的一句话对比。
2. **语料与校验和**：指 `corpus/MANIFEST.toml` 与 v0.2 验收 §1，只写 schema 3 带来的两条新东西（`[[deps]]`、`compile_cp`）。
3. **重签记录**：每次签名一行（日期、commit、为何签）+ **逐族 delta 表**（`errors`/`error_files`/四桶/`stage`）。本节是 v0.3 文档的重心，对应 v0.2 文档的 §3「两次重签」。
4. **可编译性门**：起点表（§1 首签）+ 终签表（每单元 0）+ 翻面说明（`parse → attr` 那一次的 `errors` 上升为什么不是回归）。v0.2 没有这一节。
5. **三条率**：两列（v0.2 终值、v0.3 终值）加差值；口径指 ADR 0026 §3，不复制字段表。
6. **验证面**：T0 矩阵 58 条（本票 12 条 + #93 的 6 条，按族列）、T1 registry 增量（本票 5 单元 + 自足性 3 单元、6 个单类 golden）、三形态与双跑的结论、每条新用例的「红→绿」指向其提交。
7. **已知边界与偏差**：沿用 v0.2 §6 的编号风格——降级用例行为门只证可运行、独立回退身份偏差（ADR 0019 §6.1–§6.3）、`asm`/`edge_javac7` 空树、#92/#93 的未决面与记账口径。
8. **复现命令**：`tools/release_check.sh`（含 T2 段）与全量 T2 两条，逐字可粘贴。

### 7 与已决票、未决票的关系

- **[#92](https://github.com/sodekim/kurisu/issues/92)（拼写）已关闭**：ADR 0033 §1 改为标记段边界，不新增拒绝面，T0 不加负例，T1 扩 `DollarNames`（见 §2 的并入段）。本矩阵为它预留的「`N21` 顺延」位置改为给自足性使用。
- **[#93](https://github.com/sodekim/kurisu/issues/93)（自足性）已关闭**，落 [ADR 0035](./0035-standalone-self-containment.md)：六条单元用例并入 P33–P35 / N21–N23，T1 registry +3。它的记账规则不变：`#82` 的拼写 delta 只记「语法错消失」，不记「文件变绿」；自足性修好后的「degraded 降 / failed 升」单独成族，不污染 #82 的 delta。
- **[#94](https://github.com/sodekim/kurisu/issues/94) / [#95](https://github.com/sodekim/kurisu/issues/95)（#93 暴露的新票）**：同一规则——**不预留槽位**，落定后按 §2 的判据加例、编号顺延到 `N24` 起；它们的用例文案以各自结论为准。
- **[#90](https://github.com/sodekim/kurisu/issues/90)（规格与里程碑收敛）**：本文的 §2 表进规格 §9.2 的矩阵（P22–P35 / N20–N23，共 58 条），§3 的纪律进规格 §9.3，§1/§4/§5 进 §9.4 与 §9.6，§6 的骨架由验收文档承载。规格不复制本 ADR 的字段与判据，只留指针。

### 8 已知边界与不承诺

- **降级形态的语义保真不在 v0.3 的承诺内**（ADR 0029）：`StaticInitDropped` 的行为门只证可运行。
- **`@Override` 的语料级正确性只由编译门证明**：golden 覆盖不到，T0 只证明三种祖先形态与「接口声明类不打」。
- **8 个非空单元 0 错误是终签线**，不是 T2 断言；到不了 0 的单元按 ADR 0032 §10 处置（修，或把现状签进 baseline 并在验收文档排除）。**实现期记录（2026-12-15）**：M6 对所有 5 个到不了 0 的非空单元采用了第二条处置（现状签进 baseline 并在验收文档排除），并把原始目标移交 v0.4；三项率虽均在绝对线内但均高于 v0.2 终值，按 §4「解释过的合法增长」记录为例外（见验收文档 §5）。
- **首签会暴露 6 个单元的未知编译面**（4 个 edge 变体、`asm`/`edge_javac7` 的空树自证）。那些数字是风险输入，不是承诺；写进 #90 的风险清单。
- **`rt` 的 0 错误依赖类池与 emitter 在 13k 文件规模上的行为不变**：编译门只证明「javac 接受」，不证明行为等价（行为等价归 T0/T1）。
- **自足性只保证同一次运行内**：跨单元悬空引用仍不检测（[ADR 0035](./0035-standalone-self-containment.md) 的边界）；宿主被本次内联/缺席时的拼写错误是 javac 符号错，不是拒绝面（#92 的取舍）。

## 考虑过的选项

- **等所有修复做完再一次性签 `schema = 3`**。被拒。ratchet 无起点、翻转清单无前像，「1,095 → 0」只剩终点；每次回退都要等下一次全量才发现。
- **门落地签一次 + 四项糖之后再签一次**。被拒为**预先排期**：第二次签只应在糖真的动到编译面时按正常纪律发生，预先排期会造出一个「为签而签」的窗口。
- **CI 加一个 T2 子集 + 编译门 job**。被拒。要下载 100MB `local_only` 语料、跑 1.8GB 峰值 RSS 的单元，合入门会变成半个发布流程；能进 CI 的可编译性证据由 T0 承担。
- **只把 5 个 edge 变体的编译门塞进 CI**。被拒。它们恰好是最小的 5 个单元，测不到 98.4% 的错误族；「绿了但没测到东西」比不测更危险。
- **新建 `tools/acceptance_v03.sh` 跑 T2**。被拒。这就是 #91 拒绝的「新增验收门」，而且会出现两个发布前入口。
- **给三条率加容差带（如 +0.3pp）**。被拒。v0.2 的 D+S 已经带 0.5pp 容差，再给占位率开口子等于把「不回退」改成「回退一点点也算」。
- **保留一份 v0.2 的冻结 baseline 做第二条线**。被拒。两个事实源会漂移；「终签不得越线」由验收文档判更简单。
- **给 #92/#93 预留空槽（注释或 `#[ignore]`）**。被拒。清单里出现跑不了的条目就是「平时没人跑的开关」；顺序号顺延没有成本。
- **fixture 先提交、让 CI 红，修复后转绿**。被拒。破坏「每次提交可绿」；红→绿证据放在提交说明里同样可审计。
- **新增用例挂 `#[ignore]`，修复后摘掉**。被拒。同上，且摘除遗漏会静默丢掉一条用例。
- **`StaticInitDropped` 不进 T1 registry**。被拒。降级文本漂移需要回归面；只靠 T0 的 `warn` 挡不住「丢块后多丢一行」。
- **省略降级用例的 `stdout`（ADR 0027 §2 允许）**。被拒。v0.3 的主题是输出可信，「丢块后还能编译、还能跑」是最便宜的那条证据。
- **每族各写一条正例 + 一条负例**。被拒。矩阵会长到 60+ 条，而多数族的负例已由既有 `CtorUnrepresentable`/`Unrepresentable`/`EmitFailed` 覆盖；糖的负例折进正例 fixture 的第二个方法。
- **用 T2 当唯一证据、T0 只加少量用例**。被拒。T2 不进 CI，合入门里就没有任何可编译性证据。
- **新增单类用例不开 golden，只靠 T0 行为门**。被拒。for 头、括号、assert、TWR 都是**形状**问题，行为 diff 看不见；golden 是唯一的面。
- **把机械谓词做成入库脚本**。被拒。谓词随 pass 死掉，入库就变成要维护的工具；提交里贴命令与结果足够审计。
- **把 #92/#93 的验证面留在各自票里、不进矩阵**。被拒。两票的结论都写了「验证面交 #89」，矩阵是唯一事实源；漏接就会出现「决策说加例、矩阵没地方放」，下一轮施工只能靠读俩票拼。

## 后果

- `corpus/baseline.toml` 与 `corpus/MANIFEST.toml` 升 `schema = 3`，由 v0.3 第一档的零修复全量运行首签（ADR 0032 §7/§8）。
- `tests/fixtures/manifest.toml` 增 6 条 `[[case]]`（P22–P27）与 12 条 `[[unit]]`（P28–P35、N20–N23）；容器分开数：`tests/t0_units.rs::MATRIX` 40 → **52**，`tests/t0.rs` 的 `[[case]]` 47 → **53**。§2 与 §3 说的「58 条矩阵（35 正 / 23 负）」是两类容器的**合计编号**（52 unit + 6 case），不是 `MATRIX` 的长度（勘误由规格票 [#90](https://github.com/sodekim/kurisu/issues/90) 发现并回写，权威口径见 [规格](../spec/kurisu-v0.3.md) §9.2）。新增单类 fixture 各带 `src`、`expected.txt` 与 probe `main`（打印可观察结果）。
- `tests/golden_units.rs::UNITS` 30 → 38；`tests/golden.rs::FIXTURES` 31 → 37；`tests/golden/units/` 新增 8 个目录、`tests/golden/` 新增 6 个目录。
- `tests/t2.rs` 的 `SCHEMA` 升 3 与 `CompileTable` 落地（ADR 0032 §7）。
- `tools/release_check.sh` 增 T2 段与 `KURISU_RELEASE_SKIP_T2`；`docs/release/v0.3-acceptance.md` 按 §6 建骨架，数字由末档签名填入。
- `docs/adr/0019` §6、`0024` §7、`0026` §6、`0027` §6 各加一句指向本文的指针；判据与字段仍以各自 ADR 为准。
- `GLOSSARY.md` 增**重签**一条（本票把「什么时候签、签几次、怎么证」变成了一等概念）。
- 产品代码零改动：本票只定验证面。
- 已知风险：首次全量运行会暴露 4 个 edge 变体的未知编译面；占位率余量 45 个方法，任何让写出面变大的修复都要重算那条线。

## 参考

- [map #73](https://github.com/sodekim/kurisu/issues/73)、票 [#89](https://github.com/sodekim/kurisu/issues/89)
- ADR [0019](./0019-recompile-contract.md) / [0024](./0024-t1-unit-golden.md) / [0026](./0026-t2-unit-baseline-ratchet.md) / [0027](./0027-t0-cross-classfile-fixtures.md) / [0029](./0029-static-init-drop.md) / [0030](./0030-sugar-restoration.md) / [0031](./0031-array-type-shape.md) / [0032](./0032-t2-compile-gate.md) / [0033](./0033-dotted-or-flat-class-names.md) / [0034](./0034-nested-outer-instance-levels.md)
- v0.2 规格 §9（`docs/spec/kurisu-v0.2.md`）、v0.2 验收 §3/§6/§7（`docs/release/v0.2-acceptance.md`）
- `tests/fixtures/manifest.toml`、`tests/t0_units.rs`、`tests/golden.rs`、`tests/golden_units.rs`、`tests/t2.rs`、`corpus/baseline.toml`、`corpus/MANIFEST.toml`、`tools/release_check.sh`、`.github/workflows/ci.yml`
