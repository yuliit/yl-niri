//! Material 3 设计令牌。
//!
//! 把 `generated/` 里的十六进制色转成 [`Color`]，并补上 M3 里「组件需要但
//! 色板不直接提供」的东西：层级叠加（elevation overlay）、状态层（state
//! layer）、分隔线与高光。

use crate::paint::Color;
use yl_core::generated::{BarColors, NotifyColors, TermColors};
use yl_core::palette::Palette;

/// 叠在整窗玻璃之上的「薄板」不透明度：页头、标签轨道、播放条、侧栏都用它。
///
/// 这些薄板本身压在 0.50 的整窗玻璃上。若直接沿用表面层的透明度，
/// 两层叠完会接近实心，玻璃感只剩一圈边框；压到 0.34 后叠完约 0.67，
/// 比整窗略实一档，既能分层，又仍透出背后的桌面。
pub const PLATE_ALPHA: f64 = 0.34;

/// 整窗玻璃底的不透明度。桌面壁纸要一眼看得见，同时还要压住背后的文字与
/// 窗口边缘，保证正文读得清；0.50 是这两件事的平衡点。
///
/// 播放器、文件管理器、笔记、看图、设置这些「整个窗口就是一块玻璃」的
/// 组件共用这一个值，避免各窗口透光度不同、并排看时像两套设计。
pub const WINDOW_ALPHA: f64 = 0.50;

/// 整窗颗粒强度。窗口面积大，颗粒要比浮层更淡，否则远看是一层灰。
pub const WINDOW_GRAIN: f32 = 0.045;

/// 压在整窗玻璃上的内层控件（输入框、键帽、瓦片、胶囊）的不透明度。
///
/// 整窗本身已经是半透明玻璃，内层再完全不透明就成了贴在玻璃上的实心
/// 色块。留一点透明度，内层控件才会和整窗共用同一层雾面。
pub const CHIP_ALPHA: f64 = 0.62;

/// 一套完整的语义色。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub surface: Color,
    pub surface_low: Color,
    pub surface_container: Color,
    pub surface_high: Color,
    pub surface_highest: Color,
    pub on_surface: Color,
    pub on_surface_variant: Color,
    pub primary: Color,
    pub on_primary: Color,
    pub primary_container: Color,
    pub on_primary_container: Color,
    pub secondary: Color,
    pub on_secondary: Color,
    pub tertiary: Color,
    pub on_tertiary: Color,
    pub outline: Color,
    pub outline_variant: Color,
    pub error: Color,
    pub on_error: Color,
    pub glass_highlight: Color,
}

impl Tokens {
    /// 由状态栏派生配置构造。`bar_alpha` / `chip_alpha` 决定玻璃底色透明度。
    pub fn from_bar(
        colors: &BarColors,
        bar_alpha: f64,
        chip_alpha: f64,
    ) -> Self {
        let surface = Color::hex(&colors.surface).with_alpha(bar_alpha);
        let container =
            Color::hex(&colors.surface_container).with_alpha(chip_alpha);
        Self {
            surface,
            surface_low: Color::hex(&colors.surface_low).with_alpha(bar_alpha),
            surface_container: container,
            surface_high: Color::hex(&colors.surface_high)
                .with_alpha(chip_alpha),
            surface_highest: Color::hex(&colors.surface_highest)
                .with_alpha(chip_alpha),
            on_surface: Color::hex(&colors.on_surface),
            on_surface_variant: Color::hex(&colors.on_surface_variant),
            primary: Color::hex(&colors.primary),
            on_primary: Color::hex(&colors.on_primary),
            primary_container: Color::hex(&colors.primary_container),
            on_primary_container: Color::hex(&colors.on_primary_container),
            secondary: Color::hex(&colors.secondary),
            on_secondary: Color::hex(&colors.on_secondary),
            tertiary: Color::hex(&colors.tertiary),
            on_tertiary: Color::hex(&colors.on_tertiary),
            outline: Color::hex(&colors.outline),
            outline_variant: Color::hex(&colors.outline_variant),
            error: Color::hex(&colors.error),
            on_error: Color::hex(&colors.on_error),
            glass_highlight: Color::hex(&colors.glass_highlight),
        }
    }

