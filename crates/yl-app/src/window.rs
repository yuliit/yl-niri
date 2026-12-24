//! 普通窗口组件的主循环骨架。
//!
//! 循环契约只有三条：`dirty` 说「画不画」，`animating` 说「还有没有动效在跑」，
//! `committed` 说「上一帧是否已上屏」。三者一起交给 [`Window::wait`] 算出本次
//! 阻塞时长：静止时退回 `IDLE_WAIT_MS` 这层安全网，正常唤醒靠 Wayland 事件、
//! IPC wake fd 与动画截止时刻，不存在固定帧率轮询。
//!
//! 组件要做的只有 [`WindowState`]：状态怎么变、这一帧画什么、空闲时允许睡多久。

use std::process::ExitCode;
use std::time::Instant;

use yl_core::config::Config;
use yl_core::window::WindowSizing;
use yl_ipc::transport::Listener;
use yl_ipc::ComponentRequest;
use yl_ui::pace::{self, ANIM_WAIT_MS};
use yl_ui::{
    load_config, reuse_frame, text_engine_for, Canvas, Frame, FrameUpload,
    TextEngine, Tokens,
};
use yl_wayland::{
    App, CursorRect, Event, InputEvent, PointerButton, SurfaceId,
    TextInputEvent,
};

use crate::field::TextBinding;

/// 一个窗口组件固定不变的几项：IPC 套接字、窗口标识与基准尺寸。
pub struct Spec {
    pub component: yl_ipc::Component,
    pub app_id: &'static str,
    pub title: &'static str,
    pub base_size: (u32, u32),
}

/// 组件的可变状态：窗口外壳只负责「什么时候画」，这里回答「画什么」。
///
/// 返回值一律是「这一帧要不要重画」，调用方按位或进脏标记。默认实现都是
/// 什么都不做、不请求重画，组件只覆盖自己真正关心的那几个。
pub trait WindowState {
    fn font(&self) -> &str;
    fn tokens(&self) -> Tokens;
    fn size(&self) -> (u32, u32);
    fn set_size(&mut self, width: u32, height: u32);
    fn quit(&self) -> bool;

    /// 配置文件重载：刷新主题、字体等取自配置的字段。
    fn reload(&mut self);

    /// 别的进程请求「打开某个东西」。空字符串表示只要求窗口出来。
    fn on_show(&mut self, _view: &str) -> bool {
        false
    }

    /// 窗口尺寸变了；`resized` 表示这次 configure 真的改变了尺寸。
    fn on_configured(&mut self, _resized: bool) -> bool {
        false
    }
    fn on_key(&mut self, _code: u32, _pressed: bool) -> bool {
        false
    }
    fn on_modifiers(&mut self, _depressed: u32) -> bool {
        false
    }
    fn on_motion(&mut self, _x: f64, _y: f64) -> bool {
        false
    }
    /// 指针按下：只记录落点，不决定这次按下算不算点击。
    fn on_press(&mut self, _button: PointerButton, _x: f64, _y: f64) {}
    fn on_click(&mut self, _button: PointerButton, _x: f64, _y: f64) -> bool {
        false
    }
    fn on_release(&mut self) -> bool {
        false
    }
    fn on_scroll(&mut self, _value: f64) -> bool {
        false
    }
    fn reset_feedback(&mut self) {}

    /// 有没有浮层（确认框、菜单）盖在页头上；有浮层时不拖动窗口。
    fn overlay_open(&self) -> bool {
        false
    }
    /// 页头空白处是否拖动把手；默认整条页头都能拖。
    fn title_hit(&self, _x: f32, _y: f32) -> bool {
        false
    }
    fn drag_handle(&self, x: f32, y: f32) -> bool {
        self.title_hit(x, y)
    }

    /// 捕获快捷键期间要把全局键位透传给本窗口。
    fn capture_active(&self) -> bool {
        false
    }

    /// 输入法该把候选窗摆在哪儿；`None` 表示当前不接受输入法文本。
    ///
    /// 返回的是「真正的光标」，而不是整个输入框：候选窗贴着它弹出来，
    /// 给输入框会让候选窗离正在拼写的字很远。
    fn text_cursor(&self) -> Option<CursorRect> {
        None
    }

