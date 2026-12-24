//! 设置窗口的几何切分：页头、导航栏、行列表。
//!
//! 与文件管理器一致，绘制与命中测试共用同一份计算，因此点到的行永远等于
//! 画出来的行。

use yl_ui::{widget, Rect, Spacing};

use crate::model::NavEntry;

/// 页头高度：与其它窗口共用工具栏那一档，图标、标题、关闭按钮都在这条里。
pub const HEADER_H: f32 = Spacing::standard().toolbar();
/// 导航栏宽度。
pub const SIDEBAR_W: f32 = 336.0;
/// 侧栏卡片与窗口边缘之间的距离：侧栏是一张独立卡片，靠这段留白与内容区分开，
/// 而不是靠一条贯穿的分割线。
pub const SIDEBAR_MARGIN: f32 = 8.0;
/// 侧栏头像边长。
pub const SIDEBAR_AVATAR: f32 = 120.0;
/// 头像行高度：头像 + 姓名 + 副标题一行放下，整行可点。
pub const PROFILE_H: f32 = SIDEBAR_AVATAR + 12.0;
/// 头像距头像行左边缘的距离。
pub const PROFILE_INSET: f32 = 4.0;
/// 头像与姓名之间、姓名与右边缘之间的距离。
pub const PROFILE_TEXT_GAP: f32 = 12.0;
/// 搜索框高度。
pub const SEARCH_H: f32 = 44.0;
/// 搜索框与导航列表之间的留白。
pub const SEARCH_GAP: f32 = 12.0;
/// 侧栏内边距：头部与导航列表共用，左边线才对得齐。
pub const SIDEBAR_PAD: f32 = 12.0;
/// 一行设置的高度。
pub const ROW_H: f32 = 72.0;
/// 分组卡片的上下收缩量：行高不变，卡片各收一档，相邻两组之间就自然留出
/// 一段空白。行内文字与控件都在这条线以内，收缩不会切到内容。
pub const ROW_CARD_GAP: f32 = 6.0;
/// 通用内边距，取自统一间距刻度。
pub const PAD: f32 = Spacing::standard().pad();
/// 元素间距。
pub const GAP: f32 = Spacing::standard().gap();
/// 控件区宽度：开关、滑块、多选共用同一列宽，视觉上对齐。
pub const CONTROL_W: f32 = 220.0;
/// 二级页项的高度。一级分组头更矮，两者首尾相接拼成整组卡片。
///
/// 同一组内的行首尾相接：整组是一张连续的圆角卡片，组内只靠一条细线分隔，
/// 组与组之间才留出 [`NAV_GROUP_GAP`]。
pub const NAV_ITEM_H: f32 = 48.0;
/// 一级分组头的高度。
pub const NAV_HEADER_H: f32 = 40.0;
pub const NAV_ITEM_GAP: f32 = 0.0;
/// 二级页项的内容（图标圆底与文字）相对一级分组头再缩进的距离，
/// 层级因此一眼能看出来，卡片本身仍然连续。
pub const NAV_CHILD_INSET: f32 = 12.0;
/// 导航项图标圆底直径与字形尺寸。
pub const NAV_ICON: f32 = 36.0;
pub const NAV_GLYPH: f32 = 20.0;
/// 分组头箭头尺寸。
pub const NAV_CHEVRON: f32 = 16.0;
/// 分组头标题与箭头之间的距离。
pub const NAV_CHEVRON_GAP: f32 = 6.0;
/// 图标圆底距导航项左边缘的距离。
pub const NAV_ICON_INSET: f32 = 16.0;
/// 一级分组头的图标：不坐圆底，只留字形，左边缘与二级页项的圆底对齐。
pub const NAV_HEADER_GLYPH: f32 = 18.0;
pub const NAV_HEADER_GLYPH_INSET: f32 = NAV_ICON_INSET + NAV_CHILD_INSET;
/// 图标圆底与文字之间、文字与右边缘之间的距离。
pub const NAV_TEXT_GAP: f32 = 12.0;
pub const NAV_TEXT_INSET: f32 = 16.0;
/// 应用页「卸载」按钮宽度。
pub const APP_ACTION_W: f32 = 96.0;

/// 画廊列数。
pub const TILE_COLS: usize = 3;
/// 磁贴最大宽度，窗口更宽时网格整体居中而不是继续拉长。
pub const TILE_W_MAX: f32 = 168.0;
/// 磁贴高度范围（按 16:9 推出来，再夹到这两端）。
pub const TILE_H_MIN: f32 = 62.0;
pub const TILE_H_MAX: f32 = 94.0;
/// 磁贴间距。
pub const TILE_GAP: f32 = Spacing::standard().xs;
/// 磁贴圆角：缩略图裁剪与磁贴描边共用同一个值，避免「图圆一个角、框圆另一个角」。
///
/// 取全桌面统一的那一档，磁贴与旁边的行卡片、按钮才是同一种曲率。
pub const TILE_RADIUS: f32 = widget::RADIUS;
/// 磁贴下方名称行的高度。
pub const TILE_CAPTION_H: f32 = 18.0;
/// 图像与下方名称之间的缝。
pub const TILE_CAPTION_GAP: f32 = 6.0;
/// 画廊标题行高度。
pub const GALLERY_LABEL_H: f32 = 26.0;
/// 画廊与下方行列表之间的留白。
pub const GALLERY_BOTTOM: f32 = Spacing::standard().md;

/// 图片选择弹窗：最多同时显示几行、每行高度与固定部件高度。
pub const PICKER_ROWS: usize = 6;
pub const PICKER_ROW_H: f32 = 44.0;
pub const PICKER_W: f32 = 520.0;
pub const PICKER_TITLE_H: f32 = 44.0;
pub const PICKER_FOOTER_H: f32 = 52.0;

