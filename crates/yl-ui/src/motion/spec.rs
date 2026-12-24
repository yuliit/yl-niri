//! 由 `[motion]` 派生的动画参数。
//!
//! 只读配置、不持有状态：组件每帧向它要一个新原语（[`MotionSpec::spring`] /
//! [`MotionSpec::tween`]）即可，配置热重载后重新派生一份就行，无需重建组件。

use crate::style::Durations;
use yl_core::config::{Motion as MotionConfig, MotionScheme};

use super::{Easing, Spring, Tween};

/// 由 `[motion]` 派生的动画参数。
#[derive(Clone, Copy, Debug)]
pub struct MotionSpec {
    pub animated: bool,
    pub fps: u32,
    pub spring_stiffness: f32,
    pub spring_damping: f32,
    pub list_lerp: f32,
    pub toast_ms: u32,
    /// Material 3 动效方案，决定弹层取哪一组弹簧令牌。
    pub scheme: MotionScheme,
    /// 时长令牌，已按 `motion.durations` 缩放。
    ///
    /// 组件取时长一律走 `spec.durations().medium2` 这类写法，不要在别处
    /// 写死毫秒数；否则 `snappy`/`gentle` 只对一部分动画生效，界面里快慢不一。
    pub durations: Durations,
}

impl MotionSpec {
    pub fn from_config(config: &MotionConfig) -> Self {
        Self {
            animated: config.animated(),
            fps: config.fps.clamp(30, 240),
            spring_stiffness: config.panel_spring as f32,
            spring_damping: config.panel_damping as f32,
            list_lerp: config.list_lerp as f32,
            toast_ms: config.toast_ms,
            scheme: config.scheme,
            durations: Durations::for_mode(config.durations),
        }
    }

    /// 时长令牌。
    pub fn durations(&self) -> Durations {
        self.durations
    }

    /// 关掉动画时的退化版本。
    pub fn still() -> Self {
        Self {
            animated: false,
            ..Self::from_config(&MotionConfig::default())
        }
    }

    /// 同一条曲线但响应更快。按下需要比悬停更即时的反馈，但不应另立一套配置。
    pub fn snappier(&self, factor: f32) -> Self {
        Self {
            list_lerp: (self.list_lerp * factor).clamp(0.02, 1.0),
            ..*self
        }
    }

    /// 从 `from` 弹到 `to`；动画关闭时直接停在 `to`。
    pub fn spring(&self, from: f32, to: f32) -> Spring {
        if self.animated {
            let mut spring =
                Spring::new(self.spring_stiffness, self.spring_damping, from);
            spring.set_target(to);
            spring
        } else {
            Spring::settled(self.spring_stiffness, self.spring_damping, to)
        }
    }

    /// 从 `from` 补到 `to`；动画关闭时直接停在 `to`。
    pub fn tween(&self, from: f32, to: f32, ms: u32, easing: Easing) -> Tween {
        if self.animated {
            Tween::new(from, to, ms, easing)
        } else {
            Tween::finished(to)
        }
    }

    /// 进场：`0 → 1`，M3 强调减速 + `medium2`。
    ///
    /// 浮层、面板、提示条统一用这一条：减速曲线让元素「停稳」，而不是匀速
    /// 撞到终点。时长取自 [`Durations`]，不在组件里另写一个 250。
    pub fn enter(&self) -> Tween {
        self.tween(
            0.0,
            1.0,
            self.durations.medium2,
            Easing::EmphasizedDecelerate,
        )
    }

    /// 退场：`1 → 0`，M3 强调加速 + `short4`。
    ///
    /// 退场比进场短：用户已经决定离开，动画只需交代「它走了」，停留太久
    /// 反而像卡住。
    pub fn exit(&self) -> Tween {
        self.tween(
            1.0,
            0.0,
            self.durations.short4,
            Easing::EmphasizedAccelerate,
        )
    }

    /// 列表高亮 / 滚动跟随：指数平滑，与帧率无关。
    /// 返回 `true` 表示还在动，需要继续请求帧。
    pub fn follow(&self, value: &mut f32, target: f32, dt: f32) -> bool {
        if !self.animated {
            *value = target;
            return false;
        }
        let rate = self.list_lerp.clamp(0.02, 1.0);
        let k = 1.0 - (1.0 - rate).powf((dt.max(0.0) * 60.0).min(8.0));
        *value += (target - *value) * k;
        if (*value - target).abs() < 0.01 {
            *value = target;
            false
        } else {
            true
        }
    }
}
