//! 极简 PNG 解码器：只做壁纸需要的那件事——把 PNG 解成 RGBA8。
//!
//! 为什么自己写：项目约定不引第三方 crate，而壁纸只有一条需求——拿到一张
//! 可以直接塞进 `wl_shm` 的位图。为了这一条需求引一个 `image` 依赖，会连带
//! 拉进 jpeg/webp/tiff/gif 的整套解码器与它们的安全面，得不偿失。
//!
//! 支持范围刻意收窄，遇到范围外的输入一律返回 [`Error::Unsupported`]，绝不
//! 猜着解：非隔行扫描、压缩方法 0、滤波方法 0、灰度/RGB/调色板/灰度加 Alpha/
//! RGBA 五种色彩类型、1/2/4/8/16 位深。
//!
//! 明确不做：Adam7 隔行扫描（壁纸不需要渐进显示）、`gAMA` / `iCCP` 色彩管理、
//! `tRNS` 对灰度与 RGB 的透明色（只处理调色板透明度）。这些都不影响像素值
//! 的正确性，只影响「显示时是否更贴近原意」。
//!
//! 本模块是纯计算：只接收字节、返回像素，不读文件、不碰 Wayland，因此可以
//! 在任何平台跑单测。读文件由 `yld` 负责。

use std::fmt;

use crate::inflate;

/// PNG 文件签名。
const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// 单张图像的像素上限（256 MPix）。超出直接拒绝，避免损坏文件把内存吃穿。
const MAX_PIXELS: u64 = 268_435_456;

/// 解码后的图像，统一成**非预乘** RGBA8888。
///
/// 之所以统一到非预乘：`yl-wayland` 上传给 `wl_shm` 时要求 ARGB8888 预乘，
/// 那一步转换只该在「已知目标格式」的地方做一次。这里保持非预乘，方便上层
/// 做任何合成、缩放、取色之后再决定怎么预乘。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// 行优先，每像素 4 字节，长度恒为 `width * height * 4`。
    pub pixels: Vec<u8>,
}

impl Image {
    /// 取一个像素。越界返回全透明，避免调用方到处写边界判断。
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0, 0, 0, 0];
        }
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        [
            self.pixels[offset],
            self.pixels[offset + 1],
            self.pixels[offset + 2],
            self.pixels[offset + 3],
        ]
    }
}

/// 解码失败的原因。全部是「结构性问题」，不携带细节，避免把损坏文件的
/// 内部偏移量泄进日志里。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// 缺少 PNG 签名，根本不是 PNG。
    NotPng,
    /// 数据被截断：块长度、IDAT 流或扫描线长度不够。
    Truncated,
    /// 结构合法但超出支持范围（隔行扫描、未知色彩类型、超大的图）。
    Unsupported,
    /// 校验和不对，或块内容自相矛盾（例如 LEN/NLEN 不互补）。
    Corrupt,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Error::NotPng => "不是 PNG 文件",
            Error::Truncated => "PNG 数据被截断",
            Error::Unsupported => "PNG 使用了不支持的编码",
            Error::Corrupt => "PNG 数据损坏",
        };
        f.write_str(text)
    }
}

impl std::error::Error for Error {}

/// 色彩类型。取值来自 PNG 规范，不做重排。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorType {
    /// 单通道灰度。
    Gray,
    /// 三通道 RGB。
    Rgb,
    /// 调色板索引，真实颜色在 `PLTE` 里。
    Palette,
    /// 灰度 + Alpha。
    GrayAlpha,
    /// RGBA。
    Rgba,
}

impl ColorType {
    fn parse(value: u8) -> Result<Self, Error> {
        match value {
            0 => Ok(ColorType::Gray),
            2 => Ok(ColorType::Rgb),
            3 => Ok(ColorType::Palette),
            4 => Ok(ColorType::GrayAlpha),
            6 => Ok(ColorType::Rgba),
            _ => Err(Error::Unsupported),
        }
    }

