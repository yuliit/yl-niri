//! 程序化壁纸：用纯算术画出简约风格壁纸。
//!
//! 与 `raster` 一样只做算术：不读盘、不碰 Wayland，因此可以在任何平台单测。
//! `yld` 把结果留在内存里直接铺上；`yl wall generate` 复用同一条链路，额外
//! 把结果编码成 PNG 落盘，方便用户挑一张留着用。
//!
//! 设计取向是「安静」：低饱和、少元素、没有贴图。桌面背景不能抢内容，所以
//! 每种风格都由少数几个颜色与平滑函数构成，靠大范围渐变出层次，最后叠一层
//! 极轻的抖动噪点把 8 位渐变的色阶打散。
//!
//! 结果只由 `(风格, 尺寸, seed, 基准色)` 决定：同一组输入在任何机器上都得到
//! 同一张图。这让「换个 seed 再来一张」可复现，也让测试能逐字节断言。

use serde::{Deserialize, Serialize};

use crate::color::{Hsl, Rgb};
use crate::png::Image;

/// 守护兜底时使用的种子。
///
/// 固定值保证每次启动画出的都是同一张图——桌面不该因为重启一次就换个样子。
/// 想看别的花样就换 seed：`yl wall generate --seed 42`。
pub const DEFAULT_SEED: u64 = 0x1A_2B_3C_4D;

/// 单边像素上限。
///
/// 再大也不会更清晰，只会把生成时间与内存按平方放大，顺手挡住手滑传入的
/// 天文数字尺寸。
pub const MAX_SIDE: u32 = 8192;

/// 内置风格。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// 极光：深色底 + 几团大范围柔光。
    #[default]
    Aurora,
    /// 暮色：自上而下的天光渐变 + 一枚低悬的日晕。
    Dusk,
    /// 网格：极细的经纬线加一枚柔光，秩序感最强。
    Grid,
    /// 色块：几块不等分的矩形拼贴，每块内部有轻微对角渐变。
    Blocks,
    /// 沙丘：几层缓慢起伏的色带。
    Dune,
    /// 雾林：夜色里几重松影一层层隐进雾中，最安静的一张。
    Mist,
    /// 深海：光柱从水面斜插下来，鲨鱼横着游过，鱼群穿过光柱，水底压着岩层。
    DeepSea,
    /// 月夜河流：月亮挂在远山之上，河流从山口流下来，两岸是树影。
    RiverNight,

    /// 冬日小镇：2D 横版游戏的取景——两道山脊压在天边，山脚铺开一片雪原，
    /// 一条小溪从山口蜿蜒到画面底边，把小镇分成左右两岸；岸上散着几栋压雪的
    /// 房子，小路从底边绕上来，在溪上架一小段木桥。
    Winter,
}

impl Style {
    /// 全部风格，供命令行列出可选值。
    pub const ALL: [Style; 9] = [
        Style::Aurora,
        Style::Dusk,
        Style::Grid,
        Style::Blocks,
        Style::Dune,
        Style::Mist,
        Style::DeepSea,
        Style::RiverNight,
        Style::Winter,
    ];

    /// 配置与命令行里使用的字面量。
    pub fn name(self) -> &'static str {
        match self {
            Style::Aurora => "aurora",
            Style::Dusk => "dusk",
            Style::Grid => "grid",
            Style::Blocks => "blocks",
            Style::Dune => "dune",
            Style::Mist => "mist",
            Style::DeepSea => "deepsea",
            Style::RiverNight => "rivernight",
            Style::Winter => "winter",
        }
    }

    /// 壁纸菜单与状态栏上显示的中文名。
    pub fn label(self) -> &'static str {
        match self {
            Style::Aurora => "极光",
            Style::Dusk => "暮色",
            Style::Grid => "网格",
            Style::Blocks => "色块",
            Style::Dune => "沙丘",
            Style::Mist => "雾林",
            Style::DeepSea => "深海",
            Style::RiverNight => "月夜河流",
            Style::Winter => "冬日小镇",
        }
    }

    /// 解析字面量，大小写不敏感。
    pub fn parse(text: &str) -> Option<Self> {
        let lower = text.trim().to_ascii_lowercase();
        Style::ALL.into_iter().find(|style| style.name() == lower)
    }
}

/// 浮点颜色，逐通道 0..255。
///
/// 用浮点而不是 `u8`：渐变要在插值之后再取整一次，逐像素取整会把渐变切成
/// 一层层台阶。
#[derive(Clone, Copy)]
struct RgbF {
    r: f32,
    g: f32,
    b: f32,
}

impl RgbF {
    fn of(rgb: Rgb) -> Self {
        Self {
            r: rgb.r as f32,
            g: rgb.g as f32,
            b: rgb.b as f32,
        }
    }

    /// 用 HSL 描述颜色，比逐通道猜数值直观得多。
    fn hsl(h: f64, s: f64, l: f64) -> Self {
        Self::of(Hsl { h, s, l }.to_rgb())
    }

    /// 线性插值，`t` 夹到 0..1。
    fn mix(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }

    /// 叠加：`self + other * k`。柔光用加法比插值更接近真实叠加。
    fn over(self, other: Self, k: f32) -> Self {
        Self {
            r: self.r + other.r * k,
            g: self.g + other.g * k,
            b: self.b + other.b * k,
        }
    }
}

/// 一团圆形柔光。
struct Glow {
    color: RgbF,
    /// 圆心，相对画布宽高的比例。
    cx: f32,
    cy: f32,
    /// 半径，单位是像素。
    radius: f32,
    strength: f32,
}

/// 生成一张壁纸。
///
/// `base` 是基准色（一般取主题种子色），只有色相被用上：整套配色都由它的
/// 色相按固定角度旋转得到，因此生成的壁纸和桌面主题是一家的。
pub fn generate(
    style: Style,
    width: u32,
    height: u32,
    seed: u64,
    base: Rgb,
) -> Image {
    let width = width.min(MAX_SIDE);
    let height = height.min(MAX_SIDE);
    let mut image = Image {
        width,
        height,
        pixels: vec![0; width as usize * height as usize * 4],
    };
    if width == 0 || height == 0 {
        return image;
    }

    let hue = base.hsl().h;
    match style {
        Style::Aurora => aurora(&mut image, hue, seed),
        Style::Dusk => dusk(&mut image, hue, seed),
        Style::Grid => grid(&mut image, hue, seed),
        Style::Blocks => blocks(&mut image, hue, seed),
        Style::Dune => dune(&mut image, hue, seed),
        Style::Mist => mist_forest(&mut image, hue, seed),
        Style::DeepSea => deep_sea(&mut image, hue, seed),
        Style::RiverNight => river_night(&mut image, hue, seed),
        Style::Winter => winter(&mut image, hue, seed),
    }
    image
}

/// 叠加发光：把 `color` 乘以强度后直接加到已有像素上。
///
/// 极光、星光这类东西是「发光」而不是「覆盖」，叠在夜色上只会变亮，
/// 不会像 `blend` 那样被底色往回拉。
fn add(image: &mut Image, x: u32, y: u32, color: RgbF, k: f32) {
    if k <= 0.0 {
        return;
    }
    let index = (y as usize * image.width as usize + x as usize) * 4;
    let channel = |value: u8, boost: f32| {
        (value as f32 + boost * k).clamp(0.0, 255.0).round() as u8
    };
    image.pixels[index] = channel(image.pixels[index], color.r);
    image.pixels[index + 1] = channel(image.pixels[index + 1], color.g);
    image.pixels[index + 2] = channel(image.pixels[index + 2], color.b);
}

/// 极光：几道竖起的极光帘幕挂在星空下，帘底最亮、往上转青紫，
/// 前景是一道几乎全黑的山脊剪影。
///
/// 真实极光是竖立的帘幕而不是一团光斑：帘子沿高度左右摆动，
/// 横向是窄核心加两侧柔光，纵向从底边向上指数衰减；
/// 帘内再叠一层高频竖纹，才有一丝一丝的丝缕感。
fn aurora(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tau = std::f32::consts::TAU;
    let tint = (hue - 210.0) * 0.05;

    // 夜空：天顶近黑，贴地平线泛出一点靛蓝，极光才有地方衬着。
    let sky_top = RgbF::hsl(232.0 + tint, 0.44, 0.014);
    let sky_low = RgbF::hsl(212.0 + tint, 0.36, 0.072);
    let star = RgbF::hsl(206.0 + tint, 0.16, 0.400);

    // 极光按真实发光光谱取色：低空氧原子发绿，往上偏青，帘顶混一点紫。
    let low = RgbF::hsl(146.0 + tint, 0.62, 0.340);
    let mid = RgbF::hsl(170.0 + tint, 0.50, 0.250);
    let high = RgbF::hsl(266.0 + tint, 0.48, 0.190);
    let glow = RgbF::hsl(118.0 + tint, 0.22, 0.480);

    let ridge_far = RgbF::hsl(228.0 + tint, 0.28, 0.040);
    let ridge_near = RgbF::hsl(232.0 + tint, 0.24, 0.030);

    struct Curtain {
        cx: f32,
        amp: f32,
        freq: f32,
        phase: f32,
        sigma: f32,
        bottom: f32,
        len: f32,
        strength: f32,
    }

    // 四道帘幕：中段横坐标、摆幅、摆动频率、相位、半宽、下缘高度、
    // 帘长、亮度。全部由 seed 派生，同一种子永远挂在同一片天上。
    let mut curtains = Vec::with_capacity(4);
    for k in 0..4u64 {
        let slot = 500 + k * 8;
        curtains.push(Curtain {
            cx: 0.12 + rand(seed, slot) * 0.76,
            amp: 0.030 + rand(seed, slot + 1) * 0.080,
            freq: 1.1 + rand(seed, slot + 2) * 1.4,
            phase: rand(seed, slot + 3) * tau,
            sigma: 0.016 + rand(seed, slot + 4) * 0.040,
            bottom: 0.400 + rand(seed, slot + 5) * 0.200,
            len: 0.460 + rand(seed, slot + 6) * 0.220,
            strength: 0.42 + rand(seed, slot + 7) * 0.34,
        });
    }

    for y in 0..height {
        let ny = y as f32 / hf;
        let sky = sky_top.mix(sky_low, (ny / 0.74).min(1.0).powf(1.9));
        for x in 0..width {
            put(image, x, y, sky, 1.0, seed);
        }
    }

    // 星点：稀疏几颗，亮度压得低，别跟极光抢。
    for k in 0..64u64 {
        let sx = rand(seed, 700 + k) * wf;
        let sy = rand(seed, 800 + k) * hf * 0.60;
        let r = min_side * (0.0012 + rand(seed, 900 + k) * 0.0022);
        let a = 0.10 + rand(seed, 1000 + k) * 0.28;
        let x0 = (sx - r - 1.0).max(0.0) as u32;
        let x1 = (sx + r + 1.0).min(wf - 1.0) as u32;
        let y0 = (sy - r - 1.0).max(0.0) as u32;
        let y1 = (sy + r + 1.0).min(hf - 1.0) as u32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let d = ellipse(px as f32, py as f32, sx, sy, r, r);
                add(image, px, py, star, cover(d) * a);
            }
        }
    }

    for y in 0..height {
        let ny = y as f32 / hf;
        for x in 0..width {
            let nx = x as f32 / wf;
            for c in &curtains {
                // 底边不是一条水平线：横向正弦把下缘压成波浪。
                let edge = c.bottom
                    + (nx * 1.9 * tau + c.phase).sin() * 0.026
                    + (nx * 4.7 * tau + c.phase * 1.4).sin() * 0.011;
                let t = (ny - (edge - c.len)) / c.len;
                if t <= 0.0 || t >= 1.0 {
                    continue;
                }
                // 横向位置随高度摆动，帘子才是弯的。
                let cx = c.cx + c.amp * (t * c.freq * tau + c.phase).sin();
                let d = (nx - cx).abs();
                if d > c.sigma * 5.0 {
                    continue;
                }
                // 窄核心加一圈柔光：极光帘子边上总有一层弥散。
                let across = (-(d / c.sigma).powi(2)).exp()
                    + (-(d / (c.sigma * 3.2)).powi(2)).exp() * 0.30;
                // 纵向：底边最亮，往上指数衰减，帘顶化进夜色。
                let along = t.powf(1.8) * (-(1.0 - t) * 0.75).exp();
                // 丝缕：帘内一道高频竖纹，随高度缓慢错动。
                let strand = 0.42
                    + 0.58
                        * ((nx * 26.0 * tau + c.phase * 3.0 + t * 2.4).sin()
                            * 0.5
                            + 0.5)
                            .powi(2);
                let a = across * along * strand * c.strength;
                if a > 0.004 {
                    let body = ramp(&[(0.0, low), (0.55, mid), (1.0, high)], t);
                    add(image, x, y, body, a);
                }
                // 帘底再压一道亮边：极光最抓眼的就是这条下缘。
                let bottom = (-((t - 0.93) / 0.09).powi(2)).exp();
                let k = bottom * across * strand * 0.60;
                if k > 0.01 {
                    add(image, x, y, glow, k);
                }
            }
        }
    }

    // 极光的光会在低空弥散：贴地平线整片天空泛一点绿，
    // 帘子之间才不是死黑一片。
    for y in 0..((0.86 * hf) as u32) {
        let ny = y as f32 / hf;
        let k = (ny / 0.86).powf(2.4) * 0.18;
        for x in 0..width {
            add(image, x, y, low, k);
        }
    }

    // 山脊：两道正弦叠加的低频起伏，远山高、近山低，都贴着画面底部。
    let f_phase = rand(seed, 1100) * tau;
    let n_phase = rand(seed, 1101) * tau;
    let mut far = vec![0.0f32; width as usize];
    let mut near = vec![0.0f32; width as usize];
    for x in 0..width {
        let u = x as f32 / wf;
        far[x as usize] = 0.700
            + (u * 2.1 * tau + f_phase).sin() * 0.034
            + (u * 5.3 * tau + f_phase * 2.0).sin() * 0.016
            + (u * 11.0 * tau + f_phase * 3.1).sin() * 0.006;
        near[x as usize] = 0.845
            + (u * 1.6 * tau + n_phase).sin() * 0.044
            + (u * 4.1 * tau + n_phase * 1.6).sin() * 0.020
            + (u * 9.0 * tau + n_phase * 2.7).sin() * 0.007;
    }
    for x in 0..width {
        let fy = far[x as usize];
        let ny_top = near[x as usize];
        let y0 = ((fy - 0.004) * hf).max(0.0) as u32;
        let y1 = height - 1;
        for y in y0..=y1 {
            let py = y as f32 / hf;
            if py >= ny_top {
                put(image, x, y, ridge_near, 1.0, seed);
                // 近处雪坡被极光染上一层很淡的绿，不至于糊成一整块黑。
                let k = (1.0 - (py - ny_top) / 0.007).clamp(0.0, 1.0);
                blend(image, x, y, low, k * 0.18 + 0.05);
            } else if py >= fy {
                put(image, x, y, ridge_far, 1.0, seed);
                let k = (1.0 - (py - fy) / 0.006).clamp(0.0, 1.0);
                blend(image, x, y, low, k * 0.10);
            }
        }
    }

    // 前景两株松影，几乎全黑，压住画面下沿。
    let tree_color = RgbF::hsl(232.0 + tint, 0.22, 0.008);
    let tree_tip = RgbF::hsl(150.0 + tint, 0.30, 0.060);
    for (i, nx0) in [0.045f32, 0.955].iter().enumerate() {
        let h = hf * (0.26 + rand(seed, 1200 + i as u64) * 0.08);
        pine(
            image,
            nx0 * wf,
            hf * 1.06,
            h,
            tree_color,
            tree_tip,
            seed,
            1300 + i as u64 * 10,
        );
    }
}

