//! 终端组件：窗口生命周期、事件分发与帧提交。
//!
//! 与 `yl-panel` 采用同一套结构：阻塞等事件、按需重绘、尺寸变化才重建表面。
//! 唯一的差别是事件源有多个——Wayland 连接、每个窗格的 PTY 唤醒管道、IPC
//! 唤醒管道，全部并进同一次 `poll`，因此任何一路有事件都能立刻醒来，静止时
//! 进程只挂在一个阻塞点上。
//!
//! 一个窗口里可以有多个标签页，每个标签页又可以被拆成多个窗格，每个窗格都是
//! 一个独立的 PTY 子进程，因此 `vim` 与 `htop` 可以并排跑在同一个窗口里。
//! 标签条与窗格树的几何在 `layout` 里推导，这里只把状态、事件、像素串起来。

use std::os::unix::io::RawFd;
use std::process::ExitCode;
use std::time::Instant;

use yl_core::generated::TermFile;
use yl_core::keymap::{self, NamedKey};
use yl_ipc::transport::Listener;
use yl_ipc::{Component, ComponentRequest};
use yl_ui::pace;
use yl_ui::{
    chrome, icon, load_config, load_term, radius_all, text_engine_for, widget,
    Canvas, Chrome, ChromeScene, ChromeSpec, Color, Feedback, FeedbackSet,
    Frame, FrameUpload, Insets, MotionSpec, Rect, Shape, Spacing, TextEngine,
    Tokens, TypeRole, TypeScale,
};
use yl_wayland::{App, Event, InputEvent, PointerButton, SurfaceId};

use crate::clipboard;
use crate::input::{self, Modifiers};
use crate::layout::{self, BarHit, Dir, Split, Strip, Tree};
use crate::paint::{self, Palette, Renderer, View};
use crate::prompt;
use crate::pty::{self, Pty, Reader};
use crate::select::{self, Point, Selection};
use crate::vt::Parser;

/// 默认窗口尺寸：900×560 在 1080p 下留出足够上下文，又不至于遮住整屏。
pub const WIDTH: u32 = 900;
pub const HEIGHT: u32 = 560;

/// 滚轮一格滚几行。
const WHEEL_LINES: usize = 3;
/// 标签条整行的高度：标签本身的高度再加一圈上下留白。
const STRIP_H: f32 = layout::TAB_H + 8.0;
/// 标签条右侧距窗口边缘的留白。
const STRIP_END_PAD: f32 = 12.0;

/// 右键菜单里的动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuAction {
    Copy,
    Paste,
    SelectAll,
    Clear,
}

/// 菜单项：文案与动作一一对应，顺序就是显示顺序。
const MENU_ITEMS: [(&str, MenuAction); 4] = [
    ("复制", MenuAction::Copy),
    ("粘贴", MenuAction::Paste),
    ("全选", MenuAction::SelectAll),
    ("清屏", MenuAction::Clear),
];

/// 打开中的右键菜单：几何 + 指针停在哪一项。
struct MenuState {
    geom: layout::Menu,
    /// 指针停在第几项上；`None` 表示指针不在任何一项上。
    hover: Option<usize>,
}

/// 一个窗格：一个 PTY 子进程 + 它自己的屏幕模型与视图。
///
/// 窗格是「终端」的最小单位：拆出来的每一块、每个标签页里的每一块都是一个
/// 独立的 `Pane`，彼此不共享解析器与滚动历史。
struct Pane {
    id: u64,
    /// 读端必须排在 `pty` 之前：结构体按声明顺序释放，读线程要先停下来，
    /// 之后才能关掉主端 fd——否则线程可能还在 `poll` 一个已被关闭、
    /// 甚至已被别的窗格复用的 fd 号。
    reader: Reader,
    pty: Pty,
    parser: Parser,
    view: View,
    /// 子进程通过 OSC 0/1/2 上报的标题；`None` 表示沿用默认的「终端 N」。
    title: Option<String>,
    /// 标题刚被改过，需要让标签条重新量宽度。
    title_dirty: bool,
    cols: usize,
    rows: usize,
}

impl Pane {
    fn spawn(
        id: u64,
        program: &str,
        args: &[String],
        cols: usize,
        rows: usize,
        scrollback: usize,
    ) -> Result<Self, String> {
        let pty = Pty::spawn(program, args, cols, rows)
            .map_err(|error| format!("启动 {program} 失败：{error}"))?;
        let reader = Reader::new(pty.master())
            .map_err(|error| format!("创建 PTY 读取线程失败：{error}"))?;
        Ok(Self {
            id,
            reader,
            pty,
            parser: Parser::new(cols, rows, scrollback),
            view: View {
                scroll: 0,
                selection: None,
                block_cursor: true,
            },
            title: None,
            title_dirty: false,
            cols,
            rows,
        })
    }

    /// 尺寸变化：屏幕模型与 PTY 都要同步，否则 shell 会按旧列数折行。
    fn resize(&mut self, cols: usize, rows: usize) {
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.parser.resize(cols, rows);
        self.pty.resize(cols, rows);
        let max = self.parser.grid().scrollback_len();
        self.view.scroll = self.view.scroll.min(max);
    }

    /// 喂一段 PTY 输出，返回是否需要重绘。
    ///
    /// shell 与 `vim`、`htop` 这类程序会通过 OSC 上报标题，标签条跟着它走，
    /// 和真实终端一致：标签上显示的是「这里正在跑什么」，而不是固定编号。
    fn feed(&mut self, bytes: &[u8]) -> bool {
        let outcome = self.parser.feed(bytes);
        if !outcome.replies.is_empty() {
            self.pty.write(&outcome.replies);
        }
        let mut changed = outcome.dirty;
        if let Some(title) = outcome.title {
            let next = {
                let trimmed = title.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            };
            if next != self.title {
                self.title = next;
                self.title_dirty = true;
                changed = true;
            }
        }
        changed
    }
}

/// 一个标签页：一棵窗格树 + 该标签自己的子进程集合。
struct Tab {
    title: String,
    tree: Tree,
    panes: Vec<Pane>,
    /// 当前接收键盘输入的窗格编号。
    focus: u64,
}

impl Tab {
    /// 标签上显示的标题：优先用焦点窗格上报的标题，其次才是编号。
    fn title(&self) -> &str {
        self.pane(self.focus)
            .and_then(|pane| pane.title.as_deref())
            .unwrap_or(&self.title)
    }

    fn pane(&self, id: u64) -> Option<&Pane> {
        self.panes.iter().find(|pane| pane.id == id)
    }

    fn pane_mut(&mut self, id: u64) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|pane| pane.id == id)
    }

    fn focused(&self) -> Option<&Pane> {
        self.pane(self.focus)
    }

    fn focused_mut(&mut self) -> Option<&mut Pane> {
        let focus = self.focus;
        self.pane_mut(focus)
    }
}

