//! 文件管理器组件：窗口生命周期、事件分发与帧提交。
//!
//! 结构与 `yl-term` / `yl-panel` 一致：阻塞等事件、按需重绘、尺寸变化才重建
//! 表面。窗口用普通 `xdg_toplevel`，因此会被 niri 平铺、能进任务列表、也能被
//! 用户直接关掉。

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use yl_core::config::FilesView;
use yl_core::keymap::{self, NamedKey};
use yl_core::paths;
use yl_ipc::transport::Listener;
use yl_ipc::{Component, ComponentRequest};
use yl_ui::{
    load_config, palette_from, text_engine_for, Frame, Shape, TextEngine, Tokens,
};
use yl_wayland::{App, Event, InputEvent, PointerButton, SurfaceId, WindowOptions};

use crate::entry::EntryKind;
use crate::layout::{self, Place};
use crate::nav::{Action, Nav};
use crate::paint::{self, Button, Hit, Scene};

/// 默认窗口尺寸：比终端宽一些，侧栏 + 列表两栏才排得开。
pub const WIDTH: u32 = 1000;
pub const HEIGHT: u32 = 640;

/// 无事件时的等待上限，只是兜底；正常唤醒靠 Wayland fd 与 IPC 监听。
const IDLE_WAIT_MS: u32 = 500;
/// 滚轮一格滚几行。
const WHEEL_ROWS: f32 = 3.0;

struct FilesApp {
    nav: Nav,
    view: FilesView,
    tokens: Tokens,
    shape: Shape,
    font: String,
    places: Vec<Place>,
    hover_row: Option<usize>,
    hover_place: Option<usize>,
    focus_search: bool,
    shift: bool,
    size: (u32, u32),
}

impl FilesApp {
    fn new() -> Self {
        let config = load_config();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
        let shape = Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        let home = paths::expand_tilde(&config.files.home);
        let start = initial_dir(&home);
        let nav = Nav::new(
            start,
            config.files.show_hidden,
            config.files.sort,
            config.files.dirs_first,
        );
        let places = layout::places(&home);
        Self {
            nav,
            view: config.files.view,
            tokens,
            shape,
            font: config.bar.font.clone(),
            places,
            hover_row: None,
            hover_place: None,
            focus_search: false,
            shift: false,
            size: (WIDTH, HEIGHT),
        }
    }

