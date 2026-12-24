//! 配置模型：默认值、反序列化、钳位、版本迁移。
//!
//! `config.toml` 是 yl-niri-shell 的唯一真相源。本模块负责把它变成强类型结构，
//! 并在加载时完成三件事：版本迁移、非法值钳位、未知枚举回落默认。
//! 行为与 GAMUT 的 `ms_config_clamp` / `ms_config_*_default` 对齐。

use serde::{Deserialize, Serialize};

use crate::wallgen::Style;

/// 当前配置版本。
pub const CURRENT_VERSION: u32 = 1;

/// 配置加载错误。
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("配置解析失败：{0}")]
    Parse(#[from] toml::de::Error),
    #[error("配置版本 {found} 高于当前支持的 {current}，请升级 yl-niri-shell")]
    TooNew { found: u32, current: u32 },
}

fn clamp_f64(value: f64, lo: f64, hi: f64) -> f64 {
    if value.is_nan() {
        lo
    } else {
        value.clamp(lo, hi)
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Dark,
    Light,
    #[default]
    Auto,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum WallBackend {
    #[default]
    Yl,
    Swww,
}

/// 壁纸来源。
///
/// 之前只有「`path` 指向的文件存在就用文件、否则按 `generate` 画一张」这一条
/// 隐式规则：用户没法明确表达「我要用内置的」，也没法在内置风格之间比较——
/// 选一张新风格时旧文件还躺在 `path` 上，结果永远是文件赢。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum WallSource {
    /// 内置风格：由 `generate` 指定，与 `path` 无关。
    #[default]
    Builtin,
    /// 本地图片：使用 `path` 指向的文件。
    File,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum TransitionKind {
    #[default]
    None,
    Fade,
    Wipe,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum BarStyle {
    #[default]
    Islands,
    Fullbar,
}

/// 表面材质档位。
///
/// 三档共用同一套语义色与同一个透明度旋钮（`bar_alpha`），区别只在
/// 「用哪一层底色」和「抽屉怎么跟它配套」：
///
/// - `glass`：容器色 + 主题淡染，抽屉同色——靠透明度分层；
/// - `tonal`：容器色 + 更淡的主题染，抽屉升一档色调——靠 tone 分层；
/// - `solid`：M3 的 `surface` 原色，不染色，抽屉同色——不分层。
///
/// 想「纯色又透出壁纸」，选实心再把 `bar_alpha` 压低即可。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum BarSurface {
    #[default]
    Glass,
    Tonal,
    Solid,
}

/// 状态栏贴在屏幕的哪一侧。
///
/// 顶 / 底是横向条，左 / 右是竖向条：竖条里各模块从上往下排，厚度沿用
/// `bar.height`，屏幕上占的高度由合成器按锚点拉满。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum BarPosition {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

impl BarPosition {
    /// 竖条（左 / 右）里的模块沿竖直方向排布。
    pub fn is_vertical(self) -> bool {
        matches!(self, BarPosition::Left | BarPosition::Right)
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum BarBackend {
    #[default]
    YlBar,
    Waybar,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum DockMode {
    #[default]
    Always,
    Autohide,
    Hidden,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum CenterColumn {
    #[default]
    Never,
    Overflow,
    Always,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum TermBackend {
    #[default]
    YlTerm,
    Alacritty,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum NotifyBackend {
    #[default]
    YlNotify,
    Fnott,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum FilesBackend {
    #[default]
    YlFiles,
    Nautilus,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum FilesView {
    #[default]
    Columns,
    Grid,
    List,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum FileSort {
    #[default]
    Name,
    /// 名称倒序：Z 到 A。
    #[serde(rename = "name-desc")]
    NameDesc,
    /// 最后修改时间在前。
    Modified,
    /// 最早修改时间在前。
    #[serde(rename = "modified-asc")]
    ModifiedAsc,
    Size,
    Kind,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum SettingsBackend {
    #[default]
    YlSettings,
    GnomeControlCenter,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum SidebarSide {
    #[default]
    Left,
    Right,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ApplyMode {
    #[default]
    Live,
    Confirm,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum MotionDurations {
    Snappy,
    #[default]
    Standard,
    Gentle,
}

/// Material 3 的动效方案。
///
/// 与 Compose 的 `MotionScheme` 一一对应：`standard` 是 `MaterialTheme`
/// 的默认值，给「工具型界面」用，运动线性、不弹；`expressive` 是
/// `MaterialExpressiveTheme` 的默认值，弹簧欠阻尼、有轻微回弹，给
/// 「突出的界面元素」用。选哪个决定弹层进出场取哪一组弹簧参数，
/// 数值直接来自 `StandardMotionTokens` / `ExpressiveMotionTokens`。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum MotionScheme {
    #[default]
    Standard,
    Expressive,
}

/// 主题预设：一组固定的种子色，用来摆脱壁纸取色的随机性。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreset {
    /// 跟随壁纸自动取色（默认）。
    #[default]
    Auto,
    Nord,
    Catppuccin,
    Gruvbox,
    /// Material 3 基线配色。
    M3,
}

impl ThemePreset {
    /// 配置与命令行里使用的字面量。
    pub fn name(self) -> &'static str {
        match self {
            ThemePreset::Auto => "auto",
            ThemePreset::Nord => "nord",
            ThemePreset::Catppuccin => "catppuccin",
            ThemePreset::Gruvbox => "gruvbox",
            ThemePreset::M3 => "m3",
        }
    }

    /// 由字面量解析；无法识别时返回 `None`。
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(ThemePreset::Auto),
            "nord" => Some(ThemePreset::Nord),
            "catppuccin" => Some(ThemePreset::Catppuccin),
            "gruvbox" => Some(ThemePreset::Gruvbox),
            "m3" | "material3" | "material" => Some(ThemePreset::M3),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub mode: ThemeMode,
    /// 固定配色方案；`auto` 表示按壁纸取色。
    ///
    /// 预设只提供种子色，仍走同一套 M3 色阶展开，因此对比度校验、深浅模式、
    /// `chroma_boost` 等调整项对预设一样生效。
    pub preset: ThemePreset,
    pub chroma_boost: f64,
    pub surface_tint: f64,
    /// 手动指定种子色，留空表示从壁纸自动提取。
    ///
    /// 优先级最高：填满三个就完全覆盖 `preset` 与壁纸取色。
    pub seeds: Vec<String>,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            mode: ThemeMode::Auto,
            preset: ThemePreset::Auto,
            chroma_boost: 1.0,
            surface_tint: 0.22,
            seeds: Vec::new(),
        }
    }
}

impl Theme {
    fn clamp(&mut self) {
        self.chroma_boost = clamp_f64(self.chroma_boost, 0.60, 1.40);
        self.surface_tint = clamp_f64(self.surface_tint, 0.04, 0.45);
    }
}

/// 壁纸轮播顺序。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum RotateOrder {
    /// 文件名升序，可预测，适合人工挑选过的壁纸集。
    #[default]
    Name,
    /// 打乱顺序，同一张不连续出现两次。
    Random,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wallpaper {
    pub backend: WallBackend,
    /// 来源：`builtin` 用内置风格，`file` 用 `path` 指向的图片。
    pub source: WallSource,
    pub path: String,
    pub dir: String,
    /// 内置壁纸风格；`"none"` 表示不生成。
    ///
    /// 之所以给缺省值：新装的系统往往还没有 `~/Pictures/Wallpapers`，
    /// 与其让背景空着（或退化成纯色），不如画一张和主题同色系的壁纸。
    pub generate: String,
    pub auto_rotate: bool,
    pub rotate_minutes: u32,
    pub rotate_order: RotateOrder,
    pub transition: TransitionKind,
    pub transition_ms: u32,
}

impl Default for Wallpaper {
    fn default() -> Self {
        Self {
            backend: WallBackend::Yl,
            source: WallSource::Builtin,
            path: "~/Pictures/Wallpapers/default.png".into(),
            dir: "~/Pictures/Wallpapers".into(),
            generate: "aurora".into(),
            auto_rotate: false,
            rotate_minutes: 10,
            rotate_order: RotateOrder::Name,
            transition: TransitionKind::Fade,
            transition_ms: 400,
        }
    }
}

impl Wallpaper {
    /// 是否使用 `path` 指向的图片文件。
    pub fn uses_file(&self) -> bool {
        self.source == WallSource::File
    }

    fn clamp(&mut self) {
        self.rotate_minutes = self.rotate_minutes.clamp(1, 1440);
        self.transition_ms = self.transition_ms.clamp(0, 2000);
        // 非法风格统一落回缺省值：配置文件里的笔误不该让兜底壁纸悄悄消失。
        if self.generate.trim().eq_ignore_ascii_case("none") {
            self.generate = "none".into();
        } else if let Some(style) = Style::parse(&self.generate) {
            self.generate = style.name().into();
        } else {
            self.generate = "aurora".into();
        }
    }

    /// 壁纸文件缺失时要生成的风格；`None` 表示不做兜底。
    pub fn generate_style(&self) -> Option<Style> {
        Style::parse(&self.generate)
    }
}

/// 输出旋转方向，取值与 niri 的 `transform` 一一对应。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub enum Transform {
    #[default]
    #[serde(rename = "normal")]
    Normal,
    #[serde(rename = "90")]
    Rotate90,
    #[serde(rename = "180")]
    Rotate180,
    #[serde(rename = "270")]
    Rotate270,
    #[serde(rename = "flipped")]
    Flipped,
    #[serde(rename = "flipped-90")]
    Flipped90,
    #[serde(rename = "flipped-180")]
    Flipped180,
    #[serde(rename = "flipped-270")]
    Flipped270,
}

impl Transform {
    /// niri KDL 里该写的字面量。
    pub fn kdl(self) -> &'static str {
        match self {
            Transform::Normal => "normal",
            Transform::Rotate90 => "90",
            Transform::Rotate180 => "180",
            Transform::Rotate270 => "270",
            Transform::Flipped => "flipped",
            Transform::Flipped90 => "flipped-90",
            Transform::Flipped180 => "flipped-180",
            Transform::Flipped270 => "flipped-270",
        }
    }
}

/// 三态开关：`auto` 交给 yl 按硬件能力决定。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Toggle {
    #[default]
    Auto,
    Off,
    On,
}

impl Toggle {
    pub fn is_on(self) -> bool {
        matches!(self, Toggle::On)
    }
}

/// 单个输出（显示器）的配置。
///
/// 这是 niri `output "NAME" { ... }` 段的图形前端。Wayland 客户端没有权限
/// 自己切换显示模式，所以 yl-settings 只能改这里、重新渲染 niri.kdl、再让
/// niri 重载配置——这也是唯一不与 niri 抢控制权的做法。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Output {
    /// 连接器名，如 `DP-1` / `HDMI-A-1` / `eDP-1`。
    pub name: String,
    pub enabled: bool,
    /// `宽x高@刷新率`，如 `2560x1440@165.000`；空字符串表示用首选模式。
    pub mode: String,
    pub scale: f64,
    pub transform: Transform,
    /// 逻辑坐标；两者都填才会写 `position`，否则由 niri 自动排布。
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub vrr: Toggle,
    pub hdr: Toggle,
    /// 输出背景色，空字符串表示不写。
    pub background: String,
}

impl Default for Output {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            mode: String::new(),
            scale: 1.0,
            transform: Transform::Normal,
            x: None,
            y: None,
            vrr: Toggle::Auto,
            hdr: Toggle::Auto,
            background: String::new(),
        }
    }
}

impl Output {
    fn clamp(&mut self) {
        self.scale = clamp_f64(self.scale, 0.5, 4.0);
        self.mode = self.mode.trim().to_string();
        self.background = self.background.trim().to_string();
    }

    /// 是否配置了固定逻辑坐标。
    pub fn has_position(&self) -> bool {
        self.x.is_some() && self.y.is_some()
    }
}

/// 显示器配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Display {
    /// 未在 `outputs` 中出现的输出使用的缩放。
    pub default_scale: f64,
    pub outputs: Vec<Output>,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            default_scale: 1.0,
            outputs: Vec::new(),
        }
    }
}

impl Display {
    fn clamp(&mut self) {
        self.default_scale = clamp_f64(self.default_scale, 0.5, 4.0);
        for output in &mut self.outputs {
            output.clamp();
        }
        self.outputs.retain(|output| !output.name.trim().is_empty());
    }
}

/// 鼠标指针（光标）主题。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cursor {
    /// XCursor 主题名，空字符串表示沿用系统默认。
    pub theme: String,
    pub size: u8,
}

