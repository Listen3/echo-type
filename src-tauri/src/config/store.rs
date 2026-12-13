use super::{SecretKind, SecretStore};
use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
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
pub enum SelectionTriggerMode {
    #[default]
    SingleCtrl,
    DoubleCtrl,
    SingleAlt,
    SingleCommand,
    Shortcut,
    Off,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ScreenshotTranslateMode {
    #[default]
    Local,
    Cloud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ImageTranslateProviderId {
    #[default]
    Bailian,
    Youdao,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BailianImageConfig {
    pub model: String,
    pub region: String,
    pub workspace_id: String,
    pub enhance_small_text: bool,
}

impl Default for BailianImageConfig {
    fn default() -> Self {
        Self {
            model: "qwen-mt-image-2.0".to_string(),
            region: "cn-beijing".to_string(),
            workspace_id: String::new(),
            enhance_small_text: true,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct YoudaoImageConfig {
    pub translate_option: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScreenshotTranslateConfig {
    pub mode: ScreenshotTranslateMode,
    pub provider: ImageTranslateProviderId,
    pub target_lang: String,
    pub bailian: BailianImageConfig,
    pub youdao: YoudaoImageConfig,
}

impl Default for ScreenshotTranslateConfig {
    fn default() -> Self {
        Self {
            mode: ScreenshotTranslateMode::Local,
            provider: ImageTranslateProviderId::Bailian,
            target_lang: "auto".to_string(),
            bailian: BailianImageConfig::default(),
            youdao: YoudaoImageConfig::default(),
        }
    }
}

pub const DEFAULT_OPENAI_SYSTEM_PROMPT: &str = "You are a precise real-time translator. Translate the user's input from {source} to {target}. Output ONLY the translated text with natural tone, preserving punctuation and formatting. Do not add explanations or quotes.";
pub const CURRENT_BLACKLIST_DEFAULTS_VERSION: u32 = 2;

fn legacy_blacklist_defaults_version() -> u32 {
    0
}

pub fn default_blacklist() -> Vec<String> {
    #[cfg(target_os = "macos")]
    let items: &[&str] = &[
        "com.1password.1password",
        "com.agilebits.onepassword7",
        "com.bitwarden.desktop",
        "org.keepassxc.keepassxc",
        "com.apple.Terminal",
        "com.googlecode.iterm2",
        "dev.warp.Warp-Stable",
        "com.github.wez.wezterm",
        "org.alacritty",
        "net.kovidgoyal.kitty",
        "com.mitchellh.ghostty",
        "com.microsoft.VSCode",
        "com.microsoft.VSCodeInsiders",
        "com.todesktop.230313mzl4w4u92",
        "com.exafunction.windsurf",
        "com.trae.app",
        "com.vscodium",
        "com.jetbrains.intellij",
        "com.jetbrains.intellij.ce",
        "com.jetbrains.pycharm",
        "com.jetbrains.pycharm.ce",
        "com.jetbrains.WebStorm",
        "com.jetbrains.goland",
        "com.jetbrains.CLion",
        "com.jetbrains.rider",
        "com.jetbrains.PhpStorm",
        "com.jetbrains.datagrip",
        "com.jetbrains.rubymine",
        "com.jetbrains.rustrover",
        "com.google.android.studio",
        "com.apple.dt.Xcode",
        "com.sublimetext.4",
        "com.sublimetext.3",
        "dev.zed.Zed",
    ];
    #[cfg(not(target_os = "macos"))]
    let items: &[&str] = &[
        "1password.exe",
        "bitwarden.exe",
        "keepass.exe",
        "keepassxc.exe",
        "windowsterminal.exe",
        "powershell.exe",
        "pwsh.exe",
        "cmd.exe",
        "mintty.exe",
        "wezterm-gui.exe",
        "alacritty.exe",
        "code.exe",
        "code - insiders.exe",
        "cursor.exe",
        "windsurf.exe",
        "trae.exe",
        "vscodium.exe",
        "idea64.exe",
        "idea.exe",
        "pycharm64.exe",
        "webstorm64.exe",
        "goland64.exe",
        "clion64.exe",
        "rider64.exe",
        "phpstorm64.exe",
        "datagrip64.exe",
        "rubymine64.exe",
        "rustrover64.exe",
        "studio64.exe",
        "devenv.exe",
        "sublime_text.exe",
        "zed.exe",
        "neovide.exe",
        "gvim.exe",
    ];
    items.iter().map(|s| (*s).to_string()).collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct OpenAiProfileConfig {
    pub base_url: String,
    pub model: String,
    pub system_prompt: String,
    pub stream: bool,
    pub temperature: f32,
}

impl Default for OpenAiProfileConfig {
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

#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum OpenAiProfileId {
    #[default]
    OpenAi,
    DeepSeek,
    SiliconFlow,
    Bailian,
    Ollama,
    Custom,
}

impl OpenAiProfileId {
    pub const ALL: [Self; 6] = [
        Self::OpenAi,
        Self::DeepSeek,
        Self::SiliconFlow,
        Self::Bailian,
        Self::Ollama,
        Self::Custom,
    ];

    fn defaults(self) -> OpenAiProfileConfig {
        let (base_url, model) = match self {
            Self::OpenAi => return OpenAiProfileConfig::default(),
            Self::DeepSeek => ("https://api.deepseek.com/v1", "deepseek-chat"),
            Self::SiliconFlow => ("https://api.siliconflow.cn/v1", "Qwen/Qwen2.5-7B-Instruct"),
            Self::Bailian => (
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                "qwen-mt-flash",
            ),
            Self::Ollama => ("http://127.0.0.1:11434/v1", "qwen2.5:7b"),
            Self::Custom => ("", ""),
        };
        OpenAiProfileConfig {
            base_url: base_url.into(),
            model: model.into(),
            ..OpenAiProfileConfig::default()
        }
    }

    pub(crate) fn from_base_url(base_url: &str) -> Self {
        let Ok(url) = reqwest::Url::parse(base_url.trim()) else {
            return Self::Custom;
        };
        match url.host_str().unwrap_or_default() {
            "api.openai.com" => Self::OpenAi,
            "api.deepseek.com" => Self::DeepSeek,
            "api.siliconflow.cn" | "api.siliconflow.com" => Self::SiliconFlow,
            "localhost" | "127.0.0.1" | "[::1]" if url.port() == Some(11434) => Self::Ollama,
            host if (host.starts_with("dashscope.") && host.ends_with(".aliyuncs.com"))
                || host.ends_with(".maas.aliyuncs.com") =>
            {
                Self::Bailian
            }
            _ => Self::Custom,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "OpenAiCompatInput")]
pub struct OpenAiCompatConfig {
    pub active_profile: OpenAiProfileId,
    profiles: std::collections::BTreeMap<OpenAiProfileId, OpenAiProfileConfig>,
    #[serde(skip)]
    pub(crate) revision: u64,
    // Keep the destination pinned until the old credential has been transferred.
    pub(crate) legacy_key_profile: Option<OpenAiProfileId>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OpenAiCompatInput {
    #[serde(rename_all = "camelCase")]
    Profiles {
        active_profile: OpenAiProfileId,
        profiles: std::collections::BTreeMap<OpenAiProfileId, OpenAiProfileConfig>,
        #[serde(default = "default_legacy_key_profile")]
        legacy_key_profile: Option<OpenAiProfileId>,
    },
    Legacy(OpenAiProfileConfig),
}

fn default_legacy_key_profile() -> Option<OpenAiProfileId> {
    Some(OpenAiProfileId::OpenAi)
}

impl Default for OpenAiCompatConfig {
    fn default() -> Self {
        Self {
            active_profile: OpenAiProfileId::OpenAi,
            profiles: OpenAiProfileId::ALL
                .into_iter()
                .map(|id| (id, id.defaults()))
                .collect(),
            revision: 0,
            legacy_key_profile: default_legacy_key_profile(),
        }
    }
}

impl From<OpenAiCompatInput> for OpenAiCompatConfig {
    fn from(input: OpenAiCompatInput) -> Self {
        match input {
            OpenAiCompatInput::Profiles {
                active_profile,
                profiles,
                legacy_key_profile,
            } => {
                let mut config = Self {
                    active_profile,
                    legacy_key_profile,
                    ..Self::default()
                };
                config.profiles.extend(profiles);
                config
            }
            OpenAiCompatInput::Legacy(profile) => {
                let id = OpenAiProfileId::from_base_url(&profile.base_url);
                let mut config = Self {
                    active_profile: id,
                    legacy_key_profile: Some(id),
                    ..Self::default()
                };
                config.profiles.insert(id, profile);
                config
            }
        }
    }
}

impl OpenAiCompatConfig {
    pub fn active(&self) -> &OpenAiProfileConfig {
        &self.profiles[&self.active_profile]
    }

    pub fn profile(&self, id: OpenAiProfileId) -> &OpenAiProfileConfig {
        &self.profiles[&id]
    }

    pub fn apply_profile(&mut self, id: OpenAiProfileId, profile: OpenAiProfileConfig) {
        self.profiles.insert(id, profile);
        self.active_profile = id;
        self.revision += 1;
    }
}

#[cfg(target_os = "macos")]
const DEFAULT_SHORTCUTS: (&str, &str) = ("Cmd+Enter", "Cmd+Shift+T");
#[cfg(not(target_os = "macos"))]
const DEFAULT_SHORTCUTS: (&str, &str) = ("Alt+Enter", "Ctrl+Shift+E");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct AppConfig {
    pub enabled: bool,
    pub echo_mode: bool,
    pub gui_theme: GuiTheme,
    pub theme: UiTheme,
    pub overlay_opacity: u8,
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
    #[cfg(target_os = "macos")]
    #[serde(default)]
    mac_command_shortcuts_migrated: bool,
    pub selection_trigger_mode: SelectionTriggerMode,
    pub selection_shortcut: String,
    pub screenshot_shortcut: String,
    pub scope_mode: ScopeMode,
    pub blacklist: Vec<String>,
    #[serde(default = "legacy_blacklist_defaults_version")]
    pub blacklist_defaults_version: u32,
    pub whitelist: Vec<String>,
    pub max_text_len: usize,
    pub deepl: DeepLConfig,
    pub tencent: TencentConfig,
    pub openai_compat: OpenAiCompatConfig,
    pub screenshot_translate: ScreenshotTranslateConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            echo_mode: true,
            gui_theme: GuiTheme::System,
            theme: UiTheme::MidnightInk,
            overlay_opacity: 85,
            overlay_max_lines: 4,
            overlay_font_family: "system".to_string(),
            overlay_font_size: 13,
            active_provider: ProviderId::Deepl,
            source_lang: "auto".to_string(),
            target_lang: "en".to_string(),
            secondary_lang: "zh".to_string(),
            auto_bidirectional: true,
            debounce_ms_override: None,
            accept_shortcut: DEFAULT_SHORTCUTS.0.to_owned(),
            toggle_shortcut: DEFAULT_SHORTCUTS.1.to_owned(),
            #[cfg(target_os = "macos")]
            mac_command_shortcuts_migrated: true,
            selection_trigger_mode: SelectionTriggerMode::SingleCtrl,
            selection_shortcut: "Alt+Q".to_string(),
            screenshot_shortcut: if cfg!(target_os = "macos") {
                "Cmd+Shift+Y".into()
            } else {
                "Ctrl+Shift+Y".into()
            },
            scope_mode: ScopeMode::Blacklist,
            blacklist: default_blacklist(),
            blacklist_defaults_version: CURRENT_BLACKLIST_DEFAULTS_VERSION,
            whitelist: Vec::new(),
            max_text_len: 1000,
            deepl: DeepLConfig::default(),
            tencent: TencentConfig::default(),
            openai_compat: OpenAiCompatConfig::default(),
            screenshot_translate: ScreenshotTranslateConfig::default(),
        }
    }
}

impl AppConfig {
    #[cfg(target_os = "macos")]
    fn migrate_command_shortcuts(&mut self) -> bool {
        if self.mac_command_shortcuts_migrated {
            return false;
        }
        // Migrate each old default only if the new key is free.
        if self.accept_shortcut == "Alt+Enter" {
            let previous = std::mem::replace(&mut self.accept_shortcut, DEFAULT_SHORTCUTS.0.into());
            if crate::validate_shortcuts(self).is_err() {
                self.accept_shortcut = previous;
            }
        }
        if self.toggle_shortcut == "Ctrl+Shift+E" {
            let previous = std::mem::replace(&mut self.toggle_shortcut, DEFAULT_SHORTCUTS.1.into());
            if crate::validate_shortcuts(self).is_err() {
                self.toggle_shortcut = previous;
            }
        }
        self.mac_command_shortcuts_migrated = true;
        true
    }

    pub fn apply_default_blacklist_migration(&mut self) -> bool {
        if self.blacklist_defaults_version >= CURRENT_BLACKLIST_DEFAULTS_VERSION {
            return false;
        }
        if self.blacklist_defaults_version < 1 {
            for entry in default_blacklist() {
                if !self
                    .blacklist
                    .iter()
                    .any(|existing| existing.trim().eq_ignore_ascii_case(&entry))
                {
                    self.blacklist.push(entry);
                }
            }
        }
        if self.blacklist_defaults_version < 2 {
            self.blacklist
                .retain(|existing| !crate::platform::is_own_app(existing));
        }
        self.blacklist_defaults_version = CURRENT_BLACKLIST_DEFAULTS_VERSION;
        true
    }

    pub fn sanitized(mut self) -> Self {
        // A configuration copied from macOS must still offer a usable trigger.
        #[cfg(not(target_os = "macos"))]
        if self.selection_trigger_mode == SelectionTriggerMode::SingleCommand {
            self.selection_trigger_mode = SelectionTriggerMode::default();
        }
        if crate::screenshot_shortcut_conflicts(&self) {
            self.screenshot_shortcut.clear();
        }
        self.max_text_len = self.max_text_len.clamp(50, 1000);
        self.overlay_opacity = self.overlay_opacity.clamp(25, 100);
        self.overlay_max_lines = self.overlay_max_lines.clamp(1, 5);
        self.overlay_font_size = self.overlay_font_size.clamp(11, 20);
        if self.overlay_font_family.trim().is_empty() {
            self.overlay_font_family = "system".to_string();
        }
        for profile in self.openai_compat.profiles.values_mut() {
            if profile.system_prompt.trim().is_empty() {
                profile.system_prompt = DEFAULT_OPENAI_SYSTEM_PROMPT.to_string();
            }
        }
        let img = &mut self.screenshot_translate;
        img.target_lang = img.target_lang.trim().to_string();
        if img.target_lang.is_empty() {
            img.target_lang = "auto".to_string();
        }
        img.bailian.model = img.bailian.model.trim().to_string();
        if img.bailian.model.is_empty() {
            img.bailian.model = "qwen-mt-image-2.0".to_string();
        }
        img.bailian.region = if img.bailian.region.trim() == "ap-southeast-1" {
            "ap-southeast-1".to_string()
        } else {
            "cn-beijing".to_string()
        };
        img.bailian.workspace_id = img.bailian.workspace_id.trim().to_string();
        self
    }
}

pub struct ConfigStore {
    path: PathBuf,
    inner: RwLock<AppConfig>,
}

fn write_config(path: &Path, config: &AppConfig) -> Result<()> {
    let result = (|| -> Result<()> {
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().context("Missing config directory")?)?;
        serde_json::to_writer_pretty(&mut file, config)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    })();
    result.with_context(|| format!("Failed to write config {:?}", path))
}

impl ConfigStore {
    pub fn load_or_default() -> Result<Self> {
        // The data directory predates the bundle identifier and is shared across upgrades.
        let proj = ProjectDirs::from("com", "echotype", "EchoType")
            .context("Failed to resolve application config directory")?;
        let dir = proj.config_dir();
        fs::create_dir_all(dir)
            .with_context(|| format!("Failed to create config dir {:?}", dir))?;
        Self::load(dir.join("config.json"))
    }

    fn load(path: PathBuf) -> Result<Self> {
        let config = if path.exists() {
            let raw = fs::read_to_string(&path)
                .with_context(|| format!("Failed to read config {:?}", path))?;
            match serde_json::from_str::<AppConfig>(&raw) {
                Ok(mut parsed) => {
                    let migrated = parsed.apply_default_blacklist_migration();
                    #[cfg(target_os = "macos")]
                    let migrated = parsed.migrate_command_shortcuts() || migrated;
                    let sanitized = parsed.sanitized();
                    if migrated {
                        let _ = write_config(&path, &sanitized);
                    }
                    sanitized
                }
                Err(e) => {
                    log::warn!("Invalid config.json, using default: {}", e);
                    let mut defaults = AppConfig::default();
                    defaults.openai_compat.legacy_key_profile = None;
                    defaults
                }
            }
        } else {
            let def = AppConfig::default();
            let _ = write_config(&path, &def);
            def
        };

        Ok(Self {
            path,
            inner: RwLock::new(config),
        })
    }

    #[cfg(target_os = "macos")]
    pub fn secret_file_path(&self) -> PathBuf {
        self.path.with_file_name("secrets.json")
    }

    pub fn get(&self) -> AppConfig {
        self.with_current(AppConfig::clone)
    }

    pub(crate) fn with_current<T>(&self, read: impl FnOnce(&AppConfig) -> T) -> T {
        read(&self.inner.read().expect("config lock poisoned"))
    }

    pub fn update<F>(&self, f: F) -> Result<AppConfig>
    where
        F: FnOnce(&mut AppConfig),
    {
        let mut guard = self.inner.write().expect("config lock poisoned");
        let mut next = guard.clone();
        f(&mut next);
        self.persist(&mut guard, next)
    }

    pub(crate) fn apply_openai_profile(
        &self,
        id: OpenAiProfileId,
        profile: OpenAiProfileConfig,
        api_key: Option<&str>,
        secrets: &SecretStore,
    ) -> Result<AppConfig> {
        let mut guard = self.inner.write().expect("config lock poisoned");
        let kind = SecretKind::OpenAiApiKey(id);
        let mut next = guard.clone();
        next.openai_compat.apply_profile(id, profile);
        next.active_provider = ProviderId::OpenAiCompat;

        let Some(key) = api_key.map(str::trim).filter(|key| !key.is_empty()) else {
            return self.persist(&mut guard, next);
        };
        let previous = secrets.read(kind)?;
        secrets.set(kind, key)?;
        match self.persist(&mut guard, next) {
            Ok(saved) => Ok(saved),
            Err(err) => {
                secrets
                    .set(kind, previous.as_deref().unwrap_or_default())
                    .with_context(|| format!("{err}; 恢复原密钥失败"))?;
                Err(err)
            }
        }
    }

    fn persist(&self, current: &mut AppConfig, next: AppConfig) -> Result<AppConfig> {
        let next = next.sanitized();
        // An invalid legacy workspace must not block switching away from Bailian
        // or saving unrelated settings. The provider also validates on every use.
        let old = &current.screenshot_translate;
        let shot = &next.screenshot_translate;
        if shot.bailian.workspace_id != old.bailian.workspace_id {
            crate::translator::image::bailian::resolve_bailian_endpoints(
                &shot.bailian,
                &next.openai_compat.profile(OpenAiProfileId::Bailian).base_url,
            )?;
        }
        write_config(&self.path, &next)?;
        *current = next.clone();
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_workspace_does_not_replace_saved_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let store = ConfigStore::load(path.clone()).unwrap();
        store
            .update(|cfg| {
                cfg.screenshot_translate.bailian.workspace_id = "llm-valid".into();
            })
            .unwrap();
        let before = fs::read(&path).unwrap();
        let result = store.update(|cfg| {
            cfg.screenshot_translate.bailian.workspace_id = "https://example.org".into();
        });
        assert!(result.is_err());
        assert_eq!(
            store.get().screenshot_translate.bailian.workspace_id,
            "llm-valid"
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn old_custom_shortcut_takes_priority_over_the_new_screenshot_default() {
        let default = AppConfig::default().screenshot_shortcut;
        let old = serde_json::json!({ "acceptShortcut": default });
        let upgraded = serde_json::from_value::<AppConfig>(old).unwrap().sanitized();
        assert_eq!(upgraded.accept_shortcut, default);
        assert!(upgraded.screenshot_shortcut.is_empty());
        assert!(crate::validate_shortcuts(&upgraded).is_ok());
    }

    #[test]
    fn migrates_legacy_openai_options_to_the_matching_profile() {
        use OpenAiProfileId::*;
        for (url, id) in [
            ("https://api.openai.com/v1", OpenAi),
            ("https://api.deepseek.com/v1/", DeepSeek),
            ("https://api.siliconflow.cn/v1", SiliconFlow),
            ("https://dashscope.aliyuncs.com/compatible-mode/v1", Bailian),
            (
                "https://workspace.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
                Bailian,
            ),
            ("http://localhost:11434/v1", Ollama),
            ("https://third-party.example/v1", Custom),
        ] {
            let old_profile = OpenAiProfileConfig {
                base_url: url.into(),
                model: "existing-model".into(),
                system_prompt: "existing prompt".into(),
                stream: false,
                temperature: 0.8,
            };
            let cfg: AppConfig = serde_json::from_value(serde_json::json!({
                "activeProvider": "openAiCompat",
                "openaiCompat": old_profile,
            }))
            .unwrap();
            assert_eq!(cfg.active_provider, ProviderId::OpenAiCompat);
            assert_eq!(cfg.openai_compat.active_profile, id);
            assert_eq!(cfg.openai_compat.active(), &old_profile);
            assert_eq!(cfg.openai_compat.legacy_key_profile, Some(id));
            for other in OpenAiProfileId::ALL
                .into_iter()
                .filter(|&other| other != id)
            {
                assert_eq!(cfg.openai_compat.profiles[&other], other.defaults());
            }
        }
    }

    #[test]
    fn openai_profile_updates_round_trip_independently() {
        use OpenAiProfileId::*;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let store = ConfigStore::load(path.clone()).unwrap();
        let deepseek = OpenAiProfileConfig {
            model: "deepseek-reasoner".into(),
            stream: false,
            ..DeepSeek.defaults()
        };
        let bailian = OpenAiProfileConfig {
            base_url: "https://workspace.cn-beijing.maas.aliyuncs.com/compatible-mode/v1".into(),
            model: "qwen-mt-flash".into(),
            system_prompt: "Keep paragraphs".into(),
            temperature: 0.7,
            ..Bailian.defaults()
        };
        store
            .update(|cfg| cfg.openai_compat.apply_profile(DeepSeek, deepseek.clone()))
            .unwrap();
        store
            .update(|cfg| {
                cfg.openai_compat.apply_profile(Bailian, bailian.clone());
                cfg.openai_compat.legacy_key_profile = None;
            })
            .unwrap();

        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["openaiCompat"]["activeProfile"], "bailian");
        assert_eq!(
            saved["openaiCompat"]["profiles"]["deepseek"]["model"],
            "deepseek-reasoner"
        );
        let loaded = ConfigStore::load(path).unwrap().get();
        assert_eq!(loaded.openai_compat.active(), &bailian);
        assert_eq!(loaded.openai_compat.profiles[&DeepSeek], deepseek);
        assert_eq!(loaded.openai_compat.profiles[&OpenAi], OpenAi.defaults());
        assert_eq!(loaded.openai_compat.legacy_key_profile, None);
    }

    #[test]
    fn invalid_profile_config_is_not_treated_as_legacy_or_rewritten_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let contents = r#"{"openaiCompat":{"activeProfile":"invalid","profiles":{"custom":{"model":"saved"}}}}"#;
        assert!(serde_json::from_str::<AppConfig>(contents).is_err());
        fs::write(&path, contents).unwrap();

        let loaded = ConfigStore::load(path.clone()).unwrap().get();
        assert_eq!(loaded.openai_compat.legacy_key_profile, None);
        assert_eq!(fs::read_to_string(path).unwrap(), contents);
    }

    #[test]
    fn runtime_rejects_an_openai_snapshot_after_its_profile_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::load(dir.path().join("config.json")).unwrap();
        let secrets = SecretStore::new(
            #[cfg(target_os = "macos")]
            store.secret_file_path(),
        );
        let id = OpenAiProfileId::Custom;
        let profile = OpenAiProfileConfig {
            base_url: "https://previous.example/v1".into(),
            ..OpenAiProfileConfig::default()
        };
        let old = store.apply_openai_profile(id, profile.clone(), None, &secrets).unwrap();
        let updated = OpenAiProfileConfig { base_url: "https://current.example/v1".into(), ..profile };
        store.apply_openai_profile(id, updated, None, &secrets).unwrap();

        let router = crate::translator::TranslatorRouter::new();
        let error = router.build_provider(&old, &store, &secrets).err().unwrap();
        assert_eq!(error.to_string(), "翻译配置已更新，请重试");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn migrate_mac_shortcuts_once_and_respect_custom_bindings() {
        let old = r#"{"acceptShortcut":"Alt+Enter","toggleShortcut":"Ctrl+Shift+E"}"#;
        let mut cfg: AppConfig = serde_json::from_str(old).unwrap();
        assert!(cfg.migrate_command_shortcuts());
        assert_eq!((&*cfg.accept_shortcut, &*cfg.toggle_shortcut), ("Cmd+Enter", "Cmd+Shift+T"));
        cfg.toggle_shortcut = "Ctrl+Shift+E".into();
        let saved = serde_json::to_string(&cfg).unwrap();
        let mut reloaded: AppConfig = serde_json::from_str(&saved).unwrap();
        assert!(!reloaded.migrate_command_shortcuts());
        assert_eq!(reloaded.toggle_shortcut, "Ctrl+Shift+E");

        let mut custom: AppConfig = serde_json::from_str(old).unwrap();
        custom.accept_shortcut = "Cmd+K".into();
        custom.selection_trigger_mode = SelectionTriggerMode::Shortcut;
        custom.selection_shortcut = "Shift+Super+T".into();
        assert!(custom.migrate_command_shortcuts());
        assert_eq!(custom.accept_shortcut, "Cmd+K");
        assert_eq!(custom.toggle_shortcut, "Ctrl+Shift+E");
        assert!(crate::validate_shortcuts(&custom).is_ok());
    }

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
        assert_eq!(def.selection_trigger_mode, SelectionTriggerMode::SingleCtrl);
        assert_eq!(def.selection_shortcut, "Alt+Q");

        let mut custom = def.clone();
        custom.max_text_len = 2500;
        custom.overlay_max_lines = 9;
        custom.overlay_opacity = 10;
        custom.overlay_font_size = 30;
        custom.overlay_font_family = " ".to_string();
        custom.openai_compat.apply_profile(
            OpenAiProfileId::OpenAi,
            OpenAiProfileConfig {
                system_prompt: "   ".to_string(),
                ..OpenAiProfileConfig::default()
            },
        );
        let sanitized = custom.sanitized();
        assert_eq!(sanitized.max_text_len, 1000);
        assert_eq!(sanitized.overlay_max_lines, 5);
        assert_eq!(sanitized.overlay_opacity, 25);
        assert_eq!(sanitized.overlay_font_size, 20);
        assert_eq!(sanitized.overlay_font_family, "system");
        assert_eq!(
            sanitized.openai_compat.active().system_prompt,
            DEFAULT_OPENAI_SYSTEM_PROMPT
        );

        let from_empty: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(from_empty.echo_mode);
        assert_eq!(from_empty.selection_trigger_mode, SelectionTriggerMode::SingleCtrl);
        assert_eq!(from_empty.selection_shortcut, "Alt+Q");

        let with_alt: AppConfig = serde_json::from_str(r#"{"selectionTriggerMode":"singleAlt"}"#).unwrap();
        assert_eq!(with_alt.selection_trigger_mode, SelectionTriggerMode::SingleAlt);

        let command: AppConfig =
            serde_json::from_str(r#"{"selectionTriggerMode":"singleCommand"}"#).unwrap();
        assert_eq!(serde_json::to_value(&command).unwrap()["selectionTriggerMode"], "singleCommand");
        #[cfg(target_os = "macos")]
        assert_eq!(command.sanitized().selection_trigger_mode, SelectionTriggerMode::SingleCommand);
        #[cfg(not(target_os = "macos"))]
        assert_eq!(command.sanitized().selection_trigger_mode, SelectionTriggerMode::SingleCtrl);

        let mut from_legacy: AppConfig =
            serde_json::from_str(r#"{"fallbackCaptureShortcut":"Alt+T","echoMode":false,"blacklist":["custom.exe"]}"#).unwrap();
        assert!(!from_legacy.echo_mode);
        assert_eq!(from_legacy.accept_shortcut, DEFAULT_SHORTCUTS.0);
        assert_eq!(from_legacy.blacklist_defaults_version, 0);
        assert!(from_legacy.apply_default_blacklist_migration());
        assert_eq!(from_legacy.blacklist_defaults_version, CURRENT_BLACKLIST_DEFAULTS_VERSION);

        #[cfg(target_os = "macos")]
        let (expected_ide, expected_vscode) = ("com.jetbrains.intellij", "com.microsoft.VSCode");
        #[cfg(not(target_os = "macos"))]
        let (expected_ide, expected_vscode) = ("idea64.exe", "code.exe");

        assert!(from_legacy.blacklist.iter().any(|x| x.eq_ignore_ascii_case("custom.exe")));
        assert!(from_legacy.blacklist.iter().any(|x| x.eq_ignore_ascii_case(expected_ide)));
        assert!(from_legacy.blacklist.iter().any(|x| x.eq_ignore_ascii_case(expected_vscode)));
        assert!(!default_blacklist().iter().any(|x| crate::platform::is_own_app(x)));

        let mut v1_with_self: AppConfig = serde_json::from_str(
            r#"{"blacklistDefaultsVersion":1,"blacklist":["echotype.exe","io.github.listen3.echotype","code.exe"]}"#,
        )
        .unwrap();
        assert!(v1_with_self.apply_default_blacklist_migration());
        assert_eq!(v1_with_self.blacklist_defaults_version, CURRENT_BLACKLIST_DEFAULTS_VERSION);
        let v1_sanitized = v1_with_self.sanitized();
        assert!(!v1_sanitized.blacklist.iter().any(|x| crate::platform::is_own_app(x)));
        assert!(v1_sanitized.blacklist.iter().any(|x| x == "code.exe"));

        // After migration version is bumped, manual removals persist across future checks
        from_legacy.blacklist.retain(|x| !x.eq_ignore_ascii_case(expected_vscode));
        assert!(!from_legacy.apply_default_blacklist_migration());
        assert!(!from_legacy.blacklist.iter().any(|x| x.eq_ignore_ascii_case(expected_vscode)));
    }

    #[test]
    fn switching_image_providers_preserves_their_options() {
        let mut cfg: AppConfig = serde_json::from_str(r#"{
            "screenshotTranslate": {"mode":"cloud","provider":"bailian","bailian":{"workspaceId":"llm-test"}}
        }"#).unwrap();
        let shot = &mut cfg.screenshot_translate;
        assert_eq!(shot.youdao.translate_option, 0);
        assert!(shot.bailian.enhance_small_text);
        shot.bailian.enhance_small_text = false;
        shot.provider = ImageTranslateProviderId::Youdao;
        shot.youdao.translate_option = 4;
        let saved = serde_json::to_value(&cfg).unwrap();
        assert_eq!(saved["screenshotTranslate"]["provider"], "youdao");
        assert_eq!(saved["screenshotTranslate"]["youdao"]["translateOption"], 4);
        let mut next: AppConfig = serde_json::from_value(saved).unwrap();
        next.screenshot_translate.provider = ImageTranslateProviderId::Bailian;
        assert_eq!(next.screenshot_translate.bailian.workspace_id, "llm-test");
        assert!(!next.screenshot_translate.bailian.enhance_small_text);
        assert_eq!(next.screenshot_translate.youdao.translate_option, 4);
    }

    #[test]
    fn legacy_config_defaults_screenshot_translation_to_local_and_round_trips_cloud_mode() {
        let legacy: AppConfig = serde_json::from_str(
            r#"{"activeProvider":"tencent","tencent":{"region":"ap-shanghai","projectId":7}}"#,
        )
        .unwrap();
        assert_eq!(legacy.screenshot_translate.mode, ScreenshotTranslateMode::Local);
        assert_eq!(
            legacy.screenshot_translate.provider,
            ImageTranslateProviderId::Bailian
        );
        assert_eq!(legacy.screenshot_translate.target_lang, "auto");
        assert_eq!(
            legacy.screenshot_translate.bailian.model,
            "qwen-mt-image-2.0"
        );
        assert_eq!(legacy.screenshot_translate.bailian.region, "cn-beijing");

        let mut cloud = legacy.clone();
        cloud.screenshot_translate.mode = ScreenshotTranslateMode::Cloud;
        cloud.screenshot_translate.target_lang = " en ".into();
        cloud.screenshot_translate.bailian.model = "  ".into();
        cloud.screenshot_translate.bailian.region = "ap-southeast-1".into();
        cloud.screenshot_translate.bailian.workspace_id = " llm-abc123 ".into();
        let sanitized = cloud.sanitized();
        assert_eq!(sanitized.screenshot_translate.mode, ScreenshotTranslateMode::Cloud);
        assert_eq!(sanitized.screenshot_translate.target_lang, "en");
        assert_eq!(
            sanitized.screenshot_translate.bailian.model,
            "qwen-mt-image-2.0"
        );
        assert_eq!(sanitized.screenshot_translate.bailian.region, "ap-southeast-1");
        assert_eq!(sanitized.screenshot_translate.bailian.workspace_id, "llm-abc123");
        assert_eq!(sanitized.active_provider, ProviderId::Tencent);
        assert_eq!(sanitized.tencent.region, "ap-shanghai");
        assert_eq!(sanitized.tencent.project_id, 7);

        let json = serde_json::to_string(&sanitized).unwrap();
        let reloaded: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(reloaded.screenshot_translate, sanitized.screenshot_translate);
    }
}
