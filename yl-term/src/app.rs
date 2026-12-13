//! 终端组件：窗口生命周期、事件分发与帧提交。
//!
//! 与 `yl-panel` 采用同一套结构：阻塞等事件、按需重绘、尺寸变化才重建表面。
//! 唯一的差别是事件源有两个——Wayland 连接与 PTY 唤醒管道，两者并进同一次
//! `poll`，因此终端输出的延迟只取决于合成器，不取决于轮询间隔。

use std::process::ExitCode;

use yl_core::generated::TermFile;
use yl_core::keymap;
use yl_ipc::transport::Listener;
use yl_ipc::{Component, ComponentRequest};
use yl_ui::{
    chrome, load_term, text_engine_for, Chrome, ChromeScene, ChromeSpec, Frame, Insets, Rect,
    Shape, Spacing, TextEngine, Tokens, TypeScale,
};
use yl_wayland::{
    App, Event, InputEvent, LayerOptions, PointerButton, SurfaceId,
    WindowOptions,
};

use crate::clipboard;
use crate::input::{self, Modifiers};
use crate::paint::{self, Palette, Renderer, View};
use crate::pty::{self, Pty, Reader};
use crate::select::{self, Point, Selection};
use crate::vt::Parser;

/// 默认窗口尺寸：900×560 在 1080p 下留出足够上下文，又不至于遮住整屏。
pub const WIDTH: u32 = 900;
pub const HEIGHT: u32 = 560;

/// 没有任何事件时的等待上限：只是兜底，正常唤醒靠 PTY 管道与 Wayland fd。
const IDLE_WAIT_MS: i32 = 500;
/// 滚轮一格滚几行。
const WHEEL_LINES: usize = 3;

/// 终端状态：屏幕模型 + 视图状态，不含窗口句柄。
struct Term {
    file: TermFile,
    palette: Palette,
    tokens: Tokens,
    shape: Shape,
    scale: TypeScale,
    parser: Parser,
    mods: Modifiers,
    view: View,
    /// 拖拽选区的锚点。
    anchor: Option<Point>,
    cols: usize,
    rows: usize,
    /// 指针是否停在关闭按钮上。
    hover_close: bool,
    quit: bool,
}

impl Term {
    fn new(file: TermFile) -> Self {
        let palette = Palette::from(&file.colors, file.opacity);
        let tokens = Tokens::from_term(&file.colors, file.opacity);
        let parser = Parser::new(80, 24, file.scrollback as usize);
        let scale = TypeScale::from_base(file.font_size);
        Self {
            file,
            palette,
            tokens,
            shape: Shape::from_bar(16, 12),
            scale,
            parser,
            mods: Modifiers::default(),
            view: View {
                scroll: 0,
                selection: None,
                block_cursor: true,
            },
            anchor: None,
            cols: 80,
            rows: 24,
            hover_close: false,
            quit: false,
        }
    }

    fn reload(&mut self) {
        self.file = load_term();
        self.palette = Palette::from(&self.file.colors, self.file.opacity);
        self.tokens = Tokens::from_term(&self.file.colors, self.file.opacity);
        self.scale = TypeScale::from_base(self.file.font_size);
    }

    fn padding(&self) -> f32 {
        self.file.padding as f32
    }

    /// 统一外壳：标题栏 + 关闭按钮。
    fn chrome(&self, bounds: Rect) -> Chrome {
        Chrome::compute(
            bounds,
            ChromeSpec::new(&Spacing::standard(), &self.scale),
        )
    }

    /// 文本区域：外壳内容区再去掉内边距。
    fn text_area(&self, bounds: Rect) -> Rect {
        self.chrome(bounds).content.inset(Insets::all(self.padding()))
    }

    fn grid(&self) -> &crate::grid::Grid {
        self.parser.grid()
    }

    /// 尺寸变化：屏幕模型与 PTY 都要同步，否则 shell 会按旧列数折行。
    fn set_size(&mut self, cols: usize, rows: usize, pty: &mut Pty) {
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.parser.resize(cols, rows);
        pty.resize(cols, rows);
    }

    /// 喂一段 PTY 输出，返回是否需要重绘。
    fn feed(&mut self, bytes: &[u8], pty: &mut Pty) -> bool {
        let outcome = self.parser.feed(bytes);
        if !outcome.replies.is_empty() {
            pty.write(&outcome.replies);
        }
        // 新输出到达时视图贴着底端，这是终端最符合直觉的行为
        if self.view.scroll == 0 {
            self.view.scroll = 0;
        }
        outcome.dirty
    }

