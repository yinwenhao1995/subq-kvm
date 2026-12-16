//! Tauri 命令层：把采集、CH9329、文件服务器与 AI 模块暴露给前端。

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::ipc::Response;
use tauri::State;

use crate::ai::client::{AiClient, AiConfig, ChatMessage};
use crate::capture;
use crate::ch9329::protocol;
use crate::ch9329::Ch9329;
use crate::input::keymap::KeyboardState;
use crate::net::file_server::{FileServer, FileServerHandle as ServerHandle};

/// 应用共享状态。
pub struct AppState {
    capture: Mutex<CaptureWorker>,
    ch9329: Arc<Mutex<Option<Ch9329>>>,
    keyboard: Arc<Mutex<KeyboardState>>,
    file_server: Mutex<Option<ServerHandle>>,
    ai: Mutex<Option<AiConfig>>,
    audit: Arc<crate::audit::AuditLog>,
    /// 远程输入模式：钩子吞掉事件并转发给被控机。
    remote: Arc<AtomicBool>,
    hook_started: Mutex<bool>,
    pxe: Mutex<Option<crate::net::pxe::PxeServer>>,
    /// 最近一次使用的 WinRM 目标（只在内存里，不落盘）。
    target: Mutex<Option<TargetCreds>>,
}

/// WinRM 目标凭据（内存中）。
#[derive(Clone)]
struct TargetCreds {
    host: String,
    user: String,
    password: String,
}

impl AppState {
    /// 创建状态并启动采集工作线程（Camera 不是 Send，只能留在自己的线程里）。
    pub fn new() -> Self {
        let ch9329 = Arc::new(Mutex::new(None));
        let keyboard = Arc::new(Mutex::new(KeyboardState::default()));
        spawn_key_watchdog(Arc::clone(&ch9329), Arc::clone(&keyboard));
        Self {
            capture: Mutex::new(CaptureWorker::spawn()),
            ch9329,
            keyboard,
            file_server: Mutex::new(None),
            ai: Mutex::new(None),
            audit: Arc::new(crate::audit::AuditLog::new(200)),
            remote: Arc::new(AtomicBool::new(false)),
            hook_started: Mutex::new(false),
            pxe: Mutex::new(None),
            target: Mutex::new(None),
        }
    }

    /// 松开所有键鼠（退出、断开、看门狗触发时调用）。
    pub fn release_all(&self) {
        if let Ok(mut slot) = self.ch9329.lock() {
            if let Some(device) = slot.as_mut() {
                device.release_all().ok();
            }
        }
        if let Ok(mut kb) = self.keyboard.lock() {
            kb.release_all();
        }
    }

