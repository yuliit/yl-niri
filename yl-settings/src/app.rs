//! 设置组件：窗口生命周期、事件分发、配置写回。
//!
//! 每次改动都走「读文本 → 改一行 → 写回 → 通知 yld 重载」这一条链路，
//! 因此设置窗口不需要维护自己的配置副本，也不会出现界面与文件不一致。

use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::Instant;

use yl_core::desktop::AppEntry;
use yl_core::keymap::{self, NamedKey};
use yl_core::paths;
use yl_core::{palette, wallgen};
use yl_ipc::transport::{self, Listener};
use yl_ipc::{Component, ComponentRequest, Request, Response};
use yl_ui::paint::Canvas;
use yl_ui::{
    load_config, palette_from, text_engine_for, FeedbackSet, Frame, MotionSpec, Shape, TextEngine,
    Tokens, TypeScale,
};
use yl_wayland::{App, Event, InputEvent, PointerButton, SurfaceId, WindowOptions};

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
    entries: Vec<PickerEntry>,
    scroll: f32,
    hover: Option<usize>,
}

struct SettingsApp {
    page: usize,
    values: Vec<Value>,
    scroll: f32,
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
    /// 四组控件的悬停 / 按下进度，驱动平滑过渡。
    pages: FeedbackSet,
    rows: FeedbackSet,
    tiles: FeedbackSet,
    close: FeedbackSet,
    thumbs: Vec<Canvas>,
    thumb_size: (u32, u32),
    active_tile: Option<usize>,
    /// 「应用」页扫描出来的条目；其它页为空。
    apps: Vec<AppEntry>,
    picker: Option<Picker>,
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
        let shape = Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        let scale = TypeScale::from_base(config.bar.font_size);
        let sidebar_right = matches!(config.settings.sidebar, yl_core::config::SidebarSide::Right);
        let mut app = Self {
            page: 0,
            values: Vec::new(),
            scroll: 0.0,
            hover_page: None,
            hover_row: None,
            focus_row: None,
            hover_tile: None,
            hover_close: false,
            press_page: None,
            press_row: None,
            press_tile: None,
            press_close: false,
            pages: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            rows: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            tiles: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            close: FeedbackSet::new(MotionSpec::from_config(&config.motion)),
            thumbs: Vec::new(),
            thumb_size: (0, 0),
            active_tile: None,
            apps: Vec::new(),
            picker: None,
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
        self.values = page.rows.iter().map(|row| model::read(&text, row)).collect();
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
        if self.thumb_size == (width, height) && self.thumbs.len() == model::STYLE_OPTIONS.len() {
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
        self.shape = Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        self.scale = TypeScale::from_base(config.bar.font_size);
        self.font = config.bar.font.clone();
        self.sidebar_right = matches!(config.settings.sidebar, yl_core::config::SidebarSide::Right);
        // 主题色可能变了，缩略图得按新底色重画。
        self.thumb_size = (0, 0);
        self.refresh();
        self.status = String::from("配置已重载");
    }

    fn select_page(&mut self, index: usize) {
        if index >= PAGES.len() || index == self.page {
            return;
        }
        self.page = index;
        self.scroll = 0.0;
        self.focus_row = None;
        self.hover_row = None;
        self.hover_tile = None;
        self.press_row = None;
        self.press_tile = None;
        self.rows.clear();
        self.tiles.clear();
        self.refresh();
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
            updated = yl_core::toml_patch::set_str(&updated, "wallpaper", "source", "builtin");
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
        true
    }

    /// 切到「图片文件」但当前路径不可用时，直接弹选择框，少一次点击。
    fn prompt_for_file_if_needed(&mut self) {
        let page = &PAGES[self.page];
        if page.id != "wallpaper" {
            return;
        }
        let Some(source) = page.rows.iter().position(|row| row.key == "source") else {
            return;
        };
        if !matches!(self.values.get(source), Some(Value::Choice { index: 1 })) {
            return;
        }
        let Some(path_row) = page.rows.iter().position(|row| row.key == "path") else {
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
            values: &self.values,
            pages: &self.pages,
            rows: &self.rows,
            focus_row: self.focus_row,
            close: self.close.get(0),
            scroll: self.scroll,
            status: &self.status,
            thumbs: &self.thumbs,
            tiles: &self.tiles,
            active_tile: self.active_tile,
            apps: &self.apps,
            picker: self.picker.as_ref().map(|picker| PickerView {
                entries: &picker.entries,
                hover: picker.hover,
                scroll: picker.scroll,
            }),
        }
    }

    fn hit(&self, x: f64, y: f64) -> Hit {
        let mut hit = paint::hit(
            &self.layout(),
            PAGES.len(),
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
            Some(NamedKey::Enter) | Some(NamedKey::Space) => self.activate_focus(),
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
            Kind::Toggle => model::toggle(&value),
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
        let value = self.values[row].clone();
        let next = match def.kind {
            Kind::Toggle => model::toggle(&value),
            Kind::Choice { .. } => model::cycle(&value, def.kind),
            Kind::Action => {
                self.open_picker();
                return true;
            }
            _ => value,
        };
        self.commit(row, next)
    }

    fn on_motion(&mut self, x: f64, y: f64) -> bool {
        if self.picker.is_some() {
            let entry = self.picker_hit(x, y).entry;
            let changed = self.picker.as_ref().is_some_and(|picker| picker.hover != entry);
            if let Some(picker) = self.picker.as_mut() {
                picker.hover = entry;
            }
            return changed;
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
        changed
    }

    /// 指针按下：记录落点，供松手清空；反馈进度由 [`Self::sync_feedback`] 驱动。
    fn on_press(&mut self, button: PointerButton, x: f64, y: f64) {
        if button != PointerButton::Left || self.picker.is_some() {
            return;
        }
        let hit = self.hit(x, y);
        self.press_page = hit.page;
        self.press_row = hit.row;
        self.press_tile = hit.tile;
        self.press_close = hit.close;
    }

    /// 指针松手：清掉按下落点，返回是否有状态变化。
    fn on_release(&mut self) -> bool {
        self.press_page.take().is_some()
            | self.press_row.take().is_some()
            | self.press_tile.take().is_some()
            | std::mem::take(&mut self.press_close)
    }

    /// 把悬停 / 按下落点推给四组进度集，返回是否还有过渡在跑。
    fn sync_feedback(&mut self, now: Instant) -> bool {
        let pages = self.pages.sync(PAGES.len(), self.hover_page, self.press_page, now);
        let rows = self
            .rows
            .sync(self.row_count(), self.hover_row, self.press_row, now);
        let tiles = self
            .tiles
            .sync(self.tile_count(), self.hover_tile, self.press_tile, now);
        let close = self.close.sync(1, self.hover_close.then_some(0), self.press_close.then_some(0), now);
        pages || rows || tiles || close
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
        self.layout().gallery.map(|gallery| gallery.tiles).unwrap_or(0)
    }

    /// 清空所有悬停 / 按下状态与进度，用于切页与指针离开。
    fn reset_feedback(&mut self) {
        self.hover_page = None;
        self.hover_row = None;
        self.hover_tile = None;
        self.hover_close = false;
        self.press_page = None;
        self.press_row = None;
        self.press_tile = None;
        self.press_close = false;
        self.pages.clear();
        self.rows.clear();
        self.tiles.clear();
        self.close.clear();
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
            if let Some(index) = hit.entry {
                self.choose_entry(index);
                return true;
            }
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
        let value = self.values[row].clone();
        let next = match def.kind {
            Kind::Toggle => model::toggle(&value),
            Kind::Choice { .. } => model::cycle(&value, def.kind),
            _ => {
                let ratio = paint::ratio_at(&self.layout(), row, self.scroll, x as f32);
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
        if self.picker.is_some() {
            return self.scroll_picker(value);
        }
        let step = if value < 0.0 {
            WHEEL_ROWS
        } else {
            -WHEEL_ROWS
        };
        let rows = self.rows().max(1);
        let max_scroll = self.item_count().saturating_sub(rows) as f32;
        let next = (self.scroll + step).clamp(0.0, max_scroll);
        if next == self.scroll {
            return false;
        }
        self.scroll = next;
        true
    }

    fn picker_hit(&self, x: f64, y: f64) -> paint::PickerHit {
        let (entries, scroll) = match self.picker.as_ref() {
            Some(picker) => (picker.entries.len(), picker.scroll),
            None => (0, 0.0),
        };
        paint::picker_hit(&self.layout(), entries, scroll, x as f32, y as f32)
    }

    fn open_picker(&mut self) {
        let entries = wallpaper_entries();
        let count = entries.len();
        self.picker = Some(Picker {
            entries,
            scroll: 0.0,
            hover: None,
        });
        self.status = if count == 0 {
            String::from("没有可用的 PNG 图片")
        } else {
            format!("找到 {count} 张 PNG 图片")
        };
    }

    fn close_picker(&mut self) {
        self.picker = None;
        self.status = String::from("已取消选择");
    }

    fn on_picker_key(&mut self, code: u32) -> bool {
        let Some(picker) = self.picker.as_ref() else {
            return false;
        };
        let count = picker.entries.len();
        let visible = layout::picker_visible(&layout::picker(&self.layout(), count));
        let max_scroll = count.saturating_sub(visible.max(1)) as f32;
        let hover = picker.hover.unwrap_or(0);
        let scroll = picker.scroll;
        match keymap::named(code) {
            Some(NamedKey::Escape) => {
                self.close_picker();
                true
            }
            Some(NamedKey::Up) => {
                self.move_picker_hover(hover.saturating_sub(1), visible, max_scroll);
                true
            }
            Some(NamedKey::Down) => {
                if count == 0 {
                    return false;
                }
                self.move_picker_hover((hover + 1).min(count - 1), visible, max_scroll);
                true
            }
            Some(NamedKey::PageDown) => {
                self.set_picker_scroll((scroll + visible as f32).min(max_scroll));
                true
            }
            Some(NamedKey::PageUp) => {
                self.set_picker_scroll((scroll - visible as f32).max(0.0));
                true
            }
            Some(NamedKey::Enter) | Some(NamedKey::Space) => {
                self.choose_entry(hover);
                true
            }
            _ => false,
        }
    }

    fn move_picker_hover(&mut self, index: usize, visible: usize, max_scroll: f32) {
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        picker.hover = Some(index);
        if index as f32 >= picker.scroll + visible as f32 {
            picker.scroll = (index as f32 + 1.0 - visible as f32).min(max_scroll);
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
        let visible = layout::picker_visible(&layout::picker(&self.layout(), picker.entries.len()));
        let max_scroll = picker.entries.len().saturating_sub(visible.max(1)) as f32;
        let step = if value < 0.0 { 2.0 } else { -2.0 };
        let next = (picker.scroll + step).clamp(0.0, max_scroll);
        if next == picker.scroll {
            return false;
        }
        self.set_picker_scroll(next);
        true
    }

    /// 选中弹窗里的第 `index` 项，把它设为当前壁纸。
    fn choose_entry(&mut self, index: usize) {
        let Some(picker) = self.picker.as_ref() else {
            return;
        };
        let Some(entry) = picker.entries.get(index) else {
            return;
        };
        let full = if entry.dir.is_empty() {
            entry.name.clone()
        } else {
            format!("{}/{}", entry.dir, entry.name)
        };
        self.picker = None;
        self.set_wallpaper_file(&full);
    }

    /// 把某个内置风格设为当前壁纸。
    fn set_style(&mut self, index: usize) -> bool {
        let Some(style) = model::style_option(index) else {
            return false;
        };
        let text = read_config();
        let patched = yl_core::toml_patch::set_str(&text, "wallpaper", "generate", style);
        let patched = yl_core::toml_patch::set_str(&patched, "wallpaper", "source", "builtin");
        if let Err(error) = write_config(&patched) {
            self.status = format!("写入失败：{error}");
            return true;
        }
        self.refresh();
        self.status = format!("已切换到内置「{}」壁纸", model::STYLE_LABELS[index]);
        notify_daemon();
        true
    }

    /// 把本地图片设为当前壁纸。
    fn set_wallpaper_file(&mut self, path: &str) -> bool {
        let text = read_config();
        let patched = yl_core::toml_patch::set_str(&text, "wallpaper", "path", path);
        let patched = yl_core::toml_patch::set_str(&patched, "wallpaper", "source", "file");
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
        let mut ok = terminal
            && Command::new("yl-term")
                .arg("-e")
                .arg(&program)
                .args(&args)
                .spawn()
                .is_ok();
        if !ok {
            ok = Command::new(&program).args(&args).spawn().is_ok();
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
            self.status = format!("{name} 来自系统目录，请用发行版的包管理器卸载");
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

    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    let mut engine: Option<TextEngine> = Some(text_engine_for(&state.font));
    let mut dirty = true;

    loop {
        if surface.is_none() {
            surface = Some(open_surface(&mut app)?);
        }

        let feedback_animating = state.sync_feedback(Instant::now());
        let wait = match (dirty, feedback_animating) {
            (true, _) => 0,
            (false, true) => ANIM_WAIT_MS,
            (false, false) => IDLE_WAIT_MS,
        };
        let events = app.pump(wait).map_err(|error| error.to_string())?;

        for request in listener.poll() {
            match request {
                ComponentRequest::Reload => {
                    state.reload();
                    engine = Some(text_engine_for(&state.font));
                    if let Some(frame) = frame.as_mut() {
                        frame.tokens = state.tokens;
                    }
                    dirty = true;
                }
                ComponentRequest::Show { view } => {
                    if let Some(index) = model::page_index(&view) {
                        state.select_page(index);
                        dirty = true;
                    }
                }
                ComponentRequest::Quit | ComponentRequest::Hide => return Ok(()),
                ComponentRequest::Ping => {}
            }
        }

        for event in &events {
            match event {
                Event::Configured { id, width, height } if Some(*id) == surface => {
                    state.size = (*width, *height);
                    // 窗口尺寸变了，磁贴像素尺寸跟着变，缩略图要重画。
                    state.ensure_thumbs();
                    let text = engine
                        .take()
                        .unwrap_or_else(|| text_engine_for(&state.font));
                    frame = Some(Frame::new(*width, *height, state.tokens, text));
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
                        state.on_press(*button, *x, *y);
                        state.on_click(*button, *x, *y)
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

        if !dirty && !feedback_animating {
            continue;
        }
        let Some(frame) = frame.as_mut() else {
            continue;
        };
        let scene = state.scene();
        paint::draw(&mut frame.canvas, &mut frame.text, &scene);
        let pixels = frame.to_argb8888();
        let width = frame.canvas.width();
        let height = frame.canvas.height();
        let Some(id) = surface else {
            continue;
        };
        app.commit_frame(id, &pixels, width, height)
            .map_err(|error| error.to_string())?;
        dirty = false;
    }
}

fn open_surface(app: &mut App) -> Result<SurfaceId, String> {
    let options = WindowOptions::app("yl-settings", "系统设置", WIDTH, HEIGHT);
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
    let image = wallgen::generate(style, width, height, wallgen::DEFAULT_SEED, base);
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
fn corner_coverage(x: u32, y: u32, width: u32, height: u32, radius: f32) -> f32 {
    let cx = x as f32 + 0.5;
    let cy = y as f32 + 0.5;
    let near_x = cx < radius || cx > width as f32 - radius;
    let near_y = cy < radius || cy > height as f32 - radius;
    if !(near_x && near_y) {
        return 1.0;
    }
    let px = if cx < radius { radius } else { width as f32 - radius };
    let py = if cy < radius { radius } else { height as f32 - radius };
    let dx = cx - px;
    let dy = cy - py;
    let distance = (dx * dx + dy * dy).sqrt();
    (radius + 0.5 - distance).clamp(0.0, 1.0)
}

/// 可选的图片文件：壁纸目录、当前图片所在目录，以及常见下载位置。
fn wallpaper_entries() -> Vec<PickerEntry> {
    let config = load_config();
    let mut dirs: Vec<PathBuf> = vec![paths::expand_tilde(&config.wallpaper.dir)];
    if let Some(parent) = paths::expand_tilde(&config.wallpaper.path).parent() {
        dirs.push(parent.to_path_buf());
    }
    for candidate in ["~/Pictures", "~/Downloads", "~/Desktop"] {
        dirs.push(paths::expand_tilde(candidate));
    }
    let mut seen = std::collections::HashSet::new();
    let mut entries = Vec::new();
    for dir in dirs {
        for path in yl_core::wallpaper::list_images(&dir) {
            if !yl_core::wallpaper::is_decodable(&path) {
                continue;
            }
            if !seen.insert(path.clone()) {
                continue;
            }
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let dir = path
                .parent()
                .map(|parent| parent.display().to_string())
                .unwrap_or_default();
            entries.push(PickerEntry { name, dir });
        }
    }
    entries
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
        let nav = layout::nav_rects(&layout, PAGES.len())[2];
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
            entries: vec![
                PickerEntry {
                    name: "a.png".into(),
                    dir: "/tmp".into(),
                },
                PickerEntry {
                    name: "b.png".into(),
                    dir: "/tmp".into(),
                },
            ],
            scroll: 0.0,
            hover: None,
        });
        let geom = layout::picker(&app.layout(), 2);
        let hit = app.picker_hit(geom.close.center_x() as f64, geom.close.center_y() as f64);
        assert!(hit.close);
        let row = layout::picker_row(&geom, 1, 0.0);
        let hit = app.picker_hit(row.center_x() as f64, row.center_y() as f64);
        assert_eq!(hit.entry, Some(1));
        // 面板外点击要吞掉并关闭，不能穿透到后面的行。
        let outside = app.picker_hit(2.0, 2.0);
        assert!(!outside.inside);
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
        let nav = layout::nav_rects(&app.layout(), PAGES.len())[2];
        app.on_press(PointerButton::Left, nav.center_x() as f64, nav.center_y() as f64);
        assert_eq!(app.press_page, Some(2));
        assert!(app.on_release(), "松手应清掉按下落点");
        assert_eq!(app.press_page, None);
        assert!(!app.on_release(), "重复松手不该重复标脏");
    }

    #[test]
    fn right_press_does_not_mark_pressed() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let nav = layout::nav_rects(&app.layout(), PAGES.len())[1];
        app.on_press(PointerButton::Right, nav.center_x() as f64, nav.center_y() as f64);
        assert_eq!(app.press_page, None, "右键不参与按下反馈");
    }

    #[test]
    fn press_on_close_button_is_tracked() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let close = app.layout().close;
        app.on_press(PointerButton::Left, close.center_x() as f64, close.center_y() as f64);
        assert!(app.press_close);
        assert!(app.on_release());
        assert!(!app.press_close);
    }

    #[test]
    fn feedback_settles_and_stops_requesting_frames() {
        let mut app = app();
        app.size = (WIDTH, HEIGHT);
        let nav = layout::nav_rects(&app.layout(), PAGES.len())[1];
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
        let nav = layout::nav_rects(&app.layout(), PAGES.len())[1];
        app.on_motion(nav.center_x() as f64, nav.center_y() as f64);
        app.sync_feedback(Instant::now());
        app.reset_feedback();
        assert_eq!(app.hover_page, None);
        assert_eq!(app.press_page, None);
        assert!(app.pages.hover().is_empty(), "进度集应被清空");
    }
}