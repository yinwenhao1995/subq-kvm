//! 本机 OCR：Xiaomi-OCR-0（llama.cpp，OpenAI 兼容接口，默认 127.0.0.1:18701）。
//!
//! 把采集到的 PNG 帧编码成 data URL，按 OpenAI 多模态消息格式发给本机
//! llama.cpp 服务，取回 Markdown 文本。纯本地、不上传云端；服务未启动时
//! 连接失败会作为中文错误返回。

use base64::Engine;
use serde::Deserialize;

/// 默认 OCR 服务地址（llama.cpp，OpenAI 兼容）。
pub const DEFAULT_OCR_URL: &str = "http://127.0.0.1:18701/v1";
/// 默认 OCR 模型名。
pub const DEFAULT_OCR_MODEL: &str = "xiaomi-ocr-0";
// 注意：地址要带 /v1；recognize_png 会在此基础上拼 /chat/completions。

/// OCR 任务类型（对应官方提示词）。
/// 每种任务对应一条固定的英文提示词，由 prompt 返回并原样发给模型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrTask {
    /// 整篇转 Markdown（默认）。
    Doc,
    /// 只提取文字。
    Text,
    /// 表格转 OTSL。
    Table,
    /// 公式转 LaTeX。
    Formula,
    /// 提取关键信息。
    Kie,
}

impl OcrTask {
    /// 从界面传来的字符串解析，未知值返回 None。
    ///
    /// 参数：value 界面传来的小写标识（doc/text/table/formula/kie）。
    /// 返回：对应任务；大小写敏感，未知值返回 None 由调用方决定默认值。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "doc" => Some(Self::Doc),
            "text" => Some(Self::Text),
            "table" => Some(Self::Table),
            "formula" => Some(Self::Formula),
            "kie" => Some(Self::Kie),
            _ => None,
        }
    }

    /// 官方提示词。
    ///
    /// 返回：与任务一一对应的静态英文提示词，直接作为多模态消息的文本段发送；
    /// 修改它会改变模型输出的格式（Markdown/OTSL/LaTeX）。
    pub fn prompt(self) -> &'static str {
        match self {
            Self::Doc => "Extract all information from the main body of the document image and represent it in markdown format, ignoring headers and footers. Tables should be expressed in OTSL format, formulas in the document should be represented using LATEX format, and the parsing should be organized according to the reading order.",
            Self::Text => "Extract the text in the image.",
            Self::Table => "Parse the table in the image into OTSL.",
            Self::Formula => "Identify the formula in the image and represent it using LATEX format.",
            Self::Kie => "Extract key information in the image",
        }
    }
}

/// OpenAI 兼容的响应外层；只关心第一个 choice。
#[derive(Deserialize)]
struct OcrResponse {
    choices: Vec<OcrChoice>,
}

/// 单个候选回复。
#[derive(Deserialize)]
struct OcrChoice {
    message: OcrMessage,
}

/// 回复消息本体；content 即识别出的 Markdown。
#[derive(Deserialize)]
struct OcrMessage {
    content: String,
}

/// 本机 OCR 客户端。
pub struct LocalOcr {
    /// 复用的 HTTP 客户端（内部连接池）。
    http: reqwest::Client,
    /// 服务基址，末尾斜杠会被自动去掉。
    base_url: String,
    /// 请求里携带的模型名。
    model: String,
}

impl LocalOcr {
    /// 指定服务基址（例如 http://127.0.0.1:18701/v1）。
    ///
    /// 参数：base_url 任意可转成 String 的地址。
    /// 说明：只保存配置，不发起连接；模型名固定为 DEFAULT_OCR_MODEL。
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            http: reqwest::Client::new(),
            base_url: base_url.into(),
            model: DEFAULT_OCR_MODEL.into(),
        }
    }

    /// 使用默认本机地址。
    ///
    /// 等价于 new(DEFAULT_OCR_URL)，即 127.0.0.1:18701/v1。
    pub fn default_local() -> Self {
        Self::new(DEFAULT_OCR_URL)
    }

    /// 识别一张 PNG，返回 Markdown 文本。
    ///
    /// 参数：png 图像原始字节（必须真是 PNG）；task 决定提示词与输出格式。
    /// 返回：模型回复的 content。
    /// 错误：服务连不上、HTTP 状态非 2xx、响应不是预期 JSON、choices 为空时
    /// 返回中文错误串；非 2xx 时错误里带状态码和最多 200 字符的响应体。
    /// 副作用：base64 编码整张图后发起一次 POST 请求；不写文件、不缓存。
    /// 说明：请求设置了 temperature=0、max_tokens=4096、stream=false，
    /// 未设置显式超时，服务卡住时会一直等待。
    pub async fn recognize_png(&self, png: &[u8], task: OcrTask) -> Result<String, String> {
        let data = base64::engine::general_purpose::STANDARD.encode(png);
        let body = serde_json::json!({
            "model": self.model,
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{data}")}},
                    {"type": "text", "text": task.prompt()},
                ],
            }],
            "temperature": 0,
            "max_tokens": 4096,
            "stream": false,
        });
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let response = self
            .http
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|error| format!("OCR 服务连接失败: {error}"))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let text = response.text().await.unwrap_or_default();
            return Err(format!(
                "OCR 服务返回 {status}: {}",
                text.chars().take(200).collect::<String>()
            ));
        }
        let parsed: OcrResponse = response
            .json()
            .await
            .map_err(|error| format!("OCR 响应解析失败: {error}"))?;
        parsed
            .choices
            .into_iter()
            .next()
            .map(|choice| choice.message.content)
            .ok_or_else(|| "OCR 没有返回内容".to_string())
    }
}

// 测试集：OCR 请求构造与响应解析（本地 axum mock，不连真模型）。
// 覆盖：请求体中的模型名、data URL 前缀、提示词被正确发送；官方提示词
// 与任务解析。
#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::post, Json, Router};
    use serde_json::{json, Value};

    async fn mock_ocr(Json(body): Json<Value>) -> Json<Value> {
        let model = body["model"].as_str().unwrap_or("missing");
        let parts = &body["messages"][0]["content"];
        let url = parts[0]["image_url"]["url"].as_str().unwrap_or("missing");
        let prompt = parts[1]["text"].as_str().unwrap_or("missing");
        Json(json!({
            "choices": [{"message": {"content": format!(
                "{model}|{}|{prompt}",
                &url[..url.len().min(30)]
            )}}]
        }))
    }

    #[tokio::test]
    async fn posts_ocr_request_and_reads_response() {
        let app = Router::new().route("/v1/chat/completions", post(mock_ocr));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        let ocr = LocalOcr::new(format!("http://{addr}/v1"));
        let text = ocr.recognize_png(b"png-bytes", OcrTask::Doc).await.expect("ocr");
        assert!(text.starts_with("xiaomi-ocr-0|data:image/png;base64,"), "{text}");
        assert!(text.contains("|Extract all information"), "{text}");
        handle.abort();
    }

    #[test]
    fn task_prompts_match_official() {
        assert!(OcrTask::Doc.prompt().starts_with("Extract all information"));
        assert_eq!(OcrTask::Text.prompt(), "Extract the text in the image.");
        assert_eq!(OcrTask::Table.prompt(), "Parse the table in the image into OTSL.");
        assert_eq!(OcrTask::parse("doc"), Some(OcrTask::Doc));
        assert_eq!(OcrTask::parse("formula"), Some(OcrTask::Formula));
        assert_eq!(OcrTask::parse("nope"), None);
    }
}