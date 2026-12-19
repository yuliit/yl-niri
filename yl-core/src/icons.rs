//! 应用图标查找与解码：把 `.desktop` 的 `Icon` 字段变成可直接绘制的位图。
//!
//! 优先用 PNG：绝大多数图标主题都会为常用尺寸准备一份，解码后直接缩放，
//! 不启动任何进程。主题只给了矢量图时（Arch 上多数包只装 `scalable/apps`
//! 下的 SVG），退一步用 `rsvg-convert` 光栅化一次——结果进缓存，同一个应用
//! 整个生命周期只付一次进程启动的代价。两者都拿不到时返回 `None`，调用方
//! 退回文字，不会出现空白胶囊。
//!
//! 查找顺序按 XDG 图标主题规范简化而来：用户图标目录在前、系统目录在后，
//! 每个目录里先 `hicolor`（应用自带的图标都放这儿）再其它主题；尺寸挑离
//! 目标最近的一档，避免拿 256px 的图缩到 16px 白白多算几十毫秒。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::desktop;
use crate::paths;
use crate::png::{self, Image};

/// 候选图标尺寸：从最常用的 48 开始，按「够用就好」排列。
const SIZES: [u32; 6] = [48, 64, 32, 128, 96, 256];

/// 按 `app_id` 缓存解码结果。
///
/// 状态栏每秒可能重绘，但图标只在窗口列表变化时才会被问到，所以缓存一次
/// 就够；`None` 也缓存，避免同一个没有图标的窗口反复扫目录。
pub struct Cache {
    size: u32,
    map: HashMap<String, Option<Image>>,
}

impl Cache {
    /// 建一个按 `size × size` 输出图标的缓存。
    pub fn new(size: u32) -> Self {
        Self {
            size,
            map: HashMap::new(),
        }
    }

    /// 取一个应用的图标；没装图标主题或解码失败时返回 `None`。
    pub fn image(&mut self, app_id: &str) -> Option<&Image> {
        let size = self.size;
        self.map
            .entry(app_id.to_string())
            .or_insert_with(|| load(app_id, size))
            .as_ref()
    }

    /// 批量取图标，顺序与输入一致；调用方换窗口列表时取一次即可。
    pub fn images(&mut self, app_ids: &[String]) -> Vec<Option<Image>> {
        app_ids
            .iter()
            .map(|app_id| self.image(app_id).cloned())
            .collect()
    }
}

/// 读文件 → 解码 → 缩放到目标尺寸。
fn load(app_id: &str, size: u32) -> Option<Image> {
    let name = icon_name(app_id);
    match find(&name, "png") {
        Some(path) => {
            let bytes = std::fs::read(path).ok()?;
            let image = png::decode(&bytes).ok()?;
            Some(scale(&image, size))
        }
        None => {
            // 没有 PNG 时用矢量图光栅化：结果同样进缓存，不会反复起进程。
            let path = find(&name, "svg")?;
            rasterize(&path, size)
        }
    }
}

/// 用 `rsvg-convert` 把 SVG 光栅化到 `size × size`。
///
/// 只在这条路径上起进程，且每个应用只走一次；没装 librsvg 时返回 `None`，
/// 调用方退回首字母头像。
fn rasterize(path: &Path, size: u32) -> Option<Image> {
    let output = std::process::Command::new("rsvg-convert")
        .arg("-w")
        .arg(size.to_string())
        .arg("-h")
        .arg(size.to_string())
        .arg("--keep-aspect-ratio")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    png::decode(&output.stdout).ok()
}

/// 把窗口的 `app_id` 翻译成 `.desktop` 里的 `Icon` 名。
///
/// 找不到对应条目时直接把 `app_id` 当图标名试一次——不少程序（含本项目
/// 自己）安装的图标就叫 `yl-term.png`，正好与 `app_id` 同名。
pub fn icon_name(app_id: &str) -> String {
    let key = app_id.to_lowercase();
    if let Some(name) = index().get(&key) {
        return name.clone();
    }
    // 有的 `app_id` 带反域名前缀（`org.gnome.Nautilus`），条目却叫
    // `nautilus`，取最后一段再试一次。
    if let Some(tail) = key.rsplit('.').next() {
        if let Some(name) = index().get(tail) {
            return name.clone();
        }
    }
    app_id.to_string()
}

/// 该应用是否是终端：没有图标时，调用方改画 `>_` 字形而不是首字母头像。
///
/// 只看 `app_id` 里的关键词，不查图标主题——正因为查不到图标才需要这条规则。
/// 项目自己的 `yl-term` 没有 `.desktop` 条目，没有它就只能退成一个字。
pub fn is_terminal(app_id: &str) -> bool {
    const NEEDLES: [&str; 8] = [
        "term",
        "console",
        "alacritty",
        "kitty",
        "foot",
        "wezterm",
        "konsole",
        "xterm",
    ];
    let key = app_id.to_lowercase();
    NEEDLES.iter().any(|needle| key.contains(needle))
}

