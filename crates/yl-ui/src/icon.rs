//! 状态栏与各组件的图标。
//!
//! 全部按 Material Symbols 的 24 网格绘制：统一 2 单位线宽、统一圆角、统一
//! `2..22` 安全区。状态栏只有 16px，靠比例写坐标会让每个图标各占一块，
//! 看起来有的满格有的缩成一小团；换成固定网格后所有图标的视觉尺寸一致。

use crate::geom::{radius_all, Rect};
use crate::paint::{Canvas, Color};

const GRID: f32 = 24.0;

/// 图标在 24 网格里实际画出来的外框（单位：网格单位）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub w: f32,
    pub h: f32,
}

impl Ink {
    pub const fn new(w: f32, h: f32) -> Self {
        Self { w, h }
    }

    /// 想让墨迹高度等于 `height` 时，`Grid::new` 需要的正方形边长。
    pub fn frame(self, height: f32) -> f32 {
        GRID * height / self.h
    }

    /// 这个视觉高度下墨迹的实际宽度：排布按它留位，图标才不会互相压住。
    pub fn width(self, height: f32) -> f32 {
        self.w * height / self.h
    }
}

fn square(rect: Rect) -> Rect {
    let size = rect.w.min(rect.h);
    rect.centered(size, size)
}

/// 24 网格坐标到画布坐标的映射，附带标准线宽与圆角换算。
struct Grid {
    origin: (f32, f32),
    unit: f32,
}

impl Grid {
    fn new(rect: Rect) -> Self {
        let box_ = square(rect);
        Self {
            origin: (box_.x, box_.y),
            unit: box_.w / GRID,
        }
    }

    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.origin.0 + x * self.unit, self.origin.1 + y * self.unit)
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        let (x, y) = self.at(x, y);
        Rect::new(x, y, w * self.unit, h * self.unit)
    }

    fn len(&self, value: f32) -> f32 {
        value * self.unit
    }

    /// 主笔线宽：Material 的 2dp。
    fn w(&self) -> f32 {
        (self.unit * 2.0).clamp(1.0, 3.0)
    }

    /// 次级线宽：细一号，用于插脚、网线这类附属笔画。
    fn thin(&self) -> f32 {
        (self.unit * 1.5).clamp(0.8, 2.5)
    }
}

fn polyline(
    canvas: &mut Canvas,
    g: &Grid,
    points: &[(f32, f32)],
    width: f32,
    color: Color,
) {
    for pair in points.windows(2) {
        canvas.stroke_line(
            g.at(pair[0].0, pair[0].1),
            g.at(pair[1].0, pair[1].1),
            width,
            color,
        );
    }
}

fn polygon(
    canvas: &mut Canvas,
    g: &Grid,
    points: &[(f32, f32)],
    width: f32,
    color: Color,
) {
    polyline(canvas, g, points, width, color);
    let (first, last) = (points[0], points[points.len() - 1]);
    canvas.stroke_line(
        g.at(last.0, last.1),
        g.at(first.0, first.1),
        width,
        color,
    );
}

/// 电池墨迹：横放的电池芯 + 右侧电极。
pub const BATTERY_INK: Ink = Ink::new(18.75, 16.5);

pub fn battery(
    canvas: &mut Canvas,
    rect: Rect,
    percent: f32,
    charging: bool,
    color: Color,
) {
    let g = Grid::new(rect);
    let w = g.w();
    // 电池芯按 16 单位高画：横向电池如果只占 11 单位高，缩到 16px 视觉
    // 高度时会被迫横向拉宽到 26px，一排图标里显得特别长。
    let body = g.rect(2.5, 4.0, 15.5, 16.0);
    canvas.stroke_rounded_rect(body, radius_all(g.len(2.0)), w, color);
    canvas.fill_rounded_rect(
        g.rect(18.5, 9.5, 2.0, 5.0),
        radius_all(g.len(0.8)),
        color,
    );

    let ratio = percent.clamp(0.0, 1.0);
    if ratio > 0.03 && !charging {
        let inner = body.shrink(w * 1.7);
        let fill = Rect::new(
            inner.x,
            inner.y,
            (inner.w * ratio).max(g.len(1.2)),
            inner.h,
        );
        canvas.fill_rounded_rect(fill, radius_all(g.len(1.0)), color);
    }

    if charging {
        let wide = w * 1.25;
        canvas.stroke_line(g.at(12.5, 6.0), g.at(9.5, 11.5), wide, color);
        canvas.stroke_line(g.at(9.5, 11.5), g.at(11.5, 11.5), wide, color);
        canvas.stroke_line(g.at(11.5, 11.5), g.at(8.5, 18.0), wide, color);
    }
}

/// Wi-Fi 墨迹：以信号源为圆心的两道弧。
pub const WIFI_INK: Ink = Ink::new(19.5, 16.5);

pub fn wifi(canvas: &mut Canvas, rect: Rect, level: u8, color: Color) {
    let g = Grid::new(rect);
    // 加粗的扇形弧：16px 下 2 单位细弧只剩 1px 灰线，加粗到 3 单位后
    // 每道弧都占满 2px，两道弧之间还留得下 1px 空白，不会糊成一团。
    let (cx, cy) = g.at(12.0, 18.8);
    canvas.fill_circle(cx, cy, g.len(2.4), color);

    let level = level.min(4);
    let waves = match level {
        0 => 0,
        1..=2 => 1,
        _ => 2,
    };
    for ring in 0..waves {
        let radius = g.len(6.4 + ring as f32 * 5.0);
        canvas.stroke_arc(cx, cy, radius, g.len(3.0), 220.0, 100.0, color);
    }
}

/// 有线网络墨迹：三个节点连成的三角拓扑。
pub const NETWORK_INK: Ink = Ink::new(18.0, 19.5);

pub fn network(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    // 参考 Material Symbols 的 `lan` 图标画：三个节点连成一个三角拓扑。放弃
    // 自创造型，是因为系统级图标用户早就眼熟了，认它比认一个自己画的插头
    // 快得多。
    //
    // 16px 下的取舍：节点用实心小圆（直径约 4px）而不是空心环——空心环在
    // 这个尺寸只剩一圈半透明灰边，糊得比实心点还厉害；连线压到 1px 并把
    // 底边对齐到像素中心（18.75），否则线跨两行会渲染成 2px 粗横杠，把三角
    // 压成「下划线」。三角内部留空，整块图形才不会糊成一团。
    let (top_x, top_y) = g.at(12.0, 5.5);
    let (left_x, left_y) = g.at(6.0, 18.75);
    let (right_x, right_y) = g.at(18.0, 18.75);

    let w = g.len(1.5);
    canvas.stroke_line((top_x, top_y), (left_x, left_y), w, color);
    canvas.stroke_line((top_x, top_y), (right_x, right_y), w, color);
    canvas.stroke_line((left_x, left_y), (right_x, right_y), w, color);

    let node = g.len(2.6);
    canvas.fill_circle(top_x, top_y, node, color);
    canvas.fill_circle(left_x, left_y, node, color);
    canvas.fill_circle(right_x, right_y, node, color);
}

/// 音量墨迹：喇叭 + 两道弧（按满音量的最宽情况算）。
pub const VOLUME_INK: Ink = Ink::new(21.0, 18.0);

