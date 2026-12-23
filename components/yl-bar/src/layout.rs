//! 状态栏的几何：沿主轴分成「起始组」「时钟」「末端组」三块内容矩形，纯计算不碰画布。
//!
//! 横向（顶 / 底）时起始组贴左、末端组贴右，时钟居中；竖向（左 / 右）时起始组
//! 贴上、末端组贴下，时钟居中。起始组里依次是「开始按钮 → 工作区胶囊 → 窗口
//! 胶囊」，末端组里依次是「状态图标 → 电量」。时钟单独占中段：读数在屏幕正中，
//! 视线不必往角落找，两端各一组也让中段互不挤压。
//!
//! 所有子矩形都算在这里，绘制与命中测试共用同一份结果。

use yl_ui::geom::Rect;
use yl_ui::Spacing;

/// 两组之间的最小间隙。
pub const ISLAND_GAP: f32 = 6.0;
/// 组内沿主轴方向的留白，与卡片内边距同档。
pub const ISLAND_PAD: f32 = Spacing::standard().card_pad();
/// 工作区胶囊之间的间隙。
pub const PILL_GAP: f32 = 4.0;
/// 工作区胶囊内沿主轴方向的留白。
pub const PILL_PAD: f32 = 8.0;
/// 开始按钮与后面内容之间的间隙。
pub const TITLE_GAP: f32 = 10.0;
/// 起始组里工作区胶囊最多占的份额，剩下的留给窗口胶囊。
const PILL_SHARE: f32 = 0.75;
/// 托盘图标之间的间隙。
pub const TRAY_GAP: f32 = 10.0;
/// 胶囊横截尺寸占状态栏横截尺寸的比例：比整条略矮，形成内嵌的层次。
const PILL_CROSS_SHARE: f32 = 0.72;
/// 胶囊横截尺寸的上下限，避免状态栏过窄时胶囊糊成一团。
const PILL_CROSS_MIN: f32 = 18.0;
const PILL_CROSS_MAX: f32 = 30.0;
/// 工作区胶囊的横截尺寸。
///
/// 状态图标的墨迹统一高 13px（16px 外框里的安全区），胶囊是实心块，比
/// 描边图标显眼，所以直接取墨迹高度：两者视觉上一样高，胶囊不会显得更粗。
/// 未选中胶囊按 2/3 缩短后仍有约 19px 宽，明显是横的。
pub const PILL_CROSS: f32 = 13.0;

/// 主轴方向：横向条（顶 / 底）与竖向条（左 / 右）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

impl Axis {
    pub fn is_vertical(self) -> bool {
        matches!(self, Axis::Vertical)
    }
}

/// 一帧里各段的自然长度，由绘制层按文本实测后传进来。
///
/// 几何只吃长度，不关心内容是什么，因此可以脱离字体引擎单独测试。
#[derive(Clone, Copy, Debug)]
pub struct Content<'a> {
    /// 开始按钮占的长度。
    pub start_w: f32,
    pub clock_w: f32,
    /// 每个工作区胶囊的长度。
    pub pills: &'a [f32],
    /// 每个窗口胶囊的长度。
    pub windows: &'a [f32],
    /// 每个托盘图标的长度。
    pub icons: &'a [f32],
    pub battery_w: f32,
    /// 当前激活的工作区下标：放不下时以它为中心截取。
    pub focus: usize,
    /// 当前聚焦的窗口下标：放不下时同样以它为中心截取。
    pub window_focus: usize,
}

