use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::config::{ProviderId, TencentConfig};
use crate::translator::{ProviderKind, TranslateRequest, TranslatorProvider};

type HmacSha256 = Hmac<Sha256>;

const HOST: &str = "tmt.tencentcloudapi.com";
const ENDPOINT: &str = "https://tmt.tencentcloudapi.com";
const SERVICE: &str = "tmt";
const ACTION: &str = "TextTranslate";
const VERSION: &str = "2018-03-21";
const TENCENT_SAFE_CHUNK_CHARS: usize = 4500;

pub struct TencentProvider {
    http: reqwest::Client,
    secret_id: String,
    secret_key: String,
    config: TencentConfig,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct TencentRequest<'a> {
    source_text: &'a str,
    source: &'a str,
    target: &'a str,
    project_id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TencentResponseEnvelope {
    response: TencentResponseBody,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TencentResponseBody {
    target_text: Option<String>,
    error: Option<TencentError>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TencentError {
    code: String,
    message: String,
}

impl TencentProvider {
    pub fn new(
        http: reqwest::Client,
        secret_id: String,
        secret_key: String,
        config: TencentConfig,
    ) -> Self {
        Self {
            http,
            secret_id,
            secret_key,
            config,
        }
    }

    pub fn map_lang(code: &str) -> &'static str {
        match code.to_lowercase().as_str() {
            "auto" | "" => "auto",
            "zh" | "zh-cn" | "zh-hans" => "zh",
            "zh-tw" | "zh-hant" => "zh-TW",
            "en" | "en-us" | "en-gb" => "en",
            "ja" => "ja",
            "ko" => "ko",
            "fr" => "fr",
            "de" => "de",
            "es" => "es",
            _ => "en",
        }
    }

    fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
        let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
        mac.update(data);
        mac.finalize().into_bytes().to_vec()
    }

    fn sha256_hex(data: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(data);
        hex::encode(hasher.finalize())
    }

    /// Build TC3-HMAC-SHA256 Authorization header for a given payload and UTC timestamp.
    pub fn sign_tc3(
        secret_id: &str,
        secret_key: &str,
        payload: &str,
        timestamp: i64,
    ) -> Result<String> {
        let dt = DateTime::<Utc>::from_timestamp(timestamp, 0)
            .ok_or_else(|| anyhow!("Invalid timestamp"))?;
        let date = dt.format("%Y-%m-%d").to_string();

        let hashed_payload = Self::sha256_hex(payload.as_bytes());
        let action_lower = ACTION.to_ascii_lowercase();
        let canonical_headers = format!(
            "content-type:application/json; charset=utf-8\nhost:{HOST}\nx-tc-action:{action_lower}\n"
        );
        let signed_headers = "content-type;host;x-tc-action";
        let canonical_request = format!(
            "POST\n/\n\n{canonical_headers}\n{signed_headers}\n{hashed_payload}"
        );

        let credential_scope = format!("{date}/{SERVICE}/tc3_request");
        let hashed_canonical = Self::sha256_hex(canonical_request.as_bytes());
        let string_to_sign = format!(
            "TC3-HMAC-SHA256\n{timestamp}\n{credential_scope}\n{hashed_canonical}"
        );

        let secret_date = Self::hmac_sha256(format!("TC3{secret_key}").as_bytes(), date.as_bytes());
        let secret_service = Self::hmac_sha256(&secret_date, SERVICE.as_bytes());
        let secret_signing = Self::hmac_sha256(&secret_service, b"tc3_request");
        let signature = hex::encode(Self::hmac_sha256(&secret_signing, string_to_sign.as_bytes()));

        Ok(format!(
            "TC3-HMAC-SHA256 Credential={secret_id}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
        ))
    }
    async fn translate_single_chunk(
        &self,
        text: &str,
        source: &str,
        target: &str,
        cancel: &CancellationToken,
    ) -> Result<String> {
        let payload_struct = TencentRequest {
            source_text: text,
            source,
            target,
            project_id: self.config.project_id,
        };
        let payload = serde_json::to_string(&payload_struct)?;
        let timestamp = Utc::now().timestamp();
        let auth = Self::sign_tc3(
            self.secret_id.trim(),
            self.secret_key.trim(),
            &payload,
            timestamp,
        )?;
        let region = if self.config.region.trim().is_empty() {
            "ap-guangzhou"
        } else {
            self.config.region.trim()
        };

        let fut = self
            .http
            .post(ENDPOINT)
            .header("Authorization", auth)
            .header("Content-Type", "application/json; charset=utf-8")
            .header("Host", HOST)
            .header("X-TC-Action", ACTION)
            .header("X-TC-Timestamp", timestamp.to_string())
            .header("X-TC-Version", VERSION)
            .header("X-TC-Region", region)
            .body(payload)
            .send();

        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(anyhow!("翻译请求已取消")),
            res = fut => res.context("连接腾讯云 TMT 接口失败")?,
        };

        let status = resp.status();
        let text_body = tokio::select! {
            _ = cancel.cancelled() => return Err(anyhow!("翻译请求已取消")),
            res = resp.text() => res.context("读取腾讯翻译响应失败")?,
        };

        if !status.is_success() {
            return Err(anyhow!("腾讯翻译 HTTP 错误 ({}): {}", status, text_body));
        }

        let parsed: TencentResponseEnvelope =
            serde_json::from_str(&text_body).context("解析腾讯翻译响应 JSON 失败")?;
        if let Some(err) = parsed.response.error {
            return Err(anyhow!("腾讯翻译错误 [{}]: {}", err.code, err.message));
        }
        parsed
            .response
            .target_text
            .ok_or_else(|| anyhow!("腾讯翻译返回译文为空"))
    }
}

