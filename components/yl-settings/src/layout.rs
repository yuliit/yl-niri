//! 设置窗口的几何切分：页头、导航栏、行列表。
//!
//! 与文件管理器一致，绘制与命中测试共用同一份计算，因此点到的行永远等于
//! 画出来的行。

use yl_ui::{Rect, Spacing};

/// 页头高度，放页面标题与「已保存」提示。
pub const HEADER_H: f32 = 64.0;
/// 导航栏宽度。
pub const SIDEBAR_W: f32 = 216.0;
/// 一行设置的高度。
pub const ROW_H: f32 = 72.0;
/// 通用内边距，取自统一间距刻度。
pub const PAD: f32 = Spacing::standard().pad();
/// 元素间距。
pub const GAP: f32 = Spacing::standard().gap();
/// 控件区宽度：开关、滑块、多选共用同一列宽，视觉上对齐。
pub const CONTROL_W: f32 = 220.0;
/// 导航项高度与间距。页数多到一列放不下时靠滚动，而不是压缩行高。
pub const NAV_ITEM_H: f32 = 44.0;
pub const NAV_ITEM_GAP: f32 = 4.0;
/// 应用页「卸载」按钮宽度。
pub const APP_ACTION_W: f32 = 96.0;
/// 底部状态栏高度。
pub const FOOTER_H: f32 = 32.0;

/// 画廊列数。
pub const TILE_COLS: usize = 3;
/// 磁贴最大宽度，窗口更宽时网格整体居中而不是继续拉长。
pub const TILE_W_MAX: f32 = 168.0;
/// 磁贴高度范围（按 16:9 推出来，再夹到这两端）。
pub const TILE_H_MIN: f32 = 62.0;
pub const TILE_H_MAX: f32 = 94.0;
/// 磁贴间距。
pub const TILE_GAP: f32 = Spacing::standard().xs;
/// 画廊标题行高度。
pub const GALLERY_LABEL_H: f32 = 26.0;
/// 画廊与下方行列表之间的留白。
pub const GALLERY_BOTTOM: f32 = Spacing::standard().md;

/// 图片选择弹窗：最多同时显示几行、每行高度与固定部件高度。
pub const PICKER_ROWS: usize = 6;
pub const PICKER_ROW_H: f32 = 44.0;
pub const PICKER_W: f32 = 520.0;
pub const PICKER_TITLE_H: f32 = 44.0;
pub const PICKER_FOOTER_H: f32 = 52.0;

/// 壁纸画廊的几何：磁贴尺寸与整块网格的外接矩形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gallery {
    pub tiles: usize,
    pub tile_w: f32,
    pub tile_h: f32,
    /// 所有磁贴的外接矩形，已水平居中。
    pub grid: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub header: Rect,
    /// 页头右上角的关闭按钮。
    pub close: Rect,
    /// 导航栏。侧栏在右时它的 x 靠右。
    pub sidebar: Rect,
    pub content: Rect,
    pub footer: Rect,
    /// 壁纸页的画廊；其它页为 `None`。
    pub gallery: Option<Gallery>,
}

/// 关闭按钮的边长。
pub const CLOSE_SIZE: f32 = 32.0;

/// `tiles` 是画廊要显示的磁贴数，0 表示当前页没有画廊。
pub fn compute(
    width: f32,
    height: f32,
    sidebar_right: bool,
    tiles: usize,
) -> Layout {
    let header = Rect::new(0.0, 0.0, width, HEADER_H);
    let close = Rect::new(
        (width - PAD - CLOSE_SIZE).max(0.0),
        (HEADER_H - CLOSE_SIZE) * 0.5,
        CLOSE_SIZE,
        CLOSE_SIZE,
    );
    let footer_h = FOOTER_H.min(height);
    let footer = Rect::new(0.0, height - footer_h, width, footer_h);
    let body_h = (footer.y - HEADER_H).max(0.0);
    let body = Rect::new(0.0, HEADER_H, width, body_h);

    let (sidebar, content) = if width > SIDEBAR_W + 360.0 {
        if sidebar_right {
            let (side, rest) = body.split_right(SIDEBAR_W);
            (side, rest)
        } else {
            let (side, rest) = body.split_left(SIDEBAR_W);
            (side, rest)
        }
    } else {
        (Rect::new(0.0, HEADER_H, 0.0, 0.0), body)
    };

    Layout {
        header,
        close,
        sidebar,
        content,
        footer,
        gallery: gallery_of(content, tiles),
    }
}

