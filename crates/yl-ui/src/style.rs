//! Material 3 设计令牌。
//!
//! 把 `generated/` 里的十六进制色转成 [`Color`]，并补上 M3 里「组件需要但
//! 色板不直接提供」的东西：层级叠加（elevation overlay）、状态层（state
//! layer）与高亮色。

use crate::material::Material;
use crate::paint::Color;
use yl_core::config::{Config, MotionDurations};
use yl_core::generated::{BarColors, NotifyColors, TermColors};
use yl_core::palette::Palette;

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
    /// 主色的「填充版」：RGB 与 [`Self::primary`] 相同，只有 alpha 跟随
    /// 全局透明体系。文字、图标、描边继续用 `primary`（保持原样），
    /// 铺整块底色的地方改用它，主色实心块才不会在透明界面上成为唯一
    /// 透不出壁纸的元素。
    pub primary_fill: Color,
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
    /// 整窗底色的不透明度：`0` 全透（只剩内容）、`1` 不透明。
    pub window_alpha: f64,
    /// 整窗底色的实际颜色：表面色染色后带上 [`Self::window_alpha`]。
    pub window: Color,
}

impl Tokens {
    /// 由状态栏派生配置构造。
    ///
    /// 整窗底色默认不透明；要让窗口透出壁纸，构造完再调一次
    /// [`Self::with_material`]。
    pub fn from_bar(colors: &BarColors) -> Self {
        let surface = Color::hex(&colors.surface);
        let container = Color::hex(&colors.surface_container);
        Self {
            surface,
            surface_low: Color::hex(&colors.surface_low),
            surface_container: container,
            surface_high: Color::hex(&colors.surface_high),
            surface_highest: Color::hex(&colors.surface_highest),
            on_surface: Color::hex(&colors.on_surface),
            on_surface_variant: Color::hex(&colors.on_surface_variant),
            primary: Color::hex(&colors.primary),
            primary_fill: Color::hex(&colors.primary),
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
            window_alpha: 1.0,
            window: surface,
        }
    }

    /// 由通知派生配置构造。
    pub fn from_notify(colors: &NotifyColors) -> Self {
        let surface = Color::hex(&colors.surface);
        let container = Color::hex(&colors.surface_container);
        Self {
            surface,
            surface_low: surface,
            surface_container: container,
            surface_high: container,
            surface_highest: container,
            on_surface: Color::hex(&colors.on_surface),
            on_surface_variant: Color::hex(&colors.on_surface_variant),
            primary: Color::hex(&colors.primary),
            primary_fill: Color::hex(&colors.primary),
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
            window_alpha: 1.0,
            window: surface,
        }
    }

