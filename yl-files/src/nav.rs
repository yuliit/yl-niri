//! 导航状态：当前目录、光标、过滤词、前进后退栈。
//!
//! 这一层是文件管理器的「脑子」：它决定按下回车会发生什么、返回键退到哪里。
//! 视图层只负责把它的状态画出来，事件层只负责把按键翻译成它的方法调用。

use std::path::PathBuf;

use yl_core::config::FileSort;

use crate::entry::{self, FileEntry};

/// 打开条目后的去向。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// 进入目录。
    Navigate(PathBuf),
    /// 交给编辑器打开文件。
    Open(PathBuf),
}

/// 一次导航的完整状态。
pub struct Nav {
    pub dir: PathBuf,
    pub entries: Vec<FileEntry>,
    /// 搜索词，大小写不敏感，匹配文件名子串。
    pub filter: String,
    pub show_hidden: bool,
    pub sort: FileSort,
    pub dirs_first: bool,
    /// 光标在「可见条目」中的位置，不是 `entries` 的下标。
    pub cursor: usize,
    /// 列表顶部对应的行偏移，可为小数以便平滑滚动。
    pub scroll: f32,
    /// 状态栏提示，例如读取失败或已打开某文件。
    pub message: Option<String>,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
}

impl Nav {
    pub fn new(
        dir: PathBuf,
        show_hidden: bool,
        sort: FileSort,
        dirs_first: bool,
    ) -> Self {
        let mut nav = Self {
            dir,
            entries: Vec::new(),
            filter: String::new(),
            show_hidden,
            sort,
            dirs_first,
            cursor: 0,
            scroll: 0.0,
            message: None,
            back: Vec::new(),
            forward: Vec::new(),
        };
        nav.reload();
        nav
    }

    /// 重新扫描当前目录。读取失败时保留空列表并把错误写进状态栏。
    pub fn reload(&mut self) -> bool {
        match entry::read_dir(&self.dir) {
            Ok(mut entries) => {
                entry::sort_entries(&mut entries, self.sort, self.dirs_first);
                self.entries = entries;
                self.message = None;
                self.clamp_cursor();
                true
            }
            Err(error) => {
                self.entries.clear();
                self.cursor = 0;
                self.message =
                    Some(format!("无法读取 {}：{error}", self.dir.display()));
                false
            }
        }
    }

    /// 可见条目在 `entries` 中的下标。
    pub fn visible(&self) -> Vec<usize> {
        entry::visible_indices(&self.entries, self.show_hidden, &self.filter)
    }

    pub fn visible_len(&self) -> usize {
        self.visible().len()
    }

    pub fn current(&self) -> Option<&FileEntry> {
        let visible = self.visible();
        visible.get(self.cursor).map(|index| &self.entries[*index])
    }

