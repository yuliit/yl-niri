//! 状态栏图标。
//!
//! 不引入图标字体，全部用几何图元画：同一套线宽、同一套圆角，缩放到任意尺寸
//! 都清晰。坐标按矩形归一化，调用方只需要给出一个 `size × size` 的盒子。

use crate::geom::{Rect, radius_all};
use crate::paint::{Canvas, Color};

/// 线宽取图标边长的比例，保证小尺寸不糊、大尺寸不虚。
fn stroke(size: f32) -> f32 {
    (size * 0.085).clamp(1.0, 3.0)
}

/// 正方形盒子（以矩形中心对齐）。
fn square(rect: Rect) -> Rect {
    let size = rect.w.min(rect.h);
    rect.centered(size, size)
}

/// 电池：外壳 + 正极凸起 + 电量填充，充电时在中间加一道闪电。
pub fn battery(canvas: &mut Canvas, rect: Rect, percent: f32, charging: bool, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let body = Rect::new(box_.x, box_.y + size * 0.18, size * 0.78, size * 0.64);
    let stroke_width = stroke(size);
    let radii = radius_all(size * 0.12);

    canvas.stroke_rounded_rect(body, radii, stroke_width, color);
    let nub = Rect::new(
        body.right() + stroke_width,
        body.y + body.h * 0.28,
        size * 0.06,
        body.h * 0.44,
    );
    canvas.fill_rounded_rect(nub, radius_all(size * 0.03), color);

    let ratio = percent.clamp(0.0, 1.0);
    let inner = body.shrink(stroke_width * 1.6);
    if ratio > 0.02 {
        let fill = Rect::new(
            inner.x,
            inner.y,
            (inner.w * ratio).max(size * 0.06),
            inner.h,
        );
        canvas.fill_rounded_rect(fill, radius_all(size * 0.05), color);
    }

    if charging {
        let cx = body.center_x();
        let cy = body.center_y();
        let bolt = size * 0.20;
        canvas.stroke_line(
            (cx + bolt * 0.35, cy - bolt),
            (cx - bolt * 0.35, cy),
            stroke_width,
            color,
        );
        canvas.stroke_line(
            (cx - bolt * 0.35, cy),
            (cx + bolt * 0.35, cy + bolt),
            stroke_width,
            color,
        );
    }
}

/// Wi‑Fi：三段同心弧 + 底部圆点，`level` 为 0..4。
pub fn wifi(canvas: &mut Canvas, rect: Rect, level: u8, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let (cx, cy) = (box_.center_x(), box_.y + size * 0.86);
    let width = stroke(size);
    let dot = size * 0.055;
    canvas.fill_circle(cx, cy, dot.max(width * 0.5), color);

    let level = level.min(4);
    for ring in 0..3u8 {
        if level <= ring * 1 && ring > 0 {
            break;
        }
        let radius = size * (0.26 + ring as f32 * 0.22);
        canvas.stroke_arc(cx, cy, radius, width, 225.0, 90.0, color);
    }
}

/// 音量：喇叭 + 两道声波；静音时画叉。
pub fn volume(canvas: &mut Canvas, rect: Rect, level: f32, muted: bool, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.x + size * 0.30, box_.center_y());

    let body = Rect::new(cx - size * 0.22, cy - size * 0.14, size * 0.24, size * 0.28);
    canvas.fill_rounded_rect(body, radius_all(size * 0.05), color);
    canvas.stroke_line(
        (body.right() - size * 0.02, body.y + body.h * 0.15),
        (cx + size * 0.12, cy - size * 0.30),
        width,
        color,
    );
    canvas.stroke_line(
        (body.right() - size * 0.02, body.bottom() - body.h * 0.15),
        (cx + size * 0.12, cy + size * 0.30),
        width,
        color,
    );

    if muted || level <= 0.0 {
        canvas.stroke_line(
            (cx + size * 0.22, cy - size * 0.10),
            (cx + size * 0.40, cy + size * 0.10),
            width,
            color,
        );
        canvas.stroke_line(
            (cx + size * 0.40, cy - size * 0.10),
            (cx + size * 0.22, cy + size * 0.10),
            width,
            color,
        );
        return;
    }

    let waves = if level > 0.66 {
        2
    } else if level > 0.33 {
        1
    } else {
        1
    };
    for index in 0..waves {
        let radius = size * (0.18 + index as f32 * 0.14);
        canvas.stroke_arc(cx + size * 0.06, cy, radius, width, -55.0, 110.0, color);
    }
}

