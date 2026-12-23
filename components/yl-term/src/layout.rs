//! 标签条与窗格树的几何。
//!
//! 这里只推导矩形与命中，不碰画布、不碰 PTY：标签该多宽、窗格怎么切、
//! 点落在哪个按钮上，全是纯函数，因此可以脱离图形环境逐条断言。

use yl_ui::Rect;

/// 标签条距标题栏左边缘的留白。
pub const STRIP_PAD: f32 = 8.0;
/// 标签按钮高度。
pub const TAB_H: f32 = 30.0;
/// 标签按钮的最小 / 最大宽度：太窄放不下省略号，太宽会挤掉别的标签。
pub const TAB_MIN: f32 = 96.0;
pub const TAB_MAX: f32 = 216.0;
/// 标签之间的缝。
pub const TAB_GAP: f32 = 4.0;
/// 标签内的文字留白。
pub const TAB_PAD: f32 = 10.0;
/// 标签内叉号的边长，以及叉号与文字的缝。
pub const TAB_CLOSE: f32 = 16.0;
pub const TAB_CLOSE_GAP: f32 = 6.0;
/// 右侧图标按钮的边长与间隔。
pub const ICON: f32 = 28.0;
pub const ICON_GAP: f32 = 2.0;
/// 窗格之间的缝。
pub const GAP: f32 = 6.0;
/// 窗格边框到正文之间的内边距。文字紧贴边框会显得「溢出」，留一圈呼吸位。
pub const PANE_PAD: f32 = 6.0;

/// 窗格边框以内、真正放格子的区域。
///
/// 边框画在窗格矩形上，正文必须往里缩一圈，否则首列字会压住左边框、
/// 末行字会压住下边框。窗格窄到放不下两边留白时按一半收缩，避免负尺寸。
pub fn content(rect: Rect) -> Rect {
    let pad = PANE_PAD
        .min((rect.w * 0.5).max(0.0))
        .min((rect.h * 0.5).max(0.0));
    rect.shrink(pad)
}

/// 标签条上的一个可点目标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarHit {
    /// 标签本体：切换标签。
    Tab(usize),
    /// 标签上的叉号：关闭标签。
    TabClose(usize),
    /// 加号：新建标签。
    Add,
    /// 左右分割。
    SplitRow,
    /// 上下分割。
    SplitColumn,
    /// 关闭当前窗格：拆分出来的窗格靠它退出，不必一直拆下去。
    ClosePane,
}

/// 标签条的几何。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Strip {
    /// 每个标签的矩形，顺序与标签顺序一致；装不下的标签是零矩形。
    pub tabs: Vec<Rect>,
    /// 每个标签的叉号矩形，下标与 `tabs` 对齐。
    pub closes: Vec<Rect>,
    pub add: Rect,
    pub split_row: Rect,
    pub split_column: Rect,
    /// 关闭窗格按钮：紧跟在两个拆分按钮之后，拆出来的窗格从这里关掉。
    pub close_pane: Rect,
    /// 实际可见的标签下标区间。
    pub visible: std::ops::Range<usize>,
}

impl Strip {
    /// 命中测试；落在标签条之外返回 `None`。
    ///
    /// 叉号排在标签之前：叉号压在标签右端，先判叉号才不会被「切换标签」吃掉。
    pub fn hit(&self, x: f32, y: f32) -> Option<BarHit> {
        for (index, rect) in self.tabs.iter().enumerate() {
            if rect.w <= 0.0 {
                continue;
            }
            if self.closes[index].expand(4.0).contains(x, y) {
                return Some(BarHit::TabClose(index));
            }
            if rect.contains(x, y) {
                return Some(BarHit::Tab(index));
            }
        }
        if self.add.contains(x, y) {
            return Some(BarHit::Add);
        }
        if self.split_row.contains(x, y) {
            return Some(BarHit::SplitRow);
        }
        if self.split_column.contains(x, y) {
            return Some(BarHit::SplitColumn);
        }
        if self.close_pane.contains(x, y) {
            return Some(BarHit::ClosePane);
        }
        None
    }
}

