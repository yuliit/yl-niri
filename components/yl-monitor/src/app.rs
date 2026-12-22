//! 任务管理器组件：窗口生命周期、事件分发与帧提交。
//!
//! 结构与 `yl-files` / `yl-settings` 一致：阻塞等事件、按需重绘、尺寸变化才
//! 重建表面。窗口是普通 `xdg_toplevel`，会被 niri 平铺、能进任务列表。
//!
//! 静止零 CPU 的两条约束都在这里落地：
//! - 没有事件、没有动画时不画帧，直接阻塞在 `pump`；
//! - 采样按需唤醒，`wait_ms` 只等到下一次采样时刻，不做固定帧率轮询。

use std::process::ExitCode;
use std::time::Instant;

use yl_core::keymap::{self, NamedKey};
use yl_ipc::transport::Listener;
use yl_ipc::{Component, ComponentRequest};
use yl_ui::pace;
use yl_ui::{
    load_config, palette_from, text_engine_for, FeedbackSet, Frame,
    FrameUpload, MotionSpec, Shape, Slide, TextEngine, Tokens, TypeScale,
};
use yl_wayland::{
    App, Event, InputEvent, PointerButton, SurfaceId,
};

use crate::layout::{self, Layout};
use crate::paint::{self, Scene};
use crate::proc::{self, Monitor, Process, Service, SortKey, Startup, Tab};

/// 默认窗口尺寸：指标卡 + 五列进程表 + 服务列表都放得下。
pub const WIDTH: u32 = 880;
pub const HEIGHT: u32 = 660;

/// 采样间隔。进程数据本身按秒级变化，再密只会白烧 CPU。
const REFRESH_MS: u64 = 1000;
/// 服务列表的刷新间隔。`systemctl` 是外部进程，比读 `/proc` 贵得多。
const SERVICES_REFRESH_MS: u64 = 5000;
/// 启动项列表的刷新间隔。只读若干 `.desktop`，节奏与服务保持一致。
const STARTUPS_REFRESH_MS: u64 = 5000;
/// 滚轮一格滚几行。
const WHEEL_ROWS: f32 = 3.0;
/// 结束进程的确认窗口：误按 Delete 后不确认就自动失效。
const CONFIRM_MS: u64 = 3000;

struct MonitorApp {
    monitor: Monitor,
    /// 过滤、排序之后的进程行；绘制与命中共用这一份。
    rows: Vec<Process>,
    /// 过滤之后的服务行。
    services: Vec<Service>,
    /// 过滤之后的启动项行。
    startups: Vec<Startup>,
    /// 过滤前的进程总数与线程总数。
    total: usize,
    threads: u32,
    tab: Tab,
    sort: SortKey,
    filter: String,
    focus_search: bool,
    cursor: usize,
    scroll: f32,
    /// 服务页签自己的光标与滚动量，切页签时不会互相污染。
    service_cursor: usize,
    service_scroll: f32,
    /// 启动项页签自己的光标与滚动量，同上。
    startup_cursor: usize,
    startup_scroll: f32,
    services_at: Option<Instant>,
    startups_at: Option<Instant>,
    hover_row: Option<usize>,
    hover_sort: Option<usize>,
    hover_tab: Option<usize>,
    hover_close: bool,
    press_row: Option<usize>,
    press_sort: Option<usize>,
    press_tab: Option<usize>,
    press_close: bool,
    rows_fb: FeedbackSet,
    sort_fb: FeedbackSet,
    tabs_fb: FeedbackSet,
    /// 页签高亮块的连续下标；切换时用弹簧滑到新位置，与播放器标签同一条曲线。
    tab_slide: Slide,
    /// 排序高亮块的连续下标，和页签栏共用同一条弹簧曲线。
    sort_slide: Slide,
    close: FeedbackSet,
    /// 等待确认的结束请求：PID 与发起时刻。
    pending: Option<(i32, Instant)>,
    message: Option<String>,
    tokens: Tokens,
    shape: Shape,
    scale: TypeScale,
    font: String,
    shift: bool,
    ctrl: bool,
    size: (u32, u32),
    last_sample: Instant,
    quit: bool,
}