/// 一株枯树剪影：主干略弯，五根枝条左右岔开，末端再分小杈。
///
/// 只用胶囊叠线段，远看是一棵冬天的树，近看也不会露出圆锥或圆球的痕迹。
fn bare_tree(
    image: &mut Image,
    x: f32,
    base: f32,
    height: f32,
    color: RgbF,
    seed: u64,
    slot: u64,
) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    let lean = (rand(seed, slot) - 0.5) * 0.24;
    let mut segs: Vec<(f32, f32, f32, f32, f32)> = Vec::with_capacity(16);

    // 主干分两段：下段粗、上段细，整体朝一侧微弯。
    let mid = (x + lean * height * 0.40, base - height * 0.50);
    segs.push((x, base, mid.0, mid.1, height * 0.042));
    let top = (mid.0 + lean * height * 0.35, base - height * 0.84);
    segs.push((mid.0, mid.1, top.0, top.1, height * 0.024));

    // 五根枝条：从主干中上部左右岔出，越往上越短。
    for k in 0..5u64 {
        let f = 0.38 + k as f32 * 0.11;
        let sx = x + (mid.0 - x) * f.min(1.0) + lean * height * 0.06;
        let sy = base - height * (0.40 + k as f32 * 0.10);
        let dir = if k % 2 == 0 { 1.0 } else { -1.0 };
        let ang = 0.52 + rand(seed, slot + 20 + k) * 0.46;
        let len = height * (0.30 - k as f32 * 0.032);
        let ex = sx + dir * len * ang.sin();
        let ey = sy - len * ang.cos();
        segs.push((sx, sy, ex, ey, height * 0.011));
        // 末梢再分一根小杈，剪影才不是一把扫帚。
        let bx = ex + dir * len * 0.42 * (ang * 0.45).sin();
        let by = ey - len * 0.42 * (ang * 0.45).cos();
        segs.push((ex, ey, bx, by, height * 0.007));
    }
    // 一根朝上的顶梢，树冠不至于塌下去。
    segs.push((
        top.0,
        top.1,
        top.0 + lean * height * 0.18,
        base - height * 1.04,
        height * 0.013,
    ));

    let (mut x0, mut x1) = (wf, 0.0f32);
    let (mut y0, mut y1) = (hf, 0.0f32);
    for &(ax, ay, bx, by, r) in &segs {
        x0 = x0.min(ax - r - 2.0).min(bx - r - 2.0);
        x1 = x1.max(ax + r + 2.0).max(bx + r + 2.0);
        y0 = y0.min(ay - r - 2.0).min(by - r - 2.0);
        y1 = y1.max(ay + r + 2.0).max(by + r + 2.0);
    }
    let x0 = x0.max(0.0) as u32;
    let x1 = x1.min(wf - 1.0) as u32;
    let y0 = y0.max(0.0) as u32;
    let y1 = y1.min(hf - 1.0) as u32;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let mut d = 1e3f32;
            for &(ax, ay, bx, by, r) in &segs {
                d = d.min(capsule(px as f32, py as f32, ax, ay, bx, by, r));
            }
            let a = cover(d);
            if a > 0.0 {
                blend(image, px, py, color, a);
            }
        }
    }
}

/// 暮色：太阳正落到山脊后面，天空从靛蓝一路烧到橙金，
/// 几道被夕阳从下方照亮的云横在天上，前景是两层山脊与一株枯树剪影。
///
/// 暮色的关键是「地平线那一圈暖光」：太阳本体不大，但贴地一层大范围
/// 暖光把整条地平线烘亮，云的下缘被这道光从底下打亮，山脊只剩剪影。
fn dusk(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tau = std::f32::consts::TAU;
    let tint = (hue - 210.0) * 0.06;

    // 天顶到地平线的七个色标：靛蓝→紫→玫→橙→金，明度一路抬升。
    let stops = [
        (0.00, RgbF::hsl(236.0 + tint, 0.52, 0.038)),
        (0.26, RgbF::hsl(254.0 + tint, 0.46, 0.088)),
        (0.48, RgbF::hsl(288.0 + tint, 0.38, 0.150)),
        (0.64, RgbF::hsl(320.0 + tint, 0.44, 0.215)),
        (0.78, RgbF::hsl(4.0 + tint, 0.58, 0.300)),
        (0.90, RgbF::hsl(26.0 + tint, 0.68, 0.335)),
        (1.00, RgbF::hsl(40.0 + tint, 0.58, 0.270)),
    ];

    let sun_x = 0.24 + rand(seed, 7) * 0.50;
    let sun_y = 0.700 + (rand(seed, 8) - 0.5) * 0.022;
    let sun_r = min_side * (0.026 + rand(seed, 9) * 0.010);
    let sun_core = RgbF::hsl(46.0 + tint, 0.72, 0.560);
    let sun_halo = RgbF::hsl(34.0 + tint, 0.62, 0.330);

    let cloud_dark = RgbF::hsl(272.0 + tint, 0.34, 0.042);
    let cloud_lit = RgbF::hsl(16.0 + tint, 0.50, 0.240);
    let cloud_rim = RgbF::hsl(40.0 + tint, 0.62, 0.360);

    struct Cloud {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        tilt_c: f32,
        tilt_s: f32,
        alpha: f32,
    }

    // 六道横躺的云：最后两道更薄更宽，是被夕阳拉长的高云。
    let mut clouds = Vec::with_capacity(6);
    for k in 0..6u64 {
        let slot = 300 + k * 6;
        let thin = k >= 4;
        let tilt = (rand(seed, slot + 4) - 0.5) * 0.10;
        clouds.push(Cloud {
            cx: 0.08 + rand(seed, slot) * 0.84,
            cy: 0.13 + rand(seed, slot + 1) * 0.46,
            rx: min_side
                * (0.12 + rand(seed, slot + 2) * 0.26)
                * if thin { 1.7 } else { 1.0 },
            ry: min_side
                * (0.011 + rand(seed, slot + 3) * 0.016)
                * if thin { 0.45 } else { 1.0 },
            tilt_c: tilt.cos(),
            tilt_s: tilt.sin(),
            alpha: if thin { 0.60 } else { 0.88 },
        });
    }

    for y in 0..height {
        let ny = y as f32 / hf;
        let sky = ramp(&stops, (ny / 0.80).min(1.0));
        for x in 0..width {
            let nx = x as f32 / wf;
            let mut color = sky;

            // 地平线暖光：横向铺得宽、纵向压得窄，贴着太阳那一线最亮。
            let band = (-((ny - sun_y) / 0.090).powi(2)).exp()
                * (-((nx - sun_x) / 0.46).powi(2)).exp();
            color = color.over(sun_halo, band * 0.20);
            // 太阳本体：中心亮、边缘略沉，才像一轮落日而不是一个光点。
            let dx = (nx - sun_x) * wf;
            let dy = (ny - sun_y) * hf;
            let ds = (dx * dx + dy * dy).sqrt();
            if ds < sun_r + 1.0 {
                let limb = (1.0 - (ds / sun_r).powi(4)).clamp(0.0, 1.0);
                let disc = sun_halo.mix(sun_core, 0.40 + 0.60 * limb);
                color = color.mix(disc, cover(ds - sun_r));
            }
            // 云：上缘暗、下缘被夕阳照亮，离太阳越近越亮，下缘镶一道金边。
            if ny < 0.84 {
                for c in &clouds {
                    let dx = (nx - c.cx) * wf;
                    let dy = (ny - c.cy) * hf;
                    let ux = dx * c.tilt_c + dy * c.tilt_s;
                    let uy = -dx * c.tilt_s + dy * c.tilt_c;
                    let d = ellipse(ux, uy, 0.0, 0.0, c.rx, c.ry);
                    // 云边不做硬边：往外按指数化开，云才是软的。
                    let a = if d < 0.0 {
                        1.0
                    } else {
                        (-(d / (c.ry * 0.35)).powi(2)).exp()
                    };
                    if a <= 0.0 {
                        continue;
                    }
                    let v = (uy / c.ry).clamp(-1.0, 1.0);
                    let lit = ((v + 1.0) * 0.5).powf(2.2);
                    let prox = (-((nx - sun_x) / 0.30).powi(2)).exp();
                    let body =
                        cloud_dark.mix(cloud_lit, lit * (0.25 + 0.75 * prox));
                    color = color.mix(body, a * c.alpha);
                    let rim = (-((v - 0.78) / 0.26).powi(2)).exp();
                    color = color.over(cloud_rim, a * rim * prox * 0.30);
                }
            }
            put(image, x, y, color, 1.0, seed);
        }
    }

    // 两层山脊：远山高、近山低，都是正弦叠加的低频起伏，贴着画面底部。
    let ridge_far = RgbF::hsl(268.0 + tint, 0.30, 0.058);
    let ridge_near = RgbF::hsl(276.0 + tint, 0.28, 0.024);
    let rim_warm = RgbF::hsl(24.0 + tint, 0.60, 0.280);
    let f_phase = rand(seed, 40) * tau;
    let n_phase = rand(seed, 41) * tau;

    let mut far = vec![0.0f32; width as usize];
    let mut near = vec![0.0f32; width as usize];
    for x in 0..width {
        let u = x as f32 / wf;
        far[x as usize] = 0.735
            + (u * 1.8 * tau + f_phase).sin() * 0.030
            + (u * 4.6 * tau + f_phase * 1.9).sin() * 0.014
            + (u * 10.0 * tau + f_phase * 3.0).sin() * 0.005;
        near[x as usize] = 0.830
            + (u * 1.4 * tau + n_phase).sin() * 0.038
            + (u * 3.7 * tau + n_phase * 1.7).sin() * 0.018
            + (u * 8.4 * tau + n_phase * 2.6).sin() * 0.006;
    }
    for x in 0..width {
        let fy = far[x as usize];
        let ny_top = near[x as usize];
        let y0 = ((fy - 0.004) * hf).max(0.0) as u32;
        let y1 = height - 1;
        for y in y0..=y1 {
            let py = y as f32 / hf;
            if py >= ny_top {
                put(image, x, y, ridge_near, 1.0, seed);
                // 脊线上留一道被夕阳打亮的暖边。
                let k = (1.0 - (py - ny_top) / 0.006).clamp(0.0, 1.0);
                blend(image, x, y, rim_warm, k * 0.22);
            } else if py >= fy {
                put(image, x, y, ridge_far, 1.0, seed);
                let k = (1.0 - (py - fy) / 0.005).clamp(0.0, 1.0);
                blend(image, x, y, rim_warm, k * 0.16);
            }
        }
    }

    // 山脊上一株枯树、一株小树，把空旷的地平线破一破。
    let tree_color = RgbF::hsl(272.0 + tint, 0.22, 0.007);
    let t1 = 0.28 + rand(seed, 50) * 0.40;
    let t2 = (t1 + 0.24 + rand(seed, 51) * 0.20).min(0.94);
    let base1 = near[(t1 * wf) as usize] * hf;
    let base2 = near[(t2 * wf) as usize] * hf;
    bare_tree(image, t1 * wf, base1, hf * 0.21, tree_color, seed, 500);
    bare_tree(image, t2 * wf, base2, hf * 0.13, tree_color, seed, 540);
}

fn grid(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let min_side = width.min(height) as f32;

    let top = RgbF::hsl(hue, 0.30, 0.058);
    let bottom = RgbF::hsl(hue + 14.0, 0.36, 0.100);
    let line = RgbF::hsl(hue + 8.0, 0.38, 0.220);
    let corner = RgbF::hsl(hue, 0.22, 0.030);

    // 格子数固定在一个窄区间：太少像窗框，太多会变成摩尔纹。
    let cells = 12.0 + (rand(seed, 1) * 6.0).round();
    let step = min_side / cells;
    // 线宽 1.5 像素并带软边：间距通常不是整数，硬线会粗细不一。
    let soft = (step * 0.04).max(1.5);

    let glow = Glow {
        color: RgbF::hsl(hue - 14.0, 0.42, 0.24),
        cx: 0.16 + rand(seed, 2) * 0.68,
        cy: 0.12 + rand(seed, 3) * 0.58,
        radius: min_side * 0.58,
        strength: 0.20,
    };
    let r2 = glow.radius * glow.radius;

    for y in 0..height {
        let ny = y as f32 / height as f32;
        let base = top.mix(bottom, ny);
        let vy = {
            let rest = (y as f32) % step;
            rest.min(step - rest)
        };
        for x in 0..width {
            let nx = x as f32 / width as f32;
            let vx = {
                let rest = (x as f32) % step;
                rest.min(step - rest)
            };
            // 到最近一条线的距离做软边，横竖两族取较近者。
            let on_line = ((soft - vx.min(vy)) / soft).clamp(0.0, 1.0);
            let mut color = base.mix(line, on_line * 0.40);

            let dx = (nx - glow.cx) * width as f32;
            let dy = (ny - glow.cy) * height as f32;
            let d2 = dx * dx + dy * dy;
            if d2 < r2 {
                let fade = 1.0 - d2 / r2;
                color = color.over(glow.color, fade * fade * glow.strength);
            }

            let far =
                (((nx - 0.5).powi(2) + (ny - 0.5).powi(2)) * 2.0).min(1.0);
            put(image, x, y, color.mix(corner, far * 0.35), 1.0, seed);
        }
    }
}

fn blocks(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let min_side = width.min(height) as f32;

    // 两刀切三列、一刀切两行。比例都留了余量，不会出现细长条。
    let xs = [
        0.0,
        0.26 + rand(seed, 1) * 0.12,
        0.62 + rand(seed, 2) * 0.12,
        1.0,
    ];
    let ys = [0.0, 0.30 + rand(seed, 3) * 0.40, 1.0];

    // 六块用同一色相的六个明度，像同一种纸叠出来，彼此不打架。
    //
    // 明度阶梯刻意打乱顺序：如果按 k 单调递增，整幅会变成一片沿对角线的
    // 渐变，色块边界反而被抹平了。打散之后相邻块至少差一档，边界清楚。
    let steps = [0, 2, 4, 5, 3, 1];
    let shades: Vec<RgbF> = (0..6)
        .map(|k| {
            RgbF::hsl(
                hue + 5.0 * k as f64 - 10.0,
                0.24 + 0.02 * (k % 3) as f64,
                0.062 + 0.024 * steps[k] as f64,
            )
        })
        .collect();
    let lifts: Vec<RgbF> = (0..6)
        .map(|k| {
            RgbF::hsl(
                hue + 5.0 * k as f64 - 10.0,
                0.22 + 0.02 * (k % 3) as f64,
                0.074 + 0.024 * steps[k] as f64,
            )
        })
        .collect();

    let glow = Glow {
        color: RgbF::hsl(hue - 10.0, 0.40, 0.22),
        cx: 0.18 + rand(seed, 4) * 0.64,
        cy: 0.16 + rand(seed, 5) * 0.52,
        radius: min_side * 0.80,
        // 比块间明度差还强的光会把边界糊掉，所以这里只给很轻的一层。
        strength: 0.10,
    };
    let r2 = glow.radius * glow.radius;
    let corner = RgbF::hsl(hue, 0.20, 0.030);

    for y in 0..height {
        let ny = y as f32 / height as f32;
        let row = if ny < ys[1] { 0 } else { 1 };
        let v = ((ny - ys[row]) / (ys[row + 1] - ys[row]).max(1e-6))
            .clamp(0.0, 1.0);
        for x in 0..width {
            let nx = x as f32 / width as f32;
            let col = if nx < xs[1] {
                0
            } else if nx < xs[2] {
                1
            } else {
                2
            };
            let u = ((nx - xs[col]) / (xs[col + 1] - xs[col]).max(1e-6))
                .clamp(0.0, 1.0);
            let k = row * 3 + col;

            // 对角渐变：左上最暗、右下最亮，让平铺的矩形像有光从角落打进来。
            let color = shades[k].mix(lifts[k], (u + v) * 0.30);

            let dx = (nx - glow.cx) * width as f32;
            let dy = (ny - glow.cy) * height as f32;
            let d2 = dx * dx + dy * dy;
            let color = if d2 < r2 {
                let fade = 1.0 - d2 / r2;
                color.over(glow.color, fade * fade * glow.strength)
            } else {
                color
            };

            let far =
                (((nx - 0.5).powi(2) + (ny - 0.5).powi(2)) * 2.0).min(1.0);
            put(image, x, y, color.mix(corner, far * 0.40), 1.0, seed);
        }
    }
}

