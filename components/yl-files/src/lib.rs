//! `yl-files` 的纯逻辑层：目录条目模型、导航状态、文件操作与几何计算。
//!
//! 与其它组件一致，这一层不碰 Wayland、不建表面，因此可以在任意平台跑单测；
//! 窗口循环与事件分发放在 `app`（仅 unix）。[`entry`] 负责把目录项读成模型，
//! [`nav`] 管路径历史与面包屑，[`ops`] 的新建 / 重命名 / 删除 / 复制 / 移动
//! 都是纯函数，失败原因原样带回界面。

pub mod entry;
pub mod layout;
pub mod nav;
pub mod ops;
pub mod paint;
pub mod prompt;

pub mod app;
