//! yl-bar：Material 3 三段式顶栏。
//!
//! 数据来源全部是本地的：样式读 `generated/yl-bar.toml`，时钟读系统时区，
//! 电池读 sysfs，不依赖任何第三方库。配置热重载走 `yl-ipc`：`yld` 把
//! [`ComponentRequest::Reload`] 发到 `yl-bar.sock`，这里重读派生文件并重绘。

mod clock;
mod layout;
mod paint;
mod power;
mod state;

use std::process::ExitCode;

use yl_core::generated::BarFile;
use yl_ipc::transport::Listener;
use yl_ipc::{Component, ComponentRequest};
use yl_ui::{load_bar, text_engine, Frame, Tokens};
use yl_wayland::{App, Event, LayerOptions, SurfaceId};

use crate::power::Battery;
use crate::state::BarState;

/// 上一次提交画面的特征，用它判断这一帧是否需要重画。
#[derive(Clone, Debug, PartialEq)]
struct Painted {
    width: u32,
    height: u32,
    clock: String,
    battery: Option<Battery>,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-bar: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut bar = load_bar();
    let mut tokens = Tokens::from_bar(&bar.colors, bar.bar_alpha, bar.chip_alpha);

    let mut app = App::connect().map_err(|error| error.to_string())?;
    let mut surface = create_layer(&mut app, &bar)?;
    let listener = Listener::spawn(Component::Bar);

    let mut state = BarState::default();
    let mut frame: Option<Frame> = None;
    let mut painted: Option<Painted> = None;

    loop {
        let now = clock::local_now();
        let timeout = clock::millis_until_tick(now, bar.clock_seconds);
        let events = app.pump(timeout).map_err(|error| error.to_string())?;

        if apply_requests(
            listener.poll(),
            &mut app,
            &mut surface,
            &mut bar,
            &mut tokens,
            &mut frame,
        )? {
            return Ok(());
        }

        let mut closed = false;
        for event in &events {
            match event {
                Event::Configured { id, width, height } if *id == surface => {
                    frame = Some(Frame::new(
                        *width,
                        *height,
                        tokens,
                        text_engine(&bar),
                    ));
                    painted = None;
                }
                Event::Closed { id } if *id == surface => closed = true,
                _ => {}
            }
        }
        if closed {
            return Ok(());
        }

        let frame = match frame.as_mut() {
            Some(frame) => frame,
            None => continue,
        };
        let current = Painted {
            width: frame.canvas.width(),
            height: frame.canvas.height(),
            clock: now.format(bar.clock_seconds),
            battery: power::read(),
        };
        if painted.as_ref() == Some(&current) {
            continue;
        }

        state.clock = current.clock.clone();
        state.battery = current.battery;
        paint::draw(frame, &bar, &state);
        let pixels = frame.to_argb8888();
        app.commit_frame(surface, &pixels, current.width, current.height)
            .map_err(|error| error.to_string())?;
        painted = Some(current);
    }
}

/// 按状态栏配置创建顶栏 layer。
fn create_layer(app: &mut App, bar: &BarFile) -> Result<SurfaceId, String> {
    let options = LayerOptions::top_bar(
        bar.height,
        bar.margin_top as i32,
        bar.margin_side as i32,
    );
    app.create_layer(&options).map_err(|error| error.to_string())
}

/// 处理 IPC 指令；返回 `true` 表示收到退出指令。
fn apply_requests(
    requests: Vec<ComponentRequest>,
    app: &mut App,
    surface: &mut SurfaceId,
    bar: &mut BarFile,
    tokens: &mut Tokens,
    frame: &mut Option<Frame>,
) -> Result<bool, String> {
    for request in requests {
        match request {
            ComponentRequest::Reload => {
                match reload(app, surface, bar, tokens, frame) {
                    Ok(()) => eprintln!("[yl-bar] 配置已重载"),
                    Err(error) => eprintln!("[yl-bar] 重载失败：{error}"),
                };
            }
            ComponentRequest::Quit => return Ok(true),
            ComponentRequest::Ping
            | ComponentRequest::Show { .. }
            | ComponentRequest::Hide => {}
        }
    }
    Ok(false)
}

/// 重读派生配置；尺寸或边距变化时重建 layer，否则就地换令牌与画布。
fn reload(
    app: &mut App,
    surface: &mut SurfaceId,
    bar: &mut BarFile,
    tokens: &mut Tokens,
    frame: &mut Option<Frame>,
) -> Result<(), String> {
    let next = load_bar();
    *tokens = Tokens::from_bar(&next.colors, next.bar_alpha, next.chip_alpha);

    let resized = next.height != bar.height
        || next.margin_top != bar.margin_top
        || next.margin_side != bar.margin_side;
    *bar = next;

    if resized {
        app.destroy_surface(*surface);
        *surface = create_layer(app, bar)?;
        *frame = None;
        return Ok(());
    }

    if let Some(old) = frame.take() {
        *frame = Some(Frame::new(
            old.canvas.width(),
            old.canvas.height(),
            *tokens,
            text_engine(bar),
        ));
    }
    Ok(())
}