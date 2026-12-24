//! `yl-core` —— yl-niri-shell 的纯逻辑核心。
//!
//! 各组件共享的「算」全部收敛在这里：颜色与对比度、Material 3 色板、配置模型
//! 与派生渲染，以及各组件的决策部分。绝大多数模块不碰 IO / GUI / Wayland，
//! 因此能脱离图形环境跑单测——这是整个项目的可测性底线。
//!
//! 按职责分四组：
//!
//! - 颜色与主题：[`color`] / [`contrast`] / [`palette`] / [`tonal`] / [`theme`] /
//!   [`preset`]。种子色展开成 M3 色阶，每对前景 / 背景都过一遍 WCAG 校验。
//! - 配置：[`config`] 是唯一真相源的类型模型，[`render`] 把它渲染成各组件读取
//!   的派生文件，[`generated`] 是读侧契约，[`toml_patch`] 负责保留注释地改键。
//! - 决策层：[`idle`] / [`night`] / [`power`] / [`wallpaper`] / [`display`] /
//!   [`net`] / [`clipboard`] / [`window`] 只算「该做什么」，真正动手的部分在
//!   `yld` 与各组件里，因此这些判断可以逐条断言。
//! - 与系统打交道的共享件：[`paths`]（XDG 布局与原子写入）、[`desktop`] /
//!   [`icons`]（`.desktop` 与图标主题扫描）、[`niri`]（控制接口）、[`proc`]
//!   （外部命令与子进程）、[`cursor`]（XCursor 主题）、[`audio`]（`wpctl`）、
//!   [`wake`]（跨线程唤醒）、[`png`] / [`raster`] / [`wallgen`] /
//!   [`sample_state`]（壁纸的编解码、铺满与取色）。这些必须共享：每个组件各拼
//!   一份路径、各写一份解析，迟早会不一致。
//! - 零依赖小工具：[`civil`]（日期与时长）、[`units`]（容量与速率）、
//!   [`keymap`]（evdev 键码到字符）。

pub mod audio;
pub mod civil;
pub mod clipboard;
pub mod color;
pub mod config;
pub mod contrast;
pub mod cursor;
pub mod desktop;
pub mod display;
pub mod generated;
pub mod icons;
pub mod idle;
pub mod keymap;
pub mod net;
pub mod night;
pub mod niri;
pub mod palette;
pub mod paths;
pub mod png;
pub mod power;
pub mod preset;
pub mod proc;
pub mod raster;
pub mod render;
pub mod sample_state;
pub mod theme;
pub mod toml_patch;
pub mod tonal;
pub mod units;
pub mod wake;
pub mod wallgen;
pub mod wallpaper;
pub mod window;

pub(crate) mod inflate;

pub use color::{Hsl, Hsv, Rgb};
pub use config::{Config, ThemePreset};
pub use display::{Mode, OutputChange, OutputInfo};
pub use generated::{BarFile, NotifyFile, TermFile};
pub use palette::{Palette, PaletteInput, Sample};
pub use power::{Capabilities, Decision, PowerState, Signal, Snapshot};
pub use tonal::{TonalPalette, TonalRole, TonalSet, TONES};
