//! 布局计算：把窗口尺寸翻译成工具栏、侧栏、内容区与状态栏的矩形。
//!
//! 布局与命中测试共用同一份计算，因此「看到的行」和「点到的行」永远不会错位。
//! 这里全部是纯函数，给定宽高就能断言，不需要建窗口。

use std::path::{Path, PathBuf};

use yl_ui::{chrome, widget, Rect, Spacing};

/// 工具栏高度：与其他组件共用同一档工具栏高度。
pub const TOOLBAR_H: f32 = Spacing::standard().toolbar();
/// 工具栏左侧「图标 + 标题」占用的宽度：导航按钮从它右侧开始排。
pub const TITLE_SLOT: f32 = 108.0;
/// 侧栏宽度。
pub const SIDEBAR_W: f32 = 200.0;
/// 状态栏高度。
pub const STATUS_H: f32 = Spacing::standard().lg;
/// 列表行高。
pub const ROW_H: f32 = 42.0;
/// 列表行里图标边长与左内边距；列头「名称」与行内文件名按这一档对齐。
pub const ROW_ICON: f32 = 22.0;
pub const ROW_PAD: f32 = 12.0;
/// 列头高度：名称 / 大小 / 修改时间三列的表头。
pub const HEADER_H: f32 = 30.0;
/// 大小与修改时间两列的宽度。
pub const COL_SIZE_W: f32 = 92.0;
pub const COL_TIME_W: f32 = 96.0;
/// 网格单元格尺寸。
pub const CELL_W: f32 = 120.0;
pub const CELL_H: f32 = 116.0;
/// 侧栏分组标题高度。
pub const PLACE_HEADER_H: f32 = 32.0;
/// 通用内边距。
pub const PAD: f32 = Spacing::standard().sm;
/// 页头内边距：全桌面统一取 `md`，标题与关闭按钮到窗边的距离一致。
pub const CHROME_PAD: f32 = Spacing::standard().pad();
/// 元素间距：工具按钮之间用最紧的一档。
pub const GAP: f32 = Spacing::standard().xs;
/// 关闭按钮边长：取全桌面共用的那一档。
pub const CLOSE_SIZE: f32 = yl_ui::chrome::CLOSE_SIZE;
/// 确认框卡片尺寸与按钮尺寸。
pub const DIALOG_W: f32 = 420.0;
pub const DIALOG_H: f32 = 176.0;
pub const DIALOG_BTN_W: f32 = 76.0;
pub const DIALOG_BTN_H: f32 = 34.0;
pub const MENU_W: f32 = 196.0;
pub const MENU_ITEM_H: f32 = 34.0;
pub const MENU_PAD: f32 = 6.0;
/// 标签栏高度：压在内容区顶部，一个打开的目录一个标签。
pub const TABS_H: f32 = 40.0;
/// 标签的最小 / 最大宽度，以及标签内部左右留白。
pub const TAB_MIN_W: f32 = 96.0;
pub const TAB_MAX_W: f32 = 220.0;
pub const TAB_PAD: f32 = 12.0;
/// 标签与标签栏上下边缘的距离：标签是栏里的一张纸片，不贴边。
pub const TAB_INSET_Y: f32 = 4.0;
/// 标签里关闭按钮的边长，以及它与文字之间的距离。
pub const TAB_CLOSE: f32 = 16.0;
pub const TAB_CLOSE_GAP: f32 = 6.0;
/// 面包屑一段的高度、段内左右留白与段间留白（段间留白里放分隔箭头）。
pub const CRUMB_H: f32 = 26.0;
pub const CRUMB_PAD: f32 = 9.0;
pub const CRUMB_GAP: f32 = 14.0;
/// 搜索框里路径文字左侧的起点：让出放大镜图标的位置。
pub const PATH_INSET: f32 = 38.0;
/// 搜索框高度：与确认框输入行同一档。
///
/// 圆角是全桌面共用的那一档，框越矮曲率看起来越圆：36 高的框会比 40 高的
/// 输入行明显「圆一圈」。取输入行的高度之后，搜索框与其它文本框的拐角
/// 在视觉上才完全重合。
pub const SEARCH_H: f32 = 40.0;
/// 搜索框右端选项按钮的边长，以及它与框边的距离。
///
/// 按钮放在框里而不是框外：它属于搜索框的一部分，与路径文字共享同一条底，
/// 工具栏右侧也就不必再多挤一个独立按钮。
pub const SEARCH_MENU: f32 = CLOSE_SIZE;
pub const SEARCH_MENU_INSET: f32 = 4.0;

/// 一屏的矩形切分。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub toolbar: Rect,
    /// 新建标签页、返回、前进三个工具按钮。
    pub new_tab: Rect,
    pub back: Rect,
    pub forward: Rect,
    /// 右上角关闭按钮。
    pub close: Rect,
    /// 搜索框：没在输入时这里显示当前路径的面包屑。
    pub search: Rect,
    /// 搜索框右端的选项按钮（竖排三点）：显示扩展名、隐藏文件与新建等动作。
    pub search_menu: Rect,
    /// 排序菜单按钮：托盘式的下折箭头，点开是排序与图标大小的一组选项。
    pub sort_menu: Rect,
    /// 视图切换的分段控件：列表 / 网格各一格。
    pub view_toggle: Rect,
    /// 内容区顶部的标签栏：每个打开的目录一个标签。
    pub tabs: Rect,
    /// 侧栏；侧栏关闭时宽高为 0。
    pub sidebar: Rect,
    /// 条目区。
    pub content: Rect,
    /// 列表列头；网格视图不绘制，但矩形始终算好。
    pub header: Rect,
    pub status: Rect,
    /// 确认框的几何；没有确认框时不绘制，但矩形始终算好备用。
    pub dialog: Dialog,
}

/// 右键菜单的几何：卡片 + 每一项的矩形。
///
/// 菜单从指针落点展开，靠近窗口右/下边缘时向内收，保证整块始终可见。
#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub card: Rect,
    pub items: Vec<Rect>,
}

