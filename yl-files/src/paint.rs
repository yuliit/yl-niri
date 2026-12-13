//! 文件管理器视图：把 [`Nav`] 的状态画成像素。
//!
//! 绘制与命中测试共用 [`crate::layout`] 的矩形，因此两者不会漂移。这里不持有
//! 任何状态，只做「输入状态、输出像素」，方便将来换 GPU 后端时整层复用。

use std::time::SystemTime;

use yl_core::config::FilesView;
use yl_ui::icon;
use yl_ui::paint::Canvas;
use yl_ui::style::{Shape, Tokens};
use yl_ui::text::TextEngine;
use yl_ui::widget::{self, WidgetState};
use yl_ui::{radius_all, Feedback, FeedbackSet, Rect, TypeScale};

use crate::entry::EntryKind;
use crate::layout::{self, Layout, Place};
use crate::nav::Nav;

const ICON_SIDE: f32 = 22.0;
const GRID_ICON: f32 = 40.0;

/// 一帧所需的全部输入。
pub struct Scene<'a> {
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub scale: TypeScale,
    pub nav: &'a Nav,
    pub layout: Layout,
    pub view: FilesView,
    pub places: &'a [Place],
    pub active_place: Option<usize>,
    pub rows: &'a FeedbackSet,
    pub places_fb: &'a FeedbackSet,
    pub buttons: &'a FeedbackSet,
    pub close: Feedback,
    pub focus_search: bool,
    pub now: SystemTime,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    canvas.clear(scene.tokens.surface);
    draw_toolbar(canvas, text, scene);
    draw_sidebar(canvas, text, scene);
    draw_content(canvas, text, scene);
    draw_status(canvas, text, scene);
}

fn draw_toolbar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let nav = scene.nav;

    nav_button(canvas, layout.back, nav.can_back(), Button::Back, scene, |canvas, rect| {
        icon::back(canvas, rect, t.on_surface);
    });
    nav_button(
        canvas,
        layout.forward,
        nav.can_forward(),
        Button::Forward,
        scene,
        |canvas, rect| {
            icon::chevron_dir(canvas, rect, (1.0, 0.0), t.on_surface);
        },
    );
    nav_button(canvas, layout.up, nav.dir.parent().is_some(), Button::Up, scene, |canvas, rect| {
        icon::chevron_dir(canvas, rect, (0.0, -1.0), t.on_surface);
    });

    let field = layout.search;
    let radii = radius_all(scene.shape.small);
    canvas.fill_rounded_rect(field, radii, t.surface_high);
    if let Some(index) = Button::Search.index() {
        widget::feedback_overlay(canvas, field, radii, t, scene.buttons.get(index));
    }
    if scene.focus_search {
        canvas.stroke_rounded_rect(field, radii, 1.5, t.primary);
    }
    let icon_rect = Rect::new(field.x + 10.0, field.center_y() - 9.0, 18.0, 18.0);
    icon::search(canvas, icon_rect, t.on_surface_variant);
    let text_rect = Rect::new(
        icon_rect.right() + 8.0,
        field.y,
        (field.w - 44.0).max(0.0),
        field.h,
    );
    if nav.filter.is_empty() {
        let placeholder = "搜索当前目录";
        let color = t.on_surface_variant.fade(0.7);
        text.draw_ellipsized(canvas, placeholder, text_rect, scene.scale.body, color);
    } else {
        text.draw_ellipsized(canvas, &nav.filter, text_rect, scene.scale.body, t.on_surface);
    }
    if scene.focus_search {
        let caret_x = text_rect.x
            + text.measure(&nav.filter, scene.scale.body)
            + 1.0;
        let caret = Rect::new(caret_x, text_rect.y + 8.0, 1.5, text_rect.h - 16.0);
        canvas.fill_rect(caret, t.primary);
    }

    let content = widget::icon_button_feedback(canvas, layout.close, t, scene.close);
    icon::close(canvas, content, t.on_surface);
}

fn nav_button(
    canvas: &mut Canvas,
    rect: Rect,
    enabled: bool,
    button: Button,
    scene: &Scene,
    draw_icon: impl Fn(&mut Canvas, Rect),
) {
    if !enabled {
        widget::icon_button(canvas, rect, WidgetState::Disabled, scene.tokens);
        return;
    }
    let feedback = button
        .index()
        .map(|index| scene.buttons.get(index))
        .unwrap_or(Feedback::REST);
    let content = widget::icon_button_feedback(canvas, rect, scene.tokens, feedback);
    draw_icon(canvas, content);
}