fn gallery_of(content: Rect, tiles: usize) -> Option<Gallery> {
    if tiles == 0 || content.w <= PAD * 2.0 || content.h <= PAD {
        return None;
    }
    let avail = (content.w - PAD * 2.0).max(0.0);
    let gaps = TILE_GAP * (TILE_COLS - 1) as f32;
    let tile_w = ((avail - gaps) / TILE_COLS as f32).min(TILE_W_MAX);
    if tile_w <= 0.0 {
        return None;
    }
    let tile_h = (tile_w * 0.56).clamp(TILE_H_MIN, TILE_H_MAX).min(tile_w);
    let rows = tiles.div_ceil(TILE_COLS);
    let grid_w = tile_w * TILE_COLS as f32 + gaps;
    let grid_h = tile_h * rows as f32 + TILE_GAP * (rows - 1) as f32;
    let grid = Rect::new(
        content.x + (content.w - grid_w) * 0.5,
        content.y + PAD + GALLERY_LABEL_H,
        grid_w,
        grid_h,
    );
    Some(Gallery {
        tiles,
        tile_w,
        tile_h,
        grid,
    })
}

/// 画廊标题（“内置壁纸”）的位置。
pub fn gallery_label_rect(layout: &Layout) -> Option<Rect> {
    layout.gallery.map(|_| {
        Rect::new(
            layout.content.x + PAD,
            layout.content.y + PAD,
            (layout.content.w - PAD * 2.0).max(0.0),
            GALLERY_LABEL_H,
        )
    })
}

/// 第 `index` 个磁贴的矩形。
pub fn tile_rect(layout: &Layout, index: usize) -> Option<Rect> {
    let gallery = layout.gallery?;
    if index >= gallery.tiles {
        return None;
    }
    let col = index % TILE_COLS;
    let row = index / TILE_COLS;
    Some(Rect::new(
        gallery.grid.x + col as f32 * (gallery.tile_w + TILE_GAP),
        gallery.grid.y + row as f32 * (gallery.tile_h + TILE_GAP),
        gallery.tile_w,
        gallery.tile_h,
    ))
}

/// 行列表的起点：壁纸页要给画廊让出高度。
pub fn rows_top(layout: &Layout) -> f32 {
    let extra = match layout.gallery {
        Some(gallery) => GALLERY_LABEL_H + gallery.grid.h + GALLERY_BOTTOM,
        None => 0.0,
    };
    layout.content.y + PAD + extra
}

/// 导航栏每一项的矩形。
pub fn nav_rects(layout: &Layout, count: usize, scroll: f32) -> Vec<Rect> {
    let offset = scroll.clamp(0.0, nav_max_scroll(layout, count));
    let mut rects = Vec::with_capacity(count);
    let mut y = layout.sidebar.y + PAD - offset;
    for _ in 0..count {
        rects.push(Rect::new(
            layout.sidebar.x + GAP,
            y,
            (layout.sidebar.w - GAP * 2.0).max(0.0),
            NAV_ITEM_H,
        ));
        y += NAV_ITEM_H + NAV_ITEM_GAP;
    }
    rects
}

/// 导航栏能滚动的最大距离（像素）。一列放得下时返回 0。
pub fn nav_max_scroll(layout: &Layout, count: usize) -> f32 {
    if layout.sidebar.h <= 0.0 {
        return 0.0;
    }
    let total = count as f32 * (NAV_ITEM_H + NAV_ITEM_GAP) - NAV_ITEM_GAP;
    (total + PAD * 2.0 - layout.sidebar.h).max(0.0)
}

