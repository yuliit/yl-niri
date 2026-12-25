//! 编辑器组件：窗口生命周期、按键分发、标签页、查找替换与保存。
//!
//! 修改全部委托给 [`Buffer`]，这里只负责把按键翻译成编辑动作，因此绝大多数
//! 行为可以在没有 Wayland 的环境里单测。窗口外壳（表面、帧节拍、增量上传）
//! 由 `yl-app` 统一提供。

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use yl_app::{apply, Change, Spec, WindowState};
use yl_core::config::ThemeMode;
use yl_core::keymap::{self, NamedKey};
use yl_core::paths;
use yl_ipc::Component;
use yl_ui::field::Field;
use yl_ui::{
    caret_lit, caret_remaining, load_config, pace, Canvas, DrawerTransition,
    FeedbackSet, MotionSpec, Rect, Shape, SpringSet, TextEngine, Tokens,
    TypeScale,
};
use yl_wayland::{CursorRect, PointerButton, TextInputEvent};

use crate::buffer::{Buffer, Encoding, LineEnding, Pos};
use crate::clipboard;
use crate::highlight::{self, Language};
use crate::layout::{self, Layout};
use crate::paint::{
    self, ConfirmView, DialogView, MenuView, Scene, SearchView,
    DEFAULT_FONT_SIZE,
};
use crate::slots;

pub const WIDTH: u32 = 1000;
pub const HEIGHT: u32 = 700;

const WHEEL_LINES: isize = 3;

/// 字号档位：菜单「字体大小」在其中循环。
const FONT_SIZES: [f32; 6] = [11.0, 12.0, 14.0, 16.0, 18.0, 22.0];
/// 等宽字符前进宽度与字号之比。
const MONO_ADVANCE_RATIO: f32 = 0.6;

const KEY_A: u32 = 30;
const KEY_S: u32 = 31;
const KEY_F: u32 = 33;
const KEY_H: u32 = 35;
const KEY_W: u32 = 17;
const KEY_Y: u32 = 21;
const KEY_Z: u32 = 44;
const KEY_X: u32 = 45;
const KEY_C: u32 = 46;
const KEY_V: u32 = 47;
const KEY_N: u32 = 49;

/// 一个标签页：缓冲区与语法高亮语言。
struct Tab {
    buffer: Buffer,
    language: Language,
}

impl Tab {
    fn empty() -> Self {
        Self {
            buffer: Buffer::empty(),
            language: Language::Plain,
        }
    }

    /// 标签标题：有未保存修改时带星号。
    fn title(&self) -> String {
        match self.buffer.dirty {
            true => format!("{} *", self.buffer.title()),
            false => self.buffer.title(),
        }
    }
}

/// 查找栏状态：两个输入框与焦点方向。
struct SearchState {
    find: Field,
    replace: Field,
    replace_mode: bool,
    replace_focus: bool,
}

impl SearchState {
    fn new(replace_mode: bool) -> Self {
        Self {
            find: Field::new(),
            replace: Field::new(),
            replace_mode,
            replace_focus: replace_mode,
        }
    }
}

/// 路径输入对话框的用途。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DialogKind {
    Open,
    SaveAs,
}

impl DialogKind {
    fn title(self) -> &'static str {
        match self {
            Self::Open => "打开文件",
            Self::SaveAs => "另存为",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Open => "输入文件路径，回车打开",
            Self::SaveAs => "输入保存路径，回车写入",
        }
    }

    fn confirm(self) -> &'static str {
        match self {
            Self::Open => "打开",
            Self::SaveAs => "保存",
        }
    }
}

/// 展开中的路径输入对话框。
struct DialogState {
    kind: DialogKind,
    field: Field,
}

struct EditorApp {
    tabs: Vec<Tab>,
    active: usize,
    tokens: Tokens,
    shape: Shape,
    scale: TypeScale,
    font: String,
    size: (u32, u32),
    /// 正文字号：行高与列宽都由它派生。
    font_size: f32,
    shift: bool,
    ctrl: bool,
    dragging: bool,
    /// 指针当前悬停的反馈槽位。
    hover: Option<usize>,
    /// 指针当前按下的反馈槽位。
    press: Option<usize>,
    buttons: FeedbackSet,
    menu: DrawerTransition,
    /// 当前展开的是哪一套菜单。
    menu_kind: layout::MenuKind,
    /// 功能面板里展开的下拉控件。
    option_open: Option<layout::ViewControl>,
    /// 悬停 / 按下的菜单槽位。
    menu_hover: Option<usize>,
    menu_press: Option<usize>,
    /// 主题模式：只用于图标选中态，主题本身由守护进程持有。
    theme: ThemeMode,
    /// 行距档位：行高由它与字号共同决定。
    line_spacing: layout::LineSpacing,
    /// Tab 键插入的空格数。
    indent: usize,
    /// 行号栏、当前行高亮、状态栏三个显示开关。
    gutter: bool,
    highlight_line: bool,
    status_bar: bool,
    /// 只读：拦截一切改动正文的操作。
    read_only: bool,
    /// 四个开关行的滑轨进度，下标同 [`layout::ViewControl::index`]。
    switches: SpringSet,
    search: Option<SearchState>,
    dialog: Option<DialogState>,
    /// 关闭前的未保存确认框是否展开。
    close_confirm: bool,
    /// 保存完成后是否继续关闭：从确认框走到「另存为」时置位。
    pending_close: bool,
    /// 输入法正在拼写的串：只画在光标处，还没进正文。
    preedit: String,
    message: Option<String>,
    /// 光标闪烁相位的时间锚点。
    caret_anchor: Instant,
    caret_on: bool,
    quit: bool,
}

impl EditorApp {
    fn new() -> Self {
        let config = load_config();
        let spec = MotionSpec::from_config(&config.motion);
        let mut app = Self {
            tabs: vec![Tab::empty()],
            active: 0,
            tokens: Tokens::from_config(&config),
            shape: Shape::from_bar(
                config.bar.island_radius,
                config.bar.chip_radius,
            ),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            size: (WIDTH, HEIGHT),
            font_size: DEFAULT_FONT_SIZE,
            shift: false,
            ctrl: false,
            dragging: false,
            hover: None,
            press: None,
            buttons: FeedbackSet::new(spec),
            menu: DrawerTransition::new(spec),
            menu_kind: layout::MenuKind::File,
            option_open: None,
            menu_hover: None,
            menu_press: None,
            theme: config.theme.mode,
            line_spacing: layout::LineSpacing::Standard,
            indent: 4,
            gutter: true,
            highlight_line: true,
            status_bar: true,
            read_only: false,
            switches: SpringSet::new(spec),
            search: None,
            dialog: None,
            close_confirm: false,
            pending_close: false,
            preedit: String::new(),
            message: None,
            caret_anchor: Instant::now(),
            caret_on: true,
            quit: false,
        };
        if let Some(path) = std::env::args().nth(1) {
            app.open(&paths::expand_tilde(&path));
        }
        app
    }

    fn reload(&mut self) {
        let config = load_config();
        self.tokens = Tokens::from_config(&config);
        self.shape =
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        self.scale = TypeScale::from_base(config.bar.font_size);
        self.font = config.bar.font.clone();
        self.theme = config.theme.mode;
    }

    fn buffer(&self) -> &Buffer {
        &self.tabs[self.active].buffer
    }

    fn buffer_mut(&mut self) -> &mut Buffer {
        &mut self.tabs[self.active].buffer
    }

    fn language(&self) -> Language {
        self.tabs[self.active].language
    }

    fn layout(&self) -> Layout {
        layout::compute(
            self.size.0 as f32,
            self.size.1 as f32,
            layout::gutter_digits(self.buffer()),
            self.font_size,
            self.font_size * MONO_ADVANCE_RATIO,
            layout::Extras {
                tabs: self.tabs.len(),
                search: self.search.is_some(),
                gutter: self.gutter,
                status: self.status_bar,
                line_spacing: self.line_spacing,
            },
        )
    }

