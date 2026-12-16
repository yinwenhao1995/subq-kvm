//! Windows 虚拟键码（VK）到 USB HID / CH9329 报告的映射。

use crate::ch9329::protocol::modifier;

/// 普通键：返回 HID 键盘用法码（Usage Page 0x07）。
pub fn vk_to_hid(vk: u16) -> Option<u8> {
    let code = match vk {
        0x41..=0x5A => 0x04 + (vk - 0x41) as u8, // A-Z
        0x31..=0x39 => 0x1E + (vk - 0x31) as u8, // 1-9
        0x30 => 0x27,                          // 0
        0x08 => 0x2A,                          // Backspace
        0x09 => 0x2B,                          // Tab
        0x0D => 0x28,                          // Enter
        0x1B => 0x29,                          // Esc
        0x20 => 0x2C,                          // Space
        0x2C => 0x46,                          // PrintScreen
        0x2D => 0x49,                          // Insert
        0x2E => 0x4C,                          // Delete
        0x21 => 0x4B,                          // PageUp
        0x22 => 0x4E,                          // PageDown
        0x23 => 0x4D,                          // End
        0x24 => 0x4A,                          // Home
        0x25 => 0x50,                          // Left
        0x26 => 0x52,                          // Up
        0x27 => 0x4F,                          // Right
        0x28 => 0x51,                          // Down
        0x13 => 0x48,                          // Pause
        0x14 => 0x39,                          // CapsLock
        0x5D => 0x65,                          // Application
        0x90 => 0x53,                          // NumLock
        0x91 => 0x47,                          // ScrollLock
        0x60 => 0x62,                          // 小键盘 0
        0x61..=0x69 => 0x59 + (vk - 0x61) as u8, // 小键盘 1-9
        0x6A => 0x55,                          // 小键盘 *
        0x6B => 0x57,                          // 小键盘 +
        0x6D => 0x56,                          // 小键盘 -
        0x6E => 0x63,                          // 小键盘 .
        0x6F => 0x54,                          // 小键盘 /
        0x70..=0x87 => 0x3A + (vk - 0x70) as u8, // F1-F24
        0xBA => 0x33,                          // ;
        0xBB => 0x2E,                          // =
        0xBC => 0x36,                          // ,
        0xBD => 0x2D,                          // -
        0xBE => 0x37,                          // .
        0xBF => 0x38,                          // /
        0xC0 => 0x35,                          // `
        0xDB => 0x2F,                          // [
        0xDC => 0x31,                          // \
        0xDD => 0x30,                          // ]
        0xDE => 0x34,                          // '
        0xE2 => 0x64,                          // 非美键盘 \|
        _ => return None,
    };
    Some(code)
}

/// 修饰键：返回 CH9329 报告里的修饰位。
///
/// 通用 VK（SHIFT/CONTROL/MENU）无法区分左右，按左键处理；
/// 全局钩子拿到扫描码后可再区分。
pub fn vk_to_modifier(vk: u16) -> Option<u8> {
    let bit = match vk {
        0x10 | 0xA0 => modifier::LEFT_SHIFT,
        0xA1 => modifier::RIGHT_SHIFT,
        0x11 | 0xA2 => modifier::LEFT_CTRL,
        0xA3 => modifier::RIGHT_CTRL,
        0x12 | 0xA4 => modifier::LEFT_ALT,
        0xA5 => modifier::RIGHT_ALT,
        0x5B => modifier::LEFT_GUI,
        0x5C => modifier::RIGHT_GUI,
        _ => return None,
    };
    Some(bit)
}

/// 键盘当前状态：修饰位 + 最多 6 个同时按下的普通键（USB 引导键盘报告）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct KeyboardState {
    modifiers: u8,
    keys: [u8; 6],
}

impl KeyboardState {
    /// 按下一个键。重复按下不会产生重复项；超过 6 键的部分丢弃。
    pub fn press(&mut self, vk: u16) {
        if let Some(bit) = vk_to_modifier(vk) {
            self.modifiers |= bit;
            return;
        }
        if let Some(hid) = vk_to_hid(vk) {
            if self.keys.contains(&hid) {
                return;
            }
            if let Some(slot) = self.keys.iter_mut().find(|k| **k == 0) {
                *slot = hid;
            }
        }
    }

