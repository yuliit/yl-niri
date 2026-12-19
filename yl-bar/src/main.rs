//! yl-bar：Material 3 三段式顶栏。
//!
//! 数据来源全部是本地的：样式读 `generated/yl-bar.toml`，时钟读系统时区，
//! 电池读 sysfs，不依赖任何第三方库。配置热重载走 `yl-ipc`：`yld` 把
//! [`ComponentRequest::Reload`] 发到 `yl-bar.sock`，这里重读派生文件并重绘。
//!
//! 工作区列表来自 `ext-workspace-v1`：胶囊显示全部工作区、激活项填主色，
//! 点击即切换；合成器不支持该协议时中岛只剩时钟，不会留一排点不动的占位块。
//! 左岛在标题右侧列出当前工作区上的窗口，点一下即聚焦；窗口列表通过 niri
//! 控制接口读取，不 fork 进程。右岛是状态图标（网络、蓝牙、音量、输入法、
//! 快捷设置入口、应用托盘箭头）加电量：网络与蓝牙读 sysfs，音量问 `wpctl`，
//! 第三方图标由 `tray` 模块以 `org.kde.StatusNotifierWatcher` 宿主身份收来，
//! 但状态栏上只留一个折叠箭头，点开才在下方展开浮层把图标摆出来。
//!
//! 三段内容都可点击：左岛标题唤起启动器、窗口胶囊聚焦窗口、中岛胶囊切工作区、
//! 时钟唤起日历、右岛图标各做各的事——网络开 `nmtui`、蓝牙开 `bluetoothctl`、
//! 音量开音量面板、输入法切激活状态、快捷设置入口开面板、托盘箭头展开浮层，
//! 浮层里点图标交给应用自己激活、右键交它自己的菜单。
//! 在音量图标上滚轮调输出音量、右键切麦克风静音。悬停与按下走 `FeedbackSet`
//! 插值，动画收敛后立刻停帧回到阻塞。

mod clock;
mod flyout;
mod layout;
mod paint;
mod power;
mod state;
mod status;
mod tray;

use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use yl_core::audio;
use yl_core::generated::BarFile;
use yl_core::icons;
use yl_core::keymap::{self, NamedKey};
use yl_core::niri::{self, Window};
use yl_ipc::transport::{dismiss, Listener};
use yl_ipc::{Anchor, Component, ComponentRequest};
use yl_ui::{
    load_bar, load_config, text_engine, Frame, FrameUpload, MotionSpec, Tokens,
};
use yl_wayland::{
    App, Event, InputEvent, LayerOptions, PointerButton, SurfaceId,
    WorkspaceInfo,
};

use crate::flyout::Flyout;
use crate::layout::{BarLayout, Region, ISLAND_PAD};
use crate::power::Battery;
use crate::state::BarState;
use crate::status::{TrayItem, TrayKind};
use crate::tray::Tray;

/// 反馈动画期间的单帧等待上限：约 60fps，收敛后立刻回到阻塞。
const ANIM_WAIT_MS: u32 = 16;
/// 动作执行后等一小会儿再采样：`wpctl` 之类的命令改的是系统状态，
/// 立刻采样会读到旧值，画面看起来就像「点了没反应」。
const ACTION_SETTLE_MS: u64 = 12;
/// 滚轮一格调整的音量百分比。
const VOLUME_STEP: i32 = 5;
/// 单帧最长等待：系统托盘的图标随时可能变化，最多等这么久就要看一眼。
const SAMPLE_WAIT_MS: u32 = 1000;
/// 内置图标的采样间隔：`wpctl` 每次调用都是一次进程启动，不必每秒都问。
const TRAY_SAMPLE_MS: u64 = 3000;
/// 浮层贴靠时向右多探出的距离：让面板看起来「挂」在图标下方而不是悬空。
const PANEL_ANCHOR_INSET: i32 = 8;
/// 浮层与状态栏底边之间的留白。
const PANEL_ANCHOR_GAP: i32 = 2;

/// 上一次提交画面的特征，用它判断这一帧是否需要重画。
#[derive(Clone, Debug, PartialEq)]
struct Painted {
    width: u32,
    height: u32,
    clock: String,
    battery: Option<Battery>,
    windows: Vec<Window>,
    workspaces: Vec<WorkspaceInfo>,
    tray: Vec<TrayItem>,
    tray_icons: Vec<tray::Icon>,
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
    // 标准路径已被另一个状态栏实例占用：直接退出。两条栏各自建 layer 会
    // 叠在一起，点哪条都不确定，还会让「点了没反应」看起来像程序坏了。
    let listener = Listener::spawn(Component::Bar);
    if !listener.listening() {
        return Ok(());
    }
    let mut bar = load_bar();
    let mut tokens =
        Tokens::from_bar(&bar.colors, bar.bar_alpha, bar.chip_alpha);
    let spec = MotionSpec::from_config(&load_config().motion);

