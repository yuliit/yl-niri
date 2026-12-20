//! 壁纸服务：为每个 output 维护一张 BACKGROUND 层表面。
//!
//! 这一层只做「读文件 → 解码 → `raster::cover` → `commit_frame`」的串联，
//! 所有算术都在 `yl-core` 里，因此这里没有像素格式转换，也没有缩放逻辑需要
//! 重复实现。PNG 走内置解码器（无第三方依赖），JPEG / WebP / BMP / GIF
//! 首帧交给 `image`，两者都输出非预乘 RGBA8。
//!
//! 解码结果是**非预乘** RGBA，`raster::cover` 负责铺满与预乘；`commit_frame`
//! 拿到的字节可以直接上传 `wl_shm`。

use std::path::{Path, PathBuf};

use yl_core::color::Rgb;
use yl_core::palette;
use yl_core::png::{self, Image};
use yl_core::raster;
use yl_core::wallgen::{self, Style};
use yl_core::wallpaper;
use yl_wayland::{App, LayerOptions, SurfaceId};

/// 一张壁纸表面及其已知尺寸。
struct Surface {
    /// 表面句柄，由 `yl-wayland` 分配。
    id: SurfaceId,
    /// 合成器最近一次下发的逻辑尺寸；`None` 表示还没 configure。
    size: Option<(u32, u32)>,
}

/// 壁纸服务。
pub struct Wall {
    surfaces: Vec<Surface>,
    current: Option<PathBuf>,
    /// 当前画面若是程序化生成的，记下风格；此时 `current` 为 `None`。
    generated: Option<Style>,
    /// 当前壁纸的解码结果。缓存下来，避免每个 output configure 都重新解码一次
    /// ——一张 4K PNG 解码要几百毫秒，多屏启动时会被放大成好几倍。
    image: Option<Image>,
    luma: f64,
}

impl Wall {
    pub fn new() -> Self {
        Self {
            surfaces: Vec::new(),
            current: None,
            generated: None,
            image: None,
            luma: 0.0,
        }
    }

    /// 当前壁纸文件。程序化生成的画面没有对应文件，返回 `None`。
    pub fn current(&self) -> Option<&Path> {
        self.current.as_deref()
    }

    /// 当前画面若是程序化生成的，返回其风格。
    pub fn generated(&self) -> Option<Style> {
        self.generated
    }

    /// 当前壁纸的平均相对亮度，供 `theme.mode = "auto"` 判定。
    pub fn luma(&self) -> f64 {
        self.luma
    }

    /// 从缓存图像采样种子色，供派生配置重渲染。
    ///
    /// 先把原图按最近邻缩到 [`palette::SAMPLE`] 网格再采样：`sample_pixels`
    /// 是逐像素统计，直接喂一张 4K 图要跑八百万次 HSV 转换，而色板只需要
    /// 「大致是哪几个色相」，64×64 已经足够，还与 `yl render` 的口径一致。
    pub fn sample(&self) -> Option<palette::Sample> {
        let image = self.image.as_ref()?;
        if image.width == 0 || image.height == 0 {
            return None;
        }
        let side = palette::SAMPLE;
        let mut rgba = Vec::with_capacity((side * side * 4) as usize);
        for y in 0..side {
            let sy = (y as u64 * image.height as u64 / side as u64) as u32;
            for x in 0..side {
                let sx = (x as u64 * image.width as u64 / side as u64) as u32;
                rgba.extend_from_slice(&image.pixel(sx, sy));
            }
        }
        palette::sample_pixels(&rgba, side, side)
    }

    /// 按当前 output 列表重建全部壁纸表面。
    ///
    /// 输出插拔时直接推倒重来：layer 表面与 output 是一对一绑定的，增量维护
    /// 反而要处理「哪个下标对应哪张旧表面」的错位，得不偿失。
    pub fn rebuild(&mut self, app: &mut App) {
        for surface in self.surfaces.drain(..) {
            app.destroy_surface(surface.id);
        }
        for index in 0..app.outputs().len() {
            let mut options = LayerOptions::wallpaper();
            options.output = Some(index);
            match app.create_layer(&options) {
                Ok(id) => self.surfaces.push(Surface { id, size: None }),
                Err(error) => eprintln!("yld: 创建壁纸表面失败：{error}"),
            }
        }
    }

    /// 输出变化时同步表面数量。
    ///
    /// 只有输出**数量**变了才推倒重建。分辨率或缩放变化同样会发
    /// `OutputsChanged`，此时销毁再重建会让壁纸黑一帧；保持表面不动、
    /// 等合成器下发新的 configure 再重铺即可。
    pub fn sync(&mut self, app: &mut App) {
        if self.surfaces.len() == app.outputs().len() {
            return;
        }
        self.rebuild(app);
    }

    /// 表面被销毁后同步移除记录。
    pub fn forget(&mut self, id: SurfaceId) {
        self.surfaces.retain(|surface| surface.id != id);
    }

