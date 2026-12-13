//! 播放器绘制：顶栏、唱片/频谱/列表三种主体视图与底部播放条。
//!
//! 绘制只读场景快照，不改播放状态；所有颜色来自主题令牌，强调色来自封面。

use yl_core::png::Image;
use yl_ui::chrome::{self, Chrome, ChromeScene, ChromeSpec};
use yl_ui::paint::Canvas;
use yl_ui::style::{Shape, Spacing, Tokens, TypeScale};
use yl_ui::text::TextEngine;
use yl_ui::widget;
use yl_ui::{radius_all, Color, Feedback, FeedbackSet, Rect};

use crate::layout::{self, Control, Layout, Tab};
use crate::library::Repeat;
use crate::player::{clock, PlayState};

pub struct Scene<'a> {
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub scale: TypeScale,
    pub layout: Layout,
    pub tab: Tab,
    pub title: &'a str,
    pub subtitle: &'a str,
    pub state: PlayState,
    pub progress: f32,
    pub position: f64,
    pub duration: f64,
    pub volume: f32,
    pub bars: &'a [f32],
    pub peaks: &'a [f32],
    pub rows: &'a [(String, String)],
    pub selected: usize,
    pub scroll: usize,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub accent: Color,
    pub cover: Option<&'a Image>,
    pub message: Option<&'a str>,
    pub close: Feedback,
    pub tabs: &'a [f32],
    pub controls: &'a FeedbackSet,
    pub row_feedback: &'a FeedbackSet,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    canvas.clear(scene.tokens.surface);
    draw_top(canvas, text, scene);
    match scene.tab {
        Tab::Vinyl => draw_vinyl(canvas, text, scene),
        Tab::Spectrum => draw_spectrum(canvas, text, scene),
        Tab::List => draw_list(canvas, text, scene),
    }
    draw_bar(canvas, text, scene);
    if let Some(message) = scene.message {
        draw_message(canvas, text, scene, message);
    }
}

fn on_accent(tokens: &Tokens, accent: Color) -> Color {
    let luma = 0.299 * accent.r as f32 + 0.587 * accent.g as f32 + 0.114 * accent.b as f32;
    if luma > 150.0 {
        tokens.surface
    } else {
        tokens.on_surface
    }
}

fn draw_top(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let top = scene.layout.top;
    let tabs = layout::tab_rects(&scene.layout);
    let tabs_left = tabs.first().map(|(_, rect)| rect.x).unwrap_or(top.right());
    let close_x = top.right() - layout::PAD - layout::CLOSE_SIZE;
    let right_inset = (close_x - layout::PAD - tabs_left + 12.0).max(0.0);
    let chrome = Chrome::compute(
        top,
        ChromeSpec::new(&Spacing::standard(), &scene.scale)
            .with_height(top.h)
            .with_right_inset(right_inset),
    );
    let subtitle = format!("{} · {}", scene.state.label(), scene.subtitle);
    chrome::draw(
        canvas,
        text,
        &chrome,
        &ChromeScene {
            title: scene.title,
            subtitle: Some(&subtitle),
            close: scene.close,
            tokens,
            shape: scene.shape,
            scale: &scene.scale,
        },
    );

    for (index, (tab, rect)) in tabs.iter().enumerate() {
        let active = *tab == scene.tab;
        let hover = scene.tabs.get(index).copied().unwrap_or(0.0);
        let bg = if active {
            tokens.primary_container
        } else {
            tokens.surface_container
        };
        let fg = if active {
            tokens.on_primary_container
        } else {
            tokens.on_surface_variant
        };
        canvas.fill_rounded_rect(*rect, [scene.shape.small; 4], bg);
        widget::hover_overlay(canvas, *rect, radius_all(scene.shape.small), tokens, hover);
        text.draw_centered(canvas, tab.label(), *rect, scene.scale.label_small, fg);
    }
}

