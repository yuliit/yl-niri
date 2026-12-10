//! yl-panel：启动器 / 日历 / 快捷设置 / 剪贴板。
//!
//! 同一个二进制提供四个视图，用 `yl panel <view>` 或快捷键通过
//! [`ComponentRequest::Show`] 切换。四个视图共享同一套浮层行为：居中浮出、
//! 独占键盘、关闭时销毁表面，因此常驻内存只有一份应用索引与一份字体。
//!
//! 样式读 `generated/yl-bar.toml`（面板与状态栏共用同一套 Material 3 令牌），
//! 重载走 `yl-ipc` 的 [`ComponentRequest::Reload`]；剪贴板历史由 `yld` 采集，
//! 面板只通过 IPC 取一份快照。

mod desktop;
mod fuzzy;
mod layout;
mod paint;
mod quick;
mod view;

use std::process::{Command, ExitCode};

use yl_core::generated::BarFile;
use yl_core::keymap::{self, NamedKey};
use yl_ipc::transport::Listener;
use yl_ipc::{Component, ComponentRequest, Request, Response};
use yl_ui::{load_bar, text_engine_for, Frame, Shape, TextEngine, Tokens};
use yl_wayland::{App, Event, InputEvent, LayerOptions, PointerButton, SurfaceId};

use crate::desktop::AppEntry;
use crate::paint::Click;
use crate::quick::{Action, Quick};
use crate::view::{Panel, View};

/// 可见时的唤醒间隔：键盘事件会主动唤醒，这个值只用来兜底。
const TICK_VISIBLE_MS: u32 = 200;
/// 隐藏时的唤醒间隔：只需要及时收到 IPC 指令。
const TICK_HIDDEN_MS: u32 = 500;
/// 一次最多向 `yld` 取多少条剪贴板历史。
const CLIPBOARD_LIMIT: usize = 200;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-panel: {message}");
            ExitCode::FAILURE
        }
    }
}

/// 面板的运行状态。
struct PanelApp {
    bar: BarFile,
    tokens: Tokens,
    entries: Vec<AppEntry>,
    panel: Panel,
    quick: Quick,
    visible: bool,
    /// Shift 是否按下，用来决定字母大小写。
    shift: bool,
}

impl PanelApp {
    fn new(bar: BarFile) -> Self {
        let tokens = Tokens::from_bar(&bar.colors, paint::PANEL_ALPHA, 1.0);
        let today = local_today();
        let entries = load_entries();
        let mut panel = Panel::new(today);
        panel.refilter(&entries);
        Self {
            bar,
            tokens,
            entries,
            panel,
            quick: Quick::default(),
            visible: false,
            shift: false,
        }
    }

    /// 重新读取派生配置与应用索引。
    fn reload(&mut self) {
        self.bar = load_bar();
        self.tokens = Tokens::from_bar(&self.bar.colors, paint::PANEL_ALPHA, 1.0);
        self.entries = load_entries();
        self.panel.refilter(&self.entries);
    }

    /// 打开某个视图。
    fn show(&mut self, view: View) {
        self.panel.show(view);
        match view {
            View::Launcher => {
                // 每次呼出都从空查询开始，避免上次的输入残留
                self.panel.launcher.clear();
                self.panel.refilter(&self.entries);
            }
            View::Clipboard => {
                self.panel.clipboard.clear();
                self.refresh_clipboard();
            }
            _ => {}
        }
        if view == View::Quick {
            self.refresh_status();
        }
        self.visible = true;
    }

    /// 从 `yld` 拉一次状态快照。
    fn refresh_status(&mut self) {
        match yl_ipc::transport::send_request(&Request::Status) {
            Ok(Response::Status(status)) => self.quick = Quick::from_status(&status),
            Ok(_) => {}
            Err(error) => eprintln!("[yl-panel] 读取守护状态失败：{error}"),
        }
    }

    /// 从 `yld` 拉一次剪贴板历史快照。
    fn refresh_clipboard(&mut self) {
        let request = Request::ClipboardHistory {
            limit: CLIPBOARD_LIMIT,
        };
        match yl_ipc::transport::send_request(&request) {
            Ok(Response::Clipboard { entries }) => self.panel.clipboard.set_entries(entries),
            Ok(Response::Error { message }) => self.panel.clipboard.fail(message),
            Ok(_) => {}
            Err(error) => {
                self.panel.clipboard.fail(error.to_string());
                eprintln!("[yl-panel] 读取剪贴板历史失败：{error}");
            }
        }
    }

