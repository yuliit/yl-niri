//! yl-niri-shell 普通窗口组件的公共外壳。
//! `yl-note` / `yl-pic` / `yl-settings` / `yl-files` / `yl-monitor` / `yl-music`

#[cfg(unix)]
mod field;
#[cfg(unix)]
mod window;

#[cfg(unix)]
pub use field::{apply, cursor_rect, Change, TextBinding};
#[cfg(unix)]
pub use window::{drive, run, Spec, Window, WindowState};
