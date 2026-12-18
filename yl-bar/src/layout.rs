//! 三段式状态栏的几何：左、中、右三块内容矩形，纯计算不碰画布。
//!
//! 中岛里再切一刀：工作区胶囊在前、时钟在后；右岛里再切一刀：托盘图标在前、
//! 电池在后；左岛同样一切两段：应用标题在前、已打开窗口的胶囊在后。所有子
//! 矩形都算在这里，绘制与命中测试共用同一份结果。

use yl_ui::geom::Rect;
use yl_ui::Spacing;

/// 岛屿之间的最小间隙。
pub const ISLAND_GAP: f32 = 6.0;
/// 岛屿内左右留白，与卡片内边距同档。
pub const ISLAND_PAD: f32 = Spacing::standard().card_pad();
/// 工作区胶囊之间的间隙。
pub const PILL_GAP: f32 = 4.0;
/// 工作区胶囊内左右留白。
pub const PILL_PAD: f32 = 8.0;
/// 工作区胶囊与时钟之间的间隙。
pub const CLOCK_GAP: f32 = 10.0;
/// 标题与窗口胶囊之间的间隙。
pub const TITLE_GAP: f32 = 10.0;
/// 窗口胶囊里关闭按钮的边长。
pub const CLOSE_SIZE: f32 = 12.0;
/// 应用图标与关闭按钮之间的间隙。
pub const CLOSE_GAP: f32 = 4.0;
/// 关闭按钮命中区向外扩出的量：按钮本身只有 12 像素，不放大很难点中。
const CLOSE_HIT_PAD: f32 = 3.0;
/// 左岛最多占表面宽度的比例：再宽就会挤到中岛。
const LEFT_SHARE: f32 = 0.40;
/// 托盘图标之间的间隙。
pub const TRAY_GAP: f32 = 10.0;
/// 胶囊高度占状态栏高度的比例：比岛屿略矮，形成内嵌的层次。
const PILL_HEIGHT_SHARE: f32 = 0.72;
/// 胶囊高度的上下限，避免状态栏过矮时胶囊糊成一团。
const PILL_HEIGHT_MIN: f32 = 18.0;
const PILL_HEIGHT_MAX: f32 = 30.0;

/// 一帧里各段的自然宽度，由绘制层按文本实测后传进来。
///
/// 几何只吃宽度，不关心内容是什么，因此可以脱离字体引擎单独测试。
#[derive(Clone, Copy, Debug)]
pub struct Content<'a> {
    pub title_w: f32,
    pub clock_w: f32,
    /// 每个工作区胶囊的宽度。
    pub pills: &'a [f32],
    /// 每个窗口胶囊的宽度。
    pub windows: &'a [f32],
    /// 每个托盘图标的宽度。
    pub icons: &'a [f32],
    pub battery_w: f32,
    /// 当前激活的工作区下标：放不下时以它为中心截取窗口。
    pub focus: usize,
    /// 当前聚焦的窗口下标：左岛放不下时同样以它为中心截取。
    pub window_focus: usize,
}

/// 一帧状态栏的布局结果。
///
/// `left` / `center` / `right` 是**内容**矩形，左右已经让出内边距；
/// 岛屿背景由 [`island_rect`] 反推，整条式背景直接用 [`surface`](Self::surface)。
#[derive(Clone, Debug, PartialEq)]
pub struct BarLayout {
    pub surface: Rect,
    /// 左岛内容：标题加窗口胶囊的合框。
    pub left: Rect,
    /// 左岛里的标题部分。
    pub title: Rect,
    /// 中岛内容：工作区胶囊加时钟的合框。
    pub center: Rect,
    /// 中岛里的时钟部分；没有工作区时与 `center` 重合。
    pub clock: Rect,
    pub right: Rect,
    /// 右岛里的电池部分；托盘图标全部排布在它左侧。
    pub battery: Rect,
    /// 工作区胶囊，按显示顺序排列。
    pub pills: Vec<Rect>,
    /// 第一个胶囊对应的工作区下标；胶囊过多时前面会被截掉。
    pub pill_start: usize,
    /// 窗口胶囊，按显示顺序排列。
    pub windows: Vec<Rect>,
    /// 每个窗口胶囊右侧的关闭按钮，与 `windows` 一一对应。
    pub window_close: Vec<Rect>,
    /// 第一个胶囊对应的窗口下标；放不下时前面会被截掉。
    pub window_start: usize,
    /// 托盘图标，按模块顺序排列。
    pub icons: Vec<Rect>,
}

