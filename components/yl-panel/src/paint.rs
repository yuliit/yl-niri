//! 面板绘制。
//!
//! 七个视图共用一个实心表面底板，各自在内部画内容：启动器、开始菜单与剪贴板画
//! 搜索框与结果行，日历画月网格，快捷设置画磁贴，音量视图画两条滑块，网络视图画
//! 网卡与地址。启动器的命中高亮按字符位置分段着色，因此需要逐段调用文本
//! 引擎而不是整行一次性绘制。

use yl_core::civil::YearMonth;
use yl_core::generated::BarFile;
use yl_ui::field::Field;
use yl_ui::geom::Rect;
use yl_ui::{
    hit, icon, radius_all, widget, Canvas, Color, DrawerTransition,
    FeedbackSet, Frame, Material, Shape, TextEngine, Tokens, TypeRole,
    TypeScale, WidgetState,
};

use crate::desktop::AppEntry;
use crate::layout;
use crate::net::Interface;
use crate::quick::{Action, Quick};
use crate::view::{
    AudioState, IpMode, NetEdit, NetField, NetStage, Panel, View, WifiEdit,
};

/// 画一帧面板。
///
/// `rows` / `tiles` 是结果行与快捷磁贴的反馈进度，按下标对应位置；
/// `tile_active` 是磁贴的启用进度（0 描边卡片、1 主色实心）。几个进度集都为空
/// 时绘制结果与静止态一致。
///
/// `drawer` 只决定整块内容怎么落到表面里：抽屉的位移由它给出，几何本身
/// 一个像素都不改，因此动画期间的命中测试照旧成立。
///
/// 返回这一帧输入框光标的位置；没有输入框在编辑时为 `None`。主循环把它交给
/// 输入法，候选窗就贴着正在拼写的字弹出来。
#[allow(clippy::too_many_arguments)]
pub fn draw(
    frame: &mut Frame,
    bar: &BarFile,
    panel: &Panel,
    entries: &[AppEntry],
    quick: &Quick,
    rows: &FeedbackSet,
    tiles: &FeedbackSet,
    tile_active: &[f32],
    notice: Option<&str>,
    drawer: &DrawerTransition,
) -> Option<Rect> {
    // 行程取整个表面高度：收起时内容刚好整体退到表面上边界之外，被表面
    // 自然裁掉，一个像素都不剩。不能用内容高度，否则阴影那圈还会露在外面。
    let travel = layout::height(panel) as f32;
    let offset = (0.0, drawer.offset(travel));
    let mut cursor = None;
    frame.drawer(offset, |canvas, text, tokens| {
        draw_content(
            canvas,
            text,
            tokens,
            bar,
            panel,
            entries,
            quick,
            rows,
            tiles,
            tile_active,
            notice,
            &mut cursor,
        )
    });
    // 抽屉滑动期间内容整体位移，光标要跟着走，否则候选窗会脱开正在拼写的字。
    cursor.map(|rect| Rect::new(rect.x, rect.y + offset.1, rect.w, rect.h))
}

/// 面板内容本体：画进给定的画布，坐标一律按终态算。
#[allow(clippy::too_many_arguments)]
fn draw_content(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    bar: &BarFile,
    panel: &Panel,
    entries: &[AppEntry],
    quick: &Quick,
    rows: &FeedbackSet,
    tiles: &FeedbackSet,
    tile_active: &[f32],
    notice: Option<&str>,
    cursor: &mut Option<Rect>,
) {
    canvas.clear(Color::TRANSPARENT);

    let shape = Shape::from_bar(bar.island_radius, bar.chip_radius);
    let scale = TypeScale::from_base(bar.font_size);

    let bounds = Rect::new(
        layout::SHADOW,
        layout::SHADOW_TOP,
        layout::WIDTH as f32,
        (layout::height(panel) as f32) - layout::SHADOW_TOP - layout::SHADOW,
    );
    // 面板底板比栏厚一档：颜色与透明度都由材质层给出，与状态栏同源，
    // 于是面板看起来是栏的加厚版本，而不是另一套 UI。
    widget::floating(
        canvas,
        bounds,
        widget::radius(bounds.w, bounds.h),
        tokens,
        3,
        Material::from_bar(bar).drawer(tokens),
    );

    match panel.view {
        View::Launcher => draw_launcher(
            canvas, text, tokens, shape, scale, panel, entries, rows, cursor,
        ),
        View::Calendar => {
            draw_calendar(canvas, text, tokens, shape, scale, panel, rows)
        }
        View::Quick => match (panel.power_menu, panel.wall_menu) {
            (true, _) => {
                draw_power(canvas, text, tokens, shape, scale, rows, notice)
            }
            (_, true) => draw_wall(
                canvas,
                text,
                tokens,
                shape,
                scale,
                rows,
                notice,
                &quick.wallpaper,
            ),
            _ => draw_quick(
                canvas,
                text,
                tokens,
                shape,
                scale,
                quick,
                tiles,
                tile_active,
                notice,
            ),
        },
        View::Clipboard => draw_clipboard(
            canvas, text, tokens, shape, scale, panel, rows, cursor,
        ),
        View::Audio => draw_audio(
            canvas,
            text,
            tokens,
            shape,
            scale,
            &panel.audio,
            panel.audio_loading,
            rows,
            notice,
        ),
        View::Network => draw_network(
            canvas, text, tokens, shape, scale, panel, rows, notice,
        ),
        View::Start => draw_start(
            canvas, text, tokens, shape, scale, panel, entries, rows, tiles,
            cursor,
        ),
    }
}

// ---------------------------------------------------------------- 启动器

#[allow(clippy::too_many_arguments)]
fn draw_launcher(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    panel: &Panel,
    entries: &[AppEntry],
    rows: &FeedbackSet,
    cursor: &mut Option<Rect>,
) {
    *cursor = Some(draw_search(
        canvas,
        text,
        tokens,
        shape,
        scale,
        layout::search_rect(),
        &panel.launcher.query,
        "",
        panel.caret_on,
    ));

    let row_rects =
        layout::result_rows(panel.hits.len(), panel.launcher.scroll);
    if row_rects.is_empty() {
        // 空查询现在也会铺全部应用，走到这里只剩两种情况：一个应用都没装，
        // 或者查询没有命中。前者不该说「换个关键词」，那是误导。
        let (title, hint) = match entries.is_empty() {
            true => ("没有可用的应用", "检查 /usr/share/applications"),
            false => ("没有匹配的应用", "换个关键词再试试"),
        };
        draw_empty(canvas, text, tokens, shape, scale, title, hint);
    }
    // 条数超出可见行时右侧会出现滚动条，行底色和文字都要让出那一条。
    let gutter = layout::scroll_gutter(panel.hits.len());
    // 滚轮停在两行之间时，首尾两行会露到列表区外面，按列表区裁掉。
    canvas.set_clip(Some(layout::empty_area()));
    for (position, row) in row_rects.iter().enumerate() {
        // 可见行号 + 窗口起点 = 完整结果集里的下标；两者混用会让键盘选到
        // 窗口外的条目时画面毫无反应。
        let index = panel.launcher.offset() + position;
        let Some(hit) = panel.hits.get(index) else {
            break;
        };
        let entry = &entries[hit.index];
        let selected = index == panel.launcher.selected;
        let row = row_clear_of_scroll(*row, gutter);
        // 行内边距由控件层给出，和搜索框、按钮共用同一套规范
        let content = match selected {
            true => widget::selected_row(canvas, row, tokens, &shape),
            false => widget::list_row_feedback(
                canvas,
                row,
                tokens,
                &shape,
                rows.get(position),
            ),
        };
        draw_row(
            canvas, text, tokens, shape, scale, content, entry, hit, selected,
        );
    }
    canvas.set_clip(None);
    draw_list_scroll(canvas, tokens, panel.hits.len(), panel.launcher.scroll);

    // 空查询也铺着全部应用，所以提示始终是「怎么选、怎么开」；只有一条结果
    // 都没有时才换成「先输入」，否则会让人以为回车坏了。
    let hints: &[(&str, &str)] = match panel.hits.is_empty() {
        true => &[("输入", "搜索应用"), ("Esc", "关闭")],
        false => &[("↑↓", "选择"), ("Enter", "打开"), ("Esc", "关闭")],
    };
    // 一条结果都没有时没有东西可数，右下角留白比「共 0 项」更像话。
    let trailing = match panel.hits.is_empty() {
        true => String::new(),
        false => format!("共 {} 项", panel.hits.len()),
    };
    draw_footer(canvas, text, tokens, shape, scale, hints, &trailing);
}

/// 底部提示条：快捷键画成键帽，右侧放条目计数。
///
/// 原来是一行 11px 的小字，和列表里的正文糊在一起；拆成「键帽 + 说明」之后，
/// 一眼就能看出这里是操作提示而不是内容。
fn draw_footer(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    hints: &[(&str, &str)],
    trailing: &str,
) {
    let footer = layout::footer_rect();
    let key_h = 22.0_f32.min(footer.h - 8.0);
    let size = scale.role(TypeRole::Caption);
    let mut pen = footer.x + 2.0;

    for (key, label) in hints {
        let key_w = text.measure(key, size) + size * 1.3;
        let key_rect =
            Rect::new(pen, footer.center_y() - key_h * 0.5, key_w, key_h);
        let inner = widget::keycap(canvas, key_rect, tokens, &shape);
        text.draw_centered(canvas, key, inner, size, tokens.on_surface_variant);
        pen = key_rect.right() + 6.0;

        let label_w = text.measure(label, size);
        let label_rect = Rect::new(pen, footer.y, label_w, footer.h);
        text.draw_ellipsized(
            canvas,
            label,
            label_rect,
            size,
            tokens.on_surface_variant.with_alpha(0.75),
        );
        pen = label_rect.right() + 14.0;
    }

    let trailing_w = text.measure(trailing, size);
    let trailing_rect = Rect::new(
        (footer.right() - trailing_w).max(pen),
        footer.y,
        trailing_w.min(footer.right() - pen),
        footer.h,
    );
    text.draw_ellipsized(
        canvas,
        trailing,
        trailing_rect,
        size,
        tokens.on_surface_variant.with_alpha(0.6),
    );
}

/// 把一行让出右侧滚动条的位置；`gutter` 为 0 时原样返回。
fn row_clear_of_scroll(row: Rect, gutter: f32) -> Rect {
    match gutter > 0.0 {
        true => Rect::new(row.x, row.y, (row.w - gutter).max(0.0), row.h),
        false => row,
    }
}

/// 列表右侧的滚动指示：条数超出可见行时画一根轨道加一个滑块。
///
/// 没有它，方向键选到窗口外的条目时画面会「原地不动」，看着像键盘失灵；
/// 有了滑块，用户能看出列表在滚动、还剩多少条。
fn draw_list_scroll(
    canvas: &mut Canvas,
    tokens: &Tokens,
    total: usize,
    offset: f32,
) {
    draw_scroll_bar(
        canvas,
        tokens,
        total,
        offset,
        layout::empty_area(),
        layout::VISIBLE_ROWS,
    );
}

