//! 视频画面与控制条绘制。
//!
//! 输入只有场景数据（画面帧、播放时钟、字幕、主题），不读文件也不碰 Wayland，
//! 因此可以在没有图形环境的机器上逐像素断言结果。

use yl_core::config::VideoFit;
use yl_ui::chrome::{self, Chrome, ChromeScene, ChromeSpec};
use yl_ui::style::Spacing;
use yl_ui::{
    icon, widget, Canvas, Color, Feedback, FeedbackSet, Rect, Shape,
    TextEngine, Tokens, TypeScale,
};

use crate::frame::{self, VideoFrame};
use crate::layout::{Control, Layout};
use crate::timeline::{clock, PlayState, Timeline};

/// 控制条背景不透明度上限。压到 0.86 是为了让画面从控制条后面透出来，
/// 控制条因此读成一块压在画面上的玻璃，而不是一条贴死的黑边。
const BAR_ALPHA: f32 = 0.86;

/// 整窗玻璃底的不透明度与颗粒强度，与其它整窗组件共用同一份定义。
pub use yl_ui::style::{WINDOW_ALPHA, WINDOW_GRAIN};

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
    /// 顶栏副标题：播放状态与分辨率，和音乐播放器的「状态 · 副标题」同构。
    pub info: Option<&'a str>,
    pub message: Option<&'a str>,
    /// 控制条整体不透明度，0 为完全隐藏。
    pub bar_alpha: f32,
    /// 字幕字号（像素）。
    pub subtitle_size: f32,
    /// 关闭按钮的交互反馈进度。
    pub close: Feedback,
    /// 控制条按钮的悬停 / 按下进度，按 [`Control::index`] 索引。
    pub controls: &'a FeedbackSet,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    // 和音乐播放器一样先铺整窗玻璃：画面之外的留白处透出桌面壁纸，
    // 而不是一块死黑的底。画面本身不透明，盖在玻璃之上。
    canvas.clear(Color::TRANSPARENT);
    widget::window_glass(
        canvas,
        canvas.bounds(),
        scene.tokens,
        WINDOW_ALPHA,
        WINDOW_GRAIN,
    );
    draw_video(canvas, scene);
    draw_subtitle(canvas, text, scene);
    draw_message(canvas, text, scene);
    if scene.bar_alpha > 0.01 {
        draw_bar(canvas, text, scene);
    }
    // 顶栏最后画：它压在整窗玻璃之上，是窗口最靠前的一层。
    draw_top(canvas, text, scene);
}

/// 顶栏：与其它组件共用 [`yl_ui::chrome`] 的外壳，标题、副标题、关闭按钮
/// 因此和设置、终端、音乐播放器完全同源。
fn draw_top(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let chrome = Chrome::compute(
        scene.layout.top,
        ChromeSpec::new(&Spacing::standard(), &scene.scale)
            .with_height(scene.layout.top.h),
    );
    chrome::draw(
        canvas,
        text,
        &chrome,
        &ChromeScene {
            title: scene.title,
            subtitle: scene.info,
            close: scene.close,
            tokens: scene.tokens,
            shape: scene.shape,
            scale: &scene.scale,
        },
    );
}

