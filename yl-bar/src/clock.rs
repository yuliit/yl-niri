//! 本地时间。Linux 走 `localtime_r` 拿时区，其它平台回退到 UTC。
//!
//! 只用来在状态栏上显示时分，不引入 `chrono` / `time` 这类依赖。

/// 一天中的时刻。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeOfDay {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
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
}

/// 距离下一次需要重绘的毫秒数。
pub fn millis_until_tick(now: TimeOfDay, with_seconds: bool) -> u32 {
    match with_seconds {
        true => 1_000,
        false => {
            let left = 60 - u32::from(now.second.min(59));
            (left * 1_000).max(1_000)
        }
    }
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
    TimeOfDay {
        hour: (of_day / 3_600) as u8,
        minute: (of_day / 60 % 60) as u8,
        second: (of_day % 60) as u8,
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
        };
        assert_eq!(now.format(false), "07:03");
        assert_eq!(now.format(true), "07:03:09");
    }

    #[test]
    fn tick_waits_for_next_minute() {
        let now = TimeOfDay {
            hour: 12,
            minute: 30,
            second: 10,
        };
        assert_eq!(millis_until_tick(now, true), 1_000);
        assert_eq!(millis_until_tick(now, false), 50_000);
    }

    #[test]
    fn utc_fallback_stays_in_range() {
        let now = utc_now();
        assert!(now.hour < 24);
        assert!(now.minute < 60);
        assert!(now.second < 60);
    }
}