impl MonitorApp {
    fn new() -> Self {
        let config = load_config();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
        let shape =
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        let spec = MotionSpec::from_config(&config.motion);
        let mut monitor = Monitor::new();
        monitor.refresh();
        let mut state = Self {
            monitor,
            rows: Vec::new(),
            services: Vec::new(),
            startups: Vec::new(),
            total: 0,
            threads: 0,
            tab: Tab::Processes,
            sort: SortKey::Cpu,
            filter: String::new(),
            focus_search: false,
            cursor: 0,
            scroll: 0.0,
            service_cursor: 0,
            service_scroll: 0.0,
            startup_cursor: 0,
            startup_scroll: 0.0,
            services_at: None,
            startups_at: None,
            hover_row: None,
            hover_sort: None,
            hover_tab: None,
            hover_close: false,
            press_row: None,
            press_sort: None,
            press_tab: None,
            press_close: false,
            rows_fb: FeedbackSet::new(spec),
            sort_fb: FeedbackSet::new(spec),
            tabs_fb: FeedbackSet::new(spec),
            tab_slide: Slide::new(spec),
            sort_slide: Slide::new(spec),
            close: FeedbackSet::new(spec),
            pending: None,
            message: None,
            tokens,
            shape,
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            shift: false,
            ctrl: false,
            size: (WIDTH, HEIGHT),
            last_sample: Instant::now(),
            quit: false,
        };
        state.rebuild();
        state
    }

    fn reload(&mut self) {
        let config = load_config();
        let palette = palette_from(&config);
        self.tokens = Tokens::from_palette(&palette);
        self.shape =
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        self.scale = TypeScale::from_base(config.bar.font_size);
        self.font = config.bar.font.clone();
        self.rebuild();
    }

    fn layout(&self) -> Layout {
        let sort_count = match self.tab {
            Tab::Processes => SortKey::ALL.len(),
            Tab::Services | Tab::Startups => 0,
        };
        layout::compute(self.size.0 as f32, self.size.1 as f32, sort_count)
    }

    fn visible(&self) -> usize {
        layout::visible_rows(&self.layout())
    }

    fn list_len(&self) -> usize {
        match self.tab {
            Tab::Processes => self.rows.len(),
            Tab::Services => self.services.len(),
            Tab::Startups => self.startups.len(),
        }
    }

    fn cursor(&self) -> usize {
        match self.tab {
            Tab::Processes => self.cursor,
            Tab::Services => self.service_cursor,
            Tab::Startups => self.startup_cursor,
        }
    }

    fn set_cursor(&mut self, value: usize) {
        match self.tab {
            Tab::Processes => self.cursor = value,
            Tab::Services => self.service_cursor = value,
            Tab::Startups => self.startup_cursor = value,
        }
    }

    fn scroll(&self) -> f32 {
        match self.tab {
            Tab::Processes => self.scroll,
            Tab::Services => self.service_scroll,
            Tab::Startups => self.startup_scroll,
        }
    }

    fn set_scroll(&mut self, value: f32) {
        match self.tab {
            Tab::Processes => self.scroll = value,
            Tab::Services => self.service_scroll = value,
            Tab::Startups => self.startup_scroll = value,
        }
    }

    /// 从采样快照派生行：先过滤再排序，光标夹回合法范围。
    ///
    /// 进程与服务都从快照克隆而不是搬走，过滤词变化时不会因为快照被搬空
    /// 而短暂显示成空列表。
    fn rebuild(&mut self) {
        self.total = self.monitor.snapshot.process_count();
        self.threads = self.monitor.snapshot.thread_count();
        let needle = self.filter.trim().to_lowercase();
        let mut rows: Vec<Process> = self
            .monitor
            .snapshot
            .processes
            .iter()
            .filter(|process| {
                needle.is_empty() || proc::matches(process, &needle)
            })
            .cloned()
            .collect();
        proc::sort_processes(&mut rows, self.sort);
        self.rows = rows;
        self.services = self
            .monitor
            .snapshot
            .services
            .iter()
            .filter(|service| {
                needle.is_empty() || proc::matches_service(service, &needle)
            })
            .cloned()
            .collect();
        self.startups = self
            .monitor
            .snapshot
            .startups
            .iter()
            .filter(|startup| {
                needle.is_empty() || proc::matches_startup(startup, &needle)
            })
            .cloned()
            .collect();

        if self.rows.is_empty() {
            self.cursor = 0;
        } else if self.cursor >= self.rows.len() {
            self.cursor = self.rows.len() - 1;
        }
        if self.services.is_empty() {
            self.service_cursor = 0;
        } else if self.service_cursor >= self.services.len() {
            self.service_cursor = self.services.len() - 1;
        }
        if self.startups.is_empty() {
            self.startup_cursor = 0;
        } else if self.startup_cursor >= self.startups.len() {
            self.startup_cursor = self.startups.len() - 1;
        }
        self.ensure_visible();
    }

