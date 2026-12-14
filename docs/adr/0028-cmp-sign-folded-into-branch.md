# `lcmp`/`fcmp*`/`dcmp*`：符号结果只在分支里消费

状态：已接受（v0.2，占位率修复）。本 ADR 落定 `lcmp`/`fcmpl`/`fcmpg`/`dcmpl`/`dcmpg` 的 IR-A 落点、`cmp` + `if<cond>` 的折叠表与「符号逃逸即方法级拒绝」的口径。输入是 [ADR 0002](./0002-type-expression-boundary.md) §4（方法级拒绝、绝不输出不可编译的代码）、[ADR 0007](./0007-ir-a-write-array-monitor-nodes.md)（新增 IR-A 节点的形状约定）与 `src/ir/CONTRACT.md` §3。产品改动只在这里：`Instr::Cmp`、`ValueOp::Cmp`、`lift::condition_value` 的折叠、`short_circuit::negate` 的 NaN 修正。

## 背景

v0.2 首版把五个比较 opcode 直接映射成 `Instr::Unsupported("comparison")`，于是带 `long`/`float`/`double` 比较的方法全部落成占位体：发布验收（`docs/release/v0.2-acceptance.md` §7.2）的 7,085 个占位里，`rt.jar` 2,074 条 + `guava` 229 条 `UnsupportedBytecode` 的根因就是这一条。

它们不是「表达不了的形状」，而是被整类拒绝掉了：javac 8 的产物里 `cmp` 后面**永远**紧跟一个 `if<cond>`，`cmp` 的 `int` 符号只服务那一个分支（`Component#estimateLoop` 这类「把符号存起来」的形态不是 javac 的产物）。源码侧没有 `-1/0/1` 的对应表达式，所以正确做法不是给 `cmp` 造一个表达式，而是把 `cmp` + `if<cond>` 还原成**一个**比较。

`cmp` 的 `L`/`G` 后缀不是排版差异，而是 NaN 的落点：`cmpg` 把 NaN 当 `1`、`cmpl` 当 `-1`。javac 按「NaN 必须让 `<`/`<=`/`>`/`>=` 为假」选后缀（`temurin-8.0.504+1` 实测）：

| 源码 | 字节码 | 分支语义（跳转 = 源码谓词为假） |
| --- | --- | --- |
| `a < b` | `fcmpg; ifge` | 跳 = `!(a < b)` |
| `a <= b` | `fcmpg; ifgt` | 跳 = `!(a <= b)` |
| `a > b` | `fcmpl; ifle` | 跳 = `!(a > b)` |
| `a >= b` | `fcmpl; iflt` | 跳 = `!(a >= b)` |
| `a == b` | `fcmpl; ifne` | 跳 = `a != b` |
| `a != b` | `fcmpl; ifeq` | 跳 = `a == b` |

`lcmp` 没有 NaN：`sign(a - b)` 的六个测试就是普通的 `<`/`<=`/`>`/`>=`/`==`/`!=`。

## 决策

**`Instr::Cmp(CmpKind)` → `ValueOp::Cmp { kind }`。** `CmpKind = Long | FloatL | FloatG | DoubleL | DoubleG`；IR-A 节点 `args = [lhs, rhs]`、`ty` 为 `int`、`effects = PURE`。放在 IR-A 而不是在 `convert` 里特判分支，是因为「哪个分支读这个符号」只有 `lift` 知道：块切分之后 `Term::Branch.cond` 是唯一的读点，`convert` 再想回看字节码就等于重建栈。

**折叠在 `lift::condition_value`。** 六个 `if<cond>` 弹出一个 `Cmp` 时，改写成对**原操作数**的 `BinOp`（必要时包一层 `UnOp(Not)`），`Cmp` 节点留在值图里、`uses == 0`，按契约 §3.4 不变量 7 作为死 `PURE` 值丢弃。谓词表（`lift::cmp_predicate`）按 NaN 语义推导，不是按「看起来自然」的运算符：

| kind | `iflt` | `ifle` | `ifgt` | `ifge` | `ifeq` | `ifne` |
| --- | --- | --- | --- | --- | --- | --- |
| `Long` | `a < b` | `a <= b` | `a > b` | `a >= b` | `a == b` | `a != b` |
| `FloatG` / `DoubleG` | `a < b` | `a <= b` | `!(a <= b)` | `!(a < b)` | `a == b` | `a != b` |
| `FloatL` / `DoubleL` | `!(a >= b)` | `!(a > b)` | `a > b` | `a >= b` | `a == b` | `a != b` |

