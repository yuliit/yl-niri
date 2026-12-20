//! 录制状态机：倒计时、计时、暂停与帧计数。
//!
//! 只做状态迁移与时间累加，不读文件也不起进程，因此可以在任何平台上单测。
//! 采集进程的起停由 [`crate::app`] 根据这里返回的 [`Advance`] 决定。

use std::f64::consts::TAU;

/// 录制阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// 还没开始，或已经停止。
    Idle,
    /// 正在倒计时。
    CountingDown,
    /// 正在录制。
    Recording,
    /// 已暂停，计时不再累加。
    Paused,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Idle => "待录制",
            State::CountingDown => "准备中",
            State::Recording => "录制中",
            State::Paused => "已暂停",
        }
    }

    /// 采集进程是否应该存在。
    pub fn active(self) -> bool {
        matches!(self, State::Recording | State::Paused)
    }
}

/// 一次 `tick` 带来的变化，供上层调度采集进程。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advance {
    /// 没有变化。
    Idle,
    /// 倒计时推进中。
    Counting,
    /// 录制计时推进中。
    Tick,
    /// 倒计时结束，采集进程应当立刻起播。
    Started,
}

/// 录制会话。
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    state: State,
    fps: u32,
    elapsed: f64,
    countdown: f64,
    countdown_total: f64,
}

impl Session {
    pub fn new(fps: u32) -> Self {
        Self {
            state: State::Idle,
            fps: fps.max(1),
            elapsed: 0.0,
            countdown: 0.0,
            countdown_total: 0.0,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    pub fn set_fps(&mut self, fps: u32) {
        self.fps = fps.max(1);
    }

    /// 已录制时长（不含暂停与倒计时）。
    pub fn elapsed(&self) -> f64 {
        self.elapsed
    }

    /// 已经录下的帧数，按帧率折算。
    pub fn frames(&self) -> u64 {
        (self.elapsed * f64::from(self.fps)) as u64
    }

    /// 倒计时剩余秒数。
    pub fn countdown_left(&self) -> f64 {
        match self.state {
            State::CountingDown => self.countdown.max(0.0),
            _ => 0.0,
        }
    }

    /// 倒计时总秒数。
    pub fn countdown_total(&self) -> f64 {
        self.countdown_total
    }

    /// 开始录制：`countdown` 为 0 时直接进入录制。
    pub fn start(&mut self, countdown: u32) -> bool {
        if self.state.active() || self.state == State::CountingDown {
            return false;
        }
        self.elapsed = 0.0;
        self.countdown_total = f64::from(countdown.min(10));
        if self.countdown_total <= 0.0 {
            self.state = State::Recording;
            return true;
        }
        self.countdown = self.countdown_total;
        self.state = State::CountingDown;
        true
    }

    /// 推进时钟；倒计时归零的那一帧返回 [`Advance::Started`]。
    pub fn tick(&mut self, dt: f64) -> Advance {
        if dt <= 0.0 {
            return Advance::Idle;
        }
        match self.state {
            State::CountingDown => {
                self.countdown -= dt;
                if self.countdown <= 0.0 {
                    self.countdown = 0.0;
                    self.state = State::Recording;
                    self.elapsed = 0.0;
                    Advance::Started
                } else {
                    Advance::Counting
                }
            }
            State::Recording => {
                self.elapsed += dt;
                Advance::Tick
            }
            _ => Advance::Idle,
        }
    }

    /// 暂停录制。
    pub fn pause(&mut self) -> bool {
        if self.state != State::Recording {
            return false;
        }
        self.state = State::Paused;
        true
    }

    /// 继续录制。
    pub fn resume(&mut self) -> bool {
        if self.state != State::Paused {
            return false;
        }
        self.state = State::Recording;
        true
    }

    /// 停止录制，回到空闲。
    pub fn stop(&mut self) -> bool {
        if !self.state.active() && self.state != State::CountingDown {
            return false;
        }
        self.state = State::Idle;
        self.countdown = 0.0;
        self.elapsed = 0.0;
        true
    }

    /// 红灯呼吸相位，0..1，录制中每 1.2 秒一个周期。
    ///
    /// 1 s 太急促，2 s 又像卡住；1.2 s 在 30 fps 下正好 36 帧一循环，
    /// 每帧的亮度步进足够小，呼吸不会看出台阶。
    pub fn pulse(&self) -> f32 {
        let phase = (self.elapsed * TAU / 1.2) as f32;
        0.5 + 0.5 * phase.sin()
    }
}

/// 把秒数格式化成 `MM:SS`，超过一小时则 `HH:MM:SS`。
pub fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes:02}:{secs:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_countdown_starts_immediately() {
        let mut session = Session::new(30);
        assert!(session.start(0));
        assert_eq!(session.state(), State::Recording);
        assert_eq!(session.tick(0.0), Advance::Idle);
    }

    #[test]
    fn countdown_finishes_with_started() {
        let mut session = Session::new(30);
        assert!(session.start(2));
        assert_eq!(session.state(), State::CountingDown);
        assert_eq!(session.countdown_left(), 2.0);
        assert_eq!(session.tick(0.5), Advance::Counting);
        assert_eq!(session.tick(1.4), Advance::Counting);
        assert_eq!(session.tick(0.2), Advance::Started);
        assert_eq!(session.state(), State::Recording);
        assert_eq!(session.countdown_left(), 0.0);
    }

    #[test]
    fn elapsed_only_grows_while_recording() {
        let mut session = Session::new(30);
        session.start(0);
        session.tick(1.0);
        session.tick(2.0);
        assert!((session.elapsed() - 3.0).abs() < 1e-9);
        assert!(session.pause());
        assert_eq!(session.tick(5.0), Advance::Idle);
        assert!((session.elapsed() - 3.0).abs() < 1e-9, "暂停期间不计时");
        assert!(session.resume());
        session.tick(0.5);
        assert!((session.elapsed() - 3.5).abs() < 1e-9);
    }

    #[test]
    fn frames_follow_fps() {
        let mut session = Session::new(60);
        session.start(0);
        session.tick(1.5);
        assert_eq!(session.frames(), 90);
    }

    #[test]
    fn stop_returns_to_idle() {
        let mut session = Session::new(30);
        session.start(0);
        session.tick(1.0);
        assert!(session.stop());
        assert_eq!(session.state(), State::Idle);
        assert_eq!(session.elapsed(), 0.0);
        assert!(!session.stop(), "空闲时停止应当无效");
        assert!(session.start(1));
        assert!(session.stop(), "倒计时中也能取消");
    }

    #[test]
    fn start_is_rejected_while_active() {
        let mut session = Session::new(30);
        session.start(0);
        assert!(!session.start(0));
        assert!(session.pause(), "录制中暂停应当成功");
        assert!(!session.start(0), "暂停中不应重开");
        assert!(session.resume());
        assert!(!session.resume());
    }

    #[test]
    fn pulse_stays_in_range() {
        let mut session = Session::new(30);
        session.start(0);
        for _ in 0..120 {
            session.tick(0.05);
            let pulse = session.pulse();
            assert!((0.0..=1.0).contains(&pulse), "相位越界：{pulse}");
        }
    }

    #[test]
    fn clock_formats_and_caps() {
        assert_eq!(clock(0.0), "00:00");
        assert_eq!(clock(9.4), "00:09");
        assert_eq!(clock(75.0), "01:15");
        assert_eq!(clock(3661.0), "01:01:01");
        assert_eq!(clock(-5.0), "00:00");
    }
}
