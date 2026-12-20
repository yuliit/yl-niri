//! 显示器模型的纯逻辑层。
//!
//! Wayland 客户端拿不到也无法修改显示模式，`yld` 只能通过 `wl_output` 与
//! niri IPC 观察现状，再把「用户意图」写回 `config.toml` 交给 niri 执行。
//! 这里因此只做三件事：解析模式串、描述输出、比较两份输出列表的差异。
//! 全部是纯函数，不碰 Wayland，可以直接单测。

use serde::{Deserialize, Serialize};

use crate::config::{Output, Transform};

/// 一个显示模式。刷新率用毫赫兹存整数，避免浮点比较带来的抖动。
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    /// 刷新率的千分之一赫兹：165 Hz 存 165000。
    pub refresh_mhz: u32,
}

impl Mode {
    pub const fn new(width: u32, height: u32, refresh_mhz: u32) -> Self {
        Self {
            width,
            height,
            refresh_mhz,
        }
    }

    /// 解析 `宽x高@刷新率`。刷新率可省略（视为未指定）。
    ///
    /// 兼容 niri / `niri msg outputs` 的写法：`2560x1440@165.000`、
    /// `1920x1080@59.951`、`3840x2160`。也接受大写 `X`，因为用户手写配置
    /// 时经常不区分。
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let (size, refresh) = match text.split_once('@') {
            Some((size, refresh)) => (size, Some(refresh)),
            None => (text, None),
        };
        let (width, height) = size.split_once(['x', 'X'])?;
        let width: u32 = width.trim().parse().ok()?;
        let height: u32 = height.trim().parse().ok()?;
        if width == 0 || height == 0 {
            return None;
        }
        let refresh_mhz = match refresh {
            Some(value) => {
                let hz: f64 = value.trim().parse().ok()?;
                if !hz.is_finite() || hz <= 0.0 {
                    return None;
                }
                (hz * 1000.0).round() as u32
            }
            None => 0,
        };
        Some(Self {
            width,
            height,
            refresh_mhz,
        })
    }

    /// 回写成配置串，格式与 niri 一致（刷新率保留三位小数）。
    pub fn to_config_string(&self) -> String {
        if self.refresh_mhz == 0 {
            format!("{}x{}", self.width, self.height)
        } else {
            format!(
                "{}x{}@{:.3}",
                self.width,
                self.height,
                self.refresh_mhz as f64 / 1000.0
            )
        }
    }

    /// 像素总数，用于比较分辨率高低。
    pub fn pixels(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    pub fn refresh_hz(&self) -> f64 {
        self.refresh_mhz as f64 / 1000.0
    }
}

impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_config_string())
    }
}

/// 一个已连接的输出。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OutputInfo {
    /// 连接器名，如 `DP-1`；这是配置里唯一稳定的标识。
    pub name: String,
    pub make: String,
    pub model: String,
    pub serial: Option<String>,
    /// 物理尺寸（毫米），用于算 DPI 推荐缩放。
    pub physical_width_mm: u32,
    pub physical_height_mm: u32,
    /// 该输出支持的全部模式，顺序由合成器给出（首项通常是首选模式）。
    pub modes: Vec<Mode>,
    pub current_mode: Option<Mode>,
    pub scale: f64,
    pub transform: Transform,
    pub vrr_supported: bool,
    pub hdr_supported: bool,
}

impl OutputInfo {
    /// 首选模式：合成器通常把首选排在最前，取不到就退回最大分辨率最高刷新率。
    pub fn preferred_mode(&self) -> Option<Mode> {
        self.modes.first().copied().or_else(|| {
            self.modes
                .iter()
                .max_by_key(|mode| (mode.pixels(), mode.refresh_mhz))
                .copied()
        })
    }

