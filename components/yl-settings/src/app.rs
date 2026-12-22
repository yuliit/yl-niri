//! 设置组件：窗口生命周期、事件分发、配置写回。
//!
//! 每次改动都走「读文本 → 改一行 → 写回 → 通知 yld 重载」这一条链路，
//! 因此设置窗口不需要维护自己的配置副本，也不会出现界面与文件不一致。

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

use yl_core::config::DockMode;
use yl_core::desktop::AppEntry;
use yl_core::keymap::{self, NamedKey};
use yl_core::paths;
use yl_core::wallgen;
use yl_ipc::transport::{self, Listener};
use yl_ipc::{Component, ComponentRequest, Request, Response};
use yl_ui::paint::Canvas;
use yl_ui::pace;
use yl_ui::{
    caret_lit, caret_remaining, load_config, palette_from, text_engine_for,
    DrawerTransition, FeedbackSet, Frame, FrameUpload, MotionSpec, Shape,
    Slide, SpringSet, TextEngine, Tokens, TypeScale,
};
use yl_wayland::{
    App, Event, InputEvent, PointerButton, SurfaceId,
};

use crate::account::Account;
use crate::layout::{self, Layout};
use crate::model::{self, Kind, Value, PAGES};
use crate::paint::{self, Hit, PickerEntry, PickerView, Scene};

pub const WIDTH: u32 = 940;
pub const HEIGHT: u32 = 660;

const WHEEL_ROWS: f32 = 2.0;
/// 导航栏一格的滚动距离：页项高度，滚动步长与行高对齐。
const NAV_WHEEL_ROWS: f32 = layout::NAV_ITEM_H;
/// 缩略图角半径：与磁贴描边共用同一个常量，圆角才对得上。
const THUMB_RADIUS: f32 = layout::TILE_RADIUS;

struct Picker {
    /// 当前浏览的目录。弹窗以目录为单位逐级进出，不依赖外部对话框，
    /// 因此从根目录到任意挂载点都能走到。
    dir: PathBuf,
    /// 目录的显示串（家目录缩成 `~`），只在换目录时算一次。
    label: String,
    entries: Vec<PickerEntry>,
    scroll: f32,
    hover: Option<usize>,
    /// 指针按下时落在的条目，松手清空。
    press: Option<usize>,
    /// 指针是否停在「上级目录」按钮上。
    hover_up: bool,
    /// 指针是否在「上级目录」上按下。
    press_up: bool,
}

/// 侧栏头部两颗按钮的槽位：0 头像、1 搜索框。
fn head_slot(hit: &Hit) -> Option<usize> {
    if hit.avatar {
        Some(0)
    } else if hit.search {
        Some(1)
    } else {
        None
    }
}

/// 展开中的多选行菜单。
///
/// 只存「哪一行、选中第几项」，几何由绘制层按当前滚动位置现算，
/// 因此窗口缩放或行滚动时菜单会跟着控件走，不需要额外同步。
struct ChoiceMenu {
    /// 展开菜单的设置行下标。
    row: usize,
    /// 选项标签，直接借用行定义里的静态切片。
    entries: &'static [&'static str],
    /// 当前选中项。
    selected: usize,
    /// 指针悬停 / 按下的选项。
    hover: Option<usize>,
    press: Option<usize>,
    /// 抽屉：面板从控件那一侧滑出来，收起时原路推回去，不是突然出现 / 消失。
    drawer: DrawerTransition,
}

struct SettingsApp {
    page: usize,
    values: Vec<Value>,
    scroll: f32,
    /// 导航栏滚动位置（像素）：页数多到一列放不下时，滚轮在侧栏上滚它。
    nav_scroll: f32,
    /// 指针是否停在导航栏上，决定滚轮滚导航还是滚内容。
    pointer_sidebar: bool,
    /// 侧栏搜索框里的文字与聚焦状态。
    search: String,
    focus_search: bool,
    /// 搜索框光标：锚点定相位，`caret_on` 是这一帧的相位快照。
    ///
    /// 相位由「距锚点多久」直接算，不靠每帧累加：等待间隔被空闲上限截断
    /// 时，累加式相位会越走越慢，最后停在同一侧不闪。
    caret_anchor: Instant,
    caret_on: bool,
    /// 导航栏实际显示的行：空搜索时是「分组头 + 页项」，搜索时是平铺的命中项。
    nav: Vec<model::NavEntry>,
    /// 一级分组的展开状态，按 `NAV_GROUPS` 的下标索引。
    expanded: Vec<bool>,
    /// 每个一级分组一条抽屉：布尔状态只决定「往哪走」，行高走这条弹簧。
    ///
    /// 点下分组头之后，整组像抽屉一样平滑推回去 / 拉出来，而不是整列一步
    /// 跳变；行程就是整组的高度，进度 `0` 时整组收没了。
    nav_open: Vec<DrawerTransition>,
    /// 侧栏头部的悬停 / 按下：0 头像、1 搜索框。
    head: FeedbackSet,
    hover_head: Option<usize>,
    press_head: Option<usize>,
    /// Shift 是否按下：可打印字符要靠它换算大小写与符号。
    shift: bool,
    /// 其余修饰键是否按住：捕获快捷键时要把它们拼进组合键。
    ///
    /// 与 `shift` 一样由主循环按 evdev 按下 / 松开事件维护，松手即清零，
    /// 因此不会出现「上一次的组合键残留到下一次捕获」。
    ctrl: bool,
    alt: bool,
    sup: bool,
    /// 正在捕获新键位的快捷键行；`None` 表示没在捕获。
    capture: Option<usize>,
    hover_page: Option<usize>,
    hover_row: Option<usize>,
    focus_row: Option<usize>,
    hover_tile: Option<usize>,
    hover_close: bool,
    /// 指针按下时落在的页面项 / 设置行 / 磁贴 / 关闭按钮，松手清空。
    press_page: Option<usize>,
    press_row: Option<usize>,
    press_tile: Option<usize>,
    press_close: bool,
    /// 正在拖动的滑块行；`None` 表示没在拖动。
    ///
    /// 拖动期间只改内存里的值、松手才落盘：滑块一秒能走几十个像素，每一步
    /// 都写配置并通知守护进程重渲染，等于把磁盘和 CPU 一起拖垮。
    drag_row: Option<usize>,
    /// 四组控件的悬停 / 按下进度，驱动平滑过渡。
    pages: FeedbackSet,
    rows: FeedbackSet,
    tiles: FeedbackSet,
    close: FeedbackSet,
    /// 图片选择弹窗条目的悬停 / 按下进度。
    picker_rows: FeedbackSet,
    /// 弹窗里「上级目录」按钮的悬停 / 按下进度。
    picker_up: FeedbackSet,
    /// 下拉菜单条目的悬停 / 按下进度。
    menu_rows: FeedbackSet,
    /// 侧栏选中高亮块的滑动位置，单位是「第几项」，可能是小数。
    nav_pill: Slide,
    /// 开关滑块的过渡进度，按行下标索引；非开关行恒为 0。
    switches: SpringSet,
    /// 开关目标的暂存缓冲，避免每帧分配。
    switch_targets: Vec<f32>,
    /// 当前动效参数：新建的抽屉过渡都用它，重载配置时一起更新。
    motion: MotionSpec,
    thumbs: Vec<Canvas>,
    thumb_size: (u32, u32),
    active_tile: Option<usize>,
    /// 当前壁纸来自本地图片时的路径；内置风格时为 `None`。
    wallpaper_file: Option<String>,
    /// 「应用」页扫描出来的条目；其它页为空。
    apps: Vec<AppEntry>,
    /// 当前登录账户：用户页的头像、姓名与只读信息都来自它。
    account: Account,
    picker: Option<Picker>,
    menu: Option<ChoiceMenu>,
    /// 用户点了关闭按钮或按 Esc 请求退出。
    quit: bool,
    sidebar_right: bool,
    tokens: Tokens,
    shape: Shape,
    scale: TypeScale,
    font: String,
    size: (u32, u32),
}

impl SettingsApp {
    fn new() -> Self {
        let config = load_config();
        let palette = palette_from(&config);
        let tokens = Tokens::from_palette(&palette);
        let shape =
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        let scale = TypeScale::from_base(config.bar.font_size);
        let sidebar_right = matches!(
            config.settings.sidebar,
            yl_core::config::SidebarSide::Right
        );
        let mut app = Self {
            page: 0,
            values: Vec::new(),
            scroll: 0.0,
            nav_scroll: 0.0,
            pointer_sidebar: false,
            search: String::new(),
            focus_search: false,
            caret_anchor: Instant::now(),
            caret_on: true,
            nav: model::nav_entries(&vec![true; model::NAV_GROUPS.len()]),
            expanded: vec![true; model::NAV_GROUPS.len()],
            nav_open: vec![
                DrawerTransition::new(MotionSpec::from_config(
                    &config.motion
                ));
                model::NAV_GROUPS.len()
            ],
            head: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            hover_head: None,
            press_head: None,
            shift: false,
            ctrl: false,
            alt: false,
            sup: false,
            capture: None,
            hover_page: None,
            hover_row: None,
            focus_row: None,
            hover_tile: None,
            hover_close: false,
            press_page: None,
            press_row: None,
            press_tile: None,
            press_close: false,
            drag_row: None,
            pages: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            rows: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            tiles: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            close: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            picker_rows: FeedbackSet::new(MotionSpec::from_config(
                &config.motion,
            )),
            picker_up: FeedbackSet::new(MotionSpec::from_config(
                &config.motion,
            )),
            menu_rows: FeedbackSet::new(MotionSpec::from_config(
                &config.motion,
            )),
            nav_pill: Slide::new(MotionSpec::from_config(&config.motion)),
            switches: SpringSet::new(MotionSpec::from_config(&config.motion)),
            switch_targets: Vec::new(),
            motion: MotionSpec::from_config(&config.motion),
            thumbs: Vec::new(),
            thumb_size: (0, 0),
            active_tile: None,
            wallpaper_file: None,
            apps: Vec::new(),
            account: Account::load(),
            picker: None,
            menu: None,
            quit: false,
            sidebar_right,
            tokens,
            shape,
            scale,
            font: config.bar.font.clone(),
            size: (WIDTH, HEIGHT),
        };
        app.refresh();
        // 首次打开时开关直接落在真实取值，不从 0 滑上来。
        app.reset_switches();
        // 分组展开进度同理：刚出现时整列就该是展开的，不该再滑一遍。
        app.reset_nav_open();
        app
    }

    fn layout(&self) -> Layout {
        layout::compute(
            self.size.0 as f32,
            self.size.1 as f32,
            self.sidebar_right,
            self.gallery_tiles(),
        )
    }

    /// 按搜索词与分组展开状态重算导航行，并把滚动位置夹回新的范围。
    fn rebuild_nav(&mut self) {
        self.nav = if self.search.trim().is_empty() {
            let open: Vec<f32> = self
                .nav_open
                .iter()
                .map(DrawerTransition::progress)
                .collect();
            model::nav_entries_open(&self.expanded, &open)
        } else {
            model::search_entries(&self.search)
        };
        let max = layout::nav_max_scroll(&self.layout(), &self.nav);
        self.nav_scroll = self.nav_scroll.clamp(0.0, max);
    }

    /// 设定某个分组的开合：布尔状态与抽屉一起改，两者不会走岔。
    fn set_group_open(&mut self, group: usize, open: bool) {
        let Some(flag) = self.expanded.get_mut(group) else {
            return;
        };
        *flag = open;
        if let Some(drawer) = self.nav_open.get_mut(group) {
            if open {
                drawer.open();
            } else {
                drawer.close();
            }
        }
    }

    /// 把抽屉的当前进度写回导航行：页项行高与高亮块都按它连续缩放。
    ///
    /// 搜索结果是一列平铺的页项，没有可折叠的分组，因此跳过。
    fn apply_nav_reveal(&mut self) {
        if !self.search.trim().is_empty() {
            return;
        }
        let open: Vec<f32> = self
            .nav_open
            .iter()
            .map(DrawerTransition::progress)
            .collect();
        for entry in &mut self.nav {
            if entry.page.is_some() {
                entry.reveal = open.get(entry.group).copied().unwrap_or(1.0);
            }
        }
        // 整列变短后原来的滚动位置可能已经越界，夹回来才看得见最后一行。
        let max = layout::nav_max_scroll(&self.layout(), &self.nav);
        self.nav_scroll = self.nav_scroll.clamp(0.0, max);
    }

    /// 行里记的展开进度是否已经和抽屉对不上。
    ///
    /// 弹簧停稳的那一帧会把进度直接吸到目标，但 `sync` 此时返回的是
    /// 「没有动画了」，只看返回值的调用方会漏掉这次变化。这里逐行比对，
    /// 收尾那一帧才能把行高写回成整整齐齐的 0 或 1。
    fn nav_reveal_stale(&self) -> bool {
        self.nav.iter().any(|entry| {
            if entry.page.is_none() {
                return false;
            }
            let open = self
                .nav_open
                .get(entry.group)
                .map_or(1.0, DrawerTransition::progress);
            entry.reveal != open
        })
    }

    /// 抽屉进度直接落到布尔状态上。
    ///
    /// 首次打开、重载配置时行下标换了含义，沿用旧进度会看到整列从别的位置
    /// 滑过来，属于纯粹的视觉噪音。
    fn reset_nav_open(&mut self) {
        for (drawer, open) in self.nav_open.iter_mut().zip(&self.expanded) {
            if *open {
                drawer.open();
            } else {
                drawer.close();
            }
            drawer.settle();
        }
        self.apply_nav_reveal();
    }

    /// 当前页在页项里的位置（分组头不占位）。
    ///
    /// 折叠的分组也照样占位（只是行高收成 0），因此这里始终能给出槽位：
    /// 高亮块因此可以跟着那一行原地收缩，而不是跳到别的行上去。
    fn nav_slot(&self) -> Option<usize> {
        self.nav
            .iter()
            .filter(|entry| entry.page.is_some())
            .position(|entry| entry.page == Some(self.page))
    }

    /// 高亮块的滑动目标：页项不在当前列里（例如被搜索筛掉）时取 `-1`，
    /// 高亮自然淡出。
    fn nav_pill_target(&self) -> f32 {
        self.nav_slot().map_or(-1.0, |slot| slot as f32)
    }

