//! 视频窗口的几何：顶栏、画面区、底部控制条、按钮与进度条。
//!
//! 所有矩形都由窗口尺寸推导，命中检测只读几何、不碰播放状态，方便单测。

use yl_ui::{Rect, Spacing};

/// 顶栏高度：与其它组件共用同一档工具栏高度。
pub const TOP_H: f32 = Spacing::standard().toolbar();
/// 控制条标准高度（窗口再高也不超过这个值）。
pub const BAR_HEIGHT: f32 = 88.0;
/// 控制条最小高度。
pub const BAR_MIN: f32 = Spacing::standard().toolbar();
/// 内容左右留白，取自统一间距刻度。
pub const PAD: f32 = Spacing::standard().pad();
/// 关闭按钮最小命中边长。
pub const CLOSE_HIT: f32 = 44.0;
/// 顶栏左右留白，与 [`yl_ui::chrome`] 的外壳默认值保持一致。
pub const CHROME_PAD: f32 = Spacing::standard().pad();
/// 顶栏关闭按钮视觉边长，同样与外壳默认值一致。
pub const CHROME_CLOSE: f32 = Spacing::standard().xl;
/// 缩放方式切换按钮的宽度与高度。
pub const FIT_W: f32 = 84.0;
pub const FIT_H: f32 = 24.0;
/// 时间文本宽度。
pub const TIME_W: f32 = 118.0;

/// 命中到的控件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Prev,
    Play,
    Next,
    Fit,
}

/// 控件总数：进度集按这个数量开槽。
pub const CONTROL_COUNT: usize = 4;

impl Control {
    /// 控件在进度集里的下标，与 [`CONTROL_COUNT`] 一一对应。
    pub fn index(self) -> usize {
        match self {
            Control::Prev => 0,
            Control::Play => 1,
            Control::Next => 2,
            Control::Fit => 3,
        }
    }

    /// 由下标还原控件，越界返回 `None`。
    pub fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Control::Prev),
            1 => Some(Control::Play),
            2 => Some(Control::Next),
            3 => Some(Control::Fit),
            _ => None,
        }
    }
}

/// 一帧的版面。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// 顶栏（标题 + 关闭按钮）。
    pub top: Rect,
    /// 画面区（顶栏以下、控制条以上）。
    pub video: Rect,
    /// 底部控制条。
    pub bar: Rect,
    /// 缩放方式切换按钮（控制行右端）。
    pub fit: Rect,
    pub prev: Rect,
    pub play: Rect,
    pub next: Rect,
    /// 进度条轨道。
    pub track: Rect,
    /// 时间文本（`当前 / 总长`）。
    pub time: Rect,
    /// 顶栏右端的关闭按钮。
    pub close: Rect,
}

pub fn compute(width: f32, height: f32) -> Layout {
    let w = width.max(1.0);
    let h = height.max(1.0);
    // 顶栏最多占窗口高度的四成，极矮窗口里也不会把画面挤没。
    let top = Rect::new(0.0, 0.0, w, TOP_H.min(h * 0.4));
    let bar_h = BAR_HEIGHT.min(h * 0.30).clamp(BAR_MIN.min(h), h);
    let bar = Rect::new(0.0, (h - bar_h).max(top.bottom()), w, bar_h);
    let video =
        Rect::new(0.0, top.bottom(), w, (bar.y - top.bottom()).max(1.0));

    let pad = PAD.min(w * 0.03).max(8.0);

    let cy = bar.y + bar_h * 0.62;
    let size = (bar_h * 0.40).clamp(26.0, 44.0);
    let prev = Rect::new(pad, cy - size * 0.5, size, size);
    let play =
        Rect::new(prev.right() + 10.0, cy - size * 0.6, size * 1.2, size * 1.2);
    let next = Rect::new(play.right() + 10.0, cy - size * 0.5, size, size);

    // 缩放方式与时间都贴右端，从右往左排，窄窗里也只会互相挤压而不会越界。
    let fit =
        Rect::new((w - pad - FIT_W).max(pad), cy - FIT_H * 0.5, FIT_W, FIT_H);
    let time =
        Rect::new((fit.x - 8.0 - TIME_W).max(pad), cy - 10.0, TIME_W, 20.0);
    let track_x = next.right() + 18.0;
    let track_w = (time.x - 16.0 - track_x).max(60.0);
    let track = Rect::new(track_x, cy - 3.0, track_w, 6.0);

    // 关闭按钮几何必须与 `yl_ui::chrome` 的外壳默认值一致，否则画出来的
    // 位置和命中区会差几个像素。
    let close = Rect::new(
        (w - CHROME_PAD - CHROME_CLOSE).max(0.0),
        top.y + (top.h - CHROME_CLOSE) * 0.5,
        CHROME_CLOSE,
        CHROME_CLOSE,
    );

    Layout {
        top,
        video,
        bar,
        fit,
        prev,
        play,
        next,
        track,
        time,
        close,
    }
}

/// 命中关闭按钮（含外扩命中区）。
pub fn close_at(layout: &Layout, x: f32, y: f32) -> bool {
    let grow = ((CLOSE_HIT - layout.close.w) * 0.5).max(0.0);
    layout.close.expand(grow).contains(x, y)
}

/// 是否落在可拖动的顶栏上：页头内、且不在关闭按钮上。
pub fn title_at(layout: &Layout, x: f32, y: f32) -> bool {
    layout.top.contains(x, y) && !close_at(layout, x, y)
}

