//! `yl-lock` 的纯逻辑与绘制层。
//!
//! 密码缓冲、时钟文本、锁屏画面都在这里，因此可以在任意平台跑单测；
//! 真正连 Wayland 与 PAM 的是二进制侧，两边共用这一层算出来的东西。

pub mod clock;
pub mod flip;
pub mod paint;
pub mod prompt;

#[cfg(unix)]
pub mod pam;
