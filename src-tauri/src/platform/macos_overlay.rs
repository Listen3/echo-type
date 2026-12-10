use std::ffi::{c_char, CString};
use std::sync::OnceLock;

use anyhow::{anyhow, Result};
use tokio::sync::mpsc::Sender;

use super::macos::NativeRect;
use super::{NativeOverlayStatus, OverlayAction, OverlayPlacement, OverlayRenderState};
use crate::config::UiTheme;

static ACTIONS: OnceLock<Sender<OverlayAction>> = OnceLock::new();

const MENU_LANGS: &[&str] = &["zh", "en", "ja", "ko", "fr", "de", "es"];

#[repr(C)]
struct NativeOverlay {
    text: *const c_char,
    language: *const c_char,
    target_lang: *const c_char,
    font: *const c_char,
    app_id: *const c_char,
    status: u32,
    theme: u32,
    opacity: u32,
    lines: u32,
    size: u32,
    anchor: NativeRect,
    input_width: i32,
    pinned: bool,
    read_only: bool,
    echo_mode: bool,
}

extern "C" {
    fn echo_overlay_start(callback: extern "C" fn(i32, i32, i32));
    fn echo_overlay_render(overlay: *const NativeOverlay);
    fn echo_overlay_hide(fade: bool);
}

extern "C" fn action_received(action: i32, x: i32, y: i32) {
    let action = match action {
        0 => OverlayAction::Accept,
        1 => OverlayAction::Dismiss,
        2 => OverlayAction::CycleTargetLang,
        3 => OverlayAction::PinnedAt(x, y),
        4 => OverlayAction::Copy,
        5 => OverlayAction::Retranslate,
        6 => {
            let Some(code) = MENU_LANGS.get(x.max(0) as usize) else {
                return;
            };
            OverlayAction::SetTargetLang((*code).to_string())
        }
        7 => OverlayAction::ToggleEchoMode,
        8 => OverlayAction::PauseListening,
        9 => OverlayAction::ExcludeCurrentApp,
        10 => OverlayAction::ResetPin,
        11 => OverlayAction::OpenSettings,
        _ => return,
    };
    if let Some(tx) = ACTIONS.get() {
        let _ = tx.try_send(action);
    }
}

pub fn start(tx: Sender<OverlayAction>) -> Result<()> {
    ACTIONS
        .set(tx)
        .map_err(|_| anyhow!("macOS overlay already started"))?;
    unsafe { echo_overlay_start(action_received) };
    Ok(())
}

pub fn render(state: OverlayRenderState) {
    let status = match state.status {
        NativeOverlayStatus::Translating => 0,
        NativeOverlayStatus::Ready => 1,
        NativeOverlayStatus::Error => 2,
    };
    let trimmed = state.text.trim();
    let text = match (state.status, trimmed.is_empty()) {
        (NativeOverlayStatus::Error, true) => "翻译失败",
        (NativeOverlayStatus::Translating, true) => "正在翻译…",
        (_, true) => return,
        _ => trimmed,
    };
    let language = match state.target_lang.trim().to_ascii_lowercase().as_str() {
        "zh" | "zh-cn" | "zh-hans" => "中".to_string(),
        other => other.to_ascii_uppercase(),
    };
    let c_string = |value: &str| CString::new(value.replace('\0', "")).unwrap_or_default();
    let (text, language, target_lang, font, app_id) = (
        c_string(text),
        c_string(&language),
        c_string(&state.target_lang),
        c_string(&state.font_family),
        c_string(state.current_app_id.as_deref().unwrap_or("")),
    );
    let (pinned, anchor) = match state.placement {
        OverlayPlacement::Anchor(rect) => (false, rect.map(Into::into).unwrap_or_default()),
        OverlayPlacement::Pinned(x, y, _) => (
            true,
            NativeRect {
                x,
                y,
                ..NativeRect::default()
            },
        ),
    };
    let native = NativeOverlay {
        text: text.as_ptr(),
        language: language.as_ptr(),
        target_lang: target_lang.as_ptr(),
        font: font.as_ptr(),
        app_id: app_id.as_ptr(),
        status,
        theme: match state.theme {
            UiTheme::NativeLight => 0,
            UiTheme::WarmPaper => 1,
            UiTheme::RoseDawn => 2,
            UiTheme::MatchaLight => 3,
            UiTheme::Dracula => 4,
            UiTheme::Ghost => 5,
            UiTheme::MidnightInk => 6,
            UiTheme::GruvboxDark => 7,
        },
        opacity: state.opacity.into(),
        lines: state.max_lines.into(),
        size: state.font_size.into(),
        anchor,
        input_width: if state.read_only {
            0
        } else {
            state.placement.anchor().map_or(0, |rect| rect.width)
        },
        pinned,
        read_only: state.read_only,
        echo_mode: state.echo_mode,
    };
    // AppKit copies the strings before dispatching the update to the main thread.
    unsafe { echo_overlay_render(&native) };
}

pub fn hide(fade: bool) {
    unsafe { echo_overlay_hide(fade) };
}
