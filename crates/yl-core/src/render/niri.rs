//! 渲染 niri 的 KDL 片段。
//!
//! 产物被 `~/.config/niri/config.kdl` 末尾的 `include` 引入，因此这里只写
//! 由 yl-niri-shell 托管的段落：布局、外观、输入、键位、会话启动。

use std::fmt::Write as _;

use super::{hex_a, RenderInput};
use crate::config::{
    BarBackend, BarPosition, CenterColumn, DockMode, NotifyBackend, Toggle,
};
use crate::paths;

/// 文件头。`include` 一行写绝对路径：niri 对相对路径的解析基准随调用方式
/// 变化（`niri validate` 与图形会话不一定一致），绝对路径两边都不会歧义。
fn head() -> String {
    let target = paths::generated_dir().join("niri.kdl");
    format!(
        "// 由 yl render 自动生成，请勿手动编辑。\n\
         // 改配置请编辑 {} 后重新渲染。\n\
         // 在 {} 末尾保留一行：\n\
         //   include \"{}\"\n\
         \n",
        paths::config_file().display(),
        paths::config_home().join("niri/config.kdl").display(),
        target.display()
    )
}

/// 生成完整 KDL 片段。
pub fn render(input: &RenderInput<'_>) -> String {
    let mut out = String::with_capacity(2048);
    out.push_str(&head());

    render_layout(&mut out, input);
    render_animations(&mut out, input);
    render_window_rules(&mut out, input);
    render_outputs(&mut out, input);
    render_environment(&mut out, input);
    render_input(&mut out, input);
    render_startup(&mut out, input);
    render_binds(&mut out, input);

    out
}

/// 输出段。Wayland 客户端不能自己切显示模式，所以这里只把 `[display]`
/// 翻译成 niri 的 `output` 块，由 niri 重载配置生效。
fn render_outputs(out: &mut String, input: &RenderInput<'_>) {
    let display = &input.config.display;

    let _ = writeln!(
        out,
        "// 显示器配置来自 config.toml 的 [display]；修改后 yl render 会让 niri 重载。"
    );
    if display.outputs.is_empty() {
        let _ = writeln!(
            out,
            "// 当前 [display].outputs 为空，输出排布完全交给 niri 自动决定。"
        );
        out.push('\n');
        return;
    }

    for output in &display.outputs {
        let _ = writeln!(out, "output \"{}\" {{", output.name);
        if !output.enabled {
            let _ = writeln!(out, "    off");
            let _ = writeln!(out, "}}");
            continue;
        }
        if !output.mode.is_empty() {
            let _ = writeln!(out, "    mode \"{}\"", output.mode);
        }
        let _ = writeln!(out, "    scale {:.2}", output.scale);
        if output.transform != crate::config::Transform::Normal {
            let _ =
                writeln!(out, "    transform \"{}\"", output.transform.kdl());
        }
        if output.has_position() {
            let _ = writeln!(
                out,
                "    position x={} y={}",
                output.x.unwrap_or(0),
                output.y.unwrap_or(0)
            );
        }
        if output.vrr.is_on() {
            let _ = writeln!(out, "    variable-refresh-rate");
        }
        if output.hdr.is_on() {
            // niri 26.04 的 output 段还没有 HDR 开关，写上 `hdr` 会让整份配置解析失败
            // （niri 直接忽略配置、回落到内置默认键位），所以只留注释占位。
            let _ = writeln!(
                out,
                "    // hdr 待 niri 提供 color-management 后由 yl render 写入"
            );
        }
        if !output.background.is_empty() {
            let _ =
                writeln!(out, "    background-color \"{}\"", output.background);
        }
        let _ = writeln!(out, "}}");
    }
    out.push('\n');

    if display.outputs.iter().any(|o| o.hdr == Toggle::On) {
        let _ = writeln!(
            out,
            "// 注意：HDR 需要 niri 的 color-management 支持，当前版本还没提供 output 开关，"
        );
        let _ = writeln!(
            out,
            "// 所以 [display] 里的 hdr = \"on\" 暂时只记录在 config.toml，不写进这份片段。"
        );
        out.push('\n');
    }
}