/// 麦克风：胶囊 + 支架 + 底座；静音时加斜杠。
pub fn mic(canvas: &mut Canvas, rect: Rect, level: f32, muted: bool, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.center_x(), box_.y + size * 0.40);

    let capsule = Rect::new(cx - size * 0.14, cy - size * 0.28, size * 0.28, size * 0.52);
    canvas.stroke_rounded_rect(capsule, radius_all(size * 0.14), width, color);

    if level > 0.0 && !muted {
        let ratio = level.clamp(0.0, 1.0);
        let inner = capsule.shrink(width * 1.8);
        let fill = Rect::new(
            inner.x,
            inner.bottom() - inner.h * ratio,
            inner.w,
            inner.h * ratio,
        );
        canvas.fill_rounded_rect(fill, radius_all(size * 0.10), color.fade(0.55));
    }

    let ring_radius = size * 0.30;
    canvas.stroke_arc(cx, cy, ring_radius, width, 20.0, 140.0, color);
    canvas.stroke_line(
        (cx, cy + ring_radius),
        (cx, cy + size * 0.40),
        width,
        color,
    );
    canvas.hline(cx - size * 0.16, cy + size * 0.40, size * 0.32, width, color);

    if muted {
        canvas.stroke_line(
            (cx - size * 0.30, cy - size * 0.30),
            (cx + size * 0.30, cy + size * 0.30),
            width * 1.2,
            color,
        );
    }
}

/// 蓝牙符：竖线加两个折角。
pub fn bluetooth(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let cx = box_.center_x();
    let top = box_.y + size * 0.16;
    let bottom = box_.bottom() - size * 0.16;
    let cy = box_.center_y();
    let right = cx + size * 0.22;
    let left = cx - size * 0.20;

    canvas.stroke_line((cx, top), (cx, bottom), width, color);
    canvas.stroke_line((cx, top), (right, cy - size * 0.12), width, color);
    canvas.stroke_line((right, cy - size * 0.12), (left, cy + size * 0.12), width, color);
    canvas.stroke_line((cx, bottom), (right, cy + size * 0.12), width, color);
    canvas.stroke_line((right, cy + size * 0.12), (left, cy - size * 0.12), width, color);
}

/// 通用状态点。
pub fn dot(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    canvas.fill_circle(box_.center_x(), box_.center_y(), box_.w * 0.22, color);
}

/// 托盘里的小方块，代表一个托盘项。
pub fn tray_chip(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let radii = radius_all(size * 0.22);
    canvas.stroke_rounded_rect(box_.shrink(size * 0.06), radii, stroke(size), color);
}

/// 更新徽标：向下箭头。
pub fn updates(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let cx = box_.center_x();
    canvas.stroke_line(
        (cx, box_.y + size * 0.18),
        (cx, box_.bottom() - size * 0.34),
        width,
        color,
    );
    canvas.stroke_line(
        (cx - size * 0.18, box_.bottom() - size * 0.50),
        (cx, box_.bottom() - size * 0.32),
        width,
        color,
    );
    canvas.stroke_line(
        (cx + size * 0.18, box_.bottom() - size * 0.50),
        (cx, box_.bottom() - size * 0.32),
        width,
        color,
    );
    canvas.hline(
        cx - size * 0.26,
        box_.bottom() - size * 0.14,
        size * 0.52,
        width,
        color,
    );
}

/// 折角箭头，`dir` 为指向方向，如 `(-1.0, 0.0)` 向左、`(0.0, 1.0)` 向下。
///
/// 四个方向共用同一份几何：先归一化方向，再用它的垂线张开两个端点，因此
/// 左右翻页与上下展开的箭头粗细、张角完全一致。
pub fn chevron_dir(canvas: &mut Canvas, rect: Rect, dir: (f32, f32), color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let len = (dir.0 * dir.0 + dir.1 * dir.1).sqrt();
    if len < 1e-6 {
        return;
    }
    let (dx, dy) = (dir.0 / len, dir.1 / len);
    let (px, py) = (-dy, dx);
    let (cx, cy) = (
        box_.center_x() + dx * size * 0.10,
        box_.center_y() + dy * size * 0.10,
    );
    let tip = (cx + dx * size * 0.12, cy + dy * size * 0.12);
    let base = (cx - dx * size * 0.12, cy - dy * size * 0.12);
    let arm = size * 0.20;
    canvas.stroke_line(
        (base.0 + px * arm, base.1 + py * arm),
        tip,
        width,
        color,
    );
    canvas.stroke_line(
        (base.0 - px * arm, base.1 - py * arm),
        tip,
        width,
        color,
    );
}