/// 反馈进度集里某个目标占的下标。
///
/// 标签在前、固定按钮在中、叉号在后，这样标签数量变化时固定按钮的下标只
/// 整体平移，不会和标签的下标撞车。
pub fn feedback_index(hit: BarHit, count: usize) -> usize {
    match hit {
        BarHit::Tab(index) => index,
        BarHit::Add => count,
        BarHit::SplitRow => count + 1,
        BarHit::SplitColumn => count + 2,
        BarHit::ClosePane => count + 3,
        BarHit::TabClose(index) => count + 4 + index,
    }
}

/// 反馈进度集需要的槽位数。
pub fn feedback_slots(count: usize) -> usize {
    count * 2 + 4
}

/// 标签的自然宽度：文字宽度 + 两侧留白 + 叉号。
pub fn tab_width(label: f32) -> f32 {
    label + TAB_PAD * 2.0 + TAB_CLOSE + TAB_CLOSE_GAP
}

/// 由标题栏矩形推导标签条几何。
///
/// `limit` 是标签条的右边界。标签从左往右自然排布，三个图标按钮紧跟在最后
/// 一个标签之后（加号在前，两个拆分按钮在它右边），这样「新建标签」就落在
/// 标签旁边，鼠标不用横跨整个标题栏。装不下时先等比压窄到最小宽度，仍然装
/// 不下就只显示能装下的那几个，并保证 `active` 那个始终可见，和浏览器标签栏
/// 的行为一致。
pub fn strip(bar: Rect, limit: f32, widths: &[f32], active: usize) -> Strip {
    let count = widths.len();
    let h = TAB_H.min(bar.h).max(0.0);
    let y = bar.y + (bar.h - h) * 0.5;
    let left = bar.x + STRIP_PAD;
    let icon_y = y + (h - ICON) * 0.5;

    let group = ICON * 4.0 + ICON_GAP * 3.0;
    let avail = (limit - left).max(0.0);
    let icons_gap = if count > 0 { TAB_GAP } else { 0.0 };
    let tab_room = (avail - group - icons_gap).max(0.0);
    let gap_total = TAB_GAP * count.saturating_sub(1) as f32;
    let budget = (tab_room - gap_total).max(0.0);

    let natural: Vec<f32> = widths
        .iter()
        .map(|width| width.clamp(TAB_MIN, TAB_MAX))
        .collect();
    let natural_total: f32 = natural.iter().sum();
    let mut sized: Vec<f32> = if natural_total <= budget {
        natural
    } else {
        let scale = budget / natural_total;
        natural
            .iter()
            .map(|width| (width * scale).max(TAB_MIN))
            .collect()
    };

    let total: f32 = sized.iter().sum::<f32>() + gap_total;
    let mut visible = 0..count;
    if total > tab_room + 0.5 {
        let fit = ((tab_room + TAB_GAP) / (TAB_MIN + TAB_GAP)).floor() as usize;
        let fit = fit.max(1).min(count);
        let start = if active >= fit { active + 1 - fit } else { 0 };
        visible = start..(start + fit).min(count);
        let width = if fit == 1 {
            TAB_MIN.min(tab_room)
        } else {
            TAB_MIN
        };
        sized = sized.iter().map(|_| width).collect();
    }

    let mut out = Strip {
        visible: visible.clone(),
        ..Strip::default()
    };

    let mut x = left;
    for (index, width) in sized.iter().enumerate() {
        if !visible.contains(&index) {
            out.tabs.push(Rect::default());
            out.closes.push(Rect::default());
            continue;
        }
        let rect = Rect::new(x, y, *width, h);
        out.closes.push(Rect::new(
            rect.right() - TAB_PAD - TAB_CLOSE,
            y + (h - TAB_CLOSE) * 0.5,
            TAB_CLOSE,
            TAB_CLOSE,
        ));
        out.tabs.push(rect);
        x += *width + TAB_GAP;
    }

    let icon_x = if visible.is_empty() { left } else { x };
    out.add = Rect::new(icon_x, icon_y, ICON, ICON);
    out.split_row = Rect::new(icon_x + ICON + ICON_GAP, icon_y, ICON, ICON);
    out.split_column =
        Rect::new(icon_x + (ICON + ICON_GAP) * 2.0, icon_y, ICON, ICON);
    out.close_pane =
        Rect::new(icon_x + (ICON + ICON_GAP) * 3.0, icon_y, ICON, ICON);
    out
}