    fn max_scroll(&self) -> usize {
        self.grid().scrollback_len()
    }

    /// 处理一次按键，返回是否需要重绘。
    fn on_key(&mut self, code: u32, pressed: bool, pty: &mut Pty) -> bool {
        if self.mods.update(code, pressed) {
            return false;
        }
        if !pressed {
            return false;
        }
        if self.mods.ctrl && self.mods.shift {
            if let Some(ch) = keymap::text(code, true) {
                match ch.to_ascii_lowercase() {
                    'c' => return self.copy_selection(),
                    'v' => return self.paste(pty),
                    _ => {}
                }
            }
        }
        if let Some(bytes) = input::encode(code, self.mods, &self.parser.modes()) {
            pty.write(&bytes);
        }
        // 输入本身不改画面，回显由 PTY 输出驱动
        false
    }

    fn copy_selection(&mut self) -> bool {
        let Some(selection) = self.view.selection else {
            return false;
        };
        let text = select::text(self.grid(), &selection);
        if !text.is_empty() {
            clipboard::copy(&text);
        }
        false
    }

    fn paste(&mut self, pty: &mut Pty) -> bool {
        if let Some(text) = clipboard::paste() {
            let bytes = input::paste(&text, &self.parser.modes());
            pty.write(&bytes);
        }
        false
    }

    fn on_pointer_button(
        &mut self,
        button: PointerButton,
        pressed: bool,
        point: Option<Point>,
    ) -> bool {
        if button != PointerButton::Left {
            return false;
        }
        match (pressed, point) {
            (true, Some(point)) => {
                self.anchor = Some(point);
                self.view.selection = None;
                true
            }
            (false, Some(point)) => {
                let Some(anchor) = self.anchor.take() else {
                    return false;
                };
                self.view.selection = if anchor == point {
                    None
                } else {
                    Some(Selection::new(anchor, point))
                };
                true
            }
            _ => false,
        }
    }

    fn scroll(&mut self, value: f64) -> bool {
        if value == 0.0 {
            return false;
        }
        let lines = (value.abs().ceil() as usize).max(1) * WHEEL_LINES;
        if value < 0.0 {
            let max = self.max_scroll();
            self.view.scroll = (self.view.scroll + lines).min(max);
        } else {
            self.view.scroll = self.view.scroll.saturating_sub(lines);
        }
        true
    }
}

pub fn run() -> ExitCode {
    match main_loop() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-term: {message}");
            ExitCode::FAILURE
        }
    }
}

