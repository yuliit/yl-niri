//! 页面与行模型。
//!
//! 每一行描述「`config.toml` 里的哪个键、用什么控件改、显示成什么中文」。
//! 读值与写值都只依赖配置文件文本，因此这一层可以完全脱离图形环境单测。

use yl_core::toml_patch;

/// 页面图标。用枚举而不是函数指针，`static` 表才可能被 `const` 构造。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageIcon {
    Theme,
    Wallpaper,
    Bar,
    Layout,
    Display,
    Input,
    Term,
    Notify,
    /// 快捷键：键盘墨迹。
    Keys,
    Motion,
    Idle,
    Night,
    Power,
    /// 硬件：柱状图，系统与硬件这一组用它。
    Hardware,
    Files,
    Apps,
    User,
    Settings,
    About,
    /// 插件：拼图块，侧栏「插件」这一组用它。
    Plugin,
}

/// 一行的控件类型。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// 布尔开关。
    Toggle,
    /// 开关：界面上是滑块，落盘却是一个非布尔的字面量。
    ///
    /// 用于「一个开关控制多值键」的场景，例如 `bar.dock`：开写 `on`
    /// （`always`），关写 `off`（`hidden`）；读的时候只要不是 `off`
    /// 就算开，`autohide` 之类的中间态因此不会被误判成关。
    Switch { on: &'static str, off: &'static str },
    /// 整数滑块。
    Int { min: i64, max: i64, step: i64 },
    /// 浮点滑块。
    Float {
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
    },
    /// 多选一：点击展开下拉菜单任选一项，左右方向键仍可逐个循环。
    Choice {
        options: &'static [&'static str],
        labels: &'static [&'static str],
    },
    /// 只读展示 + 点击执行动作（例如打开图片选择器）。
    Action,
    /// 快捷键：点一下进入捕获，随后按下的组合键直接写回。
    ///
    /// 落盘的是 niri 键位写法（`Mod+Alt+D`），配置里没写这个键时展示默认
    /// 键位——缺省即「默认值正在生效」，界面上不该显示成空白。
    Key,
}

/// 一行设置。
#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub section: &'static str,
    pub key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub kind: Kind,
}

/// 一页设置。
#[derive(Clone, Copy, Debug)]
pub struct Page {
    pub id: &'static str,
    pub title: &'static str,
    pub icon: PageIcon,
    /// 侧栏第二行的说明，交代这一页管什么。
    pub hint: &'static str,
    pub rows: &'static [Row],
}

/// 画廊里可选的内置风格，顺序与 `wallgen::Style::ALL` 一致。
pub static STYLE_OPTIONS: [&str; 6] =
    ["aurora", "dusk", "dune", "mist", "beach", "rivernight"];

/// 画廊磁贴上的中文名，与 [`STYLE_OPTIONS`] 一一对应。
pub static STYLE_LABELS: [&str; 6] =
    ["极光", "暮色", "沙丘", "雾林", "沙滩", "月河"];

/// 画廊里某张缩略图对应的配置字面量。
pub fn style_option(index: usize) -> Option<&'static str> {
    STYLE_OPTIONS.get(index).copied()
}

/// 当前配置里的风格在画廊里的下标；`"none"` 或非法值返回 `None`。
pub fn style_index(style: &str) -> Option<usize> {
    let style = style.trim();
    // 旧配置里存的是 `deepsea`，迁移到新的 `beach` 字面量。
    let style = if style == "deepsea" { "beach" } else { style };
    STYLE_OPTIONS.iter().position(|option| *option == style)
}

/// 读出来的值。
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Number(f64),
    Choice {
        index: usize,
    },
    /// 文本值，用于只读展示（例如当前壁纸路径）。
    Text(String),
}

impl Value {
    /// 用于状态栏与滑块的显示文本。
    pub fn text(&self, kind: Kind) -> String {
        match (self, kind) {
            (Value::Bool(on), _) => {
                if *on {
                    "开".to_string()
                } else {
                    "关".to_string()
                }
            }
            (Value::Number(value), Kind::Int { .. }) => {
                format!("{}", *value as i64)
            }
            (Value::Number(value), Kind::Float { decimals, .. }) => {
                format!("{value:.decimals$}")
            }
            (Value::Choice { index }, Kind::Choice { labels, .. }) => {
                labels.get(*index).copied().unwrap_or("—").to_string()
            }
            (Value::Text(text), _) => text.clone(),
            (Value::Number(value), _) => format!("{value}"),
            (Value::Choice { index }, _) => index.to_string(),
        }
    }

    /// 归一化到 0..=1，供滑块绘制使用。
    pub fn ratio(&self, kind: Kind) -> f32 {
        let Value::Number(value) = *self else {
            return 0.0;
        };
        match kind {
            Kind::Int { min, max, .. } => {
                let span = (max - min).max(1) as f64;
                ((value - min as f64) / span).clamp(0.0, 1.0) as f32
            }
            Kind::Float { min, max, .. } => {
                let span = (max - min).max(f64::EPSILON);
                ((value - min) / span).clamp(0.0, 1.0) as f32
            }
            _ => 0.0,
        }
    }
}

/// 从配置文件文本里读一行的当前值。
pub fn read(text: &str, row: &Row) -> Value {
    let raw = toml_patch::get_raw(text, row.section, row.key);
    match row.kind {
        Kind::Toggle => Value::Bool(raw.as_deref() == Some("true")),
        Kind::Switch { off, .. } => Value::Bool(raw.as_deref() != Some(off)),
        Kind::Int { min, .. } => {
            let value = raw.and_then(|v| v.parse::<i64>().ok()).unwrap_or(min);
            Value::Number(value as f64)
        }
        Kind::Float { min, .. } => {
            let value = raw.and_then(|v| v.parse::<f64>().ok()).unwrap_or(min);
            Value::Number(value)
        }
        Kind::Choice { options, .. } => {
            let index = raw
                .and_then(|value| {
                    options.iter().position(|option| *option == value)
                })
                .unwrap_or(0);
            Value::Choice { index }
        }
        Kind::Action => Value::Text(raw.unwrap_or_default()),
        // 配置里没写这个键时默认键位仍然生效，界面上就该显示它。
        Kind::Key => {
            let bind = raw
                .or_else(|| {
                    yl_core::config::default_bind(row.key).map(str::to_string)
                })
                .unwrap_or_default();
            Value::Text(bind)
        }
    }
}

/// 把一行的新值写回配置文本。
pub fn apply(text: &str, row: &Row, value: &Value) -> String {
    match (row.kind, value) {
        (Kind::Toggle, Value::Bool(on)) => {
            toml_patch::set_bool(text, row.section, row.key, *on)
        }
        (Kind::Switch { on, off }, Value::Bool(enabled)) => {
            let literal = if *enabled { on } else { off };
            toml_patch::set_str(text, row.section, row.key, literal)
        }
        (Kind::Int { min, max, .. }, Value::Number(number)) => {
            let clamped = (*number as i64).clamp(min, max);
            toml_patch::set_int(text, row.section, row.key, clamped)
        }
        (Kind::Float { min, max, .. }, Value::Number(number)) => {
            let clamped = number.clamp(min, max);
            toml_patch::set_float(text, row.section, row.key, clamped)
        }
        (Kind::Choice { options, .. }, Value::Choice { index }) => {
            let option = options.get(*index).copied().unwrap_or(options[0]);
            toml_patch::set_str(text, row.section, row.key, option)
        }
        (Kind::Key, Value::Text(bind)) => {
            toml_patch::set_str(text, row.section, row.key, bind.trim())
        }
        _ => text.to_string(),
    }
}

