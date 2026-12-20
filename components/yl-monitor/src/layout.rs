//! 布局计算：把窗口尺寸翻译成工具栏、指标卡、页签、表头、行与状态栏的矩形。
//!
//! 绘制与命中测试共用同一份计算，因此「看到的行」和「点到的行」永远不会
//! 错位。这里全是纯函数，给定宽高就能断言，不需要建窗口。

use yl_ui::widget::segment_rect;
use yl_ui::{Rect, Spacing};

/// 工具栏高度，与其他组件共用同一档。
pub const TOOLBAR_H: f32 = Spacing::standard().toolbar();
/// 顶部指标卡区高度。
pub const METRICS_H: f32 = 78.0;
/// 指标卡区内边距。
pub const METRIC_PAD: f32 = 10.0;
/// 指标卡数量：CPU、内存、磁盘、GPU。
pub const METRIC_COUNT: usize = 4;
/// 页签区高度。
pub const TABS_H: f32 = 44.0;
/// 分段控件高度。
pub const TAB_CTRL_H: f32 = 30.0;
/// 分段控件最大宽度：三段均分后每段仍够放下三个字。
pub const TAB_CTRL_W: f32 = 264.0;
/// 页签数量：进程、服务、启动项。
pub const TAB_COUNT: usize = 3;
/// 表头高度。
pub const HEADER_H: f32 = 30.0;
/// 进程行高。
pub const ROW_H: f32 = 30.0;
/// 状态栏高度。
pub const STATUS_H: f32 = Spacing::standard().lg;
/// 通用内边距。
pub const PAD: f32 = Spacing::standard().sm;
/// 元素间距。
pub const GAP: f32 = Spacing::standard().xs;
/// 排序按钮默认宽度。
pub const CHIP_W: f32 = 58.0;
/// 排序按钮压缩后的下限，再窄就只能靠滚动条读。
pub const CHIP_MIN_W: f32 = 36.0;
pub const CHIP_H: f32 = 28.0;
/// 关闭按钮边长。
pub const CLOSE_SIZE: f32 = 32.0;
/// 关闭按钮外扩命中区。
pub const CLOSE_HIT: f32 = 44.0;
/// 标题至少要留出的宽度。
pub const TITLE_MIN_W: f32 = 110.0;
/// 各列固定宽度；名称列吃掉剩余空间。
pub const COL_STATE_W: f32 = 52.0;
pub const COL_MEM_W: f32 = 88.0;
pub const COL_CPU_W: f32 = 96.0;
pub const COL_PID_W: f32 = 64.0;
/// CPU 列里的进度条尺寸。
pub const BAR_W: f32 = 34.0;
pub const BAR_H: f32 = 6.0;
/// 服务表头固定列宽。
pub const COL_SERVICE_ACTIVE_W: f32 = 96.0;
pub const COL_SERVICE_SUB_W: f32 = 84.0;

/// 表头与行共用的列矩形。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Columns {
    pub name: Rect,
    pub pid: Rect,
    pub cpu: Rect,
    pub mem: Rect,
    pub state: Rect,
}

/// 服务与启动项表头、行共用的四列矩形。
///
/// 两页签的列语义一致：主体、补充说明、状态、来源，因此共用同一份切分，
/// 少一份会漂移的几何。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ServiceColumns {
    pub name: Rect,
    pub desc: Rect,
    pub active: Rect,
    pub sub: Rect,
}

/// 一屏的矩形切分。
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub toolbar: Rect,
    pub title: Rect,
    /// 排序按钮，从左到右排列。
    pub chips: Vec<Rect>,
    pub close: Rect,
    /// 指标卡区。
    pub metrics: Rect,
    /// 四张指标卡，从左到右。
    pub metric_cards: Vec<Rect>,
    /// 页签区。
    pub tabs: Rect,
    /// 分段控件外框。
    pub tab_ctrl: Rect,
    /// 分段控件的两段。
    pub tab_items: Vec<Rect>,
    pub header: Rect,
    pub content: Rect,
    pub status: Rect,
    pub columns: Columns,
    pub service_columns: ServiceColumns,
}

