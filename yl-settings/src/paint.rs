//! 设置视图：把页面与行状态画成像素。
//!
//! 与文件管理器一致，绘制不持有状态；值由调用方从配置文件读好后传进来。

use std::path::PathBuf;

use yl_ui::chrome::{self, Chrome, ChromeScene, ChromeSpec};
use yl_ui::icon;
use yl_ui::paint::Canvas;
use yl_ui::style::{
    Shape, Spacing, Tokens, TypeScale, PLATE_ALPHA, WINDOW_ALPHA, WINDOW_GRAIN,
};
use yl_ui::text::TextEngine;
use yl_ui::widget::{self, WidgetState};
use yl_ui::{radius_all, slide_rect, Feedback, FeedbackSet, Rect};

use yl_core::desktop::AppEntry;

use crate::layout::{self, Layout};
use crate::model::{Kind, Page, PageIcon, Value, PAGES, STYLE_LABELS};

pub struct Scene<'a> {
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub scale: &'a TypeScale,
    pub layout: Layout,
    pub page_index: usize,
    /// 侧栏选中高亮块的滑动位置，单位是「第几项」，可能是小数。
    pub nav_pill: f32,
    /// 每行开关滑块的过渡进度，按行下标索引；非开关行恒为 0。
    pub switches: &'a [f32],
    pub values: &'a [Value],
    /// 侧栏页面项的悬停 / 按下进度。
    pub pages: &'a FeedbackSet,
    /// 当前页设置行（或应用行）的悬停 / 按下进度。
    pub rows: &'a FeedbackSet,
    pub focus_row: Option<usize>,
    /// 页头关闭按钮的反馈进度。
    pub close: Feedback,
    pub scroll: f32,
    /// 导航栏的滚动位置（像素）。
    pub nav_scroll: f32,
    pub status: &'a str,
    /// 内置壁纸缩略图，与 [`crate::model::STYLE_OPTIONS`] 一一对应。
    pub thumbs: &'a [Canvas],
    /// 壁纸画廊磁贴的悬停 / 按下进度。
    pub tiles: &'a FeedbackSet,
    /// 当前正在使用的内置风格下标。
    pub active_tile: Option<usize>,
    /// 「应用」页的已安装应用列表。
    pub apps: &'a [AppEntry],
    pub picker: Option<PickerView<'a>>,
    /// 多选行展开的下拉菜单；没展开时为 `None`。
    pub menu: Option<MenuView<'a>>,
    /// 预先烘好的整窗玻璃。尺寸不变时每帧整块拷回，不必重算。
    pub backdrop: Option<&'a Canvas>,
}

/// 多选行展开的下拉菜单。
#[derive(Clone, Copy)]
pub struct MenuView<'a> {
    /// 展开菜单的设置行下标。
    pub row: usize,
    /// 选项标签，顺序与 `Kind::Choice` 的 options 一致。
    pub entries: &'a [&'static str],
    /// 当前选中项，画勾与高亮用。
    pub selected: usize,
    /// 菜单条目的悬停 / 按下进度。
    pub rows: &'a FeedbackSet,
}

/// 文件选择弹窗里的一项：文件夹或 PNG 图片。
pub struct PickerEntry {
    pub name: String,
    /// 副标题：图片显示所在目录，文件夹显示「文件夹」。
    pub dir: String,
    pub path: PathBuf,
    /// 是不是文件夹，决定图标与点击行为（进入 vs 设为壁纸）。
    pub is_dir: bool,
}

#[derive(Clone, Copy)]
pub struct PickerView<'a> {
    /// 当前浏览的目录，家目录缩成 `~`，放在标题行右侧当面包屑。
    pub dir: &'a str,
    pub entries: &'a [PickerEntry],
    pub scroll: f32,
    /// 弹窗条目的悬停 / 按下进度。
    pub rows: &'a FeedbackSet,
    /// 「上级目录」按钮的悬停 / 按下进度。
    pub up: Feedback,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    // 整窗是一块磨砂玻璃：先清成透明，再铺半透明渐变与颗粒。
    // 玻璃只取决于尺寸与令牌，预烘好的底图每帧整块拷回即可。
    match scene.backdrop {
        Some(backdrop) => canvas.copy_from(backdrop),
        None => {
            canvas.clear(yl_ui::Color::TRANSPARENT);
            let bounds = canvas.bounds();
            widget::window_glass(
                canvas,
                bounds,
                scene.tokens,
                WINDOW_ALPHA,
                WINDOW_GRAIN,
            );
        }
    }
    draw_header(canvas, text, scene);
    draw_sidebar(canvas, text, scene);
    draw_rows(canvas, text, scene);
    draw_footer(canvas, text, scene);
    if let Some(picker) = scene.picker {
        draw_picker(canvas, text, scene, picker);
    }
    if let Some(menu) = scene.menu {
        draw_menu(canvas, text, scene, menu);
    }
}