fn dune(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;

    let sky_top = RgbF::hsl(hue, 0.34, 0.075);
    let sky_low = RgbF::hsl(hue + 20.0, 0.40, 0.160);

    // 四层沙丘，越靠下越近、越亮。
    let layers = 4;
    let mut boundaries: Vec<Vec<f32>> = Vec::with_capacity(layers);
    for k in 0..layers {
        let level = 0.34 + 0.16 * k as f32;
        let amplitude = 0.035 + 0.010 * k as f32;
        let frequency = 1.1 + rand(seed, 10 + k as u64 * 3) * 0.8;
        let phase = rand(seed, 11 + k as u64 * 3) * std::f32::consts::TAU;
        let ripple_phase =
            rand(seed, 12 + k as u64 * 3) * std::f32::consts::TAU;

        let mut row = Vec::with_capacity(width as usize);
        for x in 0..width {
            let u = x as f32 / width as f32;
            let wave = (u * frequency * std::f32::consts::TAU + phase).sin();
            let ripple = (u * frequency * 2.3 * std::f32::consts::TAU
                + ripple_phase)
                .sin();
            row.push(
                (level + amplitude * wave + amplitude * 0.45 * ripple)
                    * height as f32,
            );
        }
        boundaries.push(row);
    }

    let colors: Vec<RgbF> = (0..layers)
        .map(|k| {
            RgbF::hsl(
                hue + 10.0 + 6.0 * k as f64,
                0.28 + 0.03 * k as f64,
                0.110 + 0.045 * k as f64,
            )
        })
        .collect();

    for y in 0..height {
        let t = (y as f32 / height as f32).min(0.9) / 0.9;
        let sky = sky_top.mix(sky_low, t);
        for x in 0..width {
            let mut color = sky;
            for k in 0..layers {
                if (y as f32) >= boundaries[k][x as usize] {
                    color = colors[k];
                }
            }
            put(image, x, y, color, 1.0, seed);
        }
    }
}

/// 雾林：一条小溪从远山流到近处，一道小路沿着溪边蜿蜒而下，
/// 两岸是几排愈远愈淡的松影，三道横向雾带把它们层层推开。
///
/// 真实雾林的画面是「一层树、一层雾」叠出来的纵深：雾把远的树洗淡，
/// 小路和溪流一路往里收，视线才有地方落。
fn mist_forest(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tau = std::f32::consts::TAU;
    let tint = (hue - 210.0) * 0.04;

    // 天光：上方是青灰，往下压成雾白。
    let sky_top = RgbF::hsl(196.0 + tint, 0.26, 0.058);
    let sky_low = RgbF::hsl(190.0 + tint, 0.18, 0.170);
    let mist = RgbF::hsl(190.0 + tint, 0.12, 0.235);

    let hill_far = RgbF::hsl(196.0 + tint, 0.16, 0.105);

    // 四排树：远排被雾洗成灰绿，近排沉到近黑。
    let tiers: [(RgbF, RgbF, RgbF); 4] = [
        (
            RgbF::hsl(178.0 + tint, 0.18, 0.100),
            RgbF::hsl(178.0 + tint, 0.10, 0.140),
            RgbF::hsl(186.0 + tint, 0.10, 0.230),
        ),
        (
            RgbF::hsl(172.0 + tint, 0.24, 0.058),
            RgbF::hsl(172.0 + tint, 0.12, 0.105),
            RgbF::hsl(182.0 + tint, 0.10, 0.190),
        ),
        (
            RgbF::hsl(166.0 + tint, 0.28, 0.030),
            RgbF::hsl(166.0 + tint, 0.14, 0.075),
            RgbF::hsl(178.0 + tint, 0.10, 0.155),
        ),
        (
            RgbF::hsl(160.0 + tint, 0.30, 0.010),
            RgbF::hsl(160.0 + tint, 0.16, 0.055),
            RgbF::hsl(174.0 + tint, 0.12, 0.125),
        ),
    ];

    let ground = RgbF::hsl(156.0 + tint, 0.26, 0.048);
    let ground_high = RgbF::hsl(150.0 + tint, 0.22, 0.085);
    let path_far = RgbF::hsl(38.0 + tint, 0.16, 0.200);
    let path_near = RgbF::hsl(34.0 + tint, 0.20, 0.145);
    let path_edge = RgbF::hsl(70.0 + tint, 0.18, 0.120);

    // 溪水：远处灰绿、近处墨青，靠岸一圈反光。
    let water_far = RgbF::hsl(188.0 + tint, 0.20, 0.185);
    let water_near = RgbF::hsl(192.0 + tint, 0.26, 0.105);
    let water_edge = RgbF::hsl(186.0 + tint, 0.14, 0.230);

    let bank = RgbF::hsl(140.0 + tint, 0.22, 0.040);

    for y in 0..height {
        let ny = y as f32 / hf;
        let sky = sky_top.mix(sky_low, (ny / 0.52).min(1.0).powf(1.4));
        for x in 0..width {
            put(image, x, y, sky, 1.0, seed);
        }
    }

    // 雾里藏着一团天光：太阳在雾后，只在雾带上留下一片发亮的区域。
    // 远山的剪影正好压在这团光上，画面才有焦点。
    let glow_x = 0.26 + rand(seed, 62) * 0.46;
    let glow_y = 0.140 + rand(seed, 63) * 0.070;
    let glow_r = min_side * 0.36;
    let haze = RgbF::hsl(44.0 + tint, 0.26, 0.430);
    for y in 0..(0.54 * hf) as u32 {
        for x in 0..width {
            let dx = x as f32 - glow_x * wf;
            let dy = (y as f32 - glow_y * hf) * 1.5;
            let d = (dx * dx + dy * dy).sqrt();
            if d >= glow_r {
                continue;
            }
            let fade = 1.0 - d / glow_r;
            blend(image, x, y, haze, fade * fade * 0.55);
        }
    }

    // 远山：一道低缓的起伏横在画面中上部，被雾洗得很淡。
    let h_phase = rand(seed, 60) * tau;
    for x in 0..width {
        let u = x as f32 / wf;
        let top = 0.30
            + (u * 1.7 * tau + h_phase).sin() * 0.026
            + (u * 4.4 * tau + h_phase * 1.8).sin() * 0.012;
        let y0 = (top * hf).max(0.0) as u32;
        for y in y0..((0.52 * hf) as u32) {
            let py = y as f32 / hf;
            let fade = (1.0 - (py - top) / 0.20).clamp(0.0, 1.0);
            blend(image, x, y, hill_far, 0.55 + fade * 0.35);
        }
        // 山脊线一道雾白边。
        let y0 = (top * hf).max(0.0) as u32;
        for y in y0..((y0 as f32 + hf * 0.012) as u32) {
            blend(image, x, y, mist, 0.22);
        }
    }

    // 地面：从 0.55 起铺到画面底部，近处压暗。
    let g_phase = rand(seed, 61) * tau;
    for y in ((0.545 * hf) as u32)..height {
        let ny = y as f32 / hf;
        let u = ((ny - 0.545) / 0.455).clamp(0.0, 1.0);
        let ridge = 0.545 + (ny * 3.0).sin() * 0.002;
        if ny < ridge {
            continue;
        }
        let base = ground.mix(ground_high, (1.0 - u) * 0.85);
        for x in 0..width {
            let nx = x as f32 / wf;
            // 草坡的缓起伏：低频正弦轻微改明度。
            let roll = (nx * 2.2 * tau + g_phase).sin() * 0.5 + 0.5;
            put(image, x, y, base, 1.0 + roll * 0.5, seed);
        }
    }

    // 溪流：从 0.70 处靠左进来，蜿蜒向右下流到画面底部外。
    let river_pts: Vec<(f32, f32)> = vec![
        (0.400, 0.560),
        (0.462, 0.612),
        (0.404, 0.668),
        (0.452, 0.720),
        (0.548, 0.772),
        (0.626, 0.826),
        (0.588, 0.886),
        (0.660, 0.944),
        (0.742, 1.020),
    ];
    for i in 0..(river_pts.len() - 1) {
        let (ax, ay) = (river_pts[i].0 * wf, river_pts[i].1 * hf);
        let (bx, by) = (river_pts[i + 1].0 * wf, river_pts[i + 1].1 * hf);
        // 水面从远端 0.008 一路张开到近端 0.070。
        let r0 = min_side * (0.008 + 0.030 * (i as f32 / 8.0));
        let r1 = min_side * (0.008 + 0.030 * ((i + 1) as f32 / 8.0));
        let seg_len = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
        let steps = (seg_len * 1.4).ceil().max(1.0) as u32;
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let cx = ax + (bx - ax) * t;
            let cy = ay + (by - ay) * t;
            let r = r0 + (r1 - r0) * t;
            let deep = water_far.mix(water_near, (cy / hf - 0.55) / 0.45);
            let x0 = (cx - r - 3.0).max(0.0) as u32;
            let x1 = (cx + r + 3.0).min(wf - 1.0) as u32;
            let y0 = (cy - r - 3.0).max(0.0) as u32;
            let y1 = (cy + r + 3.0).min(hf - 1.0) as u32;
            for py in y0..=y1 {
                for px in x0..=x1 {
                    let d = ellipse(px as f32, py as f32, cx, cy, r * 1.55, r);
                    let a = cover(d);
                    if a <= 0.0 {
                        continue;
                    }
                    blend(image, px, py, bank, a);
                    let inner = cover(d + r * 0.28);
                    if inner > 0.0 {
                        blend(image, px, py, deep, inner);
                    }
                    // 岸线反光：只留水面上沿一小条。
                    let rim = (-((d + r * 0.34) / (r * 0.20)).powi(2)).exp();
                    blend(image, px, py, water_edge, rim * a * 0.35);
                }
            }
        }
    }

    // 小路：从溪边近处岔出，沿画面右侧蜿蜒走到下方，一路收窄。
    let path_pts: Vec<(f32, f32)> = vec![
        (0.640, 0.560),
        (0.700, 0.600),
        (0.760, 0.646),
        (0.724, 0.700),
        (0.790, 0.752),
        (0.880, 0.806),
        (0.836, 0.868),
        (0.916, 0.930),
        (0.980, 1.020),
    ];
    for i in 0..(path_pts.len() - 1) {
        let (ax, ay) = (path_pts[i].0 * wf, path_pts[i].1 * hf);
        let (bx, by) = (path_pts[i + 1].0 * wf, path_pts[i + 1].1 * hf);
        let r0 = min_side * (0.006 + 0.026 * (i as f32 / 8.0));
        let r1 = min_side * (0.006 + 0.026 * ((i + 1) as f32 / 8.0));
        let seg_len = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
        let steps = (seg_len * 1.4).ceil().max(1.0) as u32;
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let cx = ax + (bx - ax) * t;
            let cy = ay + (by - ay) * t;
            let r = r0 + (r1 - r0) * t;
            let body = path_far.mix(path_near, (cy / hf - 0.55) / 0.45);
            let x0 = (cx - r - 2.0).max(0.0) as u32;
            let x1 = (cx + r + 2.0).min(wf - 1.0) as u32;
            let y0 = (cy - r - 2.0).max(0.0) as u32;
            let y1 = (cy + r + 2.0).min(hf - 1.0) as u32;
            for py in y0..=y1 {
                for px in x0..=x1 {
                    let d = ellipse(px as f32, py as f32, cx, cy, r, r * 0.72);
                    let a = cover(d);
                    if a <= 0.0 {
                        continue;
                    }
                    blend(image, px, py, body, a);
                    // 路缘：外圈薄薄一层深色，踩秃的土边。
                    let rim = (-((d + r * 0.18) / (r * 0.24)).powi(2)).exp();
                    blend(image, px, py, path_edge, rim * a * 0.40);
                }
            }
        }
    }

    // 四排树：远排先画，近排后画，排间各夹一道雾。
    struct Tier {
        nx0: f32,
        nx1: f32,
        base: f32,
        height: f32,
        step: f32,
    }
    let tiers_geo = [
        Tier {
            nx0: 0.02,
            nx1: 0.98,
            base: 0.585,
            height: 0.115,
            step: 0.052,
        },
        Tier {
            nx0: 0.02,
            nx1: 0.98,
            base: 0.660,
            height: 0.170,
            step: 0.062,
        },
        Tier {
            nx0: 0.02,
            nx1: 0.98,
            base: 0.760,
            height: 0.245,
            step: 0.078,
        },
        Tier {
            nx0: 0.02,
            nx1: 0.98,
            base: 0.900,
            height: 0.330,
            step: 0.100,
        },
    ];
    for (k, tier) in tiers_geo.iter().enumerate() {
        let (color, snow, tip) = tiers[k];
        let jitter = rand(seed, 600 + k as u64) * 0.5;
        let mut x = tier.nx0 + jitter * tier.step;
        let mut idx = 0u64;
        while x <= tier.nx1 {
            let h = hf
                * tier.height
                * (0.78 + rand(seed, 700 + k as u64 * 10 + idx) * 0.44);
            let base = hf
                * (tier.base + rand(seed, 800 + k as u64 * 10 + idx) * 0.024);
            // 树别长到路和溪上：这两块位置直接跳过。
            let nx = x;
            let on_path = nx > 0.62 && nx < 0.99;
            let on_river = nx > 0.34 && nx < 0.78;
            if !(on_path && k >= 2) && !(on_river && k >= 3) {
                pine(
                    image,
                    nx * wf,
                    base,
                    h,
                    color,
                    snow,
                    seed,
                    900 + k as u64 * 10 + idx,
                );
                // 树梢一点雾白，远排的树才像浸在雾里。
                if k == 0 {
                    let y = base - h;
                    let r = hf * 0.014;
                    let x0 = (nx * wf - r).max(0.0) as u32;
                    let x1 = (nx * wf + r).min(wf - 1.0) as u32;
                    for px in x0..=x1 {
                        let d = ellipse(px as f32, y, nx * wf, y, r, r * 0.55);
                        let a = cover(d) * 0.20;
                        for py in (y - r).max(0.0) as u32
                            ..=(y + r).min(hf - 1.0) as u32
                        {
                            blend(image, px, py, tip, a);
                        }
                    }
                }
            }
            idx += 1;
            x += tier.step
                * (0.82 + rand(seed, 1000 + k as u64 * 10 + idx) * 0.36);
        }
        // 排间雾带：远排后面厚、近排前面薄。
        let band_y = tier.base + 0.012;
        let band_h = if k < 2 {
            0.055
        } else if k == 2 {
            0.038
        } else {
            0.028
        };
        let thick = match k {
            0 => 0.44,
            1 => 0.34,
            2 => 0.18,
            _ => 0.09,
        };
        for y in ((band_y - band_h) * hf).max(0.0) as u32
            ..((band_y + band_h * 1.6) * hf).min(hf - 1.0) as u32
        {
            let py = y as f32 / hf;
            let fall = (-((py - band_y) / band_h).powi(2)).exp();
            for x in 0..width {
                let nx = x as f32 / wf;
                // 雾带横向也有起伏，不是一条笔直的横条。
                let wave = 0.70
                    + 0.30
                        * ((nx * 3.1 * tau + k as f32 * 1.7).sin() * 0.5 + 0.5);
                blend(image, x, y, mist, fall * wave * thick);
            }
        }
    }

    // 前景一道薄雾压在画面最下方，把地面和小路末端收进雾里。
    for y in ((0.90 * hf) as u32)..height {
        let py = y as f32 / hf;
        let fall = ((py - 0.90) / 0.10).clamp(0.0, 1.0).powf(1.6);
        for x in 0..width {
            blend(image, x, y, mist, fall * 0.16);
        }
    }
}

