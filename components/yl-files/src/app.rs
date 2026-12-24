//! 文件管理器组件：窗口生命周期、事件分发与帧提交。
//!
//! 窗口外壳（表面、帧节拍、增量上传、指针拖动）由 `yl-app` 统一提供，这里只
//! 实现 [`yl_app::WindowState`] 的事件回调与绘制。窗口用普通 `xdg_toplevel`，
//! 因此会被 niri 平铺、能进任务列表、也能被用户直接关掉。

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use yl_app::{apply, cursor_rect, Change, Spec, WindowState};
use yl_core::config::{FileSort, FilesView};
use yl_core::keymap::{self, NamedKey};
use yl_core::paths;
use yl_core::proc::{reap, sibling_or_which as sibling};
use yl_ipc::Component;
use yl_ui::pace;
use yl_ui::{
    caret_lit, caret_remaining, load_config, Canvas, DrawerTransition,
    FeedbackSet, MotionSpec, Rect, Shape, Slide, TextEngine, Tokens, TypeScale,
};
use yl_wayland::{CursorRect, PointerButton, TextInputEvent};

use crate::entry::EntryKind;
use crate::layout::{self, Place};
use crate::nav::{Action, Nav};
use crate::ops;
use crate::paint::{self, Button, Hit, Scene};
use crate::prompt::Prompt;

/// 默认窗口尺寸：比终端宽一些，侧栏 + 列表两栏才排得开。
pub const WIDTH: u32 = 1000;
pub const HEIGHT: u32 = 640;

/// 滚轮一格滚几行。
const WHEEL_ROWS: f32 = 3.0;
/// 双击判定窗口：两次左键落在同一行且间隔不超过这个时长。
const DOUBLE_CLICK_MS: u128 = 400;
/// 拖动阈值：按下后指针移动超过这么多像素，才算「拖」而不是「点」。
///
/// 没有阈值的话，手抖一像素就会把一次点击升级成拖动，选中集会被意外搬走。
const DRAG_THRESHOLD: f32 = 6.0;
/// 排序菜单里图标大小的加减步长，以及允许的范围。
///
/// 范围与网格绘制时的钳制一致，保证每一下加减都看得见变化。
const ICON_STEP: f32 = 8.0;
const ICON_MIN: f32 = 32.0;
const ICON_MAX: f32 = 72.0;

/// 右键菜单的目标：决定每个动作作用于谁。
#[derive(Clone, Debug, PartialEq, Eq)]
enum MenuTarget {
    /// 内容区里的某个条目。
    Entry(PathBuf),
    /// 侧栏里的某个快捷入口。
    Place(PathBuf),
    /// 内容区空白处。
    Empty,
}

/// 菜单项动作。文案与危险性由动作自身决定，视图层不关心语义。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuAction {
    Open,
    OpenTerminal,
    CopyPath,
    Copy,
    Cut,
    Paste,
    Rename,
    Delete,
    NewFolder,
    NewFile,
    Refresh,
    /// 列表上是否带扩展名显示。只影响显示，不动磁盘上的名字。
    ToggleExt,
    /// 是否显示隐藏项。整窗的视图开关，入口在搜索框的三点菜单里。
    ToggleHidden,
    /// 把当前目录的绝对路径拷到剪贴板。
    CopyDir,
}

impl MenuAction {
    /// 菜单文案。所有文案都是固定词，不随视图状态变化。
    fn label(self) -> &'static str {
        match self {
            Self::Open => "打开",
            Self::OpenTerminal => "在终端中打开",
            Self::CopyPath => "复制路径",
            Self::Copy => "复制",
            Self::Cut => "剪切",
            Self::Paste => "粘贴",
            Self::Rename => "重命名",
            Self::Delete => "删除",
            Self::NewFolder => "新建文件夹",
            Self::NewFile => "新建文件",
            Self::Refresh => "刷新",
            Self::ToggleExt => "显示扩展名",
            Self::ToggleHidden => "显示隐藏文件",
            Self::CopyDir => "拷贝当前目录",
        }
    }

    /// 危险动作在菜单里用错误色标注。
    fn danger(self) -> bool {
        matches!(self, Self::Delete)
    }
}

/// 文件剪贴板：记住一次复制或剪切的名单，粘贴时从这里取。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Clip {
    paths: Vec<PathBuf>,
    cut: bool,
}

/// 一次进行中的内部拖动。
///
/// 拖动不跨应用（那要走 data device 协议），落地目标只有侧栏入口、列表里
/// 的目录和当前目录本身。这已经覆盖文件管理器最常见的用法，也不必为了拖拽
/// 引一套第三方依赖。
struct Drag {
    /// 指针按下时的窗口坐标，用来判断是否越过阈值。
    start: (f32, f32),
    /// 指针当前位置，浮标贴在这里。
    pos: (f32, f32),
    /// 这一批要拖的条目，越过阈值那一刻才确定。
    paths: Vec<PathBuf>,
    /// 是否已经越过阈值：`false` 时这次按下仍按普通点击处理。
    active: bool,
}

/// 打开中的右键菜单。
struct MenuState {
    geometry: layout::Menu,
    actions: Vec<MenuAction>,
    /// 与 `actions` 一一对应的展示信息，打开菜单时算一次。
    items: Vec<paint::MenuItemView>,
    target: MenuTarget,
    /// 这份菜单是不是从搜索框的三点按钮弹出来的：是的话那颗按钮要点亮。
    from_search: bool,
    hover: Option<usize>,
    press: Option<usize>,
    feedback: FeedbackSet,
    /// 抽屉进度：三点按钮弹出的菜单从按钮那一侧滑出来，右键菜单直接落位。
    drawer: DrawerTransition,
}

/// 打开中的排序菜单。
///
/// 它贴在工具栏的排序按钮下方，是「就地生效」的浮层：点选项不收起，
/// 因此不走右键菜单那套目标 + 动作模型，只记几何与反馈进度。
struct SortMenuState {
    geometry: layout::SortMenu,
    hover: Option<layout::SortHit>,
    press: Option<layout::SortHit>,
    feedback: FeedbackSet,
    /// 抽屉进度：菜单从排序按钮下沿往下拉开，收起时原路推回去。
    drawer: DrawerTransition,
}

struct FilesApp {
    nav: Nav,
    view: FilesView,
    tokens: Tokens,
    shape: Shape,
    scale: TypeScale,
    font: String,
    places: Vec<Place>,
    hover_row: Option<usize>,
    hover_place: Option<usize>,
    hover_tab: Option<usize>,
    hover_tab_close: Option<usize>,
    hover_close: bool,
    hover_button: Option<Button>,
    press_row: Option<usize>,
    press_place: Option<usize>,
    press_tab: Option<usize>,
    press_tab_close: Option<usize>,
    press_close: bool,
    press_button: Option<Button>,
    rows: FeedbackSet,
    places_fb: FeedbackSet,
    tabs_fb: FeedbackSet,
    tab_close_fb: FeedbackSet,
    buttons: FeedbackSet,
    /// 面包屑各段与列头三列的悬停进度。
    crumbs_fb: FeedbackSet,
    header_fb: FeedbackSet,
    close: FeedbackSet,
    /// 当前目录的缩略图缓存；目录变化或文件增删后整批重建。
    thumbs: paint::ThumbCache,
    thumb_limit: u64,
    thumb_max_px: u32,
    /// 网格视图的图标边长，来自配置。
    icon_size: f32,
    /// 上一帧画出的面包屑，事件层用它做命中测试。
    crumbs: Vec<layout::Crumb>,
    /// 打开的标签页，以及当前停在哪一张上。
    tabs: Vec<layout::Tab>,
    active_tab: usize,
    /// 上一帧画出的标签矩形，事件层用它做命中测试。
    tab_rects: Vec<Rect>,
    /// 上一帧画出的搜索框光标位置：输入法拿它贴候选窗。
    search_caret: Option<Rect>,
    hover_crumb: Option<usize>,
    press_crumb: Option<usize>,
    hover_column: Option<layout::Column>,
    press_column: Option<layout::Column>,
    /// 视图切换选中块的滑动位置与目标：0 列表、1 网格。
    view_slide: Slide,
    view_target: f32,
    /// 标签栏选中块的滑动位置与目标，单位是「第几项」。
    tab_slide: Slide,
    tab_target: f32,
    /// 确认框两个按钮的反馈进度。
    dialog_fb: FeedbackSet,
    /// 打开中的确认框。
    prompt: Option<Prompt>,
    /// 动效参数：菜单每次打开都要新建一组反馈进度，需要从这里取。
    spec: MotionSpec,
    hover_dialog: Option<usize>,
    press_dialog: Option<usize>,
    /// 侧栏高亮块的滑动位置，单位是「第几项」，可能是小数。
    place_slide: Slide,
    /// 高亮块的目标项；目录不在快捷入口里时保留上一次的位置，仅隐藏高亮。
    place_target: f32,
    focus_search: bool,
    /// 输入光标：搜索框与确认框共用一条锚点，两处光标相位一致。
    ///
    /// 相位由「距锚点多久」直接算，不靠每帧累加：等待间隔被空闲上限截断
    /// 时，累加式相位会越走越慢，最后停在同一侧不闪。
    caret_anchor: Instant,
    caret_on: bool,
    shift: bool,
    ctrl: bool,
    /// 文件剪贴板；`None` 表示还没有复制或剪切过东西。
    clip: Option<Clip>,
    /// 进行中的拖动；`None` 表示指针没在拖东西。
    drag: Option<Drag>,
    /// 右键菜单；`None` 表示没有打开。
    menu: Option<MenuState>,
    /// 排序菜单；`None` 表示没有打开。
    sort_menu: Option<SortMenuState>,
    /// 上一次左键点击落在哪一行、什么时候，用来识别双击。
    last_click: Option<(usize, Instant)>,
    size: (u32, u32),
    quit: bool,
}

impl FilesApp {
    fn new() -> Self {
        let config = load_config();
        let tokens = Tokens::from_config(&config);
        let shape =
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        let home = paths::expand_tilde(&config.files.home);
        let start = initial_dir(&home);
        let nav = Nav::new(
            start,
            config.files.show_hidden,
            config.files.sort,
            config.files.dirs_first,
        );
        let places = layout::places(&home);
        let tabs = vec![layout::Tab::new(nav.dir.clone())];
        let spec = MotionSpec::from_config(&config.motion);
        Self {
            spec,
            nav,
            view: config.files.view,
            tokens,
            shape,
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            places,
            hover_row: None,
            hover_place: None,
            hover_tab: None,
            hover_tab_close: None,
            hover_close: false,
            hover_button: None,
            press_row: None,
            press_place: None,
            press_tab: None,
            press_tab_close: None,
            press_close: false,
            press_button: None,
            rows: FeedbackSet::new(spec),
            places_fb: FeedbackSet::new(spec),
            tabs_fb: FeedbackSet::new(spec),
            tab_close_fb: FeedbackSet::new(spec),
            buttons: FeedbackSet::new(spec),
            crumbs_fb: FeedbackSet::new(spec),
            header_fb: FeedbackSet::new(spec),
            close: FeedbackSet::new(spec),
            thumbs: paint::ThumbCache::default(),
            thumb_limit: config.files.thumb_limit as u64,
            thumb_max_px: config.files.thumb_max_px,
            icon_size: config.files.icon_size as f32,
            crumbs: Vec::new(),
            tabs,
            active_tab: 0,
            tab_rects: Vec::new(),
            search_caret: None,
            hover_crumb: None,
            press_crumb: None,
            hover_column: None,
            press_column: None,
            view_slide: Slide::new(spec),
            view_target: match config.files.view {
                FilesView::Grid => 1.0,
                _ => 0.0,
            },
            tab_slide: Slide::new(spec),
            tab_target: 0.0,
            dialog_fb: FeedbackSet::new(spec),
            prompt: None,
            hover_dialog: None,
            press_dialog: None,
            place_slide: Slide::new(spec),
            place_target: 0.0,
            focus_search: false,
            caret_anchor: Instant::now(),
            caret_on: true,
            shift: false,
            ctrl: false,
            clip: None,
            drag: None,
            menu: None,
            sort_menu: None,
            last_click: None,
            size: (WIDTH, HEIGHT),
            quit: false,
        }
    }

    fn reload(&mut self) {
        let config = load_config();
        self.tokens = Tokens::from_config(&config);
        self.shape =
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        self.scale = TypeScale::from_base(config.bar.font_size);
        self.font = config.bar.font.clone();
        self.view = config.files.view;
        self.view_target = match self.view {
            FilesView::Grid => 1.0,
            _ => 0.0,
        };
        self.thumb_limit = config.files.thumb_limit as u64;
        self.thumb_max_px = config.files.thumb_max_px;
        self.icon_size = config.files.icon_size as f32;
        self.nav.show_hidden = config.files.show_hidden;
        self.nav.sort = config.files.sort;
        self.nav.dirs_first = config.files.dirs_first;
        self.places = layout::places(&paths::expand_tilde(&config.files.home));
        self.nav.reload();
        self.refresh_thumbs();
        // 快捷入口列表重建过，高亮块直接落到当前目录对应的项。
        if let Some(index) = self.active_place() {
            self.place_target = index as f32;
            self.place_slide.snap_to(self.place_target);
        }
    }

