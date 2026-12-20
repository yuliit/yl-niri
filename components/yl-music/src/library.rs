//! 曲库扫描与播放队列。
//!
//! 只做目录遍历与队列状态机，不读文件内容，因此可在任何平台单测。

use std::path::{Path, PathBuf};

/// 目录扫描的最大深度，避免误扫进挂载点或超深目录。
const MAX_DEPTH: usize = 8;

/// 识别为音频的扩展名。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Wav,
    Mp3,
    Flac,
    Ogg,
    Opus,
    M4a,
}

impl Format {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "wav" => Format::Wav,
            "mp3" => Format::Mp3,
            "flac" => Format::Flac,
            "ogg" => Format::Ogg,
            "opus" => Format::Opus,
            "m4a" => Format::M4a,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Wav => "WAV",
            Format::Mp3 => "MP3",
            Format::Flac => "FLAC",
            Format::Ogg => "OGG",
            Format::Opus => "OPUS",
            Format::M4a => "M4A",
        }
    }

    /// 内置解码器只吃 WAV；其余格式交给 pipewire 解码。
    pub fn is_decodable(self) -> bool {
        matches!(self, Format::Wav)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// 秒；0 表示未知（非 WAV 格式不解析时长）。
    pub duration: f64,
    pub format: Format,
}

impl Track {
    /// 从路径构造：标题取文件名，标签由 [`crate::meta`] 之后补。
    pub fn from_path(path: &Path) -> Option<Self> {
        let format = Format::from_path(path)?;
        let title = path.file_stem()?.to_str()?.to_string();
        Some(Self {
            path: path.to_path_buf(),
            title,
            artist: String::new(),
            album: String::new(),
            duration: 0.0,
            format,
        })
    }

    /// 标题行：有艺人时「艺人 — 曲名」。
    pub fn display(&self) -> String {
        if self.artist.is_empty() {
            self.title.clone()
        } else {
            format!("{} — {}", self.title, self.artist)
        }
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&self.title)
            .to_string()
    }
}

/// 递归扫描曲库根目录，结果按路径排序，保证每次启动顺序一致。
pub fn scan(root: &Path) -> Vec<Track> {
    let mut tracks = Vec::new();
    walk(root, 0, &mut tracks);
    tracks.sort_by(|a, b| a.path.cmp(&b.path));
    tracks
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<Track>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_str().map(|n| n.starts_with('.')).unwrap_or(false) {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            walk(&path, depth + 1, out);
        } else if kind.is_file() {
            if let Some(track) = Track::from_path(&path) {
                out.push(track);
            }
        }
    }
}

/// 循环模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    Off,
    #[default]
    All,
    One,
}

impl Repeat {
    pub fn cycle(self) -> Self {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Repeat::Off => "不循环",
            Repeat::All => "列表循环",
            Repeat::One => "单曲循环",
        }
    }
}

/// 播放队列：曲目表 + 当前下标 + 循环/随机。
pub struct Queue {
    tracks: Vec<Track>,
    index: usize,
    repeat: Repeat,
    shuffle: bool,
    rng: u64,
}