fn cover(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

/// 胶囊（两端带圆头的线段）的符号距离，单位像素。
fn capsule(
    px: f32,
    py: f32,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    r: f32,
) -> f32 {
    let ex = bx - ax;
    let ey = by - ay;
    let len2 = (ex * ex + ey * ey).max(1e-6);
    let t = (((px - ax) * ex + (py - ay) * ey) / len2).clamp(0.0, 1.0);
    let dx = px - ax - ex * t;
    let dy = py - ay - ey * t;
    (dx * dx + dy * dy).sqrt() - r
}

/// 圆锥（树冠）的近似符号距离。
///
/// `dy` 从底边向上为正，`h` 是锥高，`hw` 是底边半宽。精确的三角形距离要解
/// 三条边，这里只需要软边，用「当前高度允许的半宽」做差就够用。
fn cone(dx: f32, dy: f32, hw: f32, h: f32) -> f32 {
    if h <= 0.0 {
        return 1e3;
    }
    let t = (dy / h).clamp(0.0, 1.0);
    (dx.abs() - hw * (1.0 - t)).max((dy - h).max(-dy))
}

/// 三角形的精确符号距离：内部为负，边缘为 0。
///
/// 鳍片是带方向的一片三角，`cone` 只能画水平底边的，所以单独算三条边。
/// 内外判定要三条边同时成立：只取最近一条边时，远处像素到两条边几乎等距，
/// 浮点误差会让符号来回翻转，整片区域会被误判成内部。
#[allow(clippy::too_many_arguments)]
fn triangle(
    px: f32,
    py: f32,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    cx: f32,
    cy: f32,
) -> f32 {
    let e0 = (bx - ax, by - ay);
    let e1 = (cx - bx, cy - by);
    let e2 = (ax - cx, ay - cy);
    let v0 = (px - ax, py - ay);
    let v1 = (px - bx, py - by);
    let v2 = (px - cx, py - cy);
    let project = |v: (f32, f32), e: (f32, f32)| {
        let t = ((v.0 * e.0 + v.1 * e.1) / (e.0 * e.0 + e.1 * e.1).max(1e-6))
            .clamp(0.0, 1.0);
        let q = (v.0 - e.0 * t, v.1 - e.1 * t);
        (q.0 * q.0 + q.1 * q.1).sqrt()
    };
    let dist = project(v0, e0).min(project(v1, e1)).min(project(v2, e2));
    let s = if e0.0 * e2.1 - e0.1 * e2.0 >= 0.0 {
        1.0
    } else {
        -1.0
    };
    let c0 = s * (v0.0 * e0.1 - v0.1 * e0.0);
    let c1 = s * (v1.0 * e1.1 - v1.1 * e1.0);
    let c2 = s * (v2.0 * e2.1 - v2.1 * e2.0);
    if c0 >= 0.0 && c1 >= 0.0 && c2 >= 0.0 {
        -dist
    } else {
        dist
    }
}

/// 椭圆的近似符号距离：把坐标缩成单位圆再算，最后换算回像素。
fn ellipse(px: f32, py: f32, ex: f32, ey: f32, rx: f32, ry: f32) -> f32 {
    let nx = (px - ex) / rx.max(1e-3);
    let ny = (py - ey) / ry.max(1e-3);
    ((nx * nx + ny * ny).sqrt() - 1.0) * rx.min(ry)
}

/// 把 `color` 按 `alpha` 混到已有像素上。
///
/// 形状（月亮、树、星星）画在底色之上，需要一个「读回再写」的混合，
/// 与 `put` 的「直接覆盖」区分开。
fn blend(image: &mut Image, x: u32, y: u32, color: RgbF, alpha: f32) {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let index = (y as usize * image.width as usize + x as usize) * 4;
    let mix = |channel: u8, value: f32| {
        (channel as f32 * (1.0 - alpha) + value.clamp(0.0, 255.0) * alpha)
            .round() as u8
    };
    image.pixels[index] = mix(image.pixels[index], color.r);
    image.pixels[index + 1] = mix(image.pixels[index + 1], color.g);
    image.pixels[index + 2] = mix(image.pixels[index + 2], color.b);
}

/// 深海：光柱从水面斜插下来，鲨鱼横着游过，鱼群穿过光柱，
/// 水底压着一层层岩层，礁石与假山之间蹲着带钓竿的灯笼鱼。
///
/// 没有天空、山脊、房屋与直线：整张图只靠竖直方向的光比和几层剪影给出体积。
/// 水面最亮，往下迅速沉到近黑；礁石与鱼的色相跟着主题走，亮度压得很低。
fn deep_sea(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tau = std::f32::consts::TAU;

    // 水色：水面偏亮，往下迅速压到近黑。
    let surface = RgbF::hsl(hue + 4.0, 0.54, 0.300);
    let mid = RgbF::hsl(hue + 14.0, 0.56, 0.098);
    let abyss = RgbF::hsl(hue + 24.0, 0.58, 0.030);
    let shaft_color = RgbF::hsl(hue - 22.0, 0.26, 0.82);

    // 四道斜光柱，越往下越宽、越淡。
    let mut shafts = Vec::with_capacity(4);
    for k in 0..4u64 {
        shafts.push((
            0.06 + rand(seed, 10 + k) * 0.88,
            (rand(seed, 20 + k) - 0.5) * 0.18,
            (0.016 + rand(seed, 30 + k) * 0.050) * wf,
            0.26 + rand(seed, 40 + k) * 0.34,
        ));
    }

    // 鲨鱼：吻端收尖、尾柄收细，背鳍、胸鳍、尾鳍各成一片。
    let shark_cx = (0.42 + (rand(seed, 50) - 0.5) * 0.10) * wf;
    let shark_cy = (0.30 + (rand(seed, 51) - 0.5) * 0.07) * hf;
    let shark_rx = 0.255 * wf;
    let shark_ry = 0.072 * min_side;
    let shark_ang = -0.06 + (rand(seed, 52) - 0.5) * 0.10;
    let (ca, sa) = (shark_ang.cos(), shark_ang.sin());
    let body_color = RgbF::hsl(hue + 18.0, 0.52, 0.068);
    let belly_color = RgbF::hsl(hue + 36.0, 0.24, 0.205);
    let gill_color = RgbF::hsl(hue + 8.0, 0.46, 0.012);
    let eye_pale = RgbF::hsl(hue - 18.0, 0.24, 0.56);
    let eye_dark = RgbF::hsl(hue + 6.0, 0.44, 0.010);
    let mouth_color = RgbF::hsl(hue + 44.0, 0.30, 0.014);
    let tooth_color = RgbF::hsl(hue - 16.0, 0.14, 0.72);

    // 鱼群：一队小鱼斜着穿过光柱，队形、朝向与大小都由 seed 派生。
    let school_cx = (0.26 + (rand(seed, 100) - 0.5) * 0.14) * wf;
    let school_cy = (0.19 + (rand(seed, 101) - 0.5) * 0.08) * hf;
    let school_dir = -0.52 + (rand(seed, 102) - 0.5) * 0.26;
    let mut school = Vec::with_capacity(18);
    for k in 0..18u64 {
        let along = (k as f32 / 17.0 - 0.5) * 0.34 * wf;
        let across = (rand(seed, 110 + k) - 0.5) * 0.13 * hf;
        let cx =
            school_cx + along * school_dir.cos() - across * school_dir.sin();
        let cy =
            school_cy + along * school_dir.sin() + across * school_dir.cos();
        school.push((
            cx,
            cy,
            min_side * (0.013 + rand(seed, 130 + k) * 0.009),
            -0.16 + (rand(seed, 150 + k) - 0.5) * 0.50,
        ));
    }
    let fish_color = RgbF::hsl(hue + 6.0, 0.32, 0.200);
    let fish_belly = RgbF::hsl(hue - 26.0, 0.20, 0.470);
    let fish_tail = RgbF::hsl(hue + 2.0, 0.30, 0.120);

    // 神仙鱼：竖扁的菱形身体，背鳍腹鳍上下拉长，身上三道深色竖纹。
    let mut angels = Vec::with_capacity(5);
    for k in 0..5u64 {
        angels.push((
            (0.66 + rand(seed, 600 + k) * 0.26) * wf,
            (0.30 + rand(seed, 610 + k) * 0.30) * hf,
            min_side * (0.046 + rand(seed, 620 + k) * 0.028),
            -0.10 + (rand(seed, 630 + k) - 0.5) * 0.24,
        ));
    }
    let angel_body = RgbF::hsl(hue - 6.0, 0.30, 0.300);
    let angel_stripe = RgbF::hsl(hue + 20.0, 0.48, 0.045);
    let angel_fin = RgbF::hsl(hue - 20.0, 0.26, 0.200);

    // 河豚：圆滚滚一只，全身短刺，两只大眼睛朝前。
    let puffer_cx = (0.16 + (rand(seed, 650) - 0.5) * 0.06) * wf;
    let puffer_cy = (0.50 + (rand(seed, 651) - 0.5) * 0.05) * hf;
    let puffer_s = min_side * 0.072;
    let puffer_color = RgbF::hsl(hue + 16.0, 0.38, 0.150);
    let puffer_belly = RgbF::hsl(hue - 8.0, 0.18, 0.420);

    // 鳐鱼：一片菱形贴着水床滑过，后面拖一条细长的尾巴。
    let ray_cx = (0.50 + (rand(seed, 640) - 0.5) * 0.06) * wf;
    let ray_cy = (0.745 + (rand(seed, 641) - 0.5) * 0.03) * hf;
    let ray_s = min_side * 0.098;
    let ray_ang = 0.04 + (rand(seed, 642) - 0.5) * 0.06;
    let (rca, rsa) = (ray_ang.cos(), ray_ang.sin());
    let ray_color = RgbF::hsl(hue + 10.0, 0.34, 0.085);
    let ray_belly = RgbF::hsl(hue + 30.0, 0.20, 0.240);

    // 海鳗：贴着礁石脚边滑过，身子一节节扭着，头探在最前面。
    let moray_y = 0.838 * hf;
    let moray_amp = 0.030 * hf;
    let moray_phase = rand(seed, 660) * tau;
    let moray_segs = 12u32;
    let moray_r = min_side * 0.030;
    let mut moray = Vec::with_capacity(moray_segs as usize + 1);
    for k in 0..=moray_segs {
        let t = k as f32 / moray_segs as f32;
        let x = (0.38 + t * 0.215) * wf;
        let y = moray_y
            + (t * 4.2 * tau + moray_phase).sin() * moray_amp * (0.4 + t * 0.7);
        moray.push((x, y));
    }
    let moray_color = RgbF::hsl(hue + 30.0, 0.40, 0.070);

    // 灯笼鱼：蹲在礁石缝里，头顶一根钓竿，竿梢一颗发光的小球。
    let mut lurkers = Vec::with_capacity(3);
    for (k, anchor) in [0.21f32, 0.52, 0.87].into_iter().enumerate() {
        let slot = k as u64;
        lurkers.push((
            (anchor + (rand(seed, 160 + slot) - 0.5) * 0.035) * wf,
            (0.735 + (rand(seed, 170 + slot) - 0.5) * 0.045) * hf,
            min_side * (0.040 + rand(seed, 180 + slot) * 0.014),
        ));
    }
    let lurker_color = RgbF::hsl(hue + 22.0, 0.44, 0.024);
    let lure_color = RgbF::hsl(hue - 34.0, 0.42, 0.78);

    // 三只水母：右中、左下、中下各一只，位置由 seed 派生。
    let jellies = [
        (
            (0.70 + rand(seed, 60) * 0.14) * wf,
            (0.52 + rand(seed, 61) * 0.08) * hf,
            min_side * (0.050 + rand(seed, 62) * 0.020),
        ),
        (
            (0.18 + rand(seed, 63) * 0.10) * wf,
            (0.60 + rand(seed, 64) * 0.08) * hf,
            min_side * (0.034 + rand(seed, 65) * 0.014),
        ),
        (
            (0.40 + rand(seed, 66) * 0.10) * wf,
            (0.50 + rand(seed, 67) * 0.06) * hf,
            min_side * (0.026 + rand(seed, 68) * 0.012),
        ),
    ];
    let bell_top = RgbF::hsl(hue - 28.0, 0.38, 0.375);
    let bell_deep = RgbF::hsl(hue - 16.0, 0.48, 0.105);
    let tentacle_color = RgbF::hsl(hue - 24.0, 0.34, 0.60);
    let glow_color = RgbF::hsl(hue - 32.0, 0.40, 0.76);

    // 礁石：远排淡、近排黑。按列各存一条轮廓线，逐像素只查表。
    let mut far_top = vec![hf * 1.3; width as usize];
    let mut far_id = vec![0u8; width as usize];
    let mut near_top = vec![hf * 1.3; width as usize];
    let mut near_id = vec![0u8; width as usize];

    #[allow(clippy::too_many_arguments)]
    fn mound(
        top: &mut [f32],
        tag: &mut [u8],
        cx: f32,
        half: f32,
        base: f32,
        peak: f32,
        phase: f32,
        id: u8,
    ) {
        let half = half.max(2.0);
        let last = top.len() as f32 - 1.0;
        let x0 = (cx - half).max(0.0) as usize;
        let x1 = (cx + half).min(last) as usize;
        for xi in x0..=x1 {
            let t = (xi as f32 - cx) / half;
            if !(-1.0..=1.0).contains(&t) {
                continue;
            }
            // 钟形轮廓叠三层噪声：像被水冲过的石头，而不是土包。
            let shape = (1.0 - t * t).max(0.0).powf(0.34);
            let jag = 1.0
                + 0.15 * (t * 6.0 + phase).sin()
                + 0.08 * (t * 13.0 + phase * 1.9).sin()
                + 0.05 * (t * 23.0 + phase * 2.7).sin();
            let y = base - peak * shape * jag;
            if y < top[xi] {
                top[xi] = y;
                tag[xi] = id;
            }
        }
    }

    let far_rock = [
        RgbF::hsl(hue + 12.0, 0.28, 0.125),
        RgbF::hsl(hue + 6.0, 0.30, 0.100),
        RgbF::hsl(hue + 18.0, 0.26, 0.115),
        RgbF::hsl(hue + 2.0, 0.32, 0.088),
    ];
    let near_rock = [
        RgbF::hsl(hue + 14.0, 0.36, 0.062),
        RgbF::hsl(hue + 24.0, 0.34, 0.042),
        RgbF::hsl(hue + 4.0, 0.38, 0.055),
    ];

    // 远排：贴着水床的一串矮丘，连起来就是一道远岸。
    for k in 0..5u64 {
        let cx =
            (0.06 + k as f32 * 0.22 + (rand(seed, 300 + k) - 0.5) * 0.09) * wf;
        mound(
            &mut far_top,
            &mut far_id,
            cx,
            wf * (0.11 + rand(seed, 310 + k) * 0.07),
            hf * 0.955,
            hf * (0.05 + rand(seed, 320 + k) * 0.045),
            rand(seed, 330 + k) * tau,
            k as u8,
        );
    }

    // 近排：四座高一点的礁石，第二座开一个天然石孔。
    let near_anchor = [0.09f32, 0.33, 0.61, 0.88];
    let mut near_cx = [0.0f32; 4];
    for k in 0..4u64 {
        let cx =
            (near_anchor[k as usize] + (rand(seed, 340 + k) - 0.5) * 0.03) * wf;
        near_cx[k as usize] = cx;
        mound(
            &mut near_top,
            &mut near_id,
            cx,
            wf * (0.062 + rand(seed, 350 + k) * 0.030),
            hf * 1.02,
            hf * (0.22 + rand(seed, 360 + k) * 0.09),
            rand(seed, 370 + k) * tau,
            k as u8,
        );
    }
    let hole_x = near_cx[1];
    let hole_y = hf * 0.845;
    let hole_rx = (wf * 0.028).max(2.0);
    let hole_ry = (hf * 0.052).max(2.0);

    // 假山：近礁脚边堆着的一圈圆石，大小、位置都由 seed 派生。
    let mut boulders = Vec::with_capacity(9);
    for (ci, anchor) in [0.14f32, 0.47, 0.80].into_iter().enumerate() {
        let k = ci as u64;
        let bx = (anchor + (rand(seed, 700 + k) - 0.5) * 0.06) * wf;
        let by = (0.946 + rand(seed, 710 + k) * 0.036) * hf;
        let br = min_side * (0.054 + rand(seed, 720 + k) * 0.030);
        boulders.push((bx, by, br));
        boulders.push((bx - br * 0.92, by + br * 0.26, br * 0.62));
        boulders.push((bx + br * 0.34, by - br * 0.70, br * 0.48));
    }
    let boulder_color = RgbF::hsl(hue + 20.0, 0.30, 0.085);

    // 水床：一层层压着的水底岩层，越往下越暗。
    let floor_phase = rand(seed, 70) * tau;
    let band_h = (hf * 0.024).max(2.0);
    let mut strata = [abyss; 6];
    for (k, slot) in strata.iter_mut().enumerate() {
        let j = k as u64;
        *slot = RgbF::hsl(
            hue + 16.0 + rand(seed, 400 + j) as f64 * 10.0,
            0.42,
            0.048 + rand(seed, 410 + j) as f64 * 0.036,
        );
    }

    for y in 0..height {
        let ny = y as f32 / hf;
        let py = y as f32;
        for x in 0..width {
            let nx = x as f32 / wf;
            let px = x as f32;
            let col = x as usize;
            let mut color =
                ramp(&[(0.0, surface), (0.42, mid), (1.0, abyss)], ny);

            // 光柱：中心随深度缓慢漂移，越深越宽越淡。
            let mut beam = 0.0f32;
            for (cx0, drift, half_w, strength) in &shafts {
                let cx = *cx0 + *drift * ny;
                let dx = (nx - cx) * wf;
                let w = half_w * (1.0 + ny * 0.9);
                let fall = (-(dx * dx) / (w * w)).exp();
                beam += fall * strength * (1.0 - ny).powf(1.4);
            }
            color = color.over(shaft_color, beam * 0.13);

            // 远礁：淡一档，只当背景里的块面。
            let ft = far_top[col];
            if py > ft {
                let id = far_id[col] as usize % far_rock.len();
                let deep = ((py - ft) / (hf * 0.16)).clamp(0.0, 1.0);
                color = color.mix(
                    far_rock[id].mix(abyss, deep * 0.60),
                    (py - ft).clamp(0.0, 1.0),
                );
                let rim = (1.0 - (py - ft) / (min_side * 0.004)).max(0.0);
                color = color.over(shaft_color, rim * rim * 0.12);
            }

            // 水床：按深度切层，每层一档色，层缝处压一道暗线。
            let floor_y = hf * 0.900
                + (nx * 2.0 * tau + floor_phase).sin() * hf * 0.016
                + (nx * 5.0 * tau + floor_phase * 1.7).sin() * hf * 0.007;
            let fd = py - floor_y;
            if fd > 0.0 {
                let band = ((fd / band_h) as usize) % strata.len();
                let seam = fd - band as f32 * band_h;
                let deep = (fd / (hf * 0.10)).clamp(0.0, 1.0);
                let rock = strata[band]
                    .mix(abyss, deep * 0.55)
                    .mix(abyss, (1.0 - seam / 1.6).max(0.0) * 0.45);
                color = color.mix(rock, fd.clamp(0.0, 1.0));
                let rim = (1.0 - fd / 3.0).max(0.0);
                color = color.over(shaft_color, rim * rim * 0.22);
            }

            // 鲨鱼身后一团散射光：水面漏下来的光被它挡住，剪影才有体积。
            let gx = (px - shark_cx) / (shark_rx * 1.85);
            let gy = (py - shark_cy) / (shark_ry * 6.2);
            let gr = (gx * gx + gy * gy).sqrt();
            let bk = (1.0 - gr).max(0.0);
            color = color.over(shaft_color, bk * bk * 0.24);

            // 鲨鱼：转到身体坐标系再算形状，整体带一点俯角。
            let lx = (px - shark_cx) * ca + (py - shark_cy) * sa;
            let ly = -(px - shark_cx) * sa + (py - shark_cy) * ca;
            if lx.abs() < shark_rx * 1.72 && ly.abs() < shark_ry * 2.40 {
                // 身子：三段椭圆叠成纺锤形，吻端圆钝，尾柄收细。
                let mut wd =
                    ellipse(lx, ly, 0.0, 0.0, shark_rx * 0.70, shark_ry);
                wd = wd.min(ellipse(
                    lx,
                    ly,
                    shark_rx * 0.52,
                    shark_ry * 0.02,
                    shark_rx * 0.46,
                    shark_ry * 0.86,
                ));
                wd = wd.min(ellipse(
                    lx,
                    ly,
                    -shark_rx * 0.74,
                    shark_ry * 0.08,
                    shark_rx * 0.36,
                    shark_ry * 0.58,
                ));
                wd = wd.min(ellipse(
                    lx,
                    ly,
                    -shark_rx * 1.02,
                    shark_ry * 0.12,
                    shark_rx * 0.18,
                    shark_ry * 0.30,
                ));
                // 背鳍：一片向后倒的三角。
                wd = wd.min(triangle(
                    lx,
                    ly,
                    -shark_rx * 0.24,
                    -shark_ry * 0.62,
                    shark_rx * 0.22,
                    -shark_ry * 0.78,
                    -shark_rx * 0.58,
                    -shark_ry * 2.05,
                ));
                // 胸鳍：身子下侧斜出的一片，尖朝后。
                wd = wd.min(triangle(
                    lx,
                    ly,
                    shark_rx * 0.30,
                    shark_ry * 0.48,
                    -shark_rx * 0.12,
                    shark_ry * 0.58,
                    -shark_rx * 0.42,
                    shark_ry * 1.45,
                ));
                // 尾鳍：尾根甩出去的两片，上片大、下片小。
                wd = wd.min(triangle(
                    lx,
                    ly,
                    -shark_rx * 0.96,
                    -shark_ry * 0.06,
                    -shark_rx * 1.10,
                    0.0,
                    -shark_rx * 1.60,
                    -shark_ry * 1.25,
                ));
                wd = wd.min(triangle(
                    lx,
                    ly,
                    -shark_rx * 0.96,
                    shark_ry * 0.06,
                    -shark_rx * 1.10,
                    0.0,
                    -shark_rx * 1.55,
                    shark_ry * 1.15,
                ));
                let wc = cover(wd);
                if wc > 0.0 {
                    let belly = (ly / shark_ry).clamp(0.0, 1.0);
                    color = color
                        .mix(body_color.mix(belly_color, belly * 0.74), wc);
                    // 背脊一道很淡的轮廓光，来自水面。
                    let band =
                        (1.0 - (wd.abs() / (min_side * 0.0035))).max(0.0);
                    let top = ((-ly) / shark_ry).clamp(0.0, 1.0);
                    color = color.over(shaft_color, band * band * top * 0.30);
                    // 鳃裂：三道向后弯的短竖线。
                    for k in 0..3u32 {
                        let gx = shark_rx * (0.26 + k as f32 * 0.050);
                        let g = capsule(
                            lx,
                            ly,
                            gx,
                            -shark_ry * 0.34,
                            gx + shark_ry * 0.05,
                            shark_ry * 0.34,
                            shark_ry * 0.035,
                        );
                        color = color.mix(gill_color, cover(g) * wc);
                    }
                    // 眼睛：淡色眼球 + 深瞳 + 一点高光。
                    let sclera = ellipse(
                        lx,
                        ly,
                        shark_rx * 0.60,
                        -shark_ry * 0.26,
                        shark_ry * 0.19,
                        shark_ry * 0.19,
                    );
                    color = color.mix(eye_pale, cover(sclera) * wc);
                    let pupil = ellipse(
                        lx,
                        ly,
                        shark_rx * 0.62,
                        -shark_ry * 0.26,
                        shark_ry * 0.095,
                        shark_ry * 0.095,
                    );
                    color = color.mix(eye_dark, cover(pupil) * wc);
                    let glint = ellipse(
                        lx,
                        ly,
                        shark_rx * 0.59,
                        -shark_ry * 0.33,
                        shark_ry * 0.045,
                        shark_ry * 0.045,
                    );
                    color = color.mix(
                        RgbF::hsl(hue + 40.0, 0.10, 0.72),
                        cover(glint) * wc,
                    );
                    // 嘴：吻下一道弧形裂口，上唇挂一排三角牙。
                    let mut md = capsule(
                        lx,
                        ly,
                        shark_rx * 0.58,
                        shark_ry * 0.34,
                        shark_rx * 0.82,
                        shark_ry * 0.30,
                        shark_ry * 0.050,
                    );
                    md = md.min(capsule(
                        lx,
                        ly,
                        shark_rx * 0.82,
                        shark_ry * 0.30,
                        shark_rx * 0.96,
                        shark_ry * 0.06,
                        shark_ry * 0.040,
                    ));
                    color = color.mix(mouth_color, cover(md) * wc);
                    for k in 0..5u32 {
                        let t = 0.62 + k as f32 * 0.064;
                        let mx = shark_rx * t;
                        let my = shark_ry * (0.32 - 0.05 * k as f32);
                        let tooth = triangle(
                            lx,
                            ly,
                            mx - shark_ry * 0.05,
                            my,
                            mx + shark_ry * 0.05,
                            my,
                            mx,
                            my - shark_ry * 0.16,
                        );
                        color =
                            color.mix(tooth_color, cover(tooth) * wc * 0.58);
                    }
                }
            }

            // 鱼群：小鱼的身子是一条斜椭圆，尾巴两片小三角。
            for (fx, fy, flen, fang) in &school {
                let dx = px - *fx;
                let dy = py - *fy;
                if dx.abs() > flen * 1.5 || dy.abs() > flen * 0.9 {
                    continue;
                }
                let (fc, fs) = (fang.cos(), fang.sin());
                let ux = dx * fc + dy * fs;
                let uy = -dx * fs + dy * fc;
                let mut fd =
                    ellipse(ux, uy, 0.0, 0.0, flen * 0.52, flen * 0.21);
                for dir in [-1.0f32, 1.0] {
                    fd = fd.min(capsule(
                        ux,
                        uy,
                        -flen * 0.42,
                        0.0,
                        -flen * 0.92,
                        dir * flen * 0.30,
                        flen * 0.10,
                    ));
                }
                let a = cover(fd);
                if a > 0.0 {
                    let shade =
                        ((uy / (flen * 0.21) + 1.0) * 0.5).clamp(0.0, 1.0);
                    let body = fish_color.mix(fish_belly, shade * shade * 0.55);
                    let tail = cover(capsule(
                        ux,
                        uy,
                        -flen * 0.42,
                        0.0,
                        -flen * 0.92,
                        0.0,
                        flen * 0.09,
                    ));
                    color = color.mix(body, a);
                    color = color.mix(fish_tail, tail * 0.55);
                    let eye = ellipse(
                        ux,
                        uy,
                        flen * 0.34,
                        -flen * 0.05,
                        flen * 0.075,
                        flen * 0.075,
                    );
                    color = color.mix(eye_dark, cover(eye) * a);
                }
            }

            // 神仙鱼：竖扁的身子，上下拉长的鳍，身上三道深色竖纹。
            for (fx, fy, fs, fang) in &angels {
                let dx = px - *fx;
                let dy = py - *fy;
                if dx.abs() > fs * 1.8 || dy.abs() > fs * 2.2 {
                    continue;
                }
                let (fc, fsn) = (fang.cos(), fang.sin());
                let ux = dx * fc + dy * fsn;
                let uy = -dx * fsn + dy * fc;
                let mut ad = ellipse(ux, uy, 0.0, 0.0, fs * 0.44, fs * 0.78);
                let mut fd = triangle(
                    ux,
                    uy,
                    -fs * 0.10,
                    -fs * 0.60,
                    fs * 0.24,
                    -fs * 0.66,
                    -fs * 0.36,
                    -fs * 1.85,
                );
                fd = fd.min(triangle(
                    ux,
                    uy,
                    -fs * 0.10,
                    fs * 0.60,
                    fs * 0.24,
                    fs * 0.66,
                    -fs * 0.36,
                    fs * 1.75,
                ));
                fd = fd.min(triangle(
                    ux,
                    uy,
                    -fs * 0.32,
                    -fs * 0.26,
                    -fs * 0.32,
                    fs * 0.26,
                    -fs * 1.15,
                    0.0,
                ));
                ad = ad.min(fd);
                let a = cover(ad);
                if a > 0.0 {
                    color = color.mix(angel_fin, cover(fd) * 0.85);
                    color = color.mix(angel_body, a);
                    for k in 0..3u32 {
                        let sx = (-0.16 + k as f32 * 0.20) * fs;
                        let st = capsule(
                            ux,
                            uy,
                            sx,
                            -fs * 0.46,
                            sx + fs * 0.04,
                            fs * 0.46,
                            fs * 0.052,
                        );
                        color = color.mix(angel_stripe, cover(st) * a * 0.85);
                    }
                    let eye = ellipse(
                        ux,
                        uy,
                        fs * 0.26,
                        -fs * 0.08,
                        fs * 0.085,
                        fs * 0.085,
                    );
                    color = color.mix(eye_dark, cover(eye) * a);
                }
            }

            // 河豚：一只圆球，周身短刺，两只大眼睛。
            {
                let dx = px - puffer_cx;
                let dy = py - puffer_cy;
                if dx.abs() < puffer_s * 1.4 && dy.abs() < puffer_s * 1.4 {
                    let mut pd =
                        ellipse(dx, dy, 0.0, 0.0, puffer_s, puffer_s * 0.92);
                    for k in 0..14u32 {
                        let ang = k as f32 / 14.0 * tau + 0.2;
                        let (sc, ss) = (ang.cos(), ang.sin());
                        pd = pd.min(capsule(
                            dx,
                            dy,
                            sc * puffer_s * 0.84,
                            ss * puffer_s * 0.78,
                            sc * puffer_s * 1.14,
                            ss * puffer_s * 1.06,
                            puffer_s * 0.055,
                        ));
                    }
                    let a = cover(pd);
                    if a > 0.0 {
                        let belly = (dy / puffer_s).clamp(0.0, 1.0);
                        color = color.mix(
                            puffer_color
                                .mix(puffer_belly, belly * belly * 0.55),
                            a,
                        );
                        for dir in [-1.0f32, 1.0] {
                            let sc = ellipse(
                                dx,
                                dy,
                                puffer_s * 0.36,
                                dir * puffer_s * 0.26,
                                puffer_s * 0.17,
                                puffer_s * 0.17,
                            );
                            color = color.mix(eye_pale, cover(sc) * a * 0.90);
                            let pu = ellipse(
                                dx,
                                dy,
                                puffer_s * 0.38,
                                dir * puffer_s * 0.26,
                                puffer_s * 0.075,
                                puffer_s * 0.075,
                            );
                            color = color.mix(eye_dark, cover(pu) * a);
                        }
                        let lip = capsule(
                            dx,
                            dy,
                            puffer_s * 0.50,
                            -puffer_s * 0.06,
                            puffer_s * 0.78,
                            0.0,
                            puffer_s * 0.05,
                        );
                        color = color.mix(mouth_color, cover(lip) * a);
                    }
                }
            }

            // 鳐鱼：一片菱形贴着水床滑过，后面拖一条细长尾巴。
            {
                let dx = px - ray_cx;
                let dy = py - ray_cy;
                if dx.abs() < ray_s * 2.2 && dy.abs() < ray_s * 1.2 {
                    let ux = dx * rca + dy * rsa;
                    let uy = -dx * rsa + dy * rca;
                    let mut rd = triangle(
                        ux,
                        uy,
                        ray_s * 1.05,
                        0.0,
                        -ray_s * 0.30,
                        -ray_s * 0.72,
                        -ray_s * 0.52,
                        0.0,
                    );
                    rd = rd.min(triangle(
                        ux,
                        uy,
                        ray_s * 1.05,
                        0.0,
                        -ray_s * 0.30,
                        ray_s * 0.72,
                        -ray_s * 0.52,
                        0.0,
                    ));
                    rd = rd.min(capsule(
                        ux,
                        uy,
                        -ray_s * 0.48,
                        0.0,
                        -ray_s * 1.85,
                        ray_s * 0.10,
                        ray_s * 0.045,
                    ));
                    let a = cover(rd);
                    if a > 0.0 {
                        let belly = (uy / (ray_s * 0.72)).clamp(0.0, 1.0);
                        color = color.mix(
                            ray_color.mix(ray_belly, belly * belly * 0.40),
                            a,
                        );
                        for dir in [-1.0f32, 1.0] {
                            let eye = ellipse(
                                ux,
                                uy,
                                ray_s * 0.78,
                                dir * ray_s * 0.16,
                                ray_s * 0.075,
                                ray_s * 0.075,
                            );
                            color = color.mix(eye_dark, cover(eye) * a);
                        }
                    }
                }
            }

            // 灯笼鱼：圆钝的身子、大眼、咧嘴，头顶斜挑一根钓竿。
            for (fx, fy, flen) in &lurkers {
                let flen = *flen;
                let dx = px - *fx;
                let dy = py - *fy;
                if dx.abs() > flen * 2.0 || dy.abs() > flen * 1.8 {
                    continue;
                }
                let mut bd = ellipse(dx, dy, 0.0, 0.0, flen, flen * 0.62);
                for dir in [-1.0f32, 1.0] {
                    bd = bd.min(capsule(
                        dx,
                        dy,
                        -flen * 0.82,
                        0.0,
                        -flen * 1.34,
                        dir * flen * 0.55,
                        flen * 0.12,
                    ));
                }
                let a = cover(bd);
                if a > 0.0 {
                    color = color.mix(lurker_color, a);
                    let sclera = ellipse(
                        dx,
                        dy,
                        flen * 0.30,
                        -flen * 0.12,
                        flen * 0.27,
                        flen * 0.27,
                    );
                    color = color.mix(eye_pale, cover(sclera) * a * 0.80);
                    let pupil = ellipse(
                        dx,
                        dy,
                        flen * 0.35,
                        -flen * 0.12,
                        flen * 0.13,
                        flen * 0.13,
                    );
                    color = color.mix(eye_dark, cover(pupil) * a);
                    let jaw = capsule(
                        dx,
                        dy,
                        flen * 0.22,
                        flen * 0.34,
                        flen * 0.70,
                        flen * 0.22,
                        flen * 0.045,
                    );
                    color = color.mix(mouth_color, cover(jaw) * a);
                }
                // 钓竿与竿梢的光球。
                let tip = (flen * 1.02, -flen * 1.34);
                let rod = capsule(
                    dx,
                    dy,
                    flen * 0.12,
                    -flen * 0.55,
                    tip.0,
                    tip.1,
                    flen * 0.035,
                );
                color = color.mix(lurker_color, cover(rod) * 0.90);
                let reach =
                    ((dx - tip.0).powi(2) + (dy - tip.1).powi(2)).sqrt();
                let glow = (1.0 - reach / (flen * 0.95)).max(0.0);
                color = color.over(lure_color, glow * glow * 0.30);
                let bulb =
                    ellipse(dx, dy, tip.0, tip.1, flen * 0.13, flen * 0.13);
                color = color.mix(lure_color, cover(bulb) * 0.95);
            }

            // 水母：先铺一圈光，再画触须，最后扣上伞盖。
            for (jx, jy, jr) in jellies {
                let jry = jr * 0.76;
                let gd = ((px - jx).powi(2) + (py - jy).powi(2)).sqrt();
                let glow = (1.0 - gd / (jr * 3.2)).max(0.0);
                color = color.over(glow_color, glow * glow * 0.13);

                if py > jy - jry
                    && py < jy + jry * 4.6
                    && (px - jx).abs() < jr * 1.7
                {
                    // 触须：六根向下飘的细带，越往下越淡越细。
                    let strands = 6u32;
                    for k in 0..strands {
                        let off =
                            (k as f32 / (strands - 1) as f32 - 0.5) * jr * 1.5;
                        let len = jry * (2.4 + rand(seed, 80 + k as u64) * 1.8);
                        let phase = rand(seed, 90 + k as u64) * tau;
                        for seg in 0..4u32 {
                            let t0 = seg as f32 / 4.0;
                            let t1 = (seg as f32 + 1.0) / 4.0;
                            let wig =
                                |t: f32| (t * 3.0 + phase).sin() * jr * 0.20;
                            let a0 =
                                (jx + off + wig(t0), jy + jry * 0.3 + len * t0);
                            let a1 =
                                (jx + off + wig(t1), jy + jry * 0.3 + len * t1);
                            let d = capsule(
                                px,
                                py,
                                a0.0,
                                a0.1,
                                a1.0,
                                a1.1,
                                (jr * 0.05 * (1.0 - t0 * 0.6)).max(1.0),
                            );
                            let c = cover(d) * (0.36 - 0.28 * t0);
                            if c > 0.0 {
                                color = color.mix(tentacle_color, c);
                            }
                        }
                    }

                    // 伞盖：上半是椭圆，下沿带一道波浪形的裙边。
                    let hem = jy
                        + jry * 0.30
                        + ((px - jx) / jr * tau * 2.6).sin() * jry * 0.12;
                    let bell = ellipse(px, py, jx, jy, jr, jry).max(py - hem);
                    let bc = cover(bell);
                    if bc > 0.0 {
                        let shade =
                            ((py - (jy - jry)) / (jry * 2.0)).clamp(0.0, 1.0);
                        color = color
                            .over(bell_top.mix(bell_deep, shade), bc * 0.62);
                        // 伞内四道筋，顺着伞盖往下收。
                        for k in 0..4u32 {
                            let off = (k as f32 / 3.0 - 0.5) * jr * 1.1;
                            let rib = capsule(
                                px,
                                py,
                                jx + off,
                                jy - jry * 0.62,
                                jx + off * 0.72,
                                jy + jry * 0.24,
                                (jr * 0.030).max(1.0),
                            );
                            color =
                                color.mix(bell_deep, cover(rib) * bc * 0.55);
                        }
                        // 伞顶一抹高光。
                        let cap = ellipse(
                            px,
                            py,
                            jx - jr * 0.18,
                            jy - jry * 0.30,
                            jr * 0.46,
                            jry * 0.40,
                        );
                        color =
                            color.over(glow_color, cover(cap).min(bc) * 0.15);
                        // 裙边提亮一档。
                        let span = (1.0 - ((px - jx) / jr).powi(2)).max(0.0);
                        let rim =
                            (1.0 - ((py - hem).abs() / 2.0)).max(0.0) * span;
                        color = color.over(glow_color, rim * 0.10);
                    }
                }
            }

            // 近礁：压在最前面，鱼群和水母会被它挡住一截。
            let nt = near_top[col];
            if py > nt {
                let id = near_id[col];
                let inside_hole = id == 1
                    && ellipse(px, py, hole_x, hole_y, hole_rx, hole_ry) < 0.0;
                if !inside_hole {
                    let deep = ((py - nt) / (hf * 0.26)).clamp(0.0, 1.0);
                    let rock = near_rock[id as usize % near_rock.len()]
                        .mix(abyss, deep * 0.70);
                    color = color.mix(rock, (py - nt).clamp(0.0, 1.0));
                    let rim = (1.0 - (py - nt) / (min_side * 0.004)).max(0.0);
                    color = color.over(shaft_color, rim * rim * 0.13);
                } else {
                    // 石孔边缘留一线亮边，孔里透出后面的水。
                    let hd = ellipse(px, py, hole_x, hole_y, hole_rx, hole_ry);
                    let edge = (1.0 - hd.abs() / 2.2).max(0.0);
                    color = color.over(shaft_color, edge * edge * 0.16);
                }
            }

            // 海鳗：一节节身子扭着滑过，头在最前面。
            {
                let dx = px - moray[0].0;
                let dy = py - moray[0].1;
                if dx.abs() < wf * 0.30 && dy.abs() < hf * 0.16 {
                    let mut md = f32::INFINITY;
                    for w in moray.windows(2) {
                        md = md.min(capsule(
                            px, py, w[0].0, w[0].1, w[1].0, w[1].1, moray_r,
                        ));
                    }
                    let a = cover(md);
                    if a > 0.0 {
                        color = color.mix(moray_color, a);
                        let head = moray[moray.len() - 1];
                        let hd = ellipse(
                            px,
                            py,
                            head.0 + moray_r * 0.35,
                            head.1,
                            moray_r * 1.05,
                            moray_r * 0.85,
                        );
                        color = color.mix(moray_color, cover(hd) * 0.95);
                        let eye = ellipse(
                            px,
                            py,
                            head.0 + moray_r * 0.55,
                            head.1 - moray_r * 0.30,
                            moray_r * 0.22,
                            moray_r * 0.22,
                        );
                        color = color.mix(eye_pale, cover(eye) * 0.85);
                        let jaw = capsule(
                            px,
                            py,
                            head.0 + moray_r * 0.20,
                            head.1 + moray_r * 0.45,
                            head.0 + moray_r * 1.20,
                            head.1 + moray_r * 0.30,
                            moray_r * 0.12,
                        );
                        color = color.mix(mouth_color, cover(jaw) * 0.75);
                    }
                }
            }

            // 假山：近礁脚边堆着的圆石，顶上一线水光。
            for (bx, by, br) in &boulders {
                let dx = px - *bx;
                let dy = py - *by;
                if dx.abs() > br * 1.2 || dy.abs() > br * 1.2 {
                    continue;
                }
                let bd = ellipse(dx, dy, 0.0, 0.0, *br, *br * 0.86);
                let a = cover(bd);
                if a > 0.0 {
                    let shade =
                        ((dy / (br * 0.86) + 1.0) * 0.5).clamp(0.0, 1.0);
                    color =
                        color.mix(boulder_color.mix(abyss, shade * 0.55), a);
                    let rim = (1.0 - (dy + br * 0.72).abs() / (br * 0.34))
                        .max(0.0)
                        * (1.0 - (dx / br).powi(2)).max(0.0);
                    color = color.over(shaft_color, rim * rim * 0.14);
                }
            }

            put(image, x, y, color, 1.5, seed);
        }
    }

    // 气泡：几串往上飘的小圆环，越往上越稀。
    let bubble_color = RgbF::hsl(hue - 30.0, 0.20, 0.80);
    for k in 0..4u64 {
        let x0 = (0.12 + rand(seed, 500 + k) * 0.72) * wf;
        let y0 = (0.62 + rand(seed, 510 + k) * 0.26) * hf;
        let count = 5 + (rand(seed, 520 + k) * 4.0) as u32;
        for b in 0..count {
            let slot = k * 16 + b as u64;
            let bx = x0 + (rand(seed, 530 + slot) - 0.5) * min_side * 0.030;
            let by = y0
                - b as f32 * hf * 0.034
                - rand(seed, 540 + slot) * hf * 0.010;
            let r =
                (min_side * (0.004 + rand(seed, 550 + slot) * 0.005)).max(1.0);
            let reach = r + 2.0;
            let xi0 = (bx - reach).max(0.0) as u32;
            let xi1 = ((bx + reach).min(wf - 1.0)) as u32;
            let yi0 = (by - reach).max(0.0) as u32;
            let yi1 = ((by + reach).min(hf - 1.0)) as u32;
            for yy in yi0..=yi1 {
                for xx in xi0..=xi1 {
                    let d = ((xx as f32 - bx).powi(2)
                        + (yy as f32 - by).powi(2))
                    .sqrt()
                        - r;
                    let ring = (1.0 - d.abs() / 1.2).max(0.0);
                    if ring > 0.0 {
                        blend(image, xx, yy, bubble_color, ring * 0.28);
                    }
                }
            }
        }
    }

    // 悬浮颗粒：细碎的光点，越靠下越稀。
    for k in 0..56u64 {
        let x = (rand(seed, 200 + k * 3) * wf).round();
        let y = (rand(seed, 201 + k * 3) * hf).round();
        let alpha = 0.14 + rand(seed, 202 + k * 3) * 0.30;
        if x >= 0.0 && y >= 0.0 && (x as u32) < width && (y as u32) < height {
            blend(
                image,
                x as u32,
                y as u32,
                RgbF::hsl(hue + 30.0, 0.24, 0.78),
                alpha,
            );
        }
    }
}

fn river_night(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);

    let sky_top = RgbF::hsl(hue, 0.42, 0.040);
    let sky_low = RgbF::hsl(hue + 14.0, 0.40, 0.130);
    let ridge_far = RgbF::hsl(hue + 6.0, 0.30, 0.060);
    let ridge_near = RgbF::hsl(hue + 2.0, 0.32, 0.040);
    let bank = RgbF::hsl(hue + 8.0, 0.26, 0.040);
    let water_deep = RgbF::hsl(hue + 10.0, 0.46, 0.060);
    let water_light = RgbF::hsl(hue - 16.0, 0.30, 0.50);
    let tree = RgbF::hsl(hue, 0.22, 0.024);
    let moon_disc = RgbF::hsl(hue - 30.0, 0.16, 0.86);
    let moon_crater = RgbF::hsl(hue - 30.0, 0.18, 0.55);

    // 河谷压在山脊中线处，月亮也放在同一条线上，倒影才落在河面里。
    let axis = 0.54 + (rand(seed, 1) - 0.5) * 0.10;
    let moon_x = axis;
    let moon_y = 0.19 + (rand(seed, 2) - 0.5) * 0.04;
    let moon_r = min_side * (0.045 + rand(seed, 3) * 0.012);
    let shore = 0.58;

    let far_phase = rand(seed, 4) * std::f32::consts::TAU;
    let near_phase = rand(seed, 5) * std::f32::consts::TAU;
    let mut far = Vec::with_capacity(width as usize);
    let mut near = Vec::with_capacity(width as usize);
    for x in 0..width {
        let u = x as f32 / wf;
        let wave = (u * 2.6 * std::f32::consts::TAU + far_phase).sin() * 0.020
            + (u * 6.4 * std::f32::consts::TAU + far_phase * 1.7).sin() * 0.009;
        let dip = 0.20 * (-((u - axis) / 0.115).powi(2)).exp();
        far.push(0.30 + wave + dip * 0.55);
        let wave2 = (u * 3.4 * std::f32::consts::TAU + near_phase).sin()
            * 0.024
            + (u * 8.1 * std::f32::consts::TAU + near_phase * 1.3).sin()
                * 0.010;
        near.push(0.44 + wave2 + dip);
    }

    let meander = rand(seed, 6) * 3.0;
    let river_center = |t: f32| axis + (t * 3.2 + meander).sin() * 0.020 * t;
    let river_half = |t: f32| 0.018 + 0.42 * t.powf(1.15);

    for y in 0..height {
        let ny = y as f32 / hf;
        let py = y as f32;
        let sky = sky_top.mix(sky_low, (ny / shore).min(1.0).powf(1.6));
        for x in 0..width {
            let nx = x as f32 / wf;
            let mut color = sky;

            // 月光在天空里的散射，给月亮一圈光晕。
            let dmx = (nx - moon_x) * wf;
            let dmy = (ny - moon_y) * hf;
            let halo = min_side * 0.30;
            let dm2 = dmx * dmx + dmy * dmy;
            if dm2 < halo * halo {
                let fade = 1.0 - dm2 / (halo * halo);
                color = color.over(
                    RgbF::hsl(hue - 22.0, 0.30, 0.34),
                    fade * fade * 0.30,
                );
            }

            if ny >= near[x as usize] {
                color = ridge_near;
            } else if ny >= far[x as usize] {
                color = ridge_far;
            }

            if ny >= shore {
                let t = ((ny - shore) / (1.0 - shore)).clamp(0.0, 1.0);
                let cx = river_center(t);
                let half = river_half(t);
                let off = (nx - cx).abs();
                if off <= half {
                    // 水面：靠近岸边浅、河道中间深。
                    let edge = (off / half).clamp(0.0, 1.0);
                    let mut water = water_deep.mix(sky_low, edge * 0.35);
                    // 月亮倒影：一条随涟漪抖动、越近越宽的亮带。
                    let sigma = 0.020 + 0.10 * t;
                    let drift =
                        (py / (min_side * 0.10) * std::f32::consts::TAU).sin()
                            * 0.012
                            * t;
                    let refl = (-((nx - cx - drift) / sigma).powi(2)).exp();
                    let ripple = ((py / (min_side * 0.030)
                        * std::f32::consts::TAU)
                        + (nx * 9.0).sin() * 0.8)
                        .sin()
                        * 0.5
                        + 0.5;
                    let streak = refl
                        * (0.25 + 0.75 * ripple.powi(3))
                        * (0.35 + 0.65 * t);
                    water = water.over(water_light, streak * 0.85);
                    // 细横纹把水面从一块纯色里拉出来。
                    let line =
                        (py / (min_side * 0.018) * std::f32::consts::TAU).sin();
                    water = water.mix(water_deep, line.max(0.0) * 0.14);
                    color = water;
                } else {
                    // 河岸：紧贴水面的地方被月光照亮，越往外越暗。
                    let lit =
                        (-((off - half) / (min_side * 0.05)).powi(2)).exp();
                    color = bank.over(water_light, lit * 0.10);
                }
            }

            put(image, x, y, color, 1.5, seed);
        }
    }

    // 星点：只落在远山脊线以上的天空里。
    let stars = ((wf * hf / 70_000.0) as usize).clamp(24, 260) as u64;
    for i in 0..stars {
        let sx = (rand(seed, 700 + i * 3) * wf) as u32;
        let sy = (rand(seed, 701 + i * 3) * shore * hf) as u32;
        if sx >= width || sy >= height {
            continue;
        }
        if (sy as f32) >= far[sx as usize] * hf {
            continue;
        }
        let bright = 0.20 + rand(seed, 702 + i * 3) * 0.55;
        let star = RgbF::hsl(hue - 10.0, 0.14, 0.90);
        if rand(seed, 703 + i * 3) > 0.88 {
            let r = 1.0;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let px = sx as i32 + dx;
                    let py = sy as i32 + dy;
                    if px < 0 || py < 0 {
                        continue;
                    }
                    if px as u32 >= width || py as u32 >= height {
                        continue;
                    }
                    let d = ((dx * dx + dy * dy) as f32).sqrt();
                    let a = (1.0 - d / 1.6).clamp(0.0, 1.0) * bright;
                    blend(image, px as u32, py as u32, star, a);
                }
            }
            let _ = r;
        } else {
            blend(image, sx, sy, star, bright);
        }
    }

    // 月亮：柔光 + 实心圆盘 + 几块环形山。
    let halo_r = moon_r * 3.2;
    let mx = moon_x * wf;
    let my = moon_y * hf;
    let x0 = (mx - halo_r).max(0.0) as u32;
    let x1 = ((mx + halo_r).min(wf - 1.0)) as u32;
    let y0 = (my - halo_r).max(0.0) as u32;
    let y1 = ((my + halo_r).min(hf - 1.0)) as u32;
    let glow = RgbF::hsl(hue - 24.0, 0.26, 0.62);
    for py in y0..=y1 {
        for px in x0..=x1 {
            let d =
                ((px as f32 - mx).powi(2) + (py as f32 - my).powi(2)).sqrt();
            if d > halo_r {
                continue;
            }
            let halo = (1.0 - d / halo_r).powi(2) * 0.55;
            blend(image, px, py, glow, halo);
            let disc = cover(d - moon_r);
            if disc > 0.0 {
                let mut surface = moon_disc;
                for c in 0..5u64 {
                    let cx = mx + (rand(seed, 800 + c) - 0.5) * moon_r * 1.2;
                    let cy = my + (rand(seed, 810 + c) - 0.5) * moon_r * 1.2;
                    let rr = moon_r * (0.10 + rand(seed, 820 + c) * 0.18);
                    let cd = ((px as f32 - cx).powi(2)
                        + (py as f32 - cy).powi(2))
                    .sqrt();
                    surface = surface.mix(moon_crater, cover(cd - rr) * 0.45);
                }
                blend(image, px, py, surface, disc);
            }
        }
    }

    // 两岸的树：越高越远越小越淡，越靠下越大越黑，拉开纵深。
    let trees = 44u64;
    for i in 0..trees {
        let base_y = 0.63 + rand(seed, 900 + i * 9) * 0.36;
        let t = ((base_y - 0.63) / 0.36).clamp(0.0, 1.0);
        let left = rand(seed, 901 + i * 9) > 0.5;
        let rt = (base_y - shore) / (1.0 - shore);
        let cx = river_center(rt);
        let half = river_half(rt);
        let margin = 0.012 + rand(seed, 902 + i * 9) * 0.16;
        let tx = if left {
            cx - half - margin
        } else {
            cx + half + margin
        };
        if !(0.01..0.99).contains(&tx) {
            continue;
        }
        let h = (0.055 + rand(seed, 903 + i * 9) * 0.075) * (0.6 + 0.7 * t);
        let hw = h * hf * (0.30 + rand(seed, 904 + i * 9) * 0.10);
        let color = tree.mix(sky_low, 0.32 * (1.0 - t));
        let x_px = tx * wf;
        let y_base = base_y * hf;
        let y_apex = (base_y - h) * hf;
        let px0 = (x_px - hw).max(0.0) as u32;
        let px1 = ((x_px + hw).min(wf - 1.0)) as u32;
        let py0 = y_apex.max(0.0) as u32;
        let py1 = (y_base.min(hf - 1.0)) as u32;
        for py in py0..=py1 {
            for px in px0..=px1 {
                let d = cone(
                    px as f32 - x_px,
                    y_base - py as f32,
                    hw,
                    y_base - y_apex,
                );
                let a = cover(d);
                if a > 0.0 {
                    blend(image, px, py, color, a);
                }
            }
        }
    }
}

