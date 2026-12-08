use whatlang::Lang;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLangPair {
    pub source_lang: String,
    pub target_lang: String,
}

/// Detect dominant language of short or long input text.
/// Short CJK phrases (e.g. "你好") are handled reliably via Unicode block heuristics
/// before falling back to `whatlang`.
pub fn detect_language(text: &str) -> Option<String> {
    let mut han_count = 0usize;
    let mut kana_count = 0usize;
    let mut hangul_count = 0usize;
    let mut latin_count = 0usize;

    for ch in text.chars() {
        let code = ch as u32;
        if (0x4E00..=0x9FFF).contains(&code) || (0x3400..=0x4DBF).contains(&code) {
            han_count += 1;
        } else if (0x3040..=0x309F).contains(&code) || (0x30A0..=0x30FF).contains(&code) {
            kana_count += 1;
        } else if (0xAC00..=0xD7AF).contains(&code) || (0x1100..=0x11FF).contains(&code) {
            hangul_count += 1;
        } else if ch.is_ascii_alphabetic() {
            latin_count += 1;
        }
    }

    if kana_count > 0 && kana_count + han_count >= latin_count {
        return Some("ja".to_string());
    }
    if hangul_count > 0 && hangul_count >= latin_count {
        return Some("ko".to_string());
    }
    if han_count > 0 && han_count * 2 >= latin_count {
        return Some("zh".to_string());
    }

    if let Some(info) = whatlang::detect(text) {
        let code = match info.lang() {
            Lang::Cmn => "zh",
            Lang::Eng => "en",
            Lang::Jpn => "ja",
            Lang::Kor => "ko",
            Lang::Fra => "fr",
            Lang::Deu => "de",
            Lang::Spa => "es",
            _ => {
                if latin_count > 0 {
                    "en"
                } else {
                    return None;
                }
            }
        };
        return Some(code.to_string());
    }

    if latin_count > 0 {
        Some("en".to_string())
    } else {
        None
    }
}

pub fn resolve_lang_pair(
    text: &str,
    configured_source: &str,
    configured_target: &str,
    secondary_lang: &str,
    auto_bidirectional: bool,
) -> ResolvedLangPair {
    let detected = if configured_source == "auto" {
        detect_language(text)
    } else {
        Some(configured_source.to_string())
    };

    let mut target = configured_target.to_string();
    if auto_bidirectional {
        if let Some(ref src) = detected {
            if langs_equivalent(src, configured_target) && !langs_equivalent(src, secondary_lang) {
                target = secondary_lang.to_string();
            }
        }
    }

    ResolvedLangPair {
        source_lang: detected.unwrap_or_else(|| "auto".to_string()),
        target_lang: target,
    }
}

fn langs_equivalent(a: &str, b: &str) -> bool {
    let norm = |s: &str| match s.to_lowercase().as_str() {
        "zh" | "zh-cn" | "zh-hans" | "zh-tw" | "zh-hant" => "zh".to_string(),
        "en" | "en-us" | "en-gb" => "en".to_string(),
        other => other.to_string(),
    };
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_short_cjk_and_latin() {
        assert_eq!(detect_language("你好").as_deref(), Some("zh"));
        assert_eq!(detect_language("こんにちは").as_deref(), Some("ja"));
        assert_eq!(detect_language("안녕하세요").as_deref(), Some("ko"));
        assert_eq!(detect_language("Hello world, how are you?").as_deref(), Some("en"));
    }

    #[test]
    fn bidirectional_flips_target_when_input_matches_target() {
        let pair1 = resolve_lang_pair("你好世界", "auto", "en", "zh", true);
        assert_eq!(pair1.source_lang, "zh");
        assert_eq!(pair1.target_lang, "en");

        let pair2 = resolve_lang_pair("Hello world", "auto", "en", "zh", true);
        assert_eq!(pair2.source_lang, "en");
        assert_eq!(pair2.target_lang, "zh");
    }
}
