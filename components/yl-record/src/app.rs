//! 录屏组件：窗口生命周期、按键分发与采集进程调度。
//!
//! 状态规则在 [`crate::session`]，命名在 [`crate::naming`]，几何在
//! [`crate::layout`]，绘制在 [`crate::paint`]；这里只把输入翻译成状态变化，
//! 并调度 [`crate::capture`] 的外部进程链路。

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use yl_core::config::Config;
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

use crate::capture::{self, Capture};
use crate::layout::{self, Button, Layout};
use crate::naming;
use crate::paint::{self, Scene};
use crate::session::{Advance, Session, State};

pub const WIDTH: u32 = 360;
pub const HEIGHT: u32 = 96;

/// 静止时的阻塞时长。
const IDLE_WAIT_MS: u32 = 500;
/// 反馈动画期间的单帧等待上限：约 60fps，动画收敛后立刻回到阻塞。
const ANIM_WAIT_MS: u32 = 16;

struct RecordApp {
    config: Config,
    tokens: Tokens,
    shape: Shape,
    scale: TypeScale,
    font: String,
    size: (u32, u32),
    session: Session,
    capture: Capture,
    path: Option<PathBuf>,
    message: Option<String>,
    hover_close: bool,
    hover_button: Option<Button>,
    press_close: bool,
    press_button: Option<Button>,
    buttons: FeedbackSet,
    close: FeedbackSet,
    quit: bool,
}

impl RecordApp {
    fn new() -> Self {
        let config = load_config();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
        let spec = MotionSpec::from_config(&config.motion);
        let mut app = Self {
            session: Session::new(config.record.fps),
            shape: Shape::from_bar(
                config.bar.island_radius,
                config.bar.chip_radius,
            ),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            config,
            tokens,
            size: (WIDTH, HEIGHT),
            capture: Capture::new(),
            path: None,
            message: None,
            hover_close: false,
            hover_button: None,
            press_close: false,
            press_button: None,
            buttons: FeedbackSet::new(spec),
            close: FeedbackSet::new(spec),
            quit: false,
        };
        if let Some(arg) = std::env::args().nth(1) {
            app.command(&arg);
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
        self.session.set_fps(self.config.record.fps);
    }

    /// 开始录制：先建目录、定文件名，再按配置的倒计时进入录制。
    fn start(&mut self) -> bool {
        if self.session.state() != State::Idle {
            self.message = Some(String::from("已在录制中"));
            return true;
        }
        self.message = None;
        let dir = paths::expand_tilde(&self.config.record.dir);
        if let Err(error) = std::fs::create_dir_all(&dir) {
            self.message = Some(format!("无法创建目录：{error}"));
            return true;
        }
        let name =
            naming::file_name(&capture::stamp(), self.config.record.format);
        let path = unique_path(&dir, &name);
        self.path = Some(path);
        if !self.session.start(self.config.record.countdown) {
            self.message = Some(String::from("无法开始录制"));
            return true;
        }
        if self.session.state() == State::Recording {
            self.spawn_capture();
        }
        true
    }

    /// 停止录制并保存。
    fn stop(&mut self) -> bool {
        if !self.session.stop() {
            return false;
        }
        self.capture.stop();
        self.message = self.path.take().map(|path| {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string());
            format!("已保存 {name}")
        });
        true
    }

    /// 暂停录制；仅在录制中有效。
    fn pause(&mut self) -> bool {
        if self.session.state() != State::Recording {
            return false;
        }
        self.session.pause();
        self.capture.suspend();
        true
    }

    /// 继续录制；仅在暂停中有效。
    fn resume(&mut self) -> bool {
        if self.session.state() != State::Paused {
            return false;
        }
        self.session.resume();
        self.capture.resume();
        true
    }

    fn toggle_pause(&mut self) -> bool {
        match self.session.state() {
            State::Recording => self.pause(),
            State::Paused => self.resume(),
            State::CountingDown => self.stop(),
            State::Idle => self.start(),
        }
    }