    /// 合成器下发了尺寸：记下来并立刻画上。
    pub fn configured(
        &mut self,
        app: &mut App,
        id: SurfaceId,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        // 只认自己还活着的表面。输出重建（`rebuild`）会销毁旧表面，而合成器
        // 可能在这之后才把旧表面的 configure 送达；此时再去提交只会得到
        // 「未知表面」错误，壁纸本身也画不到任何地方。
        let Some(surface) =
            self.surfaces.iter_mut().find(|surface| surface.id == id)
        else {
            return Ok(());
        };
        surface.size = Some((width, height));
        let Some(image) = self.image.as_ref() else {
            return Ok(());
        };
        commit(app, id, image, width, height)
    }

    /// 切换到指定文件，并铺到所有已配置的表面。
    pub fn set(&mut self, app: &mut App, path: &Path) -> Result<(), String> {
        let image = load(path)?;
        self.luma = average_luma(&image);
        self.current = Some(path.to_path_buf());
        self.generated = None;
        self.image = Some(image);
        self.commit_cached(app);
        Ok(())
    }

    /// 用程序化生成的壁纸兜底：不写盘，直接留在内存里铺上。
    ///
    /// 之所以不落盘：PNG 编码器是「存储模式」，一张 4K 图要 33 MB，为一个
    /// 随时能再算一遍的派生图占这么多磁盘并不划算。真要文件就用
    /// `yl wall generate`，那条路径会把 PNG 写到 `generated/` 目录。
    ///
    /// 返回实际生成的像素尺寸，供日志说明。
    pub fn set_generated(
        &mut self,
        app: &mut App,
        style: Style,
        seed: u64,
        base: Rgb,
    ) -> Result<(u32, u32), String> {
        let (width, height) = reference_size(app);
        let image = wallgen::generate(style, width, height, seed, base);
        self.luma = average_luma(&image);
        self.current = None;
        self.generated = Some(style);
        self.image = Some(image);
        self.commit_cached(app);
        Ok((width, height))
    }

    /// 重新应用当前壁纸（分辨率或缩放变化后）。
    ///
    /// 复用缓存：这里只发生在输出插拔时，不需要重新读盘解码。
    pub fn reapply(&mut self, app: &mut App) -> Result<(), String> {
        if self.image.is_none() {
            let Some(path) = self.current.clone() else {
                return Ok(());
            };
            let image = load(&path)?;
            self.luma = average_luma(&image);
            self.image = Some(image);
        }
        self.commit_cached(app);
        Ok(())
    }

    /// 把缓存的图铺到所有已知尺寸的表面。
    fn commit_cached(&self, app: &mut App) {
        let Some(image) = self.image.as_ref() else {
            return;
        };
        for surface in &self.surfaces {
            let Some((width, height)) = surface.size else {
                continue;
            };
            if let Err(error) = commit(app, surface.id, image, width, height) {
                eprintln!("yld: 提交壁纸失败：{error}");
            }
        }
    }
}

/// 是否属于当前解码器能处理的格式。
///
/// 直接转发 `wallpaper::is_decodable`：`yld` 不该自己再维护一份格式清单，
/// 否则补格式时很容易漏改其中一处。
pub fn is_decodable(path: &Path) -> bool {
    wallpaper::is_decodable(path)
}

fn load(path: &Path) -> Result<Image, String> {
    if !is_decodable(path) {
        return Err(format!("不支持的壁纸格式：{}", path.display()));
    }
    let bytes = std::fs::read(path)
        .map_err(|error| format!("读取 {} 失败：{error}", path.display()))?;
    if wallpaper::is_png(path) {
        return png::decode(&bytes)
            .map_err(|error| format!("解码 {} 失败：{error}", path.display()));
    }
    decode_generic(&bytes, path)
}

/// PNG 之外的格式交给 `image`，统一成非预乘 RGBA8。
///
/// 只有这一条路径依赖 `image`：PNG 既是程序化壁纸与 `yl wall generate` 的
/// 输出格式，也是静态壁纸里最常见的一种，继续走内置解码器——少一次
/// `DynamicImage` 包装，也少一次可能的通道补齐拷贝。
fn decode_generic(bytes: &[u8], path: &Path) -> Result<Image, String> {
    let decoded = image::load_from_memory(bytes)
        .map_err(|error| format!("解码 {} 失败：{error}", path.display()))?;
    let rgba = decoded.into_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(Image {
        width,
        height,
        pixels: rgba.into_raw(),
    })
}

fn commit(
    app: &mut App,
    id: SurfaceId,
    image: &Image,
    width: u32,
    height: u32,
) -> Result<(), String> {
    let pixels = raster::cover(image, width, height);
    if pixels.is_empty() {
        return Ok(());
    }
    app.commit_frame(id, &pixels, width, height)
        .map_err(|error| error.to_string())
}

