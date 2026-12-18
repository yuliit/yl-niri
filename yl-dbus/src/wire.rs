//! D-Bus 线格式。
//!
//! 规则只有三条：每个值按自身类型对齐；数组先写「元素字节数」再对齐元素；
//! 结构体（含字典项）按 8 字节对齐。把这些规则收敛到 [`Writer`] 与
//! [`Reader`]，上层就只需要关心签名。

/// 一个 D-Bus 值。签名由值本身推出，因此编码时不必再传签名。
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    U8(u8),
    Bool(bool),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F64(f64),
    Str(String),
    ObjPath(String),
    Signature(String),
    /// 数组：`elem` 是元素的完整类型签名，空数组也靠它确定类型。
    Array {
        elem: String,
        items: Vec<Value>,
    },
    Struct(Vec<Value>),
    Variant {
        sig: String,
        value: Box<Value>,
    },
}

impl Value {
    /// 该值的类型签名。
    pub fn signature(&self) -> String {
        match self {
            Value::U8(_) => "y".into(),
            Value::Bool(_) => "b".into(),
            Value::I16(_) => "n".into(),
            Value::U16(_) => "q".into(),
            Value::I32(_) => "i".into(),
            Value::U32(_) => "u".into(),
            Value::I64(_) => "x".into(),
            Value::U64(_) => "t".into(),
            Value::F64(_) => "d".into(),
            Value::Str(_) => "s".into(),
            Value::ObjPath(_) => "o".into(),
            Value::Signature(_) => "g".into(),
            Value::Array { elem, .. } => format!("a{elem}"),
            Value::Struct(fields) => {
                let inner: String =
                    fields.iter().map(|field| field.signature()).collect();
                format!("({inner})")
            }
            Value::Variant { .. } => "v".into(),
        }
    }
}

/// 单个值的对齐要求，取签名首字符。
pub fn align_of(signature: &str) -> usize {
    match signature.as_bytes().first() {
        Some(b'y') | Some(b'g') | Some(b'v') => 1,
        Some(b'n') | Some(b'q') => 2,
        Some(b'i') | Some(b'u') | Some(b's') | Some(b'o') | Some(b'a')
        | Some(b'h') | Some(b'b') => 4,
        Some(b'x') | Some(b't') | Some(b'd') | Some(b'(') | Some(b'{') => 8,
        _ => 1,
    }
}

/// 从签名里切出第一个完整类型。
///
/// `a{sv}`、`(ii)`、`as` 都要整体取出，不能只看首字符。
pub fn first_type(signature: &str) -> Result<String, String> {
    let mut depth = 0i32;
    let mut out = String::new();
    for ch in signature.chars() {
        out.push(ch);
        match ch {
            // 数组前缀后必须跟元素类型，继续扫描
            'a' => continue,
            '(' | '{' => depth += 1,
            ')' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(out);
                }
            }
            _ => {
                if depth == 0 {
                    return Ok(out);
                }
            }
        }
    }
    match depth {
        0 if !out.is_empty() => Ok(out),
        _ => Err(format!("签名不完整：{signature}")),
    }
}

/// 把签名拆成若干个顶层完整类型。
pub fn split_signature(signature: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut rest = signature;
    while !rest.is_empty() {
        let one = first_type(rest)?;
        rest = &rest[one.len()..];
        out.push(one);
    }
    Ok(out)
}

/// 按需补零到 `n` 字节边界。
fn pad_to(len: usize, n: usize) -> usize {
    match n {
        0 | 1 => len,
        _ => len.div_ceil(n) * n,
    }
}

