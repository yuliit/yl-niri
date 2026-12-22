//! 图片查看器组件：窗口生命周期、按键分发、缩放平移与裁剪交互。
//!
//! 所有图像运算都在 [`Document`] 里完成，这里只负责把输入翻译成文档操作，
//! 因此交互逻辑可以在没有 Wayland 的环境里单测。

use std::process::ExitCode;
use std::time::Instant;

use yl_core::keymap::{self, NamedKey};
use yl_core::paths;
use yl_ipc::transport::Listener;
use yl_ipc::{Component, ComponentRequest};
use yl_ui::pace;
use yl_ui::{
    load_config, palette_from, text_engine_for, FeedbackSet, Frame,
    FrameUpload, MotionSpec, Rect, Shape, TextEngine, Tokens, TypeScale,
};
use yl_wayland::{
    App, Event, InputEvent, PointerButton, SurfaceId,
};

use crate::adjust::Adjust;
use crate::doc::{Crop, Document};
use crate::layout::{self, Button, Layout, Slider};
use crate::paint::{self, Scene};

pub const WIDTH: u32 = 1100;
pub const HEIGHT: u32 = 720;

const ZOOM_MIN: f32 = 0.05;
const ZOOM_MAX: f32 = 16.0;
const ZOOM_STEP: f32 = 1.15;
/// 拖动滑块时图像预览的重算节拍（毫秒）。
const DRAG_PREVIEW_MS: u64 = 33;

#[cfg(test)]
const KEY_G: u32 = 34;
#[cfg(test)]
const KEY_I: u32 = 23;
const KEY_S: u32 = 31;
const KEY_Y: u32 = 21;
const KEY_Z: u32 = 44;
const KEY_O: u32 = 24;
#[cfg(test)]
const KEY_0: u32 = 11;
#[cfg(test)]
const KEY_1: u32 = 2;

struct PicApp {
    doc: Document,
    tokens: Tokens,
    shape: Shape,
    scale: TypeScale,
    font: String,
    size: (u32, u32),
    zoom: f32,
    pan: (f32, f32),
    fit_mode: bool,
    crop_mode: bool,
    crop_anchor: Option<(f32, f32)>,
    crop_drag: Option<Rect>,
    panning: bool,
    pan_anchor: Option<(f64, f64)>,
    pan_start: (f32, f32),
    drag_slider: Option<Slider>,
    /// 拖动中的滑块临时值：拖动期间只更新它，松手才提交给文档。
    drag_value: f32,
    /// 拖动开始前的参数，松手时作为撤销点。
    drag_origin: Adjust,
    /// 上一次拖动预览重算的时刻，用来节流整图重算。
    drag_preview_at: Instant,
    shift: bool,
    ctrl: bool,
    hover_close: bool,
    hover_button: Option<Button>,
    press_close: bool,
    press_button: Option<Button>,
    buttons: FeedbackSet,
    close: FeedbackSet,
    message: Option<String>,
    quit: bool,
}

impl PicApp {
    fn new() -> Self {
        let config = load_config();
        let palette = palette_from(&config);
        let mut app = Self {
            doc: Document::blank(),
            tokens: Tokens::from_palette(&palette),
            shape: Shape::from_bar(
                config.bar.island_radius,
                config.bar.chip_radius,
            ),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            size: (WIDTH, HEIGHT),
            zoom: 1.0,
            pan: (0.0, 0.0),
            fit_mode: true,
            crop_mode: false,
            crop_anchor: None,
            crop_drag: None,
            panning: false,
            pan_anchor: None,
            pan_start: (0.0, 0.0),
            drag_slider: None,
            drag_value: 0.0,
            drag_origin: Adjust::default(),
            drag_preview_at: Instant::now(),
            shift: false,
            ctrl: false,
            hover_close: false,
            hover_button: None,
            press_close: false,
            press_button: None,
            buttons: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            close: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            message: None,
            quit: false,
        };
        if let Some(path) = std::env::args().nth(1) {
            app.open(&paths::expand_tilde(&path));
        }
        app
    }

