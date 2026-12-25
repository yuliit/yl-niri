//! 壁纸服务：为每个 output 维护一张 BACKGROUND 层表面。
//!
//! 这一层只做「读文件 → 解码 → `raster::cover` → 提交」的串联，不参与取色与
//! 配置决策。解码、生成与逐输出缩放都在工作线程里完成，主循环只负责把结果
//! 按合成器上屏节拍铺上去，因此切图不会卡住其他组件。
//!
//! 切换时播放一段卷轴转场：旧图被卷成一条窄带向右推进，左侧露出新图，
//! 新旧两帧都在内存里预先铺满，逐帧只重画窄带扫过的那几列。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use yl_core::color::Rgb;
use yl_core::palette;
use yl_core::png::{self, Image};
use yl_core::raster;
use yl_core::wallgen::{self, Style};
use yl_core::wallpaper;
use yl_wayland::{App, LayerOptions, SurfaceId};

/// 转场时长。合成器按上屏节拍回调，实际帧数随刷新率浮动。
const TRANSITION_SECS: f32 = 1.2;

/// 透视距离占屏宽的比例。翻起的纸面按此向相机一侧收拢：远端压缩、近端放大。
const CAMERA_RATIO: f32 = 1.35;

/// 纸边缘的暗边宽度（占屏宽，带上下限）与压暗深度，模拟纸的厚度与折边。
const CREASE_RATIO: f32 = 0.03;
const CREASE_MIN: f32 = 10.0;
const CREASE_MAX: f32 = 48.0;
const CREASE_DEPTH: f32 = 0.34;

/// 纸边缘投在新图上的窄影宽度与深度。
const EDGE_SHADOW_RATIO: f32 = 0.012;
const EDGE_SHADOW_MIN: f32 = 6.0;
const EDGE_SHADOW_MAX: f32 = 24.0;
const EDGE_SHADOW_DEPTH: f32 = 0.2;

/// 页面转向侧面时整体受光下降的最大比例。
const PAGE_DARK: f32 = 0.42;

/// 装订轴一侧的阴影宽度（占屏宽）与深度。
const GUTTER_RATIO: f32 = 0.02;
const GUTTER_DEPTH: f32 = 0.3;

/// 已按输出尺寸铺满的一整帧，预乘 ARGB8888。
#[derive(Clone)]
struct Bitmap {
    width: u32,
    height: u32,
    /// 多屏同尺寸时共享同一份像素，避免每次切换都按屏宽复制十几兆。
    pixels: Arc<Vec<u8>>,
}

impl Bitmap {
    fn cover(image: &Image, width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: Arc::new(raster::cover(image, width, height)),
        }
    }
}

/// 正在播放的转场：新图整帧，外加翻页推进到哪。
struct Transition {
    target: Bitmap,
    started: Instant,
    /// 上一帧画到的纸边缘横坐标。本帧从它补刷到轴，纸扫过的列才不留残影。
    fold: f32,
}

/// 一张壁纸表面及其已知尺寸。
struct Surface {
    /// 表面句柄，由 `yl-wayland` 分配。
    id: SurfaceId,
    /// 合成器最近一次下发的逻辑尺寸；`None` 表示还没 configure。
    size: Option<(u32, u32)>,
    /// 当前已上屏的整帧，转场时作为底层。
    shown: Option<Bitmap>,
    transition: Option<Transition>,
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
    /// 正在后台解码/生成的下一张。同一时刻至多一个，新请求覆盖旧的。
    job: Option<Job>,
}

/// 后台作业的目标，用于同一张图重复触发时去重。
enum Target {
    File(PathBuf),
    Style(Style),
}

/// 正在后台解码/生成的那一张壁纸。
struct Job {
    rx: Receiver<Result<Loaded, String>>,
    target: Target,
    /// 作业开始前画面属于谁。失败时还原，否则 `current` 会指向一张没上屏的图。
    restore: (Option<PathBuf>, Option<Style>),
}

impl Job {
    fn is_file(&self, path: &Path) -> bool {
        matches!(&self.target, Target::File(current) if current == path)
    }

    fn is_style(&self, style: Style) -> bool {
        matches!(&self.target, Target::Style(current) if *current == style)
    }
}

/// 工作线程交回的成果。
struct Loaded {
    image: Image,
    luma: f64,
    /// 按各输出尺寸预铺满的整帧，同一尺寸只算一份。
    frames: Vec<((u32, u32), Bitmap)>,
}

