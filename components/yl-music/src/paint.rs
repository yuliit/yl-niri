//! 播放器绘制：顶栏、唱片/频谱/列表三种主体视图与底部播放条。
//!
//! 绘制只读场景快照，不改播放状态；所有颜色来自主题令牌，强调色来自封面。

use yl_core::png::Image;
use yl_ui::chrome::{self, Chrome, ChromeScene, ChromeSpec};
use yl_ui::paint::Canvas;
use yl_ui::style::{Shape, Spacing, Tokens, TypeRole, TypeScale};
use yl_ui::text::TextEngine;
use yl_ui::{icon, widget};
use yl_ui::{radius_all, Color, Elevation, Feedback, FeedbackSet, Rect};

use crate::layout::{self, Control, Layout, Tab};
use crate::library::Repeat;
use crate::lyrics::Lyrics;
use crate::player::{clock, PlayState};

pub struct Scene<'a> {
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub scale: TypeScale,
    pub layout: Layout,
    pub tab: Tab,
    /// 标签栏选中指示的滑动位置，单位是「第几项」，可能是小数。
    pub tab_slide: f32,
    pub title: &'a str,
    pub subtitle: &'a str,
    pub state: PlayState,
    pub progress: f32,
    pub position: f64,
    /// 唱片当前转角（度，顺时针）。播放时逐帧累加，暂停后停在原地。
    pub spin: f32,
    pub duration: f64,
    pub volume: f32,
    pub bars: &'a [f32],
    pub peaks: &'a [f32],
    pub rows: &'a [(String, String)],
    pub selected: usize,
    pub scroll: usize,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub accent: Color,
    pub cover: Option<&'a Image>,
    /// 上一张封面：切歌时垫在底下做交叉淡入。
    pub cover_prev: Option<&'a Image>,
    /// 封面交叉淡入进度，`0` 只看得到旧封面，`1` 只看得到新封面。
    pub cover_fade: f32,
    /// 当前曲目的歌词（可能为空）。
    pub lyrics: &'a Lyrics,
    /// 正在唱的行下标；`None` 表示前奏或纯文本歌词。
    pub lyric_line: Option<usize>,
    /// 平滑后的滚动中心（单位：行，可为小数）。
    pub lyric_scroll: f32,
    pub message: Option<&'a str>,
    pub close: Feedback,
    pub tabs_hover: &'a [f32],
    pub tabs_press: &'a [f32],
    pub controls: &'a FeedbackSet,
    pub row_feedback: &'a FeedbackSet,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    // 整窗是一块实心的 M3 表面：铺满表面色即可，层级交给各层薄板。
    canvas.clear(Color::TRANSPARENT);
    let bounds = canvas.bounds();
    widget::window_glass(canvas, bounds, scene.tokens);
    draw_top(canvas, text, scene);
    match scene.tab {
        Tab::Vinyl => draw_vinyl(canvas, text, scene),
        Tab::Spectrum => draw_spectrum(canvas, text, scene),
        Tab::Lyrics => draw_lyrics(canvas, text, scene),
        Tab::List => draw_list(canvas, text, scene),
    }
    draw_bar(canvas, text, scene);
    // 整窗下沿随低音呼吸一道强调色细光：不在频谱页也能一眼看出「在放歌」。
    // 只有播放时才有这一层，暂停后连帧都不再请求，静止 CPU 仍是 0。
    if scene.state == PlayState::Playing {
        let energy = beat_energy(scene.bars);
        canvas.fill_rect(
            Rect::new(bounds.x, bounds.bottom() - 2.0, bounds.w, 2.0),
            scene.accent.with_alpha(0.05 + 0.22 * energy as f64),
        );
    }
    if let Some(message) = scene.message {
        draw_message(canvas, text, scene, message);
    }
}

/// 低音区平均能量（0..1）：律动的驱动量。
///
/// 取前四分之一柱的均值而不是整段平均：低音才是「节拍」的来源，中高频
/// 只影响细节，用全段平均会让律动在高频乐器上乱跳。
fn beat_energy(bars: &[f32]) -> f32 {
    let count = (bars.len() / 4).max(1);
    let sum: f32 = bars[..count].iter().sum();
    (sum / count as f32).clamp(0.0, 1.0)
}

fn on_accent(tokens: &Tokens, accent: Color) -> Color {
    let luma = 0.299 * accent.r as f32
        + 0.587 * accent.g as f32
        + 0.114 * accent.b as f32;
    if luma > 150.0 {
        // 亮色底上用表面色作文字色，与强调色拉开对比。
        tokens.surface
    } else {
        tokens.on_surface
    }
}

fn draw_top(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let top = scene.layout.top;
    let tabs = layout::tab_rects(&scene.layout);
    let tabs_left = tabs.first().map(|(_, rect)| rect.x).unwrap_or(top.right());
    let close_x = top.right() - layout::CHROME_PAD - layout::CLOSE_SIZE;
    let mut right_inset =
        (close_x - layout::CHROME_PAD - tabs_left + 12.0).max(0.0);
    // 顶栏的迷你均衡器：不管切到哪个视图，都能一眼看到音乐在动。
    // 标题区放不下时（窄窗）整块省略，不挤占标题与标签。
    const RHYTHM_W: f32 = 54.0;
    let rhythm = Rect::new(
        tabs_left - layout::PAD - RHYTHM_W,
        top.y + (top.h - 24.0) * 0.5,
        RHYTHM_W,
        24.0,
    );
    let rhythm = if rhythm.x >= top.x + 96.0 {
        right_inset += RHYTHM_W + layout::PAD;
        Some(rhythm)
    } else {
        None
    };
    let chrome = Chrome::compute(
        top,
        ChromeSpec::new(&Spacing::standard(), &scene.scale)
            .with_height(top.h)
            .with_right_inset(right_inset),
    );
    let subtitle = format!("{} · {}", scene.state.label(), scene.subtitle);
    chrome::draw(
        canvas,
        text,
        &chrome,
        &ChromeScene {
            title: scene.title,
            icon: Some("music"),
            subtitle: Some(&subtitle),
            close: scene.close,
            tokens,
            shape: scene.shape,
            scale: &scene.scale,
        },
    );
    if let Some(area) = rhythm {
        draw_rhythm(canvas, scene, area);
    }
    // 标签整体放在一条胶囊轨道里：轨道给「一组互斥选项」一个明确边界，
    // 选中块在轨道内部滑动，视觉上和面板、设置页的分段控件完全同源。
    let rects: Vec<Rect> = tabs.iter().map(|(_, rect)| *rect).collect();
    if let Some(track) = widget::segment_track(&rects) {
        widget::segmented_track(canvas, track, tokens.surface_container);
    }

    // 先铺每项的悬停层，再铺滑动高亮块，最后统一描文字。
    // 这样文字只画一遍，不会出现「先描一次、被盖住后再描一次」的重复叠色。
    for (index, (_, rect)) in tabs.iter().enumerate() {
        let feedback = Feedback {
            hover: scene.tabs_hover.get(index).copied().unwrap_or(0.0),
            press: scene.tabs_press.get(index).copied().unwrap_or(0.0),
        };
        widget::feedback_overlay(
            canvas,
            *rect,
            radius_all(widget::radius(rect.w, rect.h)),
            tokens,
            feedback,
        );
    }
    widget::segmented_indicator(canvas, &rects, scene.tab_slide, tokens);
    for (index, (tab, rect)) in tabs.iter().enumerate() {
        // 高亮块覆盖到哪，文字就亮到哪：过渡期间两项同时处于中间色。
        let emphasis = widget::segmented_emphasis(scene.tab_slide, index);
        let fg = tokens
            .on_surface_variant
            .lerp(tokens.on_primary_container, emphasis);
        text.draw_centered(
            canvas,
            tab.label(),
            *rect,
            scene.scale.role(TypeRole::BodySmall),
            fg,
        );
    }
}

