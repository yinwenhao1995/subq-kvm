# SubQ KVM · USB KVM 控制台

用一台 Windows 电脑控制另一台电脑（装系统、进 BIOS、排障、传文件），**被控机不需要安装任何软件**：
HDMI 采集卡看画面、CH9329 双头线注入真实键鼠、一根直连网线做文件互传与远程通道，并内置 AI 辅助操作。

> 仓库名 `subq-kvm`；Windows 上的应用名/可执行文件仍是 `usb-kvm`（历史命名）。

## 功能

- **画面**：MS2131 采集卡实时预览，WebGL 在 GPU 上把原生 YUYV 转 RGB；亮度方差检测黑屏/无信号；截图。
- **键鼠**：CH9329 串口注入，绝对/相对鼠标、滚轮、文本输入（US 布局）、BIOS 连发、按住超时看门狗、断开/失焦自动释放。
- **输入切换**：全局钩子远程模式（`Ctrl+Alt+F12`），远程时吞掉并转发，本地时原样放行；设备不可用时自动放行，避免锁死键鼠。
- **文件互传**：HTTP 文件服务器 + 网页界面（兼容 IE11）：目录浏览、流式上传/下载、断点续传（Range）、SHA-256 校验、上传进度与取消。
- **安全**：访问令牌、可选 TOTP 二次验证、只读模式、审计日志（不记录密钥与令牌）；API Key 只存 Windows 凭据管理器。
- **远程通道**：RDP/SSH/SMB/文件服务端口探测与通道优先级（代码 > RDP > 截图）；WinRM 远程执行 PowerShell；启动 RDP。
- **网络启动**：内置最小 DHCP + TFTP 服务（PXE），地址池按 MAC 稳定分配，TFTP 路径限制在根目录。
- **电源**：Wake-on-LAN、经 WinRM 的关机/重启。
- **AI**：OpenCode Go 或任意 OpenAI 兼容接口；看画面（视觉对话）；工具闭环（截图/点击/输入/按键/远程 PowerShell）；操作后自动 OCR 复核。
- **本地 OCR**：可选用本机 Xiaomi-OCR-0（llama.cpp，127.0.0.1:18701）识别画面文字。

## 硬件

| 部件 | 说明 |
|---|---|
| 控制端 | Windows 10/11 电脑（本项目在 i5-1135G7 核显笔记本上开发） |
| 采集卡 | MS2131（UVC、USB3、HDMI 输入） |
| 键鼠注入 | CH9329 双头线（CH340 串口 + USB HID） |
| 网络 | 直连网线（默认 192.168.50.1/24） |
| 可选 | USB 切换器 + U 盘（虚拟介质）、继电器（ATX 电源控制） |

被控端：Windows（最低 Win7，网页兼容 IE11）或 Linux，无需安装。

## 技术栈与工具

- **后端**：Rust、Tauri 2、axum/tokio、nokhwa（采集）、serialport（串口）、reqwest（HTTP 客户端）、keyring（凭据管理器）、hmac/sha1（TOTP）、rand、image、serde。
- **前端**：React 19、TypeScript、Vite、WebGL。
- **运行环境**：Windows WebView2（绿色版自带固定运行时）。
- **打包**：Tauri bundler（MSI/NSIS）、PowerShell 脚本。
- **开发工具**：git、GitHub CLI、cargo/rustup（MSVC 工具链）。

## 目录

```
usb-kvm/
├── app/                  Tauri 应用
│   ├── src/              React 前端（控制台 + 设置）
│   └── src-tauri/
│       ├── src/
│       │   ├── ai/        AI 客户端、工具闭环、本地 OCR
│       │   ├── ch9329/    协议编码与串口
│       │   ├── input/     键鼠映射、全局钩子、看门狗
│       │   ├── net/       文件服务、PXE、探测、电源、直连链路
│       │   ├── audit.rs   审计日志
│       │   ├── capture.rs 采集卡
│       │   ├── commands.rs Tauri 命令层
│       │   └── settings.rs 设置与凭据
│       └── examples/     真机冒烟测试（钩子、PXE、OCR、文件服务等）
├── docs/                 架构、CH9329、AI 说明
├── scripts/              安装 SSH、绿色版打包
├── CONTEXT.md            工程契约（输入/输出/如何检查）
└── AGENTS.md             给 AI 代理的工程路由说明
```

## 构建

需要 Rust（MSVC 工具链）、Node 20+、WebView2。

```powershell
cd app
npm install
npm run tauri dev        # 开发运行
npm run tauri build      # 安装版（MSI/NSIS）
```

绿色版（自带 WebView2 固定运行时，整目录拷走即用）：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-portable.ps1
```

## 测试

```powershell
cargo test --manifest-path app/src-tauri/Cargo.toml
npm --prefix app run build
```

真机测试（需要采集卡/CH9329，默认忽略）：

```powershell
cd app/src-tauri
cargo test -- --ignored --nocapture --test-threads=1
```

## 安全提示

- 文件服务默认只建议在直连网线使用；令牌 + 可选 TOTP 保护，不需要时不要暴露到公共网络。
- HTTPS 目前未内置（直连点对点链路默认 HTTP）。
- 密钥只存 Windows 凭据管理器，不写日志、不进仓库。

## 许可

[MIT](LICENSE)。第三方依赖各自遵循其许可（Tauri、React、axum、nokhwa、serialport、reqwest、keyring 等）；
CH9329 协议依据 WCH 官方公开资料；设计上参考了 PiKVM、JetKVM、NanoKVM、scrcpy 等开源项目的公开思路。