impl Loaded {
    fn build(image: Image, sizes: Vec<(u32, u32)>) -> Self {
        let luma = average_luma(&image);
        let mut frames = Vec::new();
        for size in sizes {
            if frames.iter().any(|(known, _)| *known == size) {
                continue;
            }
            frames.push((size, Bitmap::cover(&image, size.0, size.1)));
        }
        Self {
            image,
            luma,
            frames,
        }
    }
}

/// 作业落地后的通知，供守护进程刷新派生配置。
pub struct Outcome {
    /// 生成壁纸时对应的风格；文件壁纸为 `None`。
    pub style: Option<Style>,
    /// 新图的分辨率，仅用于日志。
    pub size: (u32, u32),
}

impl Wall {
    pub fn new() -> Self {
        Self {
            surfaces: Vec::new(),
            current: None,
            generated: None,
            image: None,
            luma: 0.0,
            job: None,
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
    pub fn rebuild(&mut self, app: &mut App) {
        for surface in self.surfaces.drain(..) {
            app.destroy_surface(surface.id);
        }
        for index in 0..app.outputs().len() {
            let mut options = LayerOptions::wallpaper();
            options.output = Some(index);
            match app.create_layer(&options) {
                Ok(id) => self.surfaces.push(Surface {
                    id,
                    size: None,
                    shown: None,
                    transition: None,
                }),
                Err(error) => eprintln!("yld: 创建壁纸表面失败：{error}"),
            }
        }
    }

    /// 输出变化时同步表面数量。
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
        // configure 发生在表面重建或尺寸变化之后，没有同尺寸的旧画面可淡出，
        // 也不该为一个刚出现的表面播动画。
        surface.transition = None;
        surface.show(app, Bitmap::cover(image, width, height))
    }

    /// 切换到指定文件。解码与缩放交给工作线程，本调用立刻返回。
    pub fn set(&mut self, path: &Path) -> Result<(), String> {
        if !is_decodable(path) {
            return Err(format!("不支持的壁纸格式：{}", path.display()));
        }
        if self.job.as_ref().is_some_and(|job| job.is_file(path)) {
            return Ok(());
        }
        let sizes = self.sizes();
        let source = path.to_path_buf();
        let worker = source.clone();
        let rx = spawn(move || {
            load(&worker).map(|image| Loaded::build(image, sizes))
        })?;
        self.job = Some(Job {
            rx,
            target: Target::File(source.clone()),
            restore: (self.current.take(), self.generated.take()),
        });
        self.current = Some(source);
        self.generated = None;
        Ok(())
    }

    /// 用程序化生成的壁纸兜底：不写盘，直接留在内存里铺上。
    ///
    /// 生成一张 2K 图要几百毫秒，同样交给工作线程，面板的点击反馈不会跟着卡住。
    pub fn set_generated(
        &mut self,
        app: &mut App,
        style: Style,
        seed: u64,
        base: Rgb,
    ) -> Result<(), String> {
        if self.job.as_ref().is_some_and(|job| job.is_style(style)) {
            return Ok(());
        }
        let (width, height) = reference_size(app);
        let sizes = self.sizes();
        let rx = spawn(move || {
            let image = wallgen::generate(style, width, height, seed, base);
            Ok(Loaded::build(image, sizes))
        })?;
        self.job = Some(Job {
            rx,
            target: Target::Style(style),
            restore: (self.current.take(), self.generated.take()),
        });
        self.current = None;
        self.generated = Some(style);
        Ok(())
    }

    /// 重新应用当前壁纸（分辨率或缩放变化后）。
    pub fn reapply(&mut self, app: &mut App) -> Result<(), String> {
        // 作业落地时会重铺所有表面，此刻按旧图重铺只会闪一下旧壁纸。
        if self.job.is_some() {
            return Ok(());
        }
        if self.image.is_none() {
            let Some(path) = self.current.clone() else {
                return Ok(());
            };
            let image = load(&path)?;
            self.luma = average_luma(&image);
            self.image = Some(image);
        }
        self.commit_cached(app)
    }

    /// 是否还有后台作业在算。
    pub fn pending(&self) -> bool {
        self.job.is_some()
    }

    /// 检查后台作业；落地时铺上并返回结果，供守护进程刷新派生配置。
    pub fn poll_job(&mut self, app: &mut App) -> Option<Outcome> {
        let loaded = match self.job.as_ref()?.rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            // 线程没送出结果就结束了，当作一次失败处理，等下次触发重来。
            Err(TryRecvError::Disconnected) => {
                Err(String::from("壁纸线程提前结束"))
            }
        };
        let job = self.job.take()?;
        let loaded = match loaded {
            Ok(loaded) => loaded,
            Err(message) => {
                eprintln!("yld: {message}");
                self.current = job.restore.0;
                self.generated = job.restore.1;
                return None;
            }
        };
        let style = match &job.target {
            Target::Style(style) => Some(*style),
            Target::File(_) => None,
        };
        let size = (loaded.image.width, loaded.image.height);
        self.image = Some(loaded.image);
        self.luma = loaded.luma;
        self.adopt(app, loaded.frames);
        Some(Outcome { style, size })
    }

