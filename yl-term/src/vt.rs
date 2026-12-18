//! VT 解析：把 PTY 吐出的字节流翻译成屏幕操作。
//!
//! 只实现实际会被 shell、vim、less、htop、fzf 用到的那部分 VT100/xterm：
//! 光标移动、擦除、插入删除、SGR、滚动区、备用屏幕、OSC 标题、私有模式。
//! 未识别的序列一律「吞掉并保持状态机自洽」，绝不把转义字符画到屏幕上。
//!
//! 解析器同时负责 UTF-8 增量解码：多字节字符跨 `feed` 边界是常态，
//! 半截字符必须留到下一次继续拼，否则中文输出会出现「每个字缺一半」。

use crate::grid::{flags, Grid, PenColor};

/// 应用需要知道的模式开关。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    /// DECCKM：方向键用 `ESC O A` 而不是 `ESC [ A`。
    pub app_cursor: bool,
    /// 括号粘贴模式：粘贴时要用 `ESC [ 200 ~` / `ESC [ 201 ~` 包裹。
    pub bracketed_paste: bool,
    /// 鼠标上报模式编号（1000 / 1002 / 1003），0 表示关闭。
    pub mouse: u16,
    /// 焦点上报。
    pub focus: bool,
    /// 光标形状：0 块、1 竖线、2 下划线（DECSCUSR）。
    pub cursor_style: u8,
}

/// 解析器的中间状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    /// `ESC [` 之后，参数与中间字节阶段。
    Csi,
    /// `ESC ]`，直到 BEL 或 ST。
    Osc,
    /// `ESC P` / `ESC ^` / `ESC _`，一律吞到 ST。
    Ignored,
    /// `ESC (` / `ESC )` 等字符集指定，吃一个字节。
    Charset,
}

/// 一次 `feed` 里产生的副作用。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    /// 屏幕内容或光标变了，需要重绘。
    pub dirty: bool,
    /// 收到 BEL，需要响铃。
    pub bell: bool,
    /// 需要写回 PTY 的应答字节（DSR / DA）。
    pub replies: Vec<u8>,
    /// 需要上报给窗口系统的标题。
    pub title: Option<String>,
}

/// VT 解析器 + 屏幕。
pub struct Parser {
    grid: Grid,
    state: State,
    params: Vec<u16>,
    /// 正在拼的参数，`None` 表示还没遇到数字。
    current: Option<u16>,
    /// 是否已经出现过参数分隔符（用于区分 `CSI m` 与 `CSI 0 m`）。
    has_param: bool,
    private: u8,
    intermediate: u8,
    /// OSC 累积的字节。
    osc: Vec<u8>,
    /// 待拼的 UTF-8 字节。
    utf8: Vec<u8>,
    modes: Modes,
    outcome: Outcome,
}

/// CSI 参数上限：超过的部分丢弃，避免恶意序列把内存撑爆。
const MAX_PARAMS: usize = 32;

impl Parser {
    pub fn new(cols: usize, rows: usize, scrollback: usize) -> Self {
        Self {
            grid: Grid::new(cols, rows, scrollback),
            state: State::Ground,
            params: Vec::with_capacity(8),
            current: None,
            has_param: false,
            private: 0,
            intermediate: 0,
            osc: Vec::new(),
            utf8: Vec::new(),
            modes: Modes::default(),
            outcome: Outcome::default(),
        }
    }

    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    pub fn grid_mut(&mut self) -> &mut Grid {
        &mut self.grid
    }

    pub fn modes(&self) -> Modes {
        self.modes
    }

    /// 喂一段字节，返回本段的副作用。
    pub fn feed(&mut self, bytes: &[u8]) -> Outcome {
        self.outcome = Outcome::default();
        for &byte in bytes {
            self.step(byte);
        }
        std::mem::take(&mut self.outcome)
    }

