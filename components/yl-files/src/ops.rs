//! 文件操作：新建、重命名、删除、复制、移动。
//!
//! 全部是纯函数，输入输出只有路径与 `io::Result`，因此可以在任意平台跑单测。
//! 三条不变量：不覆盖已有条目、不跟随符号链接删除目标、失败时把原因原样带回。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// 新建文件夹的默认名。
pub const DEFAULT_FOLDER: &str = "新建文件夹";
/// 新建文件的默认名：带扩展名，双击就能交给对应程序打开。
pub const DEFAULT_FILE: &str = "新建文件.txt";

/// 名字合法性检查；`Err` 里是可以直接展示给用户的理由。
pub fn check_name(name: &str) -> Result<&str, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("名称不能为空");
    }
    if name == "." || name == ".." {
        return Err("名称无效");
    }
    if name.contains('/') {
        return Err("名称不能包含 /");
    }
    Ok(name)
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, reason)
}

/// 在名字上补序号：有扩展名时插在扩展名之前，否则接在末尾。
///
/// `a.txt` → `a 2.txt`，`新建文件夹` → `新建文件夹 2`。序号放扩展名后面会
/// 变成 `a.txt 2`，那已经不是同一个后缀了。
fn numbered(name: &str, counter: usize) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
            format!("{stem} {counter}.{ext}")
        }
        _ => format!("{name} {counter}"),
    }
}

/// 目录里还没有 `base` 时直接用 `base`，否则依次尝试补序号的名字。
///
/// 这是新建的默认名：用户按回车就能得到一个不撞名的结果。
pub fn free_name(dir: &Path, base: &str) -> String {
    if !dir.join(base).exists() {
        return base.to_string();
    }
    for counter in 2..1000 {
        let candidate = numbered(base, counter);
        if !dir.join(&candidate).exists() {
            return candidate;
        }
    }
    base.to_string()
}

/// 新建文件夹，重名时自动补序号，绝不覆盖。
pub fn create_folder(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let name = check_name(name).map_err(invalid)?;
    let mut target = dir.join(name);
    let mut counter = 2;
    while target.exists() {
        target = dir.join(numbered(name, counter));
        counter += 1;
        if counter > 1000 {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "同名条目太多",
            ));
        }
    }
    fs::create_dir(&target)?;
    Ok(target)
}

/// 新建空文件，重名时自动补序号，绝不覆盖。
pub fn create_file(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let name = check_name(name).map_err(invalid)?;
    let mut target = dir.join(name);
    let mut counter = 2;
    while target.exists() {
        target = dir.join(numbered(name, counter));
        counter += 1;
        if counter > 1000 {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "同名条目太多",
            ));
        }
    }
    // `create_new` 在文件已存在时直接报错，补序号与落盘之间没有覆盖窗口。
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)?;
    Ok(target)
}

/// 重命名；目标已存在时报错而不是覆盖。
pub fn rename(path: &Path, name: &str) -> io::Result<PathBuf> {
    let name = check_name(name).map_err(invalid)?;
    let parent = path.parent().ok_or_else(|| invalid("没有父目录"))?;
    let target = parent.join(name);
    if target == path {
        return Ok(target);
    }
    if target.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "同名条目已存在",
        ));
    }
    fs::rename(path, &target)?;
    Ok(target)
}

