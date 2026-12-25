//! 字形光栅化与文本排版。
//! 用 `ab_glyph` 把字符转成覆盖率位图，再交给 [`Canvas`] 上色。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use ab_glyph::{point, Font, FontArc, GlyphId, PxScale, ScaleFont};

use crate::geom::Rect;
use crate::paint::{Canvas, Color};

/// 常见字体目录。
const FONT_DIRS: &[&str] = &[
    "/usr/share/fonts",
    "/usr/local/share/fonts",
    "~/.local/share/fonts",
    "~/.fonts",
];

/// 无衬线回退链。
const SANS_FALLBACK: &[&str] = &[
    "inter",
    "notosans",
    "adwaitasans",
    "sourcehansanscn",
    "sourcehansanssc",
    "notosanscjksc",
    "dejavusans",
    "liberationsans",
    "segoeui",
    "arial",
    "helvetica",
];

/// 等宽回退链。
const MONO_FALLBACK: &[&str] = &[
    "jetbrainsmononerdfont",
    "jetbrainsmono",
    "firacode",
    "cascadiamono",
    "consolas",
    "adwaitamono",
    "dejavusansmono",
    "liberationmono",
    "freemono",
    "nimbusmonops",
    "couriernew",
];

/// 缺字回退链：正文 / 等宽字体都不含的字形（主要是中日韩）到这里找。
///
/// 按语言分组；当前语言那一组排最前，同一码位的汉字才用该语言的本地写法。
const CJK_ZH: &[&str] =
    &["sourcehansanscn", "sourcehansanssc", "notosanscjksc"];
const CJK_ZH_HANT: &[&str] =
    &["sourcehansanstw", "sourcehansanstc", "notosanscjktc"];
const CJK_JA: &[&str] = &["sourcehansansjp", "sourcehansansj", "notosanscjkjp"];
const CJK_KO: &[&str] = &["sourcehansanskr", "sourcehansansk", "notosanscjkkr"];

/// 各语言共用的兜底家族，缺少对应语言字体时仍然能显示字形。
const CJK_GENERIC: &[&str] = &[
    "notosanscjk",
    "notoserifcjksc",
    "notoserifcjktc",
    "notoserifcjkjp",
    "notoserifcjkkr",
    "wqyzenhei",
    "wqymicrohei",
    "droidsansfallback",
    "simhei",
    "microsoftyahei",
    "pingfangsc",
    "pingfangtc",
];

fn cjk_chain(lang: yl_i18n::Lang) -> Vec<&'static str> {
    let preferred = match lang {
        yl_i18n::Lang::ZhHant => CJK_ZH_HANT,
        yl_i18n::Lang::Ja => CJK_JA,
        yl_i18n::Lang::Ko => CJK_KO,
        _ => CJK_ZH,
    };
    let mut chain: Vec<&'static str> = Vec::new();
    for group in [preferred, CJK_ZH, CJK_ZH_HANT, CJK_JA, CJK_KO, CJK_GENERIC] {
        for family in group {
            if !chain.contains(family) {
                chain.push(*family);
            }
        }
    }
    chain
}

struct Glyph {
    /// 位图左边缘相对笔位的像素偏移。
    left: i32,
    /// 位图顶边缘相对基线的像素偏移（向上为负）。
    top: i32,
    width: usize,
    height: usize,
    advance: f32,
    bitmap: Vec<u8>,
}

/// 排版缓存的默认容量（条数）。界面里重复出现的文案远少于这个数。
const DEFAULT_LAYOUT_CAPACITY: usize = 512;

/// 排版缓存的键：同一段文本、同一字号、同一字体才有相同的排版结果。
#[derive(Clone, PartialEq, Eq, Hash)]
struct LayoutKey {
    text: String,
    size: u32,
    mono: bool,
}

/// 单个字符的排版结果。
#[derive(Clone)]
pub struct LayoutItem {
    pub ch: char,
    pub advance: f32,
}

/// 一段文本的排版结果：逐字前进宽度 + 总宽。
#[derive(Clone)]
pub struct Layout {
    pub items: Vec<LayoutItem>,
    pub width: f32,
}

impl Layout {
    /// 按字符数估算的常驻字节数，用于内存统计。
    pub fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.items.capacity() * std::mem::size_of::<LayoutItem>()
    }
}

/// 一个已加载的字体文件。
#[derive(Clone)]
struct Face {
    font: FontArc,
    path: PathBuf,
}

impl Face {
    fn load(path: &Path) -> Option<Self> {
        // 解析结果按路径全局缓存：同一文件只读盘、只解析一次。
        static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<FontArc>>>> =
            OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let font = {
            let mut cache = cache.lock().ok()?;
            match cache.get(path) {
                Some(font) => font.clone(),
                None => {
                    let font = map_font(path);
                    cache.insert(path.to_path_buf(), font.clone());
                    font
                }
            }
        }?;
        Some(Self {
            font,
            path: path.to_path_buf(),
        })
    }

