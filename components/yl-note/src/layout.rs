//! 编辑器的几何切分与坐标换算。
//!
//! 行高、字符宽、行号栏宽度都由字体度量推导，绘制与点击定位共用同一份结果，
//! 因此光标、选区和点击位置不会错位。

use yl_ui::chrome::{Chrome, ChromeSpec};
use yl_ui::{Rect, Spacing};

use crate::buffer::{Buffer, Encoding, LineEnding, Pos};
use crate::highlight::Language;

/// 顶部工具条高度：与其他组件共用同一档工具栏高度。
pub const TOOLBAR_H: f32 = Spacing::standard().toolbar();
/// 底部状态栏高度：一行小字加半档留白。
pub const STATUS_H: f32 = Spacing::standard().lg + Spacing::standard().xxs;
/// 行号栏与正文之间的间距。
pub const GUTTER_GAP: f32 = Spacing::standard().sm;
/// 正文左侧留白。
pub const TEXT_PAD: f32 = Spacing::standard().sm;
/// 行高相对字号的倍数。
pub const LINE_HEIGHT: f32 = 1.45;
/// 关闭按钮边长：与全桌面其它窗口同一档。
pub const CLOSE_SIZE: f32 = yl_ui::chrome::CLOSE_SIZE;
/// 页头内边距：与全桌面其它窗口同一档。
pub const CHROME_PAD: f32 = yl_ui::chrome::PAD;

/// 工具条按钮边长。
pub const BTN: f32 = Spacing::standard().xl;
/// 工具条按钮之间的细缝。
pub const BTN_GAP: f32 = Spacing::standard().xs;
/// 「文件」按钮宽度：图标、文字与折叠箭头并排。
pub const FILE_W: f32 =
    Spacing::standard().xxl + Spacing::standard().lg + Spacing::standard().xs;
/// 标签轨道高度。
pub const TAB_H: f32 = Spacing::standard().xl + Spacing::standard().xxs;
/// 标签之间的细缝。
pub const TAB_GAP: f32 = Spacing::standard().xxs;
/// 标签的最小与最大宽度。
pub const TAB_MIN: f32 = 96.0;
pub const TAB_MAX: f32 = 220.0;
/// 标签右端关闭按钮的命中宽度。
pub const TAB_CLOSE_W: f32 = 28.0;
/// 查找栏高度。
pub const SEARCH_H: f32 = Spacing::standard().xxl + Spacing::standard().xxs;
/// 功能菜单卡片宽度与行高。
pub const MENU_W: f32 = 232.0;
pub const MENU_ROW: f32 = 36.0;
/// 分组之间的分隔留白。
pub const MENU_GAP: f32 = Spacing::standard().xs;
/// 卡片上下留白。
pub const MENU_PAD: f32 = Spacing::standard().xxs;
/// 功能面板卡片宽度：滑块与下拉取值比文件菜单更吃横向空间。
pub const VIEW_W: f32 = 268.0;
/// 主题色块行高、色块高度、圆角与横向间隔。
pub const THEME_ROW: f32 = 56.0;
/// 主题色块上方标题行的高度。
pub const THEME_LABEL_ROW: f32 = 28.0;
pub const THEME_SWATCH_H: f32 = 48.0;
pub const THEME_RADIUS: f32 = 12.0;
pub const THEME_GAP: f32 = Spacing::standard().xs;
/// 字号档位：滑块与「字号」取值都取整到这些值。
pub const FONT_SIZES: [f32; 6] = [11.0, 12.0, 14.0, 16.0, 18.0, 22.0];

/// 行距档位：行高相对字号的倍数，[`Self::Standard`] 即默认行高。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineSpacing {
    Compact,
    Standard,
    Loose,
}

impl LineSpacing {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Standard, Self::Loose];

    pub fn name(self) -> &'static str {
        match self {
            Self::Compact => "紧凑",
            Self::Standard => "标准",
            Self::Loose => "宽松",
        }
    }

    pub fn factor(self) -> f32 {
        match self {
            Self::Compact => 1.25,
            Self::Standard => LINE_HEIGHT,
            Self::Loose => 1.7,
        }
    }
}

/// 字号滑块所在行的高度。
pub const FONT_ROW: f32 = 40.0;
/// 下拉选项行高。
pub const OPTION_ROW: f32 = 34.0;
/// 另存为对话框的尺寸。
pub const DIALOG_W: f32 = 420.0;
pub const DIALOG_H: f32 = 168.0;
pub const DIALOG_BTN_W: f32 = 76.0;
pub const DIALOG_BTN_H: f32 = 34.0;
/// 未保存确认框的尺寸。
pub const CONFIRM_W: f32 = 400.0;
pub const CONFIRM_H: f32 = 160.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub toolbar: Rect,
    /// 标签轨道：只有一个标签时不铺。
    pub tabs: Option<Rect>,
    /// 查找栏：未打开时为 `None`。
    pub search: Option<Rect>,
    pub gutter: Rect,
    pub text_area: Rect,
    pub status: Rect,
    /// 工具栏右上角关闭按钮。
    pub close: Rect,
    /// 工具栏左端「文件」按钮。
    pub file: Rect,
    /// 「文件」右侧的新建标签页按钮。
    pub newtab: Rect,
    /// 关闭按钮左侧的功能菜单按钮。
    pub menu: Rect,
    /// 两簇按钮之间的居中标题区。
    pub title: Rect,
    /// 统一外壳几何：页头、关闭按钮与命中区都由它给出。
    pub chrome: Chrome,
    /// 半角字符前进宽度。
    pub advance: f32,
    /// 全角字符前进宽度：CJK 字体的一格是一个 em。
    pub wide: f32,
    /// 行高。
    pub line_h: f32,
    /// 可见行数。
    pub rows: usize,
    /// 可见列数。
    pub cols: usize,
}

