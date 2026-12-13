//! 程序化壁纸：用纯算术画出简约风格壁纸。
//!
//! 与 `raster` 一样只做算术：不读盘、不碰 Wayland，因此可以在任何平台单测。
//! `yld` 把结果留在内存里直接铺上；`yl wall generate` 复用同一条链路，额外
//! 把结果编码成 PNG 落盘，方便用户挑一张留着用。
//!
//! 设计取向是「安静」：低饱和、少元素、没有贴图。桌面背景不能抢内容，所以
//! 每种风格都由少数几个颜色与平滑函数构成，靠大范围渐变出层次，最后叠一层
//! 极轻的抖动噪点把 8 位渐变的色阶打散。
//!
//! 结果只由 `(风格, 尺寸, seed, 基准色)` 决定：同一组输入在任何机器上都得到
//! 同一张图。这让「换个 seed 再来一张」可复现，也让测试能逐字节断言。

use serde::{Deserialize, Serialize};

use crate::color::{Hsl, Rgb};
use crate::png::Image;

/// 守护兜底时使用的种子。
///
/// 固定值保证每次启动画出的都是同一张图——桌面不该因为重启一次就换个样子。
/// 想看别的花样就换 seed：`yl wall generate --seed 42`。
pub const DEFAULT_SEED: u64 = 0x1A_2B_3C_4D;

/// 单边像素上限。
///
/// 再大也不会更清晰，只会把生成时间与内存按平方放大，顺手挡住手滑传入的
/// 天文数字尺寸。
pub const MAX_SIDE: u32 = 8192;

/// 内置风格。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// 极光：深色底 + 几团大范围柔光。
    #[default]
    Aurora,
    /// 暮色：自上而下的天光渐变 + 一枚低悬的日晕。
    Dusk,
    /// 网格：极细的经纬线加一枚柔光，秩序感最强。
    Grid,
    /// 色块：几块不等分的矩形拼贴，每块内部有轻微对角渐变。
    Blocks,
    /// 沙丘：几层缓慢起伏的色带。
    Dune,
    /// 单色：极轻的纵向渐变加暗角，最不抢眼。
    Mono,
}

impl Style {
    /// 全部风格，供命令行列出可选值。
    pub const ALL: [Style; 6] = [
        Style::Aurora,
        Style::Dusk,
        Style::Grid,
        Style::Blocks,
        Style::Dune,
        Style::Mono,
    ];

    /// 配置与命令行里使用的字面量。
    pub fn name(self) -> &'static str {
        match self {
            Style::Aurora => "aurora",
            Style::Dusk => "dusk",
            Style::Grid => "grid",
            Style::Blocks => "blocks",
            Style::Dune => "dune",
            Style::Mono => "mono",
        }
    }

    /// 解析字面量，大小写不敏感。
    pub fn parse(text: &str) -> Option<Self> {
        let lower = text.trim().to_ascii_lowercase();
        Style::ALL.into_iter().find(|style| style.name() == lower)
    }
}

/// 浮点颜色，逐通道 0..255。
///
/// 用浮点而不是 `u8`：渐变要在插值之后再取整一次，逐像素取整会把渐变切成
/// 一层层台阶。
#[derive(Clone, Copy)]
struct RgbF {
    r: f32,
    g: f32,
    b: f32,
}

impl RgbF {
    fn of(rgb: Rgb) -> Self {
        Self {
            r: rgb.r as f32,
            g: rgb.g as f32,
            b: rgb.b as f32,
        }
    }

    /// 用 HSL 描述颜色，比逐通道猜数值直观得多。
    fn hsl(h: f64, s: f64, l: f64) -> Self {
        Self::of(Hsl { h, s, l }.to_rgb())
    }

    /// 线性插值，`t` 夹到 0..1。
    fn mix(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }

    /// 叠加：`self + other * k`。柔光用加法比插值更接近真实叠加。
    fn over(self, other: Self, k: f32) -> Self {
        Self {
            r: self.r + other.r * k,
            g: self.g + other.g * k,
            b: self.b + other.b * k,
        }
    }
}

