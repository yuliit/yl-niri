//! 软件光栅化画布。
//!
//! 不依赖 GPU 与 skia，直接往一块 `RGBA8888`（直通 alpha）缓冲里画。所有图元
//! 都用「有符号距离 + 覆盖率」做抗锯齿，因此输出是确定的，可以在单测里逐像素
//! 断言。上层组件每帧重画一张整屏缓冲，再交给 `yl-wayland` 上传到 `wl_shm`。

use crate::geom::{Insets, Radii, Rect};
use yl_core::Rgb;

/// 直通 alpha 的 8 位颜色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    pub const BLACK: Color = Color::rgb(0, 0, 0);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// 由 `yl-core` 的颜色构造不透明色。
    pub const fn from_rgb(rgb: Rgb) -> Self {
        Self {
            r: rgb.r,
            g: rgb.g,
            b: rgb.b,
            a: 255,
        }
    }

    /// 由 `yl-core` 的颜色加透明度构造。
    pub fn from_rgb_alpha(rgb: Rgb, alpha: f64) -> Self {
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        Self {
            r: rgb.r,
            g: rgb.g,
            b: rgb.b,
            a,
        }
    }

    /// 由 `#rrggbb` 解析，失败回退为中性灰。
    pub fn hex(value: &str) -> Self {
        Self::from_rgb(yl_core::generated::hex_rgb(value))
    }

    /// 替换透明度。
    pub fn with_alpha(self, alpha: f64) -> Self {
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        Self { a, ..self }
    }

    /// 在当前透明度基础上再乘一个系数。
    pub fn fade(self, factor: f64) -> Self {
        let a = (self.a as f64 * factor.clamp(0.0, 1.0)).round() as u8;
        Self { a, ..self }
    }

    /// 与另一个颜色做线性插值，`t = 0` 取 `self`。
    pub fn lerp(self, other: Color, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Self {
            r: mix(self.r, other.r),
            g: mix(self.g, other.g),
            b: mix(self.b, other.b),
            a: mix(self.a, other.a),
        }
    }
}

/// RGBA8888 画布。
pub struct Canvas {
    width: u32,
    height: u32,
    data: Vec<u8>,
    clip: Option<Rect>,
    damage: Option<Rect>,
    opacity: f32,
}

impl Canvas {
    /// 新建全透明画布。
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![0; (width as usize * height as usize) * 4],
            clip: None,
            damage: None,
            opacity: 1.0,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// 整块画布对应的矩形。
    pub fn bounds(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width as f32, self.height as f32)
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// 设置裁剪区；传入 `None` 取消裁剪。
    pub fn set_clip(&mut self, clip: Option<Rect>) {
        self.clip = clip;
    }

    /// 当前生效的裁剪区。
    pub fn clip(&self) -> Rect {
        self.clip.unwrap_or_else(|| self.bounds())
    }

    /// 设置整块画布的不透明度（0..1），之后画的每一个像素都按这个系数衰减。
    ///
    /// 入场淡入这类「整体透明度动画」只需要改这一个值再重画一帧，不必把
    /// 每个颜色逐一乘一遍；文字、投影、底板都走 [`Canvas::blend_pixel`]，
    /// 所以会一起淡入，不会出现「底板淡入、文字先出现」的割裂感。
    pub fn set_opacity(&mut self, opacity: f32) {
        self.opacity = opacity.clamp(0.0, 1.0);
    }

    /// 当前整块画布的不透明度。
    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// 累计脏区（已裁到画布内、已取整到像素）。`None` 表示还没画过东西。
    pub fn damage(&self) -> Option<Rect> {
        self.damage
    }

    /// 取走脏区并清空，用于「一帧结束后提交给 `wl_surface::damage`」。
    pub fn take_damage(&mut self) -> Option<Rect> {
        self.damage.take()
    }

    /// 手工标记脏区，用于表面尺寸变化、外部贴图刷新这类不经过绘制的情况。
    pub fn add_damage(&mut self, rect: Rect) {
        let snapped = rect.to_pixels(self.bounds());
        if snapped.w <= 0.0 || snapped.h <= 0.0 {
            return;
        }
        self.damage = Some(match self.damage {
            Some(previous) => previous.union(snapped),
            None => snapped,
        });
    }

