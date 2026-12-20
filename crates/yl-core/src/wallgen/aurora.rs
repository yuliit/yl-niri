//! 极光：深色底 + 几团大范围柔光。

use crate::png::Image;

use super::common::{blend, cover, ellipse, pine, put, ramp, rand, RgbF};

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
/// 极光：几道竖起的极光帘幕挂在星空下，帘底最亮、往上转青紫，
/// 前景是一道几乎全黑的山脊剪影。
///
/// 真实极光是竖立的帘幕而不是一团光斑：帘子沿高度左右摆动，
/// 横向是窄核心加两侧柔光，纵向从底边向上指数衰减；
/// 帘内再叠一层高频竖纹，才有一丝一丝的丝缕感。
pub(super) fn aurora(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tau = std::f32::consts::TAU;
    let tint = (hue - 210.0) * 0.05;

    // 夜空：天顶近黑，贴地平线泛出一点靛蓝，极光才有地方衬着。
    let sky_top = RgbF::hsl(232.0 + tint, 0.44, 0.014);
    let sky_low = RgbF::hsl(212.0 + tint, 0.36, 0.072);
    let star = RgbF::hsl(206.0 + tint, 0.16, 0.400);

    // 极光按真实发光光谱取色：低空氧原子发绿，往上偏青，帘顶混一点紫。
    let low = RgbF::hsl(146.0 + tint, 0.62, 0.340);
    let mid = RgbF::hsl(170.0 + tint, 0.50, 0.250);
    let high = RgbF::hsl(266.0 + tint, 0.48, 0.190);
    let glow = RgbF::hsl(118.0 + tint, 0.22, 0.480);

    let ridge_far = RgbF::hsl(228.0 + tint, 0.28, 0.040);
    let ridge_near = RgbF::hsl(232.0 + tint, 0.24, 0.030);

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

    // 四道帘幕：中段横坐标、摆幅、摆动频率、相位、半宽、下缘高度、
    // 帘长、亮度。全部由 seed 派生，同一种子永远挂在同一片天上。
    let mut curtains = Vec::with_capacity(4);
    for k in 0..4u64 {
        let slot = 500 + k * 8;
        curtains.push(Curtain {
            cx: 0.12 + rand(seed, slot) * 0.76,
            amp: 0.030 + rand(seed, slot + 1) * 0.080,
            freq: 1.1 + rand(seed, slot + 2) * 1.4,
            phase: rand(seed, slot + 3) * tau,
            sigma: 0.016 + rand(seed, slot + 4) * 0.040,
            bottom: 0.400 + rand(seed, slot + 5) * 0.200,
            len: 0.460 + rand(seed, slot + 6) * 0.220,
            strength: 0.42 + rand(seed, slot + 7) * 0.34,
        });
    }

    for y in 0..height {
        let ny = y as f32 / hf;
        let sky = sky_top.mix(sky_low, (ny / 0.74).min(1.0).powf(1.9));
        for x in 0..width {
            put(image, x, y, sky, 1.0, seed);
        }
    }

    // 星点：稀疏几颗，亮度压得低，别跟极光抢。
    for k in 0..64u64 {
        let sx = rand(seed, 700 + k) * wf;
        let sy = rand(seed, 800 + k) * hf * 0.60;
        let r = min_side * (0.0012 + rand(seed, 900 + k) * 0.0022);
        let a = 0.10 + rand(seed, 1000 + k) * 0.28;
        let x0 = (sx - r - 1.0).max(0.0) as u32;
        let x1 = (sx + r + 1.0).min(wf - 1.0) as u32;
        let y0 = (sy - r - 1.0).max(0.0) as u32;
        let y1 = (sy + r + 1.0).min(hf - 1.0) as u32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let d = ellipse(px as f32, py as f32, sx, sy, r, r);
                add(image, px, py, star, cover(d) * a);
            }
        }
    }

    for y in 0..height {
        let ny = y as f32 / hf;
        for x in 0..width {
            let nx = x as f32 / wf;
            for c in &curtains {
                // 底边不是一条水平线：横向正弦把下缘压成波浪。
                let edge = c.bottom
                    + (nx * 1.9 * tau + c.phase).sin() * 0.026
                    + (nx * 4.7 * tau + c.phase * 1.4).sin() * 0.011;
                let t = (ny - (edge - c.len)) / c.len;
                if t <= 0.0 || t >= 1.0 {
                    continue;
                }
                // 横向位置随高度摆动，帘子才是弯的。
                let cx = c.cx + c.amp * (t * c.freq * tau + c.phase).sin();
                let d = (nx - cx).abs();
                if d > c.sigma * 5.0 {
                    continue;
                }
                // 窄核心加一圈柔光：极光帘子边上总有一层弥散。
                let across = (-(d / c.sigma).powi(2)).exp()
                    + (-(d / (c.sigma * 3.2)).powi(2)).exp() * 0.30;
                // 纵向：底边最亮，往上指数衰减，帘顶化进夜色。
                let along = t.powf(1.8) * (-(1.0 - t) * 0.75).exp();
                // 丝缕：帘内一道高频竖纹，随高度缓慢错动。
                let strand = 0.42
                    + 0.58
                        * ((nx * 26.0 * tau + c.phase * 3.0 + t * 2.4).sin()
                            * 0.5
                            + 0.5)
                            .powi(2);
                let a = across * along * strand * c.strength;
                if a > 0.004 {
                    let body = ramp(&[(0.0, low), (0.55, mid), (1.0, high)], t);
                    add(image, x, y, body, a);
                }
                // 帘底再压一道亮边：极光最抓眼的就是这条下缘。
                let bottom = (-((t - 0.93) / 0.09).powi(2)).exp();
                let k = bottom * across * strand * 0.60;
                if k > 0.01 {
                    add(image, x, y, glow, k);
                }
            }
        }
    }

    // 极光的光会在低空弥散：贴地平线整片天空泛一点绿，
    // 帘子之间才不是死黑一片。
    for y in 0..((0.86 * hf) as u32) {
        let ny = y as f32 / hf;
        let k = (ny / 0.86).powf(2.4) * 0.18;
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
    for x in 0..width {
        let fy = far[x as usize];
        let ny_top = near[x as usize];
        let y0 = ((fy - 0.004) * hf).max(0.0) as u32;
        let y1 = height - 1;
        for y in y0..=y1 {
            let py = y as f32 / hf;
            if py >= ny_top {
                put(image, x, y, ridge_near, 1.0, seed);
                // 近处雪坡被极光染上一层很淡的绿，不至于糊成一整块黑。
                let k = (1.0 - (py - ny_top) / 0.007).clamp(0.0, 1.0);
                blend(image, x, y, low, k * 0.18 + 0.05);
            } else if py >= fy {
                put(image, x, y, ridge_far, 1.0, seed);
                let k = (1.0 - (py - fy) / 0.006).clamp(0.0, 1.0);
                blend(image, x, y, low, k * 0.10);
            }
        }
    }

    // 前景两株松影，几乎全黑，压住画面下沿。
    let tree_color = RgbF::hsl(232.0 + tint, 0.22, 0.008);
    let tree_tip = RgbF::hsl(150.0 + tint, 0.30, 0.060);
    for (i, nx0) in [0.045f32, 0.955].iter().enumerate() {
        let h = hf * (0.26 + rand(seed, 1200 + i as u64) * 0.08);
        pine(
            image,
            nx0 * wf,
            hf * 1.06,
            h,
            tree_color,
            tree_tip,
            seed,
            1300 + i as u64 * 10,
        );
    }
}
