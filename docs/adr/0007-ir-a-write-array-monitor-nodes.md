# IR-A 的写操作、数组创建与 monitor 节点

[#6](https://github.com/sodekim/kurisu/issues/6) 的 IR-A 只有 `FieldGet` / `ArrayLoad`：`newarray` / `anewarray` / `multianewarray`、`putfield` / `putstatic`、`array*store`、`monitorenter` / `monitorexit` 在值图里没有节点，而 `convert` 只读 `Region` + `ValueArena`，这些指令没有落点；`InstanceOf` 收 `ClassRef`，表达不了数组类型；输出层只在 IR-B 补了 `ExprKind::NewArray` 与 `InstanceOf.ty: TypeRef`（[#11](https://github.com/sodekim/kurisu/issues/11)）。本 ADR 补齐 IR-A 一侧的节点形状、`args` 顺序、`effects` 位与 `convert` 的消费规则。源码级的 `synchronized` 识别、优先级与回退不在这里，归 [#9](https://github.com/sodekim/kurisu/issues/9)。

## 决策

**数组创建只有一个节点。** `ValueOp::NewArray { array: TypeRef }`，`args` 是**已给定**维度的长度表达式（按维序），`1 <= args.len() <= rank`；`array` 是完整数组类型（`TypeRef::Array(base, rank)`，`rank >= 1`）。三种 opcode 在 `lift` 归一：`newarray` → `rank = 1`，`array` 取 atype 对应的原始数组；`anewarray C` → `rank = 1 + rank(C)`（`C` 可以是数组类：`new int[n][]` 就编成 `anewarray [I`）；`multianewarray C k` → `rank = rank(C)`，`k` 取指令第三字节。部分维度（`k < rank`）合法且直接渲染 `new base[d0]..[dk-1][]..[]`，**没有降级面**；`k == 0` 或 `k > rank` 被 verifier 排除，`lift` 真见到记 `UnsupportedBytecode`。effects 为 `MAY_THROW`（`NegativeArraySizeException` / `OOME`）。

**写操作是 effect-only 节点。** `FieldPut { owner: ClassRef, name: Arc<str>, desc: TypeRef, is_static: bool }`，`args` 非 static 为 `[target, value]`、static 为 `[value]`；`ArrayStore` **不带字段**，`args` 为 `[array, index, value]`；两者 `ty` 都是 void，effects 都是 `WRITES | MAY_THROW`。字段描述符来自常量池的字段引用，是结构事实，所以 `FieldPut` 带 `desc`；数组元素类型不由 opcode 携带，它由 `args[0].ty` 推出——ADR 0002 §1 把 `baload` / `bastore` 的窄类型证据就定在数组元素类型上，§13 的 cast 目标表也从这个来源取，节点上再存一份就是第二个事实源。

**monitor 只补直译，`synchronized` 仍由 pass 合成。** `MonitorEnter` / `MonitorExit`，`args = [lock]`，`ty` 为 void，effects 为 `SYNC | MAY_THROW`（`NPE` / `IllegalMonitorStateException`）。`convert` 只产出 `Stmt::MonitorEnter` / `MonitorExit`，**不合成** `Stmt::Synchronized`；`src/ir/CONTRACT.md` §5.4 不变量 8 不变，配对、异常表优先级与回退归 #9。给 #9 的两条接口面写进契约：锁操作数 `uses >= 2`（1 次 enter + 1..n 次 exit），按 ADR 0002 §3 必然物化成临时变量，所以配对时锁身份就是 `ExprKind::Local(LocalId)` 相等（实测 javac 8 的锁槽位没有 LVT 条目，本来就是合成变量）；未合成的 monitor 落到 `emit` 的方法级降级（`src/emit/CONTRACT.md` §6）。

**`InstanceOf` 收 `TypeRef`，`ClassRef` 允许数组二进制名。** `instanceof` 的操作数可以是数组类型（常量池里就是 `[Ljava/lang/String;`），与 IR-B 已改的 `InstanceOf.ty: TypeRef` 对齐。同时 `ClassRef` 定义为「interned 的二进制类名，**含数组描述符**」——`int[] a; a.clone()` 编出 `invokevirtual [I.clone:()Ljava/lang/Object;`，`Invoke.owner` 真的会拿到数组类名。`Ctx` 对数组名一律返回 `None` 元数据；`emit` 的 `NameTable` 与 import 收集只收可打印类型引用，数组 `ClassRef` 不进（`Invoke.owner` 不打印）。

**语句的「落位」按 `bci` 定，`convert` 因此补一个 `&Cfg` 入参。** `Region::Block` 只有 `BlockId`，`convert` 拿不到「这个块里有哪些值、顺序如何」。规则：块归属 = `Value.bci ∈ [Block.start_pc, Block.end_pc)`，块内语句顺序 = `(bci, ValueId)` 升序；`Phi` 的 `bci` 是汇合块入口（`src/ir/CONTRACT.md` §3.4 不变量 10），自然落进汇合块。`convert` 的 `&Cfg` 只用于取 `start_pc` / `end_pc`，**不读** `Block.instrs`，`CodeView` 仍在 `lift` 之后丢弃，模块依赖图不变。不新增 `Block.defs` 之类的第二份归属事实。配套两条语义：`uses` 必须计入 `Term`（分支条件、`return` / `throw` 值、`switch` key）与后继块 `stack_in` 的引用，否则「`uses == 0 && PURE` 可删」会把分支条件当死值删掉；非 `PURE` 的值不重排、不丢弃。

**死值按节点落成语句，不改语义。** 不变量 7 从「`uses == 0 && !PURE` 必须转成 `Stmt::Expr`」改成「必须落成语句，形态由 `ValueOp` 决定」：

| 情形 | 落法 |
| --- | --- |
| `FieldPut` / `ArrayStore` | `Stmt::Assign { target: LValue::Field / LValue::Array, op: None }` |
| `MonitorEnter` / `MonitorExit` | `Stmt::MonitorEnter` / `MonitorExit` |
| `uses == 0` 的 void `Invoke` | `Stmt::Expr(invoke)`（方法调用是合法 StatementExpression） |
| `uses == 0` 的 `NewArray`（及任何返回非 void 的 effectful 值） | 物化：合成临时变量 + `Stmt::VarDecl { init: Some(..) }` |

`new int[5];` 不是合法 Java 语句（数组创建不是 StatementExpression，javac 8 直接拒绝），所以死数组创建只能物化，不能进 `Stmt::Expr`；也不能丢——那是方法里唯一的 `NegativeArraySizeException` / `OOME` 来源。

**新增 `EffectMask::SYNC`。** ADR 0002 §3 的 `move_is_legal` 屏障清单是「调用、字段写、数组写、monitor」，掩码里缺 monitor 一位。新位 `SYNC`，屏障判定 = `CALLS | WRITES | SYNC`，与清单一一对应，`convert` 不必按 opcode 特判。`EffectMask` 是位掩码，只增不改。

## 考虑过的选项

- **拆 `NewArray` + `MultiANewArray { array, given }`**：被拒。`args.len()` 已经携带「给了几维」，`given` 是同一事实的第二份编码；`anewarray` 也会产生部分维度（`anewarray [I`），按 opcode 拆反而让 `convert` 走两条路径。
- **`NewArray { elem, rank }`（base 元素类型 + 总维数）**：被拒。数组类型已经把 `elem` / `rank` 编在一起，IR-B 的 `ExprKind::NewArray` 收的也是数组类型，拆开只是 `convert` 里再拼一次。
- **`ArrayStore { elem: TypeRef }`**：被拒。元素类型由 `args[0].ty` 推出，存一份会漂。
- **`convert` 直接合成 `Stmt::Synchronized`**：被拒。会把 `Region::Try` 与 monitor 配对塞进唯一 A→B 点，失败路径无法单独 golden，也和「糖是固定顺序的 IR-B passes」（ADR 0002 §9）冲突。
- **`Invoke.owner` / `FieldGet.owner` 改收 `TypeRef`**：被拒。会牵动 IR-B 的 `LValue::Field`、`FieldGet` 形状与 `Ctx` 的全部调用点，只为一个 `clone` 的 owner 不值；改成「`ClassRef` 允许数组二进制名」只加一条定义。
- **`Block.defs: Range<ValueId>`（lift 按块连续分配）**：被拒。`Value.bci` 已经是唯一事实源，加字段等于第二份归属，还约束 `lift` 的分配顺序。
- **`Region::Block` 带 defs**：被拒。违反「`Region` 只持 `BlockId` / `ValueId` / `LabelId`」。
- **部分维度降级为方法占位体**：被拒。`new int[n][]` / `new String[n][]` 是 `anewarray` 数组类的正常产物，在真实代码里常见，打成 stub 直接违背「可重编译优先」。
- **为「死数组创建」新增 `DiagCode`**：被拒。物化后语义完整，不需要诊断；`DiagCode` 表不动。

## 后果

- `src/ir/CONTRACT.md`：§3.2 的 `ValueOp`、`args` 表、`effects` 表补 5 个变体与 `SYNC` 位；§3.4 改写不变量 7、补不变量 11；新增 §3.5 落位与死值规则；§1 / §2 的 `convert` 入参补 `&Cfg`；§5.3 修正 `BlockResult` 的错误描述；§5.4 补「数组创建必须物化」；§8.3 / §8.5 补 dump 渲染；§9 指向本 ADR。
- `src/emit/CONTRACT.md`：§5.6 / §6 把数组创建从「只支持全给定维度」放宽为 `1 <= dims.len() <= rank`。这是渲染范围变更，按该文件 §8 需要 ADR，记录在本 ADR。
- 现有 golden 不动：`--dump=values` 不进 golden，新节点只在含对应字节码的新语料上出现（T1 fixture 清单归 [#13](https://github.com/sodekim/kurisu/issues/13)）。
- 本决定**没有**新增 `DiagCode`、没有新增预算字段、没有改模块依赖图。
- `convert` 按块发语句的正确性依赖「D 有界复制克隆块时一并克隆其值」，否则复制块与原块的 `start_pc..end_pc` 相同会双发语句。这是 [#7](https://github.com/sodekim/kurisu/issues/7) 定了 D 却没细化的点，已作为独立票 [有界复制（D）的复制语义与语句归属](https://github.com/sodekim/kurisu/issues/22) 阻塞 #13。该依赖已由 [ADR 0010](0010-bounded-copy-value-ownership.md) 定案：值随块克隆，归属由 `Value.def_block` 承载。
- `aastore` 朝元素类型插 cast 仍归 `types`（ADR 0002 §13），本 ADR 只保证元素类型取得到。