/// 通用滚动条：轨道与滑块按传入的行区与可见行数算。
///
/// 行区必须由调用方给：启动器的列表区和 WiFi 列表的行区不在同一块位置、
/// 高度也不同，共用一个写死的几何会让滑块飘到别的视图上。
fn draw_scroll_bar(
    canvas: &mut Canvas,
    tokens: &Tokens,
    total: usize,
    offset: f32,
    area: Rect,
    visible: usize,
) {
    if total <= visible {
        return;
    }
    let track_w = layout::SCROLL_W;
    // 贴列表右缘向内让一点：结果行的底色圆角在右端，滑块压在边线上会糊成一片。
    let track = Rect::new(
        area.right() - track_w - layout::SCROLL_PAD,
        area.y + 6.0,
        track_w,
        area.h - 12.0,
    );
    let radius = radius_all(track_w * 0.5);
    canvas.fill_rounded_rect(
        track,
        radius,
        tokens.outline_variant.with_alpha(0.35),
    );

    let thumb_h = (track.h * visible as f32 / total as f32).max(20.0);
    let travel = (track.h - thumb_h).max(0.0);
    let max_offset = (total - visible) as f32;
    let ratio = match max_offset > 0.0 {
        true => (offset.max(0.0) / max_offset).clamp(0.0, 1.0),
        false => 0.0,
    };
    let thumb = Rect::new(track.x, track.y + travel * ratio, track_w, thumb_h);
    canvas.fill_rounded_rect(
        thumb,
        radius,
        tokens.on_surface_variant.with_alpha(0.55),
    );
}

/// 空状态：淡色圆底 + 图标 + 一句说明，避免整块列表空着。
fn draw_empty(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    _shape: Shape,
    scale: TypeScale,
    title: &str,
    hint: &str,
) {
    draw_empty_in(
        canvas,
        text,
        tokens,
        scale,
        layout::empty_area(),
        title,
        hint,
    );
}

/// 在指定区块里画空状态；区块由调用方给，开始菜单的列表区不在启动器位置。
fn draw_empty_in(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    scale: TypeScale,
    area: Rect,
    title: &str,
    hint: &str,
) {
    let title_h = scale.line_height(scale.role(TypeRole::SectionTitle), true);
    let hint_h = scale.line_height(scale.role(TypeRole::Caption), false);
    // 图标 + 标题 + 说明整体在列表区垂直居中，避免图标压在顶部、下面空一大片
    let icon_side = 56.0;
    let group_h = icon_side + 14.0 + title_h + hint_h;
    let top = area.center_y() - group_h * 0.5;

    let icon_area = Rect::new(area.x, top, area.w, icon_side);
    let circle = widget::empty_state(canvas, icon_area, tokens);
    let glyph = circle.shrink(circle.w * 0.30);
    icon::search(canvas, glyph, tokens.on_surface_variant.with_alpha(0.7));

    let title_rect =
        Rect::new(area.x, icon_area.bottom() + 14.0, area.w, title_h);
    text.draw_centered(
        canvas,
        title,
        title_rect,
        scale.role(TypeRole::SectionTitle),
        tokens.on_surface,
    );

    let hint_rect = Rect::new(area.x, title_rect.bottom(), area.w, hint_h);
    text.draw_centered(
        canvas,
        hint,
        hint_rect,
        scale.role(TypeRole::Caption),
        tokens.on_surface_variant.with_alpha(0.8),
    );
}

/// 搜索框：胶囊底 + 放大镜 + 查询文本 + 光标。
///
/// 启动器不画占位文案：框里常驻一个光标已经足够说明「这里能输入」。开始菜单
/// 不一样——它是从「看看装了些什么」开始的，空框里必须写明这里能搜，否则
/// 用户只会当成一块标题栏。
///
/// 正文、预编辑与光标都由 [`Field`] 画，这里只摆位置；返回光标矩形，输入法
/// 拿它定位候选窗，主循环再转给合成器。
#[allow(clippy::too_many_arguments)]
fn draw_search(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    _shape: Shape,
    scale: TypeScale,
    rect: Rect,
    field: &Field,
    placeholder: &str,
    caret_on: bool,
) -> Rect {
    // 搜索框是面板里唯一的主操作，走 M3 search bar 的填充容器，靠色调差
    // 浮在面板之上，聚焦时叠一层主色状态层。圆角固定走控件层的统一圆角，
    // 与设置、文件管理器的搜索框同一档，整桌面的输入框才是一套。
    let outer = widget::search_field(canvas, rect, tokens, true);

    // 放大镜固定贴左边，文字从图标右侧起排
    let glyph = Rect::new(outer.x + 2.0, rect.center_y() - 11.0, 22.0, 22.0);
    icon::search(canvas, glyph, tokens.on_surface_variant.with_alpha(0.8));
    let text_x = glyph.right() + 12.0;
    let inner =
        Rect::new(text_x, outer.y, (outer.right() - text_x).max(0.0), outer.h);
    // 输入框内容与文件管理器、设置页的搜索框同属一个角色：正文一档。
    let size = scale.role(TypeRole::Body);

    // 占位文案排在光标之后：两者叠在一起时，先画字再画光标，光标压住
    // 首字的一角会显得脏。空框的光标固定在起点，提示语从这里往右让一点。
    // 拼写期间不算空框：预编辑串正排在光标处，占位文案再画一遍就会和拼音
    // 糊在一起。
    let caret = field.caret_rect(text, inner, size);
    if field.is_empty() && !field.composing() && !placeholder.is_empty() {
        let x = caret.x + 4.0;
        text.draw_ellipsized(
            canvas,
            placeholder,
            Rect::new(x, inner.y, (inner.right() - x).max(0.0), inner.h),
            size,
            tokens.on_surface_variant.with_alpha(0.55),
        );
    }

    field.draw(canvas, text, inner, size, tokens, caret_on)
}

/// 剪贴板视图：搜索框 + 历史条目列表 + 底部提示。
///
/// 条目可能多行，这里只取首行并标记还有后续内容，保证每行高度固定。
#[allow(clippy::too_many_arguments)]
fn draw_clipboard(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    panel: &Panel,
    rows: &FeedbackSet,
    cursor: &mut Option<Rect>,
) {
    let clipboard = &panel.clipboard;
    *cursor = Some(draw_search(
        canvas,
        text,
        tokens,
        shape,
        scale,
        layout::search_rect(),
        &clipboard.query,
        "",
        panel.caret_on,
    ));

    let row_rects =
        layout::result_rows(clipboard.hits.len(), clipboard.offset as f32);
    if row_rects.is_empty() {
        let (title, hint) = match &clipboard.error {
            Some(error) => ("剪贴板不可用", error.as_str()),
            None => ("剪贴板历史为空", "复制一段文字后会自动出现在这里"),
        };
        draw_empty(canvas, text, tokens, shape, scale, title, hint);
    }
    for (position, row) in row_rects.iter().enumerate() {
        let visible = clipboard.offset + position;
        let Some(index) = clipboard.hits.get(visible).copied() else {
            break;
        };
        let Some(entry) = clipboard.entries.get(index) else {
            continue;
        };
        let selected = visible == clipboard.selected;
        let color = match selected {
            true => tokens.on_primary_container,
            false => tokens.on_surface,
        };
        let row = row_clear_of_scroll(
            *row,
            layout::scroll_gutter(clipboard.hits.len()),
        );
        let inner = match selected {
            true => widget::selected_row(canvas, row, tokens, &shape),
            false => widget::list_row_feedback(
                canvas,
                row,
                tokens,
                &shape,
                rows.get(position),
            ),
        };
        // 每条都是同一种内容，用统一的剪贴板图标代替字母头像，行首更整齐
        let glyph = Rect::new(inner.x, inner.center_y() - 9.0, 18.0, 18.0);
        icon::clipboard(canvas, glyph, color.with_alpha(0.65));
        let text_rect = Rect::new(
            glyph.right() + 10.0,
            inner.y,
            (inner.right() - glyph.right() - 10.0).max(0.0),
            inner.h,
        );
        text.draw_ellipsized(
            canvas,
            &single_line(entry),
            text_rect,
            scale.role(TypeRole::Body),
            color,
        );
    }
    draw_list_scroll(
        canvas,
        tokens,
        clipboard.hits.len(),
        clipboard.offset as f32,
    );

    draw_footer(
        canvas,
        text,
        tokens,
        shape,
        scale,
        &[("↑↓", "选择"), ("Enter", "粘贴"), ("Esc", "关闭")],
        &format!("共 {} 条", clipboard.hits.len()),
    );
}

/// 把多行文本压成单行：取首行，其余用 `↵` 提示。
fn single_line(text: &str) -> String {
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return String::new();
    };
    let mut out = first.to_string();
    if lines.next().is_some() {
        out.push_str(" ↵");
    }
    out
}

/// 单条结果：图标方块 + 名字（命中段高亮）+ 描述。
///
/// `content` 是控件层给出的行内容区（已去掉左右内边距），这里只负责往里排内容。
#[allow(clippy::too_many_arguments)]
fn draw_row(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    content: Rect,
    entry: &AppEntry,
    hit: &crate::view::Hit,
    selected: bool,
) {
    let avatar = layout::row_avatar(content);
    let seed = entry.name.chars().count();
    let avatar_fg =
        widget::avatar(canvas, avatar, tokens, &shape, seed, selected);
    // 套件组件在启动器里也用自己的图标，和状态栏窗口胶囊保持同一套符号；
    // 其它应用没有内置图标，沿用首字母头像。
    let drawn = entry
        .source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(yl_core::icons::builtin)
        .is_some_and(|name| icon::builtin(canvas, avatar, name, avatar_fg));
    if !drawn {
        let initial: String = entry
            .name
            .chars()
            .next()
            .map(|ch| ch.to_uppercase().to_string())
            .unwrap_or_default();
        text.draw_centered(
            canvas,
            &initial,
            avatar,
            scale.role(TypeRole::SectionTitle),
            avatar_fg,
        );
    }

    let text_x = layout::row_text_x(content);
    // 选中行右侧留出箭头位，避免长名字压到指示图标
    let text_w = (content.right() - text_x - 24.0).max(0.0);
    let name_color = match selected {
        true => tokens.on_primary_container,
        false => tokens.on_surface,
    };
    let hit_color = tokens.primary;

    // 名字与描述两行整体垂直居中，只有名字时占满整行
    let name_size = scale.role(TypeRole::Body);
    let name_h = scale.line_height(name_size, true);
    let comment_size = scale.role(TypeRole::Caption);
    let comment_h = scale.line_height(comment_size, false);
    let has_comment = !entry.comment.is_empty();
    let total = match has_comment {
        true => name_h + comment_h,
        false => name_h,
    };
    let top = content.center_y() - total * 0.5;

    let name_rect = Rect::new(text_x, top, text_w, name_h);
    let name_len = entry.name.chars().count();
    let marks: Vec<usize> = hit
        .positions
        .iter()
        .copied()
        .filter(|index| *index < name_len)
        .collect();
    draw_highlighted(
        canvas,
        text,
        &entry.name,
        name_rect,
        name_size,
        name_color,
        hit_color,
        &marks,
    );

    if has_comment {
        let comment_rect = Rect::new(text_x, top + name_h, text_w, comment_h);
        let comment_color = match selected {
            true => tokens.on_primary_container.with_alpha(0.75),
            false => tokens.on_surface_variant,
        };
        text.draw_ellipsized(
            canvas,
            &entry.comment,
            comment_rect,
            comment_size,
            comment_color,
        );
    }

    if selected {
        // 选中行给一个右箭头，暗示「回车就打开」
        let glyph = Rect::new(
            content.right() - 18.0,
            content.center_y() - 9.0,
            18.0,
            18.0,
        );
        icon::chevron_dir(canvas, glyph, (1.0, 0.0), tokens.primary);
    }
}

