//! 面板状态：视图切换、启动器输入、日历翻页。
//!
//! 这一层不碰 Wayland 也不碰绘制，只维护「现在显示什么、选中哪一条」，
//! 因此可以完整单测。绘制与几何计算分别在 [`crate::paint`] 与
//! [`crate::layout`] 里。

use yl_core::audio::Device;
use yl_core::civil::YearMonth;

use crate::desktop::AppEntry;
use crate::fuzzy;
use crate::net::{IpSettings, Network, Wifi};

/// 列表类视图一次能显示多少条结果。
///
/// 结果条数常常超过这个值，所以「选中项」与「可见窗口起点」必须分开存：
/// 前者指向完整结果集，后者只决定从哪一条开始画。两处不能混用下标，否则
/// 键盘选到第 7 条时画面还在画前 6 条，看起来就像方向键失灵。
pub const VISIBLE_ROWS: usize = 6;

/// WiFi 列表一屏能显示几个热点。真源在这里，几何层引用它，两边不会错位。
pub const WIFI_ROWS: usize = 5;

/// 开始菜单「已固定」网格的列数。
pub const START_COLS: usize = 6;

/// 开始菜单网格一屏显示几行。
pub const START_ROWS: usize = 3;

/// 开始菜单搜索结果的可见行数。
///
/// 与网格一屏同高（5 × 56 = 3 × 88 + 2 × 8 = 280）：输入前后切换时面板
/// 高度不变，不必每敲一个键就重建 layer。
pub const START_VISIBLE_ROWS: usize = 5;

/// 开始菜单最多固定多少个应用。
///
/// 3 × 6 = 18 正好一屏：再多就要翻页才能看到常用的那几个。
pub const START_PINNED_MAX: usize = START_COLS * START_ROWS;

/// 开始菜单默认固定的应用，按 `.desktop` 文件名（不含后缀）匹配。
///
/// 前一半是套件自己的组件，后一半是常见的第三方应用；空位由其余应用按
/// 名字补齐，所以开始菜单始终是「所有应用」的入口，而不是一份要手工维护
/// 的收藏夹。
///
/// 套件组件必须逐个列全：一屏十八格被第三方占满时，没列出的组件就只能
/// 靠搜索找到，用户会以为「开始菜单里根本没有它」。
pub const START_PINNED: &[&str] = &[
    "yl-launcher",
    "yl-term",
    "yl-files",
    "yl-note",
    "yl-pic",
    "yl-music",
    "yl-video",
    "yl-settings",
    "yl-monitor",
    "yl-calendar",
    "yl-clipboard",
    "yl-quick",
    "yl-lock",
    "yl-record",
    "firefox",
    "chromium",
    "code",
    "mpv",
];

/// 把可见窗口的起点挪到能看见 `selected` 的位置。
///
/// 只在必要时滚一格，选中项在窗口里时起点不动，避免上下移动时整列乱跳。
fn follow(selected: usize, offset: usize, total: usize) -> usize {
    if total <= VISIBLE_ROWS {
        return 0;
    }
    let max = total - VISIBLE_ROWS;
    let offset = match selected {
        _ if selected < offset => selected,
        _ if selected >= offset + VISIBLE_ROWS => selected + 1 - VISIBLE_ROWS,
        _ => offset,
    };
    offset.min(max)
}

/// 面板的七个视图。
///
/// 这些视图共用同一套浮层行为（浮出、独占键盘、关闭即销毁表面），因此同属
/// 一个二进制；`yl panel <view>` 里的名字与本枚举一一对应。启动器与开始菜单
/// 是两个组件：前者居中、上来就打字，后者贴左上角、先铺常用应用网格。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Launcher,
    Calendar,
    Quick,
    Clipboard,
    Audio,
    Network,
    Start,
}

impl View {
    /// IPC `Show { view }` 里的名字。
    pub fn name(self) -> &'static str {
        match self {
            View::Launcher => "launcher",
            View::Calendar => "calendar",
            View::Quick => "quick",
            View::Clipboard => "clipboard",
            View::Audio => "audio",
            View::Network => "network",
            View::Start => "start",
        }
    }

    /// 由名字解析；未知名字回落到启动器。
    ///
    /// 命令行入口由 `yl panel <view>` 的枚举先校验，这里的回落只用于
    /// 外部直接发 IPC 的场景。
    pub fn from_name(name: &str) -> Self {
        match name {
            "calendar" => View::Calendar,
            "quick" => View::Quick,
            "clipboard" => View::Clipboard,
            "audio" => View::Audio,
            "network" => View::Network,
            "start" => View::Start,
            _ => View::Launcher,
        }
    }

    /// 切到下一个视图，供 Tab 循环切换。
    ///
    /// 开始菜单不在循环里：它是左上角标题的专属入口，从 Dock 或 Tab 里
    /// 转到它会把「先看装了些什么」的总览入口变成第六个搜索页。
    pub fn next(self) -> Self {
        match self {
            View::Launcher => View::Calendar,
            View::Calendar => View::Quick,
            View::Quick => View::Clipboard,
            View::Clipboard => View::Audio,
            View::Audio => View::Network,
            View::Network | View::Start => View::Launcher,
        }
    }
}

/// 一条命中的搜索结果。
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// 在完整条目表里的下标。
    pub index: usize,
    pub score: i32,
    pub positions: Vec<usize>,
}

/// 启动器输入状态。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Launcher {
    pub query: String,
    pub selected: usize,
    /// 列表顶端停在第一行的多少：`0.0` 是第一行贴顶，`0.5` 是滚了半行。
    ///
    /// 存浮点而不是整行下标：滚轮一格只挪两行，触控板的细碎事件还能停在两
    /// 行之间，列表看起来才是连续滚动，而不是「一格就甩到尽头」。
    pub scroll: f32,
}

impl Launcher {
    /// 可见窗口从第几条结果开始画。
    pub fn offset(&self) -> usize {
        self.scroll.max(0.0).floor() as usize
    }

    /// 列表最多能滚多远：最后一屏刚好铺满。
    fn max_scroll(total: usize) -> f32 {
        total.saturating_sub(VISIBLE_ROWS) as f32
    }

    /// 插入一个字符，并把选中项归零（结果集变了，旧下标失去意义）。
    pub fn push_char(&mut self, ch: char) {
        self.query.push(ch);
        self.selected = 0;
        self.scroll = 0.0;
    }

    /// 退格。
    pub fn backspace(&mut self) {
        self.query.pop();
        self.selected = 0;
        self.scroll = 0.0;
    }

    /// 清空输入。
    pub fn clear(&mut self) {
        self.query.clear();
        self.selected = 0;
        self.scroll = 0.0;
    }

    /// 下移选中项，`total` 为结果条数。
    pub fn move_down(&mut self, total: usize) {
        if total == 0 {
            self.selected = 0;
            self.scroll = 0.0;
            return;
        }
        self.selected = (self.selected + 1).min(total - 1);
        self.follow(total);
    }

    /// 上移选中项。
    pub fn move_up(&mut self, total: usize) {
        self.selected = self.selected.saturating_sub(1);
        self.follow(total);
    }

    /// 滚轮滚动：一次挪 `delta` 行，正数往下。
    ///
    /// 偏移与选中项同步挪动，选中项在屏幕上停在原处、底下的条目往上走，
    /// 与系统设置里的应用列表是同一手感。挪到两端时偏移先停住，选中项继续
    /// 收口到最后一行，不会出现「选中项在屏幕外」的画面。
    pub fn scroll(&mut self, delta: f32, total: usize) {
        if total == 0 {
            self.selected = 0;
            self.scroll = 0.0;
            return;
        }
        let before = self.scroll;
        self.scroll = (self.scroll + delta).clamp(0.0, Self::max_scroll(total));
        let moved = self.scroll - before;
        let target = self.selected as f32 + moved;
        self.selected = target.clamp(0.0, (total - 1) as f32).round() as usize;
        self.follow(total);
    }

    /// 把选中项夹到合法范围内（结果集缩小后调用）。
    pub fn clamp(&mut self, total: usize) {
        self.selected = match total {
            0 => 0,
            n => self.selected.min(n - 1),
        };
        self.follow(total);
    }