/// 点击开关：翻转。
pub fn toggle(value: &Value) -> Value {
    match value {
        Value::Bool(on) => Value::Bool(!on),
        other => other.clone(),
    }
}

/// 多选行按左右方向键：循环到下一个选项。
pub fn cycle(value: &Value, kind: Kind) -> Value {
    match (value, kind) {
        (Value::Choice { index }, Kind::Choice { options, .. }) => {
            Value::Choice {
                index: (index + 1) % options.len().max(1),
            }
        }
        (other, _) => other.clone(),
    }
}

/// 点击滑块轨道：按位置换算成新值。
pub fn from_ratio(kind: Kind, ratio: f32) -> Value {
    let ratio = ratio.clamp(0.0, 1.0) as f64;
    match kind {
        Kind::Int { min, max, step } => {
            let span = (max - min) as f64;
            let raw = min as f64 + span * ratio;
            let stepped = ((raw / step as f64).round() * step as f64) as i64;
            Value::Number(stepped.clamp(min, max) as f64)
        }
        Kind::Float { min, max, step, .. } => {
            let span = max - min;
            let raw = min + span * ratio;
            let stepped = ((raw / step).round() * step).clamp(min, max);
            Value::Number(stepped)
        }
        _ => Value::Number(0.0),
    }
}

/// 键盘微调：`direction` 为 +1 / -1。
pub fn nudge(kind: Kind, value: &Value, direction: i64) -> Value {
    let Value::Number(current) = *value else {
        return value.clone();
    };
    match kind {
        Kind::Int { min, max, step } => {
            let next = (current as i64 + step * direction).clamp(min, max);
            Value::Number(next as f64)
        }
        Kind::Float { min, max, step, .. } => {
            let next = (current + step * direction as f64).clamp(min, max);
            Value::Number(next)
        }
        _ => value.clone(),
    }
}

/// 天气城市选项：第一项是空串，表示「自动定位」——空串写回配置就是让
/// `wttr.in` 按公网 IP 猜，和没设置过完全一样。
///
/// 后面的城市名直接用中文：`wttr.in` 认 UTF-8 路径，写「北京」比拼音更准。
/// 这里只列常见城市，够不到的写在 `config.toml` 的 `[plugins] weather_city`
/// 里也一样生效。
pub const WEATHER_CITIES: &[&str] = &[
    "", "北京", "上海", "广州", "深圳", "杭州", "南京", "苏州", "成都", "重庆",
    "武汉", "西安", "天津",
];

/// 与 [`WEATHER_CITIES`] 一一对应的显示文案。空串那项不能显示成空白。
pub const WEATHER_CITY_LABELS: &[&str] = &[
    "自动定位",
    "北京",
    "上海",
    "广州",
    "深圳",
    "杭州",
    "南京",
    "苏州",
    "成都",
    "重庆",
    "武汉",
    "西安",
    "天津",
];

