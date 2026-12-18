//! 壁纸轮播的计时。
//!
//! 「该不该换下一张」是纯决策，只有时钟是副作用，因此这里把 `Instant` 当参数
//! 传进来，单测可以任意构造时间点。真正的挑图规则在 `yl_core::wallpaper`。

use std::time::{Duration, Instant};

/// 轮播计时器。
pub struct Rotator {
    enabled: bool,
    interval: Duration,
    last: Instant,
}

impl Rotator {
    pub fn new(enabled: bool, minutes: u32, now: Instant) -> Self {
        Self {
            enabled,
            interval: interval_of(minutes),
            last: now,
        }
    }

    /// 配置变化后重新设定开关与间隔；间隔变化不重置计时起点，避免改配置就
    /// 立刻换一张图。
    pub fn configure(&mut self, enabled: bool, minutes: u32) {
        self.enabled = enabled;
        self.interval = interval_of(minutes);
    }

    /// 是否到了换图时刻。
    pub fn due(&self, now: Instant) -> bool {
        self.enabled
            && now.saturating_duration_since(self.last) >= self.interval
    }

    /// 距离下次换图还有多久；未启用轮播时返回 `None`，调用方据此不设超时。
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        if !self.enabled {
            return None;
        }
        let elapsed = now.saturating_duration_since(self.last);
        Some(self.interval.saturating_sub(elapsed))
    }

    /// 换图成功后重新计时。
    pub fn reset(&mut self, now: Instant) {
        self.last = now;
    }
}

/// 分钟转间隔。配置层已把 `rotate_minutes` 钳到 `1..=1440`，这里再防一次 0：
/// 间隔为 0 会让主循环每轮都换图。
fn interval_of(minutes: u32) -> Duration {
    Duration::from_secs(minutes.max(1) as u64 * 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_never_fires() {
        let base = Instant::now();
        let rotator = Rotator::new(false, 10, base);
        assert!(!rotator.due(base + Duration::from_secs(3600)));
        assert_eq!(rotator.remaining(base), None);
    }

    #[test]
    fn fires_only_after_interval() {
        let base = Instant::now();
        let rotator = Rotator::new(true, 10, base);
        assert!(!rotator.due(base + Duration::from_secs(599)));
        assert!(rotator.due(base + Duration::from_secs(600)));
    }

    #[test]
    fn reset_restarts_countdown() {
        let base = Instant::now();
        let mut rotator = Rotator::new(true, 1, base);
        let fired = base + Duration::from_secs(60);
        assert!(rotator.due(fired));
        rotator.reset(fired);
        assert!(!rotator.due(fired + Duration::from_secs(59)));
        assert_eq!(
            rotator.remaining(fired + Duration::from_secs(30)),
            Some(Duration::from_secs(30))
        );
    }

    #[test]
    fn zero_minutes_is_clamped_to_one() {
        let base = Instant::now();
        let rotator = Rotator::new(true, 0, base);
        assert!(!rotator.due(base + Duration::from_secs(30)));
        assert!(rotator.due(base + Duration::from_secs(60)));
    }
}
