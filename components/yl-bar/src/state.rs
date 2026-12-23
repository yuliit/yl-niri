//! 状态栏的交互状态：悬停、按下与反馈动画。
//!
//! 数据部分（时钟、电池、窗口、工作区、托盘）由主循环按采样结果填；
//! 交互部分只记「指针在哪个区域」，反馈进度交给 [`FeedbackSet`] 插值。动画
//! 收敛后 [`BarState::sync`] 返回 `false`，主循环立刻回到阻塞，静止零 CPU。
//!
//! 反馈分成四组独立集合：两端岛屿固定三个槽位，窗口胶囊、工作区胶囊与托盘
//! 图标各占一组，数量随内容伸缩，这样开关窗口不会打乱岛屿的动画进度。

use std::time::Instant;

use yl_core::niri::Window;
use yl_core::png::Image;
use yl_ui::{change, Feedback, FeedbackSet, MotionSpec, ValueSet};
use yl_wayland::WorkspaceInfo;

use crate::layout::Region;
use crate::power::Battery;
use crate::status::TrayItem;
use crate::tray;
use crate::weather::Report;

/// 岛屿固定三个槽位：开始按钮、时钟、电池。
const ISLAND_SLOTS: usize = 3;

/// 一帧状态栏的全部状态。
pub struct BarState {
    pub clock: String,
    /// 时钟旁显示的日期；关闭日期显示时为空串。
    pub date: String,
    /// 最新的天气快照；关闭天气、或还没拉到数据时为 `None`。
    pub weather: Option<Report>,
    pub battery: Option<Battery>,
    /// 当前工作区上已打开的窗口，按 niri 给的顺序排列。
    pub windows: Vec<Window>,
    /// 与 [`Self::windows`] 一一对应的应用图标，缺图标的窗口留 `None`，
    /// 胶囊退回文字。图标只在窗口列表变化时由主循环刷新，绘制时零 IO。
    pub window_icons: Vec<Option<Image>>,
    /// 工作区列表，按合成器给的顺序排列。
    pub workspaces: Vec<WorkspaceInfo>,
    /// 右岛的状态图标，按模块顺序排列。
    pub tray: Vec<TrayItem>,
    /// 系统托盘里第三方应用给的像素图，`TrayKind::App(i)` 按下标取用。
    pub tray_icons: Vec<tray::Icon>,
    /// 应用托盘浮层是否展开：折叠箭头据此决定朝上还是朝下。
    pub tray_open: bool,
    /// 有抽屉挂在这一层上的进度：`0` 没有、`1` 完全附着。
    ///
    /// 玻璃档据此把岛屿收成实心，与抽屉合成一整块；抽屉收起后再放回玻璃。
    /// 由主循环每帧从浮层或面板的进度取来填。
    pub attached: f32,
    /// 抽屉挂在主轴上的哪个位置（表面坐标）：只有盖住这一点的岛屿收光。
    ///
    /// 同样由主循环每帧填好：有浮层时取浮层的挂点，否则取面板的挂点。
    /// 只记主轴一个坐标，横竖条共用同一套判断。
    pub attach_at: Option<f32>,
    /// 浮层的挂点：展开浮层时记下，浮层拆掉后清空。
    pub flyout_at: Option<f32>,
    /// 面板的挂点：收起动画跑完才清空。
    ///
    /// 提前清掉的话，岛屿会在抽屉还在退场时就弹回玻璃，两块看着像互不相干
    /// 的东西。
    panel_at: Option<f32>,
    /// 面板是否挂在这一层上（弹簧的目标值）。
    ///
    /// 面板是独立进程，进退场只能靠 IPC 消息驱动，所以这条进度得单独存一份
    /// 弹簧，不能借用浮层那条。
    panel_attached: bool,
    /// 面板的附着进度：与浮层的进度一起喂给 [`Self::attached`]。
    panel_attach: ValueSet,
    /// 折叠箭头的翻转进度：`0` 指向抽屉方向，`1` 指回去。
    ///
    /// 走弹簧而不是直接按 `tray_open` 换朝向：箭头是旋转 180° 过去的，
    /// 中间几帧要能看到它扫过侧面，直接跳变看着很僵硬。
    tray_flip: ValueSet,
    /// 指针当前悬停的区域。
    pub hover: Option<Region>,
    /// 指针按下的区域；松开时与悬停一致才触发动作。
    pub press: Option<Region>,
    islands: FeedbackSet,
    /// 窗口胶囊的反馈集合：与数据字段 `windows` 区分开，避免同名冲突。
    window_chips: FeedbackSet,
    pills: FeedbackSet,
    icons: FeedbackSet,
}