    /// 把滚动窗口挪到能看见选中项的位置。
    ///
    /// 只在必要时滚，选中项在窗口里时偏移不动，避免上下移动时整列乱跳；
    /// 滚动量正好是让它贴边的那一行。
    fn follow(&mut self, total: usize) {
        if total <= VISIBLE_ROWS {
            self.scroll = 0.0;
            return;
        }
        let first = self.offset();
        if self.selected < first {
            self.scroll = self.selected as f32;
        } else if self.selected >= first + VISIBLE_ROWS {
            self.scroll = (self.selected + 1 - VISIBLE_ROWS) as f32;
        }
        self.scroll = self.scroll.clamp(0.0, Self::max_scroll(total));
    }
}

/// 开始菜单（Win11 风格）的状态：已固定网格 + 搜索结果 + 电源菜单。
///
/// 与启动器分开建模，因为两者回答的不是同一个问题：启动器是「我知道要找
/// 什么」，呼出就该打字；开始菜单是「先看看装了些什么」，先把常用应用铺成
/// 网格，搜索框只作兜底。共用同一块浮层只是省掉一套窗口生命周期，状态与
/// 交互各管各的。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Start {
    /// 搜索框内容；为空时显示已固定网格。
    pub query: String,
    /// 网格或结果列表里键盘选中的下标。
    ///
    /// 网格下标指向 `Panel::pinned`，搜索下标指向 `hits`；两者不会同时
    /// 有效——输入一个字就切到结果列表，清空又回到网格。
    pub selected: usize,
    /// 搜索结果的浮点行偏移，语义与启动器的 `scroll` 相同。
    pub scroll: f32,
    /// 网格的浮点行偏移，滚轮可以停在两行之间。
    pub page: f32,
    /// 当前查询的命中结果。
    pub hits: Vec<Hit>,
    /// 是否展开了电源菜单（锁屏 / 重启 / 关机）。
    pub power_menu: bool,
}

impl Start {
    /// 可见窗口从第几条命中开始画。
    pub fn offset(&self) -> usize {
        self.scroll.max(0.0).floor() as usize
    }

    /// 是否在搜索状态。
    pub fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// 回到初始态：呼出面板与关掉电源菜单都走这里。
    pub fn clear(&mut self) {
        self.query.clear();
        self.selected = 0;
        self.scroll = 0.0;
        self.page = 0.0;
        self.hits.clear();
        self.power_menu = false;
    }

    /// 插入一个字符，并把选中项归零（结果集变了，旧下标失去意义）。
    pub fn push_char(&mut self, ch: char) {
        self.query.push(ch);
        self.selected = 0;
        self.scroll = 0.0;
    }

    /// 退格。
    pub fn backspace(&mut self) {
        self.query.pop();
        self.selected = 0;
        self.scroll = 0.0;
    }

    /// 搜索结果最多能滚多远：最后一屏刚好铺满。
    fn max_scroll(total: usize) -> f32 {
        total.saturating_sub(START_VISIBLE_ROWS) as f32
    }

    /// 搜索结果的滚轮滚动，手感与启动器一致：浮点偏移 + 单次上限。
    pub fn scroll_results(&mut self, delta: f32, total: usize) {
        if total == 0 {
            self.selected = 0;
            self.scroll = 0.0;
            return;
        }
        let before = self.scroll;
        self.scroll = (self.scroll + delta).clamp(0.0, Self::max_scroll(total));
        let moved = self.scroll - before;
        let target = self.selected as f32 + moved;
        self.selected = target.clamp(0.0, (total - 1) as f32).round() as usize;
        self.follow_results(total);
    }

    /// 下移选中项，`total` 为结果条数。
    pub fn move_down(&mut self, total: usize) {
        if total == 0 {
            self.selected = 0;
            self.scroll = 0.0;
            return;
        }
        self.selected = (self.selected + 1).min(total - 1);
        self.follow_results(total);
    }

    /// 上移选中项。
    pub fn move_up(&mut self, total: usize) {
        self.selected = self.selected.saturating_sub(1);
        self.follow_results(total);
    }

    /// 把搜索结果的滚动窗口挪到能看见选中项的位置。
    fn follow_results(&mut self, total: usize) {
        if total <= START_VISIBLE_ROWS {
            self.scroll = 0.0;
            return;
        }
        let first = self.offset();
        if self.selected < first {
            self.scroll = self.selected as f32;
        } else if self.selected >= first + START_VISIBLE_ROWS {
            self.scroll = (self.selected + 1 - START_VISIBLE_ROWS) as f32;
        }
        self.scroll = self.scroll.clamp(0.0, Self::max_scroll(total));
    }

    /// 网格最多翻到第几行。
    pub fn max_page(&self, total: usize) -> f32 {
        let rows = total.div_ceil(START_COLS);
        (rows as f32 - START_ROWS as f32).max(0.0)
    }

    /// 网格的滚轮滚动：按行翻页，浮点偏移让触控板能停在两行之间。
    pub fn scroll_grid(&mut self, delta: f32, total: usize) {
        self.page = (self.page + delta).clamp(0.0, self.max_page(total));
    }

    /// 网格里的方向键：左右一格、上下换行。
    pub fn grid_move(&mut self, dx: isize, dy: isize, total: usize) {
        if total == 0 {
            self.selected = 0;
            self.page = 0.0;
            return;
        }
        let cols = START_COLS as isize;
        let current = self.selected.min(total - 1) as isize;
        let target = match dy {
            0 => {
                // 左右不跨行：第一列再往左、最后一列再往右都停在原地。
                let row_start = (current / cols) * cols;
                let row_end = (row_start + cols - 1).min(total as isize - 1);
                (current + dx).clamp(row_start, row_end)
            }
            _ => (current + dy * cols).clamp(0, total as isize - 1),
        };
        self.selected = target as usize;
        self.follow_grid(total);
    }

    /// 网格的选中项挪出视野时跟着翻页。
    fn follow_grid(&mut self, total: usize) {
        let row = (self.selected / START_COLS) as f32;
        if row < self.page {
            self.page = row;
        } else if row >= self.page + START_ROWS as f32 {
            self.page = row + 1.0 - START_ROWS as f32;
        }
        self.page = self.page.clamp(0.0, self.max_page(total));
    }

    /// 固定项变少后把选中项与翻页收回合法范围。
    pub fn clamp_grid(&mut self, total: usize) {
        self.selected = match total {
            0 => 0,
            n => self.selected.min(n - 1),
        };
        self.page = self.page.clamp(0.0, self.max_page(total));
    }

    /// 搜索结果变少后把选中项与偏移收回合法范围。
    pub fn clamp_results(&mut self, total: usize) {
        self.selected = match total {
            0 => 0,
            n => self.selected.min(n - 1),
        };
        self.follow_results(total);
    }
}

/// 剪贴板历史视图的状态。
///
/// 条目本身由 `yld` 采集并落盘，这里只负责「拿到的一份快照 + 过滤 + 选中」。
/// 过滤用子串匹配而非模糊匹配：剪贴板条目是自由文本，模糊打分没有意义。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clipboard {
    /// 全部条目，最新在前。
    pub entries: Vec<String>,
    /// 命中条目在 `entries` 里的下标。
    pub hits: Vec<usize>,
    pub query: String,
    pub selected: usize,
    /// 可见窗口从第几条命中开始画。
    pub offset: usize,
    /// 读取失败时的提示；`None` 表示已成功取到数据。
    pub error: Option<String>,
}

impl Clipboard {
    /// 用一次快照替换现有条目。
    pub fn set_entries(&mut self, entries: Vec<String>) {
        self.entries = entries;
        self.error = None;
        self.refilter();
    }

    /// 标记读取失败并清空列表，避免展示上一轮的陈旧条目。
    pub fn fail(&mut self, message: String) {
        self.entries.clear();
        self.hits.clear();
        self.selected = 0;
        self.offset = 0;
        self.error = Some(message);
    }

