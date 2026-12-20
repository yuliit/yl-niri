//! `yl` —— yl-niri 桌面套件的统一命令入口。
//!
//! 所有组件共享同一份 `~/.config/yl-niri/config.toml`，本程序负责初始化、
//! 派生配置渲染、状态查询，以及把快捷键动作转成对守护/组件的调用。

mod cmd_config;
mod cmd_state;
mod cmd_sys;
mod support;

use clap::{Parser, Subcommand, ValueEnum};
use yl_ipc::{transport, Request};

#[derive(Parser)]
#[command(name = "yl", version, about = "yl-niri 桌面套件统一入口")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 生成默认配置与派生文件
    Init {
        /// 覆盖已存在的配置
        #[arg(long)]
        force: bool,
    },
    /// 重新渲染全部派生配置
    Render {
        /// 只打印不写盘
        #[arg(long)]
        dry_run: bool,
        /// 渲染后通知 yld 热重载组件
        #[arg(long)]
        reload: bool,
    },
    /// 打印当前色板
    Theme {
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
        /// 指定壁纸做临时取色
        #[arg(long)]
        wall: Option<String>,
        /// 打印 Material 3 的 13 级色阶调色板
        #[arg(long)]
        palette: bool,
        /// 切换主题预设并写回配置：auto / nord / catppuccin / gruvbox / m3
        #[arg(long, value_name = "NAME")]
        set: Option<String>,
    },
    /// 环境与配置自检
    Doctor,
    /// 壁纸管理
    Wall {
        #[command(subcommand)]
        action: WallAction,
    },
    /// 夜间色温
    Night {
        #[command(subcommand)]
        action: NightAction,
    },
    /// 鼠标指针主题与大小
    Cursor {
        #[command(subcommand)]
        action: CursorAction,
    },
    /// 显示器分辨率、刷新率与缩放
    Display {
        #[command(subcommand)]
        action: DisplayAction,
    },
    /// 扬声器音量与麦克风
    Audio {
        #[command(subcommand)]
        action: AudioAction,
    },
    /// 媒体播放控制
    Media {
        #[command(subcommand)]
        action: MediaAction,
    },
    /// 屏幕亮度
    Brightness {
        #[command(subcommand)]
        action: BrightAction,
    },
    /// 截图
    Shot {
        #[command(subcommand)]
        action: ShotAction,
    },
    /// 打开终端
    Term {
        /// 透传给 yl-term 的参数
        #[arg(trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// 唤起面板
    Panel {
        #[arg(value_enum, default_value = "launcher")]
        view: PanelView,
        /// 浮层右缘距屏幕右缘的距离；与 `--top`、`--screen` 同时给出才贴边
        #[arg(long)]
        right: Option<i32>,
        /// 改成左缘对齐：`--right` 记左缘距屏幕右缘的距离（开始菜单用）
        #[arg(long)]
        left: bool,
        /// 浮层上缘距屏幕顶缘的距离
        #[arg(long)]
        top: Option<i32>,
        /// 屏幕宽度，用来把浮层夹在屏幕内
        #[arg(long)]
        screen: Option<i32>,
    },
    /// 锁定屏幕
    Lock,
    /// 打开文件管理器
    Files {
        /// 起始目录，缺省为 `files.home`
        path: Option<String>,
    },
    /// 打开系统设置
    Settings,
    /// 打开任务管理器
    Monitor,
    /// 打开文本编辑器
    Note {
        /// 要编辑的文件，缺省为新缓冲区
        path: Option<String>,
    },
    /// 打开图片查看器
    Pic {
        /// 要查看的图片，缺省为空画布
        path: Option<String>,
    },
    /// 打开音乐播放器
    Music {
        /// 要播放的曲目，缺省为曲库
        path: Option<String>,
    },
    /// 打开视频播放器
    Video {
        /// 要播放的视频，缺省为空播放器
        path: Option<String>,
    },
    /// 录屏控制
    Record {
        /// 缺省只打开录制条；要开始录制需显式写 start / toggle
        #[arg(value_enum, default_value = "show")]
        action: RecordAction,
    },
    /// 与 yld 守护通信
    Ipc {
        #[command(subcommand)]
        action: IpcAction,
    },
    /// 通知 yld 重新渲染并热重载
    Reload,
}

