//! 菜单弹层的进出场。

use std::time::Instant;

use super::{
    effects_token, spatial_token, MotionSpec, Speed, Spring, MENU_CLOSED_SCALE,
};

/// M3 菜单弹层的进出场。
///
/// 照搬 `androidx.compose.material3.Menu.kt` 里 `DropdownMenuContent` 的实现：
/// 缩放由 `FastSpatial` 弹簧从 `0.8` 推到 `1`，不透明度由 `FastEffects` 弹簧
/// 从 `0` 推到 `1`，两条弹簧各自独立推进，变换原点是弹层贴靠的那个角。
///
/// 两个属性分用不同弹簧正是 M3 的规矩：缩放可以有轻微回弹，透明度不能，
/// 否则画面会闪一下。进场与退场用同一组弹簧，没有另配「加速退场」曲线——
/// 官方代码里 `transitionSpec` 不分方向。
///
/// 弹簧收敛后 [`MenuTransition::is_animating`] 返回 `false`，主循环即可停帧，
/// 静止时不再有任何重绘。
#[derive(Clone, Copy, Debug)]
pub struct MenuTransition {
    scale: Spring,
    alpha: Spring,
    /// 变换原点（表面坐标），由锚点算出。
    origin: (f32, f32),
    spec: MotionSpec,
    open: bool,
    /// 是否展开过。区分「刚建出来、还没呼出过」与「正在退场」：两者的
    /// `open` 都是 `false`，但只有后者才该被当成「正在收起」。
    shown: bool,
    /// 上一帧时间；`None` 表示还没同步过，首帧不推进。
    last: Option<Instant>,
}

impl MenuTransition {
    /// 建一个收起的弹层：`0.8` 倍、全透明，展开要显式 [`MenuTransition::open`]。
    ///
    /// 关掉动画时弹簧直接停在终值，`open()` / `close()` 都是一步到位，调用方
    /// 不需要为「没有动画」再写一条分支。
    pub fn new(spec: MotionSpec, origin: (f32, f32)) -> Self {
        let spatial = spatial_token(spec.scheme, Speed::Fast);
        let effects = effects_token(spec.scheme, Speed::Fast);
        Self {
            scale: Spring::settled(
                spatial.stiffness,
                spatial.damping,
                MENU_CLOSED_SCALE,
            ),
            alpha: Spring::settled(effects.stiffness, effects.damping, 0.0),
            origin,
            spec,
            open: false,
            shown: false,
            last: None,
        }
    }

    /// 展开。
    ///
    /// 已经展开时什么都不做：M3 的 `updateTransition` 只在目标态变化时才起
    /// 一段新动画，所以「换视图」不会重放进场，只有真正从收起态呼出才有。
    /// 退场演到一半被叫回来时按「可中断」处理：弹簧从当前位置和当前速度接着
    /// 推，屏幕上看到的是原路折返，而不是先跳回 0.8 倍再重新长大。
    pub fn open(&mut self) {
        if self.open {
            return;
        }
        self.open = true;
        self.shown = true;
        self.retarget(1.0, 1.0);
    }

    /// 反向收回。
    ///
    /// 收到底不等于表面可以销毁：[`MenuTransition::is_gone`] 才是那个信号。
    /// 调用方在退场期间必须继续提交帧，否则弹层会在半路上被整块抹掉。
    pub fn close(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        self.retarget(MENU_CLOSED_SCALE, 0.0);
    }

    /// 换目标值；两条弹簧同时换，时间戳的处理集中在这一处。
    fn retarget(&mut self, scale: f32, alpha: f32) {
        // 弹簧还在跑时沿用上一帧时间戳，折返这一帧才接得上；停稳后重新
        // 起算，免得把「闲置了很久」的那段时间当成一帧吃掉。
        if !self.is_animating() {
            self.last = None;
        }
        if !self.spec.animated {
            self.scale.snap_to(scale);
            self.alpha.snap_to(alpha);
            return;
        }
        self.scale.set_target(scale);
        self.alpha.set_target(alpha);
    }

    /// 当前缩放。
    pub fn scale(&self) -> f32 {
        self.scale.value()
    }

    /// 当前不透明度。
    pub fn alpha(&self) -> f32 {
        self.alpha.value()
    }

    /// 变换原点（表面坐标）。
    pub fn origin(&self) -> (f32, f32) {
        self.origin
    }

    /// 贴靠点换了：变换原点跟着走，缩放仍从正确的角长出来。
    pub fn set_origin(&mut self, origin: (f32, f32)) {
        self.origin = origin;
    }

    /// 正在展开。
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 正在退场。还没呼出过的弹层不算「正在退场」，它的 `open` 同样是
    /// `false`，但那是初始态，不是动画。
    pub fn is_closing(&self) -> bool {
        self.shown && !self.open
    }

    /// 还有动画要推进。
    pub fn is_animating(&self) -> bool {
        !self.scale.is_settled() || !self.alpha.is_settled()
    }

    /// 退场已经跑完，表面可以销毁了。
    pub fn is_gone(&self) -> bool {
        self.is_closing() && !self.is_animating()
    }

    /// 推进一帧，返回是否还有动画在跑。
    pub fn sync(&mut self, now: Instant) -> bool {
        if !self.spec.animated {
            return false;
        }
        let dt = match self.last {
            Some(last) => now.saturating_duration_since(last).as_secs_f32(),
            None => 0.0,
        };
        self.last = Some(now);
        self.scale.step(dt);
        self.alpha.step(dt);
        self.is_animating()
    }

    /// 屏幕上的指针坐标换回弹层的逻辑坐标。
    ///
    /// 缩放以 `origin` 为中心，所以逆变换也是「绕同一个点除一次缩放」。格子
    /// 矩形与命中逻辑一个像素都不用改，动画期间点下去仍落在看到的那一格上。
    /// 只在动画期间换算：停稳后缩放本来就是 `1`，多算一次反而会引入误差。
    pub fn local_point(&self, x: f32, y: f32) -> (f32, f32) {
        let scale = self.scale.value();
        if !self.is_animating() || (scale - 1.0).abs() < 1e-4 || scale <= 0.0 {
            return (x, y);
        }
        let (ox, oy) = self.origin;
        (ox + (x - ox) / scale, oy + (y - oy) / scale)
    }
}