    fn refresh_now(&mut self) {
        self.monitor.refresh();
        self.last_sample = Instant::now();
        self.rebuild();
    }

    /// 服务列表按需刷新：只在服务页签可见、且距上次刷新超过间隔时才拉起
    /// `systemctl`，其余时间不产生任何外部进程。
    fn refresh_services_if_due(&mut self, now: Instant) -> bool {
        if self.tab != Tab::Services {
            return false;
        }
        if let Some(at) = self.services_at {
            let since = now.saturating_duration_since(at).as_millis() as u64;
            if since < SERVICES_REFRESH_MS {
                return false;
            }
        }
        self.monitor.refresh_services();
        self.services_at = Some(now);
        self.rebuild();
        true
    }

    /// 启动项列表按需刷新，逻辑与服务一致：只在页签可见时才读文件。
    fn refresh_startups_if_due(&mut self, now: Instant) -> bool {
        if self.tab != Tab::Startups {
            return false;
        }
        if let Some(at) = self.startups_at {
            let since = now.saturating_duration_since(at).as_millis() as u64;
            if since < STARTUPS_REFRESH_MS {
                return false;
            }
        }
        self.monitor.refresh_startups();
        self.startups_at = Some(now);
        self.rebuild();
        true
    }

    /// 当前页签的列表刷新。切页签、手动刷新、定时器都走这一处，
    /// 免得三处各自判断页签漏掉新加的列表。
    fn refresh_list_if_due(&mut self, now: Instant) -> bool {
        self.refresh_services_if_due(now) | self.refresh_startups_if_due(now)
    }

    /// 光标保持在视口内；滚动量同时被夹到内容范围内。
    fn ensure_visible(&mut self) {
        let visible = self.visible();
        let len = self.list_len();
        let scroll = layout::clamp_scroll(self.scroll(), len, visible);
        self.set_scroll(scroll);
        if visible == 0 || len == 0 {
            return;
        }
        let cursor = self.cursor() as f32;
        let end = scroll + visible as f32;
        let next = if cursor < scroll {
            cursor
        } else if cursor >= end {
            cursor - visible as f32 + 1.0
        } else {
            scroll
        };
        let clamped = layout::clamp_scroll(next, len, visible);
        self.set_scroll(clamped);
    }

    fn move_cursor(&mut self, delta: isize) {
        let len = self.list_len();
        if len == 0 {
            return;
        }
        let last = len - 1;
        let next = (self.cursor() as isize + delta).clamp(0, last as isize);
        self.set_cursor(next as usize);
        self.ensure_visible();
    }

    fn switch_tab(&mut self, tab: Tab) -> bool {
        if self.tab == tab {
            return false;
        }
        self.tab = tab;
        self.hover_row = None;
        self.hover_tab = None;
        self.press_row = None;
        self.press_tab = None;
        self.rows_fb.clear();
        self.sort_fb.clear();
        self.tabs_fb.clear();
        self.refresh_list_if_due(Instant::now());
        self.ensure_visible();
        true
    }

