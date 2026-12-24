//! 缓动曲线与可插值类型。
//!
//! 这里只有纯数值映射，不含时间与状态：什么时候开始插值、插多久，由
//! `Spring` / `Tween` 与组件决定，曲线本身不记得自己走到哪一步。

use crate::geom::{Insets, Radii, Rect};
use crate::paint::Color;

/// 缓动曲线。
///
/// 除两条通用曲线外，其余都是 Material 3 的标准曲线，方向语义与 M3 一致：
/// `*Decelerate` 用于「进场」——元素减速停稳；`*Accelerate` 用于「退场」——
/// 元素加速离开，让用户感觉它已经走了，而不是慢吞吞地消失。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Easing {
    Linear,
    #[default]
    EaseOutCubic,
    EaseOutExpo,
    /// Material 3 强调曲线 `cubic-bezier(0.2, 0, 0, 1)`。
    Emphasized,
    /// Material 3 强调减速曲线 `cubic-bezier(0.05, 0.7, 0.1, 1)`。
    EmphasizedDecelerate,
    /// Material 3 强调加速曲线 `cubic-bezier(0.3, 0, 0.8, 0.15)`。
    EmphasizedAccelerate,
    /// Material 3 标准减速曲线 `cubic-bezier(0, 0, 0, 1)`。
    StandardDecelerate,
    /// Material 3 标准加速曲线 `cubic-bezier(0.3, 0, 1, 1)`。
    StandardAccelerate,
}

impl Easing {
    /// 把线性进度 `t ∈ [0, 1]` 映射成缓动后的进度。
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        match self {
            Easing::Linear => t,
            Easing::EaseOutCubic => 1.0 - (1.0 - t).powi(3),
            Easing::EaseOutExpo => 1.0 - 2f32.powf(-10.0 * t),
            Easing::Emphasized => cubic_bezier(0.2, 0.0, 0.0, 1.0, t),
            Easing::EmphasizedDecelerate => {
                cubic_bezier(0.05, 0.7, 0.1, 1.0, t)
            }
            Easing::EmphasizedAccelerate => {
                cubic_bezier(0.3, 0.0, 0.8, 0.15, t)
            }
            Easing::StandardDecelerate => cubic_bezier(0.0, 0.0, 0.0, 1.0, t),
            Easing::StandardAccelerate => cubic_bezier(0.3, 0.0, 1.0, 1.0, t),
        }
    }
}

/// 三次贝塞尔缓动求值：给定控制点，用牛顿法解出参数再取纵坐标。
fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let cx = 3.0 * x1;
    let bx = 3.0 * (x2 - x1) - cx;
    let ax = 1.0 - cx - bx;
    let cy = 3.0 * y1;
    let by = 3.0 * (y2 - y1) - cy;
    let ay = 1.0 - cy - by;

    let sample_x = |u: f32| ((ax * u + bx) * u + cx) * u;
    let sample_y = |u: f32| ((ay * u + by) * u + cy) * u;
    let slope_x = |u: f32| (3.0 * ax * u + 2.0 * bx) * u + cx;

    let mut u = t;
    for _ in 0..8 {
        let dx = sample_x(u) - t;
        if dx.abs() < 1e-5 {
            break;
        }
        let slope = slope_x(u);
        if slope.abs() < 1e-6 {
            break;
        }
        u = (u - dx / slope).clamp(0.0, 1.0);
    }
    sample_y(u)
}

/// 可插值的类型。
pub trait Interpolate: Copy {
    fn lerp(self, other: Self, t: f32) -> Self;
}

impl Interpolate for f32 {
    fn lerp(self, other: f32, t: f32) -> f32 {
        self + (other - self) * t.clamp(0.0, 1.0)
    }
}

impl Interpolate for Rect {
    fn lerp(self, other: Rect, t: f32) -> Rect {
        Rect::new(
            self.x.lerp(other.x, t),
            self.y.lerp(other.y, t),
            self.w.lerp(other.w, t),
            self.h.lerp(other.h, t),
        )
    }
}

impl Interpolate for Insets {
    fn lerp(self, other: Insets, t: f32) -> Insets {
        Insets::new(
            self.top.lerp(other.top, t),
            self.right.lerp(other.right, t),
            self.bottom.lerp(other.bottom, t),
            self.left.lerp(other.left, t),
        )
    }
}

impl Interpolate for Radii {
    fn lerp(self, other: Radii, t: f32) -> Radii {
        [
            self[0].lerp(other[0], t),
            self[1].lerp(other[1], t),
            self[2].lerp(other[2], t),
            self[3].lerp(other[3], t),
        ]
    }
}

impl Interpolate for Color {
    fn lerp(self, other: Color, t: f32) -> Color {
        Color::lerp(self, other, t)
    }
}