/// 终端状态：标签页、窗格、视图状态，不含窗口句柄。
struct Term {
    file: TermFile,
    palette: Palette,
    tokens: Tokens,
    shape: Shape,
    scale: TypeScale,
    tabs: Vec<Tab>,
    /// 当前显示的标签页下标。
    active: usize,
    mods: Modifiers,
    /// 拖拽选区的锚点：所在窗格 + 格子坐标。
    anchor: Option<(u64, Point)>,
    /// 指针所在的可点目标（标签条上）。
    hover: Option<BarHit>,
    /// 在哪个目标上按下了左键。
    press: Option<BarHit>,
    /// 标签条上各目标的交互反馈进度。
    bar: FeedbackSet,
    /// 指针是否停在关闭按钮上。
    hover_close: bool,
    /// 指针是否在关闭按钮上按下。
    press_close: bool,
    /// 关闭按钮的交互反馈进度。
    close: FeedbackSet,
    /// 当前标签页各窗格的矩形，供命中与方向键切换使用。
    rects: Vec<(u64, Rect)>,
    /// 标签条的几何，随标签数量与窗口宽度变化。
    strip: Strip,
    /// 指针最后停留的位置，用于判断滚轮作用于哪个窗格。
    pointer: Option<(f32, f32)>,
    /// 打开中的右键菜单；`None` 表示没开。
    menu: Option<MenuState>,
    /// 布局需要重算（标签或窗格数量变化时置位）。
    relayout_needed: bool,
    quit: bool,
    /// 窗格编号发号器，保证同一窗口内不重复。
    next_id: u64,
    /// 标签标题编号发号器。
    tab_seq: usize,
    program: String,
    args: Vec<String>,
}

impl Term {
    fn new(
        file: TermFile,
        program: String,
        args: Vec<String>,
    ) -> Result<Self, String> {
        let palette = Palette::from(&file.colors, file.opacity);
        let config = load_config();
        // 终端有自己的「不透明度」旋钮，整窗底色就照它来：壁纸从窗口底下
        // 透出来，与全局透明度各管各的，不互相打架。
        let tokens =
            Tokens::from_term(&file.colors).with_window_alpha(file.opacity);
        // 外壳（标题栏、标签条、关闭按钮）跟随全桌面字号基准；终端网格自己
        // 的字号只影响终端内容，不参与 UI 字号阶梯。
        let scale = TypeScale::from_base(config.bar.font_size);
        let motion = MotionSpec::from_config(&config.motion);
        let scrollback = file.scrollback as usize;
        let id = 1;
        let pane = Pane::spawn(id, &program, &args, 80, 24, scrollback)?;
        Ok(Self {
            file,
            palette,
            tokens,
            shape: Shape::from_bar(16, 12),
            scale,
            tabs: vec![Tab {
                title: String::from("终端 1"),
                tree: Tree::leaf(id),
                panes: vec![pane],
                focus: id,
            }],
            active: 0,
            mods: Modifiers::default(),
            anchor: None,
            hover: None,
            press: None,
            bar: FeedbackSet::new(motion),
            hover_close: false,
            press_close: false,
            close: FeedbackSet::new(motion),
            rects: Vec::new(),
            strip: Strip::default(),
            pointer: None,
            menu: None,
            relayout_needed: true,
            quit: false,
            next_id: 2,
            tab_seq: 1,
            program,
            args,
        })
    }

    fn reload(&mut self) {
        let config = load_config();
        self.file = load_term();
        self.palette = Palette::from(&self.file.colors, self.file.opacity);
        self.tokens = Tokens::from_term(&self.file.colors)
            .with_window_alpha(self.file.opacity);
        self.scale = TypeScale::from_base(config.bar.font_size);
        self.relayout_needed = true;
    }

    fn padding(&self) -> f32 {
        self.file.padding as f32
    }

    /// 标签条文字字号：与播放器、任务管理器的标签栏同属一个角色。
    fn tab_label_size(&self) -> f32 {
        self.scale.role(TypeRole::BodySmall)
    }

    fn scrollback(&self) -> usize {
        self.file.scrollback as usize
    }

    /// 统一外壳：标题栏 + 关闭按钮。
    fn chrome(&self, bounds: Rect) -> Chrome {
        Chrome::compute(
            bounds,
            ChromeSpec::new(&Spacing::standard(), &self.scale),
        )
    }

    /// 标签条整行：紧贴标题栏下方。
    fn strip_row(&self, bounds: Rect) -> Rect {
        let content = self.chrome(bounds).content;
        Rect::new(
            content.x,
            content.y,
            content.w,
            STRIP_H.min(content.h).max(0.0),
        )
    }

    /// 窗格区域：标签条之下、再去掉内边距。
    fn panes_area(&self, bounds: Rect) -> Rect {
        let strip = self.strip_row(bounds);
        let top = strip.bottom();
        let area =
            Rect::new(strip.x, top, strip.w, (bounds.bottom() - top).max(0.0));
        area.inset(Insets::all(self.padding()))
    }

    fn focused_pane(&self) -> Option<&Pane> {
        self.tabs.get(self.active)?.focused()
    }

    fn focused_pane_mut(&mut self) -> Option<&mut Pane> {
        self.tabs.get_mut(self.active)?.focused_mut()
    }

    /// 由当前布局重新推导标签条几何，并把每个窗格尺寸同步给 PTY。
    fn relayout(
        &mut self,
        bounds: Rect,
        text: &mut TextEngine,
        renderer: &Renderer,
    ) {
        let row = self.strip_row(bounds);
        let widths: Vec<f32> = self
            .tabs
            .iter()
            .map(|tab| {
                layout::tab_width(
                    text.measure(tab.title(), self.tab_label_size()),
                )
            })
            .collect();
        self.strip = layout::strip(
            row,
            row.right() - STRIP_END_PAD,
            &widths,
            self.active,
        );

        let area = self.panes_area(bounds);
        let rects = match self.tabs.get(self.active) {
            Some(tab) => tab.tree.rects(area, layout::GAP),
            None => Vec::new(),
        };
        if let Some(tab) = self.tabs.get_mut(self.active) {
            for (id, rect) in &rects {
                let (cols, rows) = renderer.grid_size(layout::content(*rect));
                if let Some(pane) = tab.pane_mut(*id) {
                    pane.resize(cols, rows);
                }
            }
        }
        self.rects = rects;
        self.relayout_needed = false;
    }

    /// 新建标签页并切过去。
    fn new_tab(&mut self) -> bool {
        let id = self.next_id;
        let (cols, rows) = self
            .focused_pane()
            .map(|pane| (pane.cols, pane.rows))
            .unwrap_or((80, 24));
        match Pane::spawn(
            id,
            &self.program,
            &self.args,
            cols,
            rows,
            self.scrollback(),
        ) {
            Ok(pane) => {
                self.next_id += 1;
                self.tab_seq += 1;
                let title = format!("终端 {}", self.tab_seq);
                self.tabs.push(Tab {
                    title,
                    tree: Tree::leaf(id),
                    panes: vec![pane],
                    focus: id,
                });
                self.active = self.tabs.len() - 1;
                self.relayout_needed = true;
                true
            }
            Err(error) => {
                eprintln!("[yl-term] 新建标签失败：{error}");
                false
            }
        }
    }

    /// 把当前标签页的焦点窗格一分为二，新窗格接上新的 PTY。
    fn split(&mut self, split: Split) -> bool {
        let id = self.next_id;
        let Some(tab) = self.tabs.get(self.active) else {
            return false;
        };
        let focus = tab.focus;
        let (cols, rows) = tab
            .pane(focus)
            .map(|pane| (pane.cols, pane.rows))
            .unwrap_or((80, 24));
        match Pane::spawn(
            id,
            &self.program,
            &self.args,
            cols,
            rows,
            self.scrollback(),
        ) {
            Ok(pane) => {
                self.next_id += 1;
                let tab = &mut self.tabs[self.active];
                tab.tree.split(focus, split, id);
                tab.panes.push(pane);
                tab.focus = id;
                self.relayout_needed = true;
                true
            }
            Err(error) => {
                eprintln!("[yl-term] 拆分窗格失败：{error}");
                false
            }
        }
    }

