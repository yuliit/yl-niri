//! Material 3 控件绘制层。
//! 这一层只负责「把控件状态画成像素」：不持有状态、不建节点树、不派发事件。

use crate::geom::{radius_all, Insets, Radii, Rect};
use crate::motion::{slide_rect, Feedback};
use crate::paint::{Canvas, Color};
use crate::style::{Elevation, InteractionState, Shape, Spacing, Tokens};

/// 全桌面统一的控件圆角基准：按钮、标签、列表行、卡片、浮层、输入框都从这里派生。
pub const RADIUS: f32 = 14.0;
/// 输入框的统一圆角：搜索栏、文本字段都走这一档，整桌面的输入框同一种形状。
pub const FIELD_RADIUS: f32 = RADIUS;
/// 菜单与列表行的统一圆角：选中高亮、悬停状态层都按这一档收边。
pub const ROW_RADIUS: f32 = RADIUS;

/// 全桌面唯一的控件圆角公式：基准半径，被短边的一半封顶。
///
/// 所有控件共用同一个函数，圆角只由控件尺寸决定，不会谁高谁矮就换个风格。
pub fn radius(w: f32, h: f32) -> f32 {
    RADIUS.min(w * 0.5).min(h * 0.5)
}

/// 与 [`radius`] 同一条曲线，直接给四个角。
pub fn radius_of(w: f32, h: f32) -> Radii {
    radius_all(radius(w, h))
}

/// 直接按整块矩形取圆角：绘制与命中测试都传矩形，省掉两次取字段。
pub fn radius_rect(rect: Rect) -> f32 {
    radius(rect.w, rect.h)
}

/// 只知高度时的入口：等价于正方形控件（`radius(h, h)`），供老调用点沿用。
pub fn control_radius(h: f32) -> f32 {
    radius(h, h)
}

/// 图标格（图标按钮的悬停 / 按下状态层）的圆角：取边长的 32%，再由统一圆角封顶。
pub fn icon_layer_radius(side: f32) -> f32 {
    (side * 0.32).min(RADIUS)
}
/// 开关轨道的标准尺寸，与 M3 的开关一致。
pub const SWITCH_W: f32 = 52.0;
/// 开关轨道的标准高度。
pub const SWITCH_H: f32 = 32.0;
/// 开关轨道的圆角：与按钮同一条曲线，轨道再矮时按半高收边。
pub fn switch_radius(track_h: f32) -> f32 {
    radius(track_h, track_h)
}

/// 在控件区域右侧摆一枚开关，返回轨道矩形。
pub fn switch_track(area: Rect) -> Rect {
    let h = SWITCH_H.min(area.h).max(0.0);
    let w = (h * SWITCH_W / SWITCH_H).min(area.w);
    Rect::new(area.right() - w, area.center_y() - h * 0.5, w, h)
}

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
    /// 中性容器底，工具栏里的常规动作。
    Neutral,
}

/// 按钮的容器色与内容色。调用方拿内容色去画文字和图标。
pub fn button_colors(
    tokens: &Tokens,
    variant: ButtonVariant,
) -> (Color, Color) {
    match variant {
        ButtonVariant::Filled => (tokens.primary_fill, tokens.on_primary),
        ButtonVariant::Tonal => {
            (tokens.primary_container, tokens.on_primary_container)
        }
        ButtonVariant::Outlined => (Color::TRANSPARENT, tokens.primary),
        ButtonVariant::Text => (Color::TRANSPARENT, tokens.primary),
        ButtonVariant::Elevated => (tokens.surface_low, tokens.primary),
        ButtonVariant::Neutral => (tokens.surface_container, tokens.on_surface),
    }
}

/// 按钮内容（文字 / 图标）的颜色，含禁用态。
pub fn button_content_color(
    tokens: &Tokens,
    variant: ButtonVariant,
    state: WidgetState,
) -> Color {
    if state.is_disabled() {
        return tokens.on_surface.fade(0.38);
    }
    button_colors(tokens, variant).1
}

/// 画按钮，返回去掉左右内边距后的内容区。
pub fn button(
    canvas: &mut Canvas,
    rect: Rect,
    state: WidgetState,
    tokens: &Tokens,
    _shape: &Shape,
    variant: ButtonVariant,
) -> Rect {
    let radii = radius_of(rect.w, rect.h);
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

/// 画图标按钮的状态层，返回居中的方形内容区（边长 72%）。
pub fn icon_button(
    canvas: &mut Canvas,
    rect: Rect,
    state: WidgetState,
    tokens: &Tokens,
) -> Rect {
    let side = rect.w.min(rect.h);
    let center = rect.centered(side, side);
    if state.has_layer() {
        canvas.fill_rounded_rect(
            center,
            radius_all(icon_layer_radius(side)),
            tokens.state_overlay(state.interaction()),
        );
    }
    center.shrink(side * 0.14)
}

/// 开关滑块的几何：`on_t ∈ [0, 1]` 为开启动画进度，返回滑块圆的外接矩形。
/// 而不是一枚小圆平移，这也是它看起来比固定大小滑块更有分量的原因。
pub fn switch_thumb(rect: Rect, on_t: f32) -> Rect {
    switch_thumb_at(rect, on_t, false)
}

fn switch_thumb_at(rect: Rect, on_t: f32, pressed: bool) -> Rect {
    let t = on_t.clamp(0.0, 1.0);
    let h = rect.h.min(rect.w * 0.62);
    let track = Rect::new(rect.x, rect.center_y() - h * 0.5, rect.w, h);
    let ratio = if pressed { 0.875 } else { 0.5 + 0.25 * t };
    let side = h * ratio;
    let inset = (h - side) * 0.5;
    let travel = (track.w - side - inset * 2.0).max(0.0);
    let x = track.x + inset + travel * t;
    Rect::new(x, track.center_y() - side * 0.5, side, side)
}

/// 画 M3 开关。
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
    let radii = radius_all(switch_radius(h));

    let fill = if state.is_disabled() {
        tokens.on_surface.fade(0.12)
    } else {
        tokens.surface_highest.lerp(tokens.primary_fill, t)
    };
    canvas.fill_rounded_rect(track, radii, fill);
    if !state.is_disabled() && t < 1.0 {
        canvas.stroke_rounded_rect(
            track,
            radii,
            2.0,
            tokens.outline.fade((1.0 - t) as f64),
        );
    }
    if state.has_layer() {
        canvas.fill_rounded_rect(
            track,
            radii,
            tokens.state_layer(fill, state.interaction()),
        );
    }

    let pressed = matches!(state, WidgetState::Press | WidgetState::Drag);
    let thumb = switch_thumb_at(rect, t, pressed);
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

    // 打开态在滑块里打一枚对号：滑块与轨道是同一色系的两块同色面，
    // 只靠滑块位置很难一眼看出「开」，对号把状态说清楚。
    if !state.is_disabled() && t > 0.5 {
        let side = thumb.w * 0.58;
        let glyph = Rect::new(
            thumb.center_x() - side * 0.5,
            thumb.center_y() - side * 0.5,
            side,
            side,
        );
        crate::icon::check(
            canvas,
            glyph,
            tokens.primary.with_alpha(((t - 0.5) * 2.0) as f64),
        );
    }

    track
}

