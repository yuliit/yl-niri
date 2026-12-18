//! 文件管理器视图：把 [`Nav`] 的状态画成像素。
//!
//! 绘制与命中测试共用 [`crate::layout`] 的矩形，因此两者不会漂移。这里不持有
//! 任何状态，只做「输入状态、输出像素」，方便将来换 GPU 后端时整层复用。

use std::time::SystemTime;

use yl_core::config::FilesView;
use yl_ui::icon;
use yl_ui::paint::Canvas;
use yl_ui::style::{
    Shape, Tokens, CHIP_ALPHA, PLATE_ALPHA, WINDOW_ALPHA, WINDOW_GRAIN,
};
use yl_ui::text::TextEngine;
use yl_ui::widget::{self, ButtonVariant, WidgetState};
use yl_ui::{
    radius_all, slide_rect, Color, Feedback, FeedbackSet, Rect, TypeScale,
};

use crate::entry::EntryKind;
use crate::layout::{self, Layout, Place};
use crate::nav::Nav;
use crate::prompt::Prompt;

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
    /// 侧栏选中高亮块的滑动位置，单位是「第几项」，可能是小数。
    /// `None` 表示当前目录不在快捷入口里，高亮块整体隐藏。
    pub place_pill: Option<f32>,
    pub rows: &'a FeedbackSet,
    pub places_fb: &'a FeedbackSet,
    pub buttons: &'a FeedbackSet,
    pub close: Feedback,
    /// 打开中的确认框；`None` 表示没有。
    pub prompt: Option<&'a Prompt>,
    /// 确认框两个按钮的反馈进度：0 取消、1 确定。
    pub dialog_fb: &'a FeedbackSet,
    pub focus_search: bool,
    pub now: SystemTime,
    /// 右键菜单；`None` 表示没有打开。
    pub menu: Option<MenuView<'a>>,
}

/// 右键菜单的绘制输入：几何、各项展示信息与反馈进度。
pub struct MenuView<'a> {
    pub geometry: &'a layout::Menu,
    pub items: &'a [MenuItemView],
    pub feedback: &'a FeedbackSet,
}

/// 菜单一项的展示信息：危险项用错误色，不可用的项压暗。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuItemView {
    pub label: &'static str,
    pub danger: bool,
    pub enabled: bool,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    // 整窗是一块磨砂玻璃：清成透明后铺半透明渐变与颗粒，
    // 桌面从窗口后面透出来，页头与侧栏再作为薄板压在这层玻璃上。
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
    draw_address(canvas, text, scene);
    draw_sidebar(canvas, text, scene);
    draw_content(canvas, text, scene);
    draw_status(canvas, text, scene);
    draw_menu(canvas, text, scene);
    draw_dialog(canvas, text, scene);
}

