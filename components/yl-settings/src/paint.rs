//! 设置视图：把页面与行状态画成像素。
//!
//! 与文件管理器一致，绘制不持有状态；值由调用方从配置文件读好后传进来。

use std::path::PathBuf;

use yl_ui::chrome::{self, Chrome, ChromeScene, ChromeSpec};
use yl_ui::field::Field;
use yl_ui::hit;
use yl_ui::icon;
use yl_ui::paint::Canvas;
use yl_ui::style::{Shape, Spacing, Tokens, TypeRole, TypeScale};
use yl_ui::text::TextEngine;
use yl_ui::widget::{self, WidgetState};
use yl_ui::{radius_all, slide_rect, Feedback, FeedbackSet, Rect};

use yl_core::desktop::AppEntry;

use crate::layout::{self, Layout};
use crate::model::{
    section_breaks, Kind, NavEntry, Page, PageIcon, Value, PAGES, STYLE_LABELS,
};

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
    /// 正在捕获快捷键的行下标；捕获期间该行的胶囊显示「按下新组合键」。
    pub capture: Option<usize>,
    /// 页头关闭按钮的反馈进度。
    pub close: Feedback,
    pub scroll: f32,
    /// 导航栏的滚动位置（像素）。
    pub nav_scroll: f32,
    /// 内置壁纸缩略图，与 [`crate::model::STYLE_OPTIONS`] 一一对应。
    pub thumbs: &'a [Canvas],
    /// 壁纸画廊磁贴的悬停 / 按下进度。
    pub tiles: &'a FeedbackSet,
    /// 当前正在使用的内置风格下标。
    pub active_tile: Option<usize>,
    /// 当前壁纸来自本地图片时的路径；内置风格时为 `None`。
    pub wallpaper_file: Option<&'a str>,
    /// 「应用」页的已安装应用列表。
    pub apps: &'a [AppEntry],
    pub picker: Option<PickerView<'a>>,
    /// 多选行展开的下拉菜单；没展开时为 `None`。
    pub menu: Option<MenuView<'a>>,
    /// 「用户」页的账户卡片；其它页为 `None`。
    pub user: Option<UserView<'a>>,
    /// 修改密码对话框；没打开时为 `None`。
    pub password: Option<PasswordView<'a>>,
    /// 侧栏搜索框里的文字。
    pub search: &'a Field,
    /// 搜索框是否聚焦（画光标用）。
    pub search_focus: bool,
    /// 这一帧光标是否该亮：相位由主循环按时间算，绘制层只管画或不画。
    pub caret_on: bool,
    /// 侧栏头部：账户名、副标题与头像。
    pub account_name: &'a str,
    pub account_detail: &'a str,
    pub account_avatar: Option<&'a Canvas>,
    /// 侧栏头部的悬停 / 按下进度：0 头像、1 搜索框。
    pub head: &'a FeedbackSet,
    /// 导航栏实际显示的行：搜索时是平铺的命中项，空搜索时是分组头 + 页项。
    pub nav: &'a [NavEntry],
}

/// 「用户」页的账户卡片视图。
pub struct UserView<'a> {
    pub user: &'a str,
    pub name: &'a str,
    pub detail: &'a str,
    pub home: &'a str,
    pub shell: &'a str,
    /// 头像来源（`~/.face` 之类），没有头像时是「默认头像」。
    pub avatar_path: &'a str,
    pub avatar: Option<&'a Canvas>,
}

/// 修改密码对话框里的一个输入框。
pub struct PasswordFieldView {
    pub label: &'static str,
    /// 已按长度遮成圆点的内容。
    pub value: String,
    pub focused: bool,
}

/// 修改密码对话框视图。
pub struct PasswordView<'a> {
    pub fields: Vec<PasswordFieldView>,
    pub error: Option<String>,
    pub busy: bool,
    /// 取消 / 提交两个按钮的悬停 / 按下进度。
    pub actions: &'a FeedbackSet,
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
    /// 抽屉进度：`0` 完全收在控件里、`1` 完全展开。
    pub progress: f32,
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
    /// 弹窗标题：壁纸与头像共用一个选择器，标题说明这次在选什么。
    pub title: &'a str,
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
    // 整窗是一块实心的 M3 表面：铺满表面色即可，层级交给各层薄板。
    canvas.clear(yl_ui::Color::TRANSPARENT);
    let bounds = canvas.bounds();
    widget::window_glass(canvas, bounds, scene.tokens);
    draw_header(canvas, text, scene);
    draw_sidebar(canvas, text, scene);
    draw_rows(canvas, text, scene);
    if let Some(picker) = scene.picker {
        draw_picker(canvas, text, scene, picker);
    }
    if let Some(menu) = scene.menu {
        draw_menu(canvas, text, scene, menu);
    }
    // 密码对话框压在所有浮层之上：打开时其余弹窗都已收起。
    if let Some(password) = &scene.password {
        draw_password(canvas, text, scene, password);
    }
}

fn draw_header(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let chrome = chrome_for(&scene.layout, scene.scale);
    // 页头版式与其它窗口同源：左侧设置图标 + 标题，右侧关闭按钮。
    chrome::draw(
        canvas,
        text,
        &chrome,
        &ChromeScene {
            title: HEADER_TITLE,
            icon: Some("settings"),
            subtitle: None,
            close: scene.close,
            tokens: scene.tokens,
            shape: scene.shape,
            scale: scene.scale,
        },
    );
}

/// 页头标题：整个窗口只有这一处标题，写「设置」就够了。
pub const HEADER_TITLE: &str = "设置";

/// 把窗口页头的固定尺寸翻译成外壳参数。
///
/// 页头高度、内边距、关闭按钮边长都沿用 [`crate::layout`] 里已有的常量，
/// 这样外壳画出来的关闭按钮与命中测试用的 `layout.close` 完全重合。
pub fn chrome_for(layout: &crate::layout::Layout, scale: &TypeScale) -> Chrome {
    let header = layout.header;
    let mut spec =
        ChromeSpec::new(&Spacing::standard(), scale).with_height(header.h);
    spec.pad = crate::layout::PAD;
    spec.close_size = crate::layout::CLOSE_SIZE;
    // 页头不再画分割线：它与侧栏、内容区各自是一张卡片，靠留白分开。
    spec.divider = false;
    Chrome::compute(header, spec)
}

