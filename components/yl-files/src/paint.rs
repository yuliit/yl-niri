//! 文件管理器视图：把 [`Nav`] 的状态画成像素。
//!
//! 绘制与命中测试共用 [`crate::layout`] 的矩形，因此两者不会漂移。这里不持有
//! 任何状态，只做「输入状态、输出像素」，方便将来换 GPU 后端时整层复用。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use yl_core::config::{FileSort, FilesView};
use yl_core::png;
use yl_ui::chrome::{self, Chrome, ChromeScene, ChromeSpec};
use yl_ui::icon;
use yl_ui::paint::Canvas;
use yl_ui::style::{Shape, Spacing, Tokens};
use yl_ui::text::TextEngine;
use yl_ui::widget::{self, ButtonVariant, WidgetState};
use yl_ui::{
    radius_all, slide_rect, Color, Feedback, FeedbackSet, Rect, TypeRole,
    TypeScale,
};

use crate::entry::{age_text, human_size, EntryKind, FileEntry};
use crate::layout::{self, Column, Layout, Place};
use crate::nav::Nav;
use crate::ops;
use crate::prompt::Prompt;

/// 列表行里图标的边长（有缩略图时略大一点，让图片看得清）。
const ICON_SIDE: f32 = 22.0;
const ROW_THUMB: f32 = 30.0;
/// 一个目录最多解码多少张缩略图：滚动时会连续经过几十行，
/// 再多的解码开销就不值了，超出的条目退回图标。
const THUMB_LIMIT: usize = 48;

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
    /// 视图切换控件里选中块的滑动位置：0 列表、1 网格，可能是小数。
    pub view_pill: f32,
    /// 网格视图里图标的边长，来自配置。
    pub icon_size: f32,
    /// 标签栏里打开的标签，顺序与绘制顺序一致。
    pub tabs: &'a [layout::Tab],
    /// 当前标签的下标，落在标签栏上时高亮它。
    pub active_tab: usize,
    /// 标签栏各标签的悬停 / 按下进度。
    pub tabs_fb: &'a FeedbackSet,
    /// 标签栏选中块的滑动位置，单位是「第几项」，可能是小数。
    pub tab_slide: f32,
    /// 标签里关闭按钮的悬停 / 按下进度，下标与标签一一对应。
    pub tab_close_fb: &'a FeedbackSet,
    pub rows: &'a FeedbackSet,
    pub places_fb: &'a FeedbackSet,
    pub buttons: &'a FeedbackSet,
    /// 面包屑各段的悬停进度，下标与 [`Geometry::crumbs`] 一一对应。
    pub crumbs_fb: &'a FeedbackSet,
    /// 列头三列的悬停进度，下标与 [`Column::index`] 一致。
    pub header_fb: &'a FeedbackSet,
    pub close: Feedback,
    /// 当前目录里已经解码好的缩略图；没有的条目退回图标。
    pub thumbs: &'a ThumbCache,
    /// 打开中的确认框；`None` 表示没有。
    pub prompt: Option<&'a Prompt>,
    /// 确认框两个按钮的反馈进度：0 取消、1 确定。
    pub dialog_fb: &'a FeedbackSet,
    pub focus_search: bool,
    /// 这一帧光标是否该亮：相位由主循环按时间算，绘制层只管画或不画。
    pub caret_on: bool,
    pub now: SystemTime,
    /// 右键菜单；`None` 表示没有打开。
    pub menu: Option<MenuView<'a>>,
    /// 打开着的菜单是不是从搜索框的三点按钮弹出来的：是的话那颗按钮点亮。
    pub search_menu_open: bool,
    /// 排序菜单；`None` 表示没有打开。
    pub sort_menu: Option<SortMenuView<'a>>,
    /// 拖动中的浮标；`None` 表示指针没在拖东西。
    pub drag: Option<DragView>,
}

/// 拖动浮标的绘制输入：指针位置与「拖了几项」。
///
/// 拖动本身由合成器与事件层完成，绘制层只负责在指针旁边挂一个小卡片，
/// 让用户确认自己拖的是哪一批条目。
#[derive(Clone, Debug, PartialEq)]
pub struct DragView {
    /// 指针位置，窗口坐标。
    pub pos: (f32, f32),
    pub count: usize,
}

/// 右键菜单的绘制输入：几何、各项展示信息与反馈进度。
pub struct MenuView<'a> {
    pub geometry: &'a layout::Menu,
    pub items: &'a [MenuItemView],
    pub feedback: &'a FeedbackSet,
    /// 抽屉进度：`0` 收在按钮后面，`1` 完全展开。
    pub progress: f32,
}

/// 排序菜单的绘制输入：几何与反馈进度。
pub struct SortMenuView<'a> {
    pub geometry: &'a layout::SortMenu,
    pub feedback: &'a FeedbackSet,
    /// 抽屉进度：`0` 收在按钮后面，`1` 完全展开。
    pub progress: f32,
}

/// 菜单一项的展示信息：危险项用错误色，不可用的项压暗。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuItemView {
    pub label: &'static str,
    pub danger: bool,
    pub enabled: bool,
    /// 开关类项目前的状态：开启时用主色并带一枚对勾，一眼看出选没选上。
    pub active: bool,
}

/// 绘制时算出的、事件层需要复用的几何。
///
/// 面包屑的落点依赖实测文字宽度，只有绘制层知道每一段多宽；事件层拿这份
/// 结果做命中测试，「画在哪」与「点到哪」因此永远是同一份数据。
#[derive(Clone, Debug, Default)]
pub struct Geometry {
    pub crumbs: Vec<layout::Crumb>,
    /// 标签栏各标签的矩形：标签宽度依赖实测文字，只有绘制层量得准。
    pub tabs: Vec<Rect>,
}

