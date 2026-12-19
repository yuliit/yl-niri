# yl-niri 桌面方案规划（全自研 Rust 版）

> 目标：在 Arch Linux 上，以 **niri** 为窗口管理器，构建一套 **全部自研、全 Rust、低内存、Material 3 风格、单配置源、可一键部署** 的桌面环境。
>
> 参考项目：`GAMUT-main`（C17 + GTK4 的 Material Shell）。保留其设计精髓（动态取色、WCAG 对比度守护、岛屿式胶囊顶栏、单一配置真相源、懒加载与内存纪律），实现栈全部换成 Rust 自研。

---

## 0. 设计原则

| 原则 | 落地手段 |
| --- | --- |
| 全自研 | 除 niri 与系统基础设施外，**所有桌面组件由本仓库的 Rust 二进制提供** |
| 单一真相源 | 用户只改 `~/.config/yl-niri/config.toml`，其余配置由 `yl render` 生成 |
| 生成物只写不读 | `generated/` 带 `# DO NOT EDIT` 头，原子覆盖 |
| 分层可测 | `yl-core` 无 IO、无 GUI、无 Wayland，可完整单元测试 |
| 进程收敛 | 常驻进程仅 3 个（`yld` / `yl-bar` / `yl-notify`），其余按需拉起 |
| 热重载优先 | niri `load-config-file` + 自研组件走 IPC 重绘，不重启会话 |
| 失败可降级 | `yl doctor` 逐项探测，缺失即降级并给出安装提示 |

---

## 1. 组件选型：全部自研

### 1.1 自研矩阵

| 角色 | 外部方案（不再使用） | **yl-niri 自研二进制** | 实现要点 | 难度 |
| --- | --- | --- | --- | --- |
| 合成器 | — | **niri**（保留，不自研） | 自研 Wayland 合成器需数万行，不可行也不必要 | D |
| 状态栏 + 任务栏 + 托盘 | ashell / Waybar | **yl-bar** | `yl-ui` 自研软件渲染 + `yl-wayland` layer-shell；`ext-workspace-v1`、`zwlr-foreign-toplevel`、`StatusNotifierWatcher` | B |
| 通知守护 | fnott / mako | **yl-notify** | `yl-dbus` 自研线格式实现 `org.freedesktop.Notifications` + layer-shell 窗口 | B |
| 启动器 / 日历 / 快捷设置 / 剪贴板 UI | yofi / fuzzel / GTK4 应用 | **yl-panel** | 单个二进制、四个视图（`launcher` / `calendar` / `quick` / `clipboard`）：layer-shell 浮层 + 键盘抓取 + `.desktop` 解析 + 模糊匹配，关闭即销毁表面、按需懒建 | B |
| 壁纸守护 / 剪贴板历史 / 空闲管理 / 色温 | swww / clipcat / swayidle / wlsunset | **yld** | 同一常驻守护的四个内嵌服务：BACKGROUND 层 + `wl_shm` 壁纸、`ext-data-control-v1` 历史、`ext-idle-notify-v1` 空闲、`zwlr_gamma_control_v1` 16-bit LUT | A |
| 终端 | alacritty / foot | **yl-term** | `alacritty_terminal` + `vte` + `portable-pty` + `cosmic-text` + `softbuffer` | C |
| 锁屏 | waylock / swaylock | **yl-lock** | `ext-session-lock-v1` + `pam` crate | C |
| 文件资源管理器 | Nautilus / Dolphin / Finder | **yl-files** | 参考 Finder：分栏 / 图标 / 列表三视图 + 面包屑 + 标签页 + 空格 Quick Look + 拖放 + 异步缩略图 LRU + `inotify` 目录监听 | C |
| 系统设置 | GNOME 设置 / macOS 系统设置 | **yl-settings** | 参考 macOS：左侧分类侧栏 + 右侧卡片分组；**是 `config.toml` 的图形前端**，改动即时生效，不引入第二配置源 | B |
| 音乐播放器 | mpd + rmpc / foobar2000 | **yl-music** | `symphonia` 解码 + `cpal` 输出 + 自研 FFT 频谱 + 内嵌封面取色；暴露 `org.mpris.MediaPlayer2` | C |
| 视频播放器 | mpv / celluloid | **yl-video** | `ffmpeg`（libav*）解码 + `xdg_toplevel` 窗口 + `wl_shm` 逐帧上屏 + 自研 SRT 字幕 | C |
| 图片查看器 | GIMP / Krita | **yl-pic** | 浏览为主：缩放 / 平移 / 适应窗口；附裁剪与非破坏性调整，`yl-core::png` 解码与导出 | C |
| 录屏 | wf-recorder / gpu-screen-recorder | **yl-record** | 门户 ScreenCast + `PipeWire` 抓帧（回落 `wlr-screencopy`），`libavcodec` 编码为 mp4/webm，自研录制条与暂停 | C |
| 文本编辑器 | VS Code / Kate | **yl-note** | 自研 rope + 增量语法高亮 + 多光标 + 分栏 + 命令面板 + 文件树 | C |
| 一次性动作：截图 / 亮度 / 取色 / 图标工厂 | grim + slurp / brightnessctl / — | **yl** | 子命令集合：`zwlr_screencopy_v1` 区域选择、直读 sysfs `/sys/class/backlight`、GAMUT 12 色相桶采样 + WCAG 校准、`image` + `resvg` 4× SSAA | A–B |

**难度图例**：A = 1–3 天；B = 1–2 周；C = 3–6 周；D = 不建议。

**合并原则**：表中一行对应一个自研二进制，同一二进制承担的多项能力合并为一行、在「实现要点」列里用分号列出。合并依据是生命周期与输入模型：浮层类功能（启动器 / 日历 / 快捷设置 / 剪贴板 UI）共享「居中浮出、独占键盘、关闭即销毁表面」，因此都归 `yl-panel`，由 `yl panel <view>` 唤起；常驻类功能（壁纸 / 剪贴板采集 / 空闲 / 色温）共享「随会话常驻」，因此都归 `yld`；一次性动作（截图 / 亮度 / 取色 / 图标工厂）不常驻，都归 `yl` 子命令。生命周期不同的组件一律不合并，例如 `yl-notify` 必须在开机到关机全程在线，不能并进按需拉起的 `yl-panel`；`yl-files` / `yl-settings` 是普通 `xdg_toplevel` 窗口（可多开、可平铺、带装饰），与浮层的输入模型不同，也各自独立成二进制。

