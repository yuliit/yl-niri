//! 锁屏画面：桌面壁纸 + 翻页时钟抽屉 + 登录层。
//!
//! 画面分两层，对应交互的两个阶段：
//!
//! - **抽屉层**（`Scene::cover`）：压暗的壁纸 + 六张独立的翻页卡；
//! - **登录层**：同一张壁纸 + 头像 + 密码框，抽屉向上抽走后露出来。
//!
//! 时钟按 Fliqlo 的样式做：每一位数字是一张独立的卡片，卡片在中线处一分为
//! 二，上下两半各有明暗差和一道接缝。翻页时旧值的上半张绕中线折下去、新值
//! 的下半张接着压上来，因此六张卡可以各自独立翻。
//!
//! 两层共用一张壁纸，因为锁屏客户端拿不到合成器里的桌面内容——只有「用同样的
//! 参数重新生成」才能和桌面严丝合缝。壁纸在 [`Scene::new`] 里生成一次，直接
//! 烘进抽屉层；登录层要底图时，把抽屉层整屏铺一遍，再拿一小块纯底图盖回时钟
//! 区就是完整底图 —— 两份整屏缓冲因此只剩一份。
//!
//! 密码用圆点自己画，不依赖字体里的项目符号字形——锁屏是「最后一屏」，
//! 不能因为某个字体缺字就看不到自己敲了几个字符。

use std::f32::consts::PI;

use yl_core::generated::BarFile;
use yl_core::wallgen::{self, Style};
use yl_core::Rgb;
use yl_ui::icon;
use yl_ui::widget;
use yl_ui::{
    radius_all, Canvas, Color, Frame, Rect, Shape, TextEngine, Tokens,
    TypeRole, TypeScale,
};

use crate::flip::FlipClock;
use crate::prompt::{Prompt, Status};

/// 数字卡片宽高比（宽 / 高）。翻页卡比普通数字窄一点才像「卡片」。
const TILE_RATIO: f32 = 0.72;
/// 同一组（时 / 分 / 秒）两位数字之间的缝，以卡片高度为单位。
const PAIR_GAP: f32 = 0.08;
/// 数字与冒号之间的留白，以卡片高度为单位。
const COLON_GAP: f32 = 0.10;
/// 冒号占位宽度，以卡片高度为单位。
const COLON_SLOT: f32 = 0.18;
/// 抽屉层压暗强度：没有这层，抽屉抽走时看不出有东西在动。
const COVER_VEIL: u8 = 78;

/// 卡片投影在卡片外扩散的范围：模糊半径 26px、下移 8px，再加取整余量。
///
/// 抽屉层只有「卡片 + 这一圈投影」压在底图上，这块区域之外它与纯底图逐像素
/// 相同 —— 所以只要裁下这么一小块纯底图，就能把抽屉层还原成完整底图。
const SHADOW_MARGIN: f32 = 40.0;

const PATCH_SCALE: u32 = 2;

/// 密码框高度。
const FIELD_H: f32 = 52.0;
/// 密码圆点直径与间距。
const DOT: f32 = 9.0;
const DOT_GAP: f32 = 7.0;

/// 一帧要画的东西里「会变的」部分。
pub struct View<'a> {
    pub clock: &'a FlipClock,
    pub prompt: &'a Prompt,
    /// 登录名，用来画首字母头像与名字。
    pub user: &'a str,
    /// 抽屉上移进度：0 为完全盖住登录层，1 为完全抽走。
    pub reveal: f32,
    /// 解锁前的整屏淡出：0 为不遮，1 为全黑。
    pub fade: f32,
    /// 密码框光标的相位：`true` 为亮。由主循环按时间翻转。
    pub caret_on: bool,
}

/// 锁屏各元素的位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub bounds: Rect,
    /// 六张数字卡的外接矩形，用来算整组居中和日期位置。
    pub clock: Rect,
    pub date: Rect,
    /// 六张独立的数字卡片，按 时 时 分 分 秒 秒 排列。
    pub cards: [Rect; 6],
    pub colons: [Rect; 2],
    pub avatar: Rect,
    pub name: Rect,
    pub field: Rect,
    pub icon: Rect,
    pub field_text: Rect,
    pub hint: Rect,
}

/// 按屏幕尺寸算出各元素位置。
pub fn layout(width: u32, height: u32, scale: TypeScale) -> Layout {
    let w = width as f32;
    let h = height as f32;
    let bounds = Rect::new(0.0, 0.0, w, h);

    // 卡片按屏宽铺满到八成多，再被屏高兜住：Fliqlo 的时钟就是撑满屏幕的，
    // 卡太小既看不清翻页也浪费屏幕。窄屏上仍优先保证六个数字都放得下。
    let raw = ((w * 0.86).max(120.0) / card_span())
        .min(h * 0.34)
        .max(40.0);
    // 卡高取偶数：中线正好落在像素边界上，翻页的上下两半才不会差一个像素。
    let tile_h = (raw * 0.5).floor() * 2.0;
    let tile_w = (tile_h * TILE_RATIO).round();
    let clock_w = tile_h * card_span();
    // 日期与状态栏日期同属「日期」一档，字号跟着全桌面基准走。
    let date_h = (scale.role(TypeRole::Body) * 1.5).max(18.0);
    let gap = tile_h * 0.16;

    // 整组（时钟 + 日期）略高于屏幕中线，和 Fliqlo 的构图一致。
    let block_h = tile_h + gap + date_h;
    let top = (h * 0.46 - block_h * 0.5).max(12.0);
    let clock =
        Rect::new(((w - clock_w) * 0.5).round(), top.round(), clock_w, tile_h);

    let mut x = clock.x;
    let mut cards = [Rect::new(0.0, 0.0, tile_w, tile_h); 6];
    let mut colons = [Rect::new(0.0, 0.0, 0.0, 0.0); 2];
    for index in 0..6 {
        cards[index] = Rect::new(x.round(), clock.y, tile_w, tile_h);
        x += tile_w;
        if index % 2 == 1 && index < 5 {
            // 时 / 分、分 / 秒 之间留一段冒号位。
            x += tile_h * COLON_GAP;
            colons[index / 2] =
                Rect::new(x.round(), clock.y, tile_h * COLON_SLOT, tile_h);
            x += tile_h * (COLON_SLOT + COLON_GAP);
        } else if index % 2 == 0 {
            // 同一组两位数字之间的窄缝：翻页日历上那两片纸的间隙。
            x += tile_h * PAIR_GAP;
        }
    }

    let date = Rect::new(0.0, clock.bottom() + gap, w, date_h);

    // 登录层：头像 + 名字 + 密码框 + 提示，整组垂直居中。
    let avatar_d = (h * 0.095).clamp(56.0, 112.0);
    let field_w = (w * 0.28).clamp(232.0, 360.0).min((w - 48.0).max(120.0));
    // 用户名是登录层的标题，与各窗口页头标题同一档。
    let name_h = (scale.role(TypeRole::SectionTitle) * 1.5).max(20.0);
    let hint_h = (scale.role(TypeRole::BodySmall) * 1.7).max(14.0);
    let gap_name = 16.0;
    let gap_field = 26.0;
    let gap_hint = 12.0;
    let total =
        avatar_d + gap_name + name_h + gap_field + FIELD_H + gap_hint + hint_h;
    let top = ((h - total) * 0.5).max(12.0);

    let avatar = Rect::new((w - avatar_d) * 0.5, top, avatar_d, avatar_d);
    let name = Rect::new(0.0, avatar.bottom() + gap_name, w, name_h);
    let field = Rect::new(
        (w - field_w) * 0.5,
        name.bottom() + gap_field,
        field_w,
        FIELD_H,
    );
    let icon = Rect::new(field.x + 18.0, field.center_y() - 9.0, 18.0, 18.0);
    let text_x = icon.right() + 12.0;
    let field_text = Rect::new(
        text_x,
        field.y,
        (field.right() - 18.0 - text_x).max(0.0),
        field.h,
    );
    let hint = Rect::new(0.0, field.bottom() + gap_hint, w, hint_h);

    Layout {
        bounds,
        clock,
        date,
        cards,
        colons,
        avatar,
        name,
        field,
        icon,
        field_text,
        hint,
    }
}

/// 六张卡 + 三组组内缝 + 两个冒号位的总宽，以卡片高度为单位。
///
/// 组内缝有三处（时 / 分 / 秒 各一处），别漏了秒针那一组。
fn card_span() -> f32 {
    6.0 * TILE_RATIO + 3.0 * PAIR_GAP + 2.0 * (2.0 * COLON_GAP + COLON_SLOT)
}

/// 卡片圆角：与全桌面其它方块控件走同一条曲线，不再按高度比例另算一套。
fn card_radius(rect: Rect) -> f32 {
    widget::radius(rect.w, rect.h)
}