fn main_loop() -> Result<(), String> {
    let mut state = Term::new(load_term());
    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Term);

    let (program, args) = command();
    let mut pty = Pty::spawn(&program, &args, state.cols, state.rows)
        .map_err(|error| format!("启动 {program} 失败：{error}"))?;
    let mut reader = Reader::new(pty.master())
        .map_err(|error| format!("创建 PTY 读取线程失败：{error}"))?;

    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    let mut engine: Option<TextEngine> = Some(text_engine_for(&state.file.font));
    let mut renderer: Option<Renderer> = None;
    let mut dirty = true;

    loop {
        if surface.is_none() {
            surface = Some(open_surface(&mut app)?);
        }

        // 首帧之前没有可画的内容，按空闲间隔等事件即可；否则空转会把一个核
        // 跑满，直到合成器把 configure 送来。
        let wait = if dirty && frame.is_some() {
            0
        } else {
            IDLE_WAIT_MS
        };
        pty::poll_pair(app.poll_fd(), reader.wake_fd(), wait);

        let output = reader.take();
        if !output.is_empty() {
            dirty |= state.feed(&output, &mut pty);
        }
        pty.flush();

        for request in listener.poll() {
            match request {
                ComponentRequest::Reload => {
                    state.reload();
                    if let Some(frame) = frame.as_mut() {
                        frame.tokens = state.tokens;
                        renderer = Some(Renderer::new(&mut frame.text, state.file.font_size));
                    }
                    if let (Some(frame), Some(renderer)) = (frame.as_ref(), renderer.as_ref()) {
                        let area = state.text_area(frame.canvas.bounds());
                        let (cols, rows) = renderer.grid_size(area);
                        state.set_size(cols, rows, &mut pty);
                    }
                    dirty = true;
                    eprintln!("[yl-term] 配置已重载");
                }
                ComponentRequest::Quit => return Ok(()),
                ComponentRequest::Hide => return Ok(()),
                ComponentRequest::Show { .. } | ComponentRequest::Ping => {}
            }
        }

        let events = app.pump(0).map_err(|error| error.to_string())?;
        for event in &events {
            match event {
                Event::Configured { id, width, height } if Some(*id) == surface => {
                    let text = engine
                        .take()
                        .unwrap_or_else(|| text_engine_for(&state.file.font));
                    let mut next = Frame::new(*width, *height, state.tokens, text);
                    let next_renderer = Renderer::new(&mut next.text, state.file.font_size);
                    let area = state.text_area(next.canvas.bounds());
                    let (cols, rows) = next_renderer.grid_size(area);
                    state.set_size(cols, rows, &mut pty);
                    frame = Some(next);
                    renderer = Some(next_renderer);
                    dirty = true;
                }
                Event::Closed { id } if Some(*id) == surface => {
                    return Ok(());
                }
                Event::Input {
                    id,
                    event: InputEvent::Key { code, pressed },
                } if Some(*id) == surface => {
                    dirty |= state.on_key(*code, *pressed, &mut pty);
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
                    if *pressed
                        && *button == PointerButton::Left
                        && frame
                            .as_ref()
                            .is_some_and(|f| {
                                state
                                    .chrome(f.canvas.bounds())
                                    .hits_close(*x as f32, *y as f32)
                            })
                    {
                        state.quit = true;
                        continue;
                    }
                    let point = hit(&state, &frame, &renderer, *x, *y);
                    dirty |= state.on_pointer_button(*button, *pressed, point);
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerMotion { x, y },
                } if Some(*id) == surface => {
                    let hover = frame.as_ref().is_some_and(|f| {
                        state
                            .chrome(f.canvas.bounds())
                            .hits_close(*x as f32, *y as f32)
                    });
                    if hover != state.hover_close {
                        state.hover_close = hover;
                        dirty = true;
                    }
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerAxis { value },
                } if Some(*id) == surface => {
                    dirty |= state.scroll(*value);
                }
                _ => {}
            }
        }

        if state.quit {
            return Ok(());
        }

        if let Some(code) = pty.try_exit() {
            // 与真实终端一致：子进程退出即关窗，退出码只用于日志
            if code != 0 {
                eprintln!("[yl-term] 子进程退出：{code}");
            }
            return Ok(());
        }

        if !dirty {
            continue;
        }
        let (Some(frame), Some(renderer)) = (frame.as_mut(), renderer.as_ref()) else {
            continue;
        };
        let area = state.text_area(frame.canvas.bounds());
        paint::draw(
            &mut frame.canvas,
            &mut frame.text,
            state.grid(),
            &state.palette,
            renderer,
            &state.view,
            area,
        );
        let chrome = state.chrome(frame.canvas.bounds());
        chrome::draw(
            &mut frame.canvas,
            &mut frame.text,
            &chrome,
            &ChromeScene {
                title: "终端",
                subtitle: None,
                close: yl_ui::Feedback::from_hover(state.hover_close),
                tokens: &state.tokens,
                shape: &state.shape,
                scale: &state.scale,
            },
        );
        let pixels = frame.to_argb8888();
        let width = frame.canvas.width();
        let height = frame.canvas.height();
        let Some(id) = surface else {
            continue;
        };
        app.commit_frame(id, &pixels, width, height)
            .map_err(|error| error.to_string())?;
        dirty = false;
    }
}

/// 建窗口。合成器提供 `xdg_wm_base` 时用普通窗口，这样终端会被平铺、能被
/// 焦点切换、也能被用户直接关掉；没有该协议时退回 layer 表面，至少还能显示。
fn open_surface(app: &mut App) -> Result<SurfaceId, String> {
    if app.supports_windows() {
        let options = WindowOptions::terminal(WIDTH, HEIGHT);
        return app
            .create_window(&options)
            .map_err(|error| error.to_string());
    }
    let options = LayerOptions::terminal(WIDTH, HEIGHT);
    app.create_layer(&options)
        .map_err(|error| error.to_string())
}

/// 文本区域：外壳内容区去掉内边距之后的部分。
fn hit(
    state: &Term,
    frame: &Option<Frame>,
    renderer: &Option<Renderer>,
    x: f64,
    y: f64,
) -> Option<Point> {
    let frame = frame.as_ref()?;
    let renderer = renderer.as_ref()?;
    let area = state.text_area(frame.canvas.bounds());
    paint::point_at(
        state.grid(),
        renderer,
        area,
        state.view.scroll,
        x as f32,
        y as f32,
    )
}

/// 命令行：`yl term <命令> [参数...]`，不传命令时起用户 shell。
fn command() -> (String, Vec<String>) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((program, rest)) => (program.clone(), rest.to_vec()),
        None => (pty::default_shell(), Vec::new()),
    }
}