use anyhow::{anyhow, bail, ensure, Context, Result};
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
    choices: Option<Vec<ChatChoice>>,
    error: Option<serde_json::Value>,
    usage: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: Option<ChatMessageOut>,
    delta: Option<ChatMessageOut>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct ChatMessageOut {
    content: Option<String>,
}

// Even a successful HTTP response can contain a provider error or truncated text.
fn parse_choice(data: &str) -> Result<Option<ChatChoice>> {
    let response: ChatCompletionResponse =
        serde_json::from_str(data).context("解析 AI 响应 JSON 失败")?;
    if let Some(error) = response.error {
        let message = error
            .get("message")
            .and_then(|v| v.as_str())
            .or_else(|| error.as_str())
            .unwrap_or("服务未能完成翻译");
        bail!(
            "AI 接口错误：{}",
            message.chars().take(180).collect::<String>()
        );
    }
    let Some(choices) = response.choices else {
        ensure!(response.usage.is_some(), "AI 响应缺少翻译结果");
        return Ok(None);
    };
    let choice = choices.into_iter().next();
    match choice.as_ref().and_then(|c| c.finish_reason.as_deref()) {
        None | Some("stop") => Ok(choice),
        Some("length") => bail!("AI 译文达到长度上限，结果不完整（length）"),
        Some("content_filter") => bail!("AI 译文被内容过滤，结果不完整（content_filter）"),
        Some(reason) => bail!("AI 翻译未正常结束（{reason}）"),
    }
}

