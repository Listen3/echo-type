use super::{TranslateRequest, TranslatorProvider};
use anyhow::{ensure, Result};
use regex::Regex;
use std::sync::LazyLock;
use tokio_util::sync::CancellationToken;

// Match a whole technical fragment before considering the numbers inside it.
static FRAGMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?x)
        (?s:\x60{3}.*?\x60{3}) | \x60[^\x60\n]+\x60
      | [a-zA-Z_][a-zA-Z0-9_.]*\([^()\n]*\)
      | (?P<shortcut>(?i:(?:ctrl|control|shift|alt|cmd|command|option|win)(?:[\x20\t]*\+[\x20\t]*[a-z0-9]+)+))
      | (?:const|let|var)[\t\x20]+[a-zA-Z_][a-zA-Z0-9_]*[\t\x20]*=[^;\n]+;
      | (?-u:\b)(?:npm|pnpm|yarn|cargo|git|pip)[\t\x20]+(?:install|add|run|build|test|status|pull|push|clone|commit|checkout)(?-u:\b)
      | (?:[A-Za-z]:\\|(?:~|\.\.?|(?-u:\B))/)[a-zA-Z0-9_./\\-]*[a-zA-Z0-9_-]
      | (?:[a-zA-Z0-9_.%+-]+@)?(?:[a-zA-Z0-9_-]+\.)+[a-zA-Z]{2,}(?::[0-9]+)?(?:[/?\#][a-zA-Z0-9_./?&=%+\#~-]*[a-zA-Z0-9_/%\#~-])?
      | (?i:https?://)[a-zA-Z0-9_./:?&=%+\#@~-]*[a-zA-Z0-9_/%\#~-]
      | [vV][0-9]+(?:\.[0-9]+)+(?:-[a-zA-Z0-9-]+)?
      | [0-9]+(?:\.[0-9]+){2,}
      | (?P<sign>[+−-]?)
        (?:(?P<prefix>[$€£¥￥]|USD|EUR|GBP|CNY|RMB|JPY)[\t\x20\u00a0]*)?
        (?P<number>[0-9]{1,3}(?:[\x20\u00a0\u202f][0-9]{3})+(?:[.,][0-9]+)?|[0-9]+(?:[.,][0-9]+)*)
        (?:[\t\x20\u00a0\u202f]*(?P<suffix>[%％€£$]|USD|EUR|GBP|CNY|RMB|JPY|
            (?P<word>美元|美金|欧元|英镑|人民币|日元|元|円|(?i:dollars?|euros?|pounds?|yen|yuan)(?-u:\b))))?
    ").unwrap()
});

fn unit(raw: &str) -> &str {
    match raw {
        "$" | "usd" | "美元" | "美金" | "dollar" | "dollars" => "usd",
        "€" | "eur" | "欧元" | "euro" | "euros" => "eur",
        "£" | "gbp" | "英镑" | "pound" | "pounds" => "gbp",
        "￥" | "cny" | "rmb" | "元" | "人民币" | "yuan" => "cny",
        "jpy" | "日元" | "円" | "yen" => "jpy",
        "％" => "%",
        _ => raw,
    }
}

// Compare decimal strings without rounding IDs or monetary values through f64.
fn decimal(raw: &str) -> String {
    let mut value: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if let Some((whole, fraction)) = value.rsplit_once(',') {
        if fraction.contains('.') || (fraction.len() == 3 && !whole.contains('.') && whole != "0") {
            value = value.replace(',', "");
        } else {
            value = value.replace('.', "").replace(',', ".");
        }
    }
    if value.contains('.') {
        value.truncate(value.trim_end_matches('0').trim_end_matches('.').len());
    }
    value
}

struct Fragment<'a> {
    start: usize,
    raw: &'a str,
    key: String,
    number: Option<&'a str>,
    named_unit: bool,
}

fn fragments(text: &str) -> Vec<Fragment<'_>> {
    FRAGMENT
        .captures_iter(text)
        .map(|caps| {
            let full = caps.get(0).unwrap();
            let raw = full.as_str();
            let number = caps.name("number").map(|m| m.as_str());
            let suffix = caps.name("suffix").map_or("", |m| m.as_str());
            let named_unit = caps.name("word").is_some();
            let key = if let Some(number) = number {
                let prefix = caps.name("prefix").map_or("", |m| m.as_str());
                let sign = caps["sign"].replace('−', "-");
                format!(
                    "{sign}{}:{}{}",
                    decimal(number),
                    unit(&prefix.to_ascii_lowercase()),
                    unit(&suffix.to_ascii_lowercase())
                )
            } else if caps.name("shortcut").is_some() {
                raw.replace([' ', '\t'], "").to_ascii_lowercase()
            } else {
                raw.to_owned()
            };
            Fragment {
                start: full.start(),
                raw,
                key,
                number,
                named_unit,
            }
        })
        .collect()
}