impl Default for Cursor {
    fn default() -> Self {
        Self {
            theme: String::new(),
            size: 24,
        }
    }
}

impl Cursor {
    fn clamp(&mut self) {
        self.size = self.size.clamp(16, 64);
        self.theme = self.theme.trim().to_string();
    }

    /// 是否需要在 niri 的 `environment` 段里覆盖光标主题。
    pub fn is_custom(&self) -> bool {
        !self.theme.is_empty()
    }
}

/// 每个快捷键字段的默认键位，字段名与 `[keys]` 里的键一一对应。
///
/// 这里是默认键位的唯一来源：[`Keys::default`] 从它取值，设置窗口的
/// 快捷键页也按它显示「配置里没写时实际生效的键位」，两处不会走岔。
pub static DEFAULT_BINDS: [(&str, &str); 17] = [
    ("terminal", "Mod+Alt+Return"),
    ("launcher", "Mod+Alt+D"),
    ("clipboard", "Mod+Alt+V"),
    ("quick", "Mod+Alt+Q"),
    ("calendar", "Mod+Alt+C"),
    ("files", "Mod+Alt+E"),
    ("settings", "Mod+Alt+P"),
    ("monitor", "Mod+Alt+T"),
    ("note", "Mod+Alt+N"),
    ("pic", "Mod+Alt+I"),
    ("music", "Mod+Alt+M"),
    ("video", "Mod+Alt+F"),
    ("record", "Mod+Alt+R"),
    ("lock", "Mod+Alt+Shift+L"),
    ("shot_region", "Mod+Alt+Shift+S"),
    ("shot_screen", "Mod+Alt+Print"),
    ("doctor", "Mod+Alt+Delete"),
];

