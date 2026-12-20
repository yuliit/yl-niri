//! 与协议细节解耦的 Wayland 抽象类型。
//!
//! 这些类型只在「描述意图」，不涉及协议细节，于是上层组件的布局与事件
//! 处理代码可以脱离合成器单测。

/// 窗口边缘的缩放方向，定义在 `yl-core` 里以便纯逻辑单测。
pub use yl_core::window::ResizeEdges;

/// layer-shell 的四个层级。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// 壁纸层，永远在最底下。
    Background,
    /// 桌面层，位于普通窗口之下。
    Bottom,
    /// 普通层，与常规窗口同级。
    Top,
    /// 覆盖层，位于所有窗口之上（锁屏、启动器）。
    Overlay,
}

impl Layer {
    /// 小写名字，便于日志与调试输出。
    pub fn name(self) -> &'static str {
        match self {
            Layer::Background => "background",
            Layer::Bottom => "bottom",
            Layer::Top => "top",
            Layer::Overlay => "overlay",
        }
    }
}

/// 贴边锚点。组合使用：`TOP | LEFT` 即左上角。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Anchors {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
}

impl Anchors {
    pub const NONE: Self = Self {
        top: false,
        bottom: false,
        left: false,
        right: false,
    };
    pub const TOP: Self = Self {
        top: true,
        ..Self::NONE
    };
    pub const BOTTOM: Self = Self {
        bottom: true,
        ..Self::NONE
    };
    pub const LEFT: Self = Self {
        left: true,
        ..Self::NONE
    };
    pub const RIGHT: Self = Self {
        right: true,
        ..Self::NONE
    };

    /// 水平拉满：左右都锚。
    pub const HORIZONTAL: Self = Self {
        left: true,
        right: true,
        top: false,
        bottom: false,
    };

    /// 垂直拉满：上下都锚。
    pub const VERTICAL: Self = Self {
        top: true,
        bottom: true,
        left: false,
        right: false,
    };

    /// 四边全锚（全屏铺满）。
    pub const ALL: Self = Self {
        top: true,
        bottom: true,
        left: true,
        right: true,
    };

    /// 追加一个方向。
    pub fn with(mut self, other: Anchors) -> Self {
        self.top |= other.top;
        self.bottom |= other.bottom;
        self.left |= other.left;
        self.right |= other.right;
        self
    }

    /// 是否水平方向被拉伸。
    pub fn stretches_horizontally(&self) -> bool {
        self.left && self.right
    }

    /// 是否垂直方向被拉伸。
    pub fn stretches_vertically(&self) -> bool {
        self.top && self.bottom
    }
}

/// 四边外边距，单位是逻辑像素。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Margin {
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub left: i32,
}

impl Margin {
    pub const fn all(value: i32) -> Self {
        Self {
            top: value,
            right: value,
            bottom: value,
            left: value,
        }
    }

    pub const fn new(top: i32, right: i32, bottom: i32, left: i32) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
        }
    }
}

/// 键盘交互级别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keyboard {
    /// 不接收键盘。
    None,
    /// 需要时抓取（点击后获得焦点）。
    OnDemand,
    /// 独占键盘（启动器、锁屏）。
    Exclusive,
}

/// 创建一个 layer 表面的参数。
#[derive(Clone, Debug)]
pub struct LayerOptions {
    pub layer: Layer,
    pub anchors: Anchors,
    /// 宽度，0 表示由合成器按锚点拉伸。
    pub width: u32,
    /// 高度，0 表示由合成器按锚点拉伸。
    pub height: u32,
    pub margin: Margin,
    /// 是否预留空间（状态栏要让 niri 把工作区让出来）。
    pub exclusive: bool,
    /// 预留的工作区高度，0 表示等于表面高度。
    ///
    /// 表面比可见部分大时用得上：Dock 顶部留了一圈透明区域给悬停图标
    /// 放大，那部分不该让 niri 把工作区也往上缩。
    pub reserved: u32,
    pub keyboard: Keyboard,
    /// 命名空间，合成器日志里能看到，也用于规则匹配。
    pub namespace: String,
    /// 绑定到第几个 output；`None` 表示默认输出。
    pub output: Option<usize>,
}

