//! 公历日期换算，纯整数运算。
//!
//! 日历视图需要「某年某月的 1 号是星期几」「这个月有几天」这两件事，用
//! Howard Hinnant 的 `days_from_civil` / `civil_from_days` 两个公式就够了，
//! 不必为此引入 `chrono`。算法对 1970 年前后的日期同样成立。

/// 一天的秒数。
pub const SECS_PER_DAY: i64 = 86_400;

/// 由年、月、日算出「距离 1970-01-01 的天数」。
pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month = i64::from(month);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5
        + i64::from(day)
        - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 由天数反算年、月、日。
pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    (year as i32, month as u32, day as u32)
}

/// 星期几，0 表示周一，6 表示周日。
pub fn weekday(days: i64) -> u32 {
    // 1970-01-01 是周四，故加 3 后对 7 取模得到「周一起算」的序号。
    ((days + 3).rem_euclid(7)) as u32
}

/// 某月天数。
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => match is_leap(year) {
            true => 29,
            false => 28,
        },
        _ => 0,
    }
}

/// 是否闰年。
pub fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// 年月，用于日历视图翻页。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct YearMonth {
    pub year: i32,
    pub month: u32,
}

impl YearMonth {
    pub fn new(year: i32, month: u32) -> Self {
        let (year, month) = normalize(year, month);
        Self { year, month }
    }

    /// 上一个月。
    pub fn previous(self) -> Self {
        Self::new(self.year, self.month - 1)
    }

    /// 下一个月。
    pub fn next(self) -> Self {
        Self::new(self.year, self.month + 1)
    }

    /// 本月 1 号是周几（0 = 周一）。
    pub fn first_weekday(self) -> u32 {
        weekday(days_from_civil(self.year, self.month, 1))
    }

    pub fn days(self) -> u32 {
        days_in_month(self.year, self.month)
    }

    /// 月名，用于标题。
    pub fn month_name(self) -> &'static str {
        const NAMES: [&str; 12] = [
            "一月",
            "二月",
            "三月",
            "四月",
            "五月",
            "六月",
            "七月",
            "八月",
            "九月",
            "十月",
            "十一月",
            "十二月",
        ];
        NAMES[(self.month as usize).clamp(1, 12) - 1]
    }

    /// 标题文本，例如 `2026 年 12 月`。
    pub fn title(self) -> String {
        format!("{} 年 {}", self.year, self.month_name())
    }

    /// 从今天算起的年月。
    pub fn of_days(days: i64) -> Self {
        let (year, month, _) = civil_from_days(days);
        Self { year, month }
    }
}

/// 把越界的月份规整到 1..=12，同时进位或借位到年份。
fn normalize(year: i32, month: u32) -> (i32, u32) {
    let offset = i32::try_from(month).unwrap_or(0) - 1;
    let year = year + offset.div_euclid(12);
    let month = offset.rem_euclid(12) as u32 + 1;
    (year, month)
}

/// 星期标题，周一起算。
pub const WEEKDAYS: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_is_thursday() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(weekday(0), 3);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
    }

    #[test]
    fn roundtrip_holds_over_a_span() {
        for days in (-40_000..40_000).step_by(37) {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
    }

    #[test]
    fn leap_years_are_recognised() {
        assert!(is_leap(2024));
        assert!(!is_leap(2025));
        assert!(is_leap(2000));
        assert!(!is_leap(1900));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2025, 2), 28);
    }

    #[test]
    fn month_navigation_wraps_year() {
        let december = YearMonth::new(2026, 12);
        assert_eq!(december.next(), YearMonth::new(2027, 1));
        assert_eq!(
            YearMonth::new(2026, 1).previous(),
            YearMonth::new(2025, 12)
        );
    }

    #[test]
    fn first_weekday_matches_known_date() {
        // 2026-12-01 是周二
        assert_eq!(YearMonth::new(2026, 12).first_weekday(), 1);
        assert_eq!(YearMonth::new(2026, 12).days(), 31);
    }

    #[test]
    fn title_is_human_readable() {
        assert_eq!(YearMonth::new(2026, 12).title(), "2026 年 十二月");
    }

    #[test]
    fn of_days_finds_month() {
        let target = days_from_civil(2026, 12, 9);
        assert_eq!(YearMonth::of_days(target), YearMonth::new(2026, 12));
    }
}