fn draw_sidebar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    // 窗口过窄时侧栏不参与布局，没有可画的内容。
    if layout.sidebar.w <= 0.0 {
        return;
    }
    // 侧栏是一张独立卡片：圆角、细描边、与窗口边缘留一段空白，不再靠分割线
    // 与内容区分界。
    let previous_clip = canvas.clip();
    canvas.set_clip(Some(previous_clip.intersect(layout.sidebar)));
    let radii = radius_all(widget::radius(layout.sidebar.w, layout.sidebar.h));
    canvas.fill_rounded_rect(layout.sidebar, radii, t.surface_low);
    canvas.stroke_rounded_rect(
        layout.sidebar,
        radii,
        1.0,
        t.outline_variant.with_alpha(0.45),
    );
    draw_sidebar_head(canvas, text, scene);
    draw_sidebar_nav(canvas, text, scene);
    canvas.set_clip(Some(previous_clip));
}

/// 侧栏头部：头像行在最上，搜索框紧贴其下。
fn draw_sidebar_head(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
) {
    draw_sidebar_profile(canvas, text, scene);
    draw_sidebar_search(canvas, text, scene);
}

/// 头像行：头像 + 姓名 + 副标题，整行是一颗进入账户页的按钮。
fn draw_sidebar_profile(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let row = layout.profile;
    if row.w <= 0.0 {
        return;
    }
    let radii = radius_all(widget::radius(row.w, row.h));
    widget::feedback_overlay(canvas, row, radii, t, scene.head.get(0));
    draw_sidebar_avatar(canvas, text, scene, layout.avatar);
    let (name, detail) = layout::profile_text(layout);
    text.draw_ellipsized(
        canvas,
        scene.account_name,
        name,
        scene.scale.role(TypeRole::Body),
        t.on_surface,
    );
    text.draw_ellipsized(
        canvas,
        scene.account_detail,
        detail,
        scene.scale.role(TypeRole::BodySmall),
        t.on_surface_variant,
    );
}

/// 账户头像：一枚圆钮，悬停反馈由整条头像行统一给出。
fn draw_sidebar_avatar(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    rect: Rect,
) {
    let t = scene.tokens;
    let radius = rect.w * 0.5;
    match scene.account_avatar {
        Some(avatar) => canvas.draw_layer(
            avatar,
            rect.x.round() as i32,
            rect.y.round() as i32,
        ),
        None => {
            // 没有图片时用主色系的圆形色块 + 首字母，和锁屏的字母头像同一形态。
            let (bg, fg) = t.avatar_colors(seed_of(scene.account_name), false);
            canvas.fill_circle(rect.center_x(), rect.center_y(), radius, bg);
            let initial = scene
                .account_name
                .chars()
                .next()
                .map(|ch| ch.to_uppercase().to_string())
                .unwrap_or_default();
            text.draw_centered(
                canvas,
                &initial,
                rect,
                widget::avatar_initial_size(radius),
                fg,
            );
        }
    }
    // 一圈细描边：头像是圆的，没有边线时和侧栏底色容易糊在一起。
    canvas.fill_ring(
        rect.center_x(),
        rect.center_y(),
        radius - 1.0,
        radius,
        t.outline_variant.with_alpha(0.6),
    );
}

/// 搜索框里文字实际占用的矩形：左边让出放大镜，右边留出内边距。
///
/// 绘制与输入法光标上报共用这一份几何，光标才会贴在最后一个字后面，候选窗
/// 也才会贴着正在拼写的字弹出来。
pub fn search_text_rect(field: Rect) -> Rect {
    let pad = field.h * 0.30;
    let icon = Rect::new(field.x + pad, field.center_y() - 8.0, 16.0, 16.0);
    let x = icon.right() + 8.0;
    Rect::new(x, field.y, (field.right() - 12.0 - x).max(0.0), field.h)
}

/// 搜索框：与文件管理器的搜索框共用同一份原语，胶囊底色浮在侧栏之上。
fn draw_sidebar_search(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
) {
    let t = scene.tokens;
    let field = scene.layout.search;
    if field.w <= 0.0 {
        return;
    }
    // 侧栏的搜索框与全桌面其它输入框同一档：圆角由控件层统一定义。
    let radii = radius_all(widget::radius(field.w, field.h));
    let content = widget::search_field(canvas, field, t, scene.search_focus);
    widget::feedback_overlay(canvas, field, radii, t, scene.head.get(1));
    let icon_rect = Rect::new(content.x, field.center_y() - 8.0, 16.0, 16.0);
    icon::search(canvas, icon_rect, t.on_surface_variant);
    // 文字右端止于搜索框内边距，与左端图标对称。
    let text_rect = search_text_rect(field);
    let size = scene.scale.role(TypeRole::Body);

    // 占位文案排在光标之后：两者叠在一起时先画字再画光标，光标压住首字的
    // 一角会显得脏。空框的光标固定在起点，提示语从这里往右让一点。拼写期间
    // 不算空框：预编辑串正排在光标处，占位文案再画一遍就会和拼音糊在一起。
    let caret = scene.search.caret_rect(text, text_rect, size);
    if scene.search.is_empty() && !scene.search.composing() {
        let x = caret.x + 4.0;
        text.draw_ellipsized(
            canvas,
            "搜索设置",
            Rect::new(
                x,
                text_rect.y,
                (text_rect.right() - x).max(0.0),
                text_rect.h,
            ),
            size,
            t.on_surface_variant.fade(0.7),
        );
    }

    scene.search.draw(
        canvas,
        text,
        text_rect,
        size,
        t,
        scene.search_focus && scene.caret_on,
    );
}

/// 分组卡片的外接矩形：行矩形上下各收一档，相邻两组之间就留出空白。
///
/// 行高与命中区域都不动，只收卡片本身，因此滚动、点击与画出来的内容仍然
/// 一一对应。
fn group_card(head: Rect, tail: Rect) -> Rect {
    let gap = layout::ROW_CARD_GAP;
    Rect::new(
        head.x,
        head.y + gap,
        head.w,
        (tail.bottom() - head.y - gap * 2.0).max(0.0),
    )
}

/// 单行在卡片里的可见范围：组首行从卡片上边算起、组尾行到卡片下边为止，
/// 中间行让开上方那条分隔线。悬停层用这一块，卡片上下那两条空白和组内的
/// 细线都不会被状态色盖掉。
fn row_card_rect(row: Rect, first: bool, last: bool) -> Rect {
    let gap = layout::ROW_CARD_GAP;
    let top = if first { gap } else { 1.0 };
    let bottom = if last { gap } else { 0.0 };
    Rect::new(row.x, row.y + top, row.w, (row.h - top - bottom).max(0.0))
}

/// 侧栏导航悬停层的浓度：比列表默认的 8% 更淡一档。
///
/// 侧栏每一行都压在一张分组卡片上，卡片本身已经比窗口表面高一档，再叠
/// 8% 的表面色会把「卡片」和「悬停块」糊成一片；5% 只把被划过的那一块
/// 轻轻提亮，选中态的主色实心块仍然是唯一的强信号。
const NAV_HOVER_TINT: f64 = 0.05;