/// 一帧状态栏的布局结果。
///
/// `start` / `end` 是**内容**矩形，沿主轴两端已经让出内边距；组背景由
/// [`island_rect`] 反推，整条式背景直接用 [`surface`](Self::surface)。
#[derive(Clone, Debug, PartialEq)]
pub struct BarLayout {
    pub surface: Rect,
    pub axis: Axis,
    /// 起始组内容：开始按钮、工作区胶囊、窗口胶囊的合框。
    pub start: Rect,
    /// 起始组里的开始按钮。
    pub start_icon: Rect,
    /// 末端组内容：状态图标与电量的合框。
    pub end: Rect,
    /// 居中的时钟；读数的宽窄变化只影响它自己，不挪动两端内容。
    pub clock: Rect,
    /// 末端组里的电量；没有电池时宽度为 0。
    pub battery: Rect,
    /// 工作区胶囊，按显示顺序排列。
    pub workspaces: Vec<Rect>,
    /// 第一个胶囊对应的工作区下标；胶囊过多时前面会被截掉。
    pub workspace_start: usize,
    /// 窗口胶囊，按显示顺序排列。
    pub windows: Vec<Rect>,
    /// 第一个胶囊对应的窗口下标；放不下时前面会被截掉。
    pub window_start: usize,
    /// 托盘图标，按模块顺序排列。
    pub icons: Vec<Rect>,
}

impl BarLayout {
    /// 按位置排布两组：起始组贴主轴起点、末端组贴主轴终点，中间留白。
    pub fn compute(
        surface: Rect,
        pad: f32,
        axis: Axis,
        content: Content<'_>,
    ) -> Self {
        match axis {
            Axis::Horizontal => Self::horizontal(surface, pad, content),
            Axis::Vertical => Self::vertical(surface, pad, content),
        }
    }

    fn horizontal(surface: Rect, pad: f32, content: Content<'_>) -> Self {
        // 末端组：状态图标 → 电量，右缘贴住表面。时钟不在这组里，它单独居中。
        let icons_w = row_width(content.icons, TRAY_GAP);
        let icons_gap = gap_for(
            content.icons.is_empty() || content.battery_w <= 0.0,
            TRAY_GAP,
        );
        let end_w = icons_w + icons_gap + content.battery_w;
        let end = Rect::new(
            surface.right() - pad - end_w,
            surface.y,
            end_w,
            surface.h,
        );

        // 时钟钉在整条正中：读数的宽窄变化只会让它自己变长变短，不会挪位置。
        let clock = Rect::new(
            surface.center_x() - content.clock_w * 0.5,
            surface.y,
            content.clock_w,
            surface.h,
        );

        // 起始组：开始按钮 → 工作区 → 窗口，可用长度到时钟岛的左缘为止
        // （两侧各让出组内边距，中间再留一道组间隙），放不下就截断。
        let available =
            (clock.x - pad * 2.0 - ISLAND_GAP - (surface.x + pad)).max(0.0);
        let pill_budget = ((available - content.start_w) * PILL_SHARE).max(0.0);
        let (workspace_start, workspaces) =
            fit_pills(content.pills, pill_budget, content.focus);
        let workspaces_w = row_width(&workspaces, PILL_GAP);
        let windows_budget = (available
            - content.start_w
            - gap_for(workspaces.is_empty(), TITLE_GAP)
            - workspaces_w
            - gap_for(content.windows.is_empty(), TITLE_GAP))
        .max(0.0);
        let (window_start, windows) =
            fit_pills(content.windows, windows_budget, content.window_focus);
        let windows_w = row_width(&windows, PILL_GAP);
        let start_w = content.start_w
            + gap_for(workspaces.is_empty(), TITLE_GAP)
            + workspaces_w
            + gap_for(windows.is_empty(), TITLE_GAP)
            + windows_w;
        let start = Rect::new(surface.x + pad, surface.y, start_w, surface.h);
        let start_icon = Rect::new(start.x, start.y, content.start_w, start.h);

        let chip_cross = cross_size(surface);
        let pill_y = start.y + (start.h - PILL_CROSS) * 0.5;
        let chip_y = start.y + (start.h - chip_cross) * 0.5;
        let mut cursor = start_icon.right();
        let mut workspace_rects = Vec::with_capacity(workspaces.len());
        if !workspaces.is_empty() {
            cursor += TITLE_GAP;
            for width in &workspaces {
                workspace_rects
                    .push(Rect::new(cursor, pill_y, *width, PILL_CROSS));
                cursor += *width + PILL_GAP;
            }
            cursor -= PILL_GAP;
        }
        let mut windows_rects = Vec::with_capacity(windows.len());
        if !windows.is_empty() {
            cursor += TITLE_GAP;
            for width in &windows {
                windows_rects
                    .push(Rect::new(cursor, chip_y, *width, chip_cross));
                cursor += *width + PILL_GAP;
            }
        }

        let mut icons_rects = Vec::with_capacity(content.icons.len());
        let mut x = end.x;
        for width in content.icons {
            icons_rects.push(Rect::new(x, end.y, *width, end.h));
            x += *width + TRAY_GAP;
        }
        let battery = Rect::new(
            end.x + icons_w + icons_gap,
            end.y,
            content.battery_w,
            end.h,
        );

        Self {
            surface,
            axis: Axis::Horizontal,
            start,
            start_icon,
            end,
            clock,
            battery,
            workspaces: workspace_rects,
            workspace_start,
            windows: windows_rects,
            window_start,
            icons: icons_rects,
        }
    }