/// 让第 `index` 页完整落在可视范围内，返回需要的滚动位置。
pub fn nav_scroll_for(layout: &Layout, count: usize, index: usize) -> f32 {
    let max = nav_max_scroll(layout, count);
    let top = index as f32 * (NAV_ITEM_H + NAV_ITEM_GAP);
    let bottom = top + NAV_ITEM_H;
    let view = (layout.sidebar.h - PAD * 2.0).max(0.0);
    if bottom > view {
        (bottom - view).min(max)
    } else {
        0.0
    }
}

/// 内容区能完整显示多少行。
pub fn visible_rows(layout: &Layout) -> usize {
    if layout.content.h <= 0.0 {
        return 0;
    }
    let space = layout.content.bottom() - rows_top(layout);
    (space / ROW_H).floor().max(0.0) as usize
}

pub fn row_rect(layout: &Layout, index: usize, scroll: f32) -> Rect {
    let y = rows_top(layout) + index as f32 * ROW_H - scroll * ROW_H;
    Rect::new(
        layout.content.x + PAD,
        y,
        (layout.content.w - PAD * 2.0).max(0.0),
        ROW_H,
    )
}

/// 行内控件区：右侧固定宽度、垂直居中。
pub fn control_rect(row: Rect) -> Rect {
    let width = CONTROL_W.min((row.w * 0.5).max(80.0));
    Rect::new(
        row.right() - width - 8.0,
        row.center_y() - 20.0,
        width,
        40.0,
    )
}

/// 滑块可点击的轨道区域（比控件区略窄，留出数值文字）。
pub fn slider_track(control: Rect) -> Rect {
    Rect::new(control.x, control.center_y() - 16.0, control.w, 32.0)
}

/// 应用页每行右侧的「卸载」按钮。
///
/// 放在控件列的最右侧，与配置行的控件列对齐，扫一眼就能看出哪些行能卸载。
pub fn app_action_rect(row: Rect) -> Rect {
    let control = control_rect(row);
    let width = APP_ACTION_W.min(control.w);
    Rect::new(
        control.right() - width,
        control.center_y() - 16.0,
        width,
        32.0,
    )
}

/// 多选行展开的下拉菜单几何。
///
/// 菜单贴着控件右对齐展开：控件本身占一列，右对齐后菜单不会压到行标题；
/// 下方空间不够时翻到控件上方，始终整个落在内容区内。
#[derive(Clone, Debug, PartialEq)]
pub struct MenuGeom {
    pub panel: Rect,
    /// 每个选项一行，顺序与 `Kind::Choice` 的 options 一致。
    pub rows: Vec<Rect>,
}

/// 菜单内边距与行高。行高比设置行矮，菜单才显得紧凑。
pub const MENU_PAD: f32 = 6.0;
pub const MENU_ROW_H: f32 = 34.0;
/// 菜单最小宽度：中文选项三五个字，再窄就要省略号了。
pub const MENU_W_MIN: f32 = 168.0;

/// `anchor` 是展开菜单的控件区，`entries` 是选项数。
pub fn menu(anchor: Rect, entries: usize, window: Rect) -> MenuGeom {
    let w = anchor.w.max(MENU_W_MIN).min(window.w.max(MENU_W_MIN));
    let h = entries as f32 * MENU_ROW_H + MENU_PAD * 2.0;
    let x = (anchor.right() - w)
        .clamp(window.x, (window.right() - w).max(window.x));
    let below = anchor.bottom() + 4.0;
    let y = if below + h <= window.bottom() {
        below
    } else {
        (anchor.y - 4.0 - h).max(window.y)
    };
    let panel = Rect::new(x, y, w, h);
    let rows = (0..entries)
        .map(|index| {
            Rect::new(
                panel.x + MENU_PAD,
                panel.y + MENU_PAD + index as f32 * MENU_ROW_H,
                (panel.w - MENU_PAD * 2.0).max(0.0),
                MENU_ROW_H,
            )
        })
        .collect();
    MenuGeom { panel, rows }
}

/// 图片选择弹窗的几何。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickerGeom {
    pub panel: Rect,
    /// 文件列表区域。
    pub list: Rect,
    /// 「取消」按钮。
    pub close: Rect,
    /// 「上级目录」按钮：逐层往上浏览，直到能选电脑上任意位置的图。
    pub up: Rect,
}