/// 所有页面。顺序即侧栏顺序。
pub static PAGES: &[Page] = &[
    Page {
        id: "appearance",
        title: "外观",
        icon: PageIcon::Theme,
        hint: "主题模式、配色、材质与透明度",
        rows: &[
            Row {
                section: "theme",
                key: "mode",
                label: "主题模式",
                hint: "auto 会跟随壁纸亮度自动切换深浅色",
                kind: Kind::Choice {
                    options: &["auto", "dark", "light"],
                    labels: &["跟随壁纸", "深色", "浅色"],
                },
            },
            Row {
                section: "theme",
                key: "preset",
                label: "主题预设",
                hint: "固定配色方案；跟随壁纸时按壁纸自动取色",
                kind: Kind::Choice {
                    options: &["auto", "nord", "catppuccin", "gruvbox", "m3"],
                    labels: &[
                        "跟随壁纸",
                        "Nord",
                        "Catppuccin",
                        "Gruvbox",
                        "Material 3",
                    ],
                },
            },
            Row {
                section: "theme",
                key: "chroma_boost",
                label: "色彩浓度",
                hint: "调高会让主色更鲜艳，调低更接近灰阶",
                kind: Kind::Float {
                    min: 0.60,
                    max: 1.40,
                    step: 0.05,
                    decimals: 2,
                },
            },
            Row {
                section: "theme",
                key: "surface_tint",
                label: "表面着色",
                hint: "背景色混入主色的比例",
                kind: Kind::Float {
                    min: 0.04,
                    max: 0.45,
                    step: 0.01,
                    decimals: 2,
                },
            },
            Row {
                section: "bar",
                key: "surface",
                label: "材质",
                hint: "玻璃：半透明容器色；色调：升一档色调；实心：纯色。三档都受下面的透明度控制",
                kind: Kind::Choice {
                    options: &["glass", "tonal", "solid"],
                    labels: &["玻璃", "色调", "实心"],
                },
            },
            Row {
                section: "bar",
                key: "bar_alpha",
                label: "全局透明度",
                hint: "所有窗口、栏、浮层与 Dock 共用；0 全透、1 不透明",
                kind: Kind::Float {
                    min: 0.0,
                    max: 1.0,
                    step: 0.02,
                    decimals: 2,
                },
            },
        ],
    },
    Page {
        id: "wallpaper",
        title: "壁纸",
        icon: PageIcon::Wallpaper,
        hint: "内置风格与本地图片",
        rows: &[
            Row {
                section: "wallpaper",
                key: "source",
                label: "壁纸来源",
                hint: "内置风格，或本地图片文件",
                kind: Kind::Choice {
                    options: &["builtin", "file"],
                    labels: &["内置壁纸", "图片文件"],
                },
            },
            Row {
                section: "wallpaper",
                key: "generate",
                label: "内置风格",
                hint: "也可直接点上方画廊切换",
                kind: Kind::Choice {
                    options: &STYLE_OPTIONS,
                    labels: &STYLE_LABELS,
                },
            },
            Row {
                section: "wallpaper",
                key: "path",
                label: "图片文件",
                hint: "点击浏览本地图片",
                kind: Kind::Action,
            },
            Row {
                section: "wallpaper",
                key: "auto_rotate",
                label: "自动轮播",
                hint: "按间隔在壁纸目录里循环切换",
                kind: Kind::Toggle,
            },
            Row {
                section: "wallpaper",
                key: "rotate_minutes",
                label: "轮播间隔",
                hint: "单位：分钟",
                kind: Kind::Int {
                    min: 1,
                    max: 1440,
                    step: 5,
                },
            },
            Row {
                section: "wallpaper",
                key: "rotate_order",
                label: "轮播顺序",
                hint: "name 按文件名，random 随机",
                kind: Kind::Choice {
                    options: &["name", "random"],
                    labels: &["按文件名", "随机"],
                },
            },
            Row {
                section: "wallpaper",
                key: "transition",
                label: "切换动画",
                hint: "切换壁纸时的过渡方式",
                kind: Kind::Choice {
                    options: &["none", "fade", "wipe"],
                    labels: &["无", "淡入", "擦除"],
                },
            },
            Row {
                section: "wallpaper",
                key: "transition_ms",
                label: "动画时长",
                hint: "单位：毫秒",
                kind: Kind::Int {
                    min: 0,
                    max: 2000,
                    step: 50,
                },
            },
        ],
    },
    Page {
        id: "layout",
        title: "布局",
        icon: PageIcon::Layout,
        hint: "窗口间隙、圆角与列宽",
        rows: &[
            Row {
                section: "layout",
                key: "gaps",
                label: "窗口间隙",
                hint: "窗口与屏幕、窗口之间的间距",
                kind: Kind::Int {
                    min: 0,
                    max: 64,
                    step: 2,
                },
            },
            Row {
                section: "layout",
                key: "radius",
                label: "窗口圆角",
                hint: "单位：逻辑像素",
                kind: Kind::Int {
                    min: 0,
                    max: 48,
                    step: 2,
                },
            },
            Row {
                section: "layout",
                key: "column_width",
                label: "默认列宽",
                hint: "占屏幕宽度的比例",
                kind: Kind::Float {
                    min: 0.20,
                    max: 1.0,
                    step: 0.05,
                    decimals: 2,
                },
            },
            Row {
                section: "layout",
                key: "center_column",
                label: "居中列",
                hint: "单列时是否居中显示",
                kind: Kind::Choice {
                    options: &["never", "overflow", "always"],
                    labels: &["从不", "溢出时", "总是"],
                },
            },
            Row {
                section: "layout",
                key: "blur",
                label: "背景模糊",
                hint: "窗口背后的模糊效果",
                kind: Kind::Toggle,
            },
            Row {
                section: "window",
                key: "size",
                label: "窗口尺寸档位",
                hint: "普通窗口的初始大小；标准即默认尺寸",
                kind: Kind::Choice {
                    options: &["compact", "standard", "relaxed"],
                    labels: &["紧凑", "标准", "宽松"],
                },
            },
            Row {
                section: "window",
                key: "remember",
                label: "记住窗口尺寸",
                hint: "下次打开时恢复上次拖出来的大小",
                kind: Kind::Toggle,
            },
        ],
    },
    Page {
        id: "display",
        title: "显示",
        icon: PageIcon::Display,
        hint: "缩放比例与光标大小",
        rows: &[
            Row {
                section: "display",
                key: "default_scale",
                label: "默认缩放",
                hint: "未单独配置的输出使用这个缩放比例",
                kind: Kind::Float {
                    min: 0.50,
                    max: 4.0,
                    step: 0.25,
                    decimals: 2,
                },
            },
            Row {
                section: "cursor",
                key: "size",
                label: "光标大小",
                hint: "单位：像素，24 为常见默认值",
                kind: Kind::Int {
                    min: 16,
                    max: 64,
                    step: 2,
                },
            },
        ],
    },
    Page {
        id: "bar",
        title: "状态栏",
        icon: PageIcon::Bar,
        hint: "状态栏内容与行为",
        rows: &[
            Row {
                section: "bar",
                key: "position",
                label: "状态栏位置",
                hint: "左侧 / 右侧为竖条，模块从上往下排",
                kind: Kind::Choice {
                    options: &["top", "bottom", "left", "right"],
                    labels: &["顶部", "底部", "左侧", "右侧"],
                },
            },
            Row {
                section: "bar",
                key: "height",
                label: "栏高",
                hint: "单位：逻辑像素；竖条里是栏宽",
                kind: Kind::Int {
                    min: 24,
                    max: 64,
                    step: 1,
                },
            },
            Row {
                section: "bar",
                key: "margin_top",
                label: "边缘间距",
                hint: "栏与所贴屏幕边缘的距离",
                kind: Kind::Float {
                    min: 0.0,
                    max: 64.0,
                    step: 0.5,
                    decimals: 1,
                },
            },
            Row {
                section: "bar",
                key: "window_gap",
                label: "窗口间距",
                hint: "窗口、浮层与栏之间的距离",
                kind: Kind::Float {
                    min: 0.0,
                    max: 64.0,
                    step: 0.5,
                    decimals: 1,
                },
            },
            Row {
                section: "bar",
                key: "clock_seconds",
                label: "时钟显示秒",
                hint: "关闭后只显示到分钟",
                kind: Kind::Toggle,
            },
            Row {
                section: "bar",
                key: "clock_date",
                label: "时钟显示日期",
                hint: "在时间左侧显示 12/22",
                kind: Kind::Toggle,
            },
            Row {
                section: "bar",
                key: "weather",
                label: "显示天气",
                hint: "在时间右侧显示天气图标与气温，需要联网",
                kind: Kind::Toggle,
            },
        ],
    },
    Page {
        id: "input",
        title: "输入",
        icon: PageIcon::Input,
        hint: "键盘重复与滚轮手感",
        rows: &[
            Row {
                section: "input",
                key: "kbd_repeat_delay",
                label: "按键重复延迟",
                hint: "单位：毫秒",
                kind: Kind::Int {
                    min: 100,
                    max: 2000,
                    step: 10,
                },
            },
            Row {
                section: "input",
                key: "kbd_repeat_rate",
                label: "按键重复速率",
                hint: "每秒重复次数",
                kind: Kind::Int {
                    min: 1,
                    max: 100,
                    step: 1,
                },
            },
            Row {
                section: "input",
                key: "mouse_scroll",
                label: "滚轮速度",
                hint: "1.0 为系统默认",
                kind: Kind::Float {
                    min: 0.10,
                    max: 10.0,
                    step: 0.10,
                    decimals: 1,
                },
            },
            Row {
                section: "input",
                key: "natural_scroll",
                label: "自然滚动",
                hint: "触控板双指方向反转",
                kind: Kind::Toggle,
            },
        ],
    },
    Page {
        id: "notify",
        title: "通知",
        icon: PageIcon::Notify,
        hint: "通知位置与停留时长",
        rows: &[
            Row {
                section: "notify",
                key: "position",
                label: "显示位置",
                hint: "通知卡片贴在屏幕的哪个角",
                kind: Kind::Choice {
                    options: &[
                        "top-right",
                        "top-left",
                        "bottom-right",
                        "bottom-left",
                        "top-center",
                    ],
                    labels: &["右上", "左上", "右下", "左下", "顶部居中"],
                },
            },
            Row {
                section: "notify",
                key: "timeout",
                label: "默认超时",
                hint: "单位：秒，0 表示常驻直到手动关闭",
                kind: Kind::Int {
                    min: 0,
                    max: 60,
                    step: 1,
                },
            },
        ],
    },
    Page {
        id: "motion",
        title: "动效",
        icon: PageIcon::Motion,
        hint: "动画时长与缓动曲线",
        rows: &[
            Row {
                section: "motion",
                key: "enabled",
                label: "启用动画",
                hint: "关闭后所有过渡直接切到终值，最省电",
                kind: Kind::Toggle,
            },
            Row {
                section: "motion",
                key: "reduce_motion",
                label: "减弱动效",
                hint: "无障碍场景，等价于关闭动画",
                kind: Kind::Toggle,
            },
            Row {
                section: "motion",
                key: "durations",
                label: "时长档位",
                hint: "影响所有过渡的基准时长",
                kind: Kind::Choice {
                    options: &["snappy", "standard", "gentle"],
                    labels: &["干脆", "标准", "舒缓"],
                },
            },
            Row {
                section: "motion",
                key: "fps",
                label: "动画采样率",
                hint: "只在动画期间按这个帧率请求帧",
                kind: Kind::Int {
                    min: 30,
                    max: 240,
                    step: 30,
                },
            },
            Row {
                section: "motion",
                key: "panel_damping",
                label: "浮层阻尼比",
                hint: "1.0 为临界阻尼，越小回弹越明显",
                kind: Kind::Float {
                    min: 0.30,
                    max: 1.0,
                    step: 0.02,
                    decimals: 2,
                },
            },
            Row {
                section: "motion",
                key: "list_lerp",
                label: "列表跟随系数",
                hint: "越小越黏，滚动与高亮更柔和",
                kind: Kind::Float {
                    min: 0.02,
                    max: 1.0,
                    step: 0.02,
                    decimals: 2,
                },
            },
            Row {
                section: "motion",
                key: "toast_ms",
                label: "通知进出时长",
                hint: "单位：毫秒",
                kind: Kind::Int {
                    min: 0,
                    max: 1000,
                    step: 20,
                },
            },
        ],
    },
    Page {
        id: "night",
        title: "夜间",
        icon: PageIcon::Night,
        hint: "夜间色温与护眼",
        rows: &[
            Row {
                section: "night",
                key: "enabled",
                label: "启用夜间色温",
                hint: "降低蓝光比例",
                kind: Kind::Toggle,
            },
            Row {
                section: "night",
                key: "temp",
                label: "色温",
                hint: "单位：开尔文，2700 最暖，6500 为原色",
                kind: Kind::Int {
                    min: 2700,
                    max: 6500,
                    step: 100,
                },
            },
        ],
    },
    Page {
        id: "idle",
        title: "空闲",
        icon: PageIcon::Idle,
        hint: "变暗、锁屏与挂起延迟",
        rows: &[
            Row {
                section: "idle",
                key: "enabled",
                label: "启用空闲动作",
                hint: "由 yld 统一调度，无需 swayidle",
                kind: Kind::Toggle,
            },
            Row {
                section: "idle",
                key: "dim_after",
                label: "变暗延迟",
                hint: "单位：秒，0 表示不触发",
                kind: Kind::Int {
                    min: 0,
                    max: 86400,
                    step: 30,
                },
            },
            Row {
                section: "idle",
                key: "lock_after",
                label: "锁屏延迟",
                hint: "单位：秒，0 表示不触发",
                kind: Kind::Int {
                    min: 0,
                    max: 86400,
                    step: 30,
                },
            },
            Row {
                section: "idle",
                key: "suspend_after",
                label: "挂起延迟",
                hint: "单位：秒，0 表示不触发",
                kind: Kind::Int {
                    min: 0,
                    max: 86400,
                    step: 60,
                },
            },
        ],
    },
    Page {
        id: "power",
        title: "电源",
        icon: PageIcon::Power,
        hint: "合盖、电量与充电上限",
        rows: &[
            Row {
                section: "power",
                key: "profile",
                label: "电源类型",
                hint: "auto 会按硬件能力自动判断",
                kind: Kind::Choice {
                    options: &["auto", "laptop", "desktop"],
                    labels: &["自动", "笔记本", "台式机"],
                },
            },
            Row {
                section: "power",
                key: "lid_action",
                label: "合盖动作",
                hint: "auto 会看是否接了外接显示器与电源",
                kind: Kind::Choice {
                    options: &["auto", "suspend", "ignore", "lock"],
                    labels: &["自动", "挂起", "不处理", "锁屏"],
                },
            },
            Row {
                section: "power",
                key: "critical_action",
                label: "极低电量动作",
                hint: "电量低于临界值时的处理方式",
                kind: Kind::Choice {
                    options: &["notify", "suspend", "hibernate", "shutdown"],
                    labels: &["仅通知", "挂起", "休眠", "关机"],
                },
            },
            Row {
                section: "power",
                key: "low_percent",
                label: "低电量阈值",
                hint: "低于该百分比时提示充电",
                kind: Kind::Int {
                    min: 5,
                    max: 50,
                    step: 1,
                },
            },
            Row {
                section: "power",
                key: "critical_percent",
                label: "临界电量阈值",
                hint: "低于该百分比时触发上面的动作",
                kind: Kind::Int {
                    min: 1,
                    max: 20,
                    step: 1,
                },
            },
            Row {
                section: "power",
                key: "charge_limit",
                label: "充电上限",
                hint: "0 表示不限制，常见养护值是 80",
                kind: Kind::Int {
                    min: 0,
                    max: 100,
                    step: 5,
                },
            },
            Row {
                section: "power",
                key: "battery_idle_scale",
                label: "电池空闲缩放",
                hint: "用电池时各超时按该百分比折算",
                kind: Kind::Int {
                    min: 0,
                    max: 100,
                    step: 10,
                },
            },
            Row {
                section: "power",
                key: "desktop_allow_suspend",
                label: "台式机允许挂起",
                hint: "关闭后台式机永不自动挂起",
                kind: Kind::Toggle,
            },
        ],
    },
    Page {
        id: "keys",
        title: "快捷键",
        icon: PageIcon::Keys,
        hint: "全局快捷键，点一下再按新组合键",
        rows: &[
            Row {
                section: "keys",
                key: "terminal",
                label: "终端",
                hint: "打开终端窗口",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "launcher",
                label: "启动器",
                hint: "打开应用启动器",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "clipboard",
                label: "剪贴板",
                hint: "打开剪贴板历史",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "quick",
                label: "快捷面板",
                hint: "打开快捷设置面板",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "calendar",
                label: "日历",
                hint: "打开日历面板",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "files",
                label: "文件管理器",
                hint: "打开文件管理器",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "settings",
                label: "设置",
                hint: "打开这个设置窗口",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "monitor",
                label: "系统监视",
                hint: "打开系统监视器",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "note",
                label: "便签",
                hint: "打开便签",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "pic",
                label: "图片查看",
                hint: "打开图片查看器",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "music",
                label: "音乐",
                hint: "打开音乐播放器",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "video",
                label: "视频",
                hint: "打开视频播放器",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "record",
                label: "录屏",
                hint: "开始或停止录屏",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "lock",
                label: "锁屏",
                hint: "锁定当前会话",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "shot_region",
                label: "区域截图",
                hint: "框选一块区域截图",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "shot_screen",
                label: "全屏截图",
                hint: "截取整块屏幕",
                kind: Kind::Key,
            },
            Row {
                section: "keys",
                key: "doctor",
                label: "环境诊断",
                hint: "运行系统环境诊断",
                kind: Kind::Key,
            },
        ],
    },
    Page {
        id: "term",
        title: "终端",
        icon: PageIcon::Term,
        hint: "终端字号与不透明度",
        rows: &[
            Row {
                section: "term",
                key: "font_size",
                label: "字号",
                hint: "终端字符大小",
                kind: Kind::Int {
                    min: 6,
                    max: 24,
                    step: 1,
                },
            },
            Row {
                section: "term",
                key: "opacity",
                label: "不透明度",
                hint: "0.30 到 1.0",
                kind: Kind::Float {
                    min: 0.30,
                    max: 1.0,
                    step: 0.02,
                    decimals: 2,
                },
            },
            Row {
                section: "term",
                key: "padding",
                label: "内边距",
                hint: "字符区与窗口边缘的距离",
                kind: Kind::Int {
                    min: 0,
                    max: 40,
                    step: 2,
                },
            },
            Row {
                section: "term",
                key: "scrollback",
                label: "回滚行数",
                hint: "保留的历史输出行数",
                kind: Kind::Int {
                    min: 100,
                    max: 1000000,
                    step: 100,
                },
            },
        ],
    },
    Page {
        id: "files",
        title: "文件管理器",
        icon: PageIcon::Files,
        hint: "默认视图与排序方式",
        rows: &[
            Row {
                section: "files",
                key: "view",
                label: "默认视图",
                hint: "打开文件管理器时的呈现方式",
                kind: Kind::Choice {
                    options: &["columns", "grid", "list"],
                    labels: &["分栏", "网格", "列表"],
                },
            },
            Row {
                section: "files",
                key: "sort",
                label: "排序方式",
                hint: "目录永远排在文件前面",
                kind: Kind::Choice {
                    options: &["name", "modified", "size", "kind"],
                    labels: &["名称", "修改时间", "大小", "类型"],
                },
            },
            Row {
                section: "files",
                key: "show_hidden",
                label: "显示隐藏文件",
                hint: "以点开头的文件与目录",
                kind: Kind::Toggle,
            },
            Row {
                section: "files",
                key: "dirs_first",
                label: "目录优先",
                hint: "关闭后目录与文件混排",
                kind: Kind::Toggle,
            },
            Row {
                section: "files",
                key: "tabs",
                label: "启用标签页",
                hint: "预留项，当前版本仍为单窗口",
                kind: Kind::Toggle,
            },
        ],
    },
    Page {
        id: "user",
        title: "用户",
        icon: PageIcon::User,
        hint: "账户信息与头像",
        // 账户页是头像卡片 + 两个动作按钮，条目由 `paint::draw_user` 单独处理。
        rows: &[],
    },
    Page {
        id: "apps",
        title: "应用",
        icon: PageIcon::Apps,
        hint: "已安装应用与卸载",
        // 应用列表来自 XDG 目录扫描，条目数量不固定，因此没有静态行模型；
        // 绘制与交互由 `paint::draw_apps` 与 `SettingsApp` 单独处理。
        rows: &[],
    },
    Page {
        id: "settings",
        title: "设置",
        icon: PageIcon::Settings,
        hint: "设置窗口自身选项",
        rows: &[
            Row {
                section: "settings",
                key: "sidebar",
                label: "侧栏位置",
                hint: "设置窗口导航栏放在哪一侧",
                kind: Kind::Choice {
                    options: &["left", "right"],
                    labels: &["左侧", "右侧"],
                },
            },
            Row {
                section: "settings",
                key: "apply_mode",
                label: "应用方式",
                hint: "live 立即生效，confirm 需点保存",
                kind: Kind::Choice {
                    options: &["live", "confirm"],
                    labels: &["立即生效", "确认后生效"],
                },
            },
            Row {
                section: "settings",
                key: "show_advanced",
                label: "显示高级项",
                hint: "展开不常改动的配置",
                kind: Kind::Toggle,
            },
        ],
    },
    Page {
        id: "plugins",
        title: "插件",
        icon: PageIcon::Plugin,
        hint: "可选能力的安装与卸载",
        // 插件都是本仓库自带的可选组件，装 / 卸就是把开关拨过去：关掉的
        // 插件不再随会话启动，也不再发任何网络请求。开关大多落在 `[plugins]`
        // 段，只有停靠栏沿用 `[bar] dock`——它还要同时表达「常驻 / 自动隐藏」。
        rows: &[
            Row {
                section: "plugins",
                key: "ime",
                label: "输入法",
                hint: "yl-ime：中英文输入与候选窗，关闭后不再随会话启动",
                kind: Kind::Toggle,
            },
            // 下面两行读的是同一个 `bar.dock`：开关只管「装 / 卸」，
            // 方式负责在装着的时候区分常驻与自动隐藏。改任意一行，
            // `refresh` 都会把同一个键的最新值同步给另一行。
            // 停靠栏是有独立进程的可选组件，所以开关归插件页；键仍留在
            // `[bar]` 段，改配置的人不用去记两个位置。
            Row {
                section: "bar",
                key: "dock",
                label: "停靠栏",
                hint: "yl-dock：屏幕底边的任务栏，关闭后立刻退出、下次登录也不再启动",
                kind: Kind::Switch {
                    on: "always",
                    off: "hidden",
                },
            },
            Row {
                section: "bar",
                key: "dock",
                label: "停靠方式",
                hint: "常驻会预留一条工作区，自动隐藏滑到底边才出现",
                kind: Kind::Choice {
                    options: &["always", "autohide", "hidden"],
                    labels: &["常驻", "自动隐藏", "隐藏"],
                },
            },
            Row {
                section: "plugins",
                key: "weather",
                label: "天气",
                hint: "状态栏的天气图标与气温，需要联网拉取",
                kind: Kind::Toggle,
            },
            Row {
                section: "plugins",
                key: "weather_city",
                label: "天气城市",
                hint: "自动定位按公网 IP 猜城市，也可以指定具体城市",
                kind: Kind::Choice {
                    options: WEATHER_CITIES,
                    labels: WEATHER_CITY_LABELS,
                },
            },
        ],
    },
];

