//! AI 客户端：OpenCode Go 与通用 OpenAI 兼容接口。
//!
//! 封装 reqwest：统一拼 URL、加 Bearer 认证、会话头与 User-Agent，并把
//! HTTP 错误归一成 AiError。配置里的 Key 永远不会出现在 Debug 输出中
//! （redact_secret），额度查询可以单独使用只读 Key。

use std::fmt;

use serde::{Deserialize, Serialize};

/// AI 接入配置（Debug 输出会对 API Key 脱敏）。
#[derive(Clone)]
pub struct AiConfig {
    /// OpenAI 兼容接口的基址（不含结尾斜杠）。
    pub base_url: String,
    /// 推理请求使用的 API Key；Debug 输出会脱敏。
    pub api_key: String,
    /// 模型名，原样写进请求体。
    pub model: String,
    /// 每个对话稳定的会话标识，用于 OpenCode Go 的路由与缓存。
    pub session: String,
    /// 请求头 User-Agent，默认带本应用版本号。
    pub user_agent: String,
    /// 需要发送会话标识时的请求头名（OpenCode Go 为 x-opencode-session）。
    pub session_header: Option<String>,
    /// 额度查询地址；通用接口没有。
    pub usage_url: Option<String>,
    /// 额度查询专用的只读 Key；未设置时回退到 api_key。
    pub usage_api_key: Option<String>,
    /// 可选代理，如 http://127.0.0.1:1014 或 socks5://127.0.0.1:1013。
    pub proxy: Option<String>,
}

impl AiConfig {
    /// OpenCode Go 网关默认值。
    ///
    /// 参数：api_key 推理 Key；model 模型名；session 会话标识（会被
    /// normalize_session 规范化）。
    /// 返回：指向官方网关的配置，带会话头与额度地址，未设置只读 Key 与代理。
    pub fn opencode_go(
        api_key: impl Into<String>,
        model: impl Into<String>,
        session: impl Into<String>,
    ) -> Self {
        let session = session.into();
        Self {
            base_url: "https://opencode.ai/inference/go/v1".into(),
            api_key: api_key.into(),
            model: model.into(),
            session: normalize_session(&session),
            user_agent: format!("usb-kvm/{}", env!("CARGO_PKG_VERSION")),
            session_header: Some("x-opencode-session".into()),
            usage_url: Some("https://opencode.ai/inference/go/v1/usage".into()),
            usage_api_key: None,
            proxy: None,
        }
    }

    /// 任意 OpenAI 兼容接口（本地模型等）。
    ///
    /// 参数：base_url 接口基址；api_key 密钥（本地服务可为空串）；model 模型名。
    /// 返回：不带会话头、额度地址与代理的配置；会话标识固定为 "usb-kvm"。
    pub fn openai_compatible(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            api_key: api_key.into(),
            model: model.into(),
            session: normalize_session("usb-kvm"),
            user_agent: format!("usb-kvm/{}", env!("CARGO_PKG_VERSION")),
            session_header: None,
            usage_url: None,
            usage_api_key: None,
            proxy: None,
        }
    }
}

impl AiConfig {
    /// 设置额度查询专用的只读 Key（不影响推理请求）。
    ///
    /// 返回：修改后的配置（链式调用；self 被移动）。
    /// 说明：只影响 usage()，推理仍使用 api_key。
    pub fn with_usage_api_key(mut self, key: impl Into<String>) -> Self {
        self.usage_api_key = Some(key.into());
        self
    }

    /// 覆盖接口基址；不是 OpenCode Go 官方基址时清空额度地址。
    ///
    /// 参数：base_url 新基址，结尾斜杠不影响判断。
    /// 返回：修改后的配置。换成自建/本地接口后会清空 usage_url，
    /// 避免把额度请求发到不支持的服务。
    /// 注意：只清空额度地址，不会自动恢复；改回官方基址需重新构造配置。
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        let base_url = base_url.into();
        if base_url.trim_end_matches('/') != "https://opencode.ai/inference/go/v1" {
            self.usage_url = None;
        }
        self.base_url = base_url;
        self
    }
}

// 手写 Debug：Key 字段一律脱敏，避免日志或 panic 信息泄露密钥。
impl fmt::Debug for AiConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiConfig")
            .field("base_url", &self.base_url)
            .field("api_key", &redact_secret(&self.api_key))
            .field("model", &self.model)
            .field("session", &self.session)
            .field("user_agent", &self.user_agent)
            .field("session_header", &self.session_header)
            .field("usage_url", &self.usage_url)
            .field(
                "usage_api_key",
                &self.usage_api_key.as_deref().map(redact_secret),
            )
            .field("proxy", &self.proxy)
            .finish()
    }
}

