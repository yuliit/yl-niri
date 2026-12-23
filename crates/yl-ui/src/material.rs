//! 表面材质：把「这一层有多厚」算成实际颜色。
//!
//! M3 的层级本来靠 `surface_container_*` 的色调差表达，那套色阶全部不透明。
//! 状态栏贴在壁纸上，于是多出一档「玻璃」：同一套语义色，只改不透明度与
//! 一点主题染色。三档的区别集中在 [`SurfaceStyle`]，而「栏」与「抽屉」的
//! 关系由 [`Material`] 统一给出，组件不再各自算色。
//!
//! 关键约定是**同料不同厚**：栏和挂在它下面的抽屉用同一个基色与同一份染色，
//! 只是不透明度（或色调档里的 tone）不同。人眼会把这点差异读成「厚度」，
//! 而不是「另一套 UI」——面板比栏还暗，层级就倒了。
//!
//! 三档共用同一个透明度旋钮：不管选玻璃、色调还是实心，配置里的
//! `bar_alpha` 都原样作用到底色上。想要「纯色但透出壁纸」，选实心再把
//! 透明度压低即可，不必为了透明而被迫用玻璃档。

use yl_core::config::{BarSurface, Config};
use yl_core::generated::BarFile;

use crate::paint::Color;
use crate::style::Tokens;

/// 玻璃档掺进基色的主题色比例：够让「这是主题色」被看见，又不至于染色块。
pub const GLASS_TINT: f32 = 0.12;

/// 色调档的主题染色比例：染多了会像蒙了一层色纸。
pub const TONAL_TINT: f32 = 0.06;

/// 抽屉比栏厚一档的步长：不透明度按这个比例往 `1.0` 收。
pub const DRAWER_LIFT: f64 = 0.30;

/// 栏的材质档位。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SurfaceStyle {
    /// 容器色 + 主题淡染；抽屉同色，靠透明度分层。
    #[default]
    Glass,
    /// 容器色 + 更淡的主题染；抽屉升一档色调，靠 tone 分层。
    Tonal,
    /// M3 的 `surface` 原色，不染色；抽屉同色，不分层。
    Solid,
}

impl SurfaceStyle {
    /// 从派生配置里的字符串解析；认不出的按玻璃处理。
    pub fn from_name(name: &str) -> Self {
        match name {
            "tonal" => Self::Tonal,
            "solid" => Self::Solid,
            _ => Self::Glass,
        }
    }
}

/// 一套材质：栏、抽屉与整窗底色的颜色都从这里出。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    style: SurfaceStyle,
    /// 底色的不透明度：三档共用，`0` 全透、`1` 不透明。
    alpha: f64,
}

impl Material {
    /// 由档位与配置里的 `bar_alpha` 构造。
    ///
    /// 三档都直接采用这个透明度：玻璃档默认值低，靠透出壁纸表达层级；
    /// 色调 / 实心档想要同样的通透感，把旋钮压低即可。
    pub fn new(style: SurfaceStyle, alpha: f64) -> Self {
        Self {
            style,
            alpha: alpha.clamp(0.0, 1.0),
        }
    }

    /// 由状态栏派生配置构造。
    pub fn from_bar(bar: &BarFile) -> Self {
        Self::new(SurfaceStyle::from_name(&bar.surface), bar.bar_alpha)
    }

    /// 由全局配置构造：设置里的「材质」与「透明度」对所有组件生效。
    pub fn from_config(config: &Config) -> Self {
        let style = match config.bar.surface {
            BarSurface::Glass => SurfaceStyle::Glass,
            BarSurface::Tonal => SurfaceStyle::Tonal,
            BarSurface::Solid => SurfaceStyle::Solid,
        };
        Self::new(style, config.bar.bar_alpha)
    }

    pub fn style(&self) -> SurfaceStyle {
        self.style
    }

    /// 配置里的不透明度；组件想自己再算一层透明度时从这里取。
    pub fn alpha(&self) -> f64 {
        self.alpha
    }

    /// 抽屉的不透明度：比栏厚一档，两者仍能读成同一块料。
    fn drawer_alpha(&self) -> f64 {
        self.alpha + (1.0 - self.alpha) * DRAWER_LIFT
    }

    fn tint(&self) -> f32 {
        match self.style {
            SurfaceStyle::Glass => GLASS_TINT,
            SurfaceStyle::Tonal => TONAL_TINT,
            SurfaceStyle::Solid => 0.0,
        }
    }

    /// 栏的基色：玻璃与色调档都从容器色出发，实心档用 M3 的 `surface`。
    fn base(&self, tokens: &Tokens) -> Color {
        match self.style {
            SurfaceStyle::Solid => tokens.surface,
            _ => tokens.surface_container,
        }
    }

    /// 掺主题色。主色本身是不透明的，掺完要把透明度按回原值，否则染色会
    /// 顺手把玻璃变得比配置要求的更实。
    fn tinted(&self, tokens: &Tokens, base: Color) -> Color {
        let alpha = f64::from(base.a) / 255.0;
        base.lerp(tokens.primary, self.tint()).with_alpha(alpha)
    }

    /// 整窗底色：文件、笔记、设置、播放器这些整窗组件共用这一块。
    ///
    /// 窗口是一整片，基色取 `surface`（而不是栏用的容器色）；染色与
    /// 透明度跟栏一致，于是栏、浮层与窗口看起来是同一套材料做的。
    pub fn window(&self, tokens: &Tokens) -> Color {
        self.tinted(tokens, tokens.surface.with_alpha(self.alpha))
    }

    /// 栏（或岛屿）的底色。
    ///
    /// `attached` 是「有抽屉正挂在这一层上」的进度：`0` 没有、`1` 完全附着。
    /// 抽屉展开时把栏提一档到抽屉的透明度，两者合成一整块；抽屉收起后
    /// 再放回配置值。三档都走这条路径，只是收光的幅度按各自透明度算。
    pub fn island(&self, tokens: &Tokens, attached: f32) -> Color {
        let attached = f64::from(attached.clamp(0.0, 1.0));
        let alpha = self.alpha + (self.drawer_alpha() - self.alpha) * attached;
        let base = self.base(tokens).with_alpha(alpha);
        self.tinted(tokens, base)
    }

    /// 抽屉（面板、浮层、菜单）的底色：比栏厚一档，且与栏同色系。
    ///
    /// 玻璃档的抽屉与栏同色，靠透明度递进分层；色调档没有色调差可用，
    /// 只能靠 tone 递进，抽屉升一档；实心档不分层，与栏同色，只厚一档。
    pub fn drawer(&self, tokens: &Tokens) -> Color {
        let base = match self.style {
            SurfaceStyle::Glass => tokens.surface_container,
            SurfaceStyle::Tonal => tokens.surface_high,
            SurfaceStyle::Solid => tokens.surface,
        };
        self.tinted(tokens, base.with_alpha(self.drawer_alpha()))
    }

    /// 栏自己那层投影的高度档位。
    ///
    /// 玻璃档的底色已经半透明，再压一层重投影会显得脏，降到 1 档；另两档
    /// 维持原来的 2 档。
    pub fn island_shadow(&self) -> u8 {
        match self.style {
            SurfaceStyle::Glass => 1,
            _ => 2,
        }
    }
}
