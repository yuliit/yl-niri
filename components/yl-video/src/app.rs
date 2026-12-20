//! 视频播放器组件：窗口生命周期、按键分发、解码调度与进度控制。
//!
//! 状态规则在 [`crate::timeline`]，字幕在 [`crate::subtitle`]，几何在
//! [`crate::layout`]，绘制在 [`crate::paint`]；这里只把输入翻译成状态变化，
//! 并调度 [`crate::decode`] 与 [`crate::audio`] 两条外部进程链路。

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use yl_core::config::{Config, VideoFit};
use yl_core::keymap::{self, NamedKey};
use yl_core::paths;
use yl_ipc::transport::Listener;
use yl_ipc::{Component, ComponentRequest};
use yl_ui::{
    load_config, palette_from, text_engine_for, FeedbackSet, Frame,
    FrameUpload, MotionSpec, Shape, TextEngine, Tokens, TypeScale,
};
use yl_wayland::{
    App, Event, InputEvent, PointerButton, SurfaceId, WindowOptions,
};

use crate::audio::{self, Output};
use crate::decode::{Decoder, MediaInfo};
use crate::frame::{self, VideoFrame};
use crate::layout::{self, Control, Layout};
use crate::paint::{self, Scene};
use crate::subtitle::Subtitles;
use crate::timeline::{Advance, PlayState, Timeline};

pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;

/// 静止时的阻塞时长。
const IDLE_WAIT_MS: u32 = 500;
/// 指针停下多久后隐藏控制条。
const HIDE_DELAY: f64 = 2.5;
/// 单次音量调节步长。
const VOLUME_STEP: f64 = 0.05;

struct VideoApp {
    config: Config,
    tokens: Tokens,
    shape: Shape,
    scale: TypeScale,
    font: String,
    size: (u32, u32),
    timeline: Timeline,
    fit: VideoFit,
    media: Option<MediaInfo>,
    path: Option<PathBuf>,
    title: String,
    subtitles: Subtitles,
    subtitles_on: bool,
    decoder: Option<Decoder>,
    output: Output,
    current: Option<VideoFrame>,
    origin: f64,
    unmute: f64,
    bar_alpha: f32,
    hover: f64,
    hover_close: bool,
    press_close: bool,
    close: FeedbackSet,
    /// 控制条按钮的悬停 / 按下落点与进度。
    hover_control: Option<Control>,
    press_control: Option<Control>,
    controls: FeedbackSet,
    drag_progress: bool,
    message: Option<String>,
    quit: bool,
    /// 动画参数：控制条隐藏/浮现的跟随速度与时长都从这里取。
    motion: MotionSpec,
}

impl VideoApp {
    fn new() -> Self {
        let config = load_config();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
        let motion = MotionSpec::from_config(&config.motion);
        let mut app = Self {
            fit: config.video.fit,
            timeline: Timeline::new(0.0, config.video.volume),
            shape: Shape::from_bar(
                config.bar.island_radius,
                config.bar.chip_radius,
            ),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            unmute: config.video.volume,
            config,
            tokens,
            size: (WIDTH, HEIGHT),
            media: None,
            path: None,
            title: String::from("未打开视频"),
            subtitles: Subtitles::default(),
            subtitles_on: true,
            decoder: None,
            output: Output::new(),
            current: None,
            origin: 0.0,
            bar_alpha: 1.0,
            hover: HIDE_DELAY,
            hover_close: false,
            press_close: false,
            close: FeedbackSet::new(motion),
            hover_control: None,
            press_control: None,
            controls: FeedbackSet::new(motion),
            drag_progress: false,
            message: None,
            quit: false,
            motion,
        };
        if let Some(arg) = std::env::args().nth(1) {
            app.open(&paths::expand_tilde(&arg));
        }
        app
    }

    fn layout(&self) -> Layout {
        layout::compute(self.size.0 as f32, self.size.1 as f32)
    }