    /// 由通知派生配置构造。
    pub fn from_notify(colors: &NotifyColors, alpha: f64) -> Self {
        let surface = Color::hex(&colors.surface).with_alpha(alpha);
        let container = Color::hex(&colors.surface_container).with_alpha(alpha);
        Self {
            surface,
            surface_low: surface,
            surface_container: container,
            surface_high: container,
            surface_highest: container,
            on_surface: Color::hex(&colors.on_surface),
            on_surface_variant: Color::hex(&colors.on_surface_variant),
            primary: Color::hex(&colors.primary),
            on_primary: Color::hex(&colors.on_primary),
            primary_container: Color::hex(&colors.primary),
            on_primary_container: Color::hex(&colors.on_primary),
            secondary: Color::hex(&colors.primary),
            on_secondary: Color::hex(&colors.on_primary),
            tertiary: Color::hex(&colors.primary),
            on_tertiary: Color::hex(&colors.on_primary),
            outline: Color::hex(&colors.outline),
            outline_variant: Color::hex(&colors.outline),
            error: Color::hex(&colors.error),
            on_error: Color::hex(&colors.on_error),
            glass_highlight: Color::hex(&colors.glass_highlight),
        }
    }

    /// 由终端派生配置构造。
    ///
    /// 终端只有一套前景 / 背景 + 16 个 ANSI 色位，没有完整的 M3 语义色；
    /// 这里把「能映射的」映射过去（表面、前景、主色、错误色），剩下的按
    /// 终端配色推导，保证滚动条、提示条这类 UI 部件与终端本身同调。
    pub fn from_term(colors: &TermColors, alpha: f64) -> Self {
        let background = Color::hex(&colors.background).with_alpha(alpha);
        let foreground = Color::hex(&colors.foreground);
        let primary = Color::hex(&colors.cursor);
        let on_primary = Color::hex(&colors.cursor_text);
        let container = Color::hex(&colors.selection_background);
        let on_container = Color::hex(&colors.selection_foreground);
        let error = Color::from_rgb(colors.ansi(1));
        Self {
            surface: background,
            surface_low: background,
            surface_container: container,
            surface_high: background,
            surface_highest: background,
            on_surface: foreground,
            on_surface_variant: foreground.with_alpha(0.72),
            primary,
            on_primary,
            primary_container: container,
            on_primary_container: on_container,
            secondary: primary,
            on_secondary: on_primary,
            tertiary: primary,
            on_tertiary: on_primary,
            outline: foreground.with_alpha(0.38),
            outline_variant: foreground.with_alpha(0.20),
            error,
            on_error: Color::hex(&colors.background),
            glass_highlight: foreground.with_alpha(0.06),
        }
    }

    /// 由内存色板构造（用于预览、自检与没有派生文件的兜底场景）。
    pub fn from_palette(palette: &Palette) -> Self {
        let color = |rgb: yl_core::Rgb| Color::from_rgb(rgb);
        Self {
            surface: color(palette.surface),
            surface_low: color(palette.surface_container_low),
            surface_container: color(palette.surface_container),
            surface_high: color(palette.surface_container_high),
            surface_highest: color(palette.surface_container_highest),
            on_surface: color(palette.on_surface),
            on_surface_variant: color(palette.on_surface_variant),
            primary: color(palette.primary),
            on_primary: color(palette.on_primary),
            primary_container: color(palette.primary_container),
            on_primary_container: color(palette.on_primary_container),
            secondary: color(palette.secondary),
            on_secondary: color(palette.on_secondary),
            tertiary: color(palette.tertiary),
            on_tertiary: color(palette.on_tertiary),
            outline: color(palette.outline),
            outline_variant: color(palette.outline_variant),
            error: color(palette.error),
            on_error: color(palette.on_error),
            glass_highlight: color(palette.glass_highlight),
        }
    }

    /// 把表面层整体改成半透明，供「整窗磨砂玻璃」的组件使用。
    ///
    /// 只改五个表面层：文字、图标、强调色保持不透明。否则半透明底上再叠
    /// 半透明文字，对比度会随桌面内容一起抖动，读起来发虚。
    /// 容器层与底层取同一透明度，是为了让叠在上面的卡片不会变成一块实心色。
    pub fn frosted(mut self, alpha: f64) -> Self {
        let alpha = alpha.clamp(0.0, 1.0);
        self.surface = self.surface.with_alpha(alpha);
        self.surface_low = self.surface_low.with_alpha(alpha);
        self.surface_container = self.surface_container.with_alpha(alpha);
        self.surface_high = self.surface_high.with_alpha(alpha);
        self.surface_highest = self.surface_highest.with_alpha(alpha);
        self
    }