fn draw_toolbar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let nav = scene.nav;

    nav_button(
        canvas,
        layout.back,
        nav.can_back(),
        Button::Back,
        scene,
        |canvas, rect| {
            icon::back(canvas, rect, t.on_surface);
        },
    );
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
    nav_button(
        canvas,
        layout.up,
        nav.dir.parent().is_some(),
        Button::Up,
        scene,
        |canvas, rect| {
            icon::chevron_dir(canvas, rect, (0.0, -1.0), t.on_surface);
        },
    );

    let field = layout.search;
    let radii = radius_all(scene.shape.small);
    // 搜索框是压在整窗玻璃上的内层控件：用薄于整窗的透明度，
    // 否则它会读成一块贴在玻璃上的实心色块。
    canvas.fill_rounded_rect(
        field,
        radii,
        t.surface_high.with_alpha(CHIP_ALPHA),
    );
    if let Some(index) = Button::Search.index() {
        widget::feedback_overlay(
            canvas,
            field,
            radii,
            t,
            scene.buttons.get(index),
        );
    }
    if scene.focus_search {
        widget::focus_ring(canvas, field, scene.shape, t);
    }
    let icon_rect =
        Rect::new(field.x + 10.0, field.center_y() - 9.0, 18.0, 18.0);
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
        text.draw_ellipsized(
            canvas,
            placeholder,
            text_rect,
            scene.scale.body,
            color,
        );
    } else {
        text.draw_ellipsized(
            canvas,
            &nav.filter,
            text_rect,
            scene.scale.body,
            t.on_surface,
        );
    }
    if scene.focus_search {
        let caret_x =
            text_rect.x + text.measure(&nav.filter, scene.scale.body) + 1.0;
        let caret =
            Rect::new(caret_x, text_rect.y + 8.0, 1.5, text_rect.h - 16.0);
        canvas.fill_rect(caret, t.primary);
    }

    // 操作按钮：新建与显示开关永远可用，重命名与删除需要先选中条目。
    let selected = nav.current().is_some();
    nav_button(
        canvas,
        layout.new_folder,
        true,
        Button::NewFolder,
        scene,
        |canvas, rect| {
            icon::plus(canvas, rect, t.on_surface);
        },
    );
    nav_button(
        canvas,
        layout.rename,
        selected,
        Button::Rename,
        scene,
        |canvas, rect| {
            icon::pencil(canvas, rect, t.on_surface);
        },
    );
    nav_button(
        canvas,
        layout.delete,
        selected,
        Button::Delete,
        scene,
        |canvas, rect| {
            icon::trash(canvas, rect, t.on_surface);
        },
    );
    nav_button(
        canvas,
        layout.hidden,
        true,
        Button::Hidden,
        scene,
        |canvas, rect| {
            // 开启时图标换成主色，一眼看出隐藏项正在显示。
            let color = match nav.show_hidden {
                true => t.primary,
                false => t.on_surface,
            };
            icon::eye(canvas, rect, color);
        },
    );

    let content =
        widget::icon_button_feedback(canvas, layout.close, t, scene.close);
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
    let content =
        widget::icon_button_feedback(canvas, rect, scene.tokens, feedback);
    draw_icon(canvas, content);
}

/// 地址栏：把当前目录的路径摊开显示，和系统文件管理器的地址条一致。
///
/// 路径按可用宽度先做「从头部省略」的面包屑压缩，再交给 `ellipsize` 兜底，
/// 这样深层目录里最后一级名字几乎总能保住。
fn draw_address(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let rect = scene.layout.address;
    if rect.w <= 0.0 {
        return;
    }
    let radii = radius_all(scene.shape.small);
    canvas.fill_rounded_rect(
        rect,
        radii,
        t.surface_high.with_alpha(CHIP_ALPHA),
    );
    canvas.stroke_rounded_rect(rect, radii, 1.0, t.outline_variant.fade(0.5));
    let icon_rect = Rect::new(rect.x + 10.0, rect.center_y() - 9.0, 18.0, 18.0);
    icon::folder(canvas, icon_rect, t.on_surface_variant);
    let text_rect = Rect::new(
        icon_rect.right() + 10.0,
        rect.y,
        (rect.right() - icon_rect.right() - 22.0).max(0.0),
        rect.h,
    );
    // 用 10 个「m」的平均宽度做保守估算，字符预算宁可少给也不会溢出。
    let average =
        (text.measure("mmmmmmmmmm", scene.scale.body) / 10.0).max(1.0);
    let budget = (text_rect.w / average).max(4.0) as usize;
    let crumb = layout::breadcrumb(&scene.nav.dir, budget);
    text.draw_ellipsized(
        canvas,
        &crumb,
        text_rect,
        scene.scale.body,
        t.on_surface,
    );
}

