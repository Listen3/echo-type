pub mod deepl;
pub mod openai_compat;
pub mod tencent;

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

use crate::config::{AppConfig, ProviderId, SecretKind, SecretStore};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderKind {
    FastMT,
    LlmOpenAiCompat,
}

#[derive(Debug, Clone)]
pub struct TranslateRequest {
    pub text: String,
    pub source_lang: String,
    pub target_lang: String,
}

#[async_trait]
pub trait TranslatorProvider: Send + Sync {
    fn id(&self) -> ProviderId;
    fn display_name(&self) -> &'static str;
    fn kind(&self) -> ProviderKind;
    fn recommended_debounce_ms(&self) -> u64;

    async fn translate(&self, req: TranslateRequest, cancel: CancellationToken) -> Result<String>;

    async fn translate_stream(
        &self,
        req: TranslateRequest,
        on_chunk: Box<dyn Fn(String) + Send + Sync>,
        cancel: CancellationToken,
    ) -> Result<String> {
        let out = self.translate(req, cancel).await?;
        on_chunk(out.clone());
        Ok(out)
    }
}

pub struct TranslatorRouter {
    http: reqwest::Client,
    last_warmup: Mutex<Option<(String, Instant)>>,
}

impl TranslatorRouter {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            .tcp_nodelay(true)
            .pool_idle_timeout(Duration::from_secs(120))
            .pool_max_idle_per_host(4)
            .build()
            .expect("failed to build reqwest client");
        Self {
            http,
            last_warmup: Mutex::new(None),
        }
    }

    pub fn warmup_connection_async(self: &Arc<Self>, config: &AppConfig, secrets: &SecretStore) {
        let Some(origin) = warmup_origin_url(config, secrets) else {
            return;
        };
        let now = Instant::now();
        {
            let Ok(mut guard) = self.last_warmup.lock() else {
                return;
            };
            if let Some((ref last_origin, last_at)) = *guard {
                if *last_origin == origin && now.saturating_duration_since(last_at) < Duration::from_secs(90) {
                    return;
                }
            }
            *guard = Some((origin.clone(), now));
        }

        let http = self.http.clone();
        tauri::async_runtime::spawn(async move {
            let _ = http.head(&origin).timeout(Duration::from_secs(4)).send().await;
        });
    }

    pub fn build_provider(
        &self,
        config: &AppConfig,
        secrets: &SecretStore,
    ) -> Result<Arc<dyn TranslatorProvider>> {
        self.build_provider_for(config.active_provider, config, secrets)
    }

    pub fn build_provider_for(
        &self,
        provider_id: ProviderId,
        config: &AppConfig,
        secrets: &SecretStore,
    ) -> Result<Arc<dyn TranslatorProvider>> {
        match provider_id {
            ProviderId::Deepl => {
                let api_key = secrets
                    .get(SecretKind::DeeplApiKey)
                    .ok_or_else(|| anyhow!("请先在设置中配置 DeepL API Key"))?;
                Ok(Arc::new(deepl::DeepLProvider::new(
                    self.http.clone(),
                    api_key,
                    config.deepl.clone(),
                )))
            }
            ProviderId::Tencent => {
                let secret_id = secrets
                    .get(SecretKind::TencentSecretId)
                    .ok_or_else(|| anyhow!("请先在设置中配置腾讯云 SecretId"))?;
                let secret_key = secrets
                    .get(SecretKind::TencentSecretKey)
                    .ok_or_else(|| anyhow!("请先在设置中配置腾讯云 SecretKey"))?;
                Ok(Arc::new(tencent::TencentProvider::new(
                    self.http.clone(),
                    secret_id,
                    secret_key,
                    config.tencent.clone(),
                )))
            }
            ProviderId::OpenAiCompat => {
                let api_key = secrets.get(SecretKind::OpenAiApiKey).unwrap_or_default();
                Ok(Arc::new(openai_compat::OpenAiCompatProvider::new(
                    self.http.clone(),
                    api_key,
                    config.openai_compat.clone(),
                )))
            }
        }
    }

    pub async fn list_openai_models(
        &self,
        base_url: &str,
        api_key: &str,
    ) -> Result<Vec<String>> {
        openai_compat::fetch_models(&self.http, base_url, api_key).await
    }
}