/// 在锚点处摆一个 `count` 项的菜单。
pub fn menu(width: f32, height: f32, anchor: (f32, f32), count: usize) -> Menu {
    let h = MENU_PAD * 2.0 + MENU_ITEM_H * count as f32;
    let x = anchor.0.min((width - MENU_W - PAD).max(PAD)).max(PAD);
    let y = if anchor.1 + h <= height - PAD {
        anchor.1
    } else {
        (anchor.1 - h).max(PAD)
    };
    let card = Rect::new(x, y, MENU_W, h);
    let mut items = Vec::with_capacity(count);
    for index in 0..count {
        items.push(Rect::new(
            card.x + MENU_PAD,
            card.y + MENU_PAD + index as f32 * MENU_ITEM_H,
            (MENU_W - MENU_PAD * 2.0).max(0.0),
            MENU_ITEM_H,
        ));
    }
    Menu { card, items }
}

/// 命中菜单里的第几项。
pub fn menu_at(menu: &Menu, x: f32, y: f32) -> Option<usize> {
    menu.items.iter().position(|rect| rect.contains(x, y))
}

/// 排序菜单的宽度：比右键菜单略宽，容得下「图标大小」与加减按钮同一行。
pub const SORT_MENU_W: f32 = 208.0;
/// 顶部「图标大小」一行的高度。
pub const SORT_HEADER_H: f32 = 40.0;
/// 分割线占用的高度：线画在这一段的中间。
pub const SORT_RULE_H: f32 = 10.0;
/// 排序菜单每一项的高度。
pub const SORT_ITEM_H: f32 = 34.0;
/// 图标大小加减按钮的边长。
pub const SORT_STEP: f32 = 24.0;
/// 排序方式有几档：A-Z、Z-A、最后修改、最早修改、大小、类型。
pub const SORT_SORTS: usize = 6;
/// 排序菜单总项数：只剩六档排序，显示隐藏文件已经挪进搜索框的选项里。
pub const SORT_MENU_ITEMS: usize = SORT_SORTS;

/// 排序菜单的几何：卡片、顶部图标大小一行、一条分割线与各项。
///
/// 与右键菜单不同，排序菜单从工具栏按钮往下展开，位置由按钮决定；
/// 靠近窗口下边缘时向上翻，保证整块始终可见。
#[derive(Clone, Debug, PartialEq)]
pub struct SortMenu {
    pub card: Rect,
    /// 「图标大小」一行。
    pub header: Rect,
    /// 图标变小 / 变大的两个小按钮。
    pub smaller: Rect,
    pub larger: Rect,
    /// 一条分割线：图标大小与排序方式之间。
    pub rules: [Rect; 1],
    /// 六档排序方式。
    pub items: Vec<Rect>,
}

/// 在 `anchor` 下方摆一个 `sorts` 档排序的菜单。
pub fn sort_menu(
    width: f32,
    height: f32,
    anchor: Rect,
    sorts: usize,
) -> SortMenu {
    let rows = sorts;
    let h = MENU_PAD * 2.0
        + SORT_HEADER_H
        + SORT_RULE_H
        + SORT_ITEM_H * rows as f32;
    let x = (anchor.right() - SORT_MENU_W)
        .min((width - SORT_MENU_W - PAD).max(PAD))
        .max(PAD);
    let y = if anchor.bottom() + GAP + h <= height - PAD {
        anchor.bottom() + GAP
    } else {
        (anchor.y - GAP - h).max(PAD)
    };
    let card = Rect::new(x, y, SORT_MENU_W, h);
    let inner_x = card.x + MENU_PAD;
    let inner_w = (SORT_MENU_W - MENU_PAD * 2.0).max(0.0);
    let header = Rect::new(inner_x, card.y + MENU_PAD, inner_w, SORT_HEADER_H);
    // 加减按钮靠右并排，先减后加。
    let larger = Rect::new(
        header.right() - SORT_STEP,
        header.center_y() - SORT_STEP * 0.5,
        SORT_STEP,
        SORT_STEP,
    );
    let smaller =
        Rect::new(larger.x - GAP - SORT_STEP, larger.y, SORT_STEP, SORT_STEP);
    let mut cursor = header.bottom();
    let rule_top = Rect::new(inner_x, cursor, inner_w, SORT_RULE_H);
    cursor += SORT_RULE_H;
    let mut items = Vec::with_capacity(rows);
    for index in 0..sorts {
        items.push(Rect::new(
            inner_x,
            cursor + index as f32 * SORT_ITEM_H,
            inner_w,
            SORT_ITEM_H,
        ));
    }
    SortMenu {
        card,
        header,
        smaller,
        larger,
        rules: [rule_top],
        items,
    }
}

/// 排序菜单的命中结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortHit {
    /// 图标变小。
    Smaller,
    /// 图标变大。
    Larger,
    /// 第 `index` 项排序方式，与 [`SORT_SORTS`] 同序。
    Item(usize),
}

/// 命中排序菜单里的哪一块。
pub fn sort_menu_at(menu: &SortMenu, x: f32, y: f32) -> Option<SortHit> {
    if menu.smaller.contains(x, y) {
        return Some(SortHit::Smaller);
    }
    if menu.larger.contains(x, y) {
        return Some(SortHit::Larger);
    }
    menu.items
        .iter()
        .position(|rect| rect.contains(x, y))
        .map(SortHit::Item)
}

/// 确认框内部各块的位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dialog {
    pub card: Rect,
    pub title: Rect,
    pub field: Rect,
    pub hint: Rect,
    pub cancel: Rect,
    pub confirm: Rect,
}