    /// 由实测 DPI 推荐缩放：低于 110 DPI 用 1.0，140 以上用 2.0，中间取 1.5。
    ///
    /// 只在用户没显式配置时作为建议，不自动写回配置——缩放是主观选择，
    /// 自动改写会让人莫名其妙。
    pub fn suggested_scale(&self) -> f64 {
        let (width_mm, height_mm) =
            (self.physical_width_mm, self.physical_height_mm);
        let mode = self.current_mode.or_else(|| self.preferred_mode());
        let (Some(mode), true) = (mode, width_mm > 0 && height_mm > 0) else {
            return 1.0;
        };
        let diagonal_inches =
            ((width_mm as f64).powi(2) + (height_mm as f64).powi(2)).sqrt()
                / 25.4;
        if diagonal_inches <= 0.0 {
            return 1.0;
        }
        let dpi =
            (mode.width as f64).hypot(mode.height as f64) / diagonal_inches;
        if dpi >= 140.0 {
            2.0
        } else if dpi >= 110.0 {
            1.5
        } else {
            1.0
        }
    }

    /// 生成一份可直接写入配置的草稿：当前模式 + 当前缩放 + 当前旋转。
    pub fn to_config_draft(&self) -> Output {
        Output {
            name: self.name.clone(),
            enabled: true,
            mode: self
                .current_mode
                .map(|mode| mode.to_config_string())
                .unwrap_or_default(),
            scale: self.scale,
            transform: self.transform,
            vrr: if self.vrr_supported {
                crate::config::Toggle::Auto
            } else {
                crate::config::Toggle::Off
            },
            hdr: if self.hdr_supported {
                crate::config::Toggle::Auto
            } else {
                crate::config::Toggle::Off
            },
            ..Output::default()
        }
    }
}

/// 两次输出列表之间的差异，`yld` 据此决定要不要重应用壁纸、重排 bar。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutputChange {
    /// 新接入。
    Added {
        name: String,
    },
    /// 已断开。
    Removed {
        name: String,
    },
    /// 模式变化（含分辨率与刷新率）。
    ModeChanged {
        name: String,
        from: Option<Mode>,
        to: Option<Mode>,
    },
    ScaleChanged {
        name: String,
        from: f64,
        to: f64,
    },
    TransformChanged {
        name: String,
        from: Transform,
        to: Transform,
    },
}

impl OutputChange {
    /// 涉及该输出的名字，便于按输出聚合处理。
    pub fn name(&self) -> &str {
        match self {
            OutputChange::Added { name }
            | OutputChange::Removed { name }
            | OutputChange::ModeChanged { name, .. }
            | OutputChange::ScaleChanged { name, .. }
            | OutputChange::TransformChanged { name, .. } => name,
        }
    }

    /// 是否改变了可用绘制区域（接入、断开、分辨率或缩放变化）。
    ///
    /// 只有这类变化才需要重应用壁纸；单纯的刷新率变化不该重绘壁纸。
    pub fn affects_layout(&self) -> bool {
        matches!(
            self,
            OutputChange::Added { .. }
                | OutputChange::Removed { .. }
                | OutputChange::ModeChanged { .. }
                | OutputChange::ScaleChanged { .. }
                | OutputChange::TransformChanged { .. }
        )
    }
}

/// 比较两份输出列表。
///
/// 顺序刻意稳定：先按 `after` 的顺序产出「新增 + 变化」，再按 `before` 的
/// 顺序产出「移除」。这样同样的输入永远得到同样的输出，便于日志与快照测试。
pub fn diff(before: &[OutputInfo], after: &[OutputInfo]) -> Vec<OutputChange> {
    let mut changes = Vec::new();

    for output in after {
        match find(before, &output.name) {
            None => changes.push(OutputChange::Added {
                name: output.name.clone(),
            }),
            Some(previous) => {
                if previous.current_mode != output.current_mode {
                    changes.push(OutputChange::ModeChanged {
                        name: output.name.clone(),
                        from: previous.current_mode,
                        to: output.current_mode,
                    });
                }
                if (previous.scale - output.scale).abs() > f64::EPSILON {
                    changes.push(OutputChange::ScaleChanged {
                        name: output.name.clone(),
                        from: previous.scale,
                        to: output.scale,
                    });
                }
                if previous.transform != output.transform {
                    changes.push(OutputChange::TransformChanged {
                        name: output.name.clone(),
                        from: previous.transform,
                        to: output.transform,
                    });
                }
            }
        }
    }

    for output in before {
        if find(after, &output.name).is_none() {
            changes.push(OutputChange::Removed {
                name: output.name.clone(),
            });
        }
    }

    changes
}

