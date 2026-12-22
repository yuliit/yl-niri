//! 各风格共用的颜色、叠加与几何原语。

use crate::color::{Hsl, Rgb};
use crate::png::Image;

/// 浮点颜色，逐通道 0..255。
///
/// 用浮点而不是 `u8`：渐变要在插值之后再取整一次，逐像素取整会把渐变切成
/// 一层层台阶。
#[derive(Clone, Copy)]
pub(super) struct RgbF {
    pub(super) r: f32,
    pub(super) g: f32,
    pub(super) b: f32,
}
impl RgbF {
    pub(super) fn of(rgb: Rgb) -> Self {
        Self {
            r: rgb.r as f32,
            g: rgb.g as f32,
            b: rgb.b as f32,
        }
    }

    /// 用 HSL 描述颜色，比逐通道猜数值直观得多。
    pub(super) fn hsl(h: f64, s: f64, l: f64) -> Self {
        Self::of(Hsl { h, s, l }.to_rgb())
    }

    /// 线性插值，`t` 夹到 0..1。
    pub(super) fn mix(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }

    /// 叠加：`self + other * k`。柔光用加法比插值更接近真实叠加。
    pub(super) fn over(self, other: Self, k: f32) -> Self {
        Self {
            r: self.r + other.r * k,
            g: self.g + other.g * k,
            b: self.b + other.b * k,
        }
    }
}
/// 一团圆形柔光。
pub(super) struct Glow {
    pub(super) color: RgbF,
    /// 圆心，相对画布宽高的比例。
    pub(super) cx: f32,
    pub(super) cy: f32,
    /// 半径，单位是像素。
    pub(super) radius: f32,
    pub(super) strength: f32,
}
pub(super) fn cover(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}
/// 胶囊（两端带圆头的线段）的符号距离，单位像素。
pub(super) fn capsule(
    px: f32,
    py: f32,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    r: f32,
) -> f32 {
    let ex = bx - ax;
    let ey = by - ay;
    let len2 = (ex * ex + ey * ey).max(1e-6);
    let t = (((px - ax) * ex + (py - ay) * ey) / len2).clamp(0.0, 1.0);
    let dx = px - ax - ex * t;
    let dy = py - ay - ey * t;
    (dx * dx + dy * dy).sqrt() - r
}
/// 圆锥（树冠）的近似符号距离。
///
/// `dy` 从底边向上为正，`h` 是锥高，`hw` 是底边半宽。精确的三角形距离要解
/// 三条边，这里只需要软边，用「当前高度允许的半宽」做差就够用。
pub(super) fn cone(dx: f32, dy: f32, hw: f32, h: f32) -> f32 {
    if h <= 0.0 {
        return 1e3;
    }
    let t = (dy / h).clamp(0.0, 1.0);
    (dx.abs() - hw * (1.0 - t)).max((dy - h).max(-dy))
}
/// 椭圆的近似符号距离：把坐标缩成单位圆再算，最后换算回像素。
pub(super) fn ellipse(
    px: f32,
    py: f32,
    ex: f32,
    ey: f32,
    rx: f32,
    ry: f32,
) -> f32 {
    let nx = (px - ex) / rx.max(1e-3);
    let ny = (py - ey) / ry.max(1e-3);
    ((nx * nx + ny * ny).sqrt() - 1.0) * rx.min(ry)
}
/// 把 `color` 按 `alpha` 混到已有像素上。
///
/// 形状（月亮、树、星星）画在底色之上，需要一个「读回再写」的混合，
/// 与 `put` 的「直接覆盖」区分开。
pub(super) fn blend(
    image: &mut Image,
    x: u32,
    y: u32,
    color: RgbF,
    alpha: f32,
) {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let index = (y as usize * image.width as usize + x as usize) * 4;
    let mix = |channel: u8, value: f32| {
        (channel as f32 * (1.0 - alpha) + value.clamp(0.0, 255.0) * alpha)
            .round() as u8
    };
    image.pixels[index] = mix(image.pixels[index], color.r);
    image.pixels[index + 1] = mix(image.pixels[index + 1], color.g);
    image.pixels[index + 2] = mix(image.pixels[index + 2], color.b);
}
/// 一株雪松：四层三角叠成塔形，每层顶端压一片雪。
///
/// 雪不是另画的形状，而是同一顶点、更矮更窄的一层三角——这样雪的边缘
/// 正好贴着树冠的斜边，看着才是「雪落在树上」而不是贴了个白三角。
#[allow(clippy::too_many_arguments)]
pub(super) fn pine(
    image: &mut Image,
    x: f32,
    base: f32,
    height: f32,
    color: RgbF,
    snow: RgbF,
    seed: u64,
    slot: u64,
) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    let tiers = 4u64;
    let half = height * 0.30;
    let trunk_w = (height * 0.05).max(1.2);
    let x0 = (x - half - 2.0).max(0.0) as u32;
    let x1 = ((x + half + 2.0).min(wf - 1.0)) as u32;
    let y0 = (base - height - 2.0).max(0.0) as u32;
    let y1 = (base.min(hf - 1.0)) as u32;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32;
            let fy = py as f32;
            let mut shape =
                capsule(fx, fy, x, base, x, base - height * 0.30, trunk_w);
            let mut snow_d = 1e3f32;
            for t in 0..tiers {
                let frac = t as f32 / tiers as f32;
                let tier_base = base - height * (0.12 + 0.72 * frac);
                let tier_h = height * (0.34 - 0.045 * t as f32);
                let tier_half = half * (1.0 - 0.22 * t as f32);
                shape =
                    shape.min(cone(fx - x, tier_base - fy, tier_half, tier_h));
                // 雪层：顶点不动，只把高度收到四成半，宽度按比例收窄。
                let snow_h = tier_h * 0.45;
                let up = tier_base - fy - (tier_h - snow_h);
                snow_d = snow_d.min(cone(
                    fx - x,
                    up,
                    tier_half * (snow_h / tier_h) * 0.95,
                    snow_h,
                ));
            }
            let a = cover(shape);
            if a > 0.0 {
                blend(image, px, py, color, a);
                let sa = cover(snow_d);
                if sa > 0.0 {
                    // 雪的厚度随机一点，每株树的积雪才不一样。
                    let thick = 0.62 + rand(seed, slot + 9) * 0.24;
                    blend(image, px, py, snow, sa * thick * a);
                }
            }
        }
    }
}
/// 按色标做分段线性插值。
pub(super) fn ramp(stops: &[(f32, RgbF)], t: f32) -> RgbF {
    let Some(first) = stops.first() else {
        return RgbF::of(Rgb::new(0, 0, 0));
    };
    if t <= first.0 {
        return first.1;
    }
    for pair in stops.windows(2) {
        let (low_t, low_c) = pair[0];
        let (high_t, high_c) = pair[1];
        if t <= high_t {
            return low_c.mix(high_c, (t - low_t) / (high_t - low_t));
        }
    }
    stops[stops.len() - 1].1
}
/// 写一个像素：夹到 0..255，并叠一点抖动噪点。
pub(super) fn put(
    image: &mut Image,
    x: u32,
    y: u32,
    color: RgbF,
    grain: f32,
    seed: u64,
) {
    let index = (y as usize * image.width as usize + x as usize) * 4;
    let noise = (rand(seed ^ 0x9E37_79B9, ((y as u64) << 32) | x as u64) - 0.5)
        * 2.0
        * grain;
    let channel = |value: f32| (value + noise).clamp(0.0, 255.0).round() as u8;
    image.pixels[index] = channel(color.r);
    image.pixels[index + 1] = channel(color.g);
    image.pixels[index + 2] = channel(color.b);
    image.pixels[index + 3] = 255;
}
/// 从 `(seed, slot)` 派生一个 0..1 的确定值。
pub(super) fn rand(seed: u64, slot: u64) -> f32 {
    let mut h = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ slot.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^= h >> 33;
    (h >> 40) as f32 / 16_777_216.0
}