impl Default for LayerOptions {
    fn default() -> Self {
        Self {
            layer: Layer::Top,
            anchors: Anchors::NONE,
            width: 0,
            height: 0,
            margin: Margin::default(),
            exclusive: false,
            keyboard: Keyboard::None,
            namespace: String::from("yl"),
            reserved: 0,
            output: None,
        }
    }
}

impl LayerOptions {
    /// 覆盖键盘交互级别。
    ///
    /// 默认值是按「窗口是什么」定死的（启动器独占、状态栏不碰键盘），
    /// 但同一个浮层会切换视图：需要打字的视图独占键盘，只靠鼠标操作的
    /// 视图改成按需抓取，这样点到别处键盘焦点会回到窗口，浮层收到
    /// `Leave` 就能自己收起。
    pub fn with_keyboard(mut self, keyboard: Keyboard) -> Self {
        self.keyboard = keyboard;
        self
    }

    /// 覆盖预留的工作区高度。
    ///
    /// 默认预留的就是整个表面，但表面可以比可见内容大——多出来的透明
    /// 部分是给动画留的空间，不该算进工作区。
    pub fn with_reserved(mut self, reserved: u32) -> Self {
        self.reserved = reserved;
        self
    }

    /// 顶栏：贴顶、左右拉满、固定高度、预留空间。
    pub fn top_bar(height: u32, margin_top: i32, margin_side: i32) -> Self {
        Self {
            layer: Layer::Top,
            anchors: Anchors::TOP.with(Anchors::HORIZONTAL),
            width: 0,
            height,
            margin: Margin::new(margin_top, margin_side, 0, margin_side),
            exclusive: true,
            keyboard: Keyboard::None,
            namespace: String::from("yl-bar"),
            reserved: 0,
            output: None,
        }
    }

    /// 壁纸：四边全锚、铺满、不预留、置于最底层。
    pub fn wallpaper() -> Self {
        Self {
            layer: Layer::Background,
            anchors: Anchors::ALL,
            width: 0,
            height: 0,
            margin: Margin::default(),
            exclusive: false,
            keyboard: Keyboard::None,
            namespace: String::from("yl-wall"),
            reserved: 0,
            output: None,
        }
    }

    /// 通知卡片：右上角、固定宽度、自上而下堆叠。
    pub fn notification(width: u32, margin: i32) -> Self {
        Self {
            layer: Layer::Overlay,
            anchors: Anchors::TOP.with(Anchors::RIGHT),
            width,
            height: 0,
            margin: Margin::new(margin, margin, 0, 0),
            exclusive: false,
            keyboard: Keyboard::None,
            namespace: String::from("yl-notify"),
            reserved: 0,
            output: None,
        }
    }

    /// 底部应用栏：贴底、水平居中、固定尺寸、预留底部空间。
    ///
    /// 只锚定 `BOTTOM` 不锚左右：layer-shell 规定这种情况由合成器水平居中，
    /// 于是 Dock 的宽度只由图标数量决定，换显示器不用重算位置。预留空间是
    /// 刻意的——最大化窗口会停在 Dock 上方，不会把这一条整片盖住。
    pub fn dock(width: u32, height: u32, margin_bottom: i32) -> Self {
        Self {
            layer: Layer::Top,
            anchors: Anchors::BOTTOM,
            width,
            height,
            margin: Margin::new(0, 0, margin_bottom, 0),
            exclusive: true,
            keyboard: Keyboard::None,
            namespace: String::from("yl-dock"),
            reserved: 0,
            output: None,
        }
    }