/// 环境变量段。光标主题必须通过 `environment` 交给 niri，才能传给所有客户端；
/// 只改 `~/.config/icons/default/index.theme` 对 Wayland 客户端并不完全可靠。
fn render_environment(out: &mut String, input: &RenderInput<'_>) {
    let cursor = &input.config.cursor;
    // 输入法这几项必须显式写：全局 `/etc/environment` 里留着 fcitx 的值时，
    // GTK/Qt 会按旧值去找 fcitx 的输入模块，顺带经 D-Bus 把 fcitx 拉起来，
    // 由它抢占输入法位置——yl-ime 随后被合成器告知「不可用」只能退出。
    // niri 的 environment 块设的是会话自身的环境，所有子进程继承，覆盖面最大。
    let _ =
        writeln!(out, "// 输入法走 Wayland 的 text-input 协议，交给 yl-ime。");
    let _ = writeln!(out, "environment {{");
    let _ = writeln!(out, "    GTK_IM_MODULE \"wayland\"");
    let _ = writeln!(out, "    QT_IM_MODULE \"wayland\"");
    let _ = writeln!(out, "    SDL_IM_MODULE \"none\"");
    let _ = writeln!(out, "    XMODIFIERS \"@im=none\"");
    if cursor.is_custom() {
        // 光标主题对所有 Wayland 客户端生效。
        let _ = writeln!(out, "    XCURSOR_THEME \"{}\"", cursor.theme);
        let _ = writeln!(out, "    XCURSOR_SIZE \"{}\"", cursor.size);
    }
    let _ = writeln!(out, "}}");
    out.push('\n');
}

fn center_column_value(mode: CenterColumn) -> &'static str {
    match mode {
        CenterColumn::Never => "never",
        CenterColumn::Overflow => "overflow",
        CenterColumn::Always => "always",
    }
}