/// 壁纸画廊的几何：磁贴尺寸与整块网格的外接矩形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gallery {
    pub tiles: usize,
    /// 缩略图宽度。
    pub tile_w: f32,
    /// 缩略图高度；名称行不算在这里。
    pub tile_h: f32,
    /// 所有磁贴（图像 + 名称行）的外接矩形，已水平居中。
    pub grid: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// 整个窗口的外接矩形，弹窗居中时以它为准。
    pub window: Rect,
    /// 页头横贯整窗：左边是设置图标与标题，右边是关闭按钮。
    pub header: Rect,
    /// 页头右上角的关闭按钮。
    pub close: Rect,
    /// 导航栏。侧栏在右时它的 x 靠右。
    pub sidebar: Rect,
    pub content: Rect,
    /// 侧栏顶部头像行的整块矩形：头像 + 姓名 + 副标题，整行可点。
    pub profile: Rect,
    /// 头像行里的圆形头像本体。
    pub avatar: Rect,
    /// 侧栏顶部的搜索框。
    pub search: Rect,
    /// 侧栏是否贴右边：与内容区相邻的一侧要对齐。
    pub sidebar_right: bool,
    /// 壁纸页的画廊；其它页为 `None`。
    pub gallery: Option<Gallery>,
}

/// 关闭按钮的边长：直接取全桌面共用的那一档，不再各写一份。
pub const CLOSE_SIZE: f32 = yl_ui::chrome::CLOSE_SIZE;

/// `tiles` 是画廊要显示的磁贴数，0 表示当前页没有画廊。
pub fn compute(
    width: f32,
    height: f32,
    sidebar_right: bool,
    tiles: usize,
) -> Layout {
    let window = Rect::new(0.0, 0.0, width, height);
    // 页头横贯整窗：左边设置图标 + 标题，右边关闭按钮；侧栏与内容区都在它之下。
    // 三块之间不画分割线，各自是一张卡片，靠留白与色调差分开。
    let header_h = HEADER_H.min(height).max(0.0);
    let header = Rect::new(0.0, 0.0, width, header_h);
    let body = Rect::new(0.0, header_h, width, (height - header_h).max(0.0));
    // 窗口窄到放不下「侧栏 + 内容区最小宽度」时侧栏不参与布局，内容区独占整宽。
    let has_room = width > SIDEBAR_W + 360.0;
    let side_w = if has_room { SIDEBAR_W } else { 0.0 };
    let (sidebar, content) = if sidebar_right {
        let side = Rect::new(
            width - side_w + SIDEBAR_MARGIN,
            body.y + SIDEBAR_MARGIN,
            (side_w - SIDEBAR_MARGIN * 2.0).max(0.0),
            (body.h - SIDEBAR_MARGIN * 2.0).max(0.0),
        );
        let content = Rect::new(0.0, body.y, (width - side_w).max(0.0), body.h);
        (side, content)
    } else {
        let side = Rect::new(
            SIDEBAR_MARGIN,
            body.y + SIDEBAR_MARGIN,
            (side_w - SIDEBAR_MARGIN * 2.0).max(0.0),
            (body.h - SIDEBAR_MARGIN * 2.0).max(0.0),
        );
        let content =
            Rect::new(side_w, body.y, (width - side_w).max(0.0), body.h);
        (side, content)
    };

    let close = Rect::new(
        (header.right() - PAD - CLOSE_SIZE).max(header.x),
        header.y + (header_h - CLOSE_SIZE) * 0.5,
        CLOSE_SIZE,
        CLOSE_SIZE,
    );

    // 头像行在最上，搜索框紧贴其下：头像先表明「我是谁」，再往下才是搜索
    // 与菜单。
    let profile = Rect::new(
        sidebar.x + SIDEBAR_PAD,
        sidebar.y + SIDEBAR_PAD,
        (sidebar.w - SIDEBAR_PAD * 2.0).max(0.0),
        PROFILE_H,
    );
    let avatar = Rect::new(
        profile.x + PROFILE_INSET,
        profile.y + (profile.h - SIDEBAR_AVATAR) * 0.5,
        SIDEBAR_AVATAR,
        SIDEBAR_AVATAR,
    );
    let search = Rect::new(
        profile.x,
        profile.bottom() + SEARCH_GAP,
        profile.w,
        SEARCH_H,
    );

    Layout {
        window,
        header,
        close,
        sidebar,
        content,
        profile,
        avatar,
        search,
        sidebar_right,
        gallery: gallery_of(content, tiles),
    }
}

fn gallery_of(content: Rect, tiles: usize) -> Option<Gallery> {
    if tiles == 0 || content.w <= PAD * 2.0 || content.h <= PAD {
        return None;
    }
    let avail = (content.w - PAD * 2.0).max(0.0);
    let gaps = TILE_GAP * (TILE_COLS - 1) as f32;
    let tile_w = ((avail - gaps) / TILE_COLS as f32).min(TILE_W_MAX);
    if tile_w <= 0.0 {
        return None;
    }
    let tile_h = (tile_w * 0.56).clamp(TILE_H_MIN, TILE_H_MAX).min(tile_w);
    let rows = tiles.div_ceil(TILE_COLS);
    let grid_w = tile_w * TILE_COLS as f32 + gaps;
    // 一格 = 缩略图 + 缝 + 名称行；名称画在图像外面，不再压在图上。
    let cell_h = tile_h + TILE_CAPTION_GAP + TILE_CAPTION_H;
    let grid_h = cell_h * rows as f32 + TILE_GAP * (rows - 1) as f32;
    let grid = Rect::new(
        content.x + (content.w - grid_w) * 0.5,
        content.y + PAD + GALLERY_LABEL_H,
        grid_w,
        grid_h,
    );
    Some(Gallery {
        tiles,
        tile_w,
        tile_h,
        grid,
    })
}

