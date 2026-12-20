//! 静态壁纸轮播的纯逻辑：枚举、筛选、挑下一张。
//!
//! 定时器本身在 `yld`（需要单调时钟），这里只负责「给定当前状态，下一张该是
//! 谁」。这样轮播规则可以完全离线单测——尤其是「随机模式不许连续两张相同」
//! 这种容易写错的边界。
//!
//! 明确不做视频壁纸：常驻解码会吃掉一个核与显存带宽，与「静止时 CPU ≈ 0」
//! 的目标直接冲突。轮播只换静态图，切换动画由合成器侧的淡入完成。

use std::path::{Path, PathBuf};

use crate::config::RotateOrder;

/// 允许作为壁纸的扩展名。
///
/// 只收静态位图。`gif` 只取首帧：逐帧解码会持续占用一个核，与「静止时
/// CPU ≈ 0」的目标直接冲突，动画播放明确不做。
pub const SUPPORTED_EXTENSIONS: &[&str] =
    &["png", "jpg", "jpeg", "webp", "gif", "bmp"];

/// 解码器当前真正能读的扩展名。
///
/// 与 [`SUPPORTED_EXTENSIONS`] 分开维护：前者回答「目录里算不算壁纸」，后者
/// 回答「`yld` 能不能画出来」。两边现在是同一份清单——PNG 走内置解码器（无
/// 第三方依赖、只支持 RGBA8），其余格式交给 `image` 解码后再统一成 RGBA8；
/// `gif` 只解首帧，轮播里它和别的静态图没有区别。
pub const DECODABLE_EXTENSIONS: &[&str] =
    &["png", "jpg", "jpeg", "webp", "gif", "bmp"];

/// 是否 PNG：这条路径走内置解码器，不必启动通用解码器。
pub fn is_png(path: &Path) -> bool {
    matches_extension(path, &["png"])
}

/// 扩展名是否属于壁纸，大小写不敏感。
pub fn is_supported(path: &Path) -> bool {
    matches_extension(path, SUPPORTED_EXTENSIONS)
}

/// 是否属于当前解码器能处理的格式。
pub fn is_decodable(path: &Path) -> bool {
    matches_extension(path, DECODABLE_EXTENSIONS)
}

