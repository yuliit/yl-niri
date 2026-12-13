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
    load_config, palette_from, text_engine_for, Frame, Shape, TextEngine, Tokens, TypeScale,
};
use yl_wayland::{App, Event, InputEvent, PointerButton, SurfaceId, WindowOptions};

use crate::capture::{self, Capture};
use crate::layout::{self, Button, Layout};
use crate::naming;
use crate::paint::{self, Scene};
use crate::session::{Advance, Session, State};

pub const WIDTH: u32 = 360;
pub const HEIGHT: u32 = 96;

/// 静止时的阻塞时长。
const IDLE_WAIT_MS: u32 = 500;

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
    quit: bool,
}

impl RecordApp {
    fn new() -> Self {
        let config = load_config();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
        let mut app = Self {
            session: Session::new(config.record.fps),
            shape: Shape::from_bar(config.bar.island_radius, config.bar.chip_radius),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            config,
            tokens,
            size: (WIDTH, HEIGHT),
            capture: Capture::new(),
            path: None,
            message: None,
            hover_close: false,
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
        self.shape = Shape::from_bar(self.config.bar.island_radius, self.config.bar.chip_radius);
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
        let name = naming::file_name(&capture::stamp(), self.config.record.format);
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
        if self.session.state() == State::Recording && !self.capture.active() {
            self.session.stop();
            self.path = None;
            self.message = Some(String::from("采集进程已退出"));
            return true;
        }
        matches!(
            self.session.state(),
            State::Recording | State::CountingDown
        )
    }

    /// IPC / 命令行入口：`start`、`stop`、`pause`、`resume`，空串表示切换。
    fn command(&mut self, view: &str) -> bool {
        match view.trim() {
            "" | "toggle" => {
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
            _ => self.start(),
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
            Some(NamedKey::Space) | Some(NamedKey::Enter) => self.toggle_pause(),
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

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        let (x, y) = (x as f32, y as f32);
        let hover = layout::close_at(&self.layout(), x, y);
        let changed = hover != self.hover_close;
        self.hover_close = hover;
        changed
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
            hover_close: self.hover_close,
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

    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    let mut engine: Option<TextEngine> = Some(text_engine_for(&state.font));
    let mut dirty = true;
    let mut last = Instant::now();

    loop {
        if surface.is_none() {
            surface = Some(open_surface(&mut app)?);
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
                    engine = Some(text_engine_for(&state.font));
                    if let Some(frame) = frame.as_mut() {
                        frame.tokens = state.tokens;
                    }
                    dirty = true;
                }
                ComponentRequest::Show { view } => {
                    dirty |= state.command(&view);
                }
                ComponentRequest::Quit | ComponentRequest::Hide => return Ok(()),
                ComponentRequest::Ping => {}
            }
        }

        for event in &events {
            match event {
                Event::Configured { id, width, height } if Some(*id) == surface => {
                    state.size = (*width, *height);
                    let text = engine
                        .take()
                        .unwrap_or_else(|| text_engine_for(&state.font));
                    frame = Some(Frame::new(*width, *height, state.tokens, text));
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
                    event:
                        InputEvent::PointerButton {
                            button,
                            pressed,
                            x,
                            y,
                        },
                } if Some(*id) == surface => {
                    dirty |= if *pressed {
                        state.on_click(*button, *x, *y)
                    } else {
                        false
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
        let animating = state.tick(dt);

        let Some(frame) = frame.as_mut() else {
            continue;
        };
        frame.set_animating(animating);
        if dirty {
            frame.request();
            dirty = false;
        }
        let Some(_dt) = frame.begin_frame(now) else {
            continue;
        };

        let scene = state.scene();
        paint::draw(&mut frame.canvas, &mut frame.text, &scene);

        let pixels = frame.to_argb8888();
        let width = frame.canvas.width();
        let height = frame.canvas.height();
        let Some(id) = surface else {
            continue;
        };
        app.commit_frame(id, &pixels, width, height)
            .map_err(|error| error.to_string())?;

        if state.quit {
            return Ok(());
        }
    }
}

fn open_surface(app: &mut App) -> Result<SurfaceId, String> {
    let options = WindowOptions::app("yl-record", "录屏", WIDTH, HEIGHT);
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
        RecordApp {
            session: Session::new(config.record.fps),
            shape: Shape::from_bar(config.bar.island_radius, config.bar.chip_radius),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            config,
            tokens,
            size: (WIDTH, HEIGHT),
            capture: Capture::new(),
            path: None,
            message: None,
            hover_close: false,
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
        assert_eq!(app.session.state(), State::Recording, "录制中切换格式不影响录制");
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
}