/// 侧栏的一级分组：组名 + 组内页面的 id。
///
/// 侧栏按一级 / 二级两层排布：一级是可折叠的分组头，二级是组内的页项。
/// 组内记 id 而不是下标，页面顺序调整时分组仍然指向正确的页。
///
/// 五组依次是：个性化（外观 / 壁纸 / 布局 / 显示）、状态栏（状态栏 / 通知）、
/// 系统与硬件（输入 / 动效 / 夜间 / 空闲 / 电源 / 快捷键）、应用
/// （终端 / 文件管理器 / 应用 / 设置）、插件（输入法 / 停靠栏 / 天气这些
/// 有独立进程的可选能力）。
/// 账户页不进侧栏，入口是侧栏顶部的头像——所以这里不再留「应用与账户」
/// 这种名不副实的组名：组里根本没有账户页。
pub struct NavGroup {
    pub title: &'static str,
    /// 一级标题的图标，跟二级页项一样按枚举取字形。
    pub icon: PageIcon,
    pub pages: &'static [&'static str],
}

pub static NAV_GROUPS: &[NavGroup] = &[
    NavGroup {
        title: "个性化",
        icon: PageIcon::Wallpaper,
        pages: &["appearance", "wallpaper", "layout", "display"],
    },
    NavGroup {
        title: "状态栏",
        icon: PageIcon::Bar,
        pages: &["bar", "notify"],
    },
    NavGroup {
        // 输入是「按一下键盘多久重复一次」，属于硬件行为而不是状态栏样式，
        // 归到这里比塞在状态栏组里更说得通。
        title: "系统与硬件",
        icon: PageIcon::Hardware,
        pages: &["input", "motion", "night", "idle", "power", "keys"],
    },
    NavGroup {
        title: "应用",
        icon: PageIcon::Apps,
        pages: &["term", "files", "apps", "settings"],
    },
    NavGroup {
        title: "插件",
        icon: PageIcon::Plugin,
        pages: &["plugins"],
    },
];

