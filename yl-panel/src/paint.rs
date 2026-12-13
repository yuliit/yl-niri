//! 面板绘制。
//!
//! 四个视图共用一个玻璃底板，各自在内部画内容：启动器与剪贴板画搜索框与
//! 结果行，日历画月网格，快捷设置画磁贴。启动器的命中高亮按字符位置分段
//! 着色，因此需要逐段调用文本引擎而不是整行一次性绘制。

use yl_core::civil::YearMonth;
use yl_core::generated::BarFile;
use yl_ui::geom::Rect;
use yl_ui::{
    hit, icon, radius_all, widget, Canvas, Color, Elevation, FeedbackSet, Frame, Shape,
    TextEngine, Tokens, TypeScale, WidgetState,
};

use crate::desktop::AppEntry;
use crate::layout;
use crate::quick::Quick;
use crate::view::{Panel, View};

/// 底板不透明度。
pub const PANEL_ALPHA: f64 = 0.97;

/// 入场动画时长（毫秒）。
pub const ENTER_MS: u64 = 180;

/// 入场进度：`ease-out-cubic`，`now` 距 `shown_at` 满 [`ENTER_MS`] 后恒为 1。
pub fn enter_progress(shown_at: std::time::Instant, now: std::time::Instant) -> f32 {
    let elapsed = now.saturating_duration_since(shown_at).as_millis() as f32;
    yl_ui::Easing::EaseOutCubic.apply(elapsed / ENTER_MS as f32)
}

/// 画一帧面板；`enter` 是入场进度（0..1），整块面板按它淡入。
///
/// `rows` / `tiles` 是结果行与快捷磁贴的反馈进度，按下标对应位置；
/// 两个进度集都为空时绘制结果与静止态一致。
pub fn draw(
    frame: &mut Frame,
    bar: &BarFile,
    panel: &Panel,
    entries: &[AppEntry],
    quick: &Quick,
    enter: f32,
    rows: &FeedbackSet,
    tiles: &FeedbackSet,
) {
    let Frame {
        canvas,
        text,
        tokens,
        ..
    } = frame;
    let tokens: &Tokens = tokens;
    canvas.clear(Color::TRANSPARENT);
    canvas.set_opacity(enter.clamp(0.0, 1.0));

    let shape = Shape::from_bar(bar.island_radius, bar.chip_radius);
    let scale = TypeScale::from_base(bar.font_size);

    let bounds = Rect::new(
        layout::SHADOW,
        layout::SHADOW,
        layout::WIDTH as f32,
        (layout::height(panel) as f32) - layout::SHADOW * 2.0,
    );
    let shadow = Elevation::standard().level(3);
    canvas.soft_shadow(
        bounds,
        radius_all(shape.extra_large),
        shadow.blur,
        shadow.offset_y,
        tokens.shadow_color(shadow),
    );
    draw_surface(canvas, tokens, shape, bounds);

    match panel.view {
        View::Launcher => {
            draw_launcher(canvas, text, tokens, shape, scale, panel, entries, rows)
        }
        View::Calendar => draw_calendar(canvas, text, tokens, shape, scale, panel),
        View::Quick => draw_quick(canvas, text, tokens, shape, scale, quick, tiles),
        View::Clipboard => draw_clipboard(canvas, text, tokens, shape, scale, panel, rows),
    }
}

/// 玻璃底板：自上而下高光渐变 + 一圈描边。
fn draw_surface(canvas: &mut Canvas, tokens: &Tokens, shape: Shape, rect: Rect) {
    widget::glass(
        canvas,
        rect,
        tokens,
        shape.extra_large,
        tokens.surface.with_alpha(PANEL_ALPHA),
        0.10,
    );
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
) {
    draw_search(
        canvas,
        text,
        tokens,
        shape,
        scale,
        &panel.launcher.query,
        "搜索应用…",
    );

    let row_rects = layout::result_rows(panel.hits.len());
    for (position, row) in row_rects.iter().enumerate() {
        let Some(hit) = panel.hits.get(position) else {
            break;
        };
        let entry = &entries[hit.index];
        let selected = position == panel.launcher.selected;
        // 行内边距由控件层给出，和搜索框、按钮共用同一套规范
        let content = match selected {
            true => widget::selected_row(canvas, *row, tokens, &shape),
            false => widget::list_row_feedback(canvas, *row, tokens, &shape, rows.get(position)),
        };
        draw_row(canvas, text, tokens, shape, scale, content, entry, hit, selected);
    }

    let footer = layout::footer_rect();
    let hint = match panel.hits.is_empty() {
        true => "没有匹配的应用".to_string(),
        false => format!(
            "↑↓ 选择 · Enter 打开 · Esc 关闭 · 共 {} 项",
            panel.hits.len()
        ),
    };
    text.draw_ellipsized(
        canvas,
        &hint,
        Rect::new(footer.x + 4.0, footer.y, footer.w - 8.0, footer.h),
        scale.label_small,
        tokens.on_surface_variant,
    );
}

