//! Dock 绘制：玻璃底板与一行图标。
//!
//! 绘制顺序：底板 → 逐个图标（悬停淡染的方块、图标本身、运行中的小圆点）。
//! 图标的尺寸和位置来自 [`layout::magnified`]：指针附近的那几格各自绕自己
//! 的中心长大，格子中心不动，整行不会左右滑。

use yl_core::generated::BarFile;
use yl_core::icons;
use yl_ui::geom::Rect;
use yl_ui::icon;
use yl_ui::widget;
use yl_ui::{
    radius_all, Canvas, Color, Feedback, Frame, Shape, TextEngine, Tokens,
};

use crate::apps::DockApp;
use crate::layout::{self, DockLayout, ICON_CELL, RADIUS};
use crate::state::DockState;

/// 套件自绘图标的边长。
const GLYPH_SIDE: f32 = 34.0;
/// 图标主题位图的边长。
///
/// 自绘图标是描边图形，墨迹只占画框七成多（见 `icon` 里对墨迹外框的上界
/// 断言 30/32）；位图徽标是整块铺满的方形，同样的边长看起来会大一号。
/// 所以位图取描边画框的 0.79 倍，让两者的墨迹尺寸对齐，一排图标的视觉
/// 重量才一致。
const IMAGE_SIDE: f32 = GLYPH_SIDE * 0.79;
/// 悬停淡染的透明度。
const CHIP_TINT: f64 = 0.12;
/// 按下再叠的透明度。
const PRESS_TINT: f64 = 0.08;
/// 玻璃底板的高光强度。
const GLASS_HIGHLIGHT: f64 = 0.08;
/// 运行中小圆点的半径。
const DOT_RADIUS: f32 = 2.6;

/// 画一帧 Dock。
pub fn draw(
    frame: &mut Frame,
    bar: &BarFile,
    state: &DockState,
    cache: &mut icons::Cache,
    base: &DockLayout,
) {
    let Frame {
        canvas,
        text,
        tokens,
        ..
    } = frame;
    let tokens: &Tokens = tokens;
    canvas.clear(Color::TRANSPARENT);

    let shape = Shape::from_bar(bar.island_radius, bar.chip_radius);

    // 每格的放大倍数 = 指针驱动出来的放大进度 + 按下时的收缩。
    // 进度来自连续坐标（见 `DockState::pointer`），不是悬停下标。
    let cells = layout::magnified(
        base,
        &(0..state.apps.len())
            .map(|index| {
                layout::scale_of(
                    state.growth(index),
                    state.feedback(index).press,
                )
            })
            .collect::<Vec<f32>>(),
    );

    widget::glass(
        canvas,
        base.glass,
        tokens,
        RADIUS.min(base.glass.h * 0.5),
        tokens.surface,
        GLASS_HIGHLIGHT,
    );

    for (index, app) in state.apps.iter().enumerate() {
        let Some(cell) = cells.get(index) else {
            continue;
        };
        let feedback = state.feedback(index);
        // 刚被点下去的图标离地弹两下：整格（连同悬停方块和图标）一起上移。
        // 格子是绕底边往上长的，所以底边永远不动，只有顶边在跳。
        let lifted = Rect::new(
            cell.x,
            cell.y - state.launch_lift(index),
            cell.w,
            cell.h,
        );
        draw_chip(canvas, tokens, lifted, feedback, &shape);
        draw_icon(canvas, text, tokens, &shape, cache, app, lifted);
        // 圆点跟着进度走：应用刚关掉时 `running()` 已经是 false，但进度还没
        // 收完，这一帧仍要画——淡出的最后几帧就是「关闭」的那个效果。
        if state.dot(index) > 0.01 {
            draw_dot(canvas, tokens, *cell, state.dot(index), app.focused);
        }
    }
}

