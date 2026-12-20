//! Material 3 色板生成。
//!
//! 流程与 GAMUT 的 `palette.c` 对齐：
//! 1. 壁纸缩放到 64×64 后取像素；
//! 2. 过滤低饱和/低明度像素；
//! 3. 落入 12 个 30° 色相桶，按 `sat * val` 加权；
//! 4. 取权重 ≥ 3% 且色相间距 ≥ 60° 的三个种子；
//! 5. 依深浅模式生成 27 色；
//! 6. 所有前景/背景对过 WCAG 4.5:1 校验。
//!
//! 本模块只接收原始 RGBA 数据，不读文件，因此可直接单测。

use std::cmp::Ordering;

use crate::color::{Hsv, Rgb};
use crate::contrast::{contrast_ratio, ensure_contrast, WCAG_MIN};
use crate::tonal::{TonalRole, TonalSet};

/// 采样分辨率。
pub const SAMPLE: u32 = 64;
/// 色相桶数量（每个 30°）。
pub const BINS: usize = 12;
/// 参与统计的最低饱和度。
pub const MIN_SAT: f64 = 0.25;
/// 参与统计的最低明度。
pub const MIN_VAL: f64 = 0.20;
/// 单个色相桶进入种子的最低权重占比。
pub const MIN_WEIGHT_SHARE: f64 = 0.03;
/// 种子之间的最小色相间距。
pub const MIN_HUE_GAP: f64 = 60.0;

/// 采样失败时的兜底种子。
///
/// 只在「数据不足、根本无法采样」时才用到：真正的灰阶壁纸会走 `neutral_seeds`，
/// 用壁纸自己的灰度生成一套单色主题，而不是硬塞一组与壁纸无关的蓝绿橙。
pub const DEFAULT_SEEDS: [Rgb; 3] = [
    Rgb::new(0x76, 0xA9, 0xFA),
    Rgb::new(0x6E, 0xC6, 0xA6),
    Rgb::new(0xFF, 0xB2, 0x80),
];

/// 采样结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// 三个种子色。
    ///
    /// 有色相的壁纸里，种子已归一化到适合做强调色的明度/饱和度区间；灰阶
    /// 壁纸的三个种子则都等于全图均值，饱和度接近 0，由 `TonalSet` 判定为
    /// monochrome 后生成低饱和主题。
    pub seeds: [Rgb; 3],
    /// 全图平均相对亮度，用于 `theme.mode = "auto"` 判定。
    pub luma: f64,
}

#[derive(Clone, Copy, Debug, Default)]
struct Bin {
    weight: f64,
    sin: f64,
    cos: f64,
    sat: f64,
    val: f64,
}

/// 从原始 RGBA 像素采样种子色。
///
/// `rgba` 应为 `width * height * 4` 字节的紧密排列数据；调用方负责先把壁纸
/// 缩放到 [`SAMPLE`] 尺寸。数据不足或为空时返回 `None`。
pub fn sample_pixels(rgba: &[u8], width: u32, height: u32) -> Option<Sample> {
    let pixels = (width as usize).checked_mul(height as usize)?;
    if pixels == 0 || rgba.len() < pixels * 4 {
        return None;
    }

    let mut bins = [Bin::default(); BINS];
    let mut luma_sum = 0.0;
    let mut count = 0u32;
    // 全图 RGB 均值：灰阶壁纸没有任何色相桶能过阈值，这时它是唯一的取色来源。
    let mut sums = [0.0f64; 3];

    for px in rgba.chunks_exact(4).take(pixels) {
        let color = Rgb::new(px[0], px[1], px[2]);
        let hsv = color.hsv();
        luma_sum += color.relative_luma();
        count += 1;
        sums[0] += f64::from(px[0]);
        sums[1] += f64::from(px[1]);
        sums[2] += f64::from(px[2]);

        if hsv.s < MIN_SAT || hsv.v < MIN_VAL {
            continue;
        }

        let index = ((hsv.h / 30.0) as usize).min(BINS - 1);
        let weight = hsv.s * hsv.v;
        let radians = hsv.h.to_radians();
        let bin = &mut bins[index];
        bin.weight += weight;
        bin.sin += radians.sin() * weight;
        bin.cos += radians.cos() * weight;
        bin.sat += hsv.s * weight;
        bin.val += hsv.v * weight;
    }

    if count == 0 {
        return None;
    }

    let total: f64 = bins.iter().map(|b| b.weight).sum();
    let mean = Rgb::new(
        (sums[0] / f64::from(count)).round() as u8,
        (sums[1] / f64::from(count)).round() as u8,
        (sums[2] / f64::from(count)).round() as u8,
    );
    Some(Sample {
        seeds: if total > 0.0 {
            pick_seeds(&bins, total)
        } else {
            neutral_seeds(mean)
        },
        luma: luma_sum / count as f64,
    })
}

