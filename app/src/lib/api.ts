// 文件：app/src/lib/api.ts
// 职责：前端与 Tauri 后端之间的唯一调用层。把每个 #[tauri::command]
// 包装成带类型的函数，参数名与 Rust 端命令参数一一对应（JS 侧用 camelCase，
// Tauri 自动映射到 Rust 的 snake_case）。
// 说明：所有函数都返回 Promise；失败时 reject 的是后端返回的中文错误文本，
// 调用方需要自行 catch 并展示。这里不做重试、缓存或参数校验。

import { invoke } from "@tauri-apps/api/core";

/** 一个采集设备条目，index 传给 captureStart。 */
export interface CameraEntry {
  index: number;
  name: string;
}

/** 采集会话实际协商到的分辨率与像素格式。 */
export interface CaptureInfo {
  width: number;
  height: number;
  format: string;
}

/** 一轮对话中的一条消息，role 如 system/user/assistant。 */
export interface ChatMessage {
  role: string;
  content: string;
}

/** 进入 BIOS 的按键计划（字段为 camelCase，与 Rust BiosPlan 对应）。 */
export interface BiosPlan {
  keys: number[];
  intervalMs: number;
  durationMs: number;
}

/** 列出采集设备；可能触发系统摄像头权限提示。 */
export const captureDevices = () => invoke<CameraEntry[]>("capture_devices");
/**
 * 打开采集设备并开始串流。
 * @param index 设备序号
 * @param width 期望宽度（实际可能不同）
 * @param height 期望高度
 * @returns 实际分辨率与格式
 */
export const captureStart = (index: number, width = 1920, height = 1080) =>
  invoke<CaptureInfo>("capture_start", { index, width, height });
/** 停止采集（不等待线程真正停止）。 */
export const captureStop = () => invoke<void>("capture_stop");
/** 取一帧原始画面字节；格式见 captureStart 返回的 format。 */
export const captureFrame = () => invoke<ArrayBuffer>("capture_frame");

/** 列出本机串口名。 */
export const ch9329Ports = () => invoke<string[]>("ch9329_ports");
/**
 * 打开 CH9329 串口。
 * @param port 串口名
 * @param baud 波特率，默认 9600
 * @returns 芯片信息的十六进制文本
 */
export const ch9329Connect = (port: string, baud = 9600) =>
  invoke<string>("ch9329_connect", { port, baud });
/** 断开 CH9329（先释放所有按键）。 */
export const ch9329Disconnect = () => invoke<void>("ch9329_disconnect");
/**
 * 发送一个按键事件。
 * @param vk Windows 虚拟键码
 * @param pressed true 按下，false 松开
 */
export const ch9329Key = (vk: number, pressed: boolean) =>
  invoke<void>("ch9329_key", { vk, pressed });
/**
 * 发送绝对鼠标位置。
 * @param x 目标画面像素 x
 * @param y 目标画面像素 y
 * @param buttons 按键位掩码
 * @param screenW 被控端宽度
 * @param screenH 被控端高度
 */
export const ch9329Mouse = (
  x: number,
  y: number,
  buttons: number,
  screenW: number,
  screenH: number,
) => invoke<void>("ch9329_mouse", { x, y, buttons, screenW, screenH });
/** 松开所有键鼠并清空本地按键状态。 */
export const ch9329ReleaseAll = () => invoke<void>("ch9329_release_all");

/**
 * 启动文件服务器。
 * @param root 共享目录
 * @param bind 监听地址
 * @returns 带访问令牌的 URL
 */
export const fileServerStart = (root: string, bind: string) =>
  invoke<string>("file_server_start", { root, bind });
/** 停止文件服务器。 */
export const fileServerStop = () => invoke<void>("file_server_stop");

/**
 * 配置 AI 客户端；Key 留空时复用凭据管理器里已保存的。
 * @param baseUrl 接口基址
 * @param apiKey 新 Key 或 null
 * @param model 模型名
 * @param session 会话标识
 * @param usageApiKey 可选的额度只读 Key
 */
export const aiConfigure = (
  baseUrl: string,
  apiKey: string | null,
  model: string,
  session: string,
  usageApiKey?: string,
) => invoke<void>("ai_configure", { baseUrl, apiKey, model, session, usageApiKey: usageApiKey ?? null });

/** 非敏感设置（与 Rust Settings 的字段一一对应）。 */
export interface SettingsData {
  ai_base_url: string;
  ai_model: string;
  ai_session: string;
  share_root: string;
  file_server_bind: string;
  peer_mac: string;
  direct_link_interface: string;
}

/** 读取非敏感设置；文件缺失或损坏时返回默认值。 */
export const settingsLoad = () => invoke<SettingsData>("settings_load");
/** 保存非敏感设置（整体覆盖 settings.json）。 */
export const settingsSave = (settings: SettingsData) => invoke<void>("settings_save", { settings });
/** 查询凭据是否存在，不返回内容。 */
export const secretStatus = (name: string) => invoke<boolean>("secret_status", { name });
/** 删除已保存的凭据。 */
export const secretDelete = (name: string) => invoke<void>("secret_delete", { name });
/** 列出当前 AI 接口可用的模型 id。 */
export const aiModels = () => invoke<string[]>("ai_models");
/** 查询订阅额度；返回结构随服务端而定，因此类型为 unknown。 */
export const aiUsage = () => invoke<unknown>("ai_usage");
/** 发送一轮对话（无状态，历史由调用方每次完整传入），返回回复文本。 */
export const aiChat = (messages: ChatMessage[]) => invoke<string>("ai_chat", { messages });