fn draw_header(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let page = &PAGES[scene.page_index];
    let chrome = chrome_for(&scene.layout, scene.scale);
    let subtitle = "改动写入 ~/.config/yl-niri/config.toml";
    chrome::draw(
        canvas,
        text,
        &chrome,
        &ChromeScene {
            title: page.title,
            subtitle: Some(subtitle),
            close: scene.close,
            tokens: scene.tokens,
            shape: scene.shape,
            scale: scene.scale,
        },
    );
}

/// 把窗口页头的固定尺寸翻译成外壳参数。
///
/// 页头高度、内边距、关闭按钮边长都沿用 [`crate::layout`] 里已有的常量，
/// 这样外壳画出来的关闭按钮与命中测试用的 `layout.close` 完全重合。
pub fn chrome_for(layout: &crate::layout::Layout, scale: &TypeScale) -> Chrome {
    let header = layout.header;
    let spec = ChromeSpec::new(&Spacing::standard(), scale)
        .with_height(header.h)
        .with_inset(layout.content.x);
    let mut spec = spec;
    spec.pad = crate::layout::PAD;
    spec.close_size = crate::layout::CLOSE_SIZE;
    Chrome::compute(header, spec)
}

fn draw_sidebar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    if layout.sidebar.w <= 0.0 {
        return;
    }
    // 侧栏是压在整窗玻璃上的竖条薄板。
    widget::plate(
        canvas,
        layout.sidebar,
        [0.0; 4],
        t,
        t.surface_low.with_alpha(PLATE_ALPHA),
    );
    // 页数多时导航栏整体上移：先夹到可滚动范围，再按偏移排布每一项。
    let rects = layout::nav_rects(layout, PAGES.len(), scene.nav_scroll);
    // 高亮块先铺底：位置按滑动进度插值，切页时在两项之间连续移动。
    if let Some(pill) = slide_rect(&rects, scene.nav_pill) {
        canvas.fill_rounded_rect(
            pill,
            radius_all(scene.shape.small),
            t.primary_container,
        );
    }
    // 滚出侧栏的项不该压到页头或状态栏上。
    let previous_clip = canvas.clip();
    canvas.set_clip(Some(previous_clip.intersect(layout.sidebar)));
    for (index, page) in PAGES.iter().enumerate() {
        let Some(rect) = rects.get(index).copied() else {
            continue;
        };
        if rect.bottom() < layout.sidebar.y || rect.y > layout.sidebar.bottom()
        {
            continue;
        }
        let active = index == scene.page_index;
        if !active {
            widget::list_row_feedback(
                canvas,
                rect,
                t,
                scene.shape,
                scene.pages.get(index),
            );
        }
        // 高亮块覆盖到哪，图标与文字就亮到哪：过渡期间两项同时处于中间色。
        let emphasis =
            (1.0 - (scene.nav_pill - index as f32).abs()).clamp(0.0, 1.0);
        let icon_rect =
            Rect::new(rect.x + 12.0, rect.center_y() - 9.0, 18.0, 18.0);
        let color = t.on_surface_variant.lerp(t.on_primary_container, emphasis);
        draw_page_icon(canvas, page.icon, icon_rect, color);
        let label_rect = Rect::new(
            icon_rect.right() + 10.0,
            rect.y,
            (rect.right() - icon_rect.right() - 20.0).max(0.0),
            rect.h,
        );
        let label_color = t.on_surface.lerp(t.on_primary_container, emphasis);
        text.draw_ellipsized(
            canvas,
            page.title,
            label_rect,
            scene.scale.subtitle,
            label_color,
        );
    }
    canvas.set_clip(Some(previous_clip));
}

