use crate::config::{AppConfig, ScopeMode};
use crate::platform::{is_own_app, FocusedInputContext, ReadCapability};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterDecision {
    Allow,
    Skip(&'static str),
}

pub fn is_app_allowed_by_scope(app_id: &str, config: &AppConfig) -> bool {
    let app = app_id.trim().to_ascii_lowercase();
    match config.scope_mode {
        ScopeMode::Blacklist => {
            app.is_empty()
                || !config
                    .blacklist
                    .iter()
                    .any(|item| item.trim().eq_ignore_ascii_case(&app))
        }
        ScopeMode::Whitelist => {
            !app.is_empty()
                && config
                    .whitelist
                    .iter()
                    .any(|item| item.trim().eq_ignore_ascii_case(&app))
        }
    }
}

pub fn is_app_allowed_with_trial(app_id: &str, config: &AppConfig, trial_active: bool) -> bool {
    let app = app_id.trim().to_ascii_lowercase();
    if is_own_app(&app) {
        if !trial_active {
            return false;
        }
        return match config.scope_mode {
            ScopeMode::Blacklist => !config
                .blacklist
                .iter()
                .any(|item| item.trim().eq_ignore_ascii_case(&app)),
            ScopeMode::Whitelist => true,
        };
    }
    is_app_allowed_by_scope(&app, config)
}

pub fn evaluate_context(ctx: &FocusedInputContext, config: &AppConfig) -> FilterDecision {
    evaluate_context_with_trial(ctx, config, false)
}

pub fn evaluate_context_with_trial(
    ctx: &FocusedInputContext,
    config: &AppConfig,
    trial_active: bool,
) -> FilterDecision {
    if !config.enabled {
        return FilterDecision::Skip("paused");
    }
    if ctx.is_password {
        return FilterDecision::Skip("password_field");
    }
    if !ctx.is_editable || ctx.capability == ReadCapability::Unsupported {
        return FilterDecision::Skip("not_editable");
    }

    let app = ctx.app_id.trim().to_ascii_lowercase();
    if !is_app_allowed_with_trial(&app, config, trial_active) {
        if is_own_app(&app) && !trial_active {
            return FilterDecision::Skip("settings_non_trial");
        }
        return match config.scope_mode {
            ScopeMode::Blacklist => FilterDecision::Skip("blacklisted_app"),
            ScopeMode::Whitelist => FilterDecision::Skip("not_in_whitelist"),
        };
    }

    if let Some(ref hint) = ctx.placeholder_hint {
        let trimmed_hint = hint.trim();
        if !trimmed_hint.is_empty() && ctx.text.trim().eq_ignore_ascii_case(trimmed_hint) {
            return FilterDecision::Skip("placeholder_hint");
        }
    }

    if looks_like_placeholder_hint(&ctx.text) {
        return FilterDecision::Skip("placeholder_hint");
    }

    evaluate_text(&ctx.text)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlicedText {
    pub prefix_untouched: String,
    pub slice_to_translate: String,
    pub suffix_untouched: String,
    pub truncated: bool,
}

impl SlicedText {
    pub fn assemble_replacement(&self, translated: &str) -> String {
        format!("{}{}{}", self.prefix_untouched, translated, self.suffix_untouched)
    }
}

/// Slice text to at most `max_len` Unicode scalar characters for API translation.
/// When `keep_tail` is true, keeps the trailing `max_len` characters; otherwise keeps the leading `max_len`.
pub fn slice_for_translation(text: &str, max_len: usize, keep_tail: bool) -> SlicedText {
    let limit = max_len.max(1);
    let char_count = text.chars().count();
    if char_count <= limit {
        return SlicedText {
            prefix_untouched: String::new(),
            slice_to_translate: text.to_string(),
            suffix_untouched: String::new(),
            truncated: false,
        };
    }

    if keep_tail {
        let skip_chars = char_count - limit;
        let split_byte = text
            .char_indices()
            .nth(skip_chars)
            .map(|(idx, _)| idx)
            .unwrap_or(text.len());
        SlicedText {
            prefix_untouched: text[..split_byte].to_string(),
            slice_to_translate: text[split_byte..].to_string(),
            suffix_untouched: String::new(),
            truncated: true,
        }
    } else {
        let split_byte = text
            .char_indices()
            .nth(limit)
            .map(|(idx, _)| idx)
            .unwrap_or(text.len());
        SlicedText {
            prefix_untouched: String::new(),
            slice_to_translate: text[..split_byte].to_string(),
            suffix_untouched: text[split_byte..].to_string(),
            truncated: true,
        }
    }
}

/// Detect common short UI placeholder / hint strings exposed by rich editors as text value.
pub fn looks_like_placeholder_hint(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.chars().count() > 80 {
        return false;
    }

    let lower = trimmed.to_ascii_lowercase();
    let ends_with_ellipsis = trimmed.ends_with("...") || trimmed.ends_with('…');
    let has_sentence_punct = trimmed.ends_with('。')
        || trimmed.ends_with('？')
        || trimmed.ends_with('！')
        || (trimmed.ends_with('.') && !ends_with_ellipsis)
        || trimmed.ends_with('?')
        || trimmed.ends_with('!');

    if has_sentence_punct {
        return false;
    }

    let zh_prefixes = [
        "请输入",
        "请在此输入",
        "输入消息",
        "输入内容",
        "说点什么",
        "写点什么",
        "发消息",
        "在此输入",
        "添加评论",
    ];
    if zh_prefixes.iter().any(|p| trimmed.starts_with(p)) {
        return true;
    }
    if (trimmed.starts_with("搜索") || trimmed.starts_with("回复"))
        && (ends_with_ellipsis || trimmed.chars().count() <= 10)
    {
        return true;
    }

    let en_prefixes = [
        "ask anything",
        "work with codex",
        "ask ai",
        "ask copilot",
        "ask claude",
        "ask cursor",
        "ask gemini",
        "type a message",
        "type something",
        "type here",
        "enter a message",
        "write a message",
        "write something",
        "send a message",
        "start typing",
        "add a comment",
        "write a comment",
        "enter text",
        "placeholder",
    ];
    if en_prefixes.iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    if (lower.starts_with("search...") || lower.starts_with("search…") || lower == "search")
        || (lower.starts_with("search ") && (ends_with_ellipsis || lower.len() <= 24))
    {
        return true;
    }

    false
}

pub fn evaluate_text(raw: &str) -> FilterDecision {
    let trimmed = raw.trim();
    let char_len = trimmed.chars().count();

    if char_len < 2 {
        return FilterDecision::Skip("too_short");
    }

    // Pure URL check
    if !trimmed.contains(char::is_whitespace)
        && (trimmed.starts_with("http://")
            || trimmed.starts_with("https://")
            || trimmed.starts_with("www."))
    {
        return FilterDecision::Skip("pure_url");
    }

    // Must contain at least one letter or CJK character (filter pure digits/punctuation)
    let has_linguistic_char = trimmed.chars().any(|c| c.is_alphabetic());
    if !has_linguistic_char {
        return FilterDecision::Skip("no_linguistic_chars");
    }

    FilterDecision::Allow
}

fn is_han_char(c: char) -> bool {
    let code = c as u32;
    (0x4E00..=0x9FFF).contains(&code) || (0x3400..=0x4DBF).contains(&code)
}

const ENGLISH_APOSTROPHE_WORDS: &[&str] = &[
    "don't", "doesn't", "didn't", "can't", "won't", "wouldn't", "couldn't", "shouldn't",
    "isn't", "aren't", "wasn't", "weren't", "haven't", "hasn't", "hadn't", "i'm", "i've",
    "i'll", "i'd", "you're", "you've", "you'll", "you'd", "we're", "we've", "we'll",
    "we'd", "they're", "they've", "they'll", "they'd", "it's", "that's", "there's",
    "here's", "what's", "who's", "let's",
];

pub fn count_han_chars(text: &str) -> usize {
    text.chars().filter(|&c| is_han_char(c)).count()
}

const PINYIN_INITIALS: &[&str] = &[
    "b", "p", "m", "f", "d", "t", "n", "l", "g", "k", "h", "j", "q", "x", "r", "z", "c", "s",
    "y", "w", "zh", "ch", "sh",
];

const PINYIN_SYLLABLES: &[&str] = &[
    "a", "ai", "an", "ang", "ao",
    "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng", "bi", "bian", "biao", "bie", "bin", "bing", "bo", "bu",
    "ca", "cai", "can", "cang", "cao", "ce", "cei", "cen", "ceng", "cha", "chai", "chan", "chang", "chao", "che", "chen", "cheng", "chi", "chong", "chou", "chu", "chua", "chuai", "chuan", "chuang", "chui", "chun", "chuo", "ci", "cong", "cou", "cu", "cuan", "cui", "cun", "cuo",
    "da", "dai", "dan", "dang", "dao", "de", "dei", "den", "deng", "di", "dia", "dian", "diao", "die", "ding", "diu", "dong", "dou", "du", "duan", "dui", "dun", "duo",
    "e", "ei", "en", "eng", "er",
    "fa", "fan", "fang", "fei", "fen", "feng", "fiao", "fo", "fou", "fu",
    "ga", "gai", "gan", "gang", "gao", "ge", "gei", "gen", "geng", "gong", "gou", "gu", "gua", "guai", "guan", "guang", "gui", "gun", "guo",
    "ha", "hai", "han", "hang", "hao", "he", "hei", "hen", "heng", "hong", "hou", "hu", "hua", "huai", "huan", "huang", "hui", "hun", "huo",
    "ji", "jia", "jian", "jiang", "jiao", "jie", "jin", "jing", "jiong", "jiu", "ju", "juan", "jue", "jun",
    "ka", "kai", "kan", "kang", "kao", "ke", "kei", "ken", "keng", "kong", "kou", "ku", "kua", "kuai", "kuan", "kuang", "kui", "kun", "kuo",
    "la", "lai", "lan", "lang", "lao", "le", "lei", "leng", "li", "lia", "lian", "liang", "liao", "lie", "lin", "ling", "liu", "lo", "long", "lou", "lu", "luan", "lue", "lun", "luo", "lv", "lve",
    "ma", "mai", "man", "mang", "mao", "me", "mei", "men", "meng", "mi", "mian", "miao", "mie", "min", "ming", "miu", "mo", "mou", "mu",
    "na", "nai", "nan", "nang", "nao", "ne", "nei", "nen", "neng", "ni", "nian", "niang", "niao", "nie", "nin", "ning", "niu", "nong", "nou", "nu", "nuan", "nue", "nun", "nuo", "nv", "nve",
    "o", "ou",
    "pa", "pai", "pan", "pang", "pao", "pei", "pen", "peng", "pi", "pian", "piao", "pie", "pin", "ping", "po", "pou", "pu",
    "qi", "qia", "qian", "qiang", "qiao", "qie", "qin", "qing", "qiong", "qiu", "qu", "quan", "que", "qun",
    "ran", "rang", "rao", "re", "ren", "reng", "ri", "rong", "rou", "ru", "rua", "ruan", "rui", "run", "ruo",
    "sa", "sai", "san", "sang", "sao", "se", "sen", "seng", "sha", "shai", "shan", "shang", "shao", "she", "shei", "shen", "sheng", "shi", "shou", "shu", "shua", "shuai", "shuan", "shuang", "shui", "shun", "shuo", "si", "song", "sou", "su", "suan", "sui", "sun", "suo",
    "ta", "tai", "tan", "tang", "tao", "te", "tei", "teng", "ti", "tian", "tiao", "tie", "ting", "tong", "tou", "tu", "tuan", "tui", "tun", "tuo",
    "wa", "wai", "wan", "wang", "wei", "wen", "weng", "wo", "wu",
    "xi", "xia", "xian", "xiang", "xiao", "xie", "xin", "xing", "xiong", "xiu", "xu", "xuan", "xue", "xun",
    "ya", "yan", "yang", "yao", "ye", "yi", "yin", "ying", "yo", "yong", "you", "yu", "yuan", "yue", "yun",
    "za", "zai", "zan", "zang", "zao", "ze", "zei", "zen", "zeng", "zha", "zhai", "zhan", "zhang", "zhao", "zhe", "zhei", "zhen", "zheng", "zhi", "zhong", "zhou", "zhu", "zhua", "zhuai", "zhuan", "zhuang", "zhui", "zhun", "zhuo", "zi", "zong", "zou", "zu", "zuan", "zui", "zun", "zuo",
];

const COMMON_ENGLISH_PINYIN_OVERLAP: &[&str] = &[
    "time", "name", "make", "take", "like", "sure", "here", "women", "china", "man", "can",
    "sun", "run", "fan", "ban", "pan", "pen", "ten", "men", "hen", "den", "bin", "pin", "sin",
    "tin", "win", "me", "he", "go", "so", "do", "to", "no", "hi", "an", "in", "on", "we", "be",
    "by", "my", "die", "lie", "tie", "pie", "she", "you", "ran", "may", "page", "mate", "late",
    "date", "rate", "gate", "hate", "fate", "base", "case", "face", "race", "pace", "lace",
    "line", "fine", "mine", "nine", "pine", "wine", "dine", "side", "ride", "wide", "hide",
    "tide", "life", "wife", "file", "mile", "pile", "tile", "note", "vote", "mode", "code",
    "node", "role", "hole", "pole", "sole", "bone", "cone", "done", "gone", "lone", "none",
    "tone", "zone",
];

fn matches_complete_pinyin(s: &str) -> bool {
    if s.is_empty() || !s.is_ascii() {
        return false;
    }
    let n = s.len();
    let mut dp = vec![false; n + 1];
    dp[0] = true;
    for i in 0..n {
        if !dp[i] {
            continue;
        }
        let rest = &s[i..];
        for &syl in PINYIN_SYLLABLES {
            if rest.starts_with(syl) {
                dp[i + syl.len()] = true;
            }
        }
    }
    dp[n]
}

fn is_pinyin_syllable_prefix(tail: &str) -> bool {
    !tail.is_empty() && PINYIN_SYLLABLES.iter().any(|syl| syl.starts_with(tail))
}

fn matches_pinyin_or_prefix(s: &str) -> bool {
    if s.is_empty() || !s.is_ascii() {
        return false;
    }
    let n = s.len();
    let mut dp = vec![false; n + 1];
    dp[0] = true;
    for i in 0..n {
        if !dp[i] {
            continue;
        }
        let rest = &s[i..];
        if is_pinyin_syllable_prefix(rest) {
            return true;
        }
        for &syl in PINYIN_SYLLABLES {
            if rest.starts_with(syl) {
                dp[i + syl.len()] = true;
            }
        }
    }
    dp[n]
}

fn is_apostrophe_pinyin_token(raw_token: &str) -> bool {
    let clean = raw_token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '\'');
    if clean.len() < 2
        || !clean.contains('\'')
        || !clean.chars().all(|c| c.is_ascii_lowercase() || c == '\'')
        || ENGLISH_APOSTROPHE_WORDS.contains(&clean)
    {
        return false;
    }

    let parts: Vec<&str> = clean.split('\'').collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
        return false;
    }

    let (last, init_parts) = parts.split_last().expect("non-empty split");
    init_parts.iter().all(|p| {
        PINYIN_SYLLABLES.contains(p)
            || PINYIN_INITIALS.contains(p)
            || matches_complete_pinyin(p)
    }) && is_pinyin_syllable_prefix(last)
}

