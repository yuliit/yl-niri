//! 自动隐藏的显隐状态机。
//!
//! `always` 模式下表面常驻，这里只当一层薄壳；`autohide` 模式下 Dock 收起
//! 时表面并不存在，靠屏幕底边的一条热区把指针引出来。两条路径共用同一份
//! 「现在该不该显示」的判断，主循环只按结果建 / 毁表面。
//!
//! 收起带一个短暂的宽限期：指针从 Dock 往下扫到底边时会先离开 Dock、再进入
//! 热区，若热区立刻把 Dock 叫回来，鼠标贴着底边就会来回闪。宽限期让「刚离开」
//! 的这段时间里的热区事件无效，指针真正离开后再回来才会重新弹出。

use std::time::{Duration, Instant};

/// 指针离开 Dock 到真正收起之间的宽限期。
pub const HIDE_GRACE: Duration = Duration::from_millis(350);

/// 显示策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// 常驻可见，预留工作区空间。
    Always,
    /// 指针扫到底边才出现，不预留空间。
    Autohide,
}

impl Mode {
    /// 由派生文件里的 `dock` 字段解析；未知值按常驻处理。
    pub fn parse(dock: &str) -> Self {
        match dock {
            "autohide" => Self::Autohide,
            _ => Self::Always,
        }
    }
}

/// 当前该不该显示 Dock。
#[derive(Debug)]
pub struct Reveal {
    mode: Mode,
    visible: bool,
    hide_at: Option<Instant>,
}

impl Reveal {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            visible: mode == Mode::Always,
            hide_at: None,
        }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    /// 指针进入底部热区：返回 `true` 表示需要把 Dock 表面建起来。
    pub fn hot_enter(&mut self) -> bool {
        if self.mode != Mode::Autohide || self.visible {
            return false;
        }
        self.visible = true;
        self.hide_at = None;
        true
    }

    /// 指针进入 Dock：取消已经排上的收起。
    pub fn dock_enter(&mut self) {
        self.hide_at = None;
    }

    /// 指针离开 Dock：开始收起倒计时。
    pub fn dock_leave(&mut self, now: Instant) {
        if self.mode == Mode::Autohide && self.visible {
            self.hide_at = Some(now + HIDE_GRACE);
        }
    }

    /// 推进倒计时：返回 `true` 表示这一帧该收起。
    pub fn tick(&mut self, now: Instant) -> bool {
        match self.hide_at {
            Some(deadline) if now >= deadline => {
                self.hide_at = None;
                self.visible = false;
                true
            }
            _ => false,
        }
    }

    /// 表面被合成器收走：直接记成收起，等热区下一次把指针引来。
    pub fn force_hide(&mut self) {
        self.visible = false;
        self.hide_at = None;
    }

    /// 下一次需要醒来的时刻：主循环把它并进等待时间。
    pub fn deadline(&self) -> Option<Instant> {
        self.hide_at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_mode_starts_visible_and_never_hides() {
        let mut reveal = Reveal::new(Mode::Always);
        let now = Instant::now();
        assert!(reveal.visible());
        assert!(!reveal.hot_enter());
        reveal.dock_leave(now);
        assert!(!reveal.tick(now + HIDE_GRACE * 4));
        assert!(reveal.visible());
    }

    #[test]
    fn autohide_starts_hidden_until_the_hot_zone_is_hit() {
        let mut reveal = Reveal::new(Mode::Autohide);
        assert!(!reveal.visible());
        assert!(reveal.hot_enter());
        assert!(reveal.visible());
        // 已经显示时热区事件不该再触发一次建面。
        assert!(!reveal.hot_enter());
    }

    #[test]
    fn leaving_the_dock_hides_it_after_the_grace_period() {
        let mut reveal = Reveal::new(Mode::Autohide);
        let now = Instant::now();
        reveal.hot_enter();
        reveal.dock_leave(now);
        assert!(!reveal.tick(now + HIDE_GRACE / 2));
        assert!(reveal.visible());
        assert!(reveal.tick(now + HIDE_GRACE));
        assert!(!reveal.visible());
    }

    #[test]
    fn returning_to_the_dock_cancels_the_hide() {
        let mut reveal = Reveal::new(Mode::Autohide);
        let now = Instant::now();
        reveal.hot_enter();
        reveal.dock_leave(now);
        reveal.dock_enter();
        assert!(!reveal.tick(now + HIDE_GRACE * 2));
        assert!(reveal.visible());
        assert_eq!(reveal.deadline(), None);
    }

    #[test]
    fn hot_zone_is_ignored_during_the_grace_period() {
        let mut reveal = Reveal::new(Mode::Autohide);
        let now = Instant::now();
        reveal.hot_enter();
        // 指针往下扫出 Dock、落到底边热区：此时还没收起，热区不该把它叫回来。
        reveal.dock_leave(now);
        assert!(!reveal.hot_enter());
        assert!(reveal.tick(now + HIDE_GRACE));
        assert!(!reveal.visible());
        // 收起后指针仍在热区，不会再有进入事件，因此保持收起。
        assert!(!reveal.visible());
    }

    #[test]
    fn mode_parses_from_the_generated_field() {
        assert_eq!(Mode::parse("always"), Mode::Always);
        assert_eq!(Mode::parse("autohide"), Mode::Autohide);
        assert_eq!(Mode::parse("hidden"), Mode::Always);
        assert_eq!(Mode::parse(""), Mode::Always);
    }
}
