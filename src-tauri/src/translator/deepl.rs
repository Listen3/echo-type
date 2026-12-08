use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::config::{DeepLConfig, ProviderId};
use crate::translator::{ProviderKind, TranslateRequest, TranslatorProvider};

pub struct DeepLProvider {
    http: reqwest::Client,
    api_key: String,
    config: DeepLConfig,
}

#[derive(Serialize)]
struct DeepLRequest<'a> {
    text: Vec<&'a str>,
    target_lang: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_lang: Option<&'a str>,
}

#[derive(Deserialize)]
struct DeepLResponse {
    translations: Vec<DeepLTranslation>,
}

#[derive(Deserialize)]
struct DeepLTranslation {
    text: String,
}

#[derive(Deserialize)]
struct DeepLError {
    message: Option<String>,
}

impl DeepLProvider {
    pub fn new(http: reqwest::Client, api_key: String, config: DeepLConfig) -> Self {
        Self {
            http,
            api_key,
            config,
        }
    }

    fn endpoint(&self) -> String {
        let custom = self.config.custom_endpoint.trim();
        if !custom.is_empty() {
            return custom.to_string();
        }
        if self.config.use_free_api || self.api_key.trim().ends_with(":fx") {
            "https://api-free.deepl.com/v2/translate".to_string()
        } else {
            "https://api.deepl.com/v2/translate".to_string()
        }
    }

    pub fn map_target_lang(code: &str) -> &'static str {
        match code.to_lowercase().as_str() {
            "zh" | "zh-cn" | "zh-hans" => "ZH-HANS",
            "zh-tw" | "zh-hant" => "ZH-HANT",
            "en" | "en-us" => "EN-US",
            "en-gb" => "EN-GB",
            "ja" => "JA",
            "ko" => "KO",
            "fr" => "FR",
            "de" => "DE",
            "es" => "ES",
            _ => "EN-US",
        }
    }

    pub fn map_source_lang(code: &str) -> Option<&'static str> {
        match code.to_lowercase().as_str() {
            "auto" | "" => None,
            "zh" | "zh-cn" | "zh-hans" | "zh-tw" | "zh-hant" => Some("ZH"),
            "en" | "en-us" | "en-gb" => Some("EN"),
            "ja" => Some("JA"),
            "ko" => Some("KO"),
            "fr" => Some("FR"),
            "de" => Some("DE"),
            "es" => Some("ES"),
            _ => None,
        }
    }
}

#[async_trait]
impl TranslatorProvider for DeepLProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Deepl
    }

    fn display_name(&self) -> &'static str {
        "DeepL"
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::FastMT
    }

    fn recommended_debounce_ms(&self) -> u64 {
        300
    }

    async fn translate(&self, req: TranslateRequest, cancel: CancellationToken) -> Result<String> {
        let url = self.endpoint();
        let target = Self::map_target_lang(&req.target_lang);
        let source = Self::map_source_lang(&req.source_lang);
        let body = DeepLRequest {
            text: vec![req.text.as_str()],
            target_lang: target,
            source_lang: source,
        };

        let fut = self
            .http
            .post(&url)
            .header(
                "Authorization",
                format!("DeepL-Auth-Key {}", self.api_key.trim()),
            )
            .json(&body)
            .send();

        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(anyhow!("翻译请求已取消")),
            res = fut => res.context("连接 DeepL 接口失败")?,
        };

        let status = resp.status();
        let text_body = tokio::select! {
            _ = cancel.cancelled() => return Err(anyhow!("翻译请求已取消")),
            res = resp.text() => res.context("读取 DeepL 响应失败")?,
        };

        if !status.is_success() {
            let msg = serde_json::from_str::<DeepLError>(&text_body)
                .ok()
                .and_then(|e| e.message)
                .unwrap_or_else(|| format!("HTTP {}", status));
            return Err(anyhow!("DeepL 错误 ({}): {}", status, msg));
        }

        let parsed: DeepLResponse =
            serde_json::from_str(&text_body).context("解析 DeepL 响应 JSON 失败")?;
        parsed
            .translations
            .into_iter()
            .next()
            .map(|t| t.text)
            .ok_or_else(|| anyhow!("DeepL 返回译文为空"))
    }
}
