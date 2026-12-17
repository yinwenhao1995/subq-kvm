//! CH9329 键盘回环：安装全局钩子（全部放行），通过 CH9329 发送 ScrollLock，
//! 看钩子是否收到系统级按键事件。ScrollLock 没有文本副作用。
//!
//! 手动回环诊断：串口找不到或打不开会直接 panic；命令行参数按十六进制
//! 解析为 HID 用法码，缺省为 ScrollLock(0x47)。钩子只记录不拦截，
//! 800ms 后打印收到的事件并强制退出。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use app_lib::ch9329::protocol::keyboard_key;
use app_lib::ch9329::Ch9329;

fn main() {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let record = Arc::clone(&seen);
    std::thread::spawn(move || {
        let _ = rdev::grab(move |event: rdev::Event| {
            if let Ok(mut list) = record.lock() {
                if list.len() < 20 {
                    list.push(format!("{:?}", event.event_type));
                }
            }
            Some(event)
        });
    });
    std::thread::sleep(Duration::from_millis(500));

    let ports = Ch9329::available_ports().expect("list serial ports");
    let name = ports
        .iter()
        .find_map(|p| match &p.port_type {
            serialport::SerialPortType::UsbPort(usb) if usb.vid == 0x1A86 => Some(p.port_name.clone()),
            _ => None,
        })
        .expect("CH34x serial port");
    let mut dev = Ch9329::open(&name, 9600).expect("open CH9329");

    // 默认 ScrollLock = HID 0x47（无文本副作用）；也可传入 HID 键码，如 0E 19 10 = k v m。
    let codes: Vec<u8> = std::env::args()
        .skip(1)
        .filter_map(|arg| u8::from_str_radix(arg.trim_start_matches("0x"), 16).ok())
        .collect();
    let codes = if codes.is_empty() { vec![0x47] } else { codes };
    for code in codes {
        dev.send(&keyboard_key(0, code)).expect("send press");
        std::thread::sleep(Duration::from_millis(120));
        dev.send(&keyboard_key(0, 0)).expect("send release");
        std::thread::sleep(Duration::from_millis(120));
    }
    std::thread::sleep(Duration::from_millis(800));

    if let Ok(list) = seen.lock() {
        println!("captured {} events", list.len());
        for item in list.iter() {
            println!("seen: {item}");
        }
    }
    std::process::exit(0);
}
