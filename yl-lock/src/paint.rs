//! 锁屏画面：压暗底色 + 居中玻璃卡片 + 密码圆点。
//!
//! 锁屏是会话级独占界面，画面上只有时间和一个密码框，因此布局不做复杂排版：
//! 卡片放在垂直 42% 处，让视觉重心略高于几何中心，读起来更稳。
//!
//! 密码用圆点自己画，不依赖字体里的项目符号字形——锁屏是「最后一屏」，
//! 不能因为某个字体缺字就看不到自己敲了几个字符。

use yl_core::generated::BarFile;
use yl_ui::icon;
use yl_ui::widget::{self, WidgetState};
use yl_ui::{
    radius_all, Canvas, Frame, Rect, Shape, TextEngine, Tokens, TypeScale,
};

use crate::clock::Clock;
use crate::prompt::{Prompt, Status};

/// 密码框高度。
const FIELD_H: f32 = 48.0;
/// 密码圆点直径与间距。
const DOT: f32 = 9.0;
const DOT_GAP: f32 = 7.0;
/// 卡片内边距。
const PAD: f32 = 28.0;

/// 锁屏各元素的位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub bounds: Rect,
    pub card: Rect,
    pub clock: Rect,
    pub date: Rect,
    pub field: Rect,
    pub icon: Rect,
    pub field_text: Rect,
    pub hint: Rect,
}

/// 按屏幕尺寸算出各元素位置。
pub fn layout(width: u32, height: u32, scale: TypeScale) -> Layout {
    let bounds = Rect::new(0.0, 0.0, width as f32, height as f32);
    let clock_h = (scale.label * 3.0).max(36.0) * 1.3;
    let date_h = scale.label * 1.6;
    let hint_h = scale.label_small * 1.6;

    let card_w = (bounds.w - 48.0).clamp(240.0, 380.0).min((bounds.w - 16.0).max(1.0));
    let card_h = (PAD * 2.0 + clock_h + date_h + 24.0 + FIELD_H + 14.0 + hint_h)
        .min((bounds.h - 8.0).max(1.0));
    // 小屏上卡片几乎占满高度，垂直居中会越界，因此按「剩余空间」收紧偏移
    let card = Rect::new(
        (bounds.w - card_w) * 0.5,
        ((bounds.h - card_h) * 0.42).max(0.0),
        card_w,
        card_h,
    );

    let inner = Rect::new(card.x + PAD, card.y + PAD, card.w - PAD * 2.0, 0.0);
    let clock = Rect::new(inner.x, inner.y, inner.w, clock_h);
    let date = Rect::new(inner.x, clock.bottom(), inner.w, date_h);
    let field = Rect::new(inner.x, date.bottom() + 24.0, inner.w, FIELD_H);
    let icon = Rect::new(field.x + 16.0, field.center_y() - 10.0, 20.0, 20.0);
    let text_x = icon.right() + 12.0;
    let field_text = Rect::new(
        text_x,
        field.y,
        (field.right() - 16.0 - text_x).max(0.0),
        field.h,
    );
    let hint = Rect::new(inner.x, field.bottom() + 14.0, inner.w, hint_h);

    Layout {
        bounds,
        card,
        clock,
        date,
        field,
        icon,
        field_text,
        hint,
    }
}

/// 画一帧锁屏。
pub fn draw(frame: &mut Frame, bar: &BarFile, clock: &Clock, prompt: &Prompt) {
    let Frame {
        canvas,
        text,
        tokens,
        ..
    } = frame;
    let tokens: &Tokens = tokens;
    let scale = TypeScale::from_base(bar.font_size);
    let shape = Shape::from_bar(bar.island_radius, bar.chip_radius);
    let layout = layout(canvas.width(), canvas.height(), scale);

    backdrop(canvas, tokens, layout.bounds);
    draw_card(canvas, tokens, shape, layout.card);
    draw_clock(canvas, text, tokens, scale, &layout, clock);
    draw_field(canvas, text, tokens, shape, scale, &layout, prompt);
    draw_hint(canvas, text, tokens, scale, &layout, prompt);
}

/// 底色：自上而下的表面渐变，外加卡片背后一层主色透光。
fn backdrop(canvas: &mut Canvas, tokens: &Tokens, bounds: Rect) {
    canvas.fill_rounded_rect_gradient(
        bounds,
        [0.0; 4],
        tokens.surface_high.with_alpha(1.0),
        tokens.surface.with_alpha(1.0),
    );
    let (cx, cy) = (bounds.center_x(), bounds.y + bounds.h * 0.42);
    for (index, radius) in [230.0_f32, 165.0, 110.0].iter().enumerate() {
        let alpha = 0.030 + index as f64 * 0.020;
        canvas.fill_circle(cx, cy, *radius, tokens.primary.with_alpha(alpha));
    }
}

fn draw_card(canvas: &mut Canvas, tokens: &Tokens, shape: Shape, card: Rect) {
    widget::glass(
        canvas,
        card,
        tokens,
        shape.extra_large,
        tokens.surface_container.with_alpha(1.0),
        0.08,
    );
}

fn draw_clock(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    scale: TypeScale,
    layout: &Layout,
    clock: &Clock,
) {
    let size = (scale.label * 3.0).max(36.0);
    text.draw_centered(canvas, &clock.time_text(), layout.clock, size, tokens.on_surface);
    text.draw_centered(
        canvas,
        &clock.date_text(),
        layout.date,
        scale.label,
        tokens.on_surface_variant,
    );
}

