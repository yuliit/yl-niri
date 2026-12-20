//! Material 3 色阶调色板（tonal palette）。
//!
//! 这是 Material You / Material Theme Builder 里「一组种子色展开成 0–100 的
//! 13 级色阶」的那套调色板。每个色阶叫一个 tone：0 为黑、100 为白，tone 的
//! 数值就是 CIE L* 明度，因此不同色相的同号 tone 看起来「一样亮」，这正是
//! 调色板能直接选色、且任意前景/背景组合对比度稳定的原因。
//!
//! 本模块只做数学，不读文件、不碰 GUI：把 tone 换算成相对亮度，再用二分法
//! 求出满足该亮度的 HSL 明度。色相与饱和度沿整条色阶保持不变（对应 HCT 的
//! 恒定 chroma），因此色阶看起来是同一颜色的明暗梯度，而不是逐级变色。

use crate::color::{Hsl, Rgb};

/// 标准色阶节点。
pub const TONES: [u8; 13] =
    [0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 95, 99, 100];

/// 错误色固定色相（M3 的 error 色板为固定红）。
///
/// 用 HSL 色相 6°（偏橙的纯红），对应 Material 的 `#B3261E` 一档。
pub const ERROR_HUE: f64 = 6.0;
/// 错误色饱和度。
pub const ERROR_SAT: f64 = 0.78;

/// 灰阶壁纸（monochrome）下强调色允许的最高饱和度。
pub const MONOCHROME_MAX_SAT: f64 = 0.06;

/// 判定种子是否灰阶的饱和度上限。
pub const MONOCHROME_SEED_SAT: f64 = 0.10;

/// tone → 目标相对亮度。
///
/// CIE L* 到相对亮度 Y 的换算是 `Y = ((L*+16)/116)^3`；这里再减去 tone 0 的
/// 基线并归一化，使 tone 0 精确为 0、tone 100 精确为 1，避免出现「近黑却
/// 不是黑」的边界误差。
pub fn luminance_for_tone(tone: f64) -> f64 {
    let t = tone.clamp(0.0, 100.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 100.0 {
        return 1.0;
    }
    let y = ((t + 16.0) / 116.0).powi(3);
    let base = (16.0f64 / 116.0).powi(3);
    ((y - base) / (1.0 - base)).clamp(0.0, 1.0)
}

/// 求某一色相/饱和度在指定 tone 上的颜色。
///
/// 相对亮度随 HSL 明度单调递增，所以用 14 次二分即可把误差压到 1e-4 量级，
/// 比逐级查表更平滑（允许 tone 取 6、12、17 这类非标准节点）。
pub fn tone_color(hue: f64, sat: f64, tone: f64) -> Rgb {
    let target = luminance_for_tone(tone);
    if target <= 0.0 {
        return Rgb::new(0, 0, 0);
    }
    if target >= 1.0 {
        return Rgb::WHITE;
    }

    let hue = hue.rem_euclid(360.0);
    let sat = sat.clamp(0.0, 1.0);
    let mut lo = 0.0f64;
    let mut hi = 1.0f64;
    for _ in 0..14 {
        let mid = 0.5 * (lo + hi);
        let luma = Hsl {
            h: hue,
            s: sat,
            l: mid,
        }
        .to_rgb()
        .relative_luma();
        if luma < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Hsl {
        h: hue,
        s: sat,
        l: 0.5 * (lo + hi),
    }
    .to_rgb()
}

/// 一条色阶：恒定色相与饱和度，13 个 tone。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TonalPalette {
    pub hue: f64,
    pub sat: f64,
    pub tones: [Rgb; 13],
}

impl TonalPalette {
    /// 生成整条色阶。
    pub fn build(hue: f64, sat: f64) -> Self {
        let hue = hue.rem_euclid(360.0);
        let sat = sat.clamp(0.0, 1.0);
        Self {
            hue,
            sat,
            tones: TONES.map(|tone| tone_color(hue, sat, tone as f64)),
        }
    }

    /// 取任意 tone（不必是标准节点）。
    pub fn at(&self, tone: f64) -> Rgb {
        tone_color(self.hue, self.sat, tone)
    }

    /// 13 个色阶的十六进制串，用于打印调色板。
    pub fn hexes(&self) -> Vec<String> {
        self.tones.iter().map(|c| c.to_hex()).collect()
    }

    /// 该色阶的明度是否单调递增（色阶正确性的基本断言）。
    pub fn is_monotonic(&self) -> bool {
        self.tones
            .windows(2)
            .all(|pair| pair[0].relative_luma() <= pair[1].relative_luma())
    }
}

/// 一套完整调色板：五个强调/中性色阶 + 错误色阶。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TonalSet {
    pub primary: TonalPalette,
    pub secondary: TonalPalette,
    pub tertiary: TonalPalette,
    pub neutral: TonalPalette,
    pub neutral_variant: TonalPalette,
    pub error: TonalPalette,
}

