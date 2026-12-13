//! 布局计算：把窗口尺寸翻译成工具栏、侧栏、内容区与状态栏的矩形。
//!
//! 布局与命中测试共用同一份计算，因此「看到的行」和「点到的行」永远不会错位。
//! 这里全部是纯函数，给定宽高就能断言，不需要建窗口。

use std::path::{Path, PathBuf};

use yl_ui::Rect;

/// 工具栏高度。
pub const TOOLBAR_H: f32 = 56.0;
/// 侧栏宽度。
pub const SIDEBAR_W: f32 = 200.0;
/// 状态栏高度。
pub const STATUS_H: f32 = 26.0;
/// 列表行高。
pub const ROW_H: f32 = 42.0;
/// 网格单元格尺寸。
pub const CELL_W: f32 = 112.0;
pub const CELL_H: f32 = 104.0;
/// 通用内边距。
pub const PAD: f32 = 12.0;
/// 元素间距。
pub const GAP: f32 = 8.0;
/// 关闭按钮边长。
pub const CLOSE_SIZE: f32 = 32.0;
/// 关闭按钮外扩命中区。
pub const CLOSE_HIT: f32 = 44.0;

/// 一屏的矩形切分。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub toolbar: Rect,
    /// 返回、前进、上一级三个工具按钮。
    pub back: Rect,
    pub forward: Rect,
    pub up: Rect,
    /// 右上角关闭按钮。
    pub close: Rect,
    /// 搜索框。
    pub search: Rect,
    /// 侧栏；侧栏关闭时宽高为 0。
    pub sidebar: Rect,
    /// 条目区。
    pub content: Rect,
    pub status: Rect,
}

pub fn compute(width: f32, height: f32, sidebar: bool) -> Layout {
    let toolbar = Rect::new(0.0, 0.0, width, TOOLBAR_H);
    let status_h = STATUS_H.min(height);
    let status = Rect::new(0.0, height - status_h, width, status_h);
    let body_h = (status.y - TOOLBAR_H).max(0.0);
    let body = Rect::new(0.0, TOOLBAR_H, width, body_h);

    let (sidebar_rect, content) = if sidebar && width > SIDEBAR_W + 320.0 {
        let (side, rest) = body.split_left(SIDEBAR_W);
        (side, rest)
    } else {
        (Rect::new(0.0, TOOLBAR_H, 0.0, 0.0), body)
    };

    let button = 36.0;
    let cy = TOOLBAR_H * 0.5;
    let back = Rect::new(PAD, cy - button * 0.5, button, button);
    let forward = Rect::new(back.right() + GAP, back.y, button, button);
    let up = Rect::new(forward.right() + GAP, back.y, button, button);
    let search_x = up.right() + GAP * 2.0;
    let search_w = (width - search_x - PAD - 120.0).max(80.0);
    let search = Rect::new(search_x, cy - 18.0, search_w, 36.0);
    let close = Rect::new(
        (width - PAD - CLOSE_SIZE).max(0.0),
        (cy - CLOSE_SIZE * 0.5).max(0.0),
        CLOSE_SIZE,
        CLOSE_SIZE,
    );

    Layout {
        toolbar,
        back,
        forward,
        up,
        close,
        search,
        sidebar: sidebar_rect,
        content,
        status,
    }
}

/// 命中右上角关闭按钮（含外扩命中区）。
pub fn close_at(layout: &Layout, x: f32, y: f32) -> bool {
    let grow = ((CLOSE_HIT - layout.close.w) * 0.5).max(0.0);
    layout.close.expand(grow).contains(x, y)
}

/// 侧栏里的一个位置。
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub label: &'static str,
    pub path: PathBuf,
}