    fn reload(&mut self) {
        let config = load_config();
        let palette = palette_from(&config);
        self.tokens = Tokens::from_palette(&palette);
        self.shape =
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        self.scale = TypeScale::from_base(config.bar.font_size);
        self.font = config.bar.font.clone();
        self.buttons =
            FeedbackSet::new(MotionSpec::from_config(&config.motion));
        self.close = FeedbackSet::new(MotionSpec::from_config(&config.motion));
    }

    fn layout(&self) -> Layout {
        layout::compute(self.size.0 as f32, self.size.1 as f32)
    }

    fn open(&mut self, path: &std::path::Path) {
        match Document::open(path) {
            Ok(doc) => {
                self.doc = doc;
                self.message = Some(format!("已打开 {}", self.doc.title()));
                self.fit_mode = true;
                self.crop_mode = false;
                self.crop_drag = None;
                self.apply_fit();
            }
            Err(error) => {
                self.message = Some(format!("打开失败：{error}"));
            }
        }
    }

    fn save(&mut self) {
        match self.doc.save() {
            Ok(path) => {
                self.message = Some(format!("已导出 {}", path.display()))
            }
            Err(error) => self.message = Some(format!("导出失败：{error}")),
        }
    }

    fn apply_fit(&mut self) {
        let view = self.layout().canvas;
        self.zoom = layout::fit_zoom(view, self.doc.preview_size());
        self.pan = (0.0, 0.0);
        self.fit_mode = true;
    }

    fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        self.fit_mode = false;
        self.clamp_pan();
    }

    fn clamp_pan(&mut self) {
        let view = self.layout().canvas;
        let (width, height) = self.doc.preview_size();
        let display_w = width as f32 * self.zoom;
        let display_h = height as f32 * self.zoom;
        let max_x = (display_w + view.w) * 0.5;
        let max_y = (display_h + view.h) * 0.5;
        self.pan.0 = self.pan.0.clamp(-max_x, max_x);
        self.pan.1 = self.pan.1.clamp(-max_y, max_y);
    }

    fn scene(&self) -> Scene<'_> {
        Scene {
            tokens: &self.tokens,
            shape: &self.shape,
            scale: self.scale,
            layout: self.layout(),
            doc: &self.doc,
            zoom: self.zoom,
            pan: self.pan,
            crop_mode: self.crop_mode,
            crop_drag: self.crop_drag,
            drag: self.drag_slider.map(|slider| (slider, self.drag_value)),
            message: self.message.as_deref(),
            buttons: &self.buttons,
            close: self.close.get(0),
        }
    }

    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        if keymap::is_shift(code) {
            self.shift = pressed;
            return false;
        }
        if keymap::is_ctrl(code) {
            self.ctrl = pressed;
            return false;
        }
        if !pressed {
            return false;
        }
        if self.ctrl {
            return self.on_ctrl(code);
        }
        if self.on_named(code) {
            return true;
        }
        self.on_char(code)
    }

    fn on_ctrl(&mut self, code: u32) -> bool {
        match code {
            KEY_S => {
                self.save();
                true
            }
            KEY_Z => {
                if self.doc.undo() {
                    self.message = Some(String::from("已撤销"));
                    return true;
                }
                false
            }
            KEY_Y => {
                if self.doc.redo() {
                    self.message = Some(String::from("已重做"));
                    return true;
                }
                false
            }
            KEY_O => {
                self.message =
                    Some(String::from("请用 yl pic <路径> 打开图片"));
                true
            }
            _ => false,
        }
    }

    fn on_named(&mut self, code: u32) -> bool {
        match keymap::named(code) {
            Some(NamedKey::Enter) => {
                if !self.crop_mode {
                    return false;
                }
                self.commit_crop();
                true
            }
            Some(NamedKey::Escape) => {
                if self.crop_mode {
                    self.crop_mode = false;
                    self.crop_drag = None;
                    self.crop_anchor = None;
                    self.message = None;
                    return true;
                }
                if self.doc.dirty {
                    self.message = Some(String::from(
                        "有未导出的修改，Ctrl+S 导出后再关闭",
                    ));
                    return true;
                }
                false
            }
            Some(NamedKey::Left) => self.nudge_pan(24.0, 0.0),
            Some(NamedKey::Right) => self.nudge_pan(-24.0, 0.0),
            Some(NamedKey::Up) => self.nudge_pan(0.0, 24.0),
            Some(NamedKey::Down) => self.nudge_pan(0.0, -24.0),
            _ => false,
        }
    }

    fn on_char(&mut self, code: u32) -> bool {
        let Some(ch) = keymap::text(code, self.shift) else {
            return false;
        };
        match ch.to_ascii_lowercase() {
            'g' => {
                let adjust = Adjust {
                    grayscale: !self.doc.adjust.grayscale,
                    ..self.doc.adjust
                };
                self.doc.set_adjust(adjust);
                true
            }
            'i' => {
                let adjust = Adjust {
                    invert: !self.doc.adjust.invert,
                    ..self.doc.adjust
                };
                self.doc.set_adjust(adjust);
                true
            }
            'c' => {
                self.crop_mode = !self.crop_mode;
                self.crop_drag = None;
                self.crop_anchor = None;
                self.message = None;
                true
            }
            '0' => {
                self.apply_fit();
                true
            }
            '1' => {
                self.set_zoom(1.0);
                self.pan = (0.0, 0.0);
                true
            }
            '+' | '=' => {
                let zoom = self.zoom * ZOOM_STEP;
                self.set_zoom(zoom);
                true
            }
            '-' => {
                let zoom = self.zoom / ZOOM_STEP;
                self.set_zoom(zoom);
                true
            }
            _ => false,
        }
    }

    fn nudge_pan(&mut self, dx: f32, dy: f32) -> bool {
        self.pan.0 += dx;
        self.pan.1 += dy;
        self.clamp_pan();
        true
    }

    fn commit_crop(&mut self) {
        let Some(selection) = self.crop_drag else {
            self.message = Some(String::from("请先在画布上拖拽出裁剪框"));
            return;
        };
        let view = self.layout().canvas;
        let size = self.doc.preview_size();
        let dst = layout::image_rect(view, size, self.zoom, self.pan);
        let (x0, y0) =
            layout::screen_to_image(dst, size, selection.x, selection.y);
        let (x1, y1) = layout::screen_to_image(
            dst,
            size,
            selection.right(),
            selection.bottom(),
        );
        let left = x0.min(x1);
        let top = y0.min(y1);
        let width = (x0.max(x1) - left) + 1;
        let height = (y0.max(y1) - top) + 1;
        if width < 2 || height < 2 {
            self.message = Some(String::from("裁剪框太小"));
            return;
        }
        self.doc.set_crop(Some(Crop {
            x: left,
            y: top,
            w: width,
            h: height,
        }));
        self.crop_mode = false;
        self.crop_drag = None;
        self.crop_anchor = None;
        self.message = Some(String::from("已裁剪"));
        self.apply_fit();
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button != PointerButton::Left {
            return false;
        }
        let (px, py) = (x as f32, y as f32);
        let layout = self.layout();

        if layout::close_at(&layout, px, py) {
            self.quit = true;
            return true;
        }

        if let Some(hit) = layout::button_at(&layout, px, py) {
            return self.press_button(hit);
        }

        if let Some((slider, value)) = layout::slider_at(&layout, px, py) {
            // 按下只记住「在拖哪个滑块、拖到哪」：像素重算要等松手才做，
            // 拖动期间每一帧都重算整图会让拇指跟不上指针。
            self.drag_slider = Some(slider);
            self.drag_value = value;
            self.drag_origin = self.doc.adjust;
            self.drag_preview_at = Instant::now();
            // 先按落点预览一帧：点下去立刻能看到效果，不用等到指针移动。
            self.doc.preview_adjust(self.adjust_with(slider, value));
            return true;
        }

        if !layout.canvas.contains(px, py) {
            return false;
        }

        if self.crop_mode {
            self.crop_anchor = Some((px, py));
            self.crop_drag = Some(Rect::new(px, py, 0.0, 0.0));
            return true;
        }

        self.panning = true;
        self.pan_anchor = Some((x, y));
        self.pan_start = self.pan;
        false
    }

    fn press_button(&mut self, button: Button) -> bool {
        match button {
            Button::Open => {
                self.message =
                    Some(String::from("请用 yl pic <路径> 打开图片"));
            }
            Button::Save => self.save(),
            Button::Undo => {
                if self.doc.undo() {
                    self.message = Some(String::from("已撤销"));
                }
            }
            Button::Redo => {
                if self.doc.redo() {
                    self.message = Some(String::from("已重做"));
                }
            }
            Button::Crop => {
                self.crop_mode = !self.crop_mode;
                self.crop_drag = None;
                self.crop_anchor = None;
                self.message = None;
            }
            Button::Fit => self.apply_fit(),
            Button::Actual => {
                self.set_zoom(1.0);
                self.pan = (0.0, 0.0);
            }
            Button::Grayscale => {
                let adjust = Adjust {
                    grayscale: !self.doc.adjust.grayscale,
                    ..self.doc.adjust
                };
                self.doc.set_adjust(adjust);
            }
            Button::Invert => {
                let adjust = Adjust {
                    invert: !self.doc.adjust.invert,
                    ..self.doc.adjust
                };
                self.doc.set_adjust(adjust);
            }
        }
        true
    }

    /// 在现有参数上只替换一个滑块的值，其余字段原样保留。
    fn adjust_with(&self, slider: Slider, value: f32) -> Adjust {
        let value = value.clamp(-1.0, 1.0);
        match slider {
            Slider::Brightness => Adjust {
                brightness: value,
                ..self.doc.adjust
            },
            Slider::Contrast => Adjust {
                contrast: value,
                ..self.doc.adjust
            },
            Slider::Saturation => Adjust {
                saturation: value,
                ..self.doc.adjust
            },
        }
    }

    /// 把滑块临时值提交给文档：松手时调一次，撤销栈只多一步。
    fn commit_slider(&mut self, slider: Slider, value: f32) {
        let adjust = self.adjust_with(slider, value);
        let origin = self.drag_origin;
        self.doc.commit_adjust(adjust, origin);
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        let (px, py) = (x as f32, y as f32);
        let layout = self.layout();

        let hover = layout::close_at(&layout, px, py);
        let hover_button = layout::button_at(&layout, px, py);
        let hover_changed =
            hover != self.hover_close || hover_button != self.hover_button;
        self.hover_close = hover;
        self.hover_button = hover_button;

        if let Some(slider) = self.drag_slider {
            // 拖动只认横坐标：指针滑出面板也继续跟着走，直到松手。
            if let Some(value) = layout::slider_value_at(&layout, slider, px) {
                self.drag_value = value;
                // 整图重算按固定节拍走，不跟着指针的每一帧跑：大图上逐帧重算
                // 会把事件队列堵住，拇指反而更卡。滑块本身每帧都跟手，图像
                // 每 `DRAG_PREVIEW_MS` 才刷新一次。
                let elapsed = self.drag_preview_at.elapsed().as_millis();
                if elapsed >= u128::from(DRAG_PREVIEW_MS) {
                    self.drag_preview_at = Instant::now();
                    self.doc.preview_adjust(self.adjust_with(slider, value));
                }
                return true;
            }
            return hover_changed;
        }

        if let Some(anchor) = self.crop_anchor {
            let view = layout.canvas;
            let cx = px.clamp(view.x, view.right());
            let cy = py.clamp(view.y, view.bottom());
            let left = anchor.0.min(cx);
            let top = anchor.1.min(cy);
            self.crop_drag = Some(Rect::new(
                left,
                top,
                (anchor.0 - cx).abs(),
                (anchor.1 - cy).abs(),
            ));
            return true;
        }

        if self.panning {
            if let Some((ax, ay)) = self.pan_anchor {
                self.pan = (
                    self.pan_start.0 + (x - ax) as f32,
                    self.pan_start.1 + (y - ay) as f32,
                );
                self.clamp_pan();
                return true;
            }
        }
        hover_changed
    }

    fn on_release(&mut self) -> bool {
        // 松手才提交滑块：整条拖动只算一步撤销，中间状态不进撤销栈。
        if let Some(slider) = self.drag_slider {
            let value = self.drag_value;
            self.commit_slider(slider, value);
        }
        let was_dragging = self.drag_slider.is_some() || self.panning;
        self.drag_slider = None;
        self.panning = false;
        self.pan_anchor = None;
        let released = std::mem::take(&mut self.press_close)
            || self.press_button.take().is_some();
        was_dragging || released
    }

    /// 指针按下：只记录落点，动作仍在 [`Self::on_click`] 里执行。
    fn on_press(&mut self, button: PointerButton, x: f64, y: f64) {
        if button != PointerButton::Left {
            return;
        }
        let layout = self.layout();
        let (px, py) = (x as f32, y as f32);
        self.press_close = layout::close_at(&layout, px, py);
        self.press_button = layout::button_at(&layout, px, py);
    }

    /// 把悬停 / 按下落点推给进度集，返回是否还有过渡在跑。
    fn sync_feedback(&mut self, now: Instant) -> bool {
        let hover = self.hover_button.map(Button::index);
        let press = self.press_button.map(Button::index);
        let buttons = self.buttons.sync(Button::ALL.len(), hover, press, now);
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

    fn on_scroll(&mut self, value: f64) -> bool {
        if value == 0.0 {
            return false;
        }
        let zoom = if value < 0.0 {
            self.zoom * ZOOM_STEP
        } else {
            self.zoom / ZOOM_STEP
        };
        self.set_zoom(zoom);
        true
    }
}

