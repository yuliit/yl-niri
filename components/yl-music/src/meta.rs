//! 轻量标签读取：ID3v2.3 / ID3v2.4 的标题、艺人、专辑与内嵌封面。
//!
//! 只解析播放器真正会显示的字段，不引入 tag 库；封面只认 PNG（自研解码器
//! 能吃的那一种），JPEG 封面会被忽略而不是报错。

use std::path::Path;

use yl_core::png;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cover {
    pub mime: String,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub cover: Option<Cover>,
    /// 内嵌歌词（ID3 USLT 帧）。可能是带时间戳的 LRC，也可能只是纯文本。
    pub lyrics: Option<String>,
}

/// 从文件读取标签；读不到或没有 ID3 头时返回全空。
pub fn read(path: &Path) -> Tags {
    let Ok(bytes) = std::fs::read(path) else {
        return Tags::default();
    };
    parse(&bytes)
}

pub fn parse(bytes: &[u8]) -> Tags {
    match id3_offset(bytes) {
        Some(offset) => parse_id3(bytes, offset),
        None => Tags::default(),
    }
}

/// 定位 ID3 标签的起始位置。
///
/// 普通 MP3 的标签就在文件开头；WAV 则把 ID3 塞在 RIFF 的 `id3 ` 块里——
/// 这是 WAV 唯一能带封面和歌词的方式（`LIST INFO` 块只放纯文本）。既然
/// 播放器只出声 WAV，标签读取就必须覆盖这条路，否则 WAV 永远是一张白盘。
fn id3_offset(bytes: &[u8]) -> Option<usize> {
    if bytes.starts_with(b"ID3") {
        return Some(0);
    }
    if bytes.len() < 12
        || !bytes.starts_with(b"RIFF")
        || &bytes[8..12] != b"WAVE"
    {
        return None;
    }
    let mut pos = 12;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        // RIFF 的块长度是小端，且按 2 字节对齐；奇数长度后面会补一个填充字节。
        let size = le_u32(&bytes[pos + 4..pos + 8]);
        let body = pos + 8;
        if size == 0 || body + size > bytes.len() {
            return None;
        }
        if id == b"id3 " || id == b"ID3 " {
            return Some(body);
        }
        pos = body + size + (size & 1);
    }
    None
}

fn parse_id3(bytes: &[u8], start: usize) -> Tags {
    let mut tags = Tags::default();
    if bytes.len() < start + 10 || !bytes[start..].starts_with(b"ID3") {
        return tags;
    }
    let major = bytes[start + 3];
    if major != 3 && major != 4 {
        return tags;
    }
    let header_size = syncsafe(&bytes[start + 6..start + 10]);
    let end = (start + 10 + header_size).min(bytes.len());

    let mut pos = start + 10;
    while pos + 10 <= end {
        let id = &bytes[pos..pos + 4];
        if id[0] == 0 {
            break;
        }
        let size = if major == 4 {
            syncsafe(&bytes[pos + 4..pos + 8])
        } else {
            be_u32(&bytes[pos + 4..pos + 8])
        };
        let body = pos + 10;
        if size == 0 || body + size > end {
            break;
        }
        let data = &bytes[body..body + size];
        match id {
            b"TIT2" => tags.title = text_frame(data),
            b"TPE1" => tags.artist = text_frame(data),
            b"TALB" => tags.album = text_frame(data),
            b"APIC" => tags.cover = apic_frame(data),
            b"USLT" => tags.lyrics = uslt_frame(data),
            _ => {}
        }
        pos = body + size;
    }
    tags
}

/// 取封面主色：先解码 PNG，再对 16×16 网格采样求均值。
pub fn cover_color(cover: &Cover) -> Option<[u8; 3]> {
    let image = png::decode(&cover.data).ok()?;
    if image.width == 0 || image.height == 0 {
        return None;
    }
    let step_x = (image.width / 16).max(1);
    let step_y = (image.height / 16).max(1);
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    let mut y = 0;
    while y < image.height {
        let mut x = 0;
        while x < image.width {
            let [pr, pg, pb, pa] = image.pixel(x, y);
            if pa > 32 {
                r += pr as u64;
                g += pg as u64;
                b += pb as u64;
                n += 1;
            }
            x += step_x;
        }
        y += step_y;
    }
    if n == 0 {
        return None;
    }
    Some([(r / n) as u8, (g / n) as u8, (b / n) as u8])
}

