# lambda 与 invokedynamic 还原

`#4` 的研究比较了 CFR、Procyon、Vineflower 对 `invokedynamic` / lambda 的处理，`#6` 把 indy 调用点记成 `InvokeKind::Dynamic { bootstrap }` 并把 `Ctx::sam` 留白等本票拍板。Java 8 的 lambda 与 `::` 方法引用没有独立字节码：全部由 `java.lang.invoke.LambdaMetafactory` 作为 bootstrap 的 `invokedynamic` 表达，实现方法是本类的 `lambda$...` 合成方法（javac 8）或外部目标方法。本 ADR 记录识别协议、IR 落点与形状、捕获绑定、形态阶梯与边界；它同时补上 `#6` 留下的 `Ctx::sam`、`BootstrapRef` 与 `MethodHandle` / `MethodType` 常量三处空白。

javac 8（Temurin 8.0.504）实测形状是下面所有判据的事实来源：

| 源码 | implMethod 引用种类 | `lambda$` 方法 | indy 描述符 |
| --- | --- | --- | --- |
| `() -> 常量/局部` | `REF_invokeStatic` | `private static synthetic`，捕获值按序排在 SAM 形参前 | 只有捕获值 |
| 用到 `this`（含隐式） | `REF_invokeSpecial` | `private synthetic`（实例方法） | 第 0 位是接收者 |
| `T::m` / `T::new` | `REF_invokeStatic` / `REF_newInvokeSpecial` | 无 | 无捕获 |
| `q::trim`（bound） | `REF_invokeVirtual` | 无 | 第 0 位是接收者 |
| `(Runnable & Serializable) () -> ...` | `altMetafactory`，flags=`5`（`SERIALIZABLE\|MARKERS`，markers=0） | 名字带 `$<hash>$` 后缀 | 同左，另生成 `$deserializeLambda$` |

`invokedName` 就是 SAM 方法名（`run` / `get` / `applyAsInt`），`samMethodType` 是擦除后的 SAM 签名，`instantiatedMethodType` 是泛型实例化后的签名（`([I)I`、`(Ljava/lang/String;)Ljava/lang/Integer;`）。这三处信息都在 bootstrap 静态参数里，不依赖 classpath。

本 ADR 原编号 `0005`；合并到 `main` 时 `#18` 的 `0005-method-budgets.md`、`#19` 的 `0006-local-naming.md` 与 `#20` 的 `0007-ir-a-write-array-monitor-nodes.md` 已先落地，故重编号为 `0008`。

## 决策

### 1 识别协议：只认 `LambdaMetafactory` 三件套

一个 indy 调用点只有全部满足下列条件才被判为 lambda 调用点，否则一律「不识别」：

1. `bootstrap.owner` 逐字等于 `java/lang/invoke/LambdaMetafactory`（不学 CFR 只看方法名，否则任何同名的自定义 bootstrap 都会被误判）；
2. `bootstrap.name` 是 `metafactory` 或 `altMetafactory`；
3. 静态参数形状匹配：`metafactory` 恰 3 项，依次是 `MethodType samMethodType`、`MethodHandle implMethod`、`MethodType instantiatedMethodType`；`altMetafactory` 至少 4 项，前 3 项同上、第 4 项是 `int flags`，之后按 flags 顺序跟 marker 数 + `Class` 列表、bridge 数 + `MethodType` 列表，解析越界即不识别；
4. `flags & ~0b111 != 0`（出现未知位）即不识别；只认 `FLAG_SERIALIZABLE(1)`、`FLAG_MARKERS(2)`、`FLAG_BRIDGES(4)`；
5. `implMethod` 引用种类属于 `invokeStatic` / `invokeVirtual` / `invokeSpecial` / `invokeInterface` / `newInvokeSpecial` 五种。

不识别覆盖：Java 9+ 的 `makeConcatWithConstants`（字符串拼接，v0.1 输入固定 major 52，不会出现）、Kotlin / Scala / RetroLambda / 一些库的 indy 协议、自定义 bootstrap。它们保留 `InvokeKind::Dynamic`，直接落到第 6 节的第 3 档（方法级拒绝）。