/// `entries` 是待显示的文件数，弹窗按它收缩到最多 [`PICKER_ROWS`] 行。
pub fn picker(layout: &Layout, entries: usize) -> PickerGeom {
    let window = Rect::new(
        layout.header.x,
        layout.header.y,
        layout.header.w,
        (layout.footer.bottom() - layout.header.y).max(0.0),
    );
    let rows = entries.clamp(1, PICKER_ROWS);
    let w = PICKER_W.min((window.w - 48.0).max(240.0));
    let h = (PICKER_TITLE_H + rows as f32 * PICKER_ROW_H + PICKER_FOOTER_H)
        .min((window.h - 32.0).max(160.0));
    let panel = Rect::new(
        window.center_x() - w * 0.5,
        window.center_y() - h * 0.5,
        w,
        h,
    );
    let list_h = (panel.h - PICKER_TITLE_H - PICKER_FOOTER_H).max(0.0);
    let list = Rect::new(
        panel.x + 12.0,
        panel.y + PICKER_TITLE_H,
        (panel.w - 24.0).max(0.0),
        list_h,
    );
    let close = Rect::new(
        panel.x + 16.0,
        panel.bottom() - PICKER_FOOTER_H + 8.0,
        96.0,
        36.0,
    );
    let up = Rect::new(close.right() + 8.0, close.y, 96.0, close.h);
    PickerGeom {
        panel,
        list,
        close,
        up,
    }
}

pub fn picker_row(geom: &PickerGeom, index: usize, scroll: f32) -> Rect {
    Rect::new(
        geom.list.x,
        geom.list.y + index as f32 * PICKER_ROW_H - scroll * PICKER_ROW_H,
        geom.list.w,
        PICKER_ROW_H,
    )
}

