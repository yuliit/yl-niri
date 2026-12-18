//! Material 3 控件绘制层。
//!
//! 这一层只负责「把控件状态画成像素」：不持有状态、不建节点树、不派发事件。
//! 每个函数接收「矩形 + 状态 + 令牌」，画出外观并返回内容可用区域，
//! 文本与图标由调用方用自己的 `TextEngine` 与 `icon` 填进去。
//!
//! 这样同一套圆角、状态层、层级叠加只有一份实现，`yl-bar` / `yl-notify` /
//! `yl-panel` / 未来的 `yl-files` 与 `yl-settings` 全部复用，主题间距改一次
//! 就全桌面一致，不会出现五份控件各自漂移。
//!
//! 所有函数只调用 `Canvas` 的图元方法，不碰它的任何字段。GPU 后端只要提供
//! 同名同签名的图元，这一层可以原样复用，不需要改任何一个控件函数。

use crate::geom::{radius_all, Insets, Radii, Rect};
use crate::motion::Feedback;
use crate::paint::{Canvas, Color};
use crate::style::{InteractionState, Shape, Spacing, Tokens};

/// 控件状态。比 [`InteractionState`] 多一个 `Disabled`，因为禁用不是交互态，
/// 而是「整体降透明度」。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WidgetState {
    #[default]
    Rest,
    Hover,
    Focus,
    Press,
    Drag,
    Disabled,
}

impl WidgetState {
    /// 映射到状态层用的交互态；禁用态不叠状态层。
    pub fn interaction(self) -> InteractionState {
        match self {
            WidgetState::Hover => InteractionState::Hover,
            WidgetState::Focus => InteractionState::Focus,
            WidgetState::Press => InteractionState::Press,
            WidgetState::Drag => InteractionState::Drag,
            WidgetState::Rest | WidgetState::Disabled => InteractionState::Rest,
        }
    }

    pub fn is_disabled(self) -> bool {
        matches!(self, WidgetState::Disabled)
    }

    /// 禁用时把前景色降到 38%，这是 M3 的 disabled 规范值。
    pub fn tint(self, color: Color) -> Color {
        if self.is_disabled() {
            color.fade(0.38)
        } else {
            color
        }
    }

    /// 是否需要在控件背后画状态层。
    pub fn has_layer(self) -> bool {
        matches!(
            self,
            WidgetState::Hover
                | WidgetState::Focus
                | WidgetState::Press
                | WidgetState::Drag
        )
    }
}

/// 按钮的五档 M3 变体。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonVariant {
    /// 主色实心，页面里最重要的那一个动作。
    #[default]
    Filled,
    /// 主色容器实心，次级动作。
    Tonal,
    /// 透明底 + 描边，并列动作。
    Outlined,
    /// 纯文字，放在卡片里。
    Text,
    /// 浅底 + 投影，浮在内容上。
    Elevated,
}

/// 按钮的容器色与内容色。调用方拿内容色去画文字和图标。
pub fn button_colors(
    tokens: &Tokens,
    variant: ButtonVariant,
) -> (Color, Color) {
    match variant {
        ButtonVariant::Filled => (tokens.primary, tokens.on_primary),
        ButtonVariant::Tonal => {
            (tokens.primary_container, tokens.on_primary_container)
        }
        ButtonVariant::Outlined => (Color::TRANSPARENT, tokens.primary),
        ButtonVariant::Text => (Color::TRANSPARENT, tokens.primary),
        ButtonVariant::Elevated => (tokens.surface_low, tokens.primary),
    }
}

/// 画按钮，返回去掉左右内边距后的内容区。
///
/// 内容区高度与入参一致，调用方直接用它居中画文字或图标即可。
pub fn button(
    canvas: &mut Canvas,
    rect: Rect,
    state: WidgetState,
    tokens: &Tokens,
    shape: &Shape,
    variant: ButtonVariant,
) -> Rect {
    let radii = radius_all(shape.pill(rect.h));
    let (container, _) = button_colors(tokens, variant);
    let interaction = state.interaction();

    match variant {
        ButtonVariant::Outlined => {
            if state.has_layer() {
                canvas.fill_rounded_rect(
                    rect,
                    radii,
                    tokens.state_overlay(interaction),
                );
            }
            let stroke = if state.is_disabled() {
                tokens.on_surface.fade(0.12)
            } else {
                tokens.outline
            };
            canvas.stroke_rounded_rect(rect, radii, 1.0, stroke);
        }
        ButtonVariant::Text => {
            if state.has_layer() {
                canvas.fill_rounded_rect(
                    rect,
                    radii,
                    tokens.state_overlay(interaction),
                );
            }
        }
        ButtonVariant::Elevated => {
            let base = tokens.elevated(container, 1);
            canvas.fill_rounded_rect(rect, radii, base);
            if state.has_layer() {
                canvas.fill_rounded_rect(
                    rect,
                    radii,
                    tokens.state_layer(base, interaction),
                );
            }
        }
        _ => {
            let base = if state.is_disabled() {
                tokens.on_surface.fade(0.12)
            } else {
                container
            };
            let fill = tokens.state_layer(base, interaction);
            canvas.fill_rounded_rect(rect, radii, fill);
        }
    }

    content_inset(rect, (rect.h * 0.75).min(rect.w * 0.5))
}

/// 画圆形图标按钮的状态层，返回居中的方形内容区（边长 72%）。
pub fn icon_button(
    canvas: &mut Canvas,
    rect: Rect,
    state: WidgetState,
    tokens: &Tokens,
) -> Rect {
    let side = rect.w.min(rect.h);
    let center = rect.centered(side, side);
    if state.has_layer() {
        canvas.fill_circle(
            center.center_x(),
            center.center_y(),
            side * 0.5,
            tokens.state_overlay(state.interaction()),
        );
    }
    center.shrink(side * 0.14)
}

/// 开关滑块的几何：`on_t ∈ [0, 1]` 为开启动画进度，返回滑块圆的外接矩形。
///
/// 抽成公开函数，动画与命中测试都用同一份几何，避免视觉位置和点击区域对不上。
pub fn switch_thumb(rect: Rect, on_t: f32) -> Rect {
    let h = rect.h.min(rect.w * 0.62);
    let track = Rect::new(rect.x, rect.center_y() - h * 0.5, rect.w, h);
    let thumb = h * 0.75;
    let inset = (h - thumb) * 0.5;
    let travel = (track.w - thumb - inset * 2.0).max(0.0);
    let x = track.x + inset + travel * on_t.clamp(0.0, 1.0);
    Rect::new(x, track.center_y() - thumb * 0.5, thumb, thumb)
}

