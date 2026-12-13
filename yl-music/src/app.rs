//! 音乐播放器组件：窗口生命周期、按键分发、曲库扫描与音频调度。
//!
//! 播放状态机在 [`crate::player`]，曲库与队列在 [`crate::library`]，WAV 解码在
//! [`crate::wav`]，频谱在 [`crate::spectrum`]；这里只负责把输入翻译成状态变化，
//! 并把解码好的样本流交给 [`crate::audio`]。因此交互逻辑可以在没有 Wayland
//! 的环境里单测。

use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use yl_core::color::Rgb;
use yl_core::config::MusicView;
use yl_core::keymap::{self, NamedKey};
use yl_core::paths;
use yl_core::png::{self, Image};
use yl_ipc::transport::Listener;
use yl_ipc::{Component, ComponentRequest};
use yl_ui::{
    load_config, palette_from, text_engine_for, Color, Feedback, FeedbackSet, Frame, HoverSet,
    MotionSpec, Shape, TextEngine, Tokens, TypeScale,
};
use yl_wayland::{App, Event, InputEvent, PointerButton, SurfaceId, WindowOptions};

use crate::audio::{self, Output};
use crate::layout::{self, Control, Layout, Tab};
use crate::library::{self, Format, Queue, Track};
use crate::meta;
use crate::paint::{self, Scene};
use crate::player::{clock, Advance, PlayState, Player};
use crate::spectrum::{Spectrum, FFT_SIZE};
use crate::wav;

pub const WIDTH: u32 = 1100;
pub const HEIGHT: u32 = 720;

/// 静止时的阻塞时长；播放中由帧驱动给出更短的间隔。
const IDLE_WAIT_MS: u32 = 500;
/// 音频预读量：只提前喂 0.25 秒，暂停和切歌时管道里不会有积压。
const AUDIO_LEAD: f64 = 0.25;
/// 单次快进/快退的秒数。
const SEEK_STEP: f64 = 5.0;
/// 单次音量调节的步长。
const VOLUME_STEP: f32 = 0.05;
/// 滚轮一格滚动的行数。
const SCROLL_STEP: i64 = 3;

struct MusicApp {
    config: yl_core::config::Config,
    tokens: Tokens,
    shape: Shape,
    scale: TypeScale,
    font: String,
    size: (u32, u32),
    player: Player,
    output: Output,
    spectrum: Spectrum,
    tab: Tab,
    scroll: usize,
    cover: Option<Image>,
    accent: Color,
    message: Option<String>,
    pcm: Option<wav::Pcm>,
    fed: usize,
    drag_progress: bool,
    hover_close: bool,
    hover_tab: Option<Tab>,
    hover_control: Option<Control>,
    hover_row: Option<usize>,
    pressed_control: Option<Control>,
    pressed_row: Option<usize>,
    top_hover: HoverSet,
    bar_fb: FeedbackSet,
    row_fb: FeedbackSet,
    file_mode: bool,
    audio_ok: bool,
    quit: bool,
}

impl MusicApp {
    fn new() -> Self {
        let config = load_config();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
        let motion = MotionSpec::from_config(&config.motion);
        let mut app = Self {
            tab: tab_from_view(config.music.view),
            spectrum: Spectrum::new(
                config.music.spectrum_bars as usize,
                config.music.spectrum_decay as f32,
            ),
            accent: tokens.primary,
            tokens,
            shape: Shape::from_bar(config.bar.island_radius, config.bar.chip_radius),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            config,
            size: (WIDTH, HEIGHT),
            player: Player::new(Queue::new(Vec::new())),
            output: Output::new(),
            scroll: 0,
            cover: None,
            message: None,
            pcm: None,
            fed: 0,
            drag_progress: false,
            hover_close: false,
            hover_tab: None,
            hover_control: None,
            hover_row: None,
            pressed_control: None,
            pressed_row: None,
            top_hover: HoverSet::new(motion),
            bar_fb: FeedbackSet::new(motion),
            row_fb: FeedbackSet::new(motion),
            file_mode: false,
            audio_ok: false,
            quit: false,
        };
        let root = paths::expand_tilde(&app.config.music.library);
        app.rescan(&root);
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
        self.shape = Shape::from_bar(self.config.bar.island_radius, self.config.bar.chip_radius);
        self.font = self.config.bar.font.clone();
        self.spectrum = Spectrum::new(
            self.config.music.spectrum_bars as usize,
            self.config.music.spectrum_decay as f32,
        );
        let motion = MotionSpec::from_config(&self.config.motion);
        self.top_hover = HoverSet::new(motion);
        self.bar_fb = FeedbackSet::new(motion);
        self.row_fb = FeedbackSet::new(motion);
        let root = paths::expand_tilde(&self.config.music.library);
        self.rescan(&root);
    }