/// 一团圆形柔光。
struct Glow {
    color: RgbF,
    /// 圆心，相对画布宽高的比例。
    cx: f32,
    cy: f32,
    /// 半径，单位是像素。
    radius: f32,
    strength: f32,
}

/// 生成一张壁纸。
///
/// `base` 是基准色（一般取主题种子色），只有色相被用上：整套配色都由它的
/// 色相按固定角度旋转得到，因此生成的壁纸和桌面主题是一家的。
pub fn generate(style: Style, width: u32, height: u32, seed: u64, base: Rgb) -> Image {
    let width = width.min(MAX_SIDE);
    let height = height.min(MAX_SIDE);
    let mut image = Image {
        width,
        height,
        pixels: vec![0; width as usize * height as usize * 4],
    };
    if width == 0 || height == 0 {
        return image;
    }

    let hue = base.hsl().h;
    match style {
        Style::Aurora => aurora(&mut image, hue, seed),
        Style::Dusk => dusk(&mut image, hue, seed),
        Style::Grid => grid(&mut image, hue, seed),
        Style::Blocks => blocks(&mut image, hue, seed),
        Style::Dune => dune(&mut image, hue, seed),
        Style::Mono => mono(&mut image, hue, seed),
    }
    image
}

fn aurora(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let top = RgbF::hsl(hue, 0.40, 0.045);
    let bottom = RgbF::hsl(hue + 16.0, 0.45, 0.085);
    let min_side = width.min(height) as f32;

    // 三团柔光：一团偏冷、一团偏暖、一团更远的同族色。位置由 seed 派生，
    // 所以同一种子永远长在同一个地方。
    let glows = [
        Glow {
            color: RgbF::hsl(hue - 26.0, 0.55, 0.30),
            cx: 0.10 + rand(seed, 1) * 0.45,
            cy: 0.10 + rand(seed, 2) * 0.40,
            radius: min_side * 0.62,
            strength: 0.55,
        },
        Glow {
            color: RgbF::hsl(hue + 26.0, 0.50, 0.34),
            cx: 0.55 + rand(seed, 3) * 0.38,
            cy: 0.18 + rand(seed, 4) * 0.45,
            radius: min_side * 0.50,
            strength: 0.45,
        },
        Glow {
            color: RgbF::hsl(hue + 64.0, 0.45, 0.42),
            cx: 0.20 + rand(seed, 5) * 0.55,
            cy: 0.55 + rand(seed, 6) * 0.35,
            radius: min_side * 0.34,
            strength: 0.26,
        },
    ];

    for y in 0..height {
        let ny = y as f32 / height as f32;
        let base = top.mix(bottom, ny * ny);
        for x in 0..width {
            let nx = x as f32 / width as f32;
            let mut color = base;
            for glow in &glows {
                let dx = (nx - glow.cx) * width as f32;
                let dy = (ny - glow.cy) * height as f32;
                let r2 = glow.radius * glow.radius;
                let d2 = dx * dx + dy * dy;
                if d2 >= r2 {
                    continue;
                }
                // 平方衰减：中心最亮，边缘平滑归零，不会出现硬边。
                let fade = 1.0 - d2 / r2;
                color = color.over(glow.color, fade * fade * glow.strength);
            }
            put(image, x, y, color, 1.0, seed);
        }
    }
}