/// 一张解码好的缩略图：RGBA8、行优先。
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// 当前目录的缩略图缓存。
///
/// 目录切换时整批重建：只解 PNG、体积在 `limit` 以内、最多 [`THUMB_LIMIT`]
/// 张，长边超过 `max_px` 时先按最近邻缩小再上屏，避免把 4K 原图塞进画布。
#[derive(Default)]
pub struct ThumbCache {
    items: HashMap<PathBuf, Option<Thumb>>,
}

impl ThumbCache {
    pub fn get(&self, path: &Path) -> Option<&Thumb> {
        self.items.get(path).and_then(|item| item.as_ref())
    }

    pub fn len(&self) -> usize {
        self.items.values().filter(|item| item.is_some()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// 为目录里的图片准备缩略图。解码失败的条目记成 `None`，下次不必重试。
    pub fn load(&mut self, entries: &[FileEntry], limit: u64, max_px: u32) {
        self.items.clear();
        let mut budget = THUMB_LIMIT;
        for entry in entries {
            if budget == 0 {
                break;
            }
            // 只认 PNG：解码器零依赖，其他格式宁可退回图标也不引第三方库。
            if entry.kind != EntryKind::Image || entry.ext != "png" {
                continue;
            }
            if limit > 0 && entry.size > limit {
                continue;
            }
            budget -= 1;
            let decoded = std::fs::read(&entry.path)
                .ok()
                .and_then(|bytes| png::decode(&bytes).ok())
                .map(|image| shrink(image, max_px));
            self.items.insert(entry.path.clone(), decoded);
        }
    }
}

/// 按长边上限缩小；本来就不大的图原样保留，省掉一次全图重采样。
fn shrink(image: png::Image, max_px: u32) -> Thumb {
    let (width, height) = (image.width, image.height);
    if max_px == 0 || (width <= max_px && height <= max_px) {
        return Thumb {
            width,
            height,
            pixels: image.pixels,
        };
    }
    let scale = max_px as f32 / width.max(height) as f32;
    let target_w = (width as f32 * scale).round().max(1.0) as u32;
    let target_h = (height as f32 * scale).round().max(1.0) as u32;
    let mut pixels = Vec::with_capacity((target_w * target_h * 4) as usize);
    for y in 0..target_h {
        let sy = ((y as f32 + 0.5) / target_h as f32 * height as f32)
            .min(height as f32 - 1.0) as u32;
        for x in 0..target_w {
            let sx = ((x as f32 + 0.5) / target_w as f32 * width as f32)
                .min(width as f32 - 1.0) as u32;
            pixels.extend_from_slice(&image.pixel(sx, sy));
        }
    }
    Thumb {
        width: target_w,
        height: target_h,
        pixels,
    }
}

pub fn draw(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
) -> Geometry {
    // 整窗是一块实心的 M3 表面：页头与侧栏作为薄板压在这层表面上。
    canvas.clear(Color::TRANSPARENT);
    let bounds = canvas.bounds();
    widget::window_glass(canvas, bounds, scene.tokens);
    let crumbs = draw_toolbar(canvas, text, scene);
    let tabs = draw_tabs(canvas, text, scene);
    draw_sidebar(canvas, text, scene);
    draw_content(canvas, text, scene);
    draw_status(canvas, text, scene);
    draw_drag(canvas, text, scene);
    draw_sort_menu(canvas, text, scene);
    draw_menu(canvas, text, scene);
    draw_dialog(canvas, text, scene);
    Geometry { crumbs, tabs }
}

fn draw_toolbar(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
) -> Vec<layout::Crumb> {
    let t = scene.tokens;
    let layout = &scene.layout;
    let nav = scene.nav;

    // 页头交给统一外壳：左侧文件夹图标 + 标题，右侧关闭按钮，
    // 高度与字号和设置、终端等窗口完全同源。
    let chrome = toolbar_chrome(layout, &scene.scale);
    chrome::draw(
        canvas,
        text,
        &chrome,
        &ChromeScene {
            title: "文件",
            icon: Some("files"),
            subtitle: None,
            close: scene.close,
            tokens: t,
            shape: scene.shape,
            scale: &scene.scale,
        },
    );

    nav_button(
        canvas,
        layout.back,
        nav.can_back(),
        Button::Back,
        scene,
        |canvas, rect| {
            icon::chevron_dir(canvas, rect, (-1.0, 0.0), t.on_surface);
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
    // 新建标签页：标题右侧的加号，点一下在当前目录上再开一个标签。
    nav_button(
        canvas,
        layout.new_tab,
        true,
        Button::NewTab,
        scene,
        |canvas, rect| {
            icon::plus(canvas, rect, t.on_surface);
        },
    );

    let field = layout.search;
    // 搜索框与启动器共用同一份搜索框原语：M3 search bar 的填充容器，
    // 靠 surface_container_high 的色调差浮在标题栏之上，不再各写一套底色。
    // 圆角取全桌面统一的那一档，与设置侧栏、面板的搜索框同一曲率，
    // 整桌面的输入框才是一套。
    let radii = widget::radius_of(field.w, field.h);
    let content = widget::search_field(canvas, field, t, scene.focus_search);
    if let Some(index) = Button::Search.index() {
        widget::feedback_overlay(
            canvas,
            field,
            radii,
            t,
            scene.buttons.get(index),
        );
    }
    let icon_rect = Rect::new(content.x, field.center_y() - 9.0, 18.0, 18.0);
    icon::search(canvas, icon_rect, t.on_surface_variant);
    // 右端止于框内选项按钮之前：输入的文字与面包屑都不能钻到三点图标底下。
    let text_right = layout.search_menu.x - crate::layout::GAP;
    let text_rect = Rect::new(
        icon_rect.right() + 8.0,
        field.y,
        (text_right - icon_rect.right() - 8.0).max(0.0),
        field.h,
    );
    // 三点按钮是搜索框的一部分：贴在框内右端，悬停时在框里浮出一枚圆形底，
    // 展开的菜单就是它自己的动作清单。
    let menu_feedback = Button::SearchMenu
        .index()
        .map(|index| scene.buttons.get(index))
        .unwrap_or(Feedback::REST);
    let menu_content = widget::icon_button_feedback(
        canvas,
        layout.search_menu,
        t,
        menu_feedback,
    );
    let menu_color = match scene.search_menu_open {
        true => t.primary,
        false => t.on_surface_variant,
    };
    icon::more_vertical(canvas, menu_content, menu_color);
    // 没在输入、也没有过滤词时，搜索框就是地址栏：里面直接铺当前路径的
    // 面包屑，点任意一级就能跳回去。一旦聚焦或敲了字，路径让位给输入态。
    let crumbs = if !scene.focus_search && nav.filter.is_empty() {
        draw_crumbs(canvas, text, scene)
    } else {
        if nav.filter.is_empty() {
            let placeholder = "搜索当前目录";
            let color = t.on_surface_variant.fade(0.7);
            text.draw_ellipsized(
                canvas,
                placeholder,
                text_rect,
                scene.scale.role(TypeRole::Body),
                color,
            );
        } else {
            text.draw_ellipsized(
                canvas,
                &nav.filter,
                text_rect,
                scene.scale.role(TypeRole::Body),
                t.on_surface,
            );
        }
        if scene.focus_search && scene.caret_on {
            let caret_x = text_rect.x
                + text.measure(&nav.filter, scene.scale.role(TypeRole::Body))
                + 1.0;
            let caret =
                Rect::new(caret_x, text_rect.y + 8.0, 1.5, text_rect.h - 16.0);
            canvas.fill_rect(caret, t.primary);
        }
        Vec::new()
    };

    // 排序菜单按钮：托盘式的下折箭头，点开是图标大小与六档排序。
    // 菜单开着时图标换成主色，和视图切换的选中块一样给出「现在是开的」。
    nav_button(
        canvas,
        layout.sort_menu,
        true,
        Button::SortMenu,
        scene,
        |canvas, rect| {
            let color = match scene.sort_menu.is_some() {
                true => t.primary,
                false => t.on_surface,
            };
            icon::chevron_flat(canvas, rect, (0.0, 1.0), color);
        },
    );
    draw_view_toggle(canvas, scene);
    crumbs
}

/// 视图切换：列表 / 网格两个等分格，选中块随切换在格间滑过去。
///
/// 轨道与选中块都来自分段控件原语，播放器的标签栏、任务管理器的过滤器
/// 用的也是这一份，整桌面的互斥控件因此手感一致。
fn draw_view_toggle(canvas: &mut Canvas, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let rect = layout.view_toggle;
    if rect.w <= 0.0 {
        return;
    }
    widget::segmented_track(canvas, rect, t.surface_highest);
    let items = [
        layout::view_segment(layout, 0),
        layout::view_segment(layout, 1),
    ];
    widget::segmented_indicator(canvas, &items, scene.view_pill, t);
    for (index, button) in [(0usize, Button::ViewList), (1, Button::ViewGrid)] {
        let feedback = button
            .index()
            .map(|slot| scene.buttons.get(slot))
            .unwrap_or(Feedback::REST);
        let emphasis = widget::segmented_emphasis(scene.view_pill, index);
        // 选中块已经覆盖的格子不再叠悬停层，否则两层色叠在一起发脏。
        if emphasis <= 0.01 {
            widget::feedback_overlay(
                canvas,
                items[index],
                radius_all(widget::radius(items[index].w, items[index].h)),
                t,
                feedback,
            );
        }
        let color = t.on_surface_variant.lerp(t.on_primary_container, emphasis);
        // 图标格沿用按钮原语给出的内框：正方形居中、四周留一档呼吸。
        // 分段格比工具栏按钮矮一圈，这里的图标也就跟着小一档，不会顶到格边。
        let icon_rect = widget::icon_button_feedback(
            canvas,
            items[index],
            t,
            Feedback::REST,
        );
        match button {
            Button::ViewGrid => icon::grid_view(canvas, icon_rect, color),
            _ => icon::list_view(canvas, icon_rect, color),
        }
    }
}

/// 工具栏对应的外壳几何：内边距、关闭按钮、标题右边界都与 `layout` 对齐。
///
/// 图标从 `PAD` 起画，标题紧接其后，整段宽度落在 [`layout::TITLE_SLOT`] 之内；
/// 右侧四个操作按钮通过 `right_inset` 让出位置，标题不会压到按钮上。
fn toolbar_chrome(layout: &Layout, scale: &TypeScale) -> Chrome {
    let right = layout.close.x - layout::CHROME_PAD;
    let right_inset = (right - layout.sort_menu.x + layout::GAP).max(0.0);
    let mut spec = ChromeSpec::new(&Spacing::standard(), scale)
        .with_height(layout.toolbar.h)
        .with_right_inset(right_inset);
    spec.pad = layout::CHROME_PAD;
    spec.close_size = layout::CLOSE_SIZE;
    Chrome::compute(layout.toolbar, spec)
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

/// 搜索框里的面包屑：每一级目录都能一键跳回去。
///
/// 宽度按实测文字算，放不下时从中间省略，根与最后几级始终保留：
/// 深层目录里真正有信息量的是「我在哪」和「我从哪来」这两头。
fn draw_crumbs(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
) -> Vec<layout::Crumb> {
    let t = scene.tokens;
    let area = layout::crumb_area(&scene.layout);
    if area.w <= 0.0 {
        return Vec::new();
    }
    let size = scene.scale.role(TypeRole::Body);
    let crumbs = layout::crumbs(&scene.layout, &scene.nav.dir, |label| {
        text.measure(label, size)
    });
    let crumb_radii = radius_all(widget::radius(1.0, layout::CRUMB_H));
    for (index, crumb) in crumbs.iter().enumerate() {
        let feedback = scene.crumbs_fb.get(index);
        if crumb.path.is_some() && feedback.hover > 0.01 {
            widget::feedback_overlay(
                canvas,
                crumb.rect,
                crumb_radii,
                t,
                feedback,
            );
        }
        // 最后一段是当前目录：字色更重，一眼看出「我在这儿」。
        let last = index + 1 == crumbs.len();
        let color = match last {
            true => t.on_surface,
            false => t.on_surface_variant,
        };
        let label_rect = Rect::new(
            crumb.rect.x + layout::CRUMB_PAD,
            crumb.rect.y,
            (crumb.rect.w - layout::CRUMB_PAD * 2.0).max(0.0),
            crumb.rect.h,
        );
        text.draw_ellipsized(canvas, &crumb.label, label_rect, size, color);
        if !last {
            let arrow = Rect::new(
                crumb.rect.right() + 3.0,
                crumb.rect.center_y() - 6.0,
                8.0,
                12.0,
            );
            icon::chevron_dir(
                canvas,
                arrow,
                (1.0, 0.0),
                t.on_surface_variant.fade(0.55),
            );
        }
    }
    crumbs
}

/// 标签栏：压在右边内容列顶部的纸片，每个打开的目录一张。
///
/// 当前标签用更亮的容器色浮起来，其余标签只有文字；标签宽度依赖实测
/// 文字，所以矩形在这里算出来，再交回事件层做命中测试。
fn draw_tabs(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
) -> Vec<Rect> {
    let t = scene.tokens;
    let layout = &scene.layout;
    let strip = layout.tabs;
    if strip.w <= 0.0 || scene.tabs.is_empty() {
        return Vec::new();
    }
    widget::plate(canvas, strip, [0.0; 4], t, t.surface_low);
    canvas.hline(
        strip.x,
        strip.bottom() - 1.0,
        strip.w,
        1.0,
        t.outline_variant,
    );

    let size = scene.scale.role(TypeRole::Body);
    // 当前标签的目录由导航状态给出：标签里存的那份只在切走时才落盘。
    let labels: Vec<String> = scene
        .tabs
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            let dir = match index == scene.active_tab {
                true => scene.nav.dir.as_path(),
                false => tab.dir.as_path(),
            };
            layout::tab_label(dir)
        })
        .collect();
    let widths: Vec<f32> = labels
        .iter()
        .map(|label| text.measure(label, size))
        .collect();
    let rects = layout::tab_rects(layout, &widths);
    // 选中块和分段控件共用同一份滑动：切标签时高亮在两张纸片之间滑过去，
    // 而不是原地闪一下。标签增减时由事件层把它直接落到位，不演「结构变化」。
    widget::segmented_indicator(canvas, &rects, scene.tab_slide, t);

    for (index, rect) in rects.iter().enumerate() {
        let emphasis = widget::segmented_emphasis(scene.tab_slide, index);
        // 选中块已经覆盖的标签不再叠悬停层，否则两层色叠在一起发脏。
        if emphasis <= 0.01 {
            widget::feedback_overlay(
                canvas,
                *rect,
                radius_all(widget::radius(rect.w, rect.h)),
                t,
                scene.tabs_fb.get(index),
            );
        }
        let fg = t.on_surface_variant.lerp(t.on_primary_container, emphasis);
        let close = layout::tab_close_rect(*rect);
        let label_rect = Rect::new(
            rect.x + layout::TAB_PAD,
            rect.y,
            (close.x - layout::TAB_CLOSE_GAP - rect.x - layout::TAB_PAD)
                .max(0.0),
            rect.h,
        );
        text.draw_ellipsized(canvas, &labels[index], label_rect, size, fg);

        // 关闭键平时退一档，当前标签上的与文字同亮，免得一栏全是叉号抢眼。
        // 标签窄到放不下关闭键时干脆不画，画出来只是一团糊。
        if close.w > 0.0 {
            let feedback = scene.tab_close_fb.get(index);
            let lift = feedback.hover.max(feedback.press);
            let close_color = fg.fade(0.55 + 0.45 * emphasis.max(lift) as f64);
            let glyph =
                widget::icon_button_feedback(canvas, close, t, feedback);
            icon::close(canvas, glyph, close_color);
        }
    }
    rects
}

fn draw_sidebar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    if layout.sidebar.w <= 0.0 {
        return;
    }
    // 侧栏是压在整窗表面上的薄板：用比整窗更亮的容器色区分层级。
    widget::plate(canvas, layout.sidebar, [0.0; 4], t, t.surface_low);

    // 分组标题：和列表的列头同一档字号，侧栏读起来有明确的层级。
    let header = layout::place_header(layout);
    text.draw_ellipsized(
        canvas,
        "常用位置",
        Rect::new(
            header.x + 10.0,
            header.y,
            (header.w - 20.0).max(0.0),
            header.h,
        ),
        scene.scale.role(TypeRole::Caption),
        t.on_surface_variant,
    );

    let rects = layout::place_rects(layout, scene.places.len());
    // 高亮块先铺底：位置按滑动进度插值，切换快捷入口时在两项之间连续移动。
    let pill = scene
        .place_pill
        .and_then(|position| slide_rect(&rects, position));
    if let Some(pill) = pill {
        canvas.fill_rounded_rect(
            pill,
            radius_all(widget::radius(pill.w, pill.h)),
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
        // 快捷入口按类别换图标：图片、音乐、视频各有各的形，扫一眼就能认。
        match place.kind {
            layout::PlaceKind::Pictures => {
                icon::image(canvas, icon_rect, color)
            }
            layout::PlaceKind::Music => icon::music(canvas, icon_rect, color),
            layout::PlaceKind::Videos => icon::video(canvas, icon_rect, color),
            layout::PlaceKind::Desktop => {
                icon::monitor(canvas, icon_rect, color)
            }
            layout::PlaceKind::Documents => {
                icon::file(canvas, icon_rect, color)
            }
            _ => icon::folder(canvas, icon_rect, color),
        }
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
            scene.scale.role(TypeRole::Body),
            label_color,
        );
    }
}

/// 列头：名称 / 大小 / 修改时间三列，点一下按该列排序。
///
/// 列头与行共用 [`layout::columns`] 的 x 坐标，视觉上的分栏和点击落点
/// 是同一份数据，因此永远不会出现「字在左、点在右」。
fn draw_header(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    if matches!(scene.view, FilesView::Grid) {
        return;
    }
    let t = scene.tokens;
    let layout = &scene.layout;
    let header = layout.header;
    if header.w <= 0.0 || header.h <= 0.0 {
        return;
    }
    let columns = layout::columns(layout);
    let active = sort_column(scene.nav.sort);
    let size = scene.scale.role(TypeRole::Caption);
    for column in Column::ALL {
        let slot = columns[column.index()];
        let rect = Rect::new(slot.x, header.y, slot.w, header.h);
        let feedback = scene.header_fb.get(column.index());
        if feedback.hover > 0.01 || feedback.press > 0.01 {
            widget::feedback_overlay(
                canvas,
                rect,
                radius_all(widget::radius(rect.w, rect.h)),
                t,
                feedback,
            );
        }
        let selected = active == Some(column);
        let color = match selected {
            true => t.on_surface,
            false => t.on_surface_variant,
        };
        let label_w = text.measure(column.label(), size);
        let arrow = if selected { 12.0 } else { 0.0 };
        // 名称列左对齐、右两列右对齐，与行内的数据排布一致。
        let x = match column {
            Column::Name => rect.x + 6.0,
            _ => rect.right() - label_w - arrow - 6.0,
        };
        let label_rect =
            Rect::new(x, rect.y, (rect.right() - x - 6.0).max(0.0), rect.h);
        text.draw_ellipsized(canvas, column.label(), label_rect, size, color);
        if selected {
            // 排序箭头指向「值往哪边走」：A-Z 与最早修改向上，其余向下。
            let up = matches!(
                scene.nav.sort,
                FileSort::Name | FileSort::ModifiedAsc
            );
            let dir = match up {
                true => (0.0, -1.0),
                false => (0.0, 1.0),
            };
            let arrow_rect = Rect::new(
                label_rect.x + label_w + 2.0,
                rect.center_y() - 5.0,
                10.0,
                10.0,
            );
            icon::chevron_dir(canvas, arrow_rect, dir, t.primary);
        }
    }
    // 列头与列表之间一条细线收口，滚动时内容不会「浮」在表头下面。
    canvas.hline(
        header.x,
        header.bottom() + 4.0,
        header.w,
        1.0,
        t.outline_variant.fade(0.55),
    );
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
            scene.scale.role(TypeRole::Body),
            t.on_surface_variant,
        );
        return;
    }