    /// 按当前查询重算命中列表。
    pub fn refilter(&mut self) {
        let needle = self.query.to_lowercase();
        self.hits = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, text)| {
                needle.is_empty() || text.to_lowercase().contains(&needle)
            })
            .map(|(index, _)| index)
            .collect();
        self.clamp();
    }

    /// 插入一个字符。
    pub fn push_char(&mut self, ch: char) {
        self.query.push(ch);
        self.selected = 0;
        self.offset = 0;
        self.refilter();
    }

    /// 退格。
    pub fn backspace(&mut self) {
        self.query.pop();
        self.selected = 0;
        self.offset = 0;
        self.refilter();
    }

    /// 清空查询与选中项。
    pub fn clear(&mut self) {
        self.query.clear();
        self.selected = 0;
        self.offset = 0;
        self.refilter();
    }

    /// 下移选中项。
    pub fn move_down(&mut self) {
        if self.hits.is_empty() {
            self.selected = 0;
            self.offset = 0;
            return;
        }
        self.selected = (self.selected + 1).min(self.hits.len() - 1);
        self.offset = follow(self.selected, self.offset, self.hits.len());
    }

    /// 上移选中项。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
        self.offset = follow(self.selected, self.offset, self.hits.len());
    }

    /// 滚轮滚动：一次挪 `delta` 行，正数往下，与启动器同规则。
    pub fn scroll(&mut self, delta: i32) {
        if self.hits.is_empty() {
            self.selected = 0;
            self.offset = 0;
            return;
        }
        let next = self.selected as i64 + delta as i64;
        self.selected = next.clamp(0, self.hits.len() as i64 - 1) as usize;
        self.offset = follow(self.selected, self.offset, self.hits.len());
    }

    /// 把选中项夹到合法范围内。
    pub fn clamp(&mut self) {
        self.selected = match self.hits.len() {
            0 => 0,
            n => self.selected.min(n - 1),
        };
        self.offset = follow(self.selected, self.offset, self.hits.len());
    }

    /// 当前选中条目在 `entries` 里的下标。
    pub fn selected_entry(&self) -> Option<usize> {
        self.hits.get(self.selected).copied()
    }

    /// 当前选中条目的文本。
    pub fn selected_text(&self) -> Option<&str> {
        self.selected_entry()
            .and_then(|index| self.entries.get(index))
            .map(String::as_str)
    }
}

/// 音量视图的状态：输出与麦克风各占一行。
///
/// 数据来自 [`yl_core::audio`]，与状态栏的音量图标走同一份接口，面板上调完
/// 状态栏下一次采样就能读到同一个值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioState {
    pub sink: Device,
    pub source: Device,
}

impl AudioState {
    /// 按行号取设备：第 0 行是输出，第 1 行是麦克风。
    pub fn device(self, row: usize) -> Device {
        match row {
            0 => self.sink,
            _ => self.source,
        }
    }

    /// 行号对应的 `wpctl` 目标名。
    pub fn target(row: usize) -> &'static str {
        match row {
            0 => yl_core::audio::SINK,
            _ => yl_core::audio::SOURCE,
        }
    }

    /// 行号对应的设备说明。
    pub fn label(row: usize) -> &'static str {
        match row {
            0 => "输出音量",
            _ => "麦克风",
        }
    }
}

/// IP 分配方式，对应 Win11「编辑 IP 设置」里的自动（DHCP）与手动。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpMode {
    Auto,
    Manual,
}

impl IpMode {
    /// 分段控件里的段名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动 (DHCP)",
            Self::Manual => "手动",
        }
    }
}

/// 「IP 设置」页里的一行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetField {
    Mode,
    Address,
    Prefix,
    Gateway,
    Dns1,
    Dns2,
}

impl NetField {
    /// 行首的字段名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Mode => "IP 分配",
            Self::Address => "IP 地址",
            Self::Prefix => "子网前缀",
            Self::Gateway => "网关",
            Self::Dns1 => "首选 DNS",
            Self::Dns2 => "备用 DNS",
        }
    }

    /// 空值时输入框里的示例文字。
    pub fn hint(self) -> &'static str {
        match self {
            Self::Mode => "",
            Self::Address => "例如 192.168.1.10",
            Self::Prefix => "例如 24",
            Self::Gateway => "可留空",
            Self::Dns1 => "留空则用 DHCP 下发的",
            Self::Dns2 => "可留空",
        }
    }
}

/// 网络视图里的「IP 设置」页，照 Win11 的编辑对话框分三段：分配方式、
/// 手动分配时的地址三项、以及两个 DNS。
///
/// 面板只负责收集字段，真正的写入交给 [`crate::net::apply`]：走
/// NetworkManager 的连接配置，由 polkit 授权，不需要用户自己开终端敲命令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetEdit {
    /// 正在编辑的网卡在 `Panel::net.interfaces` 里的下标。
    pub iface: usize,
    /// 自动分配还是手动。
    pub mode: IpMode,
    /// 光标所在行。
    pub field: NetField,
    pub ip: String,
    pub prefix: String,
    pub gateway: String,
    pub dns1: String,
    pub dns2: String,
    /// 提交失败的原因，显示在提示行。
    pub error: Option<String>,
    /// 提交成功过，提示行改为「已应用」。
    pub done: bool,
}

impl NetEdit {
    /// 自动分配时只留分配方式与两个 DNS：地址三项由 DHCP 决定，摆出来只会
    /// 让人以为改了有用。
    const AUTO_ROWS: [NetField; 3] =
        [NetField::Mode, NetField::Dns1, NetField::Dns2];
    const MANUAL_ROWS: [NetField; 6] = [
        NetField::Mode,
        NetField::Address,
        NetField::Prefix,
        NetField::Gateway,
        NetField::Dns1,
        NetField::Dns2,
    ];

    /// 用 NetworkManager 里的现有配置预填；读不到时退回网卡上的实时地址
    /// 与路由表里的网关，切到手动就有值可改，不必从空白开始。
    pub fn new(
        iface: usize,
        settings: &IpSettings,
        live_address: Option<&str>,
        live_gateway: Option<&str>,
    ) -> Self {
        let mut edit = Self {
            iface,
            mode: match settings.automatic {
                true => IpMode::Auto,
                false => IpMode::Manual,
            },
            field: NetField::Mode,
            ip: String::new(),
            prefix: String::from("24"),
            gateway: match settings.gateway.is_empty() {
                true => live_gateway.unwrap_or_default().to_string(),
                false => settings.gateway.clone(),
            },
            dns1: settings.dns.first().cloned().unwrap_or_default(),
            dns2: settings.dns.get(1).cloned().unwrap_or_default(),
            error: None,
            done: false,
        };
        let address = settings.address.as_deref().or(live_address);
        if let Some((addr, prefix)) =
            address.and_then(|text| text.split_once('/'))
        {
            edit.ip = addr.to_string();
            edit.prefix = prefix.to_string();
        }
        edit
    }