impl Queue {
    pub fn new(tracks: Vec<Track>) -> Self {
        Self {
            tracks,
            index: 0,
            repeat: Repeat::All,
            shuffle: false,
            rng: 0x9E37_79B9_7F4A_7C15,
        }
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn current(&self) -> Option<&Track> {
        self.tracks.get(self.index)
    }

    /// 当前曲目的可变引用，供解码后回填标签与时长的调用方使用。
    pub fn track_mut(&mut self) -> Option<&mut Track> {
        self.tracks.get_mut(self.index)
    }

    pub fn repeat(&self) -> Repeat {
        self.repeat
    }

    pub fn set_repeat(&mut self, repeat: Repeat) {
        self.repeat = repeat;
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn set_shuffle(&mut self, on: bool) {
        self.shuffle = on;
    }

    /// 解码后回填当前曲目的时长；未知时写 0。
    pub fn set_current_duration(&mut self, seconds: f64) {
        if let Some(track) = self.tracks.get_mut(self.index) {
            track.duration = seconds.max(0.0);
        }
    }

    /// 选中第 `index` 首；越界返回 false。
    pub fn select(&mut self, index: usize) -> bool {
        if index < self.tracks.len() {
            self.index = index;
            true
        } else {
            false
        }
    }

    /// 手动下一首：随机时随机挑，否则顺序前进，到底按循环模式回头。
    ///
    /// 名字与 `Iterator::next` 同形，但语义是「按用户指令换一首」而不是迭代器
    /// 推进：它会改游标、按循环模式回头，还返回借用的曲目。
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<&Track> {
        if self.tracks.is_empty() {
            return None;
        }
        let target = match self.forward() {
            Some(i) => i,
            None if self.repeat != Repeat::Off => 0,
            None => return None,
        };
        self.index = target;
        self.current()
    }

    /// 手动上一首。
    pub fn prev(&mut self) -> Option<&Track> {
        if self.tracks.is_empty() {
            return None;
        }
        let target = match self.backward() {
            Some(i) => i,
            None if self.repeat != Repeat::Off => self.tracks.len() - 1,
            None => return None,
        };
        self.index = target;
        self.current()
    }

    /// 一首播完后的自动推进：单曲循环原地重播，列表到底按循环模式停或回头。
    pub fn auto_next(&mut self) -> Option<&Track> {
        if self.tracks.is_empty() {
            return None;
        }
        if self.repeat == Repeat::One {
            return self.current();
        }
        self.next()
    }

    fn forward(&mut self) -> Option<usize> {
        if self.shuffle {
            return Some(self.random_index());
        }
        if self.index + 1 < self.tracks.len() {
            Some(self.index + 1)
        } else {
            None
        }
    }

    fn backward(&mut self) -> Option<usize> {
        if self.shuffle {
            return Some(self.random_index());
        }
        if self.index > 0 {
            Some(self.index - 1)
        } else {
            None
        }
    }

    /// 线性同余抽样，跳过当前曲目；曲目数为 1 时原地不动。
    fn random_index(&mut self) -> usize {
        let n = self.tracks.len();
        if n <= 1 {
            return 0;
        }
        self.rng = self
            .rng
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let mut pick = ((self.rng >> 33) as usize) % n;
        if pick == self.index {
            pick = (pick + 1) % n;
        }
        pick
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(name: &str) -> Track {
        Track::from_path(Path::new(name)).expect("合法扩展名")
    }

    #[test]
    fn format_detection_is_case_insensitive() {
        assert_eq!(Format::from_path(Path::new("a.WAV")), Some(Format::Wav));
        assert_eq!(Format::from_path(Path::new("a.flac")), Some(Format::Flac));
        assert_eq!(Format::from_path(Path::new("a.txt")), None);
        assert!(Format::Wav.is_decodable());
        assert!(!Format::Mp3.is_decodable());
    }

    #[test]
    fn track_title_defaults_to_file_stem() {
        let t = track("晴天.mp3");
        assert_eq!(t.title, "晴天");
        assert_eq!(t.display(), "晴天");
        assert_eq!(t.file_name(), "晴天.mp3");
    }

    #[test]
    fn queue_walks_and_wraps() {
        let mut q =
            Queue::new(vec![track("1.wav"), track("2.wav"), track("3.wav")]);
        assert_eq!(q.current().unwrap().title, "1");
        q.next();
        assert_eq!(q.index(), 1);
        q.next();
        q.next();
        assert_eq!(q.index(), 0, "列表循环回到第一首");

        q.set_repeat(Repeat::Off);
        assert_eq!(q.index(), 0);
        assert!(q.prev().is_none(), "不循环时第一首没有上一首");
        q.select(2);
        assert!(q.next().is_none(), "不循环时最后一首不再前进");
    }

    #[test]
    fn single_repeat_stays_on_track() {
        let mut q = Queue::new(vec![track("1.wav"), track("2.wav")]);
        q.set_repeat(Repeat::One);
        q.select(1);
        assert_eq!(q.auto_next().unwrap().title, "2");
        assert_eq!(q.index(), 1);
    }

    #[test]
    fn shuffle_never_repeats_current() {
        let mut q =
            Queue::new(vec![track("1.wav"), track("2.wav"), track("3.wav")]);
        q.set_shuffle(true);
        for _ in 0..20 {
            let before = q.index();
            q.next();
            assert_ne!(q.index(), before, "随机切歌不应停在原地");
        }
    }

    #[test]
    fn select_rejects_out_of_range() {
        let mut q = Queue::new(vec![track("1.wav")]);
        assert!(q.select(0));
        assert!(!q.select(1));
    }

    #[test]
    fn repeat_cycles() {
        assert_eq!(Repeat::Off.cycle(), Repeat::All);
        assert_eq!(Repeat::All.cycle(), Repeat::One);
        assert_eq!(Repeat::One.cycle(), Repeat::Off);
    }

    #[test]
    fn duration_is_backfilled_after_decode() {
        let mut q = Queue::new(vec![track("1.wav")]);
        assert_eq!(q.current().unwrap().duration, 0.0);
        q.set_current_duration(151.5);
        assert_eq!(q.current().unwrap().duration, 151.5);
        q.set_current_duration(-1.0);
        assert_eq!(q.current().unwrap().duration, 0.0);
    }

    #[test]
    fn empty_queue_is_harmless() {
        let mut q = Queue::new(Vec::new());
        assert!(q.is_empty());
        assert!(q.current().is_none());
        assert!(q.next().is_none());
        assert!(q.auto_next().is_none());
    }
}
