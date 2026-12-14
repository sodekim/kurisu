# 嵌套外部实例：实例层、链索引与 `Outer.this` 折叠

状态：已接受（v0.3 规划，2026-12-14；编号 0034 由 [#90](https://github.com/sodekim/kurisu/issues/90) 定稿）。

v0.2 验收 §7.1 把 `java/util/TreeMap$AscendingSubMap$AscendingEntrySetView` 与 `javax/swing/Box$Filler$AccessibleBoxFiller` 记成「两层以上嵌套的兄弟父类」类级失败，并顺手写下「`this$0` 是直接宿主，与深度无关」。研究票 [#76](https://github.com/sodekim/kurisu/issues/76) 的 javac 8 实测否掉了这句话的前提：字段确实指向直接宿主，但字段名里的 `k` 是直接宿主的**实例层**（`static` 成员层级不推进），所以非 static 深链是 `this$1`/`this$2`，static 宿主才是 `this$0`。本 ADR 把「实例层」与「链索引」拆成两个量，钉死 `this$k` 的识别、读取折叠、构造器首参与失败口径。非 static 深链的既有行为不变；static 前缀从失败变成功；外来外层实例继续类级失败。

对应决策票 [#86](https://github.com/sodekim/kurisu/issues/86)、父 map [#73](https://github.com/sodekim/kurisu/issues/73)。事实底座来自 [#76](https://github.com/sodekim/kurisu/issues/76) 的 `docs/research/v03-lambda-nested-this.md` §4 与本 ADR 的复核；所有 javac 行为都在 Temurin `1.8.0_504`（`-g`）上实测。

## 事实底座

| 源码结构 | 直接宿主 | 叶子类字段 | 构造器首参 |
| --- | --- | --- | --- |
| `Outer { class Mid { class Leaf } }` | `Mid` | `this$1:Mid` | `(Mid)` |
| `Outer { class B { class C { class D } } }` | `C` | `this$2:C` | `(C)` |
| `Outer { static class Mid { class Leaf } }` | `Mid`（static） | `this$0:Mid` | `(Mid)` |
| `Mix { static class S { class M { class N } } }` | `M` | `M.this$0:S`、`N.this$1:M` | `(M)` |
| `TreeMap { static AscendingSubMap { class AscendingEntrySetView } }` | `AscendingSubMap` | `this$0:AscendingSubMap` | `(AscendingSubMap)` |
| `Box { static Filler { class AccessibleBoxFiller } }` | `Filler` | `this$0:Filler` | `(Filler)` |
| `Deep2 { class B { class C { m(int q) { class D } } } }` | `C` | `val$q` 在 `this$2` **前** | `(C,int)` |
| `Collide { class Inner { int this$0; } }` | `Collide` | 合成字段被改名成 `this$0$`；源码的 `this$0` 保留 | `(Collide)` |

两个容易看错的点：

1. **字段声明顺序 ≠ 构造器参数顺序。** `Deep2$B$C$1D` 的类体字段是 `val$q` 在前、`this$2` 在后；构造器描述符是 `(Deep2$B$C,int)`，外部实例永远第一。任何「按字段顺序推参数顺序」的写法都是错的。
2. **静态层级不推进 `k`。** 静态成员层级只能在 `k` 的计数里被跳过，不能在链下标里被跳过：`Mix$S$M$N` 的链索引是 3，`M` 的实例层是 1，所以 `N` 用 `this$1`；`M` 自己的 `this$0` 指向 static 的 `S`。

定义（`chain` 从最外层到输入类，输入类在内）：

```text
outer_index      = chain.len() - 2                     // 直接宿主的链索引
instance_level(i) = |{ j in 0..=i : !chain[j].is_static() }| - 1
outer_field_level = instance_level(outer_index)          // this$k 的 k
```

`chain[0]`（最外层类）算非 static；static 成员在 `InnerClasses.inner_class_access_flags` 里带 `ACC_STATIC`（`src/model/nest_plan.rs` 的 `NestLevel::is_static`）。上面四个例子分别是 `(outer_index, outer_field_level)` 的 `(1,1)`、`(2,2)`、`(1,0)`、`Mix$S$M$N` 的 `(2,1)`。

## 决策

### 1 两个量：`outer_index()` 与 `outer_field_level()`

`NestPlan` 把现在的 `outer_level()` 拆成两个互相独立的量：

- `outer_index()`：直接宿主的**链索引**，给 `OuterThis { level }`、`member_outer`、`drop_super_inner_arg`、`drop_delegated_external_arg`、`rewrite_external_param_reads` 用；
- `outer_field_level()`：直接宿主的**实例层**，只用于注释与诊断，不再拿来拼字段名、也不参与匹配。

`OuterThis { level }` 的语义保持**链索引**不变：`emit::render::enclosing_class(current, level)`（`src/emit/render.rs:2099`）按 `$` 段取第 `level` 个类，`X.this` 打印的就是链上第 `level` 层；`src/ir/value.rs` 与 IR 契约里“`this$k` 的 k”的注释改成“链索引”，不再把它当字段名。

`can_restore`（`src/model/nest_plan.rs`）不再拼 `this$<k>` 去找字段，而是找输入类自己那一个 `final + synthetic`、类型等于 `chain[outer_index]` 的字段（应当恰好一个）；命中字段的名字记进计划（`outer_field_name`，只作注记——javac 在源码声明同名 `this$0` 时会把它改名成 `this$0$`）。没有这样的字段时走既有的「零字段转发」支。

`nest::rewrite_outer_reads`（`src/nest.rs`）对 `FieldGet` 的 owner（字段声明类）取链索引 `depth`，宿主索引 `h = depth - 1`，要求 `desc == chain[h]` 的类，且名字属于 javac 的外部实例字段族（`this$` + 数字，允许尾部 `$` 改名）；不再要求 `k` 等于链索引或实例层。**本类**字段用计划里的 `outer_field_name` 精确匹配（`final + synthetic` 已在 `can_restore` 验过）；**祖先**字段的 `Fieldref` 不带 `AccessFlags`，族名是唯一可用的守卫，对「祖先自己也声明了同形 `this$k` 用户字段」是已知盲区（与非 javac 漏条目同类，只影响手写/病态输入）。receiver 规则不变：本类字段要求 `this`（`LocalGet slot 0 v0`，且 `depth == input_depth`），祖先字段要求 `OuterThis { level: depth }`。`drop_outer_stores` 同样用 `outer_field_name`；`this(...)` 首参与 `super(...)` 头继续用链索引。

### 2 识别：结构优先，名字只作注记

采用与 #84（匿名类继承内层父类与访问器构造器）**同一条**外部实例字段判据：字段按 `desc == 直接宿主` + `final + synthetic` 识别，名字不参与「是不是外部实例字段」的判断，`k` 只作注记。

原因是 javac 自己就会改名：源码里声明 `int this$0` 时，合成外部实例字段叫 `this$0$`（实测），名字严格会在**受支持的 javac 8 输入**上误拒这类类。v0.3 只吃 javac 8 并不能救名字严格——这条限制对 javac 8 自身就不成立。零字段转发例外保留：类里没有 `final + synthetic` 且类型为直接宿主的字段时，要求每个 `<init>` 的首参都是直接宿主类型，按已还原处理。

不把族名（`this$` + 数字）当作主判据的另一个理由是参考实现：CFR/Vineflower/Procyon 都不看名字，只看构造器首段赋值与字段形状；kurisu 只在**读点/存储点**保留族名，因为祖先 `Fieldref` 拿不到 `AccessFlags`。

### 3 读取折叠：目标类 `X.this`，不串接

每个 `this$k` 读折叠成**字段类型所指宿主**的 `X.this`（`level` 是该宿主的链索引），因此：

- `this.this$2.this$1.this$0` → `Outer.this`（逐级读自然塌缩，因为下一跳的 receiver 已是 `OuterThis`）；
- `this.this$2` → `C.this`；`this.this$1` → `Mid.this`；
- static 宿主 → `AscendingSubMap.this`（`AscendingEntrySetView` 在词法上被 `AscendingSubMap` 包着，`AscendingSubMap.this` 合法）。

不输出 `B.this.Outer.this` 这种逐级串接，也不按字段声明类打印。`NameTable` 的遮蔽回退（`demo.Deep.B.this`）保持现状：它在全限定名与简单名之间选择，不改变 `OuterThis` 的 `level` 语义。

### 4 构造器首参与 `super` 头

- 首参永远是**直接宿主**实例（`Leaf(Mid)`，不是最外层），之后才是捕获值/普通参数；不得按字段声明顺序推参数顺序。
- `super(...)` 头：首参是 `OuterThis` 且**等于**父类要求的外层类 → 丢首参写 `super(rest)`；是该外层类的**子类型**且 `hierarchy.is_subtype == Yes` → 同样丢；`Unknown` 不收；其余（真正的 `expr.super(...)`）→ 类级 `CtorUnrepresentable`（v0.3 不做限定 `super`）。
- **宿主壳 fail closed。** 单类入口的宿主壳链一律 `super_: None`（`src/emit/mod.rs:859`），壳里写不出 `Host extends Mid`；如果父类要求的隐式外层实例只在子类型层面成立，壳模式下打印 `super()` 会过不了 javac（只有 `-cp` 能把子类型证明喂给类池时才会走到这一支）。`NestPlan` 带一个“宿主类体随输出单元写出”的位（`hosts_in_emit_unit`）：batch 入口为 `true`，单类入口为 `false`；为 `false` 时只认“等于”，子类型分支不生效，落 `CtorUnrepresentable`——与修前行为一致，不算回归。

### 5 失败与降级

| 情形 | 输出 | 诊断 | 级别 |
| --- | --- | --- | --- |
| 类型/修饰符全中，或零字段转发 | `this$k` 读 → `X.this`；首参省略 | — | — |
| 类型或修饰符不符（无零字段转发） | 保留外部实例字段与构造参数，`putfield` 在 `super` 后 | `SugarDiverged` | 类级成功 |
| 保留参数但 `super` 头指向非 static 成员类，首参不是 `OuterThis`（外来实例） | — | `CtorUnrepresentable` | 类级失败 |
| 同上，但子类型证明依赖未写出的宿主类体（壳模式） | — | `CtorUnrepresentable` | 类级失败 |
| `this$k` 读的 receiver 不在 `this` 链 | 方法占位 | `Unrepresentable` | 方法级 |

恢复失败不升级成类级失败：保留字段/参数的形态是可编译的降级（`Stat$Mid$Leaf` 在 v0.2 就是这么写出的）。`putfield` 从 `super` 前搬到 `super` 后沿用 ADR 0011 §6。

### 6 独立回退类的 `this.this$k` 链

独立回退类（局部类/匿名类，含 lambda 体宿主）不参与 `OuterThis` 折叠：`this$k`/`val$x` 字段与构造参数原样保留，读取按普通字段链打印（`this.this$2.this$1.this$0`），构造器首参不省略。这是 ADR 0015 §7 与 ADR 0020 §1/§4 的既有形态，本 ADR 只把它写成显式边界，不改行为。

### 7 两个 JDK 样本的判据与预期

- `java/util/TreeMap$AscendingSubMap$AscendingEntrySetView`：`this$0:AscendingSubMap`，`outer_index = 1`、`outer_field_level = 0` → 还原；`super` 首参 `AscendingSubMap` 是 `TreeMap$NavigableSubMap` 的子类型（`AscendingSubMap extends NavigableSubMap`）→ 丢首参，写 `super()`；类级成功。`iterator()` 的字节码把 `AscendingSubMap.this` 作为 `SubMapEntryIterator` 构造器的首参，源码需要限定 `new`（`AscendingSubMap.this.new SubMapEntryIterator(…)`），v0.3 不支持 → 该方法是方法级占位（`Unrepresentable`），不是类级失败。
- `javax/swing/Box$Filler$AccessibleBoxFiller`：`this$0:Filler`，`outer_index = 1`、`outer_field_level = 0` → 还原；`super` 首参 `Filler` 是 `java/awt/Component` 的子类型（`Filler extends JComponent`）→ 丢首参，写 `super()`；类级成功且无占位。

T2 的判据只是这两个类的 verdict 从失败变写出，并观察 `SugarDiverged` 下降与可能新增的 1 个方法占位；不设新门，baseline 由验证票 [#89](https://github.com/sodekim/kurisu/issues/89) 重签。

### 8 文档与编号

- ADR [0011](./0011-nested-class-synthetic-members.md) §6 与 [0012](./0012-constructor-initialization.md) §7 只加 v0.3 修订指针，正文的旧事实按本 ADR 更正；`GLOSSARY.md` 的“外部实例字段”按实例层改写。
- 规格落点：v0.3 规格的嵌套类章节（`this$k` 与成员类 `super`）+ ADR 索引 + 决策落点矩阵，由规格票 [#90](https://github.com/sodekim/kurisu/issues/90) 收编。
- 编号：合入 `main` 时 0029（静态初始化）、0030（糖还原）、0031（数组形态）、0032（编译门）、0033（`$` 类名拼写）都已被占用，本 ADR 取下一个空号 `0034`；并入 v0.3 规格时仍可能整体重编，正文引用用相对路径，不写死别处的编号。

## 考虑过的选项

- **名字严格（要求 `name == this$<outer_field_level>`）**：被拒。javac 在源码声明同名 `this$0` 时会把合成字段改名成 `this$0$`（实测），名字严格在受支持的 javac 8 输入上就会误拒；#84 已按类型识别，两票不能留两套判据。族名（`this$` + 数字）只留在读点/存储点，因为祖先 `Fieldref` 不带 flags。
- **把 `OuterThis.level` 改成实例层**：被拒。`X.this` 的打印、`member_outer`、`drop_super_inner_arg` 都按类身份工作，实例层区分不了 `Mix$S$M` 与 `Mix$S$M$N` 的宿主；实例层只该出现在注释与诊断里。
- **沿用「`this$0` 是直接宿主，与深度无关」**：作废。实测 `this$1`/`this$2` 存在；`this$0` 只是实例层 0 的拼写。
- **恢复失败升级成类级失败**：被拒。保留字段/参数是可编译的降级形态，升级只会把能写出的类变成无输出。
- **壳模式下也放行子类型分支**：被拒。壳不输出继承关系，`super()` 过不了 javac；“少还原一个类”比“输出不可编译”好。
- **支持 `expr.super(...)` / 限定 `new`**：被拒（v0.3）。外来外层实例继续 `CtorUnrepresentable`；`AscendingEntrySetView.iterator()` 的方法占位可接受。
- **按字段声明顺序推构造器参数顺序**：被拒。`Deep2` 实测 `val$q` 可以排在 `this$2` 前面。

## 后果

- `SugarDiverged` 中由 static 宿主（`this$k` 下标按链索引算错）产生的那部分消失；名字被 javac 改名（`this$0$`）的类不再误拒；`CtorUnrepresentable` 少掉两个 JDK 样本所属的 5 条根因行；`AscendingEntrySetView.iterator()` 可能新增 1 个方法占位（限定 `new`），由 [#89](https://github.com/sodekim/kurisu/issues/89) 重签时记录。
- `NestPlan` 增 `outer_index` / `outer_field_level` / `hosts_in_emit_unit`；`src/nest.rs` 的字段名匹配改用实例层；`src/emit/render.rs` 只改注释；壳模式（单类入口）保持修前行为。
- 成员类输入（单类入口，无 `-cp`）的 `super` 子类型证明仍因类池未知而类级失败；这是可编译优先的既有边界，不是本 ADR 新引入的。
- 测试面：T1 新增 `NestedStaticHost`（static 宿主 + 子类型 `super`，两个 JDK 样本的最小同形）、`NestedMixedStatic`（static 前缀 + 非 static 后代，钉 `this$0`/`this$1`）、`NestedDeep`（三层非 static 防回归）、`LambdaDeepThis`（回退类保留 `this.this$k`）；T0 复用 `InnerSuper`（同宿主 `super` 与零字段转发）与 `ParentInner`（外来实例仍类级失败），不加 ASM 负例。
- 规格：新增 ADR 0034 进索引；ADR 0011 §6 / 0012 §7 的旧事实按本 ADR 更正。

## 实测片段

```java
public class Mix {
    int a = 1;
    static class S {
        int s = 2;
        class M {
            int m = 3;
            class N {
                int f() { return m + s; }
            }
        }
    }
}
```

```text
Mix$S$M    : final Mix$S this$0
Mix$S$M$N  : final Mix$S$M this$1
N.f        : getfield this$1; getfield M.m
             getfield this$1; getfield M.this$0; getfield S.s
```

源码自己占用 `this$0` 时，javac 给合成字段加 `$` 后缀：

```java
public class Collide {
    int x = 1;
    class Inner {
        int this$0 = 7;                    // 源码声明的普通字段
        int f() { return this$0 + Collide.this.x; }
    }
}
```

```text
Collide$Inner : int this$0;
                final Collide this$0$;
```
