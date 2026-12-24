//! 目录条目模型：类型推断、尺寸与相对时间、排序。
//!
//! 这一层只做「把目录读成条目列表」这一件事，不关心怎么画。把它单独拎出来
//! 是因为排序、过滤、隐藏文件这些行为最容易被写错，而它们全都可以脱离
//! 图形环境逐条断言。

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use yl_core::config::FileSort;

/// 条目分类。只用于选图标与排序，不影响打开行为。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKind {
    Dir,
    Image,
    Text,
    Code,
    Archive,
    Other,
}

impl EntryKind {
    pub fn is_dir(self) -> bool {
        matches!(self, EntryKind::Dir)
    }

    /// 由文件名推断分类。目录优先，其余按扩展名。
    pub fn from_name(name: &str, is_dir: bool) -> Self {
        if is_dir {
            return EntryKind::Dir;
        }
        match extension_of(name).as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "svg"
            | "avif" | "tif" | "tiff" => EntryKind::Image,
            "txt" | "md" | "rst" | "log" | "org" => EntryKind::Text,
            "rs" | "c" | "h" | "cpp" | "hpp" | "py" | "js" | "ts" | "go"
            | "sh" | "toml" | "yaml" | "yml" | "json" | "kdl" | "html"
            | "css" | "lua" => EntryKind::Code,
            "zip" | "tar" | "gz" | "xz" | "zst" | "bz2" | "7z" | "rar" => {
                EntryKind::Archive
            }
            _ => EntryKind::Other,
        }
    }

    /// 列表行右侧的次要说明。
    pub fn label(self) -> &'static str {
        match self {
            EntryKind::Dir => "文件夹",
            EntryKind::Image => "图片",
            EntryKind::Text => "文档",
            EntryKind::Code => "源码",
            EntryKind::Archive => "压缩包",
            EntryKind::Other => "文件",
        }
    }
}

/// 小写扩展名；没有扩展名时返回空串。
pub fn extension_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
            ext.to_ascii_lowercase()
        }
        _ => String::new(),
    }
}

/// 一个目录条目。
#[derive(Clone, Debug, PartialEq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub kind: EntryKind,
    /// 文件字节数；目录记为 0。
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
    pub ext: String,
}

/// 列表上显示的名字：`show_ext` 关掉时去掉扩展名，只留主干。
///
/// 目录名里常带点（`yl-niri-shell`、`foo.bar`），它们不是扩展名，一律原样显示。
/// 以点开头的隐藏文件（`.bashrc`）整名都是名字，去掉扩展名会只剩一个空串，
/// 因此同样原样保留。
pub fn display_name(name: &str, is_dir: bool, show_ext: bool) -> &str {
    if show_ext || is_dir {
        return name;
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => stem,
        _ => name,
    }
}

impl FileEntry {
    /// 列表上显示的名字：按 [`display_name`] 的规则收起扩展名。
    pub fn shown_name(&self, show_ext: bool) -> &str {
        display_name(&self.name, self.kind.is_dir(), show_ext)
    }

    /// 列表行右侧的完整说明，如 `1.2 MB · 3 天前`。
    pub fn detail(&self, now: SystemTime) -> String {
        if self.kind.is_dir() {
            return self.kind.label().to_string();
        }
        format!(
            "{} · {}",
            human_size(self.size),
            age_text(self.modified, now)
        )
    }
}

/// 把字节数写成人类可读的形式。
///
/// 单位阶梯与取整规则由 [`yl_core::units::human_bytes`] 统一提供，文件管理器
/// 只是把它套进列表的「大小 · 时间」一行。
pub fn human_size(size: u64) -> String {
    yl_core::units::human_bytes(size)
}

/// 相对当前时间的中文描述。读不到时间戳时退回 `—`。
pub fn age_text(modified: Option<SystemTime>, now: SystemTime) -> String {
    let Some(modified) = modified else {
        return "—".to_string();
    };
    let seconds = now
        .duration_since(modified)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    match seconds {
        0..=59 => "刚刚".to_string(),
        60..=3599 => format!("{} 分钟前", seconds / 60),
        3600..=86399 => format!("{} 小时前", seconds / 3600),
        86_400..=2_592_000 => format!("{} 天前", seconds / 86_400),
        _ => format!("{} 个月前", seconds / 2_592_000),
    }
}

/// 读取目录内容。单个条目读元数据失败时退化为「无尺寸、无时间」，不整体报错。
pub fn read_dir(dir: &Path) -> std::io::Result<Vec<FileEntry>> {
    let mut entries = Vec::new();
    for item in std::fs::read_dir(dir)?.flatten() {
        let Some(name) = item.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let path = item.path();
        let meta = item.metadata().ok();
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let size = meta
            .as_ref()
            .map(|m| if m.is_dir() { 0 } else { m.len() })
            .unwrap_or(0);
        let modified = meta.as_ref().and_then(|m| m.modified().ok());
        entries.push(FileEntry {
            kind: EntryKind::from_name(&name, is_dir),
            ext: extension_of(&name),
            hidden: name.starts_with('.'),
            name,
            path,
            size,
            modified,
        });
    }
    Ok(entries)
}