    fn spawn_capture(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let record = self.config.record.clone();
        let mic = record.capture_mic && std::env::var("YL_MIC_DEVICE").is_ok();
        // 采集线程自己抓首帧、拉编码器，这里只负责拉起；就绪与否由
        // [`RecordApp::tick`] 里的轮询确认，主线程不会为此阻塞。
        match self.capture.start(
            &path,
            record.backend,
            record.format,
            record.fps,
            record.bitrate,
            record.capture_audio,
            mic,
        ) {
            Ok(()) => {}
            Err(error) => {
                eprintln!("yl-record: 启动采集失败：{error}");
                self.session.stop();
                self.path = None;
                self.message = Some(error);
            }
        }
    }

    fn cycle_format(&mut self) -> bool {
        if self.session.state() != State::Idle {
            self.message = Some(String::from("录制中不能切换格式"));
            return true;
        }
        self.config.record.format = self.config.record.format.cycle();
        self.message = Some(String::from(self.config.record.format.label()));
        true
    }

    /// 推进一帧；返回是否还需要继续重绘（倒计时、录制呼吸灯或过渡）。
    fn tick(&mut self, dt: f64) -> bool {
        if self.session.tick(dt) == Advance::Started {
            self.spawn_capture();
        }
        // 采集是异步启动的：这里轮询握手结果，失败就退回待录制状态。
        if let Some(Err(reason)) = self.capture.poll() {
            eprintln!("yl-record: 启动采集失败：{reason}");
            self.capture.stop();
            self.session.stop();
            self.path = None;
            self.message = Some(reason);
            return true;
        }
        // 只有握手成功之后，采集线程退出才算「中断」；启动途中线程本来就在跑。
        if self.session.state() == State::Recording
            && self.capture.booted()
            && !self.capture.active()
        {
            let reason = self
                .capture
                .error()
                .unwrap_or_else(|| String::from("采集已中断"));
            eprintln!("yl-record: 采集中断：{reason}");
            self.capture.stop();
            self.session.stop();
            self.path = None;
            self.message = Some(reason);
            return true;
        }
        matches!(self.session.state(), State::Recording | State::CountingDown)
    }

    /// IPC / 命令行入口：`show`、`toggle`、`start`、`stop`、`pause`、`resume`。
    ///
    /// 只有 `start` / `toggle` 会真正开始采集；`show` 以及任何不认识的视图
    /// 都只是把 HUD 摆出来。启动器点「录屏」走的是 `show`，因此不会再出现
    /// 「没点开始却自动录起来」。
    fn command(&mut self, view: &str) -> bool {
        match view.trim() {
            "toggle" => {
                if self.session.state().active() {
                    self.stop()
                } else {
                    self.start()
                }
            }
            "start" => self.start(),
            "stop" => self.stop(),
            "pause" => self.pause(),
            "resume" => self.resume(),
            _ => false,
        }
    }

    fn activate(&mut self, button: Button) -> bool {
        match button {
            Button::Pause => self.toggle_pause(),
            Button::Stop => self.stop(),
        }
    }

    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        if !pressed {
            return false;
        }
        match keymap::named(code) {
            Some(NamedKey::Space) | Some(NamedKey::Enter) => {
                self.toggle_pause()
            }
            Some(NamedKey::Escape) => {
                self.stop();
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
            's' => self.stop(),
            'f' => self.cycle_format(),
            _ => false,
        }
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button != PointerButton::Left {
            return false;
        }
        let (x, y) = (x as f32, y as f32);
        let layout = self.layout();
        if layout::close_at(&layout, x, y) {
            self.quit = true;
            return true;
        }
        match layout::button_at(&layout, x, y) {
            Some(button) => self.activate(button),
            None => false,
        }
    }

