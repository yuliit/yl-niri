//! 播放器布局：顶栏标签、主体视图、底部播放条与曲库行。
//!
//! 所有几何都按窗口尺寸推导，命中检测只看布局不碰状态，便于单测。

use yl_ui::{Rect, Spacing};

use crate::library::Repeat;

/// 顶栏高度：与其他组件共用同一档工具栏高度。
pub const TOP_H: f32 = Spacing::standard().toolbar();
/// 底部播放条高度。
pub const BAR_H: f32 = 92.0;
/// 曲库行高。
pub const ROW_H: f32 = 54.0;
/// 歌词行高（含行距）。
pub const LYRIC_ROW_H: f32 = 44.0;
/// 当前歌词行落在视图纵向的位置（相对高度 0..1），下方留出空间给下一句。
pub const LYRIC_ANCHOR: f32 = 0.42;
/// 播放控制按钮边长。
pub const CONTROL: f32 = 36.0;
/// 控制按钮间距。
pub const CONTROL_GAP: f32 = Spacing::standard().sm;
/// 进度条高度。
pub const PROGRESS_H: f32 = 6.0;
/// 顶栏标签宽度。
pub const TAB_W: f32 = 76.0;
/// 标签间距。
pub const TAB_GAP: f32 = Spacing::standard().xxs;
/// 主体内边距。
pub const PAD: f32 = Spacing::standard().lg;
/// 顶栏关闭按钮的视觉边长。
pub const CLOSE_SIZE: f32 = 32.0;
/// 关闭按钮最小命中边长。
pub const CLOSE_HIT: f32 = 44.0;

/// 主体视图。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Vinyl,
    Spectrum,
    Lyrics,
    List,
}

impl Tab {
    pub const ALL: [Tab; 4] =
        [Tab::Vinyl, Tab::Spectrum, Tab::Lyrics, Tab::List];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Vinyl => "唱片",
            Tab::Spectrum => "频谱",
            Tab::Lyrics => "歌词",
            Tab::List => "列表",
        }
    }

    /// 在 [`Tab::ALL`] 里的下标，供滑动指示器按「第几项」定位。
    pub fn index(self) -> usize {
        Tab::ALL.iter().position(|item| *item == self).unwrap_or(0)
    }
}

/// 播放条上的控制按钮。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Prev,
    Play,
    Next,
    Shuffle,
    Repeat,
}

impl Control {
    pub const ALL: [Control; 5] = [
        Control::Prev,
        Control::Play,
        Control::Next,
        Control::Shuffle,
        Control::Repeat,
    ];

