//! 面板的主循环：七个视图共用一套浮层骨架。
//!
//! 慢操作（扫网卡、调音量、读状态图标、列应用）都交给后台线程，主循环只收
//! 结果；键盘输入先进私有的 `KeyGate` 过一遍——输入法正在组字时不抢键，方向键与
//! 回车只在视图真的需要时才消费。
//!
//! 面板有两种身份：常驻实例持有表面与 IPC 监听，被 `yl panel <view>` 拉起时
//! 若发现常驻实例已在跑，就把请求转发过去后自己退出，避免两块面板叠在一起。

use crate::{layout, net, paint};
use std::process::{Command, ExitCode};
use std::time::Instant;

use yl_core::audio;
use yl_core::generated::BarFile;
use yl_core::keymap::{self, NamedKey};
use yl_core::proc::reap;
use yl_ipc::transport::{dismiss, Listener};
use yl_ipc::{Anchor, Component, ComponentRequest, Request, Response};
use yl_ui::{
    caret_lit, hit, load_bar, text_engine_for, DrawerTransition, FeedbackSet,
    Frame, FrameUpload, Material, MotionSpec, Rect, Shape, TextEngine, Tokens,
    ValueSet,
};
use yl_wayland::{
    App, Event, InputEvent, Keyboard, LayerOptions, PointerButton, SurfaceId,
    TextInputEvent,
};

use crate::desktop::AppEntry;
use crate::paint::Click;
use crate::quick::{Action, Quick};
use crate::view::{
    AudioState, IpMode, NetEdit, NetField, NetStage, Panel, View, WifiEdit,
    START_COLS,
};
use yl_app::{apply, cursor_rect, Change, TextBinding};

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