    /// 重扫曲库，保留当前下标、循环与随机设置。
    fn rescan(&mut self, root: &Path) {
        let tracks = library::scan(root);
        let index = self.player.queue.index();
        let repeat = self.player.repeat();
        let shuffle = self.player.queue.shuffle();

        self.player.queue = Queue::new(tracks);
        self.player.queue.set_repeat(repeat);
        self.player.queue.set_shuffle(shuffle);
        self.player.queue.select(index);
        self.player.set_position(0.0);
        self.scroll = 0;
        self.load_current();
    }

    /// 打开目录或单个文件；`yl music <路径>` 与 IPC 的 Show 都走这里。
    fn open(&mut self, path: &Path) {
        if path.is_dir() {
            self.rescan(path);
            if self.player.play() {
                self.start_audio();
            }
            return;
        }
        let Some(track) = Track::from_path(path) else {
            self.message = Some(format!("不支持的文件：{}", path.display()));
            return;
        };
        self.player.queue = Queue::new(vec![track]);
        self.scroll = 0;
        self.player.play();
        self.load_current();
    }

    /// 装载当前曲目：读标签、取封面、配色、解码音频。
    fn load_current(&mut self) {
        self.output.stop();
        self.audio_ok = false;
        self.pcm = None;
        self.file_mode = false;
        self.fed = 0;
        self.cover = None;
        self.spectrum.reset();
        self.tokens = Tokens::from_palette(&palette_from(&self.config));
        self.accent = self.tokens.primary;

        let Some(track) = self.player.track() else {
            return;
        };
        let path = track.path.clone();
        let format = track.format;

        let tags = meta::read(&path);
        if let Some(track) = self.player.queue.track_mut() {
            if let Some(title) = tags.title.clone() {
                track.title = title;
            }
            if let Some(artist) = tags.artist.clone() {
                track.artist = artist;
            }
            if let Some(album) = tags.album.clone() {
                track.album = album;
            }
        }

        if let Some(cover) = &tags.cover {
            if let Some(rgb) = meta::cover_color(cover) {
                self.accent = Color::rgb(rgb[0], rgb[1], rgb[2]);
                if self.config.music.theme_from_cover {
                    self.apply_cover_theme(rgb);
                }
            }
            if let Ok(image) = png::decode(&cover.data) {
                self.cover = Some(image);
            }
        }

        match format {
            Format::Wav => {
                let pcm = std::fs::read(&path)
                    .ok()
                    .and_then(|bytes| wav::decode(&bytes).ok());
                match pcm {
                    Some(pcm) => {
                        self.player.queue.set_current_duration(pcm.duration());
                        self.pcm = Some(pcm);
                    }
                    None => self.message = Some(format!("无法解码 {}", path.display())),
                }
            }
            _ => self.file_mode = true,
        }

        if self.player.state() == PlayState::Playing {
            self.start_audio();
        }
    }

