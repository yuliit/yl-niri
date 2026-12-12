//! 与协议细节解耦的 Wayland 抽象类型。
//!
//! 这些类型只在「描述意图」，不涉及协议细节，于是上层组件的布局与事件
//! 处理代码可以脱离合成器单测。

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
            output: None,
        }
    }
}

impl LayerOptions {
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
    /// 用户已连续空闲至少 `seconds` 秒。`seconds` 就是订阅时给出的阈值，
    /// 因此收到这条事件即可直接当作「空闲时长 ≥ seconds」使用，不必自己计时。
    IdleTimeout { seconds: u32 },
    /// 用户恢复活动，空闲计时归零。
    Activity,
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