/// 日志脱敏：保留前 3 后 2 位，短值全掩码。
///
/// 参数：secret 原始密钥。
/// 返回：长度不超过 6 个字符时统一为 "***"，否则形如 "abc***yz"。
/// 说明：按字符而非字节切分，避免在多字节字符边界 panic；脱敏结果仍有
/// 部分信息，不应把它当作安全存储。
pub fn redact_secret(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() <= 6 {
        return "***".to_string();
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 2..].iter().collect();
    format!("{head}***{tail}")
}

/// 把对话标识规范化成稳定的请求头值：只保留安全 ASCII 字符，其余替换为 '-'。
///
/// 参数：id 任意对话标识（可含空格、中文、斜杠）。
/// 返回："usb-kvm-v1-" 前缀 + 最多 64 个安全字符；输入为空时追加 "default"。
/// 说明：同样的输入总是得到同样的输出（可作为缓存键）；中文等被逐个替换为 '-'，
/// 不同输入可能因此得到相同结果。
pub fn normalize_session(id: &str) -> String {
    const PREFIX: &str = "usb-kvm-v1-";
    let mut out = String::with_capacity(PREFIX.len() + 64);
    out.push_str(PREFIX);
    for ch in id.chars().take(64) {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    if out.len() == PREFIX.len() {
        out.push_str("default");
    }
    out
}

/// 模型条目。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ModelInfo {
    /// 模型标识，直接用于请求体的 model 字段。
    pub id: String,
    /// 服务端声明的归属方；缺字段时为 None。
    #[serde(default)]
    pub owned_by: Option<String>,
}

/// GET /models 的响应外层。
#[derive(Deserialize)]
struct ModelList {
    data: Vec<ModelInfo>,
}

/// 一条对话消息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    /// 角色：system / user / assistant / tool。
    pub role: String,
    /// 消息文本。
    pub content: String,
}

impl ChatMessage {
    /// 构造 system 消息（用于提示词与规则）。
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: content.into(),
        }
    }

    /// 构造 user 消息（用户输入或截图说明）。
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: content.into(),
        }
    }

    /// 构造 assistant 消息（回填模型历史回复）。
    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
        }
    }
}

/// 普通对话的请求体；借用消息切片避免克隆。
#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    stream: bool,
}

/// /chat/completions 的响应外层。
#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}

/// 单个候选回复。
#[derive(Deserialize)]
struct Choice {
    message: ChatMessage,
}

