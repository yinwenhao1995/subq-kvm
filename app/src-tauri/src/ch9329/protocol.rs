//! CH9329 USB-HID 串口协议编码。
//!
//! 帧格式: 57 AB | 地址 | 命令 | 长度 | 数据 | 校验和
//! 校验和 = 前面所有字节之和的低 8 位。
//!
//! 本文件是纯编码层：只把命令拼成字节帧，不打开串口、不发送、不解析回包
//! （收发在 ch9329::Ch9329 中完成）。所有函数都无副作用，结果可安全缓存或比对。

/// 帧头魔数：CH9329 每帧固定以 0x57 0xAB 开头。
pub const HEAD: [u8; 2] = [0x57, 0xAB];
/// 默认设备地址；单芯片接法下为 0x00。
pub const ADDR: u8 = 0x00;

/// 命令码表：与芯片手册的 CMD_* 一一对应。
pub mod cmd {
    /// 读芯片信息（版本、USB 状态等）。
    pub const GET_INFO: u8 = 0x01;
    /// 键盘普通报告（8 字节：修饰键 + 保留 + 6 键）。
    pub const KEYBOARD: u8 = 0x02;
    /// 多媒体键报告。
    pub const MEDIA: u8 = 0x03;
    /// 绝对坐标鼠标（坐标映射到 0..=4095）。
    pub const MOUSE_ABS: u8 = 0x04;
    /// 相对位移鼠标（含滚轮）。
    pub const MOUSE_REL: u8 = 0x05;
    /// 自定义 HID 报告。
    pub const CUSTOM_HID: u8 = 0x06;
    /// 读取参数配置。
    pub const GET_CFG: u8 = 0x08;
    /// 写入参数配置。
    pub const SET_CFG: u8 = 0x09;
    /// 读取 USB 字符串描述符。
    pub const GET_USB_STRING: u8 = 0x0A;
    /// 写入 USB 字符串描述符。
    pub const SET_USB_STRING: u8 = 0x0B;
    /// 恢复默认配置。
    pub const RESET_CFG: u8 = 0x0C;
    /// 跳转 ISP 升级模式。
    pub const JUMP_ISP: u8 = 0x0D;
    /// 复位芯片。
    pub const RESET: u8 = 0x0F;
}

/// 键盘修饰键位掩码（报告第 0 字节），可按位或组合。
pub mod modifier {
    /// 左 Ctrl。
    pub const LEFT_CTRL: u8 = 0x01;
    /// 左 Shift。
    pub const LEFT_SHIFT: u8 = 0x02;
    /// 左 Alt。
    pub const LEFT_ALT: u8 = 0x04;
    /// 左 Win。
    pub const LEFT_GUI: u8 = 0x08;
    /// 右 Ctrl。
    pub const RIGHT_CTRL: u8 = 0x10;
    /// 右 Shift。
    pub const RIGHT_SHIFT: u8 = 0x20;
    /// 右 Alt。
    pub const RIGHT_ALT: u8 = 0x40;
    /// 右 Win。
    pub const RIGHT_GUI: u8 = 0x80;
}

/// 鼠标按键位掩码，可按位或组合表示同时按下。
pub mod button {
    /// 左键。
    pub const LEFT: u8 = 0x01;
    /// 右键。
    pub const RIGHT: u8 = 0x02;
    /// 中键。
    pub const MIDDLE: u8 = 0x04;
}

/// 累加和校验：所有字节之和的低 8 位。
///
/// 用 wrapping_add 逐字节累加，溢出时自然回绕，等价于对 256 取模；
/// 空切片返回 0。
pub fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |acc, b| acc.wrapping_add(*b))
}

/// 组一帧完整命令。
///
/// 参数：command 为命令码（见 cmd）；data 为数据段。
/// 返回：帧头、地址、命令、长度、数据、校验和依次拼接后的字节串。
/// 注意：长度字段是 u8，data 超过 255 字节时会被截断成一个错误长度，
/// 因此调用方必须自行保证数据段不超过 255 字节。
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
///
/// 参数：modifiers 为 modifier 位掩码；keys 为最多 6 个 HID 用法码，
/// 全 0 表示没有普通键按下。第 1 字节保留固定为 0。
pub fn keyboard(modifiers: u8, keys: [u8; 6]) -> Vec<u8> {
    let mut data = [0u8; 8];
    data[0] = modifiers;
    data[2..].copy_from_slice(&keys);
    frame(cmd::KEYBOARD, &data)
}

/// 单键按下/松开（松开时 key 传 0，modifiers 传 0）。
///
/// 参数：modifiers 为修饰键掩码；key 为 HID 用法码，0 表示无键。
/// 只占用 6 个键位中的第一个，因此不能同时表达多个普通键。
pub fn keyboard_key(modifiers: u8, key: u8) -> Vec<u8> {
    let mut keys = [0u8; 6];
    keys[0] = key;
    keyboard(modifiers, keys)
}

/// 绝对鼠标：坐标按目标分辨率映射到 0..=4095。
///
/// 参数：buttons 为 button 位掩码；x/y 为像素坐标；screen_w/screen_h 为
/// 被控端分辨率。返回完整命令帧。
/// 边界：分辨率为 0 时坐标按 0 处理，避免除零；比例计算用 u64 防止
/// u16/u32 相乘溢出，结果上限截到 4095。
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
///
/// 参数：buttons 为按键掩码；dx/dy 为本次位移（-128..=127）；wheel 为
/// 滚轮增量。超出 i8 范围的位移由调用方拆分多次发送。
pub fn mouse_rel(buttons: u8, dx: i8, dy: i8, wheel: i8) -> Vec<u8> {
    frame(
        cmd::MOUSE_REL,
        &[0x01, buttons, dx as u8, dy as u8, wheel as u8],
    )
}

/// 键盘全键松开。
/// 说明：修饰键与 6 个键位全部清零。
pub fn keyboard_release() -> Vec<u8> {
    keyboard(0, [0; 6])
}

/// 鼠标按键与滚轮归零。
/// 说明：用绝对鼠标命令发送全零报告，使按键状态被清空。
pub fn mouse_release() -> Vec<u8> {
    frame(cmd::MOUSE_ABS, &[0x02, 0, 0, 0, 0, 0, 0])
}

// 测试集：协议编码与芯片资料示例逐字节对齐。
// 覆盖：单键按下、全键松开、Shift+A、绝对/相对鼠标、读信息帧；
// 每个用例都把编码结果转成十六进制与手册示例比较，防止字节序或校验和回归。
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