    fn reload(&mut self) {
        self.config = load_config();
        let palette = palette_from(&self.config);
        self.tokens = Tokens::from_palette(&palette);
        self.shape = Shape::from_bar(
            self.config.bar.island_radius,
            self.config.bar.chip_radius,
        );
        self.scale = TypeScale::from_base(self.config.bar.font_size);
        self.font = self.config.bar.font.clone();
        self.fit = self.config.video.fit;
        self.timeline.set_volume(self.config.video.volume);
        self.unmute = self.config.video.volume;
        self.subtitles_on = self.config.video.subtitles;
        let spec = MotionSpec::from_config(&self.config.motion);
        self.motion = spec;
        self.close = FeedbackSet::new(spec);
        self.controls = FeedbackSet::new(spec);
    }

    /// 打开一个视频文件；`yl video <路径>` 与 IPC 的 Show 都走这里。
    fn open(&mut self, path: &Path) {
        self.decoder = None;
        self.current = None;
        self.output.stop();
        self.message = None;
        self.subtitles = Subtitles::default();
        self.origin = 0.0;
        self.title = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string());

        let info = match crate::decode::probe(path) {
            Ok(info) => info,
            Err(error) => {
                self.media = None;
                self.path = None;
                self.timeline = Timeline::new(0.0, self.config.video.volume);
                self.message = Some(error);
                return;
            }
        };

        self.media = Some(info);
        self.path = Some(path.to_path_buf());
        self.timeline = Timeline::new(info.duration, self.config.video.volume);

        if self.config.video.subtitles {
            self.subtitles = Subtitles::from_file(&path.with_extension("srt"));
        }
        self.subtitles_on = true;

