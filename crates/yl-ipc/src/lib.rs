//! `yl-ipc` —— `yl` / `yld` / `yl-bar` / `yl-notify` 之间的消息协议。
//!
//! 协议本体是纯数据，序列化为单行 JSON，因此可以在任何平台上编译与单测。
//! 真正的 Unix Socket 传输放在 [`transport`] 模块并仅对 Unix 平台编译。
//!
//! 设计上每个常驻进程各自监听一个 Socket，`yld` 是唯一的编排者：
//! 配置变化时由 `yld` 向各组件推送 [`ComponentRequest::Reload`]，组件不需要
//! 自己监听配置文件。

use serde::{Deserialize, Serialize};

pub mod transport;

/// 常驻组件标识，决定它监听的 Socket 名称。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Component {
    Bar,
    Dock,
    Notify,
    Panel,
    Term,
    Files,
    Settings,
    Monitor,
    Note,
    Pic,
    Music,
    Video,
    Record,
}

impl Component {
    /// Socket 文件名。
    pub fn socket_name(self) -> &'static str {
        match self {
            Component::Bar => "yl-bar.sock",
            Component::Dock => "yl-dock.sock",
            Component::Notify => "yl-notify.sock",
            Component::Panel => "yl-panel.sock",
            Component::Term => "yl-term.sock",
            Component::Files => "yl-files.sock",
            Component::Settings => "yl-settings.sock",
            Component::Monitor => "yl-monitor.sock",
            Component::Note => "yl-note.sock",
            Component::Pic => "yl-pic.sock",
            Component::Music => "yl-music.sock",
            Component::Video => "yl-video.sock",
            Component::Record => "yl-record.sock",
        }
    }

    /// 进程名（与二进制同名），供 `yl` 拉起与 `pkill` 使用。
    pub fn binary_name(self) -> &'static str {
        match self {
            Component::Bar => "yl-bar",
            Component::Dock => "yl-dock",
            Component::Notify => "yl-notify",
            Component::Panel => "yl-panel",
            Component::Term => "yl-term",
            Component::Files => "yl-files",
            Component::Settings => "yl-settings",
            Component::Monitor => "yl-monitor",
            Component::Note => "yl-note",
            Component::Pic => "yl-pic",
            Component::Music => "yl-music",
            Component::Video => "yl-video",
            Component::Record => "yl-record",
        }
    }

    /// 按需拉起（非常驻）的组件：`yld` 只广播 Reload，不负责保活。
    pub fn is_ondemand(self) -> bool {
        matches!(
            self,
            Component::Panel
                | Component::Term
                | Component::Files
                | Component::Settings
                | Component::Monitor
                | Component::Note
                | Component::Pic
                | Component::Music
                | Component::Video
                | Component::Record
        )
    }

    /// 会读派生配置的组件全集，配置变化时逐个通知它们重读。
    pub const ALL: [Component; 13] = [
        Component::Bar,
        Component::Dock,
        Component::Notify,
        Component::Panel,
        Component::Term,
        Component::Files,
        Component::Settings,
        Component::Monitor,
        Component::Note,
        Component::Pic,
        Component::Music,
        Component::Video,
        Component::Record,
    ];

    /// Socket 绝对路径。
    pub fn socket_path(self) -> std::path::PathBuf {
        yl_core::paths::runtime_dir().join(self.socket_name())
    }
}

/// 配置已变：逐个通知所有组件重读派生配置。
///
/// 单向发送：`Reload` 没有可用的返回值，等应答只会陪着某个卡住的组件等满
/// 读超时——调用方若在守护的请求处理路径上，一卡就是所有 `yl` 命令一起卡。
/// 组件没在运行时忽略错误。
pub fn broadcast_reload() {
    for component in Component::ALL {
        let _ =
            transport::send_component_now(component, &ComponentRequest::Reload);
    }
}