pub fn volume(
    canvas: &mut Canvas,
    rect: Rect,
    level: f32,
    muted: bool,
    color: Color,
) {
    let g = Grid::new(rect);
    let w = g.w();
    // 喇叭整体抬到 18 单位高：原来只有 15 单位，缩到 16px 视觉高度时
    // 横向要拉到 24px，比旁边的图标长出一大截。
    canvas.fill_rect(g.rect(2.5, 7.0, 5.0, 10.0), color);
    fill_triangle(
        canvas,
        g.at(7.5, 7.0),
        g.at(13.0, 3.0),
        g.at(13.0, 21.0),
        color,
    );
    fill_triangle(
        canvas,
        g.at(7.5, 7.0),
        g.at(13.0, 21.0),
        g.at(7.5, 17.0),
        color,
    );

    if muted || level <= 0.0 {
        canvas.stroke_line(g.at(15.5, 9.0), g.at(21.0, 15.0), w * 1.1, color);
        canvas.stroke_line(g.at(21.0, 9.0), g.at(15.5, 15.0), w * 1.1, color);
        return;
    }

    let waves = if level > 0.66 { 2 } else { 1 };
    let (cx, cy) = g.at(13.0, 12.0);
    for index in 0..waves {
        let radius = g.len(5.6 + index as f32 * 2.8);
        canvas.stroke_arc(cx, cy, radius, w * 1.3, -48.0, 96.0, color);
    }
}

pub fn mic(
    canvas: &mut Canvas,
    rect: Rect,
    level: f32,
    muted: bool,
    color: Color,
) {
    let g = Grid::new(rect);
    let w = g.w();
    let capsule = g.rect(9.0, 2.5, 6.0, 11.5);
    canvas.stroke_rounded_rect(capsule, radius_all(g.len(3.0)), w, color);

    if level > 0.0 && !muted {
        let ratio = level.clamp(0.0, 1.0);
        let inner = capsule.shrink(w * 1.8);
        let fill = Rect::new(
            inner.x,
            inner.bottom() - inner.h * ratio,
            inner.w,
            inner.h * ratio,
        );
        canvas.fill_rounded_rect(
            fill,
            radius_all(g.len(2.0)),
            color.fade(0.55),
        );
    }

    let (cx, cy) = g.at(12.0, 11.0);
    canvas.stroke_arc(cx, cy, g.len(6.0), w, 15.0, 150.0, color);
    canvas.stroke_line(g.at(12.0, 17.0), g.at(12.0, 21.0), w, color);
    canvas.stroke_line(g.at(8.0, 21.0), g.at(16.0, 21.0), w, color);

    if muted {
        canvas.stroke_line(g.at(6.5, 4.5), g.at(17.5, 18.0), w, color);
    }
}

/// 蓝牙墨迹：一条竖线加两个三角，天生窄高。
pub const BLUETOOTH_INK: Ink = Ink::new(9.75, 21.0);

pub fn bluetooth(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_line(g.at(8.5, 2.5), g.at(8.5, 21.5), w, color);
    fill_triangle(
        canvas,
        g.at(8.5, 2.5),
        g.at(17.5, 7.5),
        g.at(8.5, 12.5),
        color,
    );
    fill_triangle(
        canvas,
        g.at(8.5, 11.5),
        g.at(17.5, 16.5),
        g.at(8.5, 21.5),
        color,
    );
}

pub fn dot(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let (cx, cy) = g.at(12.0, 12.0);
    canvas.fill_circle(cx, cy, g.len(2.2), color);
}

/// 托盘折叠按钮墨迹：一枚方形圆角外框。
pub const TRAY_CHIP_INK: Ink = Ink::new(18.0, 18.0);

pub fn tray_chip(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    canvas.stroke_rounded_rect(
        g.rect(3.5, 3.5, 17.0, 17.0),
        radius_all(g.len(4.0)),
        g.w(),
        color,
    );
}

pub fn updates(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_line(g.at(12.0, 2.5), g.at(12.0, 15.0), w, color);
    canvas.stroke_line(g.at(7.5, 10.5), g.at(12.0, 15.0), w, color);
    canvas.stroke_line(g.at(16.5, 10.5), g.at(12.0, 15.0), w, color);
    canvas.stroke_line(g.at(4.5, 19.5), g.at(19.5, 19.5), w, color);
}

/// 开始菜单入口：2×2 实心磁贴。墨迹铺满 3..21 的方形区域。
pub const TILES_INK: Ink = Ink::new(18.0, 18.75);

pub fn panel_tiles(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    // 2×2 圆角方块。按 24 网格画满 8.5 单位、间隙只留 2 单位时，16px 下
    // 上下两块会被抗锯齿糊在一起，整幅图变成两根竖条，远看即个暂停符号；
    // 这里缩到 7 单位、把间隙拉到 4 单位，四块各自独立，才读得出「四宫格」。
    for row in 0..2 {
        for col in 0..2 {
            let x = 3.0 + col as f32 * 11.0;
            let y = 3.0 + row as f32 * 11.0;
            let tile = g.rect(x, y, 7.0, 7.0);
            canvas.fill_rounded_rect(tile, radius_all(g.len(1.8)), color);
        }
    }
}

/// 快捷设置墨迹：横向长胶囊，高度与其它图标一致，只比它们宽一点。
pub const QUICK_INK: Ink = Ink::new(21.0, 16.5);

/// 快捷设置入口：一枚「开」状态的拨动开关。
pub fn quick_toggle(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let body = g.rect(2.0, 4.0, 20.0, 16.0);
    canvas.stroke_rounded_rect(body, radius_all(g.len(8.0)), g.w(), color);
    // 滑块靠右：开关处于「开」的状态，一眼看出是可切换的东西。滑块与
    // 胶囊内壁之间要留出明显空隙，否则 16px 下两者抗锯齿后糊成一块实心。
    let (kx, ky) = g.at(16.0, 12.0);
    canvas.fill_circle(kx, ky, g.len(3.0), color);
}

/// 启动器图标：一枚竖直起飞的火箭（Launchpad 的意象）。
pub fn launcher(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.len(1.6).clamp(1.0, 2.2);
    // 机身：竖胶囊，顶部的圆角被头锥盖住，只留底部两个圆角。
    let body = g.rect(8.6, 8.0, 6.8, 9.6);
    canvas.stroke_rounded_rect(body, radius_all(g.len(1.8)), w, color);
    // 头锥
    fill_triangle(
        canvas,
        g.at(12.0, 2.4),
        g.at(8.6, 8.4),
        g.at(15.4, 8.4),
        color,
    );
    // 舷窗：机身是空心轮廓，这里用实心圆点当窗，小尺寸下比细圆环清楚。
    let (wx, wy) = g.at(12.0, 11.0);
    canvas.fill_circle(wx, wy, g.len(1.4), color);
    // 两侧尾翼
    fill_triangle(
        canvas,
        g.at(8.6, 12.6),
        g.at(5.4, 17.6),
        g.at(8.6, 17.6),
        color,
    );
    fill_triangle(
        canvas,
        g.at(15.4, 12.6),
        g.at(18.6, 17.6),
        g.at(15.4, 17.6),
        color,
    );
    // 尾焰
    fill_triangle(
        canvas,
        g.at(10.4, 18.2),
        g.at(13.6, 18.2),
        g.at(12.0, 21.8),
        color,
    );
}

pub fn settings(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    for (y, knob) in [(6.0_f32, 15.0_f32), (12.0, 8.5), (18.0, 13.0)] {
        canvas.stroke_line(g.at(3.0, y), g.at(21.0, y), w, color);
        let (kx, ky) = g.at(knob, y);
        canvas.fill_circle(kx, ky, g.len(2.9), color);
    }
}

/// 键盘墨迹：横向键帽，高度与状态图标一致。
pub const KEYBOARD_INK: Ink = Ink::new(18.0, 16.5);

