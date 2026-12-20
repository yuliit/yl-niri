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
        assert!(!is_shift(30));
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