/// 取整到像素边界：小块按整数坐标裁、也按整数坐标贴回，才对得上每一像素。
fn integral(rect: Rect) -> Rect {
    Rect::new(
        rect.x.round(),
        rect.y.round(),
        rect.w.round().max(1.0),
        rect.h.round().max(1.0),
    )
}

/// 从画布上裁下一块，存成独立的小画布。
fn capture(source: &Canvas, rect: Rect) -> Canvas {
    let mut slot = Canvas::new(rect.w as u32, rect.h as u32);
    slot.copy_rect_from(source, rect, slot.bounds());
    slot
}

/// 把宽高削成 `factor` 的整数倍：缩小存下的块再放大回去时，才能一像素对
/// 一像素地落回原位，边界不留缝。
fn even_rect(rect: Rect, factor: u32) -> Rect {
    let factor = factor.max(1);
    let width = ((rect.w as u32) / factor).max(1) * factor;
    let height = ((rect.h as u32) / factor).max(1) * factor;
    Rect::new(rect.x, rect.y, width as f32, height as f32)
}

/// 从画布的某块区域按 `factor`×`factor` 取平均，缩成一块小画布。
///
/// 时钟区的底图是一层平滑的压暗壁纸，按 1/2 存下来肉眼分辨不出，却把这块
/// 常驻缓冲缩到四分之一。抽屉抽走时再放大回去 —— 只在那几百毫秒的动画里。
fn shrink_rect(source: &Canvas, rect: Rect, factor: u32) -> Canvas {
    let rect = integral(clamp_to_screen(rect, source.bounds()));
    let factor = factor.max(1);
    let width = ((rect.w as u32) / factor).max(1);
    let height = ((rect.h as u32) / factor).max(1);
    let mut slot = Canvas::new(width, height);
    if factor == 1 {
        slot.copy_rect_from(source, rect, slot.bounds());
        return slot;
    }
    let (sx, sy) = (rect.x as u32, rect.y as u32);
    let (sw, sh) = (source.width(), source.height());
    let src_width = sw as usize;
    let data = source.data();
    let last_x = sw.saturating_sub(1);
    let last_y = sh.saturating_sub(1);
    slot.paint_rect(slot.bounds(), |x, y| {
        let mut sum = [0u32; 4];
        for dy in 0..factor {
            let row = (sy + y as u32 * factor + dy).min(last_y) as usize;
            for dx in 0..factor {
                let col = (sx + x as u32 * factor + dx).min(last_x);
                let at = (row * src_width + col as usize) * 4;
                for (channel, value) in sum.iter_mut().enumerate() {
                    *value += u32::from(data[at + channel]);
                }
            }
        }
        let count = factor * factor;
        let average = |value: u32| (value / count).min(255) as u8;
        Some((
            Color::rgba(
                average(sum[0]),
                average(sum[1]),
                average(sum[2]),
                average(sum[3]),
            ),
            1.0,
        ))
    });
    slot
}

/// 抽屉层上「不是纯底图」的那块范围：时钟（卡片 + 冒号）连同四周的投影。
///
/// 登录层要底图时，整屏铺一遍抽屉层、再把这一块盖回去，得到的就是完整底图。
fn cover_patch_rect(layout: &Layout) -> Rect {
    let rect = integral(layout.clock.expand(SHADOW_MARGIN));
    clamp_to_screen(rect, layout.bounds)
}

/// 日期那一行的纯底图范围。
///
/// 上下各留几像素：字形在行高里居中，万一某个字体把笔画顶出行框，补画时
/// 也还盖得住。
fn date_backdrop_rect(layout: &Layout) -> Rect {
    let rect = integral(layout.date.expand(6.0));
    clamp_to_screen(rect, layout.bounds)
}

/// 把矩形裁回屏幕内：贴着屏幕边缘的元素会把留白顶到屏幕外。
fn clamp_to_screen(rect: Rect, bounds: Rect) -> Rect {
    let x0 = rect.x.max(bounds.x);
    let y0 = rect.y.max(bounds.y);
    let x1 = rect.right().min(bounds.right());
    let y1 = rect.bottom().min(bounds.bottom());
    Rect::new(x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0))
}

/// 源像素的通道顺序。
///
/// 两种壁纸来源给的字节序不一样，读错就是红蓝对调：暗色的画面上不容易
/// 察觉，可壁纸里偏蓝的那一片会整块变成暗红，看起来像锁屏换了一张图。
#[derive(Clone, Copy)]
enum Source {
    /// 直通 `R,G,B,A`：`wallgen::generate` 与 PNG 解码都是这个顺序。
    Rgba,
    /// 预乘 `B,G,R,A`：`raster::cover` 的输出，正是 `wl_shm` 的 `Argb8888`。
    PremulArgb,
}

impl Source {
    fn rgb(&self, px: &[u8]) -> (u8, u8, u8) {
        match self {
            Self::Rgba => (px[0], px[1], px[2]),
            Self::PremulArgb => (px[2], px[1], px[0]),
        }
    }
}

/// 上下两半之间的缝宽（像素）。
///
/// 只画一条线看不出「两片纸」，留出几像素的空隙才有翻页日历的分片感。
const SEAM: f32 = 4.0;

/// 在卡片中线上画缝：一道 4px 的暗缝，下沿再补一条细高光。
///
/// 卡片底与数字切片都要盖这一层，数字才会被缝切开 —— 翻页日历上的数字
/// 本来就印在两片纸上。
fn seam(canvas: &mut Canvas, rect: Rect) {
    let half = (rect.h * 0.5).round();
    let y = rect.y + half - (SEAM * 0.5).round();
    canvas.fill_rect(
        Rect::new(rect.x, y, rect.w, SEAM),
        Color::rgba(0, 0, 0, 150),
    );
    canvas.hline(
        rect.x,
        y + SEAM,
        rect.w,
        1.0,
        Color::rgba(255, 255, 255, 34),
    );
}

/// 锁屏用到的离屏图层。
///
/// 壁纸只生成一次，直接烘进抽屉层；其余拆成几块小的：
///
/// - `cover`：底图 + 卡片 + 数字拼起来的抽屉层，只有正在翻的那一位会被重画；
/// - `patch`：时钟区那一小块的纯底图。抽屉层只有在这块区域里与底图不同
///   （卡片、投影、冒号都压在上面），登录层要底图时整屏铺一遍抽屉层、再把
///   这一块盖回去就是完整底图 —— 于是不必另存一份整屏的底图副本；
/// - `cards`：每张卡自己的「底图 + 阴影 + 表面 + 接缝」，只在尺寸或主题
///   变化时重烘。六张卡的画布加起来只有卡片面积那么大，而以前这里是一整屏
///   2560×1336 的 `card_bg` —— 卡缝、卡外大片壁纸都是同一张底图，没必要为
///   每张卡再各存一整屏；
/// - `date_bg`：日期那一行的纯底图，跨天时原地补画，不必重烘整个抽屉层。
///
/// 翻页时每帧只把那一张卡的区域贴回卡片底、再贴一张预先烘好的
/// 「数字 + 卡片底」切片，其余五位原样留着。整屏 2560×1336 逐像素重画六位
/// 正是卡顿的根源；脏区裁剪之后，每帧的像素工作量只剩一张卡的零头。
pub struct Scene {
    cover: Canvas,
    /// 时钟区的纯底图小块，按 1/[`PATCH_SCALE`] 存，位置见 `patch_rect`。
    patch: Canvas,
    /// 抽屉抽走时才临时铺开的整尺寸底图小块，抽屉盖回后立刻释放。
    patch_full: Canvas,
    patch_rect: Rect,
    cards: [Canvas; 6],
    tiles: [Tile; 2],
    /// 日期行的纯底图小块，位置见 `date_rect`。
    date_bg: Canvas,
    date_rect: Rect,
    cover_stale: bool,
    date_stale: bool,
    /// 已经画在 `cover` 上的数字，用来判断哪一位需要重画。
    drawn: [u8; 6],
    /// 这一位上一帧还在翻，收尾时要补一次静止画面。
    flipping: [bool; 6],
}

/// 一张「卡片底 + 一个数字」的切片缓存。
///
/// 翻页时新旧两个数字各要一份，所以固定开两格；`value` 是已经烘进去的数字，
/// [`BLANK`] 表示这一格还没用过。`origin` 是这一格当初从哪张卡上裁下来的 ——
/// 每张卡在屏幕上的位置不同，切片因此不能互相顶替。
struct Tile {
    canvas: Canvas,
    value: u8,
    origin: (i32, i32),
}

/// 切片里还没有数字。
const BLANK: u8 = 0xFF;