fn dusk(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;

    // 天顶到地平线的五个色标：明度单调抬升，色相略微变暖。
    let stops = [
        (0.00, RgbF::hsl(hue + 6.0, 0.42, 0.055)),
        (0.38, RgbF::hsl(hue + 18.0, 0.48, 0.170)),
        (0.68, RgbF::hsl(hue + 34.0, 0.56, 0.360)),
        (0.88, RgbF::hsl(hue + 50.0, 0.58, 0.520)),
        (1.00, RgbF::hsl(hue + 56.0, 0.46, 0.440)),
    ];

    let sun = Glow {
        color: RgbF::hsl(hue + 62.0, 0.60, 0.62),
        cx: 0.5 + (rand(seed, 7) - 0.5) * 0.36,
        cy: 0.74 + (rand(seed, 8) - 0.5) * 0.06,
        radius: width.min(height) as f32 * 0.55,
        strength: 0.30,
    };

    for y in 0..height {
        let ny = y as f32 / height as f32;
        let sky = ramp(&stops, ny);
        for x in 0..width {
            let nx = x as f32 / width as f32;
            let dx = (nx - sun.cx) * width as f32;
            let dy = (ny - sun.cy) * height as f32;
            let r2 = sun.radius * sun.radius;
            let d2 = dx * dx + dy * dy;
            let color = if d2 >= r2 {
                sky
            } else {
                let fade = 1.0 - d2 / r2;
                sky.over(sun.color, fade * fade * sun.strength)
            };
            put(image, x, y, color, 1.0, seed);
        }
    }
}

fn grid(image: &mut Image, hue: f64, seed: u64) {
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

            let far = (((nx - 0.5).powi(2) + (ny - 0.5).powi(2)) * 2.0).min(1.0);
            put(image, x, y, color.mix(corner, far * 0.35), 1.0, seed);
        }
    }
}

fn blocks(image: &mut Image, hue: f64, seed: u64) {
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
        let v = ((ny - ys[row]) / (ys[row + 1] - ys[row]).max(1e-6)).clamp(0.0, 1.0);
        for x in 0..width {
            let nx = x as f32 / width as f32;
            let col = if nx < xs[1] {
                0
            } else if nx < xs[2] {
                1
            } else {
                2
            };
            let u = ((nx - xs[col]) / (xs[col + 1] - xs[col]).max(1e-6)).clamp(0.0, 1.0);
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

            let far = (((nx - 0.5).powi(2) + (ny - 0.5).powi(2)) * 2.0).min(1.0);
            put(image, x, y, color.mix(corner, far * 0.40), 1.0, seed);
        }
    }
}

