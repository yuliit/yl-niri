//! Dock 的状态：应用清单、指针位置与反馈动画。
//!
//! 指针位置存两份：离散的图标下标（`hover`，供悬停高亮）与连续坐标（供放大计算）。

use std::time::Instant;

use yl_ui::{change, Feedback, FeedbackSet, MotionSpec, ValueSet};

use crate::apps::DockApp;
use crate::layout::{self, DockLayout};

/// 放大进度的跟随速度相对列表高亮快多少倍。
///
/// 放大必须贴着指针走：沿用列表那档平滑率时，指针快划会让图标明显拖在后面。
const GROW_RATE: f32 = 3.0;

/// 运行小圆点的跟随速度：比悬停快一档，窗口开出来的瞬间圆点就该在。
const DOT_RATE: f32 = 2.0;

/// 一次启动弹跳。
struct Launch {
    /// 弹跳的槽位。套件槽位的位置是写死的，所以下标在整个弹跳期间不会失效。
    index: usize,
    started: Instant,
    /// 最近一次 [`DockState::sync`] 算出来的进度，绘制层直接读。
    progress: f32,
}

/// 一帧 Dock 的状态。
pub struct DockState {
    pub apps: Vec<DockApp>,
    /// 指针下的图标下标。
    pub hover: Option<usize>,
    /// 左键按下的图标下标。
    pub press: Option<usize>,
    /// 指针在表面里的横向位置；指针不在 Dock 上时为 `None`。
    /// 连续长大、连续让位，不会因为「悬停格换了」而整行跳一下。
    pointer: Option<f32>,
    icons: FeedbackSet,
    growth: ValueSet,
    running: ValueSet,
    launch: Option<Launch>,
    /// 动画是否真的会跑。关掉动效时弹跳直接不播，和其余动画一致。
    animated: bool,
}

impl DockState {
    pub fn new(spec: MotionSpec) -> Self {
        Self {
            apps: Vec::new(),
            hover: None,
            press: None,
            pointer: None,
            icons: FeedbackSet::new(spec),
            growth: ValueSet::new(spec.snappier(GROW_RATE)),
            running: ValueSet::new(spec.snappier(DOT_RATE)),
            launch: None,
            animated: spec.animated,
        }
    }

    /// 换一份应用清单，返回清单是否真的变了。
    pub fn set_apps(&mut self, apps: Vec<DockApp>) -> bool {
        if self.apps == apps {
            return false;
        }
        self.apps = apps;
        if self.hover.is_some_and(|index| index >= self.apps.len()) {
            self.hover = None;
        }
        if self.press.is_some_and(|index| index >= self.apps.len()) {
            self.press = None;
        }
        if self
            .launch
            .as_ref()
            .is_some_and(|launch| launch.index >= self.apps.len())
        {
            self.launch = None;
        }
        true
    }

    /// 点下去、图标开始弹跳。
    pub fn launch(&mut self, index: usize) -> bool {
        if index >= self.apps.len() || !self.animated {
            return false;
        }
        self.launch = Some(Launch {
            index,
            started: Instant::now(),
            progress: 0.0,
        });
        true
    }

    /// 指针移到了某个图标（或移出）。
    pub fn set_hover(&mut self, hover: Option<usize>) -> bool {
        change::set_if_changed(&mut self.hover, hover)
    }

    /// 指针的横向位置（或离开 Dock）。
    pub fn set_pointer(&mut self, pointer: Option<f32>) -> bool {
        change::set_if_changed(&mut self.pointer, pointer)
    }

    /// 左键按下 / 松开。
    pub fn set_press(&mut self, press: Option<usize>) -> bool {
        change::set_if_changed(&mut self.press, press)
    }

    /// 推进一帧动画，返回是否还有动画在跑。
    /// 表面还没 configure 时传 `None`，此时指针也不可能在 Dock 上。
    pub fn sync(&mut self, base: Option<&DockLayout>, now: Instant) -> bool {
        let mut animating =
            self.icons
                .sync(self.apps.len(), self.hover, self.press, now);

        // 小圆点：窗口开出来就长出来，最后一个窗口关掉就缩回去。
        let dots: Vec<f32> = self
            .apps
            .iter()
            .map(|app| if app.running() { 1.0 } else { 0.0 })
            .collect();
        animating |= self.running.sync(&dots, now);

        if let Some(launch) = &mut self.launch {
            let elapsed = now.saturating_duration_since(launch.started);
            launch.progress =
                elapsed.as_secs_f32() * 1000.0 / layout::BOUNCE_MS as f32;
            if launch.progress >= 1.0 {
                self.launch = None;
            } else {
                animating = true;
            }
        }

        if let Some(base) = base {
            let targets = layout::magnify(base, self.pointer);
            animating |= self.growth.sync(&targets, now);
        }
        animating
    }

    pub fn is_animating(&self) -> bool {
        self.icons.is_animating()
            || self.growth.is_animating()
            || self.running.is_animating()
            || self.launch.is_some()
    }

    /// 第 `index` 个图标的悬停 / 按下进度。
    pub fn feedback(&self, index: usize) -> Feedback {
        self.icons.get(index)
    }