impl Scene {
    /// 生成壁纸并准备好两层画布。
    ///
    /// `style` / `seed` / `base` 必须与桌面壁纸完全一致，否则抽屉抽走时会
    /// 看到「换了一张壁纸」。
    pub fn new(
        width: u32,
        height: u32,
        style: Style,
        seed: u64,
        base: Rgb,
    ) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let image = wallgen::generate(style, width, height, seed, base);
        Self::bake(
            width,
            height,
            image.width,
            image.height,
            &image.pixels,
            Source::Rgba,
        )
    }

    /// 用一张已经裁好的像素做壁纸（桌面用的是图片文件时走这条路径）。
    ///
    /// `pixels` 必须是 [`yl_core::raster::cover`] 的输出：预乘 ARGB8888，
    /// 小端机器上每像素 `B,G,R,A`。这份字节序与 `wl_shm` 一致，桌面那边
    /// 拿到就能直接提交；而画布内部是 `R,G,B,A`，读进来时必须换回来，
    /// 否则红蓝通道对调 —— 壁纸上偏蓝的那半屏会变成暗红色。
    pub fn from_cover(width: u32, height: u32, pixels: &[u8]) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        Self::bake(width, height, width, height, pixels, Source::PremulArgb)
    }

    /// 把源像素贴进抽屉层，顺手把统一压暗烘进去。
    ///
    /// 压暗只在这里做一次：每帧再叠一层半透明黑是整屏逐像素混合，
    /// 而它画出来的每个像素都一模一样 —— 纯属白烧 CPU。
    ///
    /// 壁纸直接落在 `cover` 上，不再另开一份整屏底图：抽屉层在时钟区之外
    /// 本来就是底图，只有卡片那一块需要另存（见 [`Scene::patch`]）。
    fn bake(
        width: u32,
        height: u32,
        src_width: u32,
        src_height: u32,
        pixels: &[u8],
        order: Source,
    ) -> Self {
        let mut cover = Canvas::new(width, height);
        let bounds = cover.bounds();
        let need = src_width as usize * src_height as usize * 4;
        if pixels.len() >= need {
            cover.paint_rect(bounds, |x, y| {
                let sx = (x as u32).min(src_width.saturating_sub(1));
                let sy = (y as u32).min(src_height.saturating_sub(1));
                let at = (sy as usize * src_width as usize + sx as usize) * 4;
                let px = &pixels[at..at + 4];
                let (r, g, b) = order.rgb(px);
                Some((Color::rgba(r, g, b, 255), 1.0))
            });
        }
        cover.fill_rect(bounds, Color::rgba(0, 0, 0, COVER_VEIL));
        Self {
            cover,
            patch: Canvas::new(1, 1),
            patch_full: Canvas::new(1, 1),
            patch_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            cards: std::array::from_fn(|_| Canvas::new(1, 1)),
            tiles: [
                Tile {
                    canvas: Canvas::new(1, 1),
                    value: BLANK,
                    origin: (-1, -1),
                },
                Tile {
                    canvas: Canvas::new(1, 1),
                    value: BLANK,
                    origin: (-1, -1),
                },
            ],
            date_bg: Canvas::new(1, 1),
            date_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            cover_stale: true,
            date_stale: false,
            drawn: [BLANK; 6],
            flipping: [false; 6],
        }
    }

    /// 尺寸变了：只有真的换了尺寸才重新生成壁纸。
    pub fn resized(&self, width: u32, height: u32) -> bool {
        self.cover.width() != width.max(1)
            || self.cover.height() != height.max(1)
    }

    pub fn size(&self) -> (u32, u32) {
        (self.cover.width(), self.cover.height())
    }

    /// 日期变了：只需原地补画日期那一行，抽屉层不用重烘。
    pub fn invalidate_date(&mut self) {
        self.date_stale = true;
    }

    /// 抽屉层：盖满屏幕时它本身就是屏幕内容，上传直接拿它当像素来源。
    pub fn cover(&self) -> &Canvas {
        &self.cover
    }

    fn ensure_patch_full(&mut self) {
        let width = self.patch_rect.w as u32;
        let height = self.patch_rect.h as u32;
        if width == 0 || height == 0 {
            return;
        }
        if self.patch_full.is_allocated()
            && self.patch_full.width() == width
            && self.patch_full.height() == height
        {
            return;
        }
        self.patch_full = Canvas::new(width, height);
        let dst = self.patch_full.bounds();
        self.patch_full.scaled_rect_from(
            &self.patch,
            self.patch.bounds(),
            dst,
            1.0,
        );
    }

    fn release_patch_full(&mut self) {
        self.patch_full.release();
    }

    fn sync_cover(
        &mut self,
        text: &mut TextEngine,
        tokens: &Tokens,
        scale: TypeScale,
        layout: &Layout,
        clock: &FlipClock,
    ) {
        if self.cover_stale {
            // 抽屉层此刻还是「壁纸 + 压暗」：先把时钟那一小块的纯底图缩半存下。
            // 卡片、投影、冒号接着就要压在这块区域上，而登录层要的是没被压过
            // 的底图 —— 有这一小块，整屏底图副本就不必常驻了。
            let patch_rect = even_rect(
                integral(clamp_to_screen(
                    cover_patch_rect(layout),
                    self.cover.bounds(),
                )),
                PATCH_SCALE,
            );
            self.patch = shrink_rect(&self.cover, patch_rect, PATCH_SCALE);
            self.patch_full = Canvas::new(1, 1);
            self.patch_rect = patch_rect;
            self.bake_cards(tokens, layout);
            self.cover.set_opacity(1.0);
            // 卡片周围的投影（卡缝里和卡片外那圈暗边）得留在抽屉层上：
            // 每张卡的画布只有卡片本身那么大，装不下自己外面那一圈。
            for rect in layout.cards {
                self.cover.soft_shadow(
                    rect,
                    radius_all(card_radius(rect)),
                    26.0,
                    8.0,
                    Color::rgba(0, 0, 0, 120),
                );
            }
            for (index, rect) in layout.cards.iter().enumerate() {
                self.cover.copy_rect_from(
                    &self.cards[index],
                    Rect::new(0.0, 0.0, rect.w, rect.h),
                    *rect,
                );
            }
            for colon in layout.colons {
                draw_colon(&mut self.cover, tokens, colon);
            }
            // 日期行的纯底图：投影已经落好，这里截下来，跨天时原地补画。
            let date_rect = date_backdrop_rect(layout);
            self.date_bg = capture(&self.cover, date_rect);
            self.date_rect = date_rect;
            self.paint_date(text, tokens, scale, layout, clock);
            for index in 0..6 {
                let (current, _, progress) = clock.digit(index);
                self.paint_card(
                    index,
                    layout.cards[index],
                    clock,
                    text,
                    tokens,
                );
                self.drawn[index] = current;
                self.flipping[index] = progress.is_some();
            }
            self.cover_stale = false;
            self.date_stale = false;
            return;
        }
        if self.date_stale {
            // 跨天：把日期那一行还原成底图再画新日期，抽屉层其余部分不动。
            self.cover.copy_rect_from(
                &self.date_bg,
                self.date_bg.bounds(),
                self.date_rect,
            );
            self.paint_date(text, tokens, scale, layout, clock);
            self.date_stale = false;
        }
        for index in 0..6 {
            let (current, _, progress) = clock.digit(index);
            if progress.is_none()
                && !self.flipping[index]
                && self.drawn[index] == current
            {
                continue;
            }
            self.paint_card(index, layout.cards[index], clock, text, tokens);
            self.drawn[index] = current;
            self.flipping[index] = progress.is_some();
        }
    }

    /// 画日期：`2026 年 12 月 10 日 周四`。
    fn paint_date(
        &mut self,
        text: &mut TextEngine,
        tokens: &Tokens,
        scale: TypeScale,
        layout: &Layout,
        clock: &FlipClock,
    ) {
        text.draw_centered(
            &mut self.cover,
            &clock.time().date_text(),
            layout.date,
            scale.role(TypeRole::Body),
            tokens.on_surface.with_alpha(0.82),
        );
    }

    /// 烘「卡片底」：每张卡自己的底图 + 阴影、表面、上下明暗与中线接缝。
    ///
    /// 只烘底不烘数字：翻页时才能把任意一张卡的区域整块贴回来重画。
    ///
    /// 每张卡只留卡片本身那么大一块画布，六张加起来不过几张卡的面积。卡片
    /// 外面（卡缝、卡四周）都是同一张底图，拼抽屉层时整屏铺一次就够，不必为
    /// 每张卡各存一整屏。相邻卡片的投影会越过卡缝落到这张卡上，所以每张卡的
    /// 画布里都要把六张卡的投影按同样顺序画一遍 —— 与整屏烘出来的结果逐像素
    /// 一致。
    ///
    /// 底图直接取自抽屉层：烘卡片时它还是「壁纸 + 压暗」，卡片那一块尚未被
    /// 任何东西压过 —— 省掉一份整尺寸底图副本。
    fn bake_cards(&mut self, tokens: &Tokens, layout: &Layout) {
        let Self {
            cover,
            cards,
            tiles,
            ..
        } = self;
        for (index, rect) in layout.cards.iter().enumerate() {
            let width = rect.w.round().max(1.0) as u32;
            let height = rect.h.round().max(1.0) as u32;
            let local = Rect::new(0.0, 0.0, rect.w, rect.h);
            let slot = &mut cards[index];
            if (slot.width(), slot.height()) != (width, height) {
                *slot = Canvas::new(width, height);
            }
            slot.set_opacity(1.0);
            slot.copy_rect_from(
                cover,
                Rect::new(rect.x, rect.y, rect.w, rect.h),
                local,
            );
            for other in layout.cards {
                slot.soft_shadow(
                    Rect::new(
                        other.x - rect.x,
                        other.y - rect.y,
                        other.w,
                        other.h,
                    ),
                    radius_all(card_radius(other)),
                    26.0,
                    8.0,
                    Color::rgba(0, 0, 0, 120),
                );
            }
            widget::glass(
                slot,
                local,
                card_radius(*rect),
                tokens.surface_container,
            );
            // 上下两半的明暗差 + 中线接缝：翻页日历上那道折痕。
            let half = rect.h * 0.5;
            slot.fill_rect(
                Rect::new(0.0, 0.0, rect.w, half),
                Color::rgba(0, 0, 0, 8),
            );
            slot.fill_rect(
                Rect::new(0.0, half, rect.w, half),
                Color::rgba(0, 0, 0, 26),
            );
            seam(slot, local);
        }
        // 卡片底换了，切片里烘的旧底也就作废。
        for tile in tiles {
            tile.value = BLANK;
        }
    }

    /// 把一张卡片恢复成「没有数字」的卡片底。
    fn restore_card(&mut self, index: usize, rect: Rect) {
        self.cover.copy_rect_from(
            &self.cards[index],
            Rect::new(0.0, 0.0, rect.w, rect.h),
            rect,
        );
    }

    /// 准备一格切片：卡片底 + 指定数字。已经烘好同一数字就直接复用。
    fn ensure_tile(
        &mut self,
        card: usize,
        slot: usize,
        value: u8,
        rect: Rect,
        text: &mut TextEngine,
        tokens: &Tokens,
    ) {
        let Self { cards, tiles, .. } = self;
        let tile = &mut tiles[slot];
        let width = rect.w.round().max(1.0) as u32;
        let height = rect.h.round().max(1.0) as u32;
        let origin = (rect.x.round() as i32, rect.y.round() as i32);
        if (tile.canvas.width(), tile.canvas.height()) != (width, height)
            || tile.origin != origin
        {
            tile.canvas = Canvas::new(width, height);
            tile.value = BLANK;
            tile.origin = origin;
        }
        if tile.value == value {
            return;
        }
        let local = Rect::new(0.0, 0.0, rect.w, rect.h);
        tile.canvas.set_opacity(1.0);
        tile.canvas.copy_rect_from(&cards[card], local, local);
        render_digit(
            &mut tile.canvas,
            text,
            value,
            rect.w,
            rect.h,
            tokens.on_surface,
        );
        seam(&mut tile.canvas, Rect::new(0.0, 0.0, rect.w, rect.h));
        tile.value = value;
    }

    /// 画一张卡：静止时整张贴，翻页时只贴卡面还没盖住的那几截。
    fn paint_card(
        &mut self,
        index: usize,
        rect: Rect,
        clock: &FlipClock,
        text: &mut TextEngine,
        tokens: &Tokens,
    ) {
        let (current, previous, progress) = clock.digit(index);
        // 卡高是偶数，中线正好落在像素边界上，上下两半各占半张。
        let half = (rect.h * 0.5).round();
        self.restore_card(index, rect);
        let Some(p) = progress else {
            self.ensure_tile(index, 0, current, rect, text, tokens);
            self.cover.copy_rect_from(
                &self.tiles[0].canvas,
                Rect::new(0.0, 0.0, rect.w, half),
                Rect::new(rect.x, rect.y, rect.w, half),
            );
            self.cover.copy_rect_from(
                &self.tiles[0].canvas,
                Rect::new(0.0, half, rect.w, half),
                Rect::new(rect.x, rect.y + half, rect.w, half),
            );
            return;
        };

        // 翻页分前后两程：卡面绕中线转，前半程旧值上半张往下折，后半程
        // 新值下半张接着往下压。两程都只贴「没被卡面盖住的那一截」，
        // 让新旧数字永远不重叠 —— 叠在一起会糊成一团。
        //
        // 可见高度：前半程按 `cos` 收（平贴 → 立起），后半程按 `sin` 涨
        // （立起 → 平贴），两程在 p=0.5 处都收敛到 0，交接时不跳。
        // 高度一律取整像素，贴图才不会因取样偏移抖一个像素。
        let (flap, rising) = if p < 0.5 {
            (half * (p * PI).cos().max(0.0), false)
        } else {
            (half * ((p - 0.5) * PI).sin().max(0.0), true)
        };
        let flap = flap.round();
        let shade = flap_shade(flap / half);

        self.ensure_tile(index, 0, current, rect, text, tokens);
        self.ensure_tile(index, 1, previous, rect, text, tokens);

        if !rising {
            // 前半程：上半张露出新值，下半张还是旧值，旧值上半张正往下折。
            let revealed = half - flap;
            if revealed > 0.0 {
                self.cover.copy_rect_from(
                    &self.tiles[0].canvas,
                    Rect::new(0.0, 0.0, rect.w, revealed),
                    Rect::new(rect.x, rect.y, rect.w, revealed),
                );
            }
            self.cover.copy_rect_from(
                &self.tiles[1].canvas,
                Rect::new(0.0, half, rect.w, half),
                Rect::new(rect.x, rect.y + half, rect.w, half),
            );
            if flap > 0.0 {
                let fold = rect.y + half - flap;
                self.cover.scaled_rows_from(
                    &self.tiles[1].canvas,
                    Rect::new(0.0, 0.0, rect.w, half),
                    Rect::new(rect.x, fold, rect.w, flap),
                    shade,
                );
                self.cover.hline(
                    rect.x,
                    fold,
                    rect.w,
                    1.0,
                    Color::rgba(0, 0, 0, 110),
                );
            }
        } else {
            // 后半程：上半张已是新值，旧值下半张只剩没被盖住的那一截。
            self.cover.copy_rect_from(
                &self.tiles[0].canvas,
                Rect::new(0.0, 0.0, rect.w, half),
                Rect::new(rect.x, rect.y, rect.w, half),
            );
            let rest = half - flap;
            if rest > 0.0 {
                self.cover.copy_rect_from(
                    &self.tiles[1].canvas,
                    Rect::new(0.0, half + flap, rect.w, rest),
                    Rect::new(rect.x, rect.y + half + flap, rect.w, rest),
                );
            }
            if flap > 0.0 {
                self.cover.scaled_rows_from(
                    &self.tiles[0].canvas,
                    Rect::new(0.0, half, rect.w, half),
                    Rect::new(rect.x, rect.y + half, rect.w, flap),
                    shade,
                );
                self.cover.hline(
                    rect.x,
                    rect.y + half + flap,
                    rect.w,
                    1.0,
                    Color::rgba(0, 0, 0, 110),
                );
            }
        }
    }
}