    /// 单像素脏区标记，交给 `blend_pixel` 内部调用。
    fn mark_pixel(&mut self, x: i32, y: i32) {
        let one = Rect::new(x as f32, y as f32, 1.0, 1.0);
        self.damage = Some(match self.damage {
            Some(previous) => previous.union(one),
            None => one,
        });
    }

    /// 用不透明色铺满。
    pub fn clear(&mut self, color: Color) {
        let pixels = self.width as usize * self.height as usize;
        for i in 0..pixels {
            let o = i * 4;
            self.data[o] = color.r;
            self.data[o + 1] = color.g;
            self.data[o + 2] = color.b;
            self.data[o + 3] = color.a;
        }
        self.damage = Some(self.bounds());
    }

    /// 单像素混合，`coverage` 是抗锯齿覆盖率（0..1）。
    pub fn blend_pixel(&mut self, x: i32, y: i32, color: Color, coverage: f32) {
        if coverage <= 0.0 || color.a == 0 {
            return;
        }
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let cx = x as f32 + 0.5;
        let cy = y as f32 + 0.5;
        if let Some(clip) = self.clip {
            if !clip.contains(cx, cy) {
                return;
            }
        }

        let src_a = (color.a as f32 / 255.0) * coverage.clamp(0.0, 1.0) * self.opacity;
        if src_a <= 0.0 {
            return;
        }
        self.mark_pixel(x, y);
        let dst_a = self.data[(y as usize * self.width as usize + x as usize) * 4 + 3] as f32
            / 255.0;
        let out_a = src_a + dst_a * (1.0 - src_a);

        let offset = (y as usize * self.width as usize + x as usize) * 4;
        if out_a <= 0.0 {
            self.data[offset..offset + 4].copy_from_slice(&[0, 0, 0, 0]);
            return;
        }
        for (index, channel) in [color.r, color.g, color.b].iter().enumerate() {
            let dst = self.data[offset + index] as f32;
            let mixed = (*channel as f32 * src_a + dst * dst_a * (1.0 - src_a)) / out_a;
            self.data[offset + index] = mixed.round().clamp(0.0, 255.0) as u8;
        }
        self.data[offset + 3] = (out_a * 255.0).round() as u8;
    }