/// 顶栏迷你均衡器：四根小柱，按低 / 中低 / 中高 / 高四段取平均能量。
///
/// 它不占布局、不接收输入，只做「有声音在动」的提示；暂停时柱高收到一条
/// 基线并转成弱色，避免看起来像停在一个奇怪的姿势上。
///
/// 取「段平均」而不是「抽点」是关键：对数分桶下低频永远顶格，抽点会让几根
/// 柱子长年一样高、一起抽搐；分段平均之后每根柱子对应一个频带，涨落才有层次。
fn draw_rhythm(canvas: &mut Canvas, scene: &Scene, area: Rect) {
    let tokens = scene.tokens;
    widget::plate(
        canvas,
        area,
        radius_all(widget::radius(area.w, area.h)),
        tokens,
        tokens.surface_container,
    );
    const BARS: usize = 4;
    let gap = 2.0_f32;
    let inset = 6.0_f32;
    let bar_w = ((area.w - inset * 2.0 - gap * (BARS as f32 - 1.0))
        / BARS as f32)
        .max(1.0);
    let inner = (area.h - inset * 2.0).max(2.0);
    let playing = scene.state == PlayState::Playing;
    let track = tokens.on_surface_variant.with_alpha(0.10);
    for i in 0..BARS {
        let value = match playing {
            true => band_energy(scene.bars, i, BARS),
            false => 0.0,
        };
        // 0.72 次幂把中段抬起来：dB 映射天然偏低，直接画会显得「没在动」。
        let level = value.clamp(0.0, 1.0).powf(0.72);
        let x = area.x + inset + i as f32 * (bar_w + gap);
        let h = (inner * (0.16 + 0.84 * level)).max(bar_w);
        let rect = Rect::new(x, area.center_y() - h * 0.5, bar_w, h);
        let color = match playing {
            true => scene.accent.with_alpha(0.88),
            false => tokens.on_surface_variant.with_alpha(0.30),
        };
        canvas.fill_rounded_rect(
            Rect::new(x, area.center_y() - inner * 0.5, bar_w, inner),
            radius_all(bar_w * 0.5),
            track,
        );
        canvas.fill_rounded_rect(rect, radius_all(bar_w * 0.5), color);
    }
}

/// 第 `index` 段（共 `bands` 段）的平均能量。
fn band_energy(bars: &[f32], index: usize, bands: usize) -> f32 {
    if bars.is_empty() || bands == 0 {
        return 0.0;
    }
    let lo = index * bars.len() / bands;
    let hi = ((index + 1) * bars.len() / bands)
        .max(lo + 1)
        .min(bars.len());
    if lo >= hi {
        return 0.0;
    }
    let sum: f32 = bars[lo..hi].iter().sum();
    sum / (hi - lo) as f32
}

/// 相邻三柱加权平均：单根柱的毛刺不会变成一根孤立的刺。
fn smooth_bar(bars: &[f32], index: usize) -> f32 {
    let len = bars.len();
    let prev = bars[index.saturating_sub(1)];
    let next = bars[(index + 1).min(len - 1)];
    (prev + 2.0 * bars[index] + next) * 0.25
}

/// 唱片外圈的径向频谱：把频谱柱绕圆盘折成一圈，左右镜像取样。
///
/// 每根「刺」从圆盘边缘向外伸，长度与亮度都跟该频段能量走；镜像取样让
/// 左右两侧永远对称，读起来是一个完整的声场，而不是两段随机的锯齿。
fn draw_radial_spectrum(
    canvas: &mut Canvas,
    scene: &Scene,
    cx: f32,
    cy: f32,
    radius: f32,
) {
    let bars = scene.bars;
    if bars.is_empty() {
        return;
    }
    const BINS: usize = 48;
    let half = BINS / 2;
    let base = radius + 4.0;
    let sweep = 360.0 / BINS as f32;
    // 先铺一圈连续的「根」：一圈刺挂在同一根线上，读起来是一个光环，
    // 而不是一圈互不相干的散点。
    canvas.fill_ring(
        cx,
        cy,
        base - 1.0,
        base + 1.0,
        scene.accent.with_alpha(0.10),
    );
    for i in 0..BINS {
        let source = match i < half {
            true => i,
            false => BINS - 1 - i,
        };
        let index = (source * bars.len() / half).min(bars.len() - 1);
        // 相邻柱平滑 + 幂次抬中段：低频不再独占整圈，中频也能看见起伏。
        let value = smooth_bar(bars, index).clamp(0.0, 1.0).powf(0.72);
        let len = 2.0 + value * radius * 0.20;
        let start = i as f32 * sweep - 90.0;
        canvas.stroke_arc(
            cx,
            cy,
            base + len * 0.5,
            len,
            start,
            sweep * 0.86,
            scene.accent.with_alpha((0.10 + 0.55 * value) as f64),
        );
    }
}

