//! Tauri 命令层：把采集、CH9329、文件服务器与 AI 模块暴露给前端。
//!
//! 每个 #[tauri::command] 都是前端 invoke 的入口：参数来自前端，返回
//! Result<T, String>（错误转成中文文本）。共享状态放在 AppState，用
//! Mutex/Arc 跨命令与后台线程共享；阻塞操作（串口、采集、PowerShell）
//! 要么交给专用线程，要么用 spawn_blocking，避免卡住异步运行时。
//! 有副作用的操作会写入 audit 审计日志（不记录密钥与密码）。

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
    /// 采集工作线程的请求通道；Camera 本身留在工作线程里。
    capture: Mutex<CaptureWorker>,
    /// 已连接的 CH9329 串口；None 表示未连接。
    ch9329: Arc<Mutex<Option<Ch9329>>>,
    /// 当前按住的键鼠状态，与串口发送保持一致。
    keyboard: Arc<Mutex<KeyboardState>>,
    /// 运行中的文件服务器；None 表示未启动。
    file_server: Mutex<Option<ServerHandle>>,
    /// 当前 AI 配置；含 Key，只在内存里。
    ai: Mutex<Option<AiConfig>>,
    /// 内存审计日志（同时会追加到文件）。
    audit: Arc<crate::audit::AuditLog>,
    /// 远程输入模式：钩子吞掉事件并转发给被控机。
    remote: Arc<AtomicBool>,
    /// 全局钩子是否已安装（钩子无法卸载，只能装一次）。
    hook_started: Mutex<bool>,
    /// 运行中的 PXE 服务；None 表示未启动。
    pxe: Mutex<Option<crate::net::pxe::PxeServer>>,
    /// 最近一次使用的 WinRM 目标（只在内存里，不落盘）。
    target: Mutex<Option<TargetCreds>>,
}

/// WinRM 目标凭据（内存中）。
#[derive(Clone)]
struct TargetCreds {
    /// 被控机地址（IP 或主机名）。
    host: String,
    /// WinRM 用户名。
    user: String,
    /// WinRM 密码；只在内存中，绝不写盘或进日志。
    password: String,
}

impl AppState {
    /// 创建状态并启动采集工作线程（Camera 不是 Send，只能留在自己的线程里）。
    ///
    /// 返回：空状态；串口未连接、文件服务与 PXE 未启动、AI 未配置。
    /// 副作用：启动 kvm-capture 采集线程和 kvm-key-watchdog 按键看门狗线程，
    /// 两者都常驻到进程退出。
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
    ///
    /// 同时向 CH9329 发送全松开报告并清空本地键盘状态。
    /// 串口未连接或锁失败时静默跳过，不返回错误。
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
    ///
    /// 参数：kind 类别；message 说明（绝不能包含密钥或密码）。
    /// 说明：内存记录总是成功；写文件失败只记一条 warn 日志，不影响主流程。
    /// 文件路径与 settings.json 同目录，绿色版下随数据目录变化。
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

// 让 tauri::Builder::manage(AppState::default()) 可用，等价于 AppState::new()。
impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

/// 按键看门狗：按键按住超过 15 秒就自动释放，防止修饰键卡死。
///
/// 每秒检查一次本地键盘状态；超时后向设备发送全松开并清空状态，同时记 warn。
/// 线程常驻，锁中毒或串口未连接时按“未按住/跳过”处理。线程创建失败被
/// .ok() 静默忽略（此时没有看门狗保护）。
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
    /// 打开设备并开始串流；已在采集时直接返回当前会话信息。
    Open {
        /// 设备序号。
        index: u32,
        /// 期望宽度。
        width: u32,
        /// 期望高度。
        height: u32,
        /// 回传打开结果（含实际格式）。
        reply: std::sync::mpsc::Sender<Result<CaptureInfo, String>>,
    },
    /// 取一帧；断流时会自动重连一次。
    Frame {
        /// 回传原始帧或错误文本。
        reply: std::sync::mpsc::Sender<Result<capture::Frame, String>>,
    },
    /// 停止串流并释放会话。
    Stop,
}

