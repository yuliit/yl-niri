//! 窗口布局：工具栏、画布、调整面板与状态栏。
//!
//! 布局与命中检测都是纯几何运算，可以脱离 Wayland 单测。

use yl_ui::{Rect, Spacing};

pub const TOOLBAR_H: f32 = Spacing::standard().toolbar();
pub const STATUS_H: f32 = Spacing::standard().lg;
pub const PANEL_W: f32 = 224.0;
pub const BUTTON_W: f32 = 68.0;
pub const BUTTON_GAP: f32 = Spacing::standard().xs;
pub const BUTTON_MARGIN: f32 = Spacing::standard().sm;
pub const SLIDER_ROW_H: f32 = Spacing::standard().toolbar();
pub const TOGGLE_H: f32 = 30.0;
/// 关闭按钮边长。
pub const CLOSE_SIZE: f32 = 32.0;
/// 关闭按钮外扩命中区。
pub const CLOSE_HIT: f32 = 44.0;

/// 工具栏与面板里的可点击控件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Open,
    Save,
    Undo,
    Redo,
    Grayscale,
    Invert,
    Crop,
    Fit,
    Actual,
}

impl Button {
    pub fn label(self) -> &'static str {
        match self {
            Button::Open => "打开",
            Button::Save => "保存",
            Button::Undo => "撤销",
            Button::Redo => "重做",
            Button::Grayscale => "灰度",
            Button::Invert => "反色",
            Button::Crop => "裁剪",
            Button::Fit => "适应",
            Button::Actual => "1:1",
        }
    }

    /// 工具栏上实际排布的按钮。
    pub const TOOLBAR: [Button; 7] = [
        Button::Open,
        Button::Save,
        Button::Undo,
        Button::Redo,
        Button::Crop,
        Button::Fit,
        Button::Actual,
    ];

    /// 面板下方的两个开关。
    pub const TOGGLES: [Button; 2] = [Button::Grayscale, Button::Invert];

    /// 全部按钮，用于反馈集下标索引。
    pub const ALL: [Button; 9] = [
        Button::Open,
        Button::Save,
        Button::Undo,
        Button::Redo,
        Button::Grayscale,
        Button::Invert,
        Button::Crop,
        Button::Fit,
        Button::Actual,
    ];

    /// 在 [`Button::ALL`] 中的下标。
    pub fn index(self) -> usize {
        match self {
            Button::Open => 0,
            Button::Save => 1,
            Button::Undo => 2,
            Button::Redo => 3,
            Button::Grayscale => 4,
            Button::Invert => 5,
            Button::Crop => 6,
            Button::Fit => 7,
            Button::Actual => 8,
        }
    }
}

/// 调整面板里的滑块。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slider {
    Brightness,
    Contrast,
    Saturation,
}

impl Slider {
    pub fn label(self) -> &'static str {
        match self {
            Slider::Brightness => "亮度",
            Slider::Contrast => "对比度",
            Slider::Saturation => "饱和度",
        }
    }
}

pub const SLIDERS: [Slider; 3] =
    [Slider::Brightness, Slider::Contrast, Slider::Saturation];

/// 一帧的静态布局。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub toolbar: Rect,
    pub canvas: Rect,
    pub panel: Rect,
    pub status: Rect,
    /// 工具栏右上角关闭按钮。
    pub close: Rect,
}

pub fn compute(width: f32, height: f32) -> Layout {
    let toolbar = Rect::new(0.0, 0.0, width, TOOLBAR_H.min(height));
    let status_y = (height - STATUS_H).max(toolbar.bottom());
    let status = Rect::new(0.0, status_y, width, (height - status_y).max(0.0));
    let body_h = (status_y - toolbar.bottom()).max(0.0);
    let panel_w = PANEL_W.min(width);
    let panel = Rect::new(
        (width - panel_w).max(0.0),
        toolbar.bottom(),
        panel_w,
        body_h,
    );
    let canvas =
        Rect::new(0.0, toolbar.bottom(), (width - panel_w).max(0.0), body_h);
    let close = Rect::new(
        (width - BUTTON_MARGIN - CLOSE_SIZE).max(0.0),
        (toolbar.center_y() - CLOSE_SIZE * 0.5).max(0.0),
        CLOSE_SIZE,
        CLOSE_SIZE,
    );
    Layout {
        toolbar,
        canvas,
        panel,
        status,
        close,
    }
}