/// 居中确认框；窗口太小时按窗口收缩，保证整块可见。
pub fn dialog(width: f32, height: f32) -> Dialog {
    let w = DIALOG_W.min((width - PAD * 4.0).max(240.0));
    let h = DIALOG_H.min((height - PAD * 2.0).max(120.0));
    let card = Rect::new(
        ((width - w) * 0.5).max(0.0),
        ((height - h) * 0.5).max(0.0),
        w,
        h,
    );
    let inner_w = (w - 40.0).max(0.0);
    let title = Rect::new(card.x + 20.0, card.y + 16.0, inner_w, 24.0);
    let field = Rect::new(card.x + 20.0, title.bottom() + 10.0, inner_w, 40.0);
    let hint = Rect::new(card.x + 20.0, field.bottom() + 6.0, inner_w, 18.0);
    let confirm = Rect::new(
        card.right() - 20.0 - DIALOG_BTN_W,
        card.bottom() - 16.0 - DIALOG_BTN_H,
        DIALOG_BTN_W,
        DIALOG_BTN_H,
    );
    let cancel = Rect::new(
        confirm.x - GAP * 2.0 - DIALOG_BTN_W,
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

pub fn compute(width: f32, height: f32, sidebar: bool) -> Layout {
    let toolbar = Rect::new(0.0, 0.0, width, TOOLBAR_H);
    let status_h = STATUS_H.min(height);
    let status = Rect::new(0.0, height - status_h, width, status_h);
    // 侧栏贴着工具栏底边，一路落到状态栏上沿：标题栏之下没有横条隔断。
    let body_y = TOOLBAR_H;
    let body_h = (status.y - body_y).max(0.0);
    let body = Rect::new(0.0, body_y, width, body_h);

    let (sidebar_rect, content) = if sidebar && width > SIDEBAR_W + 320.0 {
        let (side, rest) = body.split_left(SIDEBAR_W);
        (side, rest)
    } else {
        (Rect::new(0.0, body_y, 0.0, 0.0), body)
    };
    // 标签栏只属于右边这一列：压在内容区顶部，把条目区往下推一行。
    let tabs_h = TABS_H.min(content.h);
    let tabs = Rect::new(content.x, content.y, content.w, tabs_h);
    let content = Rect::new(
        content.x,
        content.y + tabs_h,
        content.w,
        (content.h - tabs_h).max(0.0),
    );
    // 列头压在条目区顶部，行从这里往下排。
    let header = Rect::new(
        content.x + PAD,
        content.y + PAD,
        (content.w - PAD * 2.0).max(0.0),
        HEADER_H,
    );

    // 工具栏里的按钮一律取关闭键那一档边长：同一行图标的光学大小才一致。
    let button = CLOSE_SIZE;
    let cy = TOOLBAR_H * 0.5;
    // 左侧先让出「图标 + 标题」的位置，导航按钮紧接其后。
    let nav_x = CHROME_PAD + TITLE_SLOT;
    let new_tab = Rect::new(nav_x, cy - button * 0.5, button, button);
    let back = Rect::new(new_tab.right() + GAP, new_tab.y, button, button);
    let forward = Rect::new(back.right() + GAP, back.y, button, button);
    // 导航按钮与搜索框之间只留一档细缝：两个导航键靠近搜索框成一组。
    let search_x = forward.right() + GAP;
    let close = Rect::new(
        (width - CHROME_PAD - CLOSE_SIZE).max(0.0),
        (cy - CLOSE_SIZE * 0.5).max(0.0),
        CLOSE_SIZE,
        CLOSE_SIZE,
    );
    // 关闭键左侧依次是视图切换与排序菜单按钮，搜索框吃掉剩下的宽度。
    let toggle_w = button * 2.0;
    let view_toggle = Rect::new(
        close.x - GAP - toggle_w,
        cy - button * 0.5,
        toggle_w,
        button,
    );
    let sort_menu =
        Rect::new(view_toggle.x - GAP - button, view_toggle.y, button, button);
    let search_w = (sort_menu.x - GAP * 2.0 - search_x).max(60.0);
    let search = Rect::new(search_x, cy - SEARCH_H * 0.5, search_w, SEARCH_H);
    // 选项按钮贴在搜索框右端的内侧：与框边留一档细缝，比框矮一圈，
    // 这样它是「框里的按钮」，不会把搜索框的轮廓撑开。
    let search_menu = Rect::new(
        search.right() - SEARCH_MENU_INSET - SEARCH_MENU,
        search.center_y() - SEARCH_MENU * 0.5,
        SEARCH_MENU,
        SEARCH_MENU,
    );
    Layout {
        toolbar,
        new_tab,
        back,
        forward,
        close,
        search,
        sort_menu,
        search_menu,
        view_toggle,
        tabs,
        sidebar: sidebar_rect,
        content,
        header,
        status,
        dialog: dialog(width, height),
    }
}

/// 视图切换控件里第 `index` 段的矩形，绘制与命中测试共用。
pub fn view_segment(layout: &Layout, index: usize) -> Rect {
    widget::segment_rect(
        layout.view_toggle.shrink(widget::SEGMENT_PAD),
        index,
        2,
    )
}

/// 面包屑的一段：显示名、跳转目标与矩形。
///
/// `path` 为 `None` 表示这一段是省略号占位，只占位置不响应点击。
#[derive(Clone, Debug, PartialEq)]
pub struct Crumb {
    pub label: String,
    pub path: Option<PathBuf>,
    pub rect: Rect,
}

/// 面包屑可用的区域：搜索框里让开放大镜之后的那一段。
pub fn crumb_area(layout: &Layout) -> Rect {
    let rect = layout.search;
    // 右端止于选项按钮左侧：按钮压在框内右端，面包屑不能钻到它底下。
    let right = layout.search_menu.x - GAP;
    Rect::new(
        rect.x + PATH_INSET,
        rect.center_y() - CRUMB_H * 0.5,
        (right - rect.x - PATH_INSET).max(0.0),
        CRUMB_H,
    )
}

/// 路径拆成「显示名 + 跳转目标」的段，从根开始。
///
/// 目录一律是绝对路径，因此每一段的跳转目标就是累积到此处的路径前缀。
fn crumb_segments(dir: &Path) -> Vec<(String, PathBuf)> {
    use std::path::Component;
    let mut segments: Vec<(String, PathBuf)> = Vec::new();
    let mut acc = PathBuf::new();
    for component in dir.components() {
        match component {
            Component::RootDir => {
                acc.push("/");
                segments.push((String::from("/"), acc.clone()));
            }
            Component::Normal(name) => {
                acc.push(name);
                segments
                    .push((name.to_string_lossy().into_owned(), acc.clone()));
            }
            _ => {}
        }
    }
    segments
}

/// 排布面包屑：每段宽度按实测文字宽度加左右留白，放不下时从第二段开始丢，
/// 用一段省略号顶替，根与最后几级始终保留。
pub fn crumbs(
    layout: &Layout,
    dir: &Path,
    mut measure: impl FnMut(&str) -> f32,
) -> Vec<Crumb> {
    let segments = crumb_segments(dir);
    if segments.is_empty() {
        return Vec::new();
    }
    let area = crumb_area(layout);
    let widths: Vec<f32> = segments
        .iter()
        .map(|(label, _)| measure(label) + CRUMB_PAD * 2.0)
        .collect();
    let ellipsis_w = measure("…") + CRUMB_PAD * 2.0;
    let total = |widths: &[f32]| {
        widths.iter().sum::<f32>()
            + CRUMB_GAP * widths.len().saturating_sub(1) as f32
    };
    // 从第二段开始丢：根是位置感最强的锚点，最后几级是当前所在，
    // 中间那些层级点一次就能从尾部重新进入，丢掉的代价最小。
    let mut dropped = 0usize;
    while dropped + 2 < segments.len() {
        let mut widths_now = vec![widths[0]];
        if dropped > 0 {
            widths_now.push(ellipsis_w);
        }
        widths_now.extend_from_slice(&widths[1 + dropped..]);
        if total(&widths_now) <= area.w {
            break;
        }
        dropped += 1;
    }

    let mut slots: Vec<(Option<usize>, f32)> = vec![(Some(0), widths[0])];
    if dropped > 0 {
        slots.push((None, ellipsis_w));
    }
    slots.extend(
        widths
            .iter()
            .enumerate()
            .skip(1 + dropped)
            .map(|(index, width)| (Some(index), *width)),
    );

    // 窄窗口里连「根 + 省略号 + 尾」都放不下时按比例压缩：每一段分到的
    // 宽度都会小于文字宽度，绘制层于是把文字截断，面包屑永远不溢出。
    // 段间留白一起压缩，否则光是留白就能撑破容器。
    let natural: Vec<f32> = slots.iter().map(|(_, width)| *width).collect();
    let natural_total =
        total(&natural) + CRUMB_GAP * slots.len().saturating_sub(1) as f32;
    let mut gap = CRUMB_GAP;
    if natural_total > area.w && natural_total > 0.0 {
        let scale = area.w / natural_total;
        for slot in slots.iter_mut() {
            slot.1 *= scale;
        }
        gap *= scale;
    }

    let mut x = area.x;
    let mut list = Vec::with_capacity(slots.len());
    for (segment, width) in slots {
        let (label, path) = match segment {
            Some(index) => {
                (segments[index].0.clone(), Some(segments[index].1.clone()))
            }
            None => (String::from("…"), None),
        };
        list.push(Crumb {
            label,
            path,
            rect: Rect::new(x, area.y, width, CRUMB_H),
        });
        x += width + gap;
    }
    list
}

/// 命中面包屑的哪一段；省略号段不响应点击，因此返回的总是可跳转的段。
pub fn crumb_at(crumbs: &[Crumb], x: f32, y: f32) -> Option<usize> {
    crumbs
        .iter()
        .position(|crumb| crumb.path.is_some() && crumb.rect.contains(x, y))
}

/// 一个标签页的状态：打开着的目录，以及切回它时要恢复的光标与滚动。
///
/// 标签只记这三样：多标签的价值在「同时停在几个地方」，历史栈跟着当前
/// 标签走，切回某个标签时从它停下的位置继续。
#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub dir: PathBuf,
    pub cursor: usize,
    pub scroll: f32,
}

impl Tab {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            cursor: 0,
            scroll: 0.0,
        }
    }
}

