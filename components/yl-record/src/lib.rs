//! `yl-record` —— 自研录屏组件。
//!
//! 与 `yl-video` / `yl-music` 一样按「纯逻辑 + 平台层」两层拆分：几何与状态不碰
//! Wayland，抓帧与编码留在平台层。

pub mod layout;
pub mod naming;
pub mod paint;
pub mod session;

pub mod app;
pub mod capture;
pub mod native;
