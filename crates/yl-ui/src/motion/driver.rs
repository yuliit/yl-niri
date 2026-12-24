//! 帧驱动。
//!
//! 只回答两个问题：这一帧要不要画、下一帧最晚什么时候画。动画收敛且没有脏
//! 标记时 [`FrameDriver::begin`] 返回 `None`，组件就不再请求新帧，主循环只留
//! 一层兜底唤醒，静止态 CPU 为 0；帧率上限由 `[motion]` 的 fps 钳到 30–240。

use std::time::{Duration, Instant};

use super::MAX_STEP;

/// 帧驱动：把「脏标记 + 是否在动」折算成「画不画、下一帧何时画」。
#[derive(Debug)]
pub struct FrameDriver {
    fps: u32,
    interval: f32,
    last: Option<Instant>,
    animating: bool,
    dirty: bool,
}

impl FrameDriver {
    pub fn new(fps: u32) -> Self {
        let fps = fps.clamp(30, 240);
        Self {
            fps,
            interval: 1.0 / fps as f32,
            last: None,
            animating: false,
            dirty: true,
        }
    }

    pub fn set_fps(&mut self, fps: u32) {
        self.fps = fps.clamp(30, 240);
        self.interval = 1.0 / self.fps as f32;
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    /// 状态变了，至少画一帧。
    pub fn request(&mut self) {
        self.dirty = true;
    }

    /// 有没有动画在跑；由组件每帧汇报。
    pub fn set_animating(&mut self, animating: bool) {
        self.animating = animating;
    }

    pub fn animating(&self) -> bool {
        self.animating
    }

    /// 完全静止：不画、不请求帧，CPU 回到 0。
    pub fn idle(&self) -> bool {
        !self.animating && !self.dirty
    }

    /// 开始一帧：返回 `Some(dt)` 表示该画，`dt` 单位为秒。
    pub fn begin(&mut self, now: Instant) -> Option<f32> {
        if self.idle() {
            return None;
        }
        let dt = match self.last {
            Some(last) => now
                .saturating_duration_since(last)
                .as_secs_f32()
                .min(MAX_STEP),
            None => 0.0,
        };
        self.last = Some(now);
        self.dirty = false;
        Some(dt)
    }

    /// 下一帧该在什么时候画；`None` 表示不必再画。
    pub fn next_in(&self) -> Option<Duration> {
        if self.idle() {
            None
        } else {
            Some(Duration::from_secs_f32(self.interval))
        }
    }
}
