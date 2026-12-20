//! yl-niri 的 Material 3 软件渲染层。
//!
//! 这一层只做「把数据画成像素」，不碰 Wayland、不碰文件、不起线程：
//!
//! - [`paint`] 是画布与图元，输出 RGBA8888，可逐像素断言；
//! - [`text`] 用 `ab_glyph` 光栅化字形，带字形缓存；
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
pub use geom::{radius_all, radius_pill, Align, Insets, Radii, Rect};
pub use layer::{Layer, LayerCache};
pub use motion::{
    effects_token, enter_progress, slide_rect, spatial_token, Easing, Feedback,
    FeedbackSet, FrameDriver, HoverSet, Interpolate, MenuTransition,
    MotionSpec, Slide, Speed, Spring, SpringToken, Tween, ValueSet,
    MENU_CLOSED_SCALE,
};
pub use paint::{Canvas, Color, FrameUpload};
pub use style::{
    Durations, Elevation, InteractionState, Shadow, Shape, Spacing, Tokens,
    TypeScale,
};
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

/// 表面重新配置（窗口缩放、重新映射）时复用同一份文本引擎与令牌。
///
/// 字体解析是常驻开销最大的一步：中日韩字体会被展开成数万个字形轮廓。
/// 若每次 configure 都新建 `Frame`，旧引擎被丢弃、新引擎重新解析一遍，
/// 内存与耗时都会随缩放次数放大。这里保留旧帧的画布与文本引擎，只按新
/// 尺寸重建像素缓冲；只有首帧（`None`）才真正创建引擎。
pub fn reuse_frame(
    frame: Option<Frame>,
    width: u32,
    height: u32,
    tokens: Tokens,
    text: impl FnOnce() -> TextEngine,
) -> Frame {
    match frame {
        Some(mut existing) => {
            existing.tokens = tokens;
            existing.resize(width, height);
            existing
        }
        None => Frame::new(width, height, tokens, text()),
    }
}

/// 一帧画面的公共外壳：画布 + 文本引擎 + 令牌。
pub struct Frame {
    pub canvas: Canvas,
    pub text: TextEngine,
    pub tokens: Tokens,
    driver: FrameDriver,
    /// 抽屉动画用的离屏层：内容先画在这里，再整体按位移贴回 `canvas`。
    ///
    /// 合成器只显示表面之内的像素，于是「内容上移、露出来的那截被裁掉」看起来
    /// 就是一块从上方滑下来的抽屉，既不用改表面尺寸，也不用动 layer 边距。
    /// 尺寸跟着表面走，表面重建时丢弃即可。
    scratch: Option<Canvas>,
}

/// 默认帧率：浮层类表面按 120 Hz 采样，稳定后自然停帧。
const DEFAULT_FPS: u32 = 120;

impl Frame {
    pub fn new(
        width: u32,
        height: u32,
        tokens: Tokens,
        text: TextEngine,
    ) -> Self {
        Self {
            canvas: Canvas::new(width, height),
            text,
            tokens,
            driver: FrameDriver::new(DEFAULT_FPS),
            scratch: None,
        }
    }

    /// 指定采样率的构造方式，低刷新屏或省电模式可以降档。
    pub fn with_fps(
        width: u32,
        height: u32,
        tokens: Tokens,
        text: TextEngine,
        fps: u32,
    ) -> Self {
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

    /// 配置重载：令牌总是跟着换，字体家族变了才重建文本引擎。
    ///
    /// 重建引擎意味着重新读盘并解析字体，只有用户真的改了字体才值得做；
    /// 换令牌则只是几个颜色值，必须立刻生效，否则要等下一次表面配置。
    pub fn restyle(&mut self, tokens: Tokens, font: &str) {
        self.tokens = tokens;
        if self.text.family() != font {
            self.text = text_engine_for(font);
        }
        self.driver.request();
    }

    /// 尺寸变化：重建画布并请求重绘。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.canvas = Canvas::new(width, height);
        self.scratch = None;
        self.driver.request();
    }

