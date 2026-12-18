//! 派生配置的读取入口。
//!
//! 组件只读 `generated/` 下的产物，不直接解析 `config.toml`，这样「用户改一处、
//! 全体生效」的链路才成立。若派生文件缺失（例如刚装好还没渲染），这里会用
//! 默认配置现场渲染一份等价内容，保证组件仍能起来并把界面画出来。

use std::path::Path;

use yl_core::config::Config;
use yl_core::generated::{BarFile, NotifyFile, TermFile};
use yl_core::palette::{generate, Palette, PaletteInput, DEFAULT_SEEDS};
use yl_core::paths;
use yl_core::render::{bar, notify, term, RenderInput};

/// 读取失败的原因。
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("读取 {path} 失败：{source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("解析 {path} 失败：{source}")]
    Parse {
        path: String,
        #[source]
        source: toml::de::Error,
    },
}

impl LoadError {
    pub fn path(&self) -> &str {
        match self {
            LoadError::Io { path, .. } | LoadError::Parse { path, .. } => path,
        }
    }
}

fn load_file<T: serde::de::DeserializeOwned>(
    name: &str,
) -> Result<T, LoadError> {
    let path = paths::generated_dir().join(name);
    read_parse(&path)
}

fn read_parse<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<T, LoadError> {
    let text =
        std::fs::read_to_string(path).map_err(|source| LoadError::Io {
            path: path.display().to_string(),
            source,
        })?;
    toml::from_str(&text).map_err(|source| LoadError::Parse {
        path: path.display().to_string(),
        source,
    })
}

/// 读取 `yl-bar.toml`，失败时回落到默认配置渲染结果。
pub fn load_bar() -> BarFile {
    match load_file::<BarFile>("yl-bar.toml") {
        Ok(file) => file,
        Err(error) => {
            eprintln!("[yl-ui] {}，改用内置默认样式", error);
            fallback(bar::render)
        }
    }
}

/// 读取 `yl-notify.toml`。
pub fn load_notify() -> NotifyFile {
    match load_file::<NotifyFile>("yl-notify.toml") {
        Ok(file) => file,
        Err(error) => {
            eprintln!("[yl-ui] {}，改用内置默认样式", error);
            fallback(notify::render)
        }
    }
}

/// 读取 `yl-term.toml`。
pub fn load_term() -> TermFile {
    match load_file::<TermFile>("yl-term.toml") {
        Ok(file) => file,
        Err(error) => {
            eprintln!("[yl-ui] {}，改用内置默认样式", error);
            fallback(term::render)
        }
    }
}

/// 读取 `config.toml`，失败时用默认值。
pub fn load_config() -> Config {
    let path = paths::config_file();
    match std::fs::read_to_string(&path) {
        Ok(text) => match Config::from_toml_str(&text) {
            Ok(mut config) => {
                config.clamp();
                config
            }
            Err(error) => {
                eprintln!(
                    "[yl-ui] {} 解析失败：{error}，改用默认配置",
                    path.display()
                );
                Config::default()
            }
        },
        Err(error) => {
            eprintln!(
                "[yl-ui] 读不到 {}（{error}），改用默认配置；请运行 yl init",
                path.display()
            );
            Config::default()
        }
    }
}

/// 由配置推出色板：显式种子优先，否则用默认种子（组件不采样壁纸，采样只在
/// `yl render` 里做，避免每个进程都解码一次图片）。
pub fn palette_from(config: &Config) -> Palette {
    let mut seeds = DEFAULT_SEEDS;
    for (slot, value) in config.theme.seeds.iter().take(3).enumerate() {
        if let Some(rgb) = yl_core::Rgb::from_hex(value) {
            seeds[slot] = rgb;
        }
    }
    generate(&PaletteInput {
        dark: !matches!(config.theme.mode, yl_core::config::ThemeMode::Light),
        seeds,
        chroma_boost: config.theme.chroma_boost,
        surface_tint: config.theme.surface_tint,
    })
}

fn fallback<T: serde::de::DeserializeOwned>(
    render: impl Fn(&RenderInput) -> String,
) -> T {
    let config = Config::default();
    let palette = palette_from(&config);
    let text = render(&RenderInput {
        config: &config,
        palette: &palette,
    });
    toml::from_str(&text).expect("内置默认渲染结果必须能被解析")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_bar_is_usable() {
        let file: BarFile = fallback(|input| bar::render(input));
        assert!(file.is_islands());
        assert_eq!(file.height, 38);
        assert!(file.colors.surface.starts_with('#'));
    }

    #[test]
    fn fallback_notify_and_term_parse() {
        let notify: NotifyFile = fallback(|input| notify::render(input));
        let term: TermFile = fallback(|input| term::render(input));
        assert_eq!(notify.width, 360);
        assert_eq!(term.colors.ansi.len(), 16);
    }

    #[test]
    fn palette_from_explicit_seeds() {
        let mut config = Config::default();
        config.theme.seeds = vec!["#ff0000".into(), "not-a-color".into()];
        let palette = palette_from(&config);
        assert!(palette.primary.r > 0);
    }
}
