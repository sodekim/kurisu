# 参考实现的 jar/目录 CLI、输出布局与多类错误语义

> 票：[#43 参考实现的 jar/目录 CLI、输出布局与多类错误语义](https://github.com/sodekim/kurisu/issues/43)（map [#41](https://github.com/sodekim/kurisu/issues/41)）
> 分支：`research/cli-layout` · 日期：2026-12-11 · 基线：`main@3546ac7`
> 参考实现快照（浅克隆 tag，行号以此为准）：
>
> - CFR `0.152` @ `68477be3ff7171ee17ddd1a26064b9b253f1604f`
> - Vineflower `1.12.0` @ `b8273988af850e8cfb234ca08d129058502b032f`
> - Procyon `0.6.0` @ `05ff703eafbbbc6afa0484946f5a3f2c83d773bb`
>
> 方法：先读源码与官方 README/wiki（一手），再用 `corpus/t3/` 的三个官方发行 jar，对同一组本地 fixture 跑真实命令（Temurin 8 跑 CFR，Temurin 25 跑 Vineflower/Procyon；两者都能处理 major 52）。fixture 覆盖包路径、静态/非静态/匿名嵌套类、一个损坏 class、一个 multi-release jar。`corpus/t3/` 是本地语料，不进 git。
> 引用约定：`文件:行` 指 §8 表中 pinned commit 的仓库文件；命令与退出码是本次实测。

---

## 0. 结论

1. **三家没有一家真正做到“单入口自动识别 class/目录/jar”。** CFR 只按扩展名判 `.jar`/`.war`，其余一律当 class（不接受目录）；Vineflower 支持 class/目录/jar/zip，但“最后一个位置参数是输出”的规则让多输入语义含糊；Procyon 只支持 class 文件、jar 和 FQ 类名，目录会被当成类名加载失败。kurisu 要的单入口自动识别是三家之外的新能力。
2. **`-cp` 的语法与优先级三家互不兼容。** CFR 是单个 `--extraclasspath` 字符串（路径分隔符切分、追加到 JVM classpath 之后，后出现的条目覆盖先出现的，显式输入覆盖 classpath）；Vineflower 是可重复、可逗号分隔的 `-e/--add-external`，自己的 source 覆盖 library；Procyon **没有 classpath 选项**，它的 `-cp` 是 `--constant-pool`。`-cp` 作为 kurisu 的 classpath 短选项需要自己定义规则。
3. **输出布局的共同点是“一个 root class 一个 `.java`，嵌套类写进宿主文件”。** 三家在输入含宿主类时都把 `A$In`、`A$1` 折叠进 `A.java`；当输入只有一个 `A$In.class` 时，三家都不合成宿主壳，分别吐出 `public static class A.In`（CFR）、`public class A$In`（Vineflower）、`public static class In`（Procyon）——都不可编译或不可用。
4. **多类失败隔离是“尽量继续”，但退出码几乎不表达失败。** CFR 永远 0（运行期异常只进 stderr/summary，坏 entry 甚至静默缺失）；Vineflower 扫描期坏 class 会整批中止并退出 1，反编译期失败则写入错误占位并继续、退出 0；Procyon 逐输入/逐 entry 打印栈并继续、退出 0，只有 `-jar` 顶层 IO 失败退出非 0。没有一家给出“失败类清单 + 非 0 退出码”。
5. **没有 `--stats`。** 唯一接近清单的是 CFR 的 `summary.txt`（仅 jar/war + 输出目录时生成），内容只有标题、jar 级异常和按方法汇总的错误，没有计数；Vineflower/Procyon 只有日志和逐类 `Decompiling ...`。map #41 已把 `--stats` 排除出 v0.2，因此 kurisu 应把“最小失败汇总”当诊断，而不是统计特性。
6. **对 kurisu 的落点**（详见 §6）：按内容而非扩展名识别；`-cp` 定义“输入 > 先出现的条目 > 后出现的条目”，并让目录真正索引 `.class`；输出坚持 `<out>/<pkg>/<Root>.java` + 嵌套折叠；嵌套类单独输入要么保持 v0.1 行为、要么显式合成宿主壳，不能产出非法 Java；多类失败逐类隔离、临时文件后 rename、退出码分级并输出稳定排序的失败清单。

---

## 1. 输入识别

### 1.1 CFR：扩展名二分，目录不是合法输入

- 入口只接受位置参数 `class_or_jar_file [method]`，至少一个；参数错误时打印帮助并 `System.exit(1)`（[`Main.java:26-56`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Main.java#L26-L56)）。
- 每个位置参数独立处理：先按字符串排序，再为每个路径新建 `DCCommonState` 和 `DumperFactory`（[`CfrDriverImpl.java:48-83`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/CfrDriverImpl.java#L48-L83)）。排序使多输入的诊断/输出顺序确定。
- 类型判定只看小写扩展名：`.jar` → JAR，`.war` → WAR，其他 → CLASS；没有 `isDirectory()` 分支（[`DCCommonState.java:231-237`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/state/DCCommonState.java#L231-L237)）。`--analyseas jar|class|war` 可强制覆盖（[`OptionsImpl.java:499-501`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/getopt/OptionsImpl.java#L499-L501)、[`CfrDriverImpl.java:69-73`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/CfrDriverImpl.java#L69-L73)）。
- CLASS 既可以是文件也可以是 FQ 类名：以 `.class` 结尾或路径存在时按文件加载，否则把点号换成路径再加 `.class`，从 classpath 解析（[`DCCommonState.java:209-220`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/state/DCCommonState.java#L209-L220)）。所以 CFR 支持 `java -jar cfr.jar java.lang.String`。
- 目录没有分支可走，会落进 CLASS 分支并抛 `CannotLoadClassException`；异常在 `doClass` 内被捕获，只打印 stderr（[`Driver.java:52-111`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Driver.java#L52-L111)）。实测 `cfr classes --outputdir o`：无任何输出文件，stderr `Can't load the class specified`，退出 0。
- 多位置参数时，默认把 inner class 文件视为“会随宿主一起处理”而跳过：`skipInnerClass = files.size() > 1 && skipbatchinnerclasses`，选项默认 true（[`CfrDriverImpl.java:53-55`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/CfrDriverImpl.java#L53-L55)、[`OptionsImpl.java:331-333`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/getopt/OptionsImpl.java#L331-L333)）。实测 `cfr A.class 'A$In.class' -o o` 只产出 `A.java`。
- WAR 只是把 class entry 的 `WEB-INF/classes/` 前缀剥掉，之后与 jar 相同（[`MiscConstants.java:32`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/MiscConstants.java#L32)、[`ClassFileSourceImpl.java:405-421`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/state/ClassFileSourceImpl.java#L405-L421)）。
- `--jarfilter` 用正则过滤 jar 内要分析的类（[`OptionsImpl.java:502-504`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/getopt/OptionsImpl.java#L502-L504)）。

### 1.2 Vineflower：class/目录/jar/zip 都行，但 source 与 destination 靠位置区分

- 命令行形态是 `java -jar vineflower.jar --<option>=<value>... <source>... <destination>`；`-cfg <file>` 先把文件里的每一行追加为参数（[`ConsoleDecompiler.java:34-65`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/ConsoleDecompiler.java#L34-L65)）。
- 解析循环里维护 `lastPath`：每遇到一个非选项参数，就把上一个 `lastPath` 收进 `sources`，自己成为新的 `lastPath`。循环结束时：如果还没有 source，唯一的 `lastPath` 是 source、输出到控制台；否则 `lastPath` 是 destination（[`ConsoleDecompiler.java:137-178`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/ConsoleDecompiler.java#L137-L178)）。结果是 **两个位置参数永远是“一个 source + 一个 destination”**，不可能把两个目录都当 source 且打印到控制台。
- source 分类在 `StructContext.addSpace(File)`：`isDirectory()` → `DirectoryContextSource`；否则 `isJarFile()` → `JarContextSource`；否则 `SingleFileContextSource`（[`StructContext.java:214-235`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/struct/StructContext.java#L214-L235)）。
- `isJarFile` 先看扩展名 `.jar`/`.zip`，`.class` 直接排除；其余文件读文件尾，向前找 ZIP EOCD 签名 `0x06054b50`，所以**改名的 jar 也能识别**（[`StructContext.java:186-212`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/struct/StructContext.java#L186-L212)）。
- 目录输入不只收 `.class`：目录里的 `.jar`/`.zip` 会被当作 child context 递归加入，非 class 文件作为资源保留（[`DirectoryContextSource.java:60-77`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/struct/DirectoryContextSource.java#L60-L77)）。因此“目录 + 目录内的同名 jar”会同时进入输入集。
- 路径不存在时 `addPath` 只打印 `warn: missing '...', ignored` 并跳过（[`ConsoleDecompiler.java:202-207`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/ConsoleDecompiler.java#L202-L207)）。所有 source 都不存在时打印 `error: no sources given` 后正常返回，退出 0。
- 范围控制：`-only=<prefix>` 可重复、可逗号分隔，按类名前缀过滤；`--included-classes`/`--excluded-classes` 是正则（[`ConsoleDecompiler.java:128-137`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/ConsoleDecompiler.java#L128-L137)、帮助输出）。

### 1.3 Procyon：class 文件、jar、FQ 类名；没有目录

- 位置参数定义就是 `<type names or class/jar files>`（[`CommandLineOptions.java:25-29`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/CommandLineOptions.java#L25-L29)）。`-jar/--jar-file` 仍存在但已标 `[DEPRECATED]`，且会禁用 `-ent`/`-s`（[`CommandLineOptions.java:107-115`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/CommandLineOptions.java#L107-L115)）。
- 派发规则只有两条：字符串以 `.jar` 结尾 → `decompileJar`；否则 `decompileType`（[`DecompilerDriver.java:139-155`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L139-L155)）。
- `decompileType` 通过 `MetadataSystem.lookupType` → `InputTypeLoader` 解析。loader 先试 `.class` 结尾的路径（相对或绝对）；绝对路径如果这时没加载成功就直接失败；否则把点号换成 `/` 当类名，最后逐级把 `/` 换成 `$` 找嵌套类（[`InputTypeLoader.java:60-99`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/assembler/InputTypeLoader.java#L60-L99)）。所以 FQ 类名、相对/绝对 `.class` 路径都可以。
- **目录不是合法输入**：它既不以 `.jar` 结尾，也不是可解析的类型/文件路径；`type == null` 时打印 `!!! ERROR: Failed to load class <path>` 并 `return`（[`DecompilerDriver.java:296-300`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L296-L300)）。实测目录输入：stderr 报错、无输出、退出 0。
- jar 模式逐 entry 处理；`includeNested=false` 会跳过 nested/anonymous/synthetic entry，避免把内部类当 root（[`DecompilerDriver.java:240-264`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L240-L264)、[`DecompilerDriver.java:304-306`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L304-L306)）。位置参数模式 `includeNested=true`，所以把 `A.class` 和 `A$In.class` 都传进去会同时写出宿主和嵌套两个文件（实测）。

### 1.4 输入能力对照

| 能力 | CFR 0.152 | Vineflower 1.12.0 | Procyon 0.6.0 |
| --- | --- | --- | --- |
| 单个 `.class` | 支持（路径或 FQ 类名） | 支持 | 支持（路径或 FQ 类名） |
| 目录 | **不支持**（落进 CLASS 后加载失败） | 支持（含目录内 jar/zip） | **不支持**（当类型名加载失败） |
| `.jar` | 支持（按扩展名） | 支持（扩展名或 EOCD 嗅探） | 支持（按扩展名） |
| `.war` | 支持（剥 `WEB-INF/classes/`） | 不特殊处理 | 不特殊处理 |
| `.zip` | 按扩展名不算 jar | 支持 | 不支持 |
| 多输入 | 多个位置参数，逐个处理、排序 | `source... destination`，最后一个位置参数是输出 | 多个位置参数，逐个处理 |
| 显式覆盖类型 | `--analyseas` | 无（仅靠分类） | 无 |
| 单类输入输出 | `-o` 目录或 stdout | 省略 destination → stdout | 省略 `-o` → stdout |

### 1.5 选项解析的容错差异（与输入识别相邻）

这三个实现的“未知参数”处理会直接影响输入识别，必须知道：

- **CFR**：只有 `--long` 被当选项；未知 `--x` 抛异常 → 帮助 + 退出 1。单个 `-x` 不是选项，会变成位置参数。实测 `cfr -cp foo.jar A.class` 把 `-cp` 当类名，报 `-cp.class` 不存在，然后继续处理后面的参数，退出 0。CFR 的选项解析要求值：不带 `=` 的布尔选项如果后面紧跟另一个 `--` 选项或已到末尾，解析器直接跳过它（默认值生效），所以 `--dumpclasspath` 单独写不生效，需要 `--dumpclasspath true`；如果后面紧跟位置参数，它会把该路径当值并报错（[`GetOptParser.java:145-190`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/getopt/GetOptParser.java#L145-L190)）。
- **Vineflower**：`--x[=v]` 的未知 key 会被直接塞进 options map，没有白名单校验，实际被忽略；未知短选项 `-x` 会当路径。实测 `-cp` → `warn: missing '-cp', ignored`，退出 0（[`OptionParser.java:21-51`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/OptionParser.java#L21-L51)）。
- **Procyon**：JCommander 设了 `setAllowAbbreviatedOptions(false)`，但实测未知 `--nope` 仍被当作位置输入，报 `!!! ERROR: Failed to load class --nope.`，退出 0（[`DecompilerDriver.java:49-59`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L49-L59)）。
- kurisu v0.1 已选择“未知选项 → 用法错误、退出 2”（`src/main.rs` 的 `unknown option` 分支），这是正确的方向；v0.2 不要为了兼容参考实现而放宽。

---

## 2. `-cp` 的语法与优先级

### 2.1 CFR：单串 `--extraclasspath`，追加到 JVM classpath，显式输入覆盖

- 选项名是 `--extraclasspath`，类型是单个 `String`，没有短选项、没有“可重复”语义（[`OptionsImpl.java:544-546`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/getopt/OptionsImpl.java#L544-L546)）。
- 取值时把 `System.getProperty("java.class.path")`、`sun.boot.class.path` 和 `--extraclasspath` 用 `File.pathSeparatorChar` 拼起来再 split（[`ClassFileSourceImpl.java:307-334`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/state/ClassFileSourceImpl.java#L307-L334)）。所以一个 `--extraclasspath a.jar:b.jar` 就能带多个条目。
- classpath 里的元素只分“文件”和“目录”：文件（包括裸 `.class`）一律当 zip/jar 打开，打不开就忽略；目录则把**目录下的每个文件当 jar** 打开（[`ClassFileSourceImpl.java:339-355`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/state/ClassFileSourceImpl.java#L339-L355)、[`ClassFileSourceImpl.java:379-395`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/state/ClassFileSourceImpl.java#L379-L395)）。结果是 **classpath 目录里的 `.class` 不会被索引，只有目录里的 jar 会**。实测 `--dumpclasspath true --extraclasspath clean`，`clean` 只打印 `(Directory)`，其下 `.class` 一个都没进索引。
- 解析顺序：先把 JVM classpath 收进 `classToPathMap`，再 `addJarContent(显式输入)` 把自己的 entry `put` 进去（[`ClassFileSourceImpl.java:247-285`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/state/ClassFileSourceImpl.java#L247-L285)）。因此**显式输入的同名类覆盖 classpath**。
- classpath 内部，后处理的条目会覆盖先处理的（`classToPathMap.put` 无条件写，[`ClassFileSourceImpl.java:379-395`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/state/ClassFileSourceImpl.java#L379-L395)）。加上 `--extraclasspath` 拼在 JVM classpath 之后，实际优先级是：**显式输入 > `--extraclasspath`（组内靠后优先）> JVM classpath（组内靠后优先）**。这与 JVM 的“先出现优先”相反。
- jar 的 manifest `Class-Path` 也会被读取，相对 jar 所在目录展开并追加（[`ClassFileSourceImpl.java:254-260`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/state/ClassFileSourceImpl.java#L254-L260)、[`ClassFileSourceImpl.java:358-377`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/state/ClassFileSourceImpl.java#L358-L377)）。
- 重复 `--extraclasspath`：CFR 的选项解析用 `Map.put`，**最后一个值生效**（[`GetOptParser.java:154-184`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/getopt/GetOptParser.java#L154-L184)）。也就是说“可重复”必须写成同一个路径分隔符串。

### 2.2 Vineflower：可重复、可逗号分隔的 `-e/--add-external`

- `-e=<path>` 与 `--add-external=<path>` 在解析循环里可以出现多次，每个值再按逗号 split 后加入 `libraries`（[`ConsoleDecompiler.java:128-135`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/ConsoleDecompiler.java#L128-L135)）。`libraries` 最终走 `addLibrary(File)` → `StructContext.addSpace(file, false)`，因此目录、jar、单 class 都能作为外部库（[`StructContext.java:214-235`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/struct/StructContext.java#L214-L235)）。
- 优先级：`StructContext.initUnit` 用 `unitsByClassName.putIfAbsent` 登记；同名类已存在时，只有“新 unit 是 own source 且旧 unit 是 library”才替换（[`StructContext.java:254-274`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/struct/StructContext.java#L254-L274)）。因此 **source > library；library 之间先到先得；多个 source 之间先到先得**。
- `--include-classpath` 会把 `java.class.path`/`sun.boot.class.path` 里的 `.class` 和 `.jar` 文件作为 library 加入，但**不含目录**（[`ClasspathScanner.java:18-35`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/util/ClasspathScanner.java#L18-L35)）。
- `--include-runtime` 默认 `"1"`（当前 JRE），把运行时作为 library 加入；这是 CLI 的默认行为，不是 `-e` 的一部分（[`ConsoleDecompiler.java:32-34`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/ConsoleDecompiler.java#L32-L34)、[`Fernflower.java:99-110`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/Fernflower.java#L99-L110)、[`JrtFinder.java:32-45`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/util/JrtFinder.java#L32-L45)）。
- 没有 `-cp`。实测 `-cp` 被当路径：`warn: missing '-cp', ignored`，退出 0。

### 2.3 Procyon：没有 classpath 选项，`-cp` 是常量池

- `-cp` 的唯一含义是 `--constant-pool`：**在 raw bytecode 模式下显示常量池**（[`CommandLineOptions.java:78-80`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/CommandLineOptions.java#L78-L80)）。它不接收路径，也没有 classpath 语义。
- Procyon 的依赖解析靠 `InputTypeLoader`（默认 `ClasspathTypeLoader`），即 JVM 的 `-cp`/`CLASSPATH`；jar 输入会额外挂 `JarTypeLoader`（[`DecompilerDriver.java:233-235`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L233-L235)）。官方 wiki 的说明是：想让它从 `CLASSPATH` 环境变量加载时，“直接运行 main class，不要用 `-jar`”（[Procyon wiki: Java Decompiler](https://github.com/mstrobel/procyon/wiki/Java-Decompiler)）。
- 没有“额外库”选项，也没有重复 classpath 的概念。

### 2.4 `-cp` 对照

| 维度 | CFR | Vineflower | Procyon |
| --- | --- | --- | --- |
| 选项名 | `--extraclasspath` | `-e` / `--add-external` | 无 |
| 可重复 | 否（最后一次生效） | 是（且可逗号分隔） | — |
| 接受目录 | 仅把目录内 jar 当库，忽略 `.class` | 是（目录、jar、class） | — |
| 与 JVM classpath 关系 | 追加在 `java.class.path` + boot classpath 后 | `--include-classpath` 默认关，开启后只加 `.class`/`.jar` | 默认就是 JVM classpath |
| 优先级 | 显式输入 > 后出现的 cp 条目 > 先出现的 | source > library；library 先到先得 | 由 JVM loader 决定 |
| manifest `Class-Path` | 支持（相对 jar 展开） | 未处理 | 未处理 |

---

## 3. 输出布局

### 3.1 CFR：`<out>/<pkg>/<Root>.java`，嵌套折叠，multi-release 保留前缀

- 文件名 = 输出目录 + 包名（`.` → 文件分隔符）+ 顶层类名 + `.java`（[`FileDumper.java:27-41`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/output/FileDumper.java#L27-L41)）。默认包直接落在输出根目录。
- jar 模式跳过所有 `isInnerClass()` 的 entry，不把它们当顶层输出；随后 `loadInnerClasses` 把嵌套类加载进来，由宿主的 `dump` 一起写出（[`Driver.java:231-254`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Driver.java#L231-L254)、[`Driver.java:74-77`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Driver.java#L74-L77)）。实测 jar 里 `p/A.class`、`p/A$In.class`、`p/A$In2.class`、`p/A$1.class` 只产出 `p/A.java`，内部类都在其中。
- 对“只有嵌套类、没有宿主”的 jar，`addMissingOuters` 会沿 `InnerClassInfo` 把缺失的宿主类型加入待处理列表（[`Driver.java:156-184`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Driver.java#L156-L184)），但它只是“尝试加载”，不会凭空生成宿主源码。
- multi-release jar：`META-INF/versions/<N>/x.class` 被识别出版本 N，输出时加前缀 `META-INF/versions/<N>/`，与 base 版本并存（[`MiscConstants.java:31`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/MiscConstants.java#L31)、[`Driver.java:188-210`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Driver.java#L188-L210)）。实测产出 `o8/p/A.java` 与 `o8/META-INF/versions/9/p/A.java`。
- 文件名超过 249 字符时截断为前 150 字符 + `_cfr_<n>`，并在 summary 里记一条（[`FileDumper.java:24-39`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/output/FileDumper.java#L24-L39)）。
- 覆盖策略有两套：`--outputdir` 默认允许覆盖（clobber 默认 true），`--outputpath` 默认不允许（clobber 默认 false）；两者同时给时 `--outputdir` 优先（[`OptionsImpl.java:451-465`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/getopt/OptionsImpl.java#L451-L465)、[`InternalDumperFactoryImpl.java:59-66`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/output/InternalDumperFactoryImpl.java#L59-L66)）。不允许覆盖时 `FileDumper` 构造抛 `CannotCreate`（[`FileDumper.java:51-65`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/output/FileDumper.java#L51-L65)）。
- 无 `--outputdir/--outputpath` 时输出到 stdout。
- 编码默认平台编码，可用 `--outputencoding` 指定（[`FileDumper.java:51-60`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/output/FileDumper.java#L51-L60)）。

### 3.2 Vineflower：entry 相对路径；单 class 输入丢包路径

- 目录/jar 输出用 `DirectoryResultSaver`，把 entry name 直接 resolve 到输出根（[`DirectoryResultSaver.java:23-33`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/DirectoryResultSaver.java#L23-L33)）。entry name 来自 source 的相对路径，`.class` 换成 `.java`（[`Fernflower.java:168-186`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/Fernflower.java#L168-L186)）。实测 jar → `p/A.java`、`p/B.java`、`q/C.java`。
- 只有 ROOT 节点会被写成文件；非 ROOT（嵌套/匿名/局部）返回 null，由宿主的 `writeClass` 递归写出（[`Fernflower.java:171-176`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/Fernflower.java#L171-L176)、[`ClassesProcessor.java:489-492`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassesProcessor.java#L489-L492)）。实测内部类都在 `p/A.java` 里。
- **单个 class 文件输入会把目录部分丢掉**：`SingleFileContextSource.acceptClass` 取 `fileName` 最后一个 `/` 之后的部分，再写到输出根（[`SingleFileContextSource.java:91-99`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/struct/SingleFileContextSource.java#L91-L99)）。实测 `p/A.class` → `<out>/A.java`，不是 `<out>/p/A.java`。这是与 CFR/Procyon 最明显的布局差异。
- 默认会把非 class 资源（如 `META-INF/MANIFEST.MF`）复制到输出；`--skip-extra-files` 关闭（[`ContextUnit.java:62-73`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/struct/ContextUnit.java#L62-L73)、[`DirectoryResultSaver.java:61-67`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/DirectoryResultSaver.java#L61-L67)）。实测 jar → 输出里多一个 `META-INF/MANIFEST.MF`。
- destination 是 `.jar`/`.zip`（判定是 **name 包含** `.jar`/`.zip`，不是后缀）时写回压缩包；否则写目录；也可用 `--file`/`--folder`/`--legacy-saving` 强制（[`ConsoleDecompiler.java:158-178`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/ConsoleDecompiler.java#L158-L178)）。
- multi-release：扫描时只保留 `Entry.BASE_VERSION`，版本化 entry 被直接丢掉（[`ContextUnit.java:56-60`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/struct/ContextUnit.java#L56-L60)）。实测 `mr.jar` 只产出 base 的 `p/A.java`，没有 `META-INF/versions/9`。
- 覆盖：`Files.newBufferedWriter` 直接截断，静默覆盖（[`DirectoryResultSaver.java:23-32`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/DirectoryResultSaver.java#L23-L32)）。输出固定 UTF-8（[`ConsoleDecompiler.java:305`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/ConsoleDecompiler.java#L305)）。

### 3.3 Procyon：包路径 + `type.getName()`，jar 模式跳过嵌套 root

- `createWriter` 的输出路径 = `outputDirectory` + 包名（`.` → 分隔符）+ `type.getName()` + 语言扩展名（默认 `.java`）（[`DecompilerDriver.java:366-392`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L366-L392)）。实测 jar → `p/A.java`、`p/B.java`、`q/C.java`。
- jar 模式 `includeNested=false`，`resolvedType.isNested()/isAnonymous()/isSynthetic()` 的 entry 直接跳过，不写单独文件（[`DecompilerDriver.java:304-306`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L304-L306)）。嵌套类仍会被 `AstBuilder` 写进宿主，除非 `-ent`（[`AstBuilder.java:938-950`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.CompilerTools/src/main/java/com/strobel/decompiler/languages/java/ast/AstBuilder.java#L938-L950)）。
- 位置参数模式 `includeNested=true`：`A.class` 与 `A$In.class` 同时传入会产出 `p/A.java` 和 `p/A$In.java`，同一个嵌套类出现两次（实测）。
- 不复制任何非 class 资源。
- multi-release 没有特殊路径：`META-INF/versions/9/p/A` 会被解析成同一个类型，写到同一个 `p/A.java`，随后 base 版本按 entry 顺序覆盖它（实测该 jar 里 base 最后处理、胜出；结果依赖 entry 顺序，不是稳定保证）。
- 覆盖：`createNewFile` 只在不存在时创建，随后 `FileOutputStream` 截断，静默覆盖（[`DecompilerDriver.java:404-413`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L404-L413)、[`DecompilerDriver.java:417-425`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L417-L425)）。默认编码是平台字符集，`--unicode` 才用 UTF-8（[`DecompilerDriver.java:367-374`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L367-L374)）。

### 3.4 嵌套类与“宿主壳”

先区分两件事：

1. **输入里同时有宿主时**：三家都把嵌套类写进宿主文件，不为 `Outer$Inner` 单独建文件。这是共同布局，也是 kurisu 应该保持的。
2. **输入里只有嵌套类时（`A$In.class` 单文件）**：三家都**不合成宿主壳**，各自输出不可用的 Java：

| 输入 `p/A$In.class` | 产出文件 | 顶层声明 | 可用性 |
| --- | --- | --- | --- |
| CFR 0.152 | `p/A$In.java` | `public static class A.In` | 非法（`A.In` 不是合法标识符） |
| Vineflower 1.12.0 | `A$In.java` | `public class A$In` | 合法类名，但语义/引用都变了 |
| Procyon 0.6.0 | `p/A$In.java` | `public static class In` | 非法（顶层不能带 `static`） |

这不是三家“实现得好/坏”的差异，而是它们都把“嵌套类作为 root”当成异常路径，没有定义宿主壳。CFR 的 `addMissingOuters` 只在 jar 里尝试把缺失宿主加入待处理列表，找不到就跳过（[`Driver.java:156-184`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Driver.java#L156-L184)）；Vineflower/Procyon 连这个尝试都没有。

对 kurisu 的直接含义：map #41 要求“单类输入保持 v0.1 行为不变”，所以 **v0.2 不应把单嵌套类输入的旧行为改掉**；但目录/jar 单元里必须把嵌套折叠进宿主，并明确“只有嵌套、没有宿主”时的诊断（报错、跳过、或 `--host-shell` 合成空宿主）。不要复制三家的 `$`/`.` 顶层输出。

### 3.5 布局对照（实测）

| 场景 | CFR | Vineflower | Procyon |
| --- | --- | --- | --- |
| `fx.jar` → 目录 | `p/A.java`、`p/B.java`、`q/C.java`、`summary.txt` | 同上 + `META-INF/MANIFEST.MF` | `p/A.java`、`p/B.java`、`q/C.java` |
| `p/A.class` → 目录 | `p/A.java` | **`A.java`**（丢包） | `p/A.java` |
| `p/A$In.class` → 目录 | `p/A$In.java`（`class A.In`） | `A$In.java`（`class A$In`） | `p/A$In.java`（`static class In`） |
| 目录 → 目录 | 失败（无文件） | `p/A.java` 等 | 失败（无文件） |
| multi-release jar | base + `META-INF/versions/9/...` | 只有 base | 只有 base（版本化被覆盖） |
| 非 class 资源 | 不复制 | 默认复制 | 不复制 |

---

## 4. 多类输入的错误隔离与退出码

### 4.1 CFR：逐文件隔离，jar 内逐类继续，但运行期退出码永远是 0

- 多个位置参数时，每个路径都新建 `DCCommonState`/`DumperFactory`，`doClass` 自己 `catch (Exception)` → `ExceptionDumper.noteException` 写 stderr，然后返回；下一个路径继续（[`CfrDriverImpl.java:60-83`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/CfrDriverImpl.java#L60-L83)、[`Driver.java:52-111`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Driver.java#L52-L111)）。实测目录输入、缺失 jar、单类 `--outputpath` 冲突都只影响当次，退出 0。
- jar 的 `doJar` 用一个大 `try` 包住整个 jar：任何逃出的异常都记 stderr + summary，然后整个 jar 结束，后面的 jar/文件继续（[`Driver.java:114-159`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Driver.java#L114-L159)）。
- jar 内部逐类循环：`Dumper.CannotCreate` 被重新抛出，直接中止该 jar 剩余类；其他 `RuntimeException` 打印到当前 dumper 后继续（[`Driver.java:260-275`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Driver.java#L260-L275)）。注意在 `getNewTopLevelDumper` 之前失败时，`d` 还是 `ToStringDumper` 哨兵，错误信息**不会落到文件**；实测 jar 里放入损坏的 `p/Bad.class`，输出只有 A/B/C，`summary.txt` 也没有 Bad 的记录。
- `CannotCreate` 的后果实测：`--outputpath` 指向已存在 `p/A.java` 时，`p/B.java`、`q/C.java` 不再产出，summary 里多一行 `Exception analysing jar ...`。
- 退出码：`Main` 只在参数解析失败时 `System.exit(1)`；反编译/加载失败全部吞掉，退出 0（[`Main.java:37-45`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Main.java#L37-L45)）。
- 单类模式的 `SummaryDumper` 是 `NopSummaryDumper`，只有 jar 模式才用 `FileSummaryDumper`（[`Driver.java:61`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Driver.java#L61)、[`InternalDumperFactoryImpl.java:142-151`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/output/InternalDumperFactoryImpl.java#L142-L151)）。

### 4.2 Vineflower：扫描期整批失败，反编译期写占位后继续

- 扫描阶段 `StructContext.initUnit` 对每个 own class 立即 `getClass(clazz)` 预加载（[`StructContext.java:254-270`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/struct/StructContext.java#L254-L270)）。坏 class 在这里抛未捕获的 `RuntimeException`，`main` 没有兜底，JVM 退出 1，**整批无输出**。实测把一个损坏的 `p/Bad.class` 放进目录或 jar，Vineflower 直接栈回溯、退出 1，连 A/B/C 都没写。
- 反编译阶段：每个 root class 在 `ContextUnit.save` 的线程池任务里 `processClass`；`catch (Throwable)` 记 `Class ... couldn't be fully decompiled.` 并设置 `pendingError`（[`ContextUnit.java:191-206`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/struct/ContextUnit.java#L191-L206)）。emit 阶段若 `pendingError != null`，把 `// $VF: Couldn't be decompiled` + 异常行写进该类的 `.java`，继续处理其他类（[`ContextUnit.java:212-216`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/struct/ContextUnit.java#L212-L216)、[`ClassWriter.java:162-175`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/ClassWriter.java#L162-L175)）。所以失败类的文件存在，但不是合法 Java。
- 保存阶段的 IO 异常多数只 `writeMessage` 记日志，不改变退出码（[`DirectoryResultSaver.java:23-33`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/DirectoryResultSaver.java#L23-L33)）。
- 退出码：整批成功（含个别类写占位）→ 0；扫描期坏 class → 1；缺 source → 0。没有“部分失败”的专门退出码。
- 默认 `--thread-count 16`，多类并行。单个类的 INFO 日志顺序不保证；文件内容按类独立，不受顺序影响。
- 没有失败类汇总；日志默认 INFO 到 stdout，`-s/--silent` 把日志级别降到 error（[`ConsoleDecompiler.java:128-130`](https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/src/org/jetbrains/java/decompiler/main/decompiler/ConsoleDecompiler.java#L128-L130)）。

### 4.3 Procyon：逐输入/逐 entry 打印栈后继续，退出码只在顶层 IO 失败时非 0

- 位置参数循环对每个输入 `catch (Throwable)` → `t.printStackTrace()` → 继续下一个（[`DecompilerDriver.java:139-155`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L139-L155)）。
- jar 模式逐 entry `catch (Throwable)` → `printStackTrace()` → 继续；每 100 个类重建一次 `MetadataSystem`（[`DecompilerDriver.java:240-264`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L240-L264)）。实测 jar 里一个损坏 class：其他 A/B/C 正常写出，坏类栈到 stderr，退出 0。
- 类型解析失败（`type == null` 或 `resolve()` 失败）不是异常，而是打印 `!!! ERROR: Failed to load class <name>` 后 `return`（[`DecompilerDriver.java:296-300`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L296-L300)）。这也解释了目录输入为什么退出 0。
- 顶层 `-jar` 失败会 `System.exit(-1)`（[`DecompilerDriver.java:127-136`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L127-L136)）；但位置参数里的 `foo.jar` 走的是 per-input catch，缺失 jar 只打印栈，退出 0（实测）。
- 参数解析失败 `System.exit(-1)`（[`DecompilerDriver.java:50-59`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L50-L59)）。
- 没有失败汇总；写文件时每类打印一行 `Decompiling <name>...`（[`DecompilerDriver.java:329-331`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L329-L331)）。
- 失败可能留下部分文件：`createWriter` 在反编译前创建/截断文件，异常发生在写的过程中时文件已存在（[`DecompilerDriver.java:404-413`](https://github.com/mstrobel/procyon/blob/05ff703eafbbbc6afa0484946f5a3f2c83d773bb/Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java#L404-L413)）。

### 4.4 退出码与隔离粒度对照（含实测）

| 场景 | CFR | Vineflower | Procyon |
| --- | --- | --- | --- |
| 全部成功 | 0 | 0 | 0 |
| 目录输入 | 0（stderr，无输出） | 0 | 0（stderr，无输出） |
| 单类成功 | 0 | 0 | 0 |
| 多输入中 1 个缺失/坏文件 | 0 | 0（缺失）/ 1（坏 class） | 0 |
| jar 内 1 个坏 class | 0（该类静默缺失） | 1（扫描期整批中止） | 0（其他类正常写出） |
| 输出文件冲突 | 0（该 jar 中止） | 0（覆盖） | 0（覆盖） |
| 无参数 | 1 | 0 | 0 |
| 未知选项 | 1（`--x`）；单横线变输入（0） | 0（长选项静默忽略；短选项变路径） | 0（变输入） |

**结论**：三家的退出码都不能直接拿来做 CI 判据。kurisu 的多类语义应显式区分“批次完成但有类失败”，而不是复制 0/1 的二值。

### 4.5 确定性

- CFR：位置参数先 `Collections.sort`，每个路径独立状态，输出顺序稳定（[`CfrDriverImpl.java:57-58`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/CfrDriverImpl.java#L57-L58)）。jar 内按 `TreeMap<Integer version>` 的顺序处理，但版本内 entry 顺序取决于 zip（[`Driver.java:130-139`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/Driver.java#L130-L139)）。
- Vineflower：`--thread-count` 默认 16，类之间并行；输出文件独立，但日志顺序不保证。`ClassProcessor` 的 root 映射用 `LinkedHashMap`，单线程内的类顺序仍来自 entry 顺序。
- Procyon：严格顺序循环，jar entry 顺序即处理顺序；multi-release 的“后者覆盖前者”因此依赖 entry 顺序。
- 对 kurisu：如果要按 map 的“多类输入确定性”要求，应该**先排序输入单元和类名**（目录遍历排序、jar entry 排序），再并行/串行；诊断聚合也按同一顺序输出。不能依赖文件系统/zip 的天然顺序。

---

## 5. 清单/统计（`--stats`、`summary`）

| 能力 | CFR | Vineflower | Procyon |
| --- | --- | --- | --- |
| `--stats` | 无 | 无 | 无 |
| 汇总文件 | `summary.txt`（仅 jar/war + 输出目录） | 无 | 无 |
| 汇总内容 | 标题、CFR 版本、jar 级异常、按类/方法记录的错误 | 日志 | 逐类 `Decompiling ...` |
| 计数（成功/失败/跳过） | 无 | 无 | 无 |
| 进度 | stderr `Processing ...`，`--silent` 关闭 | INFO 日志，`-s` 降级 | stdout `Decompiling ...` |
| 失败类清单 | 只有写进 summary 的方法级错误，不是完整类清单 | 错误占位文件本身 | 只有 stderr 栈 |

CFR 的 `summary.txt` 在输出目录根部创建（[`FileSummaryDumper.java:20-27`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/output/FileSummaryDumper.java#L20-L27)）。本次实测两个样本：

```text
Summary for fx.jar
Decompiled with CFR 0.152
```

```text
Summary for fx.jar
Decompiled with CFR 0.152
Exception analysing jar Cannot create dumper ... File already exists, and option 'clobber' not set
```

方法级错误通过 `Dumper.addSummaryError` 进入 summary（[`Method.java:559-568`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/entities/Method.java#L559-L568)、[`FileSummaryDumper.java:46-60`](https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/src/org/benf/cfr/reader/util/output/FileSummaryDumper.java#L46-L60)），但单类模式是 `NopSummaryDumper`，不会写文件。

另外 CFR 有 `--dumpclasspath true`，会把解析用的 classpath 和每个 jar 的 entry 打到 stdout，属于诊断而非清单；Vineflower 的 `--list-plugins` 也只是插件列表。

**与 map 的关系**：map #41 的 Out of scope 明确排除了“`--stats` 等工程化”。因此这里不建议 v0.2 实现统计报表；但“哪些类失败、为什么失败”是错误语义的一部分，应进最小诊断汇总（见 §6.4）。

---

## 6. 对 kurisu 的落点建议

### 6.1 输入识别：按内容嗅探，扩展名只做提示

参考实现里最稳的是 Vineflower 的 EOCD 嗅探，最不稳的是 CFR 的纯扩展名。建议：

1. 入口 `<INPUT>` 先做文件系统判断：目录 → 目录单元；普通文件 → 读头部。
2. `CAFEBABE` → 单 class；`PK\x03\x04` 且尾部有 EOCD → jar/zip；两者都不匹配再退回扩展名，并给出明确诊断。不要复制 CFR 的“非 `.jar` 一律当 class”。
3. 显式 `--as class|dir|jar` 作为逃生口（对应 CFR `--analyseas`），但默认路径必须能自动识别。
4. 目录遍历排序（按规范化相对路径），jar entry 排序（按 entry name）；这直接满足 map 里“多类输入确定性”的未定项。
5. 未知选项保持 v0.1 的“用法错误、退出 2”；不要学 VF 静默忽略、Procyon 当输入。

### 6.2 `-cp`：可重复、目录真的索引 `.class`、优先级写死

建议规格直接定成：

```text
-cp <path>        可重复；每个 <path> 可以是目录或 jar
                  也接受路径分隔符分隔的多个条目（与 JVM 习惯一致）
```

优先级（从高到低）：

1. 输入单元自身的 class（目录/jar 里实际存在的类；多个输入单元之间按命令行顺序，先出现优先）；
2. `-cp` 中**先出现**的条目；
3. `-cp` 中后出现的条目；
4. 不自动发现 JDK / 不打包 `rt.jar`（map 已定）。

实现要点：

- 目录条目要递归索引 `.class`（CFR 只索引目录里的 jar，是明确要避开的坑）；jar 条目索引所有 `.class`，忽略 `META-INF/versions/*`（v0.2 锁 major 52，多版本不是目标）。
- 同一个类在多个条目出现时，按上面的“先出现优先”并记录一条 `DuplicateClass` 诊断；不要像 CFR 那样“后出现覆盖先出现”。
- 显式输入覆盖 classpath（三家都这样，符合直觉）。
- manifest `Class-Path` 可作为后续增强；v0.2 不做也行，但要在规格里写“未实现”。
- 文档里明确 `-cp` 与 Procyon 的 `--constant-pool` 冲突，避免用户跨工具误用。

### 6.3 输出布局：保持“一 root 一文件 + 嵌套折叠”，把宿主壳策略写进规格

- 目录/jar：`<out>/<package path>/<Root>.java`；默认包落根目录。与 v0.1 的 `--out` 行为一致（v0.1 已经是这个布局），不需要改。
- 嵌套/匿名/局部类：写进宿主文件，不为 `Outer$Inner` 单独建文件；这是三家共同做法，也是 javac 整体重编译的前提。
- 单 class 输入：保持 v0.1 行为（map 明确要求）。如果 v0.2 要给单嵌套类输入一个更好的结果，另开显式选项（如 `--host-shell`），默认不变；不要像三家那样静默产出非法 Java。
- 目录/jar 里“只有嵌套、没有宿主”：按类记 `MissingHost` 诊断并跳过，或按 `--host-shell` 合成空宿主；两者都行，但必须有确定语义，不能静默写 `A$In.java`。
- 覆盖策略：v0.1 是“创建目录、覆盖”。建议保持默认覆盖，另加 `--no-clobber`（或 `--fail-on-existing`）；不要复制 CFR 的“`--outputdir`/`--outputpath` 两套语义”，也不要在冲突时中止整个 jar。写文件用“临时文件 + rename”，避免 Procyon 式半截文件。
- 资源文件：默认不复制（CFR/Procyon 行为）；如果以后要复制，单独开关，别默认打开（VF 的 `META-INF/MANIFEST.MF` 会污染输出）。
- 编码：固定 UTF-8，不跟随平台（v0.1 已是 Rust 字符串，直接写 UTF-8）。
- multi-release：v0.2 锁 major 52，jar 里出现 `META-INF/versions/` 时记一条 `UnsupportedMultiRelease` 诊断并只处理 base；不要像 CFR 那样把版本目录也镜像到输出，也不要像 VF 那样静默丢。

### 6.4 错误语义：逐类隔离 + 分级退出码 + 稳定失败清单

参考实现的共同缺陷是“失败不进退出码”。建议 kurisu 定义为：

| 退出码 | 含义 |
| --- | --- |
| 0 | 所有输入类都产出源码（可以带方法级占位/诊断） |
| 2 | 用法错误（保持 v0.1） |
| 3 | 输入单元本身不可读/不是合法 class/jar（保持 v0.1 的单类语义；批次内单个类解析失败不算这一档） |
| 4 | 批次完成，但至少一个类有方法级失败/占位（沿用 v0.1 的 4） |
| 6 | 批次完成，但至少一个类完全没写出（新增；或复用 4，规格二选一） |

实现要点：

- 扫描/解析失败要**逐类记录**，不能像 VF 那样在预加载阶段整批中止；目录/jar 的 entry 解析失败只影响该类。
- 每个类独立处理；失败不阻塞后续类。CFR 的 `CannotCreate` 中止整个 jar 是不可取的。
- 诊断/失败清单按“输入单元排序 + 类名排序”输出到 stderr；可选 `--summary <file>` 写文本清单（不是 `--stats`，不违反 map 的排除项）。
- 单类输入保持 v0.1 的 0/3/4/5 码不变；批次模式才引入 6（或复用 4）。“单类不变”是 map 的硬约束。
- 不要在没有产物时返回 0；CI 需要能区分“全成功”和“部分失败”。

### 6.5 清单/统计：v0.2 不做 `--stats`，只做最小失败汇总

map 已把 `--stats` 排除。建议：

- 不实现 `--stats`/JSON 报表/耗时统计。
- 但要在 stderr（或 `--summary` 文件）给出：总类数、写出数、失败数、跳过数、每条失败的原因和类名。这是错误语义的一部分，量很小。
- 不模仿 CFR 的 `summary.txt` 放在输出根目录（会污染用户输出目录）；用 stderr 或显式 `--summary <file>`。
- 如果未来解禁 `--stats`，再按 CFR 的“summary 文件”做机器可读格式；现在不做。

### 6.6 明确不要照搬的点

- CFR：目录输入不支持、classpath 目录只索引 jar、`--outputdir`/`--outputpath` 双语义、失败退出 0、坏 entry 静默缺失。
- Vineflower：最后一个位置参数强制当 destination、单 class 丢包路径、扫描期坏 class 整批崩、默认复制资源、版本化 entry 静默丢。
- Procyon：`-cp` 语义冲突、目录不支持、`-jar` 与位置 jar 的退出码不一致、失败留半截文件、位置参数模式重复输出嵌套类。

---

## 7. 限制

- 只验证了**一个 fixture 形状**（两包、宿主 + 静态/非静态/匿名嵌套、一个损坏 class、一个 multi-release jar），没有覆盖混淆、超大 jar、符号链接、只读输出目录、Windows 保留文件名、超长路径。CFR 的文件名截断、符号链接、权限错误路径只读了源码，没有实测。
- 退出码在 Windows + MSYS bash 下观测；Procyon 的 `System.exit(-1)` 在该环境显示为 127，本文只记“非 0”，具体数值以平台为准。
- Vineflower 的 `vineflower.org/usage/` 在本机网络不可达（直连与代理均失败），其命令行语义以 1.12.0 源码、`--help` 输出和仓库 README 为准；站点文档可能补充了本文没覆盖的插件/配置细节。
- Procyon 的官方 wiki 部分内容停留在“所有输出到 stdout”的旧版本，本文以 0.6.0 源码为准（`-o` 已存在）。
- 没有测试各实现作为**库/API** 的行为（`CfrDriver` 的 `OutputSinkFactory`、Vineflower 的 `IResultSaver`、Procyon 的 `DecompilerSettings`），只覆盖 CLI。若 v0.2 只做 CLI，这足够；若以后要嵌库，需要另做。
- 三个 jar 是官方发行版，但 `corpus/t3/` 不进 git；校验和见 §8。源码行号固定在 tag commit，`main` 可能已漂移。

---

## 8. 来源

### 8.1 源码快照（浅克隆 tag；行号以此为准）

| 项目 | 版本/tag | commit | 关键文件 |
| --- | --- | --- | --- |
| [leibnitz27/cfr](https://github.com/leibnitz27/cfr) | `0.152` | `68477be3ff7171ee17ddd1a26064b9b253f1604f` | `src/org/benf/cfr/reader/Main.java`、`CfrDriverImpl.java`、`Driver.java`、`state/DCCommonState.java`、`state/ClassFileSourceImpl.java`、`util/getopt/OptionsImpl.java`、`util/getopt/GetOptParser.java`、`util/output/FileDumper.java`、`FileSummaryDumper.java`、`InternalDumperFactoryImpl.java`、`entities/Method.java`、`util/MiscConstants.java`、`README.md` |
| [Vineflower/vineflower](https://github.com/Vineflower/vineflower) | `1.12.0` | `b8273988af850e8cfb234ca08d129058502b032f` | `src/org/jetbrains/java/decompiler/main/decompiler/ConsoleDecompiler.java`、`OptionParser.java`、`DirectoryResultSaver.java`、`SingleFileSaver.java`、`main/Fernflower.java`、`main/ClassesProcessor.java`、`main/ClassWriter.java`、`struct/StructContext.java`、`ContextUnit.java`、`DirectoryContextSource.java`、`SingleFileContextSource.java`、`util/ClasspathScanner.java`、`util/JrtFinder.java`、`README.md` |
| [mstrobel/procyon](https://github.com/mstrobel/procyon) | `v0.6.0` | `05ff703eafbbbc6afa0484946f5a3f2c83d773bb` | `Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java`、`CommandLineOptions.java`、`Procyon.CompilerTools/src/main/java/com/strobel/assembler/InputTypeLoader.java`、`com/strobel/decompiler/languages/java/ast/AstBuilder.java`、`README.md` |

### 8.2 一手文档

- CFR README：<https://github.com/leibnitz27/cfr/blob/68477be3ff7171ee17ddd1a26064b9b253f1604f/README.md>（“class name(s) … either as a path to a class file, or as a fully qualified classname on your classpath”；“provide the jar path … `--outputdir`”）。
- Vineflower README：<https://github.com/Vineflower/vineflower/blob/b8273988af850e8cfb234ca08d129058502b032f/README.md>（source 可以是 jar/zip/folder/class；destination 可以是 folder/zip/jar 或省略）。
- Vineflower CLI 帮助：`java -jar vineflower-1.12.0.jar --help`（保存模式、`-e/--add-external`、`-only`、默认线程数等）。
- Procyon wiki “Java Decompiler”：<https://github.com/mstrobel/procyon/wiki/Java-Decompiler>（输入类型、classpath 限制、示例）。

### 8.3 本地实验材料

- `corpus/t3/cfr-0.152.jar`（<https://repo1.maven.org/maven2/org/benf/cfr/0.152/cfr-0.152.jar>）：SHA-256 `f686e8f3ded377d7bc87d216a90e9e9512df4156e75b06c655a16648ae8765b2`
- `corpus/t3/vineflower-1.12.0.jar`（<https://repo1.maven.org/maven2/org/vineflower/vineflower/1.12.0/vineflower-1.12.0.jar>）：SHA-256 `1dfcfe974395734fa467ce620661c7623d05ba83670de0529b1fbd63ff548b9d`
- `corpus/t3/procyon-decompiler-0.6.0.jar`（<https://github.com/mstrobel/procyon/releases/download/v0.6.0/procyon-decompiler-0.6.0.jar>）：SHA-256 `821da96012fc69244fa1ea298c90455ee4e021434bc796d3b9546ab24601b779`

实验命令（fixture 目录为临时目录，不提交）：

```text
javac -g -d classes $(find src -name '*.java')
jar cf fx.jar -C classes .

# 三种输入：jar、目录、单 class；再各加一次“单嵌套类”
java -jar cfr-0.152.jar fx.jar --outputdir out
java -jar cfr-0.152.jar classes --outputdir out
java -jar cfr-0.152.jar 'classes/p/A$In.class' --outputdir out
java -jar vineflower-1.12.0.jar fx.jar out
java -jar vineflower-1.12.0.jar classes out
java -jar vineflower-1.12.0.jar 'classes/p/A$In.class' out
java -jar procyon-decompiler-0.6.0.jar -o out fx.jar
java -jar procyon-decompiler-0.6.0.jar -o out classes
java -jar procyon-decompiler-0.6.0.jar -o out 'classes/p/A$In.class'

# 失败隔离：jar/目录里放一个损坏 class；输出冲突；multi-release
java -jar cfr-0.152.jar fx-bad.jar --outputdir out-bad
java -jar vineflower-1.12.0.jar fx-bad.jar out-bad
java -jar procyon-decompiler-0.6.0.jar -o out-bad fx-bad.jar
java -jar cfr-0.152.jar fx.jar --outputpath out-existing
java -jar cfr-0.152.jar mr.jar --outputdir out-mr
```

（Vineflower/Procyon 用 Temurin 25；CFR 用 Temurin 8，与 `corpus/MANIFEST.toml` 的 Java 8 语料一致。）
