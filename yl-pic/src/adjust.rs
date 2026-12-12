//! 非破坏性调整：亮度、对比度、饱和度、灰度与反色。
//!
//! 全部是纯函数，输入输出都是 RGBA8，因此可以逐像素断言，不依赖图形环境。

use yl_core::png::Image;

/// 调整参数。三个数值项归一化到 `-1.0..=1.0`，`0.0` 表示不改变。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adjust {
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub grayscale: bool,
    pub invert: bool,
}

impl Default for Adjust {
    fn default() -> Self {
        Self {
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            grayscale: false,
            invert: false,
        }
    }
}

impl Adjust {
    /// 是否等同于原图，用于跳过整图重算。
    pub fn is_identity(&self) -> bool {
        self.brightness == 0.0
            && self.contrast == 0.0
            && self.saturation == 0.0
            && !self.grayscale
            && !self.invert
    }

    /// 把数值项钳位到合法范围，布尔项原样保留。
    pub fn clamped(mut self) -> Self {
        self.brightness = self.brightness.clamp(-1.0, 1.0);
        self.contrast = self.contrast.clamp(-1.0, 1.0);
        self.saturation = self.saturation.clamp(-1.0, 1.0);
        self
    }

    /// 对一个像素应用全部调整，alpha 保持不变。
    ///
    /// 顺序固定为亮度 → 对比度 → 饱和度 → 灰度 → 反色，保证同一组参数在任何
    /// 图像上得到一致结果，也让撤销栈里的快照可以只存参数、不存像素。
    pub fn apply(&self, pixel: [u8; 4]) -> [u8; 4] {
        let mut rgb = [pixel[0] as f32, pixel[1] as f32, pixel[2] as f32];

        let shift = self.brightness * 255.0;
        for channel in rgb.iter_mut() {
            *channel += shift;
        }

        let factor = (1.0 + self.contrast).max(0.0);
        for channel in rgb.iter_mut() {
            *channel = (*channel - 128.0) * factor + 128.0;
        }

        let luma = luma(rgb);
        let saturation = 1.0 + self.saturation;
        for channel in rgb.iter_mut() {
            *channel = luma + (*channel - luma) * saturation;
        }

        if self.grayscale {
            let gray = luma(rgb);
            rgb = [gray, gray, gray];
        }

        if self.invert {
            for channel in rgb.iter_mut() {
                *channel = 255.0 - *channel;
            }
        }

        [
            rgb[0].round().clamp(0.0, 255.0) as u8,
            rgb[1].round().clamp(0.0, 255.0) as u8,
            rgb[2].round().clamp(0.0, 255.0) as u8,
            pixel[3],
        ]
    }
}

/// 按 Rec.709 亮度权重求灰度值。
fn luma(rgb: [f32; 3]) -> f32 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

/// 对整张图应用调整。参数为恒等时直接返回克隆，省掉一次全图遍历。
pub fn apply(image: &Image, adjust: &Adjust) -> Image {
    if adjust.is_identity() {
        return image.clone();
    }
    let mut pixels = image.pixels.clone();
    for chunk in pixels.chunks_exact_mut(4) {
        let out = adjust.apply([chunk[0], chunk[1], chunk[2], chunk[3]]);
        chunk.copy_from_slice(&out);
    }
    Image {
        width: image.width,
        height: image.height,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image_of(pixels: Vec<u8>) -> Image {
        let count = pixels.len() / 4;
        Image {
            width: count as u32,
            height: 1,
            pixels,
        }
    }

    #[test]
    fn identity_keeps_pixels() {
        let image = image_of(vec![10, 20, 30, 40, 200, 100, 50, 255]);
        let out = apply(&image, &Adjust::default());
        assert_eq!(out, image);
    }

    #[test]
    fn invert_flips_channels_but_not_alpha() {
        let adjust = Adjust {
            invert: true,
            ..Adjust::default()
        };
        assert_eq!(adjust.apply([10, 20, 30, 40]), [245, 235, 225, 40]);
    }

    #[test]
    fn grayscale_has_equal_channels() {
        let adjust = Adjust {
            grayscale: true,
            ..Adjust::default()
        };
        let out = adjust.apply([200, 100, 0, 255]);
        assert_eq!(out[0], out[1]);
        assert_eq!(out[1], out[2]);
        assert_eq!(out[3], 255);
    }

    #[test]
    fn brightness_clamps_at_bounds() {
        let adjust = Adjust {
            brightness: 1.0,
            ..Adjust::default()
        };
        assert_eq!(adjust.apply([200, 10, 0, 255]), [255, 255, 255, 255]);
    }

    #[test]
    fn saturation_zero_matches_luma() {
        let adjust = Adjust {
            saturation: -1.0,
            ..Adjust::default()
        };
        let out = adjust.apply([255, 0, 0, 255]);
        assert_eq!(out[0], out[1]);
        assert_eq!(out[1], out[2]);
    }

    #[test]
    fn clamp_bounds_numeric_fields() {
        let adjust = Adjust {
            brightness: 5.0,
            contrast: -9.0,
            saturation: 3.0,
            grayscale: true,
            invert: false,
        }
        .clamped();
        assert_eq!(adjust.brightness, 1.0);
        assert_eq!(adjust.contrast, -1.0);
        assert_eq!(adjust.saturation, 1.0);
        assert!(adjust.grayscale);
    }

    #[test]
    fn apply_processes_every_pixel() {
        let image = image_of(vec![0, 0, 0, 255, 0, 0, 0, 128]);
        let adjust = Adjust {
            invert: true,
            ..Adjust::default()
        };
        let out = apply(&image, &adjust);
        assert_eq!(out.pixel(0, 0), [255, 255, 255, 255]);
        assert_eq!(out.pixel(1, 0), [255, 255, 255, 128]);
    }
}