    /// 用封面主色派生三个种子，重算整套主题。
    fn apply_cover_theme(&mut self, rgb: [u8; 3]) {
        let base = Rgb::new(rgb[0], rgb[1], rgb[2]);
        let hsv = base.hsv();
        let mut config = self.config.clone();
        config.theme.seeds = vec![
            base.to_hex(),
            hsv.rotated(120.0).to_rgb().to_hex(),
            hsv.rotated(240.0).to_rgb().to_hex(),
        ];
        self.tokens = Tokens::from_palette(&palette_from(&config));
        self.accent = self.tokens.primary;
    }

    /// 起播：WAV 走样本管道，其余格式整文件交给系统播放器。
    fn start_audio(&mut self) {
        self.audio_ok = false;
        if self.file_mode {
            let Some(track) = self.player.track() else {
                return;
            };
            let path = track.path.clone();
            match self.output.play_file(&path, self.player.volume()) {
                Ok(()) => self.audio_ok = true,
                Err(error) => self.message = Some(audio::describe_error(&error)),
            }
            return;
        }

        let Some(pcm) = self.pcm.as_ref() else {
            return;
        };
        let (rate, channels, frames) = (pcm.rate, pcm.channels, pcm.frames);
        match self.output.start(rate, channels) {
            Ok(()) => {
                self.audio_ok = true;
                let start = ((self.player.position() * rate as f64) as usize).min(frames);
                self.fed = start;
                self.pump_audio();
            }
            Err(error) => self.message = Some(audio::describe_error(&error)),
        }
    }

    /// 把「当前位置 + 预读量」之前的样本写进管道。
    fn pump_audio(&mut self) {
        if self.player.state() != PlayState::Playing || self.file_mode || !self.audio_ok {
            return;
        }
        let Some(pcm) = self.pcm.as_ref() else {
            return;
        };
        let rate = pcm.rate.max(1) as f64;
        let target = (((self.player.position() + AUDIO_LEAD) * rate) as usize).min(pcm.frames);
        if target <= self.fed {
            return;
        }
        let volume = self.player.volume();
        let mut chunk = pcm.slice_frames(self.fed, target).to_vec();
        if (volume - 1.0).abs() > 1e-3 {
            for sample in chunk.iter_mut() {
                *sample *= volume;
            }
        }
        self.fed = target;
        if let Err(error) = self.output.feed(&chunk) {
            self.audio_ok = false;
            self.message = Some(audio::describe_error(&error));
        }
    }

    /// 用当前位置之前的单声道样本刷新频谱。
    fn update_spectrum(&mut self) {
        let Some(pcm) = self.pcm.as_ref() else {
            self.spectrum.idle();
            return;
        };
        let rate = pcm.rate.max(1);
        let end = ((self.player.position() * rate as f64) as usize).min(pcm.frames);
        let start = end.saturating_sub(FFT_SIZE);
        if end - start < FFT_SIZE / 2 {
            self.spectrum.idle();
            return;
        }
        let mono = pcm.mono(start, end);
        self.spectrum.update(&mono, rate);
    }

    /// 推进一帧；返回是否还有动画（播放或频谱未收敛）。
    fn tick(&mut self, dt: f64) -> bool {
        if self.player.state() == PlayState::Playing {
            match self.player.advance(dt) {
                Advance::TrackChanged => self.load_current(),
                Advance::Finished => {
                    self.output.stop();
                    self.audio_ok = false;
                    self.message = Some(String::from("播放结束"));
                }
                _ => {}
            }
            if self.file_mode && self.audio_ok && !self.output.active() {
                self.advance_file();
            }
            self.pump_audio();
            self.update_spectrum();
        } else {
            self.spectrum.idle();
        }
        self.player.state() == PlayState::Playing || !self.spectrum.is_silent()
    }

    /// 非 WAV 格式由外部进程播放，进程退出即视为放完。
    fn advance_file(&mut self) {
        self.audio_ok = false;
        if self.player.next() {
            self.load_current();
        } else {
            self.player.stop();
            self.output.stop();
            self.message = Some(String::from("播放结束"));
        }
    }

