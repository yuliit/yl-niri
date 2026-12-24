# yl-niri-shell 桌面方案规划（全自研 Rust 版）

> 目标：在 Arch Linux 上，以 **niri** 为窗口管理器，构建一套 **全部自研、全 Rust、低内存、Material 3 风格、单配置源、可一键部署** 的桌面环境。
>
> 设计基准：**Google Material Design 3**（含 M3 Expressive）。色板、色阶、动效令牌、控件形态、层级与状态全部照 M3 规范；实现栈是 Rust 自研。

---

## 0. 设计原则

| 原则 | 落地手段 |
| --- | --- |
| 全自研 | 除 niri 与系统基础设施外，**所有桌面组件由本仓库的 Rust 二进制提供** |
| 单一真相源 | 用户只改 `~/.config/yl-niri-shell/config.toml`，其余配置由 `yl render` 生成 |
| 生成物只写不读 | `generated/` 带 `# DO NOT EDIT` 头，原子覆盖 |
| 分层可测 | `yl-core` 不碰 GUI / Wayland，绝大多数模块是纯计算，可完整单元测试 |
| 进程收敛 | 常驻进程仅 4 个（`yld` / `yl-bar` / `yl-dock` / `yl-notify`），其余按需拉起 |
| 热重载优先 | niri `load-config-file` + 自研组件走 IPC 重绘，不重启会话 |
| 失败可降级 | `yl doctor` 逐项探测，缺失即降级并给出安装提示 |

---

## 1. 组件选型：全部自研

### 1.1 自研矩阵

| 角色 | 外部方案（不再使用） | **yl-niri-shell 自研二进制** | 实现要点 | 难度 |
| --- | --- | --- | --- | --- |
| 合成器 | — | **niri**（保留，不自研） | 自研 Wayland 合成器需数万行，不可行也不必要 | D |
| 状态栏 + 任务栏 + 托盘 | ashell / Waybar | **yl-bar** | `yl-ui` 自研软件渲染 + `yl-wayland` layer-shell；工作区走 `ext-workspace-v1`，窗口标题与列表走 niri IPC（`wlr-foreign-toplevel` 未接），托盘由 `yl-dbus` 自建 `StatusNotifierWatcher` | B |
| 通知守护 | fnott / mako | **yl-notify** | `yl-dbus` 自研线格式实现 `org.freedesktop.Notifications` + layer-shell 窗口 | B |
| 启动器 / 日历 / 快捷设置 / 剪贴板 / 音量 / 网络 UI | yofi / fuzzel / GTK4 应用 | **yl-panel** | 单个二进制、七个视图（`launcher` / `start` / `calendar` / `quick` / `clipboard` / `audio` / `network`）：layer-shell 浮层 + 键盘抓取 + `.desktop` 解析 + 模糊匹配，关闭即销毁表面、按需懒建 | B |
| 壁纸守护 / 剪贴板历史 / 空闲管理 / 色温 | swww / clipcat / swayidle / wlsunset | **yld** | 同一常驻守护的四个内嵌服务：BACKGROUND 层 + `wl_shm` 壁纸、剪贴板历史（`wl-paste` / `wl-copy` 抓取 + 按条落盘）、`ext-idle-notify-v1` 空闲、`zwlr_gamma_control_v1` 16-bit LUT | A |
| 终端 | alacritty / foot | **yl-term** | 自研 VT 解析 + 自研屏幕/选区模型 + `libc::openpty` 起 PTY + `yl-ui` 软件光栅上屏 | C |
| 锁屏 | waylock / swaylock | **yl-lock** | `ext-session-lock-v1` + 直接 FFI 链接系统 `libpam`（`pam_authenticate` / `pam_acct_mgmt`），不引第三方 crate | C |
| 文件资源管理器 | Nautilus / Dolphin | **yl-files** | 目录模型 + 面包屑导航 + 键盘与鼠标操作 + 文件操作（复制 / 移动 / 重命名 / 删除）+ 软件渲染；目录监听、三视图、缩略图、Quick Look、拖放、标签页尚未实现 | C |
| 系统设置 | GNOME 设置 | **yl-settings** | M3 设置页范式：左侧分类导航 + 右侧卡片分组，卡片与开关用 `yl-ui` 的 M3 控件；**是 `config.toml` 的图形前端**，改动即时生效，不引入第二配置源 | B |
| 音乐播放器 | mpd + rmpc | **yl-music** | 自研 WAV 解码 + `pw-cat` 子进程输出 + 自研频谱 + 标签/歌词解析 + 封面取色；MPRIS 尚未实现 | C |
| 视频播放器 | mpv / celluloid | **yl-video** | `ffmpeg` / `ffprobe` 子进程解码为 RGBA 帧 + `pw-cat` 出声 + `xdg_toplevel` 窗口 + `wl_shm` 逐帧上屏 + 自研字幕 | C |
| 图片查看器 | GIMP / Krita | **yl-pic** | 浏览为主：缩放 / 平移 / 适应窗口；附裁剪与非破坏性调整，`yl-core::png` 解码与导出 | C |
| 录屏 | wf-recorder / gpu-screen-recorder | **yl-record** | 自研 `zwlr_screencopy_v1` 抓帧，原始帧管道送系统 `ffmpeg` 编码为 mp4/webm；`wf-recorder` 仅作兼容后备；自研录制条与暂停 | C |
| 文本编辑器 | VS Code / Kate | **yl-note** | 自研行/字符列缓冲（刻意不做 rope）+ 语法着色 + 撤销栈 + 查找；多光标 / 分栏 / 命令面板 / 文件树尚未实现 | C |
| 任务管理器 | GNOME 系统监视器 / btop | **yl-monitor** | `/proc` 采样（CPU / 内存 / 负载 / 进程列表）+ 普通 `xdg_toplevel` 窗口 + 软件渲染；采样只在窗口存活期间按需唤醒，关窗即停 | A |
| 一次性动作：亮度 / 取色 / 图标工厂 / 截图转发 | brightnessctl / — | **yl** | 子命令集合：直读 sysfs `/sys/class/backlight`、12 色相桶采样 + WCAG 校准、`image` 解码 + `rsvg-convert` 光栅化图标、截图只转发 niri 内置动作（见 §1.4） | A–B |

**难度图例**：A = 1–3 天；B = 1–2 周；C = 3–6 周；D = 不建议。

**合并原则**：表中一行对应一个自研二进制，同一二进制承担的多项能力合并为一行、在「实现要点」列里用分号列出。合并依据是生命周期与输入模型：浮层类功能（启动器 / 日历 / 快捷设置 / 剪贴板 UI）共享「居中浮出、独占键盘、关闭即销毁表面」，因此都归 `yl-panel`，由 `yl panel <view>` 唤起；常驻类功能（壁纸 / 剪贴板采集 / 空闲 / 色温）共享「随会话常驻」，因此都归 `yld`；一次性动作（亮度 / 取色 / 图标工厂 / 截图转发）不常驻，都归 `yl` 子命令。生命周期不同的组件一律不合并，例如 `yl-notify` 必须在开机到关机全程在线，不能并进按需拉起的 `yl-panel`；`yl-files` / `yl-settings` 是普通 `xdg_toplevel` 窗口（可多开、可平铺、带装饰），与浮层的输入模型不同，也各自独立成二进制。

### 1.2 唯一保留的外部依赖

| 类别 | 组件 | 说明 |
| --- | --- | --- |
| 合成器 | `niri` | 自研合成器不现实；niri 本身即 Rust |
| 系统基础设施 | `pipewire` + `wireplumber` | 音频服务端，同时提供 `pw-cat` 与 `wpctl` 两个命令行工具 |
| | `ffmpeg` / `ffprobe` | `yl-video` 解码、`yl-record` 编码；**只调命令行，不链接 libav 系列库** |
| | `wf-recorder` | `yl-record` 的可选兼容后备（默认后端自己抓帧） |
| | `NetworkManager` | Arch 安装时已部署，`yl` 通过 `nmcli` 或 D-Bus 驱动 |
| | `wl-clipboard`（`wl-copy` / `wl-paste`） | 终端与面板的选区复制粘贴 |
| | `playerctl` | `yl media` 转发播放控制 |
| | `librsvg`（`rsvg-convert`） | 图标工厂把 SVG 光栅化成位图 |
| | `pam`（`libpam`） | `yl-lock` 在链接期直接调 `pam_authenticate`，必须是构建依赖 |
| | `polkit` + `polkit-gnome` | 系统授权代理 |
| | `xdg-desktop-portal` + `-gtk` | niri 屏幕共享 / 文件门户，供系统内其他应用使用；本项目自身不调门户 |
| | `gnome-keyring` | 系统内其他应用的凭据存储；本项目自身不调用 |
| 字体 | `inter-font`、`ttf-jetbrains-mono-nerd`、`noto-fonts-cjk` | 渲染必需 |

> 与上一版相比，`ashell / swww / fnott / yofi / waylock / clipcat / brillo / wl-gammarelay-rs / wayshot / satty / alacritty / mpv / wf-recorder / kate` **全部移除**，pacman 依赖清单大幅缩小。

### 1.3 时间与日期

| 需求 | 方案 |
| --- | --- |
| 顶栏时钟 | `yl-bar` 内置 Clock 组件（格式串、秒级开关、点击呼出日历） |
| 日历弹窗 | `yl-panel` 的 Calendar 视图（月视图 + 农历/节假日可选） |
| 时区 | 系统 `timedatectl` 为准，`yl doctor` 打印当前时区 |
| 时间同步 | 默认 `systemd-timesyncd`；高精度可切 `chrony` |
| 世界时钟 | Calendar 视图附带多时区卡片 |

### 1.4 niri 自带能力边界

niri 是**纯合成器**，只负责窗口与工作区，不提供任何桌面外壳（desktop shell）。下面这张表划清「niri 自带」与「必须自研」的界线，避免重复造轮子，也避免漏项。

| 能力 | niri 是否自带 | 本项目处理方式 |
| --- | --- | --- |
| 窗口管理 / 列布局 / 工作区 / 概览 | ✅ 自带 | 直接用；`niri msg action` 暴露给 `yl` 与快捷键 |
| 窗口开关 / 工作区切换动画 | ✅ 自带 | 由 `yl-core::render` 生成 `animations { }` 段，参数来自 `config.toml` 的 `[motion]` |
| 窗口规则 / 圆角 / 裁剪 | ✅ 自带 | 生成 `window-rule` |
| 输入（键盘重复、触摸板、鼠标） | ✅ 自带 | 生成 `input { }` |
| 截图（交互选区 / 全屏 / 窗口） | ✅ 自带 | **不自研**：`yl shot region/screen/window` 只转发 niri 的 `Screenshot` / `ScreenshotScreen` / `ScreenshotWindow` 三个 action；选区 UI、剪贴板写入与落盘路径全部由 niri 负责（`screenshot-path`）；标注暂不做 |
| 锁屏界面 | ❌ 只有 `ext-session-lock-v1` 协议 | 自研 `yl-lock` |
| **文件资源管理器** | ❌ **不自带** | **自研 `yl-files`**（见 §1.1） |
| **系统设置界面** | ❌ **不自带**（niri 只有 KDL 配置文件） | **自研 `yl-settings`**，作为 `config.toml` 的图形前端 |
| 启动器 / 状态栏 / 通知 / 剪贴板 UI | ❌ 不自带 | `yl-panel` / `yl-bar` / `yl-notify` / `yld` |
| 背景模糊（毛玻璃） | ❌ 当前不提供（见 `niri.kdl` 里的注释） | **未实现**：浮层用实色 + 高光渐变，不抓背景做卷积；可行方案见 §5.1 |
| 屏幕共享 / 录屏 | ❌ 只有门户与 `wlr-screencopy` 协议，无录制 UI | `yl-record`：抓帧自研（`zwlr_screencopy_v1`），编码交给系统 `ffmpeg`；不走门户 |