    pub fn current_index(&self) -> Option<usize> {
        self.visible().get(self.cursor).copied()
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// 移动光标。越界时夹在两端，不做环绕——环绕会让「按一下 ↓ 突然回到
    /// 列表顶部」这种误触变得很难受。
    pub fn move_by(&mut self, delta: isize) {
        let len = self.visible_len();
        if len == 0 {
            self.cursor = 0;
            return;
        }
        let target = self.cursor as isize + delta;
        self.cursor = target.clamp(0, len as isize - 1) as usize;
    }

    pub fn set_cursor(&mut self, row: usize) {
        let len = self.visible_len();
        if len == 0 {
            self.cursor = 0;
        } else {
            self.cursor = row.min(len - 1);
        }
    }

    /// 进入某个目录，并把当前目录压进返回栈。
    pub fn navigate(&mut self, dir: PathBuf) -> bool {
        if dir == self.dir {
            return false;
        }
        self.back.push(self.dir.clone());
        self.forward.clear();
        self.dir = dir;
        self.filter.clear();
        self.cursor = 0;
        self.scroll = 0.0;
        self.reload()
    }

    pub fn go_up(&mut self) -> bool {
        let Some(parent) = self.dir.parent().map(PathBuf::from) else {
            return false;
        };
        self.navigate(parent)
    }

    pub fn back(&mut self) -> bool {
        let Some(previous) = self.back.pop() else {
            return false;
        };
        self.forward.push(self.dir.clone());
        self.dir = previous;
        self.filter.clear();
        self.cursor = 0;
        self.scroll = 0.0;
        self.reload()
    }

    pub fn forward(&mut self) -> bool {
        let Some(next) = self.forward.pop() else {
            return false;
        };
        self.back.push(self.dir.clone());
        self.dir = next;
        self.filter.clear();
        self.cursor = 0;
        self.scroll = 0.0;
        self.reload()
    }

    /// 对当前光标处的条目执行「打开」：目录进入，文件交给编辑器。
    pub fn activate(&mut self) -> Option<Action> {
        let entry = self.current()?.clone();
        if entry.kind.is_dir() {
            self.navigate(entry.path);
            None
        } else {
            Some(Action::Open(entry.path))
        }
    }

    /// 打开任意路径：目录直接进入，文件则进入其父目录并把光标停在它上面。
    pub fn open_path(&mut self, path: PathBuf) -> bool {
        let is_dir = std::fs::metadata(&path)
            .map(|meta| meta.is_dir())
            .unwrap_or(false);
        if is_dir {
            return self.navigate(path);
        }
        let Some(parent) = path.parent().map(PathBuf::from) else {
            return false;
        };
        if parent != self.dir {
            self.navigate(parent.clone());
        }
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            let visible = self.visible();
            for (row, index) in visible.iter().enumerate() {
                if self.entries[*index].name == name {
                    self.cursor = row;
                    break;
                }
            }
        }
        true
    }

    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        self.cursor = 0;
        self.scroll = 0.0;
        self.clamp_cursor();
    }

    /// 把光标与滚动位置收进当前可见范围。过滤词变化后必须调用。
    pub fn clamp_cursor(&mut self) {
        let len = self.visible_len();
        if len == 0 {
            self.cursor = 0;
            self.scroll = 0.0;
        } else if self.cursor >= len {
            self.cursor = len - 1;
        }
    }

    /// 让光标保持在可视区域，并顺带把滚动位置夹回合法区间。
    pub fn ensure_visible(&mut self, rows: usize) {
        if rows == 0 {
            return;
        }
        let row = self.cursor as f32;
        let top = self.scroll;
        let bottom = self.scroll + rows as f32 - 1.0;
        if row < top {
            self.scroll = row;
        } else if row > bottom {
            self.scroll = row - (rows as f32 - 1.0);
        }
        self.clamp_scroll(rows);
    }

    pub fn scroll_by(&mut self, delta: f32, rows: usize) {
        self.scroll += delta;
        self.clamp_scroll(rows);
    }

    pub fn clamp_scroll(&mut self, rows: usize) {
        let max = (self.visible_len().saturating_sub(rows)) as f32;
        self.scroll = self.scroll.clamp(0.0, max);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_dir() -> PathBuf {
        let unique = format!(
            "yl-files-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(dir.join("folder")).expect("建测试目录");
        std::fs::write(dir.join("b.txt"), b"hi").expect("写测试文件");
        std::fs::write(dir.join(".hidden"), b"x").expect("写隐藏文件");
        dir
    }

    #[test]
    fn nav_scan_and_move() {
        let dir = sample_dir();
        let mut nav = Nav::new(dir.clone(), false, FileSort::Name, true);
        assert_eq!(nav.visible_len(), 2);
        assert_eq!(nav.current().map(|e| e.name.as_str()), Some("folder"));
        nav.move_by(1);
        assert_eq!(nav.current().map(|e| e.name.as_str()), Some("b.txt"));
        nav.move_by(10);
        assert_eq!(nav.cursor, 1);
        nav.move_by(-10);
        assert_eq!(nav.cursor, 0);

        nav.show_hidden = true;
        nav.clamp_cursor();
        assert_eq!(nav.visible_len(), 3);

        nav.set_filter("B".into());
        assert_eq!(nav.visible_len(), 1);
        assert_eq!(nav.current().map(|e| e.name.as_str()), Some("b.txt"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enter_and_leave_directory() {
        let dir = sample_dir();
        let mut nav = Nav::new(dir.clone(), false, FileSort::Name, true);
        assert!(nav.activate().is_none());
        assert_eq!(nav.dir, dir.join("folder"));
        assert!(nav.can_back());
        assert!(nav.back());
        assert_eq!(nav.dir, dir);
        assert!(nav.can_forward());
        assert!(nav.forward());
        assert_eq!(nav.dir, dir.join("folder"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_path_places_cursor_on_file() {
        let dir = sample_dir();
        let mut nav = Nav::new(dir.clone(), false, FileSort::Name, true);
        assert!(nav.open_path(dir.join("b.txt")));
        assert_eq!(nav.dir, dir);
        assert_eq!(nav.current().map(|e| e.name.as_str()), Some("b.txt"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scroll_stays_in_range() {
        let dir = sample_dir();
        let mut nav = Nav::new(dir.clone(), false, FileSort::Name, true);
        nav.set_cursor(5);
        nav.ensure_visible(2);
        assert!(nav.scroll >= 0.0);
        assert_eq!(nav.scroll, 0.0);
        nav.set_cursor(1);
        nav.ensure_visible(2);
        assert_eq!(nav.scroll, 0.0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