/// 灰阶壁纸的种子：三个种子都用壁纸自己的灰度。
///
/// 与 [`DEFAULT_SEEDS`] 的取舍不同：黑白壁纸配一套蓝绿橙的强调色，是「主题
/// 与壁纸脱钩」最明显的样子。这里保留均值自身的色相与饱和度（灰阶的饱和度
/// 接近 0），交给 [`TonalSet::build`] 生成单色主题——低饱和度的主色正是
/// Material You 对灰阶壁纸的标准答案。
fn neutral_seeds(mean: Rgb) -> [Rgb; 3] {
    [mean; 3]
}

/// 按步长抽样求平均相对亮度。
///
/// `step` 是采样间隔：1 为逐像素，2 为每隔一个取一个，0 按 1 处理。壁纸动辄
/// 八百万像素，逐像素做 sRGB 线性化在冷启动时能被用户感知到，所以允许调用方
/// 用步长换速度——亮度只用于「深色还是浅色」这一个二选一判断，抽样足够。
///
/// 与 [`sample_pixels`] 的区别：后者固定遍历全图并顺带算 luma，这里不碰色相
/// 统计，可以在原图尺寸上采样而不必先缩到 [`SAMPLE`]。
pub fn average_luma(
    rgba: &[u8],
    width: u32,
    height: u32,
    step: u32,
) -> Option<f64> {
    if width == 0 || height == 0 {
        return None;
    }
    if rgba.len() < width as usize * height as usize * 4 {
        return None;
    }
    let step = step.max(1) as usize;
    let mut sum = 0.0;
    let mut count = 0u32;
    for y in (0..height as usize).step_by(step) {
        for x in (0..width as usize).step_by(step) {
            let offset = (y * width as usize + x) * 4;
            let color =
                Rgb::new(rgba[offset], rgba[offset + 1], rgba[offset + 2]);
            sum += color.relative_luma();
            count += 1;
        }
    }
    if count == 0 {
        None
    } else {
        Some(sum / count as f64)
    }
}

fn bin_to_hsv(bin: &Bin) -> Hsv {
    if bin.weight <= 0.0 {
        return Hsv {
            h: 0.0,
            s: 0.55,
            v: 0.60,
        };
    }
    Hsv {
        h: bin.sin.atan2(bin.cos).to_degrees().rem_euclid(360.0),
        s: (bin.sat / bin.weight).clamp(0.55, 0.95),
        v: (bin.val / bin.weight).clamp(0.60, 0.95),
    }
}

fn hue_gap(a: f64, b: f64) -> f64 {
    let d = (a - b).abs().rem_euclid(360.0);
    d.min(360.0 - d)
}

fn pick_seeds(bins: &[Bin; BINS], total: f64) -> [Rgb; 3] {
    let mut order: Vec<usize> = (0..BINS).collect();
    order.sort_by(|&a, &b| {
        bins[b]
            .weight
            .partial_cmp(&bins[a].weight)
            .unwrap_or(Ordering::Equal)
    });

    let mut picked: Vec<Hsv> = Vec::with_capacity(3);
    for &index in &order {
        let bin = &bins[index];
        if total <= 0.0 || bin.weight < total * MIN_WEIGHT_SHARE {
            break;
        }
        let candidate = bin_to_hsv(bin);
        if picked
            .iter()
            .any(|s| hue_gap(s.h, candidate.h) < MIN_HUE_GAP)
        {
            continue;
        }
        picked.push(candidate);
        if picked.len() == 3 {
            break;
        }
    }

    let base = picked.first().copied().unwrap_or(Hsv {
        h: 210.0,
        s: 0.65,
        v: 0.85,
    });

    let mut seeds = [base.to_rgb(); 3];
    for (slot, seed) in seeds.iter_mut().enumerate().skip(1) {
        let hsv = picked.get(slot).copied().unwrap_or(Hsv {
            h: (base.h + 120.0 * slot as f64).rem_euclid(360.0),
            ..base
        });
        *seed = hsv.to_rgb();
    }
    seeds
}

/// 色板生成输入。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaletteInput {
    pub dark: bool,
    pub seeds: [Rgb; 3],
    pub chroma_boost: f64,
    pub surface_tint: f64,
}

