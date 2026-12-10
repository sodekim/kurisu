# 输出层形状与 import 策略

v0.1 的 `emit` 被定为唯一语法输出点，只吃 IR-B + `Ctx`。但 IR-B 原先只有方法体 `Body`：类头、字段、方法签名没有 IR 形状，`Ctx` 只按名查询、不枚举当前类成员；import、泛型/注解/修饰符的渲染深度、格式与失败接口也都没有契约。本 ADR 把输出单元的边界、组装缝、名字解析与渲染范围钉死，使 `emit` 可以在不读字节码、不猜 classpath 的前提下产出可被 javac 8 重编译的源码。

## 决策

**`ir::Unit` 是 IR-B 的类级根。** `Unit { package, root: ClassDecl }`，`ClassDecl.inner: Vec<ClassDecl>` 递归装嵌套类；一个 Unit 对应一个 `.java` 文件、一个顶层类。成员声明持 `model` 的元数据视图（`Arc<FieldInfo>` / `Arc<MethodInfo>`，**不含 CodeView**），方法体单独挂 `Option<Body>`，以 `MethodId(u16)`（classfile 方法表索引）配对。类级形状可以独立 dump/golden。

**组装在 `emit::prepare`。** `prepare(&model::ClassFile, &[Option<Body>]) -> Result<Unit, DiagError>` 负责「输出选择」：过滤 `ACC_SYNTHETIC` / `ACC_BRIDGE` / `access$` / `$VALUES` / `values()` / `valueOf()`，把 `<clinit>` 转成 `ClassDecl.static_init`、`<init>` 转成构造器。`emit` 不再二次过滤。模块依赖图不变，契约本来就允许 `emit ──► model`。

**`emit::emit(&Unit, &dyn Ctx) -> EmitOutput`。** `EmitOutput { source: String, diags: Vec<DiagError> }`。方法级不可表达降级为 `throw new UnsupportedOperationException("kurisu: <DiagCode>");` 并记 `Unrepresentable`，继续输出；只有类级不可表达（默认包跨包引用、非法标识符、修饰符矛盾、Java 9+ 接口私有方法）才返回 `Err(DiagError::EmitFailed)`。

**名字解析是两遍纯函数。** 先遍历 Unit 收集所有类型引用，建 `NameTable`，再打印。规则：`java.lang.*`、同包类型、本类及其嵌套类不 import；其余每个类型一条单类型 import，嵌套类型 import 完整名；简单名分桶，桶内出现多个不同 FQN（含本类名占位）→ 整桶改 FQN、不 import；不生成 `import static`、不生成通配符；import 按 FQN 字典序。`$` 优先按 `Ctx::enclosing` / `is_nested` 递归展开，`Ctx` 无信息时按 `$` 启发式拆分（每段须是合法标识符）。默认包类引用命名包用 FQN；命名包类引用默认包类不可表达。非法标识符不偷偷改名。

**渲染范围锁定 Java 8。** 类型渲染走完整 Signature 语法（类型参数、多边界、通配符、数组、嵌套类型、varargs、泛型 `throws`），`Signature` 解析失败回退描述符；`TYPE_USE` 注解与 diamond 不还原。注解使用处零输出；`@interface` 输出空元素集。简单枚举输出 `enum`，复杂枚举降级为 `final class` + `static final` 常量。修饰符显式输出。`<clinit>` 输出为 `static {}`，字段只写 `ConstantValue` 初值（实例字段的初值恢复与 `final` 覆盖由 [ADR 0012](0012-constructor-initialization.md) 修订：实例侧忽略 `ConstantValue`，改由 `inits` 从前导字段存储恢复；static 侧不变）。字符串按 CESU-8 解码为 UTF-16 后转义。格式固定为 UTF-8 无 BOM、LF、4 空格、K&R、不折行、文件末尾单 LF；让步链是**可重编译 > 语义等价 > 可读 > 格式**。

**补 IR-B 的输出节点。** `ExprKind::NewArray { elem, dims }`；`ExprKind::InstanceOf.ty` 从 `ClassRef` 改为 `TypeRef`（数组类型）；`model::Constant` 明确含 `Class(TypeRef)`。IR-A 的 `NewArray`、无值写操作（`FieldPut` / `ArrayStore`）、monitor 节点不在本 ADR 内，另开子票阻塞 [v0.1 规格与里程碑收敛](https://github.com/sodekim/kurisu/issues/13)。

详细的形状、不变量与渲染表见 [`src/emit/CONTRACT.md`](../../src/emit/CONTRACT.md)；IR-A/IR-B 的既有形状仍以 [`src/ir/CONTRACT.md`](../../src/ir/CONTRACT.md) 为准。

## 考虑过的选项

- **保持只有 `Body`，让 emit 读 `model::ClassFile`。** 被拒。破坏「emit 只吃 IR-B + Ctx」，且输出选择无法 golden。
- **扩 `Ctx`，加当前类成员枚举。** 被拒。`Ctx` 会同时承担「查外部类」与「列本类成员」两种语义，过滤/构造器/嵌套决策塞进 trait 实现。
- **新增 `assemble` 模块。** 被拒。组装只是过滤与搬运，不值得一条新模块边和一份 ADR；放进 `emit` 后打印入口仍然只吃 `Unit + Ctx`。
- **全限定名，不做 import。** 被拒。可读性太差，且 `Map.Entry` 这类嵌套类型每次都要写全路径。
- **通配符 import。** 被拒。on-demand import 的冲突判定依赖「当前包 + 所有 on-demand import」的交集，隐蔽歧义更多。
- **擦除所有泛型。** 被拒。`Map<String,List<Integer>>` 会退化成 `Map` 加一堆 cast，直接违背可读性目标；Signature 渲染已被原型验证可行。
- **不输出 `<clinit>`。** 被拒。静态初始化丢弃会让重编译后的运行 diff 失败。
- **输出层自己解析 Signature。** 被拒。`types` 与 `emit` 会各自维护一份容错策略；`model::Signature` 共用一份 AST，失败保留 `Raw` 回退。

## 后果

- `Unit` 可以独立 dump，`prepare` 的过滤规则变化会直接反映在 golden 上。
- `Ctx` 仍是外部类元数据的唯一查询面，不增成员枚举。
- IR-B 的 `InstanceOf` 改收 `TypeRef`，`NewArray` 是新增变体；按 §9 的变更规则，`passes`/`emit`/dump 要同步。
- 复杂枚举、匿名类、注解值、String switch 的还原仍不在输出层解决，归 `#8`/`#10`/`#13`。
- IR-A 的写操作与数组创建缺口由新子票承载，并阻塞 `#13`；本 ADR 不预设其形状。
- 输出层形状变更需要新的 ADR；施工从 `src/emit/CONTRACT.md` 开始。