> 结论：**文件资源管理器与系统设置都必须自研**，niri 一个都不提供。两者都不是浮层，不能并进 `yl-panel`，各自独立成二进制。

---

## 2. 项目结构

```
yl-niri-shell/
├── Cargo.toml                    # workspace 根，members 四条 glob
├── rust-toolchain.toml
├── rustfmt.toml                  # max_width = 80
├── PLAN.md / README.md / LICENSE  # GPL-3.0-or-later
│
├── crates/                       # 基础库：只有 [lib]，不含可执行程序
│   ├── yl-core/                  # 纯逻辑：色彩 / 图像 / 配置 / 渲染模板
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── color.rs          # RGB/HSL/HSV 转换、sRGB 线性化、hex
│   │       ├── contrast.rs       # WCAG 2.1 相对亮度、对比度、ensure_contrast
│   │       ├── palette.rs        # 12 色相桶采样 + 种子选取
│   │       ├── tonal.rs          # tone↔亮度、13 级色阶、TonalSet（6 条色阶）
│   │       ├── generated.rs      # 派生文件读取契约（与 render 同源）
│   │       ├── config.rs         # 配置模型、默认值、钳位、版本迁移
│   │       ├── theme.rs          # 深浅判定（dark/light/auto）
│   │       ├── preset.rs         # 主题预设（只给种子色，仍走 palette 展开）
│   │       ├── toml_patch.rs     # config.toml 行级最小改动写回（保注释与段落顺序）
│   │       ├── png.rs            # PNG 解码（自带 inflate，零外部依赖）
│   │       ├── inflate.rs        # DEFLATE 解压
│   │       ├── raster.rs         # 缩放 / 裁剪 / cover 采样
│   │       ├── wallgen/          # 程序化壁纸（极光 / 沙滩 / 沙丘 / 暮色 / 雾林 / 月河）
│   │       │   ├── mod.rs        # Style 枚举、generate 调度与上限常量
│   │       │   ├── primitives.rs # 浮点色、符号距离形状、混合与写入
│   │       │   ├── aurora.rs / dusk.rs / dune.rs
│   │       │   ├── mist_forest.rs / beach.rs / river_night.rs
│   │       │   └── tests.rs      # 整图断言（尺寸 / 不透明度 / 可复现）
│   │       ├── wallpaper.rs      # 壁纸轮播策略
│   │       ├── niri.rs           # niri IPC 客户端
│   │       ├── display.rs        # 显示模式与输出变更
│   │       ├── window.rs         # 窗口尺寸档位与边缘命中
│   │       ├── keymap.rs         # 键位解析
│   │       ├── paths.rs          # XDG 布局与原子写入
│   │       ├── desktop.rs        # .desktop 扫描
│   │       ├── icons.rs          # 图标主题查找
│   │       ├── clipboard.rs / cursor.rs / audio.rs / idle.rs / proc.rs
│   │       │                     # 剪贴板、光标主题、音量、空闲、进程采样
│   │       ├── power.rs / civil.rs / night.rs
│   │       └── render/           # 模板渲染（纯函数，快照可测）
│   │           ├── mod.rs
│   │           ├── niri.rs       # → niri KDL 片段
│   │           ├── bar.rs        # → yl-bar 内嵌配置 / 可选 waybar JSONC
│   │           ├── waybar.rs     # → Waybar JSONC + CSS（逃生舱）
│   │           ├── term.rs       # → yl-term 配色 / 可选 alacritty TOML
│   │           ├── notify.rs     # → yl-notify 配色
│   │           └── apps.rs       # → 应用清单（Dock / 启动器共用）
│   │
│   ├── yl-ipc/                   # Unix Socket 协议（yl / yld / 各组件共用）
│   │   └── src/
│   │       ├── lib.rs            # 消息枚举、长度前缀 JSON 编解码、路径约定
│   │       └── transport.rs      # Listener / Client / 唤醒 fd
│   │
│   ├── yl-wayland/               # Wayland 公共层（layer-shell / shm / 协议）
│   │   └── src/
│   │       ├── lib.rs            # App：连接、全局对象、表面、输入
│   │       ├── types.rs          # 与协议无关的抽象（层级、锚点、事件）
│   │       └── linux.rs          # 真实 Wayland 客户端实现
│   │
│   ├── yl-dbus/                  # 零依赖 D-Bus（线格式 + 会话总线）
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── wire.rs           # 对齐、写入器、读取器、Value
│   │       ├── message.rs        # 消息头字段与整条消息编解码
│   │       └── conn.rs           # 地址解析、SASL 认证、Hello、收发
│   │
│   ├── yl-app/                   # 普通窗口组件外壳：表面 / 帧节拍 / 增量上传
│   │   └── src/
│   │       ├── lib.rs            # 导出 Spec / Window / WindowState / run / drive
│   │       └── window.rs         # 主循环骨架 + 指针拖动 + 逐行脏区上传
│   │
│   └── yl-ui/                    # M3 渲染工具包（画布 / 文本 / 令牌 / 控件）
│       └── src/
│           ├── lib.rs            # Frame：画布 + 文本引擎 + 令牌 + 帧驱动
│           ├── style.rs          # 由 yl-core::Palette 生成 M3 令牌
│           ├── paint.rs          # Canvas 图元：圆角/渐变/环形/弧线 + 脏区
│           ├── text.rs           # ab_glyph 字形光栅 + 字形/排版缓存
│           ├── icon.rs           # 几何图元画图标，不依赖图标字体
│           ├── widget.rs         # M3 控件原语（按钮 / 开关 / 滑块 / 卡片…）
│           ├── chrome.rs         # 窗口外壳：标题栏 + 关闭按钮 + 内容区
│           ├── motion/           # 动效：mod.rs 只做 re-export
│           │   ├── curve.rs      #   Easing 缓动曲线 + Interpolate
│           │   ├── spring.rs     #   Spring 弹簧 / Tween 补间
│           │   ├── token.rs      #   M3 空间弹簧令牌（三档速度）
│           │   ├── spec.rs       #   [motion] → MotionSpec
│           │   ├── drawer.rs     #   DrawerTransition 抽屉位移进出场
│           │   ├── feedback.rs   #   HoverSet / ValueSet / FeedbackSet
│           │   ├── slide.rs      #   Slide / slide_rect / enter_progress
│           │   ├── driver.rs     #   FrameDriver 帧调度
│           │   └── tests.rs      #   43 组动效单测
│           ├── layer.rs          # 离屏图层缓存 + 预算淘汰 + 位移合成
│           ├── geom.rs / hit.rs  # 几何原语 / 命中测试
│           └── config.rs         # 读 generated/ 派生配置
│
├── components/                   # 桌面外壳组件：每个都是一个可执行程序
│   ├── yl-bar/                   # 状态栏 + 任务栏 + 托盘
│   ├── yl-panel/                 # 浮层面板：启动器 / 日历 / 快捷设置 / 剪贴板
│   ├── yl-dock/                  # 底部应用启动栏
│   ├── yl-notify/                # 通知守护
│   ├── yl-lock/                  # 锁屏
│   ├── yl-term/                  # 终端
│   ├── yl-files/                 # 文件管理器
│   ├── yl-settings/              # 系统设置
│   ├── yl-monitor/               # 任务管理器
│   ├── yl-note/                  # 文本编辑器
│   ├── yl-pic/                   # 图片查看器
│   ├── yl-music/                 # 音乐播放器
│   ├── yl-video/                 # 视频播放器
│   └── yl-record/                # 录屏
│
├── services/                     # 常驻后台
│   └── yl-daemon/                # → yld：统一常驻守护
│       └── src/
│           ├── main.rs
│           ├── socket.rs         # Unix Socket 服务端
│           ├── wall.rs           # 壁纸守护（BACKGROUND 层 + shm）
│           ├── rotate.rs         # 定时换壁纸
│           ├── idle.rs           # 空闲处理（替代 swayidle）
│           ├── clipboard.rs      # 剪贴板历史
│           └── night.rs          # 色温
│
├── tools/                        # 一次性命令行
│   └── yl-cli/                   # → yl
│       └── src/
│           ├── main.rs           # clap 子命令
│           ├── cmd_config.rs     # init / render / theme / wall
│           ├── cmd_state.rs      # 音量 / 亮度 / 截图 / 锁屏 / 录屏 / 媒体键
│           ├── cmd_sys.rs        # doctor / 版本
│           └── support.rs
│
└── scripts/                      # install.sh / uninstall.sh
```

常驻进程的启动方式：`yld` / `yl-bar` / `yl-dock` / `yl-notify` 由 `yl render` 生成的
niri `spawn-at-startup` 拉起，不额外维护 systemd unit——图形会话与 systemd user
target 之间存在启动时序竞态，交给合成器管理更稳。

### 2.1 命名规范

四种角色，目录、产物、名字一一对应：

| 目录 | 角色 | 产物 | 名字的含义 | 举例 |
| --- | --- | --- | --- | --- |
| `crates/` | 库 | 只有 `[lib]` | 能力域，不描述用途场景 | `yl-core` / `yl-ipc` / `yl-wayland` / `yl-dbus` / `yl-ui` / `yl-app` |
| `components/` | 组件 | `[lib]` + `[[bin]]` | 屏幕上那件东西，与用户语言一致 | `yl-bar` / `yl-panel` / `yl-dock` / `yl-lock` / `yl-term` … |
| `services/` | 服务 | `[[bin]]`，常驻 | 它的职责 | `yl-daemon` |
| `tools/` | 工具 | `[[bin]]`，一次性 | 它的职责 | `yl-cli` |

一个目录只放一种角色：`crates/` 里不允许出现可执行程序，`components/` /
`services/` / `tools/` 里不允许出现纯库。

规则：

1. 所有 crate 一律 `yl-` 前缀，全小写，短横线分隔，不用下划线，不用复数。
2. **目录名 = 包名 = crate 名**。`components/yl-bar/` 里必须是 `name = "yl-bar"`，三者必须一致，杜绝「目录叫 A、包叫 B」。
3. 二进制名默认与包名一致（`yl-bar` 的产物就叫 `yl-bar`）；只有两个命令型例外去掉前缀：`yl-daemon → yld`、`yl-cli → yl`。
4. 组件 crate 一律 `lib.rs`（逻辑，可单测）+ `main.rs`（≤ 10 行，只做 `ExitCode` 转发）；14 个组件已全部完成这一拆分。
5. 一个 crate 只产出一个二进制；需要第二个可执行就新开 crate，禁止在一个 crate 里堆多个 `[[bin]]`。
6. 路径依赖只在根 `Cargo.toml` 的 `[workspace.dependencies]` 出现一次；各 crate 一律 `yl-x.workspace = true`，禁止 `path = "../yl-x"` 散落各处。
7. `members` 是四条 glob（`crates/*` `components/*` `services/*` `tools/*`），新增 crate 直接放进对应目录即可，不需要改任何现有文件。

**为什么基础库目录叫 `crates/` 而不是 `core/`**：`yl-core` 已经是库名，目录再叫 `core/` 就成了 `core/yl-core/`；而且 Rust 自带 `core` crate（`std` 的底层），`core` 在 Rust 语境里是被占用的词。`crates/` 是 tokio / serde / rust-analyzer / zed / nushell 一致的约定。

**分层理由**

- `yl-core` 无 IO / 无 Wayland，全部是纯函数，可脱离图形环境完整单测。
- `yl-wayland` 收拢全部协议样板代码（layer-shell 与 `xdg_toplevel`），全部组件复用。
- `yl-dbus` 收拢线格式与总线连接，通知、托盘、录屏门户、MPRIS 共用一份实现。
- `yl-ui` 收拢 Material 3 视觉语言与渲染后端（当前只有软件光栅一档），保证状态栏、面板、通知、锁屏、播放器、编辑器、文件管理器、设置观感一致。
- 派生配置由 `yl-core::render` 的纯函数生成，输出可做快照测试；用户改样式只改 `config.toml`，不碰任何文件。