    fn vertical(surface: Rect, pad: f32, content: Content<'_>) -> Self {
        // 末端组贴下：状态图标 → 电量，从下往上排。时钟不在这组里。
        let icons_h = row_width(content.icons, TRAY_GAP);
        let icons_gap = gap_for(
            content.icons.is_empty() || content.battery_w <= 0.0,
            TRAY_GAP,
        );
        let end_h = icons_h + icons_gap + content.battery_w;
        let end = Rect::new(
            surface.x,
            surface.bottom() - pad - end_h,
            surface.w,
            end_h,
        );

        // 时钟钉在整列正中，上下留白对称，读数的长短变化不会让它挪位置。
        let clock = Rect::new(
            surface.x,
            surface.center_y() - content.clock_w * 0.5,
            surface.w,
            content.clock_w,
        );

        // 起始组可用高度到时钟岛的上缘为止（两侧各让出组内边距，
        // 中间再留一道组间隙）。
        let available =
            (clock.y - pad * 2.0 - ISLAND_GAP - (surface.y + pad)).max(0.0);
        let pill_budget = ((available - content.start_w) * PILL_SHARE).max(0.0);
        let (workspace_start, workspaces) =
            fit_pills(content.pills, pill_budget, content.focus);
        let workspaces_h = row_width(&workspaces, PILL_GAP);
        let windows_budget = (available
            - content.start_w
            - gap_for(workspaces.is_empty(), TITLE_GAP)
            - workspaces_h
            - gap_for(content.windows.is_empty(), TITLE_GAP))
        .max(0.0);
        let (window_start, windows) =
            fit_pills(content.windows, windows_budget, content.window_focus);
        let windows_h = row_width(&windows, PILL_GAP);
        let start_h = content.start_w
            + gap_for(workspaces.is_empty(), TITLE_GAP)
            + workspaces_h
            + gap_for(windows.is_empty(), TITLE_GAP)
            + windows_h;
        let start = Rect::new(surface.x, surface.y + pad, surface.w, start_h);
        let start_icon = Rect::new(start.x, start.y, start.w, content.start_w);

        let chip_cross = cross_size(surface);
        let pill_x = surface.x + (surface.w - PILL_CROSS) * 0.5;
        let chip_x = surface.x + (surface.w - chip_cross) * 0.5;
        let mut cursor = start_icon.bottom();
        let mut workspace_rects = Vec::with_capacity(workspaces.len());
        if !workspaces.is_empty() {
            cursor += TITLE_GAP;
            for height in &workspaces {
                workspace_rects
                    .push(Rect::new(pill_x, cursor, PILL_CROSS, *height));
                cursor += *height + PILL_GAP;
            }
            cursor -= PILL_GAP;
        }
        let mut windows_rects = Vec::with_capacity(windows.len());
        if !windows.is_empty() {
            cursor += TITLE_GAP;
            for height in &windows {
                windows_rects
                    .push(Rect::new(chip_x, cursor, chip_cross, *height));
                cursor += *height + PILL_GAP;
            }
        }

        let mut icons_rects = Vec::with_capacity(content.icons.len());
        let mut y = end.y;
        for height in content.icons {
            icons_rects.push(Rect::new(chip_x, y, chip_cross, *height));
            y += *height + TRAY_GAP;
        }
        let battery = Rect::new(
            chip_x,
            end.y + icons_h + icons_gap,
            chip_cross,
            content.battery_w,
        );

        Self {
            surface,
            axis: Axis::Vertical,
            start,
            start_icon,
            end,
            clock,
            battery,
            workspaces: workspace_rects,
            workspace_start,
            windows: windows_rects,
            window_start,
            icons: icons_rects,
        }
    }
}