/// 页头以下的附加轨道。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extras {
    /// 标签数量：`1` 及以下不铺标签轨道。
    pub tabs: usize,
    /// 查找栏是否展开。
    pub search: bool,
    /// 是否显示行号栏。
    pub gutter: bool,
    /// 是否显示底部状态栏。
    pub status: bool,
    /// 行距档位。
    pub line_spacing: LineSpacing,
}

impl Default for Extras {
    fn default() -> Self {
        Self {
            tabs: 0,
            search: false,
            gutter: false,
            status: true,
            line_spacing: LineSpacing::Standard,
        }
    }
}

pub fn compute(
    width: f32,
    height: f32,
    digits: usize,
    font_size: f32,
    advance: f32,
    extras: Extras,
) -> Layout {
    let status_h = match extras.status {
        true => STATUS_H.min(height),
        false => 0.0,
    };
    let status = Rect::new(0.0, height - status_h, width, status_h);
    // 页头交给统一外壳：关闭按钮的几何与命中区只有一份实现；标题居中
    // 摆放由本组件自己完成，因此不给外壳留右侧占位。
    let chrome = Chrome::compute(
        Rect::new(0.0, 0.0, width, height),
        ChromeSpec {
            title_height: TOOLBAR_H,
            pad: CHROME_PAD,
            title_inset: 0.0,
            close_size: CLOSE_SIZE,
            right_inset: 0.0,
            divider: true,
        },
    );
    let toolbar = chrome.bar;
    let close = chrome.close;
    let btn_y = toolbar.y + (toolbar.h - BTN) * 0.5;
    let open = Rect::new(CHROME_PAD, btn_y, FILE_W, BTN);
    let newtab = Rect::new(open.right() + BTN_GAP, btn_y, BTN, BTN);
    let menu_x = (close.x - BTN_GAP - BTN).max(newtab.right());
    let menu = Rect::new(menu_x, btn_y, BTN, BTN);
    // 标题以窗口中心为轴：两簇按钮宽度不等，取到中心较近的一侧再翻倍，
    // 文字才会真的落在正中而不是两簇之间。
    let centre = width * 0.5;
    let left_bound = newtab.right() + BTN_GAP * 2.0;
    let right_bound = menu.x - BTN_GAP * 2.0;
    let half = (centre - left_bound).min(right_bound - centre).max(0.0);
    let title = Rect::new(centre - half, toolbar.y, half * 2.0, toolbar.h);

    let mut body_y = toolbar.bottom();
    let tabs = (extras.tabs > 1).then(|| {
        let rect = Rect::new(
            0.0,
            body_y,
            width,
            TAB_H.min((status.y - body_y).max(0.0)),
        );
        body_y = rect.bottom();
        rect
    });
    let search = extras.search.then(|| {
        let rect = Rect::new(
            0.0,
            body_y,
            width,
            SEARCH_H.min((status.y - body_y).max(0.0)),
        );
        body_y = rect.bottom();
        rect
    });
    let body_h = (status.y - body_y).max(0.0);

    let advance = advance.max(1.0);
    let wide = font_size.max(advance);
    let line_h = (font_size * extras.line_spacing.factor()).max(1.0);
    let gutter_w = match extras.gutter {
        true => digits.max(1) as f32 * advance + TEXT_PAD + GUTTER_GAP,
        false => 0.0,
    };
    let text_x = gutter_w + TEXT_PAD;

    let gutter = Rect::new(0.0, body_y, gutter_w, body_h);
    let text_area =
        Rect::new(text_x, body_y, (width - text_x - TEXT_PAD).max(0.0), body_h);
    let rows = (body_h / line_h).floor().max(0.0) as usize;
    let cols = (text_area.w / advance).floor().max(0.0) as usize;

    Layout {
        toolbar,
        tabs,
        search,
        gutter,
        text_area,
        status,
        close,
        file: open,
        newtab,
        menu,
        title,
        chrome,
        advance,
        wide,
        line_h,
        rows,
        cols,
    }
}

impl Layout {
    /// 整窗边界。
    pub fn bounds(&self) -> Rect {
        Rect::new(0.0, 0.0, self.toolbar.w, self.status.bottom())
    }
}

/// 命中工具栏关闭按钮（含外扩命中区）。
pub fn close_at(layout: &Layout, x: f32, y: f32) -> bool {
    layout.chrome.hits_close(x, y)
}

/// 命中「文件」按钮。
pub fn file_at(layout: &Layout, x: f32, y: f32) -> bool {
    layout.file.contains(x, y)
}

/// 命中新建标签页按钮。
pub fn newtab_at(layout: &Layout, x: f32, y: f32) -> bool {
    layout.newtab.contains(x, y)
}

/// 命中功能菜单按钮。
pub fn menu_at(layout: &Layout, x: f32, y: f32) -> bool {
    layout.menu.contains(x, y)
}

/// 工具栏空白处是否是拖动把手：在页头内，且不在任何按钮上。
pub fn title_at(layout: &Layout, x: f32, y: f32) -> bool {
    layout.chrome.hits_drag(x, y)
        && !file_at(layout, x, y)
        && !newtab_at(layout, x, y)
        && !menu_at(layout, x, y)
}