    /// 当前模式下要画的字段行。
    pub fn rows(&self) -> &'static [NetField] {
        Self::rows_for(self.mode)
    }

    /// 某个模式下的字段行，布局层算高度时不用先造出一个表单。
    pub fn rows_for(mode: IpMode) -> &'static [NetField] {
        match mode {
            IpMode::Auto => &Self::AUTO_ROWS,
            IpMode::Manual => &Self::MANUAL_ROWS,
        }
    }

    /// 光标所在行在 [`NetEdit::rows`] 里的位置；字段被模式隐藏时退回第一行。
    pub fn row(&self) -> usize {
        self.rows()
            .iter()
            .position(|field| *field == self.field)
            .unwrap_or(0)
    }

    /// 点第 `row` 行：把光标挪到那一行的字段。
    pub fn select(&mut self, row: usize) {
        if let Some(field) = self.rows().get(row) {
            self.field = *field;
        }
    }

    /// 分配方式的分段下标：0 自动、1 手动。
    pub fn mode_index(&self) -> usize {
        match self.mode {
            IpMode::Auto => 0,
            IpMode::Manual => 1,
        }
    }

    /// 切换分配方式，光标回到第一行。
    ///
    /// 字段行会随模式增减，光标留在原来的位置就可能指到一个已经藏起来的
    /// 字段上，所以一律回到「IP 分配」这一行。
    pub fn set_mode(&mut self, mode: IpMode) {
        self.mode = mode;
        self.field = NetField::Mode;
        self.error = None;
        self.done = false;
    }

    /// 在自动与手动之间来回切。
    pub fn toggle_mode(&mut self) {
        let next = match self.mode {
            IpMode::Auto => IpMode::Manual,
            IpMode::Manual => IpMode::Auto,
        };
        self.set_mode(next);
    }

    /// 字段当前的值；分配方式不是文本，返回空串。
    pub fn value(&self, field: NetField) -> &str {
        match field {
            NetField::Address => &self.ip,
            NetField::Prefix => &self.prefix,
            NetField::Gateway => &self.gateway,
            NetField::Dns1 => &self.dns1,
            NetField::Dns2 => &self.dns2,
            NetField::Mode => "",
        }
    }

    /// 字段的可变引用；分配方式没有文本可改。
    pub fn value_mut(&mut self, field: NetField) -> Option<&mut String> {
        match field {
            NetField::Address => Some(&mut self.ip),
            NetField::Prefix => Some(&mut self.prefix),
            NetField::Gateway => Some(&mut self.gateway),
            NetField::Dns1 => Some(&mut self.dns1),
            NetField::Dns2 => Some(&mut self.dns2),
            NetField::Mode => None,
        }
    }

    /// 往当前字段追加一个字符；只收数字与点，避免敲进 `;` 之类的东西。
    ///
    /// 返回是否真的吃掉了这个字符，调用方据此决定要不要重绘。
    pub fn push(&mut self, ch: char) -> bool {
        if !(ch.is_ascii_digit() || ch == '.') {
            return false;
        }
        let field = self.field;
        let Some(value) = self.value_mut(field) else {
            return false;
        };
        if value.len() >= 24 {
            return false;
        }
        value.push(ch);
        self.error = None;
        self.done = false;
        true
    }

    /// 退格。
    pub fn backspace(&mut self) -> bool {
        let field = self.field;
        let Some(value) = self.value_mut(field) else {
            return false;
        };
        if value.pop().is_some() {
            self.error = None;
            self.done = false;
            return true;
        }
        false
    }

    /// 上下切字段，到头就停住，不环绕——表单里绕回第一行会让人以为没动。
    pub fn shift_field(&mut self, down: bool) {
        let rows = self.rows();
        let current = self.row();
        let next = match down {
            true => (current + 1).min(rows.len() - 1),
            false => current.saturating_sub(1),
        };
        self.field = rows[next];
    }

    /// Tab 切到下一行并绕回第一行：Tab 是「走到下一个该填的」，不像方向键
    /// 那样在边界停住，绕回去才符合表单的习惯。
    pub fn cycle_field(&mut self) {
        let rows = self.rows();
        let next = (self.row() + 1) % rows.len();
        self.field = rows[next];
    }

    /// 提交给 NetworkManager 的地址，已带前缀。
    pub fn address(&self) -> String {
        format!("{}/{}", self.ip, self.prefix)
    }

    /// 要写进去的 DNS；空表表示沿用 DHCP 下发的。
    pub fn dns(&self) -> Vec<String> {
        [self.dns1.trim(), self.dns2.trim()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// 校验字段；`Err` 里是给用户看的一句话。
    ///
    /// 自动分配时地址三项由 DHCP 给，不校验；DNS 两种模式都能自己填。
    pub fn check(&self) -> Result<(), String> {
        if self.mode == IpMode::Manual {
            if !is_ipv4(&self.ip) {
                return Err(String::from("IP 地址格式应为 192.168.1.10"));
            }
            let prefix = self.prefix.parse::<u8>().ok();
            match prefix {
                Some(0..=32) => {}
                _ => return Err(String::from("子网前缀应为 0-32，例如 24")),
            }
            if !self.gateway.is_empty() && !is_ipv4(&self.gateway) {
                return Err(String::from("网关格式应为 192.168.1.1"));
            }
        }
        if self.dns1.is_empty() && !self.dns2.is_empty() {
            return Err(String::from("填了备用 DNS 就要先填首选 DNS"));
        }
        if !self.dns1.is_empty() && !is_ipv4(&self.dns1) {
            return Err(String::from("首选 DNS 格式应为 8.8.8.8"));
        }
        if !self.dns2.is_empty() && !is_ipv4(&self.dns2) {
            return Err(String::from("备用 DNS 格式应为 1.1.1.1"));
        }
        Ok(())
    }
}

/// WiFi 密码表单：选中加密热点后弹出，连上即收起。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiEdit {
    /// 网卡在 `Panel::net.interfaces` 里的下标。
    pub iface: usize,
    /// 要连的热点名。
    pub ssid: String,
    pub password: String,
    /// 连接失败的原因（密码错、认证超时等）。
    pub error: Option<String>,
}

impl WifiEdit {
    /// 密码上限，够长又不会被误触灌爆。
    pub const MAX: usize = 63;

    pub fn new(iface: usize, ssid: impl Into<String>) -> Self {
        Self {
            iface,
            ssid: ssid.into(),
            password: String::new(),
            error: None,
        }
    }

    /// 收一个可打印字符。
    ///
    /// 密码会原样交给 `nmcli` 当命令行参数，控制字符和换行会把它拆成
    /// 两条参数，所以只收可打印 ASCII。
    pub fn push(&mut self, ch: char) -> bool {
        if !ch.is_ascii_graphic() || self.password.len() >= Self::MAX {
            return false;
        }
        self.password.push(ch);
        self.error = None;
        true
    }

    pub fn backspace(&mut self) -> bool {
        if self.password.pop().is_some() {
            self.error = None;
            return true;
        }
        false
    }

    /// 只挡空密码：WEP 的 5 位短密钥是合法配置，长度交给 `nmcli` 判。
    pub fn check(&self) -> Result<(), String> {
        if self.password.is_empty() {
            return Err(String::from("请输入密码"));
        }
        Ok(())
    }

    /// 绘制用的掩码串，长度不变，只把内容换成圆点。
    pub fn masked(&self) -> String {
        "•".repeat(self.password.chars().count())
    }
}

/// 判断是否是一个合法的 IPv4 点分十进制地址。
fn is_ipv4(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts.iter().all(|part| {
        !part.is_empty()
            && part.len() <= 3
            && part.parse::<u16>().is_ok_and(|value| value <= 255)
    })
}

/// 网络视图的四个层次。
///
/// 网卡列表是最外一层；点无线网卡进热点列表，选加密热点进密码表单，
/// 选已连接的热点（或点有线网卡）进地址表单。层与层之间用 Esc 逐层退回，
/// 所以必须能一眼看出「现在在第几层」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetStage {
    Interfaces,
    Wifi,
    Password,
    Address,
}

