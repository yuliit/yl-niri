//! `yl-record` —— 自研录屏组件。
//!
//! 与 `yl-video` / `yl-music` 一样按「纯逻辑 + 平台层」两层拆分：
//!
//! - [`session`]：录制状态机（倒计时、计时、暂停、帧计数），可单测；
//! - [`naming`]：输出文件名与重名序号，纯字符串处理，可单测；
//! - [`layout`]：HUD 几何与按钮命中检测，可单测；
//! - [`paint`]：把状态画成一帧，可单测；
//! - [`native`]：自研采集后端，`zwlr_screencopy_v1` 抓帧、`ffmpeg` 编码；
//! - `capture` / `app`：后端选择与 Wayland 窗口，仅 Unix。
//!
//! 默认后端不需要任何外部录屏工具：自己连合成器抓帧，原始帧经管道送进
//! 系统的 `ffmpeg`。`wf-recorder` 仅作为可选的兼容后端保留。

pub mod layout;
pub mod naming;
pub mod paint;
pub mod session;

#[cfg(unix)]
pub mod app;
#[cfg(unix)]
pub mod capture;
#[cfg(unix)]
pub mod native;