    /// 结构变化后把高亮块直接落到目标槽位。
    ///
    /// 改搜索词会让整列在「分组 + 页项」与「平铺命中项」之间换形，槽位下标
    /// 随之整体跳变；此时若还按弹簧滑动，高亮块会从旧槽位一路滑过别的行再
    /// 落到新位置，看起来像是「选错了页」。结构变化本来就没有可插值的起点，
    /// 直接落位更符合直觉。折叠分组不算结构变化：行序不变，只有行高在变。
    fn snap_nav_pill(&mut self) {
        self.nav_pill.snap_to(self.nav_pill_target());
    }

    /// 展开 / 收起一级分组。
    ///
    /// 这里只翻转布尔目标，行高交给抽屉的弹簧：点下分组头的同一帧整组开始
    /// 收缩，而不是整列一步跳到新布局。
    fn toggle_group(&mut self, group: usize) {
        let Some(open) = self.expanded.get(group).copied() else {
            return;
        };
        self.set_group_open(group, !open);
        // 重建只为把箭头朝向翻过来；此时抽屉还没推进，几何不会跳。
        self.rebuild_nav();
        self.press_page = None;
        self.hover_page = None;
        self.pages.clear();
    }

    /// 让当前页所在的分组保持展开：从搜索、键盘或其它入口切页时都要走一遍。
    fn reveal_page(&mut self, page: usize) {
        let Some(group) = model::group_of(page) else {
            return;
        };
        if self.expanded.get(group) == Some(&false) {
            self.set_group_open(group, true);
            self.rebuild_nav();
        }
    }

    /// 壁纸页才显示画廊，其它页给 0 让行列表占满。
    fn gallery_tiles(&self) -> usize {
        if PAGES[self.page].id == "wallpaper" {
            model::STYLE_OPTIONS.len()
        } else {
            0
        }
    }

    fn rows(&self) -> usize {
        layout::visible_rows(&self.layout())
    }

    fn is_apps(&self) -> bool {
        PAGES[self.page].id == "apps"
    }

    /// 当前页可滚动的条目数：应用页是扫描结果，其它页是配置行。
    fn item_count(&self) -> usize {
        if self.is_apps() {
            self.apps.len()
        } else {
            PAGES[self.page].rows.len()
        }
    }

    /// 从配置文件重新读取当前页的所有值。
    fn refresh(&mut self) {
        let text = read_config();
        let page = &PAGES[self.page];
        self.values = page
            .rows
            .iter()
            .map(|row| model::read(&text, row))
            .collect();
        if page.id == "apps" {
            self.apps = yl_core::desktop::installed();
            self.scroll = 0.0;
        }
        if page.id == "user" {
            self.account.refresh_avatar();
        }
        self.active_tile = self.current_style(&text);
        self.wallpaper_file = self.current_file(&text);
        self.ensure_thumbs();
    }

    /// 当前壁纸来自本地图片时的路径；内置风格时返回 `None`。
    ///
    /// 画廊只为内置风格留格子，来源是文件时一张都不会高亮，绘制层据此
    /// 在标题行右侧补一句说明。
    fn current_file(&self, text: &str) -> Option<String> {
        let page = &PAGES[self.page];
        if page.id != "wallpaper" {
            return None;
        }
        let source = page
            .rows
            .iter()
            .find(|row| row.key == "source")
            .map(|row| model::read(text, row));
        if !matches!(source, Some(Value::Choice { index: 1 })) {
            return None;
        }
        page.rows
            .iter()
            .find(|row| row.key == "path")
            .map(|row| model::read(text, row).text(row.kind))
            .filter(|path| !path.is_empty())
    }

    /// 当前正在使用的内置风格下标：来源是文件时画廊不高亮任何一张。
    fn current_style(&self, text: &str) -> Option<usize> {
        if PAGES[self.page].id != "wallpaper" {
            return None;
        }
        let source = PAGES[self.page]
            .rows
            .iter()
            .find(|row| row.key == "source")
            .map(|row| model::read(text, row));
        if matches!(source, Some(Value::Choice { index: 1 })) {
            return None;
        }
        let style = PAGES[self.page]
            .rows
            .iter()
            .find(|row| row.key == "generate")
            .map(|row| model::read(text, row))?;
        match style {
            Value::Choice { index } => Some(index),
            _ => None,
        }
    }

    /// 缩略图按磁贴实际像素尺寸生成，尺寸没变就不重画。
    fn ensure_thumbs(&mut self) {
        let Some(gallery) = self.layout().gallery else {
            return;
        };
        let width = gallery.tile_w.round() as u32;
        let height = gallery.tile_h.round() as u32;
        if width == 0 || height == 0 {
            return;
        }
        if self.thumb_size == (width, height)
            && self.thumbs.len() == model::STYLE_OPTIONS.len()
        {
            return;
        }
        let base = wall_base_color();
        self.thumbs = model::STYLE_OPTIONS
            .iter()
            .filter_map(|name| wallgen::Style::parse(name))
            .map(|style| thumb_canvas(style, width, height, base))
            .collect();
        self.thumb_size = (width, height);
    }

    fn reload(&mut self) {
        let config = load_config();
        let palette = palette_from(&config);
        self.tokens = Tokens::from_palette(&palette);
        self.shape =
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        self.scale = TypeScale::from_base(config.bar.font_size);
        self.font = config.bar.font.clone();
        self.sidebar_right = matches!(
            config.settings.sidebar,
            yl_core::config::SidebarSide::Right
        );
        // 动效配置可能变了，所有进度集按新曲线重建。
        let spec = MotionSpec::from_config(&config.motion);
        self.motion = spec;
        self.pages = FeedbackSet::new(spec);
        self.rows = FeedbackSet::new(spec);
        self.tiles = FeedbackSet::new(spec);
        self.close = FeedbackSet::new(spec);
        self.picker_rows = FeedbackSet::new(spec);
        self.picker_up = FeedbackSet::new(spec);
        self.menu_rows = FeedbackSet::new(spec);
        self.head = FeedbackSet::new(spec);
        // 搜索词与导航项在重载后仍然有效，只把槽位对齐到当前页。
        self.rebuild_nav();
        // 行下标对应的键可能变了，展开的菜单直接收起，免得指到别的行。
        self.menu = None;
        // 快捷键捕获同理：重读后行下标可能指向别的键，不能继续往那一行写。
        self.capture = None;
        // 动效配置变了，高亮块的滑动位置直接落到当前页，避免重建后再滑一遍。
        self.nav_pill = Slide::new(spec);
        self.nav_pill.snap_to(self.nav_pill_target());
        // 开关的过渡进度按新曲线重建，但保留「当前滑到哪了」：改开关本身会
        // 触发 yld 广播重载，如果这里直接落到真实取值，滑块动画只跑一两帧
        // 就被掐断，看起来就成了闪过去。
        let previous_switches = self.switches.values().to_vec();
        self.switches = SpringSet::new(spec);
        self.switch_targets.clear();
        // 分组抽屉同理：动效配置换了，整列不该再滑一遍。
        self.nav_open =
            vec![DrawerTransition::new(spec); model::NAV_GROUPS.len()];
        // 主题色可能变了，缩略图得按新底色重画。
        self.thumb_size = (0, 0);
        self.refresh();
        // 播种后第一次同步的 dt 为 0，进度停在原处，之后接着滑向新目标。
        self.switches.seed(&previous_switches);
        let mut targets = std::mem::take(&mut self.switch_targets);
        targets.extend(self.switch_targets());
        self.switch_targets = targets;
        self.switches.sync(&self.switch_targets, Instant::now());
        self.reset_nav_open();
    }

    fn select_page(&mut self, index: usize) {
        if index >= PAGES.len() || index == self.page {
            return;
        }
        self.page = index;
        self.scroll = 0.0;
        self.menu = None;
        // 捕获态绑在具体页的行下标上，换页后行下标换了含义，必须退出。
        self.capture = None;
        // 从搜索结果里选中一页后清空过滤词：留着它会让侧栏继续只剩那几项。
        // 清空后整列恢复完整排布，槽位会整体跳变，因此高亮块只能直接落位。
        let had_search = !self.search.is_empty();
        if had_search {
            self.search.clear();
            self.focus_search = false;
        }
        // 目标页所在的分组若被收起，先展开再算槽位，否则切过去页项是隐形的。
        self.reveal_page(index);
        self.rebuild_nav();
        if had_search {
            self.snap_nav_pill();
        }
        // 页数超过一列时，选中的页必须滚进可视范围，否则键盘切页会切到看不见的项。
        // 排布带分组头与留白，所以可见性判断也用同一份几何，不能拿平铺公式近似。
        if let Some(slot) = self.nav_slot() {
            let layout = self.layout();
            if let Some(rect) =
                layout::nav_geom(&layout, &self.nav, self.nav_scroll)
                    .pages
                    .get(slot)
                    .copied()
            {
                let top = layout::nav_top(&layout);
                let bottom = layout.sidebar.bottom() - layout::PAD;
                if rect.y < top || rect.bottom() > bottom {
                    // 槽位只用来取高亮块矩形；滚动目标按页下标算，两者在
                    // 侧栏跳过某一页（例如账户页只走头像入口）后不再相等。
                    self.nav_scroll =
                        layout::nav_scroll_for_page(&layout, &self.nav, index);
                }
            }
        }
        self.focus_row = None;
        self.hover_row = None;
        self.hover_tile = None;
        self.press_row = None;
        self.press_tile = None;
        self.rows.clear();
        self.tiles.clear();
        self.refresh();
        // 换页后行下标换了含义，开关进度直接落到新页的真实取值，避免串页滑动。
        self.reset_switches();
    }

    /// 写回一行。成功返回 true。
    fn commit(&mut self, row: usize, value: Value) -> bool {
        let Some(def) = PAGES[self.page].rows.get(row) else {
            return false;
        };
        let text = read_config();
        let mut updated = model::apply(&text, def, &value);
        // 改内置风格等于声明「用内置壁纸」：不顺手切回来，旧图片会一直压着它。
        if def.section == "wallpaper" && def.key == "generate" {
            updated = yl_core::toml_patch::set_str(
                &updated,
                "wallpaper",
                "source",
                "builtin",
            );
        }
        if updated == text {
            return false;
        }
        if let Err(error) = write_config(&updated) {
            eprintln!("[yl-settings] 写入失败：{error}");
            return false;
        }
        self.values[row] = value;
        self.refresh();
        if def.section == "wallpaper" && def.key == "source" {
            self.prompt_for_file_if_needed();
        }
        notify_daemon();
        // Dock 的开关要立刻生效：关掉时进程退出，打开时进程补起来。
        if def.section == "bar" && def.key == "dock" {
            let _ = sync_dock();
        }
        true
    }

    /// 切到「图片文件」但当前路径不可用时，直接弹选择框，少一次点击。
    fn prompt_for_file_if_needed(&mut self) {
        let page = &PAGES[self.page];
        if page.id != "wallpaper" {
            return;
        }
        let Some(source) = page.rows.iter().position(|row| row.key == "source")
        else {
            return;
        };
        if !matches!(self.values.get(source), Some(Value::Choice { index: 1 }))
        {
            return;
        }
        let Some(path_row) = page.rows.iter().position(|row| row.key == "path")
        else {
            return;
        };
        let path = self
            .values
            .get(path_row)
            .map(|value| value.text(Kind::Action))
            .unwrap_or_default();
        if !paths::expand_tilde(&path).is_file() {
            self.open_picker();
        }
    }