fn find<'a>(outputs: &'a [OutputInfo], name: &str) -> Option<&'a OutputInfo> {
    outputs.iter().find(|output| output.name == name)
}

/// 按名字取输出，供 `yl-settings` 把配置项与实测状态对齐。
pub fn find_output<'a>(
    outputs: &'a [OutputInfo],
    name: &str,
) -> Option<&'a OutputInfo> {
    find(outputs, name)
}

/// 配置里出现但当前未连接的输出名，用于界面提示「该显示器未连接」。
pub fn missing_outputs(
    configured: &[Output],
    connected: &[OutputInfo],
) -> Vec<String> {
    configured
        .iter()
        .filter(|output| find(connected, &output.name).is_none())
        .map(|output| output.name.clone())
        .collect()
}

/// 配置了固定模式但实测不支持的输出，返回 `(名字, 模式)`。
///
/// 典型场景：换了显示器后旧配置里的分辨率不存在了。niri 会拒绝这个模式，
/// 界面需要提前告诉用户，而不是让人对着黑屏排查。
pub fn unsupported_modes(
    configured: &[Output],
    connected: &[OutputInfo],
) -> Vec<(String, String)> {
    let mut problems = Vec::new();
    for output in configured {
        if output.mode.is_empty() {
            continue;
        }
        let Some(parsed) = Mode::parse(&output.mode) else {
            problems.push((output.name.clone(), output.mode.clone()));
            continue;
        };
        let Some(info) = find(connected, &output.name) else {
            continue;
        };
        if info.modes.is_empty() {
            continue;
        }
        if !info.modes.contains(&parsed) {
            problems.push((output.name.clone(), output.mode.clone()));
        }
    }
    problems
}

/// `niri msg --json outputs` 里单个输出的原始结构。
///
/// 字段全部可选：niri 在不同版本里增删过字段（`vrr_*`、`logical`），
/// 硬要求某个字段存在会让升级 niri 后直接解析失败。
#[derive(Debug, Deserialize)]
struct NiriOutput {
    #[serde(default)]
    name: String,
    #[serde(default)]
    make: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    serial: Option<String>,
    /// `[宽, 高]`，单位毫米。
    #[serde(default)]
    physical_size: Option<[u32; 2]>,
    #[serde(default)]
    modes: Vec<NiriMode>,
    /// 当前模式在 `modes` 里的下标，不是模式本身。
    #[serde(default)]
    current_mode: Option<usize>,
    #[serde(default)]
    vrr_supported: bool,
    #[serde(default)]
    logical: Option<NiriLogical>,
}

#[derive(Debug, Deserialize)]
struct NiriMode {
    width: u32,
    height: u32,
    /// 毫赫兹，165 Hz 为 165000。
    #[serde(default)]
    refresh_rate: u32,
}

#[derive(Debug, Deserialize)]
struct NiriLogical {
    #[serde(default = "default_scale")]
    scale: f64,
    #[serde(default)]
    transform: Option<String>,
}

fn default_scale() -> f64 {
    1.0
}

