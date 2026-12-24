//! yl-bar：Material 3 三段式顶栏。
//!
//! 数据全部取自本地：样式读 `generated/yl-bar.toml`，时钟读系统时区，其余状态由 niri 与 sysfs 采样。

mod clock;
mod flyout;
mod ime;
mod layout;
mod paint;
mod power;
mod state;
mod status;
mod tray;
mod weather;

pub mod app;
