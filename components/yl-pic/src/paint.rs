//! 图片查看器视图：工具栏、棋盘格画布、裁剪框与调整面板。
//!
//! 绘制层只读 [`Document`] 的派生结果，不会改动像素或撤销栈。

use yl_ui::chrome::{self, Chrome, ChromeScene, ChromeSpec};
use yl_ui::paint::Canvas;
use yl_ui::style::{Shape, Spacing, Tokens};
use yl_ui::text::TextEngine;
use yl_ui::{
    widget, Color, Feedback, FeedbackSet, Rect, TypeRole, TypeScale,
    WidgetState,
};

use crate::doc::Document;
use crate::layout::{self, Button, Layout, Slider};

const CHECKER_CELL: f32 = 12.0;

pub struct Scene<'a> {
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub scale: TypeScale,
    pub layout: Layout,
    pub doc: &'a Document,
    pub zoom: f32,
    pub pan: (f32, f32),
    pub crop_mode: bool,
    pub crop_drag: Option<Rect>,
    /// 正在拖动的滑块与它的临时值：拖动期间像素还没重算，绘制要读这个值。
    pub drag: Option<(Slider, f32)>,
    pub message: Option<&'a str>,
    pub buttons: &'a FeedbackSet,
    pub close: Feedback,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    // 整窗是一块实心的 M3 表面：工具栏与调整面板作为薄板压在其上。
    canvas.clear(Color::TRANSPARENT);
    let bounds = canvas.bounds();
    widget::window_glass(canvas, bounds, scene.tokens);
    draw_toolbar(canvas, text, scene);
    draw_canvas(canvas, scene);
    draw_panel(canvas, text, scene);
    draw_status(canvas, text, scene);
}

fn draw_toolbar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let bar = scene.layout.toolbar;
    // 页头交给统一外壳：左侧图片图标 + 标题，右侧关闭按钮，高度与字号
    // 和其它窗口完全同源；缩放比例作为副标题跟在标题后面。
    let zoom = format!("{:.0}%", scene.zoom * 100.0);
    let title = if scene.doc.dirty {
        format!("{} *", scene.doc.title())
    } else {
        scene.doc.title()
    };
    let mut spec = ChromeSpec::new(&Spacing::standard(), &scene.scale)
        .with_height(bar.h)
        .with_right_inset(
            (scene.layout.close.x
                - layout::BUTTON_MARGIN
                - layout::title_right(&scene.layout))
            .max(0.0),
        );
    spec.pad = layout::BUTTON_MARGIN;
    spec.close_size = layout::CLOSE_SIZE;
    let chrome = Chrome::compute(bar, spec);
    chrome::draw(
        canvas,
        text,
        &chrome,
        &ChromeScene {
            title: &title,
            icon: Some("pic"),
            subtitle: Some(&zoom),
            close: scene.close,
            tokens,
            shape: scene.shape,
            scale: &scene.scale,
        },
    );

    for (button, rect) in layout::button_rects(&scene.layout) {
        let (variant, state) = button_style(button, scene);
        let content = widget::button_feedback_state(
            canvas,
            rect,
            state,
            tokens,
            scene.shape,
            variant,
            scene.buttons.get(button.index()),
        );
        text.draw_centered(
            canvas,
            button.label(),
            content,
            scene.scale.role(TypeRole::Body),
            widget::button_content_color(tokens, variant, state),
        );
    }
}

/// 按钮的静止外观：变体决定底色语义，状态决定是否置灰。
///
/// 工具栏按钮有「条件不满足 → 置灰」「当前模式已激活 → 主色」「常规动作 →
/// 容器色」三种常态，交给统一按钮实现后，组件只负责判断属于哪一种。
fn button_style(
    button: Button,
    scene: &Scene,
) -> (widget::ButtonVariant, WidgetState) {
    let enabled = match button {
        Button::Undo => scene.doc.can_undo(),
        Button::Redo => scene.doc.can_redo(),
        _ => true,
    };
    if !enabled {
        return (widget::ButtonVariant::Neutral, WidgetState::Disabled);
    }
    let active = match button {
        Button::Crop => scene.crop_mode,
        Button::Grayscale => scene.doc.adjust.grayscale,
        Button::Invert => scene.doc.adjust.invert,
        _ => false,
    };
    if active {
        (widget::ButtonVariant::Filled, WidgetState::Rest)
    } else if matches!(button, Button::Save | Button::Open) {
        (widget::ButtonVariant::Tonal, WidgetState::Rest)
    } else {
        (widget::ButtonVariant::Neutral, WidgetState::Rest)
    }
}

fn draw_canvas(canvas: &mut Canvas, scene: &Scene) {
    let tokens = scene.tokens;
    let view = scene.layout.canvas;
    // 画布底板跟着整窗走：透明时图片以外的留白也透出壁纸。
    canvas.fill_rect(view, tokens.surface_low);

    let size = scene.doc.preview_size();
    let dst = layout::image_rect(view, size, scene.zoom, scene.pan);
    let area = intersect(dst, view);
    if area.w >= 1.0 && area.h >= 1.0 {
        draw_checker(canvas, area, tokens);
        draw_image(canvas, scene.doc, dst, area);
    }

    if scene.crop_mode {
        draw_crop_overlay(canvas, scene, dst);
    }
}

