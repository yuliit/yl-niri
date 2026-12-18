//! 剪贴板历史的纯逻辑：去重、限长、预览文本。
//!
//! 这里不读写文件、不碰 Wayland 数据设备。落盘与 `wl-copy` / `wl-paste` 都在
//! `yld`，面板只拿 [`History::texts`] 的结果做过滤。把规则留在 `yl-core` 的
//! 理由很实际：`yld` 在 Windows 开发机上编译不了，而「重复复制同一段文本时
//! 该提到最前还是保留原位」这类判断必须能单测。

/// 历史条目上限。
///
/// 剪贴板历史是「翻回去找刚才那段」的用途，200 条足够覆盖一天的复制量；
/// 再多只会让落盘与面板过滤变慢，用户也翻不到那么深。
pub const MAX_ENTRIES: usize = 200;

/// 预览文本的最大字符数。
///
/// 面板一行放不下整段代码，列表里只显示开头；完整文本仍然留在条目里，
/// 粘贴时用的是原文，不是预览。
pub const PREVIEW_CHARS: usize = 120;

/// 单条记录的最大字节数。
///
/// 复制一整张图片的 base64、或几百兆的日志，对「翻回去找刚才那段」毫无帮助，
/// 却会一次性写出一个巨大的文件。超过上限的内容直接不进历史，代价只是那条
/// 记录缺失，不会影响剪贴板本身。
pub const MAX_TEXT_BYTES: usize = 1 << 20;

/// 这段文本是否值得写入历史：非空白且不超过上限。
///
/// [`History::push`] 只管去重与排序，是否接收由调用方决定——`yld` 需要知道
/// 「这次抓取被跳过了」并给用户一句说明，而静默丢弃在历史里看不出区别。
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
///
/// 顺序就是对外协议里的下标顺序：面板选中第 `n` 项、`yl clip paste n` 取第
/// `n` 项，都直接拿 [`History::get`]，不需要再排序一次。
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
    ///
    /// 目录里的文件可能被手工改过或被旧版本写过，因此这里不信任输入顺序，
    /// 统一重排一遍再交给上层。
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
    ///
    /// `limit = 0` 视为「不限制」而不是「返回空」：命令行里 `--limit 0` 通常
    /// 是想看全部，返回空列表反而像是功能坏了。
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
    ///
    /// 规则：
    /// - 纯空白直接忽略（复制一个换行不值得占一格）；
    /// - 与已有条目完全相同则提到最前并刷新时间，而不是插入重复项——重复
    ///   复制同一段是最常见的操作，历史里出现五份一模一样的文本只会碍事；
    /// - 超过上限时丢弃最旧的一条。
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