/// 运行中小圆点：窗口开出来时从中心长出来，最后一个窗口关掉时缩回去。
///
/// 圆点钉在底板内缘不动，不跟着图标的放大和弹跳走——它是「这个应用有窗口」
/// 的标记，位置跳来跳去反而会让人以为它换了应用。
fn draw_dot(
    canvas: &mut Canvas,
    tokens: &Tokens,
    cell: Rect,
    dot: f32,
    focused: bool,
) {
    let progress = dot.clamp(0.0, 1.0);
    if progress <= 0.01 {
        return;
    }
    let color = match focused {
        true => tokens.primary,
        false => tokens.on_surface_variant.with_alpha(0.75),
    };
    canvas.fill_circle(
        cell.center_x(),
        cell.bottom() + DOT_RADIUS + 0.5,
        DOT_RADIUS * (0.4 + 0.6 * progress),
        color.fade(f64::from(progress)),
    );
}

/// 悬停淡染：随悬停进度长出来的圆角方块，按下再压深一档。
fn draw_chip(
    canvas: &mut Canvas,
    tokens: &Tokens,
    cell: Rect,
    feedback: Feedback,
    shape: &Shape,
) {
    let hover = f64::from(feedback.hover.clamp(0.0, 1.0));
    if hover <= 0.01 {
        return;
    }
    let press = f64::from(feedback.press.clamp(0.0, 1.0));
    let side = (cell.h - 4.0) * (0.86 + 0.14 * hover as f32);
    let rect = Rect::new(
        cell.center_x() - side * 0.5,
        cell.center_y() - side * 0.5,
        side,
        side,
    );
    canvas.fill_rounded_rect(
        rect,
        radius_all(shape.small.min(side * 0.32)),
        tokens
            .primary
            .with_alpha(CHIP_TINT * hover + PRESS_TINT * press),
    );
}

/// 画一个槽位的图标：内置矢量 → 图标主题 → 终端符号 → 首字母头像。
#[allow(clippy::too_many_arguments)]
fn draw_icon(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: &Shape,
    cache: &mut icons::Cache,
    app: &DockApp,
    cell: Rect,
) {
    // 放大比例直接由格子边长给出：格子已经是「放大进度 + 按下收缩」的
    // 结果，这里不再重复扣一次，否则按下的图标会缩两遍。
    let grow = (cell.h / ICON_CELL).max(0.6);
    // 边长按「这一支到底画什么」算：描边图形用矢量画框，位图徽标用缩过
    // 一圈的位图边长，同一格里两种图标的墨迹尺寸才一样。
    let rect_of = |base: f32| {
        let side = (base * grow).min(cell.h);
        Rect::new(
            cell.center_x() - side * 0.5,
            cell.center_y() - side * 0.5,
            side,
            side,
        )
    };
    let color = tokens.on_surface;

    if let Some(name) = app.builtin {
        if icon::builtin(canvas, rect_of(GLYPH_SIDE), name, color) {
            return;
        }
    }
    if let Some(image) = cache.image(&app.app_id) {
        let rect = rect_of(IMAGE_SIDE);
        canvas.draw_rgba(rect, image.width, image.height, &image.pixels);
        return;
    }
    if icons::is_terminal(&app.app_id) {
        icon::terminal(canvas, rect_of(GLYPH_SIDE), color);
        return;
    }
    let rect = rect_of(IMAGE_SIDE);
    let seed = app.name.chars().count();
    let foreground =
        widget::avatar(canvas, rect, tokens, shape, seed, app.focused);
    let initial: String = app
        .name
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().to_string())
        .unwrap_or_default();
    text.draw_centered(canvas, &initial, rect, rect.w * 0.62, foreground);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmap_icons_are_inset_to_match_the_stroke_glyphs() {
        // 描边图形自带留白、位图铺满整块，位图必须比矢量画框小一圈，
        // 否则第三方图标会看着比套件图标大一号。
        assert!(IMAGE_SIDE < GLYPH_SIDE);
        let ratio = IMAGE_SIDE / GLYPH_SIDE;
        assert!(
            (0.72..=0.85).contains(&ratio),
            "位图与矢量图标的比例失衡：{ratio}"
        );
    }

    #[test]
    fn the_largest_icon_still_fits_the_cell() {
        // 放大到最大时位图边长仍小于格子边长，不会被裁掉。
        let grown = IMAGE_SIDE * (1.0 + layout::MAX_GROW);
        assert!(grown < ICON_CELL);
        let glyph = GLYPH_SIDE * (1.0 + layout::MAX_GROW);
        assert!(glyph < ICON_CELL);
    }
}