/// 就地排序。`dirs_first` 时目录永远排在最前，再按 `sort` 指定的键排序。
pub fn sort_entries(
    entries: &mut [FileEntry],
    sort: FileSort,
    dirs_first: bool,
) {
    entries.sort_by(|a, b| {
        if dirs_first {
            let by_dir = b.kind.is_dir().cmp(&a.kind.is_dir());
            if by_dir != Ordering::Equal {
                return by_dir;
            }
        }
        let primary = match sort {
            FileSort::Name => Ordering::Equal,
            FileSort::NameDesc => {
                b.name.to_lowercase().cmp(&a.name.to_lowercase())
            }
            FileSort::Modified => b.modified.cmp(&a.modified),
            FileSort::ModifiedAsc => a.modified.cmp(&b.modified),
            FileSort::Size => b.size.cmp(&a.size),
            FileSort::Kind => a.kind.cmp(&b.kind),
        };
        primary.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// 过滤后的条目下标。隐藏文件与搜索词的过滤都在这里，视图只管按下标取条目。
pub fn visible_indices(
    entries: &[FileEntry],
    show_hidden: bool,
    filter: &str,
) -> Vec<usize> {
    let needle = filter.trim().to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| show_hidden || !entry.hidden)
        .filter(|(_, entry)| {
            needle.is_empty() || entry.name.to_lowercase().contains(&needle)
        })
        .map(|(index, _)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn entry(name: &str, kind: EntryKind, size: u64, age: u64) -> FileEntry {
        FileEntry {
            name: name.into(),
            path: PathBuf::from(name),
            kind,
            size,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(age)),
            hidden: name.starts_with('.'),
            ext: extension_of(name),
        }
    }

    #[test]
    fn kind_follows_extension() {
        assert_eq!(EntryKind::from_name("照片.PNG", false), EntryKind::Image);
        assert_eq!(EntryKind::from_name("main.rs", false), EntryKind::Code);
        assert_eq!(EntryKind::from_name("notes.md", false), EntryKind::Text);
        assert_eq!(EntryKind::from_name("a.tar.gz", false), EntryKind::Archive);
        assert_eq!(EntryKind::from_name("随便", false), EntryKind::Other);
        assert_eq!(EntryKind::from_name("目录", true), EntryKind::Dir);
    }

    #[test]
    fn extension_ignores_leading_dot() {
        assert_eq!(extension_of(".bashrc"), "");
        assert_eq!(extension_of("a."), "");
        assert_eq!(extension_of("a.RS"), "rs");
    }

    #[test]
    fn human_size_rounds_sensibly() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1024), "1 KB");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(20 * 1024 * 1024), "20 MB");
    }

    #[test]
    fn dirs_come_first_then_by_key() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let mut entries = vec![
            entry("b.txt", EntryKind::Text, 10, 900_000),
            entry("zdir", EntryKind::Dir, 0, 10),
            entry("a.txt", EntryKind::Text, 99, 950_000),
            entry("adir", EntryKind::Dir, 0, 999_999),
        ];
        sort_entries(&mut entries, FileSort::Name, true);
        let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["adir", "zdir", "a.txt", "b.txt"]);

        sort_entries(&mut entries, FileSort::Modified, true);
        let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["adir", "zdir", "a.txt", "b.txt"]);

        sort_entries(&mut entries, FileSort::Size, false);
        let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a.txt", "b.txt", "adir", "zdir"]);
        let _ = now;
    }

    #[test]
    fn hidden_and_filter_are_applied_together() {
        let entries = vec![
            entry(".secret", EntryKind::Other, 1, 0),
            entry("Report.PDF", EntryKind::Other, 2, 0),
            entry("main.rs", EntryKind::Code, 3, 0),
        ];
        assert_eq!(visible_indices(&entries, false, ""), vec![1, 2]);
        assert_eq!(visible_indices(&entries, true, ""), vec![0, 1, 2]);
        assert_eq!(visible_indices(&entries, false, "rep"), vec![1]);
        assert_eq!(visible_indices(&entries, true, "RS"), vec![2]);
    }

    #[test]
    fn age_text_buckets() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000_000);
        assert_eq!(age_text(Some(now - Duration::from_secs(10)), now), "刚刚");
        assert_eq!(
            age_text(Some(now - Duration::from_secs(120)), now),
            "2 分钟前"
        );
        assert_eq!(
            age_text(Some(now - Duration::from_secs(7200)), now),
            "2 小时前"
        );
        assert_eq!(age_text(None, now), "—");
    }
}