/// 冬日小镇：2D 横版游戏的取景——两道山脊压在天边，山脚铺开一片雪原，
/// 一条小溪从山口蜿蜒到画面底边，把小镇分成左右两岸；岸上散着几栋压雪的
/// 房子，小路从底边绕上来，在溪上架一小段木桥。
///
/// 横版游戏的纵深不靠透视，靠「层」：每层压在自己的一条地平线上，前后用
/// 明度差分开。所以这里全是平涂剪影，只在雪面、水面和窗里留一点光。
fn winter(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tint = (hue - 210.0) * 0.06;

    let sky_top = RgbF::hsl(226.0 + tint, 0.44, 0.036);
    let sky_low = RgbF::hsl(212.0 + tint, 0.32, 0.150);
    let glow = RgbF::hsl(200.0 + tint, 0.24, 0.440);
    let rock_far = RgbF::hsl(222.0 + tint, 0.34, 0.098);
    let snow_far = RgbF::hsl(210.0 + tint, 0.26, 0.370);
    let rock_near = RgbF::hsl(218.0 + tint, 0.32, 0.048);
    let snow_near = RgbF::hsl(206.0 + tint, 0.24, 0.500);
    let water = RgbF::hsl(204.0 + tint, 0.38, 0.105);
    let water_lit = RgbF::hsl(196.0 + tint, 0.34, 0.300);
    let field = RgbF::hsl(208.0 + tint, 0.22, 0.335);
    let field_deep = RgbF::hsl(214.0 + tint, 0.30, 0.115);
    let field_edge = RgbF::hsl(214.0 + tint, 0.32, 0.085);
    let path = RgbF::hsl(32.0, 0.13, 0.320);
    let path_deep = RgbF::hsl(30.0, 0.20, 0.150);
    let needle = RgbF::hsl(188.0 + tint, 0.24, 0.036);
    let pine_snow = RgbF::hsl(202.0 + tint, 0.16, 0.420);
    let wall = RgbF::hsl(214.0 + tint, 0.14, 0.076);
    let wall_warm = RgbF::hsl(216.0 + tint, 0.12, 0.094);
    let roof = RgbF::hsl(212.0 + tint, 0.16, 0.022);
    let lit = RgbF::hsl(36.0, 0.72, 0.610);
    let smoke = RgbF::hsl(210.0 + tint, 0.10, 0.260);
    let wood = RgbF::hsl(26.0, 0.24, 0.135);
    let bird = RgbF::hsl(220.0 + tint, 0.20, 0.014);
    let flake = RgbF::hsl(206.0 + tint, 0.20, 0.780);

    // 两道山脊：每座山是一个三角峰，取所有峰里最高的边，峰间自然成谷。
    // 近山的山脚正好压在雪原的地平线上，山与镇前后叠着。
    let peaks = |count: u64, base_y: f32, h_max: f32, slot: u64| {
        let mut out = vec![base_y; width as usize];
        for i in 0..count {
            let slot_x = (i as f32 + 0.5) / count as f32;
            let jitter = (rand(seed, slot + i * 3) - 0.5) * 0.14;
            let cx = (0.04 + slot_x * 0.92 + jitter).clamp(0.0, 1.0) * wf;
            let h = h_max * (0.55 + rand(seed, slot + 1 + i * 3) * 0.45);
            let half = h * hf * (0.85 + rand(seed, slot + 2 + i * 3) * 1.15);
            for (x, slot_y) in out.iter_mut().enumerate() {
                let dx = (x as f32 - cx).abs();
                if dx < half {
                    let top = base_y - h * (1.0 - dx / half);
                    if top < *slot_y {
                        *slot_y = top;
                    }
                }
            }
        }
        out
    };
    let far = peaks(4, 0.520, 0.190, 100);
    let near = peaks(3, 0.664, 0.240, 200);

    // 雪原的地平线：几处缓坡压着房子的地基，两边才有起伏。
    let ground = |nx: f32| -> f32 {
        0.706 + (nx * 3.4 + 0.5).sin() * 0.012 + (nx * 8.3 + 1.7).sin() * 0.004
    };

    for y in 0..height {
        let ny = y as f32 / hf;
        let sky = sky_top.mix(sky_low, (ny / 0.62).min(1.0).powf(1.25));
        for x in 0..width {
            let nx = x as f32 / wf;
            let mut color = sky;

            // 暮光：太阳落到山后面，只在地平线留一团冷白。
            let dxs = (nx - 0.58) * wf;
            let dys = (ny - 0.60) * hf;
            let halo = min_side * 0.48;
            let ds2 = dxs * dxs + dys * dys;
            if ds2 < halo * halo {
                let fade = 1.0 - ds2 / (halo * halo);
                color = color.over(glow, fade * fade * 0.28);
            }

            let far_y = far[x as usize];
            let near_y = near[x as usize];
            let jag = (nx * 19.0).sin() * 0.013 + (nx * 57.0).sin() * 0.006;
            let g_top = ground(nx);

            if ny >= g_top {
                let t = ((ny - g_top) / (1.0 - g_top)).clamp(0.0, 1.0);
                // 雪原：上沿亮、往下沉，起伏处压一道暗影，雪面才有坡。
                let mut snow_field = field.mix(field_deep, 0.10 + t * 0.62);
                let swell = (nx * 5.4 + 0.9).sin() * 0.5 + 0.5;
                snow_field = snow_field.mix(field_deep, swell * t * 0.22);
                // 岸线：雪原的上沿描一道深色，这一层「边」最见横版画面的功夫。
                if ny - g_top < 0.006 {
                    let k = 1.0 - (ny - g_top) / 0.006;
                    snow_field = snow_field.mix(field_edge, k * 0.50);
                }

                // 小溪：从山脚一路蜿蜒到底边，越近越宽；水边压一道亮雪。
                let sx = 0.48 + 0.11 * (t * 2.2 + 0.2).sin();
                let sh = (0.008 + 0.034 * t.powf(1.3)) * wf;
                let sd = (nx - sx).abs() * wf - sh;
                if sd < 0.0 {
                    let q = ((nx - sx).abs() * wf / sh).clamp(0.0, 1.0);
                    let ripple =
                        ((nx * 46.0 + ny * 17.0).sin() * 0.5 + 0.5).powi(4);
                    let mut w = water.mix(
                        water_lit,
                        (1.0 - q).powf(1.4) * 0.34 + ripple * 0.46,
                    );
                    w = w.mix(water, q.powf(3.0) * 0.42);
                    color = w;
                } else {
                    color = snow_field;
                    if sd < 3.0 {
                        let k = 1.0 - sd / 3.0;
                        color = color.mix(snow_near, k * 0.34);
                    }
                }
            } else if ny >= near_y {
                color = rock_near;
                let cap = (0.664 - near_y) * 0.46 + jag;
                if cap > 0.015 {
                    let a =
                        ((near_y + cap + 0.004 - ny) / 0.004).clamp(0.0, 1.0);
                    if a > 0.0 {
                        let k = ((ny - near_y) / cap).clamp(0.0, 1.0);
                        color = color.mix(snow_near, a * (0.94 - 0.22 * k));
                    }
                }
            } else if ny >= far_y {
                let below = ((ny - far_y) / (near_y - far_y).max(0.001))
                    .clamp(0.0, 1.0);
                color = rock_far.mix(rock_near, below * 0.55);
                let cap = (0.520 - far_y) * 0.60 + jag;
                if cap > 0.015 {
                    let a =
                        ((far_y + cap + 0.004 - ny) / 0.004).clamp(0.0, 1.0);
                    if a > 0.0 {
                        let k = ((ny - far_y) / cap).clamp(0.0, 1.0);
                        color = color.mix(snow_far, a * (0.94 - 0.24 * k));
                    }
                }
            }

            put(image, x, y, color, 1.5, seed);
        }
    }

    // 小路：左岸一条通到镇里，右岸一条绕过木桥上坡，另有两条短岔路把
    // 各家门连起来。折线越靠画面底边越宽，近大远小。
    let main_left: [(f32, f32); 5] = [
        (0.340, 1.020),
        (0.372, 0.952),
        (0.352, 0.884),
        (0.320, 0.822),
        (0.300, 0.796),
    ];
    let main_right: [(f32, f32); 4] = [
        (0.700, 1.020),
        (0.716, 0.950),
        (0.690, 0.912),
        (0.640, 0.900),
    ];
    let cross: [(f32, f32); 5] = [
        (0.545, 0.899),
        (0.500, 0.884),
        (0.440, 0.866),
        (0.386, 0.846),
        (0.330, 0.818),
    ];
    let to_right_house: [(f32, f32); 4] = [
        (0.690, 0.912),
        (0.742, 0.884),
        (0.780, 0.846),
        (0.790, 0.806),
    ];
    let far_pair: [(f32, f32); 3] =
        [(0.842, 0.792), (0.874, 0.776), (0.904, 0.760)];
    let left_pair: [(f32, f32); 4] = [
        (0.198, 0.766),
        (0.240, 0.774),
        (0.276, 0.788),
        (0.300, 0.796),
    ];
    for pts in [
        &main_left[..],
        &main_right[..],
        &cross[..],
        &to_right_house[..],
        &far_pair[..],
        &left_pair[..],
    ] {
        trail(image, pts, path, path_deep);
    }

    // 木桥：溪上的一段平桥，桥面压雪，两头各一根柱子扎进水里。
    let deck_y = 0.899 * hf;
    let deck_mid = 0.590 * wf;
    let deck_half = 0.045 * wf;
    let deck_thick = min_side * 0.009;
    let bx0 = (deck_mid - deck_half - 2.0).max(0.0) as u32;
    let bx1 = ((deck_mid + deck_half + 2.0).min(wf - 1.0)) as u32;
    let by0 = (deck_y - deck_thick - 2.0).max(0.0) as u32;
    let by1 = ((deck_y + min_side * 0.040).min(hf - 1.0)) as u32;
    for py in by0..=by1 {
        let fy = py as f32;
        for px in bx0..=bx1 {
            let fx = px as f32;
            let deck = ((fx - deck_mid).abs() - deck_half)
                .max((fy - deck_y).abs() - deck_thick);
            let post = {
                let left_post = capsule(
                    fx,
                    fy,
                    deck_mid - deck_half + min_side * 0.006,
                    deck_y,
                    deck_mid - deck_half + min_side * 0.006,
                    deck_y + min_side * 0.030,
                    min_side * 0.004,
                );
                let right_post = capsule(
                    fx,
                    fy,
                    deck_mid + deck_half - min_side * 0.006,
                    deck_y,
                    deck_mid + deck_half - min_side * 0.006,
                    deck_y + min_side * 0.030,
                    min_side * 0.004,
                );
                left_post.min(right_post)
            };
            let a = cover(deck.min(post));
            if a <= 0.0 {
                continue;
            }
            let mut c = wood;
            if deck <= post {
                // 木板缝：横向的深色细条，桥面才不像一块板子。
                let stripes =
                    (((fx - deck_mid) / (min_side * 0.0075)).sin() * 0.5 + 0.5)
                        .powi(3);
                c = wood.mix(roof, stripes * 0.55);
                let top = deck_y - deck_thick;
                let snow_k = ((fy - top) / (deck_thick * 1.6)).clamp(0.0, 1.0);
                c = c.mix(pine_snow, (1.0 - snow_k) * 0.50);
            }
            blend(image, px, py, c, a);
        }
    }

    // 松林分两排：后排贴着地平线，前排压到雪原上，一大一小就拉开了前后。
    let back = [
        (0.055 * wf, 0.150 * hf, 0u64),
        (0.420 * wf, 0.115 * hf, 1u64),
        (0.620 * wf, 0.125 * hf, 2u64),
        (0.690 * wf, 0.095 * hf, 3u64),
        (0.965 * wf, 0.130 * hf, 4u64),
    ];
    for (px, height, slot) in back {
        let base = ground(px / wf) * hf;
        pine(
            image,
            px,
            base,
            height,
            needle,
            pine_snow,
            seed,
            6000 + slot * 40,
        );
    }

    // 小镇：六栋压雪的房子，窗里是全画唯一的暖光。近的压住远的，一栋
    // 一栋往上叠，镇子就有了纵深。
    let houses = [
        (0.925, 0.756, 0.075, 0.044, wall),
        (0.150, 0.760, 0.095, 0.056, wall_warm),
        (0.320, 0.792, 0.110, 0.064, wall_warm),
        (0.790, 0.800, 0.100, 0.058, wall),
        (0.210, 0.935, 0.165, 0.096, wall_warm),
        (0.855, 0.980, 0.130, 0.076, wall),
    ];
    for (cx, base, w, h, shade) in houses {
        villa(
            image,
            (cx - w * 0.5) * wf,
            base * hf,
            w * wf,
            h * min_side,
            shade,
            roof,
            lit,
            smoke,
            seed,
        );
    }

    let front = [
        (0.040 * wf, 0.900 * hf, 0.240 * hf, 5u64),
        (0.425 * wf, 0.895 * hf, 0.190 * hf, 6u64),
        (0.975 * wf, 0.925 * hf, 0.210 * hf, 7u64),
    ];
    for (px, base, height, slot) in front {
        pine(
            image,
            px,
            base,
            height,
            needle,
            pine_snow,
            seed,
            6000 + slot * 40,
        );
    }

    // 小鸟：几只从右往左飞的剪影，位置错开一点才像在动。
    for i in 0..4u64 {
        let bx = (0.30 + rand(seed, 7000 + i * 3) * 0.52) * wf;
        let by = (0.185 + rand(seed, 7001 + i * 3) * 0.130) * hf;
        let size = min_side * (0.006 + rand(seed, 7002 + i * 3) * 0.005);
        draw_bird(image, bx, by, size, bird);
    }

    // 飘雪：近处几片大而虚，远处小而实，前景立刻有了纵深。
    let count = ((wf * hf / 11_000.0) as usize).clamp(60, 340) as u64;
    for i in 0..count {
        let cx = rand(seed, 8000 + i * 4) * wf;
        let cy = rand(seed, 8001 + i * 4) * hf;
        let r = min_side * (0.0009 + rand(seed, 8002 + i * 4).powi(2) * 0.0024);
        let alpha = 0.22 + rand(seed, 8003 + i * 4) * 0.55;
        let reach = r * 2.4;
        let x0 = (cx - reach).max(0.0) as u32;
        let x1 = ((cx + reach).min(wf - 1.0)) as u32;
        let y0 = (cy - reach).max(0.0) as u32;
        let y1 = ((cy + reach).min(hf - 1.0)) as u32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let dx = px as f32 - cx;
                let dy = py as f32 - cy;
                let a = cover((dx * dx + dy * dy).sqrt() - r);
                if a > 0.0 {
                    blend(image, px, py, flake, a * alpha);
                }
            }
        }
    }
}

