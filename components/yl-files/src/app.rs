//! 文件管理器组件：窗口生命周期、事件分发与帧提交。
//!
//! 结构与 `yl-term` / `yl-panel` 一致：阻塞等事件、按需重绘、尺寸变化才重建
//! 表面。窗口用普通 `xdg_toplevel`，因此会被 niri 平铺、能进任务列表、也能被
//! 用户直接关掉。

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use yl_core::config::FilesView;
use yl_core::keymap::{self, NamedKey};
use yl_core::paths;
use yl_core::proc::{reap, sibling_or_which as sibling};
use yl_ipc::transport::Listener;
use yl_ipc::{Component, ComponentRequest};
use yl_ui::pace;
use yl_ui::{
    caret_lit, caret_remaining, load_config, palette_from, text_engine_for,
    FeedbackSet, Frame, FrameUpload, MotionSpec, Shape, Slide, TextEngine,
    Tokens, TypeScale,
};
use yl_wayland::{
    App, Event, InputEvent, PointerButton, SurfaceId,
};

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
    Refresh,
    ToggleHidden,
}

impl MenuAction {
    /// 菜单文案；显示隐藏项的文案随当前开关状态变化。
    fn label(self, show_hidden: bool) -> &'static str {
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
            Self::Refresh => "刷新",
            Self::ToggleHidden => match show_hidden {
                true => "隐藏隐藏项",
                false => "显示隐藏项",
            },
        }
    }

    /// 危险动作在菜单里用错误色标注。
    fn danger(self) -> bool {
        matches!(self, Self::Delete)
    }
}

/// 文件剪贴板：记住一次复制或剪切的目标，粘贴时从这里取。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Clip {
    path: PathBuf,
    cut: bool,
}

/// 打开中的右键菜单。
struct MenuState {
    geometry: layout::Menu,
    actions: Vec<MenuAction>,
    /// 与 `actions` 一一对应的展示信息，打开菜单时算一次。
    items: Vec<paint::MenuItemView>,
    target: MenuTarget,
    hover: Option<usize>,
    press: Option<usize>,
    feedback: FeedbackSet,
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
    hover_close: bool,
    hover_button: Option<Button>,
    press_row: Option<usize>,
    press_place: Option<usize>,
    press_close: bool,
    press_button: Option<Button>,
    rows: FeedbackSet,
    places_fb: FeedbackSet,
    buttons: FeedbackSet,
    close: FeedbackSet,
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
    /// 右键菜单；`None` 表示没有打开。
    menu: Option<MenuState>,
    /// 上一次左键点击落在哪一行、什么时候，用来识别双击。
    last_click: Option<(usize, Instant)>,
    size: (u32, u32),
    quit: bool,
}