pub fn keyboard(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    // 键帽原来只有 11 单位高，缩到 16px 视觉高度时横向会被拉到 29px，
    // 在这一排里显得又长又扁；改成 16 单位高、18 单位宽，比例接近真键盘。
    let frame = g.rect(3.0, 4.0, 18.0, 16.0);
    canvas.stroke_rounded_rect(frame, radius_all(g.len(2.5)), w, color);
    for x in [7.5_f32, 12.0, 16.5] {
        let (kx, ky) = g.at(x, 10.0);
        canvas.fill_circle(kx, ky, g.len(1.6), color);
    }
    canvas.stroke_line(g.at(8.0, 15.0), g.at(16.0, 15.0), w, color);
}

pub fn terminal(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.len(2.2).clamp(1.2, 3.0);
    canvas.stroke_line(g.at(4.5, 7.0), g.at(10.0, 12.0), w, color);
    canvas.stroke_line(g.at(10.0, 12.0), g.at(4.5, 17.0), w, color);
    canvas.stroke_line(g.at(12.5, 17.0), g.at(19.5, 17.0), w, color);
}

fn fill_triangle(
    canvas: &mut Canvas,
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
    color: Color,
) {
    let points = [a, b, c];
    let mut top = f32::MAX;
    let mut bottom = f32::MIN;
    for point in points {
        top = top.min(point.1);
        bottom = bottom.max(point.1);
    }
    for y in top.floor() as i32..bottom.ceil() as i32 {
        let sample = y as f32 + 0.5;
        let mut left = f32::MAX;
        let mut right = f32::MIN;
        for index in 0..3 {
            let p = points[index];
            let q = points[(index + 1) % 3];
            if (p.1 <= sample && q.1 >= sample)
                || (q.1 <= sample && p.1 >= sample)
            {
                if (q.1 - p.1).abs() < 0.001 {
                    left = left.min(p.0.min(q.0));
                    right = right.max(p.0.max(q.0));
                    continue;
                }
                let t = (sample - p.1) / (q.1 - p.1);
                let x = p.0 + (q.0 - p.0) * t;
                left = left.min(x);
                right = right.max(x);
            }
        }
        if left < right {
            canvas
                .fill_rect(Rect::new(left, y as f32, right - left, 1.0), color);
        }
    }
}

/// 折叠箭头墨迹：两条等长笔画组成的窄三角。
pub const CHEVRON_INK: Ink = Ink::new(12.0, 12.0);

/// V 形箭头的骨架：尖端朝 `dir`。
fn chevron_span(
    canvas: &mut Canvas,
    rect: Rect,
    dir: (f32, f32),
    reach: f32,
    arm: f32,
    color: Color,
) {
    let g = Grid::new(rect);
    let length = (dir.0 * dir.0 + dir.1 * dir.1).sqrt();
    let dir = if length < 0.001 {
        (0.0, 1.0)
    } else {
        (dir.0 / length, dir.1 / length)
    };
    let (cx, cy) = g.at(12.0, 12.0);
    let reach = g.len(reach);
    let arm = g.len(arm);
    let tip = (cx + dir.0 * reach, cy + dir.1 * reach);
    let base = (cx - dir.0 * reach, cy - dir.1 * reach);
    let across = (-dir.1 * arm, dir.0 * arm);
    canvas.stroke_line(
        (base.0 + across.0, base.1 + across.1),
        tip,
        g.w(),
        color,
    );
    canvas.stroke_line(
        (base.0 - across.0, base.1 - across.1),
        tip,
        g.w(),
        color,
    );
}

pub fn chevron_dir(
    canvas: &mut Canvas,
    rect: Rect,
    dir: (f32, f32),
    color: Color,
) {
    chevron_span(canvas, rect, dir, 4.5, 5.0, color);
}

/// 宽扁的折叠箭头：状态栏托盘入口专用。
/// 与 [`chevron_dir`] 是同一套骨架，但两腿只往后收一半。
pub fn chevron_flat(
    canvas: &mut Canvas,
    rect: Rect,
    dir: (f32, f32),
    color: Color,
) {
    chevron_span(canvas, rect, dir, 2.25, 5.0, color);
}

pub fn chevron(canvas: &mut Canvas, rect: Rect, direction: f32, color: Color) {
    chevron_dir(canvas, rect, (direction.cos(), direction.sin()), color);
}

pub fn search(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    let (cx, cy) = g.at(10.5, 10.5);
    canvas.stroke_arc(cx, cy, g.len(6.5), w, 0.0, 360.0, color);
    canvas.stroke_line(g.at(15.2, 15.2), g.at(20.5, 20.5), w, color);
}

/// 加号：笔画跨度与 [`close`] 的叉号一致（6..18）。
pub fn plus(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_line(g.at(12.0, 6.0), g.at(12.0, 18.0), w, color);
    canvas.stroke_line(g.at(6.0, 12.0), g.at(18.0, 12.0), w, color);
}

pub fn minus(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    canvas.stroke_line(g.at(6.0, 12.0), g.at(18.0, 12.0), g.w(), color);
}

/// 三条横杠：窗口的功能菜单入口。
pub fn menu(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    for y in [7.0, 12.0, 17.0] {
        canvas.stroke_line(g.at(5.0, y), g.at(19.0, y), w, color);
    }
}

/// 竖排三点：搜索框右端的选项入口。
pub fn more_vertical(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let r = g.len(1.9);
    for y in [6.0, 12.0, 18.0] {
        let (cx, cy) = g.at(12.0, y);
        canvas.fill_circle(cx, cy, r, color);
    }
}

pub fn close(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_line(g.at(6.0, 6.0), g.at(18.0, 18.0), w, color);
    canvas.stroke_line(g.at(18.0, 6.0), g.at(6.0, 18.0), w, color);
}

pub fn check(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    polyline(
        canvas,
        &g,
        &[(3.5, 12.5), (9.5, 18.5), (20.5, 6.5)],
        g.w(),
        color,
    );
}

pub fn back(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_line(g.at(20.5, 12.0), g.at(4.0, 12.0), w, color);
    canvas.stroke_line(g.at(4.0, 12.0), g.at(9.5, 6.5), w, color);
    canvas.stroke_line(g.at(4.0, 12.0), g.at(9.5, 17.5), w, color);
}

pub fn folder(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    polygon(
        canvas,
        &g,
        &[
            (3.0, 19.5),
            (3.0, 6.5),
            (10.5, 6.5),
            (12.5, 8.5),
            (21.0, 8.5),
            (21.0, 19.5),
        ],
        g.w(),
        color,
    );
}

pub fn file(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    polygon(
        canvas,
        &g,
        &[
            (6.0, 2.5),
            (14.5, 2.5),
            (19.0, 7.0),
            (19.0, 21.5),
            (6.0, 21.5),
        ],
        w,
        color,
    );
    polyline(
        canvas,
        &g,
        &[(14.5, 2.5), (14.5, 7.0), (19.0, 7.0)],
        g.thin(),
        color,
    );
    canvas.stroke_line(g.at(9.0, 12.5), g.at(16.0, 12.5), g.thin(), color);
    canvas.stroke_line(g.at(9.0, 16.0), g.at(16.0, 16.0), g.thin(), color);
}

pub fn trash(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_line(g.at(3.5, 6.0), g.at(20.5, 6.0), w, color);
    polyline(
        canvas,
        &g,
        &[(9.0, 3.0), (9.0, 6.0), (15.0, 6.0), (15.0, 3.0)],
        g.thin(),
        color,
    );
    polygon(
        canvas,
        &g,
        &[(6.5, 6.0), (6.5, 21.0), (17.5, 21.0), (17.5, 6.0)],
        w,
        color,
    );
    canvas.stroke_line(g.at(10.5, 9.0), g.at(10.5, 18.0), g.thin(), color);
    canvas.stroke_line(g.at(13.5, 9.0), g.at(13.5, 18.0), g.thin(), color);
}