    /// 该字体是否含有 `ch` 的字形；缺字时 cmap 返回 0 号 `.notdef`。
    fn has_glyph(&self, ch: char) -> bool {
        self.font.glyph_id(ch) != GlyphId(0)
    }
}

/// 把字体文件映射进地址空间并解析。
///
/// 映射出的内存要活到进程退出，因此各线程共用一份、不做回收。
fn map_font(path: &Path) -> Option<FontArc> {
    let bytes = match mapped_bytes(path) {
        Some(bytes) => bytes,
        // mmap 不可用（受限环境、文件被截断等）时退回整份读盘，行为与旧版一致。
        None => Box::leak(std::fs::read(path).ok()?.into_boxed_slice()),
    };
    FontArc::try_from_slice(bytes).ok()
}

/// 只读映射字体文件，返回与进程同寿的字节切片。
fn mapped_bytes(path: &Path) -> Option<&'static [u8]> {
    use std::os::fd::AsRawFd;

    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len() as usize;
    if len == 0 {
        return None;
    }
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ,
            libc::MAP_PRIVATE,
            file.as_raw_fd(),
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts(ptr as *const u8, len) })
}

/// 文本渲染器，带字形缓存与排版缓存。
pub struct TextEngine {
    face: Option<Face>,
    mono: Option<Face>,
    /// 已加载的缺字回退字体（中日韩等），按字形命中。
    fallbacks: Vec<Face>,
    /// 尚未加载的回退候选路径，真正遇到缺字时才读盘。
    pending: Vec<PathBuf>,
    cache: HashMap<(char, u32), Glyph>,
    mono_cache: HashMap<(char, u32), Glyph>,
    layouts: HashMap<LayoutKey, Layout>,
    layout_order: Vec<LayoutKey>,
    layout_capacity: usize,
    scale: f32,
    /// 构造时请求的正文字体家族，用于判断配置重载后要不要换引擎。
    family: String,
    /// 回退链按哪门语言排的；语言切换后据此重排，汉字的本地写法才跟着换。
    lang: yl_i18n::Lang,
    /// 实际加载到的字体路径，供 `yl doctor` 展示。
    pub loaded_path: Option<PathBuf>,
}

impl TextEngine {
    /// 按家族名加载正文字体；`mono_family` 用于终端与等宽场景。
    pub fn new(family: &str, mono_family: &str) -> Self {
        let mut engine = Self {
            face: None,
            mono: None,
            fallbacks: Vec::new(),
            pending: Vec::new(),
            cache: HashMap::new(),
            mono_cache: HashMap::new(),
            layouts: HashMap::new(),
            layout_order: Vec::new(),
            layout_capacity: DEFAULT_LAYOUT_CAPACITY,
            scale: 1.0,
            family: family.to_string(),
            lang: yl_i18n::lang(),
            loaded_path: None,
        };
        engine.face = resolve_face(family, SANS_FALLBACK);
        engine.mono = resolve_face(mono_family, MONO_FALLBACK);
        if engine.mono.is_none() {
            engine.mono =
                engine.face.as_ref().and_then(|f| Face::load(&f.path));
        }
        engine.pending =
            resolve_fallbacks(engine.face.as_ref(), engine.mono.as_ref());
        if let Some(face) = &engine.face {
            engine.loaded_path = Some(face.path.clone());
        }
        engine
    }

    /// 直接指定字体文件。
    pub fn from_path(path: &Path) -> Self {
        let face = Face::load(path);
        let pending = resolve_fallbacks(face.as_ref(), None);
        Self {
            loaded_path: face.as_ref().map(|f| f.path.clone()),
            face,
            mono: None,
            fallbacks: Vec::new(),
            pending,
            cache: HashMap::new(),
            mono_cache: HashMap::new(),
            layouts: HashMap::new(),
            layout_order: Vec::new(),
            layout_capacity: DEFAULT_LAYOUT_CAPACITY,
            scale: 1.0,
            family: String::new(),
            lang: yl_i18n::lang(),
        }
    }

    /// 是否成功加载到字体。
    pub fn has_font(&self) -> bool {
        self.face.is_some()
    }

    /// 构造时请求的正文字体家族。
    pub fn family(&self) -> &str {
        &self.family
    }

    /// 主字体实际解析到的文件（未解析到则为 `None`）。
    pub fn loaded_path(&self) -> Option<&Path> {
        self.loaded_path.as_deref()
    }

