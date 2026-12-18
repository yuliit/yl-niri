//! `yl-term` 的纯逻辑层：屏幕模型、VT 解析、字符格绘制、按键编码。
//!
//! 这一层不碰 Wayland、不碰 PTY、不起线程，因此可以在任意平台跑单测；
//! 真正把字节喂进来的是二进制侧的 `pty` 与 `app` 模块。
//!
//! 分层约定与其它组件一致：谁产生数据谁负责模型，谁拥有画布谁负责像素。
//! 终端把「解析字节」与「画成像素」拆开，是为了让 VT 行为可以脱离图形环境
//! 逐字节断言——终端模拟器的绝大多数 bug 都在这一层。

pub mod grid;
pub mod input;
pub mod layout;
pub mod paint;
pub mod prompt;
pub mod select;
pub mod vt;

#[cfg(unix)]
pub mod app;
#[cfg(unix)]
pub mod clipboard;
#[cfg(unix)]
pub mod pty;
