//! 壁纸光栅化：把解码后的 [`Image`] 铺满输出尺寸，产出可直接上传的位图。
//!
//! 壁纸的完整链路是「读文件 → `png::decode` → 本模块 → `commit_frame`」。
//! 中间这一段刻意留在 `yl-core`：它只做算术，不读文件、不碰 Wayland，因此
//! 可以在任意平台单测；`yld` 只负责把结果塞进 `wl_shm`。
//!
//! 缩放策略固定为 **cover**：等比放大到刚好盖住输出，再居中裁掉多出来的
//! 部分。这是壁纸唯一合理的默认——留黑边（contain）或拉伸变形（fill）在
//! 多显示器不同宽高比下都会很难看，而 cover 至少保证「每个像素都被填满」。
//!
//! 采样用双线性：双三次在纯 CPU 上对一张 4K 图要多花几十毫秒，而壁纸只在
//! 切换时算一次，双线性的观感已经足够，不值得为边际画质加复杂度。

use crate::png::Image;

/// 把 `image` 以 cover 方式铺到 `width × height`，返回预乘 ARGB8888 字节。
///
/// 返回的字节序与 `yl-ui` 的导出保持一致：小端机器上每像素 `B,G,R,A`，
/// 正好是 `wl_shm` 的 `Argb8888`（32 位值 `0xAARRGGBB`）。之所以在这里
/// 直接预乘：壁纸是全不透明或整体半透明的整张图，预乘只有一次，放到这里
/// 可以让 `yld` 拿到缓冲就能提交，不必再遍历一遍。
///
/// 尺寸为 0 时返回空缓冲——调用方应当把「输出尺寸未知」当成「这一帧跳过」，
/// 而不是提交一张空图把屏幕刷黑。
pub fn cover(image: &Image, width: u32, height: u32) -> Vec<u8> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let mut out = vec![0u8; width as usize * height as usize * 4];

    // 取两轴缩放比的较大者：这样短的那一轴也刚好盖满，长的那一轴溢出后被裁掉。
    let scale = (width as f32 / image.width as f32)
        .max(height as f32 / image.height as f32);
    // 可见源区域（未溢出的部分）在源图中的起点，居中。
    let offset_x = (image.width as f32 - width as f32 / scale) / 2.0;
    let offset_y = (image.height as f32 - height as f32 / scale) / 2.0;

    for y in 0..height {
        // 目标像素中心 → 源图连续坐标 → 双线性所需的「像素索引」坐标。
        let v = offset_y + (y as f32 + 0.5) / scale - 0.5;
        for x in 0..width {
            let u = offset_x + (x as f32 + 0.5) / scale - 0.5;
            let rgba = sample(image, u, v);
            let alpha = rgba[3] as u32;
            let mul = |c: u8| ((c as u32 * alpha + 127) / 255) as u8;
            let base = (y as usize * width as usize + x as usize) * 4;
            out[base] = mul(rgba[2]);
            out[base + 1] = mul(rgba[1]);
            out[base + 2] = mul(rgba[0]);
            out[base + 3] = rgba[3];
        }
    }
    out
}

/// 在连续坐标 `(u, v)` 处做双线性采样，越界先钳到边缘再取。
///
/// 钳到边缘而不是取透明：壁纸铺满时边缘像素会因采样点落在半像素上而被
/// 读到，若返回透明会在屏幕边缘出现一圈暗边。
fn sample(image: &Image, u: f32, v: f32) -> [u8; 4] {
    let max_x = image.width.saturating_sub(1) as f32;
    let max_y = image.height.saturating_sub(1) as f32;
    let u = u.clamp(0.0, max_x);
    let v = v.clamp(0.0, max_y);

    let x0 = u.floor();
    let y0 = v.floor();
    let fx = u - x0;
    let fy = v - y0;
    let x1 = (x0 + 1.0).min(max_x);
    let y1 = (y0 + 1.0).min(max_y);

    let p00 = image.pixel(x0 as u32, y0 as u32);
    let p10 = image.pixel(x1 as u32, y0 as u32);
    let p01 = image.pixel(x0 as u32, y1 as u32);
    let p11 = image.pixel(x1 as u32, y1 as u32);

    let mut out = [0u8; 4];
    for channel in 0..4 {
        let top = p00[channel] as f32 * (1.0 - fx) + p10[channel] as f32 * fx;
        let bottom =
            p01[channel] as f32 * (1.0 - fx) + p11[channel] as f32 * fx;
        let value = top * (1.0 - fy) + bottom * fy;
        out[channel] = value.round().clamp(0.0, 255.0) as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, pixels: Vec<u8>) -> Image {
        Image {
            width,
            height,
            pixels,
        }
    }

    /// 从预乘 ARGB 缓冲里取一个像素，还原成 `[R, G, B, A]` 便于断言。
    fn read(out: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let base = (y as usize * width as usize + x as usize) * 4;
        [out[base + 2], out[base + 1], out[base], out[base + 3]]
    }

    #[test]
    fn zero_size_yields_empty_buffer() {
        let src = image(2, 2, vec![255; 16]);
        assert!(cover(&src, 0, 10).is_empty());
        assert!(cover(&src, 10, 0).is_empty());
    }

    #[test]
    fn same_size_is_identity_and_opaque() {
        let src = image(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, //
                0, 0, 255, 255, 255, 255, 255, 255,
            ],
        );
        let out = cover(&src, 2, 2);
        assert_eq!(out.len(), 16);
        assert_eq!(read(&out, 2, 0, 0), [255, 0, 0, 255]);
        assert_eq!(read(&out, 2, 1, 0), [0, 255, 0, 255]);
        assert_eq!(read(&out, 2, 0, 1), [0, 0, 255, 255]);
        assert_eq!(read(&out, 2, 1, 1), [255, 255, 255, 255]);
    }

    #[test]
    fn cover_crops_the_wide_axis() {
        // 4×2 铺到 2×2：横向裁掉两侧各一列，纵向不动。
        let mut pixels = Vec::new();
        for _ in 0..2 {
            for x in 0..4u8 {
                pixels.extend_from_slice(&[x * 60, 0, 0, 255]);
            }
        }
        let src = image(4, 2, pixels);
        let out = cover(&src, 2, 2);
        assert_eq!(read(&out, 2, 0, 0), [60, 0, 0, 255]);
        assert_eq!(read(&out, 2, 1, 0), [120, 0, 0, 255]);
    }

    #[test]
    fn upscales_a_single_pixel_without_transparent_edges() {
        let src = image(1, 1, vec![10, 20, 30, 255]);
        let out = cover(&src, 3, 3);
        for y in 0..3 {
            for x in 0..3 {
                assert_eq!(read(&out, 3, x, y), [10, 20, 30, 255]);
            }
        }
    }

    #[test]
    fn translucent_pixels_are_premultiplied() {
        let src = image(1, 1, vec![255, 255, 255, 128]);
        let out = cover(&src, 1, 1);
        let base = 0;
        let mul = (255 * 128 + 127) / 255;
        assert_eq!(out[base], mul as u8);
        assert_eq!(out[base + 1], mul as u8);
        assert_eq!(out[base + 2], mul as u8);
        assert_eq!(out[base + 3], 128);
    }

    #[test]
    fn bilinear_blends_neighbours() {
        // 2×1 铺到 1×1：采样点落在两像素正中，结果应各取一半。
        let src = image(2, 1, vec![0, 0, 0, 255, 200, 0, 0, 255]);
        let out = cover(&src, 1, 1);
        assert_eq!(read(&out, 1, 0, 0), [100, 0, 0, 255]);
    }
}
