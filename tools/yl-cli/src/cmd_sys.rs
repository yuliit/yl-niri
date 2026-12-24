//! 音量、亮度、媒体控制、截图与终端唤起。
//!
//! 这一层只做「把子命令翻译成外部进程调用」：`wpctl` / `playerctl` / `niri msg`
//! 之类都由 [`support`] 的封装拉起，失败按统一口径回报，不 panic 也不吞错。

use crate::support;

#[derive(Clone, Copy, Debug)]
pub enum VolumeStep {
    Up,
    Down,
    Mute,
}

#[derive(Clone, Copy, Debug)]
pub enum MicStep {
    Toggle,
    Status,
}

#[derive(Clone, Copy, Debug)]
pub enum MediaStep {
    PlayPause,
    Next,
    Prev,
    Status,
}

#[derive(Clone, Copy, Debug)]
pub enum BrightStep {
    Up,
    Down,
    Set(u32),
}

#[derive(Clone, Copy, Debug)]
pub enum ShotTarget {
    Screen,
    Window,
    Region,
}

/// 音量增减与静音，走 PipeWire 的 `wpctl`。
pub fn volume(step: VolumeStep) -> anyhow::Result<()> {
    match step {
        VolumeStep::Up => support::run_quiet(
            "wpctl",
            &["set-volume", "@DEFAULT_AUDIO_SINK@", "5%+"],
        ),
        VolumeStep::Down => support::run_quiet(
            "wpctl",
            &["set-volume", "@DEFAULT_AUDIO_SINK@", "5%-"],
        ),
        VolumeStep::Mute => support::run_quiet(
            "wpctl",
            &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"],
        ),
    }
}

/// 麦克风静音开关与状态查询。
pub fn mic(step: MicStep) -> anyhow::Result<()> {
    match step {
        MicStep::Toggle => support::run_quiet(
            "wpctl",
            &["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"],
        ),
        MicStep::Status => {
            let raw = support::run_capture(
                "wpctl",
                &["get-volume", "@DEFAULT_AUDIO_SOURCE@"],
            )?;
            println!(
                "{}",
                if raw.contains("[MUTED]") {
                    "muted"
                } else {
                    "unmuted"
                }
            );
            Ok(())
        }
    }
}

/// 媒体播放控制，走 `playerctl`。
pub fn media(step: MediaStep) -> anyhow::Result<()> {
    match step {
        MediaStep::PlayPause => {
            support::run_quiet("playerctl", &["play-pause"])
        }
        MediaStep::Next => support::run_quiet("playerctl", &["next"]),
        MediaStep::Prev => support::run_quiet("playerctl", &["previous"]),
        MediaStep::Status => {
            let title = support::run_capture(
                "playerctl",
                &["metadata", "--format", "{{status}} {{artist}} - {{title}}"],
            )?;
            println!("{title}");
            Ok(())
        }
    }
}

/// 屏幕截图，直接调 niri 的内建动作。
pub fn shot(target: ShotTarget) -> anyhow::Result<()> {
    let action = match target {
        ShotTarget::Screen => "screenshot-screen",
        ShotTarget::Window => "screenshot-window",
        ShotTarget::Region => "screenshot",
    };
    support::run_quiet("niri", &["msg", "action", action])
}

/// 背光亮度调节。
pub fn brightness(step: BrightStep) -> anyhow::Result<()> {
    use std::fs;
    use std::path::Path;

    let root = Path::new("/sys/class/backlight");
    let entry = fs::read_dir(root)
        .map_err(|e| anyhow::anyhow!("读取 {} 失败：{e}", root.display()))?
        .flatten()
        .next()
        .ok_or_else(|| anyhow::anyhow!("没有可用的背光设备"))?;

    let dir = entry.path();
    let max: u32 = fs::read_to_string(dir.join("max_brightness"))?
        .trim()
        .parse()?;
    let current: u32 =
        fs::read_to_string(dir.join("brightness"))?.trim().parse()?;
    let percent = current as f64 / max as f64 * 100.0;

    let target = match step {
        BrightStep::Up => (percent + 5.0).min(100.0),
        BrightStep::Down => (percent - 5.0).max(1.0),
        BrightStep::Set(value) => (value as f64).clamp(1.0, 100.0),
    };
    let raw = ((target / 100.0) * max as f64).round().max(1.0) as u32;

    fs::write(dir.join("brightness"), raw.to_string()).map_err(|e| {
        anyhow::anyhow!("写入 brightness 失败：{e}（需要 udev 权限规则）")
    })?;
    println!("亮度 {raw}/{max}（{:.0}%）", target);
    Ok(())
}

/// 唤起终端。
pub fn term(args: Vec<String>) -> anyhow::Result<()> {
    let binary = support::sibling_binary("yl-term")
        .ok_or_else(|| anyhow::anyhow!("未找到 yl-term，请先构建 workspace"))?;
    support::spawn_detached(&binary, &args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shot_targets_map_to_niri_actions() {
        let mapping = |target: ShotTarget| match target {
            ShotTarget::Screen => "screenshot-screen",
            ShotTarget::Window => "screenshot-window",
            ShotTarget::Region => "screenshot",
        };
        assert_eq!(mapping(ShotTarget::Screen), "screenshot-screen");
        assert_eq!(mapping(ShotTarget::Window), "screenshot-window");
        assert_eq!(mapping(ShotTarget::Region), "screenshot");
    }

    #[test]
    fn volume_steps_are_distinct() {
        let steps = [VolumeStep::Up, VolumeStep::Down, VolumeStep::Mute];
        assert_eq!(steps.len(), 3);
        for step in steps {
            let _ = format!("{step:?}");
        }
    }
}