    fn layout(&self) -> layout::Layout {
        layout::compute(self.size.0 as f32, self.size.1 as f32, true)
    }

    fn active_place(&self) -> Option<usize> {
        self.places
            .iter()
            .position(|place| place.path == self.nav.dir)
    }

    fn rows(&self) -> usize {
        layout::visible_rows(&self.layout())
    }

    /// 把当前标签的目录、光标与滚动记回标签里。切走之前调一次。
    fn save_tab(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.dir = self.nav.dir.clone();
            tab.cursor = self.nav.cursor;
            tab.scroll = self.nav.scroll;
        }
    }

    /// 新建标签页：在当前位置再开一张，并把焦点交给它。
    fn open_tab(&mut self) -> bool {
        self.save_tab();
        let dir = self.nav.dir.clone();
        self.tabs.push(layout::Tab::new(dir));
        self.active_tab = self.tabs.len() - 1;
        self.tabs_fb.clear();
        self.hover_tab = Some(self.active_tab);
        self.settle_tab_slide();
        true
    }

    /// 标签增减会让整排矩形一起挪位，这时让选中块直接落到位。
    ///
    /// 只有「在两张已有的纸片之间切换」才值得滑动；新开或关掉一张时，
    /// 整排都在动，滑过去反而像被甩了一下。
    fn settle_tab_slide(&mut self) {
        self.tab_target = self.active_tab as f32;
        self.tab_slide.snap_to(self.tab_target);
    }

    /// 关掉第 `index` 个标签。只剩一个时关掉它等于关窗。
    fn close_tab(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        if self.tabs.len() == 1 {
            self.quit = true;
            return true;
        }
        let active = index == self.active_tab;
        self.tabs.remove(index);
        if index < self.active_tab {
            // 关的是左边那张，当前标签整体左移一格，内容不用重装。
            self.active_tab -= 1;
        } else if active {
            // 当前标签被关掉：优先落到右边那张，没有就落到左边。
            self.active_tab = index.min(self.tabs.len() - 1);
            let tab = self.tabs[self.active_tab].clone();
            if tab.dir != self.nav.dir {
                self.nav.jump_to(tab.dir);
                self.refresh_thumbs();
            }
            self.nav.cursor = tab.cursor;
            self.nav.scroll = tab.scroll;
            self.nav.clamp_cursor();
            self.nav.ensure_visible(self.rows());
        }
        // 标签数变了，旧的矩形与悬停下标都失效。
        self.tab_rects.clear();
        self.hover_tab = None;
        self.hover_tab_close = None;
        self.press_tab = None;
        self.press_tab_close = None;
        self.tabs_fb.clear();
        self.tab_close_fb.clear();
        self.settle_tab_slide();
        true
    }

    /// 切到第 `index` 个标签：先记下当前标签，再把目标标签的位置装回去。
    fn switch_tab(&mut self, index: usize) -> bool {
        if index == self.active_tab || index >= self.tabs.len() {
            return false;
        }
        self.save_tab();
        self.active_tab = index;
        let tab = self.tabs[index].clone();
        if tab.dir != self.nav.dir {
            self.nav.jump_to(tab.dir);
            self.refresh_thumbs();
        }
        self.nav.cursor = tab.cursor;
        self.nav.scroll = tab.scroll;
        self.nav.clamp_cursor();
        self.nav.ensure_visible(self.rows());
        self.reset_feedback();
        // 指针还停在刚点的那张标签上，悬停高亮要跟着恢复。
        self.hover_tab = Some(index);
        // 两张纸片都在原地：高亮块滑过去，与分段控件、侧栏共用一份手感。
        self.tab_target = index as f32;
        true
    }

    fn scene(&self, now: std::time::SystemTime) -> Scene<'_> {
        // 只有真正进入拖动才画浮标：一次普通点击不该在屏幕上留下痕迹。
        let drag = self.drag.as_ref().filter(|drag| drag.active).map(|drag| {
            paint::DragView {
                pos: drag.pos,
                count: drag.paths.len(),
            }
        });
        Scene {
            tokens: &self.tokens,
            shape: &self.shape,
            scale: self.scale,
            nav: &self.nav,
            layout: self.layout(),
            view: self.view,
            places: &self.places,
            active_place: self.active_place(),
            place_pill: self.active_place().map(|_| self.place_slide.value()),
            rows: &self.rows,
            places_fb: &self.places_fb,
            tabs_fb: &self.tabs_fb,
            tab_slide: self.tab_slide.value(),
            tab_close_fb: &self.tab_close_fb,
            buttons: &self.buttons,
            crumbs_fb: &self.crumbs_fb,
            header_fb: &self.header_fb,
            close: self.close.get(0),
            thumbs: &self.thumbs,
            view_pill: self.view_slide.value(),
            icon_size: self.icon_size,
            tabs: &self.tabs,
            active_tab: self.active_tab,
            prompt: self.prompt.as_ref(),
            dialog_fb: &self.dialog_fb,
            focus_search: self.focus_search,
            caret_on: self.caret_on,
            now,
            menu: self.menu.as_ref().map(|menu| paint::MenuView {
                geometry: &menu.geometry,
                items: &menu.items,
                feedback: &menu.feedback,
                progress: menu.drawer.progress(),
            }),
            search_menu_open: self
                .menu
                .as_ref()
                .is_some_and(|menu| menu.from_search),
            sort_menu: self.sort_menu.as_ref().map(|menu| {
                paint::SortMenuView {
                    geometry: &menu.geometry,
                    feedback: &menu.feedback,
                    progress: menu.drawer.progress(),
                }
            }),
            drag,
        }
    }

    /// 处理一次按键，返回是否需要重绘。
    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        if keymap::is_shift(code) {
            self.shift = pressed;
            return false;
        }
        if keymap::is_ctrl(code) {
            self.ctrl = pressed;
            return false;
        }
        if !pressed {
            return false;
        }

        // 拖动进行中：Esc 放弃这一拖，其余按键一律忽略。
        // 拖动中改选中集会让「浮标写着 3 项、实际落地 1 项」这种事发生。
        if self.drag.is_some() {
            if matches!(keymap::named(code), Some(NamedKey::Escape)) {
                self.drag = None;
                return true;
            }
            return false;
        }

        // 确认框是模态的：所有按键先交给它，Esc 取消、Enter 执行。
        if self.prompt.is_some() {
            return match keymap::named(code) {
                Some(NamedKey::Escape) => self.cancel_prompt(),
                Some(NamedKey::Enter) => self.commit_prompt(),
                Some(NamedKey::Backspace) => {
                    if let Some(prompt) = self.prompt.as_mut() {
                        prompt.backspace();
                    }
                    self.restart_caret();
                    true
                }
                _ => match keymap::text(code, self.shift) {
                    Some(ch) => {
                        if let Some(prompt) = self.prompt.as_mut() {
                            prompt.insert(ch);
                        }
                        self.restart_caret();
                        true
                    }
                    None => false,
                },
            };
        }

        // 排序菜单同理：Esc 只关菜单，其余按键先收起再按常规语义处理。
        if self.sort_interactive() {
            if matches!(keymap::named(code), Some(NamedKey::Escape)) {
                return self.close_sort_menu();
            }
            self.close_sort_menu();
        }

        // 菜单打开时，Esc 只关菜单；其余按键先收起菜单，再按常规语义处理，
        // 这样「右键 → 直接按 Delete」这类连贯操作不会被菜单挡住。
        if self.menu_interactive() {
            if matches!(keymap::named(code), Some(NamedKey::Escape)) {
                return self.close_menu();
            }
            self.close_menu();
        }

        // Ctrl+C / Ctrl+X / Ctrl+V：复制、剪切、粘贴。搜索框聚焦时让位给输入。
        if self.ctrl && !self.focus_search {
            let handled = match keymap::text(code, self.shift) {
                Some('a') | Some('A') => {
                    self.nav.select_all();
                    true
                }
                Some('c') | Some('C') => self.copy_selection(false),
                Some('x') | Some('X') => self.copy_selection(true),
                Some('v') | Some('V') => {
                    let dir = self.nav.dir.clone();
                    self.paste_into(dir)
                }
                _ => false,
            };
            if handled {
                return true;
            }
        }

        // 搜索框聚焦时，可打印字符优先进入过滤词。
        if self.focus_search {
            if let Some(ch) = keymap::text(code, self.shift) {
                let mut filter = self.nav.filter.clone();
                filter.insert_char(ch);
                self.nav.set_filter(filter);
                self.restart_caret();
                return true;
            }
            match keymap::named(code) {
                Some(NamedKey::Escape) => {
                    if self.nav.filter.is_empty() {
                        self.focus_search = false;
                    } else {
                        self.nav.set_filter("");
                        self.restart_caret();
                    }
                    return true;
                }
                Some(NamedKey::Backspace) => {
                    let mut filter = self.nav.filter.clone();
                    filter.backspace();
                    self.nav.set_filter(filter);
                    self.restart_caret();
                    return true;
                }
                Some(NamedKey::Enter) => {
                    self.focus_search = false;
                    return true;
                }
                _ => {}
            }
        }

        match keymap::named(code) {
            Some(NamedKey::Escape) => {
                if !self.nav.filter.is_empty() {
                    self.nav.set_filter("");
                } else {
                    self.nav.go_up();
                }
                true
            }
            Some(NamedKey::Enter) => self.activate(),
            Some(NamedKey::Backspace) => self.nav.go_up(),
            Some(NamedKey::Up) => {
                self.step(-1);
                true
            }
            Some(NamedKey::Down) => {
                self.step(1);
                true
            }
            Some(NamedKey::PageUp) => {
                let step = self.rows().max(1) as isize;
                self.step(-step);
                true
            }
            Some(NamedKey::PageDown) => {
                let step = self.rows().max(1) as isize;
                self.step(step);
                true
            }
            Some(NamedKey::Home) => {
                self.jump(0);
                true
            }
            Some(NamedKey::End) => {
                let last = self.nav.visible_len().saturating_sub(1);
                self.jump(last);
                true
            }
            Some(NamedKey::Left) => self.nav.back(),
            Some(NamedKey::Right) => self.nav.forward(),
            Some(NamedKey::Tab) => {
                let next = match self.view {
                    FilesView::Columns | FilesView::List => FilesView::Grid,
                    FilesView::Grid => FilesView::List,
                };
                self.set_view(next)
            }
            Some(NamedKey::Space) => {
                self.focus_search = true;
                self.restart_caret();
                true
            }
            Some(NamedKey::Delete) => self.start_delete(),
            Some(NamedKey::Function(2)) => self.start_rename(),
            _ => {
                if let Some(ch) = keymap::text(code, self.shift) {
                    return match ch {
                        '/' => {
                            self.focus_search = true;
                            self.restart_caret();
                            true
                        }
                        'n' => self.start_new_folder(),
                        '.' => self.toggle_hidden(),
                        _ => false,
                    };
                }
                false
            }
        }
    }

    /// 方向键走一步：Shift 按住时连选，否则只挪光标。
    fn step(&mut self, delta: isize) {
        match self.shift {
            true => self.nav.extend_by(delta),
            false => self.nav.move_by(delta),
        }
        self.nav.ensure_visible(self.rows());
    }

    /// Home / End：Shift 按住时从锚点连选到端点。
    fn jump(&mut self, row: usize) {
        match self.shift {
            true => self.nav.extend_to(row),
            false => self.nav.set_cursor(row),
        }
        self.nav.ensure_visible(self.rows());
    }

    /// 打开光标处的条目。目录就地进入，文件交给编辑器。
    fn activate(&mut self) -> bool {
        match self.nav.activate() {
            None => {
                self.nav.ensure_visible(self.rows());
                true
            }
            Some(Action::Open(path)) => {
                self.nav.message =
                    Some(format!("正在打开 {}", file_label(&path)));
                spawn_app(&path);
                true
            }
            Some(Action::Navigate(_)) => true,
        }
    }

    /// 光标处条目的路径；没有选中时返回 `None`。
    fn current_path(&self) -> Option<PathBuf> {
        self.nav.current().map(|entry| entry.path.clone())
    }

    /// 当前要操作的名单：有选中集就用它，否则退回光标所在的那一条。
    fn selection_paths(&self) -> Vec<PathBuf> {
        let paths = self.nav.selected_paths();
        if !paths.is_empty() {
            return paths;
        }
        self.current_path().into_iter().collect()
    }

    /// 打开新建文件夹确认框。
    fn start_new_folder(&mut self) -> bool {
        let dir = self.nav.dir.clone();
        self.open_prompt(Prompt::new_folder(&dir))
    }

    /// 打开新建文件确认框。默认名带扩展名，回车即建。
    fn start_new_file(&mut self) -> bool {
        let dir = self.nav.dir.clone();
        self.open_prompt(Prompt::new_file(&dir))
    }

    /// 打开重命名确认框；没有选中条目时只提示，不弹框。
    fn start_rename(&mut self) -> bool {
        match self.current_path() {
            Some(path) => self.open_prompt(Prompt::rename(&path)),
            None => {
                self.nav.warn("先选中一个条目");
                true
            }
        }
    }

    /// 打开删除确认框。删除是危险动作，必须先经过这一层确认。
    ///
    /// 多选时整批进框：一次确认删掉选中的全部条目，省得逐个来回。
    fn start_delete(&mut self) -> bool {
        let paths = self.selection_paths();
        if paths.is_empty() {
            self.nav.warn("先选中一个条目");
            return true;
        }
        self.open_prompt(Prompt::delete_many(paths))
    }

    /// 列表上显示 / 收起扩展名。只换显示文字，条目本身与排序都不受影响。
    fn toggle_ext(&mut self) -> bool {
        self.nav.show_ext = !self.nav.show_ext;
        self.reset_feedback();
        true
    }

    /// 显示 / 隐藏隐藏项。隐藏项变化后重新扫描，光标可能落在空处。
    fn toggle_hidden(&mut self) -> bool {
        self.nav.show_hidden = !self.nav.show_hidden;
        self.nav.reload();
        self.refresh_thumbs();
        self.nav.clamp_cursor();
        self.nav.ensure_visible(self.rows());
        self.reset_feedback();
        true
    }

    /// 重建缩略图缓存。目录切换、文件增删、过滤变化后都要调一次。
    fn refresh_thumbs(&mut self) {
        self.thumbs.load(
            &self.nav.entries,
            self.thumb_limit,
            self.thumb_max_px,
        );
    }

    /// 列头只在列表视图里存在，网格视图整块让给格子。
    fn column_at(&self, x: f32, y: f32) -> Option<layout::Column> {
        if matches!(self.view, FilesView::Grid) {
            return None;
        }
        layout::column_at(&self.layout(), x, y)
    }

    /// 列头点击：把排序键换到这一列，光标回到顶部。
    fn sort_by(&mut self, column: layout::Column) -> bool {
        let sort = match column {
            layout::Column::Name => FileSort::Name,
            layout::Column::Size => FileSort::Size,
            layout::Column::Modified => FileSort::Modified,
        };
        self.set_sort(sort)
    }

    /// 换一个排序键：光标与滚动都回到顶部，列表按新键重排。
    fn set_sort(&mut self, sort: FileSort) -> bool {
        if self.nav.sort == sort {
            return false;
        }
        self.nav.sort = sort;
        self.nav.cursor = 0;
        self.nav.scroll = 0.0;
        self.nav.reload();
        self.refresh_thumbs();
        self.reset_feedback();
        true
    }

    /// 图标大小加减一档。菜单保持打开，方便连点到合适的大小。
    fn adjust_icon_size(&mut self, delta: f32) -> bool {
        let next = (self.icon_size + delta).clamp(ICON_MIN, ICON_MAX);
        if next == self.icon_size {
            return false;
        }
        self.icon_size = next;
        true
    }

    /// 切换列表 / 网格视图。视图只是展示状态，切换不动光标与导航历史。
    fn set_view(&mut self, view: FilesView) -> bool {
        let target = match view {
            FilesView::Grid => 1.0,
            _ => 0.0,
        };
        if self.view == view {
            return false;
        }
        self.view = view;
        self.view_target = target;
        self.reset_feedback();
        true
    }

    /// 打开确认框，同时清掉悬停高亮，避免遮罩下的行还在亮。
    fn open_prompt(&mut self, prompt: Prompt) -> bool {
        self.prompt = Some(prompt);
        self.hover_row = None;
        self.hover_place = None;
        self.hover_button = None;
        self.hover_dialog = Some(1);
        self.press_dialog = None;
        self.restart_caret();
        true
    }

    /// 取消确认框。
    fn cancel_prompt(&mut self) -> bool {
        if self.prompt.take().is_none() {
            return false;
        }
        self.hover_dialog = None;
        self.press_dialog = None;
        self.dialog_fb.clear();
        true
    }

    /// 执行确认框里的动作，并把结果写进状态栏。
    fn commit_prompt(&mut self) -> bool {
        let Some(prompt) = self.prompt.take() else {
            return false;
        };
        let (ok, message) = prompt.commit();
        // 先重扫再写提示：reload 成功时会把状态栏清空，顺序反了提示就白写了。
        if ok {
            self.nav.reload();
            self.refresh_thumbs();
            self.nav.clamp_cursor();
            self.nav.ensure_visible(self.rows());
        }
        match ok {
            true => self.nav.say(message),
            false => self.nav.warn(message),
        }
        self.hover_dialog = None;
        self.press_dialog = None;
        self.dialog_fb.clear();
        true
    }

    fn hit(&self, x: f64, y: f64) -> Hit {
        paint::hit(
            &self.layout(),
            &self.nav,
            self.view,
            self.places.len(),
            x as f32,
            y as f32,
        )
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        // 拖动优先：按下之后指针挪过阈值就升级成拖动，悬停暂时冻结。
        if let Some(drag) = self.drag.as_ref() {
            let (start, active) = (drag.start, drag.active);
            let (dx, dy) = (x as f32 - start.0, y as f32 - start.1);
            let distance = (dx * dx + dy * dy).sqrt();
            if !active && distance >= DRAG_THRESHOLD {
                // 名单在升级这一刻才定：按下时的点击语义已经把选中集收敛好。
                let paths = self.selection_paths();
                if let Some(drag) = self.drag.as_mut() {
                    drag.paths = paths;
                    drag.active = !drag.paths.is_empty();
                    drag.pos = (x as f32, y as f32);
                }
                // 拖动中不该再有行悬停高亮：指针此时不属于「浏览」这个语境。
                self.hover_row = None;
                self.hover_place = None;
                return true;
            }
            if let Some(drag) = self.drag.as_mut() {
                drag.pos = (x as f32, y as f32);
            }
            return active;
        }
        // 确认框打开时指针只关心框内两个按钮，底下的行不再响应悬停。
        if self.prompt.is_some() {
            let dialog = self.layout().dialog;
            let hover = dialog_button_at(&dialog, x as f32, y as f32);
            let changed = hover != self.hover_dialog;
            self.hover_dialog = hover;
            return changed;
        }
        // 排序菜单同样是浮层：打开后指针只关心菜单里的块。
        if self.sort_interactive() {
            let hover = self.sort_menu_hit(x, y);
            let Some(menu) = self.sort_menu.as_mut() else {
                return false;
            };
            let changed = hover != menu.hover;
            menu.hover = hover;
            return changed;
        }
        // 菜单是浮层：打开后指针只关心菜单项，底下的行不再高亮。
        if self.menu_interactive() {
            let hover = self.menu_hit(x, y);
            let Some(menu) = self.menu.as_mut() else {
                return false;
            };
            let changed = hover != menu.hover;
            menu.hover = hover;
            return changed;
        }
        let hover_close = layout::close_at(&self.layout(), x as f32, y as f32);
        let hover_tab = layout::tab_at(&self.tab_rects, x as f32, y as f32);
        let hover_tab_close =
            layout::tab_close_at(&self.tab_rects, x as f32, y as f32);
        let hover_crumb = layout::crumb_at(&self.crumbs, x as f32, y as f32);
        let hover_column = self.column_at(x as f32, y as f32);
        let hit = self.hit(x, y);
        let changed = hit.row != self.hover_row
            || hit.place != self.hover_place
            || hit.button != self.hover_button
            || hover_tab != self.hover_tab
            || hover_tab_close != self.hover_tab_close
            || hover_close != self.hover_close
            || hover_crumb != self.hover_crumb
            || hover_column != self.hover_column;
        self.hover_row = hit.row;
        self.hover_place = hit.place;
        self.hover_tab = hover_tab;
        self.hover_tab_close = hover_tab_close;
        self.hover_button = hit.button;
        self.hover_close = hover_close;
        self.hover_crumb = hover_crumb;
        self.hover_column = hover_column;
        changed
    }

    /// 指针按下：记录落点，供松手清空；反馈进度由 [`Self::sync_feedback`] 驱动。
    fn on_press(&mut self, button: PointerButton, x: f64, y: f64) {
        if button != PointerButton::Left {
            return;
        }
        if self.prompt.is_some() {
            let dialog = self.layout().dialog;
            self.press_dialog = dialog_button_at(&dialog, x as f32, y as f32);
            return;
        }
        if self.sort_interactive() {
            let press = self.sort_menu_hit(x, y);
            if let Some(menu) = self.sort_menu.as_mut() {
                menu.press = press;
            }
            return;
        }
        if self.menu_interactive() {
            let press = self.menu_hit(x, y);
            if let Some(menu) = self.menu.as_mut() {
                menu.press = press;
            }
            return;
        }
        let hit = self.hit(x, y);
        // 落在行上就记一个「可能的拖动」：指针挪过阈值才升级成拖动，
        // 挪不过就仍按普通点击处理。名单要等点击语义跑完才算得准，
        // 所以这里只记起点。
        self.drag = hit.row.map(|_| Drag {
            start: (x as f32, y as f32),
            pos: (x as f32, y as f32),
            paths: Vec::new(),
            active: false,
        });
        self.press_row = hit.row;
        self.press_place = hit.place;
        self.press_tab = layout::tab_at(&self.tab_rects, x as f32, y as f32);
        self.press_tab_close =
            layout::tab_close_at(&self.tab_rects, x as f32, y as f32);
        self.press_button = hit.button;
        self.press_crumb = layout::crumb_at(&self.crumbs, x as f32, y as f32);
        self.press_column = self.column_at(x as f32, y as f32);
        self.press_close = layout::close_at(&self.layout(), x as f32, y as f32);
    }

    /// 指针松手：拖动落地，否则清掉按下落点。
    fn on_release(&mut self) -> bool {
        if let Some(drag) = self.drag.take() {
            if drag.active {
                return self.drop_batch(drag);
            }
        }
        let menu_pressed = match self.menu.as_mut() {
            Some(menu) => menu.press.take().is_some(),
            None => false,
        };
        let sort_pressed = match self.sort_menu.as_mut() {
            Some(menu) => menu.press.take().is_some(),
            None => false,
        };
        if self.press_dialog.take().is_some() {
            return true;
        }
        menu_pressed
            | sort_pressed
            | self.press_row.take().is_some()
            | self.press_place.take().is_some()
            | self.press_tab.take().is_some()
            | self.press_tab_close.take().is_some()
            | self.press_button.take().is_some()
            | self.press_crumb.take().is_some()
            | self.press_column.take().is_some()
            | std::mem::take(&mut self.press_close)
    }

    /// 此刻是否有光标要闪：搜索框聚焦，或确认框正等着输入。
    fn caret_active(&self) -> bool {
        self.focus_search
            || self.prompt.as_ref().is_some_and(|prompt| prompt.editable())
    }

    /// 光标相位从「亮」重新计时。
    ///
    /// 聚焦、敲键、弹窗打开之后光标要立刻出现：相位继续沿用旧锚点的话，
    /// 最坏要等一秒才亮，看起来像没响应。
    fn restart_caret(&mut self) {
        self.caret_anchor = Instant::now();
        self.caret_on = true;
    }

    /// 有光标时按时间翻转相位，返回是否发生了变化。
    fn sync_caret(&mut self, now: Instant) -> bool {
        if !self.caret_active() {
            return false;
        }
        let lit = caret_lit(now.duration_since(self.caret_anchor).as_millis());
        if self.caret_on == lit {
            return false;
        }
        self.caret_on = lit;
        true
    }

    /// 静止时的唤醒上限：有光标就掐在翻转点上醒一次。
    ///
    /// 不把整窗抬到 60fps：光标一秒才翻一次，中间那些帧画出来完全一样。
    fn idle_wait(&self, now: Instant) -> u32 {
        if !self.caret_active() {
            return pace::IDLE_WAIT_MS;
        }
        caret_remaining(now.duration_since(self.caret_anchor).as_millis())
            .min(pace::IDLE_WAIT_MS)
    }

    /// 把悬停 / 按下落点推给四组进度集，返回是否还有过渡在跑。
    fn sync_feedback(&mut self, now: Instant) -> bool {
        let caret = self.sync_caret(now);
        let buttons = self.buttons.sync(
            Button::ALL.len(),
            self.hover_button.and_then(Button::index),
            self.press_button.and_then(Button::index),
            now,
        );
        let places = self.places_fb.sync(
            self.places.len(),
            self.hover_place,
            self.press_place,
            now,
        );
        let tabs = self.tabs_fb.sync(
            self.tabs.len(),
            self.hover_tab,
            self.press_tab,
            now,
        );
        let tab_close = self.tab_close_fb.sync(
            self.tabs.len(),
            self.hover_tab_close,
            self.press_tab_close,
            now,
        );
        let rows = self.rows.sync(
            self.row_count(),
            self.hover_row,
            self.press_row,
            now,
        );
        let crumbs = self.crumbs_fb.sync(
            self.crumbs.len(),
            self.hover_crumb,
            self.press_crumb,
            now,
        );
        let header = self.header_fb.sync(
            layout::Column::ALL.len(),
            self.hover_column.map(layout::Column::index),
            self.press_column.map(layout::Column::index),
            now,
        );
        let close = self.close.sync(
            1,
            self.hover_close.then_some(0),
            self.press_close.then_some(0),
            now,
        );
        let dialog =
            self.dialog_fb
                .sync(2, self.hover_dialog, self.press_dialog, now);
        // 当前目录属于某个快捷入口时更新目标；否则保留上一次位置，只隐藏高亮。
        if let Some(index) = self.active_place() {
            self.place_target = index as f32;
        }
        let pill = self.place_slide.sync(self.place_target, now);
        let view = self.view_slide.sync(self.view_target, now);
        let tab_slide = self.tab_slide.sync(self.tab_target, now);
        let (menu, menu_gone) = match self.menu.as_mut() {
            Some(menu) => {
                let drawer = menu.drawer.sync(now);
                let feedback = menu.feedback.sync(
                    menu.actions.len(),
                    menu.hover,
                    menu.press,
                    now,
                );
                (drawer || feedback, menu.drawer.is_gone())
            }
            None => (false, false),
        };
        // 抽屉推到底才把状态摘掉：退场期间必须继续提交帧，否则半截卡片
        // 会在下一帧被整块抹掉。
        if menu_gone {
            self.menu = None;
        }
        let (sort, sort_gone) = match self.sort_menu.as_mut() {
            Some(menu) => {
                let drawer = menu.drawer.sync(now);
                let feedback = menu.feedback.sync(
                    paint::SORT_SLOTS,
                    menu.hover.map(paint::sort_slot),
                    menu.press.map(paint::sort_slot),
                    now,
                );
                (drawer || feedback, menu.drawer.is_gone())
            }
            None => (false, false),
        };
        if sort_gone {
            self.sort_menu = None;
        }
        buttons
            || places
            || tabs
            || tab_close
            || rows
            || crumbs
            || header
            || close
            || dialog
            || pill
            || view
            || tab_slide
            || menu
            || sort
            || caret
    }

    /// 当前视图可悬停的行数：列表按行数，网格按格子数。
    fn row_count(&self) -> usize {
        self.nav.visible_len()
    }

    /// 清空所有悬停 / 按下状态与进度，用于指针离开与目录切换。
    fn reset_feedback(&mut self) {
        self.hover_row = None;
        self.hover_place = None;
        self.hover_tab = None;
        self.hover_tab_close = None;
        self.hover_button = None;
        self.hover_close = false;
        self.hover_crumb = None;
        self.hover_column = None;
        self.press_row = None;
        self.press_place = None;
        self.press_tab = None;
        self.press_tab_close = None;
        self.press_button = None;
        self.press_close = false;
        self.press_crumb = None;
        self.press_column = None;
        self.rows.clear();
        self.places_fb.clear();
        self.tabs_fb.clear();
        self.tab_close_fb.clear();
        self.buttons.clear();
        self.crumbs_fb.clear();
        self.header_fb.clear();
        self.close.clear();
        self.hover_dialog = None;
        self.press_dialog = None;
        self.dialog_fb.clear();
        if let Some(menu) = self.menu.as_mut() {
            menu.hover = None;
            menu.press = None;
            menu.feedback.clear();
        }
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button == PointerButton::Right {
            return self.on_right_click(x, y);
        }
        if button != PointerButton::Left {
            return false;
        }
        if self.prompt.is_some() {
            let dialog = self.layout().dialog;
            return match dialog_button_at(&dialog, x as f32, y as f32) {
                Some(0) => self.cancel_prompt(),
                Some(1) => self.commit_prompt(),
                // 点在卡片外按取消处理，和常见确认框的手感一致。
                _ => {
                    if dialog.card.contains(x as f32, y as f32) {
                        false
                    } else {
                        self.cancel_prompt()
                    }
                }
            };
        }
        // 排序菜单是浮层：点菜单里的一块就地生效，点菜单外只收起，不穿透。
        if self.sort_interactive() {
            return match self.sort_menu_hit(x, y) {
                Some(hit) => self.run_sort_menu(hit),
                None => self.close_sort_menu(),
            };
        }
        // 菜单是浮层：点菜单内执行动作，点菜单外只收起菜单，不穿透到底下的控件，
        // 否则「点空白处关菜单」会顺手改掉选中行。
        if self.menu_interactive() {
            return match self.menu_hit(x, y) {
                Some(index) => self.run_menu(index),
                None => self.close_menu(),
            };
        }
        if layout::close_at(&self.layout(), x as f32, y as f32) {
            self.quit = true;
            return true;
        }
        // 标签栏压在内容区顶部，先于面包屑与行判定；关闭键在标签内部，
        // 判定要排在整张标签之前，否则「点叉」会变成「切过去」。
        if let Some(index) =
            layout::tab_close_at(&self.tab_rects, x as f32, y as f32)
        {
            return self.close_tab(index);
        }
        if let Some(index) = layout::tab_at(&self.tab_rects, x as f32, y as f32)
        {
            return self.switch_tab(index);
        }
        // 面包屑与列头是「一次点击就跳」的快捷入口，先于行与按钮判定。
        if let Some(index) = layout::crumb_at(&self.crumbs, x as f32, y as f32)
        {
            let path = self.crumbs[index].path.clone();
            if let Some(path) = path {
                return self.enter_dir(path);
            }
        }
        if let Some(column) = self.column_at(x as f32, y as f32) {
            return self.sort_by(column);
        }
        let hit = self.hit(x, y);
        if let Some(button) = hit.button {
            match button {
                Button::Back => {
                    self.nav.back();
                }
                Button::Forward => {
                    self.nav.forward();
                }
                Button::NewTab => return self.open_tab(),
                Button::Search => {
                    self.focus_search = true;
                    self.restart_caret();
                }
                Button::SortMenu => return self.open_sort_menu(),
                Button::SearchMenu => return self.open_search_menu(),
                Button::ViewList => return self.set_view(FilesView::List),
                Button::ViewGrid => return self.set_view(FilesView::Grid),
            }
            self.nav.ensure_visible(self.rows());
            return true;
        }
        if let Some(place) = hit.place {
            let target = self.places[place].path.clone();
            self.nav.navigate(target);
            self.refresh_thumbs();
            self.nav.ensure_visible(self.rows());
            return true;
        }
        if let Some(row) = hit.row {
            self.focus_search = false;
            // Shift 连选、Ctrl 加减选。两者都不参与双击判定，
            // 否则「Shift 点第二下」会被当成双击去打开目录。
            if self.shift {
                self.nav.extend_to(row);
                self.last_click = None;
                return true;
            }
            if self.ctrl {
                self.nav.toggle(row);
                self.last_click = None;
                return true;
            }
            // 普通点击：点在已选中的一批里就保住整批，方便接着拖动；
            // 点在别的行上则收敛成只选这一行。
            match self.nav.is_selected(row) && self.nav.selection_len() > 1 {
                true => self.nav.set_focus(row),
                false => self.nav.select_only(row),
            }
            // 单击只选中，双击才打开：目录也必须能被单独选中，
            // 否则「点一下文件夹就跳进去」会让多选与右键目标都变得无从下手。
            let now = Instant::now();
            let double = matches!(
                self.last_click,
                Some((last, at))
                    if last == row
                        && now.duration_since(at).as_millis() <= DOUBLE_CLICK_MS
            );
            // 双击后清空，避免第三下又被算成新一轮双击。
            self.last_click = match double {
                true => None,
                false => Some((row, now)),
            };
            return match double {
                true => self.activate(),
                false => true,
            };
        }
        // 点内容区空白处清掉选中集：多选之后总得有个「反悔」的地方。
        if self.layout().content.contains(x as f32, y as f32) {
            self.nav.clear_selection();
            self.last_click = None;
            return true;
        }
        false
    }

    /// 右键：菜单内再右键只收起，菜单外右键在新落点重开。
    fn on_right_click(&mut self, x: f64, y: f64) -> bool {
        if self.prompt.is_some() {
            return false;
        }
        if self.sort_interactive() {
            return self.close_sort_menu();
        }
        if self.menu_interactive() && self.menu_hit(x, y).is_some() {
            return self.close_menu();
        }
        self.open_menu(x, y)
    }

    /// 在落点打开右键菜单。目标决定菜单项，空白处给出「新建 / 刷新」这类动作。
    fn open_menu(&mut self, x: f64, y: f64) -> bool {
        if self.prompt.is_some() {
            return false;
        }
        let hit = self.hit(x, y);
        let (target, actions) = if let Some(row) = hit.row {
            // 右键点在已选中的一批里就保住整批，菜单里的复制 / 删除作用于全部；
            // 点在别的行上则先收敛成只选这一行。
            match self.nav.is_selected(row) {
                true => self.nav.set_focus(row),
                false => self.nav.select_only(row),
            }
            self.focus_search = false;
            let Some(entry) = self.nav.current() else {
                return false;
            };
            (
                MenuTarget::Entry(entry.path.clone()),
                vec![
                    MenuAction::Open,
                    MenuAction::Cut,
                    MenuAction::Copy,
                    MenuAction::CopyPath,
                    MenuAction::OpenTerminal,
                    MenuAction::Rename,
                    MenuAction::Delete,
                ],
            )
        } else if let Some(place) = hit.place {
            (
                MenuTarget::Place(self.places[place].path.clone()),
                vec![
                    MenuAction::Open,
                    MenuAction::Paste,
                    MenuAction::CopyPath,
                    MenuAction::OpenTerminal,
                ],
            )
        } else if self.layout().content.contains(x as f32, y as f32) {
            // 空白处只给「能在这里动手」的几项：粘贴、新建、刷新。
            // 显示隐藏项属于整窗的视图开关，已经收进标题栏的选项里。
            (
                MenuTarget::Empty,
                vec![
                    MenuAction::Paste,
                    MenuAction::NewFolder,
                    MenuAction::NewFile,
                    MenuAction::Refresh,
                ],
            )
        } else {
            // 工具栏按钮上右键不弹菜单：那里每一项都有直接可点的左键语义。
            return false;
        };
        let items: Vec<paint::MenuItemView> = actions
            .iter()
            .map(|action| paint::MenuItemView {
                label: action.label(),
                danger: action.danger(),
                enabled: self.menu_enabled(*action),
                active: self.menu_active(*action),
            })
            .collect();
        let geometry = layout::menu(
            self.size.0 as f32,
            self.size.1 as f32,
            (x as f32, y as f32),
            actions.len(),
        );
        // 落点本身通常压在第一项上，直接把该项点亮，手感与系统菜单一致。
        let hover = layout::menu_at(&geometry, x as f32, y as f32);
        // 右键菜单贴着指针出现，没有可以拉的锚点，抽屉直接落位。
        let mut drawer = DrawerTransition::new(self.spec);
        drawer.open();
        drawer.settle();
        self.menu = Some(MenuState {
            geometry,
            actions,
            items,
            target,
            from_search: false,
            hover,
            press: None,
            feedback: FeedbackSet::new(self.spec),
            drawer,
        });
        self.hover_row = None;
        self.hover_place = None;
        self.hover_button = None;
        self.hover_close = false;
        self.last_click = None;
        true
    }

    /// 收起菜单：三点菜单原路推回抽屉里，退场跑完才从状态里摘掉；
    /// 右键菜单贴着指针出现，也就在原地消失。
    fn close_menu(&mut self) -> bool {
        let Some(menu) = self.menu.as_mut() else {
            return false;
        };
        if menu.from_search {
            menu.drawer.close();
            menu.hover = None;
            menu.press = None;
        } else {
            self.menu = None;
        }
        true
    }

    /// 打开排序菜单：贴在排序按钮下方，几何按当前窗口算一次。
    fn open_sort_menu(&mut self) -> bool {
        if self.prompt.is_some() {
            return false;
        }
        let geometry = layout::sort_menu(
            self.size.0 as f32,
            self.size.1 as f32,
            self.layout().sort_menu,
            layout::SORT_SORTS,
        );
        let mut drawer = DrawerTransition::new(self.spec);
        drawer.open();
        self.sort_menu = Some(SortMenuState {
            geometry,
            hover: None,
            press: None,
            feedback: FeedbackSet::new(self.spec),
            drawer,
        });
        // 两种浮层互斥：排序菜单打开时右键菜单必须收起。
        self.menu = None;
        self.hover_row = None;
        self.hover_place = None;
        self.hover_button = None;
        self.hover_close = false;
        self.hover_crumb = None;
        self.hover_column = None;
        self.last_click = None;
        true
    }

    /// 收起排序菜单：抽屉原路推回去，退场跑完才摘掉。
    fn close_sort_menu(&mut self) -> bool {
        let Some(menu) = self.sort_menu.as_mut() else {
            return false;
        };
        menu.drawer.close();
        menu.hover = None;
        menu.press = None;
        true
    }

    /// 菜单是否还在接受交互：退场期间仍要画，但不再响应悬停、点击与按键，
    /// 否则推回去的半截卡片还能点，手感会像「已经收起了却仍然有反应」。
    fn menu_interactive(&self) -> bool {
        self.menu.as_ref().is_some_and(|menu| menu.drawer.is_open())
    }

    /// 排序菜单是否还在接受交互。
    fn sort_interactive(&self) -> bool {
        self.sort_menu
            .as_ref()
            .is_some_and(|menu| menu.drawer.is_open())
    }

    /// 命中排序菜单里的哪一块。
    fn sort_menu_hit(&self, x: f64, y: f64) -> Option<layout::SortHit> {
        self.sort_menu.as_ref().and_then(|menu| {
            let (x, y) = menu.drawer.local_point(
                x as f32,
                y as f32,
                menu.geometry.card.h,
            );
            layout::sort_menu_at(&menu.geometry, x, y)
        })
    }

    /// 执行排序菜单里的一块：结果就地生效，菜单继续开着。
    fn run_sort_menu(&mut self, hit: layout::SortHit) -> bool {
        match hit {
            layout::SortHit::Smaller => self.adjust_icon_size(-ICON_STEP),
            layout::SortHit::Larger => self.adjust_icon_size(ICON_STEP),
            layout::SortHit::Item(index) => {
                match paint::SORT_OPTIONS.get(index) {
                    Some(sort) => self.set_sort(*sort),
                    // 排序菜单里只剩六档排序方式，显示隐藏文件已经挪进搜索框的选项。
                    None => true,
                }
            }
        }
    }

    /// 命中菜单里的第几项。
    fn menu_hit(&self, x: f64, y: f64) -> Option<usize> {
        self.menu.as_ref().and_then(|menu| {
            let (x, y) = menu.drawer.local_point(
                x as f32,
                y as f32,
                menu.geometry.card.h,
            );
            layout::menu_at(&menu.geometry, x, y)
        })
    }

    /// 菜单项是否可用：粘贴需要剪贴板里真的有东西。
    fn menu_enabled(&self, action: MenuAction) -> bool {
        match action {
            MenuAction::Paste => self.clip.is_some(),
            _ => true,
        }
    }

    /// 开关类菜单项当前是否处于开启状态：开启时菜单里带对勾并换成主色。
    fn menu_active(&self, action: MenuAction) -> bool {
        match action {
            MenuAction::ToggleExt => self.nav.show_ext,
            MenuAction::ToggleHidden => self.nav.show_hidden,
            _ => false,
        }
    }

    /// 打开搜索框三点按钮的菜单：新建 / 刷新 / 拷贝目录，末尾两个是视图开关。
    ///
    /// 这些动作原先散在排序菜单与右键菜单里，收拢到一颗按钮上之后，
    /// 「视图开关 + 当前目录上的操作」有了统一入口，工具栏也不必再排第三颗菜单键。
    /// 开关类项目放在末尾：动作组在上、开关组在下，扫一眼就知道哪几项会记住状态。
    fn open_search_menu(&mut self) -> bool {
        if self.prompt.is_some() {
            return false;
        }
        let actions = vec![
            MenuAction::NewFolder,
            MenuAction::NewFile,
            MenuAction::Refresh,
            MenuAction::CopyDir,
            MenuAction::ToggleExt,
            MenuAction::ToggleHidden,
        ];
        let items: Vec<paint::MenuItemView> = actions
            .iter()
            .map(|action| paint::MenuItemView {
                label: action.label(),
                danger: action.danger(),
                enabled: self.menu_enabled(*action),
                active: self.menu_active(*action),
            })
            .collect();
        let button = self.layout().search_menu;
        // 菜单右边缘与按钮对齐，从框的正下方展开：它属于那颗按钮，
        // 不该像右键菜单那样从指针处冒出。
        let geometry = layout::menu(
            self.size.0 as f32,
            self.size.1 as f32,
            (
                button.right() - layout::MENU_W,
                button.bottom() + layout::GAP,
            ),
            actions.len(),
        );
        let mut drawer = DrawerTransition::new(self.spec);
        drawer.open();
        self.menu = Some(MenuState {
            geometry,
            actions,
            items,
            target: MenuTarget::Empty,
            from_search: true,
            // 落点不在菜单里，打开时不该有任何一项预先点亮。
            hover: None,
            press: None,
            feedback: FeedbackSet::new(self.spec),
            drawer,
        });
        // 两种浮层互斥：三点菜单打开时排序菜单必须收起。
        self.sort_menu = None;
        self.hover_row = None;
        self.hover_place = None;
        self.hover_button = None;
        self.hover_close = false;
        self.last_click = None;
        true
    }

    /// 执行菜单项，菜单随即收起。不可用的项点了只是收起菜单。
    fn run_menu(&mut self, index: usize) -> bool {
        let Some(menu) = self.menu.as_ref() else {
            return false;
        };
        let Some(action) = menu.actions.get(index).copied() else {
            return true;
        };
        if !menu
            .items
            .get(index)
            .map(|item| item.enabled)
            .unwrap_or(false)
        {
            return true;
        }
        let target = menu.target.clone();
        // 动作立刻生效，菜单走抽屉退场：选完就收，与点空白处收起是同一段动画。
        self.close_menu();
        match action {
            MenuAction::Open => match target {
                MenuTarget::Entry(path) => self.open_entry(path),
                MenuTarget::Place(path) => self.enter_dir(path),
                MenuTarget::Empty => true,
            },
            MenuAction::OpenTerminal => {
                let dir = match &target {
                    MenuTarget::Entry(path) => match path_is_dir(path) {
                        true => path.clone(),
                        false => path
                            .parent()
                            .map(PathBuf::from)
                            .unwrap_or_else(|| self.nav.dir.clone()),
                    },
                    MenuTarget::Place(path) => path.clone(),
                    MenuTarget::Empty => self.nav.dir.clone(),
                };
                match spawn_terminal(&dir) {
                    true => {
                        self.nav.say(format!("已在 {} 打开终端", dir.display()))
                    }
                    false => self.nav.warn("找不到 yl-term"),
                }
                true
            }
            MenuAction::CopyPath => {
                let path = match &target {
                    MenuTarget::Entry(path) | MenuTarget::Place(path) => {
                        path.display().to_string()
                    }
                    MenuTarget::Empty => self.nav.dir.display().to_string(),
                };
                match copy_text(&path) {
                    true => self.nav.say(format!("已复制路径：{path}")),
                    false => self.nav.warn("复制失败：缺少 wl-copy"),
                }
                true
            }
            MenuAction::Copy | MenuAction::Cut => match &target {
                MenuTarget::Entry(_) => {
                    let cut = matches!(action, MenuAction::Cut);
                    // 打开菜单时已保证光标所在行在选中集里，整批直接取名单。
                    let paths = self.selection_paths();
                    self.copy_entries(paths, cut)
                }
                _ => true,
            },
            MenuAction::Paste => {
                let dir = match &target {
                    MenuTarget::Entry(path) => path
                        .parent()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| self.nav.dir.clone()),
                    MenuTarget::Place(path) => path.clone(),
                    MenuTarget::Empty => self.nav.dir.clone(),
                };
                self.paste_into(dir)
            }
            MenuAction::Rename => self.start_rename(),
            MenuAction::Delete => self.start_delete(),
            MenuAction::ToggleExt => self.toggle_ext(),
            MenuAction::ToggleHidden => self.toggle_hidden(),
            MenuAction::CopyDir => {
                let path = self.nav.dir.display().to_string();
                match copy_text(&path) {
                    true => self.nav.say(format!("已复制当前目录：{path}")),
                    false => self.nav.warn("复制失败：缺少 wl-copy"),
                }
                true
            }
            MenuAction::NewFolder => self.start_new_folder(),
            MenuAction::NewFile => self.start_new_file(),
            MenuAction::Refresh => {
                self.nav.reload();
                self.refresh_thumbs();
                self.nav.clamp_cursor();
                self.nav.ensure_visible(self.rows());
                self.reset_feedback();
                true
            }
        }
    }

    /// 把一批条目放进剪贴板。剪切与复制只差一个标记，粘贴时才决定怎么落地。
    fn copy_entries(&mut self, paths: Vec<PathBuf>, cut: bool) -> bool {
        if paths.is_empty() {
            self.nav.warn("先选中一个条目");
            return true;
        }
        let verb = if cut { "剪切" } else { "复制" };
        self.nav.say(match paths.as_slice() {
            [path] => format!("已{verb} {}", file_label(path)),
            many => format!("已{verb} {} 项", many.len()),
        });
        self.clip = Some(Clip { paths, cut });
        true
    }

    /// 复制 / 剪切当前选中的一批条目。
    fn copy_selection(&mut self, cut: bool) -> bool {
        let paths = self.selection_paths();
        self.copy_entries(paths, cut)
    }

    /// 把剪贴板里的条目粘贴进 `dir`。
    ///
    /// 剪切的条目粘贴成功后清空剪贴板，复制的保留——这样「复制一次、粘贴多处」
    /// 才符合直觉，而「剪切」重复粘贴会立刻变成复制，很容易误伤。
    fn paste_into(&mut self, dir: PathBuf) -> bool {
        let Some(clip) = self.clip.clone() else {
            self.nav.warn("剪贴板是空的");
            return true;
        };
        if !path_is_dir(&dir) {
            self.nav.warn("目标不是目录");
            return true;
        }
        let result = match clip.cut {
            true => ops::move_many(&clip.paths, &dir),
            false => ops::copy_many(&clip.paths, &dir),
        };
        self.report_batch(&result, &dir, clip.cut);
        // 剪切的条目粘成功后从剪贴板里划掉：全部成功就清空，部分失败就只留
        // 失败的那几条，方便再试一次；复制的原样保留，支持粘贴到多处。
        if clip.cut {
            let failed: Vec<PathBuf> =
                result.failed.iter().map(|(path, _)| path.clone()).collect();
            self.clip = match failed.is_empty() {
                true => None,
                false => Some(Clip {
                    paths: failed,
                    cut: true,
                }),
            };
        }
        if self.batch_touches_current(&clip.paths, &dir) {
            self.nav.reload();
            self.refresh_thumbs();
            self.nav.clamp_cursor();
            self.nav.ensure_visible(self.rows());
            self.reset_feedback();
        }
        true
    }

    /// 拖动落地：把这一批条目挪进指针下的目录。
    ///
    /// 目标按「侧栏入口 → 目录行 → 当前目录空白处」的顺序判定；落在工具栏、
    /// 面包屑这些地方就当放弃。按住 Ctrl 时改成复制，与常见文件管理器一致。
    fn drop_batch(&mut self, drag: Drag) -> bool {
        let (x, y) = drag.pos;
        let Some(dir) = self.drop_target(x, y) else {
            return true;
        };
        // 已经在这个目录里的条目跳过：拖回原处不该变成一次自我覆盖。
        let paths: Vec<PathBuf> = drag
            .paths
            .into_iter()
            .filter(|path| path.parent() != Some(dir.as_path()))
            .filter(|path| path != &dir)
            .collect();
        if paths.is_empty() {
            self.nav.say("已经在这个目录里");
            return true;
        }
        let cut = !self.ctrl;
        let result = match cut {
            true => ops::move_many(&paths, &dir),
            false => ops::copy_many(&paths, &dir),
        };
        self.report_batch(&result, &dir, cut);
        if self.batch_touches_current(&paths, &dir) {
            self.nav.reload();
            self.refresh_thumbs();
            self.nav.clamp_cursor();
            self.nav.ensure_visible(self.rows());
        }
        self.reset_feedback();
        true
    }

    /// 把批量结果写进状态栏：全成功算普通提示，有失败就换成错误色。
    fn report_batch(&mut self, result: &ops::Batch, dir: &Path, cut: bool) {
        let (text, bad) = transfer_message(result, dir, cut);
        match bad {
            true => self.nav.warn(text),
            false => self.nav.say(text),
        }
    }

    /// 这一批操作是否动过当前目录的列表。
    ///
    /// 两种情形都得刷新：目标就是当前目录（新条目落地），或源本来就在当前
    /// 目录（剪切 / 拖动把它们挪走了）。只看目标的话，把文件拖进当前目录下
    /// 的子目录之后，列表里会一直留着那条已经不存在的记录。
    fn batch_touches_current(&self, sources: &[PathBuf], dir: &Path) -> bool {
        dir == self.nav.dir
            || sources
                .iter()
                .any(|path| path.parent() == Some(self.nav.dir.as_path()))
    }

    /// 拖动落点对应的目标目录。
    fn drop_target(&self, x: f32, y: f32) -> Option<PathBuf> {
        let hit = self.hit(x as f64, y as f64);
        if let Some(place) = hit.place {
            return Some(self.places[place].path.clone());
        }
        if let Some(row) = hit.row {
            let index = *self.nav.visible().get(row)?;
            let path = &self.nav.entries[index].path;
            return path_is_dir(path).then(|| path.clone());
        }
        let layout = self.layout();
        layout.content.contains(x, y).then(|| self.nav.dir.clone())
    }

    /// 打开一个路径：目录就地进入，文件交给外部程序。
    fn open_entry(&mut self, path: PathBuf) -> bool {
        if path_is_dir(&path) {
            return self.enter_dir(path);
        }
        self.nav.say(format!("正在打开 {}", file_label(&path)));
        spawn_app(&path);
        true
    }

    /// 进入目录并重置与「上一次点击」相关的状态。
    fn enter_dir(&mut self, path: PathBuf) -> bool {
        let changed = self.nav.navigate(path);
        self.refresh_thumbs();
        self.nav.ensure_visible(self.rows());
        self.last_click = None;
        self.reset_feedback();
        changed
    }

    fn on_scroll(&mut self, value: f64) -> bool {
        if value == 0.0 {
            return false;
        }
        let step = if value < 0.0 { WHEEL_ROWS } else { -WHEEL_ROWS };
        let rows = self.rows();
        self.nav.scroll_by(step, rows);
        // 滚动后光标跟着视口走，否则键盘导航会跳回原处。
        let first = self.nav.scroll.round() as usize;
        if self.nav.cursor < first {
            self.nav.set_focus(first);
        } else if rows > 0 && self.nav.cursor >= first + rows {
            self.nav.set_focus(first + rows - 1);
        }
        true
    }
}

