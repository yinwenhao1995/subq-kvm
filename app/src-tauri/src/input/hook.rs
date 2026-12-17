//! 全局键鼠钩子：把 rdev 事件映射成 KVM 输入，并识别切换热键。
//!
//! 分三层：key_to_vk/button_to_ch9329 做单个按键的编码转换；
//! convert_event 把 rdev 事件裁剪成 KVM 关心的 HookEvent；
//! spawn_grab 在独立线程里安装全局钩子，由回调决定每个事件是转发
//! 给被控机还是留给本机。

use rdev::{Button, Event, EventType, Key};

/// 全局输入事件（只保留 KVM 关心的部分）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HookEvent {
    /// 按键：vk 为 Windows 虚拟键码。
    Key { vk: u16, pressed: bool },
    /// 鼠标按键：mask 为 CH9329 按键位。
    Button { mask: u8, pressed: bool },
    /// 鼠标移动：屏幕绝对坐标（像素）。
    MouseMove { x: f64, y: f64 },
    /// 滚轮：正值向上/向右。
    Wheel { delta_x: i64, delta_y: i64 },
}

/// rdev 的按键映射到 Windows 虚拟键码，复用 keymap 的 HID 映射。
///
/// 参数：key rdev 的按键枚举。
/// 返回：Windows 虚拟键码；Function 与 Unknown 返回 None。
/// 说明：返回的是 VK，后续由 keymap 再转成 HID 用法码；左右修饰键
/// 在这里就能区分。
pub fn key_to_vk(key: Key) -> Option<u16> {
    let vk = match key {
        Key::Alt => 0x12,
        Key::AltGr => 0xA5,
        Key::Backspace => 0x08,
        Key::CapsLock => 0x14,
        Key::ControlLeft => 0xA2,
        Key::ControlRight => 0xA3,
        Key::Delete => 0x2E,
        Key::DownArrow => 0x28,
        Key::End => 0x23,
        Key::Escape => 0x1B,
        Key::F1 => 0x70,
        Key::F2 => 0x71,
        Key::F3 => 0x72,
        Key::F4 => 0x73,
        Key::F5 => 0x74,
        Key::F6 => 0x75,
        Key::F7 => 0x76,
        Key::F8 => 0x77,
        Key::F9 => 0x78,
        Key::F10 => 0x79,
        Key::F11 => 0x7A,
        Key::F12 => 0x7B,
        Key::Home => 0x24,
        Key::LeftArrow => 0x25,
        Key::MetaLeft => 0x5B,
        Key::MetaRight => 0x5C,
        Key::PageDown => 0x22,
        Key::PageUp => 0x21,
        Key::Return => 0x0D,
        Key::RightArrow => 0x27,
        Key::ShiftLeft => 0xA0,
        Key::ShiftRight => 0xA1,
        Key::Space => 0x20,
        Key::Tab => 0x09,
        Key::UpArrow => 0x26,
        Key::PrintScreen => 0x2C,
        Key::ScrollLock => 0x91,
        Key::Pause => 0x13,
        Key::NumLock => 0x90,
        Key::BackQuote => 0xC0,
        Key::Num0 => 0x30,
        Key::Num1 => 0x31,
        Key::Num2 => 0x32,
        Key::Num3 => 0x33,
        Key::Num4 => 0x34,
        Key::Num5 => 0x35,
        Key::Num6 => 0x36,
        Key::Num7 => 0x37,
        Key::Num8 => 0x38,
        Key::Num9 => 0x39,
        Key::Minus => 0xBD,
        Key::Equal => 0xBB,
        Key::KeyA => 0x41,
        Key::KeyB => 0x42,
        Key::KeyC => 0x43,
        Key::KeyD => 0x44,
        Key::KeyE => 0x45,
        Key::KeyF => 0x46,
        Key::KeyG => 0x47,
        Key::KeyH => 0x48,
        Key::KeyI => 0x49,
        Key::KeyJ => 0x4A,
        Key::KeyK => 0x4B,
        Key::KeyL => 0x4C,
        Key::KeyM => 0x4D,
        Key::KeyN => 0x4E,
        Key::KeyO => 0x4F,
        Key::KeyP => 0x50,
        Key::KeyQ => 0x51,
        Key::KeyR => 0x52,
        Key::KeyS => 0x53,
        Key::KeyT => 0x54,
        Key::KeyU => 0x55,
        Key::KeyV => 0x56,
        Key::KeyW => 0x57,
        Key::KeyX => 0x58,
        Key::KeyY => 0x59,
        Key::KeyZ => 0x5A,
        Key::LeftBracket => 0xDB,
        Key::RightBracket => 0xDD,
        Key::SemiColon => 0xBA,
        Key::Quote => 0xDE,
        Key::BackSlash => 0xDC,
        Key::IntlBackslash => 0xE2,
        Key::Comma => 0xBC,
        Key::Dot => 0xBE,
        Key::Slash => 0xBF,
        Key::Insert => 0x2D,
        Key::KpReturn => 0x0D,
        Key::KpMinus => 0x6D,
        Key::KpPlus => 0x6B,
        Key::KpMultiply => 0x6A,
        Key::KpDivide => 0x6F,
        Key::Kp0 => 0x60,
        Key::Kp1 => 0x61,
        Key::Kp2 => 0x62,
        Key::Kp3 => 0x63,
        Key::Kp4 => 0x64,
        Key::Kp5 => 0x65,
        Key::Kp6 => 0x66,
        Key::Kp7 => 0x67,
        Key::Kp8 => 0x68,
        Key::Kp9 => 0x69,
        Key::KpDelete => 0x6E,
        Key::Function | Key::Unknown(_) => return None,
    };
    Some(vk)
}

