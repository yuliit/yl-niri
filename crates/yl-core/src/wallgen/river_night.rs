//! 月河：月亮挂在远山之上，一条河横着蜿蜒穿过山谷，水面浮着月光。
//!
//! 只用 `primitives` 的原语叠出来，结果只由 `(尺寸, seed, 基准色)` 决定，
//! 不读任何外部资源。

use crate::png::Image;

use super::primitives::{blend, cone, cover, put, ramp, rand, RgbF};

/// 一株针叶树的剪影：几层锥冠叠成塔形，底下接着树干。
fn fir(image: &mut Image, x: f32, base: f32, h: f32, tiers: u32, color: RgbF) {
    let half = h * 0.26;
    let x0 = (x - half - 2.0).max(0.0) as u32;
    let x1 = (x + half + 2.0).min(image.width as f32 - 1.0) as u32;
    let y0 = (base - h - 2.0).max(0.0) as u32;
    let y1 = base.min(image.height as f32 - 1.0) as u32;
    let last = tiers.saturating_sub(1).max(1) as f32;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32;
            let fy = py as f32;
            let mut d = 1e3f32;
            for t in 0..tiers {
                let f = t as f32 / last;
                let tier_base = base - h * (0.06 + 0.62 * f);
                let tier_h = h * (0.45 - 0.06 * t as f32);
                let tier_half = half * (1.0 - 0.18 * f);
                d = d.min(cone(fx - x, tier_base - fy, tier_half, tier_h));
            }
            let a = cover(d);
            if a > 0.0 {
                blend(image, px, py, color, a);
            }
        }
    }
}