/// 密码框：复用控件层的输入框，圆点自己画。
fn draw_field(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    shape: Shape,
    scale: TypeScale,
    layout: &Layout,
    prompt: &Prompt,
) {
    widget::text_field(canvas, layout.field, WidgetState::Rest, tokens, &shape, true);
    icon::lock(canvas, layout.icon, tokens.primary);

    let center_y = layout.field.center_y();
    if prompt.is_empty() {
        let caret = Rect::new(layout.field_text.x, center_y - 10.0, 2.0, 20.0);
        canvas.fill_rounded_rect(caret, radius_all(1.0), tokens.primary);
        return;
    }

    let step = DOT + DOT_GAP;
    let fits = ((layout.field_text.w + DOT_GAP) / step).floor().max(1.0) as usize;
    let shown = prompt.len().min(fits);
    let mut x = layout.field_text.x + DOT * 0.5;
    for _ in 0..shown {
        canvas.fill_circle(x, center_y, DOT * 0.5, tokens.on_surface);
        x += step;
    }
    if prompt.len() > shown {
        let more = Rect::new(x, layout.field.y, (layout.field.right() - x - 8.0).max(0.0), layout.field.h);
        text.draw_centered(canvas, "…", more, scale.label, tokens.on_surface_variant);
    }
}

fn draw_hint(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    scale: TypeScale,
    layout: &Layout,
    prompt: &Prompt,
) {
    let (message, color) = match prompt.status() {
        Status::Idle => ("输入密码后按回车解锁".to_string(), tokens.on_surface_variant),
        Status::Checking => ("正在验证…".to_string(), tokens.on_surface_variant),
        Status::Failed(reason) => (reason.clone(), tokens.error),
    };
    text.draw_centered(canvas, &message, layout.hint, scale.label_small, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_ui::{text_engine_for, Frame, Tokens};

    fn frame(width: u32, height: u32) -> Frame {
        let bar = yl_ui::load_bar();
        let tokens = Tokens::from_bar(&bar.colors, 1.0, 1.0);
        Frame::new(width, height, tokens, text_engine_for(&bar.font))
    }

    fn scale() -> TypeScale {
        TypeScale::from_base(yl_ui::load_bar().font_size)
    }

    #[test]
    fn card_stays_inside_bounds() {
        for (width, height) in [(1280, 720), (1920, 1080), (800, 600), (320, 240)] {
            let layout = layout(width, height, scale());
            assert!(layout.card.x >= 0.0, "{width}×{height} 卡片左边越界");
            assert!(layout.card.right() <= width as f32, "{width}×{height} 卡片右边越界");
            assert!(layout.card.bottom() <= height as f32, "{width}×{height} 卡片底边越界");
            assert!(layout.field_text.w >= 0.0);
        }
    }

    #[test]
    fn card_is_horizontally_centered() {
        let layout = layout(1280, 720, scale());
        let left = layout.card.x;
        let right = 1280.0 - layout.card.right();
        assert!((left - right).abs() <= 1.0, "卡片应水平居中");
    }

    #[test]
    fn backdrop_is_opaque() {
        let mut frame = frame(640, 480);
        let bar = yl_ui::load_bar();
        let clock = Clock::from_epoch_seconds(0);
        draw(&mut frame, &bar, &clock, &Prompt::default());
        assert_eq!(frame.canvas.pixel(1, 1)[3], 255, "锁屏底色必须不透明");
    }

    #[test]
    fn dots_track_password_length() {
        let mut frame = frame(1280, 720);
        let bar = yl_ui::load_bar();
        let layout = layout(1280, 720, TypeScale::from_base(bar.font_size));
        let clock = Clock::from_epoch_seconds(0);

        let mut prompt = Prompt::default();
        for ch in ['a', 'b', 'c'] {
            prompt.push(ch);
        }
        draw(&mut frame, &bar, &clock, &prompt);

        let row = layout.field.center_y() as u32;
        // 输入框底色不透明，所以用「与右侧空白处是否同色」判断哪里真画了圆点
        let blank = frame.canvas.pixel((layout.field.right() - 6.0) as u32, row);
        let mut dots = 0;
        for offset in 0..4 {
            let x = (layout.field_text.x + DOT * 0.5 + offset as f32 * (DOT + DOT_GAP)) as u32;
            if frame.canvas.pixel(x, row) != blank {
                dots += 1;
            }
        }
        assert_eq!(dots, 3, "三个字符应画出三个圆点");
    }

    #[test]
    fn failed_status_paints_message() {
        let mut frame = frame(640, 480);
        let bar = yl_ui::load_bar();
        let clock = Clock::from_epoch_seconds(0);
        let mut prompt = Prompt::default();
        prompt.fail("密码错误");
        draw(&mut frame, &bar, &clock, &prompt);
        let layout = layout(640, 480, TypeScale::from_base(bar.font_size));
        let row = layout.hint.center_y() as u32;
        let changed = (layout.hint.x as u32..layout.hint.right() as u32)
            .any(|x| frame.canvas.pixel(x, row)[3] > 0);
        assert!(changed, "失败提示必须落在提示行上");
    }
}