/// 某个快捷键字段的默认键位；字段名不认识时返回 `None`。
pub fn default_bind(field: &str) -> Option<&'static str> {
    DEFAULT_BINDS
        .iter()
        .find(|(name, _)| *name == field)
        .map(|(_, bind)| *bind)
}

/// 键位写入范围。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum KeyMode {
    /// 按 niri 主配置现状自动决定：已有 `binds` 段就只写 yl 专属键位，
    /// 否则写完整键位。
    #[default]
    Auto,
    /// 始终写完整键位，适合 yl 接管整份 niri 配置。
    Full,
    /// 只写 yl 专属键位，适合把片段追加进已有的 niri 配置。
    Addon,
}

/// 键位。
///
/// 窗口、工作区、媒体键与 niri 原厂配置完全重合，重复定义会让 niri 拒绝整份
/// 配置，所以这部分只在 [`KeyMode::Full`] 下写。yl 自己的动作统一挂在 `Mod+Alt`
/// 下——原厂配置只占了 `Super+Alt+L` 和 `Super+Alt+S`，这里刻意避开，片段才能
/// 安全地追加进任意原厂配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keys {
    pub mode: KeyMode,
    pub terminal: String,
    pub launcher: String,
    pub clipboard: String,
    pub quick: String,
    pub calendar: String,
    pub files: String,
    pub settings: String,
    pub monitor: String,
    pub note: String,
    pub pic: String,
    pub music: String,
    pub video: String,
    pub record: String,
    pub lock: String,
    pub shot_region: String,
    pub shot_screen: String,
    pub doctor: String,
}

impl Default for Keys {
    fn default() -> Self {
        fn bind(name: &str) -> String {
            default_bind(name).unwrap_or_default().to_string()
        }
        Self {
            mode: KeyMode::Auto,
            terminal: bind("terminal"),
            launcher: bind("launcher"),
            clipboard: bind("clipboard"),
            quick: bind("quick"),
            calendar: bind("calendar"),
            files: bind("files"),
            settings: bind("settings"),
            monitor: bind("monitor"),
            note: bind("note"),
            pic: bind("pic"),
            music: bind("music"),
            video: bind("video"),
            record: bind("record"),
            lock: bind("lock"),
            shot_region: bind("shot_region"),
            shot_screen: bind("shot_screen"),
            doctor: bind("doctor"),
        }
    }
}

impl Keys {
    fn clamp(&mut self) {
        for key in [
            &mut self.terminal,
            &mut self.launcher,
            &mut self.clipboard,
            &mut self.quick,
            &mut self.calendar,
            &mut self.files,
            &mut self.settings,
            &mut self.monitor,
            &mut self.note,
            &mut self.pic,
            &mut self.music,
            &mut self.video,
            &mut self.record,
            &mut self.lock,
            &mut self.shot_region,
            &mut self.shot_screen,
            &mut self.doctor,
        ] {
            *key = key.trim().to_string();
        }
    }

