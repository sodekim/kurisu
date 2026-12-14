# 四项糖的还原：String switch、`assert`、TWR 多资源与 `@Override`

> 对应 wayfinder 研究票 [#77](https://github.com/sodekim/kurisu/issues/77)。范围：CFR / Vineflower / Procyon 如何识别并还原 `switch (String)`、`assert`、多资源 try-with-resources 与 `@Override`；结尾给出 kurisu v0.3 在 `passes` / `emit` 面上的落点、失败口径与优先级建议。研究只读源码、官方文档与本地实验，**不复制参考实现代码**；算法描述用自然语言与伪代码重写。
>
> 依据：三份源码的固定快照（§0.1）+ javac 8 / JDK 25 的本地实测（§0.3）。每条事实在句末给出 primary source；参考实现的行为用「源码位置」「实验编号」两种证据分开标注，实验只用来确认源码路径在真实 fixture 上的表现，不替代源码结论。

## 结论

1. **String switch 的识别锚点是「三个表达式指向同一个值」。** javac 8 把 `switch (s)` 展开成 `S x = s; int t = -1; switch (x.hashCode()) { case h: if (x.equals("k")) t = k; } switch (t)`：第一层 switch 的 `hashCode()` 接收者、case 体里 `equals` 的接收者、以及第二层 switch 要换回去的 selector 必须是同一个局部值。三家都用这一条做第一判据（CFR `SwitchStringRewriter.java:273-280` 的 `isLVOk`、Vineflower `SwitchHelper.java:904-1010` 的 `isValid` 比对 `firstHeadValInvoc.getInstance()`、Procyon `StringSwitchRewriterTransform.java:183-186` 的 `hashCode` 声明类型检查加 `:227-231` 的 selector 同一性）。javac 8 一定先把 selector 存进局部（实测 §8.1），所以还原不会引入二次求值。
2. **`default` 与 fallthrough 是免费得到的。** 还原只换「第二层 switch 的 selector 与 case key」，case 体原样复用；`default` 是第二层 switch 自己的 default，fallthrough 由 `falls_through` 承载。三家都不额外处理这两件事（CFR `SwitchStringRewriter.java:217-270`、Vineflower `SwitchHelper.java:219-241`、Procyon `StringSwitchRewriterTransform.java:270-300`）。实测：`fall` fixture 三家都原样产出 `case "x": …; case "y": … case "z": …`。
3. **hash 碰撞不是一个 key，而是一组 key。** javac 把碰撞的多个字符串写进同一个 `case h` 里的 `equals` 链；三家的映射都是 `hash → List<String>`，同一个 `k` 输出多个 `case "…":` label（CFR `validatedHashes`、Vineflower `caseMap`、Procyon `tableInputMap`）。实测 `"Aa"`/`"BB"`（hash 都是 2112）三家都产出 `case "Aa": case "BB":`。
4. **default-only 的空 switch 三家不一致，而且只有一家真正还原。** `switch (s) { default: … }` 编译成 `s.hashCode(); pop; switch (-1) {}`（无 case 的 switch）。CFR 专门有 `rewriteEmpty` 把它变成 `switch (s) { default: }`；Vineflower 不认、留脱糖；Procyon 删掉 switch 只留 `s.hashCode();`（保留 NPE 语义）。三份输出都可编译。
5. **`assert` 的还原必须成对：还原语句就要删掉 `$assertionsDisabled` 字段和 `<clinit>` 里那条 store。** javac 8 把 `$assertionsDisabled` 当 compiler-synthesized 名字；只要同一编译单元里还有 `assert`，源码自己声明这个名字就**硬错**（实测 `X1`：`the symbol $assertionsDisabled conflicts with a compiler-synthesized symbol in X1`）。这是四项糖里唯一一条「还原不成对就编译不过」的耦合。
6. **`assert` 的形态远不止一种 `if`。** 至少五个面：`!disabled && cond` + `throw`、`!(disabled || cond)`（De Morgan）、`if (!disabled) { if (cond) throw }`、`if (disabled || cond) { <正常收尾> } throw`（`assert` 后面还有返回值的形态）、`if (!disabled) throw`（`assert false`）。`&&`/`||` 条件编译成分支链而不是单个条件；detail 走 `AssertionError` 的 8 个重载（`Object`/`int`/`long`/`float`/`double`/`char`/`boolean`，实测 §8.2）。三家都能覆盖前四类；**Procyon 对 `||` 条件会把条件改错**（`assert a > 0 || b > 0` → `assert b > 0`，实测 §8.2），这正是「宁可拒绝，不可输出错糖」的反例。
7. **多资源 TWR 在字节码里是嵌套 try，`try (a; b)` 是折叠后的合成结果。** javac 8 每个资源一层 try，最内层先 close（`T1.two` 实测）；三条实现路线都是「先折单资源，再把内层无 catch/finally 的 try 并进外层资源列表」（CFR `TryResourcesCollapser.combineTryResources`、Vineflower `TryHelper.mergeTry`、Procyon 在 AST 上直接合）。CFR 与 Vineflower 在这个组合上都实测出过问题：CFR 在「多资源 + catch」「多资源 + finally」直接 `ConfusedCFRException`，Vineflower 在「多资源 + finally + return」「嵌套 TWR」「自定义 AutoCloseable」上**丢资源**（语义错，仍可编译）。
8. **`$closeResource` 不属于 major 52。** javac 8 与 JDK 25 `--release 8` 都不产出它；它只来自 javac 9/10 的 `Lower`，触发条件是**整个类**里 close 点数 ≥ 4（`USE_CLOSE_RESOURCE_METHOD_THRESHOLD`），形态是 `private static synthetic void $closeResource(Throwable, AutoCloseable)` + 调用点 `$closeResource(primary, r)`（jdk10u `Lower.java:118/1635-1677`）。而且 `$closeResource` 在 javac 8 里**不是保留名**（实测 `X2` 声明并调用它可以编译），所以 major 52 里真遇到它，按普通 private static 方法保留是安全的——与规格 §5.6 现有口径一致，v0.3 不需要为它做 TWR 识别。
9. **`@Override` 不是「读注解」，而是「从继承关系合成」。** `@Override` 是 `RetentionPolicy.SOURCE`，classfile 里根本没有 `java/lang/Override`（实测：`O1.class` 的常量池不含该字符串）。三家都靠「沿 super/interface 找同名方法」自己判定；判定精度差别很大：CFR 走 prototype/binder、要求祖先方法可见，实测漏掉只重写 `java.lang.Object` 方法的一类；Vineflower 用**描述符精确相等**，漏掉协变返回与泛型替换后的签名；Procyon 用 erased signature + 参数逐位 + 返回可赋值，覆盖面最广，但显式排除「声明在接口里的方法」。
10. **`@Override` 是四项糖里唯一要动继承面的，也是唯一「判错即硬错」的。** 打错位置 javac 8 报 `method does not override or implement a method from a supertype`（实测）；这与 [ADR 0023](../adr/0023-inheritance-type-boundary.md) §9 的「成员重解析 ❌」「`@Override` ❌」正面冲突，需要新 ADR 或对 0023 的窄化修订。它不修任何现存编译错，只抬输出保真度，因此优先级最低。
11. **失败口径统一为「不认就留脱糖」。** kurisu 当前的脱糖形态大体可编译（`S1`/`A1`/`O1`/`OV1` 回编译通过），所以「暂不做」不等于「不可信」；真正不可信的是**半折**：kurisu 现在的多资源 TWR 就是半折，19 条 javac 错误（实测 §3.5）。唯一的例外是 `A2` 的 `<clinit>` 尾部 `return;`（§8.5）——那是既有缺陷，不是脱糖本身不可编译。

## 0. 快照、术语与实验方法

### 0.1 快照

| 项目 | 版本/提交 | 源码 | SHA-256 |
| --- | --- | --- | --- |
| CFR | 0.152，tag `0.152` = [`68477be`](https://github.com/leibnitz27/cfr/tree/68477be3ff7171ee17ddd1a26064b9b253f1604f) | `cfr-0.152-sources.jar` | `7b6e7e20…786651a3` |
| Vineflower | 1.12.0，tag `1.12.0` = [`b827398`](https://github.com/Vineflower/vineflower/tree/b8273988af850e8cfb234ca08d129058502b032f) | `vineflower-1.12.0-sources.jar` | `9ac4120c…44398da9` |
| Procyon | 0.6.0，tag `v0.6.0` = [`05ff703`](https://github.com/mstrobel/procyon/tree/05ff703eafbbbc6afa0484946f5a3f2c83d773bb) | `procyon-compilertools-0.6.0-sources.jar` | `f02fa994…4c8519c4` |

命令行 jar 用的是 `cfr-0.152.jar`、`vineflower-1.12.0.jar`、`procyon-decompiler-0.6.0.jar`（后者来自 GitHub release `v0.6.0`，SHA-256 `821da960…24601b779`；Maven Central 只有 `procyon-compilertools`，`procyon-decompiler` 在 `repo1` 上是 404）。Vineflower 1.12.0 需要 Java 17+，实验用 Temurin 25 启动；输入仍是 javac 8 的 major 52。

### 0.2 术语

- **描述（descriptor）**：`(Ljava/lang/String;)I` 这类 JVM 类型串。**erasure** 指泛型参数被擦除后的描述符。
- **intermed**：String switch 展开里承载「`case` 编号」的那个 int 局部（javac 里是第二个 `astore`）。
- **assertion guard**：`!$assertionsDisabled && cond` 形态里的 `$assertionsDisabled` 读。
- **半折**：一个源码构造被部分还原（外层已折、内层或收尾语句还引用被折掉的局部），输出不可编译或语义改变。ADR 0009 明令禁止（「不认半套」）。
- **primary local**：TWR 形态 A 里缓存「body 抛出的异常」的专用局部（`aconst_null; astore`），close 时用它 `addSuppressed`；形态 B 没有它。

### 0.3 实验方法与 fixture

javac 为 `Temurin 1.8.0_504`（`javac 1.8.0_504`，`-g -source 8 -target 8`）。实验都在 `<tmp>/kurisu-v03sugar`：

| fixture | 覆盖 |
| --- | --- |
| `S1` | String switch：`return` 型 case、hash 碰撞（`"Aa"`/`"BB"`）、fallthrough、`default` 在前/在后、default-only |
| `S2` | String switch 的 selector 是字段/数组元素（看 javac 是否仍物化局部） |
| `A1` | `assert`：无 detail、带 detail、`assert false`、构造器里、循环里、常量条件（被 javac 折掉） |
| `A2` | `assert`：`&&`/`||`、8 种 detail 类型、`<clinit>` 两条、循环外 |
| `A3` | `assert` 在成员类、局部类、lambda 体里（每类各一份 `$assertionsDisabled`） |
| `T1` | TWR：单资源、多资源、多资源 + catch、+ finally、+ catch & finally、嵌套、自定义 `AutoCloseable` |
| `O1`/`OV1`/`P1` | `@Override`：协变返回、泛型替换、raw 接口、接口重声明 `Object` 方法、package-private/protected/final/private/static、直接继承 `Object` |
| `X1` | 源码自己声明 `$assertionsDisabled` + `assert` |
| `X2` | 源码自己声明并调用 `$closeResource`（javac 8） |

每条 fixture 都：`javac` 编译 → `javap -c -p` 读形态 → 三个参考实现整 jar 反编译 → 用 javac 8 回编译参考实现的输出（判断「可编译」而不是「看起来像」）。JDK 25 用 `--release 8/9/11/17/21` 只做 `$closeResource` 与形态 B 的对照。

### 0.4 限制

- 三家的「还原率」没有做语料级统计：本票只需判定条件与失败口径，语料统计归 v0.3 的 T2 直方图。
- Procyon 的 `MetadataHelper.isOverride` 依赖其自身类型系统；我只跑了实测矩阵，没有穷举它的全部边界（特别是「祖先类不可解析」时的行为）。
- CFR 只重写 `java.lang.Object` 方法的类不打印 `@Override` 一事，能确定现象与决策点（`analyseOverrides`），但没把根因钉到具体一行（见 §4.2）。

## 1. String switch

### 1.1 javac 8 的字节码形态（实测）

`S1.ret`（`switch (s) { case "alpha": return 1; case "beta": return 2; default: return 0; }`）：

```text
0: aload_0            // s
1: astore_1           // S x = s        ← selector 一定先落局部
2: iconst_m1
3: istore_2           // int t = -1
4: aload_1
5: invokevirtual String.hashCode()I
8: lookupswitch { 3020272: 36, 92909918: 50, default: 61 }
36: aload_1; ldc "alpha"; invokevirtual String.equals(Object)Z
42: ifeq 61            // 不相等 → 第二层 switch 的 default
45: iconst_0; istore_2 // t = 0（case 编号 = 源码顺序）
47: goto 61
50: ... "beta" → t = 1
61: iload_2
62: lookupswitch { 0: 88, 1: 90, default: 92 }
88: iconst_1; ireturn
90: iconst_2; ireturn
92: iconst_0; ireturn
```

要点：

- **第一层 switch 的 case key 是 hash 值**，可能是 `lookupswitch` 也可能是 `tableswitch`（`S1.fall` 的 `"x"/"y"/"z"` hash 恰好是 120/121/122，javac 出 `tableswitch`）；所以还原不能依赖「第一层是 lookupswitch」。
- **每个 case 体只做两件事**：`equals` 测试、把 `case` 编号写进 intermed。碰撞时同一个 hash 的 case 体里是 `equals` 的 if-else 链，**源码顺序在链上是反的**（`S1.collide`：源码 `"Aa"` 先、`"BB"` 后，链上是 `"BB"` 先）。
- **不匹配的出口是第二层 switch 的 default**（`ifeq 61`，61 就是 `iload_2`），所以 `default` 天然留在第二层 switch 里。
- **default-only 是退化形态**：`switch (s) { default: … }` → `x.hashCode(); pop; switch (-1) {}`（`S1.empty`），连 case 都没有。
- **selector 一定物化成局部**，包括 `switch (h.name)` 和 `switch (a[0])` 这种非局部表达式（`S2` 实测：`getfield; astore_1`、`aaload; astore_1`）。这条保证了「把第二层 switch 的 selector 换回 `s` 局部」不会二次求值。

### 1.2 三家的识别条件

**CFR**（`SwitchStringRewriter`，在 `CodeAnalyser.java:881` 调用；开关 `decodestringswitch` 对 classfile ≥ Java 7 默认开，`OptionsImpl.java:288-290`）：

- 复杂形态的 matcher 是一段顺序模式（`SwitchStringRewriter.java:137-195`）：
  `assign A = B; assign I = C; switch (A.hashCode()) {*: case h: … assign I = k* ; break} ; switch (I)`。
- 每个 case 体里允许 `if (A.equals(lit)) { I = k; break; }` 的链，也允许「末尾反碰撞」写法 `if (!A.equals(lit)) break; I = k;`（`:170-186`，两种极性都收）。
- 收集阶段把 `(string, k)` 写进 `validatedHashes`（`collectMatches`，`:344-382`）；还原阶段对第二层 switch 的每个 case key 取 `replacements.get(k)`，取不到就 `throw new FailedRewriteException("No replacements for " + i)`（`:246`）——整个 rewrite 放弃，留脱糖。
- 空形态单独一条 `rewriteEmpty`（`:94-135`），要求 `assign; assign I = -1; A.hashCode(); switch (I) { default: 空 }`。
- selector 安全性：`secondSwitch.isSafeExpression()`（`:206`），即拒绝会重复求值/有副作用的 selector。
- `isLVOk`（`:273-280`）校验「`A` 与 `B` 是同一个 lvalue，或 `B` 是把 `A` 赋给别人的那个值」，用来避免把别人的局部换进来。

**Vineflower**（`SwitchHelper.trySimplifyStringSwitch`，`:219`；`StringSwitch.match` 有四种变体）：

- `Split`（`:1022`）：第一层 switch 的正常出口恰好是第二层 switch。
- `InlineSplit`（`:1037`）：第二层 switch 落在第一层的 default 块里（`switch` 里再 `switch`）。
- `NullableSplit`（`:1061`）：外面还包一层 `if (x != null)`（Java 7 早期 javac 或 Eclipse 的形态）。
- `Merged`（`:1108`）：case 体直接 `return`，没有 intermed（`switch (s)` 每个 case 直接返回）。
- `isValid`（`:904-1010`）要求：第一层 switch 头是 `java/lang/String.hashCode()`；case 语句必须是 `IfStatement`；每个 if 条件（剥掉 `NE`/`BOOL_NOT`）是 `equals`，接收者与 `hashCode` 的接收者相同（允许 `findSyntheticDupVar` 找到的合成 dup 变量，`:405`）；if 体只有一条语句——`Merged` 必须是常量 `return`，其余必须是把 intermed 赋值成常量；`if-break` 形态允许，但 break 目标必须是 default 块。
- 映射 `k → [string]` 由 `getStringSwitchCaseMap`（`:514`）建；`getStringSwitchRealCaseValues`（`:568`）负责替换，并**丢弃只用于填满 tableswitch 的合成 key**（`:586-604`），这是这里最细的一条：`tableswitch` 会在中间填不存在的值指向 default，这些 key 不在映射里，不能报错，只能删。

**Procyon**（`StringSwitchRewriterTransform.visitSwitchStatement`，`:129`）：

- `previous` 必须匹配 `VariableDeclarationStatement(int, ANY, -1)`（`TABLE_SWITCH_INPUT`，`:59-66`）。
- `input` 必须匹配 `<target>.hashCode()`，且 `hashCode` 的**声明类型是 `java.lang.String`**（`:183-186`）。
- `next` 必须是 `SwitchStatement`（允许中间隔一条变量声明，`:152-172`）。
- 第一层 switch 的每个 section 的首语句必须匹配 `CASE_BODY_PATTERN`：一条 `if (input.equals("…")) { t = k; [break] }` 加任意条同构 `else if`（`:66-124`），且 `stringValues.size() == tableSwitchCaseValues.size()`（`:206-219`）。
- 第二层 switch 必须用**同一个** intermed（`:227-231`），且**所有** case label（`default` 算 label，表达式为 null）都能在映射里找到（`allCasesFound`，`:241-266`）；找不到就整体放弃。
- 然后原地改 label（一个 k 可展开成多个字符串 label，`:270-300`），删掉 `previous` 与第一层 switch。

三家共同的判据可以归成四条（kurisu 可以直接用）：

1. 第一层 switch 的 selector 是 `X.hashCode()`，`X` 是局部或可证稳定的值；
2. 第二层 switch 的 selector 与 `X` 是同一个局部；
3. 第一层每个 case 体是「`X.equals(字面量)` → 把常量编号写入第二层的 selector 局部」，允许链式碰撞与两种极性；
4. 第二层每个 case key 都有编号映射；`default` 不需要映射。

### 1.3 key 去重、碰撞、`default`、fallthrough

| 问题 | 结论 | 出处 |
| --- | --- | --- |
| 碰撞 | 一个 hash 对应多个字符串，输出同一 case body 的多个 label | CFR `SwitchStringRewriter.java:248-256`；VF `SwitchHelper.java:544-551`；Procyon `StringSwitchRewriterTransform.java:266-274` |
| key 去重 | 同一个 `k` 只代表一个源码 case；字符串不重复（javac 保证），去重只发生在「同一 hash 多 case」 | 同上 |
| 合成 key（tableswitch 填充） | 映射里没有、目标又是 default → 删掉，不报错 | VF `SwitchHelper.java:586-604`；CFR 的 `FailedRewriteException` 只对缺映射的**真实** case 触发（`:244-247`） |
| `default` | 第二层 switch 的 default 原样保留 | 三家一致 |
| fallthrough | case body 与 `falls_through` 原样复用 | 三家一致 |
| 空/default-only | 只有 CFR 还原（`switch (s) { default: }`），VF 留脱糖，Procyon 删 switch 留 `hashCode()` | §1.4 |

### 1.4 default-only 与空 switch

| 实现 | 输出（`S1.empty`） | 语义 |
| --- | --- | --- |
| 源码 | `switch (s) { default: return "d"; }` | `s == null` → NPE |
| CFR | `switch (s) { default: }` 然后 `return "d";` | NPE 保留（`switch(null)` 抛 NPE） |
| Vineflower | `String var1 = s; byte var2 = -1; var1.hashCode(); switch (var2) { default: return "d"; }` | 脱糖，NPE 保留 |
| Procyon | `s.hashCode(); return "d";` | NPE 保留（`hashCode()` 还在），但 switch 被删 |

结论：**空形态不值得在 v0.3 做**，脱糖可编译且语义正确。CFR 的 `rewriteEmpty` 至多算保真度提升。

### 1.5 失败口径

三家都不给诊断：识别不成立就**不重写**，脱糖代码留着（`CFR` 的 matcher 返 false、`VF` 的 `trySimplifyStringSwitch` 返 false、`Procyon` 的 `visitSwitchStatement` 早返回）。脱糖形态本身由 javac 产出，一定可编译；唯一的例外是别处的半折（见 §3）。

### 1.6 实测矩阵（`S1`）

| case | CFR | Vineflower | Procyon |
| --- | --- | --- | --- |
| `ret`（return 型） | ✅ `switch (s)` | ✅ 且把 default 并进 case 体 | ✅ |
| `collide`（hash 碰撞） | ✅ 两个 label | ✅ | ✅ |
| `fall`（fallthrough + default） | ✅ | ✅ | ✅ |
| `empty` / `onlyDefault` | ✅ 空 `switch (s)` | ❌ 脱糖 | ❌ 删 switch |

回编译：三份 `S1.java` 都用 javac 8 编译通过。

## 2. `assert`

### 2.1 javac 8 的形态（实测）

`<clinit>` 的机器码（`A1`、`A2` 相同）：

```text
ldc A1            // class
invokevirtual Class.desiredAssertionStatus()Z
ifne L
iconst_1
goto M
L: iconst_0
M: putstatic A1.$assertionsDisabled:Z
```

字段是 `static final boolean`、`ACC_SYNTHETIC`（`javap -p` 可见 `static final boolean $assertionsDisabled;`）。

语句形态（`A1.simple` / `A1.detail` / `A1.always`）：

```text
getstatic $assertionsDisabled; ifne END      // guard
<cond 求值>; <失败跳转>
new AssertionError; dup; [detail 表达式]; invokespecial <init>; athrow
END: ...
```

五条补充事实：

1. **条件可以是分支链**：`assert a > 0 && b > 0` 是 `ifle THROW; ifgt END; THROW: …`；`assert a > 0 || b > 0` 是 `ifgt END; ifgt END; THROW: …`。也就是说「guard 之后到 throw 之间」不是一个单条件（`A2` 实测）。
2. **detail 用 `AssertionError` 的重载**：`AssertionError()`、`(Object)`（String/引用）、`(int)`、`(long)`、`(float)`、`(double)`、`(char)`、`(boolean)`（`A2` 实测 8 种；`A1.inLoop` 的 `assert i < 100 : i` 走 `(I)V`）。所以还原时 detail 表达式可以直接按原类型打印，不必包成 `Object`。
3. **`assert` 会出现在任何方法里**：`<init>`（`A1(int)`）、`<clinit>`（`A2` 的静态块，两条 assert 与 `v = Integer.getInteger(...)` 相邻）、循环体、嵌套类的静态方法（`A3$Inner.f`）、局部类（`A3$1Local.h`）、lambda 体（`A3.lambda$lam$0`）。
4. **每个类各有一份 `$assertionsDisabled`**：`A3$Inner`、`A3$1Local` 各自声明 `static final boolean $assertionsDisabled`，不是外层的。lambda 体因为是同一个类里的 `lambda$...` 方法，用的是**该类**的那份。
5. **常量条件被 javac 折掉**：`A1` 里 `assert K > 0 : "K"`（`K` 是 `static final int = 3`）直接变成 `iconst_3; ireturn`，没有 assert 可还原。

### 2.2 三家的识别与还原

**CFR**（`AssertRewriter`，由 `CodeAnalyserWholeClass.resugarAsserts` 调用，`:489-494`）：

- 入口 `sugarAsserts(Method staticInit)`（`:49-104`）：在 `<clinit>` 里找 `CLASSX.y = !(CLASSX.class.desiredAssertionStatus())`，把 `y` 记成 assertion 字段（`StaticVariable`），然后 `rewriteMethods()`。
- 条件描述符（`:212-266`）**五条**：
  1. `if (!disabled && cond) throw new AssertionError(...)`；
  2. `if (!(disabled || cond)) throw ...`（De Morgan 形态）；
  3. `if (!disabled) { if (cond) throw ... }`（嵌套 if）；
  4. `if (disabled || cond) { return/return v/break; } throw ...`——这是 `assert` 之后「正常路径先走」的形态；
  5. `if (!disabled) throw ...`（`assert false`）。
- 另有两条特例：`handlePreConditionedAsserts`（`:293`，`if (x > 1) { assert (x != 3); }` 这种前置条件 assert）与 `handleInfiniteAsserts`（`:298`，assert 被搬进 `while` 测试的畸形样本）。
- 目的地是 `StructuredAssert.mkStructuredAssert(cond, detail)`（`:470`）。
- 只认「字段读 + `AssertionError` 构造」；`assert` 的 detail 参数取 `AssertionError` 构造的第 0 个实参（`:455-470`）。

**Vineflower**（`AssertProcessor.buildAssertions`，`:24-52`）：

- 断言字段不问名字：`MethodPropertiesProcessor` 在 `<clinit>` 的指令流里匹配
  `ldc <this>; invokevirtual Class.desiredAssertionStatus; ifne; bipush 1; goto; bipush 0; putstatic <field>:Z`
  （`MethodPropertiesProcessor.java:38-67`），把 `putstatic` 的字段记成 `assertField`。
- `replaceAssertion`（`:123-260`）先找 if 体或 else 体里的 `throw new AssertionError(...)`（`isAssertionError`，`:263`），再从条件里剥出 `assert` 的条件：`&&` 的一侧是断言字段就读另一侧（`:310-330`），两侧都试；条件只是一次字段比较且等于 `false` 就是 `assert false`（`:336-340`）；`AssertionError` 的实参是 detail（`:143-166`）。
- 接口的静态初始化器单独清理：`if (<field> != false) 空块` 直接删（`:74-92`）。
- 还原失败时**不报错**，只会在表达式渲染时给 `// $VF: Could not resugar all assert statements!` 注释（`ExprProcessor.java:758-762`）。

**Procyon**（`AssertStatementTransform`）：

- `ASSERT_PATTERN`（`:42-86`）两条选择：`!(assertionsDisabled || cond)` 与 `(!assertionsDisabled && !cond)`，body 是 `throw new AssertionError([message])`。
- **按名字硬编码** `$assertionsDisabled`（`new SimpleType(ANY).member("$assertionsDisabled")`），不看 `<clinit>` 的初始化形态；`!` 的层数、`||` 的嵌套交给模式里的 `Choice` 覆盖。
- `removeAssertionsDisabledAssignment`（`:136-190`）**另外**处理字段初始化：匹配 `$assertionsDisabled = !<type>.class.desiredAssertionStatus()`，要求字段解析出来带 `isSynthetic()`、且 `<type>` 是当前类或被当前类包含，然后删掉这条赋值；删完静态初始化器为空就整块删掉。
- `transformAssert`（`:191-255`）把条件里的 `assertionsDisabled` 提取出来做一次重排，产出 `AssertStatement`。

### 2.3 `$assertionsDisabled` 的声明与初始化如何处置

CFR/VF 在这个字段上都是「全有或全无」：`<clinit>` 的初始化步骤只当识别锚点，字段本身不打印（CFR 的字段过滤 / VF 的 synthetic 字段过滤），拿到锚点就把整类的 guard 都折成 `assert`。Procyon 是**分开做**的（名字硬编码判 guard、`removeAssertionsDisabledAssignment` 单独删初始化，`:136-190`），这个分层在 lambda 体上直接出了错：`A3` 的 lambda 体 guard 没还原（`assert` 在 lambda 里），而 `<clinit>` 的初始化已被删，Procyon 输出

```java
static final /* synthetic */ boolean $assertionsDisabled;   // 无初值
…
final IntUnaryOperator op = y -> { if (!A3.$assertionsDisabled && y <= 0) throw new AssertionError(); … };
```

javac 8 报 `variable $assertionsDisabled not initialized in the default constructor`（实测 §8.2）——**删初始化但不删语句也是硬错**，和「还原语句但不删字段」对称。

对 kurisu 这条是硬约束，不是风格选择：

- **javac 8 把 `$assertionsDisabled` 当 compiler-synthesized 名字。** 只要同一编译单元里有 `assert`，源码自己声明 `static final boolean $assertionsDisabled` 就报
  `the symbol $assertionsDisabled conflicts with a compiler-synthesized symbol in X1`（实测 `X1`，两条错误：类声明与字段声明各一条）。
- 因此 assert 糖必须**成对且类级原子**：还原 guard 的类必须同时删掉字段声明与 `<clinit>` 里那条 `putstatic`；只做一半就是硬错。
- 反过来说，**只删字段不还原语句**也错：剩下的 `if (A1.$assertionsDisabled && …)` 会变成悬空引用。kurisu 的规则 A（合成字段有引用点才保留）会保住它，所以「删字段」必须由 assert pass 自己决定，不能指望 `prepare` 的过滤。
- Procyon 的 `A3` 是这条规则的现成反例：它证明「字段处置」与「语句还原」必须由同一个类级决定产生，否则会在 lambda/局部类这种「同一类里部分 guard 在外层方法、部分在合成方法里」的形态上翻车。

### 2.4 detail 的重载与条件形状

| detail 写法 | `AssertionError` 构造 | 出处 |
| --- | --- | --- |
| 无 | `()V` | `A1.simple` |
| `"bad " + x` / 引用 | `(Object)V` | `A1.detail` |
| `int` | `(I)V` | `A1.inLoop` |
| `long` / `double` / `char` / `boolean` | 对应原始类型重载 | `A2.wide/dbl/chr/flag` |

条件形状（`A2`）：

- `&&`：guard 之后是「左假跳 throw、右真跳 END」的两分支链；throw 块有**两个**前驱。
- `||`：guard 之后是「左真跳 END、右真跳 END、否则 throw」。
- 因此识别不能假设「条件只有一条 `If`」，要么把 guard 之后的子图当成一个「条件区域」整体求值，要么先借现有 `short_circuit` pass 的产物（把 `&&`/`||` 折回表达式）再匹配。**CFR 与 VF 都是在结构化之后按分支形态重建 `&&/||` 的**（CFR `buildStandardAssertMatcher` 的 `BooleanOperation` 允许 `cond` 是整棵条件表达式；VF `getAssertionExprent` 递归处理 `BOOLEAN_AND`）。

### 2.5 失败口径

- 三家都是「识别失败就不还原」，不拒绝方法、不报诊断（VF 会留一条注释）。
- Procyon 的 `||` 误判说明**失败口径不能是「尽量还原」**：它把 `assert a>0 || b>0` 变成 `assert b>0`，可编译但语义错。kurisu 应把「条件不是完整重构成的表达式」当成不命中。

### 2.6 实测矩阵

| case | CFR | Vineflower | Procyon |
| --- | --- | --- | --- |
| 无 detail / 带 detail / `assert false` | ✅ | ✅ | ✅ |
| 构造器里 | ✅ | ✅ | ✅ |
| `<clinit>` 静态块（两条） | ✅ | ✅ | ✅（并把 `v = …` 留在 static 块里） |
| 循环体 | ✅ | ✅ | ✅ |
| `&&` | ✅ | ✅ | ✅ |
| `||` | ✅ | ✅ | ❌ 丢了一半条件 |
| 8 种 detail 类型 | ✅ | ✅ | ✅ |
| 成员类 / 局部类 | ✅ | ✅ | ✅（按名字） |
| lambda 体 | ✅ | ✅ | ❌ guard 未还原，且字段初始化已删 → 不可编译 |

回编译：CFR/VF 的 `A1`/`A2`/`A3` 输出都用 javac 8 通过；Procyon 的 `A1`/`A2` 通过（`orCond` 是语义错，不阻止编译），`A3` **不通过**（`$assertionsDisabled` 空 final）。

## 3. TWR 多资源

### 3.1 javac 8 的嵌套形态（形态 A）

`T1.two`（`try (InputStream i1 = a; InputStream i2 = b) { … }`）的字节码是**两个嵌套 try**：

```text
i1 = a; primary1 = null;
  i2 = b; primary2 = null;
  try { body }                       // 内层
  catch (Throwable t) { primary2 = t; throw t; }
  if (i2 != null) { if (primary2 != null) try { i2.close() } catch (Throwable s) { primary2.addSuppressed(s) } else i2.close() }
catch (Throwable t) { primary1 = t; throw t; }   // 外层
if (i1 != null) { …同上… }
```

也就是说：**多资源 = 每资源一层 try，close 顺序与声明相反**，`try (a; b)` 在字节码里没有对应物。ADR 0009 已把 `Stmt::Try.resources` 定成 `Vec<Resource>`，正是为这种折叠准备（[ADR 0009](../adr/0009-exception-synchronized-twr.md) §「输出形态」）。

形态 B（JDK 25 `--release 8`，major 52 实测 `out25r8`）没有 primary 局部，close 在 handler 里、抑制挂在入站异常上；与 ADR 0009 的描述一致。**注意：形态 B 的多资源同样是嵌套 try**。

### 3.2 三家如何合成多资源

| 实现 | 单资源识别 | 多资源合成 | 约束 |
| --- | --- | --- | --- |
| CFR | `TryResourcesTransformerJ7/J9/J12` 的 `getResourceMatch`（`TryResourcesTransformerBase.java:63`），命中后 `rewriteTry`（`:67`） | `TryResourcesCollapser.combineTryResources`（`:16-45`）：外层 `StructuredTry` 的 body 只有一条内层 `StructuredTry` 且内层**有 resources、无 finally、无 catch** 时，把内层 resources 并进外层并递归 | 内层有 catch 就不并（语义会变） |
| Vineflower | `makeTryWithResource`（`:24-105`，J8 finally 风格）/ `makeTryWithResourceJ11`（`:107-303`，无 finally 的新形态） | `TryHelper.mergeTry`（`:69-127`）：内层是 `CatchStatement` 且有 resources、且 `inner.getStats().size() == 1`（无 catch）时合并；`mergeTrys` 对整棵树递归（`:51-64`） | 内层带 catch/finally 不并 |
| Procyon | `TryWithResourcesTransform`（J7 老形态，`:165` 起）/ `NewTryWithResourcesTransform`（`:179` 起） | 两套都是 AST 模式匹配，直接在同一个 `TryCatchStatement` 上追加 resource | 依赖 `LanguageFeature.TRY_WITH_RESOURCES`（classfile 版本） |

三家的资源**类型检查**策略不同：CFR 只做形态（注释里写「because we don't have an explicit close method, we need to check types of arguments」但 J7 实现只返回 `ResourceMatch`，类型交给输出）；Vineflower 要求 `close()V` 的实例是 `VarExprent` 且 `StructContext.instanceOf(类名, "java/lang/AutoCloseable")`（`:438-449`）；Procyon 完全看形态，不查 `AutoCloseable`。

对 kurisu 的含义：ADR 0009 判据 2（「所有 close 都解析为资源类型上的 `close()V`」）已经足够；**不要**为了多资源去加 `AutoCloseable` 的继承查询——那会把 TWR 从「形状判定」拖进「成员/继承解析」，与 ADR 0023 §9 的口径冲突，而且形态命中就意味着 javac 当年已经证明过它是 `AutoCloseable`。

### 3.3 `$closeResource` 与 javac 9+ 的形态

事实链：

1. **javac 8 不产 `$closeResource`**：`T1` 全套（含 7 个 TWR 方法）的 classfile 里没有 `$closeResource`（`javap -p` 无该成员）。
2. **JDK 25 `--release 8` 也不产**（`out25r8`，major 52）；`--release 9/11/17/21` 同样没有（`out9`/`out11`/`out17`/`out21` 实测）。JDK 25 的 `Lower` 里已经没有生成路径，只有内联的 `closeResourceTryBlock`（`jdk-25 src.zip!jdk.compiler/com/sun/tools/javac/comp/Lower.java:1648-1657`）。
3. **它来自 javac 9/10**：jdk10u 的 `Lower.java` 里有
   - 名字 `target.syntheticNameChar() + "closeResource"`（`:118`），
   - 门限 `public static final int USE_CLOSE_RESOURCE_METHOD_THRESHOLD = 4`（`:1635`）与 `shouldUseCloseResourceMethod()`（`:1691-1715`）：扫**整个类**（含嵌套类/lambda），每个 TWR 的 close 点数按「body 为空算 1、否则算 2」累加，≥ 4 就生成，
   - 签名 `PRIVATE | STATIC | SYNTHETIC`、`(Throwable, AutoCloseable) -> void`（`:1642-1658`），
   - 方法体 = `makeTwrCloseStatement(primary, resource)`：`if (primary != null) { try { r.close(); } catch (e) { primary.addSuppressed(e) } } else { r.close(); }`（`:1719-1745`），
   - 调用点 `$closeResource(primary, r)`，资源可能为 null 时外面再包 `if (r != null)`（`:1665-1682`）。
4. **`$closeResource` 在 javac 8 里不是保留名**：源码声明 `private static void $closeResource(Throwable, Closeable)` 并调用它，javac 8 编译通过（实测 `X2`）。这一点和 `access$NNN`（javac 8 会报 compiler-synthesized 冲突，[ADR 0022](../adr/0022-cross-classfile-synthetic-members.md) §1）不同。
5. 因此 major 52 的语料里**理论上**可能出现 javac 9/10 `-target 8` 产出的 `$closeResource`（门限是类级 close 点数，不是 target）。它不是 major-53 独占，但也不是 major-52 的常见形态（ADR 0022 的 T2 统计为 0 次）。

对 kurisu v0.3 的结论：**保持不认**。理由是三条同时成立——(a) 真遇到时把 `$closeResource` 当普通 `private static` 方法保留，源文件合法（`X2` 证明 javac 8 不保留这个名字）；(b) 认它需要跨 `Throwable`/`AutoCloseable` 的签名匹配 + 「类级 close 计数」上下文，收益是「把已经脱糖且可编译的形态变回 `try (…)`」，不修任何编译错；(c) ADR 0009/规格 §5.6 已经写明口径。唯一要补的是**规格与实现的措辞不一致**：规格说「被引用就声明」，实现里 `SyntheticFamily::Other` 是丢弃，最后走 `close_references` 的悬空引用 → 方法级 `Unrepresentable`（`src/model/synthetic.rs:167-175`、`src/emit/mod.rs:87-140`）。两者都安全（都不会输出不可编译代码），但 v0.3 的规格应统一到实现口径。

### 3.4 多资源 × catch / finally

javac 8 的形态（`T1.threeWithCatch` / `withFinally`）：用户的 catch/finally 在**最外层**，里面是嵌套的多资源 TWR。所以正确的合成顺序必须是「由内向外折每一个资源 → 再折 finally → 再让它和用户 catch 组合」，与 ADR 0009 的「TWR → finally → synchronized」一致。

实测差距：

| fixture | CFR 0.152 | Vineflower 1.12.0 | Procyon 0.6.0 |
| --- | --- | --- | --- |
| `two`（2 资源，无 catch） | ✅ `try (i1 = a; i2 = b;)` | ✅ | ✅ |
| `threeWithCatch`（3 资源 + catch） | ❌ `ConfusedCFRException: Started 4 blocks at once` → 输出 `throw new IllegalStateException("Decompilation failed")` 占位 | ✅ | ✅ |
| `withFinally`（2 资源 + finally + return） | ❌ `ConfusedCFRException` | ❌ **丢资源**（只留 `try (i1 = a)`，`b` 消失） | ✅ |
| `withCatchAndFinally`（1 资源 + catch + finally） | ❌ 输出「Removed try catching itself」+ `catch` 写在 try 体里的非法嵌套，javac 报错 | ✅ | ✅ |
| `nested`（显式嵌套 TWR） | ✅ 合并成 `try (i1; i2;)` | ❌ **丢内层资源** | ✅ 合并 |
| `custom`（自定义 `AutoCloseable`，2 资源） | ✅ | ❌ **丢资源**（只留 `try (x = c1)`） | ✅ |

CFR 的多资源本身能折（`two` 通过），失败集中在「多资源 + 用户 catch/finally」；Vineflower 的失败是**静默丢资源**，比崩溃更危险——它证明「合并内层 resources 时不能相信 `inner.getStats().size() == 1` 这一条就够」。

### 3.5 kurisu 现状（实测，v0.2 `target/release/kurisu`）

`T1` 单类输入的输出（节选，`two`）：

```java
static void two(java.io.InputStream a, java.io.InputStream b) throws java.io.IOException {
    java.io.InputStream t6;
    java.io.InputStream i1 = a;          // 外层资源变成了普通局部
    Object v1 = null;                    // primary 留着
    try {
        try (java.io.InputStream i2 = b) {   // 内层折了
            int t0 = i1.read();
            int t1 = i2.read();
        }
    } catch (Throwable v5) { /* close i1 … */ throw v5; }
    java.io.InputStream t2 = i2;         // ← 内层资源已出作用域
    t6 = t2;
    if (!(i1 == null)) { … }
}
```

`t2 = i2` 引用了内层 `try` 的资源局部，`names` 把它打印成 `i2`，于是作用域外引用。`nested`/`custom`/`threeWithCatch`/`withFinally` 同一形态。把整棵输出树（`out/` 目录输入）交给 javac 8：**19 条错误**，全部落在 `T1.java`（找不到符号 / `Throwable` 不能转换为 `InputStream`），另有 1 条与 TWR 无关的 `<clinit>` `return;`（见 §4 末尾的附带发现）。

这违反 ADR 0009 的「缺一项就整个 TWR 落脱糖形态，**不认半套**」：现在内层资源折了、外层形状没折，收尾语句还在。

### 3.6 失败口径

- 单资源：ADR 0009 已定「四项判据齐 → 折；缺一 → 整个脱糖」，实现对单资源（`one`）是对的。
- 多资源：**必须在每个资源层独立地「全中才折」**，并把「折完之后有没有语句读被折掉的资源局部」作为一条额外不变量（否则就是半折）。这条不变量目前 ADR 0009 没有明写，是 §3.5 的根因面，建议在 v0.3 的规格里补成契约不变量：`try` 头声明的资源局部在其 body/catch/finally **之外**不得有读取点。
- 多资源 + catch/finally 与用户子句的组合：保留 ADR 0009 的「外层 body 只有内层 Try 才扁平化，否则嵌套」。CFR 的崩溃与 Vineflower 的丢资源都发生在**合并外层 resources 时没有重新验证内层 body 的出口**；kurisu 只要沿「逐个 Try 独立折叠 + 不跨 Try 搬语句」就不会重演。

## 4. `@Override`

### 4.1 事实：classfile 里没有 `@Override`

`java.lang.Override` 的保留策略是 `SOURCE`。实测 `O1.class` 的常量池里既没有 `java/lang/Override`，也没有 `RuntimeInvisibleAnnotations`（`python` 直接扫字节；`javap -v` 也搜不到）。所以：

- 三家都是**合成**注解，不是复制；
- kurisu 要实现它，必须有「能不能证明这段代码在源码里会编译成 override」的判定，不能从输入抄；
- 这个判定天然需要**祖先类的成员表**，也就是 ADR 0023 §9 明确排除的「成员重解析」。

### 4.2 三家的判定条件

**CFR**（`ClassFile.analyseOverrides`，`:976-1021`；开关 `--override` 对 classfile ≥ Java 6 默认开，`OptionsImpl.java:472-474`；打印在 `Method.dumpMethodAnnotations` 的最前面，`Method.java:86/394-395`）：

- 跳过构造器、跳过 `ACC_STATIC`；
- 对每个祖先（`getBindingSupers()` 的 bound-super 表，含泛型绑定）调 `getAccessibleMethodByPrototype(prototype, binder, accessor)`（`:744-759`）：先按方法名取候选，要求候选**对当前类可见**（`Method.isVisibleTo`，`:587-593` → `VisibilityHelper.isVisibleTo`），先比 `equalsMatch`（精确 prototype），再比 `equalsGeneric`（带泛型 binder）；
- 命中任一祖先即 `markOverride()`。
- 实测缺口：`P1`（直接 `extends Object`，重写 `toString`/`hashCode`/`equals`/`clone`/`finalize`）**没有任何 `@Override`**，加 `--extraclasspath rt.jar` 也一样；而 `O1`（`extends AbstractList`）的 `toString`/`equals`/`hashCode` 有（因为 `AbstractList`/`AbstractCollection` 声明了它们）。`OV1.Abs.toString`（直接 `extends Object`）同样没有。这是**漏打**（不是错打），成因在 `analyseOverrides` 的祖先来源，本票只确认现象。

**Vineflower**（`ClassWriter.java:1144-1160`；开关 `override-annotation` 默认 `"1"`，`IFernflowerPreferences.java:214/453`）：

- 门槛：`bytecodeVersion.hasOverride()`（`major >= 50`，`BytecodeVersion.java:28-30`）、不是 `<init>`/`<clinit>`、不是 `static`、不是 `private`；
- 判定：`searchForMethod(cl, name, descriptor, false)`（`:1871-1911`）——沿 superclass（跳过自己）与所有 interfaces 递归，要求**方法名相同 + 描述符 `MethodDescriptor.parseDescriptor(...)` 精确相等** + 祖先方法不是 static；
- 已经写了 `@Override`（从 classfile 的可见注解里）就不重复追加（`:1157-1160`）。
- 实测缺口：**描述符精确相等**导致协变返回（`O1.get()` 返回 `String`、`AbstractList.get()` 返回 `Object`）与泛型替换（`GenSub.take(String)` vs `GenBase.take(Object)`）都不打。`Concrete.compareTo(Concrete)` 也不打。

**Procyon**（`AddStandardAnnotationsTransform.tryAddOverrideAnnotation`，`:95-146`；判定 `MetadataHelper.isOverride`，`:1798-1865`）：

- 前置：方法不是 static/构造函数/类型初始化器；声明类的 classfile major ≥ 49（Java 5）；classfile 里已有 `@Override` 就不加。
- 按名字 `findMethods(declaringType, …, false, true)` 在祖先里找候选，然后 `isOverride(method, candidate)`：
  - 祖先方法不能是 `final`/`private`/`static`；
  - **可见性标志必须完全相等**（`modifiers != ancestorModifiers` 就 false，所以「子类放宽可见性」不会打）；
  - 名字相同；**当前类不能是接口**（`method.getDeclaringType().isInterface()` → false，即接口里的方法一律不打）；
  - 声明类型必须不同（排除自己）；
  - 先比 **erased signature**；不等时要求「当前类是祖先的子类型 + 参数个数相同 + 参数逐位 `isSameType`（忽略空类型参数）+ 祖先返回类型 `isAssignableFrom` 当前返回类型」（协变返回）。
- 实测：覆盖面最广（`get`/`Derived.id(String)` 都打），接口里的 `toString()` 重声明不打（保守，合法）。

### 4.3 判定矩阵（`O1`/`OV1`/`P1` 实测）

| 情形 | 源码 `@Override` 合法？ | CFR | Vineflower | Procyon |
| --- | --- | --- | --- | --- |
| 实现接口方法（`Impl.m`） | ✅ | ✅ | ✅ | ✅ |
| 抽象类重声明接口方法（`Abs.m`） | ✅ | ✅ | ✅ | ✅ |
| 重写 `Object.toString`（直接 `extends Object`） | ✅ | ❌ | ✅ | ✅ |
| 接口里重声明 `Object` 方法（`ObjIface.toString`） | ✅（实测 `OV1` 整体编译通过） | ❌ | ✅ | ❌ |
| 协变返回（`O1.get`） | ✅ | ✅ | ❌ | ✅ |
| 泛型替换（`Derived.id(String)`/`GenSub.take(String)`） | ✅ | ✅ | ❌ | ✅ |
| raw 接口实现（`Raw.compareTo(Object)`） | ✅ | ❌ | ✅ | ✅ |
| 泛型接口实现（`Concrete.compareTo(Concrete)`） | ✅ | ✅ | ❌ | ✅ |
| package-private 重写（`Shadow.pkg`） | ✅ | ✅ | ✅ | ✅ |
| protected `Object.clone` | ✅ | ❌ | ✅ | ✅ |
| 同名但非重写（`Inner1.p` vs 外层 private `p`） | ❌ | ❌ | ❌ | ❌ |
| 没有任何超类声明（`O1.priv`/`stat`） | ❌ | ❌ | ❌ | ❌ |

回编译：CFR/VF/Procyon 的 `O1`/`OV1` 输出都用 javac 8 通过（CFR 唯一的失败在 `T1`，与 `@Override` 无关）。也就是说：三家的 `@Override` 都**没有错打**，只有漏打。这与它们的判定都偏保守一致。

### 4.4 合法性与 javac 硬错

- 打错位置：`@Override public void nope() {}` → `method does not override or implement a method from a supertype`（实测 `BadOv`）。
- 合法的边界（实测都通过）：接口里重声明 `Object` 方法、抽象重声明、协变返回、泛型替换后的签名、package-private 重写、`protected Object clone`。
- **bridge 方法不能打**：`Concrete implements Comparable<Concrete>` 里手写 `public int compareTo(Object)` 会直接编译失败（name clash with bridge），所以源码里不存在「带 `@Override` 的 bridge」。kurisu v0.2 本来就把 `ACC_BRIDGE` 方法丢弃（`SyntheticFamily::Bridge`，`src/model/synthetic.rs:183-190`），这条风险自动消失。

### 4.5 kurisu 可用规则（保守版）

按「宁可漏、不可错」排序：

```text
可打 @Override(m) 当且仅当：
  1. m 所在输出单元是真实声明（不是宿主壳/桩），且 m 不是 <init>/<clinit>；
  2. m 不是 static、不是 private；
  3. m 的声明类不是 interface（接口里一律不打；这条比 Procyon 更严，但省掉「接口方法在 Java 6/8 的差异」）；
  4. 存在祖先 C（Ctx::super_class / Ctx::interfaces 的传递闭包，含跨单元），使：
     a. Ctx::method(C, m.name, 某描述符) 存在，
     b. 该祖先方法不是 static/private/final，
     c. 该祖先方法对 m 的声明类可见（public；或同包；或 protected 且 m 的声明类是 C 的子类），
     d. 描述符等于 m 的描述符，或「参数描述符逐位相等 + 返回类型可从 m 的返回类型赋值到祖先的返回类型（Verdict::Yes）」；
  5. 任一祖先在类池里 Unresolved / 截断 / 成环 → 不「因为 Unknown 而否定」，而是**整条判定降级为不打**（Unknown 不产生注解）。
```

与三家对照：这条规则等于「Procyon 的判定 + 排除 interface 声明 + 要求可见性 + 只在 `Verdict::Yes` 时才用协变返回」，能覆盖实测矩阵里除「接口重声明 Object 方法」以外的全部合法情形，且不会产生任何硬错。

三个实现细节：

- **查询面**：`Ctx` 已有 `super_class`/`interfaces`/`method`/`class_flags`（`src/model/ctx.rs:62-79`），`MethodInfo.flags` 带可见性（`src/model/mod.rs:296-305`）。缺的是「沿祖先枚举成员」的 façade——`src/hierarchy.rs` 目前只暴露 `is_subtype`（`:57`）、`common_supertype`（`:90`）、`printable`（`:139`），**没有成员查询**，这正是 ADR 0023 §9 的边界。
- **预算**：必须复用 `HierarchyWalker` 的节点上限（GLOSSARY「继承遍历」+ ADR 0023 §7），否则一个大 jar 里每个方法各走一遍祖先会放大 T2 的解析次数；建议按「(类, 名字) → 候选方法集」缓存。
- **打印面**：`emit::render_method`（`src/emit/render.rs:677`）拿到的是 `MethodDecl`（`src/ir/unit.rs:118`），没有 `Ctx`。所以判定必须在 `prepare`/组装阶段做，把结果作为 `MethodDecl` 上的一个布尔（例如 `override_annotation: bool`）传下去，再在 `render_method` 里 `format!("{signature}")` 之前插一行 `@Override`。`method_signature`（`:745`）与 `method_signature_fallback`（`:904`）都在拼 `method_modifiers`（`:936`），两处都要走同一个布尔，别只改一条。

### 4.6 与 ADR 0023 §9 的冲突

ADR 0023 §9 的表里两行直接相关：

| 能力 | v0.2 | 影响 |
| --- | --- | --- |
| `@Override` | ❌（注解输出不在 v0.2） | v0.3 要做，需要新 ADR |
| 成员重解析 | ❌（字节码描述符权威；`Ctx` 只直查） | 4.5 的规则需要「沿祖先查同名方法」，属于成员查询而非重解析，但**语义上已经越线** |

建议：v0.3 若做 `@Override`，用一份新 ADR 明确三件事——(1) 只做「存在性查询」，不做「成员解析/重绑定」（命中后不改变任何表达式或类型）；(2) 三值语义：`Yes` 才打，`No`/`Unknown` 都漏打；(3) 预算与缓存归属挂在 `HierarchyWalker`，不新增 `Budget` 字段。若不打算修订 0023，就把 `@Override` 留给 v0.4，v0.3 保持「零注解」。

## 5. 优先级与失败口径

### 5.1 收益 / 风险 / 成本

| 糖 | 修不修编译错 | 需要的 IR/emit 改动 | 需要的新事实来源 | 风险 | 建议 |
| --- | --- | --- | --- | --- | --- |
| **TWR 多资源** | ✅ 修当前 19 条（§3.5） | 无（`Stmt::Try.resources` 已是 `Vec`，emit 已支持 `try (a; b)`） | 无（纯 IR-B 形状） | 半折 → 不可编译；多资源 + catch/finally 的组合面大 | **P0**，先修不变量再扩形态 |
| **`assert`** | 部分：消掉 `$assertionsDisabled` 裸奔字段与它带来的 `<clinit>` 尾巴（含 §8.5 的 `return;` 形态） | 删字段/`<clinit>` store（`inits`/`prepare` 面）+ 语句替换 | 类级：`$assertionsDisabled` 的身份与初始化形态；逐类（嵌套类各一份） | 「还原」与「删字段」不成对 = 硬错（两个方向都是，Procyon `A3` 实测）；条件形状多 | **P1** |
| **String switch** | ❌（脱糖已可编译） | `SwitchKey::Str`（`src/ir/body.rs:122`）+ emit `case "…":` + dump 词法 | 无 | 判据宽了会错打（把非 switch 的 hashCode/equals 当糖）；`default-only` 不值得做 | **P2** |
| **`@Override`** | ❌ | `MethodDecl` 加布尔 + `render_method` 插行 | 祖先成员存在性查询（`hierarchy.rs` 新 façade） | 错打 = 硬错；与 ADR 0023 §9 冲突 | **P3**（或 v0.4） |

### 5.2 每项的「拒绝」边界

| 糖 | 命中就还原 | 不命中（= 拒绝） |
| --- | --- | --- |
| String switch | 四条判据齐（§1.2 末）+ 第二层 switch 的每个真实 case key 都有映射 | 任一判据不成立 → 整段留脱糖；**不允许**「换了 selector 但留着 hashCode switch」 |
| `assert` | 该类的**本类** `$assertionsDisabled` 读（含本类里的 lambda 体）全在可识别的 guard 里，且字段初始化形态可证 | 任一处读不可识别 → **整类**不还原（保留字段与全部脱糖 guard）；嵌套类各算各的 |
| TWR 多资源 | 每个资源层独立四判据齐 + 折后资源局部在 try 外无读取点 | 任一层不齐 → 该层（及其外层）留脱糖 |
| `@Override` | 4.5 的规则 1-5 全可证 | 任一祖先 `Unknown` → 不打 |

「整类不还原」这一条是 assert 特有的：因为删字段是类级的，局部还原会让剩下的 guard 悬空。

### 5.3 与既有契约的触点

- `src/emit/CONTRACT.md:301` 写着「`Stmt::Switch` 的 key 是 `i32`；Java 8 的 String switch 由 #8 的糖降级为 `equals` 的 `if/else` 链，不进入 `Switch`」——v0.3 做 String switch 就要改这一行（加 `SwitchKey::Str`），并同步 `src/ir/CONTRACT.md` §5.1 的 `SwitchKey` 与 `SwitchCase.keys` 不变量（`int` 组升序 → 字符串组保持源码顺序）。
- `src/emit/CONTRACT.md:110` 的规则 A（合成字段「有引用点或计划列出时保留」）本身没问题；assert 糖只要在**引用消失之前**删掉 store，规则 A 自然丢弃字段。`<clinit>` 的 store 删除属于 `inits`/`prepare` 面，和 [#83](https://github.com/sodekim/kurisu/issues/83)（静态初始化折叠）同一块地，需要协调。
- `src/passes/mod.rs:19-66` 的 `PassId::ALL` 是唯一注册表；新 pass 的名字、`--dump-after` 与 `PassReport` 都从这里来（`src/ir/CONTRACT.md:1242`）。
- `src/passes/try_resources.rs:566-604` 的 `fold_outer` 是 §3.5 的落点；`Shape`（`:606-616`）目前假定「一个 shape 一个 resource」，多资源需要在 `fold_stmt` 的 `Stmt::Try` 分支里对 `body` 递归折完再把 `resources` 合并，同时保留「资源局部在 try 外无读」的检查。

## 6. kurisu 落点

### 6.1 pass 列表与顺序

`PassId::ALL`（`src/passes/mod.rs:37-66`）目前是 14 个。建议：

```text
Coalesce
StringSwitch        ← 新增；紧跟 Coalesce（吃掉 intermed 与 hashCode switch，后面所有 pass 看到干净的 switch）
Accessors
EnumSwitch
TryResources        ← 修多资源 + 新增「资源局部无外部读」不变量
Finally
Synchronized
Names               ← 必须在 StringSwitch 之后：中间临时量不该拿到名字
…
```

理由：

- String switch 越早越好：它要吃掉 `decl x8.0`、`decl x2.0 = -1`、`decl x3.0 = x2.0` 这些**合成变量**（GLOSSARY「合成变量」：参与折叠），而 `Names` 会给它们分配 `t0`/`v1` 之类的名字（实测 `S1` 输出里的 `t5`/`v4`）。放在 `Coalesce` 之后是因为需要 `coalesce` 已把冗余副本收过一次（否则别名链更长），且不能早于 `Coalesce`（它自己也会视图重排）。
- assert 不做成 `PassId`：它要读写类级状态（字段表、`static_init`），与 `inits::fold(&mut Unit)`（`src/inits.rs:19-23`）同一层。建议在 `inits` 之前插一个类级步骤 `assert_sugar::fold(&mut Unit)`（或者作为 `inits::fold_class` 的第一步），body 级只做「替换 guard + 删字段 + 删 store」，两件事在一次遍历里完成，保证原子性。
- `@Override` 也不做 `PassId`：判定需要 `Ctx`，而 `render_method` 拿不到 `Ctx`。放在 `prepare`/组装（`src/emit/mod.rs:40-`）里算好，写 `MethodDecl.override_annotation`。

### 6.2 String switch 的识别条件（按 kurisu IR-B 写）

实测 IR-B（`--dump=body`，`S1.ret`）的形状是：

```text
seq
  decl A : int                 // 未初始化的合并临时量
  decl S : String = local(arg) // selector 局部（可能有 LVT，也可能没有）
  decl M : int = const(-1)
  decl C : int = local(M)
  assign A = local(C)
  switch (invoke S.hashCode()) {
    case H:
      decl T : int = local(M)  // 注意：又是 -1 的副本
      assign A = local(T)
      if !!invoke S.equals("alpha") {   // 双层 not
        decl K : int = const(0)
        decl U : int = local(K)
        assign A = local(U)
      }
  }
  decl B : int = local(A)
  switch (local B) { case 0: return 1 … default: … }
```

所以判据（全部成立才折）：

1. `Stmt::Seq` 中出现连续的 `[decl ?, decl S = …, decl M = -1, decl C = M, assign A = C, Switch(hashCode)]`，且 `Switch(hashCode)` 的 selector 是 `ExprKind::Invoke`，owner 为 `java/lang/String`、名 `hashCode`、无参、返回 `int`；接收者是 `ExprKind::Local(S)`。
2. 该 switch 的每个 `SwitchCase`（除 default）满足：body 由「可选 `decl T = M` / `assign A = T`」「`if`（条件剥 0..2 层 `!`）为 `S.equals(Const::String)`，then 体是 `[decl K = 常量 int, (可选别名 decl/assign)] assign A = <常量编号>`」组成；允许 javac 的两种极性（`if` 或 `if !`）。
3. 紧接着（允许中间隔一条 `decl B = A`）是第二个 `Stmt::Switch`，selector 是 `local(A 或 B)`；**A/B 在窗口之外无读取点**（用次数检查）。
4. 第二层 switch 的每个 `SwitchCase.keys` 都是 `SwitchKey::Int(k)`，且 `k` 在有映射的集合里；`default` 不需要映射。
5. 至少有一个真实 case（`default-only` 直接跳过，留脱糖）。

命中后：

- 把第二层 switch 的 selector 换成 `ExprKind::Local(S)`（`S` 必须是 `Local`，因为 javac 一定物化；若拿到非 Local 的 selector 就不折）；
- 把每个 `SwitchKey::Int(k)` 换成 `SwitchKey::Str("…")`，按 `k` 的映射展开成多个 key（碰撞），**顺序按 `k` 升序**（= 源码顺序）；
- 删掉 §1.1 的 prelude 与第一层 switch（整段 `Stmt`），`resources`/`default`/`falls_through` 不动。

### 6.3 IR / emit / 契约改动清单

| 面 | 改动 | 位置 |
| --- | --- | --- |
| IR | `SwitchKey::Str(Arc<str>)`；`SwitchCase.keys` 的不变量从「int 升序」改为「int 升序 / Str 按源码顺序」；`Stmt` 的「一个 switch 一种 key」保留 | `src/ir/body.rs:113-152`、`src/ir/CONTRACT.md` §5.1/§7 |
| emit | `case "…":` 渲染（复用 `Constant::String` 的转义）；`Stmt::Switch` 的 key 文案 | `src/emit/render.rs`（`Stmt::Switch` 分支）、`src/emit/CONTRACT.md:292` |
| dump | `SwitchKey::Str` 的 `source_text`（`src/ir/body.rs:131-141`） | `src/ir/CONTRACT.md:1226-1227` |
| assert | `MethodDecl` 无需改；类级：删 `FieldDecl` + 删 `static_init` 里的 `assign X.$assertionsDisabled`；body 级：`If{guard, throw AssertionError}` → `Stmt::Assert` 新变体（或复用 `Stmt::If` 的「脱糖」形态？**建议新变体**，因为 emit 要打 `assert c : d` 一条语法，没有 else） | `src/ir/body.rs`（`Stmt`）、`src/emit/render.rs`、`src/inits.rs` |
| TWR | 无 IR 改动；新增「资源局部在 try 外无读」检查 + 逐个 Try 折叠 | `src/passes/try_resources.rs:566-616` |
| `@Override` | `MethodDecl.override_annotation: bool`；`render_method` 插 `@Override` 行 | `src/ir/unit.rs:118-125`、`src/emit/render.rs:677/745/904` |

### 6.4 涉及模块与 ADR

- `src/passes/`：`string_switch`（新）、`try_resources`（改）；`src/passes/mod.rs` 注册。
- `src/emit/render.rs`：`render_method`（677）、`method_signature`（745）、`method_signature_fallback`（904）、`method_modifiers`（936）、`Stmt::Switch` / `Stmt::Try` 的语句表（`src/emit/CONTRACT.md:285-300`）。
- `src/types.rs`：本票不需要改类型求解；唯一相关的是 `@Override` 的协变返回判定要用 `is_subtype` 的 `Verdict::Yes`（`src/hierarchy.rs:57`）。
- `src/hierarchy.rs`：`@Override` 需要新的「祖先成员存在性」façade；现有 `is_subtype`/`common_supertype`/`printable` 不动。
- ADR 触点：
  - [ADR 0005](../adr/0005-method-budgets.md)：无新增预算字段；assert/string switch 都是结构变换，不计回退级别。
  - [ADR 0009](../adr/0009-exception-synchronized-twr.md)：多资源的「半折」不变量要补进契约；`$closeResource` 口径不变。
  - [ADR 0022](../adr/0022-cross-classfile-synthetic-members.md)：§4 `$closeResource`「不认」继续有效；`$assertionsDisabled` 的字段处置要与 §3 的规则 A 对齐（保留名 + 引用闭包）。
  - [ADR 0023](../adr/0023-inheritance-type-boundary.md) §9：`@Override` 与「成员重解析」两行需要窄化修订（或明确留给 v0.4）。

## 7. 需要 grilling 票裁定的事项

1. **assert 的原子单位**是「类」（§2.3），这意味着一类里只要有一处 guard 不可识别就不还原。要不要放宽成「方法级还原 + 保留字段」？后者不可行（javac 硬错），所以只能是「类级全中」或「全不做」。需要确认。
2. **assert 语句是否新增 `Stmt::Assert`**，还是用 `If + Throw` 的既有形状（脱糖）加上 emit 特判。前者改 IR 契约与 dump，后者让 emit 认一个模式（更脆）。
3. **`<clinit>` 里的 assert 与 `inits` 的先后**：`inits` 现在会把 `<clinit>` 的前导字段存储搬回字段声明（ADR 0009/0012）。assert 的 store 删除必须在 `inits` 折叠**之前**，否则 `$assertionsDisabled` 可能被折叠成字段初值。谁负责（assert 步骤 vs `inits`）需要 [#83](https://github.com/sodekim/kurisu/issues/83) 一起定。
4. **String switch 是否接受 `SwitchKey::Str` 进 IR**：另一个选项是「在 emit 层做替换」（`Stmt::Switch` 的 selector 是 String 时把 int key 换成字符串），但那会把糖逻辑塞进 render，违反「pass 决定形状、emit 只打印」的分层。
5. **`@Override` 做不做**：做就要修订 ADR 0023 §9，并且要决定「接口方法一律不打」是否接受（少打，但省掉 Java 6/8 的接口差异与 Object 方法重声明的判定）。
6. **多资源的折中**：是否允许「内层已折、外层留脱糖」这种形态？本票的结论是**不允许**（它就是 §3.5 的 19 条错误的来源），但 ADR 0009 原文没有把这条写成不变量，需要在规格里补一句。

## 8. 实验记录

### 8.1 String switch

```sh
javac -g -source 8 -target 8 -d out src/S1.java src/S2.java
javap -c -p -cp out S1
```

要点：`S1.collide` 的 2112 分支里链是 `"BB"` 先（源码 `"Aa"` 先）；`S1.fall` 的第一层是 `tableswitch 120..122`；`S1.empty` 是 `hashCode(); pop; switch(-1){}`；`S2.fieldSel` 证明 selector 被物化成局部。

### 8.2 `assert`

```sh
javac -g -source 8 -target 8 -d out src/A1.java src/A2.java src/A3.java src/X1.java
javap -c -p -cp out A1 A2
```

- `A2.andCond`：`getstatic; ifne END; iload_0; ifle THROW; iload_1; ifgt END; THROW: …`
- `A2.orCond`：`getstatic; ifne END; iload_0; ifgt END; iload_1; ifgt END; THROW: …`
- `A2.<clinit>`：两条 assert 直接排在 `putstatic v` 之后。
- `A1.init`：`assert K > 0 : "K"`（常量条件）→ `iconst_3; ireturn`，无 assert。
- `A3$Inner`、`A3$1Local`：各自 `static final boolean $assertionsDisabled`。
- Procyon 的 `A3` 输出回编译失败：`dec/procyon/A3.java:9: error: variable $assertionsDisabled not initialized in the default constructor`（lambda 体里的 guard 没还原，`<clinit>` 的初始化却被删了）。CFR/VF 的 `A3` 输出回编译通过。
- `X1`：`the symbol $assertionsDisabled conflicts with a compiler-synthesized symbol in X1`（2 条）。
- `X2`：`$closeResource` 声明 + 调用 → 编译通过。

### 8.3 TWR

```sh
javac -g -source 8 -target 8 -d out src/T1.java
java -jar cfr-0.152.jar fixt.jar --outputdir dec/cfr       # 崩溃形态见 §3.4
mise x java@temurin-25.0.5+8.0.LTS -- java -jar vineflower-1.12.0.jar fixt.jar dec/vf
java -jar procyon-decompiler-0.6.0.jar -jar fixt.jar -o dec/procyon
target/release/kurisu out -o kunit && javac -d jc kunit/*.java
```

kurisu 的 19 条错误（`javac` 中文输出）：

| 行 | 错误 |
| --- | --- |
| `T1.java:35/40/45` | 找不到符号（内层资源 `i2` 越界） |
| `T1.java:50` | 不兼容的类型：`Throwable` 无法转换为 `InputStream` |
| `T1.java:86…96`、`167…177`、`232…247`、`275…290` | 同上两类（`threeWithCatch`/`withFinally`/`nested`/`custom`） |
| `A2.java:17` | `return;` 出现在静态初始化器里（与 TWR 无关，见 §8.5） |

### 8.4 回编译矩阵

把三家对每个 fixture 的输出单独交给 javac 8（`-source 8 -target 8`，`-J-Duser.language=en` 取英文消息）：

| fixture | CFR | Vineflower | Procyon |
| --- | --- | --- | --- |
| `S1` / `S2` | OK | OK | OK |
| `A1` / `A2` | OK | OK | OK（`orCond` 语义错，但编译通过） |
| `A3` | OK | OK | **FAIL** `variable $assertionsDisabled not initialized in the default constructor` |
| `O1` / `OV1` / `P1` | OK | OK | OK |
| `T1` | **FAIL** `'catch' without 'try'`（`:102`） | OK（但 §3.4 说它丢资源） | OK |

这张表是「参考实现的行为」这一轴的唯一判据：三家的 `@Override` 与 assert/String switch 输出都不会导致编译错，例外只有 CFR 的多资源 + catch（崩溃后输出非法结构）与 Procyon 的 lambda assert（字段初始化被删）。

### 8.5 附带发现（不属本票范围，但要记一笔）

`A2` 的 `<clinit>` 输出在末尾分支打了 `return;`，javac 8 报 `return outside method`（`A2.java:17`）。触发条件是 `<clinit>` 以 `if (…) throw … else return;` 收尾——`assert` 在 `<clinit>` 里正好会造出这个形状。这与 [#83](https://github.com/sodekim/kurisu/issues/83)（静态初始化折叠）同一块地；若 v0.3 还原 `<clinit>` 里的 `assert`，这个错误会随语句被替换而消失，但**没有 assert 的**同类 `<clinit>` 仍然会踩。研究票只记录现象，不在这里定修法。

## 9. 来源

### 9.1 CFR 0.152（`68477be`）

- String switch：`org/benf/cfr/reader/bytecode/analysis/opgraph/op4rewriters/SwitchStringRewriter.java`（`:63-71` 开关、`:94-135` 空形态、`:137-195` 复杂 matcher、`:217-270` 替换、`:246` 缺映射放弃、`:273-280` lvalue 校验、`:344-382` 收集、`:402-420` 字面量校验）；调用点 `bytecode/CodeAnalyser.java:881`；开关定义 `util/getopt/OptionsImpl.java:288-290`。
- `assert`：`bytecode/analysis/opgraph/op4rewriters/AssertRewriter.java`（`:49-104` 入口、`:212-266` 五形态、`:199-210` switch 形态、`:293-300` 前置/无限 assert）；调用点 `bytecode/CodeAnalyserWholeClass.java:489-494`；输出 `entities/Method.java:86/394-395`。
- TWR：`bytecode/analysis/opgraph/op4rewriters/transformers/TryResourcesTransformerJ7.java:30-68`、`TryResourcesTransformerJ9.java`、`TryResourcesTransformerJ12.java`、`TryResourcesTransformerBase.java:49-167`、`TryResourcesCollapser.java:16-45`、`ResourceReleaseDetector.java`。
- `@Override`：`entities/ClassFile.java:976-1021`（`analyseOverrides`）、`:744-759`（`getAccessibleMethodByPrototype`）、`:1294-1360`（bound supers）；`entities/Method.java:587-593`（`isVisibleTo`）、`:86/394-395`（打印）；`entities/classfilehelpers/VisibilityHelper.java:16-45`；开关 `util/getopt/OptionsImpl.java:472-474`。
- 源码根：<https://github.com/leibnitz27/cfr/tree/68477be3ff7171ee17ddd1a26064b9b253f1604f>

### 9.2 Vineflower 1.12.0（`b827398`）

- String switch：`org/jetbrains/java/decompiler/modules/decompiler/SwitchHelper.java`（`:219-298` 替换、`:405-466` 合成 dup 变量、`:514-566` 映射、`:568-604` 合成 key 丢弃、`:883-1010` 四变体与 `isValid`、`Split` `:1022`、`InlineSplit` `:1037`、`NullableSplit` `:1061`、`Merged` `:1108`）。
- `assert`：`modules/decompiler/AssertProcessor.java`（`:24-52` 入口、`:74-92` 接口清理、`:123-260` 替换、`:263-272` `AssertionError`、`:296-382` 条件、`:384-405` 字段判定）；`modules/code/MethodPropertiesProcessor.java:38-67`（字段发现）；`modules/decompiler/ExprProcessor.java:758-762`（未能还原的注释）。
- TWR：`modules/decompiler/TryWithResourcesProcessor.java`（`:24-105` J8 形态、`:107-303` J11 形态、`:304-330` `isValid`、`:422-436` `findResourceDef`、`:438-449` `isCloseable`）；`modules/decompiler/TryHelper.java:51-64/69-127`（合并）；`modules/decompiler/stats/CatchStatement.java:145-165`（多资源打印）。
- `@Override`：`main/ClassWriter.java:1144-1160`（门槛与打印）、`:1871-1911`（`searchForMethod`）；`code/BytecodeVersion.java:28-30`；`main/extern/IFernflowerPreferences.java:214/453`。
- 源码根：<https://github.com/Vineflower/vineflower/tree/b8273988af850e8cfb234ca08d129058502b032f>

### 9.3 Procyon 0.6.0（`05ff703`）

- String switch：`com/strobel/decompiler/languages/java/ast/transforms/StringSwitchRewriterTransform.java`（`:42-124` 模式、`:129-279` 判定与替换）。
- `assert`：`.../transforms/AssertStatementTransform.java`（`:42-86` `ASSERT_PATTERN`、`:90-112` 字段赋值模式、`:136-190` 删赋值、`:191-255` 还原）。
- TWR：`.../transforms/TryWithResourcesTransform.java:40-180`（J7 形态）、`NewTryWithResourcesTransform.java:38-203`（新形态）、`:241/513`（Java 9 资源表达式）。
- `@Override`：`.../transforms/AddStandardAnnotationsTransform.java:95-146`；`com/strobel/assembler/metadata/MetadataHelper.java:1798-1865`（`isOverride`）。
- 源码根：<https://github.com/mstrobel/procyon/tree/05ff703eafbbbc6afa0484946f5a3f2c83d773bb>

### 9.4 javac

- 形态 A/B、`$closeResource` 门限与形态：`jdk10u` `src/jdk.compiler/share/classes/com/sun/tools/javac/comp/Lower.java` `:118`、`:1635`、`:1642-1677`、`:1691-1715`、`:1719-1745`（<https://github.com/openjdk/jdk10u/blob/master/src/jdk.compiler/share/classes/com/sun/tools/javac/comp/Lower.java>）。
- JDK 25 的 `Lower` 已无 `$closeResource` 生成：`src.zip!jdk.compiler/com/sun/tools/javac/comp/Lower.java:1648-1657`。
- `@Override` 是 `RetentionPolicy.SOURCE`：`java/lang/annotation/Retention` + `java/lang/Override` 的源码（JDK 8 `src.zip`）。
- 保留名冲突：`$assertionsDisabled` 与 `assert` 同文件 → `compiler-synthesized 字段冲突`（实测，§8.2）。

### 9.5 kurisu

- `src/passes/mod.rs:19-66`（`PassId::ALL`）、`src/passes/try_resources.rs:1-40`（契约注释）、`:566-616`（`fold_outer`/`Shape`）。
- `src/ir/body.rs:105-152`（`SwitchCase`/`SwitchKey`）、`:152-166`（`Catch`/`Resource`）。
- `src/emit/CONTRACT.md:100-120`（规则 A/B）、`:285-301`（语句渲染表、`Switch` key 说明）；`src/ir/CONTRACT.md:688`（switch 不变量）、`:1242`（pass 注册表）。
- `src/model/synthetic.rs:167-190`（`SyntheticFamily`/`family`）、`src/model/ctx.rs:62-79`（`Ctx`）、`src/model/mod.rs:296-305`（`MethodInfo.flags`）。
- `src/hierarchy.rs:42-160`（`is_subtype`/`common_supertype`/`printable`）、`src/inits.rs:19-23`（`fold`）、`src/emit/render.rs:677/745/904/936`、`src/ir/unit.rs:118-125`。
- `docs/adr/0009-exception-synchronized-twr.md`、`docs/adr/0022-cross-classfile-synthetic-members.md`、`docs/adr/0023-inheritance-type-boundary.md` §9、`docs/adr/0005-method-budgets.md`；`docs/spec/kurisu-v0.2.md` §5.6/§12.1。