pub fn compute(width: f32, height: f32, chip_count: usize) -> Layout {
    let toolbar = Rect::new(0.0, 0.0, width, TOOLBAR_H);
    let status_h = STATUS_H.min(height);
    let status = Rect::new(0.0, height - status_h, width, status_h);
    let close = Rect::new(
        (width - PAD - CLOSE_SIZE).max(0.0),
        ((TOOLBAR_H - CLOSE_SIZE) * 0.5).max(0.0),
        CLOSE_SIZE,
        CLOSE_SIZE,
    );

    let cy = TOOLBAR_H * 0.5;
    let chip_w = chip_width(close, chip_count);
    let mut chips = vec![Rect::new(0.0, 0.0, 0.0, 0.0); chip_count];
    let mut right = close.x - GAP;
    for index in (0..chip_count).rev() {
        right -= chip_w;
        chips[index] = Rect::new(right, cy - CHIP_H * 0.5, chip_w, CHIP_H);
        right -= GAP;
    }
    let title_right = chips
        .first()
        .map(|chip| chip.x - GAP)
        .unwrap_or(close.x - GAP);
    let title = Rect::new(PAD, 0.0, (title_right - PAD).max(0.0), TOOLBAR_H);

    let metrics = Rect::new(0.0, TOOLBAR_H, width, METRICS_H.min(height));
    let metric_cards = metric_cards(metrics);

    let tabs = Rect::new(0.0, metrics.bottom(), width, TABS_H.min(height));
    let (tab_ctrl, tab_items) = tab_control(tabs);

    let header = Rect::new(0.0, tabs.bottom(), width, HEADER_H.min(height));
    let content = Rect::new(
        0.0,
        header.bottom(),
        width,
        (status.y - header.bottom()).max(0.0),
    );
    let columns = columns(width, header);
    let service_columns = service_columns(width, header);

    Layout {
        toolbar,
        title,
        chips,
        close,
        metrics,
        metric_cards,
        tabs,
        tab_ctrl,
        tab_items,
        header,
        content,
        status,
        columns,
        service_columns,
    }
}

fn metric_cards(band: Rect) -> Vec<Rect> {
    let inner = Rect::new(
        band.x + PAD,
        band.y + METRIC_PAD,
        (band.w - PAD * 2.0).max(0.0),
        (band.h - METRIC_PAD * 2.0).max(0.0),
    );
    let total_gap = GAP * (METRIC_COUNT as f32 - 1.0);
    let card_w = ((inner.w - total_gap) / METRIC_COUNT as f32).max(0.0);
    (0..METRIC_COUNT)
        .map(|index| {
            Rect::new(
                inner.x + index as f32 * (card_w + GAP),
                inner.y,
                card_w,
                inner.h,
            )
        })
        .collect()
}

/// 分段控件外框与两段矩形；命中测试与绘制共用。
fn tab_control(band: Rect) -> (Rect, Vec<Rect>) {
    let h = TAB_CTRL_H.min(band.h);
    let ctrl = Rect::new(
        PAD,
        band.y + (band.h - h).max(0.0) * 0.5,
        (band.w - PAD * 2.0).clamp(0.0, TAB_CTRL_W),
        h,
    );
    let items = (0..TAB_COUNT)
        .map(|index| segment_rect(ctrl, index, TAB_COUNT))
        .collect();
    (ctrl, items)
}

fn chip_width(close: Rect, chip_count: usize) -> f32 {
    if chip_count == 0 {
        return CHIP_W;
    }
    let available =
        (close.x - GAP - PAD - TITLE_MIN_W - GAP * chip_count as f32).max(0.0);
    (available / chip_count as f32)
        .clamp(CHIP_MIN_W, CHIP_W)
        .min(CHIP_W)
}

fn columns(width: f32, header: Rect) -> Columns {
    let x = PAD;
    let w = (width - PAD * 2.0).max(0.0);
    let state = Rect::new(
        x + (w - COL_STATE_W).max(0.0),
        header.y,
        COL_STATE_W.min(w),
        header.h,
    );
    let mem = Rect::new(
        (state.x - GAP - COL_MEM_W).max(x),
        header.y,
        COL_MEM_W.min(w),
        header.h,
    );
    let cpu = Rect::new(
        (mem.x - GAP - COL_CPU_W).max(x),
        header.y,
        COL_CPU_W.min(w),
        header.h,
    );
    let pid = Rect::new(
        (cpu.x - GAP - COL_PID_W).max(x),
        header.y,
        COL_PID_W.min(w),
        header.h,
    );
    let name = Rect::new(x, header.y, (pid.x - GAP - x).max(0.0), header.h);
    Columns {
        name,
        pid,
        cpu,
        mem,
        state,
    }
}

