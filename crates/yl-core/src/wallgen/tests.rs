//! 壁纸生成的整图断言：尺寸、不透明度、可复现性与风格字面量。
//!
//! 断言的是「同一组输入必得同一张图」这条契约，以及每种风格的关键字面量；
//! 改画法或调色时这些期望值要跟着更新，它们不是拿来比对视觉形状的。

use super::*;
use crate::palette;

fn base() -> Rgb {
    Rgb::new(0x2E, 0x6A, 0x8A)
}

#[test]
fn size_and_opacity() {
    for style in Style::ALL {
        let image = generate(style, 64, 40, DEFAULT_SEED, base());
        assert_eq!(image.width, 64);
        assert_eq!(image.height, 40);
        assert_eq!(image.pixels.len(), 64 * 40 * 4);
        assert!(
            image.pixels.chunks_exact(4).all(|px| px[3] == 255),
            "{} 有非不透明像素",
            style.name()
        );
    }
}

#[test]
fn same_input_same_bytes() {
    for style in Style::ALL {
        let a = generate(style, 32, 24, 7, base());
        let b = generate(style, 32, 24, 7, base());
        assert_eq!(a, b, "{} 不可复现", style.name());
    }
}

#[test]
fn seed_changes_layout() {
    for style in Style::ALL {
        let a = generate(style, 32, 24, 7, base());
        let b = generate(style, 32, 24, 8, base());
        assert_ne!(a, b, "{} 换种子后画面没变", style.name());
    }
}

#[test]
fn base_hue_changes_palette() {
    let warm = generate(Style::Aurora, 32, 24, 7, Rgb::new(0xC8, 0x6A, 0x2E));
    let cool = generate(Style::Aurora, 32, 24, 7, Rgb::new(0x2E, 0x6A, 0xC8));
    assert_ne!(warm, cool);
}

#[test]
fn stays_dark_enough_for_white_text() {
    for style in Style::ALL {
        let image = generate(style, 160, 100, DEFAULT_SEED, base());
        let luma =
            palette::average_luma(&image.pixels, image.width, image.height, 1)
                .expect("样本非空");
        assert!(
            luma < 0.25,
            "{} 平均亮度 {luma:.3} 偏高，白色状态栏会看不清",
            style.name()
        );
    }
}

#[test]
fn is_not_flat() {
    for style in Style::ALL {
        let image = generate(style, 160, 100, DEFAULT_SEED, base());
        let mut colors = std::collections::HashSet::new();
        for px in image.pixels.chunks_exact(4) {
            colors.insert([px[0], px[1], px[2]]);
        }
        assert!(
            colors.len() > 50,
            "{} 只有 {} 种颜色，看起来是一片纯色",
            style.name(),
            colors.len()
        );
    }
}

#[test]
fn zero_size_is_empty() {
    for style in Style::ALL {
        let image = generate(style, 0, 0, DEFAULT_SEED, base());
        assert!(image.pixels.is_empty());
    }
}

#[test]
fn oversize_is_clamped() {
    let image = generate(Style::Mist, MAX_SIDE + 100, 8, DEFAULT_SEED, base());
    assert_eq!(image.width, MAX_SIDE);
}

#[test]
fn style_names_roundtrip() {
    for style in Style::ALL {
        assert_eq!(Style::parse(style.name()), Some(style));
        assert_eq!(Style::parse(&style.name().to_uppercase()), Some(style));
    }
    assert_eq!(Style::parse("  Aurora "), Some(Style::Aurora));
    assert_eq!(Style::parse("rainbow"), None);
}
