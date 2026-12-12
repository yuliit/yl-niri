//! 渲染 niri 的 KDL 片段。
//!
//! 产物被 `~/.config/niri/config.kdl` 末尾的 `include` 引入，因此这里只写
//! 由 yl-niri 托管的段落：布局、外观、输入、键位、会话启动。

use std::fmt::Write as _;

use super::{hex_a, RenderInput};
use crate::config::{BarBackend, CenterColumn, NotifyBackend, Toggle};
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
    render_binds(&mut out);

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
            let _ = writeln!(out, "    transform \"{}\"", output.transform.kdl());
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
            let _ = writeln!(out, "    hdr");
        }
        if !output.background.is_empty() {
            let _ = writeln!(out, "    background-color \"{}\"", output.background);
        }
        let _ = writeln!(out, "}}");
    }
    out.push('\n');

    if display.outputs.iter().any(|o| o.hdr == Toggle::On) {
        let _ = writeln!(
            out,
            "// 注意：HDR 需要 niri 的 color-management 支持；yl doctor 会先检测再写入，"
        );
        let _ = writeln!(
            out,
            "// 若 niri 版本过旧请把 [display] 里的 hdr 改回 \"auto\"。"
        );
        out.push('\n');
    }
}

/// 环境变量段。光标主题必须通过 `environment` 交给 niri，才能传给所有客户端；
/// 只改 `~/.config/icons/default/index.theme` 对 Wayland 客户端并不完全可靠。
fn render_environment(out: &mut String, input: &RenderInput<'_>) {
    let cursor = &input.config.cursor;
    if !cursor.is_custom() {
        return;
    }
    let _ = writeln!(out, "// 光标主题对所有 Wayland 客户端生效。");
    let _ = writeln!(out, "environment {{");
    let _ = writeln!(out, "    XCURSOR_THEME \"{}\"", cursor.theme);
    let _ = writeln!(out, "    XCURSOR_SIZE \"{}\"", cursor.size);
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
        "    default-column-width {{ proportion {:.4} }}",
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
    let _ = writeln!(out, "        offset-x 0");
    let _ = writeln!(out, "        offset-y 5");
    let _ = writeln!(out, "        color \"{}\"", hex_a(palette.surface, 0x70));
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    struts {{");
    let _ = writeln!(out, "        left 0");
    let _ = writeln!(out, "        right 0");
    let _ = writeln!(out, "        top {}", cfg.bar.height + cfg.bar.margin_top);
    let _ = writeln!(out, "        bottom 0");
    let _ = writeln!(out, "    }}");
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
        let _ = writeln!(out, "    window-open {{");
        let _ = writeln!(out, "        duration-ms {}", motion.niri_window_open);
        let _ = writeln!(out, "        curve \"ease-out-expo\"");
        let _ = writeln!(out, "    }}");
        let _ = writeln!(out, "    window-close {{");
        let _ = writeln!(out, "        duration-ms {}", motion.niri_window_close);
        let _ = writeln!(out, "        curve \"ease-out-cubic\"");
        let _ = writeln!(out, "    }}");
        let _ = writeln!(out, "    workspace-switch {{");
        let _ = writeln!(out, "        duration-ms {}", motion.niri_workspace_ms);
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
    let _ = writeln!(
        out,
        "    geometry-corner-radius {}",
        cfg.layout.radius
    );
    let _ = writeln!(out, "    clip-to-geometry true");
    let _ = writeln!(out, "}}");
    out.push('\n');
}

fn render_input(out: &mut String, input: &RenderInput<'_>) {
    let cfg = input.config;

    let _ = writeln!(out, "input {{");
    let _ = writeln!(out, "    keyboard {{");
    let _ = writeln!(
        out,
        "        repeat-delay {}",
        cfg.input.kbd_repeat_delay
    );
    let _ = writeln!(out, "        repeat-rate {}", cfg.input.kbd_repeat_rate);
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    touchpad {{");
    if cfg.input.natural_scroll {
        let _ = writeln!(out, "        natural-scroll");
    }
    let _ = writeln!(out, "        accel-speed {:.2}", cfg.input.touchpad_accel);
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
    let mut binaries: Vec<&str> = vec!["yld"];
    if cfg.bar.backend == BarBackend::YlBar {
        binaries.push("yl-bar");
    }
    if cfg.notify.backend == NotifyBackend::YlNotify {
        binaries.push("yl-notify");
    }
    for name in binaries {
        let _ = writeln!(out, "spawn-at-startup \"sh\" \"-lc\" \"exec {}\"", name);
    }
    out.push('\n');
}

fn render_binds(out: &mut String) {
    let _ = writeln!(out, "binds {{");

    let binds: &[(&str, &[&str])] = &[
        ("Mod+Return", &["spawn", "yl-term"]),
        ("Mod+E", &["spawn", "yl", "files"]),
        ("Mod+Alt+E", &["spawn", "yl", "settings"]),
        ("Mod+Shift+N", &["spawn", "yl", "note"]),
        ("Mod+Shift+I", &["spawn", "yl", "pic"]),
        ("Mod+Shift+M", &["spawn", "yl", "music"]),
        ("Mod+Shift+V", &["spawn", "yl", "video"]),
        ("Mod+Shift+R", &["spawn", "yl", "record", "toggle"]),
        ("Mod+D", &["spawn", "yl", "panel", "launcher"]),
        ("Mod+Shift+D", &["spawn", "yl", "panel", "clipboard"]),
        ("Mod+Alt+D", &["spawn", "yl", "panel", "quick"]),
        ("Mod+Alt+C", &["spawn", "yl", "panel", "calendar"]),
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
        ("Mod+Alt+L", &["spawn", "yl", "lock"]),
        ("Mod+Shift+S", &["spawn", "yl", "shot", "region"]),
        ("Print", &["spawn", "yl", "shot", "screen"]),
        ("Mod+Shift+E", &["quit"]),
        ("Mod+Alt+Delete", &["spawn", "yl", "doctor"]),
    ];

    for (key, action) in binds {
        let _ = writeln!(out, "    {} {{ {}; }}", key, join_action(action));
    }

    let _ = writeln!(out, "}}");
    out.push('\n');

    let _ = writeln!(out, "binds {{");
    let media: &[(&str, &[&str])] = &[
        ("XF86AudioRaiseVolume", &["spawn", "yl", "audio", "up"]),
        ("XF86AudioLowerVolume", &["spawn", "yl", "audio", "down"]),
        ("XF86AudioMute", &["spawn", "yl", "audio", "mute"]),
        ("XF86AudioMicMute", &["spawn", "yl", "audio", "mic-mute"]),
        ("XF86AudioPlay", &["spawn", "yl", "media", "play-pause"]),
        ("XF86AudioNext", &["spawn", "yl", "media", "next"]),
        ("XF86AudioPrev", &["spawn", "yl", "media", "prev"]),
        ("XF86MonBrightnessUp", &["spawn", "yl", "brightness", "up"]),
        ("XF86MonBrightnessDown", &["spawn", "yl", "brightness", "down"]),
        ("XF86PowerOff", &["spawn", "yl", "lock"]),
    ];
    for (key, action) in media {
        let _ = writeln!(out, "    {} {{ {}; }}", key, join_action(action));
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
    use crate::config::Config;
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
        assert!(!kdl.contains("animations {\n    off"), "开启动画时不应出现 off");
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
        assert!(kdl.contains("spawn-at-startup \"sh\" \"-lc\" \"exec yld\""));
        assert!(kdl.contains("spawn-at-startup \"sh\" \"-lc\" \"exec yl-bar\""));
        assert!(kdl.contains("spawn-at-startup \"sh\" \"-lc\" \"exec yl-notify\""));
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
        assert!(kdl.contains("exec yld\""));
        assert!(!kdl.contains("exec yl-bar\""));
        assert!(!kdl.contains("exec yl-notify\""));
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
    fn struts_reserve_bar_height() {
        let kdl = render_default();
        assert!(kdl.contains("top 46"));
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
    fn hdr_is_off_by_default_and_warns_when_forced() {
        let mut config = Config::default();
        config.display.outputs = vec![crate::config::Output {
            name: "DP-1".into(),
            hdr: Toggle::On,
            ..crate::config::Output::default()
        }];
        let kdl = render_with(&config);
        assert!(kdl.contains("    hdr\n"));
        assert!(kdl.contains("color-management"));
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