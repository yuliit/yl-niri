//! 编辑器视图：行号、语法着色、选区与光标。
//!
//! 只读地消费 [`Buffer`]，所有修改都发生在 `buffer` 模块，绘制层不会意外改状态。

use yl_ui::paint::Canvas;
use yl_ui::style::{
    Shape, Tokens, CHIP_ALPHA, PLATE_ALPHA, WINDOW_ALPHA, WINDOW_GRAIN,
};
use yl_ui::text::TextEngine;
use yl_ui::{icon, widget, Color, Feedback, TypeScale};

use crate::buffer::{Buffer, Pos};
use crate::highlight::{self, Language, Token};
use crate::layout::{self, Layout};

pub const FONT_SIZE: f32 = 14.0;

pub struct Scene<'a> {
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub scale: TypeScale,
    pub layout: Layout,
    pub buffer: &'a Buffer,
    pub language: Language,
    pub status: &'a str,
    pub message: Option<&'a str>,
    pub close: Feedback,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    // 整窗是一块磨砂玻璃：清成透明后铺半透明渐变与颗粒，
    // 页头、行号槽与状态栏再作为薄板压在这层玻璃上。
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
    draw_gutter(canvas, text, scene);
    draw_current_line(canvas, scene);
    draw_selection(canvas, scene);
    draw_text(canvas, text, scene);
    draw_cursor(canvas, scene);
    draw_status(canvas, text, scene);
}

fn draw_toolbar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let bar = scene.layout.toolbar;
    // 页头是压在整窗玻璃上的薄板，底边仍留一道细线作为分界。
    widget::plate(
        canvas,
        bar,
        [0.0; 4],
        t,
        t.surface_low.with_alpha(PLATE_ALPHA),
    );
    canvas.hline(bar.x, bar.bottom() - 1.0, bar.w, 1.0, t.outline_variant);

    let title = if scene.buffer.dirty {
        format!("{} *", scene.buffer.title())
    } else {
        scene.buffer.title()
    };
    let rect = yl_ui::Rect::new(
        bar.x + 14.0,
        bar.y + 8.0,
        (bar.w * 0.6).max(0.0),
        20.0,
    );
    text.draw_ellipsized(canvas, &title, rect, scene.scale.title, t.on_surface);

    let path = scene
        .buffer
        .path
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| String::from("未指定路径"));
    let rect = yl_ui::Rect::new(rect.x, rect.bottom() + 1.0, rect.w, 16.0);
    text.draw_ellipsized(
        canvas,
        &path,
        rect,
        scene.scale.label_small,
        t.on_surface_variant,
    );

    let hint = format!("{} · Ctrl+S 保存", scene.language.name());
    let hint_rect = yl_ui::Rect::new(
        (bar.right() - bar.w * 0.34 - 14.0).max(bar.x + 14.0),
        bar.y,
        (bar.w * 0.34).max(0.0),
        bar.h,
    );
    let baseline = hint_rect.y
        + (hint_rect.h + text.ascent(scene.scale.label_small)
            - text.descent(scene.scale.label_small))
            * 0.5;
    text.draw_mono(
        canvas,
        &hint,
        hint_rect.x,
        baseline,
        scene.scale.label_small,
        t.on_surface_variant,
        false,
    );

    let content = widget::icon_button_feedback(
        canvas,
        scene.layout.close,
        t,
        scene.close,
    );
    icon::close(canvas, content, t.on_surface);
}

fn draw_gutter(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    // 行号槽是一列竖长的薄板：与页头同一种材质，靠明度差和正文分界。
    widget::plate(
        canvas,
        layout.gutter,
        [0.0; 4],
        t,
        t.surface_low.with_alpha(PLATE_ALPHA),
    );
    canvas.fill_rect(
        yl_ui::Rect::new(
            layout.gutter.right() - 1.0,
            layout.gutter.y,
            1.0,
            layout.gutter.h,
        ),
        t.outline_variant,
    );

    let first = scene.buffer.scroll_line;
    let last = (first + layout.rows).min(scene.buffer.line_count());
    for line in first..last {
        let row = line - first;
        let rect = layout::line_rect(layout, row);
        let number = format!("{}", line + 1);
        let width = number.chars().count() as f32 * layout.advance;
        let x = layout.gutter.right() - layout::GUTTER_GAP - width;
        let baseline = rect.y
            + (rect.h + text.ascent(FONT_SIZE) - text.descent(FONT_SIZE)) * 0.5;
        let color = if line == scene.buffer.cursor.line {
            t.on_surface
        } else {
            t.on_surface_variant.fade(0.75)
        };
        text.draw_mono(canvas, &number, x, baseline, FONT_SIZE, color, true);
    }
}

