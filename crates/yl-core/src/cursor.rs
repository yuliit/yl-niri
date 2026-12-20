//! XCursor 主题的发现与校验。
//!
//! Wayland 客户端不能自己换光标：光标主题由合成器按 `XCURSOR_THEME` /
//! `XCURSOR_SIZE` 环境变量选择。所以「换鼠标主题」这件事在本项目里只能做两件事：
//! 1. 扫描系统里真实存在的主题，供 `yl-settings` 列出可选项；
//! 2. 把选择写回 `config.toml`，渲染成 niri 的 `environment` 段。
//!
//! 本模块只做第 1 件，且路径全部可注入，便于在非 Linux 机器上单测。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// 一个可用的光标主题。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CursorTheme {
    /// 主题名，即目录名，也就是要写进 `XCURSOR_THEME` 的值。
    pub name: String,
    /// 主题根目录（其下应有 `cursors/`）。
    pub path: PathBuf,
    /// 是否随系统安装（来自 `/usr/share/icons`）而非用户目录。
    pub system: bool,
}

/// 判断某个目录是不是一个光标主题。
///
/// 只认「存在 `cursors/` 子目录」这一条：图标主题也放在 `icons/` 下，
/// 但它们没有光标，写进 `XCURSOR_THEME` 只会得到默认箭头。用 `index.theme`
/// 里的 `Inherits` 判断会误收图标主题，不如直接看有没有光标文件。
pub fn is_cursor_theme(dir: &Path) -> bool {
    dir.join("cursors").is_dir()
}

/// 扫描一组图标目录，返回其中所有的光标主题。
///
/// 同名主题以先出现的目录为准（调用方按「用户目录优先」顺序传入），
/// 这样用户自己装的主题不会被系统的同名主题覆盖。结果按名字升序。
pub fn list_themes(roots: &[PathBuf]) -> Vec<CursorTheme> {
    let mut found: BTreeMap<String, CursorTheme> = BTreeMap::new();
    for (index, root) in roots.iter().enumerate() {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() || !is_cursor_theme(&path) {
                continue;
            }
            let Some(name) = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
            else {
                continue;
            };
            // 先出现的优先：只在不存在同名项时插入。
            found.entry(name.clone()).or_insert(CursorTheme {
                name,
                path,
                system: index > 0,
            });
        }
    }
    found.into_values().collect()
}

/// 默认的图标搜索路径，用户目录优先。
///
/// `XDG_DATA_HOME` 未设置时按规范退回 `~/.local/share`；系统目录固定为
/// `/usr/share/icons`，这是 Arch 与绝大多数发行版的共同路径。
pub fn default_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        roots.push(PathBuf::from(data_home).join("icons"));
    } else if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join(".local/share/icons"));
    }
    roots.push(PathBuf::from("/usr/share/icons"));
    roots
}

/// 主题名是否合法：非空、不含路径分隔符。
///
/// 这条校验是安全边界：主题名会写进 `config.toml` 再拼进 niri 的
/// `environment`，若允许 `../` 或绝对路径，用户配置就能指向任意目录。
pub fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_theme(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(dir.join("cursors")).unwrap();
        dir
    }

    #[test]
    fn detects_theme_by_cursors_dir() {
        let root = std::env::temp_dir().join("yl_cursor_detect_test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        make_theme(&root, "MyCursor");
        std::fs::create_dir_all(root.join("IconOnly")).unwrap();
        assert!(is_cursor_theme(&root.join("MyCursor")));
        assert!(!is_cursor_theme(&root.join("IconOnly")), "图标主题没有光标");
        assert!(!is_cursor_theme(&root.join("Missing")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn lists_only_cursor_themes_sorted() {
        let root = std::env::temp_dir().join("yl_cursor_list_test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        make_theme(&root, "Zed");
        make_theme(&root, "Alpha");
        std::fs::create_dir_all(root.join("NotACursor")).unwrap();
        let themes = list_themes(std::slice::from_ref(&root));
        let names: Vec<&str> =
            themes.iter().map(|theme| theme.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Zed"]);
        assert!(themes.iter().all(|theme| !theme.system));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn user_themes_win_over_system_themes_with_same_name() {
        let user_root = std::env::temp_dir().join("yl_cursor_user_test");
        let system_root = std::env::temp_dir().join("yl_cursor_system_test");
        for root in [&user_root, &system_root] {
            let _ = std::fs::remove_dir_all(root);
            std::fs::create_dir_all(root).unwrap();
        }
        make_theme(&user_root, "Shared");
        make_theme(&system_root, "Shared");
        let themes = list_themes(&[user_root.clone(), system_root.clone()]);
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].path, user_root.join("Shared"));
        assert!(!themes[0].system, "用户目录的同名主题应优先");
        let _ = std::fs::remove_dir_all(&user_root);
        let _ = std::fs::remove_dir_all(&system_root);
    }

    #[test]
    fn missing_roots_are_skipped() {
        let themes = list_themes(&[PathBuf::from("/definitely/not/here")]);
        assert!(themes.is_empty());
    }

    #[test]
    fn name_validation_blocks_path_traversal() {
        assert!(is_valid_name("Adwaita"));
        assert!(is_valid_name("Bibata-Modern-Ice"));
        assert!(!is_valid_name(""));
        assert!(!is_valid_name("../etc"));
        assert!(!is_valid_name("a/b"));
        assert!(!is_valid_name("a\\b"));
        assert!(!is_valid_name(".hidden"));
        assert!(!is_valid_name("/abs"));
    }

    #[test]
    fn default_roots_put_user_dir_first() {
        let roots = default_roots();
        // 非 Linux 环境可能既没有 XDG_DATA_HOME 也没有 HOME，此时只剩系统目录
        assert!(!roots.is_empty());
        assert_eq!(roots[roots.len() - 1], PathBuf::from("/usr/share/icons"));
        assert!(roots.len() <= 2);
    }
}
