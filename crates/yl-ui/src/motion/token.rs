//! Material 3 弹簧令牌。
//!
//! 令牌与 `[motion]` 的方案一一对应：Expressive 与 Standard 各有一套刚度 / 阻
//! 尼比，组件只按「快 / 默认 / 慢」三档取值，不把具体数字写死在绘制代码里。

use yl_core::config::MotionScheme;

/// Material 3 弹簧令牌的三档速度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    Default,
    Fast,
    Slow,
}

/// 一组 M3 弹簧令牌：刚度 + 阻尼比。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringToken {
    pub stiffness: f32,
    pub damping: f32,
}

/// 空间属性（位置、尺寸、缩放）用的弹簧。
/// 颜色这类不影响布局的走「效果」弹簧。
pub fn spatial_token(scheme: MotionScheme, speed: Speed) -> SpringToken {
    match (scheme, speed) {
        (MotionScheme::Standard, Speed::Default) => SpringToken {
            stiffness: 700.0,
            damping: 0.9,
        },
        (MotionScheme::Standard, Speed::Fast) => SpringToken {
            stiffness: 1400.0,
            damping: 0.9,
        },
        (MotionScheme::Standard, Speed::Slow) => SpringToken {
            stiffness: 300.0,
            damping: 0.9,
        },
        (MotionScheme::Expressive, Speed::Default) => SpringToken {
            stiffness: 380.0,
            damping: 0.8,
        },
        (MotionScheme::Expressive, Speed::Fast) => SpringToken {
            stiffness: 800.0,
            damping: 0.6,
        },
        (MotionScheme::Expressive, Speed::Slow) => SpringToken {
            stiffness: 200.0,
            damping: 0.8,
        },
    }
}
