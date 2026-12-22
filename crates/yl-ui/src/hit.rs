//! 命中测试。
//!
//! 与 [`widget`](crate::widget) 配套：控件负责「画」，这里负责「点到哪」。
//! 同样是纯函数、无状态，输入只有几何与坐标，输出是命中结果。
//!
//! 单独成模块的理由是：命中区域的形状必须与绘制形状严格一致。圆角按钮的
//! 四角是透明的，如果命中用矩形判定，用户点在半透明的角上会误触发；
//! 反过来如果各组件各写一套判定，就会出现「视觉上能点、实际点不动」的
//! 诡异手感。两边共用同一份几何函数，就不会对不上。

use crate::geom::Rect;

/// 点是否落在矩形内。边界按「含左不含右」处理，与像素坐标习惯一致。
pub fn hit_rect(rect: Rect, x: f32, y: f32) -> bool {
    rect.contains(x, y)
}

/// 点是否落在圆角矩形内。
///
/// 判定方式：先检查是否在内部收缩后的矩形里（这样四角之外的区域直接排除），
/// 再对四个角分别用圆判定。`radius` 超过短边一半时按胶囊处理。
pub fn hit_rounded_rect(rect: Rect, radius: f32, x: f32, y: f32) -> bool {
    if !rect.contains(x, y) {
        return false;
    }
    let r = radius.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0);
    if r <= 0.5 {
        return true;
    }
    // 内矩形覆盖不到的那四个角，才需要按圆判定。
    let inner =
        Rect::new(rect.x + r, rect.y + r, rect.w - r * 2.0, rect.h - r * 2.0);
    if inner.contains(x, y) {
        return true;
    }
    let cx = x.clamp(inner.x, inner.right());
    let cy = y.clamp(inner.y, inner.bottom());
    let (dx, dy) = (x - cx, y - cy);
    dx * dx + dy * dy <= r * r
}

/// 点是否落在圆内。
pub fn hit_circle(cx: f32, cy: f32, radius: f32, x: f32, y: f32) -> bool {
    let (dx, dy) = (x - cx, y - cy);
    dx * dx + dy * dy <= radius * radius
}

/// 分段控件里命中的段号。点在控件外时返回 `None`。
pub fn hit_segment(rect: Rect, count: usize, x: f32, y: f32) -> Option<usize> {
    if count == 0 || !rect.contains(x, y) {
        return None;
    }
    let w = rect.w / count as f32;
    if w <= 0.0 {
        return None;
    }
    let index = ((x - rect.x) / w).floor();
    if index < 0.0 {
        return None;
    }
    let index = index as usize;
    (index < count).then_some(index)
}

/// 列表里命中的行号。`row_height` 为行高，`count` 为可见行数。
///
/// 点在列表外时返回 `None`；行号超出 `count` 也返回 `None`，
/// 避免滚动到末尾后点到空白区仍然选中最后一行。
pub fn hit_list_row(
    rect: Rect,
    row_height: f32,
    count: usize,
    x: f32,
    y: f32,
) -> Option<usize> {
    if row_height <= 0.0 || count == 0 || !rect.contains(x, y) {
        return None;
    }
    let index = ((y - rect.y) / row_height).floor();
    if index < 0.0 {
        return None;
    }
    let index = index as usize;
    (index < count).then_some(index)
}

/// 滑杆上坐标对应的取值，范围 `[0, 1]`。
///
/// `rect` 与 [`widget::slider`](crate::widget::slider) 接收的矩形相同，
/// 内部直接取绘制层的同一份几何，保证点在哪滑块就滑到哪。
pub fn hit_slider_value(rect: Rect, x: f32) -> f32 {
    let metrics = crate::widget::slider_metrics(rect);
    let left = metrics.track.x + metrics.inset;
    let span = (metrics.track.w - metrics.inset * 2.0).max(1.0);
    ((x - left) / span).clamp(0.0, 1.0)
}

/// 滚轮换算成行数。`delta` 为正表示向上滚，返回负值（内容下移）。
///
/// `step` 是一格滚轮对应的行数，触控板细碎滚动时由调用方传入小数即可。
pub fn wheel_rows(delta: f32, step: f32) -> f32 {
    if step <= 0.0 {
        return 0.0;
    }
    -delta * step
}

/// 把滚动偏移夹到合法范围。`total` 为总行数，`visible` 为可视行数。
pub fn clamp_scroll(offset: f32, total: usize, visible: usize) -> f32 {
    let max = total.saturating_sub(visible) as f32;
    offset.clamp(0.0, max.max(0.0))
}