    /// 取某像素（用于测试与吸管）。
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let o = (y as usize * self.width as usize + x as usize) * 4;
        [
            self.data[o],
            self.data[o + 1],
            self.data[o + 2],
            self.data[o + 3],
        ]
    }

    /// 填充矩形（边缘带抗锯齿）。
    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.fill_rounded_rect(rect, [0.0; 4], color);
    }

    /// 填充四角半径可不同的圆角矩形。
    pub fn fill_rounded_rect(&mut self, rect: Rect, radii: Radii, color: Color) {
        if rect.w <= 0.0 || rect.h <= 0.0 || color.a == 0 {
            return;
        }
        let (x0, y0, x1, y1) = self.pixel_bounds(rect);
        for y in y0..y1 {
            for x in x0..x1 {
                let coverage =
                    rounded_rect_coverage(x as f32 + 0.5, y as f32 + 0.5, rect, radii);
                self.blend_pixel(x, y, color, coverage);
            }
        }
    }

    /// 圆角矩形描边，`width` 为线宽。
    pub fn stroke_rounded_rect(&mut self, rect: Rect, radii: Radii, width: f32, color: Color) {
        if rect.w <= 0.0 || rect.h <= 0.0 || width <= 0.0 {
            return;
        }
        let half = width * 0.5;
        let (x0, y0, x1, y1) = self.pixel_bounds(rect.shrink(-width));
        for y in y0..y1 {
            for x in x0..x1 {
                let d = rounded_rect_distance(x as f32 + 0.5, y as f32 + 0.5, rect, radii);
                let coverage = band_coverage(d + half, half);
                self.blend_pixel(x, y, color, coverage);
            }
        }
    }

    /// 圆角矩形内部填充垂直渐变（用于玻璃高光）。
    pub fn fill_rounded_rect_gradient(
        &mut self,
        rect: Rect,
        radii: Radii,
        top: Color,
        bottom: Color,
    ) {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let (x0, y0, x1, y1) = self.pixel_bounds(rect);
        for y in y0..y1 {
            let t = ((y as f32 + 0.5 - rect.y) / rect.h).clamp(0.0, 1.0);
            let color = top.lerp(bottom, t);
            for x in x0..x1 {
                let coverage =
                    rounded_rect_coverage(x as f32 + 0.5, y as f32 + 0.5, rect, radii);
                self.blend_pixel(x, y, color, coverage);
            }
        }
    }

    /// 实心圆。
    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: Color) {
        self.fill_ring(cx, cy, radius, radius, color);
    }

    /// 圆环，`inner` 到 `outer` 之间的带状区域。
    pub fn fill_ring(&mut self, cx: f32, cy: f32, inner: f32, outer: f32, color: Color) {
        if outer <= 0.0 || color.a == 0 {
            return;
        }
        let (x0, y0, x1, y1) = self.pixel_bounds(Rect::new(
            cx - outer,
            cy - outer,
            outer * 2.0,
            outer * 2.0,
        ));
        for y in y0..y1 {
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                let coverage = (0.5 - (dist - outer)).min(inner + 0.5 - dist);
                self.blend_pixel(x, y, color, coverage.clamp(0.0, 1.0));
            }
        }
    }

    /// 柔和投影：以圆角矩形为内轮廓，向外按二次衰减铺开。
    ///
    /// 真正的着色器会做高斯卷积，这里用「到圆角矩形的有符号距离 + 二次衰减」
    /// 近似，单遍即可，成本随投影面积线性增长。投影只画在轮廓之外，不会盖住
    /// 主体本身，所以调用顺序是「先投影、后主体」。
    ///
    /// - `blur`：向外扩散的像素半径，0 表示不画；
    /// - `offset_y`：整体向下偏移，模拟光源在上方；
    /// - `color`：投影颜色，其 alpha 作为最大不透明度。
    pub fn soft_shadow(&mut self, rect: Rect, radii: Radii, blur: f32, offset_y: f32, color: Color) {
        if blur <= 0.0 || color.a == 0 || rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let shadow = Rect::new(rect.x, rect.y + offset_y, rect.w, rect.h);
        let bounds = shadow.expand(blur + 1.0);
        let (x0, y0, x1, y1) = self.pixel_bounds(bounds);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = rounded_rect_distance(x as f32 + 0.5, y as f32 + 0.5, shadow, radii);
                let coverage = if d <= 0.0 {
                    0.0
                } else {
                    let t = (d / blur).clamp(0.0, 1.0);
                    (1.0 - t) * (1.0 - t)
                };
                self.blend_pixel(x, y, color, coverage);
            }
        }
    }

    /// 圆弧（圆环的一段），角度以「屏幕坐标、顺时针、0° 指向 +x」计。
    pub fn stroke_arc(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        width: f32,
        start_deg: f32,
        sweep_deg: f32,
        color: Color,
    ) {
        if radius <= 0.0 || width <= 0.0 || sweep_deg.abs() < 0.5 {
            return;
        }
        let half = width * 0.5;
        let outer = radius + half;
        let (x0, y0, x1, y1) = self.pixel_bounds(Rect::new(
            cx - outer,
            cy - outer,
            outer * 2.0,
            outer * 2.0,
        ));
        for y in y0..y1 {
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                let radial = band_coverage(dist - radius, half);

                let angle = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                let start = start_deg.rem_euclid(360.0);
                let offset = (angle - start).rem_euclid(360.0);
                let sweep = sweep_deg.abs().min(360.0);
                let inside = if sweep >= 360.0 {
                    1.0
                } else {
                    let soft = 0.75;
                    (sweep - offset).min(offset).min(soft) / soft
                };
                self.blend_pixel(x, y, color, radial * inside.clamp(0.0, 1.0));
            }
        }
    }

    /// 线段（带圆头）。
    pub fn stroke_line(
        &mut self,
        from: (f32, f32),
        to: (f32, f32),
        width: f32,
        color: Color,
    ) {
        if width <= 0.0 || color.a == 0 {
            return;
        }
        let half = width * 0.5;
        let min_x = from.0.min(to.0) - half;
        let min_y = from.1.min(to.1) - half;
        let max_x = from.0.max(to.0) + half;
        let max_y = from.1.max(to.1) + half;
        let (x0, y0, x1, y1) =
            self.pixel_bounds(Rect::new(min_x, min_y, max_x - min_x, max_y - min_y));
        for y in y0..y1 {
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let dist = segment_distance(px, py, from, to);
                self.blend_pixel(x, y, color, (0.5 - (dist - half)).clamp(0.0, 1.0));
            }
        }
    }

    /// 水平线。
    pub fn hline(&mut self, x: f32, y: f32, width: f32, thickness: f32, color: Color) {
        self.fill_rect(Rect::new(x, y, width, thickness), color);
    }

    /// 把字形覆盖率位图按颜色刷到画布上。
    pub fn blit_coverage(
        &mut self,
        x: i32,
        y: i32,
        width: usize,
        height: usize,
        coverage: &[u8],
        color: Color,
    ) {
        for row in 0..height {
            for col in 0..width {
                let value = coverage[row * width + col];
                if value == 0 {
                    continue;
                }
                let alpha = value as f32 / 255.0;
                self.blend_pixel(x + col as i32, y + row as i32, color, alpha);
            }
        }
    }

    /// 把另一块画布（通常是离屏图层）按整数偏移合成到本画布上。
    ///
    /// 逐像素按 alpha 混合，源像素全透明处直接跳过；脏区按实际触碰的范围累积，
    /// 因此「图层整体位移」只产生一个矩形脏区，不会退化成整屏。
    pub fn draw_layer(&mut self, layer: &Canvas, dx: i32, dy: i32) {
        let clip = self.clip();
        let dst = Rect::new(
            dx as f32,
            dy as f32,
            layer.width as f32,
            layer.height as f32,
        )
        .intersect(clip);
        if dst.w <= 0.0 || dst.h <= 0.0 {
            return;
        }
        let x0 = dst.x.floor().max(0.0) as i32;
        let y0 = dst.y.floor().max(0.0) as i32;
        let x1 = dst.right().ceil().min(self.width as f32) as i32;
        let y1 = dst.bottom().ceil().min(self.height as f32) as i32;
        for y in y0..y1 {
            let sy = y - dy;
            if sy < 0 || sy >= layer.height as i32 {
                continue;
            }
            for x in x0..x1 {
                let sx = x - dx;
                if sx < 0 || sx >= layer.width as i32 {
                    continue;
                }
                let src = layer.pixel(sx as u32, sy as u32);
                if src[3] == 0 {
                    continue;
                }
                self.blend_pixel(x, y, Color::rgba(src[0], src[1], src[2], src[3]), 1.0);
            }
        }
    }

    /// 导出为 `wl_shm` 需要的 ARGB8888 预乘数据。
    ///
    /// `Argb8888` 是 32 位值 `0xAARRGGBB`，小端机器上内存里的字节序是
    /// `B, G, R, A`——和画布内部的 `R, G, B, A` 正好是反的。这里必须换序：
    /// 否则合成器会把蓝通道当成 alpha，整块背景就会「半透明」，后面的窗口
    /// 直接透出来（深色背景的蓝通道很小，问题尤其明显）。
    pub fn to_argb8888_premultiplied(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.data.len());
        for px in self.data.chunks_exact(4) {
            let a = px[3] as u32;
            let mul = |c: u8| ((c as u32 * a + 127) / 255) as u8;
            out.extend_from_slice(&[mul(px[2]), mul(px[1]), mul(px[0]), px[3]]);
        }
        out
    }

    fn pixel_bounds(&self, rect: Rect) -> (i32, i32, i32, i32) {
        let clip = self.clip();
        let area = rect.intersect(clip);
        if area.w <= 0.0 || area.h <= 0.0 {
            return (0, 0, 0, 0);
        }
        let x0 = area.x.floor().max(0.0) as i32;
        let y0 = area.y.floor().max(0.0) as i32;
        let x1 = area.right().ceil().min(self.width as f32) as i32;
        let y1 = area.bottom().ceil().min(self.height as f32) as i32;
        (x0, y0, x1, y1)
    }
}

