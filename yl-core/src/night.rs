//! 夜间色温的纯逻辑：把开尔文色温换算成三条 gamma ramp。
//!
//! 这里只做数值换算，不碰 Wayland、不读写文件。合成器侧要的是一张 16 位
//! 查表，本模块负责把「4200K」变成三通道增益再展开成表；`yld` 只负责把表
//! 送进 `wlr-gamma-control`。
//!
//! 换算走普朗克轨迹的多项式近似（CIE 1931 的 xy 坐标），再转线性 sRGB。
//! 不引第三方库的理由是这几行多项式就是全部数学，而现成的色温库往往还要
//! 带一份查表与色适应逻辑，对本项目「零依赖、只面向 niri」的约定不划算。

/// 中性色温。达到或超过它就不做任何偏色。
pub const NEUTRAL: u32 = 6500;

/// 最低可算色温。
///
/// 普朗克轨迹的多项式近似在 1667K 以下开始发散（ln、负幂次都会给出无意义
/// 的值），这里截断而不是返回 NaN——偏红总比整屏黑掉或出现奇怪的颜色好。
pub const MIN_TEMP: u32 = 1700;

/// 色温对应的 RGB 增益，最大通道归一化为 1。
///
/// 归一化是刻意的：只调色相不调亮度。若把三个通道都按绝对值缩放，2700K 的
/// 屏幕会同时变暗，用户会以为是亮度出了问题，而不是色温。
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
///
/// `wlr-gamma-control` 要求的正是这种布局（先整条红、再绿、再蓝），每条
/// ramp 是从 0 到该通道增益的线性映射，因此表本身不含任何 gamma 曲线——
/// 曲线由合成器按显示器的传递函数另算。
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
///
/// 分段多项式来自 Kim 等人的拟合，1700K..25000K 内误差小于 0.001，
/// 足够做屏幕偏色，也不需要迭代求解。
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
/// 用线性光而不是 sRGB 编码值，是因为偏色本质上是通道能量的缩放；在编码
/// 值上做乘法会把暗部压得过狠，中间调又几乎不变。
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
        // 更高的色温（偏蓝）同样不做处理：显示器默认就是冷白，再往蓝推没有意义。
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
