//! 统一窗口外壳：标题栏 + 关闭按钮 + 内容区。
//!
//! 无标题栏的 Wayland 浮层（layer-shell）没有服务端装饰，关闭入口只能自己画。
//! 之前每个组件各画一套顶栏，导致同一套界面里出现多种标题样式。这里把
//! 「页头几何 + 标题排版 + 关闭按钮」收敛成一份实现，所有组件共用。
//!
//! 外壳只负责顶部一条，内容区怎么切分仍由各组件自己决定——设置窗口有侧栏、
//! 播放器有播放条，这些差异不属于外壳。

use crate::geom::Rect;
use crate::icon;
use crate::motion::Feedback;
use crate::paint::Canvas;
use crate::style::{Shape, Spacing, Tokens, TypeScale, PLATE_ALPHA};
use crate::text::TextEngine;
use crate::widget::icon_button_feedback;

/// 关闭按钮的最小命中边长。视觉尺寸可以更小，但可点区域不应小于这个值。
pub const CLOSE_HIT: f32 = 44.0;

/// 外壳的几何参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChromeSpec {
    /// 页头高度。
    pub title_height: f32,
    /// 通用内边距。
    pub pad: f32,
    /// 标题的左边距（有侧栏时传侧栏宽度）。
    pub title_inset: f32,
    /// 关闭按钮的视觉边长。
    pub close_size: f32,
    /// 标题区右侧预留的宽度（页头右侧有视图标签等控件时用）。
    pub right_inset: f32,
    /// 页头底部是否画一条分隔线。
    pub divider: bool,
}

impl ChromeSpec {
    /// 按间距与字号令牌推导一套默认外壳尺寸。
    ///
    /// 页头高度取「上下各一个 md 内边距 + 两行文字」，随字号自动长高，避免
    /// 大字号主题下标题被裁。
    pub fn new(spacing: &Spacing, scale: &TypeScale) -> Self {
        let title_h = scale.line_height(scale.title, true);
        let subtitle_h = scale.line_height(scale.subtitle, false);
        let content_h = (title_h + subtitle_h).ceil();
        Self {
            title_height: (content_h + spacing.md * 2.0)
                .max(spacing.xxl + spacing.md),
            pad: spacing.md,
            title_inset: 0.0,
            close_size: spacing.xl,
            right_inset: 0.0,
            divider: true,
        }
    }

    /// 覆盖标题左边距（侧栏布局用）。
    pub fn with_inset(mut self, inset: f32) -> Self {
        self.title_inset = inset.max(0.0);
        self
    }

    /// 覆盖标题区右侧预留宽度（页头右侧有标签、工具栏时用）。
    pub fn with_right_inset(mut self, inset: f32) -> Self {
        self.right_inset = inset.max(0.0);
        self
    }

    /// 覆盖页头高度。
    pub fn with_height(mut self, height: f32) -> Self {
        self.title_height = height.max(0.0);
        self
    }
}

/// 外壳几何：页头、关闭按钮、关闭命中区、内容区。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chrome {
    pub spec: ChromeSpec,
    pub bar: Rect,
    pub close: Rect,
    pub close_hit: Rect,
    pub content: Rect,
}

impl Chrome {
    /// 由窗口边界计算外壳几何。
    pub fn compute(bounds: Rect, spec: ChromeSpec) -> Self {
        let h = spec.title_height.min(bounds.h).max(0.0);
        let bar = Rect::new(bounds.x, bounds.y, bounds.w, h);
        let close = Rect::new(
            (bar.right() - spec.pad - spec.close_size).max(bar.x),
            bar.y + (h - spec.close_size) * 0.5,
            spec.close_size,
            spec.close_size,
        );
        let grow = ((CLOSE_HIT - spec.close_size) * 0.5).max(0.0);
        let close_hit = Rect::new(
            (close.x - grow).max(bounds.x),
            (close.y - grow).max(bounds.y),
            (close.w + grow * 2.0).min(bounds.w),
            (close.h + grow * 2.0).min(bounds.h),
        );
        let content = Rect::new(
            bounds.x,
            bar.bottom(),
            bounds.w,
            (bounds.bottom() - bar.bottom()).max(0.0),
        );
        Self {
            spec,
            bar,
            close,
            close_hit,
            content,
        }
    }

    /// 标题文字可用区域（避开关闭按钮与右侧预留区）。
    pub fn title_rect(&self) -> Rect {
        let left = self.bar.x + self.spec.title_inset + self.spec.pad;
        let right = self.close.x - self.spec.pad - self.spec.right_inset;
        Rect::new(left, self.bar.y, (right - left).max(0.0), self.bar.h)
    }

    /// 命中测试：点到的位置是否在关闭按钮上。
    pub fn hits_close(&self, x: f32, y: f32) -> bool {
        self.close_hit.contains(x, y)
    }

    /// 命中测试：点到的位置是否是拖动把手。
    ///
    /// 无边框窗口没有服务端标题栏，页头就是唯一的拖动把手；关闭按钮上
    /// 必须排除，否则「点关闭」会变成「拖窗口」。
    pub fn hits_drag(&self, x: f32, y: f32) -> bool {
        self.bar.contains(x, y) && !self.hits_close(x, y)
    }
}

