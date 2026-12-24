//! `yl-core` —— yl-niri-shell 的纯逻辑核心。
//!
//! 各组件共享的纯计算收敛于此：颜色与对比度、Material 3 色板、配置模型、路径派生、
//! 渲染片段生成。除 `paths` 外不触碰文件系统，也不依赖 Wayland 与图形环境，可直接跑单测。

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
