//! yl-panel：启动器 / 日历 / 快捷设置 / 剪贴板 / 音量 / 网络。
//!
//! 同一个二进制提供六个视图，用 `yl panel <view>` 或快捷键通过
//! [`ComponentRequest::Show`] 切换。六个视图共享同一套浮层行为：居中浮出、
//! 独占键盘、关闭时销毁表面，因此常驻内存只有一份应用索引与一份字体。
//!
//! 样式读 `generated/yl-bar.toml`（面板与状态栏共用同一套 Material 3 令牌），
//! 重载走 `yl-ipc` 的 [`ComponentRequest::Reload`]；剪贴板历史由 `yld` 采集，
//! 面板只通过 IPC 取一份快照。

mod desktop;
mod fuzzy;
mod layout;
mod net;
mod paint;
mod quick;
mod view;

use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use yl_core::audio;
use yl_core::generated::BarFile;
use yl_core::keymap::{self, NamedKey};
use yl_ipc::transport::Listener;
use yl_ipc::{Anchor, Component, ComponentRequest, Request, Response};
use yl_ui::{
    load_bar, text_engine_for, FeedbackSet, Frame, FrameUpload, MotionSpec,
    Shape, TextEngine, Tokens, ValueSet,
};
use yl_wayland::{
    App, Event, InputEvent, Keyboard, LayerOptions, PointerButton, SurfaceId,
};

use crate::desktop::AppEntry;
use crate::paint::Click;
use crate::quick::{Action, Quick};
use crate::view::{AudioState, NetEdit, NetStage, Panel, View, WifiEdit, START_COLS};

/// 可见时的唤醒间隔：键盘事件会主动唤醒，这个值只用来兜底。
const TICK_VISIBLE_MS: u32 = 200;
/// 隐藏时的唤醒间隔：只需要及时收到 IPC 指令。
const TICK_HIDDEN_MS: u32 = 500;
/// 入场动画期间的唤醒间隔，约 60 fps；动画一停立刻回到事件阻塞。
const TICK_ANIM_MS: u32 = 16;
/// 一次最多向 `yld` 取多少条剪贴板历史。
const CLIPBOARD_LIMIT: usize = 200;
/// 磁贴动作结果在说明行上停留的时长。
const NOTICE_MS: u64 = 2500;
/// 搜索框光标的半周期：亮 500ms、灭 500ms，和常见编辑器一致。
const CARET_BLINK_MS: u128 = 500;
/// 音量视图里滚轮一格调整的百分比。
const AUDIO_STEP: i32 = 5;
/// 列表视图里滚轮一格滚动的行数。
///
/// 一格只走一行太磨蹭：启动器动辄几十项，滚到底要转很多圈；两行正好能看清
/// 中间的应用，又不会一下甩到列表尽头。
const WHEEL_ROWS: f64 = 2.0;
/// 滚轮一格在 Wayland 里的原始值。
///
/// libinput 把鼠标滚轮一格归一化成 15.0，触控板则给出连续的小数值；按这个
/// 刻度换算成行数，两种设备的手感才能一致。
const AXIS_NOTCH: f64 = 15.0;
/// 单次滚轮事件最多换算成几行。
///
/// 触控板快速划一下的原始值可以到几十，不设上限的话一滑就到底，正是原来
/// 「滚一下直接到底」的原因。
const MAX_WHEEL_ROWS: f64 = 4.0;
/// 指针离开纯鼠标浮层后，等多久再收起。
///
/// 给一小段宽限：鼠标只是路过或抖动一下不该把浮层关掉，真要移动光标去
/// 别的窗口时，这点延迟也远小于人的操作间隔，看不出滞后。
const LEAVE_HIDE_MS: u64 = 400;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-panel: {message}");
            ExitCode::FAILURE
        }
    }
}

/// 面板的运行状态。
struct PanelApp {
    bar: BarFile,
    tokens: Tokens,
    entries: Vec<AppEntry>,
    panel: Panel,
    quick: Quick,
    visible: bool,
    /// Shift 是否按下，用来决定字母大小写。
    shift: bool,
    /// 最近一次呼出的时刻，用来驱动光标闪烁相位。
    shown_at: Instant,
    /// 指针当前悬停的结果行，`None` 表示不在任何行上。
    hover_row: Option<usize>,
    /// 指针当前悬停的快捷磁贴。
    hover_tile: Option<usize>,
    /// 指针按下时落在的结果行，松手清空。
    press_row: Option<usize>,
    /// 指针按下时落在的快捷磁贴，松手清空。
    press_tile: Option<usize>,
    /// 结果行的悬停 / 按下进度，让高亮平滑过渡而不是瞬间变色。
    rows: FeedbackSet,
    /// 快捷磁贴的悬停 / 按下进度。
    tiles: FeedbackSet,
    /// 快捷磁贴的启用进度，按磁贴下标索引；0 是描边卡片，1 是主色实心。
    tile_active: ValueSet,
    /// 磁贴启用目标的暂存缓冲，避免每帧分配。
    tile_targets: Vec<f32>,
    /// 磁贴动作的结果，短暂显示在快捷视图的说明行上。
    notice: Option<(String, Instant)>,
    /// 指针离开浮层后延迟收起的截止时刻；回到浮层上会被撤销。
    leave_deadline: Option<Instant>,
    /// 浮层贴靠点；`None` 表示交给合成器居中。
    anchor: Option<Anchor>,
    /// 正在后台执行的 WiFi 连接；`None` 表示没有连接在跑。
    wifi_task: Option<WifiTask>,
    /// 正在后台扫描热点；`None` 表示没有扫描在跑。
    wifi_scan: Option<WifiScan>,
}

/// 一次后台执行的 WiFi 连接。
///
/// `nmcli device wifi connect` 要等关联和 DHCP，实测常要好几秒。同步跑会把
/// 整个面板冻住，用户连「正在连接」都看不到；放到独立线程里跑，主循环每轮
/// 顺手看一眼结果，面板照常响应输入。
struct WifiTask {
    ssid: String,
    /// 从密码表单发起的连接：失败时把原因写回表单，而不是说明行。
    from_form: bool,
    result: std::sync::mpsc::Receiver<Result<(), String>>,
}

/// 一次后台热点扫描。
///
/// `nmcli ... --rescan yes` 要等网卡把每个信道扫过一遍，实测几秒。同步跑会把
/// 面板冻住，用户点进无线网卡后看不到任何反馈；放到线程里跑，列表先显示
/// 「正在扫描」，扫完了再换成热点。
struct WifiScan {
    iface: usize,
    device: String,
    result: std::sync::mpsc::Receiver<Vec<net::Wifi>>,
}

impl PanelApp {
    fn new(bar: BarFile) -> Self {
        let tokens = Tokens::from_bar(
            &bar.colors,
            paint::PANEL_ALPHA,
            paint::PANEL_CHIP_ALPHA,
        );
        let today = local_today();
        let entries = load_entries();
        let mut panel = Panel::new(today);
        panel.refilter(&entries);
        let motion = MotionSpec::from_config(&yl_ui::load_config().motion);
        Self {
            bar,
            tokens,
            entries,
            panel,
            quick: Quick::default(),
            visible: false,
            shift: false,
            shown_at: Instant::now(),
            hover_row: None,
            hover_tile: None,
            press_row: None,
            press_tile: None,
            rows: FeedbackSet::new(motion),
            tiles: FeedbackSet::new(motion),
            tile_active: ValueSet::new(motion),
            tile_targets: Vec::new(),
            notice: None,
            leave_deadline: None,
            anchor: None,
            wifi_task: None,
            wifi_scan: None,
        }
    }

    /// 重新读取派生配置与应用索引。
    fn reload(&mut self) {
        self.bar = load_bar();
        self.tokens = Tokens::from_bar(
            &self.bar.colors,
            paint::PANEL_ALPHA,
            paint::PANEL_CHIP_ALPHA,
        );
        self.entries = load_entries();
        self.panel.refilter(&self.entries);
        // 应用目录变了，开始菜单的固定区与结果都要按新索引重算：
        // 固定区存的是 `entries` 的下标，不重算会指向错的应用。
        self.panel.refilter_start(&self.entries);
        self.panel.repin(&self.entries);
    }

    /// 打开某个视图。
    fn show(&mut self, view: View) {
        self.panel.show(view);
        match view {
            View::Launcher => {
                // 每次呼出都从空查询开始，避免上次的输入残留
                self.panel.launcher.clear();
                // 顺手重扫一遍应用目录：面板是常驻进程，装完新应用（比如
                // `yl render` 刚写下的套件条目）不重启也能立刻搜到。
                self.entries = load_entries();
                self.panel.refilter(&self.entries);
            }
            View::Clipboard => {
                self.panel.clipboard.clear();
                self.refresh_clipboard();
            }
            View::Start => {
                // 开始菜单每次呼出都回到「已固定」首页：上次留下的查询与
                // 电源菜单都不该带回来，它是个总览入口，不是搜索框。
                self.panel.start.clear();
                self.entries = load_entries();
                self.panel.refilter(&self.entries);
                self.panel.refilter_start(&self.entries);
                self.panel.repin(&self.entries);
            }
            _ => {}
        }
        if view == View::Audio {
            self.refresh_audio();
        }
        if view == View::Network {
            // 每次呼出都从网卡列表开始，不把上次没填完的表单带回来。
            self.panel.net_home();
            self.panel.wifi.clear();
            self.refresh_network();
        }
        if view == View::Quick {
            self.refresh_status();
            // 收起期间状态可能被别处改过，重新呼出时磁贴直接显示真实状态。
            self.reset_tile_active();
        }
        self.visible = true;
        self.shown_at = Instant::now();
        // 呼出瞬间光标先亮着，让人一眼看出搜索框可输入。
        self.panel.caret_on = true;
        // 上次收起前的动作结果不该带回来，每次呼出都从说明状态开始。
        self.notice = None;
        self.leave_deadline = None;
        self.hover_row = None;
        self.hover_tile = None;
        self.press_row = None;
        self.press_tile = None;
        self.rows.clear();
        self.tiles.clear();
    }

    /// 收起面板：直接隐藏表面，窗口的淡入淡出交给 niri 自己的动画。
    fn hide(&mut self) {
        self.visible = false;
        self.hover_row = None;
        self.hover_tile = None;
        self.press_row = None;
        self.press_tile = None;
        self.rows.clear();
        self.tiles.clear();
        self.notice = None;
        self.leave_deadline = None;
    }

    /// 指针离开浮层：清掉悬停，并给纯鼠标视图安排一次延迟收起。
    ///
    /// 为什么需要这条：`FocusLost` 只在浮层已经拿到键盘焦点时才会来，
    /// 而刚呼出的浮层还没被点过，用户直接去点别的窗口就不会有焦点变化。
    /// 指针离开能覆盖这种「没点过就走」的情况，二者合起来才是完整的
    /// 「点到别处就收起」。
    fn on_leave(&mut self) -> bool {
        let dirty =
            self.hover_row.take().is_some() | self.hover_tile.take().is_some();
        if keyboard_for(&self.panel) == Keyboard::OnDemand {
            self.leave_deadline =
                Some(Instant::now() + Duration::from_millis(LEAVE_HIDE_MS));
        }
        dirty
    }

