//! 自研 WAV 解码：RIFF 头解析 + PCM 16/8/24/32 位与 IEEE float 转 f32。
//!
//! 只覆盖 WAV，因为它是无损且结构最简单的格式；mp3/flac/ogg 交给
//! pipewire 自带的解码器（见 `audio`）。解码结果统一成「交错 f32 样本 +
//! 采样率 + 声道数」，后续频谱与输出都按这个约定处理。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavError {
    NotWav,
    Malformed,
    Unsupported(u16),
}

impl std::fmt::Display for WavError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WavError::NotWav => write!(f, "不是 RIFF/WAVE 文件"),
            WavError::Malformed => write!(f, "WAV 头不完整"),
            WavError::Unsupported(bits) => {
                write!(f, "不支持的 WAV 采样格式（{bits} 位）")
            }
        }
    }
}

impl std::error::Error for WavError {}

/// 解码后的 PCM：交错样本，按帧（每帧 `channels` 个样本）组织。
#[derive(Clone, Debug, PartialEq)]
pub struct Pcm {
    pub rate: u32,
    pub channels: u16,
    pub frames: usize,
    pub samples: Vec<f32>,
}

impl Pcm {
    pub fn duration(&self) -> f64 {
        if self.rate == 0 {
            0.0
        } else {
            self.frames as f64 / self.rate as f64
        }
    }

    /// 取 `[start, end)` 帧区间的交错样本。
    pub fn slice_frames(&self, start: usize, end: usize) -> &[f32] {
        let channels = self.channels.max(1) as usize;
        let start = start.min(self.frames) * channels;
        let end = end.min(self.frames) * channels;
        if start >= end {
            return &[];
        }
        &self.samples[start..end]
    }

    /// 混成单声道，供频谱使用。
    pub fn mono(&self, start: usize, end: usize) -> Vec<f32> {
        let mut out = Vec::new();
        self.mono_into(start, end, &mut out);
        out
    }

    /// 混成单声道并写入复用缓冲区。
    ///
    /// 频谱每帧都要取一段样本，`mono` 每次都新建一个 `Vec`，播放时就是每秒
    /// 六十次小分配。写进调用方自带的缓冲区后，稳定播放期间不再触发分配。
    pub fn mono_into(&self, start: usize, end: usize, out: &mut Vec<f32>) {
        let channels = self.channels.max(1) as usize;
        let frames = self.slice_frames(start, end);
        out.clear();
        out.extend(
            frames
                .chunks(channels)
                .map(|chunk| chunk.iter().sum::<f32>() / channels as f32),
        );
    }
}