/// 弹窗一次能显示多少行。
pub fn picker_visible(geom: &PickerGeom) -> usize {
    (geom.list.h / PICKER_ROW_H).floor().max(0.0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_side_switches() {
        let left = compute(1000.0, 700.0, false, 0);
        let right = compute(1000.0, 700.0, true, 0);
        assert_eq!(left.sidebar.x, 0.0);
        assert_eq!(left.content.x, SIDEBAR_W);
        assert_eq!(right.sidebar.right(), 1000.0);
        assert_eq!(right.content.x, 0.0);
        assert_eq!(right.content.right(), 1000.0 - SIDEBAR_W);
    }

    #[test]
    fn nav_scrolls_when_pages_overflow_one_column() {
        let layout = compute(940.0, 660.0, false, 0);
        // 默认高度放不下 15 个页面，必须留出可滚动余量。
        assert!(nav_max_scroll(&layout, 15) > 0.0);
        let top = nav_rects(&layout, 15, 0.0);
        let scrolled = nav_rects(&layout, 15, 64.0);
        assert_eq!(top.len(), 15);
        assert_eq!(scrolled[0].y, top[0].y - 64.0);
        // 滚到底时最后一项必须完整落在侧栏里。
        let bottom = nav_rects(&layout, 15, nav_max_scroll(&layout, 15));
        assert!(bottom[14].bottom() <= layout.sidebar.bottom() + 0.01);
        // 滚过头会被夹住，不会把整列滚出可视区。
        assert_eq!(
            nav_rects(&layout, 15, 9999.0),
            nav_rects(&layout, 15, nav_max_scroll(&layout, 15))
        );
    }

    #[test]
    fn nav_scroll_for_brings_a_page_into_view() {
        let layout = compute(940.0, 660.0, false, 0);
        let view = layout.sidebar.h - PAD * 2.0;
        assert_eq!(nav_scroll_for(&layout, 15, 0), 0.0);
        let last = nav_scroll_for(&layout, 15, 14);
        assert!(last > 0.0);
        let rect = nav_rects(&layout, 15, last)[14];
        assert!(rect.y >= layout.sidebar.y + PAD - 0.01);
        assert!(rect.bottom() <= layout.sidebar.y + PAD + view + 0.01);
        // 一列放得下时不需要滚动。
        assert_eq!(nav_scroll_for(&layout, 6, 5), 0.0);
    }

    #[test]
    fn narrow_window_hides_sidebar() {
        let layout = compute(560.0, 500.0, false, 0);
        assert_eq!(layout.sidebar.w, 0.0);
        assert_eq!(layout.content.w, 560.0);
    }

    #[test]
    fn rows_and_controls_line_up() {
        let layout = compute(1000.0, 700.0, false, 0);
        let first = row_rect(&layout, 0, 0.0);
        let second = row_rect(&layout, 1, 0.0);
        assert_eq!(second.y - first.y, ROW_H);
        let control = control_rect(first);
        assert_eq!(control.right(), first.right() - 8.0);
        assert!(control.w <= CONTROL_W);
        let scrolled = row_rect(&layout, 2, 1.0);
        assert_eq!(scrolled.y, first.y + ROW_H);
        assert!(visible_rows(&layout) >= 5);
    }

    #[test]
    fn gallery_pushes_rows_down() {
        let plain = compute(1000.0, 700.0, false, 0);
        let gallery = compute(1000.0, 700.0, false, 6);
        assert!(plain.gallery.is_none());
        let g = gallery.gallery.unwrap();
        assert_eq!(g.tiles, 6);
        assert!(g.tile_w <= TILE_W_MAX && g.tile_h <= g.tile_w);
        let first = row_rect(&gallery, 0, 0.0);
        assert!(first.y >= g.grid.bottom());
        assert!(visible_rows(&gallery) >= 2);
        // 磁贴互不重叠，且都落在网格内。
        for index in 0..6 {
            let rect = tile_rect(&gallery, index).unwrap();
            assert!(g.grid.contains(rect.x, rect.y));
            assert!(g.grid.contains(rect.right() - 0.5, rect.bottom() - 0.5));
        }
        assert!(tile_rect(&gallery, 6).is_none());
    }

    #[test]
    fn close_button_sits_in_header_corner() {
        let layout = compute(1000.0, 700.0, false, 0);
        assert!(layout.header.contains(layout.close.x, layout.close.y));
        assert!(layout
            .header
            .contains(layout.close.right() - 0.5, layout.close.bottom() - 0.5));
        assert_eq!(layout.close.right(), 1000.0 - PAD);
        assert_eq!(layout.close.w, CLOSE_SIZE);
        // 页头标题要给关闭按钮让位，不能被压在下面。
        assert!(layout.close.x > layout.content.x);
    }

    #[test]
    fn app_action_button_stays_inside_control_column() {
        let layout = compute(1000.0, 700.0, false, 0);
        let row = row_rect(&layout, 0, 0.0);
        let control = control_rect(row);
        let action = app_action_rect(row);
        assert_eq!(action.right(), control.right());
        assert!(action.w <= control.w);
        assert!(row.contains(action.center_x(), action.center_y()));
    }

    #[test]
    fn menu_flips_above_when_no_room_below() {
        let window = Rect::new(0.0, 100.0, 800.0, 400.0);
        let low = Rect::new(600.0, 460.0, 180.0, 40.0);
        let geom = menu(low, 3, window);
        assert!(geom.panel.bottom() <= window.bottom());
        assert!(geom.panel.y < low.y);
        assert_eq!(geom.rows.len(), 3);
        let high = Rect::new(600.0, 120.0, 180.0, 40.0);
        let geom = menu(high, 3, window);
        assert!(geom.panel.y >= high.bottom());
    }

    #[test]
    fn picker_shrinks_to_entries() {
        let layout = compute(1000.0, 700.0, false, 6);
        let few = picker(&layout, 2);
        let many = picker(&layout, 20);
        assert!(few.panel.h < many.panel.h);
        assert!(many.panel.h <= 700.0);
        assert_eq!(picker_visible(&many), PICKER_ROWS);
        assert!(many.close.bottom() <= many.panel.bottom());
        let first = picker_row(&many, 0, 0.0);
        let second = picker_row(&many, 1, 0.0);
        assert_eq!(second.y - first.y, PICKER_ROW_H);
    }
}
