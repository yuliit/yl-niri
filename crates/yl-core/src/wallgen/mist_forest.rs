//! 雾林：夜色里几重松影一层层隐进雾中。

use crate::png::Image;

use super::primitives::{blend, capsule, cover, ellipse, pine, put, rand, RgbF};

/// 雾林：一条小溪从远山流到近处，一道小路沿着溪边蜿蜒而下，
/// 两岸是几排愈远愈淡的松影，三道横向雾带把它们层层推开。
///
/// 真实雾林的画面是「一层树、一层雾」叠出来的纵深：雾把远的树洗淡，
/// 小路和溪流一路往里收，视线才有地方落。
pub(super) fn mist_forest(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tau = std::f32::consts::TAU;
    let tint = (hue - 210.0) * 0.04;

    // 天光：上方是青灰，往下压成雾白。
    let sky_top = RgbF::hsl(196.0 + tint, 0.26, 0.058);
    let sky_low = RgbF::hsl(190.0 + tint, 0.18, 0.170);
    let mist = RgbF::hsl(190.0 + tint, 0.12, 0.235);

    let hill_far = RgbF::hsl(196.0 + tint, 0.16, 0.105);

    // 四排树：远排被雾洗成灰绿，近排沉到近黑。
    let tiers: [(RgbF, RgbF, RgbF); 4] = [
        (
            RgbF::hsl(178.0 + tint, 0.18, 0.100),
            RgbF::hsl(178.0 + tint, 0.10, 0.140),
            RgbF::hsl(186.0 + tint, 0.10, 0.230),
        ),
        (
            RgbF::hsl(172.0 + tint, 0.24, 0.058),
            RgbF::hsl(172.0 + tint, 0.12, 0.105),
            RgbF::hsl(182.0 + tint, 0.10, 0.190),
        ),
        (
            RgbF::hsl(166.0 + tint, 0.28, 0.030),
            RgbF::hsl(166.0 + tint, 0.14, 0.075),
            RgbF::hsl(178.0 + tint, 0.10, 0.155),
        ),
        (
            RgbF::hsl(160.0 + tint, 0.30, 0.010),
            RgbF::hsl(160.0 + tint, 0.16, 0.055),
            RgbF::hsl(174.0 + tint, 0.12, 0.125),
        ),
    ];

    let ground = RgbF::hsl(156.0 + tint, 0.26, 0.048);
    let ground_high = RgbF::hsl(150.0 + tint, 0.22, 0.085);
    let path_far = RgbF::hsl(38.0 + tint, 0.16, 0.200);
    let path_near = RgbF::hsl(34.0 + tint, 0.20, 0.145);
    let path_edge = RgbF::hsl(70.0 + tint, 0.18, 0.120);

    // 溪水：远处灰绿、近处墨青，靠岸一圈反光。
    let water_far = RgbF::hsl(188.0 + tint, 0.20, 0.185);
    let water_near = RgbF::hsl(192.0 + tint, 0.26, 0.105);
    let water_edge = RgbF::hsl(186.0 + tint, 0.14, 0.230);

    let bank = RgbF::hsl(140.0 + tint, 0.22, 0.040);

    for y in 0..height {
        let ny = y as f32 / hf;
        let sky = sky_top.mix(sky_low, (ny / 0.52).min(1.0).powf(1.4));
        for x in 0..width {
            put(image, x, y, sky, 1.0, seed);
        }
    }

    // 雾里藏着一团天光：太阳在雾后，只在雾带上留下一片发亮的区域。
    // 远山的剪影正好压在这团光上，画面才有焦点。
    let glow_x = 0.26 + rand(seed, 62) * 0.46;
    let glow_y = 0.140 + rand(seed, 63) * 0.070;
    let glow_r = min_side * 0.36;
    let haze = RgbF::hsl(44.0 + tint, 0.26, 0.430);
    for y in 0..(0.54 * hf) as u32 {
        for x in 0..width {
            let dx = x as f32 - glow_x * wf;
            let dy = (y as f32 - glow_y * hf) * 1.5;
            let d = (dx * dx + dy * dy).sqrt();
            if d >= glow_r {
                continue;
            }
            let fade = 1.0 - d / glow_r;
            blend(image, x, y, haze, fade * fade * 0.55);
        }
    }

    // 远山：一道低缓的起伏横在画面中上部，被雾洗得很淡。
    let h_phase = rand(seed, 60) * tau;
    for x in 0..width {
        let u = x as f32 / wf;
        let top = 0.30
            + (u * 1.7 * tau + h_phase).sin() * 0.026
            + (u * 4.4 * tau + h_phase * 1.8).sin() * 0.012;
        let y0 = (top * hf).max(0.0) as u32;
        for y in y0..((0.52 * hf) as u32) {
            let py = y as f32 / hf;
            let fade = (1.0 - (py - top) / 0.20).clamp(0.0, 1.0);
            blend(image, x, y, hill_far, 0.55 + fade * 0.35);
        }
        // 山脊线一道雾白边。
        let y0 = (top * hf).max(0.0) as u32;
        for y in y0..((y0 as f32 + hf * 0.012) as u32) {
            blend(image, x, y, mist, 0.22);
        }
    }

    // 地面：从 0.55 起铺到画面底部，近处压暗。
    let g_phase = rand(seed, 61) * tau;
    for y in ((0.545 * hf) as u32)..height {
        let ny = y as f32 / hf;
        let u = ((ny - 0.545) / 0.455).clamp(0.0, 1.0);
        let ridge = 0.545 + (ny * 3.0).sin() * 0.002;
        if ny < ridge {
            continue;
        }
        let base = ground.mix(ground_high, (1.0 - u) * 0.85);
        for x in 0..width {
            let nx = x as f32 / wf;
            // 草坡的缓起伏：低频正弦轻微改明度。
            let roll = (nx * 2.2 * tau + g_phase).sin() * 0.5 + 0.5;
            put(image, x, y, base.mix(ground_high, roll * 0.10), 1.0 + roll * 0.5, seed);
        }
    }

    // 中景飘着的一层流雾：斜向的细丝，把地面和远山揉在一起。
    for y in ((0.300 * hf) as u32)..((0.680 * hf) as u32) {
        let py = y as f32 / hf;
        let fall = (-((py - 0.470) / 0.105).powi(2)).exp();
        for x in 0..width {
            let nx = x as f32 / wf;
            let wave = ((nx * 2.2 * tau + py * 5.5).sin() * 0.5 + 0.5).powf(2.2);
            blend(image, x, y, mist, fall * wave * 0.13);
        }
    }

    // 溪流：从 0.70 处靠左进来，蜿蜒向右下流到画面底部外。
    let river_pts: Vec<(f32, f32)> = vec![
        (0.400, 0.560),
        (0.462, 0.612),
        (0.404, 0.668),
        (0.452, 0.720),
        (0.548, 0.772),
        (0.626, 0.826),
        (0.588, 0.886),
        (0.660, 0.944),
        (0.742, 1.020),
    ];
    for i in 0..(river_pts.len() - 1) {
        let (ax, ay) = (river_pts[i].0 * wf, river_pts[i].1 * hf);
        let (bx, by) = (river_pts[i + 1].0 * wf, river_pts[i + 1].1 * hf);
        // 水面从远端 0.008 一路张开到近端 0.070。
        let r0 = min_side * (0.008 + 0.030 * (i as f32 / 8.0));
        let r1 = min_side * (0.008 + 0.030 * ((i + 1) as f32 / 8.0));
        let seg_len = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
        let steps = (seg_len * 1.4).ceil().max(1.0) as u32;
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let cx = ax + (bx - ax) * t;
            let cy = ay + (by - ay) * t;
            let r = r0 + (r1 - r0) * t;
            let deep = water_far.mix(water_near, (cy / hf - 0.55) / 0.45);
            let x0 = (cx - r - 3.0).max(0.0) as u32;
            let x1 = (cx + r + 3.0).min(wf - 1.0) as u32;
            let y0 = (cy - r - 3.0).max(0.0) as u32;
            let y1 = (cy + r + 3.0).min(hf - 1.0) as u32;
            for py in y0..=y1 {
                for px in x0..=x1 {
                    let d = ellipse(px as f32, py as f32, cx, cy, r * 1.55, r);
                    let a = cover(d);
                    if a <= 0.0 {
                        continue;
                    }
                    blend(image, px, py, bank, a);
                    let inner = cover(d + r * 0.28);
                    if inner > 0.0 {
                        blend(image, px, py, deep, inner);
                    }
                    // 岸线反光：只留水面上沿一小条。
                    let rim = (-((d + r * 0.34) / (r * 0.20)).powi(2)).exp();
                    blend(image, px, py, water_edge, rim * a * 0.35);
                }
            }
        }
    }

    // 小路：从溪边近处岔出，沿画面右侧蜿蜒走到下方，一路收窄。
    let path_pts: Vec<(f32, f32)> = vec![
        (0.640, 0.560),
        (0.700, 0.600),
        (0.760, 0.646),
        (0.724, 0.700),
        (0.790, 0.752),
        (0.880, 0.806),
        (0.836, 0.868),
        (0.916, 0.930),
        (0.980, 1.020),
    ];
    for i in 0..(path_pts.len() - 1) {
        let (ax, ay) = (path_pts[i].0 * wf, path_pts[i].1 * hf);
        let (bx, by) = (path_pts[i + 1].0 * wf, path_pts[i + 1].1 * hf);
        let r0 = min_side * (0.006 + 0.026 * (i as f32 / 8.0));
        let r1 = min_side * (0.006 + 0.026 * ((i + 1) as f32 / 8.0));
        let seg_len = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
        let steps = (seg_len * 1.4).ceil().max(1.0) as u32;
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let cx = ax + (bx - ax) * t;
            let cy = ay + (by - ay) * t;
            let r = r0 + (r1 - r0) * t;
            let body = path_far.mix(path_near, (cy / hf - 0.55) / 0.45);
            let x0 = (cx - r - 2.0).max(0.0) as u32;
            let x1 = (cx + r + 2.0).min(wf - 1.0) as u32;
            let y0 = (cy - r - 2.0).max(0.0) as u32;
            let y1 = (cy + r + 2.0).min(hf - 1.0) as u32;
            for py in y0..=y1 {
                for px in x0..=x1 {
                    let d = ellipse(px as f32, py as f32, cx, cy, r, r * 0.72);
                    let a = cover(d);
                    if a <= 0.0 {
                        continue;
                    }
                    blend(image, px, py, body, a);
                    // 路缘：外圈薄薄一层深色，踩秃的土边。
                    let rim = (-((d + r * 0.18) / (r * 0.24)).powi(2)).exp();
                    blend(image, px, py, path_edge, rim * a * 0.40);
                }
            }
        }
    }

    // 四排树：远排先画，近排后画，排间各夹一道雾。
    struct Tier {
        nx0: f32,
        nx1: f32,
        base: f32,
        height: f32,
        step: f32,
    }
    let tiers_geo = [
        Tier {
            nx0: 0.02,
            nx1: 0.98,
            base: 0.585,
            height: 0.115,
            step: 0.052,
        },
        Tier {
            nx0: 0.02,
            nx1: 0.98,
            base: 0.660,
            height: 0.170,
            step: 0.062,
        },
        Tier {
            nx0: 0.02,
            nx1: 0.98,
            base: 0.760,
            height: 0.245,
            step: 0.078,
        },
        Tier {
            nx0: 0.02,
            nx1: 0.98,
            base: 0.900,
            height: 0.330,
            step: 0.100,
        },
    ];
    for (k, tier) in tiers_geo.iter().enumerate() {
        let (color, snow, tip) = tiers[k];
        let jitter = rand(seed, 600 + k as u64) * 0.5;
        let mut x = tier.nx0 + jitter * tier.step;
        let mut idx = 0u64;
        while x <= tier.nx1 {
            let h = hf
                * tier.height
                * (0.78 + rand(seed, 700 + k as u64 * 10 + idx) * 0.44);
            let base = hf
                * (tier.base + rand(seed, 800 + k as u64 * 10 + idx) * 0.024);
            // 树别长到路和溪上：这两块位置直接跳过。
            let nx = x;
            let on_path = nx > 0.62 && nx < 0.99;
            let on_river = nx > 0.34 && nx < 0.78;
            if !(on_path && k >= 2) && !(on_river && k >= 3) {
                pine(
                    image,
                    nx * wf,
                    base,
                    h,
                    color,
                    snow,
                    seed,
                    900 + k as u64 * 10 + idx,
                );
                // 树梢一点雾白，愈远的树浸在雾里愈明显。
                let y = base - h;
                let r = hf * 0.014;
                let x0 = (nx * wf - r).max(0.0) as u32;
                let x1 = (nx * wf + r).min(wf - 1.0) as u32;
                let tip_a = 0.22 - 0.05 * k as f32;
                for px in x0..=x1 {
                    let d = ellipse(px as f32, y, nx * wf, y, r, r * 0.55);
                    let a = cover(d) * tip_a;
                    for py in (y - r).max(0.0) as u32
                        ..=(y + r).min(hf - 1.0) as u32
                    {
                        blend(image, px, py, tip, a);
                    }
                }
            }
            idx += 1;
            x += tier.step
                * (0.82 + rand(seed, 1000 + k as u64 * 10 + idx) * 0.36);
        }
        // 排间雾带：远排后面厚、近排前面薄。
        let band_y = tier.base + 0.012;
        let band_h = if k < 2 {
            0.055
        } else if k == 2 {
            0.038
        } else {
            0.028
        };
        let thick = match k {
            0 => 0.44,
            1 => 0.34,
            2 => 0.18,
            _ => 0.09,
        };
        for y in ((band_y - band_h) * hf).max(0.0) as u32
            ..((band_y + band_h * 1.6) * hf).min(hf - 1.0) as u32
        {
            let py = y as f32 / hf;
            let fall = (-((py - band_y) / band_h).powi(2)).exp();
            for x in 0..width {
                let nx = x as f32 / wf;
                // 雾带横向也有起伏，不是一条笔直的横条。
                let wave = 0.70
                    + 0.30
                        * ((nx * 3.1 * tau + k as f32 * 1.7).sin() * 0.5 + 0.5);
                blend(image, x, y, mist, fall * wave * thick);
            }
        }
    }

    // 光柱：雾后的天光穿过树隙，斜斜落进林间，雾才有「被照亮」的实感。
    for i in 0..4u64 {
        let ang = 1.02 + rand(seed, 1200 + i) * 0.46;
        let gx = glow_x * wf;
        let gy = glow_y * hf;
        let len = hf * 1.05;
        let ex = gx + ang.cos() * len;
        let ey = gy + ang.sin() * len;
        let r = min_side * (0.010 + rand(seed, 1210 + i) * 0.014);
        let strength = 0.045 + rand(seed, 1220 + i) * 0.045;
        let x0 = (gx.min(ex) - r * 3.0).max(0.0) as u32;
        let x1 = (gx.max(ex) + r * 3.0).min(wf - 1.0) as u32;
        let y0 = (gy.min(ey) - r * 3.0).max(0.0) as u32;
        let y1 = (gy.max(ey) + r * 3.0).min(hf - 1.0) as u32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let d = capsule(px as f32, py as f32, gx, gy, ex, ey, r);
                if d > r * 3.0 {
                    continue;
                }
                let across = (-(d / (r * 1.6)).powi(2)).exp();
                let along = (1.0 - (py as f32 - gy) / (ey - gy)).clamp(0.0, 1.0);
                let a = across * along.powf(1.5) * strength;
                if a > 0.004 {
                    blend(image, px, py, haze, a);
                }
            }
        }
    }

    // 前景一道薄雾压在画面最下方，把地面和小路末端收进雾里。
    for y in ((0.90 * hf) as u32)..height {
        let py = y as f32 / hf;
        let fall = ((py - 0.90) / 0.10).clamp(0.0, 1.0).powf(1.6);
        for x in 0..width {
            blend(image, x, y, mist, fall * 0.16);
        }
    }
}