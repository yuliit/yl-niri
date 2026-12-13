//! yl-niri 的 Material 3 软件渲染层。
//!
//! 这一层只做「把数据画成像素」，不碰 Wayland、不碰文件、不起线程：
//!
//! - [`paint`] 是画布与图元，输出 RGBA8888，可逐像素断言；
//! - [`text`] 用 `fontdue` 光栅化字形，带字形缓存；
//! - [`style`] 把派生配置里的十六进制色变成 M3 令牌；
//! - [`config`] 负责读 `generated/`，缺失时用默认配置现场渲染一份；
//! - [`icon`] 用几何图元画状态栏图标，不依赖图标字体。
//!
//! 组件（`yl-bar` / `yl-notify` / `yl-panel`）只需组合这几块，再把画布交给
//! `yl-wayland` 上传到 `wl_shm`。

pub mod chrome;
pub mod config;
pub mod geom;
pub mod hit;
pub mod icon;
pub mod layer;
pub mod motion;
pub mod paint;
pub mod style;
pub mod text;
pub mod widget;

pub use chrome::{Chrome, ChromeScene, ChromeSpec};
pub use config::{load_bar, load_config, load_notify, load_term, palette_from};
pub use geom::{Align, Insets, Radii, Rect, radius_all, radius_pill};
pub use layer::{Layer, LayerCache};
pub use motion::{
    Easing, Feedback, FeedbackSet, FrameDriver, HoverSet, Interpolate, MotionSpec, Spring, Tween,
};
pub use paint::{Canvas, Color};
pub use style::{Elevation, InteractionState, Shadow, Shape, Spacing, Tokens, TypeScale};
pub use text::{Layout, LayoutItem, TextEngine};
pub use widget::{ButtonVariant, WidgetState};

/// 由派生配置里的字体名创建文本引擎，字体缺失时降级为不绘制但可测量。
pub fn text_engine(bar: &yl_core::generated::BarFile) -> TextEngine {
    let config = load_config();
    TextEngine::new(&bar.font, &config.term.font)
}

/// 同上，但直接给定正文字体名；通知与面板这类派生文件只带一个字体字段。
pub fn text_engine_for(font: &str) -> TextEngine {
    let config = load_config();
    TextEngine::new(font, &config.term.font)
}

/// 一帧画面的公共外壳：画布 + 文本引擎 + 令牌。
pub struct Frame {
    pub canvas: Canvas,
    pub text: TextEngine,
    pub tokens: Tokens,
    driver: FrameDriver,
}

/// 默认帧率：浮层类表面按 120 Hz 采样，稳定后自然停帧。
const DEFAULT_FPS: u32 = 120;

impl Frame {
    pub fn new(width: u32, height: u32, tokens: Tokens, text: TextEngine) -> Self {
        Self {
            canvas: Canvas::new(width, height),
            text,
            tokens,
            driver: FrameDriver::new(DEFAULT_FPS),
        }
    }

    /// 指定采样率的构造方式，低刷新屏或省电模式可以降档。
    pub fn with_fps(width: u32, height: u32, tokens: Tokens, text: TextEngine, fps: u32) -> Self {
        let mut frame = Self::new(width, height, tokens, text);
        frame.driver.set_fps(fps);
        frame
    }

    pub fn driver(&self) -> &FrameDriver {
        &self.driver
    }

    /// 状态变了（悬停、选中、数据刷新），至少再画一帧。
    pub fn request(&mut self) {
        self.driver.request();
    }

    /// 汇报本帧是否有动画在跑；全部停稳后进程回到事件阻塞。
    pub fn set_animating(&mut self, animating: bool) {
        self.driver.set_animating(animating);
    }

    /// 完全静止，不需要重绘也不需要请求下一帧。
    pub fn idle(&self) -> bool {
        self.driver.idle()
    }