/// 画廊标题（“内置壁纸”）的位置。
pub fn gallery_label_rect(layout: &Layout) -> Option<Rect> {
    layout.gallery.map(|_| {
        let pad = content_pad(layout);
        Rect::new(
            layout.content.x + pad,
            layout.content.y + pad,
            (layout.content.w - pad * 2.0).max(0.0),
            GALLERY_LABEL_H,
        )
    })
}

/// 第 `index` 个磁贴的缩略图矩形（名称行不在其中）。
pub fn tile_rect(layout: &Layout, index: usize) -> Option<Rect> {
    let gallery = layout.gallery?;
    if index >= gallery.tiles {
        return None;
    }
    let col = index % TILE_COLS;
    let row = index / TILE_COLS;
    let cell_h = gallery.tile_h + TILE_CAPTION_GAP + TILE_CAPTION_H;
    Some(Rect::new(
        gallery.grid.x + col as f32 * (gallery.tile_w + TILE_GAP),
        gallery.grid.y + row as f32 * (cell_h + TILE_GAP),
        gallery.tile_w,
        gallery.tile_h,
    ))
}

/// 第 `index` 个磁贴下方名称行的矩形。
pub fn tile_caption_rect(layout: &Layout, index: usize) -> Option<Rect> {
    let tile = tile_rect(layout, index)?;
    Some(Rect::new(
        tile.x,
        tile.bottom() + TILE_CAPTION_GAP,
        tile.w,
        TILE_CAPTION_H,
    ))
}

/// 行列表的起点：壁纸页要给画廊让出高度。
pub fn rows_top(layout: &Layout) -> f32 {
    let extra = match layout.gallery {
        Some(gallery) => GALLERY_LABEL_H + gallery.grid.h + GALLERY_BOTTOM,
        None => 0.0,
    };
    layout.content.y + content_pad(layout) + extra
}

/// 分组之间的额外间距：一组里几页挤在一起，换组时留白让层次看得出来。
pub const NAV_GROUP_GAP: f32 = 8.0;

/// 侧栏头部的高度：头像行 + 搜索框两段。
pub fn head_bottom(layout: &Layout) -> f32 {
    layout.search.bottom()
}

/// 导航列表的起点：侧栏头部之下再空一段。
pub fn nav_top(layout: &Layout) -> f32 {
    head_bottom(layout) + SEARCH_GAP
}

/// 导航列表的可视区域，滚动裁剪与命中都以它为准。
pub fn nav_view(layout: &Layout) -> Rect {
    Rect::new(
        layout.sidebar.x,
        nav_top(layout),
        layout.sidebar.w,
        (layout.sidebar.bottom() - nav_top(layout) - PAD).max(0.0),
    )
}

/// 头像行里的姓名与副标题：两行叠成一块，在头像行里垂直居中。
pub fn profile_text(layout: &Layout) -> (Rect, Rect) {
    let x = layout.avatar.right() + PROFILE_TEXT_GAP;
    let w = (layout.profile.right() - x - 4.0).max(0.0);
    let name_h = 20.0;
    let detail_h = 16.0;
    let top = layout.profile.center_y() - (name_h + 2.0 + detail_h) * 0.5;
    (
        Rect::new(x, top, w, name_h),
        Rect::new(x, top + name_h + 2.0, w, detail_h),
    )
}

/// 侧栏一行的排布：整列的行矩形与页项高亮块。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavGeom {
    /// 每一行（一级分组头与二级页项）的矩形，顺序与行序列一一对应。
    pub rows: Vec<Rect>,
    /// 页项在 `rows` 里的位置 → 高亮块矩形。分组头不占高亮位。
    pub pages: Vec<Rect>,
}

/// 一行的高度：分组头更矮，页项更松。
///
/// 页项的高度按所属分组的展开进度缩放：折叠到一半时行高也只剩一半，
/// 整列的高度连续变化，不会一步跳变。
pub fn nav_row_h(entry: &NavEntry) -> f32 {
    match entry.page {
        Some(_) => NAV_ITEM_H * entry.reveal.clamp(0.0, 1.0),
        None => NAV_HEADER_H,
    }
}

/// 这一行是否还在屏幕上占高度。
///
/// 折叠到底的页项高度为 0：它仍留在行序列里（槽位不能跳），但绘制与
/// 圆角判断都要跳过，否则 0 高度的描边会在地上留一条 1px 的线。
pub fn nav_row_visible(entry: &NavEntry) -> bool {
    nav_row_h(entry) > 0.5
}

/// 行与上一行之间的留白：换组时留一条组间距，组内不留。
fn nav_gap_before(previous: Option<&NavEntry>, entry: &NavEntry) -> f32 {
    match previous {
        Some(prev) if prev.group != entry.group => NAV_GROUP_GAP,
        _ => NAV_ITEM_GAP,
    }
}

/// 整列的高度，含组间留白。
pub fn nav_total(entries: &[NavEntry]) -> f32 {
    let mut total = 0.0;
    let mut previous: Option<&NavEntry> = None;
    for entry in entries {
        total += nav_gap_before(previous, entry) + nav_row_h(entry);
        previous = Some(entry);
    }
    total.max(0.0)
}

/// 页项高亮块：行内四周各让一点，避免贴着分组卡片的描边。
///
/// 上下留白也按展开进度收缩：整行收成 0 时高亮块正好跟着消失，
/// 而不是在行还剩几像素时被夹成一条突然不见的细线。
pub fn nav_highlight(rect: Rect, reveal: f32) -> Rect {
    let reveal = reveal.clamp(0.0, 1.0);
    let inset_y = 3.0 * reveal;
    Rect::new(
        rect.x + 6.0,
        rect.y + inset_y,
        (rect.w - 12.0).max(0.0),
        (rect.h - inset_y * 2.0).max(0.0),
    )
}

