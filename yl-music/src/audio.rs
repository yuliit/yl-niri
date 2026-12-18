//! 音频输出：把解码好的交错 f32 样本流送进系统的 PipeWire / PulseAudio。
//!
//! 项目坚持零第三方库，因此这里不起音频线程、不绑 `libpipewire`，而是把
//! `pw-cat`（PipeWire 官方命令行）当作播放器：样本以小端 f32 原始 PCM 的
//! 形式从标准输入喂给它，由它负责混音、路由与重采样。没有 PipeWire 的机器
//! 上退回 `paplay`，两者都缺时返回错误，界面照常工作、只是没有声音。
//!
//! 进程只在「正在播放」期间存在：暂停、切歌、跳转都直接结束旧进程再起一个，
//! 这样管道里不会残留旧样本，暂停也能立刻静音。

use std::io::Write;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};

/// 单次写入的最大样本数，避免一次把整首歌塞进管道。
const MAX_FEED_SAMPLES: usize = 16384;

/// 播放输出。同一时刻最多持有一个子进程。
#[derive(Default)]
pub struct Output {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
}

impl Output {
    pub fn new() -> Self {
        Self::default()
    }

    /// 子进程是否还活着（被外部杀掉或自己退出都会变成 false）。
    pub fn active(&mut self) -> bool {
        let Some(child) = self.child.as_mut() else {
            return false;
        };
        matches!(child.try_wait(), Ok(None))
    }

    /// 以给定采样率与声道数起播；已有进程会先被结束。
    ///
    /// 参数按交错 f32 约定，`rate` 与 `channels` 来自 [`crate::wav::Pcm`]。
    pub fn start(&mut self, rate: u32, channels: u16) -> Result<(), String> {
        self.stop();
        let rate = rate.max(1).to_string();
        let channels = channels.max(1).to_string();

        let attempts: [(&str, Vec<String>); 2] = [
            (
                "pw-cat",
                vec![
                    String::from("--playback"),
                    String::from("--raw"),
                    String::from("--format=f32"),
                    format!("--rate={rate}"),
                    format!("--channels={channels}"),
                    String::from("-"),
                ],
            ),
            (
                "paplay",
                vec![
                    String::from("--raw"),
                    String::from("--format=float32le"),
                    format!("--rate={rate}"),
                    format!("--channels={channels}"),
                ],
            ),
        ];

        let mut last_error = String::from("没有可用的音频输出程序");
        for (program, args) in attempts {
            let result = Command::new(program)
                .args(&args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            match result {
                Ok(mut child) => {
                    let stdin = child.stdin.take();
                    self.child = Some(child);
                    self.stdin = stdin;
                    return Ok(());
                }
                Err(error) => {
                    last_error = format!("{program} 启动失败：{error}")
                }
            }
        }
        Err(last_error)
    }

    /// 把整个文件交给系统播放器解码（非 WAV 格式走这条路径）。
    ///
    /// 这类格式不经过本进程，因此不能跳转、也拿不到时长；音量在起播时定下，
    /// 播放中调音量要等下一首生效。
    pub fn play_file(
        &mut self,
        path: &Path,
        volume: f32,
    ) -> Result<(), String> {
        self.stop();
        let file = path.to_string_lossy().to_string();
        let volume = format!("--volume={:.2}", volume.clamp(0.0, 1.0));

        let attempts: [(&str, Vec<String>); 2] = [
            ("pw-play", vec![volume.clone(), file.clone()]),
            ("paplay", vec![file.clone()]),
        ];

        let mut last_error = String::from("没有可用的音频输出程序");
        for (program, args) in attempts {
            match Command::new(program)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(child) => {
                    self.child = Some(child);
                    self.stdin = None;
                    return Ok(());
                }
                Err(error) => {
                    last_error = format!("{program} 启动失败：{error}")
                }
            }
        }
        Err(last_error)
    }

    /// 写入一段交错 f32 样本；写失败视为输出中断，进程会被结束。
    pub fn feed(&mut self, samples: &[f32]) -> Result<(), String> {
        if samples.is_empty() {
            return Ok(());
        }
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(String::from("音频输出未启动"));
        };
        for chunk in samples.chunks(MAX_FEED_SAMPLES) {
            let bytes = pcm_bytes(chunk);
            if let Err(error) = stdin.write_all(&bytes) {
                self.stop();
                return Err(format!("写入音频失败：{error}"));
            }
        }
        Ok(())
    }

    /// 结束输出并回收子进程。
    pub fn stop(&mut self) {
        self.stdin = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 交错 f32 转小端字节流，供管道传输。
fn pcm_bytes(samples: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(samples.len() * 4);
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

/// 起播失败的诊断信息；`run` 的报错路径用它统一措辞。
pub fn describe_error(error: &str) -> String {
    format!("音频输出不可用：{error}。请确认 pipewire 或 pulseaudio 正在运行")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_bytes_are_little_endian_f32() {
        let bytes = pcm_bytes(&[0.5, -0.5]);
        assert_eq!(bytes.len(), 8);
        assert_eq!(bytes[0..4], 0.5f32.to_le_bytes());
        assert_eq!(bytes[4..8], (-0.5f32).to_le_bytes());
    }

    #[test]
    fn inactive_output_rejects_feed() {
        let mut output = Output::new();
        assert!(!output.active());
        assert!(output.feed(&[0.0]).is_err());
        output.stop();
        assert!(!output.active());
    }

    #[test]
    fn empty_feed_is_a_noop() {
        let mut output = Output::new();
        assert!(output.feed(&[]).is_ok());
    }

    #[test]
    fn describe_error_mentions_service() {
        let text = describe_error("pw-cat 启动失败");
        assert!(text.contains("pipewire"));
    }

    #[test]
    fn start_reports_missing_programs() {
        let mut output = Output::new();
        let result = output.start(48_000, 2);
        assert!(result.is_err() || output.active());
        output.stop();
    }
}