impl BarState {
    pub fn new(spec: MotionSpec) -> Self {
        Self {
            clock: String::new(),
            date: String::new(),
            weather: None,
            battery: None,
            windows: Vec::new(),
            window_icons: Vec::new(),
            workspaces: Vec::new(),
            tray: Vec::new(),
            tray_icons: Vec::new(),
            tray_open: false,
            attached: 0.0,
            attach_at: None,
            flyout_at: None,
            panel_at: None,
            panel_attached: false,
            panel_attach: ValueSet::new(spec),
            hover: None,
            press: None,
            islands: FeedbackSet::new(spec),
            window_chips: FeedbackSet::new(spec),
            pills: FeedbackSet::new(spec),
            icons: FeedbackSet::new(spec),
            tray_flip: ValueSet::new(spec),
        }
    }

    /// 更新悬停区域；返回是否真的变了，变了才需要重绘。
    pub fn set_hover(&mut self, hover: Option<Region>) -> bool {
        change::set_if_changed(&mut self.hover, hover)
    }

    /// 记录应用托盘浮层的展开状态；变了才需要重画那个箭头。
    pub fn set_tray_open(&mut self, open: bool) -> bool {
        change::set_if_changed(&mut self.tray_open, open)
    }

    /// 记录面板的附着状态与挂点；返回是否需要重画。
    ///
    /// 挂点只在收到新的锚点时更新：收起消息里带的那份锚点跟展开时是同一个，
    /// 但即便没带，也要把旧挂点留到收起动画跑完。
    pub fn set_panel_attach(
        &mut self,
        attached: bool,
        at: Option<f32>,
    ) -> bool {
        let mut changed =
            change::set_if_changed(&mut self.panel_attached, attached);
        if at.is_some() {
            changed |= change::set_if_changed(&mut self.panel_at, at);
        }
        changed
    }

    /// 面板的附着进度：`0` 没有、`1` 完全附着。
    pub fn panel_attach_value(&self) -> f32 {
        self.panel_attach.value(0)
    }

    /// 面板的挂点；收起动画跑完就没了。
    pub fn panel_at(&self) -> Option<f32> {
        self.panel_at
    }

    /// 记录按下区域。
    pub fn set_press(&mut self, press: Option<Region>) -> bool {
        change::set_if_changed(&mut self.press, press)
    }

    /// 替换天气快照；返回是否真的变了。
    ///
    /// 天气由后台线程定时拉取，主循环只在通道里有新快照时才更新这里，
    /// 因此绘制时没有任何网络或子进程开销。
    pub fn set_weather(&mut self, weather: Option<Report>) -> bool {
        change::set_if_changed(&mut self.weather, weather)
    }

    /// 替换窗口列表；返回是否真的变了。
    ///
    /// 窗口关掉后旧的悬停下标可能已经不存在，同样要清掉，避免残影。
    pub fn set_windows(&mut self, windows: Vec<Window>) -> bool {
        if self.windows == windows {
            return false;
        }
        self.windows = windows;
        self.forget_stale_pointer();
        true
    }

