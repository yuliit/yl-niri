//! 快捷设置：磁贴模型与动作派发。
//!
//! 磁贴本身不实现任何系统操作，只描述「点了要做什么」，由 `main` 把动作
//! 翻译成发给 `yld` 的 IPC 请求。这样磁贴的定义可以完全单测，而真正的
//! 副作用集中在一处。

use yl_core::wallgen::Style;
use yl_ipc::Status;

/// 磁贴点击后的动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// 切换夜间色温。
    ToggleNight,
    /// 展开壁纸菜单：九种内置风格一行一张，点哪张切哪张。
    WallpaperMenu,
    /// 打开电源菜单：锁屏、重启、关机。
    PowerMenu,
    /// 在深色 / 浅色之间切换主题并重渲染派生配置。
    ToggleTheme,
    /// 刷新剪贴板索引。
    RefreshClipboard,
    /// 重新读取守护进程状态。
    RefreshStatus,
}

/// 一块磁贴。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    /// 大标题。
    pub label: String,
    /// 副标题（状态值）。
    pub value: String,
    pub action: Action,
    /// 是否处于激活状态（决定底色用主色还是容器色）。
    pub active: bool,
}

/// 快捷设置视图的状态。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Quick {
    pub night: bool,
    pub night_temp: u32,
    pub clipboard: u64,
    pub wallpaper: String,
    pub dark: bool,
}

impl Quick {
    /// 由 `yld` 的状态快照填充。
    pub fn from_status(status: &Status) -> Self {
        Self {
            night: status.night_enabled,
            night_temp: status.night_temp,
            clipboard: status.clipboard_entries,
            wallpaper: status.wallpaper.clone(),
            dark: status.dark,
        }
    }

    /// 按当前状态生成六块磁贴。
    pub fn tiles(&self) -> Vec<Tile> {
        let wallpaper = short_name(&self.wallpaper);
        vec![
            Tile {
                label: "夜间色温".into(),
                value: match self.night {
                    true => format!("{}K", self.night_temp),
                    false => "关闭".into(),
                },
                action: Action::ToggleNight,
                active: self.night,
            },
            Tile {
                label: "壁纸".into(),
                value: wallpaper,
                action: Action::WallpaperMenu,
                active: false,
            },
            Tile {
                label: "电源".into(),
                value: "锁屏 / 重启 / 关机".into(),
                action: Action::PowerMenu,
                active: false,
            },
            Tile {
                label: "主题".into(),
                value: match self.dark {
                    true => "深色".into(),
                    false => "浅色".into(),
                },
                action: Action::ToggleTheme,
                active: self.dark,
            },
            Tile {
                label: "剪贴板".into(),
                value: format!("{} 条", self.clipboard),
                action: Action::RefreshClipboard,
                active: false,
            },
            Tile {
                label: "刷新状态".into(),
                value: "读取守护".into(),
                action: Action::RefreshStatus,
                active: false,
            },
        ]
    }
}

/// 壁纸路径只留文件名，避免磁贴里塞一条长路径。
fn short_name(path: &str) -> String {
    // 程序化壁纸在状态里是 `generated:<风格>`，磁贴显示中文名；认不出的
    // 字面量原样露出，至少能让人知道配置里写的是什么。
    if let Some(style) = path.strip_prefix("generated:") {
        let name = style.trim();
        return match name.is_empty() {
            true => "未设置".into(),
            false => match Style::parse(name) {
                Some(style) => style.label().to_string(),
                None => name.to_string(),
            },
        };
    }
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).trim();
    match name.is_empty() {
        true => "未设置".into(),
        false => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> Status {
        Status {
            version: "0.1.0".into(),
            uptime_secs: 10,
            wallpaper: "/home/u/walls/night.png".into(),
            night_enabled: true,
            night_temp: 3400,
            clipboard_entries: 12,
            bar_backend: "yl-bar".into(),
            dark: true,
        }
    }

    #[test]
    fn status_fills_quick_state() {
        let quick = Quick::from_status(&status());
        assert!(quick.night);
        assert_eq!(quick.night_temp, 3400);
        assert_eq!(quick.clipboard, 12);
        assert!(quick.dark);
    }

    #[test]
    fn tiles_cover_every_action() {
        let quick = Quick::from_status(&status());
        let tiles = quick.tiles();
        assert_eq!(tiles.len(), 6);
        let actions: Vec<Action> =
            tiles.iter().map(|tile| tile.action).collect();
        for action in [
            Action::ToggleNight,
            Action::WallpaperMenu,
            Action::PowerMenu,
            Action::ToggleTheme,
            Action::RefreshClipboard,
            Action::RefreshStatus,
        ] {
            assert!(actions.contains(&action));
        }
    }

    #[test]
    fn night_tile_reflects_state() {
        let mut quick = Quick::default();
        let off = quick.tiles()[0].clone();
        assert_eq!(off.value, "关闭");
        assert!(!off.active);

        quick.night = true;
        quick.night_temp = 4000;
        let on = quick.tiles()[0].clone();
        assert_eq!(on.value, "4000K");
        assert!(on.active);
    }

    #[test]
    fn wallpaper_shows_basename() {
        let quick = Quick::from_status(&status());
        assert_eq!(quick.tiles()[1].value, "night.png");
    }

    #[test]
    fn generated_wallpaper_shows_style_label() {
        assert_eq!(short_name("generated:rivernight"), "月河");
        assert_eq!(short_name("generated:"), "未设置");
        assert_eq!(short_name("generated:nope"), "nope");
    }

    #[test]
    fn empty_wallpaper_is_labelled() {
        assert_eq!(short_name(""), "未设置");
        assert_eq!(short_name("/"), "未设置");
    }
}
