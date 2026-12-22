//! 编辑器的几何切分与坐标换算。
//!
//! 行高、字符宽、行号栏宽度都由字体度量推导，绘制与点击定位共用同一份结果，
//! 因此光标、选区和点击位置不会错位。

use yl_ui::chrome::{Chrome, ChromeSpec};
use yl_ui::{Rect, Spacing};

use crate::buffer::{Buffer, Pos};

/// 顶部工具条高度：与其他组件共用同一档工具栏高度。
pub const TOOLBAR_H: f32 = Spacing::standard().toolbar();
/// 底部状态栏高度：一行小字加半档留白。
pub const STATUS_H: f32 = Spacing::standard().lg + Spacing::standard().xxs;
/// 行号栏与正文之间的间距。
pub const GUTTER_GAP: f32 = Spacing::standard().sm;
/// 正文左侧留白。
pub const TEXT_PAD: f32 = Spacing::standard().sm;
/// 行高相对字号的倍数。
pub const LINE_HEIGHT: f32 = 1.45;
/// 关闭按钮边长：与全桌面其它窗口同一档。
pub const CLOSE_SIZE: f32 = yl_ui::chrome::CLOSE_SIZE;
/// 页头内边距：与全桌面其它窗口同一档。
pub const CHROME_PAD: f32 = yl_ui::chrome::PAD;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub toolbar: Rect,
    pub gutter: Rect,
    pub text_area: Rect,
    pub status: Rect,
    /// 工具栏右上角关闭按钮。
    pub close: Rect,
    /// 统一外壳几何：页头、关闭按钮与命中区都由它给出。
    pub chrome: Chrome,
    /// 单行字符前进宽度。
    pub advance: f32,
    /// 行高。
    pub line_h: f32,
    /// 可见行数。
    pub rows: usize,
    /// 可见列数。
    pub cols: usize,
}

pub fn compute(
    width: f32,
    height: f32,
    digits: usize,
    font_size: f32,
    advance: f32,
) -> Layout {
    let status_h = STATUS_H.min(height);
    let status = Rect::new(0.0, height - status_h, width, status_h);
    // 页头交给统一外壳：标题、副标题、关闭按钮的几何与命中区只有一份实现。
    // 右侧预留给提示文字，标题区因此不会压到提示上。
    let chrome = Chrome::compute(
        Rect::new(0.0, 0.0, width, height),
        ChromeSpec {
            title_height: TOOLBAR_H,
            pad: CHROME_PAD,
            title_inset: 0.0,
            close_size: CLOSE_SIZE,
            right_inset: width * 0.34,
            divider: true,
        },
    );
    let toolbar = chrome.bar;
    let close = chrome.close;
    let body_y = toolbar.bottom();
    let body_h = (status.y - body_y).max(0.0);

    let advance = advance.max(1.0);
    let line_h = (font_size * LINE_HEIGHT).max(1.0);
    let gutter_w = digits.max(1) as f32 * advance + TEXT_PAD + GUTTER_GAP;
    let text_x = gutter_w + TEXT_PAD;

    let gutter = Rect::new(0.0, body_y, gutter_w, body_h);
    let text_area =
        Rect::new(text_x, body_y, (width - text_x - TEXT_PAD).max(0.0), body_h);
    let rows = (body_h / line_h).floor().max(0.0) as usize;
    let cols = (text_area.w / advance).floor().max(0.0) as usize;

    Layout {
        toolbar,
        gutter,
        text_area,
        status,
        close,
        chrome,
        advance,
        line_h,
        rows,
        cols,
    }
}

/// 命中工具栏关闭按钮（含外扩命中区）。
pub fn close_at(layout: &Layout, x: f32, y: f32) -> bool {
    layout.chrome.hits_close(x, y)
}

/// 工具栏空白处是否是拖动把手：工具栏内、且不在关闭按钮上。
///
/// 工具栏里的标题与提示都只是文字，不响应点击，因此整条都能拖动。
pub fn title_at(layout: &Layout, x: f32, y: f32) -> bool {
    layout.chrome.hits_drag(x, y)
}