    /// 把选中的剪贴板条目重新放回系统剪贴板。
    fn paste_clipboard(&mut self) {
        let Some(index) = self.panel.clipboard.selected_entry() else {
            return;
        };
        match yl_ipc::transport::send_request(&Request::PasteClipboard { index }) {
            Ok(Response::Ok { .. }) => {}
            Ok(Response::Error { message }) => {
                eprintln!("[yl-panel] 粘贴失败：{message}");
                self.panel.clipboard.fail(message);
            }
            Ok(_) => {}
            Err(error) => {
                eprintln!("[yl-panel] 粘贴失败：{error}");
                self.panel.clipboard.fail(error.to_string());
            }
        }
        self.visible = false;
    }

    /// 处理一次按键，返回 `true` 表示需要重绘。
    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        if keymap::is_shift(code) {
            self.shift = pressed;
            return false;
        }
        if !pressed {
            return false;
        }
        if let Some(ch) = keymap::text(code, self.shift) {
            // 启动器与剪贴板接受文本输入，日历与快捷设置不吃按键
            if keymap::is_ctrl(code) {
                return false;
            }
            match self.panel.view {
                View::Launcher => {
                    self.panel.launcher.push_char(ch);
                    self.panel.refilter(&self.entries);
                    true
                }
                View::Clipboard => {
                    self.panel.clipboard.push_char(ch);
                    true
                }
                _ => false,
            }
        } else {
            match keymap::named(code) {
                Some(NamedKey::Escape) => {
                    self.visible = false;
                    true
                }
                Some(NamedKey::Enter) => {
                    self.activate();
                    true
                }
                Some(NamedKey::Backspace) if self.panel.view == View::Launcher => {
                    self.panel.launcher.backspace();
                    self.panel.refilter(&self.entries);
                    true
                }
                Some(NamedKey::Backspace) if self.panel.view == View::Clipboard => {
                    self.panel.clipboard.backspace();
                    true
                }
                Some(NamedKey::Down) if self.panel.view == View::Launcher => {
                    let total = self.panel.hits.len();
                    self.panel.launcher.move_down(total);
                    true
                }
                Some(NamedKey::Down) if self.panel.view == View::Clipboard => {
                    self.panel.clipboard.move_down();
                    true
                }
                Some(NamedKey::Up) if self.panel.view == View::Launcher => {
                    self.panel.launcher.move_up();
                    true
                }
                Some(NamedKey::Up) if self.panel.view == View::Clipboard => {
                    self.panel.clipboard.move_up();
                    true
                }
                Some(NamedKey::Left) if self.panel.view == View::Calendar => {
                    self.panel.shift_month(false);
                    true
                }
                Some(NamedKey::Right) if self.panel.view == View::Calendar => {
                    self.panel.shift_month(true);
                    true
                }
                Some(NamedKey::Tab) => {
                    self.panel.cycle();
                    if self.panel.view == View::Clipboard {
                        self.panel.clipboard.clear();
                        self.refresh_clipboard();
                    }
                    true
                }
                _ => false,
            }
        }
    }

    /// 执行当前视图的确认动作并关闭面板。
    fn activate(&mut self) {
        match self.panel.view {
            View::Launcher => {
                let Some(index) = self.panel.selected_entry() else {
                    return;
                };
                let entry = &self.entries[index];
                launch(entry);
                self.visible = false;
            }
            View::Clipboard => self.paste_clipboard(),
            _ => {}
        }
    }

    /// 处理一次指针点击。
    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button != PointerButton::Left {
            return false;
        }
        match paint::hit_test(
            &self.panel,
            Shape::from_bar(self.bar.island_radius, self.bar.chip_radius),
            x as f32,
            y as f32,
        ) {
            Click::Row(index) => {
                match self.panel.view {
                    View::Launcher => {
                        self.panel.launcher.selected = index;
                        self.activate();
                    }
                    View::Clipboard => {
                        self.panel.clipboard.selected = index;
                        self.activate();
                    }
                    _ => {}
                }
                true
            }
            Click::PrevMonth => {
                self.panel.shift_month(false);
                true
            }
            Click::NextMonth => {
                self.panel.shift_month(true);
                true
            }
            Click::Tile(index) => {
                if let Some(tile) = self.quick.tiles().get(index) {
                    let action = tile.action;
                    self.perform(action);
                }
                true
            }
            Click::Blank => false,
        }
    }

    /// 把磁贴动作翻译成发给 `yld` 的请求。
    fn perform(&mut self, action: Action) {
        let request = match action {
            Action::ToggleNight => Request::SetNight {
                enabled: !self.quick.night,
            },
            Action::NextWallpaper => Request::NextWallpaper,
            Action::ReapplyWallpaper => Request::ReapplyWallpaper,
            Action::ReloadConfig => Request::Reload,
            Action::RefreshClipboard => Request::RefreshClipboard,
            Action::RefreshStatus => {
                self.refresh_status();
                return;
            }
        };
        match yl_ipc::transport::send_request(&request) {
            Ok(Response::Ok { message }) => eprintln!("[yl-panel] {message}"),
            Ok(Response::Error { message }) => {
                eprintln!("[yl-panel] 请求失败：{message}")
            }
            Ok(_) => {}
            Err(error) => eprintln!("[yl-panel] 守护进程不可达：{error}"),
        }
        // 状态类请求回读一次，避免磁贴显示与守护实际状态脱节
        if matches!(action, Action::ToggleNight | Action::NextWallpaper) {
            self.refresh_status();
        }
    }
}

