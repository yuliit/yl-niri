//! Material 3 弹簧令牌。

use yl_core::config::MotionScheme;

/// Material 3 菜单弹层收起时的缩放（对应 `Menu.kt` 的 `ClosedScaleTarget`）。
///
/// 官方做法不是「整块从边缘滑进来」，而是从贴靠的那个角按 0.8 倍「长出来」，
/// 同时淡入。缩放原点在锚点角，所以看起来像从图标下方展开。
pub const MENU_CLOSED_SCALE: f32 = 0.8;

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

/// 效果属性（透明度、颜色）用的弹簧。两种方案在这一档完全相同。
pub fn effects_token(_scheme: MotionScheme, speed: Speed) -> SpringToken {
    match speed {
        Speed::Default => SpringToken {
            stiffness: 1600.0,
            damping: 1.0,
        },
        Speed::Fast => SpringToken {
            stiffness: 3800.0,
            damping: 1.0,
        },
        Speed::Slow => SpringToken {
            stiffness: 800.0,
            damping: 1.0,
        },
    }
}