fn draw_vinyl(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let body = scene.layout.body;
    canvas.fill_rect(body, tokens.surface);

    let disc = layout::disc_rect(&scene.layout);
    if disc.w < 8.0 {
        return;
    }
    let (cx, cy) = disc.center();
    let radius = disc.w.min(disc.h) * 0.5;

    canvas.fill_circle(cx, cy, radius, tokens.surface_container);
    if let Some(cover) = scene.cover {
        draw_cover(canvas, cover, disc, radius);
    }
    canvas.fill_ring(cx, cy, radius - 2.0, radius, scene.accent.fade(0.85));
    canvas.fill_ring(cx, cy, radius * 0.16, radius * 0.20, tokens.surface_low);
    canvas.fill_circle(cx, cy, radius * 0.14, scene.accent);

    let label = Rect::new(body.x, disc.bottom() + 8.0, body.w, 22.0);
    text.draw_centered(canvas, scene.title, label, scene.scale.title, tokens.on_surface);
    let sub = Rect::new(body.x, label.bottom() + 2.0, body.w, 18.0);
    text.draw_centered(canvas, scene.subtitle, sub, scene.scale.label_small, tokens.on_surface_variant);
}

fn draw_cover(canvas: &mut Canvas, image: &Image, dst: Rect, radius: f32) {
    if image.width == 0 || image.height == 0 || dst.w < 1.0 || dst.h < 1.0 {
        return;
    }
    let (cx, cy) = dst.center();
    let x0 = dst.x.floor() as i32;
    let x1 = dst.right().ceil() as i32;
    let y0 = dst.y.floor() as i32;
    let y1 = dst.bottom().ceil() as i32;
    for py in y0..y1 {
        let v = ((py as f32 + 0.5 - dst.y) / dst.h * image.height as f32) as u32;
        let sy = v.min(image.height - 1);
        for px in x0..x1 {
            let dx = px as f32 + 0.5 - cx;
            let dy = py as f32 + 0.5 - cy;
            if dx * dx + dy * dy > radius * radius {
                continue;
            }
            let u = ((px as f32 + 0.5 - dst.x) / dst.w * image.width as f32) as u32;
            let sx = u.min(image.width - 1);
            let [r, g, b, a] = image.pixel(sx, sy);
            if a == 0 {
                continue;
            }
            canvas.blend_pixel(px, py, Color::rgb(r, g, b), a as f32 / 255.0);
        }
    }
}

fn draw_spectrum(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let body = scene.layout.body;
    canvas.fill_rect(body, tokens.surface_low);

    let area = layout::spectrum_rect(&scene.layout);
    if area.w < 8.0 || area.h < 8.0 {
        return;
    }
    let count = scene.bars.len().max(1);
    let gap = 3.0_f32;
    let bar_w = ((area.w - gap * (count as f32 - 1.0)) / count as f32).max(1.0);
    let radii = [(bar_w * 0.5).min(scene.shape.small); 4];

    for (i, value) in scene.bars.iter().enumerate() {
        let x = area.x + i as f32 * (bar_w + gap);
        let height = (area.h * value.clamp(0.0, 1.0)).max(2.0);
        let rect = Rect::new(x, area.bottom() - height, bar_w, height);
        canvas.fill_rounded_rect(rect, radii, scene.accent.fade(0.9));

        if let Some(peak) = scene.peaks.get(i) {
            let peak_y = area.bottom() - (area.h * peak.clamp(0.0, 1.0));
            canvas.fill_rect(
                Rect::new(x, peak_y.max(area.y), bar_w, 1.5),
                tokens.on_surface_variant.fade(0.5),
            );
        }
    }

    canvas.hline(area.x, area.bottom(), area.w, 1.0, tokens.outline_variant);
    text.draw(
        canvas,
        &format!("{} 根柱 · 对数频率分桶", scene.bars.len()),
        area.x,
        area.y - 6.0,
        scene.scale.caption,
        tokens.on_surface_variant,
    );
}

