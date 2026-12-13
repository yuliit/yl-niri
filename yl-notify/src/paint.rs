//! 通知卡片绘制：把 [`crate::card::Card`] 的矩形涂成玻璃卡片。

use yl_core::generated::NotifyFile;
use yl_ui::widget;
use yl_ui::{radius_all, Canvas, Color, Frame, Shape, TextEngine, Tokens, TypeScale};

use crate::card::{Card, ACCENT_W};

/// 通知卡片的整体不透明度。
///
/// 通知是叠在别的窗口上的浮层，必须完全不透明：只要留一点透明度，背后的
/// 窗口内容（菜单、图标）就会透出来干扰阅读。
pub const CARD_ALPHA: f64 = 1.0;

/// 画一帧通知区域。
pub fn draw(frame: &mut Frame, file: &NotifyFile, cards: &[Card]) {
    let Frame {
        canvas,
        text,
        tokens,
        ..
    } = frame;
    let tokens: &Tokens = tokens;
    canvas.clear(Color::TRANSPARENT);

    let scale = TypeScale::from_base(file.font_size);
    let shape = Shape::from_bar(file.radius, file.radius);

    for card in cards {
        draw_card(canvas, tokens, shape.large, card, text, scale);
    }
}

/// 单张卡片：玻璃底 + 强调条 + 三行文字。
fn draw_card(
    canvas: &mut Canvas,
    tokens: &Tokens,
    radius: f32,
    card: &Card,
    text: &mut TextEngine,
    scale: TypeScale,
) {
    widget::glass(
        canvas,
        card.rect,
        tokens,
        radius,
        tokens.surface_container,
        0.07,
    );

    let accent_radii = radius_all(ACCENT_W * 0.5);
    canvas.fill_rounded_rect(card.accent, accent_radii, tokens.primary);

    text.draw_ellipsized(
        canvas,
        &card.app,
        card.app_row,
        scale.label_small,
        tokens.on_surface_variant,
    );
    if !card.title.is_empty() {
        text.draw_ellipsized(
            canvas,
            &card.title,
            card.title_row,
            scale.label,
            tokens.on_surface,
        );
    }
    for (line, row) in card.body.iter().zip(&card.body_rows) {
        text.draw_ellipsized(
            canvas,
            line,
            *row,
            scale.label_small,
            tokens.on_surface_variant,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    use crate::stack::Notification;

    fn frame_for(file: &NotifyFile, height: u32) -> Frame {
        let tokens = Tokens::from_notify(&file.colors, CARD_ALPHA);
        Frame::new(
            file.width,
            height,
            tokens,
            yl_ui::text_engine_for(&file.font),
        )
    }

    fn sample() -> Notification {
        Notification {
            id: 1,
            app: "yl-niri".into(),
            title: "配置已重载".into(),
            body: "新的主题色已经应用到全部组件。".into(),
            created: Instant::now(),
            ttl: None,
        }
    }

    #[test]
    fn cards_paint_visible_pixels() {
        let file = yl_ui::load_notify();
        let items = [sample()];
        let mut probe = yl_ui::text_engine_for(&file.font);
        let cards = crate::card::layout(&mut probe, &file, &items);
        let height = crate::card::stack_height(&cards, &file) as u32 + 1;

        let mut frame = frame_for(&file, height);
        draw(&mut frame, &file, &cards);

        let pixels = frame.to_argb8888();
        assert!(pixels.iter().skip(3).step_by(4).any(|alpha| *alpha > 0));
    }

    #[test]
    fn empty_area_stays_transparent() {
        let file = yl_ui::load_notify();
        let mut frame = frame_for(&file, 40);
        draw(&mut frame, &file, &[]);
        assert!(frame.to_argb8888().iter().skip(3).step_by(4).all(|a| *a == 0));
    }
}