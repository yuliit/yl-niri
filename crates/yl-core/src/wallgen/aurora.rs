//! 极光：深色底 + 几道竖起的发光帘幕。
//!
//! 只用 `primitives` 的原语叠出来，结果只由 `(尺寸, seed, 基准色)` 决定，
//! 不读任何外部资源。

use crate::png::Image;

use super::primitives::{blend, cover, ellipse, pine, put, ramp, rand, RgbF};

/// 叠加发光：把 `color` 乘以强度后直接加到已有像素上。
///
/// 极光、星光这类东西是「发光」而不是「覆盖」，叠在夜色上只会变亮，
/// 不会像 `blend` 那样被底色往回拉。
pub(super) fn add(image: &mut Image, x: u32, y: u32, color: RgbF, k: f32) {
    if k <= 0.0 {
        return;
    }
    let index = (y as usize * image.width as usize + x as usize) * 4;
    let channel = |value: u8, boost: f32| {
        (value as f32 + boost * k).clamp(0.0, 255.0).round() as u8
    };
    image.pixels[index] = channel(image.pixels[index], color.r);
    image.pixels[index + 1] = channel(image.pixels[index + 1], color.g);
    image.pixels[index + 2] = channel(image.pixels[index + 2], color.b);
}

struct Curtain {
    cx: f32,
    amp: f32,
    freq: f32,
    phase: f32,
    sigma: f32,
    bottom: f32,
    len: f32,
    strength: f32,
}

