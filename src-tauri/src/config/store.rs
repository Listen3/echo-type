use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::RwLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderId {
    Deepl,
    Tencent,
    OpenAiCompat,
}

impl ProviderId {
    pub fn display_name(&self) -> &'static str {
        match self {
            ProviderId::Deepl => "DeepL",
            ProviderId::Tencent => "腾讯翻译",
            ProviderId::OpenAiCompat => "AI 兼容",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScopeMode {
    Blacklist,
    Whitelist,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum GuiTheme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum UiTheme {
    NativeLight,
    WarmPaper,
    #[serde(alias = "nordLight")]
    RoseDawn,
    #[serde(alias = "sageMist")]
    MatchaLight,
    #[serde(alias = "graphite")]
    Dracula,
    Ghost,
    #[default]
    MidnightInk,
    #[serde(alias = "espresso")]
    GruvboxDark,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepLConfig {
    pub use_free_api: bool,
    pub custom_endpoint: String,
}

impl Default for DeepLConfig {
    fn default() -> Self {
        Self {
            use_free_api: true,
            custom_endpoint: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TencentConfig {
    pub region: String,
    pub project_id: i64,
}

impl Default for TencentConfig {
    fn default() -> Self {
        Self {
            region: "ap-guangzhou".to_string(),
            project_id: 0,
        }
    }
}

pub const DEFAULT_OPENAI_SYSTEM_PROMPT: &str = "You are a precise real-time translator. Translate the user's input from {source} to {target}. Output ONLY the translated text with natural tone, preserving punctuation and formatting. Do not add explanations or quotes.";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenAiCompatConfig {
    pub base_url: String,
    pub model: String,
    pub system_prompt: String,
    pub stream: bool,
    pub temperature: f32,
}

impl Default for OpenAiCompatConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-4o-mini".to_string(),
            system_prompt: DEFAULT_OPENAI_SYSTEM_PROMPT.to_string(),
            stream: true,
            temperature: 0.2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct AppConfig {
    pub enabled: bool,
    pub echo_mode: bool,
    pub gui_theme: GuiTheme,
    pub theme: UiTheme,
    pub overlay_opacity: u8,
    pub sync_input_width: bool,
    pub overlay_max_lines: u8,
    pub overlay_font_family: String,
    pub overlay_font_size: u8,
    pub active_provider: ProviderId,
    pub source_lang: String,
    pub target_lang: String,
    pub secondary_lang: String,
    pub auto_bidirectional: bool,
    pub debounce_ms_override: Option<u64>,
    pub accept_shortcut: String,
    pub toggle_shortcut: String,
    pub scope_mode: ScopeMode,
    pub blacklist: Vec<String>,
    pub whitelist: Vec<String>,
    pub max_text_len: usize,
    pub deepl: DeepLConfig,
    pub tencent: TencentConfig,
    pub openai_compat: OpenAiCompatConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            echo_mode: true,
            gui_theme: GuiTheme::System,
            theme: UiTheme::MidnightInk,
            overlay_opacity: 85,
            sync_input_width: true,
            overlay_max_lines: 4,
            overlay_font_family: "system".to_string(),
            overlay_font_size: 13,
            active_provider: ProviderId::Deepl,
            source_lang: "auto".to_string(),
            target_lang: "en".to_string(),
            secondary_lang: "zh".to_string(),
            auto_bidirectional: true,
            debounce_ms_override: None,
            accept_shortcut: "Alt+Enter".to_string(),
            toggle_shortcut: "Ctrl+Shift+E".to_string(),
            scope_mode: ScopeMode::Blacklist,
            blacklist: vec![
                "1password.exe".to_string(),
                "bitwarden.exe".to_string(),
                "keepass.exe".to_string(),
                "keepassxc.exe".to_string(),
                "windowsterminal.exe".to_string(),
                "powershell.exe".to_string(),
                "pwsh.exe".to_string(),
                "cmd.exe".to_string(),
                "echotype.exe".to_string(),
            ],
            whitelist: Vec::new(),
            max_text_len: 1000,
            deepl: DeepLConfig::default(),
            tencent: TencentConfig::default(),
            openai_compat: OpenAiCompatConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn sanitized(mut self) -> Self {
        if !self
            .blacklist
            .iter()
            .any(|p| p.eq_ignore_ascii_case("echotype.exe"))
        {
            self.blacklist.push("echotype.exe".to_string());
        }
        self.max_text_len = self.max_text_len.clamp(50, 1000);
        self.overlay_opacity = self.overlay_opacity.clamp(25, 100);
        self.overlay_max_lines = self.overlay_max_lines.clamp(1, 5);
        self.overlay_font_size = self.overlay_font_size.clamp(11, 20);
        if self.overlay_font_family.trim().is_empty() {
            self.overlay_font_family = "system".to_string();
        }
        if self.openai_compat.system_prompt.trim().is_empty() {
            self.openai_compat.system_prompt = DEFAULT_OPENAI_SYSTEM_PROMPT.to_string();
        }
        self
    }
}

pub struct ConfigStore {
    path: PathBuf,
    inner: RwLock<AppConfig>,
}

impl ConfigStore {
    pub fn load_or_default() -> Result<Self> {
        let proj = ProjectDirs::from("com", "echotype", "EchoType")
            .context("Failed to resolve application config directory")?;
        let dir = proj.config_dir();
        fs::create_dir_all(dir).with_context(|| format!("Failed to create config dir {:?}", dir))?;
        let path = dir.join("config.json");

        let config = if path.exists() {
            let raw = fs::read_to_string(&path)
                .with_context(|| format!("Failed to read config {:?}", path))?;
            serde_json::from_str::<AppConfig>(&raw)
                .map(|c| c.sanitized())
                .unwrap_or_else(|e| {
                    log::warn!("Invalid config.json, using default: {}", e);
                    AppConfig::default()
                })
        } else {
            let def = AppConfig::default();
            let json = serde_json::to_string_pretty(&def)?;
            let _ = fs::write(&path, json);
            def
        };

        Ok(Self {
            path,
            inner: RwLock::new(config),
        })
    }

    pub fn get(&self) -> AppConfig {
        self.inner.read().expect("config lock poisoned").clone()
    }

    pub fn save(&self, next: AppConfig) -> Result<AppConfig> {
        let next = next.sanitized();

        let json = serde_json::to_string_pretty(&next)?;
        fs::write(&self.path, json)
            .with_context(|| format!("Failed to write config {:?}", self.path))?;

        let mut guard = self.inner.write().expect("config lock poisoned");
        *guard = next.clone();
        Ok(next)
    }

    pub fn update<F>(&self, f: F) -> Result<AppConfig>
    where
        F: FnOnce(&mut AppConfig),
    {
        let mut current = self.get();
        f(&mut current);
        self.save(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_and_sanitization_enforce_limits() {
        let def = AppConfig::default();
        assert!(def.echo_mode);
        assert_eq!(def.gui_theme, GuiTheme::System);
        assert_eq!(def.max_text_len, 1000);
        assert_eq!(def.overlay_opacity, 85);
        assert_eq!(def.overlay_max_lines, 4);
        assert_eq!(def.overlay_font_family, "system");
        assert_eq!(def.overlay_font_size, 13);

        let mut custom = def.clone();
        custom.max_text_len = 2500;
        custom.overlay_max_lines = 9;
        custom.overlay_opacity = 10;
        custom.overlay_font_size = 30;
        custom.overlay_font_family = " ".to_string();
        custom.openai_compat.system_prompt = "   ".to_string();
        let sanitized = custom.sanitized();
        assert_eq!(sanitized.max_text_len, 1000);
        assert_eq!(sanitized.overlay_max_lines, 5);
        assert_eq!(sanitized.overlay_opacity, 25);
        assert_eq!(sanitized.overlay_font_size, 20);
        assert_eq!(sanitized.overlay_font_family, "system");
        assert_eq!(sanitized.openai_compat.system_prompt, DEFAULT_OPENAI_SYSTEM_PROMPT);

        let from_empty: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(from_empty.echo_mode);

        let from_legacy: AppConfig =
            serde_json::from_str(r#"{"fallbackCaptureShortcut":"Alt+T","echoMode":false}"#).unwrap();
        assert!(!from_legacy.echo_mode);
        assert_eq!(from_legacy.accept_shortcut, "Alt+Enter");
    }
}