fn draw_page_icon(
    canvas: &mut Canvas,
    icon_kind: PageIcon,
    rect: Rect,
    color: yl_ui::Color,
) {
    match icon_kind {
        PageIcon::Theme => icon::moon(canvas, rect, color),
        PageIcon::Wallpaper => icon::image(canvas, rect, color),
        PageIcon::Bar => icon::list_view(canvas, rect, color),
        PageIcon::Layout => icon::grid_view(canvas, rect, color),
        PageIcon::Display => icon::eye(canvas, rect, color),
        PageIcon::Input => icon::keyboard(canvas, rect, color),
        PageIcon::Term => icon::terminal(canvas, rect, color),
        PageIcon::Notify => icon::bell(canvas, rect, color),
        PageIcon::Motion => icon::play(canvas, rect, color),
        PageIcon::Idle => icon::lock(canvas, rect, color),
        PageIcon::Night => icon::brightness(canvas, rect, color),
        PageIcon::Power => icon::power(canvas, rect, color),
        PageIcon::Files => icon::folder(canvas, rect, color),
        PageIcon::Apps => icon::grid_view(canvas, rect, color),
        PageIcon::Settings => icon::settings(canvas, rect, color),
        PageIcon::About => icon::info(canvas, rect, color),
    }
}

fn draw_rows(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let page: &Page = &PAGES[scene.page_index];
    if page.id == "apps" {
        draw_apps(canvas, text, scene);
        return;
    }
    let t = scene.tokens;
    let layout = &scene.layout;
    draw_gallery(canvas, text, scene);
    let rows = layout::visible_rows(layout);
    let first = scene.scroll.floor().max(0.0) as usize;

    for index in first..(first + rows).min(page.rows.len()) {
        let row = page.rows[index];
        let value = scene
            .values
            .get(index)
            .cloned()
            .unwrap_or(Value::Bool(false));
        let rect = layout::row_rect(layout, index, scene.scroll);
        if rect.bottom() < layout.content.y || rect.y > layout.content.bottom()
        {
            continue;
        }
        widget::list_row_feedback(
            canvas,
            rect,
            t,
            scene.shape,
            scene.rows.get(index),
        );
        if scene.focus_row == Some(index) {
            widget::focus_ring(canvas, rect, scene.shape, t);
        }

        let control = layout::control_rect(rect);
        let text_right = control.x - 12.0;
        let label_rect = Rect::new(
            rect.x + 12.0,
            rect.y + 12.0,
            (text_right - rect.x - 24.0).max(0.0),
            20.0,
        );
        text.draw_ellipsized(
            canvas,
            row.label,
            label_rect,
            scene.scale.label,
            t.on_surface,
        );

        // 动作行显示当前文件的名字：完整路径太长，尾部才是用户关心的部分。
        let hint_text = match row.kind {
            Kind::Action => {
                let raw = value.text(row.kind);
                let name = std::path::Path::new(&raw)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if name.is_empty() {
                    row.hint.to_string()
                } else {
                    format!("{} · {}", row.hint, name)
                }
            }
            _ => format!("{} · {}", row.hint, value.text(row.kind)),
        };
        let hint_rect = Rect::new(
            label_rect.x,
            label_rect.bottom() + 2.0,
            label_rect.w,
            18.0,
        );
        text.draw_ellipsized(
            canvas,
            &hint_text,
            hint_rect,
            scene.scale.label_small,
            t.on_surface_variant,
        );

        draw_control(canvas, text, row.kind, &value, control, index, scene);
    }
}

