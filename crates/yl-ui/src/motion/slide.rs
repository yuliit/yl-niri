//! 单轴滑动与入场进度。
//!
//! 弹簧把「第几项」变成连续量，[`slide_rect`] 再按它插值出相邻两项之间的中间
//! 矩形；收敛后不再请求帧，静止时组件照常回到事件阻塞。

use std::time::Instant;

use crate::geom::Rect;

use super::{Easing, Interpolate, MotionSpec, Spring};

/// 单轴滑动：把「当前下标」平滑地推向目标下标。
///
/// 侧栏选中项的高亮块、标签栏的下划线都按「第几项」定位；直接跳到新下标
/// 会显得生硬，这里用一个弹簧把下标本身变成连续量，绘制层再用它插值出
/// 两个相邻项之间的中间位置。弹簧收敛后不再请求帧，静止 CPU 仍为 0。
#[derive(Clone, Copy, Debug)]
pub struct Slide {
    spring: Spring,
    spec: MotionSpec,
    /// 上一帧时间；`None` 表示还没推进过。
    last: Option<Instant>,
}

impl Slide {
    pub fn new(spec: MotionSpec) -> Self {
        Self {
            spring: spec.spring(0.0, 0.0),
            spec,
            last: None,
        }
    }

    /// 当前下标，可能是两个整数之间的连续值。
    pub fn value(&self) -> f32 {
        self.spring.value()
    }

    /// 是否还在滑动。
    pub fn is_animating(&self) -> bool {
        !self.spring.is_settled()
    }

    /// 立刻落到某个下标，用于首次布局与动画关闭。
    pub fn snap_to(&mut self, value: f32) {
        self.spring.snap_to(value);
    }

    /// 推进一帧，返回是否还有滑动在跑。
    pub fn sync(&mut self, target: f32, now: Instant) -> bool {
        if !self.spec.animated {
            self.spring.snap_to(target);
            return false;
        }
        let dt = match self.last {
            Some(last) => now.saturating_duration_since(last).as_secs_f32(),
            None => 0.0,
        };
        self.last = Some(now);
        self.spring.set_target(target);
        self.spring.step(dt);
        self.is_animating()
    }
}

/// 把 [`Slide`] 给出的连续下标换算成一块会移动的矩形。
///
/// 位置夹在首尾项之间，落在两项之间时按小数部分插值，因此切换时高亮块是
/// 「滑过去」而不是「跳过去」。空列表返回 `None`。
pub fn slide_rect(rects: &[Rect], position: f32) -> Option<Rect> {
    let last = rects.len().checked_sub(1)?;
    let position = position.clamp(0.0, last as f32);
    let index = (position.floor() as usize).min(last);
    let next = (index + 1).min(last);
    Some(rects[index].lerp(rects[next], position - index as f32))
}

/// 入场 / 退场进度：从 `started_at` 起算，按 `duration_ms` 走 M3 强调减速。
///
/// 所有浮层（通知卡片、面板、独立窗口）共用这一条曲线，保证各处淡入淡出手感
/// 一致；`now` 早于起点或时长非法时返回 0，超时后恒为 1。
pub fn enter_progress(
    started_at: Instant,
    now: Instant,
    duration_ms: u64,
) -> f32 {
    if duration_ms == 0 {
        return 1.0;
    }
    let elapsed = now.saturating_duration_since(started_at).as_millis() as f32;
    Easing::EmphasizedDecelerate.apply((elapsed / duration_ms as f32).min(1.0))
}