fn matches_extension(path: &Path, allowed: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| {
            let lower = ext.to_ascii_lowercase();
            allowed.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

/// 目录里所有受支持的图片，按路径升序。
///
/// 排序不是可有可无的：`read_dir` 的顺序依赖文件系统，不排序会让
/// 「按文件名轮播」在不同机器上表现不一致，也让测试无法稳定断言。
pub fn list_images(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut images: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_supported(path))
        .collect();
    images.sort();
    images
}

/// 挑出下一张壁纸。
///
/// 规则：
/// - 空列表 → `None`（调用方应保留当前壁纸而不是清空）；
/// - 只有一张 → 永远是它，不做无意义的「切换」；
/// - `Name` → 循环顺序前进，当前项不在列表里时从第一张开始（用户删掉了
///   正在用的图，或刚换了目录）；
/// - `Random` → 随机挑，但保证与当前不同，否则会出现「点了下一张却没变化」
///   的观感 bug。
///
/// `seed` 由调用方按时间提供；同一 seed 必然得到同一结果，便于复现。
pub fn pick_next(
    images: &[PathBuf],
    current: Option<&Path>,
    order: RotateOrder,
    seed: u64,
) -> Option<PathBuf> {
    match images.len() {
        0 => None,
        1 => Some(images[0].clone()),
        len => {
            let current_index = current
                .and_then(|path| images.iter().position(|item| item == path));
            match order {
                RotateOrder::Name => {
                    let next = match current_index {
                        Some(index) => (index + 1) % len,
                        None => 0,
                    };
                    Some(images[next].clone())
                }
                RotateOrder::Random => {
                    let base = (random_u64(seed) % len as u64) as usize;
                    let index = match current_index {
                        Some(current) if base == current => (base + 1) % len,
                        _ => base,
                    };
                    Some(images[index].clone())
                }
            }
        }
    }
}

/// xorshift64*：一个够用的确定性伪随机。
///
/// 不引入 `rand` 只是为了挑壁纸不值得多一个依赖；这个生成器周期足够长、
/// 分布够均匀，且完全可复现（同 seed 同结果），测试里可以直接断言。
fn random_u64(seed: u64) -> u64 {
    // seed 为 0 时 xorshift 会永远停在 0，必须替换成非零常量。
    let mut state = if seed == 0 {
        0x9E37_79B9_7F4A_7C15
    } else {
        seed
    };
    state ^= state >> 12;
    state ^= state << 25;
    state ^= state >> 27;
    state.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn extension_matching_is_case_insensitive() {
        assert!(is_supported(Path::new("/a/b.PNG")));
        assert!(is_supported(Path::new("/a/b.jpeg")));
        assert!(is_supported(Path::new("/a/b.WebP")));
        assert!(!is_supported(Path::new("/a/b.mp4")), "视频壁纸明确不做");
        assert!(!is_supported(Path::new("/a/b")));
        assert!(!is_supported(Path::new("/a/b.")));
    }

    #[test]
    fn decodable_is_a_subset_of_supported() {
        assert!(is_decodable(Path::new("/a/b.PNG")));
        assert!(is_decodable(Path::new("/a/b.jpg")));
        assert!(is_decodable(Path::new("/a/b.JPEG")));
        assert!(is_decodable(Path::new("/a/b.webp")));
        assert!(!is_decodable(Path::new("/a/b.mp4")), "视频壁纸明确不做");
        assert!(!is_decodable(Path::new("/a/b")));
        assert!(is_png(Path::new("/a/b.png")));
        assert!(!is_png(Path::new("/a/b.jpg")));
        for extension in DECODABLE_EXTENSIONS {
            assert!(
                SUPPORTED_EXTENSIONS.contains(extension),
                "{extension} 必须同时属于壁纸扩展名"
            );
        }
    }

    #[test]
    fn empty_list_returns_none() {
        assert_eq!(pick_next(&[], None, RotateOrder::Name, 1), None);
    }

    #[test]
    fn single_image_always_returns_itself() {
        let images = paths(&["/w/only.png"]);
        assert_eq!(
            pick_next(&images, None, RotateOrder::Name, 1),
            Some(PathBuf::from("/w/only.png"))
        );
    }

    #[test]
    fn name_order_advances_and_wraps() {
        let images = paths(&["/w/a.png", "/w/b.png", "/w/c.png"]);
        assert_eq!(
            pick_next(
                &images,
                Some(Path::new("/w/a.png")),
                RotateOrder::Name,
                0
            ),
            Some(PathBuf::from("/w/b.png"))
        );
        assert_eq!(
            pick_next(
                &images,
                Some(Path::new("/w/c.png")),
                RotateOrder::Name,
                0
            ),
            Some(PathBuf::from("/w/a.png")),
            "最后一张要回到第一张"
        );
    }

    #[test]
    fn name_order_starts_over_when_current_is_gone() {
        let images = paths(&["/w/a.png", "/w/b.png"]);
        assert_eq!(
            pick_next(
                &images,
                Some(Path::new("/w/deleted.png")),
                RotateOrder::Name,
                0
            ),
            Some(PathBuf::from("/w/a.png"))
        );
    }

    #[test]
    fn random_order_never_repeats_current() {
        let images = paths(&["/w/a.png", "/w/b.png", "/w/c.png"]);
        for seed in 0..200u64 {
            let current = Path::new("/w/b.png");
            let next =
                pick_next(&images, Some(current), RotateOrder::Random, seed)
                    .unwrap();
            assert_ne!(
                next,
                PathBuf::from(current),
                "seed {seed} 挑到了同一张"
            );
        }
    }

    #[test]
    fn random_order_is_deterministic_for_same_seed() {
        let images = paths(&["/w/a.png", "/w/b.png", "/w/c.png"]);
        let first = pick_next(&images, None, RotateOrder::Random, 42);
        let second = pick_next(&images, None, RotateOrder::Random, 42);
        assert_eq!(first, second);
    }

    #[test]
    fn random_seed_zero_is_handled() {
        let images = paths(&["/w/a.png", "/w/b.png"]);
        assert!(pick_next(&images, None, RotateOrder::Random, 0).is_some());
    }

    #[test]
    fn missing_directory_yields_empty_list() {
        assert!(list_images(Path::new("/definitely/not/here")).is_empty());
    }

    #[test]
    fn list_images_sorts_and_filters() {
        let dir = std::env::temp_dir().join("yl_wallpaper_list_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["b.png", "a.jpg", "note.txt", "c.mp4"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let images = list_images(&dir);
        let names: Vec<String> = images
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, ["a.jpg", "b.png"], "只保留图片且按名字升序");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