    /// 第 `index` 个图标的放大进度（0 不放大，1 长满）。
    pub fn growth(&self, index: usize) -> f32 {
        self.growth.value(index).clamp(0.0, 1.0)
    }

    /// 第 `index` 个图标运行中小圆点的进度（0 没有，1 满）。
    pub fn dot(&self, index: usize) -> f32 {
        self.running.value(index).clamp(0.0, 1.0)
    }

    /// 第 `index` 个图标因为刚被点下去而离地的高度（像素）。
    pub fn launch_lift(&self, index: usize) -> f32 {
        match &self.launch {
            Some(launch) if launch.index == index => {
                layout::bounce(launch.progress)
            }
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(app_id: &str) -> DockApp {
        DockApp {
            app_id: app_id.to_string(),
            name: app_id.to_string(),
            builtin: None,
            args: Vec::new(),
            exec: Vec::new(),
            windows: Vec::new(),
            focused: false,
        }
    }

    #[test]
    fn setting_the_same_list_reports_no_change() {
        let mut state = DockState::new(MotionSpec::still());
        assert!(state.set_apps(vec![app("a")]));
        assert!(!state.set_apps(vec![app("a")]));
    }

    #[test]
    fn shorter_list_drops_out_of_range_pointer() {
        let mut state = DockState::new(MotionSpec::still());
        state.set_apps(vec![app("a"), app("b"), app("c")]);
        state.set_hover(Some(2));
        state.set_press(Some(2));
        state.set_apps(vec![app("a")]);
        assert_eq!(state.hover, None);
        assert_eq!(state.press, None);
    }

    #[test]
    fn feedback_settles_at_the_target() {
        let mut state = DockState::new(MotionSpec::still());
        state.set_apps(vec![app("a"), app("b")]);
        state.set_hover(Some(0));
        let base = layout::compute(
            yl_ui::geom::Rect::new(
                0.0,
                0.0,
                layout::surface_width(2) as f32,
                layout::HEIGHT as f32,
            ),
            2,
        );
        let mut now = Instant::now();
        for _ in 0..8 {
            now += std::time::Duration::from_millis(16);
            state.sync(Some(&base), now);
        }
        assert!(state.feedback(0).hover > 0.9);
        assert!(state.feedback(1).hover < 0.1);
        assert!(!state.is_animating());
    }

    #[test]
    fn growth_tracks_the_pointer_not_the_hovered_slot() {
        let mut state = DockState::new(MotionSpec::still());
        state.set_apps(vec![app("a"), app("b"), app("c")]);
        let base = layout::compute(
            yl_ui::geom::Rect::new(
                0.0,
                0.0,
                layout::surface_width(3) as f32,
                layout::HEIGHT as f32,
            ),
            3,
        );
        let now = Instant::now();
        // 指针停在第三格中心：只有它长满，左边的邻居按距离衰减。
        state.set_pointer(Some(base.cells[2].center_x()));
        state.sync(Some(&base), now);
        assert!(state.growth(2) > 0.99);
        assert!(state.growth(1) > state.growth(0));
        // 指针离开 Dock：全部收回。
        state.set_pointer(None);
        state.sync(Some(&base), now);
        for index in 0..3 {
            assert!(state.growth(index) < 0.01);
        }
    }

    #[test]
    fn launch_lift_peaks_then_lands() {
        let mut state = DockState::new(MotionSpec {
            animated: true,
            ..MotionSpec::still()
        });
        state.set_apps(vec![app("a"), app("b")]);
        assert!(state.launch(1));
        let mut now = Instant::now();
        // 起跳的那一帧还在地面上，没被点的槽位一动不动。
        state.sync(None, now);
        assert!(state.launch_lift(1) < 0.01);
        assert_eq!(state.launch_lift(0), 0.0);
        // 四分之一程到最高点。
        now += std::time::Duration::from_millis((layout::BOUNCE_MS / 4) as u64);
        state.sync(None, now);
        assert!(state.launch_lift(1) > layout::BOUNCE_H * 0.9);
        // 弹完落地，并且不再请求帧。
        now += std::time::Duration::from_millis(layout::BOUNCE_MS as u64);
        state.sync(None, now);
        assert!(state.launch_lift(1) < 0.01);
        assert!(!state.is_animating());
    }

    #[test]
    fn dots_come_and_go_with_the_window_list() {
        let mut state = DockState::new(MotionSpec::still());
        let mut running = app("a");
        running.windows.push(1);
        state.set_apps(vec![running]);
        state.sync(None, Instant::now());
        // 关掉动效时直接落到终值：有窗口就有圆点。
        assert!((state.dot(0) - 1.0).abs() < 0.01);
        // 窗口关掉后圆点立刻收完，不留残影。
        state.set_apps(vec![app("a")]);
        state.sync(None, Instant::now());
        assert!(state.dot(0) < 0.01);
        assert!(!state.is_animating());
    }

    #[test]
    fn launch_is_skipped_when_motion_is_off() {
        let mut state = DockState::new(MotionSpec::still());
        state.set_apps(vec![app("a")]);
        assert!(!state.launch(0));
        assert!(!state.is_animating());
    }
}
