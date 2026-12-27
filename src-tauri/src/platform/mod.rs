pub mod autostart;
pub mod single_instance;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
mod ctrl_tap;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
mod macos_overlay;
#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(target_os = "windows")]
pub mod windows_overlay;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::Sender;

pub const BUNDLE_IDENTIFIER: &str = "io.github.listen3.echotype";

pub(crate) fn is_own_app(app_id: &str) -> bool {
    let app_id = app_id.trim();
    app_id.eq_ignore_ascii_case(BUNDLE_IDENTIFIER)
        || app_id.eq_ignore_ascii_case("echotype.exe")
        || app_id.eq_ignore_ascii_case("echotype")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Copy)]
pub enum OverlayPlacement {
    Anchor(Option<ScreenRect>),
    Pinned(i32, i32, Option<ScreenRect>),
}

impl OverlayPlacement {
    pub fn new(pinned: Option<(i32, i32)>, anchor: Option<ScreenRect>) -> Self {
        match pinned {
            Some((x, y)) => Self::Pinned(x, y, anchor),
            None => Self::Anchor(anchor),
        }
    }

    pub fn anchor(self) -> Option<ScreenRect> {
        match self {
            Self::Anchor(rect) | Self::Pinned(_, _, rect) => rect,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadCapability {
    FullText,
    Unsupported,
}

#[derive(Debug, Clone)]
pub struct FocusedInputContext {
    pub app_id: String,
    // Identity of the editing target at capture time, never a cache key.
    pub focus_id: u64,
    pub text: String,
    pub placeholder_hint: Option<String>,
    pub input_rect: Option<ScreenRect>,
    pub is_password: bool,
    pub is_editable: bool,
    pub capability: ReadCapability,
}

#[derive(Debug, Clone)]
pub enum InputSignal {
    ForegroundChanged,
    FocusChanged,
    ValueChanged,
    TextSelectionChanged,
    ImeComposing,
    ImeChanged,
    ImeEnded,
    KeyActivity,
    DeleteActivity,
    EnterPressed,
    EscapePressed,
    CtrlSoloTap(u64),
    CtrlTapInterrupted,
    AltSoloTap,
    #[cfg(target_os = "macos")]
    CommandSoloTap,
    OutsideClick,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionStatus {
    pub accessibility_granted: bool,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeOverlayStatus {
    Translating,
    Ready,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayAction {
    Accept,
    Dismiss,
    CycleTargetLang,
    PinnedAt(i32, i32),
    Copy,
    Retranslate,
    SetTargetLang(String),
    ToggleEchoMode,
    PauseListening,
    ExcludeCurrentApp,
    ResetPin,
    OpenSettings,
}

#[derive(Debug, Clone)]
pub struct OverlayRenderState {
    pub status: NativeOverlayStatus,
    pub target_lang: String,
    pub text: String,
    pub theme: crate::config::UiTheme,
    pub opacity: u8,
    pub max_lines: u8,
    pub font_family: String,
    pub font_size: u8,
    pub placement: OverlayPlacement,
    pub read_only: bool,
    pub current_app_id: Option<String>,
    pub echo_mode: bool,
}

pub trait PlatformBridge: Send + Sync {
    fn get_focused_context(&self) -> Result<Option<FocusedInputContext>>;
    fn start_watcher(&self, tx: Sender<InputSignal>) -> Result<()>;
    fn start_overlay_host(&self, action_tx: Sender<OverlayAction>) -> Result<()>;
    fn replace_text_checked(&self, translated: &str, source: &str, app_id: &str, focus_id: u64) -> Result<()>;
    fn capture_via_clipboard(&self) -> Result<Option<FocusedInputContext>>;
    fn capture_selected_text(&self) -> Result<Option<FocusedInputContext>> {
        Ok(None)
    }
    fn copy_to_clipboard(&self, _text: &str) -> Result<()> {
        Ok(())
    }
    fn has_active_selection(&self) -> Option<bool> {
        None
    }
    fn render_overlay(&self, state: OverlayRenderState) -> Result<()>;
    fn hide_native_overlay(&self, fade: bool) -> Result<()>;
    fn check_permissions(&self) -> PermissionStatus;
}

pub fn create_platform_bridge() -> Box<dyn PlatformBridge> {
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsBridge::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacosBridge::new())
    }
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxBridge::new())
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_filter_matches_the_packaged_bundle_identifier() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        assert_eq!(config["identifier"].as_str(), Some(BUNDLE_IDENTIFIER));
        assert!(is_own_app("IO.GITHUB.LISTEN3.ECHOTYPE"));
        assert!(!is_own_app("io.github.another.echotype"));
    }
}
