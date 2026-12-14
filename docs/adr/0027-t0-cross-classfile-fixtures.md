# T0 跨 classfile fixture 矩阵与语义门

状态：已接受（v0.2 规划，2026-12-11）。本 ADR 落定 [map #41](https://github.com/sodekim/kurisu/issues/41) 的票 [#53](https://github.com/sodekim/kurisu/issues/53)，输入是 v0.1 规格 §9.2/附录 B、现有 `tests/fixtures/manifest.toml` 与 `tests/t0.rs`、[#56](../../prototype/jar-input-recompile/) 的 `check.sh` 实测，以及 [ADR 0014](./0014-input-unit-model.md)/[0015](./0015-output-unit-local-anon.md)/[0017](./0017-multi-class-error-isolation.md)/[0019](./0019-recompile-contract.md)/[0020](./0020-lambda-body-host.md)/[0021](./0021-enum-constant-body.md)/[0022](./0022-cross-classfile-synthetic-members.md)/[0024](./0024-t1-unit-golden.md)。本文只定 **T0 的 fixture 矩阵、声明面与语义门**；输入发现、输出形态、失败语义、重编译调用契约与 T1 golden 都不在这里重开，产品代码也不在本票范围。

固定前提：跨 classfile 输入单元、显式可重复 `-cp`、单入口自动识别 class/目录/jar、单类输入保持 v0.1 行为、Java 8 / major 52；v0.1 的 T0 是 24 个单类正例 + 12 个负例；ADR 0017 的退出码矩阵（0/2/3/4/5/6/7）与 summary 行、ADR 0019 的整树重编译契约与身份偏差口径、ADR 0022 的合成成员处置都不重开。

## 背景

v0.1 的 T0 是**单 classfile 清单**：`tests/fixtures/manifest.toml` 47 条（38 `semantic` / 6 `reject` / 3 `classfail`），每条只认一个 `.java`，harness 用 `javac <src>` 编一个文件、把 `out/<Main>.class` 喂给 `kurisu`、再用 `javac <decoded>/<Root>.java` 重编译。形状类负例（`TryOverlap`、`SyncUnpaired`、`MethodHandleLdc` 等）分散在 `tests/try_overlap.rs`、`tests/sync_unpaired.rs` 等专用测试里，本来就不走清单。

v0.2 的 T0 要回答的是**容器级**问题：一次运行吃目录或 jar，输出是一棵树，退出码多了 6/7，诊断多了输入单元层的跳过与冲突。ADR 0024 §7 已经把这些明确排除在 T1 之外（「退出码 2/3/6/7、summary 行、`DuplicateClass`/`MisplacedClass`/`UnsupportedEntry`/`MissingHost` 等跳过与异常条目的诊断，全部归 #53 的 T0 矩阵」），T1 只收 exit 0 的字节级 golden。于是 T0 必须自己长出一套能物化目录/jar、能断言批次结果、能整树重编译的矩阵，而不是把单类 harness 复制一遍。

参考实现没有可照搬的答案：#56 的 `check.sh` 已经证明「javac 产物 → 输出树 → 整树 javac → `B|` diff → `EnclosingMethod`/`SourceFile` 后置断言」这条链能跑通，但它是一份手写脚本、只覆盖一个 app jar，没有退出码矩阵、没有诊断断言、没有病态输入。

## 事实底座

全部在 `temurin-8.0.504+1` / Git Bash 实测，或来自已接受 ADR 的既成事实。

| 事实 | 结果 |
| --- | --- |
| 未实例化的局部类 | `class Never { int v() { return a + field; } }` 声明后无人 `new`：javac 8 仍产出 `Outer$1Never.class`，带 `final int val$a` + `final Outer this$0` + 构造器，且**没有调用点**。捕获折叠因此找不到实参配对，走档 1（保留合成字段/参数，`CaptureDiverged`）；不需要手搓字节码 |
| 裸 `package-info.java` | 只有 `package p;`、没有注解时 javac 8 **不生成** `package-info.class`。`UnsupportedEntry` 用例只能靠「把真类改名成 `package-info.class`/`module-info.class`」制造，这同时验证 ADR 0014 §3「按名跳过先于身份判定」 |
| 病态输入的可造性 | `major` 在 classfile offset 6..8（两字节大端），改 52→53 是两字节补丁；截尾保留常量池就能让 `this_class` 可读、IR 解析失败；重复/错位/多版本条目都是 entry 路径层面的复制与改名。v0.2 T0 的 6/7 用例没有一条需要真正手写 classfile |
| CI 平台 | `.github/workflows/ci.yml` 只在 `ubuntu-latest` 跑；本地开发是 Windows。符号链接与大小写不敏感文件系统都需要平台分支 |
| #56 复验链 | 整树 `javac` + `-cp deps` + `B|` diff + `p/HostFieldAnon$1.class` 无 `EnclosingMethod` 可复现；重编译后 `N|`/`R|` 身份必然漂移（匿名→顶层、`isAnonymousClass` true→false、`this$0` synthetic true→false） |
| 现有 T0 清单规模 | 47 条 case、42 个 fixture 目录；v0.1 规格 §9.2 的 24 正例 + 12 负例并不全在清单里，形状类负例在专用 `tests/*.rs` |

三条推论决定了本文：

1. **单元用例是「一个输入单元 + 一组断言」，不是「一个源文件 + 一个退出码」。** 声明面必须能表达 `via`（目录/jar）、`classpath`（有/无 `-cp`）、输出树期望、诊断多重集与身份组。
2. **病态输入必须是声明的变更，不是签入的二进制。** 只有这样才能保证 provenance（每条都能由 javac 8 重编 + 确定性改写复现）与评审可读。
3. **行为是唯一硬门，结构/诊断/汇总各管一段。** 输出树字节归 T1；T0 管退出码、重编译契约、行为 diff、`outputs` 精确集合（仅非 0/4）与诊断码。

## 决策

### 1 清单与 harness：一个清单、两个数组、两个 runner

- `tests/fixtures/manifest.toml` 升到 `schema = 2`：v0.1 的 `[[case]]` 数组**原样保留**，新增 `[[unit]]` 数组放跨 classfile 用例。`tests/t0.rs` 的 `assert_eq!(schema, 1)` 同步改成 2；旧 harness 不认识 `[[unit]]`，serde 默认忽略未知键，所以在 `tests/t0_units.rs` 落地之前这些声明不参与运行。
- 新 runner `tests/t0_units.rs`；物化、编译、打包、树走查放 `tests/support/units.rs`（ADR 0024 §7 已规划的模块，T1 与 T0 共用）。v0.1 的 `run_semantic`/`run_reject`/`run_classfail` 不重构。
- **探针不进输入单元**：行为与身份探针放 `tests/fixtures/probes/<Unit>.java`，编译到独立 classes 目录，只作 `main` 与观察者，**永不反编译**。原因是身份探针必须用反射（`getDeclaredMethod`/`invoke`/`isSynthetic`），而这类 API 在 v0.2 会得到方法占位、把 exit 0 的用例变成 4。`main` 默认 `probe.<Unit>`，可用 `main` 字段覆盖。
- 探针只经方法调用观察，**不读 `static final` 常量**：javac 会在探针里编译期内联常量，让重编译前后的取值差异被掩盖（#56 §3 的实测）。
- 断言顺序固定：CLI 退出码 → stdout 空 → 诊断多重集 → `outputs`（若声明）→ summary 行（见 §5）→ 重编译门（§3）。任一步失败即该用例失败，后续步骤不再执行。

### 2 单元用例的声明面

```toml
schema = 2

[[unit]]
name = "AccessorKept"                          # 唯一
unit = "units/AccessorKept"                    # 与 input 互斥
# input = "{work}/missing-classes"              # 字面路径；与 unit 互斥
via = "dir"                                    # dir | jar
classpath = "unit"                             # unit | none
out = true                                       # false = 不传 -o
main = "probe.AccessorKept"                    # 可选；缺省 probe.<Unit 目录名>
stdout = "units/AccessorKept/expected.txt"      # B| 行
identity = "units/AccessorKept/expected-identity.txt"  # N|/R| 行，可选
exit = 0
outputs = []                                     # 省略 = 不锁；[] = 无文件；非空 = 精确集合
diagnostics = ["warn[AccessorKept]"]            # 多重集，见 §5
summary = "candidates=2 files=2 failed=0 skipped=0 placeholders=0 degraded=1"
args = []                                        # 追加 CLI 参数
prepare = []                                     # 运行前预置文件/目录
[unit.mutate]
omit = []
```

字段规则：

- **`unit` / `input`**：`unit` 指向 `tests/fixtures/units/<Unit>/`，由 §4 物化；`input` 是相对 case 工作目录的字面路径，用于「路径本身就不该存在」的用例，harness 只解析 `{work}` 等占位符、不物化。两者互斥且必须有一个。
- **`via`**：`dir`（默认）或 `jar`。jar 用固定时间戳与已排序 entry 生成，不签入二进制；三形态等价由 T1 拥有（ADR 0024 §5），T0 每 case 只跑一种形态。
- **`classpath`**：`unit`（默认）= 编译 `lib/` 并把它作为 `-cp` 传给 kurisu 与重编译；`none` = `lib/` 只进重编译 `-cp`，不进 kurisu（缺失类降级）。同一 unit 用两条 case 分别取两种取值，是刻意的 A/B。
- **`out`**：`false` 时不传 `-o`（用法错误用例）；`args` 里出现 `-o`/`--out` 时不追加默认 `-o`。
- **`main` / `stdout`**：声明 `stdout` 表示该 case 要求行为门；`stdout` 文件内容是字面 `B|` 行。`main` 缺省 `probe.<Unit 目录名>`。
- **`identity`**：只与**重编译产物**的运行结果比；声明后 `N|`/`R|` 行才合法（§5）。
- **`outputs`**：三态。省略 = 不锁文件集（**推荐用于 exit 0/4**，输出树归 T1）；`[]` = 断言输出树为空；非空 = 精确相对路径集合。**exit 3/6/7 必须声明**；exit 2 不声明。T0-only 的结构性正例（如 `ExtraEntries`）可以显式声明，不受「0/4 省略」的限制。
- **`diagnostics`**：多重集，元素语法 `severity[Code]`，同一码出现几次就写几项。不锁 `stage`、`subject`、`message` 与行序（§5）。**省略 = 不锁诊断**；`[]` = 断言整批无诊断。
- **`summary`**：精确整行；**字段缺省**只断言「stderr 末行形如 `kurisu: summary: candidates=<n> files=<n> failed=<n> skipped=<n> placeholders=<n> degraded=<n>` 且键名与顺序正确」，不断言取值。本票落地的声明全部缺省该字段，取值由实现票首跑后填入并评审（§5、后果）。
- **`args`**：追加参数；支持 `{work}`（case 工作目录）、`{out}`（默认输出根）、`{classes}`（原始编译产物）、`{lib}`（`lib/` 编译产物）替换。
- **`prepare`**：`file:<path>` / `dir:<path>` 两种前缀，在运行 kurisu 前预置，用于制造写失败与输出根预检失败。
- `[unit.mutate]`：见 §4。

单位换算与路径一律 `/` 分隔；harness 拼接时再转 OS 路径。

### 3 按退出码的语义门

| 退出 | 断言 |
| --- | --- |
| **0 / 4** | CLI 退出码；stdout 为空；诊断多重集；summary 行（格式 + 字段值，若声明）；**整树重编译**；ADR 0019 §4 的三条后置断言；声明 `stdout` 时比较 `B|` 序列 |
| **6 / 7** | CLI 退出码；stdout 为空；诊断多重集；summary 行；`outputs` 精确集合；**不重编译**（ADR 0019 §3：不完整树不是可重编译对象） |
| **3** | CLI 退出码；stdout 为空；**无 summary 行**；诊断多重集；`outputs` 为空或不存在；不重编译 |
| **2** | CLI 退出码；stdout 为空；**无 summary 行**；不重编译 |
| 全部 | stderr 不含 `kurisu: internal error (panic)`；每个 case 用全新工作目录与全新 `-o` |

**重编译门**（照 ADR 0019 §2 的契约位，不看 harness 自由位）：

```text
javac -encoding UTF-8 -source 8 -target 8 -proc:none -implicit:none \
      -sourcepath <空目录> -d <全新 class 目录> -cp <deps...> @<sources.args>
```

- 源文件集合 = `-o` 下全部 `.java`，一个不少、一个不多；参数顺序按相对路径字节序。
- `-cp` 只放 `lib/` 编译产物；**输入单元的目录/jar 与输出根都不进 `-cp`**。
- 后置断言：每个 `.java` 的顶层类在 `-d` 下有对应 `.class`；每个文件名简单名含 `$` 的 `.java`（独立回退类）的 `.class` 没有 `EnclosingMethod`、且 `SourceFile` 指向自身文件名。
- 运行侧 `-cp` = `<重编译 class 目录>` 在前 + `lib/` 在后 + 探针 class 目录；`java` 命令行同样不得含输入单元路径。
- exit 4 的树是完整的（只是方法体是占位体），因此**也走重编译与运行**；用例的 `main` 只调用健康方法。
- 缺 JDK 8 直接失败，不 skip（v0.1 §9.2/§9.6 不变）。
- javac/java 调用带上 `-J-Duser.language=en`，失败信息按字节序稳定。

### 4 物化变更：病态输入全部由 javac 产物派生

`[unit.mutate]` 在物化后、运行前对容器做确定性改写；**`unit.toml` 不放任何期望或变更**（ADR 0024 §6 的三字段保持原义），变更是**单元用例**的属性。

| 键 | 语义 |
| --- | --- |
| `omit = ["p/Outer.class"]` | 按 entry 路径剔除（目录形态同用相对路径） |
| `omit_all = true` | 物化出零条目的容器（空单元），用于 3 |
| `duplicate = [{ from = "p/A.class", to = "copy/A.class" }]` | 复制 entry，两条自称同一 `this_class` |
| `relocate = [{ from = "p/A.class", to = "q/A.class" }]` | 改 entry 路径，不改字节（错位、multi-release、改名成 `module-info`/`package-info` 都用它） |
| `patch_major = [{ entry = "p/B.class", major = 53 }]` | 改写 offset 6..8 的 major 版本 |
| `truncate = [{ entry = "p/B.class", bytes = 64 }]` | 从尾部删固定字节数（保留常量池与 `this_class`） |
| `corrupt_zip = true` | 只对 `via = "jar"`：去掉 jar 尾部的 EOCD/中央目录，制造坏 zip |

- 仓库不签入任何 `.class`；所有病态样本都可由 javac 8 重编 + 上表改写复现。
- 变更顺序固定：`omit`/`omit_all` → `duplicate` → `relocate` → `patch_major` → `truncate` → `corrupt_zip`；`prepare` 在物化之后、运行之前执行。
- 变更只影响本次用例的容器，不写回 `tests/fixtures/`。

### 5 行为行、身份组与诊断/汇总的断言粒度

- **行为行**：fixture 输出中以 `B|` 开头的行是**重编译门唯一参与 diff 的表面**。原输入运行与重编译运行的 `B|` 序列都必须与 `stdout` 文件逐行相等（顺序敏感）。`N|`（二进制名）与 `R|`（反射身份）只在用例声明 `identity` 时合法；否则任一 `N|`/`R|` 行即用例违规（防「用白名单掩盖真实回归」）。
- **身份组**：期望的是**重编译后**的事实，不与原输入的同一行比较：回退类是顶层、`isAnonymousClass()==false`、`getEnclosingClass()==null`、`getSimpleName()` 等于回退名、`this$0` 不是 synthetic。不为每种回退形态复制一份 identity（身份偏差是独立回退的固有后果，ADR 0019 §6）。
  > **v0.3 修订（[#87](https://github.com/sodekim/kurisu/issues/87)）**：上句被取代。身份组按**形态**声明，不再只有 `AccessorKept` 一条；「哪些用例必须声明 identity」由 [ADR 0019](./0019-recompile-contract.md) §6.2 的声明耦合规则决定（`diagnostics` 出现四个 standalone 码之一 ⇒ 必须声明），由 `validate_cases` 在清单期断言。钉的位与不钉的面同在 §6.2；矩阵条数不变。
- **诊断多重集**：T0 只锁 `severity[Code]` 的出现次数（同一码出现几次写几项）。`stage`、`subject`、`message` 与行序都不进 T0：v0.2 新码的 stage 名与 subject 形状由实现决定，文本行序又受「同类内方法级 + 类级诊断如何交织」影响，而 ADR 0017 §4 真正要守的是**码、严重度、跨类顺序**。跨类顺序与 subject 由批次聚合层的单测在结构化诊断上断言，不比文本。
- **汇总**：T0 断言 stderr 末行是 summary、键名与顺序固定；字段取值由 `summary` 字段声明时精确比较，缺省时只断言形状。原因是计数值取决于尚未存在的 fixture 组成与 v0.2 实现（例如匿名类编号、折叠后 `files` 与 `candidates` 的差），本票不写死猜测值；实现票首跑后填入，属于评审项。
- 单文件 v0.1 case 的断言完全不变：仍是 `stdout` 文本、`code` 命中、exit 4/5 的旧口径，不引入 `B|`。

### 6 矩阵：21 个正例 + 19 个负例

**正例（exit 0/4）**：

| # | 用例 / unit | via · cp | exit | 组成与覆盖 |
| --- | --- | --- | --- | --- |
| P1 | FoldLocal | dir · unit | 0 | 方法内局部类捕获参数 + 私有字段，宿主折叠；2 候选类 → 1 文件 |
| P2 | FoldAnon | dir · unit | 0 | 匿名类继承带构造实参的基类 + 实例初始化块 + `this$0` |
| P3 | FoldMember | dir · unit | 0 | 成员嵌套类完整宿主（实例 + 静态成员），全部折叠 |
| P4 | AccessorInline | dir · unit | 0 | 成员类读写宿主私有字段/调用私有方法：`access$` 内联，输出无 `access$` |
| P5 | AccessorKept | dir · unit | 0 | lambda 体里的匿名类读宿主私有字段 → 独立回退 + `$access$NNN` helper；`warn[AccessorKept]` + `warn[LocalClassInLambda]`，degraded=1，identity 组 |
| P6 | EnumSwitchCross | dir · unit | 0 | 跨类 enum switch 还原成 `switch (e)`；holder 不产出、不计 skipped |
| P7 | EnumBodySwitch | dir · unit | 0 | 带常量体的枚举提升（`A(args){...}`）与跨类 switch 同现（ADR 0021 + 0022） |
| P8 | LocalInLambda | dir · unit | 0 | lambda 体里的局部类 → 独立回退；`warn[LocalClassInLambda]`，degraded=1 |
| P9 | CaptureUnused | dir · unit | 0 | 未实例化局部类：保留 `val$a` 合成字段/参数；实测两条 warn——`CaptureDiverged`（捕获折不了）与 `AnonymousShapeDiverged`（没有调用点可内联，只能独立回退），`degraded=2`（实现勘误登记于 [#61](https://github.com/sodekim/kurisu/issues/61)：原写 `degraded=1`，实测为 2） |
| P10 | CpExternal | dir · unit | 0 | `-cp` 外部依赖元数据可见：三元公共上界取外部祖先 |
| P11 | CpExternal（同 unit） | dir · **none** | 0 | 去掉 `-cp`：缺失类降级仍整树重编译、行为一致 |
| P12 | JarTree | **jar** · unit | 0 | 多顶层 + 成员/局部/匿名折叠 + 独立回退 + 外部依赖；整树重编译与三条后置断言的主场 |
| P13 | Placeholder | dir · unit | **4** | 方法占位、树完整、重编译通过；`error[Unrepresentable]` |
| P14 | DupEntry | dir · unit | 0 | `error[DuplicateClass]`、保留排序在前者、其余条目计 skipped |
| P15 | Misplaced | dir · unit | 0 | `warn[MisplacedClass]`、按 `this_class` 写出 |
| P16 | MultiRelease | dir · unit | 0 | `warn[UnsupportedMultiRelease]`、`META-INF/versions/**` 整片忽略 |
| P17 | UnsupportedEntry | dir · unit | 0 | `module-info.class` / `package-info.class` 按名跳过，各一条 `warn[UnsupportedEntry]` |
| P18 | ExtraEntries | dir · unit | 0 | `unit.toml` 的 `extra_entries`（manifest、资源文件）不收、不复制、不诊断；该 unit 为 T0-only，显式声明 `outputs` |
| P19 | EnumSwitchDegraded | dir · unit | **4** | 降级 enum（`final class` 形态）的两处 `case CONST:` 都拒绝还原：本单元内成员类与跨单元各一条 `error[EnumSwitchUnresolved]`，`placeholders=2`、`degraded=0`；树完整、整树重编译、行为一致 |
| P20 | InnerSuper | dir · unit | 0 | 成员类继承**同一外层实例**的另一个非静态成员类（ADR 0012 §7 修订）：带实参 / 无参 `super()`、再被兄弟成员类继承、私有父构造器经访问器构造器、父类外层是本类外层的超类型五种形态都写成合法 `super(rest)`；11 候选 → 2 文件、零诊断、零占位、`degraded=0` |
| P21 | CompareWide | dir · unit | 0 | `lcmp`/`fcmp*`/`dcmp*` 折回源码比较：`long`/`float`/`double` × 六运算符 + `Float.NaN`/`Double.NaN` 实参 + `!(a <= b)` 形态；1 候选 → 1 文件、零诊断（[ADR 0028](./0028-cmp-sign-folded-into-branch.md)） |

**负例 / 异常（exit 2/3/6/7）**：

| # | 用例 | 制造方式 | exit | 断言 |
| --- | --- | --- | --- | --- |
| N1 | NoSuchPath | `input = "{work}/missing-classes"` | 3 | 无 summary、无产物 |
| N2 | EmptyUnit | unit + `omit_all` | 3 | 空单元 |
| N3 | BadZip | unit + `via = "jar"` + `corrupt_zip` | 3 | 坏 zip |
| N4 | CpInvalid | `classpath = "none"` + `-cp {work}/missing-deps` | 3 | `-cp` 不存在 |
| N5 | CpIsFile | `-cp {classes}/p/FoldLocal.class` | 3 | 单 `.class` 不作 `-cp` 条目 |
| N6 | OutRootFail | `prepare = ["file:{work}/blocker"]` + `-o {work}/blocker/out` | 3 | 输出根预检失败、无产物 |
| N7 | OnlySynthetic | 全部条目 `relocate` 成 `module-info.class`/`package-info.class` | 3 | 结构过滤后零候选 |
| N8 | OnlyHolder | `omit` 掉除 `$SwitchMap` holder 外的所有类 | 3 | ADR 0022 §1 的空单元 |
| N9 | MissingHostMember | `omit` 宿主类，留成员类 | 6 | `error[MissingHost]`、`outputs = []` |
| N10 | MissingHostLocal | `omit` 宿主类，留局部类 | 6 | `error[LocalClassUnhosted]`、`outputs = []` |
| N11 | Version53 | `patch_major` 一个类 | 6 | `error[UnsupportedVersion]`、其余类照写 |
| N12 | Truncated | `truncate` 一个类 | 6 | `error[InvalidClassfile]`、其余类照写 |
| N13 | Cascade | 宿主类级失败（`CtorUnrepresentable` 形状）+ 一个成员类 | 6 | 只有宿主一行根因诊断，成员计 failed、不单独报 |
| N14 | AllVersion53 | 全部类 `patch_major` | 6 | **不是 3**：版本不符的条目仍是候选类（ADR 0017 §2） |
| N15 | WriteDirSquat | `prepare = ["dir:{out}/p/FoldLocal.java"]` | 7 | `error[WriteFailed]`、无产物 |
| N16 | DirNoOut | `out = false` | 2 | 目录输入缺 `-o` |
| N17 | DirDump | `-o` + `--dump=body` | 2 | 批次与 dump 互斥 |
| N18 | CpNoValue | `-cp` 缺值 | 2 | 用法错误 |
| N19 | EnumBodyUnhosted | `omit` 宿主 enum，只留常量体 | 6 | 每个 body 一条 `error[EnumConstantBodyUnhosted]`；`constant_body_host` 仍然认出它是 body，不是 `LocalClassUnhosted`（ADR 0021 §6） |

刻意不做的构造型负例：`AccessorUnresolved`（要非 javac 的访问器形状）、`EnumConstantHostUnsupported`（ADR 0021 已取代该形态）。`EnumSwitchUnresolved` 原先在此列，M4 收口补成 P19：它不需要摘 holder，只要 enum 本身走降级形态（用户静态初始化器即可），所以构造并不脆弱。

> **v0.3 补充（[ADR 0036](./0036-v03-verification-matrix.md) §2）**：矩阵扩到 **58 条（35 正例 / 23 负例）**，新增 P22–P35 与 N20–N23，既有 40 条只加不改。
>
> - **`StandaloneIllegal` 从上面的「刻意不做」转为可做**：票 [#84](https://github.com/sodekim/kurisu/issues/84) 把档 5 的触发面钉在「匿名类基类要求的外层实例不是本类词法外层」与「独立顶层类写不出访问器父构造器的 `super`」，两者都由 javac 8 直接产出（`other.new Inner(...) { }`），不再需要非法基类。用例是 N20 `AnonInnerBaseAccessor`。
> - **`$` 整名非法**这条负例仍然不存在：ADR 0027 §4 的 entry 级改写不改 `this_class` 的常量池名字，造不出「源码不可拼写」的类；该判据归 [#92](https://github.com/sodekim/kurisu/issues/92)，矩阵不为它预留空槽。
> - **降级用例的行为门只证可运行**（§3 的 exit 0/4 路线不变）：P29 `StaticInitDropped` 仍声明 `stdout`，但 fixture 必须让被丢的副作用不可观察。

### 7 与 ADR 0015/0022 码表在批次里的对齐

ADR 0017 §7 的码表只收了它自己引入的批次码；ADR 0015 §9 / ADR 0022 §4/§6 的码没有批次列。本文补一行映射，**不重开 0017，也不新增产品码**：

| 码 | 来源 | 电平 | 批次产物 | 退出贡献 |
| --- | --- | --- | --- | --- |
| `LocalClassUnhosted` | ADR 0015 §9 | error | 该类无输出 | 6 |
| `StandaloneIllegal` | ADR 0015 §9 | error | 该类无输出 | 6 |
| `EnumConstantBodyUnsupported` | ADR 0021 §6 | error | 该类无输出 | 6 |
| `EnumConstantBodyUnhosted` | ADR 0021 §6 | error | 该类无输出 | 6 |
| `AccessorKept` | ADR 0022 §4 | warn | 写出（`$access$NNN` 改名片） | 0，计 degraded |
| `EnumSwitchKept` | ADR 0022 §6 | warn | 写出（kept 的 int switch + 自类 map） | 0，计 degraded |
| `CaptureDiverged` / `LocalAnonEscaped` / `AnonymousShapeDiverged` / `LocalClassInLambda` / `LocalClassHostFailed` | ADR 0015 §9 | warn | 写出 | 0，计 degraded（档 2 的 4 来自宿主占位） |
| `AccessorUnresolved` / `EnumSwitchUnresolved` | ADR 0022 §4/§6 | error | 方法占位 | 4 |

> **v0.2 修订（[ADR 0021](./0021-enum-constant-body.md) §6）**：本表原列 `EnumConstantHostUnsupported`（ADR 0015 §9），该码已由 ADR 0021 删除，换成 `EnumConstantBodyUnsupported` / `EnumConstantBodyUnhosted` 两行；§6 「刻意不做的构造型负例」里对它的说明按此理解。

### 8 不做

- **平台敏感用例不进 T0**：目标 `.java` 符号链接写失败、大小写/Unicode 归一的目标路径冲突。CI 只有 Linux，本地有 Windows；给硬门加平台分支会让「零失败」失去意义。两者由写出计划层的单测覆盖（ADR 0019 §7），`WriteDirSquat`（N15）保留 7 的可移植半边。
- **T0 不跑三形态、不双跑**：ADR 0024 §5 已经拥有「目录 + 规范序 jar + 逆序 jar 对同一 golden 逐字节一致」与库入口双跑。
- **不签入 `.class`**，不引入 `corpus/edge` 式生成器；病态样本一律 javac 产物 + §4 变更。
- **不新增产品诊断码**，不改 ADR 0017 的码义；§7 只是补批次映射。
- **不做 `-cp` 内部的同名冲突与错位类**：ADR 0014 §6 已定 `-cp` 惰性、不枚举、不可见。
- **不在 T0 断言输出树字节或 `.class` 集合**：前者属 T1，后者是 javac 的合成面（ADR 0024 §5、ADR 0019 §4）。

## 后果

- 新增 `tests/fixtures/units/<Unit>/{src,lib,unit.toml}` 的跨 classfile 单元（P1–P19、N2/N7/N9–N14/N19 所需的最小 unit；P5/P8/P12 的 `src` 可复用同一批宿主形状）、`tests/fixtures/probes/<Unit>.java`、`tests/support/units.rs`、`tests/t0_units.rs`。
- `tests/fixtures/manifest.toml` 升 `schema = 2` 并落下 38 条 `[[unit]]` 声明（结构、退出码、`outputs`、诊断多重集、变更全部就位）；`tests/t0.rs` 的 schema 断言同步为 2。**`summary` 字段与 fixture 源码/期望文件暂缺**：前者依赖真实计数，后者依赖实现票按本文矩阵编写；缺 `summary` 时只断言 summary 行的形状。
- 这 38 条声明在实现票落地前是「声明先行」的：`unit`/`stdout`/`identity` 指向的路径尚不存在，旧 harness 不读它们，所以不会误跑；实现票的第一件事是让全部路径可物化并把 `summary` 填齐。
- **补充（2025-12，P20 `InnerSuper`）**：ADR 0012 §7 修订后，矩阵多一条正例——成员类继承**同一外层实例**的另一个非 static 成员类（带实参/无参/兄弟再继承/私有父构造器经访问器构造器/父类外层是本类外层的超类型），整树重编译 + `B|` 行为 diff；矩阵因此是 **39 条（20 正例 / 19 负例）**。`tests/t0_units.rs` 的 `MATRIX` 与本文 §6 的 P20 行同步为唯一事实。
- **补充（2025-12，P21 `CompareWide`）**：`lcmp`/`fcmp*`/`dcmp*` 折回源码比较（[ADR 0028](./0028-cmp-sign-folded-into-branch.md)）后，矩阵再添一条正例——`long`/`float`/`double` × 六个运算符 + `Float.NaN`/`Double.NaN` 实参 + `!(a <= b)` 形态，整树重编译 + `B|` 行为 diff 锁住 NaN 语义；矩阵因此是 **40 条（21 正例 / 19 负例）**。
- [#54](https://github.com/sodekim/kurisu/issues/54) 把本文的矩阵、声明面与语义门并进 v0.2 规格 §9.2 的替换文本；v0.1 的 §9.2 只描述单类 T0，不再改。
- 产品代码不变；T0 的门失败一律归验证层，不新增产品退出码或诊断。
- 实现票需要两个可测面：批次入口能返回逐类结果（供结构化诊断单测），以及写出计划（供 §8 的平台不变量）。两者 ADR 0017/0024 已要求，本文不重复定形状。

## 考虑过的选项

- **复用 `[[case]]` + `kind = "unit"`。** 被拒：单类 case 与单元 case 的字段几乎不相交，`Option` 化会让「语义必填」的校验散落在 runner 里，清单也失去自解释。
- **新文件 `tests/fixtures/units.toml`。** 被拒：T0 会出现两个入口，审计时要同时看两份；`schema` 升版本来就必须改 `t0.rs`，单文件没有额外成本。
- **每个 unit 断言完整输出树。** 被拒：与 T1 golden 双写（ADR 0024 §2 的精确树已经是唯一来源），且会让正例在 T1 演进时连带失败。
- **正例也强制声明 `outputs`。** 被拒：同上；只保留 T0-only 结构性正例（P18）的自愿声明。
- **诊断锁完整行（含 stage/subject/文案）。** 被拒：v0.2 新码的 stage 与 subject 形状尚未落地，锁文本会把实现细节变成契约；跨类顺序在结构化诊断上断言更稳。
- **正例不锁 summary，异常 case 才锁。** 被拒为**首版**取舍：ADR 0017 §3 的计数没有别的回归面，T1 又明确不看 summary；但本票无法给出可信数字，因此先把字段与形状钉住，取值由实现票首跑填入。
- **盲签入病态 classfile 或十六进制常量。** 被拒：provenance 不可读、javac 版本漂移时无法重生成、评审只能看二进制 diff。
- **把变更放进 `unit.toml`。** 被拒：`unit.toml` 是 T1 与 T0 共用的单元描述，变更与期望都是用例属性；放进去会让同一 unit 在不同用例下需要不同文件。
- **为每种回退形态各写一条 identity。** 被拒：身份偏差是独立回退的固有后果，一条足够钉住「回退类是顶层、身份与原名一致」的事实。
- **给 T0 加平台分支（`#[cfg(unix)]` / `#[cfg(windows)]`）。** 被拒：硬门需要跨平台恒真；平台不变量放单测。
- **T0 也跑三形态与双跑。** 被拒：与 T1 重复，且会把 T0 的耗时翻三倍。
- **把探针放进 `src`。** 被拒：反射观察在 v0.2 不可反编译，`main` 会得到占位体，把 exit 0 的用例变成 4。

## 参考

- [map #41](https://github.com/sodekim/kurisu/issues/41)、票 [#53](https://github.com/sodekim/kurisu/issues/53)
- v0.1 规格 §9.2/§9.6/附录 B（`docs/spec/decompiler-v0.1.md`）、现有 `tests/t0.rs` 与 `tests/fixtures/manifest.toml`
- [ADR 0014 输入单元](./0014-input-unit-model.md)、[ADR 0015 输出单元与局部/匿名类](./0015-output-unit-local-anon.md)、[ADR 0016 类池](./0016-classpool-read-contract.md)、[ADR 0017 退出码与错误隔离](./0017-multi-class-error-isolation.md)、[ADR 0019 整树重编译](./0019-recompile-contract.md)、[ADR 0020 lambda 体宿主](./0020-lambda-body-host.md)、[ADR 0021 枚举常量体](./0021-enum-constant-body.md)、[ADR 0022 跨 classfile 合成成员](./0022-cross-classfile-synthetic-members.md)、[ADR 0024 T1 单元 golden](./0024-t1-unit-golden.md)
- [#56 原型](../../prototype/jar-input-recompile/)（`t3/prototype-jar-input-recompile`，`a0f786a`）
