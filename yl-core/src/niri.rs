//! niri 控制接口（IPC）的最小封装。
//!
//! niri 把控制通道放在 `$NIRI_SOCKET`：连上去、发一行 JSON 请求、读一行
//! JSON 回复。请求与回复的类型直接用 `niri-ipc` 提供的定义，不自己拼 JSON
//! 也不自己解析 —— 那套类型由 niri 本体维护，字段名永远和合成器一致，合成器
//! 加了新字段也不会让我们这边解析失败。
//!
//! 两条通道：
//!
//! - **请求/回复**：一次性查询（[`all_windows`]）或动作（[`focus_window`]）。
//!   每次新建连接、发一行、读一行、关掉，不保留长连接。
//! - **事件流**：连上后发 [`Request::EventStream`]，此后 niri 每行推一条
//!   [`Event`]。[`Watcher`] 把它搬到独立线程，[`Tracker`] 在内存里维护窗口
//!   与工作区，组件因此不必按秒轮询 —— 窗口一开一关，下一帧就能看到。

use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use niri_ipc::{Action, Event, Reply, Request, Response};

/// 单次请求/回复的等待上限。
///
/// niri 正常都是毫秒级回复；等这么久还没动静说明对端已经不健康了，与其让
/// 调用方一直挂着，不如报错让上层退回缓存值。
const REPLY_TIMEOUT_MS: u64 = 200;

/// 事件流断开后的重连间隔。
///
/// niri 重启、会话切换都会断流；隔一会儿再连上就能自动恢复，事件流开头
/// 总会带一份完整状态，因此重连后不需要额外补数据。
const RECONNECT_DELAY: Duration = Duration::from_secs(2);

/// 与 niri 通信时的错误。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// 没有 `NIRI_SOCKET`：说明当前不在 niri 会话里。
    #[error("没有 NIRI_SOCKET 环境变量，当前可能不在 niri 会话里")]
    NoSocket,
    /// 连接或读写失败。
    #[error("连接 niri 失败：{0}")]
    Io(#[from] std::io::Error),
    /// 请求或回复不是预期的 JSON。
    #[error("niri 回复无法解析：{0}")]
    Json(#[from] serde_json::Error),
    /// niri 明确返回了错误。
    #[error("niri 返回错误：{0}")]
    Reply(String),
}

/// 一个窗口的最小信息，够状态栏画胶囊就够了。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Window {
    pub id: u64,
    pub app_id: String,
    pub title: String,
    pub workspace_id: Option<u64>,
    pub focused: bool,
    pub urgent: bool,
}

impl Window {
    /// 胶囊上显示的短名字：优先 `app_id`，退回标题首段。
    pub fn short_name(&self) -> String {
        if !self.app_id.is_empty() {
            return self.app_id.clone();
        }
        let head = self.title.split(" — ").next().unwrap_or("").trim();
        if head.is_empty() {
            "窗口".to_string()
        } else {
            head.to_string()
        }
    }
}

impl From<niri_ipc::Window> for Window {
    fn from(window: niri_ipc::Window) -> Self {
        Self {
            id: window.id,
            app_id: window.app_id.unwrap_or_default(),
            title: window.title.unwrap_or_default(),
            workspace_id: window.workspace_id,
            focused: window.is_focused,
            urgent: window.is_urgent,
        }
    }
}

