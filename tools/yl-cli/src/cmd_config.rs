//! `init` / `render` / `theme` / `doctor` 四个命令的实现。
//!
//! 四个命令都围绕同一份真相源：读 `config.toml`，算出要落盘的内容，再交给
//! `yl_core::render::write_all` 与 `yl_core::paths::atomic_write` 写下去。
//! 这里不自己拼路径、也不逐文件写——派生目录的布局与「原子覆盖 + 生成物头」
//! 的约定全在 `yl-core` 里，命令行只负责决定内容。

use std::process::Command;

use anyhow::{bail, Context};
use serde_json::json;
use yl_core::contrast::{contrast_ratio, WCAG_MIN};
use yl_core::palette::Palette;
use yl_core::paths;
use yl_core::render::{render_all, write_all, RenderInput};
use yl_core::tonal::{TonalSet, TONES};
use yl_core::ThemePreset;
use yl_ipc::{transport, Request};

use crate::support;

/// 带注释的默认配置。`init` 直接落盘这份内容。
pub const TEMPLATE: &str = r#"# yl-niri-shell 唯一配置真相源。
# 改完执行 `yl render` 即可让状态栏、终端、通知、niri 全部热更新。

version = 1

[theme]
# auto 会按壁纸平均亮度自动选深浅，也可写 "dark" / "light"。
mode = "auto"
# 固定配色方案：auto 跟随壁纸取色，也可写 "nord" / "catppuccin" / "gruvbox" / "m3"。
# 命令行等价：`yl theme --set nord`。
preset = "auto"
# 强调色饱和度倍数，1.0 为原样，范围 0.60–1.40。
chroma_boost = 1.0
# 表面色向种子色偏色的程度，0.04–0.45。
surface_tint = 0.22
# 留空表示从壁纸自动取三个种子色；填满三个十六进制值则覆盖自动取色。
seeds = []
# 主题色按 Material 3 展开成 6 条 0–100 的 13 级色阶（tone 即 CIE L*）。
# 想看完整调色板执行 `yl theme --palette`，导出色值加 `--json`。

[wallpaper]
# "yl" 用自研壁纸守护，"swww" 退回外部后端。
backend = "yl"
# 壁纸来源："builtin" 用内置风格，"file" 用 path 指向的本地图片。
# 设置窗口的壁纸页可以直接切换，命令行等价：`yl wall set <图片>`。
source = "builtin"
path = "~/Pictures/Wallpapers/default.png"
dir = "~/Pictures/Wallpapers"
# 内置壁纸风格，选 "builtin" 时使用；文件模式下图片缺失也拿它兜底。
# 可选 "aurora" / "dusk" / "dune" / "mist" / "beach" / "rivernight"，写 "none" 关闭。
generate = "aurora"
auto_rotate = false
rotate_minutes = 10
# "name" 按文件名顺序，"random" 打乱且不重复。
rotate_order = "name"
# 这三项也能用命令改：`yl wall auto true` / `yl wall interval 30` / `yl wall order random`。
# "none" / "fade" / "wipe"
transition = "fade"
transition_ms = 400

[display]
# 未在 outputs 中出现的显示器使用的缩放。
default_scale = 1.0

# Wayland 客户端不能自己切显示模式，所以这里写的是 niri output 段的前端；
# 改完由 yl render 重新生成 niri.kdl 并让 niri 重载。
# 连接器名用 `niri msg outputs` 查（或 `yl display list`）。mode 留空 = 用显示器首选模式。
# 命令行等价：`yl display set DP-1 2560x1440@165`、`yl display scale DP-1 1.5`、
# `yl display hdr DP-1 on`，三者都只改这里，不碰 niri 内部状态。
# [[display.outputs]]
# name = "DP-1"
# enabled = true
# mode = "2560x1440@165.000"
# scale = 1.0
# # "normal" / "90" / "180" / "270" / "flipped" / "flipped-90" / "flipped-180" / "flipped-270"
# transform = "normal"
# x = 0
# y = 0
# # "auto" / "on" / "off"；auto 由 yl 按显示器能力决定。
# vrr = "auto"
# # HDR 需要 niri 的 color-management 支持，不确定就保持 "auto"。
# hdr = "auto"
# background = ""

[cursor]
# XCursor 主题名，留空沿用系统默认。
# `yl cursor list` 列出已安装主题，`yl cursor set Bibata-Modern-Ice` 直接写回这里；
# `yl cursor size 32` 改大小。光标最终由合成器按 XCURSOR_THEME / XCURSOR_SIZE 选择。
theme = ""
size = 24