    /// 每个像素的通道数。调色板按「一个索引」算，所以是 1。
    fn channels(self) -> usize {
        match self {
            ColorType::Gray | ColorType::Palette => 1,
            ColorType::GrayAlpha => 2,
            ColorType::Rgb => 3,
            ColorType::Rgba => 4,
        }
    }

    /// 该色彩类型允许的位深。
    fn allows(self, depth: u8) -> bool {
        match self {
            ColorType::Gray => matches!(depth, 1 | 2 | 4 | 8 | 16),
            ColorType::Palette => matches!(depth, 1 | 2 | 4 | 8),
            ColorType::Rgb | ColorType::GrayAlpha | ColorType::Rgba => matches!(depth, 8 | 16),
        }
    }
}

/// 解码前的头部信息，顺带把行宽与滤波步长算好。
struct Header {
    width: u32,
    height: u32,
    depth: u8,
    color: ColorType,
    /// 一行像素占多少字节（不含滤波字节）。
    stride: usize,
    /// 滤波用的「每像素字节数」，规范要求至少 1。
    bpp: usize,
}

impl Header {
    fn parse(data: &[u8]) -> Result<Self, Error> {
        if data.len() != 13 {
            return Err(Error::Corrupt);
        }
        let width = be_u32(&data[0..4]);
        let height = be_u32(&data[4..8]);
        let depth = data[8];
        let color = ColorType::parse(data[9])?;
        // 压缩方法、滤波方法必须是 0；隔行扫描必须是 0（不支持 Adam7）。
        if data[10] != 0 || data[11] != 0 || data[12] != 0 {
            return Err(Error::Unsupported);
        }
        if width == 0 || height == 0 {
            return Err(Error::Corrupt);
        }
        if !color.allows(depth) {
            return Err(Error::Unsupported);
        }
        if width as u64 * height as u64 > MAX_PIXELS {
            return Err(Error::Unsupported);
        }

        let bits = color.channels() * depth as usize;
        Ok(Self {
            width,
            height,
            depth,
            color,
            stride: (width as usize * bits).div_ceil(8),
            bpp: (bits / 8).max(1),
        })
    }
}

/// 把一段 PNG 字节解成图像。
pub fn decode(bytes: &[u8]) -> Result<Image, Error> {
    if bytes.len() < SIGNATURE.len() || bytes[..8] != SIGNATURE {
        return Err(Error::NotPng);
    }
    let table = crc_table();

    let mut header: Option<Header> = None;
    let mut palette: Vec<u8> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();

    let mut pos = SIGNATURE.len();
    while pos + 12 <= bytes.len() {
        let length = be_u32(&bytes[pos..pos + 4]) as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let end = pos + 12 + length;
        if end > bytes.len() {
            return Err(Error::Truncated);
        }
        let data = &bytes[pos + 8..pos + 8 + length];
        let stored = be_u32(&bytes[pos + 8 + length..end]);
        if crc32(&table, kind, data) != stored {
            return Err(Error::Corrupt);
        }

        match kind {
            b"IHDR" => header = Some(Header::parse(data)?),
            b"PLTE" => palette = data.to_vec(),
            b"tRNS" => trns = data.to_vec(),
            b"IDAT" => {
                // 没有头部就出现像素数据，说明块顺序已经乱了。
                if header.is_none() {
                    return Err(Error::Corrupt);
                }
                idat.extend_from_slice(data);
            }
            b"IEND" => break,
            _ => {}
        }
        pos = end;
    }

    let header = header.ok_or(Error::Corrupt)?;
    if idat.is_empty() {
        return Err(Error::Truncated);
    }
    if header.color == ColorType::Palette
        && (palette.is_empty() || palette.len() % 3 != 0)
    {
        return Err(Error::Corrupt);
    }

    let need = header.height as usize * (header.stride + 1);
    let raw = inflate::zlib(&idat, need).map_err(inflate_error)?;
    let rows = unfilter(&raw, &header)?;
    let pixels = convert(&header, &palette, &trns, &rows)?;
    Ok(Image {
        width: header.width,
        height: header.height,
        pixels,
    })
}

