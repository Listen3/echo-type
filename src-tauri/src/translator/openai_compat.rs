use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use tokio_util::sync::CancellationToken;

use crate::config::{OpenAiProfileConfig, OpenAiProfileId, ProviderId};
use crate::translator::{lang_display_name, ProviderKind, TranslateRequest, TranslatorProvider};

pub struct OpenAiCompatProvider {
    http: reqwest::Client,
    api_key: String,
    config: OpenAiProfileConfig,
}

#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: Vec<ChatMessage<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    translation_options: Option<TranslationOptions<'a>>,
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'static str,
    content: Cow<'a, str>,
}

#[derive(Serialize)]
struct TranslationOptions<'a> {
    source_lang: &'a str,
    target_lang: &'a str,
}

#[derive(Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: Option<ChatMessageOut>,
}

#[derive(Deserialize)]
struct ChatMessageOut {
    content: Option<String>,
}

#[derive(Deserialize)]
struct StreamChunk {
    choices: Vec<StreamChoice>,
}

#[derive(Deserialize)]
struct StreamChoice {
    delta: Option<StreamDelta>,
}

#[derive(Deserialize)]
struct StreamDelta {
    content: Option<String>,
}

impl OpenAiCompatProvider {
    pub fn new(http: reqwest::Client, api_key: String, config: OpenAiProfileConfig) -> Self {
        Self {
            http,
            api_key,
            config,
        }
    }

    fn endpoint(&self) -> String {
        let base = self.config.base_url.trim().trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{}/chat/completions", base)
        }
    }

    fn build_system_prompt(&self, req: &TranslateRequest) -> String {
        let src = lang_display_name(&req.source_lang);
        let dst = lang_display_name(&req.target_lang);
        self.config
            .system_prompt
            .replace("{source}", src)
            .replace("{target}", dst)
    }

    fn request_body<'a>(
        &'a self,
        req: &'a TranslateRequest,
        stream: bool,
    ) -> Result<ChatCompletionRequest<'a>> {
        let model = self.config.model.trim();
        let normalized = model.to_ascii_lowercase();
        if normalized == "qwen-mt-uni" {
            anyhow::bail!(
                "qwen-mt-uni 是全模态文档翻译模型，不支持纯文本 /chat/completions 接口。请改用 qwen-mt-flash 或 qwen-mt-lite。"
            );
        }
        if is_image_translation_model(model) {
            anyhow::bail!(
                "{} 是图片翻译模型，不支持纯文本 /chat/completions 接口。请在设置中的「截图翻译」里使用，纯文本请改用 qwen-mt-flash 或 qwen-mt-lite。",
                model
            );
        }

        let user = ChatMessage {
            role: "user",
            content: Cow::Borrowed(&req.text),
        };
        let (messages, temperature, translation_options) = if normalized.starts_with("qwen-mt") {
            (
                vec![user],
                None,
                Some(TranslationOptions {
                    source_lang: qwen_mt_language(&req.source_lang),
                    target_lang: qwen_mt_language(&req.target_lang),
                }),
            )
        } else {
            let system = ChatMessage {
                role: "system",
                content: Cow::Owned(self.build_system_prompt(req)),
            };
            (vec![system, user], Some(self.config.temperature), None)
        };
        Ok(ChatCompletionRequest {
            model,
            messages,
            temperature,
            stream,
            translation_options,
        })
    }

    fn build_request_builder(&self, url: &str) -> reqwest::RequestBuilder {
        let mut builder = self
            .http
            .post(url)
            .header("Content-Type", "application/json");
        let key = self.api_key.trim();
        if !key.is_empty() {
            builder = builder.header("Authorization", format!("Bearer {}", key));
        }
        builder
    }
}

pub fn is_image_translation_model(model: &str) -> bool {
    model.trim().to_ascii_lowercase().starts_with("qwen-mt-image")
}

fn qwen_mt_language(code: &str) -> &str {
    match code.trim().to_ascii_lowercase().as_str() {
        "auto" => "auto",
        "zh" | "zh-cn" | "zh-hans" => "Chinese",
        "zh-tw" | "zh_tw" | "zh-hant" => "Traditional Chinese",
        "en" | "en-us" | "en-gb" => "English",
        "ja" => "Japanese",
        "ko" => "Korean",
        "fr" => "French",
        "de" => "German",
        "es" => "Spanish",
        _ => code.trim(),
    }
}

#[async_trait]
impl TranslatorProvider for OpenAiCompatProvider {
    fn id(&self) -> ProviderId {
        ProviderId::OpenAiCompat
    }