/// 画 M3 开关。`on_t` 由动画层提供，0 为关、1 为开，中间值画出过渡态。
pub fn switch(
    canvas: &mut Canvas,
    rect: Rect,
    on_t: f32,
    state: WidgetState,
    tokens: &Tokens,
) -> Rect {
    let t = on_t.clamp(0.0, 1.0);
    let h = rect.h.min(rect.w * 0.62);
    let track = Rect::new(rect.x, rect.center_y() - h * 0.5, rect.w, h);
    let radii = radius_all(h * 0.5);

    let track_color = if state.is_disabled() {
        tokens.on_surface.fade(0.12)
    } else {
        tokens.surface_highest.lerp(tokens.primary, t)
    };
    canvas.fill_rounded_rect(track, radii, track_color);
    if state.has_layer() {
        canvas.fill_rounded_rect(
            track,
            radii,
            tokens.state_layer(track_color, state.interaction()),
        );
    }

    let thumb = switch_thumb(rect, t);
    let thumb_color = if state.is_disabled() {
        tokens.on_surface.fade(0.32)
    } else {
        tokens.outline.lerp(tokens.on_primary, t)
    };
    canvas.fill_circle(
        thumb.center_x(),
        thumb.center_y(),
        thumb.w * 0.5,
        thumb_color,
    );

    // 开启后滑块里画一个勾，随进度淡入，避免开关只靠颜色区分。
    if t > 0.35 {
        let s = thumb.w;
        let cx = thumb.center_x();
        let cy = thumb.center_y();
        let ink = tokens.on_primary.fade(t as f64);
        canvas.stroke_line(
            (cx - s * 0.20, cy),
            (cx - s * 0.04, cy + s * 0.16),
            s * 0.10,
            ink,
        );
        canvas.stroke_line(
            (cx - s * 0.04, cy + s * 0.16),
            (cx + s * 0.22, cy - s * 0.16),
            s * 0.10,
            ink,
        );
    }

    track
}

/// 画滑杆，返回滑块圆的外接矩形。`value ∈ [0, 1]`。
pub fn slider(
    canvas: &mut Canvas,
    rect: Rect,
    value: f32,
    state: WidgetState,
    tokens: &Tokens,
) -> Rect {
    let value = value.clamp(0.0, 1.0);
    let radius = (rect.h * 0.32).clamp(3.0, 12.0);
    let cy = rect.center_y();
    let track = Rect::new(
        rect.x + radius,
        cy - 2.0,
        (rect.w - radius * 2.0).max(0.0),
        4.0,
    );
    let radii = radius_all(2.0);

    let active = if state.is_disabled() {
        tokens.on_surface.fade(0.24)
    } else {
        tokens.primary
    };
    canvas.fill_rounded_rect(track, radii, tokens.on_surface.fade(0.16));

    let thumb_x = track.x + track.w * value;
    let filled = Rect::new(track.x, track.y, thumb_x - track.x, track.h);
    if filled.w > 0.0 {
        canvas.fill_rounded_rect(filled, radii, active);
    }

    if state.has_layer() {
        canvas.fill_circle(
            thumb_x,
            cy,
            radius * 1.7,
            tokens.state_overlay(state.interaction()),
        );
    }
    let thumb_color = if state.is_disabled() {
        tokens.on_surface.fade(0.32)
    } else {
        active
    };
    canvas.fill_circle(thumb_x, cy, radius, thumb_color);

    Rect::new(thumb_x - radius, cy - radius, radius * 2.0, radius * 2.0)
}

/// 画复选框。`checked ∈ [0, 1]` 为勾选动画进度。
pub fn checkbox(
    canvas: &mut Canvas,
    rect: Rect,
    checked: f32,
    state: WidgetState,
    tokens: &Tokens,
) -> Rect {
    let side = rect.w.min(rect.h);
    let box_ = rect.centered(side, side);
    let radii = radius_all(side * 0.16);
    let t = checked.clamp(0.0, 1.0);

    if state.has_layer() {
        canvas.fill_circle(
            box_.center_x(),
            box_.center_y(),
            side * 0.95,
            tokens.state_overlay(state.interaction()),
        );
    }

    let outline = if state.is_disabled() {
        tokens.on_surface.fade(0.16)
    } else {
        tokens.outline
    };
    if t < 0.99 {
        canvas.stroke_rounded_rect(box_, radii, 1.5, outline);
    }
    if t > 0.01 {
        canvas.fill_rounded_rect(box_, radii, tokens.primary.fade(t as f64));
    }
    if t > 0.3 {
        let ink = tokens.on_primary.fade(t as f64);
        let cx = box_.center_x();
        let cy = box_.center_y();
        let s = side;
        canvas.stroke_line(
            (cx - s * 0.26, cy + s * 0.02),
            (cx - s * 0.08, cy + s * 0.22),
            s * 0.14,
            ink,
        );
        canvas.stroke_line(
            (cx - s * 0.08, cy + s * 0.22),
            (cx + s * 0.30, cy - s * 0.20),
            s * 0.14,
            ink,
        );
    }

    box_
}

/// 画单选圆点。`selected ∈ [0, 1]` 为选中动画进度。
pub fn radio(
    canvas: &mut Canvas,
    rect: Rect,
    selected: f32,
    state: WidgetState,
    tokens: &Tokens,
) -> Rect {
    let side = rect.w.min(rect.h);
    let box_ = rect.centered(side, side);
    let t = selected.clamp(0.0, 1.0);
    let radius = side * 0.5;

    if state.has_layer() {
        canvas.fill_circle(
            box_.center_x(),
            box_.center_y(),
            side * 0.95,
            tokens.state_overlay(state.interaction()),
        );
    }

    let outline = if state.is_disabled() {
        tokens.on_surface.fade(0.16)
    } else {
        tokens.outline
    };
    canvas.stroke_rounded_rect(box_, radius_all(radius), 1.5, outline);
    if t > 0.01 {
        canvas.fill_circle(
            box_.center_x(),
            box_.center_y(),
            radius * 0.62 * t,
            tokens.primary,
        );
    }

    box_
}

/// 画胶囊标签，返回去掉内边距后的内容区。`selected` 决定填充还是描边。
pub fn chip(
    canvas: &mut Canvas,
    rect: Rect,
    selected: bool,
    state: WidgetState,
    tokens: &Tokens,
    shape: &Shape,
) -> Rect {
    let radii = radius_all(shape.small.min(rect.h * 0.5));
    if selected {
        let fill =
            tokens.state_layer(tokens.primary_container, state.interaction());
        canvas.fill_rounded_rect(rect, radii, fill);
    } else {
        if state.has_layer() {
            canvas.fill_rounded_rect(
                rect,
                radii,
                tokens.state_overlay(state.interaction()),
            );
        }
        canvas.stroke_rounded_rect(rect, radii, 1.0, tokens.outline_variant);
    }
    content_inset(rect, rect.h * 0.42)
}