/// 标签轨道里每个标签的矩形：宽度均分，夹在最小与最大之间。
pub fn tab_rects(layout: &Layout, count: usize) -> Vec<Rect> {
    let Some(strip) = layout.tabs else {
        return Vec::new();
    };
    let count = count.max(1);
    let gaps = TAB_GAP * (count as f32 - 1.0);
    let available = (strip.w - CHROME_PAD * 2.0 - gaps).max(0.0);
    let width = (available / count as f32).clamp(TAB_MIN, TAB_MAX);
    let h = (strip.h - Spacing::standard().xs).max(0.0);
    let y = strip.y + Spacing::standard().xxs;
    (0..count)
        .map(|index| {
            Rect::new(
                CHROME_PAD + index as f32 * (width + TAB_GAP),
                y,
                width,
                h,
            )
        })
        .collect()
}

/// 命中标签：返回（标签下标，是否落在关闭按钮上）。
pub fn tab_at(
    layout: &Layout,
    count: usize,
    x: f32,
    y: f32,
) -> Option<(usize, bool)> {
    tab_rects(layout, count)
        .into_iter()
        .enumerate()
        .find(|(_, rect)| rect.contains(x, y))
        .map(|(index, rect)| {
            let close = Rect::new(
                rect.right() - TAB_CLOSE_W,
                rect.y,
                TAB_CLOSE_W,
                rect.h,
            );
            (index, close.contains(x, y))
        })
}

/// 查找栏内的控件矩形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SearchSlots {
    pub find: Rect,
    pub replace: Rect,
    pub prev: Rect,
    pub next: Rect,
    pub replace_one: Rect,
    pub replace_all: Rect,
    pub close: Rect,
}

/// 查找栏：`[查找][上一个][下一个]` 与可选的 `[替换][替换][全部替换]`，
/// 末尾固定是关闭按钮。
pub fn search_slots(
    layout: &Layout,
    replace_mode: bool,
) -> Option<SearchSlots> {
    let bar = layout.search?;
    let y = bar.y + (bar.h - BTN) * 0.5;
    let replace_one_w = 72.0;
    let replace_all_w = 96.0;
    let extra = match replace_mode {
        true => replace_one_w + replace_all_w + BTN_GAP * 3.0,
        false => 0.0,
    };
    let fixed = BTN * 3.0 + BTN_GAP * 3.0 + extra;
    let fields = (bar.w - CHROME_PAD * 2.0 - fixed).max(0.0);
    let find_w = match replace_mode {
        true => (fields * 0.55).max(0.0),
        false => fields,
    };
    let replace_w = (fields - find_w).max(0.0);
    let find = Rect::new(CHROME_PAD, y, find_w, BTN);
    let prev = Rect::new(find.right() + BTN_GAP, y, BTN, BTN);
    let next = Rect::new(prev.right() + BTN_GAP, y, BTN, BTN);
    let (replace, replace_one, replace_all, close) = match replace_mode {
        true => {
            let replace = Rect::new(next.right() + BTN_GAP, y, replace_w, BTN);
            let replace_one =
                Rect::new(replace.right() + BTN_GAP, y, replace_one_w, BTN);
            let replace_all =
                Rect::new(replace_one.right() + BTN_GAP, y, replace_all_w, BTN);
            let close = Rect::new(replace_all.right() + BTN_GAP, y, BTN, BTN);
            (replace, replace_one, replace_all, close)
        }
        false => {
            let empty = Rect::new(next.right(), y, 0.0, BTN);
            let close = Rect::new(next.right() + BTN_GAP, y, BTN, BTN);
            (empty, empty, empty, close)
        }
    };
    Some(SearchSlots {
        find,
        replace,
        prev,
        next,
        replace_one,
        replace_all,
        close,
    })
}

/// 菜单动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    NewTab,
    Open,
    Save,
    SaveAs,
    Find,
    Replace,
    Undo,
    Redo,
    About,
    Quit,
}

/// 菜单条目：`gap` 表示其上方有一条分组线。
pub struct Entry {
    pub label: &'static str,
    pub action: Action,
    pub gap: bool,
}

const fn item(label: &'static str, action: Action, gap: bool) -> Entry {
    Entry { label, action, gap }
}

/// 当前展开的是哪一套菜单。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKind {
    File,
    View,
}

/// 「文件」下拉：文档、查找与窗口操作，顺序即绘制与命中的顺序。
pub const FILE_ENTRIES: &[Entry] = &[
    item("新建标签页", Action::NewTab, false),
    item("打开…", Action::Open, false),
    item("保存", Action::Save, false),
    item("另存为…", Action::SaveAs, false),
    item("查找", Action::Find, true),
    item("替换", Action::Replace, false),
    item("撤销", Action::Undo, true),
    item("重做", Action::Redo, false),
    item("关于", Action::About, true),
    item("退出", Action::Quit, false),
];

/// 菜单卡片、每一行与分组线的矩形。
#[derive(Clone, Debug, PartialEq)]
pub struct MenuGeometry {
    pub card: Rect,
    pub rows: Vec<Rect>,
    /// 分组缝里的分隔线，横向铺满卡片内宽。
    pub dividers: Vec<Rect>,
}