    /// 可用的缺字回退字体数量；为 0 说明中日韩字形没有来源。
    pub fn fallback_count(&self) -> usize {
        self.fallbacks.len() + self.pending.len()
    }

    /// 设置 DPI 缩放。
    pub fn set_scale(&mut self, scale: f32) {
        let scale = scale.clamp(0.5, 4.0);
        if (scale - self.scale).abs() > f32::EPSILON {
            self.scale = scale;
            self.cache.clear();
            self.mono_cache.clear();
            // 排版缓存里存的是像素前进宽度，缩放变了必须整体作废。
            self.layouts.clear();
            self.layout_order.clear();
        }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// 单行行高。
    pub fn line_height(&self, size: f32) -> f32 {
        let px = size * self.scale;
        match self.face.as_ref() {
            Some(face) => {
                let scaled = face.font.as_scaled(px_scale(face, px));
                (scaled.ascent() - scaled.descent() + scaled.line_gap()).max(px)
            }
            None => px * 1.3,
        }
    }

    /// 基线以上的高度。
    pub fn ascent(&self, size: f32) -> f32 {
        let px = size * self.scale;
        match self.face.as_ref() {
            Some(face) => face.font.as_scaled(px_scale(face, px)).ascent(),
            None => px * 0.8,
        }
    }

    /// 基线以下的高度（正数）。
    pub fn descent(&self, size: f32) -> f32 {
        let px = size * self.scale;
        match self.face.as_ref() {
            Some(face) => {
                face.font.as_scaled(px_scale(face, px)).descent().abs()
            }
            None => px * 0.2,
        }
    }

    /// 语言变了就按新语言重排回退链，同一码位的汉字换用对应语言的字形。
    fn sync_language(&mut self) {
        let lang = yl_i18n::lang();
        if lang == self.lang {
            return;
        }
        self.lang = lang;
        self.fallbacks.clear();
        self.pending =
            resolve_fallbacks(self.face.as_ref(), self.mono.as_ref());
        self.cache.clear();
        self.mono_cache.clear();
        self.layouts.clear();
        self.layout_order.clear();
    }

    /// 单行宽度。命中排版缓存时不会重新查字形。
    pub fn measure(&mut self, text: &str, size: f32) -> f32 {
        self.layout(text, size, false).width
    }

    /// 排版一次并缓存：`(文本, 字号, 字体)` → 逐字前进宽度 + 总宽。
    /// 返回的是克隆，代价只有一次 `Vec` 拷贝；换来的是滚动列表每帧不再重排。
    pub fn layout(&mut self, text: &str, size: f32, mono: bool) -> Layout {
        self.sync_language();
        let key = LayoutKey {
            text: text.to_string(),
            size: quantize(size * self.scale),
            mono: mono && self.mono.is_some(),
        };
        if let Some(layout) = self.layouts.get(&key) {
            return layout.clone();
        }

        let mut items = Vec::with_capacity(text.chars().count());
        let mut width = 0.0;
        for ch in text.chars() {
            let advance = self.advance(ch, size, key.mono);
            items.push(LayoutItem { ch, advance });
            width += advance;
        }
        let layout = Layout { items, width };

        if self.layout_capacity > 0 {
            self.layouts.insert(key.clone(), layout.clone());
            self.layout_order.push(key);
            while self.layouts.len() > self.layout_capacity {
                let Some(victim) = self.layout_order.first().cloned() else {
                    break;
                };
                self.layout_order.remove(0);
                self.layouts.remove(&victim);
            }
        }
        layout
    }

    /// 排版缓存容量上限（条数），0 表示不缓存。
    pub fn set_layout_capacity(&mut self, capacity: usize) {
        self.layout_capacity = capacity;
        if capacity == 0 {
            self.clear_layouts();
            return;
        }
        while self.layouts.len() > capacity {
            let Some(victim) = self.layout_order.first().cloned() else {
                break;
            };
            self.layout_order.remove(0);
            self.layouts.remove(&victim);
        }
    }

    pub fn layout_capacity(&self) -> usize {
        self.layout_capacity
    }

    /// 当前缓存了多少条排版结果。
    pub fn cached_layouts(&self) -> usize {
        self.layouts.len()
    }

    /// 排版缓存占用的近似字节数，供 `yl doctor --mem` 展示。
    pub fn layout_bytes(&self) -> usize {
        self.layouts
            .iter()
            .map(|(key, layout)| layout.bytes() + key.text.len())
            .sum()
    }

    /// 清空排版缓存。
    pub fn clear_layouts(&mut self) {
        self.layouts.clear();
        self.layout_order.clear();
    }

    /// 按已排好的结果绘制，不再逐字查前进宽度。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_layout(
        &mut self,
        canvas: &mut Canvas,
        layout: &Layout,
        x: f32,
        baseline: f32,
        size: f32,
        color: Color,
        mono: bool,
    ) -> f32 {
        self.sync_language();
        let mut pen = x;
        for item in &layout.items {
            // 借用 `self` 只为取出字形，块结束后立刻释放。
            let advance = {
                match self.glyph(item.ch, size, mono) {
                    Some(glyph) => {
                        let gx = (pen + glyph.left as f32).round() as i32;
                        let gy = (baseline + glyph.top as f32).round() as i32;
                        canvas.blit_coverage(
                            gx,
                            gy,
                            glyph.width,
                            glyph.height,
                            &glyph.bitmap,
                            color,
                        );
                        Some(glyph.advance)
                    }
                    None => None,
                }
            };
            pen += advance.unwrap_or(item.advance);
        }
        pen - x
    }

