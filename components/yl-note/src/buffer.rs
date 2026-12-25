//! 文本缓冲：行数组 + 光标 + 选区 + 撤销栈。
//!
//! 列号按**字符**计数而不是字节，中文与 emoji 才能被正确切分；只有与输入法打交道的接口按字节换算。

use std::path::{Path, PathBuf};

/// 缓冲内的位置。列是字符下标，允许等于行尾（插入点）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// 一次可撤销的快照。
#[derive(Clone, Debug)]
struct Snapshot {
    lines: Vec<String>,
    cursor: Pos,
    anchor: Option<Pos>,
}

/// 换行符约定：决定写盘时行与行之间用什么拼接。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    pub const ALL: [Self; 3] = [Self::Lf, Self::CrLf, Self::Cr];

    /// 技术简称：状态栏与提示里用。
    pub fn name(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::CrLf => "CRLF",
            Self::Cr => "CR",
        }
    }

    /// 系统名：菜单选项里用，与用户对平台的称呼一致。
    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "Linux",
            Self::CrLf => "Windows",
            Self::Cr => "macOS",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }

    /// 按内容推断换行符：先看 CRLF，再看单独的 CR，都没有就是 LF。
    fn detect(text: &str) -> Self {
        if text.contains("\r\n") {
            Self::CrLf
        } else if text.contains('\r') {
            Self::Cr
        } else {
            Self::Lf
        }
    }
}

/// 文本编码：菜单可选的读写格式。读盘按 BOM 与内容判定，写盘按所选编码输出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Gbk,
    Big5,
    ShiftJis,
    EucJp,
    EucKr,
    Latin1,
    Windows1252,
}

impl Encoding {
    pub const ALL: [Self; 11] = [
        Self::Utf8,
        Self::Utf8Bom,
        Self::Utf16Le,
        Self::Utf16Be,
        Self::Gbk,
        Self::Big5,
        Self::ShiftJis,
        Self::EucJp,
        Self::EucKr,
        Self::Latin1,
        Self::Windows1252,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Gbk => "GBK",
            Self::Big5 => "Big5",
            Self::ShiftJis => "Shift-JIS",
            Self::EucJp => "EUC-JP",
            Self::EucKr => "EUC-KR",
            Self::Latin1 => "ISO-8859-1",
            Self::Windows1252 => "Windows-1252",
        }
    }

    /// 转码表；ISO-8859-1 按字节直接映射，不需要查表。
    fn codec(self) -> Option<&'static encoding_rs::Encoding> {
        match self {
            Self::Utf8 | Self::Utf8Bom => Some(encoding_rs::UTF_8),
            Self::Utf16Le => Some(encoding_rs::UTF_16LE),
            Self::Utf16Be => Some(encoding_rs::UTF_16BE),
            Self::Gbk => Some(encoding_rs::GBK),
            Self::Big5 => Some(encoding_rs::BIG5),
            Self::ShiftJis => Some(encoding_rs::SHIFT_JIS),
            Self::EucJp => Some(encoding_rs::EUC_JP),
            Self::EucKr => Some(encoding_rs::EUC_KR),
            Self::Latin1 => None,
            Self::Windows1252 => Some(encoding_rs::WINDOWS_1252),
        }
    }

    /// 解码字节；内容不符合该编码时返回 `None`。
    fn decode(self, bytes: &[u8]) -> Option<String> {
        match self.codec() {
            None => Some(bytes.iter().map(|byte| char::from(*byte)).collect()),
            Some(codec) => {
                let (text, had_errors) =
                    codec.decode_without_bom_handling(bytes);
                (!had_errors).then(|| text.into_owned())
            }
        }
    }

    /// 编码文本；含该编码无法表示的字符时返回错误，避免静默写出乱码。
    fn encode(self, text: &str) -> Result<Vec<u8>, std::io::Error> {
        // encoding_rs 只提供 UTF-16 的解码，写盘按码元自行排布字节序。
        if matches!(self, Self::Utf16Le | Self::Utf16Be) {
            let mut bytes = Vec::with_capacity(text.len() * 2);
            for unit in text.encode_utf16() {
                let pair = match self {
                    Self::Utf16Le => unit.to_le_bytes(),
                    _ => unit.to_be_bytes(),
                };
                bytes.extend_from_slice(&pair);
            }
            return Ok(bytes);
        }
        match self.codec() {
            None => text
                .chars()
                .map(|c| match u8::try_from(c as u32) {
                    Ok(byte) => Ok(byte),
                    Err(_) => Err(std::io::Error::other(format!(
                        "{} 无法表示字符「{c}」",
                        self.name()
                    ))),
                })
                .collect(),
            Some(codec) => {
                let (bytes, _, unmappable) = codec.encode(text);
                match unmappable {
                    true => Err(std::io::Error::other(format!(
                        "{} 无法表示文本中的部分字符",
                        self.name()
                    ))),
                    false => Ok(bytes.into_owned()),
                }
            }
        }
    }

    /// 判定编码：先看 BOM，再试 UTF-8，其次按中文环境常用的 GBK 兜底。
    fn detect(bytes: &[u8]) -> (Self, &[u8]) {
        if let Some(rest) = bytes.strip_prefix(BOM) {
            return (Self::Utf8Bom, rest);
        }
        if let Some(rest) = bytes.strip_prefix(BOM_UTF16_LE) {
            return (Self::Utf16Le, rest);
        }
        if let Some(rest) = bytes.strip_prefix(BOM_UTF16_BE) {
            return (Self::Utf16Be, rest);
        }
        if std::str::from_utf8(bytes).is_ok() {
            return (Self::Utf8, bytes);
        }
        match Self::Gbk.decode(bytes) {
            Some(_) => (Self::Gbk, bytes),
            None => (Self::Windows1252, bytes),
        }
    }

    /// 写盘时要前置的字节序标记；无标记的编码返回空切片。
    fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf8Bom => BOM,
            Self::Utf16Le => BOM_UTF16_LE,
            Self::Utf16Be => BOM_UTF16_BE,
            _ => &[],
        }
    }
}

