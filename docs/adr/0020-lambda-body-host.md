# v0.2 lambda 体宿主的局部/匿名类：独立回退与未来内联契约

状态：已接受（v0.2 规划，2026-12-11；v0.3 复核，2026-12-14）。**v0.3 复核（[#85](https://github.com/sodekim/kurisu/issues/85)）结论不变——继续不内联；识别优先级与未来内联契约按 §1/§2/§5 的 v0.3 修订块更新，其余段落保持 v0.2 原文。** 本 ADR 落定 [map #41](https://github.com/sodekim/kurisu/issues/41) 的票 [#57](https://github.com/sodekim/kurisu/issues/57)：`EnclosingMethod` 指向 `Outer.lambda$...` 的局部/匿名类，v0.2 是否/如何内联进 lambda 体。事实底座来自研究 [#44](https://github.com/sodekim/kurisu/issues/44)（[`docs/research/local-anon.md`](../research/local-anon.md) §2.6/§3.8）与 `temurin-8.0.504+1` 的 javac 8 / `javap` 实测。

[ADR 0015](./0015-output-unit-local-anon.md) §3 已经定了 v0.2 的大前提：**lambda 体宿主不内联**，按“宿主不可用”走独立回退或类级失败；`lambda$... -> LambdaBody` 映射另开票。本文补上这条边界剩下的四件事：识别映射、捕获变量在 lambda body 变量空间中的来源、宿主不可用/捕获不一致时的回退、以及它与 ADR 0015 形态阶梯的衔接。本文不重开 ADR 0015 的其余档位，也不把内联实现带进 v0.2；§5 只是一份留给后续内联票的契约。

## 事实底座

用 `temurin-8.0.504+1` 的 `javac -g -source 8 -target 8` 编译，`javap -v` 确认：

| 形态 | javac 8 实测 |
| --- | --- |
| lambda 体里的局部类 | `Outer$1InLambda` 的 `EnclosingMethod: p.Outer.lambda$lambdaAnon$0`；字段 `this$0:Outer`、`val$q:I`；构造器 `(Outer,int)` |
| lambda 体里的匿名类 | `Outer$1` 的 `EnclosingMethod: p.Outer.lambda$lambdaAnon$0`；字段 `this$0:Outer`、`val$q:I`；构造器 `(Outer,int)` |
| 嵌套 lambda | `Outer$1Deep` 的 `EnclosingMethod: p.Outer.lambda$null$1`；合成方法是 `lambda$null$1`，不是 `lambda$nested$0$1` |
| 字段/构造器/初始化器里的 lambda | `lambda$new$N`；实例初始化器与构造器都用 `new`，静态初始化器用 `lambda$static$N` |
| 匿名类的方法里的局部类 | `Outer$2$1InAnon` 的 `EnclosingMethod: p.Outer$2.run`，不是 lambda；而 `Outer$2` 自己的 `EnclosingMethod: p.Outer.lambda$anonInLambda$3` |
| 普通方法里的局部类，其方法里再有 lambda | `Host$1L$1D` 的 `EnclosingMethod: p.Host$1L.lambda$go$0`；构造器 `(Host$1L)`；`Host$1L` 是默认内联的局部类 |
| 普通方法里的匿名类，其方法里再有 lambda | `Host$1$1InAnonLambda` 的 `EnclosingMethod: p.Host$1.lambda$run$0`；构造器 `(Host$1)`；`Host$1` 是默认内联的匿名类 |
| 方法引用 | 不产生 `lambda$` 方法；局部类的宿主是真实方法，不是 lambda 体 |
| tier-2 匿名类回退 | `FLAG_BRIDGES` 不相容时仍有一个合成 `lambda$` 方法；body 只是被渲染成匿名类的方法 |

三条推论：

1. **不能从方法名解码 lambda 的嵌套关系。** 嵌套 lambda 是 `lambda$null$N`，字段/构造器/初始化器是 `lambda$new$N`/`lambda$static$N`；映射必须按 `invokedynamic` 的 `implMethod`（owner + name + desc）建，名字只作兜底谓词。
2. **v0.2 不能内联。** 宿主方法（synthetic `lambda$...`）不是输出里的方法；捕获值属于 lambda body 的变量空间，不是外层方法的 `LocalId`；同一个 lambda 体里的局部类和匿名类还会互相引用。统一独立回退是唯一能保证可编译的 v0.2 形态。
3. **独立回退必须整组一致。** 同一个 lambda 体里的宿主类如果有的内联、有的独立，独立类的方法在 lambda 体词法作用域外，看不见内联声明；v0.2 全部独立，未来内联必须按 lambda 体成组判定（§5）。

## 决策

### 1 v0.2 不内联 lambda 体宿主

- 所有**宿主方法是 lambda 体**的局部类/匿名类，一律走 ADR 0015 §8 的**档 4 独立回退**：用原二进制名写成同包顶层类，记 `LocalClassInLambda`（warn），类级成功，退出码 0（外层源码方法占位时为 4，宿主类级失败时为 5/6）。
- 不做捕获折叠：保留 `this$k`/`val$x` 等合成 `final` 字段与构造参数，保留各调用点的实参；不删字段、不删参数、不生成快照局部。
- 宿主 `.java` 里的 lambda 表达式与独立 `.java` 同时写出；两者一起通过 javac 8 重编译门。
- 这是**降级**，不是类级失败：独立回退不计入类级失败率，但单独计入 degraded。
- 内联实现不属于 v0.2；§5 只记录契约，供后续票使用。

> **v0.3 修订（[#85](https://github.com/sodekim/kurisu/issues/85)，2026-12-14）**：复核结论不变——v0.3 仍不内联，档 4 就是最终形态。事实输入是 [#76](https://github.com/sodekim/kurisu/issues/76) 的三家参考实现实验（[`docs/research/v03-lambda-nested-this.md`](../research/v03-lambda-nested-this.md) §5.1/§6.1）：只有「声明与 `new` 同体、且 `new` 不在兄弟匿名类方法里」的干净形态能被 CFR/Vineflower 内联到可编译；而同一形态的独立回退本来就可编译，内联只改形态，不增加写出的类。`new` 落在同一 lambda 的匿名类方法里时三家全部不可编译或丢类，kurisu 的独立回退是唯一实测可编译的输出。v0.3 不设内联比例，也不给 `LocalClassInLambda` 设下降目标。
>
> 形态零改动：保留 `this$k`/`val$x` 字段与构造参数，不折叠捕获——独立顶层类没有词法外层，折叠等于删掉字段却给不出取值来源。唯一改动是诊断 message 的措辞去掉版本号。
>
> tier-2 不开例外：`LambdaBody.anon = Some` 的 lambda 体与普通 lambda 同规则，统一档 4；§5 的 tier-2 选项继续留给未来。

### 2 识别：`lambda$... -> LambdaBody` 映射

- **键**：`HostMethod { owner: ClassRef, name: Arc<str>, desc: MethodDescriptor }`，即合成方法的 owner、名字与描述符。`EnclosingMethod` 的 `class_index` + `NameAndType` 正好给出这三项。
- **记录点**：`lambda` 阶段在 `LambdaBody` 上记录 `HostMethod`（来自 `implMethod`）；`convert` 把它带到 `ExprKind::Lambda`。方法引用走 `MethodRef`，没有 `LambdaBody`，因此永远不进映射。
- **建映射**：新增的 IR-B pass `local_class`（ADR 0015 §11，位于 `passes` 之后、`emit::prepare`/`inits` 之前）在**任何形态改写之前**遍历单元里的全部 `ClassDecl`（根、成员，以及局部/匿名类，不论它们当前挂在 `Body.nested`/`NewAnon.class` 还是单元级表）：
  - 每个 `MethodDecl.body`；
  - 每个 `FieldDecl.init`；
  - 每个 `ClassDecl.static_init`；
  - `ClassDecl.inner`、`Body.nested`、`NewAnon.class`、`ClassDecl.initializer`；
  - 递归进入 `ExprKind::Lambda.body`，因为嵌套 lambda 各自有独立的 `HostMethod`。
  收集为 `BTreeMap<HostMethod, LambdaBodyRef>`。映射是**按类扁平**的；不需要知道某个 lambda 体在外层哪个 lambda 里，`EnclosingMethod` 指向哪个合成方法就查哪个键。
- **判定**：宿主解析拿到 `EnclosingMethod` 的 `class_index`/`name`/`desc` 后先查映射；命中即 lambda 体宿主。
- **未命中兜底**：宿主方法同时满足“在宿主类里、`ACC_SYNTHETIC`、有 `Code`、名字以 `lambda$` 开头”时，仍按 lambda 体宿主处理。这覆盖 lambda site 被拒、lambda body 反编译失败、或外层方法在 lowering 之后失败导致 `LambdaBody` 不在映射里的情况。该谓词只对 javac 8 输入成立；非 javac 的合成方法不在 v0.2 范围。
- **不要解码名字**：`lambda$null$N`、`lambda$new$N`、`lambda$static$N`、`lambda$<method>$N` 都只用来做前缀谓词/诊断，不能反推外层方法或嵌套层级。
- **方法引用**：`implMethod` 是真实方法时没有 `LambdaBody`，不可能是宿主；但 lambda 体里对某个 lambda 宿主类成员的方法引用是一个使用点，目标类仍按本 ADR 独立写出。
- **tier-2 匿名类回退**：`LambdaBody.anon = Some` 的 lambda 体仍有映射项；v0.2 不因为它“在输出里是匿名类方法”就改走内联，统一按 lambda 体宿主独立回退（§5 把 tier-2 内联列为后续选项）。
- 宿主类必须在输入单元、同包；宿主类缺席/只在 `-cp`/跨包仍走 ADR 0015 §3/§9 的 `LocalClassUnhosted`，不因为“lambda”升级成另一档。

> **v0.2 修订（#64 修复回合，M1b）**：映射的**记录点**改为 `batch::roots` 的 `UnitPlan.lambda_hosts: BTreeSet<ImplMethod>`（`ImplMethod { owner, name, desc }`，`desc` 是渲染后的文本；键不区分句柄 kind，`EnclosingMethod` 也没地方存它）。它在 `batch::roots::plan` 里从每个可尝试类的 `invokedynamic` bootstrap 方法句柄一次收集，随后剥掉 `MethodInfo.code`，所以单元计划不保留方法体（ADR 0016 §2 的「池里只有元数据」同样适用于计划）。`local_class` 用 `EnclosingMethod` 的类/名/描述符查这个集合，未命中再走 `lambda$` 前缀兜底。上面「记录点/建映射」描述的 `HostMethod → LambdaBodyRef` 映射是未来内联（§5）的契约，v0.2 不建；宿主判定因此不依赖 `LambdaBody` 是否产出，site 被拒或 body 失败时仍能命中。

> **v0.3 修订（[#85](https://github.com/sodekim/kurisu/issues/85)）**：v0.3 只有档 4 识别，没有映射；判定顺序是**前缀优先、集合其次**，不是上一段的「未命中再走前缀兜底」。前缀不是兜底，而是与输出层丢弃规则同源的**保守判据**：`SyntheticFamily::LambdaImpl` 丢弃一切「`ACC_SYNTHETIC`/`BRIDGE` + 名字以 `lambda$` 开头」的方法（`src/model/synthetic.rs`），这种方法是不会出现在输出里的宿主，内联进去必然不可编译；前缀多判只会多走档 4，输出仍可编译。集合（`UnitPlan.lambda_hosts`）覆盖「impl 方法不叫 `lambda$`」的非 javac 输入，前缀未命中时仍能命中。对 javac 8 输入两条谓词等价，落点相同（档 4 + `LocalClassInLambda`），不新增诊断。§2 前文描写的「先查映射」属于未来内联路径，不改变档 4 的识别。

### 3 独立回退形态与捕获

独立类完全按 ADR 0015 §7 的固定形态写出，本节只补 lambda 宿主的落点：

- **名字/可见性**：源码名 = 原二进制名（`Outer$1InLambda`、`Outer$1`、`Outer$2$1InAnon`）；同包顶层、包级可见；`NameTable` 把 `$` 当扁平顶层简单名，不按嵌套拆分。
- **成员**：保留 `this$k`/`val$x` 合成 `final` 字段与构造参数，描述符顺序不变；类体里的 `Outer.this`/`Inner.this` 读按 §7 改写成 `this.this$k`，不输出 `Outer.this`。
- **构造器**：`super(...)`/`this(...)` 先；捕获赋值搬到 `super` 之后（`final` 字段在构造器内赋值合法）；局部类保留原构造器集合，匿名类保留单个构造器、`super` 之后的语句放构造器体（不用实例初始化块）；访问器构造器的 marker 参数类型改写为 `Object`、调用点传 `null`。
- **不做捕获折叠**：`<init>` 首段的字段赋值、字段声明、构造参数、调用点实参都保留。多调用点/多构造器/`this(...)` 的捕获不一致因此**不触发** `CaptureDiverged`：独立形态本来就按每个 `new` 的实参构造，语义与字节码一致。
- **调用点**：保留在宿主类的 lambda body 里；实参是 lambda body 的表达式（lambda 参数、捕获的外层局部/`this`）。现有 `capture_map` 按槽位把这些捕获局部映射到外层表达式，`render_lambda` 在渲染 lambda body 时已经带着这个 `CaptureMap`；独立类不需要新的作用域机制。
- **`this$0` 的来源**：javac 把 lambda 里的局部类的 `this$0` 指向**外层类实例**，不是 lambda。v0.2 独立形态直接把调用点的 lambda body `this` 表达式作为实参；渲染时由 lambda 的 `CaptureMap` 解析成正确的 `Outer.this`/`this`，不硬写 `Outer.this`。
- **字段/静态初始化器里的 lambda**：lambda body 的合成方法由 `<init>`/`<clinit>` 里的调用点承载；独立类照写，调用点留在构造器/静态块里的 lambda 表达式；不需要把类塞进字段初始化器。
- **无使用点**：局部类在 lambda 里声明但从未 `new`，照写独立类（死代码但可编译）；匿名类没有源码声明形式，但它的 `new` 点就是使用点，独立类照写。
- **匿名类形状**：独立命名类可以完整表达 `extends` + `implements`；基类歧义不再触发回退，因为已经在独立档。基类是非静态成员类时按 §7 写不出限定 `super()` → `StandaloneIllegal`；基类是局部/匿名类时按 §7 的传递提升一起写出（`#64` 修订），只有链上有一环无法提升才 `StandaloneIllegal`。
- **访问器/`$SwitchMap`**：`access$` 按 §7 的“同顶层类内联，否则保留调用与定义”处理；`$SwitchMap` 由 [#48](https://github.com/sodekim/kurisu/issues/48) 的跨 classfile 解析接。lambda 宿主不改变这两条。
- **捕获类型不可写**：独立类的捕获/基类类型若指向一个被内联的局部/匿名类，按 §4 的传递提升处理；链上任一环节非法 → `StandaloneIllegal`。
- **宿主类级失败**：独立类随宿主单元失败，不单独写（ADR 0015 §7）。宿主类缺席同理，走 `LocalClassUnhosted`。

### 4 与形态阶梯的衔接

本文只补 ADR 0015 §8 的档 4 行，不新增档位、不新增退出码：

| 档 | 条件 | 输出 | 诊断 | 类级失败 | 退出码 |
| --- | --- | --- | --- | --- | --- |
| 4 | 宿主方法是 lambda 体（映射命中，或 `lambda$` 合成谓词兜底） | 独立 `.java` | `LocalClassInLambda`（warn） | 否 | 0（外层方法占位 4；类级 5/6） |

- **递归**：独立类是一个普通 `ClassDecl`；它的方法里的局部/匿名类继续按普通宿主走阶梯——宿主方法在输出里就内联，再遇到 lambda 体宿主才回退。例：`Outer$2$1InAnon` 的宿主是 `Outer$2.run`，`Outer$2` 独立后 `run` 在 `Outer$2.java` 里，`InAnon` 可以内联进 `Outer$2.run`，不再继承外层 lambda 的标记。
- **传递提升**：独立类的捕获/基类类型指向一个被内联的局部/匿名类时，按 ADR 0015 §7 把链上被内联的类也提升成独立类；这也包括本来会内联的匿名类/局部类。javac 8 的真实组合：`Host$1L$1D` 捕获 `Host$1L`、`Host$1$1InAnonLambda` 捕获 `Host$1`；不提升就只能类级失败。链上任一环节独立形态非法 → `StandaloneIllegal`。
- **外层源码方法占位**：lambda body 没有被写出（lambda site 被拒、body 失败、或外层方法结构化失败），独立类仍按档 4 写出（若捕获类型可写）；它可能是死代码，但可编译。退出码由外层方法占位决定（4），诊断仍是 `LocalClassInLambda`，不是 `LocalClassHostFailed`。
- **宿主类是内联的匿名类/局部类**：`HostMethod` 查找在 `ClassDecl` 树上进行；宿主方法体会作为内联类的一部分写出，独立类的调用点可以留在该方法体里。若独立类捕获/继承该宿主类，按上一条的传递提升把它提升成独立类，否则顶层独立类在外面看不到内联的局部类名。
- **宿主类是独立回退类**：它的方法已经写在独立 `.java` 里，方法里的局部/匿名类按普通宿主递归；如果再遇到 lambda 体宿主，仍按档 4 独立。
- **同一个 lambda 体的兄弟类**：v0.2 全部独立；`Outer$1.run` 可以引用 `Outer$1InLambda`，`Outer$1InLambda` 也可以引用 `Outer$1`，两者都是同包顶层类，编译期可见。这是 v0.2 不内联的直接收益，也是未来内联必须整组处理的原因（§5）。
- **诊断**：统一 `LocalClassInLambda`（warn），局部类/匿名类、映射命中/谓词兜底都用它；message 说明具体原因。`AnonymousShapeDiverged` 只留给“独立形态本身也退化”的独立原因，不因 lambda 宿主再加一条；`CaptureDiverged` 在 v0.2 的 lambda 宿主路径上不会出现（因为不折叠）。
- **退出码**：沿用 ADR 0015 §8/§9；独立回退本身不新增退出码，独立类计入 degraded，不计入类级失败。

### 5 未来内联契约（deferred，不属于 v0.2 实现）

后续内联票可以把 lambda 体当宿主方法，但必须遵守下面这些已经查清的边界；本文不实现它们。

- **宿主 body**：`HostMethod -> LambdaBody` 映射命中后，`LambdaBody.body` 就是宿主 body；它的 `VarTable`/`TypeTable` 是变量/类型空间。tier-2 匿名类回退的 body 在输出里是匿名类的方法体，但映射仍指向同一个 `LambdaBody`。
- **捕获来源**：
  - lambda 参数是 `Body.vars` 里 `is_param = true` 且在 `LambdaBody.params` 里的局部；
  - 捕获的外层局部/`this` 是不在 `params` 里的 `is_this`/`is_param` 局部，按槽位与 `ExprKind::Lambda.captures` 一一对应（现有 `capture_map` 的约定）；
  - 被内联的局部/匿名类的 `Capture` 的**源表达式**活在宿主 `LambdaBody` 的表达式空间里；渲染时由活动的 `CaptureMap` 解析，不做急切替换。嵌套 lambda 的 `CaptureMap` 逐层复合，不需要新作用域。
- **`this$k`**：源必须从宿主 body 的 captured-`this` 局部出发（按宿主链层级），不能硬写 `Outer.this`。lambda 可能包在匿名类里，`Outer.this` 会指向错误的外层；`CaptureMap` 的 `anon` 上下文已经能把它渲染成正确的 `Outer.this`/`this`。
- **插入**：局部类插到 lambda body 的最低公共 block、首个引用之前；匿名类在 `new` 点替换成 `NewAnon`；快照局部插在 `new` 前；`super` 后的残余语句成为匿名类的 `initializer`。复用 ADR 0015 §11 的 `render_anon_class`，不另造一套匿名类渲染。
- **捕获不一致**：多调用点/多构造器/`this(...)`/基类歧义继续按 ADR 0015 §5/§6；可安全重复求值的源直接折叠，否则保留字段/参数或插快照局部，记 `CaptureDiverged`。不新增规则。
- **整组内联**：同一个 lambda 体里的宿主类必须**整组**内联，或整组独立。只要有一个兄弟类仍是独立回退，或某个独立类的方法引用了候选类，就不能把候选类内联进 lambda 体——独立类的方法在 lambda 体词法作用域外，看不见内联声明。v0.2 全独立，所以这条现在不触发；后续内联票必须按 lambda 体成组判定。
- **tier-2 例外**：tier-2 匿名类的 lambda body 在输出里是方法体，未来可以选择把它当普通宿主内联；v0.2 不利用这一点，统一独立。这个选择留给内联票，本文不预设。
- 内联实现不改变 ADR 0015 的其余档位；lambda 宿主只是“宿主 body 是 lambda 体”的一个特例。

> **v0.3 修订（[#85](https://github.com/sodekim/kurisu/issues/85)，来自 [#76](https://github.com/sodekim/kurisu/issues/76) 的实验）**：上面第 4、5 条之外还有两条硬约束，未来内联必须一起满足，否则回档 4：
>
> 1. **声明放在 lambda body 的 block 层**：所有使用点的最低公共 block 必须落在 `LambdaBody.body` 的语句树里，且不能是「会被一起内联进同一 lambda body 的兄弟匿名类」的方法体。CFR 把 `class InLambda` 放进 `LH$1.run`、Vineflower 把声明排到 `anon.run()` 之后，都是这条的反例——使用点在匿名类方法里时，声明要么越出作用域，要么晚于使用。
> 2. **「`new` 在兄弟匿名类方法里」的形态不内联**：同一 lambda body 里的声明与 `new` 不同体时，三家参考实现全部不可编译或丢类；这个形态只能走档 4。它不是「再修一点就能内联」的缺陷，而是参考实现都没有建立的宿主模型。
>
> 身份记录与变量空间仍按本节原文；v0.3 不为此给 `LambdaBody`/`ExprKind::Lambda` 加 `HostMethod`——没有消费者。

### 6 T1/T0 fixture 清单

T1 只放 javac 8 源码 fixture；ASM 才能造出的形状放 T0/单元，交给 [#53](https://github.com/sodekim/kurisu/issues/53)，不混进 T1 golden。

**P0（T1，必须）**

| # | fixture | 形状 | 期望 |
| --- | --- | --- | --- |
| 1 | `LambdaLocalInstance` | 实例 lambda 里的局部类，捕获 `this` + lambda 参数，单 `new` | 独立 `Outer$1InLambda`；`LocalClassInLambda` |
| 2 | `LambdaLocalStatic` | 静态 lambda，捕获参数/静态字段，无 `this` | 独立；无 `this$0` |
| 3 | `LambdaLocalFieldInit` | 字段初始化器 lambda（`lambda$new$N`） | 独立；`this$0` |
| 4 | `LambdaLocalCtor` | 构造器 lambda，捕获 ctor 参数 + `this` | 独立 |
| 5 | `LambdaLocalInit` | 实例初始化器 lambda | 独立 |
| 6 | `LambdaLocalStaticInit` | 静态初始化器 lambda（`lambda$static$N`） | 独立 |
| 7 | `LambdaAnon` | lambda 里的匿名类 + 其方法里的局部类 | 两个独立类；匿名类 `run` 调局部类 |
| 8 | `LambdaNested` | 嵌套 lambda（`lambda$null$N`）里的局部类 | 独立；断言不靠名字解码 |
| 9 | `LambdaInAnon` | 普通方法匿名类 `run` 里的 lambda + 局部类 | 匿名类被提升；lambda 宿主类独立 |
| 10 | `LambdaInLocal` | 普通方法局部类 `go` 里的 lambda + 局部类 | 局部类被提升；lambda 宿主类独立 |
| 11 | `LambdaMethodRef` | lambda 里对 lambda 宿主局部类成员的方法引用 | 独立类；`Outer$1L::v` 可编译 |
| 12 | `LambdaUnused` | lambda 里声明但未使用的局部类 | 独立；无调用点 |
| 13 | `LambdaMultiNew` | 同一 lambda 内两个 `new`，捕获实参不同 | 独立；构造器按调用点传参 |
| 14 | `LambdaSiblingRef` | lambda 里匿名类引用同 lambda 的局部类 | 两个独立类互相引用可编译 |

**P1（T1，边界）**

| # | fixture | 形状 | 期望 |
| --- | --- | --- | --- |
| 15 | `LambdaNoLvt` | 同 P0-1，`-g:none` | 独立；`varN` 命名；javac 8 重编译门 |
| 16 | `LambdaInterfaceDefault` | interface default 方法里的 lambda + 局部类 | 独立；`this$0` 为接口类型 |
| 17 | `LambdaGenericCapture` | 泛型方法局部类捕获 `T` | 独立；擦除/签名合法；非法则 `StandaloneIllegal`（#47 边界） |
| 18 | `LambdaAnonBaseCaptured` | lambda 里匿名类继承带捕获局部类 | `StandaloneIllegal`（ADR 0015 §7） |

**T0/ASM（不进 T1）**

| # | fixture | 形状 | 期望 |
| --- | --- | --- | --- |
| 19 | `LambdaRejectedSite` | 非 `LambdaMetafactory` bootstrap、合成方法名以 `lambda$` 开头 + 局部类 | 谓词兜底 → 独立；`LocalClassInLambda` |
| 20 | `LambdaHostFailed` | lambda body 含 `jsr` 被拒 + 局部类 | 独立；外层方法占位；退出 4 |
| 21 | `LambdaTier2Anon` | `FLAG_BRIDGES` 不相容 → tier-2 匿名类 + 局部类 | 独立；`LocalClassInLambda`（v0.2 不用 tier-2 例外） |

每条 T1 golden 至少断言：宿主 `.java` + 所有独立 `.java` 同时写出；`LocalClassInLambda` 出现；独立类里没有 `Outer.this`、没有未声明的 `val$x`、没有 `Outer.1` 这类非法名；javac 8 整体重编译通过；同一输入两次输出逐字节一致。T2 观察 `LocalClassInLambda` 的 degraded 计数，不把它并进类级失败。

## 考虑过的选项

- **v0.2 直接内联进 lambda 体。** 被拒（ADR 0015 §3 已定）。宿主方法不是输出方法，捕获值在 lambda body 变量空间，兄弟类互相引用；映射和整组内联未验证。v0.2 的成功线不值得赌这条路径。
- **v0.3 内联「声明与 `new` 同体」的干净形态（[#85](https://github.com/sodekim/kurisu/issues/85)，2026-12-14）。** 被拒。CFR/Vineflower 能把它内联到可编译，但同一形态的独立回退本来就可编译，内联的收益是形态而不是可编译性；v0.3 只修与不可编译/缺类直接相关的根因，语料里 `LocalClassInLambda` 只有个位数的类。内联还要引入 `HostMethod → LambdaBody` 映射、整组判定与插入点，与 v0.3 的目标零交集。
- **只把 tier-2 匿名类回退的 lambda body 当普通宿主内联。** 被拒用于 v0.2。它的 body 确实是输出里的方法体，但识别、插入、整组判定都要新做；统一独立更可审计，tier-2 例外留给内联票。
- **只用 `lambda$` 名字启发式识别。** 被拒作主判据。嵌套 lambda 是 `lambda$null$N`，初始化器是 `lambda$new$N`/`lambda$static$N`，名字不编码外层方法；映射必须按 impl handle。谓词只作未命中兜底。
- **只信映射，未命中就类级失败。** 被拒。lambda site 被拒/body 失败时映射没有项，但这些类的独立形态仍可编译；失败会白白丢掉类。谓词兜底保留覆盖。
- **为局部类/匿名类、mapped/unresolved 各拆一个诊断码。** 被拒用于 v0.2。输出形态相同，统一 `LocalClassInLambda` 更简单；message 足够区分。`AnonymousShapeDiverged` 不因 lambda 宿主再加一条。
- **独立类的方法也一律跟着 lambda 宿主回退。** 被拒。独立类是普通 `ClassDecl`，其方法里的类可以正常内联；一律回退会丢掉 `Outer$2$1InAnon` 这类可内联的后代。
- **lambda 触发的提升链不提升，直接类级失败。** 被拒。`Host$1L$1D`/`Host$1$1InAnonLambda` 是真实 javac 组合；§7 的传递提升是唯一既保类又保编译的路径。
- **在 v0.2 对 lambda 宿主做捕获折叠。** 被拒。没有可写的宿主方法 body；独立形态保留字段/参数才是语义正确的快照。
- **未来内联时把 `this$k` 硬写成 `Outer.this`。** 被拒。lambda 可能包在匿名类里，`Outer.this` 指向错误的外层；必须走宿主 body 的 captured-`this` 局部和活动的 `CaptureMap`。
- **未来内联按单个类独立决定。** 被拒。同一个 lambda 体里的兄弟类互相引用；独立类的方法看不见内联声明，必须整组内联或整组独立。

## 后果

- 输出树会多出 lambda 宿主的独立 `.java`；每个文件仍只含一个顶层类，“一 root 一文件”不变。
- `LocalClassInLambda` 进入 T2 的 degraded 计数，不进类级失败分母；T2 需要单列观察。
- `LambdaBody`/`ExprKind::Lambda` 增加 `HostMethod`；`local_class` 在改写前建扁平映射；这是 v0.2 的 IR/管线增量，不改变 v0.1 的单类行为。
- 独立类的 `$` 名按扁平顶层名处理；`this$k` 改写为 `this.this$k`；捕获字段/参数保留，可能让输出比内联形态更“字节码味”，但可编译。
- 传递提升可能把本来会内联的匿名类/局部类提升成独立类；这是链能编译的代价，记 degraded 而不是失败。
- 同一个 lambda 体的兄弟类在 v0.2 全部独立，互相引用可编译；未来内联必须整组处理，不能按类各自决定。
- ADR 0015 §3/§8 的 lambda 行由本文细化，其余档位不变；[#54](https://github.com/sodekim/kurisu/issues/54) 收敛 v0.2 规格时引用本文的识别/回退/契约。后续内联是 v0.2 之后的事，本文不毕业新的 v0.2 票。

## 后续

- 内联实现（post-v0.2）：按 §5 建映射、折叠捕获、整组插入；tier-2 是否例外届时另定。**v0.3 复核（[#85](https://github.com/sodekim/kurisu/issues/85)）后不做**，排到 v0.4+；§5 的 v0.3 修订约束届时一并生效。
- T1/T0 接线：P0/P1 由 [#52](https://github.com/sodekim/kurisu/issues/52) 的目录 golden 承载，19–21 由 [#53](https://github.com/sodekim/kurisu/issues/53) 的跨 classfile fixture 矩阵承载。
- `access$`/`$SwitchMap` 的跨 classfile 解析仍由 [#48](https://github.com/sodekim/kurisu/issues/48) 接；独立形态的泛型/基类捕获合法性仍按 ADR 0015 §7，不在本文重开。
- 本文不新建跟进票；契约留在 ADR，等 v0.2 验收后再决定内联票的排期。

## 实测片段

```java
public class Outer {
    int field = 1;

    Runnable lambdaAnon(final int q) {
        Runnable r = () -> {
            class InLambda { int v() { return q + field; } }
            Runnable anon = new Runnable() {
                public void run() { System.out.println(new InLambda().v()); }
            };
            anon.run();
        };
        return r;
    }

    Runnable nested() {
        return () -> {
            Runnable inner = () -> {
                class Deep { int v() { return field; } }
                System.out.println(new Deep().v());
            };
            inner.run();
        };
    }

    Runnable anonInLambda() {
        return () -> {
            Runnable anonymous = new Runnable() {
                public void run() {
                    class InAnon { int v() { return field; } }
                    System.out.println(new InAnon().v());
                }
            };
            anonymous.run();
        };
    }
}
```

```text
Outer$1:          EnclosingMethod: p.Outer.lambda$lambdaAnon$0
                  this$0:Outer, val$q:I; <init>(Outer,int)
Outer$1InLambda:  EnclosingMethod: p.Outer.lambda$lambdaAnon$0
                  this$0:Outer, val$q:I; <init>(Outer,int)
Outer$1Deep:      EnclosingMethod: p.Outer.lambda$null$1
                  this$0:Outer; <init>(Outer)
Outer$2:          EnclosingMethod: p.Outer.lambda$anonInLambda$3
                  this$0:Outer; <init>(Outer)
Outer$2$1InAnon:  EnclosingMethod: p.Outer$2.run
                  this$1:Outer$2; <init>(Outer$2)
```

另一组初始化器/提升链的实测：

```java
public class Host {
    int field;
    static int sfield;

    Host() {
        Runnable r = () -> {
            class InCtor { int v() { return field; } }
            System.out.println(new InCtor().v());
        };
        r.run();
    }
    {
        Runnable r = () -> {
            class InInit { int v() { return field; } }
            System.out.println(new InInit().v());
        };
        r.run();
    }
    static {
        Runnable r = () -> {
            class InStaticInit { int v() { return sfield; } }
            System.out.println(new InStaticInit().v());
        };
        r.run();
    }
    Runnable fieldLambda = () -> {
        class InField { int v() { return field; } }
        System.out.println(new InField().v());
    };
    void outerLocal() {
        class L {
            void go() {
                Runnable r = () -> {
                    class D { int v() { return field; } }
                    System.out.println(new D().v());
                };
                r.run();
            }
        }
        new L().go();
    }
    void anonNormal() {
        Runnable anon = new Runnable() {
            public void run() {
                Runnable r = () -> {
                    class InAnonLambda { int v() { return field; } }
                    System.out.println(new InAnonLambda().v());
                };
                r.run();
            }
        };
        anon.run();
    }
}
```

```text
Host$1InCtor:        EnclosingMethod: p.Host.lambda$new$0
Host$1InInit:        EnclosingMethod: p.Host.lambda$new$1
Host$1InStaticInit:  EnclosingMethod: p.Host.lambda$static$2
Host$1InField:       EnclosingMethod: p.Host.lambda$new$3
Host$1L$1D:          EnclosingMethod: p.Host$1L.lambda$go$0
                     <init>(Host$1L)
Host$1$1InAnonLambda: EnclosingMethod: p.Host$1.lambda$run$0
                     <init>(Host$1)
```

`Outer$1`/`Outer$1InLambda` 的 `this$0` 都是 `Outer`，不是 lambda；`Outer$1Deep` 的合成方法是 `lambda$null$1`，说明名字不能解码嵌套关系；`Host$1L$1D`/`Host$1$1InAnonLambda` 的构造参数类型分别是 `Host$1L`/`Host$1`，这两个类型在默认路径上会被内联，因此独立类必须触发 §4 的传递提升。
