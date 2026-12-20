//! 外部命令的限时执行。
//!
//! 组件的主循环里会调外部命令（`wpctl`、`nmcli`、`wl-paste`……）。`Command`
//! 自带的 `output()` 没有超时，一条卡住的命令就会把整个事件循环钉死：界面
//! 不再重绘，IPC 指令也排着队没人处理，用户看到的是「点哪个组件都没反应」。
//!
//! 所以统一走这里：到点直接杀掉子进程，按「没拿到结果」返回。调用方本来
//! 就要处理「命令失败」，多一种失败原因不需要额外的分支。

use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// 默认上限：这些命令正常都在几十毫秒内结束，5 秒足够宽松。
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// 跑一条命令并收下输出，最多等 `timeout`。
///
/// 超时返回 `None`（并杀掉子进程），调用方与「命令不存在」按同一种失败处理。
/// 注意 stdout/stderr 走管道且不边跑边读：命令的输出超过管道缓冲（64 KiB）
/// 时会先阻塞在写端，此时只能等到超时被杀。本仓库用到的命令输出都很小，
/// 真要跑大输出的命令请自行另起线程读。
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
