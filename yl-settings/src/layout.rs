//! 设置窗口的几何切分：页头、导航栏、行列表。
//!
//! 与文件管理器一致，绘制与命中测试共用同一份计算，因此点到的行永远等于
//! 画出来的行。

use yl_ui::Rect;

/// 页头高度，放页面标题与「已保存」提示。
pub const HEADER_H: f32 = 64.0;
/// 导航栏宽度。
pub const SIDEBAR_W: f32 = 216.0;
/// 一行设置的高度。
pub const ROW_H: f32 = 72.0;
/// 通用内边距。
pub const PAD: f32 = 16.0;
/// 元素间距。
pub const GAP: f32 = 10.0;
/// 控件区宽度：开关、滑块、多选共用同一列宽，视觉上对齐。
pub const CONTROL_W: f32 = 220.0;
/// 底部状态栏高度。
pub const FOOTER_H: f32 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub header: Rect,
    /// 导航栏。侧栏在右时它的 x 靠右。
    pub sidebar: Rect,
    pub content: Rect,
    pub footer: Rect,
}

pub fn compute(width: f32, height: f32, sidebar_right: bool) -> Layout {
    let header = Rect::new(0.0, 0.0, width, HEADER_H);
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
        sidebar,
        content,
        footer,
    }
}

/// 导航栏每一项的矩形。
pub fn nav_rects(layout: &Layout, count: usize) -> Vec<Rect> {
    let mut rects = Vec::with_capacity(count);
    let mut y = layout.sidebar.y + PAD;
    for _ in 0..count {
        rects.push(Rect::new(
            layout.sidebar.x + GAP,
            y,
            (layout.sidebar.w - GAP * 2.0).max(0.0),
            44.0,
        ));
        y += 44.0 + 4.0;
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

pub fn row_rect(layout: &Layout, index: usize, scroll: f32) -> Rect {
    let y = layout.content.y + PAD + index as f32 * ROW_H - scroll * ROW_H;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_side_switches() {
        let left = compute(1000.0, 700.0, false);
        let right = compute(1000.0, 700.0, true);
        assert_eq!(left.sidebar.x, 0.0);
        assert_eq!(left.content.x, SIDEBAR_W);
        assert_eq!(right.sidebar.right(), 1000.0);
        assert_eq!(right.content.x, 0.0);
        assert_eq!(right.content.right(), 1000.0 - SIDEBAR_W);
    }

    #[test]
    fn narrow_window_hides_sidebar() {
        let layout = compute(600.0, 500.0, false);
        assert_eq!(layout.sidebar.w, 0.0);
        assert_eq!(layout.content.w, 600.0);
    }

    #[test]
    fn rows_and_controls_line_up() {
        let layout = compute(1000.0, 700.0, false);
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
}