    /// 延迟收起到点：返回是否因此标脏。
    fn expire_leave_hide(&mut self, now: Instant) -> bool {
        match self.leave_deadline {
            Some(deadline) if now >= deadline => {
                self.leave_deadline = None;
                self.hide();
                true
            }
            _ => false,
        }
    }

    /// 按时间翻转搜索框光标，返回是否发生了变化。
    ///
    /// 面板可见时本来就每 [`TICK_VISIBLE_MS`] 醒一次，这里只借这次唤醒算相位，
    /// 不额外增加唤醒次数。
    fn sync_caret(&mut self, now: Instant) -> bool {
        let lit = (now.duration_since(self.shown_at).as_millis()
            / CARET_BLINK_MS)
            % 2
            == 0;
        if self.panel.caret_on == lit {
            return false;
        }
        self.panel.caret_on = lit;
        true
    }

    /// 当前视图可悬停的结果行数，与绘制层的行数保持一致。
    fn row_count(&self) -> usize {
        match self.panel.view {
            View::Launcher => {
                layout::result_rows(self.panel.hits.len(), self.panel.launcher.scroll)
                    .len()
            }
            View::Clipboard => layout::result_rows(
                self.panel.clipboard.hits.len(),
                self.panel.clipboard.offset as f32,
            )
            .len(),
            // 音量视图的两行滑块也吃悬停反馈，行数固定为 2。
            View::Audio => layout::audio_rows().len(),
            // 电源菜单是普通列表行，悬停与按下反馈走行槽位而不是磁贴槽位。
            View::Quick if self.panel.power_menu => layout::power_rows().len(),
            // 壁纸菜单同样是列表行，一行一种内置风格。
            View::Quick if self.panel.wall_menu => {
                layout::wall_rows(layout::wall_row_count()).len()
            }
            // 开始菜单展开电源菜单时是普通列表行，悬停走行槽位。
            View::Start if self.panel.start.power_menu => {
                layout::start_power_rows().len()
            }
            // 搜索状态是结果行；未搜索时网格走磁贴槽位，这里没有行。
            View::Start if self.panel.start.searching() => layout::start_rows(
                self.panel.start.hits.len(),
                self.panel.start.scroll,
            )
            .len(),
            View::Network => match self.panel.net_stage() {
                NetStage::Address => NetEdit::FIELDS,
                NetStage::Password => 1,
                NetStage::Wifi => {
                    layout::wifi_rows(self.panel.wifi.len()).len()
                }
                NetStage::Interfaces => {
                    layout::net_rows(self.panel.net.interfaces.len()).len()
                }
            },
            _ => 0,
        }
    }

    /// 指针移动到 `(x, y)`：更新悬停目标，返回是否变化。
    fn on_move(&mut self, x: f32, y: f32) -> bool {
        // 指针回到浮层上，撤销刚才安排的延迟收起。
        let resumed = self.leave_deadline.take().is_some();
        let shape =
            Shape::from_bar(self.bar.island_radius, self.bar.chip_radius);
        let (row, tile) = match paint::hit_test(&self.panel, shape, x, y) {
            Click::Row(index)
            | Click::Power(index)
            | Click::Wall(index)
            | Click::StartRow(index)
            | Click::StartPowerRow(index) => (Some(index), None),
            Click::Tile(index) | Click::StartTile(index) => (None, Some(index)),
            _ => (None, None),
        };
        if row == self.hover_row && tile == self.hover_tile {
            return resumed;
        }
        self.hover_row = row;
        self.hover_tile = tile;
        true
    }

    /// 指针按下：记录按下的目标，供松手时清除。
    fn on_press(&mut self, button: PointerButton, x: f32, y: f32) {
        if button != PointerButton::Left {
            return;
        }
        let shape =
            Shape::from_bar(self.bar.island_radius, self.bar.chip_radius);
        match paint::hit_test(&self.panel, shape, x, y) {
            Click::Row(index)
            | Click::Power(index)
            | Click::Wall(index)
            | Click::StartRow(index)
            | Click::StartPowerRow(index) => {
                self.press_row = Some(index);
                self.press_tile = None;
            }
            Click::Tile(index) | Click::StartTile(index) => {
                self.press_tile = Some(index);
                self.press_row = None;
            }
            _ => {
                self.press_row = None;
                self.press_tile = None;
            }
        }
    }

    /// 指针松手：清掉按下状态。
    fn on_release(&mut self) -> bool {
        self.press_row.take().is_some() | self.press_tile.take().is_some()
    }

    /// 把悬停 / 按下目标推给两个进度集，返回是否还有过渡在跑。
    fn sync_feedback(&mut self, now: Instant) -> bool {
        let rows = self.rows.sync(
            self.row_count(),
            self.hover_row,
            self.press_row,
            now,
        );
        let tiles = self.tiles.sync(
            self.tile_count(),
            self.hover_tile,
            self.press_tile,
            now,
        );
        // 磁贴的启用进度跟着开关状态走，点一下是滑过去而不是直接换色。
        let mut targets = std::mem::take(&mut self.tile_targets);
        targets.clear();
        for tile in self.quick.tiles() {
            targets.push(if tile.active { 1.0 } else { 0.0 });
        }
        self.tile_targets = targets;
        let active = self.tile_active.sync(&self.tile_targets, now);
        rows || tiles || active
    }

    /// 让磁贴的启用进度立刻落到当前状态。
    ///
    /// 面板收起期间状态可能被别处改过（快捷键、命令行），再呼出时若沿用旧进度
    /// 就会看到磁贴「自己滑一下」，属于纯粹的视觉噪音。
    fn reset_tile_active(&mut self) {
        let mut targets = std::mem::take(&mut self.tile_targets);
        targets.clear();
        for tile in self.quick.tiles() {
            targets.push(if tile.active { 1.0 } else { 0.0 });
        }
        self.tile_targets = targets;
        self.tile_active.clear();
        self.tile_active.sync(&self.tile_targets, Instant::now());
        self.tile_active.settle();
    }

    /// 当前视图的快捷磁贴数量，只有快捷设置视图有。
    fn tile_count(&self) -> usize {
        match self.panel.view {
            // 电源菜单展开时磁贴已经不画了，槽位也要跟着清零，否则
            // 悬停进度会停在上一帧的位置，退回磁贴时闪一下。
            View::Quick if !self.panel.power_menu && !self.panel.wall_menu => {
                layout::tiles().len()
            }
            // 开始菜单的网格单元与磁贴共用一套悬停 / 按下反馈。
            View::Start
                if !self.panel.start.searching()
                    && !self.panel.start.power_menu =>
            {
                layout::start_tiles(
                    self.panel.pinned.len(),
                    self.panel.start.page,
                )
                .len()
            }
            _ => 0,
        }
    }

    /// 从 `yld` 拉一次状态快照。
    fn refresh_status(&mut self) {
        match yl_ipc::transport::send_request(&Request::Status) {
            Ok(Response::Status(status)) => {
                self.quick = Quick::from_status(&status)
            }
            Ok(_) => {}
            Err(error) => eprintln!("[yl-panel] 读取守护状态失败：{error}"),
        }
    }

    /// 读一次输出与麦克风的音量状态。
    fn refresh_audio(&mut self) {
        self.panel.audio = AudioState {
            sink: audio::read(audio::SINK),
            source: audio::read(audio::SOURCE),
        };
    }

    /// 读一次网卡与地址快照。
    ///
    /// 只在打开网络视图时取一次：地址会随 DHCP 续租变，面板不该拿着旧快照。
    fn refresh_network(&mut self) {
        self.panel.net = net::read();
    }

    /// 改音量：按行号取设备，改完立刻回读并写说明行。
    ///
    /// 说明行是唯一的用户可见反馈：终端日志用户看不到，滑块自己动一下又
    /// 容易被当成「没生效」。
    fn set_audio(&mut self, row: usize, percent: Option<u8>, delta: i32) {
        let target = AudioState::target(row);
        let label = AudioState::label(row);
        let ok = match percent {
            Some(value) => audio::set(target, value),
            None => audio::adjust(target, delta),
        };
        self.refresh_audio();
        let device = self.panel.audio.device(row);
        let message = match (ok, device.available) {
            (false, _) => format!("{label}：没有可用的音频服务"),
            (true, _) if device.muted => format!("{label}：已静音"),
            (true, _) => format!("{label}：{}%", device.percent),
        };
        self.set_notice(message);
    }

    /// 切换某一行设备的静音。
    fn toggle_audio_mute(&mut self, row: usize) {
        let target = AudioState::target(row);
        let label = AudioState::label(row);
        let ok = audio::toggle_mute(target);
        self.refresh_audio();
        let device = self.panel.audio.device(row);
        let message = match (ok, device.muted) {
            (false, _) => format!("{label}：没有可用的音频服务"),
            (true, true) => format!("{label}：已静音"),
            (true, false) => format!("{label}：已取消静音"),
        };
        self.set_notice(message);
    }

    /// 滚轮：悬停在某一行就调那一行，否则调输出音量。
    fn scroll_audio(&mut self, value: f64) -> bool {
        if self.panel.view != View::Audio || value == 0.0 {
            return false;
        }
        let row = self.hover_row.unwrap_or(0);
        let delta = match value > 0.0 {
            true => AUDIO_STEP,
            false => -AUDIO_STEP,
        };
        self.set_audio(row, None, delta);
        true
    }

    /// 滚轮：音量视图调音量，列表视图滚列表。
    ///
    /// 列表类视图原来完全不吃滚轮，鼠标悬停滚两圈毫无反应，只能靠方向键或
    /// 拖滚动条——但滚动条只有 4px，拖起来几乎抓不住。这里把滚轮接到滚动
    /// 偏移上，和方向键是同一条路径。
    fn on_axis(&mut self, value: f64) -> bool {
        if value == 0.0 {
            return false;
        }
        // 原始值先换算成「行」：一格滚轮在 libinput 里是 15.0，触控板则给出
        // 连续的小数值，统一换算后两种设备的手感才对得上。启动器用浮点行数
        // 直接喂给滚动偏移，触控板能停在两行之间；整数列表取整后至少要挪
        // 一行，免得细碎事件看起来像「滚了没反应」。
        let rows = (value / AXIS_NOTCH * WHEEL_ROWS).clamp(-MAX_WHEEL_ROWS, MAX_WHEEL_ROWS);
        let whole = match rows {
            r if r.abs() < 0.5 => match r > 0.0 {
                true => 1,
                false => -1,
            },
            r => r.round() as i32,
        };
        match self.panel.view {
            View::Audio => self.scroll_audio(value),
            View::Launcher => {
                let total = self.panel.hits.len();
                self.panel.launcher.scroll(rows as f32, total);
                true
            }
            // 开始菜单：网格按行滚（一页三行），搜索结果按行滚，两者都用
            // 浮点偏移，滚一格只挪一行多一点，能看到中间的应用。
            View::Start if self.panel.start.power_menu => false,
            View::Start if self.panel.start.searching() => {
                let total = self.panel.start.hits.len();
                self.panel.start.scroll_results(rows as f32, total);
                true
            }
            View::Start => {
                let total = self.panel.pinned.len();
                self.panel.start.scroll_grid(rows as f32, total);
                true
            }
            View::Clipboard => {
                self.panel.clipboard.scroll(whole);
                true
            }
            // 热点列表的滚轮接到选中项上，与方向键共用 `wifi_follow`。
            View::Network if self.panel.net_stage() == NetStage::Wifi => {
                let total = self.panel.wifi.len();
                if total == 0 {
                    return false;
                }
                let next = match whole > 0 {
                    true => (self.panel.wifi_selected + whole as usize)
                        .min(total - 1),
                    false => self
                        .panel
                        .wifi_selected
                        .saturating_sub((-whole) as usize),
                };
                self.panel.wifi_selected = next;
                self.panel.wifi_follow(next);
                true
            }
            _ => false,
        }
    }

