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
    load_config, palette_from, text_engine_for, Color, FeedbackSet, Frame,
    MotionSpec, Shape, Slide, TextEngine, Tokens, Tween, TypeScale,
};
use yl_wayland::{
    App, Event, InputEvent, PointerButton, SurfaceId, WindowOptions,
};

use crate::audio::{self, Output};
use crate::layout::{self, Control, Layout, Tab};
use crate::library::{self, Format, Queue, Track};
use crate::lyrics::{self, Lyrics};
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
/// 唱片转速：一圈 10 秒。真黑胶 33⅓ 转/分约 1.8 秒一圈，照着转会让人眼晕，
/// 这里放慢到「看得出在转、又不抢注意力」的节奏。
const DISC_SPIN_DEG_PER_SEC: f32 = 36.0;
/// 歌词滚动的平滑时间常数：约 0.35 秒滑到当前行，慢到看得见、快到不拖沓。
const LYRIC_SMOOTH_SEC: f32 = 0.35;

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
    /// 上一张封面：切歌时垫在底下，新封面淡入盖上去，形成交叉过渡。
    cover_prev: Option<Image>,
    /// 封面交叉淡入进度，`0` 只看得到旧封面，`1` 只看得到新封面。
    cover_fade: Tween,
    /// 动画参数快照，重建各进度集与封面过渡时都要用。
    motion: MotionSpec,
    accent: Color,
    message: Option<String>,
    pcm: Option<wav::Pcm>,
    fed: usize,
    /// 频谱取样的复用缓冲区：避免每帧为单声道混音新建一个 `Vec`。
    mono_buf: Vec<f32>,
    drag_progress: bool,
    hover_close: bool,
    hover_tab: Option<Tab>,
    hover_control: Option<Control>,
    hover_row: Option<usize>,
    pressed_control: Option<Control>,
    pressed_row: Option<usize>,
    /// 顶部条目按下进度：`0` 是关闭按钮，`1..` 是标签（与 `Tab::ALL` 对齐）。
    pressed_top: Option<usize>,
    top_fb: FeedbackSet,
    bar_fb: FeedbackSet,
    row_fb: FeedbackSet,
    /// 标签栏选中指示的滑动位置，单位是「第几项」，可能是小数。
    tab_slide: Slide,
    file_mode: bool,
    audio_ok: bool,
    /// 唱片当前转角（度，顺时针）。播放时按真实时间累加，暂停即停。
    spin: f32,
    /// 当前曲目的歌词。切歌时整体替换，不会残留上一首。
    lyrics: Lyrics,
    /// 正在唱的行；`None` 表示前奏或纯文本歌词。
    lyric_line: Option<usize>,
    /// 平滑后的滚动中心（单位：行，可为小数），逐帧向当前行靠拢。
    lyric_scroll: f32,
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
            shape: Shape::from_bar(
                config.bar.island_radius,
                config.bar.chip_radius,
            ),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            config,
            size: (WIDTH, HEIGHT),
            player: Player::new(Queue::new(Vec::new())),
            output: Output::new(),
            scroll: 0,
            cover: None,
            cover_prev: None,
            cover_fade: Tween::finished(1.0),
            motion,
            message: None,
            pcm: None,
            fed: 0,
            mono_buf: Vec::with_capacity(FFT_SIZE),
            drag_progress: false,
            hover_close: false,
            hover_tab: None,
            hover_control: None,
            hover_row: None,
            pressed_control: None,
            pressed_row: None,
            pressed_top: None,
            top_fb: FeedbackSet::new(motion),
            bar_fb: FeedbackSet::new(motion),
            row_fb: FeedbackSet::new(motion),
            tab_slide: Slide::new(motion),
            file_mode: false,
            audio_ok: false,
            spin: 0.0,
            lyrics: Lyrics::default(),
            lyric_line: None,
            lyric_scroll: 0.0,
            quit: false,
        };
        // 启动时的标签直接落到当前位置，不播一次滑动。
        app.tab_slide.snap_to(app.tab.index() as f32);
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
        self.shape = Shape::from_bar(
            self.config.bar.island_radius,
            self.config.bar.chip_radius,
        );
        self.font = self.config.bar.font.clone();
        self.spectrum = Spectrum::new(
            self.config.music.spectrum_bars as usize,
            self.config.music.spectrum_decay as f32,
        );
        let motion = MotionSpec::from_config(&self.config.motion);
        self.motion = motion;
        self.top_fb = FeedbackSet::new(motion);
        self.bar_fb = FeedbackSet::new(motion);
        self.row_fb = FeedbackSet::new(motion);
        // 动效配置可能变了，指示器直接落到当前标签，避免重建后再滑一遍。
        self.tab_slide = Slide::new(motion);
        self.tab_slide.snap_to(self.tab.index() as f32);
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
        // 旧封面先留着做淡出底层；没有新封面时它会随着本次装载一起被丢弃。
        self.cover_prev = self.cover.take();
        self.cover_fade = Tween::finished(1.0);
        self.lyrics = Lyrics::default();
        self.lyric_line = None;
        self.lyric_scroll = 0.0;
        self.spectrum.reset();
        self.tokens = Tokens::from_palette(&palette_from(&self.config));
        self.accent = self.tokens.primary;

        let Some(track) = self.player.track() else {
            return;
        };
        let path = track.path.clone();
        let format = track.format;

        let tags = meta::read(&path);
        // 歌词优先取 ID3 内嵌的 USLT，其次取同目录同名的 .lrc。
        let lyrics = tags
            .lyrics
            .as_deref()
            .map(Lyrics::parse)
            .filter(|lyrics| !lyrics.is_empty())
            .or_else(|| {
                lyrics::sidecar(&path)
                    .map(|text| Lyrics::parse(&text))
                    .filter(|lyrics| !lyrics.is_empty())
            });
        if let Some(lyrics) = lyrics {
            self.lyrics = lyrics;
            // 新歌的第一帧就直接落在正确的那一行，不从第一句滚过来。
            self.sync_lyrics(0.0);
        }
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
                self.cover_fade = self.motion.enter();
            }
        }
        if self.cover.is_none() {
            // 这首没有内嵌封面：旧封面直接收掉，不留一张画不出来的图。
            self.cover_prev = None;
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
                    None => {
                        self.message =
                            Some(format!("无法解码 {}", path.display()))
                    }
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
                Err(error) => {
                    self.message = Some(audio::describe_error(&error))
                }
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
                let start = ((self.player.position() * rate as f64) as usize)
                    .min(frames);
                self.fed = start;
                self.pump_audio();
            }
            Err(error) => self.message = Some(audio::describe_error(&error)),
        }
    }

    /// 把「当前位置 + 预读量」之前的样本写进管道。
    fn pump_audio(&mut self) {
        if self.player.state() != PlayState::Playing
            || self.file_mode
            || !self.audio_ok
        {
            return;
        }
        let Some(pcm) = self.pcm.as_ref() else {
            return;
        };
        let rate = pcm.rate.max(1) as f64;
        let target = (((self.player.position() + AUDIO_LEAD) * rate) as usize)
            .min(pcm.frames);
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

    /// 用当前位置之前的单声道样本刷新频谱；`dt` 是真实帧间隔。
    fn update_spectrum(&mut self, dt: f64) {
        let dt = dt as f32;
        let Some(pcm) = self.pcm.as_ref() else {
            self.spectrum.idle_dt(dt);
            return;
        };
        let rate = pcm.rate.max(1);
        let end =
            ((self.player.position() * rate as f64) as usize).min(pcm.frames);
        let start = end.saturating_sub(FFT_SIZE);
        if end - start < FFT_SIZE / 2 {
            self.spectrum.idle_dt(dt);
            return;
        }
        pcm.mono_into(start, end, &mut self.mono_buf);
        self.spectrum.update_dt(&self.mono_buf, rate, dt);
    }

    /// 推进一帧；返回是否还有动画（播放、频谱或封面过渡未收敛）。
    fn tick(&mut self, dt: f64) -> bool {
        // 封面交叉淡入独立于播放状态：暂停中切歌也要把过渡走完。
        let mut fading = false;
        if !self.cover_fade.done() {
            self.cover_fade.advance((dt * 1000.0) as f32);
            fading = true;
            if self.cover_fade.done() {
                // 过渡收尾：底层那张封面已经看不见了，及时释放。
                self.cover_prev = None;
            }
        }
        if self.player.state() == PlayState::Playing {
            // 唱片跟着真实时间转：暂停就停在原地，切歌、拖动进度都不会让
            // 盘面跳一下——角度是独立累加的，不挂在播放位置上。
            self.spin = (self.spin + dt as f32 * DISC_SPIN_DEG_PER_SEC) % 360.0;
            match self.player.advance(dt) {
                Advance::TrackChanged => self.load_current(),
                Advance::Finished => {
                    self.output.stop();
                    self.audio_ok = false;
                    self.message = Some(String::from("播放结束"));
                }
                _ => {}
            }
            self.sync_lyrics(dt);
            if self.file_mode && self.audio_ok && !self.output.active() {
                self.advance_file();
            }
            self.pump_audio();
            self.update_spectrum(dt);
        } else {
            self.spectrum.idle_dt(dt as f32);
            // 暂停时不做滚动动画，直接落到当前行：否则在换行途中按下暂停，
            // 歌词会停在半行高度上，而静止状态下又不会再有帧来把它补完。
            self.sync_lyrics(0.0);
        }
        self.player.state() == PlayState::Playing
            || !self.spectrum.is_silent()
            || fading
    }

    /// 按播放进度定位当前歌词行，并把滚动位置平滑过去。
    ///
    /// `dt` 为 0 时直接落到目标：切歌、暂停中拖动进度都不该看到滚动过程。
    fn sync_lyrics(&mut self, dt: f64) {
        let target = self.lyrics.active(self.player.position());
        self.lyric_line = target;
        let goal = target.map(|index| index as f32).unwrap_or(0.0);
        if dt <= 0.0 {
            self.lyric_scroll = goal;
            return;
        }
        // 指数趋近，与帧率无关：帧间隔变了，滑到目标的时间也不变。
        let k = 1.0 - (-dt as f32 / LYRIC_SMOOTH_SEC).exp();
        self.lyric_scroll += (goal - self.lyric_scroll) * k;
        if (goal - self.lyric_scroll).abs() < 0.02 {
            self.lyric_scroll = goal;
        }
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
        self.message =
            Some(format!("{}随机", if on { "开启" } else { "关闭" }));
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
        // 拖动进度是「跳」，歌词直接落到目标行，不滑过中间那些句子。
        self.sync_lyrics(0.0);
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
        self.player.set_position(fraction as f64 * duration);
        // 拖进度条也是「跳」：暂停时没有下一帧来补，歌词必须当场对齐。
        self.sync_lyrics(0.0);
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
        self.pressed_top = if layout::close_at(&layout, x, y) {
            Some(0)
        } else {
            layout::tab_at(&layout, x, y)
                .and_then(|tab| Tab::ALL.iter().position(|item| *item == tab))
                .map(|index| index + 1)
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
            || self.pressed_row.is_some()
            || self.pressed_top.is_some();
        self.drag_progress = false;
        self.pressed_control = None;
        self.pressed_row = None;
        self.pressed_top = None;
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
            let next = (self.scroll as i64 + step * SCROLL_STEP)
                .clamp(0, max as i64) as usize;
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
            Some(track) => {
                format!("{} · {}", track.file_name(), track.format.label())
            }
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
                    format!(
                        "{} · {}",
                        track.format.label(),
                        clock(track.duration)
                    )
                } else {
                    String::from(track.format.label())
                };
                (track.display(), sub)
            })
            .collect()
    }

    fn scene<'a>(
        &'a self,
        title: &'a str,
        subtitle: &'a str,
        rows: &'a [(String, String)],
    ) -> Scene<'a> {
        Scene {
            tokens: &self.tokens,
            shape: &self.shape,
            scale: self.scale,
            layout: self.layout(),
            tab: self.tab,
            tab_slide: self.tab_slide.value(),
            title,
            subtitle,
            state: self.player.state(),
            progress: self.player.progress(),
            position: self.player.position(),
            spin: self.spin,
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
            cover_prev: self.cover_prev.as_ref(),
            cover_fade: self.cover_fade.value(),
            lyrics: &self.lyrics,
            lyric_line: self.lyric_line,
            lyric_scroll: self.lyric_scroll,
            message: self.message.as_deref(),
            close: self.top_fb.get(0),
            tabs_hover: self.top_fb.hover().get(1..).unwrap_or(&[]),
            tabs_press: self.top_fb.press().get(1..).unwrap_or(&[]),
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
        let top = self.top_fb.sync(
            Tab::ALL.len() + 1,
            hovered,
            self.pressed_top,
            now,
        );

        let hovered_control = self.hover_control.and_then(|control| {
            Control::ALL.iter().position(|item| *item == control)
        });
        let pressed_control = self.pressed_control.and_then(|control| {
            Control::ALL.iter().position(|item| *item == control)
        });
        let bar = self.bar_fb.sync(
            Control::ALL.len(),
            hovered_control,
            pressed_control,
            now,
        );

        let rows = if self.tab == Tab::List {
            layout::visible_rows(&self.layout())
        } else {
            0
        };
        let row = self
            .row_fb
            .sync(rows, self.hover_row, self.pressed_row, now);
        let tab = self.tab_slide.sync(self.tab.index() as f32, now);
        top || bar || row || tab
    }
}