/// 导航行按分组切成连续区间，每组画一张完整卡片。
fn nav_ranges(entries: &[NavEntry]) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for row in 1..=entries.len() {
        if row == entries.len() || entries[row].group != entries[start].group {
            ranges.push((start, row));
            start = row;
        }
    }
    ranges
}

/// 一级 / 二级导航：分组头可折叠，组内页项显示图标 + 标题 + 说明。
///
/// 组内所有行首尾相接拼成一张连续卡片，组与组之间只靠留白断开；选中态
/// 是一条在页项之间连续滑动的圆角块。
fn draw_sidebar_nav(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    if scene.nav.is_empty() {
        // 搜索没命中时留一行提示，免得侧栏看起来像渲染失败。
        let rect = Rect::new(
            layout.sidebar.x + crate::layout::SIDEBAR_PAD,
            crate::layout::nav_top(layout),
            (layout.sidebar.w - crate::layout::SIDEBAR_PAD * 2.0).max(0.0),
            crate::layout::NAV_ITEM_H,
        );
        text.draw_ellipsized(
            canvas,
            "没有匹配的设置页",
            rect,
            scene.scale.role(TypeRole::Body),
            t.on_surface_variant,
        );
        return;
    }
    let geom = layout::nav_geom(layout, scene.nav, scene.nav_scroll);
    // 滚出导航视口的行不该压到搜索框或状态栏上。
    let previous_clip = canvas.clip();
    canvas.set_clip(Some(previous_clip.intersect(layout::nav_view(layout))));
    // 每组只画一张卡片：四角同一半径，左右两条边是笔直的。逐行画圆角会在
    // 行与行的交界处留下一串小缺口，整条边看起来像花瓣。
    for (start, end) in nav_ranges(scene.nav) {
        let visible: Vec<Rect> = (start..end)
            .filter(|row| layout::nav_row_visible(&scene.nav[*row]))
            .filter_map(|row| geom.rows.get(row).copied())
            .collect();
        let (Some(head), Some(tail)) = (visible.first(), visible.last()) else {
            continue;
        };
        let card = Rect::new(
            head.x,
            head.y,
            head.w,
            (tail.bottom() - head.y).max(0.0),
        );
        let card_radius = radius_all(widget::radius(card.w, card.h));
        canvas.fill_rounded_rect(card, card_radius, t.surface_high);
        canvas.stroke_rounded_rect(
            card,
            card_radius,
            1.0,
            t.outline_variant.with_alpha(0.45),
        );
    }
    // 悬停 / 按下：与选中态同一块内缩胶囊，只把主色换成中性灰的状态层。
    // 形状一致，一眼就能看出「这一项可以点」；颜色不同，又不会把悬停误认成
    // 已经选中的页。胶囊比卡片小一圈，卡片底色与组内边界仍然露在外面。
    for (row, entry) in scene.nav.iter().enumerate() {
        let Some(rect) = geom.rows.get(row).copied() else {
            continue;
        };
        if !layout::nav_row_visible(entry)
            || entry.page == Some(scene.page_index)
        {
            continue;
        }
        let pill = layout::nav_highlight(rect, entry.reveal);
        widget::hover_tint(
            canvas,
            pill,
            radius_all(widget::radius(pill.w, pill.h)),
            t.on_surface,
            scene.pages.get(row),
            NAV_HOVER_TINT,
        );
    }
    // 选中态：一整块高亮按滑动进度在页项之间插值移动，切页时连续滑过去，
    // 而不是原地淡出淡入。分组头不占高亮位，因此高亮块只会在页项之间走。
    // 页项被收进折叠分组时目标是 -1，高亮块随进度淡出。
    if scene.nav_pill >= -1.0 {
        let alpha = (scene.nav_pill + 1.0).clamp(0.0, 1.0);
        if alpha > 0.001 {
            if let Some(pill) = slide_rect(&geom.pages, scene.nav_pill.max(0.0))
            {
                canvas.fill_rounded_rect(
                    pill,
                    radius_all(widget::radius(pill.w, pill.h)),
                    t.primary_container.fade(f64::from(alpha)),
                );
            }
        }
    }
    let mut slot = 0;
    for (row, entry) in scene.nav.iter().enumerate() {
        let Some(rect) = geom.rows.get(row).copied() else {
            continue;
        };
        match entry.page {
            Some(page_index) => {
                // 槽位按行序列数，不看这一行现在多高：折叠中的行仍然占位，
                // 否则高亮块会在动画中途认错页。
                let index = slot;
                slot += 1;
                if !layout::nav_row_visible(entry) {
                    continue;
                }
                let Some(page) = PAGES.get(page_index) else {
                    continue;
                };
                // 高亮块覆盖到哪，图标与文字就亮到哪：过渡期间两项同时处于中间色。
                let emphasis = (1.0 - (scene.nav_pill - index as f32).abs())
                    .clamp(0.0, 1.0);
                if entry.reveal >= 1.0 {
                    draw_page_item(canvas, text, scene, rect, page, emphasis);
                } else {
                    // 折叠 / 展开的中途：内容按整行高度整体上移，再被自己的行
                    // 矩形裁掉。看起来就是整行像抽屉一样被推回去、再拉出来，
                    // 而不是原地压扁或淡出。
                    let hidden =
                        (1.0 - entry.reveal) * crate::layout::NAV_ITEM_H;
                    let content = Rect::new(
                        rect.x,
                        rect.y - hidden,
                        rect.w,
                        crate::layout::NAV_ITEM_H,
                    );
                    let clip = previous_clip.intersect(rect);
                    canvas.set_clip(Some(clip));
                    draw_page_item(
                        canvas, text, scene, content, page, emphasis,
                    );
                    canvas.set_clip(Some(previous_clip));
                }
            }
            None => {
                if layout::nav_row_visible(entry) {
                    draw_group_header(canvas, text, scene, rect, entry);
                }
            }
        }
    }
    canvas.set_clip(Some(previous_clip));
}

