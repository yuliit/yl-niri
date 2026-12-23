//! 软件光栅化画布。
//!
//! 不依赖 GPU 与 skia，直接往一块 `RGBA8888`（直通 alpha）缓冲里画。所有图元
//! 都用「有符号距离 + 覆盖率」做抗锯齿，因此输出是确定的，可以在单测里逐像素
//! 断言。上层组件每帧重画一张整屏缓冲，再交给 `yl-wayland` 上传到 `wl_shm`。

use crate::geom::{Insets, Radii, Rect};
use std::f32::consts::TAU;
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
        let mix =
            |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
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

/// `1/a` 的定点倒数表（24 位小数），把「除以结果 alpha」换成一次乘加。
///
/// 混合是每帧几十万次的路径，一次整数除法就是几十个周期；查表之后
/// 每个颜色通道只剩一次乘法和一次移位。
const RECIP: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 1;
    while i < 256 {
        table[i] = ((1u64 << 24) / i as u64) as u32;
        i += 1;
    }
    table
};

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

    /// 按新尺寸换掉像素缓冲，尽量复用已分配的内存。
    ///
    /// 窗口被反复平铺、动画逐帧改高度时，每次 configure 都会走到这里。若照
    /// `Canvas::new` 那样重新分配一整帧，旧块释放后 glibc 会抬高动态 mmap
    /// 阈值，后续同样大小的分配转走 brk 堆、再也不还给系统：十几个窗口各自
    /// 攒下十几 MB 堆碎片。这里对同一个 `Vec` 调 `resize`，容量够就零分配。
    ///
    /// 旧内容与新尺寸对不上，整块清零并标记全脏，交给调用方重画。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.data.resize((width as usize * height as usize) * 4, 0);
        self.data.fill(0);
        self.clip = None;
        self.opacity = 1.0;
        self.damage = Some(self.bounds());
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// 释放像素缓冲，只保留尺寸。
    ///
    /// 屏幕上已经显示着与这块画布等价的内容时（锁屏的抽屉层本身就盖满
    /// 屏幕，屏幕上那份和它一模一样），再常驻一份整屏缓冲纯属重复。释放
    /// 之后 `width`/`height` 仍然可用，要画之前先用 [`Canvas::ensure`]
    /// 把缓冲分配回来。代价是下次分配时整块清零，只发生一次。
    pub fn release(&mut self) {
        self.data = Vec::new();
        self.damage = None;
    }

    /// 像素缓冲是否还在（没被 [`Canvas::release`] 放掉）。
    pub fn is_allocated(&self) -> bool {
        self.data.len() == (self.width as usize * self.height as usize) * 4
    }

    /// 确保像素缓冲已分配：被释放过就重新分配并清空，标记整屏脏。
    pub fn ensure(&mut self) {
        if self.is_allocated() {
            return;
        }
        self.data
            .resize((self.width as usize * self.height as usize) * 4, 0);
        self.data.fill(0);
        self.damage = Some(self.bounds());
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

    /// 用底色铺满。底色同样受整块画布不透明度影响，入场淡入时底板与内容一起淡。
    ///
    /// 整块画布都算脏：底色一换（尤其是透明度变化），每个像素都会变。
    pub fn clear(&mut self, color: Color) {
        let alpha = (f32::from(color.a) * self.opacity)
            .round()
            .clamp(0.0, 255.0) as u8;
        let rgb = [color.r, color.g, color.b, alpha];
        for pixel in self.data.chunks_exact_mut(4) {
            pixel.copy_from_slice(&rgb);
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
        // 脏区先记「意图」再判裁剪：被裁掉的像素这一帧没落笔，但屏幕上
        // 它属于「过期区域」，下一帧必须重画。
        self.mark_pixel(x, y);
        let cx = x as f32 + 0.5;
        let cy = y as f32 + 0.5;
        if let Some(clip) = self.clip {
            if !clip.contains(cx, cy) {
                return;
            }
        }
        let src = self.source_alpha(color.a, coverage);
        if src == 0 {
            return;
        }
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        self.blend_at(offset, color.r, color.g, color.b, src);
    }

    /// 把 `color.a` 与覆盖率、整块不透明度折算成 0..=255 的源透明度。
    #[inline]
    fn source_alpha(&self, alpha: u8, coverage: f32) -> u32 {
        let value = f32::from(alpha) * coverage.clamp(0.0, 1.0) * self.opacity;
        value.round().clamp(0.0, 255.0) as u32
    }

    /// 整数混合核心：把源色按 `src`（0..=255）叠到 `offset` 处的像素。
    ///
    /// 全程整数运算：`dst*(1-src)` 的除数 255 是常量，编译器会折成乘移；
    /// 「除以结果 alpha」换成查一次倒数表，因此每个通道只有一次乘法。
    /// 这条路径每帧要跑几十万次，浮点除法和 `round()` 在这里贵得离谱。
    #[inline]
    fn blend_at(&mut self, offset: usize, r: u8, g: u8, b: u8, src: u32) {
        let dst_a = self.data[offset + 3] as u32;
        if src >= 255 {
            // 源不透明：直接落色，底下是什么都不用管。
            self.data[offset] = r;
            self.data[offset + 1] = g;
            self.data[offset + 2] = b;
            self.data[offset + 3] = 255;
            return;
        }
        if dst_a == 0 {
            // 底下全透明：落色即可，alpha 就是源透明度。
            self.data[offset] = r;
            self.data[offset + 1] = g;
            self.data[offset + 2] = b;
            self.data[offset + 3] = src as u8;
            return;
        }
        let rest = (dst_a * (255 - src) + 127) / 255;
        let out_a = src + rest;
        let inv = RECIP[out_a as usize];
        let mix = |channel: u8, dst: u8| -> u8 {
            let num = channel as u32 * src + dst as u32 * rest;
            let value = (u64::from(num) * u64::from(inv) + (1 << 23)) >> 24;
            if value > 255 {
                255
            } else {
                value as u8
            }
        };
        let dst_r = self.data[offset];
        let dst_g = self.data[offset + 1];
        let dst_b = self.data[offset + 2];
        self.data[offset] = mix(r, dst_r);
        self.data[offset + 1] = mix(g, dst_g);
        self.data[offset + 2] = mix(b, dst_b);
        self.data[offset + 3] = out_a as u8;
    }

    /// 内层单像素混合：调用方已保证像素在画布与裁剪区内，且脏区已整块标记。
    ///
    /// 结果与 [`Canvas::blend_pixel`] 完全一致，只是省掉了每像素的边界判断、
    /// 裁剪判断和脏区并集。所有「先 `pixel_bounds` 再逐像素」的图元都走这里：
    /// 一条几百像素宽的圆环不会再为每个像素做三次分支和一次矩形并集。
    #[inline]
    fn paint_px(&mut self, x: i32, y: i32, color: Color, coverage: f32) {
        let src = self.source_alpha(color.a, coverage);
        if src == 0 {
            return;
        }
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        self.blend_at(offset, color.r, color.g, color.b, src);
    }

    /// 整行满覆盖填充：源透明度只算一次，行内偏移递增。
    ///
    /// 圆环内圈、直角矩形内部、渐变主体这些「覆盖率恒为 1」的区域用它，
    /// 省掉每像素一次覆盖率折算。
    #[inline]
    fn fill_span(&mut self, y: i32, x0: i32, x1: i32, color: Color, src: u32) {
        if src == 0 {
            return;
        }
        let mut offset = (y as usize * self.width as usize + x0 as usize) * 4;
        for _ in x0..x1 {
            self.blend_at(offset, color.r, color.g, color.b, src);
            offset += 4;
        }
    }

    /// 逐像素自定义着色：回调返回 `Some((颜色, 覆盖率))` 才落笔。
    ///
    /// 脏区按整块矩形一次性标记，内层混合走快速路径。外部组件需要「按自己
    /// 的规则取样」（贴图、圆形裁切、自定义图案）时用这个，不必退回逐像素
    /// 调 [`Canvas::blend_pixel`]。
    pub fn paint_rect<F>(&mut self, rect: Rect, mut shade: F)
    where
        F: FnMut(i32, i32) -> Option<(Color, f32)>,
    {
        // 脏区先记「意图」：即使裁剪区把像素挡在外面，这块区域在屏幕上
        // 也已经过期，下一帧必须补画。
        self.add_damage(rect);
        let (x0, y0, x1, y1) = self.pixel_bounds(rect);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for y in y0..y1 {
            for x in x0..x1 {
                if let Some((color, coverage)) = shade(x, y) {
                    if coverage > 0.0 {
                        self.paint_px(x, y, color, coverage);
                    }
                }
            }
        }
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

    /// 把一张 RGBA 位图按目标矩形最近邻缩放画上去。
    ///
    /// 系统托盘给的是应用自报的像素图，尺寸从 16×16 到 64×64 都有，而状态栏
    /// 只用一格图标大小的位置。图标本身是线性图形，缩放时做双线性插值既不会
    /// 更清楚、还要逐像素算权重，最近邻足够，也省得在光栅化里加采样表。
    pub fn draw_rgba(
        &mut self,
        rect: Rect,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        if width == 0 || height == 0 || rgba.len() < 4 {
            return;
        }
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        self.add_damage(rect);
        let (x0, y0, x1, y1) = self.pixel_bounds(rect);
        let (span_x, span_y) = (x1 - x0, y1 - y0);
        if span_x <= 0 || span_y <= 0 {
            return;
        }
        for y in y0..y1 {
            let src_y =
                ((y - y0) as u32 * height / span_y as u32).min(height - 1);
            for x in x0..x1 {
                let src_x =
                    ((x - x0) as u32 * width / span_x as u32).min(width - 1);
                let at = ((src_y * width + src_x) * 4) as usize;
                if at + 3 >= rgba.len() {
                    continue;
                }
                let color = Color::rgba(
                    rgba[at],
                    rgba[at + 1],
                    rgba[at + 2],
                    rgba[at + 3],
                );
                self.blend_pixel(x, y, color, 1.0);
            }
        }
    }

    /// 填充矩形（边缘带抗锯齿）。
    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.fill_rounded_rect(rect, [0.0; 4], color);
    }

    /// 填充四角半径可不同的圆角矩形。
    pub fn fill_rounded_rect(
        &mut self,
        rect: Rect,
        radii: Radii,
        color: Color,
    ) {
        if rect.w <= 0.0 || rect.h <= 0.0 || color.a == 0 {
            return;
        }
        self.fill_rounded_rows(rect, radii, |_| color);
    }

    /// 圆角矩形的逐行填充内核：`color_of_row` 按行中心 `y` 给出该行颜色。
    ///
    /// 圆角矩形是凸形：一行与它的交集就是一段连续区间，内部整段覆盖率
    /// 恒为 1，只有贴边的两小段需要抗锯齿。每行只算两次圆弧收进量，
    /// 不再为每个像素跑一次距离场（含开方）——大块表面底板因此从
    /// 「每像素一次 SDF」降到「每行两次」。实心填充与纵向渐变共用这段内核，
    /// 闭包由单态化内联，逐行多出的取色开销在逐像素混合面前可以忽略。
    fn fill_rounded_rows<F>(
        &mut self,
        rect: Rect,
        radii: Radii,
        mut color_of_row: F,
    ) where
        F: FnMut(f32) -> Color,
    {
        self.add_damage(rect);
        let (x0, y0, x1, y1) = self.pixel_bounds(rect);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            // 行心的纵向覆盖率：贴住上下边缘的那一行只盖住半格，必须按半透明
            // 落笔。少了这一步，13px 高的胶囊顶上就会多出一条实心横线。
            let cover_v = (0.5 + py - rect.y)
                .min(0.5 + rect.bottom() - py)
                .clamp(0.0, 1.0);
            if cover_v <= 0.0 {
                continue;
            }
            let color = color_of_row(py);
            let src = self.source_alpha(color.a, cover_v);
            let (lx, rx) = row_span(rect, radii, py);
            let (in_x0, in_x1) = inner_span(lx, rx);
            let mid0 = in_x0.max(x0);
            let mid1 = in_x1.min(x1);
            if mid1 > mid0 {
                self.fill_span(y, mid0, mid1, color, src);
            }
            for x in x0..mid0 {
                let coverage = span_coverage(x as f32 + 0.5, lx, rx) * cover_v;
                if coverage > 0.0 {
                    self.paint_px(x, y, color, coverage);
                }
            }
            for x in mid1..x1 {
                let coverage = span_coverage(x as f32 + 0.5, lx, rx) * cover_v;
                if coverage > 0.0 {
                    self.paint_px(x, y, color, coverage);
                }
            }
        }
    }

    /// 填充圆角矩形，颜色自上而下从 `top` 线性过渡到 `bottom`。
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
        let (y, h) = (rect.y, rect.h);
        self.fill_rounded_rows(rect, radii, |py| {
            top.lerp(bottom, ((py - y) / h).clamp(0.0, 1.0))
        });
    }

    /// 圆角矩形描边，`width` 为线宽。
    pub fn stroke_rounded_rect(
        &mut self,
        rect: Rect,
        radii: Radii,
        width: f32,
        color: Color,
    ) {
        if rect.w <= 0.0 || rect.h <= 0.0 || width <= 0.0 {
            return;
        }
        let half = width * 0.5;
        let outline = rect.shrink(-width);
        self.add_damage(outline);
        let (x0, y0, x1, y1) = self.pixel_bounds(outline);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        // 描边只贴着边界一圈：真正可能被画到的像素是「左边缘附近 + 右边缘
        // 附近」，只有上下两条横边所在的那几行需要整行扫。远离开边界的地方
        // 覆盖率恒为 0，直接跳过——大面积卡片的 1px 描边因此不再按面积付费。
        let margin = width.ceil() as i32 + 2;
        let cap_top = rect.y + width + 1.0;
        let cap_bottom = rect.bottom() - width - 1.0;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let (lx, rx) = row_span(rect, radii, py);
            if rx <= lx {
                continue;
            }
            let left = lx.ceil() as i32;
            let right = rx.floor() as i32;
            let lo = (left - margin).max(x0);
            let hi = (right + margin).min(x1);
            let bands: [(i32, i32); 2] = if py <= cap_top || py >= cap_bottom {
                [(lo, hi), (lo, lo)]
            } else {
                [
                    (lo, (left + margin).min(hi)),
                    ((right - margin).max(lo), hi),
                ]
            };
            for (from, to) in bands {
                for x in from..to {
                    let d =
                        rounded_rect_distance(x as f32 + 0.5, py, rect, radii);
                    let coverage = band_coverage(d + half, half);
                    if coverage > 0.0 {
                        self.paint_px(x, y, color, coverage);
                    }
                }
            }
        }
    }

    /// 实心圆。
    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: Color) {
        self.fill_ring(cx, cy, radius, radius, color);
    }

    /// 圆环，`inner` 到 `outer` 之间的带状区域。
    pub fn fill_ring(
        &mut self,
        cx: f32,
        cy: f32,
        inner: f32,
        outer: f32,
        color: Color,
    ) {
        if outer <= 0.0 || color.a == 0 {
            return;
        }
        let box_rect =
            Rect::new(cx - outer, cy - outer, outer * 2.0, outer * 2.0);
        self.add_damage(box_rect);
        let (x0, y0, x1, y1) = self.pixel_bounds(box_rect);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        // 每行只走圆环真正压到的那一段：外缘以外 0.5px 的抗锯齿余量，
        // 内缘以内整段跳过。一圈细环因此是「每行几个像素」，而不是
        // 「每行整个外接方框的宽度」——唱片上的几道沟槽就是靠这一步
        // 从几十万次迭代降到几千次。
        let outer_edge = outer + 0.5;
        let hole = inner + 1.0 < outer;
        let src = self.source_alpha(color.a, 1.0);
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - cy;
            let outer_sq = outer_edge * outer_edge - dy * dy;
            if outer_sq <= 0.0 {
                continue;
            }
            let span = outer_sq.sqrt();
            let lo = ((cx - span).floor() as i32 - 1).max(x0);
            let hi = ((cx + span).ceil() as i32 + 1).min(x1);
            if hi <= lo {
                continue;
            }
            if !hole {
                // 实心圆：离圆心至少 0.5px 的像素覆盖率恒为 1，整段直接
                // 走 `fill_span`，只有最外一圈要算距离。
                let solid = if outer > 0.5 {
                    let rest = (outer - 0.5) * (outer - 0.5) - dy * dy;
                    if rest > 0.0 {
                        rest.sqrt()
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                let sa = ((cx - solid - 0.5).ceil() as i32).max(lo);
                let sb = ((cx + solid - 0.5).floor() as i32 + 1).min(hi);
                for x in lo..sa {
                    let dx = x as f32 + 0.5 - cx;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let coverage = 0.5 - (dist - outer);
                    if coverage > 0.0 {
                        self.paint_px(x, y, color, coverage.min(1.0));
                    }
                }
                if sb > sa {
                    self.fill_span(y, sa, sb, color, src);
                }
                for x in sb..hi {
                    let dx = x as f32 + 0.5 - cx;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let coverage = 0.5 - (dist - outer);
                    if coverage > 0.0 {
                        self.paint_px(x, y, color, coverage.min(1.0));
                    }
                }
                continue;
            }
            let mut runs = [(lo, hi), (lo, lo)];
            if inner > 0.0 {
                let inner_sq = (inner + 0.5) * (inner + 0.5) - dy * dy;
                if inner_sq > 0.0 {
                    let cut = inner_sq.sqrt();
                    let a = ((cx - cut - 0.5).ceil() as i32).min(hi).max(lo);
                    let b = ((cx + cut - 0.5).ceil() as i32).max(lo).min(hi);
                    runs = [(lo, a), (b, hi)];
                }
            }
            for (run_lo, run_hi) in runs {
                for x in run_lo..run_hi {
                    let dx = x as f32 + 0.5 - cx;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let coverage =
                        (0.5 - (dist - outer)).min(dist - inner + 0.5);
                    if coverage > 0.0 {
                        self.paint_px(x, y, color, coverage.min(1.0));
                    }
                }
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
    pub fn soft_shadow(
        &mut self,
        rect: Rect,
        radii: Radii,
        blur: f32,
        offset_y: f32,
        color: Color,
    ) {
        if blur <= 0.0 || color.a == 0 || rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let shadow = Rect::new(rect.x, rect.y + offset_y, rect.w, rect.h);
        let bounds = shadow.expand(blur + 1.0);
        self.add_damage(bounds);
        let (x0, y0, x1, y1) = self.pixel_bounds(bounds);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        // 全圆角正方形（唱片、圆形徽标）的距离场就是「到圆心的距离」，
        // 每行只有内外两小段在投影带里，不必把整个方框逐像素算一遍。
        let radius = rect.w.min(rect.h) * 0.5;
        let circle = rect.w == rect.h
            && radii.iter().all(|item| (*item - radius).abs() < 0.01);
        if circle {
            let ccx = shadow.center_x();
            let ccy = shadow.center_y();
            let outer = radius + blur;
            for y in y0..y1 {
                let dy = y as f32 + 0.5 - ccy;
                let outer_sq = outer * outer - dy * dy;
                if outer_sq <= 0.0 {
                    continue;
                }
                let span = outer_sq.sqrt();
                let lo = ((ccx - span).floor() as i32 - 1).max(x0);
                let hi = ((ccx + span).ceil() as i32 + 1).min(x1);
                if hi <= lo {
                    continue;
                }
                let inner_sq = radius * radius - dy * dy;
                let mut runs = [(lo, hi), (lo, lo)];
                if inner_sq > 0.0 {
                    let cut = inner_sq.sqrt();
                    let a = ((ccx - cut - 0.5).floor() as i32).min(hi).max(lo);
                    let b = ((ccx + cut - 0.5).ceil() as i32).max(lo).min(hi);
                    runs = [(lo, a), (b, hi)];
                }
                for (run_lo, run_hi) in runs {
                    for x in run_lo..run_hi {
                        let dx = x as f32 + 0.5 - ccx;
                        let d = (dx * dx + dy * dy).sqrt() - radius;
                        if d <= 0.0 {
                            continue;
                        }
                        let t = (d / blur).clamp(0.0, 1.0);
                        self.paint_px(x, y, color, (1.0 - t) * (1.0 - t));
                    }
                }
            }
            return;
        }
        // 投影只落在形状外面的一圈：形状内部覆盖率为 0，远离边界的地方
        // 也已经衰减到 0。因此每行只需要扫「左边界外的一小段 + 右边界外的
        // 一小段」；只有上下两条横边（含圆角弧顶）所在的行才整行扫。
        // 卡片投影因此从「按面积逐像素开方」降到「按周长」。
        let max_radius = radii
            .iter()
            .fold(0.0f32, |acc, radius| acc.max(*radius))
            .min(rect.w.min(rect.h) * 0.5);
        let cap = blur + max_radius + 1.0;
        let margin = blur.ceil() as i32 + 2;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let (lx, rx) = row_span(shadow, radii, py);
            let bands: [(i32, i32); 2] =
                if py < shadow.y + cap || py > shadow.bottom() - cap {
                    [(x0, x1), (x0, x0)]
                } else {
                    let lo = (lx.floor() as i32 - margin).max(x0);
                    let left_end = (lx.ceil() as i32 + 1).min(x1);
                    let right_start = (rx.floor() as i32 - 1).max(x0);
                    let hi = (rx.ceil() as i32 + margin).min(x1);
                    [(lo, left_end), (right_start, hi)]
                };
            for (from, to) in bands {
                for x in from..to {
                    let d = rounded_rect_distance(
                        x as f32 + 0.5,
                        py,
                        shadow,
                        radii,
                    );
                    let coverage = if d <= 0.0 {
                        0.0
                    } else {
                        let t = (d / blur).clamp(0.0, 1.0);
                        (1.0 - t) * (1.0 - t)
                    };
                    self.paint_px(x, y, color, coverage);
                }
            }
        }
    }

    /// 圆弧（圆环的一段），角度以「屏幕坐标、顺时针、0° 指向 +x」计。
    #[allow(clippy::too_many_arguments)]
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
        let box_rect =
            Rect::new(cx - outer, cy - outer, outer * 2.0, outer * 2.0);
        self.add_damage(box_rect);
        // 逐像素只扫扇形自己的包围盒：频谱条这种几度的细弧如果按整个
        // 外接圆走，每根都要把圆的面积过一遍，几十根下来就是几十毫秒。
        let sector = arc_sector_bounds(
            cx,
            cy,
            (radius - half - 1.0).max(0.0),
            outer + 1.0,
            start_deg.rem_euclid(360.0),
            sweep_deg.abs().min(360.0),
        );
        let (x0, y0, x1, y1) = self.pixel_bounds(sector);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        // 只在「半径带」内逐像素判断角度：整圆弧退化成每行两小段，
        // 细弧不再按外接方框的面积付费。
        let start = start_deg.rem_euclid(360.0).to_radians();
        let sweep = sweep_deg.abs().min(360.0).to_radians();
        let band_in = radius - half - 0.5;
        let outer_edge = outer + 0.5;
        // 软边只有 0.75°，用正弦近似角度即可，不必为每个像素做除法换算。
        let soft = 0.75f32.to_radians();
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - cy;
            let outer_sq = outer_edge * outer_edge - dy * dy;
            if outer_sq <= 0.0 {
                continue;
            }
            let span = outer_sq.sqrt();
            let lo = ((cx - span).floor() as i32 - 1).max(x0);
            let hi = ((cx + span).ceil() as i32 + 1).min(x1);
            if hi <= lo {
                continue;
            }
            let mut runs = [(lo, hi), (lo, lo)];
            if band_in > 0.0 {
                let inner_sq = band_in * band_in - dy * dy;
                if inner_sq > 0.0 {
                    let cut = inner_sq.sqrt();
                    let a = ((cx - cut - 0.5).floor() as i32).min(hi).max(lo);
                    let b = ((cx + cut - 0.5).ceil() as i32).max(lo).min(hi);
                    runs = [(lo, a), (b, hi)];
                }
            }
            for (run_lo, run_hi) in runs {
                for x in run_lo..run_hi {
                    let dx = x as f32 + 0.5 - cx;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let radial = band_coverage(dist - radius, half);
                    if radial <= 0.0 {
                        continue;
                    }
                    let offset = (arc_angle(dx, dy) - start).rem_euclid(TAU);
                    let inside = if sweep >= TAU {
                        1.0
                    } else {
                        (sweep - offset).min(offset).min(soft) / soft
                    };
                    self.paint_px(x, y, color, radial * inside.clamp(0.0, 1.0));
                }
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
        let (x0, y0, x1, y1) = self.pixel_bounds(Rect::new(
            min_x,
            min_y,
            max_x - min_x,
            max_y - min_y,
        ));
        for y in y0..y1 {
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let dist = segment_distance(px, py, from, to);
                self.blend_pixel(
                    x,
                    y,
                    color,
                    (0.5 - (dist - half)).clamp(0.0, 1.0),
                );
            }
        }
    }

    /// 水平线。
    pub fn hline(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        thickness: f32,
        color: Color,
    ) {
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
        let full = Rect::new(
            dx as f32,
            dy as f32,
            layer.width as f32,
            layer.height as f32,
        );
        self.add_damage(full);
        let clip = self.clip();
        let dst = full.intersect(clip);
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
                self.blend_pixel(
                    x,
                    y,
                    Color::rgba(src[0], src[1], src[2], src[3]),
                    1.0,
                );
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
        let mut out = Vec::new();
        self.to_argb8888_premultiplied_into(&mut out);
        out
    }

    /// 把预乘 ARGB8888 写进外部缓冲（会先清空），省掉每帧一次分配。
    ///
    /// 窗口每帧都要提交一次像素，复用同一块 `Vec` 可以让这 6MB 的内存
    /// 一直待在原地，不必每帧重新分配再释放。
    pub fn to_argb8888_premultiplied_into(&self, out: &mut Vec<u8>) {
        let len = self.data.len();
        if out.len() != len {
            out.resize(len, 0);
        }
        for (dst, src) in out.chunks_exact_mut(4).zip(self.data.chunks_exact(4))
        {
            let a = src[3] as u32;
            if a == 255 {
                dst.copy_from_slice(&[src[2], src[1], src[0], src[3]]);
                continue;
            }
            // 预乘：c * a / 255，整数除法在常量除数下由编译器折成乘移。
            let mul = |c: u8| ((c as u32 * a + 127) / 255) as u8;
            dst[0] = mul(src[2]);
            dst[1] = mul(src[1]);
            dst[2] = mul(src[0]);
            dst[3] = src[3];
        }
    }

    /// 只把 `rect` 覆盖的区域转成预乘 ARGB8888 写进 `dst`。
    ///
    /// `dst` 是共享内存里那一格的整帧映射，`stride` 是它的行距（正常就是
    /// `宽×4`）。写进去的是共享页，合成器立刻能看见，不需要再搬一次。
    ///
    /// 锁屏静止时每帧只有一张卡片在变，整屏转换（300 万像素逐像素换序 +
    /// 预乘）纯属白烧 CPU。这里按行只处理脏区，其余字节保持上一次写入的内容。
    pub fn to_argb8888_premultiplied_rows_into(
        &self,
        dst: &mut [u8],
        stride: usize,
        rect: Rect,
    ) {
        let area = rect.intersect(self.bounds());
        if area.w <= 0.0 || area.h <= 0.0 || stride < 4 {
            return;
        }
        let width = self.width as usize;
        let cols = (stride / 4).min(width);
        let x0 = (area.x.floor().max(0.0) as usize).min(cols);
        let y0 = area.y.floor().max(0.0) as usize;
        let x1 = (area.right().ceil().max(0.0) as usize).min(cols);
        let y1 =
            (area.bottom().ceil().max(0.0) as usize).min(self.height as usize);
        // 映射比声明的尺寸短时按行截断，宁可少画也不要越界写。
        let rows = dst.len() / stride;
        let y1 = y1.min(rows);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for y in y0..y1 {
            let src_row = y * width * 4;
            let dst_row = y * stride;
            for x in x0..x1 {
                let o = src_row + x * 4;
                let a = self.data[o + 3] as u32;
                let dst = &mut dst[dst_row + x * 4..dst_row + x * 4 + 4];
                if a == 255 {
                    dst[0] = self.data[o + 2];
                    dst[1] = self.data[o + 1];
                    dst[2] = self.data[o];
                    dst[3] = 255;
                    continue;
                }
                let mul = |c: u8| ((c as u32 * a + 127) / 255) as u8;
                dst[0] = mul(self.data[o + 2]);
                dst[1] = mul(self.data[o + 1]);
                dst[2] = mul(self.data[o]);
                dst[3] = self.data[o + 3];
            }
        }
    }

    /// 垂直缩放贴图：源与目标的水平范围必须 1:1（整行一一对应）。
    ///
    /// 翻页动画里卡片只沿垂直方向压缩，水平像素完全对齐。用通用逐像素
    /// 闭包采样，4K 屏上每帧要跑几十万次浮点插值；这里按行做双线性，
    /// 一次处理一整行，速度快一个数量级。
    ///
    /// 源必须是「不透明」的整块画面（翻页切片里已经烘好了卡片底），
    /// 所以直接覆盖写，不做 alpha 混合；`shade` 只压 RGB，alpha 保持。
    pub fn scaled_rows_from(
        &mut self,
        source: &Canvas,
        src: Rect,
        dst: Rect,
        shade: f32,
    ) {
        let dst = dst.to_pixels(self.bounds());
        let src = src.to_pixels(source.bounds());
        if dst.w <= 0.0 || dst.h <= 0.0 || src.w <= 0.0 || src.h <= 0.0 {
            return;
        }
        if (src.w - dst.w).abs() > 0.5 || source.width == 0 {
            return;
        }
        let dst_stride = self.width as usize * 4;
        let src_stride = source.width as usize * 4;
        // 源与目标的列起点是两回事：源通常是切片里的 0 号列，目标才是卡片
        // 在屏幕上的横坐标，混用会读到画布外面。
        let sx = src.x as usize;
        let dx = dst.x as usize;
        let w = dst.w as usize;
        let y0 = dst.y as usize;
        let h = dst.h as usize;
        let last = source.height as usize - 1;
        let shade = shade.clamp(0.0, 1.0);
        for row in 0..h {
            let v = src.y + (row as f32 + 0.5) / dst.h * src.h;
            let v0 = (v.floor() as usize).min(last);
            let v1 = (v0 + 1).min(last);
            let t = v - v.floor();
            let base0 = v0 * src_stride + sx * 4;
            let base1 = v1 * src_stride + sx * 4;
            let out = (y0 + row) * dst_stride + dx * 4;
            for col in 0..w * 4 {
                let a = source.data[base0 + col] as f32;
                let b = source.data[base1 + col] as f32;
                let mixed = a + (b - a) * t;
                let value = if col % 4 == 3 { mixed } else { mixed * shade };
                self.data[out + col] = value.round().clamp(0.0, 255.0) as u8;
            }
        }
        self.add_damage(dst);
    }

    pub fn scaled_rect_from(
        &mut self,
        source: &Canvas,
        src: Rect,
        dst: Rect,
        shade: f32,
    ) {
        let dst = dst.to_pixels(self.bounds());
        let src = src.to_pixels(source.bounds());
        if dst.w <= 0.0 || dst.h <= 0.0 || src.w <= 0.0 || src.h <= 0.0 {
            return;
        }
        let (dx, dy) = (dst.x as usize, dst.y as usize);
        let (dw, dh) = (dst.w as usize, dst.h as usize);
        let (sx, sy) = (src.x as usize, src.y as usize);
        let (sw, sh) = (src.w as usize, src.h as usize);
        let dst_stride = self.width as usize * 4;
        let src_stride = source.width as usize * 4;
        let last_x = (sx + sw - 1).min(source.width as usize - 1);
        let last_y = (sy + sh - 1).min(source.height as usize - 1);
        let shade = (shade.clamp(0.0, 1.0) * 256.0).round() as u32;
        let mut taps = Vec::with_capacity(dw);
        for col in 0..dw {
            let u =
                sx as f32 + (col as f32 + 0.5) * sw as f32 / dw as f32 - 0.5;
            let u = u.clamp(sx as f32, last_x as f32);
            let u0 = u.floor() as usize;
            let w1 = ((u - u0 as f32) * 256.0).round() as u32;
            taps.push((u0 * 4, (u0 + 1).min(last_x) * 4, 256 - w1, w1));
        }
        for row in 0..dh {
            let v =
                sy as f32 + (row as f32 + 0.5) * sh as f32 / dh as f32 - 0.5;
            let v = v.clamp(sy as f32, last_y as f32);
            let v0 = v.floor() as usize;
            let wb = ((v - v0 as f32) * 256.0).round() as u32;
            let wa = 256 - wb;
            let base0 = v0 * src_stride;
            let base1 = (v0 + 1).min(last_y) * src_stride;
            let out = (dy + row) * dst_stride + dx * 4;
            for (col, &(u0, u1, wu0, wu1)) in taps.iter().enumerate() {
                let at = out + col * 4;
                for c in 0..4 {
                    let p00 = source.data[base0 + u0 + c] as u32;
                    let p10 = source.data[base0 + u1 + c] as u32;
                    let p01 = source.data[base1 + u0 + c] as u32;
                    let p11 = source.data[base1 + u1 + c] as u32;
                    let top = p00 * wu0 + p10 * wu1;
                    let bottom = p01 * wu0 + p11 * wu1;
                    let mixed = (top * wa + bottom * wb + 32768) >> 16;
                    let value = if c == 3 {
                        mixed
                    } else {
                        (mixed * shade + 128) >> 8
                    };
                    self.data[at + c] = value.min(255) as u8;
                }
            }
        }
        let area = Rect::new(dx as f32, dy as f32, dw as f32, dh as f32);
        self.add_damage(area);
    }

    /// 用另一块同尺寸画布整块覆盖本画布（替换，不是叠加）。
    ///
    /// 用于「预烘好的背景」：整窗表面这类尺寸不变、内容也不变的底图
    /// 每帧只需一次整块拷贝，不必重新逐像素重画。
    ///
    /// 必须是替换：每帧都往同一块画布上重画，若按 alpha 叠加，底图就会
    /// 一帧比一帧更厚，入场淡入期间肉眼可见地越变越深。整块画布的不透明度
    /// 直接乘在源像素上，淡入淡出的正是这块底图本身。
    pub fn copy_from(&mut self, source: &Canvas) {
        if source.width != self.width || source.height != self.height {
            return;
        }
        let (x0, y0, x1, y1) = self.pixel_bounds(self.bounds());
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let opacity = self.opacity;
        // 四个通道一起按不透明度缩放：整块底图连同它的透明度一起淡入。
        let scale = |channel: u8| {
            (f32::from(channel) * opacity).round().clamp(0.0, 255.0) as u8
        };
        for y in y0..y1 {
            let start = (y as usize * self.width as usize + x0 as usize) * 4;
            let end = start + (x1 - x0) as usize * 4;
            let dst = &mut self.data[start..end];
            let src = &source.data[start..end];
            if opacity >= 1.0 {
                dst.copy_from_slice(src);
                continue;
            }
            for (out, px) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                out.copy_from_slice(&[
                    scale(px[0]),
                    scale(px[1]),
                    scale(px[2]),
                    scale(px[3]),
                ]);
            }
        }
        let area =
            Rect::new(x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32);
        self.add_damage(area);
    }

    /// 把另一块画布的一块区域整块拷回本画布（替换，不是叠加）。
    ///
    /// `src` 以整数像素给出要拷的左上角，`dst` 是落点矩形（宽高即拷贝范围，
    /// 坐标必须是整数，避免逐像素重采样）。整行 `copy_from_slice` 比逐像素
    /// 混合快一个数量级：翻页每帧都要把卡片区域恢复成预烘的背景，靠的就是
    /// 这条路径把开销压到「一次行拷贝」的量级。
    pub fn copy_rect_from(&mut self, source: &Canvas, src: Rect, dst: Rect) {
        let (x0, y0, x1, y1) = self.pixel_bounds(dst);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let sx = src.x.round() as i32;
        let sy = src.y.round() as i32;
        let count = x1 - x0;
        let width = source.width as i32;
        let height = source.height as i32;
        if sx < 0 || sy < 0 || sx + count > width || sy + (y1 - y0) > height {
            return;
        }
        let bytes = count as usize * 4;
        for y in y0..y1 {
            let row = sy + (y - y0);
            let from = (row as usize * source.width as usize + sx as usize) * 4;
            let to = (y as usize * self.width as usize + x0 as usize) * 4;
            self.data[to..to + bytes]
                .copy_from_slice(&source.data[from..from + bytes]);
        }
        let area =
            Rect::new(x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32);
        self.add_damage(area);
    }

    /// 把另一块同尺寸画布整块平移后拷回本画布（替换，不重采样）。
    ///
    /// 抽屉动画就是「整块内容沿一条轴滑动」：平移量取整像素后只做行拷贝，
    /// 既不会像双线性采样那样把文字糊掉，也比逐像素混合快一个量级。
    /// 移出画布的部分自然被裁掉——这正是抽屉「从边缘滑进来」的观感来源，
    /// 因此这里不需要另设裁剪区。
    pub fn copy_shifted_from(&mut self, source: &Canvas, dx: f32, dy: f32) {
        if source.width != self.width || source.height != self.height {
            return;
        }
        let dx = dx.round();
        let dy = dy.round();
        let frame = Rect::new(0.0, 0.0, self.width as f32, self.height as f32);
        let visible =
            Rect::new(dx, dy, source.width as f32, source.height as f32)
                .intersect(frame);
        if visible.w <= 0.0 || visible.h <= 0.0 {
            return;
        }
        let src =
            Rect::new(visible.x - dx, visible.y - dy, visible.w, visible.h);
        self.copy_rect_from(source, src, visible);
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

/// 一行的像素指纹：把行内像素按「偶数位 / 奇数位」两组 64 位字分别累加。
///
/// 两组累加互相独立，编译器能把它们并成向量归约，比逐字节比对快得多；相邻
/// 像素互换会让两组同时错开，比单一求和更难撞车。代价是每行 16 字节，1285
/// 行也不过 20 KB，换来的是不必常驻一份整帧快照（每窗口 6 MB）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct RowSig {
    even: u64,
    odd: u64,
}

fn row_signature(row: &[u8]) -> RowSig {
    let mut sig = RowSig::default();
    let mut chunks = row.chunks_exact(8);
    for (i, chunk) in chunks.by_ref().enumerate() {
        let word = u64::from_le_bytes(chunk.try_into().unwrap_or([0; 8]));
        match i % 2 {
            0 => sig.even = sig.even.wrapping_add(word),
            _ => sig.odd = sig.odd.wrapping_add(word),
        }
    }
    let rest = chunks.remainder();
    if !rest.is_empty() {
        let mut tail = 0u64;
        for (i, byte) in rest.iter().enumerate() {
            tail |= (*byte as u64) << (i * 8);
        }
        sig.odd = sig.odd.wrapping_add(tail);
    }
    sig
}

/// 逐帧增量上传。
///
/// 组件每帧都把整块画布重画一遍，真正变化的往往只有一小块（时钟跳字、悬停
/// 高亮、进度条走一格）。这里长期持有每行一个指纹：先按指纹找出这一帧变了
/// 的行，只把这几行转成预乘 ARGB8888，直接写进共享内存那一格的映射里，其余
/// 字节沿用上一帧。于是整屏逐像素换序与预乘只剩脏区那几行，共享内存那边也
/// 只写脏区覆盖的行。
///
/// 与「先转成整帧镜像再交给共享内存」相比，这里不常驻任何整帧缓冲：每窗口
/// 省下一份 `宽×高×4`（1256×1285 就是 6.45 MB），也省掉每帧一次 `lseek`
/// 加 `write` 的搬运。
///
/// 脏区精确到整行而不是整像素：宽窗口里一行只动一两个像素时多写几行，
/// 比常驻一份整帧快照划算得多。
#[derive(Default)]
pub struct FrameUpload {
    rows: Vec<RowSig>,
    size: (u32, u32),
}

impl FrameUpload {
    pub fn new() -> Self {
        Self::default()
    }

    /// 找出这一帧变了的行，返回需要提交的区域；`None` 表示这一帧与上一帧
    /// 完全一致，调用方可以直接跳过提交。
    ///
    /// 尺寸变了（首次提交或表面重建）时整帧都算脏：画布的旧内容与这一帧
    /// 没有任何可比性。
    pub fn dirty(&mut self, canvas: &Canvas) -> Option<Rect> {
        let width = canvas.width();
        let height = canvas.height();
        let data = canvas.data();
        let stride = width as usize * 4;
        if stride == 0 || data.len() < stride * height as usize {
            return None;
        }
        let size = (width, height);
        if self.size != size {
            self.size = size;
            self.rehash(data, stride);
            return Some(Rect::new(0.0, 0.0, width as f32, height as f32));
        }
        let (first, last) = self.dirty_rows(data, stride)?;
        Some(Rect::new(
            0.0,
            first as f32,
            width as f32,
            (last - first + 1) as f32,
        ))
    }

    /// 把 `area` 覆盖的行（`full` 为真时整帧）转成预乘 ARGB8888 写进 `dst`。
    ///
    /// `dst` 是共享内存里那一格的整帧映射，`stride` 是它的行距。`full` 由
    /// 共享内存那一侧给出：新建的槽或刚换过尺寸时，另一格还是空的，整帧都
    /// 得重画，否则脏区之外会透出桌面。
    pub fn paint(
        &self,
        canvas: &Canvas,
        dst: &mut [u8],
        stride: usize,
        area: Rect,
        full: bool,
    ) {
        let rect = match full {
            true => Rect::new(
                0.0,
                0.0,
                canvas.width() as f32,
                canvas.height() as f32,
            ),
            false => area,
        };
        canvas.to_argb8888_premultiplied_rows_into(dst, stride, rect);
    }

    /// 重建全部行指纹：尺寸变了，整帧都算脏。
    fn rehash(&mut self, data: &[u8], stride: usize) {
        let rows = data.len() / stride;
        self.rows.clear();
        self.rows.resize(rows, RowSig::default());
        for (y, sig) in self.rows.iter_mut().enumerate() {
            *sig = row_signature(&data[y * stride..(y + 1) * stride]);
        }
    }

    /// 找出这一帧变了的行，顺手把指纹更新到当前内容。
    fn dirty_rows(
        &mut self,
        data: &[u8],
        stride: usize,
    ) -> Option<(usize, usize)> {
        let mut first: Option<usize> = None;
        let mut last = 0usize;
        for (y, sig) in self.rows.iter_mut().enumerate() {
            let now = row_signature(&data[y * stride..(y + 1) * stride]);
            if now == *sig {
                continue;
            }
            *sig = now;
            if first.is_none() {
                first = Some(y);
            }
            last = y;
        }
        first.map(|first| (first, last))
    }
}

/// 圆角矩形在某一像素行中心的横向范围（连续坐标，左闭右开）。
///
/// 圆角矩形是凸形，一行与它的交集就是一段连续区间：中间的竖直段是完整的
/// `rect.x..rect.right()`，只有落在上下圆角范围内的行才被圆弧向内收。因此
/// 抗锯齿只需要「贴边的两小列」，内部整段覆盖率恒为 1。
fn row_span(rect: Rect, radii: Radii, py: f32) -> (f32, f32) {
    let top = py < rect.center_y();
    let (left_radius, right_radius) = match top {
        true => (radii[0], radii[1]),
        false => (radii[3], radii[2]),
    };
    let max_radius = rect.w.min(rect.h) * 0.5;
    let left_radius = left_radius.clamp(0.0, max_radius);
    let right_radius = right_radius.clamp(0.0, max_radius);
    let (left_center, right_center) = match top {
        true => (rect.y + left_radius, rect.y + right_radius),
        false => (rect.bottom() - left_radius, rect.bottom() - right_radius),
    };
    let left_depth = match top {
        true => left_center - py,
        false => py - left_center,
    };
    let right_depth = match top {
        true => right_center - py,
        false => py - right_center,
    };
    let lx = rect.x + arc_inset(left_radius, left_depth.max(0.0));
    let rx = rect.right() - arc_inset(right_radius, right_depth.max(0.0));
    (lx, rx)
}

/// 圆弧在某一行向内收进的横向距离：行心离圆心越近收得越多。
///
/// 行心落到圆心所在的那条线（`distance >= radius`）时，整条行宽都只剩
/// 直边部分，必须收进整个半径。早先这里返回 0，会在胶囊的上下边缘画满
/// 一整行实心像素，看着就是上下各多出一条横线。
fn arc_inset(radius: f32, distance: f32) -> f32 {
    if radius <= 0.0 {
        return 0.0;
    }
    if distance >= radius {
        return radius;
    }
    radius - (radius * radius - distance * distance).sqrt()
}

/// 单行内一维的覆盖率：像素中心离左边界 / 右边界有多远。
///
/// 内部（`lx + 0.5 <= x <= rx - 0.5`）恒为 1；贴边一列线性过渡，
/// 与二维距离场在竖直边上完全等价，在圆角处只差一点斜向修正。
#[inline]
fn span_coverage(px: f32, lx: f32, rx: f32) -> f32 {
    (0.5 + px - lx).min(0.5 + rx - px).clamp(0.0, 1.0)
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

/// 直角矩形在某一轴上「覆盖率恒为 1」的像素区间（左闭右开）。
///
/// 覆盖率是 `0.5 + 距边界的距离`，像素中心只要离边界 0.5px 以上就已经
/// 满覆盖；只有贴边的那一列/一行需要逐像素算距离。
fn inner_span(lo: f32, hi: f32) -> (i32, i32) {
    (lo.ceil() as i32, (hi - 1.0).floor() as i32 + 1)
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

/// `(dx, dy)` 的极角，取值 `(-π, π]`。
///
/// 细弧要逐像素判角度，`atan2` 是这条路线上最贵的一步（一次调用抵得上
/// 几十条浮点指令），所以这里用四次多项式的 `atan` 近似：先把比值折到
/// `[0, 1]`，再按象限拼回去。最大误差约 2e-4 弧度（0.01°），比 0.75° 的
/// 软边小两个量级，肉眼和逐像素断言都看不出差别。
fn arc_angle(dx: f32, dy: f32) -> f32 {
    let ax = dx.abs();
    let ay = dy.abs();
    let (big, small) = if ax >= ay { (ax, ay) } else { (ay, ax) };
    let t = if big <= f32::EPSILON {
        0.0
    } else {
        small / big
    };
    let s = t * t;
    let atan = t
        * (0.999_977_3
            + s * (-0.332_623_47
                + s * (0.193_543_46
                    + s * (-0.116_432_87
                        + s * (0.052_653_32 + s * -0.011_721_2)))));
    let base = if ay > ax {
        std::f32::consts::FRAC_PI_2 - atan
    } else {
        atan
    };
    let angle = if dx < 0.0 {
        std::f32::consts::PI - base
    } else {
        base
    };
    if dy < 0.0 {
        -angle
    } else {
        angle
    }
}

/// 一段圆环弧的包围盒。
///
/// 圆心角小于 360° 时，盒子的四条边只可能由两类点决定：两个端点，以及
/// 这段角度扫过的正交方向（0° / 90° / 180° / 270°）顶点。每个候选方向
/// 都要取内外两条半径——朝外的半边靠外半径撑开，朝内的半边（弧又宽又
/// 靠近圆心时）是内半径收得更紧。取这几个点就够了，不必退化成整个外接圆。
fn arc_sector_bounds(
    cx: f32,
    cy: f32,
    inner: f32,
    outer: f32,
    start_deg: f32,
    sweep_deg: f32,
) -> Rect {
    if sweep_deg >= 360.0 {
        return Rect::new(cx - outer, cy - outer, outer * 2.0, outer * 2.0);
    }
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut include = |deg: f32| {
        let (sin, cos) = deg.to_radians().sin_cos();
        for r in [inner, outer] {
            let x = cx + cos * r;
            let y = cy + sin * r;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    };
    include(start_deg);
    include(start_deg + sweep_deg);
    for quarter in 0..4 {
        let angle = quarter as f32 * 90.0;
        if (angle - start_deg).rem_euclid(360.0) <= sweep_deg {
            include(angle);
        }
    }
    Rect::new(min_x, min_y, max_x - min_x, max_y - min_y)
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
        canvas.fill_rounded_rect(
            Rect::new(0.0, 0.0, 20.0, 20.0),
            [10.0; 4],
            Color::WHITE,
        );
        let corner = canvas.pixel(0, 0)[3];
        assert!(corner < 255, "圆角处应被裁掉，实际 alpha = {corner}");
        assert_eq!(canvas.pixel(10, 10)[3], 255);
    }

    #[test]
    fn tall_rounded_rect_keeps_straight_side_edges() {
        // 高矩形只有上下各 `radius` 行被圆弧内收，中间竖直段必须贴住矩形边，
        // 否则左右两侧会鼓出「耳朵」状的缺口。
        let mut canvas = Canvas::new(40, 80);
        canvas.fill_rounded_rect(
            Rect::new(0.0, 0.0, 40.0, 80.0),
            [8.0; 4],
            Color::WHITE,
        );
        for y in 8..72 {
            assert_eq!(canvas.pixel(0, y)[3], 255, "第 {y} 行左边应满覆盖");
            assert_eq!(canvas.pixel(39, y)[3], 255, "第 {y} 行右边应满覆盖");
        }
        assert!(canvas.pixel(0, 0)[3] < 255, "左上角仍应是圆角");
        assert!(canvas.pixel(0, 79)[3] < 255, "左下角仍应是圆角");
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
    fn copy_shifted_clips_at_the_surface_edge() {
        // 抽屉动画靠这条路径：整块平移，移出表面的部分被裁掉。
        // 源只有第一行是白的，平移后落在哪一行一眼就能看出来。
        let mut source = Canvas::new(10, 10);
        source.fill_rect(Rect::new(0.0, 0.0, 10.0, 1.0), Color::WHITE);

        let mut canvas = Canvas::new(10, 10);
        canvas.copy_shifted_from(&source, 0.0, 4.0);
        assert_eq!(canvas.pixel(0, 4)[3], 255, "内容整体下移 4 行");
        assert_eq!(canvas.pixel(0, 0)[3], 0, "顶部让出来的行留空");
        assert_eq!(canvas.pixel(0, 5)[3], 0);

        let mut canvas = Canvas::new(10, 10);
        canvas.copy_shifted_from(&source, 0.0, -4.0);
        assert_eq!(canvas.pixel(0, 0)[3], 0, "第一行被推出表面");
        assert_eq!(canvas.pixel(9, 9)[3], 0);
    }

    #[test]
    fn copy_shifted_off_surface_draws_nothing() {
        let mut source = Canvas::new(10, 10);
        source.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::WHITE);
        let mut canvas = Canvas::new(10, 10);
        canvas.copy_shifted_from(&source, 0.0, -10.0);
        assert_eq!(canvas.pixel(0, 0)[3], 0, "整块退出去就该一片空白");
        assert_eq!(canvas.pixel(9, 9)[3], 0);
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
        assert_eq!(canvas.damage().unwrap(), Rect::new(0.0, 0.0, 16.0, 12.0));
    }

    #[test]
    fn copy_from_replaces_instead_of_stacking() {
        let mut source = Canvas::new(4, 4);
        source.clear(Color::rgba(255, 0, 0, 128));
        let mut canvas = Canvas::new(4, 4);
        canvas.copy_from(&source);
        canvas.copy_from(&source);
        assert_eq!(
            canvas.pixel(1, 1),
            [255, 0, 0, 128],
            "每帧都往同一块画布上重画，拷贝必须替换，否则底图会一帧比一帧厚"
        );
    }

    #[test]
    fn copy_from_fades_with_canvas_opacity() {
        let mut source = Canvas::new(4, 4);
        source.clear(Color::rgba(200, 100, 40, 255));
        let mut canvas = Canvas::new(4, 4);
        canvas.set_opacity(0.5);
        canvas.copy_from(&source);
        assert_eq!(canvas.pixel(1, 1), [100, 50, 20, 128]);
    }

    #[test]
    fn scaled_rect_from_matches_copy_at_same_size() {
        let mut source = Canvas::new(8, 8);
        for y in 0..8 {
            for x in 0..8 {
                source.fill_rect(
                    Rect::new(x as f32, y as f32, 1.0, 1.0),
                    Color::rgb((x * 20) as u8, (y * 20) as u8, 40),
                );
            }
        }
        let mut canvas = Canvas::new(8, 8);
        let dst = canvas.bounds();
        canvas.scaled_rect_from(&source, source.bounds(), dst, 1.0);
        for y in 0..8 {
            for x in 0..8 {
                assert_eq!(canvas.pixel(x, y), source.pixel(x, y), "{x},{y}");
            }
        }
    }

    #[test]
    fn scaled_rect_from_keeps_a_flat_colour_flat() {
        let mut source = Canvas::new(4, 4);
        source.clear(Color::rgb(90, 140, 200));
        let mut canvas = Canvas::new(9, 9);
        let dst = canvas.bounds();
        canvas.scaled_rect_from(&source, source.bounds(), dst, 1.0);
        for y in 0..9 {
            for x in 0..9 {
                assert_eq!(canvas.pixel(x, y), [90, 140, 200, 255], "{x},{y}");
            }
        }
    }

    #[test]
    fn scaled_rect_from_shades_rgb_only() {
        let mut source = Canvas::new(4, 4);
        source.clear(Color::rgba(200, 100, 40, 255));
        let mut canvas = Canvas::new(2, 2);
        let dst = canvas.bounds();
        canvas.scaled_rect_from(&source, source.bounds(), dst, 0.5);
        assert_eq!(canvas.pixel(1, 1), [100, 50, 20, 255]);
    }

    #[test]
    fn clipped_drawing_keeps_full_intent_damage() {
        let mut canvas = Canvas::new(32, 32);
        canvas.set_clip(Some(Rect::new(0.0, 0.0, 8.0, 8.0)));
        canvas.fill_rect(Rect::new(0.0, 0.0, 32.0, 32.0), Color::WHITE);
        assert_eq!(
            canvas.damage().unwrap(),
            Rect::new(0.0, 0.0, 32.0, 32.0),
            "脏区记的是「这一帧想改哪里」：被裁剪区挡住的像素在屏幕上\
             同样过期，下一帧必须补画，所以不能按裁剪区截断"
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

    #[test]
    fn arc_angle_tracks_atan2() {
        // 近似角只允许比 0.75° 的软边小两个量级的误差，否则弧头会歪。
        for dx in [-3.5f32, -1.0, -0.2, 0.0, 0.2, 1.0, 3.5] {
            for dy in [-3.5f32, -1.0, -0.2, 0.0, 0.2, 1.0, 3.5] {
                if dx == 0.0 && dy == 0.0 {
                    continue;
                }
                let exact = dy.atan2(dx);
                let approx = arc_angle(dx, dy);
                let error = (exact - approx).abs();
                assert!(error < 5e-3, "({dx}, {dy}) 误差 {error}");
            }
        }
        // 四个正交方向必须落在象限边界上，否则扇形包围盒会切掉弧头。
        assert!((arc_angle(1.0, 0.0) - 0.0).abs() < 5e-3);
        assert!(
            (arc_angle(0.0, 1.0) - std::f32::consts::FRAC_PI_2).abs() < 5e-3
        );
        assert!(
            (arc_angle(-1.0, 0.0).abs() - std::f32::consts::PI).abs() < 5e-3
        );
        assert!(
            (arc_angle(0.0, -1.0) + std::f32::consts::FRAC_PI_2).abs() < 5e-3
        );
    }

    #[test]
    fn arc_sector_bounds_shrink_to_the_sweep() {
        // 90°→180° 在屏幕坐标（y 向下）里是左下象限：只该框住这一块，
        // 而不是整个圆。
        let bounds = arc_sector_bounds(50.0, 50.0, 10.0, 20.0, 90.0, 90.0);
        assert!(
            (bounds.x - 30.0).abs() < 0.01,
            "左沿应到外半径：{:?}",
            bounds
        );
        assert!((bounds.right() - 50.0).abs() < 0.01, "右沿应停在圆心");
        assert!((bounds.y - 50.0).abs() < 0.01, "上沿应停在圆心");
        assert!((bounds.bottom() - 70.0).abs() < 0.01, "下沿应到外半径");

        // 整圆退回外接方框。
        let full = arc_sector_bounds(50.0, 50.0, 10.0, 20.0, 0.0, 360.0);
        assert_eq!(full, Rect::new(30.0, 30.0, 40.0, 40.0));

        // 跨过正交方向的弧必须把那个顶点算进来：350°→10° 跨过 0°。
        let cross = arc_sector_bounds(50.0, 50.0, 10.0, 20.0, 350.0, 20.0);
        assert!((cross.right() - 70.0).abs() < 0.01, "应覆盖 0° 顶点");
        // 260°→280° 跨过 270°（正上方）。
        let top = arc_sector_bounds(50.0, 50.0, 10.0, 20.0, 260.0, 20.0);
        assert!((top.y - 30.0).abs() < 0.01, "应覆盖 270° 顶点");

        // 弧很宽时，朝内的半边由内半径决定，不能被外半径裁掉。
        let wide = arc_sector_bounds(50.0, 50.0, 2.0, 20.0, 30.0, 30.0);
        let inner_end = 50.0 + 30f32.to_radians().cos() * 2.0;
        assert!(wide.x <= inner_end + 0.01, "内半径端点应在盒内：{:?}", wide);
    }

    #[test]
    fn thin_arc_only_paints_its_own_sweep() {
        // 扇形包围盒一旦算错，弧头会被裁掉，或者整圆都留下痕迹。
        let mut canvas = Canvas::new(41, 41);
        canvas.stroke_arc(20.5, 20.5, 10.0, 3.0, 0.0, 30.0, Color::WHITE);
        // 30° 弧内（15° 方向）应实心。
        assert_eq!(canvas.pixel(30, 23)[3], 255);
        // 正对面（180° 方向）必须干净。
        assert_eq!(canvas.pixel(10, 20)[3], 0, "弧外不该落笔");
        assert_eq!(canvas.pixel(20, 10)[3], 0, "弧外不该落笔");
    }

    #[test]
    fn ring_band_is_painted_between_radii() {
        let mut canvas = Canvas::new(33, 33);
        canvas.fill_ring(16.5, 16.5, 8.0, 12.0, Color::WHITE);
        // 环带中间（半径约 10）应实心。
        assert_eq!(canvas.pixel(26, 16)[3], 255);
        // 内圈是空的，外缘之外也干净。
        assert_eq!(canvas.pixel(16, 16)[3], 0, "内圈不该落笔");
        assert_eq!(canvas.pixel(31, 16)[3], 0, "环外不该落笔");
    }

    #[test]
    fn row_signature_sees_moved_pixels() {
        let mut row = vec![0u8; 8 * 4];
        row[..4].copy_from_slice(&[1, 2, 3, 4]);
        let before = row_signature(&row);
        // 同一行内两个像素互换：字节总量不变，指纹必须变。
        row[..4].copy_from_slice(&[4, 3, 2, 1]);
        assert_ne!(row_signature(&row), before);
        // 行宽不是 8 的整数倍（1 像素 = 4 字节）时尾部也要参与指纹。
        assert_ne!(row_signature(&[1, 2, 3, 4]), row_signature(&[5, 6, 7, 8]));
        assert_eq!(row_signature(&[1, 2, 3, 4]), row_signature(&[1, 2, 3, 4]));
    }

    #[test]
    fn canvas_resize_clears_and_marks_the_whole_frame() {
        let mut canvas = Canvas::new(16, 9);
        canvas.fill_rect(Rect::new(0.0, 0.0, 16.0, 9.0), Color::rgb(1, 2, 3));
        canvas.take_damage();
        // 同尺寸重建也要清掉旧内容，否则新一帧没画到的像素会留着上一帧。
        canvas.resize(16, 9);
        assert_eq!(canvas.pixel(0, 0)[3], 0, "换尺寸后旧内容必须清掉");
        assert_eq!(
            canvas.take_damage(),
            Some(Rect::new(0.0, 0.0, 16.0, 9.0)),
            "换尺寸后必须整帧重交"
        );
        // 缩了再长回来，长度跟着尺寸走（缓冲原地复用，不重新分配）。
        canvas.resize(4, 3);
        assert_eq!(canvas.data().len(), 4 * 3 * 4);
        canvas.resize(16, 9);
        assert_eq!(canvas.data().len(), 16 * 9 * 4);
    }

    #[test]
    fn upload_reports_only_the_changed_rows() {
        let mut canvas = Canvas::new(8, 6);
        canvas.fill_rect(Rect::new(0.0, 0.0, 8.0, 6.0), Color::rgb(10, 20, 30));
        let mut upload = FrameUpload::new();
        let first = upload.dirty(&canvas).expect("首帧应整块提交");
        assert_eq!(first, Rect::new(0.0, 0.0, 8.0, 6.0));
        // 一模一样的一帧：什么都不用提交。
        assert!(upload.dirty(&canvas).is_none());
        // 只改一行：只报这一行。
        canvas.fill_rect(Rect::new(0.0, 2.0, 8.0, 1.0), Color::rgb(200, 0, 0));
        let second = upload.dirty(&canvas).expect("变化行应提交");
        assert_eq!(second, Rect::new(0.0, 2.0, 8.0, 1.0));
    }

    #[test]
    fn upload_widens_dirty_rows_to_the_whole_row() {
        let width = 32u32;
        let height = 4u32;
        let mut canvas = Canvas::new(width, height);
        let mut upload = FrameUpload::new();
        assert!(upload.dirty(&canvas).is_some(), "首帧必须整块提交");
        // 只在第 1 行的 20..24 列落笔：脏区按行放宽到整行，列方向不再收窄。
        canvas.fill_rect(Rect::new(20.0, 1.0, 4.0, 1.0), Color::rgb(9, 9, 9));
        assert_eq!(upload.dirty(&canvas), Some(Rect::new(0.0, 1.0, 32.0, 1.0)));
    }

    #[test]
    fn direct_paint_matches_full_conversion() {
        let mut canvas = Canvas::new(12, 9);
        let mut upload = FrameUpload::new();
        let stride = 12 * 4;
        // 模拟共享内存那一格的整帧映射，两格各自独立。
        let mut dst = vec![0u8; stride * 9];
        let mut seed = 0x1234_5678u32;
        for step in 0..24 {
            // 每一步换一处落笔，覆盖同一行反复变、跨行变、以及整帧没变的情况。
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let x = (seed % 8) as f32;
            let y = ((seed >> 8) % 6) as f32;
            let color = Color::rgba(
                (seed >> 16) as u8,
                (seed >> 24) as u8,
                (seed & 0xff) as u8,
                ((seed >> 12) & 0xff) as u8,
            );
            canvas.fill_rect(Rect::new(x, y, 3.0, 2.0), color);
            let Some(area) = upload.dirty(&canvas) else {
                continue;
            };
            if step == 0 {
                assert_eq!(area, Rect::new(0.0, 0.0, 12.0, 9.0));
            }
            upload.paint(&canvas, &mut dst, stride, area, false);
            // 共享内存里的内容必须始终等于整帧转换，否则会留下旧像素。
            assert_eq!(
                dst.as_slice(),
                canvas.to_argb8888_premultiplied().as_slice(),
                "第 {step} 步直接写映射与整帧转换不一致"
            );
        }
        // 整帧重画（新建槽那一帧）同样要和整帧转换一致。
        upload.paint(
            &canvas,
            &mut dst,
            stride,
            Rect::new(0.0, 0.0, 0.0, 0.0),
            true,
        );
        assert_eq!(
            dst.as_slice(),
            canvas.to_argb8888_premultiplied().as_slice()
        );
    }
}
