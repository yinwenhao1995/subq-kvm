//! CH9329 USB-HID 串口协议编码。
//!
//! 帧格式: 57 AB | 地址 | 命令 | 长度 | 数据 | 校验和
//! 校验和 = 前面所有字节之和的低 8 位。

pub const HEAD: [u8; 2] = [0x57, 0xAB];
pub const ADDR: u8 = 0x00;

pub mod cmd {
    pub const GET_INFO: u8 = 0x01;
    pub const KEYBOARD: u8 = 0x02;
    pub const MEDIA: u8 = 0x03;
    pub const MOUSE_ABS: u8 = 0x04;
    pub const MOUSE_REL: u8 = 0x05;
    pub const CUSTOM_HID: u8 = 0x06;
    pub const GET_CFG: u8 = 0x08;
    pub const SET_CFG: u8 = 0x09;
    pub const GET_USB_STRING: u8 = 0x0A;
    pub const SET_USB_STRING: u8 = 0x0B;
    pub const RESET_CFG: u8 = 0x0C;
    pub const JUMP_ISP: u8 = 0x0D;
    pub const RESET: u8 = 0x0F;
}

pub mod modifier {
    pub const LEFT_CTRL: u8 = 0x01;
    pub const LEFT_SHIFT: u8 = 0x02;
    pub const LEFT_ALT: u8 = 0x04;
    pub const LEFT_GUI: u8 = 0x08;
    pub const RIGHT_CTRL: u8 = 0x10;
    pub const RIGHT_SHIFT: u8 = 0x20;
    pub const RIGHT_ALT: u8 = 0x40;
    pub const RIGHT_GUI: u8 = 0x80;
}

pub mod button {
    pub const LEFT: u8 = 0x01;
    pub const RIGHT: u8 = 0x02;
    pub const MIDDLE: u8 = 0x04;
}

/// 累加和校验：所有字节之和的低 8 位。
pub fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |acc, b| acc.wrapping_add(*b))
}

/// 组一帧完整命令。
pub fn frame(command: u8, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 6);
    out.extend_from_slice(&HEAD);
    out.push(ADDR);
    out.push(command);
    out.push(data.len() as u8);
    out.extend_from_slice(data);
    let sum = checksum(&out);
    out.push(sum);
    out
}

/// 键盘普通报告：修饰键 + 保留字节 + 6 个键位。
pub fn keyboard(modifiers: u8, keys: [u8; 6]) -> Vec<u8> {
    let mut data = [0u8; 8];
    data[0] = modifiers;
    data[2..].copy_from_slice(&keys);
    frame(cmd::KEYBOARD, &data)
}

/// 单键按下/松开（松开时 key 传 0，modifiers 传 0）。
pub fn keyboard_key(modifiers: u8, key: u8) -> Vec<u8> {
    let mut keys = [0u8; 6];
    keys[0] = key;
    keyboard(modifiers, keys)
}

/// 绝对鼠标：坐标按目标分辨率映射到 0..=4095。
pub fn mouse_abs(buttons: u8, x: u16, y: u16, screen_w: u32, screen_h: u32) -> Vec<u8> {
    let x4 = if screen_w == 0 { 0 } else { ((x as u64 * 4096) / screen_w as u64).min(4095) as u16 };
    let y4 = if screen_h == 0 { 0 } else { ((y as u64 * 4096) / screen_h as u64).min(4095) as u16 };
    let data = [
        0x02,
        buttons,
        (x4 & 0xFF) as u8,
        (x4 >> 8) as u8,
        (y4 & 0xFF) as u8,
        (y4 >> 8) as u8,
        0x00,
    ];
    frame(cmd::MOUSE_ABS, &data)
}

/// 相对鼠标：dx/dy/wheel 为有符号字节。
pub fn mouse_rel(buttons: u8, dx: i8, dy: i8, wheel: i8) -> Vec<u8> {
    frame(
        cmd::MOUSE_REL,
        &[0x01, buttons, dx as u8, dy as u8, wheel as u8],
    )
}

/// 键盘全键松开。
pub fn keyboard_release() -> Vec<u8> {
    keyboard(0, [0; 6])
}

/// 鼠标按键与滚轮归零。
pub fn mouse_release() -> Vec<u8> {
    frame(cmd::MOUSE_ABS, &[0x02, 0, 0, 0, 0, 0, 0])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn press_a_matches_datasheet_example() {
        assert_eq!(hex(&keyboard_key(0, 0x04)), "57 AB 00 02 08 00 00 04 00 00 00 00 00 10");
    }

    #[test]
    fn release_all_matches_datasheet_example() {
        assert_eq!(hex(&keyboard_release()), "57 AB 00 02 08 00 00 00 00 00 00 00 00 0C");
    }

    #[test]
    fn shift_a_matches_datasheet_example() {
        assert_eq!(
            hex(&keyboard_key(modifier::LEFT_SHIFT, 0x04)),
            "57 AB 00 02 08 02 00 04 00 00 00 00 00 12"
        );
    }

    #[test]
    fn absolute_mouse_matches_datasheet_example() {
        assert_eq!(
            hex(&mouse_abs(0, 100, 100, 1280, 768)),
            "57 AB 00 04 07 02 00 40 01 15 02 00 67"
        );
        // 资料里的第二个例子是手算的：x 截断、y 四舍五入，口径不一致。
        // 本实现统一截断，因此这里按统一口径断言（y=2666=0x0A6A）。
        assert_eq!(
            hex(&mouse_abs(0, 968, 500, 1280, 768)),
            "57 AB 00 04 07 02 00 19 0C 6A 0A 00 A8"
        );
    }

    #[test]
    fn relative_mouse_matches_datasheet_example() {
        assert_eq!(hex(&mouse_rel(0, 3, 0, 0)), "57 AB 00 05 05 01 00 03 00 00 10");
    }

    #[test]
    fn get_info_matches_datasheet_example() {
        assert_eq!(hex(&frame(cmd::GET_INFO, &[])), "57 AB 00 01 00 03");
    }
}