/// 客户端发给 `yld` 的请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Request {
    /// 重新渲染派生配置并热重载全部组件。
    Reload,
    /// 读取守护进程状态。
    Status,
    /// 切换壁纸到指定文件。
    SetWallpaper { path: String },
    /// 切到壁纸目录中的下一张。
    NextWallpaper,
    /// 切换到指定的内置风格壁纸（`aurora` / `dusk` / …）。
    SetBuiltinWallpaper { style: String },
    /// 重新应用当前壁纸（例如分辨率变化后）。
    ReapplyWallpaper,
    /// 开启或关闭夜间色温。
    SetNight { enabled: bool },
    /// 在深色 / 浅色之间切换主题，并重渲染派生配置。
    ToggleTheme,
    /// 设置色温开尔文值。
    SetNightTemp { kelvin: u32 },
    /// 强制刷新剪贴板历史索引。
    RefreshClipboard,
    /// 读取剪贴板历史，最新在前。
    ClipboardHistory { limit: usize },
    /// 把历史里第 `index` 条重新放回剪贴板。
    PasteClipboard { index: usize },
    /// 读取电源状态（含探测到的硬件能力与实际生效的策略）。
    PowerStatus,
    /// 读取当前已连接的显示器列表。
    Outputs,
    /// 让守护进程退出。
    Quit,
}

/// `yld` 的应答。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Response {
    Ok {
        message: String,
    },
    Error {
        message: String,
    },
    Status(Status),
    /// 剪贴板历史条目，按时间倒序（最新在前）。
    Clipboard {
        entries: Vec<String>,
    },
    /// 电源状态。
    Power(yl_core::power::PowerState),
    /// 已连接的显示器。
    Outputs {
        outputs: Vec<yl_core::display::OutputInfo>,
    },
}

/// 守护进程状态快照，供 `yl ipc status` 与 `yl doctor` 展示。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub uptime_secs: u64,
    pub wallpaper: String,
    pub night_enabled: bool,
    pub night_temp: u32,
    pub clipboard_entries: u64,
    pub bar_backend: String,
    pub dark: bool,
}

/// `yld` 主动广播的事件，供未来订阅式客户端使用。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// 配置已重新渲染完成。
    ConfigReloaded,
    /// 主题色板已更新。
    ThemeChanged { dark: bool },
    /// 壁纸已更换。
    WallpaperChanged { path: String },
    /// 通知守护需要重载。
    NotifyReload,
    /// 电源状态变化（盖子、供电来源、充电、电量）。
    PowerChanged { state: yl_core::power::PowerState },
    /// 显示器插拔或模式变化；`changes` 为空表示只是刷新了状态。
    OutputsChanged {
        outputs: Vec<yl_core::display::OutputInfo>,
        changes: Vec<yl_core::display::OutputChange>,
    },
}

/// 浮层锚点：状态栏按点击位置算出，面板据此贴边弹出。
///
/// 横向只记一条「目标中线的屏幕横坐标」：面板把自己的中线对到那条线上，
/// 再按屏幕宽度夹回屏幕内，于是点哪个图标就从哪个图标正下方掉出来——
/// Win11 / macOS / DMS 的状态栏弹出都是这个位置关系。早先记「距右缘」
/// 会让面板从图标右侧往左展开，图标看着像被面板推到左边去了。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anchor {
    /// 被点目标中线的屏幕横坐标（像素）。
    pub center: i32,
    /// 浮层本体上缘距屏幕顶缘的距离（像素）。
    ///
    /// 记的是看得见的那块面板的上缘，不是承载它的 layer 表面的上缘：
    /// 表面比本体大出投影留白，由面板自己减掉，状态栏只需给本体的位置。
    pub top: i32,
    /// 屏幕宽度，面板用它把浮层夹在屏幕内，避免点靠左的图标时溢出。
    pub screen: i32,
}

/// `yld` 发给常驻组件的指令。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComponentRequest {
    /// 重新读取 `generated/` 并重绘。
    Reload,
    /// 连通性探测。
    Ping,
    /// 显示某个视图（仅 `yl-panel` 使用）。
    Show { view: String },
    /// 显示某个视图并锚定到点击位置（仅 `yl-panel` 使用）。
    ///
    /// 与 [`Show`](Self::Show) 的区别只有锚点：`Show` 由合成器居中，
    /// 适合键盘拉起的启动器；托盘面板这类由状态栏点出来的浮层要贴着
    /// 被点的图标弹出，才符合「点哪儿出哪儿」的直觉。
    ShowAnchored { view: String, anchor: Anchor },
    /// 抽屉的附着状态：`yl-panel` 展开 / 收起时发给 `yl-bar`。
    ///
    /// 面板是独立进程，状态栏看不到它的抽屉动画；靠这条消息，状态栏才能
    /// 在面板展开期间把被挂载的那块岛屿收成实心，收起后再放回玻璃。
    /// `anchor` 是面板的贴靠点，状态栏按它认出来是哪一块岛屿被挂上了。
    Attach {
        attached: bool,
        anchor: Option<Anchor>,
    },
    /// 关闭界面。
    Hide,
    /// 退出进程。
    Quit,
}