/// 分段控件里第 `index` 段的矩形，命中测试与绘制共用。
pub fn segment_rect(rect: Rect, index: usize, count: usize) -> Rect {
    if count == 0 {
        return rect;
    }
    let w = rect.w / count as f32;
    Rect::new(rect.x + w * index as f32, rect.y, w, rect.h)
}

/// 画分段控件：外框 + 选中段填充，段之间一条细分隔线。
pub fn segmented(
    canvas: &mut Canvas,
    rect: Rect,
    count: usize,
    selected: usize,
    tokens: &Tokens,
    shape: &Shape,
) {
    if count == 0 {
        return;
    }
    let radii = radius_all(shape.pill(rect.h));
    canvas.fill_rounded_rect(rect, radii, tokens.surface_highest);

    if selected < count {
        let seg = segment_rect(rect, selected, count).shrink(2.0);
        canvas.fill_rounded_rect(
            seg,
            radius_all(shape.pill(seg.h)),
            tokens.primary_container,
        );
    }

    for index in 1..count {
        let x = rect.x + rect.w / count as f32 * index as f32;
        canvas.fill_rect(
            Rect::new(x - 0.5, rect.y + rect.h * 0.18, 1.0, rect.h * 0.64),
            tokens.outline_variant.fade(0.5),
        );
    }
}

/// 画卡片，返回按 `pad` 内缩后的内容区。
pub fn card(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    shape: &Shape,
    level: u8,
    outlined: bool,
    pad: f32,
) -> Rect {
    let radii = radius_all(shape.medium);
    let base = tokens.elevated(tokens.surface_container, level);
    canvas.fill_rounded_rect(rect, radii, base);
    if outlined {
        canvas.stroke_rounded_rect(rect, radii, 1.0, tokens.outline_variant);
    }
    rect.shrink(pad)
}

/// 玻璃描边的透明度。四个组件原本各写一个值（0.30 ~ 0.34），
/// 视觉上无法分辨，这里统一成一份，避免以后各处继续漂移。
const GLASS_STROKE: f64 = 0.30;

/// 玻璃颗粒强度。颗粒只负责「这不是一块纯色塑料」的暗示，
/// 所以上限压在 0.05：再高就从磨砂变成噪点。
const GLASS_GRAIN: f32 = 0.045;

/// 玻璃内侧高光的透明度。光在玻璃边缘散射，内圈比外描边更亮更细。
const GLASS_INNER_LIGHT: f64 = 0.10;

/// 雾面罩层的不透明度。没有合成器模糊可用时，这层是磨砂感的主要来源：
/// 它把从背后透上来的桌面内容整体提亮、压低对比，读起来才像隔着一层磨砂，
/// 而不是一块有颜色的塑料板。再高就会把底板颜色冲淡成灰白。
const GLASS_VEIL: f64 = 0.03;

/// 顶部内缘折射光的高度（像素）。玻璃上边缘受光最强，一条细亮线就能立起
/// 厚度感；放在内侧而不是压在外描边上，圆角处才不会和描边糊成一片。
const GLASS_RIM: f32 = 1.5;

/// 顶部内缘折射光的透明度。比内侧一圈的散射光更亮，因为它只占一条线。
const GLASS_RIM_LIGHT: f64 = 0.22;

/// 磨砂质感：细砂颗粒 + 内侧一圈高光边。
///
/// 只叠质感、不改底色，因此同一份实现既能盖在面板浮层的渐变底上，
/// 也能盖在播放器整窗的半透明底上。`amount` 为 0 时整段跳过，
/// 调用方想关掉磨砂不必自己判断。
pub fn frost(
    canvas: &mut Canvas,
    rect: Rect,
    radii: Radii,
    tokens: &Tokens,
    amount: f32,
) {
    if amount <= 0.0 {
        return;
    }
    canvas.grain(rect, radii, amount);
    let inner = inset_radii(radii, 1.0);
    canvas.stroke_rounded_rect(
        rect.shrink(1.0),
        inner,
        1.0,
        tokens.glass_highlight.with_alpha(GLASS_INNER_LIGHT),
    );
}

/// 内缩后的圆角：半径要跟着矩形一起收，否则内圈描边会在圆角处凸出去。
fn inset_radii(radii: Radii, amount: f32) -> Radii {
    radii.map(|radius| (radius - amount).max(0.0))
}

/// 顶部内缘的折射光：沿上边缘内侧画一条极细的亮线。
///
/// 左右两端各让出一个圆角半径，避免细线在圆角处伸到描边外面。
fn rim(canvas: &mut Canvas, rect: Rect, radii: Radii, tokens: &Tokens) {
    let inset = radii[0].min(rect.w * 0.5).max(0.0);
    let width = rect.w - inset * 2.0;
    if width <= 0.0 {
        return;
    }
    canvas.fill_rounded_rect(
        Rect::new(rect.x + inset, rect.y + 1.0, width, GLASS_RIM),
        radius_all(GLASS_RIM * 0.5),
        tokens.glass_highlight.with_alpha(GLASS_RIM_LIGHT),
    );
}

/// 画玻璃底板：自上而下高光渐变 + 磨砂颗粒 + 一圈细描边 + 内侧高光。
///
/// 状态栏岛屿、通知卡片、面板浮层、锁屏卡片都是这块底板，因此只有一份实现。
/// `bottom` 是底板主色（通常已带配置里的透明度），`highlight` 是高光层的
/// 不透明度——面积越大越淡，由调用方按视觉分量给。
pub fn glass(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    radius: f32,
    bottom: Color,
    highlight: f64,
) {
    let radii = radius_all(radius);
    // 高光只给底板叠色，不改透明度：面板透明与否完全由 `bottom` 决定。
    // 若把高光当成「顶部更透」，整块底板会变成上淡下浓，玻璃质感反而消失。
    let top = bottom
        .lerp(tokens.glass_highlight, highlight as f32)
        .with_alpha(bottom.a as f64 / 255.0);
    canvas.fill_rounded_rect_gradient(rect, radii, top, bottom);
    // 雾面罩层压在渐变之上：底板颜色仍由 `bottom` 定，这层只负责把背后的
    // 桌面内容糊掉一点，所以透明度固定，不随调用方的 highlight 走。
    canvas.fill_rounded_rect(
        rect,
        radii,
        tokens.glass_highlight.with_alpha(GLASS_VEIL),
    );
    frost(canvas, rect, radii, tokens, GLASS_GRAIN);
    rim(canvas, rect, radii, tokens);
    canvas.stroke_rounded_rect(
        rect,
        radii,
        1.0,
        tokens.outline_variant.with_alpha(GLASS_STROKE),
    );
}