pub fn info(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    let (cx, cy) = g.at(12.0, 12.0);
    canvas.stroke_arc(cx, cy, g.len(9.0), w, 0.0, 360.0, color);
    let (dx, dy) = g.at(12.0, 7.0);
    canvas.fill_circle(dx, dy, g.len(1.6), color);
    canvas.stroke_line(g.at(12.0, 10.5), g.at(12.0, 17.5), w, color);
}

pub fn refresh(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    let (cx, cy) = g.at(12.0, 12.0);
    canvas.stroke_arc(cx, cy, g.len(8.0), w, 0.0, 290.0, color);
    let end = g.at(18.1, 4.5);
    canvas.stroke_line(end, (end.0 - g.len(5.0), end.1 + g.len(0.4)), w, color);
    canvas.stroke_line(end, (end.0 + g.len(0.4), end.1 + g.len(5.0)), w, color);
}

pub fn lock(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_rounded_rect(
        g.rect(4.0, 10.5, 16.0, 10.5),
        radius_all(g.len(2.0)),
        w,
        color,
    );
    let (cx, cy) = g.at(12.0, 10.5);
    canvas.stroke_arc(cx, cy, g.len(5.5), w, 180.0, 180.0, color);
}

/// 人像：头是一个圆，肩是一段向上的弧。账户页与用户入口共用。
pub fn person(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    let (cx, cy) = g.at(12.0, 8.0);
    canvas.stroke_arc(cx, cy, g.len(4.0), w, 0.0, 360.0, color);
    let (sx, sy) = g.at(12.0, 22.5);
    canvas.stroke_arc(sx, sy, g.len(7.0), w, 180.0, 180.0, color);
}

pub fn brightness(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    let (cx, cy) = g.at(12.0, 12.0);
    canvas.stroke_arc(cx, cy, g.len(4.5), w, 0.0, 360.0, color);
    for index in 0..8 {
        let angle = index as f32 * std::f32::consts::FRAC_PI_4;
        let (sin, cos) = angle.sin_cos();
        canvas.stroke_line(
            (cx + cos * g.len(7.5), cy + sin * g.len(7.5)),
            (cx + cos * g.len(10.0), cy + sin * g.len(10.0)),
            g.thin(),
            color,
        );
    }
}

pub fn clipboard(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_rounded_rect(
        g.rect(4.5, 4.0, 15.0, 17.5),
        radius_all(g.len(2.0)),
        w,
        color,
    );
    canvas.fill_rounded_rect(
        g.rect(8.5, 2.0, 7.0, 4.0),
        radius_all(g.len(1.5)),
        color,
    );
    canvas.stroke_line(g.at(8.0, 11.0), g.at(16.0, 11.0), g.thin(), color);
    canvas.stroke_line(g.at(8.0, 15.0), g.at(16.0, 15.0), g.thin(), color);
}

pub fn list_view(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    for y in [6.5_f32, 12.0, 17.5] {
        let (dx, dy) = g.at(4.5, y);
        canvas.fill_circle(dx, dy, g.len(1.5), color);
        canvas.stroke_line(g.at(8.5, y), g.at(20.5, y), w, color);
    }
}

pub fn grid_view(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    for row in 0..2 {
        for col in 0..2 {
            let x = 3.0 + col as f32 * 10.0;
            let y = 3.0 + row as f32 * 10.0;
            canvas.stroke_rounded_rect(
                g.rect(x, y, 8.0, 8.0),
                radius_all(g.len(2.0)),
                w,
                color,
            );
        }
    }
}

/// 左侧装订的笔记本，页面上斜放一支钢笔：笔尖落在内页，笔尾探出右缘。
pub fn note(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();

    // 装订带的外沿对齐页框描边的外沿，两者的顶底才拼成同一条圆角轮廓。
    canvas.fill_rounded_rect(
        g.rect(2.2, 3.0, 2.4, 18.0),
        [g.len(2.0), 0.0, 0.0, g.len(2.0)],
        color,
    );
    // 页框顶底各内缩一格，横向从 4.6 铺到 18.8：整幅图标比竖版更宽。
    canvas.stroke_rounded_rect(
        g.rect(4.6, 4.0, 14.2, 16.0),
        [0.0, g.len(2.0), g.len(2.0), 0.0],
        w,
        color,
    );

    // 笔轴约 35°，压得比 45° 更平，笔尾才有空间探出页面右缘。
    let tip = (8.2, 18.2);
    let axis = (0.819, -0.574);
    let across = (0.574, 0.819);
    let pen = |along: f32, side: f32| {
        g.at(
            tip.0 + axis.0 * along + across.0 * side,
            tip.1 + axis.1 * along + across.1 * side,
        )
    };

    // 笔尖用实心三角收锋，18px 下才分得清笔尖与笔身。
    fill_triangle(canvas, pen(0.0, 0.0), pen(3.0, 1.5), pen(3.0, -1.5), color);
    // 笔杆按主笔线宽穿过页面边框，交叉处只留一道细口，不糊成黑块。
    canvas.stroke_line(
        pen(3.0, 0.0),
        pen(10.8, 0.0),
        g.len(2.2).clamp(1.2, 2.8),
        color,
    );
    // 笔帽比笔杆粗一档，落在页面外侧，露出的尾巴才看得出是笔。
    canvas.stroke_line(
        pen(10.8, 0.0),
        pen(15.4, 0.0),
        g.len(3.4).clamp(1.7, 4.2),
        color,
    );
}

pub fn copy(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_rounded_rect(
        g.rect(8.0, 2.5, 13.0, 13.0),
        radius_all(g.len(2.0)),
        g.thin(),
        color,
    );
    canvas.stroke_rounded_rect(
        g.rect(3.0, 8.5, 13.0, 13.0),
        radius_all(g.len(2.0)),
        w,
        color,
    );
}

pub fn eye(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    let (cx, cy) = g.at(12.0, 12.0);
    canvas.stroke_arc(cx, cy, g.len(9.0), w, 200.0, 140.0, color);
    canvas.stroke_arc(cx, cy, g.len(9.0), w, 20.0, 140.0, color);
    canvas.fill_circle(cx, cy, g.len(2.4), color);
}

pub fn moon(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    let (cx, cy) = g.at(14.2, 12.0);
    canvas.stroke_arc(cx, cy, g.len(8.0), w, 63.5, 233.0, color);
    let (ix, iy) = g.at(16.7, 12.0);
    canvas.stroke_arc(ix, iy, g.len(7.2), w, 84.0, 192.0, color);
}

pub fn image(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_rounded_rect(
        g.rect(2.5, 4.0, 19.0, 16.0),
        radius_all(g.len(2.0)),
        w,
        color,
    );
    let (sx, sy) = g.at(7.5, 9.0);
    canvas.fill_circle(sx, sy, g.len(1.8), color);
    polyline(
        canvas,
        &g,
        &[(3.5, 18.0), (10.0, 11.0), (20.5, 18.0)],
        g.thin(),
        color,
    );
}

pub fn power(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    let (cx, cy) = g.at(12.0, 12.0);
    canvas.stroke_arc(cx, cy, g.len(8.0), w, 300.0, 300.0, color);
    canvas.stroke_line(g.at(12.0, 2.5), g.at(12.0, 10.5), w, color);
}

