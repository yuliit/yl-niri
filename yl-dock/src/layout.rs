//! 底部 Dock 的几何：一行图标格，纯计算不碰画布。
//!
//! 表面分两层：贴底的玻璃底板，和它上方一片透明留白。底板高度只够放
//! 一排图标；留白是给「手风琴」放大用的——指针停在哪一个图标上，它和
//! 两侧邻居一起长高，撑出底板顶边，像 macOS 的 Dock。
//!
//! 横向不重排：每一格绕自己的中心长大，格子中心一动不动，所以指针扫过
//! 整行时不会有任何一格左右滑。表面两侧留的透明宽度只为了边缘图标的悬
//! 停标签不被裁掉，多出来的部分靠输入区域裁掉（见 `App::set_input_region`），
//! 不抢底下窗口的点击。

use std::f32::consts::PI;

use yl_ui::geom::Rect;

/// 一个图标格的边长（未放大时）。
pub const ICON_CELL: f32 = 36.0;
/// 相邻图标格之间的间隙。
pub const GAP: f32 = 6.0;
/// 底板左右留白。
pub const PAD_X: f32 = 10.0;
/// 底板上下留白。
pub const PAD_Y: f32 = 5.0;
/// 悬停图标的最大放大比例。
///
/// 格距是 `ICON_CELL + GAP`，比图标本身只多出 6 像素，横向又不重排，所以
/// 这个比例不能大过 1.33 太多：再大，相邻两格同时长到最大时就会叠在一起。
pub const MAX_GROW: f32 = 0.28;
/// 按下时图标缩小的比例。
pub const PRESS_SHRINK: f32 = 0.08;
/// 悬停标签条的高度。
pub const LABEL_H: f32 = 14.0;
/// 标签条与图标之间的间隙。
pub const LABEL_GAP: f32 = 3.0;
/// 玻璃底板高度：上下留白 + 一格图标。
pub const BAR_HEIGHT: u32 = 46;
/// 玻璃底板的圆角半径。
pub const RADIUS: f32 = 14.0;
/// 同上的浮点版本，绘制时用。
pub const BAR_H: f32 = BAR_HEIGHT as f32;
/// 放大后图标顶出底板的高度。
pub const LIFT: f32 = ICON_CELL * MAX_GROW;
/// 启动弹跳的最高点：点下去之后图标离地跳起这么多像素。
pub const BOUNCE_H: f32 = 12.0;
/// 启动弹跳的时长。两下弹完就落地，和 macOS 的 Dock 差不多。
pub const BOUNCE_MS: u32 = 560;
/// 表面左右各多留的透明宽度：边缘图标的悬停标签靠它不被裁掉。
pub const OVERFLOW: f32 = 24.0;
/// 表面高度：底板 + 放大顶出的高度 + 启动弹跳的高度 + 悬停标签 + 间隙。
/// 取整向上，留白宁可多半个像素也不把长高的图标顶边裁掉。
///
/// `f32::ceil` 在 const 里从 1.90 才稳定，而这里声明的 MSRV 是 1.75；
/// 本项目用 stable 工具链构建，缺了这个就只剩截断，会少留半个像素。
#[allow(clippy::incompatible_msrv)]
pub const HEIGHT: u32 = BAR_HEIGHT
    + (LIFT + BOUNCE_H).ceil() as u32
    + LABEL_H.ceil() as u32
    + LABEL_GAP.ceil() as u32;

/// 一帧 Dock 的布局结果。
#[derive(Clone, Debug, PartialEq)]
pub struct DockLayout {
    /// 玻璃底板。
    pub glass: Rect,
    /// 每个图标的命中格，顺序与应用清单一致。命中测试永远用这一份：
    /// 放大只影响画出来的位置，不影响点击判定，指针才不会在邻居之间抖。
    pub cells: Vec<Rect>,
}

/// 摆 `count` 个图标所需的底板宽度。
pub fn width(count: usize) -> u32 {
    let count = count.max(1) as f32;
    let row = count * ICON_CELL + (count - 1.0) * GAP;
    (row + PAD_X * 2.0).round() as u32
}

/// 创建表面用的宽度：底板再向两侧各留一段放大用的透明宽度。
pub fn surface_width(count: usize) -> u32 {
    (width(count) as f32 + OVERFLOW * 2.0).round() as u32
}