/// 侧栏的一行：`page` 有值是二级页项，无值是可折叠的一级分组头。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavEntry {
    /// 所属的一级分组下标。
    pub group: usize,
    /// 页下标；分组头为 `None`。
    pub page: Option<usize>,
    /// 分组头是否展开；页项恒为 `true`，绘制层据此画箭头。
    pub open: bool,
    /// 所在分组的展开进度 `0..=1`，行高按它连续缩放：`1` 是完整一行，
    /// `0` 表示整行收没了。分组头恒为 `1`，它本身从不参与折叠。
    pub reveal: f32,
}

/// 组内页面的下标，按 `PAGES` 里的定义顺序展开。
pub fn group_pages(group: &NavGroup) -> Vec<usize> {
    group.pages.iter().filter_map(|id| page_index(id)).collect()
}

/// 某个页所属的一级分组。
pub fn group_of(page: usize) -> Option<usize> {
    let id = PAGES.get(page)?.id;
    NAV_GROUPS
        .iter()
        .position(|group| group.pages.contains(&id))
}

/// 按展开状态铺出整条侧栏的行序列：分组头在前，组内页项紧跟其后。
///
/// 折叠的组也照样保留页项，只是 `reveal` 为 `0`：行高收成 0，整行看不见，
/// 但行序、槽位与命中都不变。折叠动画要的正是「行还在、只是高度连续变小」，
/// 若直接把行删掉，行序整体跳变，就没有可插值的中间态了。
pub fn nav_entries(expanded: &[bool]) -> Vec<NavEntry> {
    nav_entries_open(expanded, &[])
}