    /// 从 `yld` 拉一次剪贴板历史快照。
    fn refresh_clipboard(&mut self) {
        let request = Request::ClipboardHistory {
            limit: CLIPBOARD_LIMIT,
        };
        match yl_ipc::transport::send_request(&request) {
            Ok(Response::Clipboard { entries }) => {
                self.panel.clipboard.set_entries(entries)
            }
            Ok(Response::Error { message }) => {
                self.panel.clipboard.fail(message)
            }
            Ok(_) => {}
            Err(error) => {
                self.panel.clipboard.fail(error.to_string());
                eprintln!("[yl-panel] 读取剪贴板历史失败：{error}");
            }
        }
    }

    /// 把选中的剪贴板条目重新放回系统剪贴板。
    fn paste_clipboard(&mut self) {
        let Some(index) = self.panel.clipboard.selected_entry() else {
            return;
        };
        // 先取一行预览再发请求：成功后说明行能显示具体放了什么回去。
        let label: String = self
            .panel
            .clipboard
            .selected_text()
            .map(|text| {
                text.lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(24)
                    .collect()
            })
            .unwrap_or_default();
        match yl_ipc::transport::send_request(&Request::PasteClipboard {
            index,
        }) {
            Ok(Response::Ok { .. }) => {
                self.set_notice(match label.is_empty() {
                    true => String::from("已放回剪贴板"),
                    false => format!("已放回剪贴板：{label}"),
                })
            }
            Ok(Response::Error { message }) => {
                eprintln!("[yl-panel] 粘贴失败：{message}");
                self.panel.clipboard.fail(message);
            }
            Ok(_) => {}
            Err(error) => {
                eprintln!("[yl-panel] 粘贴失败：{error}");
                self.panel.clipboard.fail(error.to_string());
            }
        }
        self.hide();
    }

