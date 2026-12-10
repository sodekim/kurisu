# 原型：cafebabe → Java 骨架的端到端管线

> wayfinder 票：[#14 原型：cafebabe 到 Java 骨架的端到端管线](https://github.com/sodekim/kurisu/issues/14)
> 一次性原型，不合并、不进产品树。分支 `prototype/cafebabe-to-java-skeleton`。

## 要回答的问题

用一个最小 CLI 把 **一个 Java 8 `.class`** 解析后打印成合法的类 / 字段 / 方法签名骨架（方法体统一 `throw`），骨架能被 `javac 8` 编译；同时记录 `cafebabe` 的取用方式、属性访问手感，以及 CLI 雏形是否够用。

刻意不做：字节码/表达式、注解还原、enum / annotation 类型、嵌套类递归输出、import 策略、LVT 变量命名、成品级错误处理。

## 运行

```bash
# 需要 mise 提供 JDK 8、cargo、python，Git Bash
./check.sh
```

`check.sh` 依次做：用 javac 8 编译 `samples/`，逐类生成骨架，用 javac 8 编译生成的源码，再用 `javap -protected -s` 对比原类与骨架的公共/受保护成员描述符；最后跑两个预期失败探针和 `-parameters` 命名探针。工作目录 `work/` 全部是产物。

单独跑：

```bash
cargo build --release
./target/release/skeleton-pipeline --out out path/to/Foo.class
./target/release/skeleton-pipeline path/to/Foo.class   # 打到 stdout
```

## 原型做了什么

- `cafebabe::parse_class` 读 class；类型直接来自已解析好的 `FieldDescriptor` / `MethodDescriptor`，没有再手写描述符解析。
- 类 / 字段 / 方法修饰符来自各自的 bitflags；跳过合成成员、bridge、`<clinit>`；接口字段按 `ConstantValue` 或零值补初值；构造器去掉 `void`。
- 有 `Signature` 时用一个小递归下降解析器渲染类型参数、通配符、数组、嵌套类型、`throws`；解析失败或参数个数对不上就回退到描述符。
- 类型统一输出全限定名，不做 import；二进制名里的 `/` 和 `$` 都渲染成 `.`（`javac 8` 的 Signature 里嵌套类写作 `Map$Entry`）。
- 方法体、构造器体统一 `throw new RuntimeException();`；abstract / native 无方法体，接口非 static 且有 Code 的方法输出 `default`。
- 参数名优先 `MethodParameters`（`-parameters`），否则 `argN`；不使用 LVT。

## 结果

样本 6 个类（泛型、嵌套类型、通配符、数组、varargs、接口 default/static、常量、native、strictfp、bridge），生成骨架后：

| 检查 | 结果 |
| --- | --- |
| 生成骨架被 javac 8 编译 | 6/6 通过 |
| `javap -protected -s` 描述符对比 | 6/6 一致 |
| JDK 8 类：`String` / `AbstractList` / `ArrayList` / `Collections` | 4/4 生成并通过、API 一致 |
| JDK 8 类：`HashMap` | **失败**：字段/方法签名引用自己的 `Node` / `TreeNode`，单类源码没有嵌套声明 |
| `Child extends Base`（`Base` 只有 `Base(int)`） | **失败**：隐式 `super()` 调不到 `Base(int)`，即使方法体是 `throw` |
| `-parameters` 编译的类 | 参数名正确输出 |

## 结论

### 管线本身成立，但有两个硬边界

1. **构造器不能只靠 `throw` 绕开 `super()`。** Java 仍会插入隐式 `super()`，父类没有可访问无参构造器时骨架编译失败。要保证任意类可编译，规格必须二选一：
   - 骨架阶段解析父类构造器，显式生成一条合法的 `super(...)`（需要父类 class 或 classpath）；
   - 或把「构造器骨架可编译」降级为条件要求，并把它写进验证策略。

2. **单 class 输入 ≠ 单文件可编译。** 类自身签名引用自己的嵌套类型时（`HashMap.Node<K,V>`），一个只输出该类的 `.java` 无法编译；要么递归输出嵌套类骨架，要么限制只输出 public/protected 成员（`HashMap` 的 `Node` 出现在私有/包级成员上），要么把「一个输入单元」定义成外层类及其嵌套类集合。

### cafebabe 手感

- 好的部分：描述符/方法描述符已经结构化；opcode 偏移、异常表、Signature、LVT、MethodParameters、ConstantValue、InnerClasses 都是一等字段；`AttributeData` 是强类型枚举；0.9.0 在合法 Java 8 语料上没有解析失败。
- 要 adapter 补的：Signature 只有原始字符串，写一个够用的解析/渲染器约 250 行；`StringBytes`（非合法 UTF-8 / CESU-8）要自己解码，原型对接口常量只能回退 `null`；属性没有按名查找，得写小 helper；`ClassName` 新类型只 Deref 出 `&str`。
- `ClassAccessFlags` 没有 `ACC_STRICT`（0x0800），`from_bits_truncate` 会丢掉 class 级 strictfp；javac 8 实际把 strictfp 标在方法上，所以本语料无实际损失，但非 javac 产物要留意。
- `javac 8` 的 Signature 用 `$` 表示嵌套类（`Ljava/util/Map$Entry<...>;`），不是 JVMS 的 `.` 语法；渲染源码必须把 `$` 换成 `.`。反过来说，名字里真含 `$` 的类会被误判，规格需要决定「启发式替换」还是「查 InnerClasses / classpath」。

### CLI 雏形

够用。`skeleton-pipeline [--out DIR] <input.class>` 加包目录推导不到 30 行，不需要 clap。真正的工作量都在渲染器与名字解析，不在参数解析。

### 其它可复用点

- 验证策略可以直接用「javac 8 编译 + `javap -protected -s` 描述符 diff」；它抓得住类型渲染错误，但 `-protected` 看不到私有成员。
- 输出统一 UTF-8，javac 验证必须带 `-encoding UTF-8`（Windows 默认 GBK）。
- 接口字段没有初值不能编译；`ConstantValue` 的 `char/byte/short/boolean` 用 `(char) N` 之类常量转换即可。
- `long`/`float`/`double`/字符串转义按 Java 字面量输出后 javac 8 均接受；非 ASCII 字符串直接以 UTF-8 写出可行。
- bridge / synthetic 成员跳过是对的：`Box implements Comparable<Box>` 的桥接方法由 javac 重新生成，API diff 仍然一致。

## 规格待决（交给 [#13](https://github.com/sodekim/kurisu/issues/13)）

- 构造器 `super(...)` 策略：解析父类 / 条件放宽 / 其它。
- 嵌套类与「单 class 输入」的产物边界；是否递归输出嵌套类骨架。
- 私有/包级成员是否进入 v0.1 骨架；这直接决定 `HashMap` 这类类能否通过。
- `$` → `.` 是启发式替换还是按 `InnerClasses` / classpath 判定。
- Signature 解析器的覆盖范围与回退策略；`StringBytes` 的 CESU-8 解码归属。
- 参数名：`MethodParameters` 优先、LVT 回退，还是 v0.1 只用 `argN`。