/// 标签页的标题：目录名；根目录没有目录名，显示 `/`。
pub fn tab_label(dir: &Path) -> String {
    match dir.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => String::from("/"),
    }
}

/// 标签栏里每个标签的矩形：宽度按实测文字加左右留白，夹在最小 / 最大之间；
/// 整排放不下时按比例压缩，标签里的文字由绘制层截断，因此永远不会溢出。
pub fn tab_rects(layout: &Layout, widths: &[f32]) -> Vec<Rect> {
    let strip = layout.tabs;
    if strip.w <= 0.0 || widths.is_empty() {
        return Vec::new();
    }
    let area = Rect::new(
        strip.x + GAP,
        strip.y + TAB_INSET_Y,
        (strip.w - GAP * 2.0).max(0.0),
        (strip.h - TAB_INSET_Y * 2.0).max(0.0),
    );
    let mut slots: Vec<f32> = widths
        .iter()
        .map(|width| {
            (width + TAB_PAD * 2.0 + TAB_CLOSE + TAB_CLOSE_GAP)
                .clamp(TAB_MIN_W, TAB_MAX_W)
        })
        .collect();
    let mut gap = GAP;
    let natural =
        slots.iter().sum::<f32>() + GAP * slots.len().saturating_sub(1) as f32;
    if natural > area.w && natural > 0.0 {
        let scale = area.w / natural;
        for slot in slots.iter_mut() {
            *slot *= scale;
        }
        gap *= scale;
    }

    let mut x = area.x;
    let mut rects = Vec::with_capacity(slots.len());
    for width in slots {
        rects.push(Rect::new(x, area.y, width, area.h));
        x += width + gap;
    }
    rects
}

/// 标签里关闭按钮的矩形：贴右边缘、垂直居中。
pub fn tab_close_rect(tab: Rect) -> Rect {
    // 标签被挤窄时关闭键跟着缩，绝不越过标签右边界：否则一栏排满时，
    // 相邻两张的叉号会叠在一起，点一下关掉的是旁边那张。
    let side = TAB_CLOSE.min(tab.h).min((tab.w - TAB_PAD * 2.0).max(0.0));
    Rect::new(
        tab.right() - TAB_PAD - side,
        tab.center_y() - side * 0.5,
        side,
        side,
    )
}

/// 命中标签栏里的哪个标签。
pub fn tab_at(rects: &[Rect], x: f32, y: f32) -> Option<usize> {
    rects.iter().position(|rect| rect.contains(x, y))
}

/// 命中哪个标签的关闭按钮。关闭键在标签内部，判定要先于标签本身。
pub fn tab_close_at(rects: &[Rect], x: f32, y: f32) -> Option<usize> {
    rects
        .iter()
        .position(|rect| tab_close_rect(*rect).contains(x, y))
}

/// 命中右上角关闭按钮（含外扩命中区）。
pub fn close_at(layout: &Layout, x: f32, y: f32) -> bool {
    chrome::hits_close(layout.close, x, y)
}