fn draw_vinyl(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let body = scene.layout.body;

    let disc = layout::disc_rect(&scene.layout);
    if disc.w < 8.0 {
        return;
    }
    let (cx, cy) = disc.center();
    let radius = disc.w.min(disc.h) * 0.5;

    // 律动光环：唱片外圈一圈径向频谱，低音能量再驱动一道底环呼吸。
    // 只在播放时出现——暂停后整层不画，也不会因此多请求一帧。
    if scene.state == PlayState::Playing {
        draw_radial_spectrum(canvas, scene, cx, cy, radius);
        let energy = beat_energy(scene.bars);
        let r = radius * 1.02 + energy * 6.0;
        canvas.fill_ring(
            cx,
            cy,
            r,
            r + 2.0,
            scene.accent.with_alpha((0.06 + 0.16 * energy) as f64),
        );
    }

    // 唱片先落在投影上，再从背景里「浮起来」；投影比面板的浮层更淡，
    // 因为它只承担「物体在平面上」的暗示，不承担层级。
    let shadow = Elevation::standard().level(2);
    canvas.soft_shadow(
        disc,
        radius_all(radius),
        shadow.blur,
        shadow.offset_y,
        tokens.shadow_color(shadow).fade(0.8),
    );

    canvas.fill_circle(cx, cy, radius, tokens.surface_container);
    if let Some(cover) = scene.cover {
        let fade = scene.cover_fade.clamp(0.0, 1.0);
        if fade < 1.0 {
            if let Some(prev) = scene.cover_prev {
                // 旧封面在底下不透明地铺满，新封面再淡入盖上去。两张图先后
                // 叠画，中间帧不会同时半透明而透出盘面底色（那会闪一下）。
                draw_cover(
                    canvas,
                    prev,
                    disc,
                    radius,
                    scene.spin,
                    1.0,
                    1.0 + 0.04 * fade,
                );
            }
        }
        // 新封面从 0.96 倍轻微放大到原尺寸，交叠时有一点「推近」的层次。
        let scale = if fade < 1.0 { 0.96 + 0.04 * fade } else { 1.0 };
        draw_cover(canvas, cover, disc, radius, scene.spin, fade, scale);
    }

    // 盘面光泽：两道相对的细高光跟着唱片一起转。即使没有封面（或封面
    // 本身一片纯色），也能一眼看出盘面在转，而不是一张静止的圆图。
    for (offset, alpha) in [(0.0, 0.20), (180.0, 0.09)] {
        canvas.stroke_arc(
            cx,
            cy,
            radius * 0.86,
            3.0,
            scene.spin + offset,
            64.0,
            tokens.glass_highlight.with_alpha(alpha),
        );
    }

    // 内圈几道细纹是唱片的「沟槽」，用极低对比度，只在大尺寸下看得见。
    // 沟槽是同心圆，转起来看不出差别，所以不跟封面一起转。
    for step in 0..3 {
        let r = radius * (0.62 + step as f32 * 0.10);
        canvas.fill_ring(
            cx,
            cy,
            r,
            r + 1.0,
            tokens.on_surface_variant.with_alpha(0.07),
        );
    }
    canvas.fill_ring(cx, cy, radius - 2.0, radius, scene.accent.fade(0.85));

    // 播放进度做成唱片外的一圈弧：不额外占版面，又能把「播到哪儿」画出来。
    if scene.progress > 0.001 {
        canvas.stroke_arc(
            cx,
            cy,
            radius + 7.0,
            3.0,
            270.0,
            360.0 * scene.progress.clamp(0.0, 1.0),
            scene.accent,
        );
    }

    // 轴心：外面一道浅色环、里面一块强调色圆盘，正中留一个小孔当作唱片轴。
    // 三圈全部同心——之前的「高光点」是往左上偏了 3% 画上去的，在只有
    // 一百来像素的轴心上偏了十几个像素，整圈看起来就是「歪的」。
    canvas.fill_circle(cx, cy, radius * 0.17, tokens.surface_low);
    canvas.fill_circle(cx, cy, radius * 0.13, scene.accent);
    canvas.fill_ring(
        cx,
        cy,
        radius * 0.10,
        radius * 0.112,
        tokens.glass_highlight.with_alpha(0.4),
    );
    canvas.fill_circle(cx, cy, radius * 0.035, tokens.surface_container);

    let title_h = scene
        .scale
        .line_height(scene.scale.role(TypeRole::SectionTitle), true);
    let sub_h = scene
        .scale
        .line_height(scene.scale.role(TypeRole::Caption), false);
    let label_top = disc.bottom() + 18.0;
    let label = Rect::new(body.x, label_top, body.w, title_h);
    text.draw_centered(
        canvas,
        scene.title,
        label,
        scene.scale.role(TypeRole::SectionTitle),
        tokens.on_surface,
    );
    let sub = Rect::new(body.x, label.bottom(), body.w, sub_h);
    text.draw_centered(
        canvas,
        scene.subtitle,
        sub,
        scene.scale.role(TypeRole::Caption),
        tokens.on_surface_variant,
    );
}