/// 一条雪地小路：折线用胶囊并起来，宽度随画面往下变粗，近大远小。
///
/// 只画路面本身，边界靠胶囊的软边自然过渡；再叠一点横向坑洼，免得
/// 路面平得像贴纸。
fn trail(image: &mut Image, pts: &[(f32, f32)], color: RgbF, deep: RgbF) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    let min_side = wf.min(hf);
    let (mut x0, mut y0, mut x1, mut y1) = (wf, hf, 0.0f32, 0.0f32);
    for (nx, ny) in pts {
        x0 = x0.min(nx * wf);
        x1 = x1.max(nx * wf);
        y0 = y0.min(ny * hf);
        y1 = y1.max(ny * hf);
    }
    let pad = min_side * 0.03;
    let x0 = (x0 - pad).max(0.0) as u32;
    let x1 = ((x1 + pad).min(wf - 1.0)) as u32;
    let y0 = (y0 - pad).max(0.0) as u32;
    let y1 = ((y1 + pad).min(hf - 1.0)) as u32;
    let seg: Vec<(f32, f32, f32, f32)> = pts
        .windows(2)
        .map(|w| (w[0].0 * wf, w[0].1 * hf, w[1].0 * wf, w[1].1 * hf))
        .collect();
    for py in y0..=y1 {
        let fy = py as f32;
        let r = min_side * (0.0035 + 0.010 * (fy / hf));
        for px in x0..=x1 {
            let fx = px as f32;
            let mut d = 1e3f32;
            for &(ax, ay, bx, by) in &seg {
                d = d.min(capsule(fx, fy, ax, ay, bx, by, r));
            }
            let a = cover(d);
            if a <= 0.0 {
                continue;
            }
            let q = (d / r + 1.0).clamp(0.0, 1.0);
            let mut c = color.mix(deep, q.powf(1.6) * 0.85);
            let bump = ((fx * 0.9).sin() * (fy * 0.7).sin()).abs();
            c = c.mix(deep, bump * 0.10);
            blend(image, px, py, c, a);
        }
    }
}