    /// M3 层级叠加：越高的层用主色淡淡地罩一层。
    pub fn elevated(&self, base: Color, level: u8) -> Color {
        let opacity = match level {
            0 => return base,
            1 => 0.05,
            2 => 0.08,
            3 => 0.11,
            4 => 0.12,
            _ => 0.14,
        };
        let overlay = self.primary.with_alpha(opacity);
        // 简单地把 overlay 混进 base，保持 base 的 alpha。

        base.lerp(
            Color::rgba(overlay.r, overlay.g, overlay.b, base.a),
            overlay.a as f32 / 255.0,
        )
    }

    /// M3 状态层：hover / press 时叠在组件底色上。
    ///
    /// 返回的是「已经混进底色的实色」，只适合本来就不透明的容器——它会连同
    /// 底色一起再画一遍。没有自己底色可混的控件请用 [`Self::state_overlay`]。
    pub fn state_layer(&self, base: Color, state: InteractionState) -> Color {
        let Some(opacity) = layer_opacity(state) else {
            return base;
        };
        let tint = self.on_surface.with_alpha(opacity);
        base.lerp(Color::rgba(tint.r, tint.g, tint.b, base.a), opacity as f32)
    }

    /// 半透明状态层：只给一层淡色，直接叠到已有像素上。
    ///
    /// 图标按钮、列表行这类「没有自己底色」的控件只能用这个。若用
    /// [`Self::state_layer`] 预混表面色，在半透明表面上会画出一块近乎不透明
    /// 的色块，把毛玻璃背景整个盖住。
    pub fn state_overlay(&self, state: InteractionState) -> Color {
        match layer_opacity(state) {
            Some(opacity) => self.on_surface.with_alpha(opacity),
            None => Color::TRANSPARENT,
        }
    }

    /// 按悬停 / 按下进度混合出一层状态覆盖色。
    ///
    /// 悬停走满时是 `Hover` 的浓度，再叠满按下时补到 `Press` 的浓度，
    /// 因此中间进度也是连续变化的，不会出现「悬停 8% 忽然跳到 12%」的台阶。
    pub fn feedback_overlay(&self, hover: f32, press: f32) -> Color {
        self.feedback_layer(self.on_surface, hover, press)
    }

    /// 以指定颜色为基的反馈覆盖色。
    ///
    /// 主色实心控件（磁贴、填充按钮）需要白色系的状态层，否则覆盖层会把
    /// 主色压暗成脏色；其余控件用默认的表面色即可。
    pub fn feedback_layer(&self, base: Color, hover: f32, press: f32) -> Color {
        let hover = hover.clamp(0.0, 1.0) as f64;
        let press = press.clamp(0.0, 1.0) as f64;
        let layer = layer_opacity(InteractionState::Hover).unwrap_or(0.0);
        let extra = (layer_opacity(InteractionState::Press).unwrap_or(0.0)
            - layer)
            .max(0.0);
        base.with_alpha(layer * hover + extra * press)
    }

    /// 字母头像的「底色 + 前景色」。
    ///
    /// 没有应用图标时用首字母代替，但不能给每个条目随机上色——那会让列表
    /// 变成一墙杂色。这里只取主色 / 次色 / 第三色三档，各自按固定比例混进
    /// 表面色，得到三个同明度的淡色块，视觉上仍然是一套色系。
    ///
    /// 选中态的条目改用主色实心，与列表选中态保持同一套语义。
    pub fn avatar_colors(&self, seed: usize, selected: bool) -> (Color, Color) {
        if selected {
            return (self.primary, self.on_primary);
        }
        let tint = match seed % 3 {
            0 => self.primary,
            1 => self.secondary,
            _ => self.tertiary,
        };
        let base = self.surface_highest;
        let mix = tint.with_alpha(base.a as f64 / 255.0);
        (base.lerp(mix, 0.28), self.on_surface)
    }

    /// 分隔线。
    pub fn divider(&self) -> Color {
        self.outline_variant.with_alpha(0.6)
    }
}

/// 交互状态，用于状态层。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractionState {
    Rest,
    Hover,
    Focus,
    Press,
    Drag,
}

/// 各交互态的状态层不透明度。`Rest` 不叠层，返回 `None`。
fn layer_opacity(state: InteractionState) -> Option<f64> {
    match state {
        InteractionState::Rest => None,
        InteractionState::Hover => Some(0.08),
        InteractionState::Focus => Some(0.12),
        InteractionState::Press => Some(0.12),
        InteractionState::Drag => Some(0.16),
    }
}

