//! 设置组件：窗口生命周期、事件分发、配置写回。
//!
//! 每次改动都走「读文本 → 改一行 → 写回 → 通知 yld 重载」这一条链路，
//! 因此设置窗口不需要维护自己的配置副本，也不会出现界面与文件不一致。

use std::path::PathBuf;
use std::process::ExitCode;

use yl_core::keymap::{self, NamedKey};
use yl_core::paths;
use yl_ipc::transport::{self, Listener};
use yl_ipc::{Component, ComponentRequest, Request, Response};
use yl_ui::{
    load_config, palette_from, text_engine_for, Frame, Shape, TextEngine, Tokens,
};
use yl_wayland::{App, Event, InputEvent, PointerButton, SurfaceId, WindowOptions};

use crate::layout::{self, Layout};
use crate::model::{self, Kind, Value, PAGES};
use crate::paint::{self, Hit, Scene};

pub const WIDTH: u32 = 940;
pub const HEIGHT: u32 = 660;

const IDLE_WAIT_MS: u32 = 500;
const WHEEL_ROWS: f32 = 2.0;

struct SettingsApp {
    page: usize,
    values: Vec<Value>,
    scroll: f32,
    hover_page: Option<usize>,
    hover_row: Option<usize>,
    focus_row: Option<usize>,
    status: String,
    sidebar_right: bool,
    tokens: Tokens,
    shape: Shape,
    font: String,
    size: (u32, u32),
}

impl SettingsApp {
    fn new() -> Self {
        let config = load_config();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
        let shape = Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        let sidebar_right = matches!(config.settings.sidebar, yl_core::config::SidebarSide::Right);
        let mut app = Self {
            page: 0,
            values: Vec::new(),
            scroll: 0.0,
            hover_page: None,
            hover_row: None,
            focus_row: None,
            status: String::new(),
            sidebar_right,
            tokens,
            shape,
            font: config.bar.font.clone(),
            size: (WIDTH, HEIGHT),
        };
        app.refresh();
        app.status = String::from("就绪，改动会立即写入配置文件");
        app
    }

    fn layout(&self) -> Layout {
        layout::compute(self.size.0 as f32, self.size.1 as f32, self.sidebar_right)
    }

    fn rows(&self) -> usize {
        layout::visible_rows(&self.layout())
    }

    /// 从配置文件重新读取当前页的所有值。
    fn refresh(&mut self) {
        let text = read_config();
        let page = &PAGES[self.page];
        self.values = page.rows.iter().map(|row| model::read(&text, row)).collect();
    }

    fn reload(&mut self) {
        let config = load_config();
        let palette = palette_from(&config);
        self.tokens = Tokens::from_palette(&palette);
        self.shape = Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        self.font = config.bar.font.clone();
        self.sidebar_right = matches!(config.settings.sidebar, yl_core::config::SidebarSide::Right);
        self.refresh();
        self.status = String::from("配置已重载");
    }

    fn select_page(&mut self, index: usize) {
        if index >= PAGES.len() || index == self.page {
            return;
        }
        self.page = index;
        self.scroll = 0.0;
        self.focus_row = None;
        self.hover_row = None;
        self.refresh();
        self.status = format!("已切换到「{}」", PAGES[index].title);
    }

    /// 写回一行。成功返回 true。
    fn commit(&mut self, row: usize, value: Value) -> bool {
        let Some(def) = PAGES[self.page].rows.get(row) else {
            return false;
        };
        let text = read_config();
        let updated = model::apply(&text, def, &value);
        if updated == text {
            return false;
        }
        if let Err(error) = write_config(&updated) {
            self.status = format!("写入失败：{error}");
            return false;
        }
        self.values[row] = value;
        self.status = format!("已保存 {}", def.label);
        notify_daemon();
        true
    }