---

## 3. 配置统一方案

### 3.1 目录布局

```
~/.config/
├── niri/
│   └── config.kdl                # 首次由 install.sh 生成，末尾 include
├── yl-niri-shell/
│   ├── config.toml               # ★ 唯一真相源
│   └── generated/
│       ├── niri.kdl
│       ├── yl-bar.toml
│       ├── yl-term.toml
│       ├── yl-notify.toml
│       ├── yl-music.toml
│       ├── yl-video.toml
│       ├── yl-pic.toml
│       ├── yl-record.toml
│       ├── yl-note.toml
│       ├── yl-files.toml
│       ├── yl-settings.toml
│       ├── waybar.jsonc          # 可选
│       └── waybar.css            # 可选
├── yl-niri-shell/clip/history.db       # 剪贴板历史
└── ...
```

### 3.2 接入方式

自研组件直接读取 `generated/`，天然统一：

| 组件 | 读取方式 | 重载 |
| --- | --- | --- |
| niri | `config.kdl` 末尾 `include "yl-niri-shell/generated/niri.kdl"` | `niri msg action load-config-file` |
| yl-bar | 启动参数或默认路径读 `generated/yl-bar.toml` | IPC `Reload` 消息 |
| yl-notify | 读 `generated/yl-notify.toml` | IPC `Reload` 消息 |
| yl-term | 读 `generated/yl-term.toml` | 新窗口生效；运行中窗口走 IPC |
| yl-panel | 读 `generated/` 与 `config.toml` | 每次拉起读取 |
| yl-music | 读 `generated/yl-music.toml` | 运行中走 IPC |
| yl-video | 读 `generated/yl-video.toml` | 运行中走 IPC |
| yl-pic | 读 `generated/yl-pic.toml` | 运行中走 IPC |
| yl-record | 读 `generated/yl-record.toml` | 每次拉起读取 |
| yl-note | 读 `generated/yl-note.toml` | 运行中走 IPC |
| yl-files | 读 `generated/yl-files.toml` | 每次新窗口读取 |
| yl-settings | 读 `generated/yl-settings.toml`；写回 `config.toml` 后调 `yl render` | 自身即配置编辑器，改完立即派发 `Reload` |
| yld | 由 `yld` 直接持有壁纸 / 剪贴板 / 空闲 / 色温，无独立配置 | IPC `Wallpaper` 消息 |

**可选外部后端**（仅当用户显式切换）：

| 组件 | 接入方式 | 重载 |
| --- | --- | --- |
| Waybar | `-c generated/waybar.jsonc -s generated/waybar.css` | `pkill -SIGUSR2 waybar` |
| alacritty | `[general] import = [generated/alacritty.toml]` | 新窗口生效 |

### 3.3 config.toml（草案）

```toml
version = 1

[theme]
mode = "auto"            # dark | light | auto
chroma_boost = 1.0       # 0.60..1.40
surface_tint = 0.22      # 0.04..0.45
seeds = ["#76A9FA", "#6EC6A6", "#FFB280"]

[wallpaper]
backend = "yl"           # yl | swww
path = "~/Pictures/Wallpapers/default.png"
dir = "~/Pictures/Wallpapers"
auto_rotate = false
rotate_minutes = 10
rotate_order = "name"    # name | random
transition = "fade"      # none | fade | wipe
transition_ms = 400

[display]
default_scale = 1.0
# niri output 段的前端，Wayland 客户端不能自己切显示模式。
# [[display.outputs]]
# name = "DP-1"
# enabled = true
# mode = "2560x1440@165.000"   # 空 = 显示器首选模式
# scale = 1.0
# transform = "normal"          # normal | 90 | 180 | 270 | flipped | flipped-90 | flipped-180 | flipped-270
# x = 0
# y = 0
# vrr = "auto"                  # auto | on | off
# hdr = "auto"                  # auto | on | off；on 需 niri 支持 color-management
# background = ""

[cursor]
theme = ""               # XCursor 主题名，空 = 沿用系统默认
size = 24

[bar]
backend = "yl-bar"       # yl-bar | waybar
style = "islands"        # islands | fullbar
height = 38
margin_top = 2.0         # 栏距屏幕边缘
window_gap = 3.0         # 窗口 / 浮层距栏
margin_side = 12
island_radius = 20
chip_radius = 14
bar_alpha = 0.78
chip_alpha = 0.86
font = "Inter"
font_size = 13
clock_seconds = false
clock_date = true         # 时钟左侧显示 12/22
weather = true            # 时钟右侧显示天气图标与气温（需联网）
dock = "always"          # always | autohide | hidden

[bar.modules]
window = true
media = true
metrics = true
network = true
audio = true
mic = true
tray = true
bluetooth = true
updates = true

[layout]
gaps = 16
radius = 16
column_width = 0.50
center_column = "never"  # never | overflow | always
blur = true
blur_noise = 0.04
blur_saturation = 1.45

[input]
kbd_repeat_delay = 120
kbd_repeat_rate = 25
mouse_accel = 0.0
mouse_scroll = 1.0
touchpad_accel = 0.0
natural_scroll = true

[term]
font = "JetBrainsMono Nerd Font"
font_size = 11
opacity = 0.92
padding = 12
scrollback = 10000
backend = "yl-term"      # yl-term | alacritty

[notify]
backend = "yl-notify"    # yl-notify | fnott
timeout = 3              # 0 | 3 | 5 | 8 秒

[music]
backend = "yl-music"     # yl-music | mpd
library = "~/Music"      # 曲库根目录，启动时递归扫描
view = "vinyl"           # vinyl | spectrum | lyrics | list
spectrum_bars = 48
spectrum_decay = 0.72
theme_from_cover = true  # 界面配色取自专辑封面
mpris = true             # 暴露 org.mpris.MediaPlayer2

[video]
backend = "yl-video"     # yl-video | mpv
hwdec = "auto"           # auto | vaapi | none
scale = "lanczos"        # nearest | bilinear | bicubic | lanczos
subtitle_font_size = 36
seek_step = 5            # 秒
theme_from_frame = true  # 界面配色取自当前画面

[image]
backend = "yl-pic"       # yl-pic | gimp
checker_size = 12        # 透明棋盘格边长
max_undo = 64
fit_on_open = true       # 打开即适应窗口

[record]
backend = "yl-record"    # yl-record | wf-recorder
save_dir = "~/Videos/Captures"
format = "mp4"           # mp4 | webm | mkv
codec = "h264"           # h264 | hevc | av1 | vp9
fps = 60                 # 30 | 60 | 120
quality = "balanced"     # high | balanced | small
capture_cursor = true
audio = "none"           # none | system | mic | both
show_hud = true          # 录制计时条
region_hotkey = true     # 区域框选

[editor]
backend = "yl-note"      # yl-note | kate
font = "JetBrainsMono Nerd Font"
font_size = 12
tab_width = 4
soft_wrap = true
line_numbers = true
minimap = true
highlight = true         # 增量语法高亮
autosave_seconds = 30
max_undo = 200
restore_session = true   # 下次启动恢复未保存的标签页

[files]
backend = "yl-files"     # yl-files | nautilus
home = "~"
view = "columns"         # columns（分栏）| grid | list
icon_size = 64           # grid 视图图标边长
show_hidden = false
sort = "name"            # name | modified | size | kind
dirs_first = true
thumb_limit = 256        # 缩略图 LRU 上限（张）
thumb_max_px = 512       # 缩略图最长边，超过则降采样
preview_key = "Space"    # Quick Look 触发键
tabs = true
restore_tabs = true
trash = true             # 删除进回收站而非直接删

[settings]
backend = "yl-settings"  # yl-settings | gnome-control-center
sidebar = "left"         # left | right
apply_mode = "live"      # live（改动立即生效）| confirm（点应用才生效）
show_advanced = false    # 显示危险项（gamma / 会话 / 服务）
about_diagnostics = true # 关于页展示 yl doctor 结果

[motion]
enabled = true
fps = 120                # 60 | 90 | 120，动画采样率
reduce_motion = false    # true 时全部动画退化为直接切换
durations = "standard"   # snappy | standard | gentle
panel_spring = 320.0     # 面板浮出弹簧刚度
panel_damping = 0.82     # 阻尼比（1.0 = 临界阻尼，无回弹）
list_lerp = 0.28         # 列表高亮/滚动跟随系数
toast_ms = 180           # 通知进出时长
niri_window_open = 180   # 透传给 niri animations.window-open
niri_window_close = 150
niri_workspace_ms = 220

[idle]
enabled = true
dim_after = 300
lock_after = 600
suspend_after = 0         # 0 = 不休眠

[night]
enabled = false
temp = 4200              # 2700..6500 K

[power]
profile = "auto"          # auto | laptop | desktop；auto 按「有电池/有盖子」判断
lid_action = "auto"       # auto | suspend | ignore | lock
low_percent = 15          # 5..50
critical_percent = 5      # 0..20，必须小于 low_percent
critical_action = "notify" # notify | suspend | hibernate | shutdown
charge_limit = 0          # 0 = 不限制；仅支持阈值的笔记本生效
battery_idle_scale = 50   # 电池模式下空闲时长按此百分比缩短
desktop_allow_suspend = false  # 台式机默认不空闲挂起
```

**校验规则**（`yl-core::config`，思路参考外部项目 GAMUT 的 `ms_config_clamp`；GAMUT 只是设计来源，本仓库不依赖它）：

1. 枚举非法 → 回落默认。
2. 数值越界 → 钳位到边界。
3. 路径做 `~` 展开与规范化，不存在则告警不致命。
4. `version` 小于当前 → 迁移函数链；大于当前 → 拒绝加载并提示升级。

### 3.4 变更传播链

`yl` 子命令改配置（`yl wall` / `yl display` / `yl cursor`）一律经 `yl-core::toml_patch` 写回：
保留注释、空行与段落顺序，`[[display.outputs]]` 这类数组表按 `name` 定位条目，
条目不存在时插在该段内而不是文件末尾。写完立即 `yl render` 并发 IPC `Reload`，
走的就是下面这条链，不另开第二条路径。

```
用户编辑 config.toml（或 yl 子命令写回）
      │
      ▼  inotify（200 ms 防抖）
    yld
      │
      ├─→ yl render（原子写 generated/*）
      ├─→ niri msg action load-config-file
      ├─→ IPC Reload → yl-bar
      ├─→ IPC Reload → yl-notify
      ├─→ IPC Wallpaper（壁纸变化时）
      └─→ 重新应用 gamma 色温
```

**防回环**：`yld` 记录自身写入时间戳，忽略 `generated/` 的 inotify 事件（沿用 GAMUT 的 `last_self_save_us` 思路）。

---

## 4. 主题流水线

```
壁纸文件
   │
   ├─ yld 应用壁纸
   │
   ▼
yl-core::palette
   1. 缩放到 64×64
   2. 过滤 sat < 0.25 或 val < 0.20 的像素
   3. 12 个 30° 色相桶，按 sat*val 加权
   4. 取权重 ≥ 总量 3% 且色相间距 ≥ 60° 的 3 个种子
   5. 不足 3 个时按 +120° 补齐，钳位 sat ≥ 0.55、val ∈ [0.60, 0.95]
   6. 依 mode / chroma_boost / surface_tint 展开成 6 条色阶（primary /
      secondary / tertiary / neutral / neutral_variant / error）
   7. 每条色阶取 tone 0/10/…/95/99/100 共 13 级，tone 即 CIE L*，
      同号 tone 跨色相亮度一致（见 `yl-core::tonal`）
   8. 语义角色按 M3 标准取 tone（深色 primary=80、浅色 primary=40 等），
      天然满足对比度，再经 WCAG 2.1 校验兜底
   │
   ▼
TonalSet（6 × 13 色阶） + Palette（27 语义色）
   │
   ├─→ yl-bar.toml       （状态栏/任务栏/托盘）
   ├─→ yl-notify.toml    （通知卡片）
   ├─→ yl-term.toml      （终端 16 色 + 背景）
   ├─→ yl-music.toml     （播放器界面；封面取色时再叠加一层）
   ├─→ yl-video.toml     （播放器界面；画面取色时再叠加一层）
   ├─→ yl-pic.toml       （图片查看器界面）
   ├─→ yl-record.toml    （录制条与 HUD 配色）
   ├─→ yl-note.toml      （编辑器界面与高亮色）
   ├─→ yl-files.toml     （文件管理器界面与缩略图底色）
   ├─→ yl-settings.toml  （设置界面配色）
   ├─→ niri.kdl          （窗口边框/模糊/圆角/动画时长）
   └─→ colors.css        （可选 Waybar/GTK 后端）
```