/// 工具栏空白处是否是拖动把手。
///
/// 无边框窗口没有服务端标题栏：工具栏里按钮之间的空隙不响应点击，
/// 可以当作拖动把手；按钮与关闭键上必须排除，否则「点按钮」会变成
/// 「拖窗口」。标签栏与内容区各自响应点击，都不算把手。
pub fn title_at(layout: &Layout, x: f32, y: f32) -> bool {
    if !layout.toolbar.contains(x, y) || close_at(layout, x, y) {
        return false;
    }
    [
        layout.new_tab,
        layout.back,
        layout.forward,
        layout.sort_menu,
        layout.search,
        layout.view_toggle,
    ]
    .iter()
    .all(|rect| !rect.contains(x, y))
}

/// 侧栏入口的类型：只决定用哪个图标，不影响跳转。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceKind {
    Home,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
    Desktop,
    Root,
}

/// 侧栏里的一个位置。
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub label: &'static str,
    pub path: PathBuf,
    pub kind: PlaceKind,
}

/// 常用位置。只保留真实存在的目录，避免点进去就报错。
pub fn places(home: &Path) -> Vec<Place> {
    let mut list = Vec::new();
    let candidates: [(&'static str, PathBuf, PlaceKind); 8] = [
        ("主目录", home.to_path_buf(), PlaceKind::Home),
        ("文档", home.join("Documents"), PlaceKind::Documents),
        ("下载", home.join("Downloads"), PlaceKind::Downloads),
        ("图片", home.join("Pictures"), PlaceKind::Pictures),
        ("音乐", home.join("Music"), PlaceKind::Music),
        ("视频", home.join("Videos"), PlaceKind::Videos),
        ("桌面", home.join("Desktop"), PlaceKind::Desktop),
        ("根目录", PathBuf::from("/"), PlaceKind::Root),
    ];
    for (label, path, kind) in candidates {
        if path.exists() {
            list.push(Place { label, path, kind });
        }
    }
    list
}

/// 侧栏分组标题「常用位置」的矩形。
pub fn place_header(layout: &Layout) -> Rect {
    Rect::new(
        layout.sidebar.x + GAP,
        layout.sidebar.y + PAD,
        (layout.sidebar.w - GAP * 2.0).max(0.0),
        PLACE_HEADER_H,
    )
}

/// 侧栏每个位置对应的矩形。第一项从分组标题下面开始。
pub fn place_rects(layout: &Layout, count: usize) -> Vec<Rect> {
    let mut rects = Vec::with_capacity(count);
    let mut y = layout.sidebar.y + PAD + PLACE_HEADER_H;
    for _ in 0..count {
        rects.push(Rect::new(
            layout.sidebar.x + GAP,
            y,
            (layout.sidebar.w - GAP * 2.0).max(0.0),
            38.0,
        ));
        y += 38.0 + 4.0;
    }
    rects
}

/// 列表行可以铺开的区域：内容区左右留一档内边距，顶部让出列头。
fn list_area(layout: &Layout) -> Rect {
    Rect::new(
        layout.content.x + PAD,
        layout.content.y + PAD + HEADER_H,
        (layout.content.w - PAD * 2.0).max(0.0),
        (layout.content.h - PAD - HEADER_H).max(0.0),
    )
}

/// 列表的三列：名称、大小、修改时间。列头与行共用同一份 x 坐标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Name,
    Size,
    Modified,
}

impl Column {
    /// 列全集，反馈进度按下标索引。
    pub const ALL: [Column; 3] = [Column::Name, Column::Size, Column::Modified];

    pub fn label(self) -> &'static str {
        match self {
            Column::Name => "名称",
            Column::Size => "大小",
            Column::Modified => "修改时间",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Column::Name => 0,
            Column::Size => 1,
            Column::Modified => 2,
        }
    }
}

/// 三列的矩形。右两列定宽右对齐，名称吃掉剩下的宽度。
pub fn columns(layout: &Layout) -> [Rect; 3] {
    let area = list_area(layout);
    let width = area.w;
    let time_w = COL_TIME_W.min((width * 0.30).max(0.0));
    let size_w = COL_SIZE_W.min((width * 0.24).max(0.0));
    let name_w = (width - time_w - size_w - GAP * 2.0).max(0.0);
    [
        Rect::new(area.x, area.y, name_w, area.h),
        Rect::new(area.x + name_w + GAP * 2.0, area.y, size_w, area.h),
        Rect::new(area.right() - time_w, area.y, time_w, area.h),
    ]
}

/// 列头里落到了哪一列；点在列头之外返回 `None`。
pub fn column_at(layout: &Layout, x: f32, y: f32) -> Option<Column> {
    if !layout.header.contains(x, y) {
        return None;
    }
    columns(layout)
        .iter()
        .position(|rect| x >= rect.x && x < rect.right())
        .map(|index| Column::ALL[index])
}

/// 列表视图里落在第几行。行号是「可见条目」下标，与 `Nav::cursor` 同一坐标系。
pub fn row_at(layout: &Layout, x: f32, y: f32) -> Option<usize> {
    let area = list_area(layout);
    if x < area.x || x >= area.right() || y < area.y {
        return None;
    }
    let row = (y - area.y) / ROW_H;
    if row < 0.0 {
        return None;
    }
    Some(row.floor() as usize)
}

/// 网格视图一屏能完整显示多少行。
pub fn visible_grid_rows(layout: &Layout) -> usize {
    if layout.content.h <= 0.0 {
        return 0;
    }
    ((layout.content.h - PAD) / CELL_H).floor().max(0.0) as usize
}

/// 内容区能完整显示多少行。
pub fn visible_rows(layout: &Layout) -> usize {
    widget::visible_rows(list_area(layout).h, ROW_H)
}

/// 第 `index` 行（从列表顶部数）的矩形。
pub fn row_rect(layout: &Layout, index: usize, scroll: f32) -> Rect {
    widget::row_rect(list_area(layout), ROW_H, index, scroll)
}

/// 网格模式一行的列数。
pub fn grid_columns(layout: &Layout) -> usize {
    if layout.content.w <= 0.0 {
        return 1;
    }
    ((layout.content.w - PAD) / CELL_W).floor().max(1.0) as usize
}