    /// 关闭指定标签页；关掉最后一个时退出窗口。
    fn close_tab(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.quit = true;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        } else if self.active > index {
            self.active -= 1;
        }
        self.relayout_needed = true;
        true
    }

    /// 关闭一个窗格；它若是标签页里最后一个窗格，等同于关闭该标签页。
    fn remove_pane(&mut self, id: u64) -> bool {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.panes.iter().any(|pane| pane.id == id))
        else {
            return false;
        };
        if self.tabs[index].panes.len() <= 1 {
            return self.close_tab(index);
        }
        let tab = &mut self.tabs[index];
        tab.tree.remove(id);
        tab.panes.retain(|pane| pane.id != id);
        if tab.focus == id {
            tab.focus = tab.tree.leaves().first().copied().unwrap_or(0);
        }
        self.relayout_needed = true;
        true
    }

    /// 关闭当前标签页里获得焦点的窗格。
    fn close_focused_pane(&mut self) -> bool {
        let Some(tab) = self.tabs.get(self.active) else {
            return false;
        };
        let focus = tab.focus;
        self.remove_pane(focus)
    }

    /// 在标签页之间循环切换。
    fn switch_tab(&mut self, delta: isize) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        let count = self.tabs.len() as isize;
        let next = (self.active as isize + delta).rem_euclid(count) as usize;
        if next == self.active {
            return false;
        }
        self.active = next;
        self.relayout_needed = true;
        true
    }

    /// 把焦点移到指定方向上的邻居窗格。
    fn focus_dir(&mut self, dir: Dir) -> bool {
        let Some(tab) = self.tabs.get(self.active) else {
            return false;
        };
        let focus = tab.focus;
        let Some(target) = layout::neighbor(&self.rects, focus, dir) else {
            return false;
        };
        if target == focus {
            return false;
        }
        let tab = &mut self.tabs[self.active];
        tab.focus = target;
        true
    }

    /// 把焦点交给某个窗格（点进正文时用）。
    fn focus_pane(&mut self, id: u64) -> bool {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        if tab.focus == id {
            return false;
        }
        tab.focus = id;
        true
    }

    /// 标签条上的一次点击落到具体动作上。
    fn activate(&mut self, hit: BarHit) -> bool {
        match hit {
            BarHit::Tab(index) => {
                if index == self.active || index >= self.tabs.len() {
                    return false;
                }
                self.active = index;
                self.relayout_needed = true;
                true
            }
            BarHit::TabClose(index) => self.close_tab(index),
            BarHit::Add => self.new_tab(),
            BarHit::SplitRow => self.split(Split::Row),
            BarHit::SplitColumn => self.split(Split::Column),
            BarHit::ClosePane => self.close_focused_pane(),
        }
    }

    /// 所有窗格的读端 fd，一起并进主循环的 `poll`。
    fn reader_fds(&self) -> Vec<RawFd> {
        self.tabs
            .iter()
            .flat_map(|tab| tab.panes.iter().map(|pane| pane.reader.wake_fd()))
            .collect()
    }

    /// 排空每个窗格的输出；返回是否需要重绘。
    ///
    /// 只有可见标签页的输出会重绘，后台标签页照常解析、照常累积历史，
    /// 切回来时内容已经是新的。任何一个窗格改了标题都要重算标签条几何，
    /// 否则标签宽度会和文字对不上。
    fn drain(&mut self) -> bool {
        let active = self.active;
        let mut dirty = false;
        let mut retitled = false;
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            for pane in &mut tab.panes {
                let output = pane.reader.take();
                if output.is_empty() {
                    continue;
                }
                let changed = pane.feed(&output);
                if index == active && changed {
                    dirty = true;
                }
                if pane.title_dirty {
                    pane.title_dirty = false;
                    retitled = true;
                }
            }
        }
        if retitled {
            self.relayout_needed = true;
            dirty = true;
        }
        dirty
    }

    /// 把各窗格暂存的写入吐出去。
    fn flush(&mut self) {
        for tab in &mut self.tabs {
            for pane in &mut tab.panes {
                pane.pty.flush();
            }
        }
    }

    /// 回收已退出的子进程：窗格没了就关窗格，标签页空了就关标签页。
    fn reap(&mut self) -> bool {
        let mut exited = Vec::new();
        for tab in &mut self.tabs {
            for pane in &mut tab.panes {
                if let Some(code) = pane.pty.try_exit() {
                    if code != 0 {
                        eprintln!("[yl-term] 子进程退出：{code}");
                    }
                    exited.push(pane.id);
                }
            }
        }
        let mut changed = false;
        for id in exited {
            changed |= self.remove_pane(id);
        }
        changed
    }

    fn modes(&self) -> crate::vt::Modes {
        self.focused_pane()
            .map(|pane| pane.parser.modes())
            .unwrap_or_default()
    }

    /// 处理一次按键，返回是否需要重绘。
    ///
    /// 组合键的顺序有讲究：先拦终端自己的快捷键（标签、窗格），剩下的才编码
    /// 成字节交给 shell——否则 `Ctrl+Shift+T` 会被当成 `Ctrl+T` 写进去。
    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        if self.mods.update(code, pressed) {
            return false;
        }
        if !pressed {
            return false;
        }
        // 菜单开着时按键先收菜单：Esc 只用来收起（不送进 shell），其它键收完
        // 照常处理，免得「已经开始打字了、菜单还挂在屏幕上」。
        if self.menu.take().is_some()
            && keymap::named(code) == Some(NamedKey::Escape)
        {
            return true;
        }
        if self.mods.ctrl && keymap::named(code) == Some(NamedKey::Tab) {
            let delta = if self.mods.shift { -1 } else { 1 };
            return self.switch_tab(delta);
        }
        if self.mods.ctrl && self.mods.shift {
            if let Some(ch) = keymap::text(code, true) {
                match ch.to_ascii_lowercase() {
                    'c' => {
                        self.copy_selection();
                        return false;
                    }
                    'v' => {
                        self.paste();
                        return false;
                    }
                    't' => return self.new_tab(),
                    'w' => {
                        let index = self.active;
                        return self.close_tab(index);
                    }
                    'd' => return self.split(Split::Row),
                    'e' => return self.split(Split::Column),
                    'x' => return self.close_focused_pane(),
                    _ => {}
                }
            }
        }
        if self.mods.alt {
            if let Some(dir) = arrow_dir(code) {
                return self.focus_dir(dir);
            }
        }
        if let Some(bytes) = input::encode(code, self.mods, &self.modes()) {
            if let Some(pane) = self.focused_pane_mut() {
                pane.pty.write(&bytes);
            }
        }
        // 输入本身不改画面，回显由 PTY 输出驱动
        false
    }

    fn copy_selection(&mut self) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        let Some(selection) = pane.view.selection else {
            return;
        };
        let text = select::text(pane.parser.grid(), &selection);
        if !text.is_empty() {
            clipboard::copy(&text);
        }
    }

    fn paste(&mut self) {
        let modes = self.modes();
        let Some(text) = clipboard::paste() else {
            return;
        };
        let bytes = input::paste(&text, &modes);
        if let Some(pane) = self.focused_pane_mut() {
            pane.pty.write(&bytes);
        }
    }

    /// 菜单项此刻是否可点：没有选区时「复制」点了也没内容，画成灰的更诚实。
    fn menu_enabled(&self, action: MenuAction) -> bool {
        match action {
            MenuAction::Copy => self
                .focused_pane()
                .map(|pane| pane.view.selection.is_some())
                .unwrap_or(false),
            _ => true,
        }
    }

    fn run_menu(&mut self, action: MenuAction) {
        if !self.menu_enabled(action) {
            return;
        }
        match action {
            MenuAction::Copy => self.copy_selection(),
            MenuAction::Paste => self.paste(),
            MenuAction::SelectAll => self.select_all(),
            MenuAction::Clear => self.clear_screen(),
        }
    }

    /// 全选：从最早一行选到最后一行的末尾。
    ///
    /// 选区用绝对行号，所以历史区也一并选中；真按 `Ctrl+C` 时会得到整屏文本，
    /// 与在别的终端里「三击」的效果一致。
    fn select_all(&mut self) {
        let Some(pane) = self.focused_pane_mut() else {
            return;
        };
        let lines = pane.parser.grid().absolute_len();
        if lines == 0 {
            return;
        }
        let cols = pane.parser.grid().cols();
        pane.view.selection = Some(Selection::new(
            Point::new(0, 0),
            Point::new(lines - 1, cols),
        ));
    }

    /// 清屏：丢掉滚动历史，再让 shell 自己把屏幕擦干净。
    ///
    /// 只清本地历史的话，屏幕上已经显示的内容不会动——用户点「清屏」看到的
    /// 画面一模一样，自然觉得没反应。所以清完历史还要往 PTY 写一个 FF（即
    /// `Ctrl+L`）：zsh/bash 的 zle 收到它会清屏并重绘提示符，`vim`、`less`
    /// 这类全屏程序收到它会重绘，和真实终端的「清屏」是同一套做法。
    fn clear_screen(&mut self) {
        let Some(pane) = self.focused_pane_mut() else {
            return;
        };
        pane.parser.grid_mut().clear_scrollback();
        pane.view.scroll = 0;
        // 选区是按绝对行号记的，历史一清行号就全变了，留着会选到乱七八糟的
        // 内容，顺手一起收掉。
        pane.view.selection = None;
        pane.pty.write(b"\x0c");
    }

    /// 像素坐标落在哪个窗格里。
    fn pane_at(&self, x: f32, y: f32) -> Option<u64> {
        self.rects
            .iter()
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(id, _)| *id)
    }

    /// 像素坐标换算成某个窗格里的格子坐标。
    fn point_in(
        &self,
        id: u64,
        x: f32,
        y: f32,
        renderer: &Renderer,
    ) -> Option<Point> {
        let rect = self
            .rects
            .iter()
            .find(|(pane, _)| *pane == id)
            .map(|(_, rect)| *rect)?;
        let pane = self.tabs.get(self.active)?.pane(id)?;
        paint::point_at(
            pane.parser.grid(),
            renderer,
            layout::content(rect),
            pane.view.scroll,
            x,
            y,
        )
    }

    /// 指针是否落在可拖动的页头空白处（页头内、且不在关闭按钮上）。
    fn drag_handle(&self, x: f32, y: f32, bounds: Rect) -> bool {
        self.chrome(bounds).hits_drag(x, y)
    }

    /// 指针按下：先看右键菜单，再看关闭按钮与标签条，落空才进正文开始选区。
    fn on_press(
        &mut self,
        button: PointerButton,
        x: f32,
        y: f32,
        bounds: Rect,
        renderer: &Renderer,
    ) -> bool {
        self.pointer = Some((x, y));
        if button == PointerButton::Right {
            // 右键先把焦点落到指针下的窗格，随后的复制 / 粘贴才作用在它上面。
            if let Some(id) = self.pane_at(x, y) {
                self.focus_pane(id);
            }
            self.menu = Some(MenuState {
                geom: layout::menu(bounds, (x, y), MENU_ITEMS.len()),
                hover: None,
            });
            return true;
        }
        if button != PointerButton::Left {
            return false;
        }
        // 菜单开着时，左键先归菜单：点中某项就执行，点在别处只收起。
        // 收起之后不再往下传，避免「关掉菜单顺手把正文的选区也清了」。
        if let Some(open) = self.menu.take() {
            if let Some(index) = layout::menu_at(&open.geom, x, y) {
                if let Some((_, action)) = MENU_ITEMS.get(index) {
                    self.run_menu(*action);
                }
            }
            return true;
        }
        if self.chrome(bounds).hits_close(x, y) {
            self.press_close = true;
            self.quit = true;
            return true;
        }
        if let Some(hit) = self.strip.hit(x, y) {
            self.press = Some(hit);
            return true;
        }
        let Some(id) = self.pane_at(x, y) else {
            return false;
        };
        let focused = self.focus_pane(id);
        if let Some(pane) = self.focused_pane_mut() {
            pane.view.selection = None;
        }
        self.anchor =
            self.point_in(id, x, y, renderer).map(|point| (id, point));
        focused || self.anchor.is_some()
    }

    /// 指针抬起：在标签条上就执行动作，在正文里就收尾选区。
    ///
    /// 「按下记目标、抬起再执行」是按钮的通行做法：按下后把指针移开再松开
    /// 不该误触发，标签条上的加号与叉号因此不会被拖拽误伤。
    fn on_release(&mut self, button: PointerButton, x: f32, y: f32) -> bool {
        if button != PointerButton::Left {
            return false;
        }
        let mut dirty = false;
        if self.press_close {
            self.press_close = false;
            dirty = true;
        }
        if let Some(hit) = self.press.take() {
            if self.strip.hit(x, y) == Some(hit) {
                self.activate(hit);
            }
            self.hover = None;
            dirty = true;
        }
        if self.anchor.take().is_some() {
            dirty = true;
        }
        dirty
    }

    /// 指针移动：更新悬停反馈，拖拽时同步更新选区。
    fn on_motion(
        &mut self,
        x: f32,
        y: f32,
        bounds: Rect,
        renderer: &Renderer,
    ) -> bool {
        self.pointer = Some((x, y));
        let mut dirty = false;
        // 菜单开着时，指针只用来高亮菜单项；底下的标签条与选区都不参与，
        // 否则从菜单上划过会在正文里拉出一条选区。
        if let Some(open) = self.menu.as_mut() {
            let hover = layout::menu_at(&open.geom, x, y);
            if hover != open.hover {
                open.hover = hover;
                dirty = true;
            }
            return dirty;
        }
        let close = self.chrome(bounds).hits_close(x, y);
        if close != self.hover_close {
            self.hover_close = close;
            dirty = true;
        }
        let hover = self.strip.hit(x, y);
        if hover != self.hover {
            self.hover = hover;
            dirty = true;
        }
        let Some((id, anchor)) = self.anchor else {
            return dirty;
        };
        let Some(point) = self.point_in(id, x, y, renderer) else {
            return dirty;
        };
        if let Some(tab) = self.tabs.get_mut(self.active) {
            if let Some(pane) = tab.pane_mut(id) {
                let selection = Selection::new(anchor, point);
                pane.view.selection = if selection.is_empty() {
                    None
                } else {
                    Some(selection)
                };
                return true;
            }
        }
        dirty
    }

    /// 滚轮：只作用在指针下的窗格上，滚动历史而不是光标。
    fn on_axis(&mut self, value: f64) -> bool {
        if value == 0.0 {
            return false;
        }
        let Some((x, y)) = self.pointer else {
            return false;
        };
        let Some(id) = self.pane_at(x, y) else {
            return false;
        };
        let lines = (value.abs().ceil() as usize).max(1) * WHEEL_LINES;
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        let Some(pane) = tab.pane_mut(id) else {
            return false;
        };
        let max = pane.parser.grid().scrollback_len();
        let scroll = if value < 0.0 {
            pane.view.scroll.saturating_add(lines).min(max)
        } else {
            pane.view.scroll.saturating_sub(lines)
        };
        if scroll == pane.view.scroll {
            return false;
        }
        pane.view.scroll = scroll;
        true
    }

    /// 把悬停 / 按下状态灌进反馈集，返回是否还有动画在跑。
    fn sync_feedback(&mut self, now: Instant) -> bool {
        let count = self.tabs.len();
        let hover = self.hover.map(|hit| layout::feedback_index(hit, count));
        let press = self.press.map(|hit| layout::feedback_index(hit, count));
        let bar =
            self.bar
                .sync(layout::feedback_slots(count), hover, press, now);
        let close = self.close.sync(
            1,
            if self.hover_close { Some(0) } else { None },
            if self.press_close { Some(0) } else { None },
            now,
        );
        bar || close
    }

    /// 指针离开窗口：所有悬停态立刻归零，避免留下一个「一直亮着」的按钮。
    ///
    /// 右键菜单也一并收起：指针已经不在窗口里，菜单既点不到也看不该继续占位。
    fn reset_feedback(&mut self) {
        self.hover = None;
        self.press = None;
        self.hover_close = false;
        self.press_close = false;
        self.anchor = None;
        self.pointer = None;
        self.menu = None;
    }

    /// 画一整帧：铺底 → 各窗格内容 → 窗格边框 → 标签条 → 标题栏。
    fn draw(&mut self, frame: &mut Frame, renderer: &Renderer) {
        let bounds = frame.canvas.bounds();
        if self.relayout_needed {
            self.relayout(bounds, &mut frame.text, renderer);
        }
        let Frame { canvas, text, .. } = frame;
        // 整窗与其它组件共用同一块实心 M3 表面，终端不再是贴在壁纸上的胶片。
        canvas.clear(Color::TRANSPARENT);
        widget::window_glass(canvas, bounds, &self.tokens);

        let rects = self.rects.clone();
        let active = self.active;
        let focus = self.tabs.get(active).map(|tab| tab.focus);
        for (id, rect) in &rects {
            let Some(pane) =
                self.tabs.get(active).and_then(|tab| tab.pane(*id))
            else {
                continue;
            };
            let content = layout::content(*rect);
            canvas.set_clip(Some(content));
            paint::draw_body(
                canvas,
                text,
                pane.parser.grid(),
                &self.palette,
                renderer,
                &pane.view,
                content,
                focus == Some(*id),
            );
        }
        canvas.set_clip(None);

        for (id, rect) in &rects {
            let radii = radius_all(yl_ui::widget::radius(rect.w, rect.h));
            let color = if focus == Some(*id) {
                self.tokens.primary.with_alpha(0.55)
            } else {
                self.tokens.outline_variant
            };
            canvas.stroke_rounded_rect(*rect, radii, 1.0, color);
        }

        self.draw_strip(canvas, text);

        let chrome = self.chrome(bounds);
        chrome::draw(
            canvas,
            text,
            &chrome,
            &ChromeScene {
                title: "终端",
                icon: Some("terminal"),
                subtitle: None,
                close: self.close.get(0),
                tokens: &self.tokens,
                shape: &self.shape,
                scale: &self.scale,
            },
        );

        self.draw_menu(canvas, text);
    }

    /// 右键菜单：投影 + 卡片 + 一列菜单项，悬停项叠一层状态色。
    fn draw_menu(&self, canvas: &mut Canvas, text: &mut TextEngine) {
        let Some(open) = self.menu.as_ref() else {
            return;
        };
        let card = open.geom.card;
        // 菜单项都落在卡片内，高亮用圆角矩形，不会漏到正文上；这里不裁卡片，
        // 让 menu_surface 的投影能正常铺到卡片外，浮层才有层次。
        widget::menu_surface(canvas, card, &self.tokens, &self.shape);
        for (index, (label, action)) in MENU_ITEMS.iter().enumerate() {
            let Some(rect) = open.geom.items.get(index).copied() else {
                continue;
            };
            let enabled = self.menu_enabled(*action);
            if enabled && open.hover == Some(index) {
                let radii = radius_all(widget::radius(rect.w, rect.h));
                widget::feedback_overlay(
                    canvas,
                    rect,
                    radii,
                    &self.tokens,
                    Feedback::HOVER,
                );
            }
            let color = if enabled {
                self.tokens.on_surface
            } else {
                self.tokens.on_surface.fade(0.38)
            };
            let label_rect = Rect::new(
                rect.x + 12.0,
                rect.y,
                (rect.w - 24.0).max(0.0),
                rect.h,
            );
            text.draw_ellipsized(
                canvas,
                label,
                label_rect,
                self.scale.role(TypeRole::Body),
                color,
            );
        }
    }

    /// 标签条：每个标签一块胶囊，右侧一排图标按钮。
    fn draw_strip(&mut self, canvas: &mut Canvas, text: &mut TextEngine) {
        let row = self.strip_row(canvas.bounds());
        if row.h <= 0.0 || row.w <= 0.0 {
            return;
        }
        canvas.fill_rect(row, self.tokens.glass_highlight);
        canvas.hline(
            row.x,
            row.bottom() - 1.0,
            row.w,
            1.0,
            self.tokens.outline_variant,
        );

        let strip = self.strip.clone();
        let count = self.tabs.len();
        for (index, tab) in self.tabs.iter().enumerate() {
            let Some(rect) = strip.tabs.get(index).copied() else {
                continue;
            };
            if rect.w <= 0.0 {
                continue;
            }
            let close = strip.closes.get(index).copied().unwrap_or_default();
            let active = index == self.active;
            let radii = radius_all(yl_ui::widget::radius(rect.w, rect.h));
            if active {
                canvas.fill_rounded_rect(
                    rect,
                    radii,
                    self.tokens.primary_container,
                );
            }
            let feedback = self
                .bar
                .get(layout::feedback_index(BarHit::Tab(index), count));
            widget::feedback_overlay(
                canvas,
                rect,
                radii,
                &self.tokens,
                feedback,
            );

            let color = if active {
                self.tokens.on_primary_container
            } else {
                self.tokens.on_surface_variant
            };
            let label = Rect::new(
                rect.x + layout::TAB_PAD,
                rect.y,
                (close.x - layout::TAB_CLOSE_GAP - rect.x - layout::TAB_PAD)
                    .max(0.0),
                rect.h,
            );
            text.draw_ellipsized(
                canvas,
                tab.title(),
                label,
                self.tab_label_size(),
                color,
            );

            let close_feedback = self
                .bar
                .get(layout::feedback_index(BarHit::TabClose(index), count));
            let glyph = widget::icon_button_feedback(
                canvas,
                close,
                &self.tokens,
                close_feedback,
            );
            icon::close(canvas, glyph, color);
        }

        let add_feedback =
            self.bar.get(layout::feedback_index(BarHit::Add, count));
        let glyph = widget::icon_button_feedback(
            canvas,
            strip.add,
            &self.tokens,
            add_feedback,
        );
        icon::plus(canvas, glyph, self.tokens.on_surface_variant);

        for (hit, rect, vertical) in [
            (BarHit::SplitRow, strip.split_row, true),
            (BarHit::SplitColumn, strip.split_column, false),
        ] {
            let feedback = self.bar.get(layout::feedback_index(hit, count));
            let glyph = widget::icon_button_feedback(
                canvas,
                rect,
                &self.tokens,
                feedback,
            );
            draw_split(canvas, glyph, vertical, self.tokens.on_surface_variant);
        }

        // 关窗格按钮：拆分之后用它退出多余的窗格，避免只能一路拆下去。
        let close_feedback = self
            .bar
            .get(layout::feedback_index(BarHit::ClosePane, count));
        let glyph = widget::icon_button_feedback(
            canvas,
            strip.close_pane,
            &self.tokens,
            close_feedback,
        );
        icon::close(canvas, glyph, self.tokens.on_surface_variant);
    }
}