    /// 输入法下发的一批文本结果（预编辑、上屏、删除）。
    fn on_text_input(&mut self, _event: &TextInputEvent) -> bool {
        false
    }

    /// 每帧推进一次：返回是否还有动画在跑。默认只同步悬停反馈。
    fn advance(&mut self, now: Instant, _dt: f64) -> bool {
        self.sync_feedback(now)
    }
    fn sync_feedback(&mut self, _now: Instant) -> bool {
        false
    }
    /// 静止时的兜底等待，只有需要按「下一次刷新时刻」醒来的组件才覆盖。
    fn idle_wait(&mut self, _now: Instant) -> u32 {
        pace::IDLE_WAIT_MS
    }

    /// 事件处理完、出帧之前的一次机会，返回值同样进脏标记。
    fn after_events(&mut self, _window: &mut Window) -> bool {
        false
    }

    fn paint(&mut self, canvas: &mut Canvas, text: &mut TextEngine);
}

/// 表面、帧、增量上传与事件分发的持有者。
pub struct Window {
    app: App,
    app_id: &'static str,
    title: &'static str,
    sizing: WindowSizing,
    surface: Option<SurfaceId>,
    frame: Option<Frame>,
    engine: Option<TextEngine>,
    upload: FrameUpload,
    inhibited: bool,
    /// 与合成器的文本输入绑定状态：谁在编辑、光标在哪，都由它跟着输入框走。
    text: TextBinding,
    closing: bool,
}

impl Window {
    /// 连上合成器，其余状态等第一次出帧时再建。
    fn open(spec: &Spec, config: &Config) -> Result<Self, String> {
        let app = App::connect().map_err(|error| error.to_string())?;
        let sizing = WindowSizing::new(spec.app_id, config, spec.base_size);
        Ok(Self {
            app,
            app_id: spec.app_id,
            title: spec.title,
            sizing,
            surface: None,
            frame: None,
            engine: None,
            upload: FrameUpload::new(),
            inhibited: false,
            text: TextBinding::default(),
            closing: false,
        })
    }

    /// 合成器关掉了窗口。
    fn closing(&self) -> bool {
        self.closing
    }

    /// 捕获快捷键期间把全局键位透传给本窗口，返回是否真的挂上了。
    fn inhibit_shortcuts(&mut self) -> bool {
        match self.surface {
            Some(id) => {
                self.inhibited = true;
                self.app.inhibit_shortcuts(id)
            }
            None => false,
        }
    }

    /// 撤销快捷键透传。
    fn release_shortcuts(&mut self) {
        if let Some(id) = self.surface {
            self.app.release_shortcuts(id);
        }
        self.inhibited = false;
    }

    /// 让抑制器跟随「是否在捕获快捷键」。
    ///
    /// 要改的键往往正是「当前已被占用」的那一个：不抑制的话，合成器会先执行
    /// 那个动作，窗口连按键都收不到。合成器不支持该协议时也记为已挂上，
    /// 免得每轮都去重试。
    fn sync_inhibit(&mut self, want: bool) {
        if self.surface.is_none() {
            return;
        }
        match (want, self.inhibited) {
            (true, false) => {
                self.inhibit_shortcuts();
            }
            (false, true) => self.release_shortcuts(),
            _ => {}
        }
    }

    /// 让文本输入跟随「当前有没有在编辑」。
    ///
    /// 组件只回答「光标在哪」，绑不绑、绑哪个表面由 [`TextBinding`] 管：那里
    /// 只在状态真正变化时才发请求，避免每帧重复 `enable` 打断正在拼写的字。
    fn sync_text_input<S: WindowState>(&mut self, state: &S) {
        let Some(id) = self.surface else {
            return;
        };
        self.text.bind(&mut self.app, id, state.text_cursor());
    }

    /// 尺寸变化后重建帧与文字引擎，旧缓冲能复用就复用。
    fn resize(&mut self, width: u32, height: u32, tokens: Tokens, font: &str) {
        let engine = &mut self.engine;
        let text = font.to_owned();
        self.frame = Some(reuse_frame(
            self.frame.take(),
            width,
            height,
            tokens,
            || engine.take().unwrap_or_else(|| text_engine_for(&text)),
        ));
    }