/// 形状令牌，对应 M3 的 corner 规范。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub extra_small: f32,
    pub small: f32,
    pub medium: f32,
    pub large: f32,
    pub extra_large: f32,
    pub full: f32,
}

impl Shape {
    /// 由状态栏的 `island_radius` / `chip_radius` 派生。
    pub fn from_bar(island_radius: u32, chip_radius: u32) -> Self {
        let island = island_radius as f32;
        let chip = chip_radius as f32;
        Self {
            extra_small: (chip * 0.5).max(2.0),
            small: chip.max(4.0),
            medium: chip.max(6.0),
            large: island.max(8.0),
            extra_large: island.max(12.0),
            full: f32::MAX,
        }
    }

    /// 胶囊半径（取高度一半）。
    pub fn pill(&self, height: f32) -> f32 {
        height * 0.5
    }
}

/// 字号阶梯，以状态栏字号为基准推导。
///
/// 新增字段在末尾，`from_base` 是唯一构造入口，外部组件只读不建，因此扩展
/// 不会破坏现有调用方。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeScale {
    pub label_small: f32,
    pub label: f32,
    pub body: f32,
    pub title: f32,
    pub headline: f32,
    /// 窗口级大标题（设置页、播放器标题栏）。
    pub display: f32,
    /// 标题下方的副标题。
    pub subtitle: f32,
    /// 注释级最小字号。
    pub caption: f32,
}

impl TypeScale {
    pub fn from_base(base: u32) -> Self {
        let base = base as f32;
        Self {
            label_small: (base * 0.82).round().max(8.0),
            label: base,
            body: base,
            title: (base * 1.15).round(),
            headline: (base * 1.35).round(),
            display: (base * 1.7).round(),
            subtitle: (base * 0.92).round().max(9.0),
            caption: (base * 0.75).round().max(8.0),
        }
    }

    /// 单行文本的建议行高：正文 1.45 倍，标题 1.2 倍。
    pub fn line_height(&self, size: f32, heading: bool) -> f32 {
        size * if heading { 1.2 } else { 1.45 }
    }
}

/// 间距刻度：4 的倍数，所有内边距与间隔都应取自这里。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing {
    pub xxs: f32,
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
    pub xxl: f32,
}

impl Spacing {
    /// 标准 4 点刻度。
    pub const fn standard() -> Self {
        Self {
            xxs: 4.0,
            xs: 8.0,
            sm: 12.0,
            md: 16.0,
            lg: 24.0,
            xl: 32.0,
            xxl: 48.0,
        }
    }

    /// 以某个基准步长推导整套刻度（基准最小 2）。
    pub fn from_step(step: f32) -> Self {
        let s = step.max(2.0);
        Self {
            xxs: s,
            xs: s * 2.0,
            sm: s * 3.0,
            md: s * 4.0,
            lg: s * 6.0,
            xl: s * 8.0,
            xxl: s * 12.0,
        }
    }

    /// 浮层内容留白：一档 `md`。
    ///
    /// 之前各组件分别写 12 / 14 / 16 / 18，同一个界面里留白宽窄不一，
    /// 视觉上像拼起来的。统一取 `md` 之后，浮层边缘到内容永远是一档。
    pub const fn pad(self) -> f32 {
        self.md
    }

    /// 控件之间的间隔：一档 `sm`。
    pub const fn gap(self) -> f32 {
        self.sm
    }

    /// 卡片内边距：与浮层留白同档，卡片因此比列表行松一些。
    pub const fn card_pad(self) -> f32 {
        self.md
    }

    /// 卡片内行与行之间的细缝：一档 `xxs`。
    pub const fn line_gap(self) -> f32 {
        self.xxs
    }

    /// 工具栏 / 页头高度：`xxl + xs`。
    ///
    /// 之前文件管理器用 56、编辑器与看图用 48，同一种「顶栏」在两个组件里
    /// 高度不同，切窗口时会明显跳一下。统一到一档之后高度只随间距刻度变。
    pub const fn toolbar(self) -> f32 {
        self.xxl + self.xs
    }
}

/// 单层投影参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    /// 模糊半径（向外扩散的像素）。
    pub blur: f32,
    /// 向下偏移。
    pub offset_y: f32,
    /// 阴影最大不透明度。
    pub alpha: f64,
}