impl BarLayout {
    /// 按内容宽度排布三段：左右贴边、中间居中，中岛不与两侧重叠。
    pub fn compute(surface: Rect, pad: f32, content: Content<'_>) -> Self {
        let icons_w = row_width(content.icons, TRAY_GAP);
        // 图标与电量之间才需要间隙：没有电量时右岛就只剩一排图标。
        let icons_gap = gap_for(
            content.icons.is_empty() || content.battery_w == 0.0,
            TRAY_GAP,
        );
        let right_w = icons_w + icons_gap + content.battery_w;
        let right = Rect::new(
            surface.right() - pad - right_w,
            surface.y,
            right_w,
            surface.h,
        );

        // 左岛：标题在前、窗口胶囊在后，总宽封顶在 LEFT_SHARE，
        // 免得窗口一多就把中岛挤走。
        let windows_gap = gap_for(content.windows.is_empty(), TITLE_GAP);
        let budget =
            (surface.w * LEFT_SHARE - content.title_w - windows_gap).max(0.0);
        let (window_start, windows) =
            fit_pills(content.windows, budget, content.window_focus);
        let windows_w = row_width(&windows, PILL_GAP);
        let left_w = content.title_w
            + gap_for(windows.is_empty(), TITLE_GAP)
            + windows_w;
        let left = Rect::new(surface.x + pad, surface.y, left_w, surface.h);
        let title = Rect::new(left.x, left.y, content.title_w, left.h);

        // 中岛可用宽度：两侧岛屿之外，各留一份间隙。
        let available = right.x - left.right() - ISLAND_GAP * 2.0;
        let (pill_start, pills) = fit_pills(
            content.pills,
            available - content.clock_w - CLOCK_GAP,
            content.focus,
        );
        let pills_w = row_width(&pills, PILL_GAP);
        let clock_gap = gap_for(pills.is_empty(), CLOCK_GAP);
        let center_w = pills_w + clock_gap + content.clock_w;
        let center = center_rect(surface, center_w, left.right(), right.x);

        let pill_h = (surface.h * PILL_HEIGHT_SHARE)
            .clamp(PILL_HEIGHT_MIN, PILL_HEIGHT_MAX);
        let pill_y = center.y + (center.h - pill_h) * 0.5;
        let mut pills_rects = Vec::with_capacity(pills.len());
        let mut x = center.x;
        for width in &pills {
            pills_rects.push(Rect::new(x, pill_y, *width, pill_h));
            x += *width + PILL_GAP;
        }

        let clock = Rect::new(
            center.x + pills_w + clock_gap,
            center.y,
            content.clock_w,
            center.h,
        );

        let mut windows_rects = Vec::with_capacity(windows.len());
        let mut close_rects = Vec::with_capacity(windows.len());
        let mut x = title.right() + gap_for(windows.is_empty(), TITLE_GAP);
        let close_side = CLOSE_SIZE.min(pill_h - 6.0).max(1.0);
        for width in &windows {
            let rect = Rect::new(x, pill_y, *width, pill_h);
            windows_rects.push(rect);
            close_rects.push(Rect::new(
                rect.right() - PILL_PAD - close_side,
                rect.center_y() - close_side * 0.5,
                close_side,
                close_side,
            ));
            x += *width + PILL_GAP;
        }

        let mut icons_rects = Vec::with_capacity(content.icons.len());
        let mut x = right.x;
        for width in content.icons {
            icons_rects.push(Rect::new(x, right.y, *width, right.h));
            x += *width + TRAY_GAP;
        }
        let battery = Rect::new(
            right.x + icons_w + icons_gap,
            right.y,
            content.battery_w,
            right.h,
        );

        Self {
            surface,
            left,
            title,
            center,
            clock,
            right,
            battery,
            pills: pills_rects,
            pill_start,
            windows: windows_rects,
            window_close: close_rects,
            window_start,
            icons: icons_rects,
        }
    }
}