/// 搜索框：圆角底 + 查询文本 + 光标。
#[allow(clippy::too_many_arguments)]
fn draw_search(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    query: &str,
    placeholder: &str,
) {
    let rect = layout::search_rect();
    // 输入框统一走控件层：聚焦态自动换成主色加粗描边
    let field = widget::text_field(canvas, rect, WidgetState::Focus, tokens, &shape, true);

    // 放大镜固定贴左边，文字从图标右侧起排
    let glyph = Rect::new(field.x, rect.center_y() - 9.0, 18.0, 18.0);
    icon::search(canvas, glyph, tokens.on_surface_variant.with_alpha(0.75));
    let text_x = glyph.right() + 10.0;
    let inner = Rect::new(text_x, field.y, (field.right() - text_x).max(0.0), field.h);
    let color = match query.is_empty() {
        true => tokens.on_surface_variant.with_alpha(0.7),
        false => tokens.on_surface,
    };
    let shown = match query.is_empty() {
        true => placeholder.to_string(),
        false => query.to_string(),
    };
    let baseline = inner.y + (inner.h + text.ascent(scale.title) - text.descent(scale.title)) * 0.5;
    let used = text.draw(canvas, &shown, inner.x, baseline, scale.title, color);

    // 光标只在有内容时显示，避免和占位文案抢注意力
    if !query.is_empty() {
        let caret = Rect::new(inner.x + used + 1.0, inner.y + 10.0, 2.0, inner.h - 20.0);
        canvas.fill_rounded_rect(caret, radius_all(1.0), tokens.primary);
    }
}

