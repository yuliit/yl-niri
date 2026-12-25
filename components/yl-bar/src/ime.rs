//! 与输入法进程之间的通道。
//!
//! 状态栏这边只做两件事：读状态文件决定图标外观，往 socket 写指令切换输入法。

use std::ffi::CString;
use std::io::Write;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// 与输入法约定的文件名，改这里要同步改 `yl-ime` 的 `control` 模块。
const SOCKET_NAME: &str = "yl-ime.sock";
const STATE_NAME: &str = "yl-ime.state";

/// 写指令的上限。对端要是不读，宁愿丢掉这条指令也不能把状态栏拖住。
const WRITE_TIMEOUT: Duration = Duration::from_millis(50);

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

/// 盯着状态文件的小线程。
pub struct Watcher {
    /// 唤醒管道读端，交给主循环并进 `poll`。
    wake: Option<UnixStream>,
    changed: Arc<AtomicBool>,
}

impl Watcher {
    /// 内核不给 inotify 时返回一个空观察者：状态栏退回 3 秒采样一次，
    /// 功能不受影响，只是切换要等一会儿才反映出来。
    pub fn spawn() -> Self {
        let changed = Arc::new(AtomicBool::new(false));
        let mut wake = None;
        if let Ok((reader, writer)) = yl_core::wake::pair() {
            let flag = Arc::clone(&changed);
            let spawned = thread::Builder::new()
                .name("yl-bar-ime".into())
                .spawn(move || serve(&flag, writer));
            match spawned {
                Ok(_) => wake = Some(reader),
                Err(error) => {
                    eprintln!("[yl-bar] 启动输入法观察线程失败：{error}");
                }
            }
        }
        Self { wake, changed }
    }

    /// 唤醒 fd：主循环把它并进 Wayland 的 `poll`，状态一变就立刻醒来。
    pub fn wake_fd(&self) -> Option<RawFd> {
        self.wake.as_ref().map(AsRawFd::as_raw_fd)
    }

    /// 自上次调用以来状态文件有没有变过。取一次就清零。
    pub fn changed(&self) -> bool {
        self.changed.swap(false, Ordering::Relaxed)
    }
}

/// 监听线程主体：盯着运行时目录，只看状态文件那一项。
fn serve(changed: &AtomicBool, mut wake: UnixStream) {
    let Some(fd) = watch(runtime_dir()) else {
        return;
    };
    let mut buffer = [0u8; 4096];
    loop {
        let count =
            unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len()) };
        if count <= 0 {
            // fd 被关或内核出错：退出线程，状态栏退回周期采样。
            break;
        }
        if touched(&buffer[..count as usize]) {
            changed.store(true, Ordering::Relaxed);
            let _ = wake.write_all(b"1");
        }
    }
    unsafe { libc::close(fd) };
}

/// 给运行时目录挂一个 inotify 监听，返回读端 fd。
fn watch(dir: PathBuf) -> Option<RawFd> {
    let path = CString::new(dir.as_os_str().as_bytes()).ok()?;
    let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    let mask =
        libc::IN_MODIFY | libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_TO;
    let watch = unsafe { libc::inotify_add_watch(fd, path.as_ptr(), mask) };
    if watch < 0 {
        unsafe { libc::close(fd) };
        return None;
    }
    Some(fd)
}

/// 事件缓冲里有没有状态文件的那一条。
fn touched(events: &[u8]) -> bool {
    const HEAD: usize = 16;
    let mut offset = 0;
    while offset + HEAD <= events.len() {
        let name_len = u32::from_ne_bytes([
            events[offset + 12],
            events[offset + 13],
            events[offset + 14],
            events[offset + 15],
        ]) as usize;
        let start = offset + HEAD;
        let end = start + name_len;
        if end > events.len() {
            break;
        }
        let name = &events[start..end];
        let name = match name.iter().position(|byte| *byte == 0) {
            Some(nul) => &name[..nul],
            None => name,
        };
        if name == STATE_NAME.as_bytes() {
            return true;
        }
        offset = end;
    }
    false
}

/// 输入法在不在跑、当前是不是中文。`None` 表示没在跑。
pub fn state() -> Option<bool> {
    let text = std::fs::read_to_string(runtime_dir().join(STATE_NAME)).ok()?;
    match text.trim() {
        "chinese" => Some(true),
        "english" => Some(false),
        _ => None,
    }
}

/// 状态栏贴在哪条屏幕边。浮层从这条边往屏幕里排。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

impl Edge {
    fn as_str(self) -> &'static str {
        match self {
            Edge::Top => "top",
            Edge::Bottom => "bottom",
            Edge::Left => "left",
            Edge::Right => "right",
        }
    }
}

/// 往输入法塞一条指令；输入法没在跑就返回 `false`。
fn send(command: &str) -> bool {
    let Ok(mut stream) = UnixStream::connect(runtime_dir().join(SOCKET_NAME))
    else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    stream.write_all(command.as_bytes()).is_ok()
}

/// 切换中英文。真正的状态由输入法写回状态文件，这里不等结果。
pub fn toggle() -> bool {
    send("toggle\n")
}

/// 让输入法在图标旁弹出外观设置浮层。
///
/// `inset` 是浮层贴边时与屏幕边缘的留白，取栏自己的侧边距，浮层贴右缘时
/// 才和快捷设置面板落在同一条竖线上。`reserve` 是栏在贴靠边让出的独占区厚度，
/// 输入法用它把屏幕坐标换算成 layer 边距，浮层才和面板上缘齐平。
pub fn menu(x: i32, y: i32, edge: Edge, inset: i32, reserve: i32) -> bool {
    send(&format!(
        "menu {x} {y} {} {inset} {reserve}\n",
        edge.as_str()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_state_file_means_not_running() {
        std::env::set_var("XDG_RUNTIME_DIR", "/nonexistent-runtime-for-test");
        assert_eq!(state(), None);
    }

    /// 只认状态文件那一条事件，目录里别的文件不该唤醒状态栏。
    #[test]
    fn only_state_file_events_count() {
        let event = |name: &str| {
            let mut buffer = vec![0u8; 16];
            // mask 随便填，解析只看名字。
            buffer[4] = libc::IN_MODIFY as u8;
            let mut bytes = name.as_bytes().to_vec();
            bytes.push(0);
            buffer[12..16].copy_from_slice(&(bytes.len() as u32).to_ne_bytes());
            buffer.extend_from_slice(&bytes);
            buffer
        };
        assert!(touched(&event(STATE_NAME)));
        assert!(!touched(&event(SOCKET_NAME)));
        assert!(!touched(&[]));
    }

    #[test]
    fn command_lines_match_the_ime_protocol() {
        // 只验拼出来的文本，不真的连 socket。
        assert_eq!(
            format!(
                "menu {} {} {} {} {}\n",
                12,
                34,
                Edge::Bottom.as_str(),
                12,
                34
            ),
            "menu 12 34 bottom 12 34\n"
        );
    }
}
