//! 通知栈的主循环：D-Bus 线程、IPC 指令与到期计时三路唤醒。
//!
//! 通知总线在 `bus` 里独立线程收发，主循环通过它的 wake fd 被动醒来，因此
//! 没有通知时不需要轮询。等待时长取「最早到期的卡片」与「动画下一帧」的较小
//! 值；一条都不剩时直接阻塞。
//!
//! 表面高度随卡片堆叠变化，而高度是建 layer 时的选项，所以尺寸一变就重建
//! 表面（`needs_layer` 负责判断差了多少）；重建前后把文本引擎与画布交接过去，
//! 避免反复分配整屏缓冲。

use crate::{bus, card, paint};
use std::process::ExitCode;
use std::time::Instant;

use yl_core::generated::NotifyFile;
use yl_ipc::transport::Listener;
use yl_ipc::{Component, ComponentRequest};
use yl_ui::paint::FrameUpload;
use yl_ui::{
    load_config, load_notify, text_engine_for, FeedbackSet, Frame, Material,
    MotionSpec, TextEngine, Tokens,
};
use yl_wayland::{
    Anchors, App, Event, InputEvent, LayerOptions, Margin, PointerButton,
    SurfaceId,
};

use crate::stack::Stack;

/// 轮询上限：没有唤醒管道时，IPC 指令与总线事件都只能靠兜底超时发现。
const TICK_MS: u32 = 400;
/// 空闲上限：总线线程已经挂了唤醒管道，没有卡片也没有动画时可以直接睡到
/// 下一次真实事件；这个值只是「唤醒机制万一失灵」时的兜底，别让空转复活。
const IDLE_WAIT_MS: u32 = 60_000;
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
    /// 各卡片的退场进度（百分数），退场动画帧靠它触发重绘。
    leave: Vec<u8>,
    /// 各卡片的悬停 / 按下进度（百分数），反馈动画靠它触发重绘。
    feedback: Vec<(u8, u8)>,
}

pub fn run() -> ExitCode {
    match main_loop() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-notify: {message}");
            ExitCode::FAILURE
        }
    }
}

