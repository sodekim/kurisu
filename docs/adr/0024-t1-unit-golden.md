# T1 单元 golden 的组织与确定性

状态：已接受（v0.2 规划，2026-12-11）。本 ADR 落定 [map #41](https://github.com/sodekim/kurisu/issues/41) 的票 [#52](https://github.com/sodekim/kurisu/issues/52)，输入是 [ADR 0014](./0014-input-unit-model.md)（输入单元）、[ADR 0015](./0015-output-unit-local-anon.md)（输出单元与独立回退类）、[ADR 0017](./0017-multi-class-error-isolation.md)（批次退出码与汇总）、v0.1 规格 §9.3、现有 `tests/golden/` 布局，以及 [#56](https://github.com/sodekim/kurisu/issues/56) 原型的实测。本文只定 T1 golden 的目录组织与确定性规则，不改产品代码；输入发现、输出形态与失败语义不在这里重开。

## 背景

v0.1 的 T1 是「一个 fixture 类一个 golden 目录」：`tests/golden/<Class>/<index>_<method>.ir` 与 `tests/golden/<Class>/<Root>.java`。harness 用 javac 8 编译单个源文件，在进程内 `decompile` 两次，逐字节比较，并用 `assert_no_stale_files` 防止多余文件。目录里即使源文件带 `package demo` 也平铺（`tests/golden/MemberInner/MemberInner.java`）。

v0.2 的 T1 要面对三个新事实：

1. **一次运行是一个输入单元，不是一个 classfile。** 单元可以是目录或 jar，含多个包、多个顶层类、成员/局部/匿名类；输出是一棵树（`<out>/<pkg>/<Root>.java` 加同包的独立回退类），而不是一组平铺文件（ADR 0014/0015）。
2. **`--dump` 仍只服务单类输入。** ADR 0014 §8 把「目录/jar + `--dump`」钉成用法错误；单类路径又会拒绝局部/匿名类、对成员类只给宿主壳（ADR 0015 §1）。所以批次 golden 的 body dump 不能靠「把每个 classfile 当单类输入跑一遍 CLI」得到。
3. **输出 `.java` 数 ≠ 重编译后的 `.class` 数。** [#56](https://github.com/sodekim/kurisu/issues/56) 原型里 7 个 `.java` 重编译出 13 个 `.class`：`$SwitchMap`、访问器、bridge 都由 javac 重新生成，独立回退类是 `p/HostFieldAnon$1.java`。T1 只能对 `.java` 与 dump 断言，不能断言 `.class` 集合。

确定性也换了观察面：v0.1 只比较一次运行内的字节；v0.2 要证明输出不依赖目录遍历顺序、zip 物理 entry 顺序与文件写入顺序，而最终树本身看不见写入顺序。

## 事实底座

- **v0.1 布局与 harness**：`tests/golden/<Class>/` 只含 `<index>_<method>.ir` 与 `<Root>.java`；`tests/golden.rs` 用 `FIXTURES` 数组、`assert_no_stale_files` 做逐 fixture 的文件集合检查；region 快照在 `tests/regions/`，不在 T1 树里（规格 §7.6/§9.3）。
- **输入顺序**：ADR 0014 §5 以**内部名字节序**排序候选类，同名保留排序在前者；被跳过的条目（`module-info`/`package-info`/multi-release/重复条目）不进入枚举与查找表。目录与 zip 的物理顺序都不得进入输出。
- **输出形态**：ADR 0015 一最外层类一个 `.java`；成员/局部/匿名类默认折叠；无法内联时写同包、原二进制名的**独立回退类**（`p/HostFieldAnon$1.java`）；独立回退类的名字以宿主名为前缀。档 2（宿主方法失败）仍写出宿主 + 独立类，但退出 4；档 3/4 的独立形态退出 0。
- **批次写入**：ADR 0017 要求诊断按候选类内部名字节序流式输出、宿主先于依赖类处理、逐文件临时文件 + rename、批次末尾固定 summary；当前结果只暴露计数，没有有序的写出列表。
- **#56 实测**：目标输出 `.java` 文件数（7）≠ 重编译后 `.class` 数（13）；`$SwitchMap` holder、访问器、bridge 由 javac 重生成，没有对应 `.java`；独立回退类是同包顶层 `p/HostFieldAnon$1.java`。

## 决策

### 1 一个输入单元一个 golden 目录，v0.1 树不动

- 批次 fixture 的 golden 放在 `tests/golden/units/<Unit>/`，下分两个子树：
  - `out/`：该单元的字面输出树；
  - `body/`：逐候选类的 `--dump=body` 快照。
- v0.1 的 `tests/golden/<Class>/` 原样保留。两种布局的分界是「单类 fixture」与「输入单元 fixture」，不是新旧版本：v0.1 单类行为在 v0.2 不变，继续用旧树；目录/jar 单元用新树。
- `<Unit>` 是 fixture 目录名，也是 golden 目录名；一个输入单元只有一份 golden，目录、规范 entry 序 jar、乱序 jar 等形态共用它。不为 `InputKind` 复制 golden。
- 所有文件名与相对路径在仓库里用 `/` 分隔，harness 拼接时再转成 OS 路径。

### 2 `out/` 是字面输出树

- `out/` 逐级镜像 `<out>/<pkg>/<Root>.java`；独立回退类按原二进制名落在同一包里（`out/p/HostFieldAnon$1.java`）。不剥根前缀、不改名、不转义 `$`。
- 断言是**递归文件集合完全相等 + 每个文件原始字节相等**：多一个文件、少一个文件、多一个类目录都失败。golden 树里不建空目录；tree walk 只比较文件，空目录不参与（git 也不跟踪空目录）。
- `out/` 只含 `.java`；不含 `.class`、manifest、summary、临时文件或任何元数据文件。`.class` 集合由 `.java` 重编译生成，按 [#56](https://github.com/sodekim/kurisu/issues/56) 的实测不进入断言。
- 文件内容按 UTF-8 无 BOM、LF 换行、恰好一个结尾 LF 校验；不做换行归一化后再比较。
- 精确树同时承担结构断言：嵌套类折叠后**不应**出现 `Outer$Inner.java`；出现独立回退形态时**必须**有 `Outer$1.java`；成员类宿主缺席的类不应有文件（该情形本身属于 #53 的 T0 矩阵，不进入 T1 正例）。

### 3 `body/` 按类镜像，只有产出 section 的类才有目录

- 路径：`body/<internal-name>/<index>_<method>.ir`，例如 `body/demo/Outer$1/0_init.ir`；默认包的类就是 `body/Outer/...`。
- `<internal-name>` 用 `/` 分段、`$` 原样保留；叶子目录是类，不是包。包名与类目录名重合不构成冲突（类目录放 `.ir`，包目录放子目录）。
- `<index>` 是该类自身 classfile 方法表下标；`<method>` 沿用 v0.1 的 `method_file_stem`（去掉 `<`/`>`）。重载靠下标区分，不靠名字。
- 覆盖范围是**实际产出了至少一个 body section 的候选类**，包括折叠进宿主的成员/局部/匿名类、独立回退类，以及被 enum 常量体吸收但仍产出方法 section 的类。判据是产物，不是分类：被跳过、无输出、或只作为 `-cp` 来源的类都没有目录。
- 没有任何带 `stats` 方法的类（如纯标记接口）不建空目录，也不写空 `.ir`；期望集合只由有 section 的类组成。

### 4 dump 由库级按单元入口产出，CLI 保持单类

- 新增库级「按输入单元反编译」入口（名称由实现票定）：接收已构建的输入单元与 `Options`，返回逐候选类的 `Report` 与 `Artifact`。`Options.dump = Body` 在这个入口有效，返回逐类的 `Artifact::Dump`。
- 该入口必须与批次写出路径共用同一套单元构建、候选顺序与 `ClassPool`；dump 里的类型名、`@Override` 判定、enum switch 拒绝等必须来自与 `.java` 相同的解析面。
- CLI 的 `--dump` 仍是单类专属；目录/jar + `--dump` 继续是用法错误 2（ADR 0014 §8）。这是测试面向的库入口，不是新 CLI 选项。
- dump 文本格式与 v0.1 的 `--dump=body` 完全一致；harness 按 `body ` 前缀切 section，一段一个 `.ir`。不新增 dump 头、不写类名、不写输入路径。

### 5 确定性：三形态、双跑、有序写入计划

**输入顺序无关。** 同一个 unit 在测试时物化成三种形态：

1. 目录（`InputKind::Dir`）；
2. jar，entry 按内部名字节序（规范序）；
3. jar，entry 逆序（或固定 seed 的置换）。

三者必须对同一份 golden 产出逐字节相同的 `out/`，`body/` 文本也逐字节相同。目录形态覆盖文件系统遍历；两种 jar 覆盖 zip 物理 entry 顺序。只跑同一个 jar 两次不足以证明这一点。

**双跑。** CLI 与批次库入口共用同一条「临时文件 + rename」写出路径。T1 用该批次库入口把同一个 unit 跑两次到两个全新的 `-o`：这既走真实写盘，又能取得**有序相对路径列表**（相对 `-o`，`/` 分隔，按写入计划顺序）。每个 unit 另外跑一次 CLI，断言退出码与 stdout/stderr 契约，并把 CLI 写出的 `out/` 与库双跑的树逐字节比较。比较项：

- 两次库双跑的**有序相对路径列表**；
- 每个文件的原始字节（库树之间、库树与 CLI 树之间）；
- 两次按单元入口取得的 dump 文本。

不比 mtime、权限、inode、目录枚举顺序。临时 `.tmp` 文件不得留在 `-o` 下；`out/` 的精确集合已经覆盖这一点。

**写入计划。** 批次层在写出前算出有序计划，按**输出根的内部名字节序**排列。独立回退根的原二进制名以宿主名为前缀，所以该序自动满足 ADR 0017 的「宿主先于依赖类」；实现把这条作为不变量断言，不引入第二套排序键。批次结果暴露**实际写出**的相对路径列表，按计划顺序；写失败的文件不进入该列表（失败由 `WriteFailed` 与 `failed` 计数表达）。

计划顺序由批次层单测断言（至少一个「宿主 + 独立回退类」的 unit），T1 的双跑与三形态都要求该列表相等。golden 只存最终树，不存 `plan.txt`。

### 6 fixture 布局与最小清单

- 批次 fixture 放 `tests/fixtures/units/<Unit>/`：
  - `src/**/*.java`：编入输入单元；
  - `lib/**/*.java`：编成 `-cp`（存在才编，按 `classpath` 顺序）；
  - `unit.toml`：只声明需要偏离默认的字段。
- `unit.toml` 字段：
  - `variants`：默认 `["dir", "jar", "jar-reverse"]`；
  - `classpath`：默认 `["lib"]`（目录存在时生效）；
  - `extra_entries`：默认空，放 `META-INF/MANIFEST.MF` 这类**非 class** 噪声，证明它们不改变输出；
  - 不写期望文件集、期望 dump 集、summary 计数或退出码。golden 树是期望集合的唯一来源；T1 的 unit 恒为退出 0。
- 编译与打包都在 `target/golden-units/<Unit>/` 下完成，每次运行前清空；jar 用固定时间戳与声明的 entry 序生成，不签入任何二进制。`tests/fixtures/units/` 允许放 T0 专用 unit，不要求与 T1 registry 相等。

### 7 harness 与 T1 范围

- 新增 `tests/golden_units.rs`，编译、打包、三形态物化与 tree walk 放 `tests/support/units.rs`；v0.1 的 `tests/golden.rs` 不动。
- unit fixture 用显式 registry（与 v0.1 的 `FIXTURES` 同风格），不靠扫描目录自动发现。`tests/golden/units/` 的目录集合必须与 registry 完全相等：多出未注册的 golden 目录即失败，防止删 fixture 留下孤儿 golden。
- T1 只收「退出 0 且产物形态有信息量」的 unit：正例、折叠/提升、degraded/独立回退。T1 断言 CLI 退出 0、stdout 为空、stderr 不含 `error[`；不把 stderr 存成 golden，也不断言 summary 的六个计数。
- 退出码 2/3/6/7、summary 行、`DuplicateClass`/`MisplacedClass`/`UnsupportedEntry`/`MissingHost` 等跳过与异常条目的诊断，全部归 [#53](https://github.com/sodekim/kurisu/issues/53) 的 T0 矩阵。ADR 0017 §后果里的「批次退出码矩阵」落在 #53；本 ADR 只在 T1 保留 exit 0 断言，避免双写。
- 档 2（宿主方法失败 + 独立回退，退出 4）不进 T1；独立回退的 `.java` 形态由档 3/4 的 exit-0 unit 覆盖。占位体与档 2 的退出码在 #53 断言。
- 沿用 v0.1 §9.3：golden 变更必须人工评审，CI 没有 `--bless`；提交说明写清哪个 pass/ADR 导致变化；region dump 继续留在 `tests/regions/`。

> **v0.3 补充（[ADR 0036](./0036-v03-verification-matrix.md) §3）**：registry 30 → 38、单类 golden 33 → 39；v0.1 单类 golden 的内容 churn 被接受（布局与注册方式仍按 §1 不动），大面积变化按「一 pass 一提交 + 机械谓词 + `@Override` 最后」评审。三形态与双跑保持全量。

## 考虑过的选项

- **批次也平铺成 `tests/golden/<Unit>/<pkg>.<Class>.java`。** 被拒。v0.2 T1 的目的就是钉输出目录结构；平铺会丢掉包路径、折叠后「没有 `Outer$Inner.java`」和独立回退「有 `Outer$1.java`」这两个断言。
- **镜像树但用 manifest 列期望文件。** 被拒。期望集合有两个来源（树与清单），改 fixture 时要同步两处；精确 tree walk 已经能发现多/少文件。
- **把所有 T1 迁到统一 `tests/golden/<Fixture>/{out,body}`。** 被拒。v0.1 单类 golden 是已验收基线，迁移只带来评审噪声；单类与单元两种 fixture 的边界已经足够清楚。
- **批次 `--dump` 走 CLI，逐类拼 `-cp`。** 被拒。单类路径拒绝局部/匿名类，成员类只得到宿主壳；拿到的 dump 不是批次语义，无法与 `.java` 对照。
- **给 CLI 加批次 dump 模式。** 被拒。会推翻 ADR 0014 §8 已定的「`--dump` 只服务单类输入」，把一个测试需求升级成用户可见契约。
- **只跑同一个 jar 两次。** 被拒。只证明 run-to-run，不证明「输出不依赖 zip 物理 entry 顺序」；ADR 0014 的排序规则值得一条直接回归。
- **在 T1 观察真实文件创建顺序。** 被拒。依赖 OS/FS 与缓存，测试会 flaky；有序写入计划 + 结果列表是确定、跨平台的观察面。
- **把 `plan.txt` 存成 golden。** 被拒。与 `out/` 的文件集合重复；顺序变化由规则单测与双跑列表兜住。
- **零 section 类放 `.empty` 占位或空 `.ir`。** 被拒。空目录签不进来，占位文件会污染 `.ir` 词法；「有 section 才有目录」是唯一能从产物反推的规则。
- **T1 也快照 stderr/summary。** 被拒。票与规格 §9.3 都写 T1 只比 `--dump=body` 与 `.java`；把 summary 放两处会让 #53 的矩阵与 T1 互相漂移。
- **断言重编译后的 `.class` 集合。** 被拒。javac 会重生成 `$SwitchMap`、访问器与 bridge（#56：7 个 `.java` → 13 个 `.class`），`.class` 集合不是稳定产物。

## 后果

- 新增 `tests/golden/units/`、`tests/fixtures/units/`、`tests/golden_units.rs` 与 `tests/support/units.rs`；v0.1 的 golden 与 harness 不改。
- 产品侧需要两个可测面：库级按单元入口（带 `Options.dump`，返回逐类 artifact）与批次结果里的有序写出列表。两者由实现票落地，本 ADR 只钉契约。
- T1 的确定性覆盖「输入顺序 + 写入顺序 + 字节」三个面；`--bless` 仍不存在，任何 golden 变化都是评审项。
- [#53](https://github.com/sodekim/kurisu/issues/53) 接手退出码矩阵、summary、异常/跳过条目与写失败用例；T1 的 unit 恒为退出 0。[#54](https://github.com/sodekim/kurisu/issues/54) 把本文的布局并进 v0.2 规格 §9.3。[#51](https://github.com/sodekim/kurisu/issues/51) 的 T2 不受影响。
- 单类 T1 与单元 T1 两套目录并存是刻意的：单类路径保持 v0.1 行为，单元路径承载 v0.2 的新输出面。
- 独立回退类的反射身份、局部类编号漂移仍按 ADR 0015/#59 的口径处理；T1 只对 `.java` 与 dump 断言，不把 `.class` 身份写进 golden。
- 本票只改文档；产品代码不在本 ADR 范围。

## 参考

- [map #41](https://github.com/sodekim/kurisu/issues/41)
- 票 [#52](https://github.com/sodekim/kurisu/issues/52)
- [ADR 0014 输入单元模型](./0014-input-unit-model.md)
- [ADR 0015 输出单元与局部/匿名类形态](./0015-output-unit-local-anon.md)
- [ADR 0017 多类输入的错误隔离与退出码](./0017-multi-class-error-isolation.md)
- [ADR 0021 枚举常量体的还原](./0021-enum-constant-body.md)
- v0.1 规格 §7.6/§9.3（`docs/spec/decompiler-v0.1.md`）
- 票 [#56 的实测 comment](https://github.com/sodekim/kurisu/issues/56)
