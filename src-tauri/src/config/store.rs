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
pub enum SelectionTriggerMode {
    #[default]
    SingleCtrl,
    DoubleCtrl,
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

pub const DEFAULT_OPENAI_SYSTEM_PROMPT: &str = "You are a precise real-time translator. Translate the user's input from {source} to {target}. Output ONLY the translated text with natural tone, preserving punctuation and formatting. Do not add explanations or quotes.";
pub const CURRENT_BLACKLIST_DEFAULTS_VERSION: u32 = 1;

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
        "com.echotype.app",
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
        "echotype.exe",
    ];
    items.iter().map(|s| (*s).to_string()).collect()
}

fn self_app_identifier() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "com.echotype.app"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "echotype.exe"
    }
}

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
    pub scope_mode: ScopeMode,
    pub blacklist: Vec<String>,
    #[serde(default = "legacy_blacklist_defaults_version")]
    pub blacklist_defaults_version: u32,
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
            scope_mode: ScopeMode::Blacklist,
            blacklist: default_blacklist(),
            blacklist_defaults_version: CURRENT_BLACKLIST_DEFAULTS_VERSION,
            whitelist: Vec::new(),
            max_text_len: 1000,
            deepl: DeepLConfig::default(),
            tencent: TencentConfig::default(),
            openai_compat: OpenAiCompatConfig::default(),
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
        for entry in default_blacklist() {
            if !self
                .blacklist
                .iter()
                .any(|existing| existing.trim().eq_ignore_ascii_case(&entry))
            {
                self.blacklist.push(entry);
            }
        }
        self.blacklist_defaults_version = CURRENT_BLACKLIST_DEFAULTS_VERSION;
        true
    }

    pub fn sanitized(mut self) -> Self {
        let self_id = self_app_identifier();
        if !self
            .blacklist
            .iter()
            .any(|p| p.trim().eq_ignore_ascii_case(self_id))
        {
            self.blacklist.push(self_id.to_string());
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
            match serde_json::from_str::<AppConfig>(&raw) {
                Ok(mut parsed) => {
                    let migrated = parsed.apply_default_blacklist_migration();
                    #[cfg(target_os = "macos")]
                    let migrated = parsed.migrate_command_shortcuts() || migrated;
                    let sanitized = parsed.sanitized();
                    if migrated {
                        if let Ok(json) = serde_json::to_string_pretty(&sanitized) {
                            let _ = fs::write(&path, json);
                        }
                    }
                    sanitized
                }
                Err(e) => {
                    log::warn!("Invalid config.json, using default: {}", e);
                    AppConfig::default()
                }
            }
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

    #[cfg(target_os = "macos")]
    pub fn secret_file_path(&self) -> PathBuf {
        self.path.with_file_name("secrets.json")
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
        assert_eq!(from_empty.selection_trigger_mode, SelectionTriggerMode::SingleCtrl);
        assert_eq!(from_empty.selection_shortcut, "Alt+Q");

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

        // After migration version is bumped, manual removals persist across future checks
        from_legacy.blacklist.retain(|x| !x.eq_ignore_ascii_case(expected_vscode));
        assert!(!from_legacy.apply_default_blacklist_migration());
        assert!(!from_legacy.blacklist.iter().any(|x| x.eq_ignore_ascii_case(expected_vscode)));
    }
}