    /// 处理一次按键，返回 `true` 表示需要重绘。
    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        if keymap::is_shift(code) {
            self.shift = pressed;
            return false;
        }
        if !pressed {
            return false;
        }
        if let Some(ch) = keymap::text(code, self.shift) {
            // 启动器与剪贴板接受文本输入，日历与快捷设置不吃按键
            if keymap::is_ctrl(code) {
                return false;
            }
            match self.panel.view {
                View::Launcher => {
                    self.panel.launcher.push_char(ch);
                    self.panel.refilter(&self.entries);
                    true
                }
                View::Clipboard => {
                    self.panel.clipboard.push_char(ch);
                    true
                }
                // 开始菜单一打字就从网格切到结果列表，清空再回到网格。
                View::Start => {
                    self.panel.start.push_char(ch);
                    self.panel.refilter_start(&self.entries);
                    true
                }
                // 网络表单只收数字与点，字母键直接吞掉，不污染地址。
                View::Network if self.panel.wifi_edit.is_some() => self
                    .panel
                    .wifi_edit
                    .as_mut()
                    .is_some_and(|edit| edit.push(ch)),
                View::Network if self.panel.net_edit.is_some() => {
                    let eaten = self
                        .panel
                        .net_edit
                        .as_mut()
                        .is_some_and(|edit| edit.push(ch));
                    eaten
                }
                _ => false,
            }
        } else {
            match keymap::named(code) {
                Some(NamedKey::Escape) => {
                    // 电源菜单也是一层：Esc 先退回磁贴，而不是把面板关掉。
                    if self.panel.power_menu {
                        self.panel.power_menu = false;
                        self.hover_row = None;
                        self.press_row = None;
                        self.hover_tile = None;
                        self.press_tile = None;
                        self.rows.clear();
                        self.tiles.clear();
                        return true;
                    }
                    if self.panel.wall_menu {
                        self.panel.wall_menu = false;
                        self.hover_row = None;
                        self.press_row = None;
                        self.hover_tile = None;
                        self.press_tile = None;
                        self.rows.clear();
                        self.tiles.clear();
                        return true;
                    }
                    // 开始菜单也是分层的：先收电源菜单，再清搜索词回到网格，
                    // 都退完了才关面板。
                    if self.panel.view == View::Start
                        && self.panel.start.power_menu
                    {
                        self.panel.start.power_menu = false;
                        self.hover_row = None;
                        self.press_row = None;
                        self.rows.clear();
                        return true;
                    }
                    if self.panel.view == View::Start
                        && self.panel.start.searching()
                    {
                        self.panel.start.clear();
                        self.panel.refilter_start(&self.entries);
                        self.hover_row = None;
                        self.press_row = None;
                        self.rows.clear();
                        return true;
                    }
                    // 网络视图是分层的：先退出最内层的表单，再退热点列表，
                    // 最后才关掉整个面板。逐层退回才符合「Esc = 上一页」。
                    if self.panel.wifi_edit.is_some() {
                        self.panel.wifi_edit = None;
                        return true;
                    }
                    if self.panel.net_edit.is_some() {
                        self.panel.net_edit = None;
                        return true;
                    }
                    if self.panel.wifi_iface.is_some() {
                        self.panel.net_home();
                        return true;
                    }
                    self.hide();
                    true
                }
                Some(NamedKey::Enter) => {
                    // 开始菜单展开电源菜单时，回车执行当前行；否则回车打开
                    // 选中项（网格里是固定应用，搜索时是第一条结果）。
                    if self.panel.view == View::Start
                        && self.panel.start.power_menu
                    {
                        self.perform_power(self.hover_row.unwrap_or(0));
                        return true;
                    }
                    if self.panel.view == View::Quick && self.panel.power_menu {
                        self.perform_power(self.hover_row.unwrap_or(0));
                        return true;
                    }
                    if self.panel.view == View::Quick && self.panel.wall_menu {
                        self.perform_wall(self.hover_row.unwrap_or(0));
                        return true;
                    }
                    if self.panel.view == View::Network {
                        match self.panel.net_stage() {
                            NetStage::Address => apply_net_edit(self),
                            NetStage::Password => apply_wifi_edit(self),
                            NetStage::Wifi => connect_selected_wifi(self),
                            NetStage::Interfaces => self.activate(),
                        }
                        return true;
                    }
                    if self.panel.view == View::Audio {
                        let row = self.hover_row.unwrap_or(0);
                        self.toggle_audio_mute(row);
                    } else {
                        self.activate();
                    }
                    true
                }
                Some(NamedKey::Backspace)
                    if self.panel.view == View::Launcher =>
                {
                    self.panel.launcher.backspace();
                    self.panel.refilter(&self.entries);
                    true
                }
                Some(NamedKey::Backspace)
                    if self.panel.view == View::Clipboard =>
                {
                    self.panel.clipboard.backspace();
                    true
                }
                Some(NamedKey::Backspace) if self.panel.view == View::Start => {
                    self.panel.start.backspace();
                    self.panel.refilter_start(&self.entries);
                    true
                }
                Some(NamedKey::Backspace)
                    if self.panel.view == View::Network
                        && self.panel.wifi_edit.is_some() =>
                {
                    self.panel
                        .wifi_edit
                        .as_mut()
                        .is_some_and(|edit| edit.backspace())
                }
                Some(NamedKey::Backspace)
                    if self.panel.view == View::Network
                        && self.panel.net_edit.is_some() =>
                {
                    self.panel
                        .net_edit
                        .as_mut()
                        .is_some_and(|edit| edit.backspace())
                }
                Some(NamedKey::Down)
                    if self.panel.view == View::Network
                        && self.panel.net_stage() == NetStage::Wifi =>
                {
                    self.panel.wifi_move(true);
                    true
                }
                Some(NamedKey::Up)
                    if self.panel.view == View::Network
                        && self.panel.net_stage() == NetStage::Wifi =>
                {
                    self.panel.wifi_move(false);
                    true
                }
                Some(NamedKey::Down)
                    if self.panel.view == View::Network
                        && self.panel.net_edit.is_some() =>
                {
                    if let Some(edit) = self.panel.net_edit.as_mut() {
                        edit.shift_field(true);
                    }
                    true
                }
                Some(NamedKey::Up)
                    if self.panel.view == View::Network
                        && self.panel.net_edit.is_some() =>
                {
                    if let Some(edit) = self.panel.net_edit.as_mut() {
                        edit.shift_field(false);
                    }
                    true
                }
                Some(NamedKey::Down) if self.panel.view == View::Launcher => {
                    let total = self.panel.hits.len();
                    self.panel.launcher.move_down(total);
                    true
                }
                Some(NamedKey::Down) if self.panel.view == View::Clipboard => {
                    self.panel.clipboard.move_down();
                    true
                }
                Some(NamedKey::Up) if self.panel.view == View::Launcher => {
                    let total = self.panel.hits.len();
                    self.panel.launcher.move_up(total);
                    true
                }
                Some(NamedKey::Up) if self.panel.view == View::Clipboard => {
                    self.panel.clipboard.move_up();
                    true
                }
                // 开始菜单：搜索时上下挪结果行，网格里四方向移动选中格；
                // 电源菜单与左右键在网格里才有意义，其余情况直接吞掉。
                Some(NamedKey::Down) if self.panel.view == View::Start => {
                    match (self.panel.start.searching(), self.panel.start.power_menu) {
                        (true, false) => {
                            let total = self.panel.start.hits.len();
                            self.panel.start.move_down(total);
                        }
                        (false, false) => {
                            let total = self.panel.pinned.len();
                            self.panel.start.grid_move(0, 1, total);
                        }
                        _ => {}
                    }
                    true
                }
                Some(NamedKey::Up) if self.panel.view == View::Start => {
                    match (self.panel.start.searching(), self.panel.start.power_menu) {
                        (true, false) => {
                            let total = self.panel.start.hits.len();
                            self.panel.start.move_up(total);
                        }
                        (false, false) => {
                            let total = self.panel.pinned.len();
                            self.panel.start.grid_move(0, -1, total);
                        }
                        _ => {}
                    }
                    true
                }
                Some(NamedKey::Left) if self.panel.view == View::Start => {
                    if !self.panel.start.searching()
                        && !self.panel.start.power_menu
                    {
                        let total = self.panel.pinned.len();
                        self.panel.start.grid_move(-1, 0, total);
                    }
                    true
                }
                Some(NamedKey::Right) if self.panel.view == View::Start => {
                    if !self.panel.start.searching()
                        && !self.panel.start.power_menu
                    {
                        let total = self.panel.pinned.len();
                        self.panel.start.grid_move(1, 0, total);
                    }
                    true
                }
                Some(NamedKey::Left) if self.panel.view == View::Audio => {
                    let row = self.hover_row.unwrap_or(0);
                    self.set_audio(row, None, -AUDIO_STEP);
                    true
                }
                Some(NamedKey::Right) if self.panel.view == View::Audio => {
                    let row = self.hover_row.unwrap_or(0);
                    self.set_audio(row, None, AUDIO_STEP);
                    true
                }
                Some(NamedKey::Left) if self.panel.view == View::Calendar => {
                    self.panel.shift_month(false);
                    true
                }
                Some(NamedKey::Right) if self.panel.view == View::Calendar => {
                    self.panel.shift_month(true);
                    true
                }
                // 密码表单只有一个输入框，Tab 无处可去：直接吞掉，
                // 免得打到一半一个 Tab 就把密码连带视图一起丢掉。
                Some(NamedKey::Tab)
                    if self.panel.view == View::Network
                        && self.panel.wifi_edit.is_some() =>
                {
                    false
                }
                // 表单里的 Tab 是「下一个字段」：光标在表单中移动比切视图更常用。
                Some(NamedKey::Tab)
                    if self.panel.view == View::Network
                        && self.panel.net_edit.is_some() =>
                {
                    if let Some(edit) = self.panel.net_edit.as_mut() {
                        edit.field = (edit.field + 1) % NetEdit::FIELDS;
                    }
                    true
                }
                // 开始菜单是独立组件，Tab 不该把它切成启动器：两者的排布
                // 与贴靠位置都不同，切过去会留下一个贴着左缘的启动器。
                Some(NamedKey::Tab) if self.panel.view == View::Start => true,
                Some(NamedKey::Tab) => {
                    self.panel.cycle();
                    match self.panel.view {
                        View::Clipboard => {
                            self.panel.clipboard.clear();
                            self.refresh_clipboard();
                        }
                        View::Audio => self.refresh_audio(),
                        View::Quick => {
                            self.refresh_status();
                            self.reset_tile_active();
                        }
                        View::Network => self.refresh_network(),
                        _ => {}
                    }
                    true
                }
                _ => false,
            }
        }
    }

    /// 执行当前视图的确认动作并关闭面板。
    fn activate(&mut self) {
        match self.panel.view {
            View::Launcher => {
                let Some(index) = self.panel.selected_entry() else {
                    return;
                };
                let entry = &self.entries[index];
                launch(entry);
                self.hide();
            }
            View::Clipboard => self.paste_clipboard(),
            // 开始菜单回车 = 打开选中项：网格里是固定应用，搜索时是第一条
            // 结果。两者都落在 `entries` 上，取法由 `start_entry` 决定。
            View::Start => {
                let Some(index) = self.panel.start_entry() else {
                    return;
                };
                launch(&self.entries[index]);
                self.hide();
            }
            // 网络视图的「确认」：无线网卡先展开热点列表，有线网卡直接
            // 进改地址表单——无线要先选连哪个网，没有热点就没地址可改。
            View::Network => {
                let index = self.hover_row.unwrap_or(0);
                let wireless = self
                    .panel
                    .net
                    .interfaces
                    .get(index)
                    .is_some_and(|iface| iface.wireless);
                match wireless {
                    true => begin_wifi(self, index),
                    false => begin_net_edit(self, index),
                }
            }
            _ => {}
        }
    }

    /// 处理一次指针点击。
    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button != PointerButton::Left {
            return false;
        }
        match paint::hit_test(
            &self.panel,
            Shape::from_bar(self.bar.island_radius, self.bar.chip_radius),
            x as f32,
            y as f32,
        ) {
            Click::Row(position) => {
                // 命中返回的是可见行号，选中项存的是完整结果集下标：
                // 加上窗口起点才不会点第 3 行却打开第 3 条。
                match self.panel.view {
                    View::Launcher => {
                        let total = self.panel.hits.len();
                        let index = (self.panel.launcher.offset() + position)
                            .min(total.saturating_sub(1));
                        self.panel.launcher.selected = index;
                        self.activate();
                    }
                    View::Clipboard => {
                        let total = self.panel.clipboard.hits.len();
                        let index = (self.panel.clipboard.offset + position)
                            .min(total.saturating_sub(1));
                        self.panel.clipboard.selected = index;
                        self.activate();
                    }
                    // 音量视图的行没有「选中」概念：点在哪里，音量就是多少。
                    View::Audio => {
                        let track = layout::audio_track(position);
                        let ratio =
                            ((x as f32 - track.x) / track.w).clamp(0.0, 1.0);
                        let percent = (ratio * 100.0).round() as u8;
                        self.set_audio(position, Some(percent), 0);
                    }
                    // 点某块网卡 = 无线展开热点、有线进改地址表单；表单里
                    // 点行 = 挪光标；热点列表里点行 = 选中并尝试连接。
                    View::Network => match self.panel.net_stage() {
                        NetStage::Address => {
                            if let Some(edit) = self.panel.net_edit.as_mut() {
                                edit.field = position.min(NetEdit::FIELDS - 1);
                            }
                        }
                        NetStage::Password => {}
                        NetStage::Wifi => {
                            self.panel.wifi_selected = position
                                .min(self.panel.wifi.len().saturating_sub(1));
                            self.panel.wifi_follow(self.panel.wifi_selected);
                            connect_selected_wifi(self);
                        }
                        NetStage::Interfaces => {
                            let wireless = self
                                .panel
                                .net
                                .interfaces
                                .get(position)
                                .is_some_and(|iface| iface.wireless);
                            match wireless {
                                true => begin_wifi(self, position),
                                false => begin_net_edit(self, position),
                            }
                        }
                    },
                    _ => {}
                }
                true
            }
            Click::Mute(index) => {
                if self.panel.view == View::Audio {
                    self.toggle_audio_mute(index);
                }
                true
            }
            Click::PrevMonth => {
                self.panel.shift_month(false);
                true
            }
            Click::NextMonth => {
                self.panel.shift_month(true);
                true
            }
            Click::Tile(index) => {
                if let Some(tile) = self.quick.tiles().get(index) {
                    let action = tile.action;
                    self.perform(action);
                }
                true
            }
            Click::Power(index) => {
                self.perform_power(index);
                true
            }
            Click::Wall(index) => {
                self.perform_wall(index);
                true
            }
            // 网格里的可见格号：先算它属于第几页第几列，再换成固定区下标。
            Click::StartTile(position) => {
                if self.panel.view == View::Start
                    && !self.panel.start.searching()
                    && !self.panel.start.power_menu
                {
                    let first_row = self.panel.start.page.floor() as usize;
                    let index =
                        first_row * START_COLS as usize + position;
                    if let Some(entry) = self.panel.pinned.get(index).copied() {
                        launch(&self.entries[entry]);
                        self.hide();
                    }
                }
                true
            }
            Click::StartRow(position) => {
                if self.panel.view == View::Start
                    && self.panel.start.searching()
                {
                    let total = self.panel.start.hits.len();
                    let index = (self.panel.start.offset() + position)
                        .min(total.saturating_sub(1));
                    self.panel.start.selected = index;
                    self.activate();
                }
                true
            }
            Click::StartPower => {
                if self.panel.view == View::Start {
                    self.panel.start.power_menu = !self.panel.start.power_menu;
                    self.hover_row = None;
                    self.press_row = None;
                    self.hover_tile = None;
                    self.press_tile = None;
                    self.rows.clear();
                    self.tiles.clear();
                }
                true
            }
            Click::StartPowerRow(index) => {
                if self.panel.view == View::Start {
                    self.perform_power(index);
                }
                true
            }
            Click::Blank => false,
        }
    }

    /// 起一个后台线程去扫热点，列表先画成「正在扫描」。
    fn start_wifi_scan(&mut self, iface: usize, device: String) {
        let (sender, result) = std::sync::mpsc::channel();
        let worker = device.clone();
        std::thread::spawn(move || {
            let wifi = net::scan_wifi(&worker);
            let _ = sender.send(wifi);
        });
        self.panel.wifi_scan_start(iface);
        self.wifi_scan = Some(WifiScan {
            iface,
            device,
            result,
        });
    }

    /// 收后台扫描的结果；返回是否处理了结果（用来标脏重绘）。
    fn poll_wifi_scan(&mut self) -> bool {
        let wifi = match self.wifi_scan.as_ref() {
            None => return false,
            Some(scan) => match scan.result.try_recv() {
                Ok(wifi) => wifi,
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Vec::new(),
            },
        };
        let Some(scan) = self.wifi_scan.take() else {
            return false;
        };
        // 扫描期间用户可能已经退出这一层或换了网卡，过期结果直接丢掉。
        if !self.panel.wifi_scan_done(scan.iface, wifi) {
            return false;
        }
        let count = self.panel.wifi.len();
        self.panel.wifi_note = match count {
            0 => Some(format!("{} 没有扫描到热点", scan.device)),
            _ => None,
        };
        self.set_notice(match count {
            0 => format!("{}：没有扫描到热点", scan.device),
            _ => format!("{}：扫描到 {count} 个热点", scan.device),
        });
        true
    }

    /// 起一个后台线程去连 WiFi，面板照常转。
    ///
    /// `nmcli` 的连接耗时主要花在等 DHCP，几秒内面板要是被冻住，用户会以为
    /// 按键没生效，又按一次 Enter，于是连发两遍。放到线程里跑，主循环只轮询
    /// 结果，期间还能响应 Esc 与继续输入。
    fn start_wifi_connect(
        &mut self,
        device: String,
        ssid: String,
        password: Option<String>,
        from_form: bool,
    ) {
        let (sender, result) = std::sync::mpsc::channel();
        let worker_ssid = ssid.clone();
        std::thread::spawn(move || {
            let outcome =
                net::connect_wifi(&device, &worker_ssid, password.as_deref());
            // 主循环可能已经退出，发送失败不算错误。
            let _ = sender.send(outcome);
        });
        self.set_notice(format!("正在连接 {ssid}…"));
        self.wifi_task = Some(WifiTask {
            ssid,
            from_form,
            result,
        });
    }

    /// 收后台连接的结果；返回是否处理了结果（用来标脏重绘）。
    ///
    /// 连接成功后回网卡列表并重读快照：用户要看到的不只是「连上了」，而是
    /// 这块网卡现在拿到的地址，否则还得自己再开一次面板确认。
    fn poll_wifi(&mut self) -> bool {
        let outcome = match self.wifi_task.as_ref() {
            None => return false,
            Some(task) => match task.result.try_recv() {
                Ok(outcome) => outcome,
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Err(String::from("连接进程意外退出"))
                }
            },
        };
        let Some(task) = self.wifi_task.take() else {
            return false;
        };
        match outcome {
            Ok(()) => {
                // 用户可能已经切去别的视图，只在还停在网络页时才退回列表。
                if self.panel.view == View::Network {
                    self.panel.net_home();
                }
                self.refresh_network();
                self.set_notice(format!("已连接到 {}", task.ssid));
            }
            Err(error) => {
                let message = format!("连接 {} 失败：{error}", task.ssid);
                // 从密码表单发起的失败留在表单里：多半只错了一个字符，
                // 让用户就地改一位再试，比关掉重来省事。
                match task.from_form {
                    true => match self.panel.wifi_edit.as_mut() {
                        Some(edit) => edit.error = Some(error),
                        None => self.set_notice(message),
                    },
                    false => self.set_notice(message),
                }
            }
        }
        true
    }

    /// 记下一条动作结果，供快捷视图的说明行显示。
    fn set_notice(&mut self, message: String) {
        eprintln!("[yl-panel] {message}");
        self.notice = Some((message, Instant::now()));
    }

    /// 到点清掉过期说明；返回是否真的清掉了（用来标脏重绘）。
    fn expire_notice(&mut self, now: Instant) -> bool {
        let expired = match &self.notice {
            Some((_, at)) => {
                now.duration_since(*at).as_millis() >= NOTICE_MS as u128
            }
            None => false,
        };
        if expired {
            self.notice = None;
        }
        expired
    }

    /// 当前要显示的说明文本。
    fn notice_text(&self, now: Instant) -> Option<&str> {
        self.notice
            .as_ref()
            .filter(|(_, at)| {
                now.duration_since(*at).as_millis() < NOTICE_MS as u128
            })
            .map(|(text, _)| text.as_str())
    }

    /// 把磁贴动作翻译成发给 `yld` 的请求。
    fn perform(&mut self, action: Action) {
        let request = match action {
            Action::ToggleNight => Request::SetNight {
                enabled: !self.quick.night,
            },
            // 壁纸磁贴不直接切下一张：先摊开九种内置风格让用户点名要哪张，
            // 「下一张」永远轮不到想要的那张。
            Action::WallpaperMenu => {
                self.panel.wall_menu = true;
                self.hover_row = None;
                self.press_row = None;
                self.hover_tile = None;
                self.press_tile = None;
                self.rows.clear();
                self.tiles.clear();
                // 上一块磁贴的动作结果与壁纸菜单无关，别让它占着说明行。
                self.notice = None;
                return;
            }
            Action::ToggleTheme => Request::ToggleTheme,
            // 电源菜单不发给守护：它只是把磁贴换成三行动作，真正的系统
            // 操作在用户选中某一行时才发生。
            Action::PowerMenu => {
                self.panel.power_menu = true;
                self.hover_row = None;
                self.press_row = None;
                self.hover_tile = None;
                self.press_tile = None;
                self.rows.clear();
                self.tiles.clear();
                // 上一块磁贴的动作结果与电源菜单无关，别让它占着说明行。
                self.notice = None;
                return;
            }
            Action::RefreshStatus => {
                self.refresh_status();
                return;
            }
            // 「剪贴板」磁贴直接切到历史视图：只刷新条数用户看不出来，
            // 而历史视图本身会向守护重新拉一遍内容。
            Action::RefreshClipboard => {
                self.show(View::Clipboard);
                return;
            }
        };
        // 结果同时写进说明行：终端日志用户看不到，磁贴下方的反馈才是
        // 「这一下到底做了什么」的唯一来源。
        match yl_ipc::transport::send_request(&request) {
            Ok(Response::Ok { message }) => self.set_notice(message),
            Ok(Response::Error { message }) => {
                self.set_notice(format!("失败：{message}"))
            }
            Ok(_) => {}
            Err(error) => self.set_notice(format!("守护进程不可达：{error}")),
        }
        // 状态类请求回读一次，避免磁贴显示与守护实际状态脱节
        if matches!(action, Action::ToggleNight | Action::ToggleTheme) {
            self.refresh_status();
        }
    }

    /// 执行壁纸菜单里的一行：切到该内置风格。
    ///
    /// 点名风格发给守护进程，而不是走「下一张」：菜单上点的是哪一张，
    /// 落到屏幕上的就必须是哪一张。切完立刻退回磁贴，菜单只是选择入口。
    fn perform_wall(&mut self, index: usize) {
        let Some(style) = yl_core::wallgen::Style::ALL.get(index) else {
            return;
        };
        let style = *style;
        let request = Request::SetBuiltinWallpaper {
            style: style.name().to_string(),
        };
        match yl_ipc::transport::send_request(&request) {
            Ok(Response::Ok { message }) => self.set_notice(message),
            Ok(Response::Error { message }) => {
                self.set_notice(format!("失败：{message}"))
            }
            Ok(_) => {}
            Err(error) => self.set_notice(format!("守护进程不可达：{error}")),
        }
        // 状态类请求回读一次，磁贴上的壁纸名要跟着变。
        self.refresh_status();
        self.panel.wall_menu = false;
        self.hover_row = None;
        self.press_row = None;
        self.rows.clear();
    }

    /// 执行电源菜单里的一行：锁屏、重启、关机。
    ///
    /// 三个动作都是「拉起一个进程就结束」：锁屏交给 `yl-lock`（和
    /// `yl lock` 走同一个二进制），重启与关机交给 `systemctl`（和守护
    /// 的休眠动作同一套路径）。拉起失败要留在面板里说明原因——这时候
    /// 收起面板，用户会以为「点了但什么都没发生」。
    fn perform_power(&mut self, index: usize) {
        let (program, args, label) = match index {
            0 => ("yl-lock", Vec::new(), "已锁屏"),
            1 => ("systemctl", vec!["reboot"], "正在重启"),
            _ => ("systemctl", vec!["poweroff"], "正在关机"),
        };
        match Command::new(program).args(&args).spawn() {
            Ok(child) => {
                reap(child);
                eprintln!("[yl-panel] {label}");
                // 先收起面板再让动作生效：锁屏窗口与关机倒计时都不该被
                // 一块还亮着的面板盖住。开始菜单的电源菜单也一并收起。
                self.panel.power_menu = false;
                self.panel.start.power_menu = false;
                self.hide();
            }
            Err(error) => {
                self.set_notice(format!("无法执行 {program}：{error}"))
            }
        }
    }
}