/// 视口内第 `row` 行的矩形（`row` 从 0 起，不含滚动偏移）。
pub fn line_rect(layout: &Layout, row: usize) -> Rect {
    Rect::new(
        layout.text_area.x,
        layout.text_area.y + row as f32 * layout.line_h,
        layout.text_area.w,
        layout.line_h,
    )
}

/// 光标像素位置：字符左边沿、行顶边沿。
pub fn cursor_pixel(layout: &Layout, buffer: &Buffer) -> (f32, f32) {
    let row = buffer.cursor.line.saturating_sub(buffer.scroll_line);
    let x = layout.text_area.x + buffer.cursor.col as f32 * layout.advance;
    let y = layout.text_area.y + row as f32 * layout.line_h;
    (x, y)
}

/// 点击位置换算成缓冲坐标。落在正文外时夹到最近的行与列。
pub fn pos_at(layout: &Layout, buffer: &Buffer, x: f32, y: f32) -> Pos {
    if layout.line_h <= 0.0 {
        return Pos::new(0, 0);
    }
    let row = ((y - layout.text_area.y) / layout.line_h).floor();
    let row = row.max(0.0) as usize;
    let line =
        (buffer.scroll_line + row).min(buffer.line_count().saturating_sub(1));
    let col =
        ((x - layout.text_area.x) / layout.advance).round().max(0.0) as usize;
    let col = col.min(buffer.line_len(line));
    Pos::new(line, col)
}

/// 行号栏位数：按总行数的十进制长度，至少 3 位，避免行数增长时左右跳动。
pub fn gutter_digits(buffer: &Buffer) -> usize {
    buffer.line_count().to_string().len().max(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(rows: usize) -> Layout {
        let line_h = 14.0 * LINE_HEIGHT;
        let body_h = rows as f32 * line_h + 0.5;
        compute(900.0, TOOLBAR_H + body_h + STATUS_H, 3, 14.0, 8.0)
    }

    #[test]
    fn regions_stack_without_overlap() {
        let layout = layout(10);
        assert_eq!(layout.toolbar.y, 0.0);
        assert_eq!(layout.gutter.y, TOOLBAR_H);
        assert_eq!(layout.gutter.bottom(), layout.status.y);
        assert!(layout.text_area.x > layout.gutter.right());
    }

    #[test]
    fn toolbar_is_the_drag_handle() {
        let layout = layout(10);
        // 工具栏空白处可以拖动窗口。
        assert!(title_at(&layout, 20.0, layout.toolbar.center_y()));
        // 关闭按钮上不能拖动，否则点关闭会变成拖窗口。
        let close = layout.close;
        assert!(!title_at(&layout, close.center_x(), close.center_y()));
        // 正文不是拖动区。
        assert!(!title_at(
            &layout,
            layout.text_area.center_x(),
            layout.text_area.center_y()
        ));
    }

    #[test]
    fn rows_and_cols_follow_font_metrics() {
        let layout = layout(10);
        assert_eq!(layout.rows, 10);
        assert!(layout.cols > 50);
    }

    #[test]
    fn cursor_pixel_matches_click_round_trip() {
        let layout = layout(10);
        let mut buffer = Buffer::from_text("abc\ndef");
        buffer.set_cursor(Pos::new(1, 2), false);
        let (x, y) = cursor_pixel(&layout, &buffer);
        let pos = pos_at(&layout, &buffer, x + 1.0, y + layout.line_h * 0.5);
        assert_eq!(pos, Pos::new(1, 2));
    }

    #[test]
    fn click_past_end_clamps_to_last_line() {
        let layout = layout(10);
        let buffer = Buffer::from_text("a\nb");
        let pos = pos_at(&layout, &buffer, 5000.0, 5000.0);
        assert_eq!(pos.line, 1);
        assert_eq!(pos.col, 1);
    }

    #[test]
    fn gutter_grows_with_line_count() {
        let small = Buffer::from_text("a");
        assert_eq!(gutter_digits(&small), 3);
        let mut big = Buffer::from_text("a");
        big.lines = (0..12345).map(|n| n.to_string()).collect();
        assert_eq!(gutter_digits(&big), 5);
    }
}