/// 窗格的切分方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Split {
    /// 左右并排，中间一条竖缝。
    Row,
    /// 上下堆叠，中间一条横缝。
    Column,
}

/// 焦点移动方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

/// 窗格树：叶子是窗格编号，内部节点是切分。
///
/// 用树而不是「网格」表达切分，是因为拆出来的窗格还可以继续拆：左边上下两个、
/// 右边一个，这类布局只有树能自然表示。
#[derive(Clone, Debug, PartialEq)]
enum Node {
    Leaf(u64),
    Split {
        split: Split,
        first: Box<Node>,
        second: Box<Node>,
    },
}

/// 一个标签页里的窗格布局。
#[derive(Clone, Debug, PartialEq)]
pub struct Tree {
    root: Node,
}

impl Tree {
    pub fn leaf(id: u64) -> Self {
        Self {
            root: Node::Leaf(id),
        }
    }

    /// 所有窗格编号，顺序为「先第一块、再第二块」，与绘制顺序一致。
    pub fn leaves(&self) -> Vec<u64> {
        let mut out = Vec::new();
        collect(&self.root, &mut out);
        out
    }

    /// 把 `target` 换成「原来的它 + 新的 `id`」，返回是否找到目标。
    pub fn split(&mut self, target: u64, split: Split, id: u64) -> bool {
        split_at(&mut self.root, target, split, id)
    }

    /// 摘掉一个叶子，让它的兄弟顶替父节点。
    ///
    /// 只剩一个窗格时拒绝删除并返回 `false`：最后一个窗格的关闭语义是
    /// 「关掉整个标签页」，由调用方决定。
    pub fn remove(&mut self, target: u64) -> bool {
        if self.leaves().len() <= 1 {
            return false;
        }
        let root = std::mem::replace(&mut self.root, Node::Leaf(target));
        let (root, found) = prune(root, target);
        self.root = root;
        found
    }

    /// 每个窗格的矩形，`gap` 是相邻窗格之间的缝。
    pub fn rects(&self, area: Rect, gap: f32) -> Vec<(u64, Rect)> {
        let mut out = Vec::new();
        place(&self.root, area, gap, &mut out);
        out
    }
}

fn collect(node: &Node, out: &mut Vec<u64>) {
    match node {
        Node::Leaf(id) => out.push(*id),
        Node::Split { first, second, .. } => {
            collect(first, out);
            collect(second, out);
        }
    }
}

fn split_at(node: &mut Node, target: u64, split: Split, id: u64) -> bool {
    match node {
        Node::Leaf(leaf) if *leaf == target => {
            let old = std::mem::replace(node, Node::Leaf(id));
            *node = Node::Split {
                split,
                first: Box::new(old),
                second: Box::new(Node::Leaf(id)),
            };
            true
        }
        Node::Leaf(_) => false,
        Node::Split { first, second, .. } => {
            split_at(first, target, split, id)
                || split_at(second, target, split, id)
        }
    }
}

fn prune(node: Node, target: u64) -> (Node, bool) {
    let Node::Split {
        split,
        first,
        second,
    } = node
    else {
        return (node, false);
    };
    if matches!(*first, Node::Leaf(id) if id == target) {
        return (*second, true);
    }
    if matches!(*second, Node::Leaf(id) if id == target) {
        return (*first, true);
    }
    let (new_first, found) = prune(*first, target);
    if found {
        return (
            Node::Split {
                split,
                first: Box::new(new_first),
                second,
            },
            true,
        );
    }
    let (new_second, found) = prune(*second, target);
    (
        Node::Split {
            split,
            first: Box::new(new_first),
            second: Box::new(new_second),
        },
        found,
    )
}

