use std::time::Duration;

use async_trait::async_trait;
use reqwest::Client;
use serde_json::{json, Value};

use crate::config::ProviderConfig;
use crate::providers::{
    map_http_error, LlmProvider, LlmResponse, Message, ProviderError, TokenUsage, ToolCall,
};
use crate::tools::ToolDefinition;

const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";

pub struct GeminiProvider {
    client: Client,
    api_key: String,
    model_id: String,
    base_url: String,
    supports_vision: bool,
}

impl GeminiProvider {
    pub fn new(config: &ProviderConfig) -> Result<Self, ProviderError> {
        let client = Client::builder()
            .timeout(Duration::from_secs(45))
            .build()
            .map_err(|e| ProviderError::Network(e.to_string()))?;

        let base_url = config
            .base_url
            .as_deref()
            .unwrap_or(DEFAULT_GEMINI_BASE_URL)
            .trim_end_matches('/')
            .to_string();

        Ok(Self {
            client,
            api_key: config.api_key.trim().to_string(),
            model_id: config.model_id.trim().to_string(),
            base_url,
            supports_vision: config.supports_vision(),
        })
    }

    pub fn build_endpoint(&self) -> String {
        format!("{}/models/{}:generateContent", self.base_url, self.model_id)
    }

    pub fn build_request_body(
        system_prompt: &str,
        messages: &[Message],
        tools: &[ToolDefinition],
    ) -> Value {
        let mut contents: Vec<Value> = Vec::with_capacity(messages.len());

        for msg in messages {
            match msg {
                Message::UserText(text) => {
                    contents.push(json!({
                        "role": "user",
                        "parts": [{ "text": text }]
                    }));
                }
                Message::Assistant {
                    text,
                    tool_calls,
                    ..
                } => {
                    let mut parts: Vec<Value> = Vec::new();
                    if let Some(t) = text.as_deref().filter(|s| !s.is_empty()) {
                        parts.push(json!({ "text": t }));
                    }
                    for call in tool_calls {
                        let mut part = json!({
                            "functionCall": {
                                "name": call.name,
                                "args": if call.arguments.is_object() { call.arguments.clone() } else { json!({}) }
                            }
                        });
                        if let Some(sig) = &call.thought_signature {
                            part["thoughtSignature"] = Value::String(sig.clone());
                        }
                        parts.push(part);
                    }
                    if !parts.is_empty() {
                        contents.push(json!({
                            "role": "model",
                            "parts": parts
                        }));
                    }
                }
                Message::ToolResults(results) => {
                    let mut parts: Vec<Value> = Vec::new();
                    for res in results {
                        parts.push(json!({
                            "functionResponse": {
                                "name": res.name,
                                "response": {
                                    "result": res.output
                                }
                            }
                        }));
                        if let Some(img) = &res.image {
                            parts.push(json!({
                                "inlineData": {
                                    "mimeType": img.mime_type,
                                    "data": img.data_base64
                                }
                            }));
                        }
                    }
                    if !parts.is_empty() {
                        contents.push(json!({
                            "role": "user",
                            "parts": parts
                        }));
                    }
                }
            }
        }

        let declarations: Vec<Value> = tools
            .iter()
            .map(|t| {
                let has_properties = t
                    .parameters
                    .get("properties")
                    .and_then(Value::as_object)
                    .map(|m| !m.is_empty())
                    .unwrap_or(false);
                if has_properties {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters
                    })
                } else {
                    json!({
                        "name": t.name,
                        "description": t.description
                    })
                }
            })
            .collect();

        json!({
            "systemInstruction": {
                "parts": [{ "text": system_prompt }]
            },
            "contents": contents,
            "tools": [{
                "functionDeclarations": declarations
            }],
            "generationConfig": {
                "temperature": 0.2
            }
        })
    }

    pub fn parse_response_body(body: &Value) -> Result<LlmResponse, ProviderError> {
        let candidate = body
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .ok_or_else(|| {
                let err_msg = body
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Gemini yanıtında candidate bulunamadı.");
                ProviderError::Parse(err_msg.to_string())
            })?;

        let parts = candidate
            .get("content")
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let mut text_parts: Vec<String> = Vec::new();
        let mut tool_calls: Vec<ToolCall> = Vec::new();

        for (idx, part) in parts.iter().enumerate() {
            if let Some(t) = part.get("text").and_then(Value::as_str) {
                if !t.is_empty() && !part.get("thought").and_then(Value::as_bool).unwrap_or(false) {
                    text_parts.push(t.to_string());
                }
            }
            if let Some(fc) = part.get("functionCall") {
                let name = fc
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::Parse("Gemini functionCall 'name' eksik.".to_string()))?
                    .to_string();
                let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                let thought_signature = part
                    .get("thoughtSignature")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                tool_calls.push(ToolCall {
                    id: format!("gemini_call_{idx}_{name}"),
                    name,
                    arguments: args,
                    thought_signature,
                });
            }
        }

        let text = if text_parts.is_empty() {
            None
        } else {
            Some(text_parts.join("\n"))
        };

        let usage = body
            .get("usageMetadata")
            .map(|meta| TokenUsage {
                input_tokens: meta
                    .get("promptTokenCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                output_tokens: meta
                    .get("candidatesTokenCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            })
            .unwrap_or_default();

        Ok(LlmResponse {
            text,
            reasoning_content: None,
            tool_calls,
            usage,
        })
    }
}

#[async_trait]
impl LlmProvider for GeminiProvider {
    fn name(&self) -> &'static str {
        "gemini"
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
        let payload = Self::build_request_body(system_prompt, messages, tools);
        let resp = self
            .client
            .post(self.build_endpoint())
            .header("x-goog-api-key", &self.api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|e| ProviderError::Network(format!("Gemini bağlantı hatası: {e}")))?;

        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| ProviderError::Network(format!("Gemini yanıtı okunamadı: {e}")))?;

        if !(200..300).contains(&status) {
            return Err(map_http_error(status, &text, "Gemini"));
        }

        let json_val: Value = serde_json::from_str(&text)
            .map_err(|e| ProviderError::Parse(format!("Gemini JSON hatası: {e}")))?;
        Self::parse_response_body(&json_val)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProviderKind;
    use crate::providers::{ArtifactKind, ImageAttachment, ToolResultMessage};
    use crate::tools::all_tool_definitions;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn omits_parameters_for_zero_arg_tools() {
        let req = GeminiProvider::build_request_body(
            "sys",
            &[Message::UserText("test".to_string())],
            &all_tool_definitions(),
        );
        let decls = req["tools"][0]["functionDeclarations"].as_array().unwrap();
        let get_ui = decls.iter().find(|d| d["name"] == "get_ui_tree").unwrap();
        assert!(get_ui.get("parameters").is_none());
        let screenshot = decls.iter().find(|d| d["name"] == "take_screenshot").unwrap();
        assert!(screenshot.get("parameters").is_none());
        let tap = decls.iter().find(|d| d["name"] == "tap_id").unwrap();
        assert!(tap.get("parameters").is_some());
    }

    #[test]
    fn serializes_and_preserves_thought_signature_and_inline_image() {
        let messages = vec![
            Message::UserText("Komut: test".to_string()),
            Message::Assistant {
                text: None,
                reasoning_content: None,
                tool_calls: vec![ToolCall {
                    id: "c1".to_string(),
                    name: "take_screenshot".to_string(),
                    arguments: json!({}),
                    thought_signature: Some("sig-abc-123".to_string()),
                }],
            },
            Message::ToolResults(vec![ToolResultMessage {
                call_id: "c1".to_string(),
                name: "take_screenshot".to_string(),
                output: "Ekran görüntüsü alındı.".to_string(),
                image: Some(ImageAttachment {
                    mime_type: "image/jpeg".to_string(),
                    data_base64: "AAAA".to_string(),
                }),
                artifact_kind: Some(ArtifactKind::Screenshot),
                pruned: false,
            }]),
        ];

        let req = GeminiProvider::build_request_body("sys", &messages, &all_tool_definitions());
        assert_eq!(req["contents"][1]["parts"][0]["thoughtSignature"], "sig-abc-123");
        assert_eq!(req["contents"][2]["parts"][0]["functionResponse"]["name"], "take_screenshot");
        assert_eq!(req["contents"][2]["parts"][1]["inlineData"]["mimeType"], "image/jpeg");
        assert_eq!(req["contents"][2]["parts"][1]["inlineData"]["data"], "AAAA");
    }

    #[tokio::test]
    async fn mock_http_gemini_round_trip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 32_768];
            let n = socket.read(&mut buf).await.unwrap();
            let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(req_text.contains("/models/gemini-2.5-flash-lite:generateContent"));
            assert!(req_text.to_ascii_lowercase().contains("x-goog-api-key: secret-gem-key"));

            let body = json!({
                "candidates": [{
                    "content": {
                        "parts": [{
                            "functionCall": { "name": "open_app", "args": { "package_or_name": "com.android.settings" } },
                            "thoughtSignature": "ts-1"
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

        let mut cfg = ProviderConfig::new(ProviderKind::Gemini, "secret-gem-key", "gemini-2.5-flash-lite");
        cfg.base_url = Some(format!("http://{addr}"));
        let provider = GeminiProvider::new(&cfg).unwrap();

        let res = provider
            .complete("Sistem", &[Message::UserText("Ayarları aç".to_string())], &all_tool_definitions())
            .await
            .unwrap();

        server.await.unwrap();
        assert_eq!(res.tool_calls.len(), 1);
        assert_eq!(res.tool_calls[0].name, "open_app");
        assert_eq!(res.tool_calls[0].thought_signature.as_deref(), Some("ts-1"));
        assert_eq!(res.usage, TokenUsage::default());
    }

    #[test]
    fn parses_usage_metadata_and_defaults_to_zero() {
        let with_usage = json!({
            "candidates": [{
                "content": { "parts": [{ "text": "Tamamlandı." }] }
            }],
            "usageMetadata": {
                "promptTokenCount": 1200,
                "candidatesTokenCount": 140
            }
        });
        let parsed = GeminiProvider::parse_response_body(&with_usage).unwrap();
        assert_eq!(
            parsed.usage,
            TokenUsage {
                input_tokens: 1200,
                output_tokens: 140
            }
        );

        let missing = json!({
            "candidates": [{
                "content": { "parts": [{ "text": "Ok" }] }
            }]
        });
        assert_eq!(
            GeminiProvider::parse_response_body(&missing).unwrap().usage,
            TokenUsage::default()
        );
    }
}
