use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::config::{OpenAiCompatConfig, ProviderId};
use crate::translator::{lang_display_name, ProviderKind, TranslateRequest, TranslatorProvider};

pub struct OpenAiCompatProvider {
    http: reqwest::Client,
    api_key: String,
    config: OpenAiCompatConfig,
}

#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: Vec<ChatMessage<'a>>,
    temperature: f32,
    stream: bool,
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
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
    pub fn new(http: reqwest::Client, api_key: String, config: OpenAiCompatConfig) -> Self {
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

    async fn translate(&self, req: TranslateRequest, cancel: CancellationToken) -> Result<String> {
        let url = self.endpoint();
        let sys_prompt = self.build_system_prompt(&req);
        let body = ChatCompletionRequest {
            model: self.config.model.trim(),
            messages: vec![
                ChatMessage {
                    role: "system",
                    content: &sys_prompt,
                },
                ChatMessage {
                    role: "user",
                    content: &req.text,
                },
            ],
            temperature: self.config.temperature,
            stream: false,
        };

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
        let sys_prompt = self.build_system_prompt(&req);
        let body = ChatCompletionRequest {
            model: self.config.model.trim(),
            messages: vec![
                ChatMessage {
                    role: "system",
                    content: &sys_prompt,
                },
                ChatMessage {
                    role: "user",
                    content: &req.text,
                },
            ],
            temperature: self.config.temperature,
            stream: true,
        };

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
        let mut buffer = String::new();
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
            buffer.push_str(&String::from_utf8_lossy(&bytes));

            while let Some(newline_pos) = buffer.find('\n') {
                let line = buffer[..newline_pos].trim().to_string();
                buffer.drain(..=newline_pos);

                if line.is_empty() || !line.starts_with("data:") {
                    continue;
                }
                let data = line.trim_start_matches("data:").trim();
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
