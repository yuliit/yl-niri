//! yl-notify：Material 3 通知守护。
//!
//! 通知区域是一块右上角的 overlay layer，卡片自上而下堆叠，高度随内容变化，
//! 因此条目增减时会重建表面。样式读 `generated/yl-notify.toml`，热重载走
//! `yl-ipc` 的 [`ComponentRequest::Reload`]。
//!
//! 通知来源有两条：D-Bus 的 `org.freedesktop.Notifications`（[`bus`] 模块，
//! 独立线程收发），以及 [`ComponentRequest::Show`] 推入的演示通知——后者在
//! 没有通知总线的环境下用来验证排版、堆叠与到期。

mod bus;
mod card;
mod paint;
mod stack;

use std::process::ExitCode;
use std::time::Instant;

use yl_core::generated::NotifyFile;
use yl_ipc::transport::Listener;
use yl_ipc::{Component, ComponentRequest};
use yl_ui::{load_notify, text_engine_for, Frame, TextEngine, Tokens};
use yl_wayland::{Anchors, App, Event, LayerOptions, Margin, SurfaceId};

use crate::paint::CARD_ALPHA;
use crate::stack::Stack;

/// 轮询上限：IPC 指令与总线事件都是异步来的，超时太长会拖慢热重载。
const TICK_MS: u32 = 400;
/// 唤醒间隔下限，避免到期时刻极近时忙转。
const MIN_WAIT_MS: u32 = 50;
/// 入场动画期间的唤醒间隔，约 60 fps；动画一停立刻回到事件阻塞。
const ANIM_FRAME_MS: u32 = 16;
/// `NotificationClosed` 的关闭原因：到期。
const REASON_EXPIRED: u32 = 1;
/// `NotificationClosed` 的关闭原因：被 `CloseNotification` 关掉。
const REASON_CLOSED_BY_CALL: u32 = 3;
/// `NotificationClosed` 的关闭原因：超出可见上限被挤掉。
const REASON_EVICTED: u32 = 2;

/// 上一次提交画面的特征，用它判断这一帧是否需要重画。
#[derive(Clone, Debug, PartialEq)]
struct Painted {
    width: u32,
    height: u32,
    items: Vec<(u32, String, String, String)>,
    /// 各卡片的入场进度（百分数），动画帧靠它触发重绘。
    enter: Vec<u8>,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-notify: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut file = load_notify();
    let mut tokens = Tokens::from_notify(&file.colors, CARD_ALPHA);

    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Notify);
    let bus = bus::Bus::spawn();

    let mut stack = Stack::default();
    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    // 画布不存在时文本引擎放在这里，保证同一时刻只有一份字体被加载。
    let mut idle_engine: Option<TextEngine> = Some(text_engine_for(&file.font));
    let mut painted: Option<Painted> = None;

    loop {
        let events = app
            .pump(wait_timeout(&stack, Instant::now()))
            .map_err(|error| error.to_string())?;

        let mut dirty = false;
        for request in listener.poll() {
            match request {
                ComponentRequest::Reload => {
                    let old_position = file.position.clone();
                    file = load_notify();
                    tokens = Tokens::from_notify(&file.colors, CARD_ALPHA);
                    // 位置变了，锚点跟着变，旧表面必须重建，否则还停在原来的角。
                    if file.position != old_position {
                        if let Some(id) = surface.take() {
                            app.destroy_surface(id);
                        }
                        park_engine(&mut idle_engine, &mut frame);
                        painted = None;
                    }
                    dirty = true;
                    eprintln!("[yl-notify] 配置已重载");
                }
                ComponentRequest::Show { view } => {
                    let ttl = file.timeout.saturating_mul(1_000);
                    stack.push("yl-notify", "演示通知", view, ttl);
                    dirty = true;
                }
                ComponentRequest::Hide => {
                    for id in stack.take_all() {
                        bus.closed(id, REASON_CLOSED_BY_CALL);
                    }
                    dirty = true;
                }
                ComponentRequest::Quit => return Ok(()),
                ComponentRequest::Ping => {}
            }
        }

        // 总线线程收进来的真实通知
        for event in bus.poll() {
            match event {
                bus::Event::Notify {
                    id,
                    app,
                    title,
                    body,
                    replaces,
                    timeout,
                } => {
                    let ttl = resolve_timeout(&file, timeout);
                    stack.push_with_id(id, replaces, app, title, body, ttl);
                    dirty = true;
                }
                bus::Event::Close { id } => dirty |= stack.remove(id),
            }
        }

        for id in stack.take_evicted() {
            bus.closed(id, REASON_EVICTED);
        }

        for id in stack.expire_ids(Instant::now()) {
            bus.closed(id, REASON_EXPIRED);
            dirty = true;
        }

        for event in &events {
            match event {
                Event::Configured { id, width, height } if Some(*id) == surface => {
                    let engine = take_engine(&mut idle_engine, &mut frame, &file);
                    frame = Some(Frame::new(*width, *height, tokens, engine));
                    dirty = true;
                }
                Event::Closed { id } if Some(*id) == surface => {
                    surface = None;
                    park_engine(&mut idle_engine, &mut frame);
                    painted = None;
                }
                _ => {}
            }
        }

        if stack.is_empty() {
            if let Some(id) = surface.take() {
                app.destroy_surface(id);
            }
            park_engine(&mut idle_engine, &mut frame);
            painted = None;
            continue;
        }

        let now = Instant::now();
        let cards = match measure(&mut frame, &mut idle_engine, &file, &stack, now) {
            Some(cards) => cards,
            None => continue,
        };
        let height = card::stack_height(&cards, &file);

        if needs_layer(&app, surface, height) {
            if let Some(id) = surface.take() {
                app.destroy_surface(id);
                park_engine(&mut idle_engine, &mut frame);
            }
            surface = Some(create_layer(&mut app, &file, height)?);
            painted = None;
            continue;
        }

        let frame = match frame.as_mut() {
            Some(frame) => frame,
            None => continue,
        };
        let current = Painted {
            width: frame.canvas.width(),
            height: frame.canvas.height(),
            items: stack.signature(),
            enter: cards
                .iter()
                .map(|card| (card.enter * 100.0) as u8)
                .collect(),
        };
        if !dirty && painted.as_ref() == Some(&current) {
            continue;
        }

        paint::draw(frame, &file, &cards);
        let pixels = frame.to_argb8888();
        let id = match surface {
            Some(id) => id,
            None => continue,
        };
        app.commit_frame(id, &pixels, current.width, current.height)
            .map_err(|error| error.to_string())?;
        painted = Some(current);
    }
}

