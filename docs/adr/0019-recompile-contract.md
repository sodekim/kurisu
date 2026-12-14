# v0.2 输出树整体重编译的调用契约与独立回退类名

状态：已接受（v0.2 规划，2026-12-11）。本 ADR 落定 [map #41](https://github.com/sodekim/kurisu/issues/41) 的票 [#59](https://github.com/sodekim/kurisu/issues/59)，输入是 [#56 原型](../../prototype/jar-input-recompile/)（分支 `t3/prototype-jar-input-recompile`，commit `a0f786a`，结论见票内 comment）、[ADR 0014](./0014-input-unit-model.md)（输入单元与 `-cp` 惰性链）、[ADR 0015](./0015-output-unit-local-anon.md)（输出单元、形态阶梯、独立回退类）与 [ADR 0017](./0017-multi-class-error-isolation.md)（退出码与写失败），以及 `temurin-8.0.504+1` 上的复验。本文只定**调用契约、回退类名稳定性、身份偏差的验证口径与同 run 目标路径唯一性**；不实现，不改产品代码，不重开已定前提。

固定前提：ADR 0014 的输入单元与 `-cp` 语义、ADR 0015 的输出单元划分与形状阶梯（含独立回退类的原二进制名）、ADR 0017 的退出码矩阵、Java 8 / major 52、单类输入保持 v0.1 行为。`access$` 保留与 `$SwitchMap` 消费归 [#48](https://github.com/sodekim/kurisu/issues/48)，不在本文范围。

> **v0.3 修订（[#87](https://github.com/sodekim/kurisu/issues/87)）**：§6 由「偏差是独立回退的固有后果、只声明不设门」升级为**三级偏差、逐级门位置与永久接受边界**（§6.1），并把「哪些用例必须声明 identity」定成 T0 清单期规则（§6.2）与不支持面（§6.3）。口径来自 `temurin-8.0.504+1` 上对独立回退类的逐位实测；§1–§5、§7–§10 的契约不变。

## 背景

v0.2 的输出树要能被 `javac 8` 整体重编译并运行 diff。票 #56 已经证明布局、宿主折叠与 `-cp` 传递本身成立，但留下四个未定项：

1. 整树编译是不是唯一支持契约，增量重编译怎么处理；
2. `-cp` 在重编译与运行两侧的形态；
3. 独立回退类保留原二进制名之后，与 javac 的 `$N` 分配如何协作、稳定性怎么定义；
4. 行为一致之外的二进制名与反射身份偏差，在 T0/T1/T2 怎么记录或豁免。

这四项都不是效率问题：#56 已经证明宿主单文件增量重编译会把重生成的匿名类命名为 `$1`，**静默覆盖**独立回退类 `Outer$1.class` 且不报错。契约必须把“什么算支持”写死，否则验证门跑绿的同时产物可能已经错位。

## 事实底座

`temurin-8.0.504+1`、Git Bash 实测；未注明的来自 #56 原型的 `check.sh` 记录。

| 实验 | 结果 |
| --- | --- |
| 整树一次 javac | javac 让匿名类避开已声明的顶层名：存在顶层 `Collide$1` 时，宿主里的匿名类得到 `Collide$2`；回退类保持 `$1`、无 `EnclosingMethod` |
| 宿主单文件 + 上次产物在 `-cp` | 匿名类重新占用 `$1`，**静默覆盖**回退类 `$1.class`，javac 退出 0 |
| 名字分配与文件顺序 | 两种源文件参数顺序（正序/逆序）编出的类集合逐字节同名；编号由源码文本顺序决定，不由参数顺序决定 |
| 名字分配与已占用名 | 顶层 `Outer$1Local` 存在：同名局部类让到 `Outer$2Local`，匿名类仍拿 `$1`/`$2`。顶层 `Outer$2` 存在：匿名类拿 `$1`/`$3`，两个局部类拿 `$2Local`/`$1Second`。表现为**每个名字前缀各自从 1 计数、撞上本次编译里已声明的顶层类名就加一** |
| 整树编译的 `-cp` 顺序 | 输出树里同名源 `lib.Version`（v2）与依赖 `lib-v1` 并存时，`out:deps`、`deps:out`、只放 `deps` 三种都得到 v2：有源时同名类来自源，顺序无影响 |
| 单文件增量编译的 `-cp` 顺序 | 只编 `Service.java` 时，`out:deps` 得到 v2，`deps:out` 静默内联 `lib-v1`（#56 stage 6） |
| 运行时 `-cp` 顺序 | 非常量成员：classes 在前得 v2，deps 在前得 v1。常量会被编译期内联，运行期顺序被掩盖 |
| 输入单元进 `-cp` + 全量源 | 编译通过、行为碰巧一致，但原类被静默混入 |
| 输入单元进 `-cp` + 缺一个回退源 | 原匿名类被当内部类，生成 `(Host, Host)` 构造器调用，运行期 `NoSuchMethodError` |
| `-sourcepath` 缺省 | javac 8 缺省把 classpath 当 sourcepath 搜索；`-implicit:none` 只抑制隐式 class 输出，实测 `-sourcepath src` + 只给 `A.java` 仍退出 0 且少写 `B.class`；`-sourcepath` 指向空目录才让缺类变成硬 `cannot find symbol` |
| `@argfile` | javac 8 支持 `@file`，用于绕过平台命令行长度上限 |
| 大小写不敏感的目标路径 | Windows 上先写 `Foo.java`、再写 `foo.java`，第二次**静默替换**第一次的内容，目录里仍是 `Foo.java` |
| 类型与包同 FQN | `class p.Outer$1` 与 `package p.Outer$1` 同时存在时 javac 报 “package … clashes with a type with the same name”；单次 javac 编译产不出这种组合，分开编译再合并的输入才可能出现 |
| 身份偏差 | 独立回退的匿名类：`isAnonymousClass` true→false、`getEnclosingClass` → `null`、`getSimpleName` `""` → `HostFieldAnon$1`、`this$0` synthetic true→false；局部类编号随方法顺序漂移（#56） |

三条推论决定了本文：

1. **整树编译是语义要求，不是效率选择。** 宿主与回退类互相引用，逐文件没有合法顺序；更危险的是增量重编译的静默覆盖。
2. **回退名保留成立，但依赖 javac 的跳号行为。** 名字分配是 javac 的（我们无法在源码里预留），行为确定且与文件顺序无关；契约可以依赖它，但必须用后置断言兜底。
3. **行为是唯一可比的表面。** 二进制名与反射身份在独立回退下必然变化；验证门只能把行为当硬门，把身份当声明式偏差。

## 决策

### 1 唯一支持契约：整棵输出树、一次 javac、全新空输出目录

- **输出树 (Output Tree)**：一次运行写出的全部 `.java`，即全部输出单元（含独立回退类），按 `<out>/<pkg>/<Root>.java` 布局。**不是**“某个 root 的子树”，也不是“本次改动的文件”。
- 契约要求：**一次 `javac` 调用收下整棵树的全部 `.java`**，`-d` 指向本次新建的空目录。按文件、按 root、部分输出树的重编译一律**不支持**。
- 不支持的含义：只写进文档与验证门，产品**不检测**、不降级、不尝试修补。`-d` 复用旧产物不在契约内（验证门每次清空）。
- 理由（#56 证据）：宿主与回退类互相引用，逐文件编译没有合法顺序；宿主单文件重编译会把匿名类重新命名为 `$1` 并静默覆盖回退类，javac 退出 0、产物错位。
- **退出 6 的不完整树不是可重编译对象**：有候选类没有输出时，输出树按定义不完整；不要用“把输入单元加进 `-cp`”来让它编过（§3）。
- **单类输入不变**：v0.1 行为（stdout、无 `-o`、无独立回退）不涉及输出树，也不进入本契约。

### 2 javac 命令形态：契约位与 harness 自由位

canonical 形态：

```text
javac -encoding UTF-8 -source 8 -target 8 -proc:none -implicit:none \
      -sourcepath <empty-dir> -d <fresh-classes-dir> -cp <deps...> @<sources.args>
```

**契约位**（每次重编译必须满足，验证门逐条断言）：

| 项 | 规则 | 理由 |
| --- | --- | --- |
| 调用次数 | 一次 javac 收全部 `.java` | §1；逐文件没有合法顺序 |
| 源文件集合 | 全部输出单元的 `.java`，一个不少、也不额外加 | 缺一个回退源就是 `NoSuchMethodError`；多一个源会改变类集 |
| `-d` | 本次新建的空目录 | 旧产物不得参与；运行期只能看到本次编译结果 |
| `-encoding UTF-8` | 必须 | 输出固定 UTF-8（ADR 0015 / cli-layout 研究） |
| `-source 8 -target 8` | JDK 8 上即默认；更高 JDK 必须 `--release 8` | 输出目标锁 Java 8 |
| `-proc:none` | 必须 | 依赖 jar 里的注解处理器不得参与，编译必须 hermetic |
| `-sourcepath` | 指向**空目录** | javac 缺省用 classpath 找源；依赖目录里的 `.java` 会被隐式编入，产物混入非 kurisu 的类 |
| `-implicit:none` | 必须 | 保险：任何未列出的源都不得物化成 class；它不负责报错，空 `-sourcepath` 才是硬失败来源 |
| `-cp` | 只放外部依赖（§3） | 输入单元或输出根都不放 |

**harness 自由位**（不构成契约，允许随平台调整）：`@argfile`（大输出树必须用；javac 8 已支持，argfile 的字符集按平台默认处理，harness 负责写对）、`-g`、locale（如 `-J-Duser.language=en`）、源文件参数顺序、临时目录位置。这些不得改变契约位。

诊断测量口径（`-Xmaxerrs 0`、locale、编码属性、`cwd`）同样不构成编译语义的位；它们只服务 T2 的可编译性门，见 [ADR 0032](./0032-t2-compile-gate.md)。

### 3 两条 classpath：javac 与运行时分开

- **javac `-cp` = 本次运行的 `-cp` 原样**（可重复的外部依赖，顺序无关）。输出根**不必**在 `-cp` 上：整树编译时，输入单元里的每个类都有源在本次调用里，同名类从源解析（实测 `out:deps`、`deps:out`、只放 `deps` 都得 v2）。#56 的“输出根必须在前”是单文件增量编译的结论，不属于本契约。
- **运行时 `-cp` = `<重编译 class 目录>` 在前 + 外部依赖在后**。顺序在这里有意义：输入单元覆盖 `-cp` 的语义只有在“重编译产物先命中”时才保持（实测非常量成员：classes 在前 → v2，deps 在前 → v1；常量会被编译期内联，掩盖顺序）。
- **输入单元的 jar/目录在两条 classpath 上都不出现**：
  - 全量源时它会静默混入原 classfile，产物里一半来自 kurisu、一半来自输入；
  - 缺一个回退源时，javac 把原匿名类当内部类，生成 `(Host, Host)` 构造器调用，运行期 `NoSuchMethodError`；
  - 缺别的源时它会让“不完整树”编过，把失败藏起来。
- **验证门断言**：javac 与 java 的命令行里都不含输入单元路径；只对**完整树**（候选类全部有输出，退出 0/4）执行重编译与运行；不完整树（退出 6/7）不进入重编译门。
- 用户侧推论：输出不完整时不要靠加 `-cp` 抢救；编译失败就是正确结果。

### 4 独立回退类名：保留原名、整树协作、后置断言

- **名字**：源码名 = 原二进制名（`Outer$1` / `Outer$1Local`），文件名 = 简单名 + `.java`，包路径不变（ADR 0015 §7 不变）。
- **不预留、不改名、不因命名冲突拒绝内联组合**。输出阶段不知道 javac 的最终编号，也不应把实现绑死到某个编号算法上。
- **契约依赖**：javac 为匿名/局部类分配的名字，在遇到本次调用里已声明的顶层类名时**跳号**；分配由源码文本顺序决定，与源文件参数顺序无关（事实底座实测）。因此保留原名的回退类不会被生成名覆盖，回退类也不会让编译失败。
- **稳定性三层**：
  1. **跨运行**：同一输入 → 同一组回退类名（名字由原二进制名决定，管线保持 v0.1 的确定性）；同一次运行内不依赖文件系统顺序。
  2. **跨重编译**：回退类名恒定；**内联类的生成编号允许漂移**（匿名/局部类让号、方法顺序变化），这是已接受的**身份偏差**（§6）。
  3. **后置断言**（重编译门执行，任一条失败即门失败）：
     - 每个输出 `.java` 的顶层类在 `-d` 下有对应 `<pkg>/<Name>.class`；
     - 每个独立回退类的 `.class` **没有 `EnclosingMethod`**（证明它没有被匿名类顶替）；
     - 每个独立回退类的 `SourceFile` 指向自己的 `<Name>.java`。
- **不要求精确类集合**：javac 会重新生成 `$SwitchMap`、bridge、访问器与 `$values` 等；把 class 集合钉死等于锁死 javac 的合成面，收益为零。
- **名称合法性不在本文**：原二进制名不是合法 Java 标识符时按 ADR 0015 §4/§7 走类级失败，不发明新名字。
- **已知边界**：类型与包同 FQN（`class p.Outer$1` + `package p.Outer$1`）会被 javac 拒绝；单次 javac 编译产不出这种组合，分开编译再合并的输入可能出现，v0.2 不专门检测，由重编译门暴露。

### 5 失败判据：重编译门五步

按顺序执行，任一步失败即门失败（不是产品退出码）：

1. **javac 退出 0**。非 0 → 失败，附 stderr 末尾若干行（诊断语言固定英文，harness 用 `-J-Duser.language=en`）。
2. **顶层类齐备**：每个输出 `.java` 的顶层类在 `-d` 下有对应路径的 `.class`。
3. **回退类身份**：§4 第 3 层的三条断言全部成立。
4. **行为**（只对带 harness 入口的 fixture）：用运行时 classpath 运行重编译产物，退出 0，且 `B|` 行为行与原输入的 diff 为空。
5. **纯库 fixture**（没有可运行入口，真实 jar 多半如此）：只做 1–3，跳过第 4 步。这与 map 排除的“重编译后跑 jar 自带测试”一致。

- javac 的 warning 不算失败；`-proc:none` 后不应出现处理器输出。
- 文件列表、断言遍历顺序都按字节序排序，保证日志确定。
- 门失败一律归验证层；产品在 v0.2 不调用 javac，不新增退出码。

### 6 身份偏差：行为是门，身份是声明

- **硬门只有行为**：fixture 输出以 `B|` 前缀标识行为行；harness 只 diff `B|`。
- **未声明前缀不得出现**：`N|`（二进制名）、`R|`（反射身份）等行默认视为 fixture 违规，直接失败；避免 fixture 无意间把身份混进行为门，也避免用白名单掩盖真实回归。
- **identity fixture 组**：需要覆盖偏差时，manifest 用专门的 identity 声明描述**重编译后**的期望（例如：回退类是顶层、`isAnonymousClass()==false`、`getEnclosingClass()==null`、`getSimpleName()` 等于回退名、`this$0` 不是 synthetic），**不与原 jar 的同一行对比**。原 jar 的身份不是期望值。声明面规则见 §6.2。
- **T1**：只锁输出 `.java` 文本与输出文件集（文件名 = 顶层简单名，回退名在源层锁定）；v0.1 的 T1 不做重编译，v0.2 保持。
- **T2**：不对输出树做重编译**语义断言**（不跑行为 diff、不查身份、不锁类集合）；整树可编译性由 T2 作为**计数维度**统计，口径见 [ADR 0032](./0032-t2-compile-gate.md)。独立回退与 `CaptureDiverged` 仍按 degraded 计数（ADR 0015 §9），不新增身份指标。
- **不新增产品诊断**：身份偏差是独立回退的固有后果，`degraded` 已经表达；再加一个原因码只会变成噪声。
- **T3** 不变。

> **v0.3 补充（[ADR 0035](./0035-v03-verification-matrix.md)）**：T0/T1 的硬门不变；编译面计数进 T2 的签名记录，**什么时候签、按族怎么签、大面积 golden 变化的评审谓词**由 ADR 0035 定。本节的契约位（§2）与身份边界（§6.1–§6.3）不被它改写。

### 6.1 偏差三级与接受边界

按「偏差能被谁观察到」分三级，每级的门位置固定（`temurin-8.0.504+1` 实测，对照对象是原 javac 产物与重编译后的独立回退类）：

| 级 | 内容 | 实测 | 门 |
| --- | --- | --- | --- |
| 反射身份级 | `getSimpleName`、`getCanonicalName`、`isAnonymousClass`、`isLocalClass`、`getEnclosingClass`、`getEnclosingMethod`、`Field.isSynthetic`（`this$k`） | 匿名 `""` → 回退名（`Outer$2`）；局部 `Local` → `Outer$1Local`；`anonymous`/`local` → `false`；`getEnclosingClass`/`getEnclosingMethod` → `null`；`this$k` 的 `synthetic` → `false`；`getName` 不变 | 不进硬门；写进 identity 声明组（§6.2） |
| 结构级 | `InnerClasses` 自条目、host 侧条目、`SourceFile` | 回退类**没有** `InnerClasses` 属性；host 的 `InnerClasses` 不再列它；`SourceFile` 指向自己的 `.java` | 进后置断言（§4 第 3 层，无 `EnclosingMethod` + `SourceFile` 指向自己） |
| 编号级（R4） | 内联类的 `$N`、回退名 | 同一 `javac` 调用里已声明顶层 `Outer$1.java` 时，host 里的匿名类让到 `Outer$2`，不覆盖（跳号，不是改写）；回退名恒定 | 不锁类集合，不设门 |

**归级判据**：能被运行中的 Java 代码观察到（反射返回值）→ 反射身份级；只能在 classfile 属性里看到 → 结构级；只影响「名字 ↔ 类内容」的对应 → 编号级。新增一种偏差先按这条判据归级，再决定门的位置。

**为什么不在源码层修**：javac 只从**词法嵌套**产出 `EnclosingMethod` 与 `InnerClasses` 自条目；把回退类写成嵌套会让二进制名多一层前缀（`p.Outer$Outer$2`），改名比偏差更糟；`ACC_SYNTHETIC` 无法在源码里声明；`SourceFile` 由被编译的文件决定。因此这是表达能力的边界，不是工程不足。反过来说，内联形态的身份是逐位忠实的（`Outer$1`、`Outer$1Local` 的反射输出与原产物 diff 为空），偏差只发生在 standalone 上。

**接受边界**：v0.3 不新增任何为身份服务的产品工作；standalone 面的变化只经既有 degraded 码报告（`AnonymousShapeDiverged`、`LocalAnonEscaped`、`LocalClassHostFailed`、`LocalClassInLambda`），不设目标、不设 ratchet；v0.4 同样不承诺还原匿名/局部身份。偏差的唯一收敛路径是内联率提升，不单独为之投入。

### 6.2 声明耦合

T0 的单元用例，凡 `diagnostics` 里出现 §6.1 的四个 standalone 码之一，**必须**声明 `identity` 组；由 `validate_cases` 在清单期断言，违者是矩阵错误而不是运行时失败。identity 组钉 `N|`、`top`、`anonymous`、`local`、`simple`，有 `this$k` 时加 `outer` 与 `outerSynthetic`。

**不钉**：`canonical`（与 `N|` 同源，纯冗余）、类 `modifiers`（两态皆 0，且随 javac 版本敏感）、类 `isSynthetic`（两态皆 false，无信息）、默认 `serialVersionUID`（实测两边相同，但钉它等于承诺 Java 序列化兼容这一无关面）。

### 6.3 不支持面

- **按名字反查** javac 生成的匿名/局部类（`Class.forName("p.Outer$N")`、扫描 `Outer$*`）：编号可重排，无保证。
- **依赖 `getEnclosingClass`/`getEnclosingMethod`/`getSimpleName` 的反射框架**：对 standalone 形态行为不同（见 §6.1 的表）。
- **重编译后类集合与输入逐名一致**：不承诺（§4）。
- **Java 序列化兼容**：默认 `serialVersionUID` 在实测形态里相同，但这不是契约；跨版本反序列化不在支持面。

### 7 同 run 目标路径唯一性

- **规则**：同一 run 内，一个目标路径被某个输出单元写出后，不允许第二个输出单元再写它；后者记 `WriteFailed`（error），保留先写者，批次最终退出 7（ADR 0017 的 `7 > 6 > 4 > 0` 与“不回滚”不变）。
- **归一由目标文件系统决定**，不自造大小写表：大小写不敏感（Windows、默认 macOS）与 Unicode 归一（macOS）造成的“两个不同二进制名 → 同一路径”都归此规则。实测 Windows 上先写 `Foo.java`、再写 `foo.java` 会静默替换前者内容。
- 覆盖策略不变：**上一次 run 留下的普通 `.java` 仍按 v0.1 覆盖**；本规则只管本次 run 内部的自相覆盖。
- 这条规则与回退名无关，但“回退名 = 二进制名”会把同名类/仅大小写不同的类放大成静默丢类，所以与 §4 同批落定。
- 类型与包同 FQN 的冲突不归此规则（文件与目录名不同，文件系统可共存；由 javac 拒绝，见 §4 已知边界）。

### 8 与既有 ADR 的关系

- **ADR 0014**：输入单元、`-cp` 惰性链与“单元覆盖 `-cp`”不变；本文只规定重编译侧怎么复刻这个语义（§3）。
- **ADR 0015**：§7 的名字、可见性、成员保留、访问器规则不变；本文补上名字与 javac 编号的协作、稳定性定义与后置断言。§2 的“默认内联、独立只作回退”、§8 的形态阶梯、§9 的 degraded 计数不变。
- **ADR 0017**：退出码矩阵、优先级、写失败隔离与汇总不变；§5 的覆盖策略由本文 §7 扩展一条“同 run 目标路径唯一”，不新增诊断码（复用 `WriteFailed`）。
- **ADR 0027**：§5 的 identity 组声明面不变；「哪些用例必须声明 identity」的判定由本文 §6.2 给出，ADR 0027 §5 只留指针。
- **ADR 0015 §7 / ADR 0022**：回退类的名字、可见性、成员保留、`$access$NNN` 规则不变；本文 §6.1 只补上这些形态在 javac 产物里的**身份后果**与接受边界。
- **ADR 0032**：T2 的可编译性门消费本文 §1 的整树形态与 §2 的契约位；诊断测量口径（`-Xmaxerrs 0`、locale、编码）归 0032，不进本契约。
- **#56 原型结论的修正**：`-cp` 顺序问题（输出根在依赖之前）只属于单文件增量编译；整树契约下 javac 侧顺序无关，运行时侧顺序才有语义。

### 9 落点

本文不改产品代码；落点在验证与文档：

- **T0 harness**（[#53](https://github.com/sodekim/kurisu/issues/53)）：批量 fixture 的整树编译 helper（清空 `-d`、全量源、契约位参数、空 sourcepath、`@argfile`）、§5 五步断言、§4 三条回退断言、§6 的 `B|`/前缀协议与 identity 声明、§3 的命令行断言。
- **T1**（[#52](https://github.com/sodekim/kurisu/issues/52)）：golden 覆盖输出文件集与每个输出单元的 `.java`；不做 `-d` 侧 golden。
- **v0.2 规格**（[#54](https://github.com/sodekim/kurisu/issues/54)）：用户可见的命令形态、整树契约与“增量不支持”警告、输出不完整时不要往 `-cp` 加输入单元。
- **`src/diag.rs` / 批次写入层**：不新增码；`WriteFailed` 增加“同 run 目标路径重复”触发点（实现期）。
- 不加 CLI 开关、不写清单文件、不做 `--verify`。

### 10 验证与后续票

- **#53** 消费：整树编译门、类集与回退断言、identity fixture 协议、输入单元不入 cp 的断言。
- **#52** 消费：文件集即源层清单，回退名在 T1 锁定；不锁编译后类集。
- **#54** 消费：调用契约与用户文档；退出码表不变。
- **#89（v0.3 验证矩阵）消费**：§6.2 的声明耦合规则与四个 standalone 码的绑定；矩阵条数不变，只补 identity 声明。
- **#90（v0.3 规格）消费**：§6.1–§6.3 的「已知偏差」章节正文。
- 本文不毕业新票；#48 的 `access$`/`$SwitchMap` 规则不变。

## 考虑过的选项

- **支持按 root/按文件增量重编译。** 被拒。宿主单文件重编译静默覆盖回退类（#56 实测），且互相引用没有合法编译顺序；要“支持”只能改名或预生成占位，两者都破坏 ADR 0015。
- **产品输出根写源文件清单/`recompile.args`。** 被拒。目录本身就是清单（一文件一顶层类、文件名 = 简单名）；额外文件会污染输出根，还会变成新的格式契约，与 map 排除的工程化同向。
- **产品内置 `--verify`/`--recompile` 调 javac。** 被拒。跨越“反编译器”边界，引入 JDK 依赖与错误映射；验证层已经能承担。
- **契约不写死，交给用户自拼 javac 命令。** 被拒。`-proc:none`、空 sourcepath、输入单元排除、运行时顺序都是踩过坑的必需项，留给用户等于默认错误。
- **javac `-cp` 也强制输出根在前。** 被拒。整树编译下同名源胜出，顺序无关；把规则写成“必须在前”会误导用户以为增量编译可用。
- **允许输入单元进 `-cp` 以“补齐”失败类。** 被拒。会让不完整树编过，并在缺回退源时把原匿名类当内部类（`NoSuchMethodError`）。
- **输出阶段预留/模拟 javac 编号，冲突时拒绝内联组合。** 被拒。编号是 javac 的实现细节（按前缀计数、源码顺序决定），模拟会绑死版本；整树契约 + 后置断言已经足够暴露变化。
- **给回退名加后缀（`Outer$1$kurisu`）避开编号空间。** 被拒。违反 ADR 0015 §7 的原二进制名，身份偏差更大，且不解决增量编译的根本问题。
- **要求重编译后类集合精确等于源文件集合。** 被拒。javac 会重生成 `$SwitchMap`、bridge、`$values`、访问器；精确集合会锁死 javac 合成面。
- **把身份（二进制名/反射）也当硬门。** 被拒。独立回退必然失去匿名身份；这等于否定形态阶梯。
- **用白名单逐行豁免身份 diff。** 被拒。白名单会掩盖真实回归；声明式 identity 期望（对重编译后断言）更小、更明确。
- **不引入 `-proc:none`/空 sourcepath。** 被拒。依赖 jar 的处理器与隐式源会让编译不 hermetic；`-implicit:none` 单独还不够（实测仍可退出 0 且少一个类）。
- **同 run 目标路径重复不处理（沿用“覆盖”）。** 被拒。Windows/macOS 上会静默丢类，重编译门只能看到“少了一个类”，根因难查；一次 run 内自相覆盖没有正当场景。
- **把类型/包同 FQN 也纳入产品检测。** 被拒。文件系统上不冲突，javac 会拒绝；这种组合只可能来自分开编译后合并的输入，v0.2 不做额外扫描。
- **把独立回退类写成嵌套类，去骗 `EnclosingMethod`/`InnerClasses`。** 被拒。嵌套会让二进制名多一层前缀（`p.Outer$Outer$2`），改名比偏差更糟，而且回退类恰好靠原名与整树协作（§4）。
- **为身份偏差单开一个 ADR。** 被拒。本文 §6 本来就是它的唯一家，新编号会让口径分裂成两处；`0029` 起留给 v0.3 规格文档。
- **在 harness 里从输出树自动派生 `N|` 期望（枚举 `$` 文件）。** 被拒。要把 probe 协议扩成“参数化枚举”，收益不成比例；清单期的声明耦合规则（§6.2）已能阻止新形态静默无声明。
- **把 `canonical`、类 `modifiers`、类 `isSynthetic`、默认 SUID 也钉进 identity 组。** 被拒。前两项冗余或版本敏感，后两项是对无关面的承诺；钉多一位就多一条未来 javac 变化时的误报源。
- **v0.3 为身份做专门工作（给多使用点匿名类找内联形态，压 standalone 数）。** 被拒。会推翻 ADR 0015 §2/§6“复制类体会改变身份，不做”，且 v0.3 的主题是可编译性；只吃 #75/#76 等修复的副产品，不设目标。

## 后果

- 用户与验证层都必须**整树一次**编译；文档要明确写出“按文件/按 root 增量不支持”。大输出树依赖 `@argfile`。
- 重编译命令从“用户自由拼”变成一组契约位；验证门成为唯一执行点，产品不新增开关或文件。
- 独立回退类保留原名，回退名在源层稳定；内联类编号允许漂移，identity fixture 把这种偏差写成期望而不是回归。
- 身份偏差是**永久接受**的边界（§6.1）：三级划分给每一级定了门的位置，反射身份级只声明不设门；`.java` 层不提供任何“恢复匿名身份”的手段，唯一的收敛路径是内联率提升。
- 声明耦合（§6.2）把“新 standalone 形态悄悄没有身份断言”变成清单期错误；钉的位限于 5 + 条件 2，不锁 javac 的合成面。
- 同 run 目标路径冲突从“静默覆盖”变成 `WriteFailed`（7）：Windows 上仅大小写不同的类会变红，而不是丢一个类。
- ADR 0017 的退出码与汇总不变；`WriteFailed` 多一个触发点，`failed` 计数覆盖被冲突挡下的输出单元。
- 输出树不完整（退出 6/7）时重编译必然失败，这是契约的一部分；不要用输入单元加入 `-cp` 来绕过。
- 已知边界（类型/包同 FQN、非标识符类名）留给 ADR 0015 的类级失败与后续语料。

## 实测片段

### A. 名字分配：顶层占位 + 前缀计数

```java
// src/p/Outer.java
package p;
class Outer {
    void m() {
        Object a = new Object() {};
        class Local { int v() { return 1; } }
        System.out.println(new Local().v());
        Object b = new Object() {};
        class Second { }
        System.out.println(new Second());
    }
}
// src/p/Outer$2.java      -> class p.Outer$2 {}
// src/p/Outer$1Local.java -> class p.Outer$1Local {}
```

```text
$ javac -g -d out1 src/p/Outer.java 'src/p/Outer$1Local.java' 'src/p/Outer$2.java'
$ javac -g -d out2 'src/p/Outer$2.java' 'src/p/Outer$1Local.java' src/p/Outer.java
$ ls out1/p | sort
Outer$1.class      <- 匿名 a（$1 空着，回退类没有占 $1）
Outer$1Local.class <- 回退类，无 EnclosingMethod
Outer$1Second.class<- 局部 Second（每个前缀各自从 1 计数）
Outer$2.class      <- 回退类
Outer$2Local.class <- 局部 Local（$1Local 被占，跳号）
Outer$3.class      <- 匿名 b（$2 被回退类占用，跳号）
Outer.class
# out1 与 out2 的类名集合完全相同：源文件参数顺序不影响编号
```

### B. 整树 vs 单文件：`-cp` 顺序的真实作用域

```text
# 输出树里有 lib/Version.java（v2），依赖 jar 里是 lib-v1
$ javac -d c -cp deps.jar $(find out -name '*.java')   # 整树
$ java -cp "c:deps.jar" p.Service                      # -> lib-v2
$ javac -d c2 -cp "out:deps.jar" out/p/Service.java    # 单文件增量
$ javac -d c2 -cp "deps.jar:out"  out/p/Service.java   # -> 内联 lib-v1
$ javac -d c3 -cp "deps.jar" $(find out -name '*.java')# 整树、输出根不在 cp
$ java -cp "c3:deps.jar" p.Service                     # -> lib-v2
```

### C. sourcepath：`-implicit:none` 不负责报错

```text
$ javac -d out -sourcepath src -implicit:none src/p/A.java   # A 引用 B，只给 A
exit=0                          # B.class 没有写出
$ javac -d out -sourcepath empty src/p/A.java               # sourcepath 指空目录
error: cannot find symbol ... B                             # exit=1
```

### D. 大小写不敏感的目标路径

```text
$ cat case/Foo.java   # class Foo { int a; }
$ cat case/foo.java   # class foo { int a; int b; }   （写入“成功”）
$ cat case/Foo.java   # class foo { int a; int b; }   （被静默替换）
$ ls case             # Foo.java（目录项仍是先写者的名字）
```

## 参考

- [map #41](https://github.com/sodekim/kurisu/issues/41)
- 票 [#59](https://github.com/sodekim/kurisu/issues/59)、[#56](https://github.com/sodekim/kurisu/issues/56)
- [ADR 0014 输入单元模型](./0014-input-unit-model.md)
- [ADR 0015 输出单元与局部/匿名类形态](./0015-output-unit-local-anon.md)
- [ADR 0017 多类输入的错误隔离与退出码](./0017-multi-class-error-isolation.md)
- [`prototype/jar-input-recompile/`](../../prototype/jar-input-recompile/)
- [`docs/research/cli-layout.md`](../research/cli-layout.md)