**调色板查看**：`yl theme --palette` 直接打印 13 级色阶（终端支持真彩时是色块网格，
否则退化为十六进制表），`--json` 导出全部色值，便于对接第三方工具或 Material Theme Builder。

**与外部参考实现 GAMUT 的算法对齐点**（GAMUT 只是设计来源，本仓库不依赖它）：

- 采样超参：`SAMPLE=64`、`BINS=12`、`MIN_SAT=0.25`、`MIN_VAL=0.20`、`WCAG_MIN=4.5`。
- 表面色继承种子色相（不取死黑/死白）；深色表面取 tone `6/10/12/17/22`，浅色 `98/96/94/92/90`。
- `ensure_contrast` 的 24 步 ±0.04 明度迭代与纯白/纯黑回退。

---

## 5. 自研组件的技术栈

| 组件 | 关键 crate | 说明 |
| --- | --- | --- |
| 全部 Wayland | `wayland-client`、`wayland-protocols`、`wayland-protocols-wlr` | 协议绑定 |
| **渲染（浮层档）** | `yl-ui` 自研 `Canvas` + `ab_glyph` | 纯软件光栅化 + `wl_shm`，已实现；零 GPU 驱动依赖，小表面最省内存 |
| **渲染（窗口档）** | 暂无（全屏窗口仍走软件档） | `wgpu` 后端**未实现**，`yl-ui` 只有软件光栅一档；§5.1 的 GPU 档是待办项 |
| **动画** | `yl-ui::motion`（自研，无 crate） | 弹簧 / 阻尼 / 缓动 + 120 Hz 单调时钟 + 脏区调度，见 §5.2 |
| yl-bar / yl-panel / yl-notify | `yl-ui` + `yl-wayland` | Material 风格 UI，自研软件渲染，增量重绘 |
| 终端 yl-term | 自研 VT 解析 + `libc`（`openpty` / `poll`） | VT 转义、屏幕模型、选区与按键编码全部自研；PTY 走 `openpty` + `fork` + `execvp` |
| 锁屏 yl-lock | `ext-session-lock` 协议、`#[link(name = "pam")]` | 直接 FFI 调 `pam_authenticate` / `pam_acct_mgmt`，不引第三方 crate |
| 文件管理器 yl-files | `libc`（目录遍历 / `stat`）、`wl-copy` 子进程 | 目录模型、面包屑、键鼠操作、复制移动重命名删除、提示框自研；缩略图 / Quick Look / 三视图 / 目录监听尚未实现 |
| 系统设置 yl-settings | `yl-core::toml_patch`（行级保注释写回，零第三方依赖） | 卡片式控件自研；写回 `config.toml` 后调 `yl render` |
| 音乐 yl-music | 自研 WAV 解码 + `pw-cat` / `paplay` 子进程输出 | 曲库 / 队列 / 频谱 / 标签 / 歌词自研；非 WAV 格式与 MPRIS 尚未实现 |
| 视频 yl-video | `ffmpeg` / `ffprobe` 子进程 + `pw-cat` / `paplay` 子进程 | 只调命令行：`ffmpeg` 输出 RGBA 帧与 f32 音轨；上屏、字幕、播放条自研 |
| 图片 yl-pic | `yl-core::png` | 解码与导出复用 `yl-core`；缩放 / 裁剪 / 调整全自研 |
| 录屏 yl-record | 自研 `zwlr_screencopy_v1` 抓帧 + `ffmpeg` 子进程编码 | 默认后端自己抓帧并把原始帧管道送 `ffmpeg`；`wf-recorder` 仅作兼容后备；HUD / 计时 / 命名自研 |
| 文本 yl-note | `yl-ui::text`（`ab_glyph` 字形光栅） | 行数组缓冲（刻意不做 rope）、语法着色、撤销栈、查找自研 |
| 窗口（播放器 / 编辑器 / 文件管理器 / 设置） | `xdg_shell`（`yl-wayland` 扩展） | 普通 toplevel 窗口 + 客户端装饰 |
| 壁纸 / Gamma | `wayland-client` + `memfd`（`libc`） | 16-bit LUT、shm 双缓冲；截图已交给 niri（§1.4） |
| 通知 | `yl-dbus`（自研零依赖线格式） | D-Bus 服务端 |
| 托盘 | `yl-dbus` + `StatusNotifierWatcher` | D-Bus 宿主 |
| 剪贴板 | `wl-paste` / `wl-copy` 子进程 + 自研文件持久化 | 去重 / 限长 / 预览的纯逻辑在 `yl-core::clipboard`，落盘在 `yld`；不引 sqlite |
| 配置 | `serde` + `toml` | 强类型 + 默认值 + 钳位 |
| 模板 | 自研 `yl-core::render`（纯函数 + 快照测试） | KDL / TOML 拼接，零模板引擎依赖 |
| 图像 | `image`（`yl` / `yld` 用）+ `rsvg-convert` 子进程 | 位图解码；图标矢量光栅化走外部命令；`yl-pic` 走自研 `yl-core::png` + `yl-core::raster` |
| 并发 | 线程 + `mpsc` + `poll` | 全仓库无 async 运行时；IPC 监听线程 + 唤醒 fd |
| 文件监听 | `notify` | inotify |
| 音频输出 | `pw-cat` / `paplay` 子进程 | 原始 f32 PCM 走管道，不链接 libpipewire / libasound；两条候选命令的参数表由 `yl-core::audio::raw_pcm_players` 一处给出，视频与音乐不会各写一份 |

### 5.1 渲染分层：为什么要分两档

当前 `yl-ui` 是**纯软件光栅化**（自研 `Canvas` + `ab_glyph` 字形覆盖率位图），一次 `commit_frame` 对整个表面打 `damage(0, 0, w, h)`。这在浮层上完全够用，在全屏窗口上会成为瓶颈。算一下每帧要碰的像素量：

| 表面 | 尺寸 | 单帧字节 | 软件绘制耗时（单核估算） | 结论 |
| --- | --- | --- | --- | --- |
| `yl-bar` | 1920 × 38 | 0.29 MB | ≈ 0.3 ms | 软件足够，且静止时零重绘 |
| `yl-notify` 卡片 | 420 × 120 | 0.20 MB | ≈ 0.3 ms | 软件足够 |
| `yl-panel` 浮层 | 720 × 560 | 1.6 MB | ≈ 2 ms | 软件足够（含文本重排） |
| `yl-files` 窗口 | 1440 × 900 | 5.2 MB | ≈ 8–12 ms | 临界，动画会掉帧 |
| 1080p 全屏 | 1920 × 1080 | 8.3 MB | ≈ 15–22 ms | 不够，必须 GPU |
| 4K 全屏 | 3840 × 2160 | 33.2 MB | ≈ 60–90 ms | 完全不够，必须 GPU |

所以分成两档，用同一个图元 API，只在后端上分岔（**不是**平台分岔，而是性能档位）：

- **浮层档（软件）**：`yl-bar` / `yl-notify` / `yl-panel` / `yl-record` 的 HUD / `yl-lock` 的解锁框。继续 `Canvas` + `wl_shm` 双缓冲。优点是零 GPU 依赖、进程常驻内存最小、GPU 驱动出问题时不影响桌面基本可用性。
- **窗口档（GPU，未实现）**：计划用于 `yl-files` / `yl-settings` / `yl-pic` / `yl-video` / `yl-note` / `yl-music`。设计上是 `wgpu` + Vulkan，把圆角、阴影、渐变、模糊变成 shader 里的 SDF / 高斯，CPU 只提交四边形与字形图集条目，1440p 全屏一帧 ≈ 0.3–0.6 ms。**当前代码没有这一档**：`yl-ui` 只有软件光栅，上述窗口同样走 `Canvas` + `wl_shm`，所以上表里 1440p / 4K 全屏的耗时就是这些窗口的现状上限。

**四条硬约束**（无论哪档都要遵守）：

1. **脏矩形**：`Canvas` 记录本次绘制实际触碰的包围盒（`damage()` / `take_damage()` / `add_damage()` 已实现），`commit_frame` 只对脏区打 damage，静止时完全不提交。全屏重画只发生在尺寸变化或整页切换。
2. **图层缓存**：底板（背景、卡片、静态文字）光栅化一次存成像素层，动画期间只重画变化的层（高亮条、滑块、频谱）。列表滚动时复用离屏层做位移拷贝（`LayerCache` 已实现，带字节预算与 LRU 淘汰，`Canvas::draw_layer` 做带偏移合成）。
3. **字形图集**：`TextEngine` 的 `ab_glyph` 字形缓存已在位，布局结果也缓存（`layout(text, size, mono)` → 逐字前进宽度 + 总宽，默认 512 条上限，`measure` / `draw` 都走它）。
4. **不透明优先**：能不透明就不透明。半透明表面要合成器做混合，`wl_shm` 格式也从 XRGB 降级到 ARGB，带宽翻倍。

**毛玻璃的取舍**：niri 不提供背景模糊（`niri.kdl` 里已有注释说明）。**当前未实现**：浮层一律用实色 + 高光渐变，`Canvas::soft_shadow` 只画投影，不做背景卷积。若要做，方案是打开浮层时抓一次背后区域、降采样做三次 box blur 再放大成贴图缓存，一次成本约 3–6 ms；**不做实时模糊**，每帧抓屏 + 模糊会吃掉整个帧预算。

### 5.2 动画模型：时间戳驱动，不是定时重绘

动画全部由 `yl-ui::motion` 统一管理（已实现，见 `yl-ui/src/motion/`），三个原语：

- `Spring { stiffness, damping }`：面板浮出、通知进出、磁贴按压回弹。按阻尼比判断是否回弹（`damping < 1` 有轻微过冲，`= 1` 临界阻尼无过冲）。积分用半隐式欧拉 + 1/240 s 子步长，大 `dt` 自动钳位到 1/15 s，切回窗口时不会一帧吃掉整段动画。
- `Tween { duration, easing }`：颜色 lerp、透明度淡入淡出、进度条推进。缓动八条曲线：通用 `Linear` / `EaseOutCubic` / `EaseOutExpo`，M3 强调 `Emphasized`(cubic-bezier(.2,0,0,1)) / `EmphasizedDecelerate`(.05,.7,.1,1) / `EmphasizedAccelerate`(.3,0,.8,.15)，M3 标准 `StandardDecelerate`(0,0,0,1) / `StandardAccelerate`(.3,0,1,1)；`*Decelerate` 只用于进场、`*Accelerate` 只用于退场。
- `FrameDriver`：持有「脏标记 + 是否在动」。**有未稳定的动画时**才请求下一帧（`wl_surface::frame` callback，采样率取 `motion.fps`）；`set_animating(false)` 且无脏标记后 `idle()` 为真，**停止请求帧**，进程回到纯事件阻塞（CPU ≈ 0%）。

`MotionSpec::from_config(&config.motion)` 把配置翻译成上面这些原语，并提供 `spring()` / `tween()` / `follow()` 三个工厂：`motion.reduce_motion = true` 时前者直接返回已停稳的原语，后者直接写终值。

