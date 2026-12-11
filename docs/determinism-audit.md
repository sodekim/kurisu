# 确定性审计（#38）

审计对象：`integration/v0.1` 上的 dump / golden / 命名 / 预算实现，随
`ticket/38-dump-golden` 收口。依据：规格 §4.4、§7.6、§9.3；IR 契约 §8。

## 结论

- 产品代码没有 `HashMap`/`HashSet` 迭代序依赖：`src/` 只用 `BTreeMap` /
  `BTreeSet`；`vendor/cafebabe` 的 `HashSet` 只做重复成员检测，不参与输出顺序。
- 产品代码不读时钟、随机数或环境变量；预算全部是 `usize` 计数。
- dump 的输出顺序由 id / 源码位置 / 声明顺序决定；同一进程内重复调用
  `decompile_with` 与 T0 的两次 CLI 调用都逐字节一致。
- 浮点 dump 与 emit 都使用自写的最短往返十进制格式化；特殊值在 dump 中写作
  `NaNf` / `Infinityf` / `-Infinityf` / `NaN` / `Infinity` / `-Infinity`。
- 命名不读取 `SourceFile`、输入路径或文件 basename；输出单元与 `.java` 文件名
  只来自 classfile 的 `ClassRef`。

## 排序点

白名单：`start_pc` / `bci` / `slot` / `version` / `ValueId` / `BlockId` /
`RegionId` / `LabelId` / `DiagCode` 字符串。switch case 的 key 是规格 §8.1
单独要求升序的字段。

| 位置 | 排序键 | 说明 |
| --- | --- | --- |
| `analysis::natural_loops` | `BlockId` (`header`) | 只用于按 header 建索引；不再按支配深度排序。 |
| `lift` leader / reachable / handler covered | `start_pc` / 原始块下标 | 原始块下标由 `start_pc` 升序生成。 |
| `structure` split 候选、switch bodies、dispatcher blocks | `(start_pc, BlockId)`、case `key` | 与规格候选顺序一致。 |
| `structure` switch cases | `i32` key | 规格 §8.1 的 switch case 排序。 |
| `structure` Try 嵌套簇 | `covered.len()` | 见下方“派生键说明”。 |
| `convert` 块内值、边目标、switch 分组 | `(bci, ValueId)`、`BlockId`、`RegionId` | `RegionId` 来自 `BTreeMap`，不依赖插入顺序。 |
| `convert` switch 组 | `(start_pc, entry BlockId)` | `order_id` 是入口块 id。 |
| `coalesce` / `names` / `emit` / `lambda` | `version`、`decl_bci`、`slot`、`(slot, version)` | 命名与合并均以 `LocalId` 的槽位/版本为准。 |
| `diag` dump cfg | `BlockId`，边按目标 id | 块、preds、succs、switch case 都在打印前排序。 |
| `diag` values / types | `ValueId` / `TypeVarId` | arena 下标即 id。 |
| `diag` region | 树前序，子节点按 `RegionId` 存储顺序 | 每个结构行带 `r<id>`；`Seq` 顺序是语义顺序。 |
| `drive::sort_diags` | 方法声明下标、`bci`、`DiagCode` 字符串、stage、`BlockId` | 诊断行格式要求。 |

### 派生键说明

`structure` 把同一入口的 handler 组按“范围最小的先建”排序，比较的是
`covered` 的基数。`covered` 是 `BTreeSet<BlockId>`，基数只是白名单
`BlockId` 集合的确定函数，不读取集合迭代顺序，也不受 pass 插入顺序影响。
保留这个派生键是为了维持 ADR 0009 的嵌套 Try 顺序；改成单一 `start_pc`
键会改变嵌套语义。

## 路径与 SourceFile

- `classfile` 会解析 `SourceFile`，但 `src/` 中除构造 `ClassFile` 外没有任何
  读取点；`names` 的输入只有 `Body` 与 `Ctx`。
- `.java` 文件名来自 `Unit.root` 的 `ClassRef` 简单名；包目录来自
  `Unit.package`。
- CLI 的输入 basename 只用于 `InvalidClassfile` 诊断行和类级诊断主语，不进
  dump、源码 golden 或命名。
- 回归：`passes::names::tests::naming_does_not_depend_on_source_file`。

## 浮点

`model::constant` 用“逐位精度格式化 + parse-back 位相等”搜索最短有效数字，
不依赖 `Debug`；普通值渲染为带小数点的十进制，超出 `-4..=15` 指数范围时用
`1.0eN` 形式。dump 特殊值与 emit 的 `Float.NaN` / `Double.*` 分开渲染。

## dump / golden 验证

- T0 对每个正例跑四种 dump 和全部 12 个 `--dump-after`，每个都双跑比较；dump
  stdout 不得出现诊断文案，stderr 仍保留诊断。
- T1 的 `tests/golden/` 只含 `<index>_<method>.ir` 与 `<Root>.java`，逐字节
  比较并双跑；`.region` 快照移到 `tests/regions/`，作为本地断言。
- `names` 有同进程双跑单测；`--bless` 不存在，CI 也不提供。

## 复查命令

```text
rg -n "HashMap|HashSet|SystemTime|Instant|rand::|thread_rng" src
rg -n "sort_by|sort_unstable|\.sort\(" src
rg -n "source_file" src
```