    /// 是否写入窗口 / 工作区 / 媒体键。
    pub fn writes_desktop_binds(&self) -> bool {
        !matches!(self.mode, KeyMode::Addon)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarModules {
    pub window: bool,
    pub media: bool,
    pub metrics: bool,
    pub network: bool,
    pub audio: bool,
    pub mic: bool,
    pub ime: bool,
    pub tray: bool,
    pub bluetooth: bool,
    pub updates: bool,
}

impl Default for BarModules {
    fn default() -> Self {
        Self {
            window: true,
            media: true,
            metrics: true,
            network: true,
            audio: true,
            mic: true,
            ime: true,
            tray: true,
            bluetooth: true,
            updates: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bar {
    pub backend: BarBackend,
    pub style: BarStyle,
    /// 贴在屏幕哪一侧；缺省在顶部，老配置不用改。
    #[serde(default)]
    pub position: BarPosition,
    pub height: u32,
    /// 栏与所贴屏幕边缘的距离。
    ///
    /// 收小数是为了能写半像素：layer-shell 的边距只收整数，半像素那部分
    /// 由 yl-bar 在表面内部自己让出来，niri 的 struts 则能直接收小数。
    pub margin_top: f64,
    /// 窗口、浮层与栏之间的间距；与栏贴边的那一档分开调。
    pub window_gap: f64,
    pub margin_side: u32,
    pub island_radius: u32,
    pub chip_radius: u32,
    /// 所有窗口、栏、浮层与 Dock 共用的不透明度：`0` 全透、`1` 不透明。
    ///
    /// 三档材质都认这个旋钮：玻璃档默认压低就能透出壁纸，色调 / 实心档
    /// 想要同样的通透感也只需把它调小，不必为了透明而改用玻璃。
    pub bar_alpha: f64,
    pub chip_alpha: f64,
    /// 材质档位：`glass` 玻璃、`tonal` 色调、`solid` 实心纯色。
    ///
    /// 档位只决定用哪一层底色、染多少主题色；透明度统一看 `bar_alpha`。
    #[serde(default)]
    pub surface: BarSurface,
    pub font: String,
    pub font_size: u32,
    pub clock_seconds: bool,
    /// 时钟旁是否显示日期（`12/22`）。
    pub clock_date: bool,
    /// 时钟右侧是否显示天气（图标 + 气温）。需要联网，关掉就不发请求。
    pub weather: bool,
    pub dock: DockMode,
    pub modules: BarModules,
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            backend: BarBackend::YlBar,
            style: BarStyle::Islands,
            position: BarPosition::Top,
            height: 38,
            margin_top: 2.0,
            window_gap: 3.0,
            margin_side: 12,
            island_radius: 20,
            chip_radius: 14,
            bar_alpha: 0.50,
            chip_alpha: 0.62,
            surface: BarSurface::Glass,
            font: "Adwaita Sans".into(),
            font_size: 13,
            clock_seconds: true,
            clock_date: true,
            weather: true,
            dock: DockMode::Always,
            modules: BarModules::default(),
        }
    }
}

impl Bar {
    fn clamp(&mut self) {
        self.height = self.height.clamp(24, 64);
        self.margin_top = clamp_f64(self.margin_top, 0.0, 64.0);
        self.window_gap = clamp_f64(self.window_gap, 0.0, 64.0);
        self.margin_side = self.margin_side.clamp(0, 64);
        self.island_radius = self.island_radius.clamp(0, 48);
        self.chip_radius = self.chip_radius.clamp(0, 32);
        self.bar_alpha = clamp_f64(self.bar_alpha, 0.0, 1.0);
        self.chip_alpha = clamp_f64(self.chip_alpha, 0.0, 1.0);
        self.font_size = self.font_size.clamp(8, 32);
    }
}

/// 窗口初始尺寸档位。
///
/// 每个窗口组件自带一份基准尺寸（1080p 下的「标准」），档位只按比例缩放
/// 这份基准，不改变各组件内部的布局逻辑，因此换档位不需要改任何绘制代码。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum SizeTier {
    /// 紧凑：小屏或系统缩放较大时优先保证内容塞得下。
    Compact,
    /// 标准：默认档，与各组件的基准尺寸一致。
    #[default]
    Standard,
    /// 宽松：大屏下给内容更多留白。
    Relaxed,
}

impl SizeTier {
    /// 相对基准尺寸的缩放系数。
    pub fn scale(self) -> f32 {
        match self {
            SizeTier::Compact => 0.85,
            SizeTier::Standard => 1.0,
            SizeTier::Relaxed => 1.15,
        }
    }

    /// 配置与设置界面里使用的字面量。
    pub fn name(self) -> &'static str {
        match self {
            SizeTier::Compact => "compact",
            SizeTier::Standard => "standard",
            SizeTier::Relaxed => "relaxed",
        }
    }
}

/// 普通窗口的通用行为。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Window {
    /// 初始尺寸档位。
    pub size: SizeTier,
    /// 是否记住用户上次调整后的尺寸。
    ///
    /// 记下的尺寸写在 `~/.local/state/yl-niri-shell/windows/` 下，与配置文件分离：
    /// 配置是用户手写的唯一真相源，运行期状态不该混进去。
    pub remember: bool,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            size: SizeTier::Standard,
            remember: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub gaps: u32,
    pub radius: u32,
    pub column_width: f64,
    pub center_column: CenterColumn,
    pub blur: bool,
    pub blur_noise: f64,
    pub blur_saturation: f64,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            gaps: 16,
            radius: 16,
            column_width: 0.50,
            center_column: CenterColumn::Never,
            blur: true,
            blur_noise: 0.04,
            blur_saturation: 1.45,
        }
    }
}

impl Layout {
    fn clamp(&mut self) {
        self.gaps = self.gaps.clamp(0, 64);
        self.radius = self.radius.clamp(0, 48);
        self.column_width = clamp_f64(self.column_width, 0.20, 1.0);
        self.blur_noise = clamp_f64(self.blur_noise, 0.0, 0.50);
        self.blur_saturation = clamp_f64(self.blur_saturation, 0.0, 3.0);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Input {
    pub kbd_repeat_delay: u32,
    pub kbd_repeat_rate: u32,
    pub mouse_accel: f64,
    pub mouse_scroll: f64,
    pub touchpad_accel: f64,
    pub natural_scroll: bool,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            kbd_repeat_delay: 120,
            kbd_repeat_rate: 25,
            mouse_accel: 0.0,
            mouse_scroll: 1.0,
            touchpad_accel: 0.0,
            natural_scroll: true,
        }
    }
}

