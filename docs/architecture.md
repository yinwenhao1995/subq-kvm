# 架构说明

## 总览

```
┌──────────────────────────── 控制端（Windows / Tauri 2） ─────────────────────────────┐
│  React 前端（前台控制台 + 设置）                                                       │
│      │ invoke / 原始二进制帧                                                           │
│  Tauri 命令层（commands.rs）                                                           │
│      ├─ 采集工作线程 ── nokhwa ── MS2131（Camera 不是 Send，只能留在自己的线程）        │
│      ├─ CH9329 串口（COM） ── 键鼠 HID 报告                                             │
│      ├─ 全局输入钩子线程（rdev grab）── keymap ── CH9329                               │
│      ├─ HTTP 文件服务（axum）── 共享目录                                               │
│      ├─ PXE 服务线程（DHCP 67 / TFTP 69）                                              │
│      └─ AI 客户端（reqwest）── OpenCode Go / OpenAI 兼容                                │
└───────────────────────────────────────────────────────────────────────────────────────┘
        │ HDMI 采集          │ USB HID        │ 直连网线            │ 可选 WinRM/RDP
    被控机画面 ──────────────┴────────────────┴─────────────────────┴──► 被控机
```

## 模块

| 模块 | 职责 |
|---|---|
| `capture.rs` | 枚举/打开采集卡；原生帧（YUYV/NV12 不转 RGB）；格式选择；亮度统计；YUYV→RGB；存 PNG |
| `ch9329/` | 协议帧编码（键盘、绝对/相对鼠标、滚轮、配置查询）与串口收发 |
| `input/keymap.rs` | Windows VK → HID 用法码、修饰位、6KRO 报告状态、文本→按键序列 |
| `input/hook.rs` | rdev 事件映射、Ctrl+Alt+F12 热键状态、全局抓取线程 |
| `input/watchdog.rs` | 按住超时计时器（超时自动松开） |
| `net/file_server.rs` | HTTP 文件服务：令牌认证、可选 TOTP、只读模式、Range 下载、上传、SHA-256、网页界面 |
| `net/pxe.rs` | 最小 DHCP + TFTP 服务（PXE 网络启动） |
| `net/probe.rs` | 目标主机端口探测与通道选择（代码 > RDP > 截图） |
| `net/winrm.rs` | 通过 WinRM 远程执行 PowerShell（凭据只在内存） |
| `net/direct_link.rs` | 直连链路静态 IP 校验、netsh 命令、对端地址、RDP/SMB 命令 |
| `net/power.rs` | Wake-on-LAN 魔术包、BIOS 按键计划 |
| `net/totp.rs` | TOTP（RFC 6238） |
| `ai/client.rs` | OpenAI 兼容客户端（文本与图片）、OpenCode Go 请求头、模型列表、额度 |
| `ai/agent.rs` | AI 工具闭环（工具定义、调用执行、结果回填） |
| `ai/ocr.rs` | 本机 OCR 客户端（Xiaomi-OCR-0） |
| `settings.rs` | 非敏感配置 JSON；密钥进 Windows 凭据管理器；绿色版数据目录 |
| `audit.rs` | 环形审计日志 + 文件追加 |

## 关键设计

- **原生帧**：采集帧保持 YUYV/NV12，IPC 带宽比 RGB 少 1/3，前端 WebGL 在 GPU 上转换；只有 AI/OCR 需要图片时才按需转 RGB/PNG。
- **线程模型**：采集卡对象不是 Send，固定在专用线程；钩子线程由 rdev 的消息循环驱动；文件服务与 PXE 各自独立。
- **安全兜底**：远程输入模式下，CH9329 不可用或本地模式时一律放行输入，避免吞键；窗口失焦、断开串口、按住超时都会强制松开按键。
- **被控端零安装**：网线功能只用标准协议（HTTP 网页、SMB、RDP、PXE、WinRM）。