### 1.2 唯一保留的外部依赖

| 类别 | 组件 | 说明 |
| --- | --- | --- |
| 合成器 | `niri` | 自研合成器不现实；niri 本身即 Rust |
| 系统基础设施 | `pipewire` + `wireplumber` | 音频服务端，全发行版标准 |
| | `pipewire` 客户端库（`libpipewire-0.3`） | `yl-record` 经门户 ScreenCast 拿到的帧流 |
| | `ffmpeg`（libavcodec / libavformat / libswscale） | `yl-video` 解码、`yl-record` 编码后端，全发行版标准包 |
| | `NetworkManager` | Arch 安装时已部署，`yl` 通过 `nmcli` 或 D-Bus 驱动 |
| | `xdg-desktop-portal-gtk` / `-gnome` | niri 屏幕共享与文件门户必需 |
| | `polkit` + `polkit-gnome` | 系统授权代理 |
| | `gnome-keyring` | 应用凭据存储 |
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
| 截图（内置 UI + 保存） | ✅ 自带 | `yl shot` 仍自研（区域选择 / 取色 / 标注），但保留 niri 内置截图作为兜底 |
| 锁屏界面 | ❌ 只有 `ext-session-lock-v1` 协议 | 自研 `yl-lock` |
| **文件资源管理器** | ❌ **不自带** | **自研 `yl-files`**（见 §1.1） |
| **系统设置界面** | ❌ **不自带**（niri 只有 KDL 配置文件） | **自研 `yl-settings`**，作为 `config.toml` 的图形前端 |
| 启动器 / 状态栏 / 通知 / 剪贴板 UI | ❌ 不自带 | `yl-panel` / `yl-bar` / `yl-notify` / `yld` |
| 背景模糊（毛玻璃） | ❌ 当前不提供（见 `niri.kdl` 里的注释） | 自研兜底：打开瞬间抓一次背景区域做降采样 + 高斯，缓存成贴图；不支持时降级为实色 + 高光渐变 |
| 屏幕共享 / 录屏 | ❌ 只有门户协议 | 自研 `yl-record` |

> 结论：**文件资源管理器与系统设置都必须自研**，niri 一个都不提供。两者都不是浮层，不能并进 `yl-panel`，各自独立成二进制。

---

## 2. 项目结构