    /// 等宽字体的单字符前进宽度。
    pub fn mono_advance(&mut self, size: f32) -> f32 {
        self.advance('M', size, true)
    }

    /// 在基线位置绘制单行文本，返回前进宽度。
    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        x: f32,
        baseline: f32,
        size: f32,
        color: Color,
    ) -> f32 {
        self.draw_mono(canvas, text, x, baseline, size, color, false)
    }

    /// 同上，但强制使用等宽字体。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_mono(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        x: f32,
        baseline: f32,
        size: f32,
        color: Color,
        mono: bool,
    ) -> f32 {
        let layout = self.layout(text, size, mono);
        self.draw_layout(canvas, &layout, x, baseline, size, color, mono)
    }

    /// 在矩形内水平居中、垂直居中绘制单行文本。
    pub fn draw_centered(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        rect: Rect,
        size: f32,
        color: Color,
    ) {
        let width = self.measure(text, size);
        let x = rect.x + (rect.w - width) * 0.5;
        let baseline =
            rect.y + (rect.h + self.ascent(size) - self.descent(size)) * 0.5;
        self.draw(canvas, text, x, baseline, size, color);
    }

    /// 在矩形内左对齐绘制，超出部分截断并补省略号。
    pub fn draw_ellipsized(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        rect: Rect,
        size: f32,
        color: Color,
    ) {
        let fitted = self.ellipsize(text, rect.w, size);
        let baseline =
            rect.y + (rect.h + self.ascent(size) - self.descent(size)) * 0.5;
        self.draw(canvas, &fitted, rect.x, baseline, size, color);
    }

    /// 在矩形内右对齐绘制，超出部分截断并补省略号。
    pub fn draw_right(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        rect: Rect,
        size: f32,
        color: Color,
    ) {
        let fitted = self.ellipsize(text, rect.w, size);
        let width = self.measure(&fitted, size);
        let baseline =
            rect.y + (rect.h + self.ascent(size) - self.descent(size)) * 0.5;
        self.draw(canvas, &fitted, rect.right() - width, baseline, size, color);
    }

    /// 截断到指定宽度。
    pub fn ellipsize(
        &mut self,
        text: &str,
        max_width: f32,
        size: f32,
    ) -> String {
        if max_width <= 0.0 {
            return String::new();
        }
        if self.measure(text, size) <= max_width {
            return text.to_string();
        }
        let ellipsis = "…";
        let ellipsis_width = self.measure(ellipsis, size);
        let mut out = String::new();
        let mut width = 0.0;
        for ch in text.chars() {
            let advance = self.advance(ch, size, false);
            if width + advance + ellipsis_width > max_width {
                break;
            }
            out.push(ch);
            width += advance;
        }
        out.push_str(ellipsis);
        out
    }

    /// 按宽度折行，`max_lines` 之后的文本截断。
    pub fn wrap(
        &mut self,
        text: &str,
        max_width: f32,
        size: f32,
        max_lines: usize,
    ) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        if max_width <= 0.0 {
            return lines;
        }

        for raw in text.split('\n') {
            let mut current = String::new();
            for word in raw.split_inclusive(|c: char| c.is_whitespace()) {
                let mut candidate = current.clone();
                candidate.push_str(word);
                if self.measure(candidate.trim_end(), size) <= max_width {
                    current = candidate;
                    continue;
                }
                if !current.trim_end().is_empty() {
                    let line = current.trim_end().to_string();
                    lines.push(self.ellipsize(&line, max_width, size));
                }
                current = word.trim_start().to_string();
            }
            if !current.trim_end().is_empty() || raw.is_empty() {
                let line = current.trim_end().to_string();
                lines.push(self.ellipsize(&line, max_width, size));
            }
        }

        if lines.len() > max_lines {
            lines.truncate(max_lines);
            if let Some(last) = lines.last_mut() {
                let marker = "…";
                let room = (max_width - self.measure(marker, size)).max(0.0);
                let fitted = self.ellipsize(last, room, size);
                let fitted = fitted.trim_end_matches('…').to_string();
                *last = format!("{fitted}{marker}");
            }
        }
        lines
    }

    fn advance(&mut self, ch: char, size: f32, mono: bool) -> f32 {
        match self.glyph(ch, size, mono) {
            Some(glyph) => glyph.advance,
            None => size * self.scale * if mono { 0.6 } else { 0.55 },
        }
    }

    fn glyph(&mut self, ch: char, size: f32, mono: bool) -> Option<&Glyph> {
        let key = (ch, quantize(size * self.scale));
        let use_mono = mono && self.mono.is_some();

        if use_mono {
            if !self.mono_cache.contains_key(&key) {
                let raster = self.raster(ch, size, true)?;
                self.mono_cache.insert(key, raster);
            }
            return self.mono_cache.get(&key);
        }

        if !self.cache.contains_key(&key) {
            let raster = self.raster(ch, size, false)?;
            self.cache.insert(key, raster);
        }
        self.cache.get(&key)
    }

    /// 按「主字体 → 缺字回退」的顺序找第一个真正含有该字形的字体。
    fn raster(&mut self, ch: char, size: f32, mono: bool) -> Option<Glyph> {
        let px = size * self.scale;
        let use_mono = mono && self.mono.is_some();
        // `Face` 克隆只加引用计数，先取出所有权才能接着可变借用 `self`。
        let primary = if use_mono {
            self.mono.clone().or_else(|| self.face.clone())
        } else {
            self.face.clone().or_else(|| self.mono.clone())
        };
        if let Some(face) = &primary {
            if face.has_glyph(ch) {
                return rasterize(face, ch, px);
            }
        }
        if let Some(glyph) = self.raster_fallback(ch, px) {
            return Some(glyph);
        }
        // 所有字体都没有该字形：仍用主字体光栅化，交给 `.notdef` 显示。
        primary.as_ref().and_then(|face| rasterize(face, ch, px))
    }

    /// 在回退字体里找字形；候选字体按需加载，没遇到缺字就不占内存。
    fn raster_fallback(&mut self, ch: char, px: f32) -> Option<Glyph> {
        if let Some(face) =
            self.fallbacks.iter().find(|face| face.has_glyph(ch))
        {
            return rasterize(face, ch, px);
        }
        while !self.pending.is_empty() {
            let path = self.pending.remove(0);
            let Some(face) = Face::load(&path) else {
                continue;
            };
            let covered = face.has_glyph(ch);
            self.fallbacks.push(face);
            if covered {
                let face = self.fallbacks.last()?;
                return rasterize(face, ch, px);
            }
        }
        None
    }
}