/// 一级分组头：图标 + 组名 + 行尾的折叠箭头。
///
/// 箭头靠右对齐到行尾，而不是紧贴标题：一列分组头的箭头因此上下对齐成
/// 一条竖线，扫一眼就能看出哪些组可折叠、各自的开关状态；标题也不必因为
/// 长短不同而把箭头挤来挤去。箭头朝向跟抽屉进度连续插值，收起时朝右、
/// 展开时朝下，中途正好转到 45°，和行高的收缩是同一段动画。
fn draw_group_header(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    rect: Rect,
    entry: &NavEntry,
) {
    let t = scene.tokens;
    let Some(group) = crate::model::NAV_GROUPS.get(entry.group) else {
        return;
    };
    // 组内页项的展开进度：分组头自己不收缩，箭头靠它转。
    let reveal = scene
        .nav
        .iter()
        .find(|other| other.group == entry.group && other.page.is_some())
        .map(|other| other.reveal)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);

    let glyph = crate::layout::NAV_HEADER_GLYPH;
    let icon_rect = Rect::new(
        rect.x + crate::layout::NAV_HEADER_GLYPH_INSET,
        rect.center_y() - glyph * 0.5,
        glyph,
        glyph,
    );
    draw_page_icon(canvas, group.icon, icon_rect, t.on_surface_variant);

    let chevron = crate::layout::NAV_CHEVRON;
    let chevron_rect = Rect::new(
        rect.right() - crate::layout::NAV_TEXT_INSET - chevron,
        rect.center_y() - chevron * 0.5,
        chevron,
        chevron,
    );

    // 一级与二级菜单同一档字号：两级之间只靠缩进与箭头区分层级，不靠字号。
    let line_h = scene
        .scale
        .line_height(scene.scale.role(TypeRole::Body), false);
    let text_x = icon_rect.right() + 8.0;
    let room =
        (chevron_rect.x - crate::layout::NAV_CHEVRON_GAP - text_x).max(0.0);
    let title_w = text
        .measure(group.title, scene.scale.role(TypeRole::Body))
        .min(room);
    text.draw_ellipsized(
        canvas,
        group.title,
        Rect::new(text_x, rect.center_y() - line_h * 0.5, title_w, line_h),
        scene.scale.role(TypeRole::Body),
        t.on_surface_variant,
    );

    // 收起朝右 (1, 0)，展开朝下 (0, 1)，中间态就是两者之间的角度。
    let dir = (1.0 - reveal, reveal);
    icon::chevron_dir(canvas, chevron_rect, dir, t.on_surface_variant);
}

/// 二级页项：图标圆底 + 标题 + 说明，内容相对分组头缩进一档。
fn draw_page_item(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    rect: Rect,
    page: &Page,
    emphasis: f32,
) {
    let t = scene.tokens;
    // 图标坐在一枚圆底片上，选中时随高亮块一起换成主色系。
    let bubble = Rect::new(
        rect.x + crate::layout::NAV_ICON_INSET + crate::layout::NAV_CHILD_INSET,
        rect.center_y() - crate::layout::NAV_ICON * 0.5,
        crate::layout::NAV_ICON,
        crate::layout::NAV_ICON,
    );
    let bubble_color =
        t.surface_highest.lerp(t.primary.with_alpha(0.22), emphasis);
    canvas.fill_circle(
        bubble.center_x(),
        bubble.center_y(),
        bubble.w * 0.5,
        bubble_color,
    );
    let glyph = crate::layout::NAV_GLYPH;
    let icon_rect = Rect::new(
        bubble.center_x() - glyph * 0.5,
        bubble.center_y() - glyph * 0.5,
        glyph,
        glyph,
    );
    let color = t.on_surface_variant.lerp(t.on_primary_container, emphasis);
    draw_page_icon(canvas, page.icon, icon_rect, color);
    // 标题 + 说明两行：说明用弱色，扫一眼就知道这一页管什么。
    let title_h = scene
        .scale
        .line_height(scene.scale.role(TypeRole::Body), true);
    let hint_h = scene
        .scale
        .line_height(scene.scale.role(TypeRole::BodySmall), false);
    let text_x = bubble.right() + crate::layout::NAV_TEXT_GAP;
    let width =
        (rect.right() - text_x - crate::layout::NAV_TEXT_INSET).max(0.0);
    let top = rect.center_y() - (title_h + hint_h) * 0.5;
    text.draw_ellipsized(
        canvas,
        page.title,
        Rect::new(text_x, top, width, title_h),
        scene.scale.role(TypeRole::Body),
        t.on_surface.lerp(t.on_primary_container, emphasis),
    );
    text.draw_ellipsized(
        canvas,
        page.hint,
        Rect::new(text_x, top + title_h, width, hint_h),
        scene.scale.role(TypeRole::BodySmall),
        t.on_surface_variant
            .lerp(t.on_primary_container, emphasis * 0.85),
    );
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
        PageIcon::Keys => icon::keyboard(canvas, rect, color),
        PageIcon::Term => icon::terminal(canvas, rect, color),
        PageIcon::Notify => icon::bell(canvas, rect, color),
        PageIcon::Motion => icon::play(canvas, rect, color),
        PageIcon::Idle => icon::lock(canvas, rect, color),
        PageIcon::Night => icon::brightness(canvas, rect, color),
        PageIcon::Power => icon::power(canvas, rect, color),
        PageIcon::User => icon::person(canvas, rect, color),
        PageIcon::Files => icon::folder(canvas, rect, color),
        PageIcon::Apps => icon::grid_view(canvas, rect, color),
        PageIcon::Settings => icon::settings(canvas, rect, color),
        PageIcon::About => icon::info(canvas, rect, color),
        PageIcon::Hardware => icon::monitor(canvas, rect, color),
        PageIcon::Plugin => icon::extension(canvas, rect, color),
    }
}