pub fn run() -> ExitCode {
    match main_loop() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-pic: {message}");
            ExitCode::FAILURE
        }
    }
}

fn main_loop() -> Result<(), String> {
    let mut state = PicApp::new();
    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Pic);
    app.set_wake_fd(listener.wake_fd());

    // 窗口尺寸：上次记住的优先，否则按配置档位缩放基准尺寸。
    let mut sizing = yl_core::window::WindowSizing::new(
        "yl-pic",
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

    loop {
        if surface.is_none() {
            surface = Some(app.open_app_window("yl-pic", "图片查看器", sizing.initial())?);
        }

        let feedback_animating = state.sync_feedback(Instant::now());
        // 出帧节拍一律跟着合成器走：上一帧还没回报上屏就先等它，画完之后再
        // 等下一次回报。拖动时指针事件成串到达，逐条事件都提交新帧会让 buffer
        // 交换排起队来，屏幕上放的其实是几帧前的画面——看起来就是滑块在身后
        // 留下一串残影。`committed` 为假（上一帧没提交出内容）时退回定时器
        // 节拍，避免等一个永远不会到来的帧事件。
        let ready = app.ready_to_draw(surface);
        let wait = if dirty {
            // 上一帧还没上屏就先等它，画完之后再等下一次回报。
            if ready { 0 } else { app.frame_wait(surface, pace::ANIM_WAIT_MS) }
        } else {
            pace::wait_ms(
                false,
                feedback_animating,
                committed,
                pace::IDLE_WAIT_MS,
                || app.frame_wait(surface, pace::ANIM_WAIT_MS),
            )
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
                    if state.fit_mode {
                        state.apply_fit();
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
                        // 工具栏空白处按下即请求拖动：交给合成器接管之后，
                        // 这次按下不再当成界面点击处理。
                        if *button == PointerButton::Left
                            && app.resize_at(*id, *x, *y, state.size)
                        {
                            // 缩放由合成器接管，界面这一轮不做任何事。
                            sizing.begin_resize();
                        } else if *button == PointerButton::Left
                            && layout::title_at(
                                &state.layout(),
                                *x as f32,
                                *y as f32,
                            )
                        {
                            let _ = app.start_move(*id);
                        } else {
                            state.on_press(*button, *x, *y);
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

        if state.quit {
            return Ok(());
        }

        // 入场淡入期间持续请求帧；进度到 1 后自然停下，静止时不再唤醒。
        if !dirty && !feedback_animating {
            // 空闲轮次把拖出来的尺寸落一次盘：拖动期间合成器会连发多条
            // configure，逐条写文件纯属浪费。
            sizing.flush();
            continue;
        }
        // 上一帧还在合成器手里：这一轮先不画，脏标记留着，等帧事件回报后再画。
        // 否则每条指针事件都会排进 buffer 交换队列，画面落后于指针。
        if !app.ready_to_draw(surface) {
            continue;
        }
        let Some(frame) = frame.as_mut() else {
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
        dirty = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_core::config::Config;

    fn app_with(doc: Document) -> PicApp {
        let config = Config::default();
        let palette = palette_from(&config);
        PicApp {
            doc,
            tokens: Tokens::from_palette(&palette),
            shape: Shape::from_bar(
                config.bar.island_radius,
                config.bar.chip_radius,
            ),
            scale: TypeScale::from_base(config.bar.font_size),
            font: config.bar.font.clone(),
            size: (WIDTH, HEIGHT),
            zoom: 1.0,
            pan: (0.0, 0.0),
            fit_mode: false,
            crop_mode: false,
            crop_anchor: None,
            crop_drag: None,
            panning: false,
            pan_anchor: None,
            pan_start: (0.0, 0.0),
            drag_slider: None,
            drag_value: 0.0,
            drag_origin: Adjust::default(),
            drag_preview_at: Instant::now(),
            shift: false,
            ctrl: false,
            hover_close: false,
            hover_button: None,
            press_close: false,
            press_button: None,
            buttons: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            close: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            message: None,
            quit: false,
        }
    }

    #[test]
    fn g_toggles_grayscale() {
        let mut app = app_with(Document::blank());
        assert!(app.on_key(KEY_G, true));
        assert!(app.doc.adjust.grayscale);
        assert!(app.on_key(KEY_G, true));
        assert!(!app.doc.adjust.grayscale);
    }

    #[test]
    fn i_toggles_invert() {
        let mut app = app_with(Document::blank());
        assert!(app.on_key(KEY_I, true));
        assert!(app.doc.adjust.invert);
    }

    #[test]
    fn zero_fits_and_one_restores_actual_size() {
        let mut app = app_with(Document::blank());
        assert!(app.on_key(KEY_0, true));
        assert!(app.fit_mode);
        assert!(app.on_key(KEY_1, true));
        assert_eq!(app.zoom, 1.0);
        assert!(!app.fit_mode);
    }

    #[test]
    fn zoom_is_clamped() {
        let mut app = app_with(Document::blank());
        for _ in 0..80 {
            app.on_scroll(-1.0);
        }
        assert!(app.zoom <= ZOOM_MAX);
        for _ in 0..200 {
            app.on_scroll(1.0);
        }
        assert!(app.zoom >= ZOOM_MIN);
    }

    #[test]
    fn ctrl_z_undoes_last_adjustment() {
        let mut app = app_with(Document::blank());
        app.on_key(KEY_G, true);
        assert!(app.on_ctrl(KEY_Z));
        assert!(!app.doc.adjust.grayscale);
    }

    #[test]
    fn slider_drag_commits_on_release() {
        let mut app = app_with(Document::blank());
        let layout = app.layout();
        let row = layout::slider_rects(&layout)[0].1;
        assert!(app.on_click(
            PointerButton::Left,
            (row.right() - 1.0) as f64,
            row.center_y() as f64
        ));
        // 按下时先按落点预览一帧，但撤销栈还是空的：撤销点留到松手才记。
        assert!(app.doc.adjust.brightness > 0.9);
        assert!(!app.doc.can_undo());
        assert!(app.drag_value > 0.9);
        assert!(app.on_release());
        assert!(app.doc.adjust.brightness > 0.9);
        assert!(app.doc.can_undo());
    }

    #[test]
    fn slider_drag_only_takes_one_undo_step() {
        let mut app = app_with(Document::blank());
        let layout = app.layout();
        let row = layout::slider_rects(&layout)[0].1;
        let y = row.center_y() as f64;
        assert!(app.on_click(PointerButton::Left, (row.x + 1.0) as f64, y));
        // 拖动过程中连续几帧都不碰撤销栈，只更新预览与临时值。
        for step in 1..=5 {
            let x = row.x + row.w * step as f32 / 25.0;
            assert!(app.on_motion(x as f64, y));
            assert!(!app.doc.can_undo());
        }
        assert!(app.on_release());
        assert!((app.doc.adjust.brightness + 0.61).abs() < 0.05);
        // 整条拖动只留一步：撤销一次就回到拖动之前。
        assert!(app.doc.undo());
        assert_eq!(app.doc.adjust.brightness, 0.0);
        assert!(!app.doc.can_undo());
    }

    #[test]
    fn crop_drag_commits_region() {
        let mut app = app_with(Document::blank());
        app.crop_mode = true;
        let canvas = app.layout().canvas;
        assert!(app.on_click(
            PointerButton::Left,
            (canvas.x + 100.0) as f64,
            (canvas.y + 100.0) as f64
        ));
        assert!(
            app.on_motion((canvas.x + 400.0) as f64, (canvas.y + 300.0) as f64)
        );
        app.commit_crop();
        assert!(app.doc.crop.is_some());
        assert!(!app.crop_mode);
        let (width, height) = app.doc.preview_size();
        assert!(width > 0 && height > 0);
    }

    #[test]
    fn panning_moves_image_and_clamps() {
        let mut app = app_with(Document::blank());
        let canvas = app.layout().canvas;
        let cx = canvas.center_x() as f64;
        let cy = canvas.center_y() as f64;
        assert!(!app.on_click(PointerButton::Left, cx, cy));
        assert!(app.panning);
        assert!(app.on_motion(cx + 50.0, cy + 20.0));
        assert!((app.pan.0 - 50.0).abs() < 1e-3);
        assert!(app.on_release());
        assert!(!app.panning);
    }

    #[test]
    fn save_writes_file() {
        let mut app = app_with(Document::blank());
        let stem = format!(
            "yl-pic-save-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        app.doc.path = Some(std::env::temp_dir().join(format!("{stem}.png")));
        app.save();
        let exported = std::env::temp_dir().join(format!("{stem}-yl.png"));
        assert!(exported.exists());
        let _ = std::fs::remove_file(&exported);
    }

    #[test]
    fn toolbar_buttons_dispatch() {
        let mut app = app_with(Document::blank());
        app.set_zoom(4.0);
        let layout = app.layout();
        let actual = layout::button_rects(&layout)
            .into_iter()
            .find(|(button, _)| *button == Button::Actual)
            .map(|(_, rect)| rect)
            .expect("应有 1:1 按钮");
        assert!(app.on_click(
            PointerButton::Left,
            actual.center_x() as f64,
            actual.center_y() as f64
        ));
        assert_eq!(app.zoom, 1.0);
    }
}