/// 命中的按钮；没有命中返回 `None`。
pub fn control_at(layout: &Layout, x: f32, y: f32) -> Option<Control> {
    let slop = 6.0;
    let hit = |rect: Rect| rect.expand(slop).contains(x, y);
    if hit(layout.play) {
        Some(Control::Play)
    } else if hit(layout.prev) {
        Some(Control::Prev)
    } else if hit(layout.next) {
        Some(Control::Next)
    } else if hit(layout.fit) {
        Some(Control::Fit)
    } else {
        None
    }
}

/// 命中进度条时给出 0.0..1.0 的位置。
pub fn progress_point(layout: &Layout, x: f32, y: f32) -> Option<f32> {
    let zone = layout.track.expand(10.0);
    if !zone.contains(x, y) {
        return None;
    }
    Some(progress_at(layout, x))
}

/// 把 x 换算成进度（越界自动钳位）。
pub fn progress_at(layout: &Layout, x: f32) -> f32 {
    if layout.track.w <= 0.0 {
        return 0.0;
    }
    ((x - layout.track.x) / layout.track.w).clamp(0.0, 1.0)
}

/// 是否落在画面区（点击画面即暂停 / 继续）。
pub fn in_video(layout: &Layout, x: f32, y: f32) -> bool {
    layout.video.contains(x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        compute(1280.0, 800.0)
    }

    #[test]
    fn bar_sits_at_the_bottom() {
        let layout = layout();
        assert!((layout.bar.h - BAR_HEIGHT).abs() < 1e-6);
        assert!((layout.bar.bottom() - 800.0).abs() < 1e-6);
        assert!((layout.video.bottom() - layout.bar.y).abs() < 1e-6);
    }

    #[test]
    fn controls_stay_inside_the_bar() {
        let layout = layout();
        for rect in [layout.prev, layout.play, layout.next, layout.fit] {
            assert!(layout.bar.contains(rect.center_x(), rect.center_y()));
        }
        assert!(layout.prev.right() < layout.play.x);
        assert!(layout.play.right() < layout.next.x);
        assert!(layout.track.right() <= layout.time.x);
        assert!(layout.time.right() <= 1280.0);
    }

    #[test]
    fn control_hit_testing() {
        let layout = layout();
        assert_eq!(
            control_at(&layout, layout.play.center_x(), layout.play.center_y()),
            Some(Control::Play)
        );
        assert_eq!(
            control_at(&layout, layout.prev.center_x(), layout.prev.center_y()),
            Some(Control::Prev)
        );
        assert_eq!(
            control_at(&layout, layout.next.center_x(), layout.next.center_y()),
            Some(Control::Next)
        );
        assert_eq!(
            control_at(&layout, layout.fit.center_x(), layout.fit.center_y()),
            Some(Control::Fit)
        );
        assert_eq!(control_at(&layout, 640.0, 10.0), None);
    }

    #[test]
    fn close_button_sits_top_right_of_header() {
        let layout = layout();
        let close = layout.close;
        assert!(layout.top.contains(close.center_x(), close.center_y()));
        assert!((close.right() - (1280.0 - CHROME_PAD)).abs() < 1e-6);
        let (cx, cy) = close.center();
        assert!(close_at(&layout, cx, cy));
        // 命中区外扩后仍能点中按钮边缘外侧。
        assert!(close_at(&layout, close.x - 4.0, cy));
        // 画面中心不属于关闭按钮。
        assert!(!close_at(
            &layout,
            layout.video.center_x(),
            layout.video.center_y()
        ));
    }

    #[test]
    fn header_is_the_drag_handle() {
        let layout = layout();
        // 顶栏空白处可以拖动。
        assert!(title_at(
            &layout,
            layout.top.center_x(),
            layout.top.center_y()
        ));
        // 关闭按钮上不能拖动，否则点关闭会变成拖窗口。
        assert!(!title_at(
            &layout,
            layout.close.center_x(),
            layout.close.center_y()
        ));
        // 画面与控制条都不是拖动区。
        assert!(!title_at(
            &layout,
            layout.video.center_x(),
            layout.video.center_y()
        ));
        assert!(!title_at(
            &layout,
            layout.play.center_x(),
            layout.play.center_y()
        ));
    }

    #[test]
    fn close_button_survives_tiny_window() {
        let layout = compute(160.0, 120.0);
        assert!(layout.close.right() <= 160.0 + 1e-3);
        assert!(layout.close.w > 0.0);
        assert!(close_at(
            &layout,
            layout.close.center_x(),
            layout.close.center_y()
        ));
        assert!(layout.video.h >= 1.0);
    }

    #[test]
    fn progress_maps_across_the_track() {
        let layout = layout();
        let y = layout.track.center_y();
        assert_eq!(progress_at(&layout, layout.track.x), 0.0);
        assert_eq!(progress_at(&layout, layout.track.right()), 1.0);
        let mid = progress_at(&layout, layout.track.center_x());
        assert!((mid - 0.5).abs() < 0.02);
        assert_eq!(
            progress_point(&layout, layout.track.center_x(), y),
            Some(mid)
        );
        assert_eq!(progress_point(&layout, layout.track.x, 10.0), None);
    }

    #[test]
    fn video_area_excludes_the_bar() {
        let layout = layout();
        assert!(in_video(&layout, 640.0, 300.0));
        assert!(!in_video(&layout, 640.0, 790.0));
    }

    #[test]
    fn tiny_window_still_lays_out() {
        let layout = compute(400.0, 260.0);
        assert!(layout.video.h >= 1.0);
        assert!(layout.bar.h <= 260.0);
        assert!(layout.track.w >= 60.0);
    }

    #[test]
    fn control_index_round_trips() {
        for control in
            [Control::Prev, Control::Play, Control::Next, Control::Fit]
        {
            assert_eq!(Control::from_index(control.index()), Some(control));
        }
        assert!(Control::from_index(CONTROL_COUNT).is_none());
    }
}