fn draw_sidebar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    if layout.sidebar.w <= 0.0 {
        return;
    }
    // 侧栏是压在整窗玻璃上的薄板：用薄板透明度，才能透出窗口后面的桌面。
    widget::plate(
        canvas,
        layout.sidebar,
        [0.0; 4],
        t,
        t.surface_low.with_alpha(PLATE_ALPHA),
    );

    let rects = layout::place_rects(layout, scene.places.len());
    // 高亮块先铺底：位置按滑动进度插值，切换快捷入口时在两项之间连续移动。
    let pill = scene
        .place_pill
        .and_then(|position| slide_rect(&rects, position));
    if let Some(pill) = pill {
        canvas.fill_rounded_rect(
            pill,
            radius_all(scene.shape.small),
            t.primary_container,
        );
    }
    for (index, place) in scene.places.iter().enumerate() {
        let Some(rect) = rects.get(index).copied() else {
            continue;
        };
        let active = scene.active_place == Some(index);
        if !active {
            widget::list_row_feedback(
                canvas,
                rect,
                t,
                scene.shape,
                scene.places_fb.get(index),
            );
        }
        // 高亮块覆盖到哪，图标与文字就亮到哪：过渡期间两项同时处于中间色。
        let emphasis = match scene.place_pill {
            Some(position) => {
                (1.0 - (position - index as f32).abs()).clamp(0.0, 1.0)
            }
            None => 0.0,
        };
        let icon_rect =
            Rect::new(rect.x + 10.0, rect.center_y() - 9.0, 18.0, 18.0);
        let color = t.on_surface_variant.lerp(t.on_primary_container, emphasis);
        icon::folder(canvas, icon_rect, color);
        let label_rect = Rect::new(
            icon_rect.right() + 10.0,
            rect.y,
            (rect.right() - icon_rect.right() - 20.0).max(0.0),
            rect.h,
        );
        let label_color = t.on_surface.lerp(t.on_primary_container, emphasis);
        text.draw_ellipsized(
            canvas,
            place.label,
            label_rect,
            scene.scale.body,
            label_color,
        );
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
        text.draw_centered(
            canvas,
            hint,
            rect,
            scene.scale.body,
            t.on_surface_variant,
        );
        return;
    }

    match scene.view {
        FilesView::Grid => draw_grid(canvas, text, scene, &visible),
        FilesView::Columns | FilesView::List => {
            draw_list(canvas, text, scene, &visible)
        }
    }
}

fn draw_list(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    visible: &[usize],
) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let nav = scene.nav;
    let rows = layout::visible_rows(layout);
    let first = nav.scroll.floor().max(0.0) as usize;

    for row in first..(first + rows).min(visible.len()) {
        let entry = &nav.entries[visible[row]];
        let rect = layout::row_rect(layout, row, nav.scroll);
        if rect.bottom() < layout.content.y || rect.y > layout.content.bottom()
        {
            continue;
        }
        let selected = row == nav.cursor;
        if selected {
            widget::selected_row(canvas, rect, t, scene.shape);
        } else {
            widget::list_row_feedback(
                canvas,
                rect,
                t,
                scene.shape,
                scene.rows.get(row),
            );
        }

        let icon_rect = Rect::new(
            rect.x + 12.0,
            rect.center_y() - ICON_SIDE * 0.5,
            ICON_SIDE,
            ICON_SIDE,
        );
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
        text.draw_ellipsized(
            canvas,
            &detail,
            detail_rect,
            scene.scale.label_small,
            detail_color,
        );

        let name_x = icon_rect.right() + 12.0;
        let name_width = (detail_rect.x - name_x - 12.0).max(0.0);
        let name_rect = Rect::new(name_x, rect.y, name_width, rect.h);
        let name_color = if selected {
            t.on_primary_container
        } else {
            t.on_surface
        };
        text.draw_ellipsized(
            canvas,
            &entry.name,
            name_rect,
            scene.scale.body,
            name_color,
        );
    }
}