/// 箭头/折角，`direction` 取 `-1` 向上、`1` 向下。
pub fn chevron(canvas: &mut Canvas, rect: Rect, direction: f32, color: Color) {
    chevron_dir(canvas, rect, (0.0, direction), color);
}

/// 放大镜：圆环 + 斜柄。
pub fn search(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let radius = size * 0.28;
    let cx = box_.center_x() - size * 0.06;
    let cy = box_.center_y() - size * 0.06;
    canvas.stroke_arc(cx, cy, radius, width, 0.0, 360.0, color);
    canvas.stroke_line(
        (cx + radius * 0.70, cy + radius * 0.70),
        (box_.right() - size * 0.12, box_.bottom() - size * 0.12),
        width,
        color,
    );
}

/// 加号：新建、添加。
pub fn plus(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.center_x(), box_.center_y());
    let arm = size * 0.30;
    canvas.stroke_line((cx - arm, cy), (cx + arm, cy), width, color);
    canvas.stroke_line((cx, cy - arm), (cx, cy + arm), width, color);
}

/// 叉号：关闭、清除。
pub fn close(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.center_x(), box_.center_y());
    let arm = size * 0.26;
    canvas.stroke_line(
        (cx - arm, cy - arm),
        (cx + arm, cy + arm),
        width,
        color,
    );
    canvas.stroke_line(
        (cx + arm, cy - arm),
        (cx - arm, cy + arm),
        width,
        color,
    );
}

/// 勾号：确认、已选。
pub fn check(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.center_x(), box_.center_y());
    canvas.stroke_line(
        (cx - size * 0.28, cy + size * 0.02),
        (cx - size * 0.06, cy + size * 0.24),
        width,
        color,
    );
    canvas.stroke_line(
        (cx - size * 0.06, cy + size * 0.24),
        (cx + size * 0.30, cy - size * 0.22),
        width,
        color,
    );
}

/// 返回箭头：向左的杆 + 两个折角。
pub fn back(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.center_x(), box_.center_y());
    let arm = size * 0.30;
    canvas.stroke_line((cx + arm, cy), (cx - arm, cy), width, color);
    canvas.stroke_line(
        (cx - arm, cy),
        (cx - arm + size * 0.18, cy - size * 0.18),
        width,
        color,
    );
    canvas.stroke_line(
        (cx - arm, cy),
        (cx - arm + size * 0.18, cy + size * 0.18),
        width,
        color,
    );
}

/// 文件夹：带左上标签的轮廓。
pub fn folder(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let left = box_.x + size * 0.12;
    let right = box_.right() - size * 0.12;
    let bottom = box_.bottom() - size * 0.18;
    let tab_top = box_.y + size * 0.20;
    let shoulder = box_.y + size * 0.32;
    let tab_right = left + size * 0.26;

    canvas.stroke_line((left, bottom), (left, tab_top), width, color);
    canvas.stroke_line((left, tab_top), (tab_right, tab_top), width, color);
    canvas.stroke_line(
        (tab_right, tab_top),
        (tab_right + size * 0.08, shoulder),
        width,
        color,
    );
    canvas.stroke_line(
        (tab_right + size * 0.08, shoulder),
        (right, shoulder),
        width,
        color,
    );
    canvas.stroke_line((right, shoulder), (right, bottom), width, color);
    canvas.stroke_line((right, bottom), (left, bottom), width, color);
}

/// 文件：右上折角的页 + 两条正文线。
pub fn file(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let left = box_.x + size * 0.22;
    let right = box_.right() - size * 0.22;
    let top = box_.y + size * 0.14;
    let bottom = box_.bottom() - size * 0.14;
    let fold = size * 0.20;

    canvas.stroke_line((left, top), (right - fold, top), width, color);
    canvas.stroke_line((right - fold, top), (right, top + fold), width, color);
    canvas.stroke_line((right, top + fold), (right, bottom), width, color);
    canvas.stroke_line((right, bottom), (left, bottom), width, color);
    canvas.stroke_line((left, bottom), (left, top), width, color);

    let body_x = left + size * 0.10;
    let body_w = size * 0.32;
    for row in 0..2 {
        let y = top + size * (0.36 + row as f32 * 0.16);
        canvas.stroke_line((body_x, y), (body_x + body_w, y), width, color);
    }
}

