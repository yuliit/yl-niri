//! 输出文件命名：时间戳 + 容器扩展名，重名时追加序号。
//!
//! 只处理字符串，时间戳由平台层用系统 `date` 命令取得，因此这里可以单测。

use yl_core::config::RecordFormat;

/// 文件名前缀。
pub const PREFIX: &str = "yl-record";

/// 由时间戳拼出文件名，例如 `yl-record-2026-12-12_20-30-00.mp4`。
///
/// 时间戳里的空格、斜杠等字符会被丢弃，只保留字母、数字、`-` 与 `_`；
/// 清洗后为空时回退到 `unknown`，保证文件名始终可用。
pub fn file_name(stamp: &str, format: RecordFormat) -> String {
    let clean: String = stamp
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .collect();
    let clean = match clean.is_empty() {
        true => String::from("unknown"),
        false => clean,
    };
    format!("{PREFIX}-{clean}.{}", format.extension())
}

/// 重名时追加序号：`a.mp4` + 2 -> `a-2.mp4`；`index <= 1` 时原样返回。
pub fn suffixed(name: &str, index: u32) -> String {
    if index <= 1 {
        return name.to_string();
    }
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => {
            format!("{stem}-{index}.{extension}")
        }
        _ => format!("{name}-{index}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_carries_extension() {
        assert_eq!(
            file_name("2026-12-12_20-30-00", RecordFormat::Mp4),
            "yl-record-2026-12-12_20-30-00.mp4"
        );
        assert_eq!(
            file_name("2026-12-12_20-30-00", RecordFormat::Webm),
            "yl-record-2026-12-12_20-30-00.webm"
        );
    }

    #[test]
    fn stamp_is_sanitized() {
        assert_eq!(
            file_name("2026/12/12 20:30:00", RecordFormat::Mp4),
            "yl-record-20261212203000.mp4"
        );
        assert_eq!(file_name("  ", RecordFormat::Mp4), "yl-record-unknown.mp4");
    }

    #[test]
    fn suffix_keeps_extension() {
        assert_eq!(suffixed("a.mp4", 1), "a.mp4");
        assert_eq!(suffixed("a.mp4", 2), "a-2.mp4");
        assert_eq!(suffixed("noext", 3), "noext-3");
        assert_eq!(suffixed(".mp4", 2), ".mp4-2");
    }
}
