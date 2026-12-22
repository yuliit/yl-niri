//! 渲染可选后端 Waybar 的 `jsonc` 与 `css`。
//!
//! 仅在 `bar.backend = "waybar"` 时生成，作为不想用自研 `yl-bar` 时的
//! 逃生舱。默认路径不会产出这两个文件。

use std::fmt::Write as _;

use super::{css_rgba, RenderInput};

const JSONC_HEAD: &str = "\
// 由 yl render 自动生成，请勿手动编辑。
";

const CSS_HEAD: &str = "\
/* 由 yl render 自动生成，请勿手动编辑。*/
";

/// 生成 Waybar 的 `config`（JSONC 允许注释，Waybar 用 jsoncpp 解析）。
pub fn render_jsonc(input: &RenderInput<'_>) -> String {
    let config = input.config;
    let bar = &config.bar;
    let modules = &bar.modules;

    let mut right: Vec<&str> = Vec::new();
    if modules.tray {
        right.push("tray");
    }
    if modules.bluetooth {
        right.push("bluetooth");
    }
    if modules.network {
        right.push("network");
    }
    if modules.audio {
        right.push("pulseaudio");
    }
    if modules.mic {
        right.push("custom/mic");
    }
    if modules.metrics {
        right.push("cpu");
        right.push("memory");
    }
    if modules.updates {
        right.push("custom/updates");
    }
    right.push("clock");

    let mut center: Vec<&str> = Vec::new();
    if modules.window {
        center.push("sway/workspaces");
        center.push("sway/window");
    }
    if modules.media {
        center.push("mpris");
    }

    let mut out = String::with_capacity(1024);
    out.push_str(JSONC_HEAD);
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"layer\": \"top\",");
    let _ = writeln!(out, "  \"position\": \"top\",");
    let _ = writeln!(out, "  \"height\": {},", bar.height);
    // waybar 的边距只收整数，小数按四舍五入落整。
    let _ = writeln!(
        out,
        "  \"margin-top\": {},",
        bar.margin_top.round() as i64
    );
    let _ = writeln!(out, "  \"margin-left\": {},", bar.margin_side);
    let _ = writeln!(out, "  \"margin-right\": {},", bar.margin_side);
    let _ = writeln!(out, "  \"spacing\": 6,");
    let _ = writeln!(out, "  \"modules-left\": [\"sway/workspaces\"],");
    let _ = writeln!(out, "  \"modules-center\": [{}],", json_list(&center));
    let _ = writeln!(out, "  \"modules-right\": [{}],", json_list(&right));
    let _ = writeln!(out, "  \"clock\": {{");
    let format = match (bar.clock_date, bar.clock_seconds) {
        (true, true) => "%m月%d日 %H:%M:%S",
        (true, false) => "%m月%d日 %H:%M",
        (false, true) => "%H:%M:%S",
        (false, false) => "%H:%M",
    };
    let _ = writeln!(out, "    \"format\": \"{}\",", format);
    let _ = writeln!(out, "    \"tooltip-format\": \"%Y-%m-%d\"");
    let _ = writeln!(out, "  }},");
    if modules.tray {
        let _ = writeln!(
            out,
            "  \"tray\": {{ \"icon-size\": 16, \"spacing\": 8 }},"
        );
    }
    let _ = writeln!(
        out,
        "  \"custom/mic\": {{ \"format\": \"MIC\", \"exec\": \"yl audio mic-status\", \"interval\": 5 }}"
    );
    let _ = writeln!(out, "}}");
    out
}