/// 采集工作线程句柄。
struct CaptureWorker {
    /// 发往采集线程的请求队列；接收端由工作线程独占。
    requests: std::sync::mpsc::Sender<CaptureRequest>,
}

impl CaptureWorker {
    /// 启动采集线程。
    ///
    /// 返回：可发送请求的句柄。
    /// 说明：线程内顺序处理请求，保证 Camera 只被一个线程使用；Open 时先抓一帧
    /// 确认可用；Frame 出错会丢掉旧会话并重开一次，重开也失败时把两次错误
    /// 一起返回。线程创建失败会 panic（expect），属于启动期硬错误。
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

    /// 请求打开设备并等待结果。
    ///
    /// 返回：实际分辨率与格式；线程退出或无响应时返回中文错误。
    /// 说明：阻塞等待采集线程处理完成（打开设备可能耗时数百毫秒）。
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

    /// 请求一帧并等待结果（阻塞）。
    ///
    /// 返回：原始帧；未开始采集、线程退出或重连失败时返回错误文本。
    fn frame(&self) -> Result<capture::Frame, String> {
        let (reply, answer) = std::sync::mpsc::channel();
        self.requests
            .send(CaptureRequest::Frame { reply })
            .map_err(|_| "采集线程已退出")?;
        answer.recv().map_err(|_| "采集线程无响应")?
    }

    /// 请求停止串流；不等待完成，错误（线程已退出）被忽略。
    fn stop(&self) {
        let _ = self.requests.send(CaptureRequest::Stop);
    }
}

/// 采集线程内部的当前会话。
struct CaptureSession {
    /// 已打开并串流的设备；不实现 Send，因此只存在于工作线程。
    camera: nokhwa::Camera,
    /// 设备序号，断流重连时用。
    index: u32,
    /// 当前分辨率宽度（断流重连时复用）。
    width: u32,
    /// 当前分辨率高度。
    height: u32,
    /// 格式名称（Debug 文本，重连时复用）。
    format: String,
}

/// 采集设备条目。
#[derive(Serialize)]
pub struct CameraEntry {
    /// 设备序号，传给 capture_start。
    pub index: u32,
    /// 设备显示名（如 "USB3 Video"）。
    pub name: String,
}

/// 当前采集会话信息。
#[derive(Serialize)]
pub struct CaptureInfo {
    /// 实际协商到的宽度。
    pub width: u32,
    /// 实际协商到的高度。
    pub height: u32,
    /// 实际像素格式名（如 "YUYV"）。
    pub format: String,
}

/// 列出采集设备。
///
/// 返回：可用设备的序号与名称。
/// 错误：初始化或枚举失败时返回错误文本；字符串型设备索引（非 Windows
/// 常见）被过滤掉，只保留数字索引。
/// 副作用：会初始化采集后端并可能弹出系统摄像头权限提示。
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
///
/// 参数：index 设备序号；width/height 期望分辨率（实际值可能不同）。
/// 返回：实际分辨率与格式。
/// 错误：设备不存在、被占用或状态锁失败时返回错误文本。
/// 说明：已经打开时直接返回现有会话信息，不会重复打开。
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
///
/// 返回：二进制帧数据（Tauri Response），格式由 CaptureInfo.format 决定。
/// 错误：未开始采集、设备断开且重连失败时返回错误文本。
/// 说明：阻塞在工作线程上抓帧，前端拿到的是原始字节，需自行按格式解码。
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
///
/// 返回：请求已入队即 Ok。
/// 说明：不等待线程真正停止；下次 capture_start 会重新打开设备。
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
    /// 平均亮度（0..=255）。
    pub mean: f64,
    /// 亮度方差；接近 0 说明画面纯色。
    pub variance: f64,
    /// 据此粗判的画面状态（黑屏/引导/桌面）。
    pub screen: capture::ScreenKind,
}

