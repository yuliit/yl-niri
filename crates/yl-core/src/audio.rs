//! 默认音频设备的读取与调节。
//!
//! 状态栏的音量图标与快捷设置的音量行读的是同一份状态、调的是同一个接口，
//! 所以读写逻辑放在 `yl-core` 共享：两边各写一份 `wpctl` 调用，迟早会出现
//! 「图标显示 40%、面板显示 45%」这种自相矛盾。
//!
//! 这里只做「问一句、改一下」，不维护缓存：`wpctl` 每次调用都要起进程再
//! 连 PipeWire socket，实测 20–23ms（不是注释里曾经写的 3ms）。这个量级
//! 已经超过一帧，所以调用方不能把它摆在输入→绘制的路径上：拖滑块那种每帧
//! 都要改值的场景必须改成后台写入、只保留最新值。

use std::process::Command;
use std::time::Duration;

use crate::proc;

/// 一次 `wpctl` 调用的上限。
///
/// 正常只要几毫秒，但音频服务卡住时 `wpctl` 会一直等 socket 回应。状态栏与
/// 面板都在自己的主循环里读它，卡一次就等于整个界面卡死，所以必须限时。
const TIMEOUT: Duration = Duration::from_secs(2);

/// 默认输出设备。
pub const SINK: &str = "@DEFAULT_AUDIO_SINK@";

/// 默认输入设备。
pub const SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";

/// 一个设备的音量与静音状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Device {
    /// 是否读到了值；`false` 时说明没有音频服务，界面按不可用画。
    pub available: bool,
    /// 百分比 0..=100。
    pub percent: u8,
    /// 是否静音。
    pub muted: bool,
}

impl Device {
    /// 读不到设备时的占位值。
    pub const MISSING: Device = Device {
        available: false,
        percent: 0,
        muted: false,
    };

    /// 画图标用的 0..1 音量。
    pub fn level(self) -> f32 {
        f32::from(self.percent) / 100.0
    }
}

/// 读某个设备的音量与静音状态；读不到返回 [`Device::MISSING`]。
pub fn read(target: &str) -> Device {
    let mut command = Command::new("wpctl");
    command.args(["get-volume", target]);
    let output = match proc::output(&mut command, TIMEOUT) {
        Some(output) if output.status.success() => output,
        _ => return Device::MISSING,
    };
    match parse(&String::from_utf8_lossy(&output.stdout)) {
        Some((percent, muted)) => Device {
            available: true,
            percent,
            muted,
        },
        None => Device::MISSING,
    }
}

/// 调节音量：`delta` 为百分比增量，正数加大、负数减小。
///
/// `wpctl` 的相对写法是 `5%+` / `5%-`，负增量要单独拼成 `5%-`。
pub fn adjust(target: &str, delta: i32) -> bool {
    let step = match delta >= 0 {
        true => format!("{delta}%+"),
        false => format!("{}%-", -delta),
    };
    let mut command = Command::new("wpctl");
    command.args(["set-volume", target, &step]);
    proc::output(&mut command, TIMEOUT)
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// 把音量设为指定百分比：点击滑块轨道时用绝对位置，而不是相对加减。
pub fn set(target: &str, percent: u8) -> bool {
    let value = format!("{:.2}", f32::from(percent.min(100)) / 100.0);
    let mut command = Command::new("wpctl");
    command.args(["set-volume", target, &value]);
    proc::output(&mut command, TIMEOUT)
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// 切换静音。
pub fn toggle_mute(target: &str) -> bool {
    let mut command = Command::new("wpctl");
    command.args(["set-mute", target, "toggle"]);
    proc::output(&mut command, TIMEOUT)
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// 解析 `wpctl get-volume` 的输出，例如 `Volume: 0.40 [MUTED]`。
fn parse(text: &str) -> Option<(u8, bool)> {
    let rest = text.trim().strip_prefix("Volume: ")?;
    let muted = rest.contains("[MUTED]");
    let number: f32 = rest.split_whitespace().next()?.parse().ok()?;
    Some(((number * 100.0).round().clamp(0.0, 100.0) as u8, muted))
}

/// 原始 f32 PCM 播放器的两个候选命令：先 `pw-cat`，再 `paplay`。
///
/// 两者都从标准输入读交错小端 f32，解码好的样本可以直接喂进去；参数表由这
/// 里统一给出，视频与音乐两条链路才不会在采样率、格式名上写出分歧（`pw-cat`
/// 认 `--format=f32`，`paplay` 认 `--format=float32le`，写错只会静默无声）。
/// 这里只拼参数，不起进程——进程由调用方持有并负责回收。
pub fn raw_pcm_players(
    rate: u32,
    channels: u16,
) -> [(&'static str, Vec<String>); 2] {
    let rate = rate.max(1).to_string();
    let channels = channels.max(1).to_string();
    [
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
    ]
}

/// 起播失败的诊断信息。
///
/// 视频与音乐两个播放器都要把底层报错翻成一句用户能照做的话，措辞必须一致：
/// 同一台机器上「视频说 pipewire 没跑、音乐说输出不可用」会让人以为坏了两处。
pub fn describe_error(error: &str) -> String {
    format!("音频输出不可用：{error}。请确认 pipewire 或 pulseaudio 正在运行")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_reads_percent_and_mute() {
        assert_eq!(parse("Volume: 0.40\n"), Some((40, false)));
        assert_eq!(parse("Volume: 0.40 [MUTED]\n"), Some((40, true)));
        assert_eq!(parse("Volume: 1.00\n"), Some((100, false)));
        assert_eq!(parse("Volume: 0.005\n"), Some((1, false)));
    }

    #[test]
    fn parse_rejects_other_output() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("Muted: no\n"), None);
        assert_eq!(parse("Volume: abc\n"), None);
    }

    #[test]
    fn raw_pcm_players_names_the_two_programs() {
        let players = raw_pcm_players(48_000, 2);
        assert_eq!(players[0].0, "pw-cat");
        assert_eq!(players[1].0, "paplay");
        assert!(players[0].1.iter().any(|arg| arg == "--rate=48000"));
        assert!(players[1].1.iter().any(|arg| arg == "--channels=2"));
        assert!(players[0].1.iter().any(|arg| arg == "--format=f32"));
        assert!(players[1].1.iter().any(|arg| arg == "--format=float32le"));
    }

    #[test]
    fn raw_pcm_players_clamps_zero_rate_and_channels() {
        let players = raw_pcm_players(0, 0);
        assert!(players[0].1.iter().any(|arg| arg == "--rate=1"));
        assert!(players[0].1.iter().any(|arg| arg == "--channels=1"));
    }

    #[test]
    fn missing_device_draws_as_silent() {
        let missing = &Device::MISSING;
        assert!(!missing.available);
        assert_eq!(missing.level(), 0.0);
    }

    #[test]
    fn level_is_a_share_of_one() {
        let device = Device {
            available: true,
            percent: 40,
            muted: false,
        };
        assert!((device.level() - 0.4).abs() < f32::EPSILON);
    }
}
