//! 沙丘：几层缓慢起伏的色带。

use crate::png::Image;

use super::common::{put, rand, RgbF};

pub(super) fn dune(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;

    let sky_top = RgbF::hsl(hue, 0.34, 0.075);
    let sky_low = RgbF::hsl(hue + 20.0, 0.40, 0.160);

    // 四层沙丘，越靠下越近、越亮。
    let layers = 4;
    let mut boundaries: Vec<Vec<f32>> = Vec::with_capacity(layers);
    for k in 0..layers {
        let level = 0.34 + 0.16 * k as f32;
        let amplitude = 0.035 + 0.010 * k as f32;
        let frequency = 1.1 + rand(seed, 10 + k as u64 * 3) * 0.8;
        let phase = rand(seed, 11 + k as u64 * 3) * std::f32::consts::TAU;
        let ripple_phase =
            rand(seed, 12 + k as u64 * 3) * std::f32::consts::TAU;

        let mut row = Vec::with_capacity(width as usize);
        for x in 0..width {
            let u = x as f32 / width as f32;
            let wave = (u * frequency * std::f32::consts::TAU + phase).sin();
            let ripple = (u * frequency * 2.3 * std::f32::consts::TAU
                + ripple_phase)
                .sin();
            row.push(
                (level + amplitude * wave + amplitude * 0.45 * ripple)
                    * height as f32,
            );
        }
        boundaries.push(row);
    }

    let colors: Vec<RgbF> = (0..layers)
        .map(|k| {
            RgbF::hsl(
                hue + 10.0 + 6.0 * k as f64,
                0.28 + 0.03 * k as f64,
                0.110 + 0.045 * k as f64,
            )
        })
        .collect();

    for y in 0..height {
        let t = (y as f32 / height as f32).min(0.9) / 0.9;
        let sky = sky_top.mix(sky_low, t);
        for x in 0..width {
            let mut color = sky;
            for k in 0..layers {
                if (y as f32) >= boundaries[k][x as usize] {
                    color = colors[k];
                }
            }
            put(image, x, y, color, 1.0, seed);
        }
    }
}