/// 常驻组件的应答。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComponentResponse {
    Ok,
    Pong,
    Error { message: String },
}

/// 协议错误。
#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("JSON 编解码失败：{0}")]
    Json(#[from] serde_json::Error),
    #[error("传输层失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("守护进程未运行：{0}")]
    NotRunning(String),
    #[error("已有实例在监听：{0}")]
    AlreadyRunning(String),
}

/// 请求编码成单行 JSON。
pub fn encode_request(request: &Request) -> Result<String, IpcError> {
    Ok(serde_json::to_string(request)?)
}

/// 从单行 JSON 解码请求。
pub fn decode_request(line: &str) -> Result<Request, IpcError> {
    Ok(serde_json::from_str(line)?)
}

/// 应答编码成单行 JSON。
pub fn encode_response(response: &Response) -> Result<String, IpcError> {
    Ok(serde_json::to_string(response)?)
}

/// 从单行 JSON 解码应答。
pub fn decode_response(line: &str) -> Result<Response, IpcError> {
    Ok(serde_json::from_str(line)?)
}

/// 事件编码成单行 JSON。
pub fn encode_event(event: &Event) -> Result<String, IpcError> {
    Ok(serde_json::to_string(event)?)
}

/// 从单行 JSON 解码事件。
pub fn decode_event(line: &str) -> Result<Event, IpcError> {
    Ok(serde_json::from_str(line)?)
}

/// 组件指令编码成单行 JSON。
pub fn encode_component_request(
    request: &ComponentRequest,
) -> Result<String, IpcError> {
    Ok(serde_json::to_string(request)?)
}

/// 从单行 JSON 解码组件指令。
pub fn decode_component_request(
    line: &str,
) -> Result<ComponentRequest, IpcError> {
    Ok(serde_json::from_str(line)?)
}

/// 组件应答编码成单行 JSON。
pub fn encode_component_response(
    response: &ComponentResponse,
) -> Result<String, IpcError> {
    Ok(serde_json::to_string(response)?)
}

/// 从单行 JSON 解码组件应答。
pub fn decode_component_response(
    line: &str,
) -> Result<ComponentResponse, IpcError> {
    Ok(serde_json::from_str(line)?)
}

