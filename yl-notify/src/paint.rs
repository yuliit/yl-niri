//! 通知卡片绘制：把 [`crate::card::Card`] 的矩形涂成玻璃卡片。

use yl_core::generated::NotifyFile;
use yl_ui::widget;
use yl_ui::{
    radius_all, Canvas, Color, Elevation, Feedback, FeedbackSet, Frame, Rect,
    Shape, TextEngine, Tokens, TypeScale,
};

use crate::card::{Card, ACCENT_W, SHADOW};

/// 通知卡片的整体不透明度。
///
/// 卡片是浮在桌面上的玻璃，和整窗组件用同一个透光度：桌面壁纸要能从卡片
/// 后面透出来。文字与强调条本身不透明，因此阅读清晰度不受影响。
pub const CARD_ALPHA: f64 = 0.5;

/// 入场滑入距离，恰好不超过投影预留的透明边距，不会画出表面之外。
const SLIDE: f32 = SHADOW;

/// 退场滑出距离：比入场更远，卡片是「离开屏幕」而不是「退回原位」。
const LEAVE_SLIDE: f32 = SHADOW * 2.0;

/// 入场起点的不透明度：从半透明淡入，避免整块卡片突然「砸」在屏幕上。
const ENTER_MIN_ALPHA: f64 = 0.35;

/// 画一帧通知区域。
pub fn draw(
    frame: &mut Frame,
    file: &NotifyFile,
    cards: &[Card],
    feedback: &FeedbackSet,
) {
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
        let (dx, dy) = slide_offset(file, card.enter, card.leave);
        let color = tokens
            .shadow_color(shadow)
            .fade(card_alpha(card.enter, card.leave));
        canvas.soft_shadow(
            moved(card.rect, dx, dy),
            radius_all(shape.large),
            shadow.blur,
            shadow.offset_y,
            color,
        );
    }
    for (index, card) in cards.iter().enumerate() {
        draw_card(
            canvas,
            tokens,
            shape.large,
            card,
            feedback.get(index),
            text,
            scale,
            file,
        );
    }
}

/// 入场与退场合起来的位移：贴哪边就从哪边滑进来、再滑回同一边。
fn slide_offset(file: &NotifyFile, enter: f32, leave: f32) -> (f32, f32) {
    let enter_t = 1.0 - enter.clamp(0.0, 1.0);
    // 退场用同一方向滑得更远一点，离开感比入场更明确。
    let leave_t = leave.clamp(0.0, 1.0) * LEAVE_SLIDE;
    let t = enter_t * SLIDE + leave_t;
    match file.position.as_str() {
        "top-left" | "bottom-left" => (-t, 0.0),
        "top-center" => (0.0, -t),
        _ => (t, 0.0),
    }
}

/// 卡片整体不透明度：入场从半透明淡入，退场再淡到全透明。
fn card_alpha(enter: f32, leave: f32) -> f64 {
    let fade_in = ENTER_MIN_ALPHA
        + (1.0 - ENTER_MIN_ALPHA) * f64::from(enter.clamp(0.0, 1.0));
    fade_in * (1.0 - f64::from(leave.clamp(0.0, 1.0)))
}

fn moved(rect: Rect, dx: f32, dy: f32) -> Rect {
    Rect::new(rect.x + dx, rect.y + dy, rect.w, rect.h)
}