/// 批量复制 / 移动之后的一句话：成功多少、失败多少，失败带上第一条原因。
///
/// 第二个返回值说明这是不是坏消息，状态栏据此换用错误色：成功提示刷成红色
/// 会让人以为操作出了问题。
fn transfer_message(
    result: &ops::Batch,
    dir: &Path,
    cut: bool,
) -> (String, bool) {
    let verb = if cut { "移动" } else { "复制" };
    if let (Some(target), 0) = (result.done.first(), result.failed()) {
        return (format!("已{verb} {}", target.display()), false);
    }
    let reason = result
        .failed
        .first()
        .map(|(_, error)| error.to_string())
        .unwrap_or_default();
    match result.ok() {
        0 => (format!("{verb}失败：{reason}"), true),
        done => (
            format!(
                "已{verb} {done} 项到 {}，{} 项失败：{reason}",
                dir.display(),
                result.failed()
            ),
            true,
        ),
    }
}

/// 确认框按钮命中：0 取消、1 确定。
fn dialog_button_at(dialog: &layout::Dialog, x: f32, y: f32) -> Option<usize> {
    if dialog.cancel.contains(x, y) {
        Some(0)
    } else if dialog.confirm.contains(x, y) {
        Some(1)
    } else {
        None
    }
}

pub fn run() -> ExitCode {
    let mut state = FilesApp::new();
    if let Some(path) = std::env::args().nth(1) {
        open_argument(&mut state, &path);
    }
    yl_app::run(
        state,
        Spec {
            component: Component::Files,
            app_id: "yl-files",
            title: "文件管理器",
            base_size: (WIDTH, HEIGHT),
        },
    )
}

