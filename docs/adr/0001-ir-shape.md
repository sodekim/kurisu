# IR 形状与模块边界

kurisu v0.1 以 `cafebabe` 为解析地基，用栈模拟 + CFG 结构化输出可被 javac 8 重编译的 Java 8 源码。四份研究（#2–#5）已选定解析器、结构化算法与表达式/类型策略，但 IR 的形状、生命周期与模块缝未定，后续结构化、类型边界、lambda、验证等票无法施工。本 ADR 把 IR 钉成两段式，并按「机器相关前端 / 机器无关 IR」划出单 crate 的模块边界。

## 决策

**两段式 IR。** IR-A 是基本块 CFG + Value DAG + 栈 SSA + `TypeTable`；`structure` 只读 IR-A，产出纯控制 `Region` 树；`convert` 是唯一的 A→B 转换点，把 `Region` + `ValueArena` 折成 Java 形状的 `Stmt`/`Expr` 树（IR-B）。`lift`/`structure`/`convert` 是 stage，`passes` 只跑 IR-B→IR-B。

**单 crate 模块树。** `classfile → model → ir → lift/analysis/structure/convert/types/passes → emit`，`diag` 横切；`ir` 构造器收在 `lift`/`structure`/`convert` 内，对外只读。`model::Ctx` 是唯一类级元数据查询面，`emit` 只吃 IR-B + `Ctx`。

**异常表是一等公民。** `Cfg.handlers` 独立于普通 `succ`，异常边不参与支配/循环计算；`Region::Try` 直接读它。

**类型与变量独立于值。** `TypeVar` 带上下界与可选解，类型求解可分「粗解 → 糖判断 → 细解 + cast」两阶段；`LocalId { slot, version }` 是 SSA 身份，LVT 只是命名注记。

**确定性优先。** 不 derive serde；`diag` 自写确定性文本 dump，`--dump` / `--dump-after=<pass>` 与 golden 共用同一格式。预算默认值显式化，库层不 panic。

详细的类型形状、不变量、生命周期与错误接口见 [`src/ir/CONTRACT.md`](../../src/ir/CONTRACT.md)；术语见 [`GLOSSARY.md`](../../GLOSSARY.md)。

## 考虑过的选项

- **单段 IR（lift 直接产 `Stmt`，不要 `Region`）**：被拒。结构化和表达式折叠会耦合在同一棵树上，结构化失败的回退路径无法独立 golden，也重演 jcdc 的 30 个 pass 平铺。
- **表达式树（一条字节码一个节点）**：被拒。`dup` 会复制子树，`uses` 与「多次使用才物化临时变量」的判定不可靠。
- **值自带 `TypeRef`**：被拒。类型细化必须重建整张值图；两阶段类型求解需要独立的 `TypeVar`。
- **异常边折进普通 `succ`**：被拒。异常表范围可重叠、handler 可共享，折成边会污染支配/循环，且 `try` 的源级边界无法表达。
- **拆 crate**：被拒。ddc/jcdc/droidsaw 都在 42k–64k 行才拆；kurisu v0.1 没有第二个前端，拆 crate 只增加版本与路径摩擦。
- **IR 派生 serde**：被拒。arena、位集、`Arc<str>` 需要大量自定义；确定性文本 dump 同时服务 golden 与调试，可读性更好。

## 后果

- `Region` 可以独立 golden，`#7` 的验收只看 IR-A → Region，不必等表达式层。
- IR-A/IR-B 双份类型增加代码量，但换来回退路径与表达式折叠的解耦。
- `Ctx` 对外部类返回 `None`，pass 必须显式处理未知类型；`Ctx::sam` 先返回 `None`，留给 `#10`（该方法已由 [`ADR 0005`](0008-lambda-invokedynamic.md) 删除：SAM 名与签名来自 bootstrap 参数）。
- 预算默认值（深度 256、复制 64 块、类型/糖各 8 轮）是起点，由 `#12` 用 fixture 触发率校准。
- IR 形状变更需要新 ADR；`src/ir/CONTRACT.md` 是施工入口，先改契约再改代码。
