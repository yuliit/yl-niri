# yl-niri

一套以 [niri](https://github.com/YaLTeR/niri) 为合成器、**全自研 Rust** 的 Wayland 桌面套件。
除合成器与系统基础设施外，状态栏、通知、面板、终端、锁屏、壁纸守护等桌面组件全部由本仓库提供，
不依赖 GTK / Qt，也不引入任何第三方 Rust crate 之外的外部运行时。

- **单一配置真相源**：只改 `~/.config/yl-niri/config.toml`，其余配置全部由 `yl render` 派生
- **动态取色**：从壁纸采样，按 Material 3 展开 6 条 13 级色阶，并做 WCAG 对比度守护
- **进程收敛**：常驻进程只有 `yld` / `yl-bar` / `yl-notify` 三个，其余按需拉起、用完即退
- **可测的纯逻辑层**：`yl-core` 不碰 IO / GUI / Wayland，全部逻辑可在任意平台跑单测

> 状态：**开发中**。当前可在 Arch Linux + niri 上完成安装并进入桌面，
> 部分组件（工作区指示器、托盘、面板动画、终端超链接与 IME）仍在补齐。
> 完整规划与设计取舍见 [PLAN.md](PLAN.md)。

## 组件

| 二进制 | 作用 | 状态 |
| --- | --- | --- |
| `yl` | 统一命令入口：初始化、渲染、自检、音量/亮度/截图/媒体键等一次性动作 | 可用 |
| `yld` | 常驻守护：壁纸（`wl_shm` + BACKGROUND 层）、剪贴板历史、空闲调度、夜间色温 | 可用 |
| `yl-bar` | 状态栏（layer-shell，岛屿式胶囊）：时钟、电量 | 开发中（工作区指示器、托盘待补） |
| `yl-notify` | 通知守护，自研 D-Bus 线格式实现 `org.freedesktop.Notifications` | 可用 |
| `yl-panel` | 浮层面板，四个视图：`launcher` / `calendar` / `quick` / `clipboard` | 开发中（动画与图层缓存待补） |
| `yl-term` | 终端（`wl_shm` 软件渲染 + VT 解析 + 选区 + 剪贴板） | 开发中（超链接、IME 待补） |
| `yl-lock` | 锁屏（`ext-session-lock-v1` + PAM 认证） | 可用 |

内部库：`yl-core`（纯逻辑）、`yl-ipc`（Unix Socket 协议）、`yl-ui`（软件渲染与控件）、
`yl-wayland`（协议绑定与事件循环）、`yl-dbus`（D-Bus 编解码）。

## 环境要求

- Arch Linux（安装脚本面向 Arch，其他发行版需手动装依赖）
- niri、Wayland 会话
- Rust stable（1.75+）
- 系统组件：`pipewire` / `wireplumber`、`wl-clipboard`、`playerctl`、`polkit-gnome`、
  `gnome-keyring`、`xdg-desktop-portal-gtk`、字体（`inter-font`、`ttf-jetbrains-mono-nerd`、`noto-fonts-cjk`）

## 安装

```bash
git clone https://github.com/yuliit/yl-niri.git
cd yl-niri
./scripts/install.sh
```

脚本会依次做这些事，并且**可重复执行**：

1. 用 `pacman -T` 检查并补装缺失的系统依赖
2. `cargo build --release --workspace`（缺 cargo 时自动装 `rustup` 并切 stable）
3. 把 7 个二进制装到 `~/.local/bin`
4. 调用 `yl init` 生成默认 `config.toml`（**已存在则保留你的改动**，只重渲染派生文件）
5. 在 `~/.config/niri/config.kdl` 追加 `include` 绝对路径（已存在则先备份原文件）
6. 调用 `yl doctor` 自检，并提示背光权限等常见问题

可选参数：

```bash
./scripts/install.sh --no-deps    # 依赖已齐，跳过 pacman
./scripts/install.sh --no-build   # 复用已有构建产物
```

手动构建等价于：

```bash
cargo build --release --workspace
install -m755 target/release/{yl,yld,yl-bar,yl-notify,yl-panel,yl-term,yl-lock} ~/.local/bin/
yl init
```

### 登录后自动启动

`yld` / `yl-bar` / `yl-notify` **不通过 systemd 拉起**，而是由 `yl render` 生成的
`spawn-at-startup` 交给 niri 管理。这样避免了图形会话与 systemd user target 之间的启动时序竞态，
也省掉一套额外的 unit 文件。切到外部后端（Waybar / Fnott）时，对应的启动条目会自动消失。

## 快速开始

```bash
yl init                  # 生成 ~/.config/yl-niri/config.toml 与派生配置
yl doctor                # 逐项自检：niri、配置、壁纸、色板对比度、守护、显示器、电源
yl theme                 # 打印当前 16 个语义角色色值
yl theme --palette       # 打印 Material 3 的 6 条 13 级色阶
yl wall set ~/Pictures/a.png
yl reload                # 重新渲染派生配置，并通知 yld 热重载
```

改完配置后的标准动作是 `yl reload`：它先强制渲染派生文件，再尝试通知 `yld`；
守护没在跑时只提示不报错，保证配置一定落地。

## 常用命令

| 命令 | 说明 |
| --- | --- |
| `yl init [--force]` | 生成默认配置；`--force` 覆盖已有配置 |
| `yl render [--dry-run] [--reload]` | 重渲染派生文件 |
| `yl doctor` | 环境与配置自检 |
| `yl wall set/next/list/auto/interval/order` | 壁纸管理与轮播 |
| `yl wall generate [--style] [--size] [--seed] [--out] [--set]` | 程序化生成简约壁纸（纯算术，无外部依赖） |
| `yl night on/off/temp <K>` | 夜间色温 |
| `yl cursor list/set/size` | 光标主题与大小 |
| `yl display list/set/scale/hdr` | 显示器模式、缩放、HDR |
| `yl audio up/down/mute/mic-mute/mic-status` | 音量与麦克风 |
| `yl media play-pause/next/prev/status` | 媒体控制 |
| `yl brightness up/down/set` | 屏幕亮度（直读 sysfs） |
| `yl shot screen/window/region` | 截图 |
| `yl term [参数]` | 打开终端 |
| `yl panel launcher/calendar/quick/clipboard` | 唤起面板视图 |
| `yl lock` | 锁定屏幕 |
| `yl ipc status/reload/quit/power/outputs` | 与 `yld` 通信 |
| `yl reload` | 渲染 + 热重载 |

## 快捷键

由 `yl render` 生成到 `niri.kdl`，全部以 `sh -lc` 包一层再 `exec`，
确保从显示管理器直接启动 niri 时也能找到 `~/.local/bin` 里的二进制。

| 快捷键 | 动作 |
| --- | --- |
| `Mod+Return` | 终端 |
| `Mod+D` / `Mod+Shift+D` | 启动器 / 剪贴板历史 |
| `Mod+Alt+D` / `Mod+Alt+C` | 快捷设置 / 日历 |
| `Mod+Q` | 关闭窗口 |
| `Mod+Space` | 窗口浮动切换 |
| `Mod+Comma` / `Mod+Period` | 窗口并入 / 移出列 |
| `Mod+H/J/K/L` | 焦点移动 |
| `Mod+Shift+H/J/K/L` | 窗口移动 |
| `Mod+Tab` / `Mod+Shift+Tab` | 切换工作区 |
| `Mod+1..9` / `Mod+Shift+1..9` | 跳到 / 移入工作区 |
| `Mod+Alt+L` | 锁屏 |
| `Mod+Shift+S` / `Print` | 区域截图 / 全屏截图 |
| `Mod+Shift+E` | 退出 niri |
| `Mod+Alt+Delete` | 运行 `yl doctor` |
| `XF86Audio*` / `XF86MonBrightness*` | 音量、播放、亮度 |

## 配置文件

`~/.config/yl-niri/config.toml` 是唯一真相源，分段为：
`[theme]` `[wallpaper]` `[display]` `[cursor]` `[bar]` `[layout]` `[input]`
`[term]` `[notify]` `[files]` `[settings]` `[motion]` `[idle]` `[night]` `[power]`。

```toml
[theme]
mode = "auto"            # auto / dark / light
chroma_boost = 1.0       # 强调色饱和度 0.60–1.40
surface_tint = 0.22      # 表面偏色程度 0.04–0.45
seeds = []               # 留空则从壁纸自动取三个种子色

[wallpaper]
backend = "yl"           # "yl" 自研守护，"swww" 退回外部后端
path = "~/Pictures/Wallpapers/default.png"
generate = "aurora"      # 文件缺失时自动生成：aurora/dusk/grid/blocks/dune/mono，"none" 关闭
auto_rotate = false
rotate_minutes = 10
rotate_order = "name"    # name / random
transition = "fade"      # none / fade / wipe
```

派生文件写在 `~/.config/yl-niri/generated/`，首行带 `# DO NOT EDIT` 头，原子覆盖：

| 文件 | 消费者 |
| --- | --- |
| `niri.kdl` | niri（由主配置的 `include` 引入） |
| `yl-bar.toml` | `yl-bar` |
| `yl-term.toml` | `yl-term` |
| `yl-notify.toml` | `yl-notify` |
| `waybar.jsonc` / `waybar.css` | 仅在 `bar.backend = "waybar"` 时生成 |

## 仓库结构

```
yl-niri/
├── Cargo.toml            # workspace 根，7 个二进制 + 5 个库
├── rust-toolchain.toml
├── rustfmt.toml          # max_width = 80
├── PLAN.md               # 设计与规划（开发中的决策都记在这里）
├── scripts/
│   ├── install.sh        # 一键安装（幂等）
│   └── uninstall.sh      # 卸载，--purge 连配置一起删
├── yl-core/              # 纯逻辑：色板、对比度、配置、渲染、PNG 解码…
├── yl-ipc/               # Unix Socket 协议（$XDG_RUNTIME_DIR/yld.sock）
├── yl-ui/                # 软件渲染、控件、文本、图标
├── yl-wayland/           # Wayland 协议绑定与事件循环
├── yl-dbus/              # D-Bus 编解码（通知守护用）
├── yl-daemon/            # → yld
├── yl-bar/               # → yl-bar
├── yl-notify/            # → yl-notify
├── yl-panel/             # → yl-panel
├── yl-term/              # → yl-term
├── yl-lock/              # → yl-lock
└── yl-cli/               # → yl
```

运行时目录：

| 路径 | 内容 |
| --- | --- |
| `~/.config/yl-niri/config.toml` | 唯一真相源 |
| `~/.config/yl-niri/generated/` | 派生配置 |
| `~/.config/yl-niri/clip/` | 剪贴板历史 |
| `$XDG_RUNTIME_DIR/yld.sock` | `yl` 与 `yld` 的 IPC Socket |

## 开发

```bash
cargo test -p yl-core            # 纯逻辑层单测，Windows/macOS 也能跑
cargo build --release --workspace # 完整构建需 Linux（wayland-sys）
cargo fmt --all
```

分层约定：`yl-core` 不允许出现 IO / GUI / Wayland 调用；平台相关能力放在
`yl-wayland` / `yl-dbus` / `yl-daemon` 等 crate，用 `cfg(unix)` 分出桩实现，
这样纯逻辑永远可测。

## 卸载

```bash
./scripts/uninstall.sh           # 删二进制 + 摘掉 niri 配置里的 include
./scripts/uninstall.sh --purge   # 同时删除 ~/.config/yl-niri
```

## 许可

MIT，见 [LICENSE](LICENSE)。