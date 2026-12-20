//! 选区模型与文本抽取。
//!
//! 选区用「绝对行号 + 列号」表达，而不是视图行号：滚动时历史会移动，
//! 视图坐标会漂移，绝对坐标不会。锚点与活动端各自记一份，取交集时再排序，
//! 这样从右下往左上拖也能得到正常的文本顺序。
//!
//! 复制出去的文本按「显示的样子」生成：行尾空白裁掉、宽字符占位格跳过、
//! 跨行用换行拼接。这与用户在屏幕上看到的内容一致，粘贴回编辑器不会带
//! 一堆行尾空格。

use crate::grid::{Cell, Grid, PLACEHOLDER};

/// 一个绝对坐标点：行号（含历史）+ 列号。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub line: usize,
    pub col: usize,
}

impl Point {
    pub const fn new(line: usize, col: usize) -> Self {
        Point { line, col }
    }
}

/// 选区：锚点 + 活动端。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Point,
    pub focus: Point,
}

impl Selection {
    pub fn new(anchor: Point, focus: Point) -> Self {
        Selection { anchor, focus }
    }

    /// 归一化后的起止点（含两端）。
    pub fn ordered(&self) -> (Point, Point) {
        if (self.anchor.line, self.anchor.col)
            <= (self.focus.line, self.focus.col)
        {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }

    /// 某个格子是否落在选区内。
    pub fn contains(&self, line: usize, col: usize) -> bool {
        let (start, end) = self.ordered();
        if line < start.line || line > end.line {
            return false;
        }
        if start.line == end.line {
            return col >= start.col && col <= end.col;
        }
        if line == start.line {
            return col >= start.col;
        }
        if line == end.line {
            return col <= end.col;
        }
        true
    }

    /// 是否为空选区（单点也算空，避免拖一下就复制一个字符）。
    pub fn is_empty(&self) -> bool {
        self.anchor == self.focus
    }

    pub fn focus_line(&self) -> usize {
        self.focus.line
    }
}

/// 抽取选区文本。
pub fn text(grid: &Grid, selection: &Selection) -> String {
    if selection.is_empty() {
        return String::new();
    }
    let (start, end) = selection.ordered();
    let mut out = String::new();
    for line in start.line..=end.line {
        let Some(cells) = grid.line_at(line) else {
            continue;
        };
        let from = if line == start.line { start.col } else { 0 };
        let to = if line == end.line {
            end.col.min(cells.len().saturating_sub(1))
        } else {
            cells.len().saturating_sub(1)
        };
        if from > to {
            continue;
        }
        let slice = &cells[from..=to];
        let mut row: String = slice
            .iter()
            .filter(|cell| cell.ch != PLACEHOLDER)
            .map(|cell| cell.ch)
            .collect();
        while row.ends_with(' ') {
            row.pop();
        }
        out.push_str(&row);
        if line != end.line {
            out.push('\n');
        }
    }
    out
}

/// 某个格子的文本，用于双击选词。
pub fn cell_text(cell: &Cell) -> char {
    cell.ch
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Grid;

    fn grid_with(lines: &[&str]) -> Grid {
        let cols = lines
            .iter()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(1)
            + 1;
        let mut grid = Grid::new(cols, lines.len(), 10);
        for (row, line) in lines.iter().enumerate() {
            for (col, ch) in line.chars().enumerate() {
                grid.move_to(row, col);
                grid.put_char(ch);
            }
        }
        grid
    }

    #[test]
    fn single_line_selection() {
        let grid = grid_with(&["hello world"]);
        let sel = Selection::new(Point::new(0, 0), Point::new(0, 4));
        assert_eq!(text(&grid, &sel), "hello");
    }

    #[test]
    fn reversed_drag_is_normalised() {
        let grid = grid_with(&["hello world"]);
        let sel = Selection::new(Point::new(0, 4), Point::new(0, 0));
        assert_eq!(text(&grid, &sel), "hello");
    }

    #[test]
    fn multi_line_selection_joins_with_newline() {
        let grid = grid_with(&["abc", "def"]);
        let sel = Selection::new(Point::new(0, 1), Point::new(1, 1));
        assert_eq!(text(&grid, &sel), "bc\nde");
    }

    #[test]
    fn trailing_spaces_are_trimmed() {
        let grid = grid_with(&["ab   ", "cd"]);
        let sel = Selection::new(Point::new(0, 0), Point::new(0, 4));
        assert_eq!(text(&grid, &sel), "ab");
    }

    #[test]
    fn contains_respects_line_bounds() {
        let sel = Selection::new(Point::new(2, 3), Point::new(4, 5));
        assert!(!sel.contains(1, 3));
        assert!(sel.contains(2, 4));
        assert!(sel.contains(3, 0));
        assert!(sel.contains(4, 5));
        assert!(!sel.contains(4, 6));
    }

    #[test]
    fn empty_selection_yields_nothing() {
        let grid = grid_with(&["abc"]);
        let sel = Selection::new(Point::new(0, 1), Point::new(0, 1));
        assert!(sel.is_empty());
        assert_eq!(text(&grid, &sel), "");
    }

    #[test]
    fn selection_over_history_lines() {
        let mut grid = Grid::new(4, 2, 10);
        for row in 0..4 {
            grid.move_to(row.min(1), 0);
            for ch in format!("r{row}").chars() {
                grid.put_char(ch);
            }
            grid.carriage_return();
            grid.linefeed();
        }
        // 历史里应该有 r0 / r1，屏幕上是 r2 / r3
        let sel = Selection::new(Point::new(0, 0), Point::new(1, 1));
        assert_eq!(text(&grid, &sel), "r0\nr1");
    }
}
