//! D-Bus 消息：头字段 + 消息体。
//!
//! 头字段是一组 `(字节码, 变体)`，本模块把它们映射成命名字段；消息体的
//! 类型完全由头字段里的签名决定，因此解码时先读签名再逐值解析。

use crate::wire::{split_signature, Reader, Value, Writer};

pub const METHOD_CALL: u8 = 1;
pub const METHOD_RETURN: u8 = 2;
pub const ERROR: u8 = 3;
pub const SIGNAL: u8 = 4;

/// 头字段的字节码。
const FIELD_PATH: u8 = 1;
const FIELD_INTERFACE: u8 = 2;
const FIELD_MEMBER: u8 = 3;
const FIELD_ERROR_NAME: u8 = 4;
const FIELD_REPLY_SERIAL: u8 = 5;
const FIELD_DESTINATION: u8 = 6;
const FIELD_SENDER: u8 = 7;
const FIELD_SIGNATURE: u8 = 8;

/// 一条消息。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub kind: u8,
    pub serial: u32,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub error_name: Option<String>,
    pub reply_serial: Option<u32>,
    pub destination: Option<String>,
    pub sender: Option<String>,
    pub body: Vec<Value>,
}

impl Message {
    pub fn method_call(
        path: &str,
        interface: &str,
        member: &str,
        serial: u32,
    ) -> Self {
        Self {
            kind: METHOD_CALL,
            serial,
            path: Some(path.to_string()),
            interface: Some(interface.to_string()),
            member: Some(member.to_string()),
            ..Self::default()
        }
    }

    pub fn method_return(reply_serial: u32) -> Self {
        Self {
            kind: METHOD_RETURN,
            reply_serial: Some(reply_serial),
            ..Self::default()
        }
    }

    /// 针对一次方法调用的应答：回复序号取调用方的序号，目标地址取它的
    /// `sender`，消息体由调用方给定。
    ///
    /// 服务端每应答一次调用都要拼这三样，通知服务与系统托盘曾各写一份。
    pub fn reply_to(call: &Message, body: Vec<Value>) -> Self {
        let mut message = Self::method_return(call.serial);
        message.destination = call.sender.clone();
        message.body = body;
        message
    }

    pub fn error(error_name: &str, reply_serial: u32) -> Self {
        Self {
            kind: ERROR,
            error_name: Some(error_name.to_string()),
            reply_serial: Some(reply_serial),
            ..Self::default()
        }
    }

    pub fn signal(path: &str, interface: &str, member: &str) -> Self {
        Self {
            kind: SIGNAL,
            path: Some(path.to_string()),
            interface: Some(interface.to_string()),
            member: Some(member.to_string()),
            ..Self::default()
        }
    }

    /// 消息体对应的类型签名。
    pub fn signature(&self) -> String {
        self.body.iter().map(Value::signature).collect()
    }

    /// 编码成线格式字节。
    pub fn encode(&self) -> Vec<u8> {
        let mut writer = Writer::new();
        writer.write_u8(b'l');
        writer.write_u8(self.kind);
        // 标志位只对 METHOD_CALL 有意义（NO_REPLY_EXPECTED 等），
        // 本实现不需要任何标志，统一写 0。
        writer.write_u8(0);
        writer.write_u8(1);

        writer.align(4);
        let body_length_at = writer.len();
        writer.raw_u32(0);

        writer.align(4);
        writer.raw_u32(self.serial);

        writer.align(4);
        let fields_length_at = writer.len();
        writer.raw_u32(0);

        writer.align(8);
        let fields_start = writer.len();
        self.encode_fields(&mut writer);
        let fields_length = (writer.len() - fields_start) as u32;
        writer.patch_u32(fields_length_at, fields_length);

        writer.align(8);
        let body_start = writer.len();
        for value in &self.body {
            writer.write_value(value);
        }
        let body_length = (writer.len() - body_start) as u32;
        writer.patch_u32(body_length_at, body_length);

        writer.into_bytes()
    }

    fn encode_fields(&self, writer: &mut Writer) {
        if let Some(path) = &self.path {
            write_field(writer, FIELD_PATH, &Value::ObjPath(path.clone()));
        }
        if let Some(interface) = &self.interface {
            write_field(
                writer,
                FIELD_INTERFACE,
                &Value::Str(interface.clone()),
            );
        }
        if let Some(member) = &self.member {
            write_field(writer, FIELD_MEMBER, &Value::Str(member.clone()));
        }
        if let Some(name) = &self.error_name {
            write_field(writer, FIELD_ERROR_NAME, &Value::Str(name.clone()));
        }
        if let Some(serial) = self.reply_serial {
            write_field(writer, FIELD_REPLY_SERIAL, &Value::U32(serial));
        }
        if let Some(destination) = &self.destination {
            write_field(
                writer,
                FIELD_DESTINATION,
                &Value::Str(destination.clone()),
            );
        }
        if let Some(sender) = &self.sender {
            write_field(writer, FIELD_SENDER, &Value::Str(sender.clone()));
        }
        let signature = self.signature();
        if !signature.is_empty() {
            write_field(writer, FIELD_SIGNATURE, &Value::Signature(signature));
        }
    }

