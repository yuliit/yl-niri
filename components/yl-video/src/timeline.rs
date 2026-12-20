//! 播放时钟：只负责「当前位置 / 总时长 / 播放状态 / 音量」的状态迁移。
//!
//! 与解码、渲染完全解耦：解码器按 [`Timeline::position`] 起播，渲染层按同一个
//! 位置取字幕与进度。因此这些规则都能在没有 Wayland 的环境里单测。

/// 播放状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlayState {
    #[default]
    Stopped,
    Playing,
    Paused,
}

impl PlayState {
    pub fn is_playing(self) -> bool {
        matches!(self, PlayState::Playing)
    }

    pub fn label(self) -> &'static str {
        match self {
            PlayState::Stopped => "就绪",
            PlayState::Playing => "播放",
            PlayState::Paused => "暂停",
        }
    }
}

/// 一次推进的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advance {
    /// 没在播放，时钟不动。
    Idle,
    /// 正常推进。
    Tick,
    /// 这一帧到达片尾。
    Finished,
}

/// 播放时钟。
#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    duration: f64,
    position: f64,
    state: PlayState,
    volume: f64,
}

impl Timeline {
    /// 时长未知（探测失败）时传 0.0：此时只能暂停，不能推进。
    pub fn new(duration: f64, volume: f64) -> Self {
        Self {
            duration: duration.max(0.0),
            position: 0.0,
            state: PlayState::Stopped,
            volume: volume.clamp(0.0, 1.0),
        }
    }

    pub fn duration(&self) -> f64 {
        self.duration
    }

    pub fn position(&self) -> f64 {
        self.position
    }

    pub fn state(&self) -> PlayState {
        self.state
    }

    pub fn volume(&self) -> f64 {
        self.volume
    }

    /// 已知时长时更新总长；未知时长（0.0）保持原样。
    pub fn set_duration(&mut self, duration: f64) {
        if duration > 0.0 {
            self.duration = duration;
            self.position = self.position.min(duration);
        }
    }

    pub fn progress(&self) -> f32 {
        if self.duration <= 0.0 {
            0.0
        } else {
            (self.position / self.duration).clamp(0.0, 1.0) as f32
        }
    }

    pub fn remaining(&self) -> f64 {
        (self.duration - self.position).max(0.0)
    }

    pub fn play(&mut self) -> bool {
        if self.duration <= 0.0 {
            return false;
        }
        if self.position >= self.duration {
            self.position = 0.0;
        }
        self.state = PlayState::Playing;
        true
    }

    pub fn pause(&mut self) -> bool {
        if self.state != PlayState::Playing {
            return false;
        }
        self.state = PlayState::Paused;
        true
    }

    pub fn toggle(&mut self) -> bool {
        if self.state == PlayState::Playing {
            self.pause()
        } else {
            self.play()
        }
    }

    pub fn stop(&mut self) {
        self.state = PlayState::Stopped;
    }

    /// 推进 `dt` 秒；到达片尾时停在片尾并返回 [`Advance::Finished`]。
    pub fn advance(&mut self, dt: f64) -> Advance {
        if self.state != PlayState::Playing {
            return Advance::Idle;
        }
        if self.duration <= 0.0 {
            return Advance::Idle;
        }
        self.position += dt.max(0.0);
        if self.position >= self.duration {
            self.position = self.duration;
            self.state = PlayState::Paused;
            return Advance::Finished;
        }
        Advance::Tick
    }

    pub fn seek_to(&mut self, seconds: f64) -> bool {
        let target = seconds.clamp(0.0, self.duration.max(0.0));
        if (target - self.position).abs() < 1e-6 {
            return false;
        }
        self.position = target;
        true
    }

    pub fn nudge(&mut self, delta: f64) -> bool {
        self.seek_to(self.position + delta)
    }

    pub fn seek_fraction(&mut self, fraction: f32) -> bool {
        if self.duration <= 0.0 {
            return false;
        }
        self.seek_to(fraction.clamp(0.0, 1.0) as f64 * self.duration)
    }

    pub fn set_volume(&mut self, volume: f64) -> bool {
        let next = volume.clamp(0.0, 1.0);
        if (next - self.volume).abs() < 1e-6 {
            return false;
        }
        self.volume = next;
        true
    }

    pub fn nudge_volume(&mut self, delta: f64) -> bool {
        self.set_volume(self.volume + delta)
    }
}

/// 把秒数格式化成 `mm:ss`，超过一小时补小时位；时长未知时显示 `--:--`。
pub fn clock(seconds: f64) -> String {
    if !seconds.is_finite() {
        return String::from("--:--");
    }
    let total = seconds.max(0.0).round() as u64;
    let (hours, minutes, secs) =
        (total / 3600, (total % 3600) / 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes:02}:{secs:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timeline() -> Timeline {
        Timeline::new(100.0, 0.8)
    }

    #[test]
    fn play_and_pause_toggle() {
        let mut clock = timeline();
        assert_eq!(clock.state(), PlayState::Stopped);
        assert!(clock.toggle());
        assert_eq!(clock.state(), PlayState::Playing);
        assert!(clock.toggle());
        assert_eq!(clock.state(), PlayState::Paused);
    }

    #[test]
    fn advance_stops_at_end() {
        let mut clock = timeline();
        clock.play();
        assert_eq!(clock.advance(30.0), Advance::Tick);
        assert!((clock.position() - 30.0).abs() < 1e-9);
        assert_eq!(clock.advance(80.0), Advance::Finished);
        assert!((clock.position() - 100.0).abs() < 1e-9);
        assert_eq!(clock.state(), PlayState::Paused);
    }

    #[test]
    fn paused_clock_does_not_move() {
        let mut clock = timeline();
        clock.play();
        clock.pause();
        assert_eq!(clock.advance(10.0), Advance::Idle);
        assert_eq!(clock.position(), 0.0);
    }

    #[test]
    fn unknown_duration_cannot_play() {
        let mut clock = Timeline::new(0.0, 0.5);
        assert!(!clock.play());
        assert_eq!(clock.progress(), 0.0);
        assert!(!clock.seek_fraction(0.5));
    }

    #[test]
    fn seek_is_clamped_to_duration() {
        let mut clock = timeline();
        assert!(clock.nudge(500.0));
        assert!((clock.position() - 100.0).abs() < 1e-9);
        assert!(clock.seek_fraction(0.25));
        assert!((clock.position() - 25.0).abs() < 1e-9);
        assert!(clock.nudge(-25.0));
        assert_eq!(clock.position(), 0.0);
        assert!(!clock.nudge(-25.0), "位置没变时不算命中");
    }

    #[test]
    fn replaying_at_end_restarts() {
        let mut clock = timeline();
        clock.play();
        clock.advance(200.0);
        assert!(clock.play());
        assert_eq!(clock.position(), 0.0);
        assert_eq!(clock.state(), PlayState::Playing);
    }

    #[test]
    fn volume_is_clamped() {
        let mut clock = timeline();
        assert!(clock.set_volume(2.0));
        assert_eq!(clock.volume(), 1.0);
        assert!(clock.set_volume(-1.0));
        assert_eq!(clock.volume(), 0.0);
    }

    #[test]
    fn clock_formats_hours() {
        assert_eq!(clock(0.0), "00:00");
        assert_eq!(clock(59.4), "00:59");
        assert_eq!(clock(3599.0), "59:59");
        assert_eq!(clock(3661.0), "1:01:01");
        assert_eq!(clock(f64::INFINITY), "--:--");
    }
}
