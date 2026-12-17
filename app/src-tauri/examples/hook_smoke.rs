//! 钩子冒烟测试：先抓一帧采集卡画面，再安装全局钩子（全部放行，绝不吞输入），
//! 注入无害按键验证钩子能收到，8 秒后退出进程释放钩子。
//!
//! 手动运行的诊断示例，不是自动化测试：每一步失败只打印原因并继续，
//! 钩子回调永远返回 Some(event)（绝不吞输入），最终靠 process::exit
//! 结束，因为 rdev 的钩子无法正常卸载。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use app_lib::capture;
use app_lib::input::hook;
use rdev::{simulate, EventType, Key};

fn main() {
    // 1. 采集卡在场时先抓一帧，确认视频链路可用。
    capture::init();
    match capture::list_cameras() {
        Ok(cams) => {
            let found = cams.into_iter().find(|(_, name)| name.contains("USB3 Video"));
            match found {
                Some((index, name)) => match capture::open(index, 1920, 1080) {
                    Ok(mut cam) => {
                        match capture::grab(&mut cam) {
                            Ok(frame) => println!(
                                "capture ok: {name} {}x{} format={:?} {} bytes",
                                frame.width,
                                frame.height,
                                frame.format,
                                frame.data.len()
                            ),
                            Err(error) => println!("capture grab failed: {error}"),
                        }
                        cam.stop_stream().ok();
                    }
                    Err(error) => println!("capture open failed: {error}"),
                },
                None => println!("capture card not found"),
            }
        }
        Err(error) => println!("camera list failed: {error}"),
    }

    // 2. 钩子：记录事件但全部放行。
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let record = Arc::clone(&seen);
    let hook_event = hook::HookEvent::MouseMove { x: 0.0, y: 0.0 };
    println!("hook event sample: {hook_event:?}");

    // 3. 6 秒后打印结果，8 秒后强制退出（钩子随进程释放）。
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(6));
        let list = seen.lock().map(|l| l.clone()).unwrap_or_default();
        println!("captured {} events:", list.len());
        for item in list.iter().take(20) {
            println!("  {item}");
        }
        std::thread::sleep(Duration::from_secs(2));
        println!("releasing hook by exiting");
        std::process::exit(0);
    });

    // 4. 注入无害按键：ScrollLock 按下/松开。
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(800));
        for event_type in [EventType::KeyPress(Key::ScrollLock), EventType::KeyRelease(Key::ScrollLock)] {
            match simulate(&event_type) {
                Ok(()) => println!("simulated {event_type:?}"),
                Err(error) => println!("simulate failed: {error:?}"),
            }
        }
    });

    println!("installing global hook (forwarding all input)...");
    let result = rdev::grab(move |event: rdev::Event| {
        let text = format!("{:?}", event.event_type);
        if let Ok(mut list) = record.lock() {
            if list.len() < 50 {
                list.push(text);
            }
        }
        Some(event) // 永远放行，绝不吞输入
    });
    println!("grab returned: {result:?}");
}