fn draw_rows(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let page: &Page = &PAGES[scene.page_index];
    if page.id == "user" {
        draw_user(canvas, text, scene);
        return;
    }
    if page.id == "apps" {
        draw_apps(canvas, text, scene);
        return;
    }
    let t = scene.tokens;
    let layout = &scene.layout;
    draw_gallery(canvas, text, scene);
    let rows = layout::visible_rows(layout);
    let first = scene.scroll.floor().max(0.0) as usize;
    let breaks = section_breaks(page);
    let ranges = layout::group_ranges(page.rows.len(), &breaks);
    // 行会跟着滚动进出内容区，必须裁在内容区里，否则滚到一半的行会压到页头。
    let previous_clip = canvas.clip();
    canvas.set_clip(Some(previous_clip.intersect(layout.content)));
    // 同一个 `section` 的行拼成一张连续卡片：四角同一半径，行与行之间压一条
    // 细线当分隔。
    let edge = widget::radius(layout.sidebar.w, layout.sidebar.h);
    for (start, end) in ranges.iter().copied() {
        let head = layout::row_rect(layout, start, scene.scroll);
        let tail = layout::row_rect(layout, end - 1, scene.scroll);
        let card = group_card(head, tail);
        if card.bottom() < layout.content.y || card.y > layout.content.bottom()
        {
            continue;
        }
        canvas.fill_rounded_rect(card, radius_all(edge), t.surface_high);
        canvas.stroke_rounded_rect(
            card,
            radius_all(edge),
            1.0,
            t.outline_variant.with_alpha(0.45),
        );
        for slot in start + 1..end {
            let rect = layout::row_rect(layout, slot, scene.scroll);
            canvas.fill_rect(
                Rect::new(
                    rect.x + crate::layout::NAV_TEXT_INSET,
                    rect.y,
                    (rect.w - crate::layout::NAV_TEXT_INSET * 2.0).max(0.0),
                    1.0,
                ),
                t.outline_variant.with_alpha(0.45),
            );
        }
    }

    for (index, row) in page.rows.iter().enumerate().skip(first).take(rows) {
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
        let control = layout::control_rect(rect);
        // 悬停 / 按下层只画在控件上（开关、滑块、下拉胶囊、按钮），不铺满整行：
        // 行只负责定位，反馈落在真正能点的那一小块上，读数时不会整行发亮。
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
            scene.scale.role(TypeRole::Body),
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
            // 键位已经画在右侧胶囊上，副标题再重复一遍没有意义；
            // 捕获期间改成操作提示，用户不用猜怎么取消。
            Kind::Key => match scene.capture == Some(index) {
                true => "按 Esc 取消 · Backspace 清除绑定".to_string(),
                false => row.hint.to_string(),
            },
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
            scene.scale.role(TypeRole::BodySmall),
            t.on_surface_variant,
        );

        draw_control(
            canvas,
            text,
            row.kind,
            &value,
            control,
            index,
            scene.rows.get(index),
            scene,
        );
    }
    canvas.set_clip(Some(previous_clip));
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
        let pad = layout::content_pad(layout);
        let rect = Rect::new(
            layout.content.x + pad,
            layout::rows_top(layout) + 8.0,
            (layout.content.w - pad * 2.0).max(0.0),
            20.0,
        );
        text.draw_ellipsized(
            canvas,
            "没有找到已安装的应用（扫描 $XDG_DATA_DIRS 下的 applications 目录）",
            rect,
            scene.scale.role(TypeRole::BodySmall),
            t.on_surface_variant,
        );
        return;
    }

    // 应用列表每行自成一张卡片，与设置页的分组卡片同一种表面。
    let previous_clip = canvas.clip();
    canvas.set_clip(Some(previous_clip.intersect(layout.content)));
    for index in first..(first + rows).min(scene.apps.len()) {
        let entry = &scene.apps[index];
        let rect = layout::row_rect(layout, index, scene.scroll);
        if rect.bottom() < layout.content.y || rect.y > layout.content.bottom()
        {
            continue;
        }
        let card = group_card(rect, rect);
        let radii = radius_all(widget::radius(card.w, card.h));
        canvas.fill_rounded_rect(card, radii, t.surface_high);
        canvas.stroke_rounded_rect(
            card,
            radii,
            1.0,
            t.outline_variant.with_alpha(0.45),
        );
        widget::feedback_overlay(
            canvas,
            row_card_rect(rect, true, true),
            radii,
            t,
            scene.rows.get(index),
        );
        if scene.focus_row == Some(index) {
            widget::focus_ring(canvas, card, scene.shape, t);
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
            scene.scale.role(TypeRole::Body),
            t.on_surface,
        );

        // 副标题优先用说明文字，没有说明就退到启动命令，信息不空着。
        let hint = match entry.comment.is_empty() {
            true => entry.exec.as_str(),
            false => entry.comment.as_str(),
        };
        let hint_rect = Rect::new(
            label_rect.x,
            label_rect.bottom() + 2.0,
            label_rect.w,
            18.0,
        );
        text.draw_ellipsized(
            canvas,
            hint,
            hint_rect,
            scene.scale.role(TypeRole::BodySmall),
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
                scene.scale.role(TypeRole::Body),
                t.primary,
            );
        } else {
            text.draw_centered(
                canvas,
                "系统",
                action,
                scene.scale.role(TypeRole::BodySmall),
                t.on_surface_variant,
            );
        }
    }
    canvas.set_clip(Some(previous_clip));
}

