//! 播放状态机：播放/暂停/切歌/进度/音量。
//!
//! 这里只管状态与时间推进，不产生声音；声音由 `app` 的音频输出负责。

use crate::library::{Queue, Repeat, Track};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlayState {
    #[default]
    Stopped,
    Playing,
    Paused,
}

impl PlayState {
    pub fn label(self) -> &'static str {
        match self {
            PlayState::Stopped => "已停止",
            PlayState::Playing => "播放中",
            PlayState::Paused => "已暂停",
        }
    }
}

/// 一次推进的结果，供上层决定是否重载音频。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advance {
    /// 未在播放，什么也没发生。
    Idle,
    /// 正常走了一帧。
    Tick,
    /// 换了曲目（自然播完或单曲重播），需要重新加载音频。
    TrackChanged,
    /// 队列放完且不循环，已停止。
    Finished,
}

pub struct Player {
    pub queue: Queue,
    state: PlayState,
    position: f64,
    volume: f32,
}

impl Player {
    pub fn new(queue: Queue) -> Self {
        Self {
            queue,
            state: PlayState::Stopped,
            position: 0.0,
            volume: 0.7,
        }
    }

    pub fn state(&self) -> PlayState {
        self.state
    }

    pub fn position(&self) -> f64 {
        self.position
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn track(&self) -> Option<&Track> {
        self.queue.current()
    }

    pub fn repeat(&self) -> Repeat {
        self.queue.repeat()
    }

    /// 开始或继续播放；返回是否需要（重新）起播音频。
    pub fn play(&mut self) -> bool {
        if self.queue.is_empty() {
            return false;
        }
        if self.state == PlayState::Playing {
            return false;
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

    /// 播放/暂停切换；返回切换后是否在播放。
    pub fn toggle(&mut self) -> bool {
        if self.state == PlayState::Playing {
            self.pause();
            false
        } else {
            self.play();
            true
        }
    }

    pub fn stop(&mut self) {
        self.state = PlayState::Stopped;
        self.position = 0.0;
    }

    /// 音量钳到 0..=1；返回是否真的变了。
    pub fn set_volume(&mut self, volume: f32) -> bool {
        let next = volume.clamp(0.0, 1.0);
        if (next - self.volume).abs() < 1e-4 {
            return false;
        }
        self.volume = next;
        true
    }

    pub fn set_position(&mut self, seconds: f64) {
        let duration = self.duration();
        self.position = if duration > 0.0 {
            seconds.clamp(0.0, duration)
        } else {
            seconds.max(0.0)
        };
    }

    /// 相对跳转；时长未知或没变化时返回 false。
    pub fn seek(&mut self, delta: f64) -> bool {
        if self.duration() <= 0.0 {
            return false;
        }
        let before = self.position;
        self.set_position(self.position + delta);
        (self.position - before).abs() > 1e-6
    }

    /// 换到下一首；队列没动时返回 false。
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> bool {
        let before = self.queue.index();
        if self.queue.next().is_none() {
            return false;
        }
        let changed = self.queue.index() != before;
        if changed {
            self.position = 0.0;
        }
        changed
    }

    pub fn prev(&mut self) -> bool {
        let before = self.queue.index();
        let ok = self.queue.prev().is_some();
        let changed = ok && self.queue.index() != before;
        if changed {
            self.position = 0.0;
        }
        changed
    }

    /// 选中队列里第 `index` 首。
    pub fn select(&mut self, index: usize) -> bool {
        if self.queue.select(index) {
            self.position = 0.0;
            true
        } else {
            false
        }
    }

    /// 推进时间；曲目时长未知（0）时不会自动切歌。
    pub fn advance(&mut self, dt: f64) -> Advance {
        if self.state != PlayState::Playing {
            return Advance::Idle;
        }
        if self.queue.is_empty() {
            self.state = PlayState::Stopped;
            return Advance::Finished;
        }
        let duration = self.duration();
        if duration <= 0.0 {
            return Advance::Tick;
        }
        self.position += dt.max(0.0);
        if self.position < duration {
            return Advance::Tick;
        }
        self.position = 0.0;
        if self.queue.repeat() == Repeat::One {
            return Advance::TrackChanged;
        }
        if self.queue.auto_next().is_some() {
            return Advance::TrackChanged;
        }
        self.state = PlayState::Stopped;
        Advance::Finished
    }

    pub fn duration(&self) -> f64 {
        self.queue.current().map(|t| t.duration).unwrap_or(0.0)
    }

    /// 进度 0..=1；时长未知时为 0。
    pub fn progress(&self) -> f32 {
        let duration = self.duration();
        if duration <= 0.0 {
            0.0
        } else {
            (self.position / duration).clamp(0.0, 1.0) as f32
        }
    }
}

/// 秒数格式化为 `m:ss`，超过一小时为 `h:mm:ss`。
pub fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Track;
    use std::path::Path;

    fn track(name: &str, duration: f64) -> Track {
        let mut t = Track::from_path(Path::new(name)).expect("合法扩展名");
        t.duration = duration;
        t
    }

    #[test]
    fn clock_formats_minutes_and_hours() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(59.6), "1:00");
        assert_eq!(clock(215.0), "3:35");
        assert_eq!(clock(3725.0), "1:02:05");
    }

