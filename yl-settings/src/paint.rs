//! 设置视图：把页面与行状态画成像素。
//!
//! 与文件管理器一致，绘制不持有状态；值由调用方从配置文件读好后传进来。

use yl_ui::icon;
use yl_ui::paint::Canvas;
use yl_ui::style::{Shape, Tokens};
use yl_ui::text::TextEngine;
use yl_ui::widget::{self, WidgetState};
use yl_ui::{radius_all, Rect};

use crate::layout::{self, Layout};
use crate::model::{Kind, Page, PageIcon, Value, PAGES};

const TITLE_SIZE: f32 = 20.0;
const LABEL_SIZE: f32 = 13.5;
const HINT_SIZE: f32 = 11.5;
const NAV_SIZE: f32 = 13.0;

pub struct Scene<'a> {
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub layout: Layout,
    pub page_index: usize,
    pub values: &'a [Value],
    pub hover_page: Option<usize>,
    pub hover_row: Option<usize>,
    pub focus_row: Option<usize>,
    pub scroll: f32,
    pub status: &'a str,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    canvas.clear(scene.tokens.surface);
    draw_header(canvas, text, scene);
    draw_sidebar(canvas, text, scene);
    draw_rows(canvas, text, scene);
    draw_footer(canvas, text, scene);
}

fn draw_header(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let page = &PAGES[scene.page_index];
    canvas.fill_rect(layout.header, t.surface_low);
    canvas.hline(
        layout.header.x,
        layout.header.bottom() - 1.0,
        layout.header.w,
        1.0,
        t.outline_variant,
    );

    let title_rect = Rect::new(
        layout.content.x + layout::PAD,
        layout.header.y + 12.0,
        (layout.content.w - layout::PAD * 2.0).max(0.0),
        28.0,
    );
    text.draw_ellipsized(canvas, page.title, title_rect, TITLE_SIZE, t.on_surface);
    let subtitle_rect = Rect::new(
        title_rect.x,
        title_rect.bottom(),
        title_rect.w,
        18.0,
    );
    text.draw_ellipsized(
        canvas,
        "改动写入 ~/.config/yl-niri/config.toml",
        subtitle_rect,
        HINT_SIZE,
        t.on_surface_variant,
    );
}

fn draw_sidebar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    if layout.sidebar.w <= 0.0 {
        return;
    }
    canvas.fill_rect(layout.sidebar, t.surface_low);
    let rects = layout::nav_rects(layout, PAGES.len());
    for (index, page) in PAGES.iter().enumerate() {
        let Some(rect) = rects.get(index).copied() else {
            continue;
        };
        let active = index == scene.page_index;
        if active {
            widget::selected_row(canvas, rect, t, scene.shape);
        } else if scene.hover_page == Some(index) {
            widget::list_row(canvas, rect, WidgetState::Hover, t, scene.shape);
        }
        let icon_rect = Rect::new(rect.x + 12.0, rect.center_y() - 9.0, 18.0, 18.0);
        let color = if active {
            t.on_primary_container
        } else {
            t.on_surface_variant
        };
        draw_page_icon(canvas, page.icon, icon_rect, color);
        let label_rect = Rect::new(
            icon_rect.right() + 10.0,
            rect.y,
            (rect.right() - icon_rect.right() - 20.0).max(0.0),
            rect.h,
        );
        let label_color = if active {
            t.on_primary_container
        } else {
            t.on_surface
        };
        text.draw_ellipsized(canvas, page.title, label_rect, NAV_SIZE, label_color);
    }
}

fn draw_page_icon(canvas: &mut Canvas, icon_kind: PageIcon, rect: Rect, color: yl_ui::Color) {
    match icon_kind {
        PageIcon::Theme => icon::moon(canvas, rect, color),
        PageIcon::Wallpaper => icon::image(canvas, rect, color),
        PageIcon::Bar => icon::list_view(canvas, rect, color),
        PageIcon::Layout => icon::grid_view(canvas, rect, color),
        PageIcon::Input => icon::keyboard(canvas, rect, color),
        PageIcon::Term => icon::terminal(canvas, rect, color),
        PageIcon::Notify => icon::bell(canvas, rect, color),
        PageIcon::Idle => icon::lock(canvas, rect, color),
        PageIcon::Night => icon::brightness(canvas, rect, color),
        PageIcon::Files => icon::folder(canvas, rect, color),
        PageIcon::Settings => icon::settings(canvas, rect, color),
        PageIcon::About => icon::info(canvas, rect, color),
    }
}

