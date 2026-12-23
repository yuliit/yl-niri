//! 新建 / 重命名 / 删除的确认框状态。
//!
//! 三种动作共用一份输入框：新建与重命名需要打字，删除只需要确认。这里只管
//! 「框里现在写着什么」和「确认后该调用哪个操作」，像素由 `paint` 画。

use std::io;
use std::path::{Path, PathBuf};

use crate::ops;

/// 当前确认框要做什么。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    NewFolder {
        dir: PathBuf,
    },
    NewFile {
        dir: PathBuf,
    },
    Rename {
        path: PathBuf,
    },
    /// 删除一批条目。单选与多选共用同一个分支，只是长度不同。
    Delete {
        paths: Vec<PathBuf>,
    },
}

/// 一个打开的确认框。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub kind: Kind,
    pub text: String,
}

impl Prompt {
    /// 在当前目录新建文件夹：默认名已经避开重名，回车即建。
    pub fn new_folder(dir: &Path) -> Self {
        Self {
            text: ops::free_name(dir, ops::DEFAULT_FOLDER),
            kind: Kind::NewFolder {
                dir: dir.to_path_buf(),
            },
        }
    }

    /// 在当前目录新建文件：默认名带扩展名，双击就能打开。
    pub fn new_file(dir: &Path) -> Self {
        Self {
            text: ops::free_name(dir, ops::DEFAULT_FILE),
            kind: Kind::NewFile {
                dir: dir.to_path_buf(),
            },
        }
    }

    /// 重命名：输入框预填原名，方便只改一部分。
    pub fn rename(path: &Path) -> Self {
        Self {
            text: ops::describe(path),
            kind: Kind::Rename {
                path: path.to_path_buf(),
            },
        }
    }

    /// 删除：不需要输入，名字只用于提示。
    pub fn delete(path: &Path) -> Self {
        Self::delete_many(vec![path.to_path_buf()])
    }

    /// 批量删除：输入框里写一条摘要，真正的名单留在 `kind` 里。
    pub fn delete_many(paths: Vec<PathBuf>) -> Self {
        let text = match paths.len() {
            1 => paths.first().map(|path| ops::describe(path)),
            count => Some(format!("共 {count} 项")),
        }
        .unwrap_or_default();
        Self {
            text,
            kind: Kind::Delete { paths },
        }
    }

    /// 标题。
    pub fn title(&self) -> &'static str {
        match self.kind {
            Kind::NewFolder { .. } => "新建文件夹",
            Kind::NewFile { .. } => "新建文件",
            Kind::Rename { .. } => "重命名",
            Kind::Delete { .. } => "删除条目",
        }
    }

    /// 输入框下方的说明。
    pub fn hint(&self) -> String {
        match &self.kind {
            Kind::NewFolder { dir } | Kind::NewFile { dir } => {
                format!("位置：{}", dir.display())
            }
            Kind::Rename { path } => match path.parent() {
                Some(parent) => format!("位置：{}", parent.display()),
                None => String::from("位置：未知"),
            },
            Kind::Delete { paths } => match paths.len() {
                1 => String::from("删除后无法恢复"),
                count => format!("将删除 {count} 项，删除后无法恢复"),
            },
        }
    }

    /// 是否是危险动作：确认按钮改用错误色。
    pub fn danger(&self) -> bool {
        matches!(self.kind, Kind::Delete { .. })
    }

    /// 是否需要打字。删除只需要确认。
    pub fn editable(&self) -> bool {
        !matches!(self.kind, Kind::Delete { .. })
    }

    /// 确认按钮上的字。
    pub fn confirm_label(&self) -> &'static str {
        match self.kind {
            Kind::Delete { .. } => "删除",
            _ => "确定",
        }
    }

    /// 输入一个字符。
    pub fn insert(&mut self, ch: char) {
        if self.editable() && !ch.is_control() {
            self.text.push(ch);
        }
    }

    /// 退格。
    pub fn backspace(&mut self) {
        if self.editable() {
            self.text.pop();
        }
    }

    /// 执行。返回 `(是否成功, 状态栏文案)`，失败不改变磁盘。
    pub fn commit(&self) -> (bool, String) {
        match &self.kind {
            Kind::NewFolder { dir } => {
                match ops::create_folder(dir, &self.text) {
                    Ok(path) => {
                        (true, format!("已新建 {}", ops::describe(&path)))
                    }
                    Err(error) => {
                        (false, format!("新建失败：{}", reason(&error)))
                    }
                }
            }
            Kind::NewFile { dir } => match ops::create_file(dir, &self.text) {
                Ok(path) => (true, format!("已新建 {}", ops::describe(&path))),
                Err(error) => (false, format!("新建失败：{}", reason(&error))),
            },
            Kind::Rename { path } => match ops::rename(path, &self.text) {
                Ok(target) => {
                    (true, format!("已重命名为 {}", ops::describe(&target)))
                }
                Err(error) => {
                    (false, format!("重命名失败：{}", reason(&error)))
                }
            },
            Kind::Delete { paths } => delete_all(paths),
        }
    }
}

/// 逐项删除：一项失败不影响其余项，最后汇总成一句状态栏文案。
fn delete_all(paths: &[PathBuf]) -> (bool, String) {
    if let [path] = paths {
        return match ops::remove(path) {
            Ok(()) => (true, format!("已删除 {}", ops::describe(path))),
            Err(error) => (false, format!("删除失败：{}", reason(&error))),
        };
    }
    let mut done = 0usize;
    let mut failure: Option<String> = None;
    for path in paths {
        match ops::remove(path) {
            Ok(()) => done += 1,
            Err(error) => {
                if failure.is_none() {
                    failure = Some(reason(&error));
                }
            }
        }
    }
    let failed = paths.len() - done;
    match failure {
        None => (true, format!("已删除 {done} 项")),
        Some(reason) => (
            false,
            format!("已删除 {done} 项，{failed} 项失败：{reason}"),
        ),
    }
}