fn draw_sidebar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    if layout.sidebar.w <= 0.0 {
        return;
    }
    canvas.fill_rect(layout.sidebar, t.surface_low);

    let rects = layout::place_rects(layout, scene.places.len());
    for (index, place) in scene.places.iter().enumerate() {
        let Some(rect) = rects.get(index).copied() else {
            continue;
        };
        let active = scene.active_place == Some(index);
        if active {
            widget::selected_row(canvas, rect, t, scene.shape);
        } else {
            widget::list_row_feedback(canvas, rect, t, scene.shape, scene.places_fb.get(index));
        }
        let icon_rect = Rect::new(rect.x + 10.0, rect.center_y() - 9.0, 18.0, 18.0);
        let color = if active {
            t.on_primary_container
        } else {
            t.on_surface_variant
        };
        icon::folder(canvas, icon_rect, color);
        let label_rect = Rect::new(
            icon_rect.right() + 10.0,
            rect.y,
            (rect.right() - icon_rect.right() - 20.0).max(0.0),
            rect.h,
        );
        let label_color = if active { t.on_primary_container } else { t.on_surface };
        text.draw_ellipsized(canvas, place.label, label_rect, scene.scale.body, label_color);
    }
}

fn draw_content(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let nav = scene.nav;
    let visible = nav.visible();

    if visible.is_empty() {
        let hint = if nav.filter.is_empty() {
            "此目录为空"
        } else {
            "没有匹配的条目"
        };
        let rect = Rect::new(
            layout.content.x,
            layout.content.center_y() - 12.0,
            layout.content.w,
            24.0,
        );
        text.draw_centered(canvas, hint, rect, scene.scale.body, t.on_surface_variant);
        return;
    }

    match scene.view {
        FilesView::Grid => draw_grid(canvas, text, scene, &visible),
        FilesView::Columns | FilesView::List => draw_list(canvas, text, scene, &visible),
    }
}

fn draw_list(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene, visible: &[usize]) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let nav = scene.nav;
    let rows = layout::visible_rows(layout);
    let first = nav.scroll.floor().max(0.0) as usize;

    for row in first..(first + rows).min(visible.len()) {
        let entry = &nav.entries[visible[row]];
        let rect = layout::row_rect(layout, row, nav.scroll);
        if rect.bottom() < layout.content.y || rect.y > layout.content.bottom() {
            continue;
        }
        let selected = row == nav.cursor;
        if selected {
            widget::selected_row(canvas, rect, t, scene.shape);
        } else {
            widget::list_row_feedback(canvas, rect, t, scene.shape, scene.rows.get(row));
        }

        let icon_rect = Rect::new(rect.x + 12.0, rect.center_y() - ICON_SIDE * 0.5, ICON_SIDE, ICON_SIDE);
        draw_entry_icon(canvas, entry.kind, icon_rect, selected, t);

        let detail = entry.detail(scene.now);
        let detail_color = if selected {
            t.on_primary_container.fade(0.8)
        } else {
            t.on_surface_variant
        };
        let detail_width = text.measure(&detail, scene.scale.label_small);
        let detail_rect = Rect::new(
            rect.right() - detail_width - 12.0,
            rect.y,
            detail_width.max(0.0),
            rect.h,
        );
        text.draw_ellipsized(canvas, &detail, detail_rect, scene.scale.label_small, detail_color);

        let name_x = icon_rect.right() + 12.0;
        let name_width = (detail_rect.x - name_x - 12.0).max(0.0);
        let name_rect = Rect::new(name_x, rect.y, name_width, rect.h);
        let name_color = if selected {
            t.on_primary_container
        } else {
            t.on_surface
        };
        text.draw_ellipsized(canvas, &entry.name, name_rect, scene.scale.body, name_color);
    }
}

fn draw_grid(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene, visible: &[usize]) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let nav = scene.nav;
    let columns = layout::grid_columns(layout);
    let cell_rows = (layout.content.h / layout::CELL_H).floor().max(1.0) as usize;
    let first_row = (nav.scroll.floor().max(0.0) as usize).min(cell_rows - 1);

    for row in first_row..first_row + cell_rows + 1 {
        for column in 0..columns {
            let index = row * columns + column;
            if index >= visible.len() {
                break;
            }
            let entry = &nav.entries[visible[index]];
            let rect = layout::cell_rect(layout, index, nav.scroll, columns);
            if rect.bottom() < layout.content.y || rect.y > layout.content.bottom() {
                continue;
            }
            let selected = index == nav.cursor;
            if selected {
                widget::selected_row(canvas, rect, t, scene.shape);
            } else {
                widget::list_row_feedback(canvas, rect, t, scene.shape, scene.rows.get(index));
            }
            let icon_rect = Rect::new(
                rect.center_x() - GRID_ICON * 0.5,
                rect.y + 12.0,
                GRID_ICON,
                GRID_ICON,
            );
            draw_entry_icon(canvas, entry.kind, icon_rect, selected, t);
            let label_rect = Rect::new(
                rect.x + 6.0,
                icon_rect.bottom() + 6.0,
                (rect.w - 12.0).max(0.0),
                34.0,
            );
            let name_color = if selected {
                t.on_primary_container
            } else {
                t.on_surface
            };
            let name = text.ellipsize(&entry.name, label_rect.w, scene.scale.label_small);
            let baseline = label_rect.y + text.ascent(scene.scale.label_small) + 2.0;
            let width = text.measure(&name, scene.scale.label_small);
            text.draw(
                canvas,
                &name,
                label_rect.x + (label_rect.w - width).max(0.0) * 0.5,
                baseline,
                scene.scale.label_small,
                name_color,
            );
        }
    }
}