    /// 自动隐藏的底部应用栏：位置与 [`dock`](Self::dock) 相同，但不预留
    /// 空间——表面只在指针扫到屏幕底边时才存在，收起后窗口可以盖到最底。
    pub fn dock_autohide(width: u32, height: u32, margin_bottom: i32) -> Self {
        Self {
            exclusive: false,
            ..Self::dock(width, height, margin_bottom)
        }
    }

    /// Dock 的底部热区：贴底拉满宽度的一条细带，只用来接指针事件。
    ///
    /// 收起状态下 Dock 表面并不存在，没有地方接收「鼠标扫到底边」这件事；
    /// 这条透明细带就是那块始终在场的感应区。高度只有几像素，铺满宽度，
    /// 不预留空间，因此不影响窗口布局。
    pub fn dock_hot_zone(height: u32) -> Self {
        Self {
            layer: Layer::Top,
            anchors: Anchors::BOTTOM.with(Anchors::HORIZONTAL),
            width: 0,
            height,
            margin: Margin::default(),
            exclusive: false,
            keyboard: Keyboard::None,
            namespace: String::from("yl-dock-hot"),
            reserved: 0,
            output: None,
        }
    }

    /// 居中浮层：启动器、快捷设置这类需要键盘输入的临时窗口。
    ///
    /// 四边都不锚定，合成器会把表面摆到屏幕中央；键盘设为独占，
    /// 否则点开启动器后打字会落到底下的窗口里。
    pub fn panel(width: u32, height: u32) -> Self {
        Self {
            layer: Layer::Overlay,
            anchors: Anchors::NONE,
            width,
            height,
            margin: Margin::default(),
            exclusive: false,
            keyboard: Keyboard::Exclusive,
            namespace: String::from("yl-panel"),
            reserved: 0,
            output: None,
        }
    }

    /// 贴边弹出的浮层：右上角锚定，由调用方给出距顶、距右的距离。
    ///
    /// 锚点取右上角而不是左上角，是因为状态栏的图标都排在右边；浮层右边缘
    /// 对齐被点击的图标，点哪个就从哪个下面掉出来——M3 菜单的锚点跟随触发
    /// 它的控件，缩放原点也落在那个角上。
    pub fn panel_at(
        width: u32,
        height: u32,
        margin_right: i32,
        margin_top: i32,
    ) -> Self {
        Self {
            layer: Layer::Overlay,
            anchors: Anchors::TOP.with(Anchors::RIGHT),
            width,
            height,
            margin: Margin::new(margin_top, margin_right, 0, 0),
            exclusive: false,
            keyboard: Keyboard::Exclusive,
            namespace: String::from("yl-panel"),
            reserved: 0,
            output: None,
        }
    }

    /// 贴边弹出的浮层：左上角锚定，由调用方给出距顶、距左的距离。
    ///
    /// 与 [`panel_at`](Self::panel_at) 只差对齐的那条边：开始菜单从左上角
    /// 的标题下面掉出来，左缘必须对齐标题，右缘对齐会把它推到屏幕中间。
    pub fn panel_at_left(
        width: u32,
        height: u32,
        margin_left: i32,
        margin_top: i32,
    ) -> Self {
        Self {
            layer: Layer::Overlay,
            anchors: Anchors::TOP.with(Anchors::LEFT),
            width,
            height,
            margin: Margin::new(margin_top, 0, 0, margin_left),
            exclusive: false,
            keyboard: Keyboard::Exclusive,
            namespace: String::from("yl-panel"),
            reserved: 0,
            output: None,
        }
    }

    /// 应用托盘浮层：右上角、固定尺寸、挂在状态栏下方。
    ///
    /// 键盘级别与 [`panel_at`](Self::panel_at) 一致，都是 `Exclusive`：
    /// M3 菜单一出现就拿走键盘焦点，于是「焦点被拿走」只可能是用户点了
    /// 别的窗口，浮层据此收起；按需抓取做不到这一点——
    /// 合成器会在映射阶段自行重分配焦点，浮层刚出现就收到一条 `FocusLost`，
    /// 看起来就是闪一下没了。
    pub fn tray_flyout(
        width: u32,
        height: u32,
        margin_right: i32,
        margin_top: i32,
    ) -> Self {
        Self {
            layer: Layer::Overlay,
            anchors: Anchors::TOP.with(Anchors::RIGHT),
            width,
            height,
            margin: Margin::new(margin_top, margin_right, 0, 0),
            exclusive: false,
            keyboard: Keyboard::Exclusive,
            namespace: String::from("yl-bar-tray"),
            reserved: 0,
            output: None,
        }
    }

