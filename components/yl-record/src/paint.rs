//! 录屏 HUD 绘制：状态灯、状态文字、计时、格式标签与暂停 / 停止按钮。
//!
//! 输入只有场景数据（会话阶段、计时、主题），不碰进程也不碰 Wayland，
//! 因此可以在没有图形环境的机器上逐像素断言结果。

use yl_core::config::RecordFormat;
use yl_ui::{
    icon, widget, Canvas, Color, Feedback, FeedbackSet, Rect, Shape,
    TextEngine, Tokens, TypeRole, TypeScale,
};

use crate::layout::{Button, Layout};
use crate::session::{clock, State};

pub struct Scene<'a> {
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub scale: TypeScale,
    pub layout: Layout,
    pub state: State,
    pub elapsed: f64,
    pub countdown: f64,
    /// 红灯呼吸相位，0..1。
    pub pulse: f32,
    pub format: RecordFormat,
    pub message: Option<&'a str>,
    pub buttons: &'a FeedbackSet,
    pub close: Feedback,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    canvas.clear(Color::TRANSPARENT);
    // HUD 整块是一枚浮层：底板与面板浮层共用同一份实现、同一个圆角。
    // 底色跟着全局材质走，透明时能看见底下的画面。
    let bounds = canvas.bounds();
    widget::glass(
        canvas,
        bounds,
        widget::radius(bounds.w, bounds.h),
        scene.tokens.surface_low,
    );
    draw_state(canvas, text, scene);
    draw_format(canvas, text, scene);
    draw_timer(canvas, text, scene);
    draw_buttons(canvas, scene);
    draw_close(canvas, scene);
}

fn draw_close(canvas: &mut Canvas, scene: &Scene) {
    // 与其它窗口共用同一个图标按钮原语，悬停 / 按下反馈浓度完全一致。
    let content = widget::icon_button_feedback(
        canvas,
        scene.layout.close,
        scene.tokens,
        scene.close,
    );
    icon::close(canvas, content, scene.tokens.on_surface_variant);
}

fn dot_color(tokens: &Tokens, state: State) -> Color {
    match state {
        State::Recording => tokens.error,
        State::Paused => tokens.tertiary,
        State::CountingDown => tokens.primary,
        State::Idle => tokens.outline_variant,
    }
}

fn draw_state(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let dot = scene.layout.dot;
    let color = dot_color(tokens, scene.state);

    canvas.fill_circle(dot.center_x(), dot.center_y(), dot.w * 0.5, color);
    if scene.state == State::Recording {
        let pulse = scene.pulse.clamp(0.0, 1.0);
        canvas.fill_ring(
            dot.center_x(),
            dot.center_y(),
            dot.w * 0.5,
            dot.w * 0.5 + 2.5 * pulse,
            color.with_alpha(0.30 * f64::from(pulse)),
        );
    }

    let label = match scene.state {
        State::CountingDown => format!(
            "{} {:.0}",
            scene.state.label(),
            scene.countdown.max(0.0).ceil()
        ),
        _ => scene.state.label().to_string(),
    };
    text.draw_ellipsized(
        canvas,
        &label,
        scene.layout.state,
        scene.scale.role(TypeRole::Body),
        tokens.on_surface,
    );
}

fn draw_format(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let rect = scene.layout.format;
    // 格式标签是非交互胶囊，交给统一标签原语，与其它窗口的小块文字底色同源。
    let content = widget::badge(canvas, rect, tokens.surface_high, scene.shape);
    text.draw_centered(
        canvas,
        scene.format.label(),
        content,
        scene.scale.role(TypeRole::Caption),
        tokens.on_surface_variant,
    );
}

fn draw_timer(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    if let Some(message) = scene.message {
        let rect = scene.layout.timer;
        // 提示文字同样是一枚非交互标签，与格式标签共用同一份底色与圆角。
        let content =
            widget::badge(canvas, rect, tokens.surface_high, scene.shape);
        text.draw_ellipsized(
            canvas,
            message,
            content,
            scene.scale.role(TypeRole::BodySmall),
            tokens.on_surface_variant,
        );
        return;
    }
    text.draw_ellipsized(
        canvas,
        &clock(scene.elapsed),
        scene.layout.timer,
        scene.scale.role(TypeRole::Metric),
        tokens.on_surface,
    );
}

fn draw_buttons(canvas: &mut Canvas, scene: &Scene) {
    let tokens = scene.tokens;
    // 两个按钮都是「中性容器 + 图标」的圆形图标按钮，直接交给统一按钮原语，
    // 底色、悬停 / 按下浓度与其它窗口的按钮完全同源。
    for (rect, button) in [
        (scene.layout.pause, Button::Pause),
        (scene.layout.stop, Button::Stop),
    ] {
        widget::button_feedback(
            canvas,
            rect,
            tokens,
            scene.shape,
            widget::ButtonVariant::Neutral,
            scene.buttons.get(button.index()),
        );
    }

    let icon = tokens.on_surface;
    if scene.state == State::Recording {
        pause_icon(canvas, scene.layout.pause, icon);
    } else {
        play_icon(canvas, scene.layout.pause, icon);
    }
    stop_icon(canvas, scene.layout.stop, tokens.error);
}

fn play_icon(canvas: &mut Canvas, rect: Rect, color: Color) {
    let w = rect.w * 0.30;
    let h = rect.h * 0.42;
    let left = rect.center_x() - w * 0.30;
    triangle_rows(canvas, left, rect.center_y() - h * 0.5, w, h, color);
}

