use serde::{Deserialize, Serialize};

pub const DEFAULT_MAX_STEPS: usize = 12;
pub const MIN_MAX_STEPS: usize = 1;
pub const MAX_MAX_STEPS: usize = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Gemini,
    DeepSeek,
}

impl ProviderKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProviderKind::Gemini => "gemini",
            ProviderKind::DeepSeek => "deepseek",
        }
    }
}

fn default_max_steps() -> usize {
    DEFAULT_MAX_STEPS
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub provider: ProviderKind,
    pub api_key: String,
    pub model_id: String,
    #[serde(default = "default_max_steps")]
    pub max_steps: usize,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub installed_apps: Vec<(String, String)>,
    #[serde(default)]
    pub stockfish_path: Option<String>,
    #[serde(default)]
    pub data_dir: Option<String>,
}

impl ProviderConfig {
    pub fn new(provider: ProviderKind, api_key: impl Into<String>, model_id: impl Into<String>) -> Self {
        Self {
            provider,
            api_key: api_key.into(),
            model_id: model_id.into(),
            max_steps: DEFAULT_MAX_STEPS,
            base_url: None,
            installed_apps: Vec::new(),
            stockfish_path: None,
            data_dir: None,
        }
    }

    pub fn normalized_max_steps(&self) -> usize {
        self.max_steps.clamp(MIN_MAX_STEPS, MAX_MAX_STEPS)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.api_key.trim().is_empty() {
            return Err(format!(
                "API anahtarı boş. Lütfen ayarlardan {} API anahtarınızı girin.",
                self.provider.as_str()
            ));
        }
        if self.model_id.trim().is_empty() {
            return Err(format!(
                "Model ID boş. Lütfen ayarlardan {} için bir Model ID girin.",
                self.provider.as_str()
            ));
        }
        Ok(())
    }

    /// Returns whether the configured model accepts vision (image) inputs.
    /// Gemini models generally support vision except embedding/aqa models.
    /// DeepSeek text models (e.g. deepseek-chat, deepseek-reasoner) do not;
    /// only explicit VL/vision models are treated as vision-capable.
    pub fn supports_vision(&self) -> bool {
        let model = self.model_id.trim().to_ascii_lowercase();
        match self.provider {
            ProviderKind::Gemini => {
                !model.contains("embedding") && !model.contains("aqa")
            }
            ProviderKind::DeepSeek => {
                model.contains("vl") || model.contains("vision")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rejects_empty_api_key_or_model() {
        let cfg = ProviderConfig::new(ProviderKind::Gemini, "   ", "gemini-2.5-flash-lite");
        assert!(cfg.validate().is_err());

        let cfg2 = ProviderConfig::new(ProviderKind::DeepSeek, "sk-test", "");
        assert!(cfg2.validate().is_err());

        let ok = ProviderConfig::new(ProviderKind::DeepSeek, "sk-test", "deepseek-chat");
        assert!(ok.validate().is_ok());
    }

    #[test]
    fn vision_support_detection() {
        assert!(ProviderConfig::new(ProviderKind::Gemini, "k", "gemini-2.5-flash-lite").supports_vision());
        assert!(ProviderConfig::new(ProviderKind::Gemini, "k", "gemini-3.5-flash-lite").supports_vision());
        assert!(!ProviderConfig::new(ProviderKind::Gemini, "k", "text-embedding-004").supports_vision());
        assert!(!ProviderConfig::new(ProviderKind::Gemini, "k", "aqa").supports_vision());

        assert!(!ProviderConfig::new(ProviderKind::DeepSeek, "k", "deepseek-chat").supports_vision());
        assert!(!ProviderConfig::new(ProviderKind::DeepSeek, "k", "deepseek-reasoner").supports_vision());
        assert!(ProviderConfig::new(ProviderKind::DeepSeek, "k", "deepseek-vl2").supports_vision());
        assert!(ProviderConfig::new(ProviderKind::DeepSeek, "k", "deepseek-vision").supports_vision());
    }

    #[test]
    fn max_steps_clamping_and_serde() {
        let json = r#"{"provider":"deepseek","api_key":"sk-1","model_id":"deepseek-chat"}"#;
        let cfg: ProviderConfig = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.provider, ProviderKind::DeepSeek);
        assert_eq!(cfg.normalized_max_steps(), DEFAULT_MAX_STEPS);

        let low = ProviderConfig { max_steps: 0, ..cfg.clone() };
        assert_eq!(low.normalized_max_steps(), MIN_MAX_STEPS);

        let high = ProviderConfig { max_steps: 999, ..cfg };
        assert_eq!(high.normalized_max_steps(), MAX_MAX_STEPS);
    }

    #[test]
    fn installed_apps_serde_defaults_empty_and_parses_pairs() {
        let bare = r#"{"provider":"gemini","api_key":"k","model_id":"gemini-2.5-flash-lite"}"#;
        let cfg_bare: ProviderConfig = serde_json::from_str(bare).unwrap();
        assert!(cfg_bare.installed_apps.is_empty());
        assert!(cfg_bare.stockfish_path.is_none());
        assert!(cfg_bare.data_dir.is_none());

        let with_apps = r#"{
            "provider":"gemini",
            "api_key":"k",
            "model_id":"gemini-2.5-flash-lite",
            "installed_apps":[["Garanti BBVA","com.garanti.cepsubes"],["e-Devlet","tr.gov.turkiye.edevlet.kapisi"]],
            "stockfish_path":"/data/app/lib/arm64/libstockfish.so",
            "data_dir":"/data/user/0/com.rustdive.app/files"
        }"#;
        let cfg_apps: ProviderConfig = serde_json::from_str(with_apps).unwrap();
        assert_eq!(cfg_apps.installed_apps.len(), 2);
        assert_eq!(
            cfg_apps.installed_apps[0],
            ("Garanti BBVA".to_string(), "com.garanti.cepsubes".to_string())
        );
        assert_eq!(
            cfg_apps.stockfish_path.as_deref(),
            Some("/data/app/lib/arm64/libstockfish.so")
        );
        assert_eq!(
            cfg_apps.data_dir.as_deref(),
            Some("/data/user/0/com.rustdive.app/files")
        );
    }
}