    /// 终端窗口：与普通窗口同级，居中，独占键盘。
    pub fn terminal(width: u32, height: u32) -> Self {
        Self {
            layer: Layer::Top,
            anchors: Anchors::NONE,
            width,
            height,
            margin: Margin::default(),
            exclusive: false,
            keyboard: Keyboard::Exclusive,
            namespace: String::from("yl-term"),
            reserved: 0,
            output: None,
        }
    }

    /// 锁屏：覆盖层铺满全屏、独占键盘。
    pub fn lock_screen() -> Self {
        Self {
            layer: Layer::Overlay,
            anchors: Anchors::ALL,
            width: 0,
            height: 0,
            margin: Margin::default(),
            exclusive: false,
            keyboard: Keyboard::Exclusive,
            namespace: String::from("yl-lock"),
            reserved: 0,
            output: None,
        }
    }
}

/// 创建一个普通窗口（`xdg_toplevel`）的参数。
///
/// 与 [`LayerOptions`] 的区别在于角色：layer 表面由客户端自己决定位置与层级，
/// 合成器不会去管理它；普通窗口则由合成器当作一个「应用窗口」对待，会被
/// 平铺、聚焦、切换、记进任务列表，也可能被用户直接关掉。
#[derive(Clone, Debug)]
pub struct WindowOptions {
    /// 窗口标题，合成器在概览与任务列表里显示。
    pub title: String,
    /// 应用标识，形如 `yl-term`。合成器按它匹配窗口规则。
    pub app_id: String,
    /// 初始尺寸。平铺合成器可能忽略它，由布局决定实际大小。
    pub width: u32,
    /// 初始高度，同上。
    pub height: u32,
    /// 最小尺寸，`(0, 0)` 表示不限制。
    pub min_size: (u32, u32),
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self {
            title: String::from("yl"),
            app_id: String::from("yl"),
            width: 800,
            height: 600,
            min_size: (0, 0),
        }
    }
}

impl WindowOptions {
    /// 终端窗口：标题与应用标识都固定，最小尺寸保证至少能摆下几列文字。
    pub fn terminal(width: u32, height: u32) -> Self {
        Self {
            title: String::from("终端"),
            app_id: String::from("yl-term"),
            width,
            height,
            min_size: (160, 96),
        }
    }

    /// 一般应用窗口：文件管理器、设置、编辑器这类普通窗口共用。
    ///
    /// 标题随目录/文档变化，因此由调用方传入；`app_id` 决定合成器的窗口规则，
    /// 必须与二进制同名，`yl render` 生成的圆角与阴影规则才能匹配上。
    pub fn app(app_id: &str, title: &str, width: u32, height: u32) -> Self {
        Self {
            title: title.to_string(),
            app_id: app_id.to_string(),
            width,
            height,
            min_size: (320, 240),
        }
    }
}

/// 表面句柄，由 [`crate::App`] 分配。
pub type SurfaceId = u32;

/// 一个 output 的可读信息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputInfo {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub scale: i32,
}

impl Default for OutputInfo {
    fn default() -> Self {
        Self {
            name: String::new(),
            width: 0,
            height: 0,
            scale: 1,
        }
    }
}

