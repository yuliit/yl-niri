//! yl-niri-shell 普通窗口组件的公共外壳。
//!
//! `yl-note` / `yl-pic` / `yl-settings` / `yl-files` / `yl-monitor` / `yl-music`
//! / `yl-video` / `yl-record` 八个组件的 `main_loop` 曾是同一段代码的八份拷贝：
//! 建表面、收指令、分发输入、算节拍、逐行上传、提交、退出。任何一处节拍改
//! 动都要改八遍，还容易改漏。这里把那段骨架收成 [`window::run`]，组件只需
//! 实现 [`window::WindowState`]——状态怎么变、这一帧画什么。
//!
//! 刻意不覆盖的三类窗口：
//!
//! - `yl-bar` / `yl-panel` / `yl-notify` / `yl-dock` 是 layer-shell 表面，没有
//!   「记住尺寸 / 边缘缩放 / 顶栏拖动」这套普通窗口行为；
//! - `yl-term` 要在同一轮里轮询多个 PTY fd，等待时长与事件来源都和普通窗口
//!   不同，硬套进来反而更绕；
//! - `yl-lock` 是 `ext-session-lock` 表面：锁未确认生效前一帧都不能提交，还要
//!   在看门狗与信号路径上兜底解锁，时序与普通窗口相反。

#[cfg(unix)]
mod field;
#[cfg(unix)]
mod window;

#[cfg(unix)]
pub use field::{apply, cursor_rect, Change, TextBinding};
#[cfg(unix)]
pub use window::{drive, run, Spec, Window, WindowState};
