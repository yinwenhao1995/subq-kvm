import { invoke } from "@tauri-apps/api/core";

export interface CameraEntry {
  index: number;
  name: string;
}

export interface CaptureInfo {
  width: number;
  height: number;
  format: string;
}

export interface ChatMessage {
  role: string;
  content: string;
}

export interface BiosPlan {
  keys: number[];
  intervalMs: number;
  durationMs: number;
}

export const captureDevices = () => invoke<CameraEntry[]>("capture_devices");
export const captureStart = (index: number, width = 1920, height = 1080) =>
  invoke<CaptureInfo>("capture_start", { index, width, height });
export const captureStop = () => invoke<void>("capture_stop");
export const captureFrame = () => invoke<ArrayBuffer>("capture_frame");

export const ch9329Ports = () => invoke<string[]>("ch9329_ports");
export const ch9329Connect = (port: string, baud = 9600) =>
  invoke<string>("ch9329_connect", { port, baud });
export const ch9329Disconnect = () => invoke<void>("ch9329_disconnect");
export const ch9329Key = (vk: number, pressed: boolean) =>
  invoke<void>("ch9329_key", { vk, pressed });
export const ch9329Mouse = (
  x: number,
  y: number,
  buttons: number,
  screenW: number,
  screenH: number,
) => invoke<void>("ch9329_mouse", { x, y, buttons, screenW, screenH });
export const ch9329ReleaseAll = () => invoke<void>("ch9329_release_all");

export const fileServerStart = (root: string, bind: string) =>
  invoke<string>("file_server_start", { root, bind });
export const fileServerStop = () => invoke<void>("file_server_stop");

export const aiConfigure = (
  baseUrl: string,
  apiKey: string | null,
  model: string,
  session: string,
  usageApiKey?: string,
) => invoke<void>("ai_configure", { baseUrl, apiKey, model, session, usageApiKey: usageApiKey ?? null });

export interface SettingsData {
  ai_base_url: string;
  ai_model: string;
  ai_session: string;
  share_root: string;
  file_server_bind: string;
  peer_mac: string;
  direct_link_interface: string;
}

export const settingsLoad = () => invoke<SettingsData>("settings_load");
export const settingsSave = (settings: SettingsData) => invoke<void>("settings_save", { settings });
export const secretStatus = (name: string) => invoke<boolean>("secret_status", { name });
export const secretDelete = (name: string) => invoke<void>("secret_delete", { name });
export const aiModels = () => invoke<string[]>("ai_models");
export const aiUsage = () => invoke<unknown>("ai_usage");
export const aiChat = (messages: ChatMessage[]) => invoke<string>("ai_chat", { messages });

export const biosEntryPlan = (seconds?: number) =>
  invoke<BiosPlan>("bios_entry_plan", { seconds });
export const wakeOnLan = (mac: string, broadcast: string, port = 9) =>
  invoke<void>("wake_on_lan", { mac, broadcast, port });

export interface AuditEntry {
  time_ms: number;
  kind: string;
  message: string;
}

export const auditRecent = (limit = 50) => invoke<AuditEntry[]>("audit_recent", { limit });

export const ch9329Wheel = (buttons: number, delta: number) =>
  invoke<void>("ch9329_wheel", { buttons, delta });
export const ch9329MouseRel = (buttons: number, dx: number, dy: number) =>
  invoke<void>("ch9329_mouse_rel", { buttons, dx, dy });
export const ch9329TypeText = (text: string) =>
  invoke<number>("ch9329_type_text", { text });

export interface FrameStats {
  mean: number;
  variance: number;
  screen: "blank" | "boot" | "desktop";
}

export const captureSnapshot = () => invoke<string>("capture_snapshot");
export const captureStats = () => invoke<FrameStats>("capture_stats");

export const hookStart = () => invoke<void>("hook_start");
export const setRemoteMode = (enabled: boolean) =>
  invoke<void>("set_remote_mode", { enabled });
export const remoteMode = () => invoke<boolean>("remote_mode");

export const aiDescribeFrame = (prompt: string) =>
  invoke<string>("ai_describe_frame", { prompt });

export const captureOcr = (task = "doc") => invoke<string>("capture_ocr", { task });

export interface TargetProbe {
  rdp: boolean;
  ssh: boolean;
  smb: boolean;
  file: boolean;
  winrm: boolean;
}

export const probeTarget = (host: string) =>
  invoke<TargetProbe>("probe_target", { host });
export const launchRdp = (host: string) => invoke<void>("launch_rdp", { host });

export const ch9329RunDialog = (command: string) =>
  invoke<number>("ch9329_run_dialog", { command });

export const aiTask = (prompt: string, allowActions: boolean, maxRounds?: number) =>
  invoke<string>("ai_task", { prompt, allowActions, maxRounds: maxRounds ?? null });

export const winrmRun = (
  host: string,
  user: string,
  password: string,
  command: string,
) => invoke<string>("winrm_run", { host, user, password, command });

export const ch9329KeyRepeat = (vk: number, times: number, intervalMs: number) =>
  invoke<number>("ch9329_key_repeat", { vk, times, intervalMs });

export const pxeStart = (
  serverIp: string,
  poolStart: string,
  poolEnd: string,
  bootFile: string,
  tftpRoot: string,
) =>
  invoke<void>("pxe_start", { serverIp, poolStart, poolEnd, bootFile, tftpRoot });
export const pxeStop = () => invoke<void>("pxe_stop");

export const shareWriteText = (name: string, text: string) =>
  invoke<string>("share_write_text", { name, text });

export const totpConfigure = (secretBase32: string) =>
  invoke<void>("totp_configure", { secretBase32 });
