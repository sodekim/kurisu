# 原型：jar 输入到多文件输出的整体重编译

> wayfinder 票：[#56 原型：jar 输入到多文件输出的整体重编译](https://github.com/sodekim/kurisu/issues/56)
> 一次性原型，不合并产品代码。分支 `t3/prototype-jar-input-recompile`。
> 依据：[ADR 0014](../../docs/adr/0014-input-unit-model.md)、[ADR 0015](../../docs/adr/0015-output-unit-local-anon.md)、[cli-layout 研究](../../docs/research/cli-layout.md)。

## 要回答的问题

用一个小 jar（含成员/局部/匿名类与外部依赖）走一遍

```text
jar -> <out>/<pkg>/<Root>.java（宿主折叠 + 独立回退）
    -> javac 8 -cp <deps> 整体重编译
    -> 运行同一 harness，diff 输出
```

验证输出目录布局、宿主合并与 `-cp` 传递在真实工具链上是否成立，并记录缺口。

kurisu v0.2 的反编译器还不存在，所以中间这一层是**手写的目标形态输出**（`shaped/`），按 ADR 0015 的规则从 `javap` 看到的 classfile 事实写出来；它不是 kurisu 的 emitter 产物。另外用 CFR 0.152 对同一 jar 跑一遍真实反编译输出（`stage 5`），作为“真实反编译产物也能走通”的对照。

这个原型属于工具链可行性验证，不是 prototype skill 的 HTML logic/UI 形态；按仓库既有 `prototype/*/check.sh + README` 约定做。

## 运行

```bash
# 需要 mise 的 temurin-8、bash（Git Bash），无产品代码依赖
./check.sh
```

CFR 对照是可选的：把 CFR 0.152 放到 `corpus/t3/cfr-0.152.jar`，或 `CFR_JAR=<path> ./check.sh`。缺失时 stage 5 显示 SKIP。产物都在 `work/`（已 gitignore），`work/report.txt` 是完整记录。

## fixture

| 位置 | 内容 |
| --- | --- |
| `lib/src/lib/` | 外部依赖 `Greeter`、`Version`（v1），打成 `work/deps/lib.jar` |
| `app/src/p/Outer.java` | 成员内部类、静态嵌套类、两个方法各一个局部类、一个匿名 `Supplier`；私有字段被嵌套类读取 |
| `app/src/p/HostFieldAnon.java` | 字段初始化器里的匿名类（无语句位置插快照），原二进制名 `p.HostFieldAnon$1` |
| `app/src/p/Switcher.java` | enum switch，javac 生成 `p.Switcher$1`（`$SwitchMap$p$Color`） |
| `app/src/p/Service.java` | 使用 `lib.Greeter` 与 `lib.Version.NAME` |
| `app/src/lib/Version.java` | 与依赖同 FQN 的 v2，用来测“输入单元覆盖 `-cp`”在重编译时是否保持 |
| `probe/src/p/Probe.java` | 同一个 harness：`B|` 行为行、`N|` 二进制名、`R|` 反射身份 |
| `shaped/` | 手写的 ADR 0015 目标输出（7 个 `.java`） |
| `probes/naming/` | 独立回退类 `$1` 与 javac 匿名类编号的冲突探针 |
| `probes/accessor/` | 保留 `access$000`（ADR 字面）与改名后的对照 |

`shaped/` 的布局就是目标布局：

```text
lib/Version.java
p/Color.java
p/HostFieldAnon$1.java   # 独立回退类，包级，保留原二进制名
p/HostFieldAnon.java     # 宿主合并，字段初始化器调用回退类
p/Outer.java             # 成员/局部/匿名类折叠进宿主
p/Service.java
p/Switcher.java          # 没有 p/Switcher$1.java：合成类由 javac 重生成
```

## 结果

| 检查 | 结果 |
| --- | --- |
| 输入 major 52 | 通过 |
| 目标布局（7 个 `.java`，无多余源文件） | 通过 |
| 单次 `javac 8 -cp deps/lib.jar` 编译整个输出树 | 通过 |
| 行为 diff（`B|` 行） | 完全一致 |
| 不传 `-cp` 编译 | 失败（`lib.Greeter` 不在输出树里），符合预期 |
| 外部依赖 `-cp` 传递 | 成立（编译与运行都需要） |
| CFR 真实输出：编译 + 行为 diff | 通过；`summary.txt` 落在输出根 |
| `-cp` 顺序（输出目录 vs 依赖） | 顺序错误会静默内联 `lib-v1` 常量 |
| 输入 jar 放进 `-cp` | 全量源码时“能过”；缺一个回退源时运行期 `NoSuchMethodError` |
| 宿主单文件增量重编译 | 静默把独立回退类的 `$1` 覆盖成匿名类 |
| ADR 0015 §7 字面保留 `access$000` | javac 8 报 “conflicts with a compiler-synthesized symbol” |
| 把保留访问器改名出 `access$NNN` | 编译并运行通过（`field:2` / `method:3`） |

## 结论

**布局、宿主合并、`-cp` 传递本身成立，但只在“整棵输出树、一次 javac、输出目录在依赖之前、输入单元不进 `-cp`”这个调用契约下成立。** 有三处需要在 v0.2 规格里补规则：

### 1 整体重编译是硬要求，不是效率选择

- 宿主与独立回退类互相引用：宿主字段初始化器 `new HostFieldAnon$1(this)`，回退类的 `get()` 回读 `HostFieldAnon.access$000`。逐文件编译没有合法顺序。
- 更隐蔽的是类名分配：整棵树一次编译时，javac 会把匿名类从 `Collide$1` 跳到 `Collide$2`（`$1` 已被独立回退类的顶层源文件占用）；只重编译宿主（即使 `-cp` 里已有上次产物）时，javac 仍把匿名类命名为 `Collide$1`，**静默覆盖独立回退类**，不报错。
- 证据：`work/collide-whole/`（`$1` 无 `EnclosingMethod`，`$2` 有）与 `work/collide-host/`（`$1` 有 `EnclosingMethod`）。
- 对验证的影响：T0/T1/T2 的“重编译门”必须一次传入全部输出 `.java`，并断言类集合，不能按 root/按文件增量编译。

### 2 `-cp` 是解析面，重编译时必须精确复刻

- 输出树不复制外部依赖；没有 `-cp deps/lib.jar` 时 `lib.Greeter` 缺失，编译失败。这是预期，也说明 `-cp` 必须跟着输出树走到重编译/运行。
- 顺序会改变语义：`-cp "输出目录;deps/lib.jar"` 时，重编译的 `lib.Version` v2 胜出；`-cp "deps/lib.jar;输出目录"` 时 javac 从依赖里内联 `lib-v1` 常量，结果静默变成 `lib-v1`。ADR 0014 的“输入单元覆盖 `-cp`”必须在重编译命令里显式保持（输出目录在前，或一次传全部源文件）。
- 输入单元的 jar/classes **不应**放进重编译 `-cp`。全部输出源都在时 javac 不报错、行为也碰巧一致；少一个回退源时，javac 把原匿名类当成内部类，生成 `(HostFieldAnon, HostFieldAnon)` 构造器调用，运行期 `NoSuchMethodError`。证据：`work/partial/` 的 `HostFieldAnon.class` 与 `work/partial.txt`。
- 结论：重编译调用（类路径顺序、排除输入单元、全量单次）应写进验证规格与 CLI 文档，不能留给用户拼 `javac` 命令。

### 3 ADR 0015 §7 的“保留 `access$` 方法”照字面写不出来

- javac 8 的 `access$000` 是 `ACC_STATIC, ACC_SYNTHETIC`、包级（不是 private），独立回退类可以调用。
- 但宿主源码一旦声明 `static int access$000(...)`，而宿主又内联了读取私有成员的嵌套类，javac 会报：

  ```text
  error: the symbol access$000(Access) conflicts with a compiler-synthesized symbol in Access
  ```

  javac 自己也要合成 `access$000`，源码声明的同名符号与它冲突。
- 这个组合很常见：某个匿名类走独立回退，另一个匿名/局部类内联并读私有字段。把保留访问器改名出 `access$NNN` 命名空间（探针用 `kurisu$access$0`）即可编译并保持行为（`field:2` / `method:3`）。合成访问器不是源码身份的一部分，改名是安全的。
- 需要决定：改名规则（经 NameTable 避让）、把被访问成员放宽到包级并直接内联、还是整个宿主强制回退。这个决定天然属于 [#48](https://github.com/sodekim/kurisu/issues/48)，已在该票留证据。

### 4 `$SwitchMap` 的合成类不是匿名类

- `p.Switcher$1` 有 `ACC_SUPER, ACC_SYNTHETIC`，自条目是匿名（`inner_name_index == 0`），`EnclosingMethod` 指向 `p.Switcher` 且 `method_index == 0`，字段是 `$SwitchMap$p$Color`。按 ADR 0015 §3 只看自条目，它会被当成“静态初始化器里的匿名类”。
- 它必须被识别为编译器生成的 switch-map，由 enum switch 还原消费，**不产出任何输出单元**。目标输出里没有 `p/Switcher$1.java`，重编译由 javac 重新生成 `p/Switcher$1.class`，行为一致。
- 这是 [#48](https://github.com/sodekim/kurisu/issues/48) 的 `$SwitchMap` 规则在“类”这一层的补充：不仅要还原方法体里的 `$SwitchMap` 读取，还要在输出单元阶段吞掉这个合成类。

### 5 运行 diff 只能比行为，不能比类身份

- 局部类的编号会随方法顺序改变：`p.Outer$2Local` -> `p.Outer$1Local`。
- 独立回退的匿名类保留名字，但失去 `InnerClasses`/`EnclosingMethod` 元数据：`isAnonymousClass()` true -> false，`getEnclosingClass()` `p.HostFieldAnon` -> `null`，`getSimpleName()` `""` -> `"HostFieldAnon$1"`，`this$0` 的 `isSynthetic()` true -> false。
- CFR 的内联路线在本 fixture 上保住了名字与身份；kurisu 的独立回退路线保不住。ADR 0015 §9 已把独立回退记为 degraded；验证侧要把它落成“行为 diff 是门，身份 diff 是已知偏差（或 fixture 回避反射身份）”，否则任何打印类名/反射的 fixture 都会假失败。
- 同理，输出 `.java` 文件数（7）不等于重编译后的 `.class` 数（13）：`Switcher$1`、访问器、bridge 都会被重生成。布局断言只能对着 `.java` 文件做。

## 局限

- 只在 Windows + Temurin 8.0.504 + Git Bash 上跑过；没测 Linux 路径、只读输出目录、符号链接、超长路径。
- fixture 只有一个小 jar；没有真实第三方 jar 的规模、混淆、资源文件、多版本 entry。
- `shaped/` 是手写的目标形态，不是 kurisu 输出；它验证的是“这个形状在 javac 8 上成不成立”，不验证 emitter 的实现难度。
- CFR 只跑了一个 fixture、一个版本；它的成功不代表 kurisu 的实现路线，只作为“真实反编译产物也能走通”的对照。
- 没有测 serialization、注解、泛型桥接、`$deserializeLambda$`、TWR、`assert` 等身份/行为敏感面；这些留给对应的 T0/T1/T2 票。

## CFR 来源

`corpus/t3/cfr-0.152.jar`（本地语料，gitignored）：<https://repo1.maven.org/maven2/org/benf/cfr/0.152/cfr-0.152.jar>，SHA-256 `f686e8f3ded377d7bc87d216a90e9e9512df4156e75b06c655a16648ae8765b2`（与 [cli-layout 研究](../../docs/research/cli-layout.md) §8.3 一致）。