/// 滑杆的几何：轨道矩形、滑块在轨道内的水平内缩、滑块宽高。
pub struct SliderMetrics {
    pub track: Rect,
    pub inset: f32,
    pub handle_w: f32,
    pub handle_h: f32,
}

pub fn slider_metrics(rect: Rect) -> SliderMetrics {
    let track_h = 16.0_f32.min(rect.h);
    let handle_w = 4.0;
    SliderMetrics {
        track: Rect::new(
            rect.x,
            rect.center_y() - track_h * 0.5,
            rect.w,
            track_h,
        ),
        inset: handle_w * 0.5,
        handle_w,
        handle_h: (track_h + 12.0).min(rect.h),
    }
}

/// 画滑杆，返回滑块的外接矩形。
pub fn slider(
    canvas: &mut Canvas,
    rect: Rect,
    value: f32,
    state: WidgetState,
    tokens: &Tokens,
) -> Rect {
    let value = value.clamp(0.0, 1.0);
    let metrics = slider_metrics(rect);
    let track = metrics.track;
    let cy = track.center_y();
    let radii = radius_of(track.w, track.h);
    let span = (track.w - metrics.inset * 2.0).max(0.0);
    let thumb_x = track.x + metrics.inset + span * value;

    let active = if state.is_disabled() {
        tokens.on_surface.fade(0.24)
    } else {
        tokens.primary_fill
    };
    canvas.fill_rounded_rect(track, radii, tokens.on_surface.fade(0.16));
    let filled = Rect::new(track.x, track.y, thumb_x - track.x, track.h);
    if filled.w > 0.0 {
        // 圆角只留在轨道起点那一端，靠滑块的一侧切平：跟着值一起跑的圆头
        // 会一直浮在轨道中间，看着像另一颗药丸叠上来。
        canvas.fill_rounded_rect(
            filled,
            [radii[0], 0.0, 0.0, radii[3]],
            active,
        );
    }

    let handle = Rect::new(
        (thumb_x - metrics.handle_w * 0.5).round(),
        (cy - metrics.handle_h * 0.5).round(),
        metrics.handle_w,
        metrics.handle_h,
    );
    // 描边用底板色（M3 的「间隙」画法）：滑块不是贴着轨道画一圈描边，
    // 而是和轨道之间留一道底色的缝。深色主题里这道缝是
    // 近黑的一条线——左边压着填充段的亮条、右边压着轨道，两边都亮，中间那道
    // 黑线一眼就能看见；用 outline 那种中灰反而和轨道亮度接近，糊成一片。
    let gap = tokens.surface;
    // 滑块画成胶囊：底色缝顺着圆角把上下两端也兜住，整条读作「亮条 + 一圈
    // 黑边」；直角竖条只有左右两列是深色，上下两端还是敞开的，不像描边。
    let handle_radius = metrics.handle_w * 0.5;
    canvas.fill_rounded_rect(handle, radius_all(handle_radius), gap);
    let core = Rect::new(
        handle.x + 1.0,
        handle.y + 1.0,
        (handle.w - 2.0).max(0.0),
        (handle.h - 2.0).max(0.0),
    );
    canvas.fill_rounded_rect(
        core,
        radius_all((handle_radius - 1.0).max(0.0)),
        active,
    );

    handle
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
        canvas.fill_rounded_rect(
            box_,
            radii,
            tokens.primary_fill.fade(t as f64),
        );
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
            tokens.primary_fill,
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
    _shape: &Shape,
) -> Rect {
    let radii = radius_of(rect.w, rect.h);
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

/// 非交互的胶囊标签：格式、状态、计数这类小块文字的底色。
pub fn badge(
    canvas: &mut Canvas,
    rect: Rect,
    tone: Color,
    _shape: &Shape,
) -> Rect {
    let radii = radius_of(rect.w, rect.h);
    canvas.fill_rounded_rect(rect, radii, tone);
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

/// 标签轨道与选中块之间的留白：与列表行高亮块同一档。
pub const SEGMENT_PAD: f32 = 4.0;

/// 一组互斥标签的外框：把所有项的包围盒向外扩出 [`SEGMENT_PAD`]。
pub fn segment_track(items: &[Rect]) -> Option<Rect> {
    let first = items.first()?;
    let last = items.last()?;
    Some(Rect::new(
        first.x - SEGMENT_PAD,
        first.y - SEGMENT_PAD,
        last.right() - first.x + SEGMENT_PAD * 2.0,
        first.h + SEGMENT_PAD * 2.0,
    ))
}

/// 画标签轨道：一条胶囊底，给「一组互斥选项」一个明确边界。
pub fn segmented_track(canvas: &mut Canvas, track: Rect, tone: Color) {
    let radii = radius_of(track.w, track.h);
    canvas.fill_rounded_rect(track, radii, tone);
}

/// 画选中块：`position` 是连续下标，切换时在相邻两项之间滑过去。
pub fn segmented_indicator(
    canvas: &mut Canvas,
    items: &[Rect],
    position: f32,
    tokens: &Tokens,
) {
    if let Some(pill) = slide_rect(items, position) {
        canvas.fill_rounded_rect(
            pill,
            radius_of(pill.w, pill.h),
            tokens.primary_container,
        );
    }
}

/// 选中块覆盖到哪，文字就亮到哪：过渡期间两项同时处于中间色。
pub fn segmented_emphasis(position: f32, index: usize) -> f32 {
    (1.0 - (position - index as f32).abs()).clamp(0.0, 1.0)
}

/// 画分段控件：轨道 + 选中段，段之间不再画分隔线。
pub fn segmented(
    canvas: &mut Canvas,
    rect: Rect,
    count: usize,
    selected: usize,
    tokens: &Tokens,
    _shape: &Shape,
) {
    if count == 0 {
        return;
    }
    segmented_track(canvas, rect, tokens.surface_highest);
    let inner = rect.shrink(SEGMENT_PAD);
    let items: Vec<Rect> = (0..count)
        .map(|index| segment_rect(inner, index, count))
        .collect();
    segmented_indicator(canvas, &items, selected as f32, tokens);
}

/// 下拉选择器的触发键：收起时是表面色胶囊，展开时换成主色容器。
pub fn menu_button(
    canvas: &mut Canvas,
    rect: Rect,
    open: bool,
    tokens: &Tokens,
    _shape: &Shape,
    feedback: Feedback,
) -> Rect {
    let radii = radius_of(rect.w, rect.h);
    let (fill, base) = match open {
        true => (tokens.primary_container, tokens.on_primary_container),
        false => (tokens.surface_high, tokens.on_surface),
    };
    canvas.fill_rounded_rect(rect, radii, fill);
    let overlay = tokens.feedback_layer(base, feedback.hover, feedback.press);
    if overlay.a > 0 {
        canvas.fill_rounded_rect(rect, radii, overlay);
    }
    content_inset(rect, rect.h * 0.38)
}

/// 画卡片，返回按 `pad` 内缩后的内容区。
pub fn card(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    _shape: &Shape,
    level: u8,
    outlined: bool,
    pad: f32,
) -> Rect {
    let radii = radius_of(rect.w, rect.h);
    let base = tokens.elevated(tokens.surface_container, level);
    canvas.fill_rounded_rect(rect, radii, base);
    if outlined {
        canvas.stroke_rounded_rect(rect, radii, 1.0, tokens.outline_variant);
    }
    rect.shrink(pad)
}

/// 画浮层底板：一块实心的 M3 表面。
pub fn glass(canvas: &mut Canvas, rect: Rect, radius: f32, color: Color) {
    canvas.fill_rounded_rect(rect, radius_all(radius), color);
}

/// 一层浮层投影：投影只落在轮廓之外，不会盖住主体本身。
pub fn shadow(
    canvas: &mut Canvas,
    rect: Rect,
    radius: f32,
    tokens: &Tokens,
    level: u8,
) {
    let shadow = Elevation::standard().level(level);
    canvas.soft_shadow(
        rect,
        radius_all(radius),
        shadow.blur,
        shadow.offset_y,
        tokens.shadow_color(shadow),
    );
}

/// 实心表面 + 1px 轮廓：浮层底板本体，不带投影。
pub fn outlined(
    canvas: &mut Canvas,
    rect: Rect,
    radius: f32,
    tokens: &Tokens,
    fill: Color,
) {
    let radii = radius_all(radius);
    canvas.fill_rounded_rect(rect, radii, fill);
    canvas.stroke_rounded_rect(
        rect.shrink(0.5),
        radii,
        1.0,
        tokens.outline_variant,
    );
}

/// 浮层卡片：投影 + 实心表面 + 1px 轮廓。
/// 只靠表面色的明度差不足以分层，必须补一层投影。
pub fn floating(
    canvas: &mut Canvas,
    rect: Rect,
    radius: f32,
    tokens: &Tokens,
    level: u8,
    fill: Color,
) {
    shadow(canvas, rect, radius, tokens, level);
    outlined(canvas, rect, radius, tokens, fill);
}

/// 整窗底色：一块带透明度的 M3 表面色，不描边也不做圆角。
pub fn window_glass(canvas: &mut Canvas, rect: Rect, tokens: &Tokens) {
    canvas.fill_rect(rect, tokens.window);
}

/// 压在整窗底色上的薄板：页头、侧栏、状态栏、标签轨道、播放条。
pub fn plate(
    canvas: &mut Canvas,
    rect: Rect,
    radii: Radii,
    _tokens: &Tokens,
    color: Color,
) {
    canvas.fill_rounded_rect(rect, radii, color);
}

/// 模态遮罩：压在窗口内容之上，把注意力收进对话框。
pub fn scrim(canvas: &mut Canvas, rect: Rect) {
    canvas.fill_rect(rect, Color::rgba(0, 0, 0, 150));
}

/// 模态对话框底板：大圆角表面 + 投影 + 细描边。
pub fn dialog(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    _shape: &Shape,
) {
    floating(canvas, rect, RADIUS, tokens, 4, tokens.surface_container);
}

/// 浮在内容之上的菜单底板：投影 + 近不透明表面 + 细描边。
/// 只靠表面色的明度差不足以分层，必须补一层投影把它抬起来。
pub fn menu_surface(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    _shape: &Shape,
) {
    floating(
        canvas,
        rect,
        RADIUS,
        tokens,
        3,
        tokens.surface_high.with_alpha(0.96),
    );
}

/// 一列等高行的可见行数：给定可摆行的区域高度与行高，能完整放几行。
pub fn visible_rows(height: f32, row_height: f32) -> usize {
    if height <= 0.0 || row_height <= 0.0 {
        return 0;
    }
    (height / row_height).floor().max(0.0) as usize
}

/// 第 `index` 行（从列表顶部数）的矩形，`scroll` 以行为单位。
pub fn row_rect(
    area: Rect,
    row_height: f32,
    index: usize,
    scroll: f32,
) -> Rect {
    Rect::new(
        area.x,
        area.y + index as f32 * row_height - scroll * row_height,
        area.w,
        row_height,
    )
}

/// 画列表行：悬停/按下时铺一层状态背景，返回去掉左右内边距的内容区。
pub fn list_row(
    canvas: &mut Canvas,
    rect: Rect,
    state: WidgetState,
    tokens: &Tokens,
    _shape: &Shape,
) -> Rect {
    let radii = radius_of(rect.w, rect.h);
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
pub fn list_row_fade(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    _shape: &Shape,
    t: f32,
) -> Rect {
    hover_overlay(canvas, rect, radius_of(rect.w, rect.h), tokens, t);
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
pub fn feedback_overlay(
    canvas: &mut Canvas,
    rect: Rect,
    radii: Radii,
    tokens: &Tokens,
    feedback: Feedback,
) {
    feedback_overlay_faded(canvas, rect, radii, tokens, feedback, 1.0);
}

/// [`feedback_overlay`] 的带透明度版本：状态层整体再乘 `alpha`。
///
/// 通知卡片、播放控制条这类表面会整体淡入淡出，状态层必须跟着一起淡，
/// 否则淡出后还剩一块不透明的色块。
pub fn feedback_overlay_faded(
    canvas: &mut Canvas,
    rect: Rect,
    radii: Radii,
    tokens: &Tokens,
    feedback: Feedback,
    alpha: f64,
) {
    let overlay = tokens.feedback_overlay(feedback.hover, feedback.press);
    if overlay.a == 0 || alpha <= 0.0 {
        return;
    }
    canvas.fill_rounded_rect(rect, radii, overlay.fade(alpha));
}

/// 淡染悬停层：`base` 是悬停吃满时的透明度，按下再叠 0.6 倍。
pub fn hover_tint(
    canvas: &mut Canvas,
    rect: Rect,
    radii: Radii,
    color: Color,
    feedback: Feedback,
    base: f64,
) {
    let hover = f64::from(feedback.hover.clamp(0.0, 1.0));
    let press = f64::from(feedback.press.clamp(0.0, 1.0));
    let alpha = base * hover + base * 0.6 * press;
    if alpha <= 0.0 {
        return;
    }
    canvas.fill_rounded_rect(rect, radii, color.with_alpha(alpha));
}

/// 图标格悬停胶囊的规格：生长起点、主色淡染浓度与描边强度。
#[derive(Clone, Copy, Debug)]
pub struct ChipSpec {
    /// 悬停起点占满格的比例，`1.0` 表示不生长。
    pub min_scale: f32,
    /// 悬停吃满时的主色透明度。
    pub tint: f64,
    /// 按下时再叠的主色透明度。
    pub press_tint: f64,
    /// 悬停吃满时的描边透明度，`0.0` 表示不描边。
    pub stroke: f64,
}

/// Dock 图标格：生长幅度小，靠淡染与按下加深给出反馈。
pub const CHIP_DOCK: ChipSpec = ChipSpec {
    min_scale: 0.86,
    tint: 0.12,
    press_tint: 0.08,
    stroke: 0.0,
};

/// 状态栏托盘格：生长幅度更大，并描一圈主色边把 16px 图标框住。
pub const CHIP_TRAY: ChipSpec = ChipSpec {
    min_scale: 0.82,
    tint: 0.14,
    press_tint: 0.10,
    stroke: 0.45,
};

/// 图标格的悬停胶囊：绕 `base` 中心按悬停进度长到满格，主色淡染并可按需描边。
pub fn hover_chip(
    canvas: &mut Canvas,
    base: Rect,
    feedback: Feedback,
    tokens: &Tokens,
    radius_cap: f32,
    spec: ChipSpec,
) {
    let hover = f64::from(feedback.hover.clamp(0.0, 1.0));
    if hover <= 0.01 {
        return;
    }
    let press = f64::from(feedback.press.clamp(0.0, 1.0));
    let side =
        base.w * (spec.min_scale + (1.0 - spec.min_scale) * hover as f32);
    let chip = Rect::new(
        base.center_x() - side * 0.5,
        base.center_y() - side * 0.5,
        side,
        side,
    );
    let radii = radius_all(icon_layer_radius(side).min(radius_cap));
    canvas.fill_rounded_rect(
        chip,
        radii,
        tokens
            .primary
            .with_alpha(spec.tint * hover + spec.press_tint * press),
    );
    if spec.stroke > 0.0 {
        canvas.stroke_rounded_rect(
            chip,
            radii,
            1.0,
            tokens.primary.with_alpha(spec.stroke * hover),
        );
    }
}

/// 在给定形状的实心按钮上叠状态层，并把覆盖层透明度乘上底色透明度。
fn shape_button_feedback(
    canvas: &mut Canvas,
    rect: Rect,
    radii: Radii,
    fill: Color,
    content: Color,
    tokens: &Tokens,
    feedback: Feedback,
) {
    canvas.fill_rounded_rect(rect, radii, fill);
    let overlay = tokens
        .feedback_layer(content, feedback.hover, feedback.press)
        .fade(f64::from(fill.a) / 255.0);
    if overlay.a > 0 {
        canvas.fill_rounded_rect(rect, radii, overlay);
    }
}

/// 实心图标按钮：播放/暂停、前后切换这类「实心底 + 图标」的控件。
pub fn solid_button(
    canvas: &mut Canvas,
    rect: Rect,
    fill: Color,
    content: Color,
    tokens: &Tokens,
    feedback: Feedback,
) -> Rect {
    let side = rect.w.min(rect.h);
    let center = rect.centered(side, side);
    shape_button_feedback(
        canvas,
        center,
        radius_of(side, side),
        fill,
        content,
        tokens,
        feedback,
    );
    center.shrink(side * 0.28)
}

/// 实心胶囊按钮：控制条里的「适应画面」这类短标签键。
pub fn pill_button(
    canvas: &mut Canvas,
    rect: Rect,
    fill: Color,
    content: Color,
    tokens: &Tokens,
    feedback: Feedback,
) {
    shape_button_feedback(
        canvas,
        rect,
        radius_of(rect.w, rect.h),
        fill,
        content,
        tokens,
        feedback,
    );
}

/// 按反馈进度画图标按钮的状态层，几何与 [`icon_button`] 完全一致。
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
        canvas.fill_rounded_rect(
            center,
            radius_all(icon_layer_radius(side)),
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
    button_feedback_state(
        canvas,
        rect,
        WidgetState::Rest,
        tokens,
        shape,
        variant,
        feedback,
    )
}

/// 按反馈进度画按钮，同时允许指定静止态。
pub fn button_feedback_state(
    canvas: &mut Canvas,
    rect: Rect,
    state: WidgetState,
    tokens: &Tokens,
    shape: &Shape,
    variant: ButtonVariant,
    feedback: Feedback,
) -> Rect {
    let content = button(canvas, rect, state, tokens, shape, variant);
    if !state.is_disabled() {
        feedback_overlay(
            canvas,
            rect,
            radius_of(rect.w, rect.h),
            tokens,
            feedback,
        );
    }
    content
}

/// 按反馈进度画列表行，与 [`list_row_fade`] 的区别是同时支持按下进度。
/// 菜单、列表、侧栏的选中与悬停必须长得一模一样。
pub fn list_row_feedback(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    _shape: &Shape,
    feedback: Feedback,
) -> Rect {
    feedback_overlay(canvas, rect, radius_of(rect.w, rect.h), tokens, feedback);
    content_inset(rect, rect.h * 0.30)
}

/// 画选中态的列表行：主色容器铺底，内容区与 [`list_row`] 完全一致。
pub fn selected_row(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    shape: &Shape,
) -> Rect {
    canvas.fill_rounded_rect(
        rect,
        radius_of(rect.w, rect.h),
        tokens.primary_container,
    );
    list_row(canvas, rect, WidgetState::Rest, tokens, shape)
}

/// 焦点环宽度。2px 是「不抢内容、又能在低对比主题下看清」的折中值。
const FOCUS_RING_W: f32 = 2.0;

/// 键盘焦点环：描一圈主色，叠在行的状态层之上。
///
/// 焦点不能只靠状态层表达——12% 的淡色和悬停几乎一样，键盘用户分不清自己在哪一行。
pub fn focus_ring(
    canvas: &mut Canvas,
    rect: Rect,
    _shape: &Shape,
    tokens: &Tokens,
) {
    let ring = rect.shrink(FOCUS_RING_W * 0.5);
    if ring.w <= 0.0 || ring.h <= 0.0 {
        return;
    }
    let radii =
        radius_all((radius(ring.w, ring.h) - FOCUS_RING_W * 0.5).max(1.0));
    canvas.stroke_rounded_rect(ring, radii, FOCUS_RING_W, tokens.primary);
}

/// 磁贴内边距，与卡片、按钮保持同一套间距。
const TILE_PAD: f32 = Spacing::standard().card_pad();

/// 快捷设置磁贴：启用时主色实心，未启用时描边卡片。
///
/// 返回「内容区 + 前景色」，因为启用与否会同时决定底色和文字颜色，
/// 分成两次查询容易画出底色与文字不搭的组合。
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
            let fill =
                tokens.state_layer(tokens.primary_fill, state.interaction());
            canvas.fill_rounded_rect(rect, radius_of(rect.w, rect.h), fill);
            (rect.shrink(TILE_PAD), tokens.on_primary)
        }
        false => (
            card(canvas, rect, tokens, shape, 0, true, TILE_PAD),
            tokens.on_surface,
        ),
    }
}

/// 按启用进度画磁贴，几何与 [`tile`] 完全一致。
/// 混合。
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
            canvas.fill_rounded_rect(rect, radius_of(rect.w, rect.h), overlay);
        }
        return (content, fg);
    }
    if t <= 0.0 {
        let (content, fg) =
            tile(canvas, rect, false, WidgetState::Rest, tokens, shape);
        let overlay = tokens.feedback_layer(fg, feedback.hover, feedback.press);
        if overlay.a > 0 {
            canvas.fill_rounded_rect(rect, radius_of(rect.w, rect.h), overlay);
        }
        return (content, fg);
    }

    // 过渡中：圆角在「卡片」与「实心块」之间插值，描边随主色铺满而淡出。
    let radii = radius_of(rect.w, rect.h);
    canvas.fill_rounded_rect(
        rect,
        radii,
        tokens.elevated(tokens.surface_container, 0),
    );
    canvas.fill_rounded_rect(
        rect,
        radii,
        tokens.primary_fill.with_alpha(t as f64),
    );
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