[bar]
# "yl-bar" 为自研状态栏，"waybar" 为逃生舱。
backend = "yl-bar"
# "islands" 三段胶囊，"fullbar" 整条通栏。
style = "islands"
# "top" / "bottom" / "left" / "right"：顶底为横向条，左右为竖向条。
position = "top"
height = 38
# 栏与屏幕边缘的间距；收小数，1.5 表示半像素。
margin_top = 2.0
# 窗口、浮层与栏之间的间距，可与上面那档分开调。
window_gap = 3.0
margin_side = 12
island_radius = 20
chip_radius = 14
bar_alpha = 0.50
chip_alpha = 0.62
# "glass" 半透明玻璃（透出壁纸）、"tonal" 不透明容器色、"solid" 实心纯色。
# 抽屉（音量面板、托盘浮层）始终是实心同色系，只随档位换底色。
surface = "glass"
font = "Adwaita Sans"
font_size = 13
# 时钟显示到秒；只改秒时状态栏只提交时钟岛屿那一小块脏区，代价可以忽略。
clock_seconds = true
# 时钟左侧显示日期（12/22）。
clock_date = true
# 时钟右侧显示天气图标与气温，需要联网。
weather = true
# 停靠栏（yl-dock）的显示方式：always 常驻 / autohide 自动隐藏 / hidden 不启动。
# 设置里这个开关归「插件」页——它是有独立进程的可选组件，hidden 就等于卸载。
dock = "always"

[bar.modules]
window = true
media = true
metrics = true
network = true
audio = true
mic = true
ime = true
tray = true
bluetooth = true
updates = true

[layout]
gaps = 16
radius = 16
column_width = 0.5
# "never" / "overflow" / "always"
center_column = "never"
# niri 暂不支持背景模糊，此项保留。
blur = true
blur_noise = 0.04
blur_saturation = 1.45

[input]
kbd_repeat_delay = 120
kbd_repeat_rate = 25
mouse_accel = 0.0
mouse_scroll = 1.0
touchpad_accel = 0.0
natural_scroll = true

[keys]
# "auto" 按 niri 主配置现状自动决定：主配置已有 binds 段就只写 yl 专属键位，
# 否则连窗口 / 工作区 / 媒体键一起写。"full" / "addon" 可强制指定。
mode = "auto"
# 以下均为 niri 键位写法，留空字符串即不绑定。默认全部挂在 Mod+Alt 下，
# 避开 niri 原厂配置已占用的键位，片段追加进原厂配置不会产生重复键位。
terminal = "Mod+Alt+Return"
launcher = "Mod+Alt+D"
clipboard = "Mod+Alt+V"
quick = "Mod+Alt+Q"
calendar = "Mod+Alt+C"
files = "Mod+Alt+E"
settings = "Mod+Alt+P"
monitor = "Mod+Alt+T"
note = "Mod+Alt+N"
pic = "Mod+Alt+I"
music = "Mod+Alt+M"
video = "Mod+Alt+F"
record = "Mod+Alt+R"
lock = "Mod+Alt+Shift+L"
shot_region = "Mod+Alt+Shift+S"
shot_screen = "Mod+Alt+Print"
doctor = "Mod+Alt+Delete"

[term]
# "yl-term" 为自研终端，"alacritty" 退回外部后端。
backend = "yl-term"
font = "Adwaita Mono"
font_size = 11
opacity = 0.50
padding = 12
scrollback = 10000

[notify]
backend = "yl-notify"
timeout = 3
# 通知贴哪个角："top-right" / "top-left" / "bottom-right" / "bottom-left" /
# "top-center"。设置窗口的通知页也能直接改。
position = "top-right"

[music]
# "yl-music" 为自研播放器，"mpd" 退回外部守护进程。
backend = "yl-music"
# 曲库根目录，启动时递归扫描。
library = "~/Music"
# 主视图："vinyl" 唱片 / "spectrum" 频谱 / "lyrics" 歌词 / "list" 列表。
view = "vinyl"
# 频谱柱数，8..128。
spectrum_bars = 48
# 柱高保持系数，0.30..0.98；越小落得越快。
spectrum_decay = 0.72
# 界面配色取自专辑封面。
theme_from_cover = true
# 暴露 org.mpris.MediaPlayer2，供 playerctl 与状态栏控制。
mpris = true

[video]
# "yl-video" 为自研播放器，"mpv" 退回外部播放器。
backend = "yl-video"
# 初始音量，0.0..1.0。
volume = 0.80
# 自动加载同名外挂字幕（.srt）。
subtitles = true
# 字幕字号相对窗口高度的比例，0.02..0.08。
subtitle_scale = 0.035
# 画面适配："fit" 完整显示 / "fill" 裁切铺满 / "original" 原始尺寸。
fit = "fit"
# 单次快进 / 快退的秒数，1..60。
seek_step = 5.0
# 解码交给 ffmpeg 的硬件加速，失败时自动回退软解。
hardware = true

