//! `yl-note` 的纯逻辑层：文本缓冲、语法着色与布局绘制。
//!
//! 缓冲以「行 + 字符列」定位，所有编辑操作都在 [`buffer`] 里完成，因而撤销、
//! 选区与光标行为可以完全脱离图形环境单测。

pub mod buffer;
pub mod clipboard;
pub mod highlight;
pub mod layout;
pub mod paint;
pub mod slots;

pub mod app;
