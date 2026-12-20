//! 录屏 HUD 的几何：状态灯、状态文字、计时、格式标签与两个按钮。
//!
//! 所有矩形都由窗口尺寸推导，命中检测只读几何、不碰录制状态，方便单测。

use yl_ui::{Rect, Spacing};

/// 内容留白，取自统一间距刻度。
pub const PAD: f32 = Spacing::standard().pad();
/// 按钮宽度。
pub const BUTTON: f32 = 36.0;
/// 状态灯直径。
pub const DOT: f32 = 10.0;
/// 第一行高度。
pub const ROW: f32 = 20.0;
/// 关闭按钮边长。
pub const CLOSE: f32 = 20.0;
/// 关闭按钮外扩命中区。
pub const CLOSE_HIT: f32 = 32.0;

/// 命中到的按钮。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// 暂停 / 继续。
    Pause,
    /// 停止并保存。
    Stop,
}

impl Button {
    /// 按钮全集，反馈进度按下标索引。
    pub const ALL: [Button; 2] = [Button::Pause, Button::Stop];

    /// 在 [`Self::ALL`] 中的下标。
    pub fn index(self) -> usize {
        match self {
            Button::Pause => 0,
            Button::Stop => 1,
        }
    }
}

/// 一帧的版面。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// 整个 HUD 面板。
    pub panel: Rect,
    /// 录制状态灯。
    pub dot: Rect,
    /// 状态文字（待录制 / 准备中 / 录制中 / 已暂停）。
    pub state: Rect,
    /// 格式标签（MP4 · H.264 等）。
    pub format: Rect,
    /// 计时文本。
    pub timer: Rect,
    pub pause: Rect,
    pub stop: Rect,
    /// 右上角关闭按钮。
    pub close: Rect,
}

pub fn compute(width: f32, height: f32) -> Layout {
    let w = width.max(1.0);
    let h = height.max(1.0);
    let pad = PAD.min(w * 0.05).max(8.0);
    let panel = Rect::new(0.0, 0.0, w, h);

    let row = ROW.min((h - pad * 2.0).max(12.0) * 0.35);
    let gap = 6.0_f32.min((h - pad * 2.0 - row).max(0.0) * 0.2);
    let second = (h - pad * 2.0 - row - gap).clamp(16.0, BUTTON);

    let first = Rect::new(pad, pad, (w - pad * 2.0).max(1.0), row);
    let dot = Rect::new(pad, first.y + (row - DOT) * 0.5, DOT, DOT);
    let close_side = CLOSE.min(row).max(12.0);
    let close = Rect::new(
        (w - pad - close_side).max(pad),
        first.y + (row - close_side) * 0.5,
        close_side,
        close_side,
    );
    let format_right = (close.x - 8.0).max(dot.right() + 8.0);
    let format = Rect::new(
        (format_right - 96.0).max(dot.right() + 8.0),
        first.y,
        96.0_f32.min((w - pad * 2.0) * 0.4),
        row,
    );
    let state_x = dot.right() + 8.0;
    let state =
        Rect::new(state_x, first.y, (format.x - 8.0 - state_x).max(40.0), row);

    let second_y = first.bottom() + gap;
    let stop = Rect::new((w - pad - BUTTON).max(pad), second_y, BUTTON, second);
    let pause =
        Rect::new((stop.x - 8.0 - BUTTON).max(pad), second_y, BUTTON, second);
    let timer =
        Rect::new(pad, second_y, (pause.x - 10.0 - pad).max(60.0), second);

    Layout {
        panel,
        dot,
        state,
        format,
        timer,
        pause,
        stop,
        close,
    }
}

/// 命中右上角关闭按钮（含外扩命中区）。
pub fn close_at(layout: &Layout, x: f32, y: f32) -> bool {
    let grow = ((CLOSE_HIT - layout.close.w) * 0.5).max(0.0);
    layout.close.expand(grow).contains(x, y)
}

/// 命中的按钮；没有命中返回 `None`。
pub fn button_at(layout: &Layout, x: f32, y: f32) -> Option<Button> {
    let slop = 6.0;
    let hit = |rect: Rect| rect.expand(slop).contains(x, y);
    if hit(layout.pause) {
        Some(Button::Pause)
    } else if hit(layout.stop) {
        Some(Button::Stop)
    } else {
        None
    }
}

/// 面板空白处是否是拖动把手：面板内，且不在关闭按钮与暂停 / 停止按钮上。
///
/// HUD 没有独立的标题栏，状态灯与文字那一行就是拖动把手。
pub fn title_at(layout: &Layout, x: f32, y: f32) -> bool {
    layout.panel.contains(x, y)
        && !close_at(layout, x, y)
        && button_at(layout, x, y).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_hud_lays_out_rows() {
        let layout = compute(360.0, 96.0);
        assert_eq!(layout.panel.w, 360.0);
        assert!(layout.dot.right() < layout.state.x);
        assert!(layout.state.right() <= layout.format.x);
        assert!(layout.format.right() <= layout.panel.right());
        assert!(layout.timer.bottom() <= layout.panel.bottom());
        assert!(layout.stop.right() <= layout.panel.right());
        assert!(layout.pause.right() < layout.stop.x);
    }

    #[test]
    fn buttons_are_hit_with_slop() {
        let layout = compute(360.0, 96.0);
        assert_eq!(
            button_at(
                &layout,
                layout.pause.center_x(),
                layout.pause.center_y()
            ),
            Some(Button::Pause)
        );
        assert_eq!(
            button_at(&layout, layout.stop.center_x(), layout.stop.center_y()),
            Some(Button::Stop)
        );
        assert_eq!(
            button_at(
                &layout,
                layout.timer.center_x(),
                layout.timer.center_y()
            ),
            None
        );
    }

    #[test]
    fn hud_blank_is_the_drag_handle() {
        let layout = compute(360.0, 96.0);
        // 状态灯与文字那一行可以拖动窗口。
        assert!(title_at(
            &layout,
            layout.state.center_x(),
            layout.state.center_y()
        ));
        // 关闭键与暂停 / 停止按钮上不能拖动，否则点它们会变成拖窗口。
        assert!(!title_at(
            &layout,
            layout.close.center_x(),
            layout.close.center_y()
        ));
        assert!(!title_at(
            &layout,
            layout.pause.center_x(),
            layout.pause.center_y()
        ));
        assert!(!title_at(
            &layout,
            layout.stop.center_x(),
            layout.stop.center_y()
        ));
        // 面板外不是拖动区。
        assert!(!title_at(&layout, -10.0, -10.0));
    }

    #[test]
    fn tiny_window_still_lays_out() {
        let layout = compute(220.0, 64.0);
        assert!(layout.dot.w > 0.0);
        assert!(layout.timer.w > 0.0);
        assert!(layout.pause.x >= layout.panel.x);
        assert!(layout.stop.right() <= layout.panel.right());
        assert!(layout.pause.bottom() <= layout.panel.bottom());
    }
}