    /// 开始一帧：清掉上一帧的脏区，返回 `Some(dt)` 表示该画，单位秒。
    ///
    /// 返回 `None` 时组件应直接跳过绘制，交给事件循环阻塞等待。
    pub fn begin_frame(&mut self, now: std::time::Instant) -> Option<f32> {
        let dt = self.driver.begin(now)?;
        self.canvas.take_damage();
        Some(dt)
    }

    /// 结束一帧：交出本帧实际触碰的脏区，交给 `wl_surface::damage_buffer`。
    pub fn end_frame(&mut self) -> Option<Rect> {
        self.canvas.take_damage()
    }

    /// 下一帧该在多久之后画；`None` 表示不必再画。
    pub fn next_frame_in(&self) -> Option<std::time::Duration> {
        self.driver.next_in()
    }

    /// 尺寸变化：重建画布并请求重绘。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.canvas = Canvas::new(width, height);
        self.driver.request();
    }

    /// 上传用的 ARGB8888 预乘缓冲。
    pub fn to_argb8888(&self) -> Vec<u8> {
        self.canvas.to_argb8888_premultiplied()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn frame() -> Frame {
        let tokens = Tokens::from_palette(&yl_core::Palette::default());
        Frame::new(64, 32, tokens, TextEngine::new("Inter", "JetBrains Mono"))
    }

    #[test]
    fn frame_draws_once_then_goes_idle() {
        let mut frame = frame();
        let now = Instant::now();
        assert!(frame.begin_frame(now).is_some(), "首帧必须画");

        frame.canvas.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::WHITE);
        assert_eq!(
            frame.end_frame(),
            Some(Rect::new(0.0, 0.0, 10.0, 10.0)),
            "脏区应精确到实际绘制范围"
        );

        assert!(frame.idle(), "无动画且无脏标记时应静止");
        assert!(frame.begin_frame(now).is_none(), "静止时不该再画");
        assert!(frame.next_frame_in().is_none(), "静止时不该请求下一帧");
    }

    #[test]
    fn frame_request_forces_redraw() {
        let mut frame = frame();
        let now = Instant::now();
        frame.begin_frame(now);
        frame.end_frame();
        assert!(frame.idle());

        frame.request();
        assert!(!frame.idle(), "状态变化后应重新变为待画");
        assert!(frame.begin_frame(now).is_some());
    }

    #[test]
    fn frame_animating_keeps_requesting_frames() {
        let mut frame = frame();
        let now = Instant::now();
        frame.begin_frame(now);

        frame.set_animating(true);
        assert!(frame.begin_frame(now).is_some(), "动画期间每帧都画");
        assert!(frame.next_frame_in().is_some(), "动画期间要请求下一帧");

        frame.set_animating(false);
        frame.end_frame();
        assert!(frame.idle(), "动画停稳后应回到静止");
    }

    #[test]
    fn frame_begin_frame_drops_stale_damage() {
        let mut frame = frame();
        let now = Instant::now();
        frame.begin_frame(now);
        frame.canvas.fill_rect(Rect::new(0.0, 0.0, 8.0, 8.0), Color::WHITE);
        frame.end_frame();

        frame.request();
        frame.begin_frame(now);
        frame.canvas.fill_rect(Rect::new(20.0, 4.0, 4.0, 4.0), Color::WHITE);
        assert_eq!(
            frame.end_frame(),
            Some(Rect::new(20.0, 4.0, 4.0, 4.0)),
            "上一帧的脏区不该串到本帧"
        );
    }

    #[test]
    fn frame_resize_rebuilds_canvas_and_requests() {
        let mut frame = frame();
        let now = Instant::now();
        frame.begin_frame(now);
        frame.end_frame();
        assert!(frame.idle());

        frame.resize(128, 64);
        assert_eq!(frame.canvas.bounds(), Rect::new(0.0, 0.0, 128.0, 64.0));
        assert!(!frame.idle(), "尺寸变化必须重画");
        assert!(frame.begin_frame(now).is_some());
    }

    #[test]
    fn frame_default_fps_is_120() {
        let frame = frame();
        assert_eq!(frame.driver().fps(), 120);
    }
}