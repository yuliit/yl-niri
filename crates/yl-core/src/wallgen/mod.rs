//! 程序化壁纸：用纯算术画出简约风格壁纸。
//!
//! 与 `raster` 一样只做算术：不读盘、不碰 Wayland，因此可以在任何平台单测。
//! `yld` 把结果留在内存里直接铺上；`yl wall generate` 复用同一条链路，额外
//! 把结果编码成 PNG 落盘，方便用户挑一张留着用。
//!
//! 设计取向是「安静」：低饱和、少元素、没有贴图。桌面背景不能抢内容，所以
//! 每种风格都由少数几个颜色与平滑函数构成，靠大范围渐变出层次，最后叠一层
//! 极轻的抖动噪点把 8 位渐变的色阶打散。
//!
//! 结果只由 `(风格, 尺寸, seed, 基准色)` 决定：同一组输入在任何机器上都得到
//! 同一张图。这让「换个 seed 再来一张」可复现，也让测试能逐字节断言。

use serde::{Deserialize, Serialize};

use crate::color::Rgb;
use crate::png::Image;

use aurora::aurora;
use blocks::blocks;
use deep_sea::deep_sea;
use dune::dune;
use dusk::dusk;
use grid::grid;
use mist_forest::mist_forest;
use river_night::river_night;
use winter::winter;

/// 守护兜底时使用的种子。
///
/// 固定值保证每次启动画出的都是同一张图——桌面不该因为重启一次就换个样子。
/// 想看别的花样就换 seed：`yl wall generate --seed 42`。
pub const DEFAULT_SEED: u64 = 0x1A_2B_3C_4D;
/// 单边像素上限。
///
/// 再大也不会更清晰，只会把生成时间与内存按平方放大，顺手挡住手滑传入的
/// 天文数字尺寸。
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
    /// 网格：极细的经纬线加一枚柔光，秩序感最强。
    Grid,
    /// 色块：几块不等分的矩形拼贴，每块内部有轻微对角渐变。
    Blocks,
    /// 沙丘：几层缓慢起伏的色带。
    Dune,
    /// 雾林：夜色里几重松影一层层隐进雾中，最安静的一张。
    Mist,
    /// 深海：光柱从水面斜插下来，鲨鱼横着游过，鱼群穿过光柱，水底压着岩层。
    DeepSea,
    /// 月夜河流：月亮挂在远山之上，河流从山口流下来，两岸是树影。
    RiverNight,

    /// 冬日小镇：2D 横版游戏的取景——两道山脊压在天边，山脚铺开一片雪原，
    /// 一条小溪从山口蜿蜒到画面底边，把小镇分成左右两岸；岸上散着几栋压雪的
    /// 房子，小路从底边绕上来，在溪上架一小段木桥。
    Winter,
}
impl Style {
    /// 全部风格，供命令行列出可选值。
    pub const ALL: [Style; 9] = [
        Style::Aurora,
        Style::Dusk,
        Style::Grid,
        Style::Blocks,
        Style::Dune,
        Style::Mist,
        Style::DeepSea,
        Style::RiverNight,
        Style::Winter,
    ];

    /// 配置与命令行里使用的字面量。
    pub fn name(self) -> &'static str {
        match self {
            Style::Aurora => "aurora",
            Style::Dusk => "dusk",
            Style::Grid => "grid",
            Style::Blocks => "blocks",
            Style::Dune => "dune",
            Style::Mist => "mist",
            Style::DeepSea => "deepsea",
            Style::RiverNight => "rivernight",
            Style::Winter => "winter",
        }
    }

    /// 壁纸菜单与状态栏上显示的中文名。
    pub fn label(self) -> &'static str {
        match self {
            Style::Aurora => "极光",
            Style::Dusk => "暮色",
            Style::Grid => "网格",
            Style::Blocks => "色块",
            Style::Dune => "沙丘",
            Style::Mist => "雾林",
            Style::DeepSea => "深海",
            Style::RiverNight => "月夜河流",
            Style::Winter => "冬日小镇",
        }
    }

    /// 解析字面量，大小写不敏感。
    pub fn parse(text: &str) -> Option<Self> {
        let lower = text.trim().to_ascii_lowercase();
        Style::ALL.into_iter().find(|style| style.name() == lower)
    }
}
/// 生成一张壁纸。
///
/// `base` 是基准色（一般取主题种子色），只有色相被用上：整套配色都由它的
/// 色相按固定角度旋转得到，因此生成的壁纸和桌面主题是一家的。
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
        Style::Grid => grid(&mut image, hue, seed),
        Style::Blocks => blocks(&mut image, hue, seed),
        Style::Dune => dune(&mut image, hue, seed),
        Style::Mist => mist_forest(&mut image, hue, seed),
        Style::DeepSea => deep_sea(&mut image, hue, seed),
        Style::RiverNight => river_night(&mut image, hue, seed),
        Style::Winter => winter(&mut image, hue, seed),
    }
    image
}

mod aurora;
mod blocks;
mod common;
mod deep_sea;
mod dune;
mod dusk;
mod grid;
mod mist_forest;
mod river_night;
mod winter;

#[cfg(test)]
mod tests;
