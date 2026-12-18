//! 图片查看器视图：工具栏、棋盘格画布、裁剪框与调整面板。
//!
//! 绘制层只读 [`Document`] 的派生结果，不会改动像素或撤销栈。

use yl_ui::paint::Canvas;
use yl_ui::style::{Shape, Tokens, PLATE_ALPHA, WINDOW_ALPHA, WINDOW_GRAIN};
use yl_ui::text::TextEngine;
use yl_ui::{icon, widget, Color, Feedback, FeedbackSet, Rect, TypeScale};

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
    pub message: Option<&'a str>,
    pub buttons: &'a FeedbackSet,
    pub close: Feedback,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    // 整窗是半透明玻璃：清成透明后铺玻璃底，桌面从窗口后面透出来。
    canvas.clear(Color::TRANSPARENT);
    let bounds = canvas.bounds();
    widget::window_glass(
        canvas,
        bounds,
        scene.tokens,
        WINDOW_ALPHA,
        WINDOW_GRAIN,
    );
    draw_toolbar(canvas, text, scene);
    draw_canvas(canvas, scene);
    draw_panel(canvas, text, scene);
    draw_status(canvas, text, scene);
}

fn draw_toolbar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let bar = scene.layout.toolbar;
    // 页头是压在整窗玻璃上的薄板。
    widget::plate(
        canvas,
        bar,
        [0.0; 4],
        tokens,
        tokens.surface_low.with_alpha(PLATE_ALPHA),
    );
    canvas.hline(
        bar.x,
        bar.bottom() - 1.0,
        bar.w,
        1.0,
        tokens.outline_variant,
    );

    for (button, rect) in layout::button_rects(&scene.layout) {
        let (bg, fg, enabled) = toolbar_colors(button, scene);
        canvas.fill_rounded_rect(rect, [scene.shape.small; 4], bg);
        if enabled {
            widget::feedback_overlay(
                canvas,
                rect,
                [scene.shape.small; 4],
                tokens,
                scene.buttons.get(button.index()),
            );
        }
        text.draw_centered(canvas, button.label(), rect, scene.scale.label, fg);
    }

    let hint = format!("{} · {:.0}%", scene.doc.title(), scene.zoom * 100.0);
    let hint_x = bar.x
        + layout::BUTTON_MARGIN
        + 7.0 * (layout::BUTTON_W + layout::BUTTON_GAP)
        + 8.0;
    let hint_rect = Rect::new(
        hint_x,
        bar.y,
        (scene.layout.close.x - 12.0 - hint_x).max(0.0),
        bar.h,
    );
    text.draw_ellipsized(
        canvas,
        &hint,
        hint_rect,
        scene.scale.label_small,
        tokens.on_surface_variant,
    );

    let content = widget::icon_button_feedback(
        canvas,
        scene.layout.close,
        tokens,
        scene.close,
    );
    icon::close(canvas, content, tokens.on_surface);
}

fn toolbar_colors(button: Button, scene: &Scene) -> (Color, Color, bool) {
    let tokens = scene.tokens;
    let enabled = match button {
        Button::Undo => scene.doc.can_undo(),
        Button::Redo => scene.doc.can_redo(),
        _ => true,
    };
    if !enabled {
        return (
            tokens.surface_container,
            tokens.on_surface_variant.fade(0.4),
            false,
        );
    }
    let active = match button {
        Button::Crop => scene.crop_mode,
        Button::Grayscale => scene.doc.adjust.grayscale,
        Button::Invert => scene.doc.adjust.invert,
        _ => false,
    };
    if active {
        (tokens.primary, tokens.on_primary, true)
    } else if matches!(button, Button::Save | Button::Open) {
        (tokens.primary_container, tokens.on_primary_container, true)
    } else {
        (tokens.surface_container, tokens.on_surface, true)
    }
}

fn draw_canvas(canvas: &mut Canvas, scene: &Scene) {
    let tokens = scene.tokens;
    let view = scene.layout.canvas;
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
    widget::plate(
        canvas,
        panel,
        [0.0; 4],
        tokens,
        tokens.surface_container.with_alpha(PLATE_ALPHA),
    );
    canvas.fill_rect(
        Rect::new(panel.x, panel.y, 1.0, panel.h),
        tokens.outline_variant,
    );

    let title_rect =
        Rect::new(panel.x + 16.0, panel.y + 10.0, panel.w - 32.0, 18.0);
    let title_size = scene.scale.label;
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
        let (bg, fg, enabled) = toolbar_colors(button, scene);
        canvas.fill_rounded_rect(rect, [scene.shape.small; 4], bg);
        if enabled {
            widget::feedback_overlay(
                canvas,
                rect,
                [scene.shape.small; 4],
                tokens,
                scene.buttons.get(button.index()),
            );
        }
        text.draw_centered(
            canvas,
            button.label(),
            rect,
            scene.scale.label_small,
            fg,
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
    let adjust = scene.doc.adjust;
    let value = match slider {
        Slider::Brightness => adjust.brightness,
        Slider::Contrast => adjust.contrast,
        Slider::Saturation => adjust.saturation,
    };

    let label_rect = Rect::new(rect.x, rect.y, rect.w * 0.6, 16.0);
    let small = scene.scale.label_small;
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

    let track = Rect::new(rect.x, rect.bottom() - 10.0, rect.w, 6.0);
    canvas.fill_rounded_rect(track, [3.0; 4], tokens.surface_highest);

    let center = track.center_x();
    let handle_x = track.x + track.w * (value.clamp(-1.0, 1.0) + 1.0) * 0.5;
    let fill = if handle_x >= center {
        Rect::new(center, track.y, handle_x - center, track.h)
    } else {
        Rect::new(handle_x, track.y, center - handle_x, track.h)
    };
    canvas.fill_rounded_rect(fill, [3.0; 4], tokens.primary_container);
    canvas.fill_circle(handle_x, track.center_y(), 6.0, tokens.primary);
}

fn draw_status(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let bar = scene.layout.status;
    // 状态栏与页头、面板同属一层薄板。
    widget::plate(
        canvas,
        bar,
        [0.0; 4],
        tokens,
        tokens.surface_low.with_alpha(PLATE_ALPHA),
    );
    canvas.hline(bar.x, bar.y, bar.w, 1.0, tokens.outline_variant);

    let title = if scene.doc.dirty {
        format!("{} *", scene.doc.title())
    } else {
        scene.doc.title()
    };
    let small = scene.scale.label_small;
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
            message: None,
            buttons: &buttons,
            close: Feedback::REST,
        };
        let mut canvas = Canvas::new(1000, 700);
        let mut text = TextEngine::new("sans-serif", "monospace");
        draw(&mut canvas, &mut text, &scene);
        // 整窗是一块半透明玻璃：四角必须透出桌面，但仍要盖住大部分底色，
        // 否则正文会直接和壁纸内容打架。
        for (x, y) in [(0, 0), (999, 0), (0, 699), (999, 699)] {
            let alpha = canvas.pixel(x, y)[3];
            assert!(alpha > 100 && alpha < 255, "corner {x},{y} alpha {alpha}");
        }
    }
}