/// `$NIRI_SOCKET` 指向的套接字路径。
pub fn socket_path() -> Option<PathBuf> {
    std::env::var_os("NIRI_SOCKET")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

/// 发送一个请求并拆包回复。
pub fn request(request: &Request) -> Result<Response, Error> {
    let path = socket_path().ok_or(Error::NoSocket)?;
    let mut stream = UnixStream::connect(path)?;
    let timeout = Some(Duration::from_millis(REPLY_TIMEOUT_MS));
    stream.set_write_timeout(timeout)?;
    stream.set_read_timeout(timeout)?;
    let line = serde_json::to_string(request)?;
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    if reply.trim().is_empty() {
        return Err(Error::Reply("niri 没有回复".to_string()));
    }
    let reply: Reply = serde_json::from_str(&reply)?;
    reply.map_err(Error::Reply)
}

/// 从工作区列表里挑出「用户正看着的那一个」。
///
/// 多 output 时每块屏都有自己的活动工作区，`is_active` 会有好几个；`is_focused`
/// 才是全局唯一的那一个。优先用后者，退回前者，保证单屏场景行为不变。
fn active_workspace(workspaces: &[niri_ipc::Workspace]) -> Option<u64> {
    workspaces
        .iter()
        .find(|workspace| workspace.is_focused)
        .or_else(|| workspaces.iter().find(|workspace| workspace.is_active))
        .map(|workspace| workspace.id)
}

/// 全部窗口，不限工作区。
///
/// 应用栏要给「开了几个窗口」画小圆点，跨工作区的窗口同样算数；状态栏的
/// 窗口胶囊则只关心当前这一屏，用 [`windows`]。
pub fn all_windows() -> Result<Vec<Window>, Error> {
    match request(&Request::Windows)? {
        Response::Windows(windows) => {
            Ok(windows.into_iter().map(Window::from).collect())
        }
        _ => Err(Error::Reply("niri 回复了意外的内容".to_string())),
    }
}

/// 当前工作区上的窗口列表。
///
/// 先问 `Workspaces` 找出活动工作区，再按 `workspace_id` 过滤 `Windows`，
/// 这样状态栏只显示「现在这一屏」的窗口，行为接近 Win11 的任务栏。任何
/// 一步失败都退回全部窗口，宁可多显示也不要整块消失。
pub fn windows() -> Result<Vec<Window>, Error> {
    let windows = all_windows()?;
    let active = match request(&Request::Workspaces) {
        Ok(Response::Workspaces(workspaces)) => active_workspace(&workspaces),
        _ => None,
    };
    Ok(filter_by_workspace(windows, active))
}

/// 只留活动工作区上的窗口；活动工作区未知或上面一个窗口都没有时原样返回。
fn filter_by_workspace(
    windows: Vec<Window>,
    active: Option<u64>,
) -> Vec<Window> {
    let Some(active) = active else {
        return windows;
    };
    let filtered: Vec<Window> = windows
        .iter()
        .filter(|window| window.workspace_id == Some(active))
        .cloned()
        .collect();
    if filtered.is_empty() {
        return windows;
    }
    filtered
}

/// 聚焦指定窗口。
pub fn focus_window(id: u64) -> Result<(), Error> {
    request(&Request::Action(Action::FocusWindow { id }))?;
    Ok(())
}

/// 关闭指定窗口。
///
/// 和 `niri msg action close-window` 只关焦点窗口不同，这里带窗口 ID，
/// 状态栏上右键点哪个胶囊就关哪个，不依赖窗口当前是否在前台。
pub fn close_window(id: u64) -> Result<(), Error> {
    request(&Request::Action(Action::CloseWindow { id: Some(id) }))?;
    Ok(())
}

/// 事件流监听器。
///
/// 独立线程读 socket，把 [`Event`] 塞进通道，再往唤醒管道写一个字节；组件
/// 把 [`Self::wake_fd`] 并进自己的 `poll`，于是「静止时完全阻塞」与「窗口
/// 一变化就立刻重画」两件事同时成立。
pub struct Watcher {
    events: Receiver<Event>,
    /// 唤醒管道读端。没有它，事件到了也要等到下一次兜底超时才会被看到。
    wake: Option<UnixStream>,
}

impl Watcher {
    /// 订阅 niri 事件流。
    ///
    /// 不在 niri 会话里（没有 `NIRI_SOCKET`）时返回一个空监听器：组件照常
    /// 显示，只是没有窗口数据，也不会报错。
    pub fn spawn() -> Self {
        let (events, rx) = mpsc::channel();
        let mut wake = None;
        let path = socket_path();
        if let Some(path) = path {
            match UnixStream::pair() {
                Ok((reader, writer)) => {
                    // 读端非阻塞：清空管道时不能把主循环卡住。
                    let _ = reader.set_nonblocking(true);
                    thread::spawn(move || serve(path, events, writer));
                    wake = Some(reader);
                }
                Err(error) => {
                    eprintln!("[niri] 唤醒管道创建失败：{error}");
                }
            }
        }
        Self { events: rx, wake }
    }

    /// 是否真的订阅上了事件流。
    pub fn connected(&self) -> bool {
        self.wake.is_some()
    }

    /// 唤醒 fd：组件把它并进 Wayland 的 `poll`，事件一到就立刻醒来。
    pub fn wake_fd(&self) -> Option<RawFd> {
        self.wake.as_ref().map(|wake| wake.as_raw_fd())
    }

    /// 取出本轮收到的全部事件，队列空时立即返回。
    pub fn poll(&self) -> Vec<Event> {
        let mut events = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            events.push(event);
        }
        events
    }
}