    fn sync_feedback(&mut self, now: Instant) -> bool {
        let rows = self.rows_fb.sync(
            self.list_len(),
            self.hover_row,
            self.press_row,
            now,
        );
        let sort_count = match self.tab {
            Tab::Processes => SortKey::ALL.len(),
            Tab::Services | Tab::Startups => 0,
        };
        let sorts =
            self.sort_fb
                .sync(sort_count, self.hover_sort, self.press_sort, now);
        let tabs = self.tabs_fb.sync(
            Tab::ALL.len(),
            self.hover_tab,
            self.press_tab,
            now,
        );
        let close = self.close.sync(
            1,
            self.hover_close.then_some(0),
            self.press_close.then_some(0),
            now,
        );
        // 页签高亮块与播放器标签栏共用同一条弹簧曲线：切换时滑过去，不跳过去。
        let tab = self.tab_slide.sync(self.tab.index() as f32, now);
        // 排序高亮块走同一条曲线：点 CPU / 内存 / 名称 / PID 时滑块滑过去。
        let sort = self.sort_slide.sync(self.sort.index() as f32, now);
        rows | sorts | tabs | close | tab | sort
    }

    fn reset_feedback(&mut self) {
        self.hover_row = None;
        self.hover_sort = None;
        self.hover_tab = None;
        self.hover_close = false;
        self.press_row = None;
        self.press_sort = None;
        self.press_tab = None;
        self.press_close = false;
        self.rows_fb.clear();
        self.sort_fb.clear();
        self.tabs_fb.clear();
        self.close.clear();
    }

    fn hit(&self, x: f32, y: f32) -> Hit {
        let layout = self.layout();
        Hit {
            row: layout::row_at(&layout, x, y, self.scroll(), self.list_len()),
            sort: layout::sort_at(&layout, x, y),
            tab: layout::tab_at(&layout, x, y),
            close: layout::close_at(&layout, x, y),
        }
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        let hit = self.hit(x as f32, y as f32);
        let changed = self.hover_row != hit.row
            || self.hover_sort != hit.sort
            || self.hover_tab != hit.tab
            || self.hover_close != hit.close;
        self.hover_row = hit.row;
        self.hover_sort = hit.sort;
        self.hover_tab = hit.tab;
        self.hover_close = hit.close;
        changed
    }

    fn on_press(&mut self, button: PointerButton, x: f64, y: f64) {
        if button != PointerButton::Left {
            return;
        }
        let hit = self.hit(x as f32, y as f32);
        self.press_row = hit.row;
        self.press_sort = hit.sort;
        self.press_tab = hit.tab;
        self.press_close = hit.close;
    }

    fn on_release(&mut self) -> bool {
        self.press_row.take().is_some()
            | self.press_sort.take().is_some()
            | self.press_tab.take().is_some()
            | std::mem::take(&mut self.press_close)
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button == PointerButton::Right {
            return self.on_context(x, y);
        }
        if button != PointerButton::Left {
            return false;
        }
        let layout = self.layout();
        let x = x as f32;
        let y = y as f32;
        if layout::close_at(&layout, x, y) {
            self.quit = true;
            return true;
        }
        if let Some(index) = layout::tab_at(&layout, x, y) {
            if let Some(tab) = Tab::ALL.get(index).copied() {
                return self.switch_tab(tab);
            }
        }
        if let Some(index) = layout::sort_at(&layout, x, y) {
            if let Some(key) = SortKey::ALL.get(index).copied() {
                self.sort = key;
                self.rebuild();
                return true;
            }
        }
        if let Some(index) =
            layout::row_at(&layout, x, y, self.scroll(), self.list_len())
        {
            self.set_cursor(index);
            self.pending = None;
            self.message = None;
            return true;
        }
        false
    }

    /// 右键动作：进程行直接结束进程，服务行查看详情，启动项行切换启用状态。
    ///
    /// 不弹右键菜单：这是常驻悬浮面板，弹出菜单要额外处理焦点、点击穿透与
    /// 关闭时机；把最常用的动作直接绑在右键上，一次点击就到位。
    fn on_context(&mut self, x: f64, y: f64) -> bool {
        let layout = self.layout();
        let Some(index) = layout::row_at(
            &layout,
            x as f32,
            y as f32,
            self.scroll(),
            self.list_len(),
        ) else {
            return false;
        };
        self.set_cursor(index);
        match self.tab {
            Tab::Processes => self.kill_row(index, self.shift),
            Tab::Services => self.inspect_service(),
            Tab::Startups => self.toggle_startup(index),
        }
    }

