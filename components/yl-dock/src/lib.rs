//! yl-dock：屏幕底部的应用快捷启动栏。
//!
//! 一块贴底居中的 layer 表面，内部是一行等宽图标：前排固定为套件组件，其后是运行中的窗口。

mod apps;
mod layout;
mod paint;
mod reveal;
mod state;

pub mod app;