fn draw_checker(canvas: &mut Canvas, area: Rect, tokens: &Tokens) {
    let mut row = 0usize;
    let mut y = area.y;
    while y < area.bottom() - 0.5 {
        let h = CHECKER_CELL.min(area.bottom() - y);
        let mut col = 0usize;
        let mut x = area.x;
        while x < area.right() - 0.5 {
            let w = CHECKER_CELL.min(area.right() - x);
            let color = if (row + col) % 2 == 0 {
                tokens.surface_container
            } else {
                tokens.surface_high
            };
            canvas.fill_rect(Rect::new(x, y, w, h), color);
            x += CHECKER_CELL;
            col += 1;
        }
        y += CHECKER_CELL;
        row += 1;
    }
}

fn draw_image(canvas: &mut Canvas, doc: &Document, dst: Rect, area: Rect) {
    let (width, height) = doc.preview_size();
    if width == 0 || height == 0 || dst.w < 1.0 || dst.h < 1.0 {
        return;
    }
    let x0 = area.x.floor() as i32;
    let x1 = area.right().ceil() as i32;
    let y0 = area.y.floor() as i32;
    let y1 = area.bottom().ceil() as i32;
    for py in y0..y1 {
        let v = ((py as f32 + 0.5 - dst.y) / dst.h * height as f32) as u32;
        let sy = v.min(height - 1);
        for px in x0..x1 {
            let u = ((px as f32 + 0.5 - dst.x) / dst.w * width as f32) as u32;
            let sx = u.min(width - 1);
            let [r, g, b, a] = doc.preview.pixel(sx, sy);
            if a == 0 {
                continue;
            }
            canvas.blend_pixel(
                px,
                py,
                Color::rgba(r, g, b, 255),
                a as f32 / 255.0,
            );
        }
    }
}

fn draw_crop_overlay(canvas: &mut Canvas, scene: &Scene, dst: Rect) {
    let tokens = scene.tokens;
    let view = scene.layout.canvas;
    let mask = Color::rgba(0, 0, 0, 120);
    match scene.crop_drag {
        Some(selection) => {
            canvas.fill_rect(
                Rect::new(
                    view.x,
                    view.y,
                    view.w,
                    (selection.y - view.y).max(0.0),
                ),
                mask,
            );
            canvas.fill_rect(
                Rect::new(
                    view.x,
                    selection.bottom(),
                    view.w,
                    (view.bottom() - selection.bottom()).max(0.0),
                ),
                mask,
            );
            canvas.fill_rect(
                Rect::new(
                    view.x,
                    selection.y,
                    (selection.x - view.x).max(0.0),
                    selection.h,
                ),
                mask,
            );
            canvas.fill_rect(
                Rect::new(
                    selection.right(),
                    selection.y,
                    (view.right() - selection.right()).max(0.0),
                    selection.h,
                ),
                mask,
            );
            canvas.stroke_rounded_rect(
                selection,
                [0.0; 4],
                1.5,
                tokens.primary,
            );
        }
        None => {
            canvas.stroke_rounded_rect(
                dst,
                [0.0; 4],
                1.5,
                tokens.primary.fade(0.7),
            );
        }
    }
}

fn draw_panel(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let panel = scene.layout.panel;
    // 调整面板是竖条薄板，与页头同材质，只靠左侧一道细线分界。
    widget::plate(canvas, panel, [0.0; 4], tokens, tokens.surface_container);
    canvas.fill_rect(
        Rect::new(panel.x, panel.y, 1.0, panel.h),
        tokens.outline_variant,
    );

    let title_rect = layout::panel_title(&scene.layout);
    // 面板很窄，标题只占一行 18px：与设置页侧栏的分组标题同一档。
    let title_size = scene.scale.role(TypeRole::Body);
    let baseline = title_rect.y
        + (title_rect.h + text.ascent(title_size) - text.descent(title_size))
            * 0.5;
    text.draw(
        canvas,
        "调整",
        title_rect.x,
        baseline,
        title_size,
        tokens.on_surface,
    );

    for (slider, rect) in layout::slider_rects(&scene.layout) {
        draw_slider(canvas, text, scene, slider, rect);
    }

    for (button, rect) in layout::toggle_rects(&scene.layout) {
        let (variant, state) = button_style(button, scene);
        let content = widget::button_feedback_state(
            canvas,
            rect,
            state,
            tokens,
            scene.shape,
            variant,
            scene.buttons.get(button.index()),
        );
        text.draw_centered(
            canvas,
            button.label(),
            content,
            scene.scale.role(TypeRole::BodySmall),
            widget::button_content_color(tokens, variant, state),
        );
    }
}