/// 网格模式第 `index` 个单元格的矩形。
pub fn cell_rect(
    layout: &Layout,
    index: usize,
    scroll: f32,
    columns: usize,
) -> Rect {
    let columns = columns.max(1);
    let row = index / columns;
    let column = index % columns;
    // `scroll` 与光标同一单位（条目），换算成「已经滚过去几行格子」，
    // 这样网格与列表共用同一套滚动与光标逻辑，滚轮也不会一格一跳。
    let offset = scroll / columns as f32;
    let y = layout.content.y + PAD + (row as f32 - offset) * CELL_H;
    let x = layout.content.x + PAD + column as f32 * CELL_W;
    Rect::new(x, y, CELL_W - GAP, CELL_H - GAP)
}

/// 网格视图里落点对应的条目下标，是 [`cell_rect`] 的逆运算。
pub fn cell_at(
    layout: &Layout,
    scroll: f32,
    columns: usize,
    x: f32,
    y: f32,
) -> Option<usize> {
    let columns = columns.max(1);
    let origin_x = layout.content.x + PAD;
    let origin_y = layout.content.y + PAD;
    if x < origin_x
        || y < origin_y
        || x >= layout.content.right()
        || y >= layout.content.bottom()
    {
        return None;
    }
    let column = ((x - origin_x) / CELL_W).floor() as usize;
    if column >= columns {
        return None;
    }
    let row = ((y - origin_y) / CELL_H + scroll / columns as f32).floor();
    if row < 0.0 {
        return None;
    }
    Some(row as usize * columns + column)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_regions_do_not_overlap() {
        let layout = compute(1000.0, 640.0, true);
        assert_eq!(layout.toolbar.bottom(), TOOLBAR_H);
        assert_eq!(layout.status.bottom(), 640.0);
        assert!(layout.content.y >= layout.toolbar.bottom());
        assert_eq!(layout.sidebar.right(), layout.content.x);
        assert!(layout.search.right() <= 1000.0);
    }

    #[test]
    fn toolbar_gaps_are_drag_handles() {
        let layout = compute(1000.0, 640.0, true);
        // 标题与新建标签页按钮之间、按钮之间的空隙都可拖动。
        assert!(title_at(&layout, CHROME_PAD, layout.toolbar.center_y()));
        assert!(title_at(
            &layout,
            (layout.forward.right() + layout.search.x) * 0.5,
            layout.toolbar.center_y()
        ));
        // 工具按钮与关闭键上不能拖动，否则点它们会变成拖窗口。
        let close = layout.close;
        assert!(!title_at(&layout, close.center_x(), close.center_y()));
        let new_tab = layout.new_tab;
        assert!(!title_at(&layout, new_tab.center_x(), new_tab.center_y()));
        let search = layout.search;
        assert!(!title_at(&layout, search.center_x(), search.center_y()));
        // 标签栏与内容区各自响应点击，都不是拖动区。
        assert!(!title_at(
            &layout,
            layout.tabs.center_x(),
            layout.tabs.center_y()
        ));
        assert!(!title_at(
            &layout,
            layout.content.center_x(),
            layout.content.center_y()
        ));
    }

    #[test]
    fn close_button_sits_in_the_toolbar() {
        let layout = compute(1000.0, 640.0, true);
        let close = layout.close;
        assert!(layout.toolbar.contains(close.center_x(), close.center_y()));
        assert!((close.right() - (1000.0 - CHROME_PAD)).abs() < 1e-6);
        assert!(close.x > layout.search.right(), "关闭按钮不能压住搜索框");
        let (cx, cy) = close.center();
        assert!(close_at(&layout, cx, cy));
        assert!(!close_at(&layout, layout.toolbar.center_x(), cy));
    }

    #[test]
    fn narrow_window_drops_sidebar() {
        let layout = compute(500.0, 480.0, true);
        assert_eq!(layout.sidebar.w, 0.0);
        assert_eq!(layout.content.x, 0.0);
        assert_eq!(layout.content.w, 500.0);
    }

    #[test]
    fn cell_at_is_the_inverse_of_cell_rect() {
        let layout = compute(1000.0, 640.0, false);
        let columns = grid_columns(&layout);
        for index in [0usize, 3, columns + 2] {
            let rect = cell_rect(&layout, index, 0.0, columns);
            assert_eq!(
                cell_at(
                    &layout,
                    0.0,
                    columns,
                    rect.center_x(),
                    rect.center_y()
                ),
                Some(index)
            );
        }
        assert_eq!(cell_at(&layout, 0.0, columns, layout.content.x, 0.0), None);
    }

    #[test]
    fn rows_follow_scroll() {
        let layout = compute(1000.0, 640.0, false);
        let first = row_rect(&layout, 0, 0.0);
        let third = row_rect(&layout, 2, 0.0);
        assert_eq!(third.y - first.y, ROW_H * 2.0);
        let scrolled = row_rect(&layout, 2, 1.0);
        assert_eq!(scrolled.y, third.y - ROW_H);
        assert_eq!(
            visible_rows(&layout),
            ((layout.content.h - PAD - HEADER_H) / ROW_H) as usize
        );
    }

    #[test]
    fn toolbar_right_group_sits_left_of_close() {
        let layout = compute(1000.0, 640.0, true);
        assert!(layout.search.right() <= layout.sort_menu.x);
        assert!(layout.sort_menu.right() < layout.view_toggle.x);
        assert!(layout.view_toggle.right() <= layout.close.x);
        for rect in [layout.sort_menu, layout.view_toggle] {
            assert!(layout.toolbar.contains(rect.center_x(), rect.center_y()));
            // 右侧这一组与关闭键同高，整条标题栏的图标才一样大。
            assert_eq!(rect.h, CLOSE_SIZE);
        }
    }

    #[test]
    fn search_menu_sits_inside_the_field() {
        let layout = compute(1000.0, 640.0, true);
        // 三点按钮压在搜索框内部右端：它属于搜索框，不是工具栏上的独立按钮。
        assert!(layout.search.contains(
            layout.search_menu.center_x(),
            layout.search_menu.center_y()
        ));
        assert!(layout.search_menu.right() <= layout.search.right());
        assert!(layout.search_menu.h < layout.search.h);
        // 搜索框与确认框输入行同高，圆角这一档在两者上才落在同一个曲率上。
        assert_eq!(layout.search.h, layout.dialog.field.h);
        // 面包屑右端止于按钮左侧，路径文字不会钻到三点图标底下。
        let area = crumb_area(&layout);
        assert!(area.right() <= layout.search_menu.x);
    }

    #[test]
    fn sort_menu_stacks_header_rules_and_items() {
        let layout = compute(1000.0, 640.0, true);
        let menu = sort_menu(1000.0, 640.0, layout.sort_menu, SORT_SORTS);
        assert!(menu.card.y >= layout.sort_menu.bottom());
        assert!(menu.card.right() <= 1000.0 - PAD + 1e-3);
        assert!(menu.card.x >= PAD);
        assert_eq!(menu.items.len(), SORT_MENU_ITEMS);
        assert!(menu.header.bottom() <= menu.rules[0].y);
        assert!(menu.rules[0].bottom() <= menu.items[0].y);
        assert_eq!(
            menu.items[SORT_MENU_ITEMS - 1].bottom(),
            menu.card.bottom() - MENU_PAD
        );
        assert!(menu.smaller.right() < menu.larger.x);
        assert!(menu.larger.right() <= menu.header.right());
        assert!(menu
            .card
            .contains(menu.smaller.center_x(), menu.smaller.center_y()));
        assert!(menu
            .card
            .contains(menu.larger.center_x(), menu.larger.center_y()));
    }

    #[test]
    fn view_toggle_splits_into_two_cells() {
        let layout = compute(1000.0, 640.0, true);
        let toggle = layout.view_toggle;
        // 两格各占关闭键那一档边长。
        assert_eq!(toggle.w, CLOSE_SIZE * 2.0);
        assert_eq!(toggle.h, CLOSE_SIZE);
        assert!(layout
            .toolbar
            .contains(toggle.center_x(), toggle.center_y()));
    }

    #[test]
    fn columns_line_up_with_header() {
        let layout = compute(1000.0, 640.0, true);
        let [name, size, time] = columns(&layout);
        assert!(name.right() <= size.x);
        assert!(size.right() <= time.x);
        assert!((time.right() - (layout.header.right())).abs() < 1e-6);
        // 列头压在第一行上面，不重叠。
        assert!(layout.header.bottom() <= row_rect(&layout, 0, 0.0).y);
        let header_y = layout.header.center_y();
        let column = column_at(&layout, name.center_x(), header_y);
        assert_eq!(column, Some(Column::Name));
        let column = column_at(&layout, size.center_x(), header_y);
        assert_eq!(column, Some(Column::Size));
        let column = column_at(&layout, time.center_x(), header_y);
        assert_eq!(column, Some(Column::Modified));
        assert_eq!(
            column_at(&layout, name.center_x(), layout.content.bottom()),
            None
        );
    }

    #[test]
    fn rows_are_hit_below_the_header() {
        let layout = compute(1000.0, 640.0, false);
        let first = row_rect(&layout, 0, 0.0);
        let row = row_at(&layout, first.center_x(), first.center_y());
        assert_eq!(row, Some(0));
        let second = row_rect(&layout, 1, 0.0);
        let row = row_at(&layout, second.center_x(), second.center_y());
        assert_eq!(row, Some(1));
        // 列头不算行。
        assert_eq!(
            row_at(&layout, first.center_x(), layout.header.center_y()),
            None
        );
    }

    #[test]
    fn sidebar_places_start_below_the_group_title() {
        let layout = compute(1000.0, 640.0, true);
        let header = place_header(&layout);
        let rects = place_rects(&layout, 3);
        assert_eq!(rects.len(), 3);
        assert!(rects[0].y >= header.bottom());
        assert!(rects[2].bottom() <= layout.status.y);
    }

    #[test]
    fn dialog_is_centered_and_fits() {
        let layout = compute(1000.0, 640.0, true);
        let dialog = layout.dialog;
        assert!((dialog.card.center_x() - 500.0).abs() < 1e-3);
        assert!((dialog.card.center_y() - 320.0).abs() < 1e-3);
        assert_eq!(dialog.card.w, DIALOG_W);
        assert_eq!(dialog.card.h, DIALOG_H);
        assert!(dialog
            .card
            .contains(dialog.title.center_x(), dialog.title.center_y()));
        assert!(dialog
            .card
            .contains(dialog.field.center_x(), dialog.field.center_y()));
        assert!(dialog
            .card
            .contains(dialog.confirm.center_x(), dialog.confirm.center_y()));
        assert!(dialog.cancel.right() < dialog.confirm.x);
        assert!(dialog.confirm.right() < dialog.card.right());
        assert!(dialog.hint.y > dialog.field.bottom());
    }

    #[test]
    fn dialog_shrinks_in_small_window() {
        let dialog = dialog(320.0, 240.0);
        assert!(dialog.card.w <= 320.0);
        assert!(dialog.card.h <= 240.0);
        assert!(dialog.card.x >= 0.0);
        assert!(dialog.card.bottom() <= 240.0);
        assert!(dialog.confirm.bottom() <= dialog.card.bottom());
        assert!(dialog.cancel.x >= dialog.card.x);
    }

    #[test]
    fn tabs_sit_on_top_of_the_content_column() {
        let layout = compute(1000.0, 640.0, true);
        // 标签栏只占右边这一列，压在内容区顶部。
        assert_eq!(layout.tabs.y, layout.toolbar.bottom());
        assert_eq!(layout.tabs.x, layout.content.x);
        assert_eq!(layout.tabs.right(), layout.content.right());
        assert_eq!(layout.tabs.bottom(), layout.content.y);
        assert_eq!(layout.tabs.h, TABS_H);
        // 侧栏贴着工具栏底边，而不是从标签栏下面开始。
        assert_eq!(layout.sidebar.y, layout.toolbar.bottom());
        assert_eq!(layout.sidebar.bottom(), layout.status.y);
    }

    #[test]
    fn tab_rects_line_up_inside_the_strip() {
        let layout = compute(1000.0, 640.0, true);
        let rects = tab_rects(&layout, &[40.0, 60.0, 80.0]);
        assert_eq!(rects.len(), 3);
        assert!(rects[0].x >= layout.tabs.x);
        assert!(rects.last().unwrap().right() <= layout.tabs.right());
        assert!(rects[1].x > rects[0].right());
        // 标签是栏里的一张纸片：上下都留出同一档边距。
        assert_eq!(rects[0].y, layout.tabs.y + TAB_INSET_Y);
        assert_eq!(rects[0].bottom(), layout.tabs.bottom() - TAB_INSET_Y);
        // 每个标签都夹在最小 / 最大宽度之间。
        assert!(rects.iter().all(|rect| rect.w >= TAB_MIN_W));
        assert_eq!(
            tab_at(&rects, rects[1].center_x(), rects[1].center_y()),
            Some(1)
        );
        assert_eq!(tab_at(&rects, layout.tabs.x, layout.tabs.center_y()), None);
    }

    #[test]
    fn tab_rects_shrink_when_the_strip_is_crowded() {
        let layout = compute(1000.0, 640.0, true);
        let rects = tab_rects(&layout, &[200.0; 12]);
        assert_eq!(rects.len(), 12);
        assert!(rects.last().unwrap().right() <= layout.tabs.right() + 1e-3);
        assert!(rects.iter().all(|rect| rect.w > 0.0));
    }

    #[test]
    fn tab_close_button_sits_inside_the_tab() {
        let layout = compute(1000.0, 640.0, true);
        let rects = tab_rects(&layout, &[80.0, 80.0]);
        let tab = rects[0];
        let close = tab_close_rect(tab);
        // 关闭键贴右边缘、垂直居中，整块落在标签内部。
        assert_eq!(close.w, TAB_CLOSE);
        assert_eq!(close.right(), tab.right() - TAB_PAD);
        assert_eq!(close.center_y(), tab.center_y());
        assert!(tab.contains(close.center_x(), close.center_y()));
        // 命中先落在关闭键上，标签左侧的正文区仍算整张标签。
        assert_eq!(
            tab_close_at(&rects, close.center_x(), close.center_y()),
            Some(0)
        );
        assert_eq!(tab_close_at(&rects, tab.x + TAB_PAD, tab.center_y()), None);
        assert_eq!(tab_at(&rects, tab.x + TAB_PAD, tab.center_y()), Some(0));
    }

    #[test]
    fn toolbar_buttons_share_the_close_size() {
        let layout = compute(1200.0, 640.0, true);
        // 标题栏里所有图标按钮都是同一档边长，光学大小才一致。
        for rect in [layout.new_tab, layout.back, layout.forward, layout.close]
        {
            assert_eq!(rect.w, CLOSE_SIZE);
            assert_eq!(rect.h, CLOSE_SIZE);
        }
        assert_eq!(layout.sort_menu.h, CLOSE_SIZE);
        assert_eq!(layout.view_toggle.h, CLOSE_SIZE);
    }

    #[test]
    fn crumbs_keep_root_and_tail_when_narrow() {
        let layout = compute(1000.0, 640.0, true);
        let path = Path::new("/home/user/Downloads");
        let crumbs = crumbs(&layout, path, |label| label.len() as f32 * 8.0);
        let labels: Vec<&str> =
            crumbs.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["/", "home", "user", "Downloads"]);
        assert!(crumbs.iter().all(|c| c.rect.w > 0.0));
        assert!(
            crumbs.last().unwrap().rect.right() <= crumb_area(&layout).right()
        );
        assert_eq!(
            crumb_at(
                &crumbs,
                crumbs[3].rect.center_x(),
                crumbs[3].rect.center_y()
            ),
            Some(3)
        );
        assert_eq!(
            crumb_at(&crumbs, layout.search.x, layout.search.center_y()),
            None
        );
    }

    #[test]
    fn crumbs_elide_the_middle_when_too_wide() {
        let layout = compute(320.0, 640.0, false);
        let path = Path::new("/home/user/Downloads/projects/yl-niri-shell");
        let crumbs = crumbs(&layout, path, |label| label.len() as f32 * 9.0);
        let labels: Vec<&str> =
            crumbs.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels.first().copied(), Some("/"));
        assert_eq!(labels.last().copied(), Some("yl-niri-shell"));
        assert!(labels.contains(&"…"));
        assert!(
            crumbs.last().unwrap().rect.right() <= crumb_area(&layout).right()
        );
        let dots = crumbs.iter().position(|c| c.path.is_none()).unwrap();
        assert_eq!(
            crumb_at(
                &crumbs,
                crumbs[dots].rect.center_x(),
                crumbs[dots].rect.center_y()
            ),
            None
        );
    }

    #[test]
    fn menu_stacks_items_and_stays_inside_window() {
        let menu = menu(1000.0, 640.0, (40.0, 60.0), 3);
        assert_eq!(menu.items.len(), 3);
        assert_eq!(menu.card.w, MENU_W);
        assert_eq!(menu.card.h, MENU_PAD * 2.0 + MENU_ITEM_H * 3.0);
        assert_eq!(menu.items[1].y - menu.items[0].y, MENU_ITEM_H);
        assert!(menu
            .items
            .iter()
            .all(|rect| menu.card.contains(rect.center_x(), rect.center_y())));
        assert!(
            menu_at(&menu, menu.items[2].center_x(), menu.items[2].center_y())
                == Some(2)
        );
        assert_eq!(menu_at(&menu, 0.0, 0.0), None);
    }

    #[test]
    fn menu_flips_up_near_bottom_edge() {
        let menu = menu(1000.0, 640.0, (900.0, 620.0), 4);
        assert!(menu.card.bottom() <= 640.0 - PAD + 1e-3);
        assert!(menu.card.right() <= 1000.0 - PAD + 1e-3);
        assert!(menu.card.x >= PAD);
        assert!(menu.card.y >= PAD);
    }

    #[test]
    fn view_toggle_has_two_hit_segments() {
        let layout = compute(1000.0, 640.0, true);
        assert!(layout.view_toggle.w > 0.0);
        let first = view_segment(&layout, 0);
        let second = view_segment(&layout, 1);
        assert!(first.right() <= second.x);
        assert!(second.right() <= layout.view_toggle.right());
        assert!(layout.view_toggle.right() <= layout.close.x);
        assert!(!title_at(&layout, second.center_x(), second.center_y()));
    }

    #[test]
    fn grid_wraps_after_columns() {
        let layout = compute(1000.0, 640.0, false);
        let columns = grid_columns(&layout);
        assert!(columns >= 4);
        let a = cell_rect(&layout, 0, 0.0, columns);
        let b = cell_rect(&layout, columns, 0.0, columns);
        assert_eq!(b.y - a.y, CELL_H);
        assert_eq!(b.x, a.x);
    }
}
