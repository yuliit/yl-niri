//! 冬日小镇：两道山脊、雪原、小溪与压雪的小屋。

use crate::png::Image;

use super::common::{blend, capsule, cone, cover, pine, put, rand, RgbF};

/// 冬日小镇：2D 横版游戏的取景——两道山脊压在天边，山脚铺开一片雪原，
/// 一条小溪从山口蜿蜒到画面底边，把小镇分成左右两岸；岸上散着几栋压雪的
/// 房子，小路从底边绕上来，在溪上架一小段木桥。
///
/// 横版游戏的纵深不靠透视，靠「层」：每层压在自己的一条地平线上，前后用
/// 明度差分开。所以这里全是平涂剪影，只在雪面、水面和窗里留一点光。
pub(super) fn winter(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tint = (hue - 210.0) * 0.06;

    let sky_top = RgbF::hsl(226.0 + tint, 0.44, 0.036);
    let sky_low = RgbF::hsl(212.0 + tint, 0.32, 0.150);
    let glow = RgbF::hsl(200.0 + tint, 0.24, 0.440);
    let rock_far = RgbF::hsl(222.0 + tint, 0.34, 0.098);
    let snow_far = RgbF::hsl(210.0 + tint, 0.26, 0.370);
    let rock_near = RgbF::hsl(218.0 + tint, 0.32, 0.048);
    let snow_near = RgbF::hsl(206.0 + tint, 0.24, 0.500);
    let water = RgbF::hsl(204.0 + tint, 0.38, 0.105);
    let water_lit = RgbF::hsl(196.0 + tint, 0.34, 0.300);
    let field = RgbF::hsl(208.0 + tint, 0.22, 0.335);
    let field_deep = RgbF::hsl(214.0 + tint, 0.30, 0.115);
    let field_edge = RgbF::hsl(214.0 + tint, 0.32, 0.085);
    let path = RgbF::hsl(32.0, 0.13, 0.320);
    let path_deep = RgbF::hsl(30.0, 0.20, 0.150);
    let needle = RgbF::hsl(188.0 + tint, 0.24, 0.036);
    let pine_snow = RgbF::hsl(202.0 + tint, 0.16, 0.420);
    let wall = RgbF::hsl(214.0 + tint, 0.14, 0.076);
    let wall_warm = RgbF::hsl(216.0 + tint, 0.12, 0.094);
    let roof = RgbF::hsl(212.0 + tint, 0.16, 0.022);
    let lit = RgbF::hsl(36.0, 0.72, 0.610);
    let smoke = RgbF::hsl(210.0 + tint, 0.10, 0.260);
    let wood = RgbF::hsl(26.0, 0.24, 0.135);
    let bird = RgbF::hsl(220.0 + tint, 0.20, 0.014);
    let flake = RgbF::hsl(206.0 + tint, 0.20, 0.780);

    // 两道山脊：每座山是一个三角峰，取所有峰里最高的边，峰间自然成谷。
    // 近山的山脚正好压在雪原的地平线上，山与镇前后叠着。
    let peaks = |count: u64, base_y: f32, h_max: f32, slot: u64| {
        let mut out = vec![base_y; width as usize];
        for i in 0..count {
            let slot_x = (i as f32 + 0.5) / count as f32;
            let jitter = (rand(seed, slot + i * 3) - 0.5) * 0.14;
            let cx = (0.04 + slot_x * 0.92 + jitter).clamp(0.0, 1.0) * wf;
            let h = h_max * (0.55 + rand(seed, slot + 1 + i * 3) * 0.45);
            let half = h * hf * (0.85 + rand(seed, slot + 2 + i * 3) * 1.15);
            for (x, slot_y) in out.iter_mut().enumerate() {
                let dx = (x as f32 - cx).abs();
                if dx < half {
                    let top = base_y - h * (1.0 - dx / half);
                    if top < *slot_y {
                        *slot_y = top;
                    }
                }
            }
        }
        out
    };
    let far = peaks(4, 0.520, 0.190, 100);
    let near = peaks(3, 0.664, 0.240, 200);

    // 雪原的地平线：几处缓坡压着房子的地基，两边才有起伏。
    let ground = |nx: f32| -> f32 {
        0.706 + (nx * 3.4 + 0.5).sin() * 0.012 + (nx * 8.3 + 1.7).sin() * 0.004
    };

    for y in 0..height {
        let ny = y as f32 / hf;
        let sky = sky_top.mix(sky_low, (ny / 0.62).min(1.0).powf(1.25));
        for x in 0..width {
            let nx = x as f32 / wf;
            let mut color = sky;

            // 暮光：太阳落到山后面，只在地平线留一团冷白。
            let dxs = (nx - 0.58) * wf;
            let dys = (ny - 0.60) * hf;
            let halo = min_side * 0.48;
            let ds2 = dxs * dxs + dys * dys;
            if ds2 < halo * halo {
                let fade = 1.0 - ds2 / (halo * halo);
                color = color.over(glow, fade * fade * 0.28);
            }

            let far_y = far[x as usize];
            let near_y = near[x as usize];
            let jag = (nx * 19.0).sin() * 0.013 + (nx * 57.0).sin() * 0.006;
            let g_top = ground(nx);

            if ny >= g_top {
                let t = ((ny - g_top) / (1.0 - g_top)).clamp(0.0, 1.0);
                // 雪原：上沿亮、往下沉，起伏处压一道暗影，雪面才有坡。
                let mut snow_field = field.mix(field_deep, 0.10 + t * 0.62);
                let swell = (nx * 5.4 + 0.9).sin() * 0.5 + 0.5;
                snow_field = snow_field.mix(field_deep, swell * t * 0.22);
                // 岸线：雪原的上沿描一道深色，这一层「边」最见横版画面的功夫。
                if ny - g_top < 0.006 {
                    let k = 1.0 - (ny - g_top) / 0.006;
                    snow_field = snow_field.mix(field_edge, k * 0.50);
                }

                // 小溪：从山脚一路蜿蜒到底边，越近越宽；水边压一道亮雪。
                let sx = 0.48 + 0.11 * (t * 2.2 + 0.2).sin();
                let sh = (0.008 + 0.034 * t.powf(1.3)) * wf;
                let sd = (nx - sx).abs() * wf - sh;
                if sd < 0.0 {
                    let q = ((nx - sx).abs() * wf / sh).clamp(0.0, 1.0);
                    let ripple =
                        ((nx * 46.0 + ny * 17.0).sin() * 0.5 + 0.5).powi(4);
                    let mut w = water.mix(
                        water_lit,
                        (1.0 - q).powf(1.4) * 0.34 + ripple * 0.46,
                    );
                    w = w.mix(water, q.powf(3.0) * 0.42);
                    color = w;
                } else {
                    color = snow_field;
                    if sd < 3.0 {
                        let k = 1.0 - sd / 3.0;
                        color = color.mix(snow_near, k * 0.34);
                    }
                }
            } else if ny >= near_y {
                color = rock_near;
                let cap = (0.664 - near_y) * 0.46 + jag;
                if cap > 0.015 {
                    let a =
                        ((near_y + cap + 0.004 - ny) / 0.004).clamp(0.0, 1.0);
                    if a > 0.0 {
                        let k = ((ny - near_y) / cap).clamp(0.0, 1.0);
                        color = color.mix(snow_near, a * (0.94 - 0.22 * k));
                    }
                }
            } else if ny >= far_y {
                let below = ((ny - far_y) / (near_y - far_y).max(0.001))
                    .clamp(0.0, 1.0);
                color = rock_far.mix(rock_near, below * 0.55);
                let cap = (0.520 - far_y) * 0.60 + jag;
                if cap > 0.015 {
                    let a =
                        ((far_y + cap + 0.004 - ny) / 0.004).clamp(0.0, 1.0);
                    if a > 0.0 {
                        let k = ((ny - far_y) / cap).clamp(0.0, 1.0);
                        color = color.mix(snow_far, a * (0.94 - 0.24 * k));
                    }
                }
            }

            put(image, x, y, color, 1.5, seed);
        }
    }

    // 小路：左岸一条通到镇里，右岸一条绕过木桥上坡，另有两条短岔路把
    // 各家门连起来。折线越靠画面底边越宽，近大远小。
    let main_left: [(f32, f32); 5] = [
        (0.340, 1.020),
        (0.372, 0.952),
        (0.352, 0.884),
        (0.320, 0.822),
        (0.300, 0.796),
    ];
    let main_right: [(f32, f32); 4] = [
        (0.700, 1.020),
        (0.716, 0.950),
        (0.690, 0.912),
        (0.640, 0.900),
    ];
    let cross: [(f32, f32); 5] = [
        (0.545, 0.899),
        (0.500, 0.884),
        (0.440, 0.866),
        (0.386, 0.846),
        (0.330, 0.818),
    ];
    let to_right_house: [(f32, f32); 4] = [
        (0.690, 0.912),
        (0.742, 0.884),
        (0.780, 0.846),
        (0.790, 0.806),
    ];
    let far_pair: [(f32, f32); 3] =
        [(0.842, 0.792), (0.874, 0.776), (0.904, 0.760)];
    let left_pair: [(f32, f32); 4] = [
        (0.198, 0.766),
        (0.240, 0.774),
        (0.276, 0.788),
        (0.300, 0.796),
    ];
    for pts in [
        &main_left[..],
        &main_right[..],
        &cross[..],
        &to_right_house[..],
        &far_pair[..],
        &left_pair[..],
    ] {
        trail(image, pts, path, path_deep);
    }

    // 木桥：溪上的一段平桥，桥面压雪，两头各一根柱子扎进水里。
    let deck_y = 0.899 * hf;
    let deck_mid = 0.590 * wf;
    let deck_half = 0.045 * wf;
    let deck_thick = min_side * 0.009;
    let bx0 = (deck_mid - deck_half - 2.0).max(0.0) as u32;
    let bx1 = ((deck_mid + deck_half + 2.0).min(wf - 1.0)) as u32;
    let by0 = (deck_y - deck_thick - 2.0).max(0.0) as u32;
    let by1 = ((deck_y + min_side * 0.040).min(hf - 1.0)) as u32;
    for py in by0..=by1 {
        let fy = py as f32;
        for px in bx0..=bx1 {
            let fx = px as f32;
            let deck = ((fx - deck_mid).abs() - deck_half)
                .max((fy - deck_y).abs() - deck_thick);
            let post = {
                let left_post = capsule(
                    fx,
                    fy,
                    deck_mid - deck_half + min_side * 0.006,
                    deck_y,
                    deck_mid - deck_half + min_side * 0.006,
                    deck_y + min_side * 0.030,
                    min_side * 0.004,
                );
                let right_post = capsule(
                    fx,
                    fy,
                    deck_mid + deck_half - min_side * 0.006,
                    deck_y,
                    deck_mid + deck_half - min_side * 0.006,
                    deck_y + min_side * 0.030,
                    min_side * 0.004,
                );
                left_post.min(right_post)
            };
            let a = cover(deck.min(post));
            if a <= 0.0 {
                continue;
            }
            let mut c = wood;
            if deck <= post {
                // 木板缝：横向的深色细条，桥面才不像一块板子。
                let stripes =
                    (((fx - deck_mid) / (min_side * 0.0075)).sin() * 0.5 + 0.5)
                        .powi(3);
                c = wood.mix(roof, stripes * 0.55);
                let top = deck_y - deck_thick;
                let snow_k = ((fy - top) / (deck_thick * 1.6)).clamp(0.0, 1.0);
                c = c.mix(pine_snow, (1.0 - snow_k) * 0.50);
            }
            blend(image, px, py, c, a);
        }
    }

    // 松林分两排：后排贴着地平线，前排压到雪原上，一大一小就拉开了前后。
    let back = [
        (0.055 * wf, 0.150 * hf, 0u64),
        (0.420 * wf, 0.115 * hf, 1u64),
        (0.620 * wf, 0.125 * hf, 2u64),
        (0.690 * wf, 0.095 * hf, 3u64),
        (0.965 * wf, 0.130 * hf, 4u64),
    ];
    for (px, height, slot) in back {
        let base = ground(px / wf) * hf;
        pine(
            image,
            px,
            base,
            height,
            needle,
            pine_snow,
            seed,
            6000 + slot * 40,
        );
    }

    // 小镇：六栋压雪的房子，窗里是全画唯一的暖光。近的压住远的，一栋
    // 一栋往上叠，镇子就有了纵深。
    let houses = [
        (0.925, 0.756, 0.075, 0.044, wall),
        (0.150, 0.760, 0.095, 0.056, wall_warm),
        (0.320, 0.792, 0.110, 0.064, wall_warm),
        (0.790, 0.800, 0.100, 0.058, wall),
        (0.210, 0.935, 0.165, 0.096, wall_warm),
        (0.855, 0.980, 0.130, 0.076, wall),
    ];
    for (cx, base, w, h, shade) in houses {
        villa(
            image,
            (cx - w * 0.5) * wf,
            base * hf,
            w * wf,
            h * min_side,
            shade,
            roof,
            lit,
            smoke,
            seed,
        );
    }

    let front = [
        (0.040 * wf, 0.900 * hf, 0.240 * hf, 5u64),
        (0.425 * wf, 0.895 * hf, 0.190 * hf, 6u64),
        (0.975 * wf, 0.925 * hf, 0.210 * hf, 7u64),
    ];
    for (px, base, height, slot) in front {
        pine(
            image,
            px,
            base,
            height,
            needle,
            pine_snow,
            seed,
            6000 + slot * 40,
        );
    }

    // 小鸟：几只从右往左飞的剪影，位置错开一点才像在动。
    for i in 0..4u64 {
        let bx = (0.30 + rand(seed, 7000 + i * 3) * 0.52) * wf;
        let by = (0.185 + rand(seed, 7001 + i * 3) * 0.130) * hf;
        let size = min_side * (0.006 + rand(seed, 7002 + i * 3) * 0.005);
        draw_bird(image, bx, by, size, bird);
    }

    // 飘雪：近处几片大而虚，远处小而实，前景立刻有了纵深。
    let count = ((wf * hf / 11_000.0) as usize).clamp(60, 340) as u64;
    for i in 0..count {
        let cx = rand(seed, 8000 + i * 4) * wf;
        let cy = rand(seed, 8001 + i * 4) * hf;
        let r = min_side * (0.0009 + rand(seed, 8002 + i * 4).powi(2) * 0.0024);
        let alpha = 0.22 + rand(seed, 8003 + i * 4) * 0.55;
        let reach = r * 2.4;
        let x0 = (cx - reach).max(0.0) as u32;
        let x1 = ((cx + reach).min(wf - 1.0)) as u32;
        let y0 = (cy - reach).max(0.0) as u32;
        let y1 = ((cy + reach).min(hf - 1.0)) as u32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let dx = px as f32 - cx;
                let dy = py as f32 - cy;
                let a = cover((dx * dx + dy * dy).sqrt() - r);
                if a > 0.0 {
                    blend(image, px, py, flake, a * alpha);
                }
            }
        }
    }
}
/// 一条雪地小路：折线用胶囊并起来，宽度随画面往下变粗，近大远小。
///
/// 只画路面本身，边界靠胶囊的软边自然过渡；再叠一点横向坑洼，免得
/// 路面平得像贴纸。
pub(super) fn trail(
    image: &mut Image,
    pts: &[(f32, f32)],
    color: RgbF,
    deep: RgbF,
) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    let min_side = wf.min(hf);
    let (mut x0, mut y0, mut x1, mut y1) = (wf, hf, 0.0f32, 0.0f32);
    for (nx, ny) in pts {
        x0 = x0.min(nx * wf);
        x1 = x1.max(nx * wf);
        y0 = y0.min(ny * hf);
        y1 = y1.max(ny * hf);
    }
    let pad = min_side * 0.03;
    let x0 = (x0 - pad).max(0.0) as u32;
    let x1 = ((x1 + pad).min(wf - 1.0)) as u32;
    let y0 = (y0 - pad).max(0.0) as u32;
    let y1 = ((y1 + pad).min(hf - 1.0)) as u32;
    let seg: Vec<(f32, f32, f32, f32)> = pts
        .windows(2)
        .map(|w| (w[0].0 * wf, w[0].1 * hf, w[1].0 * wf, w[1].1 * hf))
        .collect();
    for py in y0..=y1 {
        let fy = py as f32;
        let r = min_side * (0.0035 + 0.010 * (fy / hf));
        for px in x0..=x1 {
            let fx = px as f32;
            let mut d = 1e3f32;
            for &(ax, ay, bx, by) in &seg {
                d = d.min(capsule(fx, fy, ax, ay, bx, by, r));
            }
            let a = cover(d);
            if a <= 0.0 {
                continue;
            }
            let q = (d / r + 1.0).clamp(0.0, 1.0);
            let mut c = color.mix(deep, q.powf(1.6) * 0.85);
            let bump = ((fx * 0.9).sin() * (fy * 0.7).sin()).abs();
            c = c.mix(deep, bump * 0.10);
            blend(image, px, py, c, a);
        }
    }
}
/// 一栋小别墅：墙、双坡屋顶、压着雪的屋面、烟囱与三道暖窗。
#[allow(clippy::too_many_arguments)]
pub(super) fn villa(
    image: &mut Image,
    x: f32,
    base: f32,
    w: f32,
    h: f32,
    wall: RgbF,
    roof: RgbF,
    lit: RgbF,
    smoke: RgbF,
    seed: u64,
) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    let top = base - h;
    let roof_h = h * 0.85;
    let eave = w * 0.09;
    let apex_x = x + w * 0.5;
    let apex_y = top - roof_h;
    let snow = RgbF::hsl(204.0, 0.20, 0.42);
    let x0 = (x - eave - 2.0).max(0.0) as u32;
    let x1 = ((x + w + eave + 2.0).min(wf - 1.0)) as u32;
    let y0 = (apex_y - 2.0).max(0.0) as u32;
    let y1 = (base.min(hf - 1.0)) as u32;

    let win_y = top + h * 0.50;
    let win_hw = w * 0.070;
    let win_hh = h * 0.14;
    let chim_x = x + w * 0.76;
    let chim_top = apex_y - h * 0.10;
    let chim_hw = w * 0.045;
    let chim_bottom = top + h * 0.18;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32;
            let fy = py as f32;
            let wall_d = ((fx - x - w * 0.5).abs() - w * 0.5)
                .max((fy - top - h * 0.5).abs() - h * 0.5);
            let roof_d = cone(fx - apex_x, top - fy, w * 0.5 + eave, roof_h);
            // 烟囱：屋顶右侧伸出来的一段方柱，下端埋进屋面里。
            let chim = ((fx - chim_x).abs() - chim_hw).max(
                (fy - (chim_top + chim_bottom) * 0.5).abs()
                    - (chim_bottom - chim_top) * 0.5,
            );
            let d = wall_d.min(roof_d).min(chim);
            let a = cover(d);
            if a <= 0.0 {
                continue;
            }

            let mut color = if chim < wall_d.min(roof_d) || roof_d < wall_d {
                roof
            } else {
                wall
            };

            // 屋面雪：与屋顶同顶点、更矮的一层，只盖住上半坡。
            let snow_h = roof_h * 0.62;
            let snow_d = cone(
                fx - apex_x,
                (top - fy) - (roof_h - snow_h),
                (w * 0.5 + eave) * (snow_h / roof_h) * 0.98,
                snow_h,
            );
            let sa = cover(snow_d);
            if sa > 0.0 {
                color = color.mix(snow, sa * 0.92);
            }

            // 暖窗：晕按到窗心距离衰减，窗本身是实心亮块。
            for k in 0..3u64 {
                let cx = x + w * (0.24 + 0.26 * k as f32);
                let dx = (fx - cx).abs() - win_hw;
                let dy = (fy - win_y).abs() - win_hh;
                let win = dx.max(dy);
                let glow = (-(((fx - cx) / (w * 0.30)).powi(2)
                    + ((fy - win_y) / (h * 0.40)).powi(2)))
                .exp();
                color = color.over(lit, glow * 0.30);
                let wa = cover(win);
                if wa > 0.0 {
                    color = color.mix(lit, wa * 0.92);
                }
            }

            blend(image, px, py, color, a);
        }
    }

    // 炊烟：几团越来越淡的圆，从烟囱口往上飘。
    for i in 0..6u64 {
        let t = (i as f32 + 1.0) / 6.0;
        let rise = h * 0.55 * t;
        let drift = (rand(seed, 7100 + i) - 0.5) * w * 0.30 * t;
        let r = w * (0.035 + 0.055 * t);
        let cx = chim_x + drift;
        let cy = chim_top - rise;
        let alpha = 0.30 * (1.0 - t);
        let x0 = (cx - r * 1.6).max(0.0) as u32;
        let x1 = ((cx + r * 1.6).min(wf - 1.0)) as u32;
        let y0 = (cy - r * 1.6).max(0.0) as u32;
        let y1 = ((cy + r * 1.6).min(hf - 1.0)) as u32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let dx = px as f32 - cx;
                let dy = py as f32 - cy;
                let a = cover((dx * dx + dy * dy).sqrt() - r);
                if a > 0.0 {
                    blend(image, px, py, smoke, a * alpha);
                }
            }
        }
    }
}
/// 一只远处的小鸟：两段短弧拼成一个浅浅的「V」。
pub(super) fn draw_bird(
    image: &mut Image,
    x: f32,
    y: f32,
    size: f32,
    color: RgbF,
) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    let thin = (size * 0.22).max(0.6);
    let x0 = (x - size * 1.4).max(0.0) as u32;
    let x1 = ((x + size * 1.4).min(wf - 1.0)) as u32;
    let y0 = (y - size * 0.8).max(0.0) as u32;
    let y1 = ((y + size * 0.8).min(hf - 1.0)) as u32;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32;
            let fy = py as f32;
            let d = capsule(fx, fy, x - size, y + size * 0.35, x, y, thin)
                .min(capsule(fx, fy, x, y, x + size, y + size * 0.35, thin));
            let a = cover(d);
            if a > 0.0 {
                blend(image, px, py, color, a * 0.85);
            }
        }
    }
}