    let mut app = App::connect().map_err(|error| error.to_string())?;
    let mut surface = create_layer(&mut app, &bar)?;
    app.set_wake_fd(listener.wake_fd());
    // 窗口与工作区走 niri 事件流：窗口一开一关，下一帧就能看到；静止时
    // 这条通道上什么都没有，主循环照常完全阻塞。
    let windows = niri::Watcher::spawn();
    if let Some(fd) = windows.wake_fd() {
        app.add_wake_fd(fd);
    }

    let tray = Tray::spawn();
    let mut builtins = status::read(&bar.modules);
    let mut tray_sampled = Instant::now();
    let mut state = BarState::new(spec);
    // 窗口胶囊的应用图标：按 app_id 缓存，只在窗口列表变化时查一次表。
    let mut window_icons = icons::Cache::new(paint::WINDOW_ICON as u32);
    let mut frame: Option<Frame> = None;
    // 整条状态栏每帧都重画，但真正变的往往只有时钟或某个图标：走增量提交，
    // 只把变化的那几行换序并写进共享内存。
    let mut upload = FrameUpload::new();
    // 窗口胶囊的数据源：niri 事件流在内存里的投影。先拿一次性查询垫着，
    // 免得事件流连上之前第一帧闪出空的中岛；连上后事件一到就整份替换。
    let mut tracker =
        niri::Tracker::seed(niri::windows().unwrap_or_default(), None);
    // 应用托盘浮层：没展开时不存在，展开时自带一块 layer 表面与一份画布。
    let mut flyout: Option<Flyout> = None;
    // 浮层自己要不要重画。和状态栏的 `dirty` 分开：两块表面各画各的，
    // 浮层里悬停一下不该把整条状态栏跟着重画一遍。
    let mut flyout_dirty = false;
    let mut painted: Option<Painted> = None;
    // 本帧布局：命中测试与绘制共用同一份。
    let mut layout: Option<BarLayout> = None;
    let mut dirty = true;
    // 上一帧是否真的提交出了内容。动画节拍要靠它判断「有没有帧在等上屏」：
    // 画了但没变化时不该立刻再画一遍。
    let mut committed = true;

