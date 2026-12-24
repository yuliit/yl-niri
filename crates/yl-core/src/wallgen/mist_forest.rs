//! 雾林：夜色里几重松影一层层隐进雾中。
//!
//! 只用 `primitives` 的原语叠出来，结果只由 `(尺寸, seed, 基准色)` 决定，
//! 不读任何外部资源。

use crate::png::Image;

use super::primitives::{blend, capsule, cover, ellipse, put, rand, RgbF};

/// 一株针叶树。
///
/// 树形不是几个三角叠起来的，而是「整体往上收 + 每根枝条垂下来」的锯齿
/// 包络：每层枝条底端宽、顶端窄，层与层之间收进去一小截。远看是一棵冷杉，
/// 近看边缘是一层层枝梢，而不是一叠圆锥。树脚收成一段树干，树才立得住；
/// 轮廓内侧压一道浅色，雾光从背后透过来，剪影才不会是一块死黑。
#[allow(clippy::too_many_arguments)]
fn fir(
    image: &mut Image,
    x: f32,
    base: f32,
    height: f32,
    half: f32,
    lean: f32,
    color: RgbF,
    rim: RgbF,
    seed: u64,
    slot: u64,
) {
    if height < 2.0 || half < 0.5 {
        return;
    }
    let wf = image.width as f32;
    let hf = image.height as f32;
    let trunk_w = (height * 0.022).max(0.8);
    let trunk_h = height * 0.18;
    let bark = color.mix(
        RgbF {
            r: 0.0,
            g: 0.0,
            b: 0.0,
        },
        0.45,
    );
    // 枝条层数、相位、粗细起伏每株都不一样，一排树才不会像复印出来的。
    let branches = (height / 30.0).clamp(2.5, 7.0) + rand(seed, slot + 1) * 1.5;
    let phase = rand(seed, slot + 2) * 2.0;
    let wobble = 0.03 + rand(seed, slot + 3) * 0.06;
    let pad = half + lean.abs() + 3.0;
    let x0 = (x - pad).max(0.0) as u32;
    let x1 = (x + pad).min(wf - 1.0) as u32;
    let y0 = (base - height - 2.0).max(0.0) as u32;
    let y1 = base.min(hf - 1.0) as u32;
    if x1 < x0 || y1 < y0 {
        return;
    }

    for py in y0..=y1 {
        let fy = py as f32;
        let up = base - fy;
        if up < 0.0 {
            continue;
        }
        let t = (up / height).clamp(0.0, 1.0);
        let cx = x + lean * t;
        // 整体收窄：越往上越细。
        let taper = (1.0 - t).powf(1.05);
        // 锯齿包络：一层枝条从顶端窄到底端宽。
        let s = t * branches + phase;
        let tooth = s - s.floor();
        let saw = 0.55 + 0.45 * (1.0 - tooth).powf(1.40);
        // 树脚收成树干：最下面一小段里宽度迅速收到零。
        let skirt = (up / trunk_h).clamp(0.0, 1.0);
        let wob = 1.0 + wobble * (t * 5.0 + phase).sin();

        for px in x0..=x1 {
            let fx = px as f32;
            let trunk = capsule(
                fx,
                fy,
                x,
                base,
                x + lean * 0.13,
                base - trunk_h,
                trunk_w,
            );
            let ta = cover(trunk);
            if ta > 0.0 {
                blend(image, px, py, bark, ta);
            }
            let w = (half * taper * saw * skirt * wob).max(0.0)
                + trunk_w * (1.0 - skirt);
            let dx = (fx - cx).abs();
            let a = cover(dx - w);
            if a <= 0.0 {
                continue;
            }
            blend(image, px, py, color, a);
            // 轮廓内侧一道浅色：雾里的光从背后透过来，树缘才不发死。
            let edge = w - dx;
            let glow = (-(edge / 1.5).powi(2)).exp() * (0.05 + 0.22 * t);
            blend(image, px, py, rim, glow * a);
        }
    }
}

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
    // 树脚压暗的地面：比草坡再沉一点。
    let soil_shadow = RgbF::hsl(152.0 + tint, 0.26, 0.028);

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
        let soil = ground.mix(ground_high, (1.0 - u) * 0.85);
        for x in 0..width {
            let nx = x as f32 / wf;
            // 草坡的缓起伏：低频正弦轻微改明度。
            let roll = (nx * 2.2 * tau + g_phase).sin() * 0.5 + 0.5;
            put(
                image,
                x,
                y,
                soil.mix(ground_high, roll * 0.10),
                1.0 + roll * 0.5,
                seed,
            );
        }
    }

    // 中景飘着的一层流雾：斜向的细丝，把地面和远山揉在一起。
    for y in ((0.300 * hf) as u32)..((0.680 * hf) as u32) {
        let py = y as f32 / hf;
        let fall = (-((py - 0.470) / 0.105).powi(2)).exp();
        for x in 0..width {
            let nx = x as f32 / wf;
            let wave =
                ((nx * 2.2 * tau + py * 5.5).sin() * 0.5 + 0.5).powf(2.2);
            blend(image, x, y, mist, fall * wave * 0.13);
        }
    }

    // 溪流：一条连续曲线，从远山脚下拐进画面，一路变宽流到底部外。
    //
    // 中心线与半宽都只由「这一行的 y」决定，逐行画出左右边界，所以拐弯处
    // 是平滑的曲线，不会像逐段拼接那样出现鼓包和折返。
    let river_y0 = 0.515;
    let river_y1 = 1.045;
    let river_phase = rand(seed, 70) * tau;
    let river_amp = 0.040 + rand(seed, 71) * 0.026;
    let river_hw = |py: f32| {
        let u = ((py / hf - river_y0) / (river_y1 - river_y0)).clamp(0.0, 1.0);
        min_side * (0.0100 + 0.050 * u.powf(1.20))
    };
    let river_cx = |py: f32| {
        let u = ((py / hf - river_y0) / (river_y1 - river_y0)).clamp(0.0, 1.0);
        wf * (0.615 + river_amp * (u * 2.2 * tau + river_phase).sin()
            - 0.150 * u.powf(1.2))
    };
    let river = |px: f32, py: f32| (px - river_cx(py)).abs() - river_hw(py);

    let y_begin = (river_y0 * hf).max(0.0) as u32;
    let y_end = (river_y1 * hf).min(hf).max(0.0) as u32;
    for y in y_begin..y_end {
        let py = y as f32 + 0.5;
        let hw = river_hw(py);
        let cx = river_cx(py);
        let u = ((py / hf - river_y0) / (river_y1 - river_y0)).clamp(0.0, 1.0);
        // 远处的水溶进雾里，近处的水沉成墨青。
        let deep = water_far
            .mix(water_near, u)
            .mix(mist, (1.0 - u / 0.22).clamp(0.0, 1.0) * 0.55);
        let x0 = (cx - hw - 5.0).max(0.0) as u32;
        let x1 = (cx + hw + 5.0).min(wf - 1.0) as u32;
        if x1 < x0 {
            continue;
        }
        for x in x0..=x1 {
            let dd = river(x as f32 + 0.5, py);
            let a = cover(-dd);
            if a <= 0.0 {
                // 岸：水线外一小圈踩湿的泥色。
                let shore = (-((dd - 1.6) / 2.6).powi(2)).exp();
                if shore > 0.02 {
                    blend(image, x, y, bank, shore * 0.55);
                }
                continue;
            }
            blend(image, x, y, deep, a);
            // 水面中间略亮：天光落在水里。
            let inner =
                (1.0 - (dd.abs() / hw.max(1.0)).clamp(0.0, 1.0)).powf(1.4);
            blend(image, x, y, water_edge, inner * a * 0.10);
            // 水流：细碎的亮纹顺着河道往下走。
            let ripple =
                ((u * 11.0 * tau - inner * 1.2).sin() * 0.5 + 0.5).powf(3.0);
            blend(image, x, y, water_edge, ripple * inner * a * 0.13);
            // 水线：水与岸交界一道浅色。
            let rim = (-(dd / 1.5).powi(2)).exp();
            blend(image, x, y, water_edge, rim * a * 0.45);
        }
    }

    // 小路：同一条曲线的画法，从左侧草地斜着走到溪边，再一路收到画面下方。
    let path_phase = river_phase + 1.9;
    let path_y0 = 0.560;
    let path_y1 = 1.045;
    let path_hw = |py: f32| {
        let u = ((py / hf - path_y0) / (path_y1 - path_y0)).clamp(0.0, 1.0);
        min_side * (0.0090 + 0.034 * u.powf(1.25))
    };
    let path_cx = |py: f32| {
        let u = ((py / hf - path_y0) / (path_y1 - path_y0)).clamp(0.0, 1.0);
        wf * (0.195
            + 0.028 * (u * 1.9 * tau + path_phase).sin()
            + 0.245 * u.powf(1.45))
    };
    let path = |px: f32, py: f32| (px - path_cx(py)).abs() - path_hw(py);

    let rut_dark = path_near.mix(bank, 0.55);
    let p_begin = (path_y0 * hf).max(0.0) as u32;
    let p_end = (path_y1 * hf).min(hf).max(0.0) as u32;
    for y in p_begin..p_end {
        let py = y as f32 + 0.5;
        let hw = path_hw(py);
        let cx = path_cx(py);
        let u = ((py / hf - path_y0) / (path_y1 - path_y0)).clamp(0.0, 1.0);
        let pave = path_far.mix(path_near, u);
        let x0 = (cx - hw - 5.0).max(0.0) as u32;
        let x1 = (cx + hw + 5.0).min(wf - 1.0) as u32;
        if x1 < x0 {
            continue;
        }
        for x in x0..=x1 {
            let dd = path(x as f32 + 0.5, py);
            let a = cover(-dd);
            if a <= 0.0 {
                // 路边：土色往外渗一点，草边就没那么齐整。
                let edge = (-((dd - 1.2) / 2.2).powi(2)).exp();
                if edge > 0.02 {
                    blend(image, x, y, path_edge, edge * 0.24);
                }
                continue;
            }
            blend(image, x, y, pave, a);
            // 两条车辙：中间一道草埂，两侧各压暗一条。
            let r = (hw * 0.52).max(1.0);
            let off = (dd + r).abs().min((dd - r).abs());
            let rut = (-(off / (hw * 0.20).max(1.0)).powi(2)).exp();
            blend(image, x, y, rut_dark, rut * a * 0.32);
            // 车轮压出来的干土色，路面才不是一块平板。
            let wear = ((u * 9.0 * tau + dd / hw.max(1.0)).sin() * 0.5 + 0.5)
                .powf(4.0);
            blend(image, x, y, path_edge, wear * a * 0.10);
            // 碎石：确定性撒点，越近越明显。
            let speck = rand(seed ^ 0x51ED_2701, (y as u64) * 4099 + x as u64);
            if speck > 0.975 {
                let sa = (speck - 0.975) / 0.025;
                blend(image, x, y, water_edge, sa * a * 0.18);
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
            nx0: 0.0,
            nx1: 1.0,
            base: 0.585,
            height: 0.105,
            step: 0.046,
        },
        Tier {
            nx0: 0.0,
            nx1: 1.0,
            base: 0.690,
            height: 0.150,
            step: 0.062,
        },
        Tier {
            nx0: 0.0,
            nx1: 1.0,
            base: 0.795,
            height: 0.200,
            step: 0.090,
        },
        Tier {
            nx0: 0.0,
            nx1: 1.0,
            base: 0.925,
            height: 0.275,
            step: 0.150,
        },
    ];
    for (k, tier) in tiers_geo.iter().enumerate() {
        let (color, rim, tip) = tiers[k];
        let jitter = rand(seed, 600 + k as u64) * 0.5;
        let mut x = tier.nx0 + jitter * tier.step;
        let mut idx = 0u64;
        while x <= tier.nx1 {
            let slot = 700 + k as u64 * 64 + idx;
            let h = hf * tier.height * (0.74 + rand(seed, slot) * 0.58);
            let by = hf * (tier.base + (rand(seed, slot + 1) - 0.5) * 0.030);
            let bx = x * wf;
            let hw = h * (0.18 + rand(seed, slot + 2) * 0.12);
            let lean = (rand(seed, slot + 3) - 0.5) * h * 0.20;
            // 树不长在水里、路上：树心离得太近就跳过，岸边留出一道空隙。
            let near_water =
                river(bx, by) < hw * 0.6 + hw * 1.15 + min_side * 0.006;
            let near_path =
                path(bx, by) < hw * 0.6 + hw * 0.75 + min_side * 0.006;
            if !near_water && !near_path {
                // 树脚压暗：树和地面之间要有一块影子才咬得住。
                let sh_r = hw * 1.7;
                let sh_y = by + hf * 0.004;
                let sx0 = (bx - sh_r).max(0.0) as u32;
                let sx1 = (bx + sh_r).min(wf - 1.0) as u32;
                let sy0 = (sh_y - hf * 0.012).max(0.0) as u32;
                let sy1 = (sh_y + hf * 0.010).min(hf - 1.0) as u32;
                if sx1 >= sx0 && sy1 >= sy0 {
                    for py in sy0..=sy1 {
                        for px in sx0..=sx1 {
                            let d = ellipse(
                                px as f32,
                                py as f32,
                                bx,
                                sh_y,
                                sh_r,
                                hf * 0.012,
                            );
                            let a = cover(d) * 0.55;
                            if a > 0.0 {
                                blend(image, px, py, soil_shadow, a);
                            }
                        }
                    }
                }
                fir(image, bx, by, h, hw, lean, color, rim, seed, slot);
                // 树梢一点雾白，愈远的树浸在雾里愈明显。
                let ty = by - h;
                let tr = hf * 0.014;
                let tx0 = (bx - tr).max(0.0) as u32;
                let tx1 = (bx + tr).min(wf - 1.0) as u32;
                let tip_a = 0.18 - 0.04 * k as f32;
                for px in tx0..=tx1 {
                    let d = ellipse(px as f32, ty, bx, ty, tr, tr * 0.55);
                    let a = cover(d) * tip_a;
                    for py in (ty - tr).max(0.0) as u32
                        ..=(ty + tr).min(hf - 1.0) as u32
                    {
                        blend(image, px, py, tip, a);
                    }
                }
            }
            idx += 1;
            x += tier.step
                * (0.78 + rand(seed, 1000 + k as u64 * 64 + idx) * 0.42);
        }
        // 排间雾带：远排后面厚、近排前面薄。
        let band_y = tier.base + 0.012;
        let band_h = if k < 2 {
            0.030
        } else if k == 2 {
            0.024
        } else {
            0.020
        };
        let thick = match k {
            0 => 0.34,
            1 => 0.26,
            2 => 0.14,
            _ => 0.08,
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
                let along =
                    (1.0 - (py as f32 - gy) / (ey - gy)).clamp(0.0, 1.0);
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
