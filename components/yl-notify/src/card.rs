//! 通知卡片排版：把「通知数据 + 配置」算成一组可直接绘制的矩形。
//!
//! 排版与绘制分开，是为了让「先把内容量出来、再按量出来的高度建表面」这件事
//! 只发生一次；卡片高度随正文行数变化，通知区域的整体高度也就随之变化。

use std::time::Instant;

use yl_core::generated::NotifyFile;
use yl_ui::geom::Rect;
use yl_ui::{Durations, Easing, Spacing, TextEngine, TypeRole, TypeScale};

use crate::stack::Notification;

/// 卡片四周留给投影的透明边距。
///
/// 通知是叠在别的窗口上的浮层，没有投影就会「贴」在背景上。投影必须画在卡片
/// 轮廓之外，因此表面尺寸要比卡片大出两圈边距。
pub const SHADOW: f32 = 14.0;
/// 入场动画时长（毫秒），取自统一时长令牌。
pub const ENTER_MS: u64 = Durations::standard().short4 as u64;
/// 卡片内边距，取自统一间距刻度。
pub const CARD_PAD: f32 = Spacing::standard().card_pad();
/// 左侧强调条宽度。
pub const ACCENT_W: f32 = 3.0;
/// 强调条与文本块的间距。
pub const ACCENT_GAP: f32 = Spacing::standard().sm;
/// 行间距：卡片内部用最紧的一档。
pub const LINE_GAP: f32 = Spacing::standard().line_gap();
/// 正文最多显示几行，超出的折行截断。
pub const BODY_LINES: usize = 3;

/// 一张卡片的排版结果。
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// 对应通知的 id，命中测试与反馈集靠它定位条目。
    pub id: u32,
    pub rect: Rect,
    /// 左侧强调条。
    pub accent: Rect,
    /// 应用名那一行。
    pub app_row: Rect,
    /// 标题那一行。
    pub title_row: Rect,
    /// 正文各行。
    pub body_rows: Vec<Rect>,
    pub app: String,
    pub title: String,
    pub body: Vec<String>,
    /// 入场进度 0..1；`1.0` 表示已停稳，不再需要重绘。
    pub enter: f32,
    /// 退场进度 0..1；`0.0` 表示没有在退场，`1.0` 表示该移除了。
    pub leave: f32,
}

/// 入场进度：按 `created` 到现在的时长走 M3 强调减速曲线。
///
/// 只影响绘制偏移，不影响排版矩形——表面高度必须在动画全程保持稳定，
/// 否则每帧都会重建 layer，动画会变成闪烁。
pub fn enter_progress(item: &Notification, now: Instant) -> f32 {
    let elapsed =
        now.saturating_duration_since(item.created).as_millis() as f32;
    Easing::EmphasizedDecelerate.apply(elapsed / ENTER_MS as f32)
}

/// 卡片宽度：通知区域宽度即卡片宽度。
pub fn card_width(file: &NotifyFile) -> f32 {
    file.width as f32
}

/// 文本块可用宽度。
pub fn text_width(file: &NotifyFile) -> f32 {
    card_width(file) - CARD_PAD * 2.0 - ACCENT_W - ACCENT_GAP
}

/// 自上而下排出全部卡片，卡片间距取配置里的 `gap`。
pub fn layout(
    text: &mut TextEngine,
    file: &NotifyFile,
    items: &[Notification],
    now: Instant,
) -> Vec<Card> {
    let scale = TypeScale::from_base(file.font_size);
    let width = card_width(file);
    let text_w = text_width(file);
    let gap = file.gap as f32;
    let app_size = scale.role(TypeRole::BodySmall);
    let title_size = scale.role(TypeRole::Body);
    let app_h = text.line_height(app_size);
    let title_h = text.line_height(title_size);
    let body_h = text.line_height(app_size);

    let mut cards = Vec::with_capacity(items.len());
    let mut y = SHADOW;
    for item in items {
        let app = text.ellipsize(&item.app, text_w, app_size);
        let title = text.ellipsize(&item.title, text_w, title_size);
        let body = text.wrap(&item.body, text_w, app_size, BODY_LINES);

        let mut height = CARD_PAD * 2.0 + app_h;
        if !title.is_empty() {
            height += LINE_GAP + title_h;
        }
        height += body.len() as f32 * (LINE_GAP + body_h);

        let rect = Rect::new(SHADOW, y, width, height);
        let accent = Rect::new(
            SHADOW + CARD_PAD,
            y + CARD_PAD,
            ACCENT_W,
            (height - CARD_PAD * 2.0).max(0.0),
        );
        let text_x = SHADOW + CARD_PAD + ACCENT_W + ACCENT_GAP;

        let app_row = Rect::new(text_x, y + CARD_PAD, text_w, app_h);
        let mut row_y = app_row.y + app_h;
        let title_row = if title.is_empty() {
            Rect::new(text_x, row_y, text_w, 0.0)
        } else {
            row_y += LINE_GAP;
            let row = Rect::new(text_x, row_y, text_w, title_h);
            row_y += title_h;
            row
        };
        let mut body_rows = Vec::with_capacity(body.len());
        for _ in &body {
            row_y += LINE_GAP;
            body_rows.push(Rect::new(text_x, row_y, text_w, body_h));
            row_y += body_h;
        }

        y += height + gap;
        cards.push(Card {
            id: item.id,
            rect,
            accent,
            app_row,
            title_row,
            body_rows,
            app,
            title,
            body,
            enter: enter_progress(item, now),
            leave: item.leave_progress(now),
        });
    }
    cards
}