impl Input {
    fn clamp(&mut self) {
        self.kbd_repeat_delay = self.kbd_repeat_delay.clamp(100, 2000);
        self.kbd_repeat_rate = self.kbd_repeat_rate.clamp(1, 100);
        self.mouse_accel = clamp_f64(self.mouse_accel, -1.0, 1.0);
        self.mouse_scroll = clamp_f64(self.mouse_scroll, 0.10, 10.0);
        self.touchpad_accel = clamp_f64(self.touchpad_accel, -1.0, 1.0);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Term {
    pub backend: TermBackend,
    pub font: String,
    pub font_size: u32,
    pub opacity: f64,
    pub padding: u32,
    pub scrollback: u32,
}

impl Default for Term {
    fn default() -> Self {
        Self {
            backend: TermBackend::YlTerm,
            font: "Adwaita Mono".into(),
            font_size: 11,
            opacity: 0.50,
            padding: 12,
            scrollback: 10_000,
        }
    }
}

impl Term {
    fn clamp(&mut self) {
        self.font_size = self.font_size.clamp(6, 24);
        self.opacity = clamp_f64(self.opacity, 0.30, 1.0);
        self.padding = self.padding.clamp(0, 40);
        self.scrollback = self.scrollback.clamp(100, 1_000_000);
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum NotifyPosition {
    /// 右上角，与桌面惯例一致。
    #[default]
    TopRight,
    TopLeft,
    BottomRight,
    BottomLeft,
    /// 顶部居中，类似手机的通知横幅。
    TopCenter,
}

impl NotifyPosition {
    /// 配置与设置界面里使用的字面量。
    pub fn name(self) -> &'static str {
        match self {
            NotifyPosition::TopRight => "top-right",
            NotifyPosition::TopLeft => "top-left",
            NotifyPosition::BottomRight => "bottom-right",
            NotifyPosition::BottomLeft => "bottom-left",
            NotifyPosition::TopCenter => "top-center",
        }
    }

    /// 是否贴着屏幕下沿；通知栈要从下往上长。
    pub fn is_bottom(self) -> bool {
        matches!(
            self,
            NotifyPosition::BottomRight | NotifyPosition::BottomLeft
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notify {
    pub backend: NotifyBackend,
    pub timeout: u32,
    /// 通知卡片贴在屏幕的哪个角。
    pub position: NotifyPosition,
}

impl Default for Notify {
    fn default() -> Self {
        Self {
            backend: NotifyBackend::YlNotify,
            timeout: 3,
            position: NotifyPosition::TopRight,
        }
    }
}

impl Notify {
    fn clamp(&mut self) {
        self.timeout = self.timeout.clamp(0, 60);
    }
}

/// 音乐播放器后端。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum MusicBackend {
    #[default]
    YlMusic,
    Mpd,
}

/// 播放器主视图。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum MusicView {
    /// 唱片封面，配色取自封面。
    #[default]
    Vinyl,
    /// 频谱柱状图。
    Spectrum,
    /// 随播放进度滚动的歌词。
    Lyrics,
    /// 曲库列表。
    List,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Music {
    pub backend: MusicBackend,
    /// 曲库根目录，启动时递归扫描。
    pub library: String,
    pub view: MusicView,
    /// 频谱柱数，8..128。
    pub spectrum_bars: u32,
    /// 柱高每帧的保持系数，0.30..0.98；越小落得越快。
    pub spectrum_decay: f64,
    /// 界面配色取自专辑封面。
    pub theme_from_cover: bool,
    /// 暴露 `org.mpris.MediaPlayer2`。
    pub mpris: bool,
}

impl Default for Music {
    fn default() -> Self {
        Self {
            backend: MusicBackend::YlMusic,
            library: "~/Music".into(),
            view: MusicView::Vinyl,
            spectrum_bars: 48,
            spectrum_decay: 0.72,
            theme_from_cover: true,
            mpris: true,
        }
    }
}

impl Music {
    fn clamp(&mut self) {
        self.library = self.library.trim().to_string();
        self.spectrum_bars = self.spectrum_bars.clamp(8, 128);
        self.spectrum_decay = clamp_f64(self.spectrum_decay, 0.30, 0.98);
    }
}

/// 视频播放器后端。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum VideoBackend {
    #[default]
    YlVideo,
    Mpv,
}

/// 画面缩放方式。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum VideoFit {
    /// 保持比例完整显示，多余部分留黑边。
    #[default]
    Fit,
    /// 保持比例铺满窗口，溢出部分裁掉。
    Fill,
    /// 按原始像素一比一显示，窗口小于画面时裁掉。
    Original,
}

impl VideoFit {
    pub fn label(self) -> &'static str {
        match self {
            VideoFit::Fit => "适应",
            VideoFit::Fill => "铺满",
            VideoFit::Original => "原始",
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            VideoFit::Fit => VideoFit::Fill,
            VideoFit::Fill => VideoFit::Original,
            VideoFit::Original => VideoFit::Fit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Video {
    pub backend: VideoBackend,
    /// 初始音量，0.0..1.0。
    pub volume: f64,
    /// 是否加载同名外挂字幕。
    pub subtitles: bool,
    /// 字幕字号相对窗口高度的比例，0.02..0.08。
    pub subtitle_scale: f64,
    pub fit: VideoFit,
    /// 单次快进 / 快退的秒数，1..60。
    pub seek_step: f64,
    /// 解码交给 ffmpeg 的硬件加速（vaapi），失败时自动回退软解。
    pub hardware: bool,
}

impl Default for Video {
    fn default() -> Self {
        Self {
            backend: VideoBackend::YlVideo,
            volume: 0.80,
            subtitles: true,
            subtitle_scale: 0.035,
            fit: VideoFit::Fit,
            seek_step: 5.0,
            hardware: true,
        }
    }
}

impl Video {
    fn clamp(&mut self) {
        self.volume = clamp_f64(self.volume, 0.0, 1.0);
        self.subtitle_scale = clamp_f64(self.subtitle_scale, 0.02, 0.08);
        self.seek_step = clamp_f64(self.seek_step, 1.0, 60.0);
    }
}

/// 录屏后端。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum RecordBackend {
    #[default]
    YlRecord,
    WfRecorder,
}

/// 录像容器格式。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum RecordFormat {
    #[default]
    Mp4,
    Webm,
}

impl RecordFormat {
    pub fn extension(self) -> &'static str {
        match self {
            RecordFormat::Mp4 => "mp4",
            RecordFormat::Webm => "webm",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RecordFormat::Mp4 => "MP4 · H.264",
            RecordFormat::Webm => "WebM · VP9",
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            RecordFormat::Mp4 => RecordFormat::Webm,
            RecordFormat::Webm => RecordFormat::Mp4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub backend: RecordBackend,
    /// 录像输出目录。
    pub dir: String,
    pub format: RecordFormat,
    /// 帧率，15..120。
    pub fps: u32,
    /// 视频码率（kbps），1000..50000。
    pub bitrate: u32,
    /// 录制系统音频。
    pub capture_audio: bool,
    /// 录制麦克风。
    pub capture_mic: bool,
    /// 画面中保留鼠标指针。
    pub show_cursor: bool,
    /// 开始前的倒计时秒数，0..10。
    pub countdown: u32,
}

impl Default for Record {
    fn default() -> Self {
        Self {
            backend: RecordBackend::YlRecord,
            dir: "~/Videos/Recordings".into(),
            format: RecordFormat::Mp4,
            fps: 30,
            bitrate: 8000,
            capture_audio: true,
            capture_mic: false,
            show_cursor: true,
            countdown: 3,
        }
    }
}

impl Record {
    fn clamp(&mut self) {
        self.dir = self.dir.trim().to_string();
        self.fps = self.fps.clamp(15, 120);
        self.bitrate = self.bitrate.clamp(1_000, 50_000);
        self.countdown = self.countdown.min(10);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Idle {
    pub enabled: bool,
    pub dim_after: u32,
    pub lock_after: u32,
    pub suspend_after: u32,
}

impl Default for Idle {
    fn default() -> Self {
        Self {
            enabled: true,
            dim_after: 300,
            lock_after: 600,
            suspend_after: 0,
        }
    }
}

impl Idle {
    fn clamp(&mut self) {
        self.dim_after = self.dim_after.min(86_400);
        self.lock_after = self.lock_after.min(86_400);
        self.suspend_after = self.suspend_after.min(86_400);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Night {
    pub enabled: bool,
    pub temp: u32,
}

impl Default for Night {
    fn default() -> Self {
        Self {
            enabled: false,
            temp: 4200,
        }
    }
}

impl Night {
    /// 允许的最低色温。低于它的光过于昏黄，实际观感已经不像「夜间模式」。
    pub const TEMP_MIN: u32 = 2700;
    /// 允许的最高色温，也就是显示器原色。
    pub const TEMP_MAX: u32 = 6500;

    /// 把色温收进允许范围。运行时的 `yl night temp` 与解析配置共用它，
    /// 避免「命令行能设 9999、配置文件却被夹回 6500」这种不一致。
    pub fn clamp_temp(kelvin: u32) -> u32 {
        kelvin.clamp(Self::TEMP_MIN, Self::TEMP_MAX)
    }

    fn clamp(&mut self) {
        self.temp = Self::clamp_temp(self.temp);
    }
}

/// 文件资源管理器（`yl-files`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Files {
    pub backend: FilesBackend,
    pub home: String,
    pub view: FilesView,
    pub icon_size: u32,
    pub show_hidden: bool,
    pub sort: FileSort,
    pub dirs_first: bool,
    pub thumb_limit: u32,
    pub thumb_max_px: u32,
    pub preview_key: String,
    pub tabs: bool,
    pub restore_tabs: bool,
    pub trash: bool,
}

impl Default for Files {
    fn default() -> Self {
        Self {
            backend: FilesBackend::YlFiles,
            home: "~".into(),
            view: FilesView::Columns,
            icon_size: 64,
            show_hidden: false,
            sort: FileSort::Name,
            dirs_first: true,
            thumb_limit: 256,
            thumb_max_px: 512,
            preview_key: "Space".into(),
            tabs: true,
            restore_tabs: true,
            trash: true,
        }
    }
}

impl Files {
    fn clamp(&mut self) {
        self.icon_size = self.icon_size.clamp(24, 256);
        self.thumb_limit = self.thumb_limit.clamp(32, 4096);
        self.thumb_max_px = self.thumb_max_px.clamp(64, 2048);
        if self.preview_key.is_empty() {
            self.preview_key = "Space".into();
        }
    }
}

/// 系统设置（`yl-settings`）：只是 `config.toml` 的图形前端。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub backend: SettingsBackend,
    pub sidebar: SidebarSide,
    pub apply_mode: ApplyMode,
    pub show_advanced: bool,
    pub about_diagnostics: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            backend: SettingsBackend::YlSettings,
            sidebar: SidebarSide::Left,
            apply_mode: ApplyMode::Live,
            show_advanced: false,
            about_diagnostics: true,
        }
    }
}

/// 电源策略：决定台式机与笔记本各自的行为。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum PowerProfile {
    /// 按探测到的硬件能力自适应：有电池走笔记本，无电池走台式机。
    #[default]
    Auto,
    Laptop,
    Desktop,
}

/// 合盖动作。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum LidAction {
    /// 有外接显示器且接电时不挂起，否则按电池状态决定。
    #[default]
    Auto,
    Suspend,
    Ignore,
    Lock,
}

/// 极低电量动作。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum CriticalAction {
    /// 只弹通知，什么都不做。
    #[default]
    Notify,
    Suspend,
    Hibernate,
    Shutdown,
}

/// 电源管理（`yld::power`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Power {
    pub profile: PowerProfile,
    pub lid_action: LidAction,
    pub low_percent: u8,
    pub critical_percent: u8,
    pub critical_action: CriticalAction,
    pub charge_limit: u8,
    pub battery_idle_scale: u8,
    pub desktop_allow_suspend: bool,
}