/// 取一帧并计算亮度统计。
///
/// 返回：亮度均值、方差与画面状态。
/// 错误：取帧失败时返回错误文本。
/// 说明：为了统计会丢弃这一帧，不返回画面本身。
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
///
/// 返回：写入的 PNG 绝对路径（数据目录/snapshots/snapshot-<毫秒>.png）。
/// 错误：取帧、建目录或写文件失败时返回错误文本；没有数据目录也会失败。
/// 副作用：写盘；文件名按毫秒时间戳，极短时间内重复调用可能覆盖同一文件。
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
///
/// 返回：系统当前枚举到的串口名（如 "COM16"）。
/// 错误：串口枚举失败时返回错误文本；不区分 CH340 与其它设备，
/// 前端需让用户自己选择。
#[tauri::command]
pub fn ch9329_ports() -> Result<Vec<String>, String> {
    Ch9329::available_ports()
        .map(|ports| ports.into_iter().map(|port| port.port_name).collect())
        .map_err(|error| error.to_string())
}

/// 打开 CH9329 串口，返回芯片信息。
///
/// 参数：port 串口名；baud 波特率（常用 9600）。
/// 返回：芯片信息帧的十六进制文本（空格分隔）。
/// 错误：端口打不开、读取失败或状态锁失败时返回错误文本；失败时不会
/// 覆盖已有的连接。
/// 副作用：独占串口、写入审计日志。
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
///
/// 返回：Ok(())；状态锁失败时返回错误。
/// 副作用：先释放所有按键，再丢弃设备句柄（串口随之关闭），并写审计日志。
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
///
/// 参数：vk 虚拟键码；pressed true 按下、false 松开。
/// 返回：发送成功为 Ok(())。
/// 错误：CH9329 未连接、锁失败或串口写入失败时返回错误文本。
/// 说明：先更新本地 KeyboardState，再把完整 6KRO 报告发给设备，
/// 因此同时按住的键会被正确合并。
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
///
/// 参数：x/y 目标像素坐标；buttons 按键位掩码；screen_w/screen_h 被控端分辨率。
/// 错误：未连接、锁失败或写入失败时返回错误文本。
/// 说明：分辨率不能为 0；坐标会被映射到 0..=4095。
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
///
/// 参数：buttons 当前按键掩码；delta 滚轮增量。
/// 错误：未连接或写入失败时返回错误文本。以相对鼠标命令发送。
#[tauri::command]
pub fn ch9329_wheel(state: State<'_, AppState>, buttons: u8, delta: i8) -> Result<(), String> {
    let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
    let device = slot.as_mut().ok_or("CH9329 未连接")?;
    device
        .send(&protocol::mouse_rel(buttons, 0, 0, delta))
        .map_err(|error| error.to_string())
}

/// 发送相对鼠标移动。
///
/// 参数：buttons 按键掩码；dx/dy 相对位移（i8，超出范围需调用方拆分）。
/// 错误：未连接或写入失败时返回错误文本。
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
///
/// 返回：实际发送的按键报告数（可能小于字符数）。
/// 错误：未连接或串口写入失败时返回错误文本；中途失败时已发送的字符不会撤回。
/// 说明：每字符按下、等待 20ms、松开、再等 20ms，会阻塞调用线程。
/// 副作用：写审计日志。
#[tauri::command]
pub fn ch9329_type_text(state: State<'_, AppState>, text: String) -> Result<usize, String> {
    let mut slot = state.ch9329.lock().map_err(|_| "串口状态锁失败")?;
    let device = slot.as_mut().ok_or("CH9329 未连接")?;
    let count = send_text(device, &text)?;
    state.audit("input", format!("输入文本 {count} 字符"));
    Ok(count)
}