[record]
# "yl-record" 为自研录屏界面，底层采集仍交给 wf-recorder。
backend = "yl-record"
# 输出目录，文件名按时间戳自动生成。
dir = "~/Videos/Recordings"
# 容器格式："mp4"（H.264） / "webm"（VP9）。
format = "mp4"
# 帧率，15..120。
fps = 30
# 视频码率（kbps），1000..50000。
bitrate = 8000
# 录制系统音频。
capture_audio = true
# 录制麦克风。
capture_mic = false
# 画面中保留鼠标指针。
show_cursor = true
# 开始前的倒计时秒数，0..10。
countdown = 3

[motion]
# 动画总开关；关掉后所有过渡直接切终值。
enabled = true
# 动画采样率，60 / 90 / 120。
fps = 120
# 无障碍 / 省电场景置 true，等价于关掉动画。
reduce_motion = false
# "snappy" / "standard" / "gentle"
durations = "standard"
# Material 3 动效方案："standard"（MaterialTheme 默认，线性不弹）
# 或 "expressive"（MaterialExpressiveTheme 默认，轻微回弹）。
scheme = "standard"
# 浮层浮出的弹簧刚度与阻尼比（1.0 为临界阻尼，无回弹）。
panel_spring = 320.0
panel_damping = 0.82
# 列表滚动与高亮跟随系数，越小越黏。
list_lerp = 0.28
# 通知进出时长（毫秒）。
toast_ms = 180
# 透传给 niri 的窗口开关与工作区切换时长（毫秒）。
niri_window_open = 180
niri_window_close = 150
niri_workspace_ms = 220

[idle]
enabled = true
# 以下单位均为秒，0 表示不触发。
dim_after = 300
lock_after = 600
suspend_after = 0

[night]
enabled = false
temp = 4200

[power]
# "auto" 按硬件能力自适应：有电池/盖子走笔记本，否则走台式机。
# 也可以强制 "laptop" / "desktop"。
profile = "auto"
# 合盖动作："auto" / "suspend" / "ignore" / "lock"。
# auto 规则：接电+有外接显示器不动作，接电无外接显示器只锁屏，用电池则挂起。
lid_action = "auto"
# 低电量提醒阈值（百分比），5..50。
low_percent = 15
# 极低电量阈值（百分比，0 = 关闭），必须小于 low_percent。
critical_percent = 5
# 极低电量动作："notify" / "suspend" / "hibernate" / "shutdown"。
critical_action = "notify"
# 充电上限（百分比，0 = 不限制）；仅支持 charge_control_end_threshold 的笔记本生效。
charge_limit = 0
# 电池模式下空闲时长按此百分比缩短，10..100。
battery_idle_scale = 50
# 台式机是否允许空闲挂起；默认 false，避免照抄笔记本配置后台式机睡过去。
desktop_allow_suspend = false

[plugins]
# 可选能力的安装与卸载开关：关掉的插件不再随会话启动，也不再发网络请求。
# 输入法（yl-ime）：关掉后 niri.kdl 不再拉起它，重启或重载配置后生效。
ime = true
# 天气：关掉后状态栏不显示天气，也不再联网拉取。
weather = true
# 天气城市，空串表示按公网 IP 自动定位；也可以写中文城市名，如 "北京"。
weather_city = ""
"#;

/// 生成默认配置与目录树。
pub fn init(force: bool) -> anyhow::Result<()> {
    paths::ensure_dirs()?;
    let path = paths::config_file();

    if path.exists() && !force {
        println!("已存在 {}，未覆盖（如需重置加 --force）", path.display());
    } else {
        paths::atomic_write(&path, TEMPLATE)?;
        println!("已写入 {}", path.display());
    }

    render(false)?;
    Ok(())
}

/// 渲染全部派生配置。
pub fn render(dry_run: bool) -> anyhow::Result<()> {
    let mut config = support::load_config()?;
    yl_core::render::resolve_key_mode(&mut config);
    let palette = support::build_palette(&config, None);
    let files = render_all(&RenderInput {
        config: &config,
        palette: &palette,
    });

    if dry_run {
        for file in &files {
            println!("=== {} ===", file.name);
            println!("{}", file.contents);
        }
        return Ok(());
    }

    // 采样结果与派生配置一起落盘：各组件读它来「跟随壁纸」，命令行自己渲染时
    // 也必须把它写对，否则没有 `yld` 在跑的场景下界面会退回默认种子色。
    match support::wallpaper_sample(&config, None) {
        Some(sample) => {
            if let Err(error) = yl_core::sample_state::save(sample) {
                eprintln!("写入壁纸采样失败：{error}");
            }
        }
        None => yl_core::sample_state::clear(),
    }

    write_all(&files)?;
    println!(
        "已生成 {} 个派生文件到 {}",
        files.len(),
        paths::generated_dir().display()
    );
    // 启动器条目属于 XDG 应用目录，和派生配置不同路：单独写一遍，
    // 这样装完就能在启动器里按 `yl` 搜到全部组件。
    let apps = yl_core::render::write_app_entries()?;
    println!(
        "已更新 {} 个启动器条目到 {}",
        apps,
        paths::data_home().join("applications").display()
    );
    Ok(())
}

