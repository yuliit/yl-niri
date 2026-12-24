//! 编辑器组件：窗口生命周期、按键分发、保存与滚动。
//!
//! 修改全部委托给 [`Buffer`]，这里只负责把按键翻译成编辑动作，因此绝大多数
//! 行为可以在没有 Wayland 的环境里单测。窗口外壳（表面、帧节拍、增量上传）
//! 由 `yl-app` 统一提供。

use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use yl_app::{Spec, WindowState};
use yl_core::keymap::{self, NamedKey};
use yl_core::paths;
use yl_ipc::Component;
use yl_ui::{
    load_config, Canvas, FeedbackSet, MotionSpec, Shape, TextEngine, Tokens,
    TypeScale,
};
use yl_wayland::{CursorRect, PointerButton, TextInputEvent};

use crate::buffer::Buffer;
#[cfg(test)]
use crate::buffer::Pos;
use crate::highlight::{self, Language};
use crate::layout::{self, Layout};
use crate::paint::{self, Scene, FONT_SIZE};

pub const WIDTH: u32 = 1000;
pub const HEIGHT: u32 = 700;

const WHEEL_LINES: isize = 3;

const KEY_A: u32 = 30;
const KEY_S: u32 = 31;
const KEY_Y: u32 = 21;
const KEY_Z: u32 = 44;

struct EditorApp {
    buffer: Buffer,
    language: Language,
    tokens: Tokens,
    shape: Shape,
    scale: TypeScale,
    font: String,
    size: (u32, u32),
    advance: f32,
    shift: bool,
    ctrl: bool,
    dragging: bool,
    hover_close: bool,
    press_close: bool,
    close: FeedbackSet,
    message: Option<String>,
    /// 输入法正在拼写的串：只画在光标处，还没进正文。
    preedit: String,
    quit: bool,
}

impl EditorApp {
    fn new() -> Self {
        let config = load_config();
        let tokens = Tokens::from_config(&config);
        let shape =
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        let mut app = Self {
            buffer: Buffer::empty(),
            language: Language::Plain,
            tokens,
            shape,
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            size: (WIDTH, HEIGHT),
            advance: 8.4,
            shift: false,
            ctrl: false,
            dragging: false,
            hover_close: false,
            press_close: false,
            close: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            message: None,
            preedit: String::new(),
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
    }

    fn layout(&self) -> Layout {
        layout::compute(
            self.size.0 as f32,
            self.size.1 as f32,
            layout::gutter_digits(&self.buffer),
            FONT_SIZE,
            self.advance,
        )
    }

    fn open(&mut self, path: &Path) {
        match Buffer::load(path) {
            Ok(buffer) => {
                self.buffer = buffer;
                self.language = highlight::language_for(Some(path));
                self.message = Some(format!("已打开 {}", self.buffer.title()));
            }
            Err(error) => {
                self.message = Some(format!("打开失败：{error}"));
            }
        }
    }

    fn save(&mut self) -> bool {
        match self.buffer.save() {
            Ok(()) => {
                self.message = Some(String::from("已保存"));
                true
            }
            Err(error) => {
                self.message = Some(format!("保存失败：{error}"));
                true
            }
        }
    }

    fn scene(&self) -> Scene<'_> {
        Scene {
            tokens: &self.tokens,
            shape: &self.shape,
            scale: self.scale,
            layout: self.layout(),
            buffer: &self.buffer,
            language: self.language,
            status: "编辑中",
            message: self.message.as_deref(),
            preedit: &self.preedit,
            close: self.close.get(0),
        }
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

        if self.ctrl {
            return self.on_ctrl(code);
        }

        if let Some(ch) = keymap::text(code, self.shift) {
            // 直接敲字说明用户在绕过输入法：留着旧预编辑会与正文叠在一起。
            self.preedit.clear();
            self.buffer.insert_char(ch);
            self.message = None;
            self.scroll_to_cursor();
            return true;
        }

        let extend = self.shift;
        // 改正文的按键同样代表绕过输入法，预编辑不能留着。
        if matches!(
            keymap::named(code),
            Some(
                NamedKey::Enter
                    | NamedKey::Backspace
                    | NamedKey::Delete
                    | NamedKey::Tab
            )
        ) {
            self.preedit.clear();
        }
        let changed = match keymap::named(code) {
            Some(NamedKey::Enter) => {
                self.buffer.newline();
                true
            }
            Some(NamedKey::Backspace) => {
                self.buffer.backspace();
                true
            }
            Some(NamedKey::Delete) => {
                self.buffer.delete_forward();
                true
            }
            Some(NamedKey::Tab) => {
                self.buffer.insert_str("    ");
                true
            }
            Some(NamedKey::Left) => {
                self.buffer.move_left(extend);
                true
            }
            Some(NamedKey::Right) => {
                self.buffer.move_right(extend);
                true
            }
            Some(NamedKey::Up) => {
                self.buffer.move_up(extend);
                true
            }
            Some(NamedKey::Down) => {
                self.buffer.move_down(extend);
                true
            }
            Some(NamedKey::Home) => {
                self.buffer.move_home(extend);
                true
            }
            Some(NamedKey::End) => {
                self.buffer.move_end(extend);
                true
            }
            Some(NamedKey::PageUp) => {
                let rows = self.layout().rows.max(1);
                self.buffer.move_page(rows, false, extend);
                true
            }
            Some(NamedKey::PageDown) => {
                let rows = self.layout().rows.max(1);
                self.buffer.move_page(rows, true, extend);
                true
            }
            Some(NamedKey::Escape) => {
                if self.buffer.dirty {
                    self.message =
                        Some(String::from("有未保存修改，Ctrl+S 保存后再关闭"));
                    return true;
                }
                self.quit = true;
                return false;
            }
            _ => false,
        };
        if changed {
            self.message = None;
            self.scroll_to_cursor();
        }
        changed
    }

