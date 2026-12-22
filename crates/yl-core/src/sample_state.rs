//! 当前壁纸采样结果的派生文件。
//!
//! 程序化壁纸只存在于 `yld` 的内存里，没有图片文件可供其他进程解码；若各组件
//! 各自去解码 `config.wallpaper.path`，在内置壁纸下只会读到「文件不存在」，于是
//! 「跟随壁纸」在界面上退化成内置默认种子（蓝色）。`yld` 是唯一持有当前壁纸像素
//! 的进程，由它把采样结果写进派生目录，其余进程直接读这份结果，就能在不解码图片
//! 的前提下与当前壁纸同调。
//!
//! 与 `yl-bar.toml` 这类派生配置同源：内容变了才落盘，`yld` 重载不会白白刷新 mtime。

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::color::Rgb;
use crate::palette::Sample;
use crate::paths::{atomic_write, generated_dir, GENERATED_HEADER};

/// 派生文件名。
pub const FILE_NAME: &str = "wallpaper.toml";

/// 落盘格式。色值写成十六进制字符串，便于人眼核对当前取色。
#[derive(Debug, Serialize, Deserialize)]
struct SampleFile {
    seeds: Vec<String>,
    luma: f64,
}

/// 派生文件路径：`generated/wallpaper.toml`。
pub fn path() -> PathBuf {
    generated_dir().join(FILE_NAME)
}

/// 渲染文件内容（纯函数，便于单测）。
pub fn render(sample: Sample) -> String {
    let file = SampleFile {
        seeds: sample.seeds.iter().map(|seed| seed.to_hex()).collect(),
        luma: sample.luma,
    };
    let body = toml::to_string(&file)
        .unwrap_or_else(|error| format!("# 序列化失败：{error}\n"));
    format!("{GENERATED_HEADER}{body}")
}

/// 解析文件内容；种子不足三个或色值非法时整体作废，避免半份取色把主题带偏。
pub fn parse(text: &str) -> Option<Sample> {
    let file: SampleFile = toml::from_str(text).ok()?;
    if file.seeds.len() != 3 {
        return None;
    }
    let mut seeds = [Rgb::new(0, 0, 0); 3];
    for (slot, raw) in seeds.iter_mut().zip(&file.seeds) {
        *slot = Rgb::from_hex(raw)?;
    }
    Some(Sample {
        seeds,
        luma: file.luma.clamp(0.0, 1.0),
    })
}

/// 读取当前采样结果。文件缺失或内容损坏时返回 `None`，调用方按原优先级回退。
pub fn load() -> Option<Sample> {
    let text = std::fs::read_to_string(path()).ok()?;
    parse(&text)
}

/// 写入采样结果。内容与磁盘一致时不会改动 mtime。
pub fn save(sample: Sample) -> io::Result<()> {
    atomic_write(&path(), &render(sample))
}

/// 删除采样结果。
///
/// 「没有壁纸」（`generate = "none"` 且没有图片）时必须清掉：留着上一张壁纸的
/// 取色，会让界面一直停在已经不存在的配色上。
pub fn clear() {
    let _ = std::fs::remove_file(path());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Sample {
        Sample {
            seeds: [
                Rgb::new(0xE7, 0xBE, 0xAD),
                Rgb::new(0xE0, 0xBC, 0xD6),
                Rgb::new(0xCC, 0xBF, 0xED),
            ],
            luma: 0.18,
        }
    }

    #[test]
    fn round_trips_through_text() {
        let original = sample();
        let text = render(original);
        assert!(text.starts_with(GENERATED_HEADER));
        assert_eq!(parse(&text), Some(original));
    }

    #[test]
    fn rejects_incomplete_or_invalid_seeds() {
        assert_eq!(parse("seeds = [\"#ffffff\"]\nluma = 0.5\n"), None);
        assert_eq!(
            parse("seeds = [\"#ffffff\", \"#000000\", \"nope\"]\nluma = 0.5\n"),
            None
        );
        assert_eq!(parse("luma = 0.5\n"), None);
    }

    #[test]
    fn clamps_luma_into_unit_range() {
        let parsed = parse(
            "seeds = [\"#ff0000\", \"#00ff00\", \"#0000ff\"]\nluma = 3.5\n",
        )
        .expect("三色齐全应能解析");
        assert_eq!(parsed.luma, 1.0);
    }
}