/// 整窗磨砂底板：半透明主色渐变 + 颗粒，不描边也不做圆角。
///
/// 播放器、设置页这类「整个窗口就是一块玻璃」的场景用这块底板。
/// 圆角由合成器按窗口规则裁，这里再画一圈圆角会和它打架。
pub fn window_glass(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    alpha: f64,
    grain: f32,
) {
    let top = tokens.surface.lerp(tokens.glass_highlight, 0.10);
    canvas.fill_rounded_rect_gradient(
        rect,
        [0.0; 4],
        top.with_alpha(alpha),
        tokens.surface.with_alpha(alpha),
    );
    // 和浮层用同一层雾面罩，整窗与面板因此是「同一种玻璃」，只是尺寸不同。
    canvas.fill_rect(rect, tokens.glass_highlight.with_alpha(GLASS_VEIL));
    canvas.grain(rect, [0.0; 4], grain);
    // 窗口没有合成器描边，顶部这条折射光就是玻璃的上边缘。
    canvas.fill_rect(
        Rect::new(rect.x, rect.y + 1.0, rect.w, GLASS_RIM),
        tokens.glass_highlight.with_alpha(GLASS_RIM_LIGHT),
    );
}

/// 把整窗玻璃预先烘到一张离屏画布上。
///
/// 玻璃只有「尺寸 + 令牌」两个输入，窗口不变它就不变。把它烘一次存起来，
/// 每帧用 [`Canvas::copy_from`] 整块拷回，就省掉了整窗的渐变、雾面罩和
/// 颗粒三层逐像素计算——这是标签切换、悬停过渡这类全窗重绘里最贵的一段。
pub fn glass_backdrop(
    width: u32,
    height: u32,
    tokens: &Tokens,
    alpha: f64,
    grain: f32,
) -> Canvas {
    let mut canvas = Canvas::new(width, height);
    let bounds = canvas.bounds();
    window_glass(&mut canvas, bounds, tokens, alpha, grain);
    canvas
}

/// 整窗玻璃底的缓存：尺寸不变就一直复用同一张预烘画布。
///
/// 各组件每帧只做一次 `copy_from`，玻璃本身的重绘被摊到「首次打开」和
/// 「改尺寸」两个时刻。令牌变了要调 [`GlassCache::invalidate`]，
/// 否则会继续用旧主题的底图。
#[derive(Default)]
pub struct GlassCache {
    canvas: Option<Canvas>,
    size: (u32, u32),
}

impl GlassCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// 尺寸或令牌变了，作废旧底图，下次 [`GlassCache::ensure`] 重烘。
    pub fn invalidate(&mut self) {
        self.canvas = None;
        self.size = (0, 0);
    }

    /// 确保底图与当前窗口尺寸一致；尺寸没变就直接返回。
    pub fn ensure(
        &mut self,
        width: u32,
        height: u32,
        tokens: &Tokens,
        alpha: f64,
        grain: f32,
    ) {
        if width == 0 || height == 0 {
            return;
        }
        if self.canvas.is_some() && self.size == (width, height) {
            return;
        }
        self.canvas = Some(glass_backdrop(width, height, tokens, alpha, grain));
        self.size = (width, height);
    }

    pub fn get(&self) -> Option<&Canvas> {
        self.canvas.as_ref()
    }
}

/// 薄板颗粒强度。薄板面积介于浮层与整窗之间，颗粒也取中间值。
const PLATE_GRAIN: f32 = 0.03;

/// 压在整窗玻璃上的薄板：页头、侧栏、状态栏、标签轨道、播放条。
///
/// `color` 应当已经带上 [`PLATE_ALPHA`](crate::style::PLATE_ALPHA)：薄板自身
/// 要能透出整窗玻璃，否则两层不透明色叠起来会把整窗的透光彻底封死。
/// 高光渐变只改颜色不改透明度，所以这里重新按 `color` 的 alpha 铺一遍。
pub fn plate(
    canvas: &mut Canvas,
    rect: Rect,
    radii: Radii,
    tokens: &Tokens,
    color: Color,
) {
    let top = color
        .lerp(tokens.glass_highlight, 0.06)
        .with_alpha(color.a as f64 / 255.0);
    canvas.fill_rounded_rect_gradient(rect, radii, top, color);
    canvas.grain(rect, radii, PLATE_GRAIN);
    rim(canvas, rect, radii, tokens);
}

/// 画列表行：悬停/按下时铺一层状态背景，返回去掉左右内边距的内容区。
pub fn list_row(
    canvas: &mut Canvas,
    rect: Rect,
    state: WidgetState,
    tokens: &Tokens,
    shape: &Shape,
) -> Rect {
    let radii = radius_all(shape.small);
    if state.has_layer() {
        canvas.fill_rounded_rect(
            rect,
            radii,
            tokens.state_overlay(state.interaction()),
        );
    }
    content_inset(rect, rect.h * 0.30)
}

/// 按悬停进度画列表行：`t = 0` 与未悬停一致，`t = 1` 与 [`list_row`] 的悬停态一致。
///
/// 进度由 [`crate::motion::HoverSet`] 给出，中间值让状态层平滑淡入淡出，
/// 不会出现「指针一进就整块变色」的生硬切换。
pub fn list_row_fade(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    shape: &Shape,
    t: f32,
) -> Rect {
    hover_overlay(canvas, rect, radius_all(shape.small), tokens, t);
    content_inset(rect, rect.h * 0.30)
}

/// 按进度铺一层悬停状态层，是 [`list_row_fade`] 与其它控件的共用底座。
pub fn hover_overlay(
    canvas: &mut Canvas,
    rect: Rect,
    radii: Radii,
    tokens: &Tokens,
    t: f32,
) {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return;
    }
    let overlay = tokens
        .state_overlay(InteractionState::Hover)
        .fade(f64::from(t));
    canvas.fill_rounded_rect(rect, radii, overlay);
}

/// 按反馈进度铺一层状态覆盖：悬停走满等价于 `Hover`，再叠满按下等价于 `Press`。
///
/// 这是所有可交互控件的共用底座。控件先用静止态画出底色与内容，再把这一层
/// 盖上去，就能得到连续的悬停 → 按下过渡，不需要为每个控件各写一套插值。
pub fn feedback_overlay(
    canvas: &mut Canvas,
    rect: Rect,
    radii: Radii,
    tokens: &Tokens,
    feedback: Feedback,
) {
    let overlay = tokens.feedback_overlay(feedback.hover, feedback.press);
    if overlay.a == 0 {
        return;
    }
    canvas.fill_rounded_rect(rect, radii, overlay);
}

