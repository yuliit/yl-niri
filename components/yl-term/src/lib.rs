//! `yl-term` 的纯逻辑层：屏幕模型、VT 解析、字符格绘制、选区与按键编码。
//!
//! 这一层不碰 Wayland、不碰 PTY、不起线程，因此可在任意平台跑单测，
//! 平台相关的部分留在平台层。

pub mod grid;
pub mod input;
pub mod layout;
pub mod paint;
pub mod prompt;
pub mod select;
pub mod vt;

pub mod app;
pub mod clipboard;
pub mod pty;