fn tab_from_view(view: MusicView) -> Tab {
    match view {
        MusicView::Vinyl => Tab::Vinyl,
        MusicView::Spectrum => Tab::Spectrum,
        MusicView::Lyrics => Tab::Lyrics,
        MusicView::List => Tab::List,
    }
}

fn next_tab(tab: Tab) -> Tab {
    match tab {
        Tab::Vinyl => Tab::Spectrum,
        Tab::Spectrum => Tab::Lyrics,
        Tab::Lyrics => Tab::List,
        Tab::List => Tab::Vinyl,
    }
}

/// 比较两帧预乘 ARGB 像素，返回「确实变了」的包围盒 `(x, y, 宽, 高)`。
///
/// 返回 `None` 表示没法比较（缓冲比声明的尺寸短），调用方按整帧提交；
/// 返回空矩形表示两帧完全一致，这次提交可以直接跳过。
///
/// 逐行先比一整行：没变的行直接跳过，静止画面（只有一两个控件在动）几乎
/// 不花时间。有差异的行再从两端向中间找第一个不同的像素，并按 4 像素一档
/// 粗扫——宽窗口左侧那一大片没动的区域不会被逐像素走一遍。
fn frame_damage(
    previous: &[u8],
    current: &[u8],
    width: u32,
    height: u32,
) -> Option<(i32, i32, i32, i32)> {
    let stride = width as usize * 4;
    let cols = width as usize;
    let len = stride * height as usize;
    if previous.len() < len || current.len() < len || len == 0 {
        return None;
    }
    let mut first_row: Option<usize> = None;
    let mut last_row = 0usize;
    for row in 0..height as usize {
        let start = row * stride;
        if previous[start..start + stride] != current[start..start + stride] {
            if first_row.is_none() {
                first_row = Some(row);
            }
            last_row = row;
        }
    }
    let Some(first_row) = first_row else {
        return Some((0, 0, 0, 0));
    };
    let mut min_x = cols;
    let mut max_x = 0usize;
    for row in first_row..=last_row {
        let start = row * stride;
        let mut lo = 0usize;
        while lo + 4 <= cols
            && previous[start + lo * 4..start + lo * 4 + 16]
                == current[start + lo * 4..start + lo * 4 + 16]
        {
            lo += 4;
        }
        while lo < cols
            && previous[start + lo * 4..start + lo * 4 + 4]
                == current[start + lo * 4..start + lo * 4 + 4]
        {
            lo += 1;
        }
        if lo == cols {
            continue;
        }
        let mut hi = cols;
        while hi >= lo + 4
            && previous[start + (hi - 4) * 4..start + hi * 4]
                == current[start + (hi - 4) * 4..start + hi * 4]
        {
            hi -= 4;
        }
        while hi > lo
            && previous[start + (hi - 1) * 4..start + hi * 4]
                == current[start + (hi - 1) * 4..start + hi * 4]
        {
            hi -= 1;
        }
        min_x = min_x.min(lo);
        max_x = max_x.max(hi - 1);
    }
    Some((
        min_x as i32,
        first_row as i32,
        (max_x + 1 - min_x) as i32,
        (last_row + 1 - first_row) as i32,
    ))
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
    app.set_wake_fd(listener.wake_fd());

    // 窗口尺寸：上次记住的优先，否则按配置档位缩放基准尺寸。
    let mut sizing = yl_core::window::WindowSizing::new(
        "yl-music",
        &load_config(),
        (WIDTH, HEIGHT),
    );

    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    let mut engine: Option<TextEngine> = Some(text_engine_for(&state.font));
    let mut dirty = true;
    let mut last = Instant::now();
    // 提交缓冲复用：每帧 6MB 的 ARGB 数据不必反复分配再释放。
    let mut pixels = Vec::new();
    // 上一帧已经提交出去的像素：用来算出「这一帧到底改了哪块」。
    // 和 `pixels` 逐帧交换，两边都是整帧缓冲，交换本身零拷贝。
    let mut shown = Vec::new();
    let mut shown_size = (0u32, 0u32);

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
                        // 顶栏空白处按下即请求拖动：交给合成器接管之后，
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
                            state.on_click(*button, *x, *y)
                        }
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
            sizing.flush();
            continue;
        };

        let title = state.title();
        let subtitle = state.subtitle();
        let rows = state.rows();
        let scene = state.scene(&title, &subtitle, &rows);
        paint::draw(&mut frame.canvas, &mut frame.text, &scene);

        frame.canvas.to_argb8888_premultiplied_into(&mut pixels);
        let width = frame.canvas.width();
        let height = frame.canvas.height();
        let Some(id) = surface else {
            continue;
        };
        // 只有和上一帧尺寸一致时才有比较的意义；否则整帧重提交。
        let comparable =
            shown_size == (width, height) && shown.len() == pixels.len();
        let damage = if comparable {
            frame_damage(&shown, &pixels, width, height)
        } else {
            None
        };
        app.commit_frame_damaged(id, &pixels, width, height, damage)
            .map_err(|error| error.to_string())?;
        // 换到下一帧的写入缓冲：旧的一帧变成「上一帧」，全程零拷贝。
        std::mem::swap(&mut shown, &mut pixels);
        shown_size = (width, height);

        if state.quit {
            return Ok(());
        }
    }
}

