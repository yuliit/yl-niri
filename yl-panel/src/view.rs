//! 面板状态：视图切换、启动器输入、日历翻页。
//!
//! 这一层不碰 Wayland 也不碰绘制，只维护「现在显示什么、选中哪一条」，
//! 因此可以完整单测。绘制与几何计算分别在 [`crate::paint`] 与
//! [`crate::layout`] 里。

use yl_core::civil::YearMonth;

use crate::desktop::AppEntry;
use crate::fuzzy;

/// 面板的四个视图。
///
/// 这四个视图共用同一套浮层行为（居中浮出、独占键盘、关闭即销毁表面），
/// 因此同属一个二进制；`yl panel <view>` 里的名字与本枚举一一对应。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Launcher,
    Calendar,
    Quick,
    Clipboard,
}

impl View {
    /// IPC `Show { view }` 里的名字。
    pub fn name(self) -> &'static str {
        match self {
            View::Launcher => "launcher",
            View::Calendar => "calendar",
            View::Quick => "quick",
            View::Clipboard => "clipboard",
        }
    }

    /// 由名字解析；未知名字回落到启动器。
    ///
    /// 命令行入口由 `yl panel <view>` 的枚举先校验，这里的回落只用于
    /// 外部直接发 IPC 的场景。
    pub fn from_name(name: &str) -> Self {
        match name {
            "calendar" => View::Calendar,
            "quick" => View::Quick,
            "clipboard" => View::Clipboard,
            _ => View::Launcher,
        }
    }

    /// 切到下一个视图，供 Tab 循环切换。
    pub fn next(self) -> Self {
        match self {
            View::Launcher => View::Calendar,
            View::Calendar => View::Quick,
            View::Quick => View::Clipboard,
            View::Clipboard => View::Launcher,
        }
    }
}

/// 一条命中的搜索结果。
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// 在完整条目表里的下标。
    pub index: usize,
    pub score: i32,
    pub positions: Vec<usize>,
}

/// 启动器输入状态。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launcher {
    pub query: String,
    pub selected: usize,
}

impl Launcher {
    /// 插入一个字符，并把选中项归零（结果集变了，旧下标失去意义）。
    pub fn push_char(&mut self, ch: char) {
        self.query.push(ch);
        self.selected = 0;
    }

    /// 退格。
    pub fn backspace(&mut self) {
        self.query.pop();
        self.selected = 0;
    }

    /// 清空输入。
    pub fn clear(&mut self) {
        self.query.clear();
        self.selected = 0;
    }

    /// 下移选中项，`total` 为结果条数。
    pub fn move_down(&mut self, total: usize) {
        if total == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected + 1).min(total - 1);
    }

    /// 上移选中项。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 把选中项夹到合法范围内（结果集缩小后调用）。
    pub fn clamp(&mut self, total: usize) {
        self.selected = match total {
            0 => 0,
            n => self.selected.min(n - 1),
        };
    }
}

/// 剪贴板历史视图的状态。
///
/// 条目本身由 `yld` 采集并落盘，这里只负责「拿到的一份快照 + 过滤 + 选中」。
/// 过滤用子串匹配而非模糊匹配：剪贴板条目是自由文本，模糊打分没有意义。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clipboard {
    /// 全部条目，最新在前。
    pub entries: Vec<String>,
    /// 命中条目在 `entries` 里的下标。
    pub hits: Vec<usize>,
    pub query: String,
    pub selected: usize,
    /// 读取失败时的提示；`None` 表示已成功取到数据。
    pub error: Option<String>,
}

impl Clipboard {
    /// 用一次快照替换现有条目。
    pub fn set_entries(&mut self, entries: Vec<String>) {
        self.entries = entries;
        self.error = None;
        self.refilter();
    }

    /// 标记读取失败并清空列表，避免展示上一轮的陈旧条目。
    pub fn fail(&mut self, message: String) {
        self.entries.clear();
        self.hits.clear();
        self.selected = 0;
        self.error = Some(message);
    }

