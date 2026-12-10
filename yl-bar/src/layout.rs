//! 三段式状态栏的几何：左、中、右三块内容矩形，纯计算不碰画布。

use yl_ui::geom::Rect;

/// 岛屿之间的最小间隙。
pub const ISLAND_GAP: f32 = 6.0;

/// 一帧状态栏的布局结果。
///
/// `left` / `center` / `right` 是**内容**矩形，左右已经让出内边距；
/// 岛屿背景由 [`island_rect`] 反推，整条式背景直接用 [`surface`](Self::surface)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarLayout {
    pub surface: Rect,
    pub left: Rect,
    pub center: Rect,
    pub right: Rect,
}

impl BarLayout {
    /// 按内容宽度排布三段：左右贴边、中间居中，中岛不与两侧重叠。
    pub fn compute(
        surface: Rect,
        pad: f32,
        left_w: f32,
        center_w: f32,
        right_w: f32,
    ) -> Self {
        let left = Rect::new(surface.x + pad, surface.y, left_w, surface.h);
        let right = Rect::new(
            surface.right() - pad - right_w,
            surface.y,
            right_w,
            surface.h,
        );
        let center = center_rect(surface, center_w, left.right(), right.x);
        Self {
            surface,
            left,
            center,
            right,
        }
    }
}

/// 内容矩形向左右各扩出一份内边距，得到岛屿背景。
pub fn island_rect(content: Rect, pad: f32) -> Rect {
    Rect::new(content.x - pad, content.y, content.w + pad * 2.0, content.h)
}

/// 中岛尽量居中；空间不够时贴住左岛，保证间隙不被吃掉。
fn center_rect(
    surface: Rect,
    width: f32,
    left_edge: f32,
    right_edge: f32,
) -> Rect {
    let ideal = surface.x + (surface.w - width) * 0.5;
    let min_x = left_edge + ISLAND_GAP;
    let max_x = right_edge - ISLAND_GAP - width;
    let x = match max_x >= min_x {
        true => ideal.clamp(min_x, max_x),
        false => min_x,
    };
    Rect::new(x, surface.y, width, surface.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface() -> Rect {
        Rect::new(0.0, 0.0, 400.0, 32.0)
    }

    #[test]
    fn center_is_centered_when_there_is_room() {
        let layout = BarLayout::compute(surface(), 12.0, 60.0, 50.0, 60.0);
        assert_eq!(layout.center.center_x(), 200.0);
    }

    #[test]
    fn islands_stay_flush_with_edges() {
        let layout = BarLayout::compute(surface(), 12.0, 60.0, 50.0, 60.0);
        assert_eq!(island_rect(layout.left, 12.0).x, 0.0);
        assert_eq!(island_rect(layout.right, 12.0).right(), 400.0);
    }

    #[test]
    fn center_keeps_gap_to_side_islands() {
        let layout = BarLayout::compute(surface(), 12.0, 170.0, 60.0, 60.0);
        assert_eq!(layout.center.x, layout.left.right() + ISLAND_GAP);
        assert!(layout.center.right() <= layout.right.x - ISLAND_GAP);
    }
}