/// 同 [`nav_entries`]，但展开进度取自动画状态而不是布尔开关。
///
/// `open` 是每个分组当前的展开进度（`0..=1`）；缺省时按布尔状态取 `0` / `1`。
/// 箭头朝向跟布尔目标走，行高跟连续进度走，两者互不干扰：点下分组头的瞬间
/// 箭头就翻过去，行高再慢慢收。
pub fn nav_entries_open(expanded: &[bool], open: &[f32]) -> Vec<NavEntry> {
    let mut entries = Vec::new();
    for (group, def) in NAV_GROUPS.iter().enumerate() {
        let is_open = expanded.get(group).copied().unwrap_or(true);
        let reveal = open
            .get(group)
            .copied()
            .unwrap_or(if is_open { 1.0 } else { 0.0 })
            .clamp(0.0, 1.0);
        entries.push(NavEntry {
            group,
            page: None,
            open: is_open,
            reveal: 1.0,
        });
        for page in group_pages(def) {
            entries.push(NavEntry {
                group,
                page: Some(page),
                open: is_open,
                reveal,
            });
        }
    }
    entries
}

/// 搜索命中的页项：搜索结果不分组，直接平铺成一列。
///
/// 账户页只从侧栏顶部头像进入，搜索结果里也不再列出它，否则菜单里又会
/// 冒出一个「用户」条目。
pub fn search_entries(query: &str) -> Vec<NavEntry> {
    search(query)
        .into_iter()
        .filter(|page| PAGES[*page].id != "user")
        .map(|page| NavEntry {
            group: 0,
            page: Some(page),
            open: true,
            reveal: 1.0,
        })
        .collect()
}

/// 按关键词筛出侧栏要显示的页下标。
///
/// 标题、说明文字与 id 都参与匹配：输入「声音」能命中说明里提到声音的页，
/// 输入 `bar` 也能直接找到状态栏。空关键词返回整张表，导航因此保持原序。
pub fn search(query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return (0..PAGES.len()).collect();
    }
    PAGES
        .iter()
        .enumerate()
        .filter(|(_, page)| {
            page.title.to_lowercase().contains(&query)
                || page.hint.to_lowercase().contains(&query)
                || page.id.contains(&query)
        })
        .map(|(index, _)| index)
        .collect()
}

#[cfg(test)]
mod search_tests {
    use super::*;

    #[test]
    fn search_matches_title_hint_and_id() {
        assert_eq!(search("").len(), PAGES.len(), "空关键词显示全部页");
        let hits = search("bar");
        assert_eq!(hits, vec![page_index("bar").unwrap()]);
        let hits = search("状态栏");
        assert!(hits.iter().any(|index| PAGES[*index].id == "bar"));
    }

    #[test]
    fn search_ignores_case_and_surrounding_space() {
        assert_eq!(search("  BAR "), search("bar"));
    }

    #[test]
    fn search_entries_never_list_the_account_page() {
        // 账户页只从侧栏头像进入：搜「用户」不该在菜单里又冒出一项。
        assert!(search_entries("用户").is_empty());
        assert!(
            search_entries("")
                .iter()
                .all(|entry| entry.page != page_index("user")),
            "搜索平铺列表里不该有账户页"
        );
    }

    #[test]
    fn nav_groups_cover_every_page_exactly_once() {
        let mut seen = vec![0; PAGES.len()];
        for group in NAV_GROUPS {
            for id in group.pages {
                let index = page_index(id).expect("分组里有不存在的页");
                seen[index] += 1;
            }
        }
        for (index, count) in seen.iter().enumerate() {
            // 账户页只从侧栏顶部头像进入，不在菜单里重复出现。
            let expected = usize::from(PAGES[index].id != "user");
            assert_eq!(
                *count, expected,
                "{} 的侧栏条目数不对",
                PAGES[index].id
            );
        }
    }

    #[test]
    fn collapsed_group_hides_its_pages() {
        let mut expanded = vec![true; NAV_GROUPS.len()];
        expanded[0] = false;
        let entries = nav_entries(&expanded);
        assert_eq!(entries[0].page, None, "一级分组头永远在第一行");
        assert!(!entries[0].open);
        assert_eq!(entries[0].reveal, 1.0, "分组头本身不参与折叠");
        assert!(
            entries
                .iter()
                .filter(|entry| entry.page.is_some() && entry.group == 0)
                .all(|entry| entry.reveal == 0.0),
            "收起的分组里页项高度必须收成 0"
        );
        assert_eq!(
            entries.iter().filter(|entry| entry.page.is_none()).count(),
            NAV_GROUPS.len(),
            "每个分组都要有分组头"
        );
    }