pub fn decode(bytes: &[u8]) -> Result<Pcm, WavError> {
    if bytes.len() < 12
        || !bytes.starts_with(b"RIFF")
        || &bytes[8..12] != b"WAVE"
    {
        return Err(WavError::NotWav);
    }
    let mut pos = 12;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    let mut data: Option<&[u8]> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let body = pos + 8;
        if id == b"fmt " {
            if size < 16 || body + 16 > bytes.len() {
                return Err(WavError::Malformed);
            }
            let format = u16::from_le_bytes([bytes[body], bytes[body + 1]]);
            let channels =
                u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]);
            let rate = u32::from_le_bytes([
                bytes[body + 4],
                bytes[body + 5],
                bytes[body + 6],
                bytes[body + 7],
            ]);
            let bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
            fmt = Some((format, channels, rate, bits));
        } else if id == b"data" {
            let end = (body + size).min(bytes.len());
            data = Some(&bytes[body..end]);
        }
        pos = body + size;
        if size == 0 {
            break;
        }
    }

    let (format, channels, rate, bits) = fmt.ok_or(WavError::Malformed)?;
    if format != 1 && format != 3 {
        return Err(WavError::Unsupported(format));
    }
    if channels == 0 || channels > 8 || rate == 0 {
        return Err(WavError::Malformed);
    }
    let bytes_per_sample = match (format, bits) {
        (1, 8) => 1,
        (1, 16) => 2,
        (1, 24) => 3,
        (1, 32) => 4,
        (3, 32) => 4,
        _ => return Err(WavError::Unsupported(bits)),
    };
    let data = data.ok_or(WavError::Malformed)?;

    let mut samples = Vec::with_capacity(data.len() / bytes_per_sample);
    let mut i = 0;
    while i + bytes_per_sample <= data.len() {
        let chunk = &data[i..i + bytes_per_sample];
        let sample = match (format, bits) {
            (3, _) => {
                f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
            }
            (1, 8) => (chunk[0] as f32 - 128.0) / 128.0,
            (1, 16) => {
                i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32_768.0
            }
            (1, 24) => {
                (i32::from_le_bytes([chunk[0], chunk[1], chunk[2], 0]) << 8)
                    as f32
                    / 2_147_483_648.0
            }
            (1, 32) => {
                i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
                    as f32
                    / 2_147_483_648.0
            }
            _ => return Err(WavError::Unsupported(bits)),
        };
        samples.push(sample.clamp(-1.0, 1.0));
        i += bytes_per_sample;
    }

    let channels_usize = channels as usize;
    let frames = samples.len() / channels_usize;
    samples.truncate(frames * channels_usize);
    Ok(Pcm {
        rate,
        channels,
        frames,
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav_bytes(
        format: u16,
        channels: u16,
        rate: u32,
        bits: u16,
        data: &[u8],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        let riff_size = 4 + 8 + 16 + 8 + data.len() as u32;
        out.extend_from_slice(&riff_size.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&format.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        let block = channels as u32 * (bits as u32 / 8);
        out.extend_from_slice(&(rate * block).to_le_bytes());
        out.extend_from_slice(&(block as u16).to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn decodes_s16_mono() {
        let data = [0i16, 16384, -16384, 32767]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<u8>>();
        let pcm = decode(&wav_bytes(1, 1, 8000, 16, &data)).unwrap();
        assert_eq!(pcm.channels, 1);
        assert_eq!(pcm.rate, 8000);
        assert_eq!(pcm.frames, 4);
        assert!((pcm.samples[1] - 0.5).abs() < 1e-3);
        assert!((pcm.duration() - 0.0005).abs() < 1e-9);
    }

    #[test]
    fn decodes_u8_as_signed() {
        let data = [128u8, 255, 0];
        let pcm = decode(&wav_bytes(1, 1, 8000, 8, &data)).unwrap();
        assert!((pcm.samples[0] - 0.0).abs() < 1e-6);
        assert!(pcm.samples[1] > 0.98);
        assert!(pcm.samples[2] < -0.98);
    }

    #[test]
    fn decodes_s24() {
        let data = [0x00u8, 0x00, 0x40, 0x00, 0x00, 0xC0];
        let pcm = decode(&wav_bytes(1, 1, 8000, 24, &data)).unwrap();
        assert!(pcm.samples[0] > 0.49 && pcm.samples[0] < 0.51);
        assert!(pcm.samples[1] < -0.49);
    }

    #[test]
    fn decodes_float32() {
        let data = [0.25f32, -0.5f32]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<u8>>();
        let pcm = decode(&wav_bytes(3, 1, 48000, 32, &data)).unwrap();
        assert!((pcm.samples[0] - 0.25).abs() < 1e-6);
        assert!((pcm.samples[1] + 0.5).abs() < 1e-6);
    }

    #[test]
    fn mono_downmix_and_slicing() {
        let data = [1000i16, -1000, 2000, 2000, 0, 0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<u8>>();
        let pcm = decode(&wav_bytes(1, 2, 44100, 16, &data)).unwrap();
        assert_eq!(pcm.frames, 3);
        let mono = pcm.mono(0, 3);
        assert!((mono[0] - 0.0).abs() < 1e-6);
        assert_eq!(pcm.slice_frames(1, 2).len(), 2);
        assert!(pcm.slice_frames(3, 3).is_empty());
        assert!(pcm.slice_frames(9, 20).is_empty());
    }

    #[test]
    fn mono_into_reuses_buffer_and_overwrites_old_content() {
        let data = [1000i16, -1000, 2000, 2000, 0, 0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<u8>>();
        let pcm = decode(&wav_bytes(1, 2, 44100, 16, &data)).unwrap();
        let mut buf = vec![9.0_f32; 8];
        pcm.mono_into(0, 3, &mut buf);
        assert_eq!(buf.len(), 3, "缓冲区必须被清空后重写");
        assert!((buf[0] - 0.0).abs() < 1e-6);
        assert_eq!(buf, pcm.mono(0, 3), "复用缓冲区结果应与一次性版本一致");
        pcm.mono_into(3, 9, &mut buf);
        assert!(buf.is_empty(), "越界区间应得到空缓冲区");
    }

    #[test]
    fn rejects_non_wav_and_bad_headers() {
        assert_eq!(decode(b"ID3\x03\x00\x00"), Err(WavError::NotWav));
        assert_eq!(
            decode(b"RIFF\x00\x00\x00\x00WAVE"),
            Err(WavError::Malformed)
        );
    }

    #[test]
    fn rejects_unsupported_bits() {
        let data = [0u8; 4];
        assert_eq!(
            decode(&wav_bytes(1, 1, 8000, 12, &data)),
            Err(WavError::Unsupported(12))
        );
        assert_eq!(
            decode(&wav_bytes(6, 1, 8000, 16, &data)),
            Err(WavError::Unsupported(6))
        );
    }
}
