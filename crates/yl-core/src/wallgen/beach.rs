//! 沙滩：俯瞰一条斜穿画面的海岸线。
//!
//! 和「暮色」刻意拉开距离：这里没有太阳、没有地平线，也不画人。画面左上
//! 是越往外越深的静水，几道浪线带着泡沫一层层推上岸；右下是潮水刚退过的
//! 湿沙，再往下过渡到干沙。沙面上散着几枚贝壳与卵石，岸边生着几簇海草，
//! 湿沙里留了一串脚印——细节都落在水与沙的层次上，而不是靠几个小人。

use crate::png::Image;

use super::primitives::{blend, capsule, cover, ellipse, put, rand, RgbF};

const TAU: f32 = std::f32::consts::TAU;

/// 一枚卵石：扁椭圆作石身，顶部再压一小片受光的亮面。
fn pebble(
    image: &mut Image,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    body: RgbF,
    light: RgbF,
) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    let x0 = (cx - rx - 1.0).max(0.0) as u32;
    let x1 = (cx + rx + 1.0).min(wf - 1.0) as u32;
    let y0 = (cy - ry - 1.0).max(0.0) as u32;
    let y1 = (cy + ry + 1.0).min(hf - 1.0) as u32;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32;
            let fy = py as f32;
            let a = cover(ellipse(fx, fy, cx, cy, rx, ry));
            if a <= 0.0 {
                continue;
            }
            blend(image, px, py, body, a * 0.85);
            // 顶部一小片亮面：光从左上方来，石头才不是一块黑斑。
            let hi = cover(ellipse(
                fx,
                fy,
                cx - rx * 0.20,
                cy - ry * 0.45,
                rx * 0.52,
                ry * 0.34,
            ));
            blend(image, px, py, light, hi * a * 0.40);
        }
    }
}

/// 一枚扇贝：半椭圆作壳面，几道从壳根放射出去的纹路。
fn shell(
    image: &mut Image,
    cx: f32,
    cy: f32,
    r: f32,
    body: RgbF,
    groove: RgbF,
) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    let x0 = (cx - r * 1.35).max(0.0) as u32;
    let x1 = (cx + r * 1.35).min(wf - 1.0) as u32;
    let y0 = (cy - r * 1.05).max(0.0) as u32;
    let y1 = (cy + r * 0.55).min(hf - 1.0) as u32;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32;
            let fy = py as f32;
            let a = cover(ellipse(fx, fy, cx, cy, r * 1.18, r * 0.88));
            if a <= 0.0 {
                continue;
            }
            blend(image, px, py, body, a * 0.60);
            let mut g = 0.0f32;
            for k in 0..4u64 {
                let ang = 1.00 + k as f32 * 0.38;
                let ex = cx + ang.cos() * r * 1.08;
                let ey = cy - ang.sin() * r * 0.82;
                g = g.max(cover(capsule(
                    fx,
                    fy,
                    cx,
                    cy,
                    ex,
                    ey,
                    (r * 0.055).max(0.7),
                )));
            }
            blend(image, px, py, groove, g * a * 0.34);
        }
    }
}

/// 一簇海草：几根细长的叶片从同一点向外斜着抽出去。
fn grass_tuft(
    image: &mut Image,
    cx: f32,
    base_y: f32,
    height: f32,
    color: RgbF,
    seed: u64,
    slot: u64,
) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    for k in 0..5u64 {
        // 叶片与竖直方向的夹角，左右散开；再抖一点，草才不整齐。
        let lean =
            -0.95 + k as f32 * 0.48 + (rand(seed, slot + k) - 0.5) * 0.30;
        let len = height * (0.50 + rand(seed, slot + 8 + k) * 0.50);
        let ex = cx + lean.sin() * len * 0.85;
        let ey = base_y - lean.cos() * len;
        let r = (height * 0.030).max(0.8);
        let x0 = (cx.min(ex) - r - 1.0).max(0.0) as u32;
        let x1 = (cx.max(ex) + r + 1.0).min(wf - 1.0) as u32;
        let y0 = (base_y.min(ey) - r - 1.0).max(0.0) as u32;
        let y1 = (base_y.max(ey) + r + 1.0).min(hf - 1.0) as u32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let a =
                    cover(capsule(px as f32, py as f32, cx, base_y, ex, ey, r));
                if a > 0.0 {
                    blend(image, px, py, color, a);
                }
            }
        }
    }
}