**唤醒 fd**：组件静止时唯一阻塞点是 `App::pump` 里的 `poll`。IPC 监听线程把指令入队后往一条唤醒管道写一个字节，`App::set_wake_fd` 把管道读端并进同一次 `poll`，于是「完全阻塞」与「热重载秒级生效」两件事同时成立；没有它，`yl reload` 要等到下一次时钟跳变（最长 60 s）才真正重绘。

关键设计点：

1. **状态 + 时间戳**：动画持有 `from` / `to` / `started_at` / `now`，每帧用 `dt` 积分，不依赖 tick 计数。掉一帧只会让动画晚到，不会错位。
2. **中断可续**：新目标到来时把当前值作为新的 `from`，速度保留（弹簧的 `velocity` 一并继承），避免「按下再抬起」出现跳变。
3. **全局开关**：`motion.reduce_motion = true` 时全部动画退化为直接设置终值，一步到位；无障碍与省电场景必需。
4. **niri 侧动画不重复造**：窗口开关、工作区切换由 niri 自己动画，我们只生成 `animations { }` 段。**组件只负责自己表面内部的动画**，两者时间曲线要对齐（都用 180–220 ms、decelerate），否则会出现「窗口在动、内容没动」的割裂感。

**动画清单**（逐个组件落实，验收时逐项对照）：

| 位置 | 动画 | 原语 | 时长 / 参数 |
| --- | --- | --- | --- |
| `yl-panel` 打开 | 抽屉从表面上边界滑下（位移 = 表面高度 × (1 − 进度)） | Spring | `defaultSpatial`：380 / 0.8 |
| `yl-panel` 关闭 | 原路推回，整块退到表面之外被裁掉 | Spring | 同上，一条弹簧往返 |
| `yl-panel` 视图切换 | 内容交叉淡入 + 高度弹簧 | Tween + Spring | 160 ms / 260 |
| `yl-bar` 托盘浮层打开 | 抽屉从表面上边界滑下（位移 = 表面高度 × (1 − 进度)） | Spring | `defaultSpatial`：380 / 0.8 |
| `yl-bar` 托盘浮层关闭 | 原路推回，整块退到表面之外被裁掉 | Spring | 同上，一条弹簧往返 |
| `yl-panel` 列表选中 | 高亮条位置 lerp | Tween standard | 90 ms |
| `yl-panel` 列表滚动 | 惯性 + 阻尼跟随 | Spring | `list_lerp = 0.28` |
| `yl-bar` 工作区切换 | 指示胶囊滑动 + 宽度弹簧 | Spring | 280, 0.85 |
| `yl-bar` 音量/亮度条 | 数值 lerp + 峰值保持衰减 | Tween | 120 ms |
| `yl-notify` 进入 | 从右侧滑入 + 淡入 + 轻微过冲 | Spring | 340, 0.78 |
| `yl-notify` 退出 | 淡出 + 右移 | Tween accelerate | 160 ms |
| `yl-notify` 堆叠重排 | 上方卡片上移 | Spring | 300, 0.9 |
| 快捷设置磁贴 | 按下 0.97 → 抬起回弹 | Spring | 400, 0.7 |
| `yl-files` 分栏切换 | 新列从 0 宽度展开 + 内容淡入 | Tween + Spring | 180 ms |
| `yl-files` Quick Look | 缩略图从源图标位置放大到居中 | Spring | 260, 0.86 |
| `yl-files` 图标网格滚动 | 虚拟滚动 + 惯性 | Spring | — |
| `yl-settings` 页切换 | 侧栏指示条滑动 + 内容交叉淡入 | Tween | 180 ms |
| `yl-settings` 开关 | 滑块位移 + 轨道颜色 lerp | Spring | 420, 0.75 |
| `yl-music` 频谱 | 柱高衰减 + 峰值下落 | 自研 `decay` | `spectrum_decay = 0.72` |
| `yl-music` 封面切换 | 旧封面铺底、新封面淡入 + 轻微放大 0.96 → 1.0 | Tween emphasized-decelerate | 300 ms（`medium2`） |
| `yl-video` OSD | 鼠标静止 2 s 淡出，移动淡入 | Tween | 200 ms |
| `yl-record` 计时条 | 红点呼吸 + 计时数字无动画 | Tween | 1.2 s 周期 |
| `yl-lock` 解锁 | 密码正确后整屏淡出 | Tween | 220 ms |

> 原则：**动画只做「位移 / 缩放 / 透明度 / 颜色」四类**。不做模糊、不做形变、不做逐像素特效——前三类在软件档也能在预算内跑完，后几类必须 GPU 且容易掉帧。

---

## 6. 一键部署

### 6.1 `scripts/install.sh`

```
1. 前置检查：ID=arch；非 root；sudo 可用；rustup/cargo 存在
2. pacman 官方依赖
   niri xorg-xwayland
   inter-font ttf-jetbrains-mono-nerd noto-fonts noto-fonts-cjk
   pipewire pipewire-pulse wireplumber networkmanager
   xdg-desktop-portal-gtk xdg-desktop-portal-gnome
   polkit-gnome gnome-keyring playerctl
   ffmpeg
3. 构建：cargo build --release --workspace
4. 安装二进制到 ~/.local/bin
   (yl yld yl-bar yl-notify yl-panel yl-term yl-lock
    yl-music yl-video yl-pic yl-record yl-note
    yl-files yl-settings)
5. 部署配置
   - config.toml 不存在才写入默认（绝不覆盖用户配置）
   - niri/config.kdl 不存在才生成基础模板
   - 冲突文件备份到 ~/.config/yl-niri-shell/backup-<时间戳>/
   - yl render 生成全部派生配置
6. 常驻进程交给 niri
   yl render 已把 yld / yl-bar / yl-dock / yl-notify 写进 spawn-at-startup，
   不额外维护 systemd unit
7. 自检：yl doctor 输出 ✔/✘ 表格
8. 提示注销后在显示管理器选择 "niri"
```

### 6.2 `scripts/uninstall.sh`

- 从 niri 配置里摘掉 spawn-at-startup 条目
- 删除 `~/.local/bin` 下的 yl 系列二进制
- 保留 `~/.config/yl-niri-shell/`；`--purge` 时一并删除

### 6.3 幂等性

- 全部步骤可重复执行，二次运行只更新二进制与派生配置。
- 不覆盖用户已改的 `config.toml`。
- 冲突文件先备份再写入。

---

## 7. 里程碑

| 阶段 | 交付物 | 验收标准 |
| --- | --- | --- |
| **M0** | 本规划 | 方案确认 |
| **M1** | workspace + `yl-core`（color/contrast/palette/config/theme）+ 单测 | 色板对比度断言全绿；配置钳位与迁移可验证 |
| **M2** | `yl-core::render` 模板 + `yl` CLI（init/render/theme/doctor） | 生成 niri KDL 与全部派生配置 |
| **M3** | `scripts/install.sh` + niri 基础配置 | **全新 Arch 一键进入 niri 桌面**（暂无状态栏） |
| **M4** | `yld`（watch/pipeline/reload/ipc）+ `yl-wayland` 基础层 | 改 config.toml 300 ms 内生效 |
| **M5** | `yld` 的 wall / idle / gamma / clip | 壁纸、空闲锁屏、色温、剪贴板全部可用 |
| **M6** | `yl-bar`（状态栏 + 任务栏 + 托盘） | 内存 ≤ 70 MB，工作区切换无闪烁 |
| **M7** | `yl-notify` | 通知正常弹出，配色跟随主题 |
| **M8** | `yl-panel`（启动器 / 开始菜单 / 日历 / 快捷设置 / 剪贴板 / 音量 / 网络七个视图） | 懒加载，空闲回收 |
| **M9** | `yl-term` | 内存 ≤ 45 MB/窗口，ANSI 兼容性通过 vttest 主要项 |
| **M10** | `yl-lock` | `ext-session-lock` 生效，PAM 认证通过 |
| **M11** | 打磨：图标工厂、缩略图、多显示器 DPI、动画曲线 | 全开关可用 |
| **M11.5** | `yl-ui::motion` + 脏矩形 + 图层缓存 + 字形布局缓存 | 面板浮出 120 Hz 不掉帧；静止时 CPU ≈ 0%；`motion.reduce_motion` 生效（四项基础件均已落地：`motion/` / `Canvas` 脏区 / `LayerCache` / `TextEngine::layout`，待接入 `yl-panel` 实测） |
| **M12** | `yl-wayland` 增补 `xdg_toplevel`（普通窗口 + 客户端装饰） | 播放器 / 编辑器能作为普通窗口打开 |
| **M12.5** | `yl-ui` 增补 `wgpu` 后端（与软件档共用图元 API） | **未开始**：当前只有软件档，`yl-ui` 里没有 `gpu/` 模块 |
| **M13** | `yl-music`：WAV 解码、`pw-cat` 输出、曲库、频谱、封面取色 | 已落地曲库 / 队列 / 频谱 / 标签 / 歌词 / 封面取色；**待补**：非 WAV 格式、MPRIS（`playerctl` 暂不可控） |
| **M14** | `yl-video`：`ffmpeg` 子进程解码、帧节拍上屏、字幕、播放条 | 解码交给 `ffmpeg` 命令行（不链接 libav）；上屏 / 字幕 / 播放条 / 音轨自研 |
| **M15** | `yl-pic`：缩放 / 平移 / 适应窗口 / 裁剪 / 调整 / 导出 | 2000 万像素图浏览不卡顿；导出与原图色彩一致 |
| **M16** | `yl-record`：自研 `zwlr_screencopy_v1` 抓帧、`ffmpeg` 编码、HUD | 抓帧自研（不走门户）；`wf-recorder` 仅兼容后备；暂停 / 续录时间轴连续 |
| **M17** | `yl-note`：行数组缓冲、语法着色、撤销栈、查找 | 刻意不做 rope（`buffer.rs` 有说明）；**待补**：多光标、分栏 |
| **M18** | `yl-files`：目录模型、面包屑导航、键鼠操作、文件操作 | **待补**：三视图、缩略图、Quick Look、拖放、标签页 |
| **M19** | `yl-settings`：左侧分类导航 + 右侧卡片分组（外观 / 壁纸 / 状态栏 / 布局 / 显示 / 输入 / 终端 / 通知 / 动效 / 空闲 / 夜间 / 电源 / 文件管理器 / 应用 / 设置），改完走 `toml_patch` → `yl render` → IPC Reload | 改任意项 300 ms 内全桌面生效；不产生第二配置源 |
| **M20+** | 动态壁纸：已明确不做视频壁纸（常驻解码会吃掉一个核与显存带宽），只保留静态轮播 | 不阻塞前序阶段 |
| **M21** | 界面打磨：`yl-ui` 令牌 + `chrome` 窗口外壳 + 真投影 + 控件全量迁移（第 11 节） | 12 个组件视觉同源；所有窗口都有统一标题栏与关闭按钮 |
| **M22（暂定）** | `yl-ime`：协议前端（input-method-v2 + 候选窗）+ 轻量拼音引擎（第 12 节） | **暂缓，不排期**。待 M21 界面打磨完成后再评估 |

> 顺序原则：**先能进桌面（M3），再逐步替换**。这样每个里程碑都在真机上可验证。

> M19 的命令行等价实现也已落地：`yl display list|set|scale|hdr`、`yl cursor list|set|size`、
> `yl wall auto|interval|order`。图形界面与命令行共用同一套校验与 `yl-core::toml_patch` 写回，
> 只是把「命令行参数」换成「控件值」，不存在第二条配置路径。

---

## 8. 自研的代价（务必了解）