        if self.timeline.play() {
            self.start_decoder();
            self.start_audio();
        }
    }

    /// 窗口尺寸或缩放方式变化后重新起解码；音频不受影响。
    fn start_decoder(&mut self) {
        self.decoder = None;
        self.current = None;
        let (Some(media), Some(path)) = (self.media, self.path.clone()) else {
            return;
        };
        self.origin = self.timeline.position();
        let area = self.layout().video;
        let (width, height) =
            frame::decode_size(area, media.width, media.height, self.fit);
        match Decoder::spawn(
            &path,
            self.origin,
            width,
            height,
            self.config.video.hardware,
        ) {
            Ok(decoder) => self.decoder = Some(decoder),
            Err(error) => self.message = Some(error),
        }
    }

    /// 从当前位置重新起播音轨；改音量、跳转都靠重开链路生效。
    fn start_audio(&mut self) {
        self.output.stop();
        let Some(path) = self.path.clone() else {
            return;
        };
        if let Err(error) = self.output.play(
            &path,
            self.timeline.position(),
            self.timeline.volume(),
        ) {
            self.message = Some(audio::describe_error(&error));
        }
    }

    /// 推进一帧；返回是否还有动画（解码中、控制条过渡或正在播放）。
    fn tick(&mut self, dt: f64) -> bool {
        if self.timeline.advance(dt) == Advance::Finished {
            self.output.stop();
            self.message = Some(String::from("播放结束"));
        }

        let mut animating = self.timeline.state() == PlayState::Playing;
        if let Some(decoder) = self.decoder.as_mut() {
            let fps = self.media.map(|media| media.fps).unwrap_or(25.0);
            let target = ((self.timeline.position() - self.origin) * fps)
                .max(0.0) as u64;
            if let Some(frame) = decoder.poll(target) {
                self.current = Some(frame);
                animating = true;
            }
        }

        self.hover = (self.hover - dt).max(0.0);
        let target_alpha =
            if self.hover > 0.0 || self.drag_progress || !animating {
                1.0
            } else {
                0.0
            };
        // 与列表高亮、侧栏高亮同一套指数平滑：跟帧率无关，落定时不再请求帧。
        if self
            .motion
            .follow(&mut self.bar_alpha, target_alpha, dt as f32)
        {
            animating = true;
        }
        animating
    }

    fn toggle(&mut self) -> bool {
        self.hover = HIDE_DELAY;
        self.message = None;
        if self.timeline.state() == PlayState::Playing {
            self.timeline.pause();
            self.output.stop();
            return true;
        }
        if !self.timeline.play() {
            self.message = Some(String::from("没有可播放的视频"));
            return true;
        }
        self.start_decoder();
        self.start_audio();
        true
    }

    fn nudge(&mut self, delta: f64) -> bool {
        if !self.timeline.nudge(delta) {
            return false;
        }
        self.message = None;
        self.start_decoder();
        if self.timeline.state() == PlayState::Playing {
            self.start_audio();
        }
        true
    }

    fn seek_to(&mut self, fraction: f32) {
        if !self.timeline.seek_fraction(fraction) {
            return;
        }
        self.message = None;
        self.start_decoder();
        if self.timeline.state() == PlayState::Playing {
            self.start_audio();
        }
    }

    fn nudge_volume(&mut self, delta: f64) -> bool {
        if !self.timeline.nudge_volume(delta) {
            return false;
        }
        let volume = self.timeline.volume();
        self.unmute = if volume > 0.0 { volume } else { self.unmute };
        self.message = Some(format!("音量 {:.0}%", volume * 100.0));
        if self.timeline.state() == PlayState::Playing {
            self.start_audio();
        }
        true
    }

    fn toggle_mute(&mut self) -> bool {
        let volume = if self.timeline.volume() > 0.0 {
            0.0
        } else {
            self.unmute.max(0.1)
        };
        if !self.timeline.set_volume(volume) {
            return false;
        }
        self.message = Some(if volume > 0.0 {
            String::from("取消静音")
        } else {
            String::from("静音")
        });
        if self.timeline.state() == PlayState::Playing {
            self.start_audio();
        }
        true
    }

    fn cycle_fit(&mut self) -> bool {
        self.fit = self.fit.cycle();
        self.message = Some(String::from(self.fit.label()));
        if self.media.is_some() {
            self.start_decoder();
        }
        true
    }

    fn toggle_subtitles(&mut self) -> bool {
        if self.subtitles.is_empty() {
            self.message = Some(String::from("没有找到字幕"));
            return false;
        }
        self.subtitles_on = !self.subtitles_on;
        self.message = Some(if self.subtitles_on {
            String::from("显示字幕")
        } else {
            String::from("隐藏字幕")
        });
        true
    }

    fn activate(&mut self, control: Control) -> bool {
        match control {
            Control::Prev => self.nudge(-self.config.video.seek_step),
            Control::Play => self.toggle(),
            Control::Next => self.nudge(self.config.video.seek_step),
            Control::Fit => self.cycle_fit(),
        }
    }

    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        if !pressed {
            return false;
        }
        let step = self.config.video.seek_step;
        match keymap::named(code) {
            Some(NamedKey::Space) | Some(NamedKey::Enter) => self.toggle(),
            Some(NamedKey::Left) => self.nudge(-step),
            Some(NamedKey::Right) => self.nudge(step),
            Some(NamedKey::Up) => self.nudge_volume(VOLUME_STEP),
            Some(NamedKey::Down) => self.nudge_volume(-VOLUME_STEP),
            Some(NamedKey::Escape) => {
                self.quit = true;
                true
            }
            _ => self.on_char(code),
        }
    }

    fn on_char(&mut self, code: u32) -> bool {
        let Some(ch) = keymap::text(code, false) else {
            return false;
        };
        match ch.to_ascii_lowercase() {
            'f' => self.cycle_fit(),
            'm' => self.toggle_mute(),
            's' => self.toggle_subtitles(),
            _ => false,
        }
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        self.hover = HIDE_DELAY;
        if button != PointerButton::Left {
            return false;
        }
        let (x, y) = (x as f32, y as f32);
        let layout = self.layout();
        if layout::close_at(&layout, x, y) {
            self.quit = true;
            return true;
        }
        if let Some(control) = layout::control_at(&layout, x, y) {
            return self.activate(control);
        }
        if let Some(fraction) = layout::progress_point(&layout, x, y) {
            self.drag_progress = true;
            self.seek_to(fraction);
            return true;
        }
        if layout::in_video(&layout, x, y) {
            return self.toggle();
        }
        false
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        self.hover = HIDE_DELAY;
        let layout = self.layout();
        let close = layout::close_at(&layout, x as f32, y as f32);
        // 关闭按钮与控制条按钮互斥：同一时刻只有一个控件处于悬停态。
        let control = match close {
            true => None,
            false => layout::control_at(&layout, x as f32, y as f32),
        };
        let changed =
            close != self.hover_close || control != self.hover_control;
        self.hover_close = close;
        self.hover_control = control;
        if self.drag_progress {
            self.seek_to(layout::progress_at(&layout, x as f32));
            return true;
        }
        changed
    }

    /// 指针按下：记录关闭按钮与控制条按钮的落点，松手清空。
    ///
    /// 返回是否请求拖动窗口：顶栏空白处是窗口唯一的拖动把手，命中时由调用方
    /// 交给合成器接管（`xdg_toplevel.move`），组件自己不再处理这次按下。
    fn on_press(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button != PointerButton::Left {
            return false;
        }
        let (x, y) = (x as f32, y as f32);
        let layout = self.layout();
        self.press_close = layout::close_at(&layout, x, y);
        self.press_control = match self.press_close {
            true => None,
            false => layout::control_at(&layout, x, y),
        };
        layout::title_at(&layout, x, y)
    }

    /// 把关闭按钮与控制条按钮的悬停 / 按下落点推给进度集，返回是否还有过渡在跑。
    fn sync_feedback(&mut self, now: Instant) -> bool {
        let close = self.close.sync(
            1,
            self.hover_close.then_some(0),
            self.press_close.then_some(0),
            now,
        );
        let controls = self.controls.sync(
            layout::CONTROL_COUNT,
            self.hover_control.map(Control::index),
            self.press_control.map(Control::index),
            now,
        );
        close || controls
    }

    /// 清空悬停 / 按下状态与进度，用于指针离开。
    fn reset_feedback(&mut self) {
        self.hover_close = false;
        self.press_close = false;
        self.hover_control = None;
        self.press_control = None;
        self.close.clear();
        self.controls.clear();
    }

    fn on_release(&mut self) -> bool {
        let was = self.drag_progress;
        self.drag_progress = false;
        let control = self.press_control.take().is_some();
        std::mem::take(&mut self.press_close) || control || was
    }

    fn on_scroll(&mut self, value: f64) -> bool {
        self.hover = HIDE_DELAY;
        let step = if value > 0.0 {
            1.0
        } else if value < 0.0 {
            -1.0
        } else {
            return false;
        };
        self.nudge_volume(step * VOLUME_STEP)
    }

    fn subtitle_size(&self) -> f32 {
        let size = self.size.1 as f32 * self.config.video.subtitle_scale as f32;
        size.clamp(12.0, 64.0)
    }

    fn subtitle_text(&self) -> Option<String> {
        if !self.subtitles_on {
            return None;
        }
        self.subtitles
            .active(self.timeline.position())
            .map(|text| text.to_string())
    }

    /// 顶栏副标题：播放状态与分辨率。
    ///
    /// 和音乐播放器的「状态 · 副标题」同构：标题行讲「是什么」，副标题讲
    /// 「现在怎么样」，不打开文件时只显示状态。
    fn header_info(&self) -> String {
        let state = self.timeline.state().label();
        match self.media {
            Some(media) => {
                format!("{state} · {}×{}", media.width, media.height)
            }
            None => state.to_string(),
        }
    }

    fn scene<'a>(
        &'a self,
        subtitle: Option<&'a str>,
        info: &'a str,
    ) -> Scene<'a> {
        Scene {
            tokens: &self.tokens,
            shape: &self.shape,
            scale: self.scale,
            layout: self.layout(),
            timeline: &self.timeline,
            frame: self.current.as_ref(),
            fit: self.fit,
            subtitle,
            title: &self.title,
            info: Some(info),
            message: self.message.as_deref(),
            bar_alpha: self.bar_alpha,
            subtitle_size: self.subtitle_size(),
            close: self.close.get(0),
            controls: &self.controls,
        }
    }
}