/// 按命中位置分段着色绘制单行文本。
#[allow(clippy::too_many_arguments)]
fn draw_highlighted(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    content: &str,
    rect: Rect,
    size: f32,
    base: Color,
    highlight: Color,
    marks: &[usize],
) {
    let baseline =
        rect.y + (rect.h + text.ascent(size) - text.descent(size)) * 0.5;
    let mut pen = rect.x;
    let mut run = String::new();
    let mut run_marked = false;

    let flush = |canvas: &mut Canvas,
                 text: &mut TextEngine,
                 run: &mut String,
                 marked: bool,
                 pen: &mut f32| {
        if run.is_empty() {
            return;
        }
        let color = match marked {
            true => highlight,
            false => base,
        };
        *pen += text.draw(canvas, run, *pen, baseline, size, color);
        run.clear();
    };

    for (index, ch) in content.chars().enumerate() {
        let marked = marks.contains(&index);
        if !run.is_empty() && marked != run_marked {
            flush(canvas, text, &mut run, run_marked, &mut pen);
        }
        if pen > rect.right() {
            break;
        }
        run_marked = marked;
        run.push(ch);
    }
    flush(canvas, text, &mut run, run_marked, &mut pen);
}

// ---------------------------------------------------------------- 开始菜单

/// 当前登录用户名，用于开始菜单底栏。
///
/// 用 [`OnceLock`] 缓存：用户名在一个会话里不会变，没必要每帧读一次环境变量。
fn user_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| match std::env::var("USER") {
        Ok(name) if !name.is_empty() => name,
        _ => String::from("用户"),
    })
}

/// Win11 风格开始菜单：搜索框 + 已固定网格 / 搜索结果 / 电源菜单 + 底栏。
///
/// 与启动器的区别在于「先看再搜」：空查询时铺满一屏固定应用，搜索框只作
/// 兜底；启动器则相反，上来就是一块搜索框。两者共用同一块浮层，只是内容
/// 排布不同。
#[allow(clippy::too_many_arguments)]
fn draw_start(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    panel: &Panel,
    entries: &[AppEntry],
    rows: &FeedbackSet,
    tiles: &FeedbackSet,
    cursor: &mut Option<Rect>,
) {
    let start = &panel.start;
    *cursor = Some(draw_search(
        canvas,
        text,
        tokens,
        shape,
        scale,
        layout::start_search_rect(),
        &start.query,
        "搜索应用",
        panel.caret_on,
    ));

    match (start.power_menu, start.searching()) {
        (true, _) => {
            draw_start_head(canvas, text, tokens, scale, "电源选项", "");
            draw_power_rows(
                canvas,
                text,
                tokens,
                shape,
                scale,
                &layout::start_power_rows(),
                rows,
            );
        }
        (_, true) => {
            let trailing = format!("共 {} 项", start.hits.len());
            draw_start_head(canvas, text, tokens, scale, "搜索结果", &trailing);
            draw_start_results(
                canvas, text, tokens, shape, scale, panel, entries, rows,
            );
        }
        _ => {
            let trailing = format!("共 {} 项", panel.pinned.len());
            draw_start_head(canvas, text, tokens, scale, "已固定", &trailing);
            draw_start_grid(
                canvas, text, tokens, shape, scale, panel, entries, tiles,
            );
        }
    }

    // 电源键排在可见行之后：网格视图占槽位 0，搜索视图排在结果行末尾，
    // 电源菜单展开时排在选项行末尾——三者的悬停反馈都不与列表行打架。
    let power_slot = match (start.power_menu, start.searching()) {
        (true, _) => layout::start_power_rows().len(),
        (false, true) => {
            layout::start_rows(start.hits.len(), start.scroll).len()
        }
        (false, false) => 0,
    };
    draw_start_footer(
        canvas,
        text,
        tokens,
        shape,
        scale,
        start.power_menu,
        rows,
        power_slot,
    );
}

/// 分区标题行：左侧标题，右侧计数。
fn draw_start_head(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    scale: TypeScale,
    title: &str,
    trailing: &str,
) {
    let head = layout::start_head_rect();
    let title_h = scale.line_height(scale.role(TypeRole::SectionTitle), true);
    text.draw_ellipsized(
        canvas,
        title,
        Rect::new(head.x + 4.0, head.y, head.w * 0.6, title_h),
        scale.role(TypeRole::SectionTitle),
        tokens.on_surface,
    );
    if trailing.is_empty() {
        return;
    }
    let size = scale.role(TypeRole::Caption);
    let w = text.measure(trailing, size);
    text.draw_ellipsized(
        canvas,
        trailing,
        Rect::new(head.right() - w, head.y, w, head.h),
        size,
        tokens.on_surface_variant.with_alpha(0.6),
    );
}

/// 开始菜单的搜索结果列表。
#[allow(clippy::too_many_arguments)]
fn draw_start_results(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    panel: &Panel,
    entries: &[AppEntry],
    rows: &FeedbackSet,
) {
    let start = &panel.start;
    let area = layout::start_body_rect();
    let row_rects = layout::start_rows(start.hits.len(), start.scroll);
    if row_rects.is_empty() {
        draw_empty_in(
            canvas,
            text,
            tokens,
            scale,
            area,
            "没有匹配的应用",
            "换个关键词再试试",
        );
        return;
    }
    let gutter =
        layout::scroll_gutter_for(start.hits.len(), layout::START_VISIBLE_ROWS);
    canvas.set_clip(Some(area));
    for (position, row) in row_rects.iter().enumerate() {
        let index = start.offset() + position;
        let Some(hit) = start.hits.get(index) else {
            break;
        };
        let Some(entry) = entries.get(hit.index) else {
            continue;
        };
        let selected = index == start.selected;
        let row = row_clear_of_scroll(*row, gutter);
        let content = match selected {
            true => widget::selected_row(canvas, row, tokens, &shape),
            false => widget::list_row_feedback(
                canvas,
                row,
                tokens,
                &shape,
                rows.get(position),
            ),
        };
        draw_row(
            canvas, text, tokens, shape, scale, content, entry, hit, selected,
        );
    }
    canvas.set_clip(None);
    draw_scroll_bar(
        canvas,
        tokens,
        start.hits.len(),
        start.scroll,
        area,
        layout::START_VISIBLE_ROWS,
    );
}

/// 开始菜单的已固定网格。
#[allow(clippy::too_many_arguments)]
fn draw_start_grid(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    panel: &Panel,
    entries: &[AppEntry],
    tiles: &FeedbackSet,
) {
    let start = &panel.start;
    let area = layout::start_body_rect();
    if panel.pinned.is_empty() {
        draw_empty_in(
            canvas,
            text,
            tokens,
            scale,
            area,
            "没有可启动的应用",
            "先装一个应用再回来看看",
        );
        return;
    }
    let first = start.page.max(0.0).floor() as usize;
    let rects = layout::start_tiles(panel.pinned.len(), start.page);
    // 网格单元滚出区块的部分同样要裁掉，半行偏移才看得见「下面是还有内容」
    canvas.set_clip(Some(area));
    for (position, rect) in rects.iter().enumerate() {
        let index = first * layout::START_COLS + position;
        let Some(entry_index) = panel.pinned.get(index).copied() else {
            break;
        };
        let Some(entry) = entries.get(entry_index) else {
            continue;
        };
        draw_start_tile(
            canvas,
            text,
            tokens,
            shape,
            scale,
            *rect,
            entry,
            index == start.selected,
            tiles.get(position),
        );
    }
    canvas.set_clip(None);
}

/// 一个已固定单元：图标在上、名字在下，整体在单元里垂直居中。
#[allow(clippy::too_many_arguments)]
fn draw_start_tile(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    rect: Rect,
    entry: &AppEntry,
    selected: bool,
    feedback: yl_ui::Feedback,
) {
    // 网格单元没有「启用」概念，统一按描边卡片画，选中用焦点环表达：
    // 铺一块主色底会盖住应用图标，也不符合「这里只是候选」的语义。
    let (_, fg) =
        widget::tile_feedback(canvas, rect, 0.0, tokens, &shape, feedback);
    if selected {
        widget::focus_ring(canvas, rect, &shape, tokens);
    }

    let icon_side = 36.0;
    let label_size = scale.role(TypeRole::Caption);
    let label_h = scale.line_height(label_size, false);
    let group_h = icon_side + 6.0 + label_h;
    let top = rect.y + (rect.h - group_h) * 0.5;
    let icon_rect =
        Rect::new(rect.center_x() - icon_side * 0.5, top, icon_side, icon_side);

    let stem = entry
        .source
        .file_stem()
        .and_then(|name| name.to_str())
        .and_then(yl_core::icons::builtin);
    let drawn =
        stem.is_some_and(|name| icon::builtin(canvas, icon_rect, name, fg));
    if !drawn {
        // 没有内置图标的应用走首字母头像，与启动器里的回落完全一致。
        let seed = entry.name.chars().count();
        let avatar_fg =
            widget::avatar(canvas, icon_rect, tokens, &shape, seed, selected);
        let initial: String = entry
            .name
            .chars()
            .next()
            .map(|ch| ch.to_uppercase().to_string())
            .unwrap_or_default();
        text.draw_centered(
            canvas,
            &initial,
            icon_rect,
            scale.role(TypeRole::SectionTitle),
            avatar_fg,
        );
    }

    let label_rect = Rect::new(
        rect.x + 6.0,
        icon_rect.bottom() + 6.0,
        (rect.w - 12.0).max(0.0),
        label_h,
    );
    text.draw_centered(canvas, &entry.name, label_rect, label_size, fg);
}

/// 底栏：左边当前用户，右边电源按钮。
#[allow(clippy::too_many_arguments)]
fn draw_start_footer(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    power_open: bool,
    rows: &FeedbackSet,
    power_slot: usize,
) {
    let footer = layout::start_footer_rect();
    widget::divider(
        canvas,
        Rect::new(footer.x, footer.y, footer.w, 1.0),
        tokens,
    );

    let avatar = layout::start_avatar_rect();
    let name = user_name();
    let seed = name.chars().count();
    let avatar_fg = widget::avatar(canvas, avatar, tokens, &shape, seed, false);
    let initial: String = name
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().to_string())
        .unwrap_or_default();
    text.draw_centered(
        canvas,
        &initial,
        avatar,
        scale.role(TypeRole::SectionTitle),
        avatar_fg,
    );

    let name_x = avatar.right() + 10.0;
    let power = layout::start_power_rect();
    let name_rect = Rect::new(
        name_x,
        footer.y,
        (power.x - 10.0 - name_x).max(0.0),
        footer.h,
    );
    text.draw_ellipsized(
        canvas,
        name,
        name_rect,
        scale.role(TypeRole::SectionTitle),
        tokens.on_surface,
    );

    // 电源按钮：菜单展开时用主色容器标出「已经点开了」，再点一次收起。
    if power_open {
        // 底片是圆角方块，与悬停状态层、其它按钮同一种曲率。
        canvas.fill_rounded_rect(
            power,
            radius_all(widget::icon_layer_radius(power.w.min(power.h))),
            tokens.primary_container,
        );
        icon::power(canvas, power.shrink(7.0), tokens.on_primary_container);
        return;
    }
    let inner = widget::icon_button_feedback(
        canvas,
        power,
        tokens,
        rows.get(power_slot),
    );
    icon::power(canvas, inner, tokens.on_surface_variant);
}