    /// M3 菜单弹层的进场 / 退场：内容先画到离屏层，再按 `scale` 绕 `origin`
    /// 缩放、按 `alpha` 淡入，合成回表面。
    ///
    /// 参数直接来自 [`MenuTransition`]：`scale` 走 `0.8 → 1`，`alpha` 走
    /// `0 → 1`，`origin` 是弹层贴靠的那个角。官方 Compose 里这三者是一组
    /// `graphicsLayer` 变换，合成器替它做重采样；软件渲染这边自己采样，
    /// 结果一致，但能逐像素断言。
    ///
    /// 先画到离屏层是必须的：缩放要以弹层自己的边界为准，直接往表面画再
    /// 整体缩放会把底下的状态栏一起缩放。离屏层每帧清成全透明，所以合成
    /// 只会叠上弹层本身，不会留下上一帧的残影。
    pub fn menu<R>(
        &mut self,
        scale: f32,
        origin: (f32, f32),
        alpha: f32,
        draw: impl FnOnce(&mut Canvas, &mut TextEngine, &Tokens) -> R,
    ) -> R {
        let width = self.canvas.width();
        let height = self.canvas.height();
        let mut scratch = match self.scratch.take() {
            Some(canvas)
                if canvas.width() == width && canvas.height() == height =>
            {
                canvas
            }
            _ => Canvas::new(width, height),
        };
        scratch.clear(Color::TRANSPARENT);
        scratch.set_opacity(1.0);
        let out = draw(&mut scratch, &mut self.text, &self.tokens);

        self.canvas.clear(Color::TRANSPARENT);
        self.canvas.draw_scaled_from(&scratch, scale, origin, alpha);
        self.scratch = Some(scratch);
        out
    }

    /// 上传用的 ARGB8888 预乘缓冲。
    pub fn to_argb8888(&self) -> Vec<u8> {
        self.canvas.to_argb8888_premultiplied()
    }

    /// 取走本帧脏区，只把这一块转成预乘 ARGB8888 写进 `out`，返回可以
    /// 直接交给 `App::commit_frame_incremental` 的区域。
    ///
    /// `out` 由调用方长期持有，是一份完整的整帧镜像：每帧只刷新脏区覆盖
    /// 的像素，其余字节沿用上一帧。于是整屏逐像素换序与预乘只剩下脏区那
    /// 几行，每帧也不必再重新分配一块整屏缓冲。返回 `None` 表示这一帧什
    /// 么都没画，调用方可以直接跳过提交。
    pub fn damage_argb(&mut self, out: &mut Vec<u8>) -> Option<Rect> {
        let damage = self.canvas.take_damage()?;
        self.canvas.to_argb8888_premultiplied_rect_into(out, damage);
        Some(damage)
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

        frame
            .canvas
            .fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::WHITE);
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
        frame
            .canvas
            .fill_rect(Rect::new(0.0, 0.0, 8.0, 8.0), Color::WHITE);
        frame.end_frame();

        frame.request();
        frame.begin_frame(now);
        frame
            .canvas
            .fill_rect(Rect::new(20.0, 4.0, 4.0, 4.0), Color::WHITE);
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

    #[test]
    fn reuse_frame_keeps_text_engine_across_resize() {
        let mut frame = frame();
        frame.text.layout("Settings", 13.0, false);
        let reused = reuse_frame(
            Some(frame),
            128,
            64,
            Tokens::from_palette(&yl_core::Palette::default()),
            || panic!("已有帧时不该重新创建文本引擎"),
        );
        assert_eq!(reused.canvas.bounds(), Rect::new(0.0, 0.0, 128.0, 64.0));
        assert_eq!(
            reused.text.cached_layouts(),
            1,
            "复用帧必须保留原来的排版缓存，否则等于重新解析字体"
        );
    }