/// 把总线给的 `expire_timeout` 换算成栈里用的毫秒数。
///
/// 规范约定：-1 表示用服务端默认值，0 表示永不超时，正数就是毫秒。
fn resolve_timeout(file: &NotifyFile, timeout: i32) -> u32 {
    match timeout {
        -1 => file.timeout.saturating_mul(1_000),
        ms if ms > 0 => ms as u32,
        _ => 0,
    }
}

/// 下一次唤醒间隔：取最近一条通知的到期时间，并夹在合理区间内。
///
/// 有卡片还在入场动画里时按动画帧率唤醒，动画结束后立刻回到事件阻塞，
/// 不会退化成固定帧率轮询。
fn wait_timeout(stack: &Stack, now: Instant) -> u32 {
    if stack
        .items()
        .iter()
        .any(|item| card::enter_progress(item, now) < 1.0)
    {
        return ANIM_FRAME_MS;
    }
    let wait = stack
        .time_to_expiry(now)
        .map_or(u64::from(TICK_MS), |left| left.as_millis() as u64);
    wait.clamp(u64::from(MIN_WAIT_MS), u64::from(TICK_MS)) as u32
}

/// 按通知区域当前高度创建 overlay layer。
fn create_layer(
    app: &mut App,
    file: &NotifyFile,
    height: f32,
) -> Result<SurfaceId, String> {
    let options = layer_options(file, height);
    app.create_layer(&options).map_err(|error| error.to_string())
}

/// 把派生配置里的位置翻成锚点与边距。
///
/// 只锚定单个方向时，合成器会在另一个轴上居中，因此 `top-center` 只锚 `TOP`
/// 就够了，不需要计算屏幕宽度。
fn layer_options(file: &NotifyFile, height: f32) -> LayerOptions {
    let margin = file.margin as i32;
    // 卡片四周要留出投影边距，表面宽度因此比配置的卡片宽度大两圈。
    let width = file.width + (card::SHADOW * 2.0) as u32;
    let mut options = LayerOptions::notification(width, margin);
    options.height = height.round() as u32;
    match file.position.as_str() {
        "top-left" => {
            options.anchors = Anchors::TOP.with(Anchors::LEFT);
            options.margin = Margin::new(margin, 0, 0, margin);
        }
        "bottom-right" => {
            options.anchors = Anchors::BOTTOM.with(Anchors::RIGHT);
            options.margin = Margin::new(0, margin, margin, 0);
        }
        "bottom-left" => {
            options.anchors = Anchors::BOTTOM.with(Anchors::LEFT);
            options.margin = Margin::new(0, 0, margin, margin);
        }
        "top-center" => {
            options.anchors = Anchors::TOP;
            options.margin = Margin::new(margin, 0, 0, 0);
        }
        // 未知值按右上角，保证派生文件被手改坏也不会丢通知。
        _ => {}
    }
    options
}

/// 现有表面高度是否与内容不符；没有表面时也要建。
fn needs_layer(app: &App, surface: Option<SurfaceId>, height: f32) -> bool {
    match surface {
        None => true,
        Some(id) => needs_layer_for_size(app.surface_size(id), height),
    }
}

/// 纯尺寸判定：抽出来是为了不连合成器也能单测。
fn needs_layer_for_size(size: Option<(u32, u32)>, height: f32) -> bool {
    match size {
        Some((_, current)) => (current as f32 - height).abs() > 0.5,
        None => true,
    }
}