/// `px` 是字号（em 高），换算成 `ab_glyph` 的 `PxScale`（行高尺度）。
fn px_scale(face: &Face, px: f32) -> PxScale {
    let units_per_em = face.font.units_per_em().unwrap_or(1000.0);
    let height = face.font.height_unscaled();
    PxScale::from(px * height / units_per_em)
}

fn rasterize(face: &Face, ch: char, px: f32) -> Option<Glyph> {
    let scale = px_scale(face, px);
    let scaled = face.font.as_scaled(scale);
    let id = face.font.glyph_id(ch);
    let advance = scaled.h_advance(id);
    let blank = Glyph {
        left: 0,
        top: 0,
        width: 0,
        height: 0,
        advance,
        bitmap: Vec::new(),
    };
    // 空格、制表符这类没有轮廓的字形只有前进宽度。
    let Some(outlined) = face.font.outline_glyph(ab_glyph::Glyph {
        id,
        scale,
        position: point(0.0, 0.0),
    }) else {
        return Some(blank);
    };
    let bounds = outlined.px_bounds();
    let width = bounds.width() as usize;
    let height = bounds.height() as usize;
    if width == 0 || height == 0 {
        return Some(blank);
    }
    let mut bitmap = vec![0u8; width * height];
    outlined.draw(|x, y, coverage| {
        let value = (coverage * 255.0).clamp(0.0, 255.0) as u8;
        bitmap[y as usize * width + x as usize] = value;
    });
    Some(Glyph {
        left: bounds.min.x.round() as i32,
        top: bounds.min.y.round() as i32,
        width,
        height,
        advance,
        bitmap,
    })
}

fn quantize(px: f32) -> u32 {
    (px * 4.0).round().max(1.0) as u32
}