    fn scene(&self) -> Scene<'_> {
        Scene {
            tokens: &self.tokens,
            shape: &self.shape,
            scale: &self.scale,
            layout: self.layout(),
            page_index: self.page,
            nav_pill: self.nav_pill.value(),
            search: &self.search,
            search_focus: self.focus_search,
            caret_on: self.caret_on,
            account_name: &self.account.name,
            account_detail: &self.account.detail,
            account_avatar: self.account.side_avatar.as_ref(),
            head: &self.head,
            nav: &self.nav,
            switches: self.switches.values(),
            values: &self.values,
            pages: &self.pages,
            rows: &self.rows,
            focus_row: self.focus_row,
            capture: self.capture,
            close: self.close.get(0),
            scroll: self.scroll,
            nav_scroll: self.nav_scroll,
            thumbs: &self.thumbs,
            tiles: &self.tiles,
            active_tile: self.active_tile,
            wallpaper_file: self.wallpaper_file.as_deref(),
            apps: &self.apps,
            picker: self.picker.as_ref().map(|picker| PickerView {
                title: "选择壁纸",
                dir: &picker.label,
                entries: &picker.entries,
                scroll: picker.scroll,
                rows: &self.picker_rows,
                up: self.picker_up.get(0),
            }),
            menu: self.menu.as_ref().map(|menu| paint::MenuView {
                row: menu.row,
                entries: menu.entries,
                selected: menu.selected,
                rows: &self.menu_rows,
                progress: menu.drawer.progress(),
            }),
            user: self.user_view(),
            password: None,
        }
    }

    /// 「用户」页的账户卡片；其它页返回 `None`。
    ///
    /// 头像来源与 [`Account`] 完全一致，绘制层只拿到借用，不做任何解码。
    fn user_view(&self) -> Option<paint::UserView<'_>> {
        if PAGES[self.page].id != "user" {
            return None;
        }
        let account = &self.account;
        Some(paint::UserView {
            user: &account.user,
            name: &account.name,
            detail: &account.detail,
            home: &account.home,
            shell: &account.shell,
            avatar_path: if account.avatar_path.is_empty() {
                "默认头像（首字母）"
            } else {
                account.avatar_path.as_str()
            },
            avatar: account.avatar.as_ref(),
        })
    }

    fn hit(&self, x: f64, y: f64) -> Hit {
        let mut hit = paint::hit(
            &self.layout(),
            &self.nav,
            self.nav_scroll,
            self.scroll,
            x as f32,
            y as f32,
        );
        // 应用页的行数来自扫描结果，几何上算出来的下标可能越界，必须夹掉。
        if self.is_apps() && hit.row.is_some_and(|row| row >= self.apps.len()) {
            hit.row = None;
            hit.control = false;
        }
        // 账户页没有配置行，整页只有卡片与只读信息，行命中一律作废。
        if PAGES[self.page].id == "user" {
            hit.row = None;
            hit.control = false;
        }
        hit
    }

    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        // 修饰键只更新状态，不参与后续处理：捕获快捷键要靠它们拼组合键，
        // 搜索框要靠 Shift 换算大小写。
        if keymap::is_shift(code) {
            self.shift = pressed;
            return false;
        }
        if keymap::is_ctrl(code) {
            self.ctrl = pressed;
            return false;
        }
        if keymap::is_alt(code) {
            self.alt = pressed;
            return false;
        }
        if keymap::is_super(code) {
            self.sup = pressed;
            return false;
        }
        if !pressed {
            return false;
        }
        // 捕获态优先级最高：此时所有按键都归快捷键编辑，不能漏进搜索框或导航。
        if self.capture.is_some() {
            return self.on_capture_key(code);
        }
        if self.picker.is_some() {
            return self.on_picker_key(code);
        }
        if self.menu_interactive() {
            return self.on_menu_key(code);
        }
        // 搜索框聚焦时，可打印字符先进搜索词，其余按键按搜索框语义处理。
        if self.focus_search {
            if let Some(ch) = keymap::text(code, self.shift) {
                self.search.push(ch);
                self.rebuild_nav();
                self.snap_nav_pill();
                self.restart_caret();
                return true;
            }
            return match keymap::named(code) {
                Some(NamedKey::Escape) => {
                    if self.search.is_empty() {
                        self.focus_search = false;
                    } else {
                        self.search.clear();
                        self.rebuild_nav();
                        self.snap_nav_pill();
                        self.restart_caret();
                    }
                    true
                }
                Some(NamedKey::Backspace) => {
                    self.search.pop();
                    self.rebuild_nav();
                    self.snap_nav_pill();
                    self.restart_caret();
                    true
                }
                Some(NamedKey::Enter) => {
                    self.focus_search = false;
                    if let Some(first) =
                        self.nav.iter().find_map(|entry| entry.page)
                    {
                        self.select_page(first);
                    }
                    true
                }
                _ => false,
            };
        } else if keymap::text(code, self.shift) == Some('/') {
            // `/` 直接把焦点送进搜索框，和文件管理器保持同一个习惯。
            self.focus_search = true;
            self.restart_caret();
            return true;
        }
        match keymap::named(code) {
            Some(NamedKey::Tab) => {
                let next = (self.page + 1) % PAGES.len();
                self.select_page(next);
                true
            }
            Some(NamedKey::Escape) => {
                // 有焦点先撤焦点，再按一次就关窗口，与桌面应用的习惯一致。
                if self.focus_row.take().is_none() {
                    self.quit = true;
                }
                true
            }
            Some(NamedKey::Up) => self.move_focus(-1),
            Some(NamedKey::Down) => self.move_focus(1),
            Some(NamedKey::PageUp) => {
                let step = self.rows().max(1) as isize;
                self.move_focus(-step)
            }
            Some(NamedKey::PageDown) => {
                let step = self.rows().max(1) as isize;
                self.move_focus(step)
            }
            Some(NamedKey::Home) => {
                self.focus_row = Some(0);
                self.scroll = 0.0;
                true
            }
            Some(NamedKey::End) => {
                let last = self.item_count().saturating_sub(1);
                self.focus_row = Some(last);
                self.ensure_visible(last);
                true
            }
            Some(NamedKey::Delete) if self.is_apps() => match self.focus_row {
                Some(row) => self.uninstall(row),
                None => false,
            },
            Some(NamedKey::Left) => self.adjust_focus(-1),
            Some(NamedKey::Right) => self.adjust_focus(1),
            Some(NamedKey::Enter) | Some(NamedKey::Space) => {
                self.activate_focus()
            }
            _ => false,
        }
    }

    /// 用合成器下发的修饰键掩码同步状态。
    ///
    /// 焦点切换时合成器会丢掉按键的「松开」事件，只靠按键事件跟踪会留下
    /// 幽灵 Shift，捕获出来的组合键就会凭空多出一项。掩码是 xkb 的修饰键
    /// 状态：bit0 Shift、bit2 Ctrl、bit3 Alt(Mod1)、bit6 Super(Mod4)。
    fn on_modifiers(&mut self, depressed: u32) -> bool {
        self.shift = depressed & (1 << 0) != 0;
        self.ctrl = depressed & (1 << 2) != 0;
        self.alt = depressed & (1 << 3) != 0;
        self.sup = depressed & (1 << 6) != 0;
        false
    }

    /// 捕获态下按下了一个键：修饰键等待、Esc 取消、Backspace 清除、其余写回。
    fn on_capture_key(&mut self, code: u32) -> bool {
        let Some(row) = self.capture else {
            return false;
        };
        // 修饰键本身不提交：组合键要等主键按下才知道写什么。
        if keymap::is_shift(code)
            || keymap::is_ctrl(code)
            || keymap::is_alt(code)
            || keymap::is_super(code)
        {
            return true;
        }
        match keymap::named(code) {
            Some(NamedKey::Escape) => {
                self.capture = None;
                return true;
            }
            // 清空即「不绑定」：写回空字符串，niri 段里这一行就不再生效。
            Some(NamedKey::Backspace) | Some(NamedKey::Delete) => {
                self.capture = None;
                return self.commit(row, Value::Text(String::new()));
            }
            _ => {}
        }
        let Some(name) = keymap::key_name(code) else {
            // 没映射的键（例如修饰键组合之外的按键）直接吞掉，不写入非法键位。
            return true;
        };
        let mods = keymap::Mods {
            ctrl: self.ctrl,
            alt: self.alt,
            shift: self.shift,
            sup: self.sup,
        };
        // 裸键或只有 Shift 的组合会吞掉正常输入，必须带 Mod / Ctrl / Alt。
        if !mods.has_base() {
            return true;
        }
        self.capture = None;
        self.commit(row, Value::Text(keymap::combo(mods, name)))
    }

    /// 进入捕获态：记下行号，下一次按键就写进这一行。
    fn begin_capture(&mut self, row: usize) -> bool {
        self.capture = Some(row);
        self.focus_row = Some(row);
        // 搜索框聚焦时按下的键会先被它吃掉，捕获前必须先交出焦点。
        self.focus_search = false;
        true
    }

    fn move_focus(&mut self, delta: isize) -> bool {
        let count = self.item_count();
        if count == 0 {
            return false;
        }
        let current = self.focus_row.unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, count as isize - 1) as usize;
        self.focus_row = Some(next);
        self.ensure_visible(next);
        true
    }

    fn ensure_visible(&mut self, row: usize) {
        let rows = self.rows().max(1);
        let first = self.scroll.floor().max(0.0) as usize;
        if row < first {
            self.scroll = row as f32;
        } else if row >= first + rows {
            self.scroll = (row + 1 - rows) as f32;
        }
        let max_scroll = self.item_count().saturating_sub(rows) as f32;
        self.scroll = self.scroll.clamp(0.0, max_scroll);
    }

    /// 键盘微调当前行：滑块按步长、多选循环、开关翻转。
    fn adjust_focus(&mut self, direction: i64) -> bool {
        let Some(row) = self.focus_row else {
            return false;
        };
        let Some(def) = PAGES[self.page].rows.get(row) else {
            return false;
        };
        if def.kind == Kind::Action {
            return false;
        }
        let value = self.values[row].clone();
        let next = match def.kind {
            Kind::Toggle | Kind::Switch { .. } => model::toggle(&value),
            Kind::Choice { .. } => model::cycle(&value, def.kind),
            // 快捷键没有「上一个 / 下一个」可言，左右方向键不改它。
            Kind::Key => return false,
            _ => model::nudge(def.kind, &value, direction),
        };
        self.commit(row, next)
    }

    fn activate_focus(&mut self) -> bool {
        let Some(row) = self.focus_row else {
            return false;
        };
        if self.is_apps() {
            return self.launch(row);
        }
        let Some(def) = PAGES[self.page].rows.get(row) else {
            return false;
        };
        if matches!(def.kind, Kind::Choice { .. }) {
            return self.open_choice_menu(row);
        }
        if def.kind == Kind::Key {
            return self.begin_capture(row);
        }
        let value = self.values[row].clone();
        let next = match def.kind {
            Kind::Toggle | Kind::Switch { .. } => model::toggle(&value),
            Kind::Action => {
                self.open_picker();
                return true;
            }
            _ => value,
        };
        self.commit(row, next)
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        let layout = self.layout();
        self.pointer_sidebar = layout.sidebar.w > 0.0
            && layout.sidebar.contains(x as f32, y as f32);
        if self.picker.is_some() {
            let hit = self.picker_hit(x, y);
            let entry = hit.entry;
            let changed = self.picker.as_ref().is_some_and(|picker| {
                picker.hover != entry || picker.hover_up != hit.up
            });
            if let Some(picker) = self.picker.as_mut() {
                picker.hover = entry;
                picker.hover_up = hit.up;
            }
            return changed;
        }
        if self.menu_interactive() {
            let hit = self.menu_hit(x, y);
            let changed = self
                .menu
                .as_ref()
                .is_some_and(|menu| menu.hover != hit.entry);
            if let Some(menu) = self.menu.as_mut() {
                menu.hover = hit.entry;
            }
            return changed;
        }
        // 拖动中的滑块按指针横坐标连续取值；只改内存，松手才落盘。
        let mut dragged = false;
        if let Some(row) = self.drag_row {
            if let Some(def) = PAGES[self.page].rows.get(row) {
                let ratio =
                    paint::ratio_at(&layout, row, self.scroll, x as f32);
                let value = model::from_ratio(def.kind, ratio);
                if self.values.get(row) != Some(&value) {
                    if let Some(slot) = self.values.get_mut(row) {
                        *slot = value;
                    }
                    dragged = true;
                }
            }
        }
        let hit = self.hit(x, y);
        // 悬停只认控件区：行是定位用的，鼠标划过标题不该让开关亮起来。
        let hover_row = hit.row.filter(|_| hit.control || self.is_apps());
        let head = head_slot(&hit);
        let changed = hit.nav != self.hover_page
            || hover_row != self.hover_row
            || hit.tile != self.hover_tile
            || hit.close != self.hover_close
            || head != self.hover_head;
        self.hover_page = hit.nav;
        self.hover_row = hover_row;
        self.hover_tile = hit.tile;
        self.hover_close = hit.close;
        self.hover_head = head;
        changed | dragged
    }

    /// 指针是否落在可拖动的页头空白处。
    ///
    /// 弹窗（选择器 / 下拉菜单）打开时它们铺在页头之上，此时不拖动，
    /// 免得点弹窗空白处把窗口拖走。
    fn drag_handle(&self, x: f64, y: f64) -> bool {
        self.picker.is_none()
            && !self.menu_interactive()
            && paint::chrome_for(&self.layout(), &self.scale)
                .hits_drag(x as f32, y as f32)
    }

    /// 指针按下：记录落点，供松手清空；反馈进度由 [`Self::sync_feedback`] 驱动。
    fn on_press(&mut self, button: PointerButton, x: f64, y: f64) {
        if button != PointerButton::Left {
            return;
        }
        if self.picker.is_some() {
            let hit = self.picker_hit(x, y);
            if let Some(picker) = self.picker.as_mut() {
                picker.press = hit.entry;
                picker.press_up = hit.up;
            }
            return;
        }
        if self.menu_interactive() {
            let hit = self.menu_hit(x, y);
            if let Some(menu) = self.menu.as_mut() {
                menu.press = hit.entry;
            }
            return;
        }
        let hit = self.hit(x, y);
        self.press_page = hit.nav;
        // 按下反馈与悬停一致：只落在控件上，整行不参与。
        self.press_row = hit.row.filter(|_| hit.control || self.is_apps());
        self.press_tile = hit.tile;
        self.press_close = hit.close;
        self.press_head = head_slot(&hit);
        // 按在滑块的轨道上就开始拖动：之后的移动事件按横坐标连续取值，
        // 而不是只在按下的一瞬间取一次（那正是「只能点不能拖」的原因）。
        self.drag_row = match (self.is_apps(), hit.row, hit.control) {
            (false, Some(row), true) => PAGES[self.page]
                .rows
                .get(row)
                .filter(|def| {
                    matches!(def.kind, Kind::Int { .. } | Kind::Float { .. })
                })
                .map(|_| row),
            _ => None,
        };
    }

    /// 指针松手：清掉按下落点，返回是否有状态变化。
    fn on_release(&mut self) -> bool {
        let dragged = self.finish_drag();
        let picker = self.picker.as_mut().is_some_and(|picker| {
            picker.press.take().is_some() | std::mem::take(&mut picker.press_up)
        });
        let menu = self
            .menu
            .as_mut()
            .is_some_and(|menu| menu.press.take().is_some());
        self.press_page.take().is_some()
            | self.press_row.take().is_some()
            | self.press_tile.take().is_some()
            | std::mem::take(&mut self.press_close)
            | std::mem::take(&mut self.press_head).is_some()
            | picker
            | menu
            | dragged
    }

    /// 结束滑块拖动，把停在内存里的最终取值落盘；没在拖动时返回 `false`。
    fn finish_drag(&mut self) -> bool {
        let Some(row) = self.drag_row.take() else {
            return false;
        };
        let Some(value) = self.values.get(row).cloned() else {
            return false;
        };
        self.commit(row, value)
    }

    /// 光标相位从「亮」重新计时。
    ///
    /// 聚焦、敲键之后光标要立刻出现：相位继续沿用旧锚点的话，最坏要等
    /// 一秒才亮，看起来像没响应。
    fn restart_caret(&mut self) {
        self.caret_anchor = Instant::now();
        self.caret_on = true;
    }

    /// 搜索框聚焦时按时间翻转光标相位，返回是否发生了变化。
    fn sync_caret(&mut self, now: Instant) -> bool {
        if !self.focus_search {
            return false;
        }
        let lit = caret_lit(now.duration_since(self.caret_anchor).as_millis());
        if self.caret_on == lit {
            return false;
        }
        self.caret_on = lit;
        true
    }

    /// 静止时的唤醒上限：搜索框聚焦就掐在光标翻转点上醒一次。
    ///
    /// 不把整窗抬到 60fps：光标一秒才翻一次，中间那些帧画出来完全一样。
    fn idle_wait(&self, now: Instant) -> u32 {
        if !self.focus_search {
            return pace::IDLE_WAIT_MS;
        }
        caret_remaining(now.duration_since(self.caret_anchor).as_millis())
            .min(pace::IDLE_WAIT_MS)
    }

    /// 把悬停 / 按下落点推给各进度集，返回是否还有过渡在跑。
    fn sync_feedback(&mut self, now: Instant) -> bool {
        let caret = self.sync_caret(now);
        let pages = self.pages.sync(
            self.nav.len(),
            self.hover_page,
            self.press_page,
            now,
        );
        let head = self.head.sync(2, self.hover_head, self.press_head, now);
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
        let close = self.close.sync(
            1,
            self.hover_close.then_some(0),
            self.press_close.then_some(0),
            now,
        );
        // 页项被折叠分组藏起来（或刚重新露出）时，槽位没有可信的起点与终点：
        // 直接落位，免得高亮块从别的行滑过来，看起来像选错了页。
        let nav_target = self.nav_pill_target();
        let nav = if nav_target < 0.0 || self.nav_pill.value() < 0.0 {
            self.nav_pill.snap_to(nav_target);
            false
        } else {
            self.nav_pill.sync(nav_target, now)
        };
        // 开关的过渡目标来自当前取值；应用页没有开关，槽位自然为空。
        // 先借出缓冲区再算目标，避免与 `&self` 的可变借用冲突，也不额外分配。
        let mut targets = std::mem::take(&mut self.switch_targets);
        targets.clear();
        targets.extend(self.switch_targets());
        self.switch_targets = targets;
        let switches = self.switches.sync(&self.switch_targets, now);
        // 分组抽屉：进度一变就写回行序列，绘制与命中拿到的永远是当前这一帧
        // 的几何。动效关闭时 `open` / `close` 已经直接落位，这里不会再报动画。
        let mut groups = false;
        for drawer in &mut self.nav_open {
            groups |= drawer.sync(now);
        }
        // 弹簧停稳的那一帧会直接把进度吸到目标，`sync` 却返回 false：只看
        // 返回值的话，最后这一步没人写回，页项会停在离终点差一丁点的地方。
        // 因此按「行里记的进度和抽屉是否一致」来决定写回，收尾才收得干净。
        if groups || self.nav_reveal_stale() {
            self.apply_nav_reveal();
        }
        let picker = match self.picker.as_ref() {
            Some(picker) => self.picker_rows.sync(
                picker.entries.len(),
                picker.hover,
                picker.press,
                now,
            ),
            None => false,
        };
        let up = match self.picker.as_ref() {
            Some(picker) => self.picker_up.sync(
                1,
                picker.hover_up.then_some(0),
                picker.press_up.then_some(0),
                now,
            ),
            None => false,
        };
        let mut menu_drawer = false;
        let menu = match self.menu.as_mut() {
            Some(menu) => {
                menu_drawer = menu.drawer.sync(now);
                self.menu_rows.sync(
                    menu.entries.len(),
                    menu.hover,
                    menu.press,
                    now,
                )
            }
            None => false,
        };
        // 抽屉退到底之后才把菜单摘掉：退场期间必须继续画，否则会半路消失。
        if self.menu.as_ref().is_some_and(|menu| menu.drawer.is_gone()) {
            self.menu = None;
            self.menu_rows.clear();
        }
        pages
            || head
            || rows
            || tiles
            || close
            || nav
            || switches
            || groups
            || picker
            || up
            || menu
            || menu_drawer
            || caret
    }

    /// 让开关进度立刻落到当前页的真实取值。
    ///
    /// 首次打开、换页、重载配置时行下标换了含义，沿用旧进度会看到滑块
    /// 从上一个页面的状态滑过来，属于纯粹的视觉噪音。
    fn reset_switches(&mut self) {
        let mut targets = std::mem::take(&mut self.switch_targets);
        targets.clear();
        targets.extend(self.switch_targets());
        self.switch_targets = targets;
        self.switches.clear();
        self.switches.sync(&self.switch_targets, Instant::now());
        self.switches.settle();
    }

    /// 当前页每行的开关目标值：开关行取 0/1，其余行恒为 0。
    ///
    /// 所有行都占一个槽位，绘制层就能直接用行下标取进度，不必再维护一份映射。
    fn switch_targets(&self) -> Vec<f32> {
        let page = &PAGES[self.page];
        let mut targets = Vec::with_capacity(page.rows.len());
        for (index, row) in page.rows.iter().enumerate() {
            let on = match (row.kind, self.values.get(index)) {
                (Kind::Toggle | Kind::Switch { .. }, Some(Value::Bool(on))) => {
                    *on
                }
                _ => false,
            };
            targets.push(if on { 1.0 } else { 0.0 });
        }
        targets
    }

    /// 当前页可悬停的行数：应用页取扫描结果，其余页取当前页配置行数。
    fn row_count(&self) -> usize {
        match self.is_apps() {
            true => self.apps.len(),
            false => PAGES[self.page].rows.len(),
        }
    }

    /// 壁纸画廊的磁贴数量，其它页没有画廊。
    fn tile_count(&self) -> usize {
        self.layout()
            .gallery
            .map(|gallery| gallery.tiles)
            .unwrap_or(0)
    }

    /// 清空所有悬停 / 按下状态与进度，用于切页与指针离开。
    fn reset_feedback(&mut self) {
        // 拖到窗口外松手收不到 release，这里补一次落盘，否则最后的取值
        // 只留在内存里，下次刷新就被配置文件覆盖回去。
        self.finish_drag();
        self.hover_page = None;
        self.hover_row = None;
        self.hover_tile = None;
        self.hover_close = false;
        self.hover_head = None;
        self.press_page = None;
        self.press_row = None;
        self.press_tile = None;
        self.press_close = false;
        self.press_head = None;
        if let Some(picker) = self.picker.as_mut() {
            picker.hover = None;
            picker.press = None;
            picker.hover_up = false;
            picker.press_up = false;
        }
        if let Some(menu) = self.menu.as_mut() {
            menu.hover = None;
            menu.press = None;
        }
        self.pages.clear();
        self.rows.clear();
        self.tiles.clear();
        self.close.clear();
        self.head.clear();
        self.picker_rows.clear();
        self.picker_up.clear();
        self.menu_rows.clear();
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button != PointerButton::Left {
            return false;
        }
        // 捕获态下点任何地方都先退出捕获：用户改主意时不至于被一次误触卡住。
        if self.capture.take().is_some() {
            return true;
        }
        if self.picker.is_some() {
            let hit = self.picker_hit(x, y);
            if hit.close || !hit.inside {
                self.close_picker();
                return true;
            }
            if hit.up {
                return self.enter_parent_dir();
            }
            if let Some(index) = hit.entry {
                self.choose_entry(index);
                return true;
            }
            return true;
        }
        if self.menu_interactive() {
            let hit = self.menu_hit(x, y);
            if let Some(index) = hit.entry {
                return self.choose_menu_entry(index);
            }
            // 点在面板外就收起；点在面板空白处也吞掉，不穿透到后面的行。
            self.close_choice_menu();
            return true;
        }
        let hit = self.hit(x, y);
        // 点在搜索框以外的地方就交出输入焦点，免得后续按键还往搜索词里跑。
        if self.focus_search && !hit.search {
            self.focus_search = false;
        }
        if hit.close {
            self.quit = true;
            return true;
        }
        if hit.avatar {
            if let Some(index) = model::page_index("user") {
                self.select_page(index);
            }
            return true;
        }
        if hit.search {
            self.focus_search = true;
            self.restart_caret();
            return true;
        }
        if let Some(group) = hit.nav_group {
            self.toggle_group(group);
            return true;
        }
        if let Some(page) = hit.page {
            self.select_page(page);
            return true;
        }
        if let Some(tile) = hit.tile {
            self.focus_row = None;
            return self.set_style(tile);
        }
        let Some(row) = hit.row else {
            return false;
        };
        if self.is_apps() {
            self.focus_row = Some(row);
            // 右侧按钮卸载，行内其它位置一律当作「启动」。
            let rect = layout::row_rect(&self.layout(), row, self.scroll);
            if layout::app_action_rect(rect).contains(x as f32, y as f32) {
                return self.uninstall(row);
            }
            return self.launch(row);
        }
        let Some(def) = PAGES[self.page].rows.get(row) else {
            return false;
        };
        // 只有控件区响应：点标题、提示文字、行内空白都不改值，也不抢焦点。
        if !hit.control {
            return false;
        }
        self.focus_row = Some(row);
        if def.kind == Kind::Action {
            self.open_picker();
            return true;
        }
        // 多选行点一下是「展开菜单」而不是「换下一个」：选项一多，
        // 循环切换要点好几次才能落到想要的那一项。
        if matches!(def.kind, Kind::Choice { .. }) {
            return self.open_choice_menu(row);
        }
        // 快捷键行点一下进入捕获，随后按下的组合键直接写回。
        if def.kind == Kind::Key {
            return self.begin_capture(row);
        }
        let value = self.values[row].clone();
        let next = match def.kind {
            Kind::Toggle | Kind::Switch { .. } => model::toggle(&value),
            Kind::Choice { .. } => model::cycle(&value, def.kind),
            _ => {
                let ratio =
                    paint::ratio_at(&self.layout(), row, self.scroll, x as f32);
                model::from_ratio(def.kind, ratio)
            }
        };
        if !self.commit(row, next) {
            // 值没变化也要重绘一次，让聚焦态立刻显示出来。
            return true;
        }
        true
    }

    fn on_scroll(&mut self, value: f64) -> bool {
        if value == 0.0 {
            return false;
        }
        // 滚轮会挪动行列表，拖动中的行号就对不上指针了：先落盘结束拖动。
        self.finish_drag();
        if self.picker.is_some() {
            return self.scroll_picker(value);
        }
        // 菜单贴着控件展开，滚动会把两者拉开，干脆先收起菜单。
        if self.menu_interactive() {
            self.close_choice_menu();
            return true;
        }
        if self.pointer_sidebar {
            return self.scroll_nav(value);
        }
        let step = if value < 0.0 { WHEEL_ROWS } else { -WHEEL_ROWS };
        let rows = self.rows().max(1);
        let max_scroll = self.item_count().saturating_sub(rows) as f32;
        let next = (self.scroll + step).clamp(0.0, max_scroll);
        if next == self.scroll {
            return false;
        }
        self.scroll = next;
        true
    }

    /// 滚轮停在导航栏上时滚导航，一格一项。
    fn scroll_nav(&mut self, value: f64) -> bool {
        let layout = self.layout();
        if layout.sidebar.w <= 0.0 {
            return false;
        }
        let step = if value < 0.0 {
            NAV_WHEEL_ROWS
        } else {
            -NAV_WHEEL_ROWS
        };
        let max = layout::nav_max_scroll(&layout, &self.nav);
        let next = (self.nav_scroll + step).clamp(0.0, max);
        if next == self.nav_scroll {
            return false;
        }
        self.nav_scroll = next;
        true
    }

    /// 展开第 `row` 行的下拉菜单。不是多选行就不响应。
    fn open_choice_menu(&mut self, row: usize) -> bool {
        let Some(def) = PAGES[self.page].rows.get(row) else {
            return false;
        };
        let Kind::Choice { labels, .. } = def.kind else {
            return false;
        };
        let selected = match self.values.get(row) {
            Some(Value::Choice { index }) => *index,
            _ => 0,
        };
        self.focus_row = Some(row);
        let mut drawer = DrawerTransition::new(self.motion);
        // 从收起态拉开：面板贴着控件滑出来，而不是原地突然出现。
        drawer.open();
        self.menu = Some(ChoiceMenu {
            row,
            entries: labels,
            selected,
            // 悬停直接落在当前项上，键盘与鼠标的起点一致。
            hover: Some(selected),
            press: None,
            drawer,
        });
        self.menu_rows.clear();
        true
    }

    /// 收起菜单：抽屉原路推回去，动画跑完才把菜单从状态里摘掉。
    fn close_choice_menu(&mut self) {
        if let Some(menu) = self.menu.as_mut() {
            menu.drawer.close();
            menu.hover = None;
            menu.press = None;
        }
        self.menu_rows.clear();
    }

    /// 菜单是否正在接受交互。
    ///
    /// 退场期间菜单仍然存在（要画动画），但它已经不该再响应悬停与点击。
    fn menu_interactive(&self) -> bool {
        self.menu.as_ref().is_some_and(|menu| menu.drawer.is_open())
    }

    fn menu_hit(&self, x: f64, y: f64) -> paint::MenuHit {
        let Some(menu) = self.menu.as_ref() else {
            return paint::MenuHit::default();
        };
        paint::menu_hit(
            &self.layout(),
            menu.row,
            self.scroll,
            menu.entries.len(),
            menu.drawer.progress(),
            x as f32,
            y as f32,
        )
    }

    /// 选中菜单第 `index` 项：先收起菜单再写回配置。
    ///
    /// 写回会触发 `refresh` 重读整页，先收菜单可以避免重读后菜单还挂在旧行上。
    fn choose_menu_entry(&mut self, index: usize) -> bool {
        let Some(menu) = self.menu.as_ref() else {
            return false;
        };
        let row = menu.row;
        if index >= menu.entries.len() {
            return false;
        }
        self.close_choice_menu();
        self.commit(row, Value::Choice { index });
        true
    }

    fn on_menu_key(&mut self, code: u32) -> bool {
        let Some(menu) = self.menu.as_ref() else {
            return false;
        };
        let count = menu.entries.len();
        let hover = menu.hover.unwrap_or(menu.selected);
        match keymap::named(code) {
            Some(NamedKey::Escape) => {
                self.close_choice_menu();
                true
            }
            Some(NamedKey::Up) => {
                self.move_menu_hover(hover.saturating_sub(1));
                true
            }
            Some(NamedKey::Down) => {
                if count == 0 {
                    return false;
                }
                self.move_menu_hover((hover + 1).min(count - 1));
                true
            }
            Some(NamedKey::Home) => {
                self.move_menu_hover(0);
                true
            }
            Some(NamedKey::End) => {
                self.move_menu_hover(count.saturating_sub(1));
                true
            }
            Some(NamedKey::Enter) | Some(NamedKey::Space) => {
                self.choose_menu_entry(hover);
                true
            }
            _ => false,
        }
    }

    fn move_menu_hover(&mut self, index: usize) {
        if let Some(menu) = self.menu.as_mut() {
            menu.hover = Some(index);
        }
    }

    fn picker_hit(&self, x: f64, y: f64) -> paint::PickerHit {
        let (entries, scroll) = match self.picker.as_ref() {
            Some(picker) => (picker.entries.len(), picker.scroll),
            None => (0, 0.0),
        };
        paint::picker_hit(&self.layout(), entries, scroll, x as f32, y as f32)
    }

    fn open_picker(&mut self) {
        let config = load_config();
        // 起点优先用壁纸目录；配置里的目录不存在时退到当前图片所在目录，
        // 再不行就回家目录——弹窗必须落在真实存在的目录上。
        let mut start = paths::expand_tilde(&config.wallpaper.dir);
        if !start.is_dir() {
            let current = paths::expand_tilde(&config.wallpaper.path);
            start = match current.parent() {
                Some(parent) if parent.is_dir() => parent.to_path_buf(),
                _ => paths::home(),
            };
        }
        let label = paths::shorten_home(&start.display().to_string());
        let entries = picker_entries(&start);
        self.picker = Some(Picker {
            dir: start,
            label,
            entries,
            scroll: 0.0,
            hover: None,
            press: None,
            hover_up: false,
            press_up: false,
        });
        self.picker_rows.clear();
        self.picker_up.clear();
    }

    fn close_picker(&mut self) {
        self.picker = None;
        self.picker_rows.clear();
        self.picker_up.clear();
    }

    /// 进入 `dir`：换目录、重列条目，并把滚动与悬停归零。
    fn enter_picker_dir(&mut self, dir: PathBuf) {
        let label = paths::shorten_home(&dir.display().to_string());
        let entries = picker_entries(&dir);
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        picker.dir = dir;
        picker.label = label;
        picker.entries = entries;
        picker.scroll = 0.0;
        picker.hover = None;
        picker.press = None;
        picker.hover_up = false;
        picker.press_up = false;
        self.picker_rows.clear();
        self.picker_up.clear();
    }

    /// 回到上一级目录；已经在根目录时不动作，弹窗留着。
    fn enter_parent_dir(&mut self) -> bool {
        let Some(dir) = self.picker.as_ref().map(|picker| picker.dir.clone())
        else {
            return false;
        };
        match dir.parent() {
            Some(parent) => self.enter_picker_dir(parent.to_path_buf()),
            None => return false,
        }
        true
    }

    fn on_picker_key(&mut self, code: u32) -> bool {
        let Some(picker) = self.picker.as_ref() else {
            return false;
        };
        let count = picker.entries.len();
        let visible =
            layout::picker_visible(&layout::picker(&self.layout(), count));
        let max_scroll = count.saturating_sub(visible.max(1)) as f32;
        let hover = picker.hover.unwrap_or(0);
        let scroll = picker.scroll;
        match keymap::named(code) {
            Some(NamedKey::Escape) => {
                self.close_picker();
                true
            }
            Some(NamedKey::Up) => {
                self.move_picker_hover(
                    hover.saturating_sub(1),
                    visible,
                    max_scroll,
                );
                true
            }
            Some(NamedKey::Down) => {
                if count == 0 {
                    return false;
                }
                self.move_picker_hover(
                    (hover + 1).min(count - 1),
                    visible,
                    max_scroll,
                );
                true
            }
            Some(NamedKey::PageDown) => {
                self.set_picker_scroll(
                    (scroll + visible as f32).min(max_scroll),
                );
                true
            }
            Some(NamedKey::PageUp) => {
                self.set_picker_scroll((scroll - visible as f32).max(0.0));
                true
            }
            // 左方向键回上级，和文件管理器里「退一层」的习惯一致。
            Some(NamedKey::Left) => self.enter_parent_dir(),
            Some(NamedKey::Enter) | Some(NamedKey::Space) => {
                self.choose_entry(hover);
                true
            }
            _ => false,
        }
    }

    fn move_picker_hover(
        &mut self,
        index: usize,
        visible: usize,
        max_scroll: f32,
    ) {
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        picker.hover = Some(index);
        if index as f32 >= picker.scroll + visible as f32 {
            picker.scroll =
                (index as f32 + 1.0 - visible as f32).min(max_scroll);
        } else if (index as f32) < picker.scroll {
            picker.scroll = index as f32;
        }
    }

    fn set_picker_scroll(&mut self, scroll: f32) {
        if let Some(picker) = self.picker.as_mut() {
            picker.scroll = scroll;
        }
    }

    fn scroll_picker(&mut self, value: f64) -> bool {
        let Some(picker) = self.picker.as_ref() else {
            return false;
        };
        let visible = layout::picker_visible(&layout::picker(
            &self.layout(),
            picker.entries.len(),
        ));
        let max_scroll =
            picker.entries.len().saturating_sub(visible.max(1)) as f32;
        let step = if value < 0.0 { 2.0 } else { -2.0 };
        let next = (picker.scroll + step).clamp(0.0, max_scroll);
        if next == picker.scroll {
            return false;
        }
        self.set_picker_scroll(next);
        true
    }

    /// 选中弹窗里的第 `index` 项：文件夹就进去，图片就设为当前壁纸。
    fn choose_entry(&mut self, index: usize) {
        let Some(picker) = self.picker.as_ref() else {
            return;
        };
        let Some(entry) = picker.entries.get(index) else {
            return;
        };
        let path = entry.path.clone();
        if entry.is_dir {
            self.enter_picker_dir(path);
            return;
        }
        self.picker = None;
        self.picker_rows.clear();
        self.picker_up.clear();
        self.set_wallpaper_file(&path.display().to_string());
    }

    /// 把某个内置风格设为当前壁纸。
    fn set_style(&mut self, index: usize) -> bool {
        let Some(style) = model::style_option(index) else {
            return false;
        };
        let text = read_config();
        let patched =
            yl_core::toml_patch::set_str(&text, "wallpaper", "generate", style);
        let patched = yl_core::toml_patch::set_str(
            &patched,
            "wallpaper",
            "source",
            "builtin",
        );
        if let Err(error) = write_config(&patched) {
            eprintln!("[yl-settings] 写入失败：{error}");
            return true;
        }
        self.refresh();
        notify_daemon();
        true
    }

    /// 把本地图片设为当前壁纸。
    fn set_wallpaper_file(&mut self, path: &str) -> bool {
        let text = read_config();
        let patched =
            yl_core::toml_patch::set_str(&text, "wallpaper", "path", path);
        let patched = yl_core::toml_patch::set_str(
            &patched,
            "wallpaper",
            "source",
            "file",
        );
        if let Err(error) = write_config(&patched) {
            eprintln!("[yl-settings] 写入失败：{error}");
            return true;
        }
        self.refresh();
        notify_daemon();
        true
    }

    /// 启动应用页第 `row` 项。
    fn launch(&mut self, row: usize) -> bool {
        let Some(entry) = self.apps.get(row) else {
            return false;
        };
        let terminal = entry.terminal;
        let mut fields = entry.command().into_iter();
        let Some(program) = fields.next() else {
            return true;
        };
        let args: Vec<String> = fields.collect();

        // 终端应用必须先包一层终端，否则多半因为拿不到 tty 直接退出。
        let mut command = Command::new("yl-term");
        command.arg("-e").arg(&program).args(&args);
        let ok = terminal && spawn_reaped(&mut command);
        if !ok {
            let mut direct = Command::new(&program);
            direct.args(&args);
            let _ = spawn_reaped(&mut direct);
        }
        true
    }

    /// 卸载应用页第 `row` 项。
    ///
    /// 只删除用户数据目录里的 `.desktop`；系统条目归包管理器管，删文件只会
    /// 让菜单里少一项而程序还装着，因此只提示不动作。
    fn uninstall(&mut self, row: usize) -> bool {
        let Some(entry) = self.apps.get(row) else {
            return false;
        };
        if !entry.removable() {
            return true;
        }
        let source = entry.source.clone();
        if std::fs::remove_file(&source).is_ok() {
            self.apps = yl_core::desktop::installed();
            self.hover_row = None;
            self.press_row = None;
            self.rows.clear();
            let last = self.apps.len().saturating_sub(1);
            self.focus_row = if self.apps.is_empty() {
                None
            } else {
                Some(row.min(last))
            };
            self.ensure_visible(self.focus_row.unwrap_or(0));
        }
        true
    }
}