/// 圆角矩形有符号距离（内部为负）。
fn rounded_rect_distance(px: f32, py: f32, rect: Rect, radii: Radii) -> f32 {
    let radius = corner_radius(px, py, rect, radii);
    let half_w = rect.w * 0.5;
    let half_h = rect.h * 0.5;
    let cx = rect.center_x();
    let cy = rect.center_y();

    let dx = (px - cx).abs() - (half_w - radius);
    let dy = (py - cy).abs() - (half_h - radius);
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    outside + dx.max(dy).min(0.0) - radius
}

fn rounded_rect_coverage(px: f32, py: f32, rect: Rect, radii: Radii) -> f32 {
    (0.5 - rounded_rect_distance(px, py, rect, radii)).clamp(0.0, 1.0)
}

fn corner_radius(px: f32, py: f32, rect: Rect, radii: Radii) -> f32 {
    let left = px < rect.center_x();
    let top = py < rect.center_y();
    let radius = match (top, left) {
        (true, true) => radii[0],
        (true, false) => radii[1],
        (false, false) => radii[2],
        (false, true) => radii[3],
    };
    radius.clamp(0.0, rect.w.min(rect.h) * 0.5)
}

/// 距中心线 `distance` 的带状区域覆盖率。
fn band_coverage(distance: f32, half: f32) -> f32 {
    (half + 0.5 - distance.abs()).clamp(0.0, 1.0)
}