    /// 由终端派生配置构造。
    ///
    /// 终端只有一套前景 / 背景 + 16 个 ANSI 色位，没有完整的 M3 语义色；
    /// 这里把「能映射的」映射过去（表面、前景、主色、错误色），剩下的按
    /// 终端配色推导，保证滚动条、提示条这类 UI 部件与终端本身同调。
    pub fn from_term(colors: &TermColors) -> Self {
        let background = Color::hex(&colors.background);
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
            primary_fill: primary,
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
            window_alpha: 1.0,
            window: background,
        }
    }

    /// 由内存色板构造（用于预览、自检与没有派生文件的兜底场景）。
    pub fn from_palette(palette: &Palette) -> Self {
        let color = |rgb: yl_core::Rgb| Color::from_rgb(rgb);
        let surface = color(palette.surface);
        Self {
            surface,
            surface_low: color(palette.surface_container_low),
            surface_container: color(palette.surface_container),
            surface_high: color(palette.surface_container_high),
            surface_highest: color(palette.surface_container_highest),
            on_surface: color(palette.on_surface),
            on_surface_variant: color(palette.on_surface_variant),
            primary: color(palette.primary),
            primary_fill: color(palette.primary),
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
            window_alpha: 1.0,
            window: surface,
        }
    }

    /// 套用材质：整窗底色变成「染色 + 配置里的透明度」，表面色阶也跟着透。
    ///
    /// 所有整窗组件构造完 [`Tokens`] 都调一次。除了 `window` 本身，整条
    /// `surface_*` 色阶也按同一透明度分档收光：越靠前的层越厚，于是页头、
    /// 侧栏、卡片在透明窗口上仍有清晰的层次，而不是整片糊成一块。
    pub fn with_material(self, material: &Material) -> Self {
        let alpha = material.alpha();
        let window = material.window(&self);
        self.with_alpha_family(alpha, window)
    }

    /// 由配置一次生成整套令牌：色板展开 → 材质投影。
    ///
    /// 组件初始化与配置重载都要这一份，顺序固定在库里，省得十来处各写一遍、
    /// 将来调整链路时漏改其中几处。
    pub fn from_config(config: &Config) -> Self {
        let palette = crate::config::palette_from(config);
        Self::from_palette(&palette)
            .with_material(&Material::from_config(config))
    }

    /// 单独给整窗底色一个不透明度：终端有自己的旋钮，不走材质。
    pub fn with_window_alpha(self, alpha: f64) -> Self {
        let alpha = alpha.clamp(0.0, 1.0);
        let window = self.window.with_alpha(alpha);
        self.with_alpha_family(alpha, window)
    }

    /// 把整条表面色阶还原成不透明。
    ///
    /// 透明底色画出来的像素是「色阶 × 窗口」的混合结果，无法再和令牌
    /// 逐字节比色；需要精确比色的预览与测试先用它回到实心一版。
    pub fn opaque(self) -> Self {
        let solid = |color: Color| color.with_alpha(1.0);
        Self {
            surface: solid(self.surface),
            surface_low: solid(self.surface_low),
            surface_container: solid(self.surface_container),
            surface_high: solid(self.surface_high),
            surface_highest: solid(self.surface_highest),
            primary_fill: solid(self.primary_fill),
            primary_container: solid(self.primary_container),
            window_alpha: 1.0,
            window: solid(self.window),
            ..self
        }
    }

    /// 表面色阶每层比下面那层多补多少「合成不透明度」。
    ///
    /// 数字是**叠完以后这一层看起来**的不透明度，不是这一层要画的 alpha。
    /// 窗口、薄板、卡片是一层压一层画在同一片像素上的：如果每层都直接按
    /// 配置值画，三层叠完就是 `1-(1-a)³`，`a=0.4` 也会到 0.78，看起来
    /// 就跟不透明一样。按合成目标反推每层的 alpha，最深的一层也只到
    /// `a + 0.60*(1-a)`，透明旋钮说什么就还是什么。
    const SURFACE_LIFTS: [f64; 4] = [0.15, 0.30, 0.45, 0.60];

    /// 把同一个透明度铺到整条表面色阶上：越靠前的层越厚。
    fn with_alpha_family(self, alpha: f64, window: Color) -> Self {
        // 这一层压在窗口之上时「看起来」的不透明度。
        let target = |step: f64| alpha + (1.0 - alpha) * step;
        // 反推真正要画的 alpha：压在一个已经到 `from` 的合成层上，叠完
        // 正好到 `to`。`from` 已经不透明时直接给满，避免 0/0。
        let layer = |from: f64, to: f64| {
            if 1.0 - from <= 0.0 {
                1.0
            } else {
                (to - from) / (1.0 - from)
            }
        };
        let lifts = Self::SURFACE_LIFTS;
        let t0 = target(0.0);
        let t1 = target(lifts[0]);
        let t2 = target(lifts[1]);
        let t3 = target(lifts[2]);
        let t4 = target(lifts[3]);
        Self {
            surface: self.surface.with_alpha(alpha),
            surface_low: self.surface_low.with_alpha(layer(t0, t1)),
            surface_container: self.surface_container.with_alpha(layer(t1, t2)),
            surface_high: self.surface_high.with_alpha(layer(t2, t3)),
            surface_highest: self.surface_highest.with_alpha(layer(t3, t4)),
            // 选中态胶囊、色调按钮这类主色容器是压在卡片上的填充，跟卡片
            // 同一档厚度，否则它会是整块界面里唯一一个不透明的色块。
            primary_container: self.primary_container.with_alpha(layer(t2, t3)),
            // 主色填充（工作区胶囊、启用磁贴、开关轨道、进度填充）与卡片
            // 同档厚度：它是压在卡片上的一块颜色，不该比卡片还实。
            primary_fill: self.primary_fill.with_alpha(layer(t2, t3)),
            window_alpha: f64::from(window.a) / 255.0,
            window,
            ..self
        }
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
    /// [`Self::state_layer`] 预混表面色，会在已有底色上画出一块近乎不透明
    /// 的色块，把下层内容整个盖住。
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
            return (self.primary_fill, self.on_primary);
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

/// 各交互态的状态层不透明度，取 M3 规范值。`Rest` 不叠层，返回 `None`。
fn layer_opacity(state: InteractionState) -> Option<f64> {
    match state {
        InteractionState::Rest => None,
        InteractionState::Hover => Some(0.08),
        InteractionState::Focus => Some(0.10),
        InteractionState::Press => Some(0.10),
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
    ///
    /// 两个配置值只锚定「小圆角」与「大圆角」两档，其余三档按 M3 规范的
    /// 递增关系推出来：默认 8 / 16 正好得到 4 / 8 / 12 / 16 / 28 这一组
    /// 标准值，用户调大调小时整套圆角一起按比例走。
    pub fn from_bar(island_radius: u32, chip_radius: u32) -> Self {
        let island = island_radius as f32;
        let chip = chip_radius as f32;
        Self {
            extra_small: (chip * 0.5).max(4.0),
            small: chip.max(8.0),
            medium: (chip + 4.0).max(12.0),
            large: island.max(16.0),
            extra_large: (island + 12.0).max(28.0),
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
    /// 注释级最小字号。
    pub caption: f32,
}

impl TypeScale {
    /// 以正文为基准推导整套字号，比例取 M3 type scale。
    ///
    /// 基准对应 M3 的 body medium（14sp）：label small 12、label 14、
    /// title large 22、headline medium 28、display small 36、caption 11。
    /// 各档之间的跨度比原来的 1.15 / 1.35 更开，标题与正文一眼能分出层级。
    pub fn from_base(base: u32) -> Self {
        let base = base as f32;
        Self {
            label_small: (base * 0.857).round().max(8.0),
            label: base,
            body: base,
            title: (base * 1.571).round(),
            headline: (base * 2.0).round(),
            display: (base * 2.571).round(),
            caption: (base * 0.786).round().max(8.0),
        }
    }

    /// 单行文本的建议行高：正文 1.5 倍，标题 1.27 倍（M3 行高规范）。
    pub fn line_height(&self, size: f32, heading: bool) -> f32 {
        size * if heading { 1.27 } else { 1.5 }
    }

    /// 按文本角色取字号。
    ///
    /// 组件不该再按字段名自选字号：先说明这段文字「是什么」，由这里统一
    /// 换算。要调某一档只改这张表，全桌面一起变，不会再出现同一个角色在
    /// 两个窗口里字号不同。
    pub fn role(self, role: TypeRole) -> f32 {
        match role {
            TypeRole::WindowTitle | TypeRole::SectionTitle => self.title,
            TypeRole::Display => self.display,
            TypeRole::Metric => self.headline,
            TypeRole::Body => self.label,
            TypeRole::BodySmall => self.label_small,
            TypeRole::Caption => self.caption,
        }
    }
}

/// 文本角色：一整套设计语言里「这段字是什么」的唯一答案。
///
/// 每个角色对应字号阶梯上的一档，组件只声明角色、不碰具体像素。同一个角色
/// 在设置页、任务管理器、文件管理器、音乐播放器里必然同号，跨窗口才有一致
/// 的阅读节奏。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeRole {
    /// 窗口标题栏的标题，以及标题下方的副标题。
    WindowTitle,
    /// 页面内的小标题：空状态、对话框、卡片头、页头。
    SectionTitle,
    /// 展示性文字：锁屏时间、播放器「正在播放」、启动器大标题。
    Display,
    /// 指标卡的大数字，全桌面只此一处允许超过标题。
    Metric,
    /// 列表行主文本、控件标签、输入框内容。
    Body,
    /// 标签栏文字、表头、紧凑的次要信息。
    BodySmall,
    /// 注释、单位、时间戳这类最小一档。
    Caption,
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

/// 动效时长令牌（毫秒），取自 Material 3 的 duration tokens。
///
/// 只保留组件真正会用到的几档：短过渡（悬停、按压）、中等（浮层进出）、
/// 长过渡（大面积展开）。所有动画时长都应该从这里取，避免各组件各写一个
/// 200 / 250 / 300，同一套界面里快慢不一。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Durations {
    /// 50ms：最小反馈，如按压回弹。
    pub short1: u32,
    /// 100ms：悬停进入。
    pub short2: u32,
    /// 150ms：悬停退出、小控件位移。
    pub short3: u32,
    /// 200ms：图标切换、提示条进出。
    pub short4: u32,
    /// 300ms：浮层与面板进出。
    pub medium2: u32,
    /// 400ms：较大区域切换。
    pub medium4: u32,
    /// 500ms：整屏级过渡。
    pub long2: u32,
}

impl Durations {
    /// 标准时长表。
    pub const fn standard() -> Self {
        Self {
            short1: 50,
            short2: 100,
            short3: 150,
            short4: 200,
            medium2: 300,
            medium4: 400,
            long2: 500,
        }
    }

    /// 按倍率缩放整套时长，保持各档之间的比例。
    ///
    /// 倍率限制在 0.25～3 倍：再快用户看不清过渡，再慢会让人以为卡住。
    pub fn scaled(self, factor: f32) -> Self {
        let factor = if factor.is_finite() {
            factor.clamp(0.25, 3.0)
        } else {
            1.0
        };
        let scale = |ms: u32| ((ms as f32 * factor).round() as u32).max(1);
        Self {
            short1: scale(self.short1),
            short2: scale(self.short2),
            short3: scale(self.short3),
            short4: scale(self.short4),
            medium2: scale(self.medium2),
            medium4: scale(self.medium4),
            long2: scale(self.long2),
        }
    }

    /// 把 `config.toml` 的 `motion.durations` 三档映射成实际时长。
    ///
    /// 之前这个配置项在设置面板里能改、写进 `config.toml`，但没有任何组件
    /// 读它——改了等于没改。现在它是唯一入口：`snappy` 整体压到 0.7 倍，
    /// `gentle` 放到 1.5 倍，各档比例保持不变，所以曲线关系不会被打乱。
    pub fn for_mode(mode: MotionDurations) -> Self {
        match mode {
            MotionDurations::Snappy => Self::standard().scaled(0.7),
            MotionDurations::Standard => Self::standard(),
            MotionDurations::Gentle => Self::standard().scaled(1.5),
        }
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
    /// 标准投影刻度，取 M3 elevation 的柔和值。
    ///
    /// M3 的投影只负责「和背景拉开一点距离」，真正的层级由
    /// [`Tokens::elevated`] 的色调叠加表达。所以这里的透明度比常见
    /// 拟物投影低得多：0.14 ~ 0.18，再高就会在深色主题上糊成一圈黑边。
    pub const fn standard() -> Self {
        Self {
            level0: Shadow {
                blur: 0.0,
                offset_y: 0.0,
                alpha: 0.0,
            },
            level1: Shadow {
                blur: 3.0,
                offset_y: 1.0,
                alpha: 0.14,
            },
            level2: Shadow {
                blur: 6.0,
                offset_y: 2.0,
                alpha: 0.15,
            },
            level3: Shadow {
                blur: 8.0,
                offset_y: 4.0,
                alpha: 0.16,
            },
            level4: Shadow {
                blur: 10.0,
                offset_y: 6.0,
                alpha: 0.17,
            },
            level5: Shadow {
                blur: 12.0,
                offset_y: 8.0,
                alpha: 0.18,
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
        // 只叠一层淡色：必须远低于不透明，否则会盖住下层内容
        assert!(hover.a > 0 && hover.a < 40, "状态层应当很淡");
        assert_eq!(
            tokens.state_overlay(InteractionState::Rest),
            Color::TRANSPARENT
        );
    }

    #[test]
    fn stacked_layers_stay_translucent() {
        let tokens = Tokens::from_palette(&palette()).with_window_alpha(0.4);
        let alpha_of = |color: Color| f64::from(color.a) / 255.0;
        // 把一层压到下面的合成层上：越叠越厚，但厚度按「合成目标」收敛。
        let over = |top: Color, below: f64| {
            let top = alpha_of(top);
            top + below * (1.0 - top)
        };
        let mut seen = alpha_of(tokens.window);
        assert!((seen - 0.4).abs() < 0.01, "窗口应停在配置的透明度");
        // 窗口 → 薄板 → 卡片 → 选中胶囊，一路叠下来。
        for layer in [
            tokens.surface_low,
            tokens.surface_high,
            tokens.primary_container,
        ] {
            let next = over(layer, seen);
            assert!(next > seen, "越靠前的层应更厚");
            assert!(next - seen <= 0.16, "单层最多只补 16% 的厚度");
            seen = next;
        }
        // 最深的一层仍是半透明，壁纸还看得见。
        assert!(seen <= 0.7, "叠到最深也应透光，实际 {seen}");
    }

    #[test]
    fn opaque_material_keeps_every_layer_solid() {
        let tokens = Tokens::from_palette(&palette()).with_window_alpha(1.0);
        assert_eq!(tokens.window.a, 255);
        assert_eq!(tokens.surface_low.a, 255);
        assert_eq!(tokens.surface_high.a, 255);
        assert_eq!(tokens.primary_container.a, 255);
    }

    #[test]
    fn opaque_restores_translucent_layers() {
        let tokens = Tokens::from_palette(&palette()).with_window_alpha(0.4);
        let solid = tokens.opaque();
        assert_eq!(solid.window.a, 255);
        assert_eq!(solid.surface_low.a, 255);
        assert_eq!(solid.surface_high.a, 255);
        assert_eq!(solid.primary_container.a, 255);
        assert_eq!(solid.window_alpha, 1.0);
    }

    #[test]
    fn primary_fill_tracks_alpha_while_primary_stays_solid() {
        let tokens = Tokens::from_palette(&palette()).with_window_alpha(0.4);
        // 文字 / 图标用的主色保持满不透明，只有铺底色的填充版跟着变薄。
        assert_eq!(tokens.primary.a, 255, "主色前景不能被透明体系改淡");
        assert!(tokens.primary_fill.a < 255, "主色填充应跟着透明度变薄");
        assert_eq!(
            [
                tokens.primary_fill.r,
                tokens.primary_fill.g,
                tokens.primary_fill.b
            ],
            [tokens.primary.r, tokens.primary.g, tokens.primary.b],
            "填充版只改透明度，不改色相"
        );
        assert_eq!(
            tokens.primary_fill.a, tokens.primary_container.a,
            "主色填充与卡片同档厚度"
        );
        assert_eq!(tokens.opaque().primary_fill.a, 255);
    }

    #[test]
    fn type_scale_is_ordered() {
        let scale = TypeScale::from_base(12);
        assert!(scale.label_small < scale.label);
        assert!(scale.title > scale.body);
        assert!(scale.headline >= scale.title);
    }

    #[test]
    fn roles_pick_one_step_of_the_ladder() {
        let scale = TypeScale::from_base(13);
        // 同一个角色只对应阶梯上的一档，不会随组件漂移
        assert_eq!(scale.role(TypeRole::WindowTitle), scale.title);
        assert_eq!(scale.role(TypeRole::SectionTitle), scale.title);
        assert_eq!(scale.role(TypeRole::Display), scale.display);
        assert_eq!(scale.role(TypeRole::Metric), scale.headline);
        assert_eq!(scale.role(TypeRole::Body), scale.label);
        assert_eq!(scale.role(TypeRole::BodySmall), scale.label_small);
        assert_eq!(scale.role(TypeRole::Caption), scale.caption);
        // 正文与紧凑正文必须拉开一档，标签栏才不会和列表行同号
        assert!(scale.role(TypeRole::Body) > scale.role(TypeRole::BodySmall));
    }

    #[test]
    fn shape_derives_from_bar_config() {
        let shape = Shape::from_bar(24, 14);
        assert_eq!(shape.large, 24.0);
        assert_eq!(shape.small, 14.0);
        assert_eq!(shape.pill(40.0), 20.0);
    }
}