/// 鼠标按键映射到 CH9329 按键位。
///
/// 返回：左 0x01、右 0x02、中 0x04；未知按键返回 None。
pub fn button_to_ch9329(button: Button) -> Option<u8> {
    match button {
        Button::Left => Some(0x01),
        Button::Right => Some(0x02),
        Button::Middle => Some(0x04),
        Button::Unknown(_) => None,
    }
}

/// 把 rdev 事件转成 HookEvent，不关心的返回 None。
///
/// 参数：event rdev 原始事件。
/// 返回：按键/鼠标键/移动/滚轮映射为对应 HookEvent；无法映射的按键
/// （如 Function）返回 None，调用方应把它当作“本机继续处理”。
/// 说明：只读事件，不改变任何状态。
pub fn convert_event(event: &Event) -> Option<HookEvent> {
    match event.event_type {
        EventType::KeyPress(key) => key_to_vk(key).map(|vk| HookEvent::Key { vk, pressed: true }),
        EventType::KeyRelease(key) => {
            key_to_vk(key).map(|vk| HookEvent::Key { vk, pressed: false })
        }
        EventType::ButtonPress(button) => button_to_ch9329(button)
            .map(|mask| HookEvent::Button { mask, pressed: true }),
        EventType::ButtonRelease(button) => button_to_ch9329(button)
            .map(|mask| HookEvent::Button { mask, pressed: false }),
        EventType::MouseMove { x, y } => Some(HookEvent::MouseMove { x, y }),
        EventType::Wheel { delta_x, delta_y } => Some(HookEvent::Wheel { delta_x, delta_y }),
    }
}

/// Ctrl+Alt+F12 热键状态：只在按下的边沿触发一次。
#[derive(Debug, Default)]
pub struct HotkeyState {
    /// 任一 Ctrl 是否按住。
    ctrl: bool,
    /// 任一 Alt 是否按住。
    alt: bool,
    /// F12 是否按住（用于只在按下边沿触发）。
    f12: bool,
}

impl HotkeyState {
    /// 处理一个按键事件，返回是否触发“切换输入”热键。
    ///
    /// 参数：vk 虚拟键码；pressed 按下为 true，松开为 false。
    /// 返回：仅在 F12 由松开变为按下、且 Ctrl 与 Alt 同时按住时为 true；
    /// 长按重复、松开 F12 或修饰键不全都返回 false。
    /// 副作用：更新内部的 Ctrl/Alt/F12 按住状态，因此必须按事件顺序调用。
    pub fn on_key(&mut self, vk: u16, pressed: bool) -> bool {
        match vk {
            0x11 | 0xA2 | 0xA3 => self.ctrl = pressed,
            0x12 | 0xA4 | 0xA5 => self.alt = pressed,
            0x7B => {
                let was_down = self.f12;
                self.f12 = pressed;
                return pressed && !was_down && self.ctrl && self.alt;
            }
            _ => {}
        }
        false
    }
}

/// 启动全局输入钩子线程。
///
/// handler 对每个事件返回 true 表示吞掉并转发到被控机，false 表示本机继续处理。
/// rdev 的钩子无法卸载，线程会一直运行到进程退出。
///
/// 参数：handler 事件回调，必须 Send 且活得和线程一样久。
/// 返回：成功时为钩子线程的 JoinHandle；线程创建失败返回 io::Error。
/// 说明：线程名为 kvm-input-hook；钩子安装失败（如缺少权限）只记录
/// log::error，不会让线程 panic，因此句柄正常结束也可能意味着钩子没装上。
/// 钩子线程会持续捕获全系统输入，属于高权限操作。
pub fn spawn_grab<F>(handler: F) -> std::io::Result<std::thread::JoinHandle<()>>
where
    F: Fn(&Event) -> bool + Send + 'static,
{
    std::thread::Builder::new()
        .name("kvm-input-hook".into())
        .spawn(move || {
            if let Err(error) = rdev::grab(move |event| {
                if handler(&event) {
                    None
                } else {
                    Some(event)
                }
            }) {
                log::error!("global input hook failed: {error:?}");
            }
        })
}