/// 常用位置。只保留真实存在的目录，避免点进去就报错。
pub fn places(home: &Path) -> Vec<Place> {
    let mut list = Vec::new();
    let candidates: [(&'static str, PathBuf); 8] = [
        ("主目录", home.to_path_buf()),
        ("文档", home.join("Documents")),
        ("下载", home.join("Downloads")),
        ("图片", home.join("Pictures")),
        ("音乐", home.join("Music")),
        ("视频", home.join("Videos")),
        ("桌面", home.join("Desktop")),
        ("根目录", PathBuf::from("/")),
    ];
    for (label, path) in candidates {
        if path.exists() {
            list.push(Place { label, path });
        }
    }
    list
}

/// 侧栏每个位置对应的矩形。
pub fn place_rects(layout: &Layout, count: usize) -> Vec<Rect> {
    let mut rects = Vec::with_capacity(count);
    let mut y = layout.sidebar.y + PAD;
    for _ in 0..count {
        rects.push(Rect::new(
            layout.sidebar.x + GAP,
            y,
            (layout.sidebar.w - GAP * 2.0).max(0.0),
            38.0,
        ));
        y += 38.0 + 4.0;
    }
    rects
}

/// 内容区能完整显示多少行。
pub fn visible_rows(layout: &Layout) -> usize {
    if layout.content.h <= 0.0 {
        return 0;
    }
    ((layout.content.h - PAD) / ROW_H).floor().max(0.0) as usize
}

/// 第 `index` 行（从列表顶部数）的矩形。
pub fn row_rect(layout: &Layout, index: usize, scroll: f32) -> Rect {
    let y = layout.content.y + PAD + index as f32 * ROW_H - scroll * ROW_H;
    Rect::new(
        layout.content.x + PAD,
        y,
        (layout.content.w - PAD * 2.0).max(0.0),
        ROW_H,
    )
}

/// 网格模式一行的列数。
pub fn grid_columns(layout: &Layout) -> usize {
    if layout.content.w <= 0.0 {
        return 1;
    }
    ((layout.content.w - PAD) / CELL_W).floor().max(1.0) as usize
}

/// 网格模式第 `index` 个单元格的矩形。
pub fn cell_rect(layout: &Layout, index: usize, scroll: f32, columns: usize) -> Rect {
    let columns = columns.max(1);
    let row = index / columns;
    let column = index % columns;
    let y = layout.content.y + PAD + row as f32 * CELL_H - scroll * CELL_H;
    let x = layout.content.x + PAD + column as f32 * CELL_W;
    Rect::new(x, y, CELL_W - GAP, CELL_H - GAP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_regions_do_not_overlap() {
        let layout = compute(1000.0, 640.0, true);
        assert_eq!(layout.toolbar.bottom(), TOOLBAR_H);
        assert_eq!(layout.status.bottom(), 640.0);
        assert!(layout.content.y >= layout.toolbar.bottom());
        assert_eq!(layout.sidebar.right(), layout.content.x);
        assert!(layout.search.right() <= 1000.0);
    }

    #[test]
    fn close_button_sits_in_the_toolbar() {
        let layout = compute(1000.0, 640.0, true);
        let close = layout.close;
        assert!(layout.toolbar.contains(close.center_x(), close.center_y()));
        assert!((close.right() - (1000.0 - PAD)).abs() < 1e-6);
        assert!(close.x > layout.search.right(), "关闭按钮不能压住搜索框");
        let (cx, cy) = close.center();
        assert!(close_at(&layout, cx, cy));
        assert!(!close_at(&layout, layout.toolbar.center_x(), cy));
    }

    #[test]
    fn narrow_window_drops_sidebar() {
        let layout = compute(500.0, 480.0, true);
        assert_eq!(layout.sidebar.w, 0.0);
        assert_eq!(layout.content.x, 0.0);
        assert_eq!(layout.content.w, 500.0);
    }

    #[test]
    fn rows_follow_scroll() {
        let layout = compute(1000.0, 640.0, false);
        let first = row_rect(&layout, 0, 0.0);
        let third = row_rect(&layout, 2, 0.0);
        assert_eq!(third.y - first.y, ROW_H * 2.0);
        let scrolled = row_rect(&layout, 2, 1.0);
        assert_eq!(scrolled.y, third.y - ROW_H);
        assert_eq!(visible_rows(&layout), ((layout.content.h - PAD) / ROW_H) as usize);
    }

    #[test]
    fn grid_wraps_after_columns() {
        let layout = compute(1000.0, 640.0, false);
        let columns = grid_columns(&layout);
        assert!(columns >= 4);
        let a = cell_rect(&layout, 0, 0.0, columns);
        let b = cell_rect(&layout, columns, 0.0, columns);
        assert_eq!(b.y - a.y, CELL_H);
        assert_eq!(b.x, a.x);
    }
}