    /// 记录一条审计事件（同时追加到 %APPDATA%\usb-kvm\audit.log）。
    fn audit(&self, kind: &str, message: impl Into<String>) {
        let entry = self.audit.record(kind, message);
        if let Some(path) = crate::settings::Settings::path()
            .map(|path| path.with_file_name("audit.log"))
        {
            if let Err(error) = crate::audit::append_to(&path, &entry) {
                log::warn!("audit append failed: {error}");
            }
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

/// 按键看门狗：按键按住超过 15 秒就自动释放，防止修饰键卡死。
fn spawn_key_watchdog(ch9329: Arc<Mutex<Option<Ch9329>>>, keyboard: Arc<Mutex<KeyboardState>>) {
    std::thread::Builder::new()
        .name("kvm-key-watchdog".into())
        .spawn(move || {
            let mut timer = crate::input::watchdog::HoldTimer::new(15_000);
            let start = std::time::Instant::now();
            loop {
                std::thread::sleep(std::time::Duration::from_millis(1000));
                let now = start.elapsed().as_millis() as u64;
                let held = keyboard
                    .lock()
                    .map(|kb| kb.report() != (0, [0; 6]))
                    .unwrap_or(false);
                if timer.update(held, now) {
                    if let Ok(mut slot) = ch9329.lock() {
                        if let Some(device) = slot.as_mut() {
                            device.release_all().ok();
                        }
                    }
                    if let Ok(mut kb) = keyboard.lock() {
                        kb.release_all();
                    }
                    log::warn!("按键按住超过 15 秒，已自动释放");
                }
            }
        })
        .ok();
}

/// 采集请求：所有对采集卡的操作都在工作线程里执行。
enum CaptureRequest {
    Open {
        index: u32,
        width: u32,
        height: u32,
        reply: std::sync::mpsc::Sender<Result<CaptureInfo, String>>,
    },
    Frame {
        reply: std::sync::mpsc::Sender<Result<capture::Frame, String>>,
    },
    Stop,
}

/// 采集工作线程句柄。
struct CaptureWorker {
    requests: std::sync::mpsc::Sender<CaptureRequest>,
}

impl CaptureWorker {
    fn spawn() -> Self {
        let (requests, receiver) = std::sync::mpsc::channel::<CaptureRequest>();
        std::thread::Builder::new()
            .name("kvm-capture".into())
            .spawn(move || {
                let mut session: Option<CaptureSession> = None;
                while let Ok(request) = receiver.recv() {
                    match request {
                        CaptureRequest::Open {
                            index,
                            width,
                            height,
                            reply,
                        } => {
                            if let Some(current) = session.as_ref() {
                                let _ = reply.send(Ok(CaptureInfo {
                                    width: current.width,
                                    height: current.height,
                                    format: current.format.clone(),
                                }));
                                continue;
                            }
                            let opened = capture::open(
                                nokhwa::utils::CameraIndex::Index(index),
                                width,
                                height,
                            )
                            .and_then(|mut camera| {
                                let first = capture::grab(&mut camera)?;
                                Ok((camera, first))
                            });
                            match opened {
                                Ok((camera, first)) => {
                                    let info = CaptureInfo {
                                        width: first.width,
                                        height: first.height,
                                        format: format!("{:?}", first.format),
                                    };
                                    session = Some(CaptureSession {
                                        camera,
                                        index,
                                        width: info.width,
                                        height: info.height,
                                        format: info.format.clone(),
                                    });
                                    let _ = reply.send(Ok(info));
                                }
                                Err(error) => {
                                    let _ = reply.send(Err(error.to_string()));
                                }
                            }
                        }
                        CaptureRequest::Frame { reply } => {
                            // 先取出会话，避免重连时与借用冲突。
                            let result = match session.take() {
                                Some(mut current) => match capture::grab(&mut current.camera) {
                                    Ok(frame) => {
                                        session = Some(current);
                                        Ok(frame)
                                    }
                                    Err(error) => {
                                        // 采集卡断流（拔插、睡眠恢复）：丢掉旧会话并重开一次。
                                        current.camera.stop_stream().ok();
                                        let reopened = capture::open(
                                            nokhwa::utils::CameraIndex::Index(current.index),
                                            current.width,
                                            current.height,
                                        )
                                        .and_then(|mut camera| {
                                            let frame = capture::grab(&mut camera)?;
                                            Ok((camera, frame))
                                        });
                                        match reopened {
                                            Ok((camera, frame)) => {
                                                session = Some(CaptureSession {
                                                    camera,
                                                    index: current.index,
                                                    width: frame.width,
                                                    height: frame.height,
                                                    format: format!("{:?}", frame.format),
                                                });
                                                Ok(frame)
                                            }
                                            Err(retry) => {
                                                Err(format!("{error}；重连失败: {retry}"))
                                            }
                                        }
                                    }
                                },
                                None => Err("采集尚未开始".to_string()),
                            };
                            let _ = reply.send(result);
                        }
                        CaptureRequest::Stop => {
                            if let Some(mut current) = session.take() {
                                current.camera.stop_stream().ok();
                            }
                        }
                    }
                }
            })
            .expect("spawn capture worker");
        Self { requests }
    }

    fn open(&self, index: u32, width: u32, height: u32) -> Result<CaptureInfo, String> {
        let (reply, answer) = std::sync::mpsc::channel();
        self.requests
            .send(CaptureRequest::Open {
                index,
                width,
                height,
                reply,
            })
            .map_err(|_| "采集线程已退出")?;
        answer.recv().map_err(|_| "采集线程无响应")?
    }

    fn frame(&self) -> Result<capture::Frame, String> {
        let (reply, answer) = std::sync::mpsc::channel();
        self.requests
            .send(CaptureRequest::Frame { reply })
            .map_err(|_| "采集线程已退出")?;
        answer.recv().map_err(|_| "采集线程无响应")?
    }

    fn stop(&self) {
        let _ = self.requests.send(CaptureRequest::Stop);
    }
}

struct CaptureSession {
    camera: nokhwa::Camera,
    /// 设备序号，断流重连时用。
    index: u32,
    width: u32,
    height: u32,
    format: String,
}

/// 采集设备条目。
#[derive(Serialize)]
pub struct CameraEntry {
    pub index: u32,
    pub name: String,
}

/// 当前采集会话信息。
#[derive(Serialize)]
pub struct CaptureInfo {
    pub width: u32,
    pub height: u32,
    pub format: String,
}

/// 列出采集设备。
#[tauri::command]
pub fn capture_devices() -> Result<Vec<CameraEntry>, String> {
    capture::init();
    let cameras = capture::list_cameras().map_err(|error| error.to_string())?;
    Ok(cameras
        .into_iter()
        .filter_map(|(index, name)| match index {
            nokhwa::utils::CameraIndex::Index(i) => Some(CameraEntry { index: i, name }),
            nokhwa::utils::CameraIndex::String(_) => None,
        })
        .collect())
}

/// 打开采集设备并开始串流。
#[tauri::command]
pub fn capture_start(
    state: State<'_, AppState>,
    index: u32,
    width: u32,
    height: u32,
) -> Result<CaptureInfo, String> {
    state
        .capture
        .lock()
        .map_err(|_| "采集状态锁失败")?
        .open(index, width, height)
}

/// 取一帧原生画面（不转 RGB），格式见 capture_start 的返回值。
#[tauri::command]
pub fn capture_frame(state: State<'_, AppState>) -> Result<Response, String> {
    let frame = state
        .capture
        .lock()
        .map_err(|_| "采集状态锁失败")?
        .frame()?;
    Ok(Response::new(frame.data))
}

/// 停止采集。
#[tauri::command]
pub fn capture_stop(state: State<'_, AppState>) -> Result<(), String> {
    state
        .capture
        .lock()
        .map_err(|_| "采集状态锁失败")?
        .stop();
    Ok(())
}

/// 当前画面统计（判断黑屏/无信号）。
#[derive(Serialize)]
pub struct FrameStats {
    pub mean: f64,
    pub variance: f64,
    pub screen: capture::ScreenKind,
}

/// 取一帧并计算亮度统计。
#[tauri::command]
pub fn capture_stats(state: State<'_, AppState>) -> Result<FrameStats, String> {
    let frame = state
        .capture
        .lock()
        .map_err(|_| "采集状态锁失败")?
        .frame()?;
    let (mean, variance) = capture::luma_stats(&frame);
    let screen = capture::classify_screen(frame.width, frame.height, variance);
    Ok(FrameStats {
        mean,
        variance,
        screen,
    })
}

/// 保存当前画面为 PNG，返回文件路径。
#[tauri::command]
pub fn capture_snapshot(state: State<'_, AppState>) -> Result<String, String> {
    let frame = state
        .capture
        .lock()
        .map_err(|_| "采集状态锁失败")?
        .frame()?;
    let dir = crate::settings::data_dir()
        .ok_or("没有数据目录")?
        .join("snapshots");
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("snapshot-{stamp}.png"));
    capture::save_png(&path, &frame).map_err(|error| error.to_string())?;
    Ok(path.display().to_string())
}

/// 列出串口。
#[tauri::command]
pub fn ch9329_ports() -> Result<Vec<String>, String> {
    Ch9329::available_ports()
        .map(|ports| ports.into_iter().map(|port| port.port_name).collect())
        .map_err(|error| error.to_string())
}

/// 打开 CH9329 串口，返回芯片信息。
#[tauri::command]
pub fn ch9329_connect(state: State<'_, AppState>, port: String, baud: u32) -> Result<String, String> {
    let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
    let mut device = Ch9329::open(&port, baud).map_err(|error| error.to_string())?;
    let info = device.query_info().map_err(|error| error.to_string())?;
    *slot = Some(device);
    state.audit("input", format!("连接 CH9329 {port}"));
    Ok(hex(&info))
}

/// 关闭串口。
#[tauri::command]
pub fn ch9329_disconnect(state: State<'_, AppState>) -> Result<(), String> {
    state.release_all();
    let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
    *slot = None;
    drop(slot);
    state.audit("input", "断开 CH9329");
    Ok(())
}

/// 发送一个按键事件（vk 为 Windows 虚拟键码）。
#[tauri::command]
pub fn ch9329_key(state: State<'_, AppState>, vk: u16, pressed: bool) -> Result<(), String> {
    let mut device_slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
    let device = device_slot.as_mut().ok_or("CH9329 未连接")?;
    let mut keyboard = state.keyboard.lock().map_err(|_| "键盘状态锁失败")?;
    if pressed {
        keyboard.press(vk);
    } else {
        keyboard.release(vk);
    }
    let (modifiers, keys) = keyboard.report();
    device
        .send(&protocol::keyboard(modifiers, keys))
        .map_err(|error| error.to_string())
}

/// 发送绝对鼠标位置（画布坐标由前端换算到被控端分辨率）。
#[tauri::command]
pub fn ch9329_mouse(
    state: State<'_, AppState>,
    x: u16,
    y: u16,
    buttons: u8,
    screen_w: u32,
    screen_h: u32,
) -> Result<(), String> {
    let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
    let device = slot.as_mut().ok_or("CH9329 未连接")?;
    device
        .send(&protocol::mouse_abs(buttons, x, y, screen_w, screen_h))
        .map_err(|error| error.to_string())
}

/// 发送滚轮事件（delta 正数向上）。
#[tauri::command]
pub fn ch9329_wheel(state: State<'_, AppState>, buttons: u8, delta: i8) -> Result<(), String> {
    let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
    let device = slot.as_mut().ok_or("CH9329 未连接")?;
    device
        .send(&protocol::mouse_rel(buttons, 0, 0, delta))
        .map_err(|error| error.to_string())
}

/// 发送相对鼠标移动。
#[tauri::command]
pub fn ch9329_mouse_rel(
    state: State<'_, AppState>,
    buttons: u8,
    dx: i8,
    dy: i8,
) -> Result<(), String> {
    let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
    let device = slot.as_mut().ok_or("CH9329 未连接")?;
    device
        .send(&protocol::mouse_rel(buttons, dx, dy, 0))
        .map_err(|error| error.to_string())
}

/// 通过 CH9329 输入一段文本（US 布局；中文等无法映射的字符跳过），返回发送的字符数。
#[tauri::command]
pub fn ch9329_type_text(state: State<'_, AppState>, text: String) -> Result<usize, String> {
    let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
    let device = slot.as_mut().ok_or("CH9329 未连接")?;
    let count = send_text(device, &text)?;
    state.audit("input", format!("输入文本 {count} 字符"));
    Ok(count)
}

/// 通过 CH9329 打开运行框并执行命令（Win+R → 命令 → 回车）。
#[tauri::command]
pub fn ch9329_run_dialog(state: State<'_, AppState>, command: String) -> Result<usize, String> {
    if command.chars().count() > 500 {
        return Err("命令太长（最多 500 字符）".into());
    }
    let reports = crate::input::macro_cmd::run_dialog_reports(&command);
    let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
    let device = slot.as_mut().ok_or("CH9329 未连接")?;
    for (modifiers, key) in &reports {
        let mut keys = [0u8; 6];
        keys[0] = *key;
        device
            .send(&protocol::keyboard(*modifiers, keys))
            .map_err(|error| error.to_string())?;
        std::thread::sleep(std::time::Duration::from_millis(30));
        device
            .send(&protocol::keyboard(0, [0; 6]))
            .map_err(|error| error.to_string())?;
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    state.audit(
        "input",
        format!("运行框执行命令（{} 字符）", command.chars().count()),
    );
    Ok(reports.len())
}

/// 通过设备发送一段文本（US 布局），返回发送的字符数。
fn send_text(device: &mut Ch9329, text: &str) -> Result<usize, String> {
    let reports = crate::input::keymap::text_to_reports(text);
    for (modifiers, key) in &reports {
        let mut keys = [0u8; 6];
        keys[0] = *key;
        device
            .send(&protocol::keyboard(*modifiers, keys))
            .map_err(|error| error.to_string())?;
        std::thread::sleep(std::time::Duration::from_millis(20));
        device
            .send(&protocol::keyboard(0, [0; 6]))
            .map_err(|error| error.to_string())?;
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(reports.len())
}

/// 抓当前画面并做本地 OCR，返回可读文本和 PNG（AI 的“眼睛”）。
async fn look_at_screen(state: &AppState) -> Result<(String, Vec<u8>), String> {
    let frame = state
        .capture
        .lock()
        .map_err(|_| "采集状态锁失败")?
        .frame()?;
    let (mean, variance) = capture::luma_stats(&frame);
    let kind = capture::classify_screen(frame.width, frame.height, variance);
    let rgb = frame.to_rgb().map_err(|error| error.to_string())?;
    let image: image::RgbImage =
        image::ImageBuffer::from_raw(frame.width, frame.height, rgb).ok_or("帧缓冲不合法")?;
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    let text = crate::ai::ocr::LocalOcr::default_local()
        .recognize_png(&png, crate::ai::ocr::OcrTask::Text)
        .await?;
    let text: String = text.chars().take(4000).collect();
    Ok((
        format!("画面状态: {kind:?}，亮度 {mean:.0}/方差 {variance:.0}\nOCR 文本:\n{text}"),
        png,
    ))
}

/// 把 AI 看到的画面存进 %APPDATA%\usb-kvm\ai-log，便于事后核对。
fn save_ai_frame(png: &[u8]) {
    let Some(dir) = crate::settings::data_dir().map(|dir| dir.join("ai-log")) else {
        return;
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let _ = std::fs::write(dir.join(format!("frame-{stamp}.png")), png);
}

/// 执行 AI 闭环里的一个工具调用；操作类工具执行后自动复核画面。
async fn execute_agent_tool(
    state: &AppState,
    call: &crate::ai::agent::ToolCall,
    allow_actions: bool,
) -> Result<String, String> {
    if call.name == "screenshot" {
        return look_at_screen(state).await.map(|(text, _)| text);
    }
    let result = execute_agent_action(state, call, allow_actions).await?;
    let evidence = match look_at_screen(state).await {
        Ok((text, png)) => {
            save_ai_frame(&png);
            text
        }
        Err(error) => format!("复核失败: {error}"),
    };
    Ok(format!("{result}\n\n操作后画面：\n{evidence}"))
}

/// 执行 AI 闭环里的一个工具调用。
async fn execute_agent_action(
    state: &AppState,
    call: &crate::ai::agent::ToolCall,
    allow_actions: bool,
) -> Result<String, String> {
    match call.name.as_str() {
        "screenshot" => {
            let frame = state
                .capture
                .lock()
                .map_err(|_| "采集状态锁失败")?
                .frame()?;
            let (mean, variance) = capture::luma_stats(&frame);
            let kind = capture::classify_screen(frame.width, frame.height, variance);
            let rgb = frame.to_rgb().map_err(|error| error.to_string())?;
            let image: image::RgbImage = image::ImageBuffer::from_raw(frame.width, frame.height, rgb)
                .ok_or("帧缓冲不合法")?;
            let mut png = Vec::new();
            image
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .map_err(|error| error.to_string())?;
            let text = crate::ai::ocr::LocalOcr::default_local()
                .recognize_png(&png, crate::ai::ocr::OcrTask::Text)
                .await?;
            let text: String = text.chars().take(4000).collect();
            Ok(format!(
                "画面状态: {kind:?}，亮度 {mean:.0}/方差 {variance:.0}\nOCR 文本:\n{text}"
            ))
        }
        "click" => {
            if !allow_actions {
                return Err("用户未允许自动操作".into());
            }
            let x = call.arguments["x"].as_u64().ok_or("缺少 x")? as u16;
            let y = call.arguments["y"].as_u64().ok_or("缺少 y")? as u16;
            let frame = state
                .capture
                .lock()
                .map_err(|_| "采集状态锁失败")?
                .frame()?;
            let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
            let device = slot.as_mut().ok_or("CH9329 未连接")?;
            device
                .send(&protocol::mouse_abs(0x01, x, y, frame.width, frame.height))
                .map_err(|error| error.to_string())?;
            std::thread::sleep(std::time::Duration::from_millis(40));
            device
                .send(&protocol::mouse_abs(0x00, x, y, frame.width, frame.height))
                .map_err(|error| error.to_string())?;
            state.audit("ai", format!("点击 ({x}, {y})"));
            Ok(format!("已点击 ({x}, {y})"))
        }
        "type_text" => {
            if !allow_actions {
                return Err("用户未允许自动操作".into());
            }
            let text = call.arguments["text"].as_str().ok_or("缺少 text")?;
            let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
            let device = slot.as_mut().ok_or("CH9329 未连接")?;
            let count = send_text(device, text)?;
            state.audit("ai", format!("输入文本 {count} 字符"));
            Ok(format!("已输入 {count} 个字符"))
        }
        "press_key" => {
            if !allow_actions {
                return Err("用户未允许自动操作".into());
            }
            let vk = call.arguments["vk"].as_u64().ok_or("缺少 vk")? as u16;
            let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
            let device = slot.as_mut().ok_or("CH9329 未连接")?;
            let mut keyboard = state.keyboard.lock().map_err(|_| "键盘状态锁失败")?;
            keyboard.press(vk);
            let (mods, keys) = keyboard.report();
            device
                .send(&protocol::keyboard(mods, keys))
                .map_err(|error| error.to_string())?;
            std::thread::sleep(std::time::Duration::from_millis(40));
            keyboard.release(vk);
            let (mods, keys) = keyboard.report();
            device
                .send(&protocol::keyboard(mods, keys))
                .map_err(|error| error.to_string())?;
            state.audit("ai", format!("按键 VK {vk:#04X}"));
            Ok(format!("已按键 VK {vk:#04X}"))
        }
        "run_ps" => {
            if !allow_actions {
                return Err("用户未允许自动操作".into());
            }
            let command = call.arguments["command"].as_str().ok_or("缺少 command")?.to_string();
            let creds = state
                .target
                .lock()
                .map_err(|_| "目标凭据锁失败")?
                .clone()
                .ok_or("还没有配置 WinRM 目标（先在“远程”页执行一次）")?;
            let length = command.chars().count();
            let output = tauri::async_runtime::spawn_blocking(move || {
                crate::net::winrm::run(&creds.host, &creds.user, &creds.password, &command)
            })
            .await
            .map_err(|error| error.to_string())??;
            state.audit("remote", format!("AI 执行 PowerShell（{length} 字符）"));
            Ok(output.chars().take(4000).collect())
        }
        other => Err(format!("未知工具: {other}")),
    }
}

/// 让 AI 在闭环里看画面、操作被控机并复核。
#[tauri::command]
pub async fn ai_task(
    state: State<'_, AppState>,
    prompt: String,
    allow_actions: bool,
    max_rounds: Option<usize>,
) -> Result<String, String> {
    let config = state
        .ai
        .lock()
        .map_err(|_| "AI 状态锁失败")?
        .clone()
        .ok_or("AI 尚未配置")?;
    let client = AiClient::new(config).map_err(|error| error.to_string())?;
    let rounds = max_rounds.unwrap_or(8).clamp(1, 20);
    state.audit("ai", format!("AI 闭环任务（允许操作={allow_actions}）"));
    let tools = crate::ai::agent::tool_specs();
    let mut messages = vec![
        serde_json::json!({"role": "system", "content": crate::ai::agent::system_prompt()}),
        serde_json::json!({"role": "user", "content": prompt}),
    ];
    for _ in 0..rounds {
        let body = serde_json::json!({
            "model": client.config().model,
            "messages": messages,
            "tools": tools,
            "stream": false,
        });
        let response = client.chat_raw(&body).await.map_err(|error| error.to_string())?;
        let calls = crate::ai::agent::parse_tool_calls(&response);
        if calls.is_empty() {
            return Ok(response["choices"][0]["message"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_string());
        }
        messages.push(response["choices"][0]["message"].clone());
        for call in &calls {
            let result = execute_agent_tool(&state, call, allow_actions)
                .await
                .unwrap_or_else(|error| format!("错误: {error}"));
            messages.push(serde_json::json!({
                "role": "tool",
                "tool_call_id": call.id,
                "content": result,
            }));
        }
    }
    Err("工具调用轮次用尽".into())
}

/// 连续发送同一个键（BIOS 阶段连按 Del/F2 用），最多 20 次。
#[tauri::command]
pub fn ch9329_key_repeat(
    state: State<'_, AppState>,
    vk: u16,
    times: u8,
    interval_ms: u64,
) -> Result<u8, String> {
    let times = times.clamp(1, 20);
    let interval = interval_ms.clamp(50, 1000);
    let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
    let device = slot.as_mut().ok_or("CH9329 未连接")?;
    let mut keyboard = state.keyboard.lock().map_err(|_| "键盘状态锁失败")?;
    for _ in 0..times {
        keyboard.press(vk);
        let (modifiers, keys) = keyboard.report();
        device
            .send(&protocol::keyboard(modifiers, keys))
            .map_err(|error| error.to_string())?;
        keyboard.release(vk);
        let (modifiers, keys) = keyboard.report();
        device
            .send(&protocol::keyboard(modifiers, keys))
            .map_err(|error| error.to_string())?;
        std::thread::sleep(std::time::Duration::from_millis(interval));
    }
    Ok(times)
}

/// 松开所有键鼠。
#[tauri::command]
pub fn ch9329_release_all(state: State<'_, AppState>) -> Result<(), String> {
    let mut device_slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
    if let Some(device) = device_slot.as_mut() {
        device.release_all().map_err(|error| error.to_string())?;
    }
    let mut keyboard = state.keyboard.lock().map_err(|_| "键盘状态锁失败")?;
    keyboard.release_all();
    Ok(())
}

/// 启动文件服务器，返回访问地址。
#[tauri::command]
pub async fn file_server_start(
    state: State<'_, AppState>,
    root: String,
    bind: String,
) -> Result<String, String> {
    let addr: SocketAddr = bind.parse().map_err(|error| format!("地址不合法: {error}"))?;
    let token = format!("{:032x}", rand::random::<u128>());
    let mut server = FileServer::new(&root, Some(token.clone())).map_err(|error| error.to_string())?;
    if let Some(secret) = crate::settings::load_secret(crate::settings::SECRET_TOTP)? {
        if let Some(bytes) = crate::net::totp::base32_decode(&secret) {
            server = server.with_totp(bytes);
        }
    }
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|error| format!("监听 {addr} 失败: {error}"))?;
    let local = listener.local_addr().map_err(|error| error.to_string())?;
    let (shutdown, mut stop) = tokio::sync::oneshot::channel::<()>();
    tauri::async_runtime::spawn(async move {
        tokio::select! {
            result = server.serve(listener) => {
                if let Err(error) = result {
                    log::error!("file server stopped with error: {error}");
                }
            }
            _ = &mut stop => log::info!("file server stopped"),
        }
    });
    let mut slot = state.file_server.lock().map_err(|_| "文件服务器状态锁失败")?;
    if let Some(old) = slot.replace(ServerHandle { addr: local, shutdown }) {
        let _ = old.shutdown.send(());
    }
    state.audit("files", format!("启动文件服务 {local}"));
    Ok(format!("http://{local}/?token={token}"))
}

/// 停止文件服务器。
#[tauri::command]
pub fn file_server_stop(state: State<'_, AppState>) -> Result<(), String> {
    let mut slot = state.file_server.lock().map_err(|_| "文件服务器状态锁失败")?;
    if let Some(handle) = slot.take() {
        let _ = handle.shutdown.send(());
        state.audit("files", format!("停止文件服务 {}", handle.addr));
    }
    Ok(())
}

/// 配置 AI 客户端：新 Key 写入 Windows 凭据管理器；留空则复用已保存的 Key。
#[tauri::command]
pub fn ai_configure(
    state: State<'_, AppState>,
    base_url: String,
    api_key: Option<String>,
    model: String,
    session: String,
    usage_api_key: Option<String>,
) -> Result<(), String> {
    let api_key = match api_key.filter(|key| !key.trim().is_empty()) {
        Some(key) => {
            crate::settings::store_secret(crate::settings::SECRET_AI_KEY, &key)?;
            key
        }
        None => crate::settings::load_secret(crate::settings::SECRET_AI_KEY)?
            .ok_or("还没有可用的 API Key，请先填写")?,
    };
    state.audit("ai", format!("保存 AI 配置 base={base_url} model={model}"));
    let mut config = AiConfig::opencode_go(api_key, model, session).with_base_url(base_url);
    if let Some(key) = usage_api_key.filter(|key| !key.trim().is_empty()) {
        crate::settings::store_secret(crate::settings::SECRET_USAGE_KEY, &key)?;
        config = config.with_usage_api_key(key);
    } else if let Some(key) = crate::settings::load_secret(crate::settings::SECRET_USAGE_KEY)? {
        config = config.with_usage_api_key(key);
    }
    let mut slot = state.ai.lock().map_err(|_| "AI 状态锁失败")?;
    *slot = Some(config);
    Ok(())
}

/// 读取非敏感设置。
#[tauri::command]
pub fn settings_load() -> crate::settings::Settings {
    crate::settings::Settings::load()
}

/// 保存非敏感设置。
#[tauri::command]
pub fn settings_save(settings: crate::settings::Settings) -> Result<(), String> {
    settings.save().map_err(|error| error.to_string())
}

/// 凭据是否已保存（不返回内容）。
#[tauri::command]
pub fn secret_status(name: String) -> Result<bool, String> {
    crate::settings::load_secret(&name).map(|secret| secret.is_some())
}

/// 删除已保存的凭据。
#[tauri::command]
pub fn secret_delete(name: String) -> Result<(), String> {
    crate::settings::delete_secret(&name)
}

/// 列出模型。
#[tauri::command]
pub async fn ai_models(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let config = state
        .ai
        .lock()
        .map_err(|_| "AI 状态锁失败")?
        .clone()
        .ok_or("AI 尚未配置")?;
    let client = AiClient::new(config).map_err(|error| error.to_string())?;
    let models = client.list_models().await.map_err(|error| error.to_string())?;
    Ok(models.into_iter().map(|model| model.id).collect())
}

/// 查询 OpenCode Go 订阅额度（原始 JSON，字段随服务端而定）。
#[tauri::command]
pub async fn ai_usage(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let config = state
        .ai
        .lock()
        .map_err(|_| "AI 状态锁失败")?
        .clone()
        .ok_or("AI 尚未配置")?;
    let client = AiClient::new(config).map_err(|error| error.to_string())?;
    client.usage().await.map_err(|error| error.to_string())
}

/// 一轮对话。
#[tauri::command]
pub async fn ai_chat(state: State<'_, AppState>, messages: Vec<ChatMessage>) -> Result<String, String> {
    let config = state
        .ai
        .lock()
        .map_err(|_| "AI 状态锁失败")?
        .clone()
        .ok_or("AI 尚未配置")?;
    let client = AiClient::new(config).map_err(|error| error.to_string())?;
    state.audit("ai", format!("AI 对话：{} 条消息", messages.len()));
    let reply = client.chat(&messages).await.map_err(|error| error.to_string())?;
    Ok(reply.content)
}

/// 安装全局输入钩子（只需一次，钩子无法卸载，随进程退出释放）。
#[tauri::command]
pub fn hook_start(state: State<'_, AppState>) -> Result<(), String> {
    let mut started = state.hook_started.lock().map_err(|_| "钩子状态锁失败")?;
    if *started {
        return Ok(());
    }
    let remote = Arc::clone(&state.remote);
    let ch9329 = Arc::clone(&state.ch9329);
    let keyboard = Arc::clone(&state.keyboard);
    let audit = Arc::clone(&state.audit);

    let hotkey = std::cell::RefCell::new(crate::input::hook::HotkeyState::default());
    let last_pos = std::cell::RefCell::new((0.0_f64, 0.0_f64));
    let buttons = std::cell::RefCell::new(0_u8);

    crate::input::hook::spawn_grab(move |event| {
        let converted = crate::input::hook::convert_event(event);

        // 热键 Ctrl+Alt+F12 切换远程/本地（任何模式下都生效）。
        if let Some(crate::input::hook::HookEvent::Key { vk, pressed }) = converted {
            if hotkey.borrow_mut().on_key(vk, pressed) {
                let now_remote = !remote.load(Ordering::Relaxed);
                remote.store(now_remote, Ordering::Relaxed);
                audit.record(
                    "input",
                    if now_remote { "切换为远程输入" } else { "切换为本地输入" },
                );
                if !now_remote {
                    if let Ok(mut slot) = ch9329.lock() {
                        if let Some(device) = slot.as_mut() {
                            device.release_all().ok();
                        }
                    }
                    if let Ok(mut kb) = keyboard.lock() {
                        kb.release_all();
                    }
                }
            }
        }

        // 记录鼠标位置（无论是否远程，避免进入远程模式时跳变）。
        if let Some(crate::input::hook::HookEvent::MouseMove { x, y }) = converted {
            *last_pos.borrow_mut() = (x, y);
        }

        if !remote.load(Ordering::Relaxed) {
            return false; // 本地模式：放行
        }

        // 远程模式：设备不可用时放行，避免吞掉输入。
        let Some(hook_event) = converted else {
            return false;
        };
        let mut slot = match ch9329.lock() {
            Ok(slot) => slot,
            Err(_) => return false,
        };
        let Some(device) = slot.as_mut() else {
            return false;
        };
        match hook_event {
            crate::input::hook::HookEvent::Key { vk, pressed } => {
                if let Ok(mut kb) = keyboard.lock() {
                    if pressed {
                        kb.press(vk);
                    } else {
                        kb.release(vk);
                    }
                    let (modifiers, keys) = kb.report();
                    let _ = device.send(&protocol::keyboard(modifiers, keys));
                }
            }
            crate::input::hook::HookEvent::Button { mask, pressed } => {
                let mut current = buttons.borrow_mut();
                if pressed {
                    *current |= mask;
                } else {
                    *current &= !mask;
                }
                let _ = device.send(&protocol::mouse_rel(*current, 0, 0, 0));
            }
            crate::input::hook::HookEvent::MouseMove { x, y } => {
                let (last_x, last_y) = *last_pos.borrow();
                let clamp = |value: f64| value.round().clamp(-127.0, 127.0) as i8;
                let dx = clamp(x - last_x);
                let dy = clamp(y - last_y);
                if dx != 0 || dy != 0 {
                    let _ = device.send(&protocol::mouse_rel(*buttons.borrow(), dx, dy, 0));
                }
            }
            crate::input::hook::HookEvent::Wheel { delta_y, .. } => {
                let wheel = if delta_y > 0 { 1 } else { -1 };
                let _ = device.send(&protocol::mouse_rel(*buttons.borrow(), 0, 0, wheel));
            }
        }
        true // 吞掉并已转发
    })
    .map_err(|error| error.to_string())?;

    *started = true;
    Ok(())
}

/// 设置远程输入模式（true = 钩子转发给被控机）。
#[tauri::command]
pub fn set_remote_mode(state: State<'_, AppState>, enabled: bool) {
    state.remote.store(enabled, Ordering::Relaxed);
}

/// 当前远程输入模式。
#[tauri::command]
pub fn remote_mode(state: State<'_, AppState>) -> bool {
    state.remote.load(Ordering::Relaxed)
}

/// 抓一帧画面，让 AI 看懂它（需要支持视觉的模型）。
#[tauri::command]
pub async fn ai_describe_frame(
    state: State<'_, AppState>,
    prompt: String,
) -> Result<String, String> {
    let frame = state
        .capture
        .lock()
        .map_err(|_| "采集状态锁失败")?
        .frame()?;
    let rgb = frame.to_rgb().map_err(|error| error.to_string())?;
    let image: image::RgbImage =
        image::ImageBuffer::from_raw(frame.width, frame.height, rgb).ok_or("帧缓冲不合法")?;
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    let config = state
        .ai
        .lock()
        .map_err(|_| "AI 状态锁失败")?
        .clone()
        .ok_or("AI 尚未配置")?;
    let client = AiClient::new(config).map_err(|error| error.to_string())?;
    let reply = client
        .chat_with_image(&prompt, &png, "image/png")
        .await
        .map_err(|error| error.to_string())?;
    state.audit("ai", "AI 查看画面");
    Ok(reply.content)
}

/// 对当前画面做本地 OCR，返回识别文本。
#[tauri::command]
pub async fn capture_ocr(state: State<'_, AppState>, task: String) -> Result<String, String> {
    let task = crate::ai::ocr::OcrTask::parse(&task).unwrap_or(crate::ai::ocr::OcrTask::Doc);
    let frame = state
        .capture
        .lock()
        .map_err(|_| "采集状态锁失败")?
        .frame()?;
    let rgb = frame.to_rgb().map_err(|error| error.to_string())?;
    let image: image::RgbImage =
        image::ImageBuffer::from_raw(frame.width, frame.height, rgb).ok_or("帧缓冲不合法")?;
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    let text = crate::ai::ocr::LocalOcr::default_local()
        .recognize_png(&png, task)
        .await?;
    state.audit("ai", format!("本地 OCR {task:?} {}", text.chars().count()));
    Ok(text)
}

/// 探测目标主机可用服务。
#[tauri::command]
pub async fn probe_target(host: String) -> crate::net::probe::TargetProbe {
    tauri::async_runtime::spawn_blocking(move || {
        crate::net::probe::probe(&host, std::time::Duration::from_millis(400))
    })
    .await
    .unwrap_or_default()
}

/// 用系统 mstsc 打开 RDP 连接。
#[tauri::command]
pub fn launch_rdp(state: State<'_, AppState>, host: String) -> Result<(), String> {
    let host = host.trim().to_string();
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err("主机地址不合法".into());
    }
    std::process::Command::new("mstsc")
        .arg(format!("/v:{host}"))
        .spawn()
        .map_err(|error| error.to_string())?;
    state.audit("remote", format!("启动 RDP {host}"));
    Ok(())
}

/// 通过 WinRM 在被控机上执行 PowerShell，返回输出。
#[tauri::command]
pub async fn winrm_run(
    state: State<'_, AppState>,
    host: String,
    user: String,
    password: String,
    command: String,
) -> Result<String, String> {
    let command_len = command.chars().count();
    let host_label = host.clone();
    // 记住目标，供 AI 的 run_ps 工具复用（密码只在内存中）。
    if let Ok(mut slot) = state.target.lock() {
        *slot = Some(TargetCreds {
            host: host.clone(),
            user: user.clone(),
            password: password.clone(),
        });
    }
    let output = tauri::async_runtime::spawn_blocking(move || {
        crate::net::winrm::run(&host, &user, &password, &command)
    })
    .await
    .map_err(|error| error.to_string())??;
    state.audit(
        "remote",
        format!("WinRM 执行命令 {host_label}（{command_len} 字符）"),
    );
    Ok(output)
}

/// 启动 PXE 网络启动服务（DHCP + TFTP）。
#[tauri::command]
pub fn pxe_start(
    state: State<'_, AppState>,
    server_ip: String,
    pool_start: String,
    pool_end: String,
    boot_file: String,
    tftp_root: String,
) -> Result<(), String> {
    let config = crate::net::pxe::PxeConfig {
        server_ip: server_ip.parse().map_err(|_| "服务器地址不合法")?,
        pool_start: pool_start.parse().map_err(|_| "地址池起始不合法")?,
        pool_end: pool_end.parse().map_err(|_| "地址池结束不合法")?,
        boot_file,
        lease_secs: 3600,
    };
    let server = crate::net::pxe::PxeServer::start(config, tftp_root.into())?;
    let mut slot = state.pxe.lock().map_err(|_| "PXE 状态锁失败")?;
    if let Some(mut old) = slot.replace(server) {
        old.stop();
    }
    state.audit("power", "启动 PXE 网络启动服务");
    Ok(())
}

/// 停止 PXE 服务。
#[tauri::command]
pub fn pxe_stop(state: State<'_, AppState>) -> Result<(), String> {
    let mut slot = state.pxe.lock().map_err(|_| "PXE 状态锁失败")?;
    if let Some(mut server) = slot.take() {
        server.stop();
        state.audit("power", "停止 PXE 网络启动服务");
    }
    Ok(())
}

/// 把文本写进共享目录（供被控机读取），返回路径。
#[tauri::command]
pub fn share_write_text(
    state: State<'_, AppState>,
    name: String,
    text: String,
) -> Result<String, String> {
    let settings = crate::settings::Settings::load();
    let path = crate::net::file_server::write_share_text(
        std::path::Path::new(&settings.share_root),
        &name,
        &text,
    )
    .map_err(|error| error.to_string())?;
    state.audit("files", format!("写入共享文本 {name}"));
    Ok(path.display().to_string())
}

/// 设置（空字符串则清除）文件服务器的 TOTP 二次验证密钥（base32）。
#[tauri::command]
pub fn totp_configure(secret_base32: String) -> Result<(), String> {
    let cleaned: String = secret_base32
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    if cleaned.is_empty() {
        return crate::settings::delete_secret(crate::settings::SECRET_TOTP);
    }
    let secret = crate::net::totp::base32_decode(&cleaned).ok_or("密钥不是合法的 base32")?;
    if secret.is_empty() {
        return Err("密钥为空".into());
    }
    crate::settings::store_secret(crate::settings::SECRET_TOTP, &cleaned)
}

/// 最近的审计记录（按时间顺序）。
#[tauri::command]
pub fn audit_recent(state: State<'_, AppState>, limit: usize) -> Vec<crate::audit::AuditEntry> {
    state.audit.recent(limit.clamp(1, 500))
}

/// 进入 BIOS 的按键计划（前端据此通过 CH9329 逐次发送）。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiosPlan {
    pub keys: Vec<u16>,
    pub interval_ms: u64,
    pub duration_ms: u64,
}

/// 生成进入 BIOS 的按键计划；seconds 可选，默认 8 秒。
#[tauri::command]
pub fn bios_entry_plan(seconds: Option<u64>) -> BiosPlan {
    let mut plan = crate::net::power::BiosEntryPlan::default();
    if let Some(seconds) = seconds {
        plan.duration = std::time::Duration::from_secs(seconds.clamp(1, 30));
    }
    BiosPlan {
        keys: plan.keys.clone(),
        interval_ms: plan.interval.as_millis() as u64,
        duration_ms: plan.duration.as_millis() as u64,
    }
}

/// 发送 Wake-on-LAN 魔术包（网络开机）。
#[tauri::command]
pub fn wake_on_lan(
    state: State<'_, AppState>,
    mac: String,
    broadcast: String,
    port: u16,
) -> Result<(), String> {
    let mac = crate::net::power::parse_mac(&mac).ok_or("MAC 地址不合法")?;
    let target: std::net::Ipv4Addr = broadcast.parse().map_err(|_| "广播地址不合法")?;
    crate::net::power::send_magic_packet(mac, target, port)
        .map(|_| ())
        .map_err(|error| error.to_string())?;
    state.audit("power", format!("Wake-on-LAN {mac:02X?} → {target}:{port}"));
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(" ")
}