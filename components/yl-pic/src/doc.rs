//! 图像文档：源像素、非破坏性参数、裁剪框与撤销栈。
//!
//! 文档只保存「原图 + 参数」，任何时刻的显示结果都由 [`Document::rebuild`]
//! 重新派生。这样撤销栈里只放参数快照，内存占用与图像尺寸无关。

use std::path::{Path, PathBuf};

use yl_core::paths;
use yl_core::png::{self, Image};

use crate::adjust::{self, Adjust};

/// 裁剪框，单位是源图像素。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Crop {
    /// 与图像求交，越界部分被裁掉；结果为空时返回 `None`。
    pub fn clamped(self, width: u32, height: u32) -> Option<Crop> {
        let x = self.x.min(width);
        let y = self.y.min(height);
        let w = self.w.min(width - x);
        let h = self.h.min(height - y);
        if w == 0 || h == 0 {
            None
        } else {
            Some(Crop { x, y, w, h })
        }
    }
}

/// 撤销栈里的一步：只记录参数，不记录像素。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Snapshot {
    adjust: Adjust,
    crop: Option<Crop>,
}

/// 撤销栈深度上限，超出后丢弃最旧的一步。
pub const MAX_UNDO: usize = 64;

/// 新建空白文档的尺寸。
pub const BLANK_WIDTH: u32 = 960;
pub const BLANK_HEIGHT: u32 = 600;

/// 一张正在编辑的图片。
pub struct Document {
    pub source: Image,
    pub preview: Image,
    pub path: Option<PathBuf>,
    pub adjust: Adjust,
    pub crop: Option<Crop>,
    pub dirty: bool,
    pub message: Option<String>,
    /// 本次会话的导出落点；原图永远不会被覆盖。
    export_path: Option<PathBuf>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl Document {
    /// 新建一张白底空白图，尺寸为 [`BLANK_WIDTH`] × [`BLANK_HEIGHT`]。
    pub fn blank() -> Self {
        let source = Image {
            width: BLANK_WIDTH,
            height: BLANK_HEIGHT,
            pixels: vec![255; (BLANK_WIDTH * BLANK_HEIGHT * 4) as usize],
        };
        Self {
            preview: source.clone(),
            source,
            path: None,
            adjust: Adjust::default(),
            crop: None,
            dirty: false,
            message: None,
            export_path: None,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// 从 PNG 文件打开。文件不存在、不是 PNG 或结构损坏都返回可读的错误。
    pub fn open(path: &Path) -> Result<Self, String> {
        let bytes =
            std::fs::read(path).map_err(|err| format!("读取失败：{err}"))?;
        let source = png::decode(&bytes).map_err(|err| err.to_string())?;
        Ok(Self {
            preview: source.clone(),
            source,
            path: Some(path.to_path_buf()),
            adjust: Adjust::default(),
            crop: None,
            dirty: false,
            message: None,
            export_path: None,
            undo: Vec::new(),
            redo: Vec::new(),
        })
    }

    /// 显示用的标题：文件名或「未命名」。
    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("未命名")
            .to_string()
    }

    /// 源图像尺寸。
    pub fn source_size(&self) -> (u32, u32) {
        (self.source.width, self.source.height)
    }

    /// 当前预览尺寸（已考虑裁剪）。
    pub fn preview_size(&self) -> (u32, u32) {
        (self.preview.width, self.preview.height)
    }

    /// 是否可以撤销。
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// 是否可以重做。
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// 替换调整参数；与当前值相同时不产生撤销点。
    pub fn set_adjust(&mut self, adjust: Adjust) {
        let adjust = adjust.clamped();
        if adjust == self.adjust {
            return;
        }
        self.push_history();
        self.adjust = adjust;
        self.rebuild();
    }

    /// 拖动中的临时预览：只重算像素，不压撤销点。
    ///
    /// 拖动时每一帧都压一次撤销点，撤销栈会被中间值塞满，整条拖动也没法一次
    /// 撤回；所以拖动期间走这条路径，松手再用 [`Self::commit_adjust`] 记一步。
    pub fn preview_adjust(&mut self, adjust: Adjust) {
        self.adjust = adjust.clamped();
        self.rebuild();
    }

    /// 提交一次调整，撤销点记成拖动开始前的 `origin`。
    ///
    /// 拖动过程中预览已经把 `adjust` 改过很多次了，直接走 [`Self::set_adjust`]
    /// 要么重复压栈、要么因为「值没变」而一步都不记；这里显式把撤销点钉在
    /// 起点，整条拖动在撤销栈里始终只是一步。
    pub fn commit_adjust(&mut self, adjust: Adjust, origin: Adjust) {
        let adjust = adjust.clamped();
        if adjust == origin {
            self.adjust = origin;
            self.rebuild();
            return;
        }
        self.adjust = origin;
        self.push_history();
        self.adjust = adjust;
        self.rebuild();
    }

    /// 设置裁剪框。传入的框会先与源图像求交。
    pub fn set_crop(&mut self, crop: Option<Crop>) {
        let crop = crop.and_then(|area| {
            area.clamped(self.source.width, self.source.height)
        });
        if crop == self.crop {
            return;
        }
        self.push_history();
        self.crop = crop;
        self.rebuild();
    }

    /// 撤销一步，返回是否真的撤销了。
    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.apply_snapshot(previous);
        true
    }

    /// 重做一步，返回是否真的重做了。
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.apply_snapshot(next);
        true
    }