/// 胶囊的横截尺寸：横向条里是高度，竖向条里是宽度。
///
/// 取两条边里较短的那条，横竖两种排布共用同一套比例。工作区胶囊的长短也按
/// 它换算，横竖切换时同一段胶囊的比例才不会变。
pub fn cross_size(surface: Rect) -> f32 {
    let cross = surface.w.min(surface.h);
    (cross * PILL_CROSS_SHARE).clamp(PILL_CROSS_MIN, PILL_CROSS_MAX)
}

/// 状态栏上可点击的区域。
///
/// 区域与反馈动画的槽位一一对应，命中测试和绘制都按同一份几何走，
/// 因此不会出现「看得到高亮但点不动」的错位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    /// 起始组的开始按钮，点击唤起开始菜单。
    Start,
    /// 起始组的窗口胶囊，点击聚焦该窗口、右键弹出关闭菜单。
    Window(usize),
    /// 起始组的工作区胶囊，点击切换工作区。
    Workspace(usize),
    /// 居中的时钟，点击唤起日历。
    Clock,
    /// 末端组的状态图标，点击唤起对应面板。
    Tray(usize),
    /// 末端组的电量，点击唤起快捷设置。
    Battery,
}

/// 命中某个区域。
///
/// 胶囊与图标落在组内部，必须先判，否则会被组整体吞掉。
pub fn hit(layout: &BarLayout, pad: f32, x: f32, y: f32) -> Option<Region> {
    for (index, rect) in layout.windows.iter().enumerate() {
        if rect.contains(x, y) {
            return Some(Region::Window(layout.window_start + index));
        }
    }
    for (index, rect) in layout.workspaces.iter().enumerate() {
        if rect.contains(x, y) {
            return Some(Region::Workspace(layout.workspace_start + index));
        }
    }
    for (index, rect) in layout.icons.iter().enumerate() {
        if rect.contains(x, y) {
            return Some(Region::Tray(index));
        }
    }
    if layout.battery.w > 0.0
        && layout.battery.h > 0.0
        && layout.battery.contains(x, y)
    {
        return Some(Region::Battery);
    }
    if island_rect(layout.start_icon, pad, layout.axis).contains(x, y) {
        Some(Region::Start)
    } else if island_rect(layout.clock, pad, layout.axis).contains(x, y) {
        Some(Region::Clock)
    } else {
        None
    }
}

/// 内容矩形沿主轴两端各扩出一份内边距，得到组背景。
pub fn island_rect(content: Rect, pad: f32, axis: Axis) -> Rect {
    match axis {
        Axis::Horizontal => Rect::new(
            content.x - pad,
            content.y,
            content.w + pad * 2.0,
            content.h,
        ),
        Axis::Vertical => Rect::new(
            content.x,
            content.y - pad,
            content.w,
            content.h + pad * 2.0,
        ),
    }
}

/// 一排子项的总长：各长度之和加上项间间隙。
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

