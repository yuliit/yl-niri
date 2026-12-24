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
    /// 贴在屏幕哪一侧：`top` / `bottom` / `left` / `right`。
    /// 老派生文件里没有这一项，缺省按顶部处理。
    #[serde(default = "default_bar_position")]
    pub position: String,
    pub dock: String,
    pub height: u32,
    pub margin_top: f64,
    /// 窗口、浮层与栏之间的间距。老派生文件里没有这一项，缺省按 3px 处理。
    #[serde(default = "default_window_gap")]
    pub window_gap: f64,
    pub margin_side: u32,
    pub island_radius: u32,
    pub chip_radius: u32,
    pub bar_alpha: f64,
    pub chip_alpha: f64,
    /// 材质档位：`glass` / `tonal` / `solid`。老派生文件里没有这一项，
    /// 缺省按玻璃处理。
    #[serde(default = "default_bar_surface")]
    pub surface: String,
    pub font: String,
    pub font_size: u32,
    pub clock_seconds: bool,
    /// 时钟旁是否显示日期。老派生文件里没有这一项，缺省按开启处理。
    #[serde(default = "yes")]
    pub clock_date: bool,
    /// 时钟右侧是否显示天气。老派生文件里没有这一项，缺省按开启处理。
    #[serde(default = "yes")]
    pub weather: bool,
    /// 天气城市：空串表示按公网 IP 自动定位。老派生文件里没有这一项，
    /// 缺省按自动定位处理。
    #[serde(default)]
    pub weather_city: String,
    pub modules: BarModules,
    pub colors: BarColors,
}

impl BarFile {
    /// 状态栏是否为三段岛屿式。
    pub fn is_islands(&self) -> bool {
        self.style == "islands"
    }

    /// 竖向条（左 / 右）：模块沿竖直方向排布。
    pub fn is_vertical(&self) -> bool {
        matches!(self.position.as_str(), "left" | "right")
    }

    /// 贴在屏幕底边：纵向排列时模块从下往上长。
    pub fn is_bottom(&self) -> bool {
        self.position == "bottom"
    }

    /// 贴在屏幕右缘：竖条里 `margin_side` 记的是距右缘的距离。
    pub fn is_right(&self) -> bool {
        self.position == "right"
    }

    /// layer-shell 的 exclusive zone 能表达的整数预留高度。
    ///
    /// 边距收小数（1.5px），而预留只能报整数，因此向上取整：宁可让工作区
    /// 多让开半像素，也不能让窗口压到栏上。
    pub fn reserved_height(&self) -> u32 {
        self.height + self.margin_top.ceil() as u32
    }

    /// 工作区边缘的目标位置：栏到屏幕边缘一档，窗口到栏另一档。
    ///
    /// 栏与屏幕边缘的间距是 `margin_top`，窗口与栏的间距是 `window_gap`，
    /// 因此从屏幕边缘算到窗口的总距离是「边距 + 厚度 + 窗口间距」。niri 的
    /// struts 按它把工作区收回来，窗口才不会离栏空出一道 `gaps`。
    pub fn content_top(&self) -> f64 {
        self.height as f64 + self.margin_top + self.window_gap
    }

    /// 浮层本体上缘距屏幕顶缘的距离（像素），与栏之间的留白是 `window_gap`。
    ///
    /// 浮层与窗口顶缘对齐，弹出时离栏的距离和应用窗口一致。layer-shell 的
    /// 边距只收整数，这里就近取整：浮层自己还有一圈阴影留白，半像素的差
    /// 落在透明区域里，看不出来。
    pub fn panel_top(&self) -> i32 {
        self.content_top().round() as i32
    }

    /// 栏的 exclusive zone 把可用区切掉的那一圈厚度。
    ///
    /// 合成器按「表面外缘 + 厚度 + 同一侧边距」把这一圈从可用区里切走，再
    /// 让别的 layer 从切口开始按自己的边距往里摆。别的浮层若把屏幕坐标直接
    /// 当边距，就会整体多缩进这一圈：状态栏设了 3px 间距，浮层却像隔了
    /// 三十几像素。实测顶栏 `margin_top = 2`、厚 30 时切口在 34，改成 22 后
    /// 在 74，两处都等于 `2 × 边距 + 厚度`。
    ///
    /// 竖条同理，切的是左右那一侧，厚度换成栏宽。
    pub fn usable_inset(&self) -> i32 {
        self.surface_thickness() as i32 + self.layer_margin() * 2
    }

    /// 表面厚度：可见厚度加上为小数边距让出的那 1px。
    ///
    /// layer-shell 的边距只收整数，1.5px 只能拆成「整数边距 + 表面内部
    /// 半像素留白」。表面因此比可见内容高 1px，多出来的透明部分在另一端，
    /// 由绘制层按 `margin_top` 的小数部分内缩。
    pub fn surface_thickness(&self) -> u32 {
        self.height + u32::from(self.margin_top.fract() > 0.0)
    }

    /// layer-shell 边距能表达的整数部分。
    pub fn layer_margin(&self) -> i32 {
        self.margin_top.floor() as i32
    }
}

fn default_bar_position() -> String {
    "top".into()
}

fn default_window_gap() -> f64 {
    3.0
}

fn default_bar_surface() -> String {
    "glass".into()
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
        assert_eq!(parsed.window_gap, config.bar.window_gap);
        assert!(parsed.is_islands());
        assert_eq!(parsed.reserved_height(), 40);
        assert_eq!(parsed.surface_thickness(), 38);
        assert_eq!(parsed.panel_top(), 43);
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