/// 打印当前色板。
///
/// 默认输出 16 个语义角色；`--palette` 改为输出 Material 3 的 13 级色阶
/// 调色板（6 条色阶 × tone 0–100），与 `yl render` 实际使用的颜色同源。
pub fn theme(
    json_output: bool,
    wall: Option<String>,
    show_palette: bool,
) -> anyhow::Result<()> {
    let config = support::load_config()?;
    let override_wall = wall.map(|p| paths::expand_tilde(&p));
    let input = support::build_input(&config, override_wall.as_deref());
    let palette = yl_core::palette::generate(&input);

    if show_palette {
        let set = TonalSet::build(
            input.seeds,
            input.chroma_boost,
            input.surface_tint,
        );
        if json_output {
            println!(
                "{}",
                serde_json::to_string_pretty(&tonal_json(&palette, &set))?
            );
        } else {
            print_tonal(&set, input.dark);
        }
        return Ok(());
    }

    if json_output {
        println!("{}", serde_json::to_string_pretty(&palette_json(&palette))?);
        return Ok(());
    }

    println!("模式：{}", if palette.dark { "深色" } else { "浅色" });
    println!("预设：{}", yl_core::preset::label(config.theme.preset));
    for (name, value) in palette_pairs(&palette) {
        support::print_kv(name, &value.to_hex());
    }
    Ok(())
}

/// 切换主题预设：写回 `config.toml` 并让守护重载。
///
/// 只改 `[theme] preset` 一行，其余用户手写内容原样保留；派生配置由 `yld`
/// 重载时重新渲染，和设置界面走同一条链路。
pub fn set_preset(name: &str) -> anyhow::Result<()> {
    let Some(preset) = ThemePreset::parse(name) else {
        bail!(
            "未知主题预设 `{name}`，可选：auto、nord、catppuccin、gruvbox、m3"
        );
    };
    let path = paths::config_file();
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("读取 {} 失败", path.display()))?;
    let patched =
        yl_core::toml_patch::set_str(&text, "theme", "preset", preset.name());
    if patched == text {
        println!("主题预设已是 {}", preset.name());
        return Ok(());
    }
    paths::atomic_write(&path, &patched)?;
    match transport::send_request(&Request::Reload) {
        Ok(_) => println!(
            "主题预设已切换为 {}（{}）",
            preset.name(),
            yl_core::preset::label(preset)
        ),
        Err(_) => {
            println!("已写入配置，但 yld 未运行，执行 `yl render` 后生效")
        }
    }
    Ok(())
}

/// 终端是否支持 24 位真彩（同时尊重 `NO_COLOR`）。
fn ansi_color() -> bool {
    use std::io::IsTerminal;
    if std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    std::io::stdout().is_terminal()
}

/// 以色块网格打印调色板；非终端环境退化为十六进制表格。
fn print_tonal(set: &TonalSet, dark: bool) {
    let color = ansi_color();
    println!(
        "调色板（tone 即 CIE L*：同一列在任何色相下亮度一致，{}主题）",
        if dark { "深色" } else { "浅色" }
    );

    if color {
        print!("  {:<16}", "");
        for tone in TONES {
            print!("{:>4}", tone);
        }
        println!();
    }

    for (name, palette) in set.rows() {
        print!("  {:<16}", name);
        if color {
            for tone in &palette.tones {
                print!(
                    "\x1b[48;2;{r};{g};{b}m    \x1b[0m",
                    r = tone.r,
                    g = tone.g,
                    b = tone.b
                );
            }
        } else {
            for tone in &palette.tones {
                print!("{:<8}", tone.to_hex());
            }
        }
        println!();
    }

    if color {
        println!("  提示：`yl theme --palette --json` 可导出全部十六进制值");
    }
}

fn tonal_json(palette: &Palette, set: &TonalSet) -> serde_json::Value {
    let mut rows = serde_json::Map::new();
    for (name, tonal) in set.rows() {
        rows.insert(name.into(), json!(tonal.hexes()));
    }
    let mut root = palette_json(palette);
    if let Some(map) = root.as_object_mut() {
        map.insert("tones".into(), json!(TONES));
        map.insert("tonal".into(), serde_json::Value::Object(rows));
    }
    root
}

