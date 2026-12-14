# 类名的源码拼写：嵌套还是扁平

状态：草稿（v0.3 规划，2026-12-14）。本 ADR 落定 [map #73](https://github.com/sodekim/kurisu/issues/73) 的票 [#82](https://github.com/sodekim/kurisu/issues/82)；编号 0033（main 上 0029–0032 已被其它 v0.3 票占用），最终索引仍待 [#90](https://github.com/sodekim/kurisu/issues/90) 复核。票 [#92](https://github.com/sodekim/kurisu/issues/92) 修订 §1 的拼写规则与拒绝面（成员类挂在局部/匿名宿主下），并更新事实底座与「已知盲区」第 2 条。

[匿名类 `$N` 命名与 `$` 启发式](https://github.com/sodekim/kurisu/issues/82) 要回答的是输出里一个带 `$` 的类名到底写成 `Outer.Inner` 还是 `Outer$1Local`。v0.2 的输出里，`ReduceOps$10ReducingSink` 被写成 `ReduceOps.10ReducingSink`、`Package$1PackageInfoProxy` 被写成 `Package.1PackageInfoProxy`，两条都是 javac 语法错。本文把拼写规则钉成一条可判定的纯字符规则，钉死声明名与文件名的取法，并说清它与 [ADR 0004](./0004-emit-output-layer.md) 名字解析、[ADR 0015](./0015-output-unit-local-anon.md) 独立回退名、[ADR 0019](./0019-recompile-contract.md) 名字恒定性的关系。

票面原假设是「`InnerClasses` 自条目缺失/不可用时启发式把数字段当嵌套类名」。实测**不成立**：语料里带 `$` 的类 9,066 个，9,065 个都有自条目；真正出错的是三处从不经过 `NameTable` 的打印点。


## 事实底座

`temurin-8.0.504+1` 的 javac 8 实测（`-source 8 -target 8`）：

| 写法 | 目标类 | 结果 |
| --- | --- | --- |
| `Outer.Inner` | 成员类 | 可编译 |
| `Outer$Inner` | 同一成员类，扁平写，同一棵树 | **拒绝**：`cannot find symbol: class Outer$Inner` |
| `Outer$1` | 匿名类，同包 | 可编译（第二遍编译、`Outer$1.class` 在 `-cp` 上） |
| `Outer$1Local` | 局部类，同包 | 可编译 |
| `TopDollar$Bar` | 真顶层类，名字含 `$` | 可编译 |
| `pkg.Outer$1` | 外部包的匿名类 | 拒绝（跨包不可访问，符号也找不到） |
| `Outer$1Foo.Inner` | 局部类的成员类，宿主写成顶层类，同一棵树 | 可编译 |
| `Outer$1Foo$Inner` | 同一成员类，整名扁平，同一棵树 | **拒绝**：`cannot find symbol` |
| `Outer$1Foo$Inner`（原 classfile 在 `-cp`，同包） | 同一成员类，扁平写 | 可编译 |
| `p.Outer$Inner`（原 classfile 在 `-cp`，跨包） | 成员类扁平写 | **拒绝**：`cannot find symbol` |
| `p.Outer.Inner`（原 classfile 在 `-cp`，跨包） | 成员类嵌套写 | 可编译（可见时） |
| `p.Outer$Inner`（真顶层类） | 跨包，扁平写 | 可编译 |

也就是说：**成员类必须嵌套写，匿名/局部/真顶层类自己必须扁平写**。整树源码里扁平名对成员类一律不可解析；原 classfile 在 `-cp` 上时，javac 只在**同包**接受成员类的扁平名，跨包只接受嵌套名。所以拼写只有对**本次输出树声明的类**才有对错，且边界拼写在可解析的场景里不劣于整名扁平。

语料统计（5 个 jar，`[rt, commons-lang3, guava, jackson-databind, asm]`，共 22,748 个 class 条目）：

| 面 | 数 |
| --- | --- |
| 二进制名含 `$` 的类 | 9,066 |
| 其中 `InnerClasses` 自条目为匿名（`inner_name == 0`） | 3,138 |
| 自条目为局部（`inner_name != 0`、`outer == 0`） | 79 |
| 自条目为成员（`outer != 0`） | 5,848 |
| **没有自条目** | **1**（`sun/rmi/server/Activation$ActivationSystemImpl_Stub`，major 45，批次里按版本跳过） |

`is_local_like`（只看最后一个 `$` 之后是否数字）与元数据在 9,066 个上**零分歧**。它是可靠的辅助判据，但不是本 ADR 的规则来源。

三处绕过 `NameTable` 的打印点与实测命中（同一 run 的整树 `javac`）：

| 站点 | 现状 | 语料命中 |
| --- | --- | --- |
| `ClassSigType::render`（`src/model/signature.rs`） | 首段 `replace(['/','$'], ".")` | rt 13 个 `ReduceOps$NReducingSink`（把自己写成泛型实参，`implements AccumulatingSink<Long, R, ReduceOps.10ReducingSink>`），53 条语法错 |
| `Constant::Class` 的源码字面量（`Constant::java_literal`） | `TypeRef::source_name()`，即 `$`→`.` | rt `java/lang/Package.java`（`Package.1PackageInfoProxy.class`）、guava `Types.java`（`Types.ClassOwnership.1LocalClass.class`），rt 2 条、guava 3 条 |
| `NameTable::class_name` 的 else 分支 | `ClassRef::source_name()`，全拆 | 仅在「最后一段合法、中间某段以数字开头」的形态（`Outer$1Foo$Inner`）出现；rt 1 / guava 2，**0 个引用点** |

`emit::render(unit, _ctx)` 的 `Ctx` 参数没有使用：名字层今天**没有任何外部元数据**。ADR 0004 写的「`$` 优先按 `Ctx::enclosing` / `is_nested` 展开」从未实现，所以「元数据可用时就不必猜」这条兜底在批跑里根本不存在。

## 决策

### 1 引用名：一条纯字符规则

`ClassRef` 的源码名 = 包 + 简单名，简单名按 `$` 切分。判定顺序固定：**先空段、再标记段、最后全合法/全扁平**。

1. **空段**（成员名自己的前导/尾随 `$` 留下的痕迹，如 `Outer$$Inner`）：**整名扁平**。空段分不清「分隔符」与「成员名的一部分」，按成员链 rejoin 会产出 `Outer$1Foo..Inner` 这类非法链，所以回落旧规则。首段为空（类名以 `$` 开头，如 `$Foo`）同理。
2. **标记段边界**：段里出现**以 ASCII 数字开头的段**（javac 给局部/匿名类生成的 `<数字><简单名>` 标记，如 `1Foo`）时，取**最后一个**这样的段作顶层名边界——前缀（含该段）用 `$` 连成扁平顶层名，其余段用 `.` 连成成员链：

   | 简单名 | 拼写 | 形态 |
   | --- | --- | --- |
   | `Outer$1Foo$Inner` | `Outer$1Foo.Inner` | 成员挂在独立写出的局部宿主下 |
   | `Outer$1Foo$Mid$Inner` | `Outer$1Foo.Mid.Inner` | 更深一层成员链 |
   | `Outer$1$Inner` | `Outer$1.Inner` | 成员挂在匿名宿主下 |
   | `Outer$1Foo$1Bar` | `Outer$1Foo$1Bar` | 局部类自己，最后一个标记段就是它 |

   取**最后一个**而不是第一个：javac 的局部类名逐层前缀。`Outer$1Foo$1Bar` 的 `Bar` 是 `Foo` 方法里的局部类，独立写出时它就是顶层类 `Outer$1Foo$1Bar`；而 `Outer$1Foo$Inner` 的 `Inner` 是成员，只能挂在 `Outer$1Foo` 下面。边界段之前和它自己是顶层名前缀，之后是成员名。
3. **没有空段、也没有标记段**：首段之后**当且仅当**每一段都是合法 Java 标识符 → 嵌套拼写 `pkg.Outer.Inner.Deep`；否则整名扁平。例如 `Outer$A$B` 贪心成 `Outer.A.B`（见盲区 1）。

「合法标识符」复用 `local_class::is_identifier`：首字符为 `_`/`$`/Unicode 字母，其余为 `_`/`$`/Unicode 字母或数字；这是 `Character.isJavaIdentifierStart/Part` 的近似，偏差只在极端 Unicode 上。

三类 unit-local 事实继续覆盖规则，它们不是启发式而是已知声明：

| 形态 | 覆盖 |
| --- | --- |
| 输出单元的根类 | 用声明的简单名（= 二进制简单名，见 §2） |
| 内联局部类（`ClassDecl.kind == Local` 且未独立） | 用 `InnerClasses.inner_name`，裸名 |
| 枚举常量体 | 任何位置都不打印，static owner 走宿主 enum（ADR 0021 §5） |

**失败口径**：整个二进制简单名本身不是合法标识符（混淆产物如 `Foo-Bar`）时，源码里没有任何拼写能表示它——**类级 `EmitFailed`**，不发明名字。这条沿用 [ADR 0015](./0015-output-unit-local-anon.md) §4 与 [ADR 0019](./0019-recompile-contract.md) §4 的既有口径，不新增原因码。

**拒绝面（#92）**：除「整名不是合法标识符」外，本文不新增拒绝。拼写是**名字**问题，不是**放置**问题：

- **宿主被本次内联**（成员挂在 body 里的局部类下）：实际没有源码名，边界拼写在整树编译里是 javac 符号错。要提前拒绝，得在 `local_class` 之后加名字检查 pass 并支持方法级占位回写；语料 0 引用点，v0.3 不做。真出现时正确修法是把宿主提升成**独立回退类**（[ADR 0015](./0015-output-unit-local-anon.md) §8 档 4），让 `Outer$1Foo.Inner` 成真，不是拒绝。
- **宿主不在本次输出**（失败/跳过/外部 jar）：跨 unit 不可知；实测原 classfile 在 `-cp` 上时同包两种拼写都能解析，跨包只接受嵌套名。「未知即拒」会误伤可编译引用（#82 已拒绝同类）。
- **可见性与可解析性不进来**：「可拼写」只问这段 token 是否指向这个类；可见性归 [ADR 0023](./0023-inheritance-type-boundary.md) 与票 [#93](https://github.com/sodekim/kurisu/issues/93)，可解析性归编译门（[ADR 0032](./0032-t2-compile-gate.md)）。

### 2 声明名与文件名：一律二进制简单名

删除 `ClassRef::top_level_simple_name()`（截到第一个 `$`）。`ClassDecl` 的声明名与 `emit::file_name` 一律用二进制简单名：

- 顶层输入 `TopDollar$Bar` → `TopDollar$Bar.java` / `class TopDollar$Bar`；
- 独立回退类 → `Outer$1Local.java` / `class Outer$1Local`（不变）；
- 成员类单类输入的**宿主壳**不受影响：`prepare_host_shell` 的根是链顶，`shell_class` 用 `level.class`，壳根名本来就不含 `$`，截断对它从来是空操作。

理由：截断会改二进制身份（`class Activation` 而文件叫 `Activation.java`），并可能和一个真实存在的 `Activation` 撞同一输出路径（ADR 0019 §6 的目标路径冲突）。名字恒定是 #87 已锁的契约面（`N|` 行、ADR 0019 §4）。

### 3 唯一落点与两处注入

规则只有一份实现：`ClassRef::source_type_name()`（`src/model/descriptor.rs` 层级，纯函数、无依赖）。四个使用点：

- `NameTable::class_name`：先走 §1 的 unit 覆盖，再委托纯函数；独立回退类的 `is_local_like` 扁平分支由 §1 的边界规则吸收，不再单判；
- 签名渲染：`signature::render_type` / `render_type_params` 增加 `&dyn Fn(&ClassRef) -> String` 形参，emit 传 `|c| table.class_name(c)`；`model` 不反向依赖 `emit`；
- 类字面量：`render.rs` 的 `ExprKind::Const` 分支先特判 `Constant::Class` 走 `table.type_name`，不经过 `Constant::java_literal`；
- 声明名/文件名：§2。

`dump` 与诊断**保留点号视图**（`ClassRef::source_name()`）：`.ir` golden 今天写 `demo.AccessorCtor.1Maker`，它是调试拼写，不是源码拼写；改它会大面积重签 golden，且 `dump` 本就不承诺跨版本兼容。ADR 0004 的 import/分桶契约（§4.3）不在本文范围。

### 4 与既有 ADR 的关系

- **ADR 0004**：其「`$` 优先按 `Ctx` / `is_nested` 展开，`Ctx` 无信息时按 `$` 启发式拆分（每段须是合法标识符）」一句由本文取代。`Ctx` 优先从未落地，批跑里也没有 `Ctx` 可查（`render` 不使用 `Ctx`）；保留它只会让名字层第一次承担跨类元数据查询，而语料证明零收益。
- **ADR 0015 §7**：独立回退类**自己**的源码名 = 原二进制名（它的最后一段就是标记段，边界规则给出整名扁平），`NameTable` 不把它当嵌套分隔；它的**成员**按 §1 的边界规则写 `Host.Inner`。本文把这条推广成对**所有**类名的同一条规则。
- **ADR 0019 §4**：回退名恒定、不预留、不因命名冲突拒绝内联组合不变；本文只补齐声明名/文件名的取法。
- **ADR 0023**：「可打印类型」判的是**可见性**（public 顶层、同包顶层、可访问嵌套），不是拼写；本文的「可拼写」只判名字形状，可见性边界仍归票 [#93](https://github.com/sodekim/kurisu/issues/93)，本文不改它。

## 已知盲区

1. **段内 `$`**：`Outer$A$B` 是「成员 `A$B`」还是「`A` 的成员 `B`」，纯字符规则无法分辨，贪心拆成 `Outer.A.B`。语料 0 例。症状是 javac 的符号错，不会静默出错。
2. **成员类挂在局部/匿名宿主下**：拼写按 §1 的标记段边界写成 `Outer$1Foo.Inner`。宿主**被写成顶层类**（独立回退）时正确、可解析；宿主被本次**内联**时没有任何源码名——整树编译出 javac 符号错，原 classfile 在 `-cp` 上时同包两种拼写都能解析。语料 3 个类、0 个引用点。**不新增拒绝**（§1「拒绝面」）；真要修是把宿主提升成独立回退类，属形态阶梯的活。
3. **外部顶层 `$` 类**：外部类没有元数据，`TopDollar$Bar`（真顶层）与 `Outer$Inner`（成员）在字符上不可区分，规则会把前者拆成嵌套；若真顶层名里还有数字段，边界规则会把数字段之前的整段当成顶层名（`Top$1Foo$Bar` → `Top$1Foo.Bar`）。语料里唯一的真顶层 `$` 类（RMI stub）没有被任何输出引用。

三条都写进本文，作为**已接受的近似**：边界规则保证顶层前缀与成员链每一段都是合法标识符，不保证拆出来的段数等于真实嵌套层数。

## 考虑过的选项

- **`Ctx` 优先、启发式兜底（ADR 0004 原文）**。被拒。`render` 不使用 `Ctx`，且批跑没有 `-cp`；语料 9,066/9,066 与字符规则一致，元数据只增加一条查询路径和一份分叉规则。
- **纯元数据、未知即拒**。被拒。guava 引用 rt 的成员类会成片变成未知，等于砍掉支持面。
- **`$` 一律拆或一律不拆**。被拒。成员类必须嵌套写（扁平 javac 拒绝），匿名/局部必须扁平写（嵌套不可解析），两个方向都错。
- **全局改 `ClassRef::source_name()`**。被拒。`dump` 与诊断会跟着变，`.ir` golden 大面积重签，而源码拼写与调试拼写本来就不是一回事。
- **预处理 names pass 改写 Signature 段列表**。被拒。多一个 pass，改写后的段不再忠实于 classfile，dump 与源码两套形状更难对齐。
- **只修两个绕过点，不统一规则**。被拒。现在有四处 `$` 实现（`source_name`、`top_level_simple_name`、`is_local_like`、签名渲染），统一前已经漂移了一次；规则只留一份，测试才钉得住。
- **整名扁平 + 对局部宿主下的成员新增拒绝**。被拒。正确源码形态是 `Outer$1Foo.Inner`（javac 8 实测），整名扁平在宿主独立写出时必错；为 0 引用点加一个 post-`local_class` 名字检查 pass 和方法级占位回写，收益为负。
- **把「本次运行已写出的顶层类集合」传进名字层（`UnitSet`）**。被拒。batch 逐 unit drive+write，渲染时拿不到后面 unit 的根；跨 unit 不可知，而原 classfile 在 `-cp` 上时同包扁平名本来就能解析，「未知即拒」会成片误伤。
- **把 `is_local_like` 扩成「任一段数字开头」**。被拒。`check_class_signature` 会用它拒绝**合法**的 `Outer$1Foo.Inner` 签名；「类自己是不是局部/匿名」与「顶层名到哪结束」是两个谓词，各自钉住。

## 后果

- guava：`Types.java` 与 `Types$ClassOwnership$3.java` 清零（实测试补丁后 466→457 条、56→54 个文件）。
- rt：14 个文件去掉 55 条 `$` 语法错（13 个 ReduceOps 53 条 + `Package.java` 2 条）。**不承诺这些文件变绿**：13 个 `ReduceOps$NReducingSink` 以顶层类身份 `extends ReduceOps.Box` / `implements ReduceOps.AccumulatingSink`，而这两个嵌套类型的 `InnerClasses.inner_class_access_flags` 带 `private`（`0x40A` / `0x60A`），独立成顶层类后非法访问；`Package.java` 改名后另暴露 13 条与 `$` 无关的 body 错。前者是独立回退类引用宿主 `private` 嵌套类型的边界，另开票。
  > **v0.3 勘误（#93）**：这条的样本量偏小。实测 rt 里同一形态是 **72 个独立回退文件 / 23 个宿主**（`ReduceOps` 13、`MatchOps` 4、`SliceOps` 4、`RuntimeBuiltinLeafInfoImpl` 26，其余 19 个 1–2 例），而且 17 个局部 sink 还引用了宿主**方法的类型变量**——所以拼写修好之后不仅 `private` 访问非法，`U`/`T`/`R` 也没有声明处。边界与处置见 [ADR 0035](./0035-standalone-self-containment.md) 与 [#93](https://github.com/sodekim/kurisu/issues/93)。
- 声明名/文件名的取法改变（§2），但现有语料与 T0/T1 golden 不受影响：唯一真顶层 `$` 类被版本过滤，其余根名不含 `$`。
- T0 identity 组不变（`AccessorKept`、`LocalInLambda`、`CaptureUnused`、`JarTree` 锁的是独立回退名，本文不动它）。
- 验证面新增（#82 + #92）：T1 单元 fixture `DollarNames`（匿名类类字面量、局部类自引用泛型签名、匿名类作泛型实参、**独立回退的局部宿主 + 它的成员类 + 同包兄弟类引用**）+ 纯函数单元测试（`Outer$Inner`→嵌套、`Outer$1Foo$Inner`→`Outer$1Foo.Inner`、`Outer$1Foo$Mid$Inner`、`Outer$1$Inner`、`Outer$1Foo$1Bar`→扁平、`Outer$A$B` 贪心、`Outer$`、`Outer$$Inner`、Unicode 段、整名非法）；T0 不加负例、T2 不加维度；具体矩阵归 #89。
- 语料那 3 个类、0 个引用点：声明名不变（§2），编译数字预期零变化。
- `src/emit/CONTRACT.md` §4.2 与「已知盲区」同步改写；`GLOSSARY.md` 增「可拼写」并与「可打印」分界；v0.3 规格（#90）以本文为「名字与输出形态」章节的锚点。
