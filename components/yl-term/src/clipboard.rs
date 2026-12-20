//! 系统剪贴板：优先用 `wl-copy` / `wl-paste`。
//!
//! 零第三方依赖的约定不允许引入 Wayland 数据设备协议的 Rust 实现，
//! 而 `wl-clipboard` 在 niri 环境下几乎是必备工具，因此这里用「有就用、
//! 没有就安静降级」的方式调用外部命令：拿不到剪贴板时终端仍然可用，
//! 只是复制/粘贴不生效，不会因为缺工具而崩掉整个窗口。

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
        // 测试环境可能没有 wl-clipboard，这里只要求不 panic
        let _ = paste();
    }
}