    /// 松开一个键。
    pub fn release(&mut self, vk: u16) {
        if let Some(bit) = vk_to_modifier(vk) {
            self.modifiers &= !bit;
            return;
        }
        if let Some(hid) = vk_to_hid(vk) {
            if let Some(slot) = self.keys.iter_mut().find(|k| **k == hid) {
                *slot = 0;
            }
        }
    }

    /// 当前报告：(修饰位, 6 个键位)。
    pub fn report(&self) -> (u8, [u8; 6]) {
        (self.modifiers, self.keys)
    }

    /// 清空所有按键状态（切换控制端、断线时用）。
    pub fn release_all(&mut self) {
        self.modifiers = 0;
        self.keys = [0; 6];
    }
}


/// 单个字符 → (修饰位, HID 键码)，按 US 键盘布局。
pub fn char_to_key(ch: char) -> Option<(u8, u8)> {
    use modifier::LEFT_SHIFT as SHIFT;
    let pair = match ch {
        'a'..='z' => (0, 0x04 + (ch as u8 - b'a')),
        'A'..='Z' => (SHIFT, 0x04 + (ch as u8 - b'A')),
        '1'..='9' => (0, 0x1E + (ch as u8 - b'1')),
        '0' => (0, 0x27),
        ' ' => (0, 0x2C),
        '\n' | '\r' => (0, 0x28),
        '\t' => (0, 0x09),
        '\u{8}' => (0, 0x2A),
        '!' => (SHIFT, 0x1E),
        '@' => (SHIFT, 0x1F),
        '#' => (SHIFT, 0x20),
        '$' => (SHIFT, 0x21),
        '%' => (SHIFT, 0x22),
        '^' => (SHIFT, 0x23),
        '&' => (SHIFT, 0x24),
        '*' => (SHIFT, 0x25),
        '(' => (SHIFT, 0x26),
        ')' => (SHIFT, 0x27),
        '-' => (0, 0x2D),
        '_' => (SHIFT, 0x2D),
        '=' => (0, 0x2E),
        '+' => (SHIFT, 0x2E),
        '[' => (0, 0x2F),
        '{' => (SHIFT, 0x2F),
        ']' => (0, 0x30),
        '}' => (SHIFT, 0x30),
        '\\' => (0, 0x31),
        '|' => (SHIFT, 0x31),
        ';' => (0, 0x33),
        ':' => (SHIFT, 0x33),
        '\'' => (0, 0x34),
        '"' => (SHIFT, 0x34),
        '\u{60}' => (0, 0x35),
        '~' => (SHIFT, 0x35),
        ',' => (0, 0x36),
        '<' => (SHIFT, 0x36),
        '.' => (0, 0x37),
        '>' => (SHIFT, 0x37),
        '/' => (0, 0x38),
        '?' => (SHIFT, 0x38),
        _ => return None,
    };
    Some(pair)
}

