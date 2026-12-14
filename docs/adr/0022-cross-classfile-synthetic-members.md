# 跨 classfile 合成成员：访问器内联、`$SwitchMap` 还原与其余合成方法

状态：已接受（v0.2 规划，2026-12-11）。本 ADR 落定 [map #41](https://github.com/sodekim/kurisu/issues/41) 的票 [#48](https://github.com/sodekim/kurisu/issues/48)，输入是研究 [#42](../research/classpool.md) §6.4/§8、[ADR 0011](./0011-nested-class-synthetic-members.md)（v0.1 的 `access$`/`$SwitchMap` 拒绝与 `prepare` 过滤）、[ADR 0014](./0014-input-unit-model.md)（输入单元）、[ADR 0015](./0015-output-unit-local-anon.md)（输出单元与形态阶梯）、[ADR 0016](./0016-classpool-read-contract.md)（类池与 `method_code`）、[ADR 0008](./0008-lambda-invokedynamic.md)（lambda）、[ADR 0009](./0009-exception-synchronized-twr.md)（TWR），以及 `temurin-8.0.504+1` 与 `temurin-25.0.5+8.0.LTS --release 8` 的实测。本文只定形状、口径与落点，不实现；产品代码不在本票范围。

不重开：ADR 0014 的输入单元模型、ADR 0015 的输出单元与形态阶梯、ADR 0016 的类池四态与预算、Java 8 / major 52、不自动发现 JDK、单类输入在**未给 `-cp`** 时逐字节保持 v0.1（唯一例外见 [ADR 0023](./0023-inheritance-type-boundary.md) §2 的三元/phi 两支类型不同的形状）。研究 #42 的结论「`$SwitchMap`/`access$` 必须读兄弟类方法体，只有元数据不够」是本文的前提。

v0.1 把 `access$NNN` 调用点与 `$SwitchMap` 引用一律判成方法级 `NestUnresolved`（ADR 0011 §5/§7），`$deserializeLambda$` 丢弃 + `SugarDiverged`（ADR 0008）。v0.2 有了类池与同单元兄弟类，这三类合成成员第一次可以在**保语义**与**可编译**之间选档，而不是只有拒绝。本文把「还原、保留、拒绝」三档钉死，并把 `prepare` 的合成方法过滤从按名字改成引用闭包。

## 事实底座

全部在 `temurin-8.0.504+1`（javac 8）与 `temurin-25.0.5+8.0.LTS --release 8` 上实测；语料规模引用 ADR 0021 的 T2 统计（21,694 个 major-52 类，其中 176 个 `$SwitchMap` 持有者）。

| 形态 | 实测结果 |
| --- | --- |
| `access$` 访问器标志 | `ACC_STATIC` + `ACC_SYNTHETIC`，**包级**（无 `public`/`private`/`protected`）；定义在私有成员所属类 |
| 实例字段读 / 写 | `access$000(Outer)` → `getfield; ireturn`；`access$002(Outer, I)` → `putfield; ireturn`（**返回写入值**） |
| 实例方法 | `access$100(Outer, args)` → `invokespecial Outer.m(args); <ret>`；参数从第 1 个开始原样转发 |
| 静态读 / 写 / 方法 | `access$200()` → `getstatic; ireturn`；`access$202(I)` → `putstatic; ireturn`；`access$300(args)` → `invokestatic; <ret>` |
| 访问器体形状 | 只有参数载入、一条成员访问、返回；无分支、无 try/catch、无第二条调用 |
| 源码声明同名的访问器 | javac 8 报 `方法 access$000(...) 与 ... 中的 compiler-synthesized 方法冲突`：**只要该类合成了任意访问器**，任何用户声明的 `access$NNN` 都被拒——声明 `access$000`、实际只生成 `access$100` 也报错 |
| 改名后的访问器 | `$access$000` 与 javac 生成的 `access$000` 同文件共存，编译通过 |
| `$SwitchMap` 持有者 | 顶层类，`ACC_SUPER` + `ACC_SYNTHETIC`；超类 `java/lang/Object`；**没有 `<init>`**，只有 `$SwitchMap$...` 字段（`ACC_STATIC`/`ACC_FINAL`/`ACC_SYNTHETIC`、`[I`）与 `<clinit>`；`EnclosingMethod` 指向**类**（`method_index == 0`）；`InnerClasses` 自条目 `inner_name_index == 0`、`outer_class_info_index == 0`（按 ADR 0015 §3 会被判成匿名类） |
| 持有者命名与编号 | 编号与匿名类/枚举常量体共用：`Mixed$1` 是匿名类时 holder 是 `Mixed$2`（ADR 0021 的 `E4$3` 同理）；switch 写在成员类 `Top$In` 里，holder 仍按最外层命名（`Top$1`） |
| 持有者 `<clinit>` | `Color.values().length` → `newarray int` → `putstatic map`；每条 `getstatic map; getstatic Color.RED; invokevirtual ordinal; iconst_1; iastore` 单独包在 `try { } catch (NoSuchFieldError) { }` 里 |
| `$deserializeLambda$` | 源码手写该方法 + 可序列化 lambda → javac 8 报同一句 compiler-synthesized 冲突；不写它时 javac 自己生成 `private static Object $deserializeLambda$(SerializedLambda)` |
| `$closeResource` | javac 8 与 JDK 25 `--release 8` 的 major 52 输出都是 0 次；它是 target 9+ 的 TWR 产物 |
| 现状 | 单类输入一个 holder 走 `nest_plan.local_or_anonymous` → `EmitFailed`(5)；`nest` 放行 `access$`、对 `$SwitchMap` 引用直接 `NestUnresolved`；IR-B pass 目前不能失败方法 |

五条事实决定本文：

1. **访问器的原名字在源码里不可用。** 只要宿主仍需要 javac 合成访问器（v0.2 折叠成员类后必然需要），`access$NNN` 就是保留名；「按引用点保留原方法」在 ADR 0015 §7 里写的那条路走不通，必须改名或内联。
2. **写访问器返回写入值，说明它有表达式位置的可能。** 但 v0.1 的 IR-B 没有赋值表达式，`x++` 作值也在范围外；所以只能在「结果被丢弃」时内联。
3. **`$SwitchMap` 持有者是合成的、无源码形态的类**，而且编号会与匿名类/枚举常量体重号。保留它会在重编译时被 javac 重新分配的 `$n` 覆盖或撞名（#56 已实测），所以只能还原或拒绝，不能输出。
4. **`$deserializeLambda$` 只能丢。** javac 会按源码里的可序列化 lambda 重新生成，手写声明是硬冲突。
5. **`$closeResource` 不是 major 52 的形态**，任何处理都只会增加假分支；ADR 0009 的「不认」继续有效。

## 决策

### 1 类分类新增 `SwitchMapHolder`

在 ADR 0015 §3 的局部/匿名分类**之前**先认一类 `SwitchMapHolder`。判定全中才成立：

- 类 flags 含 `ACC_SYNTHETIC`，且不是 interface/enum/annotation；
- 超类是 `java/lang/Object`，无接口；
- 没有 `<init>`，除 `<clinit>` 外没有其它方法；
- 至少一个字段，**所有**字段都是 `ACC_SYNTHETIC`、名字以 `$SwitchMap$` 开头、描述符 `[I`。

javac 还附带 `EnclosingMethod`（类级）与 `InnerClasses` 自条目（`inner_name_index == 0`、`outer_class_info_index == 0`、`static`）；这两项是期望形状，不作判定条件（非 javac 产物可能缺）。该判定先于局部/匿名分类，所以 holder 不会被误判成匿名类、不会进 ADR 0015 的形态阶梯。

处置：

- **留在输入单元索引里**：类池必须能按名读到它（`<clinit>` 是还原的唯一事实源），所以它**不是** ADR 0014 §3 的「跳过条目」，不享受「不入查找表」。
- **不是候选类、不是输出根、永不产出**：根选择跳过它；`prepare`/`emit` 不会看到它；不报逐类诊断；批次汇总不为它单独计数（与折叠进宿主的成员类一样，它不属于 `candidates`/`skipped`/`failed` 任何一栏）。
- **单元里只有 holder 时按空单元处理**：目录/jar 退出 3（ADR 0014 §3/ADR 0017 §2 的列表补上 holder）。
- **单类输入恰好是 holder**：保持 v0.1 行为——`EnclosingMethod` 使其成为 `local_or_anonymous`，`EmitFailed`、退出 5；不新增类级码。

### 2 `access$` 的身份与可内联形状

**身份**：`ACC_SYNTHETIC` + `ACC_STATIC` + 名字以 `access$` 开头。非合成、只是名字像 `access$...` 的方法一律是普通方法（现状 `is_dropped_synthetic` 按名字丢会误删，见 §7）。

**形状**（类池提取器 `AccessorShape`，直接在 `CodeView` 指令流上匹配，不 lift 外部方法）：

```text
形状 := 参数载入* 一条成员访问 返回*
成员访问 := getfield owner.name:desc        // 读实例字段，receiver = arg0
          | putfield owner.name:desc        // 写实例字段，receiver = arg0，value = arg1
          | getstatic owner.name:desc       // 读静态字段
          | putstatic owner.name:desc       // 写静态字段，value = arg0
          | invokevirtual|invokespecial|invokestatic|invokeinterface owner.m(args)
```

要求：没有分支、异常处理器或第二条成员访问；被访问成员的 `owner` == 访问器声明类；实例成员的 receiver 是第 0 个参数，其余参数按序转发；`putfield`/`putstatic` 返回写入值，`get*`/`invoke*` 返回 `desc.ret`。任何一条不满足即「形状不命中」。

### 3 访问器内联：`accessors` pass

条件（全部成立才内联）：

1. `AccessorShape` 命中；
2. 调用方类与访问器定义类属于**同一个输出单元**；
3. 被访问成员的声明类是同一输出单元里的**真实声明**（最外层类、折叠的成员/局部/匿名类，或宿主壳），不是桩；
4. 写访问器（`putfield`/`putstatic`）的调用结果**被丢弃**（语句位置）；读/方法访问器无此限制。

改写：

- 读 → `ExprKind::FieldGet { target: Option<recv>, owner, name, desc, is_static }`；实例字段的 `recv` 是原第 0 个实参（`OuterThis` 或任意表达式，单次求值，不复制）。
- 方法 → `ExprKind::Invoke { kind, owner, name, desc, args }`，`args` 是去掉 receiver 后的原实参。
- 写且结果被丢弃 → `Stmt::Assign { target: LValue::Field { .. }, op: None, value }`。
- 静态变体没有 receiver。

内联后访问器定义通常变成死方法，由 §7 的 `SyntheticPlan` 丢弃；被内联的私有访问在重编译时由 javac 重新合成访问器（名字与编号可能全变），这是允许的，因为访问器名从不出现在源码层。

宿主壳（ADR 0011 §1）算条件 3 的真实声明：内联时把被访问成员补进壳——字段写 `private <desc> <name>;`，方法写 `private <ret> <name>(<params>)` + 占位体；壳因此可能比「输入类直接引用到的成员」多出几个，这正是壳的职责（只保证可编译）。

**单类输入也走类池**：给了 `-cp` 时，单类输入与批次用同一套判据（宿主壳因此能内联、`$SwitchMap` 因此能还原）；没给 `-cp` 时池解析不到任何兄弟类，输出与 v0.1 逐字节相同——「单类输入保持 v0.1」精确成「未给 `-cp` 时不变」，不是「单类输入一律拒绝」。

### 4 内联不可行时的阶梯与改名

| 场景 | 输出 | 诊断 | 退出码 |
| --- | --- | --- | --- |
| 条件全中（§3） | 内联成成员访问 | — | 0 |
| 形状命中但**不能内联**：调用方与声明类在不同输出单元（独立回退类调宿主），或写访问器结果被用在表达式里 | 保留调用 + 改名 helper | `AccessorKept`（warn） | 0（degraded） |
| 形状不命中（非 javac 的复杂访问器体） | 方法占位 | `AccessorUnresolved`（error） | 4 |
| 声明类不在输出（只在 `-cp`、输出里是桩、或该类级失败），或 `method_code` 不是 `Found` | 方法占位 | `AccessorUnresolved`（error） | 4 |

**改名规则**：helper 名 = `$` + 原名（`access$000` → `$access$000`），`static`、包级，体由 `AccessorShape` 直接写成单条成员访问（读 `return recv.f;`、写 `return recv.f = v;`、方法 `return recv.m(args);`）；调用点同步改名。若 owner 自己的源码方法里已有同签名 `$access$000`，按 `$access$001`、`$access$002`… 确定性递增避开，不改名任何用户方法。**绝不**放宽成员可见性换取内联（会改 API 面），**绝不**在源码里保留 `access$NNN`（事实底座第 1 条：javac 直接拒绝）。**类型**的可见性同此口径：独立回退类不能靠把宿主的 `private` 嵌套类型放宽成包级来编译，见 [ADR 0035](./0035-standalone-self-containment.md)。

保留档只在「形状命中」时成立，因为 helper 的体是从形状直接写出来的；形状不命中时没有可写的体，走拒绝而不是保留未反编译的合成方法。

访问器定义没有剩余调用点时丢弃（死合成方法）；`access$` 的 marker 构造器（ADR 0015 §7）不归本 pass。

### 5 `$SwitchMap` 还原：`enum_switch` pass

匹配 selector（IR-B）：

```text
ArrayLoad {
  array: FieldGet { owner: H, name: S, desc: [I, is_static: true },
  index: Invoke { recv: V, owner: E, name: "ordinal", desc: "()I", args: [] }
}
```

`S` 以 `$SwitchMap$` 开头。还原条件：

1. `H` 在类池里是 `Loaded`；`method_code(H, "<clinit>", "()V")` 是 `Found`；
2. `SwitchMapShape`（同样是 `CodeView` 指令流匹配）从 `<clinit>` 析出 `k → (E, C)`：`getstatic H.S; getstatic E.C; invokevirtual ordinal; iconst/bipush/sipush k; iastore`，允许每条赋值各包一层 `try/catch NoSuchFieldError`，允许组间的 `goto`/`astore`/`return`；
3. 每个被用到的 case key（`default` 除外）在映射里**恰好出现一次**，映射到同一个常量；常量互不重复；
4. 每个常量的所属类 == `E`（`ordinal()` 的接收者类型）；
5. 没有 key 0（javac 从 1 开始编号；0 会与「没有映射」混淆）。

命中后：`SwitchCase.keys` 换成 `EnumConst(C)`，`selector` 换成 `V`，`default` 与 fallthrough 原样保留；同一组内的 key 顺序沿用原 `keys` 顺序（确定性），跨组顺序不变。多余的赋值（枚举常量比 switch 多）忽略。还原**不查询枚举类 `E` 的元数据来决定映射**，只用 holder 的 `<clinit>`；`E` 只用于校验常量的所属类。`H` 就是当前类时（非 javac 的自类 map）直接读本类的 `<clinit>`，不查池。

> **实现勘误（v0.2 落地）**：条件 6「`E` 在输出里是 `enum` 形态」要求判定 `E` 打印成 `enum` 还是降级的 `final class`，所以 `enum_switch` 确实要查 `E` 的形态——本次写出的类看 `UnitPlan.simple_enums`，外部类看 `E` 自己的 `ACC_ENUM`。这次查询只回答「能不能打 `case CONST:`」，不参与映射、常量编号或字段顺序；后三件事仍然只来自 holder 的 `<clinit>`。`UnitPlan.simple_enums` 是元数据近似，最终形态由单元级校验在 `local_class` 之后按准备好的声明复核（见 §13 与 `src/emit/CONTRACT.md` §6）。

pass 先扫一遍整棵 body，收集所有对 `$SwitchMap$...` 字段的 `FieldGet`；被还原消费的那些不再成立，剩下的未消费引用一律按 §6 处置：map 的声明类是**本 run 写出的真实类** → 保留 int switch + 字段（`EnumSwitchKept`，degraded）；否则方法级 `EnumSwitchUnresolved`。这条规则覆盖把 map 当普通数组读、传给别的方法、以及放在非 switch 位置——非 switch 位置的引用只要声明类是真实声明就走 kept，不强制拒绝。这样「没还原」永远不会滑成输出数组访问。

### 6 `$SwitchMap` 的失败与 kept 形态

- 还原条件任一条不成立，且 `S` 的声明类是**本 run 写出的真实类**（非 javac 形态，或 holder 判定不成立的自类 map）→ 保留 int switch，字段由 §7 的引用闭包保留，记 `EnumSwitchKept`（warn）、degraded。这是 ADR 0011 §7 对「非 javac 产物把 `$SwitchMap` 定义在输入类自身」的延续。
- 否则（holder 不可读、`<clinit>` 不可读、映射不全/冲突、声明类只在 `-cp` 或是桩）→ 方法级 `EnumSwitchUnresolved`（error，占位体，退出 4）。判定只看「声明类是不是本 run 写出的真实声明」：字段用在非 switch 位置、当作普通数组读或传给别的方法，只要声明类是真实声明就走 kept，不单独拒绝。**绝不**输出 `1.$SwitchMap$...` 这类数组访问，**绝不**输出 holder 类。
- 还原失败时不做半套，也不走 `ordinal()` 近路（那需要枚举类的字段顺序，是另一套事实源）。

> **实现勘误登记于 [#61](https://github.com/sodekim/kurisu/issues/61)**：kept 口径在 v0.2 落地时由早期「非 switch 位置一律 `EnumSwitchUnresolved`」收窄为「只看声明类是否本 run 写出的真实声明」；本节的第二行是实际口径，属显式勘误，不是静默改口。

### 7 合成方法保留：引用闭包与 `SyntheticPlan`

`prepare` 不再按名字丢弃合成方法。规则改成：

1. **身份**：`ACC_SYNTHETIC` 或 `ACC_BRIDGE` **加**已知家族名才进入合成处理；用户写的非合成 `access$...`/`lambda$...` 是普通方法，永不丢弃。
2. **计划**：IR-B 阶段产出一份 `SyntheticPlan`（与 `NestPlan` 同级、随单元传递）：每个 `access$` 方法的处置（内联后丢弃 / 改名保留成 `$access$NNN`）、`$deserializeLambda$` 丢弃、kept 形态要保留的 `$SwitchMap$` 字段、以及各 pass 认领的其它合成成员。`prepare` 只消费计划，不自己猜家族语义。
3. **引用闭包**：声明集合 = 普通成员 + 计划保留的合成成员 + 按引用点保留的字段（`$assertionsDisabled` 维持现状；`$SwitchMap$` 只在计划列出的真实类里保留）。任何保留下来的 body（含 `<clinit>`、嵌套/匿名类 body、字段初始化器）引用本类未声明的成员 → 方法级 `Unrepresentable`（沿用 ADR 0011 §8），绝不输出悬空调用。
4. `$closeResource` 这类不在丢弃家族里的合成方法，被引用就照常声明；没有被引用就与其它死方法一样丢弃。

`lambda$`/bridge/`$values()` 等既有家族的丢弃由各自 ADR 的步骤（ADR 0008/0004/0021）处理，`SyntheticPlan` 只是把它们与本节三个家族放进同一份事实；闭包要求对它们同样成立：任何保留下来的 body 引用到的合成成员，要么在计划里被声明，要么已被对应步骤消除。

### 8 `$deserializeLambda$`

维持 v0.1：丢弃 + `SugarDiverged`（warn）。理由改为事实底座第 4 条——源码声明会与 javac 合成的方法硬冲突，**丢弃是重编译的必要条件**；javac 会按源码里的可序列化 lambda 重新生成它。丢弃的代价是既有序列化流不能往返（重编译后 impl 方法名/哈希变了），诊断继续记录这一点。不新增跨 classfile 逻辑，不改 ADR 0008 的档位。

### 9 `$closeResource`

不识别为 TWR（ADR 0009 的四项判据不变）；major 52 不会出现它（事实底座）。若真遇到（非 javac 产物），按普通 `private static` 方法处理：名字不触发丢弃、被引用就声明、TWR 保持脱糖形态，不加诊断。不为它新增分支。

### 10 诊断、degraded 与退出码

| 码 | stage | 电平 | 退出码 | 场景 |
| --- | --- | --- | --- | --- |
| `AccessorUnresolved` | `Pass` | error | 4 | 访问器形状不命中，或声明类不可用/是桩/类级失败 |
| `EnumSwitchUnresolved` | `Pass` | error | 4 | `$SwitchMap` holder/`<clinit>`/映射不可用或不完整 |
| `AccessorKept` | `Pass` | warn | 0 | 保留访问器调用 + `$access$NNN` helper |
| `EnumSwitchKept` | `Pass` | warn | 0 | 保留 int switch + 自类 map 字段 |

- 全部方法级、按（方法, 码）去重；消息带第一处 `owner.member`。同一方法只记第一条拒绝（见 §11），后面的 pass 不再跑。
- kept 形态计入 ADR 0017 的 `degraded=`（按已写出的类去重；一个类里多处 kept 只算一次），不进失败率分母、不抬高退出码。
- 两个 error 走**占位体**，不新增类级失败码；构造器占位必须保留 `CtorCall`（ADR 0012 §6）。批次里占位不改变 0/6 的判定。
- `SugarDiverged` 的口径不变；`Stage` 不新增枚举值（都落在 `Pass`）。
- T2：四个码进 `diag_codes` 直方图；ADR 0016 的 6 个池码不变，不新增 ratchet 项。

#### 降级阶梯（汇总）

| 形态 | 输出 | 诊断 | 退出码 |
| --- | --- | --- | --- |
| `access$`，同输出单元 + 形状命中 | 内联成 `recv.field` / `recv.method(args)` | — | 0 |
| `access$`，形状命中但跨输出单元或写结果被用 | 调用 + `$access$NNN` helper | `AccessorKept`（warn） | 0（degraded） |
| `access$`，形状不命中 / owner 不可用 / 是桩 | 方法占位 | `AccessorUnresolved`（error） | 4 |
| `$SwitchMap`，holder `<clinit>` 可还原 | `switch (e) { case CONST: ... }` | — | 0 |
| `$SwitchMap`，不可还原但 map 在自类真实声明里 | 保留 int switch + 字段 | `EnumSwitchKept`（warn） | 0（degraded） |
| `$SwitchMap`，holder 不可读 / 映射不全 / 非 switch 位置 | 方法占位 | `EnumSwitchUnresolved`（error） | 4 |
| `SwitchMapHolder` 类本身 | 无输出（非候选、非跳过条目） | — | 0；holder-only 单元 3；单类输入 5 |
| `$deserializeLambda$` | 丢弃，由 javac 重生成 | `SugarDiverged`（warn） | 0 |
| `$closeResource`（若出现） | 普通 `private static` 方法 | — | 0 |

### 11 落点（IR、管线与契约）

**IR-B**（`src/ir/body.rs` / `src/ir/CONTRACT.md`）：

- `SwitchCase.keys: Vec<SwitchKey>`，`SwitchKey = Int(i32) | EnumConst(Arc<str>)`；不新增 `Stmt::EnumSwitch`。`convert` 只产出 `Int`；`enum_switch` 把整组换成 `EnumConst`（同一组内混用两种 key 非法）。不变量从「key 唯一且升序」改成「key 唯一；int 组升序；enum 组按原 key 顺序；一个 switch 只用一种 key」。
- `emit`：enum case 打**简单名**（JLS 只允许 `case RED:`，不能限定）；`dump` 按实测词法：int 组打十进制（`case 7:`），enum 组打常量简单名（`case RED:`）。实现勘误登记于 [#61](https://github.com/sodekim/kurisu/issues/61)：早期本文写的 `i:<n>` 词法未采用，以本条实测词法为准。

**passes**：

- `PassId::ALL` 增加 `Accessors` 与 `EnumSwitch`，位置在 `Coalesce` 之后、`TryResources` 之前（`accessors` 在前）。`local_class` 仍按 ADR 0015 §11 在 passes 之后跑；单元里每个类的 body 各自过一遍 `PassId::ALL`，所以折叠前后的类 body 都会被改写。`CompoundAssign` 仍在最后，`f += 1` 能在访问器内联后继续折叠。
- `passes::pipeline` 增加方法级拒绝通道：某个 pass 返回 `Err(DiagError)` 时停止后续 pass，drive 用现有 `stub_method` 落占位（构造器走 `ctor_stub`）。这是 `passes` 契约的新增，不是新 `Stage`。
- `accessors` 消费 `&dyn Ctx` + `&UnitPlan` + `&mut SyntheticPlan`；`enum_switch` 消费 `&dyn Ctx` + `&mut SyntheticPlan`。`UnitPlan` 由 drive 在根选择后给出：类 → 输出单元、是否真实声明（含宿主壳）、是否 holder。

**类池**（`src/classpool/`）：

- 新增 `is_switch_map_holder(&ClassFile) -> bool`、`AccessorShape::decode(&CodeView) -> Option<AccessorShape>`、`SwitchMapShape::decode(&CodeView) -> Option<BTreeMap<i32, (ClassRef, Arc<str>)>>`。
- 跨类方法体只经 `method_code` 取 `CodeView`，**不**把外部方法 lift 成 IR-A：类池的「元数据 + 按需 code」边界不变。
- `SyntheticPlan` 放 `model`（与 `NestPlan` 同层），由根选择与 passes 填充、`prepare` 消费；`prepare(class, nest, synth, bodies)` 多一个参数。

**drive**：

- 根选择把 holder 排除出候选；单类 holder 输入沿用 `EmitFailed`；`candidates` 不含 holder。
- `nest` 不再拒绝 `$SwitchMap`/`access$` 引用（v0.1 的 `reject_unresolved_refs` 分支删除）：这两类引用现在合法，由两个 pass 决定还原、保留还是拒绝；只有「引用未被消费」才出方法级 error。
- pass 拒绝 → 占位 + 诊断（§10）；占位后不再跑后续 pass。
- `access$` helper 的改名与丢弃写回 `SyntheticPlan`，`prepare` 据此产出声明名。

**文档**：`src/emit/CONTRACT.md` §3.1/§3.4 与 `src/ir/CONTRACT.md` §5 的落点随实现票更新；本票只写 ADR 与 GLOSSARY。

### 12 与既有 ADR 的关系

- **ADR 0011 §5**：单类输入下 `access$` 一律拒绝的规则，由本文 §3/§4 取代；§4「不读宿主 classfile」在 v0.2 已由 ADR 0015/0016 放开。ADR 0011 的 `this$k`、宿主壳、合成字段引用点规则继续有效。
- **ADR 0011 §7**：`$SwitchMap` 在输入类自身时的保留规则，由本文 §6 的 `EnumSwitchKept` 形态承接；holder 不再走 `NestUnresolved`。
- **ADR 0015 §7/§11**：「保留调用与定义」改为本文 §4 的**改名 helper**——原文书写的原名字在源码里不可编译（事实底座）。
- **ADR 0014 §3/§9**：holder 不是「跳过条目」而是索引内的非根类；空单元列表补 holder。
- **ADR 0016 §9**：原文留给 #48 的 `Sibling...` 码定名为 `AccessorUnresolved`/`EnumSwitchUnresolved`，另加两个 kept warn；`method_code` 的消费方式（CodeView 匹配）写入本文 §11。
- **ADR 0017**：`degraded=` 的口径扩展到 kept 形态；`skipped=` 不含 holder。
- **ADR 0008**：`$deserializeLambda$` 的丢弃理由更新（事实底座第 4 条），档位不变。
- **ADR 0009**：`$closeResource` 的「不认」不变；本文只补「若出现按普通方法处理」。

### 13 验证

T1 golden 至少覆盖：

- `access$`：读/写/实例方法/静态字段读/静态字段写/静态方法、带参数的方法、成员类折叠后内联、`f += 1` 折叠、lambda body 里的访问器、独立回退类的 kept + `$access$NNN`、宿主壳内联后壳里补出的字段与方法桩、形状不命中时的占位、owner 不可用时的占位。
- `$SwitchMap`：单 enum / 多 enum / switch 在成员类里 / 带 `default` / 同一 holder 多张 map / `<clinit>` 的 try-catch、holder 不产出、holder 作单类输入（5）、holder-only 单元（3）、非 javac 自类 map 的 kept、holder 缺失/映射不全的占位、非 switch 位置的 map 引用。
- `$deserializeLambda$` + 可序列化 lambda；名字像 `$closeResource` 的普通方法；用户自己写的非合成 `access$...` 方法不被丢弃。
- 顺序与确定性：enum case 顺序、`degraded=` 计数、诊断按方法排序。

T0 加跨 classfile fixture（整树 javac 8 重编译 + trace 一致）；T1/T2 harness 归 [#51](https://github.com/sodekim/kurisu/issues/51)/[#52](https://github.com/sodekim/kurisu/issues/52)/[#53](https://github.com/sodekim/kurisu/issues/53)。T2 预期：`NestUnresolved` 的 `access$`/`$SwitchMap` 计数归零，两个新 error 从低基数起步，两个 kept warn 出现；176 个 holder 不再产生候选/输出。

## 考虑过的选项

- **源码里保留 `access$NNN` 原名。** 被拒。javac 8 对保留名硬报错（F2），重编译门直接破。
- **放宽私有成员为包级再内联。** 被拒。改 API 面，且与 ADR 0015「不改可见性/不改名字」一致。
- **一律拒绝，不做保留档。** 被拒。v0.2 的方法占位目标 <3%，而访问器是 T2 里成片的形态；保留档能保住语义。
- **把 holder 类当普通类输出。** 被拒。编号与 javac 重新分配的 `$n` 冲突（#56），且源码形态不存在。
- **缺映射时用枚举字段顺序推 `ordinal()` 近路。** 被拒。换事实源、不是同一份证据，且输出仍不是源码糖。
- **部分还原（能映射几个算几个）。** 被拒。半套 switch 会静默改分支，ADR 0009 的「不认半套」同理。
- **把外部方法 lift 成 IR-A 再做形状匹配。** 被拒。类池只承诺 `CodeView`；为两个提取器引入外部 IR 会扩大内存与预算面。
- **pass 直接改 `prepare` 的输出名。** 被拒。声明名必须在 `prepare` 之前定；`SyntheticPlan` 是显式、可检查的事实。
- **恢复 `$deserializeLambda$`。** 被拒。手写声明是硬冲突（F4）。
- **把 `$closeResource` 认成 TWR。** 被拒。major 52 不会产生它（F5），只会增加假分支与测试面。

## 后果

- 输出里不再出现 `access$NNN` 调用或 `$SwitchMap$...` 数组访问（保留档除外，且 helper 名是 `$access$NNN`）；访问器与 holder 不再是类级失败的来源。
- 类分类多一种 `SwitchMapHolder`；176 个语料 holder 从「候选」变成索引内非根类。
- `Stmt::Switch` 的 key 类型加宽，`convert`/`emit`/`dump`/pass 测试跟着改；`passes::pipeline` 多一条失败通道。
- `prepare` 的合成过滤从名字改成「计划 + 引用闭包」，`SyntheticPlan`/`UnitPlan` 成为新的中间契约。
- 诊断面新增 4 个码（2 error、2 warn），T2 的 `diag_codes` 与 `degraded=` 统计扩展；退出码矩阵不变。
- 文档修订：ADR 0011 §5/§7、ADR 0014 §3/§9、ADR 0015 §7/§11、ADR 0016 §9、ADR 0017、ADR 0008 各加一条 v0.2 修订注记；GLOSSARY 新增/修订 5 条。

## 来源

- map #41、票 #48；研究 #42 [`docs/research/classpool.md`](../research/classpool.md) §6.4/§8；ADR [0008](./0008-lambda-invokedynamic.md)、[0009](./0009-exception-synchronized-twr.md)、[0011](./0011-nested-class-synthetic-members.md)、[0014](./0014-input-unit-model.md)、[0015](./0015-output-unit-local-anon.md)、[0016](./0016-classpool-read-contract.md)、[0017](./0017-multi-class-error-isolation.md)、[0021](./0021-enum-constant-body.md)。
- 票 [#56](https://github.com/sodekim/kurisu/issues/56)（`access$` 保留与 javac 合成访问器冲突、`$SwitchMap` 合成类需在输出单元层吞掉）、[#58](https://github.com/sodekim/kurisu/issues/58)（holder 编号与 T2 计数）。
- `src/emit/CONTRACT.md` §3.1/§3.4；`src/ir/CONTRACT.md` §5；`src/model/nest_plan.rs`；`src/emit/mod.rs`；`src/drive.rs`；`src/passes/mod.rs`。
- 实测：`temurin-8.0.504+1` 的 `javac`/`javap`，`temurin-25.0.5+8.0.LTS --release 8`。