fn draw_current_line(canvas: &mut Canvas, scene: &Scene) {
    let layout = &scene.layout;
    let row = scene
        .buffer
        .cursor
        .line
        .saturating_sub(scene.buffer.scroll_line);
    if row >= layout.rows {
        return;
    }
    let rect = layout::line_rect(layout, row);
    // 当前行用一层很淡的高亮带，不能盖成实心色块，否则会挡住玻璃透光。
    canvas.fill_rect(rect, scene.tokens.surface_high.with_alpha(CHIP_ALPHA));
}

fn draw_selection(canvas: &mut Canvas, scene: &Scene) {
    let Some((start, end)) = scene.buffer.selection() else {
        return;
    };
    let layout = &scene.layout;
    let t = scene.tokens;
    let first = scene.buffer.scroll_line;
    let last = (first + layout.rows).min(scene.buffer.line_count());
    for line in first.max(start.line)..last.min(end.line + 1) {
        let row = line - first;
        let rect = layout::line_rect(layout, row);
        let from = if line == start.line { start.col } else { 0 };
        let to = if line == end.line {
            end.col
        } else {
            scene.buffer.line_len(line) + 1
        };
        let x = rect.x + from as f32 * layout.advance;
        let width = (to.saturating_sub(from)) as f32 * layout.advance;
        let band =
            yl_ui::Rect::new(x, rect.y, width.max(layout.advance), rect.h);
        canvas.fill_rect(band, t.primary.fade(0.22));
    }
}

fn draw_text(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let layout = &scene.layout;
    let t = scene.tokens;
    let first = scene.buffer.scroll_line;
    let last = (first + layout.rows).min(scene.buffer.line_count());

    for line in first..last {
        let row = line - first;
        let rect = layout::line_rect(layout, row);
        let baseline = rect.y
            + (rect.h + text.ascent(FONT_SIZE) - text.descent(FONT_SIZE)) * 0.5;
        let content = scene.buffer.line(line);
        let spans = highlight::spans(content, scene.language);
        let chars: Vec<char> = content.chars().collect();

        for span in spans {
            let piece: String = chars[span.start..span.end].iter().collect();
            let x = rect.x + span.start as f32 * layout.advance;
            let color = token_color(span.token, t);
            text.draw_mono(canvas, &piece, x, baseline, FONT_SIZE, color, true);
        }
    }
}

fn token_color(token: Token, t: &Tokens) -> Color {
    match token {
        Token::Plain => t.on_surface,
        Token::Keyword => t.primary,
        Token::Str => t.tertiary,
        Token::Comment => t.on_surface_variant.fade(0.7),
        Token::Number => t.secondary,
        Token::Literal => t.secondary,
    }
}

fn draw_cursor(canvas: &mut Canvas, scene: &Scene) {
    let layout = &scene.layout;
    let row = scene
        .buffer
        .cursor
        .line
        .saturating_sub(scene.buffer.scroll_line);
    if row >= layout.rows {
        return;
    }
    let (x, y) = layout::cursor_pixel(layout, scene.buffer);
    let rect = yl_ui::Rect::new(x, y, 2.0, layout.line_h);
    canvas.fill_rect(rect, scene.tokens.primary);
}

fn draw_status(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let bar = scene.layout.status;
    // 状态栏同样是压在整窗玻璃上的薄板，与页头、行号槽同材质。
    widget::plate(
        canvas,
        bar,
        [0.0; 4],
        t,
        t.surface_low.with_alpha(PLATE_ALPHA),
    );
    canvas.hline(bar.x, bar.y, bar.w, 1.0, t.outline_variant);

    let cursor: Pos = scene.buffer.cursor;
    let info = format!(
        "第 {} 行，第 {} 列 · {} · 共 {} 行",
        cursor.line + 1,
        cursor.col + 1,
        scene.language.name(),
        scene.buffer.line_count()
    );
    let left =
        yl_ui::Rect::new(bar.x + 14.0, bar.y, (bar.w * 0.5).max(0.0), bar.h);
    text.draw_ellipsized(
        canvas,
        &info,
        left,
        scene.scale.label_small,
        t.on_surface_variant,
    );

    if let Some(message) = scene.message {
        let right = yl_ui::Rect::new(
            bar.x + bar.w * 0.5,
            bar.y,
            (bar.w * 0.5 - 14.0).max(0.0),
            bar.h,
        );
        text.draw_ellipsized(
            canvas,
            message,
            right,
            scene.scale.label_small,
            t.primary,
        );
    }
}