fn palette_pairs(palette: &Palette) -> Vec<(&'static str, yl_core::Rgb)> {
    vec![
        ("primary", palette.primary),
        ("on_primary", palette.on_primary),
        ("primary_container", palette.primary_container),
        ("on_primary_container", palette.on_primary_container),
        ("secondary", palette.secondary),
        ("tertiary", palette.tertiary),
        ("surface", palette.surface),
        ("surface_container", palette.surface_container),
        ("surface_container_high", palette.surface_container_high),
        ("on_surface", palette.on_surface),
        ("on_surface_variant", palette.on_surface_variant),
        ("outline", palette.outline),
        ("outline_variant", palette.outline_variant),
        ("glass_highlight", palette.glass_highlight),
        ("error", palette.error),
        ("on_error", palette.on_error),
    ]
}

fn palette_json(palette: &Palette) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    map.insert("dark".into(), json!(palette.dark));
    for (name, value) in palette_pairs(palette) {
        map.insert(name.into(), json!(value.to_hex()));
    }
    serde_json::Value::Object(map)
}

/// 对比度必须全部达标的前景/背景对。
fn contrast_pairs(
    palette: &Palette,
) -> Vec<(&'static str, yl_core::Rgb, yl_core::Rgb)> {
    vec![
        ("primary/on_primary", palette.primary, palette.on_primary),
        ("surface/on_surface", palette.surface, palette.on_surface),
        (
            "primary_container/on_primary_container",
            palette.primary_container,
            palette.on_primary_container,
        ),
        (
            "secondary/on_secondary",
            palette.secondary,
            palette.on_secondary,
        ),
        (
            "tertiary/on_tertiary",
            palette.tertiary,
            palette.on_tertiary,
        ),
        ("error/on_error", palette.error, palette.on_error),
        (
            "surface_container/on_surface_variant",
            palette.surface_container,
            palette.on_surface_variant,
        ),
    ]
}

/// 单项自检的结果等级。
///
/// 分三档而不是布尔：像「没装光标主题」「不在 niri 会话里」这类情况属于
/// 功能缺失而非环境损坏，一律判失败会让 `yl doctor` 在正常机器上也报错，
/// 用户很快就会忽略整份报告。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Ok,
    Warn,
    Fail,
}

struct Check {
    name: &'static str,
    level: Level,
    detail: String,
}

impl Check {
    fn new(name: &'static str, ok: bool, detail: impl Into<String>) -> Self {
        Self {
            name,
            level: if ok { Level::Ok } else { Level::Fail },
            detail: detail.into(),
        }
    }

    /// 不影响整体结论的提示项。
    fn warn(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            level: Level::Warn,
            detail: detail.into(),
        }
    }
}

