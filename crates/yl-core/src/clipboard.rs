//! 剪贴板历史的纯逻辑：去重、限长、预览文本。
//! 这里不读写文件、不碰 Wayland 数据设备。

/// 历史条目上限。
pub const MAX_ENTRIES: usize = 200;

/// 预览文本的最大字符数。
pub const PREVIEW_CHARS: usize = 120;

/// 单条记录的最大字节数。
/// 却会一次性写出一个巨大的文件。
pub const MAX_TEXT_BYTES: usize = 1 << 20;

/// 这段文本是否值得写入历史：非空白且不超过上限。
pub fn is_storable(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= MAX_TEXT_BYTES
}

/// 一条历史记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// 距 1970-01-01 的毫秒数，用来排序与生成落盘文件名。
    pub at_millis: u64,
    pub text: String,
}

/// 按「最新在前」维护的历史。
#[derive(Clone, Debug)]
pub struct History {
    entries: Vec<Entry>,
    limit: usize,
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self {
            entries: Vec::new(),
            limit: clamp_limit(limit),
        }
    }

    /// 从落盘结果恢复：按时间倒序、去掉重复、按上限截断。
    pub fn with_entries(entries: Vec<Entry>, limit: usize) -> Self {
        let mut history = Self::new(limit);
        let mut sorted = entries;
        sorted.sort_by_key(|a| std::cmp::Reverse(a.at_millis));
        for entry in sorted {
            if entry.text.trim().is_empty() {
                continue;
            }
            if history.entries.iter().any(|item| item.text == entry.text) {
                continue;
            }
            history.entries.push(entry);
            if history.entries.len() >= history.limit {
                break;
            }
        }
        history
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, index: usize) -> Option<&Entry> {
        self.entries.get(index)
    }

    /// 全部文本，最新在前。面板与 `yl clip list` 都吃这一份。
    pub fn texts(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|entry| entry.text.clone())
            .collect()
    }

    /// 预览文本，最新在前，最多 `limit` 条。
    pub fn previews(&self, limit: usize) -> Vec<String> {
        let take = if limit == 0 {
            self.entries.len()
        } else {
            limit
        };
        self.entries
            .iter()
            .take(take)
            .map(|entry| preview(&entry.text))
            .collect()
    }

    /// 加入一条文本，返回是否真的写入了历史。
    pub fn push(&mut self, text: &str, at_millis: u64) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        if let Some(index) =
            self.entries.iter().position(|item| item.text == text)
        {
            self.entries.remove(index);
        }
        self.entries.insert(
            0,
            Entry {
                at_millis,
                text: text.to_string(),
            },
        );
        self.entries.truncate(self.limit);
        true
    }

    /// 删掉第 `index` 条，返回被删掉的条目。
    pub fn remove(&mut self, index: usize) -> Option<Entry> {
        if index >= self.entries.len() {
            return None;
        }
        Some(self.entries.remove(index))
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// 把文本压成一行，过长时截断并加省略号。
pub fn preview(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(PREVIEW_CHARS));
    let mut truncated = false;
    for (chars, ch) in text.chars().enumerate() {
        if chars >= PREVIEW_CHARS {
            truncated = true;
            break;
        }
        // 换行与制表会把面板的单行条目撑开，统一换成空格。
        out.push(if ch.is_control() { ' ' } else { ch });
    }
    if truncated {
        out.push('…');
    }
    out
}

fn clamp_limit(limit: usize) -> usize {
    limit.clamp(1, MAX_ENTRIES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_is_ignored() {
        let mut history = History::new(10);
        assert!(!history.push("", 1));
        assert!(!history.push("  \n\t ", 2));
        assert!(history.is_empty());
    }

    #[test]
    fn newest_entry_comes_first() {
        let mut history = History::new(10);
        history.push("first", 1);
        history.push("second", 2);
        assert_eq!(history.texts(), vec!["second", "first"]);
        assert_eq!(history.get(0).unwrap().at_millis, 2);
    }

    #[test]
    fn duplicate_moves_to_front_without_growing() {
        let mut history = History::new(10);
        history.push("a", 1);
        history.push("b", 2);
        history.push("a", 3);
        assert_eq!(history.len(), 2);
        assert_eq!(history.texts(), vec!["a", "b"]);
        assert_eq!(history.get(0).unwrap().at_millis, 3);
    }

    #[test]
    fn oldest_entry_is_dropped_at_limit() {
        let mut history = History::new(3);
        for index in 0..5 {
            history.push(&format!("item{index}"), index as u64);
        }
        assert_eq!(history.len(), 3);
        assert_eq!(history.texts(), vec!["item4", "item3", "item2"]);
    }

    #[test]
    fn limit_is_clamped_into_range() {
        assert_eq!(History::new(0).limit(), 1);
        assert_eq!(History::new(MAX_ENTRIES + 50).limit(), MAX_ENTRIES);
    }

    #[test]
    fn restore_sorts_and_dedupes() {
        let entries = vec![
            Entry {
                at_millis: 1,
                text: String::from("old"),
            },
            Entry {
                at_millis: 3,
                text: String::from("new"),
            },
            Entry {
                at_millis: 2,
                text: String::from("new"),
            },
            Entry {
                at_millis: 4,
                text: String::from("   "),
            },
        ];
        let history = History::with_entries(entries, 10);
        assert_eq!(history.texts(), vec!["new", "old"]);
    }

    #[test]
    fn remove_out_of_range_is_a_noop() {
        let mut history = History::new(10);
        history.push("only", 1);
        assert!(history.remove(5).is_none());
        assert_eq!(history.remove(0).unwrap().text, "only");
        assert!(history.is_empty());
    }

    #[test]
    fn previews_collapse_control_chars() {
        assert_eq!(preview("a\nb\tc"), "a b c");
        assert_eq!(preview("  前后空格  "), "  前后空格  ");
    }

    #[test]
    fn preview_truncates_long_text() {
        let long = "字".repeat(PREVIEW_CHARS + 10);
        let out = preview(&long);
        assert_eq!(out.chars().count(), PREVIEW_CHARS + 1);
        assert!(out.ends_with('…'));
        assert!(!out.contains('\n'));
    }

    #[test]
    fn previews_zero_limit_returns_everything() {
        let mut history = History::new(10);
        for index in 0..4 {
            history.push(&format!("t{index}"), index as u64);
        }
        assert_eq!(history.previews(0).len(), 4);
        assert_eq!(history.previews(2).len(), 2);
    }

    #[test]
    fn oversized_text_is_not_storable() {
        assert!(!is_storable(""));
        assert!(!is_storable(" \n "));
        assert!(is_storable("hello"));
        let huge = "x".repeat(MAX_TEXT_BYTES + 1);
        assert!(!is_storable(&huge));
        let exact = "x".repeat(MAX_TEXT_BYTES);
        assert!(is_storable(&exact));
    }
}