/// UTF-8 的字节序标记。
const BOM: &[u8] = b"\xef\xbb\xbf";

const BOM_UTF16_LE: &[u8] = b"\xff\xfe";

const BOM_UTF16_BE: &[u8] = b"\xfe\xff";

/// 撤销栈上限：超过后丢弃最旧的一步，避免大文件下内存无界增长。
const UNDO_LIMIT: usize = 256;

pub struct Buffer {
    pub lines: Vec<String>,
    pub cursor: Pos,
    /// 选区锚点。`None` 表示没有选区，否则与 `cursor` 一起构成有序区间。
    pub anchor: Option<Pos>,
    /// 顶部可见行号。
    pub scroll_line: usize,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    /// 写盘时使用的换行符。
    pub eol: LineEnding,
    /// 写盘时使用的编码。
    pub encoding: Encoding,
    /// 上下移动时记住的目标列，避免经过短行后光标列被永久改小。
    preferred_col: Option<usize>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl Buffer {
    pub fn empty() -> Self {
        Self {
            lines: vec![String::new()],
            cursor: Pos::new(0, 0),
            anchor: None,
            scroll_line: 0,
            path: None,
            dirty: false,
            eol: LineEnding::Lf,
            encoding: Encoding::Utf8,
            preferred_col: None,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn from_text(text: &str) -> Self {
        let mut lines: Vec<String> =
            text.split('\n').map(|line| line.to_string()).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        // 统一的换行约定：文件末尾的 `\n` 不产生额外空行，但空文件仍有一行。
        if lines.len() > 1
            && lines.last().map(|line| line.is_empty()).unwrap_or(false)
        {
            lines.pop();
        }
        let mut buffer = Self {
            lines,
            ..Self::empty()
        };
        buffer.lines = buffer.lines.into_iter().map(expand_tabs).collect();
        buffer
    }

    /// 读盘：按 BOM 与内容判定编码，按内容判定换行符，行内统一存 `\n` 分隔。
    pub fn load(path: &Path) -> std::io::Result<Self> {
        let bytes = std::fs::read(path)?;
        let (encoding, body) = Encoding::detect(&bytes);
        let text = encoding
            .decode(body)
            .ok_or_else(|| std::io::Error::other("文件编码无法识别"))?;
        let eol = LineEnding::detect(&text);
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut buffer = Self::from_text(&normalized);
        buffer.path = Some(path.to_path_buf());
        buffer.dirty = false;
        buffer.eol = eol;
        buffer.encoding = encoding;
        Ok(buffer)
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        let Some(path) = self.path.clone() else {
            return Err(std::io::Error::other("尚未指定文件路径"));
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = self.encoding.encode(&self.text())?;
        let mut bytes = Vec::with_capacity(body.len() + 3);
        bytes.extend_from_slice(self.encoding.bom());
        bytes.extend_from_slice(&body);
        std::fs::write(&path, bytes)?;
        self.dirty = false;
        Ok(())
    }

    pub fn text(&self) -> String {
        let sep = self.eol.as_str();
        let mut text = self.lines.join(sep);
        text.push_str(sep);
        text
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line_len(&self, line: usize) -> usize {
        self.lines
            .get(line)
            .map(|text| text.chars().count())
            .unwrap_or(0)
    }

    pub fn line(&self, line: usize) -> &str {
        self.lines.get(line).map(|text| text.as_str()).unwrap_or("")
    }

    /// 选区区间（有序）。没有选区时返回 `None`。
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let anchor = self.anchor?;
        if anchor == self.cursor {
            return None;
        }
        if anchor < self.cursor {
            Some((anchor, self.cursor))
        } else {
            Some((self.cursor, anchor))
        }
    }

    pub fn select_all(&mut self) {
        let end =
            Pos::new(self.lines.len() - 1, self.line_len(self.lines.len() - 1));
        self.anchor = Some(Pos::new(0, 0));
        self.cursor = end;
    }

    /// 选区文本；没有选区时返回 `None`。跨行区间用 `\n` 拼接。
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection()?;
        if start.line == end.line {
            let line = self.line(start.line);
            return Some(
                line.chars()
                    .skip(start.col)
                    .take(end.col - start.col)
                    .collect(),
            );
        }
        let mut out: String =
            self.line(start.line).chars().skip(start.col).collect();
        for line in start.line + 1..end.line {
            out.push('\n');
            out.push_str(self.line(line));
        }
        out.push('\n');
        out.push_str(
            &self
                .line(end.line)
                .chars()
                .take(end.col)
                .collect::<String>(),
        );
        Some(out)
    }

    /// 剪切选区：返回被移走的文本，没有选区时不动正文。
    pub fn cut(&mut self) -> Option<String> {
        let text = self.selected_text()?;
        self.begin_edit();
        self.delete_selection();
        Some(text)
    }

    /// 从 `from` 起找 `needle`，`forward` 决定方向。
    ///
    /// 不跨行、不绕回：绕回由调用方决定，否则「从当前位置再找一次」会无限重复。
    pub fn find(
        &self,
        needle: &str,
        from: Pos,
        forward: bool,
    ) -> Option<(Pos, Pos)> {
        let len = needle.chars().count();
        if len == 0 {
            return None;
        }
        if forward {
            for line in from.line..self.lines.len() {
                let chars: Vec<char> = self.line(line).chars().collect();
                let start = if line == from.line { from.col } else { 0 };
                if chars.len() < len || start > chars.len() - len {
                    continue;
                }
                for col in start..=chars.len() - len {
                    if slice_eq(&chars, col, needle) {
                        return Some((
                            Pos::new(line, col),
                            Pos::new(line, col + len),
                        ));
                    }
                }
            }
            None
        } else {
            let last_line = from.line.min(self.lines.len().saturating_sub(1));
            for line in (0..=last_line).rev() {
                let chars: Vec<char> = self.line(line).chars().collect();
                if chars.len() < len {
                    continue;
                }
                let limit = match line == from.line {
                    true => from.col.min(chars.len()),
                    false => chars.len(),
                };
                let max_start = chars.len() - len;
                let highest =
                    (max_start + 1).min(limit.saturating_sub(len) + 1);
                for col in (0..highest).rev() {
                    if slice_eq(&chars, col, needle) {
                        return Some((
                            Pos::new(line, col),
                            Pos::new(line, col + len),
                        ));
                    }
                }
            }
            None
        }
    }

    /// 把 `[start, end)` 换成 `with`，光标落在替换文本之后。
    pub fn replace_range(&mut self, start: Pos, end: Pos, with: &str) {
        if start >= end {
            return;
        }
        self.anchor = Some(start);
        self.cursor = end;
        self.begin_edit();
        self.delete_selection();
        if with.is_empty() {
            return;
        }
        if with.contains('\n') {
            self.insert_str(with);
            return;
        }
        let line = &mut self.lines[self.cursor.line];
        let at = byte_at(line, self.cursor.col);
        line.insert_str(at, with);
        self.cursor.col += with.chars().count();
    }

    /// 全文替换，返回替换处数。
    pub fn replace_all(&mut self, needle: &str, with: &str) -> usize {
        if needle.is_empty() {
            return 0;
        }
        let step = with.chars().count();
        let mut count = 0;
        let mut from = Pos::new(0, 0);
        while let Some((start, end)) = self.find(needle, from, true) {
            self.replace_range(start, end, with);
            count += 1;
            from = Pos::new(start.line, start.col + step);
            if count >= 10_000 {
                break;
            }
        }
        count
    }

    pub fn set_cursor(&mut self, pos: Pos, extend: bool) {
        let line = pos.line.min(self.lines.len() - 1);
        let col = pos.col.min(self.line_len(line));
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor = Pos::new(line, col);
        self.preferred_col = None;
    }

    fn snapshot(&mut self) {
        self.undo.push(Snapshot {
            lines: self.lines.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn begin_edit(&mut self) {
        self.snapshot();
        self.dirty = true;
        self.preferred_col = None;
    }

    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo.pop() else {
            return false;
        };
        self.redo.push(Snapshot {
            lines: self.lines.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        self.lines = snapshot.lines;
        self.cursor = snapshot.cursor;
        self.anchor = snapshot.anchor;
        self.dirty = true;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo.pop() else {
            return false;
        };
        self.undo.push(Snapshot {
            lines: self.lines.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        self.lines = snapshot.lines;
        self.cursor = snapshot.cursor;
        self.anchor = snapshot.anchor;
        self.dirty = true;
        true
    }

    /// 删除选区，返回是否真的删了内容。
    fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection() else {
            return false;
        };
        if start.line == end.line {
            let line = &mut self.lines[start.line];
            let from = byte_at(line, start.col);
            let to = byte_at(line, end.col);
            line.replace_range(from..to, "");
        } else {
            let head: String =
                self.lines[start.line].chars().take(start.col).collect();
            let tail: String =
                self.lines[end.line].chars().skip(end.col).collect();
            self.lines[start.line] = format!("{head}{tail}");
            self.lines.drain(start.line + 1..=end.line);
        }
        self.cursor = start;
        self.anchor = None;
        true
    }

    pub fn insert_char(&mut self, ch: char) {
        self.begin_edit();
        self.delete_selection();
        let line = &mut self.lines[self.cursor.line];
        let at = byte_at(line, self.cursor.col);
        line.insert(at, ch);
        self.cursor.col += 1;
    }

    pub fn insert_str(&mut self, text: &str) {
        for ch in text.chars() {
            match ch {
                '\n' => self.newline(),
                '\t' => {
                    for _ in 0..4 {
                        self.insert_char(' ');
                    }
                }
                other => self.insert_char(other),
            }
        }
    }

    pub fn newline(&mut self) {
        self.begin_edit();
        self.delete_selection();
        let line = self.cursor.line;
        let col = self.cursor.col;
        let tail: String = self.lines[line].chars().skip(col).collect();
        let head: String = self.lines[line].chars().take(col).collect();
        self.lines[line] = head;
        self.lines.insert(line + 1, tail);
        self.cursor = Pos::new(line + 1, 0);
    }

    pub fn backspace(&mut self) {
        if self.selection().is_some() {
            self.begin_edit();
            self.delete_selection();
            return;
        }
        if self.cursor.col > 0 {
            self.begin_edit();
            let line = &mut self.lines[self.cursor.line];
            let col = self.cursor.col;
            let from = byte_at(line, col - 1);
            let to = byte_at(line, col);
            line.replace_range(from..to, "");
            self.cursor.col -= 1;
        } else if self.cursor.line > 0 {
            self.begin_edit();
            let line = self.cursor.line;
            let prev_len = self.line_len(line - 1);
            let tail = self.lines.remove(line);
            self.lines[line - 1].push_str(&tail);
            self.cursor = Pos::new(line - 1, prev_len);
        }
    }

    pub fn delete_forward(&mut self) {
        if self.selection().is_some() {
            self.begin_edit();
            self.delete_selection();
            return;
        }
        let line = self.cursor.line;
        if self.cursor.col < self.line_len(line) {
            self.begin_edit();
            let text = &mut self.lines[line];
            let from = byte_at(text, self.cursor.col);
            let to = byte_at(text, self.cursor.col + 1);
            text.replace_range(from..to, "");
        } else if line + 1 < self.lines.len() {
            self.begin_edit();
            let tail = self.lines.remove(line + 1);
            self.lines[line].push_str(&tail);
        }
    }

    /// 删掉光标前 / 后各多少**字节**的文本，用于输入法的改写请求。
    ///
    /// 必须先在当前行内把字节量折算成字符数再删：直接把字节数当字符数会删掉半个汉字。
    pub fn delete_surrounding(&mut self, before: u32, after: u32) {
        if self.selection().is_some() {
            self.begin_edit();
            self.delete_selection();
            return;
        }
        let line = self.cursor.line;
        let col = self.cursor.col;
        let Some(text) = self.lines.get(line) else {
            return;
        };
        let before = chars_within(text, col, before as usize, true);
        let after = chars_within(text, col, after as usize, false);
        for _ in 0..before {
            self.backspace();
        }
        for _ in 0..after {
            self.delete_forward();
        }
    }

    pub fn move_left(&mut self, extend: bool) {
        let target = if self.cursor.col > 0 {
            Pos::new(self.cursor.line, self.cursor.col - 1)
        } else if self.cursor.line > 0 {
            Pos::new(self.cursor.line - 1, self.line_len(self.cursor.line - 1))
        } else {
            self.cursor
        };
        self.set_cursor(target, extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        let line = self.cursor.line;
        let target = if self.cursor.col < self.line_len(line) {
            Pos::new(line, self.cursor.col + 1)
        } else if line + 1 < self.lines.len() {
            Pos::new(line + 1, 0)
        } else {
            self.cursor
        };
        self.set_cursor(target, extend);
    }

    pub fn move_up(&mut self, extend: bool) {
        if self.cursor.line == 0 {
            return;
        }
        let col = self.target_col();
        let line = self.cursor.line - 1;
        let col = col.min(self.line_len(line));
        self.set_cursor_keep_preferred(Pos::new(line, col), extend);
    }

    pub fn move_down(&mut self, extend: bool) {
        if self.cursor.line + 1 >= self.lines.len() {
            return;
        }
        let col = self.target_col();
        let line = self.cursor.line + 1;
        let col = col.min(self.line_len(line));
        self.set_cursor_keep_preferred(Pos::new(line, col), extend);
    }

    pub fn move_home(&mut self, extend: bool) {
        self.set_cursor(Pos::new(self.cursor.line, 0), extend);
    }

    pub fn move_end(&mut self, extend: bool) {
        let line = self.cursor.line;
        self.set_cursor(Pos::new(line, self.line_len(line)), extend);
    }

    pub fn move_page(&mut self, rows: usize, down: bool, extend: bool) {
        let current = self.cursor.line;
        let target = if down {
            (current + rows).min(self.lines.len() - 1)
        } else {
            current.saturating_sub(rows)
        };
        let col = self.target_col().min(self.line_len(target));
        self.set_cursor_keep_preferred(Pos::new(target, col), extend);
    }

    /// 点击定位：把窗口坐标换算成缓冲位置。
    pub fn place_at(&mut self, line: usize, col: usize, extend: bool) {
        self.set_cursor(Pos::new(line, col), extend);
    }

    fn target_col(&mut self) -> usize {
        match self.preferred_col {
            Some(col) => col,
            None => {
                let col = self.cursor.col;
                self.preferred_col = Some(col);
                col
            }
        }
    }

    fn set_cursor_keep_preferred(&mut self, pos: Pos, extend: bool) {
        let preferred = self.preferred_col;
        self.set_cursor(pos, extend);
        self.preferred_col = preferred;
    }

    /// 保证光标在 `rows` 行视口内。
    pub fn scroll_to_cursor(&mut self, rows: usize) {
        let rows = rows.max(1);
        if self.cursor.line < self.scroll_line {
            self.scroll_line = self.cursor.line;
        } else if self.cursor.line >= self.scroll_line + rows {
            self.scroll_line = self.cursor.line + 1 - rows;
        }
    }

    pub fn scroll_by(&mut self, delta: isize, rows: usize) {
        let max = self.lines.len().saturating_sub(rows.max(1));
        let next = (self.scroll_line as isize + delta).clamp(0, max as isize);
        self.scroll_line = next as usize;
    }

    /// 文件标题：有路径时取文件名，否则用「未命名」。
    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .map(|name| name.to_string())
            .unwrap_or_else(|| String::from("未命名"))
    }
}

fn expand_tabs(text: String) -> String {
    if !text.contains('\t') {
        return text;
    }
    text.replace('\t', "    ")
}

/// 把字符下标换算成字节偏移；越界时夹到行尾。
pub fn byte_at(text: &str, col: usize) -> usize {
    text.char_indices()
        .nth(col)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

/// `chars` 从 `col` 起是否与 `needle` 逐字符相同。
fn slice_eq(chars: &[char], col: usize, needle: &str) -> bool {
    let len = needle.chars().count();
    chars.len() >= col + len
        && chars[col..col + len].iter().copied().eq(needle.chars())
}

/// 光标处 `bytes` 个字节最多覆盖多少个字符，不越过 `col` / 行尾。
///
/// `backward` 为真时往光标左边数，否则往右数；字节边界落在字符中间时按整个字符计。
fn chars_within(text: &str, col: usize, bytes: usize, backward: bool) -> usize {
    if bytes == 0 {
        return 0;
    }
    let at = byte_at(text, col);
    let scope: Vec<char> = if backward {
        text[..at].chars().rev().collect()
    } else {
        text[at..].chars().collect()
    };
    let mut count = 0;
    let mut used = 0;
    for ch in scope {
        used += ch.len_utf8();
        if used > bytes {
            break;
        }
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trip_keeps_trailing_newline() {
        let buffer = Buffer::from_text("a\nb\n");
        assert_eq!(buffer.line_count(), 2);
        assert_eq!(buffer.text(), "a\nb\n");
    }

    #[test]
    fn crlf_file_round_trips_with_its_eol() {
        let path = std::env::temp_dir()
            .join(format!("yl-note-crlf-{}", std::process::id()));
        std::fs::write(&path, "a\r\nb\r\n").unwrap();
        let mut buffer = Buffer::load(&path).unwrap();
        assert_eq!(buffer.eol, LineEnding::CrLf);
        assert_eq!(buffer.lines, vec!["a", "b"]);
        buffer.dirty = true;
        buffer.save().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\r\nb\r\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn bom_file_round_trips_with_bom() {
        let path = std::env::temp_dir()
            .join(format!("yl-note-bom-{}", std::process::id()));
        std::fs::write(&path, b"\xef\xbb\xbfhi\n").unwrap();
        let mut buffer = Buffer::load(&path).unwrap();
        assert_eq!(buffer.encoding, Encoding::Utf8Bom);
        assert_eq!(buffer.line(0), "hi");
        buffer.dirty = true;
        buffer.save().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"\xef\xbb\xbfhi\n".to_vec());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn gbk_file_detects_and_round_trips() {
        let path = std::env::temp_dir()
            .join(format!("yl-note-gbk-{}", std::process::id()));
        std::fs::write(&path, b"\xd6\xd0\xce\xc4\n").unwrap();
        let mut buffer = Buffer::load(&path).unwrap();
        assert_eq!(buffer.encoding, Encoding::Gbk);
        assert_eq!(buffer.line(0), "中文");
        buffer.dirty = true;
        buffer.save().unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"\xd6\xd0\xce\xc4\n".to_vec()
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn utf16_file_detects_by_bom_and_round_trips() {
        let path = std::env::temp_dir()
            .join(format!("yl-note-utf16-{}", std::process::id()));
        let body = Encoding::Utf16Le.encode("hi\n").unwrap();
        let mut bytes = b"\xff\xfe".to_vec();
        bytes.extend_from_slice(&body);
        std::fs::write(&path, &bytes).unwrap();
        let mut buffer = Buffer::load(&path).unwrap();
        assert_eq!(buffer.encoding, Encoding::Utf16Le);
        assert_eq!(buffer.line(0), "hi");
        buffer.dirty = true;
        buffer.save().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn single_byte_encoding_round_trips() {
        let path = std::env::temp_dir()
            .join(format!("yl-note-latin1-{}", std::process::id()));
        std::fs::write(&path, b"caf\xe9\n").unwrap();
        let mut buffer = Buffer::load(&path).unwrap();
        assert_eq!(buffer.line(0), "café");
        buffer.encoding = Encoding::Latin1;
        buffer.dirty = true;
        buffer.save().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"caf\xe9\n".to_vec());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn unrepresentable_text_fails_to_save() {
        let path = std::env::temp_dir()
            .join(format!("yl-note-unmappable-{}", std::process::id()));
        let mut buffer = Buffer::from_text("汉字\n");
        buffer.path = Some(path.clone());
        buffer.encoding = Encoding::Latin1;
        assert!(buffer.save().is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn empty_file_has_one_line() {
        let buffer = Buffer::from_text("");
        assert_eq!(buffer.line_count(), 1);
        assert_eq!(buffer.line_len(0), 0);
    }

    #[test]
    fn typing_and_backspace() {
        let mut buffer = Buffer::empty();
        buffer.insert_str("héllo");
        assert_eq!(buffer.line(0), "héllo");
        assert_eq!(buffer.cursor.col, 5);
        buffer.backspace();
        buffer.backspace();
        assert_eq!(buffer.line(0), "hél");
        assert!(buffer.dirty);
    }

    #[test]
    fn newline_splits_and_backspace_joins() {
        let mut buffer = Buffer::from_text("hello world");
        buffer.set_cursor(Pos::new(0, 5), false);
        buffer.newline();
        assert_eq!(buffer.lines, vec!["hello", " world"]);
        assert_eq!(buffer.cursor, Pos::new(1, 0));
        buffer.backspace();
        assert_eq!(buffer.lines, vec!["hello world"]);
        assert_eq!(buffer.cursor, Pos::new(0, 5));
    }

    #[test]
    fn up_down_keeps_preferred_column() {
        let mut buffer = Buffer::from_text("abcdef\nab\nabcdef");
        buffer.set_cursor(Pos::new(0, 5), false);
        buffer.move_down(false);
        assert_eq!(buffer.cursor, Pos::new(1, 2));
        buffer.move_down(false);
        assert_eq!(buffer.cursor, Pos::new(2, 5));
        buffer.move_up(false);
        assert_eq!(buffer.cursor, Pos::new(1, 2));
        buffer.move_up(false);
        assert_eq!(buffer.cursor, Pos::new(0, 5));
    }

    #[test]
    fn selection_is_ordered_and_deletable() {
        let mut buffer = Buffer::from_text("abcdef");
        buffer.set_cursor(Pos::new(0, 4), false);
        buffer.set_cursor(Pos::new(0, 1), true);
        let (start, end) = buffer.selection().expect("应有选区");
        assert_eq!(start, Pos::new(0, 1));
        assert_eq!(end, Pos::new(0, 4));
        buffer.insert_char('X');
        assert_eq!(buffer.line(0), "aXef");
        assert_eq!(buffer.cursor, Pos::new(0, 2));
        assert!(buffer.selection().is_none());
    }

    #[test]
    fn multiline_selection_join() {
        let mut buffer = Buffer::from_text("one\ntwo\nthree");
        buffer.anchor = Some(Pos::new(0, 1));
        buffer.cursor = Pos::new(1, 2);
        buffer.insert_char('!');
        assert_eq!(buffer.lines, vec!["o!o", "three"]);
    }

    #[test]
    fn undo_redo_restores_each_step() {
        let mut buffer = Buffer::empty();
        buffer.insert_char('a');
        buffer.insert_char('b');
        assert!(buffer.undo());
        assert_eq!(buffer.line(0), "a");
        assert!(buffer.undo());
        assert_eq!(buffer.line(0), "");
        assert!(!buffer.undo());
        assert!(buffer.redo());
        assert_eq!(buffer.line(0), "a");
        assert!(buffer.redo());
        assert_eq!(buffer.line(0), "ab");
    }

    #[test]
    fn scrolling_follows_cursor() {
        let mut buffer = Buffer::from_text(
            &(0..50)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        );
        buffer.set_cursor(Pos::new(30, 0), false);
        buffer.scroll_to_cursor(10);
        assert_eq!(buffer.scroll_line, 21);
        buffer.set_cursor(Pos::new(2, 0), false);
        buffer.scroll_to_cursor(10);
        assert_eq!(buffer.scroll_line, 2);
    }

    #[test]
    fn byte_at_handles_multibyte() {
        assert_eq!(byte_at("你好", 0), 0);
        assert_eq!(byte_at("你好", 1), 3);
        assert_eq!(byte_at("你好", 99), 6);
    }

    #[test]
    fn tabs_are_expanded_on_load() {
        let buffer = Buffer::from_text("\tx");
        assert_eq!(buffer.line(0), "    x");
        assert_eq!(buffer.line_len(0), 5);
    }

    #[test]
    fn delete_surrounding_counts_bytes_not_chars() {
        // 「你好世界」共 12 字节；删前 6 字节应正好是两个汉字。
        let mut buffer = Buffer::from_text("你好世界");
        buffer.cursor = Pos::new(0, 2);
        buffer.delete_surrounding(6, 0);
        assert_eq!(buffer.line(0), "世界");

        // 字节量不足一个汉字时不删，宁愿少删也不误伤。
        let mut buffer = Buffer::from_text("你好世界");
        buffer.cursor = Pos::new(0, 2);
        buffer.delete_surrounding(2, 0);
        assert_eq!(buffer.line(0), "你好世界");
    }

    #[test]
    fn delete_surrounding_removes_text_after_cursor() {
        let mut buffer = Buffer::from_text("你好世界");
        buffer.cursor = Pos::new(0, 2);
        buffer.delete_surrounding(0, 6);
        assert_eq!(buffer.line(0), "你好");
    }
}