fn syncsafe(bytes: &[u8]) -> usize {
    if bytes.len() < 4 {
        return 0;
    }
    ((bytes[0] as usize & 0x7f) << 21)
        | ((bytes[1] as usize & 0x7f) << 14)
        | ((bytes[2] as usize & 0x7f) << 7)
        | (bytes[3] as usize & 0x7f)
}

fn be_u32(bytes: &[u8]) -> usize {
    if bytes.len() < 4 {
        return 0;
    }
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize
}

fn le_u32(bytes: &[u8]) -> usize {
    if bytes.len() < 4 {
        return 0;
    }
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize
}

fn text_frame(data: &[u8]) -> Option<String> {
    let (&encoding, rest) = data.split_first()?;
    let text = decode_text(encoding, rest);
    let trimmed = text.trim_matches('\0').trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn decode_text(encoding: u8, data: &[u8]) -> String {
    match encoding {
        1 => utf16(data, true),
        2 => utf16(data, false),
        3 => String::from_utf8_lossy(data).to_string(),
        _ => latin1(data),
    }
}

fn latin1(data: &[u8]) -> String {
    data.iter()
        .filter(|byte| **byte != 0)
        .map(|byte| char::from(*byte))
        .collect()
}

fn utf16(data: &[u8], default_big_endian: bool) -> String {
    let mut bytes = data.to_vec();
    let mut big = default_big_endian;
    if bytes.len() >= 2 {
        if bytes[0] == 0xFF && bytes[1] == 0xFE {
            bytes.drain(0..2);
            big = false;
        } else if bytes[0] == 0xFE && bytes[1] == 0xFF {
            bytes.drain(0..2);
            big = true;
        }
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|chunk| {
            if big {
                u16::from_be_bytes([chunk[0], chunk[1]])
            } else {
                u16::from_le_bytes([chunk[0], chunk[1]])
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

fn apic_frame(data: &[u8]) -> Option<Cover> {
    let (&encoding, rest) = data.split_first()?;
    let mime_end = rest.iter().position(|byte| *byte == 0)?;
    let mime = latin1(&rest[..mime_end]);
    let rest = &rest[mime_end + 1..];
    let (&_picture_type, rest) = rest.split_first()?;
    let desc_len = if encoding == 1 || encoding == 2 {
        let mut i = 0;
        while i + 1 < rest.len() {
            if rest[i] == 0 && rest[i + 1] == 0 {
                break;
            }
            i += 2;
        }
        (i + 2).min(rest.len())
    } else {
        rest.iter()
            .position(|byte| *byte == 0)
            .map(|i| i + 1)
            .unwrap_or(0)
    };
    let cover = &rest[desc_len.min(rest.len())..];
    if cover.is_empty() {
        return None;
    }
    Some(Cover {
        mime,
        data: cover.to_vec(),
    })
}

/// USLT 帧：编码字节、3 字节语言码、内容描述、正文。
///
/// 正文可能是 LRC（带 `[mm:ss.xx]` 时间戳）也可能只是纯文本，这里原样返回，
/// 由 [`crate::lyrics`] 决定怎么解析。
fn uslt_frame(data: &[u8]) -> Option<String> {
    let (&encoding, rest) = data.split_first()?;
    let rest = rest.get(3..)?;
    let desc_len = if encoding == 1 || encoding == 2 {
        let mut i = 0;
        while i + 1 < rest.len() {
            if rest[i] == 0 && rest[i + 1] == 0 {
                break;
            }
            i += 2;
        }
        (i + 2).min(rest.len())
    } else {
        rest.iter()
            .position(|byte| *byte == 0)
            .map(|i| i + 1)
            .unwrap_or(0)
    };
    let text = decode_text(encoding, &rest[desc_len.min(rest.len())..]);
    let trimmed = text.trim_matches('\0').trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_core::png::Image;

    fn text_payload(encoding: u8, text: &str) -> Vec<u8> {
        let mut out = vec![encoding];
        out.extend_from_slice(text.as_bytes());
        out
    }

    fn frame(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(id);
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(payload);
        out
    }

    fn id3(frames: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = frames.iter().flat_map(|f| f.clone()).collect();
        let mut out = vec![b'I', b'D', b'3', 3, 0, 0];
        let size = body.len();
        out.extend_from_slice(&[
            ((size >> 21) & 0x7f) as u8,
            ((size >> 14) & 0x7f) as u8,
            ((size >> 7) & 0x7f) as u8,
            (size & 0x7f) as u8,
        ]);
        out.extend_from_slice(&body);
        out
    }

    /// 造一个最小 WAV：`fmt ` 块在前，`id3 ` 块在后，模拟真实文件的块顺序。
    fn riff_with_id3(id3: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        out.extend_from_slice(b"id3 ");
        out.extend_from_slice(&(id3.len() as u32).to_le_bytes());
        out.extend_from_slice(id3);
        if id3.len() % 2 == 1 {
            out.push(0);
        }
        let riff_size = (out.len() - 8) as u32;
        out[4..8].copy_from_slice(&riff_size.to_le_bytes());
        out
    }

    fn red_png() -> Vec<u8> {
        let image = Image {
            width: 2,
            height: 2,
            pixels: [255u8, 0, 0, 255].repeat(4),
        };
        png::encode(&image)
    }

    #[test]
    fn reads_common_text_frames() {
        let tags = parse(&id3(&[
            frame(b"TIT2", &text_payload(3, "晴天")),
            frame(b"TPE1", &text_payload(3, "周杰伦")),
            frame(b"TALB", &text_payload(3, "叶惠美")),
        ]));
        assert_eq!(tags.title.as_deref(), Some("晴天"));
        assert_eq!(tags.artist.as_deref(), Some("周杰伦"));
        assert_eq!(tags.album.as_deref(), Some("叶惠美"));
        assert!(tags.cover.is_none());
    }

    #[test]
    fn decodes_utf16_text() {
        let mut payload = vec![1u8];
        payload.extend_from_slice(&[0xFF, 0xFE]);
        for ch in "夜曲".chars() {
            let unit = ch as u16;
            payload.extend_from_slice(&unit.to_le_bytes());
        }
        let tags = parse(&id3(&[frame(b"TIT2", &payload)]));
        assert_eq!(tags.title.as_deref(), Some("夜曲"));
    }

    #[test]
    fn extracts_png_cover_and_color() {
        let png_bytes = red_png();
        let mut payload = vec![0u8];
        payload.extend_from_slice(b"image/png\0");
        payload.push(3);
        payload.extend_from_slice(b"\0");
        payload.extend_from_slice(&png_bytes);
        let tags = parse(&id3(&[frame(b"APIC", &payload)]));
        let cover = tags.cover.expect("应有封面");
        assert_eq!(cover.mime, "image/png");
        assert_eq!(cover.data, png_bytes);
        assert_eq!(cover_color(&cover), Some([255, 0, 0]));
    }

    #[test]
    fn reads_cover_from_wav_id3_chunk() {
        let png_bytes = red_png();
        let mut payload = vec![0u8];
        payload.extend_from_slice(b"image/png\0");
        payload.push(3);
        payload.extend_from_slice(b"\0");
        payload.extend_from_slice(&png_bytes);
        let tags = parse(&riff_with_id3(&id3(&[
            frame(b"TIT2", &text_payload(3, "测试音")),
            frame(b"APIC", &payload),
        ])));
        assert_eq!(tags.title.as_deref(), Some("测试音"));
        let cover = tags.cover.expect("WAV 里的 id3 块应能取到封面");
        assert_eq!(cover.data, png_bytes);
        assert_eq!(cover_color(&cover), Some([255, 0, 0]));
    }

    #[test]
    fn wav_without_id3_chunk_yields_empty_tags() {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"data");
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]);
        let riff_size = (out.len() - 8) as u32;
        out[4..8].copy_from_slice(&riff_size.to_le_bytes());
        let tags = parse(&out);
        assert!(tags.title.is_none());
        assert!(tags.cover.is_none());
    }

    #[test]
    fn reads_embedded_lyrics() {
        let mut payload = vec![3u8];
        payload.extend_from_slice(b"chi");
        payload.push(0);
        payload
            .extend_from_slice("[00:12.00]第一句\n[00:18.50]第二句".as_bytes());
        let tags = parse(&id3(&[frame(b"USLT", &payload)]));
        let lyrics = tags.lyrics.expect("应有歌词");
        assert!(lyrics.contains("第一句"));
        assert!(lyrics.contains("[00:18.50]"));
        assert!(tags.cover.is_none());
    }

    #[test]
    fn ignores_files_without_id3() {
        assert_eq!(parse(b"RIFF\0\0\0\0WAVE"), Tags::default());
        assert_eq!(parse(&[0u8; 4]), Tags::default());
    }

    #[test]
    fn ignores_truncated_frames() {
        let mut bytes = id3(&[
            frame(b"TIT2", &text_payload(3, "abc")),
            frame(b"TALB", &text_payload(3, "x")),
        ]);
        bytes.truncate(24);
        let tags = parse(&bytes);
        assert_eq!(tags.title.as_deref(), Some("abc"));
    }
}
