# 项目规则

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