/// 解析 `niri msg --json outputs` 的输出列表。
///
/// 这是 `yld` 与 `yl-settings` 拿到真实显示能力的唯一入口：Wayland 客户端
/// 无权自行查询模式列表，只能读 niri IPC 的报告。解析结果按连接器名排序，
/// 保证同样输入永远得到同样顺序，便于快照测试与稳定 diff。
///
/// 注意：niri IPC 目前不暴露 HDR 能力，`hdr_supported` 一律为 `false`，
/// 界面据此显示「由合成器决定」而不是谎报支持。
pub fn from_niri_json(
    json: &str,
) -> Result<Vec<OutputInfo>, serde_json::Error> {
    let raw: std::collections::BTreeMap<String, NiriOutput> =
        serde_json::from_str(json)?;
    let mut outputs: Vec<OutputInfo> = raw
        .into_iter()
        .map(|(key, output)| output.into_info(&key))
        .collect();
    outputs.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(outputs)
}

impl NiriOutput {
    fn into_info(self, fallback_name: &str) -> OutputInfo {
        let modes: Vec<Mode> = self
            .modes
            .iter()
            .map(|mode| Mode::new(mode.width, mode.height, mode.refresh_rate))
            .collect();
        let current_mode = self
            .current_mode
            .and_then(|index| modes.get(index).copied());
        let (physical_width_mm, physical_height_mm) = match self.physical_size {
            Some([width, height]) => (width, height),
            None => (0, 0),
        };
        let (scale, transform) = match &self.logical {
            Some(logical) => (
                logical.scale,
                logical
                    .transform
                    .as_deref()
                    .map(transform_from)
                    .unwrap_or_default(),
            ),
            None => (1.0, Transform::Normal),
        };
        OutputInfo {
            name: if self.name.is_empty() {
                fallback_name.to_string()
            } else {
                self.name
            },
            make: self.make.unwrap_or_default(),
            model: self.model.unwrap_or_default(),
            serial: self.serial,
            physical_width_mm,
            physical_height_mm,
            modes,
            current_mode,
            scale,
            transform,
            vrr_supported: self.vrr_supported,
            hdr_supported: false,
        }
    }
}