/// 「文件」下拉挂在按钮下方，左对齐；窗口太矮时整块上移。
pub fn file_menu(layout: &Layout) -> MenuGeometry {
    let entries = FILE_ENTRIES;
    let gaps = entries.iter().filter(|entry| entry.gap).count() as f32;
    let height =
        MENU_PAD * 2.0 + entries.len() as f32 * MENU_ROW + gaps * MENU_GAP;
    let bounds = layout.bounds();
    let w = MENU_W.min((bounds.w - CHROME_PAD * 2.0).max(160.0));
    let x = layout
        .file
        .x
        .max(CHROME_PAD)
        .min((bounds.right() - w - CHROME_PAD).max(CHROME_PAD));
    let below = layout.toolbar.bottom() + BTN_GAP;
    let y = below.min(
        (bounds.bottom() - height - BTN_GAP * 1.5).max(layout.toolbar.bottom()),
    );
    let card = Rect::new(x, y, w, height);
    let inner_w = (card.w - MENU_PAD * 2.0).max(0.0);
    let mut rows = Vec::with_capacity(entries.len());
    let mut dividers = Vec::with_capacity(gaps as usize);
    let mut cursor = card.y + MENU_PAD;
    for entry in entries {
        if entry.gap {
            dividers.push(Rect::new(
                card.x + MENU_PAD,
                cursor,
                inner_w,
                MENU_GAP,
            ));
            cursor += MENU_GAP;
        }
        rows.push(Rect::new(card.x + MENU_PAD, cursor, inner_w, MENU_ROW));
        cursor += MENU_ROW;
    }
    MenuGeometry {
        card,
        rows,
        dividers,
    }
}

/// 命中「文件」下拉的行。
pub fn file_row_at(layout: &Layout, x: f32, y: f32) -> Option<usize> {
    file_menu(layout)
        .rows
        .iter()
        .position(|rect| rect.contains(x, y))
}

/// 缩进档位：Tab 键插入的空格数。
pub const INDENTS: [usize; 3] = [2, 4, 8];

/// 功能面板里的行：前五行是下拉选择，其余是开关。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewControl {
    Encoding,
    Language,
    Eol,
    LineSpacing,
    Indent,
    Gutter,
    HighlightLine,
    StatusBar,
    ReadOnly,
}

impl ViewControl {
    pub const ALL: [Self; 9] = [
        Self::Encoding,
        Self::Language,
        Self::Eol,
        Self::LineSpacing,
        Self::Indent,
        Self::Gutter,
        Self::HighlightLine,
        Self::StatusBar,
        Self::ReadOnly,
    ];

    /// 在 [`Self::ALL`] 与 `rows` 中的下标。
    pub fn index(self) -> usize {
        match self {
            Self::Encoding => 0,
            Self::Language => 1,
            Self::Eol => 2,
            Self::LineSpacing => 3,
            Self::Indent => 4,
            Self::Gutter => 5,
            Self::HighlightLine => 6,
            Self::StatusBar => 7,
            Self::ReadOnly => 8,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Encoding => "文本编码",
            Self::Language => "文本类型",
            Self::Eol => "换行符",
            Self::LineSpacing => "行距",
            Self::Indent => "缩进宽度",
            Self::Gutter => "行号",
            Self::HighlightLine => "当前行高亮",
            Self::StatusBar => "状态栏",
            Self::ReadOnly => "只读",
        }
    }

    /// 是否带下拉选项；开关行没有选项。
    pub fn is_select(self) -> bool {
        self.option_count() > 0
    }

    pub fn option_count(self) -> usize {
        match self {
            Self::Encoding => Encoding::ALL.len(),
            Self::Language => Language::ALL.len(),
            Self::Eol => LineEnding::ALL.len(),
            Self::LineSpacing => LineSpacing::ALL.len(),
            Self::Indent => INDENTS.len(),
            Self::Gutter
            | Self::HighlightLine
            | Self::StatusBar
            | Self::ReadOnly => 0,
        }
    }

    pub fn option_label(self, index: usize) -> &'static str {
        match self {
            Self::Encoding => Encoding::ALL[index].name(),
            Self::Language => Language::ALL[index].name(),
            Self::Eol => LineEnding::ALL[index].label(),
            Self::LineSpacing => LineSpacing::ALL[index].name(),
            Self::Indent => match INDENTS[index] {
                2 => "2 空格",
                4 => "4 空格",
                _ => "8 空格",
            },
            Self::Gutter
            | Self::HighlightLine
            | Self::StatusBar
            | Self::ReadOnly => "",
        }
    }
}

/// 功能面板的几何：主题标题、主题图标行、字号滑块、下拉行与开关行。
#[derive(Clone, Debug, PartialEq)]
pub struct ViewGeometry {
    pub card: Rect,
    /// 主题图标行上方的标题。
    pub theme_label: Rect,
    pub theme_row: Rect,
    /// 三个主题色块：各自占满三分之一行宽。
    pub theme_swatches: [Rect; 3],
    /// 主题色块的命中格：三等分整行宽度，格内任意位置都算点中。
    pub theme_hits: [Rect; 3],
    pub divider: Rect,
    pub font_row: Rect,
    pub font_label: Rect,
    pub font_value: Rect,
    /// 滑块命中区：轨道两端各留出拇指半径。
    pub slider: Rect,
    /// 字号行与下拉行之间的分隔。
    pub rows_divider: Rect,
    /// 全部控件行，顺序同 [`ViewControl::ALL`]。
    pub rows: Vec<Rect>,
    /// 下拉行与开关行之间的分隔；两侧都有行时才有宽度。
    pub toggles_divider: Rect,
}