    loop {
        // 按系统时钟在秒内的毫秒偏移算剩余等待，而不是固定 1000ms：
        // 固定值会让每次唤醒都晚一点点，攒几次就整秒跳过，看起来像卡住。
        let clock_wait = clock::millis_until_tick(bar.clock_seconds);
        // 动画期间跟着合成器节拍走：上一帧真的上屏了，就等它回报帧事件再
        // 画下一帧（最长 `ANIM_WAIT_MS` 兜底）；上一帧没提交出内容时退回
        // 定时器节拍，免得白转。不在动画里就只等到下一次时钟跳变。
        let wait = match (state.is_animating(), committed) {
            (true, true) => {
                clock_wait.min(app.frame_wait(Some(surface), ANIM_WAIT_MS))
            }
            (true, false) => clock_wait.min(ANIM_WAIT_MS),
            (false, _) => clock_wait,
        };
        // 托盘图标来自别的进程，等太久就会「注册了却看不见」。
        let wait = wait.min(SAMPLE_WAIT_MS);
        // 浮层正在做反馈动画时按帧醒着，否则动画会一格一格地跳。
        let wait = match flyout.as_ref() {
            Some(open) if open.is_animating() => wait.min(ANIM_WAIT_MS),
            _ => wait,
        };
        let events = app.pump(wait).map_err(|error| error.to_string())?;

        if apply_requests(
            listener.poll(),
            &mut app,
            &mut surface,
            &mut bar,
            &mut tokens,
            &mut frame,
            &mut flyout,
            &mut state,
            &mut dirty,
        )? {
            return Ok(());
        }

        // 事件流这一轮攒下的窗口变化并进投影；重复事件与不影响胶囊的事件
        // 在这里就被滤掉，剩下的靠下面 `current` 的比较决定要不要重画。
        for event in windows.poll() {
            tracker.apply(&event);
        }

        if let Some(snapshot) = tray.poll() {
            let changed = state.set_tray_icons(snapshot.icons);
            dirty |= changed;
            // 浮层里画的就是这些图标，快照一变就得跟着重画。
            if changed {
                flyout_dirty = true;
            }
        }

        let mut closed = false;
        for event in &events {
            match event {
                Event::Configured { id, width, height } if *id == surface => {
                    frame = Some(yl_ui::reuse_frame(
                        frame.take(),
                        *width,
                        *height,
                        tokens,
                        || text_engine(&bar),
                    ));
                    layout = None;
                    painted = None;
                    upload = FrameUpload::new();
                    dirty = true;
                    // 绑定协议时合成器已经把工作区发过来了，这里顺手补一次
                    // 快照，避免重建表面后短暂显示空的中岛。
                    state.set_workspaces(app.workspaces());
                }
                Event::WorkspacesChanged { workspaces } => {
                    dirty |= state.set_workspaces(workspaces.clone());
                }
                // 浮层的表面尺寸由几何算定，configure 只是把画布建起来。
                Event::Configured { id, width, height } => {
                    if let Some(open) =
                        flyout.as_mut().filter(|open| open.surface == *id)
                    {
                        open.frame = Some(yl_ui::reuse_frame(
                            open.frame.take(),
                            *width,
                            *height,
                            tokens,
                            || text_engine(&bar),
                        ));
                        flyout_dirty = true;
                    }
                }
                Event::Closed { id } if *id == surface => closed = true,
                // 浮层被合成器关掉（比如换了输出）就当它收起，不要留个死表面。
                Event::Closed { id } => {
                    if flyout.as_ref().is_some_and(|open| open.surface == *id) {
                        flyout = None;
                        dirty |= state.set_tray_open(false);
                    }
                }
                // 浮层拿到键盘焦点：从这一刻起「焦点被拿走」才是用户操作。
                Event::FocusGained { id }
                    if flyout
                        .as_ref()
                        .is_some_and(|open| open.surface == *id) =>
                {
                    if let Some(open) = flyout.as_mut() {
                        open.focused = true;
                    }
                }
                // 用户点到别处，键盘焦点被别的窗口拿走：等价于 macOS 弹层
                // resign key window，这时收起。还没拿到焦点时的 `FocusLost`
                // 只是映射阶段的重分配噪声，不能当用户操作。
                Event::FocusLost { id }
                    if flyout
                        .as_ref()
                        .is_some_and(|open| open.surface == *id) =>
                {
                    if flyout
                        .as_mut()
                        .is_some_and(|open| std::mem::take(&mut open.focused))
                    {
                        dirty |= close_tray(&mut app, &mut flyout, &mut state);
                    }
                }
                Event::Input { id, event } if *id == surface => {
                    let effect = on_input(
                        &mut state,
                        &mut app,
                        layout.as_ref(),
                        &bar,
                        event,
                    );
                    dirty |= effect.dirty;
                    if effect.toggle_tray {
                        dirty |= toggle_tray(
                            &mut app,
                            &mut flyout,
                            &mut state,
                            &bar,
                            spec,
                            &builtins,
                            effect.anchor,
                        );
                        flyout_dirty = true;
                    }
                    if effect.close_tray {
                        dirty |= close_tray(&mut app, &mut flyout, &mut state);
                    }
                    // 动过系统状态就稍等片刻再采样，否则本帧读到的还是旧值。
                    // 采样计时器一并清零：否则这次动作要等到下一个 3 秒周期
                    // 才反映到图标上，看起来就像「点了没反应」。
                    if effect.acted {
                        std::thread::sleep(std::time::Duration::from_millis(
                            ACTION_SETTLE_MS,
                        ));
                        tray_sampled = Instant::now()
                            - Duration::from_millis(TRAY_SAMPLE_MS);
                    }
                }
                // 浮层上的 Esc 收起：macOS 的弹层同样由 Esc 关闭，而浮层
                // 独占键盘，所以这条按键确实落在它身上。
                Event::Input {
                    id,
                    event:
                        InputEvent::Key {
                            code,
                            pressed: true,
                        },
                } if flyout
                    .as_ref()
                    .is_some_and(|open| open.surface == *id)
                    && keymap::named(*code) == Some(NamedKey::Escape) =>
                {
                    dirty |= close_tray(&mut app, &mut flyout, &mut state);
                }
                Event::Input { id, event } => {
                    if let Some(open) =
                        flyout.as_mut().filter(|open| open.surface == *id)
                    {
                        flyout_dirty |= on_flyout_input(open, event, &tray);
                    }
                }
                _ => {}
            }
        }
        if closed {
            return Ok(());
        }

        // 推进一帧反馈动画；收敛后返回 false，下一轮就不再请求帧。
        let animating = state.sync(Instant::now());

        let frame = match frame.as_mut() {
            Some(frame) => frame,
            None => continue,
        };
        if tray_sampled.elapsed() >= Duration::from_millis(TRAY_SAMPLE_MS) {
            builtins = status::read(&bar.modules);
            tray_sampled = Instant::now();
            tray.refresh();
        }
        let tray_items = tray_row(&builtins);
        // 唤醒后再读时间：读到的是即将显示的那一秒，而不是等待之前的那一秒。
        let now = clock::local_now();
        let current = Painted {
            width: frame.canvas.width(),
            height: frame.canvas.height(),
            clock: now.format(bar.clock_seconds),
            battery: power::read(),
            windows: tracker.windows(),
            workspaces: state.workspaces.clone(),
            tray: tray_items,
            tray_icons: state.tray_icons.clone(),
        };
        let flyout_animating =
            flyout.as_ref().is_some_and(Flyout::is_animating);
        if !dirty
            && !animating
            && !flyout_dirty
            && !flyout_animating
            && painted.as_ref() == Some(&current)
        {
            continue;
        }

        state.clock = current.clock.clone();
        state.battery = current.battery;
        if state.set_windows(current.windows.clone()) {
            let app_ids: Vec<String> = state
                .windows
                .iter()
                .map(|window| window.app_id.clone())
                .collect();
            state.set_window_icons(window_icons.images(&app_ids));
        }
        state.set_tray(current.tray.clone());
        layout = Some(paint::draw(frame, &bar, &state));
        // 增量提交自己就能算出精确的变化区域，比按「只变了时钟」去猜脏区更准：
        // 时钟跳字时提交的宽度正好是那几位数字。
        let area = upload.update(&frame.canvas);
        committed = area.is_some();
        if let Some(area) = area {
            app.commit_frame_incremental(
                surface,
                upload.pixels(),
                current.width,
                current.height,
                area.to_area(),
            )
            .map_err(|error| error.to_string())?;
        }

        // 浮层单独一块表面，各画各的：状态栏重画不代表浮层要重画，反过来
        // 也一样，共用一张画布只会互相带着闪。
        if let Some(open) = flyout.as_mut() {
            flyout_dirty |= open.sync(Instant::now());
            if flyout_dirty {
                if let Some(mut layer) = open.frame.take() {
                    paint::draw_flyout(
                        &mut layer,
                        &bar,
                        open,
                        &state.tray_icons,
                    );
                    let pixels = layer.to_argb8888();
                    let (width, height) =
                        (layer.canvas.width(), layer.canvas.height());
                    app.commit_frame_damaged(
                        open.surface,
                        &pixels,
                        width,
                        height,
                        None,
                    )
                    .map_err(|error| error.to_string())?;
                    open.frame = Some(layer);
                    flyout_dirty = false;
                }
            }
        } else {
            flyout_dirty = false;
        }
        painted = Some(current);
        dirty = false;
    }
}

