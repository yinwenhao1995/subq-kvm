//! AI 接入：OpenCode Go 与通用 OpenAI 兼容接口。
//!
//! 子模块分工：client 负责 HTTP 对话、额度查询与模型列表；ocr 调用本机
//! Xiaomi-OCR-0 把画面转成文字；agent 把模型回复里的工具调用解析并执行成
//! 对键鼠、文件的实际操作。API Key 不在这里落盘，由 settings 模块交给
//! Windows 凭据管理器保管。

pub mod client;
pub mod ocr;
pub mod agent;