/// 「应用」页的已安装应用列表。
///
/// 行布局与配置行一致，只是右侧不是控件而是「卸载」按钮（或「系统」标记）。
fn draw_apps(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let rows = layout::visible_rows(layout);
    let first = scene.scroll.floor().max(0.0) as usize;

    if scene.apps.is_empty() {
        let rect = Rect::new(
            layout.content.x + layout::PAD,
            layout::rows_top(layout) + 8.0,
            (layout.content.w - layout::PAD * 2.0).max(0.0),
            20.0,
        );
        text.draw_ellipsized(
            canvas,
            "没有找到已安装的应用（扫描 $XDG_DATA_DIRS 下的 applications 目录）",
            rect,
            scene.scale.label_small,
            t.on_surface_variant,
        );
        return;
    }

    for index in first..(first + rows).min(scene.apps.len()) {
        let entry = &scene.apps[index];
        let rect = layout::row_rect(layout, index, scene.scroll);
        if rect.bottom() < layout.content.y || rect.y > layout.content.bottom()
        {
            continue;
        }
        widget::list_row_feedback(
            canvas,
            rect,
            t,
            scene.shape,
            scene.rows.get(index),
        );
        if scene.focus_row == Some(index) {
            widget::focus_ring(canvas, rect, scene.shape, t);
        }

        let action = layout::app_action_rect(rect);
        let label_rect = Rect::new(
            rect.x + 12.0,
            rect.y + 12.0,
            (action.x - rect.x - 24.0).max(0.0),
            20.0,
        );
        text.draw_ellipsized(
            canvas,
            &entry.name,
            label_rect,
            scene.scale.label,
            t.on_surface,
        );

        // 副标题优先用说明文字，没有说明就退到启动命令，信息不空着。
        let hint = if entry.comment.is_empty() {
            entry.exec.clone()
        } else {
            entry.comment.clone()
        };
        let hint_rect = Rect::new(
            label_rect.x,
            label_rect.bottom() + 2.0,
            label_rect.w,
            18.0,
        );
        text.draw_ellipsized(
            canvas,
            &hint,
            hint_rect,
            scene.scale.label_small,
            t.on_surface_variant,
        );

        if entry.removable() {
            let content = widget::button(
                canvas,
                action,
                WidgetState::Rest,
                t,
                scene.shape,
                widget::ButtonVariant::Outlined,
            );
            text.draw_centered(
                canvas,
                "卸载",
                content,
                scene.scale.label,
                t.primary,
            );
        } else {
            text.draw_centered(
                canvas,
                "系统",
                action,
                scene.scale.label_small,
                t.on_surface_variant,
            );
        }
    }
}

/// 壁纸页顶部的内置风格画廊。
fn draw_gallery(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(gallery) = scene.layout.gallery else {
        return;
    };
    let Some(label) = layout::gallery_label_rect(&scene.layout) else {
        return;
    };
    let t = scene.tokens;
    text.draw_ellipsized(
        canvas,
        "内置壁纸",
        label,
        scene.scale.label_small,
        t.on_surface_variant,
    );

    for index in 0..gallery.tiles {
        let Some(rect) = layout::tile_rect(&scene.layout, index) else {
            continue;
        };
        if let Some(thumb) = scene.thumbs.get(index) {
            canvas.draw_layer(
                thumb,
                rect.x.round() as i32,
                rect.y.round() as i32,
            );
        }
        let radii = radius_all(scene.shape.small);
        let overlay = t.feedback_overlay(
            scene.tiles.get(index).hover,
            scene.tiles.get(index).press,
        );
        if overlay.a > 0 {
            canvas.fill_rounded_rect(rect, radii, overlay);
        }
        let active = scene.active_tile == Some(index);
        if active {
            // 选中态用与键盘焦点同一套描边原语，两种「当前项」视觉一致。
            widget::focus_ring(canvas, rect, scene.shape, t);
        } else {
            canvas.stroke_rounded_rect(rect, radii, 1.0, t.outline_variant);
        }
        // 内置壁纸都是深色，白字压左下角比加深色底条更轻。
        if let Some(name) = STYLE_LABELS.get(index) {
            let name_rect = Rect::new(
                rect.x + 8.0,
                rect.bottom() - 20.0,
                (rect.w - 16.0).max(0.0),
                16.0,
            );
            text.draw_ellipsized(
                canvas,
                name,
                name_rect,
                scene.scale.label_small,
                yl_ui::Color::rgba(255, 255, 255, 235),
            );
        }
        if active {
            let badge =
                Rect::new(rect.right() - 26.0, rect.y + 8.0, 18.0, 18.0);
            canvas.fill_circle(
                badge.center_x(),
                badge.center_y(),
                9.0,
                t.primary,
            );
            icon::check(canvas, badge.shrink(3.0), t.on_primary);
        }
    }
}

