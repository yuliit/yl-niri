//! 键盘输入到终端字节的编码。
//!
//! 终端要的是「应用期望的字节」，不是「字符」：方向键在普通模式下是
//! `ESC [ A`，在应用光标模式（DECCKM）下是 `ESC O A`；Ctrl+A 是 0x01 而不是
//! 字符 `A`。这些规则集中在这里，主循环只需要把 evdev 码和按下状态交进来。
//!
//! 修饰键组合按 xterm 的 `CSI 1;mod` 约定编码，mod = 1 + Shift(1) +
//! Alt(2) + Ctrl(4)，这样 vim / emacs / readline 都能正确识别
//! Shift+方向键、Ctrl+方向键这类组合。

use crate::vt::Modes;
use yl_core::keymap::{self, NamedKey};

/// 当前按住的修饰键。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Modifiers {
    /// 更新修饰键状态，返回 `true` 表示这次事件本身是修饰键。
    pub fn update(&mut self, code: u32, pressed: bool) -> bool {
        if keymap::is_shift(code) {
            self.shift = pressed;
            return true;
        }
        if keymap::is_ctrl(code) {
            self.ctrl = pressed;
            return true;
        }
        if keymap::is_alt(code) {
            self.alt = pressed;
            return true;
        }
        false
    }

    fn parameter(&self) -> u8 {
        1 + self.shift as u8 + (self.alt as u8) * 2 + (self.ctrl as u8) * 4
    }

    fn any(&self) -> bool {
        self.shift || self.ctrl || self.alt
    }
}

/// 把一个按键编码成要写进 PTY 的字节；不产生输入时返回 `None`。
pub fn encode(code: u32, mods: Modifiers, modes: &Modes) -> Option<Vec<u8>> {
    if let Some(named) = keymap::named(code) {
        return named_key(named, mods, modes);
    }
    // F11 / F12 不在 keymap 的具名表里，单独处理
    if code == 87 || code == 88 {
        let seq = if code == 87 { b"\x1b[23~" } else { b"\x1b[24~" };
        return Some(seq.to_vec());
    }
    let ch = keymap::text(code, mods.shift)?;
    Some(printable(ch, mods))
}

fn named_key(
    named: NamedKey,
    mods: Modifiers,
    modes: &Modes,
) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    match named {
        NamedKey::Escape => out.push(0x1B),
        NamedKey::Backspace => {
            if mods.ctrl {
                out.push(0x08);
            } else {
                out.push(0x7F);
            }
        }
        NamedKey::Tab => {
            if mods.shift {
                out.extend_from_slice(b"\x1b[Z");
            } else {
                out.push(0x09);
            }
        }
        NamedKey::Enter => {
            if mods.alt {
                out.push(0x1B);
            }
            out.push(0x0D);
        }
        NamedKey::Space => {
            if mods.ctrl {
                out.push(0x00);
            } else {
                out.push(b' ');
            }
        }
        NamedKey::Left => cursor_key(b'D', mods, modes, &mut out),
        NamedKey::Right => cursor_key(b'C', mods, modes, &mut out),
        NamedKey::Up => cursor_key(b'A', mods, modes, &mut out),
        NamedKey::Down => cursor_key(b'B', mods, modes, &mut out),
        NamedKey::Home => cursor_key(b'H', mods, modes, &mut out),
        NamedKey::End => cursor_key(b'F', mods, modes, &mut out),
        NamedKey::Insert => tilde_key(2, mods, &mut out),
        NamedKey::Delete => tilde_key(3, mods, &mut out),
        NamedKey::PageUp => tilde_key(5, mods, &mut out),
        NamedKey::PageDown => tilde_key(6, mods, &mut out),
        NamedKey::Function(n) => function_key(n, mods, &mut out),
    }
    Some(out)
}

/// 方向键 / Home / End：应用光标模式下走 SS3，否则走 CSI。
fn cursor_key(
    final_byte: u8,
    mods: Modifiers,
    modes: &Modes,
    out: &mut Vec<u8>,
) {
    if !mods.any() {
        if modes.app_cursor {
            out.extend_from_slice(&[0x1B, b'O', final_byte]);
        } else {
            out.extend_from_slice(&[0x1B, b'[', final_byte]);
        }
        return;
    }
    out.extend_from_slice(b"\x1b[1;");
    out.push(b'0' + mods.parameter());
    out.push(final_byte);
}

/// Insert / Delete / PageUp / PageDown：`CSI n ~`，带修饰时 `CSI n;mod ~`。
fn tilde_key(number: u8, mods: Modifiers, out: &mut Vec<u8>) {
    // F5 以后是两位数（15 / 17 / 18 …），必须按十进制拼，不能单字节加法
    out.extend_from_slice(format!("\x1b[{number}").as_bytes());
    if mods.any() {
        out.push(b';');
        out.push(b'0' + mods.parameter());
    }
    out.push(b'~');
}

fn function_key(n: u8, mods: Modifiers, out: &mut Vec<u8>) {
    match n {
        1..=4 => {
            let final_byte = b'P' + (n - 1);
            if !mods.any() {
                out.extend_from_slice(&[0x1B, b'O', final_byte]);
            } else {
                out.extend_from_slice(b"\x1b[1;");
                out.push(b'0' + mods.parameter());
                out.push(final_byte);
            }
        }
        _ => {
            let number = match n {
                5 => 15,
                6 => 17,
                7 => 18,
                8 => 19,
                9 => 20,
                10 => 21,
                11 => 23,
                12 => 24,
                _ => return,
            };
            tilde_key(number, mods, out);
        }
    }
}

