//! 系统剪贴板：走 `wl-copy` / `wl-paste`。
//!
//! 与终端、文件管理器同一套命令行封装，不额外引入数据设备协议实现。

use std::io::Write;
use std::process::{Command, Stdio};

/// 把文本放进系统剪贴板。
pub fn copy(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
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
    let status = child.wait();
    written && status.map(|status| status.success()).unwrap_or(false)
}

/// 读取系统剪贴板；拿不到时返回 `None`。
pub fn paste() -> Option<String> {
    let output = Command::new("wl-paste")
        .arg("--no-newline")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_copy_is_skipped() {
        assert!(!copy(""));
    }

    #[test]
    fn paste_is_optional() {
        let _ = paste();
    }
}