    /// 按当前查询重算命中列表。
    pub fn refilter(&mut self) {
        let needle = self.query.to_lowercase();
        self.hits = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, text)| needle.is_empty() || text.to_lowercase().contains(&needle))
            .map(|(index, _)| index)
            .collect();
        self.clamp();
    }

    /// 插入一个字符。
    pub fn push_char(&mut self, ch: char) {
        self.query.push(ch);
        self.refilter();
    }

    /// 退格。
    pub fn backspace(&mut self) {
        self.query.pop();
        self.refilter();
    }

    /// 清空查询与选中项。
    pub fn clear(&mut self) {
        self.query.clear();
        self.selected = 0;
        self.refilter();
    }

    /// 下移选中项。
    pub fn move_down(&mut self) {
        if self.hits.is_empty() {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected + 1).min(self.hits.len() - 1);
    }

    /// 上移选中项。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 把选中项夹到合法范围内。
    pub fn clamp(&mut self) {
        self.selected = match self.hits.len() {
            0 => 0,
            n => self.selected.min(n - 1),
        };
    }

    /// 当前选中条目在 `entries` 里的下标。
    pub fn selected_entry(&self) -> Option<usize> {
        self.hits.get(self.selected).copied()
    }

    /// 当前选中条目的文本。
    pub fn selected_text(&self) -> Option<&str> {
        self.selected_entry()
            .and_then(|index| self.entries.get(index))
            .map(String::as_str)
    }
}

/// 面板的完整状态。
#[derive(Clone, Debug)]
pub struct Panel {
    pub view: View,
    pub launcher: Launcher,
    pub clipboard: Clipboard,
    /// 日历当前显示的年月。
    pub month: YearMonth,
    /// 今天，以「距 1970-01-01 的天数」表示。
    pub today: i64,
    /// 最近一次命中的结果。
    pub hits: Vec<Hit>,
}

impl Panel {
    pub fn new(today: i64) -> Self {
        Self {
            view: View::Launcher,
            launcher: Launcher::default(),
            clipboard: Clipboard::default(),
            month: YearMonth::of_days(today),
            today,
            hits: Vec::new(),
        }
    }

    /// 切到指定视图；切到日历时回到当月。
    pub fn show(&mut self, view: View) {
        self.view = view;
        if view == View::Calendar {
            self.month = YearMonth::of_days(self.today);
        }
    }

    /// 切到下一个视图。
    pub fn cycle(&mut self) {
        self.show(self.view.next());
    }

    /// 按当前查询重算命中列表。
    pub fn refilter(&mut self, entries: &[AppEntry]) {
        self.hits = filter(entries, &self.launcher.query);
        self.launcher.clamp(self.hits.len());
    }

    /// 当前选中的条目下标（指向 `entries`）。
    pub fn selected_entry(&self) -> Option<usize> {
        self.hits.get(self.launcher.selected).map(|hit| hit.index)
    }

    /// 日历翻页。
    pub fn shift_month(&mut self, forward: bool) {
        self.month = match forward {
            true => self.month.next(),
            false => self.month.previous(),
        };
    }
}