fn run() -> Result<(), String> {
    let mut state = PanelApp::new(load_bar());
    // `yl panel <view>` 在组件未常驻时直接拉起本进程并透传视图名与锚点，
    // 因此首个位置参数就是初始视图，`--right/--top/--screen` 是贴靠点。
    let (view, anchor) = parse_args(std::env::args().skip(1).collect());
    if let Some(name) = view {
        state.show(View::from_name(&name));
    }
    state.anchor = anchor;
    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Panel);
    app.set_wake_fd(listener.wake_fd());

    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    let mut upload = FrameUpload::new();
    let mut engine: Option<TextEngine> = Some(text_engine_for(&state.bar.font));
    // 当前表面是按哪个锚点建的：锚点一换就得重建 layer，margin 是建层时定下的。
    let mut built_anchor: Option<Anchor> = None;
    // 键盘交互级别同样在创建时定死，视图换了就得重建。
    let mut built_keyboard: Option<Keyboard> = None;
    let mut dirty = true;

    loop {
        let now = Instant::now();
        // 说明行到点自动消失；可见时的 200ms 兜底唤醒足够让它及时清掉。
        dirty |= state.expire_notice(now);
        // 后台热点扫描与连接的结果：200ms 兜底唤醒足够及时收下，不必单开唤醒。
        dirty |= state.poll_wifi_scan();
        dirty |= state.poll_wifi();
        // 指针离开的宽限到点就收起浮层。
        dirty |= state.expire_leave_hide(now);
        // 可见时顺手推进光标相位，灭掉的那一下要重绘才看得见。
        if state.visible {
            dirty |= state.sync_caret(now);
        }
        let feedback_animating = state.sync_feedback(now);
        let animating = feedback_animating;
        let mut timeout = match (animating, state.visible) {
            (true, _) => TICK_ANIM_MS,
            (false, true) => TICK_VISIBLE_MS,
            (false, false) => TICK_HIDDEN_MS,
        };
        // 有待执行的延迟收起时，必须在截止时刻醒来，不能等常规兜底唤醒。
        if let Some(deadline) = state.leave_deadline {
            let wait = deadline.saturating_duration_since(now);
            let wait_ms = wait.as_millis().max(1) as u32;
            timeout = timeout.min(wait_ms);
        }
        // 长按重复的时刻由 `App::pump` 自己压短等待，这里不用再管。
        let events = app.pump(timeout).map_err(|error| error.to_string())?;

        for request in listener.poll() {
            match request {
                ComponentRequest::Reload => {
                    state.reload();
                    if let Some(frame) = frame.as_mut() {
                        frame.restyle(state.tokens, &state.bar.font);
                    }
                    dirty = true;
                    eprintln!("[yl-panel] 配置已重载");
                }
                ComponentRequest::Show { view } => {
                    let target = View::from_name(&view);
                    eprintln!("[yl-panel] 显示 {} 视图", target.name());
                    state.anchor = None;
                    state.show(target);
                    dirty = true;
                }
                ComponentRequest::ShowAnchored { view, anchor } => {
                    let target = View::from_name(&view);
                    // 左缘对齐（开始菜单）没有「右侧距离」的概念，日志里
                    // 分开写，否则排查贴边问题时会被一个无意义的数字误导。
                    let edge = match anchor.left {
                        true => String::from("左缘"),
                        false => format!("右侧 {}", anchor.right),
                    };
                    eprintln!(
                        "[yl-panel] 显示 {} 视图，贴靠{}，顶部 {}",
                        target.name(),
                        edge,
                        anchor.top
                    );
                    state.anchor = Some(anchor);
                    state.show(target);
                    dirty = true;
                }
                ComponentRequest::Hide => {
                    // 走退场动画，不直接销毁表面。
                    state.hide();
                    dirty = true;
                }
                ComponentRequest::Quit => return Ok(()),
                ComponentRequest::Ping => {}
            }
        }

        for event in &events {
            match event {
                Event::Configured { id, width, height }
                    if Some(*id) == surface =>
                {
                    frame = Some(yl_ui::reuse_frame(
                        frame.take(),
                        *width,
                        *height,
                        state.tokens,
                        || {
                            engine.take().unwrap_or_else(|| {
                                text_engine_for(&state.bar.font)
                            })
                        },
                    ));
                    dirty = true;
                }
                Event::Closed { id } if Some(*id) == surface => {
                    surface = None;
                    park_engine(&mut engine, &mut frame);
                }
                // 用户点到别处，键盘焦点被别的窗口拿走：像 Win11 的浮出层
                // 一样收起，而不是留在屏幕上等 Esc。
                Event::FocusLost { id } if Some(*id) == surface => {
                    state.hide();
                    dirty = true;
                }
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
                    dirty |= state.on_move(*x as f32, *y as f32);
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerAxis { value },
                } if Some(*id) == surface => {
                    dirty |= state.on_axis(*value);
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerLeave,
                } if Some(*id) == surface => {
                    dirty |= state.on_leave();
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
                        state.on_press(*button, *x as f32, *y as f32);
                        state.on_click(*button, *x, *y)
                    } else {
                        state.on_release()
                    };
                }
                _ => {}
            }
        }

        if !state.visible {
            if let Some(id) = surface.take() {
                app.destroy_surface(id);
                park_engine(&mut engine, &mut frame);
                // 表面销毁后上一帧快照失效，重建时从整帧开始提交。
                upload = FrameUpload::new();
            }
            built_anchor = None;
            built_keyboard = None;
            dirty = true;
            continue;
        }

        let wanted = layout::height(&state.panel);
        let keyboard = keyboard_for(&state.panel);
        if needs_layer(&app, surface, wanted)
            || built_anchor != state.anchor
            || built_keyboard != Some(keyboard)
        {
            if let Some(id) = surface.take() {
                app.destroy_surface(id);
                park_engine(&mut engine, &mut frame);
                upload = FrameUpload::new();
            }
            surface =
                Some(create_layer(&mut app, wanted, state.anchor, keyboard)?);
            built_anchor = state.anchor;
            built_keyboard = Some(keyboard);
            dirty = true;
            continue;
        }

        let Some(frame) = frame.as_mut() else {
            continue;
        };
        if !dirty && !animating {
            continue;
        }
        paint::draw(
            frame,
            &state.bar,
            &state.panel,
            &state.entries,
            &state.quick,
            &state.rows,
            &state.tiles,
            state.tile_active.values(),
            state.notice_text(now),
        );
        let Some(id) = surface else {
            continue;
        };
        let width = frame.canvas.width();
        let height = frame.canvas.height();
        if let Some(area) = upload.update(&frame.canvas) {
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

/// 建一个浮层：有锚点时贴边，没有时交给合成器居中。
///
/// 贴右缘还是贴左缘由锚点决定：托盘图标那排贴右缘，开始菜单贴左缘。
fn create_layer(
    app: &mut App,
    height: u32,
    anchor: Option<Anchor>,
    keyboard: Keyboard,
) -> Result<SurfaceId, String> {
    let width = layout::surface_width();
    let options = match anchor {
        Some(anchor) => {
            let right = clamp_right(anchor, width);
            match anchor.left {
                true => LayerOptions::panel_at_left(
                    width,
                    height,
                    anchor.screen - width as i32 - right,
                    anchor.top,
                ),
                false => {
                    LayerOptions::panel_at(width, height, right, anchor.top)
                }
            }
        }
        None => LayerOptions::panel(width, height),
    };
    app.create_layer(&options.with_keyboard(keyboard))
        .map_err(|error| error.to_string())
}

/// 视图该用哪种键盘交互。
///
/// 启动器与剪贴板是「打开就要打字」的，必须独占键盘，否则首字会落到底下
/// 的窗口里；日历、快捷设置、音量只靠鼠标，改成按需抓取：用户点到别处时
/// 键盘焦点回到窗口，浮层收到 `Leave` 自己收起，与 Win11 的浮出层一致。
/// 若这三者也独占键盘，合成器会把所有按键都留在浮层上，点别的窗口也抢
/// 不走焦点，浮层就只能靠 Esc 关。
fn keyboard_for(panel: &Panel) -> Keyboard {
    match panel.view {
        // 开始菜单有自己的搜索框，和启动器一样要能直接敲字。
        View::Launcher | View::Clipboard | View::Start => Keyboard::Exclusive,
        // 网络表单要连续敲数字，同样独占键盘：点图标呼出后直接就能输入，
        // 不必再点一下面板才拿到焦点。密码表单更是必须独占，否则字母键会
        // 落到底下的窗口里。
        View::Network
            if panel.net_edit.is_some() || panel.wifi_edit.is_some() =>
        {
            Keyboard::Exclusive
        }
        _ => Keyboard::OnDemand,
    }
}

/// 把「距屏幕右缘的距离」夹进屏幕：面板比屏幕还宽或图标太靠左时，
/// 宁可让面板贴住左缘，也不能让它的右半截跑到屏幕外。
///
/// 左缘对齐时锚点记的是面板左缘距右缘的距离，先换算成右缘距离再夹取，
/// 两种对齐共用同一套边界判断。
fn clamp_right(anchor: Anchor, width: u32) -> i32 {
    let max = (anchor.screen - width as i32).max(0);
    let right = match anchor.left {
        true => anchor.right - width as i32,
        false => anchor.right,
    };
    right.clamp(0, max)
}

/// 解析命令行：位置参数是视图名，`--right/--top/--screen` 组成贴靠点，
/// `--left` 表示改成左缘对齐。
///
/// 三个数缺一不可：只给一部分算不出完整锚点，按居中处理更安全。
fn parse_args(args: Vec<String>) -> (Option<String>, Option<Anchor>) {
    let mut view = None;
    let mut right = None;
    let mut top = None;
    let mut screen = None;
    let mut left = false;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--right" => right = iter.next().and_then(|v| v.parse().ok()),
            "--top" => top = iter.next().and_then(|v| v.parse().ok()),
            "--screen" => screen = iter.next().and_then(|v| v.parse().ok()),
            "--left" => left = true,
            other if !other.starts_with("--") && view.is_none() => {
                view = Some(other.to_string());
            }
            _ => {}
        }
    }
    let anchor = right
        .zip(top)
        .zip(screen)
        .map(|((right, top), screen)| Anchor {
            right,
            top,
            screen,
            left,
        });
    (view, anchor)
}