/// Returns `true` when `text` contains high-confidence inline Chinese Pinyin composition
/// (apostrophe-segmented pinyin or lowercase pinyin glued next to Han characters),
/// so translation should be strictly suppressed until candidate commit.
pub fn is_unambiguous_pinyin_composition(text: &str) -> bool {
    let trimmed = text.trim_end_matches(|c: char| c == '\r' || c == '\n');
    if trimmed.is_empty() {
        return false;
    }

    // Case A: Apostrophe-segmented pinyin anywhere in the text (e.g. "ni'hao", "今天 tian'qi 不错")
    if trimmed.split_whitespace().any(is_apostrophe_pinyin_token) {
        return true;
    }

    // Case B: Lowercase pinyin span glued directly before/after a Han character (trailing or mid-string)
    if trimmed.chars().any(is_han_char) {
        let mut idx = 0usize;
        while idx < trimmed.len() {
            let ch = trimmed[idx..].chars().next().unwrap();
            if ch.is_ascii_lowercase() || ch == '\'' {
                let start = idx;
                let mut end = idx + ch.len_utf8();
                let mut has_letter = ch.is_ascii_lowercase();
                while end < trimmed.len() {
                    let next_ch = trimmed[end..].chars().next().unwrap();
                    if next_ch.is_ascii_lowercase() || next_ch == '\'' {
                        if next_ch.is_ascii_lowercase() {
                            has_letter = true;
                        }
                        end += next_ch.len_utf8();
                    } else {
                        break;
                    }
                }
                let span = &trimmed[start..end];
                let prev_ch = trimmed[..start].chars().next_back();
                let next_ch = trimmed[end..].chars().next();
                let glued_to_han = prev_ch.map(is_han_char).unwrap_or(false)
                    || next_ch.map(is_han_char).unwrap_or(false);
                let bad_neighbor = prev_ch
                    .map(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                    .unwrap_or(false)
                    || next_ch
                        .map(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                        .unwrap_or(false);

                if has_letter && glued_to_han && !bad_neighbor && (1..=24).contains(&span.len()) {
                    let clean: String = span.chars().filter(|&c| c != '\'').collect();
                    if !clean.is_empty() && matches_pinyin_or_prefix(&clean) {
                        return true;
                    }
                }
                idx = end;
            } else {
                idx += ch.len_utf8();
            }
        }
    }

    false
}

/// Returns `true` when `text` is a standalone lowercase ASCII token that looks like un-committed
/// Chinese Pinyin (and is not a common overlapping English word like "time" or "sure").
pub fn looks_like_standalone_pinyin(text: &str) -> bool {
    let trimmed = text.trim();
    if !(2..=24).contains(&trimmed.len()) {
        return false;
    }
    if !trimmed.chars().all(|c| c.is_ascii_lowercase()) {
        return false;
    }
    // Un-apostrophed Pinyin never contains identical adjacent vowels ("ee", "oo", etc.)
    // or identical adjacent consonants other than n+n ("xinnian") / ng+g ("ganggan").
    if trimmed.as_bytes().windows(2).any(|w| {
        w[0] == w[1]
            && (matches!(w[0], b'a' | b'e' | b'i' | b'o' | b'u' | b'v')
                || !matches!(w[0], b'n' | b'g'))
    }) {
        return false;
    }
    if COMMON_ENGLISH_PINYIN_OVERLAP.contains(&trimmed) {
        return false;
    }
    matches_pinyin_or_prefix(trimmed)
}

/// Detect if the user appears to be mid-composition in a Chinese Pinyin IME
/// (either unambiguous inline/apostrophe composition or standalone pinyin).
pub fn looks_like_active_pinyin(text: &str) -> bool {
    is_unambiguous_pinyin_composition(text) || looks_like_standalone_pinyin(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ctx(app_id: &str, text: &str, is_password: bool) -> FocusedInputContext {
        FocusedInputContext {
            app_id: app_id.to_string(),
            focus_id: 1,
            text: text.to_string(),
            placeholder_hint: None,
            input_rect: None,
            is_password,
            is_editable: true,
            capability: ReadCapability::FullText,
        }
    }

    #[test]
    fn rejects_sensitive_and_noise_inputs() {
        let cfg = AppConfig::default();
        assert_eq!(
            evaluate_context(&sample_ctx("chrome.exe", "secret", true), &cfg),
            FilterDecision::Skip("password_field")
        );
        assert_eq!(
            evaluate_context(&sample_ctx("echotype.exe", "你好", false), &cfg),
            FilterDecision::Skip("settings_non_trial")
        );
        assert_eq!(
            evaluate_context_with_trial(&sample_ctx("echotype.exe", "你好", false), &cfg, true),
            FilterDecision::Allow
        );
        #[cfg(target_os = "macos")]
        let blocked_app = "com.1password.1password";
        #[cfg(not(target_os = "macos"))]
        let blocked_app = "1password.exe";
        assert_eq!(
            evaluate_context(&sample_ctx(blocked_app, "你好", false), &cfg),
            FilterDecision::Skip("blacklisted_app")
        );
        assert_eq!(
            evaluate_context(&sample_ctx("notepad.exe", "123456", false), &cfg),
            FilterDecision::Skip("no_linguistic_chars")
        );
        assert_eq!(
            evaluate_context(&sample_ctx("notepad.exe", "https://example.com", false), &cfg),
            FilterDecision::Skip("pure_url")
        );
        assert_eq!(
            evaluate_context(&sample_ctx("notepad.exe", "a", false), &cfg),
            FilterDecision::Skip("too_short")
        );
    }

    #[test]
    fn allows_valid_input_and_enforces_whitelist() {
        let mut cfg = AppConfig::default();
        assert_eq!(
            evaluate_context(&sample_ctx("notepad.exe", "你好", false), &cfg),
            FilterDecision::Allow
        );

        cfg.scope_mode = ScopeMode::Whitelist;
        cfg.whitelist = vec!["slack.exe".to_string()];
        assert_eq!(
            evaluate_context(&sample_ctx("notepad.exe", "你好", false), &cfg),
            FilterDecision::Skip("not_in_whitelist")
        );
        assert_eq!(
            evaluate_context(&sample_ctx("slack.exe", "你好", false), &cfg),
            FilterDecision::Allow
        );
    }

    #[test]
    fn detects_active_chinese_pinyin_composition() {
        assert!(is_unambiguous_pinyin_composition("今天tianqi"));
        assert!(is_unambiguous_pinyin_composition("今天t"));
        assert!(is_unambiguous_pinyin_composition("今天tianqi不错"));
        assert!(is_unambiguous_pinyin_composition("你好ni'hao"));
        assert!(is_unambiguous_pinyin_composition("ni'hao"));
        assert!(is_unambiguous_pinyin_composition("今天 tian'qi 不错"));
        assert!(!is_unambiguous_pinyin_composition("今天天气很好"));
        assert!(!is_unambiguous_pinyin_composition("今天react"));
        assert!(!is_unambiguous_pinyin_composition("今天API"));
        assert!(!is_unambiguous_pinyin_composition("Hello world"));
        assert!(!is_unambiguous_pinyin_composition("I'm fine, don't worry"));
        assert!(!is_unambiguous_pinyin_composition("使用 React 和 TypeScript"));

        assert!(looks_like_standalone_pinyin("nihao"));
        assert!(looks_like_standalone_pinyin("jintian"));
        assert!(looks_like_standalone_pinyin("woxiang"));
        assert!(looks_like_standalone_pinyin("ceshi"));
        assert!(!looks_like_standalone_pinyin("hello"));
        assert!(!looks_like_standalone_pinyin("time"));
        assert!(!looks_like_standalone_pinyin("sure"));
        assert!(!looks_like_standalone_pinyin("women"));
        assert!(!looks_like_standalone_pinyin("meeting"));

        assert!(looks_like_active_pinyin("今天tianqi"));
        assert!(looks_like_active_pinyin("nihao"));
    }

    #[test]
    fn skips_placeholder_and_hint_texts() {
        assert!(looks_like_placeholder_hint("请输入消息..."));
        assert!(looks_like_placeholder_hint("Ask anything, @ to mention, / for workflows"));
        assert!(looks_like_placeholder_hint("Work with Codex"));
        assert!(looks_like_placeholder_hint("Ask Copilot"));
        assert!(looks_like_placeholder_hint("Type a message..."));
        assert!(looks_like_placeholder_hint("Search..."));
        assert!(!looks_like_placeholder_hint("你好，下午方便开个短会吗？"));
        assert!(!looks_like_placeholder_hint("Please help me review this pull request."));

        let cfg = AppConfig::default();
        let mut ctx = sample_ctx("app.exe", "输入关键词", false);
        ctx.placeholder_hint = Some("输入关键词".to_string());
        assert_eq!(evaluate_context(&ctx, &cfg), FilterDecision::Skip("placeholder_hint"));
    }

    #[test]
    fn allows_over_limit_text_and_slices_tail_or_head() {
        let mut cfg = AppConfig::default();
        cfg.max_text_len = 5;
        let ctx = sample_ctx("notepad.exe", "你好世界啊再见", false);
        assert_eq!(evaluate_context(&ctx, &cfg), FilterDecision::Allow);

        let tail_slice = slice_for_translation("你好世界啊再见", 5, true);
        assert!(tail_slice.truncated);
        assert_eq!(tail_slice.prefix_untouched, "你好");
        assert_eq!(tail_slice.slice_to_translate, "世界啊再见");
        assert_eq!(tail_slice.suffix_untouched, "");
        assert_eq!(tail_slice.assemble_replacement("XYZ"), "你好XYZ");

        let head_slice = slice_for_translation("你好世界啊再见", 5, false);
        assert!(head_slice.truncated);
        assert_eq!(head_slice.prefix_untouched, "");
        assert_eq!(head_slice.slice_to_translate, "你好世界啊");
        assert_eq!(head_slice.suffix_untouched, "再见");
        assert_eq!(head_slice.assemble_replacement("ABC"), "ABC再见");
    }

    #[test]
    fn scope_helper_blocks_sensitive_apps_and_enforces_whitelist() {
        let mut cfg = AppConfig::default();
        assert!(is_app_allowed_by_scope("EchoType.exe", &cfg));
        assert!(is_app_allowed_by_scope(crate::platform::BUNDLE_IDENTIFIER, &cfg));
        assert!(!is_app_allowed_with_trial("EchoType.exe", &cfg, false));
        assert!(is_app_allowed_with_trial("EchoType.exe", &cfg, true));
        #[cfg(target_os = "macos")]
        {
            assert!(!is_app_allowed_by_scope("com.1password.1password", &cfg));
            assert!(!is_app_allowed_by_scope("com.apple.Terminal", &cfg));
            assert!(!is_app_allowed_by_scope("com.microsoft.VSCode", &cfg));
            assert!(!is_app_allowed_by_scope("com.jetbrains.intellij", &cfg));
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert!(!is_app_allowed_by_scope("1password.exe", &cfg));
            assert!(!is_app_allowed_by_scope("WindowsTerminal.exe", &cfg));
            assert!(!is_app_allowed_by_scope("code.exe", &cfg));
            assert!(!is_app_allowed_by_scope("idea64.exe", &cfg));
        }
        assert!(is_app_allowed_by_scope("notepad.exe", &cfg));

        cfg.scope_mode = ScopeMode::Whitelist;
        cfg.whitelist = vec!["slack.exe".to_string()];
        assert!(!is_app_allowed_by_scope("notepad.exe", &cfg));
        assert!(is_app_allowed_by_scope("Slack.exe", &cfg));
        // Trial box still works even when whitelist mode is active.
        assert!(is_app_allowed_with_trial("EchoType.exe", &cfg, true));
        assert_eq!(
            evaluate_context_with_trial(&sample_ctx("EchoType.exe", "你好", false), &cfg, true),
            FilterDecision::Allow
        );
    }
}
