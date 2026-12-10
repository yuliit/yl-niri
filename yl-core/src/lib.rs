//! `yl-core` —— yl-niri 的纯逻辑核心。
//!
//! 本 crate 只做纯计算：颜色、对比度、Material 3 色板、配置模型、派生配置
//! 渲染。唯一例外是 [`paths`]，它负责 XDG 布局与原子写入，因为路径约定必须
//! 由所有组件共享，分散到各组件会导致不一致。
//!
//! 上层 `yl` / `yld` / `yl-bar` 负责协议与进程，本 crate 只接收数据、返回结果。

pub mod civil;
pub mod clipboard;
pub mod color;
pub mod config;
pub mod contrast;
pub mod cursor;
pub mod display;
pub mod generated;
pub mod idle;
pub mod keymap;
pub mod night;
pub mod palette;
pub mod paths;
pub mod png;
pub mod power;
pub mod raster;
pub mod render;
pub mod theme;
pub mod toml_patch;
pub mod tonal;
pub mod wallpaper;

pub(crate) mod inflate;

pub use color::{Hsl, Hsv, Rgb};
pub use config::Config;
pub use display::{Mode, OutputChange, OutputInfo};
pub use generated::{BarFile, NotifyFile, TermFile};
pub use palette::{Palette, PaletteInput, Sample};
pub use power::{Capabilities, Decision, PowerState, Signal, Snapshot};
pub use tonal::{TonalPalette, TonalRole, TonalSet, TONES};