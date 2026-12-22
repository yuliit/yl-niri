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
/// 网格单元格尺寸。
pub const CELL_W: f32 = 112.0;
pub const CELL_H: f32 = 104.0;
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
/// 地址栏所在行的高度；地址条本身比这一行略矮，上下留出呼吸。
pub const ADDRESS_H: f32 = 44.0;
/// 地址条的高度。
pub const ADDRESS_BAR_H: f32 = 32.0;

/// 一屏的矩形切分。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub toolbar: Rect,
    /// 返回、前进、上一级三个工具按钮。
    pub back: Rect,
    pub forward: Rect,
    pub up: Rect,
    /// 右上角关闭按钮。
    pub close: Rect,
    /// 右上角的四个操作按钮：新建、重命名、删除、显示隐藏项。
    pub new_folder: Rect,
    pub rename: Rect,
    pub delete: Rect,
    pub hidden: Rect,
    /// 搜索框。
    pub search: Rect,
    /// 工具栏下方的地址条，展示当前目录的完整路径。
    pub address: Rect,
    /// 侧栏；侧栏关闭时宽高为 0。
    pub sidebar: Rect,
    /// 条目区。
    pub content: Rect,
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
    // 地址条独占工具栏下面的一行，内容区因此从更低的 y 起算。
    let body_y = TOOLBAR_H + ADDRESS_H;
    let body_h = (status.y - body_y).max(0.0);
    let body = Rect::new(0.0, body_y, width, body_h);

    let (sidebar_rect, content) = if sidebar && width > SIDEBAR_W + 320.0 {
        let (side, rest) = body.split_left(SIDEBAR_W);
        (side, rest)
    } else {
        (Rect::new(0.0, body_y, 0.0, 0.0), body)
    };

    let button = 36.0;
    let cy = TOOLBAR_H * 0.5;
    // 左侧先让出「图标 + 标题」的位置，导航按钮紧接其后。
    let nav_x = CHROME_PAD + TITLE_SLOT;
    let back = Rect::new(nav_x, cy - button * 0.5, button, button);
    let forward = Rect::new(back.right() + GAP, back.y, button, button);
    let up = Rect::new(forward.right() + GAP, back.y, button, button);
    let search_x = up.right() + GAP * 2.0;
    let close = Rect::new(
        (width - CHROME_PAD - CLOSE_SIZE).max(0.0),
        (cy - CLOSE_SIZE * 0.5).max(0.0),
        CLOSE_SIZE,
        CLOSE_SIZE,
    );
    // 操作按钮从关闭键往左排，搜索框吃掉剩下的宽度。
    let hidden =
        Rect::new(close.x - GAP - button, cy - button * 0.5, button, button);
    let delete = Rect::new(hidden.x - GAP - button, hidden.y, button, button);
    let rename = Rect::new(delete.x - GAP - button, hidden.y, button, button);
    let new_folder =
        Rect::new(rename.x - GAP - button, hidden.y, button, button);
    let search_w = (new_folder.x - GAP * 2.0 - search_x).max(60.0);
    let search = Rect::new(search_x, cy - 18.0, search_w, 36.0);
    let address = Rect::new(
        CHROME_PAD,
        TOOLBAR_H + (ADDRESS_H - ADDRESS_BAR_H) * 0.5,
        (width - CHROME_PAD * 2.0).max(0.0),
        ADDRESS_BAR_H,
    );

    Layout {
        toolbar,
        back,
        forward,
        up,
        close,
        new_folder,
        rename,
        delete,
        hidden,
        search,
        address,
        sidebar: sidebar_rect,
        content,
        status,
        dialog: dialog(width, height),
    }
}

/// 地址栏文案：把路径拆成段用 ` › ` 连接，过长时从头部省略。
///
/// 只保留尾部的原因是：深层目录里真正有信息量的是最后几级，
/// 砍掉 `/home/user` 比砍掉 `Downloads` 更有用。
pub fn breadcrumb(path: &Path, max_chars: usize) -> String {
    use std::path::Component;
    let mut segments: Vec<String> = Vec::new();
    let mut rooted = false;
    for component in path.components() {
        match component {
            Component::RootDir => rooted = true,
            Component::Normal(name) => {
                segments.push(name.to_string_lossy().into_owned())
            }
            _ => {}
        }
    }
    let build = |skip: usize, ellipsis: bool| -> String {
        let mut parts: Vec<String> = Vec::new();
        if rooted {
            parts.push(match ellipsis {
                true => String::from("…"),
                false => String::from("/"),
            });
        } else if ellipsis {
            parts.push(String::from("…"));
        }
        parts.extend(segments.iter().skip(skip).cloned());
        parts.join(" › ")
    };
    let full = build(0, false);
    if full.chars().count() <= max_chars || segments.len() <= 1 {
        return full;
    }
    for skip in 1..segments.len() {
        let candidate = build(skip, true);
        if candidate.chars().count() <= max_chars {
            return candidate;
        }
    }
    build(segments.len() - 1, true)
}

/// 命中右上角关闭按钮（含外扩命中区）。
pub fn close_at(layout: &Layout, x: f32, y: f32) -> bool {
    chrome::hits_close(layout.close, x, y)
}