fn json_list(items: &[&str]) -> String {
    items
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

/// 生成 Waybar 的 CSS，把色板写成变量并套上胶囊外观。
pub fn render_css(input: &RenderInput<'_>) -> String {
    let config = input.config;
    let bar = &config.bar;
    let palette = input.palette;

    let mut out = String::with_capacity(2048);
    out.push_str(CSS_HEAD);

    let vars: [(&str, String); 16] = [
        ("surface", palette.surface.to_hex()),
        ("surface-low", palette.surface_container_low.to_hex()),
        ("surface-container", palette.surface_container.to_hex()),
        ("surface-high", palette.surface_container_high.to_hex()),
        (
            "surface-highest",
            palette.surface_container_highest.to_hex(),
        ),
        ("on-surface", palette.on_surface.to_hex()),
        ("on-surface-variant", palette.on_surface_variant.to_hex()),
        ("primary", palette.primary.to_hex()),
        ("on-primary", palette.on_primary.to_hex()),
        ("primary-container", palette.primary_container.to_hex()),
        (
            "on-primary-container",
            palette.on_primary_container.to_hex(),
        ),
        ("secondary", palette.secondary.to_hex()),
        ("tertiary", palette.tertiary.to_hex()),
        ("outline", palette.outline.to_hex()),
        ("error", palette.error.to_hex()),
        ("glass-highlight", palette.glass_highlight.to_hex()),
    ];

    let _ = writeln!(out, "* {{");
    let _ = writeln!(out, "  font-family: \"{}\";", bar.font);
    let _ = writeln!(out, "  font-size: {}px;", bar.font_size);
    let _ = writeln!(out, "  border: none;");
    let _ = writeln!(out, "}}");
    out.push('\n');

    let _ = writeln!(out, "window#waybar {{");
    let _ = writeln!(
        out,
        "  background: {};",
        css_rgba(palette.surface, bar.bar_alpha)
    );
    let _ = writeln!(out, "  color: {};", palette.on_surface.to_hex());
    let _ = writeln!(out, "  border-radius: {}px;", bar.island_radius);
    let _ = writeln!(out, "}}");
    out.push('\n');

    for (name, value) in vars {
        let _ = writeln!(out, "@define-color {name} {value};");
    }
    out.push('\n');

    let _ = writeln!(out, "#workspaces button {{");
    let _ = writeln!(out, "  padding: 0 8px;");
    let _ = writeln!(out, "  color: {};", palette.on_surface_variant.to_hex());
    let _ = writeln!(out, "  border-radius: {}px;", bar.chip_radius);
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "#workspaces button.active {{");
    let _ = writeln!(
        out,
        "  background: {};",
        css_rgba(palette.primary_container, bar.chip_alpha)
    );
    let _ =
        writeln!(out, "  color: {};", palette.on_primary_container.to_hex());
    let _ = writeln!(out, "}}");
    out.push('\n');

    let _ = writeln!(
        out,
        "#clock, #tray, #pulseaudio, #network, #cpu, #memory {{"
    );
    let _ = writeln!(out, "  padding: 0 10px;");
    let _ = writeln!(out, "}}");

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::palette::{generate, PaletteInput, DEFAULT_SEEDS};

    fn input_owned() -> (Config, crate::palette::Palette) {
        let config = Config::default();
        let palette = generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        });
        (config, palette)
    }

    #[test]
    fn jsonc_starts_with_header_and_braces_balance() {
        let (config, palette) = input_owned();
        let text = render_jsonc(&RenderInput {
            config: &config,
            palette: &palette,
        });
        assert!(text.starts_with("// 由 yl render"));
        assert_eq!(text.matches('{').count(), text.matches('}').count());
    }

    #[test]
    fn css_defines_every_variable() {
        let (config, palette) = input_owned();
        let text = render_css(&RenderInput {
            config: &config,
            palette: &palette,
        });
        for name in ["surface", "primary", "on-surface", "error"] {
            assert!(text.contains(&format!("@define-color {name} ")), "{name}");
        }
    }

    #[test]
    fn disabled_modules_are_absent() {
        let (mut config, palette) = input_owned();
        config.bar.modules.tray = false;
        let text = render_jsonc(&RenderInput {
            config: &config,
            palette: &palette,
        });
        assert!(!text.contains("\"tray\""));
    }
}