fn draw_video(canvas: &mut Canvas, scene: &Scene) {
    let Some(source) = scene.frame else {
        return;
    };
    let dst = frame::fit_rect(
        scene.layout.video,
        source.width,
        source.height,
        scene.fit,
    );
    let visible = dst.intersect(scene.layout.video);
    if visible.w < 1.0 || visible.h < 1.0 {
        return;
    }
    for py in visible.y.floor() as i32..visible.bottom().ceil() as i32 {
        let v =
            ((py as f32 + 0.5 - dst.y) / dst.h * source.height as f32) as u32;
        let sy = v.min(source.height - 1);
        for px in visible.x.floor() as i32..visible.right().ceil() as i32 {
            let u = ((px as f32 + 0.5 - dst.x) / dst.w * source.width as f32)
                as u32;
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
    // 提示和音乐播放器用同一块玻璃底板：胶囊 + 高光渐变 + 颗粒。
    widget::glass(
        canvas,
        rect,
        scene.tokens,
        scene.shape.pill(rect.h),
        scene.tokens.surface_high.with_alpha(0.88),
        0.06,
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

    // 控制条是一块压在画面上的玻璃：上沿带高光渐变，再叠颗粒，
    // 上边框只留一道极淡的分界线，不再用整条实心色块盖住画面。
    let top = tokens
        .surface_low
        .lerp(tokens.glass_highlight, 0.06)
        .with_alpha(alpha);
    canvas.fill_rounded_rect_gradient(
        layout.bar,
        [0.0; 4],
        top,
        tokens.surface_low.with_alpha(alpha),
    );
    // 与音乐播放条同一套材质：雾面罩 + 颗粒 + 顶部折射光。
    // 三者的强度都要跟着 `bar_alpha` 一起衰减，否则控制条淡出时
    // 会留下一层不动的白雾和一条亮线。
    let fade = scene.bar_alpha.clamp(0.0, 1.0) as f64;
    canvas
        .fill_rect(layout.bar, tokens.glass_highlight.with_alpha(0.07 * fade));
    canvas.grain(layout.bar, [0.0; 4], 0.03 * fade as f32);
    canvas.fill_rect(
        Rect::new(layout.bar.x, layout.bar.y, layout.bar.w, 1.5),
        tokens.glass_highlight.with_alpha(alpha * 0.26),
    );

    let chip = tokens.surface_high.with_alpha(alpha);
    let radii = [layout.fit.h * 0.5; 4];
    canvas.fill_rounded_rect(layout.fit, radii, chip);
    let fit_fb = scene.controls.get(Control::Fit.index());
    if fit_fb.hover > 0.0 || fit_fb.press > 0.0 {
        let overlay = tokens
            .feedback_layer(
                tokens.on_surface_variant,
                fit_fb.hover,
                fit_fb.press,
            )
            .fade(alpha);
        canvas.fill_rounded_rect(layout.fit, radii, overlay);
    }
    text.draw_centered(
        canvas,
        scene.fit.label(),
        layout.fit,
        scene.scale.label_small,
        tokens.on_surface_variant.with_alpha(alpha),
    );

    let button = tokens.surface_container.with_alpha(alpha);
    for control in [Control::Prev, Control::Play, Control::Next] {
        let rect = control_rect(&layout, control);
        // 播放键用主色实心圆做唯一焦点，前后切换保持表面色圆底：
        // 三个键形状相同、只有主键更亮，视线自然落在播放上。
        let bg = match control {
            Control::Play => tokens.primary.with_alpha(alpha),
            _ => button,
        };
        canvas.fill_circle(rect.center_x(), rect.center_y(), rect.w * 0.5, bg);
        let fb = scene.controls.get(control.index());
        if fb.hover > 0.0 || fb.press > 0.0 {
            let overlay = tokens
                .feedback_layer(tokens.on_surface, fb.hover, fb.press)
                .fade(alpha);
            canvas.fill_circle(
                rect.center_x(),
                rect.center_y(),
                rect.w * 0.5,
                overlay,
            );
        }
    }
    let icon_color = tokens.on_surface.with_alpha(alpha);
    let play_color = tokens.on_primary.with_alpha(alpha);
    let glyph = |rect: Rect| rect.shrink(rect.w * 0.28);
    icon::skip(canvas, glyph(layout.prev), false, icon_color);
    icon::skip(canvas, glyph(layout.next), true, icon_color);
    match scene.timeline.state() == PlayState::Playing {
        true => icon::pause(canvas, glyph(layout.play), play_color),
        false => icon::play(canvas, glyph(layout.play), play_color),
    }

    let progress = scene.timeline.progress();
    let track_radii = [layout.track.h * 0.5; 4];
    canvas.fill_rounded_rect(
        layout.track,
        track_radii,
        tokens.surface_highest.with_alpha(alpha),
    );
    if progress > 0.0 {
        let filled = Rect::new(
            layout.track.x,
            layout.track.y,
            (layout.track.w * progress).max(layout.track.h),
            layout.track.h,
        );
        canvas.fill_rounded_rect(
            filled,
            track_radii,
            tokens.primary.with_alpha(alpha),
        );
    }
    let knob_x = layout.track.x + layout.track.w * progress;
    canvas.fill_circle(
        knob_x,
        layout.track.center_y(),
        layout.track.h * 1.1,
        tokens.primary.with_alpha(alpha),
    );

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
}

/// 控制条按钮对应的矩形，供绘制与反馈共用。
fn control_rect(layout: &Layout, control: Control) -> Rect {
    match control {
        Control::Prev => layout.prev,
        Control::Play => layout.play,
        Control::Next => layout.next,
        Control::Fit => layout.fit,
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
            info: Some("播放 · 1920×1080"),
            message: None,
            bar_alpha,
            subtitle_size: 18.0,
            close: Feedback::REST,
            controls: idle_controls(),
        }
    }

    /// 全部控件静止的进度集，供不关心交互的像素用例使用。
    fn idle_controls() -> &'static FeedbackSet {
        use std::sync::OnceLock;
        static SET: OnceLock<FeedbackSet> = OnceLock::new();
        SET.get_or_init(|| {
            let mut set = FeedbackSet::new(yl_ui::MotionSpec::still());
            set.sync(
                crate::layout::CONTROL_COUNT,
                None,
                None,
                std::time::Instant::now(),
            );
            set
        })
    }

    #[test]
    fn frame_is_letterboxed() {
        let tokens = tokens();
        let shape = Shape::from_bar(16, 12);
        let mut canvas = Canvas::new(640, 400);
        let mut text = TextEngine::new("sans", "mono");
        let layout = crate::layout::compute(640.0, 400.0);
        let timeline = Timeline::new(60.0, 0.8);
        let frame = VideoFrame::new(2, 2, vec![220u8, 20, 20, 255].repeat(4))
            .expect("合法帧");
        let scene =
            scene(layout, &timeline, Some(&frame), 0.0, None, &tokens, &shape);

        draw(&mut canvas, &mut text, &scene);

        let center = canvas.pixel(320, 150);
        assert!(center[0] > 180 && center[1] < 60, "画面中心应是视频像素");
        let corner = canvas.pixel(2, 2);
        assert!(
            corner[3] > 0 && corner[3] < 255,
            "四周留白是半透明玻璃，桌面壁纸从这里透出来"
        );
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

        let bar_pixel = canvas
            .pixel(layout.bar.center_x() as u32, layout.bar.center_y() as u32);
        assert!(
            bar_pixel[3] < 255,
            "控制条隐藏后露出整窗玻璃，不再是一块不透明的黑底"
        );
    }

    #[test]
    fn subtitle_changes_pixels_near_bottom() {
        let tokens = tokens();
        let shape = Shape::from_bar(16, 12);
        let mut canvas = Canvas::new(640, 400);
        let mut text = TextEngine::new("sans", "mono");
        let layout = crate::layout::compute(640.0, 400.0);
        let timeline = Timeline::new(30.0, 0.8);
        let plain_scene =
            scene(layout, &timeline, None, 0.0, None, &tokens, &shape);
        let scene =
            scene(layout, &timeline, None, 0.0, Some("字幕"), &tokens, &shape);

        draw(&mut canvas, &mut text, &scene);

        let y = (layout.video.bottom() - 30.0) as u32;
        let x = layout.video.center_x() as u32;
        let with_subtitle = canvas.pixel(x, y);

        let mut plain_canvas = Canvas::new(640, 400);
        draw(&mut plain_canvas, &mut text, &plain_scene);
        let without_subtitle = plain_canvas.pixel(x, y);

        assert!(
            with_subtitle != without_subtitle,
            "字幕应当改变画面底部的像素"
        );
    }
}
