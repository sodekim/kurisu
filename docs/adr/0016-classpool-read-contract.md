# ClassPool 的读取契约、classpath 优先级与预算

状态：已接受（v0.2 规划，2026-12-11）。本 ADR 落定 [map #41](https://github.com/sodekim/kurisu/issues/41) 的票 [#46](https://github.com/sodekim/kurisu/issues/46)，事实底座来自研究 [#42](https://github.com/sodekim/kurisu/issues/42)（[`docs/research/classpool.md`](../research/classpool.md)）与 ADR [0014](./0014-input-unit-model.md)/[0015](./0015-output-unit-local-anon.md) 已定的输入/输出模型。它只定义「字节怎么来、元数据怎么留、跨类解析花多少」：`access$`/`$SwitchMap` 的还原规则归 [#48](https://github.com/sodekim/kurisu/issues/48)，批量失败与退出码归 [#49](https://github.com/sodekim/kurisu/issues/49)，继承信息在类型求解中的用法归 [#50](https://github.com/sodekim/kurisu/issues/50)，T0/T1/T2 的组织归 [#53](https://github.com/sodekim/kurisu/issues/53)/[#52](https://github.com/sodekim/kurisu/issues/52)/[#51](https://github.com/sodekim/kurisu/issues/51)。不重开：ADR 0014 的「输入单元 → `-cp` 命令行顺序 → 到此为止」、不自动发现 JDK、major 52、单类输入保持 v0.1、ADR 0015 的输出单元形态。

## 背景

v0.1 的 `Ctx` 只有 `impl Ctx for ClassFile`：`this_class()` 之外一律 `None`，`decompile_with(&bytes, …)` 只认一份字节。`Ctx` 的 self 方法（`super_class()`/`interfaces()`）没有 class 参数，`MethodInfo.code` 是 `Option<CodeView>` 的深拷贝。v0.2 要同时支持「输入单元内兄弟类」与「`-cp` 上的外部类」，并让 `$SwitchMap`/`access$` 这类需要**兄弟类方法体**的变换有字节可读，必须把 `Ctx` 从单 classfile 视图升级为池视图。

研究 #42 的共同结论是：三家参考实现都只有一层「类名 → 字节」解析器 + 一张按类名的缓存；外部类只留元数据，方法体按需；缺失类是负缓存而不是错误；`$SwitchMap`/`access$` 要读兄弟类代码，因此「库类只读元数据」不足以覆盖全部查询。kurisu 的契约比三家都严：输出必须可编译，缺类不能让 `1.$SwitchMap$...` 漏进源码。

## 事实底座

- ADR 0014 §6 已定来源顺序与惰性：单元索引 → `-cp` 条目按 CLI 顺序；`-cp` 按名拼路径，命中即止；单元覆盖 `-cp` 静默；`-cp` 内同名不检测；单 `.class` 不作条目。
- ADR 0014 §5 已定单元内同名：排序在前的赢，报 `DuplicateClass`；被跳过的条目不进查找表。
- ADR 0014 §10：目录/jar 里宿主缺席 → `MissingHost`，绝不合成壳。
- v0.1 `Ctx`：`class_flags`/`field`/`method`/`ctor`/`enclosing`/`is_nested` 都只查 this；`package_of` 目前返回 `""`；`class_ref` 只 intern。`MethodInfo.code` 只在输入类里非空。
- v0.1 `Budget`（ADR 0005）：纯计数、按方法、不读时钟；`Budget` 在 `diag` 拥有默认值；`Stage` 无 `Pool`；`DiagCode` 无 classpath 相关码。
- 研究 #42 §3–§7：CFR 缓存整个 `ClassFile` 且异常也缓存；Vineflower 对外部类丢弃 code、用 sentinel 负缓存；Procyon 用 `SoftReference` + 每 100 类重建；三家都不设显式上限。kurisu 取「外部类只留元数据 + 有界缓存 + 纯计数预算」。

## 决策

### 1 读取面：ClassSource / ClassPool / PoolView

```text
UnitSource (输入单元索引) ─┐
ClasspathSource #1 ────────┼─► ClassPool ─► PoolView ─► &dyn Ctx ─► passes/emit
ClasspathSource #N ────────┘
```

- **`ClassSource`**：按内部名给字节的有序来源；`bytes(&ClassRef) -> SourceResult`，`SourceResult = Hit(Vec<u8>) | Miss | Error(reason)`。`UnitSource` 由输入单元索引支撑；`-cp` 每个条目一个 `ClasspathSource`（目录或 jar），顺序即 CLI 顺序。**没有 JDK source**。
- **`ClassPool`**：run 级、按 `ClassRef` 的查找与缓存；负责来源顺序、缓存、负缓存、预算与失败记录。它不知道 `ir`/`emit`。
- **`PoolView<'a>`**：`{ this: &'a ClassFile, pool: &'a ClassPool, report: PoolReport }`，实现 `Ctx`；`this` 的查询走当前 classfile（完整 code），其余走 pool（元数据；code 按需）。`PoolReport` 用单线程内部可变（`RefCell`/`Cell`）记录本输出单元的查询与失败。
- **模块边界**：新增 `src/classpool/`，依赖 `classfile` + `model` + `diag`；`drive`/`main` 负责把输入单元与 `-cp` 组成 `ClassPool`；`passes`/`emit` 仍只收 `&dyn Ctx`。

### 2 缓存对象与生命周期：池里永远只有元数据

- **所有 pool 条目都是 `Arc<ClassFile>` 元数据**：解析后剥掉 `MethodInfo.code`（置 `None`）；当前正在反编译的 root 由驱动单独持有完整 `ClassFile`，经 `PoolView.this` 提供完整 code。处理完一个输出单元（从 root 解析到 emit 完成）即释放。
- root 的完整 `ClassFile` 不进 pool 的正缓存；pool 只可能持有它剥掉 code 的元数据副本。`this_class` 的元数据查询直接走 `this`，不查 pool。
- 兄弟类（含同一输入单元的兄弟、`-cp` 类）需要方法体时走 `method_code`：从同一来源重读字节、解析、取目标方法的 `CodeView`，放进一个很小的 code 缓存。
- 正缓存 `meta_cache_capacity = 4096` 条，LRU；`code_cache_capacity = 8` 条，LRU。淘汰只影响重读成本，**不影响任何输出**（同字节重解析必得同元数据；负缓存不淘汰，所以失败诊断也不会因淘汰重复）。
- 负缓存（`Absent`/`Failed`）只存名字与失败原因，不淘汰、不占正缓存容量。
- 输入单元的字节不整体读入：`UnitSource` 只保留枚举时的名字 → entry/路径索引，按需读单个 entry；整包字节不常驻。目录/jar 的句柄策略不构成契约，只要求「按需读、不把整包读进内存」。
- 数组类名（`[I`、`[Ljava/lang/String;`）一律 `Absent`，不查来源（沿用 CONTRACT §3.2）。

### 3 查找顺序、同名与回退

- 顺序固定：输入单元索引 → `-cp` 条目按 CLI 顺序；命中即止；没有 JDK 兜底。
- 单元索引声明了某名字：**该名字由单元拥有**。若它在完整解析时失败（枚举头部能读、完整解析失败，例如损坏/截断），pool 返回 `Failed`，**不回退到 `-cp`**。理由：单元是本次输入的权威副本；回退会把「输入里的这个类」悄悄换成 classpath 上的另一个版本，输出会与输入不对应。
- `major != 52`、`module-info`、`package-info` 与 `META-INF/versions/**` 在枚举期就被跳过、不进索引（ADR 0014 §3），因此对这些名字的查询可以继续走到 `-cp`；这与「已进索引但解析失败」是两件事。
- `-cp` 某条目有该名字的字节：命中即止。字节坏 → `Failed`，**不继续试后面的 `-cp`**；与 ADR 0014「先命中的先赢」一致，避免「同名取谁」依赖内容。
- `-cp` 条目没有该路径 → `Miss`，继续下一个。
- 同一个 jar 的中央目录里重复 entry 名：取中央目录顺序的第一个；不诊断（`-cp` 内同名本就不检测）。
- 单元覆盖 `-cp` 静默；`-cp` 之间的同名也静默；不新增第二套同名诊断。类名只取 `this_class`；`-cp` 上「路径与 `this_class` 不符」的类不可见（ADR 0014 §6），pool 不做重键或反查。

### 4 四态与负缓存

```rust
enum Lookup {
    Loaded(Arc<ClassFile>),    // 元数据已解析，code 已剥
    Absent,                    // 所有来源都没有这个名字
    Failed(Failure),           // 某来源声明了名字，但字节不可用
    Unavailable(BudgetKind),   // 本次输出单元的预算耗尽，未完成查找
}

enum BudgetKind { ExternalLoads, SiblingCodeFetches }
```

- `Loaded`：进 LRU 正缓存。
- `Absent`：进 run 级负缓存；同一 run 不再打 IO，不再诊断。
- `Failed`：进 run 级负缓存；`Failure` 至少区分 `InvalidClassfile`（坏/截断/非 52）、`TooLarge`（超过 16 MiB 的外部类）、`Io`（权限/读失败）。`-cp` 的 `Failed` 由 `PoolReport` 记一条 `ExternalClassInvalid`/`ExternalClassTooLarge`（每输出单元每名字一条）；单元自有的 `Failed` 不重复报，它自己的逐类诊断已经覆盖。
- `Unavailable`：**不写 run 级负缓存**；只在当前输出单元内做临时负缓存，避免预算耗尽后反复打 IO；输出单元结束即丢弃，下一个输出单元重新获得预算与重试机会。`BudgetKind` 记录触发它的是 `max_external_class_loads` 还是 `max_sibling_code_fetches`。
- 负缓存命中也要在 `PoolReport` 里记该名字，保证「每个输出单元每失败名字一条」的诊断口径不依赖首次发现发生在哪个单元。

### 5 `Ctx` 的新形状与跨类 code 查询

- `Ctx` 保留 `this_class`、`source_level`、`class_ref`；其余类级查询推广为带 `class` 参数、返回 owned 快照（`Option<ClassRef>` / `Vec<ClassRef>` / `Option<AccessFlags>` / `Option<FieldInfo>` / `Option<MethodInfo>` / `Option<EnclosingInfo>` / `String`）。不得从 `RefCell` 缓存里借出引用。
- 新增 `fn method_code(&self, owner, name, desc) -> CodeLookup`：

  ```rust
  enum CodeLookup {
      Found(Arc<CodeView>),       // 方法存在且有 Code
      NoCode,                     // 方法存在，但 abstract/native，无 Code
      Unresolved(CodeUnresolved), // 类或方法不可用
  }

  enum CodeUnresolved {
      ClassAbsent,
      ClassFailed(Failure),
      MethodMissing,
      Budget(BudgetKind),
  }
  ```

  **不要用裸 `Option`**：`None` 无法区分「类缺失」「方法不存在/无 Code」「预算耗尽」；#48 需要这个原因决定是保留调用、拒绝方法还是报预算。
- `Ctx` **只做直查，不自动沿父类找成员**。`field`/`method`/`ctor`/`class_flags` 只查 `owner` 本身；继承遍历由 `HierarchyWalker` 显式驱动。这样每次遍历都经过同一处计数与防环，预算归属唯一。
- **v0.3 追加一条只读按名枚举**（[ADR 0029](./0029-sugar-restoration.md) §5，[ADR 0023](./0023-inheritance-type-boundary.md) §9.1）：`fn methods_named(&self, owner: &ClassRef, name: &str) -> Vec<MethodInfo>`，owned 快照、`code` 恒 `None`。它只服务 `@Override` 的存在性判定：祖先的方法表需要按名字取候选，再比描述符与协变返回。

  - 它不是成员解析：不产生绑定，也不进入任何表达式/类型决策；命中只得到一个布尔。
  - 它不绕过 `HierarchyWalker`：候选祖先仍由 walker 给出，环/截断与 `max_hierarchy_nodes` 不变；不新增 `Budget` 字段。
  - 祖先不可用（`Absent`/`Failed`/`Unavailable`/截断）时调用方拿空集，由查方按「未知」处理（`@Override` 就是不打）。
- `MethodInfo.code` 只为 `this` 填充；pool 返回的 `MethodInfo` 恒 `code: None`。任何 pass 不得把外部 `MethodInfo.code` 当事实源；需要方法体必须走 `method_code`。
- `PoolView` 是唯一的 `Ctx` 实现；v0.1 的 `impl Ctx for ClassFile` 可以保留为 `PoolView` 的内部委托或删除，由实现票决定；测试 fake 继续实现 `Ctx`。
- 单线程：`ClassPool` 用 `RefCell` 内部可变；不引入锁、不跨线程。所有查询的求值顺序只由输入与 pass 顺序决定。

### 6 继承遍历：显式 walker、节点上限与防环

- `HierarchyWalker::new(ctx, max_nodes)` 逐步给出 `super`/`interfaces` 节点；每次推进做：
  1. 经 `Ctx` 查 `super_class`/`interfaces`（§5 的唯一面，不直接读 `ClassPool`；查询照常消耗输出单元的池预算）；
  2. 命中**当前遍历路径**上的节点 → `HierarchyCycle`，停止；
  3. 已访问节点数达到 `max_hierarchy_nodes = 256` → `HierarchyTruncated`，停止；
  4. 缺失/失败 → 该分支按未知处理，不诊断（元数据静默规则）。
- **环 ≠ revisit（M3 口径）**：只有当前路径上的命中才是环。同一祖先从另一条路径再次到达是 diamond 的 revisit，`B extends X, I` 且 `X implements I` 就是合法 Java：只跳过该节点，不报 `HierarchyCycle`，也不把祖先集合标成 `complete=false`。把 visited set 当全局环检测会把每一个 diamond 都误报成环，继而在 `No`/`Unknown` 上多插 `cast`。
- 超限/环只降级为「剩余祖先未知」，**不升级为方法占位或类失败**；下游（#50）用未知走保守输出，若最终导致 `EmitFailed`，由它自己的码负责。
- `HierarchyWalker` 在 `classpool` 内；passes 不得自己写 `while let Some(super)` 循环。`java/lang/Object` 是已知终点，不查它自己的父类；非 Object 节点缺少 `super` 元数据时该分支未知、祖先集合 `complete=false`，静默（§8）。

### 6.1 实现勘误：diamond 不是环，walker 经 `Ctx` 直查

M3 落地 [ADR 0023](./0023-inheritance-type-boundary.md) §3 时确认两处实现口径：

- **查询面**：`HierarchyWalker` 的 `super_class`/`interfaces` 经 `Ctx` 直查（§5 的唯一面），不直接读 `ClassPool`。节点计数、`max_hierarchy_nodes`、环与截断诊断仍归 walker；经 `Ctx` 的查询照常消耗该输出单元的池预算。
- **环 ≠ revisit**：只有**当前遍历路径**上的命中才是 `HierarchyCycle`。同一祖先从另一条路径再次到达是 diamond 的 revisit，只跳过：不报 `HierarchyCycle`，也不把祖先集合标成 `complete=false`。`java/lang/Object` 是已知终点，不查它自己的父类；非 Object 节点缺少 `super` 元数据时该分支未知，祖先集合 `complete=false` 且静默（§8）。

### 7 预算表

`Budget` 新增以下字段；`Budget::default()` 是唯一来源。纯计数、不读时钟；`PoolCursor` 每个**输出单元（root）**新建一次，处理完即丢。

| 字段 | 默认值 | 计量 | 作用域 | 耗尽/超限 | 码 |
| --- | --- | --- | --- | --- | --- |
| `max_external_class_loads` | 2048 | `-cp` 来源首次解析的类数；缓存/负缓存命中、单元来源命中不计 | 每输出单元 | 新查找 → `Unavailable` | `PoolLoadExceeded`（warn） |
| `max_sibling_code_fetches` | 256 | 经 pool 取 code 的查询次数（`owner != this`）；缓存命中也计 | 每输出单元 | → `Unavailable` | `PoolCodeFetchExceeded`（warn） |
| `max_external_class_bytes` | 16 MiB | 单个 `-cp` class entry 的解压后字节数 | 每条 | → `Failed(TooLarge)` | `ExternalClassTooLarge`（warn） |
| `max_hierarchy_nodes` | 256 | 一次 `HierarchyWalker` 访问的类节点数 | 每查询 | 停止遍历 | `HierarchyTruncated`（warn） |
| `meta_cache_capacity` | 4096 | `Loaded` 元数据条目数 | run | LRU 淘汰 | —（仅内存） |
| `code_cache_capacity` | 8 | `CodeView` 条目数 | run | LRU 淘汰 | —（仅内存） |

- 预算按输出单元而不是 per-run：批次里靠前的输出单元不能吃掉靠后的预算；也不是 per-method：继承/类型信息跨方法共用，方法顺序不能改变形状。总成本 = 输出单元数 × 单元预算，线性可控。
- 单元来源（输入单元自己的类）的加载不计 `max_external_class_loads`：那是本次输入本身，规模由输入决定；它仍占 `meta_cache_capacity`，仍受 LRU。
- `Failed` 的类不消耗 load 预算（已经尝试过）；`Absent` 负缓存命中免费。
- `max_external_class_bytes` 只对 `-cp` 来源生效；当前 root 与单元兄弟类沿用 v0.1 的读取，输入本身不设字节门。
- 预算耗尽时，调用方看到 `Unavailable`；如果变换需要该数据，按 #48 的方法级 error 处理；否则只是元数据未知，输出可能少一点糖，但不占位。
- 所有计数是 `usize`/`u32`，不读时钟；`Instant` 只允许在诊断日志与测试 harness。

### 8 缺失类时的降级

| 查询/变换 | `Absent` / `Failed` / `Unavailable` 时 |
| --- | --- |
| `class_flags` / `field` / `method` / `ctor` / `super_class` / `interfaces` | `None` / 空；不猜成员，不打印 `@Override` |
| 类型层次判断（cast、公共祖先） | 未知 → 保持 v0.1 形状；细则见 [ADR 0023](./0023-inheritance-type-boundary.md) §3–§5 |
| `@Override` | 不打印，不诊断（研究 #42 §5.4 三家一致） |
| `enclosing` / `is_nested` | `None` / `false`；嵌套名回退到 `$` 启发式与输入类自身的 `InnerClasses`（emit 现有规则） |
| `$SwitchMap` / `access$` 需要兄弟类 code | 不还原；方法级 error（码归 #48），绝不输出 `1.$SwitchMap$...` 或调用重编译后不存在的 `access$` |
| 输出 import/短名 | 已解析类型用既有短名/FQN 规则；缺失类型按 `ClassRef` 打印 FQN，不触发新查询 |

- 元数据探测本身**不产生诊断**；缺类不是错误，只有「因缺类做不成某个变换」才进诊断。
- 不内置 JDK 元数据：没有 `-cp` 时 `java/lang/Object`、`String` 等一律 `Absent`；v0.1 的 `Object` 语法特判（无 super、构造器头）留在原处，不进 pool。
- `Failed` 是输入缺陷：`-cp` 的失败每个输出单元每个名字一条 warn（`ExternalClassInvalid`/`ExternalClassTooLarge`），结束时按名字排序；单元自有的失败由逐类诊断覆盖，pool 不重复。
- v0.2 不做「未解析类清单」汇总；需要时由 #49 或 T2 报告另开。

### 9 诊断与原因码

新增 `Stage::Pool`；新增 6 个 warn/0 码，全部 class-level（`method = None`），按输出单元去重：

| 码 | 场景 | 严重度 | 退出码 |
| --- | --- | --- | --- |
| `ExternalClassInvalid` | `-cp` 类字节坏/截断/非 52/读失败；每输出单元每名字一条 | warn | 0 |
| `ExternalClassTooLarge` | `-cp` 类超过 16 MiB；按 `Failed` | warn | 0 |
| `PoolLoadExceeded` | 外部加载预算耗尽 | warn | 0 |
| `PoolCodeFetchExceeded` | 兄弟 code 查询预算耗尽 | warn | 0 |
| `HierarchyTruncated` | 继承遍历达到节点上限 | warn | 0 |
| `HierarchyCycle` | 继承图出现环 | warn | 0 |

- 一个阈值一个码（ADR 0005 先例），T2 直方图才能按 reason 分开数。
- 单元自有的解析失败不新增码：沿用 `InvalidClassfile` 的逐类诊断。
- 变换因缺类拒绝的方法级 error 归 #48（如 `$SwitchMap`/`access$` 的 `Sibling...` 码），本 ADR 只保证调用方能拿到 `Absent`/`Failed`/`Unavailable` 原因。

  > **v0.2 修订（[ADR 0022](./0022-cross-classfile-synthetic-members.md) §10）**：这两个码定名为 `AccessorUnresolved` 与 `EnumSwitchUnresolved`（error/4），另加 `AccessorKept`/`EnumSwitchKept`（warn/0）；跨类方法体只经 `method_code` 取 `CodeView` 匹配，不把外部方法 lift 成 IR。
- 批次退出码、stderr 聚合、`DuplicateClass`/`MissingHost`/`UnsupportedVersion` 的最终命名归 #49；#49 不得重命名上述 6 码。
- 诊断渲染：pool 只记录 `PoolReport`（失败名字、预算命中、计数），由驱动在输出单元结束时按 `(code, name)` 排序渲染；`HashMap` 迭代顺序不得进入 stderr 或 golden。

### 10 确定性与缓存

- 同一 commit + 同一输入 + 同一 `-cp` 顺序 → 逐字节同输出：查找顺序固定，预算计数只依赖 pass 的确定性遍历，缓存淘汰只影响重读，不影响结果。
- 正缓存淘汰不改变输出，因为重解析同字节得到同元数据；负缓存不淘汰，所以失败诊断不会因淘汰重复。
- 同一输出单元内，`Unavailable` 的临时负缓存保证预算耗尽后不反复 IO；输出单元结束即清空，避免污染下一单元。
- `meta_cache_capacity` 的 LRU 顺序不得进入任何输出或诊断排序；诊断按名字/码排序。
- 不新增任何基于时间的判定；峰值 RSS 只进 T2 报告。

### 11 与既有 ADR / 研究的关系

- 消费 ADR 0014 §6 的来源顺序与惰性；本文不重开 `-cp` 语法、条目校验、单类输入行为。
- 复用 ADR 0005 的预算形态（纯计数、`Budget::default()`）与「一个阈值一个码」；本文新增的是**输出单元级**的 pool 预算，不改变方法级预算，也不新增 CLI 开关。
- #48 的 `access$`/`$SwitchMap` 规则以本文的 `method_code` 与四态为输入；#49 的批量失败/退出码以本文的 `PoolReport` 与 6 码为输入；#50 的继承信息用法以本文的 `HierarchyWalker` 为输入，细则见 [ADR 0023](./0023-inheritance-type-boundary.md)。
- 研究 #42 建议的「JDK 缺失时内置最小元数据」被拒：没有 `-cp` 时的缺失是预期状态，内置元数据会制造两套真相；`Object` 的语法特判已经足够。
- 研究 #42 的「每 N 类清空缓存」被 LRU 取代：LRU 对输出中立，不需要按类数重建。

### 12 落点（契约与实现票）

本票只写 ADR 与 GLOSSARY；以下修改与代码同一提交落地：

- `src/model/ctx.rs` / `src/ir/CONTRACT.md` §6：`Ctx` 新签名（带 class 参数、owned 返回）、`method_code`、`CodeLookup`；`MethodInfo.code` 的「仅 this」约束。
- `src/diag.rs` / CONTRACT §7：`Budget` 6 个字段与默认值、`PoolCursor`、`Stage::Pool`、6 个 `DiagCode` 及归属表。
- 新增 `src/classpool/`：`ClassSource`、`UnitSource`、`ClasspathSource`、`ClassPool`、`PoolView`、`HierarchyWalker`、`PoolReport`；`main`/`drive` 组装与渲染。
- `docs/spec/decompiler-v0.1.md` §7.5 的码表与 §8 的预算章节：由 v0.2 规格（#54）或 #49 在码落地时更新，不先于实现。
- 测试：classpool 单测覆盖四态、LRU、预算耗尽/恢复、环/上限、单元坏类不回退、`-cp` 坏类不跳下一个；T0/T1 的 fixture 归 #53/#52。

### 13 考虑过的选项

- **输入类全驻留（含 code）。** 被拒。rt.jar 级输入的整包 code 会常驻；流式只多一次重解析。
- **per-run 预算。** 被拒。批次里靠前的输出单元会让靠后的无故降级。
- **`Ctx` 自动沿父类找成员。** 被拒。遍历与预算会散落在调用点，无法统一计数/防环。
- **所有失败都当 `Absent`。** 被拒。丢掉「补 `-cp` 能修」与「字节坏了」的区别。
- **单元坏类回退 `-cp` / 坏 `-cp` 继续试下一个。** 被拒。「同名取谁」会依赖文件内容。
- **内置 JDK 最小元数据。** 被拒。没有 `-cp` 时的缺失是预期状态；内置会制造两套真相。
- **负缓存也 LRU。** 被拒。淘汰会让同一失败重复打 IO、重复诊断；负缓存只存名字 + 原因，成本可控。
- **单独的 `PoolLimits` 配置。** 被拒。一份 `Budget::default()` 更不容易漂。
- **`--pool-limit` test-only 开关。** 被拒。库级测试构造 `Budget` 已能覆盖；不为测试预支 CLI 面。

## 后果

- 内存上界：`meta_cache_capacity × 单类元数据 + code_cache_capacity × 单方法 CodeView + 当前输出单元的完整 classfile`；不再随整包输入线性增长。
- 时间：每个输出单元的 pool 工作被 2048/256 与 256 节点上限约束；时间仍只报告不设门。
- 诊断：6 个新码进 T2 `diag_codes` 直方图；`[pool]` 段记录加载/查询/节点/命中/淘汰分布；ratchet 只对 6 码计数（不得增加）。

  > **v0.2 修订（[ADR 0026](./0026-t2-unit-baseline-ratchet.md) §3/§4）**：T2 改为单元级输入后，`diag_codes` 是报告项，`[pool]` 分布段不设；6 码仍逐次计数，但门只压在 `failed`、占位率与 D+S 率上，因为写出面会随修复合法增长。
- 风险：4096/8/2048/256/16 MiB 是起点，T2 若出现真实降级再调常数（普通提交，不改 ADR）。
- GLOSSARY 新增 **类池**、**外部类**、**继承遍历**；修订 **Ctx** 与 **预算**。
- map #41 的「大 jar 内存与吞吐」雾解除；「输出目录覆盖/冲突」仍是雾。

## 来源

- map #41、票 #46；研究 #42 [`docs/research/classpool.md`](../research/classpool.md)；ADR [0005](./0005-method-budgets.md)、[0014](./0014-input-unit-model.md)、[0015](./0015-output-unit-local-anon.md)。
- `src/ir/CONTRACT.md` §3.2/§6/§7；`src/model/ctx.rs`；`src/diag.rs`；`docs/spec/decompiler-v0.1.md` §7.5。