fn place(node: &Node, area: Rect, gap: f32, out: &mut Vec<(u64, Rect)>) {
    match node {
        Node::Leaf(id) => out.push((*id, area)),
        Node::Split {
            split,
            first,
            second,
        } => match split {
            Split::Row => {
                let usable = (area.w - gap).max(0.0);
                let head = usable * 0.5;
                place(first, Rect::new(area.x, area.y, head, area.h), gap, out);
                place(
                    second,
                    Rect::new(
                        area.x + head + gap,
                        area.y,
                        usable - head,
                        area.h,
                    ),
                    gap,
                    out,
                );
            }
            Split::Column => {
                let usable = (area.h - gap).max(0.0);
                let head = usable * 0.5;
                place(first, Rect::new(area.x, area.y, area.w, head), gap, out);
                place(
                    second,
                    Rect::new(
                        area.x,
                        area.y + head + gap,
                        area.w,
                        usable - head,
                    ),
                    gap,
                    out,
                );
            }
        },
    }
}

/// 指定方向上最近的邻居窗格。
///
/// 先要求「整体落在目标的那一侧」，再取缝隙最小的；缝隙相同时取重叠最多的，
/// 这样 2x2 布局里从左上往右走会稳定地落到右上，而不是右上和右下随便挑一个。
pub fn neighbor(rects: &[(u64, Rect)], target: u64, dir: Dir) -> Option<u64> {
    let (_, from) = rects.iter().find(|(id, _)| *id == target)?;
    let mut best: Option<(f32, f32, u64)> = None;
    for (id, rect) in rects {
        if *id == target {
            continue;
        }
        let (distance, overlap) = match dir {
            Dir::Left | Dir::Right => {
                let overlap = (from.bottom().min(rect.bottom())
                    - from.y.max(rect.y))
                .max(0.0);
                let distance = match dir {
                    Dir::Left => from.x - rect.right(),
                    _ => rect.x - from.right(),
                };
                (distance, overlap)
            }
            Dir::Up | Dir::Down => {
                let overlap = (from.right().min(rect.right())
                    - from.x.max(rect.x))
                .max(0.0);
                let distance = match dir {
                    Dir::Up => from.y - rect.bottom(),
                    _ => rect.y - from.bottom(),
                };
                (distance, overlap)
            }
        };
        if distance < -0.5 || overlap <= 0.0 {
            continue;
        }
        let better = match best {
            None => true,
            Some((best_distance, best_overlap, _)) => {
                distance < best_distance - 0.5
                    || ((distance - best_distance).abs() <= 0.5
                        && overlap > best_overlap)
            }
        };
        if better {
            best = Some((distance, overlap, *id));
        }
    }
    best.map(|(_, _, id)| id)
}

/// 右键菜单的宽度、每一项的高度、卡片四周的内边距。
///
/// 菜单项是「复制 / 粘贴 / 全选 / 清屏」这类短词，比文件管理器那套窄一档，
/// 贴着指针弹出来不会挡住太多正文。
pub const MENU_W: f32 = 128.0;
pub const MENU_ITEM_H: f32 = 32.0;
pub const MENU_PAD: f32 = 6.0;
/// 菜单与窗口边缘至少留出的距离，靠近边缘时向内收。
pub const MENU_MARGIN: f32 = 8.0;

/// 右键菜单的几何：卡片 + 每一项的矩形。
#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub card: Rect,
    pub items: Vec<Rect>,
}