/// 按查询过滤条目，得分高的在前；同分时按名字长度升序（短名更可能是目标）。
pub fn filter(entries: &[AppEntry], query: &str) -> Vec<Hit> {
    let mut hits: Vec<Hit> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let found = fuzzy::fuzzy(query, &entry.haystack())?;
            Some(Hit {
                index,
                score: found.score,
                positions: found.positions,
            })
        })
        .collect();

    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| entries[a.index].name.cmp(&entries[b.index].name))
    });
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn entry(name: &str, comment: &str) -> AppEntry {
        AppEntry {
            name: name.into(),
            comment: comment.into(),
            exec: "true".into(),
            icon: String::new(),
            terminal: false,
            keywords: Vec::new(),
            source: PathBuf::from("/tmp/x.desktop"),
        }
    }

    fn entries() -> Vec<AppEntry> {
        vec![
            entry("文件管理器", "浏览本地文件"),
            entry("Firefox", "浏览器"),
            entry("终端", "命令行"),
        ]
    }

    #[test]
    fn empty_query_lists_everything() {
        let hits = filter(&entries(), "");
        assert_eq!(hits.len(), 3);
    }

    #[test]
    fn query_narrows_results() {
        let hits = filter(&entries(), "fire");
        assert_eq!(hits.len(), 1);
        assert_eq!(entries()[hits[0].index].name, "Firefox");
    }

    #[test]
    fn best_match_comes_first() {
        let hits = filter(&entries(), "文件");
        assert_eq!(entries()[hits[0].index].name, "文件管理器");
    }

    #[test]
    fn selection_stays_in_bounds() {
        let mut launcher = Launcher::default();
        launcher.move_down(3);
        launcher.move_down(3);
        launcher.move_down(3);
        assert_eq!(launcher.selected, 2);
        launcher.move_up();
        assert_eq!(launcher.selected, 1);
        launcher.clamp(1);
        assert_eq!(launcher.selected, 0);
    }

    #[test]
    fn typing_resets_selection() {
        let mut launcher = Launcher {
            query: String::new(),
            selected: 5,
        };
        launcher.push_char('a');
        assert_eq!(launcher.selected, 0);
        launcher.backspace();
        assert_eq!(launcher.query, "");
    }

    #[test]
    fn panel_refilter_keeps_selection_valid() {
        let entries = entries();
        let mut panel = Panel::new(0);
        panel.refilter(&entries);
        panel.launcher.selected = 2;
        panel.launcher.push_char('终');
        panel.refilter(&entries);
        assert_eq!(panel.launcher.selected, 0);
        assert_eq!(panel.hits.len(), 1);
        assert_eq!(
            entries[panel.selected_entry().expect("有选中项")].name,
            "终端"
        );
    }

    #[test]
    fn view_names_roundtrip() {
        for view in [View::Launcher, View::Calendar, View::Quick, View::Clipboard] {
            assert_eq!(View::from_name(view.name()), view);
        }
        assert_eq!(View::from_name("未知"), View::Launcher);
        assert_eq!(View::Launcher.next(), View::Calendar);
        assert_eq!(View::Quick.next(), View::Clipboard);
        assert_eq!(View::Clipboard.next(), View::Launcher);
    }

    #[test]
    fn clipboard_filters_case_insensitively() {
        let mut clipboard = Clipboard::default();
        clipboard.set_entries(vec!["Hello World".into(), "second".into()]);
        assert_eq!(clipboard.hits.len(), 2);
        clipboard.push_char('w');
        assert_eq!(clipboard.hits, vec![0]);
        clipboard.backspace();
        assert_eq!(clipboard.hits.len(), 2);
    }

    #[test]
    fn clipboard_failure_clears_entries() {
        let mut clipboard = Clipboard::default();
        clipboard.set_entries(vec!["keep".into()]);
        clipboard.fail("yld 未运行".into());
        assert!(clipboard.entries.is_empty());
        assert!(clipboard.selected_entry().is_none());
        assert_eq!(clipboard.error.as_deref(), Some("yld 未运行"));
    }

    #[test]
    fn clipboard_selection_stays_in_bounds() {
        let mut clipboard = Clipboard::default();
        clipboard.set_entries(vec!["a".into(), "b".into()]);
        clipboard.move_down();
        clipboard.move_down();
        assert_eq!(clipboard.selected, 1);
        clipboard.move_up();
        assert_eq!(clipboard.selected, 0);
        clipboard.push_char('a');
        assert_eq!(clipboard.selected, 0);
        assert_eq!(clipboard.selected_text(), Some("a"));
    }

    #[test]
    fn showing_calendar_resets_to_current_month() {
        let today = yl_core::civil::days_from_civil(2026, 12, 9);
        let mut panel = Panel::new(today);
        panel.shift_month(true);
        panel.shift_month(true);
        panel.show(View::Calendar);
        assert_eq!(panel.month, YearMonth::new(2026, 12));
    }
}