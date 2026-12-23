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
use crate::style::{Shape, Spacing, Tokens, TypeRole, TypeScale};
use crate::text::TextEngine;
use crate::widget::icon_button_feedback;

/// 关闭按钮的最小命中边长。视觉尺寸可以更小，但可点区域不应小于这个值。
pub const CLOSE_HIT: f32 = 44.0;

/// 关闭按钮的命中测试：把按钮矩形撑到 [`CLOSE_HIT`] 的最小可点尺寸。
///
/// 关闭按钮视觉上只有 32px，直接按视觉矩形判定会「看着点中了却关不掉」。
/// 各组件都拿这一份判定，别处再自己算一次很容易把撑开量写错。
pub fn hits_close(rect: Rect, x: f32, y: f32) -> bool {
    let grow = ((CLOSE_HIT - rect.w) * 0.5).max(0.0);
    rect.expand(grow).contains(x, y)
}

/// 关闭按钮的视觉边长：全桌面只有这一档，所有窗口的关闭按钮同样大。
pub const CLOSE_SIZE: f32 = 32.0;

/// 页头内边距：所有组件的页头都取这一档，标题与关闭按钮到窗边的距离一致。
pub const PAD: f32 = 16.0;

/// 标题左侧图标的边长。所有组件的标题栏都按这一档画图标。
pub const TITLE_ICON: f32 = 20.0;

/// 图标与标题之间的间隔。
pub const TITLE_ICON_GAP: f32 = 12.0;

/// 标题与副标题之间的间隔。
pub const SUBTITLE_GAP: f32 = 10.0;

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
    /// 按间距令牌推导一套默认外壳尺寸。
    ///
    /// 页头高度固定取工具栏那一档（[`Spacing::toolbar`]），不再按「两行文字」
    /// 推导——设置页曾因此长到 72、终端长到 84，同一套界面里三种顶栏高度。
    /// 标题只占一行，字号统一用 `title`，高度自然只随间距刻度变。
    pub fn new(spacing: &Spacing, _scale: &TypeScale) -> Self {
        Self {
            title_height: spacing.toolbar(),
            pad: PAD,
            title_inset: 0.0,
            close_size: CLOSE_SIZE,
            right_inset: 0.0,
            divider: true,
        }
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
    /// 标题左侧的组件图标，取 [`icon::builtin`] 的名字（`settings` / `terminal` 等）。
    pub icon: Option<&'a str>,
    /// 标题同一行右侧的补充信息（文件路径、播放状态等）。
    pub subtitle: Option<&'a str>,
    /// 关闭按钮的反馈进度；还没接入平滑驱动的组件传 [`Feedback::from_hover`]。
    pub close: Feedback,
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub scale: &'a TypeScale,
}

/// 画页头：底色、分隔线、图标 + 标题（+ 补充信息）、关闭按钮。
///
/// 所有组件共用同一版式：左侧图标紧接标题，右侧只有一个关闭按钮。
/// 标题固定用 `title` 字号，副标题缩到 `label_small` 跟在标题后面——
/// 信息不丢，但顶栏永远只有一行高。
///
/// 返回关闭按钮的图标内容区，便于组件在需要时叠加额外图元。
pub fn draw(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    chrome: &Chrome,
    scene: &ChromeScene,
) -> Rect {
    let t = scene.tokens;
    // 页头是压在整窗表面上的一层薄板：用比整窗更亮的表面容器色，
    // 靠色调差而不是透明度把页头和正文分开；透明度已烘进表面色阶。
    canvas.fill_rect(chrome.bar, t.surface_low);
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
    let title_size = scene.scale.role(TypeRole::WindowTitle);
    let sub_size = scene.scale.role(TypeRole::BodySmall);
    let baseline = area.center_y()
        + (text.ascent(title_size) - text.descent(title_size)) * 0.5;

    let mut left = area.x;
    if let Some(name) = scene.icon {
        let side = TITLE_ICON.min(area.h).max(0.0);
        let icon_rect =
            Rect::new(left, area.center_y() - side * 0.5, side, side);
        // 名字没对上内置图标时保留标题位置，不会出现图标位空缺的半截缩进。
        if icon::builtin(canvas, icon_rect, name, t.on_surface) {
            left = icon_rect.right() + TITLE_ICON_GAP;
        }
    }

    let right = area.right();
    // 副标题最多占一半宽：标题再长也总有一半位置，不会整段消失。
    let fitted_sub = scene.subtitle.and_then(|subtitle| {
        let fitted =
            text.ellipsize(subtitle, ((right - left) * 0.5).max(0.0), sub_size);
        (!fitted.is_empty()).then_some(fitted)
    });
    let sub_w = fitted_sub
        .as_ref()
        .map(|subtitle| text.measure(subtitle, sub_size))
        .unwrap_or(0.0);
    let title_budget = (right
        - left
        - if sub_w > 0.0 {
            sub_w + SUBTITLE_GAP
        } else {
            0.0
        })
    .max(0.0);
    let fitted_title = text.ellipsize(scene.title, title_budget, title_size);
    let title_w = text.measure(&fitted_title, title_size);
    text.draw(
        canvas,
        &fitted_title,
        left,
        baseline,
        title_size,
        t.on_surface,
    );
    if let Some(subtitle) = fitted_sub {
        let x = left + title_w + SUBTITLE_GAP;
        text.draw(
            canvas,
            &subtitle,
            x,
            baseline,
            sub_size,
            t.on_surface_variant,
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