fn draw_rows(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let page: &Page = &PAGES[scene.page_index];
    let rows = layout::visible_rows(layout);
    let first = scene.scroll.floor().max(0.0) as usize;

    for index in first..(first + rows).min(page.rows.len()) {
        let row = page.rows[index];
        let value = scene.values.get(index).cloned().unwrap_or(Value::Bool(false));
        let rect = layout::row_rect(layout, index, scene.scroll);
        if rect.bottom() < layout.content.y || rect.y > layout.content.bottom() {
            continue;
        }
        if scene.focus_row == Some(index) {
            widget::list_row(canvas, rect, WidgetState::Focus, t, scene.shape);
        } else if scene.hover_row == Some(index) {
            widget::list_row(canvas, rect, WidgetState::Hover, t, scene.shape);
        }

        let control = layout::control_rect(rect);
        let text_right = control.x - 12.0;
        let label_rect = Rect::new(
            rect.x + 12.0,
            rect.y + 12.0,
            (text_right - rect.x - 24.0).max(0.0),
            20.0,
        );
        text.draw_ellipsized(canvas, row.label, label_rect, LABEL_SIZE, t.on_surface);

        let hint_text = format!("{} · {}", row.hint, value.text(row.kind));
        let hint_rect = Rect::new(
            label_rect.x,
            label_rect.bottom() + 2.0,
            label_rect.w,
            18.0,
        );
        text.draw_ellipsized(canvas, &hint_text, hint_rect, HINT_SIZE, t.on_surface_variant);

        draw_control(canvas, text, row.kind, &value, control, scene);
    }
}

fn draw_control(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    kind: Kind,
    value: &Value,
    rect: Rect,
    scene: &Scene,
) {
    let t = scene.tokens;
    match (kind, value) {
        (Kind::Toggle, Value::Bool(on)) => {
            let side = rect.h.min(rect.w * 0.5);
            let switch_rect = Rect::new(
                rect.right() - side,
                rect.center_y() - side * 0.5,
                side,
                side,
            );
            widget::switch(canvas, switch_rect, if *on { 1.0 } else { 0.0 }, WidgetState::Rest, t);
        }
        (Kind::Int { .. } | Kind::Float { .. }, Value::Number(_)) => {
            let track = layout::slider_track(rect);
            widget::slider(canvas, track, value.ratio(kind), WidgetState::Rest, t);
        }
        (Kind::Choice { .. }, Value::Choice { .. }) => {
            let chip_rect = Rect::new(rect.x, rect.center_y() - 16.0, rect.w, 32.0);
            let radii = radius_all(scene.shape.pill(chip_rect.h));
            canvas.fill_rounded_rect(chip_rect, radii, t.surface_high);
            let label = value.text(kind);
            let label_rect = Rect::new(
                chip_rect.x + 12.0,
                chip_rect.y,
                (chip_rect.w - 36.0).max(0.0),
                chip_rect.h,
            );
            text.draw_ellipsized(canvas, &label, label_rect, LABEL_SIZE, t.on_surface);
            let chevron = Rect::new(
                chip_rect.right() - 26.0,
                chip_rect.center_y() - 8.0,
                16.0,
                16.0,
            );
            icon::chevron(canvas, chevron, std::f32::consts::FRAC_PI_2, t.on_surface_variant);
        }
        _ => {}
    }
}

fn draw_footer(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    canvas.fill_rect(layout.footer, t.surface_low);
    canvas.hline(
        layout.footer.x,
        layout.footer.y,
        layout.footer.w,
        1.0,
        t.outline_variant,
    );
    let rect = Rect::new(
        layout.footer.x + 12.0,
        layout.footer.y,
        (layout.footer.w - 24.0).max(0.0),
        layout.footer.h,
    );
    text.draw_ellipsized(canvas, scene.status, rect, HINT_SIZE, t.on_surface_variant);
}

/// 命中结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hit {
    pub page: Option<usize>,
    pub row: Option<usize>,
    /// 是否落在控件区（滑块需要按 x 位置取值）。
    pub control: bool,
}

pub fn hit(layout: &Layout, pages: usize, scroll: f32, x: f32, y: f32) -> Hit {
    let mut hit = Hit::default();
    if layout.sidebar.w > 0.0 && layout.sidebar.contains(x, y) {
        for (index, rect) in layout::nav_rects(layout, pages).iter().enumerate() {
            if rect.contains(x, y) {
                hit.page = Some(index);
                return hit;
            }
        }
        return hit;
    }
    if layout.content.contains(x, y) {
        let local = y - layout.content.y - layout::PAD + scroll * layout::ROW_H;
        if local >= 0.0 {
            let row = (local / layout::ROW_H).floor() as usize;
            let rect = layout::row_rect(layout, row, scroll);
            if rect.contains(x, y) {
                hit.row = Some(row);
                hit.control = layout::control_rect(rect).contains(x, y);
            }
        }
    }
    hit
}

/// 滑块点击位置换算成 0..=1。
pub fn ratio_at(layout: &Layout, row: usize, scroll: f32, x: f32) -> f32 {
    let rect = layout::row_rect(layout, row, scroll);
    let track = layout::slider_track(layout::control_rect(rect));
    if track.w <= 0.0 {
        return 0.0;
    }
    ((x - track.x) / track.w).clamp(0.0, 1.0)
}