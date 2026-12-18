//! `yl-files` 的纯逻辑层：目录条目模型、导航状态与几何计算。
//!
//! 与其它组件一致，这一层不碰 Wayland、不建表面，因此可以在任意平台跑单测；
//! 窗口循环与事件分发放在 `app`（仅 unix）。

pub mod entry;
pub mod layout;
pub mod nav;
pub mod ops;
pub mod paint;
pub mod prompt;

#[cfg(unix)]
pub mod app;