/// 画一帧，返回「屏幕上这一帧的像素该从哪儿取」。
///
/// 返回值是 `true` 表示合成结果在 `frame.canvas` 里（抽屉被抽走、露出了
/// 登录层，这时屏幕上是「底图 + 登录层 + 半截抽屉」三者的合成）；`false`
/// 表示屏幕要显示的就是抽屉层本身，调用方直接拿 `scene.cover` 当像素来源
/// 即可，不必再往画布上拷一份整屏。
pub fn draw(
    frame: &mut Frame,
    bar: &BarFile,
    scene: &mut Scene,
    view: &View,
) -> bool {
    let Frame {
        canvas,
        text,
        tokens,
        ..
    } = frame;
    let scale = TypeScale::from_base(bar.font_size);
    let shape = Shape::from_bar(bar.island_radius, bar.chip_radius);
    let layout = layout(canvas.width(), canvas.height(), scale);

    // 抽屉的位移：0 为完全盖住登录层，屏高为完全抽走。
    let offset = (view.reveal * layout.bounds.h).round() as i32;
    let screen_h = layout.bounds.h as i32;
    if offset < screen_h {
        scene.sync_cover(text, tokens, scale, &layout, view.clock);
    }

    if offset <= 0 {
        // 抽屉完全盖住屏幕：屏幕上要显示的就是抽屉层本身。像素来源直接
        // 是 `cover`，这块画布此刻和屏幕内容完全重复 —— 放掉它，把整屏
        // 内存还给内核；抽屉抽走时再按需分配回来。
        //
        // 这是锁屏 99% 时间里的稳态：只有正在翻的那张卡会变，上传那一侧
        // 按行指纹比对，仍然只提交那一张卡覆盖的行。
        canvas.release();
        scene.release_patch_full();
    } else {
        // 抽屉露出来了：合成要画进画布，静止期间被释放的缓冲先分配回来。
        canvas.ensure();
        scene.ensure_patch_full();

        // 1) 底图：抽屉层在时钟区之外与底图逐像素相同，所以先整屏铺一遍
        //    抽屉层，再把时钟那一小块纯底图盖回去 —— 两块拼起来就是完整的
        //    底图，登录层直接铺在上面，整屏底图副本因此不必常驻。
        canvas.copy_from(&scene.cover);
        canvas.copy_rect_from(
            &scene.patch_full,
            scene.patch_full.bounds(),
            scene.patch_rect,
        );

        // 2) 登录层：先画，抽屉会从下往上把它露出来。
        let ui_alpha = ((view.reveal - 0.12) / 0.88).clamp(0.0, 1.0);
        if ui_alpha > 0.0 {
            canvas.set_opacity(ui_alpha);
            draw_login(canvas, text, tokens, &shape, scale, &layout, view);
            canvas.set_opacity(1.0);
        }

        // 3) 抽屉层剩下的部分：只搬还在屏幕上的那几行，逐行整块拷贝。
        //    之前走 draw_layer 逐像素 alpha 混合，整屏 300 万像素每帧一次，
        //    正是「翻页卡」的主要开销。
        let visible = (screen_h - offset) as f32;
        if visible > 0.0 {
            canvas.copy_rect_from(
                &scene.cover,
                Rect::new(0.0, offset as f32, layout.bounds.w, visible),
                Rect::new(0.0, 0.0, layout.bounds.w, visible),
            );
        }

        // 4) 解锁淡出：整屏压黑再交还会话，避免直接闪回桌面。
        //    淡出只发生在登录阶段（抽屉已经抽走），合成结果就在画布上。
        if view.fade > 0.0 {
            let alpha = (view.fade * 255.0).round().clamp(0.0, 255.0) as u8;
            canvas.fill_rect(layout.bounds, Color::rgba(0, 0, 0, alpha));
        }
    }

    offset > 0
}

