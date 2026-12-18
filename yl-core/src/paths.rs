//! 路径与文件助手。
//!
//! 本模块是 `yl-core` 中唯一触碰文件系统的地方，把 XDG 约定与
//! 「唯一真相源 + 派生目录」的布局集中到一处，避免各组件各自拼路径。

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// 派生文件头，写入每个生成物第一行。
pub const GENERATED_HEADER: &str =
    "# 由 yl render 自动生成，请勿手动编辑；改配置请编辑 config.toml 后重新渲染。\n";

/// 用户主目录。
pub fn home() -> PathBuf {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// `$XDG_CONFIG_HOME`，缺省 `~/.config`。
pub fn config_home() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
}

/// `~/.config/yl-niri`。
pub fn yl_dir() -> PathBuf {
    config_home().join("yl-niri")
}

/// `$XDG_DATA_HOME`，缺省 `~/.local/share`。
pub fn data_home() -> PathBuf {
    env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/share"))
}

/// `$XDG_DATA_DIRS` 按冒号拆分，缺省 `/usr/local/share:/usr/share`。
///
/// 启动器按「用户目录在前、系统目录在后」的顺序扫描 `.desktop`，
/// 这样用户覆盖安装的应用会排在系统条目之前。
pub fn data_dirs() -> Vec<PathBuf> {
    match env::var_os("XDG_DATA_DIRS") {
        Some(value) => env::split_paths(&value).collect(),
        None => vec![
            PathBuf::from("/usr/local/share"),
            PathBuf::from("/usr/share"),
        ],
    }
}

/// 唯一真相源：`~/.config/yl-niri/config.toml`。
pub fn config_file() -> PathBuf {
    yl_dir().join("config.toml")
}

/// 派生配置目录：`~/.config/yl-niri/generated`。
pub fn generated_dir() -> PathBuf {
    yl_dir().join("generated")
}

/// 剪贴板历史目录。
pub fn clip_dir() -> PathBuf {
    yl_dir().join("clip")
}

/// 运行时目录，优先 `$XDG_RUNTIME_DIR/yl-niri`。
pub fn runtime_dir() -> PathBuf {
    env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir)
        .join("yl-niri")
}

/// 展开 `~` 前缀。
pub fn expand_tilde(input: &str) -> PathBuf {
    if input == "~" {
        home()
    } else if let Some(rest) = input.strip_prefix("~/") {
        home().join(rest)
    } else {
        PathBuf::from(input)
    }
}

/// 创建 yl-niri 的配置目录树。
pub fn ensure_dirs() -> io::Result<()> {
    fs::create_dir_all(generated_dir())?;
    fs::create_dir_all(clip_dir())?;
    Ok(())
}

/// 原子写入：先写临时文件再改名，避免半截文件被组件读到。
pub fn atomic_write(path: &Path, contents: &str) -> io::Result<()> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent)?;

    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("out");
    let tmp = parent.join(format!(".{name}.tmp"));

    fs::write(&tmp, contents)?;
    if fs::rename(&tmp, path).is_ok() {
        return Ok(());
    }

    let _ = fs::remove_file(&tmp);
    fs::write(path, contents)
}

/// 读取文本文件，失败返回 `None`。
pub fn read_to_string(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilde_expansion_works() {
        let expanded = expand_tilde("~/Pictures/a.png");
        assert!(expanded.is_absolute());
        assert!(expanded.ends_with("Pictures/a.png"));
    }

    #[test]
    fn absolute_path_is_untouched() {
        let path = expand_tilde("/etc/niri/config.kdl");
        assert_eq!(path, PathBuf::from("/etc/niri/config.kdl"));
    }

    #[test]
    fn atomic_write_overwrites_existing() {
        let dir = env::temp_dir().join("yl-core-paths-test");
        let file = dir.join("sample.txt");

        atomic_write(&file, "first").unwrap();
        assert_eq!(read_to_string(&file).as_deref(), Some("first"));

        atomic_write(&file, "second").unwrap();
        assert_eq!(read_to_string(&file).as_deref(), Some("second"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn layout_paths_are_consistent() {
        let root = yl_dir();
        assert!(config_file().starts_with(&root));
        assert!(generated_dir().starts_with(&root));
        assert!(config_file().ends_with("config.toml"));
    }
}