    // 滚到一半的行会跨过内容区上沿：整块裁到内容区，别让行压到标签栏上。
    canvas.set_clip(Some(layout.content));
    match scene.view {
        FilesView::Grid => draw_grid(canvas, text, scene, &visible),
        FilesView::Columns | FilesView::List => {
            draw_header(canvas, text, scene);
            draw_list(canvas, text, scene, &visible);
        }
    }
    canvas.set_clip(None);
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
    let columns = layout::columns(layout);
    let caption = scene.scale.role(TypeRole::Caption);

    for row in first..(first + rows).min(visible.len()) {
        let entry = &nav.entries[visible[row]];
        let rect = layout::row_rect(layout, row, nav.scroll);
        if rect.bottom() < layout.content.y || rect.y > layout.content.bottom()
        {
            continue;
        }
        let selected = nav.is_selected(row);
        let focused = row == nav.cursor;
        if selected {
            widget::selected_row(canvas, rect, t, scene.shape);
            if focused && nav.selection_len() > 1 {
                draw_focus_ring(canvas, rect, scene);
            }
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
            rect.x + layout::ROW_PAD,
            rect.center_y() - ICON_SIDE * 0.5,
            ICON_SIDE,
            ICON_SIDE,
        );
        // 有缩略图就画缩略图，没有就退回类别图标：同一行里两种呈现高度一致，
        // 混排时不会参差。
        match scene.thumbs.get(&entry.path) {
            Some(thumb) => {
                let box_rect = Rect::new(
                    icon_rect.center_x() - ROW_THUMB * 0.5,
                    rect.center_y() - ROW_THUMB * 0.5,
                    ROW_THUMB,
                    ROW_THUMB,
                );
                draw_thumb(canvas, thumb, box_rect, t);
            }
            None => draw_entry_icon(canvas, entry.kind, icon_rect, selected, t),
        }

        // 大小与修改时间各占一列右对齐：数字末尾对不齐时整列都在跳。
        let size_text = match entry.kind.is_dir() {
            true => String::new(),
            false => human_size(entry.size),
        };
        let time_text = age_text(entry.modified, scene.now);
        let detail_color = if selected {
            t.on_primary_container.fade(0.8)
        } else {
            t.on_surface_variant
        };
        text.draw_right(
            canvas,
            &size_text,
            Rect::new(
                columns[1].x + 4.0,
                rect.y,
                (columns[1].w - 8.0).max(0.0),
                rect.h,
            ),
            caption,
            detail_color,
        );
        text.draw_right(
            canvas,
            &time_text,
            Rect::new(
                columns[2].x + 4.0,
                rect.y,
                (columns[2].w - 8.0).max(0.0),
                rect.h,
            ),
            caption,
            detail_color,
        );

        let name_x = icon_rect.right() + 10.0;
        let name_rect = Rect::new(
            name_x,
            rect.y,
            (columns[0].right() - name_x - 8.0).max(0.0),
            rect.h,
        );
        let name_color = if selected {
            t.on_primary_container
        } else {
            t.on_surface
        };
        text.draw_ellipsized(
            canvas,
            entry.shown_name(nav.show_ext),
            name_rect,
            scene.scale.role(TypeRole::Body),
            name_color,
        );
    }
}