fn draw_slider(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    slider: Slider,
    rect: Rect,
) {
    let tokens = scene.tokens;
    // 拖动中的滑块读临时值：像素重算要等松手才提交，拇指得当场跟着指针走，
    // 否则看起来是「拖不动」。
    let value = match scene.drag {
        Some((dragging, value)) if dragging == slider => value,
        _ => match slider {
            Slider::Brightness => scene.doc.adjust.brightness,
            Slider::Contrast => scene.doc.adjust.contrast,
            Slider::Saturation => scene.doc.adjust.saturation,
        },
    };

    let small = scene.scale.role(TypeRole::BodySmall);
    let label_rect = Rect::new(rect.x, rect.y, rect.w * 0.6, 16.0);
    let baseline = label_rect.y
        + (label_rect.h + text.ascent(small) - text.descent(small)) * 0.5;
    text.draw(
        canvas,
        slider.label(),
        label_rect.x,
        baseline,
        small,
        tokens.on_surface_variant,
    );

    let readout = format!("{:+.0}", value * 100.0);
    let readout_width = text.measure(&readout, small);
    text.draw(
        canvas,
        &readout,
        rect.right() - readout_width,
        baseline,
        small,
        tokens.on_surface_variant,
    );

    // 全桌面共用同一条滑轨：填充段从轨道起点铺到滑块，造型与音量滑杆一致。
    let track = layout::slider_track(rect);
    let state = match scene.drag {
        Some((dragging, _)) if dragging == slider => WidgetState::Drag,
        _ => WidgetState::Rest,
    };
    widget::slider(canvas, track, (value + 1.0) * 0.5, state, tokens);
}

fn draw_status(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let bar = scene.layout.status;
    // 状态栏与页头、面板同属一层薄板。
    widget::plate(canvas, bar, [0.0; 4], tokens, tokens.surface_low);
    canvas.hline(bar.x, bar.y, bar.w, 1.0, tokens.outline_variant);

    let title = if scene.doc.dirty {
        format!("{} *", scene.doc.title())
    } else {
        scene.doc.title()
    };
    let small = scene.scale.role(TypeRole::BodySmall);
    let baseline =
        bar.y + (bar.h + text.ascent(small) - text.descent(small)) * 0.5;
    text.draw_ellipsized(
        canvas,
        &title,
        Rect::new(bar.x + 12.0, bar.y, bar.w * 0.4, bar.h),
        small,
        tokens.on_surface,
    );

    let (width, height) = scene.doc.preview_size();
    let size_text = format!("{width}×{height}");
    let size_width = text.measure(&size_text, small);
    let size_x = bar.x + bar.w * 0.5 - size_width * 0.5;
    text.draw(
        canvas,
        &size_text,
        size_x,
        baseline,
        small,
        tokens.on_surface_variant,
    );

    let right = match scene.message {
        Some(message) => message.to_string(),
        None if scene.crop_mode => {
            String::from("拖拽框选，Enter 应用，Esc 取消")
        }
        None => format!("缩放 {:.0}% · Ctrl+S 导出", scene.zoom * 100.0),
    };
    text.draw_ellipsized(
        canvas,
        &right,
        Rect::new(bar.right() - bar.w * 0.5 - 12.0, bar.y, bar.w * 0.5, bar.h),
        small,
        tokens.on_surface_variant,
    );
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_core::config::Config;

    fn scene_of() -> (Tokens, Shape) {
        let config = Config::default();
        let palette = yl_ui::palette_from(&config);
        (
            Tokens::from_palette(&palette),
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius),
        )
    }

    #[test]
    fn intersect_handles_disjoint_rects() {
        let out = intersect(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Rect::new(20.0, 20.0, 10.0, 10.0),
        );
        assert_eq!(out.w, 0.0);
        assert_eq!(out.h, 0.0);
    }

    #[test]
    fn intersect_clips_overflow() {
        let out = intersect(
            Rect::new(-10.0, -10.0, 100.0, 100.0),
            Rect::new(0.0, 0.0, 40.0, 40.0),
        );
        assert_eq!(out, Rect::new(0.0, 0.0, 40.0, 40.0));
    }

    #[test]
    fn draw_does_not_panic_on_blank_document() {
        let doc = Document::blank();
        let (tokens, shape) = scene_of();
        let layout = crate::layout::compute(1000.0, 700.0);
        let buttons = FeedbackSet::new(yl_ui::MotionSpec::still());
        let scene = Scene {
            tokens: &tokens,
            shape: &shape,
            scale: TypeScale::from_base(13),
            layout,
            doc: &doc,
            zoom: 1.0,
            pan: (0.0, 0.0),
            crop_mode: false,
            crop_drag: None,
            drag: None,
            message: None,
            buttons: &buttons,
            close: Feedback::REST,
        };
        let mut canvas = Canvas::new(1000, 700);
        let mut text = TextEngine::new("sans-serif", "monospace");
        draw(&mut canvas, &mut text, &scene);
        // 整窗是一块实心的 M3 表面：四角也必须被表面色盖住，不能透出桌面。
        for (x, y) in [(0, 0), (999, 0), (0, 699), (999, 699)] {
            let alpha = canvas.pixel(x, y)[3];
            assert_eq!(alpha, 255, "corner {x},{y} alpha {alpha}");
        }
    }
}
