//! 深浅主题判定。
//!
//! `mode = "auto"` 时依据壁纸平均亮度决定深色或浅色主题，阈值与 GAMUT 的
//! 「壁纸偏暗则用深色主题」思路一致。

use crate::config::ThemeMode;

/// `auto` 模式下判定为深色主题的壁纸亮度阈值。
pub const AUTO_DARK_THRESHOLD: f64 = 0.50;

/// 结合配置模式与壁纸亮度，得出最终是否为深色主题。
pub fn effective_dark(mode: ThemeMode, wall_luma: f64) -> bool {
    match mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::Auto => wall_luma < AUTO_DARK_THRESHOLD,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_modes_ignore_luma() {
        assert!(effective_dark(ThemeMode::Dark, 0.99));
        assert!(!effective_dark(ThemeMode::Light, 0.01));
    }

    #[test]
    fn auto_follows_wallpaper() {
        assert!(effective_dark(ThemeMode::Auto, 0.20));
        assert!(!effective_dark(ThemeMode::Auto, 0.80));
    }
}