    /// 尝试从字节流里解析一条消息。
    ///
    /// `Ok(None)` 表示字节还不够，需要继续读。
    pub fn decode(bytes: &[u8]) -> Result<Option<(Message, usize)>, String> {
        if bytes.len() < 16 {
            return Ok(None);
        }
        if bytes[0] != b'l' {
            return Err("仅支持小端字节序的总线消息".into());
        }
        let kind = bytes[1];
        let body_length = read_u32_at(bytes, 4) as usize;
        let serial = read_u32_at(bytes, 8);
        let fields_length = read_u32_at(bytes, 12) as usize;

        let fields_end = 16 + fields_length;
        let body_start = pad8(fields_end);
        let total = body_start + body_length;
        if bytes.len() < total {
            return Ok(None);
        }

        let mut message = Message {
            kind,
            serial,
            ..Message::default()
        };
        let mut signature = String::new();

        let mut reader = Reader::new(&bytes[16..fields_end]);
        while reader.remaining() > 0 {
            reader.align(8);
            if reader.remaining() == 0 {
                break;
            }
            let code = reader.read_u8()?;
            let variant_signature = reader.read_signature()?;
            let value = reader.read_value(&variant_signature)?;
            match code {
                FIELD_PATH => message.path = as_text(&value),
                FIELD_INTERFACE => message.interface = as_text(&value),
                FIELD_MEMBER => message.member = as_text(&value),
                FIELD_ERROR_NAME => message.error_name = as_text(&value),
                FIELD_REPLY_SERIAL => message.reply_serial = as_number(&value),
                FIELD_DESTINATION => message.destination = as_text(&value),
                FIELD_SENDER => message.sender = as_text(&value),
                FIELD_SIGNATURE => {
                    signature = as_text(&value).unwrap_or_default()
                }
                _ => {}
            }
        }

        let mut reader = Reader::new(&bytes[body_start..total]);
        for one in split_signature(&signature)? {
            message.body.push(reader.read_value(&one)?);
        }

        Ok(Some((message, total)))
    }
}

fn write_field(writer: &mut Writer, code: u8, value: &Value) {
    writer.align(8);
    writer.write_u8(code);
    writer.write_signature(&value.signature());
    writer.write_value(value);
}

fn read_u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn pad8(value: usize) -> usize {
    value.div_ceil(8) * 8
}

fn as_text(value: &Value) -> Option<String> {
    match value {
        Value::Str(text) | Value::ObjPath(text) | Value::Signature(text) => {
            Some(text.clone())
        }
        _ => None,
    }
}

fn as_number(value: &Value) -> Option<u32> {
    match value {
        Value::U32(number) => Some(*number),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn method_call_round_trips() {
        let mut call = Message::method_call(
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "Notify",
            7,
        );
        call.destination = Some("org.freedesktop.Notifications".into());
        call.body = vec![
            Value::Str("notify-send".into()),
            Value::U32(0),
            Value::Str("dialog-information".into()),
            Value::Str("标题".into()),
            Value::Str("正文".into()),
            Value::Array {
                elem: "s".into(),
                items: Vec::new(),
            },
            Value::Array {
                elem: "{sv}".into(),
                items: Vec::new(),
            },
            Value::I32(-1),
        ];

        let bytes = call.encode();
        let (decoded, used) = Message::decode(&bytes).unwrap().unwrap();
        assert_eq!(used, bytes.len());
        assert_eq!(decoded.kind, METHOD_CALL);
        assert_eq!(decoded.serial, 7);
        assert_eq!(decoded.member.as_deref(), Some("Notify"));
        assert_eq!(decoded.signature(), "susssasa{sv}i");
        assert_eq!(decoded.body, call.body);
    }

    #[test]
    fn non_call_messages_have_zero_flags() {
        // NO_REPLY_EXPECTED 只对 METHOD_CALL 有意义；信号、应答与错误都必须为 0，
        // 否则总线可能判定消息非法并断开连接。
        let mut closed = Message::signal(
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "NotificationClosed",
        );
        closed.serial = 3;
        closed.body = vec![Value::U32(1), Value::U32(2)];
        let bytes = closed.encode();
        assert_eq!(bytes[2], 0, "信号不应带任何标志位");
        let (decoded, _) = Message::decode(&bytes).unwrap().unwrap();
        assert_eq!(decoded.signature(), "uu");
        assert_eq!(decoded.body.len(), 2);

        let ret = Message::method_return(9).encode();
        assert_eq!(ret[2], 0, "方法应答不应带任何标志位");
    }

    #[test]
    fn incomplete_input_is_not_an_error() {
        let call = Message::method_call("/a", "b.c", "d", 1);
        let bytes = call.encode();
        let half = &bytes[..bytes.len() / 2];
        assert!(Message::decode(half).unwrap().is_none());
    }

    #[test]
    fn empty_body_has_empty_signature() {
        let call = Message::method_call("/a", "b.c", "d", 1);
        let bytes = call.encode();
        let (decoded, _) = Message::decode(&bytes).unwrap().unwrap();
        assert!(decoded.signature().is_empty());
        assert!(decoded.body.is_empty());
    }

    #[test]
    fn error_message_keeps_name() {
        let mut failure =
            Message::error("org.freedesktop.DBus.Error.UnknownMethod", 9);
        failure.destination = Some(":1.5".into());
        let bytes = failure.encode();
        let (decoded, _) = Message::decode(&bytes).unwrap().unwrap();
        assert_eq!(decoded.kind, ERROR);
        assert_eq!(
            decoded.error_name.as_deref(),
            Some("org.freedesktop.DBus.Error.UnknownMethod")
        );
        assert_eq!(decoded.reply_serial, Some(9));
    }
}