/// 整列的行矩形与页项高亮块。
///
/// 一级分组头与二级页项共用同一条排布，绘制、命中、滚动都以它为准。
pub fn nav_geom(layout: &Layout, entries: &[NavEntry], scroll: f32) -> NavGeom {
    let offset = scroll.clamp(0.0, nav_max_scroll(layout, entries));
    let x = layout.sidebar.x + SIDEBAR_PAD;
    let w = (layout.sidebar.w - SIDEBAR_PAD * 2.0).max(0.0);
    let mut rows = Vec::with_capacity(entries.len());
    let mut pages = Vec::new();
    let mut y = nav_top(layout) - offset;
    let mut previous: Option<&NavEntry> = None;
    for entry in entries {
        y += nav_gap_before(previous, entry);
        previous = Some(entry);
        let rect = Rect::new(x, y, w, nav_row_h(entry));
        if entry.page.is_some() {
            pages.push(nav_highlight(rect, entry.reveal));
        }
        rows.push(rect);
        y += rect.h;
    }
    NavGeom { rows, pages }
}

/// 行是否是一组里的首行 / 末行：组内首尾用大圆角，中间行用小圆角，
/// 整组看起来才是一张连续的卡片。
///
/// 判定只看还占高度的行：一组收起来之后，组内页项高度为 0，此时分组头
/// 自己既是首行也是末行，四角都该是大的，读起来才像一张独立的卡片。
pub fn nav_group_edges(entries: &[NavEntry], row: usize) -> (bool, bool) {
    let Some(entry) = entries.get(row) else {
        return (false, false);
    };
    let visible =
        |other: &NavEntry| other.group == entry.group && nav_row_visible(other);
    let first = !entries[..row].iter().rev().any(visible);
    let last = !entries[row + 1..].iter().any(visible);
    (first, last)
}

/// 每个分组在列表里占的槽位区间（左闭右开）。
///
/// 分组卡片、组内分隔线都以它为准，因此切分只在这里算一次。导航栏与
/// 设置行共用同一套切分规则。
pub fn group_ranges(count: usize, breaks: &[usize]) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for &end in breaks {
        if end > start && end <= count {
            ranges.push((start, end));
            start = end;
        }
    }
    if start < count {
        ranges.push((start, count));
    }
    ranges
}

/// 导航栏能滚动的最大距离（像素）。一列放得下时返回 0。
pub fn nav_max_scroll(layout: &Layout, entries: &[NavEntry]) -> f32 {
    if layout.sidebar.h <= 0.0 {
        return 0.0;
    }
    let head = nav_top(layout) - layout.sidebar.y;
    (nav_total(entries) + head + PAD - layout.sidebar.h).max(0.0)
}

/// 让第 `page` 页完整落在可视范围内，返回需要的滚动位置。
pub fn nav_scroll_for_page(
    layout: &Layout,
    entries: &[NavEntry],
    page: usize,
) -> f32 {
    let max = nav_max_scroll(layout, entries);
    let Some(row) = entries.iter().position(|entry| entry.page == Some(page))
    else {
        return 0.0;
    };
    let top: f32 = nav_total(&entries[..row]);
    let bottom = top + nav_row_h(&entries[row]);
    let head = nav_top(layout) - layout.sidebar.y;
    let view = (layout.sidebar.h - head - PAD).max(0.0);
    if bottom > view {
        (bottom - view).min(max)
    } else {
        0.0
    }
}

/// 账户页头像卡片：头像、姓名、动作按钮与下方信息行的几何。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UserGeom {
    pub card: Rect,
    pub avatar: Rect,
    pub name: Rect,
    pub detail: Rect,
    pub avatar_button: Rect,
    pub password_button: Rect,
    /// 卡片下方只读信息行的起点。
    pub info_top: f32,
}

pub const USER_AVATAR: f32 = 72.0;
pub const USER_CARD_H: f32 = 132.0;
pub const USER_INFO_H: f32 = 56.0;
pub const USER_BUTTON_W: f32 = 120.0;
pub const USER_BUTTON_H: f32 = 36.0;
pub const USER_NAME_H: f32 = 24.0;
pub const USER_DETAIL_H: f32 = 18.0;
/// 副标题与按钮之间、按钮之间的间距，整块文字与按钮一起垂直居中。
pub const USER_BLOCK_GAP: f32 = 10.0;

pub fn user(layout: &Layout) -> UserGeom {
    let card = Rect::new(
        layout.content.x + PAD,
        layout.content.y + PAD,
        (layout.content.w - PAD * 2.0).max(0.0),
        USER_CARD_H,
    );
    let avatar = Rect::new(
        card.x + 20.0,
        card.y + (card.h - USER_AVATAR) * 0.5,
        USER_AVATAR,
        USER_AVATAR,
    );
    let text_x = avatar.right() + 18.0;
    let text_w = (card.right() - text_x - 20.0).max(0.0);
    // 姓名、副标题、按钮叠成一块，整块在卡片里垂直居中，上下留白才对称。
    let block_h =
        USER_NAME_H + 2.0 + USER_DETAIL_H + USER_BLOCK_GAP + USER_BUTTON_H;
    let name = Rect::new(
        text_x,
        card.y + (card.h - block_h) * 0.5,
        text_w,
        USER_NAME_H,
    );
    let detail = Rect::new(text_x, name.bottom() + 2.0, text_w, USER_DETAIL_H);
    let button_w = USER_BUTTON_W.min(text_w);
    let avatar_button = Rect::new(
        text_x,
        detail.bottom() + USER_BLOCK_GAP,
        button_w,
        USER_BUTTON_H,
    );
    let password_button = Rect::new(
        (avatar_button.right() + 8.0).min(card.right() - button_w),
        avatar_button.y,
        button_w,
        USER_BUTTON_H,
    );
    UserGeom {
        card,
        avatar,
        name,
        detail,
        avatar_button,
        password_button,
        info_top: card.bottom() + 12.0,
    }
}