/// 把解压层的错误映射成 PNG 的错误。
///
/// 解压只关心「数据不够」与「结构不对」两种情况；预置字典虽然合法，但 PNG
/// 从不用它，归到不支持即可。
fn inflate_error(error: inflate::Error) -> Error {
    match error {
        inflate::Error::Truncated => Error::Truncated,
        inflate::Error::Unsupported => Error::Unsupported,
        inflate::Error::NotZlib | inflate::Error::Corrupt => Error::Corrupt,
    }
}

/// 反滤波：PNG 每行开头一个滤波类型字节，其余是逐字节差分。
///
/// 五种滤波是 PNG 规范里最容易写错的地方（尤其是 Paeth 的方向），所以单独
/// 抽出来，测试可以针对每一种滤波构造最小的输入。
fn unfilter(raw: &[u8], header: &Header) -> Result<Vec<u8>, Error> {
    let stride = header.stride;
    let bpp = header.bpp;
    let height = header.height as usize;
    let need = height * (stride + 1);
    if raw.len() < need {
        return Err(Error::Truncated);
    }

    let mut out = vec![0u8; height * stride];
    for y in 0..height {
        let base = y * (stride + 1);
        let filter = raw[base];
        let src = &raw[base + 1..base + 1 + stride];
        let dst = y * stride;
        for x in 0..stride {
            let left = if x >= bpp { out[dst + x - bpp] } else { 0 };
            let up = if y > 0 { out[dst + x - stride] } else { 0 };
            let up_left = if y > 0 && x >= bpp {
                out[dst + x - stride - bpp]
            } else {
                0
            };
            out[dst + x] = match filter {
                0 => src[x],
                1 => src[x].wrapping_add(left),
                2 => src[x].wrapping_add(up),
                3 => src[x].wrapping_add(((left as u16 + up as u16) / 2) as u8),
                4 => src[x].wrapping_add(paeth(left, up, up_left)),
                _ => return Err(Error::Corrupt),
            };
        }
    }
    Ok(out)
}

/// PNG 规范里的 Paeth 预测：取三个邻居中与「线性预测值」最接近的那个。
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let pa = (p - a as i16).abs();
    let pb = (p - b as i16).abs();
    let pc = (p - c as i16).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// 把反滤波后的行数据摊成 RGBA8。
///
/// 16 位样本一律取高字节：PNG 的样本是无符号整数，`>> 8` 就是最接近的 8 位
/// 表示；再按 65535→255 精确舍入只会多一次除法，视觉上看不出差别。
/// 低位深（1/2/4）的灰度按最大可表示值线性放大，保证 0 仍为 0、满值仍为 255。
fn convert(
    header: &Header,
    palette: &[u8],
    trns: &[u8],
    rows: &[u8],
) -> Result<Vec<u8>, Error> {
    let width = header.width as usize;
    let height = header.height as usize;
    let depth = header.depth;
    let stride = header.stride;
    let mut out = vec![0u8; width * height * 4];

    for y in 0..height {
        let row = &rows[y * stride..(y + 1) * stride];
        let dst = &mut out[y * width * 4..(y + 1) * width * 4];
        for x in 0..width {
            let rgba = match header.color {
                ColorType::Gray => {
                    let value = gray_sample(row, x, depth);
                    [value, value, value, 255]
                }
                ColorType::Rgb => {
                    let channels = channels_at(row, x, 3, depth);
                    [channels[0], channels[1], channels[2], 255]
                }
                ColorType::Palette => {
                    let index = palette_index(row, x, depth) as usize;
                    let base = index * 3;
                    if base + 2 >= palette.len() {
                        return Err(Error::Corrupt);
                    }
                    let alpha = trns.get(index).copied().unwrap_or(255);
                    [
                        palette[base],
                        palette[base + 1],
                        palette[base + 2],
                        alpha,
                    ]
                }
                ColorType::GrayAlpha => {
                    let channels = channels_at(row, x, 2, depth);
                    [channels[0], channels[0], channels[0], channels[1]]
                }
                ColorType::Rgba => channels_at(row, x, 4, depth),
            };
            dst[x * 4..x * 4 + 4].copy_from_slice(&rgba);
        }
    }
    Ok(out)
}