impl WindowState for FilesApp {
    fn font(&self) -> &str {
        &self.font
    }

    fn tokens(&self) -> Tokens {
        self.tokens
    }

    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn set_size(&mut self, width: u32, height: u32) {
        self.size = (width, height);
    }

    fn quit(&self) -> bool {
        self.quit
    }

    fn reload(&mut self) {
        FilesApp::reload(self);
        eprintln!("[yl-files] 配置已重载");
    }

    fn on_show(&mut self, view: &str) -> bool {
        if view.is_empty() {
            return false;
        }
        open_argument(self, view);
        true
    }

    fn on_configured(&mut self, _resized: bool) -> bool {
        let rows = self.rows();
        self.nav.ensure_visible(rows);
        false
    }

    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        FilesApp::on_key(self, code, pressed)
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        FilesApp::on_motion(self, x, y)
    }

    fn on_press(&mut self, button: PointerButton, x: f64, y: f64) {
        FilesApp::on_press(self, button, x, y);
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        FilesApp::on_click(self, button, x, y)
    }

    fn on_release(&mut self) -> bool {
        FilesApp::on_release(self)
    }

    fn on_scroll(&mut self, value: f64) -> bool {
        FilesApp::on_scroll(self, value)
    }

    fn reset_feedback(&mut self) {
        FilesApp::reset_feedback(self);
    }

    fn overlay_open(&self) -> bool {
        // 确认框与菜单是浮层，铺在工具栏之上，此时不拖动窗口。
        self.prompt.is_some() || self.menu.is_some()
    }

    fn title_hit(&self, x: f32, y: f32) -> bool {
        layout::title_at(&self.layout(), x, y)
    }

    fn sync_feedback(&mut self, now: Instant) -> bool {
        FilesApp::sync_feedback(self, now)
    }

    fn idle_wait(&mut self, now: Instant) -> u32 {
        FilesApp::idle_wait(self, now)
    }

    fn paint(&mut self, canvas: &mut Canvas, text: &mut TextEngine) {
        let now = std::time::SystemTime::now();
        // 面包屑的宽度只有绘制层量得准，命中测试要用同一份几何，所以每帧
        // 把画出来的结果搬回状态里。
        let geometry = {
            let scene = self.scene(now);
            paint::draw(canvas, text, &scene)
        };
        self.crumbs = geometry.crumbs;
        self.tab_rects = geometry.tabs;
        self.search_caret = geometry.caret;
    }

    fn text_cursor(&self) -> Option<CursorRect> {
        self.search_caret.map(cursor_rect)
    }

    /// 输入法下发的一批结果：只落进搜索框，重命名等对话框的输入各有按键处理。
    fn on_text_input(&mut self, event: &TextInputEvent) -> bool {
        if !self.focus_search {
            return false;
        }
        match apply(&mut self.nav.filter, event) {
            Change::None => false,
            // 预编辑只改画面，命中项不该跟着重排。
            Change::Preedit => true,
            Change::Text => {
                // 与按键输入一致：过滤词一变，光标回到首行、列表从顶部开始。
                self.nav.cursor = 0;
                self.nav.scroll = 0.0;
                self.nav.clamp_cursor();
                self.restart_caret();
                true
            }
        }
    }
}