/// 在指针落点摆一个 `count` 项的菜单。
///
/// 指针靠右时菜单往左收、靠下时往上翻，保证整块都留在窗口里——否则最后
/// 一项会落到窗口外，看得见却点不到。
pub fn menu(bounds: Rect, anchor: (f32, f32), count: usize) -> Menu {
    let w = MENU_W.min((bounds.w - MENU_MARGIN * 2.0).max(0.0));
    let h = MENU_PAD * 2.0 + MENU_ITEM_H * count as f32;
    let max_x = (bounds.right() - w - MENU_MARGIN).max(bounds.x + MENU_MARGIN);
    let x = anchor.0.min(max_x).max(bounds.x + MENU_MARGIN);
    // 纵向同理：先试指针下方，放不下就翻到上方；两边都放不下（窗口太矮）
    // 时按窗口底边收，宁可盖住指针也不让菜单跑到窗口外。
    let min_y = bounds.y + MENU_MARGIN;
    let max_y = (bounds.bottom() - MENU_MARGIN - h).max(min_y);
    let y = if anchor.1 + h <= max_y {
        anchor.1
    } else {
        anchor.1 - h
    };
    let y = y.min(max_y).max(min_y);
    let card = Rect::new(x, y, w, h);
    let mut items = Vec::with_capacity(count);
    for index in 0..count {
        items.push(Rect::new(
            card.x + MENU_PAD,
            card.y + MENU_PAD + index as f32 * MENU_ITEM_H,
            (w - MENU_PAD * 2.0).max(0.0),
            MENU_ITEM_H,
        ));
    }
    Menu { card, items }
}