/// 媒体格：图像已经画在格里，这里只补状态层与边框。
///
/// 壁纸缩略图、图片缩略图这类内容本身占满整格的控件不能铺底色，
/// 否则缩略图会被一层半透明色罩住。
pub fn media_tile(
    canvas: &mut Canvas,
    rect: Rect,
    radii: Radii,
    active: bool,
    tokens: &Tokens,
    feedback: Feedback,
) {
    let overlay = tokens.feedback_overlay(feedback.hover, feedback.press);
    if overlay.a > 0 {
        canvas.fill_rounded_rect(rect, radii, overlay);
    }
    if active {
        let ring = rect.shrink(FOCUS_RING_W * 0.5);
        let inner = radii.map(|r| (r - FOCUS_RING_W * 0.5).max(1.0));
        canvas.stroke_rounded_rect(ring, inner, FOCUS_RING_W, tokens.primary);
    } else {
        canvas.stroke_rounded_rect(rect, radii, 1.0, tokens.outline_variant);
    }
}

/// 日历日期格：选中（今天）时在格子中心画一个圆形高亮。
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
            tokens.primary_fill,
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
    let radii = radius_of(track.w, track.h);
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
    let radii = radius_of(rect.w, rect.h);
    canvas.fill_rounded_rect(rect, radii, tokens.on_surface.fade(0.12));
    if value > 0.0 {
        let filled = Rect::new(rect.x, rect.y, rect.w * value, rect.h);
        canvas.fill_rounded_rect(filled, radii, tokens.primary_fill);
    }
}