/// 面板的完整状态。
#[derive(Clone, Debug)]
pub struct Panel {
    pub view: View,
    pub launcher: Launcher,
    pub clipboard: Clipboard,
    /// 日历当前显示的年月。
    pub month: YearMonth,
    /// 今天，以「距 1970-01-01 的天数」表示。
    pub today: i64,
    /// 最近一次命中的结果。
    pub hits: Vec<Hit>,
    /// 音量视图的设备快照。
    pub audio: AudioState,
    /// 网络视图的网卡与地址快照。
    pub net: Network,
    /// 是否正在后台采集网络快照。
    ///
    /// 采集要跑 `ip` 与 `nmcli`，不能卡在主循环里等；这期间画「正在读取」，
    /// 而不是把空快照当成「这台机器没有网卡」。
    pub net_loading: bool,
    /// 是否正在后台采集音量状态。
    pub audio_loading: bool,
    /// 网络视图的改地址表单；`None` 表示正处在网卡列表。
    pub net_edit: Option<NetEdit>,
    /// 正在浏览哪块无线网卡的热点；`None` 表示不在 WiFi 列表。
    pub wifi_iface: Option<usize>,
    /// 扫描到的热点。
    pub wifi: Vec<Wifi>,
    /// 扫描失败或没扫到热点时的一句话。
    pub wifi_note: Option<String>,
    /// 是否正在后台扫描热点。
    ///
    /// 扫描要等网卡把每个信道扫一遍，实测几秒；这期间列表是空的，没有这个
    /// 标记就只能画成「没扫到热点」，用户会以为网卡坏了。
    pub wifi_scanning: bool,
    /// WiFi 列表的滚动窗口起点。
    ///
    /// 热点可能多到一屏放不下，选中项与窗口起点必须分开存，理由与启动器
    /// 结果列表相同：混用下标会「选到了却画不出来」。
    pub wifi_offset: usize,
    /// WiFi 列表里键盘选中的热点下标。
    ///
    /// 网卡列表只有几行，靠悬停就够了；热点列表可能一屏放不下，必须有
    /// 一个跟键盘走的选中项，否则方向键选到的和画出来的不是同一条。
    pub wifi_selected: usize,
    /// 密码表单；`None` 表示没在输入密码。
    pub wifi_edit: Option<WifiEdit>,
    /// 搜索框光标当前是否点亮；主循环按时间翻转，绘制层只负责读。
    pub caret_on: bool,
    /// 快捷设置里是否展开了电源菜单（锁屏 / 重启 / 关机）。
    ///
    /// 电源菜单不另开表面：它把磁贴整块换成三行列表，面板尺寸随之变化，
    /// 由主循环按高度重建 layer。这样不需要处理弹出层的锚点与叠放顺序，
    /// 也和「网络视图逐层退回」是同一套心智模型。
    pub power_menu: bool,
    /// 快捷设置里是否展开了壁纸菜单（九种内置风格一行一张）。
    ///
    /// 与电源菜单同一套做法：把磁贴整块换成列表，面板高度随之变化。九种
    /// 风格平铺成磁贴会挤成三列小方块，列成一行一张反而一眼扫得完，还能
    /// 把「当前用的是哪张」标在行尾。
    pub wall_menu: bool,
    /// 开始菜单的状态（已固定网格、搜索结果与电源菜单）。
    ///
    /// 与启动器分两套状态：两个入口（左上角标题、Dock 里的启动器槽位）
    /// 打开的是不同组件，互不共享查询与选中项。
    pub start: Start,
    /// 开始菜单「已固定」区里每一项指向 `entries` 的下标。
    ///
    /// 存下标而不是条目本身：应用目录重扫之后条目会整体换新，固定区跟着
    /// 重算一遍就能对上，不必维护一份会过期的副本。
    pub pinned: Vec<usize>,
}

impl Panel {
    pub fn new(today: i64) -> Self {
        Self {
            view: View::Launcher,
            launcher: Launcher::default(),
            clipboard: Clipboard::default(),
            month: YearMonth::of_days(today),
            today,
            hits: Vec::new(),
            audio: AudioState::default(),
            net: Network::default(),
            net_loading: false,
            audio_loading: false,
            net_edit: None,
            wifi_iface: None,
            wifi: Vec::new(),
            wifi_note: None,
            wifi_scanning: false,
            wifi_offset: 0,
            wifi_selected: 0,
            wifi_edit: None,
            caret_on: true,
            power_menu: false,
            wall_menu: false,
            start: Start::default(),
            pinned: Vec::new(),
        }
    }

    /// 切到指定视图；切到日历时回到当月，离开网络时收起表单。
    pub fn show(&mut self, view: View) {
        self.view = view;
        // 电源菜单与壁纸菜单都是一次性入口，换视图或重新呼出都不该保留。
        self.power_menu = false;
        self.wall_menu = false;
        self.start.power_menu = false;
        if view == View::Calendar {
            self.month = YearMonth::of_days(self.today);
        }
        if view != View::Network {
            self.net_edit = None;
            self.wifi_iface = None;
            self.wifi_edit = None;
        }
    }

    /// 回到网络视图的第一层（网卡列表），收起热点列表与表单。
    pub fn net_home(&mut self) {
        self.net_edit = None;
        self.wifi_iface = None;
        self.wifi_edit = None;
        self.wifi_scanning = false;
        self.wifi_note = None;
        self.wifi_offset = 0;
        self.wifi_selected = 0;
    }

    /// 在 WiFi 列表里上下移动选中项，到头就停住。
    pub fn wifi_move(&mut self, down: bool) {
        let total = self.wifi.len();
        if total == 0 {
            return;
        }
        let next = match down {
            true => (self.wifi_selected + 1).min(total - 1),
            false => self.wifi_selected.saturating_sub(1),
        };
        self.wifi_selected = next;
        self.wifi_follow(next);
    }

    /// 换一块网卡扫描后，选中项与窗口都要回到开头。
    pub fn wifi_reset(&mut self, iface: usize, wifi: Vec<Wifi>) {
        self.wifi_iface = Some(iface);
        self.wifi = wifi;
        self.wifi_scanning = false;
        self.wifi_selected = 0;
        self.wifi_offset = 0;
        self.wifi_edit = None;
    }

    /// 进入某块网卡的热点列表，并标上「扫描中」。
    ///
    /// 列表先清空：上一块网卡的热点留着会让人以为已经扫完了，点下去却是
    /// 另一块网卡的网。扫描结果回来时按网卡下标校验，过期结果直接丢掉。
    pub fn wifi_scan_start(&mut self, iface: usize) {
        self.wifi_reset(iface, Vec::new());
        self.wifi_note = None;
        self.wifi_scanning = true;
    }

    /// 收下扫描结果；返回是否采纳。
    ///
    /// 只采纳当前这块网卡的结果：用户可能在扫描期间按 Esc 退出去点了另一块
    /// 网卡，这时旧结果如果盖上去，列表就会挂着上一块网卡的热点。
    pub fn wifi_scan_done(&mut self, iface: usize, wifi: Vec<Wifi>) -> bool {
        if self.wifi_iface != Some(iface) {
            return false;
        }
        self.wifi = wifi;
        self.wifi_scanning = false;
        self.wifi_selected = 0;
        self.wifi_offset = 0;
        true
    }

    /// 当前处在网络视图的第几层。
    pub fn net_stage(&self) -> NetStage {
        match (
            self.net_edit.is_some(),
            self.wifi_edit.is_some(),
            self.wifi_iface.is_some(),
        ) {
            (true, _, _) => NetStage::Address,
            (_, true, _) => NetStage::Password,
            (_, _, true) => NetStage::Wifi,
            _ => NetStage::Interfaces,
        }
    }

    /// 把 WiFi 列表的选中行挪到能看见的位置。
    ///
    /// `selected` 是完整热点表里的下标，行窗口最多 [`WIFI_ROWS`]
    /// 条；`offset` 只在不必要时不动，避免上下移动时整列跟着乱跳。
    pub fn wifi_follow(&mut self, selected: usize) {
        let total = self.wifi.len();
        if total <= WIFI_ROWS {
            self.wifi_offset = 0;
            return;
        }
        let max = total - WIFI_ROWS;
        let offset = match selected {
            _ if selected < self.wifi_offset => selected,
            _ if selected >= self.wifi_offset + WIFI_ROWS => {
                selected + 1 - WIFI_ROWS
            }
            _ => self.wifi_offset,
        };
        self.wifi_offset = offset.min(max);
    }

    /// 切到下一个视图。
    pub fn cycle(&mut self) {
        self.show(self.view.next());
    }

    /// 按当前查询重算命中列表。
    ///
    /// 启动器是「上来就打字」的入口，空查询不铺全部应用：铺成一份全量清单
    /// 时首行会被当成选中项，回车或随手点一下就开掉排在最前的应用（按名字
    /// 排序常常是系统自带的 Alacritty），看起来就像面板自己乱开终端。想浏览
    /// 装了什么，走开始菜单的固定区。
    pub fn refilter(&mut self, entries: &[AppEntry]) {
        self.hits = match self.launcher.query.is_empty() {
            true => Vec::new(),
            false => filter(entries, &self.launcher.query),
        };
        self.launcher.clamp(self.hits.len());
    }

    /// 当前选中的条目下标（指向 `entries`）。
    pub fn selected_entry(&self) -> Option<usize> {
        self.hits.get(self.launcher.selected).map(|hit| hit.index)
    }

    /// 按当前查询重算开始菜单的命中列表。
    pub fn refilter_start(&mut self, entries: &[AppEntry]) {
        self.start.hits = filter(entries, &self.start.query);
        self.start.clamp_results(self.start.hits.len());
    }

