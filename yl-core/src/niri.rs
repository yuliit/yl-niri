//! niri 控制接口（IPC）的最小封装。
//!
//! niri 把控制通道放在 `$NIRI_SOCKET`：连上去、发一个 JSON 请求、读一行
//! JSON 回复即可。比 `niri msg` 少一次 fork/exec，状态栏每秒采样一次也几乎
//! 没有开销，所以这里直接实现协议而不调用外部命令。
//!
//! 回复形如 `{"Ok": <payload>}` 或 `{"Err": "<原因>"}`，本模块统一拆包，
//! 调用方只面对 `Result`。

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

/// 与 niri 通信时的错误。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// 没有 `NIRI_SOCKET`：说明当前不在 niri 会话里。
    #[error("没有 NIRI_SOCKET 环境变量，当前可能不在 niri 会话里")]
    NoSocket,
    /// 连接或读写失败。
    #[error("连接 niri 失败：{0}")]
    Io(#[from] std::io::Error),
    /// 回复不是合法 JSON。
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

/// `$NIRI_SOCKET` 指向的套接字路径。
pub fn socket_path() -> Option<PathBuf> {
    std::env::var_os("NIRI_SOCKET")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

/// 发送一个请求并拆包回复。
pub fn request(payload: &Value) -> Result<Value, Error> {
    let path = socket_path().ok_or(Error::NoSocket)?;
    let mut stream = UnixStream::connect(path)?;
    stream.set_write_timeout(Some(Duration::from_millis(200)))?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    stream.write_all(payload.to_string().as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    if line.trim().is_empty() {
        return Err(Error::Reply("niri 没有回复".to_string()));
    }
    unwrap_reply(serde_json::from_str(&line)?)
}

/// 把 `{"Ok": …}` / `{"Err": …}` 拆成 `Result`。
fn unwrap_reply(reply: Value) -> Result<Value, Error> {
    match reply {
        Value::Object(mut map) => {
            if let Some(ok) = map.remove("Ok") {
                return Ok(ok);
            }
            if let Some(err) = map.remove("Err") {
                let text = err.as_str().unwrap_or("未知错误").to_string();
                return Err(Error::Reply(text));
            }
            Err(Error::Reply("无法识别的回复".to_string()))
        }
        _ => Err(Error::Reply("无法识别的回复".to_string())),
    }
}

/// 解析 `Windows` 回复里的窗口数组。
fn parse_windows(payload: &Value) -> Vec<Window> {
    let list = payload
        .get("Windows")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    list.iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_u64()?;
            Some(Window {
                id,
                app_id: item
                    .get("app_id")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string(),
                title: item
                    .get("title")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string(),
                workspace_id: item
                    .get("workspace_id")
                    .and_then(|value| value.as_u64()),
                focused: item
                    .get("is_focused")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false),
                urgent: item
                    .get("is_urgent")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false),
            })
        })
        .collect()
}

/// 解析 `Workspaces` 回复里的当前工作区 id。
fn parse_active_workspace(payload: &Value) -> Option<u64> {
    payload
        .get("Workspaces")?
        .as_array()?
        .iter()
        .find(|item| {
            item.get("is_active").and_then(|v| v.as_bool()) == Some(true)
        })
        .and_then(|item| item.get("id"))
        .and_then(|value| value.as_u64())
}

/// 全部窗口，不限工作区。
///
/// 应用栏要给「开了几个窗口」画小圆点，跨工作区的窗口同样算数；状态栏的
/// 窗口胶囊则只关心当前这一屏，用 [`windows`]。
pub fn all_windows() -> Result<Vec<Window>, Error> {
    Ok(parse_windows(&request(&Value::String(
        "Windows".to_string(),
    ))?))
}

/// 当前工作区上的窗口列表。
///
/// 先问 `Workspaces` 找出活动工作区，再按 `workspace_id` 过滤 `Windows`，
/// 这样状态栏只显示「现在这一屏」的窗口，行为接近 Win11 的任务栏。任何
/// 一步失败都退回全部窗口，宁可多显示也不要整块消失。
pub fn windows() -> Result<Vec<Window>, Error> {
    let windows =
        parse_windows(&request(&Value::String("Windows".to_string()))?);
    let active = request(&Value::String("Workspaces".to_string()))
        .ok()
        .and_then(|payload| parse_active_workspace(&payload));
    let Some(active) = active else {
        return Ok(windows);
    };
    let filtered: Vec<Window> = windows
        .iter()
        .filter(|window| window.workspace_id == Some(active))
        .cloned()
        .collect();
    if filtered.is_empty() {
        return Ok(windows);
    }
    Ok(filtered)
}

/// 聚焦指定窗口。
pub fn focus_window(id: u64) -> Result<(), Error> {
    request(&serde_json::json!({ "Action": { "FocusWindow": { "id": id } } }))?;
    Ok(())
}

/// 关闭指定窗口。
///
/// 和 `niri msg action close-window` 只关焦点窗口不同，这里带窗口 ID，
/// 状态栏上右键点哪个胶囊就关哪个，不依赖窗口当前是否在前台。
pub fn close_window(id: u64) -> Result<(), Error> {
    request(&serde_json::json!({ "Action": { "CloseWindow": { "id": id } } }))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwraps_ok_payload() {
        let reply = serde_json::json!({ "Ok": "Handled" });
        assert_eq!(unwrap_reply(reply).unwrap(), serde_json::json!("Handled"));
    }

    #[test]
    fn unwraps_err_payload() {
        let error = unwrap_reply(serde_json::json!({ "Err": "没这个窗口" }))
            .unwrap_err();
        assert_eq!(error.to_string(), "niri 返回错误：没这个窗口");
    }

    #[test]
    fn rejects_unknown_shape() {
        assert!(unwrap_reply(serde_json::json!([1, 2])).is_err());
    }

    #[test]
    fn parses_window_list() {
        let payload = serde_json::json!({
            "Windows": [
                {
                    "id": 2,
                    "title": "paint.rs - yl-niri - Visual Studio Code",
                    "app_id": "code",
                    "workspace_id": 1,
                    "is_focused": true,
                    "is_urgent": false
                },
                {
                    "id": 7,
                    "title": "终端",
                    "app_id": "yl-term",
                    "workspace_id": 2,
                    "is_focused": false,
                    "is_urgent": true
                }
            ]
        });
        let windows = parse_windows(&payload);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].id, 2);
        assert_eq!(windows[0].app_id, "code");
        assert_eq!(windows[0].workspace_id, Some(1));
        assert!(windows[0].focused);
        assert!(windows[1].urgent);
    }

    #[test]
    fn skips_entries_without_id() {
        let payload = serde_json::json!({ "Windows": [{ "title": "坏数据" }, { "id": 3 }] });
        let windows = parse_windows(&payload);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].id, 3);
    }

    #[test]
    fn finds_active_workspace() {
        let payload = serde_json::json!({
            "Workspaces": [
                { "id": 1, "name": "1", "is_active": false },
                { "id": 5, "name": "2", "is_active": true }
            ]
        });
        assert_eq!(parse_active_workspace(&payload), Some(5));
    }

    #[test]
    fn missing_active_workspace_is_none() {
        assert_eq!(parse_active_workspace(&serde_json::json!({})), None);
        assert_eq!(
            parse_active_workspace(&serde_json::json!({ "Workspaces": [] })),
            None
        );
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