/// 命令行参数或 IPC 带来的路径：目录直接进入，文件则定位到它所在目录。
fn open_argument(state: &mut FilesApp, path: &str) {
    let target = paths::expand_tilde(path);
    state.nav.open_path(target);
    state.nav.ensure_visible(state.rows());
}

/// 起始目录：配置的 `files.home`，不存在时退回主目录。
fn initial_dir(home: &Path) -> PathBuf {
    if home.is_dir() {
        return home.to_path_buf();
    }
    paths::home()
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("文件")
        .to_string()
}

/// 按文件类型拉起对应组件：图片交给 `yl-pic`，其余交给 `yl-note`；
/// 两个二进制都找不到时退回 `xdg-open`。
fn spawn_app(path: &Path) {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let preferred = if EntryKind::from_name(name, false) == EntryKind::Image {
        "yl-pic"
    } else {
        "yl-note"
    };
    let mut command = if let Some(binary) = sibling(preferred) {
        let mut command = std::process::Command::new(binary);
        command.arg(path);
        command
    } else {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path);
        command
    };
    let _ = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(reap);
}

/// 路径是不是目录；读不到元数据时按「不是目录」处理。
fn path_is_dir(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|meta| meta.is_dir())
        .unwrap_or(false)
}

/// 在指定目录拉起终端窗口。
///
/// `yl-term` 用 `fork` + `execvp` 起 shell，子进程继承自己的当前目录，
/// 因此这里只要把进程的工作目录设成目标目录，终端就落在正确的位置。
fn spawn_terminal(dir: &Path) -> bool {
    let Some(binary) = sibling("yl-term") else {
        return false;
    };
    let mut command = std::process::Command::new(binary);
    command.current_dir(dir);
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(reap)
        .is_ok()
}