    /// 重铺开始菜单的固定区：默认清单里的应用排前面，其余应用按名字补齐。
    ///
    /// 按 `.desktop` 文件名匹配而不是显示名：显示名会被翻译成「终端」「文件」
    /// 这类本地化字符串，拿它做键会随语言漂移。
    pub fn repin(&mut self, entries: &[AppEntry]) {
        let mut pinned: Vec<usize> = Vec::with_capacity(START_PINNED_MAX);
        for stem in START_PINNED {
            let found = entries.iter().position(|entry| {
                entry
                    .source
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.eq_ignore_ascii_case(stem))
            });
            match found {
                Some(index) if !pinned.contains(&index) => pinned.push(index),
                _ => {}
            }
        }
        if pinned.len() < START_PINNED_MAX {
            let mut rest: Vec<usize> = (0..entries.len())
                .filter(|index| !pinned.contains(index))
                .collect();
            rest.sort_by(|a, b| entries[*a].name.cmp(&entries[*b].name));
            pinned
                .extend(rest.into_iter().take(START_PINNED_MAX - pinned.len()));
        }
        self.pinned = pinned;
        self.start.clamp_grid(self.pinned.len());
    }

    /// 开始菜单里当前选中的条目下标（指向 `entries`）。
    pub fn start_entry(&self) -> Option<usize> {
        match self.start.searching() {
            true => self
                .start
                .hits
                .get(self.start.selected)
                .map(|hit| hit.index),
            false => self.pinned.get(self.start.selected).copied(),
        }
    }

    /// 日历翻页。
    pub fn shift_month(&mut self, forward: bool) {
        self.month = match forward {
            true => self.month.next(),
            false => self.month.previous(),
        };
    }
}