### 2 IR 落点：新增 `lambda` 阶段，body 自包含

管线插入一个新 stage，`lambda` 在 `convert` **之前**跑，只改 IR-A：

```text
lift ──► structure ──► lambda ──► convert ──► passes
```

`lambda` 把 `ValueOp::Invoke(kind: Dynamic)` 替换成 `ValueOp::Lambda(_)` 或 `ValueOp::MethodRef(_)`，过程中需要递归反编译 impl 方法。递归通过 trait 回调注入，避免 `lambda` 与单方法驱动互相依赖：

```rust
pub trait MethodDecompiler {
    fn decompile_method(&mut self, desc: &MethodDescriptor) -> Result<Body, DiagError>;
}
```

实现方是单方法驱动（`lift → structure → lambda → convert → passes` 的递归调用）。深度由 `Budget::max_lambda_depth` 兜底。

不放进 `passes`：`passes` 的契约是 IR-B → IR-B、不依赖 `model`；lambda 需要 `Ctx`、`CodeView` 与递归前段，塞进去就破了 pass 的纯度。不放进 `emit`：`emit` 契约要求只读 `Unit` + `Ctx`，而捕获绑定属于 `convert` 的 `ValueId` 职责域。

### 3 形状

IR-A 新增两处 `ValueOp` 与 bootstrap 参数模型：

```rust
pub enum ValueOp {
    // …
    Lambda(Arc<LambdaBody>),      // args = 捕获值
    MethodRef(Arc<MethodRefInfo>),// args = [receiver]（Bound/Super）
}

pub struct LambdaBody {
    pub params: Vec<LocalId>,   // lambda 形参，属 body.vars
    pub body: Body,             // 成品 IR-B，已跑完自身的 passes
}

pub struct MethodRefInfo {
    pub form: MethodRefForm,
    pub owner: ClassRef,
    pub name: Arc<str>,               // 构造器引用写 "<init>"
    pub desc: MethodDescriptor,
}

pub enum MethodRefForm { Type, Ctor, Bound, Super }

pub struct BootstrapRef {
    pub owner: ClassRef,
    pub name: Arc<str>,
    pub desc: MethodDescriptor,
    pub args: Vec<BootstrapArg>,
}

pub enum BootstrapArg {
    MethodType(MethodDescriptor),
    MethodHandle(MethodHandleRef),
    Class(ClassRef),
    Int(i32),
    String(Arc<str>),
}

pub struct MethodHandleRef {
    pub kind: RefKind,
    pub owner: ClassRef,
    pub name: Arc<str>,
    pub desc: MethodDescriptor,
}

pub enum RefKind { InvokeStatic, InvokeVirtual, InvokeSpecial, InvokeInterface, NewInvokeSpecial }
```

IR-B 只加两个 `ExprKind`，方法引用用显式 `receiver` 字段（IR-B 没有 `args` 约定）：

```rust
ExprKind::Lambda { params: Vec<LocalId>, body: Box<Body> },
ExprKind::MethodRef {
    form: MethodRefForm,
    owner: ClassRef,
    name: Arc<str>,
    desc: MethodDescriptor,
    receiver: Option<Box<Expr>>,     // Bound/Super 时存在
},
```

`Lambda` / `MethodRef` 的 `effects` 是 `CALLS`：创建点要求值捕获值并分配对象，不可删、不可重排。

**捕获值放进 `ValueOp::Lambda` 的 `args`，不另存数组。** 这不只是风格：`uses` 由 def-use 从 `args` 重算，捕获值若藏在 `LambdaBody` 里就会显示 `uses == 0`，被 §3.4 不变量的死值规则删掉。

`LambdaBody.body` 是**成品** IR-B（自己的 `TypeTable` / `VarTable` 与外层独立），外层 `passes` 不再进入。

### 4 捕获绑定与 `this`

