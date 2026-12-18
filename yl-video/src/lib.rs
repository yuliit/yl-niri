//! `yl-video` —— 自研视频播放器。
//!
//! 与 `yl-music` 一样按「纯逻辑 + 平台层」两层拆分：
//!
//! - [`timeline`]：播放时钟，只做状态迁移，可单测；
//! - [`subtitle`]：SRT 解析与按时间取字幕，可单测；
//! - [`layout`]：几何与命中检测，可单测；
//! - [`frame`]：解码后的画面缓冲与缩放换算，可单测；
//! - [`paint`]：把上面几层画成一帧，可单测；
//! - `decode` / `audio` / `app`：ffmpeg 子进程与 Wayland 窗口，仅 Unix。
//!
//! 解码不引第三方 crate：视频交给 `ffmpeg` 输出 RGBA 原始帧，音频交给
//! `ffmpeg` 转 f32 后经 `pw-cat` 播放。这样换掉外部工具不会影响界面逻辑。

pub mod frame;
pub mod layout;
pub mod paint;
pub mod subtitle;
pub mod timeline;

#[cfg(unix)]
pub mod app;
#[cfg(unix)]
pub mod audio;
#[cfg(unix)]
pub mod decode;