impl Default for Power {
    fn default() -> Self {
        Self {
            profile: PowerProfile::Auto,
            lid_action: LidAction::Auto,
            low_percent: 15,
            critical_percent: 5,
            critical_action: CriticalAction::Notify,
            charge_limit: 0,
            battery_idle_scale: 50,
            desktop_allow_suspend: false,
        }
    }
}

impl Power {
    fn clamp(&mut self) {
        self.low_percent = self.low_percent.clamp(5, 50);
        self.critical_percent = self.critical_percent.clamp(0, 20);
        if self.critical_percent >= self.low_percent {
            self.critical_percent = self.low_percent.saturating_sub(1);
        }
        self.charge_limit = self.charge_limit.min(100);
        self.battery_idle_scale = self.battery_idle_scale.clamp(10, 100);
    }
}

/// 动画与帧调度：浮层与窗口内部的过渡，以及透传给 niri 的时长。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Motion {
    pub enabled: bool,
    pub fps: u32,
    pub reduce_motion: bool,
    pub durations: MotionDurations,
    pub scheme: MotionScheme,
    pub panel_spring: f64,
    pub panel_damping: f64,
    pub list_lerp: f64,
    pub toast_ms: u32,
    pub niri_window_open: u32,
    pub niri_window_close: u32,
    pub niri_workspace_ms: u32,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            enabled: true,
            fps: 120,
            reduce_motion: false,
            durations: MotionDurations::Standard,
            scheme: MotionScheme::Standard,
            panel_spring: 320.0,
            panel_damping: 0.82,
            list_lerp: 0.28,
            toast_ms: 180,
            niri_window_open: 180,
            niri_window_close: 150,
            niri_workspace_ms: 220,
        }
    }
}

impl Motion {
    fn clamp(&mut self) {
        self.fps = self.fps.clamp(30, 240);
        self.panel_spring = clamp_f64(self.panel_spring, 40.0, 1200.0);
        self.panel_damping = clamp_f64(self.panel_damping, 0.30, 1.0);
        self.list_lerp = clamp_f64(self.list_lerp, 0.02, 1.0);
        self.toast_ms = self.toast_ms.min(1000);
        self.niri_window_open = self.niri_window_open.min(1000);
        self.niri_window_close = self.niri_window_close.min(1000);
        self.niri_workspace_ms = self.niri_workspace_ms.min(1000);
    }

    /// 动画是否真的会跑起来：关掉或要求减弱动效时一律直接切终值。
    pub fn animated(&self) -> bool {
        self.enabled && !self.reduce_motion
    }
}

/// 可安装 / 卸载的内置插件开关。
///
/// 插件是「有独立进程或独立网络请求的可选能力」：输入法常驻一个进程，
/// 天气每次都要联网。做成可装可卸之后，用户不需要的能力就彻底不启动，
/// 既省电，也少一个可能出问题的面。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Plugins {
    /// 输入法插件：开启后由 niri 在会话启动时拉起 `yl-ime`。
    pub ime: bool,
    /// 天气插件：开启后状态栏才会去拉天气。
    pub weather: bool,
    /// 天气城市：空串表示按公网 IP 自动定位；否则固定到该城市。
    pub weather_city: String,
}