实例 impl 的 slot 0 是 `this`，indy 的 `args[0]` 是接收者；静态 impl 的 `args` 全是捕获值，按序排在 SAM 形参之前。内联用**替换**，不用体内前奏赋值：

1. impl 的接收者必须是 `LocalId { slot: 0, version: 0 }`（`VarInfo.is_this`）；javac 只在这种情形生成实例 `lambda$`，出现别的说明不是 javac 协议 → 不识别；
2. 把嵌套 body 里「impl 的 `this` / 形参 `LocalId`」的每次使用替换成外层 `args[i]` 对应的 `Expr`；接收者替换值就是外层 `this` 时输出 `this`；
3. 捕获表达式只能在**创建点**求值一次，所以禁止把捕获值写成体内的前奏赋值（那会把「创建时求值」变成「每次调用求值」，语义错）。

**effectively-final 物化**：lambda 体内引用的外层变量必须 effectively final。若捕获值引用了经 `coalesce` 会被重写的源码变量，或表达式非纯且在体内使用超过一次，则在 lambda 之前物化一个只赋值一次的合成临时变量，体内引用它。**不给 `VarDecl` 加 `final` 字段**：只赋值一次的合成变量天生满足 effectively final。

### 5 方法引用形态判定

记 `C` = indy 描述符的形参个数、`P` = impl 描述符的形参个数、`S` = `instantiatedMethodType` 的形参个数。判据只用 bootstrap 参数，不看 classpath：

| `implMethod` 引用种类 | 条件 | 形态 | 输出 |
| --- | --- | --- | --- |
| `invokeStatic` | `C == P` | `Type` | `Owner::m` |
| `invokeVirtual` / `invokeInterface` | `C == P + 1` | `Bound` | `<args[0]>::m` |
| `invokeVirtual` / `invokeInterface` | `C == P` | `Type` | `Owner::m`（unbound） |
| `invokeSpecial` | `C == P + 1` 且 `args[0]` 是外层 `this`，`impl.owner != this_class` | `Super` | `super::m` |
| `invokeSpecial` | 其余 | `Bound` | `<args[0]>::m`（`this::m` / 私有方法） |
| `newInvokeSpecial` | `C == P` | `Ctor` | `Owner::new` |

形态与 `S` 必须自洽（`Type` 绑定实例方法时 `S == P + 1`，其余 `S == P`）；不自洽或落不进任何一行 → 不识别。`Bound` 的接收者若为非纯表达式，按第 4 节先物化。

`implMethod` 是本类、`ACC_SYNTHETIC`、有 `Code` 的方法 → 按 lambda 体反编译，走第 4 节；否则走方法引用。名字以 `lambda$` 开头只作诊断信息，不作判据：可序列化 lambda 的名字带 `$<hash>$`，嵌套 lambda 叫 `lambda$null$N`，前缀都不稳定。

### 6 形态阶梯

```text
lambda / 方法引用   （识别成功，首选）
  → 匿名类回退     （lambda 语法不可用而显式实现可用）
    → 拒绝          （方法级占位体 + Unrepresentable，退出码 4）
```

| 档 | 形态 | 诊断 | 退出码 |
| --- | --- | --- | --- |
| 1 | lambda 表达式 / 方法引用 | 无 | 0 |
| 2 | 匿名类回退 | `SugarDiverged`（warn） | 0 |
| 3 | 拒绝 | `Unrepresentable`（error） | 4 |

**第 2 档是预埋的显式等价层**（对齐 ADR-0002 §17 第 2 层），不是常规路径。javac 8 实测从不产出 `FLAG_BRIDGES`，所以对 Java 8 输入第 1 档覆盖全部形状；第 2 档只有一个可判定触发：

- `FLAG_BRIDGES` 非空，且 bridge 的某个 `MethodType` 与 `instantiatedMethodType` 形状不相容（形参个数或返回类型不同）——单一个 lambda 目标类型无法同时满足所有擦除 SAM。