/// 按查询过滤条目，得分高的在前；同分时按名字升序（短名更可能是目标）。
pub fn filter(entries: &[AppEntry], query: &str) -> Vec<Hit> {
    let mut hits: Vec<Hit> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let found = fuzzy::fuzzy(query, &entry.haystack())?;
            Some(Hit {
                index,
                score: found.score,
                positions: found.positions,
            })
        })
        .collect();

    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| entries[a.index].name.cmp(&entries[b.index].name))
    });
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn entry(name: &str, comment: &str) -> AppEntry {
        AppEntry {
            name: name.into(),
            comment: comment.into(),
            exec: "true".into(),
            icon: String::new(),
            terminal: false,
            keywords: Vec::new(),
            source: PathBuf::from("/tmp/x.desktop"),
        }
    }

    fn entries() -> Vec<AppEntry> {
        vec![
            entry("文件管理器", "浏览本地文件"),
            entry("Firefox", "浏览器"),
            entry("终端", "命令行"),
        ]
    }

    #[test]
    fn empty_query_lists_everything() {
        let hits = filter(&entries(), "");
        assert_eq!(hits.len(), 3);
    }

    #[test]
    fn query_narrows_results() {
        let hits = filter(&entries(), "fire");
        assert_eq!(hits.len(), 1);
        assert_eq!(entries()[hits[0].index].name, "Firefox");
    }

    #[test]
    fn best_match_comes_first() {
        let hits = filter(&entries(), "文件");
        assert_eq!(entries()[hits[0].index].name, "文件管理器");
    }

    #[test]
    fn selection_stays_in_bounds() {
        let mut launcher = Launcher::default();
        launcher.move_down(3);
        launcher.move_down(3);
        launcher.move_down(3);
        assert_eq!(launcher.selected, 2);
        launcher.move_up(3);
        assert_eq!(launcher.selected, 1);
        launcher.clamp(1);
        assert_eq!(launcher.selected, 0);
    }

    #[test]
    fn wheel_scrolls_and_clamps_at_ends() {
        // 20 项、可见 6 行：滚轮一格走两行，选中项在屏幕上不动、列表跟着走；
        // 到两头偏移先停住，选中项收口到边界。
        let visible = crate::layout::VISIBLE_ROWS;
        let mut launcher = Launcher::default();
        launcher.scroll(2.0, 20);
        assert_eq!(launcher.selected, 2);
        assert_eq!(launcher.offset(), 2);
        launcher.scroll(-2.0, 20);
        assert_eq!(launcher.selected, 0);
        assert_eq!(launcher.offset(), 0);
        launcher.scroll(100.0, 20);
        assert_eq!(launcher.selected, 20 - visible);
        assert_eq!(launcher.offset(), 20 - visible);
        launcher.scroll(-100.0, 20);
        assert_eq!(launcher.selected, 0);
        assert_eq!(launcher.offset(), 0);
    }

    #[test]
    fn one_wheel_notch_does_not_jump_to_the_end() {
        // 一屏 6 行、20 项：滚一格必须还能看见中间的应用，而不是直接见底。
        let mut launcher = Launcher::default();
        launcher.scroll(2.0, 20);
        assert!(launcher.offset() > 0, "一格至少要走一行");
        assert!(
            launcher.offset() < 20 - crate::layout::VISIBLE_ROWS,
            "一格不能直接滚到底"
        );
    }

    #[test]
    fn wheel_scroll_keeps_the_selection_on_screen() {
        // 滚到底后选中项仍在窗口内，不会出现「选中项在屏幕外」的画面。
        let visible = crate::layout::VISIBLE_ROWS;
        let mut launcher = Launcher::default();
        launcher.scroll(100.0, 20);
        let first = launcher.offset();
        assert!(launcher.selected >= first);
        assert!(launcher.selected < first + visible);
    }

    #[test]
    fn half_row_scroll_is_preserved_for_trackpads() {
        // 触控板给出的是小数行数，偏移要能停在两行之间，不能取整丢成整数。
        let mut launcher = Launcher::default();
        launcher.scroll(0.5, 20);
        assert!((launcher.scroll - 0.5).abs() < 0.01);
        assert_eq!(launcher.offset(), 0);
    }

    #[test]
    fn wheel_scroll_on_empty_list_is_noop() {
        let mut launcher = Launcher {
            query: String::new(),
            selected: 4,
            scroll: 2.0,
        };
        launcher.scroll(2.0, 0);
        assert_eq!(launcher.selected, 0);
        assert_eq!(launcher.offset(), 0);
    }

    #[test]
    fn start_grid_moves_by_cells_and_stays_inside_one_row() {
        // 6 列 3 行：左右在行内走，到边界就停；上下整行跨 6 格。
        let mut start = Start::default();
        let total = START_COLS * START_ROWS;
        start.grid_move(1, 0, total);
        assert_eq!(start.selected, 1);
        for _ in 0..START_COLS {
            start.grid_move(-1, 0, total);
        }
        // 第一列再往左停在原地，不能绕到上一行的末尾。
        assert_eq!(start.selected, 0);
        start.grid_move(0, 1, total);
        assert_eq!(start.selected, START_COLS);
        start.grid_move(0, 1, total);
        assert_eq!(start.selected, START_COLS * 2);
        // 只有三行，再往下就停在最后一个格子。
        start.grid_move(0, 1, total);
        assert_eq!(start.selected, total - 1);
    }

    #[test]
    fn start_wheel_scrolls_one_notch_without_jumping_to_the_end() {
        // 20 条结果、可见 5 行：一格滚轮走两行，能看见中间的应用。
        let visible = START_VISIBLE_ROWS;
        let mut start = Start::default();
        start.scroll_results(2.0, 20);
        assert_eq!(start.offset(), 2);
        assert!(start.offset() < 20 - visible, "一格不能直接滚到底");
        for _ in 0..20 {
            start.scroll_results(2.0, 20);
        }
        assert_eq!(start.scroll, (20 - visible) as f32);
        // 到底之后选中项仍停在可见窗口里，不会继续往外跑。
        assert!(start.selected >= start.offset());
        assert!(start.selected < start.offset() + visible);
    }

    #[test]
    fn start_grid_scroll_stops_at_the_last_page() {
        // 24 个固定项 = 4 行，一页 3 行，最多翻一行。
        let mut start = Start::default();
        start.scroll_grid(2.0, 24);
        assert_eq!(start.page, 1.0);
        start.scroll_grid(-5.0, 24);
        assert_eq!(start.page, 0.0);
        // 固定项铺不满一页时根本翻不动。
        start.scroll_grid(3.0, START_COLS);
        assert_eq!(start.page, 0.0);
    }

    #[test]
    fn start_half_row_scroll_is_preserved_for_trackpads() {
        // 网格同样要能停在两行之间，否则触控板滚一格就是一次硬跳。
        let mut start = Start::default();
        start.scroll_grid(0.5, 24);
        assert!((start.page - 0.5).abs() < 0.01);
    }

    #[test]
    fn start_entry_uses_the_grid_or_the_results() {
        // 空查询时指向固定区，输入后指向命中列表：两个下标语义不同，
        // 混用会让回车打开错误的条目。
        let mut panel = Panel::new(0);
        panel.pinned = vec![2, 0];
        panel.start.selected = 1;
        assert_eq!(panel.start_entry(), Some(0));

        panel.start.push_char('f');
        panel.refilter_start(&entries());
        panel.start.selected = 0;
        assert_eq!(panel.start_entry(), Some(1));
    }

    #[test]
    fn repin_puts_the_default_list_first_and_fills_the_rest() {
        // 默认清单里的应用按文件名排在最前，其余应用按名字补齐空位。
        let mut list = entries();
        list.push(AppEntry {
            source: PathBuf::from("/tmp/firefox.desktop"),
            ..entry("Firefox", "浏览器")
        });
        let mut panel = Panel::new(0);
        panel.repin(&list);
        assert_eq!(
            panel.pinned.first(),
            Some(&3),
            "默认清单里的 firefox 排最前"
        );
        assert_eq!(panel.pinned.len(), list.len(), "空位由其余应用补齐");
        // 同一个应用不会被固定两次。
        let mut unique = panel.pinned.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), panel.pinned.len());
    }

    #[test]
    fn launcher_entry_is_pinned_and_searchable() {
        // 开始菜单曾经只固定了一份不存在的 `yl-panel` 条目，结果整套组件
        // 里唯独「启动器」既不在网格里、也搜不到。这里用渲染出来的那份
        // 条目核对两件事：固定区能固定它，中英文查询都能命中。
        let entries = vec![AppEntry {
            name: "YL-启动器".into(),
            comment: "搜索并打开所有已安装应用".into(),
            exec: "yl panel launcher".into(),
            icon: "system-search".into(),
            terminal: false,
            keywords: vec!["yl".into(), "launcher".into(), "启动器".into()],
            source: PathBuf::from("/tmp/yl-launcher.desktop"),
        }];
        let mut panel = Panel::new(0);
        panel.repin(&entries);
        assert_eq!(panel.pinned, vec![0], "开始菜单必须固定启动器");

        for query in ["launcher", "启动", "yl"] {
            panel.start.query = query.into();
            panel.refilter_start(&entries);
            assert_eq!(
                panel.start.hits.len(),
                1,
                "查询 {query} 应该命中启动器"
            );
        }
    }

    #[test]
    fn clipboard_wheel_scrolls_within_bounds() {
        let mut clipboard = Clipboard::default();
        clipboard.set_entries((0..20).map(|n| format!("条目 {n}")).collect());
        clipboard.scroll(3);
        assert_eq!(clipboard.selected, 3);
        clipboard.scroll(-1);
        assert_eq!(clipboard.selected, 2);
        clipboard.scroll(100);
        assert_eq!(clipboard.selected, 19);
        clipboard.scroll(-100);
        assert_eq!(clipboard.selected, 0);
        assert_eq!(clipboard.offset, 0);
    }

    #[test]
    fn typing_resets_selection() {
        let mut launcher = Launcher {
            query: String::new(),
            selected: 5,
            scroll: 3.0,
        };
        launcher.push_char('a');
        assert_eq!(launcher.selected, 0);
        assert_eq!(launcher.offset(), 0);
        launcher.backspace();
        assert_eq!(launcher.query, "");
    }

    #[test]
    fn panel_refilter_keeps_selection_valid() {
        let entries = entries();
        let mut panel = Panel::new(0);
        panel.refilter(&entries);
        panel.launcher.selected = 2;
        panel.launcher.push_char('终');
        panel.refilter(&entries);
        assert_eq!(panel.launcher.selected, 0);
        assert_eq!(panel.hits.len(), 1);
        assert_eq!(
            entries[panel.selected_entry().expect("有选中项")].name,
            "终端"
        );
    }

    #[test]
    fn launcher_lists_nothing_until_typed() {
        // 启动器空查询不铺全量清单：没有输入就没有结果，也就没有「默认选中
        // 第一行」这件事——否则回车或随手一点就会开出排在最前的应用（字母序
        // 第一常常是系统自带的 Alacritty），看起来就像面板自己乱开终端。
        let entries = entries();
        let mut panel = Panel::new(0);
        panel.refilter(&entries);
        assert!(panel.hits.is_empty());
        assert!(panel.selected_entry().is_none());

        panel.launcher.push_char('终');
        panel.refilter(&entries);
        assert_eq!(panel.hits.len(), 1);
        assert_eq!(
            entries[panel.selected_entry().expect("有选中项")].name,
            "终端"
        );

        panel.launcher.backspace();
        panel.refilter(&entries);
        assert!(panel.hits.is_empty());
        assert!(panel.selected_entry().is_none());
    }

    #[test]
    fn net_edit_prefills_the_current_address() {
        let settings = IpSettings {
            automatic: false,
            address: Some("10.0.2.15/24".into()),
            gateway: "10.0.2.2".into(),
            dns: vec!["8.8.8.8".into()],
        };
        let edit = NetEdit::new(0, &settings, None, None);
        assert_eq!(edit.mode, IpMode::Manual);
        assert_eq!(edit.ip, "10.0.2.15");
        assert_eq!(edit.prefix, "24");
        assert_eq!(edit.gateway, "10.0.2.2");
        assert_eq!(edit.dns1, "8.8.8.8");
        assert!(edit.check().is_ok());
    }

    #[test]
    fn net_edit_falls_back_to_the_live_address_and_gateway() {
        let settings = IpSettings::default();
        let edit = NetEdit::new(
            1,
            &settings,
            Some("192.168.1.7/16"),
            Some("192.168.1.1"),
        );
        assert_eq!(edit.mode, IpMode::Auto);
        assert_eq!(edit.ip, "192.168.1.7");
        assert_eq!(edit.prefix, "16");
        assert_eq!(edit.gateway, "192.168.1.1");
    }

    #[test]
    fn net_edit_manual_without_an_address_fails_the_check() {
        let settings = IpSettings {
            automatic: false,
            ..IpSettings::default()
        };
        let edit = NetEdit::new(1, &settings, None, None);
        assert!(edit.ip.is_empty());
        assert_eq!(edit.prefix, "24");
        assert!(edit.check().is_err());
    }

    #[test]
    fn net_edit_auto_skips_the_address_check() {
        let edit = NetEdit::new(0, &IpSettings::default(), None, None);
        assert_eq!(edit.mode, IpMode::Auto);
        assert!(edit.check().is_ok());
        // 自动模式下地址三项被藏起来，只剩分配方式与两个 DNS。
        assert_eq!(edit.rows().len(), 3);
        assert!(!edit.rows().contains(&NetField::Address));
    }

    #[test]
    fn net_edit_switching_mode_resets_the_cursor_to_the_segment() {
        let mut edit = NetEdit::new(0, &IpSettings::default(), None, None);
        edit.field = NetField::Dns2;
        edit.toggle_mode();
        assert_eq!(edit.mode, IpMode::Manual);
        // 手动模式行数变多，光标留在 DNS 上会跳过刚出现的地址行。
        assert_eq!(edit.field, NetField::Mode);
        edit.toggle_mode();
        assert_eq!(edit.mode, IpMode::Auto);
    }

    #[test]
    fn net_edit_rejects_bad_addresses() {
        let mut edit = NetEdit::new(
            0,
            &IpSettings {
                automatic: false,
                ..IpSettings::default()
            },
            None,
            None,
        );
        edit.ip = "192.168.1.300".into();
        assert!(edit.check().is_err());
        edit.ip = "192.168.1".into();
        assert!(edit.check().is_err());
        edit.ip = "192.168.1.7".into();
        edit.prefix = "33".into();
        assert!(edit.check().is_err());
        edit.prefix = "24".into();
        edit.gateway = "10.0.0.x".into();
        assert!(edit.check().is_err());
        edit.gateway = String::new();
        assert!(edit.check().is_ok());
    }

    #[test]
    fn net_edit_rejects_a_dns_without_a_preferred_one() {
        let mut edit = NetEdit::new(0, &IpSettings::default(), None, None);
        edit.dns2 = "1.1.1.1".into();
        assert!(edit.check().is_err());
        edit.dns1 = "8.8.8".into();
        assert!(edit.check().is_err());
        edit.dns1 = "8.8.8.8".into();
        assert!(edit.check().is_ok());
        assert_eq!(edit.dns(), vec!["8.8.8.8", "1.1.1.1"]);
    }

    #[test]
    fn net_edit_only_accepts_numeric_input() {
        let mut edit = NetEdit::new(0, &IpSettings::default(), None, None);
        edit.field = NetField::Address;
        assert!(!edit.push('a'));
        assert!(edit.push('1'));
        assert!(edit.push('.'));
        assert_eq!(edit.ip, "1.");
        assert!(edit.backspace());
        assert_eq!(edit.ip, "1");
        assert!(edit.backspace());
        assert!(edit.ip.is_empty());
        assert!(!edit.backspace());
    }

    #[test]
    fn net_edit_segment_row_is_not_text_input() {
        let mut edit = NetEdit::new(0, &IpSettings::default(), None, None);
        assert_eq!(edit.field, NetField::Mode);
        assert!(!edit.push('1'));
        assert!(!edit.backspace());
    }

    #[test]
    fn net_edit_moves_between_fields_without_wrapping_up() {
        let mut edit = NetEdit::new(0, &IpSettings::default(), None, None);
        edit.shift_field(false);
        assert_eq!(edit.field, NetField::Mode);
        for _ in 0..8 {
            edit.shift_field(true);
        }
        assert_eq!(edit.field, *edit.rows().last().expect("至少一行"));
    }

    #[test]
    fn net_edit_tab_cycles_back_to_the_first_row() {
        let mut edit = NetEdit::new(0, &IpSettings::default(), None, None);
        for _ in 0..3 {
            edit.cycle_field();
        }
        assert_eq!(edit.field, NetField::Mode);
    }

    #[test]
    fn leaving_network_closes_the_form() {
        let mut panel = Panel::new(0);
        panel.net_edit =
            Some(NetEdit::new(0, &IpSettings::default(), None, None));
        panel.show(View::Calendar);
        assert!(panel.net_edit.is_none());
    }

    #[test]
    fn net_stage_ladders_from_password_back_to_interfaces() {
        let mut panel = Panel::new(0);
        assert_eq!(panel.net_stage(), NetStage::Interfaces);
        panel.wifi_iface = Some(0);
        assert_eq!(panel.net_stage(), NetStage::Wifi);
        panel.wifi_edit = Some(WifiEdit::new(0, "home"));
        assert_eq!(panel.net_stage(), NetStage::Password);
        // 改地址表单压在最上层，即使热点列表还开着也算 Address。
        panel.net_edit =
            Some(NetEdit::new(0, &IpSettings::default(), None, None));
        assert_eq!(panel.net_stage(), NetStage::Address);
        panel.net_edit = None;
        assert_eq!(panel.net_stage(), NetStage::Password);
        panel.wifi_edit = None;
        assert_eq!(panel.net_stage(), NetStage::Wifi);
        panel.net_home();
        assert_eq!(panel.net_stage(), NetStage::Interfaces);
    }

    #[test]
    fn wifi_selection_follows_the_keyboard_and_stops_at_ends() {
        let mut panel = Panel::new(0);
        panel.wifi = (0..8)
            .map(|n| Wifi {
                ssid: format!("net{n}"),
                level: 3,
                security: "WPA2".into(),
                connected: false,
            })
            .collect();
        panel.wifi_reset(0, panel.wifi.clone());
        assert_eq!(panel.wifi_selected, 0);
        assert_eq!(panel.wifi_offset, 0);

        panel.wifi_move(false);
        assert_eq!(panel.wifi_selected, 0);

        for _ in 0..8 {
            panel.wifi_move(true);
        }
        // 8 个热点、一屏 5 行：选中停在最后一条，窗口跟到最底部。
        assert_eq!(panel.wifi_selected, 7);
        assert_eq!(panel.wifi_offset, 8 - WIFI_ROWS);

        panel.wifi_move(false);
        assert_eq!(panel.wifi_selected, 6);
        // 往回一格仍在窗口内，起点不动，避免整列乱跳。
        assert_eq!(panel.wifi_offset, 8 - WIFI_ROWS);
    }

    #[test]
    fn wifi_follow_keeps_short_lists_at_the_top() {
        let mut panel = Panel::new(0);
        panel.wifi = vec![Wifi {
            ssid: "only".into(),
            level: 4,
            security: String::new(),
            connected: true,
        }];
        panel.wifi_offset = 3;
        panel.wifi_follow(0);
        assert_eq!(panel.wifi_offset, 0);
    }

    #[test]
    fn wifi_edit_only_accepts_printable_ascii() {
        let mut edit = WifiEdit::new(0, "home");
        assert!(!edit.push('\n'));
        assert!(!edit.push('中'));
        assert!(edit.push('p'));
        assert!(edit.push('1'));
        assert_eq!(edit.password, "p1");
        assert_eq!(edit.masked(), "••");
        assert!(edit.backspace());
        assert!(edit.backspace());
        assert!(!edit.backspace());
    }

    #[test]
    fn wifi_edit_rejects_an_empty_password() {
        let edit = WifiEdit::new(0, "home");
        assert!(edit.check().is_err());
    }

    #[test]
    fn view_names_roundtrip() {
        for view in [
            View::Launcher,
            View::Calendar,
            View::Quick,
            View::Clipboard,
            View::Audio,
            View::Network,
            View::Start,
        ] {
            assert_eq!(View::from_name(view.name()), view);
        }
        assert_eq!(View::from_name("未知"), View::Launcher);
        assert_eq!(View::Launcher.next(), View::Calendar);
        assert_eq!(View::Quick.next(), View::Clipboard);
        assert_eq!(View::Clipboard.next(), View::Audio);
        assert_eq!(View::Audio.next(), View::Network);
        // 开始菜单不在 Tab 循环里，落到它之后一律回到启动器。
        assert_eq!(View::Network.next(), View::Launcher);
        assert_eq!(View::Start.next(), View::Launcher);
    }

    #[test]
    fn clipboard_filters_case_insensitively() {
        let mut clipboard = Clipboard::default();
        clipboard.set_entries(vec!["Hello World".into(), "second".into()]);
        assert_eq!(clipboard.hits.len(), 2);
        clipboard.push_char('w');
        assert_eq!(clipboard.hits, vec![0]);
        clipboard.backspace();
        assert_eq!(clipboard.hits.len(), 2);
    }

    #[test]
    fn clipboard_failure_clears_entries() {
        let mut clipboard = Clipboard::default();
        clipboard.set_entries(vec!["keep".into()]);
        clipboard.fail("yld 未运行".into());
        assert!(clipboard.entries.is_empty());
        assert!(clipboard.selected_entry().is_none());
        assert_eq!(clipboard.error.as_deref(), Some("yld 未运行"));
    }

    #[test]
    fn clipboard_selection_stays_in_bounds() {
        let mut clipboard = Clipboard::default();
        clipboard.set_entries(vec!["a".into(), "b".into()]);
        clipboard.move_down();
        clipboard.move_down();
        assert_eq!(clipboard.selected, 1);
        clipboard.move_up();
        assert_eq!(clipboard.selected, 0);
        clipboard.push_char('a');
        assert_eq!(clipboard.selected, 0);
        assert_eq!(clipboard.selected_text(), Some("a"));
    }

    #[test]
    fn showing_calendar_resets_to_current_month() {
        let today = yl_core::civil::days_from_civil(2026, 12, 9);
        let mut panel = Panel::new(today);
        panel.shift_month(true);
        panel.shift_month(true);
        panel.show(View::Calendar);
        assert_eq!(panel.month, YearMonth::new(2026, 12));
    }
}
