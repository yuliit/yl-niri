//! 单行输入框：一份文本、一个光标、一段预编辑，全桌面共用这一份实现。
//!
//! 桌面上有输入框的地方——启动器搜索、开始菜单、剪贴板过滤、设置页的搜索
//! 框——原来各自攥着一个 `String`，靠 `push` / `pop` 改字，光标只能停在末尾，
//! 预编辑串没有地方放。输入法要接进来，就得每处都补一遍「预编辑画在哪、
//! 光标报哪个坐标、协议给的字节量怎么折算成字符」，同样的活干好几遍。
//!
//! 这里把它收成一个 [`Field`]：文本 + 按字符计的光标 + 预编辑串。组件只需
//! 给出输入框的内容矩形，光标位置、预编辑排布、输入法结果落字都由这里算，
//! 输入法接线只剩「把事件转给 [`Field`]、把光标矩形报给合成器」两步。
//!
//! 光标用字符下标而不是字节下标：中文一个字符占三个字节，按字节挪光标会
//! 停在一个字的中间，插进去的字会把前一个字劈成两半。

use crate::geom::{radius_all, Rect};
use crate::paint::Canvas;
use crate::style::Tokens;
use crate::text::TextEngine;

/// 光标竖条的宽度：两像素在 1x 与 2x 缩放下都是一条清晰的细线。
const CARET_W: f32 = 2.0;

/// 光标与文本之间留的空隙，避免竖条压住相邻那个字的一角。
const CARET_GAP: f32 = 1.0;

/// 光标竖条上下留白的比例，乘内容高度；小框里自动收窄，不会只剩一条缝。
const CARET_INSET: f32 = 0.28;

/// 单行输入框的文本、光标与预编辑。
///
/// `Deref` 到 `str`：判断空、转小写、喂给过滤器这些只读操作用起来跟原来的
/// `String` 字段一模一样，调用点不必改写成 `field.text()`。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    text: String,
    /// 光标位置，按字符计；`0` 在最前，`text.chars().count()` 在最后。
    caret: usize,
    /// 输入法正在拼写、还没定稿的串。它不属于正文，上屏时才写进 `text`。
    preedit: String,
    /// 预编辑串里的插入点，按**字节**、相对串首，直接取协议给的 `cursor_end`。
    /// 拼写期间光标停在这里：输入法报「在串尾」时就画在串尾，报在中间也能跟。
    preedit_caret: usize,
}

impl Field {
    pub fn new() -> Self {
        Self::default()
    }

