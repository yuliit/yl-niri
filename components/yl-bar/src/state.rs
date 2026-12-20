//! 状态栏的交互状态：悬停、按下与反馈动画。
//!
//! 数据部分（标题、时钟、电池、窗口、工作区、托盘）由主循环按采样结果填；
//! 交互部分只记「指针在哪个区域」，反馈进度交给 [`FeedbackSet`] 插值。动画
//! 收敛后 [`BarState::sync`] 返回 `false`，主循环立刻回到阻塞，静止零 CPU。
//!
//! 反馈分成四组独立集合：三块岛屿固定三个槽位，窗口胶囊、工作区胶囊与托盘
//! 图标各占一组，数量随内容伸缩，这样开关窗口不会打乱岛屿的动画进度。

use std::time::Instant;

use yl_core::niri::Window;
use yl_core::png::Image;
use yl_ui::{Feedback, FeedbackSet, MotionSpec};
use yl_wayland::WorkspaceInfo;

use crate::layout::Region;
use crate::power::Battery;
use crate::status::TrayItem;
use crate::tray;

/// 岛屿固定三个槽位：标题、时钟、电池。
const ISLAND_SLOTS: usize = 3;

/// 一帧状态栏的全部状态。
pub struct BarState {
    pub title: String,
    pub clock: String,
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
            title: String::new(),
            clock: String::new(),
            battery: None,
            windows: Vec::new(),
            window_icons: Vec::new(),
            workspaces: Vec::new(),
            tray: Vec::new(),
            tray_icons: Vec::new(),
            tray_open: false,
            hover: None,
            press: None,
            islands: FeedbackSet::new(spec),
            window_chips: FeedbackSet::new(spec),
            pills: FeedbackSet::new(spec),
            icons: FeedbackSet::new(spec),
        }
    }

    /// 更新悬停区域；返回是否真的变了，变了才需要重绘。
    pub fn set_hover(&mut self, hover: Option<Region>) -> bool {
        if self.hover == hover {
            return false;
        }
        self.hover = hover;
        true
    }

    /// 记录应用托盘浮层的展开状态；变了才需要重画那个箭头。
    pub fn set_tray_open(&mut self, open: bool) -> bool {
        if self.tray_open == open {
            return false;
        }
        self.tray_open = open;
        true
    }

    /// 记录按下区域。
    pub fn set_press(&mut self, press: Option<Region>) -> bool {
        if self.press == press {
            return false;
        }
        self.press = press;
        true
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
        if self.window_icons == icons {
            return false;
        }
        self.window_icons = icons;
        true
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
            if let Some(Region::Window(index) | Region::WindowClose(index)) =
                *region
            {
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
        islands | window_chips | pills | icons
    }

    /// 有没有动画还在跑。
    pub fn is_animating(&self) -> bool {
        self.islands.is_animating()
            || self.window_chips.is_animating()
            || self.pills.is_animating()
            || self.icons.is_animating()
    }

    /// 某个区域的反馈进度。
    pub fn feedback_of(&self, region: Region) -> Feedback {
        match region {
            Region::Title => self.islands.get(0),
            Region::Clock => self.islands.get(1),
            Region::Battery => self.islands.get(2),
            Region::Window(index) | Region::WindowClose(index) => {
                self.window_chips.get(index)
            }
            Region::Workspace(index) => self.pills.get(index),
            Region::Tray(index) => self.icons.get(index),
        }
    }
}

/// 区域落在岛屿集合的哪个槽位。
fn island_slot(region: Option<Region>) -> Option<usize> {
    match region {
        Some(Region::Title) => Some(0),
        Some(Region::Clock) => Some(1),
        Some(Region::Battery) => Some(2),
        _ => None,
    }
}

/// 区域落在窗口胶囊集合的哪个槽位。
///
/// 关闭按钮长在胶囊内部，共用同一格反馈：指针移到关闭按钮上时胶囊也跟着
/// 微微亮起，才不会让人以为鼠标已经飘出了这一格。
fn window_slot(region: Option<Region>) -> Option<usize> {
    match region {
        Some(Region::Window(index) | Region::WindowClose(index)) => Some(index),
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
        state.set_hover(Some(Region::Title));
        assert!(!state.sync(Instant::now()));
        assert_eq!(state.feedback_of(Region::Title).hover, 1.0);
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
        // 悬停窗口胶囊不该顺带点亮中岛或左岛标题。
        assert_eq!(state.feedback_of(Region::Title).hover, 0.0);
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
}