impl TonalSet {
    /// 由三个种子色构建。
    ///
    /// 饱和度按 M3 的角色比例缩放：主色最高、次色最低、第三色居中；中性色阶
    /// 只带一点主题色相（`surface_tint`），对应「表面色随壁纸偏色」。
    ///
    /// 三个种子都接近灰阶时走 Material 的 monochrome 方案：不再给主色补足
    /// 到 32% 饱和度，否则一张黑白壁纸会得到一套「红色主题」——色相来自
    /// 灰度像素那个没有意义的 0°，饱和度却是硬加上去的。
    pub fn build(
        seeds: [Rgb; 3],
        chroma_boost: f64,
        surface_tint: f64,
    ) -> Self {
        let boost = chroma_boost.clamp(0.60, 1.40);
        let tint = surface_tint.clamp(0.04, 0.45);
        let hue = seeds[0].hsl().h;
        let monochrome =
            seeds.iter().all(|seed| seed.hsl().s <= MONOCHROME_SEED_SAT);

        let accent = |seed: Rgb, lo: f64, hi: f64| {
            let scaled = seed.hsl().s * boost;
            if monochrome {
                scaled.clamp(0.0, MONOCHROME_MAX_SAT)
            } else {
                scaled.clamp(lo, hi)
            }
        };

        Self {
            primary: TonalPalette::build(hue, accent(seeds[0], 0.32, 0.92)),
            secondary: TonalPalette::build(
                seeds[1].hsl().h,
                accent(seeds[1], 0.16, 0.55),
            ),
            tertiary: TonalPalette::build(
                seeds[2].hsl().h,
                accent(seeds[2], 0.26, 0.75),
            ),
            neutral: TonalPalette::build(hue, (tint * 0.30).clamp(0.0, 0.14)),
            neutral_variant: TonalPalette::build(
                hue,
                (tint * 0.60).clamp(0.0, 0.28),
            ),
            error: TonalPalette::build(ERROR_HUE, ERROR_SAT),
        }
    }

    /// 六条色阶，按打印顺序排列。
    pub fn rows(&self) -> [(&'static str, TonalPalette); 6] {
        [
            ("primary", self.primary),
            ("secondary", self.secondary),
            ("tertiary", self.tertiary),
            ("neutral", self.neutral),
            ("neutral_variant", self.neutral_variant),
            ("error", self.error),
        ]
    }

    /// 某条色阶在指定 tone 上的颜色，供语义角色映射使用。
    pub fn tone(&self, role: TonalRole, tone: f64) -> Rgb {
        self.palette(role).at(tone)
    }

    pub fn palette(&self, role: TonalRole) -> &TonalPalette {
        match role {
            TonalRole::Primary => &self.primary,
            TonalRole::Secondary => &self.secondary,
            TonalRole::Tertiary => &self.tertiary,
            TonalRole::Neutral => &self.neutral,
            TonalRole::NeutralVariant => &self.neutral_variant,
            TonalRole::Error => &self.error,
        }
    }
}

/// 色阶角色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TonalRole {
    Primary,
    Secondary,
    Tertiary,
    Neutral,
    NeutralVariant,
    Error,
}