fn reason(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied => String::from("没有权限"),
        io::ErrorKind::AlreadyExists => String::from("同名条目已存在"),
        io::ErrorKind::NotFound => String::from("条目不存在"),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir() -> PathBuf {
        let unique = format!(
            "yl-files-prompt-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建测试目录");
        dir
    }

    #[test]
    fn new_folder_prefills_free_name() {
        let dir = temp_dir();
        let prompt = Prompt::new_folder(&dir);
        assert_eq!(prompt.text, ops::DEFAULT_FOLDER);
        assert_eq!(prompt.title(), "新建文件夹");
        assert!(prompt.hint().contains(&dir.display().to_string()));
        assert!(prompt.editable());
        assert!(!prompt.danger());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn new_file_prefills_a_name_with_extension() {
        let dir = temp_dir();
        let prompt = Prompt::new_file(&dir);
        assert_eq!(prompt.text, ops::DEFAULT_FILE);
        assert_eq!(prompt.title(), "新建文件");
        assert!(prompt.text.ends_with(".txt"), "默认名应带扩展名");
        assert!(prompt.hint().contains(&dir.display().to_string()));
        assert!(prompt.editable());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn commit_creates_the_file() {
        let dir = temp_dir();
        let prompt = Prompt::new_file(&dir);
        let (ok, message) = prompt.commit();
        assert!(ok, "新建文件应成功：{message}");
        assert!(dir.join(&prompt.text).is_file());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rename_prefills_current_name() {
        let dir = temp_dir();
        let path = dir.join("a.txt");
        fs::write(&path, b"x").expect("写文件");
        let prompt = Prompt::rename(&path);
        assert_eq!(prompt.text, "a.txt");
        assert_eq!(prompt.title(), "重命名");
        assert!(prompt.hint().contains(&dir.display().to_string()));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn delete_prompt_is_not_editable() {
        let dir = temp_dir();
        let path = dir.join("a.txt");
        fs::write(&path, b"x").expect("写文件");
        let mut prompt = Prompt::delete(&path);
        assert_eq!(prompt.text, "a.txt");
        prompt.insert('z');
        prompt.backspace();
        assert_eq!(prompt.text, "a.txt");
        assert!(prompt.danger());
        assert_eq!(prompt.confirm_label(), "删除");
        assert_eq!(prompt.hint(), "删除后无法恢复");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn insert_and_backspace_edit_text() {
        let dir = temp_dir();
        let mut prompt = Prompt::new_folder(&dir);
        prompt.text.clear();
        prompt.insert('笔');
        prompt.insert('记');
        assert_eq!(prompt.text, "笔记");
        prompt.backspace();
        assert_eq!(prompt.text, "笔");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn commit_creates_folder_and_reports() {
        let dir = temp_dir();
        let prompt = Prompt::new_folder(&dir);
        let (ok, message) = prompt.commit();
        assert!(ok, "{message}");
        assert!(dir.join(ops::DEFAULT_FOLDER).is_dir());
        assert!(message.contains(ops::DEFAULT_FOLDER));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn commit_rename_moves_entry() {
        let dir = temp_dir();
        let path = dir.join("a.txt");
        fs::write(&path, b"x").expect("写文件");
        let mut prompt = Prompt::rename(&path);
        prompt.text = String::from("b.txt");
        let (ok, message) = prompt.commit();
        assert!(ok, "{message}");
        assert!(dir.join("b.txt").exists());
        assert!(!path.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn commit_delete_removes_entry() {
        let dir = temp_dir();
        let path = dir.join("a.txt");
        fs::write(&path, b"x").expect("写文件");
        let prompt = Prompt::delete(&path);
        let (ok, message) = prompt.commit();
        assert!(ok, "{message}");
        assert!(!path.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn commit_delete_many_summarizes() {
        let dir = temp_dir();
        let first = dir.join("a.txt");
        let second = dir.join("b.txt");
        fs::write(&first, b"a").expect("写文件");
        fs::write(&second, b"b").expect("写文件");
        let prompt = Prompt::delete_many(vec![first.clone(), second.clone()]);
        assert_eq!(prompt.text, "共 2 项");
        assert_eq!(prompt.hint(), "将删除 2 项，删除后无法恢复");
        assert!(prompt.danger());
        assert!(!prompt.editable());
        let (ok, message) = prompt.commit();
        assert!(ok, "{message}");
        assert_eq!(message, "已删除 2 项");
        assert!(!first.exists());
        assert!(!second.exists());

        let missing = dir.join("gone.txt");
        let prompt = Prompt::delete_many(vec![missing.clone()]);
        let (ok, message) = prompt.commit();
        assert!(!ok, "{message}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn commit_failure_reports_reason() {
        let dir = temp_dir();
        fs::write(dir.join("a.txt"), b"a").expect("写文件");
        fs::write(dir.join("b.txt"), b"b").expect("写文件");
        let mut prompt = Prompt::rename(&dir.join("a.txt"));
        prompt.text = String::from("b.txt");
        let (ok, message) = prompt.commit();
        assert!(!ok);
        assert!(message.contains("同名条目已存在"), "{message}");
        assert!(dir.join("a.txt").exists());
        let _ = fs::remove_dir_all(dir);
    }
}