`GE`/`GT` 在 `cmpg` 侧、`LT`/`LE` 在 `cmpl` 侧必须取否定形式，因为那两侧的符号测试对 NaN 为真，而 `a >= b` / `a <= b` 对 NaN 为假。等值两种写法在 NaN 下等价（`NaN != x` 为真、`NaN == x` 为假），所以 `Eq`/`Ne` 直接落地。

**符号逃逸是方法级拒绝。** `lift` 在 `recompute_uses` 之后检查：仍有 use 的 `Cmp` → `DiagCode::UnsupportedBytecode`、消息 `comparison result escapes a branch`，方法落占位体。绝不输出「比较结果」——`(a < b)` 在 Java 里是 `boolean`，把 `cmp` 的 `-1/0/1` 打印成它会把语义改掉。`convert` 侧另有一条 `internal("comparison result reached the output tree")` 作为不变量兜底：`Cmp` 进 IR-B 是内部 bug，不是可降级形态。

**`negate` 不再无条件翻转有序比较符。** `short_circuit::negate` 是 `?:` 与 `&&`/`||` 的公共否定器，原先对 `Lt`/`Le`/`Gt`/`Ge` 直接换成对偶运算符。这在带 NaN 的操作数上不成立（`!(a <= b)` ≠ `a > b`），而 `cmp` 一支持就会走到这里（`return !(a <= b)` 编成 `dcmpg; ifle`，折叠出裸的 `a <= b`，再被 `?:` 规则否定一次）。现在只有操作数**可证不是** `float`/`double`（`TypeRef` 未解析也算不可证）时才换运算符，否则保留 `!(a <= b)`。`Eq`/`Ne` 不受影响；`convert` 自己的 `negate` 一直只加 `!`，不动。

## 考虑过的选项

- **给 `cmp` 造一个表达式（例如 `Long.signum(...)` 或 `*` 三元近似）**：被拒。源码里没有等价物能同时保住 NaN 与不重复求值操作数；任何近似都是语义错误，比占位体更糟（ADR 0002 §4）。
- **按「自然运算符」映射（`fcmpl; ifle` → `a <= b`）**：被拒。它在 NaN 行上是错的，且错得很安静：`a > b` 与 `!(a <= b)` 只在 NaN 上分叉，测试不跑 NaN 就看不出来。T1 的 `CompareWide` 专门跑 NaN 行（见后果）。
- **让 `cmp` 结果进入 IR-B 再在 `types` 阶段判类型**：被拒。分支条件已经是最小作用域；往后放只会让「这个符号是不是分支」的事实多一份，且 `convert` 要重建栈序。
- **把 `Cmp` 的符号当 `int` 打印并靠 `emit` 的特判包成比较**：被拒。`emit` 只按 `resolved` 打印，不推断语义（ADR 0002 §5）；而且操作数已经在 `Cmp.args` 里，包一层的活该在 `lift` 做完。
- **`negate` 一律不翻转有序比较符**：被拒。会让既有 int 形态的 golden 全部从 `a >= b` 变成 `!(a < b)`，属于无收益的输出面变更；按操作数类型分流只影响真正会出现 NaN 的形态。

## 后果

- `src/ir/CONTRACT.md`：§3.2 的 `ValueOp`、`args` 表补 `Cmp`，并写明「折完即死值、仍有 use 即方法级拒绝」；§8.3 的渲染表补 `cmp <kind>`；§9 的变更日志指向本 ADR。
- `src/model/mod.rs` 增 `CmpKind` 与 `Instr::Cmp`；`classfile` 的五个 opcode 不再走 `Unsupported`。
- `src/convert.rs`：`Cmp` 只作为内部不变量兜底出现；正常路径上它已经被丢弃，IR-B 与 emit 无新增变体。
- `src/passes/short_circuit.rs` 的 `negate` 收 `&TypeTable`（`ternary` 一并传）。这是 NaN 正确性的一部分，不是可选清理。
- 测试：`lift::tests::cmp_predicate_reproduces_the_nan_sign`（表对 NaN 的性质测试）、`cmp_predicate` 的 long 版、`a_cmp_and_its_branch_become_one_source_comparison`、`a_comparison_result_that_escapes_a_branch_is_refused`；T1/T0 单元 `CompareWide`（三种宽度 × 六个运算符 + `Float.NaN`/`Double.NaN` 实参 + `!(a <= b)` 形态）。
- `DiagCode` 不新增：逃逸复用 `UnsupportedBytecode`，与其它未覆写字节码同口径。
- 占位面：`rt.jar` 与 `guava` 的 `comparison is not supported` 清零，两者占位数从 6,214/466 降到 4,750/272、类级失败从 734/171 降到 322/90（顺带把「方法体拒绝带倒整个类」的那部分也放回来了；全量重算见验收文档 §7.2）。
