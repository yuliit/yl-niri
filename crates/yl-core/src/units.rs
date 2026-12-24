//! 容量与速率的显示格式化。
//!
//! 文件管理器、任务管理器与状态栏共用同一套字节单位阶梯。此前各组件各写一份且取整规则
//! 不一，同一台机器上会并排出现「1.0 GB」与「1 GB」。

/// 单位阶梯：从字节到 TB，覆盖文件大小与内存/网速两类场景。
const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

/// 把字节数写成人类可读的形式：`1.0 MB` 写作 `1 MB`，10 以上不带小数。
pub fn human_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let name = UNITS[unit];
    if value >= 10.0 {
        return format!("{value:.0} {name}");
    }
    let rounded = (value * 10.0).round() / 10.0;
    if rounded.fract().abs() < f64::EPSILON {
        format!("{rounded:.0} {name}")
    } else {
        format!("{rounded:.1} {name}")
    }
}

#[cfg(test)]
mod tests {
    use super::human_bytes;

    #[test]
    fn human_bytes_picks_units_and_drops_empty_decimals() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1024), "1 KB");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(20 * 1024 * 1024), "20 MB");
        assert_eq!(human_bytes(1024 * 1024 * 1024), "1 GB");
        assert_eq!(human_bytes(2 * 1024 * 1024 * 1024 * 1024), "2 TB");
    }
}