fn pause_icon(canvas: &mut Canvas, rect: Rect, color: Color) {
    let w = rect.w * 0.12;
    let h = rect.h * 0.38;
    let gap = rect.w * 0.10;
    let y = rect.center_y() - h * 0.5;
    for offset in [-1.0_f32, 1.0] {
        let x = rect.center_x() + offset * (w * 0.5 + gap * 0.5) - w * 0.5;
        canvas.fill_rounded_rect(Rect::new(x, y, w, h), [w * 0.35; 4], color);
    }
}

fn stop_icon(canvas: &mut Canvas, rect: Rect, color: Color) {
    let side = rect.w.min(rect.h) * 0.34;
    let square = Rect::new(
        rect.center_x() - side * 0.5,
        rect.center_y() - side * 0.5,
        side,
        side,
    );
    canvas.fill_rounded_rect(square, [2.0; 4], color);
}

/// 逐行画一个尖朝右的三角形。
fn triangle_rows(
    canvas: &mut Canvas,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    color: Color,
) {
    let rows = height.max(1.0) as i32;
    for row in 0..rows {
        let t = (row as f32 + 0.5) / rows as f32;
        let row_width = width * (1.0 - (2.0 * t - 1.0).abs());
        canvas.hline(left, top + row as f32, row_width.max(1.0), 1.0, color);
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
        state: State,
        elapsed: f64,
        countdown: f64,
        pulse: f32,
        message: Option<&'a str>,
        tokens: &'a Tokens,
        shape: &'a Shape,
    ) -> Scene<'a> {
        Scene {
            tokens,
            shape,
            scale: TypeScale::from_base(13),
            layout: crate::layout::compute(360.0, 106.0),
            state,
            elapsed,
            countdown,
            pulse,
            format: RecordFormat::Mp4,
            message,
            buttons: rest(),
            close: Feedback::REST,
        }
    }

    /// 静止态反馈集：绘制结果应与旧的布尔接口完全一致。
    fn rest() -> &'static FeedbackSet {
        use std::sync::OnceLock;
        static REST: OnceLock<FeedbackSet> = OnceLock::new();
        REST.get_or_init(|| FeedbackSet::new(yl_ui::MotionSpec::still()))
    }

    #[test]
    fn recording_dot_is_red() {
        let tokens = tokens();
        let shape = Shape::from_bar(16, 12);
        let mut canvas = Canvas::new(360, 106);
        let mut text = TextEngine::new("sans", "mono");
        let scene =
            scene(State::Recording, 3.0, 0.0, 0.5, None, &tokens, &shape);

        draw(&mut canvas, &mut text, &scene);

        let dot = scene.layout.dot;
        let pixel = canvas.pixel(dot.center_x() as u32, dot.center_y() as u32);
        assert_eq!(
            [pixel[0], pixel[1], pixel[2]],
            [tokens.error.r, tokens.error.g, tokens.error.b],
            "录制中应是红灯"
        );
    }

    #[test]
    fn idle_dot_is_not_red() {
        let tokens = tokens();
        let shape = Shape::from_bar(16, 12);
        let mut canvas = Canvas::new(360, 106);
        let mut text = TextEngine::new("sans", "mono");
        let scene = scene(State::Idle, 0.0, 0.0, 0.0, None, &tokens, &shape);

        draw(&mut canvas, &mut text, &scene);

        let dot = scene.layout.dot;
        let pixel = canvas.pixel(dot.center_x() as u32, dot.center_y() as u32);
        assert_eq!(
            [pixel[0], pixel[1], pixel[2]],
            [
                tokens.outline_variant.r,
                tokens.outline_variant.g,
                tokens.outline_variant.b
            ],
            "空闲时是中性灯"
        );
    }

    #[test]
    fn stop_icon_uses_error_color() {
        let tokens = tokens();
        let shape = Shape::from_bar(16, 12);
        let mut canvas = Canvas::new(360, 106);
        let mut text = TextEngine::new("sans", "mono");
        let scene =
            scene(State::Recording, 1.0, 0.0, 0.0, None, &tokens, &shape);

        draw(&mut canvas, &mut text, &scene);

        let stop = scene.layout.stop;
        let pixel =
            canvas.pixel(stop.center_x() as u32, stop.center_y() as u32);
        assert_eq!(
            [pixel[0], pixel[1], pixel[2]],
            [tokens.error.r, tokens.error.g, tokens.error.b]
        );
    }

    #[test]
    fn message_replaces_timer() {
        let tokens = tokens();
        let shape = Shape::from_bar(16, 12);
        let mut canvas = Canvas::new(360, 106);
        let mut text = TextEngine::new("sans", "mono");
        let scene = scene(
            State::Idle,
            0.0,
            0.0,
            0.0,
            Some("已保存到 ~/Videos/Recordings"),
            &tokens,
            &shape,
        );

        draw(&mut canvas, &mut text, &scene);

        let timer = scene.layout.timer;
        let pixel = canvas.pixel(timer.x as u32 + 2, timer.center_y() as u32);
        assert_eq!(
            [pixel[0], pixel[1], pixel[2]],
            [
                tokens.surface_high.r,
                tokens.surface_high.g,
                tokens.surface_high.b
            ],
            "消息应画在计时区"
        );
    }
}