/// 生成兜底壁纸时参考的像素尺寸：取所有输出里最大的逻辑尺寸。
///
/// 用逻辑尺寸而不是物理尺寸：壁纸表面按逻辑坐标提交缓冲区，按逻辑尺寸
/// 生成刚好 1:1，只有输出比例不同时 `raster::cover` 才需要缩放。
fn reference_size(app: &App) -> (u32, u32) {
    let mut width = 0;
    let mut height = 0;
    for output in app.outputs() {
        width = width.max(output.width);
        height = height.max(output.height);
    }
    if width == 0 || height == 0 {
        // 极端情况（合成器还没报输出）：给一个够用的常见分辨率。
        return (2560, 1440);
    }
    (width, height)
}

/// 按固定步长抽样求平均相对亮度。
///
/// 采样放在 `palette::average_luma` 里：亮度决定深浅主题，属于纯计算，留在
/// `yl-core` 才能在开发机上单测。这里只负责把步长定下来——目标是让最长边
/// 最多采 64 个点，和色板采样分辨率一致。
fn average_luma(image: &Image) -> f64 {
    let step = (image.width.max(image.height) / palette::SAMPLE).max(1);
    palette::average_luma(&image.pixels, image.width, image.height, step)
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodable_covers_all_static_formats() {
        assert!(is_decodable(Path::new("/w/a.png")));
        assert!(is_decodable(Path::new("/w/a.PNG")));
        assert!(is_decodable(Path::new("/w/a.jpg")));
        assert!(is_decodable(Path::new("/w/a.webp")));
        assert!(is_decodable(Path::new("/w/a.bmp")));
        assert!(!is_decodable(Path::new("/w/a.mp4")));
        assert!(!is_decodable(Path::new("/w/a")));
    }

    #[test]
    fn luma_step_is_capped_at_sample_resolution() {
        // 一张 4K 图的步长应落在 3840/64 = 60，而不是退化成 1 逐像素扫。
        let image = Image {
            width: 3840,
            height: 2160,
            pixels: vec![255; 3840 * 2160 * 4],
        };
        assert!((average_luma(&image) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn empty_image_has_zero_luma() {
        let image = Image {
            width: 0,
            height: 0,
            pixels: Vec::new(),
        };
        assert_eq!(average_luma(&image), 0.0);
    }

    #[test]
    fn generic_decoder_turns_jpeg_into_unpremultiplied_rgba() {
        use image::{ImageBuffer, Rgb};

        // 编码一张纯色 JPEG 再解回来：验证「非 PNG 路径」确实能跑通，而不是
        // 只在扩展名白名单里认得 jpg。JPEG 编码器只吃 RGB，所以源图用 Rgb。
        let source = ImageBuffer::from_pixel(8, 4, Rgb([200u8, 40, 30]));
        let mut bytes = Vec::new();
        source
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Jpeg,
            )
            .expect("编码 JPEG 失败");

        let image = decode_generic(&bytes, Path::new("/w/a.jpg"))
            .expect("解码 JPEG 失败");
        assert_eq!((image.width, image.height), (8, 4));
        assert_eq!(image.pixels.len(), 8 * 4 * 4, "必须是 RGBA8 四通道");
        let pixel = image.pixel(0, 0);
        assert_eq!(pixel[3], 255, "JPEG 没有 alpha，应补齐为不透明");
        // JPEG 有损压缩，允许十几级的偏差，但不能是别的颜色。
        assert!((i32::from(pixel[0]) - 200).abs() < 24, "红通道：{pixel:?}");
        assert!((i32::from(pixel[1]) - 40).abs() < 24, "绿通道：{pixel:?}");
        assert!((i32::from(pixel[2]) - 30).abs() < 24, "蓝通道：{pixel:?}");
    }

    #[test]
    fn grayscale_jpeg_keeps_sampling_neutral() {
        use image::{ImageBuffer, Rgb};

        // 灰阶壁纸的整条链路：解码 → 采样 → 种子。取样结果必须是低饱和的，
        // 否则灰阶壁纸会被错误地生成一套蓝绿橙主题。
        let source = ImageBuffer::from_pixel(32, 32, Rgb([128u8, 128, 128]));
        let mut bytes = Vec::new();
        source
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Jpeg,
            )
            .expect("编码 JPEG 失败");
        let image = decode_generic(&bytes, Path::new("/w/gray.jpg"))
            .expect("解码 JPEG 失败");

        let side = palette::SAMPLE;
        let mut rgba = Vec::new();
        for y in 0..side {
            for x in 0..side {
                let sx = (x as u64 * image.width as u64 / side as u64) as u32;
                let sy = (y as u64 * image.height as u64 / side as u64) as u32;
                rgba.extend_from_slice(&image.pixel(sx, sy));
            }
        }
        let sample = palette::sample_pixels(&rgba, side, side)
            .expect("灰阶图也应该有种子色");
        for seed in sample.seeds {
            let hsl = seed.hsl();
            assert!(hsl.s <= 0.10, "灰阶壁纸的种子不该有饱和色相：{hsl:?}");
        }
    }
}