| 取舍点 | 现实情况 | 应对 |
| --- | --- | --- |
| **终端工作量最大** | 完整终端需处理 PTY、VT 转义、字形整形、选择/超链接/回看 | 已自研 VT 解析 + `openpty` PTY + 选区；超链接、IME 与回看仍待补 |
| **锁屏涉及安全** | 认证失败可能锁死会话 | 直接链接系统 `libpam`，只做 `pam_authenticate` + `pam_acct_mgmt` 两步，先做最小可用并严格测试；保留 `yl doctor` 一键回退 |
| **托盘协议繁杂** | StatusNotifier 生态碎片化 | 先支持图标 + 左键激活 + 右键菜单，渐进补全 |
| **壁纸显存/内存** | 4K 双缓冲约 63 MB，1080p 约 16 MB | 静态壁纸用单缓冲；过渡动画期间才开双缓冲 |
| **组件多了会互相拖累** | 自研组件 bug 影响面更大 | `yl-core` 全单测 + 集成快照测试 + 每组件独立进程隔离 |
| **视频解码无法自研** | 自写 H.264/HEVC 解码器不现实，且硬解涉及 VA-API 生态 | 解码交给系统 `ffmpeg`，只自研解复用之后的调度、上屏、字幕与交互 |
| **录屏不自研编码** | 编码器生态（H.264 / HEVC / AV1）不可能自研 | 抓帧自研（`zwlr_screencopy_v1`），原始帧管道送系统 `ffmpeg` 编码；`wf-recorder` 作兼容后备 |
| **播放器内存峰值高** | 视频 4K 单帧 24 MB，多帧缓冲与缩放会翻倍 | 帧池按显示器尺寸复用；缩放只在尺寸变化时重建 |
| **图像编辑器撤销栈** | 每步操作整图快照会爆内存 | 调整走非破坏性参数栈，只有画笔类操作存增量瓦片 |
| **软件渲染的帧预算** | 1080p 全屏纯软件逐像素混合要 15–22 ms，动画必掉帧 | 当前只有软件档：靠脏矩形 + 图层缓存 + 字形缓存压到可用；GPU 档（`wgpu`）尚未实现，是 M12.5 的待办 |
| **动画容易变成「定时重绘」** | 每 tick 无条件重画会让常驻组件空转耗电 | 动画用「状态 + 时间戳」驱动，`is_settled()` 后停止请求帧，静止时 CPU ≈ 0% |
| **显示模式不由客户端决定** | Wayland 客户端无权切分辨率/刷新率/HDR，只有合成器能 | `yl-settings` 只做 niri `output` 段的图形前端：写 `config.toml` → 重渲染 niri.kdl → 让 niri 重载 |
| **HDR 与 VRR 依赖 niri 版本** | `hdr` 需要 color-management 支持，写错键名会让 niri 拒绝加载配置 | 默认 `"auto"` 不写该键；显式 `"on"` 前先由 `yl doctor` 探测能力并提示 |
| **视频壁纸持续解码** | 4K 视频壁纸常年占 1 个核 + 显存带宽，笔记本上续航直接崩 | **不做**。只保留静态轮播，用 `transition` 做淡入淡出 |
| **毛玻璃不能实时做** | niri 不提供背景模糊，实时抓屏 + 高斯会吃满帧预算 | **当前不做**：浮层用实色 + 高光渐变；若要做只在打开瞬间抓一次背景并降采样缓存 |
| **文件管理器缩略图** | 大目录一次性生成缩略图会瞬间吃光内存 | **尚未实现**；配置里已留 `thumb_limit` / `thumb_max_px` 键，落地时按异步队列 + LRU + 只渲染可见项 |
| **文件管理器与设置不是浮层** | 它们是可平铺、可多开的普通窗口，与面板输入模型不同 | 各自独立成二进制，不并入 `yl-panel` |
| **设置界面会引入第二配置源** | GUI 写自己的配置文件会导致 `config.toml` 失效 | 设置界面只是 `config.toml` 的前端：`yl-core::toml_patch` 保注释写回 → `yl render` → IPC Reload |
| **开发周期长** | 全部自研约需 M1–M19 | 严格按里程碑推进，每个阶段都可运行 |

> 结论：**可以全部自研**。niri 之外的一切桌面组件都能由本仓库的 Rust 二进制承担，代价是开发周期，以及终端 / 锁屏两块的风险（这两块的优化方案另行处理）。

---

## 9. 内存预算（全自研）

| 项 | RSS 目标 |
| --- | --- |
| niri | ≤ 80 MB |
| yl-bar | ≤ 70 MB |
| yld（含 wall / idle / gamma / clip） | ≤ 25 MB（不含壁纸缓冲） |
| yl-notify | ≤ 18 MB |
| yl-term（每窗口） | ≤ 45 MB |
| yl-panel（按需，仅打开时） | ≤ 60 MB |
| yl-lock（仅锁定时） | ≤ 40 MB |
| yl-music（按需，仅播放时） | ≤ 90 MB（不含封面与频谱缓冲） |
| yl-video（按需，仅播放时） | ≤ 160 MB（含 1080p 解码缓冲） |
| yl-pic（按需，仅打开时） | ≤ 120 MB（含预览与撤销栈） |
| yl-record（按需，仅录制时） | ≤ 180 MB（含编码缓冲与帧池） |
| yl-note（按需，仅打开时） | ≤ 70 MB（不含超大文件缓存） |
| yl-files（按需，仅打开时） | ≤ 120 MB（含缩略图 LRU 与图标缓存） |
| yl-settings（按需，仅打开时） | ≤ 90 MB |
| pipewire + wireplumber | ≤ 25 MB |
| 壁纸缓冲（1080p / 4K 单缓冲） | 16 MB / 32 MB |
| **合计（空闲，不含应用窗口）** | **≤ 220 MB** |

**内存纪律**（各组件统一遵守）：

1. 缓存一律设上限：缩略图 LRU、字形图集、封面、频谱缓冲都有明确上限，超限即淘汰，不做无界增长。
2. 大缓冲按需分配、用完即释放：壁纸双缓冲只在过渡动画期间存在；视频帧池按显示器尺寸复用，尺寸变化才重建。
3. 半透明表面按需开启：不透明就用 XRGB8888，省一半带宽也省合成器开销。
4. **字体只解析一次**：`yl-ui::text` 用 `ab_glyph` 按需光栅，字体文件只保留原始字节与 `cmap`，不再把几万个字形轮廓预先展开；同一路径的字体走全局缓存，多组件、多引擎通过 `Arc` 共享解析结果。中日韩回退字体只登记候选路径，真正遇到缺字才读盘加载。
5. **表面重配置复用帧**：`yl_ui::reuse_frame` 在窗口缩放 / 重新映射时保留原画布与文本引擎，只按新尺寸重建像素缓冲；配置重载走 `Frame::restyle`，字体家族没变就不重建引擎。
6. `yl doctor` 没有 `--mem`：实测 RSS 由外部工具（`ps` 或 `/proc/<pid>/status`）读取后与下表比对，超预算算缺陷。

**实测（本机 2026-12，2560×1336，PSS 口径，静止态）**：整条桌面栈（niri + yld + 13 个组件）合计 **≈ 79 MB**。其中 `yl-bar` 2.4 MB、`yl-dock` 1.1 MB、`yl-notify` 0.7 MB、`yl-panel` 0.9 MB、`yl-term` 1.1 MB、`yl-files` 1.3 MB、`yl-settings` 1.3 MB、`yl-note` 1.4 MB、`yl-pic` 1.2 MB、`yl-music` 1.4 MB、`yl-video` 1.3 MB、`yl-record` 1.1 MB、`yl-monitor` 14.7 MB（其中约 6 MB 是整屏帧缓冲里与合成器共享的那一半）、`yld` 0.5 MB、niri 50.8 MB。

`yl-lock` 锁定时 RSS ≈ 58 MB / PSS ≈ 37 MB：27 MB 是与合成器共享的双槽 `wl_shm` 缓冲（PSS 各记一半），独占匿名部分 ≈ 20 MB —— 一块整屏抽屉层（零拷贝上传的像素来源，13.7 MB）、一块按 1/2 下采样的时钟区底图（1.1 MB）、六张卡片（约 1.4 MB）。同口径优化前独占匿名部分 ≈ 27 MB、运行峰值 94 MB，现为 20 MB / 47 MB。

全部远低于上表目标；优化前同口径为 180–380 MB。静止 CPU 为 0（10 秒内 0 tick）。

（原 GTK4 方案约 250–400 MB、原第三方 Rust 方案约 260 MB 的对比数字来自早期调研，仅作背景。）

---

## 10. 已确认的决策

