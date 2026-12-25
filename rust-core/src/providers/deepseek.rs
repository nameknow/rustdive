use std::time::Duration;

use async_trait::async_trait;
use reqwest::Client;
use serde_json::{json, Value};

use crate::config::ProviderConfig;
use crate::providers::{
    map_http_error, LlmProvider, LlmResponse, Message, ProviderError, TokenUsage, ToolCall,
};
use crate::tools::ToolDefinition;

const DEFAULT_DEEPSEEK_URL: &str = "https://api.deepseek.com/v1/chat/completions";

pub struct DeepSeekProvider {
    client: Client,
    api_key: String,
    model_id: String,
    endpoint_url: String,
    supports_vision: bool,
}

impl DeepSeekProvider {
    pub fn new(config: &ProviderConfig) -> Result<Self, ProviderError> {
        let client = Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| ProviderError::Network(e.to_string()))?;

        let endpoint_url = config
            .base_url
            .as_deref()
            .unwrap_or(DEFAULT_DEEPSEEK_URL)
            .trim()
            .to_string();

        Ok(Self {
            client,
            api_key: config.api_key.trim().to_string(),
            model_id: config.model_id.trim().to_string(),
            endpoint_url,
            supports_vision: config.supports_vision(),
        })
    }

    pub fn build_request_body(
        model_id: &str,
        system_prompt: &str,
        messages: &[Message],
        tools: &[ToolDefinition],
    ) -> Value {
        let mut out_messages: Vec<Value> = vec![json!({
            "role": "system",
            "content": system_prompt
        })];

        for msg in messages {
            match msg {
                Message::UserText(text) => {
                    out_messages.push(json!({
                        "role": "user",
                        "content": text
                    }));
                }
                Message::Assistant {
                    text,
                    reasoning_content,
                    tool_calls,
                } => {
                    let mut obj = json!({
                        "role": "assistant",
                        "content": text.clone().unwrap_or_default()
                    });
                    if let Some(rc) = reasoning_content {
                        obj["reasoning_content"] = Value::String(rc.clone());
                    }
                    if !tool_calls.is_empty() {
                        let calls: Vec<Value> = tool_calls
                            .iter()
                            .map(|c| {
                                let args_str = serde_json::to_string(&c.arguments)
                                    .unwrap_or_else(|_| "{}".to_string());
                                json!({
                                    "id": c.id,
                                    "type": "function",
                                    "function": {
                                        "name": c.name,
                                        "arguments": args_str
                                    }
                                })
                            })
                            .collect();
                        obj["tool_calls"] = Value::Array(calls);
                    }
                    out_messages.push(obj);
                }
                Message::ToolResults(results) => {
                    for res in results {
                        let mut content = res.output.clone();
                        if let Some(img) = &res.image {
                            out_messages.push(json!({
                                "role": "tool",
                                "tool_call_id": res.call_id,
                                "content": content
                            }));
                            // Attach image in a follow-up user content block for OpenAI-VL compatibility.
                            out_messages.push(json!({
                                "role": "user",
                                "content": [
                                    { "type": "text", "text": "Ekran görüntüsü:" },
                                    {
                                        "type": "image_url",
                                        "image_url": {
                                            "url": format!("data:{};base64,{}", img.mime_type, img.data_base64)
                                        }
                                    }
                                ]
                            }));
                            continue;
                        }
                        if content.is_empty() {
                            content = "ok".to_string();
                        }
                        out_messages.push(json!({
                            "role": "tool",
                            "tool_call_id": res.call_id,
                            "content": content
                        }));
                    }
                }
            }
        }

        let tool_defs: Vec<Value> = tools
            .iter()
            .map(|t| {
                let params = if t.parameters.get("properties").is_none() {
                    json!({"type": "object", "properties": {}})
                } else {
                    t.parameters.clone()
                };
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": params
                    }
                })
            })
            .collect();

        json!({
            "model": model_id,
            "messages": out_messages,
            "tools": tool_defs,
            "tool_choice": "auto",
            "temperature": 0.2
        })
    }

    pub fn parse_response_body(body: &Value) -> Result<LlmResponse, ProviderError> {
        let message = body
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("message"))
            .ok_or_else(|| {
                let err_msg = body
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("DeepSeek yanıtında choices[0].message bulunamadı.");
                ProviderError::Parse(err_msg.to_string())
            })?;

        let text = message
            .get("content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let reasoning_content = message
            .get("reasoning_content")
            .and_then(Value::as_str)
            .map(ToString::to_string);

        let mut tool_calls = Vec::new();
        if let Some(arr) = message.get("tool_calls").and_then(Value::as_array) {
            for (idx, tc) in arr.iter().enumerate() {
                let id = tc
                    .get("id")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("ds_call_{idx}"));
                let func = tc.get("function").ok_or_else(|| {
                    ProviderError::Parse("DeepSeek tool_call 'function' alanı eksik.".to_string())
                })?;
                let name = func
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ProviderError::Parse("DeepSeek tool_call 'name' alanı eksik.".to_string())
                    })?
                    .to_string();
                let args_val = match func.get("arguments") {
                    Some(Value::String(s)) if !s.trim().is_empty() => serde_json::from_str(s)
                        .map_err(|e| {
                            ProviderError::Parse(format!(
                                "DeepSeek tool_call arguments JSON hatası ({name}): {e}"
                            ))
                        })?,
                    Some(Value::Object(map)) => Value::Object(map.clone()),
                    _ => json!({}),
                };
                tool_calls.push(ToolCall {
                    id,
                    name,
                    arguments: args_val,
                    thought_signature: None,
                });
            }
        }

        let usage = body
            .get("usage")
            .map(|u| TokenUsage {
                input_tokens: u.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0),
                output_tokens: u
                    .get("completion_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            })
            .unwrap_or_default();

        Ok(LlmResponse {
            text,
            reasoning_content,
            tool_calls,
            usage,
        })
    }
}

