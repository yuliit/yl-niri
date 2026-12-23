//! 容量与速率的显示格式化。
//!
//! 文件管理器、任务管理器、状态栏都要把字节数写成人看得懂的单位。之前每个
//! 组件各写一份，取整规则还不一样：同一台机器上「1.0 GB」和「1 GB」并排出现。
//! 这里收敛成一份阶梯，所有界面共用同一套写法。

/// 单位阶梯：从字节到 TB，覆盖文件大小与内存/网速两类场景。
const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

/// 把字节数写成人类可读的形式。
///
/// 保留一位小数但去掉无意义的 `.0`：`1.0 MB` 写成 `1 MB`；单位越大越不精确，
/// 到两位数量级后直接取整（`20 MB` 比 `20.3 MB` 更好扫读）。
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