    /// 替换窗口图标；返回是否真的变了。
    ///
    /// 图标由主循环在窗口列表变化时重新查表得到，状态栏自身不读文件，
    /// 因此重绘一次的成本只有比较长度与像素。
    pub fn set_window_icons(&mut self, icons: Vec<Option<Image>>) -> bool {
        change::set_if_changed(&mut self.window_icons, icons)
    }

    /// 替换工作区列表；返回是否真的变了。
    ///
    /// 列表变短时旧的悬停下标可能已经不存在，必须清掉，否则反馈集合里会
    /// 留下一格永远亮着的残影。
    pub fn set_workspaces(&mut self, workspaces: Vec<WorkspaceInfo>) -> bool {
        if self.workspaces == workspaces {
            return false;
        }
        self.workspaces = workspaces;
        self.forget_stale_pointer();
        true
    }

    /// 替换托盘图标；返回是否真的变了。
    pub fn set_tray(&mut self, tray: Vec<TrayItem>) -> bool {
        if self.tray == tray {
            return false;
        }
        self.tray = tray;
        self.forget_stale_pointer();
        true
    }

    /// 替换系统托盘的图标快照；返回是否真的变了。
    pub fn set_tray_icons(&mut self, icons: Vec<tray::Icon>) -> bool {
        if self.tray_icons == icons {
            return false;
        }
        self.tray_icons = icons;
        self.forget_stale_pointer();
        true
    }

    /// 指针下标越界时清空悬停与按下。
    fn forget_stale_pointer(&mut self) {
        for region in [&mut self.hover, &mut self.press] {
            if let Some(Region::Window(index)) = *region {
                if index >= self.windows.len() {
                    *region = None;
                }
            }
        }
        if let Some(Region::Workspace(index)) = self.hover {
            if index >= self.workspaces.len() {
                self.hover = None;
            }
        }
        if let Some(Region::Workspace(index)) = self.press {
            if index >= self.workspaces.len() {
                self.press = None;
            }
        }
        if let Some(Region::Tray(index)) = self.hover {
            if index >= self.tray.len() {
                self.hover = None;
            }
        }
        if let Some(Region::Tray(index)) = self.press {
            if index >= self.tray.len() {
                self.press = None;
            }
        }
    }

    /// 推进一帧反馈动画，返回是否还有动画在跑。
    pub fn sync(&mut self, now: Instant) -> bool {
        let islands = self.islands.sync(
            ISLAND_SLOTS,
            island_slot(self.hover),
            island_slot(self.press),
            now,
        );
        let window_chips = self.window_chips.sync(
            self.windows.len(),
            window_slot(self.hover),
            window_slot(self.press),
            now,
        );
        let pills = self.pills.sync(
            self.workspaces.len(),
            pill_slot(self.hover),
            pill_slot(self.press),
            now,
        );
        let icons = self.icons.sync(
            self.tray.len(),
            tray_slot(self.hover),
            tray_slot(self.press),
            now,
        );
        let flip = self
            .tray_flip
            .sync(&[f32::from(u8::from(self.tray_open))], now);
        // 面板那条弹簧与浮层的进度无关：两块浮层各走各的动画，同一条弹簧
        // 两边抢着用，抽屉就会在切换时来回弹。
        let panel = self
            .panel_attach
            .sync(&[f32::from(u8::from(self.panel_attached))], now);
        // 收起动画跑完才丢挂点：提前丢，岛屿会在抽屉还在退场时就弹回玻璃。
        if !self.panel_attached && !self.panel_attach.is_animating() {
            self.panel_at = None;
        }
        islands | window_chips | pills | icons | flip | panel
    }

    /// 折叠箭头的翻转进度：`0` 指向抽屉方向，`1` 指回去。
    pub fn tray_flip(&self) -> f32 {
        self.tray_flip.value(0)
    }

    /// 有没有动画还在跑。
    pub fn is_animating(&self) -> bool {
        self.islands.is_animating()
            || self.window_chips.is_animating()
            || self.pills.is_animating()
            || self.icons.is_animating()
            || self.tray_flip.is_animating()
            || self.panel_attach.is_animating()
    }

