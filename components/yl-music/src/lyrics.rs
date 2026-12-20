//! LRC 歌词解析：把带时间戳的文本切成按时间升序的歌词行。
//!
//! 只做纯文本处理，不引入解析库。时间戳支持 `[mm:ss]`、`[mm:ss.xx]`、
//! `[mm:ss:xx]` 与 `[hh:mm:ss.xx]`；一行带多个时间戳（副歌复用同一句）时
//! 每个时间戳各产出一行。完全没有时间戳的文本按纯文本歌词静态展示。

use std::path::Path;

/// 一行歌词。
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// 该行开始的时间（秒）。纯文本歌词恒为 0。
    pub at: f64,
    pub text: String,
}

/// 一首歌的歌词。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lyrics {
    /// 按时间升序排列的歌词行。
    pub lines: Vec<Line>,
    /// 是否带时间轴。纯文本歌词没有时间轴，不做滚动与高亮。
    pub timed: bool,
}

impl Lyrics {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn parse(text: &str) -> Self {
        let mut timed: Vec<Line> = Vec::new();
        let mut plain: Vec<String> = Vec::new();
        for raw in text.lines() {
            let raw = raw.trim();
            if raw.is_empty() {
                continue;
            }
            let (times, rest) = split_stamps(raw);
            if times.is_empty() {
                // `[ar:周杰伦]` 这类元数据行不带时间戳，但也不是歌词。
                if !is_meta(raw) {
                    plain.push(raw.to_string());
                }
                continue;
            }
            // `[00:12.00]` 后面没有内容的行是间奏，不占版面。
            if rest.is_empty() {
                continue;
            }
            for at in times {
                timed.push(Line {
                    at,
                    text: rest.clone(),
                });
            }
        }
        if timed.is_empty() {
            Lyrics {
                lines: plain
                    .into_iter()
                    .map(|text| Line { at: 0.0, text })
                    .collect(),
                timed: false,
            }
        } else {
            timed.sort_by(|a, b| {
                a.at.partial_cmp(&b.at).unwrap_or(std::cmp::Ordering::Equal)
            });
            Lyrics {
                lines: timed,
                timed: true,
            }
        }
    }

