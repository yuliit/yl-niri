//! 导航状态：当前目录、光标、过滤词、前进后退栈。
//!
//! 这一层是文件管理器的「脑子」：它决定按下回车会发生什么、返回键退到哪里。
//! 视图层只负责把它的状态画出来，事件层只负责把按键翻译成它的方法调用。

use std::path::PathBuf;

use yl_core::config::FileSort;
use yl_ui::field::Field;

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
    pub filter: Field,
    pub show_hidden: bool,
    /// 列表上是否带着扩展名显示。关掉时只显示主干名，扩展名仍留在
    /// [`FileEntry::name`] 里，排序、打开、重命名都不受影响。
    pub show_ext: bool,
    pub sort: FileSort,
    pub dirs_first: bool,
    /// 光标在「可见条目」中的位置，不是 `entries` 的下标。
    pub cursor: usize,
    /// 列表顶部对应的行偏移，可为小数以便平滑滚动。
    pub scroll: f32,
    /// 状态栏提示，例如读取失败或已打开某文件。
    pub message: Option<String>,
    /// 这条提示是不是坏消息。状态栏据此换用错误色：成功提示刷成红色会让人
    /// 以为操作出了问题。
    pub message_error: bool,
    /// 多选：一组「可见条目」行号，升序去重，与光标同一坐标系。
    ///
    /// 光标是「焦点」，选中集是「要操作的那批条目」，两者可以不一致：
    /// 用 Ctrl 点掉最后一行之后焦点仍在原地，但已经没有可操作的条目了。
    selected: Vec<usize>,
    /// Shift 连选的锚点：最近一次不带修饰的选中落在哪一行。
    anchor: usize,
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
            filter: Field::new(),
            show_hidden,
            show_ext: true,
            sort,
            dirs_first,
            cursor: 0,
            scroll: 0.0,
            message: None,
            message_error: false,
            selected: Vec::new(),
            anchor: 0,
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
                self.message_error = false;
                self.clamp_cursor();
                true
            }
            Err(error) => {
                self.entries.clear();
                self.cursor = 0;
                self.warn(format!("无法读取 {}：{error}", self.dir.display()));
                false
            }
        }
    }

    /// 写一条普通提示：操作成功、正在做某件事。
    pub fn say(&mut self, text: impl Into<String>) {
        self.message = Some(text.into());
        self.message_error = false;
    }

    /// 写一条坏消息：操作被拒绝或失败，状态栏用错误色强调。
    pub fn warn(&mut self, text: impl Into<String>) {
        self.message = Some(text.into());
        self.message_error = true;
    }

    /// 可见条目在 `entries` 中的下标。
    pub fn visible(&self) -> Vec<usize> {
        entry::visible_indices(
            &self.entries,
            self.show_hidden,
            self.filter.text(),
        )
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
            self.selected.clear();
            return;
        }
        let target = self.cursor as isize + delta;
        self.cursor = target.clamp(0, len as isize - 1) as usize;
        self.select_only(self.cursor);
    }

    /// 选中且只选中某一行。点击、方向键都走这一份语义。
    pub fn set_cursor(&mut self, row: usize) {
        self.select_only(row);
    }

    /// 只选中某一行，并把锚点挪到它上面。
    pub fn select_only(&mut self, row: usize) {
        let len = self.visible_len();
        if len == 0 {
            self.cursor = 0;
            self.anchor = 0;
            self.selected.clear();
            return;
        }
        let row = row.min(len - 1);
        self.cursor = row;
        self.anchor = row;
        self.selected = vec![row];
    }

    /// 只挪焦点、不动选中集。滚轮把光标带进视口时用，多选不该被滚动清掉。
    pub fn set_focus(&mut self, row: usize) {
        let len = self.visible_len();
        if len == 0 {
            self.cursor = 0;
            return;
        }
        self.cursor = row.min(len - 1);
    }

    /// Ctrl 点：在选中集里切换一行。焦点跟着落到这一行，但不会被塞回去，
    /// 因此「把唯一选中项点掉」得到的是空选中集，而不是又把它选上。
    pub fn toggle(&mut self, row: usize) {
        let len = self.visible_len();
        if len == 0 {
            return;
        }
        let row = row.min(len - 1);
        match self.selected.binary_search(&row) {
            Ok(index) => {
                self.selected.remove(index);
            }
            Err(index) => self.selected.insert(index, row),
        }
        self.cursor = row;
        self.anchor = row;
    }

    /// Shift 点 / Shift 方向键：从锚点连选到这一行，端点跟着指针走。
    pub fn extend_to(&mut self, row: usize) {
        let len = self.visible_len();
        if len == 0 {
            return;
        }
        let row = row.min(len - 1);
        let (lo, hi) = (self.anchor.min(row), self.anchor.max(row));
        self.selected = (lo..=hi).collect();
        self.cursor = row;
    }

    /// 以光标为锚点向某个方向再连选 `delta` 行，供 Shift + 方向键使用。
    pub fn extend_by(&mut self, delta: isize) {
        let len = self.visible_len();
        if len == 0 {
            return;
        }
        let target = (self.cursor as isize + delta).clamp(0, len as isize - 1);
        self.extend_to(target as usize);
    }

    /// 全选当前可见条目。焦点留在原处，锚点跟着走。
    pub fn select_all(&mut self) {
        let len = self.visible_len();
        if len == 0 {
            self.selected.clear();
            return;
        }
        self.selected = (0..len).collect();
        self.cursor = self.cursor.min(len - 1);
        self.anchor = self.cursor;
    }

    /// 清空选中集：点空白处、按 Esc 之后回到「什么都没选」的状态。
    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    pub fn is_selected(&self, row: usize) -> bool {
        self.selected.binary_search(&row).is_ok()
    }

    pub fn selected_rows(&self) -> &[usize] {
        &self.selected
    }

    pub fn selection_len(&self) -> usize {
        self.selected.len()
    }

    /// 选中集里各条目的完整路径，顺序与列表一致。
    pub fn selected_paths(&self) -> Vec<PathBuf> {
        let visible = self.visible();
        self.selected
            .iter()
            .filter_map(|row| visible.get(*row))
            .map(|index| self.entries[*index].path.clone())
            .collect()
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

    /// 直接换到某个目录，不动返回栈：切换标签页时用。
    ///
    /// 标签之间的跳转不是「历史」，压进返回栈会让 Back 键跳进另一个标签的
    /// 目录里，看起来像走了回头路。
    pub fn jump_to(&mut self, dir: PathBuf) -> bool {
        if dir == self.dir {
            return false;
        }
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

    pub fn set_filter(&mut self, filter: impl Into<Field>) {
        self.filter = filter.into();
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
        // 列表内容变了，旧的选中集里的行号已经指向别的条目，直接收敛到光标。
        self.selected = match len {
            0 => Vec::new(),
            _ => vec![self.cursor],
        };
        self.anchor = self.cursor;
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

        nav.set_filter("B");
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
    fn messages_carry_their_severity() {
        let dir = sample_dir();
        let mut nav = Nav::new(dir.clone(), false, FileSort::Name, true);
        nav.warn("坏了");
        assert_eq!(nav.message.as_deref(), Some("坏了"));
        assert!(nav.message_error, "坏消息要能被状态栏认出来");
        nav.say("好了");
        assert_eq!(nav.message.as_deref(), Some("好了"));
        assert!(!nav.message_error, "成功提示不该染上错误色");
        nav.reload();
        assert_eq!(nav.message, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ctrl_and_shift_build_the_selection() {
        let dir = sample_dir();
        let mut nav = Nav::new(dir.clone(), false, FileSort::Name, true);
        nav.show_hidden = true;
        nav.reload();
        assert_eq!(nav.visible_len(), 3);
        nav.select_only(0);
        assert_eq!(nav.selected_rows(), &[0]);
        nav.toggle(1);
        assert_eq!(nav.selected_rows(), &[0, 1], "Ctrl 点应追加");
        assert_eq!(nav.cursor, 1, "焦点跟到最后点的那一行");
        nav.toggle(1);
        assert_eq!(nav.selected_rows(), &[0], "再点一次应移除");
        nav.select_only(2);
        nav.extend_to(0);
        assert_eq!(nav.selected_rows(), &[0, 1, 2], "Shift 连选整段");
        assert_eq!(nav.cursor, 0, "端点跟着指针走");
        // Shift + 方向键：锚点不动、焦点逐步前移，回退时选区跟着收缩。
        nav.select_only(0);
        nav.extend_by(1);
        assert_eq!(nav.selected_rows(), &[0, 1], "从锚点连选一行");
        nav.extend_by(1);
        assert_eq!(nav.selected_rows(), &[0, 1, 2], "继续前移应扩到三行");
        nav.extend_by(-1);
        assert_eq!(nav.selected_rows(), &[0, 1], "回退应缩回两行");
        nav.select_all();
        assert_eq!(nav.selection_len(), 3);
        assert!(nav.is_selected(2));
        assert_eq!(nav.selected_paths().len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn selection_collapses_when_the_list_changes() {
        let dir = sample_dir();
        let mut nav = Nav::new(dir.clone(), false, FileSort::Name, true);
        nav.select_all();
        assert_eq!(nav.selection_len(), 2);
        nav.set_filter("b");
        assert_eq!(nav.selection_len(), 1, "过滤后旧行号已失效，收敛到光标");
        assert!(nav.is_selected(nav.cursor));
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