/// 功能面板挂在三条杠按钮下方，右对齐。
pub fn view_panel(layout: &Layout) -> ViewGeometry {
    let bounds = layout.bounds();
    let w = VIEW_W.min((bounds.w - CHROME_PAD * 2.0).max(220.0));
    let selects = ViewControl::ALL
        .iter()
        .filter(|control| control.is_select())
        .count();
    let height = MENU_PAD * 2.0
        + THEME_LABEL_ROW
        + THEME_ROW
        + MENU_GAP
        + FONT_ROW
        + MENU_GAP
        + MENU_ROW * ViewControl::ALL.len() as f32
        + MENU_GAP;
    let x = (layout.menu.right() - w)
        .max(CHROME_PAD)
        .min((bounds.right() - w - CHROME_PAD).max(CHROME_PAD));
    let below = layout.toolbar.bottom() + BTN_GAP;
    let y = below.min(
        (bounds.bottom() - height - BTN_GAP * 1.5).max(layout.toolbar.bottom()),
    );
    let card = Rect::new(x, y, w, height);
    let inner_x = card.x + MENU_PAD;
    let inner_w = (card.w - MENU_PAD * 2.0).max(0.0);

    let theme_label =
        Rect::new(inner_x, card.y + MENU_PAD, inner_w, THEME_LABEL_ROW);
    let theme_row =
        Rect::new(inner_x, theme_label.bottom(), inner_w, THEME_ROW);
    let cell_w = (inner_w - THEME_GAP * 2.0).max(0.0) / 3.0;
    let swatch_y = theme_row.y + (THEME_ROW - THEME_SWATCH_H) * 0.5;
    let mut theme_swatches = [Rect::new(0.0, 0.0, 0.0, 0.0); 3];
    let mut theme_hits = [Rect::new(0.0, 0.0, 0.0, 0.0); 3];
    for index in 0..3 {
        let cell_x = theme_row.x + index as f32 * (cell_w + THEME_GAP);
        theme_hits[index] = Rect::new(cell_x, theme_row.y, cell_w, THEME_ROW);
        theme_swatches[index] =
            Rect::new(cell_x, swatch_y, cell_w, THEME_SWATCH_H);
    }

    let divider = Rect::new(inner_x, theme_row.bottom(), inner_w, MENU_GAP);
    let font_row = Rect::new(inner_x, divider.bottom(), inner_w, FONT_ROW);
    let label_w = 64.0;
    let value_w = 36.0;
    let font_label = Rect::new(font_row.x, font_row.y, label_w, font_row.h);
    let font_value =
        Rect::new(font_row.right() - value_w, font_row.y, value_w, font_row.h);
    let track_x = font_label.right() + Spacing::standard().sm;
    let track_right = font_value.x - Spacing::standard().sm;
    let slider = Rect::new(
        track_x,
        font_row.y,
        (track_right - track_x).max(0.0),
        font_row.h,
    );

    let rows_divider = Rect::new(inner_x, font_row.bottom(), inner_w, MENU_GAP);
    let mut rows = Vec::with_capacity(ViewControl::ALL.len());
    let mut toggles_divider = Rect::new(0.0, 0.0, 0.0, 0.0);
    let mut cursor = rows_divider.bottom();
    for (index, _) in ViewControl::ALL.iter().enumerate() {
        if index == selects {
            toggles_divider = Rect::new(inner_x, cursor, inner_w, MENU_GAP);
            cursor += MENU_GAP;
        }
        rows.push(Rect::new(inner_x, cursor, inner_w, MENU_ROW));
        cursor += MENU_ROW;
    }

    ViewGeometry {
        card,
        theme_label,
        theme_row,
        theme_swatches,
        theme_hits,
        divider,
        font_row,
        font_label,
        font_value,
        slider,
        rows_divider,
        rows,
        toggles_divider,
    }
}

/// 下拉选项面板：挂在对应行下方，空间不够时改挂上方。
#[derive(Clone, Debug, PartialEq)]
pub struct OptionGeometry {
    pub card: Rect,
    pub rows: Vec<Rect>,
}

pub fn option_panel(layout: &Layout, control: ViewControl) -> OptionGeometry {
    let panel = view_panel(layout);
    let index = ViewControl::ALL
        .iter()
        .position(|candidate| *candidate == control)
        .unwrap_or(0);
    let anchor = panel.rows[index];
    let height = MENU_PAD * 2.0 + control.option_count() as f32 * OPTION_ROW;
    let bounds = layout.bounds();
    let below = anchor.bottom() + BTN_GAP * 0.5;
    let y = match below + height <= bounds.bottom() - BTN_GAP * 0.5 {
        true => below,
        false => (anchor.y - BTN_GAP * 0.5 - height).max(panel.font_row.y),
    };
    // 选项多到上下都放不下时整体上移，至少让面板留在窗口内。
    let top = bounds.y + BTN_GAP * 0.5;
    let y = y.min(bounds.bottom() - BTN_GAP * 0.5 - height).max(top);
    let card = Rect::new(anchor.x, y, anchor.w, height);
    let mut rows = Vec::with_capacity(control.option_count());
    let mut cursor = card.y + MENU_PAD;
    for _ in 0..control.option_count() {
        rows.push(Rect::new(
            card.x + MENU_PAD,
            cursor,
            (card.w - MENU_PAD * 2.0).max(0.0),
            OPTION_ROW,
        ));
        cursor += OPTION_ROW;
    }
    OptionGeometry { card, rows }
}

/// 另存为对话框内部各块的位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dialog {
    pub card: Rect,
    pub title: Rect,
    pub field: Rect,
    pub hint: Rect,
    pub cancel: Rect,
    pub confirm: Rect,
}