/// 账户页第 `index` 条只读信息（用户名、主目录、登录 Shell）。
pub fn user_info_row(layout: &Layout, index: usize) -> Rect {
    let geom = user(layout);
    Rect::new(
        layout.content.x + PAD,
        geom.info_top + index as f32 * USER_INFO_H,
        (layout.content.w - PAD * 2.0).max(0.0),
        USER_INFO_H,
    )
}

/// 修改密码对话框的几何。`fields` 是密码输入框的数量。
#[derive(Clone, Debug, PartialEq)]
pub struct PassGeom {
    pub panel: Rect,
    pub title: Rect,
    pub fields: Vec<Rect>,
    pub error: Rect,
    pub cancel: Rect,
    pub submit: Rect,
}

pub const PASS_W: f32 = 440.0;
pub const PASS_PAD: f32 = 20.0;
pub const PASS_TITLE_H: f32 = 48.0;
pub const PASS_FIELD_H: f32 = 48.0;
pub const PASS_FIELD_GAP: f32 = 14.0;
pub const PASS_ERROR_H: f32 = 22.0;
pub const PASS_FOOTER_H: f32 = 64.0;
pub const PASS_BUTTON_W: f32 = 96.0;
pub const PASS_BUTTON_H: f32 = 36.0;

pub fn password_dialog(layout: &Layout, fields: usize) -> PassGeom {
    let window = Rect::new(
        layout.window.x,
        layout.window.y,
        layout.window.w,
        layout.window.h.max(0.0),
    );
    let w = PASS_W.min((window.w - 48.0).max(260.0));
    let h = (PASS_TITLE_H
        + fields as f32 * (PASS_FIELD_H + PASS_FIELD_GAP)
        + PASS_ERROR_H
        + PASS_FOOTER_H)
        .min((window.h - 32.0).max(200.0));
    let panel = Rect::new(
        window.center_x() - w * 0.5,
        window.center_y() - h * 0.5,
        w,
        h,
    );
    let title = Rect::new(
        panel.x + PASS_PAD,
        panel.y + 10.0,
        (panel.w - PASS_PAD * 2.0).max(0.0),
        PASS_TITLE_H - 10.0,
    );
    let fields = (0..fields)
        .map(|index| {
            Rect::new(
                panel.x + PASS_PAD,
                panel.y
                    + PASS_TITLE_H
                    + index as f32 * (PASS_FIELD_H + PASS_FIELD_GAP),
                (panel.w - PASS_PAD * 2.0).max(0.0),
                PASS_FIELD_H,
            )
        })
        .collect();
    let error = Rect::new(
        panel.x + PASS_PAD,
        panel.bottom() - PASS_FOOTER_H - PASS_ERROR_H,
        (panel.w - PASS_PAD * 2.0).max(0.0),
        PASS_ERROR_H,
    );
    let submit = Rect::new(
        panel.right() - PASS_PAD - PASS_BUTTON_W,
        panel.bottom() - PASS_FOOTER_H + 14.0,
        PASS_BUTTON_W,
        PASS_BUTTON_H,
    );
    let cancel = Rect::new(
        submit.x - PASS_BUTTON_W - 8.0,
        submit.y,
        PASS_BUTTON_W,
        PASS_BUTTON_H,
    );
    PassGeom {
        panel,
        title,
        fields,
        error,
        cancel,
        submit,
    }
}

/// 设置项列表可以铺开的区域：从页头下沿到内容区底，左右留白按窗口宽度收窄。
fn rows_area(layout: &Layout) -> Rect {
    let pad = content_pad(layout);
    Rect::new(
        layout.content.x + pad,
        rows_top(layout),
        (layout.content.w - pad * 2.0).max(0.0),
        layout.content.bottom() - rows_top(layout),
    )
}

/// 内容区能完整显示多少行。
pub fn visible_rows(layout: &Layout) -> usize {
    widget::visible_rows(rows_area(layout).h, ROW_H)
}

pub fn row_rect(layout: &Layout, index: usize, scroll: f32) -> Rect {
    widget::row_rect(rows_area(layout), ROW_H, index, scroll)
}

/// 内容区左右留白。
///
/// 比页头那档内边距宽一档：设置项整组是一张卡片，卡片贴着窗口边缘会显得
/// 拥挤；窗口窄时按比例收窄，保证卡片始终放得下控件列。
pub fn content_pad(layout: &Layout) -> f32 {
    pad_for(layout.content.w)
}

/// 按内容区宽度算左右留白：窗口越窄留白越少，下限是一档 `PAD`。
fn pad_for(width: f32) -> f32 {
    Spacing::standard().lg.min(width * 0.08).max(PAD)
}

/// 行内控件区：右侧固定宽度、垂直居中。
pub fn control_rect(row: Rect) -> Rect {
    let width = CONTROL_W.min((row.w * 0.5).max(80.0));
    Rect::new(
        row.right() - width - 12.0,
        row.center_y() - 20.0,
        width,
        40.0,
    )
}

/// 滑块可点击的轨道区域（比控件区略窄，留出数值文字）。
///
/// 高度给到 32 是留给滑块竖条的活动余地：绘制层据此画出 16px 的胶囊轨道
/// 与 28px 的竖条滑块，点哪滑到哪的命中换算也用同一个矩形。
pub fn slider_track(control: Rect) -> Rect {
    Rect::new(control.x, control.center_y() - 16.0, control.w, 32.0)
}

/// 应用页每行右侧的「卸载」按钮。
///
/// 放在控件列的最右侧，与配置行的控件列对齐，扫一眼就能看出哪些行能卸载。
pub fn app_action_rect(row: Rect) -> Rect {
    let control = control_rect(row);
    let width = APP_ACTION_W.min(control.w);
    Rect::new(
        control.right() - width,
        control.center_y() - 16.0,
        width,
        32.0,
    )
}