「目标类型不可命名」不作为触发：lambda 的目标类型必须是可命名类型，而匿名类出现在签名里已被 `emit` §4.2 判为类级 `EmitFailed`，两者不会同时成立。其余「lambda 语法承载不了」的形状（非 javac 输入）直接到第 3 档，不另设路径。

匿名类的形态：方法签名取**擦除的 `samMethodType`**（不能用 `instantiatedMethodType`——`public Integer apply(String)` 只是重载，匿名类仍是抽象的、编译失败），body 开头补 `Type p0 = (Type) arg0;` 前奏 cast，body 内联在匿名方法里。lambda 体不可用（递归超预算、impl 反编译拒绝）时第 2 档同样不可用，直接到第 3 档。

**第 2 档一律不采用「保留合成方法 + 匿名类调用它」**：那需要给 `Unit` 开 `force_emit` 例外、多输出一个 `private synthetic` 方法、`this` 捕获还得写 `Outer.this.`，而它的唯一好处只是省一次 body 内联——body 不可用时它也一并不可用。

### 7 lambda 体形态与形参

- 形态：`Body.root == Seq([Return(Some(e))])` → `() -> e`；`void` SAM 且 `Seq([Expr(e)])` → `() -> e`；其余一律块形态 `() -> { … }`。判据由 `emit` 从 `body.root` 派生，不新增字段。
- 形参**一律省略类型**（`ExprKind::Lambda` 不携带类型，类型已经落在嵌套 `Body` 的 `VarTable` 里，取自 `instantiatedMethodType`），输出统一带括号的隐式形态：`() -> …`、`(a) -> …`、`(a, b) -> …`。
- 形参在嵌套 `VarTable` 里是 `is_param = true`、`range = None` 的条目；**命名归 `#19`**，v0.1 起点 `p0..pN`。

### 8 实参位置的 cast

`Ctx` 只能按描述符查单个方法，无法枚举重载，所以「按需加 cast」不可判定。规则改为按位置：

- lambda / 方法引用出现在 `Invoke`（含 `new` 的构造器）**实参位置** → 一律包 `(Iface)`，`Iface` 是调用点返回类型；
- 赋值右值、返回、三元支、字段初值 → 不加（那里目标类型唯一）。

这是唯一既能保证可编译、又不需要做重载分析的做法；代价是常见调用点多一层括号。

### 9 序列化、markers 与 bridges

- `FLAG_MARKERS` 且 marker 非空 → `(Runnable & Serializable)` 形态的交集 cast。为此 `model::TypeRef` 增加 `Intersection(Vec<TypeRef>)`，**只用于打印**，不得出现在 `lower` / `upper` / `resolved` 里（与 `Parameterized` 同等待遇）。javac 的 `flags=5` + markers=0 不产生交集。
- `FLAG_BRIDGES` 非空 → 先按第 6 节的相容性判定：bridge `MethodType` 与 `instantiatedMethodType` 形状相容（仅是擦除差异）就忽略，lambda 会重新推断桥接；不相容才落到第 2 档。javac 8 实测从不产出该位。
- `$deserializeLambda$`：`ACC_SYNTHETIC`，`prepare` 现有过滤即可丢弃。丢弃不影响编译与运行，只破坏序列化往返 → 记一条 `SugarDiverged` warn。

> **v0.2 修订（[ADR 0022](./0022-cross-classfile-synthetic-members.md) §8）**：丢弃是重编译的**必要条件**——源码手写同名方法会与 javac 合成的方法硬冲突，javac 会按可序列化 lambda 重新生成；warn 的理由改为「既有序列化流不可往返」，档位不变。

### 10 合成方法的去留

