//! 悬停、按下与连续量的多槽位平滑。

use std::time::Instant;

use super::MotionSpec;

/// 一组控件的悬停进度。
///
/// 组件每帧把「指针落在第几个控件上」告诉它，它把该控件推向 1、其余推向 0。
/// 进度按时间做指数平滑，与帧率无关；全部收敛后 [`HoverSet::is_animating`]
/// 返回 `false`，组件即可回到事件阻塞，不会为一次悬停常驻重绘。
pub struct HoverSet {
    values: Vec<f32>,
    targets: Vec<f32>,
    spec: MotionSpec,
    /// 上一帧时间；`None` 表示还没画过，首帧不推进。
    last: Option<Instant>,
}

impl HoverSet {
    pub fn new(spec: MotionSpec) -> Self {
        Self {
            values: Vec::new(),
            targets: Vec::new(),
            spec,
            last: None,
        }
    }

    /// 悬停进度，`0` 为未悬停、`1` 为完全悬停。
    pub fn value(&self, index: usize) -> f32 {
        self.values.get(index).copied().unwrap_or(0.0)
    }

    /// 全部进度，按下标索引；绘制层直接按它着色。
    pub fn values(&self) -> &[f32] {
        &self.values
    }

    /// 同步目标并推进一帧，返回是否还有动画在跑。
    ///
    /// `count` 是当前控件总数（结果条数变化时自动伸缩），`hovered` 是指针
    /// 命中的下标，`None` 表示指针不在任何控件上。
    pub fn sync(
        &mut self,
        count: usize,
        hovered: Option<usize>,
        now: Instant,
    ) -> bool {
        self.values.resize(count, 0.0);
        self.targets.resize(count, 0.0);
        let dt = match self.last {
            Some(last) => now.saturating_duration_since(last).as_secs_f32(),
            None => 0.0,
        };
        self.last = Some(now);
        for (index, (value, target)) in
            self.values.iter_mut().zip(&mut self.targets).enumerate()
        {
            *target = match hovered {
                Some(hit) if hit == index => 1.0,
                _ => 0.0,
            };
            self.spec.follow(value, *target, dt);
        }
        self.is_animating()
    }

    /// 有没有控件还没收敛到目标值。
    pub fn is_animating(&self) -> bool {
        self.values
            .iter()
            .zip(&self.targets)
            .any(|(value, target)| *value != *target)
    }

    /// 立刻收敛到目标值，用于面板隐藏这类「不等动画」的场合。
    pub fn settle(&mut self) {
        self.values.copy_from_slice(&self.targets);
    }

    /// 清空全部控件（视图切换、面板隐藏时调用）。
    pub fn clear(&mut self) {
        self.values.clear();
        self.targets.clear();
        self.last = None;
    }
}

impl std::fmt::Debug for HoverSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HoverSet")
            .field("slots", &self.values.len())
            .field("animating", &self.is_animating())
            .finish()
    }
}

/// 一组连续量的平滑跟随：每个槽位各自朝自己的目标值收敛。
///
/// 开关的滑块位置、进度环的填充比例都是「0 到 1 之间的连续量」，
/// 直接跳变会让状态切换显得生硬。与 [`HoverSet`] 的区别是目标值来自
/// 数据本身（例如开关是否开启），而不是「指针落在第几个控件上」。
pub struct ValueSet {
    values: Vec<f32>,
    targets: Vec<f32>,
    spec: MotionSpec,
    /// 上一帧时间；`None` 表示还没推进过。
    last: Option<Instant>,
}

impl ValueSet {
    pub fn new(spec: MotionSpec) -> Self {
        Self {
            values: Vec::new(),
            targets: Vec::new(),
            spec,
            last: None,
        }
    }

    /// 第 `index` 个槽位的当前值。
    pub fn value(&self, index: usize) -> f32 {
        self.values.get(index).copied().unwrap_or(0.0)
    }

    /// 全部当前值，按槽位下标索引。
    pub fn values(&self) -> &[f32] {
        &self.values
    }

