//! 启动器条目的渲染。
//!
//! 桌面套件里的每个窗口组件都在 `$XDG_DATA_HOME/applications/` 下写一份
//! `.desktop`，这样启动器（以及任何遵循 XDG 的应用菜单）都能直接列出来，
//! 不必让用户去背快捷键。
//!
//! 显示名统一带 `YL-` 前缀：在启动器里搜 `yl` 就能一次看全套件，名字之间
//! 也天然排在一起，不会和系统里其它应用混着。`Keywords` 里也留了一份小写
//! `yl`，因为搜索框按小写输入的场合更多。

use std::io;
use std::path::PathBuf;

use crate::paths;

/// 一份 `.desktop` 条目。
pub struct DesktopEntry {
    pub file: &'static str,
    pub contents: String,
}

impl DesktopEntry {
    /// 该条目在 `$XDG_DATA_HOME/applications/` 下的绝对路径。
    pub fn path(&self) -> PathBuf {
        applications_dir().join(self.file)
    }
}

/// 启动器扫描的目录。
fn applications_dir() -> PathBuf {
    paths::data_home().join("applications")
}

/// 一个组件的启动定义。
struct Component {
    /// `.desktop` 文件名。
    file: &'static str,
    /// 启动器里显示的名字，统一带 `YL-` 前缀。
    name: &'static str,
    /// 名字下面那行说明。
    comment: &'static str,
    /// 交给 `yl` 的子命令参数。
    args: &'static [&'static str],
    /// freedesktop 图标名。
    icon: &'static str,
    /// 应用菜单里的分类。
    categories: &'static str,
}

/// 全部可在启动器里打开的组件。
///
/// 顺序是声明顺序；`scan` 之后仍会按名字重排，这里保持「窗口应用在前、
/// 面板类在后」方便阅读。
const COMPONENTS: &[Component] = &[
    Component {
        file: "yl-launcher.desktop",
        name: "YL-启动器",
        comment: "搜索并打开所有已安装应用",
        // 和 Dock 上的启动器槽位是同一份视图：两个入口都落到 `panel launcher`，
        // 用户从哪个入口进来看到的都是同一块搜索框。
        args: &["panel", "launcher"],
        icon: "system-search",
        categories: "System;",
    },
    Component {
        file: "yl-term.desktop",
        name: "YL-终端",
        comment: "命令行终端",
        args: &["term"],
        icon: "utilities-terminal",
        categories: "System;TerminalEmulator;",
    },
    Component {
        file: "yl-files.desktop",
        name: "YL-文件管理器",
        comment: "浏览与整理本地文件",
        args: &["files"],
        icon: "system-file-manager",
        categories: "System;FileManager;",
    },
    Component {
        file: "yl-note.desktop",
        name: "YL-文本编辑器",
        comment: "编辑纯文本与笔记",
        args: &["note"],
        icon: "accessories-text-editor",
        categories: "Utility;TextEditor;",
    },
    Component {
        file: "yl-pic.desktop",
        name: "YL-图片查看器",
        comment: "查看与缩放图片",
        args: &["pic"],
        icon: "image-viewer",
        categories: "Graphics;Viewer;",
    },
    Component {
        file: "yl-music.desktop",
        name: "YL-音乐播放器",
        comment: "播放本地音乐",
        args: &["music"],
        icon: "audio-player",
        categories: "AudioVideo;Audio;Player;",
    },
    Component {
        file: "yl-video.desktop",
        name: "YL-视频播放器",
        comment: "播放本地视频",
        args: &["video"],
        icon: "video-player",
        categories: "AudioVideo;Video;Player;",
    },
    Component {
        file: "yl-settings.desktop",
        name: "YL-系统设置",
        comment: "主题、外观与系统选项",
        args: &["settings"],
        icon: "preferences-system",
        categories: "Settings;",
    },
    Component {
        file: "yl-monitor.desktop",
        name: "YL-任务管理器",
        comment: "查看进程与资源占用",
        args: &["monitor"],
        icon: "system-monitor",
        categories: "System;Monitor;",
    },
    Component {
        file: "yl-calendar.desktop",
        name: "YL-日历",
        comment: "查看日历与日期",
        args: &["panel", "calendar"],
        icon: "calendar",
        categories: "Utility;Clock;",
    },
    Component {
        file: "yl-clipboard.desktop",
        name: "YL-剪贴板历史",
        comment: "翻看与取回剪贴板内容",
        args: &["panel", "clipboard"],
        icon: "clipboard",
        categories: "Utility;",
    },
    Component {
        file: "yl-quick.desktop",
        name: "YL-快捷设置",
        comment: "夜间色温、壁纸、主题与电源",
        args: &["panel", "quick"],
        icon: "preferences-desktop",
        categories: "Settings;",
    },
    Component {
        file: "yl-lock.desktop",
        name: "YL-锁屏",
        comment: "立即锁定屏幕",
        args: &["lock"],
        icon: "system-lock-screen",
        categories: "System;Security;",
    },
    Component {
        file: "yl-record.desktop",
        name: "YL-录屏",
        comment: "打开录制条，点开始才录",
        // 打开录制条而不是直接开录：从启动器点进来只是把 HUD 摆出来，
        // 采集必须由 HUD 里的开始按钮（或录制快捷键）明确触发。
        args: &["record", "show"],
        icon: "camera-video",
        categories: "AudioVideo;Recorder;",
    },
];