// ---------------------------------------------------------------- 日历

#[allow(clippy::too_many_arguments)]
fn draw_calendar(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    _shape: Shape,
    scale: TypeScale,
    panel: &Panel,
    rows: &FeedbackSet,
) {
    let head = layout::cal_head();
    text.draw_ellipsized(
        canvas,
        &panel.month.title(),
        Rect::new(head.x + 4.0, head.y, head.w - 110.0, head.h),
        scale.role(TypeRole::Display),
        tokens.on_surface,
    );
    let (prev, next) = layout::cal_buttons();
    let radii = radius_all(widget::radius(prev.w, prev.h));
    for (index, (rect, dir)) in [(prev, (-1.0, 0.0)), (next, (1.0, 0.0))]
        .into_iter()
        .enumerate()
    {
        // 翻页按钮和面板里的其它圆角控件同一套形状语言；
        // 悬停 / 按下按反馈进度叠状态层，整块一起亮而不是只亮图标。
        canvas.fill_rounded_rect(rect, radii, tokens.surface_high);
        widget::feedback_overlay_faded(
            canvas,
            rect,
            radii,
            tokens,
            rows.get(index),
            1.0,
        );
        let inner =
            widget::icon_button(canvas, rect, WidgetState::Rest, tokens);
        icon::chevron_dir(canvas, inner, dir, tokens.on_surface_variant);
    }

    for (rect, name) in layout::cal_weekdays() {
        let color = match name {
            "六" | "日" => tokens.on_surface_variant.with_alpha(0.55),
            _ => tokens.on_surface_variant,
        };
        text.draw_centered(
            canvas,
            name,
            rect,
            scale.role(TypeRole::Caption),
            color,
        );
    }

    let today = yl_core::civil::civil_from_days(panel.today);
    let is_current_month = YearMonth::new(today.0, today.1) == panel.month;
    for (rect, day) in layout::cal_cells(panel.month) {
        let is_today = is_current_month && day == today.2;
        // 日期格的高亮圆由控件层按格子短边推出，字号变化时不会错位
        widget::date_cell(canvas, rect, is_today, tokens);
        let color = match is_today {
            true => tokens.on_primary,
            false => tokens.on_surface,
        };
        text.draw_centered(
            canvas,
            &day.to_string(),
            rect,
            scale.role(TypeRole::Body),
            color,
        );
    }
}

// ---------------------------------------------------------------- 快捷设置