pub fn run() -> ExitCode {
    match main_loop() {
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
    /// 浮层当前是否握着键盘焦点。
    ///
    /// 收起规则按 M3 菜单语义：弹层一出现就主动拿走键盘焦点，于是「焦点被
    /// 拿走」只可能是用户点了别的窗口，据此收起；而还没
    /// 拿到焦点时收到的 `FocusLost` 只是合成器在表面映射阶段的重分配噪声，
    /// 不能当用户操作。
    ///
    /// 这比按时间算稳定期可靠：冷启动建层要几百毫秒，时间窗该开多久纯凭
    /// 经验，而焦点归属是合成器给出的确定状态。
    focused: bool,
    /// 指针当前悬停的结果行，`None` 表示不在任何行上。
    hover_row: Option<usize>,
    /// 指针当前悬停的快捷磁贴。
    hover_tile: Option<usize>,
    /// 指针按下时落在的结果行，松手清空。
    press_row: Option<usize>,
    /// 指针按下时落在的快捷磁贴，松手清空。
    press_tile: Option<usize>,
    /// 正在拖动的音量行；`None` 表示没在拖动。
    ///
    /// 音量滑块只记「按在哪一行」而不复用 `press_row`：按下反馈与拖动是
    /// 两件事，混用一个字段会让别的行也跟着进入拖动。
    drag_audio: Option<usize>,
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
    /// 面板进出场的抽屉进度：整块内容沿垂直方向滑进滑出。
    ///
    /// 收起时不立刻销毁表面，等这一路退场跑完再拆，否则抽屉会在半路上被
    /// 整块抹掉，看起来像闪了一下。
    drawer: DrawerTransition,
    /// 浮层贴靠点；`None` 表示交给合成器居中。
    anchor: Option<Anchor>,
    /// 正在后台执行的 WiFi 连接；`None` 表示没有连接在跑。
    wifi_task: Option<WifiTask>,
    /// 正在后台扫描热点；`None` 表示没有扫描在跑。
    wifi_scan: Option<WifiScan>,
    /// 正在后台采集网络快照；`None` 表示没有采集在跑。
    net_task: Option<NetTask>,
    /// 正在后台采集音量状态；`None` 表示没有采集在跑。
    audio_task: Option<AudioTask>,
    /// 正在后台向 `yld` 取状态快照；`None` 表示没有请求在跑。
    status_task: Option<StatusTask>,
    /// 与合成器的文本输入绑定：面板上有搜索框时向输入法申请文本输入。
    text: TextBinding,
    /// 上一帧画出的搜索框光标位置；`None` 表示当前视图没有输入框。
    cursor: Option<Rect>,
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

/// 一次后台网络快照采集。
///
/// 采集要跑 `ip` 与 `nmcli`：NetworkManager 忙的时候 `nmcli` 会等上好几秒，
/// 同步跑就等于把面板冻住，而这正是「点了几次以后再也点不开」的成因——
/// 主循环卡在命令上，后面排队的显示指令一条都处理不了。
struct NetTask {
    result: std::sync::mpsc::Receiver<net::Network>,
}

/// 一次后台音量状态采集。
///
/// `wpctl` 走 PipeWire 的 socket，音频服务卡住时同样会一直等；放到线程里
/// 跑，打开音量视图的那一下永远不会被它拖住。
struct AudioTask {
    result: std::sync::mpsc::Receiver<AudioState>,
}

/// 一条待写的音量改动。
enum AudioWrite {
    /// 把某一行的音量设成这个百分比。
    Volume { row: usize, percent: u8 },
    /// 翻转某一行的静音状态。
    Mute { row: usize },
}

/// 音量写入的后台队列。
///
/// `wpctl` 一次调用实测 20–23ms（起进程 + 连 PipeWire socket + 往返），而
/// 指针一秒能发上百个移动事件。在输入→绘制这条路径上同步执行它，一轮事件
/// 攒几条就要几十毫秒，等于每拖一下都掉好几帧——这才是拖动「肉眼可见地卡」
/// 的原因，和滑块换算无关。
///
/// 成熟实现（GTK / Qt 的 scale 控件、Waybar 的滑块模块）都是同一条规矩：
/// 控件只改本地值并立刻重绘，把真正的写操作丢给后台线程，并且只保留最新
/// 值——音量这种状态只有最后一个值有意义，中间值写多少遍都没人看得到。
/// 所以这里按「取走整批、音量只留最后一个、静音按收到次数翻转」合并，写入
/// 频率自动被 `wpctl` 自己的速度限制住，UI 线程一次都不等。
fn audio_writer() -> &'static std::sync::mpsc::Sender<AudioWrite> {
    static WRITER: std::sync::OnceLock<std::sync::mpsc::Sender<AudioWrite>> =
        std::sync::OnceLock::new();
    WRITER.get_or_init(|| {
        let (sender, receiver) = std::sync::mpsc::channel::<AudioWrite>();
        std::thread::spawn(move || {
            while let Ok(first) = receiver.recv() {
                let mut pending: [Option<u8>; 2] = [None; 2];
                let mut mutes = [false; 2];
                let mut take = |write: AudioWrite| match write {
                    AudioWrite::Volume { row, percent } => {
                        pending[row.min(1)] = Some(percent);
                    }
                    AudioWrite::Mute { row } => mutes[row.min(1)] ^= true,
                };
                take(first);
                // 一次 `wpctl` 要 20ms，这期间队列里堆的全是过期值：整批
                // 取走只写最后一个，写入永远追着指针最新位置跑而不积压。
                while let Ok(next) = receiver.try_recv() {
                    take(next);
                }
                drop(take);
                for (row, muted) in mutes.iter().enumerate() {
                    if *muted {
                        audio::toggle_mute(AudioState::target(row));
                    }
                }
                for (row, percent) in pending.iter().enumerate() {
                    if let Some(percent) = percent {
                        trace(format!(
                            "写入第 {row} 行音量 {}%（已合并中间值）",
                            percent
                        ));
                        audio::set(AudioState::target(row), *percent);
                    }
                }
            }
        });
        sender
    })
}

/// 一次后台向 `yld` 取状态快照。
///
/// `yld` 的主循环可能正卡在壁纸生成、剪贴板读取或 NetworkManager 上；同步
/// 取会把面板主循环一起拖住（客户端等应答的上限是 30 秒）。放到线程里跑，
/// 界面永远不等 IPC。
struct StatusTask {
    result: std::sync::mpsc::Receiver<Result<Quick, String>>,
}

impl PanelApp {
    fn new(bar: BarFile) -> Self {
        let tokens = Tokens::from_bar(&bar.colors)
            .with_material(&Material::from_bar(&bar));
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
            focused: false,
            hover_row: None,
            hover_tile: None,
            press_row: None,
            press_tile: None,
            drag_audio: None,
            rows: FeedbackSet::new(motion),
            tiles: FeedbackSet::new(motion),
            tile_active: ValueSet::new(motion),
            tile_targets: Vec::new(),
            notice: None,
            drawer: DrawerTransition::new(motion),
            anchor: None,
            wifi_task: None,
            wifi_scan: None,
            net_task: None,
            audio_task: None,
            status_task: None,
            text: TextBinding::default(),
            cursor: None,
        }
    }

    /// 重新读取派生配置与应用索引。
    fn reload(&mut self) {
        self.bar = load_bar();
        self.tokens = Tokens::from_bar(&self.bar.colors)
            .with_material(&Material::from_bar(&self.bar));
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
        // 每次呼出都是一次完整的进场：即便表面已经在（比如换视图不重建
        // 表面），也是从表面上边界之外重新滑下来，而不是原地淡入。退场中途
        // 反悔时弹簧从当前位置和当前速度接着推，不会先跳回收起态再重来。
        self.drawer.open();
        // 新表面还没拿到键盘焦点，等合成器把焦点交过来再置位。
        self.focused = false;
        // 呼出瞬间光标先亮着，让人一眼看出搜索框可输入。
        self.panel.caret_on = true;
        // 上次收起前的动作结果不该带回来，每次呼出都从说明状态开始。
        self.notice = None;
        self.hover_row = None;
        self.hover_tile = None;
        self.press_row = None;
        self.press_tile = None;
        self.drag_audio = None;
        self.rows.clear();
        self.tiles.clear();
        // 启动器默认铺全部应用，命中数跟着一起打出来，排查「打开是空的」
        // 时一眼就能看出是没扫到应用还是过滤把它们都筛掉了。
        match self.panel.view {
            View::Launcher => trace(format!(
                "呼出启动器（命中 {} 项，查询 {:?}）",
                self.panel.hits.len(),
                self.panel.launcher.query.text()
            )),
            view => trace(format!("呼出 {} 视图", view.name())),
        }
    }

    /// 收起面板：启动退场动画，表面等这一路跑完再销毁。
    ///
    /// `visible` 立刻置 `false`（后续输入、焦点判定都按「已收起」走），但
    /// 表面留到 [`DrawerTransition::is_gone`] 为真才拆：抽屉要在屏幕上把退场
    /// 演完，中途拆掉就是「闪一下消失」。
    ///
    /// `track_caller` 让日志能写出「到底是谁调用了收起」：只看到收起、
    /// 看不到触发原因时，这一行就是唯一的线索。
    #[track_caller]
    fn hide(&mut self) {
        if self.visible {
            let caller = std::panic::Location::caller();
            trace(format!(
                "收起面板，调用点 {}:{}",
                caller.file(),
                caller.line()
            ));
        }
        // 已经在退场：重复的收起（Esc 连按、焦点抖动）不该把动画重来一遍。
        if self.drawer.is_closing() {
            return;
        }
        self.visible = false;
        self.drawer.close();
        self.focused = false;
        self.hover_row = None;
        self.hover_tile = None;
        self.press_row = None;
        self.press_tile = None;
        self.drag_audio = None;
        self.rows.clear();
        self.tiles.clear();
        self.notice = None;
    }

    /// 指针离开浮层：只清掉悬停，不收起。
    ///
    /// 浮层就是这样：鼠标挪开面板照旧留着，要用户点了别处（或再点一次
    /// 同一个入口）才收起。鼠标一飘就走，反而会误伤
    /// 「想去点面板里另一个位置」的人。
    fn on_leave(&mut self) -> bool {
        self.hover_row.take().is_some() | self.hover_tile.take().is_some()
    }

    /// 把屏幕上的指针坐标换回面板的逻辑坐标。
    ///
    /// 抽屉滑动的整段过程里，整块内容是平移下去的，指针坐标必须把这段位移
    /// 减回去，逻辑坐标才与静止时一致。这样格子位置与命中逻辑一个像素都
    /// 不用改，动画期间点下去仍落在看到的那一格上。
    ///
    /// 只在动画期间修正：停稳在展开态时位移本来就是 0，停稳在收起态时
    /// 面板根本没在屏幕上，两种静止情况都不该动坐标。
    fn local_point(&self, x: f32, y: f32) -> (f32, f32) {
        self.drawer.local_point(x, y, self.drawer_travel())
    }

    /// 抽屉的行程：整个表面高度。
    ///
    /// 与绘制层取同一个量（[`layout::height`]），否则命中换算与画出来的位置
    /// 会差一个阴影的量，滑到一半时点下去就会偏。
    fn drawer_travel(&self) -> f32 {
        layout::height(&self.panel) as f32
    }

    /// 按时间翻转搜索框光标，返回是否发生了变化。
    ///
    /// 面板可见时本来就每 [`TICK_VISIBLE_MS`] 醒一次，这里只借这次唤醒算相位，
    /// 不额外增加唤醒次数。
    fn sync_caret(&mut self, now: Instant) -> bool {
        let lit = caret_lit(now.duration_since(self.shown_at).as_millis());
        if self.panel.caret_on == lit {
            return false;
        }
        self.panel.caret_on = lit;
        true
    }

    /// 输入法下发的一批结果：落到当前视图的搜索框里。
    ///
    /// 预编辑只影响画面，正文变化才要重算结果集——拼写途中每按一个键就把
    /// 选中项弹回第一行，用户会以为方向键失灵。
    fn on_text_input(&mut self, event: &TextInputEvent) -> bool {
        let change = match self.panel.view {
            View::Launcher => apply(&mut self.panel.launcher.query, event),
            View::Clipboard => apply(&mut self.panel.clipboard.query, event),
            View::Start => apply(&mut self.panel.start.query, event),
            _ => Change::None,
        };
        match change {
            Change::None => false,
            Change::Preedit => true,
            Change::Text => {
                match self.panel.view {
                    View::Launcher => {
                        self.panel.launcher.selected = 0;
                        self.panel.launcher.scroll = 0.0;
                        self.panel.refilter(&self.entries);
                    }
                    View::Clipboard => {
                        self.panel.clipboard.selected = 0;
                        self.panel.clipboard.offset = 0;
                        self.panel.clipboard.refilter();
                    }
                    View::Start => {
                        self.panel.start.selected = 0;
                        self.panel.start.scroll = 0.0;
                        self.panel.refilter_start(&self.entries);
                    }
                    _ => {}
                }
                // 结果集换了，指针底下的那一行已经不是原来那条。
                self.hover_row = None;
                true
            }
        }
    }

    /// 开始菜单底栏电源键占用的行槽位下标，与绘制层算出的位置一致。
    fn start_power_slot(&self) -> usize {
        match (self.panel.start.power_menu, self.panel.start.searching()) {
            (true, _) => layout::start_power_rows().len(),
            (false, true) => layout::start_rows(
                self.panel.start.hits.len(),
                self.panel.start.scroll,
            )
            .len(),
            (false, false) => 0,
        }
    }

    /// 当前视图可悬停的结果行数，与绘制层的行数保持一致。
    fn row_count(&self) -> usize {
        match self.panel.view {
            View::Launcher => layout::result_rows(
                self.panel.hits.len(),
                self.panel.launcher.scroll,
            )
            .len(),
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
            // 末尾多留一个槽位给底栏的电源键，绘制层按下标取它的反馈进度。
            View::Start if self.panel.start.power_menu => {
                layout::start_power_rows().len() + 1
            }
            // 搜索状态是结果行；未搜索时网格走磁贴槽位，行槽位只留给电源键。
            View::Start if self.panel.start.searching() => {
                layout::start_rows(
                    self.panel.start.hits.len(),
                    self.panel.start.scroll,
                )
                .len()
                    + 1
            }
            View::Start => 1,
            // 日历只有翻月按钮两个可悬停目标，日期格不参与反馈。
            View::Calendar => 2,
            View::Network => match self.panel.net_stage() {
                // 行数与表单当前的分配方式绑定：自动只有三行，手动六行。
                NetStage::Address => self
                    .panel
                    .net_edit
                    .as_ref()
                    .map(|edit| edit.rows().len())
                    .unwrap_or(0),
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
        // 缩放期间指针坐标要先换回逻辑坐标，下面的命中才与静止时一致。
        let (x, y) = self.local_point(x, y);
        // 拖动中的音量滑块按横坐标连续取值；先处理它，免得下面的悬停判断
        // 因为「行号没变」直接返回，拖动就跟不上指针。
        let dragged = self.drag_audio_to(x);
        let shape =
            Shape::from_bar(self.bar.island_radius, self.bar.chip_radius);
        let (row, tile) = match paint::hit_test(&self.panel, shape, x, y) {
            Click::Row(index)
            | Click::Power(index)
            | Click::Wall(index)
            | Click::StartRow(index)
            | Click::StartPowerRow(index) => (Some(index), None),
            Click::Tile(index) | Click::StartTile(index) => (None, Some(index)),
            // 翻月按钮与底栏电源键同样吃悬停反馈，槽位与绘制层一致。
            Click::PrevMonth => (Some(0), None),
            Click::NextMonth => (Some(1), None),
            Click::StartPower => (Some(self.start_power_slot()), None),
            _ => (None, None),
        };
        if row == self.hover_row && tile == self.hover_tile {
            return dragged;
        }
        self.hover_row = row;
        self.hover_tile = tile;
        true
    }

    /// 拖动中的音量滑块按指针横坐标取值，返回是否变了。
    ///
    /// 拖动期间只做「乐观更新」：`wpctl set-volume` 调完就把内存里的百分比
    /// 改掉，不顺手回读。回读一次要起两个 `wpctl` 进程，每个移动事件都来
    /// 一遍，拖一下就卡成幻灯片；真实值在松手时回读一次即可。
    fn drag_audio_to(&mut self, x: f32) -> bool {
        let Some(row) = self.drag_audio else {
            return false;
        };
        if self.panel.view != View::Audio {
            return false;
        }
        let device = self.panel.audio.device(row);
        if !device.available {
            return false;
        }
        // 比例必须按拇指实际能到的范围换算：轨道两端各让出一个拇指半径，
        // 直接用整条轨道算的话，鼠标拖到端点时拇指还差一个半径才到位。
        let track = layout::audio_track(row);
        let ratio = hit::hit_slider_value(track, x);
        let percent = (ratio * 100.0).round() as u8;
        // 百分比是整数，指针挪动大半行才会变一次：只在真的变了才排队。
        if device.percent == percent {
            return false;
        }
        // 丢掉还在路上的后台采集：它带的是拖动开始前的值，回来就会把
        // 滑块拽回去，看起来像「拖不动」。
        self.audio_task = None;
        self.panel.audio_loading = false;
        // 滑块当场跟着指针走，`wpctl` 丢给后台：一次 20ms 压在帧里就是卡顿。
        let slot = match row {
            0 => &mut self.panel.audio.sink,
            _ => &mut self.panel.audio.source,
        };
        slot.percent = percent;
        let _ = audio_writer().send(AudioWrite::Volume { row, percent });
        let label = AudioState::label(row);
        let message = match device.muted {
            true => format!("{label}：已静音"),
            false => format!("{label}：{percent}%"),
        };
        self.set_notice(message);
        true
    }

    /// 指针按下：记录按下的目标，供松手时清除。
    fn on_press(&mut self, button: PointerButton, x: f32, y: f32) {
        if button != PointerButton::Left {
            return;
        }
        // 与移动一样先换回逻辑坐标，按下与悬停才落在同一格上。
        let (x, y) = self.local_point(x, y);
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
            Click::PrevMonth => {
                self.press_row = Some(0);
                self.press_tile = None;
            }
            Click::NextMonth => {
                self.press_row = Some(1);
                self.press_tile = None;
            }
            Click::StartPower => {
                self.press_row = Some(self.start_power_slot());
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
        // 按在音量行的滑块轨道上就开始拖动：之后移动事件按横坐标连续取值，
        // 而不是只在按下那一瞬间取一次（那正是「只能点不能拖」的原因）。
        self.drag_audio = match paint::hit_test(&self.panel, shape, x, y) {
            Click::Row(index) if self.panel.view == View::Audio => Some(index),
            _ => None,
        };
    }

    /// 指针松手：清掉按下状态。
    ///
    /// 这里故意不回读：滑块上的值就是刚才排进队列的最后一个值，而回读要和
    /// 后台写入抢时序——写入还没落地时读回来的是上一格，滑块会自己往回跳
    /// 一下，比不回读更糟。真实状态在下次打开音量视图时读。
    fn on_release(&mut self) -> bool {
        let dragged = self.drag_audio.take().is_some();
        self.press_row.take().is_some()
            | self.press_tile.take().is_some()
            | dragged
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

    /// 起一个后台线程向 `yld` 取一次状态快照。
    ///
    /// 同步取会把面板主循环拖住：`yld` 正卡在壁纸生成或剪贴板上时，客户端
    /// 等应答最长 30 秒，面板就是 30 秒不动。放到线程里跑，主循环永远不等。
    fn refresh_status(&mut self) {
        let (sender, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let quick = match yl_ipc::transport::send_request(&Request::Status)
            {
                Ok(Response::Status(status)) => Ok(Quick::from_status(&status)),
                Ok(_) => Err(String::from("状态应答类型不符")),
                Err(error) => Err(error.to_string()),
            };
            let _ = sender.send(quick);
        });
        self.status_task = Some(StatusTask { result });
    }

    /// 收后台取回的状态；返回是否处理了结果。
    fn poll_status(&mut self) -> bool {
        let quick = match self.status_task.as_ref() {
            None => return false,
            Some(task) => match task.result.try_recv() {
                Ok(quick) => quick,
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.status_task = None;
                    return true;
                }
            },
        };
        self.status_task = None;
        match quick {
            Ok(quick) => {
                self.quick = quick;
                // 结果一到就把磁贴进度直接落到真实状态：呼出时显示的可能是
                // 上一次的快照，晚到的更新不该让磁贴「自己滑一下」。
                self.reset_tile_active();
            }
            Err(error) => {
                eprintln!("[yl-panel] 读取守护状态失败：{error}")
            }
        }
        true
    }

    /// 起一个后台线程读音量状态。
    ///
    /// `wpctl` 正常只要几毫秒，但音频服务卡住时会一直等 socket；主循环不能
    /// 陪它一起等，否则界面与 IPC 全停。
    ///
    /// 上一次采集还没回来时直接跳过：连续切视图会连着起好几个线程，每个都
    /// 打两次 `wpctl`，结果还互相覆盖。等前一次回来就够了，它读的就是当前值。
    fn refresh_audio(&mut self) {
        self.spawn_audio_read(true);
    }

    fn spawn_audio_read(&mut self, loading: bool) {
        if self.audio_task.is_some() {
            return;
        }
        let (sender, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let audio = AudioState {
                sink: audio::read(audio::SINK),
                source: audio::read(audio::SOURCE),
            };
            let _ = sender.send(audio);
        });
        self.audio_task = Some(AudioTask { result });
        self.panel.audio_loading = loading;
    }

    /// 收后台采集的音量状态；返回是否处理了结果。
    fn poll_audio(&mut self) -> bool {
        let audio = match self.audio_task.as_ref() {
            None => return false,
            Some(task) => match task.result.try_recv() {
                Ok(audio) => audio,
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.audio_task = None;
                    self.panel.audio_loading = false;
                    return true;
                }
            },
        };
        self.audio_task = None;
        self.panel.audio = audio;
        self.panel.audio_loading = false;
        true
    }

    /// 起一个后台线程读网卡与地址快照。
    ///
    /// 只在打开网络视图时取一次：地址会随 DHCP 续租变，面板不该拿着旧快照。
    /// 采集期间先把标记立起来，视图画「正在读取」，而不是把上一次的快照当
    /// 成当前状态。
    fn refresh_network(&mut self) {
        let (sender, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(net::read());
        });
        self.net_task = Some(NetTask { result });
        self.panel.net_loading = true;
    }

    /// 收后台采集的网络快照；返回是否处理了结果。
    fn poll_net(&mut self) -> bool {
        let net = match self.net_task.as_ref() {
            None => return false,
            Some(task) => match task.result.try_recv() {
                Ok(net) => net,
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.net_task = None;
                    self.panel.net_loading = false;
                    return true;
                }
            },
        };
        self.net_task = None;
        self.panel.net = net;
        self.panel.net_loading = false;
        true
    }

    /// 改音量：本地先算好新值，写入排队给后台。
    ///
    /// 说明行是唯一的用户可见反馈：终端日志用户看不到，滑块自己动一下又
    /// 容易被当成「没生效」。这里不再同步回读——两个 `wpctl` 要 40ms，
    /// 滚一格轮子就卡一下，比数字慢半拍更难接受。
    fn set_audio(&mut self, row: usize, percent: Option<u8>, delta: i32) {
        let label = AudioState::label(row);
        let device = self.panel.audio.device(row);
        if !device.available {
            self.set_notice(format!("{label}：没有可用的音频服务"));
            return;
        }
        let next = match percent {
            Some(value) => value,
            None => (i32::from(device.percent) + delta).clamp(0, 100) as u8,
        };
        let slot = match row {
            0 => &mut self.panel.audio.sink,
            _ => &mut self.panel.audio.source,
        };
        slot.percent = next;
        let _ = audio_writer().send(AudioWrite::Volume { row, percent: next });
        let message = match device.muted {
            true => format!("{label}：已静音"),
            false => format!("{label}：{next}%"),
        };
        self.set_notice(message);
    }

    /// 切换某一行设备的静音。
    fn toggle_audio_mute(&mut self, row: usize) {
        let label = AudioState::label(row);
        let device = self.panel.audio.device(row);
        if !device.available {
            self.set_notice(format!("{label}：没有可用的音频服务"));
            return;
        }
        let muted = !device.muted;
        let slot = match row {
            0 => &mut self.panel.audio.sink,
            _ => &mut self.panel.audio.source,
        };
        slot.muted = muted;
        let _ = audio_writer().send(AudioWrite::Mute { row });
        let message = match muted {
            true => format!("{label}：已静音"),
            false => format!("{label}：已取消静音"),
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
        let rows = (value / AXIS_NOTCH * WHEEL_ROWS)
            .clamp(-MAX_WHEEL_ROWS, MAX_WHEEL_ROWS);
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
                            // 光标停在分段控件上时，回车只是切换分配方式；
                            // 停在字段行才是「应用」。Win11 的编辑页也是这个
                            // 分工，不会在选自动/手动时顺手把配置写下去。
                            NetStage::Address => {
                                match self.panel.net_edit.as_ref() {
                                    Some(edit)
                                        if edit.field == NetField::Mode =>
                                    {
                                        if let Some(edit) =
                                            self.panel.net_edit.as_mut()
                                        {
                                            edit.toggle_mode();
                                        }
                                    }
                                    _ => apply_net_edit(self),
                                }
                            }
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
                // 分段控件上左右键就是选段：左自动、右手动。字段行里的左右
                // 键没有意义，直接吞掉，免得切到别的视图上去。
                Some(NamedKey::Left)
                    if self.panel.view == View::Network
                        && self.panel.net_edit.is_some() =>
                {
                    if let Some(edit) = self.panel.net_edit.as_mut() {
                        if edit.field == NetField::Mode {
                            edit.set_mode(IpMode::Auto);
                        }
                    }
                    true
                }
                Some(NamedKey::Right)
                    if self.panel.view == View::Network
                        && self.panel.net_edit.is_some() =>
                {
                    if let Some(edit) = self.panel.net_edit.as_mut() {
                        if edit.field == NetField::Mode {
                            edit.set_mode(IpMode::Manual);
                        }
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
                    match (
                        self.panel.start.searching(),
                        self.panel.start.power_menu,
                    ) {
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
                    match (
                        self.panel.start.searching(),
                        self.panel.start.power_menu,
                    ) {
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
                        edit.cycle_field();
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
        // 点击与悬停、按下用同一份坐标修正，动画期间三者才不会各点各的格。
        let (x, y) = self.local_point(x as f32, y as f32);
        match paint::hit_test(
            &self.panel,
            Shape::from_bar(self.bar.island_radius, self.bar.chip_radius),
            x,
            y,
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
                        // 与拖动共用同一套换算：点击位置换算出的音量，拇指
                        // 正好落在指针下方，而不是整体偏一个半径。
                        let track = layout::audio_track(position);
                        let ratio = hit::hit_slider_value(track, x);
                        let percent = (ratio * 100.0).round() as u8;
                        self.set_audio(position, Some(percent), 0);
                    }
                    // 点某块网卡 = 无线展开热点、有线进改地址表单；表单里
                    // 点行 = 挪光标；热点列表里点行 = 选中并尝试连接。
                    View::Network => match self.panel.net_stage() {
                        // 表单里点行 = 挪光标；点在分段控件上则按左右半区
                        // 直接选中自动或手动，和 Win11 的分段控件一致。
                        NetStage::Address => {
                            if let Some(edit) = self.panel.net_edit.as_mut() {
                                if position == 0 {
                                    let seg = layout::net_form_segment();
                                    let mode = match x < seg.center_x() {
                                        true => IpMode::Auto,
                                        false => IpMode::Manual,
                                    };
                                    edit.set_mode(mode);
                                } else {
                                    edit.select(position);
                                }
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
                    let index = first_row * START_COLS + position;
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

/// 按键门控：把「自动重复」挡在面板外面。
///
/// 按住一个键时，合成器会以约 25Hz 连续重发「按下」直到收到「松开」。
/// 这类重复对文字键、退格、方向键正是用户要的（连续输入、连续删除、连续
/// 移动），但 Esc / 回车 / Tab 是一次性命令：按住不放只会变成「一秒关掉
/// 二十次面板」或「一秒打开二十个应用」。所以只对这三个键做去重。
///
/// 跨表面记录没有意义：面板收起时表面随即销毁，之后那次「松开」根本不会
/// 送到我们这里，按住的键会永远留在记录里，Esc 从此失效。所以每次拿到
/// 键盘焦点都清空一次，一个表面之内只记一个会话的按键。
#[derive(Default)]
struct KeyGate {
    /// 已经按下、还没松开的命令键。
    held: Vec<u32>,
}

impl KeyGate {
    /// 新表面拿到键盘焦点：上一个表面的按键状态作废。
    fn reset(&mut self) {
        self.held.clear();
    }

    /// 这个按键事件是否该交给面板处理。
    fn accept(&mut self, code: u32, pressed: bool) -> bool {
        let named = keymap::named(code);
        if !pressed {
            self.held.retain(|held| *held != code);
            return true;
        }
        if !matches!(
            named,
            Some(NamedKey::Escape | NamedKey::Enter | NamedKey::Tab)
        ) {
            return true;
        }
        if self.held.contains(&code) {
            return false;
        }
        self.held.push(code);
        true
    }
}

fn main_loop() -> Result<(), String> {
    // `yl panel <view>` 在组件未常驻时直接拉起本进程并透传视图名与锚点，
    // 因此首个位置参数就是初始视图，`--right/--top/--screen` 是贴靠点。
    let (view, anchor) = parse_args(std::env::args().skip(1).collect());
    let listener = Listener::spawn(Component::Panel);
    // 标准路径上已经有实例在监听：这次只是「又开了一个进程」，把视图转交
    // 过去然后退出。两层浮层同时存在时各自抓着键盘，焦点会在两者之间来回
    // 跳，表现就是「点一下闪一下」或干脆点不开。
    if !listener.listening() && forward_to_resident(&view, anchor) {
        return Ok(());
    }
    let mut state = PanelApp::new(load_bar());
    // 冷启动就先采一次音频状态：常驻进程在登录时起来，等用户点开音量视图
    // 时这份数据早就在了，不会先看到「正在读取音频设备…」再等两个 wpctl
    // 进程回来。
    state.refresh_audio();
    if let Some(name) = &view {
        state.show(View::from_name(name));
        // 冷启动这一层也要顺手收走状态栏的托盘浮层：它可能正开着，
        // 而两块浮层各自独占键盘。
        dismiss(Component::Bar);
    }
    state.anchor = anchor;
    let mut app = App::connect().map_err(|error| error.to_string())?;
    app.set_wake_fd(listener.wake_fd());

    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    let mut upload = FrameUpload::new();
    let mut engine: Option<TextEngine> = Some(text_engine_for(&state.bar.font));
    // 当前表面是按哪个锚点建的：锚点一换就得重建 layer，margin 是建层时定下的。
    let mut built_anchor: Option<Anchor> = None;
    // 键盘交互级别同样在创建时定死，视图换了就得重建。
    let mut built_keyboard: Option<Keyboard> = None;
    // 按键去重门控跨表面存活：按住的那个键在换表面后仍然是按住的。
    let mut keys = KeyGate::default();
    let mut dirty = true;
    // 上一轮是否可见：用来在「刚收起」的那一轮补采一次音频状态。
    let mut was_visible = false;
    // 上一帧是否真的提交出了内容：动画节拍靠它判断有没有帧在等上屏。
    let mut committed = true;

    loop {
        let now = Instant::now();
        // 面板刚收起：趁空闲把音频状态采一次，下次打开音量视图直接是值，
        // 不用先画「正在读取」再等结果。收起时只采一次，不做常驻轮询。
        if was_visible && !state.visible {
            state.refresh_audio();
        }
        // 进退场要通知状态栏：它看不到这块表面的抽屉动画，靠这条消息才能
        // 把被挂载的那块岛屿跟着收成实心，收起后再放回玻璃。
        if was_visible != state.visible {
            notify_bar_attach(state.visible, state.anchor);
        }
        was_visible = state.visible;
        // 说明行到点自动消失；可见时的 200ms 兜底唤醒足够让它及时清掉。
        dirty |= state.expire_notice(now);
        // 后台热点扫描与连接的结果：200ms 兜底唤醒足够及时收下，不必单开唤醒。
        dirty |= state.poll_wifi_scan();
        dirty |= state.poll_wifi();
        dirty |= state.poll_net();
        dirty |= state.poll_audio();
        dirty |= state.poll_status();
        // 可见时顺手推进光标相位，灭掉的那一下要重绘才看得见。
        if state.visible {
            dirty |= state.sync_caret(now);
        }
        let feedback_animating = state.sync_feedback(now);
        // 弹层的进退场同样要按帧推进：收敛后 `sync` 返回 false，主循环回到
        // 事件阻塞，静止时一次重绘都不做。
        let drawer_animating = state.drawer.sync(now);
        let animating = feedback_animating | drawer_animating;
        // 反馈动画跟着合成器节拍走：上一帧提交过就等它回报上屏再画下一帧，
        // 没提交出内容时退回定时器节拍，避免空转。
        let timeout = match (animating, state.visible, committed) {
            (true, _, true) => app.frame_wait(surface, TICK_ANIM_MS),
            (true, _, false) => TICK_ANIM_MS,
            (false, true, _) => TICK_VISIBLE_MS,
            (false, false, _) => TICK_HIDDEN_MS,
        };
        // 长按重复的时刻由 `App::pump` 自己压短等待，这里不用再管。
        let events = app.pump(timeout).map_err(|error| error.to_string())?;

        for request in listener.poll() {
            trace(format!("收到指令 {request:?}"));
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
                    // 与贴靠入口同一条规矩：再点一次就收起。M3 菜单由触发它
                    // 的控件负责开关，第二次点击就是关闭，不必再去点别处。
                    if state.visible && state.panel.view == target {
                        trace("同一入口再点一次，按 transient 语义收起");
                        state.hide();
                        dirty = true;
                        continue;
                    }
                    eprintln!("[yl-panel] 显示 {} 视图", target.name());
                    state.anchor = None;
                    state.show(target);
                    // 状态栏的托盘浮层可能正开着：请它收起，否则两块浮层
                    // 叠在一起，后出现的这块可能拿不到键盘焦点。
                    dismiss(Component::Bar);
                    dirty = true;
                }
                ComponentRequest::ShowAnchored { view, anchor } => {
                    let target = View::from_name(&view);
                    // 同一个入口再点一次就是收起：M3 菜单由触发它的控件负责
                    // 开关，用户不必为了关掉它去点别的窗口。
                    if state.visible && state.panel.view == target {
                        trace("同一入口再点一次，按 transient 语义收起");
                        state.hide();
                        dirty = true;
                        continue;
                    }
                    eprintln!(
                        "[yl-panel] 显示 {} 视图，贴靠中线 {}，顶部 {}",
                        target.name(),
                        anchor.center,
                        anchor.top
                    );
                    state.anchor = Some(anchor);
                    state.show(target);
                    dismiss(Component::Bar);
                    dirty = true;
                }
                ComponentRequest::Hide => {
                    trace("收到 Hide 指令");
                    // 走退场动画，不直接销毁表面。
                    state.hide();
                    dirty = true;
                }
                ComponentRequest::Quit => return Ok(()),
                // 附着状态是面板发给状态栏的，自己收到时没有含义。
                ComponentRequest::Attach { .. } => {}
                ComponentRequest::Ping => {}
            }
        }

        for event in &events {
            // 指针移动一秒能来上百条，开了 trace 也会把有用的事件淹掉。
            if !matches!(
                event,
                Event::Input {
                    event: yl_wayland::types::InputEvent::PointerMotion { .. },
                    ..
                }
            ) {
                trace(format!("事件 {event:?}"));
            }
            match event {
                Event::Configured { id, width, height }
                    if Some(*id) == surface =>
                {
                    trace(format!("表面配置为 {width}x{height}"));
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
                    trace("表面被合成器关闭");
                    surface = None;
                    park_engine(&mut engine, &mut frame);
                    // 表面没了，绑定跟着作废：合成器那边已经一起销毁，不必再发解绑。
                    state.text.forget();
                    // 表面没了就必须同步收起状态。否则 `visible` 还留着 true，
                    // 下一次点同一入口会命中「再点一次就收起」分支：用户点一下
                    // 什么都没出现（因为表面本来就不存在），看起来就是点不开。
                    state.hide();
                    dirty = true;
                }
                // 键盘焦点交过来了：从这一刻起「焦点被拿走」才是用户操作。
                Event::FocusGained { id } if Some(*id) == surface => {
                    trace("拿到键盘焦点");
                    state.focused = true;
                    // 上一个表面的按键状态到这里作废：它收起时表面已销毁，
                    // 那次「松开」不会再来，留着会让 Esc 永久失效。
                    keys.reset();
                }
                // 用户点到别处，键盘焦点被别的窗口拿走，这时收起，而不是留
                // 在屏幕上等 Esc。
                Event::FocusLost { id } if Some(*id) == surface => {
                    // 没握过焦点时的 `FocusLost` 是表面映射阶段的重分配
                    // 噪声：面板还没出现就收到一条，不能当成用户操作，
                    // 否则一点图标就闪一下没了。
                    let had = std::mem::take(&mut state.focused);
                    trace(format!(
                        "焦点被拿走，此前握有焦点={had}，距呼出 {:.1}ms",
                        state.shown_at.elapsed().as_secs_f64() * 1000.0
                    ));
                    if had {
                        state.hide();
                        dirty = true;
                    }
                }
                Event::Input {
                    id,
                    event: InputEvent::Key { code, pressed },
                } if Some(*id) == surface => {
                    if keys.accept(*code, *pressed) {
                        dirty |= state.on_key(*code, *pressed);
                    } else {
                        trace(format!(
                            "忽略按键：code={code}，按下={pressed}，自动重复或卡键"
                        ));
                    }
                }
                // 输入法结果：只有可见时才该落到搜索框上，退场期间按 Esc 之类
                // 触发的上屏不该改写一个正在消失的面板。
                Event::TextInput { id, event } if Some(*id) == surface => {
                    trace(format!("输入法事件 {event:?}"));
                    if state.visible {
                        dirty |= state.on_text_input(event);
                        trace(format!(
                            "搜索词={:?} 光标={}",
                            state.panel.launcher.query.text(),
                            state.panel.launcher.query.caret()
                        ));
                    }
                }
                // 退场期间表面还在，但指针已经不该再操作面板：命中只会落到
                // 一块正在消失的内容上。这里只认「可见」时的指针事件，与
                // 托盘浮层收起时的处理一致。
                Event::Input {
                    id,
                    event: InputEvent::PointerMotion { x, y },
                } if Some(*id) == surface && state.visible => {
                    dirty |= state.on_move(*x as f32, *y as f32);
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerAxis { value },
                } if Some(*id) == surface && state.visible => {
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
                } if Some(*id) == surface && state.visible => {
                    trace(format!(
                        "指针{}：按键={button:?} 坐标={x},{y}",
                        if *pressed { "按下" } else { "松开" }
                    ));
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

        // 收起后表面要留到退场动画跑完：弹层还没缩回去就把表面拆掉，
        // 屏幕上看到的是「整块闪一下消失」，而不是退场。表面已经被合成器
        // 关掉时没东西可演，直接按收起处理。
        if !state.visible && (surface.is_none() || !state.drawer.is_animating())
        {
            if let Some(id) = surface.take() {
                trace("面板已收起，销毁表面");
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
            trace(format!(
                "重建表面：{}x{}，锚点={:?}，键盘={keyboard:?}",
                layout::surface_width(),
                wanted,
                state.anchor
            ));
            let created = create_layer(
                &mut app,
                &state.bar,
                wanted,
                state.anchor,
                keyboard,
            )?;
            trace(format!("表面已建好：{created}"));
            surface = Some(created);
            // 新表面要重新等合成器把键盘焦点交过来。
            state.focused = false;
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
        state.cursor = paint::draw(
            frame,
            &state.bar,
            &state.panel,
            &state.entries,
            &state.quick,
            &state.rows,
            &state.tiles,
            state.tile_active.values(),
            state.notice_text(now),
            &state.drawer,
        );
        let Some(id) = surface else {
            continue;
        };
        // 搜索框在就向合成器申请文本输入，收起来就解绑：不解绑的话输入法
        // 会以为用户还在打字，候选窗一直挂在屏幕上。
        let cursor = match (state.visible, state.focused) {
            (true, true) => state.cursor.map(cursor_rect),
            _ => None,
        };
        trace(format!(
            "文本输入绑定：光标={cursor:?}，协议可用={}，表面={id:?}",
            app.supports_text_input()
        ));
        state.text.bind(&mut app, id, cursor);
        let width = frame.canvas.width();
        let height = frame.canvas.height();
        // 脏区为空说明这一帧与上一帧完全一致：不提交，合成器那边什么都不做。
        // 只把真正变化的那几行转成预乘像素，直接写进共享内存。
        let area = upload.dirty(&frame.canvas);
        committed = area.is_some();
        if let Some(area) = area {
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
        dirty = false;
    }
}

/// 建一个浮层：有锚点时贴边，没有时交给合成器居中。
///
/// 横向把面板中线对准锚点记的目标中线：点哪个图标，面板就从哪个图标正
/// 下方掉出来，和 Win11 / macOS / DMS 的状态栏弹出位置一致。
fn create_layer(
    app: &mut App,
    bar: &BarFile,
    height: u32,
    anchor: Option<Anchor>,
    keyboard: Keyboard,
) -> Result<SurfaceId, String> {
    let width = layout::surface_width();
    let options = match anchor {
        Some(anchor) => {
            let left = clamp_left(anchor, width);
            LayerOptions::panel_at_left(
                width,
                height,
                left,
                anchored_margin_top(anchor.top, bar),
            )
        }
        None => LayerOptions::panel(width, height),
    };
    app.create_layer(&options.with_keyboard(keyboard))
        .map_err(|error| error.to_string())
}

/// 锚点给的是面板本体上缘的屏幕坐标，layer 边距却不是从屏幕顶缘量起的。
///
/// 状态栏报了 exclusive zone 之后，合成器先把它连同栏自己的边距一起从
/// 可用区里切走（见 [`BarFile::usable_inset`]），再按 layer 的边距往里摆。
/// 于是同一个 3px 边距，浮层会整体比应用窗口多缩进一整个栏厚，和状态栏
/// 之间凭空多出一道几十像素的空档——这正是「设成 3px 却像隔了 30px」的
/// 来源。这里把切口减掉，本体上缘才真正落在锚点要的位置。
///
/// 表面顶部不再为投影留白（[`layout::SHADOW_TOP`]），因此不用再补那一圈。
fn anchored_margin_top(top: i32, bar: &BarFile) -> i32 {
    (top - bar.usable_inset() - layout::SHADOW_TOP as i32).max(0)
}

/// 视图该用哪种键盘交互。
///
/// 一律独占键盘：M3 菜单弹出时直接接管键盘，Esc 立刻生效，
/// Tab 能走遍弹层里的控件。更关键的是，只有独占键盘，
/// 「焦点被拿走」才是确定的用户动作——点别的窗口才会拿走焦点，指针划过
/// 状态栏不会。按需抓取（`OnDemand`）做不到这一点：合成器会在映射阶段
/// 自行重分配焦点，面板刚出现就收到一条 `FocusLost`，看起来就是闪一下。
fn keyboard_for(_panel: &Panel) -> Keyboard {
    Keyboard::Exclusive
}

/// 把面板左缘夹进屏幕：面板比屏幕还宽或图标贴着边缘时，宁可让面板贴住
/// 屏幕边，也不能让半截跑到屏幕外。
///
/// 锚点记的是目标中线，先减半个面板宽得到左缘，再夹进 `0..屏幕宽-面板宽`。
fn clamp_left(anchor: Anchor, width: u32) -> i32 {
    let max = (anchor.screen - width as i32).max(0);
    (anchor.center - width as i32 / 2).clamp(0, max)
}

/// 解析命令行：位置参数是视图名，`--center/--top/--screen` 组成贴靠点。
///
/// 三个数缺一不可：只给一部分算不出完整锚点，按居中处理更安全。
fn parse_args(args: Vec<String>) -> (Option<String>, Option<Anchor>) {
    let mut view = None;
    let mut center = None;
    let mut top = None;
    let mut screen = None;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--center" => center = iter.next().and_then(|v| v.parse().ok()),
            "--top" => top = iter.next().and_then(|v| v.parse().ok()),
            "--screen" => screen = iter.next().and_then(|v| v.parse().ok()),
            other if !other.starts_with("--") && view.is_none() => {
                view = Some(other.to_string());
            }
            _ => {}
        }
    }
    let anchor =
        center
            .zip(top)
            .zip(screen)
            .map(|((center, top), screen)| Anchor {
                center,
                top,
                screen,
            });
    (view, anchor)
}

/// 诊断埋点：给每一次状态切换打上「距进程启动」的毫秒数。
///
/// 「点一下闪一下」有三个互斥的可能：点击根本没到面板、面板被收起、表面被
/// 重建。三件事都在这里留痕，复现一次就能从时间轴读出是哪一条，而不是再
/// 改一次代码去赌。
///
/// 默认关闭，需要复现时用 `YL_PANEL_TRACE=1 yl-panel launcher` 打开：面板是
/// 常驻进程，日志由 niri 的 `spawn-at-startup` 重定向进文件，一直开着会把
/// 磁盘写满。
fn trace(message: impl std::fmt::Display) {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ENABLED.get_or_init(|| std::env::var_os("YL_PANEL_TRACE").is_some()) {
        return;
    }
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let elapsed = START.get_or_init(Instant::now).elapsed();
    eprintln!(
        "[yl-panel][trace {:>7.1}ms] {message}",
        elapsed.as_secs_f64() * 1000.0
    );
}

/// 把面板的进退场告诉状态栏。
///
/// 状态栏看不到另一块表面上的抽屉动画，只能靠这条消息决定什么时候把被
/// 挂载的那块岛屿收成实心。状态栏没在跑时这条消息没有意义，失败就当没有。
fn notify_bar_attach(attached: bool, anchor: Option<Anchor>) {
    let request = ComponentRequest::Attach { attached, anchor };
    if let Err(error) =
        yl_ipc::transport::send_component_now(Component::Bar, &request)
    {
        trace(format!("附着状态没能送到状态栏：{error}"));
    }
}

/// 把这次启动的视图转交给已经在跑的实例；返回是否交接成功。
///
/// 只有带着视图参数的启动才有意义：不带参数的那份是 `spawn-at-startup`
/// 拉起的常驻实例，重复启动时直接退出，不能再让屏幕上冒出一块面板。
fn forward_to_resident(view: &Option<String>, anchor: Option<Anchor>) -> bool {
    let Some(name) = view else {
        return true;
    };
    let request = match anchor {
        Some(anchor) => ComponentRequest::ShowAnchored {
            view: name.clone(),
            anchor,
        },
        None => ComponentRequest::Show { view: name.clone() },
    };
    // 转交失败说明对端其实连不上（例如 socket 权限不对），这时不能什么都不
    // 显示，还是自己开一层浮层，至少点得开。转交本身是单向的：本进程接下来
    // 就退出，没有理由再等一份用不到的应答。
    match yl_ipc::transport::send_component_now(Component::Panel, &request) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("[yl-panel] 转交失败：{error}");
            false
        }
    }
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

/// 进入某块网卡的 IP 设置页。
///
/// 先问 NetworkManager 这条连接的现有配置（自动还是手动、地址网关 DNS），
/// 读不到才退回网卡上的实时地址与路由表里的网关：预填出来的表才是「现在
/// 是什么」，而不是一张让人猜的空表。
fn begin_net_edit(app: &mut PanelApp, index: usize) {
    let Some(iface) = app.panel.net.interfaces.get(index) else {
        app.set_notice(String::from("没有可配置的网卡"));
        return;
    };
    let live = iface
        .addrs
        .iter()
        .find(|addr| addr.family == net::Family::V4)
        .map(|addr| addr.text.clone());
    let live_gateway = iface.gateway.clone();
    let connection = iface.connection.clone();
    let name = iface.name.clone();
    let settings = connection
        .as_deref()
        .and_then(net::settings)
        .unwrap_or_default();
    app.panel.net_edit = Some(NetEdit::new(
        index,
        &settings,
        live.as_deref(),
        live_gateway.as_deref(),
    ));
    app.set_notice(format!("正在配置 {name}"));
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
    let result = {
        let address = edit.address();
        let dns = edit.dns();
        let change = net::IpChange {
            automatic: edit.mode == IpMode::Auto,
            address: &address,
            gateway: &edit.gateway,
            dns: &dns,
        };
        net::apply(&connection, &change)
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> PanelApp {
        PanelApp::new(load_bar())
    }

    #[test]
    fn start_menu_surfaces_follow_the_global_alpha() {
        // 面板底板是抽屉层，内层卡片、搜索框与选中胶囊必须跟着同一个透明度
        // 变淡：它们曾经直接吃令牌原色，滑轨压到 0.4 时整块菜单还是实心的。
        let mut bar = load_bar();
        bar.bar_alpha = 0.4;
        let app = PanelApp::new(bar);
        let window = (0.4_f64 * 255.0).round() as u8;
        assert_eq!(app.tokens.window.a, window);
        for surface in [
            app.tokens.surface_low,
            app.tokens.surface_container,
            app.tokens.surface_high,
            app.tokens.surface_highest,
            app.tokens.primary_container,
        ] {
            assert!(surface.a < window, "内层表面必须比窗口薄：{surface:?}");
            assert!(surface.a > 0, "内层表面不能薄到看不见：{surface:?}");
        }
    }

    #[test]
    fn args_carry_view_and_anchor() {
        let args = [
            "quick", "--center", "960", "--top", "48", "--screen", "1920",
        ]
        .iter()
        .map(|value| value.to_string())
        .collect();
        let (view, anchor) = parse_args(args);
        assert_eq!(view.as_deref(), Some("quick"));
        assert_eq!(
            anchor,
            Some(Anchor {
                center: 960,
                top: 48,
                screen: 1920,
            })
        );
    }

    #[test]
    fn incomplete_anchor_falls_back_to_centering() {
        let args = ["launcher", "--center", "40"]
            .iter()
            .map(|value| value.to_string())
            .collect();
        let (view, anchor) = parse_args(args);
        assert_eq!(view.as_deref(), Some("launcher"));
        assert_eq!(anchor, None);
    }

    #[test]
    fn panel_center_follows_the_icon_and_stays_on_screen() {
        let width = layout::surface_width();
        // 中线对得上：面板左右各让出半个宽度，正好把中线压在图标中线上。
        let anchor = Anchor {
            center: 1400,
            top: 48,
            screen: 1920,
        };
        assert_eq!(clamp_left(anchor, width), 1400 - width as i32 / 2);
        // 靠右的图标：夹在屏幕内，右缘贴住屏幕右缘。
        let anchor = Anchor {
            center: 1910,
            top: 48,
            screen: 1920,
        };
        assert_eq!(clamp_left(anchor, width), 1920 - width as i32);
        // 开始按钮贴着左缘：夹到 0，等于左缘对齐。
        let anchor = Anchor {
            center: 20,
            top: 48,
            screen: 1920,
        };
        assert_eq!(clamp_left(anchor, width), 0);
    }

    #[test]
    fn anchored_surface_lifts_the_exclusive_zone() {
        // 锚点说的是本体上缘的屏幕坐标；layer 边距从可用区切口量起，得把
        // 栏切走的那一圈减掉，本体才真的落在锚点要的位置。
        let bar = load_bar();
        let top = bar.panel_top();
        let margin = anchored_margin_top(top, &bar);
        assert!(margin >= 0);
        // 反推回去：切口 + 边距 + 顶部投影留白，正好是本体上缘。栏的边距
        // 大到目标比切口还高时表面只能贴住切口，本体跟着落在切口上。
        let placed = bar.usable_inset() + margin + layout::SHADOW_TOP as i32;
        assert_eq!(placed, top.max(bar.usable_inset()));
        // 贴着屏幕顶的任务：切口比目标还大，表面只能压到 0，别跑到屏幕外。
        assert_eq!(anchored_margin_top(4, &bar), 0);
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
    fn held_escape_does_not_fire_twice() {
        let mut gate = KeyGate::default();
        // 正常按下立刻生效，之后按住产生的自动重复全部挡掉。
        assert!(gate.accept(1, true));
        for _ in 0..100 {
            assert!(!gate.accept(1, true));
        }
        assert!(gate.accept(1, false));
        assert!(gate.accept(1, true));
    }

    #[test]
    fn new_focus_clears_held_keys() {
        let mut gate = KeyGate::default();
        assert!(gate.accept(1, true));
        assert!(!gate.accept(1, true));
        // 面板收起后表面销毁，那次「松开」永远不会送到；新表面拿到焦点
        // 时必须忘掉旧记录，否则 Esc 从此再也关不掉面板。
        gate.reset();
        assert!(gate.accept(1, true));
    }

    #[test]
    fn held_enter_does_not_fire_twice() {
        let mut gate = KeyGate::default();
        assert!(gate.accept(28, true));
        assert!(!gate.accept(28, true));
        assert!(gate.accept(28, false));
        assert!(gate.accept(28, true));
    }

    #[test]
    fn typing_keeps_auto_repeat() {
        let mut gate = KeyGate::default();
        assert!(gate.accept(30, true));
        // 按住字母键要连续输入，自动重复不能吞。
        assert!(gate.accept(30, true));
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
        let rows = layout::result_rows(
            state.panel.hits.len(),
            state.panel.launcher.scroll,
        );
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
        let rows = layout::result_rows(
            state.panel.hits.len(),
            state.panel.launcher.scroll,
        );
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
        let rows = layout::result_rows(
            state.panel.hits.len(),
            state.panel.launcher.scroll,
        );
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
            layout::result_rows(
                state.panel.hits.len(),
                state.panel.launcher.scroll
            )
            .len()
        );
        state.panel.show(View::Calendar);
        assert_eq!(state.row_count(), 2, "日历只有两个翻月按钮可悬停");
        state.panel.show(View::Clipboard);
        assert_eq!(state.row_count(), 0, "剪贴板为空时没有行");
        state.panel.show(View::Network);
        assert_eq!(state.row_count(), 1, "没有网卡时仍留一行空状态");
    }

    #[test]
    fn hover_reaches_calendar_buttons_and_start_power() {
        let mut state = state();
        state.panel.show(View::Calendar);
        let (prev, next) = layout::cal_buttons();
        assert!(state.on_move(prev.center_x(), prev.center_y()));
        assert_eq!(state.hover_row, Some(0));
        assert!(state.on_move(next.center_x(), next.center_y()));
        assert_eq!(state.hover_row, Some(1));
        assert!(state.on_leave());
        assert_eq!(state.hover_row, None);

        // 网格视图没有结果行，电源键独占槽位 0。
        state.panel.show(View::Start);
        let power = layout::start_power_rect();
        assert!(state.on_move(power.center_x(), power.center_y()));
        assert_eq!(state.start_power_slot(), 0);
        assert_eq!(state.hover_row, Some(0));
    }

    #[test]
    fn show_resets_hover_state() {
        let mut state = state();
        let rows = layout::result_rows(
            state.panel.hits.len(),
            state.panel.launcher.scroll,
        );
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
        let rows = layout::result_rows(
            state.panel.hits.len(),
            state.panel.launcher.scroll,
        );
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
        let rows = layout::result_rows(
            state.panel.hits.len(),
            state.panel.launcher.scroll,
        );
        if rows.is_empty() {
            return;
        }
        let row = rows[0];
        state.on_press(PointerButton::Right, row.center_x(), row.center_y());
        assert_eq!(state.press_row, None, "右键不参与按下反馈");
    }

    #[test]
    fn audio_press_starts_dragging_the_slider() {
        let mut state = state();
        state.panel.show(View::Audio);
        let track = layout::audio_track(1);
        state.on_press(PointerButton::Left, track.center_x(), track.center_y());
        assert_eq!(state.drag_audio, Some(1), "按在音量轨道上应开始拖动");
        assert!(state.on_release(), "松手应结束拖动");
        assert_eq!(state.drag_audio, None);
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
        let rows = layout::result_rows(
            state.panel.hits.len(),
            state.panel.launcher.scroll,
        );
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
    fn hide_starts_an_exit_instead_of_vanishing() {
        let mut state = state();
        state.show(View::Quick);
        // 先推进到进场中途，退场才有东西可演。
        let start = Instant::now();
        let mut now = start;
        for _ in 0..4 {
            now += std::time::Duration::from_millis(16);
            state.drawer.sync(now);
        }
        assert!(state.drawer.is_animating(), "呼出就是一次进场");
        state.hide();
        assert!(!state.visible);
        assert!(state.drawer.is_closing(), "收起只是启动退场");
        assert!(!state.drawer.is_gone(), "表面得留到抽屉推回去");
        // 已经在退场时重复收起不该把动画重来一遍。
        state.hide();
        assert!(state.drawer.is_closing());
    }

    #[test]
    fn drawer_slide_keeps_hits_on_the_same_tile() {
        let mut state = state();
        state.show(View::Quick);
        // 推进到进场中途：内容整体还在表面上边界之外，指针坐标必须把这段
        // 位移减回去。
        let start = Instant::now();
        let mut now = start;
        for _ in 0..4 {
            now += std::time::Duration::from_millis(16);
            state.drawer.sync(now);
        }
        assert!(state.drawer.is_animating(), "这时还在往下滑");
        let travel = state.drawer_travel();
        let offset = state.drawer.offset(travel);
        assert!(
            offset < 0.0 && offset > -travel,
            "半路上应该卡在表面之外：{offset} / {travel}"
        );

        let tile = layout::tiles()[0];
        // 屏幕坐标 = 逻辑坐标 + 位移；命中必须落回同一格。
        let screen_x = tile.center_x();
        let screen_y = tile.center_y() + offset;
        assert!(state.on_move(screen_x, screen_y));
        assert_eq!(state.hover_tile, Some(0), "动画期间不能点错格子");
        state.on_press(PointerButton::Left, screen_x, screen_y);
        assert_eq!(state.press_tile, Some(0));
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
    fn keyboard_always_exclusive() {
        // 浮层弹出即接管键盘：Esc 立刻生效，焦点归属也由合成器确定下来，
        // 「焦点被拿走」才只可能意味着用户点了别的窗口。
        let mut panel = Panel::new(0);
        for view in [
            View::Launcher,
            View::Clipboard,
            View::Start,
            View::Quick,
            View::Audio,
            View::Calendar,
            View::Network,
        ] {
            panel.show(view);
            assert_eq!(
                keyboard_for(&panel),
                Keyboard::Exclusive,
                "{}",
                view.name()
            );
        }
        panel.show(View::Network);
        panel.net_edit = Some(NetEdit::new(
            0,
            &crate::net::IpSettings::default(),
            None,
            None,
        ));
        assert_eq!(keyboard_for(&panel), Keyboard::Exclusive);
    }

    #[test]
    fn focus_state_follows_show_and_hide() {
        let mut state = state();
        state.focused = true;
        state.hide();
        assert!(!state.focused, "收起后不该还认为握着焦点");
        state.visible = true;
        state.show(View::Quick);
        assert!(!state.focused, "新表面要等合成器交回焦点");
    }

    #[test]
    fn poll_status_applies_the_background_result() {
        // 状态读取在后台线程里跑：结果没回来之前主循环不能碰 `quick`，
        // 回来了就要一次落地，并把任务槽清空。
        let mut state = state();
        assert!(!state.poll_status(), "没有任务时不该报告处理过结果");

        let (sender, result) = std::sync::mpsc::channel();
        state.status_task = Some(StatusTask { result });
        assert!(!state.poll_status(), "结果还没到就不该处理");

        sender
            .send(Ok(Quick {
                night: true,
                night_temp: 2700,
                ..Quick::default()
            }))
            .expect("发送应成功");
        assert!(state.poll_status(), "结果到达应报告处理过");
        assert_eq!(state.quick.night_temp, 2700);
        assert!(state.status_task.is_none(), "处理完应清空任务槽");
        assert!(!state.poll_status(), "任务已清空，不该再报告处理过");
    }

    #[test]
    fn pointer_leave_does_not_hide() {
        // 鼠标挪开弹层照旧留着，与 M3 菜单一致。
        let mut state = state();
        state.panel.show(View::Quick);
        state.visible = true;
        state.hover_row = Some(0);
        assert!(state.on_leave(), "清掉悬停要重绘");
        assert!(state.visible, "指针离开不该收起浮层");
    }
}