/// 把文本放进系统剪贴板。与终端一样走 `wl-copy`，没有这个工具时安静失败。
fn copy_text(text: &str) -> bool {
    use std::io::Write;
    if text.is_empty() {
        return false;
    }
    let mut child = match std::process::Command::new("wl-copy")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    let written = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(text.as_bytes()).is_ok(),
        None => false,
    };
    written && child.wait().map(|status| status.success()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::PlaceKind;
    use yl_ui::palette_from;

    /// 跑够帧数把抽屉推到底：菜单开合是动画，测试里得手动推进时间，
    /// 不然刚点开的那一帧菜单还收在按钮后面。
    fn settle(app: &mut FilesApp) {
        let start = Instant::now();
        for frame in 1..=60 {
            let now = start + std::time::Duration::from_millis(frame * 16);
            app.sync_feedback(now);
        }
    }

    fn temp_dir() -> PathBuf {
        let unique = format!(
            "yl-files-app-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(dir.join("sub")).expect("建测试目录");
        std::fs::write(dir.join("a.txt"), b"x").expect("写测试文件");
        dir
    }

    fn app_in(dir: PathBuf) -> FilesApp {
        let config = yl_core::config::Config::default();
        let palette = palette_from(&config);
        let spec = MotionSpec::from_config(&config.motion);
        let tabs = vec![layout::Tab::new(dir.clone())];
        FilesApp {
            spec,
            nav: Nav::new(dir, false, yl_core::config::FileSort::Name, true),
            view: FilesView::List,
            tokens: Tokens::from_palette(&palette),
            shape: Shape::from_bar(20, 14),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            places: Vec::new(),
            hover_row: None,
            hover_place: None,
            hover_tab: None,
            hover_tab_close: None,
            hover_close: false,
            hover_button: None,
            press_row: None,
            press_place: None,
            press_tab: None,
            press_tab_close: None,
            press_close: false,
            press_button: None,
            rows: FeedbackSet::new(spec),
            places_fb: FeedbackSet::new(spec),
            tabs_fb: FeedbackSet::new(spec),
            tab_close_fb: FeedbackSet::new(spec),
            buttons: FeedbackSet::new(spec),
            crumbs_fb: FeedbackSet::new(spec),
            header_fb: FeedbackSet::new(spec),
            close: FeedbackSet::new(spec),
            thumbs: paint::ThumbCache::default(),
            thumb_limit: 256,
            thumb_max_px: 512,
            icon_size: 64.0,
            crumbs: Vec::new(),
            tabs,
            active_tab: 0,
            tab_rects: Vec::new(),
            search_caret: None,
            hover_crumb: None,
            press_crumb: None,
            hover_column: None,
            press_column: None,
            view_slide: Slide::new(spec),
            view_target: 0.0,
            tab_slide: Slide::new(spec),
            tab_target: 0.0,
            dialog_fb: FeedbackSet::new(spec),
            prompt: None,
            hover_dialog: None,
            press_dialog: None,
            place_slide: Slide::new(spec),
            place_target: 0.0,
            focus_search: false,
            caret_anchor: Instant::now(),
            caret_on: true,
            shift: false,
            ctrl: false,
            clip: None,
            drag: None,
            menu: None,
            sort_menu: None,
            last_click: None,
            size: (WIDTH, HEIGHT),
            quit: false,
        }
    }

    #[test]
    fn place_pill_slides_between_sidebar_entries() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let first = dir.clone();
        let second = dir.join("a.txt");
        app.places = vec![
            Place {
                label: "一",
                path: first.clone(),
                kind: PlaceKind::Home,
            },
            Place {
                label: "二",
                path: second,
                kind: PlaceKind::Documents,
            },
        ];
        app.nav = Nav::new(first, false, yl_core::config::FileSort::Name, true);
        app.place_slide.snap_to(0.0);
        // 切到第二个快捷入口，高亮块应开始滑动而不是直接跳过去。
        app.nav = Nav::new(
            app.places[1].path.clone(),
            false,
            yl_core::config::FileSort::Name,
            true,
        );
        let start = Instant::now();
        assert!(app.sync_feedback(start), "切入口后高亮块应开始滑动");
        let mut now = start;
        let mut middle = 0.0;
        for _ in 0..8 {
            now += std::time::Duration::from_millis(16);
            app.sync_feedback(now);
            middle = app.place_slide.value();
        }
        assert!(
            middle > 0.0 && middle < 1.0,
            "约 130ms 后应仍在两项之间：{middle}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn place_pill_hides_when_directory_is_not_a_place() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        app.places = vec![Place {
            label: "一",
            path: dir.join("nowhere"),
            kind: PlaceKind::Home,
        }];
        assert_eq!(app.active_place(), None);
        assert_eq!(app.scene(std::time::SystemTime::now()).place_pill, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keyboard_navigation_moves_cursor() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        assert!(app.on_key(108, true));
        assert_eq!(app.nav.cursor, 1);
        assert!(app.on_key(103, true));
        assert_eq!(app.nav.cursor, 0);
        assert!(app.on_key(107, true));
        assert!(!app.on_key(105, true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn slash_opens_search_and_typing_filters() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        assert!(app.on_key(53, true));
        assert!(app.focus_search);
        assert!(app.on_key(30, true));
        assert_eq!(app.nav.filter, "a");
        assert_eq!(app.nav.visible_len(), 1);
        assert!(app.on_key(14, true));
        assert_eq!(app.nav.filter, "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tab_toggles_view_mode() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        assert!(app.on_key(15, true));
        assert_eq!(app.view, FilesView::Grid);
        assert!(app.on_key(15, true));
        assert_eq!(app.view, FilesView::List);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_tab_button_opens_a_tab() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let plus = app.layout().new_tab;
        assert!(app.on_click(
            PointerButton::Left,
            plus.center_x() as f64,
            plus.center_y() as f64
        ));
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active_tab, 1, "新标签应立刻成为当前标签");
        assert_eq!(app.nav.dir, dir, "新标签从当前位置开张");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tabs_remember_where_each_one_stopped() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let plus = app.layout().new_tab;
        assert!(app.on_click(
            PointerButton::Left,
            plus.center_x() as f64,
            plus.center_y() as f64
        ));
        // 第二个标签里进到子目录，第一个标签仍停在原处。
        assert!(app.nav.navigate(dir.join("sub")));
        app.refresh_thumbs();
        app.tab_rects = layout::tab_rects(&app.layout(), &[80.0, 80.0]);
        let first = app.tab_rects[0];
        assert!(app.on_click(
            PointerButton::Left,
            first.center_x() as f64,
            first.center_y() as f64
        ));
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.nav.dir, dir, "切回第一个标签应回到它自己的目录");
        let second = app.tab_rects[1];
        assert!(app.on_click(
            PointerButton::Left,
            second.center_x() as f64,
            second.center_y() as f64
        ));
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.nav.dir, dir.join("sub"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tab_close_button_closes_that_tab() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let plus = app.layout().new_tab;
        assert!(app.on_click(
            PointerButton::Left,
            plus.center_x() as f64,
            plus.center_y() as f64
        ));
        app.tab_rects = layout::tab_rects(&app.layout(), &[80.0, 80.0]);
        let first = app.tab_rects[0];
        let close = layout::tab_close_rect(first);
        assert!(app.on_click(
            PointerButton::Left,
            close.center_x() as f64,
            close.center_y() as f64
        ));
        // 点叉只关那一张，不会顺带切过去：当前标签仍是右边那张。
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.nav.dir, dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_the_only_tab_quits() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        app.tab_rects = layout::tab_rects(&app.layout(), &[80.0]);
        let close = layout::tab_close_rect(app.tab_rects[0]);
        assert!(app.on_click(
            PointerButton::Left,
            close.center_x() as f64,
            close.center_y() as f64
        ));
        assert!(app.quit, "最后一张标签关掉等于关窗");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_the_active_tab_loads_the_neighbour() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let plus = app.layout().new_tab;
        assert!(app.on_click(
            PointerButton::Left,
            plus.center_x() as f64,
            plus.center_y() as f64
        ));
        // 第二个标签进到子目录，然后关掉它：应落回第一个标签的目录。
        assert!(app.nav.navigate(dir.join("sub")));
        app.refresh_thumbs();
        app.tab_rects = layout::tab_rects(&app.layout(), &[80.0, 80.0]);
        let close = layout::tab_close_rect(app.tab_rects[1]);
        assert!(app.on_click(
            PointerButton::Left,
            close.center_x() as f64,
            close.center_y() as f64
        ));
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.nav.dir, dir, "关掉当前标签应装载邻座的内容");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_tabs_slides_the_indicator() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let plus = app.layout().new_tab;
        assert!(app.on_click(
            PointerButton::Left,
            plus.center_x() as f64,
            plus.center_y() as f64
        ));
        // 新开一张时整排都在挪，选中块直接落位，不演滑动。
        assert_eq!(app.tab_slide.value(), 1.0);
        app.tab_rects = layout::tab_rects(&app.layout(), &[80.0, 80.0]);
        let first = app.tab_rects[0];
        assert!(app.on_click(
            PointerButton::Left,
            first.center_x() as f64,
            first.center_y() as f64
        ));
        // 切到已有的另一张才滑动：目标先改，位置留待后续帧追上去。
        assert_eq!(app.tab_target, 0.0);
        assert_eq!(app.tab_slide.value(), 1.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_click_on_row_only_selects() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let rect = layout::row_rect(&app.layout(), 0, 0.0);
        assert!(app.on_click(
            PointerButton::Left,
            rect.center_x() as f64,
            rect.center_y() as f64
        ));
        assert_eq!(app.nav.cursor, 0);
        assert_eq!(app.nav.dir, dir, "单击只选中，不该进入目录");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn double_click_on_row_opens_directory() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let rect = layout::row_rect(&app.layout(), 0, 0.0);
        let x = rect.center_x() as f64;
        let y = rect.center_y() as f64;
        assert!(app.on_click(PointerButton::Left, x, y));
        assert!(app.on_click(PointerButton::Left, x, y));
        assert_eq!(app.nav.dir, dir.join("sub"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clicking_another_row_breaks_the_double_click() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let first = layout::row_rect(&app.layout(), 0, 0.0);
        let second = layout::row_rect(&app.layout(), 1, 0.0);
        let (x0, y0) = (first.center_x() as f64, first.center_y() as f64);
        let (x1, y1) = (second.center_x() as f64, second.center_y() as f64);
        assert!(app.on_click(PointerButton::Left, x0, y0));
        assert!(app.on_click(PointerButton::Left, x1, y1));
        assert!(app.on_click(PointerButton::Left, x0, y0));
        assert_eq!(app.nav.cursor, 0);
        assert_eq!(app.nav.dir, dir, "落点换了行就不算双击");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn right_click_opens_menu_for_the_row() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let rect = layout::row_rect(&app.layout(), 1, 0.0);
        assert!(app.on_click(
            PointerButton::Right,
            rect.center_x() as f64,
            rect.center_y() as f64
        ));
        let menu = app.menu.as_ref().expect("右键应弹出菜单");
        assert_eq!(menu.target, MenuTarget::Entry(dir.join("a.txt")));
        assert_eq!(menu.actions[0], MenuAction::Open);
        assert!(menu.actions.contains(&MenuAction::Delete));
        assert_eq!(app.nav.cursor, 1, "右键应把目标行选中");
        assert_eq!(app.nav.dir, dir, "右键不该进入目录");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn right_click_on_empty_area_offers_blank_actions() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let content = app.layout().content;
        assert!(app.on_click(
            PointerButton::Right,
            content.center_x() as f64,
            content.bottom() as f64 - 4.0
        ));
        let menu = app.menu.as_ref().expect("空白处也应弹出菜单");
        assert_eq!(menu.target, MenuTarget::Empty);
        assert_eq!(menu.actions[0], MenuAction::Paste);
        assert!(!menu.items[0].enabled, "剪贴板为空时粘贴不可用");
        assert_eq!(menu.actions[1], MenuAction::NewFolder);
        assert_eq!(menu.actions[2], MenuAction::NewFile);
        assert_eq!(menu.actions[3], MenuAction::Refresh);
        assert_eq!(
            menu.actions.len(),
            4,
            "隐藏项开关已经收进标题栏，空白菜单不该再有它"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn click_outside_menu_closes_it_without_changing_selection() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let rect = layout::row_rect(&app.layout(), 1, 0.0);
        assert!(app.on_click(
            PointerButton::Right,
            rect.center_x() as f64,
            rect.center_y() as f64
        ));
        assert_eq!(app.nav.cursor, 1);
        let outside = app.layout().new_tab;
        assert!(app.on_click(
            PointerButton::Left,
            outside.center_x() as f64,
            outside.center_y() as f64
        ));
        assert!(app.menu.is_none(), "点菜单外应收起菜单");
        assert_eq!(app.nav.cursor, 1, "收起菜单不该顺带改掉选中行");
        assert_eq!(app.nav.dir, dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn menu_item_click_runs_the_action() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let content = app.layout().content;
        assert!(app.on_click(
            PointerButton::Right,
            content.center_x() as f64,
            content.bottom() as f64 - 4.0
        ));
        let rect = app
            .menu
            .as_ref()
            .and_then(|menu| menu.geometry.items.get(2).copied())
            .expect("空白菜单应有第三项");
        assert!(app.on_click(
            PointerButton::Left,
            rect.center_x() as f64,
            rect.center_y() as f64
        ));
        assert!(app.menu.is_none());
        // 第三项是「新建文件」：直接弹出确认框，默认名带扩展名。
        let prompt = app.prompt.as_ref().expect("应弹出新建文件确认框");
        assert_eq!(prompt.title(), "新建文件");
        assert!(prompt.text.ends_with(".txt"), "默认名应带扩展名");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_menu_puts_view_toggles_last() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let anchor = app.layout().search_menu;
        assert!(app.on_click(
            PointerButton::Left,
            anchor.center_x() as f64,
            anchor.center_y() as f64
        ));
        settle(&mut app);
        let menu = app.menu.as_ref().expect("点三点按钮应打开菜单");
        assert!(menu.from_search, "这份菜单应属于三点按钮");
        // 动作组在上、开关组在下：两个视图开关固定在末尾两项，
        // 「显示扩展名」倒数第二、「显示隐藏文件」倒数第一。
        let labels: Vec<&str> =
            menu.items.iter().map(|item| item.label).collect();
        assert_eq!(
            labels,
            vec![
                "新建文件夹",
                "新建文件",
                "刷新",
                "拷贝当前目录",
                "显示扩展名",
                "显示隐藏文件",
            ]
        );

        let hidden = menu.geometry.items[5];
        assert!(!app.nav.show_hidden);
        assert!(app.on_click(
            PointerButton::Left,
            hidden.center_x() as f64,
            hidden.center_y() as f64
        ));
        assert!(app.nav.show_hidden, "倒数第一项应切换隐藏文件");

        // 选完菜单走抽屉退场，推到底才从状态里摘掉。
        settle(&mut app);
        assert!(app.menu.is_none(), "选完应收起菜单");

        let anchor = app.layout().search_menu;
        assert!(app.on_click(
            PointerButton::Left,
            anchor.center_x() as f64,
            anchor.center_y() as f64
        ));
        settle(&mut app);
        let ext = app
            .menu
            .as_ref()
            .and_then(|menu| menu.geometry.items.get(4).copied())
            .expect("重开菜单后应有倒数第二项");
        assert!(app.nav.show_ext);
        assert!(app.on_click(
            PointerButton::Left,
            ext.center_x() as f64,
            ext.center_y() as f64
        ));
        assert!(!app.nav.show_ext, "倒数第二项应切换扩展名");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ctrl_copy_then_paste_copies_into_the_directory() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let file = layout::row_rect(&app.layout(), 1, 0.0);
        assert!(app.on_click(
            PointerButton::Left,
            file.center_x() as f64,
            file.center_y() as f64
        ));
        app.on_key(29, true);
        assert!(app.on_key(46, true), "Ctrl+C 复制");
        app.on_key(29, false);
        assert_eq!(app.clip.as_ref().map(|clip| clip.cut), Some(false));

        let folder = layout::row_rect(&app.layout(), 0, 0.0);
        let (x, y) = (folder.center_x() as f64, folder.center_y() as f64);
        assert!(app.on_click(PointerButton::Left, x, y));
        assert!(app.on_click(PointerButton::Left, x, y));
        assert_eq!(app.nav.dir, dir.join("sub"));

        app.on_key(29, true);
        assert!(app.on_key(47, true), "Ctrl+V 粘贴");
        app.on_key(29, false);
        assert!(dir.join("sub/a.txt").exists(), "粘贴后应落在子目录");
        assert!(dir.join("a.txt").exists(), "复制不该动源文件");
        assert!(app.clip.is_some(), "复制后剪贴板保留，可以再粘贴一次");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ctrl_cut_then_paste_moves_the_entry() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let file = layout::row_rect(&app.layout(), 1, 0.0);
        assert!(app.on_click(
            PointerButton::Left,
            file.center_x() as f64,
            file.center_y() as f64
        ));
        app.on_key(29, true);
        assert!(app.on_key(45, true), "Ctrl+X 剪切");
        app.on_key(29, false);
        assert_eq!(app.clip.as_ref().map(|clip| clip.cut), Some(true));

        let folder = layout::row_rect(&app.layout(), 0, 0.0);
        let (x, y) = (folder.center_x() as f64, folder.center_y() as f64);
        assert!(app.on_click(PointerButton::Left, x, y));
        assert!(app.on_click(PointerButton::Left, x, y));
        assert_eq!(app.nav.dir, dir.join("sub"));

        app.on_key(29, true);
        assert!(app.on_key(47, true));
        app.on_key(29, false);
        assert!(dir.join("sub/a.txt").exists());
        assert!(!dir.join("a.txt").exists(), "剪切后源文件应消失");
        assert!(app.clip.is_none(), "剪切粘贴后剪贴板清空");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn paste_menu_item_is_enabled_after_copying() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let file = layout::row_rect(&app.layout(), 1, 0.0);
        assert!(app.on_click(
            PointerButton::Right,
            file.center_x() as f64,
            file.center_y() as f64
        ));
        let menu = app.menu.as_ref().expect("条目上右键");
        let index = menu
            .actions
            .iter()
            .position(|action| *action == MenuAction::Copy)
            .expect("条目菜单应有复制");
        let rect = menu.geometry.items[index];
        assert!(app.on_click(
            PointerButton::Left,
            rect.center_x() as f64,
            rect.center_y() as f64
        ));
        assert!(app.clip.is_some());

        let content = app.layout().content;
        assert!(app.on_click(
            PointerButton::Right,
            content.center_x() as f64,
            content.bottom() as f64 - 4.0
        ));
        let menu = app.menu.as_ref().expect("空白处右键");
        assert_eq!(menu.actions[0], MenuAction::Paste);
        assert!(menu.items[0].enabled, "复制之后粘贴应可用");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn escape_closes_menu_before_anything_else() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let rect = layout::row_rect(&app.layout(), 0, 0.0);
        assert!(app.on_click(
            PointerButton::Right,
            rect.center_x() as f64,
            rect.center_y() as f64
        ));
        assert!(app.on_key(1, true), "Esc 应先收起菜单");
        assert!(app.menu.is_none());
        assert!(!app.quit);
        assert_eq!(app.nav.dir, dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scroll_clamps_inside_content() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        assert!(app.on_scroll(-1.0));
        assert_eq!(app.nav.scroll, 0.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn press_and_release_track_row_target() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let rect = layout::row_rect(&app.layout(), 0, 0.0);
        app.on_press(
            PointerButton::Left,
            rect.center_x() as f64,
            rect.center_y() as f64,
        );
        assert_eq!(app.press_row, Some(0));
        assert!(app.on_release(), "松手应清掉按下落点");
        assert_eq!(app.press_row, None);
        assert!(!app.on_release(), "重复松手不该重复标脏");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn right_press_does_not_mark_pressed() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let rect = layout::row_rect(&app.layout(), 0, 0.0);
        app.on_press(
            PointerButton::Right,
            rect.center_x() as f64,
            rect.center_y() as f64,
        );
        assert_eq!(app.press_row, None, "右键不参与按下反馈");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn press_on_toolbar_button_is_tracked() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let rect = app.layout().new_tab;
        app.on_press(
            PointerButton::Left,
            rect.center_x() as f64,
            rect.center_y() as f64,
        );
        assert_eq!(app.press_button, Some(crate::paint::Button::NewTab));
        assert!(app.on_release());
        assert_eq!(app.press_button, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn feedback_settles_and_stops_requesting_frames() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let rect = layout::row_rect(&app.layout(), 0, 0.0);
        assert!(app.on_motion(rect.center_x() as f64, rect.center_y() as f64));
        let mut now = Instant::now();
        assert!(app.sync_feedback(now));
        let mut animating = true;
        let mut frames = 0;
        while animating && frames < 120 {
            now += std::time::Duration::from_millis(16);
            animating = app.sync_feedback(now);
            frames += 1;
        }
        assert!(!animating, "{frames} 帧后仍未收敛");
        assert_eq!(app.rows.get(0).hover, 1.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reset_feedback_clears_every_slot() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let rect = layout::row_rect(&app.layout(), 0, 0.0);
        app.on_motion(rect.center_x() as f64, rect.center_y() as f64);
        app.sync_feedback(Instant::now());
        app.reset_feedback();
        assert_eq!(app.hover_row, None);
        assert_eq!(app.press_row, None);
        assert!(app.rows.hover().is_empty(), "进度集应被清空");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 取某一行中心的窗口坐标，省得每个用例都写一遍转换。
    fn row_point(app: &FilesApp, row: usize) -> (f64, f64) {
        let rect = layout::row_rect(&app.layout(), row, 0.0);
        (rect.center_x() as f64, rect.center_y() as f64)
    }

    #[test]
    fn ctrl_a_selects_every_visible_row() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        app.on_key(29, true);
        assert!(app.on_key(30, true), "Ctrl+A 全选");
        app.on_key(29, false);
        assert_eq!(app.nav.selection_len(), 2, "两项都该进选中集");
        assert_eq!(app.nav.selected_rows(), &[0, 1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shift_click_extends_and_ctrl_click_toggles() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let (x0, y0) = row_point(&app, 0);
        let (x1, y1) = row_point(&app, 1);

        app.on_key(42, true);
        assert!(app.on_click(PointerButton::Left, x1, y1));
        assert_eq!(app.nav.selected_rows(), &[0, 1], "Shift 点连选到落点");
        assert_eq!(app.nav.dir, dir, "Shift 点不该打开目录");
        app.on_key(42, false);

        app.on_key(29, true);
        assert!(app.on_click(PointerButton::Left, x0, y0));
        assert_eq!(app.nav.selected_rows(), &[1], "Ctrl 点把这一行移出");
        assert!(app.on_click(PointerButton::Left, x0, y0));
        assert_eq!(app.nav.selected_rows(), &[0, 1], "再点一次加回来");
        app.on_key(29, false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shift_arrow_extends_the_selection() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        app.on_key(42, true);
        assert!(app.on_key(108, true), "Shift+↓ 连选");
        assert_eq!(app.nav.selected_rows(), &[0, 1]);
        assert_eq!(app.nav.cursor, 1);
        assert!(app.on_key(103, true), "Shift+↑ 收缩");
        assert_eq!(app.nav.selected_rows(), &[0]);
        app.on_key(42, false);
        assert!(app.on_key(108, true), "松开 Shift 后只挪焦点");
        assert_eq!(app.nav.selected_rows(), &[1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clicking_blank_area_clears_the_selection() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        app.on_key(29, true);
        assert!(app.on_key(30, true));
        app.on_key(29, false);
        assert_eq!(app.nav.selection_len(), 2);
        let content = app.layout().content;
        assert!(app.on_click(
            PointerButton::Left,
            content.center_x() as f64,
            content.bottom() as f64 - 4.0
        ));
        assert_eq!(app.nav.selection_len(), 0, "点空白处应清空选中集");
        assert_eq!(app.nav.dir, dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_small_wobble_stays_a_click() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let (x, y) = row_point(&app, 1);
        app.on_press(PointerButton::Left, x, y);
        assert!(app.on_click(PointerButton::Left, x, y));
        assert!(!app.on_motion(x + 2.0, y + 2.0), "阈值内不算拖动");
        assert!(!app.drag.as_ref().expect("仍在等").active);
        assert!(app.on_release());
        assert!(app.drag.is_none(), "松手后拖动状态应清掉");
        assert!(dir.join("a.txt").exists(), "抖动不该搬走文件");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drag_beyond_the_threshold_moves_the_batch() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let (x0, y0) = row_point(&app, 1);
        let (x1, y1) = row_point(&app, 0);
        app.on_press(PointerButton::Left, x0, y0);
        assert!(app.on_click(PointerButton::Left, x0, y0));
        assert!(app.on_motion(x1, y1), "挪过阈值应升级成拖动");
        {
            let drag = app.drag.as_ref().expect("拖动已开始");
            assert!(drag.active);
            assert_eq!(drag.paths, vec![dir.join("a.txt")], "名单就是选中集");
        }
        // 浮标只在拖动时出现在场景里，计数取自这一批的条目数。
        let scene = app.scene(std::time::SystemTime::now());
        assert_eq!(scene.drag.map(|drag| drag.count), Some(1));
        assert!(app.on_release(), "松手应落地");
        assert!(dir.join("sub/a.txt").exists(), "应挪进子目录");
        assert!(!dir.join("a.txt").exists(), "移动后源文件应消失");
        assert!(app.drag.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drag_with_ctrl_copies_instead_of_moving() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let (x0, y0) = row_point(&app, 1);
        let (x1, y1) = row_point(&app, 0);
        app.on_press(PointerButton::Left, x0, y0);
        assert!(app.on_click(PointerButton::Left, x0, y0));
        assert!(app.on_motion(x1, y1));
        app.on_key(29, true);
        assert!(app.drag.is_some(), "Ctrl 不该取消这一拖");
        assert!(app.on_release());
        assert!(dir.join("sub/a.txt").exists());
        assert!(dir.join("a.txt").exists(), "Ctrl 拖动是复制，源文件留着");
        app.on_key(29, false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn escape_abandons_the_drag() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let (x0, y0) = row_point(&app, 1);
        let (x1, y1) = row_point(&app, 0);
        app.on_press(PointerButton::Left, x0, y0);
        assert!(app.on_click(PointerButton::Left, x0, y0));
        assert!(app.on_motion(x1, y1));
        assert!(app.on_key(1, true), "Esc 放弃这一拖");
        assert!(app.drag.is_none());
        assert!(app.on_release());
        assert!(dir.join("a.txt").exists(), "放弃后不该动文件");
        assert!(!dir.join("sub/a.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropping_on_a_sidebar_place_lands_there_and_refreshes() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let other = dir.join("other");
        std::fs::create_dir_all(&other).expect("建第二个目录");
        app.places = vec![Place {
            label: "别处",
            path: other.clone(),
            kind: PlaceKind::Home,
        }];
        let (x0, y0) = row_point(&app, 1);
        app.on_press(PointerButton::Left, x0, y0);
        assert!(app.on_click(PointerButton::Left, x0, y0));
        let place = layout::place_rects(&app.layout(), 1)[0];
        assert!(app.on_motion(place.center_x() as f64, place.center_y() as f64));
        assert!(app.on_release());
        assert!(other.join("a.txt").exists(), "应落进侧栏那个目录");
        // 源就在当前目录，列表必须跟着刷新，不能留着已经不存在的条目。
        assert!(
            app.nav.entries.iter().all(|entry| entry.name != "a.txt"),
            "当前目录的列表应已刷新"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_prompt_takes_the_whole_selection() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        app.on_key(29, true);
        assert!(app.on_key(30, true));
        app.on_key(29, false);
        assert_eq!(app.nav.selection_len(), 2);

        assert!(app.start_delete());
        let prompt = app.prompt.as_ref().expect("删除应先弹确认框");
        match &prompt.kind {
            crate::prompt::Kind::Delete { paths } => {
                assert_eq!(paths.len(), 2, "整批都进框");
            }
            other => panic!("应是删除确认框：{other:?}"),
        }
        assert_eq!(prompt.text, "共 2 项");
        assert!(app.on_key(28, true), "回车确认");
        assert!(app.prompt.is_none());
        assert!(!dir.join("a.txt").exists());
        assert!(!dir.join("sub").exists());
        assert_eq!(app.nav.visible_len(), 0, "删空后列表应为空");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notices_split_success_from_refusal() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());

        // 剪贴板是空的，粘贴被拒：坏消息。
        app.on_key(29, true);
        assert!(app.on_key(47, true));
        app.on_key(29, false);
        assert!(app.nav.message_error, "拒绝执行要用错误色");
        assert_eq!(app.nav.message.as_deref(), Some("剪贴板是空的"));

        // 复制一项成功：普通提示，不该是红色。
        let (x, y) = row_point(&app, 1);
        assert!(app.on_click(PointerButton::Left, x, y));
        app.on_key(29, true);
        assert!(app.on_key(46, true));
        app.on_key(29, false);
        assert!(!app.nav.message_error, "成功提示不该染上错误色");
        assert!(app.nav.message.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prompt_commit_reports_after_the_list_resets() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        assert!(app.start_new_folder());
        assert!(app.prompt.is_some(), "新建应弹出输入框");
        assert!(app.on_key(28, true), "回车确认");
        let message = app.nav.message.clone().expect("成功后应有提示");
        assert!(message.starts_with("已新建"), "{message}");
        assert!(!app.nav.message_error);
        assert!(dir.join("新建文件夹").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sort_menu_sorts_and_resizes_icons() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let anchor = app.layout().sort_menu;
        assert!(app.on_click(
            PointerButton::Left,
            anchor.center_x() as f64,
            anchor.center_y() as f64
        ));
        settle(&mut app);
        assert!(app.sort_menu.is_some(), "点排序按钮应打开菜单");

        let menu = app.sort_menu.as_ref().expect("刚打开");
        let z_to_a = menu.geometry.items[1];
        let plus = menu.geometry.larger;
        assert!(app.on_click(
            PointerButton::Left,
            z_to_a.center_x() as f64,
            z_to_a.center_y() as f64
        ));
        assert_eq!(app.nav.sort, FileSort::NameDesc);
        assert!(app.sort_menu.is_some(), "选排序后菜单保持打开");

        let before = app.icon_size;
        assert!(app.on_click(
            PointerButton::Left,
            plus.center_x() as f64,
            plus.center_y() as f64
        ));
        assert_eq!(app.icon_size, before + 8.0, "加号放大一档");

        // 点菜单外只收起，不穿透到列表上；退场跑完菜单才摘掉。
        assert!(app.on_click(PointerButton::Left, 4.0, 4.0));
        assert!(app.sort_menu.is_some(), "退场期间菜单仍要画");
        settle(&mut app);
        assert!(app.sort_menu.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn menu_copy_takes_the_whole_selection() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        app.on_key(29, true);
        assert!(app.on_key(30, true));
        app.on_key(29, false);
        assert_eq!(app.nav.selection_len(), 2);

        // 右键落在已选中的一批里，菜单里的复制应作用于整批。
        let (x, y) = row_point(&app, 1);
        assert!(app.on_click(PointerButton::Right, x, y));
        assert_eq!(app.nav.selection_len(), 2, "右键不该拆散选中集");
        let menu = app.menu.as_ref().expect("条目上右键");
        let index = menu
            .actions
            .iter()
            .position(|action| *action == MenuAction::Copy)
            .expect("条目菜单应有复制");
        let rect = menu.geometry.items[index];
        assert!(app.on_click(
            PointerButton::Left,
            rect.center_x() as f64,
            rect.center_y() as f64
        ));
        let clip = app.clip.as_ref().expect("复制之后剪贴板应有内容");
        assert_eq!(clip.paths.len(), 2, "整批都进剪贴板");
        assert!(!clip.cut);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drag_works_in_the_grid_view() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        app.on_key(15, true);
        assert_eq!(app.view, FilesView::Grid);
        let columns = layout::grid_columns(&app.layout());
        let cell = |index: usize| {
            layout::cell_rect(&app.layout(), index, 0.0, columns)
        };
        let file = cell(1);
        let folder = cell(0);
        let (x0, y0) = (file.center_x() as f64, file.center_y() as f64);
        let (x1, y1) = (folder.center_x() as f64, folder.center_y() as f64);
        app.on_press(PointerButton::Left, x0, y0);
        assert!(app.on_click(PointerButton::Left, x0, y0));
        assert!(app.on_motion(x1, y1));
        assert!(app.on_release());
        assert!(dir.join("sub/a.txt").exists(), "网格里也能拖进目录");
        assert!(!dir.join("a.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
