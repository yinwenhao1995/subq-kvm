# AI 接入说明

## 两种接口

1. **OpenCode Go**（默认）
   - 基址：`https://opencode.ai/inference/go/v1`
   - 鉴权：`Authorization: Bearer <API Key>`
   - 会话：`x-opencode-session: <每个对话稳定的标识>`（提升缓存命中）
   - 模型列表：`GET {base}/models`
   - 额度：`GET {base}/usage`（可用单独的只读 Key）
2. **通用 OpenAI 兼容接口**（自建/本地模型）
   - 基址、Key、模型名可配置，不发送 OpenCode 专用头。

## 能力

- **看画面**：采集一帧 → PNG → 以 `image_url` data URL 发送给视觉模型。
- **工具闭环**（`ai/agent.rs`）：模型可以调用
  `screenshot`、`click`、`type_text`、`press_key`、`run_ps`（WinRM 远程 PowerShell）。
  - 默认只读；需要用户勾选“允许自动操作”。
  - 每个操作后自动截图 + OCR 复核，任务结束强制松开按键。
- **本地 OCR**：Xiaomi-OCR-0（llama.cpp，127.0.0.1:18701），无需联网。

## 安全

- API Key 与只读 Key 只存 Windows 凭据管理器；配置文件的 Debug 输出对 Key 脱敏。
- 日志与审计只记录动作和元数据，不记录 Key、令牌或对话内容。
- 直连网线场景下 AI 请求仍会离开本机，使用前请确认目标接口可信。