fn run() -> Result<(), String> {
    let mut state = PanelApp::new(load_bar());
    // `yl panel <view>` 在组件未常驻时直接拉起本进程并透传视图名，
    // 因此首个命令行参数就是初始视图。
    if let Some(name) = std::env::args().nth(1) {
        state.show(View::from_name(&name));
    }
    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Panel);

    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    let mut engine: Option<TextEngine> = Some(text_engine_for(&state.bar.font));
    let mut dirty = true;

    loop {
        let timeout = match state.visible {
            true => TICK_VISIBLE_MS,
            false => TICK_HIDDEN_MS,
        };
        let events = app.pump(timeout).map_err(|error| error.to_string())?;

        for request in listener.poll() {
            match request {
                ComponentRequest::Reload => {
                    state.reload();
                    dirty = true;
                    eprintln!("[yl-panel] 配置已重载");
                }
                ComponentRequest::Show { view } => {
                    let target = View::from_name(&view);
                    eprintln!("[yl-panel] 显示 {} 视图", target.name());
                    state.show(target);
                    dirty = true;
                }
                ComponentRequest::Hide => {
                    state.visible = false;
                    dirty = true;
                }
                ComponentRequest::Quit => return Ok(()),
                ComponentRequest::Ping => {}
            }
        }

        for event in &events {
            match event {
                Event::Configured { id, width, height } if Some(*id) == surface => {
                    let text = engine
                        .take()
                        .unwrap_or_else(|| text_engine_for(&state.bar.font));
                    frame = Some(Frame::new(*width, *height, state.tokens, text));
                    dirty = true;
                }
                Event::Closed { id } if Some(*id) == surface => {
                    surface = None;
                    park_engine(&mut engine, &mut frame);
                }
                Event::Input {
                    id,
                    event: InputEvent::Key { code, pressed },
                } if Some(*id) == surface => {
                    dirty |= state.on_key(*code, *pressed);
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
                _ => {}
            }
        }

        if !state.visible {
            if let Some(id) = surface.take() {
                app.destroy_surface(id);
                park_engine(&mut engine, &mut frame);
            }
            dirty = true;
            continue;
        }

        let wanted = layout::height(&state.panel);
        if needs_layer(&app, surface, wanted) {
            if let Some(id) = surface.take() {
                app.destroy_surface(id);
                park_engine(&mut engine, &mut frame);
            }
            surface = Some(create_layer(&mut app, wanted)?);
            dirty = true;
            continue;
        }

        let Some(frame) = frame.as_mut() else {
            continue;
        };
        if !dirty {
            continue;
        }
        paint::draw(
            frame,
            &state.bar,
            &state.panel,
            &state.entries,
            &state.quick,
        );
        let pixels = frame.to_argb8888();
        let Some(id) = surface else {
            continue;
        };
        let width = frame.canvas.width();
        let height = frame.canvas.height();
        app.commit_frame(id, &pixels, width, height)
            .map_err(|error| error.to_string())?;
        dirty = false;
    }
}

