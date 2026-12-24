# 项目规则

## 注释规范

参考 Google Material（Flutter `package:flutter/material`）与 dux-shell 的写法：

- 只写代码无法表达的内容：非显而易见的「为什么」、陷阱、变通方案、不变量。
- 不复述代码或名称，不写实现步骤，不写设计叙事。
- 一句话说清，必要时至多两行；段落式注释一律拆分或删除。
- 陈述句、客观精确：不用「我们 / 你」，不用「就是为了 / 因此可以」这类解释口吻。
- 禁止口语、比喻、感叹与「照…」；引用他处统一写「参考…」。
- 类型级文档说明角色、契约、典型用例与相关类型；函数与常量级只说明语义与约束。
- 中文用全角标点，术语与代码符号保持原样。

## 代码校验

改动完成后必须跑：

```bash
cargo clippy --workspace --all-targets
cargo test --workspace
```

只改单个组件时可以只跑该包，例如：

```bash
cargo clippy -p yl-settings --all-targets
cargo test -p yl-settings
```

## 改动组件后必须重新构建并安装

界面上的变化只有在把新二进制装到 `~/.local/bin` 之后才会生效，否则运行的是旧版本。

```bash
cargo build --release -p <组件名> \
  && install -m 755 target/release/<组件名> ~/.local/bin/<组件名>
```

例如改 `yl-settings`：

```bash
cargo build --release -p yl-settings \
  && install -m 755 target/release/yl-settings ~/.local/bin/yl-settings
```

全量重装用：

```bash
./scripts/install.sh --no-deps
```