/// 一个脚印：前掌一片、脚跟一片，下缘补一道浅亮边当作被沙埋住的立体感。
fn footprint(
    image: &mut Image,
    cx: f32,
    cy: f32,
    r: f32,
    dark: RgbF,
    rim: RgbF,
) {
    let parts = [
        (0.0f32, -r * 0.30, r * 1.00, r * 0.82),
        (0.0f32, r * 0.95, r * 0.72, r * 0.58),
    ];
    let wf = image.width as f32;
    let hf = image.height as f32;
    for &(ox, oy, rx, ry) in &parts {
        let ex = cx + ox;
        let ey = cy + oy;
        let x0 = (ex - rx - 1.0).max(0.0) as u32;
        let x1 = (ex + rx + 1.0).min(wf - 1.0) as u32;
        let y0 = (ey - ry - 1.0).max(0.0) as u32;
        let y1 = (ey + ry + 1.0).min(hf - 1.0) as u32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let fx = px as f32;
                let fy = py as f32;
                let a = cover(ellipse(fx, fy, ex, ey, rx, ry));
                if a <= 0.0 {
                    continue;
                }
                // 踩下去的窝：比周围湿沙暗一点。
                blend(image, px, py, dark, a * 0.16);
                // 窝的下缘堆起一圈沙，稍亮。
                let edge = cover(ellipse(
                    fx,
                    fy,
                    ex,
                    ey + ry * 0.70,
                    rx * 0.92,
                    ry * 0.34,
                ));
                blend(image, px, py, rim, edge * a * 0.06);
            }
        }
    }
}

