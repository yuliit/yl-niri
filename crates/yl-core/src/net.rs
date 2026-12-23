//! 无线网络的链路质量：读 `/proc/net/wireless` 并折算成四档。
//!
//! 状态栏的扇形图标与网络面板的信号格必须同一口径——两处曾各写一份解析，
//! 一处理了表头一处没处理，同一张网卡就会画出不同的格数。解析与折算放在
//! 这里，调用方只负责挑选网卡。

/// 解析 `/proc/net/wireless`：跳过两行表头，取链路质量列。
///
/// 返回（网卡名，信号档位）；读不懂的行直接跳过，不让整份快照失败。
pub fn parse_wireless(text: &str) -> Vec<(String, u8)> {
    text.lines()
        .skip(2)
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let iface = fields.next()?.trim_end_matches(':').to_string();
            let quality: f32 =
                fields.nth(1)?.trim_end_matches('.').parse().ok()?;
            Some((iface, signal_level(quality)))
        })
        .collect()
}

/// 链路质量（常见满格 70）折算成 0..=4 档。
///
/// 0 表示没信号；超过满格封顶在 4，不会画出第五道弧。
pub fn signal_level(quality: f32) -> u8 {
    if quality <= 0.0 {
        return 0;
    }
    let share = (quality / 70.0).clamp(0.0, 1.0);
    (share * 4.0).ceil().clamp(1.0, 4.0) as u8
}

#[cfg(test)]
mod tests {
    use super::{parse_wireless, signal_level};

    #[test]
    fn quality_maps_to_four_buckets() {
        assert_eq!(signal_level(0.0), 0);
        assert_eq!(signal_level(1.0), 1);
        assert_eq!(signal_level(20.0), 2);
        assert_eq!(signal_level(40.0), 3);
        assert_eq!(signal_level(70.0), 4);
        // 超过满格也封顶在 4，不会画出第五道弧。
        assert_eq!(signal_level(120.0), 4);
        assert_eq!(signal_level(200.0), 4);
    }

    #[test]
    fn parse_skips_header_lines() {
        let text = "Inter-| sta-|   Quality        |   Discarded packets\n\
                    face | tus | link level noise |  nwid  crypt   frag  retry   misc\n\
                    wlan0: 0000   62.  -49.  -256        0      0      0      0        0\n\
                    wlan1: 0000    0.  -100.  -256       0      0      0      0        0\n";
        let levels = parse_wireless(text);
        assert_eq!(levels.len(), 2);
        assert_eq!(levels[0].0, "wlan0");
        assert_eq!(levels[0].1, 4);
        assert_eq!(levels[1].1, 0);
    }
}