```
yl-niri/
├── Cargo.toml                    # workspace 根
├── rust-toolchain.toml
├── rustfmt.toml                  # max_width = 80，对齐 GAMUT 的列宽纪律
├── PLAN.md / README.md / LICENSE  # GPL-3.0-or-later
│
├── crates/
│   ├── yl-core/                  # 纯逻辑：无 IO / 无 GUI / 无 Wayland，可单测
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── color.rs          # RGB/HSL/HSV 转换、sRGB 线性化、hex
│   │       ├── contrast.rs       # WCAG 2.1 相对亮度、对比度、ensure_contrast
│   │       ├── palette.rs        # 12 色相桶采样 + 种子选取
│   │       ├── tonal.rs          # tone↔亮度、13 级色阶、TonalSet（6 条色阶）
│   │       ├── generated.rs      # 派生文件读取契约（与 render 同源）
│   │       ├── config.rs         # 配置模型、默认值、钳位、版本迁移
│   │       ├── theme.rs          # 深浅判定（dark/light/auto）
│   │       └── render/           # 模板渲染（纯函数，快照可测）
│   │           ├── mod.rs
│   │           ├── niri.rs       # → niri KDL 片段
│   │           ├── bar.rs        # → yl-bar 内嵌配置 / 可选 waybar JSONC
│   │           ├── waybar.rs     # → Waybar JSONC + CSS（逃生舱）
│   │           ├── term.rs       # → yl-term 配色 / 可选 alacritty TOML
│   │           └── notify.rs     # → yl-notify 配色
│   │
│   ├── yl-ipc/                   # Unix Socket 协议（yl / yld / yl-bar 共用）
│   │   └── src/lib.rs            # 消息枚举、长度前缀 JSON 编解码、路径约定
│   │
│   ├── yl-wayland/               # Wayland 公共层（layer-shell / shm / 协议绑定）
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── conn.rs           # 连接、registry、output 管理
│   │       ├── layer.rs          # layer-shell 表面封装
│   │       ├── shm.rs            # wl_shm 双缓冲池
│   │       ├── gamma.rs          # zwlr_gamma_control_v1 LUT 提交
│   │       ├── screencopy.rs     # zwlr_screencopy_v1
│   │       ├── idle.rs           # ext-idle-notify-v1
│   │       └── data_control.rs   # 剪贴板数据控制
│   │
│   ├── yl-ui/                    # 自研 Material 3 软件渲染层（无 GUI 框架依赖）
│   │   └── src/
│   │       ├── lib.rs            # Frame：画布 + 文本引擎 + 令牌 + 帧驱动（已实现）
│   │       ├── style.rs          # 由 yl-core::Palette 生成 M3 令牌（已实现）
│   │       ├── paint.rs          # Canvas 图元：圆角/渐变/环形/弧线 + 脏区追踪（已实现）
│   │       ├── text.rs           # ab_glyph 字形光栅 + 字形缓存 + 排版缓存（已实现）
│   │       ├── icon.rs           # 几何图元画图标，不依赖图标字体（已实现）
│   │       ├── config.rs         # 读 generated/ 派生配置（已实现）
│   │       ├── geom.rs           # Rect / Insets / Radii + union / to_pixels（已实现）
│   │       ├── motion.rs         # 弹簧 / 缓动 / 帧调度（已实现，见 §5.2）
│   │       ├── layer.rs          # 离屏图层缓存 + 预算淘汰 + 位移合成（已实现）
│   │       └── gpu/              # wgpu 后端，与软件档共用图元 API（待实现）
│   │
│   ├── yl-cli/                   # 二进制 yl（一次性 CLI）
│   │   └── src/
│   │       ├── main.rs           # clap 子命令
│   │       ├── cmd_init.rs
│   │       ├── cmd_render.rs
│   │       ├── cmd_theme.rs
│   │       ├── cmd_wall.rs
│   │       ├── cmd_doctor.rs
│   │       ├── cmd_lock.rs
│   │       ├── cmd_shot.rs
│   │       ├── cmd_night.rs
│   │       ├── cmd_brightness.rs
│   │       ├── cmd_record.rs     # yl record：拉起 / 开关录屏
│   │       ├── cmd_note.rs       # yl note：以 $EDITOR 身份打开编辑器
│   │       └── cmd_icon.rs
│   │
│   ├── yl-daemon/                # 二进制 yld（统一常驻守护）
│   │   └── src/
│   │       ├── main.rs
│   │       ├── watch.rs          # inotify 监听 config.toml / 壁纸目录
│   │       ├── pipeline.rs       # 防抖 → render → 通知重载
│   │       ├── reload.rs         # niri / yl-bar / yl-notify 重载派发
│   │       ├── socket.rs         # Unix Socket 服务端
│   │       ├── wall.rs           # 壁纸守护（BACKGROUND 层 + shm）
│   │       ├── idle.rs           # 空闲处理（替代 swayidle）
│   │       ├── clip.rs           # 剪贴板历史
│   │       ├── gamma.rs          # 色温
│   │       └── rotate.rs         # 定时换壁纸
│   │
│   ├── yl-bar/                   # 二进制 yl-bar（状态栏 + 任务栏 + 托盘）
│   ├── yl-notify/                # 二进制 yl-notify（通知守护）
│   ├── yl-panel/                 # 二进制 yl-panel（启动器/日历/快捷设置/剪贴板）
│   ├── yl-term/                  # 二进制 yl-term（终端）
│   ├── yl-lock/                  # 二进制 yl-lock（锁屏）
│   ├── yl-music/                 # 二进制 yl-music（音乐播放器）
│   │   └── src/
│   │       ├── main.rs
│   │       ├── player.rs         # 播放队列 / 循环 / 随机
│   │       ├── decode.rs         # symphonia 解码 + cpal 输出
│   │       ├── meta.rs           # 标签与内嵌封面解析
│   │       ├── spectrum.rs       # 自研 radix-2 FFT 频谱
│   │       ├── mpris.rs          # org.mpris.MediaPlayer2 服务端（yl-dbus）
│   │       └── view.rs           # 唱片 / 频谱 / 列表三种视图
│   ├── yl-video/                 # 二进制 yl-video（视频播放器）
│   │   └── src/
│   │       ├── main.rs
│   │       ├── demux.rs          # libavformat 打开与流选择
│   │       ├── decode.rs         # 视频帧 → RGB，音频 → 重采样
│   │       ├── present.rs        # 帧节拍对齐 + shm 上屏
│   │       ├── subtitle.rs       # SRT / ASS 文本子集解析
│   │       └── control.rs        # 播放条 / 手势 / 快捷键
│   ├── yl-pic/                   # 二进制 yl-pic（图片查看器）
│   │   └── src/
│   │       ├── main.rs
│   │       ├── doc.rs            # 源图 + 非破坏性调整 + 撤销栈
│   │       ├── adjust.rs         # 亮度 / 对比度 / 饱和度 / 灰度 / 反色
│   │       ├── layout.rs         # 工具栏 / 画布 / 调整面板几何
│   │       ├── paint.rs          # 棋盘格画布 / 裁剪框 / 滑块
│   │       └── app.rs            # 缩放 / 平移 / 裁剪交互（仅 unix）
│   ├── yl-record/                # 二进制 yl-record（录屏）
│   │   └── src/
│   │       ├── main.rs
│   │       ├── portal.rs         # 门户 ScreenCast 会话（D-Bus，走 yl-dbus）
│   │       ├── capture.rs        # PipeWire 帧流 / wlr-screencopy 回落
│   │       ├── encode.rs         # libavcodec 编码 + 封装
│   │       ├── audio.rs          # 系统音频 / 麦克风混流
│   │       └── hud.rs            # 录制计时条 / 暂停 / 区域框选
│   ├── yl-note/                  # 二进制 yl-note（文本编辑器）
│   │   └── src/
│   │       ├── main.rs
│   │       ├── rope.rs           # 自研 rope：分块 + 行索引
│   │       ├── buffer.rs         # 编辑操作 / 撤销栈 / 多光标
│   │       ├── syntax.rs         # 增量语法高亮（树式状态机）
│   │       ├── view.rs           # 分栏 / minimap / 行号 / 折行
│   │       ├── search.rs         # 查找替换 / 正则子集
│   │       └── tree.rs           # 文件树 / 命令面板 / 会话恢复
│   │
│   ├── yl-files/                 # 二进制 yl-files（文件资源管理器）
│   │   └── src/
│   │       ├── main.rs
│   │       ├── browse.rs         # 目录模型 / 排序 / 过滤 / 隐藏文件
│   │       ├── watch.rs          # inotify 目录监听 + 增量刷新
│   │       ├── thumb.rs          # 异步缩略图队列 + LRU 上限
│   │       ├── views.rs          # 分栏（Finder）/ 图标网格 / 列表 三视图
│   │       ├── preview.rs        # 空格 Quick Look：图片/文本/音视频复用其他组件能力
│   │       ├── ops.rs            # 复制/移动/重命名/回收站，后台线程 + 进度
│   │       └── dnd.rs            # 拖放（wl_data_device + 内部拖拽状态机）
│   │
│   └── yl-settings/              # 二进制 yl-settings（系统设置）
│       └── src/
│           ├── main.rs
│           ├── pages.rs          # 分类页注册表：外观/壁纸/显示器/光标/顶栏/输入/终端/通知/媒体/录屏/电源/关于
│           ├── fields.rs         # 卡片式控件：开关 / 滑块 / 下拉 / 颜色 / 路径选择
│           ├── apply.rs          # 写回 config.toml → 调 yl render → IPC Reload
│           └── about.rs          # 版本 / 内存占用 / 组件运行状态（读 yl doctor）
│
├── templates/                    # 模板独立于代码，改样式不必重编译
│   ├── niri.kdl.j2
│   ├── yl-bar.toml.j2
│   ├── yl-term.toml.j2
│   ├── yl-notify.toml.j2
│   ├── yl-music.toml.j2
│   ├── yl-video.toml.j2
│   ├── yl-pic.toml.j2
│   ├── yl-record.toml.j2
│   ├── yl-note.toml.j2
│   ├── yl-files.toml.j2
│   ├── yl-settings.toml.j2
│   ├── waybar.jsonc.j2           # 可选后端
│   └── waybar.css.j2             # 可选后端
│
├── assets/  (fonts / wallpapers / icons)
├── scripts/ (install.sh / uninstall.sh / bootstrap-arch.sh)
├── systemd/user/
│   ├── yld.service
│   ├── yl-bar.service
│   └── yl-notify.service
├── docs/    (ARCHITECTURE.md / CONFIG.md / KEYBINDS.md)
└── tests/   (integration.rs：render 产物快照测试)
```