/// 文本 → 依次要发送的 (修饰位, HID 键码)；无法映射的字符（如中文）跳过。
pub fn text_to_reports(text: &str) -> Vec<(u8, u8)> {
    text.chars().filter_map(char_to_key).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_digits_map_to_hid_usage() {
        assert_eq!(vk_to_hid(0x41), Some(0x04)); // A
        assert_eq!(vk_to_hid(0x5A), Some(0x1D)); // Z
        assert_eq!(vk_to_hid(0x31), Some(0x1E)); // 1
        assert_eq!(vk_to_hid(0x30), Some(0x27)); // 0
    }

    #[test]
    fn common_keys_map_to_hid_usage() {
        assert_eq!(vk_to_hid(0x1B), Some(0x29)); // Esc
        assert_eq!(vk_to_hid(0x0D), Some(0x28)); // Enter
        assert_eq!(vk_to_hid(0x09), Some(0x2B)); // Tab
        assert_eq!(vk_to_hid(0x08), Some(0x2A)); // Backspace
        assert_eq!(vk_to_hid(0x20), Some(0x2C)); // Space
        assert_eq!(vk_to_hid(0x25), Some(0x50)); // Left
        assert_eq!(vk_to_hid(0x27), Some(0x4F)); // Right
        assert_eq!(vk_to_hid(0x26), Some(0x52)); // Up
        assert_eq!(vk_to_hid(0x28), Some(0x51)); // Down
        assert_eq!(vk_to_hid(0x70), Some(0x3A)); // F1
        assert_eq!(vk_to_hid(0x7B), Some(0x45)); // F12
    }

    #[test]
    fn modifiers_map_to_ch9329_bits() {
        assert_eq!(vk_to_modifier(0xA0), Some(modifier::LEFT_SHIFT));
        assert_eq!(vk_to_modifier(0xA1), Some(modifier::RIGHT_SHIFT));
        assert_eq!(vk_to_modifier(0xA2), Some(modifier::LEFT_CTRL));
        assert_eq!(vk_to_modifier(0xA3), Some(modifier::RIGHT_CTRL));
        assert_eq!(vk_to_modifier(0xA4), Some(modifier::LEFT_ALT));
        assert_eq!(vk_to_modifier(0xA5), Some(modifier::RIGHT_ALT));
        assert_eq!(vk_to_modifier(0x5B), Some(modifier::LEFT_GUI));
        assert_eq!(vk_to_modifier(0x5C), Some(modifier::RIGHT_GUI));
        // 通用修饰键无法区分左右，默认左。
        assert_eq!(vk_to_modifier(0x10), Some(modifier::LEFT_SHIFT));
        assert_eq!(vk_to_modifier(0x11), Some(modifier::LEFT_CTRL));
        assert_eq!(vk_to_modifier(0x12), Some(modifier::LEFT_ALT));
        // 非修饰键
        assert_eq!(vk_to_modifier(0x41), None);
    }

    #[test]
    fn press_and_release_track_modifiers_and_keys() {
        let mut state = KeyboardState::default();
        state.press(0xA2); // 左 Ctrl
        state.press(0x41); // A
        assert_eq!(state.report(), (modifier::LEFT_CTRL, [0x04, 0, 0, 0, 0, 0]));
        state.release(0x41);
        assert_eq!(state.report(), (modifier::LEFT_CTRL, [0; 6]));
        state.release(0xA2);
        assert_eq!(state.report(), (0, [0; 6]));
    }

    #[test]
    fn repeated_press_does_not_duplicate() {
        let mut state = KeyboardState::default();
        state.press(0x41);
        state.press(0x41);
        assert_eq!(state.report(), (0, [0x04, 0, 0, 0, 0, 0]));
    }

    #[test]
    fn six_key_rollover_limit() {
        let mut state = KeyboardState::default();
        for vk in [0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47] {
            state.press(vk);
        }
        let (_, keys) = state.report();
        assert_eq!(keys, [0x04, 0x05, 0x06, 0x07, 0x08, 0x09], "第 7 个键应被丢弃");
    }

    #[test]
    fn release_all_clears_state() {
        let mut state = KeyboardState::default();
        state.press(0xA0);
        state.press(0x41);
        state.release_all();
        assert_eq!(state.report(), (0, [0; 6]));
    }

    #[test]
    fn text_maps_to_key_reports() {
        assert_eq!(text_to_reports("kvm"), vec![(0, 0x0E), (0, 0x19), (0, 0x10)]);
        assert_eq!(text_to_reports("A"), vec![(modifier::LEFT_SHIFT, 0x04)]);
        assert_eq!(
            text_to_reports("1!"),
            vec![(0, 0x1E), (modifier::LEFT_SHIFT, 0x1E)]
        );
        assert_eq!(
            text_to_reports("a b"),
            vec![(0, 0x04), (0, 0x2C), (0, 0x05)]
        );
        assert_eq!(text_to_reports("\n"), vec![(0, 0x28)]);
        assert_eq!(
            text_to_reports("?:"),
            vec![
                (modifier::LEFT_SHIFT, 0x38),
                (modifier::LEFT_SHIFT, 0x33)
            ]
        );
        assert!(text_to_reports("你好").is_empty(), "非 ASCII 无法直接输入");
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let mut state = KeyboardState::default();
        state.press(0xFF); // 0xFF 不是有效 VK
        assert_eq!(state.report(), (0, [0; 6]));
        assert_eq!(vk_to_hid(0xFF), None);
    }
}