/// 按反馈进度画圆形图标按钮，几何与 [`icon_button`] 完全一致。
pub fn icon_button_feedback(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    feedback: Feedback,
) -> Rect {
    let side = rect.w.min(rect.h);
    let center = rect.centered(side, side);
    let overlay = tokens.feedback_overlay(feedback.hover, feedback.press);
    if overlay.a > 0 {
        canvas.fill_circle(
            center.center_x(),
            center.center_y(),
            side * 0.5,
            overlay,
        );
    }
    center.shrink(side * 0.14)
}

/// 按反馈进度画按钮：底色用静止态，悬停 / 按下由一层状态覆盖表达。
pub fn button_feedback(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    shape: &Shape,
    variant: ButtonVariant,
    feedback: Feedback,
) -> Rect {
    let content =
        button(canvas, rect, WidgetState::Rest, tokens, shape, variant);
    feedback_overlay(
        canvas,
        rect,
        radius_all(shape.pill(rect.h)),
        tokens,
        feedback,
    );
    content
}

/// 按反馈进度画列表行，与 [`list_row_fade`] 的区别是同时支持按下进度。
pub fn list_row_feedback(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    shape: &Shape,
    feedback: Feedback,
) -> Rect {
    feedback_overlay(canvas, rect, radius_all(shape.small), tokens, feedback);
    content_inset(rect, rect.h * 0.30)
}

/// 画选中态的列表行：主色容器铺底，内容区与 [`list_row`] 完全一致。
///
/// 选中不是交互态，所以不叠状态层——高亮本身就是选中反馈。
pub fn selected_row(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    shape: &Shape,
) -> Rect {
    canvas.fill_rounded_rect(
        rect,
        radius_all(shape.small),
        tokens.primary_container,
    );
    list_row(canvas, rect, WidgetState::Rest, tokens, shape)
}

/// 焦点环宽度。2px 是「不抢内容、又能在低对比主题下看清」的折中值。
const FOCUS_RING_W: f32 = 2.0;

/// 键盘焦点环：描一圈主色，叠在行的状态层之上。
///
/// 焦点不能只靠状态层表达——12% 的淡色和悬停几乎一样，键盘用户分不清
/// 「光标在哪一行」和「鼠标停在哪一行」。这里描边而不是铺底，因此可以和
/// 选中态的主色底色共存，不会互相盖住。
///
/// 描边内缩半个线宽，让 2px 的环完整落在圆角内侧，不会被窗口边界裁掉。
pub fn focus_ring(
    canvas: &mut Canvas,
    rect: Rect,
    shape: &Shape,
    tokens: &Tokens,
) {
    let ring = rect.shrink(FOCUS_RING_W * 0.5);
    if ring.w <= 0.0 || ring.h <= 0.0 {
        return;
    }
    let radii = radius_all((shape.small - FOCUS_RING_W * 0.5).max(1.0));
    canvas.stroke_rounded_rect(ring, radii, FOCUS_RING_W, tokens.primary);
}

/// 磁贴内边距，与卡片、按钮保持同一套间距。
const TILE_PAD: f32 = Spacing::standard().card_pad();

/// 快捷设置磁贴：启用时主色实心，未启用时描边卡片。
///
/// 返回「内容区 + 前景色」，因为启用与否会同时决定底色和文字颜色，
/// 拆成两个函数调用方每次都要自己配对，容易配错。
pub fn tile(
    canvas: &mut Canvas,
    rect: Rect,
    active: bool,
    state: WidgetState,
    tokens: &Tokens,
    shape: &Shape,
) -> (Rect, Color) {
    match active {
        true => {
            let fill = tokens.state_layer(tokens.primary, state.interaction());
            canvas.fill_rounded_rect(rect, radius_all(shape.small), fill);
            (rect.shrink(TILE_PAD), tokens.on_primary)
        }
        false => (
            card(canvas, rect, tokens, shape, 0, true, TILE_PAD),
            tokens.on_surface,
        ),
    }
}

/// 按启用进度画磁贴，几何与 [`tile`] 完全一致。
///
/// `active_t` 是 0 到 1 的连续进度：0 是描边卡片，1 是主色实心，中间是两者的
/// 混合。启用态是主色实心，状态层必须用 `on_primary` 这类浅色叠加；未启用态是
/// 描边卡片，沿用默认的表面色覆盖层——两者的叠加色也按进度插值，切换时不会
/// 出现「底色渐变、文字突然变白」的割裂。
pub fn tile_feedback(
    canvas: &mut Canvas,
    rect: Rect,
    active_t: f32,
    tokens: &Tokens,
    shape: &Shape,
    feedback: Feedback,
) -> (Rect, Color) {
    let t = active_t.clamp(0.0, 1.0);
    if t >= 1.0 {
        let (content, fg) =
            tile(canvas, rect, true, WidgetState::Rest, tokens, shape);
        let overlay = tokens.feedback_layer(fg, feedback.hover, feedback.press);
        if overlay.a > 0 {
            canvas.fill_rounded_rect(rect, radius_all(shape.small), overlay);
        }
        return (content, fg);
    }
    if t <= 0.0 {
        let (content, fg) =
            tile(canvas, rect, false, WidgetState::Rest, tokens, shape);
        let overlay = tokens.feedback_layer(fg, feedback.hover, feedback.press);
        if overlay.a > 0 {
            canvas.fill_rounded_rect(rect, radius_all(shape.medium), overlay);
        }
        return (content, fg);
    }

    // 过渡中：圆角在「卡片」与「实心块」之间插值，描边随主色铺满而淡出。
    let radii = radius_all(shape.medium + (shape.small - shape.medium) * t);
    canvas.fill_rounded_rect(
        rect,
        radii,
        tokens.elevated(tokens.surface_container, 0),
    );
    canvas.fill_rounded_rect(rect, radii, tokens.primary.with_alpha(t as f64));
    canvas.stroke_rounded_rect(
        rect,
        radii,
        1.0,
        tokens.outline_variant.with_alpha(1.0 - t as f64),
    );
    let fg = tokens.on_surface.lerp(tokens.on_primary, t);
    let overlay = tokens.feedback_layer(fg, feedback.hover, feedback.press);
    if overlay.a > 0 {
        canvas.fill_rounded_rect(rect, radii, overlay);
    }
    (rect.shrink(TILE_PAD), fg)
}

/// 日历日期格：选中（今天）时在格子中心画一个圆形高亮。
///
/// 圆用格子短边推出来，换字号或换行高时圆会跟着缩放，不会出现
/// 「字变大了、圆还是 30 像素」的错位。文字仍居中在整格里，所以返回原矩形。
pub fn date_cell(
    canvas: &mut Canvas,
    rect: Rect,
    selected: bool,
    tokens: &Tokens,
) -> Rect {
    if selected {
        let side = rect.w.min(rect.h);
        canvas.fill_circle(
            rect.center_x(),
            rect.center_y(),
            side * 0.39,
            tokens.primary,
        );
    }
    rect
}