/// Material 3 色板（27 色）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub primary: Rgb,
    pub on_primary: Rgb,
    pub primary_container: Rgb,
    pub on_primary_container: Rgb,
    pub secondary: Rgb,
    pub on_secondary: Rgb,
    pub secondary_container: Rgb,
    pub on_secondary_container: Rgb,
    pub tertiary: Rgb,
    pub on_tertiary: Rgb,
    pub tertiary_container: Rgb,
    pub on_tertiary_container: Rgb,
    pub surface: Rgb,
    pub surface_container_low: Rgb,
    pub surface_container: Rgb,
    pub surface_container_high: Rgb,
    pub surface_container_highest: Rgb,
    pub on_surface: Rgb,
    pub on_surface_variant: Rgb,
    pub outline: Rgb,
    pub outline_variant: Rgb,
    pub glass_highlight: Rgb,
    pub error: Rgb,
    pub on_error: Rgb,
    pub error_container: Rgb,
    pub on_error_container: Rgb,
}

/// 语义角色在深/浅主题下对应的 tone 号。
///
/// 这套映射就是 Material 3 的标准：深色主题把「主色」放在 tone 80，浅色
/// 主题放在 tone 40；容器色反过来。因为 tone 直接等于 CIE L*，80/20 与
/// 90/30 的组合天然满足 WCAG 4.5:1，不需要事后硬调。
mod role_tone {
    pub const DARK: [f64; 4] = [80.0, 20.0, 30.0, 90.0];
    pub const LIGHT: [f64; 4] = [40.0, 100.0, 90.0, 10.0];

    pub const DARK_SURFACE: [f64; 5] = [6.0, 10.0, 12.0, 17.0, 22.0];
    pub const LIGHT_SURFACE: [f64; 5] = [98.0, 96.0, 94.0, 92.0, 90.0];

    pub const DARK_ON_SURFACE: f64 = 90.0;
    pub const LIGHT_ON_SURFACE: f64 = 10.0;
    pub const DARK_ON_SURFACE_VARIANT: f64 = 80.0;
    pub const LIGHT_ON_SURFACE_VARIANT: f64 = 30.0;
    pub const DARK_OUTLINE: f64 = 60.0;
    pub const LIGHT_OUTLINE: f64 = 50.0;
    pub const DARK_OUTLINE_VARIANT: f64 = 30.0;
    pub const LIGHT_OUTLINE_VARIANT: f64 = 80.0;
}

impl Palette {
    /// 逐对校验前景/背景对比度，不足则沿亮度轴逼近。
    pub fn enforce_contrast(&mut self) {
        self.on_primary =
            ensure_contrast(self.primary, self.on_primary, WCAG_MIN);
        self.on_secondary =
            ensure_contrast(self.secondary, self.on_secondary, WCAG_MIN);
        self.on_tertiary =
            ensure_contrast(self.tertiary, self.on_tertiary, WCAG_MIN);
        self.on_primary_container = ensure_contrast(
            self.primary_container,
            self.on_primary_container,
            WCAG_MIN,
        );
        self.on_secondary_container = ensure_contrast(
            self.secondary_container,
            self.on_secondary_container,
            WCAG_MIN,
        );
        self.on_tertiary_container = ensure_contrast(
            self.tertiary_container,
            self.on_tertiary_container,
            WCAG_MIN,
        );
        self.on_surface =
            ensure_contrast(self.surface, self.on_surface, WCAG_MIN);
        self.on_surface_variant =
            ensure_contrast(self.surface, self.on_surface_variant, WCAG_MIN);
        self.on_error = ensure_contrast(self.error, self.on_error, WCAG_MIN);
        self.on_error_container = ensure_contrast(
            self.error_container,
            self.on_error_container,
            WCAG_MIN,
        );
    }

