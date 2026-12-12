pub mod deepl;
pub mod image;
pub mod openai_compat;
mod protection;
pub(crate) use protection::{check_translation, needs_translation};
pub mod tencent;

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

use crate::config::{
    AppConfig, ConfigStore, OpenAiProfileConfig, OpenAiProfileId, ProviderId, SecretKind, SecretStore,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderKind {
    FastMT,
    LlmOpenAiCompat,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

    fn batch_size(&self) -> usize {
        1
    }

    fn screenshot_concurrency(&self) -> usize {
        4
    }

    // The caller groups only requests with the same language pair.
    async fn translate_batch(
        &self,
        mut requests: Vec<TranslateRequest>,
        cancel: CancellationToken,
    ) -> Result<Vec<String>> {
        anyhow::ensure!(requests.len() == 1, "此翻译渠道仅支持单条请求");
        Ok(vec![self.translate(requests.remove(0), cancel).await?])
    }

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
        store: &ConfigStore,
        secrets: &SecretStore,
    ) -> Result<Arc<dyn TranslatorProvider>> {
        if config.active_provider == ProviderId::OpenAiCompat {
            return store.with_current(|current| {
                let expected = &config.openai_compat;
                let active = &current.openai_compat;
                if current.active_provider != ProviderId::OpenAiCompat
                    || active.active_profile != expected.active_profile
                    || active.revision != expected.revision
                {
                    return Err(anyhow!("翻译配置已更新，请重试"));
                }
                self.build_provider_for(ProviderId::OpenAiCompat, current, secrets)
            });
        }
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
            ProviderId::OpenAiCompat => Ok(self.build_openai_provider(
                config.openai_compat.active_profile,
                config.openai_compat.active().clone(),
                None,
                secrets,
            )),
        }
    }

    pub fn build_openai_provider(
        &self,
        id: OpenAiProfileId,
        profile: OpenAiProfileConfig,
        draft_key: Option<&str>,
        secrets: &SecretStore,
    ) -> Arc<dyn TranslatorProvider> {
        Arc::new(openai_compat::OpenAiCompatProvider::new(
            self.http.clone(),
            openai_api_key(id, draft_key, secrets),
            profile,
        ))
    }

    pub fn http_client(&self) -> reqwest::Client {
        self.http.clone()
    }

    pub async fn list_openai_models(&self, base_url: &str, api_key: &str) -> Result<Vec<String>> {
        openai_compat::fetch_models(&self.http, base_url, api_key).await
    }
}

pub fn is_provider_configured(config: &AppConfig, secrets: &SecretStore) -> bool {
    let status = secrets.status();
    is_provider_configured_with(
        config.active_provider,
        config,
        status.has_deepl_key,
        status.has_tencent_id,
        status.has_tencent_key,
        status
            .openai_key_profiles
            .contains(&config.openai_compat.active_profile),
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
            let profile = config.openai_compat.active();
            let base = profile.base_url.trim().to_ascii_lowercase();
            let model = profile.model.trim();
            if base.is_empty() || model.is_empty() {
                return false;
            }
            let is_local = base.contains("127.0.0.1") || base.contains("localhost");
            has_openai || is_local
        }
    }
}

pub fn openai_api_key(id: OpenAiProfileId, draft: Option<&str>, secrets: &SecretStore) -> String {
    draft
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
        .or_else(|| secrets.get(SecretKind::OpenAiApiKey(id)))
        .unwrap_or_default()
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
        ProviderId::OpenAiCompat => extract_origin(&config.openai_compat.active().base_url),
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

    pub(super) async fn mock_endpoint(
        mime: &'static str,
        reply: String,
    ) -> (String, tokio::task::JoinHandle<serde_json::Value>) {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut length = 0;
            loop {
                let mut header = String::new();
                socket.read_line(&mut header).await.unwrap();
                if header == "\r\n" || header.is_empty() {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            socket.read_exact(&mut body).await.unwrap();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\r\n{reply}",
                reply.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            serde_json::from_slice(&body).unwrap()
        });
        (url, server)
    }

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

        cfg.openai_compat.active_profile = OpenAiProfileId::Ollama;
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