/// 画滚动条。`offset ∈ [0, 1]` 为滚动进度，`visible ∈ (0, 1]` 为可视比例。
pub fn scrollbar(
    canvas: &mut Canvas,
    track: Rect,
    offset: f32,
    visible: f32,
    state: WidgetState,
    tokens: &Tokens,
) -> Rect {
    let visible = visible.clamp(0.0, 1.0);
    if visible >= 1.0 || track.h <= 0.0 {
        return Rect::new(track.x, track.y, track.w, 0.0);
    }
    let radii = radius_all(track.w * 0.5);
    let thumb_h = (track.h * visible).max(track.w * 2.0).min(track.h);
    let travel = track.h - thumb_h;
    let y = track.y + travel * offset.clamp(0.0, 1.0);

    canvas.fill_rounded_rect(track, radii, tokens.on_surface.fade(0.10));
    let alpha = if state.has_layer() { 0.55 } else { 0.32 };
    let thumb = Rect::new(track.x, y, track.w, thumb_h);
    canvas.fill_rounded_rect(thumb, radii, tokens.on_surface.fade(alpha));
    thumb
}

/// 画线性进度条，`value ∈ [0, 1]`。
pub fn progress(canvas: &mut Canvas, rect: Rect, value: f32, tokens: &Tokens) {
    let value = value.clamp(0.0, 1.0);
    let radii = radius_all(rect.h * 0.5);
    canvas.fill_rounded_rect(rect, radii, tokens.on_surface.fade(0.12));
    if value > 0.0 {
        let filled = Rect::new(rect.x, rect.y, rect.w * value, rect.h);
        canvas.fill_rounded_rect(filled, radii, tokens.primary);
    }
}

/// 画输入框，返回去掉内边距后的内容区。聚焦时描边换成主色并加粗。
pub fn text_field(
    canvas: &mut Canvas,
    rect: Rect,
    state: WidgetState,
    tokens: &Tokens,
    shape: &Shape,
    focused: bool,
) -> Rect {
    let radii = radius_all(shape.small);
    canvas.fill_rounded_rect(rect, radii, tokens.surface_highest);
    let (width, color) = if focused {
        (2.0, tokens.primary)
    } else if state.is_disabled() {
        (1.0, tokens.on_surface.fade(0.12))
    } else {
        (1.0, tokens.outline_variant)
    };
    canvas.stroke_rounded_rect(rect, radii, width, color);
    content_inset(rect, rect.h * 0.36)
}

/// 搜索框（M3 search bar）：胶囊底 + 左侧留给图标的槽位。
///
/// 与 [`text_field`] 的区别是形状与语义：搜索框永远是胶囊、且不需要
/// 「输入框的方角」，所以单独一份实现，避免调用方各自写半径。
/// 返回去掉左右留白后的内容区，调用方在左端画放大镜、右端排文字。
pub fn search_field(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    focused: bool,
) -> Rect {
    let radii = radius_all(rect.h * 0.5);
    canvas.fill_rounded_rect(rect, radii, tokens.surface_highest);
    let (width, color) = if focused {
        (2.0, tokens.primary)
    } else {
        (1.0, tokens.outline_variant.with_alpha(0.45))
    };
    canvas.stroke_rounded_rect(rect, radii, width, color);
    content_inset(rect, rect.h * 0.30)
}

/// 字母头像：没有应用图标时用「色调块 + 首字母」表达一个条目。
///
/// 圆角取 `small`（约为边长的 40%），是 M3 里 squircle 的比例。
/// 返回前景色，调用方用它画首字母。
pub fn avatar(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    shape: &Shape,
    seed: usize,
    selected: bool,
) -> Color {
    let (bg, fg) = tokens.avatar_colors(seed, selected);
    canvas.fill_rounded_rect(
        rect,
        radius_all(shape.small.min(rect.w * 0.4)),
        bg,
    );
    fg
}

/// 键帽：把快捷键提示画成一颗小圆角块，返回文字内容区。
///
/// 键帽只画外壳，标签仍由调用方绘制——这样一行里排「↑↓ / Enter / Esc」
/// 三颗键帽时，宽度可以按各自文字宽度算出来，不会被固定尺寸裁掉。
pub fn keycap(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    shape: &Shape,
) -> Rect {
    let radii = radius_all(shape.extra_small);
    canvas.fill_rounded_rect(rect, radii, tokens.surface_highest);
    canvas.stroke_rounded_rect(
        rect,
        radii,
        1.0,
        tokens.outline_variant.with_alpha(0.55),
    );
    rect.shrink(2.0)
}

/// 空状态底板：在内容区中央画一个淡色圆，返回圆心处的图标区。
///
/// 列表为空时只留一行底部提示会显得整块面板「空了」，这里给一个图标位，
/// 让空状态看起来是有意设计的，而不是渲染失败。
pub fn empty_state(canvas: &mut Canvas, rect: Rect, tokens: &Tokens) -> Rect {
    let side = 56.0_f32.min(rect.w.min(rect.h) * 0.6);
    let center = Rect::new(
        rect.center_x() - side * 0.5,
        rect.center_y() - side * 0.5,
        side,
        side,
    );
    canvas.fill_circle(
        center.center_x(),
        center.center_y(),
        side * 0.5,
        tokens.on_surface.fade(0.06),
    );
    center
}

/// 画分隔线，横向铺满 `rect`，垂直居中。
pub fn divider(canvas: &mut Canvas, rect: Rect, tokens: &Tokens) {
    canvas.hline(rect.x, rect.center_y(), rect.w, 1.0, tokens.divider());
}