pub fn run() -> ExitCode {
    match main_loop() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-video: {message}");
            ExitCode::FAILURE
        }
    }
}

fn main_loop() -> Result<(), String> {
    let mut state = VideoApp::new();
    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Video);
    app.set_wake_fd(listener.wake_fd());

    // 窗口尺寸：上次记住的优先，否则按配置档位缩放基准尺寸。
    let mut sizing = yl_core::window::WindowSizing::new(
        "yl-video",
        &load_config(),
        (WIDTH, HEIGHT),
    );

    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    let mut upload = FrameUpload::new();
    let mut engine: Option<TextEngine> = Some(text_engine_for(&state.font));
    let mut dirty = true;
    let mut last = Instant::now();

    loop {
        if surface.is_none() {
            surface = Some(open_surface(&mut app, sizing.initial())?);
        }

        let wait = frame
            .as_ref()
            .and_then(|frame| frame.next_frame_in())
            .map(|duration| (duration.as_millis() as u32).min(IDLE_WAIT_MS))
            .unwrap_or(IDLE_WAIT_MS);
        let events = app.pump(wait).map_err(|error| error.to_string())?;

        for request in listener.poll() {
            match request {
                ComponentRequest::Reload => {
                    state.reload();
                    if let Some(frame) = frame.as_mut() {
                        frame.restyle(state.tokens, &state.font);
                    }
                    dirty = true;
                }
                ComponentRequest::Show { view } => {
                    if !view.is_empty() {
                        state.open(&paths::expand_tilde(&view));
                        dirty = true;
                    }
                }
                ComponentRequest::Quit | ComponentRequest::Hide => {
                    return Ok(())
                }
                ComponentRequest::Ping
                | ComponentRequest::ShowAnchored { .. } => {}
            }
        }

        for event in &events {
            match event {
                Event::Configured { id, width, height }
                    if Some(*id) == surface =>
                {
                    sizing.on_configured(*width, *height);
                    let resized = state.size != (*width, *height);
                    state.size = (*width, *height);
                    frame = Some(yl_ui::reuse_frame(
                        frame.take(),
                        *width,
                        *height,
                        state.tokens,
                        || {
                            engine
                                .take()
                                .unwrap_or_else(|| text_engine_for(&state.font))
                        },
                    ));
                    if resized && state.media.is_some() {
                        state.start_decoder();
                    }
                    dirty = true;
                }
                Event::Closed { id } if Some(*id) == surface => return Ok(()),
                Event::Input {
                    id,
                    event: InputEvent::Key { code, pressed },
                } if Some(*id) == surface => {
                    dirty |= state.on_key(*code, *pressed);
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerMotion { x, y },
                } if Some(*id) == surface => {
                    dirty |= state.on_motion(*x, *y);
                }
                Event::Input {
                    id,
                    event:
                        InputEvent::PointerButton {
                            button,
                            pressed,
                            x,
                            y,
                        },
                } if Some(*id) == surface => {
                    if *pressed {
                        // 顶栏空白处按下即请求拖动：交给合成器接管之后，
                        // 这次按下不再当成界面点击处理。
                        if *button == PointerButton::Left
                            && app.resize_at(*id, *x, *y, state.size)
                        {
                            // 缩放由合成器接管，界面这一轮不做任何事。
                            sizing.begin_resize();
                        } else if state.on_press(*button, *x, *y) {
                            let _ = app.start_move(*id);
                        } else {
                            dirty |= state.on_click(*button, *x, *y);
                        }
                    } else {
                        dirty |= state.on_release();
                    }
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerLeave,
                } if Some(*id) == surface => {
                    state.reset_feedback();
                    dirty = true;
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerAxis { value },
                } if Some(*id) == surface => {
                    dirty |= state.on_scroll(*value);
                }
                _ => {}
            }
        }

        let now = Instant::now();
        let dt = now.saturating_duration_since(last).as_secs_f64();
        last = now;
        let feedback_animating = state.sync_feedback(now);
        let animating = state.tick(dt) || feedback_animating;

        let Some(frame) = frame.as_mut() else {
            continue;
        };
        frame.set_animating(animating);
        if dirty {
            frame.request();
            dirty = false;
        }
        let Some(_dt) = frame.begin_frame(now) else {
            sizing.flush();
            continue;
        };

        let subtitle = state.subtitle_text();
        let info = state.header_info();
        let scene = state.scene(subtitle.as_deref(), &info);
        paint::draw(&mut frame.canvas, &mut frame.text, &scene);

        let width = frame.canvas.width();
        let height = frame.canvas.height();
        let Some(id) = surface else {
            continue;
        };
        // 只把真正变化的那一块转成预乘像素，并且只写脏区覆盖的行。
        if let Some(area) = upload.update(&frame.canvas) {
            app.commit_frame_incremental(
                id,
                upload.pixels(),
                width,
                height,
                area.to_area(),
            )
            .map_err(|error| error.to_string())?;
        }

        if state.quit {
            return Ok(());
        }
    }
}