fn resolve_face(family: &str, fallback: &[&str]) -> Option<Face> {
    let mut candidates: Vec<String> = Vec::new();
    let normalized = normalize(family);
    if !normalized.is_empty() {
        candidates.push(normalized);
    }
    candidates.extend(fallback.iter().map(|s| s.to_string()));
    candidates.push("monospace".to_string());
    candidates.push("sans-serif".to_string());

    for candidate in candidates {
        if let Some(path) = find_font_file(&candidate) {
            if let Some(face) = Face::load(&path) {
                // 只在首次解析时留痕：重载会重建引擎，每次都打一遍会把日志
                // 淹成清一色的「resolved font」，真正的问题反而看不见。
                static ONCE: std::sync::OnceLock<
                    std::sync::Mutex<std::collections::HashSet<String>>,
                > = std::sync::OnceLock::new();
                let set = ONCE.get_or_init(|| {
                    std::sync::Mutex::new(std::collections::HashSet::new())
                });
                if set
                    .lock()
                    .map(|mut set| set.insert(family.to_string()))
                    .unwrap_or(true)
                {
                    eprintln!("[yl-ui] resolved font '{family}' via candidate '{candidate}' -> {}", path.display());
                }
                return Some(face);
            }
        }
    }
    eprintln!("[yl-ui] FATAL: no font found for '{family}'");
    None
}

fn normalize(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 解析缺字回退候选。
fn resolve_fallbacks(
    primary: Option<&Face>,
    mono: Option<&Face>,
) -> Vec<PathBuf> {
    let mut known: Vec<PathBuf> = Vec::new();
    for face in primary.into_iter().chain(mono) {
        known.push(face.path.clone());
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut push = |path: PathBuf, candidates: &mut Vec<PathBuf>| {
        if known.contains(&path) {
            return;
        }
        known.push(path.clone());
        candidates.push(path);
    };

    for family in cjk_chain(yl_i18n::lang()) {
        if let Some(path) = find_font_file(family) {
            push(path, &mut candidates);
        }
    }
    // 候选家族都没命中时，交给 fontconfig 按字符集挑一个（覆盖发行版差异）。
    if candidates.is_empty() {
        if let Some(path) = find_font_by_charset() {
            push(path, &mut candidates);
        }
    }
    if candidates.is_empty() {
        eprintln!("[yl-ui] WARN: 未找到中文字体，中日韩字形将无法显示");
    }
    candidates
}

/// 用 fontconfig 按字符集挑一个含「中」的字体文件。
fn find_font_by_charset() -> Option<PathBuf> {
    let output = std::process::Command::new("fc-match")
        .arg(":charset=4e2d")
        .arg("--format=%{file}")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() {
        return None;
    }
    Some(PathBuf::from(path))
}

/// 家族名 → 字体文件路径，进程内记忆。
fn find_font_file(family: &str) -> Option<PathBuf> {
    static CACHE: std::sync::OnceLock<
        std::sync::RwLock<std::collections::HashMap<String, Option<PathBuf>>>,
    > = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        std::sync::RwLock::new(std::collections::HashMap::new())
    });
    if let Some(hit) =
        cache.read().ok().and_then(|map| map.get(family).cloned())
    {
        return hit;
    }
    let found = lookup_font_file(family);
    if let Ok(mut map) = cache.write() {
        map.insert(family.to_string(), found.clone());
    }
    found
}

fn lookup_font_file(family: &str) -> Option<PathBuf> {
    for dir in FONT_DIRS {
        let root = if let Some(rest) = dir.strip_prefix("~/") {
            yl_core::paths::home().join(rest)
        } else {
            PathBuf::from(dir)
        };
        if !root.is_dir() {
            continue;
        }
        if let Some(path) = scan_dir(&root, family, 0) {
            return Some(path);
        }
    }
    find_font_via_fcmatch(family)
}

fn find_font_via_fcmatch(family: &str) -> Option<PathBuf> {
    // `fc-match` 是模糊匹配：查 `Inter` 也会返回一个「最接近」的字体文件。
    // 若不加校验，回退链的第一个候选就会「命中」某个不相干的字体，后面的
    // 候选永远轮不到。这里取回匹配到的家族名，与请求家族逐项比对，只有真正
    // 相等才算命中；通用家族（sans-serif / monospace）本来即兜底，不校验。
    let output = std::process::Command::new("fc-match")
        .arg(family)
        .arg("--format=%{family}\t%{file}")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let (matched, path) = stdout.split_once('\t')?;
    if path.is_empty() {
        return None;
    }
    if !is_generic_family(family) && !family_matches(matched, family) {
        return None;
    }
    Some(PathBuf::from(path))
}

/// 通用家族名：由 fontconfig 决定具体字体，不做严格比对。
fn is_generic_family(family: &str) -> bool {
    matches!(
        normalize(family).as_str(),
        "sansserif"
            | "serif"
            | "monospace"
            | "mono"
            | "sans"
            | "systemui"
            | "cursive"
            | "fantasy"
    )
}

