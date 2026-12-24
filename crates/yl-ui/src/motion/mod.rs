//! 动画原语与帧调度。
//! 组件不起定时器、不做固定频率重绘：所有过渡都由「时间戳 + 弹簧 / 缓动」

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