/// 状态栏上可点击的区域。
///
/// 区域与反馈动画的槽位一一对应，命中测试和绘制都按同一份几何走，
/// 因此不会出现「看得到高亮但点不动」的错位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    /// 左岛：应用标题，点击唤起启动器。
    Title,
    /// 左岛的窗口胶囊，点击聚焦该窗口。
    Window(usize),
    /// 窗口胶囊右侧的关闭按钮，点击关闭该窗口。
    WindowClose(usize),
    /// 中岛的工作区胶囊，点击切换工作区。
    Workspace(usize),
    /// 中岛的时钟，点击唤起日历。
    Clock,
    /// 右岛的托盘图标，点击唤起快捷设置。
    Tray(usize),
    /// 右岛的电量，点击唤起快捷设置。
    Battery,
}

/// 命中某个区域。
///
/// 胶囊与图标落在岛屿内部，必须先判，否则会被岛屿整体吞掉。
pub fn hit(layout: &BarLayout, pad: f32, x: f32, y: f32) -> Option<Region> {
    // 关闭按钮压在胶囊内部，必须先判，否则永远只会命中整块胶囊。
    for (index, rect) in layout.window_close.iter().enumerate() {
        let target = Rect::new(
            rect.x - CLOSE_HIT_PAD,
            rect.y - CLOSE_HIT_PAD,
            rect.w + CLOSE_HIT_PAD * 2.0,
            rect.h + CLOSE_HIT_PAD * 2.0,
        );
        if target.contains(x, y) {
            return Some(Region::WindowClose(layout.window_start + index));
        }
    }
    for (index, rect) in layout.windows.iter().enumerate() {
        if rect.contains(x, y) {
            return Some(Region::Window(layout.window_start + index));
        }
    }
    for (index, rect) in layout.pills.iter().enumerate() {
        if rect.contains(x, y) {
            return Some(Region::Workspace(layout.pill_start + index));
        }
    }
    for (index, rect) in layout.icons.iter().enumerate() {
        if rect.contains(x, y) {
            return Some(Region::Tray(index));
        }
    }
    if island_rect(layout.left, pad).contains(x, y) {
        Some(Region::Title)
    } else if island_rect(layout.center, pad).contains(x, y) {
        Some(Region::Clock)
    } else if layout.right.w > 0.0
        && island_rect(layout.right, pad).contains(x, y)
    {
        // 右岛一个图标都没有时整块不画，也就不该可点。
        Some(Region::Battery)
    } else {
        None
    }
}

/// 时钟岛屿的脏区，`(x, y, 宽, 高)`。
///
/// 秒级时钟每秒只改时钟文字，其它像素完全不变；把脏区收窄到这块岛屿，
/// 合成器就只需要重合成一小条，而不是整条状态栏。`margin` 用来盖住岛屿
/// 圆角与投影的溢出。
pub fn clock_damage(layout: &BarLayout, margin: f32) -> (i32, i32, i32, i32) {
    let rect = island_rect(layout.center, ISLAND_PAD);
    let x = (rect.x - margin).floor().max(0.0) as i32;
    let y = (rect.y - margin).floor().max(0.0) as i32;
    let right = (rect.right() + margin).ceil().max(0.0) as i32;
    let bottom = (rect.bottom() + margin).ceil().max(0.0) as i32;
    (x, y, (right - x).max(1), (bottom - y).max(1))
}

/// 两块脏区的并集，用来同时覆盖新旧两帧的时钟岛屿。
pub fn union_damage(
    a: (i32, i32, i32, i32),
    b: (i32, i32, i32, i32),
) -> (i32, i32, i32, i32) {
    let x = a.0.min(b.0);
    let y = a.1.min(b.1);
    let right = (a.0 + a.2).max(b.0 + b.2);
    let bottom = (a.1 + a.3).max(b.1 + b.3);
    (x, y, (right - x).max(1), (bottom - y).max(1))
}