    fn display_name(&self) -> &'static str {
        "AI 兼容"
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::LlmOpenAiCompat
    }

    fn recommended_debounce_ms(&self) -> u64 {
        420
    }

    fn screenshot_concurrency(&self) -> usize {
        // Qwen-MT takes a single source text. Keep each paragraph independently verifiable.
        if self.config.model.trim().eq_ignore_ascii_case("qwen-mt-flash")
            && OpenAiProfileId::from_base_url(&self.config.base_url) == OpenAiProfileId::Bailian
        {
            8
        } else {
            4
        }
    }

    async fn translate(&self, req: TranslateRequest, cancel: CancellationToken) -> Result<String> {
        let url = self.endpoint();
        let body = self.request_body(&req, false)?;

        let fut = self.build_request_builder(&url).json(&body).send();
        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(anyhow!("翻译请求已取消")),
            res = fut => res.context("连接 AI 接口失败")?,
        };

        let status = resp.status();
        let text_body = tokio::select! {
            _ = cancel.cancelled() => return Err(anyhow!("翻译请求已取消")),
            res = resp.text() => res.context("读取 AI 响应失败")?,
        };

        if !status.is_success() {
            return Err(anyhow!("AI 接口错误 ({}): {}", status, text_body));
        }

        let parsed: ChatCompletionResponse =
            serde_json::from_str(&text_body).context("解析 AI 响应 JSON 失败")?;
        parsed
            .choices
            .into_iter()
            .next()
            .and_then(|c| c.message)
            .and_then(|m| m.content)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("AI 返回译文为空"))
    }

    async fn translate_stream(
        &self,
        req: TranslateRequest,
        on_chunk: Box<dyn Fn(String) + Send + Sync>,
        cancel: CancellationToken,
    ) -> Result<String> {
        if !self.config.stream {
            let full = self.translate(req, cancel).await?;
            on_chunk(full.clone());
            return Ok(full);
        }

        let url = self.endpoint();
        let body = self.request_body(&req, true)?;
        // Model Studio returns the entire translation so far for each Qwen-MT Plus chunk.
        let cumulative = body.model.to_ascii_lowercase().starts_with("qwen-mt-plus");

        let fut = self.build_request_builder(&url).json(&body).send();
        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(anyhow!("翻译请求已取消")),
            res = fut => res.context("连接 AI 流式接口失败")?,
        };

        let status = resp.status();
        if !status.is_success() {
            let err_body = resp.text().await.unwrap_or_default();
            return Err(anyhow!("AI 流式接口错误 ({}): {}", status, err_body));
        }

        let mut stream = resp.bytes_stream();
        let mut buffer = Vec::new();
        let mut accumulated = String::new();

        loop {
            let chunk_opt = tokio::select! {
                _ = cancel.cancelled() => return Err(anyhow!("翻译请求已取消")),
                next = stream.next() => next,
            };

            let Some(chunk_res) = chunk_opt else {
                break;
            };
            let bytes = chunk_res.context("读取 AI 流数据失败")?;
            buffer.extend_from_slice(&bytes);

            while let Some(newline_pos) = buffer.iter().position(|&byte| byte == b'\n') {
                let line: Vec<_> = buffer.drain(..=newline_pos).collect();
                let line = String::from_utf8_lossy(&line);
                let Some(data) = line.trim().strip_prefix("data:") else {
                    continue;
                };
                let data = data.trim();
                if data == "[DONE]" {
                    let final_text = accumulated.trim().to_string();
                    if final_text.is_empty() {
                        return Err(anyhow!("AI 流式返回译文为空"));
                    }
                    return Ok(final_text);
                }

                if let Ok(parsed) = serde_json::from_str::<StreamChunk>(data) {
                    if let Some(delta) = parsed
                        .choices
                        .into_iter()
                        .next()
                        .and_then(|c| c.delta)
                        .and_then(|d| d.content)
                    {
                        if !delta.is_empty() {
                            if cumulative {
                                accumulated.clear();
                            }
                            accumulated.push_str(&delta);
                            on_chunk(accumulated.clone());
                        }
                    }
                }
            }
        }

        let final_text = accumulated.trim().to_string();
        if final_text.is_empty() {
            Err(anyhow!("AI 流式返回译文为空"))
        } else {
            Ok(final_text)
        }
    }
}

pub fn models_endpoint(base_url: &str) -> Result<String> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(anyhow!("请先填写 Base URL"));
    }
    if let Some(prefix) = base.strip_suffix("/chat/completions") {
        Ok(format!("{}/models", prefix.trim_end_matches('/')))
    } else if base.ends_with("/models") {
        Ok(base.to_string())
    } else {
        Ok(format!("{}/models", base))
    }
}