    /// 指针按下：记录落点，供松手清空；反馈进度由 [`Self::sync_feedback`] 驱动。
    fn on_press(&mut self, button: PointerButton, x: f64, y: f64) {
        if button != PointerButton::Left {
            return;
        }
        let (x, y) = (x as f32, y as f32);
        let layout = self.layout();
        self.press_close = layout::close_at(&layout, x, y);
        self.press_button = layout::button_at(&layout, x, y);
    }

    fn on_release(&mut self) -> bool {
        std::mem::take(&mut self.press_close)
            | self.press_button.take().is_some()
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        let (x, y) = (x as f32, y as f32);
        let layout = self.layout();
        let hover = layout::close_at(&layout, x, y);
        let button = layout::button_at(&layout, x, y);
        let changed = hover != self.hover_close || button != self.hover_button;
        self.hover_close = hover;
        self.hover_button = button;
        changed
    }

    /// 把悬停 / 按下落点推给两组进度集，返回是否还有过渡在跑。
    fn sync_feedback(&mut self, now: Instant) -> bool {
        let buttons = self.buttons.sync(
            Button::ALL.len(),
            self.hover_button.map(Button::index),
            self.press_button.map(Button::index),
            now,
        );
        let close = self.close.sync(
            1,
            self.hover_close.then_some(0),
            self.press_close.then_some(0),
            now,
        );
        buttons || close
    }

    /// 清空悬停 / 按下状态与进度，用于指针离开。
    fn reset_feedback(&mut self) {
        self.hover_close = false;
        self.hover_button = None;
        self.press_close = false;
        self.press_button = None;
        self.buttons.clear();
        self.close.clear();
    }

    fn scene<'a>(&'a self) -> Scene<'a> {
        Scene {
            tokens: &self.tokens,
            shape: &self.shape,
            scale: self.scale,
            layout: self.layout(),
            state: self.session.state(),
            elapsed: self.session.elapsed(),
            countdown: self.session.countdown_left(),
            pulse: self.session.pulse(),
            format: self.config.record.format,
            message: self.message.as_deref(),
            buttons: &self.buttons,
            close: self.close.get(0),
        }
    }
}

/// 同名文件已存在时按序号顺延，最多尝试到 999。
fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let mut index = 1;
    loop {
        let candidate = dir.join(naming::suffixed(name, index));
        if !candidate.exists() || index >= 999 {
            return candidate;
        }
        index += 1;
    }
}

pub fn run() -> ExitCode {
    match main_loop() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-record: {message}");
            ExitCode::FAILURE
        }
    }
}

