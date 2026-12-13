//! 通知卡片绘制：把 [`crate::card::Card`] 的矩形涂成玻璃卡片。

use yl_core::generated::NotifyFile;
use yl_ui::widget;
use yl_ui::{radius_all, Canvas, Color, Elevation, Frame, Rect, Shape, TextEngine, Tokens, TypeScale};

use crate::card::{Card, ACCENT_W, SHADOW};

/// 通知卡片的整体不透明度。
///
/// 通知是叠在别的窗口上的浮层，必须完全不透明：只要留一点透明度，背后的
/// 窗口内容（菜单、图标）就会透出来干扰阅读。
pub const CARD_ALPHA: f64 = 1.0;

/// 入场滑入距离，恰好不超过投影预留的透明边距，不会画出表面之外。
const SLIDE: f32 = SHADOW;

/// 入场起点的不透明度：从半透明淡入，避免整块卡片突然「砸」在屏幕上。
const ENTER_MIN_ALPHA: f64 = 0.35;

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

    // 先铺全部投影、再铺卡片，避免上一条卡片的投影盖住下一条卡片本体。
    let shadow = Elevation::standard().level(2);
    for card in cards {
        let (dx, dy) = enter_offset(file, card.enter);
        let color = tokens
            .shadow_color(shadow)
            .fade(ENTER_MIN_ALPHA + (1.0 - ENTER_MIN_ALPHA) * f64::from(card.enter));
        canvas.soft_shadow(
            moved(card.rect, dx, dy),
            radius_all(shape.large),
            shadow.blur,
            shadow.offset_y,
            color,
        );
    }
    for card in cards {
        draw_card(canvas, tokens, shape.large, card, text, scale, file);
    }
}

/// 入场滑入方向：贴哪边就从哪边滑进来，顶部居中的从上方落下。
fn enter_offset(file: &NotifyFile, enter: f32) -> (f32, f32) {
    let t = 1.0 - enter.clamp(0.0, 1.0);
    match file.position.as_str() {
        "top-left" | "bottom-left" => (-t * SLIDE, 0.0),
        "top-center" => (0.0, -t * SLIDE),
        _ => (t * SLIDE, 0.0),
    }
}

fn moved(rect: Rect, dx: f32, dy: f32) -> Rect {
    Rect::new(rect.x + dx, rect.y + dy, rect.w, rect.h)
}

/// 单张卡片：玻璃底 + 强调条 + 三行文字。
fn draw_card(
    canvas: &mut Canvas,
    tokens: &Tokens,
    radius: f32,
    card: &Card,
    text: &mut TextEngine,
    scale: TypeScale,
    file: &NotifyFile,
) {
    let (dx, dy) = enter_offset(file, card.enter);
    let fade = ENTER_MIN_ALPHA + (1.0 - ENTER_MIN_ALPHA) * f64::from(card.enter);
    let bottom = tokens.surface_container.with_alpha(fade);
    widget::glass(
        canvas,
        moved(card.rect, dx, dy),
        tokens,
        radius,
        bottom,
        0.07,
    );

    let accent_radii = radius_all(ACCENT_W * 0.5);
    canvas.fill_rounded_rect(
        moved(card.accent, dx, dy),
        accent_radii,
        tokens.primary.with_alpha(fade),
    );

    text.draw_ellipsized(
        canvas,
        &card.app,
        moved(card.app_row, dx, dy),
        scale.label_small,
        tokens.on_surface_variant.fade(fade),
    );
    if !card.title.is_empty() {
        text.draw_ellipsized(
            canvas,
            &card.title,
            moved(card.title_row, dx, dy),
            scale.label,
            tokens.on_surface.fade(fade),
        );
    }
    for (line, row) in card.body.iter().zip(&card.body_rows) {
        text.draw_ellipsized(
            canvas,
            line,
            moved(*row, dx, dy),
            scale.label_small,
            tokens.on_surface_variant.fade(fade),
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
        // 表面宽度与主程序一致：卡片宽度 + 两圈投影边距。
        Frame::new(
            file.width + (SHADOW * 2.0) as u32,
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
        let now = Instant::now() + std::time::Duration::from_millis(crate::card::ENTER_MS);
        let cards = crate::card::layout(&mut probe, &file, &items, now);
        let height = crate::card::stack_height(&cards, &file) as u32 + 1;

        let mut frame = frame_for(&file, height);
        draw(&mut frame, &file, &cards);

        let pixels = frame.to_argb8888();
        assert!(pixels.iter().skip(3).step_by(4).any(|alpha| *alpha > 0));
    }

    #[test]
    fn fresh_card_enters_partially_transparent() {
        let file = yl_ui::load_notify();
        // 先建引擎（加载字体要几十毫秒），再创建通知，避免字体加载把动画时间吃掉。
        let mut probe = yl_ui::text_engine_for(&file.font);
        let items = [sample()];
        let cards = crate::card::layout(&mut probe, &file, &items, Instant::now());
        // 刚创建时入场进度接近 0，卡片应处于淡入 + 偏移状态。
        assert!(cards[0].enter < 0.5, "实际：{}", cards[0].enter);
        assert_eq!(enter_offset(&file, 0.0).0.abs(), SLIDE);
        assert_eq!(enter_offset(&file, 1.0), (0.0, 0.0));
    }

    #[test]
    fn empty_area_stays_transparent() {
        let file = yl_ui::load_notify();
        let mut frame = frame_for(&file, 40);
        draw(&mut frame, &file, &[]);
        assert!(frame.to_argb8888().iter().skip(3).step_by(4).all(|a| *a == 0));
    }
}