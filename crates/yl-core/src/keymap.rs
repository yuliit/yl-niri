//! Linux evdev 键码到字符的最小映射。
//!
//! 完整做法是接 `xkbcommon`，但本项目坚持零额外依赖，且启动器只需要处理
//! 搜索框里的 ASCII 输入，因此这里内置一份 US 布局表：字母、数字、标点，
//! 以及 Shift 变体。非 US 布局下部分符号会错位，这一点在文档里写明。
//!
//! 表里不含大小写状态（CapsLock），上层自己决定是否翻转大小写。

/// 具名键：不可打印但需要响应（退格、回车、方向键等）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedKey {
    Escape,
    Backspace,
    Tab,
    Enter,
    Space,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Insert,
    /// 功能键，`n` 从 1 起。
    Function(u8),
}

/// 具名键对应的 evdev 码。
pub fn named(code: u32) -> Option<NamedKey> {
    let key = match code {
        1 => NamedKey::Escape,
        14 => NamedKey::Backspace,
        15 => NamedKey::Tab,
        28 => NamedKey::Enter,
        // 小键盘回车也是回车：否则用数字键盘输完密码按它毫无反应
        96 => NamedKey::Enter,
        57 => NamedKey::Space,
        102 => NamedKey::Home,
        103 => NamedKey::Up,
        104 => NamedKey::PageUp,
        105 => NamedKey::Left,
        106 => NamedKey::Right,
        107 => NamedKey::End,
        108 => NamedKey::Down,
        109 => NamedKey::PageDown,
        110 => NamedKey::Insert,
        111 => NamedKey::Delete,
        59..=68 => NamedKey::Function((code - 58) as u8),
        _ => return None,
    };
    Some(key)
}

/// 是否 Shift 修饰（左右都算）。
pub fn is_shift(code: u32) -> bool {
    code == 42 || code == 54
}

/// 是否 Ctrl 修饰（左右都算）。
pub fn is_ctrl(code: u32) -> bool {
    code == 29 || code == 97
}

/// 是否 Alt 修饰（左右都算）。
pub fn is_alt(code: u32) -> bool {
    code == 56 || code == 100
}

/// 是否 CapsLock 键。
pub fn is_caps_lock(code: u32) -> bool {
    code == 58
}

/// 是否 Super / Meta 修饰（左右都算）。
pub fn is_super(code: u32) -> bool {
    code == 125 || code == 126
}

/// 捕获快捷键时按住的修饰键。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub sup: bool,
}

impl Mods {
    /// 是否按住了一个「主修饰键」。
    ///
    /// 只有 Shift 不算：把裸字母键或 `Shift+A` 绑成全局快捷键，会把普通
    /// 打字也吞掉，所以捕获时至少要 Mod / Ctrl / Alt 之一。
    pub fn has_base(self) -> bool {
        self.sup || self.ctrl || self.alt
    }
}

/// 拼成 niri 的键位写法，例如 `Mod+Alt+D`。
///
/// Super 一律写成 `Mod`：niri 的 `Mod` 别名跟随用户的 mod-key 设置，写死
/// `Super` 在改过 mod-key 的机器上会直接失效。
pub fn combo(mods: Mods, key: &str) -> String {
    let mut out = String::new();
    for (on, name) in [
        (mods.sup, "Mod"),
        (mods.ctrl, "Ctrl"),
        (mods.alt, "Alt"),
        (mods.shift, "Shift"),
    ] {
        if on {
            out.push_str(name);
            out.push('+');
        }
    }
    out.push_str(key);
    out
}