/// 一次指针操作的结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Effect {
    /// 需要重绘状态栏。
    dirty: bool,
    /// 动过系统状态：主循环会稍等片刻再采样，避免读到命令还没生效的旧值。
    acted: bool,
    /// 要展开 / 收起应用托盘浮层。
    toggle_tray: bool,
    /// 要收起应用托盘浮层：点开别的浮层时不该让它继续挂着。
    close_tray: bool,
    /// 展开浮层时要贴靠的位置。
    anchor: Option<Anchor>,
}

/// 指针事件：悬停高亮、按下反馈、松开触发动作、滚轮调音量。
fn on_input(
    state: &mut BarState,
    app: &mut App,
    layout: Option<&BarLayout>,
    bar: &BarFile,
    event: &InputEvent,
) -> Effect {
    let region_at = |x: f64, y: f64| {
        layout.and_then(|layout| {
            layout::hit(layout, ISLAND_PAD, x as f32, y as f32)
        })
    };
    match event {
        InputEvent::PointerMotion { x, y } => {
            let region = region_at(*x, *y);
            Effect {
                dirty: state.set_hover(region),
                ..Effect::default()
            }
        }
        InputEvent::PointerEnter { .. } => Effect::default(),
        InputEvent::PointerLeave => {
            let hover = state.set_hover(None);
            let press = state.set_press(None);
            Effect {
                dirty: hover | press,
                ..Effect::default()
            }
        }
        InputEvent::PointerButton {
            button,
            pressed,
            x,
            y,
        } => match button {
            PointerButton::Right => {
                // 右键不留按下反馈：它的动作在松开时直接执行。
                if *pressed {
                    return Effect::default();
                }
                let region = region_at(*x, *y);
                Effect {
                    acted: secondary(region, state),
                    ..Effect::default()
                }
            }
            PointerButton::Left => {
                let region = region_at(*x, *y);
                eprintln!(
                    "[yl-bar][trace] 左键{}：{region:?}，坐标 {x},{y}",
                    if *pressed { "按下" } else { "松开" }
                );
                if *pressed {
                    return Effect {
                        dirty: state.set_press(region),
                        ..Effect::default()
                    };
                }
                let pressed_region = state.press.take();
                // 只有「按下与松开都在同一区域」才算一次点击，
                // 拖出去再松开是取消，和原生控件的行为一致。
                let effect = match (pressed_region, region) {
                    (Some(pressed), Some(released)) if pressed == released => {
                        let anchor = match layout {
                            Some(layout) => panel_anchor(released, layout, bar),
                            None => None,
                        };
                        activate(released, state, app, anchor)
                    }
                    _ => Effect::default(),
                };
                Effect {
                    dirty: pressed_region.is_some() || effect.dirty,
                    ..effect
                }
            }
            _ => Effect::default(),
        },
        InputEvent::PointerAxis { value } => scroll_volume(state, *value),
        _ => Effect::default(),
    }
}

