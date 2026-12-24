//! 弹簧与定长补间。
//!
//! 积分按固定子步长推进：同一段时长不论被拆成几帧，轨迹都一致，帧率高低不
//! 改变观感。收敛判据是位置与速度同时落进阈值，之后 `is_settled` 为真，组件
//! 据此停止请求新帧。

use super::{
    Easing, Interpolate, MAX_STEP, SETTLE_POSITION, SETTLE_VELOCITY, SUBSTEP,
};

/// 弹簧：`stiffness` 决定快慢，`damping` 是阻尼比（1.0 为临界阻尼，无回弹）。
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    stiffness: f32,
    damping: f32,
    value: f32,
    velocity: f32,
    target: f32,
    scale: f32,
}

impl Spring {
    pub fn new(stiffness: f32, damping: f32, value: f32) -> Self {
        Self {
            stiffness: stiffness.max(1.0),
            damping: damping.clamp(0.05, 1.0),
            value,
            velocity: 0.0,
            target: value,
            scale: 1.0,
        }
    }

    /// 已经停在终值的弹簧：`reduce_motion` 或动画关闭时用它。
    pub fn settled(stiffness: f32, damping: f32, value: f32) -> Self {
        Self::new(stiffness, damping, value)
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    pub fn velocity(&self) -> f32 {
        self.velocity
    }

    /// 换目标；位移量同时作为收敛阈值的尺度，透明度与像素共用一套判定。
    pub fn set_target(&mut self, target: f32) {
        if (target - self.target).abs() > 1e-4 {
            self.scale = (target - self.value).abs().max(1.0);
            self.target = target;
        }
    }

    /// 立刻跳到某个值并清空速度。
    pub fn snap_to(&mut self, value: f32) {
        self.value = value;
        self.velocity = 0.0;
        self.target = value;
        self.scale = 1.0;
    }

    /// 弹簧是否已经停稳。
    pub fn is_settled(&self) -> bool {
        (self.target - self.value).abs() <= SETTLE_POSITION * self.scale
            && self.velocity.abs() <= SETTLE_VELOCITY * self.scale
    }

    /// 推进 `dt` 秒，返回新值；收敛时自动吸附到目标。
    pub fn step(&mut self, dt: f32) -> f32 {
        if !dt.is_finite() || dt <= 0.0 {
            return self.value;
        }
        let mut remaining = dt.min(MAX_STEP);
        let omega = self.stiffness.sqrt();
        while remaining > 0.0 {
            let h = remaining.min(SUBSTEP);
            let accel = self.stiffness * (self.target - self.value)
                - 2.0 * self.damping * omega * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
            remaining -= h;
        }
        if self.is_settled() {
            self.snap_to(self.target);
        }
        self.value
    }
}

/// 定长补间。
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f32,
    to: f32,
    elapsed: f32,
    duration: f32,
    easing: Easing,
}

impl Tween {
    pub fn new(from: f32, to: f32, duration_ms: u32, easing: Easing) -> Self {
        Self {
            from,
            to,
            elapsed: 0.0,
            duration: duration_ms.max(1) as f32,
            easing,
        }
    }

    /// 已经停在终点：`reduce_motion` 时用它。
    pub fn finished(to: f32) -> Self {
        Self {
            from: to,
            to,
            elapsed: 1.0,
            duration: 1.0,
            easing: Easing::Linear,
        }
    }

    pub fn value(&self) -> f32 {
        let t = (self.elapsed / self.duration).clamp(0.0, 1.0);
        self.from.lerp(self.to, self.easing.apply(t))
    }

    pub fn done(&self) -> bool {
        self.elapsed >= self.duration
    }

    /// 推进 `dt` 毫秒，返回新值。
    pub fn advance(&mut self, dt_ms: f32) -> f32 {
        if dt_ms.is_finite() && dt_ms > 0.0 {
            self.elapsed += dt_ms;
        }
        self.value()
    }

    /// 从当前值换到新终点，用于列表里连续切换选中项。
    pub fn retarget(&mut self, to: f32, duration_ms: u32, easing: Easing) {
        self.from = self.value();
        self.to = to;
        self.elapsed = 0.0;
        self.duration = duration_ms.max(1) as f32;
        self.easing = easing;
    }
}