/// 全部卡片加上间距、以及底部投影边距后的总高度。
pub fn stack_height(cards: &[Card], _file: &NotifyFile) -> f32 {
    match cards.last() {
        Some(last) => last.rect.y + last.rect.h + SHADOW,
        None => 0.0,
    }
}

/// 命中测试：返回指针所在卡片的通知 id。
///
/// 指针坐标就是表面局部坐标，而卡片矩形已经包含投影边距，所以可以直接比较。
/// 命中区用排版的静止矩形而不是入场动画偏移后的位置——动画只有 200 ms，
/// 让点击区域保持稳定比逐帧跟随更不容易误触。正在退场的卡片不再响应点击。
pub fn card_at(cards: &[Card], x: f32, y: f32) -> Option<u32> {
    cards
        .iter()
        .find(|card| {
            card.leave <= 0.0
                && x >= card.rect.x
                && x < card.rect.right()
                && y >= card.rect.y
                && y < card.rect.bottom()
        })
        .map(|card| card.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn notify_file() -> NotifyFile {
        yl_ui::load_notify()
    }

    fn sample(title: &str, body: &str) -> Notification {
        Notification {
            id: 1,
            app: "yl-niri-shell".into(),
            title: title.into(),
            body: body.into(),
            created: Instant::now(),
            ttl: None,
            leaving: None,
        }
    }

    fn settled() -> Instant {
        Instant::now() + std::time::Duration::from_millis(ENTER_MS)
    }

    #[test]
    fn cards_stack_downwards_with_gap() {
        let file = notify_file();
        let mut text = yl_ui::text_engine_for(&file.font);
        let items = [sample("一", "正文"), sample("二", "正文")];
        let cards = layout(&mut text, &file, &items, settled());
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].rect.y, SHADOW);
        let expected = cards[0].rect.bottom() + file.gap as f32;
        assert!((cards[1].rect.y - expected).abs() < 0.01);
    }

    #[test]
    fn card_width_matches_config() {
        let file = notify_file();
        let mut text = yl_ui::text_engine_for(&file.font);
        let cards = layout(&mut text, &file, &[sample("标题", "")], settled());
        assert_eq!(cards[0].rect.w, file.width as f32);
        assert!(cards[0].rect.h > 0.0);
    }

    #[test]
    fn body_wraps_into_at_most_three_lines() {
        let file = notify_file();
        let mut text = yl_ui::text_engine_for(&file.font);
        let long =
            "这是一段很长的通知正文，用来验证折行逻辑不会画到卡片外面去。";
        let cards =
            layout(&mut text, &file, &[sample("标题", long)], settled());
        assert!(!cards[0].body.is_empty());
        assert!(cards[0].body.len() <= BODY_LINES);
        assert_eq!(cards[0].body.len(), cards[0].body_rows.len());
    }

    #[test]
    fn accent_stays_inside_card() {
        let file = notify_file();
        let mut text = yl_ui::text_engine_for(&file.font);
        let cards =
            layout(&mut text, &file, &[sample("标题", "正文")], settled());
        let card = &cards[0];
        assert!(card.accent.y >= card.rect.y);
        assert!(
            card.accent.y + card.accent.h <= card.rect.y + card.rect.h + 0.01
        );
    }

    #[test]
    fn hit_test_picks_the_card_under_the_pointer() {
        let file = notify_file();
        let mut text = yl_ui::text_engine_for(&file.font);
        let mut first = sample("一", "正文");
        first.id = 7;
        let mut second = sample("二", "正文");
        second.id = 9;
        let items = [first, second];
        let cards = layout(&mut text, &file, &items, settled());

        let top = &cards[0].rect;
        assert_eq!(
            card_at(&cards, top.x + top.w * 0.5, top.y + top.h * 0.5),
            Some(7)
        );
        let bottom = &cards[1].rect;
        assert_eq!(
            card_at(
                &cards,
                bottom.x + bottom.w * 0.5,
                bottom.y + bottom.h * 0.5
            ),
            Some(9)
        );
        // 卡片之间的间距与投影边距都不算命中区。
        assert_eq!(card_at(&cards, top.x + 1.0, top.y - 1.0), None);
        assert_eq!(card_at(&cards, top.x - 1.0, top.y + 1.0), None);
        assert_eq!(
            card_at(
                &cards,
                top.x + 1.0,
                cards[1].rect.y - file.gap as f32 * 0.5
            ),
            None
        );
    }

    #[test]
    fn enter_progress_reaches_one_and_clamps() {
        let item = sample("标题", "正文");
        assert!(enter_progress(&item, item.created) < 1.0);
        assert_eq!(
            enter_progress(
                &item,
                item.created + std::time::Duration::from_millis(ENTER_MS)
            ),
            1.0
        );
    }

    #[test]
    fn stack_height_is_zero_when_empty() {
        let file = notify_file();
        assert_eq!(stack_height(&[], &file), 0.0);
    }
}