impl FilesApp {
    fn new() -> Self {
        let config = load_config();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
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
            hover_close: false,
            hover_button: None,
            press_row: None,
            press_place: None,
            press_close: false,
            press_button: None,
            rows: FeedbackSet::new(spec),
            places_fb: FeedbackSet::new(spec),
            buttons: FeedbackSet::new(spec),
            close: FeedbackSet::new(spec),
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
            menu: None,
            last_click: None,
            size: (WIDTH, HEIGHT),
            quit: false,
        }
    }

    fn reload(&mut self) {
        let config = load_config();
        let palette = palette_from(&config);
        self.tokens = Tokens::from_palette(&palette);
        self.shape =
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        self.scale = TypeScale::from_base(config.bar.font_size);
        self.font = config.bar.font.clone();
        self.view = config.files.view;
        self.nav.show_hidden = config.files.show_hidden;
        self.nav.sort = config.files.sort;
        self.nav.dirs_first = config.files.dirs_first;
        self.places = layout::places(&paths::expand_tilde(&config.files.home));
        self.nav.reload();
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

    fn scene(&self, now: std::time::SystemTime) -> Scene<'_> {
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
            buttons: &self.buttons,
            close: self.close.get(0),
            prompt: self.prompt.as_ref(),
            dialog_fb: &self.dialog_fb,
            focus_search: self.focus_search,
            caret_on: self.caret_on,
            now,
            menu: self.menu.as_ref().map(|menu| paint::MenuView {
                geometry: &menu.geometry,
                items: &menu.items,
                feedback: &menu.feedback,
            }),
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

        // 菜单打开时，Esc 只关菜单；其余按键先收起菜单，再按常规语义处理，
        // 这样「右键 → 直接按 Delete」这类连贯操作不会被菜单挡住。
        if self.menu.is_some() {
            if matches!(keymap::named(code), Some(NamedKey::Escape)) {
                return self.close_menu();
            }
            self.close_menu();
        }

        // Ctrl+C / Ctrl+X / Ctrl+V：复制、剪切、粘贴。搜索框聚焦时让位给输入。
        if self.ctrl && !self.focus_search {
            let handled = match keymap::text(code, self.shift) {
                Some('c') | Some('C') => self.copy_current(false),
                Some('x') | Some('X') => self.copy_current(true),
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
                filter.push(ch);
                self.nav.set_filter(filter);
                self.restart_caret();
                return true;
            }
            match keymap::named(code) {
                Some(NamedKey::Escape) => {
                    if self.nav.filter.is_empty() {
                        self.focus_search = false;
                    } else {
                        self.nav.set_filter(String::new());
                        self.restart_caret();
                    }
                    return true;
                }
                Some(NamedKey::Backspace) => {
                    let mut filter = self.nav.filter.clone();
                    filter.pop();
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
                    self.nav.set_filter(String::new());
                } else {
                    self.nav.go_up();
                }
                true
            }
            Some(NamedKey::Enter) => self.activate(),
            Some(NamedKey::Backspace) => self.nav.go_up(),
            Some(NamedKey::Up) => {
                self.nav.move_by(-1);
                self.nav.ensure_visible(self.rows());
                true
            }
            Some(NamedKey::Down) => {
                self.nav.move_by(1);
                self.nav.ensure_visible(self.rows());
                true
            }
            Some(NamedKey::PageUp) => {
                let step = self.rows().max(1) as isize;
                self.nav.move_by(-step);
                self.nav.ensure_visible(self.rows());
                true
            }
            Some(NamedKey::PageDown) => {
                let step = self.rows().max(1) as isize;
                self.nav.move_by(step);
                self.nav.ensure_visible(self.rows());
                true
            }
            Some(NamedKey::Home) => {
                self.nav.set_cursor(0);
                self.nav.ensure_visible(self.rows());
                true
            }
            Some(NamedKey::End) => {
                let last = self.nav.visible_len().saturating_sub(1);
                self.nav.set_cursor(last);
                self.nav.ensure_visible(self.rows());
                true
            }
            Some(NamedKey::Left) => self.nav.back(),
            Some(NamedKey::Right) => self.nav.forward(),
            Some(NamedKey::Tab) => {
                self.view = match self.view {
                    FilesView::Columns | FilesView::List => FilesView::Grid,
                    FilesView::Grid => FilesView::List,
                };
                true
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

    /// 打开新建文件夹确认框。
    fn start_new_folder(&mut self) -> bool {
        let dir = self.nav.dir.clone();
        self.open_prompt(Prompt::new_folder(&dir))
    }

    /// 打开重命名确认框；没有选中条目时只提示，不弹框。
    fn start_rename(&mut self) -> bool {
        match self.current_path() {
            Some(path) => self.open_prompt(Prompt::rename(&path)),
            None => {
                self.nav.message = Some(String::from("先选中一个条目"));
                true
            }
        }
    }

    /// 打开删除确认框。删除是危险动作，必须先经过这一层确认。
    fn start_delete(&mut self) -> bool {
        match self.current_path() {
            Some(path) => self.open_prompt(Prompt::delete(&path)),
            None => {
                self.nav.message = Some(String::from("先选中一个条目"));
                true
            }
        }
    }

    /// 显示 / 隐藏隐藏项。隐藏项变化后重新扫描，光标可能落在空处。
    fn toggle_hidden(&mut self) -> bool {
        self.nav.show_hidden = !self.nav.show_hidden;
        self.nav.reload();
        self.nav.clamp_cursor();
        self.nav.ensure_visible(self.rows());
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
        self.nav.message = Some(message);
        if ok {
            self.nav.reload();
            self.nav.clamp_cursor();
            self.nav.ensure_visible(self.rows());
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
        // 确认框打开时指针只关心框内两个按钮，底下的行不再响应悬停。
        if self.prompt.is_some() {
            let dialog = self.layout().dialog;
            let hover = dialog_button_at(&dialog, x as f32, y as f32);
            let changed = hover != self.hover_dialog;
            self.hover_dialog = hover;
            return changed;
        }
        // 菜单是浮层：打开后指针只关心菜单项，底下的行不再高亮。
        if self.menu.is_some() {
            let hover = self.menu_hit(x, y);
            let Some(menu) = self.menu.as_mut() else {
                return false;
            };
            let changed = hover != menu.hover;
            menu.hover = hover;
            return changed;
        }
        let hover_close = layout::close_at(&self.layout(), x as f32, y as f32);
        let hit = self.hit(x, y);
        let changed = hit.row != self.hover_row
            || hit.place != self.hover_place
            || hit.button != self.hover_button
            || hover_close != self.hover_close;
        self.hover_row = hit.row;
        self.hover_place = hit.place;
        self.hover_button = hit.button;
        self.hover_close = hover_close;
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
        if self.menu.is_some() {
            let press = self.menu_hit(x, y);
            if let Some(menu) = self.menu.as_mut() {
                menu.press = press;
            }
            return;
        }
        let hit = self.hit(x, y);
        self.press_row = hit.row;
        self.press_place = hit.place;
        self.press_button = hit.button;
        self.press_close = layout::close_at(&self.layout(), x as f32, y as f32);
    }

    /// 指针松手：清掉按下落点，返回是否有状态变化。
    fn on_release(&mut self) -> bool {
        let menu_pressed = match self.menu.as_mut() {
            Some(menu) => menu.press.take().is_some(),
            None => false,
        };
        if self.press_dialog.take().is_some() {
            return true;
        }
        menu_pressed
            | self.press_row.take().is_some()
            | self.press_place.take().is_some()
            | self.press_button.take().is_some()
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
        let rows = self.rows.sync(
            self.row_count(),
            self.hover_row,
            self.press_row,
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
        let menu = match self.menu.as_mut() {
            Some(menu) => menu.feedback.sync(
                menu.actions.len(),
                menu.hover,
                menu.press,
                now,
            ),
            None => false,
        };
        buttons || places || rows || close || dialog || pill || menu || caret
    }

    /// 当前视图可悬停的行数：列表按行数，网格按格子数。
    fn row_count(&self) -> usize {
        self.nav.visible_len()
    }

    /// 清空所有悬停 / 按下状态与进度，用于指针离开与目录切换。
    fn reset_feedback(&mut self) {
        self.hover_row = None;
        self.hover_place = None;
        self.hover_button = None;
        self.hover_close = false;
        self.press_row = None;
        self.press_place = None;
        self.press_button = None;
        self.press_close = false;
        self.rows.clear();
        self.places_fb.clear();
        self.buttons.clear();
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
        // 菜单是浮层：点菜单内执行动作，点菜单外只收起菜单，不穿透到底下的控件，
        // 否则「点空白处关菜单」会顺手改掉选中行。
        if self.menu.is_some() {
            return match self.menu_hit(x, y) {
                Some(index) => self.run_menu(index),
                None => self.close_menu(),
            };
        }
        if layout::close_at(&self.layout(), x as f32, y as f32) {
            self.quit = true;
            return true;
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
                Button::Up => {
                    self.nav.go_up();
                }
                Button::Search => {
                    self.focus_search = true;
                    self.restart_caret();
                }
                Button::NewFolder => return self.start_new_folder(),
                Button::Rename => return self.start_rename(),
                Button::Delete => return self.start_delete(),
                Button::Hidden => return self.toggle_hidden(),
            }
            self.nav.ensure_visible(self.rows());
            return true;
        }
        if let Some(place) = hit.place {
            let target = self.places[place].path.clone();
            self.nav.navigate(target);
            self.nav.ensure_visible(self.rows());
            return true;
        }
        if let Some(row) = hit.row {
            self.nav.set_cursor(row);
            self.focus_search = false;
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
        false
    }

    /// 右键：菜单内再右键只收起，菜单外右键在新落点重开。
    fn on_right_click(&mut self, x: f64, y: f64) -> bool {
        if self.prompt.is_some() {
            return false;
        }
        if self.menu.is_some() && self.menu_hit(x, y).is_some() {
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
            self.nav.set_cursor(row);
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
            (
                MenuTarget::Empty,
                vec![
                    MenuAction::Paste,
                    MenuAction::NewFolder,
                    MenuAction::Refresh,
                    MenuAction::ToggleHidden,
                ],
            )
        } else {
            // 工具栏按钮上右键不弹菜单：那里每一项都有直接可点的左键语义。
            return false;
        };
        let items: Vec<paint::MenuItemView> = actions
            .iter()
            .map(|action| paint::MenuItemView {
                label: action.label(self.nav.show_hidden),
                danger: action.danger(),
                enabled: self.menu_enabled(*action),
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
        self.menu = Some(MenuState {
            geometry,
            actions,
            items,
            target,
            hover,
            press: None,
            feedback: FeedbackSet::new(self.spec),
        });
        self.hover_row = None;
        self.hover_place = None;
        self.hover_button = None;
        self.hover_close = false;
        self.last_click = None;
        true
    }

    fn close_menu(&mut self) -> bool {
        self.menu.take().is_some()
    }

    /// 命中菜单里的第几项。
    fn menu_hit(&self, x: f64, y: f64) -> Option<usize> {
        self.menu.as_ref().and_then(|menu| {
            layout::menu_at(&menu.geometry, x as f32, y as f32)
        })
    }

    /// 菜单项是否可用：粘贴需要剪贴板里真的有东西。
    fn menu_enabled(&self, action: MenuAction) -> bool {
        match action {
            MenuAction::Paste => self.clip.is_some(),
            _ => true,
        }
    }

    /// 执行菜单项，菜单随即收起。不可用的项点了只是收起菜单。
    fn run_menu(&mut self, index: usize) -> bool {
        let Some(menu) = self.menu.take() else {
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
        match action {
            MenuAction::Open => match menu.target {
                MenuTarget::Entry(path) => self.open_entry(path),
                MenuTarget::Place(path) => self.enter_dir(path),
                MenuTarget::Empty => true,
            },
            MenuAction::OpenTerminal => {
                let dir = match &menu.target {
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
                self.nav.message = Some(match spawn_terminal(&dir) {
                    true => format!("已在 {} 打开终端", dir.display()),
                    false => String::from("找不到 yl-term"),
                });
                true
            }
            MenuAction::CopyPath => {
                let path = match &menu.target {
                    MenuTarget::Entry(path) | MenuTarget::Place(path) => {
                        path.display().to_string()
                    }
                    MenuTarget::Empty => self.nav.dir.display().to_string(),
                };
                self.nav.message = Some(match copy_text(&path) {
                    true => format!("已复制路径：{path}"),
                    false => String::from("复制失败：缺少 wl-copy"),
                });
                true
            }
            MenuAction::Copy | MenuAction::Cut => match &menu.target {
                MenuTarget::Entry(path) => {
                    let cut = matches!(action, MenuAction::Cut);
                    self.copy_entry(path.clone(), cut)
                }
                _ => true,
            },
            MenuAction::Paste => {
                let dir = match &menu.target {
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
            MenuAction::NewFolder => self.start_new_folder(),
            MenuAction::Refresh => {
                self.nav.reload();
                self.nav.clamp_cursor();
                self.nav.ensure_visible(self.rows());
                self.reset_feedback();
                true
            }
            MenuAction::ToggleHidden => self.toggle_hidden(),
        }
    }

    /// 把条目放进剪贴板。剪切与复制只差一个标记，粘贴时才决定怎么落地。
    fn copy_entry(&mut self, path: PathBuf, cut: bool) -> bool {
        self.clip = Some(Clip {
            path: path.clone(),
            cut,
        });
        self.nav.message = Some(format!(
            "已{} {}",
            if cut { "剪切" } else { "复制" },
            file_label(&path)
        ));
        true
    }

    /// 复制当前光标处的条目；没有选中时只提示。
    fn copy_current(&mut self, cut: bool) -> bool {
        match self.current_path() {
            Some(path) => self.copy_entry(path, cut),
            None => {
                self.nav.message = Some(String::from("先选中一个条目"));
                true
            }
        }
    }

    /// 把剪贴板里的条目粘贴进 `dir`。
    ///
    /// 剪切的条目粘贴成功后清空剪贴板，复制的保留——这样「复制一次、粘贴多处」
    /// 才符合直觉，而「剪切」重复粘贴会立刻变成复制，很容易误伤。
    fn paste_into(&mut self, dir: PathBuf) -> bool {
        let Some(clip) = self.clip.clone() else {
            self.nav.message = Some(String::from("剪贴板是空的"));
            return true;
        };
        if !path_is_dir(&dir) {
            self.nav.message = Some(String::from("目标不是目录"));
            return true;
        }
        let result = match clip.cut {
            true => ops::move_into(&clip.path, &dir),
            false => ops::copy_into(&clip.path, &dir),
        };
        match result {
            Ok(target) => {
                if clip.cut {
                    self.clip = None;
                }
                self.nav.message = Some(format!(
                    "已{} {}",
                    if clip.cut { "移动" } else { "复制" },
                    target.display()
                ));
                if dir == self.nav.dir {
                    self.nav.reload();
                    self.nav.clamp_cursor();
                    self.nav.ensure_visible(self.rows());
                    self.reset_feedback();
                }
            }
            Err(error) => {
                self.nav.message = Some(format!("粘贴失败：{error}"));
            }
        }
        true
    }

    /// 打开一个路径：目录就地进入，文件交给外部程序。
    /// 打开一个路径：目录就地进入，文件交给外部程序。
    fn open_entry(&mut self, path: PathBuf) -> bool {
        if path_is_dir(&path) {
            return self.enter_dir(path);
        }
        self.nav.message = Some(format!("正在打开 {}", file_label(&path)));
        spawn_app(&path);
        true
    }

    /// 进入目录并重置与「上一次点击」相关的状态。
    fn enter_dir(&mut self, path: PathBuf) -> bool {
        let changed = self.nav.navigate(path);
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
            self.nav.set_cursor(first);
        } else if rows > 0 && self.nav.cursor >= first + rows {
            self.nav.set_cursor(first + rows - 1);
        }
        true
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
    match main_loop() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-files: {message}");
            ExitCode::FAILURE
        }
    }
}

fn main_loop() -> Result<(), String> {
    let mut state = FilesApp::new();
    if let Some(path) = std::env::args().nth(1) {
        open_argument(&mut state, &path);
    }
    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Files);
    app.set_wake_fd(listener.wake_fd());

    // 窗口尺寸：上次记住的优先，否则按配置档位缩放基准尺寸。
    let mut sizing = yl_core::window::WindowSizing::new(
        "yl-files",
        &load_config(),
        (WIDTH, HEIGHT),
    );

    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    let mut upload = FrameUpload::new();
    let mut engine: Option<TextEngine> = Some(text_engine_for(&state.font));
    let mut dirty = true;
    // 上一帧是否真的提交出了内容：动画节拍靠它判断有没有帧在等上屏。
    let mut committed = true;

    loop {
        if surface.is_none() {
            surface = Some(app.open_app_window("yl-files", "文件管理器", sizing.initial())?);
        }

        let now = Instant::now();
        let feedback_animating = state.sync_feedback(now);
        let wait = pace::wait_ms(
            dirty,
            feedback_animating,
            committed,
            state.idle_wait(now),
            || app.frame_wait(surface, pace::ANIM_WAIT_MS),
        );
        let events = app.pump(wait).map_err(|error| error.to_string())?;

        for request in listener.poll() {
            match request {
                ComponentRequest::Reload => {
                    state.reload();
                    if let Some(frame) = frame.as_mut() {
                        frame.restyle(state.tokens, &state.font);
                    }
                    dirty = true;
                    eprintln!("[yl-files] 配置已重载");
                }
                ComponentRequest::Show { view } => {
                    if !view.is_empty() {
                        open_argument(&mut state, &view);
                        dirty = true;
                    }
                }
                ComponentRequest::Quit | ComponentRequest::Hide => {
                    return Ok(())
                }
                ComponentRequest::Ping
                | ComponentRequest::ShowAnchored { .. } => {}
            }
        }

        for event in &events {
            match event {
                Event::Configured { id, width, height }
                    if Some(*id) == surface =>
                {
                    sizing.on_configured(*width, *height);
                    state.size = (*width, *height);
                    frame = Some(yl_ui::reuse_frame(
                        frame.take(),
                        *width,
                        *height,
                        state.tokens,
                        || {
                            engine
                                .take()
                                .unwrap_or_else(|| text_engine_for(&state.font))
                        },
                    ));
                    state.nav.ensure_visible(state.rows());
                    dirty = true;
                }
                Event::Closed { id } if Some(*id) == surface => {
                    return Ok(());
                }
                Event::Input {
                    id,
                    event: InputEvent::Key { code, pressed },
                } if Some(*id) == surface => {
                    dirty |= state.on_key(*code, *pressed);
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerMotion { x, y },
                } if Some(*id) == surface => {
                    dirty |= state.on_motion(*x, *y);
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerLeave,
                } if Some(*id) == surface => {
                    state.reset_feedback();
                    dirty = true;
                }
                Event::Input {
                    id,
                    event:
                        InputEvent::PointerButton {
                            button,
                            pressed,
                            x,
                            y,
                        },
                } if Some(*id) == surface => {
                    dirty |= if *pressed {
                        // 工具栏空白处按下即请求拖动：交给合成器接管之后，
                        // 这次按下不再当成界面点击处理。确认框与菜单是浮层，
                        // 铺在工具栏之上，此时不拖动。
                        let overlay =
                            state.prompt.is_some() || state.menu.is_some();
                        if *button == PointerButton::Left
                            && !overlay
                            && app.resize_at(*id, *x, *y, state.size)
                        {
                            sizing.begin_resize();
                            false
                        } else if *button == PointerButton::Left
                            && !overlay
                            && layout::title_at(
                                &state.layout(),
                                *x as f32,
                                *y as f32,
                            )
                        {
                            let _ = app.start_move(*id);
                            false
                        } else {
                            state.on_press(*button, *x, *y);
                            state.on_click(*button, *x, *y)
                        }
                    } else {
                        state.on_release()
                    };
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerAxis { value },
                } if Some(*id) == surface => {
                    dirty |= state.on_scroll(*value);
                }
                _ => {}
            }
        }

        if state.quit {
            return Ok(());
        }

        if !dirty && !feedback_animating {
            // 空闲轮次把拖出来的尺寸落一次盘：拖动期间合成器会连发多条
            // configure，逐条写文件纯属浪费。
            sizing.flush();
            continue;
        }
        let Some(frame) = frame.as_mut() else {
            continue;
        };
        let now = std::time::SystemTime::now();
        let scene = state.scene(now);
        paint::draw(&mut frame.canvas, &mut frame.text, &scene);
        let width = frame.canvas.width();
        let height = frame.canvas.height();
        let Some(id) = surface else {
            continue;
        };
        // 只把真正变化的那一块转成预乘像素，并且只写脏区覆盖的行。
        let area = upload.update(&frame.canvas);
        committed = area.is_some();
        if let Some(area) = area {
            app.commit_frame_incremental(
                id,
                upload.pixels(),
                width,
                height,
                area.to_area(),
            )
            .map_err(|error| error.to_string())?;
        }
        dirty = false;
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
            hover_close: false,
            hover_button: None,
            press_row: None,
            press_place: None,
            press_close: false,
            press_button: None,
            rows: FeedbackSet::new(spec),
            places_fb: FeedbackSet::new(spec),
            buttons: FeedbackSet::new(spec),
            close: FeedbackSet::new(spec),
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
            menu: None,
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
            },
            Place {
                label: "二",
                path: second,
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
        let outside = app.layout().up;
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
            .and_then(|menu| menu.geometry.items.get(3).copied())
            .expect("空白菜单应有第四项");
        assert!(app.on_click(
            PointerButton::Left,
            rect.center_x() as f64,
            rect.center_y() as f64
        ));
        assert!(app.menu.is_none());
        assert!(app.nav.show_hidden, "第四项是显示隐藏项");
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
        let rect = app.layout().up;
        app.on_press(
            PointerButton::Left,
            rect.center_x() as f64,
            rect.center_y() as f64,
        );
        assert_eq!(app.press_button, Some(crate::paint::Button::Up));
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
}