/// 建一个居中浮层。
fn create_layer(app: &mut App, height: u32) -> Result<SurfaceId, String> {
    let options = LayerOptions::panel(layout::WIDTH, height);
    app.create_layer(&options).map_err(|error| error.to_string())
}

/// 现有表面尺寸与目标高度是否不符。
fn needs_layer(app: &App, surface: Option<SurfaceId>, height: u32) -> bool {
    match surface {
        None => true,
        Some(id) => needs_layer_for_size(app.surface_size(id), height),
    }
}

/// 纯尺寸判定：抽出来是为了不连合成器也能单测。
fn needs_layer_for_size(size: Option<(u32, u32)>, height: u32) -> bool {
    match size {
        Some((width, current)) => width != layout::WIDTH || current != height,
        None => false,
    }
}

/// 把文本引擎收回闲置槽，画布随之释放。
fn park_engine(engine: &mut Option<TextEngine>, frame: &mut Option<Frame>) {
    if engine.is_none() {
        if let Some(old) = frame.take() {
            *engine = Some(old.text);
        }
    }
    *frame = None;
}

/// 扫描 XDG 数据目录里的 `.desktop`。
fn load_entries() -> Vec<AppEntry> {
    let mut dirs = vec![yl_core::paths::data_home()];
    dirs.extend(yl_core::paths::data_dirs());
    desktop::scan(&dirs)
}

/// 今天的日期，以「距 1970-01-01 的天数」表示。
fn local_today() -> i64 {
    let seconds = match local_epoch_seconds() {
        Some(value) => value,
        None => return 0,
    };
    seconds.div_euclid(yl_core::civil::SECS_PER_DAY)
}

/// 本地时区下的 Unix 时间戳。
fn local_epoch_seconds() -> Option<i64> {
    use std::os::raw::c_long;

    #[repr(C)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: c_long,
        tm_zone: *const std::os::raw::c_char,
    }

    extern "C" {
        fn time(timer: *mut i64) -> i64;
        fn localtime_r(clock: *const i64, result: *mut Tm) -> *mut Tm;
    }

    // SAFETY: `time` 传空指针表示取当前时间；`localtime_r` 只写我们提供的栈变量。
    unsafe {
        let now = time(std::ptr::null_mut());
        let mut tm = std::mem::zeroed::<Tm>();
        if localtime_r(&now, &mut tm).is_null() {
            return None;
        }
        let days = yl_core::civil::days_from_civil(
            tm.tm_year + 1900,
            (tm.tm_mon + 1) as u32,
            tm.tm_mday as u32,
        );
        Some(days * yl_core::civil::SECS_PER_DAY + i64::from(tm.tm_hour) * 3_600
            + i64::from(tm.tm_min) * 60
            + i64::from(tm.tm_sec))
    }
}

