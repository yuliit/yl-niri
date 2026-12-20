//! 月夜河流：月亮挂在远山之上，河流从山口流下来。

use crate::png::Image;

use super::common::{blend, cone, cover, put, rand, RgbF};

pub(super) fn river_night(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);

    let sky_top = RgbF::hsl(hue, 0.42, 0.040);
    let sky_low = RgbF::hsl(hue + 14.0, 0.40, 0.130);
    let ridge_far = RgbF::hsl(hue + 6.0, 0.30, 0.060);
    let ridge_near = RgbF::hsl(hue + 2.0, 0.32, 0.040);
    let bank = RgbF::hsl(hue + 8.0, 0.26, 0.040);
    let water_deep = RgbF::hsl(hue + 10.0, 0.46, 0.060);
    let water_light = RgbF::hsl(hue - 16.0, 0.30, 0.50);
    let tree = RgbF::hsl(hue, 0.22, 0.024);
    let moon_disc = RgbF::hsl(hue - 30.0, 0.16, 0.86);
    let moon_crater = RgbF::hsl(hue - 30.0, 0.18, 0.55);

    // 河谷压在山脊中线处，月亮也放在同一条线上，倒影才落在河面里。
    let axis = 0.54 + (rand(seed, 1) - 0.5) * 0.10;
    let moon_x = axis;
    let moon_y = 0.19 + (rand(seed, 2) - 0.5) * 0.04;
    let moon_r = min_side * (0.045 + rand(seed, 3) * 0.012);
    let shore = 0.58;

    let far_phase = rand(seed, 4) * std::f32::consts::TAU;
    let near_phase = rand(seed, 5) * std::f32::consts::TAU;
    let mut far = Vec::with_capacity(width as usize);
    let mut near = Vec::with_capacity(width as usize);
    for x in 0..width {
        let u = x as f32 / wf;
        let wave = (u * 2.6 * std::f32::consts::TAU + far_phase).sin() * 0.020
            + (u * 6.4 * std::f32::consts::TAU + far_phase * 1.7).sin() * 0.009;
        let dip = 0.20 * (-((u - axis) / 0.115).powi(2)).exp();
        far.push(0.30 + wave + dip * 0.55);
        let wave2 = (u * 3.4 * std::f32::consts::TAU + near_phase).sin()
            * 0.024
            + (u * 8.1 * std::f32::consts::TAU + near_phase * 1.3).sin()
                * 0.010;
        near.push(0.44 + wave2 + dip);
    }

    let meander = rand(seed, 6) * 3.0;
    let river_center = |t: f32| axis + (t * 3.2 + meander).sin() * 0.020 * t;
    let river_half = |t: f32| 0.018 + 0.42 * t.powf(1.15);

    for y in 0..height {
        let ny = y as f32 / hf;
        let py = y as f32;
        let sky = sky_top.mix(sky_low, (ny / shore).min(1.0).powf(1.6));
        for x in 0..width {
            let nx = x as f32 / wf;
            let mut color = sky;

            // 月光在天空里的散射，给月亮一圈光晕。
            let dmx = (nx - moon_x) * wf;
            let dmy = (ny - moon_y) * hf;
            let halo = min_side * 0.30;
            let dm2 = dmx * dmx + dmy * dmy;
            if dm2 < halo * halo {
                let fade = 1.0 - dm2 / (halo * halo);
                color = color.over(
                    RgbF::hsl(hue - 22.0, 0.30, 0.34),
                    fade * fade * 0.30,
                );
            }

            if ny >= near[x as usize] {
                color = ridge_near;
            } else if ny >= far[x as usize] {
                color = ridge_far;
            }

            if ny >= shore {
                let t = ((ny - shore) / (1.0 - shore)).clamp(0.0, 1.0);
                let cx = river_center(t);
                let half = river_half(t);
                let off = (nx - cx).abs();
                if off <= half {
                    // 水面：靠近岸边浅、河道中间深。
                    let edge = (off / half).clamp(0.0, 1.0);
                    let mut water = water_deep.mix(sky_low, edge * 0.35);
                    // 月亮倒影：一条随涟漪抖动、越近越宽的亮带。
                    let sigma = 0.020 + 0.10 * t;
                    let drift =
                        (py / (min_side * 0.10) * std::f32::consts::TAU).sin()
                            * 0.012
                            * t;
                    let refl = (-((nx - cx - drift) / sigma).powi(2)).exp();
                    let ripple = ((py / (min_side * 0.030)
                        * std::f32::consts::TAU)
                        + (nx * 9.0).sin() * 0.8)
                        .sin()
                        * 0.5
                        + 0.5;
                    let streak = refl
                        * (0.25 + 0.75 * ripple.powi(3))
                        * (0.35 + 0.65 * t);
                    water = water.over(water_light, streak * 0.85);
                    // 细横纹把水面从一块纯色里拉出来。
                    let line =
                        (py / (min_side * 0.018) * std::f32::consts::TAU).sin();
                    water = water.mix(water_deep, line.max(0.0) * 0.14);
                    color = water;
                } else {
                    // 河岸：紧贴水面的地方被月光照亮，越往外越暗。
                    let lit =
                        (-((off - half) / (min_side * 0.05)).powi(2)).exp();
                    color = bank.over(water_light, lit * 0.10);
                }
            }

            put(image, x, y, color, 1.5, seed);
        }
    }

    // 星点：只落在远山脊线以上的天空里。
    let stars = ((wf * hf / 70_000.0) as usize).clamp(24, 260) as u64;
    for i in 0..stars {
        let sx = (rand(seed, 700 + i * 3) * wf) as u32;
        let sy = (rand(seed, 701 + i * 3) * shore * hf) as u32;
        if sx >= width || sy >= height {
            continue;
        }
        if (sy as f32) >= far[sx as usize] * hf {
            continue;
        }
        let bright = 0.20 + rand(seed, 702 + i * 3) * 0.55;
        let star = RgbF::hsl(hue - 10.0, 0.14, 0.90);
        if rand(seed, 703 + i * 3) > 0.88 {
            let r = 1.0;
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
                    let d = ((dx * dx + dy * dy) as f32).sqrt();
                    let a = (1.0 - d / 1.6).clamp(0.0, 1.0) * bright;
                    blend(image, px as u32, py as u32, star, a);
                }
            }
            let _ = r;
        } else {
            blend(image, sx, sy, star, bright);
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
    let glow = RgbF::hsl(hue - 24.0, 0.26, 0.62);
    for py in y0..=y1 {
        for px in x0..=x1 {
            let d =
                ((px as f32 - mx).powi(2) + (py as f32 - my).powi(2)).sqrt();
            if d > halo_r {
                continue;
            }
            let halo = (1.0 - d / halo_r).powi(2) * 0.55;
            blend(image, px, py, glow, halo);
            let disc = cover(d - moon_r);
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

    // 两岸的树：越高越远越小越淡，越靠下越大越黑，拉开纵深。
    let trees = 44u64;
    for i in 0..trees {
        let base_y = 0.63 + rand(seed, 900 + i * 9) * 0.36;
        let t = ((base_y - 0.63) / 0.36).clamp(0.0, 1.0);
        let left = rand(seed, 901 + i * 9) > 0.5;
        let rt = (base_y - shore) / (1.0 - shore);
        let cx = river_center(rt);
        let half = river_half(rt);
        let margin = 0.012 + rand(seed, 902 + i * 9) * 0.16;
        let tx = if left {
            cx - half - margin
        } else {
            cx + half + margin
        };
        if !(0.01..0.99).contains(&tx) {
            continue;
        }
        let h = (0.055 + rand(seed, 903 + i * 9) * 0.075) * (0.6 + 0.7 * t);
        let hw = h * hf * (0.30 + rand(seed, 904 + i * 9) * 0.10);
        let color = tree.mix(sky_low, 0.32 * (1.0 - t));
        let x_px = tx * wf;
        let y_base = base_y * hf;
        let y_apex = (base_y - h) * hf;
        let px0 = (x_px - hw).max(0.0) as u32;
        let px1 = ((x_px + hw).min(wf - 1.0)) as u32;
        let py0 = y_apex.max(0.0) as u32;
        let py1 = (y_base.min(hf - 1.0)) as u32;
        for py in py0..=py1 {
            for px in px0..=px1 {
                let d = cone(
                    px as f32 - x_px,
                    y_base - py as f32,
                    hw,
                    y_base - y_apex,
                );
                let a = cover(d);
                if a > 0.0 {
                    blend(image, px, py, color, a);
                }
            }
        }
    }
}