/// 滚轮落在音量图标上时直接加减音量。
///
/// 滚轮事件不带坐标，所以用悬停区域判断指针停在哪一格；其余区域滚轮无效，
/// 不抢别的手势。麦克风的音量在音量面板里调：状态栏上只有一个图标，滚轮
/// 改输出音量才是符合直觉的那个。
fn scroll_volume(state: &BarState, value: f64) -> Effect {
    let Some(Region::Tray(index)) = state.hover else {
        return Effect::default();
    };
    let Some(item) = state.tray.get(index) else {
        return Effect::default();
    };
    if value == 0.0 || item.kind != TrayKind::Audio {
        return Effect::default();
    }
    let delta = match value > 0.0 {
        true => VOLUME_STEP,
        false => -VOLUME_STEP,
    };
    Effect {
        dirty: true,
        acted: audio::adjust(audio::SINK, delta),
        ..Effect::default()
    }
}

/// 点击动作：窗口聚焦、工作区切换、图标按种类动作，其余唤起面板视图。
fn activate(
    region: Region,
    state: &BarState,
    app: &mut App,
    anchor: Option<Anchor>,
) -> Effect {
    match region {
        Region::Window(index) => {
            let acted = match state.windows.get(index) {
                Some(window) => {
                    let _ = yl_core::niri::focus_window(window.id);
                    true
                }
                None => false,
            };
            return Effect {
                acted,
                ..Effect::default()
            };
        }
        Region::WindowClose(index) => {
            let acted = match state.windows.get(index) {
                Some(window) => yl_core::niri::close_window(window.id).is_ok(),
                None => false,
            };
            return Effect {
                acted,
                ..Effect::default()
            };
        }
        Region::Workspace(index) => {
            switch_workspace(state, app, index);
            // 切工作区不弹面板，但开着的浮层该顺手收起来。
            return Effect {
                close_tray: true,
                ..Effect::default()
            };
        }
        Region::Tray(index) => {
            if let Some(item) = state.tray.get(index) {
                match item.kind {
                    // 折叠箭头只管浮层：展开时再点一下就是收起。
                    TrayKind::TrayMore => {
                        return Effect {
                            toggle_tray: true,
                            anchor,
                            ..Effect::default()
                        };
                    }
                    // 音量图标点开音量面板：输出与麦克风都在那里调。
                    TrayKind::Audio | TrayKind::Tray => {}
                    TrayKind::Ime => {
                        return Effect {
                            acted: status::toggle_ime(),
                            close_tray: true,
                            ..Effect::default()
                        };
                    }
                    // 网络图标点开网络面板：先看清网卡与地址，改配置再从那里走。
                    TrayKind::Network | TrayKind::NetworkWired => {}
                    TrayKind::Bluetooth => {
                        return Effect {
                            acted: open_tool("bluetoothctl"),
                            close_tray: true,
                            ..Effect::default()
                        };
                    }
                }
            }
        }
        _ => {}
    }
    let view = match region {
        // 左上角标题是开始菜单入口：整块网格从标题下面掉出来，
        // 居中的启动器仍然由 Dock 里的图标呼出，两个入口各管一件事。
        Region::Title => "start",
        Region::Clock => "calendar",
        Region::Tray(index) => {
            match state.tray.get(index).map(|item| item.kind) {
                Some(TrayKind::Audio) => "audio",
                Some(TrayKind::Network | TrayKind::NetworkWired) => "network",
                _ => "quick",
            }
        }
        _ => "quick",
    };
    open_panel(view, anchor);
    Effect {
        close_tray: true,
        ..Effect::default()
    }
}

/// 面板贴靠点：右缘对齐被点图标，顶缘落在状态栏下方。
///
/// 托盘图标、时钟、电量这三类「从状态栏里点出来」的入口右缘对齐被点的
/// 图标，点哪个就从哪个下面掉出来；左上角的标题没有左邻居，右缘对齐会
/// 把开始菜单推到屏幕中间，所以它改成左缘对齐、贴着标题下面弹出。
///
/// 状态栏表面本身左右各让出了 `margin_side`，因此屏幕宽度要把它补回来，
/// 否则面板会整体偏左一个边距的量。
fn panel_anchor(
    region: Region,
    layout: &BarLayout,
    bar: &BarFile,
) -> Option<Anchor> {
    let margin_side = bar.margin_side as i32;
    let screen = layout.surface.w.round() as i32 + margin_side * 2;
    let top = bar.margin_top as i32 + bar.height as i32 + PANEL_ANCHOR_GAP;
    // 开始菜单：左缘对齐标题，从标题下面整块掉出来。
    if region == Region::Title {
        let left = layout.title.x.round() as i32 + margin_side;
        return Some(Anchor {
            right: (screen - left).max(0),
            top,
            screen,
            left: true,
        });
    }
    let target = match region {
        Region::Tray(index) => *layout.icons.get(index)?,
        Region::Clock => layout.clock,
        Region::Battery => layout.battery,
        _ => return None,
    };
    // 图标右缘在屏幕坐标系下的位置，再减去面板探出的那一截。
    let icon_right = target.right().round() as i32 + margin_side;
    Some(Anchor {
        right: (screen - icon_right - PANEL_ANCHOR_INSET).max(0),
        top,
        screen,
        left: false,
    })
}