/// 按表面矩形排出图标行。
///
/// 合成器可能给出比 [`surface_width`] 更窄的表面（比如屏幕比 Dock 还窄
/// 时被裁），所以图标行按实际宽度居中，底板再包住这一行。
pub fn compute(surface: Rect, count: usize) -> DockLayout {
    let count = count.max(1);
    let row = count as f32 * ICON_CELL + (count as f32 - 1.0) * GAP;
    let x = surface.x + (surface.w - row) * 0.5;
    let glass = Rect::new(
        x - PAD_X,
        surface.y + surface.h - BAR_H,
        row + PAD_X * 2.0,
        BAR_H,
    );
    // 图标格贴底板内缘对齐：放大时从底边往上长，底边永远不动。
    let bottom = glass.bottom() - PAD_Y;
    let cells = (0..count)
        .map(|index| {
            Rect::new(
                x + index as f32 * (ICON_CELL + GAP),
                bottom - ICON_CELL,
                ICON_CELL,
                ICON_CELL,
            )
        })
        .collect();
    DockLayout { glass, cells }
}

/// 放大的横向作用半径（像素）：指针离某一格的中心超过这个距离，那一格
/// 就完全不长。半径是按像素给的，不是按「隔了几格」，所以指针在两格之间
/// 时左右两边拿到的放大程度是连续的。
pub const SPREAD: f32 = 2.4 * (ICON_CELL + GAP);

/// 指针离某一格 `distance` 像素时，那一格的放大进度（0 不放大，1 长满）。
///
/// 曲线在半径边界处一阶导为 0，指针扫进扫出时不会有折角；顶点是一段很
/// 平的高原，指针停在图标上时整格稳定长满，不会随一像素抖动在 99% 和
/// 100% 之间来回。
fn bump(distance: f32) -> f32 {
    if distance >= SPREAD {
        return 0.0;
    }
    let t = 1.0 - distance / SPREAD;
    t * t * (3.0 - 2.0 * t)
}

/// 按指针的横向位置算每一格的放大进度。
///
/// 这是 Dock 手风琴的核心：放大程度直接由「指针离这一格有多远」决定，
/// 不经过「指针停在第几格」这种离散状态，也不给每一格单独跑一条朝 0/1
/// 跳变的弹簧。指针连续移动，每一格就连续长大；一帧跨过好几格也只是这
/// 条曲线被采样得更疏，不会出现「这一格突然弹满、那一格突然缩回」的抽
/// 搐——那正是快速左右划时整行发抖的来源。
pub fn magnify(base: &DockLayout, pointer: Option<f32>) -> Vec<f32> {
    let Some(pointer) = pointer else {
        return vec![0.0; base.cells.len()];
    };
    base.cells
        .iter()
        .map(|cell| bump((cell.center_x() - pointer).abs()))
        .collect()
}

/// 一格最终的放大倍数：指针驱动的放大进度，再叠上按下时的收缩。
pub fn scale_of(growth: f32, press: f32) -> f32 {
    1.0 + MAX_GROW * growth.clamp(0.0, 1.0)
        - PRESS_SHRINK * press.clamp(0.0, 1.0)
}

/// 启动弹跳：`progress` 从 0 走到 1，图标离地弹两下再落回格子。
///
/// 曲线是「半个正弦的绝对值 × 线性衰减」：每次触底时速度最大、落地干脆，
/// 第二下只有第一下的三分之一高，和 macOS 的 Dock 一个节奏。全程是
/// `progress` 的连续函数，所以中途被打断（窗口提前出来、又点了一次）也不会
/// 跳一下。
pub fn bounce(progress: f32) -> f32 {
    let p = progress.clamp(0.0, 1.0);
    // 线性衰减让第一下的顶点只到 3/4，乘回 4/3 才让最高点正好是
    // `BOUNCE_H`；第二下随之降到三分之一，节奏就是「大跳一下、小跳一下」。
    BOUNCE_H * (PI * 2.0 * p).sin().abs() * (1.0 - p) * (4.0 / 3.0)
}

/// 按放大倍数把每一格绕自己的中心放大。
///
/// macOS 的 Dock 是这么做的：格子（也就是点击位）始终待在原地，只有图标
/// 本身从底边往上长大，横向以格子中心为准两边各长一半。整行因此完全不
/// 重排——指针扫过一排图标时，任何一格都不会左右挪动，也就没有任何可以
/// 抖的地方。
///
/// 之前那版把「多出来的宽度」沿整行做了一次平移，让邻居往两边让开：平移
/// 是全行的刚体位移，锚点稍微一动整排就一起跳，快速左右划时单帧能来回
/// 摆好几个像素，看着就是发抖。放大本来就只该发生在纵向和图标自身的横向
/// 外扩上，横向排布该一动不动。
pub fn magnified(base: &DockLayout, scales: &[f32]) -> Vec<Rect> {
    base.cells
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            let side = ICON_CELL * scales.get(index).copied().unwrap_or(1.0);
            Rect::new(
                cell.center_x() - side * 0.5,
                cell.bottom() - side,
                side,
                side,
            )
        })
        .collect()
}