pub fn bell(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    let (cx, cy) = g.at(12.0, 13.5);
    canvas.stroke_arc(cx, cy, g.len(6.0), w, 180.0, 180.0, color);
    canvas.stroke_line(g.at(6.0, 13.5), g.at(6.0, 18.0), w, color);
    canvas.stroke_line(g.at(18.0, 13.5), g.at(18.0, 18.0), w, color);
    canvas.stroke_line(g.at(4.5, 18.0), g.at(19.5, 18.0), w, color);
    let (dx, dy) = g.at(12.0, 20.5);
    canvas.fill_circle(dx, dy, g.len(1.5), color);
}

pub fn play(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    fill_triangle(
        canvas,
        g.at(7.5, 4.0),
        g.at(19.5, 12.0),
        g.at(7.5, 20.0),
        color,
    );
}

pub fn pause(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    canvas.fill_rounded_rect(
        g.rect(6.0, 4.0, 4.5, 16.0),
        radius_all(g.len(1.5)),
        color,
    );
    canvas.fill_rounded_rect(
        g.rect(13.5, 4.0, 4.5, 16.0),
        radius_all(g.len(1.5)),
        color,
    );
}

pub fn skip(canvas: &mut Canvas, rect: Rect, next: bool, color: Color) {
    let g = Grid::new(rect);
    let (tip_x, bar_x) = if next { (14.5, 15.5) } else { (9.5, 5.5) };
    fill_triangle(
        canvas,
        g.at(if next { 6.0 } else { 18.0 }, 4.0),
        g.at(tip_x, 12.0),
        g.at(if next { 6.0 } else { 18.0 }, 20.0),
        color,
    );
    canvas.fill_rounded_rect(
        g.rect(bar_x, 4.0, 3.0, 16.0),
        radius_all(g.len(1.2)),
        color,
    );
}

pub fn shuffle(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    polyline(
        canvas,
        &g,
        &[(3.5, 6.5), (8.0, 6.5), (16.0, 17.5), (20.5, 17.5)],
        g.thin(),
        color,
    );
    polyline(
        canvas,
        &g,
        &[(3.5, 17.5), (8.0, 17.5), (16.0, 6.5), (20.5, 6.5)],
        g.thin(),
        color,
    );
    canvas.stroke_line(g.at(17.0, 3.5), g.at(20.5, 6.5), w, color);
    canvas.stroke_line(g.at(20.5, 6.5), g.at(17.0, 9.5), w, color);
    canvas.stroke_line(g.at(17.0, 14.5), g.at(20.5, 17.5), w, color);
    canvas.stroke_line(g.at(20.5, 17.5), g.at(17.0, 20.5), w, color);
}

pub fn repeat(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_rounded_rect(
        g.rect(4.5, 6.5, 15.0, 11.0),
        radius_all(g.len(2.5)),
        g.thin(),
        color,
    );
    canvas.stroke_line(g.at(16.0, 3.0), g.at(19.5, 6.5), w, color);
    canvas.stroke_line(g.at(19.5, 6.5), g.at(16.0, 10.0), w, color);
    canvas.stroke_line(g.at(8.0, 14.0), g.at(4.5, 17.5), w, color);
    canvas.stroke_line(g.at(4.5, 17.5), g.at(8.0, 21.0), w, color);
}

/// 音符：一条竖干挑一段短旗，底部压一颗实心圆。
pub fn music(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_line(g.at(15.0, 4.5), g.at(15.0, 18.0), w, color);
    canvas.stroke_line(g.at(15.0, 4.5), g.at(19.0, 6.0), g.thin(), color);
    let (cx, cy) = g.at(10.0, 18.0);
    canvas.fill_circle(cx, cy, g.len(3.0), color);
}

/// 影片：圆角画框里一颗播放三角。
pub fn video(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_rounded_rect(
        g.rect(2.5, 5.0, 19.0, 14.0),
        radius_all(g.len(2.0)),
        w,
        color,
    );
    fill_triangle(
        canvas,
        g.at(9.5, 8.5),
        g.at(16.5, 12.0),
        g.at(9.5, 15.5),
        color,
    );
}

/// 柱状图：三根高低不同的柱子，底部对齐。
pub fn monitor(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    for (x, top) in [(3.5_f32, 12.5_f32), (9.5, 6.5), (15.5, 9.5)] {
        canvas.fill_rounded_rect(
            g.rect(x, top, 4.5, 20.0 - top),
            radius_all(g.len(1.0)),
            color,
        );
    }
}

/// 语言：地球仪，赤道加两条经线。
pub fn language(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    let (cx, cy) = g.at(12.0, 12.0);
    canvas.stroke_arc(cx, cy, g.len(8.0), w, 0.0, 360.0, color);
    canvas.stroke_line(g.at(4.0, 12.0), g.at(20.0, 12.0), g.thin(), color);
    let (rx, ry) = g.at(20.0, 12.0);
    canvas.stroke_arc(rx, ry, g.len(8.0), g.thin(), 120.0, 120.0, color);
    let (lx, ly) = g.at(4.0, 12.0);
    canvas.stroke_arc(lx, ly, g.len(8.0), g.thin(), 300.0, 120.0, color);
}

/// 日历：画框 + 顶部分隔线 + 两个挂钩 + 日期格。
pub fn calendar(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let w = g.w();
    canvas.stroke_rounded_rect(
        g.rect(3.5, 5.0, 17.0, 16.0),
        radius_all(g.len(2.0)),
        w,
        color,
    );
    canvas.stroke_line(g.at(3.5, 9.5), g.at(20.5, 9.5), w, color);
    canvas.stroke_line(g.at(8.0, 3.0), g.at(8.0, 6.5), g.thin(), color);
    canvas.stroke_line(g.at(16.0, 3.0), g.at(16.0, 6.5), g.thin(), color);
    for (x, y) in [
        (8.0_f32, 13.0_f32),
        (12.0, 13.0),
        (16.0, 13.0),
        (8.0, 17.0),
        (12.0, 17.0),
    ] {
        let (dx, dy) = g.at(x, y);
        canvas.fill_circle(dx, dy, g.len(1.1), color);
    }
}

/// 录制：一圈细环包住实心圆，和播放器的「播放」三角区分开。
pub fn record(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let (cx, cy) = g.at(12.0, 12.0);
    canvas.stroke_arc(cx, cy, g.len(8.0), g.w(), 0.0, 360.0, color);
    canvas.fill_circle(cx, cy, g.len(3.6), color);
}

/// 插件：Material Symbols 的 `extension`（拼图块）。
pub fn extension(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    let body = g.rect(4.5, 7.5, 15.0, 12.0);
    canvas.fill_rounded_rect(body, radius_all(g.len(2.2)), color);
    let (bx, by) = g.at(12.0, 7.5);
    canvas.fill_circle(bx, by, g.len(3.4), color);
}

/// 天气图标墨迹：整组共用一个方形外框。
///
/// 天气会换、气温会跳，但每一格都必须占同样的宽高，否则中岛会跟着左右跳动。
pub const WEATHER_INK: Ink = Ink::new(20.0, 20.0);

/// 太阳：实心圆 + 八道短线。
fn sun_disc(
    canvas: &mut Canvas,
    g: &Grid,
    cx: f32,
    cy: f32,
    radius: f32,
    color: Color,
) {
    let (x, y) = g.at(cx, cy);
    canvas.fill_circle(x, y, g.len(radius), color);
    // 射线起止按半径的比例算，而不是固定加减几个单位：多云那格要把太阳
    // 缩到 3.2，写死的长度会让射线戳出 `2..22` 的墨迹框。
    for index in 0..8 {
        let angle = index as f32 * std::f32::consts::FRAC_PI_4;
        let (sin, cos) = angle.sin_cos();
        canvas.stroke_line(
            (x + cos * g.len(radius * 1.3), y + sin * g.len(radius * 1.3)),
            (
                x + cos * g.len(radius * 1.72),
                y + sin * g.len(radius * 1.72),
            ),
            g.thin(),
            color,
        );
    }
}

