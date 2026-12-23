//! 本地时间。Linux 走 `localtime_r` 拿时区，其它平台回退到 UTC。
//!
//! 只用来在状态栏上显示时分与日期，不引入 `chrono` / `time` 这类依赖。

/// 唤醒时刻比跳变时刻多留的毫秒数，用来抵消 `poll` 提前返回的抖动。
const SLACK_MS: u32 = 2;

/// 一天中的时刻，附带日期。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeOfDay {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub year: i32,
    pub month: u8,
    pub day: u8,
    /// 星期几，0 表示周一，与 [`yl_core::civil::WEEKDAYS`] 的下标一致。
    pub weekday: u8,
}

impl TimeOfDay {
    /// 格式化为 `HH:MM`，`with_seconds` 时补上秒。
    pub fn format(self, with_seconds: bool) -> String {
        match with_seconds {
            true => format!(
                "{:02}:{:02}:{:02}",
                self.hour, self.minute, self.second
            ),
            false => format!("{:02}:{:02}", self.hour, self.minute),
        }
    }

    /// 格式化为 `12/22`：月 / 日，两位补零。
    ///
    /// 用纯数字而不是「12月22日 周X」：月日固定四个数字，比例字体下宽度
    /// 不再随星期几变化，中岛也不会因为换了一天就重新排版。
    pub fn format_date(self) -> String {
        format!("{:02}/{:02}", self.month, self.day)
    }
}

/// 距离下一次需要重绘的毫秒数。
///
/// 按系统时钟在秒内的毫秒偏移算剩余时间，而不是固定返回一个周期：
/// 固定值会让每次唤醒都比上一次晚一点点（`poll` 的耗时累加），攒几次就会
/// 整整跳过一秒，表现成秒数两秒才变一次。
pub fn millis_until_tick(with_seconds: bool) -> u32 {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    // 时区偏移都是整分钟，所以 UTC 的「秒」与本地「秒」同相位。
    let second = (elapsed.as_secs() % 60) as u32;
    wait_after(elapsed.subsec_millis(), second, with_seconds)
}

/// 纯函数版本：`sub` 是秒内毫秒偏移，`second` 是分钟内的秒数。
///
/// 多等 [`SLACK_MS`]：`poll` 有可能比超时略早返回，正好卡在边界前会白等一整
/// 个周期，宁可晚一两毫秒也不漏掉这一次跳变。
fn wait_after(sub: u32, second: u32, with_seconds: bool) -> u32 {
    let span = match with_seconds {
        true => 1_000,
        false => (60 - second.min(59)) * 1_000,
    };
    let left = span.saturating_sub(sub.min(span));
    (left + SLACK_MS).max(1)
}

/// 读取本地时间。
pub fn local_now() -> TimeOfDay {
    let mut seconds: libc::time_t = 0;
    // SAFETY: 传空指针表示写入当前时间，返回值这里只用作失败判断。
    unsafe {
        libc::time(&mut seconds);
    }
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `tm` 是本地变量，`localtime_r` 只写它，可重入。
    let filled = unsafe { libc::localtime_r(&seconds, &mut tm) };
    match filled.is_null() {
        true => utc_now(),
        false => TimeOfDay {
            hour: tm.tm_hour as u8,
            minute: tm.tm_min as u8,
            second: tm.tm_sec as u8,
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u8,
            day: tm.tm_mday as u8,
            // `tm_wday` 以周日为 0，转成周一起算。
            weekday: ((tm.tm_wday + 6) % 7) as u8,
        },
    }
}

/// 由 Unix 时间戳换算出 UTC 时刻。
fn utc_now() -> TimeOfDay {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let of_day = seconds % 86_400;
    let days = (seconds / 86_400) as i64;
    let (year, month, day) = yl_core::civil::civil_from_days(days);
    TimeOfDay {
        hour: (of_day / 3_600) as u8,
        minute: (of_day / 60 % 60) as u8,
        second: (of_day % 60) as u8,
        year,
        month: month as u8,
        day: day as u8,
        weekday: yl_core::civil::weekday(days) as u8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_pads_to_two_digits() {
        let now = TimeOfDay {
            hour: 7,
            minute: 3,
            second: 9,
            ..TimeOfDay::default()
        };
        assert_eq!(now.format(false), "07:03");
        assert_eq!(now.format(true), "07:03:09");
    }

    #[test]
    fn format_date_pads_month_and_day() {
        let now = TimeOfDay {
            year: 2026,
            month: 12,
            day: 22,
            ..TimeOfDay::default()
        };
        assert_eq!(now.format_date(), "12/22");
        let first = TimeOfDay {
            month: 1,
            day: 5,
            ..TimeOfDay::default()
        };
        assert_eq!(first.format_date(), "01/05");
    }

    #[test]
    fn tick_waits_for_next_minute() {
        assert_eq!(wait_after(0, 10, false), 50_002);
        assert_eq!(wait_after(500, 10, false), 49_502);
        assert_eq!(wait_after(0, 0, false), 60_002);
        assert_eq!(wait_after(999, 59, false), 3);
    }

    #[test]
    fn tick_waits_for_next_second() {
        assert_eq!(wait_after(0, 42, true), 1_002);
        assert_eq!(wait_after(250, 42, true), 752);
        assert_eq!(wait_after(999, 42, true), 3);
    }

    #[test]
    fn tick_never_returns_zero() {
        assert!(millis_until_tick(true) >= 1);
        assert!(millis_until_tick(false) >= 1);
        assert!(millis_until_tick(true) <= 1_002);
        assert!(millis_until_tick(false) <= 60_002);
    }

    #[test]
    fn utc_fallback_stays_in_range() {
        let now = utc_now();
        assert!(now.hour < 24);
        assert!(now.minute < 60);
        assert!(now.second < 60);
    }
}
