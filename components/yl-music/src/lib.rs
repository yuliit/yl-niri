//! `yl-music` 的纯逻辑层：曲库、播放队列、WAV 解码、频谱、标签与歌词。
//!
//! 这一层不碰 Wayland、不起进程：扫描与队列在 [`library`]，WAV 解码在 [`wav`]，
//! 频谱在 [`spectrum`]。

pub mod layout;
pub mod library;
pub mod lyrics;
pub mod meta;
pub mod paint;
pub mod player;
pub mod spectrum;
pub mod wav;

pub mod app;
pub mod audio;