/// 通过 CH9329 打开运行框并执行命令（Win+R → 命令 → 回车）。
///
/// 返回：发送的报告数。
/// 错误：命令超过 500 字符、未连接或写入失败时返回错误文本。
/// 说明：逐条按下/松开发送，每条之间各停 30ms；不会等待命令执行结果。
/// 安全提示：这是在远程电脑上真实执行命令，调用前应由用户确认。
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
///
/// 参数：device 已连接的 CH9329；text 任意文本。
/// 返回：实际发送的报告数；不可映射字符被跳过。
/// 错误：串口写入失败时返回错误文本，已发送部分不撤回。
/// 说明：每字符按下/松开各停 20ms，是阻塞调用。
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
///
/// 返回：(给模型看的文字摘要, PNG 字节)；文字含画面状态、亮度与最多 4000 字 OCR。
/// 错误：取帧、颜色转换、PNG 编码或 OCR 服务失败时返回错误文本。
/// 说明：OCR 走本机 127.0.0.1:18701，不联网；PNG 同时供视觉模型使用。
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
///
/// 说明：尽力而为——没有数据目录、建目录失败或写文件失败都静默返回，
/// 不影响 AI 任务。文件名按毫秒时间戳，同一毫秒可能覆盖。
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
///
/// 返回：工具结果文本；操作类工具会附带“操作后画面”（截图、OCR 摘要）。
/// 错误：操作本身失败时返回错误；复核失败不算任务失败，只在结果里标注。
/// 说明：screenshot 只读画面、不落盘；其它工具执行后会把复核用的 PNG 存进
/// ai-log，便于追溯 AI 当时看到的内容。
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
///
/// 参数：call 模型给出的工具名与参数；allow_actions 用户是否允许自动操作。
/// 返回：描述执行结果的文本，回填给模型作为 tool 消息。
/// 错误：未知工具、缺少参数、未允许操作、设备未连接或执行失败时返回错误文本。
/// 操作类工具（click/type_text/press_key/run_ps）在 allow_actions 为 false 时
/// 一律拒绝；run_ps 复用最近一次 WinRM 目标凭据（仅内存）。
/// 副作用：真实操作被控机、写审计日志；run_ps 在阻塞线程池中执行。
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
///
/// 参数：prompt 任务描述；allow_actions 是否允许自动操作；max_rounds 轮数上限。
/// 返回：模型最后的文本答复（可能为空）。
/// 错误：AI 未配置、请求失败或轮次用尽时返回错误文本。
/// 说明：轮数默认 8，被限制在 1..=20；每轮把工具结果回填进对话，直到模型
/// 不再调用工具。与 ai::agent::run_tool_loop 逻辑相同，只是因为要访问
/// AppState 而在这里另写一份。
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
///
/// 参数：vk 虚拟键码；times 次数；interval_ms 间隔。
/// 返回：实际发送次数。
/// 错误：未连接、锁失败或写入失败时返回错误文本。
/// 说明：times 被限制 1..=20，间隔被限制 50..=1000ms；每次按下再松开，
/// 整个过程阻塞（最坏约 20 秒），期间无法响应其它前端命令。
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
///
/// 返回：Ok(())；锁失败或串口写入失败时返回错误。
/// 说明：设备未连接时只清空本地状态，不报错。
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
///
/// 参数：root 共享目录；bind 监听地址（可为 127.0.0.1:0 让系统选端口）。
/// 返回：带一次性访问令牌的完整 URL（http://地址/?token=...）。
/// 错误：地址非法、目录打不开、端口被占用时返回错误文本。
/// 说明：每次启动生成新的 128 位随机令牌；已保存 TOTP 密钥时自动启用二次
/// 验证；已有服务会先被要求停止。共享目录会被读写，等于向被控机开放该目录。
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
///
/// 返回：Ok(())；状态锁失败时返回错误。
/// 说明：通过 oneshot 通知后台任务退出；未启动时什么也不做。停止不等待
/// 正在处理的请求结束（由运行时中止）。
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
///
/// 参数：base_url 接口基址；api_key 新推理 Key（None/空白则读已保存的）；
/// model 模型名；session 会话标识；usage_api_key 可选的额度只读 Key。
/// 错误：没有可用 Key、凭据管理器读写失败或状态锁失败时返回错误文本。
/// 副作用：凭据写入系统凭据管理器，配置进入内存；修改基址会清空额度地址
/// （非 OpenCode Go 官方地址时）。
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
///
/// 返回：settings.json 的内容；文件不存在或损坏时返回默认值。
/// 读取失败不会报错，因此前端无法区分“默认值”与“读取失败”。
#[tauri::command]
pub fn settings_load() -> crate::settings::Settings {
    crate::settings::Settings::load()
}

/// 保存非敏感设置。
///
/// 参数：完整的 Settings（缺失字段由前端补默认值）。
/// 错误：数据目录不可用或写文件失败时返回错误文本。
/// 说明：整体覆盖 settings.json；密钥不在其中，不能借此保存 Key。
#[tauri::command]
pub fn settings_save(settings: crate::settings::Settings) -> Result<(), String> {
    settings.save().map_err(|error| error.to_string())
}