/// 多选时给「焦点行」补一圈细描边。
///
/// 高亮块回答「哪些被选中」，描边回答「键盘现在落在哪一行」。单选时两者
/// 重合，不画描边，免得同一处叠两层视觉重量。
fn draw_focus_ring(canvas: &mut Canvas, rect: Rect, scene: &Scene) {
    canvas.stroke_rounded_rect(
        rect.shrink(1.0),
        radius_all(widget::radius(rect.w, rect.h)),
        1.0,
        scene.tokens.primary.fade(0.6),
    );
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
    let cell_rows = layout::visible_grid_rows(layout);
    // `scroll` 的单位是条目，换算成「已经滚过去几行格子」才能少画整屏之外的格子。
    let offset = nav.scroll / columns as f32;
    let first_row = offset.floor().max(0.0) as usize;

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
            let selected = nav.is_selected(index);
            let focused = index == nav.cursor;
            if selected {
                widget::selected_row(canvas, rect, t, scene.shape);
                if focused && nav.selection_len() > 1 {
                    draw_focus_ring(canvas, rect, scene);
                }
            } else {
                widget::list_row_feedback(
                    canvas,
                    rect,
                    t,
                    scene.shape,
                    scene.rows.get(index),
                );
            }
            let side = scene.icon_size.clamp(32.0, 72.0);
            let icon_rect = Rect::new(
                rect.center_x() - side * 0.5,
                rect.y + 8.0,
                side,
                side,
            );
            match scene.thumbs.get(&entry.path) {
                Some(thumb) => draw_thumb(canvas, thumb, icon_rect, t),
                None => {
                    draw_entry_icon(canvas, entry.kind, icon_rect, selected, t)
                }
            }
            let label_rect = Rect::new(
                rect.x + 6.0,
                icon_rect.bottom() + 6.0,
                (rect.w - 12.0).max(0.0),
                (rect.bottom() - icon_rect.bottom() - 8.0).max(0.0),
            );
            let name_color = if selected {
                t.on_primary_container
            } else {
                t.on_surface
            };
            // 网格标签是同一份文件名的紧凑排布，字号取小一档，单行放得下。
            let name_size = scene.scale.role(TypeRole::BodySmall);
            let name = text.ellipsize(
                entry.shown_name(nav.show_ext),
                label_rect.w,
                name_size,
            );
            let baseline = label_rect.y
                + (label_rect.h + text.ascent(name_size)
                    - text.descent(name_size))
                    * 0.5;
            let width = text.measure(&name, name_size);
            text.draw(
                canvas,
                &name,
                label_rect.x + (label_rect.w - width).max(0.0) * 0.5,
                baseline,
                name_size,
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

/// 画缩略图：底板 + 按比例内嵌的位图 + 一圈细描边。
///
/// 底板让图片与行底、格子底拉开层次；图片按原始长宽比塞进方框，
/// 不拉伸、不裁切，照片和截图都不会变形。圆角与全桌面同一条曲线，
/// 按缩略图自身宽高算出，和它所在的列表行、网格格同一种拐角。
fn draw_thumb(canvas: &mut Canvas, thumb: &Thumb, area: Rect, tokens: &Tokens) {
    let radii = radius_all(widget::radius_rect(area));
    canvas.fill_rounded_rect(area, radii, tokens.surface_highest);
    let inner = fit(thumb, area.shrink(2.0));
    canvas.draw_rgba(inner, thumb.width, thumb.height, &thumb.pixels);
    canvas.stroke_rounded_rect(
        area,
        radii,
        1.0,
        tokens.outline_variant.fade(0.6),
    );
}

/// 按长宽比把位图塞进方框并居中。
fn fit(thumb: &Thumb, area: Rect) -> Rect {
    let aspect = thumb.width as f32 / thumb.height.max(1) as f32;
    let (w, h) = if area.w / area.h.max(0.001) > aspect {
        (area.h * aspect, area.h)
    } else {
        (area.w, area.w / aspect.max(0.001))
    };
    Rect::new(
        area.center_x() - w * 0.5,
        area.center_y() - h * 0.5,
        w.max(1.0),
        h.max(1.0),
    )
}

fn draw_status(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    // 状态栏与侧栏同一种薄板材质，底边不再用硬色块收尾。
    widget::plate(canvas, layout.status, [0.0; 4], t, t.surface_low);
    canvas.hline(
        layout.status.x,
        layout.status.y,
        layout.status.w,
        1.0,
        t.outline_variant,
    );

    let nav = scene.nav;
    // 路径已经由标题栏的搜索框承担，状态栏左侧改为「选中项」，避免同一信息出现两次。
    // 多选时写总数：光标只代表焦点，念出它的名字会让人误以为只选了一条。
    let left_text = match nav.selection_len() {
        0 => format!("{} 项", nav.visible_len()),
        1 => match nav.selected_paths().first() {
            Some(path) => format!("已选择：{}", ops::describe(path)),
            None => format!("{} 项", nav.visible_len()),
        },
        count => format!("已选择 {count} 项"),
    };
    let left = Rect::new(
        layout.status.x + 12.0,
        layout.status.y,
        (layout.status.w * 0.6).max(0.0),
        layout.status.h,
    );
    let status_size = scene.scale.role(TypeRole::BodySmall);
    text.draw_ellipsized(
        canvas,
        &left_text,
        left,
        status_size,
        t.on_surface_variant,
    );

    let right_text = match &nav.message {
        Some(message) => message.clone(),
        None => format!("{} 项", nav.visible_len()),
    };
    let width = text.measure(&right_text, status_size);
    let right = Rect::new(
        (layout.status.right() - width - 12.0).max(0.0),
        layout.status.y,
        width,
        layout.status.h,
    );
    let color = match nav.message_error {
        true => t.error,
        false => t.on_surface_variant,
    };
    text.draw_ellipsized(canvas, &right_text, right, status_size, color);
}

/// 拖动浮标：贴在指针右下角的小卡片，写「正在拖几项」。
///
/// 卡片贴着指针走，所以每帧重新定位；越出窗口时向内收，不让它被裁掉半截。
fn draw_drag(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(ref drag) = scene.drag else {
        return;
    };
    let t = scene.tokens;
    let bounds = canvas.bounds();
    let label = match drag.count {
        1 => String::from("1 项"),
        count => format!("{count} 项"),
    };
    let size = scene.scale.role(TypeRole::BodySmall);
    let height = 30.0;
    let width = text.measure(&label, size) + 26.0;
    let x = (drag.pos.0 + 16.0)
        .min(bounds.right() - width - 8.0)
        .max(bounds.x + 8.0);
    let y = (drag.pos.1 + 16.0)
        .min(bounds.bottom() - height - 8.0)
        .max(bounds.y + 8.0);
    let rect = Rect::new(x, y, width, height);
    widget::floating(canvas, rect, height * 0.5, t, 3, t.surface_high);
    text.draw_centered(canvas, &label, rect, size, t.on_surface);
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
    // 抽屉：整块沿 y 轴平移，超出去的那些像素被卡片自身裁掉，看到的
    // 就是从按钮那一侧被拉开的过程，而不是原地淡入。
    let shift = drawer_shift(geometry.card.h, view.progress);
    let previous_clip = canvas.clip();
    canvas.set_clip(Some(previous_clip.intersect(geometry.card)));
    // 浮层必须与底下的列表拉开层次：投影压住内容，卡片近乎不透明。
    widget::menu_surface(canvas, shifted(geometry.card, shift), t, shape);
    for (index, item) in view.items.iter().enumerate() {
        let Some(rect) = geometry.items.get(index).copied() else {
            continue;
        };
        let rect = shifted(rect, shift);
        if item.enabled {
            widget::feedback_overlay(
                canvas,
                rect,
                radius_all(widget::radius(rect.w, rect.h)),
                t,
                view.feedback.get(index),
            );
        }
        let color = match (item.enabled, item.danger, item.active) {
            (false, _, _) => t.on_surface.fade(0.38),
            (true, true, _) => t.error,
            (true, false, true) => t.primary,
            (true, false, false) => t.on_surface,
        };
        // 开关项右侧放一枚对勾，文字段让出它的位置，长词不会被压到勾上。
        let text_w = rect.w - 24.0 - if item.active { 20.0 } else { 0.0 };
        let label_rect =
            Rect::new(rect.x + 12.0, rect.y, text_w.max(0.0), rect.h);
        text.draw_ellipsized(
            canvas,
            item.label,
            label_rect,
            scene.scale.role(TypeRole::Body),
            color,
        );
        if item.active {
            let check = Rect::new(
                rect.right() - 26.0,
                rect.center_y() - 8.0,
                16.0,
                16.0,
            );
            icon::check(canvas, check, t.primary);
        }
    }
    canvas.set_clip(Some(previous_clip));
}

/// 排序菜单前六项对应的排序键；最后一项是显示隐藏文件的开关。
pub const SORT_OPTIONS: [FileSort; layout::SORT_SORTS] = [
    FileSort::Name,
    FileSort::NameDesc,
    FileSort::Modified,
    FileSort::ModifiedAsc,
    FileSort::Size,
    FileSort::Kind,
];

/// 排序菜单各项的文案，下标与 [`layout::SortMenu::items`] 一致。
const SORT_LABELS: [&str; layout::SORT_MENU_ITEMS] =
    ["A-Z", "Z-A", "最后修改", "最早修改", "大小", "类型"];

/// 排序菜单的反馈槽总数：减、加，加上全部菜单项。
pub const SORT_SLOTS: usize = layout::SORT_MENU_ITEMS + 2;

/// 命中结果到反馈槽下标的映射。
pub fn sort_slot(hit: layout::SortHit) -> usize {
    match hit {
        layout::SortHit::Smaller => 0,
        layout::SortHit::Larger => 1,
        layout::SortHit::Item(index) => index + 2,
    }
}

/// 排序菜单：投影 + 卡片 + 图标大小一行 + 分割线 + 六档排序。
///
/// 排序是「就地生效」的菜单：点完不收起，加减图标大小也能连点，
/// 结果直接反映在底下的列表上，因此不需要确认步骤。
fn draw_sort_menu(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(ref view) = scene.sort_menu else {
        return;
    };
    let t = scene.tokens;
    let nav = scene.nav;
    let geometry = view.geometry;
    // 与三点菜单同一套抽屉：整块沿 y 轴平移，被卡片矩形裁掉超出的部分。
    let shift = drawer_shift(geometry.card.h, view.progress);
    let previous_clip = canvas.clip();
    canvas.set_clip(Some(previous_clip.intersect(geometry.card)));
    widget::menu_surface(canvas, shifted(geometry.card, shift), t, scene.shape);
    let size = scene.scale.role(TypeRole::Body);

    // 顶部一行：左边写「图标大小」，右边并排减号与加号。
    let label_rect = Rect::new(
        geometry.header.x + 12.0,
        geometry.header.y + shift,
        (geometry.smaller.x - geometry.header.x - 18.0).max(0.0),
        geometry.header.h,
    );
    text.draw_ellipsized(
        canvas,
        "图标大小",
        label_rect,
        size,
        t.on_surface_variant,
    );
    sort_step(
        canvas,
        shifted(geometry.smaller, shift),
        t,
        view.feedback.get(sort_slot(layout::SortHit::Smaller)),
        |canvas, rect| {
            icon::minus(canvas, rect, t.on_surface);
        },
    );
    sort_step(
        canvas,
        shifted(geometry.larger, shift),
        t,
        view.feedback.get(sort_slot(layout::SortHit::Larger)),
        |canvas, rect| {
            icon::plus(canvas, rect, t.on_surface);
        },
    );

    for rule in geometry.rules {
        canvas.hline(
            rule.x,
            rule.center_y() + shift,
            rule.w,
            1.0,
            t.outline_variant.fade(0.6),
        );
    }

    for (index, rect) in geometry.items.iter().enumerate() {
        let rect = shifted(*rect, shift);
        widget::feedback_overlay(
            canvas,
            rect,
            radius_all(widget::radius(rect.w, rect.h)),
            t,
            view.feedback.get(sort_slot(layout::SortHit::Item(index))),
        );
        // 当前生效的那一项用主色，并在右侧打勾；显示隐藏文件按开关状态判断。
        let active = match SORT_OPTIONS.get(index) {
            Some(sort) => nav.sort == *sort,
            None => nav.show_hidden,
        };
        let color = match active {
            true => t.primary,
            false => t.on_surface,
        };
        let label_rect =
            Rect::new(rect.x + 12.0, rect.y, (rect.w - 40.0).max(0.0), rect.h);
        text.draw_ellipsized(
            canvas,
            SORT_LABELS[index],
            label_rect,
            size,
            color,
        );
        if active {
            let check = Rect::new(
                rect.right() - 26.0,
                rect.center_y() - 8.0,
                16.0,
                16.0,
            );
            icon::check(canvas, check, t.primary);
        }
    }
    canvas.set_clip(Some(previous_clip));
}

/// 抽屉的当前位移：`progress` 为 `1` 时是 `0`（卡片就位），`0` 时整块
/// 退到卡片上边界之外，被卡片自身裁得一个像素都不剩。
fn drawer_shift(travel: f32, progress: f32) -> f32 {
    -(1.0 - progress.clamp(0.0, 1.0)) * travel.max(0.0)
}

/// 把矩形整体沿 y 轴平移。
fn shifted(rect: Rect, shift: f32) -> Rect {
    Rect::new(rect.x, rect.y + shift, rect.w, rect.h)
}

/// 排序菜单里的减号 / 加号：小一号的图标按钮，反馈进度各自独立。
fn sort_step(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    feedback: Feedback,
    draw_icon: impl Fn(&mut Canvas, Rect),
) {
    let content = widget::icon_button_feedback(canvas, rect, tokens, feedback);
    draw_icon(canvas, content);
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

    let radii = radius_all(widget::radius(dialog.card.w, dialog.card.h));
    canvas.fill_rounded_rect(dialog.card, radii, t.surface_high);
    canvas.stroke_rounded_rect(dialog.card, radii, 1.0, t.outline_variant);

    text.draw_ellipsized(
        canvas,
        prompt.title(),
        dialog.title,
        scene.scale.role(TypeRole::SectionTitle),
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
        scene.scale.role(TypeRole::Body),
        t.on_surface,
    );
    if focused && scene.caret_on {
        let caret_x = field.x
            + text.measure(&prompt.text, scene.scale.role(TypeRole::Body))
            + 1.0;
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
        scene.scale.role(TypeRole::BodySmall),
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
        scene.scale.role(TypeRole::Body),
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
        scene.scale.role(TypeRole::Body),
        if prompt.danger() { t.error } else { t.primary },
    );
}

/// 排序键对应到哪一列：名称列高亮名称排序，大小与时间各归各列。
fn sort_column(sort: FileSort) -> Option<Column> {
    match sort {
        FileSort::Name | FileSort::NameDesc => Some(Column::Name),
        FileSort::Size => Some(Column::Size),
        FileSort::Modified | FileSort::ModifiedAsc => Some(Column::Modified),
        FileSort::Kind => None,
    }
}

/// 命中测试：返回 `(行号, 位置号, 按钮)`。行号是「可见条目」下标，与 [`Nav::cursor`] 同一坐标系。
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
    if layout.new_tab.contains(x, y) {
        hit.button = Some(Button::NewTab);
        return hit;
    }
    if layout.sort_menu.contains(x, y) {
        hit.button = Some(Button::SortMenu);
        return hit;
    }
    for (index, button) in [(0usize, Button::ViewList), (1, Button::ViewGrid)] {
        if layout::view_segment(layout, index).contains(x, y) {
            hit.button = Some(button);
            return hit;
        }
    }
    // 三点按钮压在搜索框内部右端，先于整块搜索框判定，
    // 否则点它只会落成「聚焦搜索框」。
    if layout.search_menu.contains(x, y) {
        hit.button = Some(Button::SearchMenu);
        return hit;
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
                if let Some(index) =
                    layout::cell_at(layout, nav.scroll, columns, x, y)
                {
                    if index < nav.visible_len() {
                        hit.row = Some(index);
                    }
                }
            }
            _ => {
                // 列表的行号是「可见条目」下标，落点要先减去已经滚过去的行。
                if let Some(row) = layout::row_at(layout, x, y) {
                    let index = row + nav.scroll.floor().max(0.0) as usize;
                    if index < nav.visible_len() {
                        hit.row = Some(index);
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
    NewTab,
    Back,
    Forward,
    SortMenu,
    Search,
    /// 搜索框右端的三点按钮：展开显示扩展名、隐藏文件与新建等动作。
    SearchMenu,
    ViewList,
    ViewGrid,
}

impl Button {
    /// 工具栏按钮全集，反馈进度按下标索引。
    pub const ALL: [Button; 8] = [
        Button::NewTab,
        Button::Back,
        Button::Forward,
        Button::SortMenu,
        Button::Search,
        Button::SearchMenu,
        Button::ViewList,
        Button::ViewGrid,
    ];

    /// 在 [`Self::ALL`] 中的下标，未收录的按钮返回 `None`。
    pub fn index(self) -> Option<usize> {
        Self::ALL.iter().position(|item| *item == self)
    }
}