/// AI 客户端错误。
#[derive(Debug)]
pub enum AiError {
    /// 网络/构造错误。
    Http(reqwest::Error),
    /// 服务端返回非 2xx。
    Status { status: u16, body: String },
    /// 响应里没有 choices。
    EmptyResponse,
    /// 当前接口不支持该操作。
    Unsupported(&'static str),
}

// 面向用户的中文错误文本；HTTP 细节保留在 reqwest 错误里。
impl fmt::Display for AiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(error) => write!(f, "网络错误: {error}"),
            Self::Status { status, body } => write!(f, "接口返回 {status}: {body}"),
            Self::EmptyResponse => write!(f, "接口没有返回任何回复"),
            Self::Unsupported(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for AiError {}

/// OpenAI 兼容的 AI 客户端。
pub struct AiClient {
    /// 复用的 HTTP 客户端（含可选代理）。
    http: reqwest::Client,
    /// 不可变的接入配置。
    config: AiConfig,
}

impl AiClient {
    /// 按配置构造客户端（可选代理）。
    ///
    /// 参数：config 接入配置；proxy 非空时所有请求都走该代理。
    /// 返回：可复用的客户端。
    /// 错误：代理地址非法或 reqwest 客户端构建失败时返回 AiError::Http。
    /// 说明：构造本身不发起网络请求。
    pub fn new(config: AiConfig) -> Result<Self, AiError> {
        let mut builder = reqwest::Client::builder();
        if let Some(proxy) = &config.proxy {
            builder = builder.proxy(reqwest::Proxy::all(proxy).map_err(AiError::Http)?);
        }
        Ok(Self {
            http: builder.build().map_err(AiError::Http)?,
            config,
        })
    }

    /// 只读访问当前配置（模型名、基址等），不暴露可变引用。
    pub fn config(&self) -> &AiConfig {
        &self.config
    }

    /// 拼接接口地址：去掉基址结尾斜杠后接 suffix（如 "/models"）。
    fn url(&self, suffix: &str) -> String {
        format!("{}{}", self.config.base_url.trim_end_matches('/'), suffix)
    }

    /// 用推理 Key 构造请求（大多数接口使用它）。
    fn request(&self, method: reqwest::Method, url: &str) -> reqwest::RequestBuilder {
        self.request_with_key(method, url, &self.config.api_key)
    }

    /// 用指定 Key 构造请求：统一加 Bearer 认证、User-Agent，
    /// 配置了会话头时再加会话标识（额度查询可用只读 Key）。
    fn request_with_key(
        &self,
        method: reqwest::Method,
        url: &str,
        api_key: &str,
    ) -> reqwest::RequestBuilder {
        let mut req = self
            .http
            .request(method, url)
            .bearer_auth(api_key)
            .header(reqwest::header::USER_AGENT, self.config.user_agent.as_str());
        if let Some(header) = &self.config.session_header {
            req = req.header(header.as_str(), self.config.session.as_str());
        }
        req
    }

    /// 发送请求并把非 2xx 统一转成 AiError::Status。
    ///
    /// 说明：错误响应体会被完整读入 body 字段，可能很长；网络层错误
    /// 转成 AiError::Http。成功时返回尚未解析的响应。
    async fn send(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response, AiError> {
        let res = req.send().await.map_err(AiError::Http)?;
        if !res.status().is_success() {
            let status = res.status().as_u16();
            let body = res.text().await.unwrap_or_default();
            return Err(AiError::Status { status, body });
        }
        Ok(res)
    }

    /// 模型列表：GET {base}/models。
    ///
    /// 错误：HTTP/网络错误原样返回；响应不是预期 JSON 时为 AiError::Http。
    /// 返回顺序与服务端一致，不去重。
    pub async fn list_models(&self) -> Result<Vec<ModelInfo>, AiError> {
        let res = self
            .send(self.request(reqwest::Method::GET, &self.url("/models")))
            .await?;
        let list: ModelList = res.json().await.map_err(AiError::Http)?;
        Ok(list.data)
    }

    /// 一轮对话：POST {base}/chat/completions。
    ///
    /// 参数：messages 完整对话历史（调用方负责带上 system 消息）。
    /// 返回：第一个 choice 的消息；choices 为空时返回 AiError::EmptyResponse。
    /// 说明：stream 固定为 false，不保留历史，也不自动把回复追加进 messages。
    pub async fn chat(&self, messages: &[ChatMessage]) -> Result<ChatMessage, AiError> {
        let body = ChatRequest {
            model: &self.config.model,
            messages,
            stream: false,
        };
        let res = self
            .send(
                self.request(reqwest::Method::POST, &self.url("/chat/completions"))
                    .json(&body),
            )
            .await?;
        let parsed: ChatResponse = res.json().await.map_err(AiError::Http)?;
        parsed
            .choices
            .into_iter()
            .next()
            .map(|choice| choice.message)
            .ok_or(AiError::EmptyResponse)
    }

    /// 带一张图片的对话（OpenAI 兼容的 image_url data URL）。
    ///
    /// 参数：prompt 文字说明；image 图像原始字节；mime 如 "image/png"。
    /// 返回：第一个 choice 的消息。
    /// 错误：同 chat；图片以 base64 内联，大图会让请求体显著变大。
    /// 说明：只支持一张图，且不检查 mime 与内容是否匹配。
    pub async fn chat_with_image(
        &self,
        prompt: &str,
        image: &[u8],
        mime: &str,
    ) -> Result<ChatMessage, AiError> {
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD.encode(image);
        let body = serde_json::json!({
            "model": self.config.model,
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "text", "text": prompt},
                    {"type": "image_url", "image_url": {"url": format!("data:{mime};base64,{data}")}},
                ],
            }],
            "stream": false,
        });
        let res = self
            .send(
                self.request(reqwest::Method::POST, &self.url("/chat/completions"))
                    .json(&body),
            )
            .await?;
        let parsed: ChatResponse = res.json().await.map_err(AiError::Http)?;
        parsed
            .choices
            .into_iter()
            .next()
            .map(|choice| choice.message)
            .ok_or(AiError::EmptyResponse)
    }

    /// 发送原始请求体（支持 tools 等扩展字段），返回原始 JSON。
    ///
    /// 参数：body 完整请求体，由调用方负责 model/messages 等字段。
    /// 返回：未解析的响应 JSON，便于读取 tool_calls 等扩展字段。
    /// 错误：非 2xx 为 AiError::Status；响应不是 JSON 时为 AiError::Http。
    /// 不校验业务层错误（有些服务在 200 里返回 error 字段）。
    pub async fn chat_raw(&self, body: &serde_json::Value) -> Result<serde_json::Value, AiError> {
        let res = self
            .send(
                self.request(reqwest::Method::POST, &self.url("/chat/completions"))
                    .json(body),
            )
            .await?;
        res.json().await.map_err(AiError::Http)
    }

    /// 额度/用量：GET {usage_url}，返回原始 JSON（字段随服务端而定）。
    ///
    /// 返回：服务端原样 JSON；字段结构不稳定，调用方自行解析。
    /// 错误：未配置额度地址时返回 AiError::Unsupported；请求失败同其它接口。
    /// 说明：配置了 usage_api_key 时用只读 Key，否则回退到推理 Key。
    pub async fn usage(&self) -> Result<serde_json::Value, AiError> {
        let url = self
            .config
            .usage_url
            .as_ref()
            .ok_or(AiError::Unsupported("该接口没有额度查询"))?;
        let key = self
            .config
            .usage_api_key
            .as_deref()
            .unwrap_or(&self.config.api_key);
        let res = self
            .send(self.request_with_key(reqwest::Method::GET, url, key))
            .await?;
        res.json().await.map_err(AiError::Http)
    }
}