/// 取一份文本引擎：画布里有就借画布那份，否则用闲置的那份。
fn take_engine(
    idle: &mut Option<TextEngine>,
    frame: &mut Option<Frame>,
    file: &NotifyFile,
) -> TextEngine {
    if let Some(engine) = idle.take() {
        return engine;
    }
    match frame.take() {
        Some(old) => old.text,
        None => text_engine_for(&file.font),
    }
}

/// 把文本引擎放回闲置槽，画布随之下线。
fn park_engine(idle: &mut Option<TextEngine>, frame: &mut Option<Frame>) {
    if idle.is_none() {
        if let Some(old) = frame.take() {
            *idle = Some(old.text);
        }
    }
    *frame = None;
}

/// 量出全部卡片；没有可用的文本引擎时返回 `None`。
fn measure(
    frame: &mut Option<Frame>,
    idle: &mut Option<TextEngine>,
    file: &NotifyFile,
    stack: &Stack,
    now: Instant,
) -> Option<Vec<card::Card>> {
    let text = match frame.as_mut() {
        Some(frame) => &mut frame.text,
        None => idle.as_mut()?,
    };
    Some(card::layout(text, file, stack.items(), now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn wait_is_clamped() {
        let stack = Stack::default();
        assert_eq!(wait_timeout(&stack, Instant::now()), TICK_MS);
    }

    #[test]
    fn wait_shrinks_for_near_expiry() {
        let mut stack = Stack::default();
        stack.push("app", "标题", "", 1);
        // 刚压入的通知还在入场动画里，先按动画帧率唤醒。
        assert_eq!(wait_timeout(&stack, Instant::now()), ANIM_FRAME_MS);
        // 动画结束后，唤醒间隔回落到到期时间。
        let later = Instant::now() + Duration::from_millis(card::ENTER_MS);
        assert_eq!(wait_timeout(&stack, later), MIN_WAIT_MS);
    }

    #[test]
    fn wait_tracks_expiry_within_bounds() {
        let mut stack = Stack::default();
        stack.push("app", "标题", "", 400);
        // 入场动画结束后还剩 200 ms，唤醒间隔应贴着剩余时长。
        let later = Instant::now() + Duration::from_millis(card::ENTER_MS);
        let wait = wait_timeout(&stack, later);
        assert!(wait >= MIN_WAIT_MS && wait <= TICK_MS);
        assert!(wait >= 180 && wait <= 200, "实际：{wait}");
    }

    #[test]
    fn layer_is_required_without_surface() {
        assert!(needs_layer_for_size(None, 42.0));
        assert!(!needs_layer_for_size(Some((100, 42)), 42.2));
        assert!(needs_layer_for_size(Some((100, 42)), 100.0));
    }

    #[test]
    fn wait_is_never_zero() {
        let mut stack = Stack::default();
        stack.push("app", "标题", "", 1);
        let later = Instant::now() + Duration::from_millis(card::ENTER_MS);
        assert!(wait_timeout(&stack, later) >= MIN_WAIT_MS);
        assert!(wait_timeout(&stack, later) <= TICK_MS);
        assert_eq!(Duration::from_millis(0).as_millis(), 0);
    }

    fn file(position: &str) -> NotifyFile {
        NotifyFile {
            backend: String::from("yl-notify"),
            timeout: 3,
            width: 360,
            margin: 8,
            radius: 14,
            gap: 8,
            position: position.to_string(),
            font: String::from("sans"),
            font_size: 12,
            colors: yl_core::generated::NotifyColors {
                surface: String::from("#000000"),
                surface_container: String::from("#111111"),
                on_surface: String::from("#ffffff"),
                on_surface_variant: String::from("#cccccc"),
                primary: String::from("#8888ff"),
                on_primary: String::from("#000000"),
                error: String::from("#ff0000"),
                on_error: String::from("#ffffff"),
                outline: String::from("#444444"),
                glass_highlight: String::from("#ffffff"),
            },
        }
    }

    #[test]
    fn position_selects_corner_anchors() {
        let cases = [
            ("top-left", (true, false, true, false)),
            ("bottom-right", (false, true, false, true)),
            ("bottom-left", (false, true, true, false)),
            ("top-center", (true, false, false, false)),
            // 未知值与缺省值都落在右上角。
            ("nonsense", (true, false, false, true)),
        ];
        for (name, (top, bottom, left, right)) in cases {
            let options = layer_options(&file(name), 120.0);
            assert_eq!(options.anchors.top, top, "{name} top");
            assert_eq!(options.anchors.bottom, bottom, "{name} bottom");
            assert_eq!(options.anchors.left, left, "{name} left");
            assert_eq!(options.anchors.right, right, "{name} right");
            assert_eq!(options.height, 120);
            assert_eq!(options.width, 360 + (card::SHADOW * 2.0) as u32);
        }
    }

    #[test]
    fn margins_follow_the_edge() {
        let options = layer_options(&file("bottom-left"), 100.0);
        assert_eq!(options.margin.bottom, 8);
        assert_eq!(options.margin.left, 8);
        assert_eq!(options.margin.top, 0);
        assert_eq!(options.margin.right, 0);
    }
}