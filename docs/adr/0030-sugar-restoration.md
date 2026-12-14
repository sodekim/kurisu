# 四项糖的还原形态与失败口径

状态：已接受（v0.3 规划，2026-12-14）。本 ADR 落定 [map #73](https://github.com/sodekim/kurisu/issues/73) 的票 [#88](https://github.com/sodekim/kurisu/issues/88)，输入是研究 [#77](https://github.com/sodekim/kurisu/issues/77)（[`docs/research/v03-sugar.md`](../research/v03-sugar.md)，分支 `research/v03-sugar`，不合并）、ADR [0005](./0005-method-budgets.md)/[0009](./0009-exception-synchronized-twr.md)/[0016](./0016-classpool-read-contract.md)/[0022](./0022-cross-classfile-synthetic-members.md)/[0023](./0023-inheritance-type-boundary.md) 与 v0.2 规格 §5.6/§12.1。本文只定四项糖（String switch、`assert`、TWR 多资源、`@Override`）各自的识别判据、输出形态、失败口径、优先级与落点，**不实现**。多资源折叠的不变量补进 ADR 0009；`@Override` 的继承面与只读按名查询补进 ADR 0023 §9.1 与 ADR 0016 §5。

> **编号**：0029–0036 已由规格票 [#90](https://github.com/sodekim/kurisu/issues/90) 定稿，本 ADR 占 0030，无重编。

## 背景

v0.2 把四项糖明确留在之后（规格 §12.1 的「表达式/糖（输出保真主动清单）」与「类型」两行）。v0.3 的主题是「输出可信」，四项里只有一项在修现存编译错：

- **TWR 多资源**是唯一「不做就不对」的糖。现状是内层折成 `try (r2 = …)`、外层留脱糖，收尾语句仍在读已经离开作用域的 `r2`；把整棵输出树交给 javac 8，19 条错误全部来自这一个形态（研究 §3.5；另有 1 条 `<clinit>` 尾部 `return;` 与之无关）。这不是缺糖，是**半折**——ADR 0009 明令禁止的形态。
- **`assert`** 是唯一「认一半就硬错」的糖：javac 8 把 `$assertionsDisabled` 当 compiler-synthesized 名字，同一编译单元里既有 `assert` 又自己声明这个字段就是硬错；反过来只删字段不删语句是悬空引用（研究 §2.3，Procyon 的 `A3` 输出就是这条的现成反例）。
- **String switch** 与 **`@Override`** 不修任何现存编译错：脱糖形态（`switch (t)` / 完整的 `if (!d && …) throw`）是 javac 自己产出的，可编译且语义等价。
- `@Override` 的保留策略是 `RetentionPolicy.SOURCE`，classfile 里没有 `java/lang/Override`；它只能从继承关系**合成**，而这条判定正落在 ADR 0023 §9 排除的「成员重解析」邻域。

## 决策

### 0 统一口径：识别不到就保持脱糖，绝不半折

四项共用一条：**只有当识别判据全部成立、且输出形态能完整表达时才还原；任一判据不成立就整段（或整类）保持 javac 的脱糖形态**。脱糖形态本身可编译、语义等价，所以「不做」不等于「不可信」；真正不可信的是半折——把一个源码构造折了一半，剩下的语句还引用被折掉的局部。

- 不输出部分还原：不换 selector 却留着 `hashCode()` 那一层 switch；不还原语句却留着 `$assertionsDisabled` 字段（两个方向都是硬错）；不折外层却折内层让收尾语句越界。
- 失败一律静默：**不新增 `DiagCode`、不刷 warn、不进 `degraded`、不抬高退出码**。`SugarDiverged` 的既有语义是「输出与源码有可观察偏差」，而脱糖形态就是 javac 的产物，不是偏差；记成 degraded 会稀释 ADR 0017 的 `degraded=` 口径。仍在 `PassId::ALL` 里的两项（TWR、String switch）只记 `PassStats.rewritten`/`skipped`；`assert` 与 `@Override` 不是 pass，量化交给 T2 直方图（#89），不新增 `PassReport` 字段。

### 1 优先级与「做」的定义

四项**全部进 v0.3**；P0–P3 只是施工顺序与里程碑排序，不是裁剪开关：

| 优先级 | 糖 | 修不修编译错 | 改动面 |
| --- | --- | --- | --- |
| P0 | TWR 多资源 | ✅ 19 条 | 无 IR 改动；`try_resources` 的折叠不变量与资源合并（ADR 0009 修订） |
| P1 | `assert` | 部分（消掉裸奔字段与 `<clinit>` 尾巴） | `Stmt::Assert` + 类级步骤（pass 链后、`prepare` 前） |
| P2 | String switch | ❌ | `SwitchKey::Str` + 新 pass `string_switch` |
| P3 | `@Override` | ❌ | `MethodDecl` 布尔 + 继承面只读按名查询（ADR 0023 §9.1 / 0016 §5） |

「做」的定义是**识别并还原**：判据齐才产生糖，否则保持脱糖（§0），并为每项配一组 T0 正负例（§8）。「识别出来、记一条 degraded、保持脱糖」是 v0.2 的现状，不算做过。

### 2 String switch

**字节码形态**（javac 8，实测）：`S x = s; int t = -1; switch (x.hashCode()) { case h: if (x.equals("k")) t = k; } switch (t)`。第一层可能是 `lookupswitch`（hash 不连续）也可能是 `tableswitch`（例如 `"x"/"y"/"z"` 的 120/121/122）；碰撞的多个字符串写进同一个 `case h` 的 `equals` 链，链序与源码顺序相反。

**识别判据**（全部成立）：

1. 一段连续的 prelude：`decl S = <selector>`、`decl M = -1`、别名链、第一层 `switch`，且第一层的 selector 是 `Invoke { owner: java/lang/String, name: hashCode, 无参, 返回 int }`，接收者是 `Local(S)`；
2. 第二层 `switch` 的 selector 与 `S` 是**同一个局部**（只接受 `Local`，不接受任意表达式——javac 一定先把 selector 物化进局部，所以换回 `S` 不会二次求值）；
3. 第一层每个 `SwitchCase` 的 body 只做「`S.equals(字面量) → 把常量编号写进 intermed`」，允许碰撞链与两种极性（`if (eq) { … }` / `if (!eq) break;`）；
4. 第二层每个**真实** case key 都在编号映射里；`default` 不需要映射。

命中后：第二层 selector 换成 `Local(S)`；每个 `SwitchKey::Int(k)` 换成 `SwitchKey::Str`，一个 `k` 可展开成多个 label、按 `k` 升序（= 源码顺序）；删掉 prelude 与第一层 `switch`；`default` 与 `falls_through` 原样复用。

**边界**：

- `tableswitch` 的填充 key（映射里没有、目标又是 `default`）删掉，不报错；
- 真实 case 缺映射 → **整段不折**，留脱糖（不输出半张表）；
- selector 不是 `Local` → 不折；
- `default-only` / 空 switch（`hashCode(); pop; switch (-1) {}`）→ **不还原**，留脱糖；只有 CFR 会还原它，收益仅是保真度；
- 第一层 case 体里出现别的东西（非 `equals` 测试、非编号写入）→ 不折。

**IR/emit**：`SwitchKey::Str(Arc<str>)` 进 IR-B；`source_text()` 返回带引号转义的字面量，emit 的 `case "…":` 与 dump 同形。`SwitchCase.keys` 的不变量从「int 组升序」扩成「int 组升序 / `EnumConst` 组保原序 / `Str` 组保源码顺序」，一个 switch 仍只用一种 key kind。糖逻辑在 pass 里，emit 只打印——不在 render 里把 int key 换成字符串。

### 3 `assert`

**类级原子**。识别单元是**一个 classfile**：它自己的 `<clinit>` 加上该类要打印的全部 body（含同一个 classfile 里的 `lambda$` 宿主方法体）；成员/局部/匿名类各有自己的字段，各算各的。任一读点不可识别、或字段初始化形态不可证，**整类**不还原——语言层面不存在「方法级部分还原」，见背景。

**识别判据**（全部成立）：

1. **字段身份**：本类声明 `static final boolean $assertionsDisabled`，且 `<clinit>` 里存在形态可证的 `putstatic`——`Class.desiredAssertionStatus()` 的真/假两分支写入该字段。名字与形态都查，**形态是主判据**；
2. **读点覆盖**：本类每一个对该字段的读点都落在可识别 guard 里；
3. **guard 形状**：在 pass 链跑完之后（`short_circuit` 已把 `&&`/`||` 折回单个谓词），guard 是「条件里含该字段读的 `If`」，失败分支（then 或 else，看极性）**恰为**一条 `Throw(new AssertionError(0 或 1 个实参))`；
4. **条件可整体重构**：剥掉 guard 的那一层与 0–2 层 `!` 之后能还原成一个正谓词；做不到 → 整类不命中（Procyon 把 `assert a>0 || b>0` 化成 `assert b>0`，就是「尽量还原」的下场）；
5. **detail 可证**：`AssertionError` 的 0 或 1 个实参按原静态类型直接打印（`()V`/`(Object)V`/`(I)V`/`(J)V`/`(F)V`/`(D)V`/`(C)V`/`(Z)V` 八个重载），不包 `Object`；实参的求值类型不在这八个重载里 → 不命中。

不认的形态：CFR 的「正常路径先走」专门形态（在 IR-B 上退化成同一个 `If`，不需要单独匹配）、前置条件式 assert、被搬进循环测试的畸形样本。

**落点：不是 `PassId`，是类级步骤。** 放在 `decompile_methods` 内、全部方法的 pass 链之后、`prepare` 与 `--dump=body` 投影之前；一次遍历里同时做「整类判定 → 把 guard 换成 `Stmt::Assert` → 删掉 `<clinit>` 里的 `putstatic`」，原子性由构造保证。字段本身**不用单独删**：读点全消失后，`prepare` 的规则 A（合成字段「有引用点才保留」）自然丢弃它，也不新增 `SyntheticPlan` 指令。于是 `--dump=body` 能看到 `assert`，而 `--dump-after` 的合法值不变。

`Stmt::Assert { cond, detail: Option<Expr> }` 是新 IR 变体，emit 打 `assert c;` / `assert c : d;`。不让 emit 认 `If + Throw` 的模式：那会把糖逻辑塞进 render，而且 `assert` 是唯一没有 else 的语句。`assert false` 是合法命中（条件为常量假）。

与 #83 的边界：assert 步骤必须跑在 `inits` / 静态初始化折叠**之前**，否则 `$assertionsDisabled` 的 store 会被折成字段初值；`<clinit>` 尾部 `return;` 的既有缺陷（研究 §8.5）归 #83，不由本 ADR 修。

### 4 TWR 多资源

**半折判据用「读点闭包」，不用「层间全有或全无」。** 每次折叠前证明：被折掉的资源局部与 primary 局部，在折叠段之外**没有任何读取点**（含该层 `catches`/`finally_`、外层 `Seq` 的剩余语句、外层 body 的收尾）；成立才折，否则该层保持脱糖。

**相邻层合并成一条 header**：折出 `Try { resources: [r1], body: B }` 后，若 `B` 恰为 `Try { resources: rs, catches: [], finally_: None }`（可隔一层单元素 `Seq`），则 `resources.extend(rs)`、`body = 内层 body`，递归到不动点，产出 `try (r1; r2) { … }`。内层带 catch/finally、或 body 不是恰好那个 `Try` 时不合并，保留嵌套（合法源码，语义等价）。

**拒绝形态**（静默落脱糖，只记 `skipped`）：资源局部在折叠段外有读点；某层 close stub 不满足 ADR 0009 的 A/B 路径匹配；资源局部在 header 之外还有定义；`try` body 不是恰好内层 `Try`（不合并）；`$closeResource` 调用（继续按 ADR 0022 §9 当普通 `private static` 方法，不认成 TWR）。**不加 `AutoCloseable` 的继承查询**：形态命中意味着 javac 当年已经证明过资源类型；加了会把 TWR 从形状判定拖进成员/继承解析，与 ADR 0023 §9 的口径打架。

不变量与合并规则落在 ADR 0009 的「多资源折叠」小节（本票修订）。

### 5 `@Override`

**判定是「祖先里有没有一个方法与该签名构成 override」，既不是读注解，也不是成员重解析**：命中只产生一个布尔给注解，不改变任何表达式、类型或调用目标。

**判定条件**（全部成立，三态 `Yes`/`No`/`Unknown`）：

1. 声明类不是 `interface`（接口里一律不打：少打但合法，省掉 Java 6/8 的接口差异与 `Object` 方法重声明）；
2. 不是 `<init>`/`<clinit>`，不是 `static`，不是 `private`；
3. 祖先（`super_class`/`interfaces` 的传递闭包，含跨单元）里存在同名方法，且该方法不是 `static`/`private`/`final`；
4. 该祖先方法对声明类可见：`public`，或同包，或 `protected` 且声明类是祖先的子类；
5. 描述符精确相等，**或**参数描述符逐位相等且「声明类的返回类型 → 祖先的返回类型」为 `Verdict::Yes`（协变返回）；
6. 任一祖先 `Unresolved`/截断/成环 → 只降级为 `Unknown`，**不打**；`No` 与 `Unknown` 都静默漏打。

bridge 方法在 v0.2 本就被丢弃（`SyntheticFamily::Bridge`），所以「带注解的 bridge」这个硬错面自动消失。协变返回与泛型替换需要一条**只读的按名枚举**祖先成员能力（ADR 0016 §5 修订）；否则只能做描述符精确相等，漏掉研究判定矩阵里约四分之一的行。

**落点**：判定在 `decompile_methods` 里（那里有 `Ctx`/`TypeHierarchy`）算出 `MethodId → bool`，随 `MethodOutcome` 交给 `prepare` 写 `MethodDecl.override_annotation`；`render_method`、`method_signature`、`method_signature_fallback` 共用一处打印，单独一行 `@Override` 放在修饰符之前。只打这一种注解，不引入注解输出框架。预算沿用 `HierarchyWalker` 的节点上限（不新增 `Budget` 字段），结果按（声明类, 名字, 参数描述符）缓存。

继承面边界与 ADR 0023 §9 的窄化修订见该 ADR（本票修订）。

**v0.3 实施期收紧（code-review 记录）**：`@Override` 判定目前只认同输出单元或 classpath 上可证的祖先、声明方法自身的泛型签名不含类型变量、并跳过 `@interface` 祖先；因此跨交付单元与泛型方法的 override 会漏打（保守，不误打）。原因是最初按 §5 完整规则落地时，编译门出现 234 条 `method.does.not.override.superclass`（`jdk8_rt` +142、`guava` +92），而错打 `@Override` 不可接受，故实现期收紧。这是记录下来的实现限制，不是规格已承诺的完整跨单元查询。

### 6 pass 顺序与落点

- `PassId::ALL` 14 → 15：`Coalesce → StringSwitch → Accessors → EnumSwitch → TryResources → Finally → Synchronized → Names → NewObject → ShortCircuit → Ternary → StringConcat → LoopForm → ArrayInit → CompoundAssign`。`string_switch` 必须早于 `Names`（它要吃掉 `decl M = -1`、别名链这些合成变量），紧跟在 `Coalesce` 之后（先让 `coalesce` 收过一次冗余副本）。
- `assert` 与 `@Override` 都不是 pass：前者是 `decompile_methods` 内的类级步骤（pass 链后、`prepare`/dump 投影前），后者是 `prepare` 前的判定加 `MethodDecl` 布尔。`--dump-after` 的合法值只多一个 `string_switch`；`PassReport.passes` 的顺序会变，相关快照随 #89 重签。
- `PassId` 是名字索引，`--dump-after` 的既有取值不受插入影响。

### 7 契约同步

| 面 | 内容 |
| --- | --- |
| `src/ir/CONTRACT.md` | §5.1 `SwitchKey::Str` 与 `keys` 不变量（int 升序 / `EnumConst` 保序 / `Str` 保源码顺序）；`Stmt::Assert` 的节点与 dump 词法；pass 注册表加 `string_switch` |
| `src/emit/CONTRACT.md` | 语句表加 `case "…":`、`assert c;` / `assert c : d;`；删掉 `:301`「String switch 由糖降级为 `equals` 链，不进入 `Stmt::Switch`」；补一句「assert 的字段丢弃由规则 A 自然完成，不由 `prepare` 特判」 |
| ADR 0009 | 多资源折叠的三条不变量（本票修订） |
| ADR 0016 §5 | `Ctx` 追加只读按名枚举祖先成员（本票修订） |
| ADR 0023 §9 | `@Override` 由 ❌ 改「✅ 仅存在性查询」，并加划界（本票修订） |

### 8 验证清单

T0/T1 用例与重签归 #89，本 ADR 把判据钉死：

- **String switch**：return 型 case、hash 碰撞（`"Aa"`/`"BB"`）、fallthrough、`default` 前置/后置、字段/数组元素 selector；`default-only` 作负例（必须保持脱糖）。
- **`assert`**：无 detail / 带 detail / `assert false`；构造器、`<clinit>`（两条）、循环体；`&&`、`||`；八种 detail 类型；成员类、局部类、lambda 体各一份字段；`X1`（源码自己声明 `$assertionsDisabled` 又与 `assert` 同文件）作负例。
- **TWR 多资源**：单/双/三资源、多资源 + catch、+ finally、+ catch & finally、嵌套、自定义 `AutoCloseable`、`$closeResource` 负例；「内层折了外层没折」的半折形态必须不再出现。
- **`@Override`**：实现接口方法、抽象类重声明接口方法、重写 `Object` 方法（直接 `extends Object`）、协变返回、泛型替换、raw 接口、package-private 重写、`protected Object.clone`；负例：同名但非重写、没有超类声明、接口里重声明 `Object` 方法（按本 ADR 漏打，但仍须可编译）。

## 考虑过的选项

- **只做 P0/P1（TWR、assert），String switch 与 `@Override` 留 v0.4**：被拒。map #73 的 Notes 已把四项纳入 v0.3；目的地是「可直接照图施工的规格」，把它们推走会让 `@Override` 与 ADR 0023 §9 的冲突失去收口机会。
- **String switch 在 emit 层替换 key**：被拒。pass 决定形状、emit 只打印；把糖逻辑塞进 render 会让 `--dump=body` 看不到真相。
- **`assert` 复用 `If + Throw`、由 emit 认模式**：被拒。模式匹配脆，且 `assert` 没有 else 形态。
- **`assert` 做方法级部分还原并保留字段**：语言层面不可行（硬错），不是可选项。
- **`assert` 做成 `PassId`**：被拒。pass 只拿 `&mut Body`（`src/passes/mod.rs:95-131`），原子性要求「整类判定在改写之前」，只有类级步骤能保证；代价是 `--dump-after` 看不到它，但 `--dump=body` 看得到。
- **`@Override` 只做描述符精确相等（Vineflower 口径）**：被拒。漏掉协变返回与泛型替换后约四分之一的合法情形，而这些在语料里常见（`getName()` 之类）。
- **`@Override` 走完整成员解析/重绑定**：被拒。越 ADR 0002/0023 的界；本项只需要一个布尔。
- **多资源折叠按「层间全有或全无」**：被拒。会放弃可折的形态；读点闭包更精确，也正是那 19 条错误的实际判据。
- **失败记 `SugarDiverged` 或 degraded**：被拒。脱糖不是偏差，记它会稀释 `degraded=` 口径；量化归 T2 直方图。
- **认 `$closeResource`**：被拒（沿用 ADR 0022 §9）。major 52 没有它，认它只增加假分支与测试面。

## 后果

- `src/ir/body.rs` 新增 `SwitchKey::Str` 与 `Stmt::Assert`，`SwitchCase.keys` 的不变量扩一条；`convert`/`emit`/`dump`/pass 的 walk 跟着改。
- `src/passes/` 新增 `string_switch`（`PassId::ALL` 变 15 个），`try_resources` 改折叠与合并；`src/drive.rs` 增类级 assert 步骤并算 `@Override` 布尔；`src/hierarchy.rs` 增祖先成员存在性查询；`src/model/ctx.rs` 与 `src/classpool/mod.rs` 增只读按名枚举。
- 诊断面不变：不新增 `DiagCode`，退出码矩阵不变，`degraded=` 口径不变。
- T2 预期：TWR 那 19 条编译错归零；有 `assert` 的类不再输出 `$assertionsDisabled` 字段；String switch 与 `@Override` 是纯保真，不改变可编译性门。
- 文档修订：ADR 0009、0016 §5、0023 §9；v0.3 规格新增「糖还原」章并从 §12.1 删掉对应条目（规格本体归后续票）。

## 来源

- map #73、票 #88；研究 #77 [`docs/research/v03-sugar.md`](../research/v03-sugar.md)（分支 `research/v03-sugar`，不合并）。
- ADR [0005](./0005-method-budgets.md)、[0009](./0009-exception-synchronized-twr.md)、[0016](./0016-classpool-read-contract.md)、[0017](./0017-multi-class-error-isolation.md)、[0022](./0022-cross-classfile-synthetic-members.md)、[0023](./0023-inheritance-type-boundary.md)；v0.2 规格 §5.6/§12.1。
- 代码：`src/passes/mod.rs`、`src/passes/try_resources.rs`、`src/ir/body.rs`、`src/ir/unit.rs`、`src/emit/render.rs`、`src/hierarchy.rs`、`src/model/ctx.rs`、`src/drive.rs`。
- 实测：`temurin-8.0.504+1` 的 `javac`/`javap`，`temurin-25.0.5+8.0.LTS --release 8`；CFR 0.152 / Vineflower 1.12.0 / Procyon 0.6.0 的行为矩阵见研究 §1.6/§2.6/§3.4/§4.3。