/// 一个工作区的可读信息。
///
/// 由 `ext-workspace-v1` 的 `ext_workspace_handle_v1` 事件累积而来，只在
/// `done` 时整体下发一次，因此上层拿到的永远是一致快照。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceInfo {
    /// 合成器给出的稳定标识，点选工作区时用它回传。
    pub id: String,
    /// 显示名，通常就是序号。
    pub name: String,
    /// 是否处于激活状态（用户正看着它）。
    pub active: bool,
    /// 是否请求注意（窗口紧急）。
    pub urgent: bool,
    /// 是否被隐藏（例如在别的 output 上）。
    pub hidden: bool,
    /// 合成器是否允许客户端激活它；不允许时不该画成可点。
    pub can_activate: bool,
    /// 排序位置的第一轴（网格的 x）：优先用合成器给的坐标，没有时退回序号名。
    pub position: i32,
    /// 排序位置的第二轴（网格的 y）。niri 的工作区是竖排的，只比 x 会把
    /// 上下两行判成同一个位置，于是胶囊按对象号乱序。
    pub position_y: i32,
    /// 本次连接内的稳定标识，取自 wayland 对象号。
    ///
    /// 不能依赖协议里的 `id` 事件：合成器只在较高版本才下发它，niri 在
    /// 版本 1 下根本不发，所有工作区的 `id` 都会是空串。回传对象号既能
    /// 精确定位到那个工作区，也不受版本影响。
    pub serial: u32,
}

/// 指针按键的抽象值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    Left,
    Middle,
    Right,
    Other(u32),
}

impl PointerButton {
    /// 由 Linux evdev 键值换算。
    pub fn from_linux(code: u32) -> Self {
        match code {
            0x110 => PointerButton::Left,
            0x111 => PointerButton::Right,
            0x112 => PointerButton::Middle,
            other => PointerButton::Other(other),
        }
    }
}

/// 输入事件。坐标是相对表面左上角的逻辑像素。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    PointerEnter {
        x: f64,
        y: f64,
    },
    PointerLeave,
    PointerMotion {
        x: f64,
        y: f64,
    },
    PointerButton {
        button: PointerButton,
        pressed: bool,
        x: f64,
        y: f64,
    },
    PointerAxis {
        value: f64,
    },
    Key {
        code: u32,
        pressed: bool,
    },
    Modifiers {
        depressed: u32,
        locked: u32,
        group: u32,
    },
}

/// 应用层收到的事件。
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// 连接完成、全局对象收集完毕。
    Ready,
    /// output 列表或尺寸发生变化。
    OutputsChanged,
    /// 表面被合成器配置了尺寸，可以开始绘制。
    Configured {
        id: SurfaceId,
        width: u32,
        height: u32,
    },
    /// 表面应当关闭。
    ///
    /// 两种来源共用这一条事件：layer 表面被合成器关闭（例如 output 拔出），
    /// 以及普通窗口被用户点了关闭按钮。上层一律按「结束这个界面」处理。
    Closed { id: SurfaceId },
    /// 会话锁已被合成器确认生效，此时整屏内容已不再可见。
    Locked,
    /// 合成器结束了本次会话锁，客户端应销毁锁对象并退出。
    LockFinished,
    /// 某个表面上的输入。
    Input { id: SurfaceId, event: InputEvent },
    /// 键盘焦点交给某个表面了。
    ///
    /// 浮层类界面靠它确认「我现在真的握着键盘」：只有握过焦点，随后的
    /// [`Event::FocusLost`] 才是用户点了别处；表面映射阶段合成器重分配
    /// 焦点产生的那条 `FocusLost` 与用户操作无关。
    FocusGained { id: SurfaceId },
    /// 键盘焦点被别的表面抢走了。
    ///
    /// 浮层类界面（面板、快捷设置）靠这条事件实现「点到别处就收起」：
    /// 独占键盘的 layer 一丢焦点，就说明用户已经去操作别的窗口了。
    FocusLost { id: SurfaceId },
    /// 用户已连续空闲至少 `seconds` 秒。`seconds` 就是订阅时给出的阈值，
    /// 因此收到这条事件即可直接当作「空闲时长 ≥ seconds」使用，不必自己计时。
    IdleTimeout { seconds: u32 },
    /// 用户恢复活动，空闲计时归零。
    Activity,
    /// 工作区列表或状态发生变化。
    WorkspacesChanged { workspaces: Vec<WorkspaceInfo> },
    /// 表面上一帧已经被合成器显示出去了，现在可以画下一帧。
    ///
    /// 组件提交一帧后，Wayland 层会自动登记 `wl_surface.frame` 回调，合成器
    /// 在下次开始合成前把它触发成这条事件。动画因此天然与上屏节拍对齐，
    /// 不必自己按 16 ms 去猜刷新率；固定定时器要么比刷新慢（掉帧），要么
    /// 比刷新快（同一格画两遍）。
    ///
    /// 表面被完全遮挡时合成器不会再发回调，所以组件仍需保留一个兜底超时。
    Frame { id: SurfaceId },
}