/// 监听线程主体：连上、订阅、逐行搬运；断流后隔一会儿重连。
fn serve(path: PathBuf, events: Sender<Event>, mut wake: UnixStream) {
    loop {
        // 解析失败的单行只丢这一条，不断流：niri 加了新事件类型时，旧客户端
        // 也不该整条流一起瞎掉。
        let _ = stream(&path, &events, &mut wake);
        thread::sleep(RECONNECT_DELAY);
    }
}

/// 订阅一轮事件流，直到连接断开或组件退出。
fn stream(
    path: &Path,
    events: &Sender<Event>,
    wake: &mut UnixStream,
) -> Result<(), Error> {
    let mut socket = UnixStream::connect(path)?;
    let line = serde_json::to_string(&Request::EventStream)?;
    socket.write_all(line.as_bytes())?;
    socket.write_all(b"\n")?;
    socket.flush()?;

    let mut reader = BufReader::new(socket);
    let mut first = true;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Err(Error::Reply("niri 事件流已结束".to_string()));
        }
        if line.trim().is_empty() {
            continue;
        }
        if first {
            // 第一行是 `EventStream` 的请求回复；不是 `Ok` 说明这版 niri 不
            // 支持订阅，本轮直接放弃。
            first = false;
            let reply: Reply = serde_json::from_str(&line)?;
            reply.map_err(Error::Reply)?;
            continue;
        }
        let Ok(event) = serde_json::from_str::<Event>(&line) else {
            continue;
        };
        // 组件已经退出：没人接的事件不必再搬。
        if events.send(event).is_err() {
            return Ok(());
        }
        let _ = wake.write_all(&[0]);
    }
}

/// 事件流在内存里的投影。
///
/// niri 的事件语义是「开头一份完整状态 + 之后增量」：`WindowsChanged` /
/// `WorkspacesChanged` 整份替换，其余事件只动一个窗口或一个工作区。这里
/// 照这个语义维护，[`Self::apply`] 是纯函数式的状态推进，可以直接写单测。
#[derive(Debug, Clone, Default)]
pub struct Tracker {
    windows: Vec<Window>,
    /// 当前活动工作区，用来把窗口列表收窄到「这一屏」。
    active: Option<u64>,
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// 用一次性查询的结果做起点。
    ///
    /// 事件流开头本来就有一份完整状态，但那一份要等到线程连上才到；先拿
    /// 查询结果垫着，第一帧就不会闪出空的任务栏。
    pub fn seed(windows: Vec<Window>, active: Option<u64>) -> Self {
        Self { windows, active }
    }

    /// 全部窗口，不限工作区。
    pub fn all_windows(&self) -> &[Window] {
        &self.windows
    }

    /// 当前工作区上的窗口列表，语义与 [`windows`] 一致。
    pub fn windows(&self) -> Vec<Window> {
        filter_by_workspace(self.windows.clone(), self.active)
    }

