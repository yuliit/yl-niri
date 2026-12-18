//! 派生配置渲染。
//!
//! 把「唯一真相源」`config.toml` 加一份 `Palette` 变成各组件读取的派生文件。
//! 全部渲染函数都是纯函数（`&Config` + `&Palette` → `String`），因此可以用
//! 快照测试锁定输出。

use std::io;
use std::path::PathBuf;

use crate::color::Rgb;
use crate::config::{BarBackend, Config, KeyMode};
use crate::palette::Palette;
use crate::paths;

pub mod apps;
pub mod bar;
pub mod niri;
pub mod notify;
pub mod term;
pub mod waybar;

/// 渲染输入。
pub struct RenderInput<'a> {
    pub config: &'a Config,
    pub palette: &'a Palette,
}

/// 单个派生文件。
pub struct GeneratedFile {
    pub name: &'static str,
    pub contents: String,
}

impl GeneratedFile {
    /// 该文件在 `generated/` 下的绝对路径。
    pub fn path(&self) -> PathBuf {
        paths::generated_dir().join(self.name)
    }
}

/// 生成全部派生配置。返回顺序稳定，便于快照测试。
pub fn render_all(input: &RenderInput<'_>) -> Vec<GeneratedFile> {
    let mut files = vec![
        GeneratedFile {
            name: "niri.kdl",
            contents: niri::render(input),
        },
        GeneratedFile {
            name: "yl-bar.toml",
            contents: bar::render(input),
        },
        GeneratedFile {
            name: "yl-term.toml",
            contents: term::render(input),
        },
        GeneratedFile {
            name: "yl-notify.toml",
            contents: notify::render(input),
        },
    ];

    if matches!(input.config.bar.backend, BarBackend::Waybar) {
        files.push(GeneratedFile {
            name: "waybar.jsonc",
            contents: waybar::render_jsonc(input),
        });
        files.push(GeneratedFile {
            name: "waybar.css",
            contents: waybar::render_css(input),
        });
    }

    files
}

/// 解析 `[keys].mode = "auto"`：主配置自己已有 `binds` 段时只输出 yl 专属键位，
/// 否则输出完整桌面键位。
///
/// 同一份片段既要能追加进原厂配置（不产生重复键位），又要在 yl 接管整份配置时
/// 提供完整桌面键位，所以判断必须在渲染前做，而不是写死在配置里。
///
/// 放在 `yl-core` 而不是命令行：`yld` 热重载时也要渲染，两处必须同源，否则
/// 命令行与守护进程生成的 `niri.kdl` 会不一致。
pub fn resolve_key_mode(config: &mut Config) {
    if config.keys.mode != KeyMode::Auto {
        return;
    }
    let niri_config = paths::config_home().join("niri/config.kdl");
    let has_binds = paths::read_to_string(&niri_config).is_some_and(|text| {
        text.lines()
            .any(|line| line.trim_start().starts_with("binds"))
    });
    config.keys.mode = if has_binds {
        KeyMode::Addon
    } else {
        KeyMode::Full
    };
}

/// 原子写入全部派生文件。
pub fn write_all(files: &[GeneratedFile]) -> io::Result<()> {
    paths::ensure_dirs()?;
    for file in files {
        paths::atomic_write(&file.path(), &file.contents)?;
    }
    Ok(())
}

/// 写入启动器条目，返回条目数。
///
/// 与派生配置一起写：组件清单是静态的，但「装好了却搜不到」这种状态
/// 只能靠每次渲染都补一遍来避免。
pub fn write_app_entries() -> io::Result<usize> {
    apps::write_all()
}

/// KDL / Waybar 用 `#rrggbbaa` 形式。
pub(crate) fn hex_a(color: Rgb, alpha: u8) -> String {
    format!(
        "#{:02x}{:02x}{:02x}{:02x}",
        color.r, color.g, color.b, alpha
    )
}

/// 把十六进制色转成 `rgba(r, g, b, a)`，供 CSS 使用。
pub(crate) fn css_rgba(color: Rgb, alpha: f64) -> String {
    format!(
        "rgba({}, {}, {}, {:.3})",
        color.r,
        color.g,
        color.b,
        alpha.clamp(0.0, 1.0)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::palette::{generate, PaletteInput, DEFAULT_SEEDS};

    fn input_owned(backend: BarBackend) -> (Config, Palette) {
        let mut config = Config::default();
        config.bar.backend = backend;
        let palette = generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: config.theme.chroma_boost,
            surface_tint: config.theme.surface_tint,
        });
        (config, palette)
    }

    #[test]
    fn renders_four_files_by_default() {
        let (config, palette) = input_owned(BarBackend::YlBar);
        let files = render_all(&RenderInput {
            config: &config,
            palette: &palette,
        });
        let names: Vec<_> = files.iter().map(|f| f.name).collect();
        assert_eq!(
            names,
            ["niri.kdl", "yl-bar.toml", "yl-term.toml", "yl-notify.toml"]
        );
    }

    #[test]
    fn waybar_backend_adds_two_files() {
        let (config, palette) = input_owned(BarBackend::Waybar);
        let files = render_all(&RenderInput {
            config: &config,
            palette: &palette,
        });
        assert_eq!(files.len(), 6);
    }

    #[test]
    fn every_output_is_non_empty_and_headed() {
        let (config, palette) = input_owned(BarBackend::YlBar);
        for file in render_all(&RenderInput {
            config: &config,
            palette: &palette,
        }) {
            assert!(!file.contents.trim().is_empty(), "{} empty", file.name);
            assert!(
                file.contents.contains("yl render"),
                "{} 缺少生成标记",
                file.name
            );
        }
    }

    #[test]
    fn rendering_is_deterministic() {
        let (config, palette) = input_owned(BarBackend::YlBar);
        let a = render_all(&RenderInput {
            config: &config,
            palette: &palette,
        });
        let b = render_all(&RenderInput {
            config: &config,
            palette: &palette,
        });
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(x.contents, y.contents);
        }
    }

    #[test]
    fn alpha_helpers_are_correct() {
        let c = Rgb::new(0x12, 0x34, 0x56);
        assert_eq!(hex_a(c, 0xFF), "#123456ff");
        assert_eq!(css_rgba(c, 0.5), "rgba(18, 52, 86, 0.500)");
    }
}