/// 把封面裁成圆盘贴到 `dst`，`spin` 是唱片当前转角（度，顺时针）。
///
/// 取样时按 `-spin` 反向旋转：盘面转了多少度，取样点就退回多少度，画出来
/// 的封面就跟着一起转。圆盘是正方形的内切圆，正方形转任意角度都仍能盖满
/// 这个圆，所以转动时盘面不会露出空洞。
///
/// `alpha` 是整张贴图的透明度，`scale` 是围绕圆心的等比缩放；切歌时旧封面
/// 铺底、新封面淡入，两者靠这两个参数叠出交叉过渡。
fn draw_cover(
    canvas: &mut Canvas,
    image: &Image,
    dst: Rect,
    radius: f32,
    spin: f32,
    alpha: f32,
    scale: f32,
) {
    if image.width == 0
        || image.height == 0
        || dst.w < 1.0
        || dst.h < 1.0
        || alpha <= 0.0
        || scale <= 0.0
    {
        return;
    }
    let (cx, cy) = dst.center();
    // 缩放围绕圆心：整块矩形等比收放，半径同步缩，圆盘边缘才不会走形。
    let dst = Rect::new(
        cx - dst.w * scale * 0.5,
        cy - dst.h * scale * 0.5,
        dst.w * scale,
        dst.h * scale,
    );
    let radius = radius * scale;
    let radius_sq = radius * radius;
    let width = image.width as f32;
    let height = image.height as f32;
    let (sin, cos) = spin.to_radians().sin_cos();
    let max_x = image.width as i32 - 1;
    let max_y = image.height as i32 - 1;
    // 整块区域一次标记脏区，内层走快速混合；每个像素只做取样与圆内判断。
    canvas.paint_rect(dst, |px, py| {
        let dx = px as f32 + 0.5 - cx;
        let dy = py as f32 + 0.5 - cy;
        if dx * dx + dy * dy > radius_sq {
            return None;
        }
        let rx = cx + dx * cos + dy * sin;
        let ry = cy - dx * sin + dy * cos;
        // 双线性取样：转动时像素落在纹理中间，最近邻会让细线一帧帧地闪。
        let sx = (rx - dst.x) / dst.w * width - 0.5;
        let sy = (ry - dst.y) / dst.h * height - 0.5;
        let fx = sx - sx.floor();
        let fy = sy - sy.floor();
        let x0 = (sx.floor() as i32).clamp(0, max_x) as u32;
        let y0 = (sy.floor() as i32).clamp(0, max_y) as u32;
        let x1 = (x0 + 1).min(max_x as u32);
        let y1 = (y0 + 1).min(max_y as u32);
        let p00 = image.pixel(x0, y0);
        let p10 = image.pixel(x1, y0);
        let p01 = image.pixel(x0, y1);
        let p11 = image.pixel(x1, y1);
        // 颜色按 alpha 加权平均：透明像素的黑色不会在边缘混出黑圈。
        let a00 = f32::from(p00[3]) * (1.0 - fx) * (1.0 - fy);
        let a10 = f32::from(p10[3]) * fx * (1.0 - fy);
        let a01 = f32::from(p01[3]) * (1.0 - fx) * fy;
        let a11 = f32::from(p11[3]) * fx * fy;
        let coverage = a00 + a10 + a01 + a11;
        if coverage <= 0.0 {
            return None;
        }
        let mix = |i: usize| {
            let sum = f32::from(p00[i]) * a00
                + f32::from(p10[i]) * a10
                + f32::from(p01[i]) * a01
                + f32::from(p11[i]) * a11;
            (sum / coverage).round().clamp(0.0, 255.0) as u8
        };
        Some((Color::rgb(mix(0), mix(1), mix(2)), coverage / 255.0 * alpha))
    });
}

fn draw_spectrum(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;

    let area = layout::spectrum_rect(&scene.layout);
    if area.w < 8.0 || area.h < 8.0 {
        return;
    }

    // 频谱整体装进一张卡片里：柱状图本身没有边界，放在裸背景上会显得
    // 「散」；卡片给它一个容器，和列表、播放条形成同一套层级。
    let card = widget::card(
        canvas,
        area,
        tokens,
        scene.shape,
        1,
        false,
        Spacing::standard().md,
    );
    if card.w < 8.0 || card.h < 8.0 {
        return;
    }
    // 卡片本身就是一块浮起的表面，M3 不再叠磨砂颗粒。

    let caption_h = scene
        .scale
        .line_height(scene.scale.role(TypeRole::Caption), false);
    text.draw_ellipsized(
        canvas,
        &format!("{} 根柱 · 对数频率分桶", scene.bars.len()),
        Rect::new(card.x, card.y, card.w, caption_h),
        scene.scale.role(TypeRole::Caption),
        tokens.on_surface_variant,
    );

    let plot = Rect::new(
        card.x,
        card.y + caption_h + Spacing::standard().sm,
        card.w,
        (card.bottom() - card.y - caption_h - Spacing::standard().sm).max(0.0),
    );
    if plot.h < 8.0 {
        return;
    }

    // 三条水平参考线，只做背景刻度，不参与数据表达。
    for step in 1..4 {
        let y = plot.bottom() - plot.h * step as f32 / 4.0;
        canvas.hline(
            plot.x,
            y,
            plot.w,
            1.0,
            tokens.outline_variant.with_alpha(0.25),
        );
    }

    let count = scene.bars.len().max(1);
    let gap = 3.0_f32;
    let bar_w = ((plot.w - gap * (count as f32 - 1.0)) / count as f32).max(1.0);
    let radii = radius_all((bar_w * 0.5).min(widget::RADIUS));

    for (i, value) in scene.bars.iter().enumerate() {
        let x = plot.x + i as f32 * (bar_w + gap);
        // 与顶栏、光环同一套抬升曲线，三处读到的「同一段音乐」高度一致。
        let level = value.clamp(0.0, 1.0).powf(0.72);
        let height = (plot.h * level).max(2.0);
        let rect = Rect::new(x, plot.bottom() - height, bar_w, height);
        canvas.fill_rounded_rect(rect, radii, scene.accent.fade(0.9));

        if let Some(peak) = scene.peaks.get(i) {
            let peak_y =
                plot.bottom() - (plot.h * peak.clamp(0.0, 1.0).powf(0.72));
            let cap = Rect::new(
                x,
                (peak_y.max(plot.y) - 1.0).max(plot.y),
                bar_w,
                2.0,
            );
            canvas.fill_rounded_rect(
                cap,
                radius_all(1.0),
                tokens.on_surface_variant.with_alpha(0.45),
            );
        }
    }

    canvas.hline(
        plot.x,
        plot.bottom(),
        plot.w,
        1.0,
        tokens.outline_variant.with_alpha(0.6),
    );
}