fn draw_picker(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    picker: PickerView,
) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let window = Rect::new(
        layout.header.x,
        layout.header.y,
        layout.header.w,
        (layout.footer.bottom() - layout.header.y).max(0.0),
    );
    canvas.fill_rect(window, yl_ui::Color::rgba(0, 0, 0, 150));

    let geom = layout::picker(layout, picker.entries.len());
    let radii = radius_all(scene.shape.large);
    canvas.fill_rounded_rect(geom.panel, radii, t.surface_container);
    canvas.stroke_rounded_rect(geom.panel, radii, 1.0, t.outline_variant);

    let title = Rect::new(
        geom.panel.x + 16.0,
        geom.panel.y + 8.0,
        (geom.panel.w - 32.0).max(0.0),
        28.0,
    );
    text.draw_ellipsized(
        canvas,
        "选择图片",
        title,
        scene.scale.label,
        t.on_surface,
    );
    let crumb =
        Rect::new(title.x + 88.0, title.y, (title.w - 88.0).max(0.0), 28.0);
    text.draw_ellipsized(
        canvas,
        picker.dir,
        crumb,
        scene.scale.label_small,
        t.on_surface_variant,
    );

    if picker.entries.is_empty() {
        let hint = Rect::new(geom.list.x, geom.list.y, geom.list.w, 40.0);
        text.draw_ellipsized(
            canvas,
            "这个文件夹没有 PNG 图片，点「上级目录」换个位置找",
            hint,
            scene.scale.label_small,
            t.on_surface_variant,
        );
    }

    let visible = layout::picker_visible(&geom);
    let first = picker.scroll.floor().max(0.0) as usize;
    for index in first..(first + visible).min(picker.entries.len()) {
        let entry = &picker.entries[index];
        let rect = layout::picker_row(&geom, index, picker.scroll);
        widget::list_row_feedback(
            canvas,
            rect,
            t,
            scene.shape,
            picker.rows.get(index),
        );
        let icon_rect =
            Rect::new(rect.x + 8.0, rect.center_y() - 9.0, 18.0, 18.0);
        if entry.is_dir {
            icon::folder(canvas, icon_rect, t.on_surface_variant);
        } else {
            icon::image(canvas, icon_rect, t.on_surface_variant);
        }
        let name_rect = Rect::new(
            icon_rect.right() + 10.0,
            rect.y + 4.0,
            (rect.right() - icon_rect.right() - 24.0).max(0.0),
            20.0,
        );
        text.draw_ellipsized(
            canvas,
            &entry.name,
            name_rect,
            scene.scale.label,
            t.on_surface,
        );
        let dir_rect =
            Rect::new(name_rect.x, name_rect.bottom(), name_rect.w, 16.0);
        text.draw_ellipsized(
            canvas,
            &entry.dir,
            dir_rect,
            scene.scale.label_small,
            t.on_surface_variant,
        );
    }

    let content = widget::button(
        canvas,
        geom.close,
        WidgetState::Rest,
        t,
        scene.shape,
        widget::ButtonVariant::Outlined,
    );
    text.draw_centered(canvas, "取消", content, scene.scale.label, t.primary);

    let up = widget::button_feedback(
        canvas,
        geom.up,
        t,
        scene.shape,
        widget::ButtonVariant::Outlined,
        picker.up,
    );
    text.draw_centered(canvas, "上级目录", up, scene.scale.label, t.primary);

    let hint = Rect::new(
        geom.up.right() + 12.0,
        geom.up.y,
        (geom.panel.right() - geom.up.right() - 28.0).max(0.0),
        geom.up.h,
    );
    text.draw_ellipsized(
        canvas,
        "只列 PNG，点文件夹可进入",
        hint,
        scene.scale.label_small,
        t.on_surface_variant,
    );
}

/// 菜单几何：由行下标与滚动位置推出控件位置，再贴着它展开。
///
/// 绘制与命中测试共用这一份计算，点到的项永远等于画出来的项。
pub fn menu_geom(
    layout: &Layout,
    row: usize,
    scroll: f32,
    entries: usize,
) -> layout::MenuGeom {
    let anchor = layout::control_rect(layout::row_rect(layout, row, scroll));
    layout::menu(anchor, entries, layout.content)
}