1. **全 Rust、全自研**：除 niri 与系统基础设施，桌面组件全部由本仓库提供。✔
2. **壁纸自研**：由 `yld` 内嵌承担，按屏 BACKGROUND 层 + `wl_shm`。✔
3. **状态栏自研**：`yl-bar`，`yl-ui` 自研软件渲染 + `yl-wayland` layer-shell，三岛胶囊布局（左：标题 / 工作区，中：时钟，右：托盘 / 电量）。✔
4. **终端自研**：`yl-term`，自研 VT 解析 + `openpty` PTY，目标 ≤ 45 MB/窗口。✔
5. **可选外部后端**：保留 Waybar / alacritty 模板，`backend` 字段切换，默认不启用。✔
6. **只支持 Linux**：目标平台是 niri + Wayland，代码里不保留任何其他平台的分支与占位实现。✔
7. **音乐播放器自研**：`yl-music`，自研 WAV 解码 + `pw-cat` 输出，频谱与封面取色自研；MPRIS 待补。✔
8. **视频播放器自研**：`yl-video`，仅解码交给系统 `ffmpeg` 命令行，上屏与交互自研。✔
9. **图片查看器自研**：`yl-pic`，缩放 / 裁剪 / 调整全自研，编解码复用 `yl-core::png`。✔
10. **录屏自研**：`yl-record`，自研 `zwlr_screencopy_v1` 抓帧，仅编码交给系统 `ffmpeg`。✔
11. **文本编辑器自研**：`yl-note`，自研行数组缓冲与语法着色，复用 `yl-ui` 文本引擎整形；刻意不做 rope（见 `buffer.rs` 说明）。✔
12. **文件资源管理器自研**：`yl-files`（niri 不自带），目录模型 + 面包屑 + 键鼠操作 + 文件操作 + 软件渲染已落地；三视图 / 缩略图 / Quick Look / 拖放 / 标签页待补。✔
13. **系统设置自研**：`yl-settings`（niri 不自带），M3 设置页范式（左侧分类导航 + 右侧卡片分组），仅作为 `config.toml` 的图形前端。✔
14. **渲染当前只有软件档**：浮层与全屏窗口统一走自研软件光栅 + `wl_shm`（省内存、零 GPU 依赖）；`wgpu` 档是 M12.5 的待办，两档未来共用同一套图元 API。⏳
15. **动画统一模型**：`yl-ui::motion` 用「状态 + 时间戳」驱动弹簧 / 缓动，脏矩形增量提交，动画稳定后停止请求帧，静止时 CPU ≈ 0%。✔
16. **锁屏与终端优化**：暂缓，按现有方案落地后再单独处理。⏳
17. **电源管理兼容台式机与笔记本**：机型判断只看硬件能力（有电池或盖子开关即为笔记本），不看 DMI 型号名。`yl-bar` 直读 sysfs 显示电量，`yld` 统一管空闲 / 亮度 / 休眠 / 充电策略，台式机自动降级为「永不休眠」。解析集中在 `yl-core::power::sysfs`，状态栏与策略共用同一份。✔
18. **显示器设置只是 niri 的图形前端**：Wayland 客户端无权切换分辨率 / 刷新率 / HDR，`yl-settings` 与 `yl display` 只改 `config.toml` 的 `[[display.outputs]]`，由 niri 重载生效。HDR 用三态 `auto` / `on` / `off`，默认 `auto` 不写配置键。✔
19. **鼠标主题可换但由合成器选择**：光标主题名写进 `config.toml` 的 `[cursor]`，渲染成 niri 的 `environment` 段。`yl cursor list` 扫描 `~/.local/share/icons` 与 `/usr/share/icons`，只认带 `cursors/` 子目录的目录，避免把图标主题误当光标主题。✔
20. **静态壁纸轮播，不做视频壁纸**：轮播逻辑是纯函数（`yl-core::wallpaper`），随机模式保证不连续两张相同，空列表保留当前壁纸不清空。视频壁纸常驻解码会吃掉一个核与显存带宽，与「静止时 CPU ≈ 0」直接冲突，明确不做。✔
21. **配置写回不重排文件**：`yl-core::toml_patch` 只做行级最小改动，保留用户注释、空行与段落顺序，不引入 `toml_edit` 第三方依赖；新键插在对应段落内而非文件末尾。✔
22. **界面打磨分阶段推进**：先把 `yl-ui` 的令牌、窗口外壳、投影补齐，再逐组件迁移，最后做字体与主题预设。顺序见第 11 节。✔
23. **普通窗口有尺寸档位与拖拽缩放**：无边框窗口没有服务端装饰，边缘缩放自己做命中测试并直接映射 `xdg_toplevel.resize` 的标准边枚举；尺寸档位只缩放基准尺寸，用户拖过的尺寸单独记在 `~/.local/state/yl-niri-shell/windows/`，配置与运行期状态严格分离。✔
24. **输入法暂定，不阻塞主线**：协议前端 + 轻量拼音引擎方案已验证可行（本机 niri 26.04 支持 `zwp_input_method_v2`），但引擎词库调优周期长、XWayland 应用不兼容、与 fcitx5 冲突，**本轮不启动**。先保留现有 fcitx5，等界面打磨完成后再评估。详见第 12 节。⏸
25. **主题预设只换种子，不换渲染路径**：`theme.preset`（auto / nord / catppuccin / gruvbox / m3）只提供深/浅两套种子色，之后仍走 `yl-core::palette` 的 M3 色阶展开，因此对比度校验、`chroma_boost`、`surface_tint` 对预设一样生效，不会出现「预设走另一套渲染」的分叉。取色优先级统一为「显式三色 > 预设 > 壁纸采样 > 内置默认」，由 `yl-core::preset` 一处裁决，`yl theme`、`yld`、`yl-ui` 与设置界面共用同一份；设了预设时连壁纸采样都跳过。✔
26. **普通窗口共用一套外壳**：`yl-note` / `yl-pic` / `yl-settings` / `yl-files` / `yl-monitor` / `yl-music` / `yl-video` / `yl-record` 八个组件的 `main_loop` 曾是同一段代码的八份拷贝（建表面、收指令、分发输入、算节拍、逐行上传、提交、退出，合计约 2000 行）。现在骨架收进 `yl-app`：组件只实现 `yl-app::WindowState` 的按键 / 指针 / 节拍 / 绘制回调，外壳统一负责表面与提交。刻意不覆盖 layer-shell 组件（`yl-bar` / `yl-panel` / `yl-notify` / `yl-dock`，没有「记住尺寸 / 边缘缩放 / 顶栏拖动」这套普通窗口行为）、`yl-term`（同一轮里要轮询多个 PTY fd，等待时长与事件来源都不同）与 `yl-lock`（`ext-session-lock` 表面，锁未确认生效前一帧都不能提交，还要在看门狗与信号路径上兜底解锁，时序与普通窗口相反）；硬套只会更绕。✔

---

## 11. 界面打磨计划（从「毛坯房」到精装）

> 现状：功能链路已打通，但视觉表现参差。本章把问题按根因归类，给出分阶段、可验收的打磨路线。所有改动都落在 `yl-ui`（纯绘制库），不新增常驻进程，不改变第 0 节的设计原则。

### 11.1 现状诊断

> 本节是 M21 起点时的诊断记录，逐项已在 §11.3.1 落地；保留原文是为了说明打磨的动机，判断「当前是否仍然如此」请以代码为准。

| 现象 | 证据 | 根因 |
| --- | --- | --- |
| 组件外观各自为政 | `yl_ui::widget` 已有 15 类控件，但只有 `yl-bar` / `yl-files` / `yl-lock` / `yl-notify` / `yl-settings` 调用；`yl-music` / `yl-video` / `yl-pic` / `yl-note` / `yl-term` / `yl-record` / `yl-panel` 全部手写矩形 | 控件库未强制收敛 |
| 浮层「贴」在背景上 | 全仓库无投影实现；`Tokens::elevated` 只是叠 5%~14% 主色 | 缺 elevation 令牌 |
| 每个窗口顶栏都不一样 | music 画 `layout.top`、video 画半透明 overlay、settings 画 header；关闭按钮只在 settings 里临时加 | 缺窗口外壳抽象 |
| 字号混乱 | `FONT_SIZE`：music 15 / note 14 / pic 13；`TITLE_SIZE`：files 14 / settings 20 | 缺排版刻度 |
| 字体全部回退 | 默认配置写 `Inter` + `JetBrainsMono Nerd Font`，本机 `fc-list` 只有 Nimbus / 思源黑体 / Adwaita，启动日志实际解析到 `NimbusSans-Regular.otf` | 默认字体不可靠，且缺探测 |
| 窗口尺寸写死 | `WIDTH/HEIGHT` 为常量（1000×640 / 1100×720 / 1280×720…） | 缺尺寸档位 |
| 动效基本未用 | `yl-ui::motion` 的 Spring / Tween 仅零散使用 | 缺统一动效规范 |

### 11.2 目标与非目标

- 目标：12 个组件视觉同源（同一套排版、间距、圆角、投影、状态层）；每个窗口都有统一的标题栏与关闭方式（按钮 + Esc）；保持「静止时 CPU ≈ 0%」约束，动画不得退化为定时重绘。
- 非目标：不引入 GPU 依赖（软件光栅是当前唯一档位）；视觉基准就是 M3（含 M3 Expressive），但不追求逐像素复刻 Google 官方组件，只要求本仓库所有组件彼此一致且符合 M3 的形态与令牌语义。

### 11.3 阶段划分

| 阶段 | 内容 | 交付物 | 验收标准 |
| --- | --- | --- | --- |
| **P0-A 令牌补全** | `yl-ui::style` 增 `TypeScale` / `Spacing` / `Elevation` / `Radius` / `MotionSpec` | 令牌模块 + 单测 | 组件源码不再出现裸字号 / 裸间距常量 |
| **P0-B 窗口外壳** | `yl-ui::chrome`：标题栏 + 关闭按钮 + 内容区 | `Chrome` 结构 + 命中区 | 12 组件统一标题栏；关闭按钮 44×44 命中；Esc 语义统一 |
| **P0-C 真投影** | 多层半透明圆角矩形近似高斯；玻璃底板加内高光 | `Canvas::soft_shadow` | 浮层与背景可辨；1080p 阴影 < 2 ms |
| **P1 控件迁移** | 7 个手写组件迁到 `yl_ui::widget`；补下拉 / 对话框 / tooltip / toast / 空状态 | 控件 + 迁移 diff | 组件里只剩画面 / 频谱 / 封面类裸图元 |
| **P2 动效** | 入场缩放淡入、hover / press 曲线、焦点环、切页共享轴 | 接入 `motion` | 浮层 120 Hz 不掉帧；`reduce_motion` 生效 |
| **P3 字体与主题** | 字体家族链 + 缺失探测；`theme.preset`（nord / catppuccin / gruvbox / m3） | `yl doctor` 字体项 + 预设 | 纯净 Arch 上不落回退字体；预设一键切换 |
| **P4 窗口能力** | 尺寸档位（紧凑 / 标准 / 宽松）+ 拖拽缩放 + 记住尺寸 | 状态文件 | 窗口可缩放且下次打开保持 |

> 顺序：P0-A 与 P0-B 必须同批落地（共用令牌）；P0-C 独立；P1 依赖 P0 完成。

#### 11.3.1 落地进度

| 阶段 | 状态 | 说明 |
| --- | --- | --- |
| P0-A 令牌补全 | ✅ 完成 | `TypeScale` / `Spacing` / `Elevation` / `Shape` / `MotionSpec` 已落地，全部组件按 `bar.font_size` 派生字号 |
| P0-B 窗口外壳 | ✅ 完成 | `yl-ui::chrome` 已覆盖所有无标题栏组件，关闭按钮与 Esc 语义统一 |
| P0-C 真投影 | ✅ 完成 | `Canvas::soft_shadow` 已接入通知卡片、启动器/快捷设置/日历面板、状态栏独立岛屿 |
| P1 控件迁移 | ✅ 完成 | 统一按钮原语 `button_feedback_state` / `ButtonVariant::Neutral` / `badge` / `media_progress` 已落地；`yl-pic` 工具栏、`yl-record` 控制按钮与状态/计时标签、`yl-note` 页头、`yl-files` 搜索框与右键菜单、`yl-settings` 下拉键/媒体格/对话框/侧栏选中高亮、`yl-music` 与 `yl-video` 的圆形控制键与进度轨均已收敛到 `widget` 原语；状态栏胶囊与窗口块的主色淡染统一走 `hover_tint`，状态栏托盘格与 Dock 图标格的「随悬停生长胶囊」统一走 `hover_chip` + `CHIP_TRAY` / `CHIP_DOCK` 规格；输入框按 M3 规范重写为 `TextFieldVariant` / `TextFieldLayout`（filled：容器色 + 上两角圆角 + 底部指示线，未聚焦 1dp 中性、聚焦 2dp 主色；outlined：透明容器 + 四周描边 + 顶边标签缺口；标签 8dp 贴顶浮起、左右内边距 16dp），面板网络表单与 WiFi 密码行的手写输入行已全部迁移，搜索栏改 M3 填充胶囊（`surface_container_high` + 聚焦 8% 主色状态层，不再描边）；面板 IP 分配分段控件改走 `widget::segmented`，与显示器设置页同一份实现；日历翻月按钮与开始菜单底栏电源键补齐悬停 / 按下反馈（槽位与列表行互不干扰）。
除画面、频谱、封面类裸图元外，组件内不再有手写按钮矩形、悬停覆盖层与输入框 |
| P2 动效 | ✅ 完成 | 通知卡片入场（滑入 + 淡入）、通知卡片退场（淡出 + 滑出）、启动器/日历/快捷设置/剪贴板面板入场淡入与退场淡出、全部 9 个独立窗口（面板 / 设置 / 文件 / 笔记 / 图片 / 音乐 / 视频 / 终端 / 录屏）的入场淡入、所有可交互控件的悬停 / 按下双曲线（`FeedbackSet`，含音乐播放器顶栏标签与关闭按钮）、键盘焦点环、侧栏 / 标签栏选中高亮滑动（`Slide`）、开关与快捷磁贴的启用进度（`ValueSet`）均已落地。**时长统一**：所有组件（状态栏、通知、锁屏、托盘浮层、Dock）的动画时长全部取自 `Durations` 令牌，随 `motion.durations` 的 `snappy` / `standard` / `gentle` 三档整体缩放；锁屏翻页时钟与密码框抖动也已令牌化（翻折保持线性曲线，符合机械语义） |
| P3 字体与主题 | ✅ 完成 | 字体家族链、`fc-match` 严格校验、`yl doctor` 字体项已完成；主题预设 `theme.preset`（auto / nord / catppuccin / gruvbox / m3）落地为 `yl-core::preset`：每套预设只给深/浅两组种子色，仍走同一套 M3 色阶展开，对比度校验与 `chroma_boost` / `surface_tint` 对预设同样生效；取色优先级「显式三色 > 预设 > 壁纸采样 > 内置默认」收敛到 `preset::palette_input` 一处，`yl theme` / `yld` / `yl-ui` / 设置界面共用，设了预设时连壁纸采样都跳过；`yl theme --set nord` 只改 `[theme] preset` 一行（注释与段落顺序原样保留）再让守护重载，设置界面「外观」页是同一份配置的一键切换 |
| P3.5 代码质量 | ✅ 完成 | 全工作区 `cargo clippy --workspace --all-targets` 0 警告（清理 106 条：冗余闭包改函数指针、无用 `vec!`、手动范围判断、默认字段赋值、冗余类型转换、`should_implement_trait` 语义标注）；`fill_rounded_rows` 内核统一圆角填充与纵向渐变两条光栅路径；状态栏标题 / 时钟 / 工作区标签改 `Cow` 借用，消除每帧字符串克隆；仅测试使用的辅助函数统一 `#[cfg(test)]` 收敛；`cargo fmt` 与 `cargo test`（当时 1480 用例，现为 1518 用例）全绿 |
| P4 窗口能力 | ✅ 完成 | 尺寸档位 / 拖拽缩放 / 记住尺寸全部收敛到 `yl-core::window`：`SizeTier`（紧凑 0.85 / 标准 1.0 / 宽松 1.15）只缩放组件基准尺寸，不改内部布局逻辑；边缘命中 `resize_edges` 是纯函数，4dp 命中区与页头关闭按钮 44dp 命中区不重叠，四角自动合并成对角方向；`WindowSizing` 只在用户亲手拖过边缘后才把合成器回报的尺寸挂起，空闲轮次一次落盘（拖动期间不写文件），`Drop` 兜底保证退出不丢尺寸；状态写 `~/.local/state/yl-niri-shell/windows/<app_id>.toml`，与 `config.toml` 分离，删掉即恢复档位默认值。9 个普通窗口（文件 / 设置 / 笔记 / 图片 / 音乐 / 视频 / 终端 / 录屏 / 显示器）全部接入，设置界面的「布局」页新增窗口尺寸档位与记住尺寸两项 |

