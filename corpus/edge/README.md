# 边缘语料（T2，本地-only）

`docs/research/cafebabe-corpus.md` 记录的 91 个边缘 class 没有提交。这里用
`generate.py` 重建一个**可复现的代表性集合**，总数恰好 91，覆盖该笔记列出的
变体族与特性；它不是原 91 个文件的逐字节副本。

| 变体 | 数量 | 编译方式 |
| --- | ---: | --- |
| `javac8` | 26 | JDK 8 `javac -g` |
| `javac25` | 26 | JDK 25 `javac --release 8 -g` |
| `javac8-nodebug` | 26 | JDK 8 `javac -g:none` |
| `javac8-extra` | 5 | `-g -parameters`（`goto_w`、未配对代理对、注解默认值、bridge） |
| `javac7` | 8 | JDK 8 `javac -source 7 -target 7 -g`（major 51） |
| **合计** | **91** | |

覆盖：switch padding/fallthrough、`wide`、`goto_w`、lambda/方法引用/嵌套
lambda、`StackMapTable`、异常表/嵌套 finally、synchronized、泛型 Signature/
LVTT、成员/局部/匿名类、enum switch、注解/类型注解、未配对代理对、
`-parameters`、`-g:none`、JDK 25 `--release 8`、major 51。

## 构建

```text
mise install java@temurin-8.0.504+1
mise install java@temurin-25.0.5+8.0.LTS
python corpus/edge/generate.py
```

脚本通过 `mise exec` 显式调用两个 JDK；计数不是 26/26/26/5/8 或
`ExtraGotoW` 中没有 `goto_w` 时直接失败。生成结果在
`corpus/edge/classes/`（gitignore）。

生成器会打印 `tree_sha256`。如果换 JDK 版本或改源码导致 class 字节变化，
需要把新值同步到 `corpus/MANIFEST.toml` 的 `edge_javac.tree_sha256`；否则 T2
会按设计以校验失败退出，而不是 skip。

`corpus/edge/src/main`、`src/extra`、`src/generated` 与 `generate.py` 入库；
`classes/` 不入库。