    /// 全部前景/背景配对的对比度，供 `yl doctor` 与测试使用。
    pub fn contrast_pairs(&self) -> [(&'static str, f64); 10] {
        [
            (
                "primary/on_primary",
                contrast_ratio(self.primary, self.on_primary),
            ),
            (
                "secondary/on_secondary",
                contrast_ratio(self.secondary, self.on_secondary),
            ),
            (
                "tertiary/on_tertiary",
                contrast_ratio(self.tertiary, self.on_tertiary),
            ),
            (
                "primary_container/on_primary_container",
                contrast_ratio(
                    self.primary_container,
                    self.on_primary_container,
                ),
            ),
            (
                "secondary_container/on_secondary_container",
                contrast_ratio(
                    self.secondary_container,
                    self.on_secondary_container,
                ),
            ),
            (
                "tertiary_container/on_tertiary_container",
                contrast_ratio(
                    self.tertiary_container,
                    self.on_tertiary_container,
                ),
            ),
            (
                "surface/on_surface",
                contrast_ratio(self.surface, self.on_surface),
            ),
            (
                "surface/on_surface_variant",
                contrast_ratio(self.surface, self.on_surface_variant),
            ),
            ("error/on_error", contrast_ratio(self.error, self.on_error)),
            (
                "error_container/on_error_container",
                contrast_ratio(self.error_container, self.on_error_container),
            ),
        ]
    }
}

/// 由输入生成完整色板。
///
/// 先把三个种子色展开成六条色阶，再按 M3 的标准 tone 映射取语义角色。这样
/// `yl theme --palette` 展示的调色板与实际用到的颜色是同一份数据，不存在
/// 「展示一套、实际用另一套」的偏差。
pub fn generate(input: &PaletteInput) -> Palette {
    let tonal =
        TonalSet::build(input.seeds, input.chroma_boost, input.surface_tint);
    let dark = input.dark;

    let pick = |role: TonalRole, index: usize| {
        let tones = if dark {
            role_tone::DARK
        } else {
            role_tone::LIGHT
        };
        tonal.tone(role, tones[index])
    };

    let surfaces = if dark {
        role_tone::DARK_SURFACE
    } else {
        role_tone::LIGHT_SURFACE
    };

    let mut palette = Palette {
        dark,
        primary: pick(TonalRole::Primary, 0),
        on_primary: pick(TonalRole::Primary, 1),
        primary_container: pick(TonalRole::Primary, 2),
        on_primary_container: pick(TonalRole::Primary, 3),
        secondary: pick(TonalRole::Secondary, 0),
        on_secondary: pick(TonalRole::Secondary, 1),
        secondary_container: pick(TonalRole::Secondary, 2),
        on_secondary_container: pick(TonalRole::Secondary, 3),
        tertiary: pick(TonalRole::Tertiary, 0),
        on_tertiary: pick(TonalRole::Tertiary, 1),
        tertiary_container: pick(TonalRole::Tertiary, 2),
        on_tertiary_container: pick(TonalRole::Tertiary, 3),
        surface: tonal.tone(TonalRole::Neutral, surfaces[0]),
        surface_container_low: tonal.tone(TonalRole::Neutral, surfaces[1]),
        surface_container: tonal.tone(TonalRole::Neutral, surfaces[2]),
        surface_container_high: tonal.tone(TonalRole::Neutral, surfaces[3]),
        surface_container_highest: tonal.tone(TonalRole::Neutral, surfaces[4]),
        on_surface: tonal.tone(
            TonalRole::Neutral,
            if dark {
                role_tone::DARK_ON_SURFACE
            } else {
                role_tone::LIGHT_ON_SURFACE
            },
        ),
        on_surface_variant: tonal.tone(
            TonalRole::NeutralVariant,
            if dark {
                role_tone::DARK_ON_SURFACE_VARIANT
            } else {
                role_tone::LIGHT_ON_SURFACE_VARIANT
            },
        ),
        outline: tonal.tone(
            TonalRole::NeutralVariant,
            if dark {
                role_tone::DARK_OUTLINE
            } else {
                role_tone::LIGHT_OUTLINE
            },
        ),
        outline_variant: tonal.tone(
            TonalRole::NeutralVariant,
            if dark {
                role_tone::DARK_OUTLINE_VARIANT
            } else {
                role_tone::LIGHT_OUTLINE_VARIANT
            },
        ),
        glass_highlight: Rgb::WHITE,
        error: pick(TonalRole::Error, 0),
        on_error: pick(TonalRole::Error, 1),
        error_container: pick(TonalRole::Error, 2),
        on_error_container: pick(TonalRole::Error, 3),
    };
    palette.enforce_contrast();
    palette
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8) -> Vec<u8> {
        let mut buf = Vec::with_capacity((SAMPLE * SAMPLE * 4) as usize);
        for _ in 0..(SAMPLE * SAMPLE) {
            buf.extend_from_slice(&[r, g, b, 255]);
        }
        buf
    }

    fn two_hues() -> Vec<u8> {
        let mut buf = Vec::new();
        for i in 0..(SAMPLE * SAMPLE) {
            if i % 2 == 0 {
                buf.extend_from_slice(&[0xFF, 0x30, 0x30, 255]);
            } else {
                buf.extend_from_slice(&[0x30, 0xFF, 0x30, 255]);
            }
        }
        buf
    }

    fn input(dark: bool) -> PaletteInput {
        PaletteInput {
            dark,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        }
    }