fn service_columns(width: f32, header: Rect) -> ServiceColumns {
    let x = PAD;
    let w = (width - PAD * 2.0).max(0.0);
    let sub = Rect::new(
        x + (w - COL_SERVICE_SUB_W).max(0.0),
        header.y,
        COL_SERVICE_SUB_W.min(w),
        header.h,
    );
    let active = Rect::new(
        (sub.x - GAP - COL_SERVICE_ACTIVE_W).max(x),
        header.y,
        COL_SERVICE_ACTIVE_W.min(w),
        header.h,
    );
    let name_w = (w * 0.30).min((active.x - GAP - x).max(0.0));
    let name = Rect::new(x, header.y, name_w, header.h);
    let desc_x = (name.right() + GAP).min(active.x);
    let desc = Rect::new(
        desc_x,
        header.y,
        (active.x - GAP - desc_x).max(0.0),
        header.h,
    );
    ServiceColumns {
        name,
        desc,
        active,
        sub,
    }
}

/// 命中右上角关闭按钮（含外扩命中区）。
pub fn close_at(layout: &Layout, x: f32, y: f32) -> bool {
    let grow = ((CLOSE_HIT - layout.close.w) * 0.5).max(0.0);
    layout.close.expand(grow).contains(x, y)
}

/// 命中排序按钮。
pub fn chip_at(layout: &Layout, x: f32, y: f32) -> Option<usize> {
    layout.chips.iter().position(|rect| rect.contains(x, y))
}

/// 工具栏空白处是否是拖动把手：工具栏内，且不在关闭按钮与排序按钮上。
///
/// 标题与指标数字只是文字，不响应点击，因此页头大部分都能拖动。
pub fn title_at(layout: &Layout, x: f32, y: f32) -> bool {
    layout.toolbar.contains(x, y)
        && !close_at(layout, x, y)
        && chip_at(layout, x, y).is_none()
}

/// 命中页签。
pub fn tab_at(layout: &Layout, x: f32, y: f32) -> Option<usize> {
    layout.tab_items.iter().position(|rect| rect.contains(x, y))
}

/// 内容区能完整显示多少行。
pub fn visible_rows(layout: &Layout) -> usize {
    if layout.content.h <= 0.0 {
        return 0;
    }
    (layout.content.h / ROW_H).floor().max(0.0) as usize
}

/// 第 `index` 行（从列表顶部数）的矩形，`scroll` 以行为单位。
pub fn row_rect(layout: &Layout, index: usize, scroll: f32) -> Rect {
    let y = layout.content.y + index as f32 * ROW_H - scroll * ROW_H;
    Rect::new(
        layout.content.x + PAD,
        y,
        (layout.content.w - PAD * 2.0).max(0.0),
        ROW_H,
    )
}

/// 把表头的列 x/宽套到某一行上，得到每个单元格的矩形。
pub fn cells(columns: &Columns, row: Rect) -> Columns {
    let fit = |column: Rect| Rect::new(column.x, row.y, column.w, row.h);
    Columns {
        name: fit(columns.name),
        pid: fit(columns.pid),
        cpu: fit(columns.cpu),
        mem: fit(columns.mem),
        state: fit(columns.state),
    }
}

/// 服务列套到某一行上。
pub fn service_cells(columns: &ServiceColumns, row: Rect) -> ServiceColumns {
    let fit = |column: Rect| Rect::new(column.x, row.y, column.w, row.h);
    ServiceColumns {
        name: fit(columns.name),
        desc: fit(columns.desc),
        active: fit(columns.active),
        sub: fit(columns.sub),
    }
}

/// CPU 单元格里的进度条：贴右，文字占左侧。
pub fn cpu_bar(cell: Rect) -> Rect {
    Rect::new(
        (cell.right() - BAR_W).max(cell.x),
        cell.y + (cell.h - BAR_H) * 0.5,
        BAR_W.min(cell.w),
        BAR_H,
    )
}

/// CPU 单元格里的百分比文字区。
pub fn cpu_text(cell: Rect) -> Rect {
    let bar = cpu_bar(cell);
    Rect::new(cell.x, cell.y, (bar.x - cell.x - 4.0).max(0.0), cell.h)
}

/// 指针落在第几行；落在表头、状态栏或空白处返回 `None`。
pub fn row_at(
    layout: &Layout,
    x: f32,
    y: f32,
    scroll: f32,
    count: usize,
) -> Option<usize> {
    if !layout.content.contains(x, y) || count == 0 {
        return None;
    }
    let index = ((y - layout.content.y) / ROW_H + scroll).floor();
    if index < 0.0 {
        return None;
    }
    let index = index as usize;
    (index < count).then_some(index)
}

/// 最大滚动量，单位是行；列表装得下时返回 0。
pub fn max_scroll(total: usize, visible: usize) -> f32 {
    total.saturating_sub(visible) as f32
}