/// 多选行展开的下拉菜单：一列选项，当前项打勾。
fn draw_menu(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    menu: MenuView,
) {
    let t = scene.tokens;
    let geom =
        menu_geom(&scene.layout, menu.row, scene.scroll, menu.entries.len());
    let radii = radius_all(scene.shape.medium);
    canvas.fill_rounded_rect(geom.panel, radii, t.surface_container);
    canvas.stroke_rounded_rect(geom.panel, radii, 1.0, t.outline_variant);

    for (index, rect) in geom.rows.iter().enumerate() {
        let Some(label) = menu.entries.get(index) else {
            continue;
        };
        let selected = index == menu.selected;
        if selected {
            canvas.fill_rounded_rect(
                *rect,
                radius_all(scene.shape.small),
                t.primary_container,
            );
        }
        widget::list_row_feedback(
            canvas,
            *rect,
            t,
            scene.shape,
            menu.rows.get(index),
        );
        let color = if selected {
            t.on_primary_container
        } else {
            t.on_surface
        };
        if selected {
            let check =
                Rect::new(rect.x + 9.0, rect.center_y() - 8.0, 16.0, 16.0);
            icon::check(canvas, check, color);
        }
        let label_rect = Rect::new(
            rect.x + 33.0,
            rect.y,
            (rect.right() - rect.x - 41.0).max(0.0),
            rect.h,
        );
        text.draw_ellipsized(
            canvas,
            label,
            label_rect,
            scene.scale.label,
            color,
        );
    }
}

/// `index` 是行下标：开关的进度与菜单的展开态都按它取，调用方不用自己算。
fn draw_control(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    kind: Kind,
    value: &Value,
    rect: Rect,
    index: usize,
    scene: &Scene,
) {
    let t = scene.tokens;
    let switch_t = scene.switches.get(index).copied().unwrap_or(0.0);
    let open = scene.menu.is_some_and(|menu| menu.row == index);
    match (kind, value) {
        (Kind::Toggle | Kind::Switch { .. }, Value::Bool(_)) => {
            let side = rect.h.min(rect.w * 0.5);
            let switch_rect = Rect::new(
                rect.right() - side,
                rect.center_y() - side * 0.5,
                side,
                side,
            );
            // 滑块位置取平滑进度而不是 0/1 的硬值，拨动开关时是滑过去而不是跳过去。
            widget::switch(canvas, switch_rect, switch_t, WidgetState::Rest, t);
        }
        (Kind::Int { .. } | Kind::Float { .. }, Value::Number(_)) => {
            let track = layout::slider_track(rect);
            widget::slider(
                canvas,
                track,
                value.ratio(kind),
                WidgetState::Rest,
                t,
            );
        }
        (Kind::Choice { .. }, Value::Choice { .. }) => {
            let chip_rect =
                Rect::new(rect.x, rect.center_y() - 16.0, rect.w, 32.0);
            let radii = radius_all(scene.shape.pill(chip_rect.h));
            // 菜单展开时控件换成高一级的底色，和弹出的菜单连成一体。
            let fill = if open {
                t.primary_container
            } else {
                t.surface_high
            };
            canvas.fill_rounded_rect(chip_rect, radii, fill);
            let label = value.text(kind);
            let label_rect = Rect::new(
                chip_rect.x + 12.0,
                chip_rect.y,
                (chip_rect.w - 36.0).max(0.0),
                chip_rect.h,
            );
            let label_color = if open {
                t.on_primary_container
            } else {
                t.on_surface
            };
            text.draw_ellipsized(
                canvas,
                &label,
                label_rect,
                scene.scale.label,
                label_color,
            );
            let chevron = Rect::new(
                chip_rect.right() - 26.0,
                chip_rect.center_y() - 8.0,
                16.0,
                16.0,
            );
            // 展开时箭头朝上，收起时朝下，一眼能看出点开没点开。
            let direction = if open {
                -std::f32::consts::FRAC_PI_2
            } else {
                std::f32::consts::FRAC_PI_2
            };
            let chevron_color = if open {
                t.on_primary_container
            } else {
                t.on_surface_variant
            };
            icon::chevron(canvas, chevron, direction, chevron_color);
        }
        (Kind::Action, _) => {
            let button_rect = Rect::new(
                rect.x,
                rect.center_y() - 18.0,
                rect.w.min(132.0),
                36.0,
            );
            let content = widget::button(
                canvas,
                button_rect,
                WidgetState::Rest,
                t,
                scene.shape,
                widget::ButtonVariant::Tonal,
            );
            let icon_rect =
                Rect::new(content.x, content.center_y() - 8.0, 16.0, 16.0);
            icon::folder(canvas, icon_rect, t.on_primary_container);
            let label_rect = Rect::new(
                icon_rect.right() + 8.0,
                content.y,
                (content.right() - icon_rect.right() - 8.0).max(0.0),
                content.h,
            );
            text.draw_ellipsized(
                canvas,
                "浏览",
                label_rect,
                scene.scale.label,
                t.on_primary_container,
            );
        }
        _ => {}
    }
}