    /// 改变尺寸；解析中的临时状态全部丢弃，避免半截序列配错参数。
    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.grid.resize(cols, rows);
        self.state = State::Ground;
        self.params.clear();
        self.current = None;
        self.has_param = false;
        self.utf8.clear();
    }

    fn mark_dirty(&mut self) {
        self.outcome.dirty = true;
    }

    fn step(&mut self, byte: u8) {
        match self.state {
            State::Ground => self.ground(byte),
            State::Escape => self.escape(byte),
            State::Csi => self.csi(byte),
            State::Osc => self.osc(byte),
            State::Ignored => {
                if byte == 0x1B {
                    self.state = State::Escape;
                } else if byte == 0x07 {
                    self.state = State::Ground;
                }
            }
            State::Charset => self.state = State::Ground,
        }
    }

    fn ground(&mut self, byte: u8) {
        match byte {
            0x1B => {
                // 控制字符先打断待拼字符：ESC 之后不可能是同一个字符的后半截
                self.utf8.clear();
                self.state = State::Escape;
            }
            0x00..=0x1F => self.control(byte),
            0x20..=0x7E => {
                self.utf8.clear();
                self.grid.put_char(byte as char);
                self.mark_dirty();
            }
            _ => {
                self.utf8.push(byte);
                self.flush_utf8();
            }
        }
    }

    fn control(&mut self, byte: u8) {
        match byte {
            0x07 => self.outcome.bell = true,
            0x08 => {
                self.grid.backspace();
                self.mark_dirty();
            }
            0x09 => {
                self.grid.tab();
                self.mark_dirty();
            }
            0x0A..=0x0C => {
                self.grid.linefeed();
                self.mark_dirty();
            }
            0x0D => {
                self.grid.carriage_return();
                self.mark_dirty();
            }
            0x0E | 0x0F => {}
            _ => {}
        }
    }

    fn flush_utf8(&mut self) {
        // 判断当前缓冲区是否已经拼成一个完整字符
        let ok = match self.utf8.len() {
            1 => self.utf8[0] < 0x80,
            2 => (0xC2..=0xDF).contains(&self.utf8[0]),
            3 => (0xE0..=0xEF).contains(&self.utf8[0]),
            4 => (0xF0..=0xF4).contains(&self.utf8[0]),
            _ => false,
        };
        let full = match self.utf8.len() {
            1 => ok,
            2 => ok && (0x80..=0xBF).contains(&self.utf8[1]),
            3 => ok && self.utf8[1..].iter().all(|b| (0x80..=0xBF).contains(b)),
            4 => ok && self.utf8[1..].iter().all(|b| (0x80..=0xBF).contains(b)),
            _ => false,
        };
        if !full {
            // 4 字节都拼不出完整字符，说明是坏字节，直接丢弃，避免永久卡住
            if self.utf8.len() >= 4 {
                self.utf8.clear();
            }
            return;
        }
        let bytes = std::mem::take(&mut self.utf8);
        if let Some(ch) = decode_utf8(&bytes) {
            self.grid.put_char(ch);
            self.mark_dirty();
        }
    }

    fn escape(&mut self, byte: u8) {
        self.state = State::Ground;
        match byte {
            b'[' => {
                self.params.clear();
                self.current = None;
                self.has_param = false;
                self.private = 0;
                self.intermediate = 0;
                self.state = State::Csi;
            }
            b']' => {
                self.osc.clear();
                self.state = State::Osc;
            }
            b'P' | b'^' | b'_' => self.state = State::Ignored,
            b'(' | b')' | b'*' | b'+' => self.state = State::Charset,
            b'7' => {
                self.grid.save_cursor();
            }
            b'8' => {
                self.grid.restore_cursor();
                self.mark_dirty();
            }
            b'D' => {
                self.grid.linefeed();
                self.mark_dirty();
            }
            b'E' => {
                self.grid.linefeed();
                self.grid.carriage_return();
                self.mark_dirty();
            }
            b'M' => {
                self.grid.reverse_linefeed();
                self.mark_dirty();
            }
            b'H' => self.grid.reset_scroll_region(),
            b'c' => {
                self.grid.reset();
                self.mark_dirty();
            }
            b'=' | b'>' | b'Z' | b'\\' => {}
            _ => {}
        }
    }

    fn csi(&mut self, byte: u8) {
        match byte {
            b'0'..=b'9' => {
                let digit = (byte - b'0') as u16;
                let value = self.current.unwrap_or(0);
                self.current =
                    Some(value.saturating_mul(10).saturating_add(digit));
                self.has_param = true;
            }
            b';' | b':' => {
                self.push_param();
                self.has_param = true;
            }
            // 私有模式前缀（`?`）与其它修饰前缀（`<` / `=` / `>`）
            b'<' | b'=' | b'>' | b'?' => self.private = byte,
            0x20..=0x2F => self.intermediate = byte,
            0x40..=0x7E => {
                self.push_param();
                self.state = State::Ground;
                self.dispatch(byte);
            }
            // 参数阶段混进控制字符：按 VT 规范先执行控制字符，序列继续
            0x00..=0x1F => self.control(byte),
            _ => {}
        }
    }

    fn push_param(&mut self) {
        if self.params.len() < MAX_PARAMS {
            self.params.push(self.current.unwrap_or(0));
        }
        self.current = None;
    }

    fn param(&self, index: usize) -> u16 {
        self.params.get(index).copied().unwrap_or(0)
    }

    /// 取第 `index` 个参数，0 或缺省时用 `default`。
    fn count(&self, index: usize, default: u16) -> usize {
        match self.param(index) {
            0 => default as usize,
            value => value as usize,
        }
    }

    fn dispatch(&mut self, final_byte: u8) {
        if self.intermediate == b' ' {
            // `CSI n SP q` 光标形状
            if final_byte == b'q' {
                self.modes.cursor_style = self.param(0).min(6) as u8;
                self.mark_dirty();
            }
            return;
        }
        if self.intermediate == b'!' && final_byte == b'p' {
            // DECSTR 软复位
            self.soft_reset();
            return;
        }
        let private = self.private;
        if private == b'?' {
            self.private_mode(final_byte);
            return;
        }
        // `<` / `=` / `>` 是上报类序列（如 SGR 鼠标），终端只负责发送，不应执行
        if private != 0 {
            return;
        }
        match final_byte {
            b'A' => {
                self.grid.move_up(self.count(0, 1));
                self.mark_dirty();
            }
            b'B' => {
                self.grid.move_down(self.count(0, 1));
                self.mark_dirty();
            }
            b'C' => {
                self.grid.move_right(self.count(0, 1));
                self.mark_dirty();
            }
            b'D' => {
                self.grid.move_left(self.count(0, 1));
                self.mark_dirty();
            }
            b'E' => {
                self.grid.next_line(self.count(0, 1));
                self.mark_dirty();
            }
            b'F' => {
                self.grid.prev_line(self.count(0, 1));
                self.mark_dirty();
            }
            b'G' | b'`' => {
                let col = self.count(0, 1).saturating_sub(1);
                self.grid.move_to_col(col);
                self.mark_dirty();
            }
            b'd' => {
                let row = self.count(0, 1).saturating_sub(1);
                self.grid.move_to_row(row);
                self.mark_dirty();
            }
            b'H' | b'f' => {
                let row = self.count(0, 1).saturating_sub(1);
                let col = self.count(1, 1).saturating_sub(1);
                self.grid.move_to(row, col);
                self.mark_dirty();
            }
            b'a' => {
                self.grid.move_right(self.count(0, 1));
                self.mark_dirty();
            }
            b'J' => {
                self.grid.erase_display(self.param(0));
                self.mark_dirty();
            }
            b'K' => {
                self.grid.erase_line(self.param(0));
                self.mark_dirty();
            }
            b'L' => {
                self.grid.insert_lines(self.count(0, 1));
                self.mark_dirty();
            }
            b'M' => {
                self.grid.delete_lines(self.count(0, 1));
                self.mark_dirty();
            }
            b'@' => {
                self.grid.insert_chars(self.count(0, 1));
                self.mark_dirty();
            }
            b'P' => {
                self.grid.delete_chars(self.count(0, 1));
                self.mark_dirty();
            }
            b'X' => {
                self.grid.erase_chars(self.count(0, 1));
                self.mark_dirty();
            }
            b'S' => {
                self.grid.scroll_up(self.count(0, 1));
                self.mark_dirty();
            }
            b'T' => {
                self.grid.scroll_down(self.count(0, 1));
                self.mark_dirty();
            }
            b'm' => {
                self.sgr();
                self.mark_dirty();
            }
            b'r' => {
                let top = self.count(0, 1).saturating_sub(1);
                let bottom = match self.param(1) {
                    0 => self.grid.rows() - 1,
                    value => (value as usize - 1).min(self.grid.rows() - 1),
                };
                self.grid.set_scroll_region(top, bottom);
                self.mark_dirty();
            }
            b'h' | b'l' => self.ansi_mode(final_byte == b'h'),
            b's' => self.grid.save_cursor(),
            b'u' => {
                self.grid.restore_cursor();
                self.mark_dirty();
            }
            b'n' => self.status_report(),
            b'c' => {
                // 主设备属性：回一份 VT220 带 ANSI 色
                self.outcome.replies.extend_from_slice(b"\x1b[?62;22c");
            }
            b'g' => {}
            _ => {}
        }
    }

    fn soft_reset(&mut self) {
        self.grid.reset_pen();
        self.grid.reset_scroll_region();
        self.grid.set_origin(false);
        self.grid.set_wrap(true);
        self.grid.set_cursor_visible(true);
        self.modes.app_cursor = false;
        self.mark_dirty();
    }

    fn status_report(&mut self) {
        match self.param(0) {
            5 => self.outcome.replies.extend_from_slice(b"\x1b[0n"),
            6 => {
                let cursor = self.grid.cursor();
                let row = cursor.row + 1;
                let col = cursor.col + 1;
                self.outcome
                    .replies
                    .extend_from_slice(format!("\x1b[{row};{col}R").as_bytes());
            }
            _ => {}
        }
    }

    fn private_mode(&mut self, final_byte: u8) {
        let on = final_byte == b'h';
        if final_byte != b'h' && final_byte != b'l' {
            return;
        }
        // 一条序列可以带多个模式号：`CSI ? 1 ; 7 h`
        let modes: Vec<u16> = if self.params.is_empty() {
            vec![0]
        } else {
            self.params.clone()
        };
        for mode in modes {
            match mode {
                1 => self.modes.app_cursor = on,
                6 => self.grid.set_origin(on),
                7 => self.grid.set_wrap(on),
                12 => {}
                25 => self.grid.set_cursor_visible(on),
                47 | 1047 => {
                    if on {
                        self.grid.enter_alt();
                    } else {
                        self.grid.leave_alt();
                    }
                }
                1049 => {
                    if on {
                        self.grid.save_cursor();
                        self.grid.enter_alt();
                    } else {
                        self.grid.leave_alt();
                        self.grid.restore_cursor();
                    }
                }
                1000 => self.modes.mouse = if on { 1000 } else { 0 },
                1002 => self.modes.mouse = if on { 1002 } else { 0 },
                1003 => self.modes.mouse = if on { 1003 } else { 0 },
                1004 => self.modes.focus = on,
                1006 | 1015 => {}
                2004 => self.modes.bracketed_paste = on,
                _ => {}
            }
            self.mark_dirty();
        }
    }

    fn ansi_mode(&mut self, _on: bool) {
        // ANSI 模式（IRM / LNM 等）在交互式 shell 里几乎不出现，
        // 这里显式吞掉，保持状态机不把参数误当成文本。
    }

    fn sgr(&mut self) {
        if self.params.is_empty() {
            self.grid.reset_pen();
            return;
        }
        let mut index = 0;
        while index < self.params.len() {
            let param = self.params[index];
            match param {
                0 => self.grid.reset_pen(),
                1 => self.grid.set_flag(flags::BOLD, true),
                2 => self.grid.set_flag(flags::DIM, true),
                3 => self.grid.set_flag(flags::ITALIC, true),
                4 => self.grid.set_flag(flags::UNDERLINE, true),
                5 | 6 => self.grid.set_flag(flags::BLINK, true),
                7 => self.grid.set_flag(flags::REVERSE, true),
                8 => self.grid.set_flag(flags::HIDDEN, true),
                9 => self.grid.set_flag(flags::STRIKE, true),
                21 | 22 => {
                    self.grid.set_flag(flags::BOLD, false);
                    self.grid.set_flag(flags::DIM, false);
                }
                23 => self.grid.set_flag(flags::ITALIC, false),
                24 => self.grid.set_flag(flags::UNDERLINE, false),
                25 => self.grid.set_flag(flags::BLINK, false),
                27 => self.grid.set_flag(flags::REVERSE, false),
                28 => self.grid.set_flag(flags::HIDDEN, false),
                29 => self.grid.set_flag(flags::STRIKE, false),
                30..=37 => {
                    self.grid.set_fg(PenColor::Indexed((param - 30) as u8))
                }
                39 => self.grid.set_fg(PenColor::Default),
                40..=47 => {
                    self.grid.set_bg(PenColor::Indexed((param - 40) as u8))
                }
                49 => self.grid.set_bg(PenColor::Default),
                90..=97 => {
                    self.grid.set_fg(PenColor::Indexed((param - 90 + 8) as u8))
                }
                100..=107 => {
                    self.grid.set_bg(PenColor::Indexed((param - 100 + 8) as u8))
                }
                38 | 48 => {
                    let (color, consumed) = self.extended_color(index);
                    match param {
                        38 => self.grid.set_fg(color),
                        _ => self.grid.set_bg(color),
                    }
                    index += consumed;
                }
                _ => {}
            }
            index += 1;
        }
    }

    /// 解析 `38;5;n` / `38;2;r;g;b`，返回颜色与消耗掉的参数个数。
    fn extended_color(&self, index: usize) -> (PenColor, usize) {
        match self.param(index + 1) {
            5 => (PenColor::Indexed(self.param(index + 2).min(255) as u8), 2),
            2 => {
                let r = self.param(index + 2).min(255) as u8;
                let g = self.param(index + 3).min(255) as u8;
                let b = self.param(index + 4).min(255) as u8;
                (PenColor::Rgb(r, g, b), 4)
            }
            _ => (PenColor::Default, 0),
        }
    }

    fn osc(&mut self, byte: u8) {
        match byte {
            0x07 => self.finish_osc(),
            0x1B => self.finish_osc(),
            _ => {
                if self.osc.len() < 4096 {
                    self.osc.push(byte);
                }
            }
        }
    }

    fn finish_osc(&mut self) {
        self.state = State::Ground;
        let raw = std::mem::take(&mut self.osc);
        let text = String::from_utf8_lossy(&raw).to_string();
        let mut parts = text.splitn(2, ';');
        let code = parts.next().unwrap_or("");
        let body = parts.next().unwrap_or("");
        match code {
            "0" | "1" | "2" => self.outcome.title = Some(body.to_string()),
            _ => {}
        }
    }
}