/// 方向键映射成窗格方向（`Alt+方向键` 在窗格之间移动焦点）。
fn arrow_dir(code: u32) -> Option<Dir> {
    match keymap::named(code) {
        Some(NamedKey::Left) => Some(Dir::Left),
        Some(NamedKey::Right) => Some(Dir::Right),
        Some(NamedKey::Up) => Some(Dir::Up),
        Some(NamedKey::Down) => Some(Dir::Down),
        _ => None,
    }
}

/// 拆分图标：一个窗格框加一条中缝。竖缝代表左右并排，横缝代表上下堆叠。
fn draw_split(canvas: &mut Canvas, rect: Rect, vertical: bool, color: Color) {
    let side = rect.w.min(rect.h);
    if side <= 0.0 {
        return;
    }
    let area = rect.centered(side, side).shrink(side * 0.18);
    canvas.stroke_rounded_rect(area, radius_all(side * 0.08), 1.4, color);
    if vertical {
        let bar =
            Rect::new(area.center_x() - 0.7, area.y + 2.0, 1.4, area.h - 4.0);
        canvas.fill_rect(bar, color);
    } else {
        let bar =
            Rect::new(area.x + 2.0, area.center_y() - 0.7, area.w - 4.0, 1.4);
        canvas.fill_rect(bar, color);
    }
}