/** 生成进入 BIOS 的按键计划，seconds 省略时后端默认 8 秒。 */
export const biosEntryPlan = (seconds?: number) =>
  invoke<BiosPlan>("bios_entry_plan", { seconds });
/** 发送 Wake-on-LAN 魔术包。mac 支持冒号/连字符/纯十六进制写法。 */
export const wakeOnLan = (mac: string, broadcast: string, port = 9) =>
  invoke<void>("wake_on_lan", { mac, broadcast, port });

/** 一条审计记录（time_ms 为 Unix 毫秒）。 */
export interface AuditEntry {
  time_ms: number;
  kind: string;
  message: string;
}

/** 读取最近的审计记录；limit 后端限制在 1..=500。 */
export const auditRecent = (limit = 50) => invoke<AuditEntry[]>("audit_recent", { limit });

/** 发送滚轮事件（delta 按后端约定，正数向上）。 */
export const ch9329Wheel = (buttons: number, delta: number) =>
  invoke<void>("ch9329_wheel", { buttons, delta });
/** 发送相对鼠标位移；dx/dy 是 i8 范围，超出需调用方拆分。 */
export const ch9329MouseRel = (buttons: number, dx: number, dy: number) =>
  invoke<void>("ch9329_mouse_rel", { buttons, dx, dy });
/** 通过 CH9329 输入文本，返回实际发送的字符数（不可映射字符被跳过）。 */
export const ch9329TypeText = (text: string) =>
  invoke<number>("ch9329_type_text", { text });

/** 画面亮度统计与粗分类结果。 */
export interface FrameStats {
  mean: number;
  variance: number;
  screen: "blank" | "boot" | "desktop";
}

/** 保存当前画面为 PNG，返回文件路径。 */
export const captureSnapshot = () => invoke<string>("capture_snapshot");
/** 取一帧并计算亮度统计（会消耗一帧）。 */
export const captureStats = () => invoke<FrameStats>("capture_stats");

/** 安装全局输入钩子（只需一次，进程退出前无法卸载）。 */
export const hookStart = () => invoke<void>("hook_start");
/** 切换远程输入模式：true 时钩子把键鼠转发给被控机。 */
export const setRemoteMode = (enabled: boolean) =>
  invoke<void>("set_remote_mode", { enabled });
/** 读取当前远程输入模式（热键也能切换它）。 */
export const remoteMode = () => invoke<boolean>("remote_mode");

/** 抓一帧画面交给视觉模型，返回模型的文字回答。 */
export const aiDescribeFrame = (prompt: string) =>
  invoke<string>("ai_describe_frame", { prompt });

/** 对当前画面做本地 OCR，task 可为 doc/text/table/formula/kie。 */
export const captureOcr = (task = "doc") => invoke<string>("capture_ocr", { task });

/** 目标主机各服务的端口可达性。 */
export interface TargetProbe {
  rdp: boolean;
  ssh: boolean;
  smb: boolean;
  file: boolean;
  winrm: boolean;
}

/** 探测目标主机的常用服务端口。 */
export const probeTarget = (host: string) =>
  invoke<TargetProbe>("probe_target", { host });
/** 用系统 mstsc 打开到 host 的 RDP 连接。 */
export const launchRdp = (host: string) => invoke<void>("launch_rdp", { host });

/** 在被控机上用 Win+R 运行框执行命令，返回发送的报告数。 */
export const ch9329RunDialog = (command: string) =>
  invoke<number>("ch9329_run_dialog", { command });

/**
 * 让 AI 在“看画面 → 操作 → 复核”的闭环里完成任务。
 * @param prompt 任务描述
 * @param allowActions 是否允许自动操作被控机
 * @param maxRounds 轮数上限（后端限制 1..=20，默认 8）
 * @returns 模型最后的文字答复
 */
export const aiTask = (prompt: string, allowActions: boolean, maxRounds?: number) =>
  invoke<string>("ai_task", { prompt, allowActions, maxRounds: maxRounds ?? null });

/** 通过 WinRM 在被控机执行 PowerShell，返回输出（并记住目标供 AI 复用）。 */
export const winrmRun = (
  host: string,
  user: string,
  password: string,
  command: string,
) => invoke<string>("winrm_run", { host, user, password, command });

/** 连续发送同一个键（BIOS 阶段连按），times 限制 1..=20。 */
export const ch9329KeyRepeat = (vk: number, times: number, intervalMs: number) =>
  invoke<number>("ch9329_key_repeat", { vk, times, intervalMs });

/** 启动 PXE 服务（DHCP 67 + TFTP 69，需要管理员权限）。 */
export const pxeStart = (
  serverIp: string,
  poolStart: string,
  poolEnd: string,
  bootFile: string,
  tftpRoot: string,
) =>
  invoke<void>("pxe_start", { serverIp, poolStart, poolEnd, bootFile, tftpRoot });
/** 停止 PXE 服务。 */
export const pxeStop = () => invoke<void>("pxe_stop");

/** 把文本写入共享目录（供被控机读取），返回文件路径。 */
export const shareWriteText = (name: string, text: string) =>
  invoke<string>("share_write_text", { name, text });

/** 设置或清除文件服务器的 TOTP 密钥（空串表示清除）。 */
export const totpConfigure = (secretBase32: string) =>
  invoke<void>("totp_configure", { secretBase32 });