    fn scene(&self) -> Scene<'_> {
        Scene {
            tokens: &self.tokens,
            shape: &self.shape,
            layout: self.layout(),
            page_index: self.page,
            values: &self.values,
            hover_page: self.hover_page,
            hover_row: self.hover_row,
            focus_row: self.focus_row,
            scroll: self.scroll,
            status: &self.status,
        }
    }

    fn hit(&self, x: f64, y: f64) -> Hit {
        paint::hit(
            &self.layout(),
            PAGES.len(),
            self.scroll,
            x as f32,
            y as f32,
        )
    }

    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        if !pressed {
            return false;
        }
        if keymap::is_ctrl(code) {
            return false;
        }
        match keymap::named(code) {
            Some(NamedKey::Tab) => {
                let next = (self.page + 1) % PAGES.len();
                self.select_page(next);
                true
            }
            Some(NamedKey::Escape) => {
                self.focus_row = None;
                self.status = String::from("就绪，改动会立即写入配置文件");
                true
            }
            Some(NamedKey::Up) => self.move_focus(-1),
            Some(NamedKey::Down) => self.move_focus(1),
            Some(NamedKey::PageUp) => {
                let step = self.rows().max(1) as isize;
                self.move_focus(-step)
            }
            Some(NamedKey::PageDown) => {
                let step = self.rows().max(1) as isize;
                self.move_focus(step)
            }
            Some(NamedKey::Home) => {
                self.focus_row = Some(0);
                self.scroll = 0.0;
                true
            }
            Some(NamedKey::End) => {
                let last = PAGES[self.page].rows.len().saturating_sub(1);
                self.focus_row = Some(last);
                self.ensure_visible(last);
                true
            }
            Some(NamedKey::Left) => self.adjust_focus(-1),
            Some(NamedKey::Right) => self.adjust_focus(1),
            Some(NamedKey::Enter) | Some(NamedKey::Space) => self.activate_focus(),
            _ => false,
        }
    }

    fn move_focus(&mut self, delta: isize) -> bool {
        let count = PAGES[self.page].rows.len();
        if count == 0 {
            return false;
        }
        let current = self.focus_row.unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, count as isize - 1) as usize;
        self.focus_row = Some(next);
        self.ensure_visible(next);
        true
    }

    fn ensure_visible(&mut self, row: usize) {
        let rows = self.rows().max(1);
        let first = self.scroll.floor().max(0.0) as usize;
        if row < first {
            self.scroll = row as f32;
        } else if row >= first + rows {
            self.scroll = (row + 1 - rows) as f32;
        }
        let max_scroll = PAGES[self.page]
            .rows
            .len()
            .saturating_sub(rows) as f32;
        self.scroll = self.scroll.clamp(0.0, max_scroll);
    }

    /// 键盘微调当前行：滑块按步长、多选循环、开关翻转。
    fn adjust_focus(&mut self, direction: i64) -> bool {
        let Some(row) = self.focus_row else {
            return false;
        };
        let Some(def) = PAGES[self.page].rows.get(row) else {
            return false;
        };
        let value = self.values[row].clone();
        let next = match def.kind {
            Kind::Toggle => model::toggle(&value),
            Kind::Choice { .. } => model::cycle(&value, def.kind),
            _ => model::nudge(def.kind, &value, direction),
        };
        self.commit(row, next)
    }

    fn activate_focus(&mut self) -> bool {
        let Some(row) = self.focus_row else {
            return false;
        };
        let Some(def) = PAGES[self.page].rows.get(row) else {
            return false;
        };
        let value = self.values[row].clone();
        let next = match def.kind {
            Kind::Toggle => model::toggle(&value),
            Kind::Choice { .. } => model::cycle(&value, def.kind),
            _ => value,
        };
        self.commit(row, next)
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        let hit = self.hit(x, y);
        let changed = hit.page != self.hover_page || hit.row != self.hover_row;
        self.hover_page = hit.page;
        self.hover_row = hit.row;
        changed
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button != PointerButton::Left {
            return false;
        }
        let hit = self.hit(x, y);
        if let Some(page) = hit.page {
            self.select_page(page);
            return true;
        }
        let Some(row) = hit.row else {
            return false;
        };
        let Some(def) = PAGES[self.page].rows.get(row) else {
            return false;
        };
        self.focus_row = Some(row);
        if !hit.control {
            return true;
        }
        let value = self.values[row].clone();
        let next = match def.kind {
            Kind::Toggle => model::toggle(&value),
            Kind::Choice { .. } => model::cycle(&value, def.kind),
            _ => {
                let ratio = paint::ratio_at(&self.layout(), row, self.scroll, x as f32);
                model::from_ratio(def.kind, ratio)
            }
        };
        if !self.commit(row, next) {
            // 值没变化也要重绘一次，让聚焦态立刻显示出来。
            return true;
        }
        true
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
        let rows = self.rows().max(1);
        let max_scroll = PAGES[self.page].rows.len().saturating_sub(rows) as f32;
        let next = (self.scroll + step).clamp(0.0, max_scroll);
        if next == self.scroll {
            return false;
        }
        self.scroll = next;
        true
    }
}

