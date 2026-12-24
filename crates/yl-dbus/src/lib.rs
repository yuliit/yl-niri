//! 零依赖 D-Bus：线格式编解码 + 会话总线连接。
//!
//! 只实现通知服务需要的部分，但对完整类型签名是通用的：`a{sv}`、变体、数组与结构体
//! 都能编解码。

pub mod conn;
pub mod message;
pub mod wire;