**目录约定**：上面画的是逻辑分组。当前仓库把各 crate **平铺在仓库根目录**（`yl-core/`、`yl-ui/`、`yl-bar/` …），`Cargo.toml` 的 `members` 以实际路径为准；`crates/` 只是规划期的分组表达，迁移与否不影响构建。

**分层理由**

- `yl-core` 无 IO / 无 Wayland，能像 GAMUT 的 `CORE_SRCS` 一样被完整单测。
- `yl-wayland` 收拢全部协议样板代码（layer-shell 与 `xdg_toplevel`），全部组件复用。
- `yl-dbus` 收拢线格式与总线连接，通知、托盘、录屏门户、MPRIS 共用一份实现。
- `yl-ui` 收拢 Material 3 视觉语言与渲染后端（软件 / `wgpu` 两档），保证状态栏、面板、通知、锁屏、播放器、编辑器、文件管理器、设置观感一致。
- `templates/` 与代码分离，用户改样式无需重新编译。

---

## 3. 配置统一方案

### 3.1 目录布局

```
~/.config/
├── niri/
│   └── config.kdl                # 首次由 install.sh 生成，末尾 include
├── yl-niri/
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
├── yl-niri/clip/history.db       # 剪贴板历史
└── ...
```

### 3.2 接入方式

自研组件直接读取 `generated/`，天然统一：

| 组件 | 读取方式 | 重载 |
| --- | --- | --- |
| niri | `config.kdl` 末尾 `include "yl-niri/generated/niri.kdl"` | `niri msg action load-config-file` |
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
margin_top = 8
margin_side = 12
island_radius = 20
chip_radius = 14
bar_alpha = 0.78
chip_alpha = 0.86
font = "Inter"
font_size = 13
clock_seconds = false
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
view = "columns"         # columns（Finder 分栏）| grid | list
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

**校验规则**（`yl-core::config`，仿 GAMUT 的 `ms_config_clamp`）：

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

**防回环**：`yld` 记录自身写入时间戳，忽略 `generated/` 的 inotify 事件（仿 GAMUT 的 `last_self_save_us`）。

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

**与 GAMUT 的算法对齐点**：

- 采样超参：`SAMPLE=64`、`BINS=12`、`MIN_SAT=0.25`、`MIN_VAL=0.20`、`WCAG_MIN=4.5`。
- 表面色继承种子色相（不取死黑/死白）；深色表面取 tone `6/10/12/17/22`，浅色 `98/96/94/92/90`。
- `ensure_contrast` 的 24 步 ±0.04 明度迭代与纯白/纯黑回退。

---

## 5. 自研组件的技术栈

