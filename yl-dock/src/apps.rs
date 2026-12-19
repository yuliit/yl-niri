//! Dock 的应用清单。
//!
//! 前排槽位固定是套件自己的组件，顺序写死：用户每天要点的那几个图标不该
//! 因为装了新软件而挪位置。运行中的其它应用追加在后面，窗口一关就消失，
//! 行为接近 macOS 的 Dock 而不是任务栏的「全部窗口」。
//!
//! 非套件应用分两种：`PINNED` 里的固定槽位（浏览器这类每天都用的第三方
//! 程序）永远占一个位置，启动命令在建表时从 `.desktop` 条目解析一次并
//! 缓存；其余运行中的应用只提供「聚焦已有窗口」，不解析启动命令——这类
//! 应用本来就是先跑起来才出现在这里，从 Dock 冷启动请走启动器。这样每秒
//! 钟的采样只需一次 niri 查询，不必顺带扫一遍 `.desktop` 目录。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use yl_core::desktop;
use yl_core::niri::Window;

/// 一屏最多摆多少个图标。再多的运行中应用只保留前几个，避免 Dock 宽到
/// 把两侧的窗口挤出屏幕。
pub const MAX_APPS: usize = 16;

/// 一个 Dock 槽位。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockApp {
    pub app_id: String,
    /// 悬停标签上显示的名字。
    pub name: String,
    /// 套件组件用自绘图标，不依赖图标主题。
    pub builtin: Option<&'static str>,
    /// 交给 `yl` 的子命令参数；空表示这个槽位不走 `yl` 启动。
    pub args: Vec<String>,
    /// 直接启动的命令行（`[0]` 是可执行文件），来自 `.desktop` 的 `Exec`。
    /// 只有固定的第三方槽位会填它，套件组件仍走 `yl` 子命令。
    pub exec: Vec<String>,
    /// 该应用当前打开的窗口，按 niri 给出的顺序。
    pub windows: Vec<u64>,
    /// 其中是否有窗口处于焦点。
    pub focused: bool,
}

impl DockApp {
    /// 是否正在运行：有小圆点可画。
    pub fn running(&self) -> bool {
        !self.windows.is_empty()
    }
}

/// 固定在 Dock 上的套件应用。
struct Suite {
    app_id: &'static str,
    name: &'static str,
    glyph: &'static str,
    args: &'static [&'static str],
}

const SUITE: &[Suite] = &[
    Suite {
        app_id: "yl-term",
        name: "终端",
        glyph: "terminal",
        args: &["term"],
    },
    Suite {
        app_id: "yl-files",
        name: "文件",
        glyph: "files",
        args: &["files"],
    },
    Suite {
        app_id: "yl-note",
        name: "笔记",
        glyph: "note",
        args: &["note"],
    },
    Suite {
        app_id: "yl-pic",
        name: "图片",
        glyph: "pic",
        args: &["pic"],
    },
    Suite {
        app_id: "yl-music",
        name: "音乐",
        glyph: "music",
        args: &["music"],
    },
    Suite {
        app_id: "yl-video",
        name: "视频",
        glyph: "video",
        args: &["video"],
    },
    Suite {
        app_id: "yl-settings",
        name: "设置",
        glyph: "settings",
        args: &["settings"],
    },
    Suite {
        app_id: "yl-monitor",
        name: "监控",
        glyph: "monitor",
        args: &["monitor"],
    },
    Suite {
        app_id: "yl-panel",
        name: "启动器",
        // 不能用 "quick"：托盘最后一个是快捷设置的 2×2 磁贴，同一幅图会让
        // 两个入口在屏幕上互相冒充。这里用九点阵的专属启动器图标。
        glyph: "launcher",
        args: &["panel", "launcher"],
    },
];

/// 固定在 Dock 上的第三方应用：没有窗口也常驻，点一下从 `.desktop` 启动。
struct Pinned {
    app_id: &'static str,
    name: &'static str,
    /// `.desktop` 文件名主干，用来解析 `Exec`。
    entry: &'static str,
}

const PINNED: &[Pinned] = &[Pinned {
    app_id: "firefox",
    name: "Firefox",
    entry: "firefox",
}];