/// 壁纸页顶部的内置风格画廊。
///
/// 每格是「缩略图 + 下方名称」：名称不再压在图上，避免深色图与白字打架；
/// 缩略图按 [`layout::TILE_RADIUS`] 裁角，描边用同一份半径，选中项由主色
/// 描边加角标对勾标出。
fn draw_gallery(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(gallery) = scene.layout.gallery else {
        return;
    };
    let Some(label) = layout::gallery_label_rect(&scene.layout) else {
        return;
    };
    let t = scene.tokens;
    let small = scene.scale.role(TypeRole::BodySmall);
    text.draw_ellipsized(
        canvas,
        "内置壁纸",
        label,
        small,
        t.on_surface_variant,
    );
    // 当前壁纸是本地图片时，内置风格一个都不会高亮。这行提示把原因写出来，
    // 否则「列表里没有当前这张」看起来像列表漏项。
    if let Some(path) = scene.wallpaper_file {
        let name = std::path::Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(path);
        let hint = format!("当前使用本地图片 · {name}");
        // 右对齐的提示要给左边的标题让出宽度，窗口窄时两边才不会叠在一起。
        let used = text.measure("内置壁纸", small) + 12.0;
        let hint_rect = Rect::new(
            label.x + used,
            label.y,
            (label.w - used).max(0.0),
            label.h,
        );
        text.draw_right(canvas, &hint, hint_rect, small, t.on_surface_variant);
    }
    for index in 0..gallery.tiles {
        let Some(rect) = layout::tile_rect(&scene.layout, index) else {
            continue;
        };
        let radii = radius_all(widget::radius_rect(rect));
        if let Some(thumb) = scene.thumbs.get(index) {
            canvas.draw_layer(
                thumb,
                rect.x.round() as i32,
                rect.y.round() as i32,
            );
        }
        let active = scene.active_tile == Some(index);
        // 图像占满整格，只叠状态层与「当前项」描边，与看图缩略图同源。
        widget::media_tile(
            canvas,
            rect,
            radii,
            active,
            t,
            scene.tiles.get(index),
        );
        if let (Some(name), Some(caption)) = (
            STYLE_LABELS.get(index),
            layout::tile_caption_rect(&scene.layout, index),
        ) {
            let color = if active {
                t.primary
            } else {
                t.on_surface_variant
            };
            text.draw_centered(canvas, name, caption, small, color);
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
    widget::scrim(canvas, layout.window);

    let geom = layout::picker(layout, picker.entries.len());
    widget::dialog(canvas, geom.panel, t, scene.shape);

    let title = Rect::new(
        geom.panel.x + 16.0,
        geom.panel.y + 8.0,
        (geom.panel.w - 32.0).max(0.0),
        28.0,
    );
    text.draw_ellipsized(
        canvas,
        picker.title,
        title,
        scene.scale.role(TypeRole::Body),
        t.on_surface,
    );
    let crumb =
        Rect::new(title.x + 88.0, title.y, (title.w - 88.0).max(0.0), 28.0);
    text.draw_ellipsized(
        canvas,
        picker.dir,
        crumb,
        scene.scale.role(TypeRole::BodySmall),
        t.on_surface_variant,
    );

    if picker.entries.is_empty() {
        let hint = Rect::new(geom.list.x, geom.list.y, geom.list.w, 40.0);
        text.draw_ellipsized(
            canvas,
            "这个文件夹没有 PNG 图片，点「上级目录」换个位置找",
            hint,
            scene.scale.role(TypeRole::BodySmall),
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
            scene.scale.role(TypeRole::Body),
            t.on_surface,
        );
        let dir_rect =
            Rect::new(name_rect.x, name_rect.bottom(), name_rect.w, 16.0);
        text.draw_ellipsized(
            canvas,
            &entry.dir,
            dir_rect,
            scene.scale.role(TypeRole::BodySmall),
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
    text.draw_centered(
        canvas,
        "取消",
        content,
        scene.scale.role(TypeRole::Body),
        t.primary,
    );

    let up = widget::button_feedback(
        canvas,
        geom.up,
        t,
        scene.shape,
        widget::ButtonVariant::Outlined,
        picker.up,
    );
    text.draw_centered(
        canvas,
        "上级目录",
        up,
        scene.scale.role(TypeRole::Body),
        t.primary,
    );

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
        scene.scale.role(TypeRole::BodySmall),
        t.on_surface_variant,
    );
}

/// 「用户」页：头像卡片 + 只读信息行。
///
/// 头像优先用 `~/.face` / AccountsService 里的图片；没有图片时退到
/// 「色调圆 + 首字母」，与锁屏、应用列表的字母头像同一套配色。
fn draw_user(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(user) = scene.user.as_ref() else {
        return;
    };
    let t = scene.tokens;
    let layout = &scene.layout;
    let geom = layout::user(layout);
    // 卡片与内容区同宽，内部间距全由 `layout::user` 算好，绘制只负责落笔。
    widget::card(canvas, geom.card, t, scene.shape, 1, true, 0.0);

    if let Some(avatar) = user.avatar {
        canvas.draw_layer(
            avatar,
            geom.avatar.x.round() as i32,
            geom.avatar.y.round() as i32,
        );
    } else {
        let (bg, fg) = t.avatar_colors(seed_of(user.user), false);
        canvas.fill_circle(
            geom.avatar.center_x(),
            geom.avatar.center_y(),
            geom.avatar.w * 0.5,
            bg,
        );
        let initial = user
            .name
            .chars()
            .next()
            .map(|ch| ch.to_uppercase().to_string())
            .unwrap_or_default();
        text.draw_centered(
            canvas,
            &initial,
            geom.avatar,
            widget::avatar_initial_size(geom.avatar.w * 0.5),
            fg,
        );
    }
    // 一圈细描边：头像是圆的，没有边线时和卡片底同色容易糊在一起。
    let radius = geom.avatar.w * 0.5;
    canvas.fill_ring(
        geom.avatar.center_x(),
        geom.avatar.center_y(),
        radius - 1.5,
        radius,
        t.outline_variant.with_alpha(0.6),
    );

    text.draw_ellipsized(
        canvas,
        user.name,
        geom.name,
        scene.scale.role(TypeRole::SectionTitle),
        t.on_surface,
    );
    text.draw_ellipsized(
        canvas,
        user.detail,
        geom.detail,
        scene.scale.role(TypeRole::BodySmall),
        t.on_surface_variant,
    );

    // 头像更换与密码修改还没接入，两个动作按钮先按禁用态画：位置与配色
    // 都在，但不会让用户以为现在就能点。
    for (index, rect) in [geom.avatar_button, geom.password_button]
        .into_iter()
        .enumerate()
    {
        let (label, variant, color) = match index {
            0 => (
                "更换头像",
                widget::ButtonVariant::Tonal,
                t.on_primary_container,
            ),
            _ => ("修改密码", widget::ButtonVariant::Outlined, t.primary),
        };
        let state = WidgetState::Disabled;
        let content = widget::button_feedback_state(
            canvas,
            rect,
            state,
            t,
            scene.shape,
            variant,
            Feedback::REST,
        );
        text.draw_centered(
            canvas,
            label,
            content,
            scene.scale.role(TypeRole::Body),
            state.tint(color),
        );
    }

    let info = [
        ("用户名", user.user),
        ("主目录", user.home),
        ("登录 Shell", user.shell),
        ("头像", user.avatar_path),
    ];
    for (index, (label, value)) in info.iter().enumerate() {
        let rect = layout::user_info_row(layout, index);
        if rect.bottom() > layout.content.bottom() {
            break;
        }
        widget::list_row(canvas, rect, WidgetState::Rest, t, scene.shape);
        let label_rect = Rect::new(
            rect.x + 12.0,
            rect.y,
            132.0_f32.min(rect.w * 0.4),
            rect.h,
        );
        text.draw_ellipsized(
            canvas,
            label,
            label_rect,
            scene.scale.role(TypeRole::BodySmall),
            t.on_surface_variant,
        );
        let value_rect = Rect::new(
            label_rect.right() + 8.0,
            rect.y,
            (rect.right() - label_rect.right() - 20.0).max(0.0),
            rect.h,
        );
        text.draw_right(
            canvas,
            value,
            value_rect,
            scene.scale.role(TypeRole::Body),
            t.on_surface,
        );
    }
}

/// 由用户名推一个稳定的头像配色种子：同一个用户每次打开都是同一个色调。
fn seed_of(user: &str) -> usize {
    user.bytes()
        .fold(0usize, |acc, byte| acc.wrapping_add(byte as usize))
}

/// 修改密码对话框：三个描边输入框 + 错误行 + 取消 / 提交。
fn draw_password(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    view: &PasswordView,
) {
    let t = scene.tokens;
    let layout = &scene.layout;
    widget::scrim(canvas, layout.window);

    let geom = layout::password_dialog(layout, view.fields.len());
    widget::dialog(canvas, geom.panel, t, scene.shape);
    text.draw_ellipsized(
        canvas,
        "修改密码",
        geom.title,
        scene.scale.role(TypeRole::SectionTitle),
        t.on_surface,
    );

    for (index, field) in view.fields.iter().enumerate() {
        let Some(rect) = geom.fields.get(index).copied() else {
            continue;
        };
        let state = if field.focused {
            WidgetState::Focus
        } else {
            WidgetState::Rest
        };
        let laid = widget::text_field_layout(
            canvas,
            rect,
            state,
            t,
            scene.shape,
            widget::TextFieldVariant::Outlined,
            field.focused,
            true,
        );
        // 浮起标签压在描边上，先擦掉缺口再写字，描边才不会从字里穿过去。
        let label_w =
            text.measure(field.label, scene.scale.role(TypeRole::BodySmall));
        widget::text_field_notch(canvas, &laid, label_w, t.surface_container);
        let label_color = if field.focused {
            t.primary
        } else {
            t.on_surface_variant
        };
        text.draw_ellipsized(
            canvas,
            field.label,
            laid.label,
            scene.scale.role(TypeRole::BodySmall),
            label_color,
        );
        let baseline = laid.content.y
            + (laid.content.h + text.ascent(scene.scale.role(TypeRole::Body))
                - text.descent(scene.scale.role(TypeRole::Body)))
                * 0.5;
        let used = text.draw(
            canvas,
            &field.value,
            laid.content.x,
            baseline,
            scene.scale.role(TypeRole::Body),
            t.on_surface,
        );
        if field.focused {
            // 光标停在已输入内容的末尾，空值时贴左端，和真实输入框一致。
            let x =
                (laid.content.x + used + 1.0).min(laid.content.right() - 1.5);
            canvas.fill_rect(
                Rect::new(
                    x,
                    laid.content.y + 10.0,
                    1.5,
                    (laid.content.h - 20.0).max(0.0),
                ),
                t.primary,
            );
        }
    }

    if let Some(error) = &view.error {
        text.draw_ellipsized(
            canvas,
            error,
            geom.error,
            scene.scale.role(TypeRole::BodySmall),
            t.error,
        );
    }

    let cancel = widget::button_feedback(
        canvas,
        geom.cancel,
        t,
        scene.shape,
        widget::ButtonVariant::Outlined,
        view.actions.get(0),
    );
    text.draw_centered(
        canvas,
        "取消",
        cancel,
        scene.scale.role(TypeRole::Body),
        t.primary,
    );

    let submit_state = if view.busy {
        WidgetState::Disabled
    } else {
        WidgetState::Rest
    };
    let submit = widget::button_feedback_state(
        canvas,
        geom.submit,
        submit_state,
        t,
        scene.shape,
        widget::ButtonVariant::Filled,
        view.actions.get(1),
    );
    let submit_color = widget::button_content_color(
        t,
        widget::ButtonVariant::Filled,
        submit_state,
    );
    text.draw_centered(
        canvas,
        if view.busy {
            "提交中…"
        } else {
            "确认修改"
        },
        submit,
        scene.scale.role(TypeRole::Body),
        submit_color,
    );
}

/// 「用户」页两个动作按钮的命中结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UserHit {
    pub avatar: bool,
    pub password: bool,
}

pub fn user_hit(layout: &Layout, x: f32, y: f32) -> UserHit {
    if !layout.content.contains(x, y) {
        return UserHit::default();
    }
    let geom = layout::user(layout);
    UserHit {
        avatar: geom.avatar_button.contains(x, y),
        password: geom.password_button.contains(x, y),
    }
}

/// 修改密码对话框内的命中结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PasswordHit {
    /// 点击是否落在面板上（落在面板外也要吞掉，避免穿透到后面的行）。
    pub inside: bool,
    pub cancel: bool,
    pub submit: bool,
    pub field: Option<usize>,
}

pub fn password_hit(
    layout: &Layout,
    fields: usize,
    x: f32,
    y: f32,
) -> PasswordHit {
    let geom = layout::password_dialog(layout, fields);
    if !geom.panel.contains(x, y) {
        return PasswordHit::default();
    }
    let mut hit = PasswordHit {
        inside: true,
        ..PasswordHit::default()
    };
    if geom.cancel.contains(x, y) {
        hit.cancel = true;
        return hit;
    }
    if geom.submit.contains(x, y) {
        hit.submit = true;
        return hit;
    }
    hit.field = geom.fields.iter().position(|rect| rect.contains(x, y));
    hit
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
///
/// 展开是抽屉式的：面板从控件那一侧滑出来，而不是原地突然出现。向下展开时
/// 整块从控件下沿往下拉，向上展开时从控件上沿往上推；行程就是面板高度，
/// 中途被面板自身矩形裁掉，看到的就是抽屉被拉开的过程。
fn draw_menu(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    menu: MenuView,
) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let geom = menu_geom(layout, menu.row, scene.scroll, menu.entries.len());
    let progress = menu.progress.clamp(0.0, 1.0);
    let shift = menu_shift(layout, &geom, menu.row, scene.scroll, progress);
    let previous_clip = canvas.clip();
    canvas.set_clip(Some(previous_clip.intersect(geom.panel)));
    let panel = Rect::new(
        geom.panel.x,
        geom.panel.y + shift,
        geom.panel.w,
        geom.panel.h,
    );
    // 与文件管理器的右键菜单共用同一层浮层底板，层级与投影一致。
    widget::menu_surface(canvas, panel, t, scene.shape);

    for (index, rect) in geom.rows.iter().enumerate() {
        let Some(label) = menu.entries.get(index) else {
            continue;
        };
        let row_rect = Rect::new(rect.x, rect.y + shift, rect.w, rect.h);
        let selected = index == menu.selected;
        if selected {
            // 选中行与侧栏、列表共用同一份选中态实现。
            widget::selected_row(canvas, row_rect, t, scene.shape);
        }
        widget::list_row_feedback(
            canvas,
            row_rect,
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
                Rect::new(rect.x + 9.0, row_rect.center_y() - 8.0, 16.0, 16.0);
            icon::check(canvas, check, color);
        }
        let label_rect = Rect::new(
            rect.x + 33.0,
            row_rect.y,
            (rect.right() - rect.x - 41.0).max(0.0),
            row_rect.h,
        );
        text.draw_ellipsized(
            canvas,
            label,
            label_rect,
            scene.scale.role(TypeRole::Body),
            color,
        );
    }
    canvas.set_clip(Some(previous_clip));
}

/// 抽屉的当前位移：`progress` 为 `1` 时是 `0`（整块就位）。
///
/// 面板落在控件下方就向下拉开，落在上方就向上推；行程取面板高度，
/// 收起时整块刚好退到面板矩形之外，被裁得一个像素都不剩。
fn menu_shift(
    layout: &Layout,
    geom: &layout::MenuGeom,
    row: usize,
    scroll: f32,
    progress: f32,
) -> f32 {
    let anchor = layout::control_rect(layout::row_rect(layout, row, scroll));
    let travel = geom.panel.h.max(0.0);
    let sign = if geom.panel.y >= anchor.y { -1.0 } else { 1.0 };
    sign * (1.0 - progress) * travel
}

/// `index` 是行下标：开关的进度与菜单的展开态都按它取，调用方不用自己算。
#[allow(clippy::too_many_arguments)]
fn draw_control(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    kind: Kind,
    value: &Value,
    rect: Rect,
    index: usize,
    feedback: Feedback,
    scene: &Scene,
) {
    let t = scene.tokens;
    let switch_t = scene.switches.get(index).copied().unwrap_or(0.0);
    let open = scene.menu.is_some_and(|menu| menu.row == index);
    match (kind, value) {
        (Kind::Toggle | Kind::Switch { .. }, Value::Bool(_)) => {
            // 开关轨道尺寸取自统一原语：全桌面只有这一档大小，比 M3 的 52×32
            // 更扁一些，行高够时就是原尺寸，不够时按高度等比缩。
            let switch_rect = widget::switch_track(rect);
            // 滑块位置取平滑进度而不是 0/1 的硬值，拨动开关时是滑过去而不是跳过去。
            widget::switch(canvas, switch_rect, switch_t, WidgetState::Rest, t);
            let radii = radius_all(widget::switch_radius(switch_rect.h));
            widget::feedback_overlay(canvas, switch_rect, radii, t, feedback);
        }
        (Kind::Int { .. } | Kind::Float { .. }, Value::Number(_)) => {
            // 滑块只画轨道与拇指：不再叠整条轨道的悬停层，否则指针移上去会
            // 出现一块比拇指还高的底色。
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
            // 触发键与弹出的菜单同源：展开时同色连成一体，收起时是表面色胶囊。
            let content = widget::menu_button(
                canvas,
                chip_rect,
                open,
                t,
                scene.shape,
                feedback,
            );
            let label = value.text(kind);
            let label_rect = Rect::new(
                content.x,
                content.y,
                (content.w - 24.0).max(0.0),
                content.h,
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
                scene.scale.role(TypeRole::Body),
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
        (Kind::Key, _) => {
            // 键位框和侧栏搜索框是同一档输入框：满控件高，圆角同样由
            // [`widget::radius`] 按控件自身宽高算出。高度贴着控件区（40）而不是
            // 自缩到 32，曲率才会和 44 高的搜索框看起来一致，而不是读成一颗胶囊。
            let chip_rect =
                Rect::new(rect.x, rect.center_y() - 20.0, rect.w, 40.0);
            let radii = radius_all(widget::radius(chip_rect.w, chip_rect.h));
            let capturing = scene.capture == Some(index);
            let content = if capturing {
                canvas.fill_rounded_rect(chip_rect, radii, t.primary_container);
                chip_rect.shrink(2.0)
            } else {
                widget::keycap(canvas, chip_rect, t, scene.shape)
            };
            widget::feedback_overlay(canvas, chip_rect, radii, t, feedback);
            let bind = value.text(kind);
            let (label, color) = if capturing {
                ("按下新组合键…".to_string(), t.on_primary_container)
            } else if bind.trim().is_empty() {
                ("未绑定".to_string(), t.on_surface_variant)
            } else {
                (bind, t.on_surface)
            };
            // 键位整体居中：这块是「一枚键位」的视觉隐喻，
            // 左对齐会读成下拉框的选项文字。
            let width = text
                .measure(&label, scene.scale.role(TypeRole::Body))
                .min(content.w);
            let label_rect = Rect::new(
                content.center_x() - width * 0.5,
                content.y,
                width,
                content.h,
            );
            text.draw_ellipsized(
                canvas,
                &label,
                label_rect,
                scene.scale.role(TypeRole::Body),
                color,
            );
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
            let radii =
                radius_all(widget::radius(button_rect.w, button_rect.h));
            widget::feedback_overlay(canvas, button_rect, radii, t, feedback);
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
                scene.scale.role(TypeRole::Body),
                t.on_primary_container,
            );
        }
        _ => {}
    }
}

/// 命中结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hit {
    /// 命中的页面下标（导航项过滤后仍以 `PAGES` 为准）。
    pub page: Option<usize>,
    /// 命中的导航槽位，悬停 / 按下反馈按它索引。
    pub nav: Option<usize>,
    /// 命中的一级分组：点它就是展开 / 收起这一组。
    pub nav_group: Option<usize>,
    pub row: Option<usize>,
    /// 是否落在控件区（滑块需要按 x 位置取值）。
    pub control: bool,
    /// 是否落在壁纸画廊的某个磁贴。
    pub tile: Option<usize>,
    /// 是否落在页头关闭按钮。
    pub close: bool,
    /// 是否落在侧栏头像行 / 搜索框。
    pub avatar: bool,
    pub search: bool,
}

pub fn hit(
    layout: &Layout,
    nav: &[NavEntry],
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
    // 侧栏只在自身矩形内接受点击；窗口过窄侧栏不参与布局时自然不响应。
    if layout.sidebar.w > 0.0 && layout.sidebar.contains(x, y) {
        // 头像行在搜索框之上，先判它再判搜索框。
        if layout.profile.contains(x, y) {
            hit.avatar = true;
            return hit;
        }
        if layout.search.contains(x, y) {
            hit.search = true;
            return hit;
        }
        if layout::nav_view(layout).contains(x, y) {
            let geom = layout::nav_geom(layout, nav, nav_scroll);
            for (row, rect) in geom.rows.iter().enumerate() {
                if rect.contains(x, y) {
                    hit.nav = Some(row);
                    hit.page = nav.get(row).and_then(|entry| entry.page);
                    if let Some(entry) = nav.get(row) {
                        if entry.page.is_none() {
                            hit.nav_group = Some(entry.group);
                        }
                    }
                    return hit;
                }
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
    progress: f32,
    x: f32,
    y: f32,
) -> MenuHit {
    let geom = menu_geom(layout, row, scroll, entries);
    let progress = progress.clamp(0.0, 1.0);
    let shift = menu_shift(layout, &geom, row, scroll, progress);
    // 命中只认屏幕上真正露出来的那一块：抽屉滑到一半时，还没被拉出来的
    // 选项点不到，拉出来的部分点哪算哪。
    let visible = geom.panel.intersect(Rect::new(
        geom.panel.x,
        geom.panel.y + shift,
        geom.panel.w,
        geom.panel.h,
    ));
    if !visible.contains(x, y) {
        return MenuHit::default();
    }
    MenuHit {
        inside: true,
        entry: geom.rows.iter().position(|rect| {
            let rect = Rect::new(rect.x, rect.y + shift, rect.w, rect.h);
            rect.contains(x, y)
        }),
    }
}

/// 滑块点击位置换算成 0..=1。
pub fn ratio_at(layout: &Layout, row: usize, scroll: f32, x: f32) -> f32 {
    let rect = layout::row_rect(layout, row, scroll);
    let track = layout::slider_track(layout::control_rect(rect));
    // 换算范围要和绘制时的拇指活动范围一致：轨道两端各让出一个拇指半径，
    // 否则拖到端点时拇指还差一截才到位。
    hit::hit_slider_value(track, x)
}