/// 剪贴板视图：搜索框 + 历史条目列表 + 底部提示。
///
/// 条目可能多行，这里只取首行并标记还有后续内容，保证每行高度固定。
fn draw_clipboard(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    panel: &Panel,
    rows: &FeedbackSet,
) {
    let clipboard = &panel.clipboard;
    draw_search(
        canvas,
        text,
        tokens,
        shape,
        scale,
        &clipboard.query,
        "搜索剪贴板…",
    );

    let row_rects = layout::result_rows(clipboard.hits.len());
    for (position, row) in row_rects.iter().enumerate() {
        let Some(index) = clipboard.hits.get(position).copied() else {
            break;
        };
        let Some(entry) = clipboard.entries.get(index) else {
            continue;
        };
        let selected = position == clipboard.selected;
        let color = match selected {
            true => tokens.on_primary_container,
            false => tokens.on_surface,
        };
        let inner = match selected {
            true => widget::selected_row(canvas, *row, tokens, &shape),
            false => widget::list_row_feedback(canvas, *row, tokens, &shape, rows.get(position)),
        };
        text.draw_ellipsized(canvas, &single_line(entry), inner, scale.label, color);
    }

    let footer = layout::footer_rect();
    let hint = match (&clipboard.error, clipboard.hits.is_empty()) {
        (Some(error), _) => format!("剪贴板不可用：{error}"),
        (None, true) => "剪贴板历史为空".to_string(),
        (None, false) => format!(
            "↑↓ 选择 · Enter 粘贴 · Esc 关闭 · 共 {} 条",
            clipboard.hits.len()
        ),
    };
    text.draw_ellipsized(
        canvas,
        &hint,
        Rect::new(footer.x + 4.0, footer.y, footer.w - 8.0, footer.h),
        scale.label_small,
        tokens.on_surface_variant,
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
    let icon = layout::row_icon(content);
    let icon_bg = match selected {
        true => tokens.primary,
        false => tokens.surface_high,
    };
    let icon_fg = match selected {
        true => tokens.on_primary,
        false => tokens.primary,
    };
    canvas.fill_rounded_rect(icon, radius_all(shape.extra_small), icon_bg);
    let initial: String = entry.name.chars().take(1).collect();
    text.draw_centered(canvas, &initial, icon, scale.label, icon_fg);

    let text_x = layout::row_text_x(content);
    let text_w = content.right() - text_x - 12.0;
    let name_color = match selected {
        true => tokens.on_primary_container,
        false => tokens.on_surface,
    };
    let hit_color = match selected {
        true => tokens.primary,
        false => tokens.primary,
    };

    let name_rect = Rect::new(text_x, content.y + 4.0, text_w, content.h * 0.55);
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
        scale.label,
        name_color,
        hit_color,
        &marks,
    );

    if !entry.comment.is_empty() {
        let comment_rect = Rect::new(text_x, content.y + content.h * 0.55, text_w, content.h * 0.45);
        let comment_color = match selected {
            true => tokens.on_primary_container.with_alpha(0.8),
            false => tokens.on_surface_variant,
        };
        text.draw_ellipsized(
            canvas,
            &entry.comment,
            comment_rect,
            scale.label_small,
            comment_color,
        );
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
    let baseline = rect.y + (rect.h + text.ascent(size) - text.descent(size)) * 0.5;
    let mut pen = rect.x;
    let mut run = String::new();
    let mut run_marked = false;

    let flush = |canvas: &mut Canvas, text: &mut TextEngine, run: &mut String, marked: bool, pen: &mut f32| {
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

// ---------------------------------------------------------------- 日历

fn draw_calendar(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    panel: &Panel,
) {
    let head = layout::cal_head();
    text.draw_ellipsized(
        canvas,
        &panel.month.title(),
        Rect::new(head.x + 4.0, head.y, head.w - 100.0, head.h),
        scale.headline,
        tokens.on_surface,
    );
    let (prev, next) = layout::cal_buttons();
    for (rect, dir) in [(prev, (-1.0, 0.0)), (next, (1.0, 0.0))] {
        // 底色保持原样，图标按钮负责状态层与内容区，箭头用几何图元画
        canvas.fill_rounded_rect(rect, radius_all(shape.extra_small), tokens.surface_high);
        let inner = widget::icon_button(canvas, rect, WidgetState::Rest, tokens);
        icon::chevron_dir(canvas, inner, dir, tokens.on_surface_variant);
    }

    for (rect, name) in layout::cal_weekdays() {
        let color = match name {
            "六" | "日" => tokens.on_surface_variant.with_alpha(0.6),
            _ => tokens.on_surface_variant,
        };
        text.draw_centered(canvas, name, rect, scale.label_small, color);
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
        text.draw_centered(canvas, &day.to_string(), rect, scale.label, color);
    }
}

// ---------------------------------------------------------------- 快捷设置

fn draw_quick(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    quick: &Quick,
    tiles: &FeedbackSet,
) {
    let items = quick.tiles();
    for (index, (rect, tile)) in layout::tiles().into_iter().zip(items).enumerate() {
        // 磁贴的底色与前景色由控件层成对给出，启用/未启用都保证内容区一致
        let (content, fg) = widget::tile_feedback(
            canvas,
            rect,
            tile.active,
            tokens,
            &shape,
            tiles.get(index),
        );
        let label_rect = Rect::new(content.x, content.y, content.w, content.h * 0.48);
        text.draw_ellipsized(canvas, &tile.label, label_rect, scale.label, fg);
        let value_rect = Rect::new(
            content.x,
            content.bottom() - content.h * 0.42,
            content.w,
            content.h * 0.42,
        );
        let value_color = match tile.active {
            true => tokens.on_primary.with_alpha(0.85),
            false => tokens.on_surface_variant,
        };
        text.draw_ellipsized(
            canvas,
            &tile.value,
            value_rect,
            scale.label_small,
            value_color,
        );
    }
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
    /// 点在面板内但没有命中任何可交互元素。
    Blank,
}

/// 判断点击落在哪里。
///
/// 判定走控件层的圆角命中：矩形四角是透明的，用纯矩形判定会出现
/// 「点在透明角上也触发」的误触，和绘制形状对不上。
pub fn hit_test(panel: &Panel, shape: Shape, x: f32, y: f32) -> Click {
    let inside = |rect: Rect, radius: f32| hit::hit_rounded_rect(rect, radius, x, y);

    match panel.view {
        View::Launcher => {
            let rows = layout::result_rows(panel.hits.len());
            for (index, row) in rows.iter().enumerate() {
                if inside(*row, shape.small) {
                    return Click::Row(index);
                }
            }
            Click::Blank
        }
        View::Calendar => {
            let (prev, next) = layout::cal_buttons();
            if inside(prev, shape.extra_small) {
                return Click::PrevMonth;
            }
            if inside(next, shape.extra_small) {
                return Click::NextMonth;
            }
            Click::Blank
        }
        View::Quick => {
            // 磁贴两种状态圆角不同：启用时是 `small`，未启用走卡片 `medium`。
            // 命中按较大的那个算，保证两种状态下都不会漏点。
            let radius = shape.small.max(shape.medium);
            for (index, tile) in layout::tiles().iter().enumerate() {
                if inside(*tile, radius) {
                    return Click::Tile(index);
                }
            }
            Click::Blank
        }
        View::Clipboard => {
            let rows = layout::result_rows(panel.clipboard.hits.len());
            for (index, row) in rows.iter().enumerate() {
                if inside(*row, shape.small) {
                    return Click::Row(index);
                }
            }
            Click::Blank
        }
    }
}

/// 供测试断言：今天是否落在当前月视图里。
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

    fn frame(height: u32) -> Frame {
        let bar = yl_ui::load_bar();
        let tokens = Tokens::from_bar(&bar.colors, PANEL_ALPHA, 1.0);
        Frame::new(
            layout::surface_width(),
            height,
            tokens,
            yl_ui::text_engine_for(&bar.font),
        )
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
        let mut panel = Panel::new(yl_core::civil::days_from_civil(2026, 12, 9));
        panel.refilter(&entries);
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
            1.0,
            &rest(),
            &rest(),
        );
        assert!(frame.to_argb8888().iter().skip(3).step_by(4).any(|a| *a > 0));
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
            1.0,
            &rest(),
            &rest(),
        );
        assert!(frame.to_argb8888().iter().skip(3).step_by(4).any(|a| *a > 0));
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
            1.0,
            &rest(),
            &rest(),
        );
        assert!(frame.to_argb8888().iter().skip(3).step_by(4).any(|a| *a > 0));
    }

    #[test]
    fn clipboard_paints_pixels() {
        let (mut panel, entries) = panel_with_hits();
        panel.show(View::Clipboard);
        panel.clipboard.set_entries(vec![
            "第一行\n第二行".into(),
            "第二条".into(),
        ]);
        let mut frame = frame(layout::height(&panel));
        draw(
            &mut frame,
            &yl_ui::load_bar(),
            &panel,
            &entries,
            &Quick::default(),
            1.0,
            &rest(),
            &rest(),
        );
        assert!(frame.to_argb8888().iter().skip(3).step_by(4).any(|a| *a > 0));
    }

    fn shape() -> Shape {
        let bar = yl_ui::load_bar();
        Shape::from_bar(bar.island_radius, bar.chip_radius)
    }

    #[test]
    fn enter_progress_fades_from_zero_to_one() {
        let shown = std::time::Instant::now();
        assert_eq!(enter_progress(shown, shown), 0.0);
        let done = shown + std::time::Duration::from_millis(ENTER_MS);
        assert_eq!(enter_progress(shown, done), 1.0);
        // 中途应严格介于两端之间
        let mid = shown + std::time::Duration::from_millis(ENTER_MS / 2);
        let value = enter_progress(shown, mid);
        assert!(value > 0.0 && value < 1.0, "实际：{value}");
    }

    #[test]
    fn zero_enter_paints_nothing_visible() {
        let (panel, entries) = panel_with_hits();
        let mut frame = frame(layout::height(&panel));
        draw(
            &mut frame,
            &yl_ui::load_bar(),
            &panel,
            &entries,
            &Quick::default(),
            0.0,
            &rest(),
            &rest(),
        );
        assert!(frame
            .to_argb8888()
            .iter()
            .skip(3)
            .step_by(4)
            .all(|a| *a == 0));
    }

    #[test]
    fn hover_progress_changes_row_pixels() {
        let (panel, entries) = panel_with_hits();
        let height = layout::height(&panel);
        let rows = layout::result_rows(panel.hits.len());
        assert!(rows.len() >= 2, "需要至少两行才能避开选中行");

        let mut cold = frame(height);
        draw(&mut cold, &yl_ui::load_bar(), &panel, &entries, &Quick::default(), 1.0, &rest(), &rest());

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
            1.0,
            &rows_fb,
            &rest(),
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
        let row = layout::result_rows(panel.clipboard.hits.len())[1];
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
        let rows = layout::result_rows(panel.hits.len());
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
        let first = layout::result_rows(panel.hits.len())[0];
        let radius = shape().small;
        // 左上角 1px 处在圆角外，不应命中该行
        assert_eq!(hit_test(&panel, shape(), first.x + 0.5, first.y + 0.5), Click::Blank);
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