    /// 换主题或换字体：把已有的帧与文字引擎一起重置。
    fn restyle(&mut self, tokens: Tokens, font: &str) {
        if let Some(frame) = self.frame.as_mut() {
            frame.restyle(tokens, font);
        }
    }

    fn request_frame(&mut self) {
        if let Some(frame) = self.frame.as_mut() {
            frame.request();
        }
    }

    fn set_animating(&mut self, animating: bool) {
        if let Some(frame) = self.frame.as_mut() {
            frame.set_animating(animating);
        }
    }

    /// 该不该画：上一帧还没上屏就先让位，免得 buffer 交换排起队来。
    fn ready(&self) -> bool {
        self.app.ready_to_draw(self.surface)
    }

    /// 这一轮画不画由帧驱动决定，返回 `false` 时说明彻底静止。
    fn begin_frame(&mut self, now: Instant) -> bool {
        self.frame
            .as_mut()
            .and_then(|frame| frame.begin_frame(now))
            .is_some()
    }

    /// 本次 `poll` 的等待时长。
    fn wait(
        &self,
        dirty: bool,
        animating: bool,
        committed: bool,
        idle: u32,
    ) -> u32 {
        let frame_wait = || self.app.frame_wait(self.surface, ANIM_WAIT_MS);
        if dirty {
            return frame_wait();
        }
        // 组件自己排了下一帧时刻（视频按帧率、音乐按播放位置）就听它的。
        let base = pace::next_frame_wait(self.frame.as_ref(), idle);
        if base < idle {
            return base;
        }
        pace::cap_ms(base, animating, committed, frame_wait)
    }

    fn pump(&mut self, wait: u32) -> Result<Vec<Event>, String> {
        self.app.pump(wait).map_err(|error| error.to_string())
    }

    /// 空闲轮次把拖出来的尺寸落一次盘：拖动期间合成器会连发多条 configure，
    /// 逐条写文件纯属浪费。
    fn flush_sizing(&mut self) {
        self.sizing.flush();
    }

    /// 把一条事件喂给组件，返回这一帧是否需要重画。
    fn dispatch<S: WindowState>(
        &mut self,
        event: &Event,
        state: &mut S,
    ) -> Result<bool, String> {
        let mine = |id: &SurfaceId| Some(*id) == self.surface;
        let dirty = match event {
            Event::Configured { id, width, height } if mine(id) => {
                self.sizing.on_configured(*width, *height);
                let resized = state.size() != (*width, *height);
                state.set_size(*width, *height);
                self.resize(*width, *height, state.tokens(), state.font());
                state.on_configured(resized);
                true
            }
            Event::Closed { id } if mine(id) => {
                self.closing = true;
                false
            }
            Event::Input { id, event } if mine(id) => match event {
                InputEvent::Key { code, pressed } => {
                    state.on_key(*code, *pressed)
                }
                InputEvent::Modifiers { depressed, .. } => {
                    state.on_modifiers(*depressed)
                }
                InputEvent::PointerMotion { x, y } => state.on_motion(*x, *y),
                InputEvent::PointerLeave => {
                    state.reset_feedback();
                    true
                }
                InputEvent::PointerEnter { .. } => false,
                InputEvent::PointerAxis { value } => state.on_scroll(*value),
                InputEvent::PointerButton {
                    button,
                    pressed,
                    x,
                    y,
                } => self.press(*button, *pressed, *x, *y, state)?,
            },
            Event::TextInput { id, event } if mine(id) => {
                state.on_text_input(event)
            }
            _ => false,
        };
        Ok(dirty)
    }

    /// 指针按下 / 松手：边缘交给合成器缩放，页头空白交给合成器拖动，
    /// 其余落点才当点击处理。
    fn press<S: WindowState>(
        &mut self,
        button: PointerButton,
        pressed: bool,
        x: f64,
        y: f64,
        state: &mut S,
    ) -> Result<bool, String> {
        if !pressed {
            return Ok(state.on_release());
        }
        let Some(id) = self.surface else {
            return Ok(false);
        };
        let overlay = state.overlay_open();
        if button == PointerButton::Left
            && !overlay
            && self.app.resize_at(id, x, y, state.size())
        {
            self.sizing.begin_resize();
            return Ok(false);
        }
        if button == PointerButton::Left
            && !overlay
            && state.drag_handle(x as f32, y as f32)
        {
            let _ = self.app.start_move(id);
            return Ok(false);
        }
        state.on_press(button, x, y);
        Ok(state.on_click(button, x, y))
    }