fn segment_distance(px: f32, py: f32, from: (f32, f32), to: (f32, f32)) -> f32 {
    let vx = to.0 - from.0;
    let vy = to.1 - from.1;
    let length_sq = vx * vx + vy * vy;
    let t = if length_sq <= f32::EPSILON {
        0.0
    } else {
        (((px - from.0) * vx + (py - from.1) * vy) / length_sq).clamp(0.0, 1.0)
    };
    let dx = px - (from.0 + vx * t);
    let dy = py - (from.1 + vy * t);
    (dx * dx + dy * dy).sqrt()
}

/// 便捷：按 `Insets` 画一个内缩的胶囊。
pub fn chip_rect(outer: Rect, insets: Insets) -> Rect {
    outer.inset(insets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_rect_covers_interior_and_edges() {
        let mut canvas = Canvas::new(10, 10);
        canvas.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::WHITE);
        assert_eq!(canvas.pixel(0, 0), [255, 255, 255, 255]);
        assert_eq!(canvas.pixel(9, 9), [255, 255, 255, 255]);
    }

    #[test]
    fn transparent_canvas_outside_rect() {
        let mut canvas = Canvas::new(10, 10);
        canvas.fill_rect(Rect::new(2.0, 2.0, 4.0, 4.0), Color::WHITE);
        assert_eq!(canvas.pixel(0, 0), [0, 0, 0, 0]);
        assert_eq!(canvas.pixel(3, 3), [255, 255, 255, 255]);
    }

    #[test]
    fn rounded_corner_is_antialiased() {
        let mut canvas = Canvas::new(20, 20);
        canvas.fill_rounded_rect(Rect::new(0.0, 0.0, 20.0, 20.0), [10.0; 4], Color::WHITE);
        let corner = canvas.pixel(0, 0)[3];
        assert!(corner < 255, "圆角处应被裁掉，实际 alpha = {corner}");
        assert_eq!(canvas.pixel(10, 10)[3], 255);
    }

    #[test]
    fn clip_limits_drawing() {
        let mut canvas = Canvas::new(10, 10);
        canvas.set_clip(Some(Rect::new(0.0, 0.0, 5.0, 10.0)));
        canvas.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::WHITE);
        assert_eq!(canvas.pixel(4, 5)[3], 255);
        assert_eq!(canvas.pixel(6, 5)[3], 0);
    }

    #[test]
    fn opacity_fades_every_drawn_pixel() {
        let mut canvas = Canvas::new(10, 10);
        canvas.set_opacity(0.5);
        canvas.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::WHITE);
        assert_eq!(canvas.pixel(5, 5)[3], 128);
        assert_eq!(canvas.opacity(), 0.5);

        // 改回 1.0 后恢复正常不透明
        canvas.set_opacity(1.0);
        canvas.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::WHITE);
        assert_eq!(canvas.pixel(5, 5)[3], 255);
    }

    #[test]
    fn opacity_clamps_to_unit_range() {
        let mut canvas = Canvas::new(4, 4);
        canvas.set_opacity(2.0);
        assert_eq!(canvas.opacity(), 1.0);
        canvas.set_opacity(-1.0);
        assert_eq!(canvas.opacity(), 0.0);
    }

    #[test]
    fn gradient_goes_from_top_to_bottom() {
        let mut canvas = Canvas::new(4, 20);
        canvas.fill_rounded_rect_gradient(
            Rect::new(0.0, 0.0, 4.0, 20.0),
            [0.0; 4],
            Color::rgb(0, 0, 0),
            Color::rgb(200, 200, 200),
        );
        let top = canvas.pixel(2, 0)[0];
        let bottom = canvas.pixel(2, 19)[0];
        assert!(top < bottom, "top = {top}, bottom = {bottom}");
    }

    #[test]
    fn premultiplied_output_uses_bgra_byte_order() {
        let mut canvas = Canvas::new(2, 2);
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 2.0, 2.0),
            Color::rgba(255, 0, 0, 255),
        );
        let out = canvas.to_argb8888_premultiplied();
        // 纯红不透明：小端 Argb8888 的内存字节是 B,G,R,A = 0,0,255,255。
        assert_eq!(&out[..4], &[0, 0, 255, 255], "实际：{:?}", &out[..4]);

        let mut half = Canvas::new(2, 2);
        half.fill_rect(
            Rect::new(0.0, 0.0, 2.0, 2.0),
            Color::rgba(255, 255, 255, 128),
        );
        let out = half.to_argb8888_premultiplied();
        // 预乘：各通道减半，alpha 原样保留。
        assert_eq!(out[0], 128);
        assert_eq!(out[3], 128);
    }

    #[test]
    fn color_helpers_work() {
        assert_eq!(Color::hex("#ff0000"), Color::rgb(255, 0, 0));
        assert_eq!(Color::WHITE.with_alpha(0.5).a, 128);
        let mid = Color::BLACK.lerp(Color::WHITE, 0.5);
        assert_eq!(mid.r, 128);
    }

    #[test]
    fn fresh_canvas_has_no_damage() {
        let canvas = Canvas::new(8, 8);
        assert!(canvas.damage().is_none());
    }

    #[test]
    fn drawing_accumulates_damage() {
        let mut canvas = Canvas::new(64, 64);
        canvas.fill_rect(Rect::new(4.0, 4.0, 8.0, 8.0), Color::WHITE);
        let first = canvas.damage().expect("画过就应该有脏区");
        assert_eq!(first, Rect::new(4.0, 4.0, 8.0, 8.0));

        canvas.fill_rect(Rect::new(40.0, 40.0, 8.0, 8.0), Color::WHITE);
        let merged = canvas.damage().unwrap();
        assert_eq!(merged, Rect::new(4.0, 4.0, 44.0, 44.0), "脏区应并起来");
        assert_eq!(merged.area(), 44.0 * 44.0);
    }

    #[test]
    fn take_damage_clears_and_returns_rect() {
        let mut canvas = Canvas::new(32, 32);
        canvas.fill_circle(16.0, 16.0, 6.0, Color::WHITE);
        let taken = canvas.take_damage().expect("应有脏区");
        assert!(taken.w > 0.0 && taken.h > 0.0);
        assert!(canvas.damage().is_none(), "取走后应清空");
        assert!(canvas.take_damage().is_none());
    }

    #[test]
    fn clear_marks_whole_canvas() {
        let mut canvas = Canvas::new(16, 12);
        canvas.clear(Color::BLACK);
        assert_eq!(
            canvas.damage().unwrap(),
            Rect::new(0.0, 0.0, 16.0, 12.0)
        );
    }

    #[test]
    fn clipped_drawing_does_not_mark_outside_pixels() {
        let mut canvas = Canvas::new(32, 32);
        canvas.set_clip(Some(Rect::new(0.0, 0.0, 8.0, 8.0)));
        canvas.fill_rect(Rect::new(0.0, 0.0, 32.0, 32.0), Color::WHITE);
        assert_eq!(
            canvas.damage().unwrap(),
            Rect::new(0.0, 0.0, 8.0, 8.0),
            "脏区不应超出裁剪区"
        );
    }

    #[test]
    fn invisible_draws_produce_no_damage() {
        let mut canvas = Canvas::new(16, 16);
        canvas.fill_rect(Rect::new(2.0, 2.0, 4.0, 4.0), Color::TRANSPARENT);
        assert!(canvas.damage().is_none(), "全透明不应产生脏区");
        canvas.fill_rect(Rect::new(-50.0, -50.0, 4.0, 4.0), Color::WHITE);
        assert!(canvas.damage().is_none(), "画布外不应产生脏区");
    }

    #[test]
    fn manual_damage_is_snapped_to_pixels() {
        let mut canvas = Canvas::new(32, 32);
        canvas.add_damage(Rect::new(3.4, 3.6, 5.3, 5.2));
        assert_eq!(canvas.damage().unwrap(), Rect::new(3.0, 3.0, 6.0, 6.0));
        canvas.add_damage(Rect::new(100.0, 100.0, 4.0, 4.0));
        assert_eq!(
            canvas.damage().unwrap(),
            Rect::new(3.0, 3.0, 6.0, 6.0),
            "越界脏区应被丢弃"
        );
    }
}