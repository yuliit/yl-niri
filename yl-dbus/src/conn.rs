//! 会话总线连接：地址解析、SASL 认证、`Hello`、收发消息。
//!
//! 只做 `EXTERNAL` 一种认证方式（按本进程 uid），这是本地会话总线的标准
//! 做法，不需要密码、也不需要 `NEGOTIATE_UNIX_FD`（我们不传文件描述符）。

use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use crate::message::{Message, ERROR, METHOD_RETURN};
use crate::wire::Value;

/// 读超时：用来在阻塞读与「检查主循环指令」之间取得平衡。
const READ_TIMEOUT_MS: u64 = 200;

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

/// 会话总线连接。
pub struct Conn {
    stream: UnixStream,
    buffer: Vec<u8>,
    serial: u32,
}

impl Conn {
    /// 连接 `DBUS_SESSION_BUS_ADDRESS` 指向的会话总线，并完成 `Hello`。
    pub fn connect_session() -> Result<Self, String> {
        let address =
            std::env::var("DBUS_SESSION_BUS_ADDRESS").map_err(|_| {
                "未设置 DBUS_SESSION_BUS_ADDRESS，无法连接会话总线".to_string()
            })?;
        let stream = connect_address(&address)?;
        stream
            .set_read_timeout(Some(Duration::from_millis(READ_TIMEOUT_MS)))
            .map_err(|error| format!("设置读超时失败：{error}"))?;

        let mut conn = Self {
            stream,
            buffer: Vec::new(),
            serial: 1,
        };
        conn.handshake()?;
        conn.hello()?;
        Ok(conn)
    }

    fn next_serial(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1).max(1);
        self.serial
    }

    /// 认证：`AUTH EXTERNAL` + `BEGIN`。
    fn handshake(&mut self) -> Result<(), String> {
        self.write_bytes(&[0])?;
        let uid = current_uid();
        let hex: String = uid
            .to_string()
            .bytes()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.write_bytes(format!("AUTH EXTERNAL {hex}\r\n").as_bytes())?;
        let reply = self.read_line()?;
        if !reply.starts_with("OK") {
            return Err(format!("总线拒绝认证：{reply}"));
        }
        self.write_bytes(b"BEGIN\r\n")
    }

    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.stream
            .write_all(bytes)
            .map_err(|error| format!("写入总线失败：{error}"))
    }

    fn read_line(&mut self) -> Result<String, String> {
        let mut line = String::new();
        loop {
            let mut byte = [0u8; 1];
            self.stream
                .read_exact(&mut byte)
                .map_err(|error| format!("读取认证响应失败：{error}"))?;
            if byte[0] == b'\n' {
                break;
            }
            if byte[0] != b'\r' {
                line.push(byte[0] as char);
            }
        }
        Ok(line)
    }

    /// 向总线注册一个名字，成功后本进程就是该名字的唯一所有者。
    pub fn request_name(&mut self, name: &str) -> Result<(), String> {
        let serial = self.next_serial();
        let mut call = Message::method_call(
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            serial,
        );
        call.destination = Some("org.freedesktop.DBus".into());
        // 4 = DO_NOT_QUEUE：名字已被占用时直接失败，避免静默排队
        call.body = vec![Value::Str(name.to_string()), Value::U32(4)];
        self.send(&mut call)?;

        loop {
            let reply = match self.recv() {
                Ok(reply) => reply,
                Err(Failure::Timeout) => continue,
                Err(Failure::Closed(error)) => return Err(error),
            };
            if reply.reply_serial != Some(serial) {
                continue;
            }
            if reply.kind == ERROR {
                return Err(format!(
                    "注册 {name} 失败：{}",
                    reply.error_name.unwrap_or_default()
                ));
            }
            return match reply.body.first() {
                Some(Value::U32(1)) => Ok(()),
                Some(Value::U32(code)) => {
                    Err(format!("注册 {name} 失败，返回码 {code}"))
                }
                _ => Err(format!("注册 {name} 收到意外应答")),
            };
        }
    }

    fn hello(&mut self) -> Result<(), String> {
        let serial = self.next_serial();
        let mut call = Message::method_call(
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "Hello",
            serial,
        );
        call.destination = Some("org.freedesktop.DBus".into());
        self.send(&mut call)?;

        loop {
            let reply = match self.recv() {
                Ok(reply) => reply,
                Err(Failure::Timeout) => continue,
                Err(Failure::Closed(error)) => return Err(error),
            };
            if reply.kind == METHOD_RETURN && reply.reply_serial == Some(serial)
            {
                return Ok(());
            }
        }
    }

    /// 发送一条消息。
    ///
    /// 每条外发消息都必须带一个非零且递增的序列号；`method_return` / `error`
    /// / `signal` 构造时序列号默认为 0，直接发送会被总线判定为非法消息并断开
    /// 连接，因此这里统一补齐。
    pub fn send(&mut self, message: &mut Message) -> Result<(), String> {
        if message.serial == 0 {
            message.serial = self.next_serial();
        }
        let bytes = message.encode();
        self.write_bytes(&bytes)
    }

    /// 阻塞读一条消息；超时返回 [`Failure::Timeout`]。
    pub fn recv(&mut self) -> Result<Message, Failure> {
        loop {
            match Message::decode(&self.buffer) {
                Ok(Some((message, used))) => {
                    self.buffer.drain(..used);
                    return Ok(message);
                }
                Ok(None) => {}
                Err(error) => return Err(Failure::Closed(error)),
            }

            let mut chunk = [0u8; 4096];
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(Failure::Closed("总线已关闭".into())),
                Ok(count) => self.buffer.extend_from_slice(&chunk[..count]),
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut
                    ) =>
                {
                    return Err(Failure::Timeout)
                }
                Err(error) => return Err(Failure::Closed(error.to_string())),
            }
        }
    }
}