impl Default for Plugins {
    fn default() -> Self {
        Self {
            ime: true,
            weather: true,
            weather_city: String::new(),
        }
    }
}

impl Plugins {
    fn clamp(&mut self) {
        // 城市名会拼进请求 URL 的路径里，也会原样写回 TOML：控制字符、
        // 引号、斜杠、问号这类会破坏地址或转义的字符一律剔掉，中文照常保留
        // （`wttr.in` 认 UTF-8，写「北京」比写拼音更准）。
        self.weather_city.retain(|ch| {
            !ch.is_control()
                && !matches!(
                    ch,
                    '/' | '\\' | '?' | '#' | '&' | '%' | '"' | '\'' | '='
                )
        });
        self.weather_city = self.weather_city.trim().to_string();
        // 按字符截断而不是按字节：按字节切会把一个汉字劈成半个，直接 panic。
        if self.weather_city.chars().count() > 64 {
            self.weather_city = self.weather_city.chars().take(64).collect();
        }
    }
}

/// 顶层配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    pub theme: Theme,
    pub wallpaper: Wallpaper,
    pub display: Display,
    pub cursor: Cursor,
    pub bar: Bar,
    pub window: Window,
    pub layout: Layout,
    pub input: Input,
    pub keys: Keys,
    pub term: Term,
    pub notify: Notify,
    pub music: Music,
    pub video: Video,
    pub record: Record,
    pub files: Files,
    pub settings: Settings,
    pub motion: Motion,
    pub idle: Idle,
    pub night: Night,
    pub power: Power,
    pub plugins: Plugins,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            theme: Theme::default(),
            wallpaper: Wallpaper::default(),
            display: Display::default(),
            cursor: Cursor::default(),
            bar: Bar::default(),
            window: Window::default(),
            layout: Layout::default(),
            input: Input::default(),
            keys: Keys::default(),
            term: Term::default(),
            notify: Notify::default(),
            music: Music::default(),
            video: Video::default(),
            record: Record::default(),
            files: Files::default(),
            settings: Settings::default(),
            motion: Motion::default(),
            idle: Idle::default(),
            night: Night::default(),
            power: Power::default(),
            plugins: Plugins::default(),
        }
    }
}

impl Config {
    /// 从 TOML 文本加载，自动完成版本迁移与钳位。
    pub fn from_toml_str(text: &str) -> Result<Self, ConfigError> {
        let mut config: Config = toml::from_str(text)?;
        if config.version > CURRENT_VERSION {
            return Err(ConfigError::TooNew {
                found: config.version,
                current: CURRENT_VERSION,
            });
        }
        config.migrate();
        config.clamp();
        Ok(config)
    }

    /// 序列化为带默认值的 TOML 文本。
    pub fn to_toml_string(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }

    /// 把所有数值字段钳位到合法区间。
    pub fn clamp(&mut self) {
        self.theme.clamp();
        self.wallpaper.clamp();
        self.display.clamp();
        self.cursor.clamp();
        self.bar.clamp();
        self.layout.clamp();
        self.input.clamp();
        self.keys.clamp();
        self.term.clamp();
        self.notify.clamp();
        self.music.clamp();
        self.video.clamp();
        self.record.clamp();
        self.files.clamp();
        self.motion.clamp();
        self.idle.clamp();
        self.night.clamp();
        self.power.clamp();
        self.plugins.clamp();
    }