    fn toggle(&mut self) -> bool {
        if self.player.state() == PlayState::Playing {
            self.player.pause();
            self.output.stop();
            self.audio_ok = false;
        } else if self.player.play() {
            self.start_audio();
        }
        self.message = None;
        true
    }

    fn next(&mut self) -> bool {
        if self.player.next() {
            self.load_current();
            self.ensure_visible();
        } else {
            self.message = Some(String::from("已是最后一首"));
        }
        true
    }

    fn prev(&mut self) -> bool {
        if self.player.prev() {
            self.load_current();
            self.ensure_visible();
        } else {
            self.message = Some(String::from("已是第一首"));
        }
        true
    }

    fn select_track(&mut self, index: usize) -> bool {
        if self.player.select(index) {
            self.load_current();
            self.ensure_visible();
            true
        } else {
            false
        }
    }

    fn toggle_shuffle(&mut self) -> bool {
        let on = !self.player.queue.shuffle();
        self.player.queue.set_shuffle(on);
        self.message = Some(format!("{}随机", if on { "开启" } else { "关闭" }));
        true
    }

    fn cycle_repeat(&mut self) -> bool {
        let repeat = self.player.repeat().cycle();
        self.player.queue.set_repeat(repeat);
        self.message = Some(String::from(repeat.label()));
        true
    }

    fn activate(&mut self, control: Control) -> bool {
        match control {
            Control::Prev => self.prev(),
            Control::Play => self.toggle(),
            Control::Next => self.next(),
            Control::Shuffle => self.toggle_shuffle(),
            Control::Repeat => self.cycle_repeat(),
        }
    }

    fn nudge(&mut self, delta: f64) -> bool {
        if !self.player.seek(delta) {
            return false;
        }
        self.message = None;
        if self.player.state() == PlayState::Playing {
            self.start_audio();
        }
        true
    }

    fn seek_to(&mut self, fraction: f32) {
        let duration = self.player.duration();
        if duration <= 0.0 {
            return;
        }
        self.player
            .set_position(fraction as f64 * duration);
        self.message = None;
        if self.player.state() == PlayState::Playing {
            self.start_audio();
        }
    }

    fn nudge_volume(&mut self, delta: f32) -> bool {
        let next = (self.player.volume() + delta).clamp(0.0, 1.0);
        if !self.player.set_volume(next) {
            return false;
        }
        self.message = Some(format!("音量 {:.0}%", next * 100.0));
        true
    }

    /// 让选中行落在可见区里。
    fn ensure_visible(&mut self) {
        let visible = layout::visible_rows(&self.layout()).max(1);
        let index = self.player.queue.index();
        if index < self.scroll {
            self.scroll = index;
        } else if index >= self.scroll + visible {
            self.scroll = index + 1 - visible;
        }
    }

    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        if !pressed {
            return false;
        }
        match keymap::named(code) {
            Some(NamedKey::Space) | Some(NamedKey::Enter) => self.toggle(),
            Some(NamedKey::Left) => self.nudge(-SEEK_STEP),
            Some(NamedKey::Right) => self.nudge(SEEK_STEP),
            Some(NamedKey::Up) => self.nudge_volume(VOLUME_STEP),
            Some(NamedKey::Down) => self.nudge_volume(-VOLUME_STEP),
            Some(NamedKey::PageUp) => self.prev(),
            Some(NamedKey::PageDown) => self.next(),
            Some(NamedKey::Tab) => {
                self.tab = next_tab(self.tab);
                true
            }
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
            's' => self.toggle_shuffle(),
            'r' => self.cycle_repeat(),
            _ => false,
        }
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button != PointerButton::Left {
            return false;
        }
        let (x, y) = (x as f32, y as f32);
        let layout = self.layout();
        self.pressed_control = layout::control_at(&layout, x, y);
        self.pressed_row = if self.tab == Tab::List {
            layout::row_at(&layout, x, y)
        } else {
            None
        };

