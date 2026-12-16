# AGENTS.md · usb-kvm

## 这是什么

Windows 主控端上的 KVM 控制台：采集卡看画面、CH9329 控键鼠、直连网线传文件。
技术栈：Tauri 2 + React + TypeScript，后端全 Rust。

## 东西在哪

| 内容 | 位置 |
|---|---|
| 前端 UI | `app/src/` |
| Rust 后端 | `app/src-tauri/src/` |
| 架构与协议说明 | `docs/` |
| 构建产物 | `app/src-tauri/target/` |

## 硬性约定

- 被控电脑不要求安装任何软件；网线功能用标准协议（HTTP/SMB/RDP）。
- AI 注入键鼠默认需要人工确认。
- API Key 只存 Windows 凭据管理器，不写日志、不进仓库。
- 每个模块可单独测试；日志分级 ERROR/WARN/INFO/DEBUG。

## 常用命令

```
cd app
npm run tauri dev      # 开发
npm run tauri build    # 打包
cargo test --manifest-path src-tauri/Cargo.toml
```