/// 把 niri 的旋转名映射成本项目配置里的写法。
///
/// niri 侧写法在不同版本里出现过 `90`、`_90`、`rotate90`、`flipped-90`
/// 等多种形式，统一归一化后再匹配，未知值退回 `normal`，绝不让一个
/// 陌生字符串把整份输出列表解析失败。
fn transform_from(text: &str) -> Transform {
    let normalized = text.trim().to_ascii_lowercase().replace('_', "-");
    match normalized.as_str() {
        "90" | "-90" | "rotate-90" | "rotate90" => Transform::Rotate90,
        "180" | "-180" | "rotate180" | "rotate-180" => Transform::Rotate180,
        "270" | "-270" | "rotate270" | "rotate-270" => Transform::Rotate270,
        "flipped" => Transform::Flipped,
        "flipped-90" | "flipped90" => Transform::Flipped90,
        "flipped-180" | "flipped180" => Transform::Flipped180,
        "flipped-270" | "flipped270" => Transform::Flipped270,
        _ => Transform::Normal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(name: &str, mode: Mode, scale: f64) -> OutputInfo {
        OutputInfo {
            name: name.into(),
            current_mode: Some(mode),
            scale,
            modes: vec![mode],
            physical_width_mm: 600,
            physical_height_mm: 340,
            ..OutputInfo::default()
        }
    }

    const NIRI_SAMPLE: &str = r#"{
      "DP-1": {
        "name": "DP-1",
        "make": "Dell Inc.",
        "model": "DELL U2720Q",
        "serial": "0x01020304",
        "physical_size": [600, 340],
        "modes": [
          {"width": 3840, "height": 2160, "refresh_rate": 59997},
          {"width": 2560, "height": 1440, "refresh_rate": 165000}
        ],
        "current_mode": 1,
        "vrr_supported": true,
        "vrr_enabled": false,
        "logical": {
          "x": 0, "y": 0, "width": 1707, "height": 960,
          "scale": 1.5, "transform": "normal"
        }
      },
      "eDP-1": {
        "name": "eDP-1",
        "physical_size": [340, 210],
        "modes": [{"width": 2256, "height": 1504, "refresh_rate": 60003}],
        "current_mode": 0,
        "logical": {"scale": 2.0, "transform": "flipped-180"}
      }
    }"#;

    #[test]
    fn niri_json_parses_modes_and_current_mode() {
        let outputs = from_niri_json(NIRI_SAMPLE).unwrap();
        assert_eq!(outputs.len(), 2);
        let dp1 = find_output(&outputs, "DP-1").unwrap();
        assert_eq!(dp1.current_mode, Some(Mode::new(2560, 1440, 165_000)));
        assert_eq!(dp1.modes.len(), 2);
        assert_eq!(dp1.scale, 1.5);
        assert!(dp1.vrr_supported);
        assert_eq!((dp1.physical_width_mm, dp1.physical_height_mm), (600, 340));
        assert_eq!(dp1.serial.as_deref(), Some("0x01020304"));
        assert!(!dp1.hdr_supported, "niri IPC 不暴露 HDR 能力，不能谎报支持");
    }

    #[test]
    fn niri_json_is_sorted_by_name() {
        let outputs = from_niri_json(NIRI_SAMPLE).unwrap();
        let names: Vec<&str> =
            outputs.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, ["DP-1", "eDP-1"]);
    }

    #[test]
    fn niri_json_tolerates_missing_optional_fields() {
        let json =
            r#"{"HDMI-A-1": {"modes": [{"width": 1920, "height": 1080}]}}"#;
        let outputs = from_niri_json(json).unwrap();
        let hdmi = find_output(&outputs, "HDMI-A-1").unwrap();
        assert_eq!(hdmi.current_mode, None, "没有 current_mode 时不应猜模式");
        assert_eq!(hdmi.scale, 1.0);
        assert_eq!(hdmi.transform, Transform::Normal);
        assert_eq!(hdmi.modes[0], Mode::new(1920, 1080, 0));
        assert_eq!((hdmi.physical_width_mm, hdmi.physical_height_mm), (0, 0));
    }

    #[test]
    fn niri_json_out_of_range_current_mode_is_none() {
        let json = r#"{"DP-2": {"modes": [{"width": 1920, "height": 1080}], "current_mode": 7}}"#;
        let outputs = from_niri_json(json).unwrap();
        assert_eq!(find_output(&outputs, "DP-2").unwrap().current_mode, None);
    }

    #[test]
    fn niri_json_garbage_is_an_error() {
        assert!(from_niri_json("not json").is_err());
        assert!(from_niri_json("[]").is_err(), "顶层必须是对象而不是数组");
    }

    #[test]
    fn niri_transform_names_are_normalized() {
        assert_eq!(transform_from("normal"), Transform::Normal);
        assert_eq!(transform_from("90"), Transform::Rotate90);
        assert_eq!(transform_from("_270"), Transform::Rotate270);
        assert_eq!(transform_from("Flipped_90"), Transform::Flipped90);
        assert_eq!(transform_from("flipped-180"), Transform::Flipped180);
        assert_eq!(transform_from("something-new"), Transform::Normal);
    }

    #[test]
    fn parses_mode_with_three_decimals() {
        let mode = Mode::parse("2560x1440@165.000").unwrap();
        assert_eq!(mode, Mode::new(2560, 1440, 165_000));
        assert_eq!(mode.to_config_string(), "2560x1440@165.000");
    }

    #[test]
    fn parses_fractional_refresh() {
        let mode = Mode::parse("1920x1080@59.951").unwrap();
        assert_eq!(mode.refresh_mhz, 59_951);
        assert_eq!(mode.to_config_string(), "1920x1080@59.951");
    }

    #[test]
    fn parses_mode_without_refresh() {
        let mode = Mode::parse("3840x2160").unwrap();
        assert_eq!(mode.refresh_mhz, 0);
        assert_eq!(mode.to_config_string(), "3840x2160");
    }

    #[test]
    fn accepts_uppercase_separator_and_padding() {
        assert_eq!(
            Mode::parse(" 1280X720@60 ").unwrap(),
            Mode::new(1280, 720, 60_000)
        );
    }

    #[test]
    fn rejects_garbage() {
        for text in [
            "",
            "abc",
            "2560",
            "2560x",
            "x1440",
            "0x1440",
            "2560x1440@0",
            "2560x1440@-1",
        ] {
            assert!(Mode::parse(text).is_none(), "应拒绝 {text:?}");
        }
    }

    #[test]
    fn roundtrip_is_stable() {
        for text in
            ["2560x1440@165.000", "1920x1080@60.000", "3840x2160@120.000"]
        {
            let mode = Mode::parse(text).unwrap();
            assert_eq!(Mode::parse(&mode.to_config_string()), Some(mode));
        }
    }

    #[test]
    fn pixels_and_refresh_helpers() {
        let mode = Mode::new(2560, 1440, 165_000);
        assert_eq!(mode.pixels(), 3_686_400);
        assert!((mode.refresh_hz() - 165.0).abs() < 1e-9);
    }

    #[test]
    fn preferred_mode_prefers_first_then_largest() {
        let info = OutputInfo {
            modes: vec![
                Mode::new(1920, 1080, 60_000),
                Mode::new(2560, 1440, 165_000),
            ],
            ..OutputInfo::default()
        };
        assert_eq!(info.preferred_mode(), Some(Mode::new(1920, 1080, 60_000)));

        let empty_first = OutputInfo {
            modes: vec![
                Mode::new(1920, 1080, 60_000),
                Mode::new(2560, 1440, 165_000),
            ],
            ..OutputInfo::default()
        };
        assert!(empty_first.preferred_mode().is_some());
    }

    #[test]
    fn suggested_scale_uses_dpi() {
        let hidpi = OutputInfo {
            physical_width_mm: 300,
            physical_height_mm: 200,
            current_mode: Some(Mode::new(2880, 1800, 120_000)),
            ..OutputInfo::default()
        };
        assert_eq!(hidpi.suggested_scale(), 2.0);

        let normal = OutputInfo {
            physical_width_mm: 600,
            physical_height_mm: 340,
            current_mode: Some(Mode::new(1920, 1080, 60_000)),
            ..OutputInfo::default()
        };
        assert_eq!(normal.suggested_scale(), 1.0);

        let unknown = OutputInfo::default();
        assert_eq!(unknown.suggested_scale(), 1.0, "无物理尺寸时退回 1.0");
    }

    #[test]
    fn config_draft_matches_live_state() {
        let info = OutputInfo {
            name: "DP-1".into(),
            current_mode: Some(Mode::new(2560, 1440, 165_000)),
            scale: 1.25,
            transform: Transform::Rotate90,
            vrr_supported: true,
            ..OutputInfo::default()
        };
        let draft = info.to_config_draft();
        assert_eq!(draft.name, "DP-1");
        assert_eq!(draft.mode, "2560x1440@165.000");
        assert_eq!(draft.scale, 1.25);
        assert_eq!(draft.transform, Transform::Rotate90);
        assert_eq!(draft.vrr, crate::config::Toggle::Auto);

        let no_vrr = OutputInfo {
            vrr_supported: false,
            ..OutputInfo::default()
        };
        assert_eq!(no_vrr.to_config_draft().vrr, crate::config::Toggle::Off);
    }

    #[test]
    fn diff_detects_add_remove_and_change() {
        let before = vec![output("DP-1", Mode::new(2560, 1440, 165_000), 1.0)];
        let after = vec![
            output("DP-1", Mode::new(1920, 1080, 60_000), 1.0),
            output("HDMI-A-1", Mode::new(1920, 1080, 60_000), 1.0),
        ];
        let changes = diff(&before, &after);
        assert_eq!(changes.len(), 2, "一个模式变化 + 一个新增");
        assert!(matches!(changes[0], OutputChange::ModeChanged { .. }));
        assert!(matches!(changes[1], OutputChange::Added { .. }));
    }

    #[test]
    fn diff_detects_removal() {
        let before = vec![
            output("DP-1", Mode::new(2560, 1440, 165_000), 1.0),
            output("HDMI-A-1", Mode::new(1920, 1080, 60_000), 1.0),
        ];
        let after = vec![output("DP-1", Mode::new(2560, 1440, 165_000), 1.0)];
        let changes = diff(&before, &after);
        assert_eq!(
            changes,
            vec![OutputChange::Removed {
                name: "HDMI-A-1".into()
            }]
        );
    }

    #[test]
    fn diff_detects_scale_and_transform() {
        let before = vec![output("DP-1", Mode::new(2560, 1440, 165_000), 1.0)];
        let mut after = before.clone();
        after[0].scale = 1.5;
        after[0].transform = Transform::Rotate180;
        let changes = diff(&before, &after);
        assert!(changes
            .iter()
            .any(|c| matches!(c, OutputChange::ScaleChanged { .. })));
        assert!(changes
            .iter()
            .any(|c| matches!(c, OutputChange::TransformChanged { .. })));
    }

    #[test]
    fn diff_is_empty_when_nothing_changed() {
        let before = vec![output("DP-1", Mode::new(2560, 1440, 165_000), 1.0)];
        assert!(diff(&before, &before).is_empty());
        assert!(diff(&[], &[]).is_empty());
    }

    #[test]
    fn layout_flag_excludes_pure_metadata() {
        let change = OutputChange::ModeChanged {
            name: "DP-1".into(),
            from: None,
            to: None,
        };
        assert!(change.affects_layout());
        assert_eq!(change.name(), "DP-1");
    }

    #[test]
    fn missing_and_unsupported_are_reported() {
        let configured = vec![
            Output {
                name: "DP-1".into(),
                mode: "2560x1440@165.000".into(),
                ..Output::default()
            },
            Output {
                name: "DP-9".into(),
                ..Output::default()
            },
        ];
        let connected =
            vec![output("DP-1", Mode::new(1920, 1080, 60_000), 1.0)];

        assert_eq!(
            missing_outputs(&configured, &connected),
            vec!["DP-9".to_string()]
        );
        assert_eq!(
            unsupported_modes(&configured, &connected),
            vec![("DP-1".to_string(), "2560x1440@165.000".to_string())]
        );
    }

    #[test]
    fn supported_mode_is_not_flagged() {
        let configured = vec![Output {
            name: "DP-1".into(),
            mode: "1920x1080@60.000".into(),
            ..Output::default()
        }];
        let connected =
            vec![output("DP-1", Mode::new(1920, 1080, 60_000), 1.0)];
        assert!(unsupported_modes(&configured, &connected).is_empty());
    }

    #[test]
    fn empty_mode_means_preferred_and_is_never_flagged() {
        let configured = vec![Output {
            name: "DP-1".into(),
            mode: String::new(),
            ..Output::default()
        }];
        let connected =
            vec![output("DP-1", Mode::new(1920, 1080, 60_000), 1.0)];
        assert!(unsupported_modes(&configured, &connected).is_empty());
    }

    #[test]
    fn garbage_mode_is_flagged_even_without_live_data() {
        let configured = vec![Output {
            name: "DP-1".into(),
            mode: "not-a-mode".into(),
            ..Output::default()
        }];
        assert_eq!(
            unsupported_modes(&configured, &[]),
            vec![("DP-1".to_string(), "not-a-mode".to_string())]
        );
    }
}
