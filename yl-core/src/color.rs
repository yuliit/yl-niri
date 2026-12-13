//! 颜色空间转换。
//!
//! 提供 8 位 sRGB 颜色 `Rgb`，以及 HSL / HSV 双表示，用于 Material 3 色板
//! 的色调调节。所有转换均为纯函数，无浮点累积状态。

use std::fmt;

/// 8 位 sRGB 颜色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    /// 纯白，用于深色背景上的对比度回退。
    pub const WHITE: Rgb = Rgb::new(255, 255, 255);
    /// 近黑（带蓝调），用于浅色背景上的对比度回退。
    pub const BLACK: Rgb = Rgb::new(16, 18, 24);

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// 解析 `#rgb` / `#rrggbb`（`#` 可省略）。
    pub fn from_hex(input: &str) -> Option<Self> {
        let text = input.trim();
        let text = text.strip_prefix('#').unwrap_or(text);
        if !text.is_ascii() {
            return None;
        }
        let bytes: Vec<u8> = match text.len() {
            3 => text
                .chars()
                .map(|c| c.to_digit(16).map(|d| (d as u8) * 17))
                .collect::<Option<_>>()?,
            6 => (0..3)
                .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok())
                .collect::<Option<_>>()?,
            _ => return None,
        };
        Some(Self::new(bytes[0], bytes[1], bytes[2]))
    }

    /// 输出小写 `#rrggbb`。
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// 转到 sRGB 线性光空间（IEC 61966-2-1）。
    pub fn to_linear(self) -> [f64; 3] {
        let r = self.r as f64 / 255.0;
        let g = self.g as f64 / 255.0;
        let b = self.b as f64 / 255.0;
        [linearize(r), linearize(g), linearize(b)]
    }

    /// WCAG 2.1 相对亮度，取值 0.0..=1.0。
    pub fn relative_luma(self) -> f64 {
        let [r, g, b] = self.to_linear();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// 转为 HSV。
    pub fn hsv(self) -> Hsv {
        let r = self.r as f64 / 255.0;
        let g = self.g as f64 / 255.0;
        let b = self.b as f64 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;

        let mut hue = if delta == 0.0 {
            0.0
        } else if max == r {
            60.0 * ((g - b) / delta)
        } else if max == g {
            60.0 * (2.0 + (b - r) / delta)
        } else {
            60.0 * (4.0 + (r - g) / delta)
        };
        if hue < 0.0 {
            hue += 360.0;
        }

        let sat = if max <= 0.0 { 0.0 } else { delta / max };
        Hsv {
            h: hue,
            s: sat,
            v: max,
        }
    }

    /// 转为 HSL。
    pub fn hsl(self) -> Hsl {
        let hsv = self.hsv();
        let l = hsv.v * (1.0 - hsv.s / 2.0);
        let s = if l <= 0.0 || l >= 1.0 {
            0.0
        } else {
            (hsv.v - l) / l.min(1.0 - l)
        };
        Hsl {
            h: hsv.h,
            s,
            l,
        }
    }

    /// 是否近似相等（逐通道容差）。
    pub fn approx_eq(self, other: Rgb, tol: u8) -> bool {
        let d = |a: u8, b: u8| a.abs_diff(b) <= tol;
        d(self.r, other.r) && d(self.g, other.g) && d(self.b, other.b)
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

fn linearize(channel: f64) -> f64 {
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn to_u8(value: f64) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// HSV 表示：色相 0..360，饱和度与明度 0..1。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hsv {
    pub h: f64,
    pub s: f64,
    pub v: f64,
}

impl Hsv {
    pub fn to_rgb(self) -> Rgb {
        let hue = self.h.rem_euclid(360.0) / 60.0;
        let chroma = self.v * self.s;
        let second = chroma * (1.0 - (hue % 2.0 - 1.0).abs());
        let base = self.v - chroma;

        let sector = hue.floor() as i32;
        let (r, g, b) = match sector {
            0 => (chroma, second, 0.0),
            1 => (second, chroma, 0.0),
            2 => (0.0, chroma, second),
            3 => (0.0, second, chroma),
            4 => (second, 0.0, chroma),
            _ => (chroma, 0.0, second),
        };

        Rgb::new(to_u8(r + base), to_u8(g + base), to_u8(b + base))
    }

    pub fn rotated(self, degrees: f64) -> Self {
        Self {
            h: (self.h + degrees).rem_euclid(360.0),
            ..self
        }
    }
}

/// HSL 表示：色相 0..360，饱和度与亮度 0..1。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hsl {
    pub h: f64,
    pub s: f64,
    pub l: f64,
}

impl Hsl {
    pub fn to_rgb(self) -> Rgb {
        let hue = self.h.rem_euclid(360.0) / 60.0;
        let chroma = (1.0 - (2.0 * self.l - 1.0).abs()) * self.s;
        let second = chroma * (1.0 - (hue % 2.0 - 1.0).abs());
        let base = self.l - chroma / 2.0;

        let sector = hue.floor() as i32;
        let (r, g, b) = match sector {
            0 => (chroma, second, 0.0),
            1 => (second, chroma, 0.0),
            2 => (0.0, chroma, second),
            3 => (0.0, second, chroma),
            4 => (second, 0.0, chroma),
            _ => (chroma, 0.0, second),
        };

        Rgb::new(to_u8(r + base), to_u8(g + base), to_u8(b + base))
    }

    /// 复制并替换亮度，亮度自动钳位到 0..1。
    pub fn with_lightness(self, l: f64) -> Self {
        Self {
            l: l.clamp(0.0, 1.0),
            ..self
        }
    }

    /// 复制并替换饱和度，饱和度自动钳位到 0..1。
    pub fn with_saturation(self, s: f64) -> Self {
        Self {
            s: s.clamp(0.0, 1.0),
            ..self
        }
    }

    /// 色相旋转，结果归一化到 0..360。
    pub fn rotated(self, degrees: f64) -> Self {
        Self {
            h: (self.h + degrees).rem_euclid(360.0),
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip_six_digits() {
        let c = Rgb::from_hex("#76a9fa").unwrap();
        assert_eq!(c, Rgb::new(0x76, 0xa9, 0xfa));
        assert_eq!(c.to_hex(), "#76a9fa");
    }

    #[test]
    fn hex_shorthand_and_no_hash() {
        assert_eq!(Rgb::from_hex("#fff"), Some(Rgb::WHITE));
        assert_eq!(Rgb::from_hex("00f"), Some(Rgb::new(0, 0, 255)));
    }

    #[test]
    fn hex_rejects_bad_input() {
        assert_eq!(Rgb::from_hex("#12345"), None);
        assert_eq!(Rgb::from_hex("gggggg"), None);
    }

    #[test]
    fn relative_luma_extremes() {
        assert!((Rgb::WHITE.relative_luma() - 1.0).abs() < 1e-9);
        assert!(Rgb::new(0, 0, 0).relative_luma() < 1e-9);
    }

    #[test]
    fn hsv_hsl_roundtrip_is_close() {
        for hex in ["#76a9fa", "#6ec6a6", "#ffb280", "#202020", "#f2f2f2"] {
            let original = Rgb::from_hex(hex).unwrap();
            assert!(original.approx_eq(original.hsv().to_rgb(), 1));
            assert!(original.approx_eq(original.hsl().to_rgb(), 1));
        }
    }

    #[test]
    fn hue_of_primaries() {
        assert!((Rgb::new(255, 0, 0).hsl().h - 0.0).abs() < 1e-9);
        assert!((Rgb::new(0, 255, 0).hsl().h - 120.0).abs() < 1e-9);
        assert!((Rgb::new(0, 0, 255).hsl().h - 240.0).abs() < 1e-9);
    }

    #[test]
    fn rotated_wraps_around() {
        let hsl = Hsl {
            h: 350.0,
            s: 0.8,
            l: 0.5,
        };
        assert!((hsl.rotated(30.0).h - 20.0).abs() < 1e-9);
        assert!((hsl.rotated(-30.0).h - 320.0).abs() < 1e-9);
    }

    #[test]
    fn lightness_is_clamped() {
        let hsl = Hsl {
            h: 200.0,
            s: 0.5,
            l: 0.5,
        };
        assert_eq!(hsl.with_lightness(1.7).l, 1.0);
        assert_eq!(hsl.with_lightness(-0.4).l, 0.0);
    }
}