    fn scene(&self) -> Scene<'_> {
        let menu = self.menu_shown().then(|| MenuView {
            kind: self.menu_kind,
            progress: self.menu.progress(),
            enabled: self.menu_enabled(),
            theme: self.theme,
            font_size: self.font_size,
            encoding: self.buffer().encoding,
            language: self.language(),
            eol: self.buffer().eol,
            line_spacing: self.line_spacing,
            indent: self.indent,
            gutter: self.gutter,
            highlight_line: self.highlight_line,
            status_bar: self.status_bar,
            read_only: self.read_only,
            switches: self.switches.values().to_vec(),
            option: self.option_open,
        });
        let search = self.search.as_ref().map(|state| SearchView {
            find: &state.find,
            replace: &state.replace,
            replace_mode: state.replace_mode,
            replace_focus: state.replace_focus,
        });
        let confirm = self.close_confirm.then(|| ConfirmView {
            body: format!(
                "「{}」有未保存的修改，关闭前要保存吗？",
                self.buffer().title()
            ),
        });
        let dialog = self.dialog.as_ref().map(|state| DialogView {
            title: state.kind.title(),
            field: &state.field,
            hint: state.kind.hint(),
            confirm: state.kind.confirm(),
            caret_on: self.caret_on,
        });
        Scene {
            tokens: &self.tokens,
            shape: &self.shape,
            scale: self.scale,
            layout: self.layout(),
            font_size: self.font_size,
            buffer: self.buffer(),
            tabs: self.tabs.iter().map(Tab::title).collect(),
            active: self.active,
            language: self.language(),
            status: "编辑中",
            message: self.message.as_deref(),
            preedit: &self.preedit,
            caret_on: self.caret_on,
            highlight_line: self.highlight_line,
            buttons: &self.buttons,
            menu,
            search,
            dialog,
            confirm,
        }
    }

    /// 菜单是否还要绘制：展开中，或退场动画还没跑完。
    fn menu_shown(&self) -> bool {
        self.menu.is_open()
            || (self.menu.is_closing() && self.menu.is_animating())
    }

    /// 「文件」菜单各条目是否可点：目前没有需要禁用的条目。
    fn menu_enabled(&self) -> Vec<bool> {
        if self.menu_kind != layout::MenuKind::File {
            return Vec::new();
        }
        vec![true; layout::FILE_ENTRIES.len()]
    }

    /// 打开文件：空白的未命名标签直接顶替，否则新开标签页。
    fn open(&mut self, path: &Path) {
        let buffer = match Buffer::load(path) {
            Ok(buffer) => buffer,
            Err(error) => {
                self.message = Some(format!("打开失败：{error}"));
                return;
            }
        };
        let title = buffer.title();
        let language = highlight::language_for(Some(path));
        let tab = Tab { buffer, language };
        let blank = self.tabs.len() == 1
            && self.buffer().path.is_none()
            && !self.buffer().dirty
            && self.buffer().line_count() == 1
            && self.buffer().line(0).is_empty();
        if blank {
            self.tabs[0] = tab;
            self.active = 0;
        } else if self.tabs.len() < slots::MAX_TABS {
            self.tabs.push(tab);
            self.active = self.tabs.len() - 1;
        } else {
            self.tabs[self.active] = tab;
        }
        self.search = None;
        self.preedit.clear();
        self.message = Some(format!("已打开 {title}"));
        self.touch_caret();
        self.scroll_to_cursor();
    }

    fn save(&mut self) -> bool {
        if self.buffer().path.is_none() {
            return self.open_dialog(DialogKind::SaveAs);
        }
        match self.buffer_mut().save() {
            Ok(()) => self.message = Some(String::from("已保存")),
            Err(error) => self.message = Some(format!("保存失败：{error}")),
        }
        true
    }

    fn open_dialog(&mut self, kind: DialogKind) -> bool {
        let start = match kind {
            DialogKind::Open => String::new(),
            DialogKind::SaveAs => match &self.buffer().path {
                Some(path) => path.display().to_string(),
                None => String::from("~/未命名.txt"),
            },
        };
        self.dialog = Some(DialogState {
            kind,
            field: Field::with_text(start),
        });
        self.message = None;
        self.touch_caret();
        true
    }

    fn confirm_dialog(&mut self) -> bool {
        let Some(dialog) = self.dialog.take() else {
            return false;
        };
        let raw = dialog.field.text().trim().to_string();
        if raw.is_empty() {
            self.message = Some(String::from("路径不能为空"));
            self.dialog = Some(dialog);
            return true;
        }
        let path: PathBuf = paths::expand_tilde(&raw);
        match dialog.kind {
            DialogKind::Open => self.open(&path),
            DialogKind::SaveAs => {
                self.buffer_mut().path = Some(path.clone());
                match self.buffer_mut().save() {
                    Ok(()) => {
                        self.message =
                            Some(format!("已保存 {}", path.display()));
                        if self.pending_close {
                            self.pending_close = false;
                            return self.save_close();
                        }
                    }
                    Err(error) => {
                        self.message = Some(format!("保存失败：{error}"));
                    }
                }
            }
        }
        self.touch_caret();
        true
    }

    fn new_tab(&mut self) -> bool {
        if self.tabs.len() >= slots::MAX_TABS {
            self.message =
                Some(format!("最多同时打开 {} 个标签页", slots::MAX_TABS));
            return true;
        }
        self.tabs.push(Tab::empty());
        self.active = self.tabs.len() - 1;
        self.search = None;
        self.message = Some(String::from("已新建标签页"));
        self.touch_caret();
        true
    }

    fn close_tab(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        if self.tabs[index].buffer.dirty {
            self.message =
                Some(String::from("有未保存修改，Ctrl+S 保存后再关闭"));
            return true;
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.tabs.push(Tab::empty());
            self.active = 0;
        } else {
            self.active = self.active.min(self.tabs.len() - 1);
        }
        self.message = Some(String::from("已关闭标签页"));
        self.touch_caret();
        true
    }

    fn close_window(&mut self) -> bool {
        if self.tabs.iter().any(|tab| tab.buffer.dirty) {
            self.close_confirm = true;
            self.message = None;
            self.touch_caret();
            return true;
        }
        self.quit = true;
        true
    }

    /// 确认框里放弃修改：直接关窗。
    fn discard_close(&mut self) -> bool {
        self.close_confirm = false;
        self.quit = true;
        true
    }

    /// 确认框里保存：逐个写回有路径的脏标签页，缺路径的先转「另存为」。
    fn save_close(&mut self) -> bool {
        self.close_confirm = false;
        loop {
            let Some(index) = self.tabs.iter().position(|tab| tab.buffer.dirty)
            else {
                self.quit = true;
                return true;
            };
            if self.tabs[index].buffer.path.is_none() {
                self.active = index;
                self.pending_close = true;
                return self.open_dialog(DialogKind::SaveAs);
            }
            if let Err(error) = self.tabs[index].buffer.save() {
                self.message = Some(format!("保存失败：{error}"));
                return true;
            }
        }
    }

    fn undo(&mut self) -> bool {
        if self.refuse_edit() {
            return true;
        }
        match self.buffer_mut().undo() {
            true => self.message = Some(String::from("已撤销")),
            false => self.message = Some(String::from("没有可撤销的操作")),
        }
        true
    }

    fn redo(&mut self) -> bool {
        if self.refuse_edit() {
            return true;
        }
        match self.buffer_mut().redo() {
            true => self.message = Some(String::from("已重做")),
            false => self.message = Some(String::from("没有可重做的操作")),
        }
        true
    }

    /// 只读时拦下改动正文的操作，并给出提示。
    fn refuse_edit(&mut self) -> bool {
        if !self.read_only {
            return false;
        }
        self.message = Some(String::from("只读模式，无法修改正文"));
        true
    }

    fn copy(&mut self, cut: bool) -> bool {
        if cut && self.refuse_edit() {
            return true;
        }
        let Some(text) = self.buffer().selected_text() else {
            self.message = Some(String::from("没有选中文本"));
            return true;
        };
        let ok = clipboard::copy(&text);
        if cut {
            self.buffer_mut().cut();
        }
        self.message = Some(match (cut, ok) {
            (_, false) => String::from("写入剪贴板失败"),
            (true, true) => String::from("已剪切"),
            (false, true) => String::from("已复制"),
        });
        true
    }

    fn paste(&mut self) -> bool {
        if self.refuse_edit() {
            return true;
        }
        match clipboard::paste() {
            Some(text) => {
                self.buffer_mut().insert_str(&text);
                self.message = Some(String::from("已粘贴"));
                self.scroll_to_cursor();
            }
            None => self.message = Some(String::from("剪贴板为空")),
        }
        true
    }

    fn open_search(&mut self, replace_mode: bool) -> bool {
        let selected = self
            .buffer()
            .selected_text()
            .filter(|text| !text.contains('\n'));
        let state = self
            .search
            .get_or_insert_with(|| SearchState::new(replace_mode));
        state.replace_mode |= replace_mode;
        state.replace_focus = replace_mode;
        if state.find.is_empty() {
            if let Some(text) = selected {
                state.find.set_text(text);
            }
        }
        self.message = None;
        self.touch_caret();
        true
    }

    fn close_search(&mut self) -> bool {
        if self.search.take().is_none() {
            return false;
        }
        self.touch_caret();
        true
    }

    fn replace_mode(&self) -> bool {
        self.search
            .as_ref()
            .map(|state| state.replace_mode)
            .unwrap_or(false)
    }

    fn search_needle(&self) -> String {
        self.search
            .as_ref()
            .map(|state| state.find.text().to_string())
            .unwrap_or_default()
    }

    fn replace_text(&self) -> String {
        self.search
            .as_ref()
            .map(|state| state.replace.text().to_string())
            .unwrap_or_default()
    }

    fn search_field_mut(&mut self) -> Option<&mut Field> {
        let state = self.search.as_mut()?;
        Some(match state.replace_focus {
            true => &mut state.replace,
            false => &mut state.find,
        })
    }

    fn dialog_field_mut(&mut self) -> Option<&mut Field> {
        Some(&mut self.dialog.as_mut()?.field)
    }

    fn find_step(&mut self, forward: bool) -> bool {
        let needle = self.search_needle();
        if needle.is_empty() {
            self.message = Some(String::from("输入要查找的内容"));
            return true;
        }
        let selection = self.buffer().selection();
        let from = match (forward, selection) {
            (true, Some((_, end))) => end,
            (false, Some((start, _))) => start,
            (_, None) => self.buffer().cursor,
        };
        let hit =
            self.buffer().find(&needle, from, forward).or_else(
                || match forward {
                    true => self.buffer().find(&needle, Pos::new(0, 0), true),
                    false => self.buffer().find(
                        &needle,
                        Pos::new(
                            self.buffer().line_count().saturating_sub(1),
                            usize::MAX,
                        ),
                        false,
                    ),
                },
            );
        match hit {
            Some((start, end)) => {
                let buffer = self.buffer_mut();
                buffer.set_cursor(start, false);
                buffer.set_cursor(end, true);
                self.message = None;
                self.touch_caret();
                self.scroll_to_cursor();
                true
            }
            None => {
                self.message = Some(format!("没有找到「{needle}」"));
                true
            }
        }
    }

    /// 查找词改动后跳到第一个命中。
    fn search_after_edit(&mut self) {
        let needle = self.search_needle();
        if needle.is_empty() {
            self.message = None;
            return;
        }
        match self.buffer().find(&needle, Pos::new(0, 0), true) {
            Some((start, end)) => {
                let buffer = self.buffer_mut();
                buffer.set_cursor(start, false);
                buffer.set_cursor(end, true);
                self.message = None;
                self.scroll_to_cursor();
            }
            None => self.message = Some(format!("没有找到「{needle}」")),
        }
    }

    fn search_enter(&mut self) -> bool {
        match self.search.as_ref().map(|state| state.replace_focus) {
            Some(true) => self.replace_one(),
            _ => self.find_step(true),
        }
    }

    fn toggle_search_focus(&mut self) -> bool {
        let Some(state) = self.search.as_mut() else {
            return false;
        };
        if !state.replace_mode {
            return false;
        }
        state.replace_focus = !state.replace_focus;
        self.touch_caret();
        true
    }

    fn replace_one(&mut self) -> bool {
        if self.refuse_edit() {
            return true;
        }
        let needle = self.search_needle();
        let with = self.replace_text();
        if needle.is_empty() {
            self.message = Some(String::from("输入要查找的内容"));
            return true;
        }
        let selected = self.buffer().selection().filter(|_| {
            self.buffer().selected_text().as_deref() == Some(needle.as_str())
        });
        let hit = match selected {
            Some(range) => Some(range),
            None => self.buffer().find(&needle, self.buffer().cursor, true),
        };
        let Some((start, end)) = hit else {
            self.message = Some(format!("没有找到「{needle}」"));
            return true;
        };
        self.buffer_mut().replace_range(start, end, &with);
        self.message = Some(String::from("已替换"));
        self.touch_caret();
        self.scroll_to_cursor();
        self.find_step(true);
        true
    }

    fn replace_all(&mut self) -> bool {
        if self.refuse_edit() {
            return true;
        }
        let needle = self.search_needle();
        let with = self.replace_text();
        if needle.is_empty() {
            self.message = Some(String::from("输入要查找的内容"));
            return true;
        }
        let count = self.buffer_mut().replace_all(&needle, &with);
        self.message = Some(format!("已替换 {count} 处"));
        self.touch_caret();
        self.scroll_to_cursor();
        true
    }

    fn open_menu(&mut self, kind: layout::MenuKind) {
        self.menu_kind = kind;
        self.menu.open();
        self.option_open = None;
        self.menu_hover = None;
        self.menu_press = None;
        self.touch_caret();
    }

    fn close_menu(&mut self) {
        self.menu.close();
        self.option_open = None;
        self.menu_hover = None;
        self.menu_press = None;
    }

    /// 点击触发按钮：同一按钮收起，另一个按钮直接换到那一套菜单。
    fn toggle_menu(&mut self, kind: layout::MenuKind) -> bool {
        if self.menu.is_open() && self.menu_kind == kind {
            self.close_menu();
            return true;
        }
        self.open_menu(kind);
        true
    }

    fn run_action(&mut self, action: layout::Action) -> bool {
        match action {
            layout::Action::NewTab => self.new_tab(),
            layout::Action::Open => self.open_dialog(DialogKind::Open),
            layout::Action::Save => self.save(),
            layout::Action::SaveAs => self.open_dialog(DialogKind::SaveAs),
            layout::Action::Find => self.open_search(false),
            layout::Action::Replace => self.open_search(true),
            layout::Action::Undo => self.undo(),
            layout::Action::Redo => self.redo(),
            layout::Action::About => {
                self.message = Some(format!(
                    "yl-note {} · 轻量文本编辑器",
                    env!("CARGO_PKG_VERSION")
                ));
                true
            }
            layout::Action::Quit => self.close_window(),
        }
    }

    /// 主题由守护进程统一改写并广播，组件本地只保留选中态。
    fn set_theme(&mut self, mode: ThemeMode) -> bool {
        match yl_ipc::transport::send_request(&yl_ipc::Request::SetTheme {
            mode,
        }) {
            Ok(yl_ipc::Response::Ok { message }) => {
                self.theme = mode;
                self.message = Some(message);
            }
            Ok(yl_ipc::Response::Error { message }) => {
                self.message = Some(format!("切换失败：{message}"))
            }
            Ok(_) => {}
            Err(error) => {
                self.message = Some(format!("守护进程不可达：{error}"))
            }
        }
        true
    }

    fn set_font_size(&mut self, size: f32) -> bool {
        if self.font_size == size {
            return false;
        }
        self.font_size = size;
        self.message = Some(format!("字号 {}", size as i32));
        self.touch_caret();
        true
    }

    fn set_encoding(&mut self, encoding: Encoding) -> bool {
        self.buffer_mut().encoding = encoding;
        self.buffer_mut().dirty = true;
        self.message = Some(format!("编码 {}", encoding.name()));
        true
    }

    fn set_language(&mut self, language: Language) -> bool {
        self.tabs[self.active].language = language;
        self.message = Some(format!("文本类型 {}", language.name()));
        true
    }

    fn set_eol(&mut self, eol: LineEnding) -> bool {
        self.buffer_mut().eol = eol;
        self.buffer_mut().dirty = true;
        self.message = Some(format!("换行符 {}", eol.label()));
        true
    }

    /// 菜单内落点对应的反馈槽位。
    fn menu_slot_at(&self, layout: &Layout, x: f32, y: f32) -> Option<usize> {
        match self.menu_kind {
            layout::MenuKind::File => layout::file_row_at(layout, x, y)
                .map(|row| slots::FILE_ITEM + row),
            layout::MenuKind::View => self.view_slot_at(layout, x, y),
        }
    }

    fn view_slot_at(&self, layout: &Layout, x: f32, y: f32) -> Option<usize> {
        if let Some(control) = self.option_open {
            let options = layout::option_panel(layout, control);
            if let Some(index) =
                options.rows.iter().position(|row| row.contains(x, y))
            {
                return Some(
                    slots::OPTION + Self::option_base(control) + index,
                );
            }
        }
        let panel = layout::view_panel(layout);
        if let Some(index) =
            panel.theme_hits.iter().position(|hit| hit.contains(x, y))
        {
            return Some(slots::THEME + index);
        }
        if panel.slider.contains(x, y) {
            return Some(slots::SLIDER);
        }
        panel
            .rows
            .iter()
            .position(|row| row.contains(x, y))
            .map(|index| slots::ROW + index)
    }

    fn option_base(control: layout::ViewControl) -> usize {
        control.index() * slots::MAX_OPTION
    }

    /// 功能面板里的点击：主题图标、字号滑块与三个下拉行。
    fn click_view(&mut self, layout: &Layout, x: f32, y: f32) -> bool {
        if let Some(control) = self.option_open {
            let options = layout::option_panel(layout, control);
            if let Some(index) =
                options.rows.iter().position(|row| row.contains(x, y))
            {
                return self.pick_option(control, index);
            }
        }
        let panel = layout::view_panel(layout);
        if let Some(index) =
            panel.theme_hits.iter().position(|hit| hit.contains(x, y))
        {
            let mode =
                [ThemeMode::Auto, ThemeMode::Light, ThemeMode::Dark][index];
            self.option_open = None;
            return self.set_theme(mode);
        }
        if panel.slider.contains(x, y) {
            let size = Self::font_size_at(&panel.slider, x);
            self.option_open = None;
            return self.set_font_size(size);
        }
        if let Some(index) =
            panel.rows.iter().position(|row| row.contains(x, y))
        {
            let control = layout::ViewControl::ALL[index];
            if !control.is_select() {
                self.option_open = None;
                return self.toggle_view(control);
            }
            self.option_open = match self.option_open {
                Some(open) if open == control => None,
                _ => Some(control),
            };
            return true;
        }
        if panel.card.contains(x, y) && self.option_open.is_some() {
            self.option_open = None;
            return true;
        }
        panel.card.contains(x, y)
    }

    fn pick_option(
        &mut self,
        control: layout::ViewControl,
        index: usize,
    ) -> bool {
        self.option_open = None;
        match control {
            layout::ViewControl::Encoding => {
                self.set_encoding(Encoding::ALL[index])
            }
            layout::ViewControl::Language => {
                self.set_language(Language::ALL[index])
            }
            layout::ViewControl::Eol => self.set_eol(LineEnding::ALL[index]),
            layout::ViewControl::LineSpacing => {
                self.set_line_spacing(layout::LineSpacing::ALL[index])
            }
            layout::ViewControl::Indent => {
                self.set_indent(layout::INDENTS[index])
            }
            _ => false,
        }
    }

    /// 开关行的点击：翻转对应的显示开关。
    fn toggle_view(&mut self, control: layout::ViewControl) -> bool {
        match control {
            layout::ViewControl::Gutter => {
                self.gutter = !self.gutter;
                self.message = Some(format!(
                    "行号{}",
                    match self.gutter {
                        true => "已显示",
                        false => "已隐藏",
                    }
                ));
            }
            layout::ViewControl::HighlightLine => {
                self.highlight_line = !self.highlight_line;
            }
            layout::ViewControl::StatusBar => {
                self.status_bar = !self.status_bar;
            }
            layout::ViewControl::ReadOnly => {
                self.read_only = !self.read_only;
                self.message = Some(match self.read_only {
                    true => String::from("已切换为只读"),
                    false => String::from("已切换为可编辑"),
                });
            }
            _ => return false,
        }
        self.touch_caret();
        true
    }

    fn set_line_spacing(&mut self, spacing: layout::LineSpacing) -> bool {
        if self.line_spacing == spacing {
            return false;
        }
        self.line_spacing = spacing;
        self.message = Some(format!("行距 {}", spacing.name()));
        self.touch_caret();
        self.scroll_to_cursor();
        true
    }

    fn set_indent(&mut self, width: usize) -> bool {
        if self.indent == width {
            return false;
        }
        self.indent = width;
        self.message = Some(format!("缩进 {width} 空格"));
        true
    }

    /// 滑块落点对应的字号档位。
    fn font_size_at(slider: &Rect, x: f32) -> f32 {
        let metrics = yl_ui::widget::slider_metrics(*slider);
        let span = (metrics.track.w - metrics.inset * 2.0).max(1.0);
        let t = ((x - metrics.track.x - metrics.inset) / span).clamp(0.0, 1.0);
        let index = (t * (FONT_SIZES.len() - 1) as f32).round() as usize;
        FONT_SIZES[index]
    }

    /// 指针落点对应的反馈槽位；空白处返回 `None`。
    fn slot_at(&self, layout: &Layout, x: f32, y: f32) -> Option<usize> {
        if layout::close_at(layout, x, y) {
            return Some(slots::CLOSE);
        }
        if layout::file_at(layout, x, y) {
            return Some(slots::FILE);
        }
        if layout::newtab_at(layout, x, y) {
            return Some(slots::NEW_TAB);
        }
        if layout::menu_at(layout, x, y) {
            return Some(slots::MENU);
        }
        if let Some((index, close)) =
            layout::tab_at(layout, self.tabs.len(), x, y)
        {
            return Some(match close {
                true => slots::TAB_CLOSE + index,
                false => slots::TAB + index,
            });
        }
        if let Some(found) = layout::search_slots(layout, self.replace_mode()) {
            for (offset, rect) in [
                found.prev,
                found.next,
                found.replace_one,
                found.replace_all,
                found.close,
            ]
            .into_iter()
            .enumerate()
            {
                if rect.w > 0.0 && rect.contains(x, y) {
                    return Some(slots::SEARCH + offset);
                }
            }
        }
        if self.close_confirm {
            let geometry =
                layout::confirm_dialog(self.size.0 as f32, self.size.1 as f32);
            for (offset, rect) in
                [geometry.cancel, geometry.discard, geometry.save]
                    .into_iter()
                    .enumerate()
            {
                if rect.contains(x, y) {
                    return Some(slots::DIALOG + offset);
                }
            }
            return None;
        }
        if self.dialog.is_some() {
            let geometry =
                layout::dialog(self.size.0 as f32, self.size.1 as f32);
            if geometry.cancel.contains(x, y) {
                return Some(slots::DIALOG);
            }
            if geometry.confirm.contains(x, y) {
                return Some(slots::DIALOG + 1);
            }
        }
        None
    }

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
        if self.close_confirm {
            return self.on_confirm_key(code);
        }
        if self.dialog.is_some() {
            return self.on_dialog_key(code);
        }
        if self.ctrl {
            return self.on_ctrl(code);
        }
        if self.search.is_some() {
            return self.on_search_key(code);
        }
        self.on_document_key(code)
    }

    /// 确认框按键：Esc 取消，回车等同「保存」，其余按键一概吞掉。
    fn on_confirm_key(&mut self, code: u32) -> bool {
        match keymap::named(code) {
            Some(NamedKey::Escape) => self.close_confirm = false,
            Some(NamedKey::Enter) => return self.save_close(),
            _ => {}
        }
        true
    }

    fn on_dialog_key(&mut self, code: u32) -> bool {
        match keymap::named(code) {
            Some(NamedKey::Escape) => {
                self.dialog = None;
                self.pending_close = false;
                self.message = Some(String::from("已取消"));
                return true;
            }
            Some(NamedKey::Enter) => return self.confirm_dialog(),
            Some(NamedKey::Backspace) => {
                let changed = self.dialog_field_mut().map(Field::backspace);
                return changed.unwrap_or(false);
            }
            Some(NamedKey::Delete) => {
                if let Some(field) = self.dialog_field_mut() {
                    field.delete_forward();
                }
                return true;
            }
            Some(NamedKey::Left) => {
                if let Some(field) = self.dialog_field_mut() {
                    field.move_caret(-1);
                }
                return true;
            }
            Some(NamedKey::Right) => {
                if let Some(field) = self.dialog_field_mut() {
                    field.move_caret(1);
                }
                return true;
            }
            Some(NamedKey::Home) => {
                if let Some(field) = self.dialog_field_mut() {
                    field.move_home();
                }
                return true;
            }
            Some(NamedKey::End) => {
                if let Some(field) = self.dialog_field_mut() {
                    field.move_end();
                }
                return true;
            }
            _ => {}
        }
        if let Some(ch) = keymap::text(code, self.shift) {
            if let Some(field) = self.dialog_field_mut() {
                field.insert_char(ch);
            }
            self.touch_caret();
            return true;
        }
        false
    }

    fn on_search_key(&mut self, code: u32) -> bool {
        match keymap::named(code) {
            Some(NamedKey::Escape) => return self.close_search(),
            Some(NamedKey::Enter) => return self.search_enter(),
            Some(NamedKey::Tab) => return self.toggle_search_focus(),
            Some(NamedKey::Backspace) => {
                let changed = self.search_field_mut().map(Field::backspace);
                if changed.unwrap_or(false) {
                    self.touch_caret();
                    self.search_after_edit();
                }
                return changed.unwrap_or(false);
            }
            Some(NamedKey::Delete) => {
                if let Some(field) = self.search_field_mut() {
                    field.delete_forward();
                    self.touch_caret();
                    self.search_after_edit();
                }
                return true;
            }
            Some(NamedKey::Left) => {
                if let Some(field) = self.search_field_mut() {
                    field.move_caret(-1);
                }
                return true;
            }
            Some(NamedKey::Right) => {
                if let Some(field) = self.search_field_mut() {
                    field.move_caret(1);
                }
                return true;
            }
            Some(NamedKey::Home) => {
                if let Some(field) = self.search_field_mut() {
                    field.move_home();
                }
                return true;
            }
            Some(NamedKey::End) => {
                if let Some(field) = self.search_field_mut() {
                    field.move_end();
                }
                return true;
            }
            _ => {}
        }
        if let Some(ch) = keymap::text(code, self.shift) {
            if let Some(field) = self.search_field_mut() {
                field.insert_char(ch);
            }
            self.touch_caret();
            self.search_after_edit();
            return true;
        }
        false
    }

    fn on_ctrl(&mut self, code: u32) -> bool {
        let changed = match code {
            KEY_S if self.shift => self.open_dialog(DialogKind::SaveAs),
            KEY_S => self.save(),
            KEY_F => self.open_search(false),
            KEY_H => self.open_search(true),
            KEY_Z => self.undo(),
            KEY_Y => self.redo(),
            KEY_A => {
                self.buffer_mut().select_all();
                true
            }
            KEY_C => self.copy(false),
            KEY_X => self.copy(true),
            KEY_V => self.paste(),
            KEY_W => self.close_tab(self.active),
            KEY_N => self.new_tab(),
            _ => false,
        };
        if changed {
            self.touch_caret();
        }
        changed
    }

    fn on_document_key(&mut self, code: u32) -> bool {
        let edits = matches!(
            keymap::named(code),
            Some(
                NamedKey::Enter
                    | NamedKey::Backspace
                    | NamedKey::Delete
                    | NamedKey::Tab
            )
        );
        if self.read_only && (edits || keymap::text(code, self.shift).is_some())
        {
            return self.refuse_edit();
        }
        if let Some(ch) = keymap::text(code, self.shift) {
            // 直接敲字说明用户在绕过输入法：留着旧预编辑会与正文叠在一起。
            self.preedit.clear();
            self.buffer_mut().insert_char(ch);
            self.message = None;
            self.touch_caret();
            self.scroll_to_cursor();
            return true;
        }
        let extend = self.shift;
        // 改正文的按键同样代表绕过输入法，预编辑不能留着。
        if edits {
            self.preedit.clear();
        }
        let changed = match keymap::named(code) {
            Some(NamedKey::Enter) => {
                self.buffer_mut().newline();
                true
            }
            Some(NamedKey::Backspace) => {
                self.buffer_mut().backspace();
                true
            }
            Some(NamedKey::Delete) => {
                self.buffer_mut().delete_forward();
                true
            }
            Some(NamedKey::Tab) => {
                let indent = " ".repeat(self.indent);
                self.buffer_mut().insert_str(&indent);
                true
            }
            Some(NamedKey::Left) => {
                self.buffer_mut().move_left(extend);
                true
            }
            Some(NamedKey::Right) => {
                self.buffer_mut().move_right(extend);
                true
            }
            Some(NamedKey::Up) => {
                self.buffer_mut().move_up(extend);
                true
            }
            Some(NamedKey::Down) => {
                self.buffer_mut().move_down(extend);
                true
            }
            Some(NamedKey::Home) => {
                self.buffer_mut().move_home(extend);
                true
            }
            Some(NamedKey::End) => {
                self.buffer_mut().move_end(extend);
                true
            }
            Some(NamedKey::PageUp) => {
                let rows = self.layout().rows.max(1);
                self.buffer_mut().move_page(rows, false, extend);
                true
            }
            Some(NamedKey::PageDown) => {
                let rows = self.layout().rows.max(1);
                self.buffer_mut().move_page(rows, true, extend);
                true
            }
            Some(NamedKey::Escape) => return self.close_window(),
            _ => false,
        };
        if changed {
            self.message = None;
            self.touch_caret();
            self.scroll_to_cursor();
        }
        changed
    }

    fn scroll_to_cursor(&mut self) {
        let rows = self.layout().rows.max(1);
        self.buffer_mut().scroll_to_cursor(rows);
    }

    fn touch_caret(&mut self) {
        self.caret_anchor = Instant::now();
        self.caret_on = true;
    }

    /// 输入法候选窗该贴在哪儿：当前聚焦的输入框，或正文光标。
    fn text_cursor(&self) -> CursorRect {
        let layout = self.layout();
        if self.dialog.is_some() {
            let geometry =
                layout::dialog(self.size.0 as f32, self.size.1 as f32);
            return CursorRect::new(
                geometry.field.x + 12.0,
                geometry.field.y,
                layout.advance,
                geometry.field.h,
            );
        }
        if let Some(found) = layout::search_slots(&layout, self.replace_mode())
        {
            let focused = match self.search.as_ref().map(|s| s.replace_focus) {
                Some(true) if self.replace_mode() => found.replace,
                _ => found.find,
            };
            return CursorRect::new(
                focused.x + 12.0,
                focused.y,
                layout.advance,
                focused.h,
            );
        }
        let (x, y) = layout::cursor_pixel(&layout, self.buffer());
        CursorRect::new(x, y, layout.advance, layout.line_h)
    }

    /// 输入法下发的一批结果：预编辑只画在光标处，上屏才写进正文。
    fn on_text_input(&mut self, event: &TextInputEvent) -> bool {
        if self.close_confirm {
            return false;
        }
        if self.dialog.is_some() {
            let Some(field) = self.dialog_field_mut() else {
                return false;
            };
            if matches!(apply(field, event), Change::None) {
                return false;
            }
            self.touch_caret();
            return true;
        }
        if self.search.is_some() {
            let Some(field) = self.search_field_mut() else {
                return false;
            };
            let change = apply(field, event);
            if matches!(change, Change::None) {
                return false;
            }
            if matches!(change, Change::Text) {
                self.search_after_edit();
            }
            self.touch_caret();
            return true;
        }
        if self.read_only
            && matches!(
                event,
                TextInputEvent::Commit { .. } | TextInputEvent::Delete { .. }
            )
        {
            self.preedit.clear();
            self.refuse_edit();
            return true;
        }
        match event {
            TextInputEvent::Preedit { text, .. } => {
                if self.preedit == *text {
                    return false;
                }
                self.preedit.clone_from(text);
                true
            }
            TextInputEvent::Commit { text } => {
                let had = !self.preedit.is_empty();
                self.preedit.clear();
                if text.is_empty() {
                    return had;
                }
                self.buffer_mut().insert_str(text);
                self.message = None;
                self.touch_caret();
                self.scroll_to_cursor();
                true
            }
            // 输入法改写已上屏内容：协议给的是字节数，交给缓冲折算成字符。
            TextInputEvent::Delete { before, after } => {
                let had = !self.preedit.is_empty();
                self.preedit.clear();
                self.buffer_mut().delete_surrounding(*before, *after);
                self.message = None;
                self.touch_caret();
                self.scroll_to_cursor();
                had || *before > 0 || *after > 0
            }
        }
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button != PointerButton::Left {
            return false;
        }
        let layout = self.layout();
        let (xf, yf) = (x as f32, y as f32);

        if self.close_confirm {
            let geometry =
                layout::confirm_dialog(self.size.0 as f32, self.size.1 as f32);
            if geometry.cancel.contains(xf, yf) {
                self.close_confirm = false;
                return true;
            }
            if geometry.discard.contains(xf, yf) {
                return self.discard_close();
            }
            if geometry.save.contains(xf, yf) {
                return self.save_close();
            }
            return true;
        }

        if self.dialog.is_some() {
            let geometry =
                layout::dialog(self.size.0 as f32, self.size.1 as f32);
            if geometry.cancel.contains(xf, yf) {
                self.dialog = None;
                self.pending_close = false;
                self.message = Some(String::from("已取消"));
                return true;
            }
            if geometry.confirm.contains(xf, yf) {
                return self.confirm_dialog();
            }
            // 模态：卡片以外的点击同样吞掉。
            return true;
        }

        if self.menu.is_open() {
            if layout::file_at(&layout, xf, yf) {
                return self.toggle_menu(layout::MenuKind::File);
            }
            if layout::menu_at(&layout, xf, yf) {
                return self.toggle_menu(layout::MenuKind::View);
            }
            match self.menu_kind {
                layout::MenuKind::View => {
                    if self.click_view(&layout, xf, yf) {
                        return true;
                    }
                }
                layout::MenuKind::File => {
                    if let Some(index) = layout::file_row_at(&layout, xf, yf) {
                        if self
                            .menu_enabled()
                            .get(index)
                            .copied()
                            .unwrap_or(true)
                        {
                            let action = layout::FILE_ENTRIES[index].action;
                            self.close_menu();
                            return self.run_action(action);
                        }
                        return true;
                    }
                    if layout::file_menu(&layout).card.contains(xf, yf) {
                        return true;
                    }
                }
            }
            self.close_menu();
        }

        if layout::file_at(&layout, xf, yf) {
            return self.toggle_menu(layout::MenuKind::File);
        }
        if layout::menu_at(&layout, xf, yf) {
            return self.toggle_menu(layout::MenuKind::View);
        }
        if layout::close_at(&layout, xf, yf) {
            return self.close_window();
        }
        if layout::newtab_at(&layout, xf, yf) {
            return self.new_tab();
        }
        if let Some((index, on_close)) =
            layout::tab_at(&layout, self.tabs.len(), xf, yf)
        {
            return match on_close {
                true => self.close_tab(index),
                false => {
                    self.active = index;
                    self.message = None;
                    self.touch_caret();
                    true
                }
            };
        }
        if let Some(found) = layout::search_slots(&layout, self.replace_mode())
        {
            if found.close.contains(xf, yf) {
                return self.close_search();
            }
            if found.prev.contains(xf, yf) {
                return self.find_step(false);
            }
            if found.next.contains(xf, yf) {
                return self.find_step(true);
            }
            if self.replace_mode() {
                if found.replace_one.w > 0.0
                    && found.replace_one.contains(xf, yf)
                {
                    return self.replace_one();
                }
                if found.replace_all.w > 0.0
                    && found.replace_all.contains(xf, yf)
                {
                    return self.replace_all();
                }
                if found.replace.w > 0.0 && found.replace.contains(xf, yf) {
                    if let Some(state) = self.search.as_mut() {
                        state.replace_focus = true;
                    }
                    self.touch_caret();
                    return true;
                }
            }
            if found.find.contains(xf, yf) {
                if let Some(state) = self.search.as_mut() {
                    state.replace_focus = false;
                }
                self.touch_caret();
                return true;
            }
            if layout
                .search
                .map(|bar| bar.contains(xf, yf))
                .unwrap_or(false)
            {
                return true;
            }
        }

        let pos = layout::pos_at(&layout, self.buffer(), xf, yf);
        let shift = self.shift;
        self.buffer_mut().set_cursor(pos, shift);
        self.dragging = true;
        self.touch_caret();
        true
    }

    /// 指针按下：记录落点，供松手清空；反馈进度由 [`Self::sync_feedback`] 驱动。
    fn on_press(&mut self, button: PointerButton, x: f64, y: f64) {
        if button != PointerButton::Left {
            return;
        }
        let layout = self.layout();
        let (xf, yf) = (x as f32, y as f32);
        self.press = self.slot_at(&layout, xf, yf);
        self.menu_press = match self.menu.is_open() {
            true => self.menu_slot_at(&layout, xf, yf),
            false => None,
        };
    }

    fn on_release(&mut self) -> bool {
        self.dragging = false;
        let had = self.press.is_some() || self.menu_press.is_some();
        self.press = None;
        self.menu_press = None;
        had
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        let layout = self.layout();
        let (xf, yf) = (x as f32, y as f32);
        let slot = self.slot_at(&layout, xf, yf);
        let menu_slot = match self.menu.is_open() {
            true => self.menu_slot_at(&layout, xf, yf),
            false => None,
        };
        let changed = slot != self.hover || menu_slot != self.menu_hover;
        self.hover = slot;
        self.menu_hover = menu_slot;
        if !self.dragging {
            return changed;
        }
        let pos = layout::pos_at(&layout, self.buffer(), xf, yf);
        self.buffer_mut().set_cursor(pos, true);
        true
    }

    fn sync_caret(&mut self, now: Instant) -> bool {
        let lit = caret_lit(now.duration_since(self.caret_anchor).as_millis());
        if self.caret_on == lit {
            return false;
        }
        self.caret_on = lit;
        true
    }

    /// 四个开关行的目标进度：开为 `1`，关为 `0`。
    fn switch_targets(&self) -> Vec<f32> {
        let mut targets = vec![0.0; layout::ViewControl::ALL.len()];
        for (control, on) in [
            (layout::ViewControl::Gutter, self.gutter),
            (layout::ViewControl::HighlightLine, self.highlight_line),
            (layout::ViewControl::StatusBar, self.status_bar),
            (layout::ViewControl::ReadOnly, self.read_only),
        ] {
            targets[control.index()] = match on {
                true => 1.0,
                false => 0.0,
            };
        }
        targets
    }

    /// 把悬停 / 按下落点与抽屉进度推给进度集，返回是否还有过渡在跑。
    fn sync_feedback(&mut self, now: Instant) -> bool {
        let caret = self.sync_caret(now);
        let hover = self.hover.or(self.menu_hover);
        let press = self.press.or(self.menu_press);
        let buttons = self.buttons.sync(slots::COUNT, hover, press, now);
        let drawer = self.menu.sync(now);
        let switches = self.switches.sync(&self.switch_targets(), now);
        caret || buttons || drawer || switches
    }

    /// 清空悬停 / 按下状态与进度，用于指针离开。
    fn reset_feedback(&mut self) {
        self.hover = None;
        self.press = None;
        self.menu_hover = None;
        self.menu_press = None;
        self.buttons.clear();
        self.switches.clear();
        self.switches.sync(&self.switch_targets(), Instant::now());
        self.switches.settle();
    }

    fn idle_wait(&self, now: Instant) -> u32 {
        caret_remaining(now.duration_since(self.caret_anchor).as_millis())
            .min(pace::IDLE_WAIT_MS)
    }

    fn on_scroll(&mut self, value: f64) -> bool {
        if value == 0.0 {
            return false;
        }
        let delta = match value < 0.0 {
            true => -WHEEL_LINES,
            false => WHEEL_LINES,
        };
        let rows = self.layout().rows.max(1);
        let before = self.buffer().scroll_line;
        self.buffer_mut().scroll_by(delta, rows);
        self.buffer().scroll_line != before
    }
}