pub fn run() -> ExitCode {
    match main_loop() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-settings: {message}");
            ExitCode::FAILURE
        }
    }
}

/// 把这次启动的页转交给已经在跑的实例；返回是否交接成功。
///
/// 转交是单向的：本进程接下来就退出，没有理由再等一份用不到的应答。
/// 失败说明对端其实连不上（例如 socket 权限不对），这时不能什么都不显示，
/// 还是自己开一个窗口，至少点得开。
fn forward_to_resident(page: Option<&str>) -> bool {
    let request = ComponentRequest::Show {
        view: page.unwrap_or_default().to_string(),
    };
    match transport::send_component_now(Component::Settings, &request) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("[yl-settings] 转交失败：{error}");
            false
        }
    }
}

fn main_loop() -> Result<(), String> {
    let page = std::env::args().nth(1);
    let listener = Listener::spawn(Component::Settings);
    // 标准路径上已经有实例在监听：这次只是「又开了一个窗口」。设置窗口读写
    // 同一份 `config.toml`，两块窗口同时开着时一边改了另一边不会跟着刷新，
    // 用户看到的就是「改完没生效」。把这次的页转交过去然后退出，只留一个。
    if !listener.listening() && forward_to_resident(page.as_deref()) {
        return Ok(());
    }
    let mut state = SettingsApp::new();
    if let Some(index) = page.as_deref().and_then(model::page_index) {
        state.select_page(index);
    }
    let mut app = App::connect().map_err(|error| error.to_string())?;
    app.set_wake_fd(listener.wake_fd());

    // 窗口尺寸：上次记住的优先，否则按配置档位缩放基准尺寸。
    let mut sizing = yl_core::window::WindowSizing::new(
        "yl-settings",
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
    // 当前是否已为本窗口挂上快捷键抑制器。
    let mut inhibited = false;

    loop {
        if surface.is_none() {
            surface = Some(app.open_app_window("yl-settings", "系统设置", sizing.initial())?);
        }

        let now = Instant::now();
        let feedback_animating = state.sync_feedback(now);
        let wait = pace::wait_ms(
            dirty,
            feedback_animating,
            committed,
            state.idle_wait(now),
            || app.frame_wait(surface, pace::ANIM_WAIT_MS),
        );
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
                    if let Some(index) = model::page_index(&view) {
                        state.select_page(index);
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
                    // 窗口尺寸变了，磁贴像素尺寸跟着变，缩略图要重画。
                    state.ensure_thumbs();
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
                    event: InputEvent::Modifiers { depressed, .. },
                } if Some(*id) == surface => {
                    dirty |= state.on_modifiers(*depressed);
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerMotion { x, y },
                } if Some(*id) == surface => {
                    dirty |= state.on_motion(*x, *y);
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
                    event:
                        InputEvent::PointerButton {
                            button,
                            pressed,
                            x,
                            y,
                        },
                } if Some(*id) == surface => {
                    dirty |= if *pressed {
                        // 页头空白处按下即请求拖动：交给合成器接管之后，
                        // 这次按下不再当成界面点击处理。
                        if *button == PointerButton::Left
                            && app.resize_at(*id, *x, *y, state.size)
                        {
                            sizing.begin_resize();
                            false
                        } else if *button == PointerButton::Left
                            && state.drag_handle(*x, *y)
                        {
                            let _ = app.start_move(*id);
                            false
                        } else {
                            state.on_press(*button, *x, *y);
                            state.on_click(*button, *x, *y)
                        }
                    } else {
                        state.on_release()
                    };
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

        // 捕获快捷键期间挂上抑制器，把全局键位临时透传给本窗口。
        //
        // 要改的键往往正是「当前已被占用」的那一个：不抑制的话，合成器会先执行
        // 那个动作，窗口连按键都收不到。合成器不支持该协议时也记为已处理，
        // 免得每轮都去重试。
        if let Some(id) = surface {
            match (state.capture.is_some(), inhibited) {
                (true, false) => {
                    let _ = app.inhibit_shortcuts(id);
                    inhibited = true;
                }
                (false, true) => {
                    app.release_shortcuts(id);
                    inhibited = false;
                }
                _ => {}
            }
        }

        // 静止时不再唤醒：窗口的淡入淡出交给 niri 自己的动画。
        if !dirty && !feedback_animating {
            // 空闲轮次把拖出来的尺寸落一次盘：拖动期间合成器会连发多条
            // configure，逐条写文件纯属浪费。
            sizing.flush();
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

fn config_path() -> PathBuf {
    paths::config_file()
}

/// 缩略图的基准色，与守护进程生成壁纸时取同一个种子色。
fn wall_base_color() -> yl_core::Rgb {
    yl_core::preset::wallpaper_base(&load_config())
}

/// 把一张程序化壁纸画进缩略图画布，四角按圆角裁掉。
fn thumb_canvas(
    style: wallgen::Style,
    width: u32,
    height: u32,
    base: yl_core::Rgb,
) -> Canvas {
    let image =
        wallgen::generate(style, width, height, wallgen::DEFAULT_SEED, base);
    let mut canvas = Canvas::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let coverage = corner_coverage(x, y, width, height, THUMB_RADIUS);
            if coverage <= 0.0 {
                continue;
            }
            let offset = ((y as usize * width as usize) + x as usize) * 4;
            let pixel = &image.pixels[offset..offset + 4];
            canvas.blend_pixel(
                x as i32,
                y as i32,
                yl_ui::Color::rgba(pixel[0], pixel[1], pixel[2], pixel[3]),
                coverage,
            );
        }
    }
    canvas
}

/// 像素落在圆角矩形内多少（0..=1），用于把缩略图的直角切成圆角。
fn corner_coverage(
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    radius: f32,
) -> f32 {
    let cx = x as f32 + 0.5;
    let cy = y as f32 + 0.5;
    let near_x = cx < radius || cx > width as f32 - radius;
    let near_y = cy < radius || cy > height as f32 - radius;
    if !(near_x && near_y) {
        return 1.0;
    }
    let px = if cx < radius {
        radius
    } else {
        width as f32 - radius
    };
    let py = if cy < radius {
        radius
    } else {
        height as f32 - radius
    };
    let dx = cx - px;
    let dy = cy - py;
    let distance = (dx * dx + dy * dy).sqrt();
    (radius + 0.5 - distance).clamp(0.0, 1.0)
}

/// 列出 `dir` 里可以点的东西：先文件夹，后 PNG 图片，各自按名字排序。
///
/// 文件夹排在前面是为了「逐级往下找」时不至于翻过一堆图片才看到目录；
/// 隐藏项直接略过，配置目录与缓存目录混进来只会让列表变噪音。
fn picker_entries(dir: &Path) -> Vec<PickerEntry> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for item in read.flatten() {
        let path = item.path();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            folders.push(PickerEntry {
                name,
                dir: String::from("文件夹"),
                path,
                is_dir: true,
            });
        } else if yl_core::wallpaper::is_decodable(&path) {
            files.push(PickerEntry {
                name,
                dir: dir.display().to_string(),
                path,
                is_dir: false,
            });
        }
    }
    folders.sort_by_key(|entry| entry.name.to_lowercase());
    files.sort_by_key(|entry| entry.name.to_lowercase());
    folders.extend(files);
    folders
}

fn read_config() -> String {
    std::fs::read_to_string(config_path()).unwrap_or_default()
}

fn write_config(text: &str) -> std::io::Result<()> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)
}