/// 月牙：一条沿弧线铺开的粗带，两端收成尖角。
fn crescent(
    canvas: &mut Canvas,
    g: &Grid,
    cx: f32,
    cy: f32,
    radius: f32,
    color: Color,
) {
    let (x, y) = g.at(cx, cy);
    // 弧带半厚取 0.48 倍半径：整条带厚约一倍半径，在 18px 见方的图标里
    // 占到三分之一强，才是「一弯胖月亮」而不是一条弧线。
    let brush = g.len(radius * 0.48);
    let steps = 16;
    for index in 0..=steps {
        let t = index as f32 / steps as f32;
        // 从右下绕过左边到右上，开口朝右；`60..300` 关于 180° 对称，
        // 两个尖角一上一下，月牙不会歪，跨度也够把月牙撑开。
        let angle = (60.0 + 240.0 * t).to_radians();
        let (sin, cos) = angle.sin_cos();
        let taper = (t * std::f32::consts::PI).sin().sqrt().max(0.22);
        canvas.fill_circle(
            x + cos * g.len(radius),
            y + sin * g.len(radius),
            brush * taper,
            color,
        );
    }
}

/// 云：三个实心圆叠一条圆角底边，底边压平才不会像个雪人。
fn cloud(canvas: &mut Canvas, g: &Grid, dy: f32, color: Color) {
    canvas.fill_rounded_rect(
        g.rect(3.5, 12.5 + dy, 17.0, 5.5),
        radius_all(g.len(2.6)),
        color,
    );
    let (lx, ly) = g.at(8.0, 12.5 + dy);
    canvas.fill_circle(lx, ly, g.len(3.2), color);
    let (mx, my) = g.at(13.5, 10.5 + dy);
    canvas.fill_circle(mx, my, g.len(4.4), color);
    let (rx, ry) = g.at(17.5, 12.5 + dy);
    canvas.fill_circle(rx, ry, g.len(2.8), color);
}

/// 晴：白天一颗太阳，夜里一弯月牙。
pub fn weather_clear(
    canvas: &mut Canvas,
    rect: Rect,
    night: bool,
    color: Color,
) {
    let g = Grid::new(rect);
    match night {
        // 外缘 12.5 - 1.48×6.7 ≈ 2.6，抗锯齿外扩一点后正好收在 `2..22` 里。
        true => crescent(canvas, &g, 12.5, 12.0, 6.7, color),
        false => sun_disc(canvas, &g, 12.0, 12.0, 5.0, color),
    }
}

/// 多云：一角太阳（或月牙）加一朵云，云压在右下。
pub fn weather_partly(
    canvas: &mut Canvas,
    rect: Rect,
    night: bool,
    color: Color,
) {
    let g = Grid::new(rect);
    match night {
        // 多云那格的月牙也按半径等比缩，中心往外挪一点，外缘才不会顶到框外。
        true => crescent(canvas, &g, 8.4, 8.4, 3.8, color),
        false => sun_disc(canvas, &g, 8.7, 8.6, 3.2, color),
    }
    cloud(canvas, &g, 0.0, color);
}

/// 阴：只有一朵云。
pub fn weather_cloudy(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    cloud(canvas, &g, 0.5, color);
}

/// 雨：云往下掉三道斜雨。
pub fn weather_rain(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    cloud(canvas, &g, -1.5, color);
    for x in [8.0_f32, 12.0, 16.0] {
        canvas.stroke_line(g.at(x, 17.5), g.at(x - 1.0, 21.0), g.thin(), color);
    }
}

/// 雪：云下三颗小圆点。
pub fn weather_snow(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    cloud(canvas, &g, -1.5, color);
    for (x, y) in [(8.0_f32, 18.8_f32), (12.0, 20.2), (16.0, 18.8)] {
        let (dx, dy) = g.at(x, y);
        canvas.fill_circle(dx, dy, g.len(1.3), color);
    }
}

/// 雷雨：云下压一道折线闪电。
pub fn weather_thunder(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    cloud(canvas, &g, -2.0, color);
    polyline(
        canvas,
        &g,
        &[(13.6, 14.2), (9.4, 18.0), (12.2, 18.0), (10.4, 19.9)],
        g.w() * 1.2,
        color,
    );
}

/// 雾：三条长短不一的横杠，中间那条错开一点。
pub fn weather_fog(canvas: &mut Canvas, rect: Rect, color: Color) {
    let g = Grid::new(rect);
    for (x, y, w) in [
        (3.0_f32, 7.0_f32, 17.5_f32),
        (5.0, 12.0, 15.5),
        (3.0, 17.0, 17.5),
    ] {
        canvas.fill_rounded_rect(
            g.rect(x, y, w, 2.4),
            radius_all(g.len(1.2)),
            color,
        );
    }
}