fn render_layout(out: &mut String, input: &RenderInput<'_>) {
    let cfg = input.config;
    let palette = input.palette;

    // 这里刻意不写 `prefer-no-csd`：yl 组件自己画标题栏，但 niri 不画服务端
    // 装饰，一旦让客户端也放弃 CSD，Alacritty 这类依赖装饰的终端就既没有标题栏
    // 也没有关闭按钮，只能靠快捷键关窗。保留默认的 CSD 偏好，外部应用各自画
    // 自己的关闭按钮；窗口背景只由 `draw-border-with-background false` 负责。
    let _ = writeln!(out, "layout {{");
    let _ = writeln!(out, "    gaps {}", cfg.layout.gaps);
    let _ = writeln!(
        out,
        "    center-focused-column \"{}\"",
        center_column_value(cfg.layout.center_column)
    );
    let _ = writeln!(out, "    preset-column-widths {{");
    let _ = writeln!(out, "        proportion 0.33333");
    let _ = writeln!(out, "        proportion 0.5");
    let _ = writeln!(out, "        proportion 0.66667");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(
        out,
        "    default-column-width {{ proportion {:.4}; }}",
        cfg.layout.column_width
    );
    let _ = writeln!(out, "    focus-ring {{");
    let _ = writeln!(out, "        width 2");
    let _ = writeln!(
        out,
        "        active-color \"{}\"",
        hex_a(palette.primary, 0xFF)
    );
    let _ = writeln!(
        out,
        "        inactive-color \"{}\"",
        hex_a(palette.outline_variant, 0x66)
    );
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    border {{");
    let _ = writeln!(out, "        off");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    shadow {{");
    let _ = writeln!(out, "        on");
    let _ = writeln!(out, "        softness 30");
    let _ = writeln!(out, "        spread 5");
    let _ = writeln!(out, "        color \"{}\"", hex_a(palette.surface, 0x70));
    let _ = writeln!(out, "    }}");
    // 状态栏的 exclusive zone 让出的是整数预留，而窗口顶缘还会再加一道
    // `gaps`；此外 niri 算可用区时把 layer 的 margin 也算进去，那一像素
    // 边距要一起收掉。struts 正好补这几截：按「窗口顶缘 = 边距 + 厚度 +
    // 窗口间距」倒推，写成负数就是把工作区顶缘收回来。收小数是 niri 独有
    // 的能力，半像素才落得下去。
    let reserved = cfg.bar.height + cfg.bar.margin_top.ceil() as u32;
    let strut = cfg.bar.margin_top + cfg.bar.window_gap + cfg.bar.height as f64
        - f64::from(reserved)
        - cfg.bar.margin_top.floor()
        - cfg.layout.gaps as f64;
    if strut != 0.0 {
        let side = match cfg.bar.position {
            BarPosition::Top => "top",
            BarPosition::Bottom => "bottom",
            BarPosition::Left => "left",
            BarPosition::Right => "right",
        };
        let _ = writeln!(out, "    struts {{");
        let _ = writeln!(out, "        {side} {strut}");
        let _ = writeln!(out, "    }}");
    }
    let _ = writeln!(out, "}}");
    out.push('\n');

    let _ = writeln!(
        out,
        "// niri 目前不提供背景模糊，config.toml 的 layout.blur 保留供未来使用。"
    );
    let _ = writeln!(out, "// blur = {}", cfg.layout.blur);
    out.push('\n');

    let _ = writeln!(
        out,
        "screenshot-path \"~/Pictures/Screenshots/Screenshot from %Y-%m-%d %H-%M-%S.png\""
    );
    let _ = writeln!(out, "hotkey-overlay {{");
    let _ = writeln!(out, "    skip-at-startup");
    let _ = writeln!(out, "}}");
    out.push('\n');
}

/// 窗口打开着色器。
///
/// niri 26.04 起 `window-open` 支持 `custom-shader`：只要定义 `open_color`，
/// 窗口内容的采样就完全由它接管，uniform 由 niri 提供。默认动画是「绕窗口
/// 中心从 0.5 倍放大 + 淡入」，这里改成「绕窗口底边中点从 0.6 倍长出来」，
/// 观感是先快速撑开、再慢慢贴合，落在 M3 Expressive 的空间动效节奏上。
const OPEN_SHADER: &str = r"vec4 open_color(vec3 coords_geo, vec3 size_geo) {
    float p = clamp(niri_progress, 0.0, 1.0);
    float f = 0.60 + 0.40 * (1.0 - pow(1.0 - p, 3.0));
    vec2 anchor = vec2(0.5, 1.0);
    coords_geo = vec3(anchor + (coords_geo.xy - anchor) / f, 1.0);
    vec3 coords_tex = niri_geo_to_tex * coords_geo;
    vec4 color = texture2D(niri_tex, coords_tex.st);
    color *= smoothstep(0.0, 0.45, niri_clamped_progress);
    return color;
}";

/// 窗口关闭着色器：打开动画的逆过程，收向窗口底边中点并淡出。
const CLOSE_SHADER: &str = r"vec4 close_color(vec3 coords_geo, vec3 size_geo) {
    float p = clamp(niri_progress, 0.0, 1.0);
    float f = 1.0 - 0.40 * (p * p);
    vec2 anchor = vec2(0.5, 1.0);
    coords_geo = vec3(anchor + (coords_geo.xy - anchor) / f, 1.0);
    vec3 coords_tex = niri_geo_to_tex * coords_geo;
    vec4 color = texture2D(niri_tex, coords_tex.st);
    color *= 1.0 - smoothstep(0.35, 1.0, p);
    return color;
}";

/// 把着色器写成 KDL 原样字符串。
///
/// 用 `r"..."` 而不是文件路径：派生配置是唯一真相源，把着色器放在里面就
/// 不会出现「配置引用了不存在的文件」这种半套状态，也不用额外维护生成文件。
fn render_custom_shader(out: &mut String, source: &str) {
    let mut lines = source.lines();
    let first = lines.next().unwrap_or_default();
    let _ = writeln!(out, "        custom-shader r\"{first}");
    for line in lines {
        let _ = writeln!(out, "            {line}");
    }
    let _ = writeln!(out, "        \"");
}

fn render_animations(out: &mut String, input: &RenderInput<'_>) {
    let motion = &input.config.motion;

    let _ = writeln!(
        out,
        "// 窗口与工作区过渡交给 niri 自己做，时长与曲线由 [motion] 统一供给；"
    );
    let _ = writeln!(
        out,
        "// 组件自己表面内部的动画由 yl-ui::motion 负责，两者时间曲线要对齐。"
    );
    let _ = writeln!(out, "animations {{");
    if !motion.animated() {
        let _ = writeln!(out, "    off");
    } else {
        // 窗口开关用 `linear`：缓动由着色器自己算（先快后慢），niri 只按
        // 时间线性推进 niri_progress，避免两边各缓动一次变成「弹一下」。
        let _ = writeln!(out, "    window-open {{");
        let _ =
            writeln!(out, "        duration-ms {}", motion.niri_window_open);
        let _ = writeln!(out, "        curve \"linear\"");
        render_custom_shader(out, OPEN_SHADER);
        let _ = writeln!(out, "    }}");
        let _ = writeln!(out, "    window-close {{");
        let _ =
            writeln!(out, "        duration-ms {}", motion.niri_window_close);
        let _ = writeln!(out, "        curve \"linear\"");
        render_custom_shader(out, CLOSE_SHADER);
        let _ = writeln!(out, "    }}");
        let _ = writeln!(out, "    workspace-switch {{");
        let _ =
            writeln!(out, "        duration-ms {}", motion.niri_workspace_ms);
        let _ = writeln!(out, "        curve \"ease-out-expo\"");
        let _ = writeln!(out, "    }}");
    }
    let _ = writeln!(out, "}}");
    out.push('\n');
}

fn render_window_rules(out: &mut String, input: &RenderInput<'_>) {
    let cfg = input.config;
    let _ = writeln!(out, "// 全局圆角与裁剪，对应 Material 3 的容器轮廓。");
    let _ = writeln!(out, "window-rule {{");
    let _ = writeln!(out, "    geometry-corner-radius {}", cfg.layout.radius);
    let _ = writeln!(out, "    clip-to-geometry true");
    let _ = writeln!(
        out,
        "    // niri 默认把聚焦环画成窗口底下的一整块实心矩形，"
    );
    let _ = writeln!(
        out,
        "    // 半透明窗口会把这层颜色透上来，窗口底色就被一块亮板盖住了。"
    );
    let _ = writeln!(
        out,
        "    // 改成只沿窗口外沿描边，窗口才按自己的表面色呈现。"
    );
    let _ = writeln!(out, "    draw-border-with-background false");
    let _ = writeln!(out, "}}");
    out.push('\n');
}

fn render_input(out: &mut String, input: &RenderInput<'_>) {
    let cfg = input.config;

    let _ = writeln!(out, "input {{");
    let _ = writeln!(out, "    keyboard {{");
    let _ =
        writeln!(out, "        repeat-delay {}", cfg.input.kbd_repeat_delay);
    let _ = writeln!(out, "        repeat-rate {}", cfg.input.kbd_repeat_rate);
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    touchpad {{");
    if cfg.input.natural_scroll {
        let _ = writeln!(out, "        natural-scroll");
    }
    let _ =
        writeln!(out, "        accel-speed {:.2}", cfg.input.touchpad_accel);
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    mouse {{");
    let _ = writeln!(out, "        accel-speed {:.2}", cfg.input.mouse_accel);
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    warp-mouse-to-focus");
    let _ = writeln!(out, "}}");
    out.push('\n');
}

/// 会话启动：把常驻组件交给 niri 拉起。
///
/// 用 `sh -lc` 包一层，让登录 shell 的 PATH（含 `~/.local/bin`）生效，
/// 因为显示管理器直接拉起 niri 时不一定读过 `/etc/profile`。
fn render_startup(out: &mut String, input: &RenderInput<'_>) {
    let cfg = input.config;

    let _ = writeln!(
        out,
        "// 常驻组件由 niri 在会话启动时拉起，不依赖 systemd user unit 的图形会话时序。"
    );
    // yl-ime 是可选插件：装了才拉起。它常驻一个进程，不需要输入法的人
    // 没必要为此多跑一个后台服务。与状态栏图标模块无关——图标关了也得能打字。
    let mut binaries: Vec<&str> = vec!["yld"];
    if cfg.plugins.ime {
        binaries.push("yl-ime");
    }
    if cfg.bar.backend == BarBackend::YlBar {
        binaries.push("yl-bar");
    }
    if cfg.bar.dock != DockMode::Hidden {
        binaries.push("yl-dock");
    }
    if cfg.notify.backend == NotifyBackend::YlNotify {
        binaries.push("yl-notify");
    }
    // stderr 落到 `~/.local/state/yl-niri-shell/logs/`：组件的诊断输出必须活过
    // 重启，否则一重启就丢掉现场，只剩「又闪了一下」这种无法定位的描述。
    // 由状态栏拉起的子进程继承同一份 stderr，因此面板的日志也汇到同一个
    // 文件里。
    let log_dir = "$HOME/.local/state/yl-niri-shell/logs";
    for name in binaries {
        // 输入法要常驻：候选窗、中英切换全在它进程里，退了就没法打字，所以外面
        // 套一层重启循环，无论因何退出都自己回来。别的组件退出通常就是真该退出
        // （被用户换掉、被卸载），重启反而碍事，仍旧一次 `exec` 了事。
        // 循环里记退出前的存活时长：撑不过 3 秒说明起不来，歇久一点再试，
        // 免得把日志刷满。开头那次 `pgrep` 防重复：niri 崩掉重来时旧输入法
        // 可能还活着，这时不该再起第二个去抢输入法位置。
        if name == "yl-ime" {
            let _ = writeln!(
                out,
                "spawn-at-startup \"sh\" \"-lc\" \"mkdir -p {log_dir} && pgrep -x {name} >/dev/null && exit 0; \
                 while :; do t0=$(date +%s); {name} 2>>{log_dir}/{name}.log; t1=$(date +%s); d=1; \
                 [ $((t1-t0)) -lt 3 ] && d=3; sleep $d; done\""
            );
            continue;
        }
        let _ = writeln!(
            out,
            "spawn-at-startup \"sh\" \"-lc\" \"mkdir -p {log_dir} && exec {name} 2>>{log_dir}/{name}.log\""
        );
    }
    out.push('\n');
}

/// 窗口与工作区键位。只在接管整份配置时写：这些键与 niri 原厂配置完全重合，
/// 追加模式下重复定义会让 niri 拒绝整份配置。
const DESKTOP_BINDS: &[(&str, &[&str])] = &[
    ("Mod+Q", &["close-window"]),
    ("Mod+Space", &["toggle-window-floating"]),
    ("Mod+Comma", &["consume-window-into-column"]),
    ("Mod+Period", &["expel-window-from-column"]),
    ("Mod+H", &["focus-column-left"]),
    ("Mod+L", &["focus-column-right"]),
    ("Mod+J", &["focus-window-down"]),
    ("Mod+K", &["focus-window-up"]),
    ("Mod+Shift+H", &["move-column-left"]),
    ("Mod+Shift+L", &["move-column-right"]),
    ("Mod+Shift+J", &["move-window-down"]),
    ("Mod+Shift+K", &["move-window-up"]),
    ("Mod+Tab", &["focus-workspace-down"]),
    ("Mod+Shift+Tab", &["focus-workspace-up"]),
    ("Mod+1", &["focus-workspace", "1"]),
    ("Mod+2", &["focus-workspace", "2"]),
    ("Mod+3", &["focus-workspace", "3"]),
    ("Mod+4", &["focus-workspace", "4"]),
    ("Mod+5", &["focus-workspace", "5"]),
    ("Mod+6", &["focus-workspace", "6"]),
    ("Mod+7", &["focus-workspace", "7"]),
    ("Mod+8", &["focus-workspace", "8"]),
    ("Mod+9", &["focus-workspace", "9"]),
    ("Mod+Shift+1", &["move-column-to-workspace", "1"]),
    ("Mod+Shift+2", &["move-column-to-workspace", "2"]),
    ("Mod+Shift+3", &["move-column-to-workspace", "3"]),
    ("Mod+Shift+4", &["move-column-to-workspace", "4"]),
    ("Mod+Shift+5", &["move-column-to-workspace", "5"]),
    ("Mod+Shift+6", &["move-column-to-workspace", "6"]),
    ("Mod+Shift+7", &["move-column-to-workspace", "7"]),
    ("Mod+Shift+8", &["move-column-to-workspace", "8"]),
    ("Mod+Shift+9", &["move-column-to-workspace", "9"]),
];

/// 媒体键，同样只在接管整份配置时写。
const MEDIA_BINDS: &[(&str, &[&str])] = &[
    ("XF86AudioRaiseVolume", &["spawn", "yl", "audio", "up"]),
    ("XF86AudioLowerVolume", &["spawn", "yl", "audio", "down"]),
    ("XF86AudioMute", &["spawn", "yl", "audio", "mute"]),
    ("XF86AudioMicMute", &["spawn", "yl", "audio", "mic-mute"]),
    ("XF86AudioPlay", &["spawn", "yl", "media", "play-pause"]),
    ("XF86AudioNext", &["spawn", "yl", "media", "next"]),
    ("XF86AudioPrev", &["spawn", "yl", "media", "prev"]),
    ("XF86MonBrightnessUp", &["spawn", "yl", "brightness", "up"]),
    (
        "XF86MonBrightnessDown",
        &["spawn", "yl", "brightness", "down"],
    ),
    ("XF86PowerOff", &["spawn", "yl", "lock"]),
];

/// 键位段。分两组：yl 自己的动作（键位来自 `[keys]`，默认挂在 `Mod+Alt` 下，
/// 避开原厂配置占用的 `Super+Alt+L` / `Super+Alt+S`），以及窗口 / 工作区 /
/// 媒体键——后者与原厂配置完全重合，只在接管整份配置时写。
fn render_binds(out: &mut String, input: &RenderInput<'_>) {
    let keys = &input.config.keys;

    let _ = writeln!(out, "binds {{");
    let _ = writeln!(
        out,
        "    // yl 自己的动作。键位在 config.toml 的 [keys] 里改，留空即不绑定。"
    );
    let actions: [(&str, &[&str]); 17] = [
        (keys.terminal.as_str(), &["spawn", "yl-term"]),
        (
            keys.launcher.as_str(),
            &["spawn", "yl", "panel", "launcher"],
        ),
        (
            keys.clipboard.as_str(),
            &["spawn", "yl", "panel", "clipboard"],
        ),
        (keys.quick.as_str(), &["spawn", "yl", "panel", "quick"]),
        (
            keys.calendar.as_str(),
            &["spawn", "yl", "panel", "calendar"],
        ),
        (keys.files.as_str(), &["spawn", "yl", "files"]),
        (keys.settings.as_str(), &["spawn", "yl", "settings"]),
        (keys.monitor.as_str(), &["spawn", "yl", "monitor"]),
        (keys.note.as_str(), &["spawn", "yl", "note"]),
        (keys.pic.as_str(), &["spawn", "yl", "pic"]),
        (keys.music.as_str(), &["spawn", "yl", "music"]),
        (keys.video.as_str(), &["spawn", "yl", "video"]),
        (keys.record.as_str(), &["spawn", "yl", "record", "toggle"]),
        (keys.lock.as_str(), &["spawn", "yl", "lock"]),
        (
            keys.shot_region.as_str(),
            &["spawn", "yl", "shot", "region"],
        ),
        (
            keys.shot_screen.as_str(),
            &["spawn", "yl", "shot", "screen"],
        ),
        (keys.doctor.as_str(), &["spawn", "yl", "doctor"]),
    ];
    for (key, action) in actions {
        if key.is_empty() {
            continue;
        }
        let _ = writeln!(out, "    {} {{ {}; }}", key, join_action(action));
    }

    if keys.writes_desktop_binds() {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "    // 窗口、工作区与媒体键沿用 niri 原厂布局，只在接管整份配置时写。"
        );
        for (key, action) in DESKTOP_BINDS.iter().chain(MEDIA_BINDS) {
            let _ = writeln!(out, "    {} {{ {}; }}", key, join_action(action));
        }
    }

    let _ = writeln!(out, "}}");
    let _ = writeln!(
        out,
        "\n// 提示：config.toml 里 idle.lock_after 由 yld 统一调度，无需 swayidle。"
    );
}

/// 把动作元组拼成 KDL。`spawn` 统一包一层 `sh -lc`：由显示管理器直接拉起 niri 时，
/// 会话环境里不一定有 `~/.local/bin`，登录 shell 才会读 profile 把它补上。
fn join_action(parts: &[&str]) -> String {
    match parts.split_first() {
        Some((&"spawn", args)) if !args.is_empty() => {
            format!("spawn \"sh\" \"-lc\" \"exec {}\"", args.join(" "))
        }
        _ => parts.join(" "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, KeyMode};
    use crate::palette::{generate, PaletteInput, DEFAULT_SEEDS};

    fn render_default() -> String {
        let config = Config::default();
        let palette = generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        });
        render(&RenderInput {
            config: &config,
            palette: &palette,
        })
    }

    #[test]
    fn contains_core_sections() {
        let kdl = render_default();
        for section in [
            "layout {",
            "animations {",
            "window-rule {",
            "input {",
            "binds {",
        ] {
            assert!(kdl.contains(section), "缺少 {section}");
        }
    }

    #[test]
    fn glass_windows_keep_focus_ring_out_of_their_backing() {
        let kdl = render_default();
        // 关闭按钮留给客户端自己画：状态栏右键也能关窗，但窗口右上角的按钮
        // 才是用户第一反应会去找的地方。
        assert!(!kdl.lines().any(|line| line.trim() == "prefer-no-csd"));
        assert!(kdl.contains("draw-border-with-background false"));
    }

    #[test]
    fn binds_come_from_config_and_include_desktop_layout() {
        let kdl = render_default();
        assert!(kdl.contains(
            "Mod+Alt+D { spawn \"sh\" \"-lc\" \"exec yl panel launcher\"; }"
        ));
        assert!(kdl.contains("Mod+H { focus-column-left; }"));
        assert!(kdl.contains("XF86AudioRaiseVolume"));
        assert_eq!(kdl.matches("binds {").count(), 1);
    }

    #[test]
    fn custom_key_replaces_default() {
        let mut config = Config::default();
        config.keys.launcher = "Mod+Alt+Space".into();
        let kdl = render_with(&config);
        assert!(kdl.contains("Mod+Alt+Space {"));
        assert!(!kdl.contains("Mod+Alt+D {"));
    }

    #[test]
    fn empty_key_is_not_bound() {
        let mut config = Config::default();
        config.keys.calendar = String::new();
        let kdl = render_with(&config);
        assert!(!kdl.contains("\"calendar\""));
    }

    #[test]
    fn addon_mode_skips_desktop_binds() {
        let mut config = Config::default();
        config.keys.mode = KeyMode::Addon;
        let kdl = render_with(&config);
        assert!(kdl.contains("Mod+Alt+D {"));
        assert!(!kdl.contains("focus-column-left"));
        assert!(!kdl.contains("XF86Audio"));
        assert_eq!(kdl.matches("binds {").count(), 1);
    }

    #[test]
    fn animations_follow_motion_config() {
        let mut config = Config::default();
        config.motion.niri_window_open = 240;
        config.motion.niri_workspace_ms = 300;
        let palette = generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        });
        let kdl = render(&RenderInput {
            config: &config,
            palette: &palette,
        });
        assert!(kdl.contains("duration-ms 240"));
        assert!(kdl.contains("duration-ms 300"));
        assert!(
            !kdl.contains("animations {\n    off"),
            "开启动画时不应出现 off"
        );
    }

    #[test]
    fn window_animations_use_custom_shader() {
        let kdl = render_default();
        assert!(kdl.contains("custom-shader r\"vec4 open_color("));
        assert!(kdl.contains("custom-shader r\"vec4 close_color("));
        assert!(
            kdl.contains("curve \"linear\""),
            "缓动交给着色器，niri 侧必须是 linear"
        );
        // 每个自定义着色器都必须有配对的结束引号，否则整份配置解析失败。
        assert_eq!(kdl.matches("custom-shader r\"").count(), 2);
        assert_eq!(kdl.matches("\n        \"").count(), 2);
    }

    #[test]
    fn reduce_motion_turns_animations_off() {
        let mut config = Config::default();
        config.motion.reduce_motion = true;
        let palette = generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        });
        let kdl = render(&RenderInput {
            config: &config,
            palette: &palette,
        });
        assert!(kdl.contains("animations {\n    off"));
        assert!(!kdl.contains("window-open {"));
    }

    #[test]
    fn includes_yl_binaries_in_binds() {
        let kdl = render_default();
        assert!(kdl.contains("exec yl-term\""));
        assert!(kdl.contains("exec yl panel launcher\""));
        assert!(kdl.contains("exec yl panel clipboard\""));
        assert!(kdl.contains("exec yl lock\""));
    }

    #[test]
    fn spawns_daemons_at_startup() {
        let kdl = render_default();
        assert!(kdl.contains("exec yld 2>>"));
        assert!(kdl.contains("exec yl-bar 2>>"));
        assert!(kdl.contains("exec yl-dock 2>>"));
        assert!(kdl.contains("yld.log"));
        assert!(kdl.contains("yl-bar.log"));
        assert!(kdl.contains("spawn-at-startup \"sh\" \"-lc\" \"mkdir -p"));
        assert!(kdl.contains("exec yl-notify 2>>"));
    }

    #[test]
    fn input_method_is_supervised_at_startup() {
        let kdl = render_default();
        // 输入法不是一次 exec 就完事：外面套着重启循环，退了会自动回来。
        assert!(!kdl.contains("exec yl-ime 2>>"));
        assert!(kdl.contains("pgrep -x yl-ime"));
        assert!(kdl.contains("while :; do"));
        assert!(kdl.contains("yl-ime 2>>"));
        assert!(kdl.contains("yl-ime.log"));
    }

    #[test]
    fn session_uses_wayland_input_method() {
        let kdl = render_default();
        assert!(kdl.contains("GTK_IM_MODULE \"wayland\""));
        assert!(kdl.contains("QT_IM_MODULE \"wayland\""));
        assert!(kdl.contains("XMODIFIERS \"@im=none\""));
        assert!(!kdl.contains("fcitx"));
    }

    #[test]
    fn hidden_dock_is_not_spawned() {
        let mut config = Config::default();
        config.bar.dock = DockMode::Hidden;
        let palette = generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        });
        let kdl = render(&RenderInput {
            config: &config,
            palette: &palette,
        });
        assert!(!kdl.contains("exec yl-dock\""));
    }

    #[test]
    fn external_backends_drop_their_startup_spawn() {
        let mut config = Config::default();
        config.bar.backend = BarBackend::Waybar;
        config.notify.backend = NotifyBackend::Fnott;
        let palette = generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        });
        let kdl = render(&RenderInput {
            config: &config,
            palette: &palette,
        });
        assert!(kdl.contains("exec yld 2>>"));
        assert!(!kdl.contains("exec yl-bar 2>>"));
        assert!(!kdl.contains("exec yl-notify 2>>"));
    }

    #[test]
    fn gaps_and_radius_come_from_config() {
        let mut config = Config::default();
        config.layout.gaps = 24;
        config.layout.radius = 20;
        let palette = generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        });
        let kdl = render(&RenderInput {
            config: &config,
            palette: &palette,
        });
        assert!(kdl.contains("gaps 24"));
        assert!(kdl.contains("geometry-corner-radius 20"));
    }

    #[test]
    fn workspace_edge_sits_one_gap_below_the_bar() {
        // 工作区顶缘 = 边距 + 厚度 + 窗口间距：exclusive zone 报的是整数预留，
        // struts 把 gaps、layer margin 那一像素与向上取整多出来的半像素
        // 一起收回。
        let kdl = render_default();
        let margin = Config::default().bar.margin_top;
        let window_gap = Config::default().bar.window_gap;
        let height = Config::default().bar.height;
        let gaps = Config::default().layout.gaps;
        let reserved = height + margin.ceil() as u32;
        let strut = margin + window_gap + height as f64
            - f64::from(reserved)
            - margin.floor()
            - gaps as f64;
        assert_eq!(margin, 2.0);
        assert_eq!(window_gap, 3.0);
        assert!(kdl.contains(&format!("        top {strut}")), "{kdl}");
    }

    fn render_with(config: &Config) -> String {
        let palette = generate(&PaletteInput {
            dark: true,
            seeds: DEFAULT_SEEDS,
            chroma_boost: 1.0,
            surface_tint: 0.22,
        });
        render(&RenderInput {
            config,
            palette: &palette,
        })
    }

    #[test]
    fn empty_display_leaves_outputs_to_niri() {
        let kdl = render_default();
        assert!(!kdl.contains("output \""), "未配置显示器时不该写 output 块");
        assert!(kdl.contains("[display].outputs 为空"));
    }

    #[test]
    fn outputs_render_mode_scale_and_position() {
        let mut config = Config::default();
        config.display.outputs = vec![
            crate::config::Output {
                name: "DP-1".into(),
                mode: "2560x1440@165.000".into(),
                scale: 1.0,
                x: Some(0),
                y: Some(0),
                vrr: Toggle::On,
                ..crate::config::Output::default()
            },
            crate::config::Output {
                name: "HDMI-A-1".into(),
                mode: "1920x1080@60.000".into(),
                scale: 1.5,
                x: Some(2560),
                y: Some(0),
                ..crate::config::Output::default()
            },
        ];
        let kdl = render_with(&config);
        assert!(kdl.contains("output \"DP-1\" {"));
        assert!(kdl.contains("mode \"2560x1440@165.000\""));
        assert!(kdl.contains("scale 1.00"));
        assert!(kdl.contains("position x=0 y=0"));
        assert!(kdl.contains("variable-refresh-rate"));
        assert!(kdl.contains("output \"HDMI-A-1\" {"));
        assert!(kdl.contains("scale 1.50"));
        assert!(kdl.contains("position x=2560 y=0"));
        assert!(!kdl.contains("transform"), "默认不旋转时不该写 transform");
    }

    #[test]
    fn disabled_output_writes_off() {
        let mut config = Config::default();
        config.display.outputs = vec![crate::config::Output {
            name: "eDP-1".into(),
            enabled: false,
            ..crate::config::Output::default()
        }];
        let kdl = render_with(&config);
        assert!(kdl.contains("output \"eDP-1\" {\n    off\n}"));
        assert!(!kdl.contains("mode \""), "关闭的输出不该写模式");
    }

    #[test]
    fn transform_is_only_written_when_rotated() {
        let mut config = Config::default();
        config.display.outputs = vec![crate::config::Output {
            name: "DP-1".into(),
            transform: crate::config::Transform::Rotate90,
            ..crate::config::Output::default()
        }];
        let kdl = render_with(&config);
        assert!(kdl.contains("transform \"90\""));
    }

    #[test]
    fn hdr_is_never_written_into_the_fragment() {
        let mut config = Config::default();
        config.display.outputs = vec![crate::config::Output {
            name: "DP-1".into(),
            hdr: Toggle::On,
            ..crate::config::Output::default()
        }];
        let kdl = render_with(&config);
        // niri 26.04 的 output 段没有 hdr 开关，写进去会让整份配置解析失败。
        assert!(
            !kdl.contains("    hdr\n"),
            "不该写出 niri 不认识的 hdr 节点"
        );
        assert!(kdl.contains("color-management"), "应留下说明");
    }

    #[test]
    fn cursor_is_only_written_when_customized() {
        let kdl = render_default();
        assert!(!kdl.contains("XCURSOR_THEME"), "默认沿用系统光标，不该覆盖");

        let mut config = Config::default();
        config.cursor.theme = "Adwaita".into();
        config.cursor.size = 32;
        let kdl = render_with(&config);
        assert!(kdl.contains("environment {"));
        assert!(kdl.contains("XCURSOR_THEME \"Adwaita\""));
        assert!(kdl.contains("XCURSOR_SIZE \"32\""));
    }

    #[test]
    fn braces_are_balanced() {
        let kdl = render_default();
        let open = kdl.matches('{').count();
        let close = kdl.matches('}').count();
        assert_eq!(open, close, "花括号不配对");
    }

    #[test]
    fn action_join_quotes_spawn_arguments() {
        assert_eq!(join_action(&["close-window"]), "close-window");
        assert_eq!(
            join_action(&["spawn", "yl", "shot", "region"]),
            "spawn \"sh\" \"-lc\" \"exec yl shot region\""
        );
        assert_eq!(join_action(&["focus-workspace", "3"]), "focus-workspace 3");
    }
}