/// 启动子进程并交给独立线程 `wait`，返回是否启动成功。
///
/// 启动的应用窗口由用户关闭，进程退出时如果不回收就会在进程表里留下
/// `<defunct>`；设置窗口可能长期开着，攒多了会占满 PID 表。
fn spawn_reaped(command: &mut std::process::Command) -> bool {
    match command.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// 让运行中的 Dock 立刻跟上 `bar.dock`。
///
/// 关掉时 `yld` 的重载广播本身会让 Dock 自己退出，这里再补一次 `Quit`，
/// 是为了 `yld` 没在跑的时候也能马上收走；打开时若 Dock 不在就拉起来，
/// 不必等下一次登录。
fn sync_dock() -> Option<String> {
    if matches!(load_config().bar.dock, DockMode::Hidden) {
        let _ = transport::send_component_now(
            Component::Dock,
            &ComponentRequest::Quit,
        );
        return None;
    }
    if transport::send_component(Component::Dock, &ComponentRequest::Ping)
        .is_ok()
    {
        return None;
    }
    // 组件都装在同一个目录里，优先按自身路径找同级的 `yl-dock`。
    let program = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("yl-dock")))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("yl-dock"));
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match spawn_reaped(&mut command) {
        true => None,
        false => {
            Some("Dock 启动失败，请检查 yl-dock 是否在 PATH 里".to_string())
        }
    }
}

