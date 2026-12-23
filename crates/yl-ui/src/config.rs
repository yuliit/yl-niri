//! 派生配置的读取入口。
//!
//! 组件只读 `generated/` 下的产物，不直接解析 `config.toml`，这样「用户改一处、
//! 全体生效」的链路才成立。若派生文件缺失（例如刚装好还没渲染），这里会用
//! 默认配置现场渲染一份等价内容，保证组件仍能起来并把界面画出来。

use std::path::Path;

use yl_core::config::Config;
use yl_core::generated::{BarFile, NotifyFile, TermFile};
use yl_core::palette::{generate, Palette};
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
///
/// [`Config::from_toml_str`] 内部已经做过版本迁移与钳位，这里只负责把
/// 「读不到」与「解析失败」翻译成一句能看懂的提示，然后退回默认配置。
pub fn load_config() -> Config {
    let path = paths::config_file();
    match std::fs::read_to_string(&path) {
        Ok(text) => match Config::from_toml_str(&text) {
            Ok(config) => config,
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

/// 由配置推出色板：显式种子 > 主题预设 > 壁纸采样 > 内置默认种子。
///
/// 壁纸采样不在组件里做：程序化壁纸没有文件可解码，各组件自己解码还会各算一套
/// 颜色。`yld` 把当前壁纸的采样结果写进 `generated/wallpaper.toml`，这里直接读
/// 那份结果，因此「跟随壁纸」在所有组件上口径一致。深浅模式同样按壁纸亮度判定，
/// 与派生配置的渲染保持一致。
pub fn palette_from(config: &Config) -> Palette {
    let sample = yl_core::sample_state::load();
    let luma = sample.map(|sample| sample.luma).unwrap_or(0.0);
    let dark = yl_core::theme::effective_dark(config.theme.mode, luma);
    let sampled = if yl_core::preset::uses_wallpaper(config) {
        sample.map(|sample| sample.seeds)
    } else {
        None
    };
    generate(&yl_core::preset::palette_input(config, dark, sampled))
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
        let file: BarFile = fallback(bar::render);
        assert!(file.is_islands());
        assert_eq!(file.height, 38);
        assert!(file.colors.surface.starts_with('#'));
    }

    #[test]
    fn fallback_notify_and_term_parse() {
        let notify: NotifyFile = fallback(notify::render);
        let term: TermFile = fallback(term::render);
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
