//! `yl-files` 的纯逻辑层：目录条目模型、导航状态、文件操作与几何计算。
//!
//! 与其它组件一致，这一层不碰 Wayland、不建表面，因此可在任意平台跑单测。

pub mod entry;
pub mod layout;
pub mod nav;
pub mod ops;
pub mod paint;
pub mod prompt;

pub mod app;
