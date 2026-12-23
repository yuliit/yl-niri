//! `yl-core` —— yl-niri 的纯逻辑核心。
//!
//! 本 crate 只做纯计算：颜色、对比度、Material 3 色板、配置模型、派生配置
//! 渲染。文件系统例外是 [`paths`]、[`desktop`]、[`icons`] 与 [`sample_state`]：
//! 前者负责 XDG 布局与原子写入，后两者按同一套目录约定扫描 `.desktop` 与图标
//! 主题，都必须由所有组件共享，分散到各组件会导致不一致；`sample_state` 同理，
//! 「当前壁纸的取色」只有一份，写和读必须在同一处定义。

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