/// 取第 `x` 个灰度样本，按位深缩放到 8 位。
fn gray_sample(row: &[u8], x: usize, depth: u8) -> u8 {
    match depth {
        1 | 2 | 4 => {
            let bits = depth as usize;
            let per_byte = 8 / bits;
            let shift = 8 - bits * (x % per_byte + 1);
            let value = (row[x / per_byte] >> shift) & ((1 << bits) - 1);
            (value as u16 * 255 / ((1u16 << bits) - 1)) as u8
        }
        8 => row[x],
        _ => row[x * 2],
    }
}

/// 取第 `x` 个调色板索引。低位深时一个字节里按高位在前排了多个索引。
fn palette_index(row: &[u8], x: usize, depth: u8) -> u8 {
    match depth {
        1 | 2 | 4 => {
            let bits = depth as usize;
            let per_byte = 8 / bits;
            let shift = 8 - bits * (x % per_byte + 1);
            (row[x / per_byte] >> shift) & ((1 << bits) - 1)
        }
        _ => row[x],
    }
}

/// 取第 `x` 个像素的若干通道，8 位直接读、16 位取高字节，缺省值填 255。
fn channels_at(row: &[u8], x: usize, channels: usize, depth: u8) -> [u8; 4] {
    let mut out = [255u8; 4];
    let step = if depth == 16 { 2 } else { 1 };
    for channel in 0..channels {
        out[channel] = row[(x * channels + channel) * step];
    }
    out
}

/// 读大端 32 位，PNG 的长度字段与 CRC 都是大端。
fn be_u32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// CRC-32 查表。PNG 的校验和算法固定，表在运行时生成一次即可。
fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    for (index, entry) in table.iter_mut().enumerate() {
        let mut value = index as u32;
        for _ in 0..8 {
            value = if value & 1 != 0 {
                0xEDB8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
        }
        *entry = value;
    }
    table
}

