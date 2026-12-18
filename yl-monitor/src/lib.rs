//! `yl-monitor` 的纯逻辑层：/proc 采样、进程模型与几何计算。
//!
//! 与其它组件一致，这一层不碰 Wayland、不建表面，因此可以在任意平台跑单测；
//! 窗口循环与事件分发放在 `app`（仅 unix）。

pub mod layout;
pub mod paint;
pub mod proc;

#[cfg(unix)]
pub mod app;