/// 多选行展开的下拉菜单几何。
///
/// 菜单贴着控件右对齐展开：控件本身占一列，右对齐后菜单不会压到行标题；
/// 下方空间不够时翻到控件上方，始终整个落在内容区内。
#[derive(Clone, Debug, PartialEq)]
pub struct MenuGeom {
    pub panel: Rect,
    /// 每个选项一行，顺序与 `Kind::Choice` 的 options 一致。
    pub rows: Vec<Rect>,
}

/// 菜单内边距与行高。行高比设置行矮，菜单才显得紧凑。
pub const MENU_PAD: f32 = 6.0;
pub const MENU_ROW_H: f32 = 34.0;
/// 菜单最小宽度：中文选项三五个字，再窄就要省略号了。
pub const MENU_W_MIN: f32 = 168.0;

/// `anchor` 是展开菜单的控件区，`entries` 是选项数。
pub fn menu(anchor: Rect, entries: usize, window: Rect) -> MenuGeom {
    let w = anchor.w.max(MENU_W_MIN).min(window.w.max(MENU_W_MIN));
    let h = entries as f32 * MENU_ROW_H + MENU_PAD * 2.0;
    let x = (anchor.right() - w)
        .clamp(window.x, (window.right() - w).max(window.x));
    let below = anchor.bottom() + 4.0;
    let y = if below + h <= window.bottom() {
        below
    } else {
        (anchor.y - 4.0 - h).max(window.y)
    };
    let panel = Rect::new(x, y, w, h);
    let rows = (0..entries)
        .map(|index| {
            Rect::new(
                panel.x + MENU_PAD,
                panel.y + MENU_PAD + index as f32 * MENU_ROW_H,
                (panel.w - MENU_PAD * 2.0).max(0.0),
                MENU_ROW_H,
            )
        })
        .collect();
    MenuGeom { panel, rows }
}

/// 图片选择弹窗的几何。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickerGeom {
    pub panel: Rect,
    /// 文件列表区域。
    pub list: Rect,
    /// 「取消」按钮。
    pub close: Rect,
    /// 「上级目录」按钮：逐层往上浏览，直到能选电脑上任意位置的图。
    pub up: Rect,
}

/// `entries` 是待显示的文件数，弹窗按它收缩到最多 [`PICKER_ROWS`] 行。
pub fn picker(layout: &Layout, entries: usize) -> PickerGeom {
    let window = layout.window;
    let rows = entries.clamp(1, PICKER_ROWS);
    let w = PICKER_W.min((window.w - 48.0).max(240.0));
    let h = (PICKER_TITLE_H + rows as f32 * PICKER_ROW_H + PICKER_FOOTER_H)
        .min((window.h - 32.0).max(160.0));
    let panel = Rect::new(
        window.center_x() - w * 0.5,
        window.center_y() - h * 0.5,
        w,
        h,
    );
    let list_h = (panel.h - PICKER_TITLE_H - PICKER_FOOTER_H).max(0.0);
    let list = Rect::new(
        panel.x + 12.0,
        panel.y + PICKER_TITLE_H,
        (panel.w - 24.0).max(0.0),
        list_h,
    );
    let close = Rect::new(
        panel.x + 16.0,
        panel.bottom() - PICKER_FOOTER_H + 8.0,
        96.0,
        36.0,
    );
    let up = Rect::new(close.right() + 8.0, close.y, 96.0, close.h);
    PickerGeom {
        panel,
        list,
        close,
        up,
    }
}

pub fn picker_row(geom: &PickerGeom, index: usize, scroll: f32) -> Rect {
    Rect::new(
        geom.list.x,
        geom.list.y + index as f32 * PICKER_ROW_H - scroll * PICKER_ROW_H,
        geom.list.w,
        PICKER_ROW_H,
    )
}