    /// 结束指定行：右键用这个，跳过确认直接发信号。
    /// 默认 SIGTERM 给进程体面退出的机会，按住 Shift 才是 SIGKILL。
    fn kill_row(&mut self, index: usize, force: bool) -> bool {
        let Some(process) = self.rows.get(index) else {
            return false;
        };
        let pid = process.pid;
        let name = process.name.clone();
        self.pending = None;
        self.kill(pid, &name, force);
        true
    }

    /// 切换启动项的开机自启动状态，改完立刻回读，界面上看到的是文件真相。
    fn toggle_startup(&mut self, index: usize) -> bool {
        let Some(startup) = self.startups.get(index).cloned() else {
            return false;
        };
        let enabled = !startup.enabled;
        self.message =
            Some(match proc::set_startup_enabled(&startup, enabled) {
                Ok(()) => format!(
                    "{}：{}",
                    startup.name,
                    if enabled {
                        "已恢复开机启动"
                    } else {
                        "已禁用开机启动"
                    }
                ),
                Err(error) => format!("无法修改 {}：{error}", startup.name),
            });
        self.monitor.refresh_startups();
        self.startups_at = Some(Instant::now());
        self.rebuild();
        true
    }

    fn on_scroll(&mut self, value: f64) -> bool {
        if value == 0.0 {
            return false;
        }
        let step = if value < 0.0 { WHEEL_ROWS } else { -WHEEL_ROWS };
        let visible = self.visible();
        let len = self.list_len();
        let scroll = layout::clamp_scroll(self.scroll() + step, len, visible);
        self.set_scroll(scroll);
        // 滚动后光标跟着视口走，否则键盘导航会跳回原处。
        if len == 0 || visible == 0 {
            return true;
        }
        let first = scroll.round() as usize;
        let mut cursor = self.cursor();
        if cursor < first {
            cursor = first.min(len - 1);
        } else if cursor >= first + visible {
            cursor = first + visible - 1;
        }
        self.set_cursor(cursor);
        true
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

        // 搜索框聚焦时，可打印字符优先进入过滤词。
        if self.focus_search {
            if let Some(ch) = keymap::text(code, self.shift) {
                if !ch.is_control() {
                    self.filter.push(ch);
                    self.cursor = 0;
                    self.service_cursor = 0;
                    self.scroll = 0.0;
                    self.service_scroll = 0.0;
                    self.rebuild();
                    return true;
                }
            }
            match keymap::named(code) {
                Some(NamedKey::Escape) => {
                    if self.filter.is_empty() {
                        self.focus_search = false;
                    } else {
                        self.filter.clear();
                        self.cursor = 0;
                        self.service_cursor = 0;
                        self.rebuild();
                    }
                    return true;
                }
                Some(NamedKey::Backspace) => {
                    self.filter.pop();
                    self.cursor = 0;
                    self.service_cursor = 0;
                    self.rebuild();
                    return true;
                }
                Some(NamedKey::Enter) => {
                    self.focus_search = false;
                    return true;
                }
                // 搜索中按 Tab 只补位，不切页签：误触不该把过滤框连同页签一起换掉。
                Some(NamedKey::Tab) => return true,
                _ => {}
            }
        }

        match keymap::named(code) {
            Some(NamedKey::Escape) => {
                if self.pending.take().is_some() {
                    self.message = None;
                } else if !self.filter.is_empty() {
                    self.filter.clear();
                    self.cursor = 0;
                    self.service_cursor = 0;
                    self.rebuild();
                } else {
                    self.quit = true;
                }
                true
            }
            Some(NamedKey::Up) => {
                self.move_cursor(-1);
                true
            }
            Some(NamedKey::Down) => {
                self.move_cursor(1);
                true
            }
            Some(NamedKey::PageUp) => {
                let step = self.visible().max(1) as isize;
                self.move_cursor(-step);
                true
            }
            Some(NamedKey::PageDown) => {
                let step = self.visible().max(1) as isize;
                self.move_cursor(step);
                true
            }
            Some(NamedKey::Home) => {
                self.set_cursor(0);
                self.set_scroll(0.0);
                true
            }
            Some(NamedKey::End) => {
                let last = self.list_len().saturating_sub(1);
                self.set_cursor(last);
                self.ensure_visible();
                true
            }
            Some(NamedKey::Tab) => {
                // Ctrl+Tab 换页签；进程页签下单独的 Tab 仍然循环排序键。
                if self.ctrl || self.tab != Tab::Processes {
                    self.switch_tab(self.tab.next());
                } else {
                    self.sort = self.sort.next();
                    self.rebuild();
                }
                true
            }
            Some(NamedKey::Delete) => match self.tab {
                Tab::Processes => self.request_kill(self.shift),
                Tab::Startups => self.toggle_startup(self.startup_cursor),
                Tab::Services => false,
            },
            Some(NamedKey::Enter) => self.confirm_or_inspect(),
            Some(NamedKey::Function(5)) => {
                self.refresh_now();
                self.refresh_list_if_due(Instant::now());
                true
            }
            _ => {
                let Some(ch) = keymap::text(code, self.shift) else {
                    return false;
                };
                match ch.to_ascii_lowercase() {
                    '/' => {
                        self.focus_search = true;
                        true
                    }
                    'r' => {
                        self.refresh_now();
                        self.refresh_list_if_due(Instant::now());
                        true
                    }
                    _ => false,
                }
            }
        }
    }