        if layout::close_at(&layout, x, y) {
            self.quit = true;
            return true;
        }
        if let Some(tab) = layout::tab_at(&layout, x, y) {
            if tab == self.tab {
                return false;
            }
            self.tab = tab;
            self.message = None;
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
        if self.tab == Tab::List {
            if let Some(row) = layout::row_at(&layout, x, y) {
                let index = self.scroll + row;
                if index < self.player.queue.len() {
                    return self.select_track(index);
                }
            }
        }
        false
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        let layout = self.layout();
        let (x, y) = (x as f32, y as f32);
        let close = layout::close_at(&layout, x, y);
        let tab = layout::tab_at(&layout, x, y);
        let control = layout::control_at(&layout, x, y);
        let row = if self.tab == Tab::List {
            layout::row_at(&layout, x, y)
        } else {
            None
        };
        let changed = close != self.hover_close
            || tab != self.hover_tab
            || control != self.hover_control
            || row != self.hover_row;
        self.hover_close = close;
        self.hover_tab = tab;
        self.hover_control = control;
        self.hover_row = row;
        if self.drag_progress {
            self.seek_to(layout::progress_at(&layout, x));
            return true;
        }
        changed
    }

    fn on_release(&mut self) -> bool {
        let was = self.drag_progress
            || self.pressed_control.is_some()
            || self.pressed_row.is_some();
        self.drag_progress = false;
        self.pressed_control = None;
        self.pressed_row = None;
        was
    }

    fn on_scroll(&mut self, value: f64) -> bool {
        let step = if value > 0.0 {
            1
        } else if value < 0.0 {
            -1
        } else {
            0
        };
        if step == 0 {
            return false;
        }
        if self.tab == Tab::List {
            let visible = layout::visible_rows(&self.layout()).max(1);
            let max = self.player.queue.len().saturating_sub(visible);
            let next = (self.scroll as i64 + step * SCROLL_STEP).clamp(0, max as i64) as usize;
            if next == self.scroll {
                return false;
            }
            self.scroll = next;
            return true;
        }
        self.nudge_volume(step as f32 * VOLUME_STEP)
    }

    fn title(&self) -> String {
        self.player
            .track()
            .map(|track| track.display())
            .unwrap_or_else(|| String::from("曲库为空"))
    }

    fn subtitle(&self) -> String {
        match self.player.track() {
            Some(track) if !track.album.is_empty() => {
                format!("{} · {}", track.album, track.format.label())
            }
            Some(track) => format!("{} · {}", track.file_name(), track.format.label()),
            None => String::from("把音频放进曲库目录"),
        }
    }

    fn rows(&self) -> Vec<(String, String)> {
        self.player
            .queue
            .tracks()
            .iter()
            .map(|track| {
                let sub = if track.duration > 0.0 {
                    format!("{} · {}", track.format.label(), clock(track.duration))
                } else {
                    String::from(track.format.label())
                };
                (track.display(), sub)
            })
            .collect()
    }

    fn scene<'a>(&'a self, title: &'a str, subtitle: &'a str, rows: &'a [(String, String)]) -> Scene<'a> {
        Scene {
            tokens: &self.tokens,
            shape: &self.shape,
            scale: self.scale,
            layout: self.layout(),
            tab: self.tab,
            title,
            subtitle,
            state: self.player.state(),
            progress: self.player.progress(),
            position: self.player.position(),
            duration: self.player.duration(),
            volume: self.player.volume(),
            bars: self.spectrum.bars(),
            peaks: self.spectrum.peaks(),
            rows,
            selected: self.player.queue.index(),
            scroll: self.scroll,
            shuffle: self.player.queue.shuffle(),
            repeat: self.player.repeat(),
            accent: self.accent,
            cover: self.cover.as_ref(),
            message: self.message.as_deref(),
            close: Feedback {
                hover: self.top_hover.value(0),
                press: 0.0,
            },
            tabs: self.top_hover.values().get(1..).unwrap_or(&[]),
            controls: &self.bar_fb,
            row_feedback: &self.row_fb,
        }
    }