/// evdev 键码对应的 xkb keysym 名。
///
/// niri 的 `binds` 段直接用 keysym 名写键位，所以设置页捕获到的键码必须
/// 换算成这个名字才能写回 `[keys]`。表只覆盖快捷键用得上的键：字母、
/// 数字、标点、功能键、编辑键与小键盘。
pub fn key_name(code: u32) -> Option<&'static str> {
    let name = match code {
        1 => "Escape",
        2 => "1",
        3 => "2",
        4 => "3",
        5 => "4",
        6 => "5",
        7 => "6",
        8 => "7",
        9 => "8",
        10 => "9",
        11 => "0",
        12 => "minus",
        13 => "equal",
        14 => "BackSpace",
        15 => "Tab",
        16 => "Q",
        17 => "W",
        18 => "E",
        19 => "R",
        20 => "T",
        21 => "Y",
        22 => "U",
        23 => "I",
        24 => "O",
        25 => "P",
        26 => "bracketleft",
        27 => "bracketright",
        28 => "Return",
        30 => "A",
        31 => "S",
        32 => "D",
        33 => "F",
        34 => "G",
        35 => "H",
        36 => "J",
        37 => "K",
        38 => "L",
        39 => "semicolon",
        40 => "apostrophe",
        41 => "grave",
        43 => "backslash",
        44 => "Z",
        45 => "X",
        46 => "C",
        47 => "V",
        48 => "B",
        49 => "N",
        50 => "M",
        51 => "comma",
        52 => "period",
        53 => "slash",
        55 => "KP_Multiply",
        57 => "space",
        59 => "F1",
        60 => "F2",
        61 => "F3",
        62 => "F4",
        63 => "F5",
        64 => "F6",
        65 => "F7",
        66 => "F8",
        67 => "F9",
        68 => "F10",
        71 => "KP_7",
        72 => "KP_8",
        73 => "KP_9",
        74 => "KP_Subtract",
        75 => "KP_4",
        76 => "KP_5",
        77 => "KP_6",
        78 => "KP_Add",
        79 => "KP_1",
        80 => "KP_2",
        81 => "KP_3",
        82 => "KP_0",
        83 => "KP_Decimal",
        87 => "F11",
        88 => "F12",
        96 => "KP_Enter",
        98 => "KP_Divide",
        99 => "Print",
        102 => "Home",
        103 => "Up",
        104 => "Page_Up",
        105 => "Left",
        106 => "Right",
        107 => "End",
        108 => "Down",
        109 => "Page_Down",
        110 => "Insert",
        111 => "Delete",
        _ => return None,
    };
    Some(name)
}

/// 可打印字符；`shift` 为真时取上档符号。
pub fn text(code: u32, shift: bool) -> Option<char> {
    text_with_caps(code, shift, false)
}

/// 与 [`text`] 相同，但 CapsLock 打开时翻转字母大小写。
///
/// 大写锁定只影响字母：数字与符号仍然只看 Shift，所以不能简单地把
/// `shift` 取反传进来。
pub fn text_with_caps(code: u32, shift: bool, caps: bool) -> Option<char> {
    let ch = match code {
        // 数字行
        2 => pick(shift, '1', '!'),
        3 => pick(shift, '2', '@'),
        4 => pick(shift, '3', '#'),
        5 => pick(shift, '4', '$'),
        6 => pick(shift, '5', '%'),
        7 => pick(shift, '6', '^'),
        8 => pick(shift, '7', '&'),
        9 => pick(shift, '8', '*'),
        10 => pick(shift, '9', '('),
        11 => pick(shift, '0', ')'),
        12 => pick(shift, '-', '_'),
        13 => pick(shift, '=', '+'),
        26 => pick(shift, '[', '{'),
        27 => pick(shift, ']', '}'),
        39 => pick(shift, ';', ':'),
        40 => pick(shift, '\'', '"'),
        41 => pick(shift, '`', '~'),
        43 => pick(shift, '\\', '|'),
        51 => pick(shift, ',', '<'),
        52 => pick(shift, '.', '>'),
        53 => pick(shift, '/', '?'),
        // 空格既算具名键也算字符，这里按字符返回，方便搜索框直接插入
        57 => ' ',
        // 字母区：三行各自的键位顺序并不都是连续的字母，必须显式列出
        16..=25 => letter("qwertyuiop", code - 16, shift ^ caps),
        30..=38 => letter("asdfghjkl", code - 30, shift ^ caps),
        44..=50 => letter("zxcvbnm", code - 44, shift ^ caps),
        _ => return None,
    };
    Some(ch)
}

/// 小键盘上的可打印字符。
///
/// 这些键码在 NumLock 打开时才是数字/符号，关掉时是方向与编辑键，
/// 所以调用方必须先确认 NumLock 状态，不能无条件当成字符插入。
pub fn numpad_text(code: u32) -> Option<char> {
    let ch = match code {
        71 => '7',
        72 => '8',
        73 => '9',
        74 => '-',
        75 => '4',
        76 => '5',
        77 => '6',
        78 => '+',
        79 => '1',
        80 => '2',
        81 => '3',
        82 => '0',
        83 => '.',
        98 => '/',
        _ => return None,
    };
    Some(ch)
}

/// 是否 NumLock 键。
pub fn is_num_lock(code: u32) -> bool {
    code == 69
}