#[derive(Subcommand)]
enum WallAction {
    /// 设为指定图片
    Set { path: String },
    /// 切到目录中的下一张
    Next,
    /// 列出目录中的图片
    List,
    /// 重新铺一次当前壁纸（画面异常或换过显示器后用）
    Reapply,
    /// 开关自动轮播
    Auto { enabled: bool },
    /// 设置轮播间隔（分钟，1–1440）
    Interval { minutes: u32 },
    /// 设置轮播顺序：name / random
    Order { order: String },
    /// 生成一张程序化简约壁纸
    Generate {
        /// 风格：aurora / dusk / grid / blocks / dune / mist / deepsea /
        /// rivernight / winter
        #[arg(long, default_value = "aurora")]
        style: String,
        /// 尺寸，形如 3840x2160；缺省取当前最大显示器
        #[arg(long)]
        size: Option<String>,
        /// 随机种子，同一个种子出同一张图
        #[arg(long, default_value_t = 1)]
        seed: u64,
        /// 输出路径，缺省写到 ~/.config/yl-niri/generated/
        #[arg(long)]
        out: Option<String>,
        /// 生成后立即设为壁纸
        #[arg(long)]
        set: bool,
    },
}

#[derive(Subcommand)]
enum NightAction {
    On,
    Off,
    /// 设置色温
    Temp {
        kelvin: u32,
    },
}

#[derive(Subcommand)]
enum CursorAction {
    /// 列出已安装的光标主题
    List,
    /// 切换主题（写回 config.toml）
    Set { theme: String },
    /// 设置光标大小（16–64 像素）
    Size { px: u8 },
}

#[derive(Subcommand)]
enum DisplayAction {
    /// 列出显示器与支持的显示模式
    List,
    /// 为显示器指定模式，如 2560x1440@165
    Set { name: String, mode: String },
    /// 设置显示器缩放，如 1.5
    Scale { name: String, scale: f64 },
    /// 设置 HDR：auto / on / off
    Hdr { name: String, state: String },
}

#[derive(Subcommand)]
enum AudioAction {
    Up,
    Down,
    Mute,
    MicMute,
    MicStatus,
}

#[derive(Subcommand)]
enum MediaAction {
    PlayPause,
    Next,
    Prev,
    Status,
}

#[derive(Subcommand)]
enum BrightAction {
    Up,
    Down,
    /// 设为百分比
    Set {
        percent: u32,
    },
}

#[derive(Subcommand)]
enum ShotAction {
    Screen,
    Window,
    Region,
}

/// 录屏动作，与 `yl-record` 的 `command` 视图一一对应。
#[derive(Clone, Copy, Debug, ValueEnum)]
enum RecordAction {
    /// 只打开录制条，不开始录制
    Show,
    /// 正在录就停，没在录就开始
    Toggle,
    Start,
    Stop,
    Pause,
    Resume,
}

impl RecordAction {
    fn as_str(self) -> &'static str {
        match self {
            RecordAction::Show => "show",
            RecordAction::Toggle => "toggle",
            RecordAction::Start => "start",
            RecordAction::Stop => "stop",
            RecordAction::Pause => "pause",
            RecordAction::Resume => "resume",
        }
    }
}

#[derive(Subcommand)]
enum IpcAction {
    Status,
    Reload,
    Quit,
    /// 打印电源状态（机型、供电、电量、挂起策略）
    Power,
    /// 打印已连接的显示器与支持的模式
    Outputs,
    /// 在深色 / 浅色之间切换主题
    Theme,
}

/// `yl-panel` 的七个视图，与 `yl-panel` 的 `View` 一一对应。
#[derive(Clone, Copy, Debug, ValueEnum)]
enum PanelView {
    /// 应用启动器（居中搜索）
    Launcher,
    /// 开始菜单（左上角网格 + 搜索）
    Start,
    /// 日历
    Calendar,
    /// 快捷设置
    Quick,
    /// 剪贴板历史
    Clipboard,
    /// 音量与麦克风
    Audio,
    /// 网络：网卡、连接状态与 IP 地址
    Network,
}

