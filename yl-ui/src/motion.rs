//! 动画原语与帧调度。
//!
//! 组件不起定时器、不做固定频率重绘：所有过渡都由「时间戳 + 弹簧 / 缓动」
//! 算出来，动画收敛后 [`FrameDriver`] 不再请求新帧，静止时 CPU 为 0。
//!
//! - [`Easing`]：缓动曲线，含 Material 3 的强调曲线；
//! - [`Spring`]：刚度与阻尼比可调的弹簧，用于浮层浮出、位移跟随；
//! - [`Tween`]：定长补间，用于透明度、通知进出；
//! - [`MotionSpec`]：把 `config.toml` 的 `[motion]` 变成上面这些原语；
//! - [`FrameDriver`]：决定「这一帧画不画、下一帧什么时候画」。

use std::time::{Duration, Instant};

use crate::geom::{Insets, Radii, Rect};
use crate::paint::Color;
use yl_core::config::Motion as MotionConfig;

/// 弹簧收敛的位置阈值（相对位移量）。
const SETTLE_POSITION: f32 = 0.002;
/// 弹簧收敛的速度阈值（相对位移量每秒）。
const SETTLE_VELOCITY: f32 = 0.01;
/// 单次步进允许的最大时间，防止切回窗口时一帧吃掉整段动画。
const MAX_STEP: f32 = 1.0 / 15.0;
/// 积分子步长，半隐式欧拉在这个尺度下稳定。
const SUBSTEP: f32 = 1.0 / 240.0;

/// 缓动曲线。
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

/// 由 `[motion]` 派生的动画参数。
#[derive(Clone, Copy, Debug)]
pub struct MotionSpec {
    pub animated: bool,
    pub fps: u32,
    pub spring_stiffness: f32,
    pub spring_damping: f32,
    pub list_lerp: f32,
    pub toast_ms: u32,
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
        }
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

    /// 单帧时间片上限，用来把 `dt` 钳到合理范围。
    pub fn max_step(&self) -> f32 {
        MAX_STEP
    }
}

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

