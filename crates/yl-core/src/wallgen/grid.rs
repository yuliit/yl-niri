//! 网格：极细的经纬线加一枚柔光。

use crate::png::Image;

use super::common::{put, rand, Glow, RgbF};

pub(super) fn grid(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let min_side = width.min(height) as f32;

    let top = RgbF::hsl(hue, 0.30, 0.058);
    let bottom = RgbF::hsl(hue + 14.0, 0.36, 0.100);
    let line = RgbF::hsl(hue + 8.0, 0.38, 0.220);
    let corner = RgbF::hsl(hue, 0.22, 0.030);

    // 格子数固定在一个窄区间：太少像窗框，太多会变成摩尔纹。
    let cells = 12.0 + (rand(seed, 1) * 6.0).round();
    let step = min_side / cells;
    // 线宽 1.5 像素并带软边：间距通常不是整数，硬线会粗细不一。
    let soft = (step * 0.04).max(1.5);

    let glow = Glow {
        color: RgbF::hsl(hue - 14.0, 0.42, 0.24),
        cx: 0.16 + rand(seed, 2) * 0.68,
        cy: 0.12 + rand(seed, 3) * 0.58,
        radius: min_side * 0.58,
        strength: 0.20,
    };
    let r2 = glow.radius * glow.radius;

    for y in 0..height {
        let ny = y as f32 / height as f32;
        let base = top.mix(bottom, ny);
        let vy = {
            let rest = (y as f32) % step;
            rest.min(step - rest)
        };
        for x in 0..width {
            let nx = x as f32 / width as f32;
            let vx = {
                let rest = (x as f32) % step;
                rest.min(step - rest)
            };
            // 到最近一条线的距离做软边，横竖两族取较近者。
            let on_line = ((soft - vx.min(vy)) / soft).clamp(0.0, 1.0);
            let mut color = base.mix(line, on_line * 0.40);

            let dx = (nx - glow.cx) * width as f32;
            let dy = (ny - glow.cy) * height as f32;
            let d2 = dx * dx + dy * dy;
            if d2 < r2 {
                let fade = 1.0 - d2 / r2;
                color = color.over(glow.color, fade * fade * glow.strength);
            }

            let far =
                (((nx - 0.5).powi(2) + (ny - 0.5).powi(2)) * 2.0).min(1.0);
            put(image, x, y, color.mix(corner, far * 0.35), 1.0, seed);
        }
    }
}