pub fn is_provider_configured(config: &AppConfig, secrets: &SecretStore) -> bool {
    is_provider_configured_with(
        config.active_provider,
        config,
        secrets.get(SecretKind::DeeplApiKey).is_some(),
        secrets.get(SecretKind::TencentSecretId).is_some(),
        secrets.get(SecretKind::TencentSecretKey).is_some(),
        secrets.get(SecretKind::OpenAiApiKey).is_some(),
    )
}

pub fn is_provider_configured_with(
    provider: ProviderId,
    config: &AppConfig,
    has_deepl: bool,
    has_tencent_id: bool,
    has_tencent_key: bool,
    has_openai: bool,
) -> bool {
    match provider {
        ProviderId::Deepl => has_deepl,
        ProviderId::Tencent => has_tencent_id && has_tencent_key,
        ProviderId::OpenAiCompat => {
            let base = config.openai_compat.base_url.trim().to_ascii_lowercase();
            let model = config.openai_compat.model.trim();
            if base.is_empty() || model.is_empty() {
                return false;
            }
            let is_local = base.contains("127.0.0.1") || base.contains("localhost");
            has_openai || is_local
        }
    }
}

fn extract_origin(raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    let scheme_end = trimmed.find("://")?;
    let scheme = &trimmed[..scheme_end];
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let after_scheme = &trimmed[scheme_end + 3..];
    let authority_end = after_scheme
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    if authority.is_empty() {
        return None;
    }
    Some(format!("{}://{}/", scheme.to_ascii_lowercase(), authority))
}

pub fn warmup_origin_url(config: &AppConfig, secrets: &SecretStore) -> Option<String> {
    if !is_provider_configured(config, secrets) {
        return None;
    }
    match config.active_provider {
        ProviderId::Deepl => {
            let custom = config.deepl.custom_endpoint.trim();
            if !custom.is_empty() {
                return extract_origin(custom);
            }
            let api_key = secrets.get(SecretKind::DeeplApiKey).unwrap_or_default();
            if config.deepl.use_free_api || api_key.trim().ends_with(":fx") {
                Some("https://api-free.deepl.com/".to_string())
            } else {
                Some("https://api.deepl.com/".to_string())
            }
        }
        ProviderId::Tencent => Some("https://tmt.tencentcloudapi.com/".to_string()),
        ProviderId::OpenAiCompat => extract_origin(&config.openai_compat.base_url),
    }
}

pub fn lang_display_name(code: &str) -> &'static str {
    match code.to_lowercase().as_str() {
        "zh" | "zh-cn" | "zh-hans" => "Chinese (Simplified)",
        "zh-tw" | "zh-hant" => "Chinese (Traditional)",
        "en" | "en-us" | "en-gb" => "English",
        "ja" => "Japanese",
        "ko" => "Korean",
        "fr" => "French",
        "de" => "German",
        "es" => "Spanish",
        "auto" => "the detected language",
        _ => "the target language",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_configuration_check_handles_missing_keys_and_local_ollama() {
        let mut cfg = AppConfig::default();
        assert!(!is_provider_configured_with(
            ProviderId::Deepl,
            &cfg,
            false,
            false,
            false,
            false
        ));
        assert!(is_provider_configured_with(
            ProviderId::Deepl,
            &cfg,
            true,
            false,
            false,
            false
        ));
        assert!(!is_provider_configured_with(
            ProviderId::Tencent,
            &cfg,
            false,
            true,
            false,
            false
        ));
        assert!(is_provider_configured_with(
            ProviderId::Tencent,
            &cfg,
            false,
            true,
            true,
            false
        ));
        assert!(!is_provider_configured_with(
            ProviderId::OpenAiCompat,
            &cfg,
            false,
            false,
            false,
            false
        ));

        cfg.openai_compat.base_url = "http://127.0.0.1:11434/v1".to_string();
        assert!(is_provider_configured_with(
            ProviderId::OpenAiCompat,
            &cfg,
            false,
            false,
            false,
            false
        ));
    }
}
