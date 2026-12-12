//! `yl-record` —— 自研录屏组件。
//!
//! 与 `yl-video` / `yl-music` 一样按「纯逻辑 + 平台层」两层拆分：
//!
//! - [`session`]：录制状态机（倒计时、计时、暂停、帧计数），可单测；
//! - [`naming`]：输出文件名与重名序号，纯字符串处理，可单测；
//! - [`layout`]：HUD 几何与按钮命中检测，可单测；
//! - [`paint`]：把状态画成一帧，可单测；
//! - `capture` / `app`：`wf-recorder` 子进程与 Wayland 窗口，仅 Unix。
//!
//! 采集不引第三方 crate：画面交给 `wf-recorder`，音频交给它的 `-a` 参数；
//! 停止时发 `SIGINT` 让容器正常收尾，暂停时发 `SIGSTOP` / `SIGCONT`。

pub mod layout;
pub mod naming;
pub mod paint;
pub mod session;

#[cfg(unix)]
pub mod app;
#[cfg(unix)]
pub mod capture;