/// 入场 / 退场进度：从 `started_at` 起算，按 `duration_ms` 做 ease-out-cubic。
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
    Easing::EaseOutCubic.apply((elapsed / duration_ms as f32).min(1.0))
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn radii_all(r: f32) -> Radii {
        [r; 4]
    }

    #[test]
    fn easing_hits_endpoints() {
        for easing in [
            Easing::Linear,
            Easing::EaseOutCubic,
            Easing::EaseOutExpo,
            Easing::Emphasized,
            Easing::EmphasizedDecelerate,
        ] {
            assert_eq!(easing.apply(0.0), 0.0, "{easing:?} 起点不为 0");
            assert_eq!(easing.apply(1.0), 1.0, "{easing:?} 终点不为 1");
        }
    }

    #[test]
    fn ease_out_curves_are_monotonic_and_front_loaded() {
        for easing in [Easing::EaseOutCubic, Easing::Emphasized] {
            let mut previous = 0.0;
            for step in 0..=100 {
                let t = step as f32 / 100.0;
                let value = easing.apply(t);
                assert!(value >= previous, "{easing:?} 在 t={t} 处回退");
                previous = value;
            }
            assert!(easing.apply(0.5) > 0.5, "{easing:?} 应该先快后慢");
        }
    }

    #[test]
    fn interpolate_covers_geometry_and_color() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(10.0, 20.0, 30.0, 40.0);
        assert_eq!(a.lerp(b, 0.0), a);
        assert_eq!(a.lerp(b, 1.0), b);
        assert_eq!(a.lerp(b, 0.5), Rect::new(5.0, 10.0, 20.0, 25.0));

        let insets = Insets::all(4.0).lerp(Insets::all(8.0), 0.5);
        assert_eq!(insets.top, 6.0);

        let radii = radii_all(4.0).lerp(radii_all(12.0), 0.5);
        assert_eq!(radii[0], 8.0);

        let color = Color::rgb(0, 0, 0).lerp(Color::rgb(255, 255, 255), 0.5);
        assert_eq!(color.r, 128);
    }

    #[test]
    fn spring_converges_to_target() {
        let mut spring = Spring::new(320.0, 0.82, 0.0);
        spring.set_target(1.0);
        for _ in 0..120 {
            spring.step(1.0 / 120.0);
        }
        assert!(spring.is_settled(), "一秒后应停稳");
        assert_eq!(spring.value(), 1.0, "停稳后应吸附到目标");
    }

    #[test]
    fn spring_with_critical_damping_does_not_overshoot() {
        let mut spring = Spring::new(320.0, 1.0, 0.0);
        spring.set_target(1.0);
        for _ in 0..120 {
            let value = spring.step(1.0 / 120.0);
            assert!(value <= 1.0001, "临界阻尼不应过冲：{value}");
        }
    }

    #[test]
    fn spring_with_low_damping_overshoots() {
        let mut spring = Spring::new(320.0, 0.3, 0.0);
        spring.set_target(1.0);
        let mut peak: f32 = 0.0;
        for _ in 0..120 {
            peak = peak.max(spring.step(1.0 / 120.0));
        }
        assert!(peak > 1.02, "低阻尼应有回弹：{peak}");
    }

    #[test]
    fn spring_step_clamps_large_dt() {
        let mut spring = Spring::new(320.0, 0.82, 0.0);
        spring.set_target(100.0);
        spring.step(5.0);
        assert!(spring.value() <= 100.0, "大 dt 不应冲过目标");
    }

    #[test]
    fn settled_spring_ignores_steps() {
        let mut spring = Spring::settled(320.0, 0.82, 1.0);
        assert!(spring.is_settled());
        assert_eq!(spring.step(0.1), 1.0);
    }

    #[test]
    fn tween_reaches_target_at_duration() {
        let mut tween = Tween::new(0.0, 1.0, 200, Easing::EaseOutCubic);
        let half = tween.advance(100.0);
        assert!(half > 0.5, "缓出应超过线性进度：{half}");
        assert!(!tween.done());
        tween.advance(100.0);
        assert!(tween.done());
        assert_eq!(tween.value(), 1.0);
    }

    #[test]
    fn tween_finished_is_still() {
        let tween = Tween::finished(0.6);
        assert!(tween.done());
        assert_eq!(tween.value(), 0.6);
    }

    #[test]
    fn tween_retarget_starts_from_current_value() {
        let mut tween = Tween::new(0.0, 1.0, 200, Easing::Linear);
        tween.advance(100.0);
        let current = tween.value();
        tween.retarget(0.0, 200, Easing::Linear);
        assert_eq!(tween.value(), current);
        assert!(!tween.done());
    }

    #[test]
    fn motion_spec_disables_animation_when_reduce_motion() {
        let mut config = MotionConfig::default();
        config.reduce_motion = true;
        let spec = MotionSpec::from_config(&config);
        assert!(!spec.animated);

        let spring = spec.spring(0.0, 1.0);
        assert!(spring.is_settled());
        assert_eq!(spring.value(), 1.0);

        let tween = spec.tween(0.0, 1.0, 200, Easing::Emphasized);
        assert!(tween.done());
    }

    #[test]
    fn follow_is_frame_rate_independent() {
        let spec = MotionSpec::from_config(&MotionConfig::default());
        let mut at_60 = 0.0;
        let mut at_120 = 0.0;
        for _ in 0..60 {
            spec.follow(&mut at_60, 1.0, 1.0 / 60.0);
        }
        for _ in 0..120 {
            spec.follow(&mut at_120, 1.0, 1.0 / 120.0);
        }
        assert!((at_60 - at_120).abs() < 0.01, "帧率不同结果应接近");
        assert!((at_60 - 1.0).abs() < 0.05, "一秒后应接近目标");
    }

    #[test]
    fn hover_set_rises_toward_target() {
        let spec = MotionSpec::from_config(&MotionConfig::default());
        let mut set = HoverSet::new(spec);
        let start = Instant::now();
        set.sync(3, Some(1), start);
        assert_eq!(set.value(1), 0.0, "首帧只立目标，还没推进");

        let mut now = start;
        for _ in 0..5 {
            now += Duration::from_millis(16);
            set.sync(3, Some(1), now);
        }
        assert!(
            set.value(1) > 0.5,
            "约 80ms 后应过半，实际 {}",
            set.value(1)
        );
        assert!(set.value(1) < 1.0, "此时还不该收敛");
        assert_eq!(set.value(0), 0.0);
        assert!(set.is_animating());
    }

    #[test]
    fn hover_set_settles_and_reports_idle() {
        let spec = MotionSpec::from_config(&MotionConfig::default());
        let mut set = HoverSet::new(spec);
        let start = Instant::now();
        let mut now = start;
        for _ in 0..120 {
            now += Duration::from_millis(16);
            set.sync(2, Some(0), now);
        }
        assert_eq!(set.value(0), 1.0, "两秒足够收敛");
        assert!(!set.is_animating(), "收敛后不应再请求帧");

        // 指针移开，目标归零后同样会收敛
        for _ in 0..120 {
            now += Duration::from_millis(16);
            set.sync(2, None, now);
        }
        assert_eq!(set.value(0), 0.0);
        assert!(!set.is_animating());
    }

    #[test]
    fn hover_set_shrinks_with_fewer_controls() {
        let spec = MotionSpec::from_config(&MotionConfig::default());
        let mut set = HoverSet::new(spec);
        let now = Instant::now();
        set.sync(5, Some(4), now);
        set.sync(2, None, now + Duration::from_millis(16));
        assert_eq!(set.values().len(), 2);
        assert_eq!(set.value(4), 0.0, "越界下标应回落到 0");
    }

    #[test]
    fn hover_set_jumps_when_motion_is_off() {
        let mut set = HoverSet::new(MotionSpec::still());
        let now = Instant::now();
        set.sync(2, Some(0), now);
        set.sync(2, Some(0), now + Duration::from_millis(16));
        assert_eq!(set.value(0), 1.0, "关掉动画后应立刻到位");
        assert!(!set.is_animating());
    }

    #[test]
    fn hover_set_clear_releases_slots() {
        let spec = MotionSpec::from_config(&MotionConfig::default());
        let mut set = HoverSet::new(spec);
        set.sync(4, Some(2), Instant::now());
        assert_eq!(set.values().len(), 4);
        set.clear();
        assert!(set.values().is_empty());
        assert!(!set.is_animating());
    }

    #[test]
    fn feedback_set_tracks_hover_and_press_separately() {
        let spec = MotionSpec::from_config(&MotionConfig::default());
        let mut set = FeedbackSet::new(spec);
        let start = Instant::now();
        set.sync(2, Some(0), Some(1), start);
        assert_eq!(set.get(0), Feedback::REST, "首帧只立目标");
        assert_eq!(set.get(1), Feedback::REST);

        let mut now = start;
        for _ in 0..120 {
            now += Duration::from_millis(16);
            set.sync(2, Some(0), Some(1), now);
        }
        let hovered = set.get(0);
        let pressed = set.get(1);
        assert_eq!(hovered.hover, 1.0, "悬停项应完全悬停");
        assert_eq!(hovered.press, 0.0, "悬停项不应有按下进度");
        assert_eq!(pressed.press, 1.0, "按下项应完全按下");
        assert!(!set.is_animating(), "收敛后不应再请求帧");
    }

    #[test]
    fn feedback_set_press_is_faster_than_hover() {
        let spec = MotionSpec::from_config(&MotionConfig::default());
        let mut set = FeedbackSet::new(spec);
        let start = Instant::now();
        set.sync(1, Some(0), Some(0), start);
        let mut now = start;
        for _ in 0..3 {
            now += Duration::from_millis(16);
            set.sync(1, Some(0), Some(0), now);
        }
        let feedback = set.get(0);
        assert!(
            feedback.press > feedback.hover,
            "同样时间按下应比悬停走得更远：press={} hover={}",
            feedback.press,
            feedback.hover
        );
    }

    #[test]
    fn feedback_set_jumps_when_motion_is_off() {
        let mut set = FeedbackSet::new(MotionSpec::still());
        let now = Instant::now();
        set.sync(1, Some(0), Some(0), now);
        set.sync(1, Some(0), Some(0), now + Duration::from_millis(16));
        assert_eq!(set.get(0), Feedback::PRESS, "关掉动画后应立刻到位");
        assert!(!set.is_animating());
    }

    #[test]
    fn feedback_from_hover_matches_legacy_states() {
        assert_eq!(Feedback::from_hover(false), Feedback::REST);
        assert_eq!(Feedback::from_hover(true), Feedback::HOVER);
        assert_eq!(Feedback::PRESS.hover, Feedback::HOVER.hover);
    }

    #[test]
    fn value_set_follows_targets_independently() {
        let spec = MotionSpec::from_config(&MotionConfig::default());
        let mut set = ValueSet::new(spec);
        let start = Instant::now();
        set.sync(&[0.0, 1.0], start);
        assert!(set.is_animating(), "首帧只立目标");

        let mut now = start;
        for _ in 0..10 {
            now += Duration::from_millis(16);
            set.sync(&[0.0, 1.0], now);
        }
        // 槽位各走各的：本来就在目标上的那一路不该被别的槽位带跑。
        assert_eq!(set.value(0), 0.0, "目标为 0 的槽位应保持不动");
        let second = set.value(1);
        assert!(
            second > 0.0 && second < 1.0,
            "目标为 1 的槽位应在途中：{second}"
        );
    }

    #[test]
    fn value_set_resizes_and_settles() {
        let spec = MotionSpec::from_config(&MotionConfig::default());
        let mut set = ValueSet::new(spec);
        let now = Instant::now();
        set.sync(&[1.0, 0.0, 1.0], now);
        set.settle();
        assert_eq!(set.values(), &[1.0, 0.0, 1.0]);
        assert!(!set.is_animating());

        // 槽位变少后多余的值直接丢弃，不会残留上一个列表的状态。
        set.sync(&[0.0], now + Duration::from_millis(16));
        assert_eq!(set.values().len(), 1, "多余槽位应被裁掉");
        assert!(set.value(0) < 1.0, "保留的槽位朝新目标收敛");
        assert_eq!(set.value(5), 0.0, "越界下标返回 0 而不是 panic");
    }

    #[test]
    fn value_set_jumps_when_motion_is_off() {
        let mut set = ValueSet::new(MotionSpec::still());
        let now = Instant::now();
        set.sync(&[1.0], now);
        set.sync(&[1.0], now + Duration::from_millis(16));
        assert_eq!(set.value(0), 1.0, "关掉动画后应立刻到位");
        assert!(!set.is_animating());
    }

    #[test]
    fn slide_moves_between_indices_and_settles() {
        let spec = MotionSpec::from_config(&MotionConfig::default());
        let mut slide = Slide::new(spec);
        let start = Instant::now();
        slide.sync(3.0, start);
        assert_eq!(slide.value(), 0.0, "首帧只立目标");
        assert!(slide.is_animating());

        let mut now = start;
        for _ in 0..10 {
            now += Duration::from_millis(16);
            slide.sync(3.0, now);
        }
        let middle = slide.value();
        assert!(middle > 0.0 && middle < 3.0, "应在两个下标之间：{middle}");

        for _ in 0..240 {
            now += Duration::from_millis(16);
            slide.sync(3.0, now);
        }
        assert_eq!(slide.value(), 3.0, "两秒足够收敛");
        assert!(!slide.is_animating(), "收敛后不应再请求帧");
    }

    #[test]
    fn slide_jumps_when_motion_is_off() {
        let mut slide = Slide::new(MotionSpec::still());
        let now = Instant::now();
        slide.sync(2.0, now);
        assert_eq!(slide.value(), 2.0, "关掉动画后应立刻到位");
        assert!(!slide.is_animating());
    }

    #[test]
    fn slide_snap_to_lands_without_animation() {
        let spec = MotionSpec::from_config(&MotionConfig::default());
        let mut slide = Slide::new(spec);
        slide.snap_to(4.0);
        assert_eq!(slide.value(), 4.0);
        assert!(!slide.is_animating());
    }

    #[test]
    fn slide_rect_interpolates_between_neighbours() {
        let rects = [
            Rect::new(0.0, 0.0, 100.0, 30.0),
            Rect::new(0.0, 40.0, 100.0, 30.0),
            Rect::new(0.0, 80.0, 100.0, 30.0),
        ];
        assert_eq!(slide_rect(&rects, 0.0), Some(rects[0]));
        assert_eq!(slide_rect(&rects, 2.0), Some(rects[2]));
        let middle = slide_rect(&rects, 1.5).expect("两项之间应有矩形");
        assert_eq!(middle.y, 60.0, "应在第 1、2 项中间");
        assert_eq!(slide_rect(&rects, 9.0), Some(rects[2]), "越界应夹到末项");
        assert_eq!(slide_rect(&[], 0.0), None);
    }

    #[test]
    fn frame_driver_is_idle_without_changes() {
        let mut driver = FrameDriver::new(120);
        let now = Instant::now();
        assert!(driver.begin(now).is_some(), "首帧应该画");
        assert!(driver.idle());
        assert!(driver.begin(now).is_none(), "静止时不应再画");
        assert!(driver.next_in().is_none());
    }

    #[test]
    fn frame_driver_reports_dt_and_schedules_next_frame() {
        let mut driver = FrameDriver::new(120);
        let now = Instant::now();
        driver.request();
        assert_eq!(driver.begin(now), Some(0.0), "首帧没有前一帧");
        driver.request();
        let later = now + Duration::from_millis(8);
        let dt = driver.begin(later).expect("脏了就该画");
        assert!((dt - 0.008).abs() < 1e-4);
        assert!(driver.next_in().is_none());

        driver.set_animating(true);
        assert!(driver.next_in().is_some());
        assert!(!driver.idle());
    }

    #[test]
    fn frame_driver_clamps_long_gaps() {
        let mut driver = FrameDriver::new(60);
        let now = Instant::now();
        driver.request();
        driver.begin(now);
        driver.request();
        let dt = driver
            .begin(now + Duration::from_secs(3))
            .expect("脏了就该画");
        assert!(dt <= MAX_STEP + 1e-6, "长时间挂起后 dt 应被钳位：{dt}");
    }

    #[test]
    fn fps_is_clamped_to_supported_range() {
        let mut driver = FrameDriver::new(1000);
        assert_eq!(driver.fps(), 240);
        driver.set_fps(10);
        assert_eq!(driver.fps(), 30);
    }
}
