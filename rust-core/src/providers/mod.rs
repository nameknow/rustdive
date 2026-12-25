pub mod deepseek;
pub mod gemini;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::config::{ProviderConfig, ProviderKind};
use crate::tools::ToolDefinition;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_signature: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    UiTree,
    UiTreeDiff,
    Screenshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageAttachment {
    pub mime_type: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResultMessage {
    pub call_id: String,
    pub name: String,
    pub output: String,
    pub image: Option<ImageAttachment>,
    pub artifact_kind: Option<ArtifactKind>,
    pub pruned: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    UserText(String),
    Assistant {
        text: Option<String>,
        reasoning_content: Option<String>,
        tool_calls: Vec<ToolCall>,
    },
    ToolResults(Vec<ToolResultMessage>),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug, Clone, Default)]
pub struct LlmResponse {
    pub text: Option<String>,
    pub reasoning_content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: TokenUsage,
}

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("Yapılandırma hatası: {0}")]
    Config(String),
    #[error("Ağ hatası: {0}")]
    Network(String),
    #[error("API hatası (HTTP {status}): {message}")]
    Api { status: u16, message: String },
    #[error("Yanıt ayrıştırma hatası: {0}")]
    Parse(String),
}

#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn model_id(&self) -> &str;
    fn supports_vision(&self) -> bool;

    async fn complete(
        &self,
        system_prompt: &str,
        messages: &[Message],
        tools: &[ToolDefinition],
    ) -> Result<LlmResponse, ProviderError>;
}

pub fn build_provider(config: &ProviderConfig) -> Result<Box<dyn LlmProvider>, ProviderError> {
    config.validate().map_err(ProviderError::Config)?;
    match config.provider {
        ProviderKind::Gemini => Ok(Box::new(gemini::GeminiProvider::new(config)?)),
        ProviderKind::DeepSeek => Ok(Box::new(deepseek::DeepSeekProvider::new(config)?)),
    }
}

pub(crate) fn map_http_error(status: u16, body: &str, provider_label: &str) -> ProviderError {
    let snippet: String = body.trim().chars().take(300).collect();
    let message = match status {
        401 | 403 => format!("{provider_label} API anahtarı geçersiz veya yetkisiz."),
        404 => format!("{provider_label} modeli veya uç noktası bulunamadı. Model ID'yi kontrol edin."),
        429 => format!("{provider_label} istek/kota limitine ulaşıldı (429). Kısa süre sonra tekrar deneyin."),
        500..=599 => format!("{provider_label} sunucu hatası ({status})."),
        _ if !snippet.is_empty() => snippet,
        _ => "Bilinmeyen API hatası.".to_string(),
    };
    ProviderError::Api { status, message }
}
