//! 极简 SRT 字幕解析。
//!
//! 只做播放器真正需要的事：把 `.srt` 拆成按时间排序的字幕条目，并按当前
//! 播放位置取出该显示的那一条。不做 ASS/SSA、不做样式标签、不做 HTML 转义，
//! 遇到不认识的结构直接跳过，绝不因为一行怪格式就让整部片子放不出来。

/// 一条字幕。
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    /// 起始秒。
    pub start: f64,
    /// 结束秒。
    pub end: f64,
    /// 文本，多行以 `\n` 连接。
    pub text: String,
}

/// 解析后的字幕集合，按 `start` 升序。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Subtitles {
    cues: Vec<Cue>,
}

impl Subtitles {
    /// 解析 SRT 文本；没有可用条目时返回空集合而不是错误。
    pub fn from_srt(text: &str) -> Self {
        let mut cues = Vec::new();
        for block in blocks(text) {
            if let Some(cue) = parse_block(&block) {
                cues.push(cue);
            }
        }
        cues.sort_by(|a, b| {
            a.start
                .partial_cmp(&b.start)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Self { cues }
    }

    /// 从文件读取；文件不存在或读失败都当作没有字幕。
    pub fn from_file(path: &std::path::Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_srt(&text),
            Err(_) => Self::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.cues.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }

    pub fn cues(&self) -> &[Cue] {
        &self.cues
    }

    /// 取 `at` 时刻该显示的字幕文本；不在任何区间内返回 `None`。
    pub fn active(&self, at: f64) -> Option<&str> {
        if self.cues.is_empty() {
            return None;
        }
        let index = self.cues.partition_point(|cue| cue.start <= at);
        if index == 0 {
            return None;
        }
        let cue = &self.cues[index - 1];
        if at <= cue.end {
            Some(&cue.text)
        } else {
            None
        }
    }
}

/// 按空行切块，块内是连续的非空行。
fn blocks(text: &str) -> Vec<Vec<String>> {
    let mut result = Vec::new();
    let mut current: Vec<String> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_end_matches('\r').trim();
        if trimmed.is_empty() {
            if !current.is_empty() {
                result.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(trimmed.to_string());
    }
    if !current.is_empty() {
        result.push(current);
    }
    result
}

/// 解析一个块：可选的序号行 + 时间行 + 若干文本行。
fn parse_block(lines: &[String]) -> Option<Cue> {
    let arrow = lines.iter().position(|line| line.contains("-->"))?;
    let (start, end) = parse_range(&lines[arrow])?;
    let text = lines[arrow + 1..].join("\n");
    if text.is_empty() {
        return None;
    }
    Some(Cue {
        start,
        end: end.max(start),
        text,
    })
}

fn parse_range(line: &str) -> Option<(f64, f64)> {
    let (left, right) = line.split_once("-->")?;
    let start = parse_timestamp(left)?;
    let end = parse_timestamp(right.split_whitespace().next().unwrap_or(""))?;
    Some((start, end))
}

/// 解析 `HH:MM:SS,mmm` 或 `HH:MM:SS.mmm`，允许省略小时位。
fn parse_timestamp(raw: &str) -> Option<f64> {
    let cleaned = raw.trim().replace(',', ".");
    let parts: Vec<&str> = cleaned.split(':').collect();
    let (hours, minutes, seconds) = match parts.len() {
        3 => (parts[0], parts[1], parts[2]),
        2 => ("0", parts[0], parts[1]),
        _ => return None,
    };
    let hours: f64 = hours.parse().ok()?;
    let minutes: f64 = minutes.parse().ok()?;
    let seconds: f64 = seconds.parse().ok()?;
    if minutes >= 60.0 || seconds >= 60.0 {
        return None;
    }
    Some(hours * 3600.0 + minutes * 60.0 + seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "1\n00:00:01,000 --> 00:00:03,500\n你好，世界\n\n\
2\n00:00:04,000 --> 00:00:06,000\n第二行\n还是第二行\n";

    #[test]
    fn parses_cues_in_order() {
        let subs = Subtitles::from_srt(SAMPLE);
        assert_eq!(subs.len(), 2);
        assert!((subs.cues()[0].start - 1.0).abs() < 1e-9);
        assert!((subs.cues()[0].end - 3.5).abs() < 1e-9);
        assert_eq!(subs.cues()[1].text, "第二行\n还是第二行");
    }

    #[test]
    fn active_picks_the_covering_cue() {
        let subs = Subtitles::from_srt(SAMPLE);
        assert_eq!(subs.active(0.5), None);
        assert_eq!(subs.active(2.0), Some("你好，世界"));
        assert_eq!(subs.active(3.9), None, "两条之间的空隙不显示");
        assert_eq!(subs.active(5.0), Some("第二行\n还是第二行"));
        assert_eq!(subs.active(9.0), None);
    }

    #[test]
    fn accepts_dot_separator_and_short_form() {
        let subs = Subtitles::from_srt("00:01.500 --> 00:02.000\n短格式\n");
        assert_eq!(subs.len(), 1);
        assert!((subs.cues()[0].start - 1.5).abs() < 1e-9);
    }

    #[test]
    fn skips_blocks_without_arrow() {
        let subs = Subtitles::from_srt(
            "这不是字幕\n\n1\n00:00:01,000 --> 00:00:02,000\n真的\n",
        );
        assert_eq!(subs.len(), 1);
        assert_eq!(subs.active(1.5), Some("真的"));
    }

    #[test]
    fn empty_input_yields_empty_set() {
        let subs = Subtitles::from_srt("");
        assert!(subs.is_empty());
        assert_eq!(subs.active(1.0), None);
    }

    #[test]
    fn malformed_timestamp_is_ignored() {
        let subs = Subtitles::from_srt("1\nxx:yy --> zz\n坏时间\n");
        assert!(subs.is_empty());
    }
}