| 组件 | 关键 crate | 说明 |
| --- | --- | --- |
| 全部 Wayland | `wayland-client`、`wayland-protocols`、`wayland-protocols-wlr` | 协议绑定 |
| **渲染（浮层档）** | `yl-ui` 自研 `Canvas` + `ab_glyph` | 纯软件光栅化 + `wl_shm`，已实现；零 GPU 驱动依赖，小表面最省内存 |
| **渲染（窗口档）** | `wgpu`（Vulkan 后端）+ `yl-ui` 同一套图元 API | 全屏窗口走 GPU 四边形批处理；字体仍由 `ab_glyph` 光栅化进字形图集 |
| **动画** | `yl-ui::motion`（自研，无 crate） | 弹簧 / 阻尼 / 缓动 + 120 Hz 单调时钟 + 脏区调度，见 §5.2 |
| yl-bar / yl-panel / yl-notify | `yl-ui` + `yl-wayland` | Material 风格 UI，自研软件渲染，增量重绘 |
| 终端 yl-term | `alacritty_terminal`、`vte`、`portable-pty`、`cosmic-text`、`softbuffer` | 复用 alacritty 的终端内核，**无需自写 VT 解析** |
| 锁屏 yl-lock | `ext-session-lock` 协议、`pam` | PAM 认证 |
| 文件管理器 yl-files | `image`（缩略图）、`notify`（inotify） | 三视图与虚拟滚动自研；Quick Look 复用各组件预览能力 |
| 系统设置 yl-settings | `toml_edit`（保注释写回） | 卡片式控件自研；写回 `config.toml` 后调 `yl render` |
| 音乐 yl-music | `symphonia`、`cpal` | 解码与输出；频谱 / 封面 / MPRIS 全部自研 |
| 视频 yl-video | `ffmpeg-next`（libav*）、`cpal` | 系统库解码；上屏、字幕、播放条自研 |
| 图片 yl-pic | `yl-core::png` | 解码与导出复用 `yl-core`；缩放 / 裁剪 / 调整全自研 |
| 录屏 yl-record | `pipewire-rs`、`ffmpeg-next` | 抓帧与编码用系统库；HUD、区域框选、混流调度自研 |
| 文本 yl-note | `cosmic-text`（`yl-ui` 已有文本引擎） | 只借字形整形；rope、高亮、多光标、查找自研 |
| 窗口（播放器 / 编辑器 / 文件管理器 / 设置） | `xdg_shell`（`yl-wayland` 扩展） | 普通 toplevel 窗口 + 客户端装饰 |
| 壁纸 / Gamma / 截图 | `wayland-client` + `memfd`（`rustix`） | 16-bit LUT、shm 双缓冲 |
| 通知 | `yl-dbus`（自研零依赖线格式） | D-Bus 服务端 |
| 托盘 | `yl-dbus` + `StatusNotifierWatcher` | D-Bus 宿主 |
| 剪贴板 | `ext-data-control-v1` + `rusqlite` | 历史持久化 |
| 配置 | `serde` + `toml` | 强类型 + 默认值 + 钳位 |
| 模板 | `minijinja` | KDL/TOML 渲染 |
| 图像 | `image`、`resvg`、`fast_image_resize` | 解码、缩放、图标矢量化 |
| 异步 | `tokio`（仅 yld） | 事件循环；其余组件用线程 + mpsc |
| 文件监听 | `notify` | inotify |
| 音频输出 | `cpal` | ALSA / PipeWire 后端 |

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
- **窗口档（GPU）**：`yl-files` / `yl-settings` / `yl-pic` / `yl-video` / `yl-note` / `yl-music`。`wgpu` + Vulkan，把圆角、阴影、渐变、模糊全部变成 shader 里的 SDF / 高斯，CPU 只提交四边形与字形图集条目。1440p 全屏一帧 ≈ 0.3–0.6 ms。

**四条硬约束**（无论哪档都要遵守）：

1. **脏矩形**：`Canvas` 记录本次绘制实际触碰的包围盒（`damage()` / `take_damage()` / `add_damage()` 已实现），`commit_frame` 只对脏区打 damage，静止时完全不提交。全屏重画只发生在尺寸变化或整页切换。
2. **图层缓存**：底板（背景、卡片、静态文字）光栅化一次存成像素层，动画期间只重画变化的层（高亮条、滑块、频谱）。列表滚动时复用离屏层做位移拷贝（`LayerCache` 已实现，带字节预算与 LRU 淘汰，`Canvas::draw_layer` 做带偏移合成）。
3. **字形图集**：`TextEngine` 的 `ab_glyph` 字形缓存已在位，布局结果也缓存（`layout(text, size, mono)` → 逐字前进宽度 + 总宽，默认 512 条上限，`measure` / `draw` 都走它）。
4. **不透明优先**：能不透明就不透明。半透明表面要合成器做混合，`wl_shm` 格式也从 XRGB 降级到 ARGB，带宽翻倍。

**毛玻璃的取舍**：niri 不提供背景模糊（`niri.kdl` 里已有注释说明）。自研做法是打开浮层时用 `ext-image-copy-capture`（回落 `wlr-screencopy`）抓一次浮层背后的区域，降到 1/4 尺寸做三次 box blur，再放大成贴图缓存。一次成本约 3–6 ms，只在打开瞬间付一次。**不做实时模糊**：每帧重新抓屏 + 模糊会直接吃掉整个帧预算。浮层关闭后释放贴图，不常驻内存。

### 5.2 动画模型：时间戳驱动，不是定时重绘

动画全部由 `yl-ui::motion` 统一管理（已实现，见 `yl-ui/src/motion.rs`），三个原语：

- `Spring { stiffness, damping }`：面板浮出、通知进出、磁贴按压回弹。按阻尼比判断是否回弹（`damping < 1` 有轻微过冲，`= 1` 临界阻尼无过冲）。积分用半隐式欧拉 + 1/240 s 子步长，大 `dt` 自动钳位到 1/15 s，切回窗口时不会一帧吃掉整段动画。
- `Tween { duration, easing }`：颜色 lerp、透明度淡入淡出、进度条推进。缓动五条曲线：`Linear` / `EaseOutCubic` / `EaseOutExpo` / `Emphasized`(cubic-bezier(.2,0,0,1)) / `EmphasizedDecelerate`，够用且可预测。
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
| `yl-panel` 打开 | 缩放 0.96 → 1.0 + 淡入 + 上移 8 px | Spring | stiffness 320, damping 0.82 |
| `yl-panel` 关闭 | 反向，且更快 | Tween decelerate | 120 ms |
| `yl-panel` 视图切换 | 内容交叉淡入 + 高度弹簧 | Tween + Spring | 160 ms / 260 |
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
| `yl-music` 封面切换 | 交叉淡入 + 轻微缩放 | Tween | 300 ms |
| `yl-video` OSD | 鼠标静止 2 s 淡出，移动淡入 | Tween | 200 ms |
| `yl-record` 计时条 | 红点呼吸 + 计时数字无动画 | Tween | 1 s 周期 |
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
   - 冲突文件备份到 ~/.config/yl-niri/backup-<时间戳>/
   - yl render 生成全部派生配置
6. 启用 systemd user units
   systemctl --user enable --now yld.service yl-bar.service yl-notify.service