    fn migrate(&mut self) {
        if self.version < CURRENT_VERSION {
            self.version = CURRENT_VERSION;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let config = Config::default();
        assert_eq!(config.version, CURRENT_VERSION);
        assert_eq!(config.bar.height, 38);
        assert!(config.theme.seeds.is_empty(), "默认应由壁纸自动取色");
        assert_eq!(config.theme.preset, ThemePreset::Auto, "默认跟随壁纸");
        assert_eq!(config.term.backend, TermBackend::YlTerm);
    }

    #[test]
    fn partial_toml_falls_back_to_defaults() {
        let config = Config::from_toml_str("version = 1\n").unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn default_binds_match_the_keys_defaults() {
        let keys = Keys::default();
        // 字段名必须与 `[keys]` 里的键一致，否则设置窗口写回时找不到行。
        let pairs: [(&str, &str); 17] = [
            ("terminal", &keys.terminal),
            ("launcher", &keys.launcher),
            ("clipboard", &keys.clipboard),
            ("quick", &keys.quick),
            ("calendar", &keys.calendar),
            ("files", &keys.files),
            ("settings", &keys.settings),
            ("monitor", &keys.monitor),
            ("note", &keys.note),
            ("pic", &keys.pic),
            ("music", &keys.music),
            ("video", &keys.video),
            ("record", &keys.record),
            ("lock", &keys.lock),
            ("shot_region", &keys.shot_region),
            ("shot_screen", &keys.shot_screen),
            ("doctor", &keys.doctor),
        ];
        for (name, value) in pairs {
            assert_eq!(default_bind(name), Some(value), "{name}");
        }
        assert_eq!(default_bind("nope"), None);
    }

    #[test]
    fn theme_preset_round_trips_through_config() {
        for preset in [
            ThemePreset::Auto,
            ThemePreset::Nord,
            ThemePreset::Catppuccin,
            ThemePreset::Gruvbox,
            ThemePreset::M3,
        ] {
            let text = format!(
                "version = 1\n\n[theme]\npreset = \"{}\"\n",
                preset.name()
            );
            let config = Config::from_toml_str(&text).unwrap();
            assert_eq!(config.theme.preset, preset);
        }
        // 未知预设直接报错，避免拼错名字后静默回落到壁纸取色。
        assert!(Config::from_toml_str(
            "version = 1\n\n[theme]\npreset = \"dracula\"\n"
        )
        .is_err());
    }

    #[test]
    fn wallpaper_source_selects_between_builtin_and_file() {
        // 老配置没有 source 时按内置壁纸处理，不会因为碰巧存在旧文件就换掉桌面。
        let legacy = Config::from_toml_str(
            "version = 1\n\n[wallpaper]\npath = \"/tmp/a.png\"\n",
        )
        .unwrap();
        assert_eq!(legacy.wallpaper.source, WallSource::Builtin);
        assert!(!legacy.wallpaper.uses_file());

        let file = Config::from_toml_str(
            "version = 1\n\n[wallpaper]\nsource = \"file\"\npath = \"/tmp/a.png\"\n",
        )
        .unwrap();
        assert_eq!(file.wallpaper.source, WallSource::File);
        assert!(file.wallpaper.uses_file());

        let builtin = Config::from_toml_str(
            "version = 1\n\n[wallpaper]\nsource = \"builtin\"\ngenerate = \"dune\"\n",
        )
        .unwrap();
        assert!(!builtin.wallpaper.uses_file());
        assert_eq!(builtin.wallpaper.generate_style(), Some(Style::Dune));
    }

    #[test]
    fn toml_roundtrip_is_stable() {
        let original = Config::default();
        let text = original.to_toml_string().unwrap();
        let parsed = Config::from_toml_str(&text).unwrap();
        assert_eq!(parsed, original);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let text = r#"
version = 1

[theme]
surface_tint = 0.0
chroma_boost = 9.0

[bar]
height = 999
bar_alpha = 3.0
font_size = 1

[layout]
column_width = 0.0

[term]
opacity = 0.1
scrollback = 5

[night]
temp = 100
"#;
        let config = Config::from_toml_str(text).unwrap();
        assert_eq!(config.theme.surface_tint, 0.04);
        assert_eq!(config.theme.chroma_boost, 1.40);
        assert_eq!(config.bar.height, 64);
        assert_eq!(config.bar.bar_alpha, 1.0);
        assert_eq!(config.bar.font_size, 8);
        assert_eq!(config.layout.column_width, 0.20);
        assert_eq!(config.term.opacity, 0.30);
        assert_eq!(config.term.scrollback, 100);
        assert_eq!(config.night.temp, 2700);
    }

    #[test]
    fn files_and_motion_defaults_are_documented_values() {
        let config = Config::default();
        assert_eq!(config.files.view, FilesView::Columns);
        assert_eq!(config.files.thumb_limit, 256);
        assert_eq!(config.files.thumb_max_px, 512);
        assert_eq!(config.files.preview_key, "Space");
        assert!(config.files.trash, "默认删除应进回收站");
        assert_eq!(config.settings.apply_mode, ApplyMode::Live);
        assert_eq!(config.motion.fps, 120);
        assert!(config.motion.animated());
    }

    #[test]
    fn files_and_motion_values_are_clamped() {
        let text = r#"
version = 1

[files]
icon_size = 8
thumb_limit = 1
thumb_max_px = 99999
preview_key = ""

[motion]
fps = 999
panel_spring = 0.0
panel_damping = 2.0
list_lerp = 0.0
toast_ms = 5000
"#;
        let config = Config::from_toml_str(text).unwrap();
        assert_eq!(config.files.icon_size, 24);
        assert_eq!(config.files.thumb_limit, 32);
        assert_eq!(config.files.thumb_max_px, 2048);
        assert_eq!(config.files.preview_key, "Space");
        assert_eq!(config.motion.fps, 240);
        assert_eq!(config.motion.panel_spring, 40.0);
        assert_eq!(config.motion.panel_damping, 1.0);
        assert_eq!(config.motion.list_lerp, 0.02);
        assert_eq!(config.motion.toast_ms, 1000);
    }

    #[test]
    fn old_version_is_migrated() {
        let config = Config::from_toml_str("version = 0\n").unwrap();
        assert_eq!(config.version, CURRENT_VERSION);
    }

    #[test]
    fn power_defaults_are_laptop_and_desktop_neutral() {
        let config = Config::default();
        assert_eq!(
            config.power.profile,
            PowerProfile::Auto,
            "默认按硬件自适应"
        );
        assert_eq!(config.power.lid_action, LidAction::Auto);
        assert_eq!(config.power.low_percent, 15);
        assert_eq!(config.power.critical_percent, 5);
        assert_eq!(config.power.critical_action, CriticalAction::Notify);
        assert_eq!(config.power.charge_limit, 0, "默认不限制充电");
        assert!(!config.power.desktop_allow_suspend, "台式机默认不空闲挂起");
    }

    #[test]
    fn power_values_are_clamped() {
        let text = r#"
version = 1

[power]
low_percent = 90
critical_percent = 80
charge_limit = 200
battery_idle_scale = 1
"#;
        let config = Config::from_toml_str(text).unwrap();
        assert_eq!(config.power.low_percent, 50);
        assert_eq!(
            config.power.critical_percent, 20,
            "极低电量阈值先钳到 0..20，再保证低于低电量阈值"
        );
        assert_eq!(config.power.charge_limit, 100);
        assert_eq!(config.power.battery_idle_scale, 10);
    }

    #[test]
    fn power_critical_threshold_never_exceeds_low() {
        let text = r#"
version = 1

[power]
low_percent = 10
critical_percent = 10
"#;
        let config = Config::from_toml_str(text).unwrap();
        assert_eq!(config.power.critical_percent, 9);
        assert!(config.power.critical_percent < config.power.low_percent);
    }

    #[test]
    fn newer_version_is_rejected() {
        let err = Config::from_toml_str("version = 99\n").unwrap_err();
        match err {
            ConfigError::TooNew { found, current } => {
                assert_eq!(found, 99);
                assert_eq!(current, CURRENT_VERSION);
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn enum_names_match_documented_spelling() {
        let text = r#"
version = 1

[bar]
backend = "waybar"
style = "fullbar"
dock = "autohide"

[term]
backend = "alacritty"

[notify]
backend = "fnott"

[wallpaper]
backend = "swww"
transition = "wipe"

[layout]
center_column = "always"
"#;
        let config = Config::from_toml_str(text).unwrap();
        assert_eq!(config.bar.backend, BarBackend::Waybar);
        assert_eq!(config.bar.style, BarStyle::Fullbar);
        assert_eq!(config.bar.dock, DockMode::Autohide);
        assert_eq!(config.term.backend, TermBackend::Alacritty);
        assert_eq!(config.notify.backend, NotifyBackend::Fnott);
        assert_eq!(config.wallpaper.backend, WallBackend::Swww);
        assert_eq!(config.wallpaper.transition, TransitionKind::Wipe);
        assert_eq!(config.layout.center_column, CenterColumn::Always);
    }

    #[test]
    fn invalid_enum_value_is_a_parse_error() {
        let err =
            Config::from_toml_str("version = 1\n[bar]\nbackend = \"nope\"\n")
                .unwrap_err();
        assert!(matches!(err, ConfigError::Parse(_)));
    }
}
