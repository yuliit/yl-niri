//! 音轨播放：`ffmpeg` 把音轨转成 f32 原始样本，`pw-cat` / `paplay` 直接输出。
//!
//! 两条命令用管道首尾相接，中间不经过本进程内存：`ffmpeg` 按实时速度被音频
//! 服务端反压，暂停、跳转、改音量都靠「结束旧链路、按新参数重开」实现，
//! 因此不会有旧样本残留在管道里。

use std::path::Path;
use std::process::{Child, Command, Stdio};

/// 输出采样率；固定 48 kHz，避免依赖服务端重采样。
const RATE: u32 = 48_000;
/// 输出声道数；统一立体声，单声道音轨由 `ffmpeg` 上混。
const CHANNELS: u16 = 2;

/// 一次播放链路：解码端 + 输出端，两个子进程都要回收。
#[derive(Default)]
pub struct Output {
    decoder: Option<Child>,
    player: Option<Child>,
}

impl Output {
    pub fn new() -> Self {
        Self::default()
    }

    /// 从 `start` 秒开始播放音轨，音量在解码端用滤镜定下。
    pub fn play(
        &mut self,
        path: &Path,
        start: f64,
        volume: f64,
    ) -> Result<(), String> {
        self.stop();
        let volume = format!("{:.2}", volume.clamp(0.0, 1.0));
        let rate = RATE.to_string();
        let channels = CHANNELS.to_string();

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
            match spawn_chain(path, start, &volume, program, &args) {
                Ok((decoder, player)) => {
                    self.decoder = Some(decoder);
                    self.player = Some(player);
                    return Ok(());
                }
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    }

    /// 输出端是否还在跑；进程退出即视为音轨放完。
    pub fn active(&mut self) -> bool {
        let Some(player) = self.player.as_mut() else {
            return false;
        };
        matches!(player.try_wait(), Ok(None))
    }

    /// 结束整条链路并回收两个子进程。
    pub fn stop(&mut self) {
        if let Some(mut player) = self.player.take() {
            let _ = player.kill();
            let _ = player.wait();
        }
        if let Some(mut decoder) = self.decoder.take() {
            let _ = decoder.kill();
            let _ = decoder.wait();
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 起一条 `ffmpeg | 输出程序` 的管道；任一端失败都要把另一端清掉。
fn spawn_chain(
    path: &Path,
    start: f64,
    volume: &str,
    program: &str,
    args: &[String],
) -> Result<(Child, Child), String> {
    let filter = format!("volume={volume}");
    let channels = CHANNELS.to_string();
    let rate = RATE.to_string();
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-nostdin"]);
    if start > 0.0 {
        command.arg("-ss").arg(format!("{start:.3}"));
    }
    command
        .arg("-i")
        .arg(path)
        .args(["-vn", "-af"])
        .arg(&filter)
        .arg("-ac")
        .arg(&channels)
        .arg("-ar")
        .arg(&rate)
        .args(["-f", "f32le", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut decoder = command
        .spawn()
        .map_err(|error| format!("ffmpeg 启动失败：{error}"))?;
    let Some(stdout) = decoder.stdout.take() else {
        let _ = decoder.kill();
        let _ = decoder.wait();
        return Err(String::from("ffmpeg 没有输出管道"));
    };

    match Command::new(program)
        .args(args)
        .stdin(Stdio::from(stdout))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(player) => Ok((decoder, player)),
        Err(error) => {
            let _ = decoder.kill();
            let _ = decoder.wait();
            Err(format!("{program} 启动失败：{error}"))
        }
    }
}

/// 起播失败的诊断信息。
pub fn describe_error(error: &str) -> String {
    format!("音频输出不可用：{error}。请确认 pipewire 或 pulseaudio 正在运行")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inactive_output_reports_not_active() {
        let mut output = Output::new();
        assert!(!output.active());
        output.stop();
        assert!(!output.active());
    }

    #[test]
    fn describe_error_mentions_service() {
        let text = describe_error("pw-cat 启动失败");
        assert!(text.contains("pipewire"));
    }

    #[test]
    fn play_missing_file_does_not_panic() {
        let mut output = Output::new();
        let _ = output.play(Path::new("不存在.mp4"), 0.0, 0.8);
        output.stop();
        assert!(!output.active(), "停止后不应再有输出进程");
    }
}
