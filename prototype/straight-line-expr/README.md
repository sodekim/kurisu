# 原型：直线代码的表达式重建

> wayfinder 票：[#15 原型：直线代码的表达式重建](https://github.com/sodekim/kurisu/issues/15)
> 一次性原型，不合并、不进产品树。分支 `prototype/straight-line-expr`。
> 依据：[#6 IR 形状与模块边界](https://github.com/sodekim/kurisu/issues/6)、[#8 类型与表达式恢复的 v0.1 边界](https://github.com/sodekim/kurisu/issues/8)。

## 要回答的问题

对**无分支方法**（算术、局部变量、字段、方法调用、`new`、数组），从真实 Java 8 `.class` 出发：

```
cafebabe 解析 → 栈模拟 → Value DAG（栈 SSA） → 内联/物化 → 表达式树 → Java 8 源码
```

产出的源码能否被 `javac 8` 重编译、运行结果是否与原类一致、读起来是否还像 Java？失败模式在哪里？

刻意不做：CFG / 结构化 / `if` / 循环 / 异常表、糖 pass（`+=`、`++`、数组初始化、varargs、字符串 `+`）、类型格与 cast 求解、import 策略、嵌套类。

## 运行

```bash
# 需要 mise（temurin-8）、cargo、Git Bash
./check.sh
```

`check.sh` 依次做：javac 8 编译 `samples/` → 逐类生成源码 → javac 8 编译生成源码 → 同一份 `Probe` 分别跑原类与生成类并 diff 输出 → 分支方法拒绝探针 → `LocalGet` 跨 store 探针 → `-g:none` 回退 → 打印一个方法的 DAG。产物都在 `work/`。

单独跑：

```bash
cargo build --release
./target/release/straight-line-expr --out out path/to/Foo.class
./target/release/straight-line-expr --dump path/to/Foo.class   # 值 DAG + 事件打到 stderr
```

退出码：`0` 全部方法重建成功；`4` 有方法被拒绝（ADR 0002 §4 的方法级拒绝），被拒方法输出可编译占位体；`1` 解析/IO 失败。

## 管线

原型按 [#6](https://github.com/sodekim/kurisu/issues/6) 的两段式 IR 缩水实现，数据形状直接对应契约：

| 阶段 | 原型 | 契约 |
| --- | --- | --- |
| lift | `ByteCode.opcodes` 顺序模拟操作数栈；`Value { op, args, ty, bci }`，`dup` 只重复 `ValId` | IR-A：`ValueDag` + 栈 SSA |
| convert | 每个 `*store` / `putfield` / `invokestatic` 变成一条 `Event`；`uses>1` 的值物化为 `tN` | `ValueArena` → `Stmt`/`Expr` |
| emit | 表达式树按 Java 优先级打印；局部变量名取 LVT，缺失回退 `argN`/`vN` | IR-B → Java 源码 |

关键规则（与 ADR 0002 §3 一致，原型里唯一实现的一条判定）：

```
needs_temp(v) = uses(v) > 1 且 op ∉ { Const, LocalGet }
```

其余值全部在使用点内联；临时变量在定义 bci 之后、第一个 `bci ≥ def.bci` 的事件之前声明，保持 bci 顺序。因为只处理单基本块，没有 Phi、没有跨块物化。

## 样本

`demo/` 下 9 个手写类，共 **48 个方法体**（含 9 个构造器，其中 8 个是 javac 为缺省构造器生成的）：

| 类 | 覆盖 |
| --- | --- |
| `Arith` | int/long/float/double 算术、位运算、移位、`i2b/i2c/i2s`、常量、`static final` |
| `Locals` | 参数、局部变量重赋值、`iinc`（`+=` / `++`）、多读局部变量 |
| `Fields` | 实例字段读写、静态字段读写、`this.x`、复合字段赋值、字段读参与表达式 |
| `Calls` | 静态/实例/接口调用、链式调用、`void` 调用语句、传参 |
| `Alloc` | `new` + `<init>` 参数、`StringBuilder` 链、`Object[]` 初始化、二维数组、`new Point(...)` |
| `Arrays` | `newarray`/`anewarray`/`multianewarray`、元素读写、`length`、`char[]`、`byte[]`/`long[]` 初始化 |
| `Casts` | `checkcast`、装箱/拆箱调用、`instanceof`、`String.class` |
| `Strings` | 字符串 `+`（`StringBuilder` 链）、显式 `StringBuilder`、转义字面量、varargs `String.format` |
| `Point` | 显式两参构造器 + 实例字段 |

`probes/probe/Branchy.java` 是分支方法的拒绝探针；`probes/probe/Hazard.java` 是语义漂移探针（见失败模式 1）。

## 结果

| 检查 | 结果 |
| --- | --- |
| 9 个生成源文件被 javac 8 编译 | **9/9 通过** |
| 原类 vs 生成类运行 `Probe`（37 行输出） | **完全一致**（算术、字段、数组、装箱、字符串、异常路径都覆盖） |
| 48 个方法体重建 | **48/48**，无一个落占位体 |
| 合成临时变量 | **4 个**，全部来自数组打包（`Object[]` / `byte[]` / `long[]` 初始化 ×3、varargs 打包 ×1）；算术/局部变量/字段/调用代码 **0 个** |
| 分支方法（`Branchy`） | 拒绝，进程退出码 4，占位体 `throw new UnsupportedOperationException("kurisu: …")` 仍被 javac 8 编译 |
| `LocalGet` 跨 store 探针（`Hazard`） | 编译通过，运行结果 **12 → 4**，语义漂移（预期失败） |
| `-g:none`（无 LVT） | 参数退化为 `argN`、局部变量退化为 `vN`，生成源码仍编译通过 |

## 可读性

多数直线代码读起来接近源码（`work/gen/demo/*.java`）：

```java
// Locals.chain(int n)          原：a += 7; a++;
int a = n + 1;
a = a * 2;
a = a + 7;
a = a + 1;
return a;

// Fields.describe()            原：label + ":" + x
return new StringBuilder().append(this.label).append(":").append(this.x).toString();

// Locals.squareSum(int a,int b) 原：int t = a + b; return t * t;
int t = a + b;
return t * t;

// Calls.apply(int v)           原：twice(v) + Math.abs(v - 7)
return Calls.twice(v) + Math.abs(v - 7);
```

优先级打印正确：`Arith.mix` 的 `(sum & 0xF0) | (a << 2) ^ (b >> 1)` 输出 `sum & 240 | a << 2 ^ b >> 1`（Java 里 `&` > `^` > `|`，结合性与原意一致），`Arith.real` 的 `(double) (float) x` 变成 `(double) ((float) x)`。

不像源码的地方，全部是"糖缺失"，不是表达式重建错误：

```java
// Fields.bump：this.x += delta;      → this.x = this.x + delta;
// Alloc.freshPair：new Object[]{…}  → Object[] t0 = new Object[2]; t0[0]=…; Object[] pair = t0;
// Strings.fmt：String.format(fmt, a, b) → Object[] t0 = new Object[2]; …; String.format(fmt, t0)
// Alloc.builder：sb.append('!')       → sb.append((char) 33)
```

## 失败模式

### 1. `LocalGet` 跨 store 内联会改语义（编译看不见）

`probes/probe/Hazard.java`：

```java
public int f(int x) { return x + (x = 2); }
```

原类输出 `12`，生成源码：

```java
public int f(int x) {
    x = 2;
    return x + 2;
}
```

输出 `4`。原因是 `x` 的第一次读在 `x = 2` 之前（bci 更小），但内联把这次读挪到了 `return` 处。

- ADR 0002 §3 的 `move_is_legal` 只列了调用、字段写、数组写、monitor、`try` 边界，**没有列同槽位局部变量写**。
- 规格需要补一条：`LocalGet` 的内联要求定义点到使用点之间没有对**同一 `LocalId` 槽位**的写；否则物化（或在定义点物化该读）。
- 这条 bug 在编译期完全不可见，只有运行 diff 抓得住——支持 #12 的"重编译后运行 diff"作为语义门，而不是 parse/compile 门。

### 2. 窄化类型的证据在目标类型上，不在指令上

`sb.append('!')` 编译成 `bipush 33; invokevirtual append(C)`：**没有 `i2c`**。只有 `append` 的参数描述符能区分 `append(char)` 与 `append(int)`。原型把调用参数、赋值、返回、数组元素的"目标类型"传给表达式打印，才输出 `(char) 33`。

- 确认 ADR 0002 §7 的判断（`i2c/i2b/i2s` 不是声明证据），并补一条：常量折叠会擦掉窄化指令，**目标类型（形参/字段/返回/LVT/数组元素）是常量窄化的唯一证据**。
- `boolean` 同理：`invokestatic f(Z)` 传 `iconst_1` 时必须打印 `true`。

### 3. 糖缺失是主要可读性缺口，但基形可编译

| 源码 | 生成 | 影响 |
| --- | --- | --- |
| `x += k` / `x++`（语句位） | `x = x + k` / `x = x + 1` | 可读性；ADR 0008 已列为 IR-B pass |
| `this.x += delta` | `this.x = this.x + delta` | 同上 |
| `new T[]{…}` | `new T[n]` + 临时变量 + 逐元素赋值 | 多一个临时变量 + 一次别名拷贝 |
| `String.format(fmt, a, b)` | `Object[] t0 = new Object[2]; …; format(fmt, t0)` | varargs 打包可见 |
| `a + "-" + n` | `new StringBuilder().append(a).append("-").append(n).toString()` | 语义等价，可读性下降 |
| `String... xs` | `String[] xs` | 生成类内部仍按显式数组调用，可编译；外部源码兼容性丢失 |

**48 个方法体只产生 4 个合成临时变量，全部在数组打包/varargs 处。** 这给 #8 的 `uses>1 → 物化` 规则一个正面的经验：直线代码里算术、字段、调用、局部变量都不需要临时变量；`INLINE_COST_LIMIT` 在 v0.1 主要影响"被 `dup` 的字段读"，而不是常量/局部变量（后者本来就允许复制）。

### 4. 构造器与 `super()`

- javac 给每个缺省构造器生成 `aload_0; invokespecial Object.<init>`；原型把它和 `invokespecial <this>.<init>` 都识别成 `CtorChain`，`Object.<init>()` 打印 `super();`，`Point(int,int)` 可编译。
- `this(...)` 链（`invokespecial <this>.<init>`）代码路径已实现但样本未覆盖。
- 与 #14 相同的边界仍在：`super(args)` 或隐式 `super()` 要求父类有可访问的对应构造器，单类输出无法自证。构造器的 `return;` 是 javac 重编译后自动出现的，无害。

### 5. `<clinit>` 与字段初始化被丢弃

原型跳过 `<clinit>`：静态字段初始化、静态块都不输出。`Arith.BASE` 只是因为有 `ConstantValue` 才打印成 `static final int BASE = 3`。非 `ConstantValue` 的静态字段在生成类里是 0/null。

- 地图 **Not yet specified** 里的"构造器、`<clinit>`、字段初始化的源码形态"确实挡住了完整的直线代码重建；规格需要先定 `<clinit>` 的归属（类级 `Stmt`？合并进字段初始化？）。
- 实例字段初始化跑在构造器里，原型能看到 `putfield` 并原样输出，反而没有这个问题。

### 6. 只剩描述符的签名

`List<String>` → `List`、`Class<?>` → `Class`（`Calls.java` 编译时有 unchecked 警告），`String...` → `String[]`。这与 ADR 0002 §11（Signature 只做打印注记）一致，但原型证明：

- 泛型不进类型格不影响可编译性，只影响外观与 unchecked 警告；
- `ACC_VARARGS` 不在描述符里，**必须从方法访问标志单独读出**，否则外部调用点用 varargs 语法会编译失败（生成类内部因总是显式传数组而侥幸通过）。

### 7. 拒绝边界

分支、`tableswitch`/`lookupswitch`、`athrow`、monitor、`invokedynamic`、`ldc` 的 MethodHandle/MethodType/Dynamic、`StringBytes`（CESU-8）都按方法级拒绝，退出码 4，其余成员照常输出。占位体可编译，行为符合 ADR 0002 §4。

### 8. 求值顺序与物化位置

临时变量在定义 bci 之后、下一个事件之前声明，48 个方法体的运行结果与原类一致，说明"定义 bci 顺序 + 递归括号打印"足以保住直线代码的求值顺序。原型没有 `try`/异常边，异常抛出点是否随物化移动未验证（#7/#12 的范围）。

### 9. 未覆盖的指令与形状

- 六个 `dup*` 形式都实现了，样本只实际触发 `dup` 与 `dup2`（`new`、数组初始化）；`dup_x1/x2`、`swap` 无样本。
- 字段读被 `dup`（`getfield; dup`）在样本里没有出现；按 `uses>1` 规则会物化为临时变量，语义安全但可能过度物化。
- 槽位复用（不同作用域共用 slot）没有样本（无分支）；ADR 0002 的 coalesce pass 仍是必需的。
- 接口、enum、注解类型、嵌套类输出、import 策略都不在原型范围。

## 对规格的含义

1. **`move_is_legal` 必须包含同槽位局部变量写**（失败模式 1），否则值 DAG 的最基本内联就会产出语义错误代码。这条应进 ADR 0002 §3。
2. **目标类型驱动的常量窄化**（失败模式 2）应写成独立规则：调用参数、赋值、返回、数组元素、字段写都带 `expected: TypeRef`，常量打印时按 expected 插 `(char)/(byte)/(short)` 或 `true/false`。
3. **糖的顺序不变**（ADR 0002 §9 已定），但规格要明确：数组初始化、varargs、字符串 `+` 的基形会引入合成临时变量与别名拷贝；T1 golden 应固定这些基形，糖 pass 再 golden 一次。
4. **`ACC_VARARGS` 是签名事实，不进描述符**，签名打印必须单列。
5. **`<clinit>` 是直线代码重建的前置缺口**（地图 Not yet specified），在本票之后应优先落定。
6. **语义门只能是运行 diff**：失败模式 1 的 bug 编译 100% 通过、`javap` API 也一致，只有运行结果不同。这直接支撑 #12 的"重编译 + 运行比对"硬门设计。

## 原型局限

单基本块、单类、无 CFG/Phi/异常表；类型只有描述符擦除类型，没有格、没有 LVT 合并、没有 cast 求解；糖 pass 全部缺失；import 策略缺失（同包短名、`java.lang` 去前缀，其余 FQN）；`dump` 只是调试输出，不是 #17 的契约格式。