/// 可拖动的媒体进度轨：胶囊底 + 已播填充 + 圆形把手。
pub fn media_progress(
    canvas: &mut Canvas,
    rect: Rect,
    value: f32,
    fill: Color,
    opacity: f32,
    tokens: &Tokens,
) {
    let value = value.clamp(0.0, 1.0);
    let o = f64::from(opacity.clamp(0.0, 1.0));
    let radii = radius_of(rect.w, rect.h);
    canvas.fill_rounded_rect(rect, radii, tokens.surface_highest.fade(o));
    if value > 0.0 {
        let filled =
            Rect::new(rect.x, rect.y, (rect.w * value).max(rect.h), rect.h);
        canvas.fill_rounded_rect(filled, radii, fill.fade(o));
    }
    let knob_x = rect.x + rect.w * value;
    canvas.fill_circle(knob_x, rect.center_y(), rect.h * 0.85, fill.fade(o));
    canvas.fill_circle(
        knob_x,
        rect.center_y(),
        rect.h * 0.45,
        tokens.surface.fade(o),
    );
}

/// M3 文本字段的两种形态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextFieldVariant {
    /// 填充式：容器色 + 上两角圆角 + 底部指示线，适合紧凑表单。
    #[default]
    Filled,
    /// 描边式：透明容器 + 四周描边，标签浮起时嵌进顶边缺口。
    Outlined,
}

