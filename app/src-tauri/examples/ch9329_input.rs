//! 通过 CH9329 串口注入真实键鼠报告（HID 端接在本机时会在本机生效）。
//!
//! 用法:
//!   ch9329_input keys <text>        输入小写字母/数字/空格/.-
//!   ch9329_input select-all-copy    Ctrl+A Ctrl+C
//!   ch9329_input mouse <dx> <dy>    相对鼠标移动
//!
//! 手动注入示例：HID 端接在本机时按键会在本机真实生效，运行前请把焦点
//! 放到预期窗口。串口打不开会 panic；不支持的字符只跳过并提示。
//! 结束时统一发送全松开，避免按键卡住。

use std::thread::sleep;
use std::time::Duration;

use app_lib::ch9329::protocol::{keyboard_key, modifier, mouse_rel};
use app_lib::ch9329::Ch9329;

fn open() -> Ch9329 {
    let ports = Ch9329::available_ports().expect("list serial ports");
    let name = ports
        .iter()
        .find_map(|p| match &p.port_type {
            serialport::SerialPortType::UsbPort(usb) if usb.vid == 0x1A86 => Some(p.port_name.clone()),
            _ => None,
        })
        .expect("CH34x serial port");
    Ch9329::open(&name, 9600).expect("open CH9329")
}

/// 小写字母、数字、空格、点、短横线的 HID 用法码。
fn hid_for(ch: char) -> Option<u8> {
    match ch {
        'a'..='z' => Some(0x04 + (ch as u8 - b'a')),
        '0' => Some(0x27),
        '1'..='9' => Some(0x1E + (ch as u8 - b'1')),
        ' ' => Some(0x2C),
        '.' => Some(0x37),
        '-' => Some(0x2D),
        _ => None,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut dev = open();
    let press = |dev: &mut Ch9329, mods: u8, key: u8| {
        dev.send(&keyboard_key(mods, key)).expect("send press");
        sleep(Duration::from_millis(50));
        dev.send(&keyboard_key(0, 0)).expect("send release");
        sleep(Duration::from_millis(50));
    };
    match args.get(1).map(String::as_str) {
        Some("keys") => {
            let text = args.get(2).cloned().unwrap_or_default();
            for ch in text.chars() {
                match hid_for(ch) {
                    Some(hid) => press(&mut dev, 0, hid),
                    None => println!("skip unsupported char {ch:?}"),
                }
            }
            println!("typed {text:?} via CH9329");
        }
        Some("select-all-copy") => {
            press(&mut dev, modifier::LEFT_CTRL, 0x04); // Ctrl+A
            press(&mut dev, modifier::LEFT_CTRL, 0x06); // Ctrl+C
            println!("sent Ctrl+A Ctrl+C via CH9329");
        }
        Some("mouse") => {
            let dx: i8 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(10);
            let dy: i8 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);
            dev.send(&mouse_rel(0, dx, dy, 0)).expect("mouse move");
            println!("moved mouse by ({dx},{dy}) via CH9329");
        }
        _ => println!("usage: ch9329_input keys <text> | select-all-copy | mouse <dx> <dy>"),
    }
    dev.release_all().ok();
}
