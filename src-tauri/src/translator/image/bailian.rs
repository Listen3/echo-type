use anyhow::{anyhow, ensure, Context, Result};
use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;

use crate::config::{BailianImageConfig, ImageTranslateProviderId, OpenAiProfileId, SecretKind, SecretStore};
use crate::translator::image::{
    enhance, prepare_upload_image, restore_translated_image, ImageTranslateRequest, ImageTranslateResponse,
    ImageTranslationProvider, MAX_DOWNLOAD_BYTES,
};

static UPLOAD_SEQ: AtomicU64 = AtomicU64::new(1);
static POLICY_CACHE: LazyLock<Mutex<HashMap<[u8; 32], CachedPolicy>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Clone)]
struct CachedPolicy {
    policy: PolicyData,
    expires_at: Instant,
}

pub fn resolve_bailian_image_api_key(
    draft: Option<&str>,
    secrets: &SecretStore,
) -> Option<(String, bool)> {
    if let Some(key) = draft.map(str::trim).filter(|k| !k.is_empty()) {
        return Some((key.to_string(), false));
    }
    if let Some(key) = secrets
        .get(SecretKind::ImageTranslateApiKey(ImageTranslateProviderId::Bailian))
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
    {
        return Some((key, false));
    }
    if let Some(key) = secrets
        .get(SecretKind::OpenAiApiKey(OpenAiProfileId::Bailian))
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
    {
        return Some((key, true));
    }
    None
}

const INVALID_WORKSPACE: &str = "请填写有效的 Workspace ID 或百炼官方 HTTPS 地址";
const BEIJING: &str = "dashscope.aliyuncs.com";
const SINGAPORE: &str = "dashscope-intl.aliyuncs.com";

fn valid_workspace_id(id: &str) -> bool {
    let Some(suffix) = id.strip_prefix("llm-").or_else(|| id.strip_prefix("ws-")) else {
        return false;
    };
    id.len() <= 63
        && !suffix.is_empty()
        && !suffix.starts_with('-')
        && !suffix.ends_with('-')
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

// Keep only the validated host. Never interpolate the original URL into a request.
fn official_host(raw: &str) -> Result<String> {
    ensure!(
        raw.is_ascii()
            && !raw.contains(['\\', '?', '#'])
            && !raw
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control()),
        INVALID_WORKSPACE
    );
    let url = reqwest::Url::parse(raw).map_err(|_| anyhow!(INVALID_WORKSPACE))?;
    let host = url.host_str().ok_or_else(|| anyhow!(INVALID_WORKSPACE))?;
    let authority = raw
        .split_once("://")
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("https"))
        .and_then(|(_, rest)| rest.split('/').next());
    ensure!(
        url.scheme() == "https"
            && url.port().is_none()
            && authority.is_some_and(|s| s
                .strip_suffix(":443")
                .unwrap_or(s)
                .eq_ignore_ascii_case(host)),
        INVALID_WORKSPACE
    );
    let workspace = host
        .strip_suffix(".cn-beijing.maas.aliyuncs.com")
        .or_else(|| host.strip_suffix(".ap-southeast-1.maas.aliyuncs.com"));
    ensure!(
        matches!(host, BEIJING | SINGAPORE) || workspace.is_some_and(valid_workspace_id),
        INVALID_WORKSPACE
    );
    Ok(host.to_owned())
}

pub(crate) fn resolve_bailian_endpoints(
    cfg: &BailianImageConfig,
    bailian_text_base_url: &str,
) -> Result<(String, String)> {
    let (region, default_host) = match cfg.region.trim() {
        "ap-southeast-1" => ("ap-southeast-1", SINGAPORE),
        _ => ("cn-beijing", BEIJING),
    };
    let ws = cfg.workspace_id.trim();
    let host = if ws.is_empty() {
        let base = bailian_text_base_url.trim();
        // A custom text proxy must never be used as an image endpoint.
        if reqwest::Url::parse(base).ok().is_some_and(|url| {
            url.host_str()
                .is_some_and(|host| host.ends_with(".maas.aliyuncs.com"))
        }) {
            official_host(base)?
        } else {
            default_host.to_owned()
        }
    } else if valid_workspace_id(ws) {
        format!("{ws}.{region}.maas.aliyuncs.com")
    } else {
        official_host(ws)?
    };
    Ok((
        format!("https://{default_host}/api/v1/uploads"),
        format!("https://{host}/api/v1/services/aigc/image2image/image-synthesis"),
    ))
}

// Only the two authenticated API calls use this client. Object storage and
// image downloads use the normal client and never receive the Bearer token.
static AUTH_HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| {
    let builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8));
    #[cfg(test)]
    let builder = builder.no_proxy();
    builder.build().expect("failed to build Bailian API client")
});