7. 自检：yl doctor 输出 ✔/✘ 表格
8. 提示注销后在显示管理器选择 "niri"
```

### 6.2 `scripts/uninstall.sh`

- 停用并移除 systemd user units
- 删除 `~/.local/bin` 下的 yl 系列二进制
- 保留 `~/.config/yl-niri/`；`--purge` 时一并删除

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
| **M8** | `yl-panel`（启动器 / 日历 / 快捷设置 / 剪贴板 UI） | 懒加载，空闲回收 |
| **M9** | `yl-term` | 内存 ≤ 45 MB/窗口，ANSI 兼容性通过 vttest 主要项 |
| **M10** | `yl-lock` | `ext-session-lock` 生效，PAM 认证通过 |
| **M11** | 打磨：图标工厂、缩略图、多显示器 DPI、动画曲线 | 全开关可用 |
| **M11.5** | `yl-ui::motion` + 脏矩形 + 图层缓存 + 字形布局缓存 | 面板浮出 120 Hz 不掉帧；静止时 CPU ≈ 0%；`motion.reduce_motion` 生效（四项基础件均已落地：`motion.rs` / `Canvas` 脏区 / `LayerCache` / `TextEngine::layout`，待接入 `yl-panel` 实测） |
| **M12** | `yl-wayland` 增补 `xdg_toplevel`（普通窗口 + 客户端装饰） | 播放器 / 编辑器能作为普通窗口打开 |
| **M12.5** | `yl-ui` 增补 `wgpu` 后端（与软件档共用图元 API） | 1440p 窗口动画 120 Hz 稳定；软件档仍可强制回退 |
| **M13** | `yl-music`：解码输出、曲库、封面取色、FFT 频谱、MPRIS | 无缝切歌；`playerctl` 可控制；封面换色即时生效 |
| **M14** | `yl-video`：libav 解码、帧节拍上屏、字幕、播放条 | 1080p60 不掉帧；拖进度条 < 200 ms 响应 |
| **M15** | `yl-pic`：缩放 / 平移 / 适应窗口 / 裁剪 / 调整 / 导出 | 2000 万像素图浏览不卡顿；导出与原图色彩一致 |
| **M16** | `yl-record`：门户 ScreenCast、PipeWire 抓帧、编码、HUD | 1080p60 录 10 分钟不丢帧；暂停 / 续录时间轴连续 |
| **M17** | `yl-note`：rope、增量高亮、多光标、查找、分栏 | 100 MB 日志打开 < 1 s；输入延迟 < 16 ms |
| **M18** | `yl-files`：三视图、缩略图、Quick Look、拖放、标签页 | 1 万文件目录首屏 < 300 ms；缩略图不阻塞滚动 |
| **M19** | `yl-settings`：分类页（外观/壁纸/显示器/光标/顶栏/输入/终端/通知/媒体/录屏/电源/关于）、卡片控件、即时应用 | 改任意项 300 ms 内全桌面生效；不产生第二配置源 |
| **M20+** | 动态壁纸：已明确不做视频壁纸（常驻解码会吃掉一个核与显存带宽），只保留静态轮播 | 不阻塞前序阶段 |
| **M21** | 界面打磨：`yl-ui` 令牌 + `chrome` 窗口外壳 + 真投影 + 控件全量迁移（第 11 节） | 12 个组件视觉同源；所有窗口都有统一标题栏与关闭按钮 |
| **M22（暂定）** | `yl-ime`：协议前端（input-method-v2 + 候选窗）+ 轻量拼音引擎（第 12 节） | **暂缓，不排期**。待 M21 界面打磨完成后再评估 |

> 顺序原则：**先能进桌面（M3），再逐步替换**。这样每个里程碑都在真机上可验证。

> M19 的命令行等价实现已先行落地：`yl display list|set|scale|hdr`、`yl cursor list|set|size`、
> `yl wall auto|interval|order`。图形界面后续复用同一套校验与 `toml_patch` 写回逻辑，
> 只是把「命令行参数」换成「控件值」，不新增第二条配置路径。

---

## 8. 自研的代价（务必了解）

| 取舍点 | 现实情况 | 应对 |
| --- | --- | --- |
| **终端工作量最大** | 完整终端需处理 PTY、VT 转义、字形整形、选择/超链接/回看 | 复用 `alacritty_terminal` + `vte`，只自写前端与渲染；M9 排后 |
| **锁屏涉及安全** | 认证失败可能锁死会话 | 复用 PAM，先做最小可用，严格测试；保留 `yl doctor` 一键回退 |
| **托盘协议繁杂** | StatusNotifier 生态碎片化 | 先支持图标 + 左键激活 + 右键菜单，渐进补全 |
| **壁纸显存/内存** | 4K 双缓冲约 63 MB，1080p 约 16 MB | 静态壁纸用单缓冲；过渡动画期间才开双缓冲 |
| **组件多了会互相拖累** | 自研组件 bug 影响面更大 | `yl-core` 全单测 + 集成快照测试 + 每组件独立进程隔离 |
| **视频解码无法自研** | 自写 H.264/HEVC 解码器不现实，且硬解涉及 VA-API 生态 | 解码交给系统 `ffmpeg`，只自研解复用之后的调度、上屏、字幕与交互 |
| **录屏依赖门户** | ScreenCast 需要 `xdg-desktop-portal` 与 PipeWire，权限由用户确认 | 无门户时回落 `wlr-screencopy`；编码失败保留原始帧序列便于重试 |
| **播放器内存峰值高** | 视频 4K 单帧 24 MB，多帧缓冲与缩放会翻倍 | 帧池按显示器尺寸复用；缩放只在尺寸变化时重建 |
| **图像编辑器撤销栈** | 每步操作整图快照会爆内存 | 调整走非破坏性参数栈，只有画笔类操作存增量瓦片 |
| **软件渲染的帧预算** | 1080p 全屏纯软件逐像素混合要 15–22 ms，动画必掉帧 | 分两档：浮层继续软件（省内存），全屏窗口走 `wgpu`；配合脏矩形与图层缓存 |
| **动画容易变成「定时重绘」** | 每 tick 无条件重画会让常驻组件空转耗电 | 动画用「状态 + 时间戳」驱动，`is_settled()` 后停止请求帧，静止时 CPU ≈ 0% |
| **显示模式不由客户端决定** | Wayland 客户端无权切分辨率/刷新率/HDR，只有合成器能 | `yl-settings` 只做 niri `output` 段的图形前端：写 `config.toml` → 重渲染 niri.kdl → 让 niri 重载 |
| **HDR 与 VRR 依赖 niri 版本** | `hdr` 需要 color-management 支持，写错键名会让 niri 拒绝加载配置 | 默认 `"auto"` 不写该键；显式 `"on"` 前先由 `yl doctor` 探测能力并提示 |
| **视频壁纸持续解码** | 4K 视频壁纸常年占 1 个核 + 显存带宽，笔记本上续航直接崩 | **不做**。只保留静态轮播，用 `transition` 做淡入淡出 |
| **毛玻璃不能实时做** | niri 不提供背景模糊，自研实时抓屏 + 高斯会吃满帧预算 | 只在浮层打开瞬间抓一次背景并降采样缓存；不支持时降级为实色 + 高光渐变 |
| **文件管理器缩略图** | 大目录一次性生成缩略图会瞬间吃光内存 | 异步队列 + LRU（`thumb_limit = 256`）+ 最长边降采样（`thumb_max_px = 512`）；只渲染可见项 |
| **文件管理器与设置不是浮层** | 它们是可平铺、可多开的普通窗口，与面板输入模型不同 | 各自独立成二进制，不并入 `yl-panel` |
| **设置界面会引入第二配置源** | GUI 写自己的配置文件会导致 `config.toml` 失效 | 设置界面只是 `config.toml` 的前端：`toml_edit` 保注释写回 → `yl render` → IPC Reload |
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
6. `yl doctor --mem` 打印各组件实际 RSS 与本表目标的对比，超预算算缺陷。

**实测（本机 2026-12，优化后静止 RSS）**：`yl-bar` ≈ 7 MB、`yl-notify` ≈ 6.5 MB、`yl-panel` ≈ 7 MB、`yl-settings` / `yl-monitor` / `yl-term` ≈ 21–27 MB（含窗口像素缓冲），全部远低于上表目标；优化前同口径为 180–380 MB。静止 CPU 为 0（10 秒内 0 tick）。

对比：原 GTK4 方案约 250–400 MB，原第三方 Rust 方案约 260 MB。

---

## 10. 已确认的决策

1. **全 Rust、全自研**：除 niri 与系统基础设施，桌面组件全部由本仓库提供。✔
2. **壁纸自研**：由 `yld` 内嵌承担，按屏 BACKGROUND 层 + `wl_shm`。✔
3. **状态栏自研**：`yl-bar`，`yl-ui` 自研软件渲染 + `yl-wayland` layer-shell，还原 GAMUT 三岛胶囊。✔
4. **终端自研**：`yl-term`，复用 `alacritty_terminal` 内核，目标 ≤ 45 MB/窗口（优化方案后续处理）。✔
5. **可选外部后端**：保留 Waybar / alacritty 模板，`backend` 字段切换，默认不启用。✔
6. **只支持 Linux**：目标平台是 niri + Wayland，代码里不保留 Windows / macOS 分支与占位实现。✔
7. **音乐播放器自研**：`yl-music`，`symphonia` + `cpal`，频谱与封面取色自研，暴露 MPRIS。✔
8. **视频播放器自研**：`yl-video`，仅解码交给系统 `ffmpeg`，上屏与交互自研。✔
9. **图片查看器自研**：`yl-pic`，缩放 / 裁剪 / 调整全自研，编解码复用 `yl-core::png`。✔
10. **录屏自研**：`yl-record`，门户 ScreenCast + PipeWire 抓帧，仅编码交给系统 `ffmpeg`。✔
11. **文本编辑器自研**：`yl-note`，自研 rope 与增量高亮，复用 `yl-ui` 文本引擎整形。✔
12. **文件资源管理器自研**：`yl-files`（niri 不自带），参考 Finder 的分栏 / 图标 / 列表三视图 + 空格 Quick Look + 标签页 + 拖放。✔
13. **系统设置自研**：`yl-settings`（niri 不自带），参考 macOS 系统设置的侧栏 + 卡片布局，仅作为 `config.toml` 的图形前端。✔
14. **渲染分两档**：浮层走自研软件光栅 + `wl_shm`（省内存、零 GPU 依赖），全屏窗口走 `wgpu`（保帧率），共用同一套图元 API。✔
15. **动画统一模型**：`yl-ui::motion` 用「状态 + 时间戳」驱动弹簧 / 缓动，脏矩形增量提交，动画稳定后停止请求帧，静止时 CPU ≈ 0%。✔
16. **锁屏与终端优化**：暂缓，按现有方案落地后再单独处理。⏳
17. **电源管理兼容台式机与笔记本**：机型判断只看硬件能力（有电池或盖子开关即为笔记本），不看 DMI 型号名。`yl-bar` 直读 sysfs 显示电量，`yld` 统一管空闲 / 亮度 / 休眠 / 充电策略，台式机自动降级为「永不休眠」。解析集中在 `yl-core::power::sysfs`，状态栏与策略共用同一份。✔
18. **显示器设置只是 niri 的图形前端**：Wayland 客户端无权切换分辨率 / 刷新率 / HDR，`yl-settings` 与 `yl display` 只改 `config.toml` 的 `[[display.outputs]]`，由 niri 重载生效。HDR 用三态 `auto` / `on` / `off`，默认 `auto` 不写配置键。✔
19. **鼠标主题可换但由合成器选择**：光标主题名写进 `config.toml` 的 `[cursor]`，渲染成 niri 的 `environment` 段。`yl cursor list` 扫描 `~/.local/share/icons` 与 `/usr/share/icons`，只认带 `cursors/` 子目录的目录，避免把图标主题误当光标主题。✔
20. **静态壁纸轮播，不做视频壁纸**：轮播逻辑是纯函数（`yl-core::wallpaper`），随机模式保证不连续两张相同，空列表保留当前壁纸不清空。视频壁纸常驻解码会吃掉一个核与显存带宽，与「静止时 CPU ≈ 0」直接冲突，明确不做。✔
21. **配置写回不重排文件**：`yl-core::toml_patch` 只做行级最小改动，保留用户注释、空行与段落顺序，不引入 `toml_edit` 第三方依赖；新键插在对应段落内而非文件末尾。✔
22. **界面打磨分阶段推进**：先把 `yl-ui` 的令牌、窗口外壳、投影补齐，再逐组件迁移，最后做字体与主题预设。顺序见第 11 节。⏳
23. **输入法暂定，不阻塞主线**：协议前端 + 轻量拼音引擎方案已验证可行（本机 niri 26.04 支持 `zwp_input_method_v2`），但引擎词库调优周期长、XWayland 应用不兼容、与 fcitx5 冲突，**本轮不启动**。先保留现有 fcitx5，等界面打磨完成后再评估。详见第 12 节。⏸

---

## 11. 界面打磨计划（从「毛坯房」到精装）

> 现状：功能链路已打通，但视觉表现参差。本章把问题按根因归类，给出分阶段、可验收的打磨路线。所有改动都落在 `yl-ui`（纯绘制库），不新增常驻进程，不改变第 0 节的设计原则。

### 11.1 现状诊断

| 现象 | 证据 | 根因 |
| --- | --- | --- |
| 组件外观各自为政 | `yl_ui::widget` 已有 15 类控件，但只有 `yl-bar` / `yl-files` / `yl-lock` / `yl-notify` / `yl-settings` 调用；`yl-music` / `yl-video` / `yl-pic` / `yl-note` / `yl-term` / `yl-record` / `yl-panel` 全部手写矩形 | 控件库未强制收敛 |
| 浮层「贴」在背景上 | 全仓库无投影实现；`Tokens::elevated` 只是叠 5%~14% 主色 | 缺 elevation 令牌 |
| 每个窗口顶栏都不一样 | music 画 `layout.top`、video 画半透明 overlay、settings 画 header；关闭按钮只在 settings 里临时加 | 缺窗口外壳抽象 |
| 字号混乱 | `FONT_SIZE`：music 15 / note 14 / pic 13；`TITLE_SIZE`：files 14 / settings 20 | 缺排版刻度 |
| 字体全部回退 | 默认配置写 `Inter` + `JetBrainsMono Nerd Font`，本机 `fc-list` 只有 Nimbus / 思源黑体 / Adwaita，启动日志实际解析到 `NimbusSans-Regular.otf` | 默认字体不可靠，且缺探测 |
| 窗口尺寸写死 | `WIDTH/HEIGHT` 为常量（1000×640 / 1100×720 / 1280×720…） | 缺尺寸档位 |
| 动效基本未用 | `motion.rs` 的 Spring / Tween 仅零散使用 | 缺统一动效规范 |

### 11.2 目标与非目标

- 目标：12 个组件视觉同源（同一套排版、间距、圆角、投影、状态层）；每个窗口都有统一的标题栏与关闭方式（按钮 + Esc）；保持「静止时 CPU ≈ 0%」约束，动画不得退化为定时重绘。
- 非目标：不引入 GPU 依赖（软件光栅仍是默认档）；不追求复刻某个设计系统，只要求内部一致。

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
| P1 控件迁移 | 🚧 进行中 | `yl-files` 已改用 `TypeScale`；其余组件仍有个别手写矩形 |
| P2 动效 | ✅ 完成 | 通知卡片入场（滑入 + 淡入）、通知卡片退场（淡出 + 滑出）、启动器/日历/快捷设置/剪贴板面板入场淡入与退场淡出、全部 9 个独立窗口（面板 / 设置 / 文件 / 笔记 / 图片 / 音乐 / 视频 / 终端 / 录屏）的入场淡入、所有可交互控件的悬停 / 按下双曲线（`FeedbackSet`，含音乐播放器顶栏标签与关闭按钮）、键盘焦点环、侧栏 / 标签栏选中高亮滑动（`Slide`）、开关与快捷磁贴的启用进度（`ValueSet`）均已落地 |
| P3 字体与主题 | 🚧 进行中 | 字体家族链、`fc-match` 严格校验、`yl doctor` 字体项已完成；主题预设未开始 |
| P4 窗口能力 | ⬜ 未开始 | 尺寸档位与拖拽缩放未开始 |

### 11.4 令牌清单（草案）

| 令牌 | 取值 | 用途 |
| --- | --- | --- |
| `TypeScale` | display 32 / title 20 / subtitle 16 / body 14 / label 12 / caption 11 | 全部文字 |
| 行高 | 正文 = 字号 × 1.45；标题 = 字号 × 1.2 | 多行排版 |
| `Spacing` | 4 / 8 / 12 / 16 / 24 / 32 | 内边距、间隔 |
| `Radius` | 沿用 `Shape`（extra_small … full） | 保持 |
| `Elevation` | 0 无 / 1 2px / 2 4px / 3 8px / 4 12px / 5 16px 模糊半径 | 浮层、卡片、对话框 |
| `Motion` | 入场 180ms ease-out-cubic / hover 200ms / press 120ms / 切页 240ms | 统一手感 |

### 11.5 组件迁移清单

| 组件 | 当前 | 目标 |
| --- | --- | --- |
| `yl-settings` | 已接 `chrome` + widget | 剩余：控件全部换成 widget 原语 |
| `yl-files` | 已用 widget，标题栏手写 | 接 `chrome` |
| `yl-notify` | 已用 widget | 投影与入场动效已完成 |
| `yl-bar` | 已用 widget | 仅令牌替换 |
| `yl-lock` | 已用 widget | 仅令牌替换 |
| `yl-music` | 已接 `chrome` + widget | 顶栏标签 / 关闭按钮的悬停 / 按下双曲线、入场淡入已完成；剩余：个别手写矩形 |
| `yl-video` | 全手写 overlay | 接 `chrome`（沉浸时隐藏，hover 浮现） |
| `yl-pic` | 已用 widget 原语 | 剩余：工具栏手写矩形 |
| `yl-note` | 已用 widget 原语 | 剩余：工具栏手写矩形 |
| `yl-term` | 已接 `chrome` + 令牌 | 终端内容必须自绘，其余已收敛 |
| `yl-record` | 已用 widget 原语 | 剩余：状态 / 计时区手写 |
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