/// 工具栏空白处与地址条是否是拖动把手。
///
/// 无边框窗口没有服务端标题栏：工具栏里按钮之间的空隙、以及整条地址条
/// 都不响应点击，可以当作拖动把手；按钮与关闭键上必须排除，否则
/// 「点按钮」会变成「拖窗口」。
pub fn title_at(layout: &Layout, x: f32, y: f32) -> bool {
    if layout.address.contains(x, y) {
        return true;
    }
    if !layout.toolbar.contains(x, y) || close_at(layout, x, y) {
        return false;
    }
    [
        layout.back,
        layout.forward,
        layout.up,
        layout.new_folder,
        layout.rename,
        layout.delete,
        layout.hidden,
        layout.search,
    ]
    .iter()
    .all(|rect| !rect.contains(x, y))
}

/// 侧栏里的一个位置。
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub label: &'static str,
    pub path: PathBuf,
}

/// 常用位置。只保留真实存在的目录，避免点进去就报错。
pub fn places(home: &Path) -> Vec<Place> {
    let mut list = Vec::new();
    let candidates: [(&'static str, PathBuf); 8] = [
        ("主目录", home.to_path_buf()),
        ("文档", home.join("Documents")),
        ("下载", home.join("Downloads")),
        ("图片", home.join("Pictures")),
        ("音乐", home.join("Music")),
        ("视频", home.join("Videos")),
        ("桌面", home.join("Desktop")),
        ("根目录", PathBuf::from("/")),
    ];
    for (label, path) in candidates {
        if path.exists() {
            list.push(Place { label, path });
        }
    }
    list
}

/// 侧栏每个位置对应的矩形。
pub fn place_rects(layout: &Layout, count: usize) -> Vec<Rect> {
    let mut rects = Vec::with_capacity(count);
    let mut y = layout.sidebar.y + PAD;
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

/// 列表行可以铺开的区域：内容区左右留一档内边距，顶部也留一档。
fn list_area(layout: &Layout) -> Rect {
    Rect::new(
        layout.content.x + PAD,
        layout.content.y + PAD,
        (layout.content.w - PAD * 2.0).max(0.0),
        layout.content.h - PAD,
    )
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
    let y = layout.content.y + PAD + row as f32 * CELL_H - scroll * CELL_H;
    let x = layout.content.x + PAD + column as f32 * CELL_W;
    Rect::new(x, y, CELL_W - GAP, CELL_H - GAP)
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
    fn toolbar_and_address_are_drag_handles() {
        let layout = compute(1000.0, 640.0, true);
        // 地址条整条可拖动。
        assert!(title_at(
            &layout,
            layout.address.center_x(),
            layout.address.center_y()
        ));
        // 工具按钮与关闭键上不能拖动，否则点它们会变成拖窗口。
        let close = layout.close;
        assert!(!title_at(&layout, close.center_x(), close.center_y()));
        let back = layout.back;
        assert!(!title_at(&layout, back.center_x(), back.center_y()));
        let search = layout.search;
        assert!(!title_at(&layout, search.center_x(), search.center_y()));
        // 内容区不是拖动区。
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
    fn rows_follow_scroll() {
        let layout = compute(1000.0, 640.0, false);
        let first = row_rect(&layout, 0, 0.0);
        let third = row_rect(&layout, 2, 0.0);
        assert_eq!(third.y - first.y, ROW_H * 2.0);
        let scrolled = row_rect(&layout, 2, 1.0);
        assert_eq!(scrolled.y, third.y - ROW_H);
        assert_eq!(
            visible_rows(&layout),
            ((layout.content.h - PAD) / ROW_H) as usize
        );
    }

    #[test]
    fn action_buttons_sit_left_of_close() {
        let layout = compute(1000.0, 640.0, true);
        assert!(layout.new_folder.right() < layout.rename.x);
        assert!(layout.rename.right() < layout.delete.x);
        assert!(layout.delete.right() < layout.hidden.x);
        assert!(layout.hidden.right() < layout.close.x);
        assert!(layout.search.right() <= layout.new_folder.x);
        for rect in [
            layout.new_folder,
            layout.rename,
            layout.delete,
            layout.hidden,
        ] {
            assert!(layout.toolbar.contains(rect.center_x(), rect.center_y()));
            assert_eq!(rect.h, 36.0);
        }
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
    fn address_bar_sits_between_toolbar_and_content() {
        let layout = compute(1000.0, 640.0, true);
        assert!(layout.address.y >= layout.toolbar.bottom());
        assert!(layout.address.bottom() <= layout.content.y);
        assert_eq!(layout.address.x, CHROME_PAD);
        assert!((layout.address.right() - (1000.0 - CHROME_PAD)).abs() < 1e-6);
        assert_eq!(layout.content.y, TOOLBAR_H + ADDRESS_H);
        assert_eq!(layout.sidebar.y, layout.content.y);
    }

    #[test]
    fn breadcrumb_joins_segments_and_drops_the_head() {
        let path = Path::new("/home/user/Downloads");
        assert_eq!(breadcrumb(path, 100), "/ › home › user › Downloads");
        assert_eq!(breadcrumb(path, 14), "… › Downloads");
        assert_eq!(breadcrumb(Path::new("/"), 10), "/");
        assert_eq!(breadcrumb(Path::new("/home"), 10), "/ › home");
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