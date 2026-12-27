pub mod config;
pub mod core;
pub mod platform;
mod screenshot;
pub mod translator;
pub mod updater;

use serde::{Deserialize, Serialize};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::config::{
    AppConfig, ConfigStore, GuiTheme, OpenAiProfileConfig,
    OpenAiProfileId, ProviderId, ScreenshotTranslateConfig, SecretKind, SecretStatus, SecretStore,
    SelectionTriggerMode, UiTheme,
};
use crate::core::{LiveOverlayStyle, RuntimeStatus, StateMachine};
use crate::platform::{
    create_platform_bridge, InputSignal, OverlayAction, PermissionStatus, PlatformBridge,
};
use crate::translator::{
    is_provider_configured, openai_api_key, TranslateRequest, TranslatorProvider, TranslatorRouter,
};

pub struct AppState {
    pub config_store: Arc<ConfigStore>,
    pub secrets: Arc<SecretStore>,
    pub router: Arc<TranslatorRouter>,
    pub bridge: Arc<Box<dyn PlatformBridge>>,
    pub state_machine: Arc<StateMachine>,
    pub shortcuts_paused: AtomicBool,
    pub settings_ready: AtomicBool,
    pub pending_open_update_modal: AtomicBool,
    pub cached_update: Arc<tokio::sync::RwLock<Option<updater::UpdateInfo>>>,
    screenshot: screenshot::ScreenshotState,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestConnectionResult {
    pub ok: bool,
    pub latency_ms: u128,
    pub sample_output: Option<String>,
    pub error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenAiProfileDraft {
    profile_id: OpenAiProfileId,
    profile: OpenAiProfileConfig,
    api_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImageTranslateDraft {
    config: ScreenshotTranslateConfig,
    api_key: Option<String>,
    app_id: Option<String>,
}

fn configured_provider(
    state: &AppState,
    config: &AppConfig,
) -> Result<Arc<dyn TranslatorProvider>, String> {
    if !is_provider_configured(config, &state.secrets) {
        return Err("请先配置并应用翻译引擎".into());
    }
    state
        .router
        .build_provider(config, &state.config_store, &state.secrets)
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn set_trial_input_active(state: State<'_, AppState>, active: bool) -> Result<(), String> {
    state.state_machine.set_trial_input_active(active).await;
    Ok(())
}

#[tauri::command]
async fn trial_input_changed(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), String> {
    if window.label() == "settings" {
        state.state_machine.trial_input_changed().await;
    }
    Ok(())
}

#[tauri::command]
fn get_config(state: State<'_, AppState>) -> AppConfig {
    state.config_store.get()
}

#[tauri::command]
async fn save_config(
    app: AppHandle,
    state: State<'_, AppState>,
    mut next_config: AppConfig,
    activate_provider: Option<ProviderId>,
) -> Result<AppConfig, String> {
    validate_shortcuts(&next_config)?;
    let saved = state
        .config_store
        .update(|current| {
            next_config.openai_compat = current.openai_compat.clone();
            next_config.active_provider = activate_provider.unwrap_or(current.active_provider);
            *current = next_config;
        })
        .map_err(|e| e.to_string())?;
    state.state_machine.clear_cache();
    state.shortcuts_paused.store(false, Ordering::SeqCst);
    register_shortcuts(&app, &saved);
    let _ = app.emit("config:updated", &saved);
    if let Some(win) = app.get_webview_window("settings") {
        let is_dark = resolve_settings_is_dark(saved.gui_theme);
        let _ = win.set_theme(gui_theme_to_tauri_theme(saved.gui_theme));
        let _ = win.set_background_color(Some(settings_window_bg_color(is_dark)));
    }
    state.state_machine.on_config_updated(&saved).await;
    state.state_machine.refresh_overlay_appearance().await;
    Ok(saved)
}

#[tauri::command]
async fn save_openai_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    draft: OpenAiProfileDraft,
) -> Result<(AppConfig, SecretStatus), String> {
    let saved = state
        .config_store
        .apply_openai_profile(
            draft.profile_id,
            draft.profile,
            draft.api_key.as_deref(),
            &state.secrets,
        )
        .map_err(|err| err.to_string())?;
    state.state_machine.reset_translation().await;
    let _ = app.emit("config:updated", &saved);
    state.router.warmup_connection_async(&saved, &state.secrets);
    Ok((saved, state.secrets.status()))
}

#[tauri::command]
fn set_shortcuts_paused(app: AppHandle, state: State<'_, AppState>, paused: bool) {
    let was_paused = state.shortcuts_paused.swap(paused, Ordering::SeqCst);
    if paused {
        let _ = app.global_shortcut().unregister_all();
        #[cfg(windows)]
        platform::windows::set_accept_shortcut("");
    } else if was_paused {
        let cfg = state.config_store.get();
        register_shortcuts(&app, &cfg);
    }
}

#[tauri::command]
fn save_secret(state: State<'_, AppState>, kind: SecretKind, value: String) -> Result<SecretStatus, String> {
    state
        .secrets
        .set(kind, &value)
        .map_err(|e| e.to_string())?;
    state.state_machine.clear_cache();
    Ok(state.secrets.status())
}

#[tauri::command]
fn delete_secret(state: State<'_, AppState>, kind: SecretKind) -> Result<SecretStatus, String> {
    state.secrets.delete(kind).map_err(|e| e.to_string())?;
    state.state_machine.clear_cache();
    Ok(state.secrets.status())
}

#[tauri::command]
fn get_secret_status(state: State<'_, AppState>) -> SecretStatus {
    state.secrets.status()
}

#[tauri::command]
fn get_autostart() -> Result<bool, String> {
    crate::platform::autostart::is_autostart_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_autostart(enabled: bool) -> Result<bool, String> {
    crate::platform::autostart::set_autostart_enabled(enabled).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_permissions(state: State<'_, AppState>) -> PermissionStatus {
    state.bridge.check_permissions()
}

#[tauri::command]
fn open_macos_permission_settings() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn()
            .map_err(|error| error.to_string())?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("此设置仅适用于 macOS".to_string())
    }
}

#[tauri::command]
async fn get_runtime_status(state: State<'_, AppState>) -> Result<RuntimeStatus, String> {
    Ok(state.state_machine.runtime_status().await)
}

#[tauri::command]
async fn test_provider_connection(
    state: State<'_, AppState>,
    provider_id: ProviderId,
    draft_config: Option<AppConfig>,
    openai_draft: Option<OpenAiProfileDraft>,
) -> Result<TestConnectionResult, String> {
    let cfg = draft_config.unwrap_or_else(|| state.config_store.get());
    let provider = match (provider_id, openai_draft) {
        (ProviderId::OpenAiCompat, Some(draft)) => Ok(state.router.build_openai_provider(
            draft.profile_id,
            draft.profile,
            draft.api_key.as_deref(),
            &state.secrets,
        )),
        (ProviderId::OpenAiCompat, None) => state.config_store.with_current(|current| {
            state.router.build_provider_for(provider_id, current, &state.secrets)
        }),
        _ => state
            .router
            .build_provider_for(provider_id, &cfg, &state.secrets),
    };
    let provider = match provider {
        Ok(p) => p,
        Err(e) => {
            return Ok(TestConnectionResult {
                ok: false,
                latency_ms: 0,
                sample_output: None,
                error: Some(e.to_string()),
            });
        }
    };

    let req = TranslateRequest {
        text: "你好，很高兴认识你。".to_string(),
        source_lang: "zh".to_string(),
        target_lang: "en".to_string(),
    };
    let started = Instant::now();
    let res = tokio::time::timeout(
        Duration::from_secs(30),
        provider.translate_stream(req, Box::new(|_| {}), CancellationToken::new()),
    )
    .await
    .map_err(|_| "测试请求超时，请检查网络或配置".to_string())?;
    let latency_ms = started.elapsed().as_millis();

    match res {
        Ok(out) => Ok(TestConnectionResult {
            ok: true,
            latency_ms,
            sample_output: Some(out),
            error: None,
        }),
        Err(e) => Ok(TestConnectionResult {
            ok: false,
            latency_ms,
            sample_output: None,
            error: Some(e.to_string()),
        }),
    }
}

#[tauri::command]
async fn test_image_translation_connection(
    state: State<'_, AppState>,
    draft: Option<ImageTranslateDraft>,
) -> Result<TestConnectionResult, String> {
    use crate::translator::image::{build_synthetic_test_image, ImageTranslateRequest};

    let mut cfg = state.config_store.get();
    let (key, id) = if let Some(draft) = draft {
        cfg.screenshot_translate = draft.config;
        (draft.api_key, draft.app_id)
    } else {
        (None, None)
    };
    let provider = screenshot::image_provider(&state, &cfg, key.as_deref(), id.as_deref())?;
    let img_cfg = &cfg.screenshot_translate;
    let target_lang = if img_cfg.target_lang.trim().eq_ignore_ascii_case("en")
        || img_cfg.target_lang.trim().eq_ignore_ascii_case("auto")
        || img_cfg.target_lang.trim().is_empty()
    {
        "zh".to_string()
    } else {
        img_cfg.target_lang.clone()
    };
    let req = ImageTranslateRequest {
        image: build_synthetic_test_image(),
        source_lang: "en".to_string(),
        target_lang,
    };
    let started = Instant::now();
    let res = tokio::time::timeout(
        Duration::from_secs(30),
        provider.translate_image(req, CancellationToken::new()),
    )
    .await;
    let latency_ms = started.elapsed().as_millis();

    match res {
        Ok(Ok(out)) => Ok(TestConnectionResult {
            ok: true,
            latency_ms,
            sample_output: Some(format!("译图返回正常（{} KB）", (out.bytes.len() + 512) / 1024)),
            error: None,
        }),
        Ok(Err(e)) => Ok(TestConnectionResult {
            ok: false,
            latency_ms,
            sample_output: None,
            error: Some(e.to_string()),
        }),
        Err(_) => Ok(TestConnectionResult {
            ok: false,
            latency_ms,
            sample_output: None,
            error: Some("测试请求超时，请检查网络或配置".into()),
        }),
    }
}

#[tauri::command]
async fn list_openai_models(
    state: State<'_, AppState>,
    profile_id: OpenAiProfileId,
    base_url: String,
    draft_api_key: Option<String>,
) -> Result<Vec<String>, String> {
    let api_key = openai_api_key(profile_id, draft_api_key.as_deref(), &state.secrets);

    tokio::time::timeout(
        Duration::from_secs(30),
        state.router.list_openai_models(&base_url, &api_key),
    )
    .await
    .map_err(|_| "获取模型列表超时，请检查网络或配置".to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn accept_translation(state: State<'_, AppState>) -> Result<(), String> {
    state.state_machine.accept_current().await
}

#[tauri::command]
async fn dismiss_overlay(state: State<'_, AppState>) -> Result<(), String> {
    state.state_machine.dismiss().await;
    Ok(())
}

#[tauri::command]
async fn cycle_target_lang(state: State<'_, AppState>) -> Result<String, String> {
    state.state_machine.cycle_target_lang().await
}

#[tauri::command]
async fn toggle_enabled(app: AppHandle, state: State<'_, AppState>) -> Result<bool, String> {
    let updated = state
        .config_store
        .update(|cfg| {
            cfg.enabled = !cfg.enabled;
        })
        .map_err(|e| e.to_string())?;
    if !updated.enabled {
        state.state_machine.dismiss().await;
    }
    let _ = app.emit("config:updated", &updated);
    Ok(updated.enabled)
}

#[tauri::command]
fn open_settings(app: AppHandle) {
    show_settings_window(&app);
}

#[tauri::command]
fn settings_window_ready(app: AppHandle, state: State<'_, AppState>) {
    state.settings_ready.store(true, Ordering::SeqCst);
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

#[tauri::command]
async fn check_for_updates(state: State<'_, AppState>) -> Result<updater::UpdateInfo, String> {
    let info = updater::check_latest_release()
        .await
        .map_err(|e| e.to_string())?;
    let mut guard = state.cached_update.write().await;
    *guard = Some(info.clone());
    Ok(info)
}

#[tauri::command]
async fn download_and_install_update(
    app: AppHandle,
    download_url: String,
    asset_name: String,
) -> Result<(), String> {
    updater::download_and_install_update(&app, &download_url, &asset_name)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn open_release_page(url: Option<String>) -> Result<(), String> {
    updater::open_release_page(url.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
async fn preview_overlay(state: State<'_, AppState>) -> Result<(), String> {
    state.state_machine.preview_sample_overlay().await;
    Ok(())
}

#[tauri::command]
async fn update_overlay_live_style(
    state: State<'_, AppState>,
    opacity: Option<u8>,
    font_family: Option<String>,
    font_size: Option<u8>,
    theme: Option<UiTheme>,
    max_lines: Option<u8>,
) -> Result<(), String> {
    state
        .state_machine
        .update_live_style(LiveOverlayStyle {
            opacity,
            font_family,
            font_size,
            theme,
            max_lines,
        })
        .await;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsBootstrap {
    config: AppConfig,
    secrets: SecretStatus,
    autostart: bool,
    is_dark: bool,
    app_version: String,
    cached_update: Option<updater::UpdateInfo>,
    open_update_modal: bool,
}

#[cfg(target_os = "windows")]
fn system_prefers_dark() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        REG_DWORD, REG_VALUE_TYPE,
    };

    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
        .encode_utf16()
        .collect();
    let val_name: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
    let mut hkey = HKEY::default();
    let open_err = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if open_err != ERROR_SUCCESS {
        return false;
    }

    let mut val_type = REG_VALUE_TYPE::default();
    let mut data = [0u8; 4];
    let mut data_len: u32 = 4;
    let query_err = unsafe {
        let res = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            Some(&mut val_type),
            Some(data.as_mut_ptr()),
            Some(&mut data_len),
        );
        let _ = RegCloseKey(hkey);
        res
    };

    if query_err == ERROR_SUCCESS && val_type == REG_DWORD && data_len == 4 {
        u32::from_le_bytes(data) == 0
    } else {
        false
    }
}

#[cfg(target_os = "macos")]
fn system_prefers_dark() -> bool {
    platform::macos::system_prefers_dark()
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn system_prefers_dark() -> bool {
    false
}

fn resolve_settings_is_dark(gui_theme: GuiTheme) -> bool {
    match gui_theme {
        GuiTheme::Dark => true,
        GuiTheme::Light => false,
        GuiTheme::System => system_prefers_dark(),
    }
}

fn settings_window_bg_color(is_dark: bool) -> tauri::window::Color {
    if is_dark {
        tauri::window::Color(0x24, 0x25, 0x29, 255)
    } else {
        tauri::window::Color(0xea, 0xed, 0xf2, 255)
    }
}

fn gui_theme_to_tauri_theme(gui_theme: GuiTheme) -> Option<tauri::Theme> {
    match gui_theme {
        GuiTheme::Dark => Some(tauri::Theme::Dark),
        GuiTheme::Light => Some(tauri::Theme::Light),
        GuiTheme::System => None,
    }
}

fn build_settings_bootstrap_script(bootstrap: &SettingsBootstrap) -> Option<String> {
    let json = serde_json::to_string(bootstrap).ok()?;
    let safe_json = json
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    Some(format!("window.__ECHOTYPE_BOOTSTRAP__ = {};", safe_json))
}

pub(crate) fn show_settings_window(app: &AppHandle) {
    let state = app.state::<AppState>();
    if let Some(win) = app.get_webview_window("settings") {
        if state.settings_ready.load(Ordering::SeqCst) {
            let _ = win.show();
            let _ = win.unminimize();
            let _ = win.set_focus();
        }
        return;
    }

    state.settings_ready.store(false, Ordering::SeqCst);
    let cfg = state.config_store.get();
    let is_dark = resolve_settings_is_dark(cfg.gui_theme);
    let open_update_modal = state.pending_open_update_modal.swap(false, Ordering::SeqCst);
    let cached_update = state
        .cached_update
        .try_read()
        .ok()
        .and_then(|g| g.clone());
    let bootstrap = SettingsBootstrap {
        config: cfg.clone(),
        secrets: state.secrets.status(),
        autostart: crate::platform::autostart::is_autostart_enabled().unwrap_or(false),
        is_dark,
        app_version: updater::CURRENT_VERSION.to_string(),
        cached_update,
        open_update_modal,
    };

    let mut builder = tauri::WebviewWindowBuilder::new(
        app,
        "settings",
        tauri::WebviewUrl::App("settings.html".into()),
    )
    .title("EchoType Settings")
    .inner_size(840.0, 620.0)
    .min_inner_size(720.0, 520.0)
    .resizable(true)
    .center()
    .visible(false)
    .theme(gui_theme_to_tauri_theme(cfg.gui_theme))
    .background_color(settings_window_bg_color(is_dark));

    if let Some(script) = build_settings_bootstrap_script(&bootstrap) {
        builder = builder.initialization_script(&script);
    }

    match builder.build() {
        Ok(_win) => {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(600)).await;
                if !handle
                    .state::<AppState>()
                    .settings_ready
                    .swap(true, Ordering::SeqCst)
                {
                    if let Some(win) = handle.get_webview_window("settings") {
                        let _ = win.show();
                        let _ = win.unminimize();
                        let _ = win.set_focus();
                    }
                }
            });
        }
        Err(e) => {
            log::warn!("Failed to create settings window: {}", e);
        }
    }
}

fn validate_combo_shortcut(label: &str, raw: &str) -> Result<Option<Shortcut>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parsed = Shortcut::from_str(trimmed)
        .map_err(|_| format!("{} 格式无效：{}", label, trimmed))?;
    if parsed.mods.is_empty() {
        return Err(format!(
            "{} 必须为组合快捷键（需包含 Ctrl / Alt / Shift / Win），不能使用单个按键",
            label
        ));
    }
    Ok(Some(parsed))
}

fn validate_shortcuts(config: &AppConfig) -> Result<(), String> {
    let mut entries: Vec<(&str, &str)> = vec![
        ("翻译 / 替换快捷键", config.accept_shortcut.as_str()),
        ("全局暂停 / 恢复快捷键", config.toggle_shortcut.as_str()),
        ("截图翻译快捷键", config.screenshot_shortcut.as_str()),
    ];
    if config.selection_trigger_mode == SelectionTriggerMode::Shortcut {
        entries.push(("划词翻译快捷键", config.selection_shortcut.as_str()));
    }
    let mut seen: Vec<(&str, Shortcut)> = Vec::new();
    for (label, raw) in entries {
        if let Some(parsed) = validate_combo_shortcut(label, raw)? {
            if let Some((other_label, _)) = seen.iter().find(|(_, s)| *s == parsed) {
                return Err(format!("{} 与「{}」重复，请改用其他组合键", label, other_label));
            }
            seen.push((label, parsed));
        }
    }
    Ok(())
}

fn screenshot_shortcut_conflicts(config: &AppConfig) -> bool {
    let Ok(screenshot) = config.screenshot_shortcut.parse::<Shortcut>() else { return false; };
    let selection = if config.selection_trigger_mode == SelectionTriggerMode::Shortcut {
        config.selection_shortcut.as_str()
    } else {
        ""
    };
    [config.accept_shortcut.as_str(), config.toggle_shortcut.as_str(), selection]
        .into_iter()
        .filter_map(|key| key.parse::<Shortcut>().ok())
        .any(|key| key == screenshot)
}

fn register_shortcuts(app: &AppHandle, config: &AppConfig) {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    #[cfg(windows)]
    platform::windows::set_accept_shortcut("");

    let accept_key = config.accept_shortcut.clone();
    if !accept_key.trim().is_empty() {
        if let Err(e) = gs.on_shortcut(accept_key.as_str(), |app_handle, _shortcut, event| {
            if event.state() == ShortcutState::Pressed {
                let handle = app_handle.clone();
                tauri::async_runtime::spawn(async move {
                    let st = handle.state::<AppState>();
                    let _ = st.state_machine.handle_accept_shortcut().await;
                });
            }
        }) {
            log::warn!("Failed to register accept shortcut {}: {}", accept_key, e);
        } else {
            #[cfg(windows)]
            platform::windows::set_accept_shortcut(&accept_key);
        }
    }

    let toggle_key = config.toggle_shortcut.clone();
    if !toggle_key.trim().is_empty() {
        if let Err(e) = gs.on_shortcut(toggle_key.as_str(), |app_handle, _shortcut, event| {
            if event.state() == ShortcutState::Pressed {
                let handle = app_handle.clone();
                tauri::async_runtime::spawn(async move {
                    let st = handle.state::<AppState>();
                    if let Ok(updated) = st.config_store.update(|c| c.enabled = !c.enabled) {
                        if !updated.enabled {
                            st.state_machine.dismiss().await;
                        }
                        let _ = handle.emit("config:updated", &updated);
                    }
                });
            }
        }) {
            log::warn!("Failed to register toggle shortcut {}: {}", toggle_key, e);
        }
    }

    if config.selection_trigger_mode == SelectionTriggerMode::Shortcut {
        let sel_key = config.selection_shortcut.clone();
        if !sel_key.trim().is_empty() {
            if let Err(e) = gs.on_shortcut(sel_key.as_str(), |app_handle, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let handle = app_handle.clone();
                    tauri::async_runtime::spawn(async move {
                        let st = handle.state::<AppState>();
                        st.state_machine.trigger_selection_translate().await;
                    });
                }
            }) {
                log::warn!("Failed to register selection shortcut {}: {}", sel_key, e);
            }
        }
    }
    if !config.screenshot_shortcut.is_empty() {
        if let Err(error) = gs.on_shortcut(
            config.screenshot_shortcut.as_str(),
            |app, _, event| {
                if event.state() == ShortcutState::Pressed {
                    screenshot::launch(app.clone());
                }
            },
        ) {
            log::warn!("Failed to register screenshot shortcut: {error}");
        }
    }
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let toggle_item = MenuItemBuilder::with_id("toggle", "启用 / 暂停边写边译").build(app)?;
    let echo_mode_item =
        MenuItemBuilder::with_id("toggle_echo_mode", "切换回声模式（自动 / 手动）").build(app)?;
    let lang_en = MenuItemBuilder::with_id("lang_en", "目标语种: English (en)").build(app)?;
    let lang_zh = MenuItemBuilder::with_id("lang_zh", "目标语种: 中文 (zh)").build(app)?;
    let lang_ja = MenuItemBuilder::with_id("lang_ja", "目标语种: 日本語 (ja)").build(app)?;
    let lang_ko = MenuItemBuilder::with_id("lang_ko", "目标语种: 한국어 (ko)").build(app)?;
    let lang_menu = SubmenuBuilder::with_id(app, "lang_sub", "切换目标语种")
        .items(&[&lang_en, &lang_zh, &lang_ja, &lang_ko])
        .build()?;
    let settings_item = MenuItemBuilder::with_id("settings", "打开设置").build(app)?;
    let screenshot_item = MenuItemBuilder::with_id("screenshot", "截图翻译").build(app)?;
    let check_updates_item = MenuItemBuilder::with_id("check_updates", "检查更新").build(app)?;
    let quit_item = MenuItemBuilder::with_id("quit", "退出 EchoType").build(app)?;

    let menu = MenuBuilder::new(app)
        .items(&[
            &toggle_item,
            &echo_mode_item,
            &lang_menu,
            &settings_item,
            &screenshot_item,
            &check_updates_item,
        ])
        .separator()
        .item(&quit_item)
        .build()?;

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .tooltip("EchoType - 回声译")
        .menu(&menu)
        .show_menu_on_left_click(false);

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder
        .on_menu_event(|app_handle, event| {
            let id = event.id().as_ref();
            match id {
                "toggle" => {
                    let handle = app_handle.clone();
                    tauri::async_runtime::spawn(async move {
                        let st = handle.state::<AppState>();
                        if let Ok(updated) = st.config_store.update(|c| c.enabled = !c.enabled) {
                            if !updated.enabled {
                                st.state_machine.dismiss().await;
                            }
                            let _ = handle.emit("config:updated", &updated);
                        }
                    });
                }
                "toggle_echo_mode" => {
                    let handle = app_handle.clone();
                    tauri::async_runtime::spawn(async move {
                        let st = handle.state::<AppState>();
                        if let Ok(updated) = st.config_store.update(|c| c.echo_mode = !c.echo_mode)
                        {
                            st.state_machine.on_config_updated(&updated).await;
                            let _ = handle.emit("config:updated", &updated);
                        }
                    });
                }
                "lang_en" | "lang_zh" | "lang_ja" | "lang_ko" => {
                    let target = id.trim_start_matches("lang_").to_string();
                    let handle = app_handle.clone();
                    tauri::async_runtime::spawn(async move {
                        let st = handle.state::<AppState>();
                        if let Ok(updated) =
                            st.config_store.update(|c| c.target_lang = target.clone())
                        {
                            let _ = handle.emit("config:updated", &updated);
                            st.state_machine.retranslate_current().await;
                        }
                    });
                }
                "settings" => show_settings_window(app_handle),
                "screenshot" => screenshot::launch(app_handle.clone()),
                "check_updates" => {
                    let st = app_handle.state::<AppState>();
                    if app_handle.get_webview_window("settings").is_some()
                        && st.settings_ready.load(Ordering::SeqCst)
                    {
                        show_settings_window(app_handle);
                        let _ = app_handle.emit("update:open-check", ());
                    } else {
                        st.pending_open_update_modal.store(true, Ordering::SeqCst);
                        show_settings_window(app_handle);
                    }
                }
                "quit" => app_handle.exit(0),
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_settings_window(tray.app_handle());
            }
        })
        .build(app)?;

    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let Some(instance_guard) = platform::single_instance::acquire_or_notify() else {
        return;
    };

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(|app| {
            let handle = app.handle().clone();
            let config_store =
                Arc::new(ConfigStore::load_or_default().expect("failed to load config"));
            #[cfg(target_os = "macos")]
            let secrets = Arc::new(SecretStore::new(config_store.secret_file_path()));
            #[cfg(not(target_os = "macos"))]
            let secrets = Arc::new(SecretStore::new());
            if let Some(id) = config_store.get().openai_compat.legacy_key_profile {
                let migration = secrets.migrate_openai_key(id).and_then(|()| {
                    config_store.update(|cfg| cfg.openai_compat.legacy_key_profile = None)
                });
                if let Err(err) = migration {
                    log::warn!("Failed to migrate the legacy OpenAI credential: {err}");
                }
            }
            let router = Arc::new(TranslatorRouter::new());
            let bridge = Arc::new(create_platform_bridge());

            let state_machine = StateMachine::new(
                handle.clone(),
                Arc::clone(&config_store),
                Arc::clone(&secrets),
                Arc::clone(&router),
                Arc::clone(&bridge),
            );

            let (action_tx, action_rx) = mpsc::channel::<OverlayAction>(32);
            if let Err(e) = bridge.start_overlay_host(action_tx) {
                log::warn!("Native overlay host failed to start: {}", e);
            }

            let (tx, rx) = mpsc::channel::<InputSignal>(256);
            if let Err(e) = bridge.start_watcher(tx) {
                log::warn!("Platform input watcher failed to start: {}", e);
            }
            state_machine.start(rx, action_rx);

            let cfg_snapshot = config_store.get();
            if cfg_snapshot.enabled {
                Arc::clone(&router).warmup_connection_async(&cfg_snapshot, &secrets);
            }
            let secrets_warmup = Arc::clone(&secrets);
            tauri::async_runtime::spawn_blocking(move || {
                let _ = secrets_warmup.status();
            });
            let cached_update = Arc::new(tokio::sync::RwLock::new(None));
            app.manage(AppState {
                config_store,
                secrets,
                router,
                bridge,
                state_machine,
                shortcuts_paused: AtomicBool::new(false),
                settings_ready: AtomicBool::new(false),
                pending_open_update_modal: AtomicBool::new(false),
                cached_update: Arc::clone(&cached_update),
                screenshot: screenshot::ScreenshotState::default(),
            });

            setup_tray(&handle)?;
            register_shortcuts(&handle, &cfg_snapshot);
            let update_handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_secs(5)).await;
                if let Ok(info) = updater::check_latest_release().await {
                    {
                        let st = update_handle.state::<AppState>();
                        let mut guard = st.cached_update.write().await;
                        *guard = Some(info.clone());
                    }
                    if info.has_update {
                        let _ = update_handle.emit("update:available", &info);
                    }
                }
            });
            let is_autostart = std::env::args().any(|a| a == platform::autostart::AUTOSTART_ARG);
            if !is_autostart {
                show_settings_window(&handle);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "screenshot" && matches!(event, WindowEvent::Destroyed) {
                window.state::<AppState>().screenshot.destroyed();
            }
            if window.label() == "settings" {
                if let WindowEvent::Destroyed = event {
                    let handle = window.app_handle().clone();
                    let st = handle.state::<AppState>();
                    st.settings_ready.store(false, Ordering::SeqCst);
                    if st.shortcuts_paused.swap(false, Ordering::SeqCst) {
                        let cfg = st.config_store.get();
                        register_shortcuts(&handle, &cfg);
                    }
                    tauri::async_runtime::spawn(async move {
                        let sm = &handle.state::<AppState>().state_machine;
                        sm.set_trial_input_active(false).await;
                        sm.dismiss_if_preview().await;
                    });
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            save_config,
            save_openai_profile,
            set_shortcuts_paused,
            save_secret,
            delete_secret,
            get_secret_status,
            get_autostart,
            set_autostart,
            get_permissions,
            open_macos_permission_settings,
            get_runtime_status,
            test_provider_connection,
            set_trial_input_active,
            trial_input_changed,
            screenshot::screen_capture_permission,
            screenshot::start_screenshot,
            screenshot::screenshot_ready,
            screenshot::crop_screenshot,
            screenshot::dismiss_screenshot,
            screenshot::translate_screenshot,
            screenshot::translate_screenshot_cloud,
            test_image_translation_connection,
            list_openai_models,
            accept_translation,
            dismiss_overlay,
            cycle_target_lang,
            toggle_enabled,
            open_settings,
            settings_window_ready,
            check_for_updates,
            download_and_install_update,
            open_release_page,
            preview_overlay,
            update_overlay_live_style,
        ])
        .build(tauri::generate_context!())
        .expect("error while building EchoType");

    let wake_handle = app.handle().clone();
    instance_guard.spawn_wake_listener(move || {
        let app_handle = wake_handle.clone();
        let _ = wake_handle.run_on_main_thread(move || {
            show_settings_window(&app_handle);
        });
    });

    app.run(move |_app_handle, event| {
        #[cfg(target_os = "macos")]
        if matches!(event, tauri::RunEvent::Reopen { .. }) {
            show_settings_window(_app_handle);
        }
        let _keep_alive = &instance_guard;
        if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
            if code.is_none() {
                api.prevent_exit();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_validation_requires_modifier_combo_and_uniqueness() {
        assert!(validate_combo_shortcut("测试", "Alt+Enter").is_ok());
        assert!(validate_combo_shortcut("测试", "Ctrl+Shift+Space").is_ok());
        assert!(validate_combo_shortcut("测试", "").is_ok());

        // Single-key shortcuts must be rejected
        assert!(validate_combo_shortcut("测试", "F8").is_err());
        assert!(validate_combo_shortcut("测试", "Enter").is_err());
        assert!(validate_combo_shortcut("测试", "A").is_err());

        // Duplicate shortcuts across fields must be rejected
        let mut cfg = AppConfig::default();
        cfg.accept_shortcut = "Ctrl+Shift+E".to_string();
        cfg.toggle_shortcut = "Ctrl+Shift+E".to_string();
        assert!(validate_shortcuts(&cfg).is_err());

        // Selection shortcut conflict only applies when selectionTriggerMode is Shortcut
        let mut sel_cfg = AppConfig::default();
        sel_cfg.selection_trigger_mode = SelectionTriggerMode::SingleCtrl;
        sel_cfg.selection_shortcut = sel_cfg.accept_shortcut.clone();
        assert!(validate_shortcuts(&sel_cfg).is_ok());
        sel_cfg.selection_trigger_mode = SelectionTriggerMode::Shortcut;
        assert!(validate_shortcuts(&sel_cfg).is_err());
    }

    #[test]
    fn bootstrap_script_and_bg_color_match_theme() {
        assert_eq!(
            settings_window_bg_color(true),
            tauri::window::Color(0x24, 0x25, 0x29, 255)
        );
        assert_eq!(
            settings_window_bg_color(false),
            tauri::window::Color(0xea, 0xed, 0xf2, 255)
        );

        let mut cfg = AppConfig::default();
        cfg.openai_compat.apply_profile(
            OpenAiProfileId::OpenAi,
            OpenAiProfileConfig {
                system_prompt: "line1\u{2028}line2\u{2029}end".to_string(),
                ..OpenAiProfileConfig::default()
            },
        );
        let bootstrap = SettingsBootstrap {
            config: cfg,
            secrets: SecretStatus {
                has_deepl_key: true,
                has_tencent_id: false,
                has_tencent_key: false,
                openai_key_profiles: [OpenAiProfileId::OpenAi].into(),
                image_translate_key_providers: Default::default(),
                has_youdao_app_id: false,
            },
            autostart: false,
            is_dark: true,
            app_version: "0.1.0".to_string(),
            cached_update: None,
            open_update_modal: false,
        };
        let script = build_settings_bootstrap_script(&bootstrap).expect("bootstrap script");
        assert!(script.starts_with("window.__ECHOTYPE_BOOTSTRAP__ = "));
        assert!(script.ends_with(';'));
        assert!(!script.contains('\u{2028}'));
        assert!(!script.contains('\u{2029}'));
        assert!(script.contains("\\u2028"));
        assert!(script.contains("\\u2029"));
        assert!(script.contains("\"isDark\":true"));
    }
}