/// 悬停标签的位置：浮在被悬停图标的正上方。
pub fn label(cell: Rect, text_width: f32) -> Rect {
    let width = (text_width + LABEL_H).min(cell.w.max(LABEL_H * 3.0) * 2.0);
    Rect::new(
        cell.center_x() - width * 0.5,
        cell.y - LABEL_GAP - LABEL_H,
        width,
        LABEL_H,
    )
}

/// 命中测试：返回指针下的图标下标。
///
/// 判定永远用未放大的基准格：放大只改画出来的位置，不改点击目标，指针
/// 才不会在邻居之间来回抖。两处「空洞」要补掉，否则快速划动时指针偶尔
/// 落进去，悬停会掉一帧、整行跟着缩一下：
///
/// * 水平方向每格向两侧各扩半个间隙，整行连成一片，图标之间没有死区；
/// * 垂直方向用底板范围而不是格子范围，图标格上下各有留白，指针贴着
///   底板边缘扫过时同样算在 Dock 上。
pub fn hit(layout: &DockLayout, x: f32, y: f32) -> Option<usize> {
    if y < layout.glass.y || y > layout.glass.bottom() {
        return None;
    }
    let reach = GAP * 0.5;
    layout
        .cells
        .iter()
        .position(|cell| x >= cell.x - reach && x <= cell.right() + reach)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface(count: usize) -> Rect {
        Rect::new(0.0, 0.0, surface_width(count) as f32, HEIGHT as f32)
    }

    #[test]
    fn width_grows_with_icons() {
        assert_eq!(width(1), (ICON_CELL + PAD_X * 2.0) as u32);
        assert_eq!(
            width(9),
            (9.0 * ICON_CELL + 8.0 * GAP + PAD_X * 2.0) as u32
        );
        assert_eq!(surface_width(9), (width(9) as f32 + OVERFLOW * 2.0) as u32);
    }

    #[test]
    fn single_icon_sits_centered() {
        let layout = compute(surface(1), 1);
        let cell = layout.cells[0];
        assert!((cell.center_x() - surface(1).center_x()).abs() < 0.01);
        assert_eq!(layout.glass.w, width(1) as f32);
    }

    #[test]
    fn icons_share_one_row_and_stay_inside_the_glass() {
        let layout = compute(surface(9), 9);
        let first = layout.cells[0];
        let last = *layout.cells.last().unwrap();
        assert!((first.y - last.y).abs() < 0.01);
        assert!(first.x >= layout.glass.x);
        assert!(last.right() <= layout.glass.right());
        assert!(last.bottom() <= layout.glass.bottom());
    }

    #[test]
    fn hit_returns_the_icon_under_the_pointer() {
        let layout = compute(surface(5), 5);
        let third = layout.cells[2];
        assert_eq!(hit(&layout, third.center_x(), third.center_y()), Some(2));
        assert_eq!(hit(&layout, -4.0, third.center_y()), None);
        assert_eq!(hit(&layout, third.center_x(), 0.0), None);
    }

    #[test]
    fn glass_sits_on_the_screen_edge() {
        let layout = compute(surface(4), 4);
        assert_eq!(layout.glass.bottom(), HEIGHT as f32);
        assert_eq!(layout.glass.h, BAR_H);
        assert!(layout.cells.last().unwrap().bottom() <= layout.glass.bottom());
    }

    /// 指针停在 `pointer` 时每一格的放大倍数。
    fn scales_at(base: &DockLayout, pointer: Option<f32>) -> Vec<f32> {
        magnify(base, pointer)
            .into_iter()
            .map(|growth| scale_of(growth, 0.0))
            .collect()
    }

    /// 指针停在第 `index` 格中心时的放大倍数。
    fn scales_over(base: &DockLayout, index: usize) -> Vec<f32> {
        scales_at(base, Some(base.cells[index].center_x()))
    }

    #[test]
    fn rest_scales_reproduce_the_base_layout() {
        let base = compute(surface(7), 7);
        let cells = magnified(&base, &scales_at(&base, None));
        for (index, cell) in cells.iter().enumerate() {
            assert!((cell.x - base.cells[index].x).abs() < 0.01);
            assert!((cell.y - base.cells[index].y).abs() < 0.01);
            assert!((cell.w - ICON_CELL).abs() < 0.01);
        }
    }

    #[test]
    fn icons_grow_around_their_own_center() {
        let base = compute(surface(7), 7);
        let cells = magnified(&base, &scales_over(&base, 3));
        // 每一格的横向中心都和基准格一模一样：整行不重排，谁也不会被挤走。
        for (index, cell) in cells.iter().enumerate() {
            let drift = (cell.center_x() - base.cells[index].center_x()).abs();
            assert!(drift < 0.01, "第 {index} 格横向漂了 {drift} 像素");
            assert!((cell.bottom() - base.cells[index].bottom()).abs() < 0.01);
        }
        // 指针底下那格长满，而且是从底边往上长。
        assert!(cells[3].h > ICON_CELL * 1.25);
        assert!(cells[3].y < base.cells[3].y - 1.0);
        // 邻居按距离依次变矮，半径外恢复原样；左右对称。
        assert!(cells[3].h > cells[2].h);
        assert!(cells[2].h > cells[1].h);
        assert!(cells[1].h > cells[0].h);
        assert!((cells[2].h - cells[4].h).abs() < 0.01);
        assert!((cells[6].h - ICON_CELL).abs() < 0.01);
    }

    #[test]
    fn sweeping_across_icons_never_moves_a_slot() {
        let base = compute(surface(9), 9);
        // 指针从第 3 格中心匀速划到第 4 格中心，每步只走半像素。
        let from = base.cells[3].center_x();
        let to = base.cells[4].center_x();
        let steps = ((to - from) * 2.0) as usize;
        let mut previous: Option<Vec<Rect>> = None;
        for step in 0..=steps {
            let pointer = from + (to - from) * step as f32 / steps as f32;
            let cells = magnified(&base, &scales_at(&base, Some(pointer)));
            for (index, cell) in cells.iter().enumerate() {
                // 格子中心永远不动，只有图标自身在长高/变矮。
                assert!(
                    (cell.center_x() - base.cells[index].center_x()).abs() < 0.01,
                    "第 {step} 步第 {index} 格的横向中心跑了"
                );
                if let Some(previous) = previous.as_ref() {
                    let jump = (cell.x - previous[index].x).abs();
                    assert!(
                        jump < 1.0,
                        "第 {step} 步第 {index} 格横向跳了 {jump} 像素"
                    );
                }
            }
            previous = Some(cells);
        }
    }

    #[test]
    fn fast_sweep_never_makes_an_icon_backtrack() {
        let base = compute(surface(9), 9);
        // 指针以 12 像素一帧的速度扫过整行（120fps 下约 1400px/s）。
        // 格子中心必须纹丝不动；图标左边缘也只能因为自身长高、变矮而先退
        // 后进，不能来回抖。
        let mut previous: Option<Vec<Rect>> = None;
        let mut flips = [0u32; 9];
        let mut direction = [0.0f32; 9];
        for step in 0..=60 {
            let pointer = base.cells[0].center_x() + 12.0 * step as f32;
            let cells = magnified(&base, &scales_at(&base, Some(pointer)));
            for (index, cell) in cells.iter().enumerate() {
                let drift =
                    (cell.center_x() - base.cells[index].center_x()).abs();
                assert!(
                    drift < 0.01,
                    "第 {step} 步第 {index} 格横向漂了 {drift} 像素"
                );
            }
            if let Some(previous) = previous.as_ref() {
                for (index, cell) in cells.iter().enumerate() {
                    let delta = cell.x - previous[index].x;
                    if delta.abs() > 0.05 {
                        if direction[index] != 0.0
                            && delta.signum() != direction[index]
                        {
                            flips[index] += 1;
                        }
                        direction[index] = delta.signum();
                    }
                }
            }
            previous = Some(cells);
        }
        for (index, flips) in flips.iter().enumerate() {
            assert!(*flips <= 1, "第 {index} 格来回抖了 {flips} 次");
        }
    }

    #[test]
    fn hovered_icon_never_drifts_far_from_the_pointer() {
        let base = compute(surface(9), 9);
        // 指针停在哪一格，那一格就原地长高，一个像素都不偏，指针因此不会
        // 因为图标滑走而掉悬停。
        for index in 0..9 {
            let cells = magnified(&base, &scales_over(&base, index));
            let drift =
                (cells[index].center_x() - base.cells[index].center_x()).abs();
            assert!(drift < 0.01, "第 {index} 格偏移了 {drift} 像素");
        }
    }

    #[test]
    fn magnified_row_stays_inside_the_surface() {
        let base = compute(surface(9), 9);
        let bounds = surface(9);
        for index in 0..9 {
            let cells = magnified(&base, &scales_over(&base, index));
            assert!(cells[0].x >= bounds.x);
            assert!(cells[8].right() <= bounds.right());
        }
    }

    #[test]
    fn gaps_and_padding_are_not_dead_zones() {
        let layout = compute(surface(4), 4);
        let first = layout.cells[0];
        // 两格正中间的间隙也要落到某一格上，快速划动才不会掉帧。
        let gap = first.right() + GAP * 0.5;
        assert_eq!(hit(&layout, gap, first.center_y()), Some(0));
        // 底板上下留白里同样算在 Dock 上。
        let second = layout.cells[1];
        assert_eq!(
            hit(&layout, second.center_x(), layout.glass.y + 1.0),
            Some(1)
        );
        assert_eq!(
            hit(&layout, second.center_x(), layout.glass.bottom() - 1.0),
            Some(1)
        );
        // 底板之外仍然不算。
        assert_eq!(hit(&layout, second.center_x(), layout.glass.y - 1.0), None);
    }

    #[test]
    fn neighbours_grow_with_a_falloff() {
        let base = compute(surface(7), 7);
        let scales = scales_over(&base, 3);
        assert!(scales[3] > scales[2]);
        assert!(scales[2] > scales[1]);
        assert!(scales[1] > scales[0]);
        // 半径之外完全不受影响。
        assert!((scales[0] - 1.0).abs() < 0.01);
    }

    #[test]
    fn press_shrinks_the_pressed_icon() {
        assert!(scale_of(0.0, 1.0) < 1.0);
        assert!((scale_of(0.0, 0.0) - 1.0).abs() < 0.01);
        // 按下只是压一档，不该把放大整个抵消掉。
        assert!(scale_of(1.0, 1.0) > 1.0);
    }

    #[test]
    fn label_floats_above_the_cell() {
        let base = compute(surface(3), 3);
        let cell = base.cells[1];
        let label = label(cell, 60.0);
        assert!(label.bottom() <= cell.y);
        assert!((label.center_x() - cell.center_x()).abs() < 0.01);
    }

    #[test]
    fn the_band_above_the_bar_fits_the_magnified_icon_and_label() {
        let base = compute(surface(5), 5);
        // 底板以上那段透明留白够放下「长高的高度 + 起跳的高度 + 标签 +
        // 间隙」，取整只会多出不到一像素。
        let needed = LIFT + BOUNCE_H + LABEL_H + LABEL_GAP;
        let band = base.glass.y;
        assert!(band >= needed);
        assert!(band < needed + 1.0);
        let cells = magnified(&base, &scales_over(&base, 2));
        let label = label(cells[2], 40.0);
        assert!(label.y >= surface(5).y);
    }

    #[test]
    fn launch_bounce_lands_and_gets_lower_each_time() {
        // 起跳点、落地都是零，中途两次离地，第二下比第一下矮。
        assert!(bounce(0.0).abs() < 0.01);
        assert!(bounce(1.0).abs() < 0.01);
        let first = bounce(0.25);
        let second = bounce(0.75);
        assert!((first - BOUNCE_H).abs() < 0.01);
        assert!((second - BOUNCE_H / 3.0).abs() < 0.01);
        // 两次触底（0.5 处）真的踩到地上，不会悬在半空。
        assert!(bounce(0.5).abs() < 0.01);
        // 全程连续：相邻取样之间不出现整像素级的跳变。
        let mut previous = bounce(0.0);
        for step in 1..=200 {
            let here = bounce(step as f32 / 200.0);
            assert!((here - previous).abs() < 1.0, "第 {step} 步跳了");
            previous = here;
        }
    }

    #[test]
    fn extra_surface_width_keeps_the_row_centered() {
        let wide = Rect::new(0.0, 0.0, 900.0, HEIGHT as f32);
        let layout = compute(wide, 3);
        let row_center = layout.cells[0].x
            + (layout.cells[2].right() - layout.cells[0].x) * 0.5;
        assert!((row_center - wide.center_x()).abs() < 0.01);
        assert_eq!(layout.glass.x, layout.cells[0].x - PAD_X);
    }
}