/// 对块类型与块数据求 CRC-32。
fn crc32(table: &[u32; 256], kind: &[u8], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in kind.iter().chain(data.iter()) {
        crc = table[((crc ^ byte as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

/// 把 RGBA8 图像编码成 PNG。
///
/// 编码用 zlib 的「存储块」（BTYPE=00），即不做实际压缩。这样做是为了复用
/// 解码侧已有的 CRC 表、不引入压缩器实现；产物体积比压缩后大，但结构完全
/// 合法，任何标准解码器都能读。图片查看器的导出量级（单张图片）可以接受。
pub fn encode(image: &Image) -> Vec<u8> {
    let stride = image.width as usize * 4;
    let mut raw = Vec::with_capacity((stride + 1) * image.height as usize);
    for row in 0..image.height as usize {
        // 每行前置滤波类型 0（None），保持像素字节原样。
        raw.push(0);
        let start = row * stride;
        raw.extend_from_slice(&image.pixels[start..start + stride]);
    }

    let mut out = Vec::new();
    out.extend_from_slice(&SIGNATURE);

    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&image.width.to_be_bytes());
    header.extend_from_slice(&image.height.to_be_bytes());
    // 位深 8、色彩类型 6（RGBA）、压缩 0、滤波 0、非隔行。
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    push_chunk(&mut out, b"IHDR", &header);

    let idat = zlib_stored(&raw);
    push_chunk(&mut out, b"IDAT", &idat);
    push_chunk(&mut out, b"IEND", &[]);
    out
}

/// 用存储块拼一个合法的 zlib 流。
fn zlib_stored(data: &[u8]) -> Vec<u8> {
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

/// zlib 流尾部的 Adler-32 校验。
fn adler32(data: &[u8]) -> u32 {
    let mut low = 1u32;
    let mut high = 0u32;
    for &byte in data {
        low = (low + byte as u32) % 65521;
        high = (high + low) % 65521;
    }
    (high << 16) | low
}

/// 追加一个长度 + 类型 + 数据 + CRC 的 PNG 块。
fn push_chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
    let table = crc_table();
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&table, kind, data).to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adler(data: &[u8]) -> u32 {
        let mut low = 1u32;
        let mut high = 0u32;
        for &byte in data {
            low = (low + byte as u32) % 65521;
            high = (high + low) % 65521;
        }
        (high << 16) | low
    }

    /// 用存储块拼一个合法的 zlib 流，测试不依赖压缩实现。
    fn stored_zlib(data: &[u8]) -> Vec<u8> {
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
        out.extend_from_slice(&adler(data).to_be_bytes());
        out
    }

    fn chunk(kind: &[u8], data: &[u8]) -> Vec<u8> {
        let table = crc_table();
        let mut out = Vec::new();
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc32(&table, kind, data).to_be_bytes());
        out
    }

    fn image_with(
        width: u32,
        height: u32,
        depth: u8,
        color: u8,
        raw: &[u8],
        extra: &[(&[u8], &[u8])],
    ) -> Vec<u8> {
        let mut out = SIGNATURE.to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[depth, color, 0, 0, 0]);
        out.extend_from_slice(&chunk(b"IHDR", &ihdr));
        for (kind, data) in extra {
            out.extend_from_slice(&chunk(kind, data));
        }
        out.extend_from_slice(&chunk(b"IDAT", &stored_zlib(raw)));
        out.extend_from_slice(&chunk(b"IEND", &[]));
        out
    }

    fn image(width: u32, height: u32, depth: u8, color: u8, raw: &[u8]) -> Vec<u8> {
        image_with(width, height, depth, color, raw, &[])
    }

    fn gray(value: u8) -> [u8; 4] {
        [value, value, value, 255]
    }

    #[test]
    fn decodes_rgba_rows() {
        let raw = [
            0, 255, 0, 0, 255, 0, 255, 0, 255, //
            0, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let decoded = decode(&image(2, 2, 8, 6, &raw)).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 2));
        assert_eq!(decoded.pixel(0, 0), [255, 0, 0, 255]);
        assert_eq!(decoded.pixel(1, 0), [0, 255, 0, 255]);
        assert_eq!(decoded.pixel(0, 1), [0, 0, 255, 255]);
        assert_eq!(decoded.pixel(1, 1), [255, 255, 255, 255]);
    }

    #[test]
    fn applies_all_five_filters() {
        let raw = [
            0, 10, 20, //
            1, 5, 5, //
            2, 1, 2, //
            3, 0, 0, //
            4, 2, 0,
        ];
        let decoded = decode(&image(2, 5, 8, 0, &raw)).unwrap();
        assert_eq!(decoded.pixel(0, 0), gray(10));
        assert_eq!(decoded.pixel(1, 0), gray(20));
        assert_eq!(decoded.pixel(0, 1), gray(5));
        assert_eq!(decoded.pixel(1, 1), gray(10));
        assert_eq!(decoded.pixel(0, 2), gray(6));
        assert_eq!(decoded.pixel(1, 2), gray(12));
        assert_eq!(decoded.pixel(0, 3), gray(3));
        assert_eq!(decoded.pixel(1, 3), gray(7));
        assert_eq!(decoded.pixel(0, 4), gray(5));
        assert_eq!(decoded.pixel(1, 4), gray(7));
    }

    #[test]
    fn decodes_palette_with_transparency() {
        let extra: &[(&[u8], &[u8])] = &[
            (b"PLTE", &[255, 0, 0, 0, 255, 0]),
            (b"tRNS", &[255, 128]),
        ];
        let decoded = decode(&image_with(4, 1, 1, 3, &[0, 0x50], extra)).unwrap();
        assert_eq!(decoded.pixel(0, 0), [255, 0, 0, 255]);
        assert_eq!(decoded.pixel(1, 0), [0, 255, 0, 128]);
        assert_eq!(decoded.pixel(2, 0), [255, 0, 0, 255]);
        assert_eq!(decoded.pixel(3, 0), [0, 255, 0, 128]);
    }

    #[test]
    fn rejects_palette_index_out_of_range() {
        let extra: &[(&[u8], &[u8])] = &[(b"PLTE", &[10, 20, 30])];
        assert_eq!(
            decode(&image_with(4, 1, 1, 3, &[0, 0x80], extra)),
            Err(Error::Corrupt)
        );
    }

    #[test]
    fn scales_low_depth_gray() {
        let decoded = decode(&image(4, 1, 2, 0, &[0, 0x1B])).unwrap();
        assert_eq!(decoded.pixel(0, 0), gray(0));
        assert_eq!(decoded.pixel(1, 0), gray(85));
        assert_eq!(decoded.pixel(2, 0), gray(170));
        assert_eq!(decoded.pixel(3, 0), gray(255));
    }

    #[test]
    fn decodes_sixteen_bit_samples() {
        let raw = [0, 0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC];
        let decoded = decode(&image(1, 1, 16, 2, &raw)).unwrap();
        assert_eq!(decoded.pixel(0, 0), [0x12, 0x56, 0x9A, 255]);
    }

    #[test]
    fn decodes_gray_alpha() {
        let decoded = decode(&image(1, 1, 8, 4, &[0, 100, 50])).unwrap();
        assert_eq!(decoded.pixel(0, 0), [100, 100, 100, 50]);
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut bytes = image(1, 1, 8, 6, &[0, 1, 2, 3, 4]);
        bytes[16] ^= 0x01;
        assert_eq!(decode(&bytes), Err(Error::Corrupt));
    }

    #[test]
    fn rejects_interlaced_unknown_and_oversized() {
        let interlaced = [
            0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 1,
        ];
        let unknown_color = [
            0, 0, 0, 1, 0, 0, 0, 1, 8, 5, 0, 0, 0,
        ];
        let oversized = [
            0, 1, 0, 0, 0, 1, 0, 0, 8, 6, 0, 0, 0,
        ];
        for ihdr in [&interlaced, &unknown_color, &oversized] {
            let mut bytes = SIGNATURE.to_vec();
            bytes.extend_from_slice(&chunk(b"IHDR", ihdr));
            assert_eq!(decode(&bytes), Err(Error::Unsupported));
        }
    }

    #[test]
    fn rejects_truncated_idat() {
        let bytes = image(
            2,
            2,
            8,
            6,
            &[
                0, 255, 0, 0, 255, 0, 255, 0, 255, //
                0, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        );
        // IHDR 结束于 33，IDAT 数据从 41 开始，截在数据中间。
        assert_eq!(decode(&bytes[..33 + 8 + 10]), Err(Error::Truncated));
    }

    #[test]
    fn rejects_short_scanlines() {
        let raw = [0, 255, 0, 0, 255, 0, 255, 0, 255];
        assert_eq!(decode(&image(2, 2, 8, 6, &raw)), Err(Error::Truncated));
    }

    #[test]
    fn rejects_non_png_bytes() {
        assert_eq!(decode(&[]), Err(Error::NotPng));
        assert_eq!(decode(b"not a png"), Err(Error::NotPng));
    }

    #[test]
    fn pixel_out_of_bounds_is_transparent() {
        let decoded = decode(&image(1, 1, 8, 6, &[0, 1, 2, 3, 4])).unwrap();
        assert_eq!(decoded.pixel(0, 0), [1, 2, 3, 4]);
        assert_eq!(decoded.pixel(5, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn encodes_then_decodes_back() {
        let source = Image {
            width: 3,
            height: 2,
            pixels: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 128, //
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
            ],
        };
        let bytes = encode(&source);
        assert_eq!(decode(&bytes).unwrap(), source);
    }

    #[test]
    fn encodes_empty_row_buffer() {
        let source = Image {
            width: 1,
            height: 1,
            pixels: vec![0, 0, 0, 0],
        };
        let bytes = encode(&source);
        assert_eq!(decode(&bytes).unwrap().pixel(0, 0), [0, 0, 0, 0]);
    }
}