    /// 把参数重置为原图状态，同时保留撤销点。
    pub fn reset(&mut self) {
        if self.adjust.is_identity() && self.crop.is_none() {
            return;
        }
        self.push_history();
        self.adjust = Adjust::default();
        self.crop = None;
        self.rebuild();
    }

    /// 导出当前预览为 PNG 字节，不落盘。
    pub fn encode(&self) -> Vec<u8> {
        png::encode(&self.preview)
    }

    /// 导出当前预览。原图不动，落点按优先级取：本次已用的导出路径、原图旁边的
    /// `<名>-yl.png`、`~/Pictures/yl-pic-<时间戳>.png`。
    pub fn save(&mut self) -> Result<PathBuf, String> {
        let target = match (&self.export_path, &self.path) {
            (Some(path), _) => path.clone(),
            (None, Some(path)) => derived_target(path),
            (None, None) => default_target(),
        };
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("创建目录失败：{err}"))?;
        }
        let bytes = self.encode();
        std::fs::write(&target, &bytes)
            .map_err(|err| format!("写入失败：{err}"))?;
        self.export_path = Some(target.clone());
        self.dirty = false;
        self.message = Some(format!("已导出 {}", target.display()));
        Ok(target)
    }

    /// 按当前参数重算预览。调整参数为恒等时只做裁剪拷贝。
    fn rebuild(&mut self) {
        let base = match self.crop.and_then(|area| {
            area.clamped(self.source.width, self.source.height)
        }) {
            Some(area) => crop(&self.source, area),
            None => self.source.clone(),
        };
        self.preview = adjust::apply(&base, &self.adjust);
        self.dirty = !self.adjust.is_identity() || self.crop.is_some();
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            adjust: self.adjust,
            crop: self.crop,
        }
    }

    fn apply_snapshot(&mut self, snapshot: Snapshot) {
        self.adjust = snapshot.adjust;
        self.crop = snapshot.crop;
        self.rebuild();
    }

    fn push_history(&mut self) {
        self.undo.push(self.snapshot());
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
}

/// 从源图像取一个子矩形，调用方需保证 `area` 已在范围内。
fn crop(image: &Image, area: Crop) -> Image {
    let mut pixels = Vec::with_capacity((area.w * area.h * 4) as usize);
    for row in 0..area.h {
        let start = ((area.y + row) as usize * image.width as usize
            + area.x as usize)
            * 4;
        pixels.extend_from_slice(
            &image.pixels[start..start + area.w as usize * 4],
        );
    }
    Image {
        width: area.w,
        height: area.h,
        pixels,
    }
}