fn main_loop() -> Result<(), String> {
    let mut file = load_notify();
    // 通知卡片跟着全局材质走：玻璃档与任意色调都能透出壁纸。
    let material = Material::from_config(&load_config());
    let mut tokens = Tokens::from_notify(&file.colors).with_material(&material);

    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Notify);
    app.set_wake_fd(listener.wake_fd());
    let bus = bus::Bus::spawn();
    // 总线线程投递通知时也会写唤醒管道：没有它，主循环只能按固定节拍醒来
    // 才能看见新通知，空闲时也就退化成无意义的空转。
    if let Some(fd) = bus.wake_fd() {
        app.add_wake_fd(fd);
    }

    let mut stack = Stack::default();
    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    // 画布不存在时文本引擎放在这里，保证同一时刻只有一份字体被加载。
    let mut idle_engine: Option<TextEngine> = Some(text_engine_for(&file.font));
    let mut painted: Option<Painted> = None;
    // 逐行增量上传：只常驻每行一个指纹，像素直接写进共享内存那一格的映射。
    let mut upload = FrameUpload::new();
    // 指针悬停 / 按下命中的通知 id；反馈进度按下标索引，下标由这两项换算。
    let mut hover: Option<u32> = None;
    let mut press: Option<u32> = None;
    let mut feedback =
        FeedbackSet::new(MotionSpec::from_config(&load_config().motion));
    // 上一帧排出的卡片：指针事件到达时用它命中测试，与屏幕上看到的一致。
    let mut cards: Vec<card::Card> = Vec::new();
    // 反馈进度按下标索引，因此必须记住这些下标对应哪几条通知。
    let mut card_ids: Vec<u32> = Vec::new();
    // 上一帧是否真的提交出了内容：动画节拍靠它判断有没有帧在等上屏。
    let mut committed = true;
    // 唤醒管道可用时，空闲态可以直接睡到事件到达；不可用时退回兜底节拍。
    let idle_wait = if bus.wake_fd().is_some() {
        IDLE_WAIT_MS
    } else {
        TICK_MS
    };

    loop {
        let now = Instant::now();
        let animating = feedback.sync(
            cards.len(),
            card_index(&cards, hover),
            card_index(&cards, press),
            now,
        );
        // 反馈动画跟着合成器节拍走：上一帧提交过就等它回报上屏再画下一帧，
        // 没提交出内容时退回定时器节拍，避免空转。
        let wait = wait_timeout(&stack, now, animating, idle_wait);
        let wait = match (animating, committed) {
            (true, true) => wait.min(app.frame_wait(surface, ANIM_FRAME_MS)),
            _ => wait,
        };
        let events = app.pump(wait).map_err(|error| error.to_string())?;

        let mut dirty = false;
        for request in listener.poll() {
            match request {
                ComponentRequest::Reload => {
                    let old_position = file.position.clone();
                    file = load_notify();
                    let material = Material::from_config(&load_config());
                    tokens = Tokens::from_notify(&file.colors)
                        .with_material(&material);
                    // 动效参数也跟着配置走，重载后从静止重新开始，避免旧进度残留。
                    feedback = FeedbackSet::new(MotionSpec::from_config(
                        &load_config().motion,
                    ));
                    hover = None;
                    press = None;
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
                    hover = None;
                    press = None;
                    feedback.clear();
                    dirty = true;
                }
                ComponentRequest::Quit => return Ok(()),
                ComponentRequest::Ping
                | ComponentRequest::ShowAnchored { .. }
                | ComponentRequest::Attach { .. } => {}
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
                bus::Event::Close { id } => {
                    dirty |= stack.dismiss(id, Instant::now())
                }
            }
        }

        for id in stack.take_evicted() {
            bus.closed(id, REASON_EVICTED);
        }

        for id in stack.expire_ids(Instant::now()) {
            bus.closed(id, REASON_EXPIRED);
            dirty = true;
        }

        // 退场动画播完的条目此时才真正移除，卡片列表与表面高度随之收缩。
        if stack.sweep(Instant::now()) {
            dirty = true;
        }

        for event in &events {
            match event {
                Event::Configured { id, width, height }
                    if Some(*id) == surface =>
                {
                    let engine =
                        take_engine(&mut idle_engine, &mut frame, &file);
                    frame = Some(Frame::new(*width, *height, tokens, engine));
                    dirty = true;
                }
                Event::Closed { id } if Some(*id) == surface => {
                    surface = None;
                    park_engine(&mut idle_engine, &mut frame);
                    painted = None;
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerLeave,
                } if Some(*id) == surface => {
                    hover = None;
                    press = None;
                    feedback.clear();
                    dirty = true;
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerMotion { x, y },
                } if Some(*id) == surface => {
                    let target = card::card_at(&cards, *x as f32, *y as f32);
                    if target != hover {
                        hover = target;
                        dirty = true;
                    }
                }
                Event::Input {
                    id,
                    event:
                        InputEvent::PointerButton {
                            button: PointerButton::Left,
                            pressed,
                            x,
                            y,
                        },
                } if Some(*id) == surface => {
                    let target = card::card_at(&cards, *x as f32, *y as f32);
                    if *pressed {
                        press = target;
                        dirty = true;
                    } else if let Some(dismissed) = press.take() {
                        // 在同一张卡片上按下并松开才算点击：按下后拖开再松手
                        // 不应该误关通知。
                        if target == Some(dismissed) {
                            // 点击不立刻移除，而是先播退场动画，卡片淡出滑走后才消失。
                            stack.dismiss(dismissed, Instant::now());
                            bus.closed(dismissed, REASON_CLOSED_BY_CALL);
                            hover = None;
                        }
                        dirty = true;
                    }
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
            hover = None;
            press = None;
            feedback.clear();
            cards.clear();
            card_ids.clear();
            continue;
        }

        cards = match measure(&mut frame, &mut idle_engine, &file, &stack, now)
        {
            Some(cards) => cards,
            None => continue,
        };
        // 条目集合变了，按下标索引的进度就会错位到别的卡片上，
        // 因此直接归零、并把指向已消失条目的悬停 / 按下状态清掉。
        let ids: Vec<u32> = cards.iter().map(|card| card.id).collect();
        if ids != card_ids {
            feedback.clear();
            if hover.is_some_and(|id| !ids.contains(&id)) {
                hover = None;
            }
            if press.is_some_and(|id| !ids.contains(&id)) {
                press = None;
            }
            card_ids = ids;
            dirty = true;
        }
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
            leave: cards
                .iter()
                .map(|card| (card.leave * 100.0) as u8)
                .collect(),
            feedback: (0..cards.len())
                .map(|index| {
                    let value = feedback.get(index);
                    ((value.hover * 100.0) as u8, (value.press * 100.0) as u8)
                })
                .collect(),
        };
        if !dirty && painted.as_ref() == Some(&current) {
            continue;
        }

        paint::draw(frame, &file, &cards, &feedback);
        let id = match surface {
            Some(id) => id,
            None => continue,
        };
        // 逐行比指纹：只把真正变化的行转成预乘像素，直接写进共享内存那一格。
        let (width, height) = (frame.canvas.width(), frame.canvas.height());
        if let Some(area) = upload.dirty(&frame.canvas) {
            app.commit_frame_direct(
                id,
                width,
                height,
                area.to_area(),
                |dst, stride, full| {
                    upload.paint(&frame.canvas, dst, stride, area, full);
                },
            )
            .map_err(|error| error.to_string())?;
        }
        committed = true;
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
/// 有卡片还在入场动画里、或反馈进度还没收敛时按动画帧率唤醒，动画结束后
/// 立刻回到事件阻塞，不会退化成固定帧率轮询。
fn wait_timeout(
    stack: &Stack,
    now: Instant,
    animating: bool,
    idle_wait: u32,
) -> u32 {
    if animating
        || stack.items().iter().any(|item| {
            item.leaving.is_some() || card::enter_progress(item, now) < 1.0
        })
    {
        return ANIM_FRAME_MS;
    }
    // 有卡片时按最近到期时刻醒来：既然总线与输入都能立刻唤醒主循环，
    // 就没必要再按固定节拍确认「是不是该消失了」。没有卡片时睡到兜底上限。
    let wait = stack
        .time_to_expiry(now)
        .map_or(u64::from(idle_wait), |left| left.as_millis() as u64);
    wait.clamp(u64::from(MIN_WAIT_MS), u64::from(idle_wait)) as u32
}

/// 通知 id 在卡片列表里的下标，用于按位索引反馈进度集。
fn card_index(cards: &[card::Card], id: Option<u32>) -> Option<usize> {
    let id = id?;
    cards.iter().position(|card| card.id == id)
}

/// 按通知区域当前高度创建 overlay layer。
fn create_layer(
    app: &mut App,
    file: &NotifyFile,
    height: f32,
) -> Result<SurfaceId, String> {
    let options = layer_options(file, height);
    app.create_layer(&options)
        .map_err(|error| error.to_string())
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
        assert_eq!(
            wait_timeout(&stack, Instant::now(), false, TICK_MS),
            TICK_MS
        );
    }

    #[test]
    fn idle_blocks_until_wake_when_pipe_available() {
        // 有唤醒管道时空闲态不该继续按 400ms 轮询：直接睡到兜底上限。
        let stack = Stack::default();
        assert_eq!(
            wait_timeout(&stack, Instant::now(), false, IDLE_WAIT_MS),
            IDLE_WAIT_MS
        );
    }

    #[test]
    fn expiry_wait_is_not_capped_by_tick() {
        // 卡片 10 秒后才到期，就不该按 400ms 醒来：唤醒管道会负责提前叫醒。
        let mut stack = Stack::default();
        stack.push("app", "标题", "", 10_000);
        let later = Instant::now() + Duration::from_millis(card::ENTER_MS);
        let wait = wait_timeout(&stack, later, false, IDLE_WAIT_MS);
        assert!(wait > TICK_MS, "实际：{wait}");
        assert!(wait <= IDLE_WAIT_MS, "实际：{wait}");
    }

    #[test]
    fn wait_shrinks_for_near_expiry() {
        let mut stack = Stack::default();
        stack.push("app", "标题", "", 1);
        // 刚压入的通知还在入场动画里，先按动画帧率唤醒。
        assert_eq!(
            wait_timeout(&stack, Instant::now(), false, TICK_MS),
            ANIM_FRAME_MS
        );
        // 动画结束后，唤醒间隔回落到到期时间。
        let later = Instant::now() + Duration::from_millis(card::ENTER_MS);
        assert_eq!(wait_timeout(&stack, later, false, TICK_MS), MIN_WAIT_MS);
    }

    #[test]
    fn wait_tracks_expiry_within_bounds() {
        let mut stack = Stack::default();
        stack.push("app", "标题", "", 400);
        // 入场动画结束后还剩 200 ms，唤醒间隔应贴着剩余时长。
        let later = Instant::now() + Duration::from_millis(card::ENTER_MS);
        let wait = wait_timeout(&stack, later, false, TICK_MS);
        assert!((MIN_WAIT_MS..=TICK_MS).contains(&wait));
        assert!((180..=200).contains(&wait), "实际：{wait}");
    }

    #[test]
    fn feedback_animation_keeps_frames_coming() {
        // 入场动画早已结束、也没有限期条目，此时只有反馈动画在跑，
        // 唤醒间隔必须按动画帧率，否则悬停过渡会一格一格跳。
        let stack = Stack::default();
        assert_eq!(
            wait_timeout(&stack, Instant::now(), true, TICK_MS),
            ANIM_FRAME_MS
        );
    }

    #[test]
    fn card_index_maps_id_to_position() {
        let file = yl_ui::load_notify();
        let mut text = yl_ui::text_engine_for(&file.font);
        let now = Instant::now() + Duration::from_millis(card::ENTER_MS);
        let first = crate::stack::Notification {
            id: 4,
            app: "a".into(),
            title: "一".into(),
            body: String::new(),
            created: Instant::now(),
            ttl: None,
            leaving: None,
        };
        let mut second = first.clone();
        second.id = 11;
        let cards = card::layout(&mut text, &file, &[first, second], now);
        assert_eq!(card_index(&cards, Some(4)), Some(0));
        assert_eq!(card_index(&cards, Some(11)), Some(1));
        // 未知 id 与空指针都不产生下标，反馈集于是全部归零。
        assert_eq!(card_index(&cards, Some(99)), None);
        assert_eq!(card_index(&cards, None), None);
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
        assert!(wait_timeout(&stack, later, false, TICK_MS) >= MIN_WAIT_MS);
        assert!(wait_timeout(&stack, later, false, TICK_MS) <= TICK_MS);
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