/// 极光：几道竖起的极光帘幕挂在星空下，帘底最亮、往上转青紫，
/// 前景是一道几乎全黑的山脊剪影。
///
/// 真实极光是竖立的帘幕而不是一团光斑：帘子沿高度左右摆动，
/// 横向是窄核心加两侧柔光，纵向从底边向上指数衰减；帘内再叠两层
/// 不同频率的竖纹，才有一丝一丝的丝缕感。帘子越高越宽——真实极光
/// 往上是被磁场拉开的，不是一根等宽的柱子。
pub(super) fn aurora(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tau = std::f32::consts::TAU;
    let tint = (hue - 210.0) * 0.05;

    // 夜空：天顶近黑，贴地平线泛出一点靛蓝，极光才有地方衬着。
    let sky_stops = [
        (0.00, RgbF::hsl(234.0 + tint, 0.46, 0.030)),
        (0.34, RgbF::hsl(228.0 + tint, 0.42, 0.044)),
        (0.62, RgbF::hsl(216.0 + tint, 0.38, 0.066)),
        (0.86, RgbF::hsl(206.0 + tint, 0.34, 0.086)),
        (1.00, RgbF::hsl(198.0 + tint, 0.32, 0.096)),
    ];
    let star = RgbF::hsl(206.0 + tint, 0.16, 0.400);

    // 极光按真实发光光谱取色：低空氧原子发绿，往上偏青，帘顶混一点紫。
    let low = RgbF::hsl(146.0 + tint, 0.62, 0.340);
    let mid = RgbF::hsl(170.0 + tint, 0.50, 0.250);
    let high = RgbF::hsl(266.0 + tint, 0.48, 0.190);
    let glow = RgbF::hsl(118.0 + tint, 0.22, 0.480);
    let veil_color = RgbF::hsl(176.0 + tint, 0.26, 0.260);

    let ridge_far = RgbF::hsl(228.0 + tint, 0.28, 0.048);
    let ridge_near = RgbF::hsl(232.0 + tint, 0.24, 0.062);
    // 近处雪坡往下压暗，雪面才有一道从脊线落到脚下的明暗。
    let ridge_deep = RgbF::hsl(234.0 + tint, 0.22, 0.034);

    for y in 0..height {
        let ny = y as f32 / hf;
        let sky = ramp(&sky_stops, (ny / 0.80).min(1.0));
        for x in 0..width {
            put(image, x, y, sky, 1.0, seed);
        }
    }

    // 银河：一条斜过天顶的淡光带，上半片黑天才有东西可看。
    // 光带本身是柔的，亮度靠两层高频噪声打碎成星云的颗粒感。
    let mw_phase = rand(seed, 1400) * tau;
    let mw_slope = -0.30 + rand(seed, 1401) * 0.30;
    for y in 0..((0.66 * hf) as u32) {
        let ny = y as f32 / hf;
        let py = y as f32;
        let vert = (1.0 - ny / 0.66).powf(1.3);
        for x in 0..width {
            let nx = x as f32 / wf;
            let line = 0.50 + mw_slope * (nx - 0.5) + mw_phase.sin() * 0.02;
            let d = (ny - line) / 0.085;
            let core = (-d * d).exp();
            if core < 0.02 {
                continue;
            }
            let n = ((nx * 34.0 * tau + py * 0.03).sin() * 0.5 + 0.5)
                * ((nx * 83.0 * tau - py * 0.05).sin() * 0.5 + 0.5);
            add(
                image,
                x,
                y,
                veil_color,
                core * (0.30 + 0.70 * n) * vert * 0.11,
            );
        }
    }

    // 星点：稀疏几颗，亮度压得低，别跟极光抢；少数亮星带一点十字星芒。
    for k in 0..150u64 {
        let sx = rand(seed, 700 + k) * wf;
        let sy = rand(seed, 800 + k) * hf * 0.72;
        let r = (min_side * (0.0014 + rand(seed, 900 + k) * 0.0024)).max(1.0);
        let a = 0.08 + rand(seed, 1000 + k) * 0.26;
        let halo_r = r * 2.6;
        let x0 = (sx - halo_r - 1.0).max(0.0) as u32;
        let x1 = (sx + halo_r + 1.0).min(wf - 1.0) as u32;
        let y0 = (sy - halo_r - 1.0).max(0.0) as u32;
        let y1 = (sy + halo_r + 1.0).min(hf - 1.0) as u32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let d = ellipse(px as f32, py as f32, sx, sy, r, r);
                add(image, px, py, star, cover(d) * a);
                // 星点外面裹一圈柔光：一个硬边单像素挂在近黑的天上像坏点。
                let dist = d.max(0.0);
                let halo = (-(dist / (halo_r * 0.55)).powi(2)).exp();
                add(image, px, py, star, halo * a * 0.26);
            }
        }
        if rand(seed, 1150 + k) > 0.90 {
            for i in -3i32..=3 {
                let f = 1.0 - (i as f32).abs() / 4.0;
                for (ox, oy) in [(i, 0), (0, i)] {
                    let px = (sx as i32 + ox).clamp(0, wf as i32 - 1) as u32;
                    let py = (sy as i32 + oy).clamp(0, hf as i32 - 1) as u32;
                    add(image, px, py, star, f * a * 0.55);
                }
            }
        }
    }

    // 五道帘幕：中段横坐标、摆幅、摆动频率、相位、半宽、下缘高度、
    // 帘长、亮度。全部由 seed 派生，同一种子永远挂在同一片天上。
    let mut curtains = Vec::with_capacity(5);
    for k in 0..5u64 {
        let slot = 500 + k * 8;
        curtains.push(Curtain {
            cx: 0.10 + rand(seed, slot) * 0.80,
            amp: 0.026 + rand(seed, slot + 1) * 0.070,
            freq: 1.0 + rand(seed, slot + 2) * 1.4,
            phase: rand(seed, slot + 3) * tau,
            sigma: 0.014 + rand(seed, slot + 4) * 0.034,
            bottom: 0.380 + rand(seed, slot + 5) * 0.210,
            len: 0.430 + rand(seed, slot + 6) * 0.240,
            strength: 0.34 + rand(seed, slot + 7) * 0.36,
        });
    }

    for y in 0..height {
        let ny = y as f32 / hf;
        for x in 0..width {
            let nx = x as f32 / wf;
            for c in &curtains {
                // 底边不是一条水平线：横向正弦把下缘压成波浪。
                let edge = c.bottom
                    + (nx * 1.9 * tau + c.phase).sin() * 0.024
                    + (nx * 4.7 * tau + c.phase * 1.4).sin() * 0.010;
                let t = (ny - (edge - c.len)) / c.len;
                if !(0.0..1.0).contains(&t) {
                    continue;
                }
                // 横向位置随高度摆动，帘子才是弯的；再叠一个高频小摆。
                let cx = c.cx
                    + c.amp * (t * c.freq * tau + c.phase).sin()
                    + c.amp
                        * 0.30
                        * (t * c.freq * 2.6 * tau + c.phase * 1.7).sin();
                // 越高越宽：帘子往上被拉开，边缘才散得开。
                let sigma = c.sigma * (1.0 + 0.55 * t);
                let d = (nx - cx).abs();
                if d > sigma * 7.0 {
                    continue;
                }
                // 窄核心 + 一圈柔光 + 更淡的外围弥散。
                let core = (-(d / sigma).powi(2)).exp();
                let halo = (-(d / (sigma * 3.0)).powi(2)).exp() * 0.32;
                let veil = (-(d / (sigma * 6.5)).powi(2)).exp() * 0.12;
                let across = core + halo + veil;
                // 纵向：底边最亮，往上指数衰减，帘顶化进夜色。
                let along = t.powf(2.0) * (-(1.0 - t) * 0.85).exp();
                // 丝缕：两层不同频率的竖纹，帘内才有一丝一丝的层次。
                let s1 = ((nx * 23.0 * tau + c.phase * 2.0 + t * 1.6).sin()
                    * 0.5
                    + 0.5)
                    .powf(2.2);
                let s2 = ((nx * 57.0 * tau + c.phase * 3.4 + t * 3.0).sin()
                    * 0.5
                    + 0.5)
                    .powf(3.0);
                let strand = 0.34 + 0.46 * s1 + 0.26 * s2;
                let a = across * along * strand * c.strength;
                if a > 0.003 {
                    let body = ramp(&[(0.0, low), (0.55, mid), (1.0, high)], t);
                    add(image, x, y, body, a);
                    // 外围弥散偏青，帘边不是一刀切的硬边。
                    add(
                        image,
                        x,
                        y,
                        veil_color,
                        veil * along * 0.10 * c.strength,
                    );
                }
                // 帘底再压一道亮边：极光最抓眼的就是这条下缘。
                let rim = (-((t - 0.94) / 0.10).powi(2)).exp();
                let k = rim * (core + halo * 0.40) * strand * 0.55;
                if k > 0.01 {
                    add(image, x, y, glow, k);
                }
            }
        }
    }

    // 极光的光会在低空弥散：贴地平线整片天空泛一点绿，
    // 帘子之间才不是死黑一片。
    for y in 0..((0.88 * hf) as u32) {
        let ny = y as f32 / hf;
        let k = (ny / 0.88).powf(3.0) * 0.15;
        for x in 0..width {
            add(image, x, y, low, k);
        }
    }

    // 山脊：两道正弦叠加的低频起伏，远山高、近山低，都贴着画面底部。
    let f_phase = rand(seed, 1100) * tau;
    let n_phase = rand(seed, 1101) * tau;
    let mut far = vec![0.0f32; width as usize];
    let mut near = vec![0.0f32; width as usize];
    for x in 0..width {
        let u = x as f32 / wf;
        far[x as usize] = 0.700
            + (u * 2.1 * tau + f_phase).sin() * 0.034
            + (u * 5.3 * tau + f_phase * 2.0).sin() * 0.016
            + (u * 11.0 * tau + f_phase * 3.1).sin() * 0.006;
        near[x as usize] = 0.845
            + (u * 1.6 * tau + n_phase).sin() * 0.044
            + (u * 4.1 * tau + n_phase * 1.6).sin() * 0.020
            + (u * 9.0 * tau + n_phase * 2.7).sin() * 0.007;
    }
    // 雪坡上的极光反照：帘子底下那一列雪被染得更绿一点。
    let mut spill = vec![0.0f32; width as usize];
    for x in 0..width {
        let nx = x as f32 / wf;
        let mut sum = 0.0;
        for c in &curtains {
            let reach = c.sigma * 4.5;
            sum += (-((nx - c.cx) / reach).powi(2)).exp() * c.strength;
        }
        spill[x as usize] = sum.min(1.0);
    }

    for x in 0..width {
        let fy = far[x as usize];
        let ny_top = near[x as usize];
        let y0 = ((fy - 0.004) * hf).max(0.0) as u32;
        for y in y0..height {
            let py = y as f32 / hf;
            if py >= ny_top {
                let down = ((py - ny_top) / (1.0 - ny_top)).clamp(0.0, 1.0);
                put(
                    image,
                    x,
                    y,
                    ridge_near.mix(ridge_deep, down * 0.60),
                    1.0,
                    seed,
                );
                // 近处雪坡被极光染上一层很淡的绿，不至于糊成一整块黑；
                // 帘子正下方那一列再亮一点，雪面才有反照。
                let k = (1.0 - (py - ny_top) / 0.007).clamp(0.0, 1.0);
                blend(
                    image,
                    x,
                    y,
                    low,
                    k * 0.14 + spill[x as usize] * 0.12 + 0.05,
                );
            } else if py >= fy {
                put(image, x, y, ridge_far, 1.0, seed);
                let k = (1.0 - (py - fy) / 0.006).clamp(0.0, 1.0);
                blend(image, x, y, low, k * 0.10);
            }
        }
    }

    // 前景几株松影，几乎全黑，压住画面下沿。
    let tree_color = RgbF::hsl(232.0 + tint, 0.22, 0.008);
    let tree_snow = RgbF::hsl(158.0 + tint, 0.24, 0.105);
    for (i, nx0) in [0.045f32, 0.135, 0.955].iter().enumerate() {
        let h = hf * (0.22 + rand(seed, 1200 + i as u64) * 0.10);
        pine(
            image,
            nx0 * wf,
            hf * 1.06,
            h,
            tree_color,
            tree_snow,
            seed,
            1300 + i as u64 * 10,
        );
    }
}
