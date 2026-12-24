//! `yl-video` —— 自研视频播放器。
//!
//! 与 `yl-music` 一样按「纯逻辑 + 平台层」两层拆分：时间轴、字幕与几何不碰
//! Wayland，可直接跑单测；窗口与解码留在平台层。

pub mod frame;
pub mod layout;
pub mod paint;
pub mod subtitle;
pub mod timeline;

pub mod app;
pub mod audio;
pub mod decode;