/// 命中菜单里的第几项。
pub fn menu_at(menu: &Menu, x: f32, y: f32) -> Option<usize> {
    menu.items.iter().position(|rect| rect.contains(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar() -> Rect {
        Rect::new(0.0, 0.0, 900.0, 56.0)
    }

    #[test]
    fn pane_content_is_inset_from_the_border() {
        let rect = Rect::new(10.0, 10.0, 100.0, 60.0);
        let inner = content(rect);
        assert_eq!(inner.x, rect.x + PANE_PAD);
        assert_eq!(inner.y, rect.y + PANE_PAD);
        assert_eq!(inner.right(), rect.right() - PANE_PAD);
        assert_eq!(inner.bottom(), rect.bottom() - PANE_PAD);
        // 窗格窄到放不下两边留白时按最短边的一半收缩，绝不出现负尺寸。
        let tiny = content(Rect::new(0.0, 0.0, 4.0, 2.0));
        assert_eq!(tiny.w, 2.0);
        assert_eq!(tiny.h, 0.0);
    }

    #[test]
    fn icons_follow_the_last_tab() {
        let widths = [150.0];
        let strip = strip(bar(), 850.0, &widths, 0);
        assert_eq!(strip.tabs[0].w, 150.0);
        assert_eq!(strip.tabs[0].x, STRIP_PAD);
        assert_eq!(strip.visible, 0..1);
        // 加号紧跟在标签之后，两个拆分按钮与关窗格按钮排在它右边，整组不越界。
        assert_eq!(strip.add.x, strip.tabs[0].right() + TAB_GAP);
        assert!(strip.add.x < strip.split_row.x);
        assert!(strip.split_row.x < strip.split_column.x);
        assert!(strip.split_column.x < strip.close_pane.x);
        assert!(strip.close_pane.right() <= 850.0);
    }

    #[test]
    fn icons_move_right_as_tabs_are_added() {
        let widths = [150.0, 150.0];
        let strip = strip(bar(), 850.0, &widths, 1);
        assert_eq!(strip.add.x, strip.tabs[1].right() + TAB_GAP);
    }

    #[test]
    fn tabs_shrink_to_minimum_before_hiding() {
        let widths = [200.0; 10];
        let strip = strip(bar(), 850.0, &widths, 0);
        for rect in &strip.tabs {
            if rect.w <= 0.0 {
                continue;
            }
            assert!(rect.w >= TAB_MIN - 0.01);
            assert!(rect.w <= TAB_MAX + 0.01);
        }
    }

    #[test]
    fn overflowing_strip_keeps_active_tab_visible() {
        let widths = [200.0; 40];
        let active = 39;
        let strip = strip(bar(), 850.0, &widths, active);
        assert!(strip.visible.contains(&active));
        assert!(strip.visible.len() < widths.len());
        assert!(strip.tabs[active].w > 0.0);
        assert!(strip.tabs[active].right() <= strip.add.x);
        assert!(strip.close_pane.right() <= 850.0 + 0.01);
    }

    #[test]
    fn hit_prefers_close_over_tab() {
        let widths = [150.0];
        let strip = strip(bar(), 850.0, &widths, 0);
        let close = strip.closes[0];
        assert_eq!(
            strip.hit(close.center_x(), close.center_y()),
            Some(BarHit::TabClose(0))
        );
        assert_eq!(
            strip.hit(strip.tabs[0].x + 20.0, strip.tabs[0].center_y()),
            Some(BarHit::Tab(0))
        );
        assert_eq!(
            strip.hit(strip.add.center_x(), strip.add.center_y()),
            Some(BarHit::Add)
        );
        assert_eq!(
            strip.hit(strip.split_row.center_x(), strip.split_row.center_y()),
            Some(BarHit::SplitRow)
        );
        assert_eq!(
            strip.hit(
                strip.split_column.center_x(),
                strip.split_column.center_y()
            ),
            Some(BarHit::SplitColumn)
        );
        assert_eq!(
            strip.hit(strip.close_pane.center_x(), strip.close_pane.center_y()),
            Some(BarHit::ClosePane)
        );
        assert_eq!(strip.hit(400.0, 28.0), None);
    }

    #[test]
    fn feedback_slots_fit_every_target() {
        for count in 1..8 {
            let slots = feedback_slots(count);
            let mut highest = 0;
            for index in 0..count {
                highest =
                    highest.max(feedback_index(BarHit::Tab(index), count));
                highest =
                    highest.max(feedback_index(BarHit::TabClose(index), count));
            }
            highest = highest
                .max(feedback_index(BarHit::Add, count))
                .max(feedback_index(BarHit::SplitRow, count))
                .max(feedback_index(BarHit::SplitColumn, count))
                .max(feedback_index(BarHit::ClosePane, count));
            assert!(highest < slots);
        }
    }

    #[test]
    fn split_row_puts_two_panes_side_by_side() {
        let mut tree = Tree::leaf(1);
        assert!(tree.split(1, Split::Row, 2));
        let rects = tree.rects(Rect::new(0.0, 0.0, 200.0, 100.0), GAP);
        assert_eq!(rects.len(), 2);
        let (_, first) = rects[0];
        let (_, second) = rects[1];
        assert!(first.right() <= second.x);
        assert_eq!(first.h, 100.0);
        assert_eq!(second.right(), 200.0);
        assert_eq!(tree.leaves(), vec![1, 2]);
    }

    #[test]
    fn split_column_stacks_and_fills_the_area() {
        let mut tree = Tree::leaf(1);
        tree.split(1, Split::Column, 2);
        let rects = tree.rects(Rect::new(0.0, 0.0, 200.0, 100.0), GAP);
        let (_, first) = rects[0];
        let (_, second) = rects[1];
        assert!(first.bottom() <= second.y);
        assert_eq!(second.bottom(), 100.0);
        assert_eq!(first.w, 200.0);
    }

    #[test]
    fn nested_split_still_fills_the_area() {
        let mut tree = Tree::leaf(1);
        tree.split(1, Split::Row, 2);
        assert!(tree.split(1, Split::Column, 3));
        let rects = tree.rects(Rect::new(0.0, 0.0, 400.0, 200.0), GAP);
        assert_eq!(rects.len(), 3);
        assert_eq!(tree.leaves(), vec![1, 3, 2]);
        for (_, rect) in &rects {
            assert!(rect.w > 0.0 && rect.h > 0.0);
        }
    }

    #[test]
    fn remove_promotes_the_sibling() {
        let mut tree = Tree::leaf(1);
        tree.split(1, Split::Row, 2);
        assert!(tree.remove(2));
        assert_eq!(tree.leaves(), vec![1]);
        let rects = tree.rects(Rect::new(0.0, 0.0, 200.0, 100.0), GAP);
        assert_eq!(rects, vec![(1, Rect::new(0.0, 0.0, 200.0, 100.0))]);
    }

    #[test]
    fn last_pane_cannot_be_removed() {
        let mut tree = Tree::leaf(7);
        assert!(!tree.remove(7));
        assert_eq!(tree.leaves(), vec![7]);
    }

    #[test]
    fn remove_from_nested_tree_keeps_the_rest() {
        let mut tree = Tree::leaf(1);
        tree.split(1, Split::Row, 2);
        tree.split(2, Split::Column, 3);
        assert!(tree.remove(1));
        let mut leaves = tree.leaves();
        leaves.sort_unstable();
        assert_eq!(leaves, vec![2, 3]);
    }

    #[test]
    fn neighbor_follows_the_grid() {
        let area = Rect::new(0.0, 0.0, 200.0, 100.0);
        let mut tree = Tree::leaf(1);
        tree.split(1, Split::Row, 2);
        let rects = tree.rects(area, GAP);
        assert_eq!(neighbor(&rects, 1, Dir::Right), Some(2));
        assert_eq!(neighbor(&rects, 2, Dir::Left), Some(1));
        assert_eq!(neighbor(&rects, 1, Dir::Left), None);
    }

    #[test]
    fn neighbor_prefers_the_aligned_pane() {
        let mut tree = Tree::leaf(1);
        tree.split(1, Split::Row, 2);
        tree.split(2, Split::Column, 3);
        let rects = tree.rects(Rect::new(0.0, 0.0, 200.0, 100.0), GAP);
        assert_eq!(neighbor(&rects, 1, Dir::Right), Some(2));
        assert_eq!(neighbor(&rects, 3, Dir::Left), Some(1));
        assert_eq!(neighbor(&rects, 3, Dir::Up), Some(2));
    }

    #[test]
    fn menu_opens_at_the_pointer_and_stays_inside() {
        let bounds = Rect::new(0.0, 0.0, 900.0, 560.0);
        let opened = menu(bounds, (200.0, 100.0), 4);
        assert_eq!(opened.card.x, 200.0);
        assert_eq!(opened.card.y, 100.0);
        assert_eq!(opened.items.len(), 4);
        assert_eq!(
            opened.card.h,
            MENU_PAD * 2.0 + MENU_ITEM_H * 4.0,
            "卡片高度要容下四项"
        );
        // 贴着右下角弹出来时向内收，最后一项不会掉到窗口外。
        let corner = menu(bounds, (899.0, 559.0), 4);
        assert!(corner.card.right() <= bounds.right() - MENU_MARGIN);
        assert!(corner.card.bottom() <= bounds.bottom() - MENU_MARGIN);
        assert!(corner.card.y >= bounds.y + MENU_MARGIN);
        // 每一项都落在卡片里，且自上而下排开。
        for (index, item) in corner.items.iter().enumerate() {
            assert!(corner.card.contains(item.center_x(), item.center_y()));
            if index > 0 {
                assert!(item.y > corner.items[index - 1].y);
            }
        }
    }

    #[test]
    fn menu_hit_testing_picks_the_item_under_the_pointer() {
        let opened = menu(Rect::new(0.0, 0.0, 900.0, 560.0), (40.0, 40.0), 4);
        for (index, item) in opened.items.iter().enumerate() {
            assert_eq!(
                menu_at(&opened, item.center_x(), item.center_y()),
                Some(index)
            );
        }
        assert_eq!(menu_at(&opened, opened.card.right() + 20.0, 40.0), None);
        assert_eq!(menu_at(&opened, 40.0, opened.card.bottom() + 20.0), None);
    }
}