    /// 画一帧并提交，返回是否真的提交出了内容。
    fn paint<S: WindowState>(&mut self, state: &mut S) -> Result<bool, String> {
        let Some(frame) = self.frame.as_mut() else {
            return Ok(false);
        };
        let Some(id) = self.surface else {
            return Ok(false);
        };
        state.paint(&mut frame.canvas, &mut frame.text);
        let (width, height) = (frame.canvas.width(), frame.canvas.height());
        let upload = &mut self.upload;
        let area = upload.dirty(&frame.canvas);
        if let Some(area) = area {
            let canvas = &frame.canvas;
            self.app
                .commit_frame_direct(
                    id,
                    width,
                    height,
                    area.to_area(),
                    |dst, stride, full| {
                        upload.paint(canvas, dst, stride, area, full);
                    },
                )
                .map_err(|error| error.to_string())?;
        }
        Ok(area.is_some())
    }
}

/// 跑起一个窗口组件，自己建 IPC 监听。
pub fn run<S: WindowState>(state: S, spec: Spec) -> ExitCode {
    let listener = Listener::spawn(spec.component);
    drive(state, spec, listener)
}

/// 跑起一个窗口组件，用调用方已经建好的监听。
///
/// 需要「启动时先探测同路径是否已有实例」的组件（例如设置窗口）自己建监听
/// 并做完交接判断，再把监听交进来。
pub fn drive<S: WindowState>(
    state: S,
    spec: Spec,
    listener: Listener,
) -> ExitCode {
    let app_id = spec.app_id;
    match run_loop(state, spec, listener) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{app_id}: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run_loop<S: WindowState>(
    mut state: S,
    spec: Spec,
    listener: Listener,
) -> Result<(), String> {
    let mut window = Window::open(&spec, &load_config())?;
    window.app.set_wake_fd(listener.wake_fd());

    let mut dirty = true;
    // 上一帧是否真的提交出了内容：动画节拍靠它判断有没有帧在等上屏。
    let mut committed = true;
    let mut last = Instant::now();

    loop {
        if window.surface.is_none() {
            let id = window.app.open_app_window(
                window.app_id,
                window.title,
                window.sizing.initial(),
            )?;
            window.surface = Some(id);
        }

        let now = Instant::now();
        let dt = now.saturating_duration_since(last).as_secs_f64();
        last = now;

        let animating = state.advance(now, dt);
        window.set_animating(animating);
        let wait =
            window.wait(dirty, animating, committed, state.idle_wait(now));
        let events = window.pump(wait)?;

        for request in listener.poll() {
            match request {
                ComponentRequest::Reload => {
                    state.reload();
                    window.restyle(state.tokens(), state.font());
                    dirty = true;
                }
                ComponentRequest::Show { view } => {
                    dirty |= state.on_show(&view);
                }
                ComponentRequest::Quit | ComponentRequest::Hide => {
                    return Ok(());
                }
                ComponentRequest::Ping
                | ComponentRequest::ShowAnchored { .. }
                | ComponentRequest::Attach { .. } => {}
            }
        }

        for event in &events {
            dirty |= window.dispatch(event, &mut state)?;
        }
        if window.closing() {
            return Ok(());
        }

        dirty |= state.after_events(&mut window);
        window.sync_inhibit(state.capture_active());
        window.sync_text_input(&state);
        if state.quit() {
            return Ok(());
        }

        // 上一帧还在等合成器回报时先不出帧，免得连排好几次 buffer 交换。
        if !window.ready() {
            continue;
        }
        if dirty {
            window.request_frame();
        }
        if !window.begin_frame(now) {
            window.flush_sizing();
            continue;
        }
        committed = window.paint(&mut state)?;
        dirty = false;
    }
}
