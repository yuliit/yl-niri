//! yl-dock：屏幕底部的应用快捷启动栏。
//!
//! 一块贴底居中的 layer 表面，里面是一行等宽图标：前排固定是套件自己的
//! 组件，运行中的其它应用追加在后面，窗口关掉就消失。点击图标时，已经
//! 有窗口的直接聚焦，没有窗口的走 `yl` 子命令冷启动。
//!
//! 显示策略由 `bar.dock` 决定：`always` 常驻并预留工作区空间；`autohide`
//! 不预留空间，收起时表面销毁，靠屏幕底边一条透明热区把指针引出来。
//! 窗口列表每秒采样一次 niri 的控制接口，没有新事件时主循环完全阻塞；
//! 悬停与按下走 `FeedbackSet` 弹簧插值，收敛后立刻停帧。

mod apps;
mod layout;
mod paint;
mod reveal;
mod state;

use std::process::ExitCode;
use std::time::Instant;

use yl_core::icons;
use yl_core::niri;
use yl_ipc::transport::Listener;
use yl_ipc::Component;
use yl_ui::{
    load_bar, load_config, text_engine, Canvas, Color, Frame, FrameUpload,
    MotionSpec, Tokens,
};
use yl_wayland::{
    App, Event, InputEvent, LayerOptions, PointerButton, SurfaceId,
};

use crate::layout::DockLayout;
use crate::reveal::{Mode, Reveal};
use crate::state::DockState;