pub fn run() -> ExitCode {
    match main_loop() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-settings: {message}");
            ExitCode::FAILURE
        }
    }
}

fn main_loop() -> Result<(), String> {
    let mut state = SettingsApp::new();
    if let Some(page) = std::env::args().nth(1) {
        if let Some(index) = model::page_index(&page) {
            state.select_page(index);
        }
    }
    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Settings);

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
                }
                ComponentRequest::Show { view } => {
                    if let Some(index) = model::page_index(&view) {
                        state.select_page(index);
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
                    dirty = true;
                }
                Event::Closed { id } if Some(*id) == surface => return Ok(()),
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
                    state.hover_page = None;
                    state.hover_row = None;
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
        let scene = state.scene();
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
    let options = WindowOptions::app("yl-settings", "系统设置", WIDTH, HEIGHT);
    app.create_window(&options)
        .map_err(|error| error.to_string())
}

fn config_path() -> PathBuf {
    paths::config_file()
}

fn read_config() -> String {
    std::fs::read_to_string(config_path()).unwrap_or_default()
}

fn write_config(text: &str) -> std::io::Result<()> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)
}

/// 让 `yld` 重新渲染派生配置并广播给所有组件。
fn notify_daemon() {
    match transport::send_request(&Request::Reload) {
        Ok(Response::Ok { .. }) => {}
        Ok(Response::Error { message }) => {
            eprintln!("[yl-settings] yld 拒绝重载：{message}")
        }
        Ok(_) => {}
        Err(error) => eprintln!("[yl-settings] 无法连接 yld：{error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> SettingsApp {
        SettingsApp::new()
    }

    #[test]
    fn tab_switches_pages_and_refreshes_values() {
        let mut app = app();
        let before = app.page;
        assert!(app.on_key(15, true));
        assert_eq!(app.page, (before + 1) % PAGES.len());
        assert_eq!(app.values.len(), PAGES[app.page].rows.len());
        assert_eq!(app.scroll, 0.0);
    }

    #[test]
    fn arrow_keys_walk_rows_within_bounds() {
        let mut app = app();
        assert!(app.on_key(108, true));
        assert_eq!(app.focus_row, Some(1));
        let last = PAGES[app.page].rows.len() - 1;
        for _ in 0..last + 5 {
            app.on_key(108, true);
        }
        assert_eq!(app.focus_row, Some(last));
        for _ in 0..last + 5 {
            app.on_key(103, true);
        }
        assert_eq!(app.focus_row, Some(0));
    }

    #[test]
    fn end_scrolls_to_last_row() {
        let mut app = app();
        app.size = (WIDTH, 240);
        assert!(app.on_key(107, true));
        let last = PAGES[app.page].rows.len() - 1;
        assert_eq!(app.focus_row, Some(last));
        assert!(app.scroll >= 1.0);
    }

    #[test]
    fn hit_test_maps_sidebar_and_rows() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let layout = app.layout();
        let nav = layout::nav_rects(&layout, PAGES.len())[2];
        let hit = app.hit(nav.center_x() as f64, nav.center_y() as f64);
        assert_eq!(hit.page, Some(2));
        let row = layout::row_rect(&layout, 0, 0.0);
        let hit = app.hit(row.x + 20.0, row.center_y());
        assert_eq!(hit.row, Some(0));
        assert!(!hit.control);
        let control = layout::control_rect(row);
        let hit = app.hit(control.center_x(), control.center_y());
        assert!(hit.control);
    }

    #[test]
    fn scroll_stays_inside_page() {
        let mut app = app();
        app.size = (WIDTH, 300);
        for _ in 0..20 {
            app.on_scroll(-1.0);
        }
        let rows = app.rows().max(1);
        let max = PAGES[app.page].rows.len().saturating_sub(rows) as f32;
        assert_eq!(app.scroll, max);
    }
}