/// 单张卡片：玻璃底 + 状态层 + 强调条 + 三行文字。
fn draw_card(
    canvas: &mut Canvas,
    tokens: &Tokens,
    radius: f32,
    card: &Card,
    feedback: Feedback,
    text: &mut TextEngine,
    scale: TypeScale,
    file: &NotifyFile,
) {
    let (dx, dy) = slide_offset(file, card.enter, card.leave);
    let fade = card_alpha(card.enter, card.leave);
    let bottom = tokens.surface_container.with_alpha(fade);
    widget::glass(
        canvas,
        moved(card.rect, dx, dy),
        tokens,
        radius,
        bottom,
        0.07,
    );

    // 状态层压在玻璃底之上、文字之下：悬停变亮而文字始终清晰。
    // 入场期间状态层跟着卡片一起淡入，否则半透明的卡片上会浮着一块实色。
    let overlay = tokens.feedback_overlay(feedback.hover, feedback.press);
    if overlay.a > 0 {
        canvas.fill_rounded_rect(
            moved(card.rect, dx, dy),
            radius_all(radius),
            overlay.fade(fade),
        );
    }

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
            leaving: None,
        }
    }

    /// 静止态反馈集：所有卡片既没悬停也没按下。
    fn rest(count: usize) -> FeedbackSet {
        let mut set = FeedbackSet::new(yl_ui::MotionSpec::still());
        set.sync(count, None, None, Instant::now());
        set.settle();
        set
    }

    #[test]
    fn cards_paint_visible_pixels() {
        let file = yl_ui::load_notify();
        let items = [sample()];
        let mut probe = yl_ui::text_engine_for(&file.font);
        let now = Instant::now()
            + std::time::Duration::from_millis(crate::card::ENTER_MS);
        let cards = crate::card::layout(&mut probe, &file, &items, now);
        let height = crate::card::stack_height(&cards, &file) as u32 + 1;

        let mut frame = frame_for(&file, height);
        draw(&mut frame, &file, &cards, &rest(cards.len()));

        let pixels = frame.to_argb8888();
        assert!(pixels.iter().skip(3).step_by(4).any(|alpha| *alpha > 0));
    }

    #[test]
    fn fresh_card_enters_partially_transparent() {
        let file = yl_ui::load_notify();
        // 先建引擎（加载字体要几十毫秒），再创建通知，避免字体加载把动画时间吃掉。
        let mut probe = yl_ui::text_engine_for(&file.font);
        let items = [sample()];
        let cards =
            crate::card::layout(&mut probe, &file, &items, Instant::now());
        // 刚创建时入场进度接近 0，卡片应处于淡入 + 偏移状态。
        assert!(cards[0].enter < 0.5, "实际：{}", cards[0].enter);
        assert_eq!(slide_offset(&file, 0.0, 0.0).0.abs(), SLIDE);
        assert_eq!(slide_offset(&file, 1.0, 0.0), (0.0, 0.0));
    }

    #[test]
    fn leaving_card_fades_out_and_slides_further() {
        let file = yl_ui::load_notify();
        // 退场全程滑得比入场起点更远，离开感更明确。
        let (dx, _) = slide_offset(&file, 1.0, 1.0);
        assert!(dx.abs() > SLIDE, "实际：{dx}");
        assert!(card_alpha(1.0, 0.5) < card_alpha(1.0, 0.0));
        // 退场结束：完全透明，可以移除了。
        assert_eq!(card_alpha(1.0, 1.0), 0.0);
    }

    #[test]
    fn empty_area_stays_transparent() {
        let file = yl_ui::load_notify();
        let mut frame = frame_for(&file, 40);
        draw(&mut frame, &file, &[], &rest(0));
        assert!(frame
            .to_argb8888()
            .iter()
            .skip(3)
            .step_by(4)
            .all(|a| *a == 0));
    }

    #[test]
    fn hover_lightens_the_card() {
        let file = yl_ui::load_notify();
        let items = [sample()];
        let mut probe = yl_ui::text_engine_for(&file.font);
        let now = Instant::now()
            + std::time::Duration::from_millis(crate::card::ENTER_MS);
        let cards = crate::card::layout(&mut probe, &file, &items, now);
        let height = crate::card::stack_height(&cards, &file) as u32 + 1;

        let mut hovered = FeedbackSet::new(yl_ui::MotionSpec::still());
        hovered.sync(1, Some(0), None, Instant::now());
        hovered.settle();

        let mut plain_frame = frame_for(&file, height);
        draw(&mut plain_frame, &file, &cards, &rest(1));
        let mut hover_frame = frame_for(&file, height);
        draw(&mut hover_frame, &file, &cards, &hovered);

        let luminance = |pixels: &[u8]| -> u64 {
            pixels
                .chunks_exact(4)
                .filter(|pixel| pixel[3] > 0)
                .map(|pixel| {
                    u64::from(pixel[0])
                        + u64::from(pixel[1])
                        + u64::from(pixel[2])
                })
                .sum()
        };
        let plain = luminance(&plain_frame.to_argb8888());
        let hover = luminance(&hover_frame.to_argb8888());
        assert!(hover > plain, "悬停后应更亮：{plain} -> {hover}");
    }
}