fn draw_grid(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    visible: &[usize],
) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let nav = scene.nav;
    let columns = layout::grid_columns(layout);
    let cell_rows =
        (layout.content.h / layout::CELL_H).floor().max(1.0) as usize;
    let first_row = (nav.scroll.floor().max(0.0) as usize).min(cell_rows - 1);

    for row in first_row..first_row + cell_rows + 1 {
        for column in 0..columns {
            let index = row * columns + column;
            if index >= visible.len() {
                break;
            }
            let entry = &nav.entries[visible[index]];
            let rect = layout::cell_rect(layout, index, nav.scroll, columns);
            if rect.bottom() < layout.content.y
                || rect.y > layout.content.bottom()
            {
                continue;
            }
            let selected = index == nav.cursor;
            if selected {
                widget::selected_row(canvas, rect, t, scene.shape);
            } else {
                widget::list_row_feedback(
                    canvas,
                    rect,
                    t,
                    scene.shape,
                    scene.rows.get(index),
                );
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
            let name = text.ellipsize(
                &entry.name,
                label_rect.w,
                scene.scale.label_small,
            );
            let baseline =
                label_rect.y + text.ascent(scene.scale.label_small) + 2.0;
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
    // 状态栏与侧栏同一种薄板材质，底边不再用硬色块收尾。
    widget::plate(
        canvas,
        layout.status,
        [0.0; 4],
        t,
        t.surface_low.with_alpha(PLATE_ALPHA),
    );
    canvas.hline(
        layout.status.x,
        layout.status.y,
        layout.status.w,
        1.0,
        t.outline_variant,
    );

    let nav = scene.nav;
    // 路径已经由地址栏承担，状态栏左侧改为「选中项」，避免同一信息出现两次。
    let left_text = match nav.current() {
        Some(entry) => format!("已选择：{}", entry.name),
        None => format!("{} 项", nav.visible_len()),
    };
    let left = Rect::new(
        layout.status.x + 12.0,
        layout.status.y,
        (layout.status.w * 0.6).max(0.0),
        layout.status.h,
    );
    text.draw_ellipsized(
        canvas,
        &left_text,
        left,
        scene.scale.label_small,
        t.on_surface_variant,
    );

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
    text.draw_ellipsized(
        canvas,
        &right_text,
        right,
        scene.scale.label_small,
        color,
    );
}

/// 右键菜单：投影 + 卡片 + 若干可点项。
///
/// 菜单画在窗口内部，是同一张画布上的浮层，因此不需要额外的子表面，
/// 也就不必处理焦点转移与点击穿透。
fn draw_menu(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(ref view) = scene.menu else {
        return;
    };
    let t = scene.tokens;
    let shape = scene.shape;
    let geometry = view.geometry;
    let radii = radius_all(shape.medium);
    // 浮层必须与底下的列表拉开层次：投影压住内容，卡片近乎不透明。
    canvas.soft_shadow(
        geometry.card,
        radii,
        18.0,
        6.0,
        t.on_surface.fade(0.28),
    );
    canvas.fill_rounded_rect(
        geometry.card,
        radii,
        t.surface_high.with_alpha(0.96),
    );
    canvas.stroke_rounded_rect(geometry.card, radii, 1.0, t.outline_variant);
    for (index, item) in view.items.iter().enumerate() {
        let Some(rect) = geometry.items.get(index).copied() else {
            continue;
        };
        if item.enabled {
            widget::feedback_overlay(
                canvas,
                rect,
                radius_all(shape.small),
                t,
                view.feedback.get(index),
            );
        }
        let color = match (item.enabled, item.danger) {
            (false, _) => t.on_surface.fade(0.38),
            (true, true) => t.error,
            (true, false) => t.on_surface,
        };
        let label_rect =
            Rect::new(rect.x + 12.0, rect.y, (rect.w - 24.0).max(0.0), rect.h);
        text.draw_ellipsized(
            canvas,
            item.label,
            label_rect,
            scene.scale.body,
            color,
        );
    }
}

/// 确认框：遮罩 + 卡片 + 输入框 + 两个按钮。
///
/// 遮罩把焦点收拢到框上，点击卡片外的区域由事件层处理成取消。
fn draw_dialog(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(prompt) = scene.prompt else {
        return;
    };
    let t = scene.tokens;
    let shape = scene.shape;
    let dialog = &scene.layout.dialog;

    let bounds = canvas.bounds();
    canvas.fill_rect(bounds, t.on_surface.fade(0.32));

    canvas.fill_rounded_rect(
        dialog.card,
        radius_all(shape.large),
        t.surface_high,
    );
    canvas.stroke_rounded_rect(
        dialog.card,
        radius_all(shape.large),
        1.0,
        t.outline_variant,
    );

    text.draw_ellipsized(
        canvas,
        prompt.title(),
        dialog.title,
        scene.scale.title,
        t.on_surface,
    );

    // 输入框：可编辑时画成聚焦态，并在文字末尾放一根光标。
    let focused = prompt.editable();
    let field = widget::text_field(
        canvas,
        dialog.field,
        WidgetState::Rest,
        t,
        shape,
        focused,
    );
    let text_rect =
        Rect::new(field.x, field.y, (field.w - 2.0).max(0.0), field.h);
    text.draw_ellipsized(
        canvas,
        &prompt.text,
        text_rect,
        scene.scale.body,
        t.on_surface,
    );
    if focused {
        let caret_x =
            field.x + text.measure(&prompt.text, scene.scale.body) + 1.0;
        let caret = Rect::new(
            caret_x.min(field.right()),
            field.y + 6.0,
            1.5,
            (field.h - 12.0).max(0.0),
        );
        canvas.fill_rect(caret, t.primary);
    }

    let hint_color = match prompt.danger() {
        true => t.error,
        false => t.on_surface_variant,
    };
    text.draw_ellipsized(
        canvas,
        &prompt.hint(),
        dialog.hint,
        scene.scale.label_small,
        hint_color,
    );

    let cancel = widget::button_feedback(
        canvas,
        dialog.cancel,
        t,
        shape,
        ButtonVariant::Text,
        scene.dialog_fb.get(0),
    );
    text.draw_centered(
        canvas,
        "取消",
        cancel,
        scene.scale.label,
        t.on_surface_variant,
    );

    let confirm = widget::button_feedback(
        canvas,
        dialog.confirm,
        t,
        shape,
        ButtonVariant::Tonal,
        scene.dialog_fb.get(1),
    );
    text.draw_centered(
        canvas,
        prompt.confirm_label(),
        confirm,
        scene.scale.label,
        if prompt.danger() { t.error } else { t.primary },
    );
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
    for (button, rect) in [
        (Button::NewFolder, layout.new_folder),
        (Button::Rename, layout.rename),
        (Button::Delete, layout.delete),
        (Button::Hidden, layout.hidden),
    ] {
        if rect.contains(x, y) {
            hit.button = Some(button);
            return hit;
        }
    }
    if layout.search.contains(x, y) {
        hit.button = Some(Button::Search);
        return hit;
    }
    if layout.sidebar.w > 0.0 && layout.sidebar.contains(x, y) {
        for (index, rect) in
            layout::place_rects(layout, places).iter().enumerate()
        {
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
                let local_y = y - layout.content.y - layout::PAD
                    + nav.scroll * layout::CELL_H;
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
                let local = y - layout.content.y - layout::PAD
                    + nav.scroll * layout::ROW_H;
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
    NewFolder,
    Rename,
    Delete,
    Hidden,
    Search,
}

impl Button {
    /// 工具栏按钮全集，反馈进度按下标索引。
    pub const ALL: [Button; 8] = [
        Button::Back,
        Button::Forward,
        Button::Up,
        Button::NewFolder,
        Button::Rename,
        Button::Delete,
        Button::Hidden,
        Button::Search,
    ];

    /// 在 [`Self::ALL`] 中的下标，未收录的按钮返回 `None`。
    pub fn index(self) -> Option<usize> {
        Self::ALL.iter().position(|item| *item == self)
    }
}