/// `yld` 监听的 Socket 路径。
pub fn yld_socket_path() -> std::path::PathBuf {
    yl_core::paths::runtime_dir().join("yld.sock")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip() {
        let samples = [
            Request::Reload,
            Request::Status,
            Request::SetWallpaper {
                path: "/tmp/a.png".into(),
            },
            Request::SetNightTemp { kelvin: 4200 },
            Request::ToggleTheme,
            Request::RefreshClipboard,
            Request::ClipboardHistory { limit: 20 },
            Request::PasteClipboard { index: 3 },
            Request::PowerStatus,
            Request::Outputs,
            Request::Quit,
        ];
        for sample in samples {
            let line = encode_request(&sample).unwrap();
            assert!(!line.contains('\n'));
            assert_eq!(decode_request(&line).unwrap(), sample);
        }
    }

    #[test]
    fn response_roundtrip() {
        let status = Status {
            version: "0.1.0".into(),
            uptime_secs: 42,
            wallpaper: "/tmp/w.png".into(),
            night_enabled: true,
            night_temp: 4200,
            clipboard_entries: 7,
            bar_backend: "yl-bar".into(),
            dark: true,
        };
        let response = Response::Status(status.clone());
        let line = encode_response(&response).unwrap();
        match decode_response(&line).unwrap() {
            Response::Status(decoded) => assert_eq!(decoded, status),
            other => panic!("unexpected: {other:?}"),
        }

        let response = Response::Clipboard {
            entries: vec!["第一行".into(), "second".into()],
        };
        let line = encode_response(&response).unwrap();
        assert_eq!(decode_response(&line).unwrap(), response);
    }

    #[test]
    fn component_roundtrip() {
        let request = ComponentRequest::Show {
            view: "launcher".into(),
        };
        let line = encode_component_request(&request).unwrap();
        assert_eq!(decode_component_request(&line).unwrap(), request);

        let request = ComponentRequest::ShowAnchored {
            view: "quick".into(),
            anchor: Anchor {
                center: 960,
                top: 52,
                screen: 1920,
            },
        };
        let line = encode_component_request(&request).unwrap();
        assert_eq!(decode_component_request(&line).unwrap(), request);

        let response = ComponentResponse::Error {
            message: "no window".into(),
        };
        let line = encode_component_response(&response).unwrap();
        assert_eq!(decode_component_response(&line).unwrap(), response);
    }

    #[test]
    fn event_roundtrip() {
        let event = Event::ThemeChanged { dark: false };
        let line = encode_event(&event).unwrap();
        assert_eq!(decode_event(&line).unwrap(), event);
    }

    #[test]
    fn power_and_output_payloads_roundtrip() {
        let state = yl_core::power::PowerState::assemble(
            &yl_core::config::Power::default(),
            &yl_core::power::Capabilities {
                battery: true,
                lid: true,
                ..yl_core::power::Capabilities::default()
            },
            yl_core::power::Snapshot {
                on_battery: true,
                percent: 42,
                charging: false,
                lid_closed: false,
                external_output: true,
            },
        );
        let line = encode_response(&Response::Power(state.clone())).unwrap();
        assert_eq!(decode_response(&line).unwrap(), Response::Power(state));

        let info = yl_core::display::OutputInfo {
            name: "DP-1".into(),
            current_mode: Some(yl_core::display::Mode::new(
                2560, 1440, 165_000,
            )),
            scale: 1.0,
            ..yl_core::display::OutputInfo::default()
        };
        let event = Event::OutputsChanged {
            outputs: vec![info.clone()],
            changes: vec![yl_core::display::OutputChange::Added {
                name: "DP-1".into(),
            }],
        };
        let line = encode_event(&event).unwrap();
        assert!(!line.contains('\n'), "事件必须是单行 JSON");
        assert_eq!(decode_event(&line).unwrap(), event);

        let line = encode_response(&Response::Outputs {
            outputs: vec![info],
        })
        .unwrap();
        assert!(decode_response(&line).is_ok());
    }

    #[test]
    fn tag_field_is_snake_case() {
        let line = encode_request(&Request::NextWallpaper).unwrap();
        assert_eq!(line, r#"{"kind":"next_wallpaper"}"#);
    }

    #[test]
    fn unknown_payload_is_an_error() {
        assert!(decode_request("{\"kind\":\"nope\"}").is_err());
        assert!(decode_request("not json").is_err());
    }

    #[test]
    fn socket_names_are_distinct() {
        let names = [
            Component::Bar.socket_name(),
            Component::Dock.socket_name(),
            Component::Notify.socket_name(),
            Component::Panel.socket_name(),
            Component::Term.socket_name(),
            Component::Files.socket_name(),
            Component::Settings.socket_name(),
            Component::Monitor.socket_name(),
            Component::Note.socket_name(),
            Component::Pic.socket_name(),
            Component::Music.socket_name(),
            Component::Video.socket_name(),
            Component::Record.socket_name(),
        ];
        let mut dedup = names.to_vec();
        dedup.sort();
        dedup.dedup();
        assert_eq!(dedup.len(), 13);
    }

    #[test]
    fn ondemand_components_are_not_resident() {
        assert!(!Component::Bar.is_ondemand());
        assert!(!Component::Dock.is_ondemand());
        assert!(!Component::Notify.is_ondemand());
        assert!(Component::Files.is_ondemand());
        assert_eq!(Component::Files.binary_name(), "yl-files");
        assert!(Component::Monitor.is_ondemand());
        assert_eq!(Component::Monitor.binary_name(), "yl-monitor");
    }
}
