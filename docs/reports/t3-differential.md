# T3 差分诊断报告（#39）

> 本地/发布前手动诊断，不设门（规格 §9.5）。本报告只记录形状分类与观测，**不复制参考实现源码**。
>
> 参考实现：CFR 0.152、Procyon 0.6.0、Vineflower 1.12.0。

## 抽样

- `jdk8_rt`/`commons_lang3`/`guava`/`jackson_databind`：按 class 路径排序，各取前 3 个 major 52、顶层、非 interface/annotation 的类。
- `edge_javac`：`javac8/` 前 8 个顶层类，另加 `LambdaCapture`、`Synchronized`、`TryFinally`，覆盖 indy、monitor、异常表。
- `asm` 全部是 major 49/53，超出 v0.1 输入边界；由 T2 记录拒绝，不进入 T3 对比。
- 复现：`python tools/t3_diff.py --report docs/reports/t3-differential.md`；人工分类覆盖在 `tools/t3-classification.toml`。

## 汇总

| 分类 | 行数 |
| --- | ---: |
| 同形 | 9 |
| 结构差异 | 11 |
| 语义差异 | 3 |
| 对方失败 | 0 |
| **合计** | **23** |

判读口径：成员/调用名重合度、Java 控制关键字计数、token Jaccard 只用于定位差异；最终分类由人工在覆盖文件中确认。`ok +占位` 表示 kurisu 产出源码但含方法级占位体。

## 逐类结果

| # | 语料 | 类 | kurisu | CFR | Procyon | Vineflower | 分类 | 判读要点 |
| ---: | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | jdk8_rt | `com/oracle/net/Sdp.class` | ok +占位 | ok | ok | ok | 结构差异 | `doPrivileged` 相关方法落方法级占位；其余成员与控制结构计数接近。 |
| 2 | jdk8_rt | `com/oracle/webservices/internal/api/databinding/DatabindingFactory.class` | ok | ok | ok | ok | 同形 | 工厂/构造成员一致；差异仅在 import、FQN 与显式 `return;` 风格。 |
| 3 | jdk8_rt | `com/oracle/webservices/internal/api/databinding/DatabindingModeFeature.class` | ok +占位 | ok | ok | ok | 结构差异 | 一个访问器方法落方法级占位；其余成员与控制结构一致。 |
| 4 | commons_lang3 | `org/apache/commons/lang3/AnnotationUtils.class` | 类级拒绝 | ok | ok | ok | 结构差异 | `<clinit>` 无法反编译导致类级 `EmitFailed`；参考实现正常产出。 |
| 5 | commons_lang3 | `org/apache/commons/lang3/arch/Processor.class` | ok +占位 | ok | ok | ok | 结构差异 | 一个访问器方法落方法级占位；枚举常量与其余成员一致。 |
| 6 | commons_lang3 | `org/apache/commons/lang3/ArchUtils.class` | ok | ok | ok | ok | 结构差异 | `new` 实参物化为临时变量、`<clinit>` 位置与显式 `return;` 不同；语义未见差异。 |
| 7 | guava | `com/google/common/base/Absent.class` | ok | ok | ok | ok | 同形 | 方法集完全一致；仅构造器与返回风格差异。 |
| 8 | guava | `com/google/common/base/AbstractIterator.class` | ok +占位 | ok | ok | ok | 结构差异 | `computeNext` 的状态机/switch 落方法级占位；其余成员一致。 |
| 9 | guava | `com/google/common/base/Ascii.class` | ok | ok | ok | ok | 结构差异 | `toLowerCase`/`toUpperCase` 落整方法 dispatcher（while(true)+switch）；参考实现为 for/while。 |
| 10 | jackson_databind | `com/fasterxml/jackson/databind/AbstractTypeResolver.class` | ok | ok | ok | ok | 同形 | 抽象方法签名一致；构造器名造成的 token 差异。 |
| 11 | jackson_databind | `com/fasterxml/jackson/databind/annotation/NoClass.class` | ok | ok | ok | ok | 同形 | 字段/构造器形状一致。 |
| 12 | jackson_databind | `com/fasterxml/jackson/databind/AnnotationIntrospector.class` | ok | ok | ok | ok | 同形 | 方法名重合度 99%；少量默认实现的 if 展开差异。 |
| 13 | edge_javac | `javac8/edge/Annotations.class` | ok | ok | ok | ok | 语义差异 | 注解/类型注解不输出；泛型 varargs 方法丢失 `E` 类型实参，生成源码被 javac 8 拒绝。 |
| 14 | edge_javac | `javac8/edge/Anonymous.class` | ok +占位 | ok | ok | ok | 结构差异 | 匿名类方法落方法级占位（单 classfile 输入边界）；类壳一致。 |
| 15 | edge_javac | `javac8/edge/Arrays.class` | ok | ok | ok | ok | 同形 | 数组/varargs 方法一致；仅 FQN、构造器名与返回风格差异。 |
| 16 | edge_javac | `javac8/edge/BitOps.class` | ok | ok | ok | ok | 同形 | 位运算/窄化方法一致；仅构造器名 token 差异。 |
| 17 | edge_javac | `javac8/edge/Constructors.class` | ok | ok | ok | ok | 同形 | 构造器链/字段初值一致；显式 `return;` 风格差异。 |
| 18 | edge_javac | `javac8/edge/Enums.class` | ok +占位 | ok | ok | ok | 结构差异 | 复杂 enum 降级为 `final class`；`values()` 调用点方法级 `Unrepresentable`。 |
| 19 | edge_javac | `javac8/edge/EnumSwitch.class` | ok +占位 | ok | ok | ok | 结构差异 | enum switch 的 `$SwitchMap` 跨类引用，方法级 `NestUnresolved`（ADR 0011）。 |
| 20 | edge_javac | `javac8/edge/Generics.class` | ok | ok | ok | ok | 语义差异 | 带 Signature 的 void 方法丢失 `void`；泛型循环丢失类型实参，生成源码被 javac 8 拒绝。 |
| 21 | edge_javac | `javac8/edge/LambdaCapture.class` | ok | ok | ok | ok | 结构差异 | lambda 形态一致；嵌套 lambda 的字符串拼接保留 `StringBuilder` 链。 |
| 22 | edge_javac | `javac8/edge/Synchronized.class` | ok | ok | ok | ok | 同形 | monitor 配对与 `synchronized` 结构一致；参考工具多出 `monitorexit` token。 |
| 23 | edge_javac | `javac8/edge/TryFinally.class` | ok +占位 | ok | ok | ok | 语义差异 | 嵌套 try/finally 方法 `UnsupportedBytecode`；`loop` 的循环出口临时变量在 break 路径未初始化，生成源码被 javac 8 拒绝。 |