async fn read_chat_stream<B: AsRef<[u8]>>(
    mut stream: impl futures_util::Stream<Item = reqwest::Result<B>> + Unpin,
    cumulative: bool,
    mut on_chunk: impl FnMut(String),
    cancel: CancellationToken,
) -> Result<String> {
    let mut pending = Vec::new();
    let mut text = String::new();
    'stream: loop {
        let chunk = tokio::select! {
            biased;
            _ = cancel.cancelled() => bail!("翻译请求已取消"),
            next = stream.next() => next.transpose().context("读取 AI 流数据失败")?,
        };
        // CR, LF and CRLF are all valid. Decode only complete lines, including
        // an unterminated final line at EOF, so packet boundaries can split UTF-8.
        let bytes = chunk.as_ref().map(AsRef::as_ref).unwrap_or(b"\n");
        for &byte in bytes {
            if !matches!(byte, b'\r' | b'\n') {
                pending.push(byte);
                continue;
            }
            if pending.is_empty() {
                continue;
            }
            let raw = std::mem::take(&mut pending);
            let line = std::str::from_utf8(&raw)
                .context("AI 流式响应不是有效的 UTF-8")?
                .trim();
            let data = match line.split_once(':') {
                Some(("data", data)) => data.trim(),
                Some(("event", event)) if event.trim() == "error" => bail!("AI 流式接口返回错误"),
                // Some gateways send a plain JSON error even for a streaming request.
                _ if line.starts_with('{') => {
                    parse_choice(line)?;
                    bail!("AI 接口未返回流式数据，请尝试关闭流式输出");
                }
                _ => continue,
            };
            if data == "[DONE]" {
                break 'stream;
            }
            if data.is_empty() {
                continue;
            }
            let Some(choice) = parse_choice(data)? else {
                continue;
            };
            if let Some(content) = choice
                .delta
                .and_then(|d| d.content)
                .filter(|s| !s.is_empty())
            {
                if cumulative {
                    text.clear();
                }
                text.push_str(&content);
                on_chunk(text.clone());
                ensure!(!cancel.is_cancelled(), "翻译请求已取消");
            }
            // The last delta may share the stop event. Some servers keep
            // the connection open indefinitely without sending [DONE].
            if choice.finish_reason.as_deref() == Some("stop") {
                break 'stream;
            }
        }
        if chunk.is_none() {
            bail!("AI 流式响应中断，未收到完整结束事件，请重试");
        }
    }
    let result = text.trim();
    ensure!(!result.is_empty(), "AI 流式返回译文为空");
    Ok(result.to_owned())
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
        let bytes = tokio::select! {
            _ = cancel.cancelled() => return Err(anyhow!("翻译请求已取消")),
            res = resp.bytes() => res.context("读取 AI 响应失败")?,
        };
        let text_body = std::str::from_utf8(&bytes).context("AI 响应不是有效的 UTF-8")?;

        if !status.is_success() {
            return Err(anyhow!("AI 接口错误 ({}): {}", status, text_body));
        }

        parse_choice(text_body)?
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
            let err_body = tokio::select! {
                _ = cancel.cancelled() => bail!("翻译请求已取消"),
                res = resp.text() => res.unwrap_or_default(),
            };
            return Err(anyhow!("AI 流式接口错误 ({}): {}", status, err_body));
        }

        read_chat_stream(resp.bytes_stream(), cumulative, on_chunk, cancel).await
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

    const FIRST: &str = r#"data: {"choices":[{"delta":{"content":"本周"},"finish_reason":null}]}"#;
    const LAST: &str = r#"data: {"choices":[{"delta":{"content":"五发布"}}]}"#;
    const LAST_STOP: &str =
        r#"data: {"choices":[{"delta":{"content":"五发布"},"finish_reason":"stop"}]}"#;
    const STOP: &str = r#"data: {"choices":[{"delta":{},"finish_reason":"stop"}]}"#;
    const DONE: &str = "data: [DONE]";

    #[tokio::test]
    async fn stream_accepts_done_or_stop_across_split_utf8_and_line_endings() {
        for newline in ["\n", "\r\n", "\r"] {
            for tail in [
                vec![LAST, DONE],
                vec![LAST, STOP],
                vec![LAST, STOP, r#"data: {"choices":[],"usage":{}}"#, DONE],
                vec![LAST_STOP],
            ] {
                let mut events = vec![
                    ": heartbeat",
                    "data: ",
                    r#"data: {"choices":[{"delta":{"role":"assistant"}}]}"#,
                    FIRST,
                    r#"data: {"usage":{"total_tokens":12}}"#,
                ];
                events.extend(tail);
                let bytes = events.join(&newline.repeat(2));
                let mut seen = Vec::new();
                let result = read_chat_stream(
                    futures_util::stream::iter(bytes.as_bytes().chunks(1).map(Ok)),
                    false,
                    |t| seen.push(t),
                    CancellationToken::new(),
                )
                .await
                .unwrap();
                assert_eq!(result, "本周五发布");
                assert_eq!(seen, ["本周", "本周五发布"]);
            }
        }
    }

    #[tokio::test]
    async fn stop_with_final_delta_finishes_even_if_connection_stays_open() {
        use futures_util::stream;
        let reply = [FIRST, LAST_STOP, ""].join("\n\n");
        let stream = stream::iter([Ok(reply.as_bytes())]).chain(stream::pending());
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            read_chat_stream(stream, false, |_| {}, CancellationToken::new()),
        )
        .await
        .expect("finish_reason=stop should not wait for EOF")
        .unwrap();
        assert_eq!(result, "本周五发布");
    }

    #[tokio::test]
    async fn stream_never_returns_a_partial_translation_as_success() {
        let error = r#"data: {"error":{"message":"capacity exhausted"}}"#;
        let length = r#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#;
        let filtered = r#"data: {"choices":[{"finish_reason":"content_filter"}]}"#;
        for (lines, expected) in [
            (vec![FIRST, error, DONE], "capacity exhausted"),
            (vec![error, DONE], "capacity exhausted"),
            (
                vec![r#"{"error":"capacity exhausted"}"#],
                "capacity exhausted",
            ),
            (vec![FIRST, "event: error", DONE], "错误"),
            (vec![FIRST, r#"data: {"choices":"#, DONE], "JSON"),
            (vec![FIRST, length, DONE], "length"),
            (vec![FIRST, filtered, DONE], "content_filter"),
            (vec![FIRST, ""], "中断"),
            (vec![FIRST, LAST], "中断"),
            (vec![DONE], "为空"),
        ] {
            let reply = lines.join("\n\n");
            let result = read_chat_stream(
                futures_util::stream::iter([Ok(reply.as_bytes())]),
                false,
                |_| {},
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
            assert!(result.to_string().contains(expected), "{reply}: {result}");
        }
    }

    #[tokio::test]
    async fn stream_rejects_invalid_utf8_instead_of_substituting_characters() {
        let mut bytes = [FIRST, LAST, DONE].join("\n\n").into_bytes();
        let index = bytes.iter().position(|b| !b.is_ascii()).unwrap();
        bytes[index] = 0xff;
        let result = read_chat_stream(
            futures_util::stream::iter([Ok(bytes)]),
            false,
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(result.to_string().contains("UTF-8"));
    }

    #[tokio::test]
    async fn cancellation_wins_over_done_in_the_same_chunk() {
        let reply = [FIRST, LAST, DONE, ""].join("\n\n");
        let cancel = CancellationToken::new();
        let mut seen = Vec::new();
        let error = read_chat_stream(
            futures_util::stream::iter([Ok(reply.as_bytes())]),
            false,
            |t| {
                seen.push(t);
                cancel.cancel();
            },
            cancel.clone(),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("已取消"));
        assert_eq!(seen, ["本周"]);
    }

    #[tokio::test]
    async fn non_streaming_checks_provider_errors_and_finish_reason() {
        for (response, expected) in [
            (json!({"error": "rate limited"}), "rate limited"),
            (
                json!({"choices":[{"message":{"content":"半句"},"finish_reason":"length"}]}),
                "length",
            ),
            (
                json!({"choices":[{"message":{"content":"半句"},"finish_reason":"content_filter"}]}),
                "content_filter",
            ),
            (
                json!({"choices":[{"message":{"content":"完整译文"},"finish_reason":"stop"}]}),
                "",
            ),
            (json!({"choices":[{"message":{"content":"完整译文"}}]}), ""),
        ] {
            let (url, server) =
                crate::translator::tests::mock_endpoint("application/json", response.to_string())
                    .await;
            let mut p = provider("custom-chat");
            p.http = reqwest::Client::builder().no_proxy().build().unwrap();
            p.config.base_url = url;
            let result = p
                .translate(translation_request("en", "zh"), CancellationToken::new())
                .await;
            server.await.unwrap();
            if expected.is_empty() {
                assert_eq!(result.unwrap(), "完整译文");
            } else {
                assert!(result.unwrap_err().to_string().contains(expected));
            }
        }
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