/// 沙滩：一条从左上斜到右下的海岸线，把画面分成深水与沙岸两半。
pub(super) fn beach(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tint = (hue - 210.0) * 0.04;

    // 水从外到里由深蓝绿转成浅青，沙从湿到干由暗转暖。全部由基准色的
    // 色相挪一段角度得到，所以换主题时水沙会一起偏色。
    let deep = RgbF::hsl(200.0 + tint, 0.44, 0.078);
    let body = RgbF::hsl(190.0 + tint, 0.42, 0.128);
    let shallow = RgbF::hsl(180.0 + tint, 0.40, 0.185);
    let swell = RgbF::hsl(196.0 + tint, 0.30, 0.250);
    let foam = RgbF::hsl(184.0 + tint, 0.14, 0.430);
    let wet = RgbF::hsl(32.0 + tint, 0.30, 0.142);
    let wet_lit = RgbF::hsl(40.0 + tint, 0.26, 0.232);
    let dry = RgbF::hsl(42.0 + tint, 0.26, 0.198);
    let dry_hi = RgbF::hsl(50.0 + tint, 0.22, 0.268);
    let pebble_c = RgbF::hsl(210.0 + tint, 0.10, 0.082);
    let pebble_hi = RgbF::hsl(210.0 + tint, 0.10, 0.200);
    let shell_c = RgbF::hsl(30.0 + tint, 0.20, 0.340);
    let shell_g = RgbF::hsl(28.0 + tint, 0.18, 0.120);
    let grass_c = RgbF::hsl(84.0 + tint, 0.22, 0.115);
    let foot_c = RgbF::hsl(200.0 + tint, 0.10, 0.048);
    let foot_hi = RgbF::hsl(45.0 + tint, 0.20, 0.280);

    // 海岸线：随 x 缓慢抬高的斜线，叠几层正弦让岸缘自然起伏。
    let phase = rand(seed, 3) * TAU;
    let slope = 0.40 + rand(seed, 4) * 0.18;
    let shore_at = |u: f32| {
        0.18 + slope * u
            + (u * 1.6 * TAU + phase).sin() * 0.036
            + (u * 3.8 * TAU + phase * 2.1).sin() * 0.013
            + (u * 8.1 * TAU + phase * 0.6).sin() * 0.005
    };

    for y in 0..height {
        let ny = y as f32 / hf;
        for x in 0..width {
            let nx = x as f32 / wf;
            let shore = shore_at(nx);
            let d = ny - shore;
            let mut color;
            if d < 0.0 {
                // 水：按离岸的深度从浅青过渡到深蓝绿。
                let depth = -d;
                let t = (depth / 0.32).min(1.0).powf(0.75);
                color = shallow.mix(body, (t * 1.8).min(1.0));
                color = color.mix(deep, (t * t * 1.6).min(1.0));
                // 涌浪：沿等深线的一条条细长明暗带，横向慢慢游走。
                let w = (depth * 110.0 + (nx * 2.2 * TAU + phase).sin() * 2.4)
                    .sin();
                color = color.over(swell, (w * 0.5 + 0.5) * 0.030);
                // 近岸一圈浅水被抬亮，是沙滩边那抹 turquoise。
                let near = (-(depth / 0.045).powi(2)).exp();
                color = color.mix(shallow, near * 0.35);
                // 泡沫浪线：几条贴着等深线的软带，越近岸越白越细。
                for k in 0..4u64 {
                    let bd = 0.020 + k as f32 * 0.030;
                    let wob =
                        (nx * 3.4 * TAU + phase + k as f32 * 1.7).sin() * 0.011;
                    let th = 0.007 + k as f32 * 0.0035;
                    let band = (-((depth - bd - wob) / th).powi(2)).exp();
                    let fade = 0.45
                        + 0.55
                            * (nx * 2.0 * TAU + k as f32 * 2.3 + phase)
                                .sin()
                                .abs();
                    let strength = 0.34 - k as f32 * 0.055;
                    color = color.mix(foam, band * fade * strength);
                }
                // 贴岸的一道碎浪，最白最薄。
                let swash = (-((depth - 0.004) / 0.006).powi(2)).exp();
                color = color.mix(foam, swash * 0.45);
            } else {
                // 沙：从湿沙过渡到干沙。
                let dry_t = ((d - 0.045) / 0.085).clamp(0.0, 1.0);
                color = wet.mix(dry, dry_t.powf(0.8));
                // 湿沙上贴着岸的一道反光。
                let refl = (-((d - 0.016) / 0.012).powi(2)).exp();
                color = color.over(wet_lit, refl * 0.10);
                // 潮痕：平行于岸线的细纹，湿沙上密、干沙上疏。
                let u = (ny - slope * nx) * 58.0;
                let rip = (u + phase * 1.7).sin();
                color = color.over(
                    dry_hi,
                    (rip * 0.5 + 0.5) * 0.022 * (1.0 - dry_t * 0.6),
                );
                // 干沙上的大尺度起伏，让沙面不是一整块平色。
                let drift = ((nx * 1.3 * TAU + phase).sin()
                    + (ny * 2.1 * TAU + phase * 1.3).sin())
                    * 0.5;
                color = color.over(dry_hi, (drift * 0.5 + 0.5) * 0.020 * dry_t);
            }
            // 四角压暗一点，画面才沉得住。
            let vx = (nx - 0.5) * 2.0;
            let vy = (ny - 0.5) * 2.0;
            let vig = 1.0 - 0.22 * (vx * vx + vy * vy).min(1.0);
            color = RgbF {
                r: color.r * vig,
                g: color.g * vig,
                b: color.b * vig,
            };
            put(image, x, y, color, 1.0, seed);
        }
    }

    // 沙面上的卵石：散在湿沙到干沙之间，大小朝向各不相同。
    for k in 0..9u64 {
        let slot = 600 + k * 5;
        let u = 0.10 + rand(seed, slot) * 0.88;
        let shore = shore_at(u);
        let cx = u * wf;
        let cy = (shore + 0.06 + rand(seed, slot + 1) * 0.30).min(0.97) * hf;
        let r = min_side * (0.009 + rand(seed, slot + 2) * 0.012);
        let rx = r * (1.0 + rand(seed, slot + 3) * 0.6);
        let ry = r * (0.70 + rand(seed, slot + 4) * 0.40);
        pebble(image, cx, cy, rx, ry, pebble_c, pebble_hi);
    }

    // 几枚被浪推上来的贝壳。
    for k in 0..3u64 {
        let slot = 700 + k * 6;
        let u = 0.20 + rand(seed, slot) * 0.70;
        let shore = shore_at(u);
        let cx = u * wf;
        let cy = (shore + 0.05 + rand(seed, slot + 1) * 0.12).min(0.95) * hf;
        let r = min_side * (0.016 + rand(seed, slot + 2) * 0.012);
        shell(image, cx, cy, r, shell_c, shell_g);
    }

    // 岸边的海草丛。
    for k in 0..3u64 {
        let slot = 800 + k * 9;
        let u = 0.12 + rand(seed, slot) * 0.76;
        let shore = shore_at(u);
        let cx = u * wf;
        let h = min_side * (0.035 + rand(seed, slot + 2) * 0.040);
        // 草叶朝上长，把基部往沙里挪一个草高，叶尖才不会探进水里。
        let base = (shore + 0.02 + h / hf + rand(seed, slot + 1) * 0.03) * hf;
        grass_tuft(image, cx, base, h, grass_c, seed, slot);
    }

    // 一串从岸边往沙里走的脚印，左右交替。
    let trail_start = 0.15 + rand(seed, 900) * 0.25;
    let step = 0.028;
    let dir = if rand(seed, 901) > 0.5 { 1.0 } else { -1.0 };
    let fr = min_side * 0.016;
    for k in 0..7u64 {
        let u = trail_start + dir * k as f32 * step;
        if !(0.05..0.95).contains(&u) {
            continue;
        }
        let shore = shore_at(u);
        let side = if k % 2 == 0 { -1.0 } else { 1.0 };
        let margin = 0.018 + side * 0.006 + (rand(seed, 902 + k) - 0.5) * 0.004;
        let cx = u * wf;
        let cy = (shore + margin) * hf;
        footprint(image, cx, cy, fr, foot_c, foot_hi);
    }
}