/// 套件组件的内置图标名。
///
/// 图标主题里不一定有 `audio-player`、`video-player` 这类名字，查不到时窗口
/// 胶囊会退成一个「Y」字，看着像未知应用。套件自己的组件改用自绘图标：
/// 不依赖图标主题，任何机器上都画得出来，形状也能一眼对应到功能。
///
/// 入参既可以是窗口的 `app_id`（如 `yl-music`），也可以是启动器条目的文件名
/// 主干（如 `yl-calendar`）——两者对套件组件是同一套命名。
pub fn builtin(app_id: &str) -> Option<&'static str> {
    const TABLE: [(&str, &str); 14] = [
        ("yl-launcher", "launcher"),
        ("yl-term", "terminal"),
        ("yl-files", "files"),
        ("yl-note", "note"),
        ("yl-pic", "pic"),
        ("yl-music", "music"),
        ("yl-video", "video"),
        ("yl-settings", "settings"),
        ("yl-monitor", "monitor"),
        ("yl-calendar", "calendar"),
        ("yl-clipboard", "clipboard"),
        ("yl-quick", "quick"),
        ("yl-lock", "lock"),
        ("yl-record", "record"),
    ];
    let key = app_id.to_lowercase();
    TABLE
        .iter()
        .find(|(id, _)| *id == key)
        .map(|(_, name)| *name)
}

/// `.desktop` 索引：文件名主干、应用名（都转小写）到 `Icon` 的映射。
///
/// 进程内只扫一次。状态栏和启动器各持一份也无所谓：这个索引只在第一次
/// 需要图标时构建，之后都是内存查表。
fn index() -> &'static HashMap<String, String> {
    static INDEX: OnceLock<HashMap<String, String>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut map = HashMap::new();
        for entry in desktop::installed() {
            if entry.icon.is_empty() {
                continue;
            }
            if let Some(stem) =
                entry.source.file_stem().and_then(|s| s.to_str())
            {
                map.entry(stem.to_lowercase())
                    .or_insert_with(|| entry.icon.clone());
            }
            map.entry(entry.name.to_lowercase())
                .or_insert_with(|| entry.icon.clone());
        }
        map
    })
}

