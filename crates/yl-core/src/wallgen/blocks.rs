//! 色块：不等分矩形拼贴，每块内部有轻微对角渐变。

use crate::png::Image;

use super::common::{put, rand, Glow, RgbF};

pub(super) fn blocks(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let min_side = width.min(height) as f32;

    // 两刀切三列、一刀切两行。比例都留了余量，不会出现细长条。
    let xs = [
        0.0,
        0.26 + rand(seed, 1) * 0.12,
        0.62 + rand(seed, 2) * 0.12,
        1.0,
    ];
    let ys = [0.0, 0.30 + rand(seed, 3) * 0.40, 1.0];

    // 六块用同一色相的六个明度，像同一种纸叠出来，彼此不打架。
    //
    // 明度阶梯刻意打乱顺序：如果按 k 单调递增，整幅会变成一片沿对角线的
    // 渐变，色块边界反而被抹平了。打散之后相邻块至少差一档，边界清楚。
    let steps = [0, 2, 4, 5, 3, 1];
    let shades: Vec<RgbF> = (0..6)
        .map(|k| {
            RgbF::hsl(
                hue + 5.0 * k as f64 - 10.0,
                0.24 + 0.02 * (k % 3) as f64,
                0.062 + 0.024 * steps[k] as f64,
            )
        })
        .collect();
    let lifts: Vec<RgbF> = (0..6)
        .map(|k| {
            RgbF::hsl(
                hue + 5.0 * k as f64 - 10.0,
                0.22 + 0.02 * (k % 3) as f64,
                0.074 + 0.024 * steps[k] as f64,
            )
        })
        .collect();

    let glow = Glow {
        color: RgbF::hsl(hue - 10.0, 0.40, 0.22),
        cx: 0.18 + rand(seed, 4) * 0.64,
        cy: 0.16 + rand(seed, 5) * 0.52,
        radius: min_side * 0.80,
        // 比块间明度差还强的光会把边界糊掉，所以这里只给很轻的一层。
        strength: 0.10,
    };
    let r2 = glow.radius * glow.radius;
    let corner = RgbF::hsl(hue, 0.20, 0.030);

    for y in 0..height {
        let ny = y as f32 / height as f32;
        let row = if ny < ys[1] { 0 } else { 1 };
        let v = ((ny - ys[row]) / (ys[row + 1] - ys[row]).max(1e-6))
            .clamp(0.0, 1.0);
        for x in 0..width {
            let nx = x as f32 / width as f32;
            let col = if nx < xs[1] {
                0
            } else if nx < xs[2] {
                1
            } else {
                2
            };
            let u = ((nx - xs[col]) / (xs[col + 1] - xs[col]).max(1e-6))
                .clamp(0.0, 1.0);
            let k = row * 3 + col;

            // 对角渐变：左上最暗、右下最亮，让平铺的矩形像有光从角落打进来。
            let color = shades[k].mix(lifts[k], (u + v) * 0.30);

            let dx = (nx - glow.cx) * width as f32;
            let dy = (ny - glow.cy) * height as f32;
            let d2 = dx * dx + dy * dy;
            let color = if d2 < r2 {
                let fade = 1.0 - d2 / r2;
                color.over(glow.color, fade * fade * glow.strength)
            } else {
                color
            };

            let far =
                (((nx - 0.5).powi(2) + (ny - 0.5).powi(2)) * 2.0).min(1.0);
            put(image, x, y, color.mix(corner, far * 0.40), 1.0, seed);
        }
    }
}