fn draw_list(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let body = scene.layout.body;
    canvas.fill_rect(body, tokens.surface);

    let visible = layout::visible_rows(&scene.layout);
    for row in 0..visible {
        let index = scene.scroll + row;
        let Some((title, subtitle)) = scene.rows.get(index) else {
            break;
        };
        let rect = layout::row_rect(&scene.layout, row);
        if rect.h < 2.0 {
            break;
        }
        let selected = index == scene.selected;
        if selected {
            canvas.fill_rounded_rect(
                rect.shrink(2.0),
                [scene.shape.small; 4],
                tokens.primary_container,
            );
        } else {
            if row % 2 == 1 {
                canvas.fill_rect(rect, tokens.surface_low.fade(0.5));
            }
            widget::feedback_overlay(
                canvas,
                rect,
                radius_all(scene.shape.small),
                tokens,
                scene.row_feedback.get(row),
            );
        }

        let fg = if selected {
            tokens.on_primary_container
        } else {
            tokens.on_surface
        };
        let dim = if selected {
            tokens.on_primary_container.fade(0.7)
        } else {
            tokens.on_surface_variant
        };

        let number = Rect::new(rect.x + 8.0, rect.y, 28.0, rect.h);
        text.draw_centered(
            canvas,
            &format!("{}", index + 1),
            number,
            scene.scale.caption,
            dim,
        );

        let main = Rect::new(rect.x + 40.0, rect.y + 6.0, (rect.w - 52.0).max(0.0), 20.0);
        text.draw_ellipsized(canvas, title, main, scene.scale.body, fg);

        let sub = Rect::new(rect.x + 40.0, rect.bottom() - 22.0, (rect.w - 52.0).max(0.0), 16.0);
        text.draw_ellipsized(canvas, subtitle, sub, scene.scale.caption, dim);
    }
}

fn draw_bar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let bar = scene.layout.bar;
    canvas.fill_rect(bar, tokens.surface_container);

    let progress = scene.layout.progress;
    canvas.fill_rect(progress, tokens.surface_highest);
    let filled = Rect::new(progress.x, progress.y, progress.w * scene.progress, progress.h);
    canvas.fill_rect(filled, scene.accent);
    let knob = progress.x + progress.w * scene.progress;
    canvas.fill_circle(knob, progress.center_y(), 5.0, scene.accent);

    let time = scene.layout.time;
    let left = Rect::new(time.x, time.y, time.w * 0.5, time.h);
    let right = Rect::new(time.x + time.w * 0.5, time.y, time.w * 0.5, time.h);
    text.draw_ellipsized(
        canvas,
        &format!("{} / {}", clock(scene.position), clock(scene.duration)),
        left,
        scene.scale.label_small,
        tokens.on_surface_variant,
    );
    let volume = format!("音量 {:.0}%", scene.volume * 100.0);
    let width = text.measure(&volume, scene.scale.label_small);
    text.draw(
        canvas,
        &volume,
        right.right() - width,
        right.y + (right.h + text.ascent(scene.scale.label_small) - text.descent(scene.scale.label_small)) * 0.5,
        scene.scale.label_small,
        tokens.on_surface_variant,
    );

    for (index, (control, rect)) in layout::control_rects(&scene.layout).into_iter().enumerate() {
        let active = control.active(scene.shuffle, scene.repeat);
        let primary = matches!(control, Control::Play);
        let (bg, fg) = if primary {
            (scene.accent, on_accent(tokens, scene.accent))
        } else if active {
            (tokens.primary_container, tokens.on_primary_container)
        } else {
            (tokens.surface_high, tokens.on_surface)
        };
        canvas.fill_rounded_rect(rect, [scene.shape.small; 4], bg);
        widget::feedback_overlay(
            canvas,
            rect,
            radius_all(scene.shape.small),
            tokens,
            scene.controls.get(index),
        );
        text.draw_centered(
            canvas,
            control.label(scene.state == PlayState::Playing),
            rect,
            scene.scale.caption,
            fg,
        );
    }

    let hint = format!(
        "{} · {}",
        scene.repeat.label(),
        if scene.shuffle { "随机" } else { "顺序" }
    );
    text.draw(
        canvas,
        &hint,
        layout::PAD,
        bar.bottom() - 8.0,
        scene.scale.caption,
        tokens.on_surface_variant,
    );
}