/// 字节缓冲写入器。
#[derive(Default)]
pub struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// 补零到 `n` 字节边界。
    pub fn align(&mut self, n: usize) {
        let target = pad_to(self.bytes.len(), n);
        self.bytes.resize(target, 0);
    }

    fn raw(&mut self, data: &[u8]) {
        self.bytes.extend_from_slice(data);
    }

    /// 不补对齐的 32 位写入，供长度占位用。
    pub fn raw_u32(&mut self, value: u32) {
        self.raw(&value.to_le_bytes());
    }

    /// 回填占位处写入的长度。
    pub fn patch_u32(&mut self, at: usize, value: u32) {
        self.bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    pub fn write_u8(&mut self, value: u8) {
        self.align(1);
        self.bytes.push(value);
    }

    pub fn write_u32(&mut self, value: u32) {
        self.align(4);
        self.raw_u32(value);
    }

    pub fn write_i32(&mut self, value: i32) {
        self.write_u32(value as u32);
    }

    pub fn write_u64(&mut self, value: u64) {
        self.align(8);
        self.raw(&value.to_le_bytes());
    }

    pub fn write_i64(&mut self, value: i64) {
        self.write_u64(value as u64);
    }

    pub fn write_f64(&mut self, value: f64) {
        self.align(8);
        self.raw(&value.to_bits().to_le_bytes());
    }

    /// 字符串：4 字节长度 + UTF-8 内容 + 1 字节 NUL。
    pub fn write_str(&mut self, text: &str) {
        self.write_u32(text.len() as u32);
        self.raw(text.as_bytes());
        self.bytes.push(0);
    }

    /// 签名：1 字节长度 + 内容 + NUL，不对齐。
    pub fn write_signature(&mut self, signature: &str) {
        self.align(1);
        self.bytes.push(signature.len() as u8);
        self.raw(signature.as_bytes());
        self.bytes.push(0);
    }

    /// 写入任意值，类型由值本身携带。
    pub fn write_value(&mut self, value: &Value) {
        match value {
            Value::U8(number) => {
                self.align(1);
                self.bytes.push(*number);
            }
            Value::Bool(flag) => self.write_u32(u32::from(*flag)),
            Value::I16(number) => {
                self.align(2);
                self.raw(&number.to_le_bytes());
            }
            Value::U16(number) => {
                self.align(2);
                self.raw(&number.to_le_bytes());
            }
            Value::I32(number) => self.write_i32(*number),
            Value::U32(number) => self.write_u32(*number),
            Value::I64(number) => self.write_i64(*number),
            Value::U64(number) => self.write_u64(*number),
            Value::F64(number) => self.write_f64(*number),
            Value::Str(text) | Value::ObjPath(text) => self.write_str(text),
            Value::Signature(signature) => self.write_signature(signature),
            Value::Array { elem, items } => {
                self.align(4);
                let length_at = self.len();
                self.raw_u32(0);
                self.align(align_of(elem));
                let start = self.len();
                for item in items {
                    self.write_value(item);
                }
                let length = (self.len() - start) as u32;
                self.patch_u32(length_at, length);
            }
            Value::Struct(fields) => {
                self.align(8);
                for field in fields {
                    self.write_value(field);
                }
            }
            Value::Variant { sig, value } => {
                self.write_signature(sig);
                self.write_value(value);
            }
        }
    }
}