    /// 当前位置正在唱的那一行：最后一个 `at <= position` 的行。
    ///
    /// 还没唱到第一行（前奏）时返回 `None`；纯文本歌词同样返回 `None`。
    pub fn active(&self, position: f64) -> Option<usize> {
        if !self.timed || self.lines.is_empty() {
            return None;
        }
        let mut low = 0usize;
        let mut high = self.lines.len();
        while low < high {
            let mid = (low + high) / 2;
            if self.lines[mid].at <= position {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low.checked_sub(1)
    }
}

/// 与音频同目录同名的 `.lrc` 文件内容。
pub fn sidecar(path: &Path) -> Option<String> {
    let lrc = path.with_extension("lrc");
    let bytes = std::fs::read(&lrc).ok()?;
    Some(decode(&bytes))
}

/// 文本按 UTF-8 解码并去掉 BOM；不是 UTF-8 时按有损方式还原，至少不会整首丢失。
fn decode(bytes: &[u8]) -> String {
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(body).to_string()
}

/// 一行是否只是 `[key:value]` 形式的元数据。
fn is_meta(line: &str) -> bool {
    line.starts_with('[') && line.ends_with(']')
}

/// 剥掉行首连续的时间戳，返回（时间戳列表，剩余文本）。
fn split_stamps(line: &str) -> (Vec<f64>, String) {
    let mut times = Vec::new();
    let mut rest = line;
    loop {
        let trimmed = rest.trim_start();
        if !trimmed.starts_with('[') {
            rest = trimmed;
            break;
        }
        let Some(close) = trimmed.find(']') else {
            rest = trimmed;
            break;
        };
        match stamp(&trimmed[1..close]) {
            Some(at) => {
                times.push(at);
                rest = &trimmed[close + 1..];
            }
            // 元数据行：保留原样交给调用方判断。
            None => {
                rest = trimmed;
                break;
            }
        }
    }
    (times, rest.trim().to_string())
}

/// 单个时间戳（不含方括号）换算成秒；不是时间戳时返回 `None`。
fn stamp(inside: &str) -> Option<f64> {
    let fields: Vec<&str> = inside.split(':').collect();
    let numeric = |field: &str| -> Option<f64> {
        if field.is_empty()
            || !field
                .chars()
                .all(|ch| ch.is_ascii_digit() || ch == '.' || ch == ',')
        {
            return None;
        }
        field.replace(',', ".").parse::<f64>().ok()
    };
    match fields.as_slice() {
        [mm, ss] => {
            let mm = numeric(mm)?;
            let ss = numeric(ss)?;
            Some(mm * 60.0 + ss)
        }
        [mm, ss, tail] => {
            let mm = numeric(mm)?;
            let ss = numeric(ss)?;
            let tail = numeric(tail)?;
            if tail.to_string().contains('.') {
                // `[hh:mm:ss.xx]`
                Some(mm * 3600.0 + ss * 60.0 + tail)
            } else {
                // 老式 `[mm:ss:xx]`，最后一段是百分秒。
                Some(mm * 60.0 + ss + tail / 100.0)
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timed_lines_in_order() {
        let lrc = "\
[ar:周杰伦]
[ti:晴天]
[00:18.50]故事的小黄花
[00:12.00]从出生那年就飘着
[00:30.10]童年的荡秋千";
        let lyrics = Lyrics::parse(lrc);
        assert!(lyrics.timed);
        assert_eq!(lyrics.lines.len(), 3);
        assert_eq!(lyrics.lines[0].text, "从出生那年就飘着");
        assert!((lyrics.lines[0].at - 12.0).abs() < 1e-6);
        assert_eq!(lyrics.lines[1].text, "故事的小黄花");
        assert!((lyrics.lines[2].at - 30.1).abs() < 1e-6);
    }

    #[test]
    fn repeats_lines_for_multiple_stamps() {
        let lyrics = Lyrics::parse("[00:10.00][01:00.00]副歌");
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[0].at, 10.0);
        assert_eq!(lyrics.lines[1].at, 60.0);
        assert_eq!(lyrics.lines[1].text, "副歌");
    }

    #[test]
    fn plain_text_has_no_timeline() {
        let lyrics = Lyrics::parse("第一句\n\n第二句");
        assert!(!lyrics.timed);
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[1].text, "第二句");
        assert_eq!(lyrics.active(42.0), None);
    }

    #[test]
    fn active_line_tracks_position() {
        let lyrics =
            Lyrics::parse("[00:00.00]前奏\n[00:12.00]第一句\n[00:40.00]第二句");
        assert_eq!(lyrics.active(0.0), Some(0));
        assert_eq!(lyrics.active(11.9), Some(0));
        assert_eq!(lyrics.active(12.0), Some(1));
        assert_eq!(lyrics.active(39.9), Some(1));
        assert_eq!(lyrics.active(40.0), Some(2));
        assert_eq!(lyrics.active(999.0), Some(2));
        let early = Lyrics::parse("[00:05.00]第一句");
        assert_eq!(early.active(1.0), None, "前奏阶段不应高亮");
    }

    #[test]
    fn tolerates_odd_stamp_formats() {
        let lyrics =
            Lyrics::parse("[00:01:20]百分秒写法\n[01:02:03.5]时分秒写法");
        assert_eq!(lyrics.lines.len(), 2);
        assert!((lyrics.lines[0].at - 1.2).abs() < 1e-6);
        assert!((lyrics.lines[1].at - 3723.5).abs() < 1e-6);
    }

    #[test]
    fn empty_text_yields_empty_lyrics() {
        let lyrics = Lyrics::parse("");
        assert!(lyrics.is_empty());
        assert!(!lyrics.timed);
        assert_eq!(lyrics.active(3.0), None);
    }
}