/// 右键动作：窗口胶囊关窗，音量图标切麦克风静音。
///
/// 左键点胶囊是「切到该窗口」，右键才是「关掉它」，与任务栏的通用语义
/// 一致。这条路径也是没有标题栏时的兜底：客户端不画 CSD（比如只认 CSD 的
/// 终端被要求无装饰）时，状态栏仍然能把窗口关掉，不用记快捷键。
///
/// 返回是否动过系统状态。
fn secondary(region: Option<Region>, state: &BarState) -> bool {
    match region {
        Some(Region::Window(index) | Region::WindowClose(index)) => {
            state.windows.get(index).is_some_and(|window| {
                yl_core::niri::close_window(window.id).is_ok()
            })
        }
        Some(Region::Tray(index)) => {
            state.tray.get(index).is_some_and(|item| {
                item.kind == TrayKind::Audio
                    && audio::toggle_mute(audio::SOURCE)
            })
        }
        _ => false,
    }
}

/// 真正要摆进浮层的托盘图标下标。
///
/// 输入法自带的那一项没有图标，画出来就是个空方框；右岛已经有自己的输入法
/// 图标，浮层里再来一格纯属重复，所以跳过它——跳过的位置不占格子。
fn app_indices(icons: &[tray::Icon], builtins: &[TrayItem]) -> Vec<usize> {
    let has_ime = builtins.iter().any(|item| item.kind == TrayKind::Ime);
    icons
        .iter()
        .enumerate()
        .filter(|(_, icon)| {
            !(has_ime && icon.pixmap.is_none() && icon.is_input_method())
        })
        .map(|(index, _)| index)
        .collect()
}

/// 右岛这一排图标：托盘箭头打头，内置图标按模块顺序跟在后面。
///
/// 第三方图标不占状态栏：右岛只放一个折叠箭头，点开才看得到图标。箭头
/// 常驻不隐藏——它是这个浮层的固定入口，不该因为此刻还没有应用注册就让
/// 入口凭空消失。它排在最左一格（最靠中岛的那端），之后才是输入法、
/// 音量、网络、蓝牙，电量固定在整排最右。
fn tray_row(builtins: &[TrayItem]) -> Vec<TrayItem> {
    let mut items = Vec::with_capacity(builtins.len() + 1);
    items.push(TrayItem {
        kind: TrayKind::TrayMore,
        active: true,
        level: 0,
        muted: false,
    });
    items.extend_from_slice(builtins);
    items
}

/// 展开 / 收起应用托盘浮层；返回状态栏是否需要重画（箭头朝向变了）。
fn toggle_tray(
    app: &mut App,
    slot: &mut Option<Flyout>,
    state: &mut BarState,
    bar: &BarFile,
    spec: MotionSpec,
    builtins: &[TrayItem],
    anchor: Option<Anchor>,
) -> bool {
    if let Some(open) = slot.take() {
        app.destroy_surface(open.surface);
        return state.set_tray_open(false);
    }
    // 没有可贴靠的图标（比如状态栏还没布局出来）就不展开：
    // 弹出个不知道在哪的浮层，比不弹更让人困惑。
    let Some(anchor) = anchor else {
        return false;
    };
    // 没有图标也照常展开：里面会画一句「暂无托盘应用」，比点不动更明确。
    let icons = app_indices(&state.tray_icons, builtins);
    let top = flyout::margin_top(bar.margin_top, bar.height);
    match flyout::open(app, top, anchor.right, icons, spec) {
        Ok(open) => {
            *slot = Some(open);
            // 面板可能正开着（比如刚从开始菜单点出来）：两块浮层都独占
            // 键盘，留着它会让新弹出的托盘浮层拿不到焦点。单向发一条
            // Hide 请它收起，发不出去就算了。
            dismiss(Component::Panel);
            state.set_tray_open(true)
        }
        Err(error) => {
            eprintln!("[yl-bar] 展开应用托盘浮层失败：{error}");
            false
        }
    }
}

/// 收起应用托盘浮层；本来就没展开时什么都不做。
fn close_tray(
    app: &mut App,
    slot: &mut Option<Flyout>,
    state: &mut BarState,
) -> bool {
    let Some(open) = slot.take() else {
        return false;
    };
    app.destroy_surface(open.surface);
    state.set_tray_open(false)
}

