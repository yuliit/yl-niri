//! yl-notify：Material 3 通知守护。
//!
//! 通知区域是一块右上角的 overlay layer，卡片自上而下堆叠，高度随内容变化，
//! 因此条目增减时会重建表面。样式读 `generated/yl-notify.toml`，热重载走
//! `yl-ipc` 的 [`yl_ipc::ComponentRequest::Reload`]。
//!
//! 通知来源有两条：D-Bus 的 `org.freedesktop.Notifications`（`bus` 模块，
//! 独立线程收发），以及 [`yl_ipc::ComponentRequest::Show`] 推入的演示通知——后者在
//! 没有通知总线的环境下用来验证排版、堆叠与到期。

mod bus;
mod card;
mod paint;
mod stack;

pub mod app;