/// 垃圾桶：盖 + 桶身 + 两条竖线。
pub fn trash(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let left = box_.x + size * 0.28;
    let right = box_.right() - size * 0.28;
    let lid = box_.y + size * 0.30;
    let bottom = box_.bottom() - size * 0.14;
    let cx = box_.center_x();

    canvas.stroke_line(
        (left - size * 0.04, lid),
        (right + size * 0.04, lid),
        width,
        color,
    );
    canvas.stroke_line(
        (cx - size * 0.10, lid),
        (cx - size * 0.10, lid - size * 0.10),
        width,
        color,
    );
    canvas.stroke_line(
        (cx + size * 0.10, lid),
        (cx + size * 0.10, lid - size * 0.10),
        width,
        color,
    );
    canvas.stroke_line(
        (cx - size * 0.10, lid - size * 0.10),
        (cx + size * 0.10, lid - size * 0.10),
        width,
        color,
    );
    canvas.stroke_line((left, lid), (left + size * 0.05, bottom), width, color);
    canvas.stroke_line((right, lid), (right - size * 0.05, bottom), width, color);
    canvas.stroke_line(
        (left + size * 0.05, bottom),
        (right - size * 0.05, bottom),
        width,
        color,
    );
    for offset in [-size * 0.07, size * 0.07] {
        canvas.stroke_line(
            (cx + offset, lid + size * 0.12),
            (cx + offset, bottom - size * 0.08),
            width,
            color,
        );
    }
}

/// 设置：三条滑杆，每条带一个旋钮。
pub fn settings(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let left = box_.x + size * 0.16;
    let right = box_.right() - size * 0.16;
    let rows = [(0.28f32, 0.70f32), (0.50, 0.34), (0.72, 0.58)];
    for (row_y, knob_t) in rows {
        let y = box_.y + size * row_y;
        canvas.stroke_line((left, y), (right, y), width, color);
        let knob_x = left + (right - left) * knob_t;
        canvas.fill_circle(knob_x, y, size * 0.10, color);
    }
}

/// 更多：水平三点。
pub fn more(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let cy = box_.center_y();
    let gap = size * 0.22;
    for offset in [-gap, 0.0, gap] {
        canvas.fill_circle(box_.center_x() + offset, cy, size * 0.075, color);
    }
}

/// 主页：屋顶两条斜线 + 墙体三边。
pub fn home(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let apex = (box_.center_x(), box_.y + size * 0.16);
    let left = box_.x + size * 0.18;
    let right = box_.right() - size * 0.18;
    let eave = box_.y + size * 0.42;
    let bottom = box_.bottom() - size * 0.16;

    canvas.stroke_line(apex, (left, eave), width, color);
    canvas.stroke_line(apex, (right, eave), width, color);
    canvas.stroke_line((left, eave), (left, bottom), width, color);
    canvas.stroke_line((right, eave), (right, bottom), width, color);
    canvas.stroke_line((left, bottom), (right, bottom), width, color);
}

/// 星标：五角星轮廓，用十个顶点连成闭合折线。
pub fn star(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.center_x(), box_.center_y());
    let outer = size * 0.36;
    let inner = outer * 0.42;
    let point = |radius: f32, index: usize| {
        // 从正上方起，每 36° 一个顶点，内外交替
        let angle = -std::f32::consts::FRAC_PI_2
            + index as f32 * std::f32::consts::PI / 5.0;
        (cx + angle.cos() * radius, cy + angle.sin() * radius)
    };
    let mut previous = point(outer, 0);
    for index in 1..=10 {
        let radius = match index % 2 {
            0 => outer,
            _ => inner,
        };
        let next = point(radius, index);
        canvas.stroke_line(previous, next, width, color);
        previous = next;
    }
}

/// 信息：圆环 + 圆点 + 竖杆。
pub fn info(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.center_x(), box_.center_y());
    let radius = size * 0.36;
    canvas.stroke_arc(cx, cy, radius, width, 0.0, 360.0, color);
    canvas.fill_circle(cx, cy - radius * 0.42, width * 0.72, color);
    canvas.stroke_line(
        (cx, cy - radius * 0.06),
        (cx, cy + radius * 0.50),
        width,
        color,
    );
}