fn only_fragments(text: &str, parts: &[Fragment<'_>]) -> bool {
    let mut end = 0;
    for part in parts {
        if text[end..part.start].contains(char::is_alphanumeric) {
            return false;
        }
        end = part.start + part.raw.len();
    }
    !parts.is_empty() && !text[end..].contains(char::is_alphanumeric)
}

fn restore(mut source: Vec<Fragment<'_>>, mut translation: String) -> String {
    if source.is_empty() {
        return translation;
    }
    let mut target = fragments(&translation);
    // Word order can change. Match by value and unit, never by position alone.
    source.sort_by(|a, b| a.key.cmp(&b.key));
    target.sort_by(|a, b| a.key.cmp(&b.key));
    // Restore formatting only when every fragment matches. Otherwise display the provider's text.
    if source.iter().map(|f| &f.key).ne(target.iter().map(|f| &f.key)) {
        return translation;
    }
    let mut edits: Vec<_> = source
        .iter()
        .zip(target)
        .filter(|(a, b)| a.raw != b.raw)
        .map(|(a, b)| {
            // Currency words like "美元" should stay translated in the target language.
            let replacement = match (a.named_unit, a.number, b.number) {
                (true, Some(from), Some(to)) => b.raw.replacen(to, from, 1),
                _ => a.raw.to_owned(),
            };
            (b.start..b.start + b.raw.len(), replacement)
        })
        .collect();
    edits.sort_by_key(|(range, _)| range.start);
    for (range, original) in edits.into_iter().rev() {
        translation.replace_range(range, &original);
    }
    translation
}

pub(crate) fn needs_translation(text: &str) -> bool {
    !only_fragments(text, &fragments(text))
}

pub(crate) fn check_translation(source: &str, text: String) -> Result<String> {
    ensure!(!text.trim().is_empty(), "翻译服务未返回译文");
    Ok(restore(fragments(source), text))
}

impl dyn TranslatorProvider {
    /// Keep the provider's native request format, prompt, chunking and stream protocol.
    pub async fn translate_checked(
        &self,
        req: TranslateRequest,
        on_chunk: Option<Box<dyn Fn(String) + Send + Sync>>,
        cancel: CancellationToken,
    ) -> Result<String> {
        ensure!(!cancel.is_cancelled(), "翻译请求已取消");
        let parts = fragments(&req.text);
        if parts.is_empty() {
            return match on_chunk {
                Some(cb) => self.translate_stream(req, cb, cancel).await,
                None => self.translate(req, cancel).await,
            };
        }
        let result = if only_fragments(&req.text, &parts) {
            req.text
        } else {
            // A stream can split a price or URL anywhere. Restore formatting after the last chunk.
            let translated = if on_chunk.is_some() {
                self.translate_stream(req.clone(), Box::new(|_| {}), cancel)
                    .await?
            } else {
                self.translate(req.clone(), cancel).await?
            };
            restore(parts, translated)
        };
        if let Some(cb) = on_chunk {
            cb(result.clone());
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn skips_only_standalone_content() {
        for text in [
            "https://example.com/a?q=1&lang=en#top",
            "github.com",
            "test+2@example.org",
            "v1.2.3",
            "Ctrl+Shift+S",
            "npm install",
            "getUserInfo()",
            r"C:\Users\admin",
            "/usr/local/bin",
            "$1,299.00",
            "-98.5%",
            "007",
            "192.168.1.2",
            "let a = 42;",
            "`let a = 42;`",
        ] {
            assert!(only_fragments(text, &fragments(text)), "{text}");
        }
        for text in [
            "Hello world",
            "请按 Ctrl+Shift+S 保存",
            "Pay $50",
            "第 2 章",
            "Run npm install",
        ] {
            assert!(!only_fragments(text, &fragments(text)), "{text}");
        }
    }

    #[test]
    fn restores_equivalent_amounts_in_translated_order() {
        for (source, output, expected) in [
            (
                "Pay $19.99 per month.",
                "每月支付 19.99 美元。",
                "每月支付 $19.99。",
            ),
            (
                "Save 98.5% on €1,299.00",
                "1.299,00 EUR 可省 98,5 %",
                "€1,299.00 可省 98.5%",
            ),
            (
                "Pay USD 7 and $19.90",
                "支付 19.9 美元和 7 美元",
                "支付 $19.90和 USD 7",
            ),
            ("Balance £1,200", "余额 1\u{202f}200 英镑", "余额 £1,200"),
            ("费用 ￥10.00", "Cost: 10 CNY", "Cost: ￥10.00"),
            ("费用 10.00 美元", "Cost: $10", "Cost: $10.00"),
            ("It costs $19.99/month", "每月 19.99 美元", "每月 $19.99"),
            ("Pay €12.50", "Payer 12,50 €", "Payer €12.50"),
            (
                "Press Ctrl+Shift+S",
                "按下 CTRL + Shift + S",
                "按下 Ctrl+Shift+S",
            ),
            (
                "Two $10 payments of $10",
                "两笔 10 美元，每笔 10 美元",
                "两笔 $10，每笔 $10",
            ),
        ] {
            assert_eq!(restore(fragments(source), output.into()), expected);
        }
    }

    #[test]
    fn keeps_provider_text_when_fragments_differ() {
        let source = "Run npm install and getUserInfo() for v1.2.3 at https://example.org/a?id=7.";
        let output =
            "在 https://example.org/a?id=7 上为 v1.2.3 运行 npm install 和 getUserInfo()。";
        assert_eq!(restore(fragments(source), output.into()), output);
        for (original, changed) in [
            ("Pay $19.99", "支付 19.98 美元"),
            ("Pay $19", "支付 19 欧元"),
            ("Use 007", "使用 7"),
            ("Save 10%", "节省 10"),
            ("Email hi@a.co", "发邮件给 hi@b.co"),
            ("Use Ctrl+S", "请按 Ctrl+D"),
            ("Try v1.2.3", "试试 v1.2.4"),
            ("Run npm install", "运行 npm 安装"),
            ("ID 9007199254740993", "编号 9007199254740992"),
            ("Give 10 and 10", "给 10"),
            ("Cost $3", "费用 $3 和 $4"),
        ] {
            assert_eq!(check_translation(original, changed.into()).unwrap(), changed);
        }
    }

    #[tokio::test]
    async fn deepl_checks_both_normal_and_default_stream_results() {
        use crate::config::DeepLConfig;
        use crate::translator::{deepl::DeepLProvider, tests::mock_endpoint};
        use serde_json::json;
        let seen = Arc::new(Mutex::new(Vec::new()));
        for (stream, answer) in [
            (false, "支付 19.99 美元"),
            (true, "支付 19.99 美元"),
            (true, "支付 19 美元"),
        ] {
            let reply = json!({"translations":[{"text":answer}]}).to_string();
            let (url, server) = mock_endpoint("application/json", reply).await;
            let provider: &dyn TranslatorProvider = &DeepLProvider::new(
                reqwest::Client::builder().no_proxy().build().unwrap(),
                "test".into(),
                DeepLConfig {
                    custom_endpoint: url,
                    ..Default::default()
                },
            );
            let received = seen.clone();
            let callback: Box<dyn Fn(String) + Send + Sync> =
                Box::new(move |text| received.lock().unwrap().push(text));
            let request = TranslateRequest {
                text: "Pay $19.99".into(),
                source_lang: "en".into(),
                target_lang: "zh".into(),
            };
            let result = provider
                .translate_checked(
                    request,
                    stream.then_some(callback),
                    CancellationToken::new(),
                )
                .await;
            let expected = if answer == "支付 19 美元" { answer } else { "支付 $19.99" };
            assert_eq!(result.unwrap(), expected);
            let body = server.await.unwrap();
            assert_eq!(
                body,
                json!({"text":["Pay $19.99"],"source_lang":"EN","target_lang":"ZH-HANS"})
            );
        }
        assert_eq!(*seen.lock().unwrap(), ["支付 $19.99", "支付 19 美元"]);
    }

    #[tokio::test]
    async fn standalone_content_skips_network_and_respects_cancellation() {
        use crate::translator::openai_compat::OpenAiCompatProvider;
        let provider: &dyn TranslatorProvider = &OpenAiCompatProvider::new(
            reqwest::Client::new(),
            String::new(),
            crate::config::OpenAiProfileConfig {
                base_url: "invalid".into(),
                ..Default::default()
            },
        );
        let req = TranslateRequest {
            text: "npm install".into(),
            source_lang: "en".into(),
            target_lang: "zh".into(),
        };
        let cancel = CancellationToken::new();
        assert_eq!(
            provider
                .translate_checked(req.clone(), None, cancel.clone())
                .await
                .unwrap(),
            req.text
        );
        cancel.cancel();
        assert!(provider.translate_checked(req, None, cancel).await.is_err());
    }
}