/// 套件组件的内置图标：按名字画一个，返回是否命中。
pub fn builtin(
    canvas: &mut Canvas,
    rect: Rect,
    name: &str,
    color: Color,
) -> bool {
    match name {
        "terminal" => terminal(canvas, rect, color),
        "files" => folder(canvas, rect, color),
        "note" => note(canvas, rect, color),
        "pic" => image(canvas, rect, color),
        "music" => music(canvas, rect, color),
        "video" => video(canvas, rect, color),
        "settings" => settings(canvas, rect, color),
        "monitor" => monitor(canvas, rect, color),
        "calendar" => calendar(canvas, rect, color),
        "clipboard" => clipboard(canvas, rect, color),
        "quick" => quick_toggle(canvas, rect, color),
        "launcher" => launcher(canvas, rect, color),
        "lock" => lock(canvas, rect, color),
        "record" => record(canvas, rect, color),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    type Glyph = fn(&mut Canvas, Rect, Color);

    fn painted_box(
        draw: impl Fn(&mut Canvas, Rect, Color),
    ) -> (f32, f32, f32, f32) {
        let mut canvas = Canvas::new(32, 32);
        let rect = Rect::new(0.0, 0.0, 32.0, 32.0);
        draw(&mut canvas, rect, Color::hex("#ffffff"));
        let mut min_x = 32.0_f32;
        let mut min_y = 32.0_f32;
        let mut max_x = 0.0_f32;
        let mut max_y = 0.0_f32;
        for y in 0..32u32 {
            for x in 0..32u32 {
                if canvas.pixel(x, y)[3] > 12 {
                    min_x = min_x.min(x as f32);
                    min_y = min_y.min(y as f32);
                    max_x = max_x.max(x as f32 + 1.0);
                    max_y = max_y.max(y as f32 + 1.0);
                }
            }
        }
        (min_x, min_y, max_x, max_y)
    }

    fn icons() -> Vec<(&'static str, Glyph)> {
        vec![
            ("battery", |c, r, col| battery(c, r, 0.8, false, col)),
            ("wifi", |c, r, col| wifi(c, r, 4, col)),
            ("network", network),
            ("volume", |c, r, col| volume(c, r, 1.0, false, col)),
            ("mic", |c, r, col| mic(c, r, 0.5, false, col)),
            ("bluetooth", bluetooth),
            ("tray_chip", tray_chip),
            ("updates", updates),
            ("panel_tiles", panel_tiles),
            ("quick_toggle", quick_toggle),
            ("settings", settings),
            ("keyboard", keyboard),
            ("terminal", terminal),
            ("chevron", |c, r, col| chevron_dir(c, r, (0.0, 1.0), col)),
            ("search", search),
            ("plus", plus),
            ("menu", menu),
            ("close", close),
            ("check", check),
            ("back", back),
            ("folder", folder),
            ("file", file),
            ("trash", trash),
            ("info", info),
            ("refresh", refresh),
            ("lock", lock),
            ("brightness", brightness),
            ("clipboard", clipboard),
            ("list_view", list_view),
            ("grid_view", grid_view),
            ("note", note),
            ("copy", copy),
            ("eye", eye),
            ("moon", moon),
            ("image", image),
            ("power", power),
            ("bell", bell),
            ("play", play),
            ("pause", pause),
            ("skip", |c, r, col| skip(c, r, true, col)),
            ("shuffle", shuffle),
            ("repeat", repeat),
            ("music", music),
            ("video", video),
            ("monitor", monitor),
            ("calendar", calendar),
            ("record", record),
            ("person", person),
            ("extension", extension),
        ]
    }

    /// 两幅图标在 32px 画布上差异多少像素。
    fn glyph_diff(a: Glyph, b: Glyph) -> usize {
        let rect = Rect::new(0.0, 0.0, 32.0, 32.0);
        let color = Color::hex("#ffffff");
        let mut left = Canvas::new(32, 32);
        let mut right = Canvas::new(32, 32);
        a(&mut left, rect, color);
        b(&mut right, rect, color);
        (0..32u32)
            .flat_map(|y| (0..32u32).map(move |x| (x, y)))
            .filter(|(x, y)| left.pixel(*x, *y) != right.pixel(*x, *y))
            .count()
    }

    #[test]
    fn launcher_glyph_is_not_the_quick_toggle() {
        // 托盘最后一个是快捷设置入口，Dock 里的启动器如果共用同一幅图，
        // 两个入口在屏幕上会互相冒充。这条测试把「长得不一样」钉住。
        let diff = glyph_diff(quick_toggle, launcher);
        assert!(diff > 64, "两个图标只差 {diff} 个像素，远看会认错");
    }

    #[test]
    fn quick_entry_is_not_the_start_menu_tiles() {
        // 开始菜单入口是 2×2 实心磁贴，快捷设置入口如果也是四块方块，
        // 用户会以为是同一个东西。这条测试钉住两者的轮廓差异。
        let diff = glyph_diff(quick_toggle, panel_tiles);
        assert!(diff > 64, "两个图标只差 {diff} 个像素，远看会认错");
    }

    #[test]
    fn flat_chevron_is_wider_than_it_is_deep() {
        // 托盘箭头是宽扁的一撇：高度明显小于宽度，和小箭头那种接近方形的
        // 折叠箭头区分开。
        let (x0, y0, x1, y1) =
            painted_box(|c, r, col| chevron_flat(c, r, (0.0, 1.0), col));
        let (w, h) = (x1 - x0, y1 - y0);
        assert!(w > h * 1.4, "宽 {w}、高 {h}，不像宽扁箭头");
    }

    #[test]
    fn flat_chevron_is_shallower_than_the_standard_one() {
        // 同一个矩形里，扁平版的两条腿只往后收一半，深度要明显更浅。
        let (_, sy0, _, sy1) =
            painted_box(|c, r, col| chevron_dir(c, r, (0.0, 1.0), col));
        let (_, fy0, _, fy1) =
            painted_box(|c, r, col| chevron_flat(c, r, (0.0, 1.0), col));
        let (standard, flat) = (sy1 - sy0, fy1 - fy0);
        assert!(
            flat < standard * 0.8,
            "扁平版高 {flat}、标准版高 {standard}，没看出收窄"
        );
    }

    #[test]
    fn builtin_dispatch_covers_every_suite_component() {
        // 分发漏一个名字，那个组件就会在状态栏和启动器里退回首字母「Y」。
        for name in [
            "terminal",
            "files",
            "note",
            "pic",
            "music",
            "video",
            "settings",
            "monitor",
            "calendar",
            "clipboard",
            "quick",
            "launcher",
            "lock",
            "record",
        ] {
            let mut canvas = Canvas::new(32, 32);
            let rect = Rect::new(0.0, 0.0, 32.0, 32.0);
            assert!(
                builtin(&mut canvas, rect, name, Color::hex("#ffffff")),
                "{name} 没有对应的内置图标"
            );
        }
        let mut canvas = Canvas::new(32, 32);
        let rect = Rect::new(0.0, 0.0, 32.0, 32.0);
        assert!(!builtin(&mut canvas, rect, "code", Color::hex("#ffffff")));
    }

    #[test]
    fn preview_status_set() {
        fn mute_ref(c: &mut Canvas, r: Rect, col: Color) {
            let g = Grid::new(r);
            let w = g.w();
            c.fill_rect(g.rect(2.5, 8.5, 5.0, 7.0), col);
            fill_triangle(
                c,
                g.at(7.5, 8.5),
                g.at(13.0, 4.5),
                g.at(13.0, 19.5),
                col,
            );
            fill_triangle(
                c,
                g.at(7.5, 8.5),
                g.at(13.0, 19.5),
                g.at(7.5, 15.5),
                col,
            );
            c.stroke_line(g.at(16.0, 9.5), g.at(21.0, 14.5), w, col);
            c.stroke_line(g.at(21.0, 9.5), g.at(16.0, 14.5), w, col);
        }

        let set: Vec<(&str, Glyph)> = vec![
            ("wifi0", |c, r, col| wifi(c, r, 0, col)),
            ("wifi1", |c, r, col| wifi(c, r, 1, col)),
            ("wifi4", |c, r, col| wifi(c, r, 4, col)),
            ("wired", network),
            ("mute", mute_ref),
        ];
        for (name, draw) in set {
            let mut canvas = Canvas::new(16, 16);
            draw(
                &mut canvas,
                Rect::new(0.0, 0.0, 16.0, 16.0),
                Color::hex("#ffffff"),
            );
            println!("--- {name}");
            for y in 0..16u32 {
                let mut row = String::new();
                for x in 0..16u32 {
                    row.push(if canvas.pixel(x, y)[3] > 100 {
                        '#'
                    } else {
                        '.'
                    });
                }
                println!("{row}");
            }
        }
    }

    #[test]
    fn icons_share_optical_size() {
        for (name, draw) in icons() {
            let (min_x, min_y, max_x, max_y) = painted_box(draw);
            let width = max_x - min_x;
            let height = max_y - min_y;
            assert!(width > 0.0 && height > 0.0, "{name} 没有画出任何像素");
            assert!(
                width.max(height) >= 13.0,
                "{name} 画得太小：{width}×{height}"
            );
            assert!(
                width.max(height) <= 30.0,
                "{name} 画出了安全区：{width}×{height}"
            );
            assert!(
                min_x >= 1.0 && min_y >= 1.0 && max_x <= 31.0 && max_y <= 31.0,
                "{name} 超出画布：({min_x},{min_y})-({max_x},{max_y})"
            );
        }
    }

    #[test]
    fn icons_center_in_their_box() {
        for (name, draw) in icons() {
            let (min_x, min_y, max_x, max_y) = painted_box(draw);
            let center_x = (min_x + max_x) / 2.0;
            let center_y = (min_y + max_y) / 2.0;
            assert!(
                (center_x - 16.0).abs() <= 3.0,
                "{name} 水平重心偏移：{center_x}"
            );
            assert!(
                (center_y - 16.0).abs() <= 3.0,
                "{name} 垂直重心偏移：{center_y}"
            );
        }
    }

    /// 状态栏上会出现的图标，连同它们在 24 网格里的墨迹外框。
    fn bar_ink_cases() -> Vec<(&'static str, Ink, Glyph)> {
        vec![
            ("battery", BATTERY_INK, |c, r, col| {
                battery(c, r, 0.8, false, col)
            }),
            ("wifi", WIFI_INK, |c, r, col| wifi(c, r, 4, col)),
            ("network", NETWORK_INK, network),
            ("volume", VOLUME_INK, |c, r, col| {
                volume(c, r, 1.0, false, col)
            }),
            ("bluetooth", BLUETOOTH_INK, bluetooth),
            ("keyboard", KEYBOARD_INK, keyboard),
            ("quick_toggle", QUICK_INK, quick_toggle),
            ("panel_tiles", TILES_INK, panel_tiles),
            ("tray_chip", TRAY_CHIP_INK, tray_chip),
            ("chevron", CHEVRON_INK, |c, r, col| {
                chevron_dir(c, r, (0.0, 1.0), col)
            }),
        ]
    }

    /// 天气那一组：形状差异很大（云是横的、月牙是竖的），不可能都填满
    /// 同一个方框，所以不进「登记值必须等于绘制」的墨迹表。
    fn weather_glyphs() -> Vec<(&'static str, Glyph)> {
        vec![
            ("clear", |c, r, col| weather_clear(c, r, false, col)),
            ("night", |c, r, col| weather_clear(c, r, true, col)),
            ("partly", |c, r, col| weather_partly(c, r, false, col)),
            ("partly_night", |c, r, col| weather_partly(c, r, true, col)),
            ("cloudy", weather_cloudy),
            ("rain", weather_rain),
            ("snow", weather_snow),
            ("thunder", weather_thunder),
            ("fog", weather_fog),
        ]
    }

    #[test]
    fn ink_table_matches_painted_glyphs() {
        // 墨迹表是排布与居中的唯一依据，登记的数字一旦和真实构图脱节，
        // 图标就会在状态栏上互相压住或留出空洞。
        for (name, ink, draw) in bar_ink_cases() {
            let (min_x, min_y, max_x, max_y) = painted_box(draw);
            let w = (max_x - min_x) * GRID / 32.0;
            let h = (max_y - min_y) * GRID / 32.0;
            assert!(
                (w - ink.w).abs() < 1.0,
                "{name} 墨迹宽 {w:.2} 与登记 {:.2} 不符",
                ink.w
            );
            assert!(
                (h - ink.h).abs() < 1.0,
                "{name} 墨迹高 {h:.2} 与登记 {:.2} 不符",
                ink.h
            );
        }
    }

    #[test]
    fn status_glyphs_share_one_visual_height() {
        // 用户的要求：正方形图标外框 16×16，长方形图标宽度按比例多一点、
        // 高度还是 16。16px 外框里墨迹只有 13px，所以统一墨迹高度、实际
        // 画出来量一遍：整排图标等高，宽度各按自己的构图比例。
        let target = 13.0;
        for (name, ink, draw) in bar_ink_cases() {
            let side = ink.frame(target).ceil();
            let mut canvas = Canvas::new(side as u32, side as u32);
            draw(
                &mut canvas,
                Rect::new(0.0, 0.0, side, side),
                Color::hex("#ffffff"),
            );
            let (min_x, min_y, max_x, max_y) = box_of(&canvas);
            let height = max_y - min_y;
            let width = max_x - min_x;
            assert!(
                (height - target).abs() <= 1.5,
                "{name} 视觉高度 {height} 偏离 {target}"
            );
            // 宽度跟着构图比例走：正方形画成方，长方形按自己的比例变宽。
            // 12–17px 下笔画抗锯齿会带来 1px 上下的抖动，容差留够。
            let ratio = width / height;
            let expect = ink.w / ink.h;
            assert!(
                (ratio - expect).abs() < 0.2,
                "{name} 宽高比 {ratio:.2} 与构图 {expect:.2} 不符"
            );
        }
    }

    fn box_of(canvas: &Canvas) -> (f32, f32, f32, f32) {
        let size = canvas.width() as f32;
        let mut min_x = size;
        let mut min_y = size;
        let mut max_x = 0.0_f32;
        let mut max_y = 0.0_f32;
        for y in 0..canvas.height() {
            for x in 0..canvas.width() {
                if canvas.pixel(x, y)[3] > 12 {
                    min_x = min_x.min(x as f32);
                    min_y = min_y.min(y as f32);
                    max_x = max_x.max(x as f32 + 1.0);
                    max_y = max_y.max(y as f32 + 1.0);
                }
            }
        }
        (min_x, min_y, max_x, max_y)
    }

    #[test]
    fn crescent_is_wide_enough_to_read_as_a_moon() {
        // 旧月牙是两道同心细弧错开，缩到 16px 只剩两条 1px 的线，看起来
        // 又窄又碎。改成密排圆点铺出的粗带之后，月牙要占到大半个墨迹框，
        // 才读得出是一弯月亮。
        let u = GRID / 32.0;
        let (min_x, night_y0, max_x, night_y1) =
            painted_box(|c, r, col| weather_clear(c, r, true, col));
        let (_, sun_y0, _, sun_y1) =
            painted_box(|c, r, col| weather_clear(c, r, false, col));
        let wide = (max_x - min_x) * u;
        assert!(wide > 13.0, "月牙只有 {wide:.1} 单位宽，又变回细线了");
        // 换成月牙之后整体高度不能跳：天气在中岛上换来换去，格子不能跟着抖。
        // 圆点弧的尖顶是抗锯齿淡出的，实测比太阳的射线矮一两个单位，这点
        // 差别在 16px 上看不出来，容差留到 2。
        let sun = (sun_y1 - sun_y0) * u;
        let night = (night_y1 - night_y0) * u;
        assert!(
            (sun - night).abs() < 2.0,
            "晴天墨迹高 {sun:.1}、月牙 {night:.1}，切换时格子会抖"
        );
    }

    #[test]
    fn every_weather_glyph_fits_the_reserved_slot() {
        // 中岛给天气预留的是 `WEATHER_INK` 那块方框，图标在框里居中绘制。
        // 只要有一个天气画到框外，换天气时它就会压到旁边的日期或气温上。
        let u = GRID / 32.0;
        let (lo, hi) = (2.0, 22.0);
        for (name, draw) in weather_glyphs() {
            let (x0, y0, x1, y1) = painted_box(draw);
            let (x0, y0, x1, y1) = (x0 * u, y0 * u, x1 * u, y1 * u);
            assert!(
                x0 >= lo - 0.2 && x1 <= hi + 0.2,
                "{name} 横向 {x0:.1}..{x1:.1} 超出了 {lo}..{hi}"
            );
            assert!(
                y0 >= lo - 0.2 && y1 <= hi + 0.2,
                "{name} 纵向 {y0:.1}..{y1:.1} 超出了 {lo}..{hi}"
            );
        }
    }

    #[test]
    fn network_has_three_separate_nodes() {
        let mut canvas = Canvas::new(16, 16);
        network(
            &mut canvas,
            Rect::new(0.0, 0.0, 16.0, 16.0),
            Color::hex("#ffffff"),
        );
        // 三个节点都要画出来，且彼此分开：任一个丢了，图形就退化成一条线。
        assert!(canvas.pixel(8, 3)[3] > 100, "顶部节点没画出来");
        assert!(canvas.pixel(3, 12)[3] > 100, "左下节点没画出来");
        assert!(canvas.pixel(12, 12)[3] > 100, "右下节点没画出来");

        // 三角内部必须透出背景：填实了就又是一块糊掉的色块。
        assert!(canvas.pixel(8, 8)[3] <= 100, "三角内部被填实了");
    }
}