fn draw_footer(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    // 底栏与页头、侧栏同属一层薄板。
    widget::plate(
        canvas,
        layout.footer,
        [0.0; 4],
        t,
        t.surface_low.with_alpha(PLATE_ALPHA),
    );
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
    text.draw_ellipsized(
        canvas,
        scene.status,
        rect,
        scene.scale.label_small,
        t.on_surface_variant,
    );
}

/// 命中结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hit {
    pub page: Option<usize>,
    pub row: Option<usize>,
    /// 是否落在控件区（滑块需要按 x 位置取值）。
    pub control: bool,
    /// 是否落在壁纸画廊的某个磁贴。
    pub tile: Option<usize>,
    /// 是否落在页头关闭按钮。
    pub close: bool,
}

pub fn hit(
    layout: &Layout,
    pages: usize,
    nav_scroll: f32,
    scroll: f32,
    x: f32,
    y: f32,
) -> Hit {
    let mut hit = Hit::default();
    if layout.close.contains(x, y) {
        hit.close = true;
        return hit;
    }
    if layout.sidebar.w > 0.0 && layout.sidebar.contains(x, y) {
        let rects = layout::nav_rects(layout, pages, nav_scroll);
        for (index, rect) in rects.iter().enumerate() {
            if rect.contains(x, y) {
                hit.page = Some(index);
                return hit;
            }
        }
        return hit;
    }
    if layout.content.contains(x, y) {
        if let Some(gallery) = layout.gallery {
            for index in 0..gallery.tiles {
                if layout::tile_rect(layout, index)
                    .is_some_and(|rect| rect.contains(x, y))
                {
                    hit.tile = Some(index);
                    return hit;
                }
            }
        }
        let local = y - layout::rows_top(layout) + scroll * layout::ROW_H;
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

/// 弹窗内的命中结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PickerHit {
    /// 点击是否落在弹窗面板上（落在面板外也要吞掉，避免穿透到后面的行）。
    pub inside: bool,
    pub close: bool,
    pub up: bool,
    pub entry: Option<usize>,
}

pub fn picker_hit(
    layout: &Layout,
    entries: usize,
    scroll: f32,
    x: f32,
    y: f32,
) -> PickerHit {
    let geom = layout::picker(layout, entries);
    if !geom.panel.contains(x, y) {
        return PickerHit::default();
    }
    let mut hit = PickerHit {
        inside: true,
        ..PickerHit::default()
    };
    if geom.close.contains(x, y) {
        hit.close = true;
        return hit;
    }
    if geom.up.contains(x, y) {
        hit.up = true;
        return hit;
    }
    if geom.list.contains(x, y) {
        let local = y - geom.list.y + scroll * layout::PICKER_ROW_H;
        if local >= 0.0 {
            let index = (local / layout::PICKER_ROW_H).floor() as usize;
            if index < entries {
                hit.entry = Some(index);
            }
        }
    }
    hit
}

/// 下拉菜单内的命中结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MenuHit {
    /// 点击是否落在菜单面板上（落在面板外也要吞掉，避免穿透到后面的行）。
    pub inside: bool,
    /// 点中的选项下标。
    pub entry: Option<usize>,
}

pub fn menu_hit(
    layout: &Layout,
    row: usize,
    scroll: f32,
    entries: usize,
    x: f32,
    y: f32,
) -> MenuHit {
    let geom = menu_geom(layout, row, scroll, entries);
    if !geom.panel.contains(x, y) {
        return MenuHit::default();
    }
    MenuHit {
        inside: true,
        entry: geom.rows.iter().position(|rect| rect.contains(x, y)),
    }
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