/// 未保存确认框的几何：标题、正文与取消 / 放弃 / 保存三枚按钮。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Confirm {
    pub card: Rect,
    pub title: Rect,
    pub body: Rect,
    pub cancel: Rect,
    pub discard: Rect,
    pub save: Rect,
}

/// 居中对话框；窗口太小时按窗口收缩，保证整块可见。
pub fn dialog(width: f32, height: f32) -> Dialog {
    let w = DIALOG_W.min((width - CHROME_PAD * 4.0).max(240.0));
    let h = DIALOG_H.min((height - CHROME_PAD * 2.0).max(120.0));
    let card = Rect::new(
        ((width - w) * 0.5).max(0.0),
        ((height - h) * 0.5).max(0.0),
        w,
        h,
    );
    let inner_w = (w - CHROME_PAD * 2.0).max(0.0);
    let title =
        Rect::new(card.x + CHROME_PAD, card.y + CHROME_PAD, inner_w, 24.0);
    let field =
        Rect::new(card.x + CHROME_PAD, title.bottom() + BTN_GAP, inner_w, 40.0);
    let hint = Rect::new(
        card.x + CHROME_PAD,
        field.bottom() + Spacing::standard().xxs,
        inner_w,
        18.0,
    );
    let confirm = Rect::new(
        card.right() - CHROME_PAD - DIALOG_BTN_W,
        card.bottom() - CHROME_PAD - DIALOG_BTN_H,
        DIALOG_BTN_W,
        DIALOG_BTN_H,
    );
    let cancel = Rect::new(
        confirm.x - BTN_GAP * 2.0 - DIALOG_BTN_W,
        confirm.y,
        DIALOG_BTN_W,
        DIALOG_BTN_H,
    );
    Dialog {
        card,
        title,
        field,
        hint,
        cancel,
        confirm,
    }
}

/// 关闭前的未保存确认框：按钮贴右下角，取消在最左。
pub fn confirm_dialog(width: f32, height: f32) -> Confirm {
    let w = CONFIRM_W.min((width - CHROME_PAD * 4.0).max(240.0));
    let h = CONFIRM_H.min((height - CHROME_PAD * 2.0).max(120.0));
    let card = Rect::new(
        ((width - w) * 0.5).max(0.0),
        ((height - h) * 0.5).max(0.0),
        w,
        h,
    );
    let inner_w = (w - CHROME_PAD * 2.0).max(0.0);
    let title =
        Rect::new(card.x + CHROME_PAD, card.y + CHROME_PAD, inner_w, 24.0);
    let body =
        Rect::new(card.x + CHROME_PAD, title.bottom() + BTN_GAP, inner_w, 20.0);
    let save = Rect::new(
        card.right() - CHROME_PAD - DIALOG_BTN_W,
        card.bottom() - CHROME_PAD - DIALOG_BTN_H,
        DIALOG_BTN_W,
        DIALOG_BTN_H,
    );
    let discard = Rect::new(
        save.x - BTN_GAP * 2.0 - DIALOG_BTN_W,
        save.y,
        DIALOG_BTN_W,
        DIALOG_BTN_H,
    );
    let cancel = Rect::new(
        discard.x - BTN_GAP * 2.0 - DIALOG_BTN_W,
        save.y,
        DIALOG_BTN_W,
        DIALOG_BTN_H,
    );
    Confirm {
        card,
        title,
        body,
        cancel,
        discard,
        save,
    }
}

/// 视口内第 `row` 行的矩形（`row` 从 0 起，不含滚动偏移）。
pub fn line_rect(layout: &Layout, row: usize) -> Rect {
    Rect::new(
        layout.text_area.x,
        layout.text_area.y + row as f32 * layout.line_h,
        layout.text_area.w,
        layout.line_h,
    )
}

/// 全角字符判定：CJK、谚文、全角符号与常见表情。
fn is_wide(ch: char) -> bool {
    matches!(
        ch as u32,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1B000..=0x1B2FF
            | 0x1F300..=0x1F5FF
            | 0x1F600..=0x1F64F
            | 0x1F900..=0x1F9FF
            | 0x20000..=0x3FFFD
    )
}

/// 单字符的前进宽度。
pub fn char_advance(layout: &Layout, ch: char) -> f32 {
    match is_wide(ch) {
        true => layout.wide,
        false => layout.advance,
    }
}

/// 行首数到第 `col` 个字符为止的前进宽度。
///
/// 全角字宽约是半角的一点七倍，按固定格数换算会让光标落在汉字中间，
/// 绘制、选区、点击与光标都统一走这里。
pub fn cols_advance(layout: &Layout, text: &str, col: usize) -> f32 {
    text.chars()
        .take(col)
        .map(|ch| char_advance(layout, ch))
        .sum()
}

/// 字符串自身的前进宽度。
pub fn str_advance(layout: &Layout, text: &str) -> f32 {
    text.chars().map(|ch| char_advance(layout, ch)).sum()
}

/// 像素横坐标换算成该行最近的字符边界。
fn col_at(layout: &Layout, text: &str, x: f32) -> usize {
    let mut pen = layout.text_area.x;
    for (index, ch) in text.chars().enumerate() {
        let next = pen + char_advance(layout, ch);
        if x < (pen + next) * 0.5 {
            return index;
        }
        pen = next;
    }
    text.chars().count()
}

/// 光标像素位置：字符左边沿、行顶边沿。
pub fn cursor_pixel(layout: &Layout, buffer: &Buffer) -> (f32, f32) {
    let row = buffer.cursor.line.saturating_sub(buffer.scroll_line);
    let x = layout.text_area.x
        + cols_advance(
            layout,
            buffer.line(buffer.cursor.line),
            buffer.cursor.col,
        );
    let y = layout.text_area.y + row as f32 * layout.line_h;
    (x, y)
}