/// 弹窗一次能显示多少行。
pub fn picker_visible(geom: &PickerGeom) -> usize {
    (geom.list.h / PICKER_ROW_H).floor().max(0.0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_side_switches() {
        let left = compute(1000.0, 700.0, false, 0);
        let right = compute(1000.0, 700.0, true, 0);
        // 侧栏是独立卡片，与窗口边缘留一段空白，内容区仍从侧栏宽度起算。
        assert_eq!(left.sidebar.x, SIDEBAR_MARGIN);
        assert_eq!(left.sidebar.right(), SIDEBAR_W - SIDEBAR_MARGIN);
        assert_eq!(left.content.x, SIDEBAR_W);
        assert_eq!(right.sidebar.x, 1000.0 - SIDEBAR_W + SIDEBAR_MARGIN);
        assert_eq!(right.sidebar.right(), 1000.0 - SIDEBAR_MARGIN);
        assert_eq!(right.content.x, 0.0);
        assert_eq!(right.content.right(), 1000.0 - SIDEBAR_W);
    }

    #[test]
    fn nav_scrolls_when_pages_overflow_one_column() {
        let layout = compute(940.0, 660.0, false, 0);
        let entries = crate::model::nav_entries(&vec![
            true;
            crate::model::NAV_GROUPS
                .len()
        ]);
        // 默认高度放不下全部分组与页面，必须留出可滚动余量。
        assert!(nav_max_scroll(&layout, &entries) > 0.0);
        let top = nav_geom(&layout, &entries, 0.0);
        let scrolled = nav_geom(&layout, &entries, 64.0);
        assert_eq!(top.rows.len(), entries.len());
        assert_eq!(scrolled.rows[0].y, top.rows[0].y - 64.0);
        // 滚到底时最后一行必须完整落在侧栏里。
        let bottom =
            nav_geom(&layout, &entries, nav_max_scroll(&layout, &entries));
        assert!(
            bottom.rows.last().unwrap().bottom()
                <= layout.sidebar.bottom() + 0.01
        );
        // 滚过头会被夹住，不会把整列滚出可视区。
        assert_eq!(
            nav_geom(&layout, &entries, 9999.0),
            nav_geom(&layout, &entries, nav_max_scroll(&layout, &entries))
        );
    }

    #[test]
    fn nav_scroll_for_brings_a_page_into_view() {
        let layout = compute(940.0, 660.0, false, 0);
        let entries = crate::model::nav_entries(&vec![
            true;
            crate::model::NAV_GROUPS
                .len()
        ]);
        let view = layout.sidebar.h - PAD * 2.0;
        assert_eq!(nav_scroll_for_page(&layout, &entries, 0), 0.0);
        let last = crate::model::PAGES.len() - 1;
        let scroll = nav_scroll_for_page(&layout, &entries, last);
        assert!(scroll > 0.0);
        let geom = nav_geom(&layout, &entries, scroll);
        let row = entries
            .iter()
            .position(|entry| entry.page == Some(last))
            .unwrap();
        assert!(geom.rows[row].y >= layout.sidebar.y + PAD - 0.01);
        assert!(
            geom.rows[row].bottom() <= layout.sidebar.y + PAD + view + 0.01
        );
        // 一列放得下时不需要滚动。
        let few = crate::model::nav_entries(&[true, false, false, false]);
        assert_eq!(nav_scroll_for_page(&layout, &few, 3), 0.0);
    }

    #[test]
    fn sidebar_head_stacks_profile_above_search() {
        let layout = compute(1000.0, 700.0, false, 0);
        // 头像行在最上，搜索框紧贴其下。
        assert_eq!(layout.profile.x, layout.sidebar.x + SIDEBAR_PAD);
        assert_eq!(layout.profile.y, layout.sidebar.y + SIDEBAR_PAD);
        assert_eq!(layout.profile.h, PROFILE_H);
        assert_eq!(
            layout.profile.right(),
            layout.sidebar.right() - SIDEBAR_PAD
        );
        assert_eq!(layout.profile.bottom() + SEARCH_GAP, layout.search.y);
        assert_eq!(layout.search.h, SEARCH_H);
        assert_eq!(layout.search.x, layout.profile.x);
        assert_eq!(layout.search.right(), layout.profile.right());
        // 头像坐在头像行左端，姓名与副标题在它右侧。
        assert_eq!(layout.avatar.x, layout.profile.x + PROFILE_INSET);
        assert_eq!(layout.avatar.center_y(), layout.profile.center_y());
        assert!(layout
            .profile
            .contains(layout.avatar.center_x(), layout.avatar.center_y()));
        let (name, detail) = profile_text(&layout);
        assert!(name.x > layout.avatar.right());
        assert!(detail.y > name.y);
        assert!(name.right() <= layout.profile.right());
        // 导航列表紧接在搜索框下方，只隔一段固定留白。
        assert_eq!(nav_top(&layout), layout.search.bottom() + SEARCH_GAP);
        // 导航项与头部用同一档内边距，左边线才对得齐。
        let entries = crate::model::nav_entries(&[true, true, true, true]);
        let geom = nav_geom(&layout, &entries, 0.0);
        assert_eq!(geom.rows[0].x, layout.search.x);
        assert_eq!(geom.rows[0].right(), layout.search.right());
    }

    #[test]
    fn narrow_window_hides_sidebar() {
        let layout = compute(560.0, 500.0, false, 0);
        assert_eq!(layout.sidebar.w, 0.0);
        assert_eq!(layout.content.x, 0.0);
        assert_eq!(layout.content.w, 560.0);
    }

    #[test]
    fn rows_and_controls_line_up() {
        let layout = compute(1000.0, 700.0, false, 0);
        let first = row_rect(&layout, 0, 0.0);
        let second = row_rect(&layout, 1, 0.0);
        assert_eq!(second.y - first.y, ROW_H);
        let control = control_rect(first);
        assert_eq!(control.right(), first.right() - 12.0);
        assert!(control.w <= CONTROL_W);
        let scrolled = row_rect(&layout, 2, 1.0);
        assert_eq!(scrolled.y, first.y + ROW_H);
        assert!(visible_rows(&layout) >= 5);
    }

    #[test]
    fn gallery_pushes_rows_down() {
        let plain = compute(1000.0, 700.0, false, 0);
        let gallery = compute(1000.0, 700.0, false, 6);
        assert!(plain.gallery.is_none());
        let g = gallery.gallery.unwrap();
        assert_eq!(g.tiles, 6);
        assert!(g.tile_w <= TILE_W_MAX && g.tile_h <= g.tile_w);
        let first = row_rect(&gallery, 0, 0.0);
        assert!(first.y >= g.grid.bottom());
        assert!(visible_rows(&gallery) >= 2);
        // 磁贴互不重叠，且都落在网格内。
        for index in 0..6 {
            let rect = tile_rect(&gallery, index).unwrap();
            assert!(g.grid.contains(rect.x, rect.y));
            assert!(g.grid.contains(rect.right() - 0.5, rect.bottom() - 0.5));
        }
        assert!(tile_rect(&gallery, 6).is_none());
    }

    #[test]
    fn close_button_sits_in_header_corner() {
        let layout = compute(1000.0, 700.0, false, 0);
        assert!(layout.header.contains(layout.close.x, layout.close.y));
        assert!(layout
            .header
            .contains(layout.close.right() - 0.5, layout.close.bottom() - 0.5));
        assert_eq!(layout.close.right(), 1000.0 - PAD);
        assert_eq!(layout.close.w, CLOSE_SIZE);
        // 页头标题要给关闭按钮让位，不能被压在下面。
        assert!(layout.close.x > layout.content.x);
    }

    #[test]
    fn app_action_button_stays_inside_control_column() {
        let layout = compute(1000.0, 700.0, false, 0);
        let row = row_rect(&layout, 0, 0.0);
        let control = control_rect(row);
        let action = app_action_rect(row);
        assert_eq!(action.right(), control.right());
        assert!(action.w <= control.w);
        assert!(row.contains(action.center_x(), action.center_y()));
    }

    #[test]
    fn menu_flips_above_when_no_room_below() {
        let window = Rect::new(0.0, 100.0, 800.0, 400.0);
        let low = Rect::new(600.0, 460.0, 180.0, 40.0);
        let geom = menu(low, 3, window);
        assert!(geom.panel.bottom() <= window.bottom());
        assert!(geom.panel.y < low.y);
        assert_eq!(geom.rows.len(), 3);
        let high = Rect::new(600.0, 120.0, 180.0, 40.0);
        let geom = menu(high, 3, window);
        assert!(geom.panel.y >= high.bottom());
    }

    #[test]
    fn grouped_nav_inserts_gaps_between_groups() {
        let layout = compute(940.0, 660.0, false, 0);
        // 只展开第一组：它是分组头 + 组内页项，其余各组只留一个分组头。
        // 下标都按分组当前的实际页数算，别写死数字——组里加一页这个测试
        // 就该自动跟着挪，而不是靠人手改常量。
        let groups = crate::model::NAV_GROUPS;
        let len0 = crate::model::group_pages(&groups[0]).len();
        let head0 = 0;
        let head1 = 1 + len0;
        let head2 = head1 + 1 + crate::model::group_pages(&groups[1]).len();
        let mut expanded = vec![false; groups.len()];
        expanded[0] = true;
        let entries = crate::model::nav_entries(&expanded);
        let geom = nav_geom(&layout, &entries, 0.0);
        // 收起的组也照样保留行（只是高度为 0）：行序不能跳，抽屉才有中间态。
        assert_eq!(geom.rows.len(), entries.len());
        assert_eq!(
            geom.pages.len(),
            entries.iter().filter(|entry| entry.page.is_some()).count(),
            "分组头不占高亮位"
        );
        // 组内首尾相接，只有换组时多留一段空白。
        assert_eq!(
            geom.rows[head0 + 1].y,
            geom.rows[head0].bottom() + NAV_ITEM_GAP,
            "分组头与组内页项要贴着"
        );
        assert_eq!(
            geom.rows[head1].y,
            geom.rows[len0].bottom() + NAV_GROUP_GAP,
            "换组时要多留一段空白"
        );
        // 收起的分组行高为 0，不会在列里留下任何空隙。
        assert_eq!(
            geom.rows[head1 + 1].h,
            0.0,
            "收起组的页项高度必须为 0"
        );
        assert_eq!(
            geom.rows[head2].y,
            geom.rows[head1].bottom() + NAV_GROUP_GAP,
            "收起组之后下一组仍然只隔一段组间距"
        );
        // 组内首尾行决定圆角大小：首行上边、末行下边用大圆角。
        assert_eq!(nav_group_edges(&entries, head0), (true, false));
        assert_eq!(nav_group_edges(&entries, head0 + 1), (false, false));
        assert_eq!(nav_group_edges(&entries, len0), (false, true));
        // 收起的分组只剩分组头，它既是首行也是末行，四角都该是大的。
        assert_eq!(nav_group_edges(&entries, head1), (true, true));
    }

    #[test]
    fn user_card_keeps_avatar_and_buttons_inside() {
        let layout = compute(1000.0, 700.0, false, 0);
        let geom = user(&layout);
        assert!(geom.card.w > 0.0);
        assert!(geom.card.contains(geom.avatar.x, geom.avatar.y));
        assert!(geom
            .card
            .contains(geom.avatar.right() - 0.5, geom.avatar.bottom() - 0.5));
        for button in [geom.avatar_button, geom.password_button] {
            assert!(geom.card.contains(button.x, button.y));
            assert!(button.right() <= geom.card.right() + 0.01);
            assert!(button.bottom() <= geom.card.bottom() + 0.01);
        }
        assert!(geom.password_button.x > geom.avatar_button.right());
        // 按钮与卡片下边要留白，贴着边线的按钮看着像被裁掉了。
        for button in [geom.avatar_button, geom.password_button] {
            assert!(button.bottom() <= geom.card.bottom() - 12.0);
        }
        // 头像与文字块都以卡片中心为轴，纵向不能一边挤一边空。
        assert!((geom.avatar.center_y() - geom.card.center_y()).abs() < 1.0);
        assert!(geom.info_top > geom.card.bottom());
        let second = user_info_row(&layout, 1);
        let first = user_info_row(&layout, 0);
        assert_eq!(second.y - first.y, USER_INFO_H);
        assert!(first.y >= geom.card.bottom());
    }

    #[test]
    fn password_dialog_fits_window_and_stacks_fields() {
        let layout = compute(1000.0, 700.0, false, 0);
        let geom = password_dialog(&layout, 3);
        assert!(geom.panel.w > 0.0 && geom.panel.h > 0.0);
        assert!(geom.panel.y >= layout.header.y);
        assert!(geom.panel.bottom() <= layout.window.bottom());
        assert_eq!(geom.fields.len(), 3);
        assert_eq!(
            geom.fields[1].y - geom.fields[0].y,
            PASS_FIELD_H + PASS_FIELD_GAP
        );
        for field in &geom.fields {
            assert!(geom.panel.contains(field.x, field.y));
            assert!(field.right() <= geom.panel.right() + 0.01);
        }
        assert!(geom.cancel.right() < geom.submit.x);
        assert!(geom.submit.bottom() <= geom.panel.bottom());
        assert!(geom.error.bottom() <= geom.submit.y);
    }

    #[test]
    fn picker_shrinks_to_entries() {
        let layout = compute(1000.0, 700.0, false, 6);
        let few = picker(&layout, 2);
        let many = picker(&layout, 20);
        assert!(few.panel.h < many.panel.h);
        assert!(many.panel.h <= 700.0);
        assert_eq!(picker_visible(&many), PICKER_ROWS);
        assert!(many.close.bottom() <= many.panel.bottom());
        let first = picker_row(&many, 0, 0.0);
        let second = picker_row(&many, 1, 0.0);
        assert_eq!(second.y - first.y, PICKER_ROW_H);
    }
}