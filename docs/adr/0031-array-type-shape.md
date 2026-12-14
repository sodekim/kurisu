# 数组类型的单一形态与数组创建/访问的打印

状态：已接受（v0.3 规划，2026-12-14）。本 ADR 落定 [map #73](https://github.com/sodekim/kurisu/issues/73) 的票 [#81](https://github.com/sodekim/kurisu/issues/81)「数组类型打印与多维数组」。输入是 [票 #74](https://github.com/sodekim/kurisu/issues/74) 的研究（`research/v03-emitter-shapes`，`docs/research/v03-emitter-shapes.md`）、[ADR 0002](./0002-type-expression-boundary.md)（类型/表达式边界）、[ADR 0007](./0007-ir-a-write-array-monitor-nodes.md)（IR-A 写/数组/monitor 节点）、[ADR 0023](./0023-inheritance-type-boundary.md)（继承与类型边界）、JLS 8 §15.10、JVMS 8 §4.4.1/§4.7.4，以及 javac 8 实测。本文只定三件事：**数组如何进入类型模型、数组创建/访问如何打印、哪些数组形态宁可方法级占位**；不新增 IR 变体、不新增 `DiagCode`、不改 `ClassRef` 的定义，也不写实现。

## 背景

`rt` 的整树编译门（release，`main@cac8765`）里，12,980 个输出文件有 1,095 个带 `javac` 错误，其中 **349 个文件**把数组描述符当成了类型：`[I t0;`、`([I) (...)`、`[Ljava.lang.String; x;`（见研究 §1/§5.2）。同一批错误里还有一条 `NoCallStackClassLoader` 的 `new byte[1][][0] = p1`。

两条症状来自两个独立的缺口，都不是「数组类型没实现」：

1. **帧边界没有解码。** `TypeRef` 早就有 `Array(Box<TypeRef>, u8)`；字段/方法/LVT 描述符、`checkcast`/`instanceof`、`anewarray`/`multianewarray`、`ldc` 的 class 常量都在常量池边界解过描述符。只有 `StackMapTable` 的 `VerificationType::Object { class_name: "[I" }` 被原样存成 `FrameType::Object(ClassRef)`，再被 `lift::frame_type_ref` 包成 `TypeRef::Class`。这不是构造错误：JVMS 8 §4.4.1 允许 `CONSTANT_Class` 引用数组类，§4.7.4 的 `Object_variable_info` 正是指向它；javac 8 在无 LVT 时就这么发（`locals = [ class "[I" ]`），所以泄漏只在 `-g:none` 的类上复现——这正是 `rt.jar` 的常态。
2. **数组操作数没加括号。** `LValue::Array` 和 `ExprKind::ArrayLoad` 都用 `PREC_POSTFIX` 渲染数组操作数，`ExprKind::NewArray` 也返回 `PREC_POSTFIX`，于是 `new byte[1][]` 拼上 `[0]` 成了 `new byte[1][][0]`。JLS 8 §15.10.1 的 `new Type DimExprs [Dims]` 里 `Dims` 之后不能再出现 `[expr]`；javac 8 实测 `new byte[1][][0] = p;` 语法错，`(new byte[1][])[0] = p;` 编译通过。

## 决策

**一、数组是 `TypeRef` 的一等形态；描述符只在边界解码一次。**

- 不新增 `TypeRef` 变体（`Array(Box<TypeRef>, u8)` 已足够），也不在渲染层展开描述符。约束是：**`TypeRef::Class` 的名字里不允许出现 `[`**。
- `ClassRef` 的定义不变：它仍承载数组二进制名（ADR 0007 的 `Invoke.owner`、`Ctx` 对 `[` 返回 `None`、`hierarchy` 的 `[` 早退都依赖它），但那只作**身份**。`ClassRef` → `TypeRef` 的转换必须解描述符。
- `FrameType::Object(ClassRef)` 改成 `FrameType::Object(TypeRef)`，在 `classfile::frame_entry` 解码一次；`lift::frame_type_ref` 只返回克隆。解码失败（截断、非法描述符）时该条目降为 `FrameType::Other`：只丢这一条证据，不丢整帧、不记诊断、不升级方法失败（帧本来就是软证据，ADR 0002 §2）。
- 「类名 → 类型」收敛到一个 `model` 函数，`class_literal_type` 与帧解码共用，避免第二处解码逻辑。
- 为什么不是最小修：`lift::frame_conflicts` 直接拿 `TypeRef::Class(class)` 与声明比较，帧说 `[I`、声明是 `int[]` 会被判「冲突」而丢掉本来正确的帧；`classfile::convert_frames` 的隐式初始帧只给 `TypeRef::Class` 形参建证据，数组形参落成 `FrameType::Other`。把类型放在模型边界上，这两处自然看到 `TypeRef::Array`。
- 不变量兜底：`NameTable::class_name` / `type_name` 加 `debug_assert`；release 构建撞上时按 ADR 0002 §4 的阶梯落**方法级 `Unrepresentable`**（可编译的占位体），绝不打印 `[I x;`。不在 release 里静默解码——那会让同一条事实有两个落点。

**二、数组创建/访问的 IR 形状不动，只补一条打印规则。**

- 保持 ADR 0007 的归一：`newarray` / `anewarray` / `multianewarray` 都进 `ValueOp::NewArray { array }`，`1 <= args.len() <= rank`；IR-B 是 `NewArray { elem, dims }`，`elem` 是完整数组类型。全维度（`new byte[1][0]`）与部分维度（`new byte[1][]`）都从 `dims.len()` 与 `rank` 打出来。
- **不保留 `anewarray` 与 `multianewarray` 的 opcode 区别**：`anewarray [B`（给 1 维）与 `multianewarray [[B 1` 到源码是同一个 `new byte[1][]`，保留它需要 `given`/opcode tag，是同一事实的第二份编码。
- `array_init` 仍只折 rank-1；多维字面量折叠是形状优化，不是可编译性需要。
- **数组访问的数组操作数是 `ExprKind::NewArray` 时必须加括号**：`(new byte[1][])[0] = p;`、`(new int[3])[0]`。`LValue::Array` 与 `ExprKind::ArrayLoad` 用同一条规则。`ExprKind::ArrayInit`（`new T[]{...}[i]`）不加括号；`new int[3].length`、`new int[3].clone()` 也不加（数组创建是合法 primary）。
- 不为 store 目标合成 cast（票面设想的 `((byte[][]) arr)[0] = p1` 不是正确形态）；物化口径不变：按 ADR 0002 §3，`uses >= 2` 或不可移动才物化，单 use 的括号形态语义等价（创建、存、丢弃）。

**三、失败口径：除内部不变量外，不为数组形态新增方法级占位。**

- 帧里的描述符解码失败 → 该条目 `FrameType::Other`（软证据），不是失败。
- `TypeRef::Class` 带 `[` 落到打印 → debug assert / release 方法级 `Unrepresentable`（正常不可达）。
- `multianewarray` 的 `k == 0` / `k > rank` 已由 `lift` 记 `UnsupportedBytecode`（方法级失败），不新增分支。
- 数组协变不推断：维持 ADR 0023 §9「数组不进类型格」。数组之间向上转型会因 `Verdict::Unknown` 多插一个 cast（`(Object[]) strings`），合法且语义不变，不算失败；`checkcast` 一律保留。
- 数组类字面量（`int[].class`）、`.clone()`、`.getClass()`、`instanceof int[]`、`(int[]) o` 都已正确，不需要改：`ldc` 走 `class_literal_type` 解描述符，`checkcast`/`instanceof` 走 `type_from_object_array`，实例 `Invoke` 只打印 receiver、不打印 owner（`[I` 永远不落纸）。数组的 `clone()` 返回 `Object`，javac 后面必有一条 `checkcast [I`，输出 `(int[]) a.clone()`。
- 泛型实参里的数组由 `Signature` 渲染器（`model::signature::render_type` 的 `TypeSig::Array`）独立打 `elem[]`，与 `TypeRef` 是两条输入语法、同一个输出约定，不需要并轨。
- 不新增 `DiagCode`。

## 考虑过的选项

- **A：只在 `lift::frame_type_ref` 解码**（最小修）。被拒：`frame_conflicts` 仍会把数组帧判成冲突并丢弃，初始帧也不给数组形参建证据，等于把同一个不变量留在两个落点。
- **渲染层展开描述符**（`NameTable` 遇到 `[` 就解码）。被拒：`TypeRef` 的相等、cast、子类型判定仍然看到 `[I` 这种假类名，同一条事实有两个落点；且它与 ADR 0007「`ClassRef` 只承载身份」冲突。
- **新增 `TypeRef::Array` 变体**。不必要：已有 `Array(Box<TypeRef>, u8)`，且 `element_type()`/`rank()` 已按其定义。
- **给 `NewArray` 加 opcode tag / `given`**。被拒：`args.len()` 已携带「给了几维」，`anewarray` 与 `multianewarray` 到源码同形，加字段是第二份编码，`convert` 还要多一条路径。
- **把多维字面量提升成 `ArrayInit`**。被拒：`array_init` 的 rank-1 规则不变，扩到多维是形状优化，与可编译性无关。
- **CFR 式：把 `NewArray` 作 store 目标时强制物化**。被拒：CFR 靠 SSA 冷凝器的 `!array instanceof LValueExpression` 不变量，kurisu 没有；ADR 0002 §3 已经规定 2 use 以上物化，单 use 的括号形态语义等价。
- **合成 `((byte[][]) arr)[0]` 这类 cast**。被拒：store 目标不插 cast；括号才是缺的那条规则。
- **为数组形态新增 `DiagCode`**。被拒：正常形态都能打印，内部不变量违反用既有 `Unrepresentable` 兜底。

## 后果

- 实现（v0.3 的实现票）落在：`src/model/mod.rs`（`FrameType`）、`src/classfile.rs`（`frame_entry`/`convert_frames`）、`src/lift.rs`（`frame_type_ref`/`frame_conflicts` 与两个测试构造点）、`src/model/descriptor.rs`（类名→类型 helper）与 `class_literal_type` 的复用、`src/emit/name_table.rs`（assert）、`src/emit/render.rs`（`LValue::Array`/`ArrayLoad` 两处括号）。不新增 IR 变体、不新增 `DiagCode`、不新增测试层。
- 契约待改（本票不改文件）：`src/ir/CONTRACT.md` §3.2 的 `ClassRef`/类型约定补「数组描述符只作身份，转 `TypeRef` 时解码」；`src/emit/CONTRACT.md` §5.1 补 `TypeRef::Class` 不含描述符，§5.6 补数组访问/创建的括号规则，§6 补「不变量违反 → 方法级 `Unrepresentable`」。`collect_expr_refs` 的 `Invoke.owner` 仍会把数组类名放进 `refs.types`，今天只被 `ensure_member_stub` 消费（`nest.level` 对数组返回 `None`，无副作用）；实现时按契约「数组 `ClassRef` 不进收集」的约定顺手对齐。
- 验证（机制与层由 [票 #89](https://github.com/sodekim/kurisu/issues/89) 的验证矩阵定）：必须有**一条真实 `-g:none` 类文件**走完 classfile→lift→emit（`int[] x = b ? null : p;`、`String[][] y = …`、数组形参、`(int[]) o`），断言输出不含 `[I`/`[Ljava` 词样且 javac 8 重编译通过——帧泄漏只在无 LVT 时复现，构造 `FrameType` 的单测不能替代。`(new byte[1][])[0] = p;`、`(new int[3])[0]` 与反例 `new int[]{1,2}[0]`、`new int[3].length` 走 T0/T1；`int[].class`、`(int[]) a.clone()`、`a.getClass()`、`instanceof int[]`、`List<int[]>` 作为零改动路径的钉子。T2 断言 `rt` 的 349 与重叠 88 族归零、per-file 计数只降不升（817 的 for 初始化器族归 [票 #80](https://github.com/sodekim/kurisu/issues/80)）。
- 规格（[票 #90](https://github.com/sodekim/kurisu/issues/90)）需要一节「数组类型的打印与创建」，引用本 ADR；`docs/spec/` 的 v0.1/v0.2 文本不改。
- 编号：本 ADR 占 0031。0029 已被 [票 #83](https://github.com/sodekim/kurisu/issues/83) 的静态初始化 ADR、0030 已被 [票 #88](https://github.com/sodekim/kurisu/issues/88) 的四项糖 ADR 先占（两者编号都是待 #90 复核的草稿编号）；并行票 #80 若也落 ADR，顺延 0032。#90 收敛规格时只核对引用，不改号。