/// 凭据是否已保存（不返回内容）。
///
/// 返回：存在为 true，不存在为 false。
/// 错误：凭据管理器不可用时返回错误文本。
/// 注意：name 来自前端，能查询该服务名下任意凭据是否存在，但拿不到内容。
#[tauri::command]
pub fn secret_status(name: String) -> Result<bool, String> {
    crate::settings::load_secret(&name).map(|secret| secret.is_some())
}

/// 删除已保存的凭据。
///
/// 错误：凭据管理器删除失败时返回错误文本；条目本来就不存在视为成功。
/// 注意：name 来自前端，可删除该服务名下任意凭据（含 TOTP 密钥）。
#[tauri::command]
pub fn secret_delete(name: String) -> Result<(), String> {
    crate::settings::delete_secret(&name)
}

/// 列出模型。
///
/// 返回：服务端 /models 返回的模型 id 列表。
/// 错误：AI 未配置、网络失败或响应格式不符时返回错误文本。
/// 说明：需要先在设置里配置基址与 Key。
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
///
/// 错误：AI 未配置、接口不支持额度查询（自建基址）或请求失败时返回错误文本。
/// 说明：配置了只读额度 Key 时用它，否则用推理 Key。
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
///
/// 参数：messages 完整对话历史（前端负责带 system 消息）。
/// 返回：模型回复的文本内容。
/// 错误：AI 未配置、请求失败或响应为空时返回错误文本。
/// 说明：无状态，不记得上一轮；上下文完全由前端每次传回。
/// 副作用：写审计日志（只记消息条数，不记内容）。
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
///
/// 返回：钩子线程启动成功为 Ok(())；重复调用直接返回 Ok。
/// 错误：线程创建失败或状态锁失败时返回错误文本。
/// 回调行为：Ctrl+Alt+F12 在任何模式下都切换“本地/远程”，切回本地时释放
/// 全部按键；本地模式放行事件（返回 false）；远程模式把键鼠事件转发给
/// CH9329 并吞掉事件，设备不可用时放行以免输入丢失。
/// 注意：闭包内用 RefCell 保存热键/鼠标状态，依赖钩子回调在单线程内串行执行；
/// 鼠标位移被限制在 i8 范围，大跨度移动会分多次事件完成。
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
///
/// 说明：只写一个原子标志，立即生效；不检查 CH9329 是否已连接，
/// 也不发送任何按键报告。
#[tauri::command]
pub fn set_remote_mode(state: State<'_, AppState>, enabled: bool) {
    state.remote.store(enabled, Ordering::Relaxed);
}

/// 当前远程输入模式。
///
/// 返回：true 表示钩子正在把输入转发给被控机。与 set_remote_mode 使用
/// 同一原子标志，读取不会阻塞。
#[tauri::command]
pub fn remote_mode(state: State<'_, AppState>) -> bool {
    state.remote.load(Ordering::Relaxed)
}

/// 抓一帧画面，让 AI 看懂它（需要支持视觉的模型）。
///
/// 参数：prompt 对画面的问题或指令。
/// 返回：模型对该画面的文字回答。
/// 错误：取帧、编码 PNG、AI 未配置或请求失败时返回错误文本。
/// 说明：图片以 PNG data URL 内联发送；模型不支持视觉时由服务端报错。
/// 副作用：写审计日志。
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
///
/// 参数：task 任务名（doc/text/table/formula/kie），未知值按 doc 处理。
/// 返回：OCR 文本（Markdown/OTSL/LaTeX 取决于任务）。
/// 错误：取帧、编码或 OCR 服务不可用时返回错误文本。
/// 说明：纯本地，不上传；不做长度截断。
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
///
/// 参数：host 目标地址。
/// 返回：各服务端口是否可达；探测任务 panic 时返回默认值（全部 false）。
/// 说明：在阻塞线程池执行，每个端口 400ms 超时；不区分 DNS 失败与端口关闭。
#[tauri::command]
pub async fn probe_target(host: String) -> crate::net::probe::TargetProbe {
    tauri::async_runtime::spawn_blocking(move || {
        crate::net::probe::probe(&host, std::time::Duration::from_millis(400))
    })
    .await
    .unwrap_or_default()
}

