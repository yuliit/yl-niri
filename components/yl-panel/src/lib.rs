//! yl-panel：启动器 / 开始菜单 / 日历 / 快捷设置 / 剪贴板 / 音量 / 网络。
//!
//! 同一个二进制提供七个视图，用 `yl panel <view>` 或快捷键通过
//! [`yl_ipc::ComponentRequest::Show`] 切换。七个视图共享同一套浮层行为：居中浮出、
//! 独占键盘、关闭时销毁表面，因此常驻内存只有一份应用索引与一份字体。
//!
//! 样式读 `generated/yl-bar.toml`（面板与状态栏共用同一套 Material 3 令牌），
//! 重载走 `yl-ipc` 的 [`yl_ipc::ComponentRequest::Reload`]；剪贴板历史由 `yld` 采集，
//! 面板只通过 IPC 取一份快照。应用索引按需扫描 `.desktop`，输入过滤走模糊匹配，
//! 各视图的排版与几何分散在 `layout` / `quick` / `net` / `view` 等私有模块里。

mod desktop;
mod fuzzy;
mod layout;
mod net;
mod paint;
mod quick;
mod view;

pub mod app;
