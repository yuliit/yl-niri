//! 面板几何：把「视图 + 内容条数」算成一组矩形。
//!
//! 面板是居中浮层，宽度固定，高度随视图变化；表面尺寸变化时必须重建
//! layer（合成器不会自动改已提交表面的尺寸），所以这里把高度算成整数，
//! 上层可以直接拿去比对。

use yl_core::civil::{YearMonth, WEEKDAYS};
use yl_ui::geom::Rect;

use crate::view::{Panel, View};

/// 面板宽度。
pub const WIDTH: u32 = 620;
/// 面板四周留给投影的透明边距。
///
/// 面板是居中浮层，没有投影就会「贴」在背景上；投影要画在面板轮廓之外，
/// 所以表面尺寸比面板本体大出两圈边距。
pub const SHADOW: f32 = 12.0;
/// 外内边距。
pub const PAD: f32 = 18.0;
/// 搜索框高度。
pub const SEARCH_H: f32 = 48.0;
/// 结果行高度。
pub const ROW_H: f32 = 46.0;
/// 最多显示多少条结果。
pub const VISIBLE_ROWS: usize = 7;
/// 底部提示条高度。
pub const FOOTER_H: f32 = 28.0;
/// 搜索框与列表之间的间距。
pub const GAP: f32 = 10.0;
/// 快捷设置磁贴高度。
pub const TILE_H: f32 = 92.0;
/// 快捷设置列数。
pub const TILE_COLS: usize = 3;
/// 日历表头高度。
pub const CAL_HEAD_H: f32 = 44.0;
/// 星期标题行高度。
pub const CAL_WEEK_H: f32 = 26.0;
/// 日历单元格高度。
pub const CAL_CELL_H: f32 = 38.0;
/// 日历固定显示 6 行，避免翻月时高度跳动。
pub const CAL_ROWS: usize = 6;

/// 内容区左上角在表面里的位置：投影边距 + 外内边距。
pub const ORIGIN: f32 = SHADOW + PAD;
/// 内容区宽度。
pub const INNER: f32 = (WIDTH as f32) - PAD * 2.0;

/// 搜索框。
pub const fn search_rect() -> Rect {
    Rect::new(ORIGIN, ORIGIN, INNER, SEARCH_H)
}

/// 表面宽度：面板本体 + 两侧投影边距。
pub const fn surface_width() -> u32 {
    WIDTH + (SHADOW * 2.0) as u32
}

/// 面板总高度（取整后给 layer 用）。
///
/// 列表类视图（启动器 / 剪贴板）的高度按「最多可见条数」算成常量，这样
/// 打字导致结果条数变化时表面尺寸不变，不必每敲一个键就重建 layer。
pub fn height(panel: &Panel) -> u32 {
    let content = match panel.view {
        View::Launcher | View::Clipboard => list_height(),
        View::Calendar => cal_height(),
        View::Quick => quick_height(),
    };
    (SHADOW * 2.0 + PAD * 2.0 + content).ceil() as u32
}

fn list_height() -> f32 {
    SEARCH_H + GAP + VISIBLE_ROWS as f32 * ROW_H + FOOTER_H
}

fn cal_height() -> f32 {
    CAL_HEAD_H + CAL_WEEK_H + CAL_ROWS as f32 * CAL_CELL_H
}

fn quick_height() -> f32 {
    let rows = 2.0;
    rows * TILE_H + (rows - 1.0) * GAP
}

/// 结果行的矩形，按可见条数截断。
pub fn result_rows(count: usize) -> Vec<Rect> {
    let shown = count.min(VISIBLE_ROWS);
    let top = ORIGIN + SEARCH_H + GAP;
    (0..shown)
        .map(|index| Rect::new(ORIGIN, top + index as f32 * ROW_H, INNER, ROW_H))
        .collect()
}

/// 底部提示条，固定在面板底端。
pub fn footer_rect() -> Rect {
    let h = list_height();
    Rect::new(ORIGIN, ORIGIN + h - FOOTER_H, INNER, FOOTER_H)
}

/// 快捷设置磁贴。
pub fn tiles() -> Vec<Rect> {
    let tile_w = (INNER - (TILE_COLS as f32 - 1.0) * GAP) / TILE_COLS as f32;
    let top = ORIGIN;
    let mut out = Vec::with_capacity(TILE_COLS * 2);
    for row in 0..2 {
        for col in 0..TILE_COLS {
            out.push(Rect::new(
                ORIGIN + col as f32 * (tile_w + GAP),
                top + row as f32 * (TILE_H + GAP),
                tile_w,
                TILE_H,
            ));
        }
    }
    out
}

