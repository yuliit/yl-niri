//! 沙丘：黄昏沙原上，一道道沙脊在低角度阳光下明暗交替。
//!
//! 只用 `primitives` 的原语叠出来，结果只由 `(尺寸, seed, 基准色)` 决定，
//! 不读任何外部资源。

use crate::png::Image;

use super::primitives::{cover, put, ramp, rand, RgbF};

/// 沙丘：远天由靛蓝褪成暖橙，一轮低悬的夕阳压在沙脊后面；五道沙脊由远
/// 及近铺开，迎光的一侧亮、背光的一侧沉，脊线上留一道细窄的受光边，沙面
/// 上浮着一层被风梳理过的波纹。
///
/// 关键是「坡度」：每条脊线都先算出一条起伏曲线，再对相邻列做差分得到坡
/// 度，据此判断这一小段沙面是朝着太阳还是背着太阳。有了明暗交替，沙脊才
/// 是立体的，而不是一条条纯色色带。
pub(super) fn dune(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tau = std::f32::consts::TAU;
    let tint = (hue - 210.0) * 0.05;

    // 天空：天顶冷、地平线暖，夕阳附近再亮一档。
    let sky_stops = [
        (0.00, RgbF::hsl(232.0 + tint, 0.36, 0.046)),
        (0.28, RgbF::hsl(240.0 + tint, 0.32, 0.090)),
        (0.52, RgbF::hsl(258.0 + tint, 0.28, 0.146)),
        (0.72, RgbF::hsl(292.0 + tint, 0.30, 0.194)),
        (0.88, RgbF::hsl(18.0 + tint, 0.48, 0.230)),
        (1.00, RgbF::hsl(34.0 + tint, 0.50, 0.204)),
    ];

    // 低悬的太阳：位置偏一侧，半轮压在沙脊后面，只露出上缘。
    let sun_x = 0.20 + rand(seed, 3) * 0.60;
    let sun_y = 0.250 + (rand(seed, 4) - 0.5) * 0.020;
    let sun_r = min_side * (0.030 + rand(seed, 5) * 0.010);
    let sun_core = RgbF::hsl(44.0 + tint, 0.62, 0.520);
    let sun_halo = RgbF::hsl(30.0 + tint, 0.56, 0.300);

    // 沙色：远脊偏冷偏暗，近脊偏暖偏亮，一层层拉开空气透视。
    let layers = 5usize;
    let mut edges: Vec<Vec<f32>> = Vec::with_capacity(layers);
    let mut slopes: Vec<Vec<f32>> = Vec::with_capacity(layers);
    let mut sand: Vec<RgbF> = Vec::with_capacity(layers);
    for k in 0..layers {
        let j = k as u64;
        let level = 0.335 + 0.135 * k as f32;
        let amp = 0.028 + 0.012 * k as f32;
        let freq = 0.85 + rand(seed, 20 + j * 5) * 0.55;
        let phase = rand(seed, 21 + j * 5) * tau;
        let phase2 = rand(seed, 22 + j * 5) * tau;
        let mut row = Vec::with_capacity(width as usize);
        for x in 0..width {
            let u = x as f32 / wf;
            let w1 = (u * freq * tau + phase).sin();
            let w2 = (u * freq * 2.4 * tau + phase2).sin();
            let w3 = (u * freq * 5.1 * tau + phase * 1.7).sin();
            row.push((level + amp * (0.72 * w1 + 0.26 * w2 + 0.10 * w3)) * hf);
        }
        // 坡度：相邻列的差分，供受光 / 背光判断用。
        let mut srow = vec![0.0f32; width as usize];
        for (x, out) in srow.iter_mut().enumerate() {
            let xa = x.saturating_sub(2);
            let xb = (x + 2).min(width as usize - 1);
            let span = (xb as f32 - xa as f32).max(1.0);
            *out = (row[xb] - row[xa]) / span;
        }
        edges.push(row);
        slopes.push(srow);
        sand.push(RgbF::hsl(
            hue + 16.0 + 3.0 * k as f64,
            0.26 + 0.045 * k as f64,
            0.108 + 0.036 * k as f64,
        ));
    }

    let crest_light = RgbF::hsl(hue - 4.0 + tint, 0.40, 0.330);
    let crest_shade = RgbF::hsl(hue + 22.0 + tint, 0.32, 0.068);
    let haze = RgbF::hsl(hue + 6.0 + tint, 0.34, 0.218);

    for y in 0..height {
        let ny = y as f32 / hf;
        for x in 0..width {
            let nx = x as f32 / wf;
            let mut color = ramp(&sky_stops, (ny / 0.40).min(1.0));

            // 地平线暖光：横向铺得宽、纵向压得窄。
            let band = (-((ny - sun_y) / 0.075).powi(2)).exp()
                * (-((nx - sun_x) / 0.42).powi(2)).exp();
            color = color.over(sun_halo, band * 0.24);
            // 太阳本体：边缘压暗，像沉在沙尘里。
            let dx = (nx - sun_x) * wf;
            let dy = (ny - sun_y) * hf;
            let ds = (dx * dx + dy * dy).sqrt();
            if ds < sun_r + 1.5 {
                let limb = (1.0 - (ds / sun_r).powi(3)).clamp(0.0, 1.0);
                let disc = sun_halo.mix(sun_core, 0.45 + 0.55 * limb);
                color = color.mix(disc, cover(ds - sun_r));
            }

            // 最靠前的、脊线在本像素之上的那一层就是脚下的沙面。
            let mut hit: Option<usize> = None;
            for (k, row) in edges.iter().enumerate() {
                if y as f32 >= row[x as usize] {
                    hit = Some(k);
                }
            }

            if let Some(k) = hit {
                let depth = y as f32 - edges[k][x as usize];
                let slope = slopes[k][x as usize];
                // 太阳在右时，朝右下倾斜的沙面受光；反之亦然。
                let facing = if sun_x >= nx { 1.0 } else { -1.0 };
                let lit = (0.5 - slope * 0.55 * facing).clamp(0.0, 1.0);
                let mut tone = sand[k];
                // 受光面提亮、背光面压暗，沙脊这才有转折。
                tone = tone.mix(crest_light, lit * 0.30);
                tone = tone.mix(crest_shade, (1.0 - lit) * 0.34);
                // 越往脊下越暗：沙谷里有环境遮蔽。
                let drop = (depth / (hf * 0.075)).clamp(0.0, 1.0);
                tone = tone.mix(crest_shade, drop * 0.42);
                // 脊线受光边：极窄的一条亮边。
                let rim = (-(depth / (hf * 0.0025 + 0.8)).powi(2)).exp();
                tone = tone.over(crest_light, rim * (0.16 + 0.10 * lit));
                // 沙面风纹：横斜的低幅波纹，近脊更明显。
                let ripple = ((y as f32 / min_side * 1.7)
                    + (nx * 5.0 * tau).sin() * 0.6
                    + k as f32 * 1.3)
                    .sin();
                tone = tone.mix(
                    crest_shade,
                    ripple.max(0.0) * 0.06 * (0.4 + 0.2 * k as f32),
                );
                // 远脊压在暖光里，往雾色上靠一点。
                let far = 1.0 - k as f32 / layers as f32;
                tone = tone.mix(haze, far * 0.30);
                color = tone;
            }

            put(image, x, y, color, 1.6, seed);
        }
    }
}