fn dune(image: &mut Image, hue: f64, seed: u64) {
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
        let ripple_phase = rand(seed, 12 + k as u64 * 3) * std::f32::consts::TAU;

        let mut row = Vec::with_capacity(width as usize);
        for x in 0..width {
            let u = x as f32 / width as f32;
            let wave = (u * frequency * std::f32::consts::TAU + phase).sin();
            let ripple = (u * frequency * 2.3 * std::f32::consts::TAU + ripple_phase).sin();
            row.push((level + amplitude * wave + amplitude * 0.45 * ripple) * height as f32);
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

fn mono(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;

    let top = RgbF::hsl(hue, 0.12, 0.075);
    let bottom = RgbF::hsl(hue + 8.0, 0.16, 0.135);
    let corner = RgbF::hsl(hue, 0.10, 0.035);

    for y in 0..height {
        let ny = y as f32 / height as f32;
        let base = top.mix(bottom, ny);
        let dy = (ny - 0.5) * 2.0;
        for x in 0..width {
            let dx = (x as f32 / width as f32 - 0.5) * 2.0;
            let far = ((dx * dx + dy * dy) * 0.5).min(1.0);
            let color = base.mix(corner, far * 0.45);
            put(image, x, y, color, 2.0, seed);
        }
    }
}

/// 按色标做分段线性插值。
fn ramp(stops: &[(f32, RgbF)], t: f32) -> RgbF {
    let Some(first) = stops.first() else {
        return RgbF::of(Rgb::new(0, 0, 0));
    };
    if t <= first.0 {
        return first.1;
    }
    for pair in stops.windows(2) {
        let (low_t, low_c) = pair[0];
        let (high_t, high_c) = pair[1];
        if t <= high_t {
            return low_c.mix(high_c, (t - low_t) / (high_t - low_t));
        }
    }
    stops[stops.len() - 1].1
}

/// 写一个像素：夹到 0..255，并叠一点抖动噪点。
fn put(image: &mut Image, x: u32, y: u32, color: RgbF, grain: f32, seed: u64) {
    let index = (y as usize * image.width as usize + x as usize) * 4;
    let noise = (rand(seed ^ 0x9E37_79B9, ((y as u64) << 32) | x as u64) - 0.5) * 2.0 * grain;
    let channel = |value: f32| (value + noise).clamp(0.0, 255.0).round() as u8;
    image.pixels[index] = channel(color.r);
    image.pixels[index + 1] = channel(color.g);
    image.pixels[index + 2] = channel(color.b);
    image.pixels[index + 3] = 255;
}

/// 从 `(seed, slot)` 派生一个 0..1 的确定值。
fn rand(seed: u64, slot: u64) -> f32 {
    let mut h = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ slot.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^= h >> 33;
    (h >> 40) as f32 / 16_777_216.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette;

    fn base() -> Rgb {
        Rgb::new(0x2E, 0x6A, 0x8A)
    }

    #[test]
    fn size_and_opacity() {
        for style in Style::ALL {
            let image = generate(style, 64, 40, DEFAULT_SEED, base());
            assert_eq!(image.width, 64);
            assert_eq!(image.height, 40);
            assert_eq!(image.pixels.len(), 64 * 40 * 4);
            assert!(
                image.pixels.chunks_exact(4).all(|px| px[3] == 255),
                "{} 有非不透明像素",
                style.name()
            );
        }
    }

    #[test]
    fn same_input_same_bytes() {
        for style in Style::ALL {
            let a = generate(style, 32, 24, 7, base());
            let b = generate(style, 32, 24, 7, base());
            assert_eq!(a, b, "{} 不可复现", style.name());
        }
    }

    #[test]
    fn seed_changes_layout() {
        for style in Style::ALL {
            let a = generate(style, 32, 24, 7, base());
            let b = generate(style, 32, 24, 8, base());
            assert_ne!(a, b, "{} 换种子后画面没变", style.name());
        }
    }

    #[test]
    fn base_hue_changes_palette() {
        let warm = generate(Style::Aurora, 32, 24, 7, Rgb::new(0xC8, 0x6A, 0x2E));
        let cool = generate(Style::Aurora, 32, 24, 7, Rgb::new(0x2E, 0x6A, 0xC8));
        assert_ne!(warm, cool);
    }

    #[test]
    fn stays_dark_enough_for_white_text() {
        for style in Style::ALL {
            let image = generate(style, 160, 100, DEFAULT_SEED, base());
            let luma = palette::average_luma(&image.pixels, image.width, image.height, 1)
                .expect("样本非空");
            assert!(
                luma < 0.25,
                "{} 平均亮度 {luma:.3} 偏高，白色状态栏会看不清",
                style.name()
            );
        }
    }

    #[test]
    fn is_not_flat() {
        for style in Style::ALL {
            let image = generate(style, 160, 100, DEFAULT_SEED, base());
            let mut colors = std::collections::HashSet::new();
            for px in image.pixels.chunks_exact(4) {
                colors.insert([px[0], px[1], px[2]]);
            }
            assert!(
                colors.len() > 50,
                "{} 只有 {} 种颜色，看起来是一片纯色",
                style.name(),
                colors.len()
            );
        }
    }

    #[test]
    fn zero_size_is_empty() {
        for style in Style::ALL {
            let image = generate(style, 0, 0, DEFAULT_SEED, base());
            assert!(image.pixels.is_empty());
        }
    }

    #[test]
    fn oversize_is_clamped() {
        let image = generate(Style::Mono, MAX_SIDE + 100, 8, DEFAULT_SEED, base());
        assert_eq!(image.width, MAX_SIDE);
    }

    #[test]
    fn style_names_roundtrip() {
        for style in Style::ALL {
            assert_eq!(Style::parse(style.name()), Some(style));
            assert_eq!(Style::parse(&style.name().to_uppercase()), Some(style));
        }
        assert_eq!(Style::parse("  Aurora "), Some(Style::Aurora));
        assert_eq!(Style::parse("rainbow"), None);
    }
}