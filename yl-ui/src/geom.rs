//! 几何原语。
//!
//! 全部用 `f32`，因为布局要考虑 DPI 缩放；最终光栅化时再取整。

/// 轴对齐矩形。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn center_x(&self) -> f32 {
        self.x + self.w * 0.5
    }

    pub fn center_y(&self) -> f32 {
        self.y + self.h * 0.5
    }

    pub fn center(&self) -> (f32, f32) {
        (self.center_x(), self.center_y())
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    /// 向内收缩。
    pub fn inset(&self, insets: Insets) -> Rect {
        Rect {
            x: self.x + insets.left,
            y: self.y + insets.top,
            w: (self.w - insets.left - insets.right).max(0.0),
            h: (self.h - insets.top - insets.bottom).max(0.0),
        }
    }

    /// 向内收缩同一圈边距。
    pub fn shrink(&self, amount: f32) -> Rect {
        self.inset(Insets::all(amount))
    }

    /// 水平居中、垂直居中地放入一个 `w × h` 的盒子。
    pub fn centered(&self, w: f32, h: f32) -> Rect {
        Rect {
            x: self.x + (self.w - w) * 0.5,
            y: self.y + (self.h - h) * 0.5,
            w,
            h,
        }
    }

    /// 从左侧切出 `w` 宽的条带，返回 `(切出的部分, 剩余部分)`。
    pub fn split_left(&self, w: f32) -> (Rect, Rect) {
        let taken = w.min(self.w);
        (
            Rect::new(self.x, self.y, taken, self.h),
            Rect::new(self.x + taken, self.y, self.w - taken, self.h),
        )
    }

    /// 从右侧切出 `w` 宽的条带，返回 `(切出的部分, 剩余部分)`。
    pub fn split_right(&self, w: f32) -> (Rect, Rect) {
        let taken = w.min(self.w);
        (
            Rect::new(self.right() - taken, self.y, taken, self.h),
            Rect::new(self.x, self.y, self.w - taken, self.h),
        )
    }

    /// 与另一个矩形求交，用于裁剪。
    pub fn intersect(&self, other: Rect) -> Rect {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
    }

    /// 与另一个矩形求并，用于脏区累积。
    pub fn union(&self, other: Rect) -> Rect {
        if self.w <= 0.0 || self.h <= 0.0 {
            return other;
        }
        if other.w <= 0.0 || other.h <= 0.0 {
            return *self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Rect::new(x, y, right - x, bottom - y)
    }

    /// 向外扩张 `amount`，用于脏区留出抗锯齿余量。
    pub fn expand(&self, amount: f32) -> Rect {
        Rect::new(
            self.x - amount,
            self.y - amount,
            self.w + amount * 2.0,
            self.h + amount * 2.0,
        )
    }

    /// 面积，脏区合并时用来判断要不要退化成整屏。
    pub fn area(&self) -> f32 {
        if self.w <= 0.0 || self.h <= 0.0 {
            0.0
        } else {
            self.w * self.h
        }
    }

    /// 取整到像素网格并夹到 `bounds` 内，得到可以上交给 `wl_surface::damage` 的区域。
    pub fn to_pixels(&self, bounds: Rect) -> Rect {
        let area = self.intersect(bounds);
        if area.w <= 0.0 || area.h <= 0.0 {
            return Rect::new(0.0, 0.0, 0.0, 0.0);
        }
        let x0 = area.x.floor();
        let y0 = area.y.floor();
        let x1 = area.right().ceil().min(bounds.right());
        let y1 = area.bottom().ceil().min(bounds.bottom());
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// 转成 `wl_surface::damage` 要的 `(x, y, 宽, 高)` 整数元组。
    ///
    /// 只该用在 [`Rect::to_pixels`] 之类的取整结果上：那时四边都落在像素
    /// 网格上，转整数不会丢半像素。
    pub fn to_area(&self) -> (i32, i32, i32, i32) {
        (self.x as i32, self.y as i32, self.w as i32, self.h as i32)
    }
}

/// 四边内边距。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl Insets {
    pub const fn new(top: f32, right: f32, bottom: f32, left: f32) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
        }
    }

    pub const fn all(amount: f32) -> Self {
        Self::new(amount, amount, amount, amount)
    }

    pub const fn symmetric(vertical: f32, horizontal: f32) -> Self {
        Self::new(vertical, horizontal, vertical, horizontal)
    }

    pub fn horizontal(&self) -> f32 {
        self.left + self.right
    }

    pub fn vertical(&self) -> f32 {
        self.top + self.bottom
    }
}

/// 四角圆角半径，顺序为「左上、右上、右下、左下」。
pub type Radii = [f32; 4];

/// 四角相同半径。
pub fn radius_all(r: f32) -> Radii {
    [r; 4]
}

/// 胶囊形（半径取短边一半）。
pub fn radius_pill(w: f32, h: f32) -> Radii {
    radius_all(w.min(h) * 0.5)
}

/// 水平对齐。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_intersect() {
        let r = Rect::new(10.0, 20.0, 100.0, 40.0);
        let (left, rest) = r.split_left(30.0);
        assert_eq!(left.w, 30.0);
        assert_eq!(rest.x, 40.0);
        assert_eq!(rest.w, 70.0);

        let (right, rest) = r.split_right(10.0);
        assert_eq!(right.x, 100.0);
        assert_eq!(rest.w, 90.0);
    }

    #[test]
    fn inset_and_center() {
        let r = Rect::new(0.0, 0.0, 100.0, 50.0);
        let inner = r.inset(Insets::symmetric(5.0, 10.0));
        assert_eq!(inner, Rect::new(10.0, 5.0, 80.0, 40.0));

        let centered = r.centered(20.0, 10.0);
        assert_eq!(centered.x, 40.0);
        assert_eq!(centered.y, 20.0);
    }

    #[test]
    fn intersect_clamps_to_zero() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(20.0, 20.0, 5.0, 5.0);
        let out = a.intersect(b);
        assert_eq!(out.w, 0.0);
        assert_eq!(out.h, 0.0);
    }

    #[test]
    fn union_wraps_both_rects() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(20.0, 30.0, 5.0, 5.0);
        let out = a.union(b);
        assert_eq!(out, Rect::new(0.0, 0.0, 25.0, 35.0));

        let empty = Rect::new(5.0, 5.0, 0.0, 0.0);
        assert_eq!(empty.union(a), a, "空矩形不应污染并集");
        assert_eq!(a.union(empty), a);
    }

    #[test]
    fn expand_and_area() {
        let r = Rect::new(10.0, 10.0, 20.0, 20.0);
        assert_eq!(r.expand(2.0), Rect::new(8.0, 8.0, 24.0, 24.0));
        assert_eq!(r.area(), 400.0);
        assert_eq!(Rect::default().area(), 0.0);
    }

    #[test]
    fn to_pixels_snaps_outward_and_clips() {
        let bounds = Rect::new(0.0, 0.0, 100.0, 50.0);
        let r = Rect::new(10.3, 10.7, 20.2, 10.1);
        assert_eq!(r.to_pixels(bounds), Rect::new(10.0, 10.0, 21.0, 11.0));

        let out = Rect::new(90.0, 40.0, 30.0, 30.0).to_pixels(bounds);
        assert_eq!(out, Rect::new(90.0, 40.0, 10.0, 10.0), "应被夹到边界内");

        let outside = Rect::new(200.0, 200.0, 10.0, 10.0).to_pixels(bounds);
        assert_eq!(outside.w, 0.0);
        assert_eq!(outside.h, 0.0);
    }
}