    /// 把指针落点推给各进度集，返回是否还有过渡在跑。
    fn sync_feedback(&mut self, now: Instant) -> bool {
        let hovered = if self.hover_close {
            Some(0)
        } else {
            self.hover_tab
                .and_then(|tab| Tab::ALL.iter().position(|item| *item == tab))
                .map(|index| index + 1)
        };
        let top = self.top_hover.sync(Tab::ALL.len() + 1, hovered, now);

        let hovered_control = self
            .hover_control
            .and_then(|control| Control::ALL.iter().position(|item| *item == control));
        let pressed_control = self
            .pressed_control
            .and_then(|control| Control::ALL.iter().position(|item| *item == control));
        let bar = self
            .bar_fb
            .sync(Control::ALL.len(), hovered_control, pressed_control, now);

        let rows = if self.tab == Tab::List {
            layout::visible_rows(&self.layout())
        } else {
            0
        };
        let row = self
            .row_fb
            .sync(rows, self.hover_row, self.pressed_row, now);
        top || bar || row
    }
}

fn tab_from_view(view: MusicView) -> Tab {
    match view {
        MusicView::Vinyl => Tab::Vinyl,
        MusicView::Spectrum => Tab::Spectrum,
        MusicView::List => Tab::List,
    }
}

fn next_tab(tab: Tab) -> Tab {
    match tab {
        Tab::Vinyl => Tab::Spectrum,
        Tab::Spectrum => Tab::List,
        Tab::List => Tab::Vinyl,
    }
}

pub fn run() -> ExitCode {
    match main_loop() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-music: {message}");
            ExitCode::FAILURE
        }
    }
}