/// 按图标名找到一份指定扩展名的文件。
///
/// `ext` 取 `"png"` 或 `"svg"`。先按尺寸目录找位图，再找 `scalable/apps`
/// 下的矢量图——矢量的查找放在最后，是因为它要起进程光栅化。
pub fn find(icon: &str, ext: &str) -> Option<PathBuf> {
    if icon.is_empty() {
        return None;
    }
    // `Icon` 允许直接写绝对路径（常见于用户自建的条目）。
    if icon.starts_with('/') {
        let path = Path::new(icon);
        if !path.is_file() {
            return None;
        }
        let matches = path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case(ext));
        return matches.then(|| path.to_path_buf());
    }
    let file = format!("{}.{ext}", icon.trim_end_matches(&format!(".{ext}")));

    for root in icon_dirs() {
        for theme in themes(&root) {
            if ext == "png" {
                for size in SIZES {
                    for folder in
                        [format!("{size}x{size}/apps"), format!("{size}/apps")]
                    {
                        let path = theme.join(&folder).join(&file);
                        if path.is_file() {
                            return Some(path);
                        }
                    }
                }
            } else {
                let path = theme.join("scalable/apps").join(&file);
                if path.is_file() {
                    return Some(path);
                }
            }
            // 少数主题不按尺寸分目录，图标直接放在主题下的 `apps/`。
            let path = theme.join("apps").join(&file);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    // 老程序把图标直接扔进 `pixmaps`，不在任何主题目录里。
    for dir in pixmap_dirs() {
        let path = dir.join(&file);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// 用户图标目录在前、系统目录在后。
fn icon_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![paths::data_home().join("icons")];
    for base in paths::data_dirs() {
        dirs.push(base.join("icons"));
    }
    dirs
}

fn pixmap_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![paths::data_home().join("pixmaps")];
    for base in paths::data_dirs() {
        dirs.push(base.join("pixmaps"));
    }
    dirs
}

/// 列出图标根目录下的主题，`hicolor` 排在最前。
fn themes(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut themes: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    themes.sort_by_key(|path| {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        (u8::from(name != "hicolor"), name.to_string())
    });
    themes
}

/// 面积平均缩放到 `size × size`。
///
/// 先按透明度加权再平均颜色：直接平均非预乘的 RGB，透明像素里那点无意义
/// 的颜色会被混进来，图标边缘就会出现一圈脏色。
fn scale(image: &Image, size: u32) -> Image {
    if image.width == size && image.height == size {
        return image.clone();
    }
    if size == 0 || image.width == 0 || image.height == 0 {
        return Image {
            width: 0,
            height: 0,
            pixels: Vec::new(),
        };
    }
    let mut pixels = vec![0u8; (size as usize) * (size as usize) * 4];
    let sx = f64::from(image.width) / f64::from(size);
    let sy = f64::from(image.height) / f64::from(size);
    for y in 0..size {
        let y0 = (f64::from(y) * sy).floor() as u32;
        let y1 = (((f64::from(y) + 1.0) * sy).ceil() as u32)
            .min(image.height)
            .max(y0 + 1);
        for x in 0..size {
            let x0 = (f64::from(x) * sx).floor() as u32;
            let x1 = (((f64::from(x) + 1.0) * sx).ceil() as u32)
                .min(image.width)
                .max(x0 + 1);
            let (mut r, mut g, mut b, mut a, mut weight) =
                (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
            for sy_ in y0..y1 {
                for sx_ in x0..x1 {
                    let pixel = image.pixel(sx_, sy_);
                    let alpha = f64::from(pixel[3]);
                    r += f64::from(pixel[0]) * alpha;
                    g += f64::from(pixel[1]) * alpha;
                    b += f64::from(pixel[2]) * alpha;
                    a += alpha;
                    weight += 1.0;
                }
            }
            let at = ((y as usize * size as usize) + x as usize) * 4;
            if a > 0.0 && weight > 0.0 {
                pixels[at] = (r / a).round() as u8;
                pixels[at + 1] = (g / a).round() as u8;
                pixels[at + 2] = (b / a).round() as u8;
            }
            pixels[at + 3] = (a / weight).round() as u8;
        }
    }
    Image {
        width: size,
        height: size,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(color: [u8; 4], width: u32, height: u32) -> Image {
        let mut pixels = Vec::new();
        for _ in 0..width * height {
            pixels.extend_from_slice(&color);
        }
        Image {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn suite_components_map_to_builtin_glyphs() {
        // 套件组件的 `.desktop` 文件名主干就是窗口的 `app_id`，两个入口都得
        // 命中同一张表，否则启动器里有图标、状态栏里还是「Y」。
        for (app_id, glyph) in [
            ("yl-launcher", "launcher"),
            ("yl-term", "terminal"),
            ("yl-files", "files"),
            ("yl-note", "note"),
            ("yl-pic", "pic"),
            ("yl-music", "music"),
            ("yl-video", "video"),
            ("yl-settings", "settings"),
            ("yl-monitor", "monitor"),
            ("yl-calendar", "calendar"),
            ("yl-clipboard", "clipboard"),
            ("yl-quick", "quick"),
            ("yl-lock", "lock"),
            ("yl-record", "record"),
        ] {
            assert_eq!(builtin(app_id), Some(glyph), "{app_id} 没有内置图标");
        }
        assert_eq!(builtin("code"), None);
        assert_eq!(builtin("org.gnome.Nautilus"), None);
    }

    #[test]
    fn scaling_keeps_colour_and_alpha() {
        let image = solid([200, 40, 10, 255], 48, 48);
        let small = scale(&image, 16);
        assert_eq!((small.width, small.height), (16, 16));
        let pixel = small.pixel(8, 8);
        assert_eq!(&pixel[..3], &[200, 40, 10]);
        assert_eq!(pixel[3], 255);
    }

    #[test]
    fn scaling_ignores_colour_of_transparent_pixels() {
        let mut image = solid([0, 0, 0, 0], 2, 2);
        // 只有一个像素不透明，缩到 1px 后颜色应当来自它，而不是四像素平均。
        image.pixels[0..4].copy_from_slice(&[255, 128, 0, 255]);
        let small = scale(&image, 1);
        let pixel = small.pixel(0, 0);
        assert_eq!(&pixel[..3], &[255, 128, 0]);
        assert!(pixel[3] > 50 && pixel[3] < 80);
    }

    #[test]
    fn same_size_is_returned_untouched() {
        let image = solid([1, 2, 3, 4], 16, 16);
        assert_eq!(scale(&image, 16), image);
    }

    #[test]
    fn icon_name_falls_back_to_app_id() {
        // 未安装的 app_id 原样返回，交给 `find` 直接按名字找 PNG。
        assert_eq!(
            icon_name("com.example.NotInstalled"),
            "com.example.NotInstalled"
        );
    }

    #[test]
    fn empty_icon_name_finds_nothing() {
        assert!(find("", "png").is_none());
        assert!(find("", "svg").is_none());
    }

    #[test]
    fn terminal_apps_are_recognized_by_app_id() {
        // 本项目自己的终端没有 `.desktop` 条目，只能靠 app_id 判定。
        assert!(is_terminal("yl-term"));
        assert!(is_terminal("Alacritty"));
        assert!(is_terminal("org.gnome.Console"));
        assert!(!is_terminal("firefox"));
        assert!(!is_terminal(""));
    }

    #[test]
    fn absolute_path_must_match_extension() {
        // 绝对路径直接返回文件本身，但扩展名不符时不能拿去当 PNG 解码。
        let dir = std::env::temp_dir();
        let png_path = dir.join("yl-icons-test.png");
        std::fs::write(&png_path, b"not really png").unwrap();
        assert_eq!(
            find(png_path.to_str().unwrap(), "png"),
            Some(png_path.clone())
        );
        assert!(find(png_path.to_str().unwrap(), "svg").is_none());
        let _ = std::fs::remove_file(&png_path);
    }
}
