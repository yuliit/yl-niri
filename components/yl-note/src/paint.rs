//! 编辑器视图：工具栏、标签轨道、行号、语法着色、选区与光标。
//!
//! 只读地消费 [`Buffer`] 与各控件的反馈进度，所有修改都发生在 `buffer` /
//! `app` 模块，绘制层不会意外改状态。

use yl_ui::field::Field;
use yl_ui::paint::Canvas;
use yl_ui::style::{Shape, Tokens};
use yl_ui::text::TextEngine;
use yl_ui::{
    icon, radius_all, widget, ButtonVariant, Color, FeedbackSet, Rect,
    TypeRole, TypeScale, WidgetState,
};

use yl_core::config::ThemeMode;

use crate::buffer::{Buffer, Encoding, LineEnding, Pos};
use crate::highlight::{self, Language, Token};
use crate::layout::{self, Layout};
use crate::slots;

/// 正文默认字号：首次打开与「字体大小」的基准。
pub const DEFAULT_FONT_SIZE: f32 = 14.0;

/// 展开中的菜单。
pub struct MenuView {
    /// 是左侧「文件」下拉还是右侧功能面板。
    pub kind: layout::MenuKind,
    /// 抽屉进度：`0` 完全收起，`1` 完全就位。
    pub progress: f32,
    /// 「文件」下拉各条目是否可点，下标与 [`layout::FILE_ENTRIES`] 一致。
    pub enabled: Vec<bool>,
    /// 当前主题模式，用于点亮对应的图标。
    pub theme: ThemeMode,
    pub font_size: f32,
    pub encoding: Encoding,
    pub language: Language,
    pub eol: LineEnding,
    /// 行距档位。
    pub line_spacing: layout::LineSpacing,
    /// Tab 键插入的空格数。
    pub indent: usize,
    /// 行号、当前行高亮、状态栏、只读四个开关的当前态。
    pub gutter: bool,
    pub highlight_line: bool,
    pub status_bar: bool,
    pub read_only: bool,
    /// 开关行的滑轨进度，下标同 [`layout::ViewControl::index`]。
    pub switches: Vec<f32>,
    /// 展开中的下拉控件。
    pub option: Option<layout::ViewControl>,
}

/// 展开中的查找栏。
pub struct SearchView<'a> {
    pub find: &'a Field,
    pub replace: &'a Field,
    pub replace_mode: bool,
    pub replace_focus: bool,
}

/// 路径输入对话框。
pub struct DialogView<'a> {
    pub title: &'a str,
    pub field: &'a Field,
    pub hint: &'a str,
    pub confirm: &'a str,
    pub caret_on: bool,
}

/// 关闭前的未保存确认框。
pub struct ConfirmView {
    /// 正文：说明哪个文件有未保存的修改。
    pub body: String,
}

pub struct Scene<'a> {
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub scale: TypeScale,
    pub layout: Layout,
    /// 正文字号：行高与等宽步进都由它派生。
    pub font_size: f32,
    pub buffer: &'a Buffer,
    /// 全部标签的标题，含未保存星号。
    pub tabs: Vec<String>,
    pub active: usize,
    pub language: Language,
    pub status: &'a str,
    pub message: Option<&'a str>,
    /// 输入法正在拼写的串，画在光标右侧。
    pub preedit: &'a str,
    pub caret_on: bool,
    /// 是否绘制当前行高亮带。
    pub highlight_line: bool,
    pub buttons: &'a FeedbackSet,
    pub menu: Option<MenuView>,
    pub search: Option<SearchView<'a>>,
    pub dialog: Option<DialogView<'a>>,
    pub confirm: Option<ConfirmView>,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    // 整窗是一块实心的 M3 表面：页头、行号槽与状态栏作为薄板压在其上。
    canvas.clear(Color::TRANSPARENT);
    let bounds = canvas.bounds();
    widget::window_glass(canvas, bounds, scene.tokens);
    draw_toolbar(canvas, text, scene);
    draw_tabs(canvas, text, scene);
    draw_search(canvas, text, scene);
    draw_gutter(canvas, text, scene);
    draw_current_line(canvas, scene);
    draw_selection(canvas, scene);
    draw_text(canvas, text, scene);
    draw_preedit(canvas, text, scene);
    draw_cursor(canvas, scene);
    draw_status(canvas, text, scene);
    draw_menu(canvas, text, scene);
    draw_dialog(canvas, text, scene);
    draw_confirm(canvas, text, scene);
}