    /// 同步目标并推进一帧，返回是否还有过渡在跑。
    ///
    /// `targets` 的长度即槽位数量，长度变化时自动伸缩。
    pub fn sync(&mut self, targets: &[f32], now: Instant) -> bool {
        self.values.resize(targets.len(), 0.0);
        self.targets.clear();
        self.targets.extend_from_slice(targets);
        let dt = match self.last {
            Some(last) => now.saturating_duration_since(last).as_secs_f32(),
            None => 0.0,
        };
        self.last = Some(now);
        for (value, target) in self.values.iter_mut().zip(&self.targets) {
            self.spec.follow(value, *target, dt);
        }
        self.is_animating()
    }

    /// 有没有槽位还没收敛到目标值。
    pub fn is_animating(&self) -> bool {
        self.values
            .iter()
            .zip(&self.targets)
            .any(|(value, target)| *value != *target)
    }

    /// 立刻收敛到目标值。
    pub fn settle(&mut self) {
        self.values.copy_from_slice(&self.targets);
    }

    /// 清空全部槽位。
    pub fn clear(&mut self) {
        self.values.clear();
        self.targets.clear();
        self.last = None;
    }
}

impl std::fmt::Debug for ValueSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ValueSet")
            .field("slots", &self.values.len())
            .field("animating", &self.is_animating())
            .finish()
    }
}

/// 单个控件的交互反馈进度：悬停与按下各一条曲线。
///
/// 只描述「进度」而不描述「画什么」，绘制层据此决定状态层的浓度：
/// 悬停满进度等价于 `WidgetState::Hover`，再叠满按下进度等价于 `Press`。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Feedback {
    pub hover: f32,
    pub press: f32,
}

impl Feedback {
    /// 静止：既没悬停也没按下。
    pub const REST: Self = Self {
        hover: 0.0,
        press: 0.0,
    };
    /// 完全悬停、未按下。
    pub const HOVER: Self = Self {
        hover: 1.0,
        press: 0.0,
    };
    /// 悬停且完全按下。
    pub const PRESS: Self = Self {
        hover: 1.0,
        press: 1.0,
    };

    /// 由布尔悬停构造：给还没接入平滑驱动的组件兜底，像素结果与旧接口一致。
    pub fn from_hover(hovered: bool) -> Self {
        if hovered {
            Self::HOVER
        } else {
            Self::REST
        }
    }
}

/// 按下曲线的加速倍率：按下比悬停更快贴合指针。
const PRESS_RATE: f32 = 2.5;

/// 多控件的反馈进度集：悬停与按下各自平滑，全部收敛后不再请求帧。
///
/// 与 [`HoverSet`] 的区别是它能同时表达「悬停中」和「按下中」两种状态，
/// 从而让按钮在点击瞬间也有连续过渡，而不是从悬停直接跳到按下。
pub struct FeedbackSet {
    hover: HoverSet,
    press: HoverSet,
}

impl FeedbackSet {
    pub fn new(spec: MotionSpec) -> Self {
        Self {
            hover: HoverSet::new(spec),
            press: HoverSet::new(spec.snappier(PRESS_RATE)),
        }
    }

    /// 第 `index` 个控件的反馈进度。
    pub fn get(&self, index: usize) -> Feedback {
        Feedback {
            hover: self.hover.value(index),
            press: self.press.value(index),
        }
    }

    /// 全部悬停进度，按控件下标索引。
    pub fn hover(&self) -> &[f32] {
        self.hover.values()
    }

    /// 全部按下进度，按控件下标索引。
    pub fn press(&self) -> &[f32] {
        self.press.values()
    }

    /// 同步目标并推进一帧，返回是否还有动画在跑。
    pub fn sync(
        &mut self,
        count: usize,
        hovered: Option<usize>,
        pressed: Option<usize>,
        now: Instant,
    ) -> bool {
        let hover = self.hover.sync(count, hovered, now);
        let press = self.press.sync(count, pressed, now);
        hover || press
    }

    pub fn is_animating(&self) -> bool {
        self.hover.is_animating() || self.press.is_animating()
    }

    /// 立刻收敛到目标值。
    pub fn settle(&mut self) {
        self.hover.settle();
        self.press.settle();
    }

    /// 清空全部控件。
    pub fn clear(&mut self) {
        self.hover.clear();
        self.press.clear();
    }
}

impl std::fmt::Debug for FeedbackSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedbackSet")
            .field("slots", &self.hover.values().len())
            .field("animating", &self.is_animating())
            .finish()
    }
}