fn normalize_image_lang(code: &str, default: &str) -> String {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return default.to_string();
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "auto" => "auto".to_string(),
        "zh" | "zh-cn" | "zh-hans" => "zh".to_string(),
        "zh-tw" | "zh_tw" | "zh-hant" => "zh-tw".to_string(),
        "en" | "en-us" | "en-gb" => "en".to_string(),
        other => other.to_string(),
    }
}

fn next_temp_filename(ext: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = UPLOAD_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("echotype-{}-{}.{}", nanos, seq, ext)
}

fn friendly_bailian_error(status: u16, code: Option<&str>, message: Option<&str>) -> String {
    let code_str = code.unwrap_or("").trim();
    let msg_str = message.unwrap_or("").trim();
    let lower_code = code_str.to_ascii_lowercase();
    let lower_msg = msg_str.to_ascii_lowercase();

    if status == 401
        || lower_code.contains("invalidapikey")
        || lower_code.contains("unauthorized")
        || lower_msg.contains("incorrect api key")
    {
        return "百炼 API Key 无效或未授权，请检查设置".to_string();
    }
    if status == 403 || lower_code.contains("accessdenied") || lower_code.contains("forbidden") {
        if !msg_str.is_empty() {
            return format!("百炼账号无权限或空间受限：{}", truncate_brief(msg_str));
        }
        return "百炼账号无权限访问该模型或业务空间".to_string();
    }
    if status == 429 || lower_code.contains("throttl") || lower_code.contains("ratelimit") {
        return "图片翻译请求过于频繁，请稍后再试".to_string();
    }
    if lower_code.contains("arrearage") || lower_msg.contains("overdue") {
        return "百炼账号余额不足或已欠费".to_string();
    }
    if lower_code.contains("invalidparameter")
        || lower_code.contains("datainspection")
        || lower_msg.contains("aspect")
        || lower_msg.contains("dimension")
    {
        if !msg_str.is_empty() {
            return format!("图片参数不受支持：{}", truncate_brief(msg_str));
        }
        return "图片尺寸、格式或内容不符合接口要求".to_string();
    }
    if !msg_str.is_empty() {
        return format!("图片翻译失败：{}", truncate_brief(msg_str));
    }
    if !code_str.is_empty() {
        return format!("图片翻译失败（{}）", code_str);
    }
    format!("图片翻译服务异常（HTTP {}）", status)
}

fn truncate_brief(raw: &str) -> String {
    let mut out = String::new();
    for (i, ch) in raw.chars().enumerate() {
        if i >= 90 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

#[derive(Deserialize)]
struct PolicyEnvelope {
    data: Option<PolicyData>,
    code: Option<String>,
    message: Option<String>,
}

#[derive(Clone, Deserialize)]
struct PolicyData {
    upload_host: String,
    upload_dir: String,
    oss_access_key_id: String,
    signature: String,
    policy: String,
    #[serde(default)]
    x_oss_object_acl: String,
    #[serde(default)]
    x_oss_forbid_overwrite: String,
    #[serde(default)]
    expire_in_seconds: Option<u64>,
}

enum OssUploadOutcome {
    Uploaded(String),
    ExpiredOrForbidden(anyhow::Error),
}

#[derive(Serialize)]
struct SynthesisRequest<'a> {
    model: &'a str,
    input: SynthesisInput<'a>,
}

#[derive(Serialize)]
struct SynthesisInput<'a> {
    image_url: &'a str,
    source_lang: &'a str,
    target_lang: &'a str,
}

#[derive(Deserialize)]
struct SynthesisResponse {
    code: Option<String>,
    message: Option<String>,
    output: Option<SynthesisOutput>,
}

#[derive(Deserialize)]
struct SynthesisOutput {
    task_status: Option<String>,
    image_url: Option<String>,
    code: Option<String>,
    message: Option<String>,
}

pub struct BailianImageProvider {
    http: reqwest::Client,
    api_key: String,
    model: String,
    uploads_url: String,
    synthesis_url: String,
    enhance_small_text: bool,
}

impl BailianImageProvider {
    pub fn new(
        http: reqwest::Client,
        api_key: String,
        config: &BailianImageConfig,
        bailian_text_base_url: &str,
    ) -> Result<Self> {
        let (uploads_url, synthesis_url) =
            resolve_bailian_endpoints(config, bailian_text_base_url)?;
        let model = config.model.trim();
        let model = if model.is_empty() {
            "qwen-mt-image-2.0".to_string()
        } else {
            model.to_string()
        };
        Ok(Self {
            http,
            api_key: api_key.trim().to_string(),
            model,
            uploads_url,
            synthesis_url,
            enhance_small_text: config.enhance_small_text,
        })
    }

    #[cfg(test)]
    pub(crate) fn with_endpoints(
        http: reqwest::Client,
        api_key: String,
        model: String,
        uploads_url: String,
        synthesis_url: String,
    ) -> Self {
        Self {
            http,
            api_key: api_key.trim().to_string(),
            model,
            uploads_url,
            synthesis_url,
            enhance_small_text: true,
        }
    }