    pub fn label(self, playing: bool) -> &'static str {
        match self {
            Control::Prev => "上一",
            Control::Play => {
                if playing {
                    "暂停"
                } else {
                    "播放"
                }
            }
            Control::Next => "下一",
            Control::Shuffle => "随机",
            Control::Repeat => "循环",
        }
    }

    /// 是否处于激活态（随机/循环开关）。
    pub fn active(self, shuffle: bool, repeat: Repeat) -> bool {
        match self {
            Control::Shuffle => shuffle,
            Control::Repeat => repeat != Repeat::Off,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub top: Rect,
    pub body: Rect,
    pub bar: Rect,
    pub progress: Rect,
    pub time: Rect,
}

pub fn compute(width: f32, height: f32) -> Layout {
    let width = width.max(1.0);
    let height = height.max(1.0);
    let top_h = TOP_H.min(height * 0.3);
    let bar_h = BAR_H.min(height * 0.4);
    let top = Rect::new(0.0, 0.0, width, top_h);
    let bar = Rect::new(0.0, (height - bar_h).max(top_h), width, bar_h);
    let body =
        Rect::new(0.0, top.bottom(), width, (bar.y - top.bottom()).max(0.0));
    let progress = Rect::new(0.0, bar.y, width, PROGRESS_H);
    let time =
        Rect::new(PAD, progress.bottom(), (width - PAD * 2.0).max(0.0), 18.0);
    Layout {
        top,
        body,
        bar,
        progress,
        time,
    }
}

/// 顶栏右侧的关闭按钮。
pub fn close_rect(layout: &Layout) -> Rect {
    let size = CLOSE_SIZE.min(layout.top.h);
    Rect::new(
        (layout.top.right() - PAD - size).max(layout.top.x),
        layout.top.y + (layout.top.h - size) * 0.5,
        size,
        size,
    )
}

/// 关闭按钮的命中区（比视觉尺寸大一圈，便于点击）。
pub fn close_at(layout: &Layout, x: f32, y: f32) -> bool {
    let rect = close_rect(layout);
    let grow = ((CLOSE_HIT - rect.w) * 0.5).max(0.0);
    Rect::new(
        rect.x - grow,
        rect.y - grow,
        rect.w + grow * 2.0,
        rect.h + grow * 2.0,
    )
    .contains(x, y)
}

/// 顶栏空白处是否是拖动把手：页头内、且不在关闭按钮与视图标签上。
pub fn title_at(layout: &Layout, x: f32, y: f32) -> bool {
    layout.top.contains(x, y)
        && !close_at(layout, x, y)
        && tab_at(layout, x, y).is_none()
}

/// 顶栏右侧的视图标签。
pub fn tab_rects(layout: &Layout) -> Vec<(Tab, Rect)> {
    let count = Tab::ALL.len() as f32;
    let total = count * TAB_W + (count - 1.0) * TAB_GAP;
    let y = layout.top.y + (layout.top.h - 28.0) * 0.5;
    let right = layout.top.right() - PAD - CLOSE_SIZE - TAB_GAP;
    let x0 = (right - total).max(PAD);
    Tab::ALL
        .iter()
        .enumerate()
        .map(|(i, tab)| {
            (
                *tab,
                Rect::new(x0 + i as f32 * (TAB_W + TAB_GAP), y, TAB_W, 28.0),
            )
        })
        .collect()
}

pub fn tab_at(layout: &Layout, x: f32, y: f32) -> Option<Tab> {
    tab_rects(layout)
        .into_iter()
        .find(|(_, rect)| rect.contains(x, y))
        .map(|(tab, _)| tab)
}

/// 播放条中间的控制按钮，整体水平居中。
pub fn control_rects(layout: &Layout) -> Vec<(Control, Rect)> {
    let count = Control::ALL.len() as f32;
    let total = count * CONTROL + (count - 1.0) * CONTROL_GAP;
    let x0 = layout.bar.center_x() - total * 0.5;
    let y = layout.time.bottom() + 8.0;
    Control::ALL
        .iter()
        .enumerate()
        .map(|(i, control)| {
            (
                *control,
                Rect::new(
                    x0 + i as f32 * (CONTROL + CONTROL_GAP),
                    y,
                    CONTROL,
                    CONTROL,
                ),
            )
        })
        .collect()
}

pub fn control_at(layout: &Layout, x: f32, y: f32) -> Option<Control> {
    control_rects(layout)
        .into_iter()
        .find(|(_, rect)| rect.contains(x, y))
        .map(|(control, _)| control)
}

/// 唱片视图里的圆盘区域。
pub fn disc_rect(layout: &Layout) -> Rect {
    let side = (layout.body.w.min(layout.body.h) * 0.78).max(0.0);
    Rect::new(
        layout.body.center_x() - side * 0.5,
        layout.body.center_y() - side * 0.5,
        side,
        side,
    )
}

/// 频谱视图里柱状图的绘制区域。
pub fn spectrum_rect(layout: &Layout) -> Rect {
    layout.body.shrink(PAD * 1.5)
}

/// 曲库列表可见区域。
pub fn list_rect(layout: &Layout) -> Rect {
    layout.body.shrink(PAD)
}

/// 歌词视图的文字区。
pub fn lyrics_rect(layout: &Layout) -> Rect {
    layout.body.shrink(PAD)
}

/// 第 `index` 行（`index` 是相对可见区的行号，0 起）。
pub fn row_rect(layout: &Layout, index: usize) -> Rect {
    let area = list_rect(layout);
    Rect::new(
        area.x,
        area.y + index as f32 * ROW_H,
        area.w,
        ROW_H.min((area.bottom() - area.y - index as f32 * ROW_H).max(0.0)),
    )
}

/// 命中行号（相对可见区）。
pub fn row_at(layout: &Layout, x: f32, y: f32) -> Option<usize> {
    let area = list_rect(layout);
    if !area.contains(x, y) {
        return None;
    }
    Some(((y - area.y) / ROW_H) as usize)
}

/// 可见区能放下多少行。
pub fn visible_rows(layout: &Layout) -> usize {
    (list_rect(layout).h / ROW_H).floor().max(0.0) as usize
}

/// 进度条上的横向位置换算成 0..=1。
pub fn progress_at(layout: &Layout, x: f32) -> f32 {
    let width = layout.progress.w.max(1.0);
    ((x - layout.progress.x) / width).clamp(0.0, 1.0)
}

/// 进度条的命中判定：条本身只有 6px 高，上下各放宽 10px 方便点中。
pub fn progress_point(layout: &Layout, x: f32, y: f32) -> Option<f32> {
    let bar = layout.progress;
    if x < bar.x || x > bar.right() {
        return None;
    }
    if y < bar.y - 10.0 || y > bar.bottom() + 10.0 {
        return None;
    }
    Some(progress_at(layout, x))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        compute(1100.0, 720.0)
    }

    #[test]
    fn regions_stack_without_overlap() {
        let l = layout();
        assert_eq!(l.top.y, 0.0);
        assert_eq!(l.top.bottom(), l.body.y);
        assert_eq!(l.body.bottom(), l.bar.y);
        assert_eq!(l.bar.bottom(), 720.0);
        assert_eq!(l.progress.y, l.bar.y);
        assert!(l.time.y >= l.progress.bottom());
        assert!(l.time.bottom() <= l.bar.bottom());
    }

    #[test]
    fn tiny_window_still_has_valid_regions() {
        let l = compute(200.0, 160.0);
        assert!(l.body.h >= 0.0);
        assert!(l.bar.h > 0.0);
        assert!(l.bar.bottom() <= 160.0 + 0.001);
        assert!(l.progress.w > 0.0);
    }

    #[test]
    fn tabs_are_right_aligned_and_clickable() {
        let l = layout();
        let rects = tab_rects(&l);
        assert_eq!(rects.len(), 4);
        let right = l.top.right() - PAD - CLOSE_SIZE - TAB_GAP;
        assert!((rects[3].1.right() - right).abs() < 0.01);
        for window in rects.windows(2) {
            assert!(
                window[0].1.right() <= window[1].1.x + 0.01,
                "标签不应重叠"
            );
        }
        let (tab, _) = rects[1];
        let center = rects[1].1.center();
        assert_eq!(tab_at(&l, center.0, center.1), Some(tab));
        assert_eq!(tab_at(&l, 10.0, 10.0), None);
        // 关闭按钮不能压在标签上。
        assert!(close_rect(&l).x >= rects[3].1.right());
    }

    #[test]
    fn close_button_sits_in_header_and_hits_wide() {
        let l = layout();
        let close = close_rect(&l);
        assert!(l.top.contains(close.center_x(), close.center_y()));
        assert!((close.right() - (l.top.right() - PAD)).abs() < 0.01);
        let (cx, cy) = close.center();
        assert!(close_at(&l, cx, cy));
        // 命中区比视觉尺寸大，按钮边缘外侧仍可点中。
        assert!(close_at(&l, close.x - 4.0, cy));
        assert!(!close_at(&l, l.top.center_x(), l.top.center_y()));
    }

    #[test]
    fn header_blank_is_the_drag_handle() {
        let l = layout();
        // 顶栏左侧空白处可以拖动窗口。
        assert!(title_at(&l, l.top.x + 40.0, l.top.center_y()));
        // 关闭按钮与视图标签上不能拖动，否则点它们会变成拖窗口。
        let close = close_rect(&l);
        assert!(!title_at(&l, close.center_x(), close.center_y()));
        let tab = tab_rects(&l)[0].1;
        assert!(!title_at(&l, tab.center_x(), tab.center_y()));
        // 主体与控制条不是拖动区。
        assert!(!title_at(&l, l.body.center_x(), l.body.center_y()));
        assert!(!title_at(&l, l.bar.center_x(), l.bar.center_y()));
    }

    #[test]
    fn controls_are_centered() {
        let l = layout();
        let rects = control_rects(&l);
        assert_eq!(rects.len(), 5);
        let first = rects[0].1.x;
        let last = rects[4].1.right();
        assert!(((first + last) * 0.5 - l.bar.center_x()).abs() < 0.01);
        let center = rects[1].1.center();
        assert_eq!(control_at(&l, center.0, center.1), Some(Control::Play));
        assert_eq!(control_at(&l, 0.0, 0.0), None);
    }

    #[test]
    fn control_labels_follow_state() {
        assert_eq!(Control::Play.label(true), "暂停");
        assert_eq!(Control::Play.label(false), "播放");
        assert!(Control::Shuffle.active(true, Repeat::Off));
        assert!(!Control::Repeat.active(false, Repeat::Off));
        assert!(Control::Repeat.active(false, Repeat::All));
        assert!(!Control::Prev.active(true, Repeat::All));
    }

    #[test]
    fn list_rows_hit_test() {
        let l = layout();
        let area = list_rect(&l);
        assert!(visible_rows(&l) >= 3);
        assert_eq!(row_at(&l, area.x + 10.0, area.y + 10.0), Some(0));
        let second = row_rect(&l, 1);
        assert_eq!(row_at(&l, second.x + 10.0, second.y + 10.0), Some(1));
        assert_eq!(row_at(&l, area.x - 5.0, area.y + 10.0), None);
    }

    #[test]
    fn lyrics_area_fits_inside_body() {
        let l = layout();
        let area = lyrics_rect(&l);
        assert!(area.w > 0.0 && area.h > 0.0);
        assert!(l.body.contains(area.x, area.y));
        assert!(area.right() <= l.body.right() + 0.01);
        assert!(area.bottom() <= l.body.bottom() + 0.01);
    }

    #[test]
    fn progress_maps_and_clamps() {
        let l = layout();
        assert_eq!(progress_at(&l, l.progress.x - 20.0), 0.0);
        assert_eq!(progress_at(&l, l.progress.right() + 20.0), 1.0);
        assert!((progress_at(&l, l.progress.center_x()) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn progress_point_widens_vertical_hit_area() {
        let l = layout();
        let y = l.progress.center_y();
        assert!(progress_point(&l, l.progress.center_x(), y).is_some());
        assert!(progress_point(&l, l.progress.center_x(), y - 8.0).is_some());
        assert!(progress_point(&l, l.progress.center_x(), y - 20.0).is_none());
        assert!(progress_point(&l, -4.0, y).is_none());
        assert!(progress_point(&l, l.progress.right() + 4.0, y).is_none());
    }

    #[test]
    fn disc_and_spectrum_fit_inside_body() {
        let l = layout();
        let disc = disc_rect(&l);
        assert!(disc.w > 0.0 && disc.h > 0.0);
        assert!(
            disc.x >= l.body.x - 0.01 && disc.right() <= l.body.right() + 0.01
        );
        let spectrum = spectrum_rect(&l);
        assert!(spectrum.w > 0.0 && spectrum.h > 0.0);
        assert!(l.body.contains(spectrum.x, spectrum.y));
    }
}