/// 外壳的绘制参数。
pub struct ChromeScene<'a> {
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    /// 关闭按钮的反馈进度；还没接入平滑驱动的组件传 [`Feedback::from_hover`]。
    pub close: Feedback,
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub scale: &'a TypeScale,
}

/// 画页头：底色、分隔线、标题 / 副标题、关闭按钮。
///
/// 返回关闭按钮的图标内容区，便于组件在需要时叠加额外图元。
pub fn draw(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    chrome: &Chrome,
    scene: &ChromeScene,
) -> Rect {
    let t = scene.tokens;
    // 页头是压在整窗玻璃上的一层薄板，用薄板透明度而不是表面层透明度：
    // 直接用表面层的透明度会和整窗玻璃叠成一条近乎实心的色带，
    // 页头反而比正文更实，玻璃感只剩顶部一圈。
    canvas.fill_rect(chrome.bar, t.surface_low.with_alpha(PLATE_ALPHA));
    if chrome.spec.divider && chrome.bar.h > 0.0 {
        canvas.hline(
            chrome.bar.x,
            chrome.bar.bottom() - 1.0,
            chrome.bar.w,
            1.0,
            t.outline_variant,
        );
    }

    let area = chrome.title_rect();
    let title_size = if scene.subtitle.is_some() {
        scene.scale.title
    } else {
        scene.scale.display
    };
    let title_h = scene.scale.line_height(title_size, true);

    if let Some(subtitle) = scene.subtitle {
        let total =
            title_h + scene.scale.line_height(scene.scale.subtitle, false);
        let top = area.center_y() - total * 0.5;
        let title_rect = Rect::new(area.x, top, area.w, title_h);
        text.draw_ellipsized(
            canvas,
            scene.title,
            title_rect,
            title_size,
            t.on_surface,
        );
        let sub_rect = Rect::new(
            area.x,
            title_rect.bottom(),
            area.w,
            scene.scale.line_height(scene.scale.subtitle, false),
        );
        text.draw_ellipsized(
            canvas,
            subtitle,
            sub_rect,
            scene.scale.subtitle,
            t.on_surface_variant,
        );
    } else {
        let title_rect =
            Rect::new(area.x, area.center_y() - title_h * 0.5, area.w, title_h);
        text.draw_ellipsized(
            canvas,
            scene.title,
            title_rect,
            title_size,
            t.on_surface,
        );
    }

    let glyph = icon_button_feedback(canvas, chrome.close, t, scene.close);
    icon::close(canvas, glyph, t.on_surface_variant);
    glyph
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Spacing;

    fn spec() -> ChromeSpec {
        ChromeSpec::new(&Spacing::standard(), &TypeScale::from_base(14))
    }

    #[test]
    fn close_sits_in_header_corner() {
        let chrome =
            Chrome::compute(Rect::new(0.0, 0.0, 1000.0, 640.0), spec());
        assert!(chrome
            .bar
            .contains(chrome.close.center_x(), chrome.close.center_y()));
        assert!(
            (chrome.close.right() - (1000.0 - chrome.spec.pad)).abs() < 0.01
        );
        assert!(chrome.close.x > chrome.bar.center_x());
    }

    #[test]
    fn close_hit_is_larger_than_glyph() {
        let chrome =
            Chrome::compute(Rect::new(0.0, 0.0, 1000.0, 640.0), spec());
        assert!(chrome.close_hit.w >= chrome.close.w);
        assert!(
            chrome.hits_close(chrome.close.center_x(), chrome.close.center_y())
        );
        assert!(!chrome
            .hits_close(chrome.close.center_x(), chrome.content.center_y()));
    }

    #[test]
    fn content_starts_below_header() {
        let chrome =
            Chrome::compute(Rect::new(0.0, 0.0, 1000.0, 640.0), spec());
        assert!((chrome.content.y - chrome.bar.bottom()).abs() < 0.01);
        assert!((chrome.content.bottom() - 640.0).abs() < 0.01);
        assert!(chrome.title_rect().right() <= chrome.close.x);
    }

    #[test]
    fn header_blank_is_the_drag_handle() {
        let chrome =
            Chrome::compute(Rect::new(0.0, 0.0, 1000.0, 640.0), spec());
        // 页头空白处可以拖动窗口。
        assert!(chrome
            .hits_drag(chrome.bar.center_x() - 200.0, chrome.bar.center_y()));
        // 关闭按钮上不能拖动，否则点关闭会变成拖窗口。
        assert!(
            !chrome.hits_drag(chrome.close.center_x(), chrome.close.center_y())
        );
        // 内容区不是拖动区。
        assert!(!chrome
            .hits_drag(chrome.content.center_x(), chrome.content.center_y()));
    }

    #[test]
    fn tiny_window_keeps_geometry_valid() {
        let chrome = Chrome::compute(Rect::new(0.0, 0.0, 120.0, 60.0), spec());
        assert!(chrome.bar.h <= 60.0);
        assert!(chrome.close.x >= 0.0);
        assert!(chrome.close.right() <= 120.0 + 0.01);
        assert!(chrome.content.h >= 0.0);
    }
}
