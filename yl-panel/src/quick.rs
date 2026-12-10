//! 快捷设置：磁贴模型与动作派发。
//!
//! 磁贴本身不实现任何系统操作，只描述「点了要做什么」，由 `main` 把动作
//! 翻译成发给 `yld` 的 IPC 请求。这样磁贴的定义可以完全单测，而真正的
//! 副作用集中在一处。

use yl_ipc::Status;

/// 磁贴点击后的动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// 切换夜间色温。
    ToggleNight,
    /// 切到壁纸目录里的下一张。
    NextWallpaper,
    /// 重新应用当前壁纸。
    ReapplyWallpaper,
    /// 重新渲染派生配置并热重载全部组件。
    ReloadConfig,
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
                action: Action::NextWallpaper,
                active: false,
            },
            Tile {
                label: "重新应用".into(),
                value: "当前壁纸".into(),
                action: Action::ReapplyWallpaper,
                active: false,
            },
            Tile {
                label: "主题".into(),
                value: match self.dark {
                    true => "深色".into(),
                    false => "浅色".into(),
                },
                action: Action::ReloadConfig,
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
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .trim();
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
        let actions: Vec<Action> = tiles.iter().map(|tile| tile.action).collect();
        for action in [
            Action::ToggleNight,
            Action::NextWallpaper,
            Action::ReapplyWallpaper,
            Action::ReloadConfig,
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
    fn empty_wallpaper_is_labelled() {
        assert_eq!(short_name(""), "未设置");
        assert_eq!(short_name("/"), "未设置");
    }
}