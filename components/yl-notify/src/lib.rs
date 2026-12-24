//! yl-notify：Material 3 通知守护。
//!
//! 通知区域是一块右上角的 overlay layer，卡片自上而下堆叠，高度随内容变化，
//! 栈高变化时同步调整表面尺寸。

mod bus;
mod card;
mod paint;
mod stack;

pub mod app;