// 测试集：rdev→VK→CH9329 的映射与热键状态机。
// 覆盖：字母/数字/特殊键/小键盘/修饰键的 VK、未知键忽略、Ctrl+Alt+F12
// 只在按下边沿触发一次、鼠标按键位、rdev 事件到 HookEvent 的转换。
#[cfg(test)]
mod tests {
    use super::*;
    use rdev::{Button, Key};

    #[test]
    fn letters_and_special_keys_map_to_vk() {
        assert_eq!(key_to_vk(Key::KeyA), Some(0x41));
        assert_eq!(key_to_vk(Key::KeyZ), Some(0x5A));
        assert_eq!(key_to_vk(Key::Num1), Some(0x31));
        assert_eq!(key_to_vk(Key::Num0), Some(0x30));
        assert_eq!(key_to_vk(Key::Return), Some(0x0D));
        assert_eq!(key_to_vk(Key::Escape), Some(0x1B));
        assert_eq!(key_to_vk(Key::Space), Some(0x20));
        assert_eq!(key_to_vk(Key::UpArrow), Some(0x26));
        assert_eq!(key_to_vk(Key::F12), Some(0x7B));
        assert_eq!(key_to_vk(Key::Kp5), Some(0x65));
        assert_eq!(key_to_vk(Key::Comma), Some(0xBC));
    }

    #[test]
    fn modifiers_map_to_specific_vk() {
        assert_eq!(key_to_vk(Key::ShiftLeft), Some(0xA0));
        assert_eq!(key_to_vk(Key::ShiftRight), Some(0xA1));
        assert_eq!(key_to_vk(Key::ControlLeft), Some(0xA2));
        assert_eq!(key_to_vk(Key::ControlRight), Some(0xA3));
        assert_eq!(key_to_vk(Key::Alt), Some(0x12));
        assert_eq!(key_to_vk(Key::AltGr), Some(0xA5));
        assert_eq!(key_to_vk(Key::MetaLeft), Some(0x5B));
        assert_eq!(key_to_vk(Key::MetaRight), Some(0x5C));
    }

    #[test]
    fn unknown_keys_are_ignored() {
        assert_eq!(key_to_vk(Key::Function), None);
        assert_eq!(key_to_vk(Key::Unknown(0)), None);
    }

    #[test]
    fn hotkey_toggles_once_per_press() {
        let mut hotkey = HotkeyState::default();
        assert!(!hotkey.on_key(0xA2, true), "按下 Ctrl 不触发");
        assert!(!hotkey.on_key(0xA4, true), "按下 Alt 不触发");
        assert!(hotkey.on_key(0x7B, true), "Ctrl+Alt+F12 触发");
        assert!(!hotkey.on_key(0x7B, true), "长按重复不重复触发");
        assert!(!hotkey.on_key(0x7B, false));
        assert!(hotkey.on_key(0x7B, true), "再次按下再触发");
        assert!(!hotkey.on_key(0xA4, false));
        assert!(!hotkey.on_key(0x7B, false));
        assert!(!hotkey.on_key(0x7B, true), "Alt 已松开，不应触发");
    }

    #[test]
    fn buttons_map_to_ch9329_bits() {
        assert_eq!(button_to_ch9329(Button::Left), Some(0x01));
        assert_eq!(button_to_ch9329(Button::Right), Some(0x02));
        assert_eq!(button_to_ch9329(Button::Middle), Some(0x04));
        assert_eq!(button_to_ch9329(Button::Unknown(7)), None);
    }
    #[test]
    fn rdev_events_convert_to_hook_events() {
        let event = |event_type| rdev::Event {
            time: std::time::SystemTime::now(),
            name: None,
            event_type,
        };
        assert_eq!(
            convert_event(&event(rdev::EventType::KeyPress(Key::KeyA))),
            Some(HookEvent::Key { vk: 0x41, pressed: true })
        );
        assert_eq!(
            convert_event(&event(rdev::EventType::KeyRelease(Key::KeyA))),
            Some(HookEvent::Key { vk: 0x41, pressed: false })
        );
        assert_eq!(
            convert_event(&event(rdev::EventType::ButtonPress(rdev::Button::Left))),
            Some(HookEvent::Button { mask: 0x01, pressed: true })
        );
        assert_eq!(
            convert_event(&event(rdev::EventType::MouseMove { x: 10.0, y: 20.0 })),
            Some(HookEvent::MouseMove { x: 10.0, y: 20.0 })
        );
        assert_eq!(convert_event(&event(rdev::EventType::KeyPress(Key::Function))), None);
    }
}