/// 警告：圆角三角 + 感叹号。
pub fn warning(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let apex = (box_.center_x(), box_.y + size * 0.14);
    let left = (box_.x + size * 0.14, box_.bottom() - size * 0.16);
    let right = (box_.right() - size * 0.14, box_.bottom() - size * 0.16);
    canvas.stroke_line(apex, left, width, color);
    canvas.stroke_line(apex, right, width, color);
    canvas.stroke_line(left, right, width, color);

    let cx = box_.center_x();
    let stem_top = box_.y + size * 0.36;
    let stem_bottom = box_.bottom() - size * 0.36;
    canvas.stroke_line((cx, stem_top), (cx, stem_bottom), width, color);
    canvas.fill_circle(cx, box_.bottom() - size * 0.25, width * 0.72, color);
}

/// 刷新：一个不闭合的圆环 + 顺时针箭头。
pub fn refresh(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.center_x(), box_.center_y());
    let radius = size * 0.30;
    // 从 0° 顺时针扫 300°，在右上留出 60° 缺口给箭头
    canvas.stroke_arc(cx, cy, radius, width, 0.0, 300.0, color);
    // 缺口处画一个折角，方向沿圆周切线
    let angle = 300.0f32.to_radians();
    let tip = (cx + angle.cos() * radius, cy + angle.sin() * radius);
    let arm = size * 0.13;
    canvas.stroke_line(tip, (tip.0 + arm, tip.1 - arm * 0.2), width, color);
    canvas.stroke_line(tip, (tip.0 - arm * 0.2, tip.1 + arm), width, color);
}

/// 锁：锁体 + 上方拱形锁梁。
pub fn lock(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let body = Rect::new(
        box_.x + size * 0.20,
        box_.y + size * 0.44,
        size * 0.60,
        size * 0.40,
    );
    canvas.stroke_rounded_rect(body, radius_all(size * 0.08), width, color);
    // 锁梁：半个圆环，两端垂到锁体顶边
    let shackle_r = size * 0.20;
    let cx = box_.center_x();
    let shackle_y = body.y - shackle_r * 0.35;
    canvas.stroke_arc(cx, shackle_y, shackle_r, width, 180.0, 360.0, color);
    canvas.stroke_line(
        (cx - shackle_r, shackle_y),
        (cx - shackle_r, body.y),
        width,
        color,
    );
    canvas.stroke_line(
        (cx + shackle_r, shackle_y),
        (cx + shackle_r, body.y),
        width,
        color,
    );
}

/// 亮度：中心圆 + 八条放射线。
pub fn brightness(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.center_x(), box_.center_y());
    canvas.stroke_arc(cx, cy, size * 0.20, width, 0.0, 360.0, color);
    for index in 0..8 {
        let angle = index as f32 * std::f32::consts::PI / 4.0;
        let (sin, cos) = angle.sin_cos();
        let near = size * 0.28;
        let far = size * 0.38;
        canvas.stroke_line(
            (cx + cos * near, cy + sin * near),
            (cx + cos * far, cy + sin * far),
            width,
            color,
        );
    }
}

/// 剪贴板：夹板 + 顶部夹子。
pub fn clipboard(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let board = Rect::new(
        box_.x + size * 0.22,
        box_.y + size * 0.16,
        size * 0.56,
        size * 0.68,
    );
    canvas.stroke_rounded_rect(board, radius_all(size * 0.08), width, color);
    let clip = Rect::new(
        box_.center_x() - size * 0.16,
        board.y - size * 0.06,
        size * 0.32,
        size * 0.12,
    );
    canvas.fill_rounded_rect(clip, radius_all(size * 0.04), color);
    for row in 0..2 {
        let y = board.y + size * (0.36 + row as f32 * 0.16);
        canvas.stroke_line(
            (board.x + size * 0.10, y),
            (board.right() - size * 0.10, y),
            width,
            color,
        );
    }
}