/// 取上档或下档字符。
fn pick(shift: bool, plain: char, shifted: char) -> char {
    if shift {
        shifted
    } else {
        plain
    }
}

/// 字母区第 `offset` 个字母。
fn letter(row: &str, offset: u32, shift: bool) -> char {
    let lower = row
        .chars()
        .nth(offset as usize)
        .unwrap_or_else(|| row.chars().next().unwrap_or('a'));
    if shift {
        lower.to_ascii_uppercase()
    } else {
        lower
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_follow_shift() {
        assert_eq!(text(30, false), Some('a'));
        assert_eq!(text(30, true), Some('A'));
        assert_eq!(text(25, false), Some('p'));
        assert_eq!(text(50, true), Some('M'));
        // 中间一行没有 i，j / k / l 紧随 h
        assert_eq!(text(35, false), Some('h'));
        assert_eq!(text(36, false), Some('j'));
        assert_eq!(text(38, true), Some('L'));
        assert_eq!(text(23, false), Some('i'));
    }

    #[test]
    fn digits_and_shift_symbols() {
        assert_eq!(text(2, false), Some('1'));
        assert_eq!(text(2, true), Some('!'));
        assert_eq!(text(11, true), Some(')'));
        assert_eq!(text(53, false), Some('/'));
        assert_eq!(text(53, true), Some('?'));
    }

    #[test]
    fn named_keys_are_recognised() {
        assert_eq!(named(14), Some(NamedKey::Backspace));
        assert_eq!(named(28), Some(NamedKey::Enter));
        assert_eq!(named(103), Some(NamedKey::Up));
        assert_eq!(named(59), Some(NamedKey::Function(1)));
        assert_eq!(named(68), Some(NamedKey::Function(10)));
        assert_eq!(named(42), None);
    }

    #[test]
    fn modifiers_cover_both_sides() {
        assert!(is_shift(42) && is_shift(54));
        assert!(is_ctrl(29) && is_ctrl(97));
        assert!(is_alt(56) && is_alt(100));
        assert!(is_super(125) && is_super(126));
        assert!(!is_shift(30));
    }

    #[test]
    fn key_names_match_niri_spelling() {
        assert_eq!(key_name(28), Some("Return"));
        assert_eq!(key_name(99), Some("Print"));
        assert_eq!(key_name(111), Some("Delete"));
        assert_eq!(key_name(32), Some("D"));
        assert_eq!(key_name(57), Some("space"));
        assert_eq!(key_name(68), Some("F10"));
        assert_eq!(key_name(87), Some("F11"));
        // 修饰键本身不能当主键写进 binds
        assert_eq!(key_name(42), None);
        assert_eq!(key_name(125), None);
        assert_eq!(key_name(29), None);
    }

    #[test]
    fn combos_are_written_in_mod_order() {
        let mods = Mods {
            ctrl: false,
            alt: true,
            shift: true,
            sup: true,
        };
        assert_eq!(combo(mods, "L"), "Mod+Alt+Shift+L");
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert_eq!(combo(ctrl, "Q"), "Ctrl+Q");
        assert!(ctrl.has_base());
        // 只有 Shift 不算主修饰键：裸 Shift+A 会把普通打字吞掉
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        assert!(!shift.has_base());
        assert!(!Mods::default().has_base());
    }

    #[test]
    fn caps_lock_only_affects_letters() {
        assert_eq!(text_with_caps(30, false, true), Some('A'));
        assert_eq!(text_with_caps(30, true, true), Some('a'));
        assert_eq!(text_with_caps(30, false, false), Some('a'));
        // 数字与符号不受大写锁定影响
        assert_eq!(text_with_caps(2, false, true), Some('1'));
        assert_eq!(text_with_caps(2, true, true), Some('!'));
        assert!(is_caps_lock(58));
        assert!(!is_caps_lock(30));
    }

    #[test]
    fn numpad_digits_and_enter() {
        assert_eq!(numpad_text(79), Some('1'));
        assert_eq!(numpad_text(82), Some('0'));
        assert_eq!(numpad_text(83), Some('.'));
        assert_eq!(numpad_text(76), Some('5'));
        assert_eq!(numpad_text(30), None);
        // 小键盘回车必须等同于普通回车，否则数字密码没法提交
        assert_eq!(named(96), Some(NamedKey::Enter));
        assert!(is_num_lock(69));
    }

    #[test]
    fn unmapped_codes_yield_none() {
        assert_eq!(text(1, false), None);
        assert_eq!(text(110, false), None);
    }
}