pub fn split_text_into_chunks(text: &str, max_chars: usize) -> Vec<String> {
    let limit = max_chars.max(1);
    if text.chars().count() <= limit {
        return vec![text.to_string()];
    }

    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;

    for line in text.split_inclusive('\n') {
        let line_chars = line.chars().count();
        if line_chars > limit {
            if !current.is_empty() {
                chunks.push(std::mem::take(&mut current));
                current_chars = 0;
            }
            let mut sub = String::new();
            let mut sub_chars = 0usize;
            for ch in line.chars() {
                if sub_chars >= limit {
                    chunks.push(std::mem::take(&mut sub));
                    sub_chars = 0;
                }
                sub.push(ch);
                sub_chars += 1;
            }
            if !sub.is_empty() {
                current = sub;
                current_chars = sub_chars;
            }
        } else if current_chars + line_chars > limit {
            chunks.push(std::mem::take(&mut current));
            current.push_str(line);
            current_chars = line_chars;
        } else {
            current.push_str(line);
            current_chars += line_chars;
        }
    }

    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[async_trait]
impl TranslatorProvider for TencentProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Tencent
    }

    fn display_name(&self) -> &'static str {
        "腾讯翻译"
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::FastMT
    }

    fn recommended_debounce_ms(&self) -> u64 {
        300
    }

    async fn translate(&self, req: TranslateRequest, cancel: CancellationToken) -> Result<String> {
        let source = Self::map_lang(&req.source_lang);
        let target = Self::map_lang(&req.target_lang);
        if req.text.chars().count() <= TENCENT_SAFE_CHUNK_CHARS {
            return self
                .translate_single_chunk(&req.text, source, target, &cancel)
                .await;
        }

        let chunks = split_text_into_chunks(&req.text, TENCENT_SAFE_CHUNK_CHARS);
        let mut out = String::with_capacity(req.text.len());
        for chunk in chunks {
            if cancel.is_cancelled() {
                return Err(anyhow!("翻译请求已取消"));
            }
            let translated = self
                .translate_single_chunk(&chunk, source, target, &cancel)
                .await?;
            out.push_str(&translated);
            if chunk.ends_with('\n') && !translated.ends_with('\n') {
                out.push('\n');
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tc3_signing_is_deterministic_and_formatted() {
        let payload = r#"{"SourceText":"hello","Source":"en","Target":"zh","ProjectId":0}"#;
        let auth1 = TencentProvider::sign_tc3("AKIDtest", "SECRETtest", payload, 1700000000).unwrap();
        let auth2 = TencentProvider::sign_tc3("AKIDtest", "SECRETtest", payload, 1700000000).unwrap();
        assert_eq!(auth1, auth2);
        assert!(auth1.starts_with("TC3-HMAC-SHA256 Credential=AKIDtest/2023-11-14/tmt/tc3_request, "));
        assert!(auth1.contains("SignedHeaders=content-type;host;x-tc-action, Signature="));
        let sig = auth1.split("Signature=").nth(1).unwrap();
        assert_eq!(sig.len(), 64);
    }

    #[test]
    fn split_text_into_chunks_preserves_content_and_respects_limit() {
        let short = "hello\nworld";
        assert_eq!(split_text_into_chunks(short, 100), vec!["hello\nworld"]);

        let multi = "aaaa\nbbbb\ncccc\ndddd\neeeeeeeeeeee";
        let chunks = split_text_into_chunks(multi, 10);
        assert!(chunks.len() >= 4);
        for c in &chunks {
            assert!(c.chars().count() <= 10, "chunk exceeded limit: {:?}", c);
        }
        assert_eq!(chunks.concat(), multi);
    }
}