/// 原图旁边的导出落点：`cat.png` → `cat-yl.png`。
fn derived_target(path: &Path) -> PathBuf {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("image");
    let name = format!("{stem}-yl.png");
    match path.parent() {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

/// 没有原路径时的落盘位置。
fn default_target() -> PathBuf {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    paths::home()
        .join("Pictures")
        .join(format!("yl-pic-{seconds}.png"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(width: u32, height: u32) -> Image {
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&[
                    (x % 256) as u8,
                    (y % 256) as u8,
                    0,
                    255,
                ]);
            }
        }
        Image {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn crop_clamps_out_of_bounds() {
        let area = Crop {
            x: 10,
            y: 10,
            w: 100,
            h: 100,
        };
        let clamped = area.clamped(20, 15).expect("仍应有一块区域");
        assert_eq!(clamped.x, 10);
        assert_eq!(clamped.y, 10);
        assert_eq!(clamped.w, 10);
        assert_eq!(clamped.h, 5);
    }

    #[test]
    fn crop_outside_image_is_none() {
        let area = Crop {
            x: 20,
            y: 0,
            w: 10,
            h: 10,
        };
        assert!(area.clamped(20, 20).is_none());
    }

    #[test]
    fn crop_keeps_pixel_rows() {
        let image = sample(4, 3);
        let out = crop(
            &image,
            Crop {
                x: 1,
                y: 1,
                w: 2,
                h: 2,
            },
        );
        assert_eq!(out.width, 2);
        assert_eq!(out.height, 2);
        assert_eq!(out.pixel(0, 0), image.pixel(1, 1));
        assert_eq!(out.pixel(1, 1), image.pixel(2, 2));
    }

    #[test]
    fn blank_document_is_opaque_white() {
        let doc = Document::blank();
        assert_eq!(doc.preview.pixel(0, 0), [255, 255, 255, 255]);
        assert!(doc.adjust.is_identity());
        assert!(!doc.can_undo());
    }

    #[test]
    fn set_adjust_updates_preview_and_history() {
        let mut doc = Document::blank();
        let adjust = Adjust {
            invert: true,
            ..Adjust::default()
        };
        doc.set_adjust(adjust);
        assert_eq!(doc.preview.pixel(0, 0), [0, 0, 0, 255]);
        assert!(doc.can_undo());
        assert!(doc.dirty);
    }

    #[test]
    fn preview_adjust_does_not_push_history() {
        let mut doc = Document::blank();
        for step in 1..=4 {
            doc.preview_adjust(Adjust {
                brightness: step as f32 * 0.1,
                ..Adjust::default()
            });
            assert!(!doc.can_undo(), "拖动中的预览不该压撤销点");
        }
        // 预览像素已经按最后一步参数重算过，但撤销栈还是空的。
        assert_eq!(doc.adjust.brightness, 0.4);
        assert!(doc.dirty);
    }

    #[test]
    fn commit_adjust_records_one_step_from_the_origin() {
        let mut doc = Document::blank();
        let origin = Adjust::default();
        for step in 1..=4 {
            doc.preview_adjust(Adjust {
                brightness: step as f32 * 0.1,
                ..Adjust::default()
            });
        }
        doc.commit_adjust(
            Adjust {
                brightness: 0.4,
                ..Adjust::default()
            },
            origin,
        );
        assert_eq!(doc.adjust.brightness, 0.4);
        assert!(doc.undo());
        assert_eq!(doc.adjust, origin, "撤销应回到拖动之前");
        assert!(!doc.can_undo());
    }

    #[test]
    fn undo_redo_roundtrip() {
        let mut doc = Document::blank();
        doc.set_adjust(Adjust {
            invert: true,
            ..Adjust::default()
        });
        assert!(doc.undo());
        assert_eq!(doc.adjust, Adjust::default());
        assert_eq!(doc.preview.pixel(0, 0), [255, 255, 255, 255]);
        assert!(doc.can_redo());
        assert!(doc.redo());
        assert_eq!(doc.preview.pixel(0, 0), [0, 0, 0, 255]);
    }

    #[test]
    fn setting_same_adjust_does_not_push_history() {
        let mut doc = Document::blank();
        doc.set_adjust(Adjust::default());
        assert!(!doc.can_undo());
    }

    #[test]
    fn crop_shrinks_preview() {
        let mut doc = Document {
            source: sample(8, 6),
            preview: sample(8, 6),
            path: None,
            adjust: Adjust::default(),
            crop: None,
            dirty: false,
            message: None,
            export_path: None,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        doc.set_crop(Some(Crop {
            x: 2,
            y: 1,
            w: 3,
            h: 4,
        }));
        assert_eq!(doc.preview_size(), (3, 4));
        assert_eq!(doc.preview.pixel(0, 0), doc.source.pixel(2, 1));
    }

    #[test]
    fn undo_history_is_capped() {
        let mut doc = Document::blank();
        for _ in 0..(MAX_UNDO + 8) {
            doc.set_adjust(Adjust {
                brightness: 0.5,
                ..Adjust::default()
            });
            doc.set_adjust(Adjust::default());
        }
        assert_eq!(doc.undo.len(), MAX_UNDO);
    }

    #[test]
    fn open_rejects_missing_file() {
        let path = std::env::temp_dir().join("yl-pic-missing-file-xyz.png");
        assert!(Document::open(&path).is_err());
    }

    #[test]
    fn save_then_reopen_preserves_pixels() {
        let path = std::env::temp_dir().join("yl-pic-roundtrip.png");
        let mut doc = Document::blank();
        doc.set_adjust(Adjust {
            grayscale: true,
            ..Adjust::default()
        });
        doc.path = Some(path.clone());
        let saved = doc.save().expect("保存应成功");
        assert_ne!(saved, path);
        let reopened = Document::open(&saved).expect("应能重新打开");
        assert_eq!(reopened.preview_size(), (BLANK_WIDTH, BLANK_HEIGHT));
        assert_eq!(reopened.preview.pixel(0, 0), doc.preview.pixel(0, 0));
        let _ = std::fs::remove_file(&saved);
    }
}