fn open_surface(app: &mut App, size: (u32, u32)) -> Result<SurfaceId, String> {
    let options = WindowOptions::app("yl-music", "音乐播放器", size.0, size.1);
    app.create_window(&options)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Duration;
    use yl_core::config::Config;

    fn test_app() -> MusicApp {
        let config = Config::default();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
        let mut track =
            Track::from_path(Path::new("a.wav")).expect("合法扩展名");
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
            cover_prev: None,
            cover_fade: Tween::finished(1.0),
            motion: MotionSpec::still(),
            accent: tokens.primary,
            message: None,
            pcm: None,
            fed: 0,
            mono_buf: Vec::with_capacity(FFT_SIZE),
            drag_progress: false,
            hover_close: false,
            hover_tab: None,
            hover_control: None,
            hover_row: None,
            pressed_control: None,
            pressed_row: None,
            pressed_top: None,
            top_fb: FeedbackSet::new(MotionSpec::still()),
            bar_fb: FeedbackSet::new(MotionSpec::still()),
            row_fb: FeedbackSet::new(MotionSpec::still()),
            tab_slide: Slide::new(MotionSpec::still()),
            file_mode: false,
            audio_ok: false,
            spin: 0.0,
            lyrics: Lyrics::default(),
            lyric_line: None,
            lyric_scroll: 0.0,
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
    fn disc_spin_advances_only_while_playing() {
        let mut app = test_app();
        assert!(app.on_key(57, true));
        app.tick(0.5);
        let spun = app.spin;
        assert!(
            (spun - 0.5 * DISC_SPIN_DEG_PER_SEC).abs() < 1e-3,
            "播放时唱片应转起来：{spun}"
        );
        assert!(app.on_key(57, true));
        app.tick(0.5);
        assert_eq!(app.spin, spun, "暂停后唱片应停在原地");
    }

    #[test]
    fn cover_fade_settles_and_drops_previous() {
        let mut app = test_app();
        // 单测里默认用静止动效，这里换回真实配置，让过渡真的走起来。
        app.motion = MotionSpec::from_config(&app.config.motion);
        let image = Image {
            width: 2,
            height: 2,
            pixels: [200u8, 40, 40, 255].repeat(4),
        };
        app.cover = Some(image.clone());
        app.cover_prev = Some(image);
        app.cover_fade = app.motion.enter();
        assert!(!app.cover_fade.done());
        let mut frames = 0;
        while !app.cover_fade.done() && frames < 120 {
            assert!(app.tick(0.016), "过渡未完成前应继续请求帧");
            frames += 1;
        }
        assert!(app.cover_fade.done(), "过渡应在有限帧内收尾");
        assert!(app.cover_prev.is_none(), "收尾后应释放上一张封面");
        assert!(!app.tick(0.016), "过渡结束后静止状态不再请求帧");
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
    fn tab_indicator_slides_between_tabs() {
        let mut app = test_app();
        // 测试环境关掉动画，指示器应立刻落到目标标签。
        app.tab = Tab::Spectrum;
        app.sync_feedback(Instant::now());
        assert_eq!(app.tab_slide.value(), 1.0, "关掉动画时指示器立刻到位");
    }

    #[test]
    fn tab_indicator_animates_towards_target() {
        let mut app = test_app();
        let config = Config::default();
        app.tab_slide = Slide::new(MotionSpec::from_config(&config.motion));
        app.tab_slide.snap_to(0.0);
        app.tab = Tab::Lyrics;
        let start = Instant::now();
        assert!(app.sync_feedback(start), "切页后应请求帧");
        let mut now = start;
        let mut middle = 0.0;
        for _ in 0..10 {
            now += Duration::from_millis(16);
            app.sync_feedback(now);
            middle = app.tab_slide.value();
        }
        assert!(
            middle > 0.0 && middle < 2.0,
            "约 160ms 后应仍在两项之间：{middle}"
        );
    }

    #[test]
    fn lyrics_highlight_follows_position() {
        let mut app = test_app();
        app.lyrics = Lyrics::parse("[00:05.00]第一句\n[00:40.00]第二句");
        app.sync_lyrics(0.0);
        assert_eq!(app.lyric_line, None, "前奏阶段不高亮");
        assert!(app.player.seek(10.0));
        app.sync_lyrics(0.0);
        assert_eq!(app.lyric_line, Some(0));
        assert!(app.player.seek(35.0));
        app.sync_lyrics(0.0);
        assert_eq!(app.lyric_line, Some(1));
    }

    #[test]
    fn lyrics_scroll_smooths_instead_of_jumping() {
        let mut app = test_app();
        app.lyrics = Lyrics::parse("[00:00.00]一\n[00:30.00]二\n[00:60.00]三");
        app.sync_lyrics(0.0);
        assert_eq!(app.lyric_line, Some(0));
        assert!(app.player.seek(65.0));
        app.sync_lyrics(0.05);
        assert_eq!(app.lyric_line, Some(2));
        assert!(
            app.lyric_scroll > 0.0 && app.lyric_scroll < 2.0,
            "应逐帧靠近而不是瞬移：{}",
            app.lyric_scroll
        );
        // 足够长的帧间隔后应收敛到目标行，不留残余偏移。
        app.sync_lyrics(2.0);
        assert!((app.lyric_scroll - 2.0).abs() < 1e-6);
    }

    #[test]
    fn pausing_settles_lyric_scroll() {
        let mut app = test_app();
        app.lyrics = Lyrics::parse("[00:00.00]一\n[00:30.00]二");
        assert!(app.on_key(57, true), "先进入播放");
        app.player.set_position(31.0);
        app.tick(0.05);
        assert!(app.lyric_scroll < 1.0, "换行中应还在滚动");
        assert!(app.on_key(57, true), "暂停");
        app.tick(0.05);
        assert!((app.lyric_scroll - 1.0).abs() < 1e-6, "暂停后应落到当前行");
    }

    #[test]
    fn seeking_while_paused_snaps_lyrics() {
        let mut app = test_app();
        app.lyrics = Lyrics::parse("[00:05.00]一\n[00:70.00]二");
        app.sync_lyrics(0.0);
        assert_eq!(app.lyric_line, None);
        app.seek_to(0.8);
        assert_eq!(app.lyric_line, Some(1), "暂停拖动后应立刻高亮新的一句");
        assert!((app.lyric_scroll - 1.0).abs() < 1e-6, "不应停在半路");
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
        let mut second =
            Track::from_path(Path::new("b.wav")).expect("合法扩展名");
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
        assert_eq!(app.top_fb.get(3).hover, 1.0, "第三个标签应完全悬停");
        assert_eq!(app.top_fb.get(0).hover, 0.0, "关闭按钮不应被点亮");
    }

    #[test]
    fn press_marks_tab_until_release() {
        let mut app = test_app();
        let (_, rect) = layout::tab_rects(&app.layout())[1];
        assert!(app.on_click(
            PointerButton::Left,
            rect.center_x() as f64,
            rect.center_y() as f64
        ));
        assert_eq!(app.pressed_top, Some(2), "第二个标签槽位应为 2");
        app.sync_feedback(Instant::now());
        assert_eq!(app.top_fb.get(2).press, 1.0);
        assert!(app.on_release());
        assert_eq!(app.pressed_top, None);
        app.sync_feedback(Instant::now());
        assert_eq!(app.top_fb.get(2).press, 0.0);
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

    #[test]
    fn frame_damage_reports_nothing_for_identical_frames() {
        let previous = vec![0u8; 8 * 6 * 4];
        let current = previous.clone();
        assert_eq!(
            frame_damage(&previous, &current, 8, 6),
            Some((0, 0, 0, 0)),
            "完全一致时不该有脏区"
        );
    }

    #[test]
    fn frame_damage_bounds_the_changed_pixels() {
        let previous = vec![0u8; 8 * 6 * 4];
        let mut current = previous.clone();
        // 改 (2,1) 与 (5,3)：包围盒应是 x=2..6、y=1..4
        current[(8 + 2) * 4] = 1;
        current[(3 * 8 + 5) * 4] = 1;
        assert_eq!(frame_damage(&previous, &current, 8, 6), Some((2, 1, 4, 3)));
    }

    #[test]
    fn frame_damage_rejects_short_buffers() {
        let previous = vec![0u8; 8 * 6 * 4];
        let current = vec![0u8; 8 * 6 * 4 - 4];
        assert_eq!(frame_damage(&previous, &current, 8, 6), None);
    }
}