impl TonalRole {
    pub fn name(self) -> &'static str {
        match self {
            TonalRole::Primary => "primary",
            TonalRole::Secondary => "secondary",
            TonalRole::Tertiary => "tertiary",
            TonalRole::Neutral => "neutral",
            TonalRole::NeutralVariant => "neutral_variant",
            TonalRole::Error => "error",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::DEFAULT_SEEDS;

    #[test]
    fn luminance_endpoints_are_exact() {
        assert_eq!(luminance_for_tone(0.0), 0.0);
        assert_eq!(luminance_for_tone(100.0), 1.0);
        assert!(
            luminance_for_tone(50.0) > 0.18 && luminance_for_tone(50.0) < 0.20
        );
    }

    #[test]
    fn tone_color_hits_target_luminance() {
        for tone in [10.0, 20.0, 40.0, 80.0, 90.0] {
            for hue in [0.0, 60.0, 210.0, 300.0] {
                let color = tone_color(hue, 0.85, tone);
                let got = color.relative_luma();
                let want = luminance_for_tone(tone);
                assert!(
                    (got - want).abs() < 0.01,
                    "hue {hue} tone {tone}：得到 {got}，期望 {want}"
                );
            }
        }
    }

    #[test]
    fn tone_color_keeps_hue() {
        let color = tone_color(210.0, 0.8, 40.0);
        let hue = color.hsl().h;
        assert!((hue - 210.0).abs() < 6.0, "hue = {hue}");
    }

    #[test]
    fn palettes_are_monotonic() {
        let set = TonalSet::build(DEFAULT_SEEDS, 1.0, 0.22);
        for (name, palette) in set.rows() {
            assert!(palette.is_monotonic(), "{name} 色阶明度非单调");
        }
    }

    #[test]
    fn tone_40_and_80_meet_wcag() {
        let set = TonalSet::build(DEFAULT_SEEDS, 1.0, 0.22);
        for role in [
            TonalRole::Primary,
            TonalRole::Secondary,
            TonalRole::Tertiary,
        ] {
            let dark = crate::contrast::contrast_ratio(
                set.tone(role, 80.0),
                set.tone(role, 20.0),
            );
            let light = crate::contrast::contrast_ratio(
                set.tone(role, 40.0),
                set.tone(role, 100.0),
            );
            assert!(dark >= 4.5, "{} 深色对比度 {dark}", role.name());
            assert!(light >= 4.5, "{} 浅色对比度 {light}", role.name());
        }
    }

    #[test]
    fn tint_controls_neutral_saturation() {
        let faint = TonalSet::build(DEFAULT_SEEDS, 1.0, 0.05);
        let strong = TonalSet::build(DEFAULT_SEEDS, 1.0, 0.40);
        assert!(strong.neutral.sat > faint.neutral.sat);
        assert!(strong.neutral_variant.sat > strong.neutral.sat);
    }

    #[test]
    fn hexes_have_thirteen_entries() {
        let palette = TonalPalette::build(210.0, 0.5);
        assert_eq!(palette.hexes().len(), TONES.len());
        assert!(palette
            .hexes()
            .iter()
            .all(|h| h.starts_with('#') && h.len() == 7));
    }

    #[test]
    fn monochrome_seeds_keep_accent_neutral() {
        let gray = Rgb::new(0x80, 0x80, 0x80);
        let set = TonalSet::build([gray; 3], 1.0, 0.22);
        assert!(set.primary.sat <= MONOCHROME_MAX_SAT);
        assert!(set.secondary.sat <= MONOCHROME_MAX_SAT);
        assert!(set.tertiary.sat <= MONOCHROME_MAX_SAT);
    }

    #[test]
    fn chromatic_seeds_keep_standard_accent_floors() {
        let set = TonalSet::build(DEFAULT_SEEDS, 1.0, 0.22);
        assert!(set.primary.sat >= 0.32);
        assert!(set.secondary.sat >= 0.16);
    }
}
