//! 动画原语与帧调度。
//!
//! 组件不起定时器、不做固定频率重绘：所有过渡都由「时间戳 + 弹簧 / 缓动」
//! 算出来，动画收敛后 [`FrameDriver`] 不再请求新帧，静止时 CPU 为 0。
//!
//! 模块按「概念」切分（内部文件划分不对外暴露），对外只提供下面这些名字：
//!
//! - `curve`：[`Easing`] 缓动曲线（含 Material 3 强调曲线）与 [`Interpolate`]；
//! - `spring`：[`Spring`] 刚度阻尼比可调的弹簧、[`Tween`] 定长补间；
//! - `token`：M3 弹簧令牌（[`Speed`] / [`SpringToken`] / [`spatial_token`]）；
//! - `spec`：把 `config.toml` 的 `[motion]` 变成上面这些原语的 [`MotionSpec`]；
//! - `drawer`：抽屉式进出场的单轴平移（[`DrawerTransition`]）；
//! - `feedback`：悬停 / 按下 / 开关进度的多槽位平滑（[`HoverSet`] / [`ValueSet`] / [`SpringSet`] / [`FeedbackSet`]）；
//! - `slide`：单轴滑动与入场进度（[`Slide`] / [`slide_rect`] / [`enter_progress`]）；
//! - `driver`：[`FrameDriver`] 决定「这一帧画不画、下一帧什么时候画」；
//! - `caret`：文本光标的闪烁相位（[`caret_lit`] / [`caret_remaining`]）。

mod caret;
mod curve;
mod drawer;
mod driver;
mod feedback;
mod slide;
mod spec;
mod spring;
mod token;

pub use caret::{caret_lit, caret_remaining, CARET_BLINK_MS};
pub use curve::{Easing, Interpolate};
pub use drawer::DrawerTransition;
pub use driver::FrameDriver;
pub use feedback::{Feedback, FeedbackSet, HoverSet, SpringSet, ValueSet};
pub use slide::{enter_progress, slide_rect, Slide};
pub use spec::MotionSpec;
pub use spring::{Spring, Tween};
pub use token::{spatial_token, Speed, SpringToken};

/// 弹簧收敛的位置阈值（相对位移量）。
pub(crate) const SETTLE_POSITION: f32 = 0.002;
/// 弹簧收敛的速度阈值（相对位移量每秒）。
pub(crate) const SETTLE_VELOCITY: f32 = 0.01;
/// 单次步进允许的最大时间，防止切回窗口时一帧吃掉整段动画。
pub(crate) const MAX_STEP: f32 = 1.0 / 15.0;
/// 积分子步长，半隐式欧拉在这个尺度下稳定。
pub(crate) const SUBSTEP: f32 = 1.0 / 240.0;

#[cfg(test)]
mod tests;
