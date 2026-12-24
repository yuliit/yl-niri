//! yl-panel：启动器 / 开始菜单 / 日历 / 快捷设置 / 剪贴板 / 音量 / 网络。
//!
//! 同一个二进制提供七个视图，由 `yl panel <view>` 或快捷键通过 IPC 唤起同一块浮层。

mod desktop;
mod fuzzy;
mod layout;
mod net;
mod paint;
mod quick;
mod view;

pub mod app;