/// 命中工具栏右上角关闭按钮（含外扩命中区）。
pub fn close_at(layout: &Layout, x: f32, y: f32) -> bool {
    let grow = ((CLOSE_HIT - layout.close.w) * 0.5).max(0.0);
    layout.close.expand(grow).contains(x, y)
}

/// 工具栏空白处是否是拖动把手：工具栏内，且不在关闭按钮与任何工具按钮上。
///
/// 无边框窗口没有服务端标题栏，工具栏就是拖动把手；按钮上必须排除，
/// 否则「点按钮」会变成「拖窗口」。
pub fn title_at(layout: &Layout, x: f32, y: f32) -> bool {
    if !layout.toolbar.contains(x, y) || close_at(layout, x, y) {
        return false;
    }
    button_rects(layout)
        .iter()
        .all(|(_, rect)| !rect.contains(x, y))
}

/// 工具栏按钮的位置，从左往右等宽排布。
pub fn button_rects(layout: &Layout) -> Vec<(Button, Rect)> {
    let mut out = Vec::with_capacity(Button::TOOLBAR.len());
    let mut x = layout.toolbar.x + BUTTON_MARGIN;
    for button in Button::TOOLBAR {
        out.push((
            button,
            Rect::new(
                x,
                layout.toolbar.y + 10.0,
                BUTTON_W,
                (layout.toolbar.h - 20.0).max(0.0),
            ),
        ));
        x += BUTTON_W + BUTTON_GAP;
    }
    out
}

/// 面板里每个滑块的交互矩形，纵向依次排布。
pub fn slider_rects(layout: &Layout) -> Vec<(Slider, Rect)> {
    let mut out = Vec::with_capacity(SLIDERS.len());
    let mut y = layout.panel.y + 18.0;
    let width = (layout.panel.w - 32.0).max(0.0);
    for slider in SLIDERS {
        out.push((
            slider,
            Rect::new(layout.panel.x + 16.0, y, width, SLIDER_ROW_H - 16.0),
        ));
        y += SLIDER_ROW_H;
    }
    out
}

/// 面板底部两个开关的位置。
pub fn toggle_rects(layout: &Layout) -> Vec<(Button, Rect)> {
    let mut out = Vec::with_capacity(Button::TOGGLES.len());
    let gap = 8.0;
    let width = ((layout.panel.w - 32.0 - gap) / 2.0).max(0.0);
    let y = layout.panel.y + 18.0 + SLIDER_ROW_H * SLIDERS.len() as f32 + 8.0;
    let mut x = layout.panel.x + 16.0;
    for button in Button::TOGGLES {
        out.push((button, Rect::new(x, y, width, TOGGLE_H)));
        x += width + gap;
    }
    out
}

/// 命中工具栏或面板开关。
pub fn button_at(layout: &Layout, x: f32, y: f32) -> Option<Button> {
    button_rects(layout)
        .into_iter()
        .chain(toggle_rects(layout))
        .find(|(_, rect)| rect.contains(x, y))
        .map(|(button, _)| button)
}

/// 命中滑块，并返回点击位置对应的归一化值（`-1.0..=1.0`）。
pub fn slider_at(layout: &Layout, x: f32, y: f32) -> Option<(Slider, f32)> {
    slider_rects(layout)
        .into_iter()
        .find(|(_, rect)| rect.contains(x, y))
        .map(|(slider, rect)| {
            let t = ((x - rect.x) / rect.w.max(1.0)).clamp(0.0, 1.0);
            (slider, t * 2.0 - 1.0)
        })
}

/// 图像在画布里的显示矩形，已考虑缩放与平移。
pub fn image_rect(
    view: Rect,
    size: (u32, u32),
    zoom: f32,
    pan: (f32, f32),
) -> Rect {
    let w = size.0 as f32 * zoom;
    let h = size.1 as f32 * zoom;
    Rect::new(
        view.x + (view.w - w) * 0.5 + pan.0,
        view.y + (view.h - h) * 0.5 + pan.1,
        w,
        h,
    )
}