/// 可打印字符：Ctrl 组合折成控制码，Alt 加 ESC 前缀。
fn printable(ch: char, mods: Modifiers) -> Vec<u8> {
    let mut out = Vec::new();
    if mods.ctrl {
        if let Some(byte) = control_byte(ch) {
            out.push(byte);
            return out;
        }
    }
    if mods.alt {
        out.push(0x1B);
    }
    let mut buf = [0u8; 4];
    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
    out
}

/// Ctrl 组合对应的控制码。
fn control_byte(ch: char) -> Option<u8> {
    let lower = ch.to_ascii_lowercase();
    match lower {
        'a'..='z' => Some(lower as u8 - b'a' + 1),
        '[' => Some(0x1B),
        '\\' => Some(0x1C),
        ']' => Some(0x1D),
        '^' => Some(0x1E),
        '_' => Some(0x1F),
        '@' | '2' => Some(0x00),
        _ => None,
    }
}

/// 粘贴内容：开启括号粘贴模式时要包一层，避免 shell 把粘贴内容当命令执行。
pub fn paste(text: &str, modes: &Modes) -> Vec<u8> {
    let mut out = Vec::new();
    if modes.bracketed_paste {
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
    } else {
        out.extend_from_slice(text.as_bytes());
    }
    out
}

/// 鼠标上报编码（SGR 1006 格式），坐标为 1 基。
pub fn mouse(button: u8, col: usize, row: usize, pressed: bool) -> Vec<u8> {
    let mut code = button;
    if !pressed {
        code += 3;
    }
    format!("\x1b[<{code};{};{}M", col + 1, row + 1).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes() -> Modes {
        Modes::default()
    }

    #[test]
    fn plain_letters() {
        assert_eq!(
            encode(30, Modifiers::default(), &modes()),
            Some(b"a".to_vec())
        );
        assert_eq!(
            encode(
                30,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
                &modes()
            ),
            Some(b"A".to_vec())
        );
    }

    #[test]
    fn ctrl_letters_become_control_codes() {
        let mods = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        assert_eq!(encode(30, mods, &modes()), Some(vec![0x01]));
        assert_eq!(encode(46, mods, &modes()), Some(vec![0x03]));
    }

    #[test]
    fn alt_prefixes_escape() {
        let mods = Modifiers {
            alt: true,
            ..Default::default()
        };
        assert_eq!(encode(30, mods, &modes()), Some(vec![0x1B, b'a']));
    }

    #[test]
    fn arrows_switch_with_app_cursor_mode() {
        assert_eq!(
            encode(103, Modifiers::default(), &modes()),
            Some(b"\x1b[A".to_vec())
        );
        let app = Modes {
            app_cursor: true,
            ..Default::default()
        };
        assert_eq!(
            encode(103, Modifiers::default(), &app),
            Some(b"\x1bOA".to_vec())
        );
    }

    #[test]
    fn modified_arrows_use_csi_modifier() {
        let mods = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        assert_eq!(encode(106, mods, &modes()), Some(b"\x1b[1;5C".to_vec()));
        let mods = Modifiers {
            shift: true,
            ..Default::default()
        };
        assert_eq!(encode(105, mods, &modes()), Some(b"\x1b[1;2D".to_vec()));
    }

    #[test]
    fn navigation_keys_use_tilde() {
        assert_eq!(
            encode(110, Modifiers::default(), &modes()),
            Some(b"\x1b[2~".to_vec())
        );
        assert_eq!(
            encode(111, Modifiers::default(), &modes()),
            Some(b"\x1b[3~".to_vec())
        );
        assert_eq!(
            encode(104, Modifiers::default(), &modes()),
            Some(b"\x1b[5~".to_vec())
        );
        assert_eq!(
            encode(109, Modifiers::default(), &modes()),
            Some(b"\x1b[6~".to_vec())
        );
    }

    #[test]
    fn function_keys() {
        assert_eq!(
            encode(59, Modifiers::default(), &modes()),
            Some(b"\x1bOP".to_vec())
        );
        assert_eq!(
            encode(62, Modifiers::default(), &modes()),
            Some(b"\x1bOS".to_vec())
        );
        assert_eq!(
            encode(63, Modifiers::default(), &modes()),
            Some(b"\x1b[15~".to_vec())
        );
        assert_eq!(
            encode(68, Modifiers::default(), &modes()),
            Some(b"\x1b[21~".to_vec())
        );
        assert_eq!(
            encode(87, Modifiers::default(), &modes()),
            Some(b"\x1b[23~".to_vec())
        );
        assert_eq!(
            encode(88, Modifiers::default(), &modes()),
            Some(b"\x1b[24~".to_vec())
        );
    }

    #[test]
    fn enter_tab_backspace() {
        assert_eq!(
            encode(28, Modifiers::default(), &modes()),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            encode(15, Modifiers::default(), &modes()),
            Some(b"\t".to_vec())
        );
        assert_eq!(
            encode(
                15,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
                &modes()
            ),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            encode(14, Modifiers::default(), &modes()),
            Some(vec![0x7F])
        );
    }

    #[test]
    fn bracketed_paste_wraps_content() {
        let on = Modes {
            bracketed_paste: true,
            ..Default::default()
        };
        assert_eq!(paste("ls", &on), b"\x1b[200~ls\x1b[201~".to_vec());
        assert_eq!(paste("ls", &modes()), b"ls".to_vec());
    }

    #[test]
    fn modifiers_track_state() {
        let mut mods = Modifiers::default();
        assert!(mods.update(42, true));
        assert!(mods.shift);
        assert!(!mods.update(30, true));
        assert!(mods.shift);
    }
}