/// M3 文本字段的几何结果。
#[derive(Clone, Copy, Debug)]
pub struct TextFieldLayout {
    /// 容器矩形；画描边式标签缺口时要用它定位顶边。
    pub container: Rect,
    /// 输入文本区域。
    pub content: Rect,
    /// 标签区域。
    pub label: Rect,
    /// 标签是否浮起（聚焦或已有内容时浮起）。
    pub floating: bool,
}

/// 文本字段的水平内边距，M3 为 16dp。
const FIELD_PAD: f32 = 16.0;
/// 浮起标签到容器顶边的距离，M3 为 8dp。
const FIELD_LABEL_GAP: f32 = 8.0;
/// 浮起标签自身的高度。
const FIELD_LABEL_H: f32 = 16.0;

/// 去掉左右内边距后的整行区域：没有标签的字段用它定位输入文本。
fn field_inset(rect: Rect) -> Rect {
    let pad = FIELD_PAD.min(rect.w * 0.25);
    Rect::new(rect.x + pad, rect.y, (rect.w - pad * 2.0).max(0.0), rect.h)
}

/// 画 M3 文本字段，返回标签与输入区的几何。
#[allow(clippy::too_many_arguments)]
pub fn text_field_layout(
    canvas: &mut Canvas,
    rect: Rect,
    state: WidgetState,
    tokens: &Tokens,
    _shape: &Shape,
    variant: TextFieldVariant,
    focused: bool,
    floating: bool,
) -> TextFieldLayout {
    let disabled = state.is_disabled();
    let hover = matches!(state, WidgetState::Hover);
    let pad = FIELD_PAD.min(rect.w * 0.25);
    let radii = radius_of(rect.w, rect.h);
    match variant {
        TextFieldVariant::Filled => {
            // 填充式：容器四角同半径，靠色调差浮在卡片上；静止时不描边，
            // 聚焦时只点亮底边，容器本身不换色、不整圈描边。
            let container = match disabled {
                true => tokens.on_surface.fade(0.04),
                false => tokens.surface_highest,
            };
            canvas.fill_rounded_rect(rect, radii, container);
            let ring = match (disabled, hover) {
                (true, _) => Some((1.0, tokens.on_surface.fade(0.12))),
                (_, true) => Some((1.0, tokens.on_surface_variant)),
                _ => None,
            };
            if let Some((width, color)) = ring {
                canvas.stroke_rounded_rect(rect, radii, width, color);
            }
            if focused && !disabled {
                focus_underline(canvas, rect, tokens);
            }
        }
        TextFieldVariant::Outlined => {
            // 描边式同样只把底边点亮：整圈描边保持 1dp，聚焦不把它加粗换色。
            let (width, color) = match (disabled, hover) {
                (true, _) => (1.0, tokens.on_surface.fade(0.12)),
                (_, true) => (1.0, tokens.on_surface),
                _ => (1.0, tokens.outline),
            };
            canvas.stroke_rounded_rect(rect, radii, width, color);
            if focused && !disabled {
                focus_underline(canvas, rect, tokens);
            }
        }
    }

    let width = (rect.w - pad * 2.0).max(0.0);
    let (label, content) = match (variant, floating) {
        // 描边式的浮起标签压在顶边上：一半在容器内、一半在外。
        (TextFieldVariant::Outlined, true) => (
            Rect::new(
                rect.x + pad,
                rect.y - FIELD_LABEL_H * 0.5,
                width,
                FIELD_LABEL_H,
            ),
            Rect::new(rect.x + pad, rect.y, width, rect.h),
        ),
        (_, true) => (
            Rect::new(
                rect.x + pad,
                rect.y + FIELD_LABEL_GAP,
                width,
                FIELD_LABEL_H,
            ),
            Rect::new(
                rect.x + pad,
                rect.y + FIELD_LABEL_GAP + FIELD_LABEL_H,
                width,
                (rect.h - FIELD_LABEL_GAP - FIELD_LABEL_H).max(0.0),
            ),
        ),
        (_, false) => {
            let line = Rect::new(rect.x + pad, rect.y, width, rect.h);
            (line, line)
        }
    };
    TextFieldLayout {
        container: rect,
        content,
        label,
        floating,
    }
}

/// 描边式文本字段的标签缺口：擦掉标签底下的顶边描边，再让调用方画标签。
pub fn text_field_notch(
    canvas: &mut Canvas,
    layout: &TextFieldLayout,
    label_w: f32,
    backing: Color,
) {
    if !layout.floating {
        return;
    }
    let notch = Rect::new(
        layout.label.x - 4.0,
        layout.container.y - 2.0,
        (label_w + 8.0).min(layout.container.w),
        4.0,
    );
    canvas.fill_rect(notch, backing);
}

/// 无标签的 M3 填充式输入框，返回输入文本区域。
/// 但不预留浮起标签的位置，输入文本始终在整行里垂直居中。
pub fn text_field(
    canvas: &mut Canvas,
    rect: Rect,
    state: WidgetState,
    tokens: &Tokens,
    shape: &Shape,
    focused: bool,
) -> Rect {
    text_field_layout(
        canvas,
        rect,
        state,
        tokens,
        shape,
        TextFieldVariant::Filled,
        focused,
        false,
    );
    field_inset(rect)
}