/// 启动子进程：优先命令行给的命令，其次 `$SHELL`，最后退回 `/bin/sh`。
///
/// 兼容 `yl-term -e <命令>` 这种各启动器通用的写法：`-e`（或 `--`）只是
/// 分隔符，后面的第一个词才是要跑的程序。
fn command() -> (String, Vec<String>) {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("-e" | "--")) {
        args.remove(0);
    }
    let mut args = args.into_iter();
    let program = args.next().unwrap_or_else(pty::default_shell);
    (program, args.collect())
}

/// 进程入口。
pub fn run() -> ExitCode {
    match main_loop() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("[yl-term] {message}");
            ExitCode::FAILURE
        }
    }
}

/// 主循环：Wayland、每个窗格的 PTY、IPC 唤醒管道全部并进同一次 `poll`。
///
/// 静止时进程只挂在一个阻塞点上，没有任何定时器轮询；只有标签条反馈动画与
/// 入场淡入期间才会以 60fps 采样，动画一收敛立刻回到阻塞等待。
fn main_loop() -> Result<(), String> {
    let (program, args) = command();
    let (program, args) = prompt::decorate(&program, args);
    let mut state = Term::new(load_term(), program, args)?;
    let mut app = App::connect().map_err(|error| error.to_string())?;
    let listener = Listener::spawn(Component::Term);
    app.set_wake_fd(listener.wake_fd());

    // 窗口尺寸：上次记住的优先，否则按配置档位缩放基准尺寸。
    let mut sizing = yl_core::window::WindowSizing::new(
        "yl-term",
        &load_config(),
        (WIDTH, HEIGHT),
    );

    let mut surface: Option<SurfaceId> = None;
    let mut frame: Option<Frame> = None;
    let mut upload = FrameUpload::new();
    let mut engine: Option<TextEngine> =
        Some(text_engine_for(&state.file.font));
    let mut renderer: Option<Renderer> = None;
    let mut dirty = true;
    // 上一帧是否真的提交出了内容：动画节拍靠它判断有没有帧在等上屏。
    let mut committed = true;

    loop {
        if surface.is_none() {
            surface = Some(app.open_app_window(
                "yl-term",
                "终端",
                sizing.initial(),
            )?);
        }

        let now = Instant::now();
        let animating = state.sync_feedback(now);
        let wait = pace::wait_ms(
            dirty && frame.is_some(),
            animating,
            committed,
            pace::IDLE_WAIT_MS,
            || app.frame_wait(surface, pace::ANIM_WAIT_MS),
        ) as i32;
        // 有按键正在重复时，把等待压到下一次重复时刻：PTY 和多路 fd 并进
        // 同一次 poll，兜底唤醒是 500ms，压不住的话长按方向键会一顿一顿。
        let wait = match app.repeat_wait_ms() {
            Some(repeat) => wait.min(repeat as i32),
            None => wait,
        };

        let mut fds = vec![app.poll_fd()];
        fds.extend(state.reader_fds());
        if let Some(fd) = listener.wake_fd() {
            fds.push(fd);
        }
        pty::poll_many(&fds, wait);

        dirty |= state.drain();
        state.flush();
        dirty |= state.reap();

        for request in listener.poll() {
            match request {
                ComponentRequest::Reload => {
                    state.reload();
                    if let Some(frame) = frame.as_mut() {
                        frame.restyle(state.tokens, &state.file.font);
                        renderer = Some(Renderer::new(
                            &mut frame.text,
                            state.file.font_size,
                        ));
                    }
                    dirty = true;
                    eprintln!("[yl-term] 配置已重载");
                }
                ComponentRequest::Quit | ComponentRequest::Hide => {
                    return Ok(())
                }
                ComponentRequest::Show { .. }
                | ComponentRequest::ShowAnchored { .. }
                | ComponentRequest::Attach { .. }
                | ComponentRequest::Ping => {}
            }
        }

        let events = app.pump(0).map_err(|error| error.to_string())?;
        for event in &events {
            match event {
                Event::Configured { id, width, height }
                    if Some(*id) == surface =>
                {
                    sizing.on_configured(*width, *height);
                    let mut next = yl_ui::reuse_frame(
                        frame.take(),
                        *width,
                        *height,
                        state.tokens,
                        || {
                            engine.take().unwrap_or_else(|| {
                                text_engine_for(&state.file.font)
                            })
                        },
                    );
                    renderer = Some(Renderer::new(
                        &mut next.text,
                        state.file.font_size,
                    ));
                    frame = Some(next);
                    state.relayout_needed = true;
                    dirty = true;
                }
                Event::Closed { id } if Some(*id) == surface => {
                    return Ok(());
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
                    let (Some(frame), Some(renderer)) =
                        (frame.as_ref(), renderer.as_ref())
                    else {
                        continue;
                    };
                    let bounds = frame.canvas.bounds();
                    dirty |=
                        state.on_motion(*x as f32, *y as f32, bounds, renderer);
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
                    let (Some(frame), Some(renderer)) =
                        (frame.as_ref(), renderer.as_ref())
                    else {
                        continue;
                    };
                    let bounds = frame.canvas.bounds();
                    dirty |= if *pressed {
                        // 页头空白处按下即请求拖动：交给合成器接管之后，
                        // 这次按下不再当成界面点击处理。
                        if *button == PointerButton::Left
                            && app.resize_at(
                                *id,
                                *x,
                                *y,
                                (bounds.w as u32, bounds.h as u32),
                            )
                        {
                            sizing.begin_resize();
                            false
                        } else if *button == PointerButton::Left
                            && state.drag_handle(*x as f32, *y as f32, bounds)
                        {
                            let _ = app.start_move(*id);
                            false
                        } else {
                            state.on_press(
                                *button, *x as f32, *y as f32, bounds, renderer,
                            )
                        }
                    } else {
                        state.on_release(*button, *x as f32, *y as f32)
                    };
                }
                Event::Input {
                    id,
                    event: InputEvent::PointerAxis { value },
                } if Some(*id) == surface => {
                    dirty |= state.on_axis(*value);
                }
                _ => {}
            }
        }

        if state.quit {
            return Ok(());
        }

        if state.relayout_needed {
            if let (Some(frame), Some(renderer)) =
                (frame.as_mut(), renderer.as_ref())
            {
                state.relayout(
                    frame.canvas.bounds(),
                    &mut frame.text,
                    renderer,
                );
                dirty = true;
            }
        }

        if !dirty && !animating {
            sizing.flush();
            continue;
        }
        let (Some(frame), Some(renderer)) = (frame.as_mut(), renderer.as_ref())
        else {
            continue;
        };
        state.draw(frame, renderer);
        let width = frame.canvas.width();
        let height = frame.canvas.height();
        let Some(id) = surface else {
            continue;
        };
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

#[cfg(test)]
mod tests {
    use super::*;

    fn term() -> Term {
        Term::new(load_term(), String::from("/bin/sh"), Vec::new())
            .expect("启动终端失败")
    }

    fn window() -> Rect {
        Rect::new(0.0, 0.0, WIDTH as f32, HEIGHT as f32)
    }

    fn lay_out(state: &mut Term) -> (TextEngine, Renderer) {
        let mut text = text_engine_for(&state.file.font);
        let renderer = Renderer::new(&mut text, state.file.font_size);
        state.relayout(window(), &mut text, &renderer);
        (text, renderer)
    }

    #[test]
    fn starts_with_a_single_tab_and_pane() {
        let state = term();
        assert_eq!(state.tabs.len(), 1);
        assert_eq!(state.active, 0);
        assert_eq!(state.tabs[0].panes.len(), 1);
        assert_eq!(state.tabs[0].focus, state.tabs[0].panes[0].id);
    }

    #[test]
    fn window_backdrop_follows_the_terminal_opacity() {
        let state = term();
        let expected = (state.file.opacity * 255.0).round() as u8;
        // 整窗底色必须带上终端自己的透明度，否则壁纸透不过来。
        assert_eq!(state.tokens.window.a, expected);
        assert_eq!(state.tokens.window_alpha, f64::from(expected) / 255.0);
    }

    #[test]
    fn new_tab_spawns_its_own_pane_and_takes_focus() {
        let mut state = term();
        assert!(state.new_tab());
        assert_eq!(state.tabs.len(), 2);
        assert_eq!(state.active, 1);
        assert_eq!(state.tabs[1].panes.len(), 1);
        assert_ne!(state.tabs[0].panes[0].id, state.tabs[1].panes[0].id);
    }

    #[test]
    fn splitting_a_tab_adds_a_pane_and_focuses_it() {
        let mut state = term();
        assert!(state.split(Split::Row));
        let tab = &state.tabs[0];
        assert_eq!(tab.panes.len(), 2);
        assert_eq!(tab.focus, tab.panes[1].id);
        assert_ne!(tab.panes[0].id, tab.panes[1].id);
    }

    #[test]
    fn split_panes_start_without_scrollback_or_a_scrolled_view() {
        let mut state = term();
        assert!(state.split(Split::Row));
        let _ = lay_out(&mut state);
        for pane in &state.tabs[0].panes {
            assert_eq!(pane.parser.grid().scrollback_len(), 0);
            assert_eq!(pane.view.scroll, 0);
        }
    }

    #[test]
    fn split_panes_tile_the_area_without_overlap() {
        let mut state = term();
        assert!(state.split(Split::Row));
        let _ = lay_out(&mut state);
        let rects = state.rects.clone();
        assert_eq!(rects.len(), 2);
        assert!(rects[0].1.right() <= rects[1].1.x);
        assert!(rects[1].1.right() <= window().right());
    }

    #[test]
    fn hit_testing_finds_the_pane_under_the_pointer() {
        let mut state = term();
        assert!(state.split(Split::Column));
        let _ = lay_out(&mut state);
        let rects = state.rects.clone();
        for (id, rect) in &rects {
            assert_eq!(
                state.pane_at(rect.center_x(), rect.center_y()),
                Some(*id)
            );
        }
        assert_eq!(state.pane_at(-40.0, -40.0), None);
    }

    #[test]
    fn strip_hit_testing_reaches_the_add_button_and_tabs() {
        let mut state = term();
        let _ = lay_out(&mut state);
        let add = state.strip.add;
        assert_eq!(
            state.strip.hit(add.center_x(), add.center_y()),
            Some(BarHit::Add)
        );
        let tab = state.strip.tabs[0];
        assert_eq!(
            state.strip.hit(tab.x + 4.0, tab.center_y()),
            Some(BarHit::Tab(0))
        );
        assert_eq!(
            state.strip.hit(
                state.strip.split_row.center_x(),
                state.strip.split_row.center_y()
            ),
            Some(BarHit::SplitRow)
        );
    }

    #[test]
    fn add_button_opens_a_tab() {
        let mut state = term();
        assert!(state.activate(BarHit::Add));
        assert_eq!(state.tabs.len(), 2);
    }

    #[test]
    fn arrow_keys_walk_between_panes() {
        let mut state = term();
        assert!(state.split(Split::Row));
        let _ = lay_out(&mut state);
        let first = state.tabs[0].panes[0].id;
        assert!(state.focus_dir(Dir::Left));
        assert_eq!(state.tabs[0].focus, first);
        assert!(state.focus_dir(Dir::Right));
        assert_ne!(state.tabs[0].focus, first);
    }

    #[test]
    fn closing_the_last_pane_closes_the_tab() {
        let mut state = term();
        assert!(state.new_tab());
        let id = state.tabs[1].panes[0].id;
        assert!(state.remove_pane(id));
        assert_eq!(state.tabs.len(), 1);
        assert_eq!(state.active, 0);
    }

    #[test]
    fn closing_the_last_tab_quits_the_window() {
        let mut state = term();
        let id = state.tabs[0].panes[0].id;
        assert!(state.remove_pane(id));
        assert!(state.quit);
    }

    #[test]
    fn closing_one_pane_keeps_its_sibling_alive() {
        let mut state = term();
        assert!(state.split(Split::Row));
        let first = state.tabs[0].panes[0].id;
        assert!(state.remove_pane(first));
        assert_eq!(state.tabs.len(), 1);
        assert_eq!(state.tabs[0].panes.len(), 1);
        assert_ne!(state.tabs[0].focus, first);
    }

    #[test]
    fn switching_tabs_keeps_each_tab_intact() {
        let mut state = term();
        assert!(state.split(Split::Row));
        assert!(state.new_tab());
        assert!(state.activate(BarHit::Tab(0)));
        assert_eq!(state.active, 0);
        assert_eq!(state.tabs[0].panes.len(), 2);
        assert_eq!(state.tabs[1].panes.len(), 1);
    }

    #[test]
    fn add_button_sits_right_after_the_last_tab() {
        let mut state = term();
        let _ = lay_out(&mut state);
        let bounds = window();
        let tab = state.strip.tabs[0];
        assert!(
            (state.strip.add.x - (tab.right() + layout::TAB_GAP)).abs() < 0.01
        );
        assert!(
            state.strip.close_pane.right()
                <= bounds.right() - STRIP_END_PAD + 0.01
        );
    }

    #[test]
    fn close_pane_button_shuts_the_focused_split() {
        let mut state = term();
        assert!(state.split(Split::Row));
        let _ = lay_out(&mut state);
        let focus = state.tabs[0].focus;
        assert!(state.activate(BarHit::ClosePane));
        assert_eq!(state.tabs[0].panes.len(), 1);
        assert_ne!(state.tabs[0].focus, focus);
    }

    #[test]
    fn close_pane_button_falls_back_to_the_tab_when_alone() {
        let mut state = term();
        assert!(state.new_tab());
        assert!(state.activate(BarHit::ClosePane));
        assert_eq!(state.tabs.len(), 1);
        assert_eq!(state.tabs[0].panes.len(), 1);
    }

    #[test]
    fn strip_reports_the_close_pane_button() {
        let mut state = term();
        let _ = lay_out(&mut state);
        let close = state.strip.close_pane;
        assert_eq!(
            state.strip.hit(close.center_x(), close.center_y()),
            Some(BarHit::ClosePane)
        );
    }

    #[test]
    fn drawing_paints_the_strip_and_the_add_glyph() {
        let mut state = term();
        let mut text = text_engine_for(&state.file.font);
        let renderer = Renderer::new(&mut text, state.file.font_size);
        let tokens = state.tokens;
        let mut frame = Frame::new(WIDTH, HEIGHT, tokens, text);
        state.draw(&mut frame, &renderer);

        let add = state.strip.add;
        let gap_x = (add.x - 10.0).max(0.0);
        let gap = frame.canvas.pixel(gap_x as u32, add.center_y() as u32);
        let mut ink = 0;
        for y in add.y as u32..add.bottom() as u32 {
            for x in add.x as u32..add.right() as u32 {
                if frame.canvas.pixel(x, y) != gap {
                    ink += 1;
                }
            }
        }
        assert!(ink > 0, "加号没有画出来");
    }

    #[test]
    fn drawing_paints_the_close_pane_glyph() {
        let mut state = term();
        let mut text = text_engine_for(&state.file.font);
        let renderer = Renderer::new(&mut text, state.file.font_size);
        let tokens = state.tokens;
        let mut frame = Frame::new(WIDTH, HEIGHT, tokens, text);
        state.draw(&mut frame, &renderer);

        let close = state.strip.close_pane;
        let gap_x = (close.x - 10.0).max(0.0);
        let gap = frame.canvas.pixel(gap_x as u32, close.center_y() as u32);
        let mut ink = 0;
        for y in close.y as u32..close.bottom() as u32 {
            for x in close.x as u32..close.right() as u32 {
                if frame.canvas.pixel(x, y) != gap {
                    ink += 1;
                }
            }
        }
        assert!(ink > 0, "关闭窗格的叉号没有画出来");
    }

    #[test]
    fn tab_title_follows_the_shell_reported_title() {
        let mut state = term();
        let id = state.tabs[0].panes[0].id;
        let pane = state.tabs[0].pane_mut(id).expect("窗格丢了");
        assert!(pane.feed(b"\x1b]2;vim ~/notes\x07"));
        assert!(pane.title_dirty);
        assert_eq!(state.tabs[0].title(), "vim ~/notes");
    }

    #[test]
    fn empty_reported_title_falls_back_to_the_number() {
        let mut state = term();
        let id = state.tabs[0].panes[0].id;
        {
            let pane = state.tabs[0].pane_mut(id).expect("窗格丢了");
            pane.feed(b"\x1b]2;vim\x07");
        }
        assert_eq!(state.tabs[0].title(), "vim");
        {
            let pane = state.tabs[0].pane_mut(id).expect("窗格丢了");
            pane.feed(b"\x1b]2;\x07");
        }
        assert_eq!(state.tabs[0].title(), "终端 1");
    }

    #[test]
    fn every_strip_target_has_its_own_feedback_slot() {
        let mut state = term();
        assert!(state.new_tab());
        let count = state.tabs.len();
        let slots = layout::feedback_slots(count);
        let mut seen = Vec::new();
        for hit in [
            BarHit::Tab(0),
            BarHit::Tab(1),
            BarHit::TabClose(0),
            BarHit::TabClose(1),
            BarHit::Add,
            BarHit::SplitRow,
            BarHit::SplitColumn,
            BarHit::ClosePane,
        ] {
            let index = layout::feedback_index(hit, count);
            assert!(index < slots);
            assert!(!seen.contains(&index));
            seen.push(index);
        }
    }

    #[test]
    fn right_click_opens_a_menu_and_select_all_fills_the_selection() {
        let mut state = term();
        let (_, renderer) = lay_out(&mut state);
        let bounds = window();
        let pane = state.rects[0].1;
        let (x, y) = (pane.center_x(), pane.center_y());
        assert!(state.on_press(PointerButton::Right, x, y, bounds, &renderer));
        let open = state.menu.as_ref().expect("右键应弹出菜单");
        assert_eq!(open.geom.items.len(), MENU_ITEMS.len());
        // 没有选区时「复制」是灰的，其余项都能点。
        assert!(!state.menu_enabled(MenuAction::Copy));
        assert!(state.menu_enabled(MenuAction::Paste));
        // 指针移到「全选」那一项上会高亮它。
        let item = open.geom.items[2];
        let (ix, iy) = (item.center_x(), item.center_y());
        assert!(state.on_motion(ix, iy, bounds, &renderer));
        assert_eq!(state.menu.as_ref().unwrap().hover, Some(2));
        // 左键点下去：菜单收起，整屏被选中，复制随之变可用。
        assert!(state.on_press(PointerButton::Left, ix, iy, bounds, &renderer));
        assert!(state.menu.is_none());
        let pane = state.focused_pane().expect("窗格丢了");
        let selection = pane.view.selection.expect("全选应有选区");
        let (start, _) = selection.ordered();
        assert_eq!(start, Point::new(0, 0));
        assert!(state.menu_enabled(MenuAction::Copy));
    }

    #[test]
    fn clicking_outside_the_menu_only_closes_it() {
        let mut state = term();
        let (_, renderer) = lay_out(&mut state);
        let bounds = window();
        let pane = state.rects[0].1;
        let (x, y) = (pane.center_x(), pane.center_y());
        state.on_press(PointerButton::Right, x, y, bounds, &renderer);
        let card = state.menu.as_ref().unwrap().geom.card;
        // 卡片外侧的空白处点一下：只收菜单，不再落到正文上。
        let outside = (card.x - 4.0, card.y - 4.0);
        assert!(state.on_press(
            PointerButton::Left,
            outside.0,
            outside.1,
            bounds,
            &renderer
        ));
        assert!(state.menu.is_none());
        assert!(state.anchor.is_none(), "收起菜单不该顺带开始选区");
    }

    #[test]
    fn clearing_the_screen_drops_the_history_and_the_selection() {
        let mut state = term();
        let _ = lay_out(&mut state);
        let id = state.tabs[0].panes[0].id;
        {
            let pane = state.tabs[0].pane_mut(id).expect("窗格丢了");
            let text: String =
                (0..80).map(|i| format!("line {i}\r\n")).collect();
            assert!(pane.feed(text.as_bytes()));
            pane.view.scroll = 2;
        }
        assert!(
            state.tabs[0].panes[0].parser.grid().scrollback_len() > 0,
            "先得把内容推进历史，才谈得上清"
        );
        state.select_all();
        assert!(state.menu_enabled(MenuAction::Copy));

        state.clear_screen();

        let pane = &state.tabs[0].panes[0];
        assert_eq!(pane.parser.grid().scrollback_len(), 0);
        assert_eq!(pane.view.scroll, 0, "清屏后视图应回到底部");
        assert!(pane.view.selection.is_none(), "历史清掉后选区行号失效");
        assert!(!state.menu_enabled(MenuAction::Copy));
    }
}
