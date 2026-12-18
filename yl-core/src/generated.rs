//! `generated/` 派生文件的读取契约。
//!
//! `render/*` 负责「写」，本模块负责「读」。两边共用同一套字段名，任何一侧
//! 改动字段都会让另一侧的往返测试失败，从而避免契约悄悄漂移。
//!
//! 这里只放数据结构，不碰文件系统；真正读盘由上层组件调用
//! [`crate::paths::generated_dir`] 后自行 `toml::from_str`。

use serde::{Deserialize, Serialize};

use crate::color::Rgb;

/// 解析十六进制色，失败时回退为中性灰，保证渲染不 panic。
pub fn hex_rgb(value: &str) -> Rgb {
    Rgb::from_hex(value).unwrap_or(Rgb::new(0x80, 0x80, 0x80))
}

/// 解析十六进制色与透明度，`alpha` 由配置文件里的浮点单独提供。
pub fn hex_rgba(value: &str, alpha: f64) -> [u8; 4] {
    let rgb = hex_rgb(value);
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    [rgb.r, rgb.g, rgb.b, a]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarColors {
    pub surface: String,
    pub surface_low: String,
    pub surface_container: String,
    pub surface_high: String,
    pub surface_highest: String,
    pub on_surface: String,
    pub on_surface_variant: String,
    pub primary: String,
    pub on_primary: String,
    pub primary_container: String,
    pub on_primary_container: String,
    pub secondary: String,
    pub on_secondary: String,
    pub tertiary: String,
    pub on_tertiary: String,
    pub outline: String,
    pub outline_variant: String,
    pub error: String,
    pub on_error: String,
    pub glass_highlight: String,
}

/// 缺省为真的布尔项，供派生文件新增字段时向后兼容。
fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarModules {
    pub window: bool,
    pub media: bool,
    pub metrics: bool,
    pub network: bool,
    pub audio: bool,
    pub mic: bool,
    /// 输入法图标。老派生文件里没有这一项，缺省按开启处理。
    #[serde(default = "yes")]
    pub ime: bool,
    pub tray: bool,
    pub bluetooth: bool,
    pub updates: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarFile {
    pub style: String,
    pub dock: String,
    pub height: u32,
    pub margin_top: u32,
    pub margin_side: u32,
    pub island_radius: u32,
    pub chip_radius: u32,
    pub bar_alpha: f64,
    pub chip_alpha: f64,
    pub font: String,
    pub font_size: u32,
    pub clock_seconds: bool,
    pub modules: BarModules,
    pub colors: BarColors,
}

impl BarFile {
    /// 状态栏是否为三段岛屿式。
    pub fn is_islands(&self) -> bool {
        self.style == "islands"
    }

    /// 顶部预留高度 = 高度 + 上边距，由状态栏的 exclusive zone 一次性扣掉。
    pub fn reserved_height(&self) -> u32 {
        self.height + self.margin_top
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotifyColors {
    pub surface: String,
    pub surface_container: String,
    pub on_surface: String,
    pub on_surface_variant: String,
    pub primary: String,
    pub on_primary: String,
    pub error: String,
    pub on_error: String,
    pub outline: String,
    pub glass_highlight: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotifyFile {
    pub backend: String,
    pub timeout: u32,
    pub width: u32,
    pub margin: u32,
    pub radius: u32,
    pub gap: u32,
    /// 通知贴哪个角；旧派生文件缺这个字段时按右上角处理。
    #[serde(default = "default_notify_position")]
    pub position: String,
    pub font: String,
    pub font_size: u32,
    pub colors: NotifyColors,
}

fn default_notify_position() -> String {
    String::from("top-right")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TermColors {
    pub background: String,
    pub foreground: String,
    pub cursor: String,
    pub cursor_text: String,
    pub selection_background: String,
    pub selection_foreground: String,
    pub ansi: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TermFile {
    pub backend: String,
    pub font: String,
    pub font_size: u32,
    pub opacity: f64,
    pub padding: u32,
    pub scrollback: u32,
    pub colors: TermColors,
}

impl TermColors {
    /// 取第 `index` 个 ANSI 色位；超出范围时回退前景色。
    pub fn ansi(&self, index: usize) -> Rgb {
        self.ansi
            .get(index)
            .map(|value| hex_rgb(value))
            .unwrap_or_else(|| hex_rgb(&self.foreground))
    }

    /// 默认前景色。
    pub fn foreground(&self) -> Rgb {
        hex_rgb(&self.foreground)
    }

    /// 默认背景色。
    pub fn background(&self) -> Rgb {
        hex_rgb(&self.background)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::palette::{generate, PaletteInput, DEFAULT_SEEDS};
    use crate::render::{bar, notify, term, RenderInput};

    fn palette() -> crate::palette::Palette {
        generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        })
    }

    #[test]
    fn bar_render_roundtrips_into_contract() {
        let config = Config::default();
        let palette = palette();
        let text = bar::render(&RenderInput {
            config: &config,
            palette: &palette,
        });
        let parsed: BarFile =
            toml::from_str(&text).expect("yl-bar.toml 必须能被解析");
        assert_eq!(parsed.height, config.bar.height);
        assert_eq!(parsed.margin_top, config.bar.margin_top);
        assert!(parsed.is_islands());
        assert_eq!(parsed.reserved_height(), 46);
        assert_eq!(parsed.modules.window, config.bar.modules.window);
        assert_eq!(parsed.colors.surface, palette.surface.to_hex());
    }

    #[test]
    fn notify_render_roundtrips_into_contract() {
        let config = Config::default();
        let palette = palette();
        let text = notify::render(&RenderInput {
            config: &config,
            palette: &palette,
        });
        let parsed: NotifyFile =
            toml::from_str(&text).expect("yl-notify.toml 必须能被解析");
        assert_eq!(parsed.backend, "yl-notify");
        assert_eq!(parsed.timeout, config.notify.timeout);
        assert_eq!(parsed.width, 360);
        assert_eq!(parsed.colors.primary, palette.primary.to_hex());
        assert_eq!(parsed.position, "top-right");
    }

    #[test]
    fn notify_position_roundtrips_and_defaults() {
        let mut config = Config::default();
        config.notify.position = crate::config::NotifyPosition::BottomLeft;
        let palette = palette();
        let text = notify::render(&RenderInput {
            config: &config,
            palette: &palette,
        });
        let parsed: NotifyFile = toml::from_str(&text).expect("必须能被解析");
        assert_eq!(parsed.position, "bottom-left");

        // 旧派生文件没有 position 字段时按右上角兜底。
        let legacy = text.replace("position = \"bottom-left\"\n", "");
        let parsed: NotifyFile =
            toml::from_str(&legacy).expect("缺字段也要能解析");
        assert_eq!(parsed.position, "top-right");
    }

    #[test]
    fn term_render_roundtrips_into_contract() {
        let config = Config::default();
        let palette = palette();
        let text = term::render(&RenderInput {
            config: &config,
            palette: &palette,
        });
        let parsed: TermFile =
            toml::from_str(&text).expect("yl-term.toml 必须能被解析");
        assert_eq!(parsed.backend, "yl-term");
        assert_eq!(parsed.colors.ansi.len(), 16);
        assert_eq!(parsed.colors.foreground(), palette.on_surface);
        assert_eq!(parsed.colors.background(), term::background(&palette));
        assert_eq!(parsed.colors.ansi(1), palette.error);
    }

    #[test]
    fn hex_helpers_are_forgiving() {
        assert_eq!(hex_rgb("#ff0000"), Rgb::new(255, 0, 0));
        assert_eq!(hex_rgb("bad-value"), Rgb::new(0x80, 0x80, 0x80));
        assert_eq!(hex_rgba("#000000", 0.5)[3], 128);
        assert_eq!(hex_rgba("#ffffff", 2.0)[3], 255);
    }
}
