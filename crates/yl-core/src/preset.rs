//! 主题预设。
//!
//! 预设只提供三个种子色，之后仍走 [`crate::palette::generate`] 的 M3 色阶
//! 展开：对比度校验、深浅模式与 `chroma_boost` 等调整项对预设一样生效，不
//! 存在「预设走另一条渲染路径」的分叉。
//!
//! 深色与浅色各给一组种子：Catppuccin 的深/浅对应官方的 Mocha / Latte 两套
//! 调色板；Nord 与 Gruvbox 没有独立的浅色版本，浅色取同色系里更深的强调色，
//! 这样在浅色主题的 tone 40 主色上不会褪成一片粉彩。

use crate::color::Rgb;
use crate::config::{Config, ThemePreset};
use crate::palette::{PaletteInput, DEFAULT_SEEDS};

/// 一套预设：深色与浅色模式各自的三个种子色。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    pub preset: ThemePreset,
    /// 设置界面与命令行展示的名字。
    pub label: &'static str,
    pub dark: [Rgb; 3],
    pub light: [Rgb; 3],
}

/// 全部可选预设（不含 `auto`）。
pub const PRESETS: [Preset; 4] = [
    Preset {
        preset: ThemePreset::Nord,
        label: "Nord",
        dark: [
            Rgb::new(0x88, 0xC0, 0xD0),
            Rgb::new(0xA3, 0xBE, 0x8C),
            Rgb::new(0xB4, 0x8E, 0xAD),
        ],
        light: [
            Rgb::new(0x5E, 0x81, 0xAC),
            Rgb::new(0xA3, 0xBE, 0x8C),
            Rgb::new(0xB4, 0x8E, 0xAD),
        ],
    },
    Preset {
        preset: ThemePreset::Catppuccin,
        label: "Catppuccin",
        dark: [
            Rgb::new(0x89, 0xB4, 0xFA),
            Rgb::new(0xCB, 0xA6, 0xF7),
            Rgb::new(0xF5, 0xC2, 0xE7),
        ],
        light: [
            Rgb::new(0x1E, 0x66, 0xF5),
            Rgb::new(0x88, 0x39, 0xEF),
            Rgb::new(0xEA, 0x76, 0xCB),
        ],
    },
    Preset {
        preset: ThemePreset::Gruvbox,
        label: "Gruvbox",
        dark: [
            Rgb::new(0xFE, 0x80, 0x19),
            Rgb::new(0xB8, 0xBB, 0x26),
            Rgb::new(0x83, 0xA5, 0x98),
        ],
        light: [
            Rgb::new(0xAF, 0x3A, 0x03),
            Rgb::new(0x79, 0x74, 0x0E),
            Rgb::new(0x45, 0x85, 0x88),
        ],
    },
    Preset {
        preset: ThemePreset::M3,
        label: "Material 3",
        dark: [
            Rgb::new(0x67, 0x50, 0xA4),
            Rgb::new(0x62, 0x5B, 0x71),
            Rgb::new(0x7D, 0x52, 0x60),
        ],
        light: [
            Rgb::new(0x67, 0x50, 0xA4),
            Rgb::new(0x62, 0x5B, 0x71),
            Rgb::new(0x7D, 0x52, 0x60),
        ],
    },
];

/// 查表；`auto` 没有固定种子，返回 `None`。
pub fn get(preset: ThemePreset) -> Option<&'static Preset> {
    PRESETS.iter().find(|entry| entry.preset == preset)
}

/// 展示名。`auto` 是「跟随壁纸」而不是一套配色。
pub fn label(preset: ThemePreset) -> &'static str {
    match get(preset) {
        Some(entry) => entry.label,
        None => "跟随壁纸",
    }
}

/// 预设的种子色；`auto` 返回 `None`。
pub fn seeds(preset: ThemePreset, dark: bool) -> Option<[Rgb; 3]> {
    get(preset).map(|entry| if dark { entry.dark } else { entry.light })
}

/// 用户显式填写的三个种子色（不足三个或解析失败视为未填）。
pub fn explicit_seeds(config: &Config) -> Option<[Rgb; 3]> {
    let mut parsed = Vec::with_capacity(3);
    for entry in &config.theme.seeds {
        if let Some(color) = Rgb::from_hex(entry) {
            parsed.push(color);
            if parsed.len() == 3 {
                break;
            }
        }
    }
    match parsed.len() {
        3 => Some([parsed[0], parsed[1], parsed[2]]),
        _ => None,
    }
}

/// 是否真的需要读壁纸取色。
///
/// 调用方据此跳过壁纸采样：设了预设或显式种子时，采样结果必然被丢弃，
/// 解码与缩放都成了白做的活。
pub fn uses_wallpaper(config: &Config) -> bool {
    config.theme.preset == ThemePreset::Auto && explicit_seeds(config).is_none()
}

/// 按优先级解出种子色。
///
/// 显式三色 > 预设 > 壁纸采样 > 内置默认。
pub fn resolve_seeds(
    config: &Config,
    dark: bool,
    sampled: Option<[Rgb; 3]>,
) -> [Rgb; 3] {
    explicit_seeds(config)
        .or_else(|| seeds(config.theme.preset, dark))
        .or(sampled)
        .unwrap_or(DEFAULT_SEEDS)
}