    async fn get_upload_policy(&self, cancel: &CancellationToken) -> Result<PolicyData> {
        let fut = AUTH_HTTP
            .get(&self.uploads_url)
            .query(&[("action", "getPolicy"), ("model", self.model.as_str())])
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .send();

        let resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(anyhow!("截图翻译已取消")),
            res = fut => res.context("连接百炼上传凭证接口失败")?,
        };
        let status = resp.status().as_u16();
        let body = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(anyhow!("截图翻译已取消")),
            res = resp.text() => res.context("读取百炼上传凭证响应失败")?,
        };
        let parsed = serde_json::from_str::<PolicyEnvelope>(&body);
        if status < 200 || status >= 300 {
            let (code, msg) = match parsed {
                Ok(env) => (env.code, env.message),
                Err(_) => (None, Some(body)),
            };
            return Err(anyhow!(friendly_bailian_error(
                status,
                code.as_deref(),
                msg.as_deref()
            )));
        }
        let env = parsed.context("解析百炼上传凭证失败")?;
        if let Some(data) = env.data {
            ensure!(
                !data.upload_host.trim().is_empty()
                    && !data.oss_access_key_id.trim().is_empty()
                    && !data.signature.trim().is_empty()
                    && !data.policy.trim().is_empty(),
                "百炼上传凭证字段不完整"
            );
            return Ok(data);
        }
        Err(anyhow!(friendly_bailian_error(
            status,
            env.code.as_deref(),
            env.message.as_deref()
        )))
    }

    fn policy_cache_key(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(self.uploads_url.as_bytes());
        hasher.update([0u8]);
        hasher.update(self.model.as_bytes());
        hasher.update([0u8]);
        hasher.update(self.api_key.as_bytes());
        hasher.finalize().into()
    }

    fn compute_policy_ttl(policy: &PolicyData) -> Duration {
        let secs = policy
            .expire_in_seconds
            .map(|s| s.saturating_sub(30).clamp(30, 270))
            .unwrap_or(240);
        Duration::from_secs(secs)
    }

    async fn get_cached_or_fetch_policy(
        &self,
        force_refresh: bool,
        cancel: &CancellationToken,
    ) -> Result<(PolicyData, bool)> {
        let key = self.policy_cache_key();
        if !force_refresh {
            let mut cache = POLICY_CACHE.lock().expect("policy cache lock");
            let now = Instant::now();
            if let Some(entry) = cache.get(&key) {
                if entry.expires_at > now {
                    return Ok((entry.policy.clone(), true));
                }
            }
            cache.remove(&key);
        }

        let policy = self.get_upload_policy(cancel).await?;
        let ttl = Self::compute_policy_ttl(&policy);
        let now = Instant::now();
        let mut cache = POLICY_CACHE.lock().expect("policy cache lock");
        if cache.len() >= 16 {
            cache.retain(|_, v| v.expires_at > now);
        }
        cache.insert(
            key,
            CachedPolicy {
                policy: policy.clone(),
                expires_at: now + ttl,
            },
        );
        Ok((policy, false))
    }

    pub async fn warmup_policy(&self) -> Result<()> {
        if self.api_key.trim().is_empty() || self.model.trim().is_empty() {
            return Ok(());
        }
        let cancel = CancellationToken::new();
        let _ = self.get_cached_or_fetch_policy(false, &cancel).await?;
        Ok(())
    }

    async fn try_upload_temp_image(
        &self,
        policy: &PolicyData,
        bytes: &[u8],
        ext: &str,
        mime: &str,
        cancel: &CancellationToken,
    ) -> Result<OssUploadOutcome> {
        let filename = next_temp_filename(ext);
        let dir = policy.upload_dir.trim_matches('/');
        let key = if dir.is_empty() {
            filename.clone()
        } else {
            format!("{}/{}", dir, filename)
        };
        let forbid_overwrite = if policy.x_oss_forbid_overwrite.trim().is_empty() {
            "true".to_string()
        } else {
            policy.x_oss_forbid_overwrite.clone()
        };

        let mut form = Form::new()
            .text("OSSAccessKeyId", policy.oss_access_key_id.clone())
            .text("Signature", policy.signature.clone())
            .text("policy", policy.policy.clone())
            .text("x-oss-forbid-overwrite", forbid_overwrite)
            .text("key", key.clone())
            .text("success_action_status", "200");

        if !policy.x_oss_object_acl.trim().is_empty() {
            form = form.text("x-oss-object-acl", policy.x_oss_object_acl.clone());
        }

        let file_part = Part::bytes(bytes.to_vec())
            .file_name(format!("shot.{}", ext))
            .mime_str(mime)
            .context("构建图片表单失败")?;
        // OSS PostObject requires the `file` field to appear last in the multipart form.
        form = form.part("file", file_part);

        let fut = self.http.post(&policy.upload_host).multipart(form).send();
        let resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(anyhow!("截图翻译已取消")),
            res = fut => res.context("上传截图到百炼临时存储失败")?,
        };
        let status = resp.status().as_u16();
        if status < 200 || status >= 300 {
            let err_text = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(anyhow!("截图翻译已取消")),
                res = resp.text() => res.unwrap_or_default(),
            };
            let err = anyhow!(friendly_bailian_error(status, None, Some(&err_text)));
            if status == 403 {
                return Ok(OssUploadOutcome::ExpiredOrForbidden(err));
            }
            return Err(err);
        }

        Ok(OssUploadOutcome::Uploaded(format!("oss://{}", key)))
    }

    async fn upload_with_cached_policy(
        &self,
        bytes: &[u8],
        ext: &str,
        mime: &str,
        cancel: &CancellationToken,
    ) -> Result<String> {
        let (policy, from_cache) = self.get_cached_or_fetch_policy(false, cancel).await?;
        match self
            .try_upload_temp_image(&policy, bytes, ext, mime, cancel)
            .await?
        {
            OssUploadOutcome::Uploaded(url) => Ok(url),
            OssUploadOutcome::ExpiredOrForbidden(err) => {
                if !from_cache {
                    return Err(err);
                }
                let (fresh_policy, _) = self.get_cached_or_fetch_policy(true, cancel).await?;
                match self
                    .try_upload_temp_image(&fresh_policy, bytes, ext, mime, cancel)
                    .await?
                {
                    OssUploadOutcome::Uploaded(url) => Ok(url),
                    OssUploadOutcome::ExpiredOrForbidden(retry_err) => Err(retry_err),
                }
            }
        }
    }

    async fn invoke_synthesis(
        &self,
        oss_url: &str,
        source_lang: &str,
        target_lang: &str,
        cancel: &CancellationToken,
    ) -> Result<String> {
        let body = SynthesisRequest {
            model: &self.model,
            input: SynthesisInput {
                image_url: oss_url,
                source_lang,
                target_lang,
            },
        };

        let fut = AUTH_HTTP
            .post(&self.synthesis_url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .header("X-DashScope-OssResourceResolve", "enable")
            .json(&body)
            .send();

        let resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(anyhow!("截图翻译已取消")),
            res = fut => res.context("连接百炼图片翻译接口失败")?,
        };
        let status = resp.status().as_u16();
        let text = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(anyhow!("截图翻译已取消")),
            res = resp.text() => res.context("读取百炼图片翻译响应失败")?,
        };

        let parsed = serde_json::from_str::<SynthesisResponse>(&text);
        if status < 200 || status >= 300 {
            let (code, msg) = match parsed {
                Ok(r) => (r.code, r.message),
                Err(_) => (None, Some(text)),
            };
            return Err(anyhow!(friendly_bailian_error(
                status,
                code.as_deref(),
                msg.as_deref()
            )));
        }

        let res = parsed.context("解析百炼图片翻译响应失败")?;
        if let Some(code) = res.code.as_deref().filter(|c| !c.trim().is_empty()) {
            return Err(anyhow!(friendly_bailian_error(
                status,
                Some(code),
                res.message.as_deref()
            )));
        }
        let output = res.output.ok_or_else(|| anyhow!("百炼未返回图片翻译结果"))?;
        if output.task_status.as_deref() == Some("FAILED") {
            return Err(anyhow!(friendly_bailian_error(
                status,
                output.code.as_deref(),
                output.message.as_deref()
            )));
        }
        let image_url = output
            .image_url
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
            .ok_or_else(|| anyhow!("百炼未返回译图地址"))?;
        ensure!(
            image_url.starts_with("http://") || image_url.starts_with("https://"),
            "百炼返回的译图地址格式无效"
        );
        Ok(image_url)
    }

    async fn download_result(&self, url: &str, cancel: &CancellationToken) -> Result<Vec<u8>> {
        let fut = self.http.get(url).send();
        let resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(anyhow!("截图翻译已取消")),
            res = fut => res.context("下载云端译图失败")?,
        };
        let status = resp.status().as_u16();
        if status < 200 || status >= 300 {
            return Err(anyhow!("下载云端译图失败（HTTP {}）", status));
        }
        if let Some(len) = resp.content_length() {
            ensure!(
                len as usize <= MAX_DOWNLOAD_BYTES,
                "云端译图体积过大"
            );
        }

        let mut stream = resp.bytes_stream();
        let mut out = Vec::new();
        loop {
            let chunk = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(anyhow!("截图翻译已取消")),
                next = stream.next() => next,
            };
            let Some(chunk) = chunk else { break };
            let bytes = chunk.context("读取云端译图数据失败")?;
            ensure!(
                out.len() + bytes.len() <= MAX_DOWNLOAD_BYTES,
                "云端译图体积过大"
            );
            out.extend_from_slice(&bytes);
        }
        ensure!(!out.is_empty(), "云端返回空图片");
        Ok(out)
    }
}

