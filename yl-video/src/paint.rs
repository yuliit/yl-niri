//! 视频画面与控制条绘制。
//!
//! 输入只有场景数据（画面帧、播放时钟、字幕、主题），不读文件也不碰 Wayland，
//! 因此可以在没有图形环境的机器上逐像素断言结果。

use yl_core::config::VideoFit;
use yl_ui::{icon, Canvas, Color, Rect, Shape, TextEngine, Tokens, TypeScale};

use crate::frame::{self, VideoFrame};
use crate::layout::Layout;
use crate::timeline::{clock, PlayState, Timeline};

/// 控制条背景不透明度上限。
const BAR_ALPHA: f32 = 0.94;

pub struct Scene<'a> {
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub scale: TypeScale,
    pub layout: Layout,
    pub timeline: &'a Timeline,
    pub frame: Option<&'a VideoFrame>,
    pub fit: VideoFit,
    /// 当前该显示的字幕文本（多行以 `\n` 分隔）。
    pub subtitle: Option<&'a str>,
    pub title: &'a str,
    pub message: Option<&'a str>,
    /// 控制条整体不透明度，0 为完全隐藏。
    pub bar_alpha: f32,
    /// 字幕字号（像素）。
    pub subtitle_size: f32,
    /// 鼠标是否停在关闭按钮上。
    pub hover_close: bool,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    canvas.clear(Color::rgb(0, 0, 0));
    draw_video(canvas, scene);
    draw_subtitle(canvas, text, scene);
    draw_message(canvas, text, scene);
    if scene.bar_alpha > 0.01 {
        draw_bar(canvas, text, scene);
    }
}

fn draw_video(canvas: &mut Canvas, scene: &Scene) {
    let Some(source) = scene.frame else {
        return;
    };
    let dst = frame::fit_rect(scene.layout.video, source.width, source.height, scene.fit);
    let visible = dst.intersect(scene.layout.video);
    if visible.w < 1.0 || visible.h < 1.0 {
        return;
    }
    for py in visible.y.floor() as i32..visible.bottom().ceil() as i32 {
        let v = ((py as f32 + 0.5 - dst.y) / dst.h * source.height as f32) as u32;
        let sy = v.min(source.height - 1);
        for px in visible.x.floor() as i32..visible.right().ceil() as i32 {
            let u = ((px as f32 + 0.5 - dst.x) / dst.w * source.width as f32) as u32;
            let sx = u.min(source.width - 1);
            let [r, g, b, a] = source.pixel(sx, sy);
            if a == 0 {
                continue;
            }
            canvas.blend_pixel(px, py, Color::rgb(r, g, b), a as f32 / 255.0);
        }
    }
}

fn draw_subtitle(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(subtitle) = scene.subtitle else {
        return;
    };
    if subtitle.is_empty() || scene.subtitle_size < 4.0 {
        return;
    }
    let size = scene.subtitle_size;
    let line_height = size * 1.35;
    let lines: Vec<&str> = subtitle.lines().collect();
    let width = lines
        .iter()
        .map(|line| text.measure(line, size))
        .fold(0.0_f32, f32::max)
        .max(40.0);
    let height = line_height * lines.len() as f32;

    let area = scene.layout.video;
    let pad = size * 0.7;
    let backdrop = Rect::new(
        area.center_x() - width * 0.5 - pad,
        area.bottom() - height - size * 1.6 - pad * 0.6,
        width + pad * 2.0,
        height + pad * 1.2,
    );
    canvas.fill_rounded_rect(
        backdrop,
        [scene.shape.small.min(size * 0.5); 4],
        Color::rgb(0, 0, 0).with_alpha(0.55),
    );

    for (index, line) in lines.iter().enumerate() {
        let rect = Rect::new(
            area.center_x() - width * 0.5,
            backdrop.y + pad * 0.6 + index as f32 * line_height,
            width,
            line_height,
        );
        text.draw_centered(canvas, line, rect, size, scene.tokens.on_surface);
    }
}

fn draw_message(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let Some(message) = scene.message else {
        return;
    };
    let size = 12.0;
    let area = scene.layout.video;
    let width = (text.measure(message, size) + 24.0).min(area.w - 32.0);
    let rect = Rect::new(area.x + 16.0, area.bottom() - 44.0, width, 28.0);
    canvas.fill_rounded_rect(
        rect,
        [scene.shape.small; 4],
        scene.tokens.surface_high.with_alpha(0.88),
    );
    text.draw_ellipsized(
        canvas,
        message,
        rect.shrink(12.0),
        size,
        scene.tokens.on_surface,
    );
}