### 11.4 令牌清单（草案）

| 令牌 | 取值 | 用途 |
| --- | --- | --- |
| `TypeScale` | display 32 / title 20 / subtitle 16 / body 14 / label 12 / caption 11 | 全部文字 |
| 行高 | 正文 = 字号 × 1.45；标题 = 字号 × 1.2 | 多行排版 |
| `Spacing` | 4 / 8 / 12 / 16 / 24 / 32 | 内边距、间隔 |
| `Radius` | 沿用 `Shape`（extra_small … full） | 保持 |
| `Elevation` | 0 无 / 1 2px / 2 4px / 3 8px / 4 12px / 5 16px 模糊半径 | 浮层、卡片、对话框 |
| `Motion` | `Durations` 令牌：short1 50 / short2 100 / short3 150 / short4 200 / medium2 300 / medium4 400 / long2 500；曲线 `EmphasizedDecelerate`（进场）/ `EmphasizedAccelerate`（退场） | 统一手感，`motion.durations` 三档整体缩放 |

### 11.5 组件迁移清单

| 组件 | 当前 | 目标 |
| --- | --- | --- |
| `yl-settings` | 已接 `chrome` + widget，下拉键/媒体格/对话框/侧栏选中高亮已收敛 | 仅剩令牌替换 |
| `yl-files` | 已接 `chrome` + widget，搜索框与右键菜单已收敛 | 仅剩令牌替换 |
| `yl-notify` | 已用 widget | 投影与入场动效已完成 |
| `yl-bar` | 已用 widget | 仅令牌替换 |
| `yl-lock` | 已用 widget | 仅令牌替换 |
| `yl-music` | 已接 `chrome` + widget，圆形控制键与进度轨已收敛 | 仅剩令牌替换 |
| `yl-video` | 已接 `chrome` + widget，控制条按钮/进度轨已收敛，沉浸淡入淡出走 `MotionSpec::follow` | 仅剩令牌替换 |
| `yl-pic` | 已用 widget 原语，工具栏已收敛 | 仅剩令牌替换 |
| `yl-note` | 已接 `chrome` + widget，页头已收敛 | 仅剩令牌替换 |
| `yl-term` | 已接 `chrome` + 令牌 | 终端内容必须自绘，其余已收敛 |
| `yl-record` | 已用 widget 原语，控制按钮与状态/计时标签已收敛 | 仅剩令牌替换 |
| `yl-panel` | 已用 widget | 入场淡入、行悬停 / 按下过渡、磁贴启用进度均已落地 |

### 11.6 字体策略

- 默认家族链按「本机实际可用」排序：`Inter` → `Noto Sans` → `Adwaita Sans` → `思源黑体` → `DejaVu Sans` → `Liberation Sans`
- 等宽：`JetBrainsMono Nerd Font` → `Fira Code` → `Adwaita Mono` → `DejaVu Sans Mono` → `Nimbus Mono PS`
- 默认值取 `Adwaita Sans` / `Adwaita Mono`：GNOME 系发行版随桌面自带，纯净 Arch 上也由 `adwaita-fonts` 提供，不再是「配置写 A、实际渲染 B」
- `fc-match` 是模糊匹配，必须回读 `%{family}` 做严格比对，否则回退链第一个候选就会「命中」不相干字体，后面全部轮空
- `yl doctor` 已新增 `字体` 项：打印配置家族实际解析到的文件与中文回退数量
- 配置保留用户可改的 `[bar].font`，但默认值不再写可能不存在的家族

### 11.7 风险

| 风险 | 应对 |
| --- | --- |
| 投影是逐像素运算，可能吃满帧预算 | 阴影只在尺寸 / 层级变化时重算并缓存为图层；小面积用 2 层近似 |
| 统一外壳会改动 7 个组件的绘制入口 | 分组件提交、逐个验证；`chrome` 先在 `yl-settings` 试点 |
| 控件迁移可能改变现有命中区 | 命中区由控件返回，替换时同步更新 layout 单测 |

---

## 12. 输入法组件（`yl-ime`）可行性评估（暂定，不排期）

> 结论先行：**协议层可行，引擎层很难**。建议做「够用版」自研拼音输入法（分两个里程碑），不建议追求对标 RIME / 搜狗。
>
> **当前状态：暂定（⏸）**。本轮不启动，先保留现有 fcitx5。原因：引擎词库调优周期长、XWayland 应用不兼容、与 fcitx5 冲突、内存预算增加。待第 11 节界面打磨完成后再评估是否启动。

### 12.1 协议前提（已在本机验证）

Wayland 输入法必须由合成器实现 `zwp_input_method_v2`，输入法客户端才有资格接管键盘、提交文本、摆放候选窗。本机实测：

```
niri 26.04 (8ed0da4)
strings $(command -v niri) | grep input_method
  zwp_input_method_manager_v2
  zwp_input_method_v2
  zwp_input_method_keyboard_grab_v2
  zwp_input_popup_surface_v2
  zwp_text_input_manager_v3
```

说明 niri 26.04 已编入 input-method-v2 全套接口（含 IME 专用的 `zwp_input_popup_surface_v2`）。这是自研 IME 能成立的前提；换到不支持该协议的合成器，组件直接不可用。

### 12.2 客户端要做的事

| 环节 | 协议 / 动作 | 难度 |
| --- | --- | --- |
| 绑定 | `registry` → `zwp_input_method_manager_v2` → `get_input_method(seat)` | A |
| 生命周期 | 处理 `activate` / `deactivate` / `available` / `unavailable` | A |
| 上下文 | `surrounding_text` / `text_change_cause` / `content_type` | B |
| 抓键盘 | `grab_keyboard` → `zwp_input_method_keyboard_grab_v2`，监听 `key` / `modifiers` / `repeat_info`，回 `set_keymap` | B |
| 上屏 | `commit_string` / `set_preedit_string` / `delete_surrounding_text` + `commit` | B |
| 候选窗 | `get_input_popup_surface(text_input_rectangle)` → `zwp_input_popup_surface_v2`，由合成器摆放 | B |
| 按键路由 | 中英切换、候选翻页 / 选择、退格、标点 | B |

合计约 1500–3000 行 Wayland 客户端代码，可复用 `yl-wayland` 现有连接与事件循环。

### 12.3 引擎选项

| 方案 | 能力 | 工作量 | 依赖 | 评价 |
| --- | --- | --- | --- | --- |
| **A 自研轻量拼音** | 单字 + 常用词、简拼、模糊音、用户词频 | 3–6 周 | 无（内置词库，数据源 `pinyin-data` / `phrase-pinyin-data`，公共领域） | 推荐：够日常使用，完全自研 |
| **B librime FFI** | 接近 RIME 全功能（方案、用户词典、云拼音插件） | 2–3 周（含 bindgen 与打包） | `librime`（C++，Arch 有包） | 能力最强，但引入 C++ 依赖，与「全自研」原则冲突，只能作为可选后端 |
| **C 自研完整引擎** | 对标搜狗：整句语言模型、云输入、多音字消歧 | 数月–一年 | 语言模型数据 | 不建议 |
| **D 不做，美化 fcitx5** | 沿用现有引擎 | 1–2 周 | `fcitx5` | 只改候选窗主题，无法与 `yl-ui` 同源 |

### 12.4 建议的里程碑

| 里程碑 | 内容 | 验收标准 |
| --- | --- | --- |
| **M-IME-1** | 协议骨架：绑定、抓键盘、commit / preedit、候选窗（`yl-ui` 绘制） | GTK4 / Qt6 应用中能用候选窗上屏，中英切换正常 |
| **M-IME-2** | 轻量拼音引擎：切分、词典、词频、简拼、模糊音、用户词典持久化 | 常用短句命中率可接受；连续输入不丢字 |
| **M-IME-3（可选）** | `librime` 后端切换（`ime.backend = "yl" / "rime"`） | 两套后端共用同一协议前端，切换不改配置结构 |

### 12.5 风险与坑

| 风险 | 说明 | 应对 |
| --- | --- | --- |
| **XWayland 应用** | X11 应用不认 `text-input-v3`，Wayland IME 对其无效，需要 XIM 桥 | 优先支持原生 Wayland 应用；X11 应用回退 fcitx5，或后续做 XIM |
| **工具包差异** | GTK3 / Qt5 / Electron 对 text-input-v3 支持不一，部分需 `GTK_IM_MODULE=wayland` | 实测矩阵 + `yl doctor` 提示 |
| **候选窗定位** | 依赖合成器摆放 popup surface；niri 实现若有偏差，候选窗会飘 | 以 `text_input_rectangle` 为准，兜底固定在光标下方 |
| **与 fcitx5 冲突** | 同一 seat 只能一个 IME 持有 keyboard grab；本机已装 fcitx5 且 `GTK/QT/SDL_IM_MODULE=fcitx` | 启用 `yl-ime` 时停用 fcitx5 并清空这些环境变量，由 `yl doctor` 检测冲突 |
| **词库质量** | 内置词库质量决定「好用」与否，调优是长期工作 | 先内置常用词，用户词典持久化补足；不承诺整句智能 |
| **输入法切换** | Wayland 无全局快捷键；未激活 IME 的应用无法切换 | 与 fcitx5 行为一致，接受该限制 |
| **内存预算** | 词库常驻内存 | 目标 ≤ 60 MB；词典按需 mmap 或分片加载 |

### 12.6 结论

- 可以做，但**难度集中在引擎，不在协议**。
- 建议先做 **M-IME-1 + M-IME-2**（协议前端 + 轻量拼音），预期 4–8 周达到「日常够用」；不建议一步到位做完整引擎。
- 若目标是「立刻改善手感」，方案 D（美化 fcitx5）成本最低，但只能治标。
- 输入法与界面打磨可并行：`yl-ime` 的候选窗直接复用 P0 阶段产出的 `chrome` 与令牌，无需另建一套视觉。

> 下一步：按第 11 节从 **P0-A 令牌补全 + P0-B 窗口外壳** 同批开工，一次性解决「所有窗口没有统一标题栏与关闭按钮」的问题。