/// 环境与配置自检。
pub fn doctor() -> anyhow::Result<()> {
    let mut checks: Vec<Check> = Vec::new();

    let config = match support::load_config() {
        Ok(config) => {
            checks.push(Check::new(
                "config.toml",
                true,
                paths::config_file().display().to_string(),
            ));
            Some(config)
        }
        Err(err) => {
            checks.push(Check::new("config.toml", false, err.to_string()));
            None
        }
    };

    let generated = paths::generated_dir();
    let core_files =
        ["niri.kdl", "yl-bar.toml", "yl-term.toml", "yl-notify.toml"];
    let missing: Vec<&str> = core_files
        .iter()
        .copied()
        .filter(|name| !generated.join(name).exists())
        .collect();
    checks.push(Check::new(
        "派生文件",
        missing.is_empty(),
        if missing.is_empty() {
            format!("{} 个齐全", core_files.len())
        } else {
            format!("缺少 {}", missing.join(", "))
        },
    ));

    // 启动器条目：直接用启动器的解析器数一遍，「装好了却搜不到」是最容易
    // 踩的坑，这里按名字前缀核对，比只看文件存在更接近真实表现。
    let expected = yl_core::render::apps::render().len();
    let present = yl_core::desktop::scan(&[paths::data_home()])
        .iter()
        .filter(|entry| entry.name.starts_with("YL-"))
        .count();
    checks.push(Check::new(
        "启动器条目",
        present >= expected,
        match present >= expected {
            true => format!("{present} 个齐全"),
            false => format!("{present}/{expected} 个，执行 yl render 补齐"),
        },
    ));

    checks.push(match support::which("niri") {
        Some(path) => Check::new("niri", true, path.display().to_string()),
        None => Check::new("niri", false, "未找到，请安装 niri"),
    });

    let niri_config = paths::config_home().join("niri").join("config.kdl");
    let include_line = paths::generated_dir().join("niri.kdl");
    let includes_us = paths::read_to_string(&niri_config)
        .map(|text| text.contains(&include_line.display().to_string()))
        .unwrap_or(false);
    checks.push(Check::new(
        "niri 配置引入",
        includes_us,
        niri_config.display().to_string(),
    ));

    // niri 把重复键位当硬错误：整份配置会被忽略并回落到内置默认配置（niri 自带的
    // fuzzel / waybar 键位），托管片段等于没生效。这里直接跑一次 `niri validate`，
    // 把 niri 自己的报错带出来，省得用户对着一个「看起来像终端」的浮层猜。
    if niri_config.exists() {
        if let Some(niri) = support::which("niri") {
            let output = Command::new(&niri)
                .arg("validate")
                .arg("-c")
                .arg(&niri_config)
                .output();
            checks.push(match output {
                Ok(out) if out.status.success() => {
                    Check::new("niri 配置校验", true, "niri 接受当前配置".to_string())
                }
                Ok(out) => {
                    let text = String::from_utf8_lossy(&out.stderr);
                    let picked = text
                        .lines()
                        .map(str::trim)
                        .filter(|line| line.contains('×'))
                        .max_by_key(|line| line.contains("duplicate"));
                    let detail = picked
                        .map(|line| {
                            line.trim_start_matches("Error:")
                                .trim()
                                .trim_start_matches('×')
                                .trim()
                                .to_string()
                        })
                        .unwrap_or_else(|| "niri validate 未通过".to_string());
                    Check::new(
                        "niri 配置校验",
                        false,
                        format!(
                            "{}；niri 会整份忽略该配置，可用 install.sh --takeover-niri-config 接管",
                            detail
                        ),
                    )
                }
                Err(err) => Check::warn("niri 配置校验", err.to_string()),
            });
        }
    }

    // 片段里所有键位都写成 `sh -lc "exec yl ..."`。登录 shell 的 PATH 里没有
    // `~/.local/bin` 时键位会静默失效（niri 不会报错，按下去毫无反应），所以按
    // 完全相同的方式探一次，而不是只检查二进制文件在不在。
    checks.push(match Command::new("sh")
        .arg("-lc")
        .arg("command -v yl")
        .output()
    {
        Ok(out) if out.status.success() => {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            Check::new("登录 shell PATH", true, path)
        }
        Ok(_) => Check::warn(
            "登录 shell PATH",
            "sh -lc 找不到 yl，键位会静默失效；把 export PATH=\"$HOME/.local/bin:$PATH\" 写进 ~/.profile",
        ),
        Err(err) => Check::warn("登录 shell PATH", err.to_string()),
    });

    if let Some(config) = &config {
        let wall = paths::expand_tilde(&config.wallpaper.path);
        let uses_file = config.wallpaper.uses_file();
        // 缺壁纸不致命：内置模式本来就靠 generate，文件模式缺图也有它兜底。
        checks.push(if uses_file && wall.is_file() {
            Check::new("壁纸", true, wall.display().to_string())
        } else if let Some(style) = config.wallpaper.generate_style() {
            let detail = if uses_file {
                format!(
                    "{} 不存在，将显示内置 {} 风格",
                    wall.display(),
                    style.name()
                )
            } else {
                format!("内置 {} 风格", style.name())
            };
            Check::new("壁纸", true, detail)
        } else {
            Check::warn(
                "壁纸",
                if uses_file {
                    format!(
                        "{} 不存在，且已关闭自动生成，桌面将无背景",
                        wall.display()
                    )
                } else {
                    String::from(
                        "内置壁纸已关闭（generate = \"none\"），桌面将无背景",
                    )
                },
            )
        });

        let palette = support::build_palette(config, None);
        let mut failures = Vec::new();
        for (name, bg, fg) in contrast_pairs(&palette) {
            let ratio = contrast_ratio(bg, fg);
            if ratio < WCAG_MIN {
                failures.push(format!("{name} {ratio:.2}"));
            }
        }
        checks.push(Check::new(
            "色板对比度",
            failures.is_empty(),
            if failures.is_empty() {
                format!(
                    "{} 组全部 ≥ {WCAG_MIN}",
                    contrast_pairs(&palette).len()
                )
            } else {
                format!("未达标：{}", failures.join("，"))
            },
        ));
    }

    let daemon = yl_ipc::transport::send_request(&yl_ipc::Request::Status);
    checks.push(match daemon {
        Ok(_) => Check::new("yld 守护", true, "运行中"),
        Err(_) => Check::new(
            "yld 守护",
            false,
            "未运行（由 niri 的 spawn-at-startup 拉起）",
        ),
    });

    // 逐个列一行会把自检撑成二十多行，所以聚合成一项：缺哪个直接点名。
    let components = [
        "yl-bar",
        "yl-dock",
        "yl-notify",
        "yl-term",
        "yl-lock",
        "yl-panel",
        "yl-files",
        "yl-settings",
        "yl-monitor",
        "yl-note",
        "yl-pic",
        "yl-music",
        "yl-video",
        "yl-record",
    ];
    let missing: Vec<&str> = components
        .iter()
        .copied()
        .filter(|name| support::sibling_binary(name).is_none())
        .collect();
    checks.push(Check::new(
        "组件二进制",
        missing.is_empty(),
        if missing.is_empty() {
            format!("{} 个齐全", components.len())
        } else {
            format!("缺少 {}，重跑 install.sh 即可", missing.join(", "))
        },
    ));

    for tool in ["wpctl", "nmcli"] {
        checks.push(match support::which(tool) {
            Some(path) => Check::new(tool, true, path.display().to_string()),
            None => Check::new(tool, false, "未安装"),
        });
    }

    checks.push(power_check());
    checks.push(display_check());
    checks.push(cursor_check());
    if let Some(config) = &config {
        checks.push(font_check(config));
    }

    println!("yl-niri-shell 自检");
    let mut failed = 0;
    let mut warned = 0;
    for check in &checks {
        match check.level {
            Level::Ok => {}
            Level::Warn => warned += 1,
            Level::Fail => failed += 1,
        }
        let tag = match check.level {
            Level::Ok => "ok",
            Level::Warn => "--",
            Level::Fail => "!!",
        };
        println!("  [{tag}] {:<16} {}", check.name, check.detail);
    }

    if failed == 0 {
        if warned == 0 {
            println!("\n结论：全部通过（{} 项）", checks.len());
        } else {
            println!(
                "\n结论：{} 项通过，{} 项提示，共 {} 项",
                checks.len() - warned,
                warned,
                checks.len()
            );
        }
        Ok(())
    } else {
        println!(
            "\n结论：{} 项未通过，{} 项提示，共 {} 项",
            failed,
            warned,
            checks.len()
        );
        bail!("自检未通过")
    }
}

