//! 配置加载、色板构建与外部进程调用等公共支撑。
//!
//! `yl` 里唯一碰「读配置、起外部进程」的地方，各命令模块都从这里拿，避免同一
//! 条命令在几处各自拼一套调用方式。`run_capture` / `run_quiet` / `spawn_detached`
//! 三档分别对应「要输出」「只要成败」「后台长跑」，语义固定后调用方不必再想
//! 要不要等、要不要收尸。

use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{bail, Context};
use yl_core::config::{Config, ThemeMode};
use yl_core::palette::{self, Palette, PaletteInput, Sample, SAMPLE};
use yl_core::paths;
use yl_core::{preset, theme};

/// 读取 `config.toml`。
pub fn load_config() -> anyhow::Result<Config> {
    let path = paths::config_file();
    let text = std::fs::read_to_string(&path).with_context(|| {
        format!(
            "读取 {} 失败，请先执行 `yl init` 生成默认配置",
            path.display()
        )
    })?;
    Ok(Config::from_toml_str(&text)?)
}

/// 由配置与壁纸构建色板。
///
/// 优先级：`theme.seeds` 显式指定 > 壁纸采样 > 内置默认种子。
pub fn build_palette(config: &Config, override_wall: Option<&Path>) -> Palette {
    palette::generate(&build_input(config, override_wall))
}

/// 由配置与壁纸算出调色板输入。
///
/// `yl theme --palette` 需要同一份输入来展开色阶，否则展示的调色板可能与
/// 实际渲染用的颜色不一致。
pub fn build_input(
    config: &Config,
    override_wall: Option<&Path>,
) -> PaletteInput {
    // 只在真的会用到壁纸时才解码：显式指定深浅模式且设了预设 / 种子时，
    // 亮度与采样结果都不会被读取。
    let need_luma = config.theme.mode == ThemeMode::Auto;
    let need_seeds = preset::uses_wallpaper(config);
    let sample = if need_luma || need_seeds {
        wallpaper_sample(config, override_wall)
    } else {
        None
    };
    let luma = sample.map(|s| s.luma).unwrap_or(0.0);
    let sampled = if need_seeds {
        sample.map(|s| s.seeds)
    } else {
        None
    };
    preset::palette_input(
        config,
        theme::effective_dark(config.theme.mode, luma),
        sampled,
    )
}

/// 当前壁纸的采样结果。
///
/// 顺序是「图片文件 > 派生结果」：来源是 `file` 且文件存在时，直接解码最新图片，
/// 比读上一次落盘的结果更可靠；内置壁纸没有文件可解码，改读 `yld` 写下的
/// `generated/wallpaper.toml`，否则命令行会退化成内置默认种子，和屏幕上的壁纸
/// 对不上。
pub fn wallpaper_sample(
    config: &Config,
    override_wall: Option<&Path>,
) -> Option<Sample> {
    let wall = match override_wall {
        Some(path) => path.to_path_buf(),
        None => paths::expand_tilde(&config.wallpaper.path),
    };
    if (override_wall.is_some() || config.wallpaper.uses_file())
        && wall.is_file()
    {
        if let Some(sample) = sample_wallpaper(&wall) {
            return Some(sample);
        }
    }
    yl_core::sample_state::load()
}

/// 缩放壁纸到 [`SAMPLE`] 尺寸并采样。
pub fn sample_wallpaper(path: &Path) -> Option<Sample> {
    let image = image::open(path).ok()?;
    let small = image
        .resize_exact(SAMPLE, SAMPLE, image::imageops::FilterType::Triangle)
        .to_rgba8();
    palette::sample_pixels(small.as_raw(), SAMPLE, SAMPLE)
}

/// 优先使用与当前可执行文件同目录的兄弟二进制，回退到 `PATH`。
pub use yl_core::proc::sibling_or_which as sibling_binary;
/// 在 `PATH` 中查找可执行文件。
pub use yl_core::proc::which;

/// 执行命令并返回标准输出（去尾空白）。
pub fn run_capture(program: &str, args: &[&str]) -> anyhow::Result<String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("无法执行 {program}"))?;
    if !output.status.success() {
        bail!(
            "{program} 执行失败（退出码 {:?}）",
            output.status.code().unwrap_or(-1)
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// 执行命令，只关心是否成功。
pub fn run_quiet(program: &str, args: &[&str]) -> anyhow::Result<()> {
    let status = Command::new(program)
        .args(args)
        .status()
        .with_context(|| format!("无法执行 {program}"))?;
    if !status.success() {
        bail!(
            "{program} 执行失败（退出码 {:?}）",
            status.code().unwrap_or(-1)
        );
    }
    Ok(())
}

/// 以脱离方式启动 GUI 进程。
pub fn spawn_detached(binary: &Path, args: &[String]) -> anyhow::Result<()> {
    Command::new(binary)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("无法启动 {}", binary.display()))?;
    Ok(())
}

/// 打印对齐的键值对。
pub fn print_kv(key: &str, value: &str) {
    println!("  {:<24} {}", key, value);
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_core::color::Rgb;

    #[test]
    fn explicit_seeds_win_over_sampling() {
        let mut config = Config::default();
        config.theme.seeds =
            vec!["#ff0000".into(), "#00ff00".into(), "#0000ff".into()];
        let seeds = preset::explicit_seeds(&config).unwrap();
        assert_eq!(seeds[0], Rgb::new(255, 0, 0));
        assert_eq!(seeds[2], Rgb::new(0, 0, 255));
    }

    #[test]
    fn partial_seed_list_is_ignored() {
        let mut config = Config::default();
        config.theme.seeds = vec!["#ff0000".into(), "#00ff00".into()];
        assert!(preset::explicit_seeds(&config).is_none());
    }

    #[test]
    fn missing_wallpaper_falls_back_to_dark_theme() {
        let config = Config::default();
        let palette =
            build_palette(&config, Some(Path::new("/nonexistent/w.png")));
        assert!(palette.dark, "亮度取 0 时 auto 应判为深色");
    }

    #[test]
    fn light_mode_override_is_respected() {
        let mut config = Config::default();
        config.theme.mode = yl_core::config::ThemeMode::Light;
        let palette = build_palette(&config, None);
        assert!(!palette.dark);
    }

    #[test]
    fn dark_mode_override_is_respected() {
        let mut config = Config::default();
        config.theme.mode = yl_core::config::ThemeMode::Dark;
        let palette = build_palette(&config, None);
        assert!(palette.dark);
    }
}
