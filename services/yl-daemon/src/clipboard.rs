//! 剪贴板历史服务。
//!
//! `yl-wayland` 目前没有数据设备协议，因此系统剪贴板走 `wl-paste` / `wl-copy`
//! 子进程。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use yl_core::clipboard::{self, Entry, History};
use yl_core::paths;

/// 剪贴板历史存储。
pub struct Store {
    dir: PathBuf,
    history: History,
}

impl Store {
    /// 从磁盘恢复历史。目录不存在或读不到时按空历史处理：第一次使用时
    /// 落盘会自动建目录。
    pub fn load() -> Self {
        let dir = paths::clip_dir();
        let history =
            History::with_entries(read_entries(&dir), clipboard::MAX_ENTRIES);
        Self { dir, history }
    }

    /// 历史条数，供 `yl ipc status` 展示。
    pub fn len(&self) -> u64 {
        self.history.len() as u64
    }

    /// 预览文本，最新在前。
    pub fn previews(&self, limit: usize) -> Vec<String> {
        self.history.previews(limit)
    }

    /// 从系统剪贴板抓取一次，成功时返回一句可以直接给用户看的结果。
    pub fn refresh(&mut self) -> Result<String, String> {
        let text = paste_system().ok_or_else(|| {
            String::from("读取系统剪贴板失败：请确认已安装 wl-clipboard")
        })?;
        if text.trim().is_empty() {
            return Err(String::from("系统剪贴板是空的"));
        }
        if !clipboard::is_storable(&text) {
            return Err(format!(
                "剪贴板内容超过 {} 字节上限，未写入历史",
                clipboard::MAX_TEXT_BYTES
            ));
        }
        if self.history.get(0).is_some_and(|entry| entry.text == text) {
            return Ok(String::from("剪贴板内容已在历史最前，未重复记录"));
        }
        self.history.push(&text, now_millis());
        self.persist()
            .map_err(|error| format!("写入剪贴板历史失败：{error}"))?;
        Ok(format!("已记录剪贴板内容（共 {} 条）", self.history.len()))
    }

    /// 把第 `index` 条放回系统剪贴板。
    pub fn paste(&self, index: usize) -> Result<String, String> {
        let entry = self
            .history
            .get(index)
            .ok_or_else(|| format!("剪贴板历史里没有第 {index} 条记录"))?;
        if !copy_system(&entry.text) {
            return Err(String::from(
                "写入系统剪贴板失败：请确认已安装 wl-clipboard",
            ));
        }
        Ok(format!("已放回剪贴板：{}", clipboard::preview(&entry.text)))
    }

    /// 按内存里的历史重建目录。
    ///
    /// 每次抓取都整目录重写：条目可能因为去重合并或超出上限而整体错位，增量改会留下旧文件。
    fn persist(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if is_history_file(&path) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        for (index, entry) in self.history.entries().iter().enumerate() {
            let name = format!("{:013}-{index:03}.txt", entry.at_millis);
            paths::atomic_write(&self.dir.join(name), &entry.text)?;
        }
        Ok(())
    }
}

fn is_history_file(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()) == Some("txt")
}

/// 读出目录里的全部条目。
fn read_entries(dir: &Path) -> Vec<Entry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|item| {
            let path = item.path();
            if !path.is_file() || !is_history_file(&path) {
                return None;
            }
            let stem = path.file_stem()?.to_str()?;
            let at_millis = stem.split('-').next()?.parse::<u64>().ok()?;
            let text = std::fs::read_to_string(&path).ok()?;
            Some(Entry { at_millis, text })
        })
        .collect()
}

/// 读一次剪贴板的上限。
/// 所以这里必须有上限。
const PASTE_TIMEOUT: Duration = Duration::from_secs(3);

/// 写一次剪贴板的上限。
const COPY_TIMEOUT: Duration = Duration::from_secs(5);

/// 读取系统剪贴板；没有 `wl-clipboard` 或超时都返回 `None`。
fn paste_system() -> Option<String> {
    let mut command = Command::new("wl-paste");
    command.arg("--no-newline").stderr(Stdio::null());
    let output = yl_core::proc::output(&mut command, PASTE_TIMEOUT)?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// 把文本放进系统剪贴板。
fn copy_system(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    use std::io::Write;
    let mut child = match Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    let written = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(text.as_bytes()).is_ok(),
        None => false,
    };
    if !written {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    }
    let deadline = Instant::now() + COPY_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() >= deadline => {
                // 驻留前台的老版 `wl-copy`：内容已经交给它了，杀掉会丢，
                // 但让它一直挂着会拖住整个守护，只能按失败处理。
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => return false,
        }
    }
}

/// 当前时间，毫秒精度。取不到系统时间时退回 0：排序会退化，但不会崩。
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_files_are_recognized_by_extension() {
        assert!(is_history_file(Path::new("/clip/1700000000123-000.txt")));
        assert!(!is_history_file(Path::new("/clip/notes.md")));
        assert!(!is_history_file(Path::new("/clip/1700000000123-000")));
    }

    #[test]
    fn millis_are_read_from_the_name_prefix() {
        let stem = "1700000000123-004";
        let parsed: u64 = stem.split('-').next().unwrap().parse().unwrap();
        assert_eq!(parsed, 1_700_000_000_123);
    }
}
