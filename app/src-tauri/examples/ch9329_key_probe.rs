//! 键盘注入诊断：全局钩子（与焦点无关）监听系统收到的按键，
//! 同时通过 CH9329 发送按键报告，判断芯片的键盘报告是否到达系统。
//!
//! 手动诊断：钩子只记录按下的 VK 且全部放行；等 1.2 秒让钩子装好后，
//! 连发 3 次 'a'（HID 0x04），最后检查是否看到 VK 0x41 并强制退出。
//! 串口找不到会 panic；钩子未装好时结果可能偏少。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use app_lib::ch9329::protocol::keyboard_key;
use app_lib::ch9329::Ch9329;
use app_lib::input::hook::{convert_event, spawn_grab, HookEvent};

fn open() -> Ch9329 {
    let ports = Ch9329::available_ports().expect("list ports");
    let name = ports
        .iter()
        .find_map(|p| match &p.port_type {
            serialport::SerialPortType::UsbPort(usb) if usb.vid == 0x1A86 => Some(p.port_name.clone()),
            _ => None,
        })
        .expect("CH34x serial port");
    Ch9329::open(&name, 9600).expect("open CH9329")
}

fn main() {
    let seen = Arc::new(Mutex::new(Vec::<u16>::new()));
    let recorder = Arc::clone(&seen);
    std::thread::spawn(move || {
        let _ = spawn_grab(move |event| {
            if let Some(HookEvent::Key { vk, pressed }) = convert_event(event) {
                if pressed {
                    if let Ok(mut list) = recorder.lock() {
                        list.push(vk);
                    }
                }
            }
            false // 全部放行
        });
    });

    std::thread::sleep(Duration::from_millis(1200)); // 等钩子装好
    let mut dev = open();
    match dev.query_config() {
        Ok(cfg) => println!("config: {cfg:02X?}"),
        Err(error) => println!("config read failed: {error}"),
    }
    for _ in 0..3 {
        dev.send(&keyboard_key(0, 0x04)).expect("press a");
        std::thread::sleep(Duration::from_millis(150));
        dev.send(&keyboard_key(0, 0)).expect("release a");
        std::thread::sleep(Duration::from_millis(250));
    }
    std::thread::sleep(Duration::from_millis(600));
    let keys = seen.lock().map(|list| list.clone()).unwrap_or_default();
    println!("hook saw VK codes: {:02X?}", &keys[..keys.len().min(30)]);
    println!("keyboard reaches OS: {}", keys.contains(&0x41));
    std::process::exit(0);
}