/// 把一位数字画进切片画布。
///
/// 画布上已经有卡片底，所以这里不清空，只叠字形。用等宽字体 + 固定字宽居中：
/// 比例字体里「1」比「8」窄得多，翻页时数字会左右跳，看起来像在抖。
fn render_digit(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    value: u8,
    width: f32,
    height: f32,
    color: Color,
) {
    // 字号同时受卡高与卡宽夹住：Fliqlo 的数字几乎顶到卡片上下沿，但左右
    // 仍留一点白；压到卡边就成了「糊满整张卡」而不是翻页日历。
    let by_height = height * 0.96;
    let ratio = (text.mono_advance(100.0) / 100.0).max(0.1);
    let by_width = (width * 0.82) / ratio;
    let size = by_height.min(by_width);
    let advance = text.mono_advance(size);
    let x = (width - advance) * 0.5;
    let baseline = (height + text.ascent(size) - text.descent(size)) * 0.5;
    text.draw_mono(canvas, &value.to_string(), x, baseline, size, color, true);
}

/// 翻页时的明暗：卡片越接近水平越暗，模拟迎光面转开。
fn flap_shade(scale: f32) -> f32 {
    0.62 + 0.38 * scale.clamp(0.0, 1.0)
}

/// 冒号：两个小圆点，跟数字一起翻页时也不会跳。
fn draw_colon(canvas: &mut Canvas, tokens: &Tokens, rect: Rect) {
    let radius = (rect.h * 0.045).max(1.5);
    let cx = rect.center_x();
    canvas.fill_circle(
        cx,
        rect.y + rect.h * 0.33,
        radius,
        tokens.on_surface.with_alpha(0.85),
    );
    canvas.fill_circle(
        cx,
        rect.y + rect.h * 0.67,
        radius,
        tokens.on_surface.with_alpha(0.85),
    );
}

/// 登录层：头像 + 名字 + 密码框 + 提示。
fn draw_login(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    _shape: &Shape,
    scale: TypeScale,
    layout: &Layout,
    view: &View,
) {
    draw_avatar(canvas, text, tokens, layout.avatar, view.user);
    text.draw_centered(
        canvas,
        view.user,
        layout.name,
        scale.role(TypeRole::SectionTitle),
        tokens.on_surface,
    );

    // 认证失败时整块输入区左右抖，头像与名字保持不动。
    let shake = view.prompt.shake_offset();
    let field = Rect::new(
        layout.field.x + shake,
        layout.field.y,
        layout.field.w,
        layout.field.h,
    );
    // 密码框与设置、文件管理器的搜索框同一档：整桌面只有一套输入框语言，
    // 圆角由控件自身宽高按 [`widget::radius`] 算出，锁屏不再单独用一颗药丸。
    widget::glass(
        canvas,
        field,
        widget::radius(field.w, field.h),
        tokens.surface_container,
    );
    let icon = Rect::new(
        layout.icon.x + shake,
        layout.icon.y,
        layout.icon.w,
        layout.icon.h,
    );
    icon::lock(canvas, icon, tokens.on_surface_variant);

    let field_text = Rect::new(
        layout.field_text.x + shake,
        layout.field_text.y,
        layout.field_text.w,
        layout.field_text.h,
    );
    draw_password(canvas, text, tokens, scale, field, field_text, view);

    let hint = Rect::new(
        layout.hint.x + shake,
        layout.hint.y,
        layout.hint.w,
        layout.hint.h,
    );
    draw_hint(canvas, text, tokens, scale, hint, view.prompt);
}

/// 首字母圆形头像：系统里没有 `~/.face`，用主色圆 + 首字母代替。
fn draw_avatar(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    rect: Rect,
    user: &str,
) {
    let radius = rect.w * 0.5;
    let (cx, cy) = rect.center();
    canvas.fill_circle(cx, cy, radius, tokens.primary.with_alpha(0.92));
    canvas.fill_ring(
        cx,
        cy,
        radius,
        radius + 2.0,
        tokens.on_surface.with_alpha(0.16),
    );
    let initial = user
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string());
    text.draw_centered(
        canvas,
        &initial,
        rect,
        widget::avatar_initial_size(radius),
        tokens.on_primary,
    );
}

/// 密码框内容：空时画光标 + 占位文字，有内容时画圆点。
fn draw_password(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    scale: TypeScale,
    field: Rect,
    field_text: Rect,
    view: &View,
) {
    let prompt = view.prompt;
    let center_y = field.center_y();
    if prompt.is_empty() {
        text.draw_ellipsized(
            canvas,
            "输入密码",
            field_text,
            scale.role(TypeRole::Body),
            tokens.on_surface_variant.with_alpha(0.55),
        );
        // 空密码时画一根竖条光标，并按主循环给的相位闪烁：静态竖条和
        // 装饰性分隔线在视觉上分不出来，闪烁才是「这里可以打字」的信号。
        // 等认证结果时不画，避免让人以为还能继续输入。
        if view.caret_on && !prompt.is_checking() {
            let caret = Rect::new(field_text.x, center_y - 10.0, 2.0, 20.0);
            canvas.fill_rounded_rect(caret, radius_all(1.0), tokens.primary);
        }
        return;
    }

    let step = DOT + DOT_GAP;
    let fits = ((field_text.w + DOT_GAP) / step).floor().max(1.0) as usize;
    let shown = prompt.len().min(fits);
    let mut x = field_text.x + DOT * 0.5;
    for _ in 0..shown {
        canvas.fill_circle(x, center_y, DOT * 0.5, tokens.on_surface);
        x += step;
    }
    if prompt.len() > shown {
        let more =
            Rect::new(x, field.y, (field.right() - x - 8.0).max(0.0), field.h);
        text.draw_centered(
            canvas,
            "…",
            more,
            scale.role(TypeRole::Body),
            tokens.on_surface_variant,
        );
    }
}

