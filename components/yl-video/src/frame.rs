//! 解码后的画面缓冲，以及「源画面 → 窗口区域」的缩放换算。
//!
//! 缓冲统一成**非预乘 RGBA8888**，与 `yl-core::png::Image` 保持一致；缩放换算
//! 只做几何，不碰像素，因此三种缩放方式（适应 / 铺满 / 原始）都能单测。

use yl_core::config::VideoFit;
use yl_ui::Rect;

/// 单帧画面。`pixels` 长度恒为 `width * height * 4`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl VideoFrame {
    /// 用给定像素构造；长度不匹配时返回 `None`，避免半帧数据被画出去。
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        if pixels.len() != (width as usize) * (height as usize) * 4 {
            return None;
        }
        Some(Self {
            width,
            height,
            pixels,
        })
    }

    /// 纯黑占位帧，用于解码尚未产出第一帧时保持版面稳定。
    pub fn black(width: u32, height: u32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let pixels = vec![0u8; (width as usize) * (height as usize) * 4];
        Self {
            width,
            height,
            pixels,
        }
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0, 0, 0, 0];
        }
        let offset = ((y as usize) * (self.width as usize) + x as usize) * 4;
        [
            self.pixels[offset],
            self.pixels[offset + 1],
            self.pixels[offset + 2],
            self.pixels[offset + 3],
        ]
    }
}

/// 把源画面放进 `area` 时该占的矩形（居中）。
pub fn fit_rect(area: Rect, src_w: u32, src_h: u32, fit: VideoFit) -> Rect {
    if src_w == 0 || src_h == 0 || area.w <= 0.0 || area.h <= 0.0 {
        return area;
    }
    let src_aspect = src_w as f32 / src_h as f32;
    let area_aspect = area.w / area.h;

    let (w, h) = match fit {
        VideoFit::Fit => {
            if src_aspect > area_aspect {
                (area.w, area.w / src_aspect)
            } else {
                (area.h * src_aspect, area.h)
            }
        }
        VideoFit::Fill => {
            if src_aspect > area_aspect {
                (area.h * src_aspect, area.h)
            } else {
                (area.w, area.w / src_aspect)
            }
        }
        VideoFit::Original => {
            let (mut w, mut h) = (src_w as f32, src_h as f32);
            let scale = (area.w / w).min(area.h / h).min(1.0);
            w *= scale;
            h *= scale;
            (w, h)
        }
    };

    let w = w.max(1.0);
    let h = h.max(1.0);
    Rect::new(
        area.x + (area.w - w) * 0.5,
        area.y + (area.h - h) * 0.5,
        w,
        h,
    )
}

/// 解码器该输出多大：与 [`fit_rect`] 同构，但取偶数像素并对上限做保护。
pub fn decode_size(
    area: Rect,
    src_w: u32,
    src_h: u32,
    fit: VideoFit,
) -> (u32, u32) {
    let rect = fit_rect(area, src_w, src_h, fit);
    let even =
        |value: f32| -> u32 { ((value.round() as u32) / 2 * 2).clamp(2, 4096) };
    (even(rect.w), even(rect.h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect::new(0.0, 0.0, 1000.0, 800.0)
    }

    #[test]
    fn fit_keeps_letterbox() {
        let rect = fit_rect(area(), 1920, 1080, VideoFit::Fit);
        assert!((rect.w - 1000.0).abs() < 0.5);
        assert!((rect.h - 562.5).abs() < 0.5);
        assert!((rect.x - 0.0).abs() < 0.5);
        assert!((rect.y - 118.75).abs() < 0.5, "上下留黑边");
    }

    #[test]
    fn fill_covers_area() {
        let rect = fit_rect(area(), 1920, 1080, VideoFit::Fill);
        assert!((rect.h - 800.0).abs() < 0.5);
        assert!(rect.w > 1000.0, "左右溢出由裁剪吃掉");
        assert!(rect.x < 0.0);
    }

    #[test]
    fn original_shrinks_only_when_too_big() {
        let small = fit_rect(area(), 320, 240, VideoFit::Original);
        assert!((small.w - 320.0).abs() < 0.5);
        assert!((small.h - 240.0).abs() < 0.5);

        let big = fit_rect(area(), 3840, 2160, VideoFit::Original);
        assert!((big.w - 1000.0).abs() < 0.5);
    }

    #[test]
    fn portrait_source_is_centered() {
        let rect = fit_rect(area(), 1080, 1920, VideoFit::Fit);
        assert!((rect.h - 800.0).abs() < 0.5);
        assert!((rect.w - 450.0).abs() < 0.5);
        assert!((rect.x - 275.0).abs() < 0.5);
    }

    #[test]
    fn decode_size_is_even() {
        let (w, h) = decode_size(area(), 1919, 1079, VideoFit::Fit);
        assert_eq!(w % 2, 0);
        assert_eq!(h % 2, 0);
    }

    #[test]
    fn frame_rejects_bad_length() {
        assert!(VideoFrame::new(2, 2, vec![0; 8]).is_none());
        let frame = VideoFrame::new(2, 2, vec![7; 16]).expect("长度正确");
        assert_eq!(frame.pixel(1, 1), [7, 7, 7, 7]);
        assert_eq!(frame.pixel(5, 5), [0, 0, 0, 0]);
    }
}