/// 电源自检：报出机型与电池数量。
///
/// 只看硬件能力（有电池即笔记本），与策略层用的是同一份判断，
/// 避免自检说「笔记本」而实际策略按台式机运行这种自相矛盾。
fn power_check() -> Check {
    use yl_core::power::sysfs;
    let capabilities = sysfs::scan_capabilities();
    let batteries = sysfs::scan_batteries();
    match capabilities.form_factor() {
        yl_core::config::PowerProfile::Laptop => {
            if batteries.is_empty() {
                Check::warn(
                    "电源",
                    "识别为笔记本，但未读到电池，策略按插电运行",
                )
            } else {
                let percent = sysfs::summarize(
                    &batteries,
                    sysfs::scan_ac_online(),
                    false,
                    false,
                );
                Check::new(
                    "电源",
                    true,
                    format!(
                        "笔记本，{} 块电池，当前 {}%",
                        batteries.len(),
                        percent.percent
                    ),
                )
            }
        }
        _ => Check::new("电源", true, "台式机（无电池），永不休眠策略生效"),
    }
}

/// 显示器自检：查得到 niri 就顺带列出连接的显示器。
///
/// 查询失败不算失败项：`yl doctor` 可能在 tty 里跑，不在 niri 会话中时
/// 连不上 IPC 属于预期情况。
fn display_check() -> Check {
    if support::which("niri").is_none() {
        return Check::warn("显示器", "未找到 niri，无法查询");
    }
    match support::run_capture("niri", &["msg", "--json", "outputs"])
        .map_err(|error| error.to_string())
        .and_then(|json| {
            yl_core::display::from_niri_json(&json)
                .map_err(|error| error.to_string())
        }) {
        Ok(outputs) if outputs.is_empty() => {
            Check::warn("显示器", "未检测到输出")
        }
        Ok(outputs) => {
            let names: Vec<&str> =
                outputs.iter().map(|output| output.name.as_str()).collect();
            Check::new(
                "显示器",
                true,
                format!("{} 个：{}", outputs.len(), names.join("，")),
            )
        }
        Err(error) => Check::warn("显示器", format!("查询失败：{error}")),
    }
}

/// 光标主题自检：没有可用主题时提示，不判失败。
fn cursor_check() -> Check {
    let themes =
        yl_core::cursor::list_themes(&yl_core::cursor::default_roots());
    if themes.is_empty() {
        Check::warn("光标主题", "未安装任何主题，将使用系统默认光标")
    } else {
        let user = themes.iter().filter(|theme| !theme.system).count();
        Check::new(
            "光标主题",
            true,
            format!("{} 个可用（用户目录 {user} 个）", themes.len()),
        )
    }
}