/// 动画期间的单帧等待上限：约 60fps，收敛后立刻回到阻塞。
const ANIM_WAIT_MS: u32 = 16;
/// 静止时的兜底等待。窗口开关、配置重载都会把唤醒 fd 打醒，这个值只是
/// 「万一没人叫醒」的安全网，不必再靠它去轮询 niri。
const IDLE_WAIT_MS: u32 = 1000;
/// 图标位图缓存尺寸：位图图标本身只有 27 像素见方，悬停放大到最大也就
/// 35 像素，按 64 解码既够锐也不浪费内存。
const IMAGE_CACHE: u32 = 64;
/// layer 外边距：底板直接贴屏幕底边，这里保持 0，让整块表面正好压到底。
const MARGIN_BOTTOM: i32 = 0;
/// 自动隐藏时底部热区的高度：只有几像素，刚好接住鼠标扫到底边的那一下。
const HOT_HEIGHT: u32 = 4;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-dock: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    // 同一条 socket 路径只能有一个 Dock：再起一份就退出，避免两块 Dock
    // 叠在一起、点击落到谁身上全看合成器心情。
    let listener = Listener::spawn(Component::Dock);
    if !listener.listening() {
        return Ok(());
    }
    let mut bar = load_bar();
    // 配置成 `hidden` 时不该被拉起；万一被会话脚本带起来，立刻退出而不是
    // 留一块没人要的表面。
    if bar.dock == "hidden" {
        return Ok(());
    }
    let mut mode = Mode::parse(&bar.dock);
    let mut tokens =
        Tokens::from_bar(&bar.colors, bar.bar_alpha, bar.chip_alpha);
    let spec = MotionSpec::from_config(&load_config().motion);

    let mut app = App::connect().map_err(|error| error.to_string())?;
    let mut state = DockState::new(spec);
    // 先用一次性查询垫底：事件流连上之前的第一帧不该是空 Dock。
    let initial = niri::all_windows().unwrap_or_default();
    state.set_apps(apps::list(&initial));
    // 表面宽度 = 底板宽度 + 两侧给放大留的透明宽度。
    let mut width = layout::surface_width(state.apps.len());
    let mut reveal = Reveal::new(mode);

    // 自动隐藏时先建热区、后按需建 Dock：收起状态下屏幕上只有那条细带。
    let mut hot: Option<SurfaceId> = match mode {
        Mode::Autohide => Some(create_hot(&mut app)?),
        Mode::Always => None,
    };
    let mut surface: Option<SurfaceId> = match reveal.visible() {
        true => Some(create_dock(&mut app, mode, width)?),
        false => None,
    };

    app.set_wake_fd(listener.wake_fd());
    // 应用列表走 niri 事件流：开一个窗口、关一个窗口都在下一帧反映出来，
    // 不再靠定时轮询。投影先用一次性查询垫底，免得事件流连上之前是空的。
    let windows = niri::Watcher::spawn();
    if let Some(fd) = windows.wake_fd() {
        app.add_wake_fd(fd);
    }
    let mut tracker = niri::Tracker::seed(initial, None);

    let mut cache = icons::Cache::new(IMAGE_CACHE);
    let mut frame: Option<Frame> = None;
    // 上一帧快照 + 预乘镜像：只重新转换变化过的行，静止区域沿用旧字节。
    let mut upload = FrameUpload::new();
    // 表面是否已经被合成器 configure 过。新表面在 configure 之前不能提交
    // 帧，所以重画要等到这一位立起来。
    let mut configured = false;
    // 本帧布局：命中测试与绘制共用同一份。
    let mut layout: Option<DockLayout> = None;
    let mut dirty = true;
    // 上一帧是否真的提交出了内容：动画节拍靠它判断有没有帧在等上屏。
    let mut committed = true;
    // 调试埋点开关只在启动时读一次，主循环里不再碰环境变量。
    let trace = std::env::var_os("YL_DOCK_TRACE").is_some();

    loop {
        // 动画期间跟着合成器节拍走：上一帧真的上屏了就等它回报帧事件再画
        // 下一帧（`ANIM_WAIT_MS` 兜底），没提交出内容时退回定时器节拍；
        // 不在动画里就长睡，窗口开关与配置重载会通过唤醒 fd 把主循环叫醒。
        let mut wait = match (state.is_animating(), surface, committed) {
            (false, _, _) => IDLE_WAIT_MS,
            (true, Some(id), true) => app.frame_wait(Some(id), ANIM_WAIT_MS),
            (true, _, _) => ANIM_WAIT_MS,
        };
        // 收起倒计时进行中时按剩余时间醒来，否则指针离开后要等满一秒才收起。
        if let Some(deadline) = reveal.deadline() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            wait = wait.min((remaining.as_millis() as u32).max(1));
        }
        let events = app.pump(wait).map_err(|error| error.to_string())?;

        for request in listener.poll() {
            match request {
                yl_ipc::ComponentRequest::Quit => return Ok(()),
                yl_ipc::ComponentRequest::Reload => {
                    bar = load_bar();
                    // 设置里把任务栏关掉后要真的走人：表面留着等于「关了还在」。
                    if bar.dock == "hidden" {
                        return Ok(());
                    }
                    let next = Mode::parse(&bar.dock);
                    tokens = Tokens::from_bar(
                        &bar.colors,
                        bar.bar_alpha,
                        bar.chip_alpha,
                    );
                    // 字号与停靠方式都可能变，文本引擎跟着重建：直接换一套表面最省事。
                    if let Some(id) = surface.take() {
                        app.destroy_surface(id);
                    }
                    if let Some(id) = hot.take() {
                        app.destroy_surface(id);
                    }
                    if next != mode {
                        // 常驻与自动隐藏的初始可见性不同，策略要跟着重置。
                        reveal = Reveal::new(next);
                        mode = next;
                    }
                    if mode == Mode::Autohide {
                        hot = Some(create_hot(&mut app)?);
                    }
                    if reveal.visible() {
                        surface = Some(create_dock(&mut app, mode, width)?);
                    }
                    frame = None;
                    upload = FrameUpload::new();
                    configured = false;
                    layout = None;
                    dirty = true;
                    eprintln!("[yl-dock] 配置已重载");
                }
                _ => {}
            }
        }

        let mut closed = false;
        for event in &events {
            match event {
                Event::Configured {
                    id,
                    width: surface_w,
                    height: surface_h,
                } => {
                    if Some(*id) == surface {
                        frame = Some(yl_ui::reuse_frame(
                            frame.take(),
                            *surface_w,
                            *surface_h,
                            tokens,
                            || text_engine(&bar),
                        ));
                        configured = true;
                        layout = None;
                        dirty = true;
                    } else if Some(*id) == hot {
                        // 热区不画东西，但 layer 表面必须先有一帧才能接指针。
                        commit_blank(&mut app, *id, *surface_w, *surface_h)?;
                    }
                }
                Event::Closed { id } => {
                    if Some(*id) == surface {
                        // 常驻模式下被合成器关掉就是该退出了；自动隐藏模式
                        // 只是这一轮收起，下次扫到底边还会重建。
                        match mode {
                            Mode::Always => closed = true,
                            Mode::Autohide => {
                                reveal.force_hide();
                                surface = None;
                                configured = false;
                                layout = None;
                            }
                        }
                    } else if Some(*id) == hot {
                        hot = Some(create_hot(&mut app)?);
                    }
                }
                Event::Input { id, event } if Some(*id) == surface => {
                    match event {
                        InputEvent::PointerEnter { .. } => reveal.dock_enter(),
                        InputEvent::PointerLeave => {
                            reveal.dock_leave(Instant::now());
                            dirty |=
                                on_input(&mut state, layout.as_ref(), event);
                        }
                        _ => {
                            dirty |=
                                on_input(&mut state, layout.as_ref(), event)
                        }
                    }
                }
                Event::Input { id, event } if Some(*id) == hot => {
                    // 只认「进入」：收起过程中指针会一直停在热区里，若对
                    // 移动事件也响应，Dock 会反复弹出又收起。
                    if matches!(event, InputEvent::PointerEnter { .. })
                        && reveal.hot_enter()
                    {
                        surface = Some(create_dock(&mut app, mode, width)?);
                        configured = false;
                        dirty = true;
                    }
                }
                _ => {}
            }
        }
        if closed {
            return Ok(());
        }

        let now = Instant::now();
        // 基准布局每轮算一次：命中测试、放大曲线、绘制共用同一份。
        // 三处各算一遍不仅浪费，还容易因为图标个数刚变而对不上。
        let base = match (&frame, configured) {
            (Some(frame), true) => {
                Some(layout::compute(frame.canvas.bounds(), state.apps.len()))
            }
            _ => None,
        };

        // 推进一帧反馈动画；收敛后返回 false，下一轮就不再请求帧。
        let animating = state.sync(base.as_ref(), now);
        if base.is_some() {
            layout = base;
        }

        // 宽限期已过：销毁 Dock 表面，屏幕上只剩底部热区。
        if reveal.tick(Instant::now()) {
            if let Some(id) = surface.take() {
                app.destroy_surface(id);
            }
            configured = false;
            layout = None;
            dirty = true;
        }

        // 事件流这一轮攒下的窗口变化：并进投影后只在真的变了才重算列表。
        // 别的 output 上的工作区切换之类不影响 Dock 的事件会被 `apply` 挡掉。
        let mut windows_changed = false;
        for event in windows.poll() {
            windows_changed |= tracker.apply(&event);
        }
        if windows_changed {
            let next = apps::list(tracker.all_windows());
            if state.set_apps(next) {
                dirty = true;
                // 图标个数变了，表面宽度必须跟着变；layer 表面的尺寸在创建
                // 时就定死了，只能销毁重建。收起状态下只记下新宽度。
                let wanted = layout::surface_width(state.apps.len());
                if wanted != width {
                    width = wanted;
                    if let Some(id) = surface.take() {
                        app.destroy_surface(id);
                        surface = Some(create_dock(&mut app, mode, width)?);
                        frame = None;
                        upload = FrameUpload::new();
                        configured = false;
                        layout = None;
                    }
                }
            }
        }

        let Some(surface_id) = surface else {
            continue;
        };
        if !configured {
            continue;
        }
        let Some(frame) = frame.as_mut() else {
            continue;
        };
        if !dirty && !animating {
            continue;
        }
        // 上一帧还没上屏就先让位：合成器会重发指针事件，若对每条事件都提交
        // 新帧，buffer 交换就排起队来，动画反而更不跟手。等它回报帧事件再画。
        if !app.ready_to_draw(Some(surface_id)) {
            continue;
        }
        let Some(base) = layout.as_ref() else {
            continue;
        };
        if trace {
            use std::sync::atomic::{AtomicU64, Ordering};
            static N: AtomicU64 = AtomicU64::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            if n % 60 == 0 {
                eprintln!(
                    "[trace] frame={n} dirty={dirty} animating={animating} hover={:?} events={}",
                    state.hover,
                    events.len()
                );
            }
        }
        paint::draw(frame, &bar, &state, &mut cache, base);
        let (width, height) = (frame.canvas.width(), frame.canvas.height());
        let area = upload.update(&frame.canvas);
        committed = area.is_some();
        if let Some(area) = area {
            app.commit_frame_incremental(
                surface_id,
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

/// 建 Dock 表面。`width` 是表面宽度，其中两侧各有一段透明留白。
fn create_dock(
    app: &mut App,
    mode: Mode,
    width: u32,
) -> Result<SurfaceId, String> {
    let options = match mode {
        Mode::Always => {
            // 只有底板预留工作区：上方那圈透明留白是给放大动画的，不该让
            // 窗口也跟着往上缩。
            LayerOptions::dock(width, layout::HEIGHT, MARGIN_BOTTOM)
                .with_reserved(layout::BAR_HEIGHT)
        }
        Mode::Autohide => {
            LayerOptions::dock_autohide(width, layout::HEIGHT, MARGIN_BOTTOM)
        }
    };
    let id = app
        .create_layer(&options)
        .map_err(|error| error.to_string())?;
    // 输入区域裁到底板本身：表面两侧与上方的透明留白不该吃掉底下窗口的
    // 点击，否则贴着 Dock 上沿点一下就没反应。
    let bar = width.saturating_sub((layout::OVERFLOW * 2.0) as u32);
    let x = (width as i32 - bar as i32) / 2;
    let y = layout::HEIGHT as i32 - layout::BAR_HEIGHT as i32;
    app.set_input_region(id, x, y, bar as i32, layout::BAR_HEIGHT as i32)
        .map_err(|error| error.to_string())?;
    Ok(id)
}

fn create_hot(app: &mut App) -> Result<SurfaceId, String> {
    app.create_layer(&LayerOptions::dock_hot_zone(HOT_HEIGHT))
        .map_err(|error| error.to_string())
}

/// 给表面提交一帧全透明缓冲：热区不画内容，但必须有 buffer 才接得到指针。
fn commit_blank(
    app: &mut App,
    id: SurfaceId,
    width: u32,
    height: u32,
) -> Result<(), String> {
    let mut canvas = Canvas::new(width, height);
    canvas.clear(Color::TRANSPARENT);
    let pixels = canvas.to_argb8888_premultiplied();
    app.commit_frame_damaged(id, &pixels, width, height, None)
        .map_err(|error| error.to_string())
}

/// 指针事件：悬停高亮、按下反馈、松开触发启动 / 聚焦。
fn on_input(
    state: &mut DockState,
    layout: Option<&DockLayout>,
    event: &InputEvent,
) -> bool {
    let slot_at = |x: f64, y: f64| {
        layout.and_then(|layout| layout::hit(layout, x as f32, y as f32))
    };
    match event {
        InputEvent::PointerMotion { x, y } => {
            // 坐标与下标一起存：下标管高亮和名字，坐标管手风琴放大。
            let pointer = state.set_pointer(Some(*x as f32));
            let hover = state.set_hover(slot_at(*x, *y));
            pointer | hover
        }
        InputEvent::PointerLeave => {
            let pointer = state.set_pointer(None);
            let hover = state.set_hover(None);
            let press = state.set_press(None);
            pointer | hover | press
        }
        InputEvent::PointerButton {
            button: PointerButton::Left,
            pressed,
            x,
            y,
        } => {
            state.set_pointer(Some(*x as f32));
            let slot = slot_at(*x, *y);
            if *pressed {
                return state.set_press(slot);
            }
            let pressed_slot = state.press.take();
            // 只有「按下与松开都在同一个图标上」才算一次点击，
            // 拖出去再松开是取消，和原生控件的行为一致。
            if let (Some(pressed), Some(released)) = (pressed_slot, slot) {
                if pressed == released {
                    // 冷启动才播弹跳：只是把已有窗口提到前面时不弹。
                    let launched =
                        state.apps.get(released).is_some_and(apps::activate);
                    if launched {
                        state.launch(released);
                    }
                }
            }
            true
        }
        _ => false,
    }
}
