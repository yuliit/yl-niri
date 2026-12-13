//! 状态栏绘制：先算三段几何，再把背景与内容画到画布上。

use yl_core::generated::BarFile;
use yl_ui::geom::Rect;
use yl_ui::icon;
use yl_ui::widget;
use yl_ui::TypeScale;
use yl_ui::{radius_all, Canvas, Color, Elevation, Frame, Shape, TextEngine, Tokens};

use crate::layout::{island_rect, BarLayout};
use crate::power::Battery;
use crate::state::BarState;

/// 岛屿内左右留白。
const ISLAND_PAD: f32 = 14.0;
/// 电池图标边长。
const ICON_SIZE: f32 = 16.0;
/// 图标与百分比之间的间距。
const ICON_GAP: f32 = 6.0;
/// 左岛标题最多占表面宽度的比例。
const TITLE_SHARE: f32 = 0.34;
/// 电量低于这个百分比时改用错误色。
const LOW_PERCENT: u8 = 15;
/// 标题为空时显示的占位品牌名。
const WORDMARK: &str = "yl-niri";

/// 画一帧状态栏。
pub fn draw(frame: &mut Frame, bar: &BarFile, state: &BarState) {
    let Frame {
        canvas,
        text,
        tokens,
        ..
    } = frame;
    let tokens: &Tokens = tokens;
    canvas.clear(Color::TRANSPARENT);

    let scale = TypeScale::from_base(bar.font_size);
    let shape = Shape::from_bar(bar.island_radius, bar.chip_radius);
    let surface = canvas.bounds();

    let title = match state.title.is_empty() {
        true => WORDMARK.to_string(),
        false => state.title.clone(),
    };
    let title_w = text
        .measure(&title, scale.label)
        .min(surface.w * TITLE_SHARE);
    let clock = state.clock.clone();
    let clock_w = text.measure(&clock, scale.title);
    let battery_label = state.battery.map(|b| percent_label(b.percent));
    let battery_w = match &battery_label {
        Some(label) => {
            ICON_SIZE + ICON_GAP + text.measure(label, scale.label_small)
        }
        None => 0.0,
    };

    let layout =
        BarLayout::compute(surface, ISLAND_PAD, title_w, clock_w, battery_w);
    let left_bg = island_rect(layout.left, ISLAND_PAD);
    let center_bg = island_rect(layout.center, ISLAND_PAD);
    let right_bg = island_rect(layout.right, ISLAND_PAD);

    match bar.is_islands() {
        true => {
            // 岛屿是浮在壁纸上的，先铺投影再铺玻璃，才有「浮起」的层次。
            draw_shadow(canvas, tokens, left_bg, shape.large);
            draw_shadow(canvas, tokens, center_bg, shape.large);
            if battery_w > 0.0 {
                draw_shadow(canvas, tokens, right_bg, shape.large);
            }
            draw_island(canvas, tokens, left_bg, shape.large);
            draw_island(canvas, tokens, center_bg, shape.large);
            if battery_w > 0.0 {
                draw_island(canvas, tokens, right_bg, shape.large);
            }
        }
        false => draw_island(canvas, tokens, surface, shape.medium),
    }

    text.draw_ellipsized(
        canvas,
        &title,
        layout.left,
        scale.label,
        tokens.on_surface,
    );
    text.draw_centered(
        canvas,
        &clock,
        layout.center,
        scale.title,
        tokens.on_surface,
    );

    if let (Some(battery), Some(label)) = (state.battery, battery_label) {
        draw_battery(
            canvas,
            text,
            tokens,
            layout.right,
            scale,
            battery,
            &label,
        );
    }
}

/// 一块玻璃岛屿：自上而下的高光渐变加一圈描边。
fn draw_island(canvas: &mut Canvas, tokens: &Tokens, rect: Rect, radius: f32) {
    widget::glass(canvas, rect, tokens, radius, tokens.surface, 0.08);
}

/// 岛屿投影：只画在轮廓之外，不会盖住玻璃本体。
fn draw_shadow(canvas: &mut Canvas, tokens: &Tokens, rect: Rect, radius: f32) {
    let shadow = Elevation::standard().level(2);
    canvas.soft_shadow(
        rect,
        radius_all(radius),
        shadow.blur,
        shadow.offset_y,
        tokens.shadow_color(shadow),
    );
}

/// 右岛：电池图标 + 百分比。
fn draw_battery(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    area: Rect,
    scale: TypeScale,
    battery: Battery,
    label: &str,
) {
    let color = battery_color(tokens, battery);
    let icon_rect = Rect::new(
        area.x,
        area.center_y() - ICON_SIZE * 0.5,
        ICON_SIZE,
        ICON_SIZE,
    );
    icon::battery(
        canvas,
        icon_rect,
        f32::from(battery.percent) / 100.0,
        battery.charging,
        color,
    );
    let label_w = text.measure(label, scale.label_small);
    let label_rect =
        Rect::new(icon_rect.right() + ICON_GAP, area.y, label_w, area.h);
    text.draw_centered(canvas, label, label_rect, scale.label_small, color);
}

/// 充电用主色，低电量用错误色，其余用次级文字色。
fn battery_color(tokens: &Tokens, battery: Battery) -> Color {
    if battery.charging {
        return tokens.primary;
    }
    if battery.percent <= LOW_PERCENT {
        tokens.error
    } else {
        tokens.on_surface_variant
    }
}

/// 百分比文本。
fn percent_label(percent: u8) -> String {
    format!("{percent}%")
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_ui::config::load_bar;

    #[test]
    fn islands_paint_with_rounded_corners() {
        let bar = load_bar();
        let tokens = Tokens::from_bar(&bar.colors, 1.0, 1.0);
        let mut frame =
            Frame::new(400, 32, tokens, TextEngine::new("mono", "mono"));
        let state = BarState {
            title: String::new(),
            clock: String::from("12:00"),
            battery: None,
        };
        draw(&mut frame, &bar, &state);
        assert!(frame.canvas.pixel(2, 16)[3] > 0);
        assert!(frame.canvas.pixel(200, 16)[3] > 0);
        assert_eq!(frame.canvas.pixel(0, 0)[3], 0);
    }

    #[test]
    fn percent_label_has_no_padding() {
        assert_eq!(percent_label(7), "7%");
    }
}