/// 由窗口列表拼出这一帧的 Dock 槽位。
pub fn list(windows: &[Window]) -> Vec<DockApp> {
    let mut apps: Vec<DockApp> = SUITE
        .iter()
        .map(|suite| DockApp {
            app_id: suite.app_id.to_string(),
            name: suite.name.to_string(),
            builtin: Some(suite.glyph),
            args: suite.args.iter().map(|arg| arg.to_string()).collect(),
            exec: Vec::new(),
            windows: Vec::new(),
            focused: false,
        })
        .chain(PINNED.iter().map(|pinned| DockApp {
            app_id: pinned.app_id.to_string(),
            name: pinned.name.to_string(),
            builtin: yl_core::icons::builtin(pinned.app_id),
            args: Vec::new(),
            exec: pinned_command(pinned),
            windows: Vec::new(),
            focused: false,
        }))
        .collect();

    for window in windows {
        let app_id = window.app_id.trim().to_lowercase();
        if app_id.is_empty() {
            continue;
        }
        let slot = match apps.iter().position(|app| app.app_id == app_id) {
            Some(index) => index,
            None => {
                apps.push(DockApp {
                    name: display_name(&app_id),
                    builtin: yl_core::icons::builtin(&app_id),
                    args: Vec::new(),
                    exec: Vec::new(),
                    windows: Vec::new(),
                    focused: false,
                    app_id: app_id.clone(),
                });
                apps.len() - 1
            }
        };
        let app = &mut apps[slot];
        app.windows.push(window.id);
        app.focused |= window.focused;
    }

    apps.truncate(MAX_APPS);
    apps
}

/// 点击一个槽位：有窗口就聚焦，没有就启动一份新的。
///
/// 返回是否真的拉起了一个新进程——调用方据此播启动弹跳：只是把已有窗口
/// 提到前面时不该弹，和 macOS 一致。
pub fn activate(app: &DockApp) -> bool {
    if let Some(&id) = app.windows.first() {
        if let Err(error) = yl_core::niri::focus_window(id) {
            eprintln!("[yl-dock] 聚焦 {} 失败：{error}", app.name);
        }
        return false;
    }
    // 第三方固定槽位直接按 `.desktop` 解析出的命令行启动；套件槽位没有
    // `exec`，仍然走 `yl <子命令>`。
    let mut command = match app.exec.split_first() {
        Some((program, exec_args)) => {
            let mut command = Command::new(program);
            command.args(exec_args);
            command
        }
        None if !app.args.is_empty() => {
            let mut command = Command::new(launcher());
            command.args(&app.args);
            command
        }
        None => return false,
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match command.spawn() {
        Ok(child) => {
            reap(child);
            true
        }
        Err(error) => {
            eprintln!("[yl-dock] 启动 {} 失败：{error}", app.name);
            false
        }
    }
}

/// `yl` 可执行文件的位置：与 Dock 同目录，找不到就交给 PATH。
fn launcher() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("yl")))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("yl"))
}