/// 日历：外框 + 顶部挂环 + 一条分隔线。
pub fn calendar(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let body = Rect::new(
        box_.x + size * 0.16,
        box_.y + size * 0.24,
        size * 0.68,
        size * 0.58,
    );
    canvas.stroke_rounded_rect(body, radius_all(size * 0.08), width, color);
    canvas.stroke_line(
        (body.x, body.y + size * 0.18),
        (body.right(), body.y + size * 0.18),
        width,
        color,
    );
    for offset in [-size * 0.16, size * 0.16] {
        canvas.stroke_line(
            (box_.center_x() + offset, box_.y + size * 0.14),
            (box_.center_x() + offset, body.y + size * 0.02),
            width,
            color,
        );
    }
}

/// 列表视图：三行「圆点 + 横线」。
pub fn list_view(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let left = box_.x + size * 0.20;
    let right = box_.right() - size * 0.20;
    for row in 0..3 {
        let y = box_.y + size * (0.26 + row as f32 * 0.24);
        canvas.fill_circle(left, y, width * 0.9, color);
        canvas.stroke_line((left + size * 0.14, y), (right, y), width, color);
    }
}

/// 网格视图：两行两列共四个方块。
pub fn grid_view(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let side = size * 0.26;
    let gap = size * 0.12;
    let origin = box_.center_x() - (side * 2.0 + gap) * 0.5;
    let top = box_.center_y() - (side * 2.0 + gap) * 0.5;
    for row in 0..2 {
        for col in 0..2 {
            let cell = Rect::new(
                origin + col as f32 * (side + gap),
                top + row as f32 * (side + gap),
                side,
                side,
            );
            canvas.stroke_rounded_rect(cell, radius_all(size * 0.05), width, color);
        }
    }
}

/// 排序：长度递减的三条横线。
pub fn sort(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let left = box_.x + size * 0.18;
    for (row, ratio) in [1.0f32, 0.68, 0.38].iter().enumerate() {
        let y = box_.y + size * (0.28 + row as f32 * 0.22);
        canvas.stroke_line(
            (left, y),
            (left + size * 0.62 * ratio, y),
            width,
            color,
        );
    }
}

/// 铅笔：斜杆 + 笔尖 + 尾部橡皮。
pub fn pencil(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let tip = (box_.x + size * 0.18, box_.bottom() - size * 0.18);
    let tail = (box_.right() - size * 0.20, box_.y + size * 0.20);
    canvas.stroke_line(tip, tail, width, color);
    // 笔尖：从尖端向后张开的两条短线
    let (dx, dy) = (tail.0 - tip.0, tail.1 - tip.1);
    let len = (dx * dx + dy * dy).sqrt().max(1e-6);
    let (ux, uy) = (dx / len, dy / len);
    let (px, py) = (-uy, ux);
    let arm = size * 0.13;
    canvas.stroke_line(tip, (tip.0 + ux * arm + px * arm, tip.1 + uy * arm + py * arm), width, color);
    canvas.stroke_line(tip, (tip.0 + ux * arm - px * arm, tip.1 + uy * arm - py * arm), width, color);
}

/// 复制：两张错位的页。
pub fn copy(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let back = Rect::new(
        box_.x + size * 0.34,
        box_.y + size * 0.14,
        size * 0.46,
        size * 0.52,
    );
    canvas.stroke_rounded_rect(back, radius_all(size * 0.06), width, color);
    let front = Rect::new(
        box_.x + size * 0.20,
        box_.y + size * 0.34,
        size * 0.46,
        size * 0.52,
    );
    canvas.stroke_rounded_rect(front, radius_all(size * 0.06), width, color);
}

/// 眼睛：两段对称弧 + 中心圆。
pub fn eye(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.center_x(), box_.center_y());
    let radius = size * 0.34;
    // 上下两条弧拼成眼形
    canvas.stroke_arc(cx, cy, radius, width, 200.0, 340.0, color);
    canvas.stroke_arc(cx, cy, radius, width, 20.0, 160.0, color);
    canvas.fill_circle(cx, cy, size * 0.11, color);
}

/// 月亮：两段圆弧夹出的月牙，右侧被「吃掉」一块。
pub fn moon(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.center_x(), box_.center_y());
    let radius = size * 0.30;
    // 月牙 = 大圆减去一个右移的小圆。两圆交点就是月牙的两个尖角，
    // 画出来的两条弧正好是月牙的内外边界。
    let shift = radius * 0.35;
    let inner = radius * 0.90;
    // 交点角度由两圆的半径比决定，直接按比例写死，省掉开方与反正切。
    canvas.stroke_arc(cx, cy, radius, width, 63.5, 233.0, color);
    canvas.stroke_arc(cx + shift, cy, inner, width, 83.9, 192.3, color);
}

