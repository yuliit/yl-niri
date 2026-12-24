//! 剪贴板历史服务。
//!
//! `yl-wayland` 目前没有数据设备协议，因此系统剪贴板走 `wl-paste` /
//! `wl-copy` 这两个外部命令：niri 环境下 `wl-clipboard` 几乎是必备工具，有就
//! 用、没有就明确报错，而不是静默失效。
//!
//! 历史本身落在 `~/.config/yl-niri-shell/clip/`，一条一个文件，重启不丢。目录即
//! 数据库：条目少（最多 200 条）、每条就是一段文本，用目录比引入任何存储
//! 依赖都简单，用户还能直接用编辑器翻看。
//!
//! 刻意不做「后台自动监听」：那需要数据设备协议，退一步用轮询 `wl-paste`
//! 则会在每次复制后拉起一个子进程、并让守护一直醒着。改成「打开面板或执行
//! `yl clip refresh` 时抓取一次」，开销与收益才匹配。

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
    ///
    /// 下标与 [`Store::previews`] 的顺序一致：面板选中的第 `n` 项直接传回来。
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
    /// 每次抓取都整目录重写：条目可能因为去重合并或超出上限而整体错位，
    /// 逐个追踪「哪个文件对应哪条」比重写 200 个小文件麻烦得多，而抓取本身
    /// 是低频操作。文件名带上时间戳与下标，保证同一毫秒内也不会撞名。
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
///
/// 文件名形如 `1700000000123-000.txt`，时间戳在下标之前；解析失败的文件
/// 直接跳过（可能来自手工创建或被别的版本写过），不让它挡住其余条目。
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
///
/// `wl-paste` 要等剪贴板的持有者把数据送过来：持有者卡住或已经不在时它可
/// 以一直等下去。守护进程是串行处理请求的，一次卡死就是所有组件跟着卡死，
/// 所以这里必须有上限。
const PASTE_TIMEOUT: Duration = Duration::from_secs(3);

/// 写一次剪贴板的上限。
///
/// 老版本 `wl-clipboard` 的 `wl-copy` 会驻留前台当提供者、不退出，等它退出
/// 就等于永久挂起。给个上限，超时就当写入失败。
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
///
/// 用 `wl-copy` 的默认行为（读完 stdin 后驻留提供内容），所以要等它退出再
/// 返回；新版会 fork 后立刻退出，老版驻留前台，这时靠 [`COPY_TIMEOUT`] 兜住，
/// 免得整个守护被一个子进程拖住。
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
