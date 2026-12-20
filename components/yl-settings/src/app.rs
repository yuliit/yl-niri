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
use yl_core::{palette, wallgen};
use yl_ipc::transport::{self, Listener};
use yl_ipc::{Component, ComponentRequest, Request, Response};
use yl_ui::paint::Canvas;
use yl_ui::{
    load_config, palette_from, text_engine_for, FeedbackSet, Frame,
    FrameUpload, MotionSpec, Shape, Slide, TextEngine, Tokens, TypeScale,
    ValueSet,
};
use yl_wayland::{
    App, Event, InputEvent, PointerButton, SurfaceId, WindowOptions,
};

use crate::layout::{self, Layout};
use crate::model::{self, Kind, Value, PAGES};
use crate::paint::{self, Hit, PickerEntry, PickerView, Scene};

pub const WIDTH: u32 = 940;
pub const HEIGHT: u32 = 660;

const IDLE_WAIT_MS: u32 = 500;
/// 反馈过渡期间的唤醒间隔，约 60 fps；过渡一结束立刻回到阻塞等待。
const ANIM_WAIT_MS: u32 = 16;
const WHEEL_ROWS: f32 = 2.0;
/// 缩略图角半径，与磁贴描边的圆角一致。
const THUMB_RADIUS: f32 = 8.0;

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
}