/// 按可用长度截取胶囊窗口，返回（起始下标，各胶囊长度）。
///
/// 全部放得下就整排显示；放不下时以激活项为中心向两侧扩张，保证当前
/// 工作区一定看得见，剩下的宁可少显示也不挤进末端组。
fn fit_pills(widths: &[f32], max: f32, focus: usize) -> (usize, Vec<f32>) {
    if widths.is_empty() {
        return (0, Vec::new());
    }
    if row_width(widths, PILL_GAP) <= max {
        return (0, widths.to_vec());
    }
    let focus = focus.min(widths.len() - 1);
    if widths[focus] > max {
        // 连一个胶囊都放不下时干脆不显示，免得压到末端组。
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
            start_w: 24.0,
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
        BarLayout::compute(surface(), 12.0, Axis::Horizontal, content(&[], &[]))
    }

    /// 宽屏表面：起始组额度够放两个窗口胶囊。
    fn wide_surface() -> Rect {
        Rect::new(0.0, 0.0, 800.0, 32.0)
    }

    /// 竖向表面：38 宽、1000 高。
    fn tall_surface() -> Rect {
        Rect::new(0.0, 0.0, 38.0, 1000.0)
    }

    /// 窗口胶囊的实际长度：两段内边距 + 图标。
    fn chip() -> f32 {
        PILL_PAD * 2.0 + 18.0
    }

    /// 胶囊里图标那一格的中心。
    fn icon_center(rect: Rect) -> (f32, f32) {
        (rect.center_x(), rect.center_y())
    }

    #[test]
    fn start_group_is_flush_left_and_end_group_flush_right() {
        let layout = plain();
        assert_eq!(island_rect(layout.start, 12.0, Axis::Horizontal).x, 0.0);
        assert_eq!(
            island_rect(layout.end, 12.0, Axis::Horizontal).right(),
            400.0
        );
        assert_eq!(layout.start_icon.x, layout.start.x);
        // 中间留白：起始组不越过末端组的左缘。
        assert!(layout.start.right() <= layout.end.x - ISLAND_GAP);
    }

    #[test]
    fn hit_maps_groups_to_regions() {
        let layout = plain();
        let start = island_rect(layout.start_icon, 12.0, Axis::Horizontal);
        assert_eq!(
            hit(&layout, 12.0, start.center_x(), start.center_y()),
            Some(Region::Start)
        );
        let clock = island_rect(layout.clock, 12.0, Axis::Horizontal);
        assert_eq!(
            hit(&layout, 12.0, clock.center_x(), clock.center_y()),
            Some(Region::Clock)
        );
        let battery = layout.battery;
        assert_eq!(
            hit(&layout, 12.0, battery.center_x(), battery.center_y()),
            Some(Region::Battery)
        );
        // 表面之外不命中任何区域。
        assert_eq!(hit(&layout, 12.0, 200.0, -1.0), None);
        // 起始岛与中岛之间的空白也不该可点。
        let start_island =
            island_rect(layout.start_icon, 12.0, Axis::Horizontal);
        let clock_island = island_rect(layout.clock, 12.0, Axis::Horizontal);
        let middle = (start_island.right() + clock_island.x) * 0.5;
        assert_eq!(hit(&layout, 12.0, middle, 16.0), None);
    }

    #[test]
    fn pills_sit_inside_the_start_group_and_are_hittable() {
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Axis::Horizontal,
            content(&[24.0, 24.0], &[]),
        );
        assert_eq!(layout.workspaces.len(), 2);
        assert_eq!(
            layout.workspaces[0].x,
            layout.start_icon.right() + TITLE_GAP
        );
        assert_eq!(
            layout.workspaces[1].x,
            layout.workspaces[0].right() + PILL_GAP
        );
        assert!(layout.workspaces[1].right() <= layout.start.right());
        assert_eq!(
            hit(
                &layout,
                12.0,
                layout.workspaces[0].center_x(),
                layout.workspaces[0].center_y()
            ),
            Some(Region::Workspace(0))
        );
        assert_eq!(
            hit(
                &layout,
                12.0,
                layout.workspaces[1].center_x(),
                layout.workspaces[1].center_y()
            ),
            Some(Region::Workspace(1))
        );
    }

    #[test]
    fn pills_are_truncated_instead_of_pushing_into_the_end_group() {
        // 可用长度远小于 12 个胶囊，只能留一部分。
        let widths = [40.0; 12];
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Axis::Horizontal,
            Content {
                start_w: 24.0,
                clock_w: 50.0,
                pills: &widths,
                windows: &[],
                icons: &[],
                battery_w: 60.0,
                focus: 0,
                window_focus: 0,
            },
        );
        assert!(layout.workspaces.len() < widths.len());
        assert!(layout.start.right() <= layout.end.x - ISLAND_GAP);
        for pill in &layout.workspaces {
            assert!(pill.right() <= layout.start.right());
        }
    }

    #[test]
    fn active_pill_stays_visible_when_pills_overflow() {
        let widths = [40.0; 12];
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Axis::Horizontal,
            Content {
                start_w: 24.0,
                clock_w: 50.0,
                pills: &widths,
                windows: &[],
                icons: &[],
                battery_w: 60.0,
                focus: 11,
                window_focus: 0,
            },
        );
        assert!(layout.workspace_start > 0);
        // 激活项必须落在窗口内，并且整块可点。
        assert!(layout.workspace_start <= 11);
        assert!(11 < layout.workspace_start + layout.workspaces.len());
        let last = layout.workspaces.last().unwrap();
        assert_eq!(
            hit(&layout, 12.0, last.center_x(), last.center_y()),
            Some(Region::Workspace(11))
        );
    }

    #[test]
    fn icons_sit_between_end_edge_and_battery() {
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Axis::Horizontal,
            content(&[], &[16.0, 16.0]),
        );
        assert_eq!(layout.icons.len(), 2);
        assert_eq!(layout.icons[0].x, layout.end.x);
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
        // 时钟钉在整条正中，读数宽度变化不会让它左右挪。
        assert_eq!(layout.clock.center_x(), surface().center_x());
    }

    #[test]
    fn no_battery_means_no_extra_gap() {
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Axis::Horizontal,
            Content {
                start_w: 24.0,
                clock_w: 50.0,
                pills: &[],
                windows: &[],
                icons: &[16.0],
                battery_w: 0.0,
                focus: 0,
                window_focus: 0,
            },
        );
        assert_eq!(layout.battery.w, 0.0);
        // 没有电量时末端组只剩图标，右缘仍贴住表面。
        assert_eq!(
            island_rect(layout.end, 12.0, Axis::Horizontal).right(),
            400.0
        );
        assert_eq!(layout.icons[0].right(), layout.end.right());
    }

    #[test]
    fn windows_sit_right_of_pills_and_are_hittable() {
        let layout = BarLayout::compute(
            wide_surface(),
            12.0,
            Axis::Horizontal,
            Content {
                start_w: 24.0,
                clock_w: 50.0,
                pills: &[24.0],
                windows: &[chip(), chip()],
                icons: &[],
                battery_w: 60.0,
                focus: 0,
                window_focus: 0,
            },
        );
        assert_eq!(layout.windows.len(), 2);
        assert_eq!(
            layout.windows[0].x,
            layout.workspaces[0].right() + TITLE_GAP
        );
        assert_eq!(layout.windows[1].x, layout.windows[0].right() + PILL_GAP);
        let (x, y) = icon_center(layout.windows[1]);
        assert_eq!(hit(&layout, 12.0, x, y), Some(Region::Window(1)));
    }

    #[test]
    fn window_chip_is_one_hittable_cell() {
        // 胶囊里不再有独立的关闭按钮：整块都是「切换窗口」的命中区，
        // 右端那一点也是，点下去只会聚焦，不会误关。
        let layout = BarLayout::compute(
            wide_surface(),
            12.0,
            Axis::Horizontal,
            Content {
                start_w: 24.0,
                clock_w: 50.0,
                pills: &[],
                windows: &[chip(), chip()],
                icons: &[],
                battery_w: 60.0,
                focus: 0,
                window_focus: 0,
            },
        );
        let window = layout.windows[1];
        assert_eq!(
            hit(&layout, 12.0, window.right() - 1.0, window.center_y()),
            Some(Region::Window(1))
        );
    }

    #[test]
    fn windows_never_squeeze_the_end_group() {
        // 十六个窗口远超起始组额度，必须截断而不是把末端组挤走。
        let widths = [chip(); 16];
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Axis::Horizontal,
            Content {
                start_w: 24.0,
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
        assert!(layout.start.right() <= layout.end.x - ISLAND_GAP);
        for rect in &layout.windows {
            assert!(rect.right() <= layout.start.right());
        }
    }

    #[test]
    fn focused_window_stays_visible_when_chips_overflow() {
        let widths = [chip(); 16];
        let layout = BarLayout::compute(
            surface(),
            12.0,
            Axis::Horizontal,
            Content {
                start_w: 24.0,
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
    fn vertical_stacks_modules_along_the_tall_axis() {
        let layout = BarLayout::compute(
            tall_surface(),
            12.0,
            Axis::Vertical,
            Content {
                start_w: 24.0,
                clock_w: 60.0,
                pills: &[24.0, 24.0],
                windows: &[27.0],
                icons: &[16.0, 16.0],
                battery_w: 34.0,
                focus: 0,
                window_focus: 0,
            },
        );
        assert_eq!(layout.axis, Axis::Vertical);
        // 起始组贴顶，末端组贴底。
        assert_eq!(layout.start.y, 12.0);
        assert_eq!(layout.end.bottom(), 1000.0 - 12.0);
        // 竖排：开始按钮在最上，工作区依次往下，窗口再往下。
        assert_eq!(layout.start_icon.y, layout.start.y);
        assert_eq!(
            layout.workspaces[0].y,
            layout.start_icon.bottom() + TITLE_GAP
        );
        assert_eq!(
            layout.windows[0].y,
            layout.workspaces[1].bottom() + TITLE_GAP
        );
        // 竖条里的窗口胶囊只有一格，整格都是命中区。
        let (x, y) =
            (layout.windows[0].center_x(), layout.windows[0].center_y());
        assert_eq!(hit(&layout, 12.0, x, y), Some(Region::Window(0)));
        // 图标与电量落在末端组里；时钟单独居中，不再贴着末端组。
        assert_eq!(layout.icons[0].y, layout.end.y);
        assert_eq!(layout.battery.y, layout.icons[1].bottom() + TRAY_GAP);
        assert_eq!(layout.clock.center_y(), tall_surface().center_y());
        assert!(layout.clock.bottom() < layout.end.y);
        for rect in &layout.icons {
            assert_eq!(rect.w, cross_size(tall_surface()));
        }
        for rect in &layout.workspaces {
            assert_eq!(rect.w, PILL_CROSS);
        }
    }

    #[test]
    fn vertical_hit_maps_cells_to_regions() {
        let layout = BarLayout::compute(
            tall_surface(),
            12.0,
            Axis::Vertical,
            Content {
                start_w: 24.0,
                clock_w: 60.0,
                pills: &[24.0],
                windows: &[],
                icons: &[16.0],
                battery_w: 34.0,
                focus: 0,
                window_focus: 0,
            },
        );
        let icon = layout.icons[0];
        assert_eq!(
            hit(&layout, 12.0, icon.center_x(), icon.center_y()),
            Some(Region::Tray(0))
        );
        let pill = layout.workspaces[0];
        assert_eq!(
            hit(&layout, 12.0, pill.center_x(), pill.center_y()),
            Some(Region::Workspace(0))
        );
        let start = island_rect(layout.start_icon, 12.0, Axis::Vertical);
        assert_eq!(
            hit(&layout, 12.0, start.center_x(), start.center_y()),
            Some(Region::Start)
        );
        let clock = island_rect(layout.clock, 12.0, Axis::Vertical);
        assert_eq!(
            hit(&layout, 12.0, clock.center_x(), clock.center_y()),
            Some(Region::Clock)
        );
    }

    #[test]
    fn vertical_keeps_a_gap_between_groups() {
        let layout = BarLayout::compute(
            tall_surface(),
            12.0,
            Axis::Vertical,
            Content {
                start_w: 24.0,
                clock_w: 60.0,
                pills: &[24.0; 12],
                windows: &[],
                icons: &[16.0; 6],
                battery_w: 34.0,
                focus: 0,
                window_focus: 0,
            },
        );
        assert!(layout.start.bottom() <= layout.end.y - ISLAND_GAP);
        assert!(layout.workspaces.len() < 12);
    }
}