fn draw_entry_icon(
    canvas: &mut Canvas,
    kind: EntryKind,
    rect: Rect,
    selected: bool,
    tokens: &Tokens,
) {
    let color = if selected {
        tokens.on_primary_container
    } else {
        match kind {
            EntryKind::Dir => tokens.primary,
            EntryKind::Image => tokens.tertiary,
            EntryKind::Code => tokens.secondary,
            _ => tokens.on_surface_variant,
        }
    };
    match kind {
        EntryKind::Dir => icon::folder(canvas, rect, color),
        EntryKind::Image => icon::image(canvas, rect, color),
        _ => icon::file(canvas, rect, color),
    }
}

fn draw_status(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    canvas.fill_rect(layout.status, t.surface_low);
    canvas.hline(
        layout.status.x,
        layout.status.y,
        layout.status.w,
        1.0,
        t.outline_variant,
    );

    let nav = scene.nav;
    let path = nav.dir.display().to_string();
    let left = Rect::new(
        layout.status.x + 12.0,
        layout.status.y,
        (layout.status.w * 0.6).max(0.0),
        layout.status.h,
    );
    text.draw_ellipsized(canvas, &path, left, scene.scale.label_small, t.on_surface_variant);

    let right_text = match &nav.message {
        Some(message) => message.clone(),
        None => format!("{} 项", nav.visible_len()),
    };
    let width = text.measure(&right_text, scene.scale.label_small);
    let right = Rect::new(
        (layout.status.right() - width - 12.0).max(0.0),
        layout.status.y,
        width,
        layout.status.h,
    );
    let color = if nav.message.is_some() {
        t.error
    } else {
        t.on_surface_variant
    };
    text.draw_ellipsized(canvas, &right_text, right, scene.scale.label_small, color);
}

/// 命中测试：返回 `(行号, 位置号)`。行号是「可见条目」下标，与 [`Nav::cursor`] 同一坐标系。
pub fn hit(
    layout: &Layout,
    nav: &Nav,
    view: FilesView,
    places: usize,
    x: f32,
    y: f32,
) -> Hit {
    let mut hit = Hit::default();
    if layout.back.contains(x, y) {
        hit.button = Some(Button::Back);
        return hit;
    }
    if layout.forward.contains(x, y) {
        hit.button = Some(Button::Forward);
        return hit;
    }
    if layout.up.contains(x, y) {
        hit.button = Some(Button::Up);
        return hit;
    }
    if layout.search.contains(x, y) {
        hit.button = Some(Button::Search);
        return hit;
    }
    if layout.sidebar.w > 0.0 && layout.sidebar.contains(x, y) {
        for (index, rect) in layout::place_rects(layout, places).iter().enumerate() {
            if rect.contains(x, y) {
                hit.place = Some(index);
                return hit;
            }
        }
        return hit;
    }
    if layout.content.contains(x, y) {
        match view {
            FilesView::Grid => {
                let columns = layout::grid_columns(layout);
                let local_y = y - layout.content.y - layout::PAD + nav.scroll * layout::CELL_H;
                let local_x = x - layout.content.x - layout::PAD;
                if local_y >= 0.0 && local_x >= 0.0 {
                    let row = (local_y / layout::CELL_H).floor() as usize;
                    let column = (local_x / layout::CELL_W).floor() as usize;
                    if column < columns {
                        let index = row * columns + column;
                        if index < nav.visible_len() {
                            hit.row = Some(index);
                        }
                    }
                }
            }
            _ => {
                let local = y - layout.content.y - layout::PAD + nav.scroll * layout::ROW_H;
                if local >= 0.0 {
                    let row = (local / layout::ROW_H).floor() as usize;
                    if row < nav.visible_len() {
                        hit.row = Some(row);
                    }
                }
            }
        }
    }
    hit
}

/// 命中结果。同一位置可能同时命中行与按钮，这里按优先级只留一个。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hit {
    pub row: Option<usize>,
    pub place: Option<usize>,
    pub button: Option<Button>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Back,
    Forward,
    Up,
    Search,
}

impl Button {
    /// 工具栏按钮全集，反馈进度按下标索引。
    pub const ALL: [Button; 4] = [Button::Back, Button::Forward, Button::Up, Button::Search];

    /// 在 [`Self::ALL`] 中的下标，未收录的按钮返回 `None`。
    pub fn index(self) -> Option<usize> {
        Self::ALL.iter().position(|item| *item == self)
    }
}