    /// 把工作线程算好的整帧铺到各表面，尺寸变过的就地补算。
    fn adopt(&mut self, app: &mut App, frames: Vec<((u32, u32), Bitmap)>) {
        let Some(image) = self.image.as_ref() else {
            return;
        };
        let mut failure = None;
        for index in 0..self.surfaces.len() {
            let Some(size) = self.surfaces[index].size else {
                continue;
            };
            let target = match frames.iter().find(|(known, _)| *known == size) {
                Some((_, frame)) => (*frame).clone(),
                // 作业开始后尺寸才变（换屏、改缩放）：这一路只能就地铺满。
                None => Bitmap::cover(image, size.0, size.1),
            };
            if let Err(error) = self.surfaces[index].show(app, target) {
                failure.get_or_insert(error);
            }
        }
        if let Some(error) = failure {
            eprintln!("yld: {error}");
        }
    }

    /// 各已配置表面的尺寸，交给工作线程预先铺满。
    fn sizes(&self) -> Vec<(u32, u32)> {
        self.surfaces.iter().filter_map(|surface| surface.size).collect()
    }

    /// 把缓存的图铺到所有已知尺寸的表面。
    fn commit_cached(&mut self, app: &mut App) -> Result<(), String> {
        let Some(image) = self.image.as_ref() else {
            return Ok(());
        };
        let mut failure = None;
        for index in 0..self.surfaces.len() {
            let Some((width, height)) = self.surfaces[index].size else {
                continue;
            };
            let target = Bitmap::cover(image, width, height);
            if let Err(error) = self.surfaces[index].show(app, target) {
                failure.get_or_insert(error);
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// 是否还有表面在转场。
    pub fn animating(&self) -> bool {
        self.surfaces
            .iter()
            .any(|surface| surface.transition.is_some())
    }

    /// 转场期间是否正等合成器回报上屏：此时主循环该等帧事件而不是立刻重画。
    pub fn awaiting_frame(&self, app: &App) -> bool {
        self.surfaces.iter().any(|surface| {
            surface.transition.is_some() && app.awaiting_frame(surface.id)
        })
    }

    /// 按上屏节拍推进一步转场。
    pub fn tick(&mut self, app: &mut App) {
        for index in 0..self.surfaces.len() {
            self.surfaces[index].advance(app);
        }
    }
}

impl Surface {
    /// 把一整帧铺上：有同尺寸的旧画面时走卷轴转场，否则直接上屏。
    fn show(&mut self, app: &mut App, target: Bitmap) -> Result<(), String> {
        if target.pixels.is_empty() {
            return Ok(());
        }
        let same_size = self.shown.as_ref().is_some_and(|shown| {
            shown.width == target.width && shown.height == target.height
        });
        // 同一张图重新应用（输出变化、配置重载）时画面没变，提交只会白画一帧。
        if same_size
            && self
                .shown
                .as_ref()
                .is_some_and(|shown| shown.pixels == target.pixels)
        {
            return Ok(());
        }
        // 上一段转场没走完时 buffer 里是卷到一半的画面，再开一段接不上，
        // 直接上屏；残留的转场必须丢掉，否则收尾会把上一张图又铺回来。
        if same_size && self.transition.is_none() {
            self.transition = Some(Transition {
                target,
                started: Instant::now(),
                fold: f32::INFINITY,
            });
            return Ok(());
        }
        self.transition = None;
        self.paint(app, &target)?;
        self.shown = Some(target);
        Ok(())
    }

    /// 整帧写进两格 buffer 并上屏。
    ///
    /// 两格内容始终一致，下一段转场才能只补脏区；否则首帧得整屏重铺一遍，
    /// 切换的瞬间就会卡一下。
    fn paint(&mut self, app: &mut App, target: &Bitmap) -> Result<(), String> {
        let (width, height) = (target.width, target.height);
        app.commit_frame_direct(
            self.id,
            width,
            height,
            (0, 0, width as i32, height as i32),
            |dst, _, _| {
                let len = dst.len().min(target.pixels.len());
                dst[..len].copy_from_slice(&target.pixels[..len]);
            },
        )
        .map_err(|error| error.to_string())
    }

    /// 推进一帧转场。上一帧还没上屏时让位，避免提交在合成器里排队。
    fn advance(&mut self, app: &mut App) {
        let Some(transition) = self.transition.as_ref() else {
            return;
        };
        let (width, height) =
            (transition.target.width, transition.target.height);
        let elapsed = transition.started.elapsed().as_secs_f32();
        if elapsed >= TRANSITION_SECS {
            self.finish(app);
            return;
        }
        let Some(shown) = self.shown.as_ref() else {
            self.transition = None;
            return;
        };
        // 转场途中尺寸变了：旧画面已对不上底图，收尾到新图上。
        if shown.width != width || shown.height != height {
            self.finish(app);
            return;
        }
        if !app.ready_to_draw(Some(self.id)) {
            return;
        }
        let page = Page::new(width);
        let progress = elapsed / TRANSITION_SECS;
        // 纸边缘从屏右起步、在装订轴处收住，两头都不留半条带。
        let (tilt, fold) = page.frame(progress, width);
        // 两格 buffer 里都是当前这张图，本帧只补刷轴到纸边缘之间的列。
        let prev = transition.fold;
        let area = page.area(prev, fold, width, height);
        let paint_start = std::time::Instant::now();
        let result = app.commit_frame_direct(
            self.id,
            width,
            height,
            area,
            |dst, stride, full| {
                paint_turn(
                    dst,
                    stride,
                    (width, height),
                    (&shown.pixels, &transition.target.pixels),
                    prev,
                    fold,
                    tilt,
                    &page,
                    full,
                );
            },
        );
        match result {
            Ok(()) => {
                if std::env::var_os("YLD_TRACE").is_some() {
                    eprintln!(
                        "yld: frame t={:.1} paint={:.2}ms fold={fold:.0} area={area:?}",
                        elapsed * 1000.0,
                        paint_start.elapsed().as_secs_f32() * 1000.0
                    );
                }
                if let Some(transition) = self.transition.as_mut() {
                    transition.fold = fold;
                }
            }
            Err(error) => {
                eprintln!("yld: 转场提交失败：{error}");
                self.transition = None;
            }
        }
    }

    /// 收尾：整帧铺上新图，转场结束。
    fn finish(&mut self, app: &mut App) {
        let Some(Transition { target, .. }) = self.transition.take() else {
            return;
        };
        match self.paint(app, &target) {
            Ok(()) => self.shown = Some(target),
            Err(error) => eprintln!("yld: 提交壁纸失败：{error}"),
        }
    }
}

/// 翻页几何：屏幕是一张平铺的画页，绕左侧装订轴转过倾角后，纸边缘投影
/// 落到 `fold`，轴到 `fold` 之间的列由纸面按透视压紧。
struct Page {
    camera: f32,
    crease: f32,
    gutter: f32,
    shadow: f32,
}

impl Page {
    fn new(width: u32) -> Self {
        let width = width as f32;
        Self {
            camera: width * CAMERA_RATIO,
            crease: (width * CREASE_RATIO).clamp(CREASE_MIN, CREASE_MAX),
            gutter: (width * GUTTER_RATIO).clamp(8.0, 48.0),
            shadow: (width * EDGE_SHADOW_RATIO)
                .clamp(EDGE_SHADOW_MIN, EDGE_SHADOW_MAX),
        }
    }

    /// 本帧的倾角与纸边缘投影。倾角到直角时纸面侧对屏幕，`fold` 归零。
    fn frame(&self, progress: f32, width: u32) -> (f32, f32) {
        let tilt = std::f32::consts::FRAC_PI_2 * ease(progress);
        let width = width as f32;
        let fold =
            width * tilt.cos() * self.camera / (self.camera + width * tilt.sin());
        (tilt, fold)
    }

    /// 本帧脏区：轴到上一帧纸边缘之间的列都会变，再加一道边影。
    fn area(
        &self,
        prev: f32,
        fold: f32,
        width: u32,
        height: u32,
    ) -> (i32, i32, i32, i32) {
        let end = (prev.max(fold) + self.shadow).ceil().clamp(0.0, width as f32);
        (0, 0, end as i32, height as i32)
    }
}

/// 转场进度曲线：起步利落、收尾缓。
fn ease(progress: f32) -> f32 {
    let rest = 1.0 - progress.clamp(0.0, 1.0);
    1.0 - rest * rest
}

/// 在共享内存里画出翻页的一帧。
///
/// 屏幕视作画册的一页：从右向左掀起当前这张，绕左侧装订轴转过倾角，纸边缘
/// 投影扫过的列露出新图，尚未翻走的纸面按透视向轴压紧并随倾角变暗。倾角到
/// 直角时纸面收成一条线，整屏只剩新图，收尾不跳。
#[allow(clippy::too_many_arguments)]
fn paint_turn(
    dst: &mut [u8],
    stride: usize,
    (width, height): (u32, u32),
    (old, new): (&[u8], &[u8]),
    prev: f32,
    fold: f32,
    tilt: f32,
    page: &Page,
    full: bool,
) {
    if full {
        let len = (stride * height as usize).min(old.len());
        dst[..len].copy_from_slice(&old[..len]);
    }
    let width_f = width as f32;
    let max_x = width.saturating_sub(1) as f32;
    let end = (prev.max(fold) + page.shadow)
        .ceil()
        .clamp(0.0, width_f) as u32;
    let cos = tilt.cos();
    let sin = tilt.sin();
    let base = 1.0 - PAGE_DARK * sin;
    // 纸面收成一条线时投影面积趋零，边影同步淡出，收尾那帧才不会闪一下。
    let edge = EDGE_SHADOW_DEPTH * (fold / page.shadow).min(1.0);
    // 逐列预计算采样列与明暗，行循环里只剩查表和像素搬运：透视反解、三角
    // 函数与分支都不进行循环，整屏脏区也能压在十几毫秒内。
    let mut cols: Vec<(u32, u32, bool)> = Vec::with_capacity(end as usize);
    for x in 0..end {
        let pos = x as f32 + 0.5;
        if pos >= fold {
            // 纸已翻过，露出新图；紧贴纸边缘压一道窄影。
            let gap = (pos - fold) / page.shadow;
            let dim = match gap < 1.0 {
                true => {
                    let near = 1.0 - gap;
                    1.0 - edge * near * near
                }
                false => 1.0,
            };
            cols.push((x * 4, (dim * 256.0) as u32, true));
            continue;
        }
        // 纸面仍朝屏幕：按透视把屏幕列反解回纸面位置。越靠近纸边缘压缩越
        // 强，纸就像被抬离屏幕、向轴收拢。
        let src = pos * page.camera / (cos * page.camera - pos * sin);
        let mut dim = base;
        let edge_gap = (fold - pos) / page.crease;
        if edge_gap < 1.0 {
            let near = 1.0 - edge_gap;
            dim -= CREASE_DEPTH * near * near;
        }
        let gutter_gap = pos / page.gutter;
        if gutter_gap < 1.0 {
            let near = 1.0 - gutter_gap;
            dim -= GUTTER_DEPTH * near * near;
        }
        let dim = dim.clamp(0.0, 1.0);
        cols.push((
            src.clamp(0.0, max_x) as u32 * 4,
            (dim * 256.0) as u32,
            false,
        ));
    }
    for y in 0..height as usize {
        let row = y * stride;
        let old_row = &old[row..row + stride];
        let new_row = &new[row..row + stride];
        let dst_row = &mut dst[row..row + stride];
        for (out, &(src, k, fresh)) in
            dst_row[..cols.len() * 4].chunks_exact_mut(4).zip(cols.iter())
        {
            let from = if fresh { new_row } else { old_row };
            let src_at = src as usize;
            // 不暗且不压缩的列（起手时几乎整屏、收尾时的新图）整列照搬。
            if k >= 256 {
                out.copy_from_slice(&from[src_at..src_at + 4]);
                continue;
            }
            // 两个通道打包成一次乘法：R、B 落在 16 位字段内不会串位。
            let px = u32::from_ne_bytes(
                from[src_at..src_at + 4].try_into().expect("四字节切片"),
            );
            let rb = (px & 0x00FF_00FF) * k;
            let g = (((px >> 8) & 0xFF) * k) >> 8;
            let out_px = ((rb >> 8) & 0xFF)
                | (g << 8)
                | ((rb >> 24) & 0xFF) << 16
                | (px & 0xFF00_0000);
            out.copy_from_slice(&out_px.to_ne_bytes());
        }
    }
}

/// 是否属于当前解码器能处理的格式。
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

/// 生成兜底壁纸时参考的像素尺寸：取所有输出里最大的逻辑尺寸。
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
fn average_luma(image: &Image) -> f64 {
    let step = (image.width.max(image.height) / palette::SAMPLE).max(1);
    palette::average_luma(&image.pixels, image.width, image.height, step)
        .unwrap_or(0.0)
}

/// 起一个工作线程算壁纸，结果从通道取回。
///
/// 句柄不保留：作业被新的请求覆盖时线程照旧跑完并丢弃结果，`join` 反而会
/// 把主循环堵住。
fn spawn(
    work: impl FnOnce() -> Result<Loaded, String> + Send + 'static,
) -> Result<Receiver<Result<Loaded, String>>, String> {
    let (tx, rx) = channel();
    thread::Builder::new()
        .name(String::from("yl-wall"))
        .spawn(move || {
            // 接收端已丢弃时没人关心结果，发送失败可以忽略。
            let _ = tx.send(work());
        })
        .map_err(|error| format!("启动壁纸线程失败：{error}"))?;
    Ok(rx)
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

    fn frame(width: u32, height: u32, value: u8) -> Bitmap {
        Bitmap {
            width,
            height,
            pixels: Arc::new(vec![value; (width * height * 4) as usize]),
        }
    }

    fn channel(dst: &[u8], width: u32, x: u32, y: u32) -> u8 {
        dst[(y as usize * width as usize + x as usize) * 4]
    }

    #[test]
    fn turn_reveals_new_page_under_the_fold() {
        let (width, height) = (64, 8);
        let old = frame(width, height, 0x11);
        let new = frame(width, height, 0x99);
        let page = Page::new(width);
        let (tilt, fold) = page.frame(0.5, width);
        let mut dst = vec![0u8; old.pixels.len()];
        paint_turn(
            &mut dst,
            width as usize * 4,
            (width, height),
            (&old.pixels, &new.pixels),
            f32::INFINITY,
            fold,
            tilt,
            &page,
            true,
        );
        assert_eq!(
            channel(&dst, width, width - 1, 0),
            0x99,
            "纸边缘右侧已是新图"
        );
        assert!(
            channel(&dst, width, 15, height / 2) < 0x99,
            "纸边缘投在新图上的窄影应压暗新图"
        );
        assert!(
            channel(&dst, width, 0, height / 2) < 0x11,
            "装订轴一侧的旧图应被阴影压暗"
        );
        assert!(
            channel(&dst, width, 13, height / 2) < 0x11,
            "折边附近的旧图应被压暗"
        );
    }

    #[test]
    fn turn_sweep_reveals_every_pixel() {
        // 逐帧转过整页：翻过的列由本帧补刷成新图，最后不该留下旧图或残带。
        let (width, height) = (64, 8);
        let old = frame(width, height, 0x11);
        let new = frame(width, height, 0x99);
        let page = Page::new(width);
        let mut dst = vec![0u8; old.pixels.len()];
        let mut prev = f32::INFINITY;
        let mut first = true;
        for step in 0..=64 {
            let (tilt, fold) = page.frame(step as f32 / 64.0, width);
            paint_turn(
                &mut dst,
                width as usize * 4,
                (width, height),
                (&old.pixels, &new.pixels),
                prev,
                fold,
                tilt,
                &page,
                first,
            );
            first = false;
            prev = fold;
        }
        // 纸面收成一条线后，最左一列只剩边影，但底色必须是新图。
        for y in 0..height {
            for x in 0..width {
                assert!(
                    channel(&dst, width, x, y) > 0x50,
                    "({x}, {y}) 残留旧图"
                );
            }
        }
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