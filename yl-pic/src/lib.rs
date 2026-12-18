//! `yl-pic` 的纯逻辑层：图像文档、非破坏性调整、裁剪与布局。
//!
//! 像素运算全部在 [`adjust`] 与 [`doc`] 里完成，绘制在 [`paint`]，两者都不碰
//! Wayland；因此打开、裁剪、调整与导出可以脱离图形环境单测。

pub mod adjust;
pub mod doc;
pub mod layout;
pub mod paint;

#[cfg(unix)]
pub mod app;
