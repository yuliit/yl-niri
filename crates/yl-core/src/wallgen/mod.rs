//! 程序化壁纸：纯算术绘制简约风格壁纸。
//!
//! 与 `raster` 同样只做算术：不读盘、不碰 Wayland，任何平台都可单测。

use serde::{Deserialize, Serialize};

use crate::color::Rgb;
use crate::png::Image;

use aurora::aurora;
use beach::beach;
use dune::dune;
use dusk::dusk;
use mist_forest::mist_forest;
use river_night::river_night;

/// 兜底种子：固定值保证每次启动画出同一张图，桌面不会因重启而变样。
pub const DEFAULT_SEED: u64 = 0x1A_2B_3C_4D;
/// 单边像素上限。
pub const MAX_SIDE: u32 = 8192;
/// 内置风格。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// 极光：深色底 + 几团大范围柔光。
    #[default]
    Aurora,
    /// 暮色：自上而下的天光渐变 + 一枚低悬的日晕。
    Dusk,
    /// 沙丘：几层缓慢起伏的色带。
    Dune,
    /// 雾林：夜色中几重松影层层隐入雾里。
    Mist,
    /// 沙滩：俯瞰斜穿画面的海岸线，深水、浪线与泡沫层层推上沙岸；旧配置的
    /// `deepsea` 仍解析为此风格。
    #[serde(alias = "deepsea")]
    Beach,
    /// 月河：月亮悬于远山之上，河谷蜿蜒横贯，水面浮着月光。
    RiverNight,
}
impl Style {
    /// 全部风格，供命令行列出可选值。
    pub const ALL: [Style; 6] = [
        Style::Aurora,
        Style::Dusk,
        Style::Dune,
        Style::Mist,
        Style::Beach,
        Style::RiverNight,
    ];

    /// 配置与命令行里使用的字面量。
    pub fn name(self) -> &'static str {
        match self {
            Style::Aurora => "aurora",
            Style::Dusk => "dusk",
            Style::Dune => "dune",
            Style::Mist => "mist",
            Style::Beach => "beach",
            Style::RiverNight => "rivernight",
        }
    }

    /// 壁纸菜单与状态栏上显示的中文名。
    pub fn label(self) -> &'static str {
        match self {
            Style::Aurora => "极光",
            Style::Dusk => "暮色",
            Style::Dune => "沙丘",
            Style::Mist => "雾林",
            Style::Beach => "沙滩",
            Style::RiverNight => "月河",
        }
    }

    /// 解析字面量，大小写不敏感。
    pub fn parse(text: &str) -> Option<Self> {
        let lower = text.trim().to_ascii_lowercase();
        if lower == "deepsea" {
            return Some(Style::Beach);
        }
        Style::ALL.into_iter().find(|style| style.name() == lower)
    }
}
/// 生成一张壁纸。
pub fn generate(
    style: Style,
    width: u32,
    height: u32,
    seed: u64,
    base: Rgb,
) -> Image {
    let width = width.min(MAX_SIDE);
    let height = height.min(MAX_SIDE);
    let mut image = Image {
        width,
        height,
        pixels: vec![0; width as usize * height as usize * 4],
    };
    if width == 0 || height == 0 {
        return image;
    }

    let hue = base.hsl().h;
    match style {
        Style::Aurora => aurora(&mut image, hue, seed),
        Style::Dusk => dusk(&mut image, hue, seed),
        Style::Dune => dune(&mut image, hue, seed),
        Style::Mist => mist_forest(&mut image, hue, seed),
        Style::Beach => beach(&mut image, hue, seed),
        Style::RiverNight => river_night(&mut image, hue, seed),
    }
    image
}

mod aurora;
mod beach;
mod dune;
mod dusk;
mod mist_forest;
mod primitives;
mod river_night;

#[cfg(test)]
mod tests;
