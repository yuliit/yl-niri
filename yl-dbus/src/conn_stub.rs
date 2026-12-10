//! 非 Unix 平台的会话总线桩实现。
//!
//! D-Bus 会话总线在 Linux 上走 Unix Socket，Windows / macOS 开发机上没有等价
//! 传输。这里保留完整的方法签名，让上层代码不必到处 `cfg`：连接一律失败，
//! 组件照常运行，只是拿不到通知等总线能力。

use crate::message::Message;

/// 读消息失败的原因。
#[derive(Debug)]
pub enum Failure {
    /// 这段时间没有新消息，可以继续做别的事。
    Timeout,
    /// 连接真的断了。
    Closed(String),
}

impl Failure {
    pub fn is_timeout(&self) -> bool {
        matches!(self, Failure::Timeout)
    }
}

/// 会话总线连接（桩）。
pub struct Conn {
    _marker: (),
}

impl Conn {
    /// 非 Unix 平台无法连接会话总线。
    pub fn connect_session() -> Result<Self, String> {
        Err("当前平台不支持 D-Bus 会话总线（需要 Unix Socket）".into())
    }

    pub fn request_name(&mut self, _name: &str) -> Result<(), String> {
        Err("当前平台不支持 D-Bus 会话总线".into())
    }

    pub fn send(&mut self, _message: &Message) -> Result<(), String> {
        Err("当前平台不支持 D-Bus 会话总线".into())
    }

    pub fn recv(&mut self) -> Result<Message, Failure> {
        Err(Failure::Closed(
            "当前平台不支持 D-Bus 会话总线".into(),
        ))
    }
}