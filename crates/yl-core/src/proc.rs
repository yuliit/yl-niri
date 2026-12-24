//! 外部命令的执行与子进程管理。
//!
//! 组件主循环会调用外部命令（`wpctl`、`nmcli`、`wl-paste` 等），统一在此带上超时，
//! 避免单个命令挂死拖住界面。

use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// 默认超时：这类命令通常在几十毫秒内结束。
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// 查找与当前可执行文件同目录的兄弟程序。
pub fn sibling(name: &str) -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let path = dir.join(name);
    path.is_file().then_some(path)
}

/// 在 `PATH` 里查找程序。
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// 优先用同目录的兄弟程序，找不到再回退 `PATH`：`yl` 也可能被单独拷贝到别处运行。
pub fn sibling_or_which(name: &str) -> Option<PathBuf> {
    sibling(name).or_else(|| which(name))
}

/// 在后台线程等待子进程退出并回收，避免留下 `<defunct>`。
pub fn reap(mut child: Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

/// 运行一条命令并收取输出，最多等待 `timeout`；超时即杀掉子进程并返回 `None`。
///
/// stdout/stderr 走管道且退出前不读取：输出量超过管道缓冲（64 KiB）的命令会阻塞在写上，
/// 最终按超时处理。
pub fn output(command: &mut Command, timeout: Duration) -> Option<Output> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    // 杀完必须回收，否则子进程会变成僵尸挂在 init 名下。
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(_) => return None,
        }
    }
    child.wait_with_output().ok()
}

/// 用默认上限跑一条命令。
pub fn run(command: &mut Command) -> Option<Output> {
    output(command, DEFAULT_TIMEOUT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_returns_stdout() {
        let mut command = Command::new("sh");
        command.args(["-c", "echo hello"]);
        let output = output(&mut command, DEFAULT_TIMEOUT).expect("跑得起来");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "hello");
    }

    #[test]
    fn slow_command_is_killed() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 30"]);
        let started = Instant::now();
        assert!(output(&mut command, Duration::from_millis(80)).is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn missing_binary_is_none() {
        let mut command = Command::new("yl-definitely-not-a-binary");
        assert!(output(&mut command, DEFAULT_TIMEOUT).is_none());
    }
}
