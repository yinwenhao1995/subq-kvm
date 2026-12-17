//! 联合冒烟测试：采集卡持续抓帧 + 全局钩子记录输入 + CH9329 发送无害报告，
//! 运行 5 秒后退出进程释放钩子，并输出可对照的统计。
//!
//! 手动诊断示例：采集卡与 CH9329 缺一不可（用 expect 直接 panic），
//! 钩子线程持续记录事件，5 秒采集结束后打印帧率、吞吐、钩子事件数，
//! 最后 process::exit 释放钩子。CH9329 只发“全部松开”，不会真的敲键。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use app_lib::capture;
use app_lib::ch9329::Ch9329;
use rdev::{simulate, EventType, Key};

fn main() {
    capture::init();

    // 1. 采集卡：1920x1080，优先最高帧率。
    let cams = capture::list_cameras().expect("enumerate cameras");
    let (index, name) = cams
        .into_iter()
        .find(|(_, n)| n.contains("USB3 Video"))
        .expect("USB3 Video capture card");
    let mut cam = capture::open(index, 1920, 1080).expect("open capture card");
    println!("capture: {name} {:?}", cam.camera_format());

    // 2. CH9329：只发送“全部松开”的无害报告，不真正敲键。
    match Ch9329::available_ports() {
        Ok(ports) => {
            let port = ports.iter().find_map(|p| match &p.port_type {
                serialport::SerialPortType::UsbPort(usb) if usb.vid == 0x1A86 => {
                    Some(p.port_name.clone())
                }
                _ => None,
            });
            match port {
                Some(port) => match Ch9329::open(&port, 9600) {
                    Ok(mut dev) => {
                        let info = dev.query_info().unwrap_or_default();
                        let released = dev.release_all();
                        println!(
                            "ch9329: {port} info={:02X?} release-all={:?}",
                            &info[..info.len().min(6)],
                            released.err()
                        );
                    }
                    Err(error) => println!("ch9329 open failed: {error}"),
                },
                None => println!("ch9329: no CH34x port"),
            }
        }
        Err(error) => println!("ch9329 port list failed: {error}"),
    }

    // 3. 全局钩子：记录事件但全部放行。
    let events = Arc::new(AtomicUsize::new(0));
    let names = Arc::new(Mutex::new(Vec::<String>::new()));
    let counter = Arc::clone(&events);
    let recorded = Arc::clone(&names);
    std::thread::spawn(move || {
        let _ = rdev::grab(move |event: rdev::Event| {
            counter.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut list) = recorded.lock() {
                if list.len() < 30 {
                    list.push(format!("{:?}", event.event_type));
                }
            }
            Some(event)
        });
    });

    // 4. 注入无害按键，让钩子有确定的输入可对照。
    std::thread::spawn(|| {
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(400));
            let _ = simulate(&EventType::KeyPress(Key::ScrollLock));
            let _ = simulate(&EventType::KeyRelease(Key::ScrollLock));
        }
    });

    // 5. 持续采集 5 秒，统计帧率与吞吐。
    let start = Instant::now();
    let mut frames = 0u64;
    let mut bytes = 0u64;
    while start.elapsed() < Duration::from_secs(5) {
        match capture::grab(&mut cam) {
            Ok(frame) => {
                frames += 1;
                bytes += frame.data.len() as u64;
            }
            Err(error) => {
                println!("grab failed: {error}");
                break;
            }
        }
    }
    let elapsed = start.elapsed();

    // 6. 最后一帧做亮度统计：方差接近 0 说明可能是纯色/黑屏。
    if let Ok(frame) = capture::grab(&mut cam) {
        let mut sum = 0u64;
        let mut sum_sq = 0u64;
        let mut n = 0u64;
        for chunk in frame.data.chunks_exact(4) {
            for y in [chunk[0], chunk[2]] {
                let v = u64::from(y);
                sum += v;
                sum_sq += v * v;
                n += 1;
            }
        }
        let mean = sum as f64 / n as f64;
        let variance = sum_sq as f64 / n as f64 - mean * mean;
        println!("frame luma: mean={mean:.1} variance={variance:.1}");
    }
    cam.stop_stream().ok();

    println!(
        "capture: {frames} frames in {elapsed:?} = {:.1} fps, {:.1} MB/s",
        frames as f64 / elapsed.as_secs_f64(),
        bytes as f64 / 1048576.0 / elapsed.as_secs_f64()
    );
    println!("hook events: {}", events.load(Ordering::Relaxed));
    if let Ok(list) = names.lock() {
        for item in list.iter() {
            println!("  {item}");
        }
    }
    println!("exiting to release hook");
    std::process::exit(0);
}