fn draw_toolbar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let bar = layout.toolbar;
    // 页头是压在整窗表面上的一层薄板：材质与其它窗口一致。
    canvas.fill_rect(bar, t.surface_low);
    canvas.hline(bar.x, bar.bottom() - 1.0, bar.w, 1.0, t.outline_variant);

    let size = scene.scale.role(TypeRole::BodySmall);

    // 「文件」：图标、文字与下拉箭头都在同一枚按钮里。
    let content = widget::button_feedback(
        canvas,
        layout.file,
        t,
        scene.shape,
        ButtonVariant::Text,
        scene.buttons.get(slots::FILE),
    );
    let icon_side = 16.0;
    let label = "文件";
    let label_w = text.measure(label, size);
    let chev_side = 14.0;
    let gap = 4.0;
    let total = icon_side + gap + label_w + gap + chev_side;
    let mut x = content.x + ((content.w - total) * 0.5).max(0.0);
    let cy = content.center_y();
    let file_open = matches!(scene.menu.as_ref(), Some(menu) if menu.kind == layout::MenuKind::File);
    let file_color = match file_open {
        true => t.primary,
        false => t.on_surface,
    };
    icon::file(
        canvas,
        Rect::new(x, cy - icon_side * 0.5, icon_side, icon_side),
        file_color,
    );
    x += icon_side + gap;
    let baseline =
        content.y + (content.h + text.ascent(size) - text.descent(size)) * 0.5;
    text.draw(canvas, label, x, baseline, size, file_color);
    x += label_w + gap;
    icon::chevron_dir(
        canvas,
        Rect::new(x, cy - chev_side * 0.5, chev_side, chev_side),
        (0.0, 1.0),
        file_color,
    );

    // 新建标签页。
    let plus_content = widget::icon_button_feedback(
        canvas,
        layout.newtab,
        t,
        scene.buttons.get(slots::NEW_TAB),
    );
    icon::plus(canvas, plus_content, t.on_surface);

    // 标题落在窗口正中；有未保存修改时带星号。
    let title = if scene.buffer.dirty {
        format!("{} *", scene.buffer.title())
    } else {
        scene.buffer.title()
    };
    text.draw_centered(
        canvas,
        &title,
        layout.title,
        scene.scale.role(TypeRole::WindowTitle),
        t.on_surface,
    );

    // 功能菜单：展开时点亮主色。
    let menu_content = widget::icon_button_feedback(
        canvas,
        layout.menu,
        t,
        scene.buttons.get(slots::MENU),
    );
    let menu_color = match scene.menu.as_ref() {
        Some(menu) if menu.kind == layout::MenuKind::View => t.primary,
        _ => t.on_surface_variant,
    };
    icon::menu(canvas, menu_content, menu_color);

    let close_content = widget::icon_button_feedback(
        canvas,
        layout.close,
        t,
        scene.buttons.get(slots::CLOSE),
    );
    icon::close(canvas, close_content, t.on_surface_variant);
}

fn draw_tabs(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(strip) = scene.layout.tabs else {
        return;
    };
    let t = scene.tokens;
    widget::plate(canvas, strip, [0.0; 4], t, t.surface_low);
    canvas.hline(
        strip.x,
        strip.bottom() - 1.0,
        strip.w,
        1.0,
        t.outline_variant,
    );

    let size = scene.scale.role(TypeRole::BodySmall);
    for (index, rect) in layout::tab_rects(&scene.layout, scene.tabs.len())
        .into_iter()
        .enumerate()
    {
        let active = index == scene.active;
        let radii = widget::radius_of(rect.w, rect.h);
        if active {
            canvas.fill_rounded_rect(rect, radii, t.surface_high);
        }
        widget::feedback_overlay(
            canvas,
            rect,
            radii,
            t,
            scene.buttons.get(slots::TAB + index),
        );

        let close = Rect::new(
            rect.right() - layout::TAB_CLOSE_W,
            rect.y,
            layout::TAB_CLOSE_W,
            rect.h,
        );
        let label_rect = Rect::new(
            rect.x + 12.0,
            rect.y,
            (rect.w - layout::TAB_CLOSE_W - 16.0).max(0.0),
            rect.h,
        );
        let color = match active {
            true => t.on_surface,
            false => t.on_surface_variant,
        };
        let title = scene.tabs.get(index).map(|s| s.as_str()).unwrap_or("");
        text.draw_ellipsized(canvas, title, label_rect, size, color);

        let close_content = widget::icon_button_feedback(
            canvas,
            close,
            t,
            scene.buttons.get(slots::TAB_CLOSE + index),
        );
        icon::close(canvas, close_content, t.on_surface_variant);
    }
}