/// 把一段完整 UTF-8 字节解成字符。
fn decode_utf8(bytes: &[u8]) -> Option<char> {
    match bytes {
        [one] => Some(*one as char),
        [b0, b1] => {
            let value = ((*b0 as u32 & 0x1F) << 6) | (*b1 as u32 & 0x3F);
            char::from_u32(value)
        }
        [b0, b1, b2] => {
            let value = ((*b0 as u32 & 0x0F) << 12)
                | ((*b1 as u32 & 0x3F) << 6)
                | (*b2 as u32 & 0x3F);
            char::from_u32(value)
        }
        [b0, b1, b2, b3] => {
            let value = ((*b0 as u32 & 0x07) << 18)
                | ((*b1 as u32 & 0x3F) << 12)
                | ((*b2 as u32 & 0x3F) << 6)
                | (*b3 as u32 & 0x3F);
            char::from_u32(value)
        }
        _ => None,
    }
}

/// 供测试与组件使用：一行的纯文本。
pub fn plain_row(grid: &Grid, row: usize) -> String {
    grid.text_row(row)
}

/// 供测试与组件使用：把整屏拼成多行文本。
pub fn plain_screen(grid: &Grid) -> String {
    let mut out = String::new();
    for row in 0..grid.rows() {
        out.push_str(&grid.text_row(row));
        if row + 1 < grid.rows() {
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser() -> Parser {
        Parser::new(10, 4, 100)
    }

    fn feed(parser: &mut Parser, text: &str) -> Outcome {
        parser.feed(text.as_bytes())
    }

    #[test]
    fn plain_text_and_newline() {
        let mut p = parser();
        let out = feed(&mut p, "ab\r\ncd");
        assert!(out.dirty);
        assert_eq!(plain_screen(p.grid()), "ab\ncd\n\n");
    }

    #[test]
    fn csi_cursor_position() {
        let mut p = parser();
        feed(&mut p, "\x1b[2;3HX");
        assert_eq!(p.grid().cell(1, 2).ch, 'X');
    }

    #[test]
    fn sgr_sets_colors_and_resets() {
        let mut p = parser();
        feed(&mut p, "\x1b[31mA\x1b[0mB");
        assert_eq!(p.grid().cell(0, 0).attr.fg, PenColor::Indexed(1));
        assert_eq!(p.grid().cell(0, 1).attr.fg, PenColor::Default);
    }

    #[test]
    fn sgr_256_and_truecolor() {
        let mut p = parser();
        feed(&mut p, "\x1b[38;5;196mR");
        assert_eq!(p.grid().cell(0, 0).attr.fg, PenColor::Indexed(196));
        feed(&mut p, "\x1b[48;2;10;20;30mG");
        assert_eq!(p.grid().cell(0, 1).attr.bg, PenColor::Rgb(10, 20, 30));
    }

    #[test]
    fn sgr_bold_and_underline() {
        let mut p = parser();
        feed(&mut p, "\x1b[1;4mX\x1b[22;24mY");
        assert!(p.grid().cell(0, 0).attr.has(flags::BOLD));
        assert!(p.grid().cell(0, 0).attr.has(flags::UNDERLINE));
        assert!(!p.grid().cell(0, 1).attr.has(flags::BOLD));
    }

    #[test]
    fn erase_display_and_line() {
        let mut p = parser();
        feed(&mut p, "abcdef\r\nghij");
        feed(&mut p, "\x1b[1;3H\x1b[K");
        assert_eq!(plain_row(p.grid(), 0), "ab");
        feed(&mut p, "\x1b[2J");
        assert_eq!(plain_row(p.grid(), 1), "");
    }

    #[test]
    fn insert_delete_lines() {
        let mut p = parser();
        feed(&mut p, "a\r\nb\r\nc\r\nd");
        feed(&mut p, "\x1b[2;1H\x1b[L");
        assert_eq!(plain_row(p.grid(), 1), "");
        assert_eq!(plain_row(p.grid(), 2), "b");
        feed(&mut p, "\x1b[2;1H\x1b[M");
        assert_eq!(plain_row(p.grid(), 1), "b");
    }

    #[test]
    fn alt_screen_switches() {
        let mut p = parser();
        feed(&mut p, "main");
        feed(&mut p, "\x1b[?1049h");
        assert!(p.grid().is_alternate());
        assert_eq!(plain_row(p.grid(), 0), "");
        feed(&mut p, "alt");
        feed(&mut p, "\x1b[?1049l");
        assert!(!p.grid().is_alternate());
        assert_eq!(plain_row(p.grid(), 0), "main");
    }

    #[test]
    fn autowrap_toggle() {
        let mut p = parser();
        feed(&mut p, "\x1b[?7l");
        feed(&mut p, "0123456789X");
        assert_eq!(plain_row(p.grid(), 0), "012345678X");
        assert_eq!(plain_row(p.grid(), 1), "");
    }

    #[test]
    fn cursor_visibility_and_app_cursor_mode() {
        let mut p = parser();
        feed(&mut p, "\x1b[?25l");
        assert!(!p.grid().cursor_visible());
        feed(&mut p, "\x1b[?1h");
        assert!(p.modes().app_cursor);
        feed(&mut p, "\x1b[?25h\x1b[?1l");
        assert!(p.grid().cursor_visible());
        assert!(!p.modes().app_cursor);
    }

    #[test]
    fn scroll_region_confines_cursor() {
        let mut p = parser();
        feed(&mut p, "\x1b[2;3r\x1b[3;1H\x1b[A");
        assert_eq!(p.grid().cursor().row, 1);
    }

    #[test]
    fn osc_title_is_reported() {
        let mut p = parser();
        let out = feed(&mut p, "\x1b]2;hello\x07");
        assert_eq!(out.title.as_deref(), Some("hello"));
        assert_eq!(plain_row(p.grid(), 0), "");
    }

    #[test]
    fn utf8_split_across_feeds() {
        let mut p = parser();
        p.feed("中".as_bytes()[..1].as_ref());
        assert_eq!(plain_row(p.grid(), 0), "");
        let out = p.feed("中".as_bytes()[1..].as_ref());
        assert!(out.dirty);
        assert_eq!(plain_row(p.grid(), 0), "中");
    }

    #[test]
    fn unknown_sequence_does_not_leak_text() {
        let mut p = parser();
        feed(&mut p, "\x1b[?9999zA");
        assert_eq!(plain_row(p.grid(), 0), "A");
    }

    #[test]
    fn device_status_report_replies() {
        let mut p = parser();
        feed(&mut p, "\x1b[3;4H");
        let out = feed(&mut p, "\x1b[6n");
        assert_eq!(out.replies, b"\x1b[3;4R".to_vec());
    }

    #[test]
    fn bell_is_reported() {
        let mut p = parser();
        let out = feed(&mut p, "\x07");
        assert!(out.bell);
    }

    #[test]
    fn save_restore_cursor() {
        let mut p = parser();
        feed(&mut p, "\x1b[2;2H\x1b7\x1b[1;1H\x1b8X");
        assert_eq!(p.grid().cell(1, 1).ch, 'X');
    }

    #[test]
    fn resize_keeps_content() {
        let mut p = Parser::new(10, 4, 100);
        feed(&mut p, "hello");
        p.resize(20, 6);
        assert_eq!(plain_row(p.grid(), 0), "hello");
        assert_eq!(p.grid().cols(), 20);
        assert_eq!(p.grid().rows(), 6);
    }
}
