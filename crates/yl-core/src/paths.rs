//! 路径与文件助手。
//!
//! 本模块是 `yl-core` 中唯一触碰文件系统的地方，把 XDG 约定与
//! 「唯一真相源 + 派生目录」的布局集中到一处，避免各组件各自拼路径。

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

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

/// 配置、状态、运行时目录统一用这个名字。
const DIR_NAME: &str = "yl-niri-shell";

/// 改名前的目录名：仓库还叫 `yl-niri` 时，配置与状态都挂在它下面。
const LEGACY_DIR_NAME: &str = "yl-niri";

/// 搬迁只在首次取用时做一次，之后直接命中缓存：这两个目录会被反复取用，
/// 而且「搬不搬」的结论在进程生命周期内不会变。
static CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();
static STATE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// `~/.config/yl-niri-shell`。
pub fn yl_dir() -> PathBuf {
    CONFIG_DIR.get_or_init(|| adopt(&config_home())).clone()
}

/// 取 `<base>/yl-niri-shell`，旧目录还在而新目录还没有时顺手搬过来。
///
/// 仓库改名后，老用户的配置、剪贴板历史、窗口尺寸都还留在 `yl-niri` 里；
/// 不搬的话组件看到的是一个空的新目录，等于配置凭空消失。
///
/// 搬迁失败时退回旧目录继续用——宁可继续跑旧路径，也不能让组件对着空目录
/// 写出一份新配置，把用户原来的设置顶掉。
fn adopt(base: &Path) -> PathBuf {
    let current = base.join(DIR_NAME);
    let legacy = base.join(LEGACY_DIR_NAME);
    if current.exists() || !legacy.is_dir() {
        return current;
    }
    match fs::rename(&legacy, &current) {
        Ok(()) => current,
        Err(error) => {
            eprintln!(
                "[yl] 无法把 {} 搬到 {}：{error}",
                legacy.display(),
                current.display()
            );
            legacy
        }
    }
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

/// 唯一真相源：`~/.config/yl-niri-shell/config.toml`。
pub fn config_file() -> PathBuf {
    yl_dir().join("config.toml")
}

/// 派生配置目录：`~/.config/yl-niri-shell/generated`。
pub fn generated_dir() -> PathBuf {
    yl_dir().join("generated")
}

/// 剪贴板历史目录。
pub fn clip_dir() -> PathBuf {
    yl_dir().join("clip")
}

/// `$XDG_STATE_HOME`，缺省 `~/.local/state`。
pub fn state_home() -> PathBuf {
    env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/state"))
}

/// 持久化状态目录：`~/.local/state/yl-niri-shell`。
///
/// 与 [`runtime_dir`] 的区别是「重启后仍然有用」：窗口尺寸这类用户调过的
/// 设置写在这里，关机也不会丢；运行时锁文件之类写进 `XDG_RUNTIME_DIR`。
pub fn state_dir() -> PathBuf {
    STATE_DIR.get_or_init(|| adopt(&state_home())).clone()
}

/// 某个窗口记住的尺寸：`~/.local/state/yl-niri-shell/windows/<app_id>.toml`。
pub fn window_state_file(app_id: &str) -> PathBuf {
    state_dir().join("windows").join(format!("{app_id}.toml"))
}

/// 运行时目录，优先 `$XDG_RUNTIME_DIR/yl-niri-shell`。
pub fn runtime_dir() -> PathBuf {
    env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir)
        .join(DIR_NAME)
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

/// 把家目录前缀折成 `~`，用于界面上显示路径。
///
/// 与 [`expand_tilde`] 互逆：面板与弹窗里的路径动辄五六层，直接显示会把
/// 一行文字挤到省略号，折成 `~/…` 之后剩下的部分才是用户真正关心的。
pub fn shorten_home(path: &str) -> String {
    let home = home();
    let home = home.to_string_lossy();
    match path.strip_prefix(home.as_ref()) {
        Some(rest) => format!("~{}", rest),
        None => path.to_string(),
    }
}

/// 创建 yl-niri-shell 的配置目录树。
pub fn ensure_dirs() -> io::Result<()> {
    fs::create_dir_all(generated_dir())?;
    fs::create_dir_all(clip_dir())?;
    Ok(())
}

/// 原子写入：先写临时文件再改名，避免半截文件被组件读到。
pub fn atomic_write(path: &Path, contents: &str) -> io::Result<()> {
    // 内容与磁盘上完全一致时直接返回：派生配置每次重载都会整体重算一遍，内容
    // 通常没变；此时若照常改名落盘，mtime 会跟着变，正在监听这些文件的外部
    // 程序（niri 读生成的 kdl、终端读 yl-term.toml）就会白白重新解析一次。
    if fs::read_to_string(path).is_ok_and(|existing| existing == contents) {
        return Ok(());
    }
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
    fn atomic_write_skips_identical_contents() {
        use std::os::unix::fs::MetadataExt;

        let dir = env::temp_dir().join("yl-core-paths-same");
        let file = dir.join("same.txt");

        atomic_write(&file, "unchanged").unwrap();
        let before = fs::metadata(&file).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
        atomic_write(&file, "unchanged").unwrap();
        let after = fs::metadata(&file).unwrap();

        // 同名临时文件改名会换 inode；inode 没变才说明这次真的没落盘。
        assert_eq!(before.ino(), after.ino());
        assert_eq!(after.modified().unwrap(), before.modified().unwrap());
        assert_eq!(read_to_string(&file).as_deref(), Some("unchanged"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn layout_paths_are_consistent() {
        let root = yl_dir();
        assert!(config_file().starts_with(&root));
        assert!(generated_dir().starts_with(&root));
        assert!(config_file().ends_with("config.toml"));
    }

    #[test]
    fn legacy_directory_is_adopted_with_its_contents() {
        let base = env::temp_dir().join("yl-core-paths-adopt");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join(LEGACY_DIR_NAME)).unwrap();
        fs::write(base.join(LEGACY_DIR_NAME).join("config.toml"), "keep")
            .unwrap();

        let adopted = adopt(&base);
        assert_eq!(adopted, base.join(DIR_NAME));
        assert_eq!(
            read_to_string(&adopted.join("config.toml")).as_deref(),
            Some("keep")
        );
        // 搬完旧目录就没了，不会被第二次调用重新捡回来。
        assert!(!base.join(LEGACY_DIR_NAME).exists());
        assert_eq!(adopt(&base), base.join(DIR_NAME));

        let _ = fs::remove_dir_all(&base);
    }
}