#[async_trait]
impl ImageTranslationProvider for BailianImageProvider {
    fn id(&self) -> ImageTranslateProviderId {
        ImageTranslateProviderId::Bailian
    }

    fn display_name(&self) -> &'static str {
        "阿里云百炼"
    }

    async fn translate_image(
        &self,
        req: ImageTranslateRequest,
        cancel: CancellationToken,
    ) -> Result<ImageTranslateResponse> {
        ensure!(!self.api_key.trim().is_empty(), "请先配置阿里云百炼 API Key");
        ensure!(!self.model.trim().is_empty(), "请先配置图片翻译模型名称");
        if cancel.is_cancelled() {
            return Err(anyhow!("截图翻译已取消"));
        }

        let source_image = req.image;
        let dst_lang = normalize_image_lang(&req.target_lang, "zh");
        let enhance = self.enhance_small_text;
        let reflow = enhance && dst_lang == "en";
        let (upload, source) = tokio::task::spawn_blocking(move || -> Result<_> {
            let upload = prepare_upload_image(&source_image)?;
            let meta = &upload.meta;
            let source = if reflow && source_image.dimensions() == (meta.orig_w, meta.orig_h) {
                enhance::source_lines(&source_image)
            } else {
                Vec::new()
            };
            Ok((upload, source))
        })
        .await
        .map_err(|e| anyhow!("图片预处理失败：{}", e))??;
        if cancel.is_cancelled() {
            return Err(anyhow!("截图翻译已取消"));
        }

        let oss_url = self
            .upload_with_cached_policy(&upload.bytes, upload.ext, upload.mime, &cancel)
            .await?;
        drop(upload.bytes);
        let src_lang = normalize_image_lang(&req.source_lang, "auto");
        let result_url = self
            .invoke_synthesis(&oss_url, &src_lang, &dst_lang, &cancel)
            .await?;
        let raw_result = self.download_result(&result_url, &cancel).await?;
        if cancel.is_cancelled() {
            return Err(anyhow!("截图翻译已取消"));
        }

        tokio::task::spawn_blocking(move || {
            restore_translated_image(raw_result, &upload.meta, enhance.then_some(source.as_slice()))
        })
        .await
        .map_err(|e| anyhow!("译图还原失败：{}", e))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translator::image::build_synthetic_test_image;
    use image::{ExtendedColorType, ImageEncoder, Rgba, RgbaImage};
    use serde_json::json;
    use tokio::io::AsyncWriteExt;
    use super::super::read_http_request;

    #[test]
    fn resolve_endpoints_handles_workspace_reuse_and_regions() {
        let mut cfg = BailianImageConfig::default();
        let (up, syn) =
            resolve_bailian_endpoints(&cfg, "https://dashscope.aliyuncs.com/compatible-mode/v1")
                .unwrap();
        assert_eq!(up, "https://dashscope.aliyuncs.com/api/v1/uploads");
        assert_eq!(
            syn,
            "https://dashscope.aliyuncs.com/api/v1/services/aigc/image2image/image-synthesis"
        );

        // Reuse Bailian text Workspace domain automatically when explicit workspace_id is empty
        let (_, syn_reused) = resolve_bailian_endpoints(
            &cfg,
            "https://llm-ws99.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
        )
        .unwrap();
        assert_eq!(
            syn_reused,
            "https://llm-ws99.cn-beijing.maas.aliyuncs.com/api/v1/services/aigc/image2image/image-synthesis"
        );

        // Explicit workspace_id overrides Bailian text domain
        cfg.workspace_id = "llm-custom".into();
        let (_, syn_explicit) = resolve_bailian_endpoints(
            &cfg,
            "https://llm-ws99.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
        )
        .unwrap();
        assert_eq!(
            syn_explicit,
            "https://llm-custom.cn-beijing.maas.aliyuncs.com/api/v1/services/aigc/image2image/image-synthesis"
        );

        // Only the validated host is reused from a full URL.
        cfg.workspace_id = "https://llm-full.ap-southeast-1.maas.aliyuncs.com/extra".into();
        cfg.region = "ap-southeast-1".into();
        let (up_sg, syn_sg) = resolve_bailian_endpoints(&cfg, "").unwrap();
        assert_eq!(up_sg, "https://dashscope-intl.aliyuncs.com/api/v1/uploads");
        assert_eq!(
            syn_sg,
            "https://llm-full.ap-southeast-1.maas.aliyuncs.com/api/v1/services/aigc/image2image/image-synthesis"
        );
    }

    #[test]
    fn accepts_official_https_addresses_and_workspace_ids() {
        for (value, host) in [
            (" ws-123 ", "ws-123.cn-beijing.maas.aliyuncs.com"),
            (
                "https://DASHSCOPE.aliyuncs.com:443/compatible-mode/v1",
                BEIJING,
            ),
            ("https://dashscope-intl.aliyuncs.com/", SINGAPORE),
        ] {
            let cfg = BailianImageConfig {
                workspace_id: value.into(),
                ..Default::default()
            };
            let (_, url) = resolve_bailian_endpoints(&cfg, "").unwrap();
            assert_eq!(
                url,
                format!("https://{host}/api/v1/services/aigc/image2image/image-synthesis")
            );
        }
    }

    #[test]
    fn rejects_invalid_workspaces_before_creating_a_provider() {
        for value in [
            "llm-",
            "llm-a-",
            "ws-a.example.org/",
            "llm-x@other.invalid",
            "llm-x#y",
            "https://example.org",
            "http://dashscope.aliyuncs.com",
            "https://dashscope.aliyuncs.com.evil.invalid",
            "https://user@dashscope.aliyuncs.com",
            "https://dashscope.aliyuncs.com:8443",
            "https://dashscope.aliyuncs.com?token=secret",
            "https://dashscope.aliyuncs.com#x",
            "https://dashscope.\naliyuncs.com",
            "https://%64ashscope.aliyuncs.com",
            "https://llm-x.extra.cn-beijing.maas.aliyuncs.com",
            "https://llm-x.unknown.maas.aliyuncs.com",
            "https://example.cn-beijing.maas.aliyuncs.com",
        ] {
            let cfg = BailianImageConfig {
                workspace_id: value.into(),
                ..Default::default()
            };
            let result = BailianImageProvider::new(AUTH_HTTP.clone(), "fake".into(), &cfg, "");
            assert_eq!(result.err().unwrap().to_string(), INVALID_WORKSPACE);
        }
    }

    #[test]
    fn validates_reused_text_workspace_and_ignores_custom_text_proxies() {
        let cfg = BailianImageConfig::default();
        for url in [
            "http://llm-x.cn-beijing.maas.aliyuncs.com",
            "https://llm-x.cn-beijing.maas.aliyuncs.com:8443",
            "https://user@llm-x.cn-beijing.maas.aliyuncs.com",
        ] {
            assert!(resolve_bailian_endpoints(&cfg, url).is_err());
        }
        let (_, url) = resolve_bailian_endpoints(&cfg, "https://proxy.example.org").unwrap();
        assert!(url.starts_with("https://dashscope.aliyuncs.com/"));
    }

    #[tokio::test]
    async fn authenticated_requests_do_not_follow_redirects() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut sock).await;
            sock.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /other\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        });
        let response = AUTH_HTTP.get(url).bearer_auth("fake").send().await.unwrap();
        assert_eq!(response.status(), 307);
        server.await.unwrap();
    }

    #[test]
    fn api_key_resolution_prefers_draft_then_dedicated_then_reuses_bailian() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = SecretStore::new(
            #[cfg(target_os = "macos")]
            dir.path().join("secrets.json"),
        );

        #[cfg(target_os = "macos")]
        {
            assert!(resolve_bailian_image_api_key(None, &secrets).is_none());
            secrets
                .set(SecretKind::OpenAiApiKey(OpenAiProfileId::Bailian), "sk-text-reuse")
                .unwrap();
            assert_eq!(
                resolve_bailian_image_api_key(None, &secrets),
                Some(("sk-text-reuse".into(), true))
            );
            secrets
                .set(
                    SecretKind::ImageTranslateApiKey(ImageTranslateProviderId::Bailian),
                    "sk-img-dedicated",
                )
                .unwrap();
            assert_eq!(
                resolve_bailian_image_api_key(None, &secrets),
                Some(("sk-img-dedicated".into(), false))
            );
            assert_eq!(
                resolve_bailian_image_api_key(Some(" sk-draft "), &secrets),
                Some(("sk-draft".into(), false))
            );
        }
        #[cfg(not(target_os = "macos"))]
        {
            // Draft priority check avoids mutating the host Windows credential manager.
            let _ = dir;
            assert_eq!(
                resolve_bailian_image_api_key(Some(" sk-draft "), &secrets),
                Some(("sk-draft".into(), false))
            );
        }
    }

    #[tokio::test]
    async fn full_mock_round_trip_uploads_oss_temp_calls_synthesis_and_restores_crop() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let base_for_server = base.clone();

        // Build a synthetic JPEG to act as the translated image returned by OSS download
        let mut out_jpeg = Vec::new();
        let out_canvas =
            image::DynamicImage::ImageRgba8(RgbaImage::from_pixel(440, 49, Rgba([200, 230, 200, 255])))
                .into_rgb8();
        image::codecs::jpeg::JpegEncoder::new(&mut out_jpeg)
            .write_image(
                out_canvas.as_raw(),
                out_canvas.width(),
                out_canvas.height(),
                ExtendedColorType::Rgb8,
            )
            .unwrap();

        let server = tokio::spawn(async move {
            // 1. getPolicy
            let (mut s1, _) = listener.accept().await.unwrap();
            let (line1, hdr1, _) = read_http_request(&mut s1).await;
            assert!(line1.starts_with("GET /api/v1/uploads?action=getPolicy&model=qwen-mt-image-2.0"));
            assert!(hdr1.to_ascii_lowercase().contains("authorization: bearer sk-test"));
            let policy_json = json!({
                "data": {
                    "upload_host": format!("{}/oss-upload", base_for_server),
                    "upload_dir": "dashscope-instant/test/2026",
                    "oss_access_key_id": "ak-id",
                    "signature": "sig-val",
                    "policy": "pol-val",
                    "x_oss_object_acl": "private",
                    "x_oss_forbid_overwrite": "true"
                }
            })
            .to_string();
            let r1 = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                policy_json.len(),
                policy_json
            );
            s1.write_all(r1.as_bytes()).await.unwrap();
            drop(s1);

            // 2. OSS multipart POST
            let (mut s2, _) = listener.accept().await.unwrap();
            let (line2, _, body2) = read_http_request(&mut s2).await;
            assert!(line2.starts_with("POST /oss-upload "));
            let body2_lossy = String::from_utf8_lossy(&body2);
            let key_pos = body2_lossy.find("name=\"key\"").unwrap();
            let file_pos = body2_lossy.find("name=\"file\"").unwrap();
            assert!(key_pos < file_pos, "file field must be last in OSS PostObject");
            assert!(body2_lossy.contains("dashscope-instant/test/2026/echotype-"));
            let r2 = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
            s2.write_all(r2.as_bytes()).await.unwrap();
            drop(s2);

            // 3. image-synthesis
            let (mut s3, _) = listener.accept().await.unwrap();
            let (line3, hdr3, body3) = read_http_request(&mut s3).await;
            assert!(line3.starts_with("POST /api/v1/services/aigc/image2image/image-synthesis "));
            assert!(hdr3
                .to_ascii_lowercase()
                .contains("x-dashscope-ossresourceresolve: enable"));
            let parsed_req: serde_json::Value = serde_json::from_slice(&body3).unwrap();
            assert_eq!(parsed_req["model"], "qwen-mt-image-2.0");
            assert!(parsed_req["input"]["image_url"]
                .as_str()
                .unwrap()
                .starts_with("oss://dashscope-instant/test/2026/echotype-"));
            assert_eq!(parsed_req["input"]["source_lang"], "auto");
            assert_eq!(parsed_req["input"]["target_lang"], "zh");

            let syn_json = json!({
                "request_id": "req-1",
                "output": {
                    "image_url": format!("{}/result.jpg", base_for_server)
                }
            })
            .to_string();
            let r3 = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                syn_json.len(),
                syn_json
            );
            s3.write_all(r3.as_bytes()).await.unwrap();
            drop(s3);

            // 4. Download translated result
            let (mut s4, _) = listener.accept().await.unwrap();
            let (line4, _, _) = read_http_request(&mut s4).await;
            assert!(line4.starts_with("GET /result.jpg "));
            let hdr4 = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                out_jpeg.len()
            );
            s4.write_all(hdr4.as_bytes()).await.unwrap();
            s4.write_all(&out_jpeg).await.unwrap();
            drop(s4);
        });

        let provider = BailianImageProvider::with_endpoints(
            reqwest::Client::builder().no_proxy().build().unwrap(),
            "sk-test".into(),
            "qwen-mt-image-2.0".into(),
            format!("{}/api/v1/uploads", base),
            format!("{}/api/v1/services/aigc/image2image/image-synthesis", base),
        );
        // Narrow 440x21 strip triggers edge padding -> synthesis -> crop back to 440x21
        let narrow = RgbaImage::from_pixel(440, 21, Rgba([20, 20, 20, 255]));
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            provider.translate_image(
                ImageTranslateRequest {
                    image: narrow,
                    source_lang: "auto".into(),
                    target_lang: "zh".into(),
                },
                CancellationToken::new(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        server.await.unwrap();

        assert_eq!(result.mime, "image/png");
        let final_img = image::load_from_memory(&result.bytes).unwrap().to_rgba8();
        assert_eq!((final_img.width(), final_img.height()), (440, 21));
    }

    #[tokio::test]
    async fn api_errors_and_cancellation_return_clear_chinese_messages() {
        // Test pre-cancelled token
        let provider = BailianImageProvider::with_endpoints(
            reqwest::Client::builder().no_proxy().build().unwrap(),
            "sk-test".into(),
            "qwen-mt-image-2.0".into(),
            "http://127.0.0.1:1/uploads".into(),
            "http://127.0.0.1:1/syn".into(),
        );
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = provider
            .translate_image(
                ImageTranslateRequest {
                    image: build_synthetic_test_image(),
                    source_lang: "auto".into(),
                    target_lang: "zh".into(),
                },
                cancel,
            )
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "截图翻译已取消");

        // Test HTTP 401 InvalidApiKey on getPolicy
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let srv = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut sock).await;
            let body = r#"{"code":"InvalidApiKey","message":"Invalid API-key provided."}"#;
            let resp = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });
        let provider = BailianImageProvider::with_endpoints(
            reqwest::Client::builder().no_proxy().build().unwrap(),
            "sk-bad".into(),
            "qwen-mt-image-2.0".into(),
            format!("{}/uploads", base),
            format!("{}/syn", base),
        );
        let err = provider
            .translate_image(
                ImageTranslateRequest {
                    image: build_synthetic_test_image(),
                    source_lang: "auto".into(),
                    target_lang: "zh".into(),
                },
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        srv.await.unwrap();
        assert!(err.to_string().contains("API Key 无效"));

        assert!(friendly_bailian_error(429, Some("Throttling"), None).contains("过于频繁"));
        assert!(
            friendly_bailian_error(200, Some("InternalError"), Some("engine busy"))
                .contains("engine busy")
        );
    }

    #[tokio::test]
    async fn warmup_caches_policy_for_next_upload_and_retries_on_oss_403() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let base_for_server = base.clone();

        let server = tokio::spawn(async move {
            // 1. Initial getPolicy from warmup_policy -> returns sig-stale
            let (mut s1, _) = listener.accept().await.unwrap();
            let (line1, _, _) = read_http_request(&mut s1).await;
            assert!(line1.starts_with("GET /api/v1/uploads?action=getPolicy"));
            let policy1 = json!({
                "data": {
                    "upload_host": format!("{}/oss-upload", base_for_server),
                    "upload_dir": "dashscope-instant/cache-test",
                    "oss_access_key_id": "ak-stale",
                    "signature": "sig-stale",
                    "policy": "pol-stale",
                    "expire_in_seconds": 300
                }
            })
            .to_string();
            let r1 = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                policy1.len(),
                policy1
            );
            s1.write_all(r1.as_bytes()).await.unwrap();
            drop(s1);

            // 2. First upload reuses cached sig-stale without a second getPolicy; server simulates 403
            let (mut s2, _) = listener.accept().await.unwrap();
            let (line2, _, body2) = read_http_request(&mut s2).await;
            assert!(line2.starts_with("POST /oss-upload "));
            assert!(String::from_utf8_lossy(&body2).contains("sig-stale"));
            let r2 = "HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 7\r\n\r\nexpired";
            s2.write_all(r2.as_bytes()).await.unwrap();
            drop(s2);

            // 3. Automatic refresh getPolicy -> returns sig-fresh
            let (mut s3, _) = listener.accept().await.unwrap();
            let (line3, _, _) = read_http_request(&mut s3).await;
            assert!(line3.starts_with("GET /api/v1/uploads?action=getPolicy"));
            let policy2 = json!({
                "data": {
                    "upload_host": format!("{}/oss-upload", base_for_server),
                    "upload_dir": "dashscope-instant/cache-test",
                    "oss_access_key_id": "ak-fresh",
                    "signature": "sig-fresh",
                    "policy": "pol-fresh",
                    "expire_in_seconds": 300
                }
            })
            .to_string();
            let r3 = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                policy2.len(),
                policy2
            );
            s3.write_all(r3.as_bytes()).await.unwrap();
            drop(s3);

            // 4. Retried OSS upload with sig-fresh succeeds
            let (mut s4, _) = listener.accept().await.unwrap();
            let (line4, _, body4) = read_http_request(&mut s4).await;
            assert!(line4.starts_with("POST /oss-upload "));
            assert!(String::from_utf8_lossy(&body4).contains("sig-fresh"));
            let r4 = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
            s4.write_all(r4.as_bytes()).await.unwrap();
            drop(s4);
        });

        let provider = BailianImageProvider::with_endpoints(
            reqwest::Client::builder().no_proxy().build().unwrap(),
            "sk-cache-test".into(),
            "qwen-mt-image-2.0".into(),
            format!("{}/api/v1/uploads", base),
            format!("{}/api/v1/services/aigc/image2image/image-synthesis", base),
        );

        tokio::time::timeout(std::time::Duration::from_secs(10), provider.warmup_policy())
            .await
            .unwrap()
            .unwrap();

        let oss_url = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            provider.upload_with_cached_policy(
                b"fake-jpg",
                "jpg",
                "image/jpeg",
                &CancellationToken::new(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        server.await.unwrap();
        assert!(oss_url.starts_with("oss://dashscope-instant/cache-test/echotype-"));
        assert!(oss_url.ends_with(".jpg"));
    }
}
