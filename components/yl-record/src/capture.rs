//! 采集层：默认走自研的 [`crate::native`] 后端，`wf-recorder` 仅作兼容后备。
//!
//! 两个后端的差异只体现在「谁去抓屏」：
//!
//! - `YlRecord`（默认）：自己连合成器用 `zwlr_screencopy_v1` 抓帧，原始帧送进
//!   系统 `ffmpeg` 编码，不需要任何外部录屏工具；
//! - `WfRecorder`：把 `wf-recorder` 当子进程用，停止时发 `SIGINT` 让容器正常
//!   收尾（直接 `kill()` 是 `SIGKILL`，会留下坏文件），暂停 / 继续用
//!   `SIGSTOP` / `SIGCONT`。
//!
//! 上层只看到 [`Capture`] 这一组方法，不关心当前是哪个后端。

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

use yl_core::config::{RecordBackend, RecordFormat};

use crate::native::Native;

/// 收尾等待上限：超过就强杀，避免界面卡死。
const STOP_TIMEOUT: Duration = Duration::from_millis(2_000);
/// 轮询间隔。
const POLL: Duration = Duration::from_millis(50);

/// 兼容后端对应的可执行文件。
fn binary(backend: RecordBackend) -> &'static str {
    match backend {
        // 自研后端只需要编码器，不需要录屏工具。
        RecordBackend::YlRecord => "ffmpeg",
        RecordBackend::WfRecorder => "wf-recorder",
    }
}

/// 容器对应的编码器；仅 `wf-recorder` 后端用得到。
fn codec(format: RecordFormat) -> &'static str {
    match format {
        RecordFormat::Mp4 => "libx264",
        RecordFormat::Webm => "libvpx-vp9",
    }
}

/// 后端依赖的可执行文件是否已安装。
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
        .map(|output| {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        })
        .unwrap_or_default()
}

/// 正在运行的采集后端。
enum Inner {
    /// 自研抓帧线程 + `ffmpeg` 管道。
    Native(Native),
    /// `wf-recorder` 子进程。
    Process(Child),
}

/// 正在运行的采集。
#[derive(Default)]
pub struct Capture {
    inner: Option<Inner>,
}

impl Capture {
    pub fn new() -> Self {
        Self::default()
    }

    /// 采集是否还活着；顺手回收已经退出的子进程。
    pub fn active(&mut self) -> bool {
        let Some(inner) = self.inner.as_mut() else {
            return false;
        };
        match inner {
            // 线程可能已经结束但还留着原因，等上层取完错误再由 `stop()` 回收。
            Inner::Native(native) => native.active(),
            Inner::Process(child) => match child.try_wait() {
                Ok(None) => true,
                Ok(Some(_)) => {
                    self.inner = None;
                    false
                }
                Err(_) => false,
            },
        }
    }

    /// 采集失败时的原因（目前只有自研后端会给出细节）。
    pub fn error(&self) -> Option<String> {
        match self.inner.as_ref() {
            Some(Inner::Native(native)) => native.error(),
            _ => None,
        }
    }

    /// 轮询启动握手：`Some(Ok)` 表示采集真的在跑，`Some(Err)` 是失败原因。
    ///
    /// 采集是异步起来的，上层必须靠这个轮询而不是靠 [`Self::start`] 的返回值
    /// 判断「已经录上了」——否则启动失败会静默变成「界面显示在录、其实没录」。
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        match self.inner.as_mut() {
            Some(Inner::Native(native)) => native.poll_boot(),
            _ => None,
        }
    }

    /// 采集是否已经完成启动握手。
    pub fn booted(&self) -> bool {
        match self.inner.as_ref() {
            Some(Inner::Native(native)) => native.booted(),
            // `wf-recorder` 子进程拉起即视为已启动。
            Some(Inner::Process(_)) => true,
            None => false,
        }
    }

    /// 起采集；失败时返回可直接展示的错误。
    ///
    /// `bitrate` 暂时只保留语义：两个后端都没有直接的码率开关，质量由编码器
    /// 的 `-crf` 决定。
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
        if self.inner.is_some() {
            return Err(String::from("采集已在运行"));
        }
        let _ = bitrate;
        match backend {
            RecordBackend::YlRecord => {
                let native = Native::start(path, format, fps, audio, mic)?;
                self.inner = Some(Inner::Native(native));
            }
            RecordBackend::WfRecorder => {
                let child = spawn_recorder(path, format, fps, audio, mic)?;
                self.inner = Some(Inner::Process(child));
            }
        }
        Ok(())
    }

    /// 停止并等待收尾；返回是否真的停掉了一个采集。
    pub fn stop(&mut self) -> bool {
        let Some(inner) = self.inner.take() else {
            return false;
        };
        match inner {
            Inner::Native(mut native) => {
                native.stop();
                true
            }
            Inner::Process(mut child) => {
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
        }
    }

    /// 暂停采集。
    pub fn suspend(&mut self) -> bool {
        match self.inner.as_mut() {
            Some(Inner::Native(native)) => native.suspend(),
            Some(Inner::Process(child)) => signal(child, "STOP"),
            None => false,
        }
    }

    /// 继续采集。
    pub fn resume(&mut self) -> bool {
        match self.inner.as_mut() {
            Some(Inner::Native(native)) => native.resume(),
            Some(Inner::Process(child)) => signal(child, "CONT"),
            None => false,
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 兼容后端：把 `wf-recorder` 拉起来。
fn spawn_recorder(
    path: &Path,
    format: RecordFormat,
    fps: u32,
    audio: bool,
    mic: bool,
) -> Result<Child, String> {
    let mut command = Command::new(binary(RecordBackend::WfRecorder));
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
    command.spawn().map_err(|error| {
        format!("启动 wf-recorder 失败：{error}（可改用默认后端 yl-record）")
    })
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
    fn default_backend_needs_ffmpeg_not_a_recorder() {
        assert_eq!(binary(RecordBackend::YlRecord), "ffmpeg");
        assert_eq!(binary(RecordBackend::WfRecorder), "wf-recorder");
    }

    #[test]
    fn idle_capture_is_not_active() {
        let mut capture = Capture::new();
        assert!(!capture.active());
        assert!(!capture.stop());
        assert!(capture.error().is_none());
    }
}
