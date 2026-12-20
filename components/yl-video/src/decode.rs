//! 视频解码：用 `ffmpeg` 子进程输出 RGBA 原始帧。
//!
//! 不引第三方解码库：`ffmpeg -f rawvideo -pix_fmt rgba` 把每一帧写成定长字节块，
//! 后台线程按块读出来塞进容量很小的通道，界面线程再按播放时钟取帧。这样
//! 解码快于实时也不会无限堆积，慢于实时则自然降帧。
//!
//! 探测走 `ffprobe`，同样只用命令行，解析 `key=value` 行，不依赖 JSON 库。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::JoinHandle;

use crate::frame::VideoFrame;

/// 通道容量：解码线程最多领先两帧。
const QUEUE_DEPTH: usize = 2;

/// 媒体探测结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MediaInfo {
    pub width: u32,
    pub height: u32,
    /// 总时长（秒）；探测不到时为 0.0。
    pub duration: f64,
    /// 源帧率；探测不到时按 25。
    pub fps: f64,
}

impl MediaInfo {
    pub fn aspect(&self) -> f32 {
        self.width as f32 / self.height.max(1) as f32
    }
}

/// 用 `ffprobe` 读取首个视频流的分辨率、帧率与容器时长。
pub fn probe(path: &Path) -> Result<MediaInfo, String> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,r_frame_rate:format=duration",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("ffprobe 启动失败：{error}"))?;

    if !output.status.success() {
        return Err(format!("无法识别 {}", path.display()));
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut width = 0u32;
    let mut height = 0u32;
    let mut duration: f64 = 0.0;
    let mut fps = 0.0;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "width" => width = value.trim().parse().unwrap_or(0),
            "height" => height = value.trim().parse().unwrap_or(0),
            "duration" => duration = value.trim().parse().unwrap_or(0.0),
            "r_frame_rate" => fps = parse_rate(value.trim()).unwrap_or(0.0),
            _ => {}
        }
    }

    if width == 0 || height == 0 {
        return Err(format!("{} 没有视频流", path.display()));
    }
    Ok(MediaInfo {
        width,
        height,
        duration: duration.max(0.0),
        fps: if fps > 0.0 {
            fps.clamp(1.0, 240.0)
        } else {
            25.0
        },
    })
}

/// `30000/1001` 这类分数帧率转成浮点；普通小数也能解析。
fn parse_rate(text: &str) -> Option<f64> {
    match text.split_once('/') {
        Some((num, den)) => {
            let num: f64 = num.trim().parse().ok()?;
            let den: f64 = den.trim().parse().ok()?;
            if den == 0.0 {
                None
            } else {
                Some(num / den)
            }
        }
        None => text.trim().parse().ok(),
    }
}

/// 正在跑的解码流。丢弃即停：线程会在下一次发送失败时自行结束子进程。
pub struct Decoder {
    rx: Receiver<VideoFrame>,
    stop: Arc<AtomicBool>,
    /// 已收到但还没到播放位置的下一帧。
    pending: Option<(u64, VideoFrame)>,
    next: u64,
    eof: bool,
    _thread: JoinHandle<()>,
}

impl Decoder {
    /// 从 `start` 秒开始，把画面缩放到 `width × height` 输出。
    pub fn spawn(
        path: &Path,
        start: f64,
        width: u32,
        height: u32,
        hardware: bool,
    ) -> Result<Self, String> {
        let width = width.max(2);
        let height = height.max(2);
        let (tx, rx) = sync_channel::<VideoFrame>(QUEUE_DEPTH);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let path: PathBuf = path.to_path_buf();
        let frame_bytes = width as usize * height as usize * 4;

        let thread = std::thread::spawn(move || {
            let Ok(mut child) =
                spawn_ffmpeg(&path, start, width, height, hardware)
            else {
                return;
            };
            let Some(mut stdout) = child.stdout.take() else {
                let _ = child.kill();
                let _ = child.wait();
                return;
            };
            let mut buffer = vec![0u8; frame_bytes];
            loop {
                if flag.load(Ordering::Relaxed) {
                    break;
                }
                if stdout.read_exact(&mut buffer).is_err() {
                    break;
                }
                let Some(frame) =
                    VideoFrame::new(width, height, buffer.clone())
                else {
                    break;
                };
                if tx.send(frame).is_err() {
                    break;
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        });

        Ok(Self {
            rx,
            stop,
            pending: None,
            next: 0,
            eof: false,
            _thread: thread,
        })
    }

    /// 取「第 `target` 帧」：落后时丢帧，超前时留到下一次。
    pub fn poll(&mut self, target: u64) -> Option<VideoFrame> {
        loop {
            let need_more = match &self.pending {
                Some((index, _)) => *index < target,
                None => true,
            };
            if !need_more {
                break;
            }
            match self.rx.try_recv() {
                Ok(frame) => {
                    self.pending = Some((self.next, frame));
                    self.next += 1;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.eof = true;
                    break;
                }
            }
        }
        match self.pending.take() {
            Some((index, frame)) if index <= target => Some(frame),
            Some(pair) => {
                self.pending = Some(pair);
                None
            }
            None => None,
        }
    }

    /// 解码流是否已经结束（片尾或进程退出）。
    pub fn finished(&self) -> bool {
        self.eof && self.pending.is_none()
    }

    /// 立即请求停止（线程仍可能在一次读取里短暂停留）。
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn_ffmpeg(
    path: &Path,
    start: f64,
    width: u32,
    height: u32,
    hardware: bool,
) -> Result<Child, String> {
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-nostdin"]);
    if hardware {
        command.args(["-hwaccel", "auto"]);
    }
    if start > 0.0 {
        command.arg("-ss").arg(format!("{start:.3}"));
    }
    command
        .arg("-i")
        .arg(path)
        .arg("-vf")
        .arg(format!("scale={width}:{height}:flags=bilinear"))
        .args(["-pix_fmt", "rgba", "-f", "rawvideo", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("ffmpeg 启动失败：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_fraction_rates() {
        assert_eq!(parse_rate("25/1"), Some(25.0));
        assert!((parse_rate("30000/1001").unwrap() - 29.97).abs() < 0.01);
        assert_eq!(parse_rate("24"), Some(24.0));
        assert_eq!(parse_rate("0/0"), None);
        assert_eq!(parse_rate("nope"), None);
    }

    #[test]
    fn missing_file_reports_error() {
        let result = probe(Path::new("不存在.mp4"));
        assert!(result.is_err());
    }

    #[test]
    fn media_aspect_is_width_over_height() {
        let info = MediaInfo {
            width: 1920,
            height: 1080,
            duration: 60.0,
            fps: 24.0,
        };
        assert!((info.aspect() - 16.0 / 9.0).abs() < 1e-3);
    }

    #[test]
    fn decoder_poll_respects_target() {
        let (tx, rx) = sync_channel::<VideoFrame>(4);
        for _ in 0..4 {
            let _ = tx.send(VideoFrame::black(2, 2));
        }
        drop(tx);
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn(|| {});
        let mut decoder = Decoder {
            rx,
            stop,
            pending: None,
            next: 0,
            eof: false,
            _thread: thread,
        };
        assert!(decoder.poll(0).is_some());
        assert!(decoder.poll(0).is_none(), "第 0 帧只交付一次");
        let frame = decoder.poll(3);
        assert!(frame.is_some(), "落后时直接跳到目标帧");
    }
}