/// 组装色板输入，供 `yl theme`、`yld` 与各 GUI 组件共用一套口径。
pub fn palette_input(
    config: &Config,
    dark: bool,
    sampled: Option<[Rgb; 3]>,
) -> PaletteInput {
    PaletteInput {
        dark,
        seeds: resolve_seeds(config, dark, sampled),
        chroma_boost: config.theme.chroma_boost,
        surface_tint: config.theme.surface_tint,
    }
}

/// 程序化壁纸的基准色。
///
/// 只看「显式种子 / 预设 / 内置默认」，**不看当前壁纸的采样结果**：拿采样当基准
/// 会形成反馈——切一次内置风格，色相就跟着上一张壁纸漂一次，设置里的缩略图和
/// 锁屏（都按配置复现壁纸）也就和桌面上的画面对不上了。基准色必须是配置的纯函数，
/// `yld`、`yl wall generate`、设置缩略图与锁屏才能画出同一张图。
pub fn wallpaper_base(config: &Config) -> Rgb {
    resolve_seeds(config, true, None)[0]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contrast::WCAG_MIN;
    use crate::palette::generate;

    fn config_with(preset: ThemePreset) -> Config {
        let mut config = Config::default();
        config.theme.preset = preset;
        config
    }

    #[test]
    fn every_preset_round_trips_through_name() {
        for entry in PRESETS {
            assert_eq!(
                ThemePreset::parse(entry.preset.name()),
                Some(entry.preset)
            );
            assert_eq!(label(entry.preset), entry.label);
        }
        assert_eq!(ThemePreset::parse("auto"), Some(ThemePreset::Auto));
        assert_eq!(ThemePreset::parse("nope"), None);
    }

    #[test]
    fn auto_has_no_fixed_seeds() {
        assert!(seeds(ThemePreset::Auto, true).is_none());
        assert!(seeds(ThemePreset::Auto, false).is_none());
    }

    #[test]
    fn explicit_seeds_beat_preset() {
        let mut config = config_with(ThemePreset::Nord);
        config.theme.seeds =
            vec!["#ff0000".into(), "#00ff00".into(), "#0000ff".into()];
        let seeds = resolve_seeds(&config, true, None);
        assert_eq!(seeds[0], Rgb::new(255, 0, 0));
        assert!(!uses_wallpaper(&config));
    }

    #[test]
    fn preset_beats_wallpaper_sampling() {
        let config = config_with(ThemePreset::Gruvbox);
        let sampled = Some([Rgb::new(1, 2, 3); 3]);
        assert_eq!(
            resolve_seeds(&config, true, sampled),
            seeds(ThemePreset::Gruvbox, true).unwrap()
        );
        assert!(!uses_wallpaper(&config));
    }

    #[test]
    fn wallpaper_base_ignores_current_wallpaper_and_follows_config() {
        // 自动主题 + 没有显式种子：基准色固定为内置默认，与上一张壁纸无关，
        // 这样反复切换内置风格时色相不会一路漂移。
        let config = Config::default();
        assert_eq!(wallpaper_base(&config), DEFAULT_SEEDS[0]);

        // 显式种子优先，预设次之：基准色必须和色板取的是同一个主色。
        let mut explicit = Config::default();
        explicit.theme.seeds =
            vec!["#123456".into(), "#234567".into(), "#345678".into()];
        assert_eq!(wallpaper_base(&explicit), Rgb::new(0x12, 0x34, 0x56));

        let preset_config = config_with(ThemePreset::Nord);
        assert_eq!(
            wallpaper_base(&preset_config),
            seeds(ThemePreset::Nord, true).unwrap()[0]
        );
    }

    #[test]
    fn auto_falls_back_to_sampled_then_default() {
        let config = Config::default();
        assert!(uses_wallpaper(&config));
        let sampled = Some([Rgb::new(9, 8, 7); 3]);
        assert_eq!(
            resolve_seeds(&config, true, sampled),
            [Rgb::new(9, 8, 7); 3]
        );
        assert_eq!(resolve_seeds(&config, true, None), DEFAULT_SEEDS);
    }

    #[test]
    fn preset_drives_primary_hue() {
        for entry in PRESETS {
            for dark in [true, false] {
                let palette = generate(&palette_input(
                    &config_with(entry.preset),
                    dark,
                    None,
                ));
                let want = seeds(entry.preset, dark).unwrap()[0].hsl().h;
                let got = palette.primary.hsl().h;
                let gap = (want - got).abs().rem_euclid(360.0);
                assert!(
                    gap.min(360.0 - gap) < 8.0,
                    "{} 的主色相偏离种子",
                    entry.label
                );
            }
        }
    }

    #[test]
    fn every_preset_meets_contrast() {
        for entry in PRESETS {
            for dark in [true, false] {
                let palette = generate(&palette_input(
                    &config_with(entry.preset),
                    dark,
                    None,
                ));
                for (pair, ratio) in palette.contrast_pairs() {
                    assert!(
                        ratio >= WCAG_MIN - 0.01,
                        "{}（{}）{pair} 对比度 {ratio:.2} 不达标",
                        entry.label,
                        if dark { "深色" } else { "浅色" }
                    );
                }
            }
        }
    }
}
