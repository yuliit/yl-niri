//! 零依赖 D-Bus：线格式编解码 + 会话总线连接。
//!
//! 只实现通知服务需要的部分，但对「完整类型签名」是通用的：任何用
//! `y b n q i u x t d s o g a v () {}` 描述的值都能编码与解码，
//! 因此 `a{sv}` 这类嵌套提示表也能原样读取。
//!
//! 分层：
//! - [`wire`]：对齐、写入器、读取器与 [`wire::Value`]
//! - [`message`]：消息头字段、消息体、整条消息的编解码
//! - [`conn`]：地址解析、SASL 认证、`Hello`、收发
//!
//! 会话总线走 Unix Socket，因此 [`conn`] 在非 Unix 平台只有桩实现：
//! 能编译、能跑单测，实际连接一律返回错误。

pub mod message;
pub mod wire;

#[cfg(unix)]
#[path = "conn.rs"]
pub mod conn;

#[cfg(not(unix))]
#[path = "conn_stub.rs"]
pub mod conn;
