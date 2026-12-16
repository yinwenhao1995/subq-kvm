//! AI 操作闭环：看画面 → 计划 → 操作 → 复核。

use serde_json::{json, Value};

use super::client::{AiClient, AiError};

/// 一次工具调用。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// 提供给模型的 KVM 工具（OpenAI function calling 格式）。
pub fn tool_specs() -> Value {
    json!([
        {"type": "function", "function": {
            "name": "screenshot",
            "description": "截取被控机当前画面并返回 OCR 文本。每次操作后都应调用以复核结果。",
            "parameters": {"type": "object", "properties": {}}
        }},
        {"type": "function", "function": {
            "name": "click",
            "description": "在被控机画面上点击，坐标为目标画面像素。",
            "parameters": {"type": "object", "properties": {
                "x": {"type": "integer"},
                "y": {"type": "integer"}
            }, "required": ["x", "y"]}
        }},
        {"type": "function", "function": {
            "name": "type_text",
            "description": "向被控机输入文本（US 布局，非 ASCII 字符会跳过）。",
            "parameters": {"type": "object", "properties": {
                "text": {"type": "string"}
            }, "required": ["text"]}
        }},
        {"type": "function", "function": {
            "name": "press_key",
            "description": "按一个键后松开，参数是 Windows 虚拟键码（如 13=回车，27=Esc，91=Win）。",
            "parameters": {"type": "object", "properties": {
                "vk": {"type": "integer"}
            }, "required": ["vk"]}
        }},
        {"type": "function", "function": {
            "name": "run_ps",
            "description": "在被控机上通过 WinRM 执行 PowerShell 并返回输出。需要先在“远程”页配置过目标主机与账号。",
            "parameters": {"type": "object", "properties": {
                "command": {"type": "string"}
            }, "required": ["command"]}
        }}
    ])
}

/// 从模型响应里解析工具调用。
pub fn parse_tool_calls(response: &Value) -> Vec<ToolCall> {
    response["choices"][0]["message"]["tool_calls"]
        .as_array()
        .map(|calls| {
            calls
                .iter()
                .filter_map(|call| {
                    Some(ToolCall {
                        id: call["id"].as_str()?.to_string(),
                        name: call["function"]["name"].as_str()?.to_string(),
                        arguments: call["function"]["arguments"]
                            .as_str()
                            .map(|raw| serde_json::from_str(raw).unwrap_or(Value::Null))
                            .unwrap_or(Value::Null),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 系统提示词：约束 AI 的操作方式。
pub fn system_prompt() -> &'static str {
    "你是 USB KVM 的操作助手。你可以通过工具查看被控机画面并在画面上操作。\
     规则：1) 每次操作后用 screenshot 复核；2) 不要输入密码或删除数据，除非用户明确要求；\
     3) 坐标使用目标画面像素；4) 任务完成或无法继续时，用中文简要说明结果。"
}

/// 运行“计划 → 工具 → 复核”的循环，直到模型给出最终答复或轮次用尽。
pub async fn run_tool_loop<F>(
    client: &AiClient,
    prompt: &str,
    max_rounds: usize,
    mut execute: F,
) -> Result<String, AiError>
where
    F: AsyncFnMut(&ToolCall) -> Result<String, String>,
{
    let tools = tool_specs();
    let mut messages = vec![
        json!({"role": "system", "content": system_prompt()}),
        json!({"role": "user", "content": prompt}),
    ];
    for _ in 0..max_rounds.max(1) {
        let body = json!({
            "model": client.config().model,
            "messages": messages,
            "tools": tools,
            "stream": false,
        });
        let response = client.chat_raw(&body).await?;
        let message = response["choices"][0]["message"].clone();
        let calls = parse_tool_calls(&response);
        if calls.is_empty() {
            return Ok(message["content"].as_str().unwrap_or_default().to_string());
        }
        messages.push(message);
        for call in &calls {
            let result = execute(call).await.unwrap_or_else(|error| format!("错误: {error}"));
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call.id,
                "content": result,
            }));
        }
    }
    Err(AiError::Unsupported("工具调用轮次用尽"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::State, routing::post, Json, Router};
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn test_config(base_url: &str) -> crate::ai::client::AiConfig {
        crate::ai::client::AiConfig::openai_compatible(base_url, "test-key", "test-model")
    }

    async fn mock_tool_chat(
        State(round): State<Arc<AtomicUsize>>,
        Json(_body): Json<Value>,
    ) -> Json<Value> {
        let round = round.fetch_add(1, Ordering::SeqCst);
        if round == 0 {
            Json(json!({
                "choices": [{"message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call-1",
                        "type": "function",
                        "function": {"name": "screenshot", "arguments": "{}"}
                    }]
                }}]
            }))
        } else {
            Json(json!({"choices": [{"message": {"role": "assistant", "content": "完成"}}]}))
        }
    }

    async fn start_tool_mock() -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route("/chat/completions", post(mock_tool_chat))
            .with_state(Arc::new(AtomicUsize::new(0)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn tool_loop_executes_calls_and_returns_answer() {
        let (base, mock) = start_tool_mock().await;
        let client = crate::ai::client::AiClient::new(test_config(&base)).expect("client");
        let executed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = std::sync::Arc::clone(&executed);
        let answer = run_tool_loop(&client, "截个图看看", 3, async move |call| {
            record.lock().expect("lock").push(call.name.clone());
            Ok("画面 OCR：桌面".to_string())
        })
        .await
        .expect("loop");
        assert_eq!(answer, "完成");
        assert_eq!(*executed.lock().expect("lock"), vec!["screenshot"]);
        mock.abort();
    }

    #[test]
    fn parses_tool_calls_from_response() {
        let response = json!({
            "choices": [{"message": {"tool_calls": [
                {"id": "a", "function": {"name": "click", "arguments": "{\"x\":10,\"y\":20}"}},
                {"id": "b", "function": {"name": "type_text", "arguments": "{\"text\":\"hi\"}"}}
            ]}}]
        });
        let calls = parse_tool_calls(&response);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].name, "click");
        assert_eq!(calls[0].arguments["x"], 10);
        assert_eq!(calls[1].arguments["text"], "hi");
    }

    #[test]
    fn tool_specs_cover_the_kvm_actions() {
        let specs = tool_specs();
        let names: Vec<&str> = specs
            .as_array()
            .expect("array")
            .iter()
            .filter_map(|spec| spec["function"]["name"].as_str())
            .collect();
        assert_eq!(
            names,
            vec!["screenshot", "click", "type_text", "press_key", "run_ps"]
        );
    }
}