/// 删除：文件直接删，目录递归删。只该在用户确认之后调用。
///
/// 用 `symlink_metadata` 判断类型，符号链接本身被删掉，不会跟进到目标目录。
pub fn remove(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// 复制出来的条目叫什么：`a.txt` → `a 副本.txt`，目录 `sub` → `sub 副本`。
///
/// 加后缀而不是直接覆盖，是因为复制到同一目录是常见操作，
/// 而覆盖同目录里的文件几乎总是误操作。
pub fn copy_label(name: &str, is_dir: bool) -> String {
    if is_dir {
        return format!("{name} 副本");
    }
    match Path::new(name).extension().and_then(|ext| ext.to_str()) {
        Some(ext) => {
            let stem = name.trim_end_matches(&format!(".{ext}"));
            format!("{stem} 副本.{ext}")
        }
        None => format!("{name} 副本"),
    }
}

/// 目录里可用的目标路径：先试 `name`，撞名就把序号插在扩展名之前。
fn free_target(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = match Path::new(name).extension().and_then(|e| e.to_str())
    {
        Some(ext) => (
            name.trim_end_matches(&format!(".{ext}")).to_string(),
            Some(ext.to_string()),
        ),
        None => (name.to_string(), None),
    };
    for counter in 2..1000 {
        let alt_name = match &ext {
            Some(ext) => format!("{stem} {counter}.{ext}"),
            None => format!("{stem} {counter}"),
        };
        let alt = dir.join(alt_name);
        if !alt.exists() {
            return alt;
        }
    }
    candidate
}

/// 递归复制。符号链接复制链接本身，不跟进目标。
fn copy_entry(source: &Path, target: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(source)?;
    if meta.is_dir() {
        fs::create_dir_all(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_entry(&entry.path(), &target.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if meta.file_type().is_symlink() {
        let link = fs::read_link(source)?;
        return std::os::unix::fs::symlink(link, target);
    }
    fs::copy(source, target).map(|_| ())
}

/// 把条目复制进 `dir`，返回新路径。撞名时自动加「副本」后缀与序号。
pub fn copy_into(source: &Path, dir: &Path) -> io::Result<PathBuf> {
    if dir.starts_with(source) {
        return Err(invalid("不能复制到自身内部"));
    }
    let name = source
        .file_name()
        .ok_or_else(|| invalid("没有文件名"))?
        .to_string_lossy()
        .into_owned();
    let is_dir = fs::symlink_metadata(source)?.is_dir();
    // 目标目录里没撞名就直接沿用原名（跨目录复制不该莫名其妙改名），
    // 只有同目录复制或真撞名时才退到「副本」后缀。
    let plain = dir.join(&name);
    let target = match plain.exists() {
        false => plain,
        true => free_target(dir, &copy_label(&name, is_dir)),
    };
    copy_entry(source, &target)?;
    Ok(target)
}

/// 跨设备移动的原始错误码 `EXDEV`。`ErrorKind::CrossesDevices` 要到 Rust 1.85
/// 才有，这里直接比对错误码，既保住 MSRV 又不引入任何依赖。
const EXDEV: i32 = 18;

/// 把条目移动进 `dir`，返回新路径。撞名时同样补序号，绝不覆盖。
///
/// 跨文件系统时 `rename` 会以 `CrossesDevices` 失败，此时退化成复制再删除，
/// 这也是 `mv` 在不同挂载点之间的实际行为。
pub fn move_into(source: &Path, dir: &Path) -> io::Result<PathBuf> {
    if dir.starts_with(source) {
        return Err(invalid("不能移动到自身内部"));
    }
    let name = source
        .file_name()
        .ok_or_else(|| invalid("没有文件名"))?
        .to_string_lossy()
        .into_owned();
    // 剪切后又粘回原目录：什么都不做，也不该改名。
    if source.parent() == Some(dir) {
        return Ok(source.to_path_buf());
    }
    let target = free_target(dir, &name);
    match fs::rename(source, &target) {
        Ok(()) => Ok(target),
        Err(error) if error.raw_os_error() == Some(EXDEV) => {
            copy_entry(source, &target)?;
            remove(source)?;
            Ok(target)
        }
        Err(error) => Err(error),
    }
}

/// 批量操作的结果：成功落地的目标与失败项。
#[derive(Debug, Default)]
pub struct Batch {
    pub done: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, io::Error)>,
}

impl Batch {
    pub fn ok(&self) -> usize {
        self.done.len()
    }

    pub fn failed(&self) -> usize {
        self.failed.len()
    }

    pub fn is_clean(&self) -> bool {
        self.failed.is_empty()
    }
}

/// 批量落地：逐个调用 [`copy_into`] 或 [`move_into`]，单项失败不中断整批。
///
/// 多选之后的一次拖动、一次粘贴都走这里：失败项被收集起来，成功项照常
/// 落地，因此「三个文件里有一个没权限」不会让另外两个也白做。
fn batch(sources: &[PathBuf], dir: &Path, cut: bool) -> Batch {
    let mut result = Batch::default();
    for source in sources {
        let outcome = match cut {
            true => move_into(source, dir),
            false => copy_into(source, dir),
        };
        match outcome {
            Ok(target) => result.done.push(target),
            Err(error) => result.failed.push((source.clone(), error)),
        }
    }
    result
}

/// 批量复制进 `dir`。
pub fn copy_many(sources: &[PathBuf], dir: &Path) -> Batch {
    batch(sources, dir, false)
}

/// 批量移动进 `dir`。
pub fn move_many(sources: &[PathBuf], dir: &Path) -> Batch {
    batch(sources, dir, true)
}

/// 状态栏里展示用的一句话。
pub fn describe(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir() -> PathBuf {
        let unique = format!(
            "yl-files-ops-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建测试目录");
        dir
    }

    #[test]
    fn rejects_bad_names() {
        assert_eq!(check_name(""), Err("名称不能为空"));
        assert_eq!(check_name("   "), Err("名称不能为空"));
        assert_eq!(check_name("."), Err("名称无效"));
        assert_eq!(check_name(".."), Err("名称无效"));
        assert_eq!(check_name("a/b"), Err("名称不能包含 /"));
        assert_eq!(check_name("  笔记  "), Ok("笔记"));
    }

    #[test]
    fn free_name_avoids_existing_entries() {
        let dir = temp_dir();
        assert_eq!(free_name(&dir, DEFAULT_FOLDER), DEFAULT_FOLDER);
        fs::create_dir(dir.join(DEFAULT_FOLDER)).expect("建目录");
        assert_eq!(free_name(&dir, DEFAULT_FOLDER), "新建文件夹 2");
        fs::create_dir(dir.join("新建文件夹 2")).expect("建目录");
        assert_eq!(free_name(&dir, DEFAULT_FOLDER), "新建文件夹 3");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn create_folder_never_overwrites() {
        let dir = temp_dir();
        let first = create_folder(&dir, "笔记").expect("新建");
        assert_eq!(first, dir.join("笔记"));
        let second = create_folder(&dir, "笔记").expect("再新建");
        assert_eq!(second, dir.join("笔记 2"));
        assert!(second.is_dir());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn create_file_keeps_extension_when_numbering() {
        let dir = temp_dir();
        let first = create_file(&dir, "笔记.txt").expect("新建");
        assert_eq!(first, dir.join("笔记.txt"));
        assert!(first.is_file());
        let second = create_file(&dir, "笔记.txt").expect("再新建");
        // 序号插在扩展名之前，后缀仍然有效。
        assert_eq!(second, dir.join("笔记 2.txt"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn create_file_rejects_empty_name() {
        let dir = temp_dir();
        assert!(create_file(&dir, "  ").is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn create_folder_rejects_empty_name() {
        let dir = temp_dir();
        assert!(create_folder(&dir, " ").is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rename_keeps_contents() {
        let dir = temp_dir();
        let path = dir.join("a.txt");
        fs::write(&path, b"hello").expect("写文件");
        let target = rename(&path, "b.txt").expect("重命名");
        assert_eq!(fs::read(&target).expect("读文件"), b"hello");
        assert!(!path.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rename_same_name_is_noop() {
        let dir = temp_dir();
        let path = dir.join("a.txt");
        fs::write(&path, b"hello").expect("写文件");
        let target = rename(&path, " a.txt ").expect("重命名");
        assert_eq!(target, path);
        assert!(path.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rename_refuses_to_overwrite() {
        let dir = temp_dir();
        fs::write(dir.join("a.txt"), b"a").expect("写文件");
        fs::write(dir.join("b.txt"), b"b").expect("写文件");
        assert!(rename(&dir.join("a.txt"), "b.txt").is_err());
        assert_eq!(fs::read(dir.join("b.txt")).expect("读文件"), b"b");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn remove_deletes_files_and_directories() {
        let dir = temp_dir();
        let file = dir.join("a.txt");
        fs::write(&file, b"x").expect("写文件");
        remove(&file).expect("删文件");
        assert!(!file.exists());

        let nested = dir.join("deep");
        fs::create_dir_all(nested.join("inner")).expect("建目录");
        fs::write(nested.join("inner/b.txt"), b"y").expect("写文件");
        remove(&nested).expect("删目录");
        assert!(!nested.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn copy_label_keeps_extension() {
        assert_eq!(copy_label("a.txt", false), "a 副本.txt");
        assert_eq!(copy_label("notes", false), "notes 副本");
        assert_eq!(copy_label("sub", true), "sub 副本");
        assert_eq!(copy_label("a.tar.gz", false), "a.tar 副本.gz");
    }

    #[test]
    fn copy_into_copies_files_and_directories() {
        let dir = temp_dir();
        fs::write(dir.join("a.txt"), b"hello").expect("写文件");
        let nested = dir.join("deep");
        fs::create_dir_all(nested.join("inner")).expect("建目录");
        fs::write(nested.join("inner/b.txt"), b"y").expect("写文件");
        let dest = temp_dir();

        let copied = copy_into(&dir.join("a.txt"), &dest).expect("复制文件");
        assert_eq!(copied, dest.join("a.txt"), "目标目录没撞名时沿用原名");
        assert_eq!(fs::read(&copied).expect("读文件"), b"hello");
        assert!(dir.join("a.txt").exists(), "复制不该动源文件");

        let copied = copy_into(&nested, &dest).expect("复制目录");
        assert_eq!(copied, dest.join("deep"));
        assert!(copied.join("inner/b.txt").exists());
        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(dest);
    }

    #[test]
    fn copy_into_avoids_overwriting_the_second_time() {
        let dir = temp_dir();
        let dest = temp_dir();
        fs::write(dir.join("a.txt"), b"one").expect("写文件");
        let first = copy_into(&dir.join("a.txt"), &dest).expect("复制");
        let second = copy_into(&dir.join("a.txt"), &dest).expect("再复制");
        let third = copy_into(&dir.join("a.txt"), &dest).expect("第三次复制");
        assert_ne!(first, second);
        assert_eq!(first, dest.join("a.txt"));
        assert_eq!(second, dest.join("a 副本.txt"));
        assert_eq!(third, dest.join("a 副本 2.txt"));
        assert_eq!(fs::read(&first).expect("读文件"), b"one");
        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(dest);
    }

    #[test]
    fn move_into_moves_and_keeps_contents() {
        let dir = temp_dir();
        let dest = temp_dir();
        fs::write(dir.join("a.txt"), b"hello").expect("写文件");
        let moved = move_into(&dir.join("a.txt"), &dest).expect("移动");
        assert_eq!(moved, dest.join("a.txt"));
        assert!(!dir.join("a.txt").exists());
        assert_eq!(fs::read(&moved).expect("读文件"), b"hello");
        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(dest);
    }

    #[test]
    fn move_into_same_directory_is_noop() {
        let dir = temp_dir();
        fs::write(dir.join("a.txt"), b"hello").expect("写文件");
        let moved = move_into(&dir.join("a.txt"), &dir).expect("移动");
        assert_eq!(moved, dir.join("a.txt"));
        assert!(dir.join("a.txt").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn copy_directory_into_itself_is_rejected() {
        let dir = temp_dir();
        fs::create_dir_all(dir.join("inner")).expect("建目录");
        assert!(copy_into(&dir, &dir.join("inner")).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn copy_file_into_own_directory_duplicates_it() {
        let dir = temp_dir();
        fs::write(dir.join("a.txt"), b"hello").expect("写文件");
        let copy = copy_into(&dir.join("a.txt"), &dir).expect("同目录复制");
        assert_eq!(copy, dir.join("a 副本.txt"));
        assert_eq!(fs::read(&copy).expect("读文件"), b"hello");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn copy_many_copies_every_source() {
        let dir = temp_dir();
        let dest = temp_dir();
        for name in ["a.txt", "b.txt"] {
            fs::write(dir.join(name), b"hello").expect("写文件");
        }
        let sources = vec![dir.join("a.txt"), dir.join("b.txt")];
        let batch = copy_many(&sources, &dest);
        assert!(batch.is_clean());
        assert_eq!(batch.ok(), 2);
        assert!(dest.join("a.txt").exists());
        assert!(dest.join("b.txt").exists());
        assert!(dir.join("a.txt").exists(), "复制不该动源文件");
        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(dest);
    }

    #[test]
    fn move_many_keeps_going_after_a_failure() {
        let dir = temp_dir();
        let dest = temp_dir();
        fs::write(dir.join("a.txt"), b"one").expect("写文件");
        fs::write(dir.join("b.txt"), b"two").expect("写文件");
        // 中间一项不存在：整批不该因为这一项停手。
        let sources = vec![dir.join("missing.txt"), dir.join("a.txt")];
        let batch = move_many(&sources, &dest);
        assert_eq!(batch.ok(), 1, "存在的那一项照常落地");
        assert_eq!(batch.failed(), 1);
        assert!(dest.join("a.txt").exists());
        assert!(!dir.join("a.txt").exists());

        // 同名目录占位时补序号，绝不覆盖：这也算成功，但落在新名字上。
        fs::create_dir_all(dest.join("b.txt")).expect("造一个同名目录占位");
        let sources = vec![dir.join("b.txt")];
        let batch = move_many(&sources, &dest);
        assert!(batch.is_clean());
        let target = batch.done.first().expect("应给出落地路径");
        assert_ne!(target, &dest.join("b.txt"), "撞名时不该落到原名上");
        assert!(target.exists());
        assert!(!dir.join("b.txt").exists());
        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(dest);
    }

    #[test]
    fn describe_uses_file_name() {
        assert_eq!(describe(Path::new("/tmp/笔记.md")), "笔记.md");
        assert_eq!(describe(Path::new("/")), "/");
    }
}