/// 浮层上的指针事件：悬停高亮、按下反馈、松开把图标交给应用。
///
/// 返回浮层是否需要重画。浮层的状态和状态栏是两套：这里不动 `BarState`，
/// 点完图标也不收起浮层——Win11 里点托盘图标是唤起应用，浮层留着，
/// 用户接着点下一个更顺手。
fn on_flyout_input(open: &mut Flyout, event: &InputEvent, tray: &Tray) -> bool {
    match event {
        InputEvent::PointerMotion { x, y } => {
            let cell = flyout::hit(&open.cells, *x as f32, *y as f32);
            open.on_motion(cell)
        }
        InputEvent::PointerLeave => open.on_leave(),
        InputEvent::PointerButton {
            button,
            pressed,
            x,
            y,
        } => {
            let cell = flyout::hit(&open.cells, *x as f32, *y as f32);
            match (button, pressed) {
                (PointerButton::Left, true) => open.set_press(cell),
                (PointerButton::Left, false) => {
                    let pressed_cell = open.press.take();
                    let cleared = pressed_cell.is_some();
                    // 和状态栏一致：按下与松开在同一格才算点击。
                    match (pressed_cell, cell) {
                        (Some(pressed), Some(released))
                            if pressed == released =>
                        {
                            if let Some(index) = open.visible.get(released) {
                                tray.activate(*index, false);
                            }
                            true
                        }
                        _ => cleared,
                    }
                }
                // 右键在松开时交给应用自己的菜单，和状态栏上的右键一致。
                (PointerButton::Right, false) => {
                    if let Some(index) =
                        cell.and_then(|cell| open.visible.get(cell))
                    {
                        tray.activate(*index, true);
                    }
                    false
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// 拉起面板视图；带锚点时贴着被点的图标弹出。
fn open_panel(view: &str, anchor: Option<Anchor>) {
    // 入口这一侧也留痕：面板日志里没有「收到指令」时，要靠它判断点击到底
    // 有没有走到这里，还是卡在了 spawn / IPC 之间。
    eprintln!("[yl-bar][trace] 点击入口 → {view}，锚点={anchor:?}");
    let Some(binary) = sibling("yl") else {
        eprintln!("[yl-bar] 未找到 yl 命令，无法唤起 {view}");
        return;
    };
    // 锚点走命令行透传：`yl panel` 会把它包进 IPC 指令，常驻的
    // `yl-panel` 直接按坐标贴边；没常驻时同一份参数也交给新进程。
    let mut args: Vec<String> = vec![String::from("panel"), view.to_string()];
    if let Some(anchor) = anchor {
        args.extend([
            String::from("--right"),
            anchor.right.to_string(),
            String::from("--top"),
            anchor.top.to_string(),
            String::from("--screen"),
            anchor.screen.to_string(),
        ]);
        // 左缘对齐的入口（开始菜单）要带上这个开关，否则面板会按右缘对齐。
        if anchor.left {
            args.push(String::from("--left"));
        }
    }
    let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
    // 拉起后立刻放手：面板自己建表面、抓键盘，状态栏不等待它退出。
    spawn_quiet(&binary, &borrowed, view);
}

/// 在终端里打开一个命令行工具（`nmtui`、`bluetoothctl` 之类）。
///
/// 返回是否动过系统状态：拉起窗口本身不改系统状态，所以是 `false`。
///
/// 工具没装时不能什么都不做——点下去毫无反应，用户只会以为状态栏坏了。
/// 这时退回快捷设置面板，至少给一个看得见的响应。
fn open_tool(program: &str) -> bool {
    if !in_path(program) {
        eprintln!("[yl-bar] 未安装 {program}，改开快捷设置面板");
        open_panel("quick", None);
        return false;
    }
    let Some(binary) = sibling("yl") else {
        eprintln!("[yl-bar] 未找到 yl 命令，无法打开 {program}");
        return false;
    };
    spawn_quiet(&binary, &["term", program], program);
    false
}

/// `program` 是否能在 `PATH` 里找到可执行文件。
fn in_path(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(program).is_file())
}

/// 拉起一个子进程并放开标准流，失败只打日志。
///
/// 成功时把子进程交给独立线程 wait：不回收的话，子进程退出后会在进程表里
/// 留一个 `<defunct>`，攒多了会占满 PID 表。
fn spawn_quiet(binary: &std::path::Path, args: &[&str], label: &str) {
    let spawned = Command::new(binary)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn();
    match spawned {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(error) => eprintln!("[yl-bar] 唤起 {label} 失败：{error}"),
    }
}

/// 切换到第 `index` 个工作区。
///
/// 合成器不允许激活的工作区（例如 pinned）点了也不该发请求，直接忽略。
fn switch_workspace(state: &BarState, app: &mut App, index: usize) {
    let Some(workspace) = state.workspaces.get(index) else {
        return;
    };
    if !workspace.can_activate {
        return;
    }
    if let Err(error) = app.activate_workspace(workspace.serial) {
        eprintln!("[yl-bar] 切换工作区失败：{error}");
    }
}

/// 查找与当前可执行文件同目录的兄弟二进制。
fn sibling(name: &str) -> Option<std::path::PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let path = dir.join(name);
    path.is_file().then_some(path)
}

/// 按状态栏配置创建顶栏 layer。
fn create_layer(app: &mut App, bar: &BarFile) -> Result<SurfaceId, String> {
    let options = LayerOptions::top_bar(
        bar.height,
        bar.margin_top as i32,
        bar.margin_side as i32,
    );
    app.create_layer(&options)
        .map_err(|error| error.to_string())
}

/// 处理 IPC 指令；返回 `true` 表示收到退出指令。
fn apply_requests(
    requests: Vec<ComponentRequest>,
    app: &mut App,
    surface: &mut SurfaceId,
    bar: &mut BarFile,
    tokens: &mut Tokens,
    frame: &mut Option<Frame>,
    flyout: &mut Option<Flyout>,
    state: &mut BarState,
    dirty: &mut bool,
) -> Result<bool, String> {
    for request in requests {
        match request {
            ComponentRequest::Reload => {
                match reload(app, surface, bar, tokens, frame) {
                    Ok(()) => {
                        // 令牌（配色、透明度）变了必须重画，否则要等到
                        // 下一次时钟跳变才生效。
                        *dirty = true;
                        eprintln!("[yl-bar] 配置已重载")
                    }
                    Err(error) => eprintln!("[yl-bar] 重载失败：{error}"),
                };
            }
            ComponentRequest::Quit => return Ok(true),
            // 别的组件要弹层时顺手收起托盘浮层：两块浮层都独占键盘，
            // 叠在一起时后弹出的那个反而可能拿不到焦点。
            ComponentRequest::Hide => {
                *dirty |= close_tray(app, flyout, state);
            }
            ComponentRequest::Ping
            | ComponentRequest::Show { .. }
            | ComponentRequest::ShowAnchored { .. } => {}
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

    // 尺寸变了只需重建 layer；画布会由下一次 configure 按新尺寸重建，
    // 文本引擎与令牌保留，避免重新解析字体。
    if resized {
        app.destroy_surface(*surface);
        *surface = create_layer(app, bar)?;
    }

    if let Some(frame) = frame.as_mut() {
        frame.restyle(*tokens, &bar.font);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    fn icon(title: &str, pixmap: Option<tray::Pixmap>) -> tray::Icon {
        tray::Icon {
            title: title.to_string(),
            pixmap,
        }
    }

    fn pixmap() -> tray::Pixmap {
        tray::Pixmap {
            width: 1,
            height: 1,
            rgba: vec![0, 0, 0, 255],
        }
    }

    fn item(kind: TrayKind) -> TrayItem {
        TrayItem {
            kind,
            active: true,
            level: 0,
            muted: false,
        }
    }

    #[test]
    fn input_method_without_pixmap_is_skipped() {
        let icons = vec![
            icon("Telegram", Some(pixmap())),
            icon("Fcitx", None),
            icon("Slack", Some(pixmap())),
        ];
        let builtins = vec![item(TrayKind::Ime)];
        // 跳过的是中间那一项，但留下来的下标仍是原始快照里的位置：
        // 点击时拿它去激活，换过一遍下标就会点错应用。
        assert_eq!(app_indices(&icons, &builtins), vec![0, 2]);
    }

    #[test]
    fn input_method_with_pixmap_is_kept() {
        let icons = vec![icon("Fcitx", Some(pixmap()))];
        let builtins = vec![item(TrayKind::Ime)];
        assert_eq!(app_indices(&icons, &builtins), vec![0]);
    }

    #[test]
    fn tray_arrow_leads_the_row() {
        let builtins = vec![
            item(TrayKind::Ime),
            item(TrayKind::Audio),
            item(TrayKind::Network),
        ];
        let row = tray_row(&builtins);
        assert_eq!(row.len(), 4);
        assert_eq!(row[0].kind, TrayKind::TrayMore);
        // 内置图标一个不动地跟在后面：右岛从左到右就是托盘、输入法、
        // 音量、网络，与用户读图的顺序一致。
        assert_eq!(
            row[1..].iter().map(|item| item.kind).collect::<Vec<_>>(),
            vec![TrayKind::Ime, TrayKind::Audio, TrayKind::Network]
        );
        // 一个内置图标都没有时箭头仍然在，入口不会凭空消失。
        assert_eq!(tray_row(&[]).len(), 1);
    }

    #[test]
    fn no_builtin_ime_keeps_every_icon() {
        let icons = vec![icon("Fcitx", None), icon("Telegram", None)];
        // 状态栏没有自己的输入法图标时，那个空方框是唯一的入口，不能跳。
        let builtins = vec![item(TrayKind::Audio)];
        assert_eq!(app_indices(&icons, &builtins), vec![0, 1]);
    }
}