    /// 把一条事件并进状态；返回「可见结果是否可能变了」。
    ///
    /// 返回 `false` 时调用方可以完全跳过重绘，例如别的 output 上的工作区
    /// 被激活、或者窗口布局变化 —— 这些都不影响任务栏上的胶囊。
    pub fn apply(&mut self, event: &Event) -> bool {
        match event {
            Event::WindowsChanged { windows } => {
                let next: Vec<Window> =
                    windows.iter().cloned().map(Window::from).collect();
                if self.windows == next {
                    return false;
                }
                self.windows = next;
                true
            }
            Event::WorkspacesChanged { workspaces } => {
                let active = active_workspace(workspaces);
                if self.active == active {
                    return false;
                }
                self.active = active;
                true
            }
            Event::WorkspaceActivated { id, focused } => {
                // 只有焦点跟过来才换屏；别的 output 自己切工作区不该影响
                // 当前这块屏上的胶囊。
                if !*focused || self.active == Some(*id) {
                    return false;
                }
                self.active = Some(*id);
                true
            }
            Event::WindowOpenedOrChanged { window } => {
                let next = Window::from(window.clone());
                let focused = next.focused;
                match self.windows.iter_mut().find(|old| old.id == next.id) {
                    Some(old) => {
                        if *old == next {
                            return false;
                        }
                        *old = next;
                    }
                    None => self.windows.push(next),
                }
                if focused {
                    // niri 保证同时最多一个焦点窗口，整表扫一遍顺手把旧的清掉。
                    self.windows
                        .iter_mut()
                        .filter(|old| old.id != window.id)
                        .for_each(|old| old.focused = false);
                }
                true
            }
            Event::WindowClosed { id } => {
                let before = self.windows.len();
                self.windows.retain(|window| window.id != *id);
                self.windows.len() != before
            }
            Event::WindowFocusChanged { id } => {
                let mut changed = false;
                for window in self.windows.iter_mut() {
                    let focused = Some(window.id) == *id;
                    if window.focused != focused {
                        window.focused = focused;
                        changed = true;
                    }
                }
                changed
            }
            Event::WindowUrgencyChanged { id, urgent } => {
                match self.windows.iter_mut().find(|window| window.id == *id) {
                    Some(window) if window.urgent != *urgent => {
                        window.urgent = *urgent;
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 按 niri 的线格式造一个窗口：字段名与 `niri-ipc` 对不上时这里就会炸，
    /// 正好当作一次协议兼容性检查。
    fn niri_window(
        id: u64,
        app_id: &str,
        workspace_id: Option<u64>,
        focused: bool,
    ) -> niri_ipc::Window {
        serde_json::from_value(json!({
            "id": id,
            "title": format!("{app_id} 的窗口"),
            "app_id": app_id,
            "pid": null,
            "workspace_id": workspace_id,
            "is_focused": focused,
            "is_floating": false,
            "is_urgent": false,
            "layout": {
                "pos_in_scrolling_layout": null,
                "tile_size": [100.0, 100.0],
                "window_size": [100, 100],
                "tile_pos_in_workspace_view": null,
                "window_offset_in_tile": [0.0, 0.0],
            },
            "focus_timestamp": null,
        }))
        .expect("窗口线格式应当与 niri-ipc 一致")
    }

    fn niri_workspace(
        id: u64,
        name: &str,
        active: bool,
        focused: bool,
    ) -> niri_ipc::Workspace {
        serde_json::from_value(json!({
            "id": id,
            "idx": id,
            "name": name,
            "output": "eDP-1",
            "is_urgent": false,
            "is_active": active,
            "is_focused": focused,
            "active_window_id": null,
        }))
        .expect("工作区线格式应当与 niri-ipc 一致")
    }

    #[test]
    fn converts_window_fields() {
        let window = Window::from(niri_window(7, "code", Some(2), true));
        assert_eq!(window.id, 7);
        assert_eq!(window.app_id, "code");
        assert_eq!(window.title, "code 的窗口");
        assert_eq!(window.workspace_id, Some(2));
        assert!(window.focused);
        assert!(!window.urgent);
    }

    #[test]
    fn converts_window_without_app_id_or_title() {
        let mut raw = niri_window(1, "", None, false);
        raw.app_id = None;
        raw.title = None;
        let window = Window::from(raw);
        assert_eq!(window.app_id, "");
        assert_eq!(window.title, "");
        assert_eq!(window.short_name(), "窗口");
    }

    #[test]
    fn prefers_focused_workspace_over_active() {
        // 双屏时两个工作区都 active，只有一个是 focused。
        let workspaces = vec![
            niri_workspace(1, "1", true, false),
            niri_workspace(2, "2", true, true),
        ];
        assert_eq!(active_workspace(&workspaces), Some(2));
    }

    #[test]
    fn falls_back_to_active_workspace() {
        let workspaces = vec![
            niri_workspace(1, "1", false, false),
            niri_workspace(3, "2", true, false),
        ];
        assert_eq!(active_workspace(&workspaces), Some(3));
    }

    #[test]
    fn missing_workspace_is_none() {
        assert_eq!(active_workspace(&[]), None);
    }

    #[test]
    fn filtering_falls_back_to_all_windows() {
        let windows = vec![
            Window {
                id: 1,
                workspace_id: Some(9),
                ..Window::default()
            },
            Window {
                id: 2,
                workspace_id: Some(8),
                ..Window::default()
            },
        ];
        // 活动工作区上一个窗口都没有：宁可全显示，也别整块消失。
        let filtered = filter_by_workspace(windows.clone(), Some(1));
        assert_eq!(filtered.len(), 2);
        let filtered = filter_by_workspace(windows.clone(), Some(9));
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, 1);
        assert_eq!(filter_by_workspace(windows, None).len(), 2);
    }

    #[test]
    fn tracker_replaces_state_from_full_snapshot() {
        let mut tracker = Tracker::new();
        let changed = tracker.apply(&Event::WindowsChanged {
            windows: vec![niri_window(1, "code", Some(1), true)],
        });
        assert!(changed);
        assert_eq!(tracker.all_windows().len(), 1);
        // 同一份快照再来一次不算变化，调用方可以跳过重绘。
        assert!(!tracker.apply(&Event::WindowsChanged {
            windows: vec![niri_window(1, "code", Some(1), true)],
        }));
    }

    #[test]
    fn tracker_tracks_opened_and_closed_windows() {
        let mut tracker = Tracker::new();
        assert!(tracker.apply(&Event::WindowOpenedOrChanged {
            window: niri_window(4, "firefox", Some(1), true),
        }));
        assert!(tracker.apply(&Event::WindowOpenedOrChanged {
            window: niri_window(5, "yl-term", Some(1), false),
        }));
        assert_eq!(tracker.all_windows().len(), 2);
        assert!(tracker.apply(&Event::WindowClosed { id: 4 }));
        assert_eq!(tracker.all_windows().len(), 1);
        // 关一个不存在的窗口：什么都没变。
        assert!(!tracker.apply(&Event::WindowClosed { id: 99 }));
    }

    #[test]
    fn tracker_moves_focus_to_single_window() {
        let mut tracker = Tracker::new();
        tracker.apply(&Event::WindowsChanged {
            windows: vec![
                niri_window(1, "code", Some(1), true),
                niri_window(2, "firefox", Some(1), false),
            ],
        });
        assert!(tracker.apply(&Event::WindowFocusChanged { id: Some(2) }));
        let focused: Vec<u64> = tracker
            .all_windows()
            .iter()
            .filter(|window| window.focused)
            .map(|window| window.id)
            .collect();
        assert_eq!(focused, vec![2]);
        assert!(!tracker.apply(&Event::WindowFocusChanged { id: Some(2) }));
    }

    #[test]
    fn tracker_marks_window_urgent() {
        let mut tracker = Tracker::new();
        tracker.apply(&Event::WindowsChanged {
            windows: vec![niri_window(1, "code", Some(1), false)],
        });
        assert!(tracker.apply(&Event::WindowUrgencyChanged {
            id: 1,
            urgent: true,
        }));
        assert!(tracker.all_windows()[0].urgent);
        assert!(!tracker.apply(&Event::WindowUrgencyChanged {
            id: 1,
            urgent: true,
        }));
    }

    #[test]
    fn tracker_ignores_other_outputs_workspace_switch() {
        let mut tracker = Tracker::new();
        tracker.apply(&Event::WorkspacesChanged {
            workspaces: vec![
                niri_workspace(1, "1", true, true),
                niri_workspace(2, "1", true, false),
            ],
        });
        // 非焦点屏切工作区：本屏的胶囊不该跟着变。
        assert!(!tracker.apply(&Event::WorkspaceActivated {
            id: 2,
            focused: false,
        }));
        assert!(tracker.apply(&Event::WorkspaceActivated {
            id: 2,
            focused: true,
        }));
    }

    #[test]
    fn tracker_narrows_to_active_workspace() {
        let mut tracker = Tracker::new();
        tracker.apply(&Event::WindowsChanged {
            windows: vec![
                niri_window(1, "code", Some(1), false),
                niri_window(2, "firefox", Some(2), true),
            ],
        });
        tracker.apply(&Event::WorkspacesChanged {
            workspaces: vec![
                niri_workspace(1, "1", false, false),
                niri_workspace(2, "2", true, true),
            ],
        });
        assert_eq!(tracker.windows().len(), 1);
        assert_eq!(tracker.windows()[0].id, 2);
        assert_eq!(tracker.all_windows().len(), 2);
    }

    #[test]
    fn short_name_prefers_app_id() {
        let window = Window {
            id: 1,
            app_id: "firefox".to_string(),
            title: "Mozilla Firefox".to_string(),
            ..Window::default()
        };
        assert_eq!(window.short_name(), "firefox");
    }

    #[test]
    fn short_name_falls_back_to_title() {
        let window = Window {
            id: 1,
            app_id: String::new(),
            title: "笔记 — 今日待办".to_string(),
            ..Window::default()
        };
        assert_eq!(window.short_name(), "笔记");
    }

    #[test]
    fn short_name_handles_empty() {
        let window = Window {
            id: 1,
            app_id: String::new(),
            title: String::new(),
            ..Window::default()
        };
        assert_eq!(window.short_name(), "窗口");
    }
}