/// 点击位置换算成缓冲坐标。落在正文外时夹到最近的行与列。
pub fn pos_at(layout: &Layout, buffer: &Buffer, x: f32, y: f32) -> Pos {
    if layout.line_h <= 0.0 {
        return Pos::new(0, 0);
    }
    let row = ((y - layout.text_area.y) / layout.line_h).floor();
    let row = row.max(0.0) as usize;
    let line =
        (buffer.scroll_line + row).min(buffer.line_count().saturating_sub(1));
    let col = col_at(layout, buffer.line(line), x);
    Pos::new(line, col.min(buffer.line_len(line)))
}

/// 行号栏位数：按总行数的十进制长度，至少 3 位，避免行数增长时左右跳动。
pub fn gutter_digits(buffer: &Buffer) -> usize {
    buffer.line_count().to_string().len().max(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(rows: usize) -> Layout {
        let line_h = 14.0 * LINE_HEIGHT;
        let body_h = rows as f32 * line_h + 0.5;
        compute(
            900.0,
            TOOLBAR_H + body_h + STATUS_H,
            3,
            14.0,
            8.0,
            Extras {
                gutter: true,
                ..Extras::default()
            },
        )
    }

    #[test]
    fn regions_stack_without_overlap() {
        let layout = layout(10);
        assert_eq!(layout.toolbar.y, 0.0);
        assert_eq!(layout.gutter.y, TOOLBAR_H);
        assert_eq!(layout.gutter.bottom(), layout.status.y);
        assert!(layout.text_area.x > layout.gutter.right());
    }

    #[test]
    fn toolbar_buttons_sit_in_their_corners() {
        let layout = layout(10);
        assert_eq!(layout.file.x, CHROME_PAD);
        assert!(layout.file.right() < layout.newtab.x);
        assert!(layout.menu.right() < layout.close.x);
        assert!(layout.newtab.right() < layout.title.x);
        assert!(layout.title.right() < layout.menu.x);
    }

    #[test]
    fn title_is_centred_between_the_two_clusters() {
        let layout = layout(10);
        let centre = layout.title.center_x();
        assert!((centre - layout.toolbar.w * 0.5).abs() < 40.0);
    }

    #[test]
    fn toolbar_is_the_drag_handle() {
        let layout = layout(10);
        // 工具栏空白处可以拖动窗口。
        assert!(title_at(
            &layout,
            layout.title.center_x(),
            layout.toolbar.center_y()
        ));
        // 按钮上不能拖动，否则点按钮会变成拖窗口。
        for rect in [layout.file, layout.newtab, layout.menu, layout.close] {
            assert!(!title_at(&layout, rect.center_x(), rect.center_y()));
        }
        // 正文不是拖动区。
        assert!(!title_at(
            &layout,
            layout.text_area.center_x(),
            layout.text_area.center_y()
        ));
    }

    #[test]
    fn tab_strip_only_exists_with_two_tabs() {
        let single = compute(
            900.0,
            600.0,
            3,
            14.0,
            8.0,
            Extras {
                tabs: 1,
                gutter: true,
                ..Extras::default()
            },
        );
        assert!(single.tabs.is_none());
        assert_eq!(single.text_area.y, TOOLBAR_H);
        let multi = compute(
            900.0,
            600.0,
            3,
            14.0,
            8.0,
            Extras {
                tabs: 2,
                gutter: true,
                ..Extras::default()
            },
        );
        assert!(multi.tabs.is_some());
        assert_eq!(multi.text_area.y, TOOLBAR_H + TAB_H);
    }

    #[test]
    fn tabs_split_the_strip_and_close_sits_at_the_right_edge() {
        let layout = compute(
            900.0,
            600.0,
            3,
            14.0,
            8.0,
            Extras {
                tabs: 2,
                gutter: true,
                ..Extras::default()
            },
        );
        let rects = tab_rects(&layout, 2);
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[0].x, CHROME_PAD);
        assert!(rects[0].right() < rects[1].x);
        let hit =
            tab_at(&layout, 2, rects[1].right() - 4.0, rects[1].center_y());
        assert_eq!(hit, Some((1, true)));
        let hit = tab_at(&layout, 2, rects[1].x + 10.0, rects[1].center_y());
        assert_eq!(hit, Some((1, false)));
    }

    #[test]
    fn search_bar_sits_below_the_header() {
        let layout = compute(
            900.0,
            600.0,
            3,
            14.0,
            8.0,
            Extras {
                search: true,
                gutter: true,
                ..Extras::default()
            },
        );
        let bar = layout.search.expect("查找栏应展开");
        assert_eq!(bar.y, TOOLBAR_H);
        assert_eq!(layout.text_area.y, TOOLBAR_H + SEARCH_H);
        let slots = search_slots(&layout, false).expect("查找栏槽位");
        assert!(slots.find.right() <= slots.prev.x);
        assert!(slots.close.right() <= bar.right() - CHROME_PAD + 0.01);
    }

    #[test]
    fn rows_and_cols_follow_font_metrics() {
        let layout = layout(10);
        assert_eq!(layout.rows, 10);
        assert!(layout.cols > 50);
    }

    #[test]
    fn cursor_pixel_matches_click_round_trip() {
        let layout = layout(10);
        let mut buffer = Buffer::from_text("abc\ndef");
        buffer.set_cursor(Pos::new(1, 2), false);
        let (x, y) = cursor_pixel(&layout, &buffer);
        let pos = pos_at(&layout, &buffer, x + 1.0, y + layout.line_h * 0.5);
        assert_eq!(pos, Pos::new(1, 2));
    }

    #[test]
    fn wide_chars_advance_the_caret_by_a_full_cell() {
        let layout = layout(10);
        let mut buffer = Buffer::from_text("中文\nab");
        buffer.set_cursor(Pos::new(0, 2), false);
        let (x, _) = cursor_pixel(&layout, &buffer);
        assert!(
            (x - (layout.text_area.x + layout.wide * 2.0)).abs() < 0.01,
            "两个汉字之后的光标必须落在第二个字的右边沿"
        );
        buffer.set_cursor(Pos::new(1, 2), false);
        let (x, _) = cursor_pixel(&layout, &buffer);
        assert!((x - (layout.text_area.x + layout.advance * 2.0)).abs() < 0.01);
    }

    #[test]
    fn click_on_a_wide_char_lands_on_the_nearest_boundary() {
        let layout = layout(10);
        let buffer = Buffer::from_text("中文");
        let y = layout.text_area.y + layout.line_h * 0.5;
        let x = layout.text_area.x + layout.wide * 1.2;
        let pos = pos_at(&layout, &buffer, x, y);
        assert_eq!(pos.col, 1, "落在第一个字右半边时插到它后面");
        let x = layout.text_area.x + layout.wide * 0.4;
        let pos = pos_at(&layout, &buffer, x, y);
        assert_eq!(pos.col, 0, "落在左半边时插在它前面");
    }

    #[test]
    fn click_past_end_clamps_to_last_line() {
        let layout = layout(10);
        let buffer = Buffer::from_text("a\nb");
        let pos = pos_at(&layout, &buffer, 5000.0, 5000.0);
        assert_eq!(pos.line, 1);
        assert_eq!(pos.col, 1);
    }

    #[test]
    fn gutter_grows_with_line_count() {
        let small = Buffer::from_text("a");
        assert_eq!(gutter_digits(&small), 3);
        let mut big = Buffer::from_text("a");
        big.lines = (0..12345).map(|n| n.to_string()).collect();
        assert_eq!(gutter_digits(&big), 5);
    }

    #[test]
    fn hidden_gutter_puts_text_at_the_left_pad() {
        let layout = compute(900.0, 600.0, 3, 14.0, 8.0, Extras::default());
        assert_eq!(layout.gutter.w, 0.0);
        assert_eq!(layout.text_area.x, TEXT_PAD);
    }

    #[test]
    fn file_menu_hangs_under_its_button() {
        let layout = layout(40);
        let file = file_menu(&layout);
        assert_eq!(file.card.x, layout.file.x);
        assert_eq!(file.card.y, layout.toolbar.bottom() + BTN_GAP);
        assert_eq!(file.rows.len(), FILE_ENTRIES.len());
        assert_eq!(
            file.dividers.len(),
            FILE_ENTRIES.iter().filter(|entry| entry.gap).count()
        );
        let row = file.rows[3];
        assert_eq!(
            file_row_at(&layout, row.center_x(), row.center_y()),
            Some(3)
        );
    }

    #[test]
    fn view_panel_lays_out_icons_slider_and_rows() {
        let layout = layout(40);
        let view = view_panel(&layout);
        assert_eq!(view.card.right(), layout.menu.right());
        assert_eq!(view.theme_label.y, view.card.y + MENU_PAD);
        assert_eq!(view.theme_label.bottom(), view.theme_row.y);
        assert_eq!(view.theme_hits[0].x, view.card.x + MENU_PAD);
        assert_eq!(view.theme_hits[2].right(), view.card.right() - MENU_PAD);
        assert!(view.theme_hits[0].right() <= view.theme_hits[1].x);
        assert!(view.theme_swatches[0].right() < view.theme_swatches[1].x);
        assert!(view.theme_swatches[1].right() < view.theme_swatches[2].x);
        for index in 0..3 {
            assert_eq!(view.theme_swatches[index].w, view.theme_hits[index].w);
            assert_eq!(view.theme_swatches[index].h, THEME_SWATCH_H);
            assert_eq!(
                view.theme_swatches[index].center_y(),
                view.theme_row.center_y()
            );
            assert!(view.theme_hits[index].contains(
                view.theme_swatches[index].center_x(),
                view.theme_swatches[index].center_y()
            ));
        }
        assert!(view.theme_row.bottom() <= view.divider.y);
        assert!(view.divider.bottom() <= view.font_row.y);
        assert!(view.font_row.bottom() <= view.rows_divider.y);
        assert!(view.rows_divider.bottom() <= view.rows[0].y);
        assert!(view.slider.x >= view.font_label.right());
        assert!(view.slider.right() <= view.font_value.x);
        let last = view.rows.last().copied().unwrap();
        assert!(last.bottom() <= view.card.bottom() + 0.01);
        assert!(
            view.toggles_divider.bottom()
                <= view.rows[ViewControl::Gutter.index()].y
        );
    }

    #[test]
    fn option_panel_stacks_under_its_row() {
        let layout = layout(40);
        let view = view_panel(&layout);
        for control in ViewControl::ALL {
            let options = option_panel(&layout, control);
            assert_eq!(options.rows.len(), control.option_count());
            assert!(options.card.y >= view.card.y);
            assert!(options.card.bottom() <= layout.bounds().bottom() + 0.01);
        }
    }
}