/// 现有表面尺寸与目标高度是否不符。
fn needs_layer(app: &App, surface: Option<SurfaceId>, height: u32) -> bool {
    match surface {
        None => true,
        Some(id) => needs_layer_for_size(app.surface_size(id), height),
    }
}

/// 纯尺寸判定：抽出来是为了不连合成器也能单测。
fn needs_layer_for_size(size: Option<(u32, u32)>, height: u32) -> bool {
    match size {
        Some((width, current)) => {
            width != layout::surface_width() || current != height
        }
        None => true,
    }
}

/// 把文本引擎收回闲置槽，画布随之释放。
fn park_engine(engine: &mut Option<TextEngine>, frame: &mut Option<Frame>) {
    if engine.is_none() {
        if let Some(old) = frame.take() {
            *engine = Some(old.text);
        }
    }
    *frame = None;
}

/// 扫描 XDG 数据目录里的 `.desktop`。
fn load_entries() -> Vec<AppEntry> {
    yl_core::desktop::installed()
}

/// 今天的日期，以「距 1970-01-01 的天数」表示。
fn local_today() -> i64 {
    let seconds = match local_epoch_seconds() {
        Some(value) => value,
        None => return 0,
    };
    seconds.div_euclid(yl_core::civil::SECS_PER_DAY)
}

/// 本地时区下的 Unix 时间戳。
fn local_epoch_seconds() -> Option<i64> {
    use std::os::raw::c_long;

    #[repr(C)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: c_long,
        tm_zone: *const std::os::raw::c_char,
    }

    extern "C" {
        fn time(timer: *mut i64) -> i64;
        fn localtime_r(clock: *const i64, result: *mut Tm) -> *mut Tm;
    }

    // SAFETY: `time` 传空指针表示取当前时间；`localtime_r` 只写我们提供的栈变量。
    unsafe {
        let now = time(std::ptr::null_mut());
        let mut tm = std::mem::zeroed::<Tm>();
        if localtime_r(&now, &mut tm).is_null() {
            return None;
        }
        let days = yl_core::civil::days_from_civil(
            tm.tm_year + 1900,
            (tm.tm_mon + 1) as u32,
            tm.tm_mday as u32,
        );
        Some(
            days * yl_core::civil::SECS_PER_DAY
                + i64::from(tm.tm_hour) * 3_600
                + i64::from(tm.tm_min) * 60
                + i64::from(tm.tm_sec),
        )
    }
}

/// 启动一个应用；`Terminal=true` 的条目交给 `yl-term`，失败则直接启动。
fn launch(entry: &AppEntry) {
    let mut fields = entry.command().into_iter();
    let Some(program) = fields.next() else {
        eprintln!("[yl-panel] {} 没有可执行的命令", entry.name);
        return;
    };
    let args: Vec<String> = fields.collect();

    if entry.terminal {
        let mut term = Command::new("yl-term");
        term.arg("-e").arg(&program).args(&args);
        match term.spawn() {
            Ok(child) => {
                reap(child);
                return;
            }
            Err(_) => {
                eprintln!(
                    "[yl-panel] yl-term 不可用，改为直接启动 {}",
                    entry.name
                );
            }
        }
    }

    match Command::new(&program).args(&args).spawn() {
        Ok(child) => reap(child),
        Err(error) => eprintln!("[yl-panel] 启动 {} 失败：{error}", entry.name),
    }
}