fn main_loop() -> Result<(), String> {
    let mut state = RecordApp::new();
    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Record);
    app.set_wake_fd(listener.wake_fd());

    // 窗口尺寸：上次记住的优先，否则按配置档位缩放基准尺寸。
    let mut sizing = yl_core::window::WindowSizing::new(
        "yl-record",
        &load_config(),
        (WIDTH, HEIGHT),
    );

    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    let mut upload = FrameUpload::new();
    let mut engine: Option<TextEngine> = Some(text_engine_for(&state.font));
    let mut dirty = true;
    // 上一帧是否真的提交出了内容：动画节拍靠它判断有没有帧在等上屏。
    let mut committed = true;
    let mut last = Instant::now();

    loop {
        if surface.is_none() {
            surface = Some(open_surface(&mut app, sizing.initial())?);
        }

        let base_wait = frame
            .as_ref()
            .and_then(|frame| frame.next_frame_in())
            .map(|duration| (duration.as_millis() as u32).min(IDLE_WAIT_MS))
            .unwrap_or(IDLE_WAIT_MS);
        // 反馈动画跟着合成器节拍走：上一帧提交过就等它回报上屏再画下一帧，
        // 没提交出内容时退回定时器节拍，避免空转。
        let animating =
            state.buttons.is_animating() || state.close.is_animating();
        let wait = match (animating, committed) {
            (false, _) => base_wait,
            (true, true) => {
                base_wait.min(app.frame_wait(surface, ANIM_WAIT_MS))
            }
            (true, false) => base_wait.min(ANIM_WAIT_MS),
        };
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
                    dirty |= state.command(&view);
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
                    event: InputEvent::PointerLeave,
                } if Some(*id) == surface => {
                    state.reset_feedback();
                    dirty = true;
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
                    dirty |= if *pressed {
                        // 面板空白处按下即请求拖动：交给合成器接管之后，
                        // 这次按下不再当成界面点击处理。
                        if *button == PointerButton::Left
                            && app.resize_at(*id, *x, *y, state.size)
                        {
                            sizing.begin_resize();
                            false
                        } else if *button == PointerButton::Left
                            && layout::title_at(
                                &state.layout(),
                                *x as f32,
                                *y as f32,
                            )
                        {
                            let _ = app.start_move(*id);
                            false
                        } else {
                            state.on_press(*button, *x, *y);
                            state.on_click(*button, *x, *y)
                        }
                    } else {
                        state.on_release()
                    };
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerMotion { x, y },
                } if Some(*id) == surface => {
                    dirty |= state.on_motion(*x, *y);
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

        let scene = state.scene();
        paint::draw(&mut frame.canvas, &mut frame.text, &scene);

        let width = frame.canvas.width();
        let height = frame.canvas.height();
        let Some(id) = surface else {
            continue;
        };
        // 只把真正变化的那一块转成预乘像素，并且只写脏区覆盖的行。
        let area = upload.update(&frame.canvas);
        committed = area.is_some();
        if let Some(area) = area {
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
    let options = WindowOptions::app("yl-record", "录屏", size.0, size.1);
    app.create_window(&options)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_core::config::{Config, RecordFormat};

    fn test_app() -> RecordApp {
        let config = Config::default();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
        let spec = MotionSpec::from_config(&config.motion);
        RecordApp {
            session: Session::new(config.record.fps),
            shape: Shape::from_bar(
                config.bar.island_radius,
                config.bar.chip_radius,
            ),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            config,
            tokens,
            size: (WIDTH, HEIGHT),
            capture: Capture::new(),
            path: None,
            message: None,
            hover_close: false,
            hover_button: None,
            press_close: false,
            press_button: None,
            buttons: FeedbackSet::new(spec),
            close: FeedbackSet::new(spec),
            quit: false,
        }
    }

    #[test]
    fn escape_quits() {
        let mut app = test_app();
        assert!(app.on_key(1, true));
        assert!(app.quit);
    }

    #[test]
    fn show_only_presents_the_hud() {
        let mut app = test_app();
        assert!(!app.command("show"), "show 不该产生任何录制动作");
        assert_eq!(app.session.state(), State::Idle);
        assert!(app.path.is_none());
        assert!(!app.command(""), "空视图等同于只打开界面");
        assert_eq!(app.session.state(), State::Idle);
    }

    #[test]
    fn start_and_toggle_begin_counting_down() {
        let mut app = test_app();
        app.config.record.countdown = 3;
        assert!(app.command("start"));
        assert_eq!(app.session.state(), State::CountingDown);
        app.session.stop();
        assert!(app.command("toggle"));
        assert_eq!(app.session.state(), State::CountingDown);
        assert!(app.command("stop"));
        assert_eq!(app.session.state(), State::Idle);
    }

    #[test]
    fn space_pauses_and_resumes() {
        let mut app = test_app();
        app.session.start(0);
        assert_eq!(app.session.state(), State::Recording);
        assert!(app.on_key(57, true));
        assert_eq!(app.session.state(), State::Paused);
        assert!(app.on_key(57, true));
        assert_eq!(app.session.state(), State::Recording);
    }

    #[test]
    fn s_stops_recording() {
        let mut app = test_app();
        app.session.start(0);
        assert!(app.on_char(31), "s 应当触发停止");
        assert_eq!(app.session.state(), State::Idle);
    }

    #[test]
    fn clicking_stop_button_stops() {
        let mut app = test_app();
        app.session.start(0);
        let layout = app.layout();
        assert!(app.on_click(
            PointerButton::Left,
            layout.stop.center_x() as f64,
            layout.stop.center_y() as f64
        ));
        assert_eq!(app.session.state(), State::Idle);
    }

    #[test]
    fn format_cycles_only_when_idle() {
        let mut app = test_app();
        assert!(app.on_char(33), "f 应当切换格式");
        assert_eq!(app.config.record.format, RecordFormat::Webm);
        app.session.start(0);
        assert!(app.on_char(33));
        assert_eq!(
            app.session.state(),
            State::Recording,
            "录制中切换格式不影响录制"
        );
    }

    #[test]
    fn idle_tick_does_not_animate() {
        let mut app = test_app();
        assert!(!app.tick(0.05));
    }

    #[test]
    fn unique_path_appends_index() {
        let dir = std::env::temp_dir().join(format!(
            "yl-record-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let name = "yl-record-test-file.mp4";
        let first = unique_path(&dir, name);
        assert_eq!(first.file_name().unwrap(), name);
        let _ = std::fs::write(&first, b"x");
        let second = unique_path(&dir, name);
        assert_ne!(first, second);
        assert_eq!(second.file_name().unwrap(), "yl-record-test-file-2.mp4");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn press_and_release_track_stop_button() {
        let mut app = test_app();
        let layout = app.layout();
        app.on_press(
            PointerButton::Left,
            layout.stop.center_x() as f64,
            layout.stop.center_y() as f64,
        );
        assert_eq!(app.press_button, Some(Button::Stop));
        assert!(!app.press_close, "停止按钮不该被当成关闭");
        assert!(app.on_release(), "松手应清掉按下落点");
        assert_eq!(app.press_button, None);
        assert!(!app.on_release(), "重复松手不该重复标脏");
    }

    #[test]
    fn press_on_close_is_tracked_separately() {
        let mut app = test_app();
        let layout = app.layout();
        app.on_press(
            PointerButton::Left,
            layout.close.center_x() as f64,
            layout.close.center_y() as f64,
        );
        assert!(app.press_close);
        assert_eq!(app.press_button, None, "关闭不属于暂停 / 停止");
    }

    #[test]
    fn right_press_does_not_mark_pressed() {
        let mut app = test_app();
        let layout = app.layout();
        app.on_press(
            PointerButton::Right,
            layout.stop.center_x() as f64,
            layout.stop.center_y() as f64,
        );
        assert_eq!(app.press_button, None, "右键不参与按下反馈");
    }

    #[test]
    fn feedback_settles_and_stops_requesting_frames() {
        let mut app = test_app();
        let layout = app.layout();
        assert!(app.on_motion(
            layout.stop.center_x() as f64,
            layout.stop.center_y() as f64
        ));
        let mut now = Instant::now();
        assert!(app.sync_feedback(now));
        let mut animating = true;
        let mut frames = 0;
        while animating && frames < 120 {
            now += std::time::Duration::from_millis(16);
            animating = app.sync_feedback(now);
            frames += 1;
        }
        assert!(!animating, "{frames} 帧后仍未收敛");
        assert_eq!(app.buttons.get(Button::Stop.index()).hover, 1.0);
    }

    #[test]
    fn reset_feedback_clears_every_slot() {
        let mut app = test_app();
        let layout = app.layout();
        app.on_motion(
            layout.pause.center_x() as f64,
            layout.pause.center_y() as f64,
        );
        app.sync_feedback(Instant::now());
        app.reset_feedback();
        assert!(!app.hover_close);
        assert_eq!(app.hover_button, None);
        assert!(app.buttons.hover().is_empty(), "进度集应被清空");
    }
}