/// 日历标题区（含左右翻页按钮）。
pub fn cal_head() -> Rect {
    Rect::new(ORIGIN, ORIGIN, INNER, CAL_HEAD_H)
}

/// 翻页按钮：标题区右端的两个小方块。
pub fn cal_buttons() -> (Rect, Rect) {
    let head = cal_head();
    let size = 32.0;
    let prev = Rect::new(head.right() - size * 2.0 - GAP, head.y + 6.0, size, size);
    let next = Rect::new(head.right() - size, head.y + 6.0, size, size);
    (prev, next)
}

/// 星期标题行的七个单元。
pub fn cal_weekdays() -> Vec<(Rect, &'static str)> {
    let cell = INNER / 7.0;
    let top = ORIGIN + CAL_HEAD_H;
    WEEKDAYS
        .iter()
        .enumerate()
        .map(|(index, name)| {
            (
                Rect::new(ORIGIN + index as f32 * cell, top, cell, CAL_WEEK_H),
                *name,
            )
        })
        .collect()
}

/// 日历格子：`None` 表示该格为空（月初/月末留白）。
///
/// 返回 `(矩形, 日号)`，日号从 1 起。
pub fn cal_cells(month: YearMonth) -> Vec<(Rect, u32)> {
    let cell_w = INNER / 7.0;
    let top = ORIGIN + CAL_HEAD_H + CAL_WEEK_H;
    let first = month.first_weekday() as usize;
    let days = month.days();
    let mut out = Vec::with_capacity(CAL_ROWS * 7);
    for index in 0..CAL_ROWS * 7 {
        let row = index / 7;
        let col = index % 7;
        let rect = Rect::new(
            ORIGIN + col as f32 * cell_w,
            top + row as f32 * CAL_CELL_H,
            cell_w,
            CAL_CELL_H,
        );
        if index < first || index >= first + days as usize {
            continue;
        }
        out.push((rect, (index - first + 1) as u32));
    }
    out
}

/// 结果行内容区里图标方块的位置（内容区由控件层的左右内边距给出）。
pub fn row_icon(content: Rect) -> Rect {
    let size = 26.0;
    Rect::new(content.x, content.center_y() - size * 0.5, size, size)
}

/// 结果行内容区里文字起始的横坐标。
pub fn row_text_x(content: Rect) -> f32 {
    row_icon(content).right() + 12.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_height_is_constant() {
        // 结果条数变化不应该改变面板高度，否则每敲一个键都要重建 layer
        let mut panel = Panel::new(0);
        panel.show(View::Launcher);
        let empty = height(&panel);
        panel.hits = crate::view::filter(&[], "");
        assert_eq!(height(&panel), empty);
    }

    #[test]
    fn clipboard_uses_the_same_list_height() {
        let mut panel = Panel::new(0);
        panel.show(View::Launcher);
        let launcher = height(&panel);
        panel.show(View::Clipboard);
        assert_eq!(height(&panel), launcher);
        panel.clipboard.set_entries(vec!["a".into(); 50]);
        assert_eq!(height(&panel), launcher);
    }

    #[test]
    fn visible_rows_are_capped() {
        let rows = result_rows(20);
        assert_eq!(rows.len(), VISIBLE_ROWS);
    }

    #[test]
    fn rows_do_not_overlap() {
        let rows = result_rows(5);
        for pair in rows.windows(2) {
            assert!((pair[1].y - (pair[0].y + pair[0].h)).abs() < 0.01);
        }
    }

    #[test]
    fn tiles_fit_inside_panel() {
        for tile in tiles() {
            assert!(tile.x >= ORIGIN - 0.01);
            assert!(tile.right() <= SHADOW + WIDTH as f32 - PAD + 0.01);
        }
    }

    #[test]
    fn calendar_grid_has_days_and_blank_cells() {
        let month = YearMonth::new(2026, 12);
        let cells = cal_cells(month);
        assert_eq!(cells.len(), 31);
        // 2026-12-01 是周二，所以第一个格子落在第 2 列
        assert_eq!(cells[0].1, 1);
        let first = &cells[0].0;
        let weekdays = cal_weekdays();
        assert!((first.x - weekdays[1].0.x).abs() < 0.01);
    }

    #[test]
    fn calendar_height_is_fixed() {
        let mut panel = Panel::new(0);
        panel.show(View::Calendar);
        let jan = cal_height();
        panel.month = YearMonth::new(2026, 2);
        assert_eq!(cal_height(), jan);
    }

    #[test]
    fn height_is_view_dependent() {
        let mut panel = Panel::new(0);
        panel.show(View::Quick);
        let quick = height(&panel);
        panel.show(View::Calendar);
        let calendar = height(&panel);
        assert_ne!(quick, calendar);
        assert!(quick > 0 && calendar > 0);
    }
}