/// 后台等子进程退出，把它收掉。
///
/// 不回收的话，关掉窗口就会在进程表里留一个 `<defunct>`，攒多了占满 PID
/// 表。放到独立线程里等，面板本身不必为此阻塞。
fn reap(mut child: std::process::Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

/// 进入某块网卡的改地址表单，用现有 IPv4 地址预填。
fn begin_net_edit(app: &mut PanelApp, index: usize) {
    let Some(iface) = app.panel.net.interfaces.get(index) else {
        app.set_notice(String::from("没有可配置的网卡"));
        return;
    };
    let current = iface
        .addrs
        .iter()
        .find(|addr| addr.family == net::Family::V4)
        .map(|addr| addr.text.clone());
    let iface = iface.name.clone();
    app.panel.net_edit = Some(NetEdit::new(index, current.as_deref()));
    app.set_notice(format!("正在配置 {iface}"));
}

/// 提交表单：先校验，再交给 NetworkManager 执行。
///
/// 失败原因写回表单的说明行，面板不关，用户可以直接改数字重试。
fn apply_net_edit(app: &mut PanelApp) {
    let Some(edit) = app.panel.net_edit.clone() else {
        return;
    };
    if let Err(error) = edit.check() {
        if let Some(current) = app.panel.net_edit.as_mut() {
            current.error = Some(error);
        }
        return;
    }
    let connection = app
        .panel
        .net
        .interfaces
        .get(edit.iface)
        .and_then(|iface| iface.connection.clone());
    let Some(connection) = connection else {
        if let Some(current) = app.panel.net_edit.as_mut() {
            current.error =
                Some(String::from("这块网卡没有 NetworkManager 连接"));
        }
        return;
    };
    let result = net::apply(&connection, &edit.ip, &edit.prefix, &edit.gateway);
    match result {
        Ok(()) => {
            if let Some(current) = app.panel.net_edit.as_mut() {
                current.error = None;
                current.done = true;
            }
            app.refresh_network();
        }
        Err(error) => {
            if let Some(current) = app.panel.net_edit.as_mut() {
                current.error = Some(error);
                current.done = false;
            }
        }
    }
}

/// 展开某块无线网卡的热点列表。
///
/// 每次进入都重扫一遍：用户点进这一页就是想看「现在周围有什么网」，
/// 拿上一次的缓存列表等于让他对着几分钟前的状态做决定。
fn begin_wifi(app: &mut PanelApp, index: usize) {
    let Some(device) = app
        .panel
        .net
        .interfaces
        .get(index)
        .map(|iface| iface.name.clone())
    else {
        app.set_notice(String::from("没有可用的无线网卡"));
        return;
    };
    app.panel.net_edit = None;
    app.start_wifi_scan(index, device);
}

/// 连接 WiFi 列表里选中的热点。
///
/// 已连接的热点按 Enter 不是「重连」，而是「改这块网卡的地址」：用户点回
/// 自己正在用的网络，多半是想改静态 IP，重连一次只会断网几秒。
fn connect_selected_wifi(app: &mut PanelApp) {
    let Some(selected) = app.panel.wifi.get(app.panel.wifi_selected).cloned()
    else {
        return;
    };
    let Some(iface_index) = app.panel.wifi_iface else {
        return;
    };
    if selected.connected {
        begin_net_edit(app, iface_index);
        return;
    }
    // 上一次连接还没回来就不再发第二条：nmcli 会排队，连按只会更慢。
    if app.wifi_task.is_some() {
        app.set_notice(String::from("正在连接，请稍候"));
        return;
    }
    let Some(device) = app
        .panel
        .net
        .interfaces
        .get(iface_index)
        .map(|iface| iface.name.clone())
    else {
        return;
    };
    // 加密热点先要密码，开放热点直接连。
    if selected.secured() {
        app.panel.wifi_edit =
            Some(WifiEdit::new(iface_index, selected.ssid.clone()));
        return;
    }
    app.start_wifi_connect(device, selected.ssid, None, false);
}

/// 提交密码表单：连上就回网卡列表，连不上把原因写回表单。
///
/// 失败不关面板、不清密码：多半只是打错一个字符，用户改一位就能重试，
/// 让他从头再输入一遍是纯粹的惩罚。
fn apply_wifi_edit(app: &mut PanelApp) {
    let Some(edit) = app.panel.wifi_edit.clone() else {
        return;
    };
    if let Err(error) = edit.check() {
        if let Some(current) = app.panel.wifi_edit.as_mut() {
            current.error = Some(error);
        }
        return;
    }
    let Some(iface_index) = app.panel.wifi_iface else {
        return;
    };
    let Some(device) = app
        .panel
        .net
        .interfaces
        .get(iface_index)
        .map(|iface| iface.name.clone())
    else {
        return;
    };
    if app.wifi_task.is_some() {
        if let Some(current) = app.panel.wifi_edit.as_mut() {
            current.error = Some(String::from("上一次连接还没结束"));
        }
        return;
    }
    app.start_wifi_connect(device, edit.ssid, Some(edit.password), true);
}

/// `program` 是否能在 `PATH` 里找到可执行文件。
#[allow(dead_code)]
fn in_path(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(program).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> PanelApp {
        PanelApp::new(load_bar())
    }

    #[test]
    fn args_carry_view_and_anchor() {
        let args =
            ["quick", "--right", "40", "--top", "48", "--screen", "1920"]
                .iter()
                .map(|value| value.to_string())
                .collect();
        let (view, anchor) = parse_args(args);
        assert_eq!(view.as_deref(), Some("quick"));
        assert_eq!(
            anchor,
            Some(Anchor {
                right: 40,
                top: 48,
                screen: 1920,
                left: false,
            })
        );
    }

    #[test]
    fn left_flag_switches_the_alignment() {
        // 开始菜单：`--left` 让面板左缘对齐标题，而不是右缘。
        let args = [
            "launcher", "--right", "1900", "--top", "48", "--screen", "1920",
            "--left",
        ]
        .iter()
        .map(|value| value.to_string())
        .collect();
        let (view, anchor) = parse_args(args);
        assert_eq!(view.as_deref(), Some("launcher"));
        assert!(anchor.is_some_and(|anchor| anchor.left));
    }

    #[test]
    fn incomplete_anchor_falls_back_to_centering() {
        let args = ["launcher", "--right", "40"]
            .iter()
            .map(|value| value.to_string())
            .collect();
        let (view, anchor) = parse_args(args);
        assert_eq!(view.as_deref(), Some("launcher"));
        assert_eq!(anchor, None);
    }

    #[test]
    fn anchor_is_clamped_inside_the_screen() {
        let width = layout::surface_width();
        let anchor = Anchor {
            right: 3000,
            top: 48,
            screen: 1920,
            left: false,
        };
        assert_eq!(clamp_right(anchor, width), 1920 - width as i32);
        let anchor = Anchor {
            right: -20,
            top: 48,
            screen: 1920,
            left: false,
        };
        assert_eq!(clamp_right(anchor, width), 0);
    }

    #[test]
    fn left_aligned_anchor_pins_the_panel_to_the_title() {
        // 标题在屏幕左缘 8px 处：锚点记的是左缘距右缘的距离，
        // 换算出右缘距离后正好让面板左缘落在 8px，贴住标题。
        let width = layout::surface_width();
        let anchor = Anchor {
            right: 1920 - 8,
            top: 48,
            screen: 1920,
            left: true,
        };
        assert_eq!(clamp_right(anchor, width), 1920 - 8 - width as i32);
    }

    #[test]
    fn notice_disappears_after_timeout() {
        let mut state = state();
        let at = Instant::now();
        state.notice = Some((String::from("已切换为浅色"), at));
        assert_eq!(state.notice_text(at), Some("已切换为浅色"));
        let later = at + std::time::Duration::from_millis(NOTICE_MS);
        assert_eq!(state.notice_text(later), None);
        // 到点必须标脏，否则说明行会一直停在画面上
        assert!(state.expire_notice(later));
        assert!(state.notice.is_none());
    }

    #[test]
    fn hiding_clears_notice() {
        let mut state = state();
        state.notice = Some((String::from("已刷新"), Instant::now()));
        state.hide();
        assert!(state.notice.is_none());
    }

    #[test]
    fn typing_filters_results() {
        let mut state = state();
        assert!(state.on_key(30, true));
        // 单个字母通常仍有结果，但查询串一定变了
        assert_eq!(state.panel.launcher.query, "a");
    }

    #[test]
    fn shift_produces_uppercase() {
        let mut state = state();
        state.on_key(42, true);
        state.on_key(30, true);
        assert_eq!(state.panel.launcher.query, "A");
        state.on_key(42, false);
        state.on_key(30, true);
        assert_eq!(state.panel.launcher.query, "Aa");
    }

    #[test]
    fn escape_hides_immediately() {
        let mut state = state();
        state.visible = true;
        assert!(state.on_key(1, true));
        // 收起是即时的：窗口的淡出交给 niri 自己的动画。
        assert!(!state.visible);
    }

    #[test]
    fn show_after_hide_is_visible_again() {
        let mut state = state();
        state.visible = true;
        state.hide();
        assert!(!state.visible);
        state.show(View::Launcher);
        assert!(state.visible);
    }

    #[test]
    fn hide_is_idempotent() {
        let mut state = state();
        state.visible = true;
        state.hide();
        assert!(!state.visible);
        // 重复收起不该把已经收起的面板再翻回来。
        state.hide();
        assert!(!state.visible);
    }

    #[test]
    fn backspace_removes_character() {
        let mut state = state();
        state.on_key(30, true);
        state.on_key(32, true);
        assert_eq!(state.panel.launcher.query, "ad");
        state.on_key(14, true);
        assert_eq!(state.panel.launcher.query, "a");
    }

    #[test]
    fn arrows_move_selection() {
        let mut state = state();
        let total = state.panel.hits.len();
        if total < 2 {
            return;
        }
        state.on_key(108, true);
        assert_eq!(state.panel.launcher.selected, 1);
        state.on_key(103, true);
        assert_eq!(state.panel.launcher.selected, 0);
    }

    #[test]
    fn tab_cycles_views() {
        let mut state = state();
        assert_eq!(state.panel.view, View::Launcher);
        for expected in [
            View::Calendar,
            View::Quick,
            View::Clipboard,
            View::Audio,
            View::Network,
            View::Launcher,
        ] {
            state.on_key(15, true);
            assert_eq!(state.panel.view, expected);
        }
    }

    #[test]
    fn clipboard_view_filters_entries() {
        let mut state = state();
        // 直接切视图，绕开 show() 里的 IPC 取快照
        state.panel.show(View::Clipboard);
        state
            .panel
            .clipboard
            .set_entries(vec!["alpha".into(), "beta".into()]);
        state.panel.clipboard.push_char('b');
        assert_eq!(state.panel.clipboard.hits.len(), 1);
        assert_eq!(state.panel.clipboard.selected_text(), Some("beta"));
    }

    #[test]
    fn calendar_arrows_shift_month() {
        let mut state = state();
        state.panel.show(View::Calendar);
        let before = state.panel.month;
        assert!(state.on_key(106, true));
        assert_eq!(state.panel.month, before.next());
        assert!(state.on_key(105, true));
        assert_eq!(state.panel.month, before);
    }

    #[test]
    fn clicking_a_row_selects_and_activates() {
        let mut state = state();
        state.visible = true;
        let rows = layout::result_rows(state.panel.hits.len(), state.panel.launcher.scroll);
        if rows.is_empty() {
            return;
        }
        let row = rows[0];
        let changed = state.on_click(
            PointerButton::Left,
            row.center_x().into(),
            row.center_y().into(),
        );
        assert!(changed);
        // 激活后立即收起。
        assert!(!state.visible);
    }

    #[test]
    fn right_click_is_ignored() {
        let mut state = state();
        assert!(!state.on_click(PointerButton::Right, 10.0, 10.0));
    }

    #[test]
    fn reload_keeps_state_consistent() {
        let mut state = state();
        state.panel.launcher.push_char('终');
        state.reload();
        // 重载后结果集被重新过滤，选中项仍在合法范围内
        assert!(state.panel.launcher.selected < state.panel.hits.len().max(1));
    }

    #[test]
    fn hover_moves_across_rows() {
        let mut state = state();
        let rows = layout::result_rows(state.panel.hits.len(), state.panel.launcher.scroll);
        if rows.len() < 2 {
            return;
        }
        assert_eq!(state.hover_row, None);
        assert!(state.on_move(rows[0].center_x(), rows[0].center_y()));
        assert_eq!(state.hover_row, Some(0));
        // 同一行再移动不算变化，避免每帧都标脏
        assert!(!state.on_move(rows[0].center_x() + 2.0, rows[0].center_y()));
        assert!(state.on_move(rows[1].center_x(), rows[1].center_y()));
        assert_eq!(state.hover_row, Some(1));
        // 移到空白处应清空悬停
        assert!(state.on_move(4.0, 4.0));
        assert_eq!(state.hover_row, None);
    }

    #[test]
    fn pointer_leave_clears_hover() {
        let mut state = state();
        let rows = layout::result_rows(state.panel.hits.len(), state.panel.launcher.scroll);
        if rows.is_empty() {
            return;
        }
        state.on_move(rows[0].center_x(), rows[0].center_y());
        assert_eq!(state.hover_row, Some(0));
        assert!(state.on_leave());
        assert_eq!(state.hover_row, None);
        // 已经离开后再离开不该重复标脏
        assert!(!state.on_leave());
    }

    #[test]
    fn row_count_tracks_view() {
        let mut state = state();
        assert_eq!(
            state.row_count(),
            layout::result_rows(state.panel.hits.len(), state.panel.launcher.scroll).len()
        );
        state.panel.show(View::Calendar);
        assert_eq!(state.row_count(), 0, "日历没有可悬停的行");
        state.panel.show(View::Clipboard);
        assert_eq!(state.row_count(), 0, "剪贴板为空时没有行");
        state.panel.show(View::Network);
        assert_eq!(state.row_count(), 1, "没有网卡时仍留一行空状态");
    }

    #[test]
    fn show_resets_hover_state() {
        let mut state = state();
        let rows = layout::result_rows(state.panel.hits.len(), state.panel.launcher.scroll);
        if rows.is_empty() {
            return;
        }
        state.on_move(rows[0].center_x(), rows[0].center_y());
        state.on_press(
            PointerButton::Left,
            rows[0].center_x(),
            rows[0].center_y(),
        );
        state.show(View::Launcher);
        assert_eq!(state.hover_row, None, "呼出时应清掉残留悬停");
        assert_eq!(state.press_row, None, "呼出时应清掉残留按下");
    }

    #[test]
    fn press_and_release_track_pointer_target() {
        let mut state = state();
        let rows = layout::result_rows(state.panel.hits.len(), state.panel.launcher.scroll);
        if rows.is_empty() {
            return;
        }
        let row = rows[0];
        state.on_press(PointerButton::Left, row.center_x(), row.center_y());
        assert_eq!(state.press_row, Some(0));
        assert!(state.on_release(), "松手应清掉按下状态");
        assert_eq!(state.press_row, None);
        assert!(!state.on_release(), "重复松手不该重复标脏");
    }

    #[test]
    fn right_press_does_not_mark_pressed() {
        let mut state = state();
        let rows = layout::result_rows(state.panel.hits.len(), state.panel.launcher.scroll);
        if rows.is_empty() {
            return;
        }
        let row = rows[0];
        state.on_press(PointerButton::Right, row.center_x(), row.center_y());
        assert_eq!(state.press_row, None, "右键不参与按下反馈");
    }

    #[test]
    fn tile_hover_and_press_are_tracked() {
        let mut state = state();
        state.panel.show(View::Quick);
        let tiles = layout::tiles();
        let first = tiles[0];
        assert!(state.on_move(first.center_x(), first.center_y()));
        assert_eq!(state.hover_tile, Some(0));
        assert_eq!(state.hover_row, None, "磁贴悬停不该串到结果行");
        state.on_press(PointerButton::Left, first.center_x(), first.center_y());
        assert_eq!(state.press_tile, Some(0));
        assert_eq!(state.tile_count(), tiles.len());
    }

    #[test]
    fn feedback_settles_and_stops_requesting_frames() {
        let mut state = state();
        let rows = layout::result_rows(state.panel.hits.len(), state.panel.launcher.scroll);
        if rows.is_empty() {
            return;
        }
        let row = rows[0];
        state.on_move(row.center_x(), row.center_y());
        let mut now = Instant::now();
        // 悬停刚建立时应请求下一帧
        assert!(state.sync_feedback(now));
        // 按动画帧率推进，进度收敛后应立刻停止请求帧
        let mut animating = true;
        let mut frames = 0;
        while animating && frames < 120 {
            now += std::time::Duration::from_millis(16);
            animating = state.sync_feedback(now);
            frames += 1;
        }
        assert!(!animating, "{frames} 帧后仍未收敛");
        assert_eq!(state.rows.get(0).hover, 1.0);
    }

    #[test]
    fn needs_layer_without_surface() {
        assert!(needs_layer_for_size(None, 100));
        // 尺寸没变就不必重建 layer
        assert!(!needs_layer_for_size(
            Some((layout::surface_width(), 100)),
            100
        ));
        // 高度变了要重建
        assert!(needs_layer_for_size(
            Some((layout::surface_width(), 100)),
            200
        ));
        // 宽度对不上也要重建
        assert!(needs_layer_for_size(
            Some((layout::surface_width() - 1, 100)),
            100
        ));
    }

    #[test]
    fn power_tile_opens_menu_and_escape_goes_back() {
        let mut state = state();
        state.panel.show(View::Quick);
        state.visible = true;
        state.quick = Quick::from_status(&yl_ipc::Status::default());
        let index = state
            .quick
            .tiles()
            .iter()
            .position(|tile| tile.action == Action::PowerMenu)
            .expect("快捷设置里应有一块电源磁贴");
        let tile = layout::tiles()[index];
        // 点电源磁贴只是展开菜单：不发 IPC，面板也不关。
        assert!(state.on_click(
            PointerButton::Left,
            tile.center_x() as f64,
            tile.center_y() as f64
        ));
        assert!(state.panel.power_menu);
        assert!(state.visible, "展开电源菜单不该收起面板");
        // 磁贴槽位清零、行槽位换成三行，悬停反馈不会串到旧磁贴上。
        assert_eq!(state.tile_count(), 0);
        assert_eq!(state.row_count(), layout::power_rows().len());
        // Esc 退回磁贴，而不是把面板关掉。
        assert!(state.on_key(1, true));
        assert!(!state.panel.power_menu);
        assert!(state.visible, "Esc 只退一层");
        assert_eq!(state.tile_count(), layout::tiles().len());
        assert_eq!(state.row_count(), 0);
    }

    #[test]
    fn wallpaper_tile_opens_menu_and_escape_goes_back() {
        let mut state = state();
        state.panel.show(View::Quick);
        state.visible = true;
        state.quick = Quick::from_status(&yl_ipc::Status::default());
        let index = state
            .quick
            .tiles()
            .iter()
            .position(|tile| tile.action == Action::WallpaperMenu)
            .expect("快捷设置里应有一块壁纸磁贴");
        let tile = layout::tiles()[index];
        // 点壁纸磁贴只是摊开菜单：不发 IPC，面板也不关。
        assert!(state.on_click(
            PointerButton::Left,
            tile.center_x() as f64,
            tile.center_y() as f64
        ));
        assert!(state.panel.wall_menu);
        assert!(state.visible, "展开壁纸菜单不该收起面板");
        // 菜单行数与内置风格数一致，磁贴槽位清零。
        assert_eq!(state.tile_count(), 0);
        assert_eq!(state.row_count(), layout::wall_row_count());
        assert_eq!(state.row_count(), yl_core::wallgen::Style::ALL.len());
        // Esc 退回磁贴，而不是把面板关掉。
        assert!(state.on_key(1, true));
        assert!(!state.panel.wall_menu);
        assert!(state.visible, "Esc 只退一层");
        assert_eq!(state.tile_count(), layout::tiles().len());
        assert_eq!(state.row_count(), 0);
    }

    #[test]
    fn tile_active_slides_when_night_mode_flips() {
        let mut state = state();
        state.panel.show(View::Quick);
        state.quick = Quick::from_status(&yl_ipc::Status::default());
        // 先把夜间色温打开，保证有一块磁贴处于启用态可供观察。
        state.quick.night = true;
        state.reset_tile_active();
        let index = state
            .quick
            .tiles()
            .iter()
            .position(|tile| tile.active)
            .expect("打开夜间色温后应有一块启用的磁贴");
        // 直接翻转状态，走一遍进度驱动，滑块应处在途中而不是立刻到位。
        state.quick.night = false;
        let start = Instant::now();
        assert!(state.sync_feedback(start), "状态翻转后磁贴应开始过渡");
        let mut now = start;
        let mut middle = 0.0;
        for _ in 0..8 {
            now += std::time::Duration::from_millis(16);
            state.sync_feedback(now);
            middle = state.tile_active.value(index);
        }
        assert!(
            middle > 0.0 && middle < 1.0,
            "约 130ms 后应仍在两端之间：{middle}"
        );
    }

    #[test]
    fn tile_active_resets_when_panel_shows() {
        let mut state = state();
        state.panel.show(View::Quick);
        state.quick = Quick::from_status(&yl_ipc::Status::default());
        // 故意把进度推到与真实状态相反的位置。
        state.tile_active.clear();
        state.tile_active.sync(&[0.0; 6], Instant::now());
        state.tile_active.settle();
        state.reset_tile_active();
        let expected: Vec<f32> = state
            .quick
            .tiles()
            .iter()
            .map(|tile| if tile.active { 1.0 } else { 0.0 })
            .collect();
        assert_eq!(state.tile_active.values(), expected.as_slice());
        assert!(!state.tile_active.is_animating(), "重置后不应再请求帧");
    }

    #[test]
    fn local_today_is_plausible() {
        // 2020-01-01 之后、2100 年之前
        let today = local_today();
        assert!(today > yl_core::civil::days_from_civil(2020, 1, 1));
        assert!(today < yl_core::civil::days_from_civil(2100, 1, 1));
    }

    #[test]
    fn keyboard_follows_view() {
        // 打开就要打字的视图必须独占键盘，首字不能落到底下的窗口。
        let mut panel = Panel::new(0);
        panel.show(View::Launcher);
        assert_eq!(keyboard_for(&panel), Keyboard::Exclusive);
        panel.show(View::Clipboard);
        assert_eq!(keyboard_for(&panel), Keyboard::Exclusive);
        // 纯鼠标操作的视图按需抓取：点到别处键盘焦点能回到窗口。
        for view in [View::Quick, View::Audio, View::Calendar, View::Network] {
            panel.show(view);
            assert_eq!(keyboard_for(&panel), Keyboard::OnDemand);
        }
        // 网络表单展开后改成独占：点图标就能直接敲地址。
        panel.show(View::Network);
        panel.net_edit = Some(NetEdit::new(0, None));
        assert_eq!(keyboard_for(&panel), Keyboard::Exclusive);
    }

    #[test]
    fn leave_arms_delayed_hide_for_mouse_views() {
        let mut state = state();
        state.panel.show(View::Quick);
        // 这里只验收起时机，不走 `PanelApp::show`（那会去问 `yld` 拿状态）。
        state.visible = true;
        state.on_leave();
        let deadline = state
            .leave_deadline
            .expect("纯鼠标视图的指针离开应安排收起");
        // 宽限期内不收起：鼠标只是路过不该把浮层关掉。
        assert!(!state.expire_leave_hide(deadline - Duration::from_millis(1)));
        assert!(state.visible, "宽限期内浮层应仍然可见");
        // 到点才收起。
        assert!(state.expire_leave_hide(deadline));
        assert!(!state.visible, "到点应直接收起浮层");
    }

    #[test]
    fn leave_keeps_typing_views_open() {
        // 启动器与剪贴板要能边打字边移开鼠标，指针离开不收起。
        for view in [View::Launcher, View::Clipboard] {
            let mut state = state();
            state.panel.show(view);
            state.on_leave();
            assert_eq!(
                state.leave_deadline,
                None,
                "{} 不该因指针离开收起",
                view.name()
            );
        }
    }

    #[test]
    fn pointer_return_cancels_delayed_hide() {
        let mut state = state();
        state.panel.show(View::Quick);
        state.visible = true;
        state.on_leave();
        assert!(state.leave_deadline.is_some());
        // 指针回到浮层上，撤销这次收起；即使悬停目标没变也要标脏。
        assert!(state.on_move(1.0, 1.0), "撤销延迟收起应触发重绘");
        assert_eq!(state.leave_deadline, None);
        assert!(state.visible);
    }
}