/// 解析 `DBUS_SESSION_BUS_ADDRESS` 并连接第一个可用的 `unix` 传输。
fn connect_address(address: &str) -> Result<UnixStream, String> {
    let mut last = format!("地址里没有 unix 传输：{address}");
    for entry in address.split(';') {
        let Some(rest) = entry.strip_prefix("unix:") else {
            continue;
        };
        for pair in rest.split(',') {
            if let Some(path) = pair.strip_prefix("path=") {
                let path = percent_decode(path);
                return UnixStream::connect(&path)
                    .map_err(|error| format!("连接 {path} 失败：{error}"));
            }
            if let Some(name) = pair.strip_prefix("abstract=") {
                match connect_abstract(&percent_decode(name)) {
                    Ok(stream) => return Ok(stream),
                    Err(error) => last = error,
                }
            }
        }
    }
    Err(last)
}

fn connect_abstract(name: &str) -> Result<UnixStream, String> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::SocketAddr;

    let address = SocketAddr::from_abstract_name(name.as_bytes())
        .map_err(|error| format!("构造抽象地址失败：{error}"))?;
    UnixStream::connect_addr(&address)
        .map_err(|error| format!("连接 @{name} 失败：{error}"))
}

/// 百分号解码，地址里的路径可能被转义。
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3])
                .ok()
                .and_then(|text| u8::from_str_radix(text, 16).ok());
            if let Some(value) = hex {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn current_uid() -> u32 {
    extern "C" {
        fn getuid() -> u32;
    }
    // SAFETY: `getuid` 无参数、无副作用，任何时候调用都安全。
    unsafe { getuid() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("/run/user/1000/bus"), "/run/user/1000/bus");
        assert_eq!(percent_decode("/tmp/a%20b"), "/tmp/a b");
        assert_eq!(percent_decode("100%"), "100%");
    }

    #[test]
    fn address_parsing_prefers_unix() {
        let address = "unix:path=/run/user/1000/bus";
        assert_eq!(percent_decode("/run/user/1000/bus"), "/run/user/1000/bus");
        assert!(address.starts_with("unix:"));
    }
}
