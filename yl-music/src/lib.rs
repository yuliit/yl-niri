//! `yl-music` 的纯逻辑层：曲库、播放队列、WAV 解码、频谱与标签。
//!
//! 这一层不碰 Wayland、不起进程：扫描与队列在 [`library`]，WAV 解码在
//! [`wav`]，FFT 在 [`spectrum`]，标签与内嵌封面在 [`meta`]，播放状态机在
//! [`player`]；绘制与布局在 [`paint`] / [`layout`]。因此曲库、切歌、频谱与
//! 封面取色都能脱离图形环境单测。

pub mod layout;
pub mod library;
pub mod lyrics;
pub mod meta;
pub mod paint;
pub mod player;
pub mod spectrum;
pub mod wav;

#[cfg(unix)]
pub mod app;
#[cfg(unix)]
pub mod audio;
