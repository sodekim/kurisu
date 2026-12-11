# 原型：局部/匿名类内联回宿主

> wayfinder 票：[#55 原型：局部/匿名类内联回宿主](https://github.com/sodekim/kurisu/issues/55)
> 输入：[#44 研究](../../docs/research/local-anon.md)、[ADR 0015](../../docs/adr/0015-output-unit-local-anon.md)
> 一次性原型，不合并、不进产品树。分支 `t3/prototype-local-anon-inline`。

## 要回答的问题

用**真实 javac 8 产物**验证 ADR 0015 的最小形态：

1. 匿名类/局部类的类体能不能内联回宿主方法，而不是写成独立的 `Outer$1.java`？
2. `this$k` / `val$x` 这些合成捕获字段和构造参数能不能折叠成宿主作用域里的表达式？
3. 输出能不能被 `javac 8` 重新编译，并且运行结果与原 classfile 逐行一致？
4. 最小可行形态是什么，哪些形状必须回退或声明为边界？

刻意不做：CFG / 分支 / 循环（宿主方法体只支持直线代码）、lambda 体宿主（#57）、枚举常量体（#58）、`access$` 内联（#48）、独立回退类（ADR 0015 档 2/3）、多类错误语义（#49）。宿主必须是输入单元里的顶层类，且与内联类同包。

## 运行

```bash
# 需要 mise（temurin-8）、cargo、Git Bash
./check.sh
```

`check.sh` 依次：

1. 用 javac 8（`-g -source 8 -target 8`）编译 `fixtures/`；
2. `cargo run` 读 classfile、内联、写出 `work/gen/fixtures/*.java`，报告存 `work/report.txt`；
3. 断言 15 个宿主、16 个嵌套类全部内联；生成源里没有 `val$` / `this$` / `$<数字>` 残留（唯一例外见下）；
4. 用 javac 8 编译生成源，再分别跑原类和生成类的 `fixtures.Run`，逐行 diff；
5. 跑 6 个边界探针（lambda / enum / private access / this(...) / nested host / unusedinit），每个都必须退出 4 并给出预期诊断；
6. 跑快照语义探针：`final int x = next()` 折叠后只求值一次，而把 `next()` 搬进类体会按 `run()` 次数求值；
7. 编译 `probes/fail`，断言 javac 8 拒绝“宿主局部被重新赋值”的内联形态（effectively final 门）。

产物全在 `work/`（已 gitignore）。

## 语料

### 正向：15 个宿主 / 16 个嵌套类

| fixture | 宿主上下文 | 形状 | 折叠的捕获 |
| --- | --- | --- | --- |
| `AnonCapture` | 实例方法 | 匿名类实现接口，读宿主字段 + 静态字段 + 局部 | `this$0`、`val$b` |
| `LocalCapture` | 静态方法 | 局部类，两个 `new` 使用点 | `val$a` |
| `CtorAnon` | 静态方法 | 匿名类继承带参类 + 实例初始化块 + 基类实参 | `val$n` |
| `InitHost` | 实例初始化块 / 静态初始化块 | 两个局部类（`<init>` / `<clinit>`，`method_index=0`） | `this$0`；无 |
| `AnonField` | 实例字段初始化器 | 匿名类读宿主字段（`<init>` 里 `putfield`） | `this$0` |
| `AnonCtorHost` | 构造器体 | 匿名类读字段 + 构造器参数 | `this$0`、`val$p` |
| `LocalInCtor` | 构造器体 | 局部类读字段 + 构造器参数 | `this$0`、`val$p` |
| `LocalCtor` | 静态方法 | 局部类有自己的构造参数 + 字段 + 捕获 | `val$a` |
| `LocalRunnable` | 静态方法 | 局部类 `implements Runnable` | `val$a` |
| `LocalUnused` | 静态方法 | 局部类从未实例化、无捕获 | 无 |
| `LocalUnusedCapture` | 静态方法 | 局部类从未实例化、**有**捕获 | 保留字段/参数（无调用点可折叠） |
| `AnonArg` | 静态方法 | 匿名类作方法实参 | `val$k` |
| `AnonReturn` | 静态方法 | 匿名类作返回值 | `val$k` |
| `AnonOuterValue` | 实例方法 | `Outer.this` 作**值**传给静态方法 | `this$0` |
| `AnonSnapshotLocal` | 静态方法 | 捕获 `final int x = Trace.next()`，验证只求值一次 | `val$x` |

合计 **16 个捕获字段折叠**；`LocalUnusedCapture` 的 1 个字段保留（没有调用点能读到捕获实参，见“边界”）。

### 边界探针

| 目录 | 形状 | 预期 |
| --- | --- | --- |
| `probes/lambda` | lambda 体里的局部类，`EnclosingMethod` 指向 `lambda$run$0` | `LocalClassInLambda`，跳过（#57） |
| `probes/enumhost` | 枚举常量匿名体，`EnclosingMethod` 指向枚举类且 `method_index=0` | `EnumConstantHostUnsupported`（#58） |
| `probes/privateaccess` | 匿名类读私有字段 → `access$000(this$0)` | `NeedsAccessor`（#48） |
| `probes/thisdeleg` | 局部类 `L() { this(a + 1); }`，捕获只出现在委托构造器实参里 | `CaptureViaThisDelegation` |
| `probes/nested` | 局部类里再声明局部类（`this$1` 链、跨类捕获字段） | `nested host`，跳过 |
| `probes/unusedinit` | 未实例化、无引用的局部类，位于实例/静态初始化块（`method_index=0`） | `LocalClassUnhosted`（无法区分 `<init>` / `<clinit>`） |

### 语义探针

- `probes/snapshot`：`final int x = next()` 的类体读 `x`（2 次 `run()` 仍只求值 1 次）；把 `next()` 直接搬进类体则 2 次 `run()` 求值 2 次。证明捕获折叠必须折叠**值**，不能把调用表达式搬进类体。
- `probes/fail`：宿主局部在 `new` 之后被重新赋值，javac 8 拒绝（“must be final or effectively final”）。这是折叠 `val$x` 到宿主局部时的输出侧门，不是输入侧形状（javac 8 本身不会产出这种 classfile）。

## 结果

| 检查 | 结果 |
| --- | --- |
| 15 个宿主全部写出 | 15/15 |
| 16 个嵌套类内联 | 16/16（15 个捕获全折叠，1 个保留合成字段） |
| 生成源被 javac 8 编译 | 15/15 通过 |
| 原类 vs 生成类运行 trace | **16 行完全一致**，`calls=1`（快照局部只求值一次） |
| `val$` / `this$` / `$<数字>` 残留 | 除 `LocalUnusedCapture` 的保留字段外为 0 |
| 6 个边界探针 | 全部按预期退出 4 并给出诊断 |

关键生成片段：

```java
// AnonCapture.run：匿名类内联，this$0 → AnonCapture.this
Runnable r = new Runnable() {
    public void run() {
        Trace.add(AnonCapture.this.field + b + AnonCapture.sfield);
        return;
    }
};

// CtorAnon.run：基类实参只留在 new 上，super 之后的语句成为初始化块
Base b = new Base(n + 1) {
    {
        Trace.add(n);
    }
    int calc() {
        return this.value + n;
    }
};

// LocalCapture.run：局部类插在首个引用前，构造参数被删掉
class Local {
    Local() { super(); return; }
    int v() { return a + 1; }
}
Local l = new Local();
```

## 结论

### 最小可行形态

1. **分类只看 `InnerClasses` 自身条目**：`inner_name == null` → 匿名；`outer_class_info == null` 且 `inner_name != null` → 局部；`outer != null` → 成员（本原型直接跳过）。名字 `$1` 只用于诊断，不参与判定。
2. **宿主先信 `EnclosingMethod`**：`class_name` 给宿主类，`method` 给宿主方法。`method_index == 0`（字段初始化器、实例/静态初始化块）时扫 `<init>` 与 `<clinit>`，取真正提到目标类的方法；无引用（未实例化）且 `method_index == 0` 时无法判定归属，本原型报 `LocalClassUnhosted`；方法名存在时用它，找不到再扫“提到目标类”的方法。
3. **捕获绑定 = 构造器前段 + 调用点实参**：对每个 `<init>`，在 `super/this` 调用之前匹配 `this.<final synthetic> = <param>`，记录“字段 ← 参数槽”；再在所有 `new C(...)` 调用点按参数下标取实参。`this$0` → `Host.this`，`val$x` → 宿主局部/参数名。删除字段、构造参数、前段赋值、调用点实参，把类体里的 `this.<field>` 读替换成捕获表达式。
4. **匿名类**：`new Base(基类实参) { 字段 + 实例初始化块 + 方法 }`。基类实参从 `super(...)` 的参数槽映射到调用点实参；`super` 之后的残余语句成为初始化块（去掉 `return`）；不输出构造器。基类型取“唯一接口，否则超类”，多接口/超类+接口 → 回退。
5. **局部类**：`class Name { 字段 + 构造器 + 方法 }`，插在宿主方法里第一个引用事件之前；没有引用时插在方法体开头（构造器在 `super` 之后）。构造参数按折叠结果过滤；调用点同步删实参。
6. **渲染层必须按 `InnerClasses.inner_name` 给局部类命名**：classfile 的二进制名可能包含外层局部类名（如 `NestedHost$1L1$1L2`），直接按 `$` 拆会得到 `NestedHost.1L1.1L2` 这种非法源码名。本原型给 `Ctx` 加了 binary → source name 映射，`New`、类型、cast 都走这个映射。
7. **`<clinit>` 输出成 `static { ... }`**；`<clinit>` 和匿名类初始化块里的 `return` 必须丢弃（Java 不允许在静态/实例初始化块里 `return`）。

### javac 8 实测事实

| 事实 | 证据 |
| --- | --- |
| 构造参数顺序是**外围实例 → 声明的/基类参数 → 捕获局部**，捕获不是固定的前缀 | `Probe$1` 是 `(Probe, int baseArg, int n)`；`CtorAnon$1` 是 `(int baseArg, int n)`；`LocalCtor$1L` 是 `(int v, int a)` |
| 局部类构造器的 `Signature` 属性**省略合成参数**，描述符才是准的 | `LocalCapture$1Local` 描述符 `(I)V`，`Signature: ()V`；`LocalCtor$1L` 描述符 `(II)V`，`Signature: (I)V`。`javap` 按 Signature 显示成 `Local()`，只看它会把捕获参数吞掉 |
| `EnclosingMethod.method_index == 0` 表示字段初始化器 / 实例初始化块 / 静态初始化块，`method` 为 null | `InitHost$1L`、`InitHost$1S`、`AnonField$1` 的 `EnclosingMethod: #x.#0` |
| 捕获赋值在 `super(...)` **之前** | 所有 fixture 的 `<init>` 前段都是 `this.val$… = iload_*`，然后才是 `invokespecial <super>` |
| 匿名类 `super` 之后的语句就是实例初始化块 | `CtorAnon$1.<init>`：`super(iload_1)` 后接 `Trace.add(iload_2)` |
| `this$k` 指向**直接**外围类实例；多层嵌套靠字段链 | `L2` 的 `this$1` 类型是 `L1`，`L1` 的 `this$0` 类型是 `Shapes` |
| 局部类二进制名会带上外层局部类名 | `Shapes$1L1$1L2`；匿名类同理 `Probe$1OuterL$1` |
| 私有成员走 `access$000`，包级成员直接 `getfield` | `Probe$1` 对 `private int priv` 调 `Probe.access$000`；本原型 fixture 用包级字段，类体里没有 `access$` |
| 匿名类继承**成员类**时，`super` 的第一个实参是外围实例；源码 `new Member() {}` 不写它 | `Probe$2` 的 `super(this$0)`；本原型有这个分支，但成员类宿主不在语料里 |

### 失败边界

| 触发 | 本原型结果 | 说明 |
| --- | --- | --- |
| lambda 体宿主 | 跳过，`LocalClassInLambda` | 宿主是 `lambda$…`，v0.2 不内联（#57） |
| 枚举常量匿名体 | 跳过，`EnumConstantHostUnsupported` | 宿主是枚举类、`method_index=0`、超类是枚举；不能当普通匿名类（#58） |
| 类体调用 `access$…` | 跳过，`NeedsAccessor` | 需要 #48 的跨类合成成员解析；本原型不内联 |
| 捕获经 `this(...)` 转发 | 跳过，`CaptureViaThisDelegation` | 委托构造器本身没有前段赋值，捕获在目标构造器里；ADR §5 的“逐个构造器扫前段”不够，需要构造器链合成 |
| 局部类里再有局部/匿名类 | 跳过，`nested host` | `this$1` 链和跨类捕获字段需要自底向上处理；本原型只证明一层 |
| 未实例化的局部类有捕获 | 内联但保留字段/参数，`kept=1` | 没有调用点能确定捕获值；保留合成成员是 tier-1 快照形态。构造器前段赋值必须搬到 `super` 之后 |
| 未实例化、无引用，且在初始化块（`method_index=0`） | `LocalClassUnhosted` 跳过 | 没有使用点区分 `<init>`/`<clinit>`；可用行号启发式，或接受该类不写出 |
| 宿主局部被重新赋值 | 拒折叠（`stores > 1`）；`probes/fail` 证明 javac 拒绝该输出 | javac 8 输入本身不会产生这种捕获（源要求 effectively final）；这是反编译器改写局部变量后的门 |
| 捕获实参不是局部/`this` | 拒折叠 | javac 8 只把局部/`this` 放进合成参数；方法调用/字段表达式只会在反编译器把局部传播掉之后出现（见 `probes/snapshot`） |
| 匿名类多使用点 / 多构造器 / `this(...)` | 防御性报错（javac 不会产出） | 复制类体会改变类身份，ADR 已判回退 |
| 局部/匿名类带非恒定 static 成员 | 防御性报错（javac 8 源码不允许） | 只能来自非 javac 字节码 |
| 宿主方法不是直线代码 | lifter 拒绝整个宿主 | **本原型未验证** ADR §4 的“最低公共 block”插入；内联本身是表达式级，受限的是原型 lifter |
| 宿主方法失败 / 独立回退 / `access$` 内联 | 不在本原型 | 分别归 #48、#56 与产品阶段 |

### 对 ADR 0015 的落点

1. **§5 补构造器链合成**：`this(...)` 委托的局部类，捕获字段在目标构造器前段赋值，委托构造器把捕获值作为 `this(...)` 实参转发。当前“逐构造器扫 `this.field = param`”拿不到委托构造器的绑定；需要沿 `this(...)` 把参数映射到目标构造器，或明确把这种形状判为回退（本原型选后者）。
2. **§5 的快照来源要区分“javac 形状”和“输出形状”**：javac 8 的 `val$x` 实参只会是局部/`this`，所以纯 javac 输入下“方法调用/可变字段”不会作为捕获实参出现；它们只在反编译器把局部传播/改写后出现。快照 tier 仍需要，但门是“输出里的宿主局部是否 effectively final / 是否是稳定值”，不是“输入参数是不是表达式”。
3. **§2/§4 的“无引用 → 方法开头”要加条件**：没有调用点时捕获值不可知，本原型的做法是**保留字段/参数**（tier 1），而不是折叠；保留时构造器前段赋值必须搬到 `super` 之后。若后续版本试图对未实例化类折叠捕获，插入点必须在“最后一个被捕获局部的声明之后”，不能放方法开头。
4. **§6/§11 的实现细节**：匿名类初始化块 = `super` 之后的构造器事件（去掉 `return`）；基类实参按构造器参数槽映射，不要假设捕获参数在前；局部类/匿名的 `New`、类型、cast 都要按 `inner_name` 改名；`<clinit>` 要输出 `static { ... }`；构造器 `Signature` 不能当参数表来源。
5. **§11 的插入点模型**：构造器里的局部类需要 `AfterSuper`（不是 bci 0），`<clinit>` 的 `return` 要在渲染前丢弃；这两个小点不做就会产出不可编译的源码。

### 局限

- **宿主方法只支持直线代码**。内联/捕获折叠是表达式级操作，和 CFG 无关；但“局部类插在最低公共 block”没有在本原型里验证，分支/循环宿主留给结构化那层。
- **只做一层**：宿主必须是顶层类。局部类里的局部类（`this$1` 链、跨类捕获字段）被报告为 `nested host`，没有实现自底向上递归。
- **没有独立回退类**：ADR 0015 的档 2/3/5 不在本原型；`access$` 内联（#48）、lambda（#57）、枚举（#58）也不在。
- **成员类不在语料**：`Probe$2` 只用于 `javap` 事实核对，没进正向矩阵；`new Member() {}` 的隐式外围实参分支实现了，但没有 fixture 覆盖。
- **非 javac 形状**：多使用点/多构造器匿名类、非法 static 成员、多接口基类等只做了防御性报错，无法用 javac 8 产出，所以没有“实测通过”的结论。
- 生成代码只求可编译、行为一致，不做可读性打磨：构造器里保留 `return;`、不使用 import、局部类缩进固定 8/12 空格。

## 文件

```text
prototype/local-anon-inline/
  Cargo.toml                 # 独立 workspace（不进产品 workspace）
  check.sh                   # 复现入口
  fixtures/fixtures/         # 15 个宿主 + Base/Trace/Run，全部 javac 8 编译
  probes/lambda/             # lambda 体宿主
  probes/enumhost/           # 枚举常量体
  probes/privateaccess/      # access$ 边界
  probes/thisdeleg/          # this(...) 转发捕获
  probes/nested/             # 局部类里的局部类
  probes/snapshot/           # 捕获值 vs 调用表达式的求值次数
  probes/fail/               # 重新赋值捕获，javac 必须拒绝
  src/main.rs                # 直线 lifter（借自 #15）+ 表达式/类渲染 + CLI
  src/nest.rs                # 分类、宿主解析、捕获折叠、内联计划
```