/// 层级令牌：把 M3 elevation 映射成可绘制的投影参数。
///
/// M3 本身用「色调叠加」表达层级，但那在深色主题上几乎看不出层次。
/// 这里保留 `Tokens::elevated` 的色调叠加，同时补一层真实投影，让浮层与
/// 背景能拉开距离。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Elevation {
    pub level0: Shadow,
    pub level1: Shadow,
    pub level2: Shadow,
    pub level3: Shadow,
    pub level4: Shadow,
    pub level5: Shadow,
}

impl Elevation {
    /// 标准投影刻度。
    pub const fn standard() -> Self {
        Self {
            level0: Shadow {
                blur: 0.0,
                offset_y: 0.0,
                alpha: 0.0,
            },
            level1: Shadow {
                blur: 4.0,
                offset_y: 2.0,
                alpha: 0.28,
            },
            level2: Shadow {
                blur: 8.0,
                offset_y: 3.0,
                alpha: 0.30,
            },
            level3: Shadow {
                blur: 16.0,
                offset_y: 6.0,
                alpha: 0.32,
            },
            level4: Shadow {
                blur: 24.0,
                offset_y: 8.0,
                alpha: 0.34,
            },
            level5: Shadow {
                blur: 32.0,
                offset_y: 12.0,
                alpha: 0.36,
            },
        }
    }

    /// 按层级取投影；越界按最近档。
    pub fn level(&self, level: u8) -> Shadow {
        match level {
            0 => self.level0,
            1 => self.level1,
            2 => self.level2,
            3 => self.level3,
            4 => self.level4,
            _ => self.level5,
        }
    }
}

impl Tokens {
    /// 某一层级的投影颜色：深色主题用纯黑，浅色主题用深灰。
    pub fn shadow_color(&self, shadow: Shadow) -> Color {
        let dark = self.surface_luminance() < 0.5;
        let base = if dark {
            Color::BLACK
        } else {
            Color::rgb(40, 40, 48)
        };
        base.with_alpha(shadow.alpha)
    }

    /// 粗略判断当前主题明暗：用表面色的加权亮度。
    pub fn surface_luminance(&self) -> f32 {
        let c = self.surface;
        0.299 * c.r as f32 / 255.0
            + 0.587 * c.g as f32 / 255.0
            + 0.114 * c.b as f32 / 255.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_core::palette::{generate, PaletteInput, DEFAULT_SEEDS};

    fn palette() -> Palette {
        generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        })
    }

    #[test]
    fn elevation_brightens_dark_surfaces() {
        let tokens = Tokens::from_palette(&palette());
        let base = tokens.surface;
        let raised = tokens.elevated(base, 3);
        let luma = |c: Color| c.r as u32 + c.g as u32 + c.b as u32;
        assert!(luma(raised) >= luma(base), "层级叠加应让表面变亮");
        assert_eq!(tokens.elevated(base, 0), base);
    }

    #[test]
    fn state_layer_keeps_alpha_of_base() {
        let tokens = Tokens::from_palette(&palette());
        let base = tokens.surface_container;
        let hover = tokens.state_layer(base, InteractionState::Hover);
        assert_eq!(hover.a, base.a);
        assert_eq!(tokens.state_layer(base, InteractionState::Rest), base);
    }

    #[test]
    fn state_overlay_is_translucent_and_rest_is_empty() {
        let tokens = Tokens::from_palette(&palette());
        let hover = tokens.state_overlay(InteractionState::Hover);
        assert_eq!(hover.r, tokens.on_surface.r);
        // 只叠一层淡色：必须远低于不透明，否则会盖住毛玻璃背景
        assert!(hover.a > 0 && hover.a < 40, "状态层应当很淡");
        assert_eq!(
            tokens.state_overlay(InteractionState::Rest),
            Color::TRANSPARENT
        );
    }

    #[test]
    fn type_scale_is_ordered() {
        let scale = TypeScale::from_base(12);
        assert!(scale.label_small < scale.label);
        assert!(scale.title > scale.body);
        assert!(scale.headline >= scale.title);
    }

    #[test]
    fn shape_derives_from_bar_config() {
        let shape = Shape::from_bar(24, 14);
        assert_eq!(shape.large, 24.0);
        assert_eq!(shape.small, 14.0);
        assert_eq!(shape.pill(40.0), 20.0);
    }
}