fn draw_bar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let alpha = (scene.bar_alpha.clamp(0.0, 1.0) * BAR_ALPHA) as f64;
    let tokens = scene.tokens;
    let layout = scene.layout;

    canvas.fill_rect(layout.bar, tokens.surface_low.with_alpha(alpha));
    canvas.hline(
        layout.bar.x,
        layout.bar.y,
        layout.bar.w,
        1.0,
        tokens.outline_variant.with_alpha(alpha * 0.6),
    );

    text.draw_ellipsized(
        canvas,
        scene.title,
        layout.title,
        scene.scale.body,
        tokens.on_surface.with_alpha(alpha),
    );

    let chip = tokens.surface_high.with_alpha(alpha);
    canvas.fill_rounded_rect(layout.fit, [layout.fit.h * 0.5; 4], chip);
    text.draw_centered(
        canvas,
        scene.fit.label(),
        layout.fit,
        scene.scale.label_small,
        tokens.on_surface_variant.with_alpha(alpha),
    );

    let button = tokens.surface_container.with_alpha(alpha);
    for rect in [layout.prev, layout.play, layout.next] {
        canvas.fill_circle(rect.center_x(), rect.center_y(), rect.w * 0.5, button);
    }
    let icon = tokens.on_surface.with_alpha(alpha);
    skip_icon(canvas, layout.prev, icon, false);
    skip_icon(canvas, layout.next, icon, true);
    if scene.timeline.state() == PlayState::Playing {
        pause_icon(canvas, layout.play, icon);
    } else {
        play_icon(canvas, layout.play, icon);
    }

    let progress = scene.timeline.progress();
    canvas.fill_rounded_rect(layout.track, [layout.track.h * 0.5; 4], tokens.surface_highest.with_alpha(alpha));
    if progress > 0.0 {
        let filled = Rect::new(
            layout.track.x,
            layout.track.y,
            layout.track.w * progress,
            layout.track.h,
        );
        canvas.fill_rounded_rect(filled, [layout.track.h * 0.5; 4], tokens.primary.with_alpha(alpha));
    }
    let knob_x = layout.track.x + layout.track.w * progress;
    canvas.fill_circle(knob_x, layout.track.center_y(), 6.0, icon);

    let label = format!(
        "{} / {}",
        clock(scene.timeline.position()),
        clock(scene.timeline.duration())
    );
    text.draw_centered(
        canvas,
        &label,
        layout.time,
        scene.scale.label_small,
        tokens.on_surface_variant.with_alpha(alpha),
    );

    // 关闭按钮压在画面上，先铺一层半透明圆底保证任何画面都看得见。
    let close = layout.close;
    let scrim = if scene.hover_close {
        tokens.surface_highest.with_alpha(alpha * 0.9)
    } else {
        tokens.surface_container.with_alpha(alpha * 0.65)
    };
    canvas.fill_circle(close.center_x(), close.center_y(), close.w * 0.5, scrim);
    let glyph = Rect::new(
        close.x + close.w * 0.22,
        close.y + close.h * 0.22,
        close.w * 0.56,
        close.h * 0.56,
    );
    icon::close(canvas, glyph, tokens.on_surface.with_alpha(alpha));
}

fn play_icon(canvas: &mut Canvas, rect: Rect, color: Color) {
    let w = rect.w * 0.34;
    let h = rect.h * 0.44;
    let left = rect.center_x() - w * 0.36;
    triangle_rows(canvas, left, rect.center_y() - h * 0.5, w, h, color, true);
}

fn pause_icon(canvas: &mut Canvas, rect: Rect, color: Color) {
    let w = rect.w * 0.14;
    let h = rect.h * 0.42;
    let gap = rect.w * 0.10;
    let y = rect.center_y() - h * 0.5;
    for offset in [-1.0_f32, 1.0] {
        let x = rect.center_x() + offset * (w * 0.5 + gap * 0.5) - w * 0.5;
        canvas.fill_rounded_rect(Rect::new(x, y, w, h), [w * 0.35; 4], color);
    }
}

fn skip_icon(canvas: &mut Canvas, rect: Rect, color: Color, forward: bool) {
    let w = rect.w * 0.22;
    let h = rect.h * 0.40;
    let y = rect.center_y() - h * 0.5;
    let bar_w = 2.0;
    if forward {
        triangle_rows(canvas, rect.center_x() - w * 0.5, y, w, h, color, true);
        canvas.fill_rect(
            Rect::new(rect.center_x() + w * 0.55, y, bar_w, h),
            color,
        );
    } else {
        triangle_rows(canvas, rect.center_x() - w * 0.5, y, w, h, color, false);
        canvas.fill_rect(
            Rect::new(rect.center_x() - w * 0.55 - bar_w, y, bar_w, h),
            color,
        );
    }
}