## edge 样本 javac 8 抽查

对 `edge_javac` 抽样行的 kurisu 输出做一次 `javac 8 -cp corpus/edge/classes/javac8` 编译抽查；参考实现不参与该检查。

| # | 类 | kurisu 输出 | javac 8 |
| ---: | --- | --- | --- |
| 13 | `javac8/edge/Annotations.class` | ok | 失败 |
| 14 | `javac8/edge/Anonymous.class` | ok +占位 | 通过 |
| 15 | `javac8/edge/Arrays.class` | ok | 通过 |
| 16 | `javac8/edge/BitOps.class` | ok | 通过 |
| 17 | `javac8/edge/Constructors.class` | ok | 通过 |
| 18 | `javac8/edge/Enums.class` | ok +占位 | 通过 |
| 19 | `javac8/edge/EnumSwitch.class` | ok +占位 | 通过 |
| 20 | `javac8/edge/Generics.class` | ok | 失败 |
| 21 | `javac8/edge/LambdaCapture.class` | ok | 通过 |
| 22 | `javac8/edge/Synchronized.class` | ok | 通过 |
| 23 | `javac8/edge/TryFinally.class` | ok +占位 | 失败 |

## 观测

- 未发现静默语义错误：kurisu 的失败均以类级拒绝、方法级占位体或 javac 拒绝显式暴露。
- `edge_javac` 的 11 个抽样中，8 个 kurisu 输出通过 javac 8；3 个失败：`Annotations`（泛型 varargs 类型实参丢失）、`Generics`（带 Signature 的 void 返回类型丢失、泛型循环类型丢失）、`TryFinally`（循环出口临时变量在 break 路径未初始化）。这三条是可复现的 T3 诊断，不设门，建议另开收窄票。
- 其余差异集中在：显式方法级占位（`Sdp`/`Processor`/`AbstractIterator`/`Anonymous`）、复杂 enum/annotation/enum switch 的边界降级、整方法 dispatcher（`Ascii`）、糖形状（字符串拼接、FQN/import、显式 `return;`）。
- 参考实现对 `access$`/局部匿名类等跨类引用的处理依赖同目录 class 或 classpath；kurisu 单 classfile 边界下按设计拒绝。T3 不改变该边界。
- 分类不是门：报告用于人工判断下一轮收窄点；T2 baseline 才是 ratchet 来源。

## 限制

- 参考实现输出随版本漂移；本报告固定到上面的版本，jar 校验和见运行时输出。
- 抽样按固定规则，不是统计抽样；不能从本报告推断全语料语义等价。
- 没有编译/运行参考输出与 kurisu 输出；T3 只做形状诊断，语义等价由 T0/T1 与人工评审负责。

