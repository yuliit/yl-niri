//! 采集层：把 `wf-recorder` 当作唯一后端。
//!
//! 不引第三方 crate：进程用 `std::process` 起，信号用系统 `kill` 命令发。
//! 停止时发 `SIGINT` 让容器正常收尾（直接 `kill()` 是 `SIGKILL`，会留下坏文件），
//! 暂停 / 继续用 `SIGSTOP` / `SIGCONT`。
//!
//! `show_cursor` 与麦克风设备暂时无法透传给 `wf-recorder`，等原生采集后端落地后
//! 再补齐；当前麦克风与系统音频共用 `-a` 的默认设备。

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

use yl_core::config::{RecordBackend, RecordFormat};

/// 收尾等待上限：超过就强杀，避免界面卡死。
const STOP_TIMEOUT: Duration = Duration::from_millis(2_000);
/// 轮询间隔。
const POLL: Duration = Duration::from_millis(50);

/// 后端对应的可执行文件。
fn binary(backend: RecordBackend) -> &'static str {
    match backend {
        // 原生后端尚未实现，先统一落到 wf-recorder。
        RecordBackend::YlRecord | RecordBackend::WfRecorder => "wf-recorder",
    }
}

/// 容器对应的编码器。
fn codec(format: RecordFormat) -> &'static str {
    match format {
        RecordFormat::Mp4 => "libx264",
        RecordFormat::Webm => "libvpx-vp9",
    }
}

/// 后端是否已安装。
pub fn available(backend: RecordBackend) -> bool {
    let probe = format!("command -v {}", binary(backend));
    Command::new("sh")
        .args(["-c", probe.as_str()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// 用系统 `date` 取本地时间戳，失败时回退到空串（[`crate::naming`] 会兜底）。
pub fn stamp() -> String {
    Command::new("date")
        .arg("+%Y-%m-%d_%H-%M-%S")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .unwrap_or_default()
}

/// 正在运行的采集进程。
#[derive(Debug, Default)]
pub struct Capture {
    child: Option<Child>,
}

impl Capture {
    pub fn new() -> Self {
        Self::default()
    }

    /// 采集进程是否还活着；顺手回收已经退出的子进程。
    pub fn active(&mut self) -> bool {
        let Some(child) = self.child.as_mut() else {
            return false;
        };
        match child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) => {
                self.child = None;
                false
            }
            Err(_) => false,
        }
    }

    /// 起采集进程；失败时返回可直接展示的错误。
    ///
    /// `bitrate` 暂时只保留语义：`wf-recorder` 没有码率开关，由编码器默认质量决定，
    /// 等原生采集后端落地后再真正生效。
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        path: &Path,
        backend: RecordBackend,
        format: RecordFormat,
        fps: u32,
        bitrate: u32,
        audio: bool,
        mic: bool,
    ) -> Result<(), String> {
        if self.child.is_some() {
            return Err(String::from("采集进程已在运行"));
        }
        let _ = bitrate;
        let mut command = Command::new(binary(backend));
        command
            .arg("-f")
            .arg(path)
            .arg("-r")
            .arg(fps.to_string())
            .args(["-c", codec(format)])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if audio || mic {
            command.arg("-a");
        }
        let child = command
            .spawn()
            .map_err(|error| format!("启动 {} 失败：{error}", binary(backend)))?;
        self.child = Some(child);
        Ok(())
    }

    /// 停止并等待收尾；返回是否真的停掉了一个进程。
    pub fn stop(&mut self) -> bool {
        let Some(mut child) = self.child.take() else {
            return false;
        };
        if signal(&child, "INT") {
            let mut waited = Duration::ZERO;
            while waited < STOP_TIMEOUT {
                match child.try_wait() {
                    Ok(Some(_)) => return true,
                    Ok(None) => {}
                    Err(_) => break,
                }
                sleep(POLL);
                waited += POLL;
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        true
    }

    /// 暂停采集。
    pub fn suspend(&mut self) -> bool {
        self.child
            .as_ref()
            .map(|child| signal(child, "STOP"))
            .unwrap_or(false)
    }

    /// 继续采集。
    pub fn resume(&mut self) -> bool {
        self.child
            .as_ref()
            .map(|child| signal(child, "CONT"))
            .unwrap_or(false)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop();
    }
}

fn signal(child: &Child, name: &str) -> bool {
    Command::new("kill")
        .arg(format!("-{name}"))
        .arg(child.id().to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mp4_uses_x264_and_webm_uses_vp9() {
        assert_eq!(codec(RecordFormat::Mp4), "libx264");
        assert_eq!(codec(RecordFormat::Webm), "libvpx-vp9");
    }

    #[test]
    fn both_backends_point_to_wf_recorder() {
        assert_eq!(binary(RecordBackend::YlRecord), "wf-recorder");
        assert_eq!(binary(RecordBackend::WfRecorder), "wf-recorder");
    }

    #[test]
    fn idle_capture_is_not_active() {
        let mut capture = Capture::new();
        assert!(!capture.active());
        assert!(!capture.stop());
    }
}