impl PanelView {
    fn as_str(self) -> &'static str {
        match self {
            PanelView::Launcher => "launcher",
            PanelView::Start => "start",
            PanelView::Calendar => "calendar",
            PanelView::Quick => "quick",
            PanelView::Clipboard => "clipboard",
            PanelView::Audio => "audio",
            PanelView::Network => "network",
        }
    }
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Init { force } => cmd_config::init(force),
        Command::Render { dry_run, reload } => {
            cmd_config::render(dry_run)?;
            if reload && !dry_run {
                let _ = transport::send_request(&Request::Reload);
            }
            Ok(())
        }
        Command::Theme {
            json,
            wall,
            palette,
            set,
        } => match set {
            Some(name) => cmd_config::set_preset(&name),
            None => cmd_config::theme(json, wall, palette),
        },
        Command::Doctor => cmd_config::doctor(),
        Command::Wall { action } => match action {
            WallAction::Set { path } => cmd_state::wall_set(&path),
            WallAction::Next => cmd_state::wall_next(),
            WallAction::List => cmd_state::wall_list(),
            WallAction::Reapply => cmd_state::wall_reapply(),
            WallAction::Auto { enabled } => cmd_state::wall_rotate(enabled),
            WallAction::Interval { minutes } => {
                cmd_state::wall_interval(minutes)
            }
            WallAction::Order { order } => cmd_state::wall_order(&order),
            WallAction::Generate {
                style,
                size,
                seed,
                out,
                set,
            } => cmd_state::wall_generate(
                &style,
                size.as_deref(),
                seed,
                out.as_deref(),
                set,
            ),
        },
        Command::Night { action } => match action {
            NightAction::On => cmd_state::night_enabled(true),
            NightAction::Off => cmd_state::night_enabled(false),
            NightAction::Temp { kelvin } => cmd_state::night_temp(kelvin),
        },
        Command::Cursor { action } => match action {
            CursorAction::List => cmd_state::cursor_list(),
            CursorAction::Set { theme } => cmd_state::cursor_set(&theme),
            CursorAction::Size { px } => cmd_state::cursor_size(px),
        },
        Command::Display { action } => match action {
            DisplayAction::List => cmd_state::display_list(),
            DisplayAction::Set { name, mode } => {
                cmd_state::display_set(&name, &mode)
            }
            DisplayAction::Scale { name, scale } => {
                cmd_state::display_scale(&name, scale)
            }
            DisplayAction::Hdr { name, state } => {
                cmd_state::display_hdr(&name, &state)
            }
        },
        Command::Audio { action } => match action {
            AudioAction::Up => cmd_sys::volume(cmd_sys::VolumeStep::Up),
            AudioAction::Down => cmd_sys::volume(cmd_sys::VolumeStep::Down),
            AudioAction::Mute => cmd_sys::volume(cmd_sys::VolumeStep::Mute),
            AudioAction::MicMute => cmd_sys::mic(cmd_sys::MicStep::Toggle),
            AudioAction::MicStatus => cmd_sys::mic(cmd_sys::MicStep::Status),
        },
        Command::Media { action } => cmd_sys::media(match action {
            MediaAction::PlayPause => cmd_sys::MediaStep::PlayPause,
            MediaAction::Next => cmd_sys::MediaStep::Next,
            MediaAction::Prev => cmd_sys::MediaStep::Prev,
            MediaAction::Status => cmd_sys::MediaStep::Status,
        }),
        Command::Brightness { action } => cmd_sys::brightness(match action {
            BrightAction::Up => cmd_sys::BrightStep::Up,
            BrightAction::Down => cmd_sys::BrightStep::Down,
            BrightAction::Set { percent } => cmd_sys::BrightStep::Set(percent),
        }),
        Command::Shot { action } => cmd_sys::shot(match action {
            ShotAction::Screen => cmd_sys::ShotTarget::Screen,
            ShotAction::Window => cmd_sys::ShotTarget::Window,
            ShotAction::Region => cmd_sys::ShotTarget::Region,
        }),
        Command::Term { args } => cmd_sys::term(args),
        Command::Panel {
            view,
            right,
            top,
            screen,
            left,
        } => cmd_state::panel(
            Some(view.as_str().to_string()),
            right.zip(top).zip(screen).map(|((right, top), screen)| {
                yl_ipc::Anchor {
                    right,
                    top,
                    screen,
                    left,
                }
            }),
        ),
        Command::Lock => cmd_state::lock(),
        Command::Files { path } => cmd_state::files(path),
        Command::Settings => cmd_state::settings(),
        Command::Monitor => cmd_state::monitor(),
        Command::Note { path } => cmd_state::note(path),
        Command::Pic { path } => cmd_state::pic(path),
        Command::Music { path } => cmd_state::music(path),
        Command::Video { path } => cmd_state::video(path),
        Command::Record { action } => cmd_state::record(action.as_str()),
        Command::Ipc { action } => match action {
            IpcAction::Status => cmd_state::ipc_status(),
            IpcAction::Reload => cmd_state::reload(),
            IpcAction::Quit => {
                let response = transport::send_request(&Request::Quit)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                match response {
                    yl_ipc::Response::Ok { message } => println!("{message}"),
                    yl_ipc::Response::Error { message } => {
                        anyhow::bail!("{message}")
                    }
                    _ => println!("yld 已退出"),
                }
                Ok(())
            }
            IpcAction::Power => cmd_state::ipc_power(),
            IpcAction::Outputs => cmd_state::ipc_outputs(),
            IpcAction::Theme => cmd_state::ipc_theme(),
        },
        Command::Reload => {
            // 守护在跑时由它自己渲染：壁纸可能是它内存里生成的（磁盘上根本没
            // 有这个文件），命令行再渲染一遍会算出另一套色板，紧接着又被守护
            // 覆盖回去。只有守护不在（比如刚装完还没起服务）才退回到本地渲染。
            match cmd_state::reload() {
                Ok(()) => Ok(()),
                Err(error) => {
                    cmd_config::render(false)?;
                    eprintln!("派生文件已更新，但热重载失败：{error}");
                    Ok(())
                }
            }
        }
    }
}