    fn request_kill(&mut self, force: bool) -> bool {
        let Some(process) = self.rows.get(self.cursor) else {
            return false;
        };
        let pid = process.pid;
        let name = process.name.clone();
        if force {
            self.kill(pid, &name, true);
        } else {
            self.pending = Some((pid, Instant::now()));
            self.message =
                Some(format!("结束 {name}（#{pid}）？Enter 确认 · Esc 取消"));
        }
        true
    }

    fn confirm_or_inspect(&mut self) -> bool {
        if let Some((pid, _)) = self.pending.take() {
            let name = self
                .rows
                .iter()
                .find(|process| process.pid == pid)
                .map(|process| process.name.clone())
                .unwrap_or_else(|| pid.to_string());
            self.kill(pid, &name, false);
            return true;
        }
        if self.tab == Tab::Services {
            return self.inspect_service();
        }
        if self.tab == Tab::Startups {
            return self.toggle_startup(self.startup_cursor);
        }
        let Some(process) = self.rows.get(self.cursor) else {
            return false;
        };
        let command = if process.command.is_empty() {
            format!("[{}]", process.name)
        } else {
            process.command.clone()
        };
        self.message = Some(format!("#{} · {command}", process.pid));
        true
    }

    fn inspect_service(&mut self) -> bool {
        let Some(service) = self.services.get(self.service_cursor) else {
            return false;
        };
        let description = if service.description.is_empty() {
            "（无描述）".to_string()
        } else {
            service.description.clone()
        };
        self.message = Some(format!(
            "{} · {} · {}",
            service.name, service.active, description
        ));
        true
    }

    fn kill(&mut self, pid: i32, name: &str, force: bool) {
        let signal = if force { "SIGKILL" } else { "SIGTERM" };
        self.message = Some(match proc::terminate(pid, force) {
            Ok(()) => format!("已发送 {signal} 给 {name}（#{pid}）"),
            Err(error) => format!("无法结束 {name}（#{pid}）：{error}"),
        });
        self.refresh_now();
    }

    /// 采样与确认超时。返回是否有画面变化。
    fn tick(&mut self, now: Instant) -> bool {
        let mut changed = false;
        if let Some((_, at)) = self.pending {
            if now.saturating_duration_since(at).as_millis() as u64
                >= CONFIRM_MS
            {
                self.pending = None;
                self.message = None;
                changed = true;
            }
        }
        if now.saturating_duration_since(self.last_sample).as_millis() as u64
            >= REFRESH_MS
        {
            self.refresh_now();
            changed = true;
        }
        if self.refresh_list_if_due(now) {
            changed = true;
        }
        changed
    }