/// 屏幕坐标换算成源图像像素，超出图像时钳位到边缘。
pub fn screen_to_image(
    rect: Rect,
    size: (u32, u32),
    x: f32,
    y: f32,
) -> (u32, u32) {
    if size.0 == 0 || size.1 == 0 {
        return (0, 0);
    }
    let fx = (x - rect.x) / rect.w.max(1.0) * size.0 as f32;
    let fy = (y - rect.y) / rect.h.max(1.0) * size.1 as f32;
    let cx = fx.clamp(0.0, (size.0 - 1) as f32) as u32;
    let cy = fy.clamp(0.0, (size.1 - 1) as f32) as u32;
    (cx, cy)
}

/// 适应窗口的缩放比例，避免小图被放大到失真。
pub fn fit_zoom(view: Rect, size: (u32, u32)) -> f32 {
    if size.0 == 0 || size.1 == 0 {
        return 1.0;
    }
    let ratio = (view.w / size.0 as f32).min(view.h / size.1 as f32);
    ratio.clamp(0.05, 4.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_splits_body_into_canvas_and_panel() {
        let layout = compute(1000.0, 700.0);
        assert_eq!(layout.canvas.x, 0.0);
        assert_eq!(layout.canvas.y, TOOLBAR_H);
        assert_eq!(layout.canvas.w, 1000.0 - PANEL_W);
        assert_eq!(layout.panel.right(), 1000.0);
        assert_eq!(layout.status.bottom(), 700.0);
        assert_eq!(layout.canvas.h, layout.panel.h);
    }

    #[test]
    fn compute_tolerates_tiny_window() {
        let layout = compute(120.0, 60.0);
        assert!(layout.canvas.w >= 0.0);
        assert!(layout.canvas.h >= 0.0);
        assert!(layout.panel.w <= 120.0);
        assert_eq!(layout.status.bottom(), 60.0);
    }

    #[test]
    fn toolbar_blank_is_the_drag_handle() {
        let layout = compute(1000.0, 700.0);
        // 按钮排完后、关闭键之前的空白处可以拖动窗口。
        assert!(title_at(&layout, 700.0, layout.toolbar.center_y()));
        // 工具按钮与关闭键上不能拖动，否则点它们会变成拖窗口。
        let rect = button_rects(&layout)[0].1;
        assert!(!title_at(&layout, rect.center_x(), rect.center_y()));
        let close = layout.close;
        assert!(!title_at(&layout, close.center_x(), close.center_y()));
        // 画布不是拖动区。
        assert!(!title_at(
            &layout,
            layout.canvas.center_x(),
            layout.canvas.center_y()
        ));
    }

    #[test]
    fn button_hit_test_finds_open() {
        let layout = compute(1000.0, 700.0);
        let rect = button_rects(&layout)[0].1;
        assert_eq!(
            button_at(&layout, rect.center_x(), rect.center_y()),
            Some(Button::Open)
        );
    }

    #[test]
    fn button_hit_test_misses_canvas() {
        let layout = compute(1000.0, 700.0);
        assert_eq!(button_at(&layout, 400.0, 400.0), None);
    }

    #[test]
    fn slider_midpoint_is_zero() {
        let layout = compute(1000.0, 700.0);
        let rect = slider_rects(&layout)[0].1;
        let (slider, value) =
            slider_at(&layout, rect.center_x(), rect.center_y())
                .expect("应命中");
        assert_eq!(slider, Slider::Brightness);
        assert!(value.abs() < 0.02);
    }

    #[test]
    fn slider_edges_map_to_extremes() {
        let layout = compute(1000.0, 700.0);
        let rect = slider_rects(&layout)[1].1;
        let (_, low) =
            slider_at(&layout, rect.x + 1.0, rect.center_y()).expect("左端");
        let (_, high) = slider_at(&layout, rect.right() - 1.0, rect.center_y())
            .expect("右端");
        assert!(low < -0.9);
        assert!(high > 0.9);
    }

    #[test]
    fn screen_to_image_maps_corners() {
        let view = Rect::new(0.0, 0.0, 400.0, 200.0);
        let rect = image_rect(view, (200, 100), 1.0, (0.0, 0.0));
        assert_eq!(screen_to_image(rect, (200, 100), rect.x, rect.y), (0, 0));
        assert_eq!(
            screen_to_image(rect, (200, 100), rect.right(), rect.bottom()),
            (199, 99)
        );
    }

    #[test]
    fn fit_zoom_shrinks_large_image() {
        let view = Rect::new(0.0, 0.0, 400.0, 400.0);
        let zoom = fit_zoom(view, (1600, 800));
        assert!((zoom - 0.25).abs() < 1e-4);
    }
}