/// 图片：相框 + 左上小太阳 + 一道山脊。
pub fn image(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let frame = Rect::new(
        box_.x + size * 0.14,
        box_.y + size * 0.20,
        size * 0.72,
        size * 0.60,
    );
    canvas.stroke_rounded_rect(frame, radius_all(size * 0.08), width, color);
    canvas.fill_circle(
        frame.x + size * 0.18,
        frame.y + size * 0.18,
        size * 0.055,
        color,
    );
    let base = frame.bottom() - size * 0.08;
    let peak = (frame.x + size * 0.28, frame.y + size * 0.26);
    canvas.stroke_line((frame.x + size * 0.08, base), peak, width, color);
    canvas.stroke_line(peak, (frame.right() - size * 0.08, base), width, color);
}

/// 终端：窗口框 + `>` 提示符 + 光标下划线。
pub fn terminal(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let frame = Rect::new(
        box_.x + size * 0.10,
        box_.y + size * 0.22,
        size * 0.80,
        size * 0.56,
    );
    canvas.stroke_rounded_rect(frame, radius_all(size * 0.08), width, color);
    let (px, py) = (frame.x + size * 0.16, frame.y + size * 0.22);
    let bend = (px + size * 0.13, py + size * 0.14);
    canvas.stroke_line((px, py), bend, width, color);
    canvas.stroke_line(bend, (px, py + size * 0.28), width, color);
    let under = frame.bottom() - size * 0.10;
    canvas.stroke_line(
        (frame.x + size * 0.34, under),
        (frame.right() - size * 0.14, under),
        width,
        color,
    );
}

/// 电源：缺口朝上的圆环 + 顶部竖线。
pub fn power(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let (cx, cy) = (box_.center_x(), box_.center_y());
    // 从 300° 扫 300°：240°..300° 这段缺口正好落在正上方。
    canvas.stroke_arc(cx, cy, size * 0.30, width, 300.0, 300.0, color);
    canvas.stroke_line(
        (cx, cy - size * 0.42),
        (cx, cy - size * 0.06),
        width,
        color,
    );
}

/// 铃铛：拱形罩 + 底边 + 摆锤。
pub fn bell(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let cx = box_.center_x();
    let dome = box_.y + size * 0.50;
    let radius = size * 0.24;
    canvas.stroke_arc(cx, dome, radius, width, 180.0, 180.0, color);
    let base = dome + size * 0.18;
    canvas.stroke_line((cx - radius, dome), (cx - radius, base), width, color);
    canvas.stroke_line((cx + radius, dome), (cx + radius, base), width, color);
    canvas.stroke_line(
        (cx - radius * 1.2, base),
        (cx + radius * 1.2, base),
        width,
        color,
    );
    canvas.fill_circle(cx, base + size * 0.07, size * 0.045, color);
}

