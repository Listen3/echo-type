use super::{
    prepare_upload_image, restore_translated_image, ImageTranslateRequest, ImageTranslateResponse,
    ImageTranslationProvider, PaddingMeta, MAX_DOWNLOAD_BYTES,
};
use crate::config::ImageTranslateProviderId;
use anyhow::{anyhow, ensure, Context, Result};
use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const ENDPOINT: &str = "https://openapi.youdao.com/ocrtransapi/v2";

pub struct YoudaoImageProvider {
    pub http: reqwest::Client,
    pub app_id: String,
    pub secret: String,
    pub translate_option: u8,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Form<'a> {
    app_key: &'a str,
    from: &'a str,
    to: &'a str,
    q: String,
    #[serde(rename = "type")]
    file_type: u8,
    render: u8,
    translate_option: u8,
    sign_type: &'static str,
    salt: String,
    curtime: u64,
    sign: String,
}

fn language(code: &str) -> &str {
    match code {
        "zh" | "zh-CN" | "zh-Hans" => "zh-CHS",
        "zh-TW" | "zh-Hant" => "zh-CHT",
        _ => code,
    }
}

// q is ASCII Base64. The v3 signature uses it before form URL encoding.
fn sign(app_id: &str, q: &str, salt: &str, time: u64, secret: &str) -> String {
    let input = if q.len() > 20 {
        format!("{}{}{}", &q[..10], q.len(), &q[q.len() - 10..])
    } else {
        q.to_owned()
    };
    let mut hash = Sha256::new();
    hash.update(app_id);
    hash.update(input);
    hash.update(salt);
    hash.update(time.to_string());
    hash.update(secret);
    hex::encode(hash.finalize())
}

#[derive(Deserialize)]
struct Reply {
    #[serde(rename = "errorCode")]
    code: serde_json::Value,
    #[serde(default, alias = "renderImage", alias = "image")]
    render_image: Option<String>,
}

fn decode_reply(body: &[u8], meta: &PaddingMeta) -> Result<ImageTranslateResponse> {
    let reply: Reply = serde_json::from_slice(body).context("无法解析有道图片翻译响应")?;
    let code = match reply.code {
        serde_json::Value::String(value) => value.parse::<u32>().ok(),
        value => value.as_u64().and_then(|n| u32::try_from(n).ok()),
    }
    .context("有道返回的状态码无效")?;
    if code != 0 {
        let message = match code {
            108 => "应用 ID 无效",
            110 => "请在有道智云控制台为应用绑定图片翻译服务",
            202 => "签名校验失败，请检查应用 ID 和应用密钥",
            206 => "时间戳无效，请校准系统时钟",
            102 | 1003 | 5003 => "不支持该翻译语种",
            401 => "账户欠费，请检查有道智云余额",
            411 | 412 | 1411 | 5411 => "请求过于频繁，请稍后再试",
            1004 | 5004 => "图片过大，请缩小选区",
            1301 | 5301 => "无法识别文字，请重新框选",
            _ => "图片翻译失败",
        };
        return Err(anyhow!("有道：{message}（{code}）"));
    }
    let image = reply
        .render_image
        .filter(|s| !s.is_empty())
        .context("有道未返回译图，请检查选区内是否有可翻译的文字")?;
    let data = image
        .split_once(";base64,")
        .map_or(image.as_str(), |(_, data)| data);
    let bytes = STANDARD.decode(data.trim()).context("有道译图编码无效")?;
    restore_translated_image(bytes, meta, None)
}

impl YoudaoImageProvider {
    async fn request(
        &self,
        endpoint: &str,
        req: ImageTranslateRequest,
    ) -> Result<ImageTranslateResponse> {
        ensure!(self.translate_option <= 4, "无效的有道图片翻译模型");
        let upload =
            tokio::task::spawn_blocking(move || prepare_upload_image(&req.image)).await??;
        let q = STANDARD.encode(upload.bytes);
        ensure!(
            q.len() <= 5 * 1024 * 1024,
            "有道图片编码超过 5 MB，请缩小选区"
        );
        let salt = Uuid::new_v4().simple().to_string();
        let curtime = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let form = Form {
            app_key: &self.app_id,
            from: language(&req.source_lang),
            to: language(&req.target_lang),
            sign: sign(&self.app_id, &q, &salt, curtime, &self.secret),
            q,
            file_type: 1,
            render: 1,
            translate_option: self.translate_option,
            sign_type: "v3",
            salt,
            curtime,
        };
        let mut response = self
            .http
            .post(endpoint)
            .form(&form)
            .send()
            .await
            .context("连接有道图片翻译服务失败")?;
        drop(form);
        ensure!(
            response.status().is_success(),
            "有道图片翻译请求失败（HTTP {}）",
            response.status().as_u16()
        );
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.context("读取有道译图失败")? {
            ensure!(
                body.len() + chunk.len() <= MAX_DOWNLOAD_BYTES,
                "有道译图响应过大"
            );
            body.extend_from_slice(&chunk);
        }
        tokio::task::spawn_blocking(move || decode_reply(&body, &upload.meta)).await?
    }
}