/// 月河：天顶近黑、贴地平线泛靛青；两道山脊横在中上部，月亮挂在山脊上
/// 方；河从画面一侧横着蜿蜒到另一侧，河道中心线随 x 起伏，宽度也略有呼
/// 吸。月亮那一列的水面上浮着一条被涟漪切碎的月光带，近岸是浅滩、远处是
/// 被月光压暗的沙滩，两岸各有一排树影。
pub(super) fn river_night(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tau = std::f32::consts::TAU;
    let tint = (hue - 210.0) * 0.04;

    // 夜空：越贴地平线越亮，像被月光和地面反光托起来。
    let sky_stops = [
        (0.00, RgbF::hsl(228.0 + tint, 0.44, 0.028)),
        (0.30, RgbF::hsl(224.0 + tint, 0.42, 0.050)),
        (0.55, RgbF::hsl(216.0 + tint, 0.40, 0.080)),
        (0.78, RgbF::hsl(208.0 + tint, 0.36, 0.106)),
        (1.00, RgbF::hsl(202.0 + tint, 0.32, 0.126)),
    ];

    let ridge_far = RgbF::hsl(214.0 + tint, 0.34, 0.058);
    let ridge_near = RgbF::hsl(220.0 + tint, 0.30, 0.038);
    let haze = RgbF::hsl(206.0 + tint, 0.30, 0.132);

    let moon_x = 0.26 + rand(seed, 1) * 0.48;
    let moon_y = 0.150 + rand(seed, 2) * 0.050;
    let moon_r = min_side * (0.040 + rand(seed, 3) * 0.010);
    let moon_disc = RgbF::hsl(hue - 24.0 + tint, 0.08, 0.900);
    let moon_crater = RgbF::hsl(hue - 24.0 + tint, 0.12, 0.600);
    let moon_glow = RgbF::hsl(hue - 16.0 + tint, 0.24, 0.600);
    let star_color = RgbF::hsl(hue - 10.0 + tint, 0.12, 0.900);

    // 两道山脊：低频起伏叠高频细碎，像被风蚀过的山棱。
    let far_phase = rand(seed, 4) * tau;
    let near_phase = rand(seed, 5) * tau;
    let mut far = vec![0.0f32; width as usize];
    let mut near = vec![0.0f32; width as usize];
    for x in 0..width {
        let u = x as f32 / wf;
        let far_y = 0.368
            + (u * 2.2 * tau + far_phase).sin() * 0.028
            + (u * 5.4 * tau + far_phase * 1.7).sin() * 0.012
            + (u * 11.0 * tau + far_phase * 2.9).sin() * 0.005;
        far[x as usize] = far_y;
        // 近脊永远压在远脊下面，两道山才有前后关系。
        near[x as usize] = far_y
            + 0.052
            + (u * 1.7 * tau + near_phase).sin() * 0.020
            + (u * 4.2 * tau + near_phase * 1.5).sin() * 0.009
            + (u * 9.0 * tau + near_phase * 2.4).sin() * 0.004;
    }

    // 河：横穿画面，中心线随 x 蜿蜒，宽度也略有呼吸。
    let river_base = 0.650;
    let meander_amp = 0.070 + rand(seed, 6) * 0.026;
    let meander_freq = 1.0 + rand(seed, 7) * 0.45;
    let phase_a = rand(seed, 8) * tau;
    let phase_b = rand(seed, 9) * tau;
    let phase_c = rand(seed, 10) * tau;
    let center = |nx: f32| {
        river_base
            + (nx * meander_freq * tau + phase_a).sin() * meander_amp
            + (nx * meander_freq * 2.4 * tau + phase_b).sin()
                * meander_amp
                * 0.32
    };
    let half_w =
        |nx: f32| 0.048 + 0.012 * (nx * 1.3 * tau + phase_c).sin() + 0.012 * nx;

    let land = RgbF::hsl(hue + 16.0 + tint, 0.24, 0.052);
    let land_high = RgbF::hsl(hue + 8.0 + tint, 0.20, 0.092);
    let bank_lit = RgbF::hsl(hue - 4.0 + tint, 0.18, 0.170);
    let water_deep = RgbF::hsl(hue + 14.0 + tint, 0.46, 0.082);
    let water_shallow = RgbF::hsl(hue + 4.0 + tint, 0.28, 0.148);
    // 水面的天空反照：越靠近远岸越亮，水才有纵深。
    let water_sky = RgbF::hsl(hue + 2.0 + tint, 0.32, 0.215);
    let water_light = RgbF::hsl(hue - 22.0 + tint, 0.22, 0.620);
    let tree_dark = RgbF::hsl(hue + 2.0 + tint, 0.20, 0.016);

    // 谷地不是一条直线切下去：从近脊线再往下让出一段坡，边界跟着山形起伏。
    let valley_off = 0.030;

    for y in 0..height {
        let ny = y as f32 / hf;
        let py = y as f32;
        for x in 0..width {
            let nx = x as f32 / wf;
            let mut color = ramp(&sky_stops, (ny / 0.46).min(1.0));

            // 月光在天空里的散射，给月亮一圈光晕。
            let dmx = (nx - moon_x) * wf;
            let dmy = (ny - moon_y) * hf;
            let halo = min_side * 0.26;
            let dm2 = dmx * dmx + dmy * dmy;
            if dm2 < halo * halo {
                let fade = 1.0 - dm2 / (halo * halo);
                color = color.over(moon_glow, fade * fade * 0.26);
            }

            // 山脊：近脊压远脊，脊线上留一道被月光擦亮的边。
            if ny >= near[x as usize] {
                let rim = (1.0 - (ny - near[x as usize]) / (min_side * 0.006))
                    .clamp(0.0, 1.0);
                color = ridge_near.over(moon_glow, rim * rim * 0.10);
            } else if ny >= far[x as usize] {
                let span = (near[x as usize] - far[x as usize]).max(1e-3);
                let fade = ((ny - far[x as usize]) / span).clamp(0.0, 1.0);
                color = ridge_far.mix(haze, fade * 0.45);
            }

            // 谷地：远处亮、近处暗，上沿跟着近脊的起伏，不是一条直线。
            let valley_top = near[x as usize] + valley_off;
            if ny >= valley_top {
                let u =
                    ((ny - valley_top) / (1.0 - valley_top)).clamp(0.0, 1.0);
                let roll = (nx * 2.6 * tau + phase_b).sin() * 0.5 + 0.5;
                color =
                    land.mix(land_high, (1.0 - u) * 0.55 * (0.4 + 0.6 * roll));
                // 谷底贴地的一层薄雾，把山脚和地面接起来。
                let mist = (-((ny - valley_top) / 0.055).powi(2)).exp();
                color = color.over(haze, mist * 0.12);
            }

            // 河：横向蜿蜒的水带。
            let c = center(nx);
            let hw = half_w(nx);
            let d = (ny - c) / hw;
            if d.abs() <= 1.0 {
                let edge = d.abs();
                // 远岸（上半）反照天空，近岸（下半）更沉。
                let up = ((c - ny) / hw).clamp(0.0, 1.0);
                let mut water = water_deep
                    .mix(water_shallow, edge.powf(1.6) * 0.50)
                    .mix(water_sky, up.powf(2.2) * 0.50);
                // 月光带：只在月亮那一列附近亮，涟漪把它切成碎光。
                let sigma = 0.075 + 0.050 * hw;
                let col = (-((nx - moon_x) / sigma).powi(2)).exp();
                let ripple = ((py / (min_side * 0.024) * tau)
                    + (nx * 12.0).sin() * 1.4)
                    .sin()
                    * 0.5
                    + 0.5;
                let streak = col * (0.20 + 0.80 * ripple.powi(2));
                water = water.over(water_light, streak * 0.50);
                // 顺流方向拉长的细纹，把水面从一块纯色里拉出来。
                let line = ((py / (min_side * 0.016) * tau)
                    + (nx * 6.5).sin() * 0.9)
                    .sin();
                water = water.mix(water_deep, line.max(0.0) * 0.16);
                // 涟漪尖峰上的点状反光。
                let glint = ripple.powf(7.0) * col * (1.0 - edge * 0.45);
                water = water.over(water_light, glint * 0.60);
                // 远岸水线：贴岸一条细亮的反光，水面边界才清楚。
                let far_line = (-((up - 0.94) / 0.10).powi(2)).exp();
                water = water.over(water_sky, far_line * 0.55);
                // 近岸浅滩：水色变淡，露出沙底。
                let shallow = (-((edge - 0.88) / 0.15).powi(2)).exp();
                water = water.mix(water_shallow, shallow * 0.45);
                color = water;
            } else {
                // 河岸：贴水一圈被月光照亮，越往外越暗。
                let gap = (d.abs() - 1.0) * hw * hf;
                let lit = (-(gap / (min_side * 0.030)).powi(2)).exp();
                color = color.over(bank_lit, lit * 0.26);
            }

            put(image, x, y, color, 1.4, seed);
        }
    }

    // 星点：只落在远山脊线以上的天空里，零星几颗亮一些。
    let stars = ((wf * hf / 60_000.0) as usize).clamp(28, 300) as u64;
    for i in 0..stars {
        let sx = (rand(seed, 700 + i * 3) * wf) as u32;
        let sy = (rand(seed, 701 + i * 3) * 0.36 * hf) as u32;
        if sx >= width || sy >= height {
            continue;
        }
        if (sy as f32) >= far[sx as usize] * hf - 1.0 {
            continue;
        }
        let bright = 0.14 + rand(seed, 702 + i * 3) * 0.44;
        let span = 1.1 + rand(seed, 703 + i * 3) * 0.7;
        // 星点带一圈柔光：一个孤零零的硬亮点贴在近黑的天上，看着像坏点。
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let px = sx as i32 + dx;
                let py = sy as i32 + dy;
                if px < 0 || py < 0 {
                    continue;
                }
                if px as u32 >= width || py as u32 >= height {
                    continue;
                }
                let dd = ((dx * dx + dy * dy) as f32).sqrt();
                let a = (1.0 - dd / (span + 0.9)).clamp(0.0, 1.0) * bright;
                if a > 0.0 {
                    blend(image, px as u32, py as u32, star_color, a);
                }
            }
        }
        // 少数亮星再拉一道很淡的十字星芒。
        if rand(seed, 704 + i * 3) > 0.88 {
            for j in -2i32..=2 {
                let f = 1.0 - (j as f32).abs() / 3.0;
                for (ox, oy) in [(j, 0), (0, j)] {
                    if ox == 0 && oy == 0 {
                        continue;
                    }
                    let px = sx as i32 + ox;
                    let py = sy as i32 + oy;
                    if px < 0 || py < 0 {
                        continue;
                    }
                    if px as u32 >= width || py as u32 >= height {
                        continue;
                    }
                    blend(
                        image,
                        px as u32,
                        py as u32,
                        star_color,
                        f * bright * 0.40,
                    );
                }
            }
        }
    }

    // 月亮：柔光 + 实心圆盘 + 几块环形山。
    let halo_r = moon_r * 3.2;
    let mx = moon_x * wf;
    let my = moon_y * hf;
    let x0 = (mx - halo_r).max(0.0) as u32;
    let x1 = ((mx + halo_r).min(wf - 1.0)) as u32;
    let y0 = (my - halo_r).max(0.0) as u32;
    let y1 = ((my + halo_r).min(hf - 1.0)) as u32;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let dd =
                ((px as f32 - mx).powi(2) + (py as f32 - my).powi(2)).sqrt();
            if dd > halo_r {
                continue;
            }
            blend(image, px, py, moon_glow, (1.0 - dd / halo_r).powi(2) * 0.55);
            let disc = cover(dd - moon_r);
            if disc > 0.0 {
                let mut surface = moon_disc;
                for c in 0..5u64 {
                    let cx = mx + (rand(seed, 800 + c) - 0.5) * moon_r * 1.2;
                    let cy = my + (rand(seed, 810 + c) - 0.5) * moon_r * 1.2;
                    let rr = moon_r * (0.10 + rand(seed, 820 + c) * 0.18);
                    let cd = ((px as f32 - cx).powi(2)
                        + (py as f32 - cy).powi(2))
                    .sqrt();
                    surface = surface.mix(moon_crater, cover(cd - rr) * 0.45);
                }
                blend(image, px, py, surface, disc);
            }
        }
    }

    // 远岸的针叶林：沿河的上缘排开，远小近大，拉开纵深。
    let bank_trees = 26u64;
    for i in 0..bank_trees {
        let nx = 0.02
            + (i as f32 / bank_trees as f32) * 0.96
            + (rand(seed, 900 + i) - 0.5) * 0.020;
        if !(0.01..0.99).contains(&nx) {
            continue;
        }
        let top = (center(nx) - half_w(nx)) * hf;
        let h = hf * (0.045 + rand(seed, 910 + i) * 0.055);
        let tone = tree_dark.mix(haze, rand(seed, 920 + i) * 0.14);
        fir(image, nx * wf, top + hf * 0.004, h, 3, tone);
    }

    // 近岸的芦苇与小树：站在下缘上，稍稍探进水面，形成前景。
    let reeds = 34u64;
    for i in 0..reeds {
        let nx = rand(seed, 950 + i);
        let bot = (center(nx) + half_w(nx)) * hf;
        let h = hf * (0.020 + rand(seed, 960 + i) * 0.034);
        let tone = tree_dark.mix(land, rand(seed, 970 + i) * 0.35);
        fir(image, nx * wf, bot + hf * 0.003, h, 2, tone);
    }

    // 前景滩地：把画面底部压成一片近黑的岸，顶边随水岸起伏。
    // 没有这一层，河以下就是一大块空着的平滩，视线收不住。
    let fg = RgbF::hsl(hue + 4.0, 0.26, 0.020);
    let fg_phase = rand(seed, 600) * tau;
    let fg_top = |nx: f32| {
        0.836
            + (nx * 1.2 * tau + fg_phase).sin() * 0.022
            + (nx * 3.6 * tau + fg_phase * 1.6).sin() * 0.010
            + (nx * 8.0 * tau + fg_phase * 2.4).sin() * 0.004
    };
    for y in ((0.770 * hf) as u32)..height {
        let ny = y as f32 / hf;
        for x in 0..width {
            let nx = x as f32 / wf;
            let top = fg_top(nx);
            if ny < top {
                continue;
            }
            // 滩面往下越沉，靠近观者的一侧完全没进夜色。
            let down = ((ny - top) / (1.0 - top)).clamp(0.0, 1.0);
            let tone = fg.mix(tree_dark, down * 0.50);
            // 岸顶擦一道很淡的月光边，前景才不是一块死黑。
            let rim =
                (1.0 - (ny - top) / (0.0055_f32.max(1.0 / hf))).clamp(0.0, 1.0);
            let color = tone.over(bank_lit, rim * rim * 0.22);
            put(image, x, y, color, 1.4, seed);
        }
    }

    // 滩面草纹：稀疏几笔竖着的细草。整块近黑的滩如果不给一点纹理，
    // 看着就像贴上去的一块板，不像地。
    let grass = fg.mix(land, 0.60);
    let strokes = (width as u64 / 3).max(12);
    for i in 0..strokes {
        let gx = rand(seed, 660 + i * 3) * wf;
        let gy0 = fg_top(gx / wf) * hf + rand(seed, 661 + i * 3) * hf * 0.11;
        let len = hf * (0.006 + rand(seed, 662 + i * 3) * 0.016);
        let tilt = (rand(seed, 663 + i * 3) - 0.5) * 0.55;
        for s in 0..len as u32 {
            let px = gx.round() as i32 + (s as f32 * tilt) as i32;
            let py = gy0.round() as i32 + s as i32;
            if px < 0 || py < 0 {
                continue;
            }
            if px as u32 >= width || py as u32 >= height {
                continue;
            }
            let fade = 1.0 - s as f32 / len.max(1.0);
            blend(image, px as u32, py as u32, grass, 0.55 * fade);
        }
    }

    // 前景芦苇：几丛高的立在滩沿上，剪影挡在河面上，画面才立得住。
    let fg_reeds = 9u64;
    for i in 0..fg_reeds {
        let nx = 0.03
            + (i as f32 / fg_reeds as f32) * 0.94
            + (rand(seed, 620 + i) - 0.5) * 0.060;
        if !(0.01..0.99).contains(&nx) {
            continue;
        }
        let top = fg_top(nx) * hf;
        let h = hf * (0.052 + rand(seed, 630 + i) * 0.062);
        let tone = fg.mix(tree_dark, 0.20 + rand(seed, 640 + i) * 0.30);
        fir(image, nx * wf, top + hf * 0.004, h, 2, tone);
    }
}
