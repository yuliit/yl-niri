//! WCAG 2.1 对比度校验。
//!
//! 色板生成后，所有「前景 / 背景」配对都会过一遍 `ensure_contrast`，不足
//! 4.5:1 时沿亮度轴逐步逼近，保证文字在任意壁纸下都清晰可读。

use crate::color::Rgb;

/// 正文文本的最低对比度（WCAG 2.1 AA）。
pub const WCAG_MIN: f64 = 4.5;

/// 计算两色对比度，结果范围 1.0..=21.0。
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let la = a.relative_luma();
    let lb = b.relative_luma();
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// 判断是否达到 `min` 对比度。
pub fn meets(a: Rgb, b: Rgb, min: f64) -> bool {
    contrast_ratio(a, b) >= min
}

/// 保证 `fg` 在 `bg` 上达到 `min` 对比度。
///
/// 策略与 GAMUT 一致：先原样尝试，再回退到纯白/近黑，最后沿亮度轴以 0.04
/// 为步长做 24 次逼近。返回最终可用的前景色。
pub fn ensure_contrast(bg: Rgb, fg: Rgb, min: f64) -> Rgb {
    if meets(bg, fg, min) {
        return fg;
    }

    let lighten = bg.relative_luma() < 0.32;
    let extreme = if lighten { Rgb::WHITE } else { Rgb::BLACK };
    if meets(bg, extreme, min) {
        return extreme;
    }

    let base = fg.hsl();
    let mut best = fg;
    let mut best_ratio = contrast_ratio(bg, fg);

    for step in 1..=24 {
        let delta = 0.04 * step as f64;
        let lightness = if lighten {
            base.l + delta
        } else {
            base.l - delta
        };
        let candidate = base.with_lightness(lightness).to_rgb();
        let ratio = contrast_ratio(bg, candidate);
        if ratio >= min {
            return candidate;
        }
        if ratio > best_ratio {
            best_ratio = ratio;
            best = candidate;
        }
    }

    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_on_black_is_max() {
        let ratio = contrast_ratio(Rgb::WHITE, Rgb::new(0, 0, 0));
        assert!((ratio - 21.0).abs() < 0.1);
    }

    #[test]
    fn identical_colors_are_one() {
        let c = Rgb::new(120, 120, 120);
        assert!((contrast_ratio(c, c) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn ratio_is_symmetric() {
        let a = Rgb::new(30, 40, 60);
        let b = Rgb::new(220, 210, 190);
        assert!((contrast_ratio(a, b) - contrast_ratio(b, a)).abs() < 1e-9);
    }

    #[test]
    fn low_contrast_foreground_is_lifted() {
        let bg = Rgb::new(20, 20, 24);
        let fg = Rgb::new(60, 62, 70);
        assert!(contrast_ratio(bg, fg) < WCAG_MIN);

        let fixed = ensure_contrast(bg, fg, WCAG_MIN);
        assert!(contrast_ratio(bg, fixed) >= WCAG_MIN);
    }

    #[test]
    fn already_good_foreground_is_untouched() {
        let bg = Rgb::new(20, 20, 24);
        let fg = Rgb::new(235, 236, 240);
        assert!(contrast_ratio(bg, fg) >= WCAG_MIN);
        assert_eq!(ensure_contrast(bg, fg, WCAG_MIN), fg);
    }

    #[test]
    fn light_background_darkens_foreground() {
        let bg = Rgb::new(246, 244, 250);
        let fg = Rgb::new(180, 178, 190);
        assert!(contrast_ratio(bg, fg) < WCAG_MIN);

        let fixed = ensure_contrast(bg, fg, WCAG_MIN);
        assert!(contrast_ratio(bg, fixed) >= WCAG_MIN);
        assert!(fixed.relative_luma() < bg.relative_luma());
    }
}