    fn on_ctrl(&mut self, code: u32) -> bool {
        match code {
            KEY_S => self.save(),
            KEY_Z => {
                self.message = Some(String::from("已撤销"));
                self.buffer.undo()
            }
            KEY_Y => {
                self.message = Some(String::from("已重做"));
                self.buffer.redo()
            }
            KEY_A => {
                self.buffer.select_all();
                true
            }
            _ => false,
        }
    }

    fn scroll_to_cursor(&mut self) {
        let rows = self.layout().rows.max(1);
        self.buffer.scroll_to_cursor(rows);
    }

    /// 输入法候选窗该贴在哪儿：光标左边沿、当前行顶端。
    fn text_cursor(&self) -> CursorRect {
        let layout = self.layout();
        let (x, y) = layout::cursor_pixel(&layout, &self.buffer);
        CursorRect::new(x, y, layout.advance, layout.line_h)
    }

    /// 输入法下发的一批结果：预编辑只画在光标处，上屏才写进正文。
    fn on_text_input(&mut self, event: &TextInputEvent) -> bool {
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
                self.buffer.insert_str(text);
                self.message = None;
                self.scroll_to_cursor();
                true
            }
            // 输入法改写已上屏内容：协议给的是字节数，交给缓冲折算成字符。
            TextInputEvent::Delete { before, after } => {
                let had = !self.preedit.is_empty();
                self.preedit.clear();
                self.buffer.delete_surrounding(*before, *after);
                self.message = None;
                self.scroll_to_cursor();
                had || *before > 0 || *after > 0
            }
        }
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button != PointerButton::Left {
            return false;
        }
        if layout::close_at(&self.layout(), x as f32, y as f32) {
            if self.buffer.dirty {
                self.message =
                    Some(String::from("有未保存修改，Ctrl+S 保存后再关闭"));
                return true;
            }
            self.quit = true;
            return true;
        }
        let pos =
            layout::pos_at(&self.layout(), &self.buffer, x as f32, y as f32);
        self.buffer.set_cursor(pos, self.shift);
        self.dragging = true;
        true
    }

    /// 指针按下：记录落点，供松手清空；反馈进度由 [`Self::sync_feedback`] 驱动。
    fn on_press(&mut self, button: PointerButton, x: f64, y: f64) {
        if button != PointerButton::Left {
            return;
        }
        self.press_close = layout::close_at(&self.layout(), x as f32, y as f32);
    }

    fn on_release(&mut self) -> bool {
        self.dragging = false;
        std::mem::take(&mut self.press_close)
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        let hover = layout::close_at(&self.layout(), x as f32, y as f32);
        let changed = hover != self.hover_close;
        self.hover_close = hover;
        if !self.dragging {
            return changed;
        }
        let pos =
            layout::pos_at(&self.layout(), &self.buffer, x as f32, y as f32);
        self.buffer.set_cursor(pos, true);
        true
    }

    /// 把关闭按钮的悬停 / 按下落点推给进度集，返回是否还有过渡在跑。
    fn sync_feedback(&mut self, now: Instant) -> bool {
        self.close.sync(
            1,
            self.hover_close.then_some(0),
            self.press_close.then_some(0),
            now,
        )
    }

    /// 清空悬停 / 按下状态与进度，用于指针离开。
    fn reset_feedback(&mut self) {
        self.hover_close = false;
        self.press_close = false;
        self.close.clear();
    }

    fn on_scroll(&mut self, value: f64) -> bool {
        if value == 0.0 {
            return false;
        }
        let delta = if value < 0.0 {
            -WHEEL_LINES
        } else {
            WHEEL_LINES
        };
        let rows = self.layout().rows.max(1);
        let before = self.buffer.scroll_line;
        self.buffer.scroll_by(delta, rows);
        self.buffer.scroll_line != before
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

    fn title_hit(&self, x: f32, y: f32) -> bool {
        layout::title_at(&self.layout(), x, y)
    }

    fn sync_feedback(&mut self, now: Instant) -> bool {
        EditorApp::sync_feedback(self, now)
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
        EditorApp {
            buffer: Buffer::from_text(text),
            language: Language::Rust,
            tokens: Tokens::from_palette(&palette),
            shape: Shape::from_bar(20, 14),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            size: (WIDTH, HEIGHT),
            advance: 8.4,
            shift: false,
            ctrl: false,
            dragging: false,
            hover_close: false,
            press_close: false,
            close: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            message: None,
            preedit: String::new(),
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
        app.buffer.set_cursor(Pos::new(0, 2), false);
        assert!(app.on_key(57, true));
        assert_eq!(app.buffer.line(0), "hi ");
        assert!(app.message.is_none());
    }

    #[test]
    fn shift_extends_selection_on_arrow() {
        let mut app = app_with("abcdef");
        app.buffer.set_cursor(Pos::new(0, 5), false);
        assert!(!app.on_key(42, true));
        assert!(app.on_key(105, true));
        assert_eq!(
            app.buffer.selection(),
            Some((Pos::new(0, 4), Pos::new(0, 5)))
        );
        app.on_key(42, false);
    }

    #[test]
    fn ctrl_s_saves_to_disk() {
        let path = temp_file("save.txt");
        let mut app = app_with("hello");
        app.buffer.path = Some(path.clone());
        app.buffer.dirty = true;
        app.ctrl = true;
        assert!(app.on_key(KEY_S, true));
        app.ctrl = false;
        assert!(!app.buffer.dirty);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ctrl_z_and_y_round_trip() {
        let mut app = app_with("abc");
        app.buffer.set_cursor(Pos::new(0, 3), false);
        app.buffer.insert_char('d');
        app.ctrl = true;
        assert!(app.on_key(KEY_Z, true));
        assert_eq!(app.buffer.line(0), "abc");
        assert!(app.on_key(KEY_Y, true));
        assert_eq!(app.buffer.line(0), "abcd");
        app.ctrl = false;
    }

    #[test]
    fn escape_refuses_to_close_with_unsaved_changes() {
        let mut app = app_with("x");
        app.buffer.insert_char('y');
        assert!(app.on_key(1, true));
        assert!(app.message.as_deref().unwrap_or("").contains("未保存"));
        app.buffer.dirty = false;
        assert!(!app.on_key(1, true));
    }

    #[test]
    fn click_sets_cursor_and_drag_extends() {
        let mut app = app_with("abcdef");
        app.size = (WIDTH, HEIGHT);
        let layout = app.layout();
        let x = (layout.text_area.x + layout.advance * 4.0) as f64;
        let y = (layout.text_area.y + layout.line_h * 0.5) as f64;
        assert!(app.on_click(PointerButton::Left, x, y));
        assert_eq!(app.buffer.cursor, Pos::new(0, 4));
        assert!(app.on_motion(x + layout.advance as f64, y));
        assert_eq!(app.buffer.cursor, Pos::new(0, 5));
        assert!(app.buffer.selection().is_some());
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
        assert!(app.buffer.scroll_line > 0);
        for _ in 0..50 {
            app.on_scroll(-1.0);
        }
        assert_eq!(app.buffer.scroll_line, 0);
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
        assert!(app.press_close, "落在关闭按钮上应记录按下");
        assert!(app.on_release(), "松手应清掉按下落点");
        assert!(!app.press_close);
        assert!(!app.on_release(), "重复松手不该重复标脏");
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
        assert!(!app.press_close, "右键不参与按下反馈");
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
        while animating && frames < 120 {
            now += std::time::Duration::from_millis(16);
            animating = app.sync_feedback(now);
            frames += 1;
        }
        assert!(!animating, "{frames} 帧后仍未收敛");
        assert_eq!(app.close.get(0).hover, 1.0);
    }

    #[test]
    fn reset_feedback_clears_close_progress() {
        let mut app = app_with("hello");
        app.size = (WIDTH, HEIGHT);
        let close = app.layout().close;
        app.on_motion(close.center_x() as f64, close.center_y() as f64);
        app.sync_feedback(Instant::now());
        app.reset_feedback();
        assert!(!app.hover_close);
        assert!(app.close.hover().is_empty(), "进度集应被清空");
    }
}
