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
///
/// 数值逐字取自 `androidx.compose.material3.tokens` 里生成的
/// `StandardMotionTokens` / `ExpressiveMotionTokens`，不在这里另调手感。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringToken {
    pub stiffness: f32,
    pub damping: f32,
}

/// 空间属性（位置、尺寸、缩放）用的弹簧。
///
/// M3 把动效分成两类：会改变元件形状或边界的属性走「空间」弹簧，透明度、
/// 颜色这类不影响布局的走「效果」弹簧。前者允许一点回弹，后者必须干脆。
/// 目前进出场只剩抽屉这一种位移动画，用不上效果弹簧，所以只留空间这一档。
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
