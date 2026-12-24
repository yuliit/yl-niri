//! 编辑器视图：行号、语法着色、选区与光标。
//!
//! 只读地消费 [`Buffer`]，所有修改都发生在 `buffer` 模块，绘制层不会意外改状态。

use yl_ui::chrome::{self, ChromeScene};
use yl_ui::paint::Canvas;
use yl_ui::style::{Shape, Tokens};
use yl_ui::text::TextEngine;
use yl_ui::{widget, Color, Feedback, TypeRole, TypeScale};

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
    /// 输入法正在拼写的串，画在光标右侧。
    pub preedit: &'a str,
    pub close: Feedback,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    // 整窗是一块实心的 M3 表面：页头、行号槽与状态栏作为薄板压在其上。
    canvas.clear(Color::TRANSPARENT);
    let bounds = canvas.bounds();
    widget::window_glass(canvas, bounds, scene.tokens);
    draw_toolbar(canvas, text, scene);
    draw_gutter(canvas, text, scene);
    draw_current_line(canvas, scene);
    draw_selection(canvas, scene);
    draw_text(canvas, text, scene);
    draw_preedit(canvas, text, scene);
    draw_cursor(canvas, scene);
    draw_status(canvas, text, scene);
}

fn draw_toolbar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let chrome = scene.layout.chrome;
    let bar = chrome.bar;
    let title = if scene.buffer.dirty {
        format!("{} *", scene.buffer.title())
    } else {
        scene.buffer.title()
    };
    let path = scene
        .buffer
        .path
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| String::from("未指定路径"));
    // 页头、标题、副标题、关闭按钮全部交给统一外壳，与其它窗口同一份实现。
    chrome::draw(
        canvas,
        text,
        &chrome,
        &ChromeScene {
            title: &title,
            icon: Some("note"),
            subtitle: Some(&path),
            close: scene.close,
            tokens: t,
            shape: scene.shape,
            scale: &scene.scale,
        },
    );

    // 提示文字占用外壳为标题预留的右侧区域，不会压到标题上。
    let hint = format!("{} · Ctrl+S 保存", scene.language.name());
    let right = chrome.close.x - chrome.spec.pad;
    let hint_rect = yl_ui::Rect::new(
        (right - chrome.spec.right_inset).max(bar.x + chrome.spec.pad),
        bar.y,
        chrome.spec.right_inset,
        bar.h,
    );
    let hint_size = scene.scale.role(TypeRole::BodySmall);
    let baseline = hint_rect.y
        + (hint_rect.h + text.ascent(hint_size) - text.descent(hint_size))
            * 0.5;
    text.draw_mono(
        canvas,
        &hint,
        hint_rect.x,
        baseline,
        hint_size,
        t.on_surface_variant,
        false,
    );
}

fn draw_gutter(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    // 行号槽是一列竖长的薄板：与页头同一种材质，靠明度差和正文分界。
    widget::plate(canvas, layout.gutter, [0.0; 4], t, t.surface_low);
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
    // 当前行用一层很淡的高亮带，不能盖成实心色块，否则会挡住代码文字。
    canvas.fill_rect(rect, scene.tokens.surface_high);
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

/// 预编辑串：从光标处往右排，底下一条细线表示「还没定稿」。
///
/// 光标由 [`draw_cursor`] 画在整串末尾，所以这里不再额外让开 2px：让开反而
/// 会在串首和光标之间留一道缝，看起来像文字排在了光标后面。
fn draw_preedit(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    if scene.preedit.is_empty() {
        return;
    }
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
    let baseline = y
        + (layout.line_h + text.ascent(FONT_SIZE) - text.descent(FONT_SIZE))
            * 0.5;
    text.draw_mono(
        canvas,
        scene.preedit,
        x,
        baseline,
        FONT_SIZE,
        scene.tokens.on_surface,
        true,
    );
    let width = scene.preedit.chars().count() as f32 * layout.advance;
    canvas.fill_rect(
        yl_ui::Rect::new(x, y + layout.line_h - 1.0, width, 1.0),
        scene.tokens.primary,
    );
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
    // 拼写期间光标跟在预编辑串末尾：串是从光标处往右排的，不往后挪这一段，
    // 竖条就会压在拼音首字母上，屏幕上看起来就是「文字在光标后面」。
    let advance = scene.preedit.chars().count() as f32 * layout.advance;
    let (x, y) = layout::cursor_pixel(layout, scene.buffer);
    let rect = yl_ui::Rect::new(x + advance, y, 2.0, layout.line_h);
    canvas.fill_rect(rect, scene.tokens.primary);
}

fn draw_status(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let bar = scene.layout.status;
    // 状态栏同样是压在整窗表面上的薄板，与页头、行号槽同材质。
    widget::plate(canvas, bar, [0.0; 4], t, t.surface_low);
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
    let status_size = scene.scale.role(TypeRole::BodySmall);
    text.draw_ellipsized(
        canvas,
        &info,
        left,
        status_size,
        t.on_surface_variant,
    );

    if let Some(message) = scene.message {
        let right = yl_ui::Rect::new(
            bar.x + bar.w * 0.5,
            bar.y,
            (bar.w * 0.5 - 14.0).max(0.0),
            bar.h,
        );
        text.draw_ellipsized(canvas, message, right, status_size, t.primary);
    }
}