fn extract_models_from_array(arr: &[serde_json::Value], out: &mut Vec<String>) {
    for item in arr {
        if let Some(id) = item
            .get("id")
            .and_then(|v| v.as_str())
            .or_else(|| item.get("name").and_then(|v| v.as_str()))
            .or_else(|| item.as_str())
        {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
}

pub fn parse_models_response(body: &str) -> Result<Vec<String>> {
    let val: serde_json::Value =
        serde_json::from_str(body).context("解析模型列表 JSON 失败")?;

    let mut raw_ids: Vec<String> = Vec::new();

    if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
        extract_models_from_array(arr, &mut raw_ids);
    } else if let Some(arr) = val.get("models").and_then(|v| v.as_array()) {
        extract_models_from_array(arr, &mut raw_ids);
    } else if let Some(arr) = val.as_array() {
        extract_models_from_array(arr, &mut raw_ids);
    }

    raw_ids.sort_by(|a, b| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    raw_ids.dedup();
    Ok(raw_ids)
}

pub async fn fetch_models(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
) -> Result<Vec<String>> {
    let url = models_endpoint(base_url)?;
    let mut req = http.get(&url).header("Accept", "application/json");
    let key = api_key.trim();
    if !key.is_empty() {
        req = req.header("Authorization", format!("Bearer {}", key));
    }

    let resp = req.send().await.context("连接模型列表接口失败")?;
    let status = resp.status();
    let body = resp.text().await.context("读取模型列表响应失败")?;
    if !status.is_success() {
        let brief: String = body.chars().take(180).collect();
        return Err(anyhow!("获取模型列表失败 ({}): {}", status, brief));
    }

    let models = parse_models_response(&body)?;
    if models.is_empty() {
        return Err(anyhow!("接口返回成功，但模型列表为空"));
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn provider(model: &str) -> OpenAiCompatProvider {
        OpenAiCompatProvider::new(
            reqwest::Client::new(),
            String::new(),
            OpenAiProfileConfig {
                base_url: "invalid-test-endpoint".into(),
                model: model.into(),
                ..OpenAiProfileConfig::default()
            },
        )
    }

    #[test]
    fn extra_screenshot_parallelism_is_limited_to_bailian_flash() {
        let mut p = provider("qwen-mt-flash");
        p.config.base_url = "https://dashscope.aliyuncs.com.example.org/v1".into();
        assert_eq!(p.screenshot_concurrency(), 4);
        p.config.base_url = "https://dashscope.aliyuncs.com/compatible-mode/v1".into();
        assert_eq!(p.screenshot_concurrency(), 8);
        p.config.model = "qwen-turbo".into();
        assert_eq!(p.screenshot_concurrency(), 4);
    }

    fn translation_request(source: &str, target: &str) -> TranslateRequest {
        TranslateRequest {
            text: "待翻译文本".into(),
            source_lang: source.into(),
            target_lang: target.into(),
        }
    }

    #[test]
    fn qwen_mt_flash_serializes_translation_options_for_both_request_modes() {
        let provider = provider("  qwen-mt-flash  ");
        for stream in [false, true] {
            let request = translation_request("auto", "en");
            let body =
                serde_json::to_value(provider.request_body(&request, stream).unwrap()).unwrap();
            assert_eq!(
                body,
                json!({
                    "model": "qwen-mt-flash",
                    "messages": [{ "role": "user", "content": "待翻译文本" }],
                    "stream": stream,
                    "translation_options": { "source_lang": "auto", "target_lang": "English" }
                })
            );
        }
        let request = translation_request(" zh ", "JA");
        let body = serde_json::to_value(provider.request_body(&request, false).unwrap()).unwrap();
        assert_eq!(
            body["translation_options"],
            json!({
                "source_lang": "Chinese", "target_lang": "Japanese"
            })
        );
    }

    #[test]
    fn standard_chat_keeps_system_prompt_and_temperature() {
        let provider = provider("qwen-turbo");
        let request = translation_request("zh", "en");
        let body = serde_json::to_value(provider.request_body(&request, true).unwrap()).unwrap();
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["role"], "user");
        assert!(body.get("temperature").is_some());
        assert!(body.get("translation_options").is_none());
    }

    #[tokio::test]
    async fn qwen_mt_uni_is_rejected_before_sending_either_request() {
        let provider = provider("  QWEN-MT-UNI ");
        let request = translation_request("auto", "en");
        let errors = [
            provider
                .translate(request.clone(), CancellationToken::new())
                .await
                .unwrap_err(),
            provider
                .translate_stream(request, Box::new(|_| {}), CancellationToken::new())
                .await
                .unwrap_err(),
        ];
        for error in errors {
            let message = error.to_string();
            assert!(message.contains("全模态文档翻译模型"));
            assert!(message.contains("/chat/completions"));
            assert!(message.contains("qwen-mt-flash") && message.contains("qwen-mt-lite"));
        }
    }

    #[tokio::test]
    async fn qwen_mt_image_models_are_isolated_from_text_chat_completions() {
        assert!(is_image_translation_model("qwen-mt-image"));
        assert!(is_image_translation_model(" qwen-mt-image-2.0 "));
        assert!(is_image_translation_model("QWEN-MT-IMAGE-2.0"));
        assert!(!is_image_translation_model("qwen-mt-flash"));
        assert!(!is_image_translation_model("qwen-mt-plus"));

        for model in ["qwen-mt-image", "  QWEN-MT-IMAGE-2.0 "] {
            let provider = provider(model);
            let request = translation_request("auto", "en");
            let errors = [
                provider
                    .translate(request.clone(), CancellationToken::new())
                    .await
                    .unwrap_err(),
                provider
                    .translate_stream(request, Box::new(|_| {}), CancellationToken::new())
                    .await
                    .unwrap_err(),
            ];
            for error in errors {
                let message = error.to_string();
                assert!(message.contains("图片翻译模型"));
                assert!(message.contains("/chat/completions"));
                assert!(message.contains("截图翻译"));
                assert!(message.contains("qwen-mt-flash"));
            }
        }
    }

    async fn mock_stream(
        model: &str,
        chunks: &[&str],
        source: &str,
    ) -> (String, Vec<String>, serde_json::Value) {
        use std::sync::{Arc, Mutex};
        let mut events = String::new();
        for chunk in chunks {
            let data = json!({"choices":[{"delta":{"content":chunk}}]});
            events.push_str(&format!("data: {data}\n\n"));
        }
        events.push_str("data: [DONE]\n\n");
        let (url, server) = crate::translator::tests::mock_endpoint("text/event-stream", events).await;
        let mut provider = provider(model);
        provider.http = reqwest::Client::builder().no_proxy().build().unwrap();
        provider.config.base_url = url;
        let provider: &dyn TranslatorProvider = &provider;
        let mut request = translation_request("en", "zh");
        request.text = source.into();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let received = seen.clone();
        let translation = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            provider.translate_checked(
                request,
                Some(Box::new(move |chunk| received.lock().unwrap().push(chunk))),
                CancellationToken::new(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let displayed = seen.lock().unwrap().clone();
        (translation, displayed, server.await.unwrap())
    }

    #[tokio::test]
    async fn qwen_mt_plus_stream_uses_cumulative_chunks() {
        let (text, seen, _) = mock_stream("qwen-mt-plus", &["你", "你好"], "Hello").await;
        assert_eq!(text, "你好");
        assert_eq!(seen, ["你", "你好"]);
    }

    #[tokio::test]
    async fn checked_stream_preserves_native_chat_and_mt_requests() {
        for (model, tail) in [
            ("custom-chat", ".99 美元"),
            ("qwen-mt-flash", ".99 美元"),
            ("qwen-mt-plus", "支付 19.99 美元"),
        ] {
            let (text, seen, body) = mock_stream(model, &["支付 19", tail], "Pay $19.99").await;
            assert_eq!(text, "支付 $19.99");
            assert_eq!(seen, ["支付 $19.99"]);
            assert_eq!(body["stream"], true);
            let messages = body["messages"].as_array().unwrap();
            assert_eq!(messages.last().unwrap(), &json!({"role":"user", "content":"Pay $19.99"}));
            if model == "custom-chat" {
                assert_eq!(messages[0]["role"], "system");
                assert!(body.get("translation_options").is_none());
            } else {
                assert_eq!(messages.len(), 1);
                assert_eq!(body["translation_options"]["target_lang"], "Chinese");
            }
        }
    }

    #[test]
    fn builds_models_endpoint_from_various_base_urls() {
        assert_eq!(
            models_endpoint("https://api.openai.com/v1").unwrap(),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            models_endpoint("https://api.deepseek.com/v1/").unwrap(),
            "https://api.deepseek.com/v1/models"
        );
        assert_eq!(
            models_endpoint("https://api.openai.com/v1/chat/completions").unwrap(),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            models_endpoint("http://127.0.0.1:11434/v1/models").unwrap(),
            "http://127.0.0.1:11434/v1/models"
        );
        assert!(models_endpoint("   ").is_err());
    }

    #[test]
    fn parses_and_deduplicates_openai_and_ollama_model_lists() {
        let openai_json =
            r#"{"data":[{"id":"gpt-4o-mini"},{"id":"DeepSeek-Chat"},{"id":"gpt-4o-mini"}]}"#;
        assert_eq!(
            parse_models_response(openai_json).unwrap(),
            vec!["DeepSeek-Chat", "gpt-4o-mini"]
        );

        let ollama_json = r#"{"models":[{"name":"qwen2.5:7b"},{"name":"llama3.2:3b"}]}"#;
        assert_eq!(
            parse_models_response(ollama_json).unwrap(),
            vec!["llama3.2:3b", "qwen2.5:7b"]
        );
    }
}