fn open_surface(app: &mut App, size: (u32, u32)) -> Result<SurfaceId, String> {
    let options = WindowOptions::app("yl-video", "视频播放器", size.0, size.1);
    app.create_window(&options)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_core::config::Config;

    fn test_app() -> VideoApp {
        let config = Config::default();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
        let motion = MotionSpec::from_config(&config.motion);
        VideoApp {
            fit: config.video.fit,
            timeline: Timeline::new(100.0, config.video.volume),
            shape: Shape::from_bar(
                config.bar.island_radius,
                config.bar.chip_radius,
            ),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            unmute: config.video.volume,
            config,
            tokens,
            size: (WIDTH, HEIGHT),
            media: None,
            path: None,
            title: String::from("demo.mp4"),
            subtitles: Subtitles::default(),
            subtitles_on: true,
            decoder: None,
            output: Output::new(),
            current: None,
            origin: 0.0,
            bar_alpha: 1.0,
            hover: HIDE_DELAY,
            hover_close: false,
            press_close: false,
            close: FeedbackSet::new(motion),
            hover_control: None,
            press_control: None,
            controls: FeedbackSet::new(motion),
            drag_progress: false,
            message: None,
            quit: false,
            motion,
        }
    }

    #[test]
    fn space_toggles_playback() {
        let mut app = test_app();
        assert!(app.toggle());
        assert_eq!(app.timeline.state(), PlayState::Playing);
        assert!(app.toggle());
        assert_eq!(app.timeline.state(), PlayState::Paused);
    }

    #[test]
    fn seek_respects_bounds() {
        let mut app = test_app();
        app.timeline.play();
        assert!(app.nudge(10.0));
        assert!((app.timeline.position() - 10.0).abs() < 1e-6);
        app.nudge(-100.0);
        assert_eq!(app.timeline.position(), 0.0);
        app.nudge(500.0);
        assert_eq!(app.timeline.position(), 100.0);
    }

    #[test]
    fn volume_steps_and_mute() {
        let mut app = test_app();
        assert!(app.nudge_volume(VOLUME_STEP));
        assert!(app.timeline.volume() > 0.8);
        assert!(app.toggle_mute());
        assert_eq!(app.timeline.volume(), 0.0);
        assert!(app.toggle_mute());
        assert!(app.timeline.volume() > 0.0);
    }

    #[test]
    fn fit_cycles_through_three_modes() {
        let mut app = test_app();
        assert!(app.cycle_fit());
        assert_eq!(app.fit, VideoFit::Fill);
        assert!(app.cycle_fit());
        assert_eq!(app.fit, VideoFit::Original);
        assert!(app.cycle_fit());
        assert_eq!(app.fit, VideoFit::Fit);
    }

    #[test]
    fn clicking_play_control_toggles() {
        let mut app = test_app();
        let layout = app.layout();
        assert!(app.on_click(
            PointerButton::Left,
            layout.play.center_x() as f64,
            layout.play.center_y() as f64
        ));
        assert_eq!(app.timeline.state(), PlayState::Playing);
    }

    #[test]
    fn hovering_play_control_animates_and_settles() {
        let mut app = test_app();
        let layout = app.layout();
        assert!(app.on_motion(
            layout.play.center_x() as f64,
            layout.play.center_y() as f64
        ));
        assert_eq!(app.hover_control, Some(Control::Play));
        let mut now = Instant::now();
        assert!(app.sync_feedback(now), "悬停过渡应请求下一帧");
        let mut animating = true;
        let mut frames = 0;
        while animating && frames < 120 {
            now += std::time::Duration::from_millis(16);
            animating = app.sync_feedback(now);
            frames += 1;
        }
        assert!(!animating, "{frames} 帧后仍未收敛");
        assert_eq!(app.controls.get(Control::Play.index()).hover, 1.0);
        assert_eq!(app.controls.get(Control::Prev.index()).hover, 0.0);
    }

    #[test]
    fn pressing_control_tracks_press_and_release_clears_it() {
        let mut app = test_app();
        let layout = app.layout();
        app.on_press(
            PointerButton::Left,
            layout.next.center_x() as f64,
            layout.next.center_y() as f64,
        );
        assert_eq!(app.press_control, Some(Control::Next));
        assert!(app.on_release(), "松手应清掉按下落点");
        assert_eq!(app.press_control, None);
    }

    #[test]
    fn close_and_controls_are_mutually_exclusive_on_hover() {
        let mut app = test_app();
        let layout = app.layout();
        app.on_motion(
            layout.close.center_x() as f64,
            layout.close.center_y() as f64,
        );
        assert!(app.hover_close);
        assert_eq!(app.hover_control, None);
        app.on_motion(
            layout.play.center_x() as f64,
            layout.play.center_y() as f64,
        );
        assert!(!app.hover_close);
        assert_eq!(app.hover_control, Some(Control::Play));
    }

    #[test]
    fn clicking_progress_seeks() {
        let mut app = test_app();
        let layout = app.layout();
        let x = layout.track.center_x() as f64;
        let y = layout.track.center_y() as f64;
        assert!(app.on_click(PointerButton::Left, x, y));
        assert!(app.drag_progress);
        let progress = app.timeline.progress();
        assert!((progress - 0.5).abs() < 0.02);
        assert!(app.on_release());
    }

    #[test]
    fn escape_quits() {
        let mut app = test_app();
        assert!(app.on_key(1, true));
        assert!(app.quit);
    }

    #[test]
    fn bar_hides_while_playing_after_hover_expires() {
        let mut app = test_app();
        app.timeline.play();
        app.hover = 0.0;
        let mut animating = false;
        for _ in 0..120 {
            animating = app.tick(0.05);
        }
        assert!(app.bar_alpha < 0.05, "播放中指针不动应隐藏控制条");
        assert!(animating, "播放中始终需要继续出帧");
    }

    #[test]
    fn subtitle_size_stays_in_range() {
        let mut app = test_app();
        app.size = (1280, 200);
        assert!(app.subtitle_size() >= 12.0);
        app.size = (1280, 2160);
        assert!(app.subtitle_size() <= 64.0);
    }
}