/// 输入框的聚焦指示：只把底边点亮成主色，而不是整圈高亮。
pub fn focus_underline(canvas: &mut Canvas, rect: Rect, tokens: &Tokens) {
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }
    let thickness = 2.0_f32.min(rect.h * 0.5);
    let band = Rect::new(rect.x, rect.bottom() - thickness, rect.w, thickness);
    let previous = canvas.clip();
    canvas.set_clip(Some(previous.intersect(band)));
    canvas.fill_rounded_rect(rect, radius_of(rect.w, rect.h), tokens.primary);
    canvas.set_clip(Some(previous));
}

/// 搜索栏（M3 search bar）：胶囊容器、无描边，左侧留给图标的槽位。
/// 面板里的筛选框都是同一档曲率，不会因为谁高谁矮就换个形状。
pub fn search_field(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    focused: bool,
) -> Rect {
    let radii = radius_of(rect.w, rect.h);
    canvas.fill_rounded_rect(rect, radii, tokens.surface_high);
    if focused {
        focus_underline(canvas, rect, tokens);
    }
    content_inset(rect, rect.h * 0.30)
}

/// 字母头像的字号：按头像半径推导，圆越大字越大。
pub fn avatar_initial_size(radius: f32) -> f32 {
    (radius * 1.25).max(1.0)
}

/// 字母头像：没有应用图标时用「色调块 + 首字母」表达一个条目。
pub fn avatar(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    _shape: &Shape,
    seed: usize,
    selected: bool,
) -> Color {
    let (bg, fg) = tokens.avatar_colors(seed, selected);
    canvas.fill_rounded_rect(rect, radius_of(rect.w, rect.h), bg);
    fg
}