struct SettingsApp {
    page: usize,
    values: Vec<Value>,
    scroll: f32,
    /// 导航栏滚动位置（像素）：页数多到一列放不下时，滚轮在侧栏上滚它。
    nav_scroll: f32,
    /// 指针是否停在导航栏上，决定滚轮滚导航还是滚内容。
    pointer_sidebar: bool,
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
    switches: ValueSet,
    /// 开关目标的暂存缓冲，避免每帧分配。
    switch_targets: Vec<f32>,
    thumbs: Vec<Canvas>,
    thumb_size: (u32, u32),
    active_tile: Option<usize>,
    /// 「应用」页扫描出来的条目；其它页为空。
    apps: Vec<AppEntry>,
    picker: Option<Picker>,
    menu: Option<ChoiceMenu>,
    status: String,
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
            switches: ValueSet::new(MotionSpec::from_config(&config.motion)),
            switch_targets: Vec::new(),
            thumbs: Vec::new(),
            thumb_size: (0, 0),
            active_tile: None,
            apps: Vec::new(),
            picker: None,
            menu: None,
            status: String::new(),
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
        app.status = String::from("就绪，改动会立即写入配置文件");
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
        self.active_tile = self.current_style(&text);
        self.ensure_thumbs();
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
        self.pages = FeedbackSet::new(spec);
        self.rows = FeedbackSet::new(spec);
        self.tiles = FeedbackSet::new(spec);
        self.close = FeedbackSet::new(spec);
        self.picker_rows = FeedbackSet::new(spec);
        self.picker_up = FeedbackSet::new(spec);
        self.menu_rows = FeedbackSet::new(spec);
        // 行下标对应的键可能变了，展开的菜单直接收起，免得指到别的行。
        self.menu = None;
        // 动效配置变了，高亮块的滑动位置直接落到当前页，避免重建后再滑一遍。
        self.nav_pill = Slide::new(spec);
        self.nav_pill.snap_to(self.page as f32);
        // 开关的过渡进度重建后直接落在真实取值，不会重播一次滑动。
        self.switches = ValueSet::new(spec);
        self.switch_targets.clear();
        // 主题色可能变了，缩略图得按新底色重画。
        self.thumb_size = (0, 0);
        self.refresh();
        self.reset_switches();
        self.status = String::from("配置已重载");
    }

    fn select_page(&mut self, index: usize) {
        if index >= PAGES.len() || index == self.page {
            return;
        }
        self.page = index;
        self.scroll = 0.0;
        self.menu = None;
        // 页数超过一列时，选中的页必须滚进可视范围，否则键盘切页会切到看不见的项。
        let layout = self.layout();
        let view = (layout.sidebar.h - layout::PAD * 2.0).max(0.0);
        let top = index as f32 * (layout::NAV_ITEM_H + layout::NAV_ITEM_GAP)
            - self.nav_scroll;
        if top < 0.0 || top + layout::NAV_ITEM_H > view {
            self.nav_scroll =
                layout::nav_scroll_for(&layout, PAGES.len(), index);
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
        self.status = format!("已切换到「{}」", PAGES[index].title);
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
            self.status = format!("写入失败：{error}");
            return false;
        }
        self.values[row] = value;
        self.status = format!("已保存 {}", def.label);
        self.refresh();
        if def.section == "wallpaper" && def.key == "source" {
            self.prompt_for_file_if_needed();
        }
        notify_daemon();
        // Dock 的开关要立刻生效：关掉时进程退出，打开时进程补起来。
        if def.section == "bar" && def.key == "dock" {
            if let Some(message) = sync_dock() {
                self.status = message;
            }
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
            switches: self.switches.values(),
            values: &self.values,
            pages: &self.pages,
            rows: &self.rows,
            focus_row: self.focus_row,
            close: self.close.get(0),
            scroll: self.scroll,
            nav_scroll: self.nav_scroll,
            status: &self.status,
            thumbs: &self.thumbs,
            tiles: &self.tiles,
            active_tile: self.active_tile,
            apps: &self.apps,
            picker: self.picker.as_ref().map(|picker| PickerView {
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
            }),
        }
    }

    fn hit(&self, x: f64, y: f64) -> Hit {
        let mut hit = paint::hit(
            &self.layout(),
            PAGES.len(),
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
        hit
    }

    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        if !pressed {
            return false;
        }
        if keymap::is_ctrl(code) {
            return false;
        }
        if self.picker.is_some() {
            return self.on_picker_key(code);
        }
        if self.menu.is_some() {
            return self.on_menu_key(code);
        }
        match keymap::named(code) {
            Some(NamedKey::Tab) => {
                let next = (self.page + 1) % PAGES.len();
                self.select_page(next);
                true
            }
            Some(NamedKey::Escape) => {
                // 有焦点先撤焦点，再按一次就关窗口，与桌面应用的习惯一致。
                if self.focus_row.take().is_some() {
                    self.status = String::from("就绪，改动会立即写入配置文件");
                } else {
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
        if self.menu.is_some() {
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
        let changed = hit.page != self.hover_page
            || hit.row != self.hover_row
            || hit.tile != self.hover_tile
            || hit.close != self.hover_close;
        self.hover_page = hit.page;
        self.hover_row = hit.row;
        self.hover_tile = hit.tile;
        self.hover_close = hit.close;
        changed | dragged
    }

    /// 指针是否落在可拖动的页头空白处。
    ///
    /// 弹窗（选择器 / 下拉菜单）打开时它们铺在页头之上，此时不拖动，
    /// 免得点弹窗空白处把窗口拖走。
    fn drag_handle(&self, x: f64, y: f64) -> bool {
        self.picker.is_none()
            && self.menu.is_none()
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
        if self.menu.is_some() {
            let hit = self.menu_hit(x, y);
            if let Some(menu) = self.menu.as_mut() {
                menu.press = hit.entry;
            }
            return;
        }
        let hit = self.hit(x, y);
        self.press_page = hit.page;
        self.press_row = hit.row;
        self.press_tile = hit.tile;
        self.press_close = hit.close;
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

    /// 把悬停 / 按下落点推给各进度集，返回是否还有过渡在跑。
    fn sync_feedback(&mut self, now: Instant) -> bool {
        let pages =
            self.pages
                .sync(PAGES.len(), self.hover_page, self.press_page, now);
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
        let nav = self.nav_pill.sync(self.page as f32, now);
        // 开关的过渡目标来自当前取值；应用页没有开关，槽位自然为空。
        // 先借出缓冲区再算目标，避免与 `&self` 的可变借用冲突，也不额外分配。
        let mut targets = std::mem::take(&mut self.switch_targets);
        targets.clear();
        targets.extend(self.switch_targets());
        self.switch_targets = targets;
        let switches = self.switches.sync(&self.switch_targets, now);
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
        let menu = match self.menu.as_ref() {
            Some(menu) => self.menu_rows.sync(
                menu.entries.len(),
                menu.hover,
                menu.press,
                now,
            ),
            None => false,
        };
        pages
            || rows
            || tiles
            || close
            || nav
            || switches
            || picker
            || up
            || menu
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
        self.press_page = None;
        self.press_row = None;
        self.press_tile = None;
        self.press_close = false;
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
        self.picker_rows.clear();
        self.picker_up.clear();
        self.menu_rows.clear();
    }

    fn on_click(&mut self, button: PointerButton, x: f64, y: f64) -> bool {
        if button != PointerButton::Left {
            return false;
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
        if self.menu.is_some() {
            let hit = self.menu_hit(x, y);
            if let Some(index) = hit.entry {
                return self.choose_menu_entry(index);
            }
            // 点在面板外就收起；点在面板空白处也吞掉，不穿透到后面的行。
            self.close_choice_menu();
            return true;
        }
        let hit = self.hit(x, y);
        if hit.close {
            self.quit = true;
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
        self.focus_row = Some(row);
        if def.kind == Kind::Action {
            self.open_picker();
            return true;
        }
        if !hit.control {
            return true;
        }
        // 多选行点一下是「展开菜单」而不是「换下一个」：选项一多，
        // 循环切换要点好几次才能落到想要的那一项。
        if matches!(def.kind, Kind::Choice { .. }) {
            return self.open_choice_menu(row);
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
        if self.menu.is_some() {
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
        let step = layout::NAV_ITEM_H + layout::NAV_ITEM_GAP;
        let step = if value < 0.0 { step } else { -step };
        let max = layout::nav_max_scroll(&layout, PAGES.len());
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
        self.menu = Some(ChoiceMenu {
            row,
            entries: labels,
            selected,
            // 悬停直接落在当前项上，键盘与鼠标的起点一致。
            hover: Some(selected),
            press: None,
        });
        self.menu_rows.clear();
        true
    }

    fn close_choice_menu(&mut self) {
        self.menu = None;
        self.menu_rows.clear();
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
        let label = short_path(&start.display().to_string());
        let entries = picker_entries(&start);
        let count = entries.len();
        self.picker = Some(Picker {
            dir: start,
            label: label.clone(),
            entries,
            scroll: 0.0,
            hover: None,
            press: None,
            hover_up: false,
            press_up: false,
        });
        self.picker_rows.clear();
        self.picker_up.clear();
        self.status = format!("浏览 {label}：{count} 项");
    }

    fn close_picker(&mut self) {
        self.picker = None;
        self.picker_rows.clear();
        self.picker_up.clear();
        self.status = String::from("已取消选择");
    }

    /// 进入 `dir`：换目录、重列条目，并把滚动与悬停归零。
    fn enter_picker_dir(&mut self, dir: PathBuf) {
        let label = short_path(&dir.display().to_string());
        let entries = picker_entries(&dir);
        let count = entries.len();
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        picker.dir = dir;
        picker.label = label.clone();
        picker.entries = entries;
        picker.scroll = 0.0;
        picker.hover = None;
        picker.press = None;
        picker.hover_up = false;
        picker.press_up = false;
        self.picker_rows.clear();
        self.picker_up.clear();
        self.status = format!("浏览 {label}：{count} 项");
    }

    /// 回到上一级目录；已经在根目录时只给提示，不关弹窗。
    fn enter_parent_dir(&mut self) -> bool {
        let Some(dir) = self.picker.as_ref().map(|picker| picker.dir.clone())
        else {
            return false;
        };
        match dir.parent() {
            Some(parent) => self.enter_picker_dir(parent.to_path_buf()),
            None => self.status = String::from("已经在最顶层目录"),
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
            self.status = format!("写入失败：{error}");
            return true;
        }
        self.refresh();
        self.status =
            format!("已切换到内置「{}」壁纸", model::STYLE_LABELS[index]);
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
            self.status = format!("写入失败：{error}");
            return true;
        }
        self.refresh();
        self.status = format!("已选择图片 {}", short_path(path));
        notify_daemon();
        true
    }

    /// 启动应用页第 `row` 项。
    fn launch(&mut self, row: usize) -> bool {
        let Some(entry) = self.apps.get(row) else {
            return false;
        };
        let name = entry.name.clone();
        let terminal = entry.terminal;
        let mut fields = entry.command().into_iter();
        let Some(program) = fields.next() else {
            self.status = format!("{name} 没有可执行的命令");
            return true;
        };
        let args: Vec<String> = fields.collect();

        // 终端应用必须先包一层终端，否则多半因为拿不到 tty 直接退出。
        let mut command = Command::new("yl-term");
        command.arg("-e").arg(&program).args(&args);
        let mut ok = terminal && spawn_reaped(&mut command);
        if !ok {
            let mut direct = Command::new(&program);
            direct.args(&args);
            ok = spawn_reaped(&mut direct);
        }
        self.status = if ok {
            format!("已启动 {name}")
        } else {
            format!("启动 {name} 失败")
        };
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
        let name = entry.name.clone();
        if !entry.removable() {
            self.status =
                format!("{name} 来自系统目录，请用发行版的包管理器卸载");
            return true;
        }
        let source = entry.source.clone();
        match std::fs::remove_file(&source) {
            Ok(()) => {
                self.status = format!("已卸载 {name}");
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
            Err(error) => self.status = format!("卸载 {name} 失败：{error}"),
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

fn main_loop() -> Result<(), String> {
    let mut state = SettingsApp::new();
    if let Some(page) = std::env::args().nth(1) {
        if let Some(index) = model::page_index(&page) {
            state.select_page(index);
        }
    }
    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Settings);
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

    loop {
        if surface.is_none() {
            surface = Some(open_surface(&mut app, sizing.initial())?);
        }

        let feedback_animating = state.sync_feedback(Instant::now());
        // 动画期间跟着合成器节拍走：上一帧提交过就等它回报上屏再画下一帧，
        // 没提交出内容时退回定时器节拍，避免空转。
        let wait = match (dirty, feedback_animating) {
            (true, _) => 0,
            (false, true) if committed => app.frame_wait(surface, ANIM_WAIT_MS),
            (false, true) => ANIM_WAIT_MS,
            (false, false) => IDLE_WAIT_MS,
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

fn open_surface(app: &mut App, size: (u32, u32)) -> Result<SurfaceId, String> {
    let options = WindowOptions::app("yl-settings", "系统设置", size.0, size.1);
    app.create_window(&options)
        .map_err(|error| error.to_string())
}

fn config_path() -> PathBuf {
    paths::config_file()
}

/// 缩略图的基准色，与守护进程生成壁纸时取同一个种子色。
fn wall_base_color() -> yl_core::Rgb {
    let config = load_config();
    config
        .theme
        .seeds
        .iter()
        .find_map(|seed| yl_core::Rgb::from_hex(seed))
        .unwrap_or(palette::DEFAULT_SEEDS[0])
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

/// 把家目录前缀换成 `~`，状态栏与弹窗里不至于被长路径挤满。
fn short_path(path: &str) -> String {
    let home = paths::home();
    let home = home.to_string_lossy();
    match path.strip_prefix(home.as_ref()) {
        Some(rest) => format!("~{}", rest),
        None => path.to_string(),
    }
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
        let nav = layout::nav_rects(&layout, PAGES.len(), 0.0)[2];
        let hit = app.hit(nav.center_x() as f64, nav.center_y() as f64);
        assert_eq!(hit.page, Some(2));
        let row = layout::row_rect(&layout, 0, 0.0);
        let hit = app.hit((row.x + 20.0) as f64, row.center_y() as f64);
        assert_eq!(hit.row, Some(0));
        assert!(!hit.control);
        let control = layout::control_rect(row);
        let hit = app.hit(control.center_x() as f64, control.center_y() as f64);
        assert!(hit.control);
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
        assert!(app.menu.is_none());
    }

    #[test]
    fn menu_hover_and_click_outside_close_it() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let (page, row) = first_choice_row();
        app.select_page(page);
        app.open_choice_menu(row);
        let menu = app.menu.as_ref().expect("应能展开菜单");
        let selected = menu.selected;
        let geom = paint::menu_geom(
            &app.layout(),
            row,
            app.scroll,
            menu.entries.len(),
        );
        let second = geom.rows[1.min(geom.rows.len() - 1)];
        assert!(
            app.on_motion(second.center_x() as f64, second.center_y() as f64)
        );
        assert_eq!(
            app.menu.as_ref().unwrap().hover,
            Some(1.min(geom.rows.len() - 1))
        );
        assert_eq!(app.menu.as_ref().unwrap().selected, selected);
        // 点在菜单面板外：只收起，不穿透到后面的行。
        app.on_click(PointerButton::Left, 4.0, 4.0);
        assert!(app.menu.is_none());
    }

    #[test]
    fn menu_hit_matches_the_drawn_rows() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let (page, row) = first_choice_row();
        app.select_page(page);
        app.open_choice_menu(row);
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
        let gap = paint::menu_hit(
            &app.layout(),
            row,
            app.scroll,
            count,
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
        let max = layout::nav_max_scroll(&app.layout(), PAGES.len());
        assert!(max > 0.0, "默认高度下导航栏应当可滚动");
        app.on_motion(8.0, 300.0);
        assert!(app.pointer_sidebar);
        for _ in 0..10 {
            app.on_scroll(-1.0);
        }
        assert_eq!(app.nav_scroll, max);
        assert_eq!(app.scroll, 0.0, "滚导航不该带动内容列表");
        for _ in 0..10 {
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
        app.nav_scroll = layout::nav_max_scroll(&app.layout(), PAGES.len());
        let last =
            *layout::nav_rects(&app.layout(), PAGES.len(), app.nav_scroll)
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
        let rect =
            layout::nav_rects(&app.layout(), PAGES.len(), app.nav_scroll)
                [PAGES.len() - 1];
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
        let nav = layout::nav_rects(&app.layout(), PAGES.len(), 0.0)[2];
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
        let nav = layout::nav_rects(&app.layout(), PAGES.len(), 0.0)[1];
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
        let nav = layout::nav_rects(&app.layout(), PAGES.len(), 0.0)[1];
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
        let nav = layout::nav_rects(&app.layout(), PAGES.len(), 0.0)[1];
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
}