    /// 某个区域的反馈进度。
    pub fn feedback_of(&self, region: Region) -> Feedback {
        match region {
            Region::Start => self.islands.get(0),
            Region::Clock => self.islands.get(1),
            Region::Battery => self.islands.get(2),
            Region::Window(index) => self.window_chips.get(index),
            Region::Workspace(index) => self.pills.get(index),
            Region::Tray(index) => self.icons.get(index),
        }
    }
}

/// 区域落在岛屿集合的哪个槽位。
fn island_slot(region: Option<Region>) -> Option<usize> {
    match region {
        Some(Region::Start) => Some(0),
        Some(Region::Clock) => Some(1),
        Some(Region::Battery) => Some(2),
        _ => None,
    }
}

/// 区域落在窗口胶囊集合的哪个槽位。
fn window_slot(region: Option<Region>) -> Option<usize> {
    match region {
        Some(Region::Window(index)) => Some(index),
        _ => None,
    }
}

/// 区域落在工作区胶囊集合的哪个槽位。
fn pill_slot(region: Option<Region>) -> Option<usize> {
    match region {
        Some(Region::Workspace(index)) => Some(index),
        _ => None,
    }
}

/// 区域落在托盘图标集合的哪个槽位。
fn tray_slot(region: Option<Region>) -> Option<usize> {
    match region {
        Some(Region::Tray(index)) => Some(index),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::TrayKind;
    use std::time::Duration;

    fn state() -> BarState {
        BarState::new(MotionSpec::still())
    }

    fn window(id: u64, app_id: &str, focused: bool) -> Window {
        Window {
            id,
            app_id: app_id.to_string(),
            title: app_id.to_string(),
            focused,
            ..Window::default()
        }
    }

    fn workspace(name: &str, active: bool) -> WorkspaceInfo {
        WorkspaceInfo {
            id: name.to_string(),
            name: name.to_string(),
            active,
            ..WorkspaceInfo::default()
        }
    }

    #[test]
    fn hover_only_reports_real_changes() {
        let mut state = state();
        assert!(state.set_hover(Some(Region::Clock)));
        assert!(!state.set_hover(Some(Region::Clock)));
        assert!(state.set_hover(None));
    }

    #[test]
    fn press_is_tracked_separately_from_hover() {
        let mut state = state();
        assert!(state.set_press(Some(Region::Battery)));
        assert_eq!(state.hover, None);
        assert!(state.set_press(None));
        assert!(!state.set_press(None));
    }

    #[test]
    fn still_motion_settles_immediately() {
        let mut state = state();
        state.set_hover(Some(Region::Start));
        assert!(!state.sync(Instant::now()));
        assert_eq!(state.feedback_of(Region::Start).hover, 1.0);
        assert_eq!(state.feedback_of(Region::Clock).hover, 0.0);
    }

    #[test]
    fn workspace_feedback_has_its_own_slots() {
        let mut state = state();
        state.set_workspaces(vec![workspace("1", false), workspace("2", true)]);
        state.set_hover(Some(Region::Workspace(1)));
        assert!(!state.sync(Instant::now()));
        assert_eq!(state.feedback_of(Region::Workspace(1)).hover, 1.0);
        assert_eq!(state.feedback_of(Region::Workspace(0)).hover, 0.0);
        // 悬停胶囊不该顺带点亮中岛。
        assert_eq!(state.feedback_of(Region::Clock).hover, 0.0);
    }

    #[test]
    fn tray_feedback_tracks_icon_index() {
        let mut state = state();
        let item = |kind| TrayItem {
            kind,
            active: true,
            level: 4,
            muted: false,
        };
        state.set_tray(vec![item(TrayKind::Network), item(TrayKind::Tray)]);
        state.set_hover(Some(Region::Tray(0)));
        assert!(!state.sync(Instant::now()));
        assert_eq!(state.feedback_of(Region::Tray(0)).hover, 1.0);
        assert_eq!(state.feedback_of(Region::Tray(1)).hover, 0.0);
        assert_eq!(state.feedback_of(Region::Battery).hover, 0.0);
    }

    #[test]
    fn shrinking_workspaces_drops_stale_hover() {
        let mut state = state();
        state.set_workspaces(vec![workspace("1", true), workspace("2", false)]);
        state.set_hover(Some(Region::Workspace(1)));
        state.set_workspaces(vec![workspace("1", true)]);
        assert_eq!(state.hover, None);
        assert!(!state.sync(Instant::now()));
        assert_eq!(state.feedback_of(Region::Workspace(0)).hover, 0.0);
    }

    #[test]
    fn window_feedback_tracks_chip_index() {
        let mut state = state();
        state.set_windows(vec![
            window(1, "code", true),
            window(2, "yl-term", false),
        ]);
        state.set_hover(Some(Region::Window(1)));
        assert!(!state.sync(Instant::now()));
        assert_eq!(state.feedback_of(Region::Window(1)).hover, 1.0);
        assert_eq!(state.feedback_of(Region::Window(0)).hover, 0.0);
        // 悬停窗口胶囊不该顺带点亮两端的岛屿。
        assert_eq!(state.feedback_of(Region::Start).hover, 0.0);
    }

    #[test]
    fn closing_windows_drops_stale_hover() {
        let mut state = state();
        state.set_windows(vec![
            window(1, "code", true),
            window(2, "yl-term", false),
        ]);
        state.set_hover(Some(Region::Window(1)));
        state.set_windows(vec![window(1, "code", true)]);
        assert_eq!(state.hover, None);
        assert_eq!(state.feedback_of(Region::Window(0)).hover, 0.0);
    }

    #[test]
    fn identical_lists_are_not_reported_as_changes() {
        let mut state = state();
        let list = vec![workspace("1", true)];
        assert!(state.set_workspaces(list.clone()));
        assert!(!state.set_workspaces(list));
    }

    #[test]
    fn panel_attach_settles_and_then_drops_its_point() {
        // 带动画的规格：收起后挂点要撑到弹簧收敛，否则岛屿会在抽屉还在
        // 退场时就弹回玻璃，两块看着像互不相干的东西。
        let mut state = BarState::new(MotionSpec::from_config(
            &yl_core::config::Motion::default(),
        ));
        assert!(state.set_panel_attach(true, Some(120.0)));
        let start = Instant::now();
        let mut now = start;
        state.sync(now);
        // 第一帧只是记下时间基准，值还停在起点；多推几帧才看得出进度。
        for _ in 0..10 {
            now += Duration::from_millis(16);
            state.sync(now);
        }
        assert!(state.panel_attach_value() > 0.0);
        assert_eq!(state.panel_at(), Some(120.0));
        // 收起到一半：挂点还在，进度还没回零。
        assert!(state.set_panel_attach(false, None));
        for _ in 0..3 {
            now += Duration::from_millis(16);
            state.sync(now);
        }
        assert_eq!(state.panel_at(), Some(120.0));
        assert!(state.panel_attach_value() > 0.0);
        // 收敛后挂点跟着消失。
        for _ in 0..300 {
            now += Duration::from_millis(16);
            state.sync(now);
        }
        assert_eq!(state.panel_attach_value(), 0.0);
        assert_eq!(state.panel_at(), None);
        assert!(!state.is_animating());
    }

    #[test]
    fn panel_attach_without_a_point_keeps_the_old_one() {
        // 收起消息可能不带锚点：这时要沿用展开时记下的挂点，不能顺手清掉。
        let mut state = state();
        assert!(state.set_panel_attach(true, Some(88.0)));
        assert!(state.set_panel_attach(false, None));
        assert_eq!(state.panel_at(), Some(88.0));
    }
}
