//! 渲染 `yl-notify.toml`。
//!
//! 通知卡片的配色与圆角，跟状态栏共用同一份色板，保证观感一致。

use serde::Serialize;

use super::RenderInput;
use crate::palette::Palette;
use crate::paths::GENERATED_HEADER;

#[derive(Serialize)]
struct NotifyColors {
    surface: String,
    surface_container: String,
    on_surface: String,
    on_surface_variant: String,
    primary: String,
    on_primary: String,
    error: String,
    on_error: String,
    outline: String,
    glass_highlight: String,
}

#[derive(Serialize)]
struct NotifyFile {
    backend: &'static str,
    timeout: u32,
    width: u32,
    margin: u32,
    radius: u32,
    gap: u32,
    /// 通知贴哪个角：`top-right` / `top-left` / `bottom-right` /
    /// `bottom-left` / `top-center`。
    position: &'static str,
    font: String,
    font_size: u32,
    colors: NotifyColors,
}

fn colors(palette: &Palette) -> NotifyColors {
    NotifyColors {
        surface: palette.surface.to_hex(),
        surface_container: palette.surface_container.to_hex(),
        on_surface: palette.on_surface.to_hex(),
        on_surface_variant: palette.on_surface_variant.to_hex(),
        primary: palette.primary.to_hex(),
        on_primary: palette.on_primary.to_hex(),
        error: palette.error.to_hex(),
        on_error: palette.on_error.to_hex(),
        outline: palette.outline.to_hex(),
        glass_highlight: palette.glass_highlight.to_hex(),
    }
}

/// 生成 `yl-notify.toml`。
pub fn render(input: &RenderInput<'_>) -> String {
    let config = input.config;
    let bar = &config.bar;

    let file = NotifyFile {
        backend: match config.notify.backend {
            crate::config::NotifyBackend::YlNotify => "yl-notify",
            crate::config::NotifyBackend::Fnott => "fnott",
        },
        timeout: config.notify.timeout,
        width: 360,
        margin: bar.margin_side,
        radius: bar.chip_radius + 6,
        gap: 8,
        position: config.notify.position.name(),
        font: bar.font.clone(),
        font_size: bar.font_size,
        colors: colors(input.palette),
    };

    let body = toml::to_string_pretty(&file)
        .unwrap_or_else(|e| format!("# 序列化失败：{e}\n"));
    format!("{GENERATED_HEADER}{body}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, NotifyBackend};
    use crate::palette::{generate, PaletteInput, DEFAULT_SEEDS};

    fn rendered(backend: NotifyBackend, timeout: u32) -> String {
        let mut config = Config::default();
        config.notify.backend = backend;
        config.notify.timeout = timeout;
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
        let text = rendered(NotifyBackend::YlNotify, 3);
        let _: toml::Value = toml::from_str(&text).unwrap();
    }

    #[test]
    fn backend_name_is_kebab_case() {
        assert!(rendered(NotifyBackend::YlNotify, 3)
            .contains("backend = \"yl-notify\""));
        assert!(
            rendered(NotifyBackend::Fnott, 3).contains("backend = \"fnott\"")
        );
    }

    #[test]
    fn timeout_is_propagated() {
        assert!(rendered(NotifyBackend::YlNotify, 8).contains("timeout = 8"));
    }
}