    #[test]
    fn menu_scales_about_its_origin() {
        let mut frame = frame();
        // 原点取左上角：缩到 0.5 时内容只剩左上那四分之一，右下必须留空。
        frame.menu(0.5, (0.0, 0.0), 1.0, |canvas, _, _| {
            canvas.fill_rect(Rect::new(0.0, 0.0, 64.0, 32.0), Color::WHITE);
        });
        assert_eq!(frame.canvas.pixel(4, 4)[3], 255, "缩放后的内容丢了");
        assert_eq!(frame.canvas.pixel(40, 4)[3], 0, "越界那半截没被裁掉");
        assert_eq!(frame.canvas.pixel(4, 20)[3], 0, "越界那半截没被裁掉");
    }

    #[test]
    fn menu_at_rest_keeps_the_whole_content() {
        let mut frame = frame();
        frame.menu(1.0, (0.0, 0.0), 1.0, |canvas, _, _| {
            canvas.fill_rect(Rect::new(0.0, 0.0, 64.0, 32.0), Color::WHITE);
        });
        for y in [0, 15, 31] {
            assert_eq!(frame.canvas.pixel(4, y)[3], 255, "第 {y} 行丢了");
        }
    }

    #[test]
    fn menu_fades_with_its_alpha() {
        let mut frame = frame();
        // 不透明度乘在合成结果上：底板与内容一起淡，不会出现「内容半透明、
        // 底板实心」的夹心。
        frame.menu(1.0, (0.0, 0.0), 0.5, |canvas, _, _| {
            canvas.fill_rect(Rect::new(0.0, 0.0, 64.0, 32.0), Color::WHITE);
        });
        assert_eq!(frame.canvas.pixel(4, 4)[3], 128, "不透明度没乘进合成");
    }

    #[test]
    fn menu_origin_at_the_anchor_corner_keeps_it_fixed() {
        let mut frame = frame();
        // 右下角贴靠：缩放中心在右下角，那里的像素必须原地不动，
        // 左上角则向内收。
        frame.menu(0.5, (64.0, 32.0), 1.0, |canvas, _, _| {
            canvas.fill_rect(Rect::new(0.0, 0.0, 64.0, 32.0), Color::WHITE);
        });
        assert_eq!(frame.canvas.pixel(60, 28)[3], 255, "贴靠角应该原地不动");
        assert_eq!(frame.canvas.pixel(4, 4)[3], 0, "远离贴靠角的一侧该收进去");
    }

    #[test]
    fn reuse_frame_builds_engine_only_for_first_frame() {
        let engine = TextEngine::new("Inter", "JetBrains Mono");
        let frame = reuse_frame(
            None,
            64,
            32,
            Tokens::from_palette(&yl_core::Palette::default()),
            || engine,
        );
        assert_eq!(frame.canvas.bounds(), Rect::new(0.0, 0.0, 64.0, 32.0));
        assert!(frame.text.has_font());
    }
}

#[cfg(test)]
mod probe {
    use super::*;
    use std::time::Instant;

    #[test]
    fn probe_panel_cost() {
        let tokens = Tokens::from_palette(&yl_core::Palette::default());
        let (w, h) = (620u32, 620u32);
        let rect = Rect::new(12.0, 12.0, w as f32 - 24.0, h as f32 - 24.0);
        let mut canvas = Canvas::new(w, h);
        let rounds = 10u32;

        let t = Instant::now();
        for _ in 0..rounds {
            canvas.clear(Color::TRANSPARENT);
            widget::glass(&mut canvas, rect, 28.0, tokens.surface);
        }
        eprintln!("panel glass: {:?}", t.elapsed() / rounds);

        let t = Instant::now();
        for _ in 0..rounds {
            canvas.clear(Color::TRANSPARENT);
            canvas.soft_shadow(
                rect,
                radius_all(28.0),
                24.0,
                4.0,
                tokens.shadow_color(Elevation::standard().level(3)),
            );
        }
        eprintln!("panel shadow: {:?}", t.elapsed() / rounds);

        let mut px = Vec::new();
        let t = Instant::now();
        for _ in 0..rounds {
            canvas.to_argb8888_premultiplied_into(&mut px);
        }
        eprintln!("panel argb: {:?}", t.elapsed() / rounds);
    }
}