| 合成方法 | 处理 |
| --- | --- |
| `lambda$...` | 只作 lambda 体来源，输出时丢弃（`prepare` 现有 `ACC_SYNTHETIC` 过滤覆盖），不加 `force_emit` |
| `$deserializeLambda$` | 丢弃，记 `SugarDiverged` |
| `access$...`、`this$0`、`val$x`、bridge | 不在本 ADR，归 [#21](https://github.com/sodekim/kurisu/issues/21) |

`val$x` 只会出现在匿名类里；lambda 路径不会产生它。

### 11 嵌套 body 的 pass 边界、递归与预算

- `ExprKind::Lambda.body` 是成品 IR-B：外层 `passes` 只读不改，pass 遇到 `Lambda` 只透传不递归。它自身那趟已经在递归驱动里跑完 passes。
- 同一个 impl 被多个调用点引用 → 各内联一份（源码里本来就是两个 lambda），不共享。
- 嵌套 lambda（`lambda$null$N` 套 `lambda$...$N`）由递归自然处理。深度用 `Budget::max_lambda_depth` 兜底，起点 8；超限的调用点直接到第 6 节第 3 档。具体默认值由 [#18](https://github.com/sodekim/kurisu/issues/18) 校准。

### 12 `Ctx::sam` 删除、bootstrap 的 dump 文本

`invokedName` = SAM 名、`samMethodType` = 擦除签名、`instantiatedMethodType` = 实例化签名，全部来自 bootstrap，lambda 与匿名类两条路径都不需要 `Ctx::sam`。它是一个没有消费方的 trait 方法，**删除**（v0.1 无外部实现，删除是干净动作）。

`BootstrapRef` 的 dump 文本（`src/ir/CONTRACT.md` §8.3 原留白）：

```text
bootstrap invokestatic java/lang/invoke/LambdaMetafactory.metafactory:(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodHandle;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/CallSite args=[methodtype(()->void), methodhandle(invokespecial Shapes.lambda$lambda$0:()V), methodtype(()->void)]
```

`MethodHandle` / `MethodType` 常量只作为 bootstrap 实参被消费；它们出现在**源码位置**（`LDC`）时 Java 8 源码写不出来 → 方法级 `Unrepresentable`。

## 实现注记（ticket #34，第 2 档补于 ticket 匿名类回退）

- **第 2 档（匿名类回退）已实现**：只有 §6 的判据触发——`FLAG_BRIDGES` 非空且某个 bridge 的 `MethodType` 与 `instantiatedMethodType` 形状不相容（形参个数或返回类型不同，`erasure_compatible` 判据）。`lambda` 阶段此时给 `LambdaBody.anon` / `ExprKind::Lambda.anon` 填 `ErasedSam { name, desc }`（`name` = bootstrap `invokedName`，`desc` = 擦除的 `samMethodType`），`emit` 把整个调用点内联成匿名类：

  ```text
  new Iface() {
      public <擦除返回> <SAM 名>(<擦除形参> a0, ...) {
          <嵌套形参类型> p0 = (<嵌套形参类型>) a0;
          ...内联 body...
      }
  }
  ```

  方法签名取**擦除的 `samMethodType`**，body 前奏 cast 到嵌套 body 记录的形参类型（javac 把它设成 `instantiatedMethodType` 的形参），body 内联、不保留 `lambda$...`，并记一条 `SugarDiverged`（warn，退出码 0）。相容 bridge 仍走第 1 档：lambda/方法引用自己重新推断桥接。
- **第 2 档的捕获重写**：外层 effectively-final 局部直接按名引用；匿名类里 `this` 是匿名实例，因此嵌套 body 的 `this` 捕获打印成 `<外层类>.this`（如 `AnonBridge.this`），`super.m()` 打印成 `<外层类>.super.m()`，`super::m` 打印成 `<外层类>.super::m`。匿名类上下文随嵌套 lambda/方法引用继承，所以内层 lambda 捕获外层 `this` 时也加限定。匿名类体不写字段承接捕获值，javac 会为匿名类隐式捕获这些局部（它们本来就满足 effectively final）。
- **第 2 档的精确边界**（其余一律第 3 档 `Unrepresentable`，退出码 4）：
  - 只对 lambda 体（本类 `ACC_SYNTHETIC` 且有 `Code` 的 impl）生效；方法引用调用点命中不相容 bridge 时没有可内联的 body，直接拒绝；
  - impl 递归反编译失败或 `max_lambda_depth` 超限 → 第 3 档，不输出半成品匿名类；
  - `FLAG_MARKERS` 非空（真正的 marker 接口列表，不是 javac 的 `SERIALIZABLE` 位）且命中不相容 bridge → 第 3 档：Java 8 的交集 cast 只接受 lambda 表达式（`(I & Serializable) new I(){…}` 是编译错误），匿名类也无法追加 marker 接口；
  - 桥接语义本身不重建：输出只实现主接口的擦除 SAM，不生成 bridge 方法。这就是 §6 第 2 档「显式等价层」的既有取舍，不是逐位等价；
  - 匿名方法必须拼出擦除 `samMethodType` 的形参/返回类型；类型不可命名或不可访问时（自定义接口用包私有类型）输出不可编译。v0.1 不查 classpath，不预检这一点；
  - body 的 `return` 表达式必须可赋给擦除返回类型、前奏 cast 必须是合法 cast；javac 形状（擦除返回是实例化返回的超类型、擦除形参是实例化形参的超类型）成立，其余手写形状不保证；
  - `ExpressionName` 之外的隐式接收者不重写：匿名类体里对内层类 `Outer.this` 的既有 `OuterThis` 节点仍按 `X.this` 打印（X 是词法外层，仍可解析）。
- javac 8 实测从不产出 `FLAG_BRIDGES`，所以 T0/T1 的 Java 8 输入仍在第 1 档；回归覆盖是手写 classfile（`tests/lambda_bridges.rs`）：静态 impl、实例 impl（`this` 捕获）、实例 impl（`super` 调用）三个调用点，javac 8 重编译并运行，输出与原类一致。
- 补充三处**加法式**形状，嵌套 body 保持自包含、捕获值留在外层类型空间：
  - `LambdaBody.markers` / `MethodRefInfo.markers` 承接 `FLAG_MARKERS`，`convert` 只把它变成 `TypeRef::Intersection` 的打印 cast；
  - `ExprKind::Lambda.captures` 存外层表达式，`emit` 按「嵌套 body 里非 SAM 的 `is_this`/`is_param` 局部（slot 升序）」逐位替换；物化（一次性合成临时变量）只在外层发生，体内不写前奏赋值；
  - `InvokeKind::Dynamic.bootstrap` 装箱，仅为控制 `ExprKind`/`Stmt` 尺寸。
- javac 8 把 `(Runnable & Serializable) () -> ...` 编成 indy 返回 `Runnable` + `checkcast Serializable`；`convert` 把「直接 cast 一个 lambda/方法引用」的两步折成一个 `(Runnable & Serializable)` 交集 cast，避免输出把 lambda 目标类型写成非函数式接口。
- `$deserializeLambda$` 的丢弃诊断由驱动在方法表扫描时记 `SugarDiverged`（warn），`prepare` 仍按 `ACC_SYNTHETIC` 过滤。
- `super::m`：javac 8 实测把它编成合成 `lambda$...` 方法而不是直接 `invokespecial` 引用，因此 V0.1 的 `Super` 形态在 javac 8 输入上通常走 lambda 路径（输出 `() -> super.m()`）；`Super` 判定仍按 §5 的表保留给直接 `invokespecial` 调用点。

## 与契约的差异

`src/ir/CONTRACT.md` 与 `src/emit/CONTRACT.md` 需要下列 8 处改动（`#13` 的施工清单）：

1. `ir` §3.2：`ValueOp` 加 `Lambda(Arc<LambdaBody>)`、`MethodRef(Arc<MethodRefInfo>)`；新增 `LambdaBody`、`ErasedSam`、`MethodRefInfo`、`MethodRefForm`、`BootstrapRef`、`BootstrapArg`、`MethodHandleRef`、`RefKind`；`args` 表加两行。
2. `ir` §3.3：`model::TypeRef` 加**只供打印**的 `Intersection(Vec<TypeRef>)`。
3. `ir` §3.4 / §5.4：新增四条不变量（`Lambda.args` 是捕获值、嵌套 body 是成品、`MethodRef` 的 `args` 形状、`receiver` 的存在条件）。
4. `ir` §5.2：`ExprKind` 加 `Lambda`（含第 2 档的 `anon: Option<ErasedSam>`）/ `MethodRef`。
5. `ir` §6：删除 `Ctx::sam`。
6. `ir` §7：`Budget` 加 `max_lambda_depth`（起点 8）。
7. `ir` §8.3 / §8.5：补 `bootstrap …`、`lambda …`（第 2 档加 ` fallback=anonymous`）、`methodref …` 的 dump 文本。
8. `emit` §3.1 / §3.3 / §5.6 / §5.7 / §6：`lambda$` 与 `$deserializeLambda$` 的丢弃依据、`Lambda` / `MethodRef` 渲染、实参位置 cast、交集 cast、匿名类回退档、`MethodHandle` / `MethodType` 降级。

## 考虑过的选项

- **只看 bootstrap 方法名（CFR 的做法）**：被拒。任何名为 `metafactory` 的自定义 bootstrap 都会被误判；校验声明类零成本。
- **lambda 放进 IR-B `passes`**：被拒。跨方法递归 + `CodeView` + `Ctx` 会把 IR-B→IR-B 的纯 pass 变成第二个前段。
- **lambda 放进 `emit`（`Unit` 挂 side table、按 `(method, bci)` 查）**：被拒。捕获绑定需要 `ValueId`，`emit` 会被迫反推值图，破坏「只读 `Unit` + `Ctx`」的不变量。
- **捕获值用体内前奏赋值承接**：被拒。求值时机从「创建时一次」变成「每次调用」，语义错。
- **捕获值另存数组、不放 `args`**：被拒。def-use 看不到它们，会被死值规则删掉。
- **回退用「保留合成方法 + 匿名类调用它」**：被拒。需要 `Unit` 的 `force_emit` 例外、多一个私有合成方法、`this` 捕获要写 `Outer.this.`；body 不可用时同样失效，收益只剩省一次内联。
- **从不给 lambda 加实参 cast**：被拒。`foo(Runnable)` / `foo(Callable)` 并存时 javac 报 ambiguous，违反「保证可重编译」。
- **一律加 cast（含赋值右值）**：被拒。噪声更大、无额外收益。
- **markers 用匿名类表达（不能写交集类型）**：被拒。`new Runnable(){…}` 无法再 `implements Serializable`，语义丢失更严重。
- **忽略 markers 直接 `(Runnable)`**：被拒。序列化语义丢失，而交集 cast 的代价只是一个打印用的 `TypeRef` 变体。
- **`Ctx::sam` 保留恒 `None`**：被拒。三处 bootstrap 信息已足够，留着是无消费方的死契约面。
- **递归 lambda 特判内联**：被拒。表格判据已覆盖常规形状；真遇到自引用按第 3 档拒绝，不做特例。

## 后果

- `#13` 按「与契约的差异」8 条施工；IR 形状变更先改 `src/ir/CONTRACT.md` 再改代码。
- `#18` 接 `Budget::max_lambda_depth` 的默认值与触发率校准。
- `#19` 接 lambda 形参命名（`p0..pN` 只是起点，形参已是 `VarTable` 真实条目）。
- `#12` 的 fixture 要覆盖六类：非捕获 lambda、`this` 捕获、局部捕获、三种方法引用、嵌套 lambda、序列化 lambda，各带一条非 javac indy 的拒绝反例。
- `#21` 接走 `this$0` / `access$` / 成员嵌套类。
- `emit` 的实参 cast 规则会改变 golden 形状（`foo((Runnable) () -> …)`）；golden 变更可追溯到本 ADR。
- `Lambda` / `MethodRef` 是 IR-B 新增的嵌套 `Body` 持有者：任何一个 pass 误入嵌套 body 都会让同一份代码被处理两次。这条由 `ir` §5.4 不变量与 golden 共同守住。