/// 把滚动量夹到合法范围。
pub fn clamp_scroll(scroll: f32, total: usize, visible: usize) -> f32 {
    scroll.clamp(0.0, max_scroll(total, visible))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_stack_without_overlap() {
        let layout = compute(1000.0, 640.0, 4);
        assert_eq!(layout.toolbar.bottom(), TOOLBAR_H);
        assert_eq!(layout.metrics.y, TOOLBAR_H);
        assert_eq!(layout.tabs.y, layout.metrics.bottom());
        assert_eq!(layout.header.y, layout.tabs.bottom());
        assert_eq!(layout.content.y, layout.header.bottom());
        assert_eq!(layout.status.bottom(), 640.0);
        assert_eq!(layout.content.bottom(), layout.status.y);
    }

    #[test]
    fn metric_cards_split_band_evenly() {
        let layout = compute(1000.0, 640.0, 4);
        assert_eq!(layout.metric_cards.len(), METRIC_COUNT);
        let first = layout.metric_cards[0];
        assert_eq!(first.x, PAD);
        for pair in layout.metric_cards.windows(2) {
            assert!((pair[1].x - pair[0].right() - GAP).abs() < 1e-6);
            assert!((pair[0].w - pair[1].w).abs() < 1e-6);
        }
        let last = layout.metric_cards.last().copied().expect("card");
        assert!((last.right() - (1000.0 - PAD)).abs() < 1e-6);
    }

    #[test]
    fn tabs_sit_below_metrics() {
        let layout = compute(1000.0, 640.0, 4);
        assert_eq!(layout.tab_items.len(), TAB_COUNT);
        assert!(layout.tab_items[0].y >= layout.metrics.bottom());
        assert!(layout.tab_items[0].x >= PAD);
        let (cx, cy) = layout.tab_items[1].center();
        assert_eq!(tab_at(&layout, cx, cy), Some(1));
        assert_eq!(
            tab_at(&layout, layout.tabs.center_x(), layout.tabs.y + 1.0),
            None
        );
    }

    #[test]
    fn header_blank_is_the_drag_handle() {
        let layout = compute(1000.0, 640.0, 4);
        // 标题所在的页头空白处可以拖动窗口。
        let (tx, ty) = layout.title.center();
        assert!(title_at(&layout, tx, ty));
        // 关闭键与排序按钮上不能拖动，否则点它们会变成拖窗口。
        let (cx, cy) = layout.close.center();
        assert!(!title_at(&layout, cx, cy));
        let (chip_x, chip_y) = layout.chips[0].center();
        assert!(!title_at(&layout, chip_x, chip_y));
        // 内容区不是拖动区。
        let (bx, by) = layout.content.center();
        assert!(!title_at(&layout, bx, by));
    }

    #[test]
    fn close_sits_in_the_toolbar_corner() {
        let layout = compute(1000.0, 640.0, 4);
        assert!((layout.close.right() - (1000.0 - PAD)).abs() < 1e-6);
        let (cx, cy) = layout.close.center();
        assert!(close_at(&layout, cx, cy));
        assert!(!close_at(&layout, layout.toolbar.center_x(), cy));
    }

    #[test]
    fn chips_are_right_aligned_before_close() {
        let layout = compute(1000.0, 640.0, 4);
        assert_eq!(layout.chips.len(), 4);
        let last = layout.chips.last().copied().expect("chip");
        assert_eq!(last.right(), layout.close.x - GAP);
        for pair in layout.chips.windows(2) {
            assert_eq!(pair[0].right() + GAP, pair[1].x);
        }
        assert!(layout.chips[0].x >= layout.title.right());
    }

    #[test]
    fn no_chips_leaves_title_full_width() {
        let layout = compute(1000.0, 640.0, 0);
        assert!(layout.chips.is_empty());
        assert_eq!(layout.title.right(), layout.close.x - GAP);
    }

    #[test]
    fn narrow_window_shrinks_chips_instead_of_overlapping() {
        let layout = compute(420.0, 480.0, 4);
        for chip in &layout.chips {
            assert!(chip.w >= CHIP_MIN_W - 1e-6);
            assert!(chip.w <= CHIP_W);
        }
        assert!(layout.title.w >= 0.0);
        assert!(layout.chips[0].x >= layout.title.right());
    }

    #[test]
    fn columns_are_ordered_and_fit() {
        let layout = compute(900.0, 600.0, 4);
        let columns = layout.columns;
        assert_eq!(columns.name.x, PAD);
        assert!(columns.name.right() <= columns.pid.x);
        assert!(columns.pid.right() <= columns.cpu.x);
        assert!(columns.cpu.right() <= columns.mem.x);
        assert!(columns.mem.right() <= columns.state.x);
        assert!((columns.state.right() - (900.0 - PAD)).abs() < 1e-6);
        assert!(columns.name.w > 300.0);
    }

    #[test]
    fn service_columns_are_ordered_and_fit() {
        let layout = compute(900.0, 600.0, 0);
        let columns = layout.service_columns;
        assert_eq!(columns.name.x, PAD);
        assert!(columns.name.right() <= columns.desc.x);
        assert!(columns.desc.right() <= columns.active.x);
        assert!(columns.active.right() <= columns.sub.x);
        assert!((columns.sub.right() - (900.0 - PAD)).abs() < 1e-6);
    }

    #[test]
    fn tiny_window_keeps_columns_inside() {
        let layout = compute(200.0, 200.0, 4);
        let columns = layout.columns;
        assert!(columns.name.w >= 0.0);
        assert!(columns.state.right() <= 200.0);
        assert_eq!(
            layout.content.h,
            (200.0 - STATUS_H - TOOLBAR_H - METRICS_H - TABS_H - HEADER_H)
                .max(0.0)
        );
    }

    #[test]
    fn rows_follow_scroll_and_hit_the_same_index() {
        let layout = compute(900.0, 600.0, 4);
        let first = row_rect(&layout, 0, 0.0);
        let third = row_rect(&layout, 2, 0.0);
        assert_eq!(third.y - first.y, ROW_H * 2.0);
        assert_eq!(row_rect(&layout, 2, 1.0).y, third.y - ROW_H);
        let (cx, cy) = row_rect(&layout, 2, 1.0).center();
        assert_eq!(row_at(&layout, cx, cy, 1.0, 10), Some(2));
        assert_eq!(row_at(&layout, cx, cy, 1.0, 2), None);
        assert_eq!(row_at(&layout, cx, layout.header.y + 2.0, 1.0, 10), None);
    }

    #[test]
    fn visible_rows_matches_content_height() {
        let layout = compute(900.0, 600.0, 4);
        assert_eq!(visible_rows(&layout), (layout.content.h / ROW_H) as usize);
        let zero = compute(
            900.0,
            TOOLBAR_H + METRICS_H + TABS_H + HEADER_H + STATUS_H,
            4,
        );
        assert_eq!(zero.content.h, 0.0);
        assert_eq!(visible_rows(&zero), 0);
    }

    #[test]
    fn cells_keep_column_x_and_take_row_y() {
        let layout = compute(900.0, 600.0, 4);
        let row = row_rect(&layout, 3, 0.0);
        let cells = cells(&layout.columns, row);
        assert_eq!(cells.name.x, layout.columns.name.x);
        assert_eq!(cells.name.w, layout.columns.name.w);
        assert_eq!(cells.name.y, row.y);
        assert_eq!(cells.name.h, row.h);
        assert_eq!(cells.state.right(), row.right());
    }

    #[test]
    fn service_cells_keep_column_x_and_take_row_y() {
        let layout = compute(900.0, 600.0, 0);
        let row = row_rect(&layout, 1, 0.0);
        let cells = service_cells(&layout.service_columns, row);
        assert_eq!(cells.name.x, layout.service_columns.name.x);
        assert_eq!(cells.name.y, row.y);
        assert_eq!(cells.sub.right(), row.right());
    }

    #[test]
    fn cpu_cell_splits_text_and_bar() {
        let layout = compute(900.0, 600.0, 4);
        let cell = cells(&layout.columns, row_rect(&layout, 0, 0.0)).cpu;
        let bar = cpu_bar(cell);
        let text = cpu_text(cell);
        assert_eq!(bar.w, BAR_W);
        assert!(bar.right() <= cell.right());
        assert!(text.right() <= bar.x);
        assert!(text.w > 0.0);
        assert!((bar.y - (cell.y + (cell.h - BAR_H) * 0.5)).abs() < 1e-6);
    }

    #[test]
    fn scroll_is_clamped_to_content() {
        assert_eq!(max_scroll(10, 12), 0.0);
        assert_eq!(max_scroll(40, 12), 28.0);
        assert_eq!(clamp_scroll(-3.0, 40, 12), 0.0);
        assert_eq!(clamp_scroll(99.0, 40, 12), 28.0);
        assert_eq!(clamp_scroll(5.0, 40, 12), 5.0);
    }
}
