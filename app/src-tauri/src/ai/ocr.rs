//! 本机 OCR：Xiaomi-OCR-0（llama.cpp，OpenAI 兼容接口，默认 127.0.0.1:18701）。

use base64::Engine;
use serde::Deserialize;

/// 默认 OCR 服务地址（llama.cpp，OpenAI 兼容）。
pub const DEFAULT_OCR_URL: &str = "http://127.0.0.1:18701/v1";
/// 默认 OCR 模型名。
pub const DEFAULT_OCR_MODEL: &str = "xiaomi-ocr-0";

/// OCR 任务类型（对应官方提示词）。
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

#[derive(Deserialize)]
struct OcrResponse {
    choices: Vec<OcrChoice>,
}

#[derive(Deserialize)]
struct OcrChoice {
    message: OcrMessage,
}

#[derive(Deserialize)]
struct OcrMessage {
    content: String,
}

/// 本机 OCR 客户端。
pub struct LocalOcr {
    http: reqwest::Client,
    base_url: String,
    model: String,
}

impl LocalOcr {
    /// 指定服务基址（例如 http://127.0.0.1:18701/v1）。
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            http: reqwest::Client::new(),
            base_url: base_url.into(),
            model: DEFAULT_OCR_MODEL.into(),
        }
    }

    /// 使用默认本机地址。
    pub fn default_local() -> Self {
        Self::new(DEFAULT_OCR_URL)
    }

    /// 识别一张 PNG，返回 Markdown 文本。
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