    /// 静止时的等待时长：只等到下一次采样或确认超时，其余时间完全阻塞。
    fn wait_ms(&self, now: Instant) -> u32 {
        let since_sample =
            now.saturating_duration_since(self.last_sample).as_millis() as u64;
        let mut wait = REFRESH_MS.saturating_sub(since_sample);
        if let Some((_, at)) = self.pending {
            let since = now.saturating_duration_since(at).as_millis() as u64;
            wait = wait.min(CONFIRM_MS.saturating_sub(since));
        }
        let wait_list = match self.tab {
            Tab::Processes => None,
            Tab::Services => Some(match self.services_at {
                Some(at) => {
                    let since =
                        now.saturating_duration_since(at).as_millis() as u64;
                    SERVICES_REFRESH_MS.saturating_sub(since)
                }
                None => 1,
            }),
            Tab::Startups => Some(match self.startups_at {
                Some(at) => {
                    let since =
                        now.saturating_duration_since(at).as_millis() as u64;
                    STARTUPS_REFRESH_MS.saturating_sub(since)
                }
                None => 1,
            }),
        };
        if let Some(wait_list) = wait_list {
            wait = wait.min(wait_list);
        }
        (wait.max(1).min(pace::IDLE_WAIT_MS as u64)) as u32
    }

    fn scene(&self) -> Scene<'_> {
        let cursor = if self.list_len() == 0 {
            None
        } else {
            Some(self.cursor().min(self.list_len() - 1))
        };
        Scene {
            tokens: &self.tokens,
            shape: &self.shape,
            scale: self.scale,
            layout: self.layout(),
            tab: self.tab,
            rows: &self.rows,
            services: &self.services,
            startups: &self.startups,
            total: self.total,
            threads: self.threads,
            total_services: self.monitor.snapshot.services.len(),
            total_startups: self.monitor.snapshot.startups.len(),
            cores: self.monitor.snapshot.cores.len(),
            cpu: self.monitor.snapshot.cpu,
            memory: self.monitor.snapshot.memory,
            load: self.monitor.snapshot.load,
            disk: self.monitor.snapshot.disk.clone(),
            gpu: &self.monitor.snapshot.gpu,
            filter: &self.filter,
            sort: self.sort,
            cursor,
            scroll: self.scroll(),
            rows_fb: &self.rows_fb,
            sort_fb: &self.sort_fb,
            tabs_fb: &self.tabs_fb,
            tab_slide: self.tab_slide.value(),
            sort_slide: self.sort_slide.value(),
            close: self.close.get(0),
            focus_search: self.focus_search,
            message: self.message.as_deref(),
            error: self.monitor.error.as_deref(),
        }
    }
}

struct Hit {
    row: Option<usize>,
    sort: Option<usize>,
    tab: Option<usize>,
    close: bool,
}

pub fn run() -> ExitCode {
    match main_loop() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-monitor: {message}");
            ExitCode::FAILURE
        }
    }
}

fn main_loop() -> Result<(), String> {
    let mut state = MonitorApp::new();
    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Monitor);
    app.set_wake_fd(listener.wake_fd());

    // 窗口尺寸：上次记住的优先，否则按配置档位缩放基准尺寸。
    let mut sizing = yl_core::window::WindowSizing::new(
        "yl-monitor",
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
            surface = Some(app.open_app_window("yl-monitor", "任务管理器", sizing.initial())?);
        }

        let feedback_animating = state.sync_feedback(Instant::now());
        let wait = pace::wait_ms(
            dirty,
            feedback_animating,
            committed,
            state.wait_ms(Instant::now()),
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
                    eprintln!("[yl-monitor] 配置已重载");
                }
                ComponentRequest::Show { .. } => {
                    state.refresh_now();
                    state.refresh_list_if_due(Instant::now());
                    dirty = true;
                }
                ComponentRequest::Quit | ComponentRequest::Hide => {
                    return Ok(());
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
                    state.ensure_visible();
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
                        // 这次按下不再当成界面点击处理。
                        if *button == PointerButton::Left
                            && app.resize_at(*id, *x, *y, state.size)
                        {
                            sizing.begin_resize();
                            false
                        } else if *button == PointerButton::Left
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

        dirty |= state.tick(Instant::now());

        if !dirty && !feedback_animating {
            // 空闲轮次把拖出来的尺寸落一次盘：拖动期间合成器会连发多条
            // configure，逐条写文件纯属浪费。
            sizing.flush();
            continue;
        }
        let Some(frame) = frame.as_mut() else {
            continue;
        };
        let scene = state.scene();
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