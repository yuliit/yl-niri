//! 当前壁纸采样结果的派生文件。
//!
//! 程序化壁纸只存在于 `yld` 的内存中，没有图片可供其他进程解码；取色结果因此落盘到
//! `generated/wallpaper.toml`，供各组件读到同一份种子。

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::color::Rgb;
use crate::palette::Sample;
use crate::paths::{atomic_write, generated_dir, GENERATED_HEADER};

/// 派生文件名。
pub const FILE_NAME: &str = "wallpaper.toml";

/// 落盘格式：色值用十六进制字符串，便于人眼核对。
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
/// 「没有壁纸」时（`generate = "none"` 且未指定图片）必须清掉，否则上一张壁纸的取色
/// 会被继续沿用。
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