/// 内容矩形向左右各扩出一份内边距，得到岛屿背景。
pub fn island_rect(content: Rect, pad: f32) -> Rect {
    Rect::new(content.x - pad, content.y, content.w + pad * 2.0, content.h)
}

/// 一排子项的总宽：各宽度之和加上项间间隙。
fn row_width(widths: &[f32], gap: f32) -> f32 {
    let sum: f32 = widths.iter().sum();
    match widths.is_empty() {
        true => 0.0,
        false => sum + gap * (widths.len() - 1) as f32,
    }
}

/// 有内容时才需要的间隙，空列表时不该留下空白。
fn gap_for(empty: bool, gap: f32) -> f32 {
    match empty {
        true => 0.0,
        false => gap,
    }
}

/// 按可用宽度截取胶囊窗口，返回（起始下标，各胶囊宽度）。
///
/// 全部放得下就整排显示；放不下时以激活项为中心向两侧扩张，保证当前
/// 工作区一定看得见，剩下的宁可少显示也不挤进右岛。
fn fit_pills(widths: &[f32], max: f32, focus: usize) -> (usize, Vec<f32>) {
    if widths.is_empty() {
        return (0, Vec::new());
    }
    if row_width(widths, PILL_GAP) <= max {
        return (0, widths.to_vec());
    }
    let focus = focus.min(widths.len() - 1);
    if widths[focus] > max {
        // 连一个胶囊都放不下时干脆不显示，免得压到右岛。
        return (0, Vec::new());
    }
    let mut start = focus;
    let mut end = focus + 1;
    let mut used = widths[focus];
    loop {
        let mut progressed = false;
        if end < widths.len() {
            let next = used + PILL_GAP + widths[end];
            if next <= max {
                used = next;
                end += 1;
                progressed = true;
            }
        }
        if start > 0 {
            let next = used + PILL_GAP + widths[start - 1];
            if next <= max {
                used = next;
                start -= 1;
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    (start, widths[start..end].to_vec())
}

/// 中岛尽量居中；空间不够时贴住左岛，保证间隙不被吃掉。
fn center_rect(
    surface: Rect,
    width: f32,
    left_edge: f32,
    right_edge: f32,
) -> Rect {
    let ideal = surface.x + (surface.w - width) * 0.5;
    let min_x = left_edge + ISLAND_GAP;
    let max_x = right_edge - ISLAND_GAP - width;
    let x = match max_x >= min_x {
        true => ideal.clamp(min_x, max_x),
        false => min_x,
    };
    Rect::new(x, surface.y, width, surface.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface() -> Rect {
        Rect::new(0.0, 0.0, 400.0, 32.0)
    }

    fn content(
        pills: &'static [f32],
        icons: &'static [f32],
    ) -> Content<'static> {
        Content {
            title_w: 60.0,
            clock_w: 50.0,
            pills,
            windows: &[],
            icons,
            battery_w: 60.0,
            focus: 0,
            window_focus: 0,
        }
    }

    fn plain() -> BarLayout {
        BarLayout::compute(surface(), 12.0, content(&[], &[]))
    }

    /// 宽屏表面：左岛额度够放两个窗口胶囊。
    fn wide_surface() -> Rect {
        Rect::new(0.0, 0.0, 800.0, 32.0)
    }

    /// 窗口胶囊的实际宽度：两段内边距 + 图标 + 关闭按钮。
    fn chip() -> f32 {
        PILL_PAD * 2.0 + 18.0 + CLOSE_GAP + CLOSE_SIZE
    }

    /// 胶囊里图标那一格的中心。
    ///
    /// 关闭按钮占住胶囊右端，胶囊正中落在两者之间的间隙上，命中测试会先
    /// 命中关闭按钮，所以点图标要往左偏一点。
    fn icon_center(rect: Rect) -> (f32, f32) {
        (rect.x + PILL_PAD + 9.0, rect.center_y())
    }

    #[test]
    fn center_is_centered_when_there_is_room() {
        let layout = plain();
        assert_eq!(layout.center.center_x(), 200.0);
    }

    #[test]
    fn islands_stay_flush_with_edges() {
        let layout = plain();
        assert_eq!(island_rect(layout.left, 12.0).x, 0.0);
        assert_eq!(island_rect(layout.right, 12.0).right(), 400.0);
    }

    #[test]
    fn hit_maps_islands_to_regions() {
        let layout = plain();
        let left = island_rect(layout.left, 12.0);
        assert_eq!(
            hit(&layout, 12.0, left.center_x(), left.center_y()),
            Some(Region::Title)
        );
        let center = island_rect(layout.center, 12.0);
        assert_eq!(
            hit(&layout, 12.0, center.center_x(), center.center_y()),
            Some(Region::Clock)
        );
        let right = island_rect(layout.right, 12.0);
        assert_eq!(
            hit(&layout, 12.0, right.center_x(), right.center_y()),
            Some(Region::Battery)
        );
        // 表面之外不命中任何区域。
        assert_eq!(hit(&layout, 12.0, 200.0, -1.0), None);
    }

    #[test]
    fn pills_sit_inside_center_and_are_hittable() {
        let layout =
            BarLayout::compute(surface(), 12.0, content(&[24.0, 24.0], &[]));
        assert_eq!(layout.pills.len(), 2);
        assert_eq!(layout.pills[0].x, layout.center.x);
        assert_eq!(layout.pills[1].x, layout.pills[0].right() + PILL_GAP);
        // 胶囊必须整块落在中岛内容框内。
        assert!(layout.pills[1].right() <= layout.clock.x);
        assert_eq!(
            hit(
                &layout,
                12.0,
                layout.pills[0].center_x(),
                layout.pills[0].center_y()
            ),
            Some(Region::Workspace(0))
        );
        assert_eq!(
            hit(
                &layout,
                12.0,
                layout.pills[1].center_x(),
                layout.pills[1].center_y()
            ),
            Some(Region::Workspace(1))
        );
    }

    #[test]
    fn pills_are_truncated_instead_of_pushing_into_right_island() {
        // 可用宽度远小于 12 个胶囊，只能留前面几个。
        let widths = [40.0; 12];
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Content {
                title_w: 120.0,
                clock_w: 50.0,
                pills: &widths,
                windows: &[],
                icons: &[],
                battery_w: 60.0,
                focus: 0,
                window_focus: 0,
            },
        );
        assert!(layout.pills.len() < widths.len());
        assert!(layout.center.right() <= layout.right.x - ISLAND_GAP);
        for pill in &layout.pills {
            assert!(pill.right() <= layout.center.right());
        }
    }

    #[test]
    fn active_pill_stays_visible_when_pills_overflow() {
        let widths = [40.0; 12];
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Content {
                title_w: 120.0,
                clock_w: 50.0,
                pills: &widths,
                windows: &[],
                icons: &[],
                battery_w: 60.0,
                focus: 11,
                window_focus: 0,
            },
        );
        assert!(layout.pill_start > 0);
        // 激活项必须落在窗口内，并且整块可点。
        assert!(layout.pill_start <= 11);
        assert!(11 < layout.pill_start + layout.pills.len());
        let last = layout.pills.last().unwrap();
        assert_eq!(
            hit(&layout, 12.0, last.center_x(), last.center_y()),
            Some(Region::Workspace(11))
        );
    }

    #[test]
    fn icons_sit_left_of_battery() {
        let layout =
            BarLayout::compute(surface(), 12.0, content(&[], &[16.0, 16.0]));
        assert_eq!(layout.icons.len(), 2);
        assert_eq!(layout.icons[0].x, layout.right.x);
        assert_eq!(layout.icons[1].x, layout.icons[0].right() + TRAY_GAP);
        assert_eq!(layout.battery.x, layout.icons[1].right() + TRAY_GAP);
        assert_eq!(
            hit(
                &layout,
                12.0,
                layout.icons[0].center_x(),
                layout.icons[0].center_y()
            ),
            Some(Region::Tray(0))
        );
    }

    #[test]
    fn no_battery_means_no_extra_gap() {
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Content {
                title_w: 60.0,
                clock_w: 50.0,
                pills: &[],
                windows: &[],
                icons: &[16.0],
                battery_w: 0.0,
                focus: 0,
                window_focus: 0,
            },
        );
        assert_eq!(layout.right.w, 16.0);
        assert_eq!(layout.battery.w, 0.0);
    }

    #[test]
    fn empty_right_island_is_not_hittable() {
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Content {
                title_w: 60.0,
                clock_w: 50.0,
                pills: &[],
                windows: &[],
                icons: &[],
                battery_w: 0.0,
                focus: 0,
                window_focus: 0,
            },
        );
        assert_eq!(layout.right.w, 0.0);
        assert_eq!(hit(&layout, 12.0, 396.0, 16.0), None);
    }

    #[test]
    fn windows_sit_right_of_title_and_are_hittable() {
        let layout = BarLayout::compute(
            wide_surface(),
            12.0,
            Content {
                title_w: 60.0,
                clock_w: 50.0,
                pills: &[],
                windows: &[chip(), chip()],
                icons: &[],
                battery_w: 60.0,
                focus: 0,
                window_focus: 0,
            },
        );
        assert_eq!(layout.windows.len(), 2);
        assert_eq!(layout.title.x, layout.left.x);
        assert_eq!(layout.windows[0].x, layout.title.right() + TITLE_GAP);
        assert_eq!(layout.windows[1].x, layout.windows[0].right() + PILL_GAP);
        let (x, y) = icon_center(layout.windows[1]);
        assert_eq!(hit(&layout, 12.0, x, y), Some(Region::Window(1)));
    }

    #[test]
    fn close_button_sits_inside_the_chip_and_is_hittable() {
        let layout = BarLayout::compute(
            wide_surface(),
            12.0,
            Content {
                title_w: 60.0,
                clock_w: 50.0,
                pills: &[],
                windows: &[chip(), chip()],
                icons: &[],
                battery_w: 60.0,
                focus: 0,
                window_focus: 0,
            },
        );
        assert_eq!(layout.window_close.len(), layout.windows.len());
        for (close, window) in layout.window_close.iter().zip(&layout.windows) {
            // 关闭按钮必须整块落在胶囊里，否则会盖到下一格或左岛边缘。
            assert!(close.right() <= window.right());
            assert!(close.x >= window.x + PILL_PAD + 18.0);
        }
        let close = layout.window_close[1];
        assert_eq!(
            hit(&layout, 12.0, close.center_x(), close.center_y()),
            Some(Region::WindowClose(1))
        );
    }

    #[test]
    fn windows_never_squeeze_the_center_island() {
        // 十六个窗口远超左岛额度，必须截断而不是把中岛挤到右边。
        let widths = [chip(); 16];
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Content {
                title_w: 60.0,
                clock_w: 50.0,
                pills: &[24.0, 24.0],
                windows: &widths,
                icons: &[],
                battery_w: 60.0,
                focus: 0,
                window_focus: 0,
            },
        );
        assert!(layout.windows.len() < widths.len());
        assert!(layout.left.right() <= layout.center.x - ISLAND_GAP);
        for rect in &layout.windows {
            assert!(rect.right() <= layout.left.right());
        }
        assert!(layout.center.right() <= layout.right.x - ISLAND_GAP);
    }

    #[test]
    fn focused_window_stays_visible_when_chips_overflow() {
        let widths = [chip(); 16];
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Content {
                title_w: 60.0,
                clock_w: 50.0,
                pills: &[],
                windows: &widths,
                icons: &[],
                battery_w: 60.0,
                focus: 0,
                window_focus: 15,
            },
        );
        assert!(layout.window_start > 0);
        assert!(15 < layout.window_start + layout.windows.len());
        let last = *layout.windows.last().unwrap();
        let (x, y) = icon_center(last);
        assert_eq!(hit(&layout, 12.0, x, y), Some(Region::Window(15)));
    }

    #[test]
    fn center_keeps_gap_to_side_islands() {
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Content {
                title_w: 170.0,
                clock_w: 60.0,
                pills: &[],
                windows: &[],
                icons: &[],
                battery_w: 60.0,
                focus: 0,
                window_focus: 0,
            },
        );
        assert_eq!(layout.center.x, layout.left.right() + ISLAND_GAP);
        assert!(layout.center.right() <= layout.right.x - ISLAND_GAP);
    }
}