fn draw_lyrics(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let area = layout::lyrics_rect(&scene.layout);
    if area.w < 8.0 || area.h < 8.0 {
        return;
    }
    if scene.lyrics.is_empty() {
        text.draw_centered(
            canvas,
            "暂无歌词",
            area,
            scene.scale.role(TypeRole::Body),
            tokens.on_surface_variant.with_alpha(0.55),
        );
        return;
    }

    let row_h = layout::LYRIC_ROW_H;
    let size = scene.scale.role(TypeRole::Body);
    let clip = canvas.clip();
    canvas.set_clip(Some(area));

    // 纯文本歌词没有时间轴：从顶部静态排下来，不做高亮。
    if !scene.lyrics.timed {
        for (index, line) in scene.lyrics.lines.iter().enumerate() {
            let top = area.y + index as f32 * row_h;
            if top > area.bottom() {
                break;
            }
            draw_lyric(
                canvas,
                text,
                &line.text,
                area,
                top,
                row_h,
                size,
                tokens.on_surface.with_alpha(0.62),
            );
        }
        canvas.set_clip(Some(clip));
        return;
    }

    // 当前行落在锚点位置，前后各排若干行；滚动中心是小数，
    // 换行时整列文字连续平移，不会一格一格地跳。
    let anchor = area.y + area.h * layout::LYRIC_ANCHOR;
    let center = scene.lyric_scroll;
    let span = (area.h / row_h).ceil() as i32 + 2;
    let first = (center as i32 - span).max(0);
    let last = (center as i32 + span).min(scene.lyrics.lines.len() as i32 - 1);
    for index in first..=last {
        let line = &scene.lyrics.lines[index as usize];
        let top = anchor + (index as f32 - center) * row_h - row_h * 0.5;
        if top > area.bottom() || top + row_h < area.y {
            continue;
        }
        let active = scene.lyric_line == Some(index as usize);
        // 靠近文字区上下边缘时淡出，滚进滚出不会硬切。
        let edge = ((top - area.y) / 26.0)
            .min((area.bottom() - top - row_h) / 26.0)
            .clamp(0.0, 1.0);
        let color = match active {
            true => {
                // 当前行只铺一层极淡的强调色，用来定位，不抢文字。
                canvas.fill_rounded_rect(
                    Rect::new(
                        area.x + area.w * 0.12,
                        top + 1.0,
                        area.w * 0.76,
                        row_h - 2.0,
                    ),
                    radius_all(widget::radius(area.w * 0.76, row_h - 2.0)),
                    scene.accent.with_alpha(0.06),
                );
                scene.accent
            }
            false => {
                // 离当前行越远越淡，视线自然收在正在唱的那一句上。
                let near = (1.0 - (index as f32 - center).abs() * 0.2).max(0.0);
                tokens.on_surface.with_alpha((0.72 * near * edge) as f64)
            }
        };
        draw_lyric(canvas, text, &line.text, area, top, row_h, size, color);
    }
    canvas.set_clip(Some(clip));
}

#[allow(clippy::too_many_arguments)]
fn draw_lyric(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    line: &str,
    area: Rect,
    top: f32,
    row_h: f32,
    size: f32,
    color: Color,
) {
    // 单行居中；太长就截断补省略号，不让歌词撑出文字区。
    let fitted = text.ellipsize(line, area.w, size);
    text.draw_centered(
        canvas,
        &fitted,
        Rect::new(area.x, top, area.w, row_h),
        size,
        color,
    );
}

fn draw_list(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;

    let visible = layout::visible_rows(&scene.layout);
    let spacing = Spacing::standard();
    for row in 0..visible {
        let index = scene.scroll + row;
        let Some((title, subtitle)) = scene.rows.get(index) else {
            break;
        };
        let rect = layout::row_rect(&scene.layout, row);
        if rect.h < 2.0 {
            break;
        }
        let selected = index == scene.selected;
        // 行的底色、状态层与内边距全部交给控件层，和面板的结果行是同一份实现，
        // 两处列表的圆角、左右留白因此永远一致。
        let content = match selected {
            true => widget::selected_row(canvas, rect, tokens, scene.shape),
            false => widget::list_row_feedback(
                canvas,
                rect,
                tokens,
                scene.shape,
                scene.row_feedback.get(row),
            ),
        };

        let fg = if selected {
            tokens.on_primary_container
        } else {
            tokens.on_surface
        };
        let dim = if selected {
            tokens.on_primary_container.fade(0.7)
        } else {
            tokens.on_surface_variant
        };

        // 序号做成圆形徽标：和面板的字母头像同一种「行首标记」语言，
        // 只是这里承载的是位置而不是首字母。
        let badge_side = 28.0_f32.min(content.h - spacing.xs);
        let badge = Rect::new(
            content.x,
            content.center_y() - badge_side * 0.5,
            badge_side,
            badge_side,
        );
        canvas.fill_circle(
            badge.center_x(),
            badge.center_y(),
            badge_side * 0.5,
            match selected {
                true => tokens.primary.with_alpha(0.16),
                false => tokens.surface_high,
            },
        );
        text.draw_centered(
            canvas,
            &format!("{}", index + 1),
            badge,
            scene.scale.role(TypeRole::Caption),
            match selected {
                true => tokens.primary,
                false => tokens.on_surface_variant,
            },
        );

        let text_x = badge.right() + spacing.sm;
        let text_w = (content.right() - text_x).max(0.0);
        let main_h = scene
            .scale
            .line_height(scene.scale.role(TypeRole::Body), false);
        let sub_h = scene
            .scale
            .line_height(scene.scale.role(TypeRole::Caption), false);
        let total = main_h + sub_h;
        let top = content.center_y() - total * 0.5;

        let main = Rect::new(text_x, top, text_w, main_h);
        text.draw_ellipsized(
            canvas,
            title,
            main,
            scene.scale.role(TypeRole::Body),
            fg,
        );
        let sub = Rect::new(text_x, top + main_h, text_w, sub_h);
        text.draw_ellipsized(
            canvas,
            subtitle,
            sub,
            scene.scale.role(TypeRole::Caption),
            dim,
        );
    }
}