/// 滚动条拖动：把拖拽的纵坐标换算成偏移比例。
///
/// 返回值是 `[0, 1]` 的比例而不是行数，调用方再乘上总可滚动行数即可。
/// 滑块长度参与计算，否则拖到最底时滑块会超出轨道。
pub fn thumb_drag_ratio(track: Rect, visible: f32, y: f32) -> f32 {
    let visible = visible.clamp(0.0, 1.0);
    if visible >= 1.0 || track.h <= 0.0 {
        return 0.0;
    }
    let thumb_h = (track.h * visible).max(track.w * 2.0).min(track.h);
    let travel = track.h - thumb_h;
    if travel <= 0.0 {
        return 0.0;
    }
    // 以滑块中心为准，这样按下滑块任意位置都不会跳变。
    ((y - track.y - thumb_h * 0.5) / travel).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Rect;

    #[test]
    fn rect_excludes_right_and_bottom_edge() {
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert!(hit_rect(rect, 0.0, 0.0));
        assert!(hit_rect(rect, 9.9, 9.9));
        assert!(!hit_rect(rect, 10.0, 5.0));
        assert!(!hit_rect(rect, 5.0, 10.0));
    }

    #[test]
    fn rounded_corner_is_not_hit() {
        let rect = Rect::new(0.0, 0.0, 40.0, 40.0);
        // 圆角半径 10 时，(0.5, 0.5) 在圆外，属于透明角。
        assert!(!hit_rounded_rect(rect, 10.0, 0.5, 0.5));
        // 中心永远命中。
        assert!(hit_rounded_rect(rect, 10.0, 20.0, 20.0));
        // 圆角区域内侧命中。
        assert!(hit_rounded_rect(rect, 10.0, 10.0, 10.0));
    }

    #[test]
    fn rounded_rect_rejects_outside() {
        let rect = Rect::new(10.0, 10.0, 20.0, 20.0);
        assert!(!hit_rounded_rect(rect, 6.0, 5.0, 5.0));
        assert!(hit_rounded_rect(rect, 6.0, 20.0, 20.0));
    }

    #[test]
    fn pill_radius_is_clamped() {
        let rect = Rect::new(0.0, 0.0, 40.0, 20.0);
        // 半径大于短边一半，按胶囊处理，中心线全命中。
        assert!(hit_rounded_rect(rect, 100.0, 1.0, 10.0));
        assert!(hit_rounded_rect(rect, 100.0, 39.0, 10.0));
    }

    #[test]
    fn circle_hit() {
        assert!(hit_circle(0.0, 0.0, 5.0, 3.0, 4.0));
        assert!(!hit_circle(0.0, 0.0, 5.0, 4.0, 4.0));
    }

    #[test]
    fn segment_index_matches_geometry() {
        let rect = Rect::new(0.0, 0.0, 300.0, 40.0);
        assert_eq!(hit_segment(rect, 3, 10.0, 20.0), Some(0));
        assert_eq!(hit_segment(rect, 3, 150.0, 20.0), Some(1));
        assert_eq!(hit_segment(rect, 3, 290.0, 20.0), Some(2));
        assert_eq!(hit_segment(rect, 3, 300.0, 20.0), None);
        assert_eq!(hit_segment(rect, 0, 10.0, 20.0), None);
    }

    #[test]
    fn list_row_index_and_bounds() {
        let rect = Rect::new(0.0, 100.0, 200.0, 90.0);
        assert_eq!(hit_list_row(rect, 30.0, 3, 10.0, 105.0), Some(0));
        assert_eq!(hit_list_row(rect, 30.0, 3, 10.0, 155.0), Some(1));
        assert_eq!(hit_list_row(rect, 30.0, 3, 10.0, 95.0), None);
        // 行高溢出：列表只有 3 行，但矩形更高，点到空白区不应选中。
        assert_eq!(hit_list_row(rect, 20.0, 3, 10.0, 185.0), None);
    }

    #[test]
    fn slider_value_covers_full_range() {
        let rect = Rect::new(0.0, 0.0, 100.0, 40.0);
        assert_eq!(hit_slider_value(rect, 0.0), 0.0);
        assert_eq!(hit_slider_value(rect, 100.0), 1.0);
        assert!((hit_slider_value(rect, 50.0) - 0.5).abs() < 0.01);
    }

    #[test]
    fn wheel_direction_is_inverted() {
        assert_eq!(wheel_rows(1.0, 3.0), -3.0);
        assert_eq!(wheel_rows(-1.0, 3.0), 3.0);
        assert_eq!(wheel_rows(1.0, 0.0), 0.0);
    }

    #[test]
    fn scroll_is_clamped_to_content() {
        assert_eq!(clamp_scroll(-5.0, 100, 10), 0.0);
        assert_eq!(clamp_scroll(500.0, 100, 10), 90.0);
        assert_eq!(clamp_scroll(3.0, 100, 10), 3.0);
        // 内容不足一屏时不滚动。
        assert_eq!(clamp_scroll(5.0, 4, 10), 0.0);
    }

    #[test]
    fn thumb_drag_is_bounded() {
        let track = Rect::new(0.0, 0.0, 8.0, 100.0);
        assert_eq!(thumb_drag_ratio(track, 0.5, -50.0), 0.0);
        assert_eq!(thumb_drag_ratio(track, 0.5, 200.0), 1.0);
        // 全部可见时不需要滚动。
        assert_eq!(thumb_drag_ratio(track, 1.0, 50.0), 0.0);
    }
}