/// 后台回收子进程，避免留下 `<defunct>`。
fn reap(mut child: std::process::Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

/// 窗口 `app_id` 对应的显示名。
///
/// 索引只扫一次 `.desktop` 目录；查不到时直接把 `app_id` 当名字用，
/// 反正是给悬停标签看的，不需要翻译成更漂亮的中文。
fn display_name(app_id: &str) -> String {
    let key = app_id.to_lowercase();
    if let Some(name) = catalog().names.get(&key) {
        return name.clone();
    }
    if let Some(tail) = key.rsplit('.').next() {
        if let Some(name) = catalog().names.get(tail) {
            return name.clone();
        }
    }
    app_id.to_string()
}

/// 固定槽位的启动命令。
///
/// 从 `.desktop` 的 `Exec` 解析（Firefox 是 `/usr/lib/firefox/firefox %u`，
/// 直接按可执行文件名猜不出来）。条目缺失时退回按 `app_id` 同名可执行文件
/// 启动，至少不会点下去毫无反应。
fn pinned_command(pinned: &Pinned) -> Vec<String> {
    let command = catalog()
        .commands
        .get(pinned.entry)
        .cloned()
        .unwrap_or_default();
    match command.is_empty() {
        true => vec![pinned.app_id.to_string()],
        false => command,
    }
}

/// `.desktop` 索引：文件名主干、可执行名、图标名、显示名到应用名与启动
/// 命令的映射。目录只扫一次，之后都是查表。
struct Catalog {
    names: HashMap<String, String>,
    commands: HashMap<String, Vec<String>>,
}

fn catalog() -> &'static Catalog {
    static INDEX: OnceLock<Catalog> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut names: HashMap<String, String> = HashMap::new();
        let mut commands: HashMap<String, Vec<String>> = HashMap::new();
        for entry in desktop::installed() {
            let name = entry.name.trim_start_matches("YL-").to_string();
            let command = entry.command();
            let mut keys: Vec<String> = Vec::new();
            if let Some(stem) =
                entry.source.file_stem().and_then(|stem| stem.to_str())
            {
                keys.push(stem.to_lowercase());
                if let Some(tail) = stem.rsplit('.').next() {
                    keys.push(tail.to_lowercase());
                }
            }
            if let Some(first) = entry.command().first() {
                if let Some(base) =
                    Path::new(first).file_name().and_then(|name| name.to_str())
                {
                    keys.push(base.to_lowercase());
                }
            }
            if !entry.icon.is_empty() {
                keys.push(entry.icon.to_lowercase());
            }
            keys.push(entry.name.to_lowercase());
            for key in keys {
                names.entry(key.clone()).or_insert_with(|| name.clone());
                commands.entry(key).or_insert_with(|| command.clone());
            }
        }
        Catalog { names, commands }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u64, app_id: &str, focused: bool) -> Window {
        Window {
            id,
            app_id: app_id.to_string(),
            title: String::new(),
            workspace_id: Some(1),
            focused,
            urgent: false,
        }
    }

    #[test]
    fn suite_apps_are_always_listed_first() {
        let apps = list(&[]);
        assert_eq!(apps.len(), SUITE.len() + PINNED.len());
        assert_eq!(apps[0].app_id, "yl-term");
        assert!(!apps[0].running());
        assert_eq!(apps[SUITE.len() - 1].app_id, "yl-panel");
        // 固定的第三方槽位排在套件之后，且没有窗口也要占位。
        assert_eq!(apps[SUITE.len()].app_id, "firefox");
        assert!(!apps[SUITE.len()].running());
    }

    #[test]
    fn pinned_slot_carries_a_launch_command() {
        let apps = list(&[]);
        let firefox = apps
            .iter()
            .find(|app| app.app_id == "firefox")
            .expect("浏览器槽位必须常驻");
        assert!(!firefox.exec.is_empty(), "固定槽位必须能冷启动");
        assert!(firefox.args.is_empty(), "第三方应用不走 yl 子命令");
    }

    #[test]
    fn pinned_windows_light_the_pinned_slot_instead_of_appending() {
        let apps = list(&[window(9, "Firefox", true)]);
        assert_eq!(apps.len(), SUITE.len() + PINNED.len());
        let firefox = apps
            .iter()
            .find(|app| app.app_id == "firefox")
            .expect("浏览器槽位必须存在");
        assert_eq!(firefox.windows, vec![9]);
        assert!(firefox.focused);
    }

    #[test]
    fn suite_windows_mark_the_matching_slot() {
        let apps = list(&[window(7, "yl-term", true)]);
        let term = apps
            .iter()
            .find(|app| app.app_id == "yl-term")
            .expect("终端槽位必须存在");
        assert_eq!(term.windows, vec![7]);
        assert!(term.focused);
        assert!(term.running());
    }

    #[test]
    fn running_foreign_apps_are_appended() {
        let apps = list(&[window(3, "GIMP", false), window(4, "gimp", true)]);
        assert_eq!(apps.len(), SUITE.len() + PINNED.len() + 1);
        let extra = apps.last().unwrap();
        assert_eq!(extra.app_id, "gimp");
        assert_eq!(extra.windows, vec![3, 4]);
        assert!(extra.focused);
        assert!(extra.args.is_empty());
        assert!(extra.exec.is_empty(), "运行中的应用不解析启动命令");
    }

    #[test]
    fn blank_app_ids_are_ignored() {
        let apps = list(&[window(1, "", true), window(2, "   ", false)]);
        assert_eq!(apps.len(), SUITE.len() + PINNED.len());
    }

    #[test]
    fn extra_apps_are_capped() {
        let windows: Vec<Window> = (0..MAX_APPS as u64 + 5)
            .map(|index| window(index + 1, &format!("app-{index}"), false))
            .collect();
        assert_eq!(list(&windows).len(), MAX_APPS);
    }

    #[test]
    fn suite_slots_carry_launch_arguments() {
        let apps = list(&[]);
        let launcher = apps
            .iter()
            .find(|app| app.app_id == "yl-panel")
            .expect("启动器槽位必须存在");
        assert_eq!(launcher.args, vec!["panel", "launcher"]);
    }
}