#[async_trait]
impl ImageTranslationProvider for YoudaoImageProvider {
    fn id(&self) -> ImageTranslateProviderId {
        ImageTranslateProviderId::Youdao
    }

    fn display_name(&self) -> &'static str {
        "有道智云"
    }

    async fn translate_image(
        &self,
        req: ImageTranslateRequest,
        cancel: CancellationToken,
    ) -> Result<ImageTranslateResponse> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(anyhow!("截图翻译已取消")),
            result = self.request(ENDPOINT, req) => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{build_synthetic_test_image, compute_padding, read_http_request};
    use super::*;
    use std::collections::HashMap;
    use tokio::io::AsyncWriteExt;

    fn provider() -> YoudaoImageProvider {
        YoudaoImageProvider {
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            app_id: "app".into(),
            secret: "private-signing-key".into(),
            translate_option: 4,
        }
    }

    fn sample() -> ImageTranslateRequest {
        ImageTranslateRequest {
            image: build_synthetic_test_image(),
            source_lang: "auto".into(),
            target_lang: "zh".into(),
        }
    }

    #[test]
    fn v3_signs_unescaped_base64_before_form_encoding() {
        assert_eq!(
            sign("app", "abc", "salt", 1700000000, "secret"),
            "d34f0f4fd8437eb064d727af12f7652bba78d5f254279752002cfe47018290b5"
        );
        assert_eq!(
            sign(
                "app",
                "0123456789ABCDEFGHIJ+/==",
                "salt",
                1700000000,
                "secret"
            ),
            "ceea973e6ab1687ce67f833c6cc2325808d13f031f52b84213e37f5568628279"
        );
    }

    #[tokio::test]
    async fn posts_one_signed_selection_and_decodes_rendered_image() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/ocrtransapi/v2", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let (line, headers, body) = read_http_request(&mut socket).await;
            assert!(line.starts_with("POST /ocrtransapi/v2 "));
            assert!(headers.contains("application/x-www-form-urlencoded"));
            let body = String::from_utf8(body).unwrap();
            assert!(!body.contains("private-signing-key"));
            let url = reqwest::Url::parse(&format!("http://localhost/?{body}")).unwrap();
            let fields: HashMap<_, _> = url.query_pairs().into_owned().collect();
            for (key, expected) in [
                ("appKey", "app"),
                ("type", "1"),
                ("render", "1"),
                ("translateOption", "4"),
                ("from", "auto"),
                ("to", "zh-CHS"),
                ("signType", "v3"),
            ] {
                assert_eq!(fields[key], expected);
            }
            let q = &fields["q"];
            assert_eq!(
                fields["sign"],
                sign(
                    "app",
                    q,
                    &fields["salt"],
                    fields["curtime"].parse().unwrap(),
                    "private-signing-key"
                )
            );
            let decoded = image::load_from_memory(&STANDARD.decode(q).unwrap()).unwrap();
            assert_eq!(decoded.width(), 120);
            let reply = serde_json::json!({"errorCode":"0", "render_image":q}).to_string();
            let http = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            socket.write_all(http.as_bytes()).await.unwrap();
        });
        let out = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            provider().request(&endpoint, sample()),
        )
        .await
        .unwrap()
        .unwrap();
        server.await.unwrap();
        assert_eq!(out.mime, "image/png");
        assert_eq!(
            image::load_from_memory(&out.bytes).unwrap().into_rgba8(),
            build_synthetic_test_image()
        );
    }

    #[test]
    fn handles_errors_and_missing_render_without_echoing_service_data() {
        let meta = compute_padding(120, 40).unwrap();
        let err = decode_reply(br#"{"errorCode":202,"message":"secret"}"#, &meta)
            .unwrap_err()
            .to_string();
        assert!(err.contains("签名") && !err.contains("secret"));
        assert!(decode_reply(br#"{"errorCode":"0"}"#, &meta)
            .unwrap_err()
            .to_string()
            .contains("未返回译图"));
    }

    #[tokio::test]
    async fn cancelled_before_upload() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(provider()
            .translate_image(sample(), cancel)
            .await
            .unwrap_err()
            .to_string()
            .contains("已取消"));
    }
}