/// 一株雪松：四层三角叠成塔形，每层顶端压一片雪。
///
/// 雪不是另画的形状，而是同一顶点、更矮更窄的一层三角——这样雪的边缘
/// 正好贴着树冠的斜边，看着才是「雪落在树上」而不是贴了个白三角。
#[allow(clippy::too_many_arguments)]
fn pine(
    image: &mut Image,
    x: f32,
    base: f32,
    height: f32,
    color: RgbF,
    snow: RgbF,
    seed: u64,
    slot: u64,
) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    let tiers = 4u64;
    let half = height * 0.30;
    let trunk_w = (height * 0.05).max(1.2);
    let x0 = (x - half - 2.0).max(0.0) as u32;
    let x1 = ((x + half + 2.0).min(wf - 1.0)) as u32;
    let y0 = (base - height - 2.0).max(0.0) as u32;
    let y1 = (base.min(hf - 1.0)) as u32;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32;
            let fy = py as f32;
            let mut shape =
                capsule(fx, fy, x, base, x, base - height * 0.30, trunk_w);
            let mut snow_d = 1e3f32;
            for t in 0..tiers {
                let frac = t as f32 / tiers as f32;
                let tier_base = base - height * (0.12 + 0.72 * frac);
                let tier_h = height * (0.34 - 0.045 * t as f32);
                let tier_half = half * (1.0 - 0.22 * t as f32);
                shape =
                    shape.min(cone(fx - x, tier_base - fy, tier_half, tier_h));
                // 雪层：顶点不动，只把高度收到四成半，宽度按比例收窄。
                let snow_h = tier_h * 0.45;
                let up = tier_base - fy - (tier_h - snow_h);
                snow_d = snow_d.min(cone(
                    fx - x,
                    up,
                    tier_half * (snow_h / tier_h) * 0.95,
                    snow_h,
                ));
            }
            let a = cover(shape);
            if a > 0.0 {
                blend(image, px, py, color, a);
                let sa = cover(snow_d);
                if sa > 0.0 {
                    // 雪的厚度随机一点，每株树的积雪才不一样。
                    let thick = 0.62 + rand(seed, slot + 9) * 0.24;
                    blend(image, px, py, snow, sa * thick * a);
                }
            }
        }
    }
}

