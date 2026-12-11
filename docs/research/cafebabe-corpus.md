# cafebabe 0.9.0 语料验证与缺口清单

> 票：[#2 cafebabe 语料验证与缺口清单](https://github.com/sodekim/kurisu/issues/2)
> 分支：`research/cafebabe-corpus` · 日期：2026-12-10 · 基线：`main@abc4b5d`
> 环境：Windows x64，rustc/cargo 1.100.0，Temurin JDK 8.0.504+1 与 25.0.5+8.0.LTS（mise 管理）

## 结论

> 复核（#39，2026-12）：本笔记 §1.1 的 3,244 个 class 是四个库 jar（commons-lang3 3.14.0、guava 33.0.0-jre、jackson-databind 2.17.0、asm 9.6），不是 `cfr_tests/src_8`。`cfr_tests` 的 `src_8` 只有 297 个 `.java`；规格 §9.4 的早期写法已在 v0.1 验收勘误中更正。语料组成与校验和见 `corpus/MANIFEST.toml`。

**采用 `cafebabe` 0.9.0 作为解析地基，不做带新 API 的长期 fork；用一层薄 adapter 补齐反编译需要的派生信息，并 vendor 两个最小补丁（未发布的 panic 修复 + 大 switch 分配保护）。**

- 在 **22,837 个 `.class`**（JDK 8 `rt.jar` 全量 19,502 + 4 个常用库 3,244 + `javac` 生成的 91 个边缘/变体类）上，`cafebabe 0.9.0` **解析失败 0 个**，`ParseOptions::parse_bytecode(false)` 同样 0 失败。
- 反编译所需的字段**全部可取**：opcode 绝对起始偏移、相对跳转、宽指令操作数、switch、行号、LVT/LVTT 作用域、原始 `Signature`、异常表、`StackMapTable`、`InnerClasses`、`BootstrapMethods`、注解。
- 需要 adapter 补的是**派生视图**，不是原始数据：指令长度、绝对跳转目标、StackMap 帧 pc、LVT/LVTT 合并、常量字符串的 CESU-8 回退、Signature AST。
- 严格校验**没有拒绝任何 javac 合法产出**；但 `ParseOptions` 只有 `parse_bytecode(bool)` 一个开关，没有更宽的“宽松模式”。
- 0.9.0 在**畸形输入**上存在已知 panic（[#61](https://github.com/staktrace/cafebabe/issues/61)），上游已在 `main` 修复但**尚未发版**（crates.io 最高仍是 0.9.0）；这是 vendor 而不是直接依赖 crates.io 0.9.0 的主要理由。
- 备选：`ristretto_classfile` 0.35.0 在同一语料上解析并 `verify()` 全部通过，可作为差分 oracle / 后备；`classfile-parser` 0.3.8 缺少 LVT/LVTT/行号/Signature 的类型化 API，不适合作为地基。

---

## 1. 验证方法

### 1.1 语料

| 语料 | 内容 | 说明 |
| --- | --- | --- |
| `rt.jar` | JDK 8 `jre/lib/rt.jar` 全量 `.class` | 19,502 个；真实 Java 8 javac 产物 |
| 常用库 | commons-lang3 3.14.0、guava 33.0.0-jre、jackson-databind 2.17.0、asm 9.6 | 3,244 个；含一个 `module-info.class` |
| `javac8` | 自写边缘类，JDK 8 `javac -g` | 26 个；major 52 |
| `javac25` | 同一批源码，JDK 25 `javac --release 8 -g` | 25 个；major 52 |
| `javac8-extra` | `-parameters`、超长 `goto_w`、非法代理对字符串 | 3 个；major 52 |
| `javac8-nodebug` | 同一批源码，`-g:none` | 29 个；无 LNT/LVT |
| `javac7` | 子集，JDK 8 `javac -source 7 -target 7 -g` | 8 个；major 51 |

合计 **22,837 个 class**、**184,157 个带 `Code` 的方法**、**5,143,598 个 opcode**。包含同一源码的多套编译变体，因此文件数不等于唯一源码数；这是有意的，用来覆盖 `-g`、`--release`、旧 class 版本等差异。

边缘类覆盖：`tableswitch`/`lookupswitch` 的 0–3 字节 padding、`wide` 局部变量与 `iinc`、`goto_w`、`invokedynamic`/lambda/方法引用、`StackMapTable`、异常表与 `finally`、`synchronized`、泛型 `Signature`/LVTT、内部类/匿名类/局部类、枚举 switch、注解与类型注解、未配对代理对的字符串常量。

### 1.2 独立校验 harness

用临时 Rust crate（`cafebabe = "=0.9.0"`、`ristretto_classfile = "=0.35.0"`、`classfile-parser = "=0.3.8"`）做三件事：

1. 递归解析目录下所有 `.class`，统计成功/失败与失败原因。
2. 用**独立实现的 JVMS 指令长度扫描器**重新走一遍 `code` 字节，逐条对照 `cafebabe` 的 `(offset, Opcode)`：
   - 指令起始偏移是否一致；
   - 分支目标 `pc + relative` 是否落在 opcode 起点；
   - `wide` 的操作数是否与原始字节一致；
   - switch 的 padding 是否正确；
   - LNT 的 `start_pc`、LVT/LVTT 的 `start_pc + length`、异常表边界、StackMap 累计帧 pc 是否都落在 opcode 起点（或 `code.len()`）。
3. 用 `ristretto_classfile` / `classfile-parser` 解析同一批文件，比较成功率和 API 完整度。

harness 不在仓库内（本票只提交本笔记），但关键不变量和命令在 §7/§9 给出。核心公式：

```text
instruction_len(i) = offsets[i+1] - offsets[i]          // 最后一条用 code.len() - offsets[last]
branch_target      = pc + relative_offset               // JVMS 分支偏移相对 opcode 地址
stackmap_pc(0)     = offset_delta
stackmap_pc(n)     = stackmap_pc(n-1) + offset_delta(n) + 1
```

`StackMapTable` 的累计公式来自 [JVMS 8 §4.7.4](https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.4)；分支偏移相对 opcode 地址来自 [JVMS 8 §6.5](https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-6.html)（各分支指令条目）。

### 1.3 构建命令

```bash
# JDK 8 直接编译（JDK 8 的 javac 没有 --release；--release 是 JDK 9 的 JEP 247）
mise exec java@temurin-8.0.504+1 -- javac -g -encoding UTF-8 -d corpus/javac8 src/*.java
mise exec java@temurin-8.0.504+1 -- javac --release 8 -version
# -> javac: invalid flag: --release（预期；见 JEP 247）

# 用 JDK 25 的 javac 生成 --release 8 产物（major 52）
mise exec java@temurin-25.0.5+8.0.LTS -- javac --release 8 -g -encoding UTF-8 -d corpus/javac25 src/*.java

# 抽取 rt.jar 全部 .class（Python zipfile；也可用 JDK 8 的 jar xf）
python - <<'PY'
import zipfile, os
rt = r"C:/Users/sodekim/AppData/Local/mise/installs/java/temurin-8.0.504+1/jre/lib/rt.jar"
out = r"corpus/rt"
with zipfile.ZipFile(rt) as z:
    for i in z.infolist():
        if i.filename.endswith(".class"):
            p = os.path.join(out, i.filename)
            os.makedirs(os.path.dirname(p), exist_ok=True)
            open(p, "wb").write(z.read(i))
PY

# harness（临时 crate）
cargo run --release --bin probe -- scan corpus/rt
cargo run --release --bin probe -- alt corpus/rt
```

`mise where java@temurin-8.0.504+1` 返回 JDK 路径；`mise exec ... -- javac` 能正确切到 8/25。

---

## 2. 解析成功率

### 2.1 总表

| 语料 | class 文件 | 带 `Code` 的方法 | opcode | 解析失败 | 仅 `parse_bytecode(false)` 可解析 |
| --- | ---: | ---: | ---: | ---: | ---: |
| JDK 8 `rt.jar` | 19,502 | 154,726 | 4,439,943 | **0** | 0（全部本来就能解析） |
| 常用库 | 3,244 | 29,083 | 453,650 | **0** | 0 |
| `javac8` 边缘类 | 26 | 103 | 50,715 | **0** | 0 |
| `javac25 --release 8` | 25 | 103 | 50,669 | **0** | 0 |
| `javac8-extra` | 3 | 6 | 48,037 | **0** | 0 |
| `javac8 -g:none` | 29 | 109 | 98,752 | **0** | 0 |
| `javac7`（major 51） | 8 | 27 | 1,832 | **0** | 0 |
| **合计** | **22,837** | **184,157** | **5,143,598** | **0** | **0** |

`classify` 对 `rt.jar` 跑失败原因分类，输出为空；即在这个 Java 8 语料上没有可归因的失败模式。

### 2.2 失败模式（源码层面，未在合法语料触发）

`cafebabe` 的失败基本都是 `ParseError`，带属性/方法上下文，例如：

- magic 不对、流被截断、u1/u2/u4 越界（`lib.rs` 的 `read_u1/u2/u4`）；
- 常量池 tag/索引/类型不匹配，`CONSTANT_Utf8` 无法解码；
- 字段/方法描述符或非限定名非法、字段/方法重复；
- 跳转目标不是 opcode 起点（`ByteCode::validate_jumps`）；
- 未知 opcode、`wide` 子 opcode 非法、`tableswitch` 的 `low > high`、`lookupswitch` 的 `npairs < 0`；
- 属性长度与声明不符、StackMapTable discriminant 非法、module 结构约束不满足、文件末尾有多余字节。

来源：[`bytecode.rs`](https://docs.rs/cafebabe/0.9.0/src/cafebabe/bytecode.rs.html)、[`attributes.rs`](https://docs.rs/cafebabe/0.9.0/src/cafebabe/attributes.rs.html)、[`constant_pool.rs`](https://docs.rs/cafebabe/0.9.0/src/cafebabe/constant_pool.rs.html)。

### 2.3 负向对照：严格跳转校验与 `ParseOptions`

把 `javac8/corpus/TryCatch.class` 中 `complex` 方法偏移 4 的 `if_icmpne` 的两字节操作数改成 `0x7fff`：

```text
default:      Err("Invalid opcode offset after applying jump for opcode at offset 4
                   of bytecode of Code attribute 0 of class method 1")
no-bytecode:  Ok
```

这说明：

- `ByteCode::validate_jumps` 确实在解析期拒绝非法跳转；
- `ParseOptions::parse_bytecode(false)` 会跳过 opcode 解码和跳转校验，但**仍解析** `Code` 原始字节、异常表、LNT/LVT、StackMapTable；
- 没有“保留 bytecode、但关闭跳转校验”的选项。

---

## 3. 反编译所需字段是否可取

统计为 §2 全部语料的合计；`cafebabe` API 路径均为 0.9.0 的 docs.rs 源码/类型页。

| 反编译需要 | cafebabe 提供 | 实测 | 评价 |
| --- | --- | --- | --- |
| opcode 绝对起始偏移 | `ByteCode.opcodes: Vec<(usize, Opcode)>`，文档明说 offset 相对 `Code` 数据段起点 | 5,143,598 条 opcode 的起始偏移与独立扫描**逐条一致** | 完整 |
| 跳转目标 | `JumpOffset = i32`，`Goto/If*/Jsr` 存**相对**偏移；switch 存 default + cases 相对偏移 | 329,029 条分支指令的每个目标都落在 opcode 起点 | 原始数据完整，但**绝对目标要 adapter 算** |
| 宽指令 | `Iload(u16)`/`Istore(u16)`/`Iinc(u16,i16)`/`Ret(u16)` 等把 narrow/wide 折叠成同一 variant | 428 条 `wide` 的操作数与原始字节一致 | 值完整；**丢失 wide 标记和编码宽度**（长度可由 offset 推导） |
| switch padding | 解析时 `(ix + 3) & !3` 跳过 padding；`Tableswitch`/`Lookupswitch` 存语义表 | 2,916 个 switch；padding 0/1/2/3 四档全部覆盖 | 语义完整；**padding 长度未存**，可由 pc 重算 |
| 行号 | `AttributeData::LineNumberTable(Vec<LineNumberEntry>)`，`start_pc + line_number` | 183,858 张表 / 1,042,239 条，全部 `start_pc` 命中 opcode | 完整 |
| 局部变量作用域 | `LocalVariableTable`：`start_pc`、`length`、`name`、`descriptor`、`index` | 65,208 张 / 178,444 条，起止均命中 opcode 或 `code.len()` | 完整；rt.jar 仅 24% 方法有 LVT，需命名回退 |
| 泛型局部变量 | `LocalVariableTypeTable`：`start_pc`、`length`、`name`、`signature`、`index` | 16,112 张 / 26,068 条，作用域有效 | 完整；signature 是原始字符串 |
| 泛型签名 | `AttributeData::Signature(Cow<str>)`（类/字段/方法） | 32,357 个 | **只有原始字符串，没有 AST/解析** |
| 异常表 | `ExceptionTableEntry { start_pc, end_pc, handler_pc, catch_type: Option<Cow<str>> }` | 30,241 条，边界/handler 全部合法；`end_pc == code.len()` 合法 | 完整 |
| StackMapTable | `AttributeData::StackMapTable(Vec<StackMapEntry>)`，含 `offset_delta`、`VerificationType`；`Uninitialized { code_offset }` 是绝对 code offset | 68,634 张 / 285,111 帧；累计 pc 全部命中 opcode，uninitialized 偏移也命中 | 原始数据完整；**帧 pc 要 adapter 累计** |
| InnerClasses / EnclosingMethod | `AttributeData::InnerClasses`、`EnclosingMethod` | 30,899 个 InnerClasses 条目 | 完整 |
| BootstrapMethods / invokedynamic | `AttributeData::BootstrapMethods(Vec<BootstrapMethodEntry>)`；`InvokeDynamic { attr_index, name_and_type }` | 1,096 个 bootstrap 条目（rt.jar 469、库 585、边缘类 14） | 完整；adapter 用 `attr_index` 索引 class 级数组 |
| 注解 / 类型注解 | `RuntimeVisible/InvisibleAnnotations`、`RuntimeVisible/InvisibleTypeAnnotations`、`AnnotationDefault`、`MethodParameters` | 9,814 个注解、1,906 个类型注解 | 完整 |
| 常量字符串 | `LiteralConstant::String(Cow<str>)` / `StringBytes(&[u8])` | 未配对代理对示例命中 `StringBytes` | **adapter 必须处理 `StringBytes`**，不能假设 UTF-8 |
| 原始 code / max_stack / max_locals | `CodeData { code: &[u8], max_stack, max_locals, ... }` | 全部语料 | 完整 |
| 常量池索引 | `constant_pool` 私有；`constantpool_iter()` 不返回索引且跳过 Utf8 | 见 [#53](https://github.com/staktrace/cafebabe/issues/53) | 反编译源码不需要；round-trip/字节码重写需要 fork |
| 指令长度 / wide 标记 | 无直接字段 | 可由 `opcodes` 相邻 offset + `code.len()` 推导 | adapter 可补，不必 fork |

对应源码/类型页：

- [`ByteCode`](https://docs.rs/cafebabe/0.9.0/cafebabe/bytecode/struct.ByteCode.html)、[`Opcode`](https://docs.rs/cafebabe/0.9.0/cafebabe/bytecode/enum.Opcode.html)、[`JumpOffset`](https://docs.rs/cafebabe/0.9.0/cafebabe/bytecode/type.JumpOffset.html)
- [`CodeData`](https://docs.rs/cafebabe/0.9.0/cafebabe/attributes/struct.CodeData.html)、[`AttributeData`](https://docs.rs/cafebabe/0.9.0/cafebabe/attributes/enum.AttributeData.html)、[`StackMapEntry`](https://docs.rs/cafebabe/0.9.0/cafebabe/attributes/enum.StackMapEntry.html)、[`ExceptionTableEntry`](https://docs.rs/cafebabe/0.9.0/cafebabe/attributes/struct.ExceptionTableEntry.html)、[`LocalVariableEntry`](https://docs.rs/cafebabe/0.9.0/cafebabe/attributes/struct.LocalVariableEntry.html)、[`LineNumberEntry`](https://docs.rs/cafebabe/0.9.0/cafebabe/attributes/struct.LineNumberEntry.html)
- [`ParseOptions`](https://docs.rs/cafebabe/0.9.0/cafebabe/struct.ParseOptions.html)

### 3.1 关于 `wide`、switch padding 和指令长度的具体结论

`cafebabe` 的 `Opcode` 把 wide 与 narrow 折叠：

```text
Iload(u16)  // both wide and narrow
Istore(u16) // both wide and narrow
Iinc(u16, i16) // both wide and narrow
Ret(u16)    // both wide and narrow
```

因此：

- 栈模拟只关心操作数，**不受影响**；428 条 wide 的 `u16` 操作数我们逐条与原始字节比对，全部正确。
- 若需要反汇编文本/字节码重写，必须从 `code.code[pc] == 0xc4` 或相邻 offset 还原 wide 信息，`cafebabe` 不提供。
- switch padding 不存，但 `pc` 已知，`padding = (4 - ((pc + 1) % 4)) % 4` 可精确重算；四档 padding 都在语料中出现并被正确跳过。
- 指令长度可由 `offsets[i+1] - offsets[i]` 得到，最后一条用 `code.len() - offsets[last]`；这是 adapter 必须提供的第一个派生 API。

### 3.2 StackMapTable 的累计 pc

`StackMapTable` 的 `offset_delta` 不是绝对 pc。JVMS 8 §4.7.4 规定：

```text
frame 0: offset = offset_delta
frame n: offset = previous_offset + offset_delta + 1
```

我们用这个公式对 68,634 张表 / 285,111 帧逐一求 pc，全部命中 opcode 起点；`VerificationType::Uninitialized { code_offset }` 本身是绝对 code offset，也全部命中。adapter 必须实现这个累计，不能把 `offset_delta` 当 pc 用。

---

## 4. 严格校验与 `ParseOptions`

### 4.1 是否拒绝 javac 合法产出

**没有。** 22,837 个 class（含 `-g:none`、`-parameters`、`--release 8`、major 51、`goto_w`、`wide`、未配对代理对、`module-info`）全部解析成功；`classify` 在 `rt.jar` 上没有输出。

这不能证明“所有 Java 8 javac 产出都不会被拒”，但覆盖了：

- `javac` 8 与 `javac` 25 `--release 8` 两套代码生成；
- `-g` / `-g:none` / `-parameters`；
- major 51/52；
- 典型合成成员：lambda、bridge、`$VALUES`、`$SwitchMap`、`access$`、`try-with-resources`、`finally` 复制；
- JDK 8 `rt.jar` 全量，而不是抽样。

### 4.2 `ParseOptions` 能放宽到什么程度

`ParseOptions` 只有一个字段/方法：

```rust
pub struct ParseOptions { /* 私有字段：parse_bytecode: bool */ }
pub fn parse_bytecode(&mut self, parse: bool) -> &mut ParseOptions
```

来源：[`lib.rs` 的 `ParseOptions`](https://docs.rs/cafebabe/0.9.0/src/cafebabe/lib.rs.html)。

- `parse_bytecode(false)` 跳过 `ByteCode::from`（opcode 解码 + 跳转校验），`CodeData.bytecode = None`；仍然解析全部常量池、字段/方法、属性、异常表、LNT/LVT/StackMapTable。
- 没有关闭常量池校验、重复成员校验、属性长度校验、module 校验、版本门控的开关。
- 因此如果某个合法 class 在非 bytecode 路径被拒，**没有官方宽松模式**；只能改源码/ vendor。我们的语料没有触发这种情况。

### 4.3 已知 panic 与畸形输入

0.9.0 对畸形输入不是完全“返回 Err”的：

- 94 字节的构造 class，其 `EnclosingMethod` 指向一个 descriptor 为无效 modified UTF-8（`Utf8Bytes`）的 `NameAndType`，`parse_class` 会 **panic** 在 `constant_pool.rs:401`：`Attempting to get utf-8 data from non-utf8 constant pool entry!`。我们用 `catch_unwind` 复现到 `PANIC`。
- 上游 issue [#61](https://github.com/staktrace/cafebabe/issues/61) 记录：mutation testing 在 817k 个变异 class 中发现 **236 次 panic**，全部在同一调用点。
- 修复在 `main`：[commit af72a820](https://github.com/staktrace/cafebabe/commit/af72a820d5961cc6b1733c10a7f64b2ec28dc5bd)（2026-11-14），但 crates.io 最高版本仍是 0.9.0（2025-06-03），**修复未发版**。
- 另一个源码层面的风险：`tableswitch`/`lookupswitch` 在读取前按 `high-low+1` / `npairs` 做 `Vec::with_capacity`，没有先与 `code.len()` 对照；恶意 class 可以让它请求超大分配。合法 javac 不会，但接受不可信输入时应加保护。

来源：[`constant_pool.rs`](https://docs.rs/cafebabe/0.9.0/src/cafebabe/constant_pool.rs.html)、[#61](https://github.com/staktrace/cafebabe/issues/61)、[修复 commit](https://github.com/staktrace/cafebabe/commit/af72a820d5961cc6b1733c10a7f64b2ec28dc5bd)。

### 4.4 与 JVMS 的一致性

`cafebabe` README 自述：实现了 JVMS 第 4 章的大部分结构，做 4.8 的格式检查，但“不完全”，`Signature` 等属性可能没有完整校验。来源：[README](https://github.com/staktrace/cafebabe/blob/main/README.md)。

我们观察到的严格点都与 JVMS 一致：

- 分支目标必须是 opcode 起点（[JVMS 4.9.1](https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.9.1)）；
- `tableswitch` 的 `low <= high`、`lookupswitch` 的 `npairs >= 0`（[JVMS 6.5.tableswitch](https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-6.html#jvms-6.5.tableswitch)、[6.5.lookupswitch](https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-6.html#jvms-6.5.lookupswitch)）；
- 有 `Dynamic`/`InvokeDynamic` 常量时必须恰好一个 `BootstrapMethods`（[JVMS 4.7.23](https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.23)）；
- 字段/方法名与描述符的非限定名约束（[JVMS 4.2.2](https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.2.2)）。

它也有宽松处：`Signature` 不校验、`InnerClasses` 访问位 `from_bits_truncate`、`Code` 的 `max_stack`/`max_locals` 不做数据流校验、`lookupswitch` 的 key 排序不强制。对反编译不是问题。

> 注意：issue [#41](https://github.com/staktrace/cafebabe/issues/41) 中 `CONSTANT_Class` 名为 `Ljava/lang/String;` 的 class 被拒，不是误报；JVMS 4.4.1 要求 binary name，JVM 自己也会报 `Illegal class name`。这是严格校验的正确行为，不是 javac 产出。

---

## 5. 与 `ristretto_classfile` / `classfile-parser` 的取舍

### 5.1 解析成功率

同一批 22,837 个 class：

| 解析器 | 版本 | 解析成功 | 额外校验 | 说明 |
| --- | --- | ---: | --- | --- |
| `cafebabe` | 0.9.0 | **22,837 / 22,837** | 解析期格式/跳转检查 | 0 失败 |
| `ristretto_classfile` | 0.35.0 | **22,837 / 22,837** | `verify()` 也全部通过 | 0.36.0 要求 rustc 1.100.1，本机 1.100.0 无法直接构建 |
| `classfile-parser` | 0.3.8 | 22,836 / 22,837 | 无 verifier | 唯一失败：`asm-9.6/module-info.class`（Java 9 module，超出 v0.1 Java 8 范围） |

因此“解析成功率”本身不能区分三者；差异在 API 形态、依赖、维护和健壮性。

### 5.2 API 对比

| 维度 | `cafebabe` 0.9.0 | `ristretto_classfile` 0.35.0 | `classfile-parser` 0.3.8 |
| --- | --- | --- | --- |
| 许可证 | **0BSD** | Apache-2.0 OR MIT | MIT |
| 最新发布 | 2025-06-03（0.9.0） | 2026-12-06（0.36.0） | 2024-10-10（0.3.8） |
| 维护状态 | 作者标 `passively-maintained`；仓库 2026-11 仍有修复 | 活跃；仓库 2026-12 仍推送 | crate 停在 2024-10；仓库 2026-04 有未发布提交 |
| 字符串/常量池 | **零拷贝 `Cow`，常量池已解析成 class/name/descriptor** | `from_slice` 可借用字符串；字段/方法仍存 CP 索引 | 完全原始：`this_class: u16`、`name_index/descriptor_index`、`Vec<ConstantInfo>` |
| opcode 偏移 | `Vec<(usize, Opcode)>` | `Instruction::with_offsets` | `Vec<(usize, Instruction)>` |
| 指令长度 | 无；可由相邻 offset 推导 | `Instruction::byte_len(byte_offset)` | 无；可由相邻 offset 推导 |
| wide | 折叠成 `u16` variant | 保留 `_w` variant（`Iload_w` 等） | 保留 `*Wide` variant |
| switch padding | 跳过；语义表保留 | `byte_len` 计入 padding | 解析时对齐；偏移保留 |
| 行号 / LVT / LVTT | 全部有，`CodeData.attributes` 里 | 全部有，typed `Attribute::LineNumberTable/LocalVariableTable/LocalVariableTypeTable` | **没有 typed 支持**（源码中 0 处 `LocalVariable`/`LineNumber`/`Signature`），只有原始 `AttributeInfo.info` |
| Signature | 原始 `Cow<str>`，无 AST | typed `Attribute::Signature`（仍是索引） | 无 typed 支持 |
| StackMapTable | typed frames + offset_delta | typed frames + offset_delta | 有 `StackMapTableAttribute` parser，但需手动从 raw attribute 调 |
| 异常表 | typed + catch_type 已解析 | typed | typed `ExceptionEntry`（catch_type 是 u16） |
| 注解/类型注解 | typed | typed | 无 typed 支持 |
| 常量池索引 | **不暴露**（issue #53） | 暴露 raw index，有 helper | 暴露 raw index |
| writer | 无（issue #33 仍 open） | `ClassFile::to_bytes` | 无 |
| verifier | 解析期部分格式检查 | `verify()` | 无 |
| 依赖 | `bitflags`、`cesu8`（2 个，无传递依赖） | ahash、bitflags、byteorder、getrandom、hashbrown、indexmap、thiserror（7 个） | bitflags、cesu8、nom 7 |
| Rust 版本 | edition 2018，低要求 | 0.36 要 1.100.1；0.35 要 1.99.1 | 较旧 |
| 错误类型 | `ParseError`，带属性/方法上下文；无字节偏移 | `Error` enum | `String` |
| 对反编译的适配度 | **最高**：名字/描述符/常量已解析，零拷贝 | 中：指令信息最好，但 CP 要自己解析 | 低：几乎全部要自己解析 |

来源：

- cafebabe：[crates.io](https://crates.io/crates/cafebabe/0.9.0)、[README](https://github.com/staktrace/cafebabe/blob/main/README.md)、[ByteCode](https://docs.rs/cafebabe/0.9.0/cafebabe/bytecode/struct.ByteCode.html)、[constant_pool.rs](https://docs.rs/cafebabe/0.9.0/src/cafebabe/constant_pool.rs.html)
- ristretto：[crates.io](https://crates.io/crates/ristretto_classfile/0.35.0)、[instruction.rs](https://docs.rs/ristretto_classfile/0.35.0/src/ristretto_classfile/attributes/instruction.rs.html)、[attribute.rs](https://docs.rs/ristretto_classfile/0.35.0/src/ristretto_classfile/attributes/attribute.rs.html)、[class_file.rs](https://docs.rs/ristretto_classfile/0.35.0/src/ristretto_classfile/class_file.rs.html)
- classfile-parser：[crates.io](https://crates.io/crates/classfile-parser/0.3.8)、[ClassFile](https://docs.rs/classfile-parser/0.3.8/classfile_parser/types/struct.ClassFile.html)、[code_attribute](https://docs.rs/classfile-parser/0.3.8/classfile_parser/code_attribute/index.html)

### 5.3 取舍

- **主解析器选 cafebabe**：反编译器最需要“名字/描述符/常量已解析”和零拷贝；这两点它最好。缺的指令长度/绝对目标/StackMap pc 都是小派生，adapter 可补。
- **ristretto 作为差分 oracle / 后备**：指令表示更完整（wide、byte_len、writer、verifier），如果后续需要字节码重写或严格验证，可换；代价是 CP 解析和依赖更重。
- **classfile-parser 不作为地基**：Java 8 解析没问题，但 LVT/LVTT/行号/Signature/注解没有 typed API，等于把 cafebabe 已经做好的工作重新做一遍；且 module-info 失败。
- **不建议现在就 fork cafebabe 加新 API**：上游仍在接收 PR，0.9.0 之后 main 有修复；先把 adapter 写薄，等确有 round-trip/CP index 需求再 fork。

---

## 6. 推荐：adopt + 薄 adapter + vendor 最小补丁

### 6.1 采用策略

1. 依赖 `cafebabe 0.9.0` 的 API 语义（`ByteCode`/`Opcode`/`AttributeData`/`CodeData`）。
2. 在 `kurisu` 内建一个 `classfile` adapter 模块，输出反编译 IR 需要的派生视图（§7）。
3. **vendor** `cafebabe 0.9.0` 到 `vendor/cafebabe`，用 `[patch.crates-io]` 指向本地，打两个最小补丁：
   - backport [af72a820](https://github.com/staktrace/cafebabe/commit/af72a820d5961cc6b1733c10a7f64b2ec28dc5bd)：`NameAndType` descriptor 先确认是有效字符串，避免 `utf8()` panic；
   - 在 `tableswitch`/`lookupswitch` 的 `Vec::with_capacity` 前，把 `jump_count`/`pair_count` 与 `code.len()/4`、`code.len()/8` 做上限校验，超出返回 `ParseError`，避免恶意 class 触发超大分配。
4. 不整体 fork；不复制上游代码到 `src/` 里改，保持 vendor 目录可对照上游 diff。
5. 上游若发布 0.9.1（含 panic 修复），再评估切回 crates.io。

**为什么不是直接 `cafebabe = "0.9.0"`？** 因为 0.9.0 的 panic 修复在 main 上但未发版；反编译器会接受用户给的任意 `.class`，一次 panic 就足够破坏 CLI。`catch_unwind` 可以做边界，但 `panic = "abort"` 配置下无效，且不能防大分配；vendor 更稳。

**为什么不是 fork 到自己的 GitHub 再发 crate？** 目前只需要两个小补丁，fork 的发布/同步成本大于收益；等需要 instruction extent/absolute target/CP index 等上游 API 变更时再考虑。

### 6.2 何时重新评估 fork

- 需要 **bytecode writer / round-trip**（上游 issue #33 仍 open）；
- 需要 **常量池索引** 或逐字节 opcode 执行（上游 issue #53 明确不暴露）；
- 需要 **宽松解析**（关闭跳转校验、接受非法 class）或 **错误字节偏移**；
- vendor 补丁累积到超过 ~100 行，或上游长期不回应。

---

## 7. Adapter 层必须补的 API 清单

按 v0.1 反编译（栈模拟 + CFG 结构化 + Java 8 源码输出）排序。

### P0 — 没有它就无法做 CFG / 栈模拟

| # | API / 视图 | 建议签名 | 为什么需要 | 怎么实现 |
| --- | --- | --- | --- | --- |
| 1 | 指令区间 | `struct Instr { pc: usize, len: usize, end: usize, wide: bool, raw: u8 }`；`fn extents(code: &CodeData) -> Vec<Instr>` | `ByteCode` 只有起始偏移，没有长度/结束位置；CFG 边、异常范围、行号都需要区间 | `len = next_pc - pc`；最后一条 `code.len() - pc`；`wide = code.code[pc] == 0xc4` |
| 2 | 绝对跳转目标 | `fn branch_target(pc: usize, rel: i32) -> Option<usize>`；`fn successors(op: &Opcode, pc: usize, code_len: usize) -> SmallVec<[usize; 2]>` | `Opcode` 存相对偏移；CFG、栈模拟、结构化都要绝对 pc；switch 有多个目标 | `pc + rel`；校验 `0 <= target < code_len` 且 `bc.get_opcode_index(target).is_some()`；switch 遍历 default + cases |
| 3 | StackMap 帧 pc | `struct FrameAt<'a> { pc: usize, frame: &'a StackMapEntry }`；`fn frames(frames: &[StackMapEntry]) -> Vec<FrameAt>` | 类型恢复要在基本块入口查 frame；`offset_delta` 不是 pc | 首帧 `pc = delta`；后续 `pc = prev + delta + 1`；`Uninitialized` 已是绝对偏移 |
| 4 | 局部变量合并视图 | `struct LocalVar { index: u16, start: usize, end: usize, name, desc, sig: Option<&str> }`；`fn locals(code: &CodeData) -> Vec<LocalVar>` | LVT 与 LVTT 分开存，源码输出需要按 index/作用域合并；参数、`this`、临时变量都要用 | 以 `(index, start_pc, length)` 为键 join LVT/LVTT；LVT 缺失时回退到 descriptor/arg slot 命名 |
| 5 | 异常处理器视图 | `struct Handler { start: usize, end: usize, handler: usize, catch: Option<&str> }`；`fn handlers(code: &CodeData) -> Vec<Handler>` | 异常边要进入 CFG；`end_pc == code.len()` 是合法的 | 直接映射 `ExceptionTableEntry`；不要假设 `end < code.len()` |
| 6 | 常量字符串 | `enum JavaString { Utf16(String), RawCesu8(&[u8]) }`；`fn string(lit: &LiteralConstant) -> JavaString` | `StringBytes` 是未配对代理对，直接 `str::from_utf8` 会错；源码输出要保留/转义 | `String` 直接用；`StringBytes` 按 CESU-8 解码或逐字节 `\uXXXX` 转义；禁止 `unwrap` |

### P1 — 源码质量/完整性需要

| # | API / 视图 | 建议签名 | 为什么需要 | 怎么实现 |
| --- | --- | --- | --- | --- |
| 7 | 行号查询 | `fn line_for_pc(code: &CodeData, pc: usize) -> Option<u16>` | 调试信息/源码定位；LNT 是稀疏表 | 收集 `LineNumberTable`，按 `start_pc` 排序，取 `<= pc` 的最后一条 |
| 8 | Bootstrap 解析 | `fn bootstrap_for<'a>(indy: &InvokeDynamic<'a>, class: &'a ClassFile<'a>) -> Option<&'a BootstrapMethodEntry<'a>>` | lambda/方法引用的实现方法在 class 级 `BootstrapMethods` 里；`attr_index` 只是数组下标 | 在 class attributes 里找 `BootstrapMethods`；用 `attr_index` 索引；越界返回 None/Err |
| 9 | 泛型 Signature AST | `fn parse_signature(raw: &str) -> Result<Signature, SignatureError>`；覆盖 class/field/method/LVTT | `cafebabe` 只给原始字符串；Java 8 源码要还原 `List<? extends T>` | 按 JVMS 4.7.9.1 写独立 parser；不要让 cafebabe 承担 |
| 10 | 类型注解目标 | `fn type_annotation_targets(attr: &TypeAnnotation) -> Vec<Target>` | 源码注解/类型注解需要把 `Offset`/`LocalVar` 映射到指令区间 | `Offset { offset }` 直接是 code offset；`LocalVar` 的 `start_pc/length` 同 LVT；`Catch` 索引异常表 |
| 11 | 成员/内部类视图 | `struct ClassMeta { this, super_, interfaces, inner, enclosing, source_file }` | 源码头部、内部类名、`Outer.Inner` 还原 | 直接读 `ClassFile` 字段与 `InnerClasses`/`EnclosingMethod`/`SourceFile` |

### P2 — 可选/后续 fork 再做

| # | API | 说明 |
| --- | --- | --- |
| 12 | `ConstantPool` 按索引访问 | issue #53 明确不暴露；v0.1 源码输出不需要；字节码重写/逐字节执行才需要 |
| 13 | `ByteCode` 级 `instruction_len`/`wide` 标记 | adapter 已能从 offset/raw byte 推导；若做反汇编器再上游化 |
| 14 | `ParseOptions` 的 `validate_jumps(bool)` / `lenient(bool)` | 只有需要接受非法 class 时才要；当前无合法语料触发 |
| 15 | `Signature` 内建解析 | 建议放 adapter，不要改 parser |
| 16 | writer / round-trip | issue #33 open；v0.1 不需要 |

### 7.1 最小 adapter 伪代码

```rust
// 1) 指令区间
let pc = bc.opcodes[i].0;
let end = bc.opcodes.get(i + 1).map(|(p, _)| *p).unwrap_or(code.code.len());
let len = end - pc;
let wide = code.code[pc] == 0xc4;

// 2) 跳转目标
fn target(pc: usize, rel: i32, code_len: usize) -> Option<usize> {
    let t = pc as i64 + rel as i64;
    (0..code_len as i64).contains(&t).then_some(t as usize)
}
// 再用 bc.get_opcode_index(t) 确认是 opcode 起点

// 3) StackMap pc
let mut pc: i64 = -1;
for f in frames {
    let d = f.offset_delta() as i64;
    pc = if pc < 0 { d } else { pc + d + 1 };
    assert!(bc.get_opcode_index(pc as usize).is_some());
}

// 4) 局部变量 join
// key = (index, start_pc, length)；LVT 给 name+descriptor，LVTT 给 signature

// 5) 字符串
match lit {
    LiteralConstant::String(s) => JavaString::Utf16(s.to_string()),
    LiteralConstant::StringBytes(b) => JavaString::RawCesu8(b),
    _ => unreachable!(),
}
```

---

## 8. 风险与未验证

1. **语料边界**：只覆盖 Java 8 javac（8 与 25 `--release 8`）、JDK 8 `rt.jar` 和 4 个库；没有 Kotlin/Scala/其他编译器、混淆器、`SourceDebugExtension`、Java 9+ 新结构。`cafebabe` 声称支持到 Java 21，但本票只对 Java 8 负责。
2. **0.9.0 panic**：未配对代理对的 `NameAndType` 路径可 panic（#61）；上游修复未发版。必须 vendor/捕获，不能假设“返回 Err”。
3. **超大 switch 分配**：`tableswitch`/`lookupswitch` 的 `Vec::with_capacity` 没有先受 `code.len()` 限制；恶意 class 可能触发大分配。vendor 时加 guard。
4. **LVT 缺失**：`rt.jar` 只有 37,158/154,726（约 24%）方法有 `LocalVariableTable`；大量真实类没有局部变量名。命名策略必须有 descriptor/参数 slot 回退。
5. **Signature 未解析**：`cafebabe` 只给原始字符串；Java 8 泛型源码还原需要自写 JVMS 4.7.9.1 parser。
6. **`ParseOptions` 无宽松模式**：若未来遇到合法但被严格校验拒绝的 class，只能 vendor 改；当前语料未触发。
7. **维护风险**：cafebabe 标 `passively-maintained`，0.9.0 后只有 main 上的小修复；若长期依赖，vendor 是必要的。
8. **备选版本**：`ristretto_classfile` 0.36.0 要求 rustc 1.100.1，本机 1.100.0；若选它需升级工具链。`classfile-parser` crate 0.3.8 落后仓库 HEAD（2026-04 有 module/dynamic 提交未发版）。
9. **可复现性**：本笔记的数字来自当前 `rt.jar`（Temurin 8.0.504+1）与固定库版本；换 JDK/库版本会有小幅差异。harness 未提交，只有方法与命令。

---

## 9. 复现清单

```text
rustc/cargo        1.100.0
cafebabe           0.9.0 (crates.io, 0BSD)
ristretto_classfile 0.35.0 (0.36.0 需 rustc 1.100.1)
classfile-parser   0.3.8
JDK 8              temurin-8.0.504+1 (javac 1.8.0_504, major 52)
JDK 25             temurin-25.0.5+8.0.LTS (javac 25.0.5, --release 8 -> major 52)
```

关键命令：

```bash
mise exec java@temurin-8.0.504+1 -- javac -g -encoding UTF-8 -d corpus/javac8 src/*.java
mise exec java@temurin-25.0.5+8.0.LTS -- javac --release 8 -g -encoding UTF-8 -d corpus/javac25 src/*.java
mise exec java@temurin-8.0.504+1 -- javac -g:none -encoding UTF-8 -d corpus/javac8-nodebug src/*.java
mise exec java@temurin-8.0.504+1 -- javac -source 7 -target 7 -g -encoding UTF-8 -d corpus/javac7 <subset>.java
```

harness 的判定条件（全部为 0 才算通过）：

- `parse_class` 失败数 = 0；
- `opcodes` 起始偏移与独立扫描不一致数 = 0；
- 分支目标不在 opcode 起点数 = 0；
- `wide` 操作数不一致数 = 0；
- LNT/LVT/LVTT/异常表/StackMap 边界非法数 = 0。

---

## 10. 来源

### cafebabe

- crates.io：<https://crates.io/crates/cafebabe/0.9.0>；API：<https://crates.io/api/v1/crates/cafebabe>
- README（Java 21、passively-maintained、4.8 校验说明）：<https://github.com/staktrace/cafebabe/blob/main/README.md>
- 源码：
  - <https://docs.rs/cafebabe/0.9.0/src/cafebabe/lib.rs.html>
  - <https://docs.rs/cafebabe/0.9.0/src/cafebabe/bytecode.rs.html>
  - <https://docs.rs/cafebabe/0.9.0/src/cafebabe/attributes.rs.html>
  - <https://docs.rs/cafebabe/0.9.0/src/cafebabe/constant_pool.rs.html>
- 类型：
  - <https://docs.rs/cafebabe/0.9.0/cafebabe/bytecode/struct.ByteCode.html>
  - <https://docs.rs/cafebabe/0.9.0/cafebabe/bytecode/enum.Opcode.html>
  - <https://docs.rs/cafebabe/0.9.0/cafebabe/attributes/enum.AttributeData.html>
  - <https://docs.rs/cafebabe/0.9.0/cafebabe/attributes/struct.CodeData.html>
  - <https://docs.rs/cafebabe/0.9.0/cafebabe/attributes/enum.StackMapEntry.html>
  - <https://docs.rs/cafebabe/0.9.0/cafebabe/attributes/struct.ExceptionTableEntry.html>
  - <https://docs.rs/cafebabe/0.9.0/cafebabe/attributes/struct.LocalVariableEntry.html>
  - <https://docs.rs/cafebabe/0.9.0/cafebabe/attributes/struct.LineNumberEntry.html>
  - <https://docs.rs/cafebabe/0.9.0/cafebabe/struct.ParseOptions.html>
- issue #53（常量池索引不暴露）：<https://github.com/staktrace/cafebabe/issues/53>
- issue #61（panic，0.9.0 可复现）：<https://github.com/staktrace/cafebabe/issues/61>
- 修复 commit af72a820：<https://github.com/staktrace/cafebabe/commit/af72a820d5961cc6b1733c10a7f64b2ec28dc5bd>
- issue #33（writer 未实现）：<https://github.com/staktrace/cafebabe/issues/33>

### ristretto_classfile

- crates.io：<https://crates.io/crates/ristretto_classfile/0.35.0>
- 源码/类型：
  - <https://docs.rs/ristretto_classfile/0.35.0/src/ristretto_classfile/attributes/instruction.rs.html>
  - <https://docs.rs/ristretto_classfile/0.35.0/src/ristretto_classfile/attributes/attribute.rs.html>
  - <https://docs.rs/ristretto_classfile/0.35.0/src/ristretto_classfile/class_file.rs.html>

### classfile-parser

- crates.io：<https://crates.io/crates/classfile-parser/0.3.8>
- 类型：
  - <https://docs.rs/classfile-parser/0.3.8/classfile_parser/types/struct.ClassFile.html>
  - <https://docs.rs/classfile-parser/0.3.8/classfile_parser/code_attribute/index.html>
  - <https://docs.rs/classfile-parser/0.3.8/classfile_parser/attribute_info/index.html>

### 规范 / JDK

- JVMS 8 第 4 章：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html>
  - 4.4.1 ClassInfo：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.4.1>
  - 4.7.3 Code / exception_table：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.3>
  - 4.7.4 StackMapTable：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.4>
  - 4.7.9 Signature：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.9>
  - 4.7.12 LineNumberTable：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.12>
  - 4.7.13 LocalVariableTable：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.13>
  - 4.7.14 LocalVariableTypeTable：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.7.14>
  - 4.9.1 Static constraints：<https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-4.html#jvms-4.9.1>
- JVMS 8 第 6 章（tableswitch/lookupswitch/wide）：
  - <https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-6.html#jvms-6.5.tableswitch>
  - <https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-6.html#jvms-6.5.lookupswitch>
  - <https://docs.oracle.com/javase/specs/jvms/se8/html/jvms-6.html#jvms-6.5.wide>
- JEP 247（`--release`，JDK 9 引入）：<https://openjdk.org/jeps/247>
- Temurin 8.0.504+1：<https://adoptium.net/temurin/releases/?version=8>