/// 左右等距内缩，`pad` 超过一半时退化为零宽。
fn content_inset(rect: Rect, pad: f32) -> Rect {
    rect.inset(Insets {
        left: pad,
        top: 0.0,
        right: pad,
        bottom: 0.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Shape;
    use yl_core::palette::{generate, PaletteInput, DEFAULT_SEEDS};

    fn tokens() -> Tokens {
        Tokens::from_palette(&generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        }))
    }

    fn shape() -> Shape {
        Shape::from_bar(24, 14)
    }

    fn painted(canvas: &Canvas) -> usize {
        canvas.data().chunks_exact(4).filter(|px| px[3] > 0).count()
    }

    #[test]
    fn disabled_has_no_state_layer() {
        assert!(!WidgetState::Disabled.has_layer());
        assert_eq!(WidgetState::Disabled.interaction(), InteractionState::Rest);
        assert!(WidgetState::Hover.has_layer());
    }

    #[test]
    fn disabled_tint_drops_alpha() {
        let white = Color::WHITE;
        assert_eq!(WidgetState::Rest.tint(white), white);
        assert!(WidgetState::Disabled.tint(white).a < white.a);
    }

    #[test]
    fn switch_thumb_stays_inside_track() {
        let rect = Rect::new(0.0, 0.0, 60.0, 32.0);
        let off = switch_thumb(rect, 0.0);
        let on = switch_thumb(rect, 1.0);
        assert!(off.x >= rect.x);
        assert!(on.right() <= rect.right() + 0.01);
        assert!(on.x > off.x, "开启后滑块应右移");
    }

    #[test]
    fn segment_rect_tiles_without_gaps() {
        let rect = Rect::new(0.0, 0.0, 300.0, 40.0);
        let first = segment_rect(rect, 0, 3);
        let last = segment_rect(rect, 2, 3);
        assert_eq!(first.x, rect.x);
        assert!((last.right() - rect.right()).abs() < 0.01);
        assert!((first.w - 100.0).abs() < 0.01);
    }

    #[test]
    fn every_widget_paints_pixels() {
        let tokens = tokens();
        let shape = shape();
        let mut canvas = Canvas::new(200, 120);

        let rect = Rect::new(10.0, 10.0, 120.0, 40.0);
        button(
            &mut canvas,
            rect,
            WidgetState::Rest,
            &tokens,
            &shape,
            ButtonVariant::Filled,
        );
        button(
            &mut canvas,
            rect,
            WidgetState::Hover,
            &tokens,
            &shape,
            ButtonVariant::Tonal,
        );
        button(
            &mut canvas,
            rect,
            WidgetState::Rest,
            &tokens,
            &shape,
            ButtonVariant::Outlined,
        );
        button(
            &mut canvas,
            rect,
            WidgetState::Rest,
            &tokens,
            &shape,
            ButtonVariant::Text,
        );
        button(
            &mut canvas,
            rect,
            WidgetState::Rest,
            &tokens,
            &shape,
            ButtonVariant::Elevated,
        );

        let box_ = Rect::new(10.0, 60.0, 44.0, 22.0);
        switch(&mut canvas, box_, 0.5, WidgetState::Rest, &tokens);
        slider(&mut canvas, box_, 0.4, WidgetState::Rest, &tokens);
        checkbox(&mut canvas, box_, 1.0, WidgetState::Rest, &tokens);
        radio(&mut canvas, box_, 1.0, WidgetState::Rest, &tokens);
        chip(&mut canvas, box_, true, WidgetState::Rest, &tokens, &shape);
        segmented(
            &mut canvas,
            Rect::new(10.0, 95.0, 120.0, 24.0),
            3,
            1,
            &tokens,
            &shape,
        );
        card(&mut canvas, rect, &tokens, &shape, 2, true, 8.0);
        list_row(&mut canvas, box_, WidgetState::Hover, &tokens, &shape);
        list_row_fade(&mut canvas, box_, &tokens, &shape, 0.6);
        scrollbar(
            &mut canvas,
            Rect::new(180.0, 10.0, 6.0, 100.0),
            0.3,
            0.4,
            WidgetState::Rest,
            &tokens,
        );
        progress(
            &mut canvas,
            Rect::new(10.0, 118.0, 120.0, 4.0),
            0.6,
            &tokens,
        );
        text_field(&mut canvas, rect, WidgetState::Rest, &tokens, &shape, true);
        divider(&mut canvas, Rect::new(10.0, 30.0, 120.0, 2.0), &tokens);

        assert!(painted(&canvas) > 500, "所有控件都应画出像素");
    }

    #[test]
    fn full_scrollbar_draws_nothing() {
        let tokens = tokens();
        let mut canvas = Canvas::new(20, 120);
        let track = Rect::new(10.0, 0.0, 6.0, 100.0);
        let thumb =
            scrollbar(&mut canvas, track, 0.0, 1.0, WidgetState::Rest, &tokens);
        assert_eq!(thumb.h, 0.0);
        assert_eq!(painted(&canvas), 0);
    }

    #[test]
    fn list_row_fade_scales_with_progress() {
        let tokens = tokens();
        let shape = shape();
        let rect = Rect::new(4.0, 4.0, 100.0, 36.0);

        let mut none = Canvas::new(120, 48);
        list_row_fade(&mut none, rect, &tokens, &shape, 0.0);
        assert_eq!(painted(&none), 0, "进度为 0 时不铺状态层");

        let mut half = Canvas::new(120, 48);
        list_row_fade(&mut half, rect, &tokens, &shape, 0.5);

        let mut full = Canvas::new(120, 48);
        list_row_fade(&mut full, rect, &tokens, &shape, 1.0);

        let half_alpha: u64 =
            half.data().chunks_exact(4).map(|px| px[3] as u64).sum();
        let full_alpha: u64 =
            full.data().chunks_exact(4).map(|px| px[3] as u64).sum();
        assert!(half_alpha > 0, "半程应已可见");
        assert!(half_alpha < full_alpha, "半程应比全程淡");
    }

    #[test]
    fn list_row_fade_matches_hover_row_at_full_progress() {
        let tokens = tokens();
        let shape = shape();
        let rect = Rect::new(4.0, 4.0, 100.0, 36.0);

        let mut hover = Canvas::new(120, 48);
        let hover_content =
            list_row(&mut hover, rect, WidgetState::Hover, &tokens, &shape);

        let mut fade = Canvas::new(120, 48);
        let fade_content = list_row_fade(&mut fade, rect, &tokens, &shape, 1.0);

        assert_eq!(hover_content, fade_content, "内容区应与悬停态完全一致");
        assert_eq!(hover.data(), fade.data(), "满进度像素应与悬停态一致");
    }

    fn alpha_sum(canvas: &Canvas) -> u64 {
        canvas.data().chunks_exact(4).map(|px| px[3] as u64).sum()
    }

    #[test]
    fn feedback_overlay_is_continuous_from_rest_to_press() {
        let tokens = tokens();
        let rect = Rect::new(4.0, 4.0, 100.0, 36.0);
        let radii = radius_all(8.0);

        let mut rest = Canvas::new(120, 48);
        feedback_overlay(&mut rest, rect, radii, &tokens, Feedback::REST);
        assert_eq!(painted(&rest), 0, "静止态不应铺任何覆盖");

        let mut hover = Canvas::new(120, 48);
        feedback_overlay(&mut hover, rect, radii, &tokens, Feedback::HOVER);

        let mut press = Canvas::new(120, 48);
        feedback_overlay(&mut press, rect, radii, &tokens, Feedback::PRESS);

        let mut half = Canvas::new(120, 48);
        feedback_overlay(
            &mut half,
            rect,
            radii,
            &tokens,
            Feedback {
                hover: 0.5,
                press: 0.0,
            },
        );

        assert!(alpha_sum(&half) > 0, "半程悬停应已可见");
        assert!(alpha_sum(&half) < alpha_sum(&hover), "半程应比满悬停淡");
        assert!(alpha_sum(&hover) < alpha_sum(&press), "按下应比悬停更重");
    }

    fn alpha_at(canvas: &Canvas, width: usize, x: usize, y: usize) -> u8 {
        canvas.data()[(y * width + x) * 4 + 3]
    }

    #[test]
    fn focus_ring_draws_border_without_filling() {
        let tokens = tokens();
        let shape = shape();
        let rect = Rect::new(10.0, 10.0, 100.0, 28.0);

        let mut canvas = Canvas::new(120, 48);
        focus_ring(&mut canvas, rect, &shape, &tokens);

        assert!(alpha_at(&canvas, 120, 60, 11) > 0, "上边应描出环");
        assert_eq!(alpha_at(&canvas, 120, 60, 24), 0, "内部不应铺底");
        assert_eq!(alpha_at(&canvas, 120, 2, 24), 0, "环不应越出矩形");
    }

    #[test]
    fn focus_ring_skips_degenerate_rects() {
        let tokens = tokens();
        let shape = shape();

        let mut canvas = Canvas::new(20, 20);
        focus_ring(&mut canvas, Rect::new(4.0, 4.0, 1.0, 1.0), &shape, &tokens);
        assert_eq!(painted(&canvas), 0);
    }

    #[test]
    fn icon_button_feedback_matches_icon_button_at_hover() {
        let tokens = tokens();
        let rect = Rect::new(10.0, 10.0, 32.0, 32.0);

        let mut legacy = Canvas::new(60, 60);
        let legacy_content =
            icon_button(&mut legacy, rect, WidgetState::Hover, &tokens);

        let mut feedback = Canvas::new(60, 60);
        let feedback_content =
            icon_button_feedback(&mut feedback, rect, &tokens, Feedback::HOVER);

        assert_eq!(legacy_content, feedback_content, "内容区应一致");
        assert_eq!(legacy.data(), feedback.data(), "满悬停像素应与旧接口一致");
    }

    #[test]
    fn list_row_feedback_adds_press_layer() {
        let tokens = tokens();
        let shape = shape();
        let rect = Rect::new(4.0, 4.0, 100.0, 36.0);

        let mut hover = Canvas::new(120, 48);
        list_row_feedback(&mut hover, rect, &tokens, &shape, Feedback::HOVER);

        let mut press = Canvas::new(120, 48);
        list_row_feedback(&mut press, rect, &tokens, &shape, Feedback::PRESS);

        assert!(
            alpha_sum(&press) > alpha_sum(&hover),
            "按下行应比悬停行更重"
        );
    }

    #[test]
    fn tile_feedback_matches_tile_geometry_and_darkens_on_press() {
        let tokens = tokens();
        let shape = shape();
        let rect = Rect::new(8.0, 8.0, 140.0, 64.0);

        let mut rest = Canvas::new(160, 80);
        let rest_content =
            tile(&mut rest, rect, true, WidgetState::Rest, &tokens, &shape);

        let mut press = Canvas::new(160, 80);
        let press_content = tile_feedback(
            &mut press,
            rect,
            1.0,
            &tokens,
            &shape,
            Feedback::PRESS,
        );

        assert_eq!(rest_content, press_content, "内容区应与旧接口一致");
        assert!(
            alpha_sum(&press) > alpha_sum(&rest),
            "按下应叠一层更亮的状态层"
        );
    }

    #[test]
    fn tile_feedback_blends_between_inactive_and_active() {
        let tokens = tokens();
        let shape = shape();
        let rect = Rect::new(8.0, 8.0, 140.0, 64.0);

        let mut off = Canvas::new(160, 80);
        tile_feedback(&mut off, rect, 0.0, &tokens, &shape, Feedback::REST);
        let mut on = Canvas::new(160, 80);
        tile_feedback(&mut on, rect, 1.0, &tokens, &shape, Feedback::REST);

        // 中间进度既不能是卡片底色，也不能已经是主色实心。
        let mut mid = Canvas::new(160, 80);
        let (_, fg) =
            tile_feedback(&mut mid, rect, 0.5, &tokens, &shape, Feedback::REST);
        let center = mid.pixel(rect.center_x() as u32, rect.center_y() as u32);
        let off_center =
            off.pixel(rect.center_x() as u32, rect.center_y() as u32);
        let on_center =
            on.pixel(rect.center_x() as u32, rect.center_y() as u32);
        assert_ne!(center, off_center, "半程应已离开未启用态");
        assert_ne!(center, on_center, "半程应还没到启用态");
        assert_ne!(fg, tokens.on_surface, "前景色应已开始变亮");
        assert_ne!(fg, tokens.on_primary, "前景色应还没到全亮");
    }

    #[test]
    fn button_content_area_shrinks() {
        let tokens = tokens();
        let shape = shape();
        let mut canvas = Canvas::new(200, 60);
        let rect = Rect::new(0.0, 0.0, 120.0, 40.0);
        let content = button(
            &mut canvas,
            rect,
            WidgetState::Rest,
            &tokens,
            &shape,
            ButtonVariant::Filled,
        );
        assert!(content.w < rect.w);
        assert_eq!(content.h, rect.h);
        assert_eq!(content.center_x(), rect.center_x());
    }

    #[test]
    fn glass_covers_backdrop_but_keeps_corners_transparent() {
        let tokens = tokens();
        let mut canvas = Canvas::new(120, 80);
        let rect = Rect::new(4.0, 4.0, 112.0, 72.0);
        glass(
            &mut canvas,
            rect,
            &tokens,
            shape().large,
            tokens.surface_container.with_alpha(1.0),
            0.08,
        );
        assert_eq!(canvas.pixel(60, 40)[3], 255, "底板必须完全不透明");
        assert_eq!(canvas.pixel(0, 0)[3], 0, "圆角外应保持透明");
        assert_ne!(
            canvas.pixel(60, 4),
            canvas.pixel(60, 40),
            "描边必须与底板可区分"
        );
    }

    #[test]
    fn selected_row_uses_primary_container() {
        let tokens = tokens();
        let shape = shape();
        let mut canvas = Canvas::new(200, 60);
        let rect = Rect::new(10.0, 10.0, 160.0, 40.0);
        let content = selected_row(&mut canvas, rect, &tokens, &shape);
        let plain =
            list_row(&mut canvas, rect, WidgetState::Rest, &tokens, &shape);
        assert_eq!(content, plain, "选中与普通行的内容区必须一致");
        let fill = canvas.pixel(rect.center_x() as u32, rect.center_y() as u32);
        let expected = tokens.primary_container;
        assert_eq!(
            [fill[0], fill[1], fill[2]],
            [expected.r, expected.g, expected.b]
        );
    }
}