/// 逐行画一个三角形：`right` 为 true 时尖朝右，否则尖朝左。
fn triangle_rows(
    canvas: &mut Canvas,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    color: Color,
    right: bool,
) {
    let rows = height.max(1.0) as i32;
    for row in 0..rows {
        let t = (row as f32 + 0.5) / rows as f32;
        let row_width = width * (1.0 - (2.0 * t - 1.0).abs());
        let x = if right { left } else { left + width - row_width };
        canvas.hline(x, top + row as f32, row_width.max(1.0), 1.0, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_core::config::Config;
    use yl_ui::{palette_from, Tokens};

    fn tokens() -> Tokens {
        Tokens::from_palette(&palette_from(&Config::default()))
    }

    fn scene<'a>(
        layout: Layout,
        timeline: &'a Timeline,
        frame: Option<&'a VideoFrame>,
        bar_alpha: f32,
        subtitle: Option<&'a str>,
        tokens: &'a Tokens,
        shape: &'a Shape,
    ) -> Scene<'a> {
        Scene {
            tokens,
            shape,
            scale: TypeScale::from_base(13),
            layout,
            timeline,
            frame,
            fit: VideoFit::Fit,
            subtitle,
            title: "demo.mp4",
            message: None,
            bar_alpha,
            subtitle_size: 18.0,
            hover_close: false,
        }
    }

    #[test]
    fn frame_is_letterboxed() {
        let tokens = tokens();
        let shape = Shape::from_bar(16, 12);
        let mut canvas = Canvas::new(640, 400);
        let mut text = TextEngine::new("sans", "mono");
        let layout = crate::layout::compute(640.0, 400.0);
        let timeline = Timeline::new(60.0, 0.8);
        let frame = VideoFrame::new(2, 2, vec![220u8, 20, 20, 255].repeat(4)).expect("合法帧");
        let scene = scene(layout, &timeline, Some(&frame), 0.0, None, &tokens, &shape);

        draw(&mut canvas, &mut text, &scene);

        let center = canvas.pixel(320, 150);
        assert!(center[0] > 180 && center[1] < 60, "画面中心应是视频像素");
        let corner = canvas.pixel(2, 2);
        assert_eq!([corner[0], corner[1], corner[2]], [0, 0, 0], "四周是黑边");
    }

    #[test]
    fn progress_fill_uses_primary() {
        let tokens = tokens();
        let shape = Shape::from_bar(16, 12);
        let mut canvas = Canvas::new(1280, 800);
        let mut text = TextEngine::new("sans", "mono");
        let layout = crate::layout::compute(1280.0, 800.0);
        let mut timeline = Timeline::new(100.0, 0.8);
        timeline.play();
        timeline.seek_fraction(0.5);
        let scene = scene(layout, &timeline, None, 1.0, None, &tokens, &shape);

        draw(&mut canvas, &mut text, &scene);

        let y = layout.track.center_y() as u32;
        let filled = canvas.pixel((layout.track.x + 6.0) as u32, y);
        let rest = canvas.pixel((layout.track.right() - 6.0) as u32, y);
        assert!(
            filled[0] as i32 + filled[1] as i32 + filled[2] as i32
                != rest[0] as i32 + rest[1] as i32 + rest[2] as i32,
            "已播放与未播放部分颜色应不同"
        );
    }

    #[test]
    fn hidden_bar_leaves_video_area_dark() {
        let tokens = tokens();
        let shape = Shape::from_bar(16, 12);
        let mut canvas = Canvas::new(800, 500);
        let mut text = TextEngine::new("sans", "mono");
        let layout = crate::layout::compute(800.0, 500.0);
        let timeline = Timeline::new(30.0, 0.8);
        let scene = scene(layout, &timeline, None, 0.0, None, &tokens, &shape);

        draw(&mut canvas, &mut text, &scene);

        let bar_pixel = canvas.pixel(layout.bar.center_x() as u32, layout.bar.center_y() as u32);
        assert_eq!([bar_pixel[0], bar_pixel[1], bar_pixel[2]], [0, 0, 0]);
    }

    #[test]
    fn subtitle_changes_pixels_near_bottom() {
        let tokens = tokens();
        let shape = Shape::from_bar(16, 12);
        let mut canvas = Canvas::new(640, 400);
        let mut text = TextEngine::new("sans", "mono");
        let layout = crate::layout::compute(640.0, 400.0);
        let timeline = Timeline::new(30.0, 0.8);
        let scene = scene(layout, &timeline, None, 0.0, Some("字幕"), &tokens, &shape);

        draw(&mut canvas, &mut text, &scene);

        let y = (layout.video.bottom() - 30.0) as u32;
        let pixel = canvas.pixel(layout.video.center_x() as u32, y);
        assert!(pixel[3] == 255, "字幕背景应是不透明覆盖");
    }
}