/// 用系统 mstsc 打开 RDP 连接。
///
/// 参数：host 被控机地址（会先去掉首尾空白）。
/// 返回：进程成功启动即 Ok(())。
/// 错误：地址为空或含空白字符、mstsc 启动失败时返回错误文本。
/// 说明：不等待远程桌面进程结束；凭据由 Windows 弹窗询问。
/// 副作用：启动外部程序、写审计日志。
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
///
/// 参数：host 被控机；user/password 凭据；command 要执行的片段。
/// 返回：远程命令的 stdout。
/// 错误：WinRM 连接失败或远程命令非零退出时返回 stderr/ stdout 文本。
/// 副作用：把目标凭据保存在内存中，供 AI 的 run_ps 工具复用（不落盘）；
/// 执行在阻塞线程池中进行，输出不截断；写审计日志（不含密码）。
/// 安全提示：command 会以管理员身份在被控机执行，调用方必须来自可信输入。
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
///
/// 参数：server_ip 控制端地址；pool_start/pool_end 地址池；boot_file 引导
/// 文件名；tftp_root 引导文件目录。
/// 返回：启动成功为 Ok(())。
/// 错误：地址不合法、端口被占用（67/69）或无权限时返回错误文本。
/// 副作用：占用特权端口并常驻线程；已有服务会先停止。租约固定 3600 秒。
/// 安全提示：DHCP 服务会影响同一链路内所有请求网络启动的机器。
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
///
/// 返回：Ok(())；状态锁失败时返回错误。
/// 说明：未启动时什么也不做；停止会 join 后台线程（最多约 500ms）。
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
///
/// 参数：name 文件名；text 文本内容。
/// 返回：写入的文件路径（share_root 下）。
/// 错误：文件名非法或写文件失败时返回错误文本；没有配置 share_root 时
/// 由 write_share_text 尝试创建并可能失败。
/// 说明：同名文件会被覆盖；用于把剪贴板式文本交给被控机。
/// 副作用：写盘、写审计日志。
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
///
/// 参数：secret_base32 共享密钥；空格与连字符会被忽略。
/// 返回：保存成功或已清除为 Ok(())。
/// 错误：不是合法 base32 或解码后为空时返回错误文本。
/// 说明：保存的是清理后的 base32 文本，解码只在启动文件服务器时进行；
/// 已运行的服务器不会立即生效，需重启文件服务。空串表示删除密钥。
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
///
/// 参数：limit 期望条数，被限制在 1..=500。
/// 返回：旧到新的记录副本；内存日志本身最多 200 条，因此更大值没有效果。
#[tauri::command]
pub fn audit_recent(state: State<'_, AppState>, limit: usize) -> Vec<crate::audit::AuditEntry> {
    state.audit.recent(limit.clamp(1, 500))
}

/// 进入 BIOS 的按键计划（前端据此通过 CH9329 逐次发送）。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiosPlan {
    /// 轮换发送的虚拟键码。
    pub keys: Vec<u16>,
    /// 两次按键的间隔（毫秒）。
    pub interval_ms: u64,
    /// 从开机算起的总时长（毫秒）。
    pub duration_ms: u64,
}

/// 生成进入 BIOS 的按键计划；seconds 可选，默认 8 秒。
///
/// 参数：seconds 期望持续时间，被限制在 1..=30 秒。
/// 返回：前端可直接逐次发送的键码、间隔与时长（camelCase 字段）。
/// 说明：不发送任何按键，只做计划；实际发送由前端调用 CH9329 命令完成。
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
///
/// 参数：mac 目标网卡地址；broadcast 广播/目标地址；port 通常 9 或 7。
/// 返回：发送成功为 Ok(())。
/// 错误：MAC 或地址不合法、UDP 发送失败时返回错误文本。
/// 副作用：发出一个 UDP 包并写审计日志；不等待被控机响应。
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

/// 把字节序列格式化成大写、空格分隔的十六进制文本（展示芯片回包用）。
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(" ")
}