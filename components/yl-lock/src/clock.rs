//! 锁屏上的时间与日期。
//!
//! 这里只做「时间戳 → 显示文本」的纯整数换算，取时区偏移的活交给二进制侧
//! 的 `localtime_r`，因此本模块可以在任意平台跑单测。

use yl_core::civil::{civil_from_days, weekday, SECS_PER_DAY, WEEKDAYS};

/// 某一刻的本地时间。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    /// 0 表示周一，6 表示周日。
    pub weekday: u32,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl Clock {
    /// 由本地时间戳（已叠加时区偏移）换算出年月日时分秒。
    pub fn from_epoch_seconds(seconds: i64) -> Self {
        let days = seconds.div_euclid(SECS_PER_DAY);
        let of_day = seconds.rem_euclid(SECS_PER_DAY);
        let (year, month, day) = civil_from_days(days);
        Self {
            year,
            month,
            day,
            weekday: weekday(days),
            hour: (of_day / 3_600) as u8,
            minute: (of_day / 60 % 60) as u8,
            second: (of_day % 60) as u8,
        }
    }

    /// `HH:MM`。
    pub fn time_text(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    /// 例如 `2026 年 12 月 10 日 周四`。
    pub fn date_text(&self) -> String {
        let week = WEEKDAYS[(self.weekday as usize).min(6)];
        format!(
            "{} 年 {} 月 {} 日 周{}",
            self.year, self.month, self.day, week
        )
    }

    /// 距离下一分钟还有多少毫秒，用来决定空闲时的唤醒间隔。
    pub fn millis_until_minute(&self) -> u32 {
        let left = 60 - u32::from(self.minute.min(59));
        (left * 1_000).max(1_000)
    }

    /// 六个数字位：时十、时个、分十、分个、秒十、秒个。
    ///
    /// 翻页时钟每一位都是独立的卡片，因此这里直接按位拆开，绘制层不必再
    /// 去解析 `HH:MM:SS` 字符串。
    pub fn digits(&self) -> [u8; 6] {
        [
            self.hour / 10,
            self.hour % 10,
            self.minute / 10,
            self.minute % 10,
            self.second / 10,
            self.second % 10,
        ]
    }
}

/// 距离下一个整秒还有多少毫秒。
///
/// 翻页动画要卡在整秒上，所以调用方需要「当前秒内已经走了多少毫秒」这个
/// 小数部分——它来自 `clock_gettime`，纯整数的时间戳拿不到。
pub fn millis_until_next_second(within_ms: u32) -> u32 {
    (1_000u32.saturating_sub(within_ms.min(999))).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_is_thursday_midnight() {
        let clock = Clock::from_epoch_seconds(0);
        assert_eq!((clock.year, clock.month, clock.day), (1970, 1, 1));
        assert_eq!(clock.weekday, 3, "1970-01-01 是周四");
        assert_eq!(clock.time_text(), "00:00");
    }

    #[test]
    fn time_of_day_is_split_correctly() {
        let clock = Clock::from_epoch_seconds(12 * 3_600 + 34 * 60 + 56);
        assert_eq!(clock.time_text(), "12:34");
        assert_eq!(clock.second, 56);
    }

    #[test]
    fn date_text_is_localized() {
        let days = yl_core::civil::days_from_civil(2026, 12, 10);
        let clock = Clock::from_epoch_seconds(days * SECS_PER_DAY);
        assert_eq!(clock.date_text(), "2026 年 12 月 10 日 周四");
    }

    #[test]
    fn negative_epoch_stays_consistent() {
        let clock = Clock::from_epoch_seconds(-1);
        assert_eq!((clock.year, clock.month, clock.day), (1969, 12, 31));
        assert_eq!(clock.time_text(), "23:59");
    }

    #[test]
    fn tick_waits_for_next_minute() {
        let clock = Clock::from_epoch_seconds(30 * 60 + 10);
        assert_eq!(clock.millis_until_minute(), 30_000);
    }

    #[test]
    fn digits_split_each_place() {
        let clock = Clock::from_epoch_seconds(12 * 3_600 + 34 * 60 + 56);
        assert_eq!(clock.digits(), [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn next_second_never_returns_zero() {
        assert_eq!(millis_until_next_second(0), 1_000);
        assert_eq!(millis_until_next_second(250), 750);
        assert_eq!(millis_until_next_second(999), 1);
        assert_eq!(millis_until_next_second(5_000), 1);
    }
}