fn draw_message(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene, message: &str) {
    let tokens = scene.tokens;
    let body = scene.layout.body;
    let width = (text.measure(message, scene.scale.label_small) + 28.0).min(body.w - 2.0 * layout::PAD);
    if width <= 20.0 || body.h < 60.0 {
        return;
    }
    let rect = Rect::new(
        body.center_x() - width * 0.5,
        body.bottom() - 44.0,
        width,
        30.0,
    );
    canvas.fill_rounded_rect(rect, [scene.shape.small; 4], tokens.surface_highest);
    text.draw_centered(canvas, message, rect, scene.scale.label_small, tokens.on_surface);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use yl_core::config::Config;
    use yl_ui::MotionSpec;

    fn scene_parts() -> (Tokens, Shape, TypeScale, Layout) {
        let config = Config::default();
        let palette = yl_ui::palette_from(&config);
        (
            Tokens::from_palette(&palette),
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius),
            TypeScale::from_base(config.bar.font_size),
            layout::compute(900.0, 640.0),
        )
    }

    fn count_non_surface(canvas: &Canvas, surface: Color) -> usize {
        let mut count = 0;
        for y in 0..canvas.height() {
            for x in 0..canvas.width() {
                if canvas.pixel(x, y) != [surface.r, surface.g, surface.b, 255] {
                    count += 1;
                }
            }
        }
        count
    }

    #[test]
    fn every_tab_draws_something() {
        let (tokens, shape, scale, layout) = scene_parts();
        let mut text = TextEngine::new("sans", "monospace");
        let empty = FeedbackSet::new(MotionSpec::still());
        for tab in Tab::ALL {
            let mut canvas = Canvas::new(900, 640);
            let scene = Scene {
                tokens: &tokens,
                shape: &shape,
                scale,
                layout,
                tab,
                title: "晴天",
                subtitle: "周杰伦",
                state: PlayState::Playing,
                progress: 0.4,
                position: 60.0,
                duration: 150.0,
                volume: 0.7,
                bars: &[0.2, 0.6, 1.0, 0.4],
                peaks: &[0.3, 0.7, 1.0, 0.5],
                rows: &[("晴天".into(), "周杰伦".into())],
                selected: 0,
                scroll: 0,
                shuffle: true,
                repeat: Repeat::All,
                accent: tokens.primary,
                cover: None,
                message: Some("已切到下一首"),
                close: Feedback::REST,
                tabs: &[],
                controls: &empty,
                row_feedback: &empty,
            };
            draw(&mut canvas, &mut text, &scene);
            assert!(
                count_non_surface(&canvas, tokens.surface) > 500,
                "{:?} 视图应画出内容",
                tab
            );
        }
    }

    #[test]
    fn play_control_uses_accent_and_others_use_containers() {
        let (tokens, shape, scale, layout) = scene_parts();
        let mut canvas = Canvas::new(900, 640);
        let empty = FeedbackSet::new(MotionSpec::still());
        let scene = Scene {
            tokens: &tokens,
            shape: &shape,
            scale,
            layout,
            tab: Tab::Vinyl,
            title: "t",
            subtitle: "a",
            state: PlayState::Paused,
            progress: 0.0,
            position: 0.0,
            duration: 0.0,
            volume: 0.0,
            bars: &[],
            peaks: &[],
            rows: &[],
            selected: 0,
            scroll: 0,
            shuffle: false,
            repeat: Repeat::Off,
            accent: tokens.primary,
            cover: None,
            message: None,
            close: Feedback::REST,
            tabs: &[],
            controls: &empty,
            row_feedback: &empty,
        };
        let mut text = TextEngine::new("sans", "monospace");
        draw(&mut canvas, &mut text, &scene);

        let (_, play_rect) = layout::control_rects(&layout)[1];
        let px = canvas.pixel(
            (play_rect.x + 5.0) as u32,
            (play_rect.bottom() - 6.0) as u32,
        );
        let expected = tokens.primary;
        assert_eq!(px, [expected.r, expected.g, expected.b, 255]);
    }

    #[test]
    fn press_feedback_darkens_controls() {
        let (tokens, shape, scale, layout) = scene_parts();
        let mut text = TextEngine::new("sans", "monospace");
        let mut feedback = FeedbackSet::new(MotionSpec::still());
        feedback.sync(Control::ALL.len(), Some(0), Some(0), Instant::now());
        let rest = FeedbackSet::new(MotionSpec::still());

        let mut base = Scene {
            tokens: &tokens,
            shape: &shape,
            scale,
            layout,
            tab: Tab::Vinyl,
            title: "t",
            subtitle: "a",
            state: PlayState::Paused,
            progress: 0.0,
            position: 0.0,
            duration: 0.0,
            volume: 0.0,
            bars: &[],
            peaks: &[],
            rows: &[],
            selected: 0,
            scroll: 0,
            shuffle: false,
            repeat: Repeat::Off,
            accent: tokens.primary,
            cover: None,
            message: None,
            close: Feedback::REST,
            tabs: &[],
            controls: &rest,
            row_feedback: &rest,
        };
        let mut a = Canvas::new(900, 640);
        draw(&mut a, &mut text, &base);
        base.controls = &feedback;
        let mut b = Canvas::new(900, 640);
        draw(&mut b, &mut text, &base);

        let (_, rect) = layout::control_rects(&layout)[0];
        let (px, py) = ((rect.x + 5.0) as u32, (rect.bottom() - 6.0) as u32);
        assert_ne!(
            a.pixel(px, py),
            b.pixel(px, py),
            "按下状态层应改变控件像素"
        );
    }

    #[test]
    fn empty_scene_does_not_panic() {
        let (tokens, shape, scale, layout) = scene_parts();
        let mut canvas = Canvas::new(120, 100);
        let mut text = TextEngine::new("sans", "monospace");
        let empty = FeedbackSet::new(MotionSpec::still());
        let scene = Scene {
            tokens: &tokens,
            shape: &shape,
            scale,
            layout,
            tab: Tab::List,
            title: "",
            subtitle: "",
            state: PlayState::Stopped,
            progress: 0.0,
            position: 0.0,
            duration: 0.0,
            volume: 0.0,
            bars: &[],
            peaks: &[],
            rows: &[],
            selected: 0,
            scroll: 0,
            shuffle: false,
            repeat: Repeat::Off,
            accent: tokens.primary,
            cover: None,
            message: None,
            close: Feedback::REST,
            tabs: &[],
            controls: &empty,
            row_feedback: &empty,
        };
        draw(&mut canvas, &mut text, &scene);
    }

    #[test]
    fn cover_drawing_respects_circle_mask() {
        let image = Image {
            width: 4,
            height: 4,
            pixels: vec![200u8, 40, 40, 255].repeat(16),
        };
        let mut canvas = Canvas::new(100, 100);
        let dst = Rect::new(10.0, 10.0, 80.0, 80.0);
        draw_cover(&mut canvas, &image, dst, 40.0);
        assert_eq!(canvas.pixel(50, 50), [200, 40, 40, 255]);
        assert_eq!(canvas.pixel(11, 11), [0, 0, 0, 0], "圆角外应保持透明");
    }
}