fn draw_bar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let tokens = scene.tokens;
    let bar = scene.layout.bar;
    let spacing = Spacing::standard();
    // 播放条压在整窗表面上，自己也是一层表面容器：靠明度差而不是
    // 靠一条硬边框和窗口主体分界。
    widget::plate(canvas, bar, [0.0; 4], tokens, tokens.surface_container);

    // 进度条内缩成胶囊，两端留白与时间文本对齐；原来贴满整宽的方块
    // 会读成「播放条的上边框」，而不是一个可拖动的轨道。
    let progress = scene.layout.progress;
    let track = Rect::new(
        progress.x + layout::PAD,
        progress.center_y() - progress.h * 0.5,
        (progress.w - layout::PAD * 2.0).max(1.0),
        progress.h,
    );
    // 进度轨与视频播放条共用同一份实现：胶囊底、已播填充与圆形把手。
    widget::media_progress(
        canvas,
        track,
        scene.progress,
        scene.accent,
        1.0,
        tokens,
    );

    let time = scene.layout.time;
    let left = Rect::new(time.x, time.y, time.w * 0.5, time.h);
    let right = Rect::new(time.x + time.w * 0.5, time.y, time.w * 0.5, time.h);
    text.draw_ellipsized(
        canvas,
        &format!("{} / {}", clock(scene.position), clock(scene.duration)),
        left,
        scene.scale.role(TypeRole::BodySmall),
        tokens.on_surface_variant,
    );
    let volume = format!("音量 {:.0}%", scene.volume * 100.0);
    let width = text.measure(&volume, scene.scale.role(TypeRole::BodySmall));
    text.draw(
        canvas,
        &volume,
        right.right() - width,
        right.y
            + (right.h + text.ascent(scene.scale.role(TypeRole::BodySmall))
                - text.descent(scene.scale.role(TypeRole::BodySmall)))
                * 0.5,
        scene.scale.role(TypeRole::BodySmall),
        tokens.on_surface_variant,
    );

    for (index, (control, rect)) in
        layout::control_rects(&scene.layout).into_iter().enumerate()
    {
        let active = control.active(scene.shuffle, scene.repeat);
        let primary = matches!(control, Control::Play);
        let (bg, fg) = if primary {
            (scene.accent, on_accent(tokens, scene.accent))
        } else if active {
            (tokens.primary_container, tokens.on_primary_container)
        } else {
            (tokens.surface_high, tokens.on_surface)
        };
        // 控制键统一画成圆角方块：播放键是实心主色，其余是表面色底片，
        // 三种状态只靠颜色区分，形状与整页其它按钮保持一致。
        let glyph = widget::solid_button(
            canvas,
            rect,
            bg,
            fg,
            tokens,
            scene.controls.get(index),
        );
        match control {
            Control::Prev => icon::skip(canvas, glyph, false, fg),
            Control::Play => match scene.state == PlayState::Playing {
                true => icon::pause(canvas, glyph, fg),
                false => icon::play(canvas, glyph, fg),
            },
            Control::Next => icon::skip(canvas, glyph, true, fg),
            Control::Shuffle => icon::shuffle(canvas, glyph, fg),
            Control::Repeat => icon::repeat(canvas, glyph, fg),
        }
    }

    let hint = format!(
        "{} · {}",
        scene.repeat.label(),
        if scene.shuffle { "随机" } else { "顺序" }
    );
    text.draw(
        canvas,
        &hint,
        bar.x + spacing.xs,
        bar.bottom()
            - scene
                .scale
                .line_height(scene.scale.role(TypeRole::Caption), false)
            - spacing.xxs,
        scene.scale.role(TypeRole::Caption),
        tokens.on_surface_variant,
    );
}