/// 字体自检：报告配置家族实际解析到的文件，并检查中日韩覆盖。
///
/// 字体缺失不会让界面报错，只会静默回退到别的家族；把「实际用的是哪个文件」
/// 打出来，用户才能发现「配置写 Inter、实际渲染 Nimbus」这类偏差。
fn font_check(config: &yl_core::config::Config) -> Check {
    let engine = yl_ui::TextEngine::new(&config.bar.font, &config.term.font);
    let Some(path) = engine.loaded_path() else {
        return Check::new(
            "字体",
            false,
            format!("{} 未解析到任何字体文件", config.bar.font),
        );
    };
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("?");
    if engine.fallback_count() == 0 {
        return Check::warn(
            "字体",
            format!(
                "{} → {name}，但未找到中文字体，中日韩字形将缺失",
                config.bar.font
            ),
        );
    }
    Check::new(
        "字体",
        true,
        format!(
            "{} → {name}（中文回退 {} 个）",
            config.bar.font,
            engine.fallback_count()
        ),
    )
}

/// 供测试使用：把模板解析成配置。
#[cfg(test)]
mod tests {
    use std::path::Path;

    use yl_core::config::Config;

    use super::*;

    #[test]
    fn template_is_valid_toml_and_matches_defaults() {
        let config =
            Config::from_toml_str(TEMPLATE).expect("模板必须是合法配置");
        assert_eq!(config.version, yl_core::config::CURRENT_VERSION);
        assert_eq!(config.bar.height, 38);
        assert_eq!(config.term.backend, yl_core::config::TermBackend::YlTerm);
    }

    #[test]
    fn template_covers_every_section() {
        for section in [
            "[theme]",
            "[wallpaper]",
            "[display]",
            "[cursor]",
            "[bar]",
            "[bar.modules]",
            "[layout]",
            "[input]",
            "[keys]",
            "[term]",
            "[notify]",
            "[music]",
            "[video]",
            "[record]",
            "[motion]",
            "[idle]",
            "[night]",
            "[power]",
            "[plugins]",
        ] {
            assert!(TEMPLATE.contains(section), "模板缺少 {section}");
        }
    }

    #[test]
    fn template_keys_match_defaults() {
        let config =
            Config::from_toml_str(TEMPLATE).expect("模板必须是合法配置");
        assert_eq!(config.keys, yl_core::config::Keys::default());
    }

    #[test]
    fn template_power_values_match_defaults() {
        let config =
            Config::from_toml_str(TEMPLATE).expect("模板必须是合法配置");
        assert_eq!(config.power, yl_core::config::Power::default());
    }

    #[test]
    fn template_display_and_cursor_match_defaults() {
        let config =
            Config::from_toml_str(TEMPLATE).expect("模板必须是合法配置");
        assert_eq!(config.display, yl_core::config::Display::default());
        assert_eq!(config.cursor, yl_core::config::Cursor::default());
        assert_eq!(config.wallpaper, yl_core::config::Wallpaper::default());
    }

    #[test]
    fn template_fonts_match_defaults() {
        // 模板与默认值漂移会让新装用户拿到一套字体、`yl init --force` 拿到另一套。
        let config =
            Config::from_toml_str(TEMPLATE).expect("模板必须是合法配置");
        assert_eq!(config.bar.font, yl_core::config::Bar::default().font);
        assert_eq!(config.term.font, yl_core::config::Term::default().font);
    }

    #[test]
    fn template_motion_values_match_defaults() {
        let config =
            Config::from_toml_str(TEMPLATE).expect("模板必须是合法配置");
        assert_eq!(config.motion, yl_core::config::Motion::default());
    }

    #[test]
    fn palette_json_has_all_colors() {
        let config = Config::default();
        let palette = support::build_palette(
            &config,
            Some(Path::new("/nonexistent.png")),
        );
        let value = palette_json(&palette);
        assert!(value.get("dark").is_some());
        for (name, _) in palette_pairs(&palette) {
            let hex = value.get(name).and_then(|v| v.as_str()).unwrap();
            assert!(hex.starts_with('#'), "{name} = {hex}");
        }
    }

    #[test]
    fn contrast_pairs_are_all_above_threshold() {
        let config = Config::default();
        for mode in [
            yl_core::config::ThemeMode::Dark,
            yl_core::config::ThemeMode::Light,
        ] {
            let mut config = config.clone();
            config.theme.mode = mode;
            let palette = support::build_palette(
                &config,
                Some(Path::new("/nonexistent.png")),
            );
            for (name, bg, fg) in contrast_pairs(&palette) {
                let ratio = contrast_ratio(bg, fg);
                assert!(ratio >= WCAG_MIN, "{name} 只有 {ratio:.2}");
            }
        }
    }
}
