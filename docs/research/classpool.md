# 跨 classfile 解析：ClassPool 与 classpath 的组织

> 票：[#42 参考实现如何组织 ClassPool 与跨 classfile 解析](https://github.com/sodekim/kurisu/issues/42)
> 状态：研究结论，作为 v0.2（目录/jar 输入、显式 `-cp`、局部/匿名类、`access$`/`$SwitchMap` 跨类解析）的输入；本文只回答 #42，不替 v0.2 的形状拍板。
> 来源快照：
>
> - CFR `c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a`（pom `0.153-SNAPSHOT`；实验用 0.152 发行 jar）
> - Vineflower `b8273988af850e8cfb234ca08d129058502b032f`（1.12.0）
> - Procyon `fa38a90eb74deaa4906a707fc851609064ad510a`（0.6.0）
> - JVMS：Java SE 8 版
>
> 引用约定：`文件:行` 指上面 commit 的仓库文件，路径相对各仓库根；`§8` 是本地实验（只用于验证机制，不作为权威）。完整链接见 §10。

---

## 0. 结论（先看这段）

三家都只有**一层**「类名 → 字节」的解析器，加一张**按类名**的缓存，没有 per-method 的类加载器层级。差异不在「要不要 ClassPool」，而在四件事：

1. **classpath 由谁拼**：CFR 拼进程 classpath + `--extraclasspath` + 输入 jar；Vineflower 把输入分成 `sources`/`libraries` 两类 context unit，再叠 jrt 运行时；Procyon 干脆没有 `-cp` 选项，靠 `InputTypeLoader` 的「输入文件同目录 + 进程 classpath」启发式（`-cp` 在 Procyon 里是 `--constant-pool`）。
2. **输入与 classpath 的优先级靠什么表达**：CFR 靠「后写覆盖 + explicit jar 强制」；Vineflower 靠「own 覆盖 library、其余先到先得」；Procyon 靠 loader 链顺序（`JarTypeLoader` 在链首）。
3. **缓存边界**：CFR 缓存整个 `ClassFile`，异常也缓存；Vineflower 对 library 类**只解析元数据、不解析方法体**，negative cache 用 sentinel；Procyon 用 `SoftReference<MethodBody>` + 每 100 个类重建 `MetadataSystem`。
4. **跨类查询不止「查元数据」**：`access$`（CFR）和 `$SwitchMap`（CFR、Vineflower、Procyon）都要**反编译兄弟类的方法体/`<clinit>`**；Vineflower 甚至要求该兄弟类是本次运行的 **source**（有 `ClassNode`），仅有 library 不够（§8 实验 2）。

**一句话给 kurisu**：把 `Ctx` 从「单 classfile 视图」升级为「由 `ClassPool` 支撑的视图」，`ClassPool` 由有序的 `ClassSource`（输入单元 → `-cp` 条目 → JDK）组成；外部类只保留**元数据**，需要 `access$`/`$SwitchMap` 时才按需取兄弟类字节码并在用完后丢弃；缺失类时按「成员查询返回 `None`、`@Override` 不打印、枚举 switch 不还原并拒绝该方法」降级，绝不输出 `1.$SwitchMap$...` 这类不可编译形态。

对照表（细节与出处见后文）：

| 维度 | CFR 0.152 | Vineflower 1.12 | Procyon 0.6 |
| --- | --- | --- | --- |
| classpath 拼装 | `java.class.path` + `sun.boot.class.path` + `--extraclasspath` + 输入 jar；JDK 9+ 走 jrt 反射兜底 | sources/libraries units + `-e=`/`--add-external=` + 默认 jrt；`--include-classpath` 可选整条 classpath | 无 `-cp`；`InputTypeLoader`（输入文件目录索引 → 进程 classpath） |
| 输入 jar vs classpath | 输入 jar 显式标记，同名时压过 classpath | 输入是 **source**（own），同名压过 library；同层先到先得 | 输入 jar 的 `JarTypeLoader` 在 loader 链首 |
| 同名类冲突 | 后写覆盖（classpath 内），输入 jar 再覆盖 | own > library；同层先到先得 | loader 链顺序；`JarTypeLoader` 有错位名映射 |
| 缓存 | `ClassFile` 按路径缓存；异常也缓存 | `ConcurrentHashMap` + sentinel 负缓存；library 无 code | `MetadataSystem` 类型缓存；失败集合；body `SoftReference` |
| 大 jar 内存 | 全缓存，`--lomem` 逐类释放 code | library 不读 code；own 的指令序列 pass 后释放 | 每 100 类重建元数据系统；body 可被 GC 后重读 |
| 缺类时 | 记录并缓存异常；`correctCanCastTo` 未知→`true` | `getClass`→`null`；`instanceOf` 未知只有 `Object` 成立 | `resolve()`→`null`；`isSubType` 未知→`false` |

---

## 1. 三家的形状

| 实现 | 解析器 | 查询接口 | 键 |
| --- | --- | --- | --- |
| CFR | `ClassFileSource`（可自定义）/ `ClassFileSourceImpl` + `ClassFileSourceChained` | `DCCommonState.getClassFile(path)` / `getClassFile(JavaTypeInstance)` | 类文件路径 `a/B.class` |
| Vineflower | `StructContext` + `ContextUnit`（每个输入/库一个 unit） | `StructContext.getClass(name)`、`hasClass(name)`、`instanceOf` | internal name `a/B` |
| Procyon | `ITypeLoader` 链 + `MetadataSystem` | `TypeReference.resolve()`、`MetadataSystem.lookupType(descriptor)` | internal name / descriptor |

共同点：

- **按名查询**，不是「按输入文件查询」；一个类名只会命中一个源（不做多版本合并，除 CFR 的 multi-release 特例）。
- 首次命中时才读字节、解析 classfile；解析结果按名缓存。
- 解析失败的类名会被缓存（三种写法见 §3.4），避免重复 IO 和重复告警。

CFR 的 `ClassFileSource` 是公开扩展点，接口文档明确它「must keep track of the relationship between classes and directories」，并有 `informAnalysisRelativePathDetail` 回调告诉实现者「这个类按包名应该在哪」(`src/org/benf/cfr/reader/api/ClassFileSource.java:13-43`)。这解释了 CFR 为什么能反编译「随手扔在一个目录里的 `Bob.class`」：它把「类名 → 期望路径」和「实际路径」之间的差记下来，后续查找兄弟类时按同一个偏移换算。

---

## 2. classpath 的来源与优先级

### 2.1 CFR

**拼装顺序**（`src/org/benf/cfr/reader/state/ClassFileSourceImpl.java:306-335`）：

1. `System.getProperty("java.class.path")`
2. 拼接 `sun.boot.class.path`（JDK 8 及以前；JDK 9+ 为 null）
3. 追加 `--extraclasspath`（`OptionsImpl.EXTRA_CLASS_PATH`，`src/org/benf/cfr/reader/util/getopt/OptionsImpl.java:547-549`）
4. 输入 jar 通过 `addJarContent` 再加入（`ClassFileSourceImpl.java:247-283`），并在 `explicitJars` 里登记

**顺序即优先级，但方向反直觉**：classpath 条目逐条扫，`classToPathMap.put(name, entry)` 是**后写覆盖**（`:390`），所以：

- `java.class.path` 里靠后的 jar 覆盖靠前的；
- `--extraclasspath` 在 `java.class.path` 之后追加，因此**覆盖进程 classpath**；
- 输入 jar 在最后 `addJarContent`，因此**覆盖所有 classpath**（源码注释也写了：`Make sure classpath is scraped first, so we'll overwrite it.`，`:248-249`）。

**只有 jar 被索引，classpath 目录里的 `.class` 不会被扫描**。`processToClassPath` 对目录的处理是「把目录里的每个文件当 jar 打开」（`:338-365` → `processClassPathFile` → `new ZipFile(file)`，`:396`）；目录里的 `.class` 打开失败即被忽略。这是一个真实缺口，§8 实验 4 复现：`--extraclasspath` 指向含 `demo/Use$1.class` 的目录无效，指向含同样条目的 jar 有效。

**单文件输入的双重兜底**（`:102-125`）：

- 解析 `a/B.class` 时先查 `classToPathMap`；
- 若命中的不是「显式输入 jar」（`forceJar == false`），先尝试**相对当前工作目录的真实文件** `new File(usePath)`；
- 再尝试 classpath jar 内的 entry；
- 都没有才走 JDK 内部兜底。

`usePath` 由 `ClassFileRelocator` 按输入类的实际位置换算（`DCCommonState.configureWith` → `informAnalysisRelativePathDetail`，`:469-471`；`src/org/benf/cfr/reader/state/ClassFileRelocator.java:97-133`）。所以「反编译 `dir/App.class`，兄弟 `dir/Lib.class` 在不在同一个目录」能工作，不依赖 `-cp`。

**JDK 类**（`:169-241`）：JDK 9+ 用反射取 `jrt:/<module>/<path>`，先用「包名 → 模块」的静态映射避免 `Class.forName`；映射未命中时退回 `Class.forName(...).getResource(...)`，源码自己注明这会触发静态初始化、且遇到过 JavaFX 初始化崩溃，所以只在前面的路径失败后才走。JDK 8 的 `rt.jar` 已在 `sun.boot.class.path` 里，直接按 jar 索引。

**multi-release jar**：`Driver.doJarVersionTypes` 为每个版本构造一个 `DCCommonState`，按 `META-INF/versions/N/...` 从高到低回退（`src/org/benf/cfr/reader/Driver.java:188-225`）；同名类跨版本出现时记 `versionCollisions`，输出里加注释。

### 2.2 Vineflower

Vineflower 1.12 把「类从哪来」抽象成 `IContextSource`，每个源包成 `ContextUnit`（`src/org/jetbrains/java/decompiler/struct/StructContext.java:241-252`）：

- **source（own=true）**：用户要反编译的输入，会被枚举、生成 `ClassNode`、写输出；
- **library（own=false）**：只提供元数据，不写输出。

**拼装顺序**（`src/org/jetbrains/java/decompiler/main/Fernflower.java:102-113`）：

1. `sources` 与 `libraries` 由调用方分别添加；CLI 里 `-e=`/`--add-external=` 进 libraries（`src/org/jetbrains/java/decompiler/main/decompiler/ConsoleDecompiler.java:131-135`），其余路径进 sources；
2. 默认（`include-runtime=1`）用 `JrtFinder.addRuntime` 把**当前 JVM 的 jrt 镜像**作为 library 加入（`IFernflowerPreferences.java:466-467`，`JrtFinder.java:30-35`）；给 `--include-runtime=<home>` 时可指定别的 JDK，JDK 8 布局按 `jre/lib/*.jar` 逐个加（`JrtFinder.java:36-66`）；
3. `--include-classpath`（`-iec`）打开时，把**反编译器进程自己的** `java.class.path` + `sun.boot.class.path` + 模块路径全加为 library（`ClasspathScanner.java:17-38`），默认关闭。

**输入路径的归类**（`StructContext.addSpace`，`:216-236`）：目录 → `DirectoryContextSource`；文件先嗅探 ZIP EOCD（不是只看 `.jar` 后缀，`:170-215`）→ `JarContextSource`；否则 → `SingleFileContextSource`。目录里的嵌套 jar 会成为子 context（`DirectoryContextSource.java:64-72`）。

**优先级不是「目录/ jar 类型」而是 own/library**：`initUnit` 用 `unitsByClassName.putIfAbsent` 登记，若已存在且「新 unit 不是 own，或旧的已经是 own」则保留旧的；否则用新的 own 替换 library（`StructContext.java:254-265`）。因此 source 永远压过 library，source 之间先到先得。

### 2.3 Procyon

Procyon 没有 classpath 选项（`-cp` 是 `--constant-pool` 的别名，`Procyon.Decompiler/src/main/java/com/strobel/decompiler/CommandLineOptions.java:74-78`）。默认 loader 是 `InputTypeLoader`（`DecompilerDriver.java:101`），它内部持有 `ClasspathTypeLoader` 作为兜底（`Procyon.CompilerTools/src/main/java/com/strobel/assembler/InputTypeLoader.java:34-45`）。

`InputTypeLoader.tryLoadType` 的查找顺序（`:55-135`）：

1. 形如 `a/B.class` 的直接文件路径；
2. `_knownFiles`（本次运行已经加载过的类名 → 文件）；
3. `_packageLocations`（按包名登记的目录，输入文件所在目录会被登记，并沿「目录名 == 包段名」向上扩展，`:266-310`）；
4. 默认 loader（`ClasspathTypeLoader`，用**反编译器进程的系统 classloader** 的 `getResource`，`ClasspathTypeLoader.java:29-60`；带自定义 classpath 的构造器在 0.6.0 被注释掉，注释写着 "Custom classpaths are temporarily unsupported"）；
5. 相对当前目录的 `a/B.class`；
6. 只按裸文件名 `B.class`；
7. 形如 `a.b.C` 的名字，从右往左把 `.` 换成 `$` 再试（找内部类，`:110-133`）。

输入 jar 时，`decompileJar` 把 `new JarTypeLoader(jar)` 包在旧 loader 前面（`DecompilerDriver.java:231-237`），因此**输入 jar 优先于进程 classpath**。`JarTypeLoader` 还会读 entry 里的 `this_class`，发现「条目路径与类名不符」时把 `actualName → 请求名` 记进 `_knownMappings` 供后续反查（`JarTypeLoader.java:44-100`）。

### 2.4 三方对照

| 问题 | CFR | Vineflower | Procyon |
| --- | --- | --- | --- |
| 输入 jar 是否自动可查 | 是，且覆盖 classpath | 是（source），且覆盖 library | 是，loader 链首 |
| 显式附加 classpath | `--extraclasspath`（jar；目录只扫 jar） | `-e=`/`--add-external=`（目录或 jar） | 无；改反编译器进程的 `-cp` |
| 进程 classpath | 默认参与 | 仅 `--include-classpath` | 默认参与（`ClasspathTypeLoader`） |
| JDK 类 | JDK 8 `rt.jar` 经 bootclasspath；9+ jrt | 默认 jrt；可指定 java home | 进程 classpath（即运行 Procyon 的 JRE） |
| 输入文件同目录兄弟类 | 自动（按输入类路径换算） | **不会**（单文件 unit 只含该文件；目录输入才会） | 自动（`_packageLocations`） |

> 最后一行是 v0.2 最值得抄的一条：**「目录输入」和「单文件输入」在参考实现里语义不同**。kurisu 如果只支持单 classfile 输入，兄弟类必须显式 `-cp`；如果支持目录输入，目录本身就是输入单元。

---

## 3. 懒加载与缓存

### 3.1 CFR

- **字节按需读**：`getClassFileContent` 每次打开 `ZipFile`/`FileInputStream` 读目标 entry（`ClassFileSourceImpl.java:88-130`），不保留 jar 句柄。
- **`ClassFile` 按路径缓存**：`DCCommonState.classFileCache` 是 `LazyExceptionRetainingMap`（`DCCommonState.java:49-56`），`get` 未命中时解析并放入；**解析抛出的异常也被记住**（`LazyExceptionRetainingMap.java:7-26`），下次同路径直接重抛，不再 IO。
- **类型对象二级缓存**：`ClassCache` 把 `raw name → JavaRefTypeInstance` intern 起来（`src/org/benf/cfr/reader/state/ClassCache.java:31-60`），所有字节码引用共享同一个类型对象；`JavaRefTypeInstance.getBindingSupers()` 再把「该类 + 全部祖先」的绑定结果缓存在实例上（`JavaRefTypeInstance.java:373-381`），失败缓存为 `null`。
- **失败名单**：`DCCommonState.couldNotLoadClasses` 记录加载失败的路径（`DCCommonState.java:115-124`，调试用）；输出头的 `Could not load the following classes:` 是 dump 阶段对每个用到的类型**再 probe 一次**得到的（`AbstractClassFileDumper.java:70-85`）。

### 3.2 Vineflower

- **类名枚举是 eager 的**：`initUnit` 遍历 unit 的 `getClassNames()`，own 类还会**预加载**（`StructContext.java:254-265`）；jar 的类名来自 `ZipFile.entries()`（`JarContextSource.java:69-88`），目录来自 `listFiles()` 递归（`DirectoryContextSource.java:46-77`）。
- **字节是 lazy 的**：`getClass` 用 `ConcurrentHashMap.computeIfAbsent`，未命中时按 `unitsByClassName` → `lazyUnits` 顺序尝试 `tryLoadClass`，全失败则放入**静态 sentinel** 并对外返回 `null`（`StructContext.java:72-100`）。sentinel 让「缺失」也成为一个缓存值。
- **`isLazy` 契约**：`IContextSource.isLazy()` 默认 `false`，注释写明「只有 library 可以 lazy，source 不受影响」（`IContextSource.java:34-45`）；`ContextUnit.isLazy()` 实现为 `!own && source.isLazy()`（`ContextUnit.java:293-294`），lazy unit 跳过 `getEntries()`（`:47-52`）。**1.12 树内没有任何内置源返回 `true`**，这是留给插件/超大 classpath 的扩展点，不是当前实现的常态。
- **library 的方法体在解析时就被丢弃**：`StructMethod.create(..., own)` 只在 `own` 为真时保留 `code`（`StructMethod.java:37-59`，`:58` 的 `own ? code : null`）。所以「查了 10 万个库类的元数据」也不会保留 10 万份字节码。

### 3.3 Procyon

- **类型缓存**：`MetadataSystem._types` 是 `ConcurrentHashMap<String, TypeDefinition>`，`resolveType` 未命中才调 `ITypeLoader.tryLoadType` 并 `ClassFileReader.readClass`（`MetadataSystem.java:89-145`）；默认只读注解、不读方法体（`ClassFileReader.java:43-46` 的 `OPTIONS_DEFAULT = OPTION_PROCESS_ANNOTATIONS`，`:1361-1376` 的 `readMethodBody` 仅在 eager 时解析）。
- **负缓存**：`NoRetryMetadataSystem` 用 `_failedTypes` 集合记住失败的类型名（`DecompilerDriver.java:459-482`），同一 run 内不再重试。
- **方法体是可回收的**：`MethodDefinition._body` 是 `SoftReference<MethodBody>`（`MethodDefinition.java:49`）；被 GC 后 `getBody()` 会重新走 `tryLoadBody()`，用 `TypeDefinition` 上挂的 `ITypeLoader` **重读整个 class 字节**再解析 Code 属性（`:658-730`）。内存紧张时牺牲 CPU 换内存。

### 3.4 负缓存的三种写法

| 实现 | 表示「没有这个类」 | 是否缓存失败原因 | 后果 |
| --- | --- | --- | --- |
| CFR | `LazyExceptionRetainingMap` 的 `exceptionMap` | 是（异常对象） | 同路径不再 IO，异常栈保留 |
| Vineflower | `SENTINEL_CLASS` 占位 | 否（只知缺失） | `getClass` 永远返回 `null`；`hasClass` 仍可能为真 |
| Procyon | `NoRetryMetadataSystem._failedTypes` | 否 | 同 run 内不再询问 loader |

注意 Vineflower 的 `hasClass` 与 `getClass` 不是同一张表：`hasClass` 查 `unitsByClassName` 和 lazy unit（`StructContext.java:128-145`），不查 sentinel；一个类可能 `hasClass == true` 但 `getClass == null`（枚举到了但读失败）。这是可接受的宽松：调用方本来就要处理 `null`。

---

## 4. 同名类冲突

### 4.1 CFR

- **classpath 内部**：`classToPathMap.put` 后写覆盖（`ClassFileSourceImpl.java:390`），即「后者优先」。
- **输入 jar vs classpath**：`addJarContent` 在扫完 classpath 之后写入，且把 jar 记入 `explicitJars`；读取时若命中的 entry 属于 explicit jar，`forceJar = true`，跳过「当前目录真实文件」的兜底（`:102-108`）。因此输入 jar 里的同名类**必定**胜出，不会被 CWD 或其他 classpath 文件替换。
- **multi-release**：同名类在不同版本目录出现不算错误，按版本回退（§2.1）；`versionCollisions` 只用于在输出里提示。
- **大小写不敏感文件系统**：`ClassRenamer` 在扫描 jar 时检测「仅大小写不同」的类名，生成重命名映射并在读取时反查（`src/org/benf/cfr/reader/state/ClassRenamer.java:24-70`；选项 `caseinsensitivefs`，`OptionsImpl.java:561-564`）。这是「同名冲突」的一个变种：物理文件系统放不下两个名字，只能改名并保证引用一致。

### 4.2 Vineflower

- **own > library，其余先到先得**（§2.2 的 `initUnit`）。
- **own 之间的重复**：`ClassesProcessor` 收集 own 类后再按 `qualifiedName` 去重，重复的记一条 `Skipping processing already existing class` 错误（`ClassesProcessor.java:115-127`）。
- **错位类名**：`tryLoadClass` 发现「从 `a/B` 读出的 classfile 自称 `a/C`」时，把 `a/C` 也登记到同一个 unit，并记 `badlyPlacedClasses`（`StructContext.java:102-124`），下次按正确名字再查时直接换键。这处理的是 jar/目录里「条目路径与 `this_class` 不符」的脏数据，和 Procyon 的 `_knownMappings` 同类。
- **multi-release**：`ContextUnit.initEntries` 直接**丢掉**非 base 版本的条目（`ContextUnit.java:52-60`，注释 `TODO: more proper handling of multirelease jars`），不做版本覆盖。

### 4.3 Procyon

- **loader 链顺序**：输入 jar 的 `JarTypeLoader` 在链首，其余按 `CompositeTypeLoader` 的数组顺序（`CompositeTypeLoader.java:33-48`）。
- **错位类名**：`JarTypeLoader` 读 entry 的 `this_class`，与请求名不符时记 `actualName → 请求名` 并允许后续反查（`JarTypeLoader.java:78-95`）。
- **同包多目录**：`_packageLocations` 按包名维护有序 `LinkedHashSet<File>`，先登记的目录先试（`InputTypeLoader.java:266-310`）；哪个目录胜出取决于「哪个文件先被加载」，本质上是运行顺序。

### 4.4 规则表

| 场景 | CFR | Vineflower | Procyon |
| --- | --- | --- | --- |
| 输入单元 vs classpath | 输入 jar 胜 | own 胜 | 输入 jar 胜（链首） |
| classpath 内部同名 | 后写胜 | 先注册胜 | loader 数组序 |
| 同一 unit 内重复 | jar 条目天然唯一 | own 重复 → 跳过并报错 | 取决于 loader |
| 条目名 ≠ this_class | `ClassRenamer`/relocator 处理 | `badlyPlacedClasses` 重键 | `_knownMappings` 反查 |
| multi-release | 按版本回退 + 冲突提示 | 丢弃非 base 版本 | 不处理（按输入 jar 条目） |

---

## 5. 缺失类时的降级

### 5.1 CFR

- 读取失败 → `CannotLoadClassException`；`DCCommonState.loadClassFileAtPath` 把路径加入 `couldNotLoadClasses` 后抛出（`DCCommonState.java:115-124`），异常被 `LazyExceptionRetainingMap` 缓存（§3.1）。
- 调用方几乎全部 `catch (CannotLoadClassException ignore)`：`SyntheticAccessorRewriter`、`SwitchEnumRewriter`、`LambdaRewriter`、`AbstractFieldVariable`、`ConstructorInvokationAnonymousInner`、`KnownBootstraps` 等（`grep -rn "catch (CannotLoadClassException"`，20+ 处）。
- 典型降级：
  - `correctCanCastTo`：拿不到祖先信息时**返回 `true`**（「不知道，就当能转」），避免生成多余 cast（`JavaRefTypeInstance.java:482-505`）；
  - `getBindingSupers`：`ClassFile.generateBoundSuperClasses` 在 super 为 `null` 时返回**空层次**（`ClassFile.java:1299-1316`），后续沿父类找方法的循环自然空转；
  - `SwitchEnumRewriter`：拿不到 `$SwitchMap` 持有类就**放弃还原**（`SwitchEnumRewriter.java:365-370`），保留原始 `$SwitchMap` 表达式（不可编译，见 §8）；
  - `@Override` 判定：`analyseOverrides` 加载祖先失败就跳过（`ClassFile.java:974-990`），效果是「不打印 `@Override`」——§8 实验 3 证实。
- 输出层面：缺失类集中写进文件头 `Could not load the following classes:`（`AbstractClassFileDumper.java:76-90`），让读者知道哪些推断是猜的。

### 5.2 Vineflower

- `getClass` 缺失 → `null`；绝大多数调用点写 `if (cl != null)` 后跳过。
- `StructContext.instanceOf` 对未知类只承认 `java/lang/Object`（`StructContext.java:277-306`）；`findCommonAncestor` 对任一未知返回 `null`（`:310-345`），调用方退回声明类型。
- `@Override`：`ClassWriter` 通过 `searchForMethod` 沿 super 链找；`cl == null` 直接 `false`，注释写明「库没加载就搜不了」（`ClassWriter.java:1871-1875`）——§8 实验 3 与 CFR 行为一致。
- 嵌套类：只有 **own** 的外层类才参与 inner/outer 归并（`ClassesProcessor.java:212`），库里的 inner 信息只当元数据用。
- 枚举 switch：`SwitchHelper` 需要「持有 `$SwitchMap` 字段的类」是本次 run 的 `ClassNode`（`SwitchHelper.java:52-58`）；拿不到就在方法上写 `$VF: Unable to simplify switch on enum` 注释并保留原始表达式（`:160-167`）。

### 5.3 Procyon

- `MetadataSystem.resolveType` 在 loader 失败时返回 `null`（`MetadataSystem.java:123-127`）；`NoRetryMetadataSystem` 记住失败名（§3.3）。
- `MetadataResolver.resolve(MethodReference/FieldReference)` 先解析 declaring type，失败返回 `null`（`MetadataResolver.java:108-125`）；`getMethod` 沿 base/接口递归，未知即 `null`（`:161-203`）。
- `MetadataHelper.isSubType` 对未解析类型**返回 `false`**（`MetadataHelper.java:1376-1409`；`getSuperType` 对 `null` 返回 `null`，`:1364-1370`；`getInterfaces` 未知返回空表，`:807-810`）。这与 CFR 的「未知就 `true`」相反：Procyon 在类型判断上偏保守，CFR 偏乐观。
- `EnumSwitchRewriterTransform` 解析 `$SwitchMap` 持有类失败时只是不重写（`EnumSwitchRewriterTransform.java:199-220`），AST 里保留数组访问。
- 顶层类加载失败：`decompileType` 打印 `!!! ERROR: Failed to load class ...` 并返回，不中断其余类（`DecompilerDriver.java:275-295`）。

### 5.4 未知 = 乐观还是悲观

| 判断 | CFR | Vineflower | Procyon |
| --- | --- | --- | --- |
| 能否强转（`a` 能否转成 `B`） | 未知→可以 | 未知→不做判断，按声明类型 | 未知→不可以（`isSubType` false） |
| 是否 override | 未知→否（不打印） | 未知→否 | 未知→否 |
| 公共祖先 | 空层次 | `null` | `null` |
| 枚举 switch | 放弃还原，保留原式 | 放弃还原，保留原式 + 注释 | 放弃还原 |

没有一家在缺类时输出「提示用户补 classpath 然后中止」；都选择「继续，尽量少推断，并在输出里留痕」。kurisu 的契约更严（输出必须可编译），所以不能照抄「保留 `$SwitchMap` 原式」这一档，见 §9.5。

---

## 6. 跨类查询用在哪些阶段

先给结论：**类型层次和成员解析是基础盘，嵌套/合成成员是 v0.2 的增量，而 `$SwitchMap`/`access$` 属于「需要兄弟类代码」的重查询**。

### 6.1 类级分析与嵌套

| 实现 | 行为 | 出处 |
| --- | --- | --- |
| CFR | `loadInnerClasses` 读 `InnerClasses`，对「确实属于本类」的 entry 递归加载 inner 的 `ClassFile`；加载失败就跳过 | `ClassFile.java:860-905` |
| Vineflower | `ClassesProcessor` 读 `InnerClasses`/`EnclosingMethod`，但只有 own 外层参与归并；`getMapRootClasses` 决定哪些类会被写输出 | `ClassesProcessor.java:190-240` |
| Procyon | `ClassFileReader` 读 `InnerClasses` 生成 `TypeDefinition` 的 declared types；`MetadataHelper.getOutermostEnclosingType` 只在已解析类型上走 | `ClassFileReader.java:232-260`，`MetadataHelper.java:57-101` |

### 6.2 类型层次与签名

| 实现 | 用途 | 出处 |
| --- | --- | --- |
| CFR | `getBindingSupers` + `BoundSuperCollector` 生成「泛型绑定后的祖先表」，供 `@Override`、桥接、匿名类命名、cast 判断 | `ClassFile.java:1290-1320`；`JavaRefTypeInstance.java:373-381` |
| Vineflower | `StructContext.instanceOf`/`findCommonAncestor` 用于类型合并与 `if` 模式；`ClassWriter` 用 super/interface 判断 sealed、`@Override` | `StructContext.java:277-345`；`ClassWriter.java:828-840`，`1871-1905` |
| Procyon | `MetadataHelper.isSubType`/`getSuperType`/`findCommonSuperType` 用于类型推断、cast、三元合并 | `MetadataHelper.java:136-300`，`1376-1409` |

### 6.3 成员解析（沿父类找）

| 实现 | 行为 | 出处 |
| --- | --- | --- |
| CFR | 方法引用先按 owner 查；查不到就遍历 `BindingSuperContainer` 的祖先逐个查，找到后把 prototype 换成祖先的（带泛型绑定）；字段同理 | `ConstantPoolEntryMethodRef.java:66-115`；`ClassFile.java:552-575`，`721-760` |
| Vineflower | `FieldExprent`/`InvocationExprent` 沿 `superClass` 与接口查字段/方法（如 bridge、可见性、`getClass` 族） | `FieldExprent.java:71-100`；`InvocationExprent.java:210-260`，`1334-1345` |
| Procyon | `MetadataResolver.getField/getMethod` 先查声明类型，再沿 base 递归，最后逐个接口 | `MetadataResolver.java:130-203` |

### 6.4 合成成员：`access$`、`$SwitchMap`、lambda

这一类查询的共同点：**只读元数据不够，要读兄弟类的方法体**。

- **CFR / `access$`**：`SyntheticAccessorRewriter` 加载 `access$000` 的声明类，取该方法的 `Method`，把它的 IR 线性化后做模式匹配，成功则**内联成字段访问**并把 synthetic 方法标记隐藏（`SyntheticAccessorRewriter.java:130-260`）。这是「反编译别人的方法体来做改写」，不是元数据查询。
- **CFR / `$SwitchMap`**：`SwitchEnumRewriter` 从 `GETSTATIC Outer$1.$SwitchMap$...` 取得持有类名，加载该类，读它的 `<clinit>`，匹配 `array[Enum.CONST.ordinal()] = k` 序列，反推 `k → 枚举常量`（`SwitchEnumRewriter.java:340-430`）。§8 实验 1 证实：持有类缺失时还原失败。
- **Vineflower / `$SwitchMap`**：`SwitchHelper` 不重新解析字节码，而是要求持有类已经在 `ClassesProcessor.getMapRootClasses()` 里（即本次运行的 source），再遍历那个类的 `<clinit>` 的 IR 找赋值（`SwitchHelper.java:50-100`）。§8 实验 2：只把持有类作为 `-e=` library 不够，必须作为 source。
- **Procyon / `$SwitchMap`**：`EnumSwitchRewriterTransform` 对 `$SwitchMap` 的 owner 调 `enclosingType.resolve()`，成功则用 `AstBuilder` 现场建出该类的 AST 并访问，从而拿到 `map` 的初始化（`EnumSwitchRewriterTransform.java:195-220`）；失败就跳过。`EclipseEnumSwitchRewriterTransform` 是同一思路的 Eclipse 编译器变体。
- **CFR / `access$` 的降级**：找不到方法/类就 `return null`，保持原调用；`tryRewriteAccessor` 匹配不上也保持原样（`SyntheticAccessorRewriter.java:150-165`）。
- **Procyon / 外部类引用**：`IntroduceOuterClassReferencesTransform` 对 `Outer.this` 的恢复依赖已解析的构造器/外部类字段（`IntroduceOuterClassReferencesTransform.java:45-80`）。

### 6.5 输出阶段

- **import / 名字**：CFR 的 `TypeUsageCollectingDumper` 遍历类型使用；Vineflower 的 `ImportCollector` 只用已加载的 `StructClass` 做短名冲突判断；Procyon 的 `ImportOptimizer` 对未解析类型保留全限定名。三者的共同点：**输出阶段不再触发新的重量级解析**，只消费前面阶段的结果。
- **`@Override`**：CFR `analyseOverrides`（类级分析）、Vineflower `ClassWriter.searchForMethod`（写方法时）、Procyon 用 `MethodDefinition` 的 flag/注解。缺类时一律不打印。

---

## 7. 大 jar 下的内存边界

### 7.1 CFR

- `classFileCache` 对每个访问过的路径保留完整 `ClassFile`（常量池、字段、方法、属性、`Code`），**没有淘汰**。
- `--lomem`（`OptionsImpl.java:565-568`）在 dump 完一个顶层类后调 `releaseCode()`（`Driver.java:268`），把方法的 `Code` 释放；`releaseCode` 对 inner class 直接返回，因为 inner 通常与 outer 一起处理（`ClassFile.java:1066-1071`）。
- 但 `ClassFile` 对象本身、`ClassCache` 的 `JavaRefTypeInstance`、`BindingSuperContainer` 仍然常驻。所以 `--lomem` 降的是「方法体」这一大块，不是全部。

### 7.2 Vineflower

- library 类的 `StructClass` 只保留常量池/字段/方法签名/属性，**方法体在 `StructMethod.create` 就被丢弃**（`StructMethod.java:58`）。这是最彻底的一条：内存上限约等于「元数据 × 类数」，不随代码量增长。
- own 类的方法体在需要时才 `expandData` 解析成指令序列，pass 完成后 `releaseResources`：`ClassesProcessor.destroyWrappers` 在写完根类后调 `classStruct.releaseResources()`（`ClassesProcessor.java:609-615`），`ClassWriter` 在输出字节码注释后调 `methodStruct.releaseResources()`（`ClassWriter.java:1513-1520`），`MethodProcessor`/`LambdaProcessor` 也在处理完方法后释放（`MethodProcessor.java:505`，`LambdaProcessor.java:102`）。
- `StructContext.classes` 这张表本身**不淘汰**；`clear()` 只在整体结束时调用（`StructContext.java:363-382`）。所以「查过的库类元数据」会一直留到 run 结束，但每条的体积可控。
- `isLazy()` 是给插件准备的口子（§3.2），不是内建 jar 的行为；内建 jar/dir 都会在打开时枚举全部类名。

### 7.3 Procyon

- `MetadataSystem` 在 `decompileJar` 里**每 100 个类重建一次**（`DecompilerDriver.java:250-260`），这是三家唯一显式的「周期性丢弃缓存」：
  ```java
  if (++classesDecompiled % 100 == 0) {
      metadataSystem = new NoRetryMetadataSystem(settings.getTypeLoader());
  }
  ```
- 方法体是 `SoftReference`，可被 GC；再次需要时按 `ITypeLoader` 重读 class 字节（§3.3）。
- 非 eager 模式下 `ClassFileReader` 不解析 Code 属性，只留 `CodeAttribute` 的偏移；`getBody()` 时才读（`ClassFileReader.java:1361-1376`）。

### 7.4 对照

| 维度 | CFR | Vineflower | Procyon |
| --- | --- | --- | --- |
| 库类方法体 | 读到 `ClassFile` 里，`--lomem` 才放 | **从不读** | 默认不读；body 可 GC 后重读 |
| 类元数据淘汰 | 无 | 无（run 结束 `clear`） | 每 100 类重建 |
| 指令序列 | 随 `ClassFile` 常驻 | pass 后 `releaseResources` | `SoftReference<MethodBody>` |
| 适合的场景 | 中小 jar / 单类 | 大 jar / 整库 | 大 jar（用 CPU 换内存） |

---

## 8. 本地实验（可复现，非权威）

环境：`javac 1.8.0_504`（mise `java@temurin-8`）编译 Java 8 classfile（major 52）；反编译器用 `cfr-0.152.jar`、`vineflower-1.12.0.jar`，运行在 Temurin 25 上。样例：

```java
// demo/Color.java
public enum Color { RED, GREEN, BLUE }

// demo/Use.java
public class Use {
    public int rank(Color c) {
        switch (c) { case RED: return 1; case GREEN: return 2; default: return 3; }
    }
}
```

`javac` 8 生成 `demo/Use$1.class`，其 `<clinit>` 里是 `$SwitchMap$demo$Color[Color.RED.ordinal()] = 1`（每个赋值外包 `try/catch NoSuchFieldError`）。

**实验 1：兄弟类在不在，决定枚举 switch 能否还原（CFR）**

```bash
java -jar cfr.jar withmap/Use.class --outputdir out1     # withmap/ 里同时有 Use$1.class
java -jar cfr.jar nomap/Use.class  --outputdir out2      # nomap/ 里只有 Use.class
```

- `out1`：`switch (color) { case RED: ... case GREEN: ... }`。
- `out2`：文件头出现 `Could not load the following classes: demo.Use$1`，方法体变成
  `switch (1.$SwitchMap$demo$Color[color.ordinal()])`，并 `import demo.Use;`——**不可编译**。

**实验 2：Vineflower 的 `$SwitchMap` 还原要求兄弟类是 source**

```bash
java -jar vineflower.jar withmap/Use.class out3          # 只有 Use.class 是 source
java -jar vineflower.jar -e=withmap nomap/Use.class out4 # Use$1 作为 library
java -jar vineflower.jar withmap out5                   # 整个目录作为 source
```

- `out3`、`out4`：都输出 `$VF: Unable to simplify switch on enum` 注释 + `switch (1.$SwitchMap$...)`；日志 `Unable to simplify switch on enum: const(1) not found, available: {}`。
- `out5`：正确输出 `switch (var1) { case RED: ... }`。

结论：Vineflower 的枚举 switch 还原不是「classpath 查询」，而是「同一个 run 里被处理的 `ClassNode` 查询」；`-e=` 只提供元数据，不生成 `ClassNode`。

**实验 3：缺父类时 `@Override` 消失，输出仍可编译**

`App extends Lib`、`App.label()` 覆盖 `Lib.label()`。只反编译 `App.class`：

- CFR：无 `@Override`，文件头 `Could not load the following classes: demo.Lib`；补 `--extraclasspath <含 Lib 的 jar>` 后 `@Override` 出现。
- Vineflower：无 `@Override`；补 `-e=<含 Lib 的 jar>` 后出现。
- 两者在缺父类时都仍输出 `extends Lib` 和 `this.bump(2)`/`super.bump(1)`，即**成员调用按字节码原样保留**，只是不再做层次推断。

**实验 4：CFR 的 `--extraclasspath` 只认 jar，不认 class 目录**

```bash
java -jar cfr.jar nomap/Use.class --outputdir out6 --extraclasspath cpdir2      # cpdir2/demo/Use$1.class
java -jar cfr.jar nomap/Use.class --outputdir out7 --extraclasspath sib.jar     # jar 内含 demo/Use$1.class
```

- `out6`：仍报 `Could not load ... demo.Use$1`，switch 未还原。
- `out7`：还原成功。

（另注：CFR 0.152 的选项必须用空格分隔，`--outputdir=...` 会直接被拒；实验统一用 `--opt value`。）

这些实验只用于确认上面从源码推出的机制；具体行为以 §2–§7 的源码引用为准。

---

## 9. 对 kurisu v0.2 的落点建议

### 9.1 形状：`ClassPool` 在 `Ctx` 之后，不替代 `Ctx`

保持 v0.1 的约定：`ir`/`passes`/`emit` 只通过 `&dyn Ctx` 取元数据（`GLOSSARY.md` 的 **Ctx** 条，`src/ir/CONTRACT.md` §6）。v0.2 新增的是 `Ctx` 的一个实现：

```
ClassSource（有序）  ──►  ClassPool  ──►  impl Ctx for PoolView
  ├─ UnitSource（输入目录/jar，own）
  ├─ ClasspathSource（-cp 条目，按 CLI 顺序）
  └─ JdkSource（rt.jar / jrt）
```

- `ClassSource`：`fn names(&self) -> &[ClassRef]`（可选）、`fn bytes(&self, name: &ClassRef) -> Option<Vec<u8>>`。
- `ClassPool`：`HashMap<ClassRef, Slot>`，`Slot = Parsed(Arc<ClassFile>) | Missing`；`Missing` 是负缓存，避免每次 `Ctx::field` 都打一次 IO。
- `PoolView<'a>`：`{ pool: &'a ClassPool, this: &'a ClassFile }`，实现 `Ctx`；`this_class()` 返回输入类，外部查询走 pool。
- `Ctx` 的签名**不需要大改**：`class_flags/field/method/ctor/enclosing/is_nested/package_of` 已经够用；只需要在 `model` 里加一个 `Ctx::code(owner, name, desc) -> Option<Arc<CodeView>>`（或 `method_code`），给 `$SwitchMap`/`access$` 这类需要兄弟类方法体的 pass 用。不要让 `Ctx::method` 顺带把外部类的 `CodeView` 克隆出来：`MethodInfo.code: Option<CodeView>` 是深拷贝（`src/model/mod.rs:247-272`），外部类一律不填 code。

### 9.2 输入单元与 classpath

- **输入单元 = own**：目录输入递归枚举（排序，见 9.4），jar 输入读中央目录；`UnitSource` 的 `names()` 决定「哪些类会被反编译」，`bytes()` 服务兄弟查询。
- **`-cp` = 显式 classpath**：支持 jar 和**目录**（不要重复 CFR 只认 jar 的缺口）；每个条目单独一个 `ClassSource`，顺序即优先级。
- **JDK**：v0.2 的目标是 Java 8，优先 `$JAVA_HOME/jre/lib/rt.jar`；找不到时**允许缺失**（`Object`/`String` 等少数类型可以内置最小元数据，或直接 `None` 降级）。JDK 9+ 的 jrt 镜像作为后续增量，不要在 v0.2 引入 jimage 解析。
- **单文件输入**：如果保留 v0.1 的单 classfile 输入，语义应是「own 只有这一个类」，兄弟类只能通过 `-cp` 提供；单文件输入不要隐式把文件所在目录当成 classpath（同类名是否命中会随 CWD 变化），也不能像 Vineflower 那样只留一句注释就继续（见 9.5 的降级规则）。

### 9.3 懒加载与缓存

- 字节读取在首次查询时发生；`UnitSource` 的 jar 索引只记 `name → entry`，不缓存整包字节。
- 类解析结果 `Arc<ClassFile>`；外部类解析后**丢弃 `CodeView`**（只留 `MethodInfo` 的签名、flags、`Signature`、`exceptions`），把「代码」变成按需查询：`Ctx::code` 命中缓存则返回 `Arc`，否则重新读 entry、解析、返回，并在调用方用完后丢弃（或保留最近 N 个，N 很小）。
- 负缓存：`Missing` 槽；同一个 run 内不再重试，也不再重复告警。不要用 `Option<Arc<ClassFile>>` 的 `None` 表示「还没查」——必须用三态，否则每次查询都会打 IO。
- 确定性：`Missing` 是确定的（同一 classpath 下同一个名字永远缺失），不受查询顺序影响；`HashMap` 的迭代顺序不得进入任何输出。

### 9.4 同名类冲突与确定性

建议规则（比三家都更明确）：

1. 输入单元（own）> `-cp` 条目（按 CLI 顺序）> JDK；
2. 同一来源内部（目录里两个同名 `.class`、jar 里重复 entry）：**报错并中止**，或「取排序后的第一个 + 诊断」，不要静默 last-wins；
3. 目录枚举按相对路径排序（CFR 的 `listFiles()` 和 Vineflower 的 `Files.walk` 都不排序，输出顺序依赖文件系统；kurisu 的 determinism 审计要求不能这样）；
4. 冲突时在诊断里写清「`a/B` 来自 `lib1.jar`，忽略 `lib2.jar` 中的同名项」。

### 9.5 缺失类的降级规则（建议写进 `Ctx` 契约）

| 查询 | 缺失时 | 理由 |
| --- | --- | --- |
| `class_flags` / `super_class` / `interfaces` | `None` / `None` / `&[]` | 与 v0.1 一致；调用方必须显式处理 |
| `field` / `method` / `ctor` | `None` | 不猜成员；字节码里的 owner/name/desc 已足够打印调用 |
| 层次判断（cast、公共祖先） | 「未知」 | 不因为未知就插入 cast；按字节码声明类型输出（CFR 的乐观只用于「不插 cast」，不用于「删 cast」） |
| `@Override` | 不打印 | CFR/VF 的行为；打印了反而可能错 |
| 嵌套名（`Outer$Inner` → `Outer.Inner`） | 用 `$` 启发式 + 输入类自身的 `InnerClasses` | `emit` 已有该规则（`src/emit/CONTRACT.md` §4.2） |
| 枚举 switch（`$SwitchMap`） | **不还原**，且拒绝该方法（占位体 + 诊断） | 保留 `1.$SwitchMap$...` 不可编译；kurisu 契约不允许 |
| `access$` | 兄弟类可加载则内联；否则若 synthetic 方法对调用方可访问则保留调用，否则拒绝该方法 | 同上；不要输出 `Outer.access$000` 却指望重编译后的 `Outer` 还有它 |

枚举 switch 这一条是 v0.2 的硬约束：**它把「缺类」从「少一点糖」升级成「方法不可输出」**。建议在 `diag` 里新增一个「依赖兄弟类」的 code，让用户知道补 `-cp` 就能恢复。

### 9.6 阶段接入清单

| kurisu 阶段/模块 | 需要的跨类查询 | 参考实现对应 |
| --- | --- | --- |
| `nest` / `emit::name_table` | 兄弟类的 `enclosing`/`InnerClasses`（仅当输入类自身没有条目）；短名冲突时的类名集合 | CFR `loadInnerClasses`；VF `ClassesProcessor` own-only |
| `types` | `super`/`interfaces`、`is_interface`/`is_enum`、公共祖先、`AutoCloseable` 判定（TWR） | CFR `BindingSuperContainer`；VF `instanceOf`；Procyon `MetadataHelper` |
| `inits` | 父类构造器签名（`super(...)` 的参数类型） | 三家都查 declaring type |
| `passes::new_object` / `string_concat` | `StringBuilder` 等 JDK 类型的成员 | 同上 |
| `lambda` | 方法引用的目标方法签名、SAM 类型 | CFR `LambdaRewriter`；VF `InvocationExprent`；Procyon `MethodReference.resolve` |
| `passes::*`（新增） | 兄弟类 `<clinit>` 的 IR（`$SwitchMap`）、兄弟类 `access$` 方法体 | CFR `SwitchEnumRewriter`/`SyntheticAccessorRewriter`；VF `SwitchHelper`；Procyon `EnumSwitchRewriterTransform` |
| `emit` | `@Override`、import/短名 | CFR `analyseOverrides`；VF `searchForMethod`；Procyon flag |

顺序建议：先做「元数据查询」（`types`/`inits`/`emit`），再做「兄弟类代码查询」（`$SwitchMap`），最后做「跨类方法体内联」（`access$`）。前者只依赖 `Ctx`，后者要新增 `Ctx::code` 和 IR 级模式匹配。

### 9.7 内存与预算

- 外部类只留元数据 + 少量 `Arc<str>`；**不要**把 `Vec<u8>` 挂到 pool 上。
- 大 jar 输入时，输入类（own）的 `Arc<ClassFile>` 保留到 run 结束最简单：兄弟查询（`access$`）可能还要它；丢的是**外部类**的 `CodeView`。若实测内存不够，再按 Procyon 的做法做「每 N 类清空 pool 的 code 缓存」。
- 建议加一个 `Budget` 项：`max_external_classes`（或按元数据字节数），超限后不再解析新外部类、按缺失降级并报诊断。三家都没有这个上限（CFR/VF 会一直涨），kurisu 的预算体系更适合显式化。

### 9.8 不做的事（明确边界）

- 不复制参考实现的代码；本文只记录机制。
- v0.2 不做多版本 jar 的版本叠加（CFR 的 `doJarVersionTypes`）；遇到 `META-INF/versions/` 直接按 base 版本处理并报诊断。
- 不做 jrt/jimage 解析（JDK 9+ 运行时类）；先支持 `rt.jar`。
- 不做「用户自定义 `ClassFileSource`」这类插件接口；`ClassSource` 先内部实现三种即可。

### 9.9 依赖

jar 输入需要 ZIP 解析，工程目前没有 ZIP 依赖（`Cargo.toml` 只有 `cafebabe`/`smallvec`/`cesu8`/`bitflags`）。建议引入 `zip` crate（实施时按 AGENTS 的规则确认最新稳定版）；如果不想加依赖，也可以只实现「central directory 索引 + deflate 解压」这一小段（需要 `flate2`）。不要为了 zip 解析引入第二套 IO 抽象。

---

## 10. 来源

仓库与 commit：

- CFR：<https://github.com/leibnitz27/cfr>，`c4145259dfcd8ad3e99004e4d9ecb0aed55dcc5a`
  - `src/org/benf/cfr/reader/state/ClassFileSourceImpl.java`（classpath 拼装、jar 索引、jrt 兜底、explicit jar）
  - `src/org/benf/cfr/reader/state/DCCommonState.java`（`ClassFile` 缓存、失败记录）
  - `src/org/benf/cfr/reader/state/ClassCache.java`、`ClassRenamer.java`、`ClassFileRelocator.java`
  - `src/org/benf/cfr/reader/util/collections/LazyMap.java`、`LazyExceptionRetainingMap.java`
  - `src/org/benf/cfr/reader/Driver.java`（doClass/doJar、multi-release、`--lomem`）
  - `src/org/benf/cfr/reader/entities/ClassFile.java`（inner classes、`getBindingSupers`、`releaseCode`）
  - `src/org/benf/cfr/reader/entities/constantpool/ConstantPoolEntryMethodRef.java`（沿父类找方法）
  - `src/org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/SyntheticAccessorRewriter.java`、`SwitchEnumRewriter.java`
  - `src/org/benf/cfr/reader/util/getopt/OptionsImpl.java`（`--extraclasspath`、`--lomem`、`caseinsensitivefs`）
- Vineflower：<https://github.com/Vineflower/vineflower>，`b8273988af850e8cfb234ca08d129058502b032f`（1.12.0）
  - `src/org/jetbrains/java/decompiler/struct/StructContext.java`（units、`getClass`/sentinel、冲突、`instanceOf`）
  - `src/org/jetbrains/java/decompiler/struct/ContextUnit.java`、`JarContextSource.java`、`DirectoryContextSource.java`
  - `src/org/jetbrains/java/decompiler/struct/StructClass.java`、`StructMethod.java`（library 无 code）
  - `src/org/jetbrains/java/decompiler/main/Fernflower.java`、`main/decompiler/ConsoleDecompiler.java`
  - `src/org/jetbrains/java/decompiler/util/ClasspathScanner.java`、`JrtFinder.java`
  - `src/org/jetbrains/java/decompiler/main/ClassesProcessor.java`、`ClassWriter.java`
  - `src/org/jetbrains/java/decompiler/modules/decompiler/SwitchHelper.java`
  - `src/org/jetbrains/java/decompiler/main/extern/IContextSource.java`、`IFernflowerPreferences.java`
- Procyon：<https://github.com/mstrobel/procyon>，`fa38a90eb74deaa4906a707fc851609064ad510a`（0.6.0）
  - `Procyon.CompilerTools/src/main/java/com/strobel/assembler/InputTypeLoader.java`
  - `.../metadata/ITypeLoader.java`、`ClasspathTypeLoader.java`、`JarTypeLoader.java`、`CompositeTypeLoader.java`
  - `.../metadata/MetadataSystem.java`、`MetadataResolver.java`、`ClassFileReader.java`、`MethodDefinition.java`
  - `.../metadata/MetadataHelper.java`（`isSubType`/`getSuperType`/`getInterfaces`）
  - `Procyon.Decompiler/src/main/java/com/strobel/decompiler/DecompilerDriver.java`
  - `.../languages/java/ast/transforms/EnumSwitchRewriterTransform.java`、`IntroduceOuterClassReferencesTransform.java`
- 规范：JVMS Java SE 8 —— <https://docs.oracle.com/javase/specs/jvms/se8/html/>（§4.7.6 `InnerClasses`、§4.7.7 `EnclosingMethod`、§4.7.3 `Code`、§5.4 解析/访问控制）

实验用二进制（不属于仓库）：

- CFR 0.152：<https://repo1.maven.org/maven2/org/benf/cfr/0.152/cfr-0.152.jar>
- Vineflower 1.12.0：<https://repo1.maven.org/maven2/org/vineflower/vineflower/1.12.0/vineflower-1.12.0.jar>
- JDK：Temurin 8.0.504（编译）、Temurin 25.0.5（运行反编译器）