/// 键帽：把快捷键提示画成一颗小圆角块，返回文字内容区。
pub fn keycap(
    canvas: &mut Canvas,
    rect: Rect,
    tokens: &Tokens,
    _shape: &Shape,
) -> Rect {
    let radii = radius_of(rect.w, rect.h);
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
pub fn content_inset(rect: Rect, pad: f32) -> Rect {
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

    /// 统计矩形区域内的不透明像素，用来断言「哪一块被画到了」。
    fn painted_region(canvas: &Canvas, rect: Rect) -> usize {
        let w = canvas.width() as i32;
        let mut count = 0;
        for y in rect.y as i32..rect.bottom() as i32 {
            for x in rect.x as i32..rect.right() as i32 {
                let index = ((y * w + x) * 4) as usize;
                if canvas.data()[index + 3] > 0 {
                    count += 1;
                }
            }
        }
        count
    }

    /// 断言圆角矩形的中间竖直段左右边缘都贴住矩形本身。
    ///
    /// 圆角只占上下各 `radius` 行，中间那一段必须是笔直的一条边，
    /// 否则圆角与直线段的接缝会露出来。
    fn assert_straight_side_edges(canvas: &Canvas, rect: Rect, radius: f32) {
        let first = (rect.y + radius) as u32;
        let last = (rect.bottom() - radius) as u32;
        let left = rect.x as u32;
        let right = rect.right() as u32 - 1;
        for y in first..last {
            assert_eq!(
                canvas.pixel(left, y)[3],
                255,
                "第 {y} 行左边应满覆盖，不能有耳朵状缺口"
            );
            assert_eq!(
                canvas.pixel(right, y)[3],
                255,
                "第 {y} 行右边应满覆盖，不能有耳朵状缺口"
            );
        }
    }

    #[test]
    fn shared_surfaces_keep_straight_side_edges() {
        // 搜索框、卡片、对话框是全桌面所有组件共用的三档表面。它们都走
        // `Canvas::fill_rounded_rect`，只要这一条断言成立，状态栏、启动器、
        // 文件管理器、播放器、监视器、锁屏的卡片边线就都是笔直的。
        let tokens = tokens();
        let shape = shape();

        let field = Rect::new(8.0, 8.0, 320.0, 56.0);
        let mut canvas = Canvas::new(336, 72);
        search_field(&mut canvas, field, &tokens, true);
        assert_straight_side_edges(&canvas, field, FIELD_RADIUS);

        let card = Rect::new(8.0, 8.0, 320.0, 220.0);
        let mut canvas = Canvas::new(336, 236);
        super::card(&mut canvas, card, &tokens, &shape, 1, true, 16.0);
        assert_straight_side_edges(&canvas, card, RADIUS);

        let dialog = Rect::new(8.0, 8.0, 320.0, 300.0);
        let mut canvas = Canvas::new(336, 316);
        super::dialog(&mut canvas, dialog, &tokens, &shape);
        assert_straight_side_edges(&canvas, dialog, RADIUS);
    }

    #[test]
    fn icon_button_layer_is_a_rounded_square() {
        // 图标按钮的状态层是圆角方块：四角透明、正中央的上下左右都满覆盖。
        // 画成圆的话，方块的四个角会是空的，而这里要求的是一整条直边——
        // 一排图标与旁边的按钮、标签才不会是「圆的和方的混着来」。
        let tokens = tokens();
        let rect = Rect::new(0.0, 0.0, 32.0, 32.0);
        let mut canvas = Canvas::new(32, 32);
        icon_button(&mut canvas, rect, WidgetState::Hover, &tokens);

        let radius = super::icon_layer_radius(32.0);
        assert!(radius < 16.0, "圆角必须小于半高，否则就成了正圆");
        // 状态层本身带透明度，所以拿「边的中点」当基准：中点必须是满的，
        // 四角必须是空的——这即圆角方块与正圆的分界。
        let edge = canvas.pixel(16, 0)[3];
        assert!(edge > 0, "状态层应当有可见的覆盖");
        for (x, y) in [(16, 31), (0, 16), (31, 16)] {
            assert_eq!(canvas.pixel(x, y)[3], edge, "边的中点应当满覆盖");
        }
        for (x, y) in [(0, 0), (31, 0), (0, 31), (31, 31)] {
            assert!(
                canvas.pixel(x, y)[3] < edge / 4,
                "四角应当透空，画成圆就会整片空掉"
            );
        }
    }

    #[test]
    fn control_radius_never_exceeds_half_height() {
        // 统一圆角只封顶、不收底：矮控件按半高收边，高控件一律取统一圆角。
        assert_eq!(super::control_radius(56.0), RADIUS);
        assert_eq!(super::control_radius(20.0), 10.0);
        assert_eq!(super::control_radius(0.0), 0.0);
        // 图标格的圆角按边长比例收，且不超过统一圆角。
        assert_eq!(super::icon_layer_radius(32.0), 32.0 * 0.32);
        assert_eq!(super::icon_layer_radius(200.0), RADIUS);
    }

    #[test]
    fn disabled_has_no_state_layer() {
        assert!(!WidgetState::Disabled.has_layer());
        assert_eq!(WidgetState::Disabled.interaction(), InteractionState::Rest);
        assert!(WidgetState::Hover.has_layer());
    }

    #[test]
    fn disabled_button_ignores_hover_overlay() {
        let tokens = tokens();
        let shape = shape();
        let rect = Rect::new(4.0, 4.0, 100.0, 36.0);

        let mut idle = Canvas::new(120, 48);
        button_feedback_state(
            &mut idle,
            rect,
            WidgetState::Disabled,
            &tokens,
            &shape,
            ButtonVariant::Neutral,
            Feedback::REST,
        );
        let mut hovered = Canvas::new(120, 48);
        button_feedback_state(
            &mut hovered,
            rect,
            WidgetState::Disabled,
            &tokens,
            &shape,
            ButtonVariant::Neutral,
            Feedback::PRESS,
        );
        assert_eq!(
            hovered.data(),
            idle.data(),
            "禁用按钮不该响应悬停 / 按下，否则看起来像还能点"
        );
    }

    #[test]
    fn neutral_variant_uses_surface_container() {
        let tokens = tokens();
        let (container, content) =
            button_colors(&tokens, ButtonVariant::Neutral);
        assert_eq!(container, tokens.surface_container);
        assert_eq!(content, tokens.on_surface);
    }

    #[test]
    fn button_content_color_fades_when_disabled() {
        let tokens = tokens();
        let enabled = button_content_color(
            &tokens,
            ButtonVariant::Neutral,
            WidgetState::Rest,
        );
        let disabled = button_content_color(
            &tokens,
            ButtonVariant::Neutral,
            WidgetState::Disabled,
        );
        assert!(disabled.a < enabled.a, "禁用态文字应更淡");
        assert!(
            (disabled.a as f32 - 255.0 * 0.38).abs() < 4.0,
            "禁用态文字透明度应贴近 M3 的 38%"
        );
    }

    #[test]
    fn disabled_tint_drops_alpha() {
        let white = Color::WHITE;
        assert_eq!(WidgetState::Rest.tint(white), white);
        assert!(WidgetState::Disabled.tint(white).a < white.a);
    }

    #[test]
    fn switch_track_uses_the_unified_radius() {
        let tokens = tokens();
        let rect = Rect::new(0.0, 0.0, 52.0, 32.0);
        let mut canvas = Canvas::new(52, 32);
        switch(&mut canvas, rect, 1.0, WidgetState::Rest, &tokens);
        // 胶囊轨道半径 16：顶边要到 x≈12 才实心，左端中点贴着轨道边。
        assert_eq!(canvas.pixel(0, 0)[3], 0, "轨道四角仍是圆的");
        assert_eq!(canvas.pixel(1, 16)[3], 255, "左端中点应满覆盖");
        assert!(canvas.pixel(12, 0)[3] > 0, "胶囊顶边中点附近应已实心");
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
    fn slider_fill_stays_square_at_the_handle() {
        let tokens = tokens();
        let rect = Rect::new(0.0, 0.0, 200.0, 40.0);
        let metrics = slider_metrics(rect);
        let track = metrics.track;
        // 0.5 时滑块中心正好落在 100，填充段右端也是整像素。
        let thumb_x =
            track.x + metrics.inset + (track.w - metrics.inset * 2.0) * 0.5;

        let mut canvas = Canvas::new(200, 40);
        slider(&mut canvas, rect, 0.5, WidgetState::Rest, &tokens);

        let row = track.y as usize + 1;
        // 靠滑块那一侧的填充段是整列满覆盖，没有圆角收边。
        assert_eq!(
            alpha_at(&canvas, 200, thumb_x as usize - 1, row),
            255,
            "填充段在滑块一侧应切平"
        );
        // 起点那端仍跟着轨道收圆角，最左一列在顶部行内应完全收进去。
        assert_eq!(alpha_at(&canvas, 200, 0, row), 0, "填充段起点应仍是圆角");
    }

    #[test]
    fn slider_handle_gets_a_one_pixel_outline() {
        let tokens = tokens();
        let rect = Rect::new(0.0, 0.0, 200.0, 40.0);
        let metrics = slider_metrics(rect);
        let track = metrics.track;
        let thumb_x =
            track.x + metrics.inset + (track.w - metrics.inset * 2.0) * 0.5;

        let mut canvas = Canvas::new(200, 40);
        slider(&mut canvas, rect, 0.5, WidgetState::Rest, &tokens);

        // 中段那一行：左右各 1px 缝隙、中间 2px 主色亮芯。
        let handle_x = (thumb_x - metrics.handle_w * 0.5).round() as usize;
        let handle_y = (metrics.handle_h * 0.5).round() as usize;
        let row = track.center_y() as usize;
        let outline = [tokens.surface.r, tokens.surface.g, tokens.surface.b];
        let primary = [tokens.primary.r, tokens.primary.g, tokens.primary.b];

        for x in [handle_x, handle_x + 3] {
            assert_eq!(
                rgb_at(&canvas, 200, x, row),
                outline,
                "竖条两侧应是底板色缝隙"
            );
            assert_eq!(
                alpha_at(&canvas, 200, x, row),
                255,
                "缝隙应满覆盖，不能和轨道混色"
            );
        }
        for x in [handle_x + 1, handle_x + 2] {
            assert_eq!(
                rgb_at(&canvas, 200, x, row),
                primary,
                "竖条中间应是主色亮芯"
            );
            assert_eq!(alpha_at(&canvas, 200, x, row), 255, "亮芯应满覆盖");
        }

        // 最上面那一行整行都是缝隙色：胶囊把缝隙兜到顶端，边框才闭合。
        let top = row - handle_y;
        for x in [handle_x + 1, handle_x + 2] {
            assert_eq!(
                rgb_at(&canvas, 200, x, top),
                outline,
                "竖条顶端应是底板色缝隙"
            );
            assert!(alpha_at(&canvas, 200, x, top) > 0, "顶端缝隙应落笔");
        }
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
    fn segment_track_wraps_every_item_with_one_pad() {
        let items = [
            Rect::new(10.0, 6.0, 40.0, 28.0),
            Rect::new(54.0, 6.0, 40.0, 28.0),
        ];
        let track = segment_track(&items).unwrap();
        assert_eq!(track.x, 10.0 - SEGMENT_PAD);
        assert_eq!(track.y, 6.0 - SEGMENT_PAD);
        assert_eq!(track.right(), 94.0 + SEGMENT_PAD);
        assert_eq!(track.h, 28.0 + SEGMENT_PAD * 2.0);
        assert!(segment_track(&[]).is_none());
    }

    #[test]
    fn segmented_indicator_moves_between_items() {
        let items = [
            Rect::new(0.0, 0.0, 50.0, 28.0),
            Rect::new(50.0, 0.0, 50.0, 28.0),
        ];
        let mut start = Canvas::new(100, 28);
        segmented_indicator(&mut start, &items, 0.0, &tokens());
        let mut middle = Canvas::new(100, 28);
        segmented_indicator(&mut middle, &items, 0.5, &tokens());
        // 中途高亮块压在两项交界处，左右两边都应有像素
        let left = painted_region(&middle, Rect::new(0.0, 0.0, 50.0, 28.0));
        let right = painted_region(&middle, Rect::new(50.0, 0.0, 50.0, 28.0));
        assert!(left > 0 && right > 0, "过渡期间高亮块跨在两段之间");
        assert_eq!(segmented_emphasis(0.5, 0), 0.5);
        assert_eq!(segmented_emphasis(0.0, 1), 0.0);
        assert_eq!(segmented_emphasis(1.0, 1), 1.0);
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

    fn rgb_at(canvas: &Canvas, width: usize, x: usize, y: usize) -> [u8; 3] {
        let offset = (y * width + x) * 4;
        let data = canvas.data();
        [data[offset], data[offset + 1], data[offset + 2]]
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
    fn glass_fills_panel_and_keeps_corners_transparent() {
        let tokens = tokens();
        let mut canvas = Canvas::new(120, 80);
        let rect = Rect::new(4.0, 4.0, 112.0, 72.0);
        glass(&mut canvas, rect, shape().large, tokens.surface_container);
        assert_eq!(canvas.pixel(60, 40)[3], 255, "底板必须完全不透明");
        assert_eq!(canvas.pixel(0, 0)[3], 0, "圆角外应保持透明");
        assert_eq!(
            canvas.pixel(60, 4),
            canvas.pixel(60, 40),
            "M3 表面是纯色，不叠渐变与描边"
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

    #[test]
    fn floating_label_sits_above_the_input_line() {
        let tokens = tokens();
        let shape = shape();
        let mut canvas = Canvas::new(200, 80);
        let rect = Rect::new(8.0, 8.0, 160.0, 52.0);
        let layout = text_field_layout(
            &mut canvas,
            rect,
            WidgetState::Rest,
            &tokens,
            &shape,
            TextFieldVariant::Filled,
            true,
            true,
        );
        assert!(layout.floating);
        assert_eq!(layout.label.y, rect.y + 8.0, "浮起标签距顶边 8dp");
        assert_eq!(layout.label.h, 16.0);
        assert_eq!(layout.label.x, rect.x + 16.0, "左右内边距 16dp");
        assert_eq!(layout.content.y, layout.label.bottom());
        assert_eq!(layout.content.bottom(), rect.bottom());
        assert_eq!(layout.content.x, layout.label.x);
        assert_eq!(layout.content.w, layout.label.w);
    }

    #[test]
    fn resting_label_shares_the_centered_line() {
        let tokens = tokens();
        let shape = shape();
        let mut canvas = Canvas::new(200, 80);
        let rect = Rect::new(8.0, 8.0, 160.0, 52.0);
        let layout = text_field_layout(
            &mut canvas,
            rect,
            WidgetState::Rest,
            &tokens,
            &shape,
            TextFieldVariant::Filled,
            false,
            false,
        );
        assert!(!layout.floating);
        assert_eq!(layout.label, layout.content, "静止时标签就是占位");
        assert_eq!(layout.content.y, rect.y);
        assert_eq!(layout.content.h, rect.h);
    }

    #[test]
    fn focused_filled_field_lights_only_its_bottom_edge() {
        let tokens = tokens();
        let shape = shape();
        let mut canvas = Canvas::new(200, 80);
        let rect = Rect::new(8.0, 8.0, 160.0, 52.0);
        text_field_layout(
            &mut canvas,
            rect,
            WidgetState::Rest,
            &tokens,
            &shape,
            TextFieldVariant::Filled,
            true,
            true,
        );
        let x = rect.center_x() as u32;
        let primary = tokens.primary;
        let bottom = rect.bottom() as u32;
        for y in [bottom - 2, bottom - 1] {
            let px = canvas.pixel(x, y);
            assert_eq!(
                [px[0], px[1], px[2]],
                [primary.r, primary.g, primary.b],
                "聚焦时底边点亮成主色"
            );
        }
        let above = canvas.pixel(x, bottom - 3);
        let container = tokens.surface_highest;
        assert_eq!(
            [above[0], above[1], above[2]],
            [container.r, container.g, container.b],
            "底边以内仍是容器色，焦点不整圈高亮"
        );
        let top = canvas.pixel(x, rect.y as u32 + 1);
        assert_eq!(
            [top[0], top[1], top[2]],
            [container.r, container.g, container.b],
            "顶边保持容器色，不再整圈描主色"
        );
    }

    #[test]
    fn idle_filled_field_has_no_stroke() {
        let tokens = tokens();
        let shape = shape();
        let mut canvas = Canvas::new(200, 80);
        let rect = Rect::new(8.0, 8.0, 160.0, 52.0);
        text_field_layout(
            &mut canvas,
            rect,
            WidgetState::Rest,
            &tokens,
            &shape,
            TextFieldVariant::Filled,
            false,
            true,
        );
        let x = rect.center_x() as u32;
        let bottom = rect.bottom() as u32;
        let container = tokens.surface_highest;
        let px = canvas.pixel(x, bottom - 1);
        assert_eq!(
            [px[0], px[1], px[2]],
            [container.r, container.g, container.b],
            "静止的填充式不描边，靠色调差浮起"
        );
    }

    #[test]
    fn filled_field_corner_is_rounded_to_the_unified_radius() {
        let tokens = tokens();
        let shape = shape();
        let mut canvas = Canvas::new(200, 80);
        let rect = Rect::new(8.0, 8.0, 160.0, 52.0);
        text_field_layout(
            &mut canvas,
            rect,
            WidgetState::Rest,
            &tokens,
            &shape,
            TextFieldVariant::Filled,
            false,
            true,
        );
        let corner = canvas.pixel(rect.x as u32 + 6, rect.y as u32 + 1);
        assert_eq!(corner[3], 0, "四角都按统一圆角收圆，不再有直角边");
        let body = canvas.pixel(rect.center_x() as u32, rect.y as u32 + 1);
        assert_eq!(body[3], 255, "顶边中段仍是实心容器");
    }

    #[test]
    fn outlined_field_has_no_fill_and_notch_cuts_the_border() {
        let tokens = tokens();
        let shape = shape();
        let mut canvas = Canvas::new(200, 80);
        let rect = Rect::new(8.0, 8.0, 160.0, 52.0);
        let layout = text_field_layout(
            &mut canvas,
            rect,
            WidgetState::Rest,
            &tokens,
            &shape,
            TextFieldVariant::Outlined,
            false,
            true,
        );
        let center =
            canvas.pixel(rect.center_x() as u32, rect.center_y() as u32);
        assert_eq!(center[3], 0, "描边式不填底色");
        assert_eq!(
            layout.label.y,
            rect.y - 8.0,
            "描边式标签压在顶边上，一半在容器外"
        );
        assert_eq!(
            layout.content,
            rect.inset(Insets {
                left: 16.0,
                top: 0.0,
                right: 16.0,
                bottom: 0.0,
            })
        );
        let backing = tokens.surface;
        text_field_notch(&mut canvas, &layout, 40.0, backing);
        let notch = canvas.pixel(layout.label.x as u32 + 20, rect.y as u32);
        assert_eq!(
            [notch[0], notch[1], notch[2]],
            [backing.r, backing.g, backing.b],
            "缺口里要露出字段背后的底色"
        );
    }

    #[test]
    fn label_less_field_centers_text_on_the_whole_row() {
        let tokens = tokens();
        let shape = shape();
        let mut canvas = Canvas::new(200, 80);
        let rect = Rect::new(8.0, 8.0, 160.0, 48.0);
        let content = text_field(
            &mut canvas,
            rect,
            WidgetState::Rest,
            &tokens,
            &shape,
            true,
        );
        assert_eq!(content.y, rect.y, "无标签时不预留标签位");
        assert_eq!(content.h, rect.h);
        assert_eq!(content.x, rect.x + 16.0);
        assert_eq!(content.w, rect.w - 32.0);
    }
}
