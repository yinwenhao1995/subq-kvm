# CONTEXT.md · usb-kvm

## 输入

- 采集卡（UVC）接入的 HDMI 画面
- CH9329 双头线（CH340/CH343 串口 + USB HID）
- 一根直连网线（控制器 192.168.50.1/24，被控端 192.168.50.2/24）
- 可选：OpenCode Go 的 API Key 或任意 OpenAI 兼容接口

## 做什么

1. 预览采集画面，并把本地键鼠映射成 CH9329 命令发给被控电脑。
2. 热键（默认 Ctrl+Alt+F12）切换“本地 / 远程”输入。
3. 网线通道：静态 IP 助手、HTTP 文件互传网页、SMB 共享挂载、RDP 启动。
4. AI 面板：选模型、对话、看画面、通过工具操作被控机与文件。

## 输出

- 可运行的 Tauri 桌面应用（开发版 + 安装包）
- 文档：`docs/architecture.md`、`docs/ch9329.md`、`docs/ai.md`

## 当前模块

| 模块 | 位置 | 状态 |
|---|---|---|
| 采集卡 | `app/src-tauri/src/capture.rs` | 原生帧输出（YUYV/NV12 不转 RGB）；按分辨率/编解码/帧率自选格式；真机 1920×1080 YUYV 约 56fps |
| CH9329 | `app/src-tauri/src/ch9329/` | 协议编码（资料示例字节对齐）+ COM16 真机读写通过 |
| 键鼠映射 | `app/src-tauri/src/input/keymap.rs` | VK→HID 用法码、修饰位、6KRO 报告状态 |
| 全局钩子 | `app/src-tauri/src/input/hook.rs` | rdev 事件→KVM 事件、Ctrl+Alt+F12 热键、全局抓取线程（真机抓取待验证） |
| 网线文件通道 | `app/src-tauri/src/net/file_server.rs` | HTTP 文件服务器 + 网页界面（列表/上传/下载/新建目录/删除）；令牌认证（Cookie / X-Auth-Token） |
| 审计日志 | `app/src-tauri/src/audit.rs` | 环形缓冲 + %APPDATA%\usb-kvm\audit.log；记录连接、文件服务、AI、电源操作，不记录密钥 |
| 直连链路助手 | `app/src-tauri/src/net/direct_link.rs` | 静态 IP 配置校验与 netsh 命令、对端地址推导、RDP/SMB 命令生成 |
| 电源控制 | `app/src-tauri/src/net/power.rs` | Wake-on-LAN 魔术包（UDP 实测）、进入 BIOS 的按键计划 |
| 本机 OCR | `app/src-tauri/src/ai/ocr.rs` | Xiaomi-OCR-0 客户端（127.0.0.1:18701），采集帧→Markdown；真机实测通过 |
| 网络启动 PXE | `app/src-tauri/src/net/pxe.rs` | 最小 DHCP(67) + TFTP(69) 服务，地址池按 MAC 稳定分配；TFTP 路径限制在根目录；端到端实测读回文件一致 |
| 目标探测 | `app/src-tauri/src/net/probe.rs` | RDP/SSH/SMB/文件服务端口探测；通道优先级 代码 > RDP > 采集截图 |
| AI 接入 | `app/src-tauri/src/ai/client.rs` | OpenAI 兼容客户端；OpenCode Go 基址、会话头与额度地址；额度查询可用独立只读 Key；Debug 输出对 Key 脱敏 |
| 设置持久化 | `app/src-tauri/src/settings.rs` | 非敏感项写 settings.json；API Key 只进 Windows 凭据管理器（不落明文）；绿色版时数据目录为 exe 同级的 usb-kvm-data |

已知依赖问题：nokhwa/MSMF 的 `camera_format()` 帧率字段读到的是分式分母（60/1 显示为 1），不可信；实际串流帧率以抓帧计时为准。

## 如何检查

- `cargo test`：协议编码、格式选择、YUYV 转换、键鼠映射、文件服务器（含 HTTP 往返与越权拒绝）、AI 客户端（本地 mock）。
- `npm run build`：前端类型检查与构建。
- 真机：CH9329 接上后验证按键与鼠标；采集卡接入后验证画面（`cargo test -- --ignored --nocapture --test-threads=1`）。