fn draw_search(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let (Some(bar), Some(view)) = (scene.layout.search, &scene.search) else {
        return;
    };
    let Some(found) = layout::search_slots(&scene.layout, view.replace_mode)
    else {
        return;
    };
    let t = scene.tokens;
    widget::plate(canvas, bar, [0.0; 4], t, t.surface_low);
    canvas.hline(bar.x, bar.bottom() - 1.0, bar.w, 1.0, t.outline_variant);

    let body = scene.scale.role(TypeRole::Body);

    let find_content =
        widget::search_field(canvas, found.find, t, !view.replace_focus);
    if view.find.is_empty() {
        text.draw_ellipsized(
            canvas,
            "查找",
            find_content,
            body,
            t.on_surface_variant.fade(0.7),
        );
    } else {
        view.find.draw(
            canvas,
            text,
            find_content,
            body,
            t,
            scene.caret_on && !view.replace_focus,
        );
    }

    if view.replace_mode {
        let replace_content =
            widget::search_field(canvas, found.replace, t, view.replace_focus);
        if view.replace.is_empty() {
            text.draw_ellipsized(
                canvas,
                "替换为",
                replace_content,
                body,
                t.on_surface_variant.fade(0.7),
            );
        } else {
            view.replace.draw(
                canvas,
                text,
                replace_content,
                body,
                t,
                scene.caret_on && view.replace_focus,
            );
        }
    }

    let prev = widget::icon_button_feedback(
        canvas,
        found.prev,
        t,
        scene.buttons.get(slots::SEARCH),
    );
    icon::chevron_dir(canvas, prev, (0.0, -1.0), t.on_surface_variant);
    let next = widget::icon_button_feedback(
        canvas,
        found.next,
        t,
        scene.buttons.get(slots::SEARCH + 1),
    );
    icon::chevron_dir(canvas, next, (0.0, 1.0), t.on_surface_variant);

    if view.replace_mode {
        let one = widget::button_feedback(
            canvas,
            found.replace_one,
            t,
            scene.shape,
            ButtonVariant::Text,
            scene.buttons.get(slots::SEARCH + 2),
        );
        text.draw_centered(canvas, "替换", one, body, t.on_surface);
        let all = widget::button_feedback(
            canvas,
            found.replace_all,
            t,
            scene.shape,
            ButtonVariant::Tonal,
            scene.buttons.get(slots::SEARCH + 3),
        );
        text.draw_centered(canvas, "全部替换", all, body, t.primary);
    }

    let close = widget::icon_button_feedback(
        canvas,
        found.close,
        t,
        scene.buttons.get(slots::SEARCH + 4),
    );
    icon::close(canvas, close, t.on_surface_variant);
}