/// 让 `yld` 重新渲染派生配置并广播给所有组件。
fn notify_daemon() {
    match transport::send_request(&Request::Reload) {
        Ok(Response::Ok { .. }) => {}
        Ok(Response::Error { message }) => {
            eprintln!("[yl-settings] yld 拒绝重载：{message}")
        }
        Ok(_) => {}
        Err(error) => eprintln!("[yl-settings] 无法连接 yld：{error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> SettingsApp {
        SettingsApp::new()
    }

    /// 把动画推进到停稳，用于断言「动画跑完之后」的状态。
    fn settle(app: &mut SettingsApp) {
        let mut now = Instant::now();
        for _ in 0..120 {
            now += std::time::Duration::from_millis(16);
            app.sync_feedback(now);
        }
    }

    #[test]
    fn sidebar_renders_plate_search_and_selected_row() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let mut canvas = yl_ui::paint::Canvas::new(WIDTH, HEIGHT);
        let mut text = TextEngine::new("Inter", "JetBrains Mono");
        let scene = app.scene();
        paint::draw(&mut canvas, &mut text, &scene);
        let layout = app.layout();
        let tokens = app.tokens;
        let same = |pixel: [u8; 4], color: yl_ui::Color| {
            pixel[0] == color.r && pixel[1] == color.g && pixel[2] == color.b
        };
        // 侧栏是一块比窗口底色更低的薄板，层次靠色调差表达。
        let plate = canvas.pixel(layout.sidebar.x as u32 + 4, 4);
        assert!(same(plate, tokens.surface_low), "侧栏底板应是 surface_low");
        // 搜索框是填充胶囊，不是描边输入框。
        let field = canvas.pixel(
            (layout.search.right() - 6.0) as u32,
            layout.search.center_y() as u32,
        );
        assert!(same(field, tokens.surface_high), "搜索框应是 surface_high");
        // 选中页的高亮块铺满整行，右端不该被文字盖住。
        let slot = app.nav_slot().expect("当前页应可见");
        let rect = layout::nav_geom(&layout, &app.nav, 0.0).pages[slot];
        let pill =
            canvas.pixel((rect.right() - 6.0) as u32, rect.center_y() as u32);
        assert!(same(pill, tokens.primary_container), "选中项应是主色容器");
        // 头部之下才是导航：第一项必须落在头像与搜索框的下方。
        assert!(rect.y >= layout.search.bottom());

        let painted = |rect: yl_ui::Rect, against: yl_ui::Color| {
            let step = 4.0;
            let mut y = rect.y + 2.0;
            while y < rect.bottom() - 2.0 {
                let mut x = rect.x + 2.0;
                while x < rect.right() - 2.0 {
                    if !same(canvas.pixel(x as u32, y as u32), against) {
                        return true;
                    }
                    x += step;
                }
                y += step;
            }
            false
        };
        // 头像与导航图标都必须真的落笔，否则只剩一块空板。
        assert!(
            painted(layout.avatar, tokens.surface_low),
            "头像区域应有内容"
        );
        assert!(
            painted(rect, tokens.primary_container),
            "导航项应画出图标与文字"
        );
    }

    #[test]
    fn nav_group_card_edges_are_straight() {
        // 整组卡片是一块，左右两条边在圆角之外必须是一条直线：逐行贴着左边缘
        // 取样，任何一行露出侧栏底色就说明边上鼓出了「耳朵」。
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let mut canvas = yl_ui::paint::Canvas::new(WIDTH, HEIGHT);
        let mut text = TextEngine::new("Inter", "JetBrains Mono");
        let scene = app.scene();
        paint::draw(&mut canvas, &mut text, &scene);
        let layout = app.layout();
        let tokens = app.tokens;
        let geom = layout::nav_geom(&layout, scene.nav, scene.nav_scroll);
        let first = geom.rows.first().expect("首行应可见");
        let last = geom.rows.get(4).expect("末行应可见");
        let radius = yl_ui::widget::RADIUS as u32;
        let low = [
            tokens.surface_low.r,
            tokens.surface_low.g,
            tokens.surface_low.b,
        ];
        let edge = first.x as u32;
        for y in
            (first.y as u32 + radius + 1)..(last.bottom() as u32 - radius - 1)
        {
            let p = canvas.pixel(edge, y);
            assert_ne!(
                [p[0], p[1], p[2]],
                low,
                "第 {y} 行卡片左边缘露出了侧栏底色"
            );
        }
    }

    #[test]
    fn hover_paints_the_selection_shape_in_grey() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let layout = app.layout();
        let geom = layout::nav_geom(&layout, &app.nav, app.nav_scroll);
        // 第 0 行是分组头，第 1 行是当前页；第 3 行才是可悬停的其它页项。
        let row = 3;
        let rect = geom.rows[row];
        assert_ne!(app.nav[row].page, Some(app.page), "悬停目标不能是当前页");
        let mut text = TextEngine::new("Inter", "JetBrains Mono");
        // 先拍一张没有悬停的基准画面。
        let mut plain = yl_ui::paint::Canvas::new(WIDTH, HEIGHT);
        paint::draw(&mut plain, &mut text, &app.scene());
        assert!(app.on_motion(rect.center_x() as f64, rect.center_y() as f64));
        settle(&mut app);
        let mut hovered = yl_ui::paint::Canvas::new(WIDTH, HEIGHT);
        paint::draw(&mut hovered, &mut text, &app.scene());
        let tokens = app.tokens;
        // 悬停块与选中块同一块内缩胶囊：位置、圆角都由 `nav_highlight` 给出。
        let pill = layout::nav_highlight(rect, app.nav[row].reveal);
        let y = pill.center_y() as u32;
        let inside = (pill.right() - 5.0) as u32;
        assert_ne!(
            plain.pixel(inside, y),
            hovered.pixel(inside, y),
            "悬停应把胶囊铺成灰色"
        );
        // 胶囊左右同色：形状与选中态一致，是一条圆角块而不是整行背景。
        assert_eq!(
            hovered.pixel((pill.x + 5.0) as u32, y),
            hovered.pixel(inside, y),
            "悬停胶囊要铺满自己的宽度"
        );
        // 胶囊之外仍是卡片底色：悬停不该铺成整行。
        assert_eq!(
            plain.pixel((rect.x + 2.0) as u32, y),
            hovered.pixel((rect.x + 2.0) as u32, y),
            "悬停不该越过胶囊铺到卡片边缘"
        );
        // 与选中态的主色块必须明显不同：悬停是中性灰，选中是主色容器。
        let slot = app.nav_slot().expect("当前页应可见");
        let selection = plain
            .pixel((geom.pages[slot].right() - 6.0) as u32, geom.pages[slot].center_y() as u32);
        assert_eq!(
            [selection[0], selection[1], selection[2]],
            [
                tokens.primary_container.r,
                tokens.primary_container.g,
                tokens.primary_container.b,
            ],
            "基准画面里选中块应是主色容器"
        );
        let hover = hovered.pixel(inside, y);
        assert_ne!(
            [hover[0], hover[1], hover[2]],
            [selection[0], selection[1], selection[2]],
            "悬停块不能画成主色"
        );
        // 灰色意味着三通道接近：主色容器的蓝分量明显更高。
        assert!(
            hover[2].abs_diff(hover[0]) < 12,
            "悬停色应接近中性灰，实际是 {hover:?}"
        );
    }

    #[test]
    fn typing_filters_the_sidebar_nav() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let search = app.layout().search;
        app.on_click(
            PointerButton::Left,
            search.center_x() as f64,
            search.center_y() as f64,
        );
        assert!(app.focus_search, "点搜索框应该拿到焦点");
        for code in [48, 30, 19] {
            assert!(app.on_key(code, true));
            app.on_key(code, false);
        }
        assert_eq!(app.search, "bar");
        assert_eq!(app.nav.len(), 1, "只有 id 含 bar 的页留下");
        assert_eq!(app.nav[0].page, model::page_index("bar"));
        assert!(app.on_key(28, true), "回车跳到第一个命中项");
        assert_eq!(app.page, model::page_index("bar").unwrap());
        assert!(app.search.is_empty(), "选中后清空过滤词");
    }

    #[test]
    fn avatar_click_opens_the_user_page() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let avatar = app.layout().avatar;
        app.on_click(
            PointerButton::Left,
            avatar.center_x() as f64,
            avatar.center_y() as f64,
        );
        assert_eq!(app.page, model::page_index("user").unwrap());
    }

    #[test]
    fn rows_group_into_continuous_cards() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        app.select_page(model::page_index("layout").unwrap());
        let mut canvas = yl_ui::paint::Canvas::new(WIDTH, HEIGHT);
        let mut text = TextEngine::new("Inter", "JetBrains Mono");
        let scene = app.scene();
        paint::draw(&mut canvas, &mut text, &scene);
        let layout = app.layout();
        let tokens = app.tokens;
        let page = &PAGES[scene.page_index];
        let ranges =
            layout::group_ranges(page.rows.len(), &model::section_breaks(page));
        assert!(ranges.len() > 1, "布局页至少要有两组，测试才有意义");
        // 采样点落在卡片左内侧的空白带里：既避开文字与右侧控件，也不会被
        // 卡片的大圆角切到。
        let first = layout::row_rect(&layout, 0, scene.scroll);
        let x = (first.x + 30.0) as u32;
        let same = |pixel: [u8; 4], color: yl_ui::Color| {
            pixel[0] == color.r && pixel[1] == color.g && pixel[2] == color.b
        };
        for (index, (start, end)) in ranges.iter().copied().enumerate() {
            let head = layout::row_rect(&layout, start, scene.scroll);
            let tail = layout::row_rect(&layout, end - 1, scene.scroll);
            // 组首行与组尾行虽然各收了一档，但整组仍然是一张连续卡片。
            let inside = canvas.pixel(x, (head.bottom() - 8.0) as u32);
            assert!(
                same(inside, tokens.surface_high),
                "组 {index} 首行应是卡片表面"
            );
            let above = canvas.pixel(x, (tail.y + 8.0) as u32);
            assert!(
                same(above, tokens.surface_high),
                "组 {index} 尾行仍是同一张卡片"
            );
            // 相邻两组之间是一整段窗口底色，不画任何东西。
            if index > 0 {
                let gap = canvas
                    .pixel(x, (head.y - layout::ROW_CARD_GAP / 2.0) as u32);
                assert!(
                    same(gap, tokens.surface),
                    "组 {index} 与上一组之间应留出空白"
                );
            }
            // 组内行与行之间压一条细线，既不是卡片表面也不是窗口底色。
            for slot in start + 1..end {
                let rect = layout::row_rect(&layout, slot, scene.scroll);
                let line = canvas.pixel(x, rect.y as u32);
                assert!(
                    !same(line, tokens.surface_high)
                        && !same(line, tokens.surface),
                    "组 {index} 的行 {slot} 上方应有分隔线"
                );
            }
        }
    }

    #[test]
    fn tab_switches_pages_and_refreshes_values() {
        let mut app = app();
        let before = app.page;
        assert!(app.on_key(15, true));
        assert_eq!(app.page, (before + 1) % PAGES.len());
        assert_eq!(app.values.len(), PAGES[app.page].rows.len());
        assert_eq!(app.scroll, 0.0);
    }

    #[test]
    fn nav_pill_slides_after_page_switch() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        app.nav_pill.snap_to(0.0);
        app.select_page(3);
        let start = Instant::now();
        assert!(app.sync_feedback(start), "切页后高亮块应开始滑动");
        let mut now = start;
        let mut middle = 0.0;
        for _ in 0..8 {
            now += std::time::Duration::from_millis(16);
            app.sync_feedback(now);
            middle = app.nav_pill.value();
        }
        assert!(
            middle > 0.0 && middle < 3.0,
            "约 130ms 后应仍在两项之间：{middle}"
        );
    }

    #[test]
    fn nav_pill_settles_on_the_active_page() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        app.select_page(2);
        let mut now = Instant::now();
        let mut animating = true;
        let mut frames = 0;
        while animating && frames < 240 {
            now += std::time::Duration::from_millis(16);
            animating = app.sync_feedback(now);
            frames += 1;
        }
        assert!(!animating, "{frames} 帧后仍未收敛");
        assert_eq!(app.nav_pill.value(), 2.0, "收敛后应停在当前页");
    }

    #[test]
    fn switch_slides_instead_of_jumping() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let target = (0..PAGES.len())
            .find_map(|page| {
                PAGES[page]
                    .rows
                    .iter()
                    .position(|row| matches!(row.kind, Kind::Toggle))
                    .map(|row| (page, row))
            })
            .expect("配置里至少要有一个开关行");
        let (page, row) = target;
        app.select_page(page);
        // 直接改内存里的取值，避免测试真的往配置文件写东西。
        let before = match app.values[row] {
            Value::Bool(on) => on,
            _ => false,
        };
        app.values[row] = Value::Bool(!before);

        let start = Instant::now();
        assert!(app.sync_feedback(start), "拨动开关后滑块应开始滑动");
        let mut now = start;
        let mut middle = 0.0;
        for _ in 0..8 {
            now += std::time::Duration::from_millis(16);
            app.sync_feedback(now);
            middle = app.switches.value(row);
        }
        let expected = if before { 0.0 } else { 1.0 };
        assert!(
            (middle - expected).abs() > 0.05,
            "约 130ms 后滑块应仍在途中：{middle}"
        );
    }

    #[test]
    fn switch_progress_settles_on_page_switch() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        app.select_page(2);
        // 换页后进度必须直接等于新页的真实取值，不能沿用上一页的状态。
        let targets = app.switch_targets();
        assert_eq!(app.switches.values(), targets.as_slice());
        assert!(!app.switches.is_animating(), "换页后不应再请求帧");
    }

    #[test]
    fn arrow_keys_walk_rows_within_bounds() {
        let mut app = app();
        assert!(app.on_key(108, true));
        assert_eq!(app.focus_row, Some(1));
        let last = PAGES[app.page].rows.len() - 1;
        for _ in 0..last + 5 {
            app.on_key(108, true);
        }
        assert_eq!(app.focus_row, Some(last));
        for _ in 0..last + 5 {
            app.on_key(103, true);
        }
        assert_eq!(app.focus_row, Some(0));
    }

    #[test]
    fn clicking_a_key_row_enters_capture_and_escape_cancels() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let keys = model::page_index("keys").expect("设置里必须有快捷键页");
        app.select_page(keys);
        let control = layout::control_rect(layout::row_rect(
            &app.layout(),
            0,
            app.scroll,
        ));
        assert!(app.on_click(
            PointerButton::Left,
            control.center_x() as f64,
            control.center_y() as f64,
        ));
        assert_eq!(app.capture, Some(0), "点快捷键行应进入捕获");
        assert!(app.on_key(1, true), "Esc 退出捕获");
        assert_eq!(app.capture, None);
    }

    #[test]
    fn capture_waits_for_modifiers_and_rejects_bare_keys() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let keys = model::page_index("keys").expect("设置里必须有快捷键页");
        app.select_page(keys);
        app.begin_capture(0);
        // 只按修饰键：还没按主键，不能提交，捕获态继续等待。
        assert!(!app.on_key(125, true));
        assert_eq!(app.capture, Some(0), "修饰键按下不算完成捕获");
        // 松开修饰键后裸字母没有主修饰键，会把正常打字吞掉，因此不写回。
        assert!(!app.on_key(125, false));
        assert!(app.on_key(32, true));
        assert_eq!(app.capture, Some(0), "缺主修饰键的组合被拒绝");
        // 点别处也能退出，不至于被一次误触卡在捕获态。
        app.on_click(PointerButton::Left, 1.0, 1.0);
        assert_eq!(app.capture, None);
    }

    #[test]
    fn end_scrolls_to_last_row() {
        let mut app = app();
        app.size = (WIDTH, 240);
        assert!(app.on_key(107, true));
        let last = PAGES[app.page].rows.len() - 1;
        assert_eq!(app.focus_row, Some(last));
        assert!(app.scroll >= 1.0);
    }

    #[test]
    fn hit_test_maps_sidebar_and_rows() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let layout = app.layout();
        let nav = layout::nav_geom(&layout, &app.nav, 0.0).rows[2];
        let hit = app.hit(nav.center_x() as f64, nav.center_y() as f64);
        assert_eq!(hit.page, app.nav[2].page);
        let row = layout::row_rect(&layout, 0, 0.0);
        let hit = app.hit((row.x + 20.0) as f64, row.center_y() as f64);
        assert_eq!(hit.row, Some(0));
        assert!(!hit.control);
        let control = layout::control_rect(row);
        let hit = app.hit(control.center_x() as f64, control.center_y() as f64);
        assert!(hit.control);
    }

    /// 推进动画直到停稳，返回跑了多少帧。
    fn settle_frames(app: &mut SettingsApp) -> usize {
        let mut now = Instant::now();
        let mut frames = 0;
        while app.sync_feedback(now) && frames < 240 {
            now += std::time::Duration::from_millis(16);
            frames += 1;
        }
        frames
    }

    #[test]
    fn clicking_a_group_header_collapses_and_restores_it() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let header = layout::nav_geom(&app.layout(), &app.nav, 0.0).rows[0];
        let hit = app.hit(header.center_x() as f64, header.center_y() as f64);
        assert_eq!(hit.page, None, "分组头不是页项");
        assert_eq!(hit.nav_group, Some(0));
        app.on_click(
            PointerButton::Left,
            header.center_x() as f64,
            header.center_y() as f64,
        );
        assert!(!app.expanded[0], "点分组头应把它收起");
        // 收起是抽屉式过渡：点下的那一帧整组还满高，随后连续收缩到 0，
        // 而不是整列一步跳变。
        let full = layout::nav_total(&app.nav);
        let frames = settle_frames(&mut app);
        assert!(frames > 1, "收起应是逐帧过渡，而不是一步到位");
        assert!(layout::nav_total(&app.nav) < full, "收起后整列应该变短");
        assert!(
            app.nav
                .iter()
                .filter(|entry| entry.group == 0 && entry.page.is_some())
                .all(|entry| entry.reveal == 0.0),
            "收起的分组里页项高度收成 0"
        );
        // 再点一次恢复展开，整列高度回到原样。
        let header = layout::nav_geom(&app.layout(), &app.nav, 0.0).rows[0];
        app.on_click(
            PointerButton::Left,
            header.center_x() as f64,
            header.center_y() as f64,
        );
        assert!(app.expanded[0]);
        settle_frames(&mut app);
        assert_eq!(layout::nav_total(&app.nav), full, "展开后高度回到原样");
    }

    #[test]
    fn collapsing_animation_shrinks_rows_continuously() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let full = layout::nav_total(&app.nav);
        app.toggle_group(0);
        let mut now = Instant::now();
        let mut heights = Vec::new();
        for _ in 0..10 {
            now += std::time::Duration::from_millis(16);
            app.sync_feedback(now);
            heights.push(layout::nav_total(&app.nav));
        }
        // 高度必须单调变小，且中途真的停在 0 与满高之间：这就是抽屉的
        // 平滑收起，而不是硬切。
        assert!(
            heights.windows(2).all(|pair| pair[1] <= pair[0]),
            "收起过程中整列只该越来越短：{heights:?}"
        );
        assert!(
            heights.iter().any(|height| *height > 0.0 && *height < full),
            "中途应出现收了一半的中间态：{heights:?}"
        );
    }

    #[test]
    fn selecting_a_page_in_a_collapsed_group_expands_it() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        app.toggle_group(0);
        assert!(!app.expanded[0]);
        // 键盘切到被收起分组里的页：分组要自动展开，页项才看得见。
        let target = model::group_pages(&model::NAV_GROUPS[0])[1];
        app.select_page(target);
        assert!(app.expanded[0], "切到被收起的组时应自动展开");
        settle_frames(&mut app);
        assert_eq!(app.nav_slot(), Some(1), "展开后页项按组内顺序占位");
    }

    #[test]
    fn collapsing_the_active_group_hides_the_pill_in_place() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        // 选一个不在首组的页：收起它的分组后，页项会从整列里消失。
        let group = 1;
        let page = model::group_pages(&model::NAV_GROUPS[group])[0];
        app.select_page(page);
        settle_frames(&mut app);

        let slot = app.nav_slot().expect("当前页应占一个槽位");
        app.toggle_group(group);
        settle_frames(&mut app);
        // 高亮块不换槽位：它跟着自己那一行一起收缩到 0 高度，原地消失，
        // 不会滑到别的页项上。
        assert_eq!(
            app.nav_pill.value(),
            slot as f32,
            "收起时高亮块应留在原槽位，不能滑到别的页项上"
        );
        let pill = layout::nav_geom(&app.layout(), &app.nav, 0.0)
            .pages
            .get(slot)
            .copied()
            .expect("槽位应仍在列里");
        assert_eq!(pill.h, 0.0, "收起后高亮块高度应收到 0");
        assert!(!app.sync_feedback(Instant::now()), "停稳后不应再请求帧");

        app.toggle_group(group);
        settle_frames(&mut app);
        assert_eq!(
            app.nav_pill.value(),
            slot as f32,
            "展开时高亮块原地长回来，不跨行滑动"
        );
        assert!(!app.sync_feedback(Instant::now()), "停稳后不应再请求帧");
    }

    /// 找第一个多选行，菜单相关的测试都从它出发。
    fn first_choice_row() -> (usize, usize) {
        (0..PAGES.len())
            .find_map(|page| {
                PAGES[page]
                    .rows
                    .iter()
                    .position(|row| matches!(row.kind, Kind::Choice { .. }))
                    .map(|row| (page, row))
            })
            .expect("配置里至少要有一个多选行")
    }

    /// 找第一个滑块行（整数或浮点），拖动相关的测试都从它出发。
    fn first_slider_row() -> (usize, usize) {
        (0..PAGES.len())
            .find_map(|page| {
                PAGES[page]
                    .rows
                    .iter()
                    .position(|row| {
                        matches!(
                            row.kind,
                            Kind::Int { .. } | Kind::Float { .. }
                        )
                    })
                    .map(|row| (page, row))
            })
            .expect("配置里至少要有一个滑块行")
    }

    #[test]
    fn slider_press_starts_drag_and_motion_updates_value() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let (page, row) = first_slider_row();
        app.select_page(page);
        let track = layout::slider_track(layout::control_rect(
            layout::row_rect(&app.layout(), row, 0.0),
        ));
        app.on_press(
            PointerButton::Left,
            track.center_x() as f64,
            track.center_y() as f64,
        );
        assert_eq!(app.drag_row, Some(row), "按在轨道上应开始拖动");
        // 拖到轨道最右端：拖动期间只改内存，松手才落盘，所以这里只看值
        // 不看文件。换算会按拇指的活动范围钳到 1。
        assert!(
            app.on_motion(track.right() as f64, track.center_y() as f64),
            "拖动应更新取值"
        );
        let max = model::from_ratio(PAGES[page].rows[row].kind, 1.0);
        assert_eq!(app.values[row], max);
    }

    #[test]
    fn choice_row_click_expands_menu_instead_of_cycling() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let (page, row) = first_choice_row();
        app.select_page(page);
        let before = app.values[row].clone();
        let control =
            layout::control_rect(layout::row_rect(&app.layout(), row, 0.0));
        app.on_click(
            PointerButton::Left,
            control.center_x() as f64,
            control.center_y() as f64,
        );
        let menu = app.menu.as_ref().expect("点控件应展开菜单");
        assert_eq!(menu.row, row);
        assert!(menu.entries.len() >= 2, "多选行至少要有两个选项");
        // 展开菜单不改值，只是把选项摊开。
        assert_eq!(app.values[row], before);
        assert!(app.on_key(1, true), "Esc 应收起菜单");
        // 收起是抽屉退场：动画跑完才从状态里摘掉。
        settle(&mut app);
        assert!(app.menu.is_none());
    }

    #[test]
    fn menu_hover_and_click_outside_close_it() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let (page, row) = first_choice_row();
        app.select_page(page);
        app.open_choice_menu(row);
        settle(&mut app);
        let menu = app.menu.as_ref().expect("应能展开菜单");
        let selected = menu.selected;
        let geom = paint::menu_geom(
            &app.layout(),
            row,
            app.scroll,
            menu.entries.len(),
        );
        // 挪到一个当前悬停之外的行，才能验证「悬停确实跟着指针走」。
        let raw = if menu.selected == 0 { 1 } else { 0 };
        let target = raw.min(geom.rows.len() - 1);
        let second = geom.rows[target];
        assert!(
            app.on_motion(second.center_x() as f64, second.center_y() as f64)
        );
        assert_eq!(app.menu.as_ref().unwrap().hover, Some(target));
        assert_eq!(app.menu.as_ref().unwrap().selected, selected);
        // 点在菜单面板外：只收起，不穿透到后面的行。
        app.on_click(PointerButton::Left, 4.0, 4.0);
        settle(&mut app);
        assert!(app.menu.is_none());
    }

    #[test]
    fn menu_hit_matches_the_drawn_rows() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let (page, row) = first_choice_row();
        app.select_page(page);
        app.open_choice_menu(row);
        settle(&mut app);
        let count = app.menu.as_ref().unwrap().entries.len();
        let geom = paint::menu_geom(&app.layout(), row, app.scroll, count);
        // 画出来的每一行都必须点得到，而且点到的是同一项。
        for (index, rect) in geom.rows.iter().enumerate() {
            let hit =
                app.menu_hit(rect.center_x() as f64, rect.center_y() as f64);
            assert!(hit.inside, "第 {index} 项应落在面板内");
            assert_eq!(hit.entry, Some(index));
        }
        // 面板内的空隙算「点中面板但没点中选项」，点击只会收起菜单。
        let progress = app.menu.as_ref().unwrap().drawer.progress();
        let gap = paint::menu_hit(
            &app.layout(),
            row,
            app.scroll,
            count,
            progress,
            geom.panel.x + 2.0,
            geom.panel.y + 2.0,
        );
        assert!(gap.inside);
        assert_eq!(gap.entry, None);
    }

    #[test]
    fn menu_opens_above_when_row_sits_near_the_bottom() {
        let mut app = app();
        // 把窗口压矮，让最后一行贴着底部，菜单只能往上翻。
        app.size = (WIDTH, 360);
        let (page, row) = first_choice_row();
        app.select_page(page);
        app.open_choice_menu(row);
        settle(&mut app);
        let menu = app.menu.as_ref().unwrap();
        let geom = paint::menu_geom(
            &app.layout(),
            row,
            app.scroll,
            menu.entries.len(),
        );
        assert!(
            geom.panel.bottom() <= app.layout().content.bottom(),
            "菜单必须整个落在内容区内"
        );
    }

    #[test]
    fn wheel_over_sidebar_scrolls_the_nav_column() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let max = layout::nav_max_scroll(&app.layout(), &app.nav);
        assert!(max > 0.0, "默认高度下导航栏应当可滚动");
        app.on_motion(8.0, 300.0);
        assert!(app.pointer_sidebar);
        for _ in 0..40 {
            app.on_scroll(-1.0);
        }
        assert_eq!(app.nav_scroll, max);
        assert_eq!(app.scroll, 0.0, "滚导航不该带动内容列表");
        for _ in 0..40 {
            app.on_scroll(1.0);
        }
        assert_eq!(app.nav_scroll, 0.0);
        assert!(!app.on_scroll(1.0), "滚到顶后不该再请求重绘");
    }

    #[test]
    fn wheel_over_content_leaves_the_nav_alone() {
        let mut app = app();
        app.size = (WIDTH, 300);
        let x = app.layout().content.center_x();
        app.on_motion(x as f64, 200.0);
        assert!(!app.pointer_sidebar);
        assert!(app.on_scroll(-1.0));
        assert_eq!(app.nav_scroll, 0.0);
        assert!(app.scroll > 0.0);
    }

    #[test]
    fn clicking_a_scrolled_nav_item_selects_that_page() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        app.nav_scroll = layout::nav_max_scroll(&app.layout(), &app.nav);
        let last = *layout::nav_geom(&app.layout(), &app.nav, app.nav_scroll)
            .rows
            .last()
            .expect("导航栏至少有一项");
        assert!(
            last.bottom() <= app.layout().sidebar.bottom() + 0.01,
            "滚到底时最后一项必须完整可见"
        );
        app.on_click(
            PointerButton::Left,
            last.center_x() as f64,
            last.center_y() as f64,
        );
        assert_eq!(app.page, PAGES.len() - 1);
    }

    #[test]
    fn switching_to_a_hidden_page_scrolls_it_into_view() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        app.select_page(PAGES.len() - 1);
        let slot = app.nav_slot().expect("目标页应可见");
        let rect = layout::nav_geom(&app.layout(), &app.nav, app.nav_scroll)
            .pages[slot];
        assert!(rect.y >= app.layout().sidebar.y);
        assert!(rect.bottom() <= app.layout().sidebar.bottom() + 0.01);
    }

    #[test]
    fn scroll_stays_inside_page() {
        let mut app = app();
        app.size = (WIDTH, 300);
        for _ in 0..20 {
            app.on_scroll(-1.0);
        }
        let rows = app.rows().max(1);
        let max = PAGES[app.page].rows.len().saturating_sub(rows) as f32;
        assert_eq!(app.scroll, max);
    }

    #[test]
    fn gallery_tiles_are_only_on_the_wallpaper_page() {
        let mut app = app();
        assert_eq!(app.gallery_tiles(), 0);
        assert!(app.layout().gallery.is_none());
        let index = model::page_index("wallpaper").unwrap();
        app.select_page(index);
        assert_eq!(app.gallery_tiles(), model::STYLE_OPTIONS.len());
        assert!(app.layout().gallery.is_some());
        assert_eq!(app.thumbs.len(), model::STYLE_OPTIONS.len());
    }

    #[test]
    fn clicking_a_tile_hits_the_gallery_before_the_rows() {
        let mut app = app();
        app.select_page(model::page_index("wallpaper").unwrap());
        app.size = (WIDTH, HEIGHT);
        let layout = app.layout();
        let tile = layout::tile_rect(&layout, 2).unwrap();
        let hit = app.hit(tile.center_x() as f64, tile.center_y() as f64);
        assert_eq!(hit.tile, Some(2));
        assert_eq!(hit.row, None);
    }

    #[test]
    fn picker_hit_separates_close_and_entries() {
        let mut app = app();
        app.select_page(model::page_index("wallpaper").unwrap());
        app.size = (WIDTH, HEIGHT);
        app.picker = Some(Picker {
            dir: PathBuf::from("/tmp"),
            label: String::from("/tmp"),
            entries: vec![
                PickerEntry {
                    name: "a.png".into(),
                    dir: "/tmp".into(),
                    path: PathBuf::from("/tmp/a.png"),
                    is_dir: false,
                },
                PickerEntry {
                    name: "b.png".into(),
                    dir: "/tmp".into(),
                    path: PathBuf::from("/tmp/b.png"),
                    is_dir: false,
                },
            ],
            scroll: 0.0,
            hover: None,
            press: None,
            hover_up: false,
            press_up: false,
        });
        let geom = layout::picker(&app.layout(), 2);
        let hit = app.picker_hit(
            geom.close.center_x() as f64,
            geom.close.center_y() as f64,
        );
        assert!(hit.close);
        let row = layout::picker_row(&geom, 1, 0.0);
        let hit = app.picker_hit(row.center_x() as f64, row.center_y() as f64);
        assert_eq!(hit.entry, Some(1));
        // 面板外点击要吞掉并关闭，不能穿透到后面的行。
        let outside = app.picker_hit(2.0, 2.0);
        assert!(!outside.inside);
        // 「上级目录」按钮与列表互不重叠，点它不该选中任何一行。
        let hit = app
            .picker_hit(geom.up.center_x() as f64, geom.up.center_y() as f64);
        assert!(hit.up);
        assert_eq!(hit.entry, None);
        assert!(!hit.close);
    }

    #[test]
    fn picker_entries_put_folders_before_png_images() {
        let root = std::env::temp_dir()
            .join(format!("yl-settings-picker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("b_folder")).unwrap();
        std::fs::write(root.join("a.png"), b"").unwrap();
        std::fs::write(root.join("c.txt"), b"").unwrap();
        let entries = picker_entries(&root);
        assert_eq!(entries.len(), 2, "文本文件不该出现在壁纸列表里");
        assert!(entries[0].is_dir, "文件夹要排在图片前面");
        assert_eq!(entries[0].name, "b_folder");
        assert_eq!(entries[1].name, "a.png");
        assert!(!entries[1].is_dir);
        assert_eq!(entries[1].path, root.join("a.png"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn clicking_the_close_button_requests_quit() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let close = app.layout().close;
        assert!(app.on_click(
            PointerButton::Left,
            close.center_x() as f64,
            close.center_y() as f64
        ));
        assert!(app.quit);
    }

    #[test]
    fn escape_clears_focus_before_closing() {
        let mut app = app();
        assert!(app.on_key(108, true));
        assert_eq!(app.focus_row, Some(1));
        assert!(app.on_key(1, true));
        assert_eq!(app.focus_row, None);
        assert!(!app.quit);
        assert!(app.on_key(1, true));
        assert!(app.quit);
    }

    #[test]
    fn apps_page_lists_scanned_entries() {
        let mut app = app();
        app.select_page(model::page_index("apps").unwrap());
        assert!(app.is_apps());
        assert_eq!(app.values.len(), 0);
        assert_eq!(app.item_count(), app.apps.len());
        // 扫描结果可能为空，但行命中必须夹在列表长度之内。
        let layout = app.layout();
        let row = layout::row_rect(&layout, 0, 0.0);
        let hit = app.hit(row.center_x() as f64, row.center_y() as f64);
        assert_eq!(hit.row, if app.apps.is_empty() { None } else { Some(0) });
    }

    #[test]
    fn press_and_release_track_sidebar_target() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let nav = layout::nav_geom(&app.layout(), &app.nav, 0.0).rows[2];
        app.on_press(
            PointerButton::Left,
            nav.center_x() as f64,
            nav.center_y() as f64,
        );
        assert_eq!(app.press_page, Some(2));
        assert!(app.on_release(), "松手应清掉按下落点");
        assert_eq!(app.press_page, None);
        assert!(!app.on_release(), "重复松手不该重复标脏");
    }

    #[test]
    fn right_press_does_not_mark_pressed() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let nav = layout::nav_geom(&app.layout(), &app.nav, 0.0).rows[1];
        app.on_press(
            PointerButton::Right,
            nav.center_x() as f64,
            nav.center_y() as f64,
        );
        assert_eq!(app.press_page, None, "右键不参与按下反馈");
    }

    #[test]
    fn press_on_close_button_is_tracked() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let close = app.layout().close;
        app.on_press(
            PointerButton::Left,
            close.center_x() as f64,
            close.center_y() as f64,
        );
        assert!(app.press_close);
        assert!(app.on_release());
        assert!(!app.press_close);
    }

    #[test]
    fn feedback_settles_and_stops_requesting_frames() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let nav = layout::nav_geom(&app.layout(), &app.nav, 0.0).rows[1];
        assert!(app.on_motion(nav.center_x() as f64, nav.center_y() as f64));
        let mut now = Instant::now();
        assert!(app.sync_feedback(now));
        let mut animating = true;
        let mut frames = 0;
        while animating && frames < 120 {
            now += std::time::Duration::from_millis(16);
            animating = app.sync_feedback(now);
            frames += 1;
        }
        assert!(!animating, "{frames} 帧后仍未收敛");
        assert_eq!(app.pages.get(1).hover, 1.0);
    }

    #[test]
    fn reset_feedback_clears_every_slot() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let nav = layout::nav_geom(&app.layout(), &app.nav, 0.0).rows[1];
        app.on_motion(nav.center_x() as f64, nav.center_y() as f64);
        app.sync_feedback(Instant::now());
        app.reset_feedback();
        assert_eq!(app.hover_page, None);
        assert_eq!(app.press_page, None);
        assert!(app.pages.hover().is_empty(), "进度集应被清空");
    }

    #[test]
    fn picker_press_tracks_the_entry_under_the_pointer() {
        let mut app = app();
        app.select_page(model::page_index("wallpaper").unwrap());
        app.size = (WIDTH, HEIGHT);
        app.picker = Some(Picker {
            dir: PathBuf::from("/tmp"),
            label: String::from("/tmp"),
            entries: vec![PickerEntry {
                name: "a.png".into(),
                dir: "/tmp".into(),
                path: PathBuf::from("/tmp/a.png"),
                is_dir: false,
            }],
            scroll: 0.0,
            hover: None,
            press: None,
            hover_up: false,
            press_up: false,
        });
        let row = layout::picker_row(&layout::picker(&app.layout(), 1), 0, 0.0);
        app.on_press(
            PointerButton::Left,
            row.center_x() as f64,
            row.center_y() as f64,
        );
        assert_eq!(app.picker.as_ref().unwrap().press, Some(0));
        assert!(app.on_release(), "松手应清掉按下落点");
        assert_eq!(app.picker.as_ref().unwrap().press, None);
    }

    #[test]
    fn picker_hover_keeps_frames_coming_until_it_settles() {
        let mut app = app();
        app.select_page(model::page_index("wallpaper").unwrap());
        app.size = (WIDTH, HEIGHT);
        app.picker = Some(Picker {
            dir: PathBuf::from("/tmp"),
            label: String::from("/tmp"),
            entries: vec![PickerEntry {
                name: "a.png".into(),
                dir: "/tmp".into(),
                path: PathBuf::from("/tmp/a.png"),
                is_dir: false,
            }],
            scroll: 0.0,
            hover: Some(0),
            press: None,
            hover_up: false,
            press_up: false,
        });
        let mut now = Instant::now();
        assert!(app.sync_feedback(now), "悬停过渡应请求下一帧");
        let mut animating = true;
        let mut frames = 0;
        while animating && frames < 120 {
            now += std::time::Duration::from_millis(16);
            animating = app.sync_feedback(now);
            frames += 1;
        }
        assert!(!animating, "{frames} 帧后仍未收敛");
        assert_eq!(app.picker_rows.get(0).hover, 1.0);
    }

    #[test]
    fn user_page_exposes_the_account_card() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let index = model::page_index("user").unwrap();
        app.select_page(index);
        let scene = app.scene();
        let user = scene.user.as_ref().expect("用户页应给出账户卡片");
        assert!(!user.user.is_empty(), "用户名不该为空");
        assert!(!user.name.is_empty(), "姓名至少回落到用户名");
        assert!(
            user.avatar_path.starts_with('~')
                || user.avatar_path == "默认头像（首字母）",
            "头像来源要么是家目录下的文件，要么是首字母占位：{}",
            user.avatar_path
        );
        // 其它页不该带账户卡片，免得绘制层把卡片画到配置行上。
        app.select_page(0);
        assert!(app.scene().user.is_none());
    }

    #[test]
    fn user_page_content_is_not_a_config_row() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        app.select_page(model::page_index("user").unwrap());
        let layout = app.layout();
        let x = layout.content.center_x() as f64;
        let y = layout.content.center_y() as f64;
        assert_eq!(app.hit(x, y).row, None, "账户页没有配置行");
        assert!(!app.on_click(PointerButton::Left, x, y));
    }
}