fn draw_message(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    message: &str,
) {
    let tokens = scene.tokens;
    let body = scene.layout.body;
    let width = (text.measure(message, scene.scale.role(TypeRole::BodySmall))
        + 32.0)
        .min(body.w - 2.0 * layout::PAD);
    if width <= 20.0 || body.h < 60.0 {
        return;
    }
    let height = scene
        .scale
        .line_height(scene.scale.role(TypeRole::BodySmall), false)
        + 16.0;
    let rect = Rect::new(
        body.center_x() - width * 0.5,
        body.bottom() - height - 16.0,
        width,
        height,
    );
    // 提示做成浮起的表面条：和面板的键帽、设置页的 toast 同一套形状，
    // 圆角由控件自身宽高算出，不再是一个贴边的方块。
    let radius = widget::radius(rect.w, rect.h);
    widget::shadow(canvas, rect, radius, tokens, 2);
    widget::glass(canvas, rect, radius, tokens.surface_highest);
    text.draw_centered(
        canvas,
        message,
        rect,
        scene.scale.role(TypeRole::BodySmall),
        tokens.on_surface,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const NO_LYRICS: Lyrics = Lyrics {
        lines: Vec::new(),
        timed: false,
    };
    use yl_core::config::Config;
    use yl_ui::MotionSpec;

    fn scene_parts() -> (Tokens, Shape, TypeScale, Layout) {
        let config = Config::default();
        let palette = yl_ui::palette_from(&config);
        (
            Tokens::from_palette(&palette),
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius),
            TypeScale::from_base(config.bar.font_size),
            layout::compute(900.0, 640.0),
        )
    }

    fn count_non_surface(canvas: &Canvas, surface: Color) -> usize {
        let mut count = 0;
        for y in 0..canvas.height() {
            for x in 0..canvas.width() {
                if canvas.pixel(x, y) != [surface.r, surface.g, surface.b, 255]
                {
                    count += 1;
                }
            }
        }
        count
    }

    #[test]
    fn every_tab_draws_something() {
        let (tokens, shape, scale, layout) = scene_parts();
        let mut text = TextEngine::new("sans", "monospace");
        let empty = FeedbackSet::new(MotionSpec::still());
        for tab in Tab::ALL {
            let mut canvas = Canvas::new(900, 640);
            let scene = Scene {
                tokens: &tokens,
                shape: &shape,
                scale,
                layout,
                tab,
                tab_slide: tab.index() as f32,
                title: "晴天",
                subtitle: "周杰伦",
                state: PlayState::Playing,
                progress: 0.4,
                position: 60.0,
                spin: 90.0,
                duration: 150.0,
                volume: 0.7,
                bars: &[0.2, 0.6, 1.0, 0.4],
                peaks: &[0.3, 0.7, 1.0, 0.5],
                rows: &[("晴天".into(), "周杰伦".into())],
                selected: 0,
                scroll: 0,
                shuffle: true,
                repeat: Repeat::All,
                accent: tokens.primary,
                cover: None,
                cover_prev: None,
                cover_fade: 1.0,
                lyrics: &NO_LYRICS,
                lyric_line: None,
                lyric_scroll: 0.0,
                message: Some("已切到下一首"),
                close: Feedback::REST,
                tabs_hover: &[],
                tabs_press: &[],
                controls: &empty,
                row_feedback: &empty,
            };
            draw(&mut canvas, &mut text, &scene);
            assert!(
                count_non_surface(&canvas, tokens.surface) > 500,
                "{:?} 视图应画出内容",
                tab
            );
        }
    }

    #[test]
    fn lyrics_view_stays_inside_its_area() {
        let (tokens, shape, scale, layout) = scene_parts();
        let mut canvas = Canvas::new(900, 640);
        let mut text = TextEngine::new("sans", "monospace");
        let empty = FeedbackSet::new(MotionSpec::still());
        let lyrics = Lyrics::parse(
            "[00:00.00]故事的小黄花\n[00:12.00]从出生那年就飘着\n[00:24.00]童年的荡秋千",
        );
        let scene = Scene {
            tokens: &tokens,
            shape: &shape,
            scale,
            layout,
            tab: Tab::Lyrics,
            tab_slide: Tab::Lyrics.index() as f32,
            title: "晴天",
            subtitle: "周杰伦",
            state: PlayState::Playing,
            progress: 0.2,
            position: 13.0,
            spin: 0.0,
            duration: 150.0,
            volume: 0.7,
            bars: &[],
            peaks: &[],
            rows: &[],
            selected: 0,
            scroll: 0,
            shuffle: false,
            repeat: Repeat::All,
            accent: tokens.primary,
            cover: None,
            cover_prev: None,
            cover_fade: 1.0,
            lyrics: &lyrics,
            lyric_line: Some(1),
            lyric_scroll: 1.0,
            message: None,
            close: Feedback::REST,
            tabs_hover: &[],
            tabs_press: &[],
            controls: &empty,
            row_feedback: &empty,
        };
        // 只画歌词视图：脏区应完全落在文字区内，滚动中的句子不会溢到播放条。
        draw_lyrics(&mut canvas, &mut text, &scene);
        let area = layout::lyrics_rect(&layout);
        let damage = canvas.damage().expect("应画出歌词");
        assert!(damage.x >= area.x - 0.01, "左边界越界：{damage:?}");
        assert!(damage.y >= area.y - 0.01, "上边界越界：{damage:?}");
        assert!(
            damage.right() <= area.right() + 0.01,
            "右边界越界：{damage:?}"
        );
        assert!(
            damage.bottom() <= area.bottom() + 0.01,
            "下边界越界：{damage:?}"
        );
        assert!(
            count_non_surface(&canvas, tokens.surface) > 300,
            "歌词应画出足够多像素"
        );
    }

    #[test]
    fn play_control_uses_accent_and_others_use_containers() {
        let (tokens, shape, scale, layout) = scene_parts();
        let mut canvas = Canvas::new(900, 640);
        let empty = FeedbackSet::new(MotionSpec::still());
        let scene = Scene {
            tokens: &tokens,
            shape: &shape,
            scale,
            layout,
            tab: Tab::Vinyl,
            tab_slide: Tab::Vinyl.index() as f32,
            title: "t",
            subtitle: "a",
            state: PlayState::Paused,
            progress: 0.0,
            position: 0.0,
            spin: 0.0,
            duration: 0.0,
            volume: 0.0,
            bars: &[],
            peaks: &[],
            rows: &[],
            selected: 0,
            scroll: 0,
            shuffle: false,
            repeat: Repeat::Off,
            accent: tokens.primary,
            cover: None,
            cover_prev: None,
            cover_fade: 1.0,
            lyrics: &NO_LYRICS,
            lyric_line: None,
            lyric_scroll: 0.0,
            message: None,
            close: Feedback::REST,
            tabs_hover: &[],
            tabs_press: &[],
            controls: &empty,
            row_feedback: &empty,
        };
        let mut text = TextEngine::new("sans", "monospace");
        draw(&mut canvas, &mut text, &scene);

        let (_, play_rect) = layout::control_rects(&layout)[1];
        // 播放键现在是实心圆，取圆心附近的像素验证底色是强调色。
        let px = canvas.pixel(
            (play_rect.center_x() - play_rect.w * 0.30) as u32,
            (play_rect.center_y() - play_rect.h * 0.30) as u32,
        );
        let expected = tokens.primary;
        assert_eq!(px, [expected.r, expected.g, expected.b, 255]);
    }

    #[test]
    fn press_feedback_darkens_controls() {
        let (tokens, shape, scale, layout) = scene_parts();
        let mut text = TextEngine::new("sans", "monospace");
        let mut feedback = FeedbackSet::new(MotionSpec::still());
        feedback.sync(Control::ALL.len(), Some(0), Some(0), Instant::now());
        let rest = FeedbackSet::new(MotionSpec::still());

        let mut base = Scene {
            tokens: &tokens,
            shape: &shape,
            scale,
            layout,
            tab: Tab::Vinyl,
            tab_slide: Tab::Vinyl.index() as f32,
            title: "t",
            subtitle: "a",
            state: PlayState::Paused,
            progress: 0.0,
            position: 0.0,
            spin: 0.0,
            duration: 0.0,
            volume: 0.0,
            bars: &[],
            peaks: &[],
            rows: &[],
            selected: 0,
            scroll: 0,
            shuffle: false,
            repeat: Repeat::Off,
            accent: tokens.primary,
            cover: None,
            cover_prev: None,
            cover_fade: 1.0,
            lyrics: &NO_LYRICS,
            lyric_line: None,
            lyric_scroll: 0.0,
            message: None,
            close: Feedback::REST,
            tabs_hover: &[],
            tabs_press: &[],
            controls: &rest,
            row_feedback: &rest,
        };
        let mut a = Canvas::new(900, 640);
        draw(&mut a, &mut text, &base);
        base.controls = &feedback;
        let mut b = Canvas::new(900, 640);
        draw(&mut b, &mut text, &base);

        let (_, rect) = layout::control_rects(&layout)[0];
        let (px, py) = ((rect.x + 5.0) as u32, (rect.bottom() - 6.0) as u32);
        assert_ne!(
            a.pixel(px, py),
            b.pixel(px, py),
            "按下状态层应改变控件像素"
        );
    }

    #[test]
    fn empty_scene_does_not_panic() {
        let (tokens, shape, scale, layout) = scene_parts();
        let mut canvas = Canvas::new(120, 100);
        let mut text = TextEngine::new("sans", "monospace");
        let empty = FeedbackSet::new(MotionSpec::still());
        let scene = Scene {
            tokens: &tokens,
            shape: &shape,
            scale,
            layout,
            tab: Tab::List,
            tab_slide: Tab::List.index() as f32,
            title: "",
            subtitle: "",
            state: PlayState::Stopped,
            progress: 0.0,
            position: 0.0,
            spin: 0.0,
            duration: 0.0,
            volume: 0.0,
            bars: &[],
            peaks: &[],
            rows: &[],
            selected: 0,
            scroll: 0,
            shuffle: false,
            repeat: Repeat::Off,
            accent: tokens.primary,
            cover: None,
            cover_prev: None,
            cover_fade: 1.0,
            lyrics: &NO_LYRICS,
            lyric_line: None,
            lyric_scroll: 0.0,
            message: None,
            close: Feedback::REST,
            tabs_hover: &[],
            tabs_press: &[],
            controls: &empty,
            row_feedback: &empty,
        };
        draw(&mut canvas, &mut text, &scene);
    }

    #[test]
    fn cover_drawing_respects_circle_mask() {
        let image = Image {
            width: 4,
            height: 4,
            pixels: [200u8, 40, 40, 255].repeat(16),
        };
        let mut canvas = Canvas::new(100, 100);
        let dst = Rect::new(10.0, 10.0, 80.0, 80.0);
        draw_cover(&mut canvas, &image, dst, 40.0, 0.0, 1.0, 1.0);
        assert_eq!(canvas.pixel(50, 50), [200, 40, 40, 255]);
        assert_eq!(canvas.pixel(11, 11), [0, 0, 0, 0], "圆角外应保持透明");
    }

    #[test]
    fn cover_fade_blends_old_and_new() {
        let red = Image {
            width: 4,
            height: 4,
            pixels: [200u8, 40, 40, 255].repeat(16),
        };
        let blue = Image {
            width: 4,
            height: 4,
            pixels: [40u8, 40, 200, 255].repeat(16),
        };
        let dst = Rect::new(10.0, 10.0, 80.0, 80.0);
        let mut canvas = Canvas::new(100, 100);
        // 旧封面不透明铺底、新封面半透明盖上：中心应是两张图的中间色，
        // 且叠完之后依然不透明（否则中间帧会透出盘面底色闪一下）。
        draw_cover(&mut canvas, &red, dst, 40.0, 0.0, 1.0, 1.02);
        draw_cover(&mut canvas, &blue, dst, 40.0, 0.0, 0.5, 0.98);
        let px = canvas.pixel(50, 50);
        assert!(px[0] > 40 && px[0] < 200, "红通道应落在两张封面之间");
        assert!(px[2] > 40 && px[2] < 200, "蓝通道应落在两张封面之间");
        assert_eq!(px[3], 255, "交叉叠画后不该透出底色");
    }

    #[test]
    fn cover_fade_endpoints_show_single_image() {
        let red = Image {
            width: 4,
            height: 4,
            pixels: [200u8, 40, 40, 255].repeat(16),
        };
        let blue = Image {
            width: 4,
            height: 4,
            pixels: [40u8, 40, 200, 255].repeat(16),
        };
        let dst = Rect::new(10.0, 10.0, 80.0, 80.0);
        // 进度 0：只看得到旧封面；进度 1：只看得到新封面。
        let mut start = Canvas::new(100, 100);
        draw_cover(&mut start, &red, dst, 40.0, 0.0, 1.0, 1.0);
        draw_cover(&mut start, &blue, dst, 40.0, 0.0, 0.0, 0.96);
        assert_eq!(start.pixel(50, 50), [200, 40, 40, 255]);
        let mut end = Canvas::new(100, 100);
        draw_cover(&mut end, &blue, dst, 40.0, 0.0, 1.0, 1.0);
        assert_eq!(end.pixel(50, 50), [40, 40, 200, 255]);
    }

    #[test]
    fn cover_rotates_with_spin() {
        let mut pixels = Vec::new();
        for _ in 0..4 {
            for x in 0..4 {
                // 左半边红、右半边蓝，转半圈后左右应当交换。
                let px = if x < 2 {
                    [200u8, 40, 40, 255]
                } else {
                    [40u8, 40, 200, 255]
                };
                pixels.extend_from_slice(&px);
            }
        }
        let image = Image {
            width: 4,
            height: 4,
            pixels,
        };
        let dst = Rect::new(10.0, 10.0, 80.0, 80.0);
        let mut still = Canvas::new(100, 100);
        draw_cover(&mut still, &image, dst, 40.0, 0.0, 1.0, 1.0);
        let mut turned = Canvas::new(100, 100);
        draw_cover(&mut turned, &image, dst, 40.0, 180.0, 1.0, 1.0);
        let left_still = still.pixel(32, 50);
        let left_turned = turned.pixel(32, 50);
        assert!(
            left_still[0] > left_still[2],
            "未转时中心左侧应是封面左半边（红）：{left_still:?}"
        );
        assert!(
            left_turned[2] > left_turned[0],
            "转半圈后中心左侧应换成封面右半边（蓝）：{left_turned:?}"
        );
    }

    #[test]
    fn vinyl_hub_is_concentric() {
        let (tokens, shape, scale, layout) = scene_parts();
        let disc = layout::disc_rect(&layout);
        let radius = disc.w * 0.5;
        let mut canvas = Canvas::new(900, 640);
        let mut text = TextEngine::new("sans", "monospace");
        let empty = FeedbackSet::new(MotionSpec::still());
        let scene = Scene {
            tokens: &tokens,
            shape: &shape,
            scale,
            layout,
            tab: Tab::Vinyl,
            tab_slide: 0.0,
            title: "",
            subtitle: "",
            state: PlayState::Paused,
            progress: 0.0,
            position: 0.0,
            spin: 0.0,
            duration: 0.0,
            volume: 0.0,
            bars: &[],
            peaks: &[],
            rows: &[],
            selected: 0,
            scroll: 0,
            shuffle: false,
            repeat: Repeat::Off,
            accent: tokens.primary,
            cover: None,
            cover_prev: None,
            cover_fade: 1.0,
            lyrics: &NO_LYRICS,
            lyric_line: None,
            lyric_scroll: 0.0,
            message: None,
            close: Feedback::REST,
            tabs_hover: &[],
            tabs_press: &[],
            controls: &empty,
            row_feedback: &empty,
        };
        draw(&mut canvas, &mut text, &scene);
        let (cx, cy) = disc.center();
        let (cx, cy) = (cx.round() as i32, cy.round() as i32);

        // 轴心每一圈都必须和唱片同心：左右、上下镜像的像素应当一致。
        for step in 1..=3 {
            let d = (radius * 0.04 * step as f32).round() as i32;
            let left = canvas.pixel((cx - d) as u32, cy as u32);
            let right = canvas.pixel((cx + d) as u32, cy as u32);
            assert_eq!(left, right, "轴心在水平方向上偏心（d = {d}）");
            let up = canvas.pixel(cx as u32, (cy - d) as u32);
            let down = canvas.pixel(cx as u32, (cy + d) as u32);
            assert_eq!(up, down, "轴心在垂直方向上偏心（d = {d}）");
        }

        // 正中最暗：中心是唱片的空心轴孔，比外圈的强调色圆盘更暗。
        let hole = canvas.pixel(cx as u32, cy as u32);
        let accent =
            canvas.pixel((cx + (radius * 0.1) as i32) as u32, cy as u32);
        let hole_luma = hole[0] as u32 + hole[1] as u32 + hole[2] as u32;
        let accent_luma =
            accent[0] as u32 + accent[1] as u32 + accent[2] as u32;
        assert!(
            hole_luma < accent_luma,
            "中心应为空心轴孔：{hole:?} vs {accent:?}"
        );
    }
}