fn draw_gutter(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    if layout.gutter.w <= 0.0 {
        return;
    }
    // 行号槽是一列竖长的薄板：与页头同一种材质，靠明度差和正文分界。
    widget::plate(canvas, layout.gutter, [0.0; 4], t, t.surface_low);
    canvas.fill_rect(
        Rect::new(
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
            + (rect.h + text.ascent(scene.font_size)
                - text.descent(scene.font_size))
                * 0.5;
        let color = if line == scene.buffer.cursor.line {
            t.on_surface
        } else {
            t.on_surface_variant.fade(0.75)
        };
        text.draw_mono(
            canvas,
            &number,
            x,
            baseline,
            scene.font_size,
            color,
            true,
        );
    }
}

fn draw_current_line(canvas: &mut Canvas, scene: &Scene) {
    if !scene.highlight_line {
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
        let content = scene.buffer.line(line);
        let from = if line == start.line { start.col } else { 0 };
        let to = if line == end.line {
            end.col
        } else {
            scene.buffer.line_len(line) + 1
        };
        let left = layout::cols_advance(layout, content, from);
        let right = layout::cols_advance(layout, content, to);
        let x = rect.x + left;
        let width = (right - left).max(layout.advance);
        canvas.fill_rect(
            Rect::new(x, rect.y, width, rect.h),
            t.primary.fade(0.22),
        );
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
            + (rect.h + text.ascent(scene.font_size)
                - text.descent(scene.font_size))
                * 0.5;
        let content = scene.buffer.line(line);
        let spans = highlight::spans(content, scene.language);
        let chars: Vec<char> = content.chars().collect();

        for span in spans {
            let piece: String = chars[span.start..span.end].iter().collect();
            let x = rect.x + layout::cols_advance(layout, content, span.start);
            let color = token_color(span.token, t);
            text.draw_mono(
                canvas,
                &piece,
                x,
                baseline,
                scene.font_size,
                color,
                true,
            );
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
        + (layout.line_h + text.ascent(scene.font_size)
            - text.descent(scene.font_size))
            * 0.5;
    text.draw_mono(
        canvas,
        scene.preedit,
        x,
        baseline,
        scene.font_size,
        scene.tokens.on_surface,
        true,
    );
    let width = layout::str_advance(layout, scene.preedit);
    canvas.fill_rect(
        Rect::new(x, y + layout.line_h - 1.0, width, 1.0),
        scene.tokens.primary,
    );
}

fn draw_cursor(canvas: &mut Canvas, scene: &Scene) {
    if !scene.caret_on {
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
    // 拼写期间光标跟在预编辑串末尾：串是从光标处往右排的，不往后挪这一段，
    // 竖条就会压在拼音首字母上，屏幕上看起来即「文字在光标后面」。
    let advance = layout::str_advance(layout, scene.preedit);
    let (x, y) = layout::cursor_pixel(layout, scene.buffer);
    let rect = Rect::new(x + advance, y, 2.0, layout.line_h);
    canvas.fill_rect(rect, scene.tokens.primary);
}

fn draw_status(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let bar = scene.layout.status;
    if bar.h <= 0.0 {
        return;
    }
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
    let left = Rect::new(bar.x + 14.0, bar.y, (bar.w * 0.5).max(0.0), bar.h);
    let status_size = scene.scale.role(TypeRole::BodySmall);
    text.draw_ellipsized(
        canvas,
        &info,
        left,
        status_size,
        t.on_surface_variant,
    );

    if let Some(message) = scene.message {
        let right = Rect::new(
            bar.x + bar.w * 0.5,
            bar.y,
            (bar.w * 0.5 - 14.0).max(0.0),
            bar.h,
        );
        text.draw_ellipsized(canvas, message, right, status_size, t.primary);
    }
}

/// 菜单：卡片从触发按钮那一侧滑入，被卡片自身裁掉的部分即抽屉过程。
fn draw_menu(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(view) = &scene.menu else {
        return;
    };
    match view.kind {
        layout::MenuKind::File => draw_file_menu(canvas, text, scene, view),
        layout::MenuKind::View => draw_view_panel(canvas, text, scene, view),
    }
}

/// 左侧「文件」下拉。
fn draw_file_menu(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    view: &MenuView,
) {
    let t = scene.tokens;
    let geometry = layout::file_menu(&scene.layout);
    let shift = -(1.0 - view.progress.clamp(0.0, 1.0)) * geometry.card.h;

    let previous = canvas.clip();
    canvas.set_clip(Some(previous.intersect(geometry.card)));
    let card = Rect::new(
        geometry.card.x,
        geometry.card.y + shift,
        geometry.card.w,
        geometry.card.h,
    );
    widget::menu_surface(canvas, card, t, scene.shape);

    for divider in &geometry.dividers {
        let rect =
            Rect::new(divider.x, divider.y + shift, divider.w, divider.h);
        widget::divider(canvas, rect, t);
    }

    let size = scene.scale.role(TypeRole::Body);
    for (index, entry) in layout::FILE_ENTRIES.iter().enumerate() {
        let Some(row) = geometry.rows.get(index).copied() else {
            continue;
        };
        let row = Rect::new(row.x, row.y + shift, row.w, row.h);
        let enabled = view.enabled.get(index).copied().unwrap_or(true);
        if enabled {
            widget::feedback_overlay(
                canvas,
                row,
                radius_all(widget::radius(row.w, row.h)),
                t,
                scene.buttons.get(slots::FILE_ITEM + index),
            );
        }
        let color = match enabled {
            true => t.on_surface,
            false => t.on_surface.fade(0.38),
        };
        let label_rect =
            Rect::new(row.x + 12.0, row.y, (row.w - 24.0).max(0.0), row.h);
        text.draw_ellipsized(canvas, entry.label, label_rect, size, color);
    }
    canvas.set_clip(Some(previous));
}

/// 右侧功能面板：主题图标、字号滑块、下拉行与开关行。
fn draw_view_panel(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    view: &MenuView,
) {
    let t = scene.tokens;
    let panel = layout::view_panel(&scene.layout);
    let shift = -(1.0 - view.progress.clamp(0.0, 1.0)) * panel.card.h;

    let previous = canvas.clip();
    let mut area = panel.card;
    let options = view.option.map(|control| {
        let geometry = layout::option_panel(&scene.layout, control);
        area = area.union(geometry.card);
        (control, geometry)
    });
    canvas.set_clip(Some(previous.intersect(area)));

    let card = Rect::new(
        panel.card.x,
        panel.card.y + shift,
        panel.card.w,
        panel.card.h,
    );
    widget::menu_surface(canvas, card, t, scene.shape);

    let divider = Rect::new(
        panel.divider.x,
        panel.divider.y + shift,
        panel.divider.w,
        panel.divider.h,
    );
    widget::divider(canvas, divider, t);

    let size = scene.scale.role(TypeRole::Body);
    let value_size = scene.scale.role(TypeRole::BodySmall);

    text.draw_ellipsized(
        canvas,
        "主题",
        Rect::new(
            panel.theme_label.x + 12.0,
            panel.theme_label.y + shift,
            (panel.theme_label.w - 24.0).max(0.0),
            panel.theme_label.h,
        ),
        value_size,
        t.on_surface,
    );

    for (index, mode) in THEME_MODES.into_iter().enumerate() {
        let swatch = Rect::new(
            panel.theme_swatches[index].x,
            panel.theme_swatches[index].y + shift,
            panel.theme_swatches[index].w,
            panel.theme_swatches[index].h,
        );
        widget::feedback_overlay(
            canvas,
            swatch,
            radius_all(layout::THEME_RADIUS),
            t,
            scene.buttons.get(slots::THEME + index),
        );
        draw_theme_icon(canvas, swatch, mode, view.theme == mode, t);
    }

    text.draw_ellipsized(
        canvas,
        "字号",
        Rect::new(
            panel.font_label.x,
            panel.font_label.y + shift,
            panel.font_label.w,
            panel.font_label.h,
        ),
        size,
        t.on_surface,
    );
    text.draw_right(
        canvas,
        &format!("{}", view.font_size.round() as i32),
        Rect::new(
            panel.font_value.x,
            panel.font_value.y + shift,
            panel.font_value.w,
            panel.font_value.h,
        ),
        value_size,
        t.on_surface_variant,
    );
    let slider = Rect::new(
        panel.slider.x,
        panel.slider.y + shift,
        panel.slider.w,
        panel.slider.h,
    );
    widget::feedback_overlay(
        canvas,
        slider,
        radius_all(slider.h * 0.5),
        t,
        scene.buttons.get(slots::SLIDER),
    );
    widget::slider(
        canvas,
        slider,
        font_ratio(view.font_size),
        WidgetState::Rest,
        t,
    );

    let rows_divider = Rect::new(
        panel.rows_divider.x,
        panel.rows_divider.y + shift,
        panel.rows_divider.w,
        panel.rows_divider.h,
    );
    widget::divider(canvas, rows_divider, t);

    for (index, control) in layout::ViewControl::ALL.into_iter().enumerate() {
        let row = Rect::new(
            panel.rows[index].x,
            panel.rows[index].y + shift,
            panel.rows[index].w,
            panel.rows[index].h,
        );
        widget::feedback_overlay(
            canvas,
            row,
            radius_all(widget::radius(row.w, row.h)),
            t,
            scene.buttons.get(slots::ROW + index),
        );
        let track = widget::switch_track(row);
        let label_w = match control.is_select() {
            true => row.w - 24.0,
            false => track.x - 8.0 - (row.x + 12.0),
        };
        let label_rect =
            Rect::new(row.x + 12.0, row.y, label_w.max(0.0), row.h);
        text.draw_ellipsized(
            canvas,
            control.label(),
            label_rect,
            size,
            t.on_surface,
        );
        match control.is_select() {
            true => {
                draw_select_row(canvas, text, view, control, row, value_size, t)
            }
            false => {
                let on_t = view.switches.get(index).copied().unwrap_or(0.0);
                widget::switch(canvas, track, on_t, WidgetState::Rest, t);
            }
        }
    }

    if panel.toggles_divider.w > 0.0 {
        let toggles = Rect::new(
            panel.toggles_divider.x,
            panel.toggles_divider.y + shift,
            panel.toggles_divider.w,
            panel.toggles_divider.h,
        );
        widget::divider(canvas, toggles, t);
    }

    if let Some((control, geometry)) = options {
        draw_options(canvas, text, scene, view, control, &geometry, shift);
    }
    canvas.set_clip(Some(previous));
}

/// 下拉行右侧的当前值、箭头，以及展开时的强调色。
fn draw_select_row(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    view: &MenuView,
    control: layout::ViewControl,
    row: Rect,
    value_size: f32,
    t: &Tokens,
) {
    let open = view.option == Some(control);
    let arrow = 12.0;
    let arrow_rect = Rect::new(
        row.right() - 12.0 - arrow,
        row.center_y() - arrow * 0.5,
        arrow,
        arrow,
    );
    let value = control_value(view, control);
    let value_rect = Rect::new(
        row.x + 12.0,
        row.y,
        (row.w - 24.0 - arrow - 8.0).max(0.0),
        row.h,
    );
    let color = match open {
        true => t.primary,
        false => t.on_surface_variant,
    };
    text.draw_right(canvas, &value, value_rect, value_size, color);
    let dir = match open {
        true => std::f32::consts::FRAC_PI_2 * 3.0,
        false => std::f32::consts::FRAC_PI_2,
    };
    icon::chevron(canvas, arrow_rect, dir, color);
}

/// 下拉展开的选项面板。
fn draw_options(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    view: &MenuView,
    control: layout::ViewControl,
    geometry: &layout::OptionGeometry,
    shift: f32,
) {
    let t = scene.tokens;
    let card = Rect::new(
        geometry.card.x,
        geometry.card.y + shift,
        geometry.card.w,
        geometry.card.h,
    );
    widget::menu_surface(canvas, card, t, scene.shape);

    let size = scene.scale.role(TypeRole::Body);
    let current = control_index(view, control);
    let base = slots::OPTION + control.index() * slots::MAX_OPTION;
    for (index, row) in geometry.rows.iter().enumerate() {
        let row = Rect::new(row.x, row.y + shift, row.w, row.h);
        widget::feedback_overlay(
            canvas,
            row,
            radius_all(widget::radius(row.w, row.h)),
            t,
            scene.buttons.get(base + index),
        );
        let label_rect =
            Rect::new(row.x + 12.0, row.y, (row.w - 36.0).max(0.0), row.h);
        let color = match index == current {
            true => t.primary,
            false => t.on_surface,
        };
        text.draw_ellipsized(
            canvas,
            control.option_label(index),
            label_rect,
            size,
            color,
        );
        if index == current {
            let side = 14.0;
            icon::check(
                canvas,
                Rect::new(
                    row.right() - 12.0 - side,
                    row.center_y() - side * 0.5,
                    side,
                    side,
                ),
                t.primary,
            );
        }
    }
}

const THEME_MODES: [ThemeMode; 3] =
    [ThemeMode::Auto, ThemeMode::Light, ThemeMode::Dark];

/// 三态主题色块：跟随系统为斜切的白黑两半，浅色纯白，深色纯黑。
///
/// 选中态是描边加右下角的对号徽标，与 GNOME 的配色选择一致。
fn draw_theme_icon(
    canvas: &mut Canvas,
    rect: Rect,
    mode: ThemeMode,
    selected: bool,
    t: &Tokens,
) {
    let radii = radius_all(layout::THEME_RADIUS);
    match mode {
        ThemeMode::Light => canvas.fill_rounded_rect(rect, radii, Color::WHITE),
        ThemeMode::Dark => canvas.fill_rounded_rect(rect, radii, Color::BLACK),
        ThemeMode::Auto => canvas.paint_rect(rect, |x, y| {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let coverage = swatch_coverage(rect, px, py);
            if coverage <= 0.0 {
                return None;
            }
            // 斜线到像素的纵向距离即覆盖率，白黑两半因此不会出现锯齿。
            let diagonal =
                (px - rect.x) / rect.w + (py - rect.y) / rect.h - 1.0;
            let len =
                rect.w * rect.h / (rect.w * rect.w + rect.h * rect.h).sqrt();
            let t = (diagonal * len + 0.5).clamp(0.0, 1.0);
            let level = (255.0 * (1.0 - t)).round() as u8;
            let color = Color::rgb(level, level, level);
            Some((color, coverage))
        }),
    }
    canvas.stroke_rounded_rect(rect, radii, 1.0, t.outline.with_alpha(0.6));
    if selected {
        canvas.stroke_rounded_rect(rect, radii, 2.0, t.primary);
        let badge = 20.0;
        let bx = rect.right() - badge * 0.5;
        let by = rect.bottom() - badge * 0.5;
        canvas.fill_circle(bx, by, badge * 0.5, t.primary);
        let glyph = badge * 0.6;
        icon::check(
            canvas,
            Rect::new(bx - glyph * 0.5, by - glyph * 0.5, glyph, glyph),
            t.on_primary,
        );
    }
}

/// 圆角矩形色块在像素中心 `(px, py)` 的覆盖率。
fn swatch_coverage(rect: Rect, px: f32, py: f32) -> f32 {
    let radius = layout::THEME_RADIUS;
    let half_w = (rect.w * 0.5 - radius).max(0.0);
    let half_h = (rect.h * 0.5 - radius).max(0.0);
    let qx = (px - rect.center_x()).abs() - half_w;
    let qy = (py - rect.center_y()).abs() - half_h;
    let outside =
        (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0)).sqrt();
    let dist = outside + qx.max(qy).min(0.0) - radius;
    (0.5 - dist).clamp(0.0, 1.0)
}

/// 字号在档位区间中的相对位置。
fn font_ratio(size: f32) -> f32 {
    let last = layout::FONT_SIZES.len() - 1;
    let index = layout::FONT_SIZES
        .iter()
        .position(|value| size <= *value)
        .unwrap_or(last);
    index as f32 / last as f32
}

fn control_value(view: &MenuView, control: layout::ViewControl) -> String {
    match control {
        layout::ViewControl::Encoding => view.encoding.name().to_string(),
        layout::ViewControl::Language => view.language.name().to_string(),
        layout::ViewControl::Eol => view.eol.label().to_string(),
        layout::ViewControl::LineSpacing => {
            view.line_spacing.name().to_string()
        }
        layout::ViewControl::Indent => format!("{} 空格", view.indent),
        _ => String::new(),
    }
}

fn control_index(view: &MenuView, control: layout::ViewControl) -> usize {
    match control {
        layout::ViewControl::Encoding => Encoding::ALL
            .iter()
            .position(|value| *value == view.encoding),
        layout::ViewControl::Language => Language::ALL
            .iter()
            .position(|value| *value == view.language),
        layout::ViewControl::Eol => {
            LineEnding::ALL.iter().position(|value| *value == view.eol)
        }
        layout::ViewControl::LineSpacing => layout::LineSpacing::ALL
            .iter()
            .position(|value| *value == view.line_spacing),
        layout::ViewControl::Indent => layout::INDENTS
            .iter()
            .position(|value| *value == view.indent),
        _ => None,
    }
    .unwrap_or(0)
}

/// 另存为对话框：遮罩 + 卡片 + 路径输入框 + 取消 / 保存。
fn draw_dialog(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(view) = &scene.dialog else {
        return;
    };
    let t = scene.tokens;
    let bounds = canvas.bounds();
    let dialog = layout::dialog(bounds.w, bounds.h);

    canvas.fill_rect(bounds, t.on_surface.fade(0.32));
    let radii = radius_all(widget::radius(dialog.card.w, dialog.card.h));
    canvas.fill_rounded_rect(dialog.card, radii, t.surface_high);
    canvas.stroke_rounded_rect(dialog.card, radii, 1.0, t.outline_variant);

    text.draw_ellipsized(
        canvas,
        view.title,
        dialog.title,
        scene.scale.role(TypeRole::SectionTitle),
        t.on_surface,
    );

    let field = widget::text_field(
        canvas,
        dialog.field,
        WidgetState::Rest,
        t,
        scene.shape,
        true,
    );
    view.field.draw(
        canvas,
        text,
        field,
        scene.scale.role(TypeRole::Body),
        t,
        view.caret_on,
    );

    text.draw_ellipsized(
        canvas,
        view.hint,
        dialog.hint,
        scene.scale.role(TypeRole::BodySmall),
        t.on_surface_variant,
    );

    let cancel = widget::button_feedback(
        canvas,
        dialog.cancel,
        t,
        scene.shape,
        ButtonVariant::Text,
        scene.buttons.get(slots::DIALOG),
    );
    text.draw_centered(
        canvas,
        "取消",
        cancel,
        scene.scale.role(TypeRole::Body),
        t.on_surface_variant,
    );

    let confirm = widget::button_feedback(
        canvas,
        dialog.confirm,
        t,
        scene.shape,
        ButtonVariant::Tonal,
        scene.buttons.get(slots::DIALOG + 1),
    );
    text.draw_centered(
        canvas,
        view.confirm,
        confirm,
        scene.scale.role(TypeRole::Body),
        t.primary,
    );
}

/// 未保存确认框：遮罩 + 卡片 + 取消 / 放弃 / 保存。
fn draw_confirm(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(view) = &scene.confirm else {
        return;
    };
    let t = scene.tokens;
    let bounds = canvas.bounds();
    let dialog = layout::confirm_dialog(bounds.w, bounds.h);

    canvas.fill_rect(bounds, t.on_surface.fade(0.32));
    let radii = radius_all(widget::radius(dialog.card.w, dialog.card.h));
    canvas.fill_rounded_rect(dialog.card, radii, t.surface_high);
    canvas.stroke_rounded_rect(dialog.card, radii, 1.0, t.outline_variant);

    text.draw_ellipsized(
        canvas,
        "未保存的修改",
        dialog.title,
        scene.scale.role(TypeRole::SectionTitle),
        t.on_surface,
    );
    text.draw_ellipsized(
        canvas,
        &view.body,
        dialog.body,
        scene.scale.role(TypeRole::BodySmall),
        t.on_surface_variant,
    );

    let cancel = widget::button_feedback(
        canvas,
        dialog.cancel,
        t,
        scene.shape,
        ButtonVariant::Text,
        scene.buttons.get(slots::DIALOG),
    );
    text.draw_centered(
        canvas,
        "取消",
        cancel,
        scene.scale.role(TypeRole::Body),
        t.on_surface_variant,
    );

    let discard = widget::button_feedback(
        canvas,
        dialog.discard,
        t,
        scene.shape,
        ButtonVariant::Text,
        scene.buttons.get(slots::DIALOG + 1),
    );
    text.draw_centered(
        canvas,
        "放弃",
        discard,
        scene.scale.role(TypeRole::Body),
        t.error,
    );

    let save = widget::button_feedback(
        canvas,
        dialog.save,
        t,
        scene.shape,
        ButtonVariant::Tonal,
        scene.buttons.get(slots::DIALOG + 2),
    );
    text.draw_centered(
        canvas,
        "保存",
        save,
        scene.scale.role(TypeRole::Body),
        t.primary,
    );
}
