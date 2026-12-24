# yl-niri-shell

niri 的桌面外壳（desktop shell）：一套以 [niri](https://github.com/YaLTeR/niri) 为合成器、**全自研 Rust** 的 Wayland 桌面套件。
它不实现合成器，也不是终端 shell——合成器交给 niri，终端是本仓库的 `yl-term`。
除合成器与系统基础设施外，状态栏、通知、面板、终端、锁屏、壁纸守护等桌面组件全部由本仓库提供，
不依赖 GTK / Qt，也不引入任何第三方 Rust crate 之外的外部运行时。

视觉与交互基准只有一条：**Google Material Design 3**（含 M3 Expressive）。色板、色阶、
动效令牌、控件形态、层级与状态全部照 M3 规范，不参照任何其他平台的桌面语言。

- **单一配置真相源**：只改 `~/.config/yl-niri-shell/config.toml`，其余配置全部由 `yl render` 派生
- **动态取色**：从壁纸采样，按 Material 3 展开 6 条 13 级色阶，并做 WCAG 对比度守护
- **进程收敛**：常驻进程只有 `yld` / `yl-bar` / `yl-notify`（`yl-dock` 默认随会话启动，可配成隐藏），其余按需拉起、用完即退
- **可测的纯逻辑层**：`yl-core` 不碰 IO / GUI / Wayland，不依赖图形环境即可跑单测

> 状态：**开发中**。当前可在 Arch Linux + niri 上完成安装并进入桌面。
> 已知缺口：面板动画与图层缓存、终端超链接与 IME、音乐非 WAV 格式与 MPRIS、
> 文件管理器三视图与缩略图、文本编辑器多光标与分栏、`yl-ui` 的 `wgpu` 渲染档（M12.5）。
> 完整规划与设计取舍见 [PLAN.md](PLAN.md)。

## 组件

| 二进制 | 作用 | 状态 |
| --- | --- | --- |
| `yl` | 统一命令入口：初始化、渲染、自检、音量/亮度/截图/媒体键等一次性动作 | 可用 |
| `yld` | 常驻守护：壁纸（`wl_shm` + BACKGROUND 层）、剪贴板历史、空闲调度、夜间色温 | 可用 |
| `yl-bar` | 状态栏（layer-shell，三岛胶囊）：标题 / 工作区胶囊、时钟、电量与托盘 | 可用 |
| `yl-dock` | 底部应用启动栏（layer-shell）：套件固定槽位 + 运行中应用，可常驻或自动隐藏 | 可用 |
| `yl-notify` | 通知守护，自研 D-Bus 线格式实现 `org.freedesktop.Notifications` | 可用 |
| `yl-panel` | 浮层面板，七个视图：`launcher` / `start` / `calendar` / `quick` / `clipboard` / `audio` / `network` | 开发中（动画与图层缓存待补） |
| `yl-term` | 终端（`wl_shm` 软件渲染 + VT 解析 + 选区 + 剪贴板） | 开发中（超链接、IME 待补） |
| `yl-lock` | 锁屏（`ext-session-lock-v1` + PAM 认证） | 可用 |
| `yl-files` | 文件管理器（普通窗口）：目录浏览、面包屑导航、复制 / 移动 / 重命名 / 删除 | 开发中（三视图、缩略图、Quick Look 待补） |
| `yl-settings` | 系统设置：`config.toml` 的图形前端，改完即渲染并热重载 | 可用 |
| `yl-monitor` | 任务管理器：`/proc` 采样，进程列表与资源占用 | 可用 |
| `yl-note` | 文本编辑器：行数组缓冲、语法着色、撤销、查找 | 开发中（多光标、分栏待补） |
| `yl-pic` | 图片查看器：缩放 / 平移 / 适应窗口、裁剪与非破坏性调整 | 可用 |
| `yl-music` | 音乐播放器：曲库、队列、频谱、封面取色（`pw-cat` 出声） | 开发中（非 WAV 格式、MPRIS 待补） |
| `yl-video` | 视频播放器：`ffmpeg` 子进程解码、逐帧上屏、字幕、音轨 | 可用 |
| `yl-record` | 录屏：自研 `zwlr_screencopy_v1` 抓帧，`ffmpeg` 编码，`wf-recorder` 作兼容后备 | 可用 |

内部库：`yl-core`（纯逻辑）、`yl-ipc`（Unix Socket 协议）、`yl-ui`（软件渲染与控件）、
`yl-wayland`（协议绑定与事件循环）、`yl-app`（普通窗口组件的公共外壳）、
`yl-dbus`（D-Bus 编解码）。

## 环境要求

- Arch Linux（安装脚本面向 Arch，其他发行版需手动装依赖）
- niri、Wayland 会话
- Rust stable（1.75+）
- 系统组件：`pipewire` / `wireplumber`、`wl-clipboard`、`playerctl`、`polkit-gnome`、
  `gnome-keyring`、`xdg-desktop-portal-gtk`、字体（`inter-font`、`ttf-jetbrains-mono-nerd`、`noto-fonts-cjk`）

## 安装

```bash
git clone https://github.com/yuliyl/yl-niri-shell.git
cd yl-niri-shell
./scripts/install.sh
```

脚本会依次做这些事，并且**可重复执行**：

1. 用 `pacman -T` 检查并补装缺失的系统依赖
2. `cargo build --release --workspace`（缺 cargo 时自动装 `rustup` 并切 stable）
3. 把 16 个二进制装到 `~/.local/bin`
4. 调用 `yl init` 生成默认 `config.toml`（**已存在则保留你的改动**，只重渲染派生文件）
5. 在 `~/.config/niri/config.kdl` 追加 `include` 绝对路径（已存在则先备份原文件）
6. 调用 `yl doctor` 自检，并提示背光权限等常见问题

从旧名 `yl-niri` 升级：`yl` 首次运行会把 `~/.config/yl-niri` 与 `~/.local/state/yl-niri`
原地改名成 `yl-niri-shell`，`install.sh` 同时把 `~/.config/niri/config.kdl` 里指向旧目录的
`include` 换成新路径，不需要手工搬文件。

可选参数：

```bash
./scripts/install.sh --no-deps    # 依赖已齐，跳过 pacman
./scripts/install.sh --no-build   # 复用已有构建产物
```

手动构建等价于：

```bash
cargo build --release --workspace
install -m755 target/release/{yl,yld,yl-bar,yl-dock,yl-notify,yl-panel,yl-term,yl-lock,\
yl-files,yl-settings,yl-monitor,yl-note,yl-pic,yl-music,yl-video,yl-record} ~/.local/bin/
yl init
```

### 登录后自动启动

`yld` / `yl-bar` / `yl-dock` / `yl-notify` **不通过 systemd 拉起**，而是由 `yl render` 生成的
`spawn-at-startup` 交给 niri 管理。这样避免了图形会话与 systemd user target 之间的启动时序竞态，
也省掉一套额外的 unit 文件。切到外部后端（Waybar / Fnott）时，对应的启动条目会自动消失。

## 快速开始

```bash
yl init                  # 生成 ~/.config/yl-niri-shell/config.toml 与派生配置
yl doctor                # 逐项自检：niri、配置、壁纸、色板对比度、守护、显示器、电源
yl theme                 # 打印当前 16 个语义角色色值
yl theme --palette       # 打印 Material 3 的 6 条 13 级色阶
yl theme --set nord      # 一键切换配色预设（nord / catppuccin / gruvbox / m3 / auto）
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
| `yl shot screen/window/region` | 截图（只转发 niri 内置动作，不自研抓帧与选区） |
| `yl term [参数]` | 打开终端 |
| `yl panel launcher/start/calendar/quick/clipboard/audio/network` | 唤起面板视图（可加 `--right/--left/--top/--screen` 贴边定位） |
| `yl lock` | 锁定屏幕 |
| `yl files [路径]` / `yl settings` / `yl monitor` | 打开文件管理器 / 系统设置 / 任务管理器 |
| `yl note [文件]` / `yl pic [图片]` / `yl music [曲目]` / `yl video [视频]` | 打开对应组件 |
| `yl record show/toggle/start/stop/pause/resume` | 录屏控制（缺省只打开录制条） |
| `yl ipc status/reload/quit/power/outputs` | 与 `yld` 通信 |
| `yl reload` | 渲染 + 热重载 |

## 快捷键

由 `yl render` 生成到 `niri.kdl`，全部以 `sh -lc` 包一层再 `exec`，
确保从显示管理器直接启动 niri 时也能找到 `~/.local/bin` 里的二进制。

yl 自己的动作默认挂在 `Mod+Alt` 下：niri 原厂配置只占用了 `Super+Alt+L` 和
`Super+Alt+S`，这样片段追加进原厂配置不会产生重复键位（重复键位会被 niri 当成
硬错误，整份配置加载失败）。所有键位都写在 `config.toml` 的 `[keys]` 里，
改成别的组合或留空（不绑定）都行：

| 快捷键 | 动作 |
| --- | --- |
| `Mod+Alt+Return` | 终端 |
| `Mod+Alt+D` / `Mod+Alt+V` | 启动器 / 剪贴板历史 |
| `Mod+Alt+Q` / `Mod+Alt+C` | 快捷设置 / 日历 |
| `Mod+Alt+E` / `Mod+Alt+P` | 文件管理 / 系统设置 |
| `Mod+Alt+T` | 任务管理器 |
| `Mod+Alt+N` / `Mod+Alt+I` | 便签 / 图片 |
| `Mod+Alt+M` / `Mod+Alt+F` | 音乐 / 视频 |
| `Mod+Alt+R` | 录屏开关 |
| `Mod+Alt+Shift+L` | 锁屏 |
| `Mod+Alt+Shift+S` / `Mod+Alt+Print` | 区域截图 / 全屏截图 |
| `Mod+Alt+Delete` | 运行 `yl doctor` |

窗口、工作区与媒体键（`Mod+Q`、`Mod+H/J/K/L`、`Mod+1..9`、`XF86Audio*` 等）与
原厂配置完全重合，只在 `[keys].mode = "full"`（yl 接管整份 niri 配置）时写。
默认的 `auto` 会按主配置里有没有 `binds` 段自动在 `full` / `addon` 之间选，
所以同一份片段既能追加进原厂配置，也能在接管后提供完整桌面键位。

## 配置文件

`~/.config/yl-niri-shell/config.toml` 是唯一真相源，分段为：
`[theme]` `[wallpaper]` `[display]` `[cursor]` `[bar]` `[layout]` `[input]`
`[keys]` `[term]` `[notify]` `[files]` `[settings]` `[motion]` `[idle]` `[night]`
`[power]`。

```toml
[theme]
mode = "auto"            # auto / dark / light
chroma_boost = 1.0       # 强调色饱和度 0.60–1.40
surface_tint = 0.22      # 表面偏色程度 0.04–0.45
seeds = []               # 留空则从壁纸自动取三个种子色

[wallpaper]
backend = "yl"           # "yl" 自研守护，"swww" 退回外部后端
path = "~/Pictures/Wallpapers/default.png"
generate = "aurora"      # 文件缺失时自动生成：aurora/dusk/dune/mist/beach/rivernight，"none" 关闭
auto_rotate = false
rotate_minutes = 10
rotate_order = "name"    # name / random
transition = "fade"      # none / fade / wipe
```

派生文件写在 `~/.config/yl-niri-shell/generated/`，首行带 `# DO NOT EDIT` 头，原子覆盖：

| 文件 | 消费者 |
| --- | --- |
| `niri.kdl` | niri（由主配置的 `include` 引入） |
| `yl-bar.toml` | `yl-bar` / `yl-dock` |
| `yl-term.toml` | `yl-term` |
| `yl-notify.toml` | `yl-notify` |
| `waybar.jsonc` / `waybar.css` | 仅在 `bar.backend = "waybar"` 时生成 |

## 仓库结构

```
yl-niri-shell/
├── Cargo.toml            # workspace 根，22 个 crate
├── rust-toolchain.toml
├── rustfmt.toml          # max_width = 80
├── PLAN.md               # 设计与规划（开发中的决策都记在这里）
├── scripts/
│   ├── install.sh        # 一键安装（幂等）
│   └── uninstall.sh      # 卸载，--purge 连配置一起删
│
├── crates/               # 基础库：只有 [lib]，不含可执行程序
│   ├── yl-core/          # 纯逻辑：色板、对比度、配置、渲染、PNG 解码…
│   ├── yl-ipc/           # Unix Socket 协议（$XDG_RUNTIME_DIR/yld.sock）
│   ├── yl-ui/            # M3 渲染工具包：画布、文本、令牌、控件
│   ├── yl-wayland/       # Wayland 协议绑定与事件循环
│   ├── yl-app/           # 普通窗口组件外壳：表面、帧节拍、增量上传
│   └── yl-dbus/          # D-Bus 编解码（通知守护用）
│
├── components/           # 桌面外壳组件：每个都是一个可执行程序
│   ├── yl-bar/           # 状态栏 + 任务栏 + 托盘
│   ├── yl-panel/         # 浮层面板：启动器 / 日历 / 快捷设置 / 剪贴板
│   ├── yl-dock/          # 底部应用启动栏
│   ├── yl-notify/        # 通知守护
│   ├── yl-lock/          # 锁屏
│   ├── yl-term/          # 终端
│   ├── yl-files/         # 文件管理器
│   ├── yl-settings/      # 系统设置
│   ├── yl-monitor/       # 任务管理器
│   ├── yl-note/          # 文本编辑器
│   ├── yl-pic/           # 图片查看器
│   ├── yl-music/         # 音乐播放器
│   ├── yl-video/         # 视频播放器
│   └── yl-record/        # 录屏
│
├── services/             # 常驻后台
│   └── yl-daemon/        # → yld
│
└── tools/                # 一次性命令行
    └── yl-cli/           # → yl
```

运行时目录：

| 路径 | 内容 |
| --- | --- |
| `~/.config/yl-niri-shell/config.toml` | 唯一真相源 |
| `~/.config/yl-niri-shell/generated/` | 派生配置 |
| `~/.config/yl-niri-shell/clip/` | 剪贴板历史 |
| `$XDG_RUNTIME_DIR/yld.sock` | `yl` 与 `yld` 的 IPC Socket |

## 开发

```bash
cargo test -p yl-core            # 纯逻辑层单测，不需要图形环境
cargo build --release --workspace # 完整构建需 Linux（wayland-sys）
cargo fmt --all
```

分层约定：`yl-core` 不允许出现 IO / GUI / Wayland 调用；需要系统能力时放在
`yl-wayland` / `yl-dbus` / `yl-daemon` 等 crate。运行时目标只有 Linux + Wayland，
不提供其他平台支持。

普通窗口组件（`yl-note` / `yl-pic` / `yl-settings` / `yl-files` / `yl-monitor` /
`yl-music` / `yl-video` / `yl-record`）不再各自维护主循环，而是实现
`yl-app::WindowState` 的回调（按键、指针、节拍、绘制），表面创建、指令分发、
逐行脏区上传与提交统一由 `yl-app` 负责。新增同类窗口组件照这个模式写即可，
layer-shell 组件、`yl-term` 与 `yl-lock`（会话锁未确认前不能提交帧，时序相反）因事件来源不同不套这层外壳。

## 卸载

```bash
./scripts/uninstall.sh           # 删二进制 + 摘掉 niri 配置里的 include
./scripts/uninstall.sh --purge   # 同时删除 ~/.config/yl-niri-shell
```

## 许可

GPL-3.0-or-later，全文见 [LICENSE](LICENSE)。版权归 屿黎（2026）所有。

分发二进制时必须一并提供对应源码：本仓库即源码，发布时用 tag 标记对应版本。