    #[test]
    fn play_pause_toggle() {
        let mut p = Player::new(Queue::new(vec![track("1.wav", 10.0)]));
        assert_eq!(p.state(), PlayState::Stopped);
        assert!(p.play());
        assert_eq!(p.state(), PlayState::Playing);
        assert!(!p.play(), "已在播放时不重复起播");
        assert!(!p.toggle(), "切换后不在播放（已暂停）");
        assert_eq!(p.state(), PlayState::Paused);
        assert!(p.toggle(), "切换后在播放");
        assert_eq!(p.state(), PlayState::Playing);
    }

    #[test]
    fn empty_queue_cannot_play() {
        let mut p = Player::new(Queue::new(Vec::new()));
        assert!(!p.play());
        assert_eq!(p.state(), PlayState::Stopped);
        assert_eq!(p.advance(1.0), Advance::Idle);
    }

    #[test]
    fn advance_moves_and_changes_track() {
        let mut p = Player::new(Queue::new(vec![
            track("1.wav", 2.0),
            track("2.wav", 2.0),
        ]));
        p.play();
        assert_eq!(p.advance(1.0), Advance::Tick);
        assert!((p.position() - 1.0).abs() < 1e-9);
        assert_eq!(p.advance(1.5), Advance::TrackChanged);
        assert_eq!(p.queue.index(), 1);
        assert_eq!(p.position(), 0.0);
    }

    #[test]
    fn single_repeat_reloads_same_track() {
        let mut p = Player::new(Queue::new(vec![track("1.wav", 1.0)]));
        p.queue.set_repeat(Repeat::One);
        p.play();
        assert_eq!(p.advance(1.2), Advance::TrackChanged);
        assert_eq!(p.queue.index(), 0);
    }

    #[test]
    fn repeat_off_finishes_at_end() {
        let mut p = Player::new(Queue::new(vec![track("1.wav", 1.0)]));
        p.queue.set_repeat(Repeat::Off);
        p.play();
        assert_eq!(p.advance(1.2), Advance::Finished);
        assert_eq!(p.state(), PlayState::Stopped);
    }

    #[test]
    fn unknown_duration_never_auto_advances() {
        let mut p = Player::new(Queue::new(vec![track("1.mp3", 0.0)]));
        p.play();
        for _ in 0..100 {
            assert_eq!(p.advance(10.0), Advance::Tick);
        }
        assert_eq!(p.progress(), 0.0);
    }

    #[test]
    fn seek_is_clamped_and_ignored_when_unknown() {
        let mut p = Player::new(Queue::new(vec![track("1.wav", 100.0)]));
        assert!(p.seek(30.0));
        assert!((p.position() - 30.0).abs() < 1e-9);
        assert!(p.seek(500.0));
        assert_eq!(p.position(), 100.0);
        assert!(!p.seek(0.0), "到顶后不再变化");

        let mut unknown = Player::new(Queue::new(vec![track("1.mp3", 0.0)]));
        assert!(!unknown.seek(10.0));
    }

    #[test]
    fn volume_is_clamped() {
        let mut p = Player::new(Queue::new(vec![track("1.wav", 1.0)]));
        assert!(p.set_volume(2.0));
        assert_eq!(p.volume(), 1.0);
        assert!(!p.set_volume(1.0), "同值不算变化");
        assert!(p.set_volume(-1.0));
        assert_eq!(p.volume(), 0.0);
    }

    #[test]
    fn next_and_prev_reset_position() {
        let mut p = Player::new(Queue::new(vec![
            track("1.wav", 10.0),
            track("2.wav", 10.0),
        ]));
        p.set_position(5.0);
        assert!(p.next());
        assert_eq!(p.queue.index(), 1);
        assert_eq!(p.position(), 0.0);
        assert!(p.prev());
        assert_eq!(p.queue.index(), 0);
    }

    #[test]
    fn progress_tracks_position() {
        let mut p = Player::new(Queue::new(vec![track("1.wav", 10.0)]));
        p.set_position(2.5);
        assert!((p.progress() - 0.25).abs() < 1e-6);
    }
}