fn draw_hint(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    scale: TypeScale,
    hint: Rect,
    prompt: &Prompt,
) {
    let (message, color) = match prompt.status() {
        Status::Idle => (
            "输入密码后按回车解锁".to_string(),
            tokens.on_surface_variant,
        ),
        Status::Checking => {
            ("正在验证…".to_string(), tokens.on_surface_variant)
        }
        Status::Failed(reason) => (reason.clone(), tokens.error),
    };
    text.draw_centered(
        canvas,
        &message,
        hint,
        scale.role(TypeRole::BodySmall),
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Clock;
    use yl_ui::text_engine_for;

    fn frame(width: u32, height: u32) -> Frame {
        let bar = yl_ui::load_bar();
        let tokens = Tokens::from_bar(&bar.colors);
        Frame::new(width, height, tokens, text_engine_for(&bar.font))
    }

    fn scene(width: u32, height: u32) -> Scene {
        Scene::new(
            width,
            height,
            Style::Dune,
            wallgen::DEFAULT_SEED,
            Rgb::new(118, 169, 250),
        )
    }

    fn view<'a>(
        clock: &'a FlipClock,
        prompt: &'a Prompt,
        reveal: f32,
    ) -> View<'a> {
        View {
            clock,
            prompt,
            user: "abc",
            reveal,
            fade: 0.0,
            caret_on: true,
        }
    }

    fn scale() -> TypeScale {
        TypeScale::from_base(yl_ui::load_bar().font_size)
    }

    #[test]
    fn card_stays_inside_bounds() {
        for (width, height) in
            [(1280, 720), (1920, 1080), (800, 600), (320, 240)]
        {
            let layout = layout(width, height, scale());
            assert!(layout.clock.x >= 0.0, "{width}×{height} 时钟左边越界");
            assert!(
                layout.clock.right() <= width as f32,
                "{width}×{height} 时钟右边越界"
            );
            assert!(
                layout.clock.bottom() <= height as f32,
                "{width}×{height} 时钟底边越界"
            );
            assert!(layout.field_text.w >= 0.0);
            assert!(layout.hint.bottom() <= height as f32);
        }
    }

    #[test]
    fn card_is_horizontally_centered() {
        let layout = layout(1280, 720, scale());
        let left = layout.cards[0].x;
        let right = 1280.0 - layout.cards[5].right();
        assert!((left - right).abs() <= 3.0, "时钟应水平居中");
    }

    #[test]
    fn digits_are_ordered_left_to_right() {
        let layout = layout(1280, 720, scale());
        for index in 1..6 {
            assert!(
                layout.cards[index].x > layout.cards[index - 1].right(),
                "第 {index} 位必须在前一位右边"
            );
        }
        assert!(layout.colons[0].x > layout.cards[1].right());
        assert!(layout.colons[1].x > layout.cards[3].right());
    }

    #[test]
    fn cards_are_individual_tiles() {
        let layout = layout(1280, 720, scale());
        for index in 1..6 {
            assert!(
                layout.cards[index].x - layout.cards[index - 1].right() >= 4.0,
                "相邻两位之间必须有缝，才看得出是独立卡片"
            );
        }
        // 中线落在像素边界上，翻页时上下两半才对得齐。
        assert_eq!(layout.cards[0].h % 2.0, 0.0);
    }

    #[test]
    fn locked_screen_is_opaque() {
        let mut frame = frame(640, 480);
        let bar = yl_ui::load_bar();
        let clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let prompt = Prompt::default();
        let mut scene = scene(640, 480);
        // 抽屉盖满屏幕时屏幕内容就是抽屉层，画布会被释放掉。
        assert!(!draw(
            &mut frame,
            &bar,
            &mut scene,
            &view(&clock, &prompt, 0.0)
        ));
        assert_eq!(scene.cover().pixel(1, 1)[3], 255, "锁屏底色必须不透明");
    }

    #[test]
    fn reveal_swaps_cover_for_login_layer() {
        let mut frame = frame(640, 480);
        let bar = yl_ui::load_bar();
        let clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let prompt = Prompt::default();
        let mut scene = scene(640, 480);
        let layout = layout(640, 480, scale());

        assert!(!draw(
            &mut frame,
            &bar,
            &mut scene,
            &view(&clock, &prompt, 0.0)
        ));
        let locked = scene.cover().pixel(
            layout.avatar.center_x() as u32,
            layout.avatar.center_y() as u32,
        );

        assert!(draw(
            &mut frame,
            &bar,
            &mut scene,
            &view(&clock, &prompt, 1.0)
        ));
        let login = frame.canvas.pixel(
            layout.avatar.center_x() as u32,
            layout.avatar.center_y() as u32,
        );
        assert_ne!(locked, login, "抽屉抽走后头像必须露出来");
        assert_eq!(login[3], 255, "头像必须是不透明的实心圆");
    }

    /// 登录层的底图是「抽屉层整屏 + 时钟区纯底图小块」拼出来的，必须和壁纸
    /// 基本一致 —— 拼错就是卡片、投影留在登录层上。
    #[test]
    fn login_backdrop_is_pure_wallpaper() {
        let (width, height) = (640, 480);
        let bar = yl_ui::load_bar();
        let clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let prompt = Prompt::default();
        let mut frame = frame(width, height);
        let mut scene = scene(width, height);
        draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
        draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 1.0));

        // 同一组参数新建的场景还没画卡片，抽屉层里就是「壁纸 + 压暗」本身。
        let reference = self::scene(width, height);
        let wallpaper = |x: u32, y: u32| reference.cover.pixel(x, y);

        let layout = layout(width, height, scale());
        // 时钟区里（第一张卡正中）：抽屉层上是卡片，登录层上必须是壁纸。
        // 小块底图按 1/2 存、用到时再放大，允许一点重采样误差，但绝不能
        // 是卡片本身的亮色。
        let (cx, cy) = layout.cards[0].center();
        let backdrop = frame.canvas.pixel(cx as u32, cy as u32);
        let pure = wallpaper(cx as u32, cy as u32);
        let off = backdrop[..3]
            .iter()
            .zip(pure[..3].iter())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(off <= 4, "卡片区没还原成底图：{backdrop:?} / {pure:?}");
        // 整块时钟区的底图都是「1/2 缩小再放大」拼回来的，网格采样确认它
        // 处处都接近壁纸本身；登录层的头像 / 名字 / 密码框压在这块区域上，
        // 采样时跳过。
        let patch = scene.patch_rect;
        let mut worst = 0u8;
        let mut y = patch.y as u32 + 4;
        while y < (patch.bottom() as u32).saturating_sub(4) {
            let mut x = patch.x as u32 + 4;
            while x < (patch.right() as u32).saturating_sub(4) {
                let covered =
                    [layout.avatar, layout.name, layout.field, layout.hint]
                        .iter()
                        .any(|rect| {
                            rect.expand(10.0).contains(x as f32, y as f32)
                        });
                if !covered {
                    let got = frame.canvas.pixel(x, y);
                    let want = wallpaper(x, y);
                    let delta = got[..3]
                        .iter()
                        .zip(want[..3].iter())
                        .map(|(a, b)| a.abs_diff(*b))
                        .max()
                        .unwrap();
                    worst = worst.max(delta);
                }
                x += 16;
            }
            y += 16;
        }
        // 阈值放在 12：壁纸自带的颗粒纹理在 1/2 采样后必然丢一点，最多十来个
        // 灰阶；而真正的错位（卡片、投影留在登录层上）会差到上百。
        assert!(worst <= 12, "时钟区底图有重采样痕迹：偏差 {worst}");
        // 时钟区外：本来就是底图，拼装不该动它。
        let (ox, oy) = (4, 4);
        assert_eq!(frame.canvas.pixel(ox, oy), wallpaper(ox, oy));
    }

    #[test]
    fn dots_track_password_length() {
        let bar = yl_ui::load_bar();
        let clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let empty = Prompt::default();
        let mut typed = Prompt::default();
        for ch in ['a', 'b', 'c'] {
            typed.push(ch);
        }
        let mut blank_frame = frame(1280, 720);
        let mut typed_frame = frame(1280, 720);
        let mut blank_scene = scene(1280, 720);
        let mut typed_scene = scene(1280, 720);
        draw(
            &mut blank_frame,
            &bar,
            &mut blank_scene,
            &view(&clock, &empty, 1.0),
        );
        draw(
            &mut typed_frame,
            &bar,
            &mut typed_scene,
            &view(&clock, &typed, 1.0),
        );

        // 与「空密码」那一帧逐像素比对：同参数的帧差异才只来自圆点。
        let layout = layout(1280, 720, scale());
        let row = layout.field_text.center_y() as u32;
        let left = layout.field_text.x as u32;
        let right = layout.field_text.right() as u32;
        let mut dots = 0;
        for x in left..right {
            if blank_frame.canvas.pixel(x, row)
                != typed_frame.canvas.pixel(x, row)
            {
                dots += 1;
            }
        }
        let width = DOT * 3.0 + DOT_GAP * 2.0;
        assert!(
            (dots as f32) >= width * 0.8 && (dots as f32) <= width * 1.2,
            "三个圆点应占约 {width} 像素宽，实际 {dots}"
        );
    }

    #[test]
    fn failed_status_paints_message() {
        let mut frame = frame(640, 480);
        let bar = yl_ui::load_bar();
        let clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let mut prompt = Prompt::default();
        prompt.fail("密码错误");
        let mut scene = scene(640, 480);
        draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 1.0));
        let layout = layout(640, 480, scale());
        let row = layout.hint.center_y() as u32;
        let changed = (layout.hint.x as u32..layout.hint.right() as u32)
            .any(|x| frame.canvas.pixel(x, row)[3] > 0);
        assert!(changed, "失败提示必须落在提示行上");
    }

    #[test]
    fn cover_is_rebaked_only_when_time_changes() {
        let mut frame = frame(320, 240);
        let bar = yl_ui::load_bar();
        let mut clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let prompt = Prompt::default();
        let mut scene = scene(320, 240);
        draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
        assert!(!scene.cover_stale);

        // 时间没动：抽屉层保持烘好的样子
        draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
        assert!(!scene.cover_stale);

        // 秒变了：那一位必须重画，但抽屉层不必整块重烘
        let next = Clock::from_epoch_seconds(1);
        clock.set_time(next);
        draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
        assert!(!scene.cover_stale);
        assert!(!scene.date_stale);
    }

    #[test]
    fn fade_paints_black_over_everything() {
        let mut frame = frame(320, 240);
        let bar = yl_ui::load_bar();
        let clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let prompt = Prompt::default();
        let mut scene = scene(320, 240);
        let mut view = view(&clock, &prompt, 1.0);
        view.fade = 1.0;
        draw(&mut frame, &bar, &mut scene, &view);
        assert_eq!(frame.canvas.pixel(10, 10), [0, 0, 0, 255], "全黑");
    }

    /// 翻到一半时，上半张必须是新数字、下半张还是旧数字 —— 这是「看得出在
    /// 翻页」的判据：两半不是同一个数字，才像翻页日历。
    #[test]
    fn flip_midpoint_shows_new_top_and_old_bottom() {
        let bar = yl_ui::load_bar();
        let prompt = Prompt::default();
        let (width, height) = (640, 480);
        let layout = layout(width, height, scale());
        let card = layout.cards[5];
        let half = card.h * 0.5;

        // 旧数字：00:00:00
        let mut old = frame(width, height);
        let mut scene_old = scene(width, height);
        let clock_old = FlipClock::new(Clock::from_epoch_seconds(0));
        draw(
            &mut old,
            &bar,
            &mut scene_old,
            &view(&clock_old, &prompt, 0.0),
        );

        // 新数字：00:00:01（直接以新时间起步，不带翻转）
        let mut new = frame(width, height);
        let mut scene_new = scene(width, height);
        let clock_new = FlipClock::new(Clock::from_epoch_seconds(1));
        draw(
            &mut new,
            &bar,
            &mut scene_new,
            &view(&clock_new, &prompt, 0.0),
        );

        // 翻到正中间
        let mut flip = frame(width, height);
        let mut scene_flip = scene(width, height);
        let mut clock_flip = FlipClock::new(Clock::from_epoch_seconds(0));
        clock_flip.set_time(Clock::from_epoch_seconds(1));
        // 翻到正中间：时长取翻转令牌的一半，换档后依然正好停在折页中点。
        clock_flip.advance(crate::flip::FLIP_MS as f32 / 2.0);
        let (_, _, progress) = clock_flip.digit(5);
        assert!(progress.is_some(), "秒位应该正在翻");
        draw(
            &mut flip,
            &bar,
            &mut scene_flip,
            &view(&clock_flip, &prompt, 0.0),
        );

        // 逐像素比对整张卡：上半张要跟「新数字」一致，下半张要跟「旧数字」
        // 一致。只比对新旧确实不同的像素，避免拿两边都一样的卡底凑数。
        // 抽屉盖满屏幕时屏幕内容就是抽屉层本身，所以比的是 `cover`。
        let cover_old = scene_old.cover();
        let cover_new = scene_new.cover();
        let cover_flip = scene_flip.cover();
        let x0 = card.x.round() as u32;
        let x1 = (card.x + card.w).round() as u32;
        let y0 = card.y.round() as u32;
        let y1 = (card.y + card.h).round() as u32;
        let mid = (card.y + half).round() as u32;
        let (mut upper_diff, mut lower_diff) = (0, 0);
        for y in y0..y1 {
            for x in x0..x1 {
                let old_px = cover_old.pixel(x, y);
                let new_px = cover_new.pixel(x, y);
                if old_px == new_px {
                    continue;
                }
                let got = cover_flip.pixel(x, y);
                if y < mid {
                    upper_diff += 1;
                    assert_eq!(got, new_px, "上半张 ({x},{y}) 应已换成新数字");
                } else {
                    lower_diff += 1;
                    assert_eq!(got, old_px, "下半张 ({x},{y}) 应还是旧数字");
                }
            }
        }
        assert!(upper_diff > 0, "上半张应有新旧不同的像素可供比对");
        assert!(lower_diff > 0, "下半张应有新旧不同的像素可供比对");
    }

    /// 图片壁纸走 `raster::cover`，字节序是预乘 `B,G,R,A`；读错就是红蓝对调。
    #[test]
    fn file_wallpaper_keeps_channel_order() {
        let (width, height) = (64, 48);
        // 纯蓝的预乘 ARGB：B=255，R=0。
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        for px in pixels.chunks_exact_mut(4) {
            px.copy_from_slice(&[255, 0, 0, 255]);
        }
        let mut scene = Scene::from_cover(width, height, &pixels);
        let mut frame = frame(width, height);
        let bar = yl_ui::load_bar();
        let clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let prompt = Prompt::default();
        draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
        // 左上角落在卡片外，看到的就是压暗后的壁纸本身（抽屉层即屏幕内容）。
        let px = scene.cover().pixel(1, 1);
        assert!(
            px[2] > px[0],
            "壁纸是蓝的，锁屏上也必须是蓝的（否则就是暗红）：{px:?}"
        );
    }

    /// 两种壁纸来源必须画出同一张图：内置风格直接给 RGBA，图片文件经
    /// `raster::cover` 给预乘 ARGB，通道顺序读错就会在这里露馅。
    #[test]
    fn generated_and_file_wallpaper_paint_the_same_colors() {
        let (width, height) = (96u32, 64u32);
        let base = Rgb::new(118, 169, 250);
        let image = wallgen::generate(
            Style::Dune,
            width,
            height,
            wallgen::DEFAULT_SEED,
            base,
        );
        let generated =
            Scene::new(width, height, Style::Dune, wallgen::DEFAULT_SEED, base);
        let covered = yl_core::raster::cover(&image, width, height);
        let file = Scene::from_cover(width, height, &covered);
        for (x, y) in [(1, 1), (width / 2, 1), (1, height - 2)] {
            let a = generated.cover.pixel(x, y);
            let b = file.cover.pixel(x, y);
            for channel in 0..3 {
                assert!(
                    a[channel].abs_diff(b[channel]) <= 1,
                    "({x},{y}) 两种壁纸来源画出了不同颜色：{a:?} vs {b:?}"
                );
            }
        }
    }

    /// 抽屉全遮时直接把抽屉层贴到屏幕上，因此它必须整块不透明。
    #[test]
    fn cover_layer_is_opaque() {
        let (width, height) = (640, 480);
        let mut scene = scene(width, height);
        let mut frame = frame(width, height);
        let bar = yl_ui::load_bar();
        let clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let prompt = Prompt::default();
        draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
        for (x, y) in [(0, 0), (width - 1, 0), (0, height - 1)] {
            assert_eq!(
                scene.cover.pixel(x, y)[3],
                255,
                "抽屉层 ({x},{y}) 处不透明"
            );
        }
    }

    /// 帧耗时探针：翻页时每帧只重画正在翻的那张卡。
    ///
    /// 手动跑：`cargo test -p yl-lock perf_probe -- --ignored --nocapture`
    #[test]
    #[ignore = "手动跑，看翻页帧耗时"]
    fn perf_probe() {
        let (w, h) = (2560u32, 1315u32);
        let bar = yl_ui::load_bar();
        let mut frame = frame(w, h);
        let mut scene = scene(w, h);
        let mut clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let prompt = Prompt::default();
        let mut pixels = Vec::new();
        let mut upload = yl_ui::paint::FrameUpload::new();
        let stride = w as usize * 4;

        draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
        scene.cover().to_argb8888_premultiplied_into(&mut pixels);

        clock.set_time(Clock::from_epoch_seconds(1));
        let mut worst = 0.0f64;
        let mut paint_ms = 0.0f64;
        let mut conv_ms = 0.0f64;
        let mut area = Rect::new(0.0, 0.0, 0.0, 0.0);
        let start = std::time::Instant::now();
        for _ in 0..20 {
            let tick = std::time::Instant::now();
            draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
            paint_ms += tick.elapsed().as_secs_f64();
            let tick = std::time::Instant::now();
            if let Some(dirty) = upload.dirty(scene.cover()) {
                upload.paint(scene.cover(), &mut pixels, stride, dirty, false);
                area = dirty;
            }
            conv_ms += tick.elapsed().as_secs_f64();
            worst = worst.max(start.elapsed().as_secs_f64());
            clock.advance(16.0);
        }
        let avg = start.elapsed().as_secs_f64() / 20.0;
        println!(
            "翻页帧：平均 {:.2}ms（绘制 {:.2}ms + 转换 {:.2}ms），最差 {:.2}ms，脏区 {area:?}",
            avg * 1000.0,
            paint_ms / 20.0 * 1000.0,
            conv_ms / 20.0 * 1000.0,
            worst * 1000.0
        );
    }

    /// 共享内存写入方式对比：逐行搬 vs 整行搬。
    #[test]
    #[ignore]
    fn io_probe() {
        use std::io::{Seek, SeekFrom, Write};
        let (w, h) = (2560usize, 1315usize);
        let stride = w * 4;
        let frame = stride * h;
        let path = std::env::temp_dir().join("yl-io-probe.bin");
        let mut file = std::fs::File::create(&path).unwrap();
        file.set_len((frame * 2) as u64).unwrap();
        let pixels = vec![7u8; frame];
        let card = Rect::new(600.0, 300.0, 340.0, 470.0);
        let (x, y) = (card.x as usize, card.y as usize);
        let (cw, ch) = (card.w as usize, card.h as usize);

        let start = std::time::Instant::now();
        for _ in 0..20 {
            for slot in 0..2 {
                let base = slot * frame;
                let bytes = cw * 4;
                for row in y..y + ch {
                    let from = (row * w + x) * 4;
                    let to = (base + row * stride + x * 4) as u64;
                    file.seek(SeekFrom::Start(to)).unwrap();
                    file.write_all(&pixels[from..from + bytes]).unwrap();
                }
            }
        }
        let rows = start.elapsed().as_secs_f64() / 20.0 * 1000.0;

        let start = std::time::Instant::now();
        for _ in 0..20 {
            for slot in 0..2 {
                let to = (slot * frame + y * stride) as u64;
                file.seek(SeekFrom::Start(to)).unwrap();
                file.write_all(&pixels[y * stride..(y + ch) * stride])
                    .unwrap();
            }
        }
        let full = start.elapsed().as_secs_f64() / 20.0 * 1000.0;
        let _ = std::fs::remove_file(&path);
        println!("共享内存写入：逐行 {rows:.2}ms/帧，整行 {full:.2}ms/帧");
    }

    /// 与 `app` 一样按绘制结果挑像素来源，交给行指纹比对。
    fn commit_area(
        frame: &Frame,
        scene: &Scene,
        composited: bool,
        upload: &mut yl_ui::paint::FrameUpload,
    ) -> Option<Rect> {
        let source = match composited {
            true => &frame.canvas,
            false => scene.cover(),
        };
        upload.dirty(source)
    }

    /// 锁屏静止时屏幕上一块像素都不该变：不重绘、不转换、不上传。
    #[test]
    fn steady_frame_reports_no_damage() {
        let (width, height) = (640, 480);
        let bar = yl_ui::load_bar();
        let mut frame = frame(width, height);
        let mut scene = scene(width, height);
        let mut clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let prompt = Prompt::default();
        let mut upload = yl_ui::paint::FrameUpload::new();

        // 首帧必须整屏铺一次：屏幕缓冲里还是空的。
        let composited =
            draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
        assert_eq!(
            commit_area(&frame, &scene, composited, &mut upload),
            Some(Rect::new(0.0, 0.0, width as f32, height as f32)),
            "首帧必须整屏贴抽屉层"
        );

        // 让所有翻页动画跑完，再画一帧把收尾的静止画面补上。
        clock.advance(1000.0);
        let composited =
            draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
        commit_area(&frame, &scene, composited, &mut upload);

        // 之后什么都没变：脏区为空，调用方据此跳过提交。
        let composited =
            draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
        assert!(
            commit_area(&frame, &scene, composited, &mut upload).is_none(),
            "静止帧不该有任何脏区"
        );
    }

    /// 翻页帧的脏区必须只覆盖正在翻的那张卡，不能退回整屏。
    #[test]
    fn flipping_frame_only_touches_one_card() {
        let (width, height) = (640, 480);
        let bar = yl_ui::load_bar();
        let mut frame = frame(width, height);
        let mut scene = scene(width, height);
        let mut clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let prompt = Prompt::default();
        let layout = layout(width, height, scale());
        let card = layout.cards[5];
        let mut upload = yl_ui::paint::FrameUpload::new();

        let composited =
            draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
        commit_area(&frame, &scene, composited, &mut upload);

        clock.set_time(Clock::from_epoch_seconds(1));
        clock.advance(96.0);
        let composited =
            draw(&mut frame, &bar, &mut scene, &view(&clock, &prompt, 0.0));
        let area = commit_area(&frame, &scene, composited, &mut upload)
            .expect("翻页必须有脏区");
        // 脏区精确到整行，所以横向总是整屏宽；纵向必须落在正在翻的那张卡里。
        assert!(
            area.y >= card.y - 1.0 && area.bottom() <= card.bottom() + 1.0,
            "翻页脏区 {area:?} 必须落在秒位卡片 {card:?} 的纵向范围内"
        );
        assert!(
            area.h < height as f32 * 0.5,
            "翻页脏区 {area:?} 不该扩散到半屏"
        );
    }

    /// 完整走一遍 `app` 的提交管线：画一帧、按行指纹找脏区、把脏区写进
    /// 共享内存映射的模拟缓冲。
    fn show(
        frame: &mut Frame,
        bar: &BarFile,
        scene: &mut Scene,
        upload: &mut yl_ui::paint::FrameUpload,
        screen: &mut [u8],
        view: &View,
    ) {
        let composited = draw(frame, bar, scene, view);
        let source = match composited {
            true => &frame.canvas,
            false => scene.cover(),
        };
        let stride = frame.canvas.width() as usize * 4;
        if let Some(area) = upload.dirty(source) {
            upload.paint(source, screen, stride, area, false);
        }
    }

    /// 抽屉抽走后合回来时，屏幕上必须整屏回到抽屉层，登录层不能有残留。
    ///
    /// 脏区由行指纹算出，未必是「整屏一块」，但只要逐像素对得上就说明
    /// 增量提交没有漏行——这比断言脏区形状更贴近真正要保证的东西。
    #[test]
    fn cover_comes_back_without_login_leftovers() {
        let (width, height) = (640, 480);
        let bar = yl_ui::load_bar();
        let mut frame = frame(width, height);
        let mut scene = scene(width, height);
        let clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let prompt = Prompt::default();
        let mut upload = yl_ui::paint::FrameUpload::new();
        let mut screen = vec![0u8; width as usize * 4 * height as usize];

        for reveal in [0.0, 0.5, 0.0] {
            show(
                &mut frame,
                &bar,
                &mut scene,
                &mut upload,
                &mut screen,
                &view(&clock, &prompt, reveal),
            );
        }

        let expected = scene.cover().to_argb8888_premultiplied();
        assert_eq!(
            screen, expected,
            "抽屉合上后屏幕必须整屏回到抽屉层，登录层不能残留"
        );
    }

    /// 静止锁屏时画布像素缓冲必须被释放：屏幕上那份就是抽屉层本身，
    /// 再留一份整屏副本纯属重复。抽屉抽走后要能按需分配回来。
    #[test]
    fn idle_cover_releases_the_composite_canvas() {
        let (width, height) = (320, 240);
        let bar = yl_ui::load_bar();
        let mut frame = frame(width, height);
        let mut scene = scene(width, height);
        let clock = FlipClock::new(Clock::from_epoch_seconds(0));
        let prompt = Prompt::default();

        assert!(!draw(
            &mut frame,
            &bar,
            &mut scene,
            &view(&clock, &prompt, 0.0)
        ));
        assert!(
            !frame.canvas.is_allocated(),
            "抽屉盖满屏幕时不该留着整屏合成缓冲"
        );
        assert_eq!(frame.canvas.width(), width);
        assert_eq!(frame.canvas.height(), height);

        // 抽屉抽走：画布要重新分配出来，登录层才画得进去。
        assert!(draw(
            &mut frame,
            &bar,
            &mut scene,
            &view(&clock, &prompt, 1.0)
        ));
        assert!(frame.canvas.is_allocated(), "抽走抽屉后必须分配回画布");
    }
}