/// `fc-match` 返回的家族名可能是一个逗号分隔的列表（含本地化别名），
/// 只要其中任意一项与请求家族规范化后相等即算命中。
fn family_matches(matched: &str, requested: &str) -> bool {
    let wanted = normalize(requested);
    matched.split(',').any(|name| normalize(name) == wanted)
}

fn scan_dir(dir: &Path, family: &str, depth: usize) -> Option<PathBuf> {
    let mut best: Option<(i32, PathBuf)> = None;
    scan_collect(dir, family, depth, &mut best);
    best.map(|(_, path)| path)
}

fn scan_collect(
    dir: &Path,
    family: &str,
    depth: usize,
    best: &mut Option<(i32, PathBuf)>,
) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan_collect(&path, family, depth + 1, best);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matches!(ext.as_str(), "ttf" | "otf" | "ttc") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let normalized = normalize(&stem);
        if !normalized.contains(family) {
            continue;
        }
        let score = weight_score(&normalized);
        if best.as_ref().map_or(true, |(current, _)| score < *current) {
            *best = Some((score, path));
        }
    }
}

/// 同一家族下挑字重的优先级：Regular 最稳，细体/斜体最不适合正文。
fn weight_score(normalized: &str) -> i32 {
    if normalized.contains("italic") || normalized.contains("oblique") {
        return 100;
    }
    if normalized.contains("extralight") || normalized.contains("ultralight") {
        return 80;
    }
    if normalized.contains("thin") {
        return 70;
    }
    if normalized.contains("light") {
        return 60;
    }
    if normalized.contains("black") || normalized.contains("heavy") {
        return 50;
    }
    if normalized.contains("bold") {
        return 40;
    }
    if normalized.contains("medium") || normalized.contains("semibold") {
        return 20;
    }
    if normalized.contains("book") || normalized.contains("normal") {
        return 5;
    }
    if normalized.contains("regular") {
        return 0;
    }
    10
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cjk_chain_puts_current_language_first() {
        // 繁体界面用台湾字形，日文用日文字形；同码位换语言即换写法。
        assert_eq!(cjk_chain(yl_i18n::Lang::Zh)[0], "sourcehansanscn");
        assert_eq!(cjk_chain(yl_i18n::Lang::ZhHant)[0], "sourcehansanstw");
        assert_eq!(cjk_chain(yl_i18n::Lang::Ja)[0], "sourcehansansjp");
        assert_eq!(cjk_chain(yl_i18n::Lang::Ko)[0], "sourcehansanskr");
        let chain = cjk_chain(yl_i18n::Lang::ZhHant);
        let mut seen = chain.clone();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), chain.len(), "候选链不应重复");
    }

    #[test]
    fn normalize_strips_separators() {
        assert_eq!(
            normalize("JetBrainsMono Nerd Font"),
            "jetbrainsmononerdfont"
        );
        assert_eq!(normalize("Noto Sans CJK SC"), "notosanscjksc");
    }

    #[test]
    fn mapped_bytes_reads_a_file_and_rejects_missing_ones() {
        // 映射出来的内容必须与磁盘逐字节一致，否则字体解析会拿到半份表。
        let path = std::env::temp_dir().join("yl-ui-mapped-bytes.bin");
        std::fs::write(&path, b"hello font").expect("写临时文件");
        let bytes = mapped_bytes(&path).expect("普通文件应能映射");
        assert_eq!(bytes, b"hello font");
        let _ = std::fs::remove_file(&path);
        assert!(mapped_bytes(&path).is_none(), "缺失文件应返回 None");
    }

    #[test]
    fn empty_file_has_no_mapping() {
        // 零长映射在 mmap 上是 EINVAL，提前挡住，免得退回读盘路径。
        let path = std::env::temp_dir().join("yl-ui-empty-font.bin");
        std::fs::write(&path, b"").expect("写空文件");
        assert!(mapped_bytes(&path).is_none());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn fuzzy_fc_match_is_rejected() {
        // fc-match 对不存在的家族会返回一个「最接近」的字体，必须识别成未命中
        assert!(!family_matches("Nimbus Sans", "inter"));
        assert!(family_matches("Adwaita Sans", "Adwaita Sans"));
        // 家族列表里含本地化别名时，任意一项相等即算命中
        assert!(family_matches(
            "Source Han Sans CN,思源黑体 CN",
            "sourcehansanscn"
        ));
    }

    #[test]
    fn generic_families_skip_strict_match() {
        assert!(is_generic_family("sans-serif"));
        assert!(is_generic_family("monospace"));
        assert!(!is_generic_family("inter"));
    }

    #[test]
    fn regular_beats_extra_light_and_italic() {
        let regular = weight_score("sourcehansanscnregular");
        let extra_light = weight_score("sourcehansanscnextralight");
        let italic = weight_score("sourcehansanscnitalic");
        assert!(regular < extra_light, "Regular 应优先于 ExtraLight");
        assert!(regular < italic, "Regular 应优先于 Italic");
    }

    #[test]
    fn ellipsize_respects_width() {
        let mut engine = TextEngine::new("Inter", "JetBrains Mono");
        let long = "a very long window title that will not fit";
        let fitted = engine.ellipsize(long, 80.0, 12.0);
        assert!(fitted.ends_with('…'), "实际：{fitted}");
        assert!(engine.measure(&fitted, 12.0) <= 80.0 + 1.0);
    }

    #[test]
    fn wrap_breaks_on_spaces() {
        let mut engine = TextEngine::new("Inter", "JetBrains Mono");
        let lines = engine.wrap(
            "hello world this is a notification body",
            60.0,
            12.0,
            4,
        );
        assert!(!lines.is_empty());
        assert!(lines.len() <= 4);
        for line in &lines {
            assert!(engine.measure(line, 12.0) <= 62.0, "行超宽：{line}");
        }
    }

    #[test]
    fn short_text_is_untouched() {
        let mut engine = TextEngine::new("Inter", "JetBrains Mono");
        assert_eq!(engine.ellipsize("hi", 200.0, 12.0), "hi");
    }

    #[test]
    fn layout_reports_advance_per_char() {
        let mut engine = TextEngine::new("Inter", "JetBrains Mono");
        let layout = engine.layout("abc", 12.0, false);
        assert_eq!(layout.items.len(), 3, "每个字符都要有一条排版记录");
        let sum: f32 = layout.items.iter().map(|item| item.advance).sum();
        assert!((sum - layout.width).abs() < 0.01, "总宽应等于逐字前进之和");
        assert!(layout.width > 0.0);
    }

    #[test]
    fn layout_is_cached_and_reused() {
        let mut engine = TextEngine::new("Inter", "JetBrains Mono");
        assert_eq!(engine.cached_layouts(), 0);
        let first = engine.layout("Settings", 13.0, false);
        assert_eq!(engine.cached_layouts(), 1);
        let second = engine.layout("Settings", 13.0, false);
        assert_eq!(engine.cached_layouts(), 1, "相同输入不该重复入缓存");
        assert!((first.width - second.width).abs() < f32::EPSILON);
    }

    #[test]
    fn layout_cache_is_bounded() {
        let mut engine = TextEngine::new("Inter", "JetBrains Mono");
        engine.set_layout_capacity(2);
        for text in ["one", "two", "three", "four"] {
            engine.layout(text, 12.0, false);
        }
        assert_eq!(engine.cached_layouts(), 2, "超出容量应淘汰旧条目");
        assert_eq!(engine.layout_capacity(), 2);
    }

    #[test]
    fn layout_capacity_zero_disables_cache() {
        let mut engine = TextEngine::new("Inter", "JetBrains Mono");
        engine.set_layout_capacity(0);
        engine.layout("anything", 12.0, false);
        assert_eq!(engine.cached_layouts(), 0);
        assert_eq!(engine.layout_bytes(), 0);
    }

    #[test]
    fn scale_change_drops_layout_cache() {
        let mut engine = TextEngine::new("Inter", "JetBrains Mono");
        engine.layout("HiDPI", 12.0, false);
        assert_eq!(engine.cached_layouts(), 1);
        engine.set_scale(2.0);
        assert_eq!(engine.cached_layouts(), 0, "缩放变了排版结果就失效");
        let wider = engine.layout("HiDPI", 12.0, false);
        assert!(wider.width > 0.0);
    }

    #[test]
    fn draw_layout_advances_pen_by_width() {
        let mut engine = TextEngine::new("Inter", "JetBrains Mono");
        let layout = engine.layout("ok", 12.0, false);
        let mut canvas = Canvas::new(64, 32);
        let advanced = engine.draw_layout(
            &mut canvas,
            &layout,
            2.0,
            20.0,
            12.0,
            Color::WHITE,
            false,
        );
        assert!((advanced - layout.width).abs() < 0.01);
    }

    #[test]
    fn cjk_glyph_falls_back_to_chinese_face() {
        let mut engine = TextEngine::new("Inter", "JetBrains Mono");
        if engine.fallback_count() == 0 {
            // 环境里没有任何中文字体时无从回退，跳过。
            return;
        }
        let glyph = engine.glyph('中', 13.0, false).expect("应能取到字形");
        assert!(
            glyph.width > 0 && glyph.height > 0,
            "回退后应得到非空位图，而不是空的 .notdef"
        );
        assert!(glyph.advance > 0.0, "汉字应有正常前进宽度");
    }
}