    #[test]
    fn rejects_empty_or_short_buffers() {
        assert!(sample_pixels(&[], SAMPLE, SAMPLE).is_none());
        assert!(sample_pixels(&[0u8; 3], SAMPLE, SAMPLE).is_none());
        assert!(sample_pixels(&[0u8; 4], 0, SAMPLE).is_none());
    }

    #[test]
    fn average_luma_matches_pixel_values() {
        assert!(average_luma(&[], 0, 0, 1).is_none());
        assert!(
            average_luma(&[0u8; 3], 1, 1, 1).is_none(),
            "数据不足 4 字节"
        );
        let white = [255u8, 255, 255, 255];
        assert!((average_luma(&white, 1, 1, 1).unwrap() - 1.0).abs() < 1e-9);
        let black = [0u8, 0, 0, 255];
        assert!(average_luma(&black, 1, 1, 1).unwrap() < 1e-9);
    }

    #[test]
    fn average_luma_ignores_step_zero() {
        let white = [255u8, 255, 255, 255];
        assert_eq!(
            average_luma(&white, 1, 1, 0),
            average_luma(&white, 1, 1, 1),
            "步长 0 应按 1 处理而不是死循环"
        );
    }

    #[test]
    fn average_luma_with_step_samples_a_grid() {
        // 2×2 全白图，步长 2 只采到 (0,0) 一个点，结果仍是全白。
        let white = [255u8; 16];
        assert!((average_luma(&white, 2, 2, 2).unwrap() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn keeps_dominant_hue() {
        let sample =
            sample_pixels(&solid(0x76, 0xA9, 0xFA), SAMPLE, SAMPLE).unwrap();
        let hue = sample.seeds[0].hsl().h;
        assert!((hue - 217.0).abs() < 8.0, "hue was {hue}");
    }

    #[test]
    fn separated_hues_yield_distinct_seeds() {
        let sample = sample_pixels(&two_hues(), SAMPLE, SAMPLE).unwrap();
        let gap = hue_gap(sample.seeds[0].hsl().h, sample.seeds[1].hsl().h);
        assert!(gap >= 30.0, "gap was {gap}");
    }

    #[test]
    fn grayscale_uses_its_own_tone() {
        let sample =
            sample_pixels(&solid(0x80, 0x80, 0x80), SAMPLE, SAMPLE).unwrap();
        // 灰阶壁纸没有色相可挑，三个种子都落在均值上，交给 monochrome 路径。
        for seed in sample.seeds {
            assert_eq!(seed, Rgb::new(0x80, 0x80, 0x80));
            assert!(seed.hsl().s < 0.02, "灰阶种子的饱和度应为 0");
        }
    }

    #[test]
    fn monochrome_wallpaper_yields_neutral_primary() {
        let sample =
            sample_pixels(&solid(0x80, 0x80, 0x80), SAMPLE, SAMPLE).unwrap();
        let palette = generate(&PaletteInput {
            dark: true,
            seeds: sample.seeds,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        });
        let primary = palette.primary.hsl();
        assert!(
            primary.s < 0.12,
            "灰阶壁纸不该生成高饱和主色，实际 {primary:?}"
        );
    }

    #[test]
    fn luma_tracks_brightness() {
        let dark = sample_pixels(&solid(10, 10, 10), SAMPLE, SAMPLE).unwrap();
        let light =
            sample_pixels(&solid(240, 240, 240), SAMPLE, SAMPLE).unwrap();
        assert!(dark.luma < 0.10, "luma {}", dark.luma);
        assert!(light.luma > 0.80, "luma {}", light.luma);
    }

    #[test]
    fn dark_palette_has_dark_surface() {
        let palette = generate(&input(true));
        assert!(palette.dark);
        assert!(palette.surface.relative_luma() < 0.10);
    }

    #[test]
    fn light_palette_has_light_surface() {
        let palette = generate(&input(false));
        assert!(palette.surface.relative_luma() > 0.80);
    }

    #[test]
    fn every_pair_meets_wcag() {
        for dark in [true, false] {
            let palette = generate(&input(dark));
            for (name, ratio) in palette.contrast_pairs() {
                assert!(ratio >= WCAG_MIN, "{name} = {ratio} (dark = {dark})");
            }
        }
    }

    #[test]
    fn generation_is_deterministic() {
        assert_eq!(generate(&input(true)), generate(&input(true)));
    }

    #[test]
    fn boost_and_tint_are_clamped() {
        let mut input = input(true);
        input.chroma_boost = 99.0;
        input.surface_tint = -5.0;
        let palette = generate(&input);
        assert!(palette.surface.relative_luma() < 0.10);
    }
}
