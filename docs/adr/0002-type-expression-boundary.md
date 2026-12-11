# 类型与表达式恢复的 v0.1 边界

[#4](https://github.com/sodekim/kurisu/issues/4) 给了三家反编译器的策略比较，[#6](https://github.com/sodekim/kurisu/issues/6) 定了 IR 形状，但「类型推断做多深、糖还原做多少、哪一步失败就放弃」一直没有线。本 ADR 把 v0.1 划成一句话：**窄原始类型只还原有声明证据的部分，泛型只作打印注记；表达式糖只在形状唯一时还原；任何一层失败都降级为显式等价，绝不输出不可编译的 Java。** 逐条决策见下，能力表在 §16，降级阶梯在 §17。

> **v0.2 修订（[ADR 0023](./0023-inheritance-type-boundary.md)）**：类池可用后，§1/§13 的引用 cast 判定与三元/phi 的类型由 ADR 0023 细化——合并点类型优先、三值子类型判定、可打印公共上界。窄原始、装箱门、`Signature` 打印层不变。

## 决策

### 1 类型宽度：引用取最具体，原始取最宽

同一个 `TypeVar` 求出的类型（`resolved`）按两类处理：

- **引用类型**取「可证的最具体类型」——`lower` 与 `upper` 在擦除格里可比较时取 `lower`，不可比较时取 `upper` 并在使用点补 cast。这是缺 LVT 时仍能输出 `String s` 而不是 `Object o` 的唯一来源。
- **窄原始类型**（`boolean`/`char`/`byte`/`short`）只在有**声明证据**时使用：字段/参数/返回的描述符、LVT 描述符、`baload`/`bastore` 的数组元素类型。没有声明证据一律用 `int`，在使用点按目标类型补 cast。理由是窄类型猜错改变的是**重载选择**（`f(char)` vs `f(int)`），那是语义错误，不是可读性问题。
- `boolean` 额外要求**所有**使用点都是布尔语境（分支条件、`Z` 形参/返回/字段、`&&`/`||` 操作数）；有一个使用点是算术或 `int` 上下文就退回 `int`。
- `TypeRef::Unknown` 永不出现在输出里：无从证明时落 `Object`（引用）或 `int`（原始），并记诊断。

### 2 StackMapTable 只补缺，不裁决

帧是**软约束**，权限被限定为三条：

1. 只在声明候选为 `Unknown` 处提供引用类型、`null`、`uninitialized(offset)`；
2. **不收窄也不放宽**已有声明（LVT 说 `Object o`，帧说 `String`，照样输出 `Object`）；
3. 帧里的 `int` 一律不入类型格——否则 `boolean/char/short` 会被统一成 `int` 后再也分不出来。

与声明冲突时丢弃该帧并记 `DropFrame` 诊断；帧缺失、解析失败、`offset_delta` 累计出错都不致命（`rt.jar` 仅约 24% 方法有 LVT 而帧几乎总有，但帧的覆盖范围只有基本块入口，粒度只到验证类型）。

帧的第二个用途在表达式层：`uninitialized(offset)` 是 `new + dup + <init>` 糖的唯一可靠判据（§6）。

### 3 内联与物化

对每个值 `v`，当它要被写进语句时：

```
inline(v) 当且仅当 uses(v) == 1 且 move_is_legal(v)
       或   effects(v) == PURE 且 cost(v) <= INLINE_COST_LIMIT
否则 materialize(v)：在定义点生成 t<k> = <v>，所有使用点替换为本地读
```

- **源码变量永不内联**：`VarInfo.range` 有值（LVT 覆盖）的变量只做重命名与合并，不参与折叠。合成变量（物化出来的栈临时）才参与。
- `move_is_legal` v0.1 取最保守版：同一基本块内；定义点到使用点之间没有调用、字段写、数组写、monitor；不跨 `try` 边界。跨块一律物化。
- `INLINE_COST_LIMIT` 的语义是「只允许常量、局部变量、字段读被复制」，具体常数归 [#18](https://github.com/sodekim/kurisu/issues/18)。
- 内联不得改变 `bci` 顺序：后定义的值不能出现在先定义的值之前。

`dup` 在这里被彻底消化：它只是让 `uses(v)` 变成 2，走「纯才复制、否则物化」这一条，不复制子树。

### 4 降级阶梯与拒绝

```
糖形态 → 显式等价（临时变量/显式 if/显式迭代器/显式 StringBuilder/匿名类）
       → 控制流回退（labeled break/continue、labeled block、dispatcher）
       → 拒绝（方法级占位体 + 诊断）
```

- **`goto` 只救控制流，救不了表达式与类型。** 表达式/类型层没有第三级以下的兜底。
- 拒绝是**方法级**的：该方法返回 `DiagError(Unrepresentable)`，emit 给一个可编译的**占位体**（`throw new UnsupportedOperationException("kurisu: Unrepresentable")`，形状见 `src/ir/CONTRACT.md` §7.1），类的其余成员照常输出；进程退出码 4。
- **禁止语句级「注释 + 空操作」**：那会产出能编译但静默错的方法，比明确的占位体更危险。

### 5 与输出层共享的类型模型边界

- `types` 是**唯一**的类型决策点，也是唯一写 `TypeVar.resolved` 的地方；`passes` 只消费。
- cast、varargs 打包、装箱/拆箱的形态选择都归 `passes`，落成 `ExprKind::Cast` / `ExprKind::Invoke` 节点。
- `emit` 只按 `resolved` 的 `TypeRef` 打印：基本类型名、嵌套类短名（`Outer.Inner`）、字符串转义、表达式括号。**不推断、不插 cast、不改宽窄。**
- 泛型实参「能不能打印、怎么打印」归 [#11](https://github.com/sodekim/kurisu/issues/11)；本 ADR 只要求 `TypeRef` 具备承载能力（§18）。

### 6 糖清单

| 糖 | v0.1 | 形状判据 | 失败降级 |
| --- | --- | --- | --- |
| `new + dup + <init>` | ✅ | 同一 `uninitialized(offset)` 的 `new` 与 `<init>`，中间无使用 | `new T()` + 单独构造调用 |
| 三元 `?:` | ✅ | 钻石形；两支都只有单赋值/单返回，无额外语句 | 保留 `if/else` |
| 短路 `&&`/`\|\|` | ✅ | 第二条条件的唯一前驱是第一条的某个分支 | 保留嵌套 `if` |
| 字符串拼接 `+` | ✅ | `new StringBuilder` → `<init>` → `append*` 链完整、无别名逃逸 | 保留显式 `StringBuilder` |
| 增强 for（数组） | ✅ | 规范形状 + 体内不写数组/索引 | 索引循环 |
| 增强 for（集合） | ✅ | 规范形状 + 体内不写迭代器/集合 | 显式 `Iterator` 循环 |
| 数组初始化 `new T[]{…}` | ✅ | 连续 `0..n-1` 赋值、数组无其他使用 | `new T[n]` + 逐元素赋值 |
| `x++` / `x += k`（语句位置） | ✅ | 目标是无别名的局部槽位 | `x = x + 1` / `x = x + k` |
| `x++` 作为**值**（`y = x++`） | ❌ | — | `y = x; x = x + 1;` |
| `a[i]++` / `o.f++` | ⚠️ 仅语句位 | 读-加-写同址、无别名冲突、无副作用重排 | `a[i] = a[i] + 1` |
| `assert` | ❌ | — | 保留 `if (!c) throw new AssertionError()` |

`x++` 不作物值是刻意的：IR-B 的 `ExprKind` 没有自增节点，硬加会逼 `convert` 复制子树，正好破坏值 DAG 的 `uses` 语义。

### 7 窄化指令不是声明证据

`i2c`/`i2b`/`i2s` 是**值级别**证据，不是槽位级别的声明。`int i = (char) x` 与 `char c = (char) x` 都编译出 `i2c; istore`。因此 v0.1：保留显式 cast，声明仍按 §1 取 `int`，除非另有声明证据。

### 8 装箱/拆箱的还原门

`Integer.valueOf(x)` 与自动装箱的字节码完全相同。还原的门是「使用点的声明类型给得出唯一目标」：变量声明、字段类型、形参类型、返回类型是包装类型时，还原成装箱形式；否则保留显式 `valueOf`/`xxxValue`。判据与 §1 的「声明优先」同源。

`==`/`equals` 两侧不还原：显式 `intValue()` 与自动拆箱的 NPE 点不同，还原会让读者误判哪一侧可能抛。

### 9 糖是 IR-B passes，轮次有界

- `convert` 只产出 `If`/`While`/`Switch`/`Try` 骨架，不产糖。
- 糖按固定顺序跑：`new+<init>` → 短路 → 三元 → 字符串拼接 → 循环形态 → 数组初始化 → 自增/复合赋值。
- `types` 在糖之前跑一遍**粗解**（供糖判断元素类型/参数类型），糖之后跑**细解**（定声明、插 cast）。
- 轮数用契约里的 `max_sugar_rounds = 8`；不收敛就停在当前形态并记 `SugarDiverged`，不无限迭代。

理由：糖失败要能单独 golden，`convert` 内做糖会让折叠与结构化耦合在同一函数里——正是 ADR 0001 拒绝单段 IR 的原因。

### 10 字符串 `switch` 与枚举 `switch`

两者都编译成 `getstatic $SwitchMap` → `hashCode()`/`ordinal()` → `tableswitch`。

- **字符串 switch**：不还原；降级为等价 `if/else` 链（逐项 `s.equals("…")`），可编译、语义一致。
- **枚举 switch**：不还原；保留降级形态 `switch ($SwitchMap[x.ordinal()])`，需要把 synthetic 静态字段一起输出。这类字段的打印策略归 [#11](https://github.com/sodekim/kurisu/issues/11)。（**已由 [ADR 0011](./0011-nested-class-synthetic-members.md) §7 修正**：JDK 8 把 `$SwitchMap` 放在合成类 `<Top>$1` 里，单类输入下不可保留，引用它的方法级拒绝 `NestUnresolved`。）
- **不拒绝方法**：字符串 switch 在 Java 8 代码里太常见，一遇就拒绝方法会让 fixture 过不去；枚举 switch 在单类输入下只能拒绝（ADR 0011 §7）。

还原真实的 `switch (s)` 需要跨方法追踪 `$SwitchMap` 的初始化与使用，是 v0.2 的活。

### 11 Signature 不进类型格

描述符是擦除类型（`List`），`Signature` 是泛型类型（`List<String>`），二者不在同一个格里。因此：

- `Signature` **不参与**上下界比较与 LUB，`TypeVar` 只旁挂一个 `Option<SignatureRef>`；
- 只在**声明打印**处附上泛型实参（变量、字段、返回、参数）；
- 签名与描述符不兼容时丢弃签名并记诊断，不致命。

一旦泛型进格，LUB 就要处理 capture 与通配符，而 §14 已确定 v0.1 不做这些——把泛型关在打印层，格保持擦除。

### 12 LVT 区间 → 变量合并

一条 LVT 记录 `(slot, start_pc, length)` 覆盖多个 SSA 版本（`for (int i…)` 的 `i` 就是典型）。v0.1 做**变量合并**：同一记录覆盖的所有版本在 IR-B 上折成一个可赋值变量（一次 `VarDecl`、多次 `Assign`）。条件：

- 类型可统一到同一擦除类型；
- 每个版本的使用都在其支配范围内（栈 SSA 已保证）；
- 没有版本在区间外被读。

失败则退回「每版本独立命名」（`i`、`i_2`、`i_3`，后缀自 `_2` 起）并记 `CoalesceFailed`。合并是独立的 IR-B pass `coalesce`，在命名 pass 之前跑——这样 `VarInfo.range` 还是原始 LVT 证据。后缀规则与命名细节已被 [`docs/adr/0006-local-naming.md`](0006-local-naming.md) 覆盖（原文写作 `i`、`i_1`）。

不合并等于放弃 LVT 唯一的语法价值：`-g` 编译的循环变量会退化成 `i/i_1/i_2`。

### 13 cast 插在使用点，朝目标类型

每个使用点都有唯一**目标类型**：

| 使用点 | 目标类型 |
| --- | --- |
| 变量声明 / 赋值 | 变量声明类型 |
| 方法实参 | 形参描述符类型 |
| `return` | 返回描述符类型 |
| 字段写 | 字段描述符类型 |
| 数组 `store` | 元素类型 |
| 三元某支 | 另一支的类型（擦除 LUB） |

**只在不能隐式转换时才插 cast**：宽化、向上转型不插；窄化（`int` → `char` 形参）、不相关引用类型、`Object` → 具体类必须插。

cast 到形参类型同时保护重载选择：方向是「贴住已解析的那个描述符」，因此不需要枚举重载集合。装箱/拆箱不在这里插 cast，走 §8 的门。`(String) null` 这类合法宽 cast 不做额外处理。

### 14 显式不做的类型能力

| 能力 | v0.1 | 降级形态 |
| --- | --- | --- |
| 泛型实参推断（`new ArrayList<>()`） | ❌ | 擦除类型 + raw `new ArrayList()`，或照抄 `Signature` 实参 |
| 交集类型 / capture / 通配符求解 | ❌ | 擦到第一个上界，记诊断 |
| 跨方法类型传播 | ❌ | 只信 `Ctx` 给的描述符，未知即 `None` |
| `MethodParameters` 参数名 | ❌ | `p0..pn`（[ADR 0006](0006-local-naming.md) §2） |
| 注解 / 类型注解输出 | ❌ | 丢弃，记诊断 |
| `Signature` 参与类型格 | ❌ | §11 |
| `null` / nullness 分析 | ❌ | `Unknown` 不输出，落 `Object` |
| 数组协变推断 | ❌ | 元素类型取 `anewarray` 描述符 |
| `raw` type 的 `@SuppressWarnings` | ❌ | 只保证可编译，不管告警 |
| `char/byte/short` 精确窄化 | ⚠️ 仅声明证据 | `int` + 显式 cast（§1、§7） |
| `boolean` 还原 | ✅ 全使用点布尔语境 | `int`（§1） |

最后两行是 v0.1 **唯一**做的窄化。这条比任何单行都重要：其余一律擦除。

### 15 证据优先级

| 证据 | 层级 | 能定 | 不能定 |
| --- | --- | --- | --- |
| 描述符（成员引用、`LDC`、`checkcast`、`new`、`anewarray`、indy 描述符） | 1 | 声明类型、使用点目标类型 | 中间值 |
| LVT 描述符 | 2 | 槽位声明类型、名字、区间 | 泛型实参（LVTT 的签名另走旁路） |
| `StackMapTable` 帧 | 3（软） | 块入口的引用类型、`null`、`uninitialized` | 窄原始类型；入口之外的指令 |
| 上下界格 | 4 | 中间值的最低可编译类型 | 无声明证据时的精确窄化 |
| `Signature` | 旁路 | 只打印泛型实参 | 不参与格 |

对 [#4](https://github.com/sodekim/kurisu/issues/4) 结论的修订只有一处：`Signature` 从「优先级第 2 的层」退为「不进格的打印注记」，因为擦除类型与泛型类型不同格，放进同一个上下界格会让 LUB 立刻需要 capture。

## 16 能力表（速查）

- **类型**：引用类型推断到最具体可证；窄原始类型只认声明证据；泛型只打印；未知落 `Object`/`int`。
- **表达式**：`dup` 折叠为「一次使用内联 / 多次使用且纯才复制 / 否则物化」；源码变量永不内联。
- **糖**：§6 表中 ✅ 八行 + ⚠️ 一行；❌ 两行。
- **控制流糖**（三元、短路、增强 for、switch 形态）输出的是 `if`/循环/Switch 的等价形态，还原失败不改变可编译性。
- **拒绝**：只有「无法表达为合法 Java」才拒绝，粒度是方法级占位体。

## 17 降级阶梯

| 层 | 形态 | 谁负责 |
| --- | --- | --- |
| 1 | 糖形态（`s += 1`、`for (T x : xs)`、`a ? b : c`） | 糖 passes |
| 2 | 显式等价（临时变量、显式 `if`、显式 `Iterator`、显式 `StringBuilder`、匿名类） | `convert` + passes |
| 3 | 控制流回退（labeled `break`/`continue`、labeled block、dispatcher） | `structure`（#7） |
| 4 | 拒绝（方法级占位体 + `Unrepresentable`，退出码 4） | `convert`/`emit` |

`goto` 只存在于第 3 层，且只救控制流。表达式/类型层失败直接跳到第 4 层，没有中间形态。

## 18 与契约的差异

`src/ir/CONTRACT.md` 只加两处形状，其余是注释级别的语义澄清：

1. `TypeVar.signature: Option<SignatureRef>`——声明处的泛型签名，只供打印，不参与上下界比较。
2. `model::TypeRef` 增加 `Parameterized { raw: ClassRef, args: Vec<TypeRef> }`——只表示可打印的泛型实参；`lower`/`upper`/`resolved` 里不得出现这个变体。

`VarInfo.range` 的语义被明确为「LVT 区间，`coalesce` pass 的证据」，不新增字段：`range.is_some()` 即「源码变量」。

## 考虑过的选项

- **引用类型也取上界（`Object` + 处处 cast）**：被拒。可读性崩，且浪费 `StackMapTable` 与 LVT 唯一能给的具体类型。
- **泛型进格（`Parameterized` 参与 LUB）**：被拒。立刻需要 capture 与交集类型，超出 v0.1 预算，见 §11。
- **帧可以收窄声明**：被拒。会误删 `checkcast`、改写 `Object` 语义。
- **语句级降级（注释 + 空操作）**：被拒。产出能编译但静默错的方法，比显式占位体危险。
- **`emit` 局部补 cast**：被拒。类型决策分叉到两处，语句树 golden 失去意义。
- **不做变量合并**：被拒。`-g` 类的循环变量退化成 `i/i_1/i_2`，LVT 白读。
- **字符串/枚举 `switch` 还原**：被拒（v0.2）。需要跨方法追踪 `$SwitchMap` 的初始化与使用。
- **`x++` 作值**：被拒。IR-B 没有自增表达式节点，加节点会逼 `convert` 复制子树。

## 后果

- 糖成为一组固定顺序的 IR-B passes，`convert` 保持「只做折叠 + 骨架」的单一职责。
- `coalesce` 是新增 pass，排在命名之前；`VarInfo.range` 因此变成有消费方的字段。
- 诊断的四个新原因码 `DropFrame`/`CoalesceFailed`/`TypeWidened`/`SugarDiverged` 已在 `src/ir/CONTRACT.md` §7 注册（`warn` 级）；单方法失败走 `Unrepresentable` + 占位体（退出码 4）。
- [#11](https://github.com/sodekim/kurisu/issues/11) 需要接：泛型实参打印、`$SwitchMap` 等 synthetic 静态字段的打印策略（`$SwitchMap` 那半已由 [ADR 0011](./0011-nested-class-synthetic-members.md) 修正：字段在合成类 `<Top>$1`，v0.1 不输出）。
- [#18](https://github.com/sodekim/kurisu/issues/18) 需要接：`INLINE_COST_LIMIT` 的常数；本 ADR 只定语义（只允许常量/局部/字段读被复制）。
- [#12](https://github.com/sodekim/kurisu/issues/12) 的 fixture 要覆盖 §6 每行的正例与降级例；拒绝路径单独做反例 fixture（断言占位体文本 + 原因码），不进「必须语义等价」的正例集。