/// `yl` 可执行文件的绝对路径。
///
/// 启动器用 `Command::new` 直接 exec，不经过 shell，因此 `Exec` 里不能只写
/// `yl` 再指望 PATH 展开。安装脚本默认把它放到 `~/.local/bin`；那一份不存在
/// 时退回裸名字，交给启动器进程继承的 PATH。
fn launcher_command() -> String {
    let installed = paths::home().join(".local/bin/yl");
    match installed.is_file() {
        true => installed.display().to_string(),
        false => String::from("yl"),
    }
}

/// 渲染全部条目。
pub fn render() -> Vec<DesktopEntry> {
    COMPONENTS
        .iter()
        .map(|component| DesktopEntry {
            file: component.file,
            contents: body(component),
        })
        .collect()
}

/// 单份 `.desktop` 的内容。
fn body(component: &Component) -> String {
    let exec = component
        .args
        .iter()
        .map(|arg| format!(" {arg}"))
        .collect::<String>();
    // 关键词留三份：`yl` 便于一次列全套件；文件名主干（`term`、`launcher`）
    // 让英文输入也能命中；中文名供母语输入。主干本身已是小写，中文不受
    // 大小写规则影响。
    let stem = component
        .file
        .trim_end_matches(".desktop")
        .trim_start_matches("yl-");
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={}\n\
         Comment={}\n\
         Exec=\"{}\"{exec}\n\
         Icon={}\n\
         Terminal=false\n\
         Categories={}\n\
         Keywords=yl;{stem};{}\n\
         StartupNotify=false\n",
        component.name,
        component.comment,
        launcher_command(),
        component.icon,
        component.categories,
        component.name.trim_start_matches("YL-"),
    )
}

/// 把全部条目写到 `$XDG_DATA_HOME/applications/`，返回条目数。
///
/// 幂等：重复执行只覆盖同名文件，不动目录里别的应用。
pub fn write_all() -> io::Result<usize> {
    let entries = render();
    for entry in &entries {
        paths::atomic_write(&entry.path(), &entry.contents)?;
    }
    Ok(entries.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// 从渲染结果反查声明名，方便断言。
    fn name_of(file: &str) -> &'static str {
        COMPONENTS
            .iter()
            .find(|item| item.file == file)
            .map(|item| item.name)
            .expect("条目必须来自 COMPONENTS")
    }

    #[test]
    fn every_component_parses_back_as_a_launcher_entry() {
        // 直接喂给启动器用的解析器：解析不出来，条目就不会出现在列表里，
        // 这条断言等于「启动器一定看得见全部组件」。
        for entry in render() {
            let parsed =
                crate::desktop::parse(&entry.contents, Path::new(entry.file))
                    .unwrap_or_else(|| {
                        panic!("{} 无法被启动器解析", entry.file)
                    });
            assert_eq!(parsed.name, name_of(entry.file));
            assert!(
                parsed.name.starts_with("YL-"),
                "{} 的名字没带 YL- 前缀：{}",
                entry.file,
                parsed.name
            );
            assert!(!parsed.comment.is_empty());
            assert!(parsed.keywords.iter().any(|word| word == "yl"));
            assert!(
                parsed.command().len() >= 2,
                "{} 的 Exec 缺少子命令",
                entry.file
            );
        }
    }

    #[test]
    fn every_component_has_a_builtin_icon() {
        // 启动器结果行按 `.desktop` 文件名主干查内置图标，查不到就退回首字母
        // 「Y」。这条断言把两份清单绑在一起：改名或加组件时漏配图标会直接失败。
        for component in COMPONENTS {
            let stem = component.file.trim_end_matches(".desktop");
            assert!(
                crate::icons::builtin(stem).is_some(),
                "{} 没有对应的内置图标",
                component.file
            );
        }
    }

    #[test]
    fn names_are_unique() {
        let mut names: Vec<&str> =
            COMPONENTS.iter().map(|item| item.name).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before, "组件显示名重复");
    }

    #[test]
    fn files_are_unique_and_desktop_suffixed() {
        let mut files: Vec<&str> =
            COMPONENTS.iter().map(|item| item.file).collect();
        for file in &files {
            assert!(file.ends_with(".desktop"), "{file} 不是 .desktop");
        }
        files.sort_unstable();
        let before = files.len();
        files.dedup();
        assert_eq!(files.len(), before, "组件文件名重复");
    }
}