/// Wayland 层的错误。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("连接 Wayland 失败：{0}")]
    Connect(String),
    #[error("合成器缺少必需的全局对象：{0}")]
    MissingGlobal(&'static str),
    #[error("协议调用失败：{0}")]
    Protocol(String),
    #[error("I/O 失败：{0}")]
    Io(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_combine() {
        let corner = Anchors::TOP.with(Anchors::LEFT);
        assert!(corner.top && corner.left && !corner.right);
        assert!(!corner.stretches_horizontally());
        assert!(Anchors::HORIZONTAL.stretches_horizontally());
        assert!(Anchors::ALL.stretches_vertically());
    }

    #[test]
    fn top_bar_options_reserve_space() {
        let options = LayerOptions::top_bar(38, 8, 12);
        assert!(options.exclusive);
        assert_eq!(options.margin.top, 8);
        assert_eq!(options.margin.left, 12);
        assert!(options.anchors.stretches_horizontally());
        assert_eq!(options.height, 38);
    }

    #[test]
    fn dock_options_hang_at_bottom() {
        let options = LayerOptions::dock(454, 78, 8);
        assert!(options.exclusive);
        assert!(options.anchors.bottom);
        assert!(!options.anchors.left && !options.anchors.right);
        assert!(!options.anchors.stretches_horizontally());
        assert_eq!(options.margin.bottom, 8);
        assert_eq!(options.width, 454);
        assert_eq!(options.height, 78);
    }

    #[test]
    fn dock_autohide_reserves_no_space() {
        let options = LayerOptions::dock_autohide(454, 76, 8);
        assert!(!options.exclusive);
        assert!(options.anchors.bottom);
        assert_eq!(options.margin.bottom, 8);
    }

    #[test]
    fn dock_hot_zone_stretches_along_the_bottom_edge() {
        let options = LayerOptions::dock_hot_zone(4);
        assert!(!options.exclusive);
        assert!(options.anchors.bottom);
        assert!(options.anchors.left && options.anchors.right);
        assert!(options.anchors.stretches_horizontally());
        assert_eq!(options.width, 0);
        assert_eq!(options.height, 4);
    }

    #[test]
    fn anchored_panel_sticks_to_the_top_right() {
        let options = LayerOptions::panel_at(644, 520, 24, 52);
        assert!(options.anchors.top);
        assert!(options.anchors.right);
        assert!(!options.anchors.stretches_horizontally());
        assert_eq!(options.margin.top, 52);
        assert_eq!(options.margin.right, 24);
        assert_eq!(options.width, 644);
    }

    #[test]
    fn pointer_button_mapping() {
        assert_eq!(PointerButton::from_linux(0x110), PointerButton::Left);
        assert_eq!(PointerButton::from_linux(0x111), PointerButton::Right);
        assert_eq!(PointerButton::from_linux(0x112), PointerButton::Middle);
        assert_eq!(PointerButton::from_linux(7), PointerButton::Other(7));
    }

    #[test]
    fn layer_names_are_stable() {
        assert_eq!(Layer::Background.name(), "background");
        assert_eq!(Layer::Overlay.name(), "overlay");
    }
}