/// 启动一个应用；`Terminal=true` 的条目交给 `yl-term`，失败则直接启动。
fn launch(entry: &AppEntry) {
    let mut fields = entry.command().into_iter();
    let Some(program) = fields.next() else {
        eprintln!("[yl-panel] {} 没有可执行的命令", entry.name);
        return;
    };
    let args: Vec<String> = fields.collect();

    if entry.terminal {
        let mut term = Command::new("yl-term");
        term.arg("-e").arg(&program).args(&args);
        if term.spawn().is_ok() {
            return;
        }
        eprintln!("[yl-panel] yl-term 不可用，改为直接启动 {}", entry.name);
    }

    match Command::new(&program).args(&args).spawn() {
        Ok(_) => {}
        Err(error) => eprintln!("[yl-panel] 启动 {} 失败：{error}", entry.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> PanelApp {
        PanelApp::new(load_bar())
    }

    #[test]
    fn typing_filters_results() {
        let mut state = state();
        assert!(state.on_key(30, true));
        // 单个字母通常仍有结果，但查询串一定变了
        assert_eq!(state.panel.launcher.query, "a");
    }

    #[test]
    fn shift_produces_uppercase() {
        let mut state = state();
        state.on_key(42, true);
        state.on_key(30, true);
        assert_eq!(state.panel.launcher.query, "A");
        state.on_key(42, false);
        state.on_key(30, true);
        assert_eq!(state.panel.launcher.query, "Aa");
    }

    #[test]
    fn escape_hides_panel() {
        let mut state = state();
        state.visible = true;
        assert!(state.on_key(1, true));
        assert!(!state.visible);
    }

    #[test]
    fn backspace_removes_character() {
        let mut state = state();
        state.on_key(30, true);
        state.on_key(32, true);
        assert_eq!(state.panel.launcher.query, "ad");
        state.on_key(14, true);
        assert_eq!(state.panel.launcher.query, "a");
    }

    #[test]
    fn arrows_move_selection() {
        let mut state = state();
        let total = state.panel.hits.len();
        if total < 2 {
            return;
        }
        state.on_key(108, true);
        assert_eq!(state.panel.launcher.selected, 1);
        state.on_key(103, true);
        assert_eq!(state.panel.launcher.selected, 0);
    }

    #[test]
    fn tab_cycles_views() {
        let mut state = state();
        assert_eq!(state.panel.view, View::Launcher);
        for expected in [View::Calendar, View::Quick, View::Clipboard, View::Launcher] {
            state.on_key(15, true);
            assert_eq!(state.panel.view, expected);
        }
    }

    #[test]
    fn clipboard_view_filters_entries() {
        let mut state = state();
        // 直接切视图，绕开 show() 里的 IPC 取快照
        state.panel.show(View::Clipboard);
        state.panel.clipboard.set_entries(vec!["alpha".into(), "beta".into()]);
        state.panel.clipboard.push_char('b');
        assert_eq!(state.panel.clipboard.hits.len(), 1);
        assert_eq!(state.panel.clipboard.selected_text(), Some("beta"));
    }

    #[test]
    fn calendar_arrows_shift_month() {
        let mut state = state();
        state.panel.show(View::Calendar);
        let before = state.panel.month;
        assert!(state.on_key(106, true));
        assert_eq!(state.panel.month, before.next());
        assert!(state.on_key(105, true));
        assert_eq!(state.panel.month, before);
    }

    #[test]
    fn clicking_a_row_selects_and_activates() {
        let mut state = state();
        state.visible = true;
        let rows = layout::result_rows(state.panel.hits.len());
        if rows.is_empty() {
            return;
        }
        let row = rows[0];
        let changed = state.on_click(PointerButton::Left, row.center_x().into(), row.center_y().into());
        assert!(changed);
        // 激活后应关闭面板
        assert!(!state.visible);
    }

    #[test]
    fn right_click_is_ignored() {
        let mut state = state();
        assert!(!state.on_click(PointerButton::Right, 10.0, 10.0));
    }

    #[test]
    fn reload_keeps_state_consistent() {
        let mut state = state();
        state.panel.launcher.push_char('终');
        state.reload();
        // 重载后结果集被重新过滤，选中项仍在合法范围内
        assert!(state.panel.launcher.selected < state.panel.hits.len().max(1));
    }

    #[test]
    fn needs_layer_without_surface() {
        assert!(needs_layer_for_size(None, 100));
        // 尺寸没变就不必重建 layer
        assert!(!needs_layer_for_size(Some((layout::WIDTH, 100)), 100));
        // 高度变了要重建
        assert!(needs_layer_for_size(Some((layout::WIDTH, 100)), 200));
        // 宽度对不上也要重建
        assert!(needs_layer_for_size(Some((layout::WIDTH - 1, 100)), 100));
    }

    #[test]
    fn local_today_is_plausible() {
        // 2020-01-01 之后、2100 年之前
        let today = local_today();
        assert!(today > yl_core::civil::days_from_civil(2020, 1, 1));
        assert!(today < yl_core::civil::days_from_civil(2100, 1, 1));
    }
}