fn main_loop() -> Result<(), String> {
    let mut state = MusicApp::new();
    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Music);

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
                    if !view.is_empty() {
                        state.open(&paths::expand_tilde(&view));
                        dirty = true;
                    }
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
                    dirty |= if *pressed {
                        state.on_click(*button, *x, *y)
                    } else {
                        state.on_release()
                    };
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
        let mut animating = state.tick(dt);
        animating |= state.sync_feedback(now);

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

        let title = state.title();
        let subtitle = state.subtitle();
        let rows = state.rows();
        let scene = state.scene(&title, &subtitle, &rows);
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
    let options = WindowOptions::app("yl-music", "音乐播放器", WIDTH, HEIGHT);
    app.create_window(&options)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use yl_core::config::Config;

    fn test_app() -> MusicApp {
        let config = Config::default();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
        let mut track = Track::from_path(Path::new("a.wav")).expect("合法扩展名");
        track.duration = 100.0;
        MusicApp {
            config,
            tokens,
            shape: Shape::from_bar(16, 12),
            scale: TypeScale::from_base(13),
            font: String::from("sans"),
            size: (WIDTH, HEIGHT),
            player: Player::new(Queue::new(vec![track])),
            output: Output::new(),
            spectrum: Spectrum::new(48, 0.72),
            tab: Tab::Vinyl,
            scroll: 0,
            cover: None,
            accent: tokens.primary,
            message: None,
            pcm: None,
            fed: 0,
            drag_progress: false,
            hover_close: false,
            hover_tab: None,
            hover_control: None,
            hover_row: None,
            pressed_control: None,
            pressed_row: None,
            top_hover: HoverSet::new(MotionSpec::still()),
            bar_fb: FeedbackSet::new(MotionSpec::still()),
            row_fb: FeedbackSet::new(MotionSpec::still()),
            file_mode: false,
            audio_ok: false,
            quit: false,
        }
    }

    #[test]
    fn space_toggles_play_state() {
        let mut app = test_app();
        assert_eq!(app.player.state(), PlayState::Stopped);
        assert!(app.on_key(57, true));
        assert_eq!(app.player.state(), PlayState::Playing);
        assert!(app.on_key(57, true));
        assert_eq!(app.player.state(), PlayState::Paused);
    }

    #[test]
    fn arrows_seek_and_adjust_volume() {
        let mut app = test_app();
        let before = app.player.position();
        assert!(app.on_key(106, true));
        assert!((app.player.position() - before - SEEK_STEP).abs() < 1e-6);
        let volume = app.player.volume();
        assert!(app.on_key(103, true));
        assert!((app.player.volume() - volume - VOLUME_STEP).abs() < 1e-6);
    }

    #[test]
    fn tab_click_switches_view() {
        let mut app = test_app();
        let rects = layout::tab_rects(&app.layout());
        let (tab, rect) = rects[1];
        assert!(app.on_click(
            PointerButton::Left,
            rect.center_x() as f64,
            rect.center_y() as f64
        ));
        assert_eq!(app.tab, tab);
    }

    #[test]
    fn progress_click_seeks_proportionally() {
        let mut app = test_app();
        let layout = app.layout();
        let x = layout.progress.center_x() as f64;
        let y = layout.progress.center_y() as f64;
        assert!(app.on_click(PointerButton::Left, x, y));
        assert!((app.player.position() - 50.0).abs() < 0.5);
        assert!(app.drag_progress);
        assert!(app.on_motion((layout.progress.x + 5.0) as f64, y));
        assert!(app.player.position() < 1.0);
        assert!(app.on_release());
        assert!(!app.drag_progress);
    }

    #[test]
    fn row_click_selects_track() {
        let mut app = test_app();
        let mut second = Track::from_path(Path::new("b.wav")).expect("合法扩展名");
        second.duration = 10.0;
        app.player.queue = Queue::new(vec![
            Track::from_path(Path::new("a.wav")).expect("合法扩展名"),
            second,
        ]);
        app.tab = Tab::List;
        let rect = layout::row_rect(&app.layout(), 1);
        assert!(app.on_click(
            PointerButton::Left,
            rect.center_x() as f64,
            rect.center_y() as f64
        ));
        assert_eq!(app.player.queue.index(), 1);
    }

    #[test]
    fn hover_moves_top_bar_progress() {
        let mut app = test_app();
        let rects = layout::tab_rects(&app.layout());
        let (_, rect) = rects[2];
        assert!(app.on_motion(rect.center_x() as f64, rect.center_y() as f64));
        app.sync_feedback(Instant::now());
        assert_eq!(app.top_hover.value(3), 1.0, "第三个标签应完全悬停");
        assert_eq!(app.top_hover.value(0), 0.0, "关闭按钮不应被点亮");
    }

    #[test]
    fn press_marks_control_until_release() {
        let mut app = test_app();
        let (_, rect) = layout::control_rects(&app.layout())[1];
        assert!(app.on_click(
            PointerButton::Left,
            rect.center_x() as f64,
            rect.center_y() as f64
        ));
        assert_eq!(app.pressed_control, Some(Control::Play));
        app.sync_feedback(Instant::now());
        assert_eq!(app.bar_fb.get(1).press, 1.0);
        assert!(app.on_release());
        assert_eq!(app.pressed_control, None);
        app.sync_feedback(Instant::now());
        assert_eq!(app.bar_fb.get(1).press, 0.0);
    }

    #[test]
    fn escape_requests_quit() {
        let mut app = test_app();
        assert!(!app.quit);
        assert!(app.on_key(1, true));
        assert!(app.quit);
    }

    #[test]
    fn scroll_clamps_list_and_volume() {
        let mut app = test_app();
        assert!(app.on_scroll(1.0));
        assert!(app.player.volume() > 0.7);

        app.tab = Tab::List;
        assert!(!app.on_scroll(-1.0), "只有一行时滚不动");
    }

    #[test]
    fn repeat_cycles_through_all_modes() {
        let mut app = test_app();
        let before = app.player.repeat();
        assert!(app.on_key(19, true), "R 键切换循环模式");
        assert_ne!(app.player.repeat(), before);
    }

    #[test]
    fn tick_stops_when_paused() {
        let mut app = test_app();
        assert!(!app.tick(0.1));
        app.on_key(57, true);
        assert!(app.tick(0.1));
    }
}