/// 键盘：外框 + 两排按键 + 空格条。
pub fn keyboard(canvas: &mut Canvas, rect: Rect, color: Color) {
    let box_ = square(rect);
    let size = box_.w;
    let width = stroke(size);
    let frame = Rect::new(
        box_.x + size * 0.08,
        box_.y + size * 0.30,
        size * 0.84,
        size * 0.42,
    );
    canvas.stroke_rounded_rect(frame, radius_all(size * 0.06), width, color);
    for row in 0..2 {
        let y = frame.y + size * (0.10 + row as f32 * 0.11);
        for col in 0..4 {
            let x = frame.x + size * (0.10 + col as f32 * 0.16);
            canvas.fill_circle(x, y, size * 0.030, color);
        }
    }
    let space = frame.bottom() - size * 0.09;
    canvas.stroke_line(
        (frame.x + size * 0.22, space),
        (frame.right() - size * 0.22, space),
        width,
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_draw_within_box() {
        let mut canvas = Canvas::new(40, 40);
        let box_ = Rect::new(12.0, 12.0, 16.0, 16.0);
        battery(&mut canvas, box_, 0.6, false, Color::WHITE);
        wifi(&mut canvas, box_, 4, Color::WHITE);
        volume(&mut canvas, box_, 0.5, false, Color::WHITE);
        mic(&mut canvas, box_, 0.4, true, Color::WHITE);
        bluetooth(&mut canvas, box_, Color::WHITE);
        updates(&mut canvas, box_, Color::WHITE);
        let painted = canvas.data().chunks_exact(4).filter(|px| px[3] > 0).count();
        assert!(painted > 0, "图标应画出像素");
    }

    #[test]
    fn muted_volume_still_visible() {
        let mut canvas = Canvas::new(20, 20);
        volume(&mut canvas, canvas_bounds(), 0.0, true, Color::WHITE);
        let painted = canvas.data().chunks_exact(4).filter(|px| px[3] > 0).count();
        assert!(painted > 10);
    }

    #[test]
    fn navigation_icons_stay_inside_box() {
        let icons: [fn(&mut Canvas, Rect, Color); 10] = [
            search, plus, close, check, back, folder, file, trash, settings, more,
        ];
        assert_icons_fit(icons);
    }

    #[test]
    fn settings_and_files_icons_stay_inside_box() {
        let icons: [fn(&mut Canvas, Rect, Color); 15] = [
            home, star, info, warning, refresh, lock, brightness, clipboard,
            calendar, list_view, grid_view, sort, pencil, copy, eye,
        ];
        assert_icons_fit(icons);
    }

    #[test]
    fn shell_icons_stay_inside_box() {
        let icons: [fn(&mut Canvas, Rect, Color); 6] =
            [moon, image, terminal, power, bell, keyboard];
        assert_icons_fit(icons);
    }

    #[test]
    fn moon_is_hollow_on_the_right() {
        let box_ = Rect::new(12.0, 12.0, 16.0, 16.0);
        let mut canvas = Canvas::new(40, 40);
        moon(&mut canvas, box_, Color::WHITE);
        // 月牙左侧有弧线、右侧中心被挖空，这是与实心圆最直观的区别。
        let mut left = 0;
        let mut middle = 0;
        for y in 14..27u32 {
            for x in 12..20u32 {
                if canvas.pixel(x, y)[3] > 0 {
                    left += 1;
                }
            }
            for x in 20..24u32 {
                if canvas.pixel(x, y)[3] > 0 {
                    middle += 1;
                }
            }
        }
        assert!(left > 0, "左侧应有弧线");
        assert!(left > middle * 2, "月牙应明显偏左");
    }

    /// 逐个绘制并逐像素断言：既不越出盒子，也确实画出了东西。
    fn assert_icons_fit<const N: usize>(icons: [fn(&mut Canvas, Rect, Color); N]) {
        let box_ = Rect::new(12.0, 12.0, 16.0, 16.0);
        for icon in icons {
            let mut canvas = Canvas::new(40, 40);
            icon(&mut canvas, box_, Color::WHITE);
            let mut painted = 0;
            for y in 0..40u32 {
                for x in 0..40u32 {
                    if canvas.pixel(x, y)[3] == 0 {
                        continue;
                    }
                    painted += 1;
                    assert!(
                        x >= 11 && x <= 28 && y >= 11 && y <= 28,
                        "图标不应越出盒子"
                    );
                }
            }
            assert!(painted > 20, "图标应画出足够像素");
        }
    }

    #[test]
    fn chevron_dir_points_both_ways() {
        let box_ = Rect::new(12.0, 12.0, 16.0, 16.0);
        let left = painted_half(box_, (-1.0, 0.0));
        let right = painted_half(box_, (1.0, 0.0));
        // 向左与向右应当大致互为镜像：像素量相近、重心分别在左半与右半
        assert!(left.1.abs_diff(right.1) < 8, "左右箭头像素量应接近");
        assert!(left.0 < 20.0, "向左箭头重心应偏左");
        assert!(right.0 > 20.0, "向右箭头重心应偏右");
    }

    /// 返回 `(重心横坐标, 像素数)`。
    fn painted_half(box_: Rect, dir: (f32, f32)) -> (f32, u32) {
        let mut canvas = Canvas::new(40, 40);
        chevron_dir(&mut canvas, box_, dir, Color::WHITE);
        let mut sum = 0.0;
        let mut count = 0;
        for y in 0..40u32 {
            for x in 0..40u32 {
                if canvas.pixel(x, y)[3] == 0 {
                    continue;
                }
                sum += x as f32;
                count += 1;
            }
        }
        (sum / count.max(1) as f32, count)
    }

    fn canvas_bounds() -> Rect {
        Rect::new(2.0, 2.0, 16.0, 16.0)
    }
}