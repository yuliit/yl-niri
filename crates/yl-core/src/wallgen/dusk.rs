//! 暮色：自上而下的天光渐变 + 一枚低悬的日晕。
//!
//! 只用 `primitives` 的原语叠出来，结果只由 `(尺寸, seed, 基准色)` 决定，
//! 不读任何外部资源。

use crate::png::Image;

use super::primitives::{
    blend, capsule, cover, ellipse, put, ramp, rand, RgbF,
};

/// 一株枯树剪影：主干略弯，五根枝条左右岔开，末端再分小杈。
///
/// 只用胶囊叠线段，远看是一棵冬天的树，近看也不会露出圆锥或圆球的痕迹。
pub(super) fn bare_tree(
    image: &mut Image,
    x: f32,
    base: f32,
    height: f32,
    color: RgbF,
    seed: u64,
    slot: u64,
) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    let lean = (rand(seed, slot) - 0.5) * 0.24;
    let mut segs: Vec<(f32, f32, f32, f32, f32)> = Vec::with_capacity(16);

    // 主干分两段：下段粗、上段细，整体朝一侧微弯。
    let mid = (x + lean * height * 0.40, base - height * 0.50);
    segs.push((x, base, mid.0, mid.1, height * 0.042));
    let top = (mid.0 + lean * height * 0.35, base - height * 0.84);
    segs.push((mid.0, mid.1, top.0, top.1, height * 0.024));

    // 五根枝条：从主干中上部左右岔出，越往上越短。
    for k in 0..5u64 {
        let f = 0.38 + k as f32 * 0.11;
        let sx = x + (mid.0 - x) * f.min(1.0) + lean * height * 0.06;
        let sy = base - height * (0.40 + k as f32 * 0.10);
        let dir = if k % 2 == 0 { 1.0 } else { -1.0 };
        let ang = 0.52 + rand(seed, slot + 20 + k) * 0.46;
        let len = height * (0.30 - k as f32 * 0.032);
        let ex = sx + dir * len * ang.sin();
        let ey = sy - len * ang.cos();
        segs.push((sx, sy, ex, ey, height * 0.011));
        // 末梢再分一根小杈，剪影才不是一把扫帚。
        let bx = ex + dir * len * 0.42 * (ang * 0.45).sin();
        let by = ey - len * 0.42 * (ang * 0.45).cos();
        segs.push((ex, ey, bx, by, height * 0.007));
    }
    // 一根朝上的顶梢，树冠不至于塌下去。
    segs.push((
        top.0,
        top.1,
        top.0 + lean * height * 0.18,
        base - height * 1.04,
        height * 0.013,
    ));

    let (mut x0, mut x1) = (wf, 0.0f32);
    let (mut y0, mut y1) = (hf, 0.0f32);
    for &(ax, ay, bx, by, r) in &segs {
        x0 = x0.min(ax - r - 2.0).min(bx - r - 2.0);
        x1 = x1.max(ax + r + 2.0).max(bx + r + 2.0);
        y0 = y0.min(ay - r - 2.0).min(by - r - 2.0);
        y1 = y1.max(ay + r + 2.0).max(by + r + 2.0);
    }
    let x0 = x0.max(0.0) as u32;
    let x1 = x1.min(wf - 1.0) as u32;
    let y0 = y0.max(0.0) as u32;
    let y1 = y1.min(hf - 1.0) as u32;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let mut d = 1e3f32;
            for &(ax, ay, bx, by, r) in &segs {
                d = d.min(capsule(px as f32, py as f32, ax, ay, bx, by, r));
            }
            let a = cover(d);
            if a > 0.0 {
                blend(image, px, py, color, a);
            }
        }
    }
}
/// 暮色：太阳正落到山脊后面，天空从靛蓝一路烧到橙金，
/// 几道被夕阳从下方照亮的云横在天上，前景是两层山脊与一株枯树剪影。
///
/// 暮色的关键是「地平线那一圈暖光」：太阳本体不大，但贴地一层大范围
/// 暖光把整条地平线烘亮，云的下缘被这道光从底下打亮，山脊只剩剪影。
pub(super) fn dusk(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tau = std::f32::consts::TAU;
    let tint = (hue - 210.0) * 0.06;

    // 天顶到地平线的七个色标：靛蓝→紫→玫→橙→金，明度一路抬升。
    let stops = [
        (0.00, RgbF::hsl(236.0 + tint, 0.52, 0.038)),
        (0.26, RgbF::hsl(254.0 + tint, 0.46, 0.088)),
        (0.48, RgbF::hsl(288.0 + tint, 0.38, 0.150)),
        (0.64, RgbF::hsl(320.0 + tint, 0.44, 0.215)),
        (0.78, RgbF::hsl(4.0 + tint, 0.58, 0.300)),
        (0.90, RgbF::hsl(26.0 + tint, 0.68, 0.335)),
        (1.00, RgbF::hsl(40.0 + tint, 0.58, 0.270)),
    ];

    let sun_x = 0.24 + rand(seed, 7) * 0.50;
    let sun_y = 0.700 + (rand(seed, 8) - 0.5) * 0.022;
    let sun_r = min_side * (0.026 + rand(seed, 9) * 0.010);
    let sun_core = RgbF::hsl(46.0 + tint, 0.72, 0.560);
    let sun_halo = RgbF::hsl(34.0 + tint, 0.62, 0.330);

    let cloud_dark = RgbF::hsl(272.0 + tint, 0.34, 0.042);
    let cloud_lit = RgbF::hsl(16.0 + tint, 0.50, 0.240);
    let cloud_rim = RgbF::hsl(40.0 + tint, 0.62, 0.360);

    struct Cloud {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        tilt_c: f32,
        tilt_s: f32,
        alpha: f32,
        // 两块附着的云团：在旋转坐标系里的偏移与缩放，把椭圆拉成不规则的一团。
        lobes: [(f32, f32, f32); 2],
    }

    // 六道横躺的云：最后两道更薄更宽，是被夕阳拉长的高云。
    let mut clouds = Vec::with_capacity(6);
    for k in 0..6u64 {
        let slot = 300 + k * 6;
        let thin = k >= 4;
        let tilt = (rand(seed, slot + 4) - 0.5) * 0.10;
        clouds.push(Cloud {
            cx: 0.08 + rand(seed, slot) * 0.84,
            cy: 0.13 + rand(seed, slot + 1) * 0.46,
            rx: min_side
                * (0.12 + rand(seed, slot + 2) * 0.26)
                * if thin { 1.7 } else { 1.0 },
            ry: min_side
                * (0.011 + rand(seed, slot + 3) * 0.016)
                * if thin { 0.45 } else { 1.0 },
            tilt_c: tilt.cos(),
            tilt_s: tilt.sin(),
            alpha: if thin { 0.60 } else { 0.88 },
            lobes: [
                (
                    (rand(seed, slot + 5) - 0.5) * 0.55,
                    (rand(seed, slot + 6) - 0.5) * 0.40,
                    0.40 + rand(seed, slot + 7) * 0.35,
                ),
                (
                    (rand(seed, slot + 8) - 0.5) * 0.70,
                    (rand(seed, slot + 9) - 0.5) * 0.30,
                    0.30 + rand(seed, slot + 10) * 0.30,
                ),
            ],
        });
    }

    for y in 0..height {
        let ny = y as f32 / hf;
        let sky = ramp(&stops, (ny / 0.80).min(1.0));
        for x in 0..width {
            let nx = x as f32 / wf;
            let mut color = sky;

            // 地平线暖光：横向铺得宽、纵向压得窄，贴着太阳那一线最亮。
            let band = (-((ny - sun_y) / 0.090).powi(2)).exp()
                * (-((nx - sun_x) / 0.46).powi(2)).exp();
            color = color.over(sun_halo, band * 0.20);
            // 太阳上方的光柱：落日贴着地平线时，尘埃把光拉成一条竖柱。
            let pillar = (-((nx - sun_x) / 0.030).powi(2)).exp()
                * (-((ny - (sun_y - 0.09)) / 0.075).powi(2)).exp();
            color = color.over(sun_halo, pillar * 0.18);
            // 贴地一层很淡的暖雾，把远山和天空接上，地平线才不生硬。
            let mist = (-((ny - 0.760) / 0.045).powi(2)).exp();
            color =
                color.over(RgbF::hsl(24.0 + tint, 0.42, 0.230), mist * 0.14);
            // 太阳本体：中心亮、边缘略沉，才像一轮落日而不是一个光点。
            let dx = (nx - sun_x) * wf;
            let dy = (ny - sun_y) * hf;
            let ds = (dx * dx + dy * dy).sqrt();
            if ds < sun_r + 1.0 {
                let limb = (1.0 - (ds / sun_r).powi(4)).clamp(0.0, 1.0);
                let disc = sun_halo.mix(sun_core, 0.40 + 0.60 * limb);
                color = color.mix(disc, cover(ds - sun_r));
            }
            // 云：上缘暗、下缘被夕阳照亮，离太阳越近越亮，下缘镶一道金边。
            if ny < 0.84 {
                for c in &clouds {
                    let dx = (nx - c.cx) * wf;
                    let dy = (ny - c.cy) * hf;
                    let ux = dx * c.tilt_c + dy * c.tilt_s;
                    let uy = -dx * c.tilt_s + dy * c.tilt_c;
                    // 云边不做硬边：往外按指数化开，云才是软的。
                    let soft = |d: f32, ry: f32| {
                        if d < 0.0 {
                            1.0
                        } else {
                            (-(d / (ry * 0.32)).powi(2)).exp()
                        }
                    };
                    // 主椭圆再叠两块小云团，轮廓才不是一颗规整的蛋。
                    let mut a =
                        soft(ellipse(ux, uy, 0.0, 0.0, c.rx, c.ry), c.ry);
                    for (ox, oy, sc) in c.lobes {
                        let lrx = c.rx * sc;
                        let lry = c.ry * sc;
                        let d = ellipse(ux, uy, ox * c.rx, oy * c.ry, lrx, lry);
                        a = a.max(soft(d, lry));
                    }
                    if a < 0.02 {
                        continue;
                    }
                    let v = (uy / c.ry).clamp(-1.0, 1.0);
                    let lit = ((v + 1.0) * 0.5).powf(2.2);
                    let prox = (-((nx - sun_x) / 0.30).powi(2)).exp();
                    let body =
                        cloud_dark.mix(cloud_lit, lit * (0.25 + 0.75 * prox));
                    color = color.mix(body, a * c.alpha);
                    // 下缘金边：只有靠近太阳、又正对光的那一小段才亮。
                    let rim = (-((v - 0.80) / 0.24).powi(2)).exp();
                    color = color.over(cloud_rim, a * rim * prox * 0.32);
                }
            }
            put(image, x, y, color, 1.0, seed);
        }
    }

    // 两层山脊：远山高、近山低，都是正弦叠加的低频起伏，贴着画面底部。
    let ridge_far = RgbF::hsl(268.0 + tint, 0.30, 0.058);
    let ridge_near = RgbF::hsl(276.0 + tint, 0.28, 0.024);
    let rim_warm = RgbF::hsl(24.0 + tint, 0.60, 0.280);
    let f_phase = rand(seed, 40) * tau;
    let n_phase = rand(seed, 41) * tau;

    let mut far = vec![0.0f32; width as usize];
    let mut near = vec![0.0f32; width as usize];
    for x in 0..width {
        let u = x as f32 / wf;
        far[x as usize] = 0.735
            + (u * 1.8 * tau + f_phase).sin() * 0.030
            + (u * 4.6 * tau + f_phase * 1.9).sin() * 0.014
            + (u * 10.0 * tau + f_phase * 3.0).sin() * 0.005;
        near[x as usize] = 0.830
            + (u * 1.4 * tau + n_phase).sin() * 0.038
            + (u * 3.7 * tau + n_phase * 1.7).sin() * 0.018
            + (u * 8.4 * tau + n_phase * 2.6).sin() * 0.006;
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
                // 脊线上留一道被夕阳打亮的暖边。
                let k = (1.0 - (py - ny_top) / 0.006).clamp(0.0, 1.0);
                blend(image, x, y, rim_warm, k * 0.22);
            } else if py >= fy {
                put(image, x, y, ridge_far, 1.0, seed);
                let k = (1.0 - (py - fy) / 0.005).clamp(0.0, 1.0);
                blend(image, x, y, rim_warm, k * 0.16);
            }
        }
    }

    // 山脊上一株枯树、一株小树，把空旷的地平线破一破。
    let tree_color = RgbF::hsl(272.0 + tint, 0.22, 0.007);
    let t1 = 0.28 + rand(seed, 50) * 0.40;
    let t2 = (t1 + 0.24 + rand(seed, 51) * 0.20).min(0.94);
    let base1 = near[(t1 * wf) as usize] * hf;
    let base2 = near[(t2 * wf) as usize] * hf;
    bare_tree(image, t1 * wf, base1, hf * 0.21, tree_color, seed, 500);
    bare_tree(image, t2 * wf, base2, hf * 0.13, tree_color, seed, 540);
}