    #[test]
    fn open_progress_scales_page_rows() {
        let expanded = vec![true; NAV_GROUPS.len()];
        let mut open = vec![1.0; NAV_GROUPS.len()];
        open[0] = 0.5;
        let entries = nav_entries_open(&expanded, &open);
        let first = entries
            .iter()
            .find(|entry| entry.page.is_some() && entry.group == 0)
            .expect("首组应有页项");
        assert_eq!(first.reveal, 0.5, "行高按展开进度连续缩放");
        assert!(first.open, "箭头朝向跟布尔目标，不看进度");
    }
}

/// 按 id 找页面下标。
pub fn page_index(id: &str) -> Option<usize> {
    PAGES.iter().position(|page| page.id == id)
}

/// 行列表的分组断点：`section` 一变就是新的一组。
///
/// 返回的是每组第一行的下标，绘制层据此把相邻行拼成一张连续卡片。
pub fn section_breaks(page: &Page) -> Vec<usize> {
    let mut breaks = Vec::new();
    let mut last = None;
    for (index, row) in page.rows.iter().enumerate() {
        if last != Some(row.section) {
            if index > 0 {
                breaks.push(index);
            }
            last = Some(row.section);
        }
    }
    breaks
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
version = 1

# 手写内容
[theme]
mode = \"dark\"
chroma_boost = 1.0
surface_tint = 0.22

[bar]
height = 38
clock_seconds = false
";

    fn row(section: &'static str, key: &'static str, kind: Kind) -> Row {
        Row {
            section,
            key,
            label: "",
            hint: "",
            kind,
        }
    }

    #[test]
    fn apps_page_exists_without_static_rows() {
        let index = page_index("apps").expect("设置里必须有应用页");
        assert_eq!(PAGES[index].icon, PageIcon::Apps);
        assert!(PAGES[index].rows.is_empty());
    }

    #[test]
    fn notify_page_offers_five_positions() {
        let index = page_index("notify").expect("通知页必须存在");
        let row = PAGES[index]
            .rows
            .iter()
            .find(|row| row.section == "notify" && row.key == "position")
            .expect("通知页要有位置选择行");
        match row.kind {
            Kind::Choice { options, labels } => {
                assert_eq!(
                    options,
                    &[
                        "top-right",
                        "top-left",
                        "bottom-right",
                        "bottom-left",
                        "top-center"
                    ]
                );
                assert_eq!(labels.len(), options.len());
            }
            _ => panic!("位置必须是多选一"),
        }
    }

    #[test]
    fn desktop_pages_cover_display_motion_and_power() {
        for (id, icon) in [
            ("display", PageIcon::Display),
            ("motion", PageIcon::Motion),
            ("power", PageIcon::Power),
        ] {
            let index =
                page_index(id).unwrap_or_else(|| panic!("缺少 {id} 页"));
            assert_eq!(PAGES[index].icon, icon);
            assert!(!PAGES[index].rows.is_empty(), "{id} 页不能是空的");
        }

        // 显示页必须能改缩放与光标大小，这两项直接决定整块 UI 的观感。
        let display = &PAGES[page_index("display").unwrap()];
        assert!(display
            .rows
            .iter()
            .any(|row| row.section == "display" && row.key == "default_scale"));
        assert!(display
            .rows
            .iter()
            .any(|row| row.section == "cursor" && row.key == "size"));

        // 动效页必须有总开关与时长档位：静止零 CPU 的前提是能一键关掉动画。
        let motion = &PAGES[page_index("motion").unwrap()];
        assert!(motion.rows.iter().any(|row| row.key == "enabled"));
        assert!(motion.rows.iter().any(|row| row.key == "durations"));
    }

    #[test]
    fn every_row_writes_config_that_parses() {
        // 每一行读出来的值写回去后都必须能被配置解析：
        // 这能抓住写错 section / key 或选错枚举字面量这类静默失效。
        for page in PAGES {
            for row in page.rows {
                let text = apply("", row, &read("", row));
                let parsed = yl_core::config::Config::from_toml_str(&text)
                    .unwrap_or_else(|error| {
                        panic!(
                            "{}.{} 写出的配置无法解析：{error}\n{text}",
                            row.section, row.key
                        )
                    });
                // 再读一遍必须与刚写进去的值一致，避免「写了但不生效」。
                assert_eq!(
                    read(&text, row),
                    read("", row),
                    "{}.{}",
                    row.section,
                    row.key
                );
                let _ = parsed;
            }
        }
    }

    #[test]
    fn layout_page_exposes_window_size_tier() {
        let page = &PAGES[page_index("layout").expect("布局页必须存在")];
        let size = page
            .rows
            .iter()
            .find(|row| row.section == "window" && row.key == "size")
            .expect("布局页要有窗口尺寸档位");
        let Kind::Choice { options, labels } = size.kind else {
            panic!("尺寸档位必须是多选一");
        };
        assert_eq!(options, &["compact", "standard", "relaxed"]);
        assert_eq!(labels.len(), options.len());
        // 选项字面量必须与配置里的 `SizeTier` 对得上，否则选了也不生效。
        for option in options {
            let text = format!("[window]\nsize = \"{option}\"");
            let config = yl_core::config::Config::from_toml_str(&text).unwrap();
            assert_eq!(config.window.size.name(), *option);
        }
        assert!(
            page.rows
                .iter()
                .any(|row| row.section == "window" && row.key == "remember"),
            "布局页还要能关掉记住尺寸"
        );
    }

    #[test]
    fn appearance_page_exposes_theme_preset() {
        let page = &PAGES[page_index("appearance").expect("外观页必须存在")];
        let row = page
            .rows
            .iter()
            .find(|row| row.section == "theme" && row.key == "preset")
            .expect("外观页要有主题预设");
        let Kind::Choice { options, labels } = row.kind else {
            panic!("主题预设必须是多选一");
        };
        assert_eq!(options.len(), labels.len());
        assert_eq!(options[0], "auto");
        // 选项字面量必须与 `ThemePreset` 对得上，否则选了也不生效。
        for option in options {
            let text = format!("[theme]\npreset = \"{option}\"");
            let config = yl_core::config::Config::from_toml_str(&text).unwrap();
            assert_eq!(config.theme.preset.name(), *option);
        }
    }

    #[test]
    fn pages_have_unique_ids() {
        let mut ids: Vec<_> = PAGES.iter().map(|page| page.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), PAGES.len());
        assert!(page_index("appearance").is_some());
        assert!(page_index("nope").is_none());
    }

    #[test]
    fn key_rows_cover_every_configurable_bind() {
        let index = page_index("keys").expect("设置里必须有快捷键页");
        let page = &PAGES[index];
        assert_eq!(
            page.rows.len(),
            yl_core::config::DEFAULT_BINDS.len(),
            "快捷键页的行数必须与可配置键位一致"
        );
        for row in page.rows {
            assert_eq!(row.section, "keys");
            assert_eq!(row.kind, Kind::Key);
            assert!(
                yl_core::config::default_bind(row.key).is_some(),
                "快捷键页出现了未知字段 {}",
                row.key
            );
        }
        let mut keys: Vec<_> = page.rows.iter().map(|row| row.key).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), page.rows.len(), "字段不能重复");
    }

    #[test]
    fn key_rows_show_the_effective_bind_and_write_it_back() {
        let row = row("keys", "launcher", Kind::Key);
        // 配置里没写这一项时默认键位仍然生效，界面显示的就得是它。
        assert_eq!(read(SAMPLE, &row), Value::Text("Mod+Alt+D".into()));
        let text = apply(SAMPLE, &row, &Value::Text("Mod+Shift+J".into()));
        assert_eq!(read(&text, &row), Value::Text("Mod+Shift+J".into()));
        assert!(text.contains("launcher = \"Mod+Shift+J\""));
        assert!(text.contains("# 手写内容"), "注释必须原样保留");
        // 清空即不绑定：写回空字符串，读回来也该是空的。
        let cleared = apply(&text, &row, &Value::Text(String::new()));
        assert_eq!(read(&cleared, &row), Value::Text(String::new()));
    }

    #[test]
    fn toggle_round_trip() {
        let row = row("bar", "clock_seconds", Kind::Toggle);
        assert_eq!(read(SAMPLE, &row), Value::Bool(false));
        let flipped = toggle(&read(SAMPLE, &row));
        let text = apply(SAMPLE, &row, &flipped);
        assert_eq!(read(&text, &row), Value::Bool(true));
        assert!(text.contains("clock_seconds = true"));
        assert!(text.contains("# 手写内容"));
    }

    #[test]
    fn switch_reads_only_off_literal_as_off() {
        let row = row(
            "bar",
            "dock",
            Kind::Switch {
                on: "always",
                off: "hidden",
            },
        );
        // 缺省即开；只有 `hidden` 算关，`autohide` 之类的中间态仍是开。
        assert_eq!(read("", &row), Value::Bool(true));
        assert_eq!(read("[bar]\ndock = \"autohide\"", &row), Value::Bool(true));
        assert_eq!(read("[bar]\ndock = \"hidden\"", &row), Value::Bool(false));
        let off =
            apply("[bar]\ndock = \"autohide\"", &row, &Value::Bool(false));
        assert!(off.contains("dock = \"hidden\""));
        assert_eq!(read(&off, &row), Value::Bool(false));
        let on = apply(&off, &row, &toggle(&Value::Bool(false)));
        assert!(on.contains("dock = \"always\""));
        assert_eq!(read(&on, &row), Value::Bool(true));
    }

    #[test]
    fn plugins_page_pairs_dock_switch_with_mode_choice() {
        // 停靠栏是有独立进程的可选组件，开关归插件页；状态栏页只留显示相关的项。
        let page = &PAGES[page_index("plugins").expect("插件页必须存在")];
        let mut rows = page.rows.iter().filter(|row| row.key == "dock");
        let switch = rows.next().expect("要有停靠栏开关");
        assert!(matches!(switch.kind, Kind::Switch { .. }));
        let mode = rows.next().expect("要有停靠方式");
        assert!(matches!(mode.kind, Kind::Choice { .. }));
        // 两行读的是同一个键，多一行就说明有重复定义。
        assert!(rows.next().is_none(), "同一个 dock 键只应有两行");

        let bar = &PAGES[page_index("bar").expect("状态栏页必须存在")];
        assert!(
            !bar.rows.iter().any(|row| row.key == "dock"),
            "停靠栏已经搬到插件页，状态栏页不该再留一份"
        );
    }

    #[test]
    fn choice_round_trip() {
        let row = row(
            "theme",
            "mode",
            Kind::Choice {
                options: &["auto", "dark", "light"],
                labels: &["跟随壁纸", "深色", "浅色"],
            },
        );
        assert_eq!(read(SAMPLE, &row), Value::Choice { index: 1 });
        let next = cycle(&read(SAMPLE, &row), row.kind);
        let text = apply(SAMPLE, &row, &next);
        assert_eq!(read(&text, &row), Value::Choice { index: 2 });
        assert!(text.contains("mode = \"light\""));
    }

    #[test]
    fn int_slider_respects_range_and_step() {
        let kind = Kind::Int {
            min: 24,
            max: 64,
            step: 1,
        };
        let row = row("bar", "height", kind);
        let value = from_ratio(kind, 0.5);
        assert_eq!(value, Value::Number(44.0));
        let text = apply(SAMPLE, &row, &value);
        assert_eq!(read(&text, &row), Value::Number(44.0));
        assert_eq!(nudge(kind, &value, 1), Value::Number(45.0));
        assert_eq!(nudge(kind, &Value::Number(64.0), 1), Value::Number(64.0));
    }

    #[test]
    fn float_ratio_and_text() {
        let kind = Kind::Float {
            min: 0.0,
            max: 1.0,
            step: 0.02,
            decimals: 2,
        };
        let value = from_ratio(kind, 0.25);
        assert_eq!(value.text(kind), "0.26");
        assert!((value.ratio(kind) - 0.26).abs() < 0.001);
    }

    #[test]
    fn missing_key_falls_back_to_default() {
        let r1 = row("wallpaper", "auto_rotate", Kind::Toggle);
        assert_eq!(read(SAMPLE, &r1), Value::Bool(false));
        let r2 = row(
            "layout",
            "gaps",
            Kind::Int {
                min: 0,
                max: 64,
                step: 2,
            },
        );
        assert_eq!(read(SAMPLE, &r2), Value::Number(0.0));
    }

    #[test]
    fn style_table_matches_wallgen() {
        assert_eq!(STYLE_OPTIONS.len(), STYLE_LABELS.len());
        for (index, name) in STYLE_OPTIONS.iter().enumerate() {
            assert!(yl_core::wallgen::Style::parse(name).is_some());
            assert_eq!(style_index(name), Some(index));
            assert_eq!(style_option(index), Some(*name));
        }
        // 画廊只认这六种，`none` 与错字都不该被高亮。
        assert_eq!(style_index("none"), None);
        assert_eq!(style_index("aurora "), Some(0));
        assert_eq!(style_index("nope"), None);
        assert_eq!(style_option(STYLE_OPTIONS.len()), None);
    }

    #[test]
    fn wallpaper_page_exposes_both_sources() {
        let page = &PAGES[page_index("wallpaper").unwrap()];
        let source = page.rows.iter().find(|row| row.key == "source").unwrap();
        assert_eq!(
            source.kind,
            Kind::Choice {
                options: &["builtin", "file"],
                labels: &["内置壁纸", "图片文件"],
            }
        );
        let path = page.rows.iter().find(|row| row.key == "path").unwrap();
        assert_eq!(path.kind, Kind::Action);
    }
}
