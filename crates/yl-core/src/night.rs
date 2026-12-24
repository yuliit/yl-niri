//! 夜间色温的纯逻辑：把开尔文色温换算成三条 gamma ramp。
//!
//! 只做数值换算，不碰 Wayland，也不读写文件。

/// 中性色温。达到或超过它就不做任何偏色。
pub const NEUTRAL: u32 = 6500;

/// 最低可算色温。
pub const MIN_TEMP: u32 = 1700;

/// 色温对应的 RGB 增益，最大通道归一化为 1。
pub fn gains(kelvin: u32) -> [f32; 3] {
    if kelvin >= NEUTRAL {
        return [1.0, 1.0, 1.0];
    }
    let target = kelvin.clamp(MIN_TEMP, NEUTRAL) as f64;
    let (nx, ny) = planckian_xy(NEUTRAL as f64);
    let (tx, ty) = planckian_xy(target);
    let base = linear_srgb(nx, ny);
    let want = linear_srgb(tx, ty);

    let mut out = [0.0f64; 3];
    for (channel, slot) in out.iter_mut().enumerate() {
        // 线性光通道相除即「相对中性白」的增益；负值是色域外的通道，按 0 处理。
        *slot = (want[channel] / base[channel]).max(0.0);
    }
    let peak = out.iter().copied().fold(0.0f64, f64::max);
    let peak = if peak <= 0.0 { 1.0 } else { peak };
    for slot in out.iter_mut() {
        *slot = (*slot / peak).clamp(0.0, 1.0);
    }
    [out[0] as f32, out[1] as f32, out[2] as f32]
}

/// 生成 gamma 表：RGB 三条 ramp 依次排列，各 `size` 个 u16。
pub fn ramp(kelvin: u32, size: usize) -> Vec<u16> {
    let mut out = Vec::with_capacity(size * 3);
    if size == 0 {
        return out;
    }
    let span = (size - 1).max(1) as f64;
    let top = u16::MAX as f64;
    for gain in gains(kelvin) {
        let gain = gain as f64;
        for index in 0..size {
            let linear = index as f64 / span;
            let value = (linear * gain * top).round();
            out.push(value.clamp(0.0, top) as u16);
        }
    }
    out
}

/// 普朗克轨迹上某个色温的 CIE 1931 xy 坐标。
fn planckian_xy(kelvin: f64) -> (f64, f64) {
    let inv = 1.0 / kelvin;
    let inv2 = inv * inv;
    let inv3 = inv2 * inv;
    let x = if kelvin <= 4000.0 {
        -0.2661239e9 * inv3 - 0.2343589e6 * inv2 + 0.8776956e3 * inv + 0.179910
    } else {
        -3.0258469e9 * inv3 + 2.1070379e6 * inv2 + 0.2226347e3 * inv + 0.240390
    };
    let x2 = x * x;
    let x3 = x2 * x;
    let y = if kelvin <= 2222.0 {
        -1.1063814 * x3 - 1.34811020 * x2 + 2.18555832 * x - 0.20219683
    } else if kelvin <= 4000.0 {
        -0.9549476 * x3 - 1.37418593 * x2 + 2.09137015 * x - 0.16748867
    } else {
        3.0817580 * x3 - 5.87338670 * x2 + 3.75112997 * x - 0.37001483
    };
    (x, y)
}

/// 由 xy 坐标（Y 取 1）转线性 sRGB。
///
/// 用线性光而非 sRGB 编码值：偏色本质是通道能量的缩放，在编码值上做除法并不等价。
fn linear_srgb(x: f64, y: f64) -> [f64; 3] {
    let big_y = 1.0;
    let big_x = (big_y / y) * x;
    let big_z = (big_y / y) * (1.0 - x - y);
    [
        3.2406 * big_x - 1.5372 * big_y - 0.4986 * big_z,
        -0.9689 * big_x + 1.8758 * big_y + 0.0415 * big_z,
        0.0557 * big_x - 0.2040 * big_y + 1.0570 * big_z,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_temperature_is_identity() {
        assert_eq!(gains(NEUTRAL), [1.0, 1.0, 1.0]);
        // 更高的色温（偏蓝）同样不做处理：显示器默认即冷白，再往蓝推没有意义。
        assert_eq!(gains(9000), [1.0, 1.0, 1.0]);
    }

    #[test]
    fn warmer_temperatures_lose_blue_first() {
        let [r, g, b] = gains(4200);
        assert_eq!(r, 1.0, "红通道应保持满值");
        assert!(g < r, "绿应低于红：{g}");
        assert!(b < g, "蓝应低于绿：{b}");
        assert!(b > 0.3, "4200K 不该把蓝压到几乎为零：{b}");
    }

    #[test]
    fn lower_temperature_is_warmer() {
        let warm = gains(2700)[2];
        let cool = gains(5000)[2];
        assert!(warm < cool, "2700K 的蓝应低于 5000K：{warm} / {cool}");
    }

    #[test]
    fn gains_stay_in_range() {
        for kelvin in [0, 1000, 1700, 2700, 4200, 5500, 6500, 8000] {
            for gain in gains(kelvin) {
                assert!(
                    (0.0..=1.0).contains(&gain),
                    "{kelvin}K 增益越界：{gain}"
                );
            }
        }
    }

    #[test]
    fn below_minimum_clamps_instead_of_diverging() {
        assert_eq!(gains(0), gains(MIN_TEMP));
        assert!(gains(MIN_TEMP)[2].is_finite());
    }

    #[test]
    fn ramp_has_three_channel_lengths() {
        let size = 256;
        let table = ramp(4200, size);
        assert_eq!(table.len(), size * 3);
        // 红通道从 0 单调升到满值，蓝通道封顶在增益上。
        assert_eq!(table[0], 0);
        assert_eq!(table[size - 1], u16::MAX);
        let blue_top = (gains(4200)[2] as f64 * u16::MAX as f64).round() as u16;
        assert_eq!(table[size * 3 - 1], blue_top);
    }

    #[test]
    fn ramp_is_monotonic_per_channel() {
        let size = 64;
        let table = ramp(3200, size);
        for channel in 0..3 {
            let start = channel * size;
            for index in start + 1..start + size {
                assert!(
                    table[index] >= table[index - 1],
                    "第 {channel} 通道在第 {index} 项回落"
                );
            }
        }
    }

    #[test]
    fn zero_size_yields_empty_table() {
        assert!(ramp(4200, 0).is_empty());
    }
}