/// 音量视图：输出与麦克风各一行，行内是静音按钮 + 滑块 + 百分比。
///
/// 点静音按钮切静音、点滑块轨道直接跳到该位置、滚轮微调，三种操作都在
/// 同一行里完成，不需要再翻二级页面。
#[allow(clippy::too_many_arguments)]
fn draw_audio(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    audio: &AudioState,
    loading: bool,
    rows: &FeedbackSet,
    notice: Option<&str>,
) {
    for (index, rect) in layout::audio_rows().into_iter().enumerate() {
        let device = audio.device(index);
        // 行底板：悬停与按下时铺一层反馈色，和结果行的处理一致。
        widget::list_row_feedback(
            canvas,
            rect,
            tokens,
            &shape,
            rows.get(index),
        );

        let mute = layout::audio_mute(index);
        let icon_color = match device.muted {
            true => tokens.error,
            false => tokens.on_surface,
        };
        match index {
            0 => icon::volume(
                canvas,
                mute,
                device.level(),
                device.muted,
                icon_color,
            ),
            _ => icon::mic(
                canvas,
                mute,
                device.level(),
                device.muted,
                icon_color,
            ),
        }

        let track = layout::audio_track(index);
        let state = match device.available {
            true => WidgetState::Rest,
            false => WidgetState::Disabled,
        };
        widget::slider(canvas, track, device.level(), state, tokens);

        let value = layout::audio_value(index);
        let label = match (device.available, device.muted) {
            (false, _) => String::from("—"),
            (true, true) => String::from("静音"),
            (true, false) => format!("{}%", device.percent),
        };
        let color = match device.available {
            true => tokens.on_surface_variant,
            false => tokens.on_surface_variant.with_alpha(0.5),
        };
        // 右对齐：`9%` 变 `100%` 时只往左长，末尾的 `%` 原地不动。
        text.draw_right(
            canvas,
            &label,
            value,
            scale.role(TypeRole::Body),
            color,
        );
    }

    // 说明行：动作结果优先；刚打开、状态还没采回来时说一声在读，
    // 否则两行「—」会让人以为音频服务没起来。
    let hint = match (loading, notice) {
        (true, _) => "正在读取音频设备…",
        (false, Some(notice)) => notice,
        (false, None) => "点滑块跳转 · 滚轮微调 · 点左侧图标切换静音",
    };
    text.draw_centered(
        canvas,
        hint,
        layout::audio_notice(),
        scale.role(TypeRole::Caption),
        tokens.on_surface_variant.with_alpha(0.7),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_quick(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    quick: &Quick,
    tiles: &FeedbackSet,
    active_t: &[f32],
    notice: Option<&str>,
) {
    let items = quick.tiles();
    for (index, (rect, tile)) in
        layout::tiles().into_iter().zip(items).enumerate()
    {
        let progress = active_t.get(index).copied().unwrap_or(if tile.active {
            1.0
        } else {
            0.0
        });
        // 磁贴的底色与前景色由控件层成对给出，启用进度在 0..1 之间连续过渡
        let (content, fg) = widget::tile_feedback(
            canvas,
            rect,
            progress,
            tokens,
            &shape,
            tiles.get(index),
        );

        // 图标固定左上角，状态值贴右上角，标题压底：三处各有固定锚点，
        // 六块磁贴并排时图标和标题都在同一条基线上，不会随文字长度漂移。
        let glyph = Rect::new(content.x, content.y, 26.0, 26.0);
        tile_icon(canvas, glyph, tile.action, fg.with_alpha(0.85));

        let value_size = scale.role(TypeRole::Caption);
        let value_w = text.measure(&tile.value, value_size);
        let value_rect = Rect::new(
            (content.right() - value_w).max(content.x),
            content.y,
            value_w.min(content.w),
            26.0,
        );
        // 副标题的透明度同样按进度插值，避免主标题在渐变、副标题却已经换色。
        let value_color = tokens
            .on_surface_variant
            .lerp(tokens.on_primary.with_alpha(0.85), progress);
        text.draw_ellipsized(
            canvas,
            &tile.value,
            value_rect,
            value_size,
            value_color,
        );

        let label_size = scale.role(TypeRole::Body);
        let label_h = scale.line_height(label_size, true);
        let label_rect = Rect::new(
            content.x,
            content.bottom() - label_h,
            content.w,
            label_h,
        );
        text.draw_ellipsized(canvas, &tile.label, label_rect, label_size, fg);
    }

    // 说明行：有动作结果就先显示结果，静默时显示磁贴用途。
    let hint = notice.unwrap_or("夜间色温降低蓝光 · 主题在深色与浅色间切换");
    text.draw_centered(
        canvas,
        hint,
        layout::quick_notice(),
        scale.role(TypeRole::Caption),
        tokens.on_surface_variant.with_alpha(0.7),
    );
}

// ---------------------------------------------------------------- 网络

/// 网络视图：每块网卡一行，左侧图标 + 名称与状态，右侧贴当前地址。
///
/// 这一页回答的是「我这台机器的网络现在是什么样」：哪块网卡连着、拿到什么
/// 地址。有线网卡 `Enter` 直接进改地址表单；无线网卡先展开热点列表，选一个
/// 热点连上，连上之后同样可以改地址。所有写入都由 [`crate::net`] 交给
/// NetworkManager 执行，不需要用户自己去终端敲命令。
#[allow(clippy::too_many_arguments)]
fn draw_network(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    panel: &Panel,
    rows: &FeedbackSet,
    notice: Option<&str>,
) {
    match panel.net_stage() {
        NetStage::Address => {
            if let Some(edit) = &panel.net_edit {
                draw_net_form(
                    canvas,
                    text,
                    tokens,
                    shape,
                    scale,
                    edit,
                    panel.net.interfaces.get(edit.iface),
                    panel.caret_on,
                    notice,
                );
            }
            return;
        }
        NetStage::Password => {
            if let Some(edit) = &panel.wifi_edit {
                draw_wifi_form(
                    canvas,
                    text,
                    tokens,
                    shape,
                    scale,
                    edit,
                    panel.caret_on,
                    notice,
                );
            }
            return;
        }
        NetStage::Wifi => {
            draw_wifi_list(
                canvas, text, tokens, shape, scale, panel, rows, notice,
            );
            return;
        }
        NetStage::Interfaces => {}
    }
    let net = &panel.net;
    let rects = layout::net_rows(net.interfaces.len());
    match net.interfaces.first() {
        None => {
            // 空状态：读不到网卡目录，或机器上确实没有网卡。
            let area = rects[0];
            widget::list_row_feedback(
                canvas,
                area,
                tokens,
                &shape,
                rows.get(0),
            );
            let glyph = Rect::new(
                area.x + 16.0,
                area.center_y() - layout::NET_ICON * 0.5,
                layout::NET_ICON,
                layout::NET_ICON,
            );
            icon::network(
                canvas,
                glyph,
                tokens.on_surface_variant.with_alpha(0.6),
            );
            let message = match (panel.net_loading, net.error.as_deref()) {
                (true, _) => "正在读取网络信息…",
                (false, Some(error)) => error,
                (false, None) => "没有检测到网卡",
            };
            let text_x = glyph.right() + 16.0;
            let line_h = scale.line_height(scale.role(TypeRole::Body), false);
            text.draw_ellipsized(
                canvas,
                message,
                Rect::new(
                    text_x,
                    area.center_y() - line_h * 0.5,
                    (area.right() - 16.0 - text_x).max(0.0),
                    line_h,
                ),
                scale.role(TypeRole::Body),
                tokens.on_surface_variant,
            );
        }
        Some(_) => {
            for (index, (rect, iface)) in
                rects.into_iter().zip(&net.interfaces).enumerate()
            {
                widget::list_row_feedback(
                    canvas,
                    rect,
                    tokens,
                    &shape,
                    rows.get(index),
                );

                // 未连接的网卡整行降一档对比度：一眼就能看出哪块在用。
                let icon_color = match iface.up {
                    true => tokens.on_surface,
                    false => tokens.outline,
                };
                let glyph = Rect::new(
                    rect.x + 16.0,
                    rect.center_y() - layout::NET_ICON * 0.5,
                    layout::NET_ICON,
                    layout::NET_ICON,
                );
                match iface.wireless {
                    true => icon::wifi(canvas, glyph, iface.level, icon_color),
                    false => icon::network(canvas, glyph, icon_color),
                }

                let text_x = glyph.right() + 16.0;
                let top = rect.y + 12.0;
                let title_h =
                    scale.line_height(scale.role(TypeRole::Body), true);
                let line_h =
                    scale.line_height(scale.role(TypeRole::Caption), false);

                // 右列先算：左列宽度要给它让位，否则长地址会压到网卡名上。
                let address = iface.primary().unwrap_or("无地址");
                let address_w =
                    text.measure(address, scale.role(TypeRole::Body));
                let right = rect.right() - 16.0;
                let address_rect = Rect::new(
                    (right - address_w).max(rect.center_x()),
                    top,
                    address_w.min(rect.w * 0.5),
                    title_h,
                );
                let address_color = match iface.primary() {
                    Some(_) => tokens.on_surface,
                    None => tokens.on_surface_variant.with_alpha(0.6),
                };
                text.draw_ellipsized(
                    canvas,
                    address,
                    address_rect,
                    scale.role(TypeRole::Body),
                    address_color,
                );

                let left_w = (address_rect.x - text_x - 16.0).max(rect.w * 0.3);
                text.draw_ellipsized(
                    canvas,
                    &iface.name,
                    Rect::new(text_x, top, left_w, title_h),
                    scale.role(TypeRole::Body),
                    tokens.on_surface,
                );

                let state = format!(
                    "{} · {}",
                    match iface.wireless {
                        true => "无线",
                        false => "有线",
                    },
                    match iface.up {
                        true => "已连接",
                        false => "未连接",
                    }
                );
                let state_color = match iface.up {
                    true => tokens.on_surface_variant,
                    false => tokens.on_surface_variant.with_alpha(0.55),
                };
                text.draw_ellipsized(
                    canvas,
                    &state,
                    Rect::new(text_x, top + title_h + 2.0, left_w, line_h),
                    scale.role(TypeRole::Caption),
                    state_color,
                );

                // 副地址（另一族）右对齐，与主地址同一条右缘。
                let Some(secondary) = iface.secondary() else {
                    continue;
                };
                let second_w =
                    text.measure(secondary, scale.role(TypeRole::Caption));
                let second_rect = Rect::new(
                    (right - second_w).max(rect.center_x()),
                    top + title_h + 2.0,
                    second_w.min(rect.w * 0.5),
                    line_h,
                );
                text.draw_ellipsized(
                    canvas,
                    secondary,
                    second_rect,
                    scale.role(TypeRole::Caption),
                    tokens.on_surface_variant.with_alpha(0.7),
                );
            }
        }
    }

    // 说明行：动作结果优先，静默时说明这一页怎么操作。
    let hint = notice.unwrap_or("Enter 连接或改地址 · Tab 切换视图");
    text.draw_centered(
        canvas,
        hint,
        layout::net_notice(net.interfaces.len()),
        scale.role(TypeRole::Caption),
        tokens.on_surface_variant.with_alpha(0.7),
    );
}

/// WiFi 热点列表：一行一个热点，左侧扇形图标就是信号档位。
///
/// 行内不画「锁」图标区分加密与开放：加密方式已经写在副行文字里，再叠一个
/// 小锁会让 16px 级的图形在行首堆成一团。已连接的热点用主色文字直接标出来。
#[allow(clippy::too_many_arguments)]
fn draw_wifi_list(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    panel: &Panel,
    rows: &FeedbackSet,
    notice: Option<&str>,
) {
    let rects = layout::wifi_rows(panel.wifi.len());
    if panel.wifi.is_empty() {
        let area = rects[0];
        widget::list_row_feedback(canvas, area, tokens, &shape, rows.get(0));
        let glyph = Rect::new(
            area.x + 16.0,
            area.center_y() - layout::NET_ICON * 0.5,
            layout::NET_ICON,
            layout::NET_ICON,
        );
        icon::wifi(canvas, glyph, 0, tokens.on_surface_variant.with_alpha(0.6));
        let message = panel.wifi_note.as_deref().unwrap_or("没有扫描到热点");
        let text_x = glyph.right() + 16.0;
        let line_h = scale.line_height(scale.role(TypeRole::Body), false);
        text.draw_ellipsized(
            canvas,
            message,
            Rect::new(
                text_x,
                area.center_y() - line_h * 0.5,
                (area.right() - 16.0 - text_x).max(0.0),
                line_h,
            ),
            scale.role(TypeRole::Body),
            tokens.on_surface_variant,
        );
        text.draw_centered(
            canvas,
            notice.unwrap_or("Esc 返回网卡列表"),
            layout::wifi_notice(panel.wifi.len()),
            scale.role(TypeRole::Caption),
            tokens.on_surface_variant.with_alpha(0.7),
        );
        return;
    }

    let gutter = layout::wifi_scroll_gutter(panel.wifi.len());
    for (position, row) in rects.iter().enumerate() {
        let index = panel.wifi_offset + position;
        let Some(wifi) = panel.wifi.get(index) else {
            break;
        };
        let selected = index == panel.wifi_selected;
        let row = row_clear_of_scroll(*row, gutter);
        let content = match selected {
            true => widget::selected_row(canvas, row, tokens, &shape),
            false => widget::list_row_feedback(
                canvas,
                row,
                tokens,
                &shape,
                rows.get(position),
            ),
        };

        let icon_color = match wifi.connected {
            true => tokens.on_surface,
            false => tokens.on_surface_variant,
        };
        let glyph = Rect::new(
            content.x,
            content.center_y() - layout::NET_ICON * 0.5,
            layout::NET_ICON,
            layout::NET_ICON,
        );
        icon::wifi(canvas, glyph, wifi.level, icon_color);

        let text_x = glyph.right() + 14.0;
        let title_h = scale.line_height(scale.role(TypeRole::Body), true);
        let line_h = scale.line_height(scale.role(TypeRole::Caption), false);
        let text_w = (content.right() - text_x).max(0.0);
        let top = content.center_y() - (title_h + line_h + 2.0) * 0.5;

        text.draw_ellipsized(
            canvas,
            &wifi.ssid,
            Rect::new(text_x, top, text_w, title_h),
            scale.role(TypeRole::Body),
            match wifi.connected {
                true => tokens.primary,
                false => tokens.on_surface,
            },
        );

        let summary_color = match wifi.connected {
            true => tokens.primary.with_alpha(0.85),
            false => tokens.on_surface_variant.with_alpha(0.75),
        };
        text.draw_ellipsized(
            canvas,
            &wifi.summary(),
            Rect::new(text_x, top + title_h + 2.0, text_w, line_h),
            scale.role(TypeRole::Caption),
            summary_color,
        );
    }
    draw_scroll_bar(
        canvas,
        tokens,
        panel.wifi.len(),
        panel.wifi_offset as f32,
        layout::wifi_area(panel.wifi.len()),
        layout::WIFI_MAX_ROWS,
    );

    let hint = notice.unwrap_or("Enter 连接或改地址 · ↑↓ 选择 · Esc 返回");
    text.draw_centered(
        canvas,
        hint,
        layout::wifi_notice(panel.wifi.len()),
        scale.role(TypeRole::Caption),
        tokens.on_surface_variant.with_alpha(0.7),
    );
}

/// WiFi 密码表单：顶部一行显示要连的热点，下面是唯一的密码输入框。
///
/// 密码按字符个数换成圆点，不显示明文：面板是浮在桌面上的，旁边有人一眼
/// 就能看到。输入框样式与改地址表单完全一致，用户不必重新认一遍。
#[allow(clippy::too_many_arguments)]
fn draw_wifi_form(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    edit: &WifiEdit,
    caret_on: bool,
    notice: Option<&str>,
) {
    let head = layout::wifi_form_head();
    let glyph = Rect::new(
        head.x + 4.0,
        head.center_y() - layout::NET_ICON * 0.5,
        layout::NET_ICON,
        layout::NET_ICON,
    );
    icon::wifi(canvas, glyph, 3, tokens.primary);

    let title_h = scale.line_height(scale.role(TypeRole::Body), true);
    let line_h = scale.line_height(scale.role(TypeRole::Caption), false);
    let text_x = glyph.right() + 14.0;
    let text_w = (head.right() - text_x).max(0.0);
    let top = head.center_y() - (title_h + line_h + 2.0) * 0.5;
    text.draw_ellipsized(
        canvas,
        &edit.ssid,
        Rect::new(text_x, top, text_w, title_h),
        scale.role(TypeRole::Body),
        tokens.on_surface,
    );
    text.draw_ellipsized(
        canvas,
        "输入密码后连接",
        Rect::new(text_x, top + title_h + 2.0, text_w, line_h),
        scale.role(TypeRole::Caption),
        tokens.on_surface_variant.with_alpha(0.75),
    );

    let rows = layout::wifi_form_rows();
    let rect = rows[0];
    // 密码行是这一页唯一可编辑的地方，始终处于聚焦态：标签浮起、指示线
    // 换成 2dp 主色，就是 M3 表单里「正在编辑的那一行」的标准形态。
    let field = widget::text_field_layout(
        canvas,
        rect,
        WidgetState::Rest,
        tokens,
        &shape,
        widget::TextFieldVariant::Filled,
        true,
        true,
    );
    text.draw_ellipsized(
        canvas,
        "密码",
        field.label,
        scale.role(TypeRole::Caption),
        tokens.primary,
    );

    let (shown, color) = match edit.password.is_empty() {
        true => (
            String::from("输入 WiFi 密码"),
            tokens.on_surface_variant.with_alpha(0.55),
        ),
        false => (edit.masked(), tokens.on_surface),
    };
    let field_size = scale.role(TypeRole::Body);
    let baseline = field.content.y
        + (field.content.h + text.ascent(field_size)
            - text.descent(field_size))
            * 0.5;
    let used =
        text.draw(canvas, &shown, field.content.x, baseline, field_size, color);
    if caret_on {
        // 空值时占位文案只是提示，光标必须停在起点，不能排到提示语后面。
        let x = match edit.password.is_empty() {
            true => field.content.x,
            false => field.content.x + used,
        };
        let caret = Rect::new(
            x + 1.0,
            field.content.y + 4.0,
            2.0,
            (field.content.h - 8.0).max(2.0),
        );
        canvas.fill_rounded_rect(caret, radius_all(1.0), tokens.primary);
    }

    let (hint, hint_color) = match &edit.error {
        Some(error) => (error.as_str(), tokens.error),
        None => (
            notice.unwrap_or("Enter 连接 · Esc 返回"),
            tokens.on_surface_variant.with_alpha(0.7),
        ),
    };
    text.draw_centered(
        canvas,
        hint,
        layout::wifi_form_notice(),
        scale.role(TypeRole::Caption),
        hint_color,
    );
}

/// IP 设置页：顶部网卡信息卡片、分配方式分段控件、字段行与底部说明。
///
/// 照 Win11「编辑 IP 设置」的三段结构：先确认在改哪块网卡，再选自动还是
/// 手动，最后才是具体的地址与 DNS。选中字段用主色描边 + 淡主色底，光标
/// 跟着文本末尾走，和搜索框是同一套画法。
#[allow(clippy::too_many_arguments)]
fn draw_net_form(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    edit: &NetEdit,
    iface: Option<&Interface>,
    caret_on: bool,
    notice: Option<&str>,
) {
    draw_net_form_head(canvas, text, tokens, shape, scale, iface);
    draw_net_segment(canvas, text, tokens, shape, scale, edit);

    let fields = edit.rows();
    let rows = layout::net_form_rows(edit.mode);
    for (index, rect) in rows.iter().enumerate() {
        // 第 0 行是分配方式，已经画成分段控件了，这里只画文本字段。
        let Some(field) = fields.get(index) else {
            break;
        };
        if *field == NetField::Mode {
            continue;
        }
        let focused = *field == edit.field;
        let value = edit.value(*field);
        // 每行一个标准 M3 填充式文本字段：未聚焦时标签就是占位（和值
        // 同高居中），聚焦或已有内容后标签浮到顶部，值落到下面的输入区。
        let field_layout = widget::text_field_layout(
            canvas,
            *rect,
            WidgetState::Rest,
            tokens,
            &shape,
            widget::TextFieldVariant::Filled,
            focused,
            focused || !value.is_empty(),
        );
        let label_color = match focused {
            true => tokens.primary,
            false => tokens.on_surface_variant.with_alpha(0.8),
        };
        // 静止态标签就是占位，用正文大小；浮起后缩成小字让位给输入区。
        let field_size = scale.role(TypeRole::Body);
        let label_size = match field_layout.floating {
            true => scale.role(TypeRole::Caption),
            false => field_size,
        };
        text.draw_ellipsized(
            canvas,
            field.label(),
            field_layout.label,
            label_size,
            label_color,
        );
        // 静止态标签已经占满输入区，提示语此时不该出现，否则两段字叠一起。
        if !field_layout.floating {
            continue;
        }

        let color = match value.is_empty() {
            true => tokens.on_surface_variant.with_alpha(0.55),
            false => tokens.on_surface,
        };
        let shown = match value.is_empty() {
            true => field.hint(),
            false => value,
        };
        let baseline = field_layout.content.y
            + (field_layout.content.h + text.ascent(field_size)
                - text.descent(field_size))
                * 0.5;
        let used = text.draw(
            canvas,
            shown,
            field_layout.content.x,
            baseline,
            field_size,
            color,
        );

        // 光标只画在当前字段：别的行闪起来会让人以为能同时编辑。空值时
        // 光标停在输入区起点，不跟着提示语往后排。
        if focused && caret_on {
            let x = match value.is_empty() {
                true => field_layout.content.x,
                false => field_layout.content.x + used,
            };
            let caret = Rect::new(
                x + 1.0,
                field_layout.content.y + 4.0,
                2.0,
                (field_layout.content.h - 8.0).max(2.0),
            );
            canvas.fill_rounded_rect(caret, radius_all(1.0), tokens.primary);
        }
    }

    // 说明行：先报错误，再报成功，最后才是操作提示。
    let (hint, color) = match (&edit.error, edit.done) {
        (Some(error), _) => (error.as_str(), tokens.error),
        (None, true) => ("已应用，网络已重新激活", tokens.primary),
        (None, false) => (
            notice.unwrap_or("Enter 应用 · Esc 返回 · ↑↓ 切换行"),
            tokens.on_surface_variant.with_alpha(0.7),
        ),
    };
    text.draw_centered(
        canvas,
        hint,
        layout::net_form_notice(edit.mode),
        scale.role(TypeRole::Caption),
        color,
    );
}

/// 信息卡片：这一页改的是哪块网卡、现在是什么状态、手上是什么地址。
///
/// Win11 的编辑页顶部固定放这么一条，改错网卡是最常见的事故，得让它在
/// 滚动范围之外一直可见。
fn draw_net_form_head(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    _shape: Shape,
    scale: TypeScale,
    iface: Option<&Interface>,
) {
    let rect = layout::net_form_head();
    let radii = radius_all(widget::radius(rect.w, rect.h));
    canvas.fill_rounded_rect(rect, radii, tokens.surface_container);
    canvas.stroke_rounded_rect(
        rect,
        radii,
        1.0,
        tokens.outline.with_alpha(0.35),
    );

    let glyph = Rect::new(
        rect.x + 18.0,
        rect.center_y() - layout::NET_ICON * 0.5,
        layout::NET_ICON,
        layout::NET_ICON,
    );
    match iface {
        Some(iface) => match iface.wireless {
            true => icon::wifi(canvas, glyph, iface.level, tokens.on_surface),
            false => icon::network(canvas, glyph, tokens.on_surface),
        },
        None => icon::network(canvas, glyph, tokens.outline),
    }

    let text_x = glyph.right() + 16.0;
    let title_h = scale.line_height(scale.role(TypeRole::Body), true);
    let line_h = scale.line_height(scale.role(TypeRole::Caption), false);
    let top = rect.center_y() - (title_h + line_h + 2.0) * 0.5;
    let right = rect.right() - 18.0;

    let address = iface.and_then(|iface| iface.primary()).unwrap_or("无地址");
    let address_w = text.measure(address, scale.role(TypeRole::Body));
    let address_rect = Rect::new(
        (right - address_w).max(rect.center_x()),
        top,
        address_w.min(rect.w * 0.5),
        title_h,
    );
    text.draw_ellipsized(
        canvas,
        address,
        address_rect,
        scale.role(TypeRole::Body),
        tokens.on_surface,
    );

    let left_w = (address_rect.x - text_x - 16.0).max(rect.w * 0.3);
    let name = iface.map(|iface| iface.name.as_str()).unwrap_or("未知网卡");
    text.draw_ellipsized(
        canvas,
        name,
        Rect::new(text_x, top, left_w, title_h),
        scale.role(TypeRole::Body),
        tokens.on_surface,
    );

    let state = match iface {
        Some(iface) => format!(
            "{} · {}",
            match iface.wireless {
                true => "无线",
                false => "有线",
            },
            iface.connection.as_deref().unwrap_or("未连接"),
        ),
        None => String::from("连接信息不可用"),
    };
    text.draw_ellipsized(
        canvas,
        &state,
        Rect::new(text_x, top + title_h + 2.0, left_w, line_h),
        scale.role(TypeRole::Caption),
        tokens.on_surface_variant,
    );
}

/// 分配方式分段控件：自动（DHCP）/ 手动，两段等宽、选中段高亮。
///
/// 直接用 M3 的 [`widget::segmented`] 原语：胶囊外框 + 选中段主色容器，
/// 与显示器设置页的分段控件是同一份实现。光标停在「IP 分配」这一行时，
/// 再在外框上描 2dp 主色，作为键盘焦点环。
fn draw_net_segment(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    edit: &NetEdit,
) {
    let seg = layout::net_form_segment();
    let focused = edit.field == NetField::Mode;
    let active = edit.mode_index();
    widget::segmented(canvas, seg, 2, active, tokens, &shape);
    if focused {
        // 焦点环内缩一个线宽，让 2dp 描边完整落在控件内侧。
        canvas.stroke_rounded_rect(
            seg.shrink(1.0),
            radius_all(widget::radius(seg.w, seg.h)),
            2.0,
            tokens.primary,
        );
    }

    for (index, cell) in layout::net_segment_cells().iter().enumerate() {
        let label = match index {
            0 => IpMode::Auto.label(),
            _ => IpMode::Manual.label(),
        };
        let color = match index == active {
            true => tokens.on_primary_container,
            false => tokens.on_surface_variant,
        };
        text.draw_centered(
            canvas,
            label,
            *cell,
            scale.role(TypeRole::Caption),
            color,
        );
    }
}

/// 磁贴图标：动作语义到图元的映射。
///
/// 图标与磁贴标题一一对应，不能由调用方随便挑——同一块「壁纸」磁贴在不同
/// 视图里换成别的图标，用户就得重新认一遍。
fn tile_icon(canvas: &mut Canvas, rect: Rect, action: Action, color: Color) {
    match action {
        Action::ToggleNight => icon::moon(canvas, rect, color),
        Action::WallpaperMenu => icon::image(canvas, rect, color),
        Action::PowerMenu => icon::power(canvas, rect, color),
        Action::ToggleTheme => icon::brightness(canvas, rect, color),
        Action::RefreshClipboard => icon::clipboard(canvas, rect, color),
        Action::RefreshStatus => icon::updates(canvas, rect, color),
    }
}

/// 电源菜单：三行动作，图标在左、名字居中偏左，右侧贴一句后果说明。
///
/// 与磁贴版共用同一块面板，所以只换内容不换外壳；三行都能一眼扫完，
/// 不需要键盘也能点中，符合「关机前不该点错」的谨慎度。
fn draw_power(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    rows: &FeedbackSet,
    notice: Option<&str>,
) {
    draw_power_rows(
        canvas,
        text,
        tokens,
        shape,
        scale,
        &layout::power_rows(),
        rows,
    );

    let hint = notice.unwrap_or("Esc 返回快捷设置 · 点一行执行");
    text.draw_centered(
        canvas,
        hint,
        layout::power_notice(),
        scale.role(TypeRole::Caption),
        tokens.on_surface_variant.with_alpha(0.7),
    );
}

/// 三行电源动作，行矩形由调用方给。
///
/// 快捷设置的电源菜单行高 60，开始菜单的电源菜单把网格区三等分（88），
/// 两处的行都够大，点起来不费劲；抽出来共用一份图标与文案，避免两个入口
/// 对同一个动作给出不同说法。
fn draw_power_rows(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    rects: &[Rect],
    rows: &FeedbackSet,
) {
    for (index, rect) in rects.iter().copied().enumerate() {
        widget::list_row_feedback(
            canvas,
            rect,
            tokens,
            &shape,
            rows.get(index),
        );

        let glyph =
            Rect::new(rect.x + 18.0, rect.center_y() - 12.0, 24.0, 24.0);
        let (icon, label, hint, color) = match index {
            0 => (
                icon::lock as fn(&mut Canvas, Rect, Color),
                "锁屏",
                "保持登录状态",
                tokens.on_surface,
            ),
            1 => (
                icon::refresh as fn(&mut Canvas, Rect, Color),
                "重启",
                "关闭所有程序后重启",
                tokens.on_surface,
            ),
            _ => (
                icon::power as fn(&mut Canvas, Rect, Color),
                "关机",
                "关闭所有程序后断电",
                tokens.error,
            ),
        };
        icon(canvas, glyph, color);

        let label_size = scale.role(TypeRole::Body);
        let label_h = scale.line_height(label_size, true);
        let label_rect = Rect::new(
            glyph.right() + 16.0,
            rect.center_y() - label_h * 0.5,
            rect.w * 0.45,
            label_h,
        );
        text.draw_ellipsized(canvas, label, label_rect, label_size, color);

        let hint_rect = Rect::new(
            label_rect.right(),
            rect.center_y() - label_h * 0.5,
            (rect.right() - label_rect.right() - 18.0).max(0.0),
            label_h,
        );
        text.draw_ellipsized(
            canvas,
            hint,
            hint_rect,
            scale.role(TypeRole::Caption),
            tokens.on_surface_variant.with_alpha(0.6),
        );
    }
}

/// 壁纸菜单：一行一种内置风格，行尾标出当前用的那张。
///
/// 与电源菜单共用外壳，只换内容：风格名居中偏左，右侧贴字面量或「当前」。
/// 字面量必须露出来——配置文件和命令行里写的是它，只显示中文名的话，
/// 用户在 `config.toml` 里就找不到对应项。
#[allow(clippy::too_many_arguments)]
fn draw_wall(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    rows: &FeedbackSet,
    notice: Option<&str>,
    wallpaper: &str,
) {
    let current = wallpaper.strip_prefix("generated:").map(str::trim);
    let styles = yl_core::wallgen::Style::ALL;
    for (index, rect) in layout::wall_rows(styles.len()).into_iter().enumerate()
    {
        widget::list_row_feedback(
            canvas,
            rect,
            tokens,
            &shape,
            rows.get(index),
        );

        let style = styles[index];
        let active = current == Some(style.name());
        let color = match active {
            true => tokens.primary,
            false => tokens.on_surface,
        };
        let label_size = scale.role(TypeRole::Body);
        let label_h = scale.line_height(label_size, true);
        let label_rect = Rect::new(
            rect.x + 20.0,
            rect.center_y() - label_h * 0.5,
            rect.w * 0.50,
            label_h,
        );
        text.draw_ellipsized(
            canvas,
            style.label(),
            label_rect,
            label_size,
            color,
        );

        let (hint, hint_color) = match active {
            true => ("当前", tokens.primary),
            false => (style.name(), tokens.on_surface_variant.with_alpha(0.55)),
        };
        let hint_rect = Rect::new(
            label_rect.right(),
            rect.center_y() - label_h * 0.5,
            (rect.right() - label_rect.right() - 20.0).max(0.0),
            label_h,
        );
        text.draw_ellipsized(
            canvas,
            hint,
            hint_rect,
            scale.role(TypeRole::Caption),
            hint_color,
        );
    }

    let hint = notice.unwrap_or("点一行切换壁纸 · Esc 返回快捷设置");
    text.draw_centered(
        canvas,
        hint,
        layout::wall_notice(),
        scale.role(TypeRole::Caption),
        tokens.on_surface_variant.with_alpha(0.7),
    );
}

/// 命中测试：把点击坐标翻译成动作，供 `main` 调用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// 选中了某条结果。
    Row(usize),
    /// 点了日历上一页。
    PrevMonth,
    /// 点了日历下一页。
    NextMonth,
    /// 点了某块磁贴。
    Tile(usize),
    /// 点了电源菜单里的某一行（0 锁屏 / 1 重启 / 2 关机）。
    Power(usize),
    /// 点了壁纸菜单里的某一行（下标即 `wallgen::Style::ALL` 的下标）。
    Wall(usize),
    /// 点了开始菜单网格里的某一格（可见格序号，不是固定区下标）。
    StartTile(usize),
    /// 点了开始菜单搜索结果里的某一行（可见行号）。
    StartRow(usize),
    /// 点了开始菜单底栏的电源按钮。
    StartPower,
    /// 点了开始菜单电源菜单里的某一行（0 锁屏 / 1 重启 / 2 关机）。
    StartPowerRow(usize),
    /// 点了音量行左侧的静音按钮。
    Mute(usize),
    /// 点在面板内但没有命中任何可交互元素。
    Blank,
}

/// 判断点击落在哪里。
///
/// 判定走控件层的圆角命中：矩形四角是透明的，用纯矩形判定会出现
/// 「点在透明角上也触发」的误触，和绘制形状对不上。
pub fn hit_test(panel: &Panel, _shape: Shape, x: f32, y: f32) -> Click {
    let inside =
        |rect: Rect, radius: f32| hit::hit_rounded_rect(rect, radius, x, y);

    match panel.view {
        View::Launcher => {
            let area = layout::empty_area();
            let rows =
                layout::result_rows(panel.hits.len(), panel.launcher.scroll);
            for (index, row) in rows.iter().enumerate() {
                // 半行滚动时首尾两行会露到列表区外面，和绘制一样只认区内部分。
                let part = row.intersect(area);
                if inside(part, widget::radius_rect(part)) {
                    return Click::Row(index);
                }
            }
            Click::Blank
        }
        View::Calendar => {
            let (prev, next) = layout::cal_buttons();
            if inside(prev, widget::radius_rect(prev)) {
                return Click::PrevMonth;
            }
            if inside(next, widget::radius_rect(next)) {
                return Click::NextMonth;
            }
            Click::Blank
        }
        View::Quick if panel.power_menu => {
            for (index, row) in layout::power_rows().iter().enumerate() {
                if inside(*row, widget::radius_rect(*row)) {
                    return Click::Power(index);
                }
            }
            Click::Blank
        }
        View::Quick if panel.wall_menu => {
            let rows = layout::wall_rows(layout::wall_row_count());
            for (index, row) in rows.iter().enumerate() {
                if inside(*row, widget::radius_rect(*row)) {
                    return Click::Wall(index);
                }
            }
            Click::Blank
        }
        View::Quick => {
            // 磁贴与卡片同一档圆角，命中按同一半径判定。
            for (index, tile) in layout::tiles().iter().enumerate() {
                if inside(*tile, widget::radius_rect(*tile)) {
                    return Click::Tile(index);
                }
            }
            Click::Blank
        }
        View::Audio => {
            for (index, row) in layout::audio_rows().iter().enumerate() {
                if !inside(*row, widget::radius_rect(*row)) {
                    continue;
                }
                let mute = layout::audio_mute(index);
                if inside(mute, widget::radius_rect(mute)) {
                    return Click::Mute(index);
                }
                return Click::Row(index);
            }
            Click::Blank
        }
        View::Clipboard => {
            let rows = layout::result_rows(
                panel.clipboard.hits.len(),
                panel.clipboard.offset as f32,
            );
            for (index, row) in rows.iter().enumerate() {
                if inside(*row, widget::radius_rect(*row)) {
                    return Click::Row(index);
                }
            }
            Click::Blank
        }
        View::Network => {
            match panel.net_stage() {
                // 地址表单：点哪一行就把光标挪到那个字段。第 0 行是分配
                // 方式分段控件，两半各算一段，由上层按横坐标再分。
                NetStage::Address => {
                    let mode = panel
                        .net_edit
                        .as_ref()
                        .map(|edit| edit.mode)
                        .unwrap_or(IpMode::Auto);
                    for (index, row) in
                        layout::net_form_rows(mode).iter().enumerate()
                    {
                        if inside(*row, widget::radius_rect(*row)) {
                            return Click::Row(index);
                        }
                    }
                    Click::Blank
                }
                // 密码表单只有一行，点它就只是把焦点留在输入框。
                NetStage::Password => match layout::wifi_form_rows().first() {
                    Some(row) if inside(*row, widget::radius_rect(*row)) => {
                        Click::Row(0)
                    }
                    _ => Click::Blank,
                },
                // 热点列表：点某一行 = 选中并立即尝试连接。
                NetStage::Wifi => {
                    let gutter = layout::wifi_scroll_gutter(panel.wifi.len());
                    for (position, row) in
                        layout::wifi_rows(panel.wifi.len()).iter().enumerate()
                    {
                        let row = row_clear_of_scroll(*row, gutter);
                        if inside(row, widget::radius_rect(row)) {
                            return Click::Row(panel.wifi_offset + position);
                        }
                    }
                    Click::Blank
                }
                NetStage::Interfaces => {
                    for (index, row) in
                        layout::net_rows(panel.net.interfaces.len())
                            .iter()
                            .enumerate()
                    {
                        if inside(*row, widget::radius_rect(*row)) {
                            return Click::Row(index);
                        }
                    }
                    Click::Blank
                }
            }
        }
        View::Start => {
            let start = &panel.start;
            // 电源按钮始终可点：展开时再点一次是收起，收起时是展开。
            let power = layout::start_power_rect();
            // 电源键是图标格：命中半径与 `icon_button_feedback` 画出来的那一档一致。
            if inside(power, widget::icon_layer_radius(power.w.min(power.h))) {
                return Click::StartPower;
            }
            if start.power_menu {
                for (index, row) in
                    layout::start_power_rows().iter().enumerate()
                {
                    if inside(*row, widget::radius_rect(*row)) {
                        return Click::StartPowerRow(index);
                    }
                }
                return Click::Blank;
            }
            let area = layout::start_body_rect();
            if start.searching() {
                let rows = layout::start_rows(start.hits.len(), start.scroll);
                for (index, row) in rows.iter().enumerate() {
                    // 半行滚动时首尾两行会露到区块外面，和绘制一样只认区内部分。
                    let part = row.intersect(area);
                    if inside(part, widget::radius_rect(part)) {
                        return Click::StartRow(index);
                    }
                }
                return Click::Blank;
            }
            for (index, tile) in
                layout::start_tiles(panel.pinned.len(), start.page)
                    .iter()
                    .enumerate()
            {
                let tile = tile.intersect(area);
                if inside(tile, widget::radius_rect(tile)) {
                    return Click::StartTile(index);
                }
            }
            Click::Blank
        }
    }
}
#[cfg(test)]
pub fn today_in_view(panel: &Panel) -> Option<u32> {
    let (year, month, day) = yl_core::civil::civil_from_days(panel.today);
    let current = YearMonth::new(year, month);
    match current == panel.month {
        true => Some(day),
        false => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use crate::view::{filter, Hit};
    use yl_ui::MotionSpec;

    /// 静止态反馈集：所有控件都不悬停、不按下。
    fn rest() -> FeedbackSet {
        FeedbackSet::new(MotionSpec::still())
    }

    /// 停在展开态的抽屉：位移为 0，几何与静止时完全一致，测试不必关心动画本身。
    fn open_drawer() -> DrawerTransition {
        let mut drawer = DrawerTransition::new(MotionSpec::still());
        drawer.open();
        drawer
    }

    fn frame(height: u32) -> Frame {
        let bar = yl_ui::load_bar();
        let tokens = Tokens::from_bar(&bar.colors);
        Frame::new(
            layout::surface_width(),
            height,
            tokens,
            yl_ui::text_engine_for(&bar.font),
        )
    }

    #[test]
    fn audio_value_box_fits_the_longest_reading() {
        // 百分比文字框必须容得下 `100%`，否则拖到满音量会被截成 `…`。
        let mut frame = frame(600);
        let bar = yl_ui::load_bar();
        let scale = yl_ui::TypeScale::from_base(bar.font_size);
        let box_w = layout::audio_value(0).w;
        for label in ["100%", "静音"] {
            let need = frame.text.measure(label, scale.role(TypeRole::Body));
            assert!(
                need <= box_w,
                "{label} 需要 {need}px，文字框只有 {box_w}px"
            );
        }
    }

    fn entries() -> Vec<AppEntry> {
        vec![
            AppEntry {
                name: "文件管理器".into(),
                comment: "浏览本地文件".into(),
                exec: "nautilus".into(),
                icon: String::new(),
                terminal: false,
                keywords: Vec::new(),
                source: PathBuf::from("/tmp/a.desktop"),
            },
            AppEntry {
                name: "Firefox".into(),
                comment: "浏览器".into(),
                exec: "firefox".into(),
                icon: String::new(),
                terminal: false,
                keywords: Vec::new(),
                source: PathBuf::from("/tmp/b.desktop"),
            },
        ]
    }

    fn panel_with_hits() -> (Panel, Vec<AppEntry>) {
        let entries = entries();
        let mut panel =
            Panel::new(yl_core::civil::days_from_civil(2026, 12, 9));
        // 启动器空查询不铺清单（见 `Panel::refilter`），而这几条用例只关心
        // 「有行的时候怎么画、怎么命中」，所以直接把命中表填满，绕开输入。
        panel.hits = crate::view::filter(&entries, "");
        (panel, entries)
    }

    #[test]
    fn launcher_paints_pixels() {
        let (panel, entries) = panel_with_hits();
        let mut frame = frame(layout::height(&panel));
        draw(
            &mut frame,
            &yl_ui::load_bar(),
            &panel,
            &entries,
            &Quick::default(),
            &rest(),
            &rest(),
            &[],
            None,
            &open_drawer(),
        );
        assert!(frame
            .to_argb8888()
            .iter()
            .skip(3)
            .step_by(4)
            .any(|a| *a > 0));
    }

    #[test]
    fn calendar_paints_pixels() {
        let (mut panel, entries) = panel_with_hits();
        panel.show(View::Calendar);
        let mut frame = frame(layout::height(&panel));
        draw(
            &mut frame,
            &yl_ui::load_bar(),
            &panel,
            &entries,
            &Quick::default(),
            &rest(),
            &rest(),
            &[],
            None,
            &open_drawer(),
        );
        assert!(frame
            .to_argb8888()
            .iter()
            .skip(3)
            .step_by(4)
            .any(|a| *a > 0));
    }

    #[test]
    fn quick_paints_pixels() {
        let (mut panel, entries) = panel_with_hits();
        panel.show(View::Quick);
        let mut frame = frame(layout::height(&panel));
        draw(
            &mut frame,
            &yl_ui::load_bar(),
            &panel,
            &entries,
            &Quick::default(),
            &rest(),
            &rest(),
            &[],
            None,
            &open_drawer(),
        );
        assert!(frame
            .to_argb8888()
            .iter()
            .skip(3)
            .step_by(4)
            .any(|a| *a > 0));
    }

    #[test]
    fn clipboard_paints_pixels() {
        let (mut panel, entries) = panel_with_hits();
        panel.show(View::Clipboard);
        panel
            .clipboard
            .set_entries(vec!["第一行\n第二行".into(), "第二条".into()]);
        let mut frame = frame(layout::height(&panel));
        draw(
            &mut frame,
            &yl_ui::load_bar(),
            &panel,
            &entries,
            &Quick::default(),
            &rest(),
            &rest(),
            &[],
            None,
            &open_drawer(),
        );
        assert!(frame
            .to_argb8888()
            .iter()
            .skip(3)
            .step_by(4)
            .any(|a| *a > 0));
    }

    fn shape() -> Shape {
        let bar = yl_ui::load_bar();
        Shape::from_bar(bar.island_radius, bar.chip_radius)
    }

    #[test]
    fn hover_progress_changes_row_pixels() {
        let (panel, entries) = panel_with_hits();
        let height = layout::height(&panel);
        let rows = layout::result_rows(panel.hits.len(), panel.launcher.scroll);
        assert!(rows.len() >= 2, "需要至少两行才能避开选中行");

        let mut cold = frame(height);
        draw(
            &mut cold,
            &yl_ui::load_bar(),
            &panel,
            &entries,
            &Quick::default(),
            &rest(),
            &rest(),
            &[],
            None,
            &open_drawer(),
        );

        // 悬停第二行：首行是选中态，不参与悬停淡入
        let mut hovered = frame(height);
        let mut rows_fb = FeedbackSet::new(MotionSpec::still());
        rows_fb.sync(rows.len(), Some(1), None, std::time::Instant::now());
        draw(
            &mut hovered,
            &yl_ui::load_bar(),
            &panel,
            &entries,
            &Quick::default(),
            &rows_fb,
            &rest(),
            &[],
            None,
            &open_drawer(),
        );

        let changed = cold
            .to_argb8888()
            .iter()
            .zip(hovered.to_argb8888().iter())
            .filter(|(a, b)| a != b)
            .count();
        assert!(changed > 0, "悬停进度应改变未选中行的像素");
    }

    #[test]
    fn hit_test_finds_clipboard_rows() {
        let (mut panel, _) = panel_with_hits();
        panel.show(View::Clipboard);
        panel.clipboard.set_entries(vec!["a".into(), "b".into()]);
        let row = layout::result_rows(
            panel.clipboard.hits.len(),
            panel.clipboard.offset as f32,
        )[1];
        assert_eq!(
            hit_test(&panel, shape(), row.center_x(), row.center_y()),
            Click::Row(1)
        );
    }

    #[test]
    fn clipboard_entries_are_flattened_to_one_line() {
        assert_eq!(single_line("第一行\n第二行"), "第一行 ↵");
        assert_eq!(single_line("单行"), "单行");
        assert_eq!(single_line(""), "");
    }

    #[test]
    fn hit_test_finds_rows() {
        let (panel, _) = panel_with_hits();
        let rows = layout::result_rows(panel.hits.len(), panel.launcher.scroll);
        let first = rows[0];
        assert_eq!(
            hit_test(&panel, shape(), first.center_x(), first.center_y()),
            Click::Row(0)
        );
        assert_eq!(hit_test(&panel, shape(), 1.0, 1.0), Click::Blank);
    }

    #[test]
    fn hit_test_finds_calendar_buttons() {
        let (mut panel, _) = panel_with_hits();
        panel.show(View::Calendar);
        let (prev, next) = layout::cal_buttons();
        assert_eq!(
            hit_test(&panel, shape(), prev.center_x(), prev.center_y()),
            Click::PrevMonth
        );
        assert_eq!(
            hit_test(&panel, shape(), next.center_x(), next.center_y()),
            Click::NextMonth
        );
    }

    /// 开始菜单的三种状态各渲染一遍：网格 / 搜索结果 / 电源菜单。
    ///
    /// 这三个分支的几何互相独立，任何一个坐标算错都会画到区块外面，
    /// 用「有没有画出像素」先兜住，再靠命中测试校验坐标。
    fn render_start(panel: Panel, entries: &[AppEntry]) -> Frame {
        let mut frame = frame(layout::height(&panel));
        draw(
            &mut frame,
            &yl_ui::load_bar(),
            &panel,
            entries,
            &Quick::default(),
            &rest(),
            &rest(),
            &[],
            None,
            &open_drawer(),
        );
        frame
    }

    #[test]
    fn start_grid_paints_pixels() {
        let (mut panel, entries) = panel_with_hits();
        panel.show(View::Start);
        panel.repin(&entries);
        let frame = render_start(panel, &entries);
        assert!(frame
            .to_argb8888()
            .iter()
            .skip(3)
            .step_by(4)
            .any(|a| *a > 0));
    }

    #[test]
    fn start_results_paint_pixels() {
        let (mut panel, entries) = panel_with_hits();
        panel.show(View::Start);
        panel.repin(&entries);
        panel.start.push_char('f');
        panel.refilter_start(&entries);
        let frame = render_start(panel, &entries);
        assert!(frame
            .to_argb8888()
            .iter()
            .skip(3)
            .step_by(4)
            .any(|a| *a > 0));
    }

    #[test]
    fn start_power_menu_paints_pixels() {
        let (mut panel, entries) = panel_with_hits();
        panel.show(View::Start);
        panel.repin(&entries);
        panel.start.power_menu = true;
        let frame = render_start(panel, &entries);
        assert!(frame
            .to_argb8888()
            .iter()
            .skip(3)
            .step_by(4)
            .any(|a| *a > 0));
    }

    #[test]
    fn hit_test_finds_start_tiles() {
        let (mut panel, entries) = panel_with_hits();
        panel.show(View::Start);
        panel.repin(&entries);
        let tiles = layout::start_tiles(panel.pinned.len(), 0.0);
        for (index, tile) in tiles.iter().enumerate() {
            assert_eq!(
                hit_test(&panel, shape(), tile.center_x(), tile.center_y()),
                Click::StartTile(index)
            );
        }
    }

    #[test]
    fn hit_test_finds_start_results_and_power() {
        let (mut panel, entries) = panel_with_hits();
        panel.show(View::Start);
        panel.repin(&entries);
        // 电源按钮在底栏，任何状态下都先于内容命中。
        let power = layout::start_power_rect();
        assert_eq!(
            hit_test(&panel, shape(), power.center_x(), power.center_y()),
            Click::StartPower
        );

        panel.start.push_char('f');
        panel.refilter_start(&entries);
        let rows = layout::start_rows(panel.start.hits.len(), 0.0);
        assert_eq!(
            hit_test(&panel, shape(), rows[0].center_x(), rows[0].center_y()),
            Click::StartRow(0)
        );

        // 展开电源菜单后，同一块区域变成三行动作。
        panel.start.power_menu = true;
        for (index, row) in layout::start_power_rows().iter().enumerate() {
            assert_eq!(
                hit_test(&panel, shape(), row.center_x(), row.center_y()),
                Click::StartPowerRow(index)
            );
        }
    }

    #[test]
    fn hit_test_follows_the_wall_menu() {
        let (mut panel, _) = panel_with_hits();
        panel.show(View::Quick);
        panel.wall_menu = true;
        let rows = layout::wall_rows(layout::wall_row_count());
        for (index, row) in rows.iter().enumerate() {
            assert_eq!(
                hit_test(&panel, shape(), row.center_x(), row.center_y()),
                Click::Wall(index)
            );
        }
        // 最后一行往下就是说明行，不该再命中任何风格。
        let last = rows[rows.len() - 1];
        assert_eq!(
            hit_test(&panel, shape(), last.center_x(), last.bottom() + 6.0),
            Click::Blank
        );
    }

    #[test]
    fn hit_test_follows_the_power_menu() {
        let (mut panel, _) = panel_with_hits();
        panel.show(View::Quick);
        // 磁贴版：电源菜单没展开时点磁贴位置命中的是磁贴。
        let tile = layout::tiles()[0];
        assert_eq!(
            hit_test(&panel, shape(), tile.center_x(), tile.center_y()),
            Click::Tile(0)
        );
        // 菜单展开后同一个位置变成列表行，且行数只有三行。
        panel.power_menu = true;
        let rows = layout::power_rows();
        for (index, row) in rows.iter().enumerate() {
            assert_eq!(
                hit_test(&panel, shape(), row.center_x(), row.center_y()),
                Click::Power(index)
            );
        }
        let below = layout::power_notice();
        assert_eq!(
            hit_test(&panel, shape(), below.center_x(), below.center_y()),
            Click::Blank
        );
    }

    #[test]
    fn hit_test_finds_tiles() {
        let (mut panel, _) = panel_with_hits();
        panel.show(View::Quick);
        let tile = layout::tiles()[3];
        assert_eq!(
            hit_test(&panel, shape(), tile.center_x(), tile.center_y()),
            Click::Tile(3)
        );
    }

    #[test]
    fn hit_test_ignores_transparent_corners() {
        let (panel, _) = panel_with_hits();
        let first =
            layout::result_rows(panel.hits.len(), panel.launcher.scroll)[0];
        let radius = shape().small;
        // 左上角 1px 处在圆角外，不应命中该行
        assert_eq!(
            hit_test(&panel, shape(), first.x + 0.5, first.y + 0.5),
            Click::Blank
        );
        // 同一行靠内的位置仍然命中
        assert_eq!(
            hit_test(&panel, shape(), first.x + radius, first.center_y()),
            Click::Row(0)
        );
    }

    #[test]
    fn today_is_marked_in_current_month() {
        let (panel, _) = panel_with_hits();
        assert_eq!(today_in_view(&panel), Some(9));
        let mut other = panel.clone();
        other.month = YearMonth::new(2026, 11);
        assert_eq!(today_in_view(&other), None);
    }

    #[test]
    fn highlight_positions_are_filtered_to_name() {
        let hit = Hit {
            index: 0,
            score: 10,
            positions: vec![0, 1, 99],
        };
        let name_len = "文件管理器".chars().count();
        let marks: Vec<usize> = hit
            .positions
            .iter()
            .copied()
            .filter(|index| *index < name_len)
            .collect();
        assert_eq!(marks, vec![0, 1]);
    }

    #[test]
    fn filter_helper_matches_view_module() {
        let entries = entries();
        assert_eq!(filter(&entries, "fire").len(), 1);
    }
}