#[async_trait]
impl LlmProvider for DeepSeekProvider {
    fn name(&self) -> &'static str {
        "deepseek"
    }

    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn supports_vision(&self) -> bool {
        self.supports_vision
    }

    async fn complete(
        &self,
        system_prompt: &str,
        messages: &[Message],
        tools: &[ToolDefinition],
    ) -> Result<LlmResponse, ProviderError> {
        let payload = Self::build_request_body(&self.model_id, system_prompt, messages, tools);
        let resp = self
            .client
            .post(&self.endpoint_url)
            .bearer_auth(&self.api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|e| ProviderError::Network(format!("DeepSeek bağlantı hatası: {e}")))?;

        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| ProviderError::Network(format!("DeepSeek yanıtı okunamadı: {e}")))?;

        if !(200..300).contains(&status) {
            return Err(map_http_error(status, &text, "DeepSeek"));
        }

        let json_val: Value = serde_json::from_str(&text)
            .map_err(|e| ProviderError::Parse(format!("DeepSeek JSON hatası: {e}")))?;
        Self::parse_response_body(&json_val)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProviderKind;
    use crate::tools::all_tool_definitions;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn preserves_reasoning_content_for_reasoner() {
        let messages = vec![
            Message::UserText("Test".to_string()),
            Message::Assistant {
                text: None,
                reasoning_content: Some("Adım adım düşünüyorum.".to_string()),
                tool_calls: vec![ToolCall {
                    id: "call_1".to_string(),
                    name: "get_ui_tree".to_string(),
                    arguments: json!({}),
                    thought_signature: None,
                }],
            },
        ];

        let req = DeepSeekProvider::build_request_body(
            "deepseek-reasoner",
            "sys",
            &messages,
            &all_tool_definitions(),
        );
        assert_eq!(req["model"], "deepseek-reasoner");
        assert_eq!(req["messages"][2]["reasoning_content"], "Adım adım düşünüyorum.");
        assert_eq!(req["messages"][2]["tool_calls"][0]["id"], "call_1");
    }

    #[tokio::test]
    async fn mock_http_deepseek_round_trip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 32_768];
            let n = socket.read(&mut buf).await.unwrap();
            let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(req_text.to_ascii_lowercase().contains("authorization: bearer sk-ds-test"));
            assert!(req_text.contains("deepseek-chat"));

            let body = json!({
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "reasoning_content": "Önce uygulamayı aç.",
                        "tool_calls": [{
                            "id": "tc_1",
                            "type": "function",
                            "function": {
                                "name": "batch_actions",
                                "arguments": "{\"actions\":[{\"action\":\"open_app\",\"package_or_name\":\"com.android.settings\"}]}"
                            }
                        }]
                    }
                }]
            })
            .to_string();

            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
        });

        let mut cfg = ProviderConfig::new(ProviderKind::DeepSeek, "sk-ds-test", "deepseek-chat");
        cfg.base_url = Some(format!("http://{addr}/v1/chat/completions"));
        let provider = DeepSeekProvider::new(&cfg).unwrap();
        assert!(!provider.supports_vision());

        let res = provider
            .complete("Sistem", &[Message::UserText("Ayarları aç".to_string())], &all_tool_definitions())
            .await
            .unwrap();

        server.await.unwrap();
        assert_eq!(res.reasoning_content.as_deref(), Some("Önce uygulamayı aç."));
        assert_eq!(res.tool_calls.len(), 1);
        assert_eq!(res.tool_calls[0].name, "batch_actions");
        assert_eq!(res.usage, TokenUsage::default());
    }

    #[test]
    fn parses_usage_and_defaults_to_zero() {
        let with_usage = json!({
            "choices": [{
                "message": { "role": "assistant", "content": "Bitti" }
            }],
            "usage": {
                "prompt_tokens": 980,
                "completion_tokens": 45
            }
        });
        let parsed = DeepSeekProvider::parse_response_body(&with_usage).unwrap();
        assert_eq!(
            parsed.usage,
            TokenUsage {
                input_tokens: 980,
                output_tokens: 45
            }
        );

        let missing = json!({
            "choices": [{
                "message": { "role": "assistant", "content": "Ok" }
            }]
        });
        assert_eq!(
            DeepSeekProvider::parse_response_body(&missing).unwrap().usage,
            TokenUsage::default()
        );
    }
}