/// 从字节切片里按签名读取值。
pub struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    pub fn align(&mut self, n: usize) {
        self.pos = pad_to(self.pos, n);
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        if self.pos + count > self.bytes.len() {
            return Err("数据不完整".into());
        }
        let slice = &self.bytes[self.pos..self.pos + count];
        self.pos += count;
        Ok(slice)
    }

    pub fn read_u8(&mut self) -> Result<u8, String> {
        self.align(1);
        Ok(self.take(1)?[0])
    }

    pub fn read_u16(&mut self) -> Result<u16, String> {
        self.align(2);
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    pub fn read_i16(&mut self) -> Result<i16, String> {
        Ok(self.read_u16()? as i16)
    }

    pub fn read_u32(&mut self) -> Result<u32, String> {
        self.align(4);
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    pub fn read_i32(&mut self) -> Result<i32, String> {
        Ok(self.read_u32()? as i32)
    }

    pub fn read_u64(&mut self) -> Result<u64, String> {
        self.align(8);
        let bytes = self.take(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(bytes);
        Ok(u64::from_le_bytes(array))
    }

    pub fn read_i64(&mut self) -> Result<i64, String> {
        Ok(self.read_u64()? as i64)
    }

    pub fn read_f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_bits(self.read_u64()?))
    }

    pub fn read_str(&mut self) -> Result<String, String> {
        let length = self.read_u32()? as usize;
        let bytes = self.take(length)?;
        let text = String::from_utf8(bytes.to_vec())
            .map_err(|_| "字符串不是合法 UTF-8".to_string())?;
        self.take(1)?;
        Ok(text)
    }

    pub fn read_signature(&mut self) -> Result<String, String> {
        let length = self.read_u8()? as usize;
        let bytes = self.take(length)?;
        let text = String::from_utf8(bytes.to_vec())
            .map_err(|_| "签名不是合法 UTF-8".to_string())?;
        self.take(1)?;
        Ok(text)
    }

    /// 按签名读取一个值。
    pub fn read_value(&mut self, signature: &str) -> Result<Value, String> {
        let first = signature
            .as_bytes()
            .first()
            .copied()
            .ok_or_else(|| "签名为空".to_string())?;
        Ok(match first {
            b'y' => Value::U8(self.read_u8()?),
            b'b' => Value::Bool(self.read_u32()? != 0),
            b'n' => Value::I16(self.read_i16()?),
            b'q' => Value::U16(self.read_u16()?),
            b'i' => Value::I32(self.read_i32()?),
            b'u' => Value::U32(self.read_u32()?),
            b'x' => Value::I64(self.read_i64()?),
            b't' => Value::U64(self.read_u64()?),
            b'd' => Value::F64(self.read_f64()?),
            b's' => Value::Str(self.read_str()?),
            b'o' => Value::ObjPath(self.read_str()?),
            b'g' => Value::Signature(self.read_signature()?),
            b'v' => {
                let inner = self.read_signature()?;
                let value = self.read_value(&inner)?;
                Value::Variant {
                    sig: inner,
                    value: Box::new(value),
                }
            }
            b'a' => {
                let elem = first_type(&signature[1..])?;
                let length = self.read_u32()? as usize;
                self.align(align_of(&elem));
                let end = self.pos + length;
                if end > self.bytes.len() {
                    return Err("数组长度越界".into());
                }
                let mut items = Vec::new();
                while self.pos < end {
                    items.push(self.read_value(&elem)?);
                }
                if self.pos != end {
                    return Err("数组元素对齐错位".into());
                }
                Value::Array { elem, items }
            }
            b'(' | b'{' => {
                self.align(8);
                let inner = &signature[1..signature.len() - 1];
                let mut fields = Vec::new();
                for one in split_signature(inner)? {
                    fields.push(self.read_value(&one)?);
                }
                Value::Struct(fields)
            }
            _ => return Err(format!("不支持的签名：{signature}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(value: Value) -> Value {
        let mut writer = Writer::new();
        writer.write_value(&value);
        let bytes = writer.into_bytes();
        let mut reader = Reader::new(&bytes);
        reader.read_value(&value.signature()).expect("应能读回")
    }

    #[test]
    fn scalars_round_trip() {
        assert_eq!(round_trip(Value::U32(7)), Value::U32(7));
        assert_eq!(round_trip(Value::I32(-3)), Value::I32(-3));
        assert_eq!(round_trip(Value::U64(9)), Value::U64(9));
        assert_eq!(round_trip(Value::Bool(true)), Value::Bool(true));
        assert_eq!(round_trip(Value::U8(2)), Value::U8(2));
        assert_eq!(round_trip(Value::F64(0.5)), Value::F64(0.5));
    }

    #[test]
    fn strings_carry_trailing_nul() {
        let mut writer = Writer::new();
        writer.write_str("abc");
        assert_eq!(writer.len(), 4 + 3 + 1);
        assert_eq!(writer.as_bytes()[7], 0);
        let bytes = writer.into_bytes();
        let mut reader = Reader::new(&bytes);
        assert_eq!(reader.read_str().unwrap(), "abc");
    }

    #[test]
    fn array_of_strings_round_trip() {
        let value = Value::Array {
            elem: "s".into(),
            items: vec![
                Value::Str("body".into()),
                Value::Str("actions".into()),
            ],
        };
        assert_eq!(round_trip(value.clone()), value);
    }

    #[test]
    fn empty_array_keeps_element_type() {
        let value = Value::Array {
            elem: "s".into(),
            items: Vec::new(),
        };
        assert_eq!(round_trip(value.clone()), value);
        assert_eq!(value.signature(), "as");
    }

    #[test]
    fn nested_dict_round_trips() {
        let value = Value::Array {
            elem: "{sv}".into(),
            items: vec![Value::Struct(vec![
                Value::Str("urgency".into()),
                Value::Variant {
                    sig: "y".into(),
                    value: Box::new(Value::U8(2)),
                },
            ])],
        };
        assert_eq!(round_trip(value.clone()), value);
        assert_eq!(value.signature(), "a{sv}");
    }

    #[test]
    fn struct_round_trips() {
        let value = Value::Struct(vec![
            Value::Str("a".into()),
            Value::U32(1),
            Value::Str("b".into()),
        ]);
        assert_eq!(round_trip(value.clone()), value);
    }

    #[test]
    fn first_type_splits_composites() {
        assert_eq!(first_type("a{sv}i").unwrap(), "a{sv}");
        assert_eq!(first_type("(ii)s").unwrap(), "(ii)");
        assert_eq!(first_type("as").unwrap(), "as");
        assert!(first_type("(").is_err());
    }

    #[test]
    fn split_signature_handles_mixed() {
        let parts = split_signature("susssasa{sv}i").unwrap();
        assert_eq!(parts, vec!["s", "u", "s", "s", "s", "as", "a{sv}", "i"]);
    }

    #[test]
    fn alignment_matches_spec() {
        assert_eq!(align_of("y"), 1);
        assert_eq!(align_of("b"), 4);
        assert_eq!(align_of("u"), 4);
        assert_eq!(align_of("t"), 8);
        assert_eq!(align_of("a{sv}"), 4);
        assert_eq!(align_of("(ii)"), 8);
        assert_eq!(align_of("v"), 1);
    }
}