    /// 带初值构造，光标落在末尾（预填内容的光标惯例位置）。
    pub fn with_text(text: impl Into<String>) -> Self {
        let text = text.into();
        let caret = text.chars().count();
        Self {
            text,
            caret,
            preedit: String::new(),
            preedit_caret: 0,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// 整段换掉，光标跟着落到新文本末尾。
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.drop_preedit();
        self.caret = self.text.chars().count();
    }

    /// 清空正文、预编辑与光标。
    pub fn clear(&mut self) {
        self.text.clear();
        self.drop_preedit();
        self.caret = 0;
    }

    /// 丢掉预编辑串，连同串内光标：正文一动，这一轮拼写就结束了。
    fn drop_preedit(&mut self) {
        self.preedit.clear();
        self.preedit_caret = 0;
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// 光标位置，按字符计。
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// 正在拼写的预编辑串；空串表示没在拼写。
    pub fn preedit(&self) -> &str {
        &self.preedit
    }

    pub fn composing(&self) -> bool {
        !self.preedit.is_empty()
    }

    /// 在光标处插入一个字符。
    pub fn insert_char(&mut self, ch: char) {
        self.insert_str(&ch.to_string());
    }

    /// 在光标处插入一段文本。
    ///
    /// 单行输入框不能有换行：上屏文本里带的换行与制表符一律折成空格，否则
    /// 光标会跑到第二行去，而绘制只画一行。
    pub fn insert_str(&mut self, value: &str) {
        let cleaned: String = value
            .chars()
            .map(|ch| match ch {
                '\n' | '\r' | '\t' => ' ',
                _ => ch,
            })
            .collect();
        if cleaned.is_empty() {
            return;
        }
        self.drop_preedit();
        let at = self.byte_at(self.caret);
        self.text.insert_str(at, &cleaned);
        self.caret += cleaned.chars().count();
    }

    /// 退格：删光标前一个字符。没有可删的返回 `false`。
    pub fn backspace(&mut self) -> bool {
        self.drop_preedit();
        if self.caret == 0 {
            return false;
        }
        let from = self.byte_at(self.caret - 1);
        let to = self.byte_at(self.caret);
        self.text.replace_range(from..to, "");
        self.caret -= 1;
        true
    }

    /// 正向删除：删光标处那个字符。没有可删的返回 `false`。
    pub fn delete_forward(&mut self) -> bool {
        self.drop_preedit();
        if self.caret >= self.char_count() {
            return false;
        }
        let from = self.byte_at(self.caret);
        let to = self.byte_at(self.caret + 1);
        self.text.replace_range(from..to, "");
        true
    }

    /// 输入法改写已上屏内容：删掉光标前 `before` 个**字节**、后 `after` 个。
    ///
    /// 协议给的是字节数，这里折算成字符数再删：中文一个字三个字节，直接按
    /// 字节切片会切在字的中间。预编辑串一并清掉——输入法既然开始改正文，
    /// 就说明这一轮拼写已经结束。
    pub fn delete_surrounding(&mut self, before: u32, after: u32) -> bool {
        self.drop_preedit();
        let head = chars_from_end(self.before(), before as usize);
        let tail = chars_from_start(self.after(), after as usize);
        let start = self.caret.saturating_sub(head);
        let end = (self.caret + tail).min(self.char_count());
        if end <= start {
            return false;
        }
        let from = self.byte_at(start);
        let to = self.byte_at(end);
        self.text.replace_range(from..to, "");
        self.caret = start;
        true
    }

    /// 光标左右挪，`delta` 为负往左。到头就停住。
    pub fn move_caret(&mut self, delta: isize) {
        let target = self.caret as isize + delta;
        self.caret = target.clamp(0, self.char_count() as isize) as usize;
    }

    pub fn move_home(&mut self) {
        self.caret = 0;
    }

    pub fn move_end(&mut self) {
        self.caret = self.char_count();
    }

    /// 输入法下发的预编辑串与串内插入点。返回是否真的变了，没变就不必重绘。
    ///
    /// `cursor` 是协议 `cursor_end`，按字节、相对串首；负数表示输入法要求
    /// 隐藏光标，这时没有更好的落点，按串尾算。落点不在字符边界上（协议给
    /// 的字节数切在字中间）时同样退回串尾，宁可光标靠后也不切坏一个汉字。
    pub fn set_preedit(&mut self, text: &str, cursor: i32) -> bool {
        let caret = preedit_caret(text, cursor);
        if self.preedit == text && self.preedit_caret == caret {
            return false;
        }
        self.preedit.clear();
        self.preedit.push_str(text);
        self.preedit_caret = caret;
        true
    }

    /// 输入法定稿：清掉预编辑，把文本写进正文。返回是否真的变了。
    pub fn commit(&mut self, text: &str) -> bool {
        let had = !self.preedit.is_empty();
        self.drop_preedit();
        if text.is_empty() {
            return had;
        }
        self.insert_str(text);
        true
    }

    /// 光标竖条的矩形，坐标即合成器要的「光标在哪」。
    ///
    /// 拼写期间光标跟在预编辑串末尾，候选窗也就贴在拼出来的那一串后面。
    /// 文本宽过内容区时整体左推，保证光标始终留在框里；推送量同时作用在
    /// 文本绘制上，画面与光标不会错位。
    pub fn caret_rect(
        &self,
        text: &mut TextEngine,
        content: Rect,
        size: f32,
    ) -> Rect {
        let (x, shift) = self.caret_x(text, content, size);
        let inset = content.h * CARET_INSET;
        Rect::new(
            x - shift,
            content.y + inset,
            CARET_W,
            (content.h - inset * 2.0).max(1.0),
        )
    }

    /// 在 `content` 里画正文、预编辑与光标，返回光标矩形。
    ///
    /// 排布顺序是「光标前正文 → 预编辑串里光标前的部分 → 光标 → 预编辑串
    /// 其余部分（整串底下加一条下划线）→ 光标后正文」。输入法把光标报在
    /// 串尾（fcitx5 就是这么报的，见 `set_preedit` 的说明）时，屏幕上永远是
    /// 文字在前、光标在后，上屏那一刻光标原地不动。
    pub fn draw(
        &self,
        canvas: &mut Canvas,
        text: &mut TextEngine,
        content: Rect,
        size: f32,
        tokens: &Tokens,
        caret_on: bool,
    ) -> Rect {
        // 三段的宽度都要先量出来：光标坐标里含着「光标前的预编辑」，正文
        // 起点得把它连同光标前正文一起扣掉。
        let before_w = text.measure(self.before(), size);
        let head = self.preedit_before();
        let head_w = text.measure(head, size);
        let tail = self.preedit_after();
        let tail_w = text.measure(tail, size);
        let (x, shift) = self.caret_x(text, content, size);
        let baseline = content.y
            + (content.h + text.ascent(size) - text.descent(size)) * 0.5;
        let x0 = x - shift - before_w - head_w;

        // 滚出内容区的部分不能画到相邻控件上，临时套一层裁剪。
        let previous = canvas.clip();
        canvas.set_clip(Some(previous.intersect(content)));

        let used = text.draw(
            canvas,
            self.before(),
            x0,
            baseline,
            size,
            tokens.on_surface,
        );
        if !self.preedit.is_empty() {
            text.draw(
                canvas,
                head,
                x0 + used,
                baseline,
                size,
                tokens.on_surface,
            );
            text.draw(
                canvas,
                tail,
                x0 + used + head_w,
                baseline,
                size,
                tokens.on_surface,
            );
            canvas.fill_rect(
                Rect::new(
                    x0 + used,
                    content.bottom() - 1.0,
                    head_w + tail_w,
                    1.0,
                ),
                tokens.primary,
            );
        }
        text.draw(
            canvas,
            self.after(),
            x0 + used + head_w + tail_w,
            baseline,
            size,
            tokens.on_surface,
        );

        canvas.set_clip(Some(previous));

        let caret = self.caret_rect(text, content, size);
        if caret_on {
            canvas.fill_rounded_rect(caret, radius_all(1.0), tokens.primary);
        }
        caret
    }

    /// 光标在内容区里的横坐标，以及为把光标留在框内所需的左推量。
    ///
    /// 坐标算的是光标本身，也就是预编辑串里的插入点（正常就在串尾）；预编辑
    /// 还没定稿但已经占了宽度，光标得跟着它走，否则拼写时竖条会压在拼音的
    /// 首字母上，看起来像文字排在光标后面。
    fn caret_x(
        &self,
        text: &mut TextEngine,
        content: Rect,
        size: f32,
    ) -> (f32, f32) {
        let x = content.x
            + text.measure(self.before(), size)
            + text.measure(self.preedit_before(), size);
        let limit = (content.right() - CARET_W - CARET_GAP).max(content.x);
        match x > limit {
            true => (x, x - limit),
            false => (x, 0.0),
        }
    }

    /// 预编辑串里光标之前的部分。
    fn preedit_before(&self) -> &str {
        &self.preedit[..self.preedit_caret]
    }

    /// 预编辑串里光标之后的部分。
    fn preedit_after(&self) -> &str {
        &self.preedit[self.preedit_caret..]
    }

    /// 光标前的文本。
    fn before(&self) -> &str {
        let end = self.byte_at(self.caret);
        &self.text[..end]
    }

    /// 光标后的文本。
    fn after(&self) -> &str {
        let start = self.byte_at(self.caret);
        &self.text[start..]
    }

    fn char_count(&self) -> usize {
        self.text.chars().count()
    }

    /// 第 `col` 个字符的字节偏移；越界时收到末尾。
    fn byte_at(&self, col: usize) -> usize {
        self.text
            .char_indices()
            .nth(col)
            .map(|(index, _)| index)
            .unwrap_or(self.text.len())
    }
}

/// 协议给的预编辑插入点折算成「串内字节下标」，结果一定落在字符边界上。
///
/// 输入法报负数是要隐藏光标，报超界或切在字中间都不该照单全收：这两种情况
/// 统一退回串尾——宁可光标靠后，也不让切片切坏一个汉字。
fn preedit_caret(text: &str, cursor: i32) -> usize {
    let cursor = usize::try_from(cursor).unwrap_or(usize::MAX);
    match cursor <= text.len() && text.is_char_boundary(cursor) {
        true => cursor,
        false => text.len(),
    }
}

/// `text` 里从头算能装进 `bytes` 字节的字符数。
fn chars_from_start(text: &str, bytes: usize) -> usize {
    let mut used = 0;
    let mut chars = 0;
    for ch in text.chars() {
        used += ch.len_utf8();
        if used > bytes {
            break;
        }
        chars += 1;
    }
    chars
}

/// `text` 里从尾算能装进 `bytes` 字节的字符数。
///
/// 光标前那一段要从尾部数：中文一个字三个字节，从头数会把「前面」的字当成
/// 要删的那几个。
fn chars_from_end(text: &str, bytes: usize) -> usize {
    let mut used = 0;
    let mut chars = 0;
    for ch in text.chars().rev() {
        used += ch.len_utf8();
        if used > bytes {
            break;
        }
        chars += 1;
    }
    chars
}

impl std::ops::Deref for Field {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

impl From<&str> for Field {
    fn from(text: &str) -> Self {
        Self::with_text(text)
    }
}

impl From<String> for Field {
    fn from(text: String) -> Self {
        Self::with_text(text)
    }
}

impl PartialEq<str> for Field {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for Field {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_appends_at_caret() {
        let mut field = Field::new();
        field.insert_char('启');
        field.insert_char('动');
        assert_eq!(field.text(), "启动");
        assert_eq!(field.caret(), 2);
    }

    #[test]
    fn caret_moves_and_inserts_in_the_middle() {
        let mut field = Field::with_text("启动器");
        field.move_caret(-1);
        field.insert_char('式');
        assert_eq!(field.text(), "启动式器");
        assert_eq!(field.caret(), 3);
        field.move_home();
        assert_eq!(field.caret(), 0);
        field.move_caret(-1);
        assert_eq!(field.caret(), 0, "往左到头就停住");
    }

    #[test]
    fn backspace_and_delete_follow_the_caret() {
        let mut field = Field::with_text("abc");
        field.move_caret(-2);
        assert!(field.backspace());
        assert_eq!(field.text(), "bc");
        assert_eq!(field.caret(), 0);
        assert!(!field.backspace(), "光标在开头时没有可删的");
        assert!(field.delete_forward());
        assert_eq!(field.text(), "c");
    }

    #[test]
    fn delete_surrounding_counts_bytes_not_chars() {
        // 中文一个字三个字节：协议说删 3 字节，就只该删掉一个字。
        let mut field = Field::with_text("你好世界");
        field.move_end();
        assert!(field.delete_surrounding(3, 0));
        assert_eq!(field.text(), "你好世");
        // 删光标后的两个字节（一个字的量）。
        field.move_home();
        assert!(field.delete_surrounding(0, 3));
        assert_eq!(field.text(), "好世");
        assert_eq!(field.caret(), 0);
    }

    #[test]
    fn delete_surrounding_ignores_partial_chars() {
        // 只给一个字节，凑不满一个汉字：不删，也不能切出半个字。
        let mut field = Field::with_text("你好");
        field.move_end();
        assert!(!field.delete_surrounding(1, 0));
        assert_eq!(field.text(), "你好");
    }

    #[test]
    fn preedit_does_not_touch_text_until_commit() {
        let mut field = Field::new();
        assert!(field.set_preedit("ni", 2));
        assert_eq!(field.text(), "");
        assert!(field.composing());
        assert!(field.commit("你"));
        assert_eq!(field.text(), "你");
        assert!(!field.composing(), "上屏后预编辑必须清掉");
        assert_eq!(field.caret(), 1);
    }

    #[test]
    fn commit_lands_where_the_caret_is() {
        let mut field = Field::with_text("ad");
        field.move_caret(-1);
        field.commit("bc");
        assert_eq!(field.text(), "abcd");
        assert_eq!(field.caret(), 3);
    }

    #[test]
    fn newlines_fold_into_spaces() {
        let mut field = Field::new();
        field.insert_str("第一行\n第二行");
        assert_eq!(field.text(), "第一行 第二行");
    }

    #[test]
    fn deref_and_compare_like_a_plain_string() {
        let mut field = Field::from("Alacritty");
        assert_eq!(field.to_lowercase(), "alacritty");
        assert!(!field.is_empty());
        assert_eq!(field, "Alacritty");
        field.clear();
        assert!(field.is_empty());
        assert_eq!(field.caret(), 0);
    }

    #[test]
    fn direct_typing_drops_the_preedit() {
        // 输入法还没上屏就直接敲了别的键：预编辑作废，不能让旧串留着。
        let mut field = Field::new();
        field.set_preedit("shi", 3);
        field.insert_char('是');
        assert!(!field.composing());
        assert_eq!(field.text(), "是");
    }

    #[test]
    fn caret_rect_stays_inside_the_content() {
        let mut text = TextEngine::new("Noto Sans", "JetBrains Mono");
        text.set_scale(1.0);
        let content = Rect::new(10.0, 10.0, 60.0, 20.0);
        let field = Field::with_text("一段很长很长的搜索词");
        let caret = field.caret_rect(&mut text, content, 14.0);
        assert!(caret.x <= content.right(), "光标不能被推出框外");
        assert!(caret.x >= content.x, "也不能被推到框左边");
    }

    #[test]
    fn caret_follows_the_preedit_so_text_stays_left_of_it() {
        // 拼写期间光标停在预编辑串末尾：屏幕上文字永远在光标左边，不会出现
        // 「光标在字前面」那种看起来像倒着输入的画面。
        let mut text = TextEngine::new("Noto Sans", "JetBrains Mono");
        text.set_scale(1.0);
        let content = Rect::new(0.0, 0.0, 400.0, 24.0);
        let mut field = Field::new();
        let empty = field.caret_rect(&mut text, content, 14.0);
        field.set_preedit("wai'guan", 8);
        let composing = field.caret_rect(&mut text, content, 14.0);
        assert!(composing.x > empty.x, "拼写时光标要跟着预编辑往右走");
        assert!(field.commit("外观"));
        let committed = field.caret_rect(&mut text, content, 14.0);
        assert!(committed.x > empty.x, "上屏后光标停在正文末尾");
    }

    #[test]
    fn preedit_caret_comes_from_the_input_method() {
        // 光标位置以协议给的 cursor_end 为准，而不是自己猜：fcitx5 报串尾，
        // 报 -1 表示隐藏（这里按串尾落点），报串首就退回字前，切在字中间则
        // 退回串尾，不能切坏一个汉字。
        let mut text = TextEngine::new("Noto Sans", "JetBrains Mono");
        text.set_scale(1.0);
        let content = Rect::new(0.0, 0.0, 400.0, 24.0);
        let mut field = Field::new();

        field.set_preedit("wai'guan", -1);
        let hidden = field.caret_rect(&mut text, content, 14.0).x;
        field.set_preedit("wai'guan", 8);
        assert_eq!(field.caret_rect(&mut text, content, 14.0).x, hidden);

        field.set_preedit("wai'guan", 0);
        assert!(field.caret_rect(&mut text, content, 14.0).x < hidden);

        field.set_preedit("拼", 3);
        let tail = field.caret_rect(&mut text, content, 14.0).x;
        field.set_preedit("拼", 1);
        assert_eq!(field.caret_rect(&mut text, content, 14.0).x, tail);
    }
}
