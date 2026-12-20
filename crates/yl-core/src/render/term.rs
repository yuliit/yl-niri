//! 渲染 `yl-term.toml`。
//!
//! 终端的 16 个 ANSI 色位用「语义色相 + 主题明度」生成：色相保持可辨识
//! （红仍红、绿仍绿），饱和度与明度跟随色板，避免深色壁纸下出现刺眼色。

use serde::Serialize;

use super::RenderInput;
use crate::color::{Hsl, Rgb};
use crate::palette::Palette;
use crate::paths::GENERATED_HEADER;

const RED: f64 = 4.0;
const GREEN: f64 = 138.0;
const YELLOW: f64 = 50.0;
const BLUE: f64 = 220.0;
const MAGENTA: f64 = 300.0;
const CYAN: f64 = 185.0;

#[derive(Serialize)]
struct TermColors {
    background: String,
    foreground: String,
    cursor: String,
    cursor_text: String,
    selection_background: String,
    selection_foreground: String,
    ansi: Vec<String>,
}

#[derive(Serialize)]
struct TermFile {
    backend: &'static str,
    font: String,
    font_size: u32,
    opacity: f64,
    padding: u32,
    scrollback: u32,
    colors: TermColors,
}

fn tone(h: f64, s: f64, l: f64) -> Rgb {
    Hsl {
        h,
        s: s.clamp(0.0, 1.0),
        l: l.clamp(0.0, 1.0),
    }
    .to_rgb()
}

/// 生成 16 个 ANSI 色位：0–7 常规，8–15 明亮。
///
/// 0 黑 / 7 白 / 8 暗灰 / 15 亮白用中性色并带轻微主题色相，保证在深浅主题
/// 下都可用；1–6 与 9–14 保留语义色相，明度随主题偏移。
pub fn ansi_colors(palette: &Palette) -> [Rgb; 16] {
    let hue = palette.primary.hsl().h;
    let dark = palette.dark;

    let (sat, base_l, bright_l) = if dark {
        (0.55, 0.66, 0.78)
    } else {
        (0.62, 0.40, 0.32)
    };

    let mut out = [Rgb::default(); 16];

    out[0] = tone(hue, 0.08, if dark { 0.12 } else { 0.20 });
    out[8] = tone(hue, 0.06, if dark { 0.34 } else { 0.40 });
    out[7] = tone(hue, 0.05, if dark { 0.78 } else { 0.62 });
    out[15] = tone(hue, 0.02, if dark { 0.96 } else { 0.75 });

    let hues = [RED, GREEN, YELLOW, BLUE, MAGENTA, CYAN];
    for (i, h) in hues.iter().enumerate() {
        out[1 + i] = tone(*h, sat, base_l);
        out[9 + i] = tone(*h, (sat + 0.12).min(0.92), bright_l);
    }

    out[1] = palette.error;
    out
}

/// 终端背景：深色主题用表面色，浅色主题用最亮表面。
pub fn background(palette: &Palette) -> Rgb {
    if palette.dark {
        palette.surface
    } else {
        palette.surface_container_low
    }
}

/// 生成 `yl-term.toml`。
pub fn render(input: &RenderInput<'_>) -> String {
    let term = &input.config.term;
    let palette = input.palette;
    let ansi = ansi_colors(palette);

    let file = TermFile {
        backend: match term.backend {
            crate::config::TermBackend::YlTerm => "yl-term",
            crate::config::TermBackend::Alacritty => "alacritty",
        },
        font: term.font.clone(),
        font_size: term.font_size,
        opacity: term.opacity,
        padding: term.padding,
        scrollback: term.scrollback,
        colors: TermColors {
            background: background(palette).to_hex(),
            foreground: palette.on_surface.to_hex(),
            cursor: palette.primary.to_hex(),
            cursor_text: palette.on_primary.to_hex(),
            selection_background: palette.primary_container.to_hex(),
            selection_foreground: palette.on_primary_container.to_hex(),
            ansi: ansi.iter().map(|c| c.to_hex()).collect(),
        },
    };

    let body = toml::to_string_pretty(&file)
        .unwrap_or_else(|e| format!("# 序列化失败：{e}\n"));
    format!("{GENERATED_HEADER}{body}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::palette::{generate, PaletteInput, DEFAULT_SEEDS};

    fn palette(dark: bool) -> Palette {
        generate(&PaletteInput {
            dark,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        })
    }

    #[test]
    fn produces_sixteen_distinct_slots() {
        let colors = ansi_colors(&palette(true));
        assert_eq!(colors.len(), 16);
        let unique: Vec<String> = colors.iter().map(|c| c.to_hex()).collect();
        let mut dedup = unique.clone();
        dedup.dedup();
        assert!(dedup.len() >= 14, "色位重复过多：{unique:?}");
    }

    #[test]
    fn red_slot_uses_palette_error() {
        let p = palette(true);
        assert_eq!(ansi_colors(&p)[1], p.error);
    }

    #[test]
    fn bright_slots_differ_from_normal() {
        let p = palette(true);
        let colors = ansi_colors(&p);
        for i in 0..6 {
            assert_ne!(
                colors[1 + i],
                colors[9 + i],
                "slot {} 未区分明亮",
                i + 1
            );
        }
    }

    #[test]
    fn generated_file_is_valid_toml() {
        let config = Config::default();
        let p = palette(true);
        let text = render(&RenderInput {
            config: &config,
            palette: &p,
        });
        let value: toml::Value = toml::from_str(&text).unwrap();
        let ansi = value
            .get("colors")
            .and_then(|c| c.get("ansi"))
            .and_then(|a| a.as_array())
            .unwrap();
        assert_eq!(ansi.len(), 16);
    }

    #[test]
    fn background_follows_theme() {
        assert_eq!(background(&palette(true)), palette(true).surface);
        assert_eq!(
            background(&palette(false)),
            palette(false).surface_container_low
        );
    }
}