/// 一栋小别墅：墙、双坡屋顶、压着雪的屋面、烟囱与三道暖窗。
#[allow(clippy::too_many_arguments)]
fn villa(
    image: &mut Image,
    x: f32,
    base: f32,
    w: f32,
    h: f32,
    wall: RgbF,
    roof: RgbF,
    lit: RgbF,
    smoke: RgbF,
    seed: u64,
) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    let top = base - h;
    let roof_h = h * 0.85;
    let eave = w * 0.09;
    let apex_x = x + w * 0.5;
    let apex_y = top - roof_h;
    let snow = RgbF::hsl(204.0, 0.20, 0.42);
    let x0 = (x - eave - 2.0).max(0.0) as u32;
    let x1 = ((x + w + eave + 2.0).min(wf - 1.0)) as u32;
    let y0 = (apex_y - 2.0).max(0.0) as u32;
    let y1 = (base.min(hf - 1.0)) as u32;

    let win_y = top + h * 0.50;
    let win_hw = w * 0.070;
    let win_hh = h * 0.14;
    let chim_x = x + w * 0.76;
    let chim_top = apex_y - h * 0.10;
    let chim_hw = w * 0.045;
    let chim_bottom = top + h * 0.18;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32;
            let fy = py as f32;
            let wall_d = ((fx - x - w * 0.5).abs() - w * 0.5)
                .max((fy - top - h * 0.5).abs() - h * 0.5);
            let roof_d = cone(fx - apex_x, top - fy, w * 0.5 + eave, roof_h);
            // 烟囱：屋顶右侧伸出来的一段方柱，下端埋进屋面里。
            let chim = ((fx - chim_x).abs() - chim_hw).max(
                (fy - (chim_top + chim_bottom) * 0.5).abs()
                    - (chim_bottom - chim_top) * 0.5,
            );
            let d = wall_d.min(roof_d).min(chim);
            let a = cover(d);
            if a <= 0.0 {
                continue;
            }

            let mut color = if chim < wall_d.min(roof_d) || roof_d < wall_d {
                roof
            } else {
                wall
            };

            // 屋面雪：与屋顶同顶点、更矮的一层，只盖住上半坡。
            let snow_h = roof_h * 0.62;
            let snow_d = cone(
                fx - apex_x,
                (top - fy) - (roof_h - snow_h),
                (w * 0.5 + eave) * (snow_h / roof_h) * 0.98,
                snow_h,
            );
            let sa = cover(snow_d);
            if sa > 0.0 {
                color = color.mix(snow, sa * 0.92);
            }

            // 暖窗：晕按到窗心距离衰减，窗本身是实心亮块。
            for k in 0..3u64 {
                let cx = x + w * (0.24 + 0.26 * k as f32);
                let dx = (fx - cx).abs() - win_hw;
                let dy = (fy - win_y).abs() - win_hh;
                let win = dx.max(dy);
                let glow = (-(((fx - cx) / (w * 0.30)).powi(2)
                    + ((fy - win_y) / (h * 0.40)).powi(2)))
                .exp();
                color = color.over(lit, glow * 0.30);
                let wa = cover(win);
                if wa > 0.0 {
                    color = color.mix(lit, wa * 0.92);
                }
            }

            blend(image, px, py, color, a);
        }
    }

    // 炊烟：几团越来越淡的圆，从烟囱口往上飘。
    for i in 0..6u64 {
        let t = (i as f32 + 1.0) / 6.0;
        let rise = h * 0.55 * t;
        let drift = (rand(seed, 7100 + i) - 0.5) * w * 0.30 * t;
        let r = w * (0.035 + 0.055 * t);
        let cx = chim_x + drift;
        let cy = chim_top - rise;
        let alpha = 0.30 * (1.0 - t);
        let x0 = (cx - r * 1.6).max(0.0) as u32;
        let x1 = ((cx + r * 1.6).min(wf - 1.0)) as u32;
        let y0 = (cy - r * 1.6).max(0.0) as u32;
        let y1 = ((cy + r * 1.6).min(hf - 1.0)) as u32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let dx = px as f32 - cx;
                let dy = py as f32 - cy;
                let a = cover((dx * dx + dy * dy).sqrt() - r);
                if a > 0.0 {
                    blend(image, px, py, smoke, a * alpha);
                }
            }
        }
    }
}

/// 一只远处的小鸟：两段短弧拼成一个浅浅的「V」。
fn draw_bird(image: &mut Image, x: f32, y: f32, size: f32, color: RgbF) {
    let wf = image.width as f32;
    let hf = image.height as f32;
    let thin = (size * 0.22).max(0.6);
    let x0 = (x - size * 1.4).max(0.0) as u32;
    let x1 = ((x + size * 1.4).min(wf - 1.0)) as u32;
    let y0 = (y - size * 0.8).max(0.0) as u32;
    let y1 = ((y + size * 0.8).min(hf - 1.0)) as u32;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32;
            let fy = py as f32;
            let d = capsule(fx, fy, x - size, y + size * 0.35, x, y, thin)
                .min(capsule(fx, fy, x, y, x + size, y + size * 0.35, thin));
            let a = cover(d);
            if a > 0.0 {
                blend(image, px, py, color, a * 0.85);
            }
        }
    }
}

/// 按色标做分段线性插值。
fn ramp(stops: &[(f32, RgbF)], t: f32) -> RgbF {
    let Some(first) = stops.first() else {
        return RgbF::of(Rgb::new(0, 0, 0));
    };
    if t <= first.0 {
        return first.1;
    }
    for pair in stops.windows(2) {
        let (low_t, low_c) = pair[0];
        let (high_t, high_c) = pair[1];
        if t <= high_t {
            return low_c.mix(high_c, (t - low_t) / (high_t - low_t));
        }
    }
    stops[stops.len() - 1].1
}

/// 写一个像素：夹到 0..255，并叠一点抖动噪点。
fn put(image: &mut Image, x: u32, y: u32, color: RgbF, grain: f32, seed: u64) {
    let index = (y as usize * image.width as usize + x as usize) * 4;
    let noise = (rand(seed ^ 0x9E37_79B9, ((y as u64) << 32) | x as u64) - 0.5)
        * 2.0
        * grain;
    let channel = |value: f32| (value + noise).clamp(0.0, 255.0).round() as u8;
    image.pixels[index] = channel(color.r);
    image.pixels[index + 1] = channel(color.g);
    image.pixels[index + 2] = channel(color.b);
    image.pixels[index + 3] = 255;
}

/// 从 `(seed, slot)` 派生一个 0..1 的确定值。
fn rand(seed: u64, slot: u64) -> f32 {
    let mut h = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ slot.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^= h >> 33;
    (h >> 40) as f32 / 16_777_216.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette;

    fn base() -> Rgb {
        Rgb::new(0x2E, 0x6A, 0x8A)
    }

    #[test]
    fn size_and_opacity() {
        for style in Style::ALL {
            let image = generate(style, 64, 40, DEFAULT_SEED, base());
            assert_eq!(image.width, 64);
            assert_eq!(image.height, 40);
            assert_eq!(image.pixels.len(), 64 * 40 * 4);
            assert!(
                image.pixels.chunks_exact(4).all(|px| px[3] == 255),
                "{} 有非不透明像素",
                style.name()
            );
        }
    }

    #[test]
    fn same_input_same_bytes() {
        for style in Style::ALL {
            let a = generate(style, 32, 24, 7, base());
            let b = generate(style, 32, 24, 7, base());
            assert_eq!(a, b, "{} 不可复现", style.name());
        }
    }

    #[test]
    fn seed_changes_layout() {
        for style in Style::ALL {
            let a = generate(style, 32, 24, 7, base());
            let b = generate(style, 32, 24, 8, base());
            assert_ne!(a, b, "{} 换种子后画面没变", style.name());
        }
    }

    #[test]
    fn base_hue_changes_palette() {
        let warm =
            generate(Style::Aurora, 32, 24, 7, Rgb::new(0xC8, 0x6A, 0x2E));
        let cool =
            generate(Style::Aurora, 32, 24, 7, Rgb::new(0x2E, 0x6A, 0xC8));
        assert_ne!(warm, cool);
    }

    #[test]
    fn stays_dark_enough_for_white_text() {
        for style in Style::ALL {
            let image = generate(style, 160, 100, DEFAULT_SEED, base());
            let luma = palette::average_luma(
                &image.pixels,
                image.width,
                image.height,
                1,
            )
            .expect("样本非空");
            assert!(
                luma < 0.25,
                "{} 平均亮度 {luma:.3} 偏高，白色状态栏会看不清",
                style.name()
            );
        }
    }

    #[test]
    fn is_not_flat() {
        for style in Style::ALL {
            let image = generate(style, 160, 100, DEFAULT_SEED, base());
            let mut colors = std::collections::HashSet::new();
            for px in image.pixels.chunks_exact(4) {
                colors.insert([px[0], px[1], px[2]]);
            }
            assert!(
                colors.len() > 50,
                "{} 只有 {} 种颜色，看起来是一片纯色",
                style.name(),
                colors.len()
            );
        }
    }

    #[test]
    fn zero_size_is_empty() {
        for style in Style::ALL {
            let image = generate(style, 0, 0, DEFAULT_SEED, base());
            assert!(image.pixels.is_empty());
        }
    }

    #[test]
    fn oversize_is_clamped() {
        let image =
            generate(Style::Mist, MAX_SIDE + 100, 8, DEFAULT_SEED, base());
        assert_eq!(image.width, MAX_SIDE);
    }

    #[test]
    fn style_names_roundtrip() {
        for style in Style::ALL {
            assert_eq!(Style::parse(style.name()), Some(style));
            assert_eq!(Style::parse(&style.name().to_uppercase()), Some(style));
        }
        assert_eq!(Style::parse("  Aurora "), Some(Style::Aurora));
        assert_eq!(Style::parse("rainbow"), None);
    }
}