    fn reload(&mut self) {
        let config = load_config();
        let palette = palette_from(&config);
        self.tokens = Tokens::from_palette(&palette);
        self.shape = Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        self.font = config.bar.font.clone();
        self.view = config.files.view;
        self.nav.show_hidden = config.files.show_hidden;
        self.nav.sort = config.files.sort;
        self.nav.dirs_first = config.files.dirs_first;
        self.places = layout::places(&paths::expand_tilde(&config.files.home));
        self.nav.reload();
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
            nav: &self.nav,
            layout: self.layout(),
            view: self.view,
            places: &self.places,
            active_place: self.active_place(),
            hover_row: self.hover_row,
            hover_place: self.hover_place,
            focus_search: self.focus_search,
            now,
        }
    }

    /// 处理一次按键，返回是否需要重绘。
    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        if keymap::is_shift(code) {
            self.shift = pressed;
            return false;
        }
        if !pressed {
            return false;
        }
        if keymap::is_ctrl(code) {
            return false;
        }

        // 搜索框聚焦时，可打印字符优先进入过滤词。
        if self.focus_search {
            if let Some(ch) = keymap::text(code, self.shift) {
                let mut filter = self.nav.filter.clone();
                filter.push(ch);
                self.nav.set_filter(filter);
                return true;
            }
            match keymap::named(code) {
                Some(NamedKey::Escape) => {
                    if self.nav.filter.is_empty() {
                        self.focus_search = false;
                    } else {
                        self.nav.set_filter(String::new());
                    }
                    return true;
                }
                Some(NamedKey::Backspace) => {
                    let mut filter = self.nav.filter.clone();
                    filter.pop();
                    self.nav.set_filter(filter);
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
                true
            }
            _ => {
                if let Some(ch) = keymap::text(code, self.shift) {
                    if ch == '/' {
                        self.focus_search = true;
                        return true;
                    }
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
                self.nav.message = Some(format!("正在打开 {}", file_label(&path)));
                spawn_app(&path);
                true
            }
            Some(Action::Navigate(_)) => true,
        }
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
        let hit = self.hit(x, y);
        let changed = hit.row != self.hover_row || hit.place != self.hover_place;
        self.hover_row = hit.row;
        self.hover_place = hit.place;
        changed
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button != PointerButton::Left {
            return false;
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
                }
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
            return self.activate();
        }
        false
    }

    fn on_scroll(&mut self, value: f64) -> bool {
        if value == 0.0 {
            return false;
        }
        let step = if value < 0.0 {
            WHEEL_ROWS
        } else {
            -WHEEL_ROWS
        };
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

    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    let mut engine: Option<TextEngine> = Some(text_engine_for(&state.font));
    let mut dirty = true;

    loop {
        if surface.is_none() {
            surface = Some(open_surface(&mut app)?);
        }

        let wait = if dirty && frame.is_some() { 0 } else { IDLE_WAIT_MS };
        let events = app.pump(wait).map_err(|error| error.to_string())?;

        for request in listener.poll() {
            match request {
                ComponentRequest::Reload => {
                    state.reload();
                    engine = Some(text_engine_for(&state.font));
                    if let Some(frame) = frame.as_mut() {
                        frame.tokens = state.tokens;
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
                ComponentRequest::Quit | ComponentRequest::Hide => return Ok(()),
                ComponentRequest::Ping => {}
            }
        }

        for event in &events {
            match event {
                Event::Configured { id, width, height } if Some(*id) == surface => {
                    state.size = (*width, *height);
                    let text = engine
                        .take()
                        .unwrap_or_else(|| text_engine_for(&state.font));
                    frame = Some(Frame::new(*width, *height, state.tokens, text));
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
                    state.hover_row = None;
                    state.hover_place = None;
                    dirty = true;
                }
                Event::Input {
                    id,
                    event:
                        InputEvent::PointerButton {
                            button,
                            pressed: true,
                            x,
                            y,
                        },
                } if Some(*id) == surface => {
                    dirty |= state.on_click(*button, *x, *y);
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

        if !dirty {
            continue;
        }
        let Some(frame) = frame.as_mut() else {
            continue;
        };
        let now = std::time::SystemTime::now();
        let scene = state.scene(now);
        paint::draw(&mut frame.canvas, &mut frame.text, &scene);
        let pixels = frame.to_argb8888();
        let width = frame.canvas.width();
        let height = frame.canvas.height();
        let Some(id) = surface else {
            continue;
        };
        app.commit_frame(id, &pixels, width, height)
            .map_err(|error| error.to_string())?;
        dirty = false;
    }
}

fn open_surface(app: &mut App) -> Result<SurfaceId, String> {
    let options = WindowOptions::app("yl-files", "文件管理器", WIDTH, HEIGHT);
    app.create_window(&options)
        .map_err(|error| error.to_string())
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
        .spawn();
}

fn sibling(name: &str) -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    which(name)
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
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
        FilesApp {
            nav: Nav::new(dir, false, yl_core::config::FileSort::Name, true),
            view: FilesView::List,
            tokens: Tokens::from_palette(&palette),
            shape: Shape::from_bar(20, 14),
            font: config.bar.font.clone(),
            places: Vec::new(),
            hover_row: None,
            hover_place: None,
            focus_search: false,
            shift: false,
            size: (WIDTH, HEIGHT),
        }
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
    fn click_on_row_selects_and_opens_directory() {
        let dir = temp_dir();
        let mut app = app_in(dir.clone());
        let layout = app.layout();
        let rect = layout::row_rect(&layout, 0, 0.0);
        let x = rect.center_x() as f64;
        let y = rect.center_y() as f64;
        assert!(app.on_click(PointerButton::Left, x, y));
        assert_eq!(app.nav.dir, dir.join("sub"));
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
}