pub fn run() -> ExitCode {
    yl_app::run(
        EditorApp::new(),
        Spec {
            component: Component::Note,
            app_id: "yl-note",
            title: "文本编辑器",
            base_size: (WIDTH, HEIGHT),
        },
    )
}

impl WindowState for EditorApp {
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
        EditorApp::reload(self);
    }

    fn on_show(&mut self, view: &str) -> bool {
        if view.is_empty() {
            return false;
        }
        self.open(&paths::expand_tilde(view));
        true
    }

    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        EditorApp::on_key(self, code, pressed)
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        EditorApp::on_motion(self, x, y)
    }

    fn on_press(&mut self, button: PointerButton, x: f64, y: f64) {
        EditorApp::on_press(self, button, x, y);
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        EditorApp::on_click(self, button, x, y)
    }

    fn on_release(&mut self) -> bool {
        EditorApp::on_release(self)
    }

    fn on_scroll(&mut self, value: f64) -> bool {
        EditorApp::on_scroll(self, value)
    }

    fn reset_feedback(&mut self) {
        EditorApp::reset_feedback(self);
    }

    fn overlay_open(&self) -> bool {
        self.dialog.is_some() || self.menu.is_open() || self.close_confirm
    }

    fn title_hit(&self, x: f32, y: f32) -> bool {
        layout::title_at(&self.layout(), x, y)
    }

    fn sync_feedback(&mut self, now: Instant) -> bool {
        EditorApp::sync_feedback(self, now)
    }

    fn idle_wait(&mut self, now: Instant) -> u32 {
        EditorApp::idle_wait(self, now)
    }

    fn text_cursor(&self) -> Option<CursorRect> {
        Some(EditorApp::text_cursor(self))
    }

    fn on_text_input(&mut self, event: &TextInputEvent) -> bool {
        EditorApp::on_text_input(self, event)
    }

    fn paint(&mut self, canvas: &mut Canvas, text: &mut TextEngine) {
        let scene = self.scene();
        paint::draw(canvas, text, &scene);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_ui::palette_from;

    fn app_with(text: &str) -> EditorApp {
        let config = yl_core::config::Config::default();
        let palette = palette_from(&config);
        let spec = MotionSpec::from_config(&config.motion);
        EditorApp {
            tabs: vec![Tab {
                buffer: Buffer::from_text(text),
                language: Language::Rust,
            }],
            active: 0,
            tokens: Tokens::from_palette(&palette),
            shape: Shape::from_bar(20, 14),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            size: (WIDTH, HEIGHT),
            font_size: DEFAULT_FONT_SIZE,
            shift: false,
            ctrl: false,
            dragging: false,
            hover: None,
            press: None,
            buttons: FeedbackSet::new(spec),
            menu: DrawerTransition::new(spec),
            menu_kind: layout::MenuKind::File,
            option_open: None,
            menu_hover: None,
            menu_press: None,
            theme: config.theme.mode,
            line_spacing: layout::LineSpacing::Standard,
            indent: 4,
            gutter: true,
            highlight_line: true,
            status_bar: true,
            read_only: false,
            switches: SpringSet::new(spec),
            search: None,
            dialog: None,
            close_confirm: false,
            pending_close: false,
            preedit: String::new(),
            message: None,
            caret_anchor: Instant::now(),
            caret_on: true,
            quit: false,
        }
    }

    fn temp_file(name: &str) -> PathBuf {
        let unique = format!(
            "yl-note-{}-{}-{name}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        std::env::temp_dir().join(unique)
    }

    #[test]
    fn typing_inserts_and_clears_message() {
        let mut app = app_with("hi");
        app.buffer_mut().set_cursor(Pos::new(0, 2), false);
        assert!(app.on_key(57, true));
        assert_eq!(app.buffer().line(0), "hi ");
        assert!(app.message.is_none());
    }

    #[test]
    fn shift_extends_selection_on_arrow() {
        let mut app = app_with("abcdef");
        app.buffer_mut().set_cursor(Pos::new(0, 5), false);
        assert!(!app.on_key(42, true));
        assert!(app.on_key(105, true));
        assert_eq!(
            app.buffer().selection(),
            Some((Pos::new(0, 4), Pos::new(0, 5)))
        );
        app.on_key(42, false);
    }

    #[test]
    fn ctrl_s_saves_to_disk() {
        let path = temp_file("save.txt");
        let mut app = app_with("hello");
        app.buffer_mut().path = Some(path.clone());
        app.buffer_mut().dirty = true;
        app.ctrl = true;
        assert!(app.on_key(KEY_S, true));
        app.ctrl = false;
        assert!(!app.buffer().dirty);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ctrl_z_and_y_round_trip() {
        let mut app = app_with("abc");
        app.buffer_mut().set_cursor(Pos::new(0, 3), false);
        app.buffer_mut().insert_char('d');
        app.ctrl = true;
        assert!(app.on_key(KEY_Z, true));
        assert_eq!(app.buffer().line(0), "abc");
        assert!(app.on_key(KEY_Y, true));
        assert_eq!(app.buffer().line(0), "abcd");
        app.ctrl = false;
    }

    #[test]
    fn escape_asks_before_closing_with_unsaved_changes() {
        let mut app = app_with("x");
        app.buffer_mut().insert_char('y');
        assert!(app.on_key(1, true));
        assert!(app.close_confirm, "有未保存修改时应弹确认框");
        assert!(!app.quit);
        assert!(app.on_key(1, true));
        assert!(!app.close_confirm, "确认框里 Esc 只收起浮层");
        app.buffer_mut().dirty = false;
        assert!(app.on_key(1, true));
        assert!(app.quit);
    }

    #[test]
    fn confirm_save_writes_disk_then_quits() {
        let path = temp_file("close-save.txt");
        let mut app = app_with("hello");
        app.buffer_mut().path = Some(path.clone());
        app.buffer_mut().insert_char('!');
        assert!(app.close_window());
        assert!(app.close_confirm);
        assert!(app.save_close());
        assert!(app.quit);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "!hello\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn confirm_save_without_path_defers_to_save_as() {
        let path = temp_file("close-save-as.txt");
        let mut app = app_with("hello");
        app.buffer_mut().insert_char('!');
        assert!(app.close_window());
        assert!(app.save_close());
        assert!(!app.quit, "缺路径时应先转「另存为」");
        assert!(app.dialog.is_some());
        assert!(app.pending_close);

        let field = app.dialog.as_mut().unwrap();
        field.field.set_text(path.to_string_lossy().as_ref());
        assert!(app.confirm_dialog());
        assert!(app.quit, "另存为写盘后应继续关闭");
        assert!(!app.pending_close);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn click_sets_cursor_and_drag_extends() {
        let mut app = app_with("abcdef");
        app.size = (WIDTH, HEIGHT);
        let layout = app.layout();
        let x = (layout.text_area.x + layout.advance * 4.0) as f64;
        let y = (layout.text_area.y + layout.line_h * 0.5) as f64;
        assert!(app.on_click(PointerButton::Left, x, y));
        assert_eq!(app.buffer().cursor, Pos::new(0, 4));
        assert!(app.on_motion(x + layout.advance as f64, y));
        assert_eq!(app.buffer().cursor, Pos::new(0, 5));
        assert!(app.buffer().selection().is_some());
        app.on_release();
        assert!(!app.on_motion(x, y));
    }

    #[test]
    fn wheel_scrolls_and_clamps() {
        let mut app = app_with(
            &(0..100)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        );
        app.size = (WIDTH, 400);
        assert!(app.on_scroll(1.0));
        assert!(app.buffer().scroll_line > 0);
        for _ in 0..50 {
            app.on_scroll(-1.0);
        }
        assert_eq!(app.buffer().scroll_line, 0);
    }

    #[test]
    fn opening_missing_file_reports_error() {
        let mut app = app_with("");
        app.open(&temp_file("missing.txt"));
        assert!(app.message.as_deref().unwrap_or("").contains("打开失败"));
    }

    #[test]
    fn press_and_release_track_close_button() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let close = app.layout().close;
        app.on_press(
            PointerButton::Left,
            close.center_x() as f64,
            close.center_y() as f64,
        );
        assert_eq!(app.press, Some(slots::CLOSE), "落在关闭按钮上应记录按下");
        assert!(app.on_release(), "松手应清掉按下落点");
        assert_eq!(app.press, None);
        assert!(!app.on_release(), "重复松手不该重复标脏");
    }

    #[test]
    fn close_button_quits_when_nothing_is_dirty() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let close = app.layout().close;
        assert!(app.on_click(
            PointerButton::Left,
            close.center_x() as f64,
            close.center_y() as f64,
        ));
        assert!(!app.close_confirm, "无改动时不该弹确认框");
        assert!(app.quit);
    }

    #[test]
    fn close_button_asks_before_discarding_unsaved_edits() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        app.buffer_mut().insert_str("x");
        assert!(app.buffer().dirty);
        let close = app.layout().close;
        assert!(app.on_click(
            PointerButton::Left,
            close.center_x() as f64,
            close.center_y() as f64,
        ));
        assert!(app.close_confirm, "有未保存修改时应弹确认框");
        assert!(!app.quit);

        let geometry = layout::confirm_dialog(WIDTH as f32, HEIGHT as f32);
        assert!(app.on_click(
            PointerButton::Left,
            geometry.cancel.center_x() as f64,
            geometry.cancel.center_y() as f64,
        ));
        assert!(!app.close_confirm, "取消应收起确认框");
        assert!(!app.quit);

        assert!(app.on_click(
            PointerButton::Left,
            close.center_x() as f64,
            close.center_y() as f64,
        ));
        assert!(app.close_confirm);
        assert!(app.on_click(
            PointerButton::Left,
            geometry.discard.center_x() as f64,
            geometry.discard.center_y() as f64,
        ));
        assert!(!app.close_confirm);
        assert!(app.quit, "放弃修改应直接关窗");
    }

    #[test]
    fn confirm_dialog_escape_cancels_close() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        app.buffer_mut().insert_str("x");
        assert!(app.close_window());
        assert!(app.close_confirm);
        assert!(app.on_key(1, true));
        assert!(!app.close_confirm);
        assert!(!app.quit);
    }

    #[test]
    fn right_press_does_not_mark_pressed() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let close = app.layout().close;
        app.on_press(
            PointerButton::Right,
            close.center_x() as f64,
            close.center_y() as f64,
        );
        assert_eq!(app.press, None, "右键不参与按下反馈");
    }

    #[test]
    fn feedback_settles_and_stops_requesting_frames() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let close = app.layout().close;
        assert!(app.on_motion(close.center_x() as f64, close.center_y() as f64));
        let mut now = Instant::now();
        assert!(app.sync_feedback(now));
        let mut animating = true;
        let mut frames = 0;
        while animating && frames < 240 {
            now += std::time::Duration::from_millis(16);
            animating = app.sync_feedback(now);
            frames += 1;
        }
        assert!(!animating, "{frames} 帧后仍未收敛");
        assert_eq!(app.buttons.get(slots::CLOSE).hover, 1.0);
    }

    #[test]
    fn reset_feedback_clears_close_progress() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let close = app.layout().close;
        app.on_motion(close.center_x() as f64, close.center_y() as f64);
        app.sync_feedback(Instant::now());
        app.reset_feedback();
        assert_eq!(app.hover, None);
        assert!(app.buttons.hover().is_empty(), "进度集应被清空");
    }

    #[test]
    fn menu_button_toggles_drawer() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let menu = app.layout().menu;
        assert!(app.on_click(
            PointerButton::Left,
            menu.center_x() as f64,
            menu.center_y() as f64
        ));
        assert!(app.menu.is_open());
        assert!(app.on_click(
            PointerButton::Left,
            menu.center_x() as f64,
            menu.center_y() as f64
        ));
        assert!(!app.menu.is_open());
    }

    #[test]
    fn menu_row_opens_replace_bar() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let file = app.layout().file;
        app.on_click(
            PointerButton::Left,
            file.center_x() as f64,
            file.center_y() as f64,
        );
        assert_eq!(app.menu_kind, layout::MenuKind::File);
        let geometry = layout::file_menu(&app.layout());
        let index = layout::FILE_ENTRIES
            .iter()
            .position(|entry| entry.action == layout::Action::Replace)
            .unwrap();
        let row = geometry.rows[index];
        assert!(app.on_click(
            PointerButton::Left,
            row.center_x() as f64,
            row.center_y() as f64
        ));
        assert!(app.search.is_some());
        assert!(!app.menu.is_open());
        assert!(app.replace_mode());
    }

    #[test]
    fn view_panel_sets_font_size_and_eol() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let menu = app.layout().menu;
        app.on_click(
            PointerButton::Left,
            menu.center_x() as f64,
            menu.center_y() as f64,
        );
        assert_eq!(app.menu_kind, layout::MenuKind::View);
        let panel = layout::view_panel(&app.layout());
        let slider = panel.slider;
        app.on_click(
            PointerButton::Left,
            (slider.x + slider.w * 0.6) as f64,
            slider.center_y() as f64,
        );
        assert_eq!(app.font_size, 16.0);

        let eol_row = panel.rows[layout::ViewControl::Eol.index()];
        app.on_click(
            PointerButton::Left,
            eol_row.center_x() as f64,
            eol_row.center_y() as f64,
        );
        assert_eq!(app.option_open, Some(layout::ViewControl::Eol));
        let options =
            layout::option_panel(&app.layout(), layout::ViewControl::Eol);
        let row = options.rows[1];
        app.on_click(
            PointerButton::Left,
            row.center_x() as f64,
            row.center_y() as f64,
        );
        assert_eq!(app.buffer().eol, crate::buffer::LineEnding::CrLf);
        assert!(app.buffer().dirty);
    }

    #[test]
    fn encoding_dropdown_picks_any_entry() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let menu = app.layout().menu;
        app.on_click(
            PointerButton::Left,
            menu.center_x() as f64,
            menu.center_y() as f64,
        );
        let panel = layout::view_panel(&app.layout());
        let row = panel.rows[layout::ViewControl::Encoding.index()];
        app.on_click(
            PointerButton::Left,
            row.center_x() as f64,
            row.center_y() as f64,
        );
        assert_eq!(app.option_open, Some(layout::ViewControl::Encoding));
        let options =
            layout::option_panel(&app.layout(), layout::ViewControl::Encoding);
        assert_eq!(options.rows.len(), Encoding::ALL.len());
        assert!(options.card.bottom() <= app.size.1 as f32);
        let index = Encoding::ALL
            .iter()
            .position(|value| *value == Encoding::Gbk)
            .unwrap();
        let row = options.rows[index];
        app.on_click(
            PointerButton::Left,
            row.center_x() as f64,
            row.center_y() as f64,
        );
        assert_eq!(app.buffer().encoding, Encoding::Gbk);
    }

    #[test]
    fn view_switches_toggle_gutter_and_read_only() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let menu = app.layout().menu;
        app.on_click(
            PointerButton::Left,
            menu.center_x() as f64,
            menu.center_y() as f64,
        );
        let panel = layout::view_panel(&app.layout());
        let gutter = panel.rows[layout::ViewControl::Gutter.index()];
        app.on_click(
            PointerButton::Left,
            gutter.center_x() as f64,
            gutter.center_y() as f64,
        );
        assert!(!app.gutter);
        assert_eq!(app.layout().gutter.w, 0.0, "隐藏行号后不留行号槽");
        assert_eq!(app.option_open, None, "开关行不展开下拉");

        let status = panel.rows[layout::ViewControl::StatusBar.index()];
        app.on_click(
            PointerButton::Left,
            status.center_x() as f64,
            status.center_y() as f64,
        );
        assert!(!app.status_bar);
        assert_eq!(app.layout().status.h, 0.0);

        let read_only = panel.rows[layout::ViewControl::ReadOnly.index()];
        app.on_click(
            PointerButton::Left,
            read_only.center_x() as f64,
            read_only.center_y() as f64,
        );
        assert!(app.read_only);
        app.buffer_mut().set_cursor(Pos::new(0, 5), false);
        assert!(app.on_key(57, true), "只读也要吞掉按键");
        assert_eq!(app.buffer().line(0), "hello");
        assert!(app.message.is_some());
    }

    #[test]
    fn view_select_rows_set_line_spacing_and_indent() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let menu = app.layout().menu;
        app.on_click(
            PointerButton::Left,
            menu.center_x() as f64,
            menu.center_y() as f64,
        );
        let panel = layout::view_panel(&app.layout());
        let spacing = panel.rows[layout::ViewControl::LineSpacing.index()];
        app.on_click(
            PointerButton::Left,
            spacing.center_x() as f64,
            spacing.center_y() as f64,
        );
        let options = layout::option_panel(
            &app.layout(),
            layout::ViewControl::LineSpacing,
        );
        let row = options.rows[0];
        app.on_click(
            PointerButton::Left,
            row.center_x() as f64,
            row.center_y() as f64,
        );
        assert_eq!(app.line_spacing, layout::LineSpacing::Compact);
        assert!(app.layout().line_h < 14.0 * layout::LINE_HEIGHT);

        let indent = panel.rows[layout::ViewControl::Indent.index()];
        app.on_click(
            PointerButton::Left,
            indent.center_x() as f64,
            indent.center_y() as f64,
        );
        let options =
            layout::option_panel(&app.layout(), layout::ViewControl::Indent);
        let row = options.rows[2];
        app.on_click(
            PointerButton::Left,
            row.center_x() as f64,
            row.center_y() as f64,
        );
        assert_eq!(app.indent, 8);
        assert!(app.on_key(15, true), "Tab 应插入缩进宽度的空格");
        assert_eq!(app.buffer().line(0), "        hello");
    }

    #[test]
    fn new_tab_button_adds_and_selects_tab() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let newtab = app.layout().newtab;
        assert!(app.on_click(
            PointerButton::Left,
            newtab.center_x() as f64,
            newtab.center_y() as f64
        ));
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active, 1);
        assert!(app.buffer().lines[0].is_empty());
        assert!(app.layout().tabs.is_some(), "两个标签时应铺标签轨道");
    }

    #[test]
    fn closing_tab_refuses_dirty_buffer() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        app.new_tab();
        app.active = 0;
        app.buffer_mut().insert_char('!');
        let rect = layout::tab_rects(&app.layout(), app.tabs.len())[0];
        let close = yl_ui::Rect::new(
            rect.right() - layout::TAB_CLOSE_W,
            rect.y,
            layout::TAB_CLOSE_W,
            rect.h,
        );
        assert!(app.on_click(
            PointerButton::Left,
            close.center_x() as f64,
            close.center_y() as f64
        ));
        assert_eq!(app.tabs.len(), 2);
        assert!(app.message.as_deref().unwrap_or("").contains("未保存"));
        app.buffer_mut().dirty = false;
        assert!(app.on_click(
            PointerButton::Left,
            close.center_x() as f64,
            close.center_y() as f64
        ));
        assert_eq!(app.tabs.len(), 1);
    }

    #[test]
    fn find_bar_jumps_to_first_match() {
        let mut app = app_with("alpha beta alpha");
        app.ctrl = true;
        assert!(app.on_key(KEY_F, true));
        app.ctrl = false;
        app.search.as_mut().expect("查找栏").find.insert_str("beta");
        app.search_after_edit();
        assert_eq!(
            app.buffer().selection(),
            Some((Pos::new(0, 6), Pos::new(0, 10)))
        );
    }

    #[test]
    fn replace_all_rewrites_every_match() {
        let mut app = app_with("alpha beta alpha");
        app.buffer_mut().set_cursor(Pos::new(0, 0), false);
        app.open_search(true);
        app.search.as_mut().unwrap().find.set_text("alpha");
        app.search.as_mut().unwrap().replace.set_text("gamma");
        assert!(app.replace_all());
        assert_eq!(app.buffer().line(0), "gamma beta gamma");
        assert!(app.message.as_deref().unwrap_or("").contains("2"));
    }

    #[test]
    fn save_as_dialog_writes_file() {
        let path = temp_file("dialog.txt");
        let mut app = app_with("dialog");
        assert!(app.save(), "无路径时应弹出另存为");
        let field = app.dialog.as_mut().unwrap();
        field.field.set_text(path.display().to_string());
        assert!(app.confirm_dialog());
        assert!(app.dialog.is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "dialog\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn dialog_escape_cancels() {
        let mut app = app_with("x");
        app.open_dialog(DialogKind::Open);
        assert!(app.on_key(1, true));
        assert!(app.dialog.is_none());
    }
}
