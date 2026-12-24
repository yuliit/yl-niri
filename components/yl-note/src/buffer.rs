//! 文本缓冲：行数组 + 光标 + 选区 + 撤销栈。
//!
//! 列号按 **字符** 计数而不是字节，中文与 emoji 才能被正确切分；需要字节偏移
//! 时统一走 [`byte_at`]，避免在多处手写 `char_indices` 造成越界。
//!
//! 刻意不做 rope：普通文本文件几十万行以内，行数组的插入删除已经足够快，
//! 而实现简单意味着撤销、选区这些容易出错的逻辑能一眼看懂。

use std::path::{Path, PathBuf};

/// 缓冲内的位置。列是字符下标，允许等于行尾（插入点）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// 一次可撤销的快照。
#[derive(Clone, Debug)]
struct Snapshot {
    lines: Vec<String>,
    cursor: Pos,
    anchor: Option<Pos>,
}

/// 撤销栈上限：超过后丢弃最旧的一步，避免大文件下内存无界增长。
const UNDO_LIMIT: usize = 256;

pub struct Buffer {
    pub lines: Vec<String>,
    pub cursor: Pos,
    /// 选区锚点。`None` 表示没有选区，否则与 `cursor` 一起构成有序区间。
    pub anchor: Option<Pos>,
    /// 顶部可见行号。
    pub scroll_line: usize,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    /// 上下移动时记住的目标列，避免经过短行后光标列被永久改小。
    preferred_col: Option<usize>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl Buffer {
    pub fn empty() -> Self {
        Self {
            lines: vec![String::new()],
            cursor: Pos::new(0, 0),
            anchor: None,
            scroll_line: 0,
            path: None,
            dirty: false,
            preferred_col: None,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn from_text(text: &str) -> Self {
        let mut lines: Vec<String> =
            text.split('\n').map(|line| line.to_string()).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        // 统一的换行约定：文件末尾的 `\n` 不产生额外空行，但空文件仍有一行。
        if lines.len() > 1
            && lines.last().map(|line| line.is_empty()).unwrap_or(false)
        {
            lines.pop();
        }
        let mut buffer = Self {
            lines,
            ..Self::empty()
        };
        buffer.lines = buffer.lines.into_iter().map(expand_tabs).collect();
        buffer
    }

    pub fn load(path: &Path) -> std::io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let mut buffer = Self::from_text(&text);
        buffer.path = Some(path.to_path_buf());
        buffer.dirty = false;
        Ok(buffer)
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        let Some(path) = self.path.clone() else {
            return Err(std::io::Error::other("尚未指定文件路径"));
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, self.text())?;
        self.dirty = false;
        Ok(())
    }

    pub fn text(&self) -> String {
        let mut text = self.lines.join("\n");
        text.push('\n');
        text
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line_len(&self, line: usize) -> usize {
        self.lines
            .get(line)
            .map(|text| text.chars().count())
            .unwrap_or(0)
    }

    pub fn line(&self, line: usize) -> &str {
        self.lines.get(line).map(|text| text.as_str()).unwrap_or("")
    }

    /// 选区区间（有序）。没有选区时返回 `None`。
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let anchor = self.anchor?;
        if anchor == self.cursor {
            return None;
        }
        if anchor < self.cursor {
            Some((anchor, self.cursor))
        } else {
            Some((self.cursor, anchor))
        }
    }

    pub fn select_all(&mut self) {
        let end =
            Pos::new(self.lines.len() - 1, self.line_len(self.lines.len() - 1));
        self.anchor = Some(Pos::new(0, 0));
        self.cursor = end;
    }

    pub fn set_cursor(&mut self, pos: Pos, extend: bool) {
        let line = pos.line.min(self.lines.len() - 1);
        let col = pos.col.min(self.line_len(line));
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor = Pos::new(line, col);
        self.preferred_col = None;
    }

    fn snapshot(&mut self) {
        self.undo.push(Snapshot {
            lines: self.lines.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn begin_edit(&mut self) {
        self.snapshot();
        self.dirty = true;
        self.preferred_col = None;
    }

    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo.pop() else {
            return false;
        };
        self.redo.push(Snapshot {
            lines: self.lines.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        self.lines = snapshot.lines;
        self.cursor = snapshot.cursor;
        self.anchor = snapshot.anchor;
        self.dirty = true;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo.pop() else {
            return false;
        };
        self.undo.push(Snapshot {
            lines: self.lines.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        self.lines = snapshot.lines;
        self.cursor = snapshot.cursor;
        self.anchor = snapshot.anchor;
        self.dirty = true;
        true
    }

    /// 删除选区，返回是否真的删了内容。
    fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection() else {
            return false;
        };
        if start.line == end.line {
            let line = &mut self.lines[start.line];
            let from = byte_at(line, start.col);
            let to = byte_at(line, end.col);
            line.replace_range(from..to, "");
        } else {
            let head: String =
                self.lines[start.line].chars().take(start.col).collect();
            let tail: String =
                self.lines[end.line].chars().skip(end.col).collect();
            self.lines[start.line] = format!("{head}{tail}");
            self.lines.drain(start.line + 1..=end.line);
        }
        self.cursor = start;
        self.anchor = None;
        true
    }

    pub fn insert_char(&mut self, ch: char) {
        self.begin_edit();
        self.delete_selection();
        let line = &mut self.lines[self.cursor.line];
        let at = byte_at(line, self.cursor.col);
        line.insert(at, ch);
        self.cursor.col += 1;
    }

    pub fn insert_str(&mut self, text: &str) {
        for ch in text.chars() {
            match ch {
                '\n' => self.newline(),
                '\t' => {
                    for _ in 0..4 {
                        self.insert_char(' ');
                    }
                }
                other => self.insert_char(other),
            }
        }
    }

    pub fn newline(&mut self) {
        self.begin_edit();
        self.delete_selection();
        let line = self.cursor.line;
        let col = self.cursor.col;
        let tail: String = self.lines[line].chars().skip(col).collect();
        let head: String = self.lines[line].chars().take(col).collect();
        self.lines[line] = head;
        self.lines.insert(line + 1, tail);
        self.cursor = Pos::new(line + 1, 0);
    }

    pub fn backspace(&mut self) {
        if self.selection().is_some() {
            self.begin_edit();
            self.delete_selection();
            return;
        }
        if self.cursor.col > 0 {
            self.begin_edit();
            let line = &mut self.lines[self.cursor.line];
            let col = self.cursor.col;
            let from = byte_at(line, col - 1);
            let to = byte_at(line, col);
            line.replace_range(from..to, "");
            self.cursor.col -= 1;
        } else if self.cursor.line > 0 {
            self.begin_edit();
            let line = self.cursor.line;
            let prev_len = self.line_len(line - 1);
            let tail = self.lines.remove(line);
            self.lines[line - 1].push_str(&tail);
            self.cursor = Pos::new(line - 1, prev_len);
        }
    }

    pub fn delete_forward(&mut self) {
        if self.selection().is_some() {
            self.begin_edit();
            self.delete_selection();
            return;
        }
        let line = self.cursor.line;
        if self.cursor.col < self.line_len(line) {
            self.begin_edit();
            let text = &mut self.lines[line];
            let from = byte_at(text, self.cursor.col);
            let to = byte_at(text, self.cursor.col + 1);
            text.replace_range(from..to, "");
        } else if line + 1 < self.lines.len() {
            self.begin_edit();
            let tail = self.lines.remove(line + 1);
            self.lines[line].push_str(&tail);
        }
    }

    /// 删掉光标前 / 后各多少 **字节** 的文本，用于输入法的改写请求。
    ///
    /// 协议里的 `delete_surrounding_text` 给的是字节数，缓冲按字符下标记账，
    /// 必须先在当前行内把字节量折算成字符数再删——直接把字节数当字符数
    /// 用，一个汉字会被多删两个字符。跨行的部分不折算：预编辑永远在当前
    /// 行，跨行删除只可能来自第三方输入法改写整段，那种情形删少几个字
    /// 比误删整行安全。
    pub fn delete_surrounding(&mut self, before: u32, after: u32) {
        if self.selection().is_some() {
            self.begin_edit();
            self.delete_selection();
            return;
        }
        let line = self.cursor.line;
        let col = self.cursor.col;
        let Some(text) = self.lines.get(line) else {
            return;
        };
        let before = chars_within(text, col, before as usize, true);
        let after = chars_within(text, col, after as usize, false);
        for _ in 0..before {
            self.backspace();
        }
        for _ in 0..after {
            self.delete_forward();
        }
    }

    pub fn move_left(&mut self, extend: bool) {
        let target = if self.cursor.col > 0 {
            Pos::new(self.cursor.line, self.cursor.col - 1)
        } else if self.cursor.line > 0 {
            Pos::new(self.cursor.line - 1, self.line_len(self.cursor.line - 1))
        } else {
            self.cursor
        };
        self.set_cursor(target, extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        let line = self.cursor.line;
        let target = if self.cursor.col < self.line_len(line) {
            Pos::new(line, self.cursor.col + 1)
        } else if line + 1 < self.lines.len() {
            Pos::new(line + 1, 0)
        } else {
            self.cursor
        };
        self.set_cursor(target, extend);
    }

    pub fn move_up(&mut self, extend: bool) {
        if self.cursor.line == 0 {
            return;
        }
        let col = self.target_col();
        let line = self.cursor.line - 1;
        let col = col.min(self.line_len(line));
        self.set_cursor_keep_preferred(Pos::new(line, col), extend);
    }

    pub fn move_down(&mut self, extend: bool) {
        if self.cursor.line + 1 >= self.lines.len() {
            return;
        }
        let col = self.target_col();
        let line = self.cursor.line + 1;
        let col = col.min(self.line_len(line));
        self.set_cursor_keep_preferred(Pos::new(line, col), extend);
    }

    pub fn move_home(&mut self, extend: bool) {
        self.set_cursor(Pos::new(self.cursor.line, 0), extend);
    }

    pub fn move_end(&mut self, extend: bool) {
        let line = self.cursor.line;
        self.set_cursor(Pos::new(line, self.line_len(line)), extend);
    }

    pub fn move_page(&mut self, rows: usize, down: bool, extend: bool) {
        let current = self.cursor.line;
        let target = if down {
            (current + rows).min(self.lines.len() - 1)
        } else {
            current.saturating_sub(rows)
        };
        let col = self.target_col().min(self.line_len(target));
        self.set_cursor_keep_preferred(Pos::new(target, col), extend);
    }

    /// 点击定位：把窗口坐标换算成缓冲位置。
    pub fn place_at(&mut self, line: usize, col: usize, extend: bool) {
        self.set_cursor(Pos::new(line, col), extend);
    }

    fn target_col(&mut self) -> usize {
        match self.preferred_col {
            Some(col) => col,
            None => {
                let col = self.cursor.col;
                self.preferred_col = Some(col);
                col
            }
        }
    }

    fn set_cursor_keep_preferred(&mut self, pos: Pos, extend: bool) {
        let preferred = self.preferred_col;
        self.set_cursor(pos, extend);
        self.preferred_col = preferred;
    }

    /// 保证光标在 `rows` 行视口内。
    pub fn scroll_to_cursor(&mut self, rows: usize) {
        let rows = rows.max(1);
        if self.cursor.line < self.scroll_line {
            self.scroll_line = self.cursor.line;
        } else if self.cursor.line >= self.scroll_line + rows {
            self.scroll_line = self.cursor.line + 1 - rows;
        }
    }

    pub fn scroll_by(&mut self, delta: isize, rows: usize) {
        let max = self.lines.len().saturating_sub(rows.max(1));
        let next = (self.scroll_line as isize + delta).clamp(0, max as isize);
        self.scroll_line = next as usize;
    }

    /// 文件标题：有路径时取文件名，否则用「未命名」。
    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .map(|name| name.to_string())
            .unwrap_or_else(|| String::from("未命名"))
    }
}

fn expand_tabs(text: String) -> String {
    if !text.contains('\t') {
        return text;
    }
    text.replace('\t', "    ")
}

/// 把字符下标换算成字节偏移；越界时夹到行尾。
pub fn byte_at(text: &str, col: usize) -> usize {
    text.char_indices()
        .nth(col)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

/// 光标处 `bytes` 个字节最多覆盖多少个字符，不越过 `col` / 行尾。
///
/// `backward` 为真时往光标左边数，否则往右边数；字节量凑不满一个字符就
/// 不算它，宁可少删也不越界。
fn chars_within(text: &str, col: usize, bytes: usize, backward: bool) -> usize {
    if bytes == 0 {
        return 0;
    }
    let at = byte_at(text, col);
    let scope: Vec<char> = if backward {
        text[..at].chars().rev().collect()
    } else {
        text[at..].chars().collect()
    };
    let mut count = 0;
    let mut used = 0;
    for ch in scope {
        used += ch.len_utf8();
        if used > bytes {
            break;
        }
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trip_keeps_trailing_newline() {
        let buffer = Buffer::from_text("a\nb\n");
        assert_eq!(buffer.line_count(), 2);
        assert_eq!(buffer.text(), "a\nb\n");
    }

    #[test]
    fn empty_file_has_one_line() {
        let buffer = Buffer::from_text("");
        assert_eq!(buffer.line_count(), 1);
        assert_eq!(buffer.line_len(0), 0);
    }

    #[test]
    fn typing_and_backspace() {
        let mut buffer = Buffer::empty();
        buffer.insert_str("héllo");
        assert_eq!(buffer.line(0), "héllo");
        assert_eq!(buffer.cursor.col, 5);
        buffer.backspace();
        buffer.backspace();
        assert_eq!(buffer.line(0), "hél");
        assert!(buffer.dirty);
    }

    #[test]
    fn newline_splits_and_backspace_joins() {
        let mut buffer = Buffer::from_text("hello world");
        buffer.set_cursor(Pos::new(0, 5), false);
        buffer.newline();
        assert_eq!(buffer.lines, vec!["hello", " world"]);
        assert_eq!(buffer.cursor, Pos::new(1, 0));
        buffer.backspace();
        assert_eq!(buffer.lines, vec!["hello world"]);
        assert_eq!(buffer.cursor, Pos::new(0, 5));
    }

    #[test]
    fn up_down_keeps_preferred_column() {
        let mut buffer = Buffer::from_text("abcdef\nab\nabcdef");
        buffer.set_cursor(Pos::new(0, 5), false);
        buffer.move_down(false);
        assert_eq!(buffer.cursor, Pos::new(1, 2));
        buffer.move_down(false);
        assert_eq!(buffer.cursor, Pos::new(2, 5));
        buffer.move_up(false);
        assert_eq!(buffer.cursor, Pos::new(1, 2));
        buffer.move_up(false);
        assert_eq!(buffer.cursor, Pos::new(0, 5));
    }

    #[test]
    fn selection_is_ordered_and_deletable() {
        let mut buffer = Buffer::from_text("abcdef");
        buffer.set_cursor(Pos::new(0, 4), false);
        buffer.set_cursor(Pos::new(0, 1), true);
        let (start, end) = buffer.selection().expect("应有选区");
        assert_eq!(start, Pos::new(0, 1));
        assert_eq!(end, Pos::new(0, 4));
        buffer.insert_char('X');
        assert_eq!(buffer.line(0), "aXef");
        assert_eq!(buffer.cursor, Pos::new(0, 2));
        assert!(buffer.selection().is_none());
    }

    #[test]
    fn multiline_selection_join() {
        let mut buffer = Buffer::from_text("one\ntwo\nthree");
        buffer.anchor = Some(Pos::new(0, 1));
        buffer.cursor = Pos::new(1, 2);
        buffer.insert_char('!');
        assert_eq!(buffer.lines, vec!["o!o", "three"]);
    }

    #[test]
    fn undo_redo_restores_each_step() {
        let mut buffer = Buffer::empty();
        buffer.insert_char('a');
        buffer.insert_char('b');
        assert!(buffer.undo());
        assert_eq!(buffer.line(0), "a");
        assert!(buffer.undo());
        assert_eq!(buffer.line(0), "");
        assert!(!buffer.undo());
        assert!(buffer.redo());
        assert_eq!(buffer.line(0), "a");
        assert!(buffer.redo());
        assert_eq!(buffer.line(0), "ab");
    }

    #[test]
    fn scrolling_follows_cursor() {
        let mut buffer = Buffer::from_text(
            &(0..50)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        );
        buffer.set_cursor(Pos::new(30, 0), false);
        buffer.scroll_to_cursor(10);
        assert_eq!(buffer.scroll_line, 21);
        buffer.set_cursor(Pos::new(2, 0), false);
        buffer.scroll_to_cursor(10);
        assert_eq!(buffer.scroll_line, 2);
    }

    #[test]
    fn byte_at_handles_multibyte() {
        assert_eq!(byte_at("你好", 0), 0);
        assert_eq!(byte_at("你好", 1), 3);
        assert_eq!(byte_at("你好", 99), 6);
    }

    #[test]
    fn tabs_are_expanded_on_load() {
        let buffer = Buffer::from_text("\tx");
        assert_eq!(buffer.line(0), "    x");
        assert_eq!(buffer.line_len(0), 5);
    }

    #[test]
    fn delete_surrounding_counts_bytes_not_chars() {
        // 「你好世界」共 12 字节；删前 6 字节应正好是两个汉字。
        let mut buffer = Buffer::from_text("你好世界");
        buffer.cursor = Pos::new(0, 2);
        buffer.delete_surrounding(6, 0);
        assert_eq!(buffer.line(0), "世界");

        // 字节量不足一个汉字时不删，宁可少删也不误伤。
        let mut buffer = Buffer::from_text("你好世界");
        buffer.cursor = Pos::new(0, 2);
        buffer.delete_surrounding(2, 0);
        assert_eq!(buffer.line(0), "你好世界");
    }

    #[test]
    fn delete_surrounding_removes_text_after_cursor() {
        let mut buffer = Buffer::from_text("你好世界");
        buffer.cursor = Pos::new(0, 2);
        buffer.delete_surrounding(0, 6);
        assert_eq!(buffer.line(0), "你好");
    }
}