// 测试集：HTTP 请求构造与配置行为（本地 axum mock，不连真实服务）。
// 覆盖：认证/会话头/UA 透传、对话请求体、图片 data URL、HTTP 错误归一、
// 自定义基址清空额度地址、Key 脱敏、只读额度 Key、会话标识规范化、
// OpenCode Go 默认值。
#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        http::HeaderMap,
        routing::{get, post},
        Json, Router,
    };
    use serde_json::{json, Value};

    fn echo_headers(headers: &HeaderMap) -> String {
        let get = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("missing")
                .to_string()
        };
        format!(
            "{}|{}|{}",
            get("authorization"),
            get("x-opencode-session"),
            get("user-agent")
        )
    }

    async fn mock_models(headers: HeaderMap) -> Json<Value> {
        let seen = echo_headers(&headers);
        Json(json!({"data": [{"id": seen, "owned_by": "mock"}], "object": "list"}))
    }

    async fn mock_usage(headers: HeaderMap) -> Json<Value> {
        Json(json!({"auth": echo_headers(&headers)}))
    }

    async fn mock_chat(headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
        let seen = echo_headers(&headers);
        let model = body["model"].as_str().unwrap_or("missing");
        let first = body["messages"][0]["content"].as_str().unwrap_or("missing");
        Json(json!({
            "choices": [{"message": {"role": "assistant", "content": format!("{seen}|{model}|{first}")}}]
        }))
    }

    async fn mock_vision(Json(body): Json<Value>) -> Json<Value> {
        let parts = &body["messages"][0]["content"];
        let text = parts[0]["text"].as_str().unwrap_or("missing");
        let url = parts[1]["image_url"]["url"].as_str().unwrap_or("missing");
        Json(json!({
            "choices": [{"message": {"role": "assistant", "content": format!("{text}|{}", &url[..url.len().min(40)])}}]
        }))
    }

    async fn start_mock() -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route("/models", get(mock_models))
            .route("/chat/completions", post(mock_chat))
            .route("/usage", get(mock_usage))
            .route("/vision/chat/completions", post(mock_vision));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock");
        let addr = listener.local_addr().expect("mock addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve mock");
        });
        (format!("http://{addr}"), handle)
    }

    fn test_config(base_url: &str) -> AiConfig {
        AiConfig {
            base_url: base_url.to_string(),
            api_key: "test-key".into(),
            model: "test-model".into(),
            session: "usb-kvm-v1-test".into(),
            user_agent: "usb-kvm-test/0.1".into(),
            session_header: Some("x-opencode-session".into()),
            usage_url: None,
            usage_api_key: None,
            proxy: None,
        }
    }

    #[tokio::test]
    async fn sends_auth_session_and_user_agent() {
        let (base, mock) = start_mock().await;
        let client = AiClient::new(test_config(&base)).expect("client");
        let models = client.list_models().await.expect("models");
        assert_eq!(models.len(), 1);
        assert_eq!(
            models[0].id,
            "Bearer test-key|usb-kvm-v1-test|usb-kvm-test/0.1"
        );
        mock.abort();
    }

    #[tokio::test]
    async fn chat_posts_model_and_messages() {
        let (base, mock) = start_mock().await;
        let client = AiClient::new(test_config(&base)).expect("client");
        let reply = client.chat(&[ChatMessage::user("你好")]).await.expect("chat");
        assert_eq!(reply.role, "assistant");
        assert_eq!(
            reply.content,
            "Bearer test-key|usb-kvm-v1-test|usb-kvm-test/0.1|test-model|你好"
        );
        mock.abort();
    }

    #[tokio::test]
    async fn chat_with_image_sends_data_url() {
        let (base, mock) = start_mock().await;
        let mut config = test_config(&base);
        config.base_url = format!("{base}/vision");
        let client = AiClient::new(config).expect("client");
        let reply = client
            .chat_with_image("描述这张图", b"fake-png", "image/png")
            .await
            .expect("vision chat");
        assert!(
            reply.content.starts_with("描述这张图|data:image/png;base64,"),
            "{}",
            reply.content
        );
        mock.abort();
    }

    #[tokio::test]
    async fn http_errors_become_status_errors() {
        let (base, mock) = start_mock().await;
        let mut config = test_config(&base);
        config.base_url = format!("{base}/missing");
        let client = AiClient::new(config).expect("client");
        match client.list_models().await {
            Err(AiError::Status { status, .. }) => assert_eq!(status, 404),
            other => panic!("expected status error, got {other:?}"),
        }
        mock.abort();
    }

    #[test]
    fn custom_base_url_clears_usage() {
        let config = AiConfig::opencode_go("key", "model", "session")
            .with_base_url("http://127.0.0.1:8080/v1");
        assert_eq!(config.base_url, "http://127.0.0.1:8080/v1");
        assert_eq!(config.usage_url, None);
        let official = AiConfig::opencode_go("key", "model", "session")
            .with_base_url("https://opencode.ai/inference/go/v1/");
        assert_eq!(
            official.usage_url.as_deref(),
            Some("https://opencode.ai/inference/go/v1/usage")
        );
    }

    #[test]
    fn redact_secret_masks_the_middle() {
        assert_eq!(redact_secret("sk-secret-123456"), "sk-***56");
        assert_eq!(redact_secret("short"), "***");
        assert_eq!(redact_secret(""), "***");
    }

    #[test]
    fn debug_output_redacts_api_key() {
        let config = AiConfig::opencode_go("sk-secret-123456", "model", "session")
            .with_usage_api_key("ro-secret-987654");
        let shown = format!("{config:?}");
        assert!(!shown.contains("sk-secret-123456"), "调试输出不能包含 Key: {shown}");
        assert!(!shown.contains("ro-secret-987654"), "调试输出不能包含只读 Key: {shown}");
        assert!(shown.contains("***"), "应显示脱敏值: {shown}");
    }

    #[tokio::test]
    async fn usage_uses_read_only_key_when_configured() {
        let (base, mock) = start_mock().await;
        let mut config = test_config(&base);
        config.usage_url = Some(format!("{base}/usage"));
        let client = AiClient::new(config.clone()).expect("client");
        let data = client.usage().await.expect("usage with main key");
        assert!(
            data["auth"].as_str().unwrap_or_default().starts_with("Bearer test-key|"),
            "{data}"
        );

        config.usage_api_key = Some("readonly-key".into());
        let client = AiClient::new(config).expect("client");
        let data = client.usage().await.expect("usage with read-only key");
        assert!(
            data["auth"].as_str().unwrap_or_default().starts_with("Bearer readonly-key|"),
            "{data}"
        );
        mock.abort();
    }

    #[test]
    fn session_header_is_normalized_and_stable() {
        let first = normalize_session("chat 01/中文");
        let second = normalize_session("chat 01/中文");
        assert_eq!(first, second);
        assert!(first.starts_with("usb-kvm-v1-"));
        assert!(first
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')));
        assert_ne!(normalize_session("other"), first);
    }

    #[test]
    fn opencode_go_defaults_match_the_gateway() {
        let config = AiConfig::opencode_go("key", "model", "session");
        assert_eq!(config.base_url, "https://opencode.ai/inference/go/v1");
        assert_eq!(config.session_header.as_deref(), Some("x-opencode-session"));
        assert_eq!(
            config.usage_url.as_deref(),
            Some("https://opencode.ai/inference/go/v1/usage")
        );
    }
}