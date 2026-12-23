//! 终端屏幕模型：单元格、SGR 属性、光标、滚动区与回滚缓冲。
//!
//! 屏幕是一块 `cols × rows` 的定长格子，行是格子的一段连续切片。滚动时整行
//! 搬移，回滚时整行推进 [`Grid::scrollback`]；这样绘制层拿到的永远是「一行
//! 连续切片」，可以按行顺序扫过去，不需要二维索引。

use std::collections::VecDeque;

/// 宽字符占位格：右侧半格被左侧字形覆盖，绘制时跳过。
pub const PLACEHOLDER: char = '\u{0}';

/// 前景 / 背景色的来源。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PenColor {
    /// 跟随主题的默认前景或背景。
    #[default]
    Default,
    /// ANSI 256 色索引。
    Indexed(u8),
    /// 24 位真彩色。
    Rgb(u8, u8, u8),
}

/// SGR 位标志。
pub mod flags {
    pub const BOLD: u16 = 1 << 0;
    pub const DIM: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    pub const UNDERLINE: u16 = 1 << 3;
    pub const BLINK: u16 = 1 << 4;
    pub const REVERSE: u16 = 1 << 5;
    pub const HIDDEN: u16 = 1 << 6;
    pub const STRIKE: u16 = 1 << 7;
}

/// 一个格子的显示属性。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attr {
    pub fg: PenColor,
    pub bg: PenColor,
    pub flags: u16,
}

impl Attr {
    pub const DEFAULT: Attr = Attr {
        fg: PenColor::Default,
        bg: PenColor::Default,
        flags: 0,
    };

    pub fn has(&self, flag: u16) -> bool {
        self.flags & flag != 0
    }

    pub fn set(&mut self, flag: u16, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }
}

/// 一个格子：字符 + 属性。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub attr: Attr,
}

impl Cell {
    pub const BLANK: Cell = Cell {
        ch: ' ',
        attr: Attr::DEFAULT,
    };

    pub fn new(ch: char, attr: Attr) -> Self {
        Cell { ch, attr }
    }

    /// 是否为空白的空格格，用于判断「这一行还有没有内容」。
    pub fn is_blank(&self) -> bool {
        self.ch == ' ' || self.ch == PLACEHOLDER
    }
}

impl Default for Cell {
    fn default() -> Self {
        Cell::BLANK
    }
}

/// 光标位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub col: usize,
    pub row: usize,
}

/// 保存的光标状态（DECSC / DECRC）。
#[derive(Clone, Copy, Debug)]
struct Saved {
    cursor: Cursor,
    pen: Attr,
    origin: bool,
}

/// 备用屏幕的内容快照。
#[derive(Clone, Debug)]
struct AltScreen {
    cells: Vec<Cell>,
    cols: usize,
    rows: usize,
    cursor: Cursor,
    pen: Attr,
}

/// 字符占几格：东亚宽字符 2 格，组合符号 0 格，其余 1 格。
pub fn char_width(ch: char) -> usize {
    let code = ch as u32;
    if code < 0x20 || (0x7F..0xA0).contains(&code) {
        return 0;
    }
    if (0x0300..=0x036F).contains(&code) || (0xFE00..=0xFE0F).contains(&code) {
        return 0;
    }
    match code {
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE10..=0xFE19
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// 终端屏幕。
#[derive(Clone, Debug)]
pub struct Grid {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
    cursor: Cursor,
    pen: Attr,
    saved: Option<Saved>,
    scroll_top: usize,
    scroll_bottom: usize,
    origin: bool,
    wrap: bool,
    pending_wrap: bool,
    cursor_visible: bool,
    scrollback: VecDeque<Vec<Cell>>,
    scrollback_limit: usize,
    title: String,
    alt: Option<AltScreen>,
}

impl Grid {
    pub fn new(cols: usize, rows: usize, scrollback_limit: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Self {
            cols,
            rows,
            cells: vec![Cell::BLANK; cols * rows],
            cursor: Cursor::default(),
            pen: Attr::DEFAULT,
            saved: None,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            origin: false,
            wrap: true,
            pending_wrap: false,
            cursor_visible: true,
            scrollback: VecDeque::new(),
            scrollback_limit: scrollback_limit.max(1),
            title: String::new(),
            alt: None,
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    pub fn set_cursor_visible(&mut self, visible: bool) {
        self.cursor_visible = visible;
    }

    pub fn pen(&self) -> Attr {
        self.pen
    }

    pub fn set_pen(&mut self, pen: Attr) {
        self.pen = pen;
    }

    pub fn set_fg(&mut self, color: PenColor) {
        self.pen.fg = color;
    }

    pub fn set_bg(&mut self, color: PenColor) {
        self.pen.bg = color;
    }

    pub fn set_flag(&mut self, flag: u16, on: bool) {
        self.pen.set(flag, on);
    }

    pub fn reset_pen(&mut self) {
        self.pen = Attr::DEFAULT;
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn set_title(&mut self, title: String) {
        self.title = title;
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    pub fn scrollback_limit(&self) -> usize {
        self.scrollback_limit
    }

    pub fn is_alternate(&self) -> bool {
        self.alt.is_some()
    }

    /// 屏幕行切片。
    pub fn line(&self, row: usize) -> &[Cell] {
        let start = row * self.cols;
        &self.cells[start..start + self.cols]
    }

    pub fn cell(&self, row: usize, col: usize) -> Cell {
        self.cells[row * self.cols + col]
    }

    /// 一行拼成字符串，宽字符占位格不产生字符。
    pub fn text_row(&self, row: usize) -> String {
        self.line(row)
            .iter()
            .filter(|cell| cell.ch != PLACEHOLDER)
            .map(|cell| cell.ch)
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    /// 回滚缓冲里第 `index` 行拼成的字符串。
    pub fn scrollback_text(&self, index: usize) -> String {
        self.scrollback
            .get(index)
            .map(|line| {
                line.iter()
                    .filter(|cell| cell.ch != PLACEHOLDER)
                    .map(|cell| cell.ch)
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .unwrap_or_default()
    }

    /// 回滚缓冲 + 屏幕的总行数。
    pub fn absolute_len(&self) -> usize {
        self.scrollback.len() + self.rows
    }

    /// 丢掉全部回滚历史，屏幕内容原样保留。
    ///
    /// 屏幕上的行不搬进历史：清历史的意图是「把这些旧输出扔掉」，把当前
    /// 可见的几行又塞进历史，等于清完还剩一屏。
    pub fn clear_scrollback(&mut self) {
        self.scrollback.clear();
    }

    /// 取绝对行：`0..scrollback_len` 是历史，之后是屏幕。
    pub fn line_at(&self, index: usize) -> Option<&[Cell]> {
        match index.checked_sub(self.scrollback.len()) {
            Some(row) if row < self.rows => Some(self.line(row)),
            Some(_) => None,
            None => self.scrollback.get(index).map(|line| line.as_slice()),
        }
    }

    /// 视图第 `display_row` 行对应哪一段格子。
    ///
    /// `scroll` 表示向上滚进历史的行数：0 时视图底端贴着光标行，越大越靠历史。
    pub fn display_line(
        &self,
        display_row: usize,
        scroll: usize,
    ) -> Option<&[Cell]> {
        let start = self.absolute_len().saturating_sub(self.rows + scroll);
        self.line_at(start.checked_add(display_row)?)
    }

    /// 视图行对应的绝对行号。
    pub fn display_index(
        &self,
        display_row: usize,
        scroll: usize,
    ) -> Option<usize> {
        let start = self.absolute_len().saturating_sub(self.rows + scroll);
        let index = start.checked_add(display_row)?;
        (index < self.absolute_len()).then_some(index)
    }

    fn index(&self, row: usize, col: usize) -> usize {
        row * self.cols + col
    }

    /// 写入一个字符。
    pub fn put_char(&mut self, ch: char) {
        let width = char_width(ch);
        if width == 0 {
            return;
        }
        if self.pending_wrap {
            self.carriage_return();
            self.linefeed();
        }
        if width == 2 && self.cursor.col + 1 >= self.cols && self.wrap {
            self.carriage_return();
            self.linefeed();
        }
        let row = self.cursor.row;
        let col = self.cursor.col;
        let index = self.index(row, col);
        self.cells[index] = Cell::new(ch, self.pen);
        if width == 2 && col + 1 < self.cols {
            let next = self.index(row, col + 1);
            self.cells[next] = Cell::new(PLACEHOLDER, self.pen);
        }
        let advance = col + width;
        if advance >= self.cols {
            self.cursor.col = self.cols - 1;
            self.pending_wrap = self.wrap;
        } else {
            self.cursor.col = advance;
        }
    }

    /// 换行；已在滚动区底部时上滚一行。
    pub fn linefeed(&mut self) {
        self.pending_wrap = false;
        if self.cursor.row == self.scroll_bottom {
            self.scroll_up(1);
        } else if self.cursor.row + 1 < self.rows {
            self.cursor.row += 1;
        }
    }

    /// 反向换行；已在滚动区顶部时下滚一行。
    pub fn reverse_linefeed(&mut self) {
        self.pending_wrap = false;
        if self.cursor.row == self.scroll_top {
            self.scroll_down(1);
        } else if self.cursor.row > 0 {
            self.cursor.row -= 1;
        }
    }

    pub fn carriage_return(&mut self) {
        self.cursor.col = 0;
        self.pending_wrap = false;
    }

    pub fn backspace(&mut self) {
        self.pending_wrap = false;
        if self.cursor.col > 0 {
            self.cursor.col -= 1;
        }
    }

    /// 前进到下一个制表位（每 8 列）。
    pub fn tab(&mut self) {
        let next = ((self.cursor.col / 8) + 1) * 8;
        self.cursor.col = next.min(self.cols - 1);
        self.pending_wrap = false;
    }

    pub fn back_tab(&mut self) {
        let col = self.cursor.col;
        self.cursor.col = if col == 0 { 0 } else { ((col - 1) / 8) * 8 };
        self.pending_wrap = false;
    }

    /// 绝对定位；原点模式下行号相对滚动区顶部。
    pub fn move_to(&mut self, row: usize, col: usize) {
        let row = match self.origin {
            true => row + self.scroll_top,
            false => row,
        };
        self.cursor.row = row.min(self.rows - 1);
        self.cursor.col = col.min(self.cols - 1);
        self.pending_wrap = false;
    }

    pub fn move_up(&mut self, n: usize) {
        let floor = self.scroll_top;
        self.cursor.row = self.cursor.row.saturating_sub(n).max(floor);
        self.pending_wrap = false;
    }

    pub fn move_down(&mut self, n: usize) {
        let ceiling = self.scroll_bottom;
        self.cursor.row = (self.cursor.row + n).min(ceiling);
        self.pending_wrap = false;
    }

    pub fn move_left(&mut self, n: usize) {
        self.cursor.col = self.cursor.col.saturating_sub(n);
        self.pending_wrap = false;
    }

    pub fn move_right(&mut self, n: usize) {
        self.cursor.col = (self.cursor.col + n).min(self.cols - 1);
        self.pending_wrap = false;
    }

    pub fn move_to_col(&mut self, col: usize) {
        self.cursor.col = col.min(self.cols - 1);
        self.pending_wrap = false;
    }

    pub fn move_to_row(&mut self, row: usize) {
        self.cursor.row = row.min(self.rows - 1);
        self.pending_wrap = false;
    }

    pub fn next_line(&mut self, n: usize) {
        self.move_down(n);
        self.cursor.col = 0;
    }

    pub fn prev_line(&mut self, n: usize) {
        self.move_up(n);
        self.cursor.col = 0;
    }

    pub fn save_cursor(&mut self) {
        self.saved = Some(Saved {
            cursor: self.cursor,
            pen: self.pen,
            origin: self.origin,
        });
    }

    pub fn restore_cursor(&mut self) {
        if let Some(saved) = self.saved {
            self.cursor = saved.cursor;
            self.pen = saved.pen;
            self.origin = saved.origin;
            self.cursor.row = self.cursor.row.min(self.rows - 1);
            self.cursor.col = self.cursor.col.min(self.cols - 1);
        }
    }

    /// 设置滚动区（入参是 0 基、闭区间）。
    pub fn set_scroll_region(&mut self, top: usize, bottom: usize) {
        let top = top.min(self.rows - 1);
        let bottom = bottom.min(self.rows - 1);
        if top >= bottom {
            return;
        }
        self.scroll_top = top;
        self.scroll_bottom = bottom;
        self.move_to(0, 0);
    }

    pub fn reset_scroll_region(&mut self) {
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
    }

    pub fn set_origin(&mut self, on: bool) {
        self.origin = on;
        self.move_to(0, 0);
    }

    pub fn set_wrap(&mut self, on: bool) {
        self.wrap = on;
        if !on {
            self.pending_wrap = false;
        }
    }

    /// 在滚动区内上滚 `n` 行；整屏滚动时把顶行推进回滚缓冲。
    pub fn scroll_up(&mut self, n: usize) {
        let n = n.max(1).min(self.scroll_bottom - self.scroll_top + 1);
        for _ in 0..n {
            if self.scroll_top == 0 {
                let line = self.cells[..self.cols].to_vec();
                self.scrollback.push_back(line);
                while self.scrollback.len() > self.scrollback_limit {
                    self.scrollback.pop_front();
                }
            }
            let start = self.scroll_top * self.cols;
            let end = (self.scroll_bottom + 1) * self.cols;
            self.cells.copy_within(start + self.cols..end, start);
            let blank = self.scroll_bottom * self.cols;
            for slot in &mut self.cells[blank..blank + self.cols] {
                *slot = Cell::BLANK;
            }
        }
    }

    /// 在滚动区内下滚 `n` 行。
    pub fn scroll_down(&mut self, n: usize) {
        let n = n.max(1).min(self.scroll_bottom - self.scroll_top + 1);
        for _ in 0..n {
            let start = self.scroll_top * self.cols;
            let end = (self.scroll_bottom + 1) * self.cols;
            self.cells
                .copy_within(start..end - self.cols, start + self.cols);
            for slot in &mut self.cells[start..start + self.cols] {
                *slot = Cell::BLANK;
            }
        }
    }

    /// 在光标处插入空行，滚动区底部的内容被挤掉。
    pub fn insert_lines(&mut self, n: usize) {
        let row = self.cursor.row;
        if row < self.scroll_top || row > self.scroll_bottom {
            return;
        }
        let n = n.max(1).min(self.scroll_bottom - row + 1);
        let start = row * self.cols;
        let end = (self.scroll_bottom + 1) * self.cols;
        self.cells
            .copy_within(start..end - n * self.cols, start + n * self.cols);
        for slot in &mut self.cells[start..start + n * self.cols] {
            *slot = Cell::BLANK;
        }
        self.cursor.col = 0;
        self.pending_wrap = false;
    }

    /// 删除光标处的 `n` 行，滚动区底部补空行。
    pub fn delete_lines(&mut self, n: usize) {
        let row = self.cursor.row;
        if row < self.scroll_top || row > self.scroll_bottom {
            return;
        }
        let n = n.max(1).min(self.scroll_bottom - row + 1);
        let start = row * self.cols;
        let end = (self.scroll_bottom + 1) * self.cols;
        self.cells.copy_within(start + n * self.cols..end, start);
        let tail = end - n * self.cols;
        for slot in &mut self.cells[tail..end] {
            *slot = Cell::BLANK;
        }
        self.cursor.col = 0;
        self.pending_wrap = false;
    }

    /// 在光标处插入 `n` 个空列，行尾内容被挤掉。
    pub fn insert_chars(&mut self, n: usize) {
        let row = self.cursor.row;
        let col = self.cursor.col;
        let n = n.max(1).min(self.cols - col);
        let start = self.index(row, col);
        let end = self.index(row, self.cols);
        self.cells.copy_within(start..end - n, start + n);
        for slot in &mut self.cells[start..start + n] {
            *slot = Cell::new(' ', self.pen);
        }
        self.pending_wrap = false;
    }

    /// 删除光标处 `n` 个字符，行尾补空白。
    pub fn delete_chars(&mut self, n: usize) {
        let row = self.cursor.row;
        let col = self.cursor.col;
        let n = n.max(1).min(self.cols - col);
        let start = self.index(row, col);
        let end = self.index(row, self.cols);
        self.cells.copy_within(start + n..end, start);
        let tail = end - n;
        for slot in &mut self.cells[tail..end] {
            *slot = Cell::new(' ', self.pen);
        }
        self.pending_wrap = false;
    }

    /// 把光标处 `n` 个格子擦成空白。
    pub fn erase_chars(&mut self, n: usize) {
        let row = self.cursor.row;
        let col = self.cursor.col;
        let n = n.max(1).min(self.cols - col);
        let start = self.index(row, col);
        for slot in &mut self.cells[start..start + n] {
            *slot = Cell::new(' ', self.pen);
        }
        self.pending_wrap = false;
    }

    /// 擦除显示区：0 光标到末尾，1 开头到光标，2 整屏，3 顺带清回滚。
    pub fn erase_display(&mut self, mode: u16) {
        match mode {
            0 => {
                self.erase_chars(self.cols - self.cursor.col);
                let row = self.cursor.row;
                if row + 1 < self.rows {
                    self.clear_rows(row + 1, self.rows);
                }
            }
            1 => {
                let row = self.cursor.row;
                let col = self.cursor.col;
                if row > 0 {
                    self.clear_rows(0, row);
                }
                let start = self.index(row, 0);
                let end = start + col + 1;
                for slot in &mut self.cells[start..end] {
                    *slot = Cell::new(' ', self.pen);
                }
            }
            2 => self.clear_rows(0, self.rows),
            _ => {
                self.scrollback.clear();
                self.clear_rows(0, self.rows);
            }
        }
        self.pending_wrap = false;
    }

    /// 擦除整行：0 光标到行尾，1 行首到光标，2 整行。
    pub fn erase_line(&mut self, mode: u16) {
        let row = self.cursor.row;
        let col = self.cursor.col;
        match mode {
            0 => self.erase_chars(self.cols - col),
            1 => {
                let start = self.index(row, 0);
                let end = start + col + 1;
                for slot in &mut self.cells[start..end] {
                    *slot = Cell::new(' ', self.pen);
                }
            }
            _ => {
                let start = self.index(row, 0);
                let end = start + self.cols;
                for slot in &mut self.cells[start..end] {
                    *slot = Cell::new(' ', self.pen);
                }
            }
        }
        self.pending_wrap = false;
    }

    fn clear_rows(&mut self, from: usize, to: usize) {
        let start = from * self.cols;
        let end = to * self.cols;
        for slot in &mut self.cells[start..end] {
            *slot = Cell::new(' ', self.pen);
        }
    }

    /// 进入备用屏幕，主屏内容整体挂起。
    pub fn enter_alt(&mut self) {
        if self.alt.is_some() {
            return;
        }
        let blank = Cell::new(' ', Attr::DEFAULT);
        let cells = std::mem::replace(
            &mut self.cells,
            vec![blank; self.cols * self.rows],
        );
        self.alt = Some(AltScreen {
            cells,
            cols: self.cols,
            rows: self.rows,
            cursor: self.cursor,
            pen: self.pen,
        });
        self.cursor = Cursor::default();
        self.pen = Attr::DEFAULT;
        self.reset_scroll_region();
    }

    /// 退出备用屏幕，恢复主屏内容。
    pub fn leave_alt(&mut self) {
        let Some(saved) = self.alt.take() else {
            return;
        };
        self.cells = saved.cells;
        self.cols = saved.cols;
        self.rows = saved.rows;
        self.cursor = saved.cursor;
        self.pen = saved.pen;
        self.reset_scroll_region();
        self.cursor.row = self.cursor.row.min(self.rows - 1);
        self.cursor.col = self.cursor.col.min(self.cols - 1);
        self.cursor_visible = true;
    }

    /// 复位（RIS）：清屏、清回滚、清属性、回主屏。
    pub fn reset(&mut self) {
        if self.alt.is_some() {
            self.leave_alt();
        }
        let blank = Cell::new(' ', Attr::DEFAULT);
        self.cells = vec![blank; self.cols * self.rows];
        self.cursor = Cursor::default();
        self.pen = Attr::DEFAULT;
        self.saved = None;
        self.scrollback.clear();
        self.origin = false;
        self.wrap = true;
        self.pending_wrap = false;
        self.cursor_visible = true;
        self.title.clear();
        self.reset_scroll_region();
    }

    /// 尺寸变化：内容左上对齐保留，缩小时顶部整行推进回滚缓冲。
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return;
        }
        let cursor_row = self.cursor.row;
        let (cells, dropped) = reflow(
            std::mem::take(&mut self.cells),
            self.cols,
            self.rows,
            cols,
            rows,
            &mut self.scrollback,
            self.scrollback_limit,
            cursor_row,
        );
        self.cells = cells;
        self.cols = cols;
        self.rows = rows;
        self.cursor.row = self.cursor.row.saturating_sub(dropped).min(rows - 1);
        self.cursor.col = self.cursor.col.min(cols - 1);
        self.pending_wrap = false;
        self.reset_scroll_region();
        if let Some(alt) = self.alt.as_mut() {
            let (cells, _) = reflow(
                std::mem::take(&mut alt.cells),
                alt.cols,
                alt.rows,
                cols,
                rows,
                &mut VecDeque::new(),
                self.scrollback_limit,
                alt.cursor.row,
            );
            alt.cells = cells;
            alt.cols = cols;
            alt.rows = rows;
            alt.cursor.row = alt.cursor.row.min(rows - 1);
            alt.cursor.col = alt.cursor.col.min(cols - 1);
        }
    }
}

/// 把一块格子重排成新尺寸，多出来的顶部整行推进回滚缓冲。
///
/// 缩小高度时先剪掉光标行以下的尾部空行，再从顶部推进历史。真实终端
/// （alacritty、xterm）也是这个顺序：屏幕没写满时缩小窗口只收掉多余的
/// 空白，不会把上面已有内容挤进历史——否则新开的终端一拆分就只剩滚动条。
#[allow(clippy::too_many_arguments)]
fn reflow(
    cells: Vec<Cell>,
    old_cols: usize,
    old_rows: usize,
    cols: usize,
    rows: usize,
    scrollback: &mut VecDeque<Vec<Cell>>,
    limit: usize,
    cursor_row: usize,
) -> (Vec<Cell>, usize) {
    let mut lines: Vec<Vec<Cell>> = cells
        .chunks(old_cols.max(1))
        .map(|row| row.to_vec())
        .collect();
    lines.resize(old_rows.max(lines.len()), Vec::new());

    let need = lines.len().saturating_sub(rows);
    let mut keep = lines.len();
    let mut trimmed = 0;
    while trimmed < need && keep > cursor_row + 1 {
        if !lines[keep - 1].iter().all(Cell::is_blank) {
            break;
        }
        keep -= 1;
        trimmed += 1;
    }
    lines.truncate(keep);

    let dropped = lines.len().saturating_sub(rows);
    for _ in 0..dropped {
        let line = lines.remove(0);
        if limit > 0 {
            scrollback.push_back(line);
            while scrollback.len() > limit {
                scrollback.pop_front();
            }
        }
    }
    while lines.len() < rows {
        lines.push(Vec::new());
    }
    let mut out = Vec::with_capacity(cols * rows);
    for mut line in lines.into_iter().take(rows) {
        line.resize(cols, Cell::BLANK);
        out.extend(line);
    }
    (out, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Grid {
        Grid::new(10, 4, 100)
    }

    #[test]
    fn writes_and_advances() {
        let mut g = grid();
        for ch in "abc".chars() {
            g.put_char(ch);
        }
        assert_eq!(g.text_row(0), "abc");
        assert_eq!(g.cursor(), Cursor { col: 3, row: 0 });
    }

    #[test]
    fn wraps_at_right_edge() {
        let mut g = grid();
        for ch in "0123456789".chars() {
            g.put_char(ch);
        }
        assert_eq!(g.text_row(0), "0123456789");
        assert_eq!(g.cursor(), Cursor { col: 9, row: 0 });
        g.put_char('x');
        assert_eq!(g.text_row(1), "x");
        assert_eq!(g.cursor(), Cursor { col: 1, row: 1 });
    }

    #[test]
    fn wraps_disabled_overwrites_last_cell() {
        let mut g = grid();
        g.set_wrap(false);
        for ch in "0123456789".chars() {
            g.put_char(ch);
        }
        g.put_char('x');
        assert_eq!(g.text_row(0), "012345678x");
        assert_eq!(g.cursor().row, 0);
    }

    #[test]
    fn wide_chars_occupy_two_cells() {
        let mut g = grid();
        g.put_char('中');
        g.put_char('文');
        assert_eq!(g.cell(0, 0).ch, '中');
        assert_eq!(g.cell(0, 1).ch, PLACEHOLDER);
        assert_eq!(g.cell(0, 2).ch, '文');
        assert_eq!(g.text_row(0), "中文");
        assert_eq!(g.cursor().col, 4);
    }

    #[test]
    fn scroll_pushes_lines_into_history() {
        let mut g = grid();
        for row in 0..5 {
            for ch in format!("r{row}").chars() {
                g.put_char(ch);
            }
            if row < 4 {
                g.carriage_return();
                g.linefeed();
            }
        }
        assert_eq!(g.scrollback_len(), 1);
        assert_eq!(g.scrollback_text(0), "r0");
        assert_eq!(g.text_row(0), "r1");
        assert_eq!(g.text_row(3), "r4");
    }

    #[test]
    fn history_is_capped() {
        let mut g = Grid::new(4, 2, 3);
        for row in 0..6 {
            for ch in format!("r{row}").chars() {
                g.put_char(ch);
            }
            g.carriage_return();
            g.linefeed();
        }
        assert_eq!(g.scrollback_len(), 3);
        assert_eq!(g.scrollback_text(0), "r2");
        assert_eq!(g.scrollback_text(2), "r4");
        assert_eq!(g.text_row(0), "r5");
    }

    #[test]
    fn cursor_movement_is_clamped_to_scroll_region() {
        let mut g = grid();
        g.set_scroll_region(1, 3);
        g.move_to(3, 5);
        g.move_up(5);
        assert_eq!(g.cursor().row, 1);
        g.move_down(9);
        assert_eq!(g.cursor().row, 3);
        g.move_to(9, 9);
        assert_eq!(g.cursor(), Cursor { col: 9, row: 3 });
    }

    #[test]
    fn erase_line_modes() {
        let mut g = grid();
        for ch in "abcdefghij".chars() {
            g.put_char(ch);
        }
        g.move_to_col(4);
        g.erase_line(0);
        assert_eq!(g.text_row(0), "abcd");
        g.move_to_col(2);
        g.erase_line(1);
        assert_eq!(g.text_row(0), "   d");
        g.erase_line(2);
        assert_eq!(g.text_row(0), "");
    }

    #[test]
    fn erase_display_clears_all_rows() {
        let mut g = grid();
        for row in 0..4 {
            g.move_to(row, 0);
            for ch in "xxxx".chars() {
                g.put_char(ch);
            }
        }
        g.erase_display(2);
        for row in 0..4 {
            assert_eq!(g.text_row(row), "");
        }
    }

    #[test]
    fn insert_and_delete_lines() {
        let mut g = grid();
        for row in 0..4 {
            g.move_to(row, 0);
            g.put_char((b'a' + row as u8) as char);
        }
        g.move_to(1, 0);
        g.insert_lines(1);
        assert_eq!(g.text_row(1), "");
        assert_eq!(g.text_row(2), "b");
        g.move_to(1, 0);
        g.delete_lines(1);
        assert_eq!(g.text_row(1), "b");
        assert_eq!(g.text_row(3), "");
    }

    #[test]
    fn insert_and_delete_chars() {
        let mut g = grid();
        for ch in "abcdefghij".chars() {
            g.put_char(ch);
        }
        g.move_to_col(2);
        g.insert_chars(2);
        assert_eq!(g.text_row(0), "ab  cdefgh");
        g.delete_chars(2);
        assert_eq!(g.text_row(0), "abcdefgh");
    }

    #[test]
    fn alt_screen_roundtrip() {
        let mut g = grid();
        for ch in "main".chars() {
            g.put_char(ch);
        }
        g.enter_alt();
        assert_eq!(g.text_row(0), "");
        for ch in "alt".chars() {
            g.put_char(ch);
        }
        assert_eq!(g.text_row(0), "alt");
        g.leave_alt();
        assert_eq!(g.text_row(0), "main");
        assert_eq!(g.cursor().col, 4);
    }

    #[test]
    fn save_and_restore_cursor() {
        let mut g = grid();
        g.move_to(2, 3);
        g.save_cursor();
        g.move_to(0, 0);
        g.restore_cursor();
        assert_eq!(g.cursor(), Cursor { col: 3, row: 2 });
    }

    #[test]
    fn resize_keeps_top_left_and_feeds_history() {
        let mut g = Grid::new(6, 4, 100);
        for row in 0..4 {
            g.move_to(row, 0);
            for ch in format!("r{row}").chars() {
                g.put_char(ch);
            }
        }
        g.resize(6, 2);
        assert_eq!(g.rows(), 2);
        assert_eq!(g.text_row(0), "r2");
        assert_eq!(g.text_row(1), "r3");
        assert_eq!(g.scrollback_len(), 2);
        assert_eq!(g.scrollback_text(0), "r0");
    }

    #[test]
    fn resize_trims_trailing_blanks_before_pushing_history() {
        let mut g = Grid::new(8, 6, 100);
        g.put_char('$');
        g.resize(8, 3);
        assert_eq!(g.text_row(0), "$");
        assert_eq!(g.cursor().row, 0);
        assert_eq!(g.scrollback_len(), 0);
    }

    #[test]
    fn resize_grows_with_blank_rows() {
        let mut g = Grid::new(6, 2, 100);
        g.put_char('a');
        g.resize(6, 4);
        assert_eq!(g.text_row(0), "a");
        assert_eq!(g.text_row(3), "");
    }

    #[test]
    fn display_line_accounts_for_scroll() {
        let mut g = Grid::new(4, 2, 100);
        for row in 0..3 {
            for ch in format!("r{row}").chars() {
                g.put_char(ch);
            }
            g.carriage_return();
            g.linefeed();
        }
        let first = |scroll: usize| {
            g.display_line(0, scroll)
                .map(|line| {
                    line.iter()
                        .filter(|c| c.ch != PLACEHOLDER)
                        .map(|c| c.ch)
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .unwrap_or_default()
        };
        assert_eq!(first(0), "r2");
        assert_eq!(first(1), "r1");
        assert_eq!(first(2), "r0");
        assert_eq!(g.display_line(2, 0), None);
    }

    #[test]
    fn char_width_classifies_wide_and_zero() {
        assert_eq!(char_width('a'), 1);
        assert_eq!(char_width('中'), 2);
        assert_eq!(char_width('\u{301}'), 0);
        assert_eq!(char_width('\u{7}'), 0);
    }
}
