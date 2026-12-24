//! 渲染 `yl-bar.toml`。
//!
//! 状态栏自己读这个文件，因此这里的字段就是 `yl-bar` 的对外契约：
//! 几何、透明度、模块开关与完整配色。

use serde::Serialize;

use super::RenderInput;
use crate::color::Rgb;
use crate::config::{BarPosition, BarStyle, BarSurface, DockMode};
use crate::palette::Palette;
use crate::paths::GENERATED_HEADER;

#[derive(Serialize)]
struct BarColors {
    surface: String,
    surface_low: String,
    surface_container: String,
    surface_high: String,
    surface_highest: String,
    on_surface: String,
    on_surface_variant: String,
    primary: String,
    on_primary: String,
    primary_container: String,
    on_primary_container: String,
    secondary: String,
    on_secondary: String,
    tertiary: String,
    on_tertiary: String,
    outline: String,
    outline_variant: String,
    error: String,
    on_error: String,
    glass_highlight: String,
}

#[derive(Serialize)]
struct Modules {
    window: bool,
    media: bool,
    metrics: bool,
    network: bool,
    audio: bool,
    mic: bool,
    ime: bool,
    tray: bool,
    bluetooth: bool,
    updates: bool,
}

#[derive(Serialize)]
struct BarFile {
    style: &'static str,
    position: &'static str,
    dock: &'static str,
    height: u32,
    margin_top: f64,
    window_gap: f64,
    margin_side: u32,
    island_radius: u32,
    chip_radius: u32,
    bar_alpha: f64,
    chip_alpha: f64,
    surface: &'static str,
    font: String,
    font_size: u32,
    clock_seconds: bool,
    clock_date: bool,
    weather: bool,
    weather_city: String,
    modules: Modules,
    colors: BarColors,
}

fn style_name(style: BarStyle) -> &'static str {
    match style {
        BarStyle::Islands => "islands",
        BarStyle::Fullbar => "fullbar",
    }
}

fn position_name(position: BarPosition) -> &'static str {
    match position {
        BarPosition::Top => "top",
        BarPosition::Bottom => "bottom",
        BarPosition::Left => "left",
        BarPosition::Right => "right",
    }
}

fn dock_name(dock: DockMode) -> &'static str {
    match dock {
        DockMode::Always => "always",
        DockMode::Autohide => "autohide",
        DockMode::Hidden => "hidden",
    }
}

fn surface_name(surface: BarSurface) -> &'static str {
    match surface {
        BarSurface::Glass => "glass",
        BarSurface::Tonal => "tonal",
        BarSurface::Solid => "solid",
    }
}

fn colors(palette: &Palette) -> BarColors {
    let hex = |c: Rgb| c.to_hex();
    BarColors {
        surface: hex(palette.surface),
        surface_low: hex(palette.surface_container_low),
        surface_container: hex(palette.surface_container),
        surface_high: hex(palette.surface_container_high),
        surface_highest: hex(palette.surface_container_highest),
        on_surface: hex(palette.on_surface),
        on_surface_variant: hex(palette.on_surface_variant),
        primary: hex(palette.primary),
        on_primary: hex(palette.on_primary),
        primary_container: hex(palette.primary_container),
        on_primary_container: hex(palette.on_primary_container),
        secondary: hex(palette.secondary),
        on_secondary: hex(palette.on_secondary),
        tertiary: hex(palette.tertiary),
        on_tertiary: hex(palette.on_tertiary),
        outline: hex(palette.outline),
        outline_variant: hex(palette.outline_variant),
        error: hex(palette.error),
        on_error: hex(palette.on_error),
        glass_highlight: hex(palette.glass_highlight),
    }
}

/// 生成 `yl-bar.toml`。
pub fn render(input: &RenderInput<'_>) -> String {
    let bar = &input.config.bar;
    let modules = &bar.modules;

    let file = BarFile {
        style: style_name(bar.style),
        position: position_name(bar.position),
        dock: dock_name(bar.dock),
        height: bar.height,
        margin_top: bar.margin_top,
        window_gap: bar.window_gap,
        margin_side: bar.margin_side,
        island_radius: bar.island_radius,
        chip_radius: bar.chip_radius,
        bar_alpha: bar.bar_alpha,
        chip_alpha: bar.chip_alpha,
        surface: surface_name(bar.surface),
        font: bar.font.clone(),
        font_size: bar.font_size,
        clock_seconds: bar.clock_seconds,
        clock_date: bar.clock_date,
        // 天气插件没装就彻底不显示：`bar.weather` 管的是「栏上要不要这一格」，
        // 插件开关管的是「这套能力装没装」，两者都开才真正拉数据。
        weather: bar.weather && input.config.plugins.weather,
        weather_city: input.config.plugins.weather_city.clone(),
        modules: Modules {
            window: modules.window,
            media: modules.media,
            metrics: modules.metrics,
            network: modules.network,
            audio: modules.audio,
            mic: modules.mic,
            ime: modules.ime,
            tray: modules.tray,
            bluetooth: modules.bluetooth,
            updates: modules.updates,
        },
        colors: colors(input.palette),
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

    fn rendered() -> String {
        let config = Config::default();
        let palette = generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        });
        render(&RenderInput {
            config: &config,
            palette: &palette,
        })
    }

    #[test]
    fn is_valid_toml() {
        let text = rendered();
        let value: toml::Value =
            toml::from_str(&text).expect("生成物必须是合法 TOML");
        assert!(value.get("colors").is_some());
        assert!(value.get("modules").is_some());
    }

    #[test]
    fn geometry_matches_config() {
        let text = rendered();
        assert!(text.contains("height = 38"));
        assert!(text.contains("island_radius = 20"));
        assert!(text.contains("style = \"islands\""));
    }

    #[test]
    fn colors_are_hex_strings() {
        let text = rendered();
        let value: toml::Value = toml::from_str(&text).unwrap();
        let colors = value.get("colors").unwrap().as_table().unwrap();
        for (name, entry) in colors {
            let hex = entry
                .as_str()
                .unwrap_or_else(|| panic!("{name} 不是字符串"));
            assert!(hex.starts_with('#') && hex.len() == 7, "{name} = {hex}");
        }
    }

    #[test]
    fn module_switches_follow_config() {
        let mut config = Config::default();
        config.bar.modules.media = false;
        let palette = generate(&PaletteInput {
            dark: false,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        });
        let text = render(&RenderInput {
            config: &config,
            palette: &palette,
        });
        assert!(text.contains("media = false"));
    }
}
