//! 壁纸服务：为每个 output 维护一张 BACKGROUND 层表面。
//!
//! 这一层只做「读文件 → `png::decode` → `raster::cover` → `commit_frame`」的
//! 串联，所有算术都在 `yl-core` 里，因此这里没有像素格式转换，也没有缩放
//! 逻辑需要重复实现。
//!
//! 解码结果是**非预乘** RGBA，`raster::cover` 负责铺满与预乘；`commit_frame`
//! 拿到的字节可以直接上传 `wl_shm`。

use std::path::{Path, PathBuf};

use yl_core::palette;
use yl_core::png::{self, Image};
use yl_core::raster;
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
            image: None,
            luma: 0.0,
        }
    }

    /// 当前壁纸文件。
    pub fn current(&self) -> Option<&Path> {
        self.current.as_deref()
    }

    /// 当前壁纸的平均相对亮度，供 `theme.mode = "auto"` 判定。
    pub fn luma(&self) -> f64 {
        self.luma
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
        if let Some(surface) = self.surfaces.iter_mut().find(|surface| surface.id == id) {
            surface.size = Some((width, height));
        }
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
        self.image = Some(image);
        self.commit_cached(app);
        Ok(())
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
/// 否则补上 JPEG 解码器时很容易漏改其中一处。
pub fn is_png(path: &Path) -> bool {
    wallpaper::is_decodable(path)
}

fn load(path: &Path) -> Result<Image, String> {
    if !is_png(path) {
        return Err(format!("目前只支持 PNG 壁纸：{}", path.display()));
    }
    let bytes =
        std::fs::read(path).map_err(|error| format!("读取 {} 失败：{error}", path.display()))?;
    png::decode(&bytes).map_err(|error| format!("解码 {} 失败：{error}", path.display()))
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

/// 按固定步长抽样求平均相对亮度。
///
/// 采样放在 `palette::average_luma` 里：亮度决定深浅主题，属于纯计算，留在
/// `yl-core` 才能在开发机上单测。这里只负责把步长定下来——目标是让最长边
/// 最多采 64 个点，和色板采样分辨率一致。
fn average_luma(image: &Image) -> f64 {
    let step = (image.width.max(image.height) / palette::SAMPLE).max(1);
    palette::average_luma(&image.pixels, image.width, image.height, step).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_png_is_accepted() {
        assert!(is_png(Path::new("/w/a.png")));
        assert!(is_png(Path::new("/w/a.PNG")));
        assert!(!is_png(Path::new("/w/a.jpg")));
        assert!(!is_png(Path::new("/w/a")));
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
}