//! 极简 zlib / DEFLATE 解压：只服务 [`crate::png`] 的 IDAT。
//!
//! 为什么自己写：PNG 的像素数据一定是 zlib 流，而项目约定不引第三方 crate。
//! 为了解一张壁纸引一个 `flate2`，会连带拉进压缩端、gzip 外壳与一整套安全面，
//! 而这里只需要「按 RFC 1951 把字节解出来」这一件事。
//!
//! 只实现解压需要的部分：存储块、固定 Huffman、动态 Huffman 三种块类型，
//! 加上 zlib 外壳的头部校验与 Adler-32 校验。压缩、gzip、预置字典明确不做。
//!
//! 输出上限由调用方给出（PNG 已知自己需要多少字节），超出即判定为损坏，
//! 这样即使输入是精心构造的压缩炸弹，也不会把内存吃穿。

/// 解压失败的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// 不是 zlib 流：CM 不是 8、CINFO 越界或 FCHECK 不对。
    NotZlib,
    /// 数据不够：头部、块头、Huffman 表或数据在流中途结束。
    Truncated,
    /// 结构非法：块类型 3、码表过度订阅、LEN/NLEN 不互补、回溯距离越界、
    /// 输出超过上限、Adler-32 不符。
    Corrupt,
    /// 使用了预置字典（FDICT），本解码器不支持。
    Unsupported,
}

/// 长度码 257..=285 的基准值与额外位数。
const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59,
    67, 83, 99, 115, 131, 163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5,
    5, 5, 5, 0,
];

/// 距离码 0..=29 的基准值与额外位数。
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513,
    769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10,
    11, 11, 12, 12, 13, 13,
];

/// 动态块里「码长码」的 19 个符号顺序，规范固定成这个排列。
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// 按位读取，DEFLATE 的所有字段都是低位在前。
struct Reader<'a> {
    data: &'a [u8],
    bit: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], start: usize) -> Self {
        Self {
            data,
            bit: start * 8,
        }
    }

    /// 读 `count` 位，低位在前。
    fn take(&mut self, count: u8) -> Result<u32, Error> {
        let mut value = 0u32;
        for index in 0..count {
            let byte = self.bit / 8;
            if byte >= self.data.len() {
                return Err(Error::Truncated);
            }
            let bit = (self.data[byte] >> (self.bit % 8)) & 1;
            value |= (bit as u32) << index;
            self.bit += 1;
        }
        Ok(value)
    }

    /// 对齐到下一个字节边界，存储块的 LEN/NLEN 与 zlib 尾部校验需要。
    fn align(&mut self) {
        self.bit = self.bit.div_ceil(8) * 8;
    }
}

/// 规范 Huffman 表。
///
/// 只存「每个码长有多少个符号」和「按码字顺序排好的符号表」，解码时逐位
/// 走一遍码长层级即可，不需要构建查找表——壁纸只解一次，省内存比省时间划算。
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    /// 从码长数组建表。
    ///
    /// `allow_incomplete` 只给距离码用：规范允许距离码表为空，或只有一个
    /// 长度为 1 的码；其它表必须满足 Kraft 等式，否则一定是数据损坏。
    fn new(lengths: &[u8], allow_incomplete: bool) -> Result<Self, Error> {
        let mut counts = [0u16; 16];
        for &length in lengths {
            if length > 15 {
                return Err(Error::Corrupt);
            }
            counts[length as usize] += 1;
        }

        // Kraft 检查：从长度 1 开始，每层容量翻倍再减去该层已用的码字。
        let mut left = 1i32;
        for &count in counts.iter().skip(1) {
            left = left * 2 - count as i32;
            if left < 0 {
                return Err(Error::Corrupt);
            }
        }
        let used: u16 = counts[1..].iter().sum();
        if left > 0 && (!allow_incomplete || used > 1) {
            return Err(Error::Corrupt);
        }

        let mut offsets = [0u16; 16];
        for length in 1..15 {
            offsets[length + 1] = offsets[length] + counts[length];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                symbols[offsets[length as usize] as usize] = symbol as u16;
                offsets[length as usize] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    /// 解一个符号：从短码到长码逐层比较码字区间。
    fn decode(&self, reader: &mut Reader<'_>) -> Result<u16, Error> {
        let mut code = 0u32;
        let mut first = 0u32;
        let mut index = 0usize;
        for length in 1..=15 {
            code |= reader.take(1)?;
            let count = self.counts[length] as u32;
            if code >= first && code - first < count {
                return Ok(self.symbols[index + (code - first) as usize]);
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(Error::Corrupt)
    }
}

/// 固定 Huffman 表：字面量/长度码 288 个，距离码 32 个，码长由规范写死。
fn fixed() -> Result<(Huffman, Huffman), Error> {
    let mut lengths = [0u8; 288];
    for (symbol, length) in lengths.iter_mut().enumerate() {
        *length = match symbol {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    Ok((
        Huffman::new(&lengths, false)?,
        Huffman::new(&[5u8; 32], true)?,
    ))
}

/// 解一个动态块的两张码表：先读码长码，再用码长码展开真正的字面量/距离码长。
fn dynamic(reader: &mut Reader<'_>) -> Result<(Huffman, Huffman), Error> {
    let lit_count = reader.take(5)? as usize + 257;
    let dist_count = reader.take(5)? as usize + 1;
    let code_count = reader.take(4)? as usize + 4;
    if lit_count > 286 || dist_count > 30 {
        return Err(Error::Corrupt);
    }

    let mut code_lengths = [0u8; 19];
    for index in 0..code_count {
        code_lengths[CODE_LENGTH_ORDER[index]] = reader.take(3)? as u8;
    }
    let code_huffman = Huffman::new(&code_lengths, false)?;

    let total = lit_count + dist_count;
    let mut lengths = vec![0u8; total];
    let mut index = 0;
    while index < total {
        match code_huffman.decode(reader)? {
            symbol @ 0..=15 => {
                lengths[index] = symbol as u8;
                index += 1;
            }
            16 => {
                if index == 0 {
                    return Err(Error::Corrupt);
                }
                let repeat = 3 + reader.take(2)? as usize;
                if index + repeat > total {
                    return Err(Error::Corrupt);
                }
                let previous = lengths[index - 1];
                for _ in 0..repeat {
                    lengths[index] = previous;
                    index += 1;
                }
            }
            17 => {
                let repeat = 3 + reader.take(3)? as usize;
                if index + repeat > total {
                    return Err(Error::Corrupt);
                }
                index += repeat;
            }
            18 => {
                let repeat = 11 + reader.take(7)? as usize;
                if index + repeat > total {
                    return Err(Error::Corrupt);
                }
                index += repeat;
            }
            _ => return Err(Error::Corrupt),
        }
    }

    Ok((
        Huffman::new(&lengths[..lit_count], false)?,
        Huffman::new(&lengths[lit_count..], true)?,
    ))
}

/// 存储块：对齐后依次是 LEN、NLEN 与原始字节，两者必须互补。
fn stored(
    reader: &mut Reader<'_>,
    out: &mut Vec<u8>,
    limit: usize,
) -> Result<(), Error> {
    reader.align();
    let length = reader.take(16)? as usize;
    let complement = reader.take(16)? as usize;
    if length != (!complement & 0xFFFF) {
        return Err(Error::Corrupt);
    }
    if out.len() + length > limit {
        return Err(Error::Corrupt);
    }
    for _ in 0..length {
        out.push(reader.take(8)? as u8);
    }
    Ok(())
}

/// 解一个 Huffman 编码块：字面量直接输出，长度码则回溯复制。
fn codes(
    reader: &mut Reader<'_>,
    out: &mut Vec<u8>,
    limit: usize,
    literals: &Huffman,
    distances: &Huffman,
) -> Result<(), Error> {
    loop {
        match literals.decode(reader)? {
            symbol @ 0..=255 => {
                if out.len() >= limit {
                    return Err(Error::Corrupt);
                }
                out.push(symbol as u8);
            }
            256 => return Ok(()),
            symbol @ 257..=285 => {
                let index = (symbol - 257) as usize;
                let length = LENGTH_BASE[index] as usize
                    + reader.take(LENGTH_EXTRA[index])? as usize;
                let code = distances.decode(reader)? as usize;
                if code >= DIST_BASE.len() {
                    return Err(Error::Corrupt);
                }
                let distance = DIST_BASE[code] as usize
                    + reader.take(DIST_EXTRA[code])? as usize;
                if distance == 0 || distance > out.len() {
                    return Err(Error::Corrupt);
                }
                if out.len() + length > limit {
                    return Err(Error::Corrupt);
                }
                let start = out.len() - distance;
                for offset in 0..length {
                    let byte = out[start + offset];
                    out.push(byte);
                }
            }
            _ => return Err(Error::Corrupt),
        }
    }
}

/// 解压一段 zlib 流，输出不超过 `limit` 字节。
pub fn zlib(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    if data.len() < 2 {
        return Err(Error::Truncated);
    }
    let cmf = data[0];
    let flg = data[1];
    if cmf & 0x0F != 8 || (cmf >> 4) > 7 {
        return Err(Error::NotZlib);
    }
    if ((cmf as u16) << 8 | flg as u16) % 31 != 0 {
        return Err(Error::NotZlib);
    }
    if flg & 0x20 != 0 {
        return Err(Error::Unsupported);
    }

    let mut reader = Reader::new(data, 2);
    let mut out = Vec::new();
    loop {
        let last = reader.take(1)? != 0;
        match reader.take(2)? {
            0 => stored(&mut reader, &mut out, limit)?,
            1 => {
                let (literals, distances) = fixed()?;
                codes(&mut reader, &mut out, limit, &literals, &distances)?;
            }
            2 => {
                let (literals, distances) = dynamic(&mut reader)?;
                codes(&mut reader, &mut out, limit, &literals, &distances)?;
            }
            _ => return Err(Error::Corrupt),
        }
        if last {
            break;
        }
    }

    reader.align();
    let tail = reader.bit / 8;
    if tail + 4 > data.len() {
        return Err(Error::Truncated);
    }
    let expected = u32::from_be_bytes([
        data[tail],
        data[tail + 1],
        data[tail + 2],
        data[tail + 3],
    ]);
    if adler32(&out) != expected {
        return Err(Error::Corrupt);
    }
    Ok(out)
}

/// zlib 的 Adler-32 校验。
/// zlib 的 Adler-32 校验和。
///
/// DEFLATE 流的尾校验与 PNG 的 `IDAT` 摘要用的是同一个算法，两处曾各写一份；
/// 这里只保留一份，PNG 编码器直接复用。
pub(crate) fn adler32(data: &[u8]) -> u32 {
    let mut low = 1u32;
    let mut high = 0u32;
    for &byte in data {
        low = (low + byte as u32) % 65521;
        high = (high + low) % 65521;
    }
    (high << 16) | low
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用的位写入器：DEFLATE 字段低位在前，Huffman 码字高位在前。
    struct BitWriter {
        bytes: Vec<u8>,
        bit: usize,
    }

    impl BitWriter {
        fn new() -> Self {
            Self {
                bytes: Vec::new(),
                bit: 0,
            }
        }

        fn put(&mut self, value: u32) {
            if self.bit % 8 == 0 {
                self.bytes.push(0);
            }
            if value & 1 != 0 {
                let index = self.bytes.len() - 1;
                self.bytes[index] |= 1 << (self.bit % 8);
            }
            self.bit += 1;
        }

        fn value(&mut self, value: u32, count: u8) {
            for index in 0..count {
                self.put((value >> index) & 1);
            }
        }

        fn code(&mut self, code: u32, count: u8) {
            for index in (0..count).rev() {
                self.put((code >> index) & 1);
            }
        }
    }

    /// 给裸 DEFLATE 数据套上 zlib 外壳（头部 0x78 0x01 + Adler-32 尾部）。
    fn wrap(deflate: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x78, 0x01];
        out.extend_from_slice(deflate);
        out.extend_from_slice(&adler32(data).to_be_bytes());
        out
    }

    /// 用存储块拼一个合法的 zlib 流，避免测试依赖压缩实现。
    fn stored(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x78, 0x01];
        if data.is_empty() {
            out.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
        } else {
            let mut offset = 0;
            while offset < data.len() {
                let end = (offset + 65535).min(data.len());
                out.push(if end == data.len() { 0x01 } else { 0x00 });
                let length = (end - offset) as u16;
                out.extend_from_slice(&length.to_le_bytes());
                out.extend_from_slice(&(!length).to_le_bytes());
                out.extend_from_slice(&data[offset..end]);
                offset = end;
            }
        }
        out.extend_from_slice(&adler32(data).to_be_bytes());
        out
    }

    /// 固定 Huffman 表下某个符号的码字，与规范写死的一致。
    fn fixed_symbol(writer: &mut BitWriter, symbol: u32) {
        match symbol {
            0..=143 => writer.code(0x30 + symbol, 8),
            144..=255 => writer.code(0x190 + symbol - 144, 9),
            256..=279 => writer.code(symbol - 256, 7),
            _ => writer.code(0xC0 + symbol - 280, 8),
        }
    }

    #[test]
    fn stored_blocks_round_trip() {
        let data = b"stored block payload";
        assert_eq!(zlib(&stored(data), 1024).unwrap(), data);
        assert_eq!(zlib(&stored(b""), 0).unwrap(), b"");
    }

    #[test]
    fn fixed_huffman_literals_and_match() {
        let mut writer = BitWriter::new();
        writer.put(1);
        writer.value(1, 2);
        for symbol in [b'a' as u32, b'b' as u32, b'c' as u32] {
            fixed_symbol(&mut writer, symbol);
        }
        fixed_symbol(&mut writer, 257);
        writer.code(2, 5);
        fixed_symbol(&mut writer, 256);

        let stream = wrap(&writer.bytes, b"abcabc");
        assert_eq!(zlib(&stream, 1024).unwrap(), b"abcabc");
    }

    #[test]
    fn dynamic_huffman_block() {
        let mut writer = BitWriter::new();
        writer.put(1);
        writer.value(2, 2);
        writer.value(0, 5);
        writer.value(0, 5);
        writer.value(14, 4);

        // 码长码：18→1 位、0→2 位、1→3 位、2→3 位。
        for length in [0, 0, 1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 3] {
            writer.value(length, 3);
        }

        let zeros = |writer: &mut BitWriter, extra: u32| {
            writer.code(0, 1);
            writer.value(extra, 7);
        };
        zeros(&mut writer, 54);
        writer.code(6, 3);
        writer.code(7, 3);
        zeros(&mut writer, 127);
        zeros(&mut writer, 40);
        writer.code(7, 3);
        writer.code(2, 2);

        writer.code(0, 1);
        writer.code(2, 2);
        writer.code(0, 1);
        writer.code(3, 2);

        let stream = wrap(&writer.bytes, b"ABA");
        assert_eq!(zlib(&stream, 1024).unwrap(), b"ABA");
    }

    #[test]
    fn rejects_output_past_limit() {
        let data = b"0123456789";
        assert_eq!(zlib(&stored(data), 9), Err(Error::Corrupt));
        assert_eq!(zlib(&stored(data), 10), Ok(data.to_vec()));
    }

    #[test]
    fn rejects_non_zlib_header() {
        assert_eq!(zlib(&[], 0), Err(Error::Truncated));
        assert_eq!(zlib(&[0x00, 0x00], 0), Err(Error::NotZlib));
        assert_eq!(zlib(&[0x78, 0x20], 0), Err(Error::Unsupported));
    }

    #[test]
    fn rejects_bad_adler_and_truncation() {
        let mut stream = stored(b"checksum");
        let length = stream.len();
        stream[length - 1] ^= 0xFF;
        assert_eq!(zlib(&stream, 1024), Err(Error::Corrupt));

        let stream = stored(b"checksum");
        assert_eq!(
            zlib(&stream[..stream.len() - 2], 1024),
            Err(Error::Truncated)
        );
    }

    #[test]
    fn rejects_bad_block_type() {
        let mut writer = BitWriter::new();
        writer.put(1);
        writer.value(3, 2);
        let stream = wrap(&writer.bytes, b"");
        assert_eq!(zlib(&stream, 1024), Err(Error::Corrupt));
    }
}
