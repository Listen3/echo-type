use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, Mutex};
use tokio_util::sync::CancellationToken;

use crate::config::{
    AppConfig, ConfigStore, ProviderId, ScopeMode, SecretStore, SelectionTriggerMode, UiTheme,
};
use crate::core::cache::{CacheKey, TranslationCache};
use crate::core::filter::{
    count_han_chars, evaluate_context_with_trial, is_app_allowed_with_trial,
    is_unambiguous_pinyin_composition, looks_like_placeholder_hint, looks_like_standalone_pinyin,
    slice_for_translation, FilterDecision, SlicedText,
};
use crate::core::lang_detect::resolve_lang_pair;
use crate::platform::{
    is_own_app, FocusedInputContext, InputSignal, NativeOverlayStatus, OverlayAction, OverlayPlacement,
    OverlayRenderState, PlatformBridge, ReadCapability, ScreenRect,
};
use crate::translator::{is_provider_configured, TranslateRequest, TranslatorRouter};

pub const MAX_FULL_REPLACE_CHARS: usize = 10_000;
const UIA_READ_CAP_CHARS: usize = 12_000;
const PREVIEW_TRANSLATE_TIMEOUT: Duration = Duration::from_secs(20);
const FULL_REPLACE_TRANSLATE_TIMEOUT: Duration = Duration::from_secs(120);

const REPLACE_LOCK_DURATION: Duration = Duration::from_millis(220);
const KEY_SETTLE_DELAY: Duration = Duration::from_millis(25);
const KEY_SETTLE_SECOND_DELAY: Duration = Duration::from_millis(75);
const KEY_SETTLE_THIRD_DELAY: Duration = Duration::from_millis(140);
const DELETE_SETTLE_FOURTH_DELAY: Duration = Duration::from_millis(180);
const ENTER_SETTLE_DELAYS_MS: &[u64] = &[50, 100, 160];
const SELECTION_SETTLE_DELAY: Duration = Duration::from_millis(35);
const IME_COMPOSING_MAX_AGE: Duration = Duration::from_millis(1800);
const EMPTY_FADE_DELAY: Duration = Duration::from_secs(2);
const SHORT_TEXT_FADE_DELAY: Duration = Duration::from_millis(600);
const ACTIVE_WATCH_INTERVAL: Duration = Duration::from_millis(120);
const DEFAULT_FAST_MT_DEBOUNCE_MS: u64 = 300;
const DEFAULT_LLM_DEBOUNCE_MS: u64 = 420;
const IME_STANDALONE_PINYIN_GRACE_MS: u64 = 450;
const DOUBLE_CTRL_TAP_WINDOW_MS: u64 = 420;
const TARGET_LANG_CYCLE: &[&str] = &["en", "zh", "ja", "ko"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OverlayStatus {
    Translating,
    Ready,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayPayload {
    pub status: OverlayStatus,
    pub source_lang: String,
    pub target_lang: String,
    pub original_text: String,
    pub translated_text: String,
    pub provider_name: String,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatus {
    pub enabled: bool,
    pub active_provider: ProviderId,
    pub target_lang: String,
    pub overlay_visible: bool,
    pub last_app_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct LiveOverlayStyle {
    pub opacity: Option<u8>,
    pub font_family: Option<String>,
    pub font_size: Option<u8>,
    pub theme: Option<UiTheme>,
    pub max_lines: Option<u8>,
}

#[derive(Debug, Clone, Copy)]
struct ScheduleOpts {
    force_immediate: bool,
    from_key_activity: bool,
    from_delete: bool,
    triggered_at: Instant,
}

impl ScheduleOpts {
    fn normal() -> Self {
        Self {
            force_immediate: false,
            from_key_activity: false,
            from_delete: false,
            triggered_at: Instant::now(),
        }
    }

    fn immediate() -> Self {
        Self {
            force_immediate: true,
            from_key_activity: false,
            from_delete: false,
            triggered_at: Instant::now(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ReadyReplacement {
    Direct { translation: String, source: String },
    TruncatedNeedsFull {
        full_text: String,
        full_char_count: usize,
        source_lang: String,
        target_lang: String,
        input_rect: Option<ScreenRect>,
    },
}

#[derive(Debug, Default)]
struct MachineData {
    request_seq: u64,
    in_flight_cancel: Option<CancellationToken>,
    full_replace_cancel: Option<CancellationToken>,
    full_replace_source_text: Option<String>,
    debounce_task: Option<JoinHandle<()>>,
    debounce_started_at: Option<Instant>,
    key_settle_task: Option<JoinHandle<()>>,
    selection_settle_task: Option<JoinHandle<()>>,
    empty_dismiss_task: Option<JoinHandle<()>>,
    active_watch_task: Option<JoinHandle<()>>,
    last_observed_text: String,
    last_observed_app: String,
    last_translated_text: Option<String>,
    focus_baseline_text: Option<String>,
    last_anchor_rect: Option<ScreenRect>,
    user_pinned_pos: Option<(i32, i32)>,
    pending_ctx: Option<FocusedInputContext>,
    current_replacement: Option<ReadyReplacement>,
    last_displayed_translation: Option<String>,
    last_payload: Option<OverlayPayload>,
    live_style: LiveOverlayStyle,
    overlay_visible: bool,
    is_preview_mode: bool,
    is_selection_mode: bool,
    selection_capturing: bool,
    selection_started_at: Option<Instant>,
    last_ctrl_tap_at: Option<u64>,
    ime_composing: bool,
    ime_last_event_at: Option<Instant>,
    ime_suppressed: bool,
    replace_lock_until: Option<Instant>,
    last_replaced_text: Option<String>,
    last_key_activity: Option<Instant>,
    last_delete_activity: Option<Instant>,
}

impl MachineData {
    fn visible_translation_for(&self, next: &OverlayPayload) -> Option<&OverlayPayload> {
        if !self.overlay_visible || self.is_preview_mode {
            return None;
        }
        self.last_payload.as_ref().filter(|previous| {
            previous.status != OverlayStatus::Error
                && !previous.translated_text.trim().is_empty()
                && previous.source_lang == next.source_lang
                && previous.target_lang == next.target_lang
                && previous.provider_name == next.provider_name
        })
    }

    fn has_visible_stream_prefix(&self, template: &OverlayPayload, partial: &str) -> bool {
        self.visible_translation_for(template).is_some_and(|previous| {
            previous.status == OverlayStatus::Translating
                && previous.original_text == template.original_text
                && previous.translated_text.trim().starts_with(partial.trim())
        })
    }

    fn should_skip_for_cooldown(&self, text: &str, now: Instant) -> bool {
        if let Some(until) = self.replace_lock_until {
            if now < until {
                return true;
            }
        }
        if let Some(ref replaced) = self.last_replaced_text {
            if replaced.trim() == text.trim() {
                return true;
            }
        }
        false
    }

    fn is_focus_baseline_hint(&self, text: &str) -> bool {
        if let Some(ref base) = self.focus_baseline_text {
            let trimmed_base = base.trim();
            if !trimmed_base.is_empty() && text.trim() == trimmed_base {
                return true;
            }
        }
        false
    }

    fn is_ime_composing_active(&self, now: Instant) -> bool {
        self.ime_composing
            && self
                .ime_last_event_at
                .map(|t| now.saturating_duration_since(t) < IME_COMPOSING_MAX_AGE)
                .unwrap_or(false)
    }

    fn register_ctrl_tap(&mut self, now: u64) -> bool {
        let is_double = self
            .last_ctrl_tap_at
            .map(|prev| now.saturating_sub(prev) <= DOUBLE_CTRL_TAP_WINDOW_MS)
            .unwrap_or(false);
        if is_double {
            self.last_ctrl_tap_at = None;
            true
        } else {
            self.last_ctrl_tap_at = Some(now);
            false
        }
    }

    fn is_text_unchanged_and_handled(&self, text: &str, app_id: &str) -> bool {
        if text != self.last_observed_text || app_id != self.last_observed_app {
            return false;
        }
        self.last_translated_text.as_deref() == Some(text)
            || self.empty_dismiss_task.is_some()
            || self.debounce_task.is_some()
            || self.in_flight_cancel.is_some()
            || self.full_replace_cancel.is_some()
    }

    fn cancel_empty_dismiss(&mut self) -> bool {
        let Some(task) = self.empty_dismiss_task.take() else {
            return false;
        };
        task.abort();
        true
    }

    fn cancel_empty_dismiss_for_new_input(&mut self, text: &str, app_id: &str) -> bool {
        (text != self.last_observed_text || app_id != self.last_observed_app)
            && self.cancel_empty_dismiss()
    }

    fn handle_ime_change_event(&mut self, now: Instant) {
        if self.ime_composing {
            self.ime_last_event_at = Some(now);
        }
    }

    fn cancel_full_replace_if_text_changed(&mut self, current_text: &str) -> bool {
        if let Some(ref src) = self.full_replace_source_text {
            if src != current_text {
                if let Some(cancel) = self.full_replace_cancel.take() {
                    cancel.cancel();
                }
                self.full_replace_source_text = None;
                return true;
            }
        }
        false
    }

    fn should_active_watch_dispatch(&self, text: &str, app_id: &str) -> bool {
        if self.full_replace_cancel.is_some() {
            return self.full_replace_source_text.as_deref() != Some(text);
        }
        if self.ime_suppressed
            && text == self.last_observed_text
            && app_id == self.last_observed_app
        {
            return false;
        }
        !self.is_text_unchanged_and_handled(text, app_id)
    }
}

pub struct StateMachine {
    app: AppHandle,
    config_store: Arc<ConfigStore>,
    secrets: Arc<SecretStore>,
    router: Arc<TranslatorRouter>,
    cache: Arc<TranslationCache>,
    session_cache: Arc<TranslationCache>,
    bridge: Arc<Box<dyn PlatformBridge>>,
    data: Arc<Mutex<MachineData>>,
    trial_input_active: AtomicBool,
}

impl StateMachine {
    pub fn new(
        app: AppHandle,
        config_store: Arc<ConfigStore>,
        secrets: Arc<SecretStore>,
        router: Arc<TranslatorRouter>,
        bridge: Arc<Box<dyn PlatformBridge>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            app,
            config_store,
            secrets,
            router,
            cache: Arc::new(TranslationCache::new(500)),
            session_cache: Arc::new(TranslationCache::new(50)),
            bridge,
            data: Arc::new(Mutex::new(MachineData::default())),
            trial_input_active: AtomicBool::new(false),
        })
    }

    pub async fn set_trial_input_active(self: &Arc<Self>, active: bool) {
        self.trial_input_active.store(active, Ordering::Release);
        if !active {
            let should_dismiss = {
                let data = self.data.lock().await;
                data.overlay_visible
                    && !data.is_preview_mode
                    && !data.is_selection_mode
                    && is_own_app(&data.last_observed_app)
            };
            if should_dismiss {
                self.dismiss().await;
            }
        }
    }

    // macOS skips AX notifications from our own WebView. The trial field can
    // still change without a keyboard event, for example via the Paste menu.
    pub async fn trial_input_changed(self: &Arc<Self>) {
        if !self.trial_input_active.load(Ordering::Acquire) {
            return;
        }
        if let Some(ctx) = self.query_context_async().await {
            if is_own_app(&ctx.app_id) && self.trial_input_active.load(Ordering::Acquire) {
                self.schedule_from_context(ctx, ScheduleOpts::normal()).await;
            }
        }
    }

    pub fn start(
        self: &Arc<Self>,
        mut rx: mpsc::Receiver<InputSignal>,
        mut action_rx: mpsc::Receiver<OverlayAction>,
    ) {
        let sm = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            while let Some(first) = rx.recv().await {
                let mut rest = Vec::new();
                while let Ok(sig) = rx.try_recv() {
                    rest.push(sig);
                }
                for signal in coalesce_signals(first, rest) {
                    sm.handle_signal(signal).await;
                }
            }
        });

        let sm_actions = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            while let Some(action) = action_rx.recv().await {
                sm_actions.handle_overlay_action(action).await;
            }
        });
    }

    async fn handle_overlay_action(self: &Arc<Self>, action: OverlayAction) {
        match action {
            OverlayAction::Accept => {
                let (is_preview, is_selection) = {
                    let data = self.data.lock().await;
                    (data.is_preview_mode, data.is_selection_mode)
                };
                if is_selection {
                    return;
                }
                if is_preview {
                    self.dismiss().await;
                } else {
                    let _ = self.accept_current().await;
                }
            }
            OverlayAction::Copy => {
                let text = {
                    let data = self.data.lock().await;
                    data.last_displayed_translation
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| {
                            data.last_payload
                                .as_ref()
                                .filter(|p| p.status == OverlayStatus::Ready)
                                .map(|p| p.translated_text.clone())
                                .filter(|s| !s.trim().is_empty())
                        })
                };
                if let Some(text) = text {
                    let bridge = Arc::clone(&self.bridge);
                    let _ = tokio::task::spawn_blocking(move || bridge.copy_to_clipboard(&text))
                        .await;
                }
            }
            OverlayAction::Dismiss => {
                self.dismiss().await;
            }
            OverlayAction::CycleTargetLang => {
                let _ = self.cycle_target_lang().await;
            }
            OverlayAction::PinnedAt(px, py) => {
                self.data.lock().await.user_pinned_pos = Some((px, py));
            }
            OverlayAction::Retranslate => {
                let cfg = self.config_store.get();
                {
                    let mut data = self.data.lock().await;
                    if !data.is_preview_mode {
                        if let Some(ref payload) = data.last_payload {
                            let key = CacheKey::new(
                                &cfg,
                                &payload.source_lang,
                                &payload.target_lang,
                                &payload.original_text,
                            );
                            self.session_cache.remove(&key);
                            self.cache.remove(&key);
                        }
                        data.last_translated_text = None;
                    }
                }
                self.retranslate_current().await;
            }
            OverlayAction::SetTargetLang(lang) => {
                let trimmed = lang.trim().to_ascii_lowercase();
                if trimmed.is_empty() {
                    return;
                }
                if let Ok(updated) = self.config_store.update(|cfg| {
                    cfg.target_lang = trimmed;
                }) {
                    let _ = self.app.emit("config:updated", &updated);
                    self.retranslate_current().await;
                }
            }
            OverlayAction::ToggleEchoMode => {
                if let Ok(updated) = self.config_store.update(|cfg| {
                    cfg.echo_mode = !cfg.echo_mode;
                }) {
                    let _ = self.app.emit("config:updated", &updated);
                    self.refresh_overlay_appearance().await;
                }
            }
            OverlayAction::PauseListening => {
                if let Ok(updated) = self.config_store.update(|cfg| {
                    cfg.enabled = false;
                }) {
                    let _ = self.app.emit("config:updated", &updated);
                    self.dismiss().await;
                }
            }
            OverlayAction::ExcludeCurrentApp => {
                let target_app = {
                    let data = self.data.lock().await;
                    resolve_menu_app_id(data.is_preview_mode, &data.last_observed_app)
                };
                if let Some(app_id) = target_app {
                    if let Ok(updated) = self.config_store.update(|cfg| {
                        match cfg.scope_mode {
                            ScopeMode::Blacklist => {
                                if !cfg
                                    .blacklist
                                    .iter()
                                    .any(|item| item.trim().eq_ignore_ascii_case(&app_id))
                                {
                                    cfg.blacklist.push(app_id.clone());
                                }
                            }
                            ScopeMode::Whitelist => {
                                cfg.whitelist
                                    .retain(|item| !item.trim().eq_ignore_ascii_case(&app_id));
                            }
                        }
                    }) {
                        let _ = self.app.emit("config:updated", &updated);
                        self.dismiss().await;
                    }
                }
            }
            OverlayAction::ResetPin => {
                self.data.lock().await.user_pinned_pos = None;
                self.refresh_overlay_appearance().await;
            }
            OverlayAction::OpenSettings => {
                let handle = self.app.clone();
                let _ = self.app.run_on_main_thread(move || {
                    crate::show_settings_window(&handle);
                });
            }
        }
    }

    async fn handle_signal(self: &Arc<Self>, signal: InputSignal) {
        match signal {
            InputSignal::CtrlTapInterrupted => {
                self.data.lock().await.last_ctrl_tap_at = None;
            }
            InputSignal::CtrlSoloTap(timestamp_ms) => {
                let cfg = self.config_store.get();
                if !cfg.enabled {
                    return;
                }
                let should_trigger = match cfg.selection_trigger_mode {
                    SelectionTriggerMode::SingleCtrl => true,
                    SelectionTriggerMode::DoubleCtrl => {
                        self.data.lock().await.register_ctrl_tap(timestamp_ms)
                    }
                    SelectionTriggerMode::SingleAlt
                    | SelectionTriggerMode::SingleCommand
                    | SelectionTriggerMode::Shortcut
                    | SelectionTriggerMode::Off => false,
                };
                if should_trigger {
                    self.trigger_selection_translate().await;
                }
            }
            InputSignal::AltSoloTap => {
                let cfg = self.config_store.get();
                if cfg.enabled && cfg.selection_trigger_mode == SelectionTriggerMode::SingleAlt {
                    self.trigger_selection_translate().await;
                }
            }
            #[cfg(target_os = "macos")]
            InputSignal::CommandSoloTap => {
                let cfg = self.config_store.get();
                if cfg.enabled && cfg.selection_trigger_mode == SelectionTriggerMode::SingleCommand {
                    self.trigger_selection_translate().await;
                }
            }
            InputSignal::EscapePressed => {
                let is_vis = self.data.lock().await.overlay_visible;
                if is_vis {
                    self.dismiss().await;
                }
            }
            InputSignal::OutsideClick => {
                if self.data.lock().await.is_selection_mode {
                    self.dismiss().await;
                }
            }
            InputSignal::ForegroundChanged => {
                self.data.lock().await.last_ctrl_tap_at = None;
                let ctx_opt = self.query_context_async().await;
                if let Some(ref ctx) = ctx_opt {
                    if is_ime_overlay_process(&ctx.app_id) {
                        return;
                    }
                    let keep_preview = {
                        let data = self.data.lock().await;
                        data.is_preview_mode && is_own_app(&ctx.app_id)
                    };
                    if keep_preview {
                        return;
                    }
                } else if self.data.lock().await.is_preview_mode {
                    return;
                }
                self.dismiss().await;
                let mut data = self.data.lock().await;
                data.ime_composing = false;
                data.ime_last_event_at = None;
                data.ime_suppressed = false;
                if let Some(handle) = data.selection_settle_task.take() {
                    handle.abort();
                }
                if let Some(ctx) = ctx_opt {
                    if !data.last_observed_app.is_empty()
                        && !data.last_observed_app.eq_ignore_ascii_case(&ctx.app_id)
                    {
                        self.session_cache.clear();
                    }
                    data.last_observed_app = ctx.app_id;
                    data.last_observed_text = ctx.text.clone();
                    data.last_translated_text = None;
                    data.last_anchor_rect = ctx.input_rect;
                    data.focus_baseline_text = Some(ctx.text.trim().to_string());
                } else {
                    self.session_cache.clear();
                    data.last_observed_app.clear();
                    data.last_observed_text.clear();
                    data.last_translated_text = None;
                    data.last_anchor_rect = None;
                    data.focus_baseline_text = None;
                }
            }
            InputSignal::FocusChanged => {
                let ctx_opt = self.query_context_async().await;
                let (in_preview, in_selection, last_app) = {
                    let data = self.data.lock().await;
                    (
                        data.is_preview_mode,
                        data.is_selection_mode,
                        data.last_observed_app.clone(),
                    )
                };
                if in_preview {
                    match &ctx_opt {
                        None => return,
                        Some(ctx)
                            if is_own_app(&ctx.app_id)
                                || ctx.app_id.eq_ignore_ascii_case("msedgewebview2.exe")
                                || is_ime_overlay_process(&ctx.app_id) =>
                        {
                            return;
                        }
                        _ => {}
                    }
                }
                if in_selection {
                    match &ctx_opt {
                        None => return,
                        Some(ctx)
                            if is_own_app(&ctx.app_id)
                                || ctx.app_id.eq_ignore_ascii_case("msedgewebview2.exe")
                                || is_ime_overlay_process(&ctx.app_id) =>
                        {
                            return;
                        }
                        Some(ctx)
                            if !ctx.is_editable && ctx.app_id.eq_ignore_ascii_case(&last_app) =>
                        {
                            return;
                        }
                        _ => {}
                    }
                }
                match ctx_opt {
                    None => {
                        // Transient UIA miss: do not prematurely close an active overlay
                        return;
                    }
                    Some(ctx) if is_ime_overlay_process(&ctx.app_id) => {
                        return;
                    }
                    Some(ctx) if ctx.is_editable => {
                        let cfg = self.config_store.get();
                        if cfg.enabled {
                            self.router.warmup_connection_async(&cfg, &self.secrets);
                        }
                        let stay_in_session = {
                            let data = self.data.lock().await;
                            let same_box = is_same_input_box(
                                &data.last_observed_app,
                                data.last_anchor_rect,
                                &ctx.app_id,
                                ctx.input_rect,
                            );
                            let recent_typing_same_app = data
                                .last_key_activity
                                .map(|t| t.elapsed() < Duration::from_millis(1200))
                                .unwrap_or(false)
                                && data.last_observed_app.eq_ignore_ascii_case(&ctx.app_id);
                            same_box || recent_typing_same_app
                        };

                        if stay_in_session {
                            self.schedule_from_context(ctx, ScheduleOpts::normal()).await;
                        } else {
                            self.dismiss().await;
                            let mut data = self.data.lock().await;
                            data.last_observed_app = ctx.app_id;
                            data.last_observed_text = ctx.text.clone();
                            data.last_translated_text = None;
                            data.last_anchor_rect = ctx.input_rect;
                            data.focus_baseline_text = Some(ctx.text.trim().to_string());
                        }
                    }
                    Some(ctx) => {
                        let keep_alive = {
                            let data = self.data.lock().await;
                            let same_app = !data.last_observed_app.is_empty()
                                && data.last_observed_app.eq_ignore_ascii_case(&ctx.app_id);
                            let recent_key = data
                                .last_key_activity
                                .map(|t| t.elapsed() < Duration::from_millis(1500))
                                .unwrap_or(false);
                            let same_box = is_same_input_box(
                                &data.last_observed_app,
                                data.last_anchor_rect,
                                &ctx.app_id,
                                ctx.input_rect,
                            );
                            same_app && (recent_key || same_box)
                        };
                        if !keep_alive {
                            self.dismiss().await;
                        }
                    }
                }
            }
            InputSignal::ValueChanged => {
                if let Some(ctx) = self.query_context_async().await {
                    if self.should_ignore_context(&ctx).await {
                        return;
                    }
                    self.schedule_from_context(ctx, ScheduleOpts::normal()).await;
                }
            }
            InputSignal::TextSelectionChanged => {
                let mut data = self.data.lock().await;
                if data.is_selection_mode {
                    if data
                        .selection_started_at
                        .map(|t| t.elapsed() < Duration::from_millis(250))
                        .unwrap_or(false)
                    {
                        return;
                    }
                    if let Some(prev) = data.selection_settle_task.take() {
                        prev.abort();
                    }
                    let sm = Arc::clone(self);
                    let handle = tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(SELECTION_SETTLE_DELAY).await;
                        if !sm.data.lock().await.is_selection_mode {
                            return;
                        }
                        let bridge = Arc::clone(&sm.bridge);
                        let has_sel = tokio::task::spawn_blocking(move || bridge.has_active_selection())
                            .await
                            .ok()
                            .flatten();
                        if has_sel == Some(false) && sm.data.lock().await.is_selection_mode {
                            sm.dismiss().await;
                        }
                    });
                    data.selection_settle_task = Some(handle);
                    return;
                }
                if let Some(prev) = data.selection_settle_task.take() {
                    prev.abort();
                }
                let sm = Arc::clone(self);
                let handle = tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(SELECTION_SETTLE_DELAY).await;
                    if sm.data.lock().await.is_selection_mode {
                        return;
                    }
                    if let Some(ctx) = sm.query_context_async().await {
                        if sm.should_ignore_context(&ctx).await {
                            return;
                        }
                        sm.schedule_from_context(ctx, ScheduleOpts::normal()).await;
                    }
                });
                data.selection_settle_task = Some(handle);
            }
            InputSignal::ImeComposing => {
                let mut data = self.data.lock().await;
                data.ime_composing = true;
                data.ime_last_event_at = Some(Instant::now());
                if let Some(handle) = data.debounce_task.take() {
                    handle.abort();
                    data.debounce_started_at = None;
                    data.ime_suppressed = true;
                }
                if let Some(cancel) = data.in_flight_cancel.take() {
                    cancel.cancel();
                    data.ime_suppressed = true;
                }
            }
            InputSignal::ImeChanged => {
                let mut data = self.data.lock().await;
                data.handle_ime_change_event(Instant::now());
            }
            InputSignal::ImeEnded => {
                let now = Instant::now();
                let mut data = self.data.lock().await;
                data.ime_composing = false;
                data.ime_last_event_at = None;
                if data.ime_suppressed {
                    data.last_observed_text.clear();
                    data.ime_suppressed = false;
                }
                if let Some(prev) = data.key_settle_task.take() {
                    prev.abort();
                }
                data.key_settle_task = Some(self.spawn_settle_task(false, false, now));
            }
            InputSignal::KeyActivity => {
                if self.data.lock().await.is_selection_mode {
                    self.dismiss().await;
                }
                let now = Instant::now();
                let mut data = self.data.lock().await;
                data.last_key_activity = Some(now);
                if let Some(prev) = data.key_settle_task.take() {
                    prev.abort();
                }
                data.key_settle_task = Some(self.spawn_settle_task(true, false, now));
            }
            InputSignal::DeleteActivity => {
                if self.data.lock().await.is_selection_mode {
                    self.dismiss().await;
                }
                let now = Instant::now();
                let mut data = self.data.lock().await;
                data.last_key_activity = Some(now);
                data.last_delete_activity = Some(now);
                if !data.is_ime_composing_active(now) {
                    data.ime_suppressed = false;
                }
                if let Some(prev) = data.key_settle_task.take() {
                    prev.abort();
                }
                data.key_settle_task = Some(self.spawn_settle_task(false, true, now));
                if !data.is_preview_mode
                    && data.active_watch_task.is_none()
                    && (!data.last_observed_text.is_empty() || data.overlay_visible)
                {
                    data.active_watch_task = Some(self.spawn_active_watch_task());
                }
            }
            InputSignal::EnterPressed => {
                if self.data.lock().await.is_selection_mode {
                    self.dismiss().await;
                    return;
                }
                let now = Instant::now();
                let mut data = self.data.lock().await;
                data.last_key_activity = Some(now);
                data.ime_composing = false;
                data.ime_last_event_at = None;
                data.ime_suppressed = false;
                if let Some(prev) = data.key_settle_task.take() {
                    prev.abort();
                }
                if data.overlay_visible && !data.is_preview_mode {
                    data.key_settle_task = Some(self.spawn_enter_settle_task(now));
                } else {
                    data.key_settle_task = Some(self.spawn_settle_task(true, false, now));
                }
            }
        }
    }

    async fn should_ignore_context(&self, ctx: &FocusedInputContext) -> bool {
        if is_ime_overlay_process(&ctx.app_id) {
            return true;
        }
        self.data.lock().await.is_preview_mode
            && (is_own_app(&ctx.app_id) || ctx.app_id.eq_ignore_ascii_case("msedgewebview2.exe"))
    }

    fn spawn_settle_task(
        self: &Arc<Self>,
        from_key_activity: bool,
        from_delete: bool,
        triggered_at: Instant,
    ) -> JoinHandle<()> {
        let sm = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let (prev_text, prev_app) = {
                let data = sm.data.lock().await;
                (data.last_observed_text.clone(), data.last_observed_app.clone())
            };

            let make_opts = || ScheduleOpts {
                force_immediate: false,
                from_key_activity,
                from_delete,
                triggered_at,
            };

            // Stage 1: wait briefly so target app applies edits/commits
            tokio::time::sleep(KEY_SETTLE_DELAY).await;
            if let Some(ctx) = sm.query_context_async().await {
                if sm.should_ignore_context(&ctx).await {
                    return;
                }
                let changed = ctx.text != prev_text || ctx.app_id != prev_app;
                sm.schedule_from_context(ctx, make_opts()).await;
                if changed {
                    return;
                }
            }

            // Stage 2: catch slower Chromium/Electron/rich-edit UIA updates after Backspace/Delete/Ctrl+Z
            tokio::time::sleep(KEY_SETTLE_SECOND_DELAY).await;
            if let Some(ctx2) = sm.query_context_async().await {
                if sm.should_ignore_context(&ctx2).await {
                    return;
                }
                let changed2 = ctx2.text != prev_text || ctx2.app_id != prev_app;
                if changed2 {
                    sm.schedule_from_context(ctx2, make_opts()).await;
                    return;
                }
            }

            // Stage 3: catch delayed DOM/UIA propagation in heavyweight Chromium/Electron editors
            tokio::time::sleep(KEY_SETTLE_THIRD_DELAY).await;
            if let Some(ctx3) = sm.query_context_async().await {
                if sm.should_ignore_context(&ctx3).await {
                    return;
                }
                let changed3 = ctx3.text != prev_text || ctx3.app_id != prev_app;
                if changed3 {
                    sm.schedule_from_context(ctx3, make_opts()).await;
                    return;
                }
            }

            if from_delete {
                tokio::time::sleep(DELETE_SETTLE_FOURTH_DELAY).await;
                if let Some(ctx4) = sm.query_context_async().await {
                    if sm.should_ignore_context(&ctx4).await {
                        return;
                    }
                    if ctx4.text != prev_text || ctx4.app_id != prev_app {
                        sm.schedule_from_context(ctx4, make_opts()).await;
                    }
                }
            }
        })
    }

    fn spawn_enter_settle_task(self: &Arc<Self>, pressed_at: Instant) -> JoinHandle<()> {
        let sm = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let (prev_text, prev_app) = {
                let data = sm.data.lock().await;
                (data.last_observed_text.clone(), data.last_observed_app.clone())
            };
            for &delay_ms in ENTER_SETTLE_DELAYS_MS {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                if let Some(ctx) = sm.query_context_async().await {
                    if sm.should_ignore_context(&ctx).await || ctx.is_password || ctx.app_id != prev_app {
                        return;
                    }
                    // Apps that insert a newline should continue through the normal translation path.
                    if ctx.is_editable && ctx.capability == ReadCapability::FullText && ctx.text != prev_text {
                        sm.schedule_from_context(ctx, ScheduleOpts {
                            from_key_activity: cfg!(target_os = "macos"),
                            triggered_at: pressed_at,
                            ..ScheduleOpts::normal()
                        }).await;
                        return;
                    }
                }
            }
            // Some apps submit without exposing a new AX value.
            let mut data = sm.data.lock().await;
            if data.last_key_activity == Some(pressed_at)
                && data.last_observed_app == prev_app
                && data.last_observed_text == prev_text
            {
                sm.schedule_empty_fade_dismiss(&mut data, EMPTY_FADE_DELAY.saturating_sub(pressed_at.elapsed()));
            }
        })
    }

    fn schedule_empty_fade_dismiss(self: &Arc<Self>, data: &mut MachineData, delay: Duration) {
        if !data.overlay_visible || data.is_preview_mode || data.is_selection_mode
            || data.empty_dismiss_task.is_some()
        {
            return;
        }

        // Leave the old translation visible, but retire its request and replacement.
        data.request_seq += 1;
        if let Some(handle) = data.debounce_task.take() {
            handle.abort();
        }
        data.debounce_started_at = None;
        if let Some(cancel) = data.in_flight_cancel.take() {
            cancel.cancel();
        }
        if let Some(cancel) = data.full_replace_cancel.take() {
            cancel.cancel();
        }
        data.full_replace_source_text = None;
        data.current_replacement = None;
        data.pending_ctx = None;

        let sm = Arc::clone(self);
        data.empty_dismiss_task = Some(tauri::async_runtime::spawn(async move {
            tokio::time::sleep(delay).await;
            let mut data = sm.data.lock().await;
            if data.empty_dismiss_task.take().is_some() {
                sm.dismiss_overlay(&mut data, true);
            }
        }));
    }

    async fn query_context_async(&self) -> Option<FocusedInputContext> {
        let bridge = Arc::clone(&self.bridge);
        tokio::task::spawn_blocking(move || bridge.get_focused_context().ok().flatten())
            .await
            .ok()
            .flatten()
    }

    fn spawn_active_watch_task(self: &Arc<Self>) -> JoinHandle<()> {
        let sm = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(ACTIVE_WATCH_INTERVAL).await;
                {
                    let mut d = sm.data.lock().await;
                    let recent_delete = d
                        .last_delete_activity
                        .map(|t| t.elapsed() < Duration::from_millis(1200))
                        .unwrap_or(false);
                    let keep_watching = !d.is_preview_mode
                        && (d.overlay_visible
                            || d.debounce_task.is_some()
                            || d.in_flight_cancel.is_some()
                            || d.full_replace_cancel.is_some()
                            || recent_delete);
                    if !keep_watching {
                        d.active_watch_task = None;
                        break;
                    }
                }
                if let Some(ctx) = sm.query_context_async().await {
                    if sm.should_ignore_context(&ctx).await {
                        continue;
                    }
                    let should_dispatch = {
                        let d = sm.data.lock().await;
                        d.should_active_watch_dispatch(&ctx.text, &ctx.app_id)
                    };
                    if should_dispatch {
                        Box::pin(sm.schedule_from_context(ctx, ScheduleOpts::normal())).await;
                    }
                }
            }
        })
    }

    async fn schedule_from_context(
        self: &Arc<Self>,
        ctx: FocusedInputContext,
        opts: ScheduleOpts,
    ) {
        let config = self.config_store.get();

        // Check cooldown, baseline hint, unchanged text, filters, and IME composition state
        let (text_shrunk, resumed_input) = {
            let now = Instant::now();
            let mut data = self.data.lock().await;
            if data.is_selection_mode && !opts.force_immediate {
                if !opts.from_key_activity && !opts.from_delete {
                    return;
                }
                if ctx.is_editable && ctx.text != data.last_observed_text {
                    data.is_selection_mode = false;
                } else {
                    return;
                }
            }
            if cfg!(target_os = "macos") && ctx.capability == ReadCapability::Unsupported
                && ctx.app_id == data.last_observed_app && !ctx.is_password && !opts.force_immediate
                && (data.overlay_visible || data.in_flight_cancel.is_some() || data.full_replace_cancel.is_some())
            {
                // Passive AX reads have no value for editors captured through Copy.
                // A subsequent editing key invalidates the clipboard preview.
                let edited = opts.from_key_activity || opts.from_delete;
                drop(data);
                if edited {
                    self.dismiss().await;
                }
                return;
            }
            if !opts.force_immediate && data.overlay_visible && !data.is_preview_mode
                && !data.is_selection_mode && ctx.is_editable && !ctx.is_password
                && ctx.capability == ReadCapability::FullText && ctx.app_id == data.last_observed_app
                && config.enabled
                && is_app_allowed_with_trial(
                    &ctx.app_id,
                    &config,
                    self.trial_input_active.load(Ordering::Acquire),
                )
            {
                let text = ctx.text.trim();
                let cleared = text.is_empty() || looks_like_placeholder_hint(text)
                    || ctx.placeholder_hint.as_deref().is_some_and(|hint| hint.trim().eq_ignore_ascii_case(text));
                if cleared {
                    // If the user went from one remaining character to empty, start the full hold.
                    data.cancel_empty_dismiss_for_new_input(&ctx.text, &ctx.app_id);
                    data.last_observed_text = ctx.text.clone();
                    data.last_anchor_rect = ctx.input_rect;
                    data.last_translated_text = None;
                    self.schedule_empty_fade_dismiss(&mut data, EMPTY_FADE_DELAY);
                    return;
                }
            }
            let resumed_input = data.cancel_empty_dismiss_for_new_input(&ctx.text, &ctx.app_id);

            let cancelled_full_replace = data.cancel_full_replace_if_text_changed(&ctx.text);
            if cancelled_full_replace {
                data.last_translated_text = None;
            }

            if !config.echo_mode && !opts.force_immediate {
                if cancelled_full_replace {
                    data.last_observed_app = ctx.app_id.clone();
                    data.last_observed_text = ctx.text.clone();
                    data.last_anchor_rect = ctx.input_rect;
                    drop(data);
                    self.dismiss().await;
                    return;
                }
                if ctx.text != data.last_observed_text || ctx.app_id != data.last_observed_app {
                    data.last_observed_app = ctx.app_id.clone();
                    data.last_observed_text = ctx.text.clone();
                    data.last_anchor_rect = ctx.input_rect;
                    data.last_translated_text = None;
                    let should_dismiss = (data.overlay_visible && !data.is_preview_mode)
                        || data.in_flight_cancel.is_some()
                        || data.debounce_task.is_some();
                    if should_dismiss {
                        drop(data);
                        self.dismiss().await;
                    }
                }
                return;
            }

            let shrunk = ctx.text.chars().count() < data.last_observed_text.chars().count();
            if let Some(ref replaced) = data.last_replaced_text {
                let lock_expired = data
                    .replace_lock_until
                    .map(|until| now >= until)
                    .unwrap_or(true);
                if lock_expired && ctx.text.trim() != replaced.trim() {
                    data.last_replaced_text = None;
                }
            }
            if data.should_skip_for_cooldown(&ctx.text, now) {
                return;
            }
            if !opts.force_immediate && data.is_focus_baseline_hint(&ctx.text) {
                let should_fade = data.overlay_visible && !data.is_preview_mode;
                data.last_observed_app = ctx.app_id.clone();
                data.last_observed_text = ctx.text.clone();
                data.last_translated_text = None;
                if let Some(handle) = data.debounce_task.take() {
                    handle.abort();
                    data.debounce_started_at = None;
                }
                if let Some(cancel) = data.in_flight_cancel.take() {
                    cancel.cancel();
                }
                if should_fade {
                    self.schedule_empty_fade_dismiss(&mut data, SHORT_TEXT_FADE_DELAY);
                } else {
                    self.dismiss_overlay(&mut data, false);
                }
                return;
            }
            if let Some(ref base) = data.focus_baseline_text {
                let trimmed_base = base.trim();
                if !trimmed_base.is_empty() && ctx.text.trim() != trimmed_base {
                    let is_placeholder_hint = looks_like_placeholder_hint(trimmed_base)
                        || ctx.placeholder_hint.as_deref().map(str::trim) == Some(trimmed_base);
                    if !is_placeholder_hint {
                        data.focus_baseline_text = None;
                    }
                }
            }
            if !opts.force_immediate && data.is_text_unchanged_and_handled(&ctx.text, &ctx.app_id) {
                // Only extend the debounce timer if the key activity actually occurred AFTER the timer started.
                let is_newer_typing = opts.from_key_activity
                    && !opts.from_delete
                    && data.debounce_task.is_some()
                    && data
                        .debounce_started_at
                        .map(|started| opts.triggered_at > started)
                        .unwrap_or(false);
                if is_newer_typing {
                    if let Some(pending) = data.pending_ctx.clone() {
                        drop(data);
                        self.start_debounce_task(pending, false, false).await;
                    }
                }
                return;
            }
            (shrunk, resumed_input)
        };

        let is_deletion = text_shrunk || opts.from_delete;

        match evaluate_context_with_trial(
            &ctx,
            &config,
            self.trial_input_active.load(Ordering::Acquire),
        ) {
            FilterDecision::Skip(reason) => {
                if reason == "too_short" && ctx.text.trim().chars().count() == 1 {
                    self.router.warmup_connection_async(&config, &self.secrets);
                }
                let mut data = self.data.lock().await;
                if let Some(handle) = data.debounce_task.take() {
                    handle.abort();
                    data.debounce_started_at = None;
                }
                if let Some(cancel) = data.in_flight_cancel.take() {
                    cancel.cancel();
                }
                data.ime_composing = false;
                data.ime_last_event_at = None;
                data.ime_suppressed = false;
                data.last_observed_app = ctx.app_id.clone();
                data.last_observed_text = ctx.text.clone();
                data.last_translated_text = None;
                data.last_anchor_rect = ctx.input_rect;
                if matches!(reason, "too_short" | "placeholder_hint")
                    && data.overlay_visible && !data.is_preview_mode
                {
                    self.schedule_empty_fade_dismiss(&mut data, SHORT_TEXT_FADE_DELAY);
                } else if resumed_input || matches!(
                    reason,
                    "paused" | "password_field" | "placeholder_hint" | "too_short" | "no_linguistic_chars"
                ) {
                    self.dismiss_overlay(&mut data, false);
                }
                return;
            }
            FilterDecision::Allow => {}
        }

        {
            let now = Instant::now();
            let mut data = self.data.lock().await;
            data.cancel_empty_dismiss();

            if !opts.force_immediate && data.is_ime_composing_active(now) {
                let han_committed = count_han_chars(&ctx.text) > count_han_chars(&data.last_observed_text)
                    && !is_unambiguous_pinyin_composition(&ctx.text);
                let looks_like_pinyin_now = is_unambiguous_pinyin_composition(&ctx.text)
                    || looks_like_standalone_pinyin(&ctx.text);
                if text_shrunk || han_committed || !looks_like_pinyin_now {
                    data.ime_composing = false;
                    data.ime_last_event_at = None;
                } else {
                    data.last_observed_app = ctx.app_id.clone();
                    data.last_observed_text = ctx.text.clone();
                    data.last_anchor_rect = ctx.input_rect;
                    data.pending_ctx = Some(ctx.clone());
                    data.ime_suppressed = true;
                    if let Some(handle) = data.debounce_task.take() {
                        handle.abort();
                        data.debounce_started_at = None;
                    }
                    if let Some(cancel) = data.in_flight_cancel.take() {
                        cancel.cancel();
                    }
                    return;
                }
            }

            let allow_inline_pinyin_bypass =
                is_deletion && !data.is_ime_composing_active(now) && !ctx.text.contains('\'');
            if !opts.force_immediate
                && !allow_inline_pinyin_bypass
                && is_unambiguous_pinyin_composition(&ctx.text)
            {
                data.last_observed_app = ctx.app_id.clone();
                data.last_observed_text = ctx.text.clone();
                data.last_anchor_rect = ctx.input_rect;
                data.pending_ctx = Some(ctx.clone());
                data.ime_suppressed = true;
                if let Some(handle) = data.debounce_task.take() {
                    handle.abort();
                    data.debounce_started_at = None;
                }
                if let Some(cancel) = data.in_flight_cancel.take() {
                    cancel.cancel();
                }
                return;
            }

            data.ime_suppressed = false;
            data.last_observed_app = ctx.app_id.clone();
            data.last_observed_text = ctx.text.clone();
            data.last_anchor_rect = ctx.input_rect;
            data.pending_ctx = Some(ctx.clone());
        }

        // Instant 0ms recall from 50-entry session history cache on undo / mid-text deletion
        if is_provider_configured(&config, &self.secrets) {
            let sliced = slice_for_translation(&ctx.text, config.max_text_len, true);
            let pair = resolve_lang_pair(
                &sliced.slice_to_translate,
                &config.source_lang,
                &config.target_lang,
                &config.secondary_lang,
                config.auto_bidirectional,
            );
            let cache_key = CacheKey::new(
                &config,
                &pair.source_lang,
                &pair.target_lang,
                &sliced.slice_to_translate,
            );
            if let Some(cached) = self.session_cache.get(&cache_key) {
                {
                    let mut data = self.data.lock().await;
                    if let Some(handle) = data.debounce_task.take() {
                        handle.abort();
                        data.debounce_started_at = None;
                    }
                    if let Some(cancel) = data.in_flight_cancel.take() {
                        cancel.cancel();
                    }
                    data.request_seq += 1;
                    data.is_preview_mode = false;
                    data.last_translated_text = Some(ctx.text.clone());
                }
                let replacement = build_ready_replacement(
                    &sliced,
                    &ctx.text,
                    &cached,
                    &pair.source_lang,
                    &pair.target_lang,
                    ctx.input_rect,
                );
                self.present_overlay(
                    ctx.input_rect,
                    OverlayPayload {
                        status: OverlayStatus::Ready,
                        source_lang: pair.source_lang,
                        target_lang: pair.target_lang,
                        original_text: sliced.slice_to_translate,
                        translated_text: cached.clone(),
                        provider_name: config.active_provider.display_name().to_string(),
                        error_message: None,
                    },
                    Some((cached, replacement)),
                )
                .await;
                return;
            }
        }

        self.start_debounce_task(ctx, opts.force_immediate, is_deletion)
            .await;
    }

    async fn start_debounce_task(
        self: &Arc<Self>,
        ctx: FocusedInputContext,
        force_immediate: bool,
        is_deletion: bool,
    ) {
        let config = self.config_store.get();
        let debounce_ms = compute_debounce_ms(&config, &ctx.text, force_immediate, is_deletion);

        let (seq, loading_payload) = {
            let mut data = self.data.lock().await;
            if let Some(handle) = data.debounce_task.take() {
                handle.abort();
            }
            data.debounce_started_at = Some(Instant::now());
            if let Some(cancel) = data.in_flight_cancel.take() {
                cancel.cancel();
            }
            data.request_seq += 1;
            if !data.is_preview_mode && data.active_watch_task.is_none() {
                data.active_watch_task = Some(self.spawn_active_watch_task());
            }
            let mut loading_payload = None;
            if !force_immediate
                && !data.is_selection_mode
                && data.overlay_visible
                && !data.is_preview_mode
                && data.last_payload.as_ref().is_some_and(|p| p.status == OverlayStatus::Ready)
                && is_provider_configured(&config, &self.secrets)
            {
                let sliced = slice_for_translation(&ctx.text, config.max_text_len, true);
                let pair = resolve_lang_pair(
                    &sliced.slice_to_translate,
                    &config.source_lang,
                    &config.target_lang,
                    &config.secondary_lang,
                    config.auto_bidirectional,
                );
                let mut payload = OverlayPayload {
                    status: OverlayStatus::Translating,
                    source_lang: pair.source_lang,
                    target_lang: pair.target_lang,
                    original_text: sliced.slice_to_translate,
                    translated_text: String::new(),
                    provider_name: config.active_provider.display_name().to_string(),
                    error_message: None,
                };
                if let Some(previous) = data.visible_translation_for(&payload) {
                    payload.translated_text.clone_from(&previous.translated_text);
                    loading_payload = Some(payload);
                }
            }
            (data.request_seq, loading_payload)
        };

        if let Some(payload) = loading_payload {
            self.present_overlay(ctx.input_rect, payload, None).await;
        }

        let sm = Arc::clone(self);
        let handle = tauri::async_runtime::spawn(async move {
            if debounce_ms > 0 {
                tokio::time::sleep(Duration::from_millis(debounce_ms)).await;
            }
            {
                let mut data = sm.data.lock().await;
                data.debounce_task = None;
                data.debounce_started_at = None;
            }
            sm.run_translation(seq, ctx, force_immediate).await;
        });

        self.data.lock().await.debounce_task = Some(handle);
    }

    async fn run_translation(
        self: &Arc<Self>,
        seq: u64,
        ctx: FocusedInputContext,
        force_immediate: bool,
    ) {
        let was_preview = {
            let mut data = self.data.lock().await;
            if data.request_seq != seq {
                return;
            }
            std::mem::take(&mut data.is_preview_mode)
        };
        let config = self.config_store.get();
        if !config.enabled {
            return;
        }
        if !is_provider_configured(&config, &self.secrets) {
            self.dismiss().await;
            return;
        }

        let sliced = slice_for_translation(&ctx.text, config.max_text_len, true);

        let pair = resolve_lang_pair(
            &sliced.slice_to_translate,
            &config.source_lang,
            &config.target_lang,
            &config.secondary_lang,
            config.auto_bidirectional,
        );

        let cache_key = CacheKey::new(
            &config,
            &pair.source_lang,
            &pair.target_lang,
            &sliced.slice_to_translate,
        );

        if let Some(cached) = self.cache.get(&cache_key) {
            {
                let mut data = self.data.lock().await;
                if data.request_seq != seq {
                    return;
                }
                data.last_translated_text = Some(ctx.text.clone());
            }
            let replacement = build_ready_replacement(
                &sliced,
                &ctx.text,
                &cached,
                &pair.source_lang,
                &pair.target_lang,
                ctx.input_rect,
            );
            self.present_overlay(
                ctx.input_rect,
                OverlayPayload {
                    status: OverlayStatus::Ready,
                    source_lang: pair.source_lang,
                    target_lang: pair.target_lang,
                    original_text: sliced.slice_to_translate,
                    translated_text: cached.clone(),
                    provider_name: config.active_provider.display_name().to_string(),
                    error_message: None,
                },
                Some((cached, replacement)),
            )
            .await;
            return;
        }

        let provider = match self
            .router
            .build_provider(&config, &self.config_store, &self.secrets)
        {
            Ok(p) => p,
            Err(e) => {
                if self.data.lock().await.request_seq != seq {
                    return;
                }
                self.present_overlay(
                    ctx.input_rect,
                    OverlayPayload {
                        status: OverlayStatus::Error,
                        source_lang: pair.source_lang,
                        target_lang: pair.target_lang,
                        original_text: sliced.slice_to_translate,
                        translated_text: String::new(),
                        provider_name: config.active_provider.display_name().to_string(),
                        error_message: Some(e.to_string()),
                    },
                    None,
                )
                .await;
                return;
            }
        };

        let cancel = CancellationToken::new();
        let mut loading_payload = OverlayPayload {
            status: OverlayStatus::Translating,
            source_lang: pair.source_lang.clone(),
            target_lang: pair.target_lang.clone(),
            original_text: sliced.slice_to_translate.clone(),
            translated_text: String::new(),
            provider_name: provider.display_name().to_string(),
            error_message: None,
        };
        let show_loading = {
            let mut data = self.data.lock().await;
            if data.request_seq != seq {
                return;
            }
            data.in_flight_cancel = Some(cancel.clone());
            let mut show_loading = force_immediate;
            if !was_preview && !data.is_selection_mode {
                if let Some(previous) = data.visible_translation_for(&loading_payload) {
                    loading_payload.translated_text.clone_from(&previous.translated_text);
                    show_loading = previous.status != OverlayStatus::Translating
                        || previous.original_text != loading_payload.original_text;
                }
            }
            show_loading
        };

        if show_loading {
            self.present_overlay(ctx.input_rect, loading_payload.clone(), None)
                .await;
        }

        let req = TranslateRequest {
            text: sliced.slice_to_translate.clone(),
            source_lang: pair.source_lang.clone(),
            target_lang: pair.target_lang.clone(),
        };
        loading_payload.translated_text.clear();
        let on_chunk = self.stream_overlay_callback(seq, ctx.input_rect, loading_payload, false);

        let result = match tokio::time::timeout(
            PREVIEW_TRANSLATE_TIMEOUT,
            provider.translate_stream(req, on_chunk, cancel.clone()),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => {
                cancel.cancel();
                Err(anyhow::anyhow!(
                    "翻译请求超时（{}s）",
                    PREVIEW_TRANSLATE_TIMEOUT.as_secs()
                ))
            }
        };

        let still_latest = {
            let mut data = self.data.lock().await;
            if data.request_seq == seq {
                data.in_flight_cancel = None;
                true
            } else {
                false
            }
        };
        if !still_latest {
            return;
        }

        match result {
            Ok(translated) => {
                self.data.lock().await.last_translated_text = Some(ctx.text.clone());
                self.session_cache.put(cache_key.clone(), translated.clone());
                self.cache.put(cache_key, translated.clone());
                let replacement = build_ready_replacement(
                    &sliced,
                    &ctx.text,
                    &translated,
                    &pair.source_lang,
                    &pair.target_lang,
                    ctx.input_rect,
                );
                self.present_overlay(
                    ctx.input_rect,
                    OverlayPayload {
                        status: OverlayStatus::Ready,
                        source_lang: pair.source_lang,
                        target_lang: pair.target_lang,
                        original_text: sliced.slice_to_translate,
                        translated_text: translated.clone(),
                        provider_name: provider.display_name().to_string(),
                        error_message: None,
                    },
                    Some((translated, replacement)),
                )
                .await;
            }
            Err(err) => {
                let msg = err.to_string();
                if msg.contains("已取消") {
                    return;
                }
                self.present_overlay(
                    ctx.input_rect,
                    OverlayPayload {
                        status: OverlayStatus::Error,
                        source_lang: pair.source_lang,
                        target_lang: pair.target_lang,
                        original_text: sliced.slice_to_translate,
                        translated_text: String::new(),
                        provider_name: provider.display_name().to_string(),
                        error_message: Some(msg),
                    },
                    None,
                )
                .await;
            }
        }
    }

    fn stream_overlay_callback(
        &self,
        seq: u64,
        anchor: Option<ScreenRect>,
        template: OverlayPayload,
        is_selection_request: bool,
    ) -> Box<dyn Fn(String) + Send + Sync> {
        let data = Arc::clone(&self.data);
        let bridge = Arc::clone(&self.bridge);
        let config = Arc::clone(&self.config_store);
        Box::new(move |partial| {
            if partial.trim().is_empty() {
                return;
            }
            let Ok(mut guard) = data.try_lock() else {
                return;
            };
            if guard.request_seq != seq
                || (is_selection_request && !guard.is_selection_mode)
                || guard.in_flight_cancel.is_none()
                || guard.is_preview_mode
            {
                return;
            }
            // The provider sends the accumulated text. Keep the current frame while it catches up.
            if guard.has_visible_stream_prefix(&template, &partial) {
                return;
            }
            let payload = OverlayPayload {
                translated_text: partial,
                ..template.clone()
            };
            let placement = OverlayPlacement::new(guard.user_pinned_pos, anchor);
            let cfg = config.get();
            let menu_app = resolve_menu_app_id(false, &guard.last_observed_app);
            let render_state = build_render_state(
                &cfg,
                &guard.live_style,
                &payload,
                placement,
                guard.is_selection_mode,
                menu_app,
            );
            guard.overlay_visible = true;
            guard.last_payload = Some(payload);
            drop(guard);
            let _ = bridge.render_overlay(render_state);
        })
    }

    async fn present_overlay(
        self: &Arc<Self>,
        anchor: Option<ScreenRect>,
        payload: OverlayPayload,
        ready_state: Option<(String, ReadyReplacement)>,
    ) {
        let cfg = self.config_store.get();
        let render_state = {
            let mut data = self.data.lock().await;
            data.cancel_empty_dismiss();
            data.overlay_visible = true;
            data.last_payload = Some(payload.clone());
            if let Some((displayed, replacement)) = ready_state {
                data.current_replacement = Some(replacement);
                data.last_displayed_translation = Some(displayed);
            } else if payload.status == OverlayStatus::Error {
                data.current_replacement = None;
            }
            if !data.is_preview_mode && !data.is_selection_mode && data.active_watch_task.is_none() {
                data.active_watch_task = Some(self.spawn_active_watch_task());
            }
            let placement = OverlayPlacement::new(data.user_pinned_pos, anchor);
            let menu_app = resolve_menu_app_id(data.is_preview_mode, &data.last_observed_app);
            build_render_state(
                &cfg,
                &data.live_style,
                &payload,
                placement,
                data.is_selection_mode,
                menu_app,
            )
        };

        let _ = self.bridge.render_overlay(render_state);
    }

    pub async fn update_live_style(&self, patch: LiveOverlayStyle) {
        let cfg = self.config_store.get();
        let render_opt = {
            let mut data = self.data.lock().await;
            if let Some(v) = patch.opacity {
                data.live_style.opacity = Some(v.clamp(25, 100));
            }
            if let Some(v) = patch.font_family {
                data.live_style.font_family = Some(v);
            }
            if let Some(v) = patch.font_size {
                data.live_style.font_size = Some(v.clamp(11, 20));
            }
            if let Some(v) = patch.theme {
                data.live_style.theme = Some(v);
            }
            if let Some(v) = patch.max_lines {
                data.live_style.max_lines = Some(v.clamp(1, 5));
            }
            if !data.overlay_visible {
                None
            } else if let Some(ref payload) = data.last_payload {
                let placement = OverlayPlacement::new(data.user_pinned_pos, data.last_anchor_rect);
                let menu_app = resolve_menu_app_id(data.is_preview_mode, &data.last_observed_app);
                Some(build_render_state(
                    &cfg,
                    &data.live_style,
                    payload,
                    placement,
                    data.is_selection_mode,
                    menu_app,
                ))
            } else {
                None
            }
        };
        if let Some(render_state) = render_opt {
            let _ = self.bridge.render_overlay(render_state);
        }
    }

    pub async fn refresh_overlay_appearance(self: &Arc<Self>) {
        let (visible, is_preview, render_opt) = {
            let mut data = self.data.lock().await;
            data.live_style = LiveOverlayStyle::default();
            if !data.overlay_visible {
                (false, false, None)
            } else if data.is_preview_mode {
                (true, true, None)
            } else if let Some(ref payload) = data.last_payload {
                let cfg = self.config_store.get();
                let placement = OverlayPlacement::new(data.user_pinned_pos, data.last_anchor_rect);
                let menu_app = resolve_menu_app_id(data.is_preview_mode, &data.last_observed_app);
                (
                    true,
                    false,
                    Some(build_render_state(
                        &cfg,
                        &data.live_style,
                        payload,
                        placement,
                        data.is_selection_mode,
                        menu_app,
                    )),
                )
            } else {
                (false, false, None)
            }
        };

        if !visible {
            return;
        }
        if is_preview {
            self.preview_sample_overlay().await;
        } else if let Some(render_state) = render_opt {
            let _ = self.bridge.render_overlay(render_state);
        }
    }

    pub async fn cycle_target_lang(self: &Arc<Self>) -> Result<String, String> {
        let updated = self
            .config_store
            .update(|cfg| {
                let idx = TARGET_LANG_CYCLE
                    .iter()
                    .position(|l| l.eq_ignore_ascii_case(&cfg.target_lang))
                    .unwrap_or(0);
                cfg.target_lang = TARGET_LANG_CYCLE[(idx + 1) % TARGET_LANG_CYCLE.len()].to_string();
            })
            .map_err(|e| e.to_string())?;
        let _ = self.app.emit("config:updated", &updated);
        self.retranslate_current().await;
        Ok(updated.target_lang)
    }

    pub async fn handle_accept_shortcut(self: &Arc<Self>) -> Result<(), String> {
        let cfg = self.config_store.get();
        if !cfg.enabled {
            return Ok(());
        }
        let (full_replacing, is_selection, can_accept) = {
            let data = self.data.lock().await;
            (
                data.full_replace_cancel.is_some(),
                data.is_selection_mode,
                data.overlay_visible
                    && !data.is_preview_mode
                    && !data.is_selection_mode
                    && data.current_replacement.is_some(),
            )
        };
        if full_replacing || is_selection {
            return Ok(());
        }
        if can_accept {
            return self.accept_current().await;
        }

        let ctx_opt = self.query_context_async().await;
        let should_fallback_clipboard = match ctx_opt {
            Some(ctx) => {
                if self.should_ignore_context(&ctx).await
                    || ctx.is_password
                    || !is_app_allowed_with_trial(
                        &ctx.app_id,
                        &cfg,
                        self.trial_input_active.load(Ordering::Acquire),
                    )
                {
                    return Ok(());
                }
                if ctx.capability == ReadCapability::FullText {
                    if !ctx.text.trim().is_empty() {
                        self.schedule_from_context(ctx, ScheduleOpts::immediate()).await;
                    }
                    return Ok(());
                }
                true
            }
            None => !cfg.echo_mode,
        };

        if should_fallback_clipboard {
            self.trigger_fallback_capture().await;
        }
        Ok(())
    }

    pub async fn on_config_updated(&self, cfg: &AppConfig) {
        if !cfg.echo_mode {
            let mut data = self.data.lock().await;
            if let Some(handle) = data.debounce_task.take() {
                handle.abort();
            }
            data.debounce_started_at = None;
        }
    }

    pub async fn accept_current(self: &Arc<Self>) -> Result<(), String> {
        let (replacement, expected_app) = {
            let mut data = self.data.lock().await;
            if data.is_selection_mode {
                return Err("划词翻译仅支持只读查看与复制".to_string());
            }
            let Some(rep) = data.current_replacement.take() else {
                return Err("当前没有可替换的译文".to_string());
            };
            (rep, data.last_observed_app.clone())
        };

        match replacement {
            ReadyReplacement::Direct { translation: tr, source } => {
                {
                    let mut data = self.data.lock().await;
                    data.overlay_visible = false;
                    data.is_preview_mode = false;
                    data.ime_composing = false;
                    data.ime_last_event_at = None;
                    data.ime_suppressed = false;
                    data.last_displayed_translation = None;
                    data.last_payload = None;
                    data.last_translated_text = None;
                    data.user_pinned_pos = None;
                    data.pending_ctx = None;
                    data.replace_lock_until = Some(Instant::now() + REPLACE_LOCK_DURATION);
                    data.last_replaced_text = Some(tr.clone());
                    data.last_observed_text = tr.clone();
                    if let Some(cancel) = data.in_flight_cancel.take() {
                        cancel.cancel();
                    }
                    if let Some(cancel) = data.full_replace_cancel.take() {
                        cancel.cancel();
                    }
                    data.full_replace_source_text = None;
                    if let Some(handle) = data.debounce_task.take() {
                        handle.abort();
                    }
                    data.debounce_started_at = None;
                    if let Some(handle) = data.key_settle_task.take() {
                        handle.abort();
                    }
                    if let Some(handle) = data.selection_settle_task.take() {
                        handle.abort();
                    }
                    data.cancel_empty_dismiss();
                    if let Some(handle) = data.active_watch_task.take() {
                        handle.abort();
                    }
                }

                let _ = self.bridge.hide_native_overlay(false);

                let bridge = Arc::clone(&self.bridge);
                tokio::task::spawn_blocking(move || bridge.replace_text_checked(&tr, &source, &expected_app))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())
            }
            ReadyReplacement::TruncatedNeedsFull {
                mut full_text,
                mut full_char_count,
                source_lang: _,
                target_lang: _,
                mut input_rect,
            } => {
                if let Some(live) = self.query_context_async().await {
                    if live.capability == ReadCapability::FullText {
                        if live.text.trim().is_empty() {
                            self.dismiss().await;
                            return Err("当前输入框为空".to_string());
                        }
                        if live.text != full_text {
                            full_text = live.text;
                            full_char_count = full_text.chars().count();
                        }
                        if live.input_rect.is_some() {
                            input_rect = live.input_rect;
                        }
                    }
                }

                let cfg = self.config_store.get();
                let pair = resolve_lang_pair(
                    &full_text,
                    &cfg.source_lang,
                    &cfg.target_lang,
                    &cfg.secondary_lang,
                    cfg.auto_bidirectional,
                );

                if let Err(msg) = validate_full_replace_length(full_char_count) {
                    self.present_overlay(
                        input_rect,
                        OverlayPayload {
                            status: OverlayStatus::Error,
                            source_lang: pair.source_lang,
                            target_lang: pair.target_lang,
                            original_text: String::new(),
                            translated_text: String::new(),
                            provider_name: cfg.active_provider.display_name().to_string(),
                            error_message: Some(msg.clone()),
                        },
                        None,
                    )
                    .await;
                    return Err(msg);
                }

                let cancel = CancellationToken::new();
                let seq = {
                    let mut data = self.data.lock().await;
                    if let Some(handle) = data.debounce_task.take() {
                        handle.abort();
                    }
                    data.debounce_started_at = None;
                    if let Some(c) = data.in_flight_cancel.take() {
                        c.cancel();
                    }
                    if let Some(c) = data.full_replace_cancel.take() {
                        c.cancel();
                    }
                    data.request_seq += 1;
                    data.is_preview_mode = false;
                    data.full_replace_cancel = Some(cancel.clone());
                    data.full_replace_source_text = Some(full_text.clone());
                    data.last_observed_text = full_text.clone();
                    if data.active_watch_task.is_none() {
                        data.active_watch_task = Some(self.spawn_active_watch_task());
                    }
                    data.request_seq
                };

                self.present_overlay(
                    input_rect,
                    OverlayPayload {
                        status: OverlayStatus::Translating,
                        source_lang: pair.source_lang.clone(),
                        target_lang: pair.target_lang.clone(),
                        original_text: String::new(),
                        translated_text: format!(
                            "正在翻译全文（{} 字），完成后自动替换…",
                            full_char_count
                        ),
                        provider_name: cfg.active_provider.display_name().to_string(),
                        error_message: None,
                    },
                    None,
                )
                .await;

                let sm = Arc::clone(self);
                tauri::async_runtime::spawn(async move {
                    sm.run_full_text_replace(
                        seq,
                        full_text,
                        pair.source_lang,
                        pair.target_lang,
                        input_rect,
                        expected_app,
                        cancel,
                    )
                    .await;
                });

                Ok(())
            }
        }
    }

    async fn run_full_text_replace(
        self: &Arc<Self>,
        seq: u64,
        full_text: String,
        source_lang: String,
        target_lang: String,
        input_rect: Option<ScreenRect>,
        expected_app: String,
        cancel: CancellationToken,
    ) {
        let cfg = self.config_store.get();
        if !cfg.enabled || cancel.is_cancelled() {
            return;
        }

        let cache_key = CacheKey::new(&cfg, &source_lang, &target_lang, &full_text);

        let result = if let Some(cached) = self.cache.get(&cache_key) {
            Ok(cached)
        } else {
            match self
                .router
                .build_provider(&cfg, &self.config_store, &self.secrets)
            {
                Ok(p) => {
                    let req = TranslateRequest {
                        text: full_text.clone(),
                        source_lang: source_lang.clone(),
                        target_lang: target_lang.clone(),
                    };
                    match tokio::time::timeout(
                        FULL_REPLACE_TRANSLATE_TIMEOUT,
                        p.translate(req, cancel.clone()),
                    )
                    .await
                    {
                        Ok(r) => r,
                        Err(_) => {
                            cancel.cancel();
                            Err(anyhow::anyhow!(
                                "全文翻译超时（{}s）",
                                FULL_REPLACE_TRANSLATE_TIMEOUT.as_secs()
                            ))
                        }
                    }
                }
                Err(e) => Err(e),
            }
        };

        if cancel.is_cancelled() {
            return;
        }

        let still_active = {
            let data = self.data.lock().await;
            data.request_seq == seq
                && data.full_replace_source_text.as_deref() == Some(full_text.as_str())
        };
        if !still_active {
            return;
        }

        match result {
            Ok(translated) => {
                // Final UIA safety check right before overwriting input box
                if let Some(live) = self.query_context_async().await {
                    if live.capability == ReadCapability::FullText && live.text != full_text {
                        {
                            let mut data = self.data.lock().await;
                            if data.request_seq == seq {
                                data.full_replace_cancel = None;
                                data.full_replace_source_text = None;
                                data.last_translated_text = None;
                            }
                        }
                        if cfg.echo_mode {
                            self.schedule_from_context(live, ScheduleOpts::normal()).await;
                        } else {
                            let mut data = self.data.lock().await;
                            data.last_observed_app = live.app_id;
                            data.last_observed_text = live.text;
                            drop(data);
                            self.dismiss().await;
                        }
                        return;
                    }
                }

                let should_replace = {
                    let mut data = self.data.lock().await;
                    if cancel.is_cancelled()
                        || data.request_seq != seq
                        || data.full_replace_source_text.as_deref() != Some(full_text.as_str())
                    {
                        false
                    } else {
                        data.full_replace_cancel = None;
                        data.full_replace_source_text = None;
                        data.overlay_visible = false;
                        data.is_preview_mode = false;
                        data.ime_composing = false;
                        data.ime_last_event_at = None;
                        data.ime_suppressed = false;
                        data.current_replacement = None;
                        data.last_displayed_translation = None;
                        data.last_payload = None;
                        data.last_translated_text = None;
                        data.user_pinned_pos = None;
                        data.pending_ctx = None;
                        data.replace_lock_until = Some(Instant::now() + REPLACE_LOCK_DURATION);
                        data.last_replaced_text = Some(translated.clone());
                        data.last_observed_text = translated.clone();
                        if let Some(c) = data.in_flight_cancel.take() {
                            c.cancel();
                        }
                        if let Some(handle) = data.debounce_task.take() {
                            handle.abort();
                        }
                        data.debounce_started_at = None;
                        if let Some(handle) = data.key_settle_task.take() {
                            handle.abort();
                        }
                        if let Some(handle) = data.selection_settle_task.take() {
                            handle.abort();
                        }
                        data.cancel_empty_dismiss();
                        if let Some(handle) = data.active_watch_task.take() {
                            handle.abort();
                        }
                        true
                    }
                };

                if !should_replace {
                    return;
                }

                self.cache.put(cache_key, translated.clone());
                let _ = self.bridge.hide_native_overlay(false);
                let bridge = Arc::clone(&self.bridge);
                let replacement = tokio::task::spawn_blocking(move || {
                    bridge.replace_text_checked(&translated, &full_text, &expected_app)
                })
                .await;
                if let Ok(Err(error)) = replacement {
                    log::warn!("Full-text replacement skipped: {error}");
                }
            }
            Err(err) => {
                let msg = err.to_string();
                {
                    let mut data = self.data.lock().await;
                    if data.request_seq == seq {
                        data.full_replace_cancel = None;
                        data.full_replace_source_text = None;
                    }
                }
                if msg.contains("已取消") || cancel.is_cancelled() {
                    return;
                }
                self.present_overlay(
                    input_rect,
                    OverlayPayload {
                        status: OverlayStatus::Error,
                        source_lang,
                        target_lang,
                        original_text: String::new(),
                        translated_text: String::new(),
                        provider_name: cfg.active_provider.display_name().to_string(),
                        error_message: Some(msg),
                    },
                    None,
                )
                .await;
            }
        }
    }

    pub async fn dismiss(&self) {
        let mut data = self.data.lock().await;
        self.dismiss_overlay(&mut data, false);
    }

    fn dismiss_overlay(&self, data: &mut MachineData, fade: bool) {
        if let Some(cancel) = data.in_flight_cancel.take() {
            cancel.cancel();
        }
        if let Some(cancel) = data.full_replace_cancel.take() {
            cancel.cancel();
        }
        data.full_replace_source_text = None;
        if let Some(handle) = data.debounce_task.take() {
            handle.abort();
        }
        data.debounce_started_at = None;
        if let Some(handle) = data.key_settle_task.take() {
            handle.abort();
        }
        if let Some(handle) = data.selection_settle_task.take() {
            handle.abort();
        }
        data.cancel_empty_dismiss();
        if let Some(handle) = data.active_watch_task.take() {
            handle.abort();
        }
        data.current_replacement = None;
        data.is_preview_mode = false;
        data.is_selection_mode = false;
        data.selection_started_at = None;
        data.ime_composing = false;
        data.ime_last_event_at = None;
        data.ime_suppressed = false;
        data.last_displayed_translation = None;
        data.last_payload = None;
        data.last_translated_text = None;
        data.user_pinned_pos = None;
        data.pending_ctx = None;
        if !data.overlay_visible {
            return;
        }
        data.overlay_visible = false;
        let _ = self.bridge.hide_native_overlay(fade);
    }

    pub async fn dismiss_if_preview(&self) {
        if self.data.lock().await.is_preview_mode {
            self.dismiss().await;
        }
    }

    pub async fn trigger_fallback_capture(self: &Arc<Self>) {
        let cfg = self.config_store.get();
        if !cfg.enabled {
            return;
        }
        let bridge = Arc::clone(&self.bridge);
        let ctx_opt = tokio::task::spawn_blocking(move || bridge.capture_via_clipboard().ok().flatten())
            .await
            .ok()
            .flatten();

        if let Some(ctx) = ctx_opt {
            if !is_app_allowed_with_trial(
                &ctx.app_id,
                &cfg,
                self.trial_input_active.load(Ordering::Acquire),
            ) {
                return;
            }
            self.schedule_from_context(ctx, ScheduleOpts::immediate()).await;
        }
    }

    pub async fn trigger_selection_translate(self: &Arc<Self>) {
        let cfg = self.config_store.get();
        if !cfg.enabled || cfg.selection_trigger_mode == SelectionTriggerMode::Off {
            return;
        }
        {
            let mut data = self.data.lock().await;
            if data.selection_capturing {
                return;
            }
            data.selection_capturing = true;
        }

        let bridge = Arc::clone(&self.bridge);
        let captured = tokio::task::spawn_blocking(move || bridge.capture_selected_text())
            .await
            .ok()
            .and_then(|res| res.ok().flatten());

        self.data.lock().await.selection_capturing = false;

        let Some(ctx) = captured else {
            return;
        };
        if ctx.is_password {
            return;
        }
        if ctx.text.trim().is_empty() {
            return;
        }
        self.start_selection_translation(ctx.text, ctx.app_id, ctx.input_rect)
            .await;
    }

    async fn start_selection_translation(
        self: &Arc<Self>,
        raw_text: String,
        app_id: String,
        input_rect: Option<ScreenRect>,
    ) {
        let cfg = self.config_store.get();
        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            return;
        }

        let pair = resolve_lang_pair(
            trimmed,
            &cfg.source_lang,
            &cfg.target_lang,
            &cfg.secondary_lang,
            cfg.auto_bidirectional,
        );
        let char_count = raw_text.chars().count();

        let mut loading_payload = OverlayPayload {
            status: OverlayStatus::Translating,
            source_lang: pair.source_lang.clone(),
            target_lang: pair.target_lang.clone(),
            original_text: raw_text.clone(),
            translated_text: String::new(),
            provider_name: cfg.active_provider.display_name().to_string(),
            error_message: None,
        };
        let (seq, cancel) = {
            let mut data = self.data.lock().await;
            if data.is_selection_mode && data.last_observed_app == app_id
                && data.last_observed_text == raw_text
            {
                if let Some(previous) = data.visible_translation_for(&loading_payload) {
                    loading_payload.translated_text.clone_from(&previous.translated_text);
                }
            }
            if let Some(handle) = data.debounce_task.take() {
                handle.abort();
            }
            data.debounce_started_at = None;
            if let Some(handle) = data.key_settle_task.take() {
                handle.abort();
            }
            if let Some(handle) = data.selection_settle_task.take() {
                handle.abort();
            }
            data.cancel_empty_dismiss();
            if let Some(handle) = data.active_watch_task.take() {
                handle.abort();
            }
            if let Some(c) = data.in_flight_cancel.take() {
                c.cancel();
            }
            if let Some(c) = data.full_replace_cancel.take() {
                c.cancel();
            }
            data.full_replace_source_text = None;
            data.request_seq += 1;
            let seq = data.request_seq;
            let cancel = CancellationToken::new();
            data.in_flight_cancel = Some(cancel.clone());
            data.is_preview_mode = false;
            data.is_selection_mode = true;
            data.selection_started_at = Some(Instant::now());
            data.ime_composing = false;
            data.ime_last_event_at = None;
            data.ime_suppressed = false;
            data.current_replacement = None;
            data.last_displayed_translation = None;
            data.user_pinned_pos = None;
            data.pending_ctx = None;
            data.last_observed_app = app_id;
            data.last_observed_text = raw_text.clone();
            data.last_translated_text = None;
            data.last_anchor_rect = input_rect;
            (seq, cancel)
        };

        if let Err(msg) = validate_selection_length(char_count) {
            self.data.lock().await.in_flight_cancel = None;
            self.present_overlay(
                input_rect,
                OverlayPayload {
                    status: OverlayStatus::Error,
                    source_lang: pair.source_lang,
                    target_lang: pair.target_lang,
                    original_text: String::new(),
                    translated_text: String::new(),
                    provider_name: cfg.active_provider.display_name().to_string(),
                    error_message: Some(msg),
                },
                None,
            )
            .await;
            return;
        }

        if !is_provider_configured(&cfg, &self.secrets) {
            self.data.lock().await.in_flight_cancel = None;
            self.present_overlay(
                input_rect,
                OverlayPayload {
                    status: OverlayStatus::Error,
                    source_lang: pair.source_lang,
                    target_lang: pair.target_lang,
                    original_text: String::new(),
                    translated_text: String::new(),
                    provider_name: cfg.active_provider.display_name().to_string(),
                    error_message: Some(format!(
                        "{} 尚未配置密钥或接口参数",
                        cfg.active_provider.display_name()
                    )),
                },
                None,
            )
            .await;
            return;
        }

        let cache_key = CacheKey::new(&cfg, &pair.source_lang, &pair.target_lang, &raw_text);
        if let Some(cached) = self
            .session_cache
            .get(&cache_key)
            .or_else(|| self.cache.get(&cache_key))
        {
            self.session_cache.put(cache_key, cached.clone());
            {
                let mut data = self.data.lock().await;
                if data.request_seq != seq || !data.is_selection_mode {
                    return;
                }
                data.in_flight_cancel = None;
                data.last_displayed_translation = Some(cached.clone());
            }
            self.present_overlay(
                input_rect,
                OverlayPayload {
                    status: OverlayStatus::Ready,
                    source_lang: pair.source_lang,
                    target_lang: pair.target_lang,
                    original_text: raw_text,
                    translated_text: cached,
                    provider_name: cfg.active_provider.display_name().to_string(),
                    error_message: None,
                },
                None,
            )
            .await;
            return;
        }

        self.present_overlay(input_rect, loading_payload, None).await;

        let sm = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            sm.run_selection_translation(
                seq,
                raw_text,
                pair.source_lang,
                pair.target_lang,
                input_rect,
                cancel,
            )
            .await;
        });
    }

    async fn run_selection_translation(
        self: &Arc<Self>,
        seq: u64,
        raw_text: String,
        source_lang: String,
        target_lang: String,
        input_rect: Option<ScreenRect>,
        cancel: CancellationToken,
    ) {
        let cfg = self.config_store.get();
        if cancel.is_cancelled() {
            return;
        }
        let provider = match self
            .router
            .build_provider(&cfg, &self.config_store, &self.secrets)
        {
            Ok(p) => p,
            Err(err) => {
                let mut data = self.data.lock().await;
                if data.request_seq != seq {
                    return;
                }
                data.in_flight_cancel = None;
                drop(data);
                self.present_overlay(
                    input_rect,
                    OverlayPayload {
                        status: OverlayStatus::Error,
                        source_lang,
                        target_lang,
                        original_text: String::new(),
                        translated_text: String::new(),
                        provider_name: cfg.active_provider.display_name().to_string(),
                        error_message: Some(err.to_string()),
                    },
                    None,
                )
                .await;
                return;
            }
        };

        let req = TranslateRequest {
            text: raw_text.clone(),
            source_lang: source_lang.clone(),
            target_lang: target_lang.clone(),
        };

        let on_chunk = self.stream_overlay_callback(
            seq,
            input_rect,
            OverlayPayload {
                status: OverlayStatus::Translating,
                source_lang: source_lang.clone(),
                target_lang: target_lang.clone(),
                original_text: raw_text.clone(),
                translated_text: String::new(),
                provider_name: provider.display_name().to_string(),
                error_message: None,
            },
            true,
        );

        let result = match tokio::time::timeout(
            FULL_REPLACE_TRANSLATE_TIMEOUT,
            provider.translate_stream(req, on_chunk, cancel.clone()),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => {
                cancel.cancel();
                Err(anyhow::anyhow!(
                    "划词翻译超时（{}s）",
                    FULL_REPLACE_TRANSLATE_TIMEOUT.as_secs()
                ))
            }
        };

        let still_latest = {
            let mut data = self.data.lock().await;
            if data.request_seq == seq && data.is_selection_mode {
                data.in_flight_cancel = None;
                true
            } else {
                false
            }
        };
        if !still_latest {
            return;
        }

        match result {
            Ok(translated) => {
                let cache_key = CacheKey::new(&cfg, &source_lang, &target_lang, &raw_text);
                self.session_cache
                    .put(cache_key.clone(), translated.clone());
                self.cache.put(cache_key, translated.clone());
                self.data.lock().await.last_displayed_translation = Some(translated.clone());
                self.present_overlay(
                    input_rect,
                    OverlayPayload {
                        status: OverlayStatus::Ready,
                        source_lang,
                        target_lang,
                        original_text: raw_text,
                        translated_text: translated,
                        provider_name: provider.display_name().to_string(),
                        error_message: None,
                    },
                    None,
                )
                .await;
            }
            Err(err) => {
                if cancel.is_cancelled() {
                    return;
                }
                self.present_overlay(
                    input_rect,
                    OverlayPayload {
                        status: OverlayStatus::Error,
                        source_lang,
                        target_lang,
                        original_text: String::new(),
                        translated_text: String::new(),
                        provider_name: provider.display_name().to_string(),
                        error_message: Some(err.to_string()),
                    },
                    None,
                )
                .await;
            }
        }
    }

    pub async fn retranslate_current(self: &Arc<Self>) {
        let (is_preview, is_selection, text, app_id, rect) = {
            let data = self.data.lock().await;
            if !data.overlay_visible {
                return;
            }
            (
                data.is_preview_mode,
                data.is_selection_mode,
                data.last_observed_text.clone(),
                data.last_observed_app.clone(),
                data.last_anchor_rect,
            )
        };
        if is_preview {
            self.preview_sample_overlay().await;
            return;
        }
        if text.trim().is_empty() {
            return;
        }
        if is_selection {
            self.start_selection_translation(text, app_id, rect).await;
            return;
        }
        let ctx = FocusedInputContext {
            app_id,
            text,
            placeholder_hint: None,
            input_rect: rect,
            is_password: false,
            is_editable: true,
            capability: crate::platform::ReadCapability::FullText,
        };
        self.schedule_from_context(ctx, ScheduleOpts::immediate()).await;
    }

    pub async fn is_overlay_visible(&self) -> bool {
        self.data.lock().await.overlay_visible
    }

    pub async fn runtime_status(&self) -> RuntimeStatus {
        let cfg = self.config_store.get();
        let data = self.data.lock().await;
        RuntimeStatus {
            enabled: cfg.enabled,
            active_provider: cfg.active_provider,
            target_lang: cfg.target_lang,
            overlay_visible: data.overlay_visible,
            last_app_id: if data.last_observed_app.is_empty() {
                None
            } else {
                Some(data.last_observed_app.clone())
            },
        }
    }

    pub fn clear_cache(&self) {
        self.cache.clear();
        self.session_cache.clear();
    }

    pub async fn reset_translation(&self) {
        let mut data = self.data.lock().await;
        data.request_seq += 1;
        self.dismiss_overlay(&mut data, false);
        self.clear_cache();
    }

    pub async fn preview_sample_overlay(self: &Arc<Self>) {
        let cfg = self.config_store.get();
        let sample_text = if cfg.overlay_max_lines >= 2 {
            match cfg.target_lang.to_lowercase().as_str() {
                "zh" | "zh-cn" | "zh-hans" => "你好，下午方便开个短会吗？我把最新的跨端开发方案和排期也一并同步给你。",
                "ja" => "こんにちは、午後に少し打ち合わせできますか？最新のクロスプラットフォーム開発計画も共有します。",
                "ko" => "안녕하세요, 오늘 오후에 잠깐 회의 가능하신가요? 최신 크로스 플랫폼 개발 계획도 함께 공유드릴게요.",
                _ => "Hi, are you free for a quick meeting this afternoon? I'll share the latest cross-platform roadmap and schedule with you.",
            }
        } else {
            match cfg.target_lang.to_lowercase().as_str() {
                "zh" | "zh-cn" | "zh-hans" => "你好，下午方便开个短会吗？",
                "ja" => "こんにちは、午後に少し打ち合わせできますか？",
                "ko" => "안녕하세요, 오늘 오후에 잠깐 회의 가능하신가요?",
                _ => "Hi, are you free for a quick meeting this afternoon?",
            }
        }
        .to_string();

        let anchor = if let Some(win) = self.app.get_webview_window("settings") {
            if let (Ok(pos), Ok(size)) = (win.outer_position(), win.outer_size()) {
                // The macOS panel and accessibility coordinates are in screen points.
                #[cfg(target_os = "macos")]
                let (pos, size) = {
                    let scale = win.scale_factor().unwrap_or(1.0);
                    (pos.to_logical::<i32>(scale), size.to_logical::<u32>(scale))
                };
                Some(ScreenRect {
                    x: pos.x + (size.width as i32 - 436).max(0) / 2,
                    y: pos.y + 120,
                    width: 436,
                    height: 36,
                })
            } else {
                None
            }
        } else {
            None
        };

        {
            let mut data = self.data.lock().await;
            data.is_preview_mode = true;
            data.last_anchor_rect = anchor;
        }

        self.present_overlay(
            anchor,
            OverlayPayload {
                status: OverlayStatus::Ready,
                source_lang: "zh".to_string(),
                target_lang: cfg.target_lang,
                original_text: "你好，下午方便开个短会吗？".to_string(),
                translated_text: sample_text,
                provider_name: cfg.active_provider.display_name().to_string(),
                error_message: None,
            },
            None,
        )
        .await;
    }
}

fn resolve_menu_app_id(is_preview: bool, app_id: &str) -> Option<String> {
    let trimmed = app_id.trim();
    if is_preview || trimmed.is_empty() || is_own_app(trimmed) {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn build_render_state(
    cfg: &AppConfig,
    live: &LiveOverlayStyle,
    payload: &OverlayPayload,
    placement: OverlayPlacement,
    read_only: bool,
    current_app_id: Option<String>,
) -> OverlayRenderState {
    let status = match payload.status {
        OverlayStatus::Translating => NativeOverlayStatus::Translating,
        OverlayStatus::Ready => NativeOverlayStatus::Ready,
        OverlayStatus::Error => NativeOverlayStatus::Error,
    };
    let text = if payload.status == OverlayStatus::Error {
        payload
            .error_message
            .clone()
            .unwrap_or_else(|| "翻译失败".to_string())
    } else {
        payload.translated_text.clone()
    };
    OverlayRenderState {
        status,
        target_lang: payload.target_lang.clone(),
        text,
        theme: live.theme.unwrap_or(cfg.theme),
        opacity: live.opacity.unwrap_or(cfg.overlay_opacity),
        max_lines: live.max_lines.unwrap_or(cfg.overlay_max_lines),
        font_family: live
            .font_family
            .clone()
            .unwrap_or_else(|| cfg.overlay_font_family.clone()),
        font_size: live.font_size.unwrap_or(cfg.overlay_font_size),
        read_only,
        placement,
        current_app_id,
        echo_mode: cfg.echo_mode,
    }
}

pub fn is_ime_overlay_process(app_id: &str) -> bool {
    let lower = app_id.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    matches!(
        lower.as_str(),
        "textinputhost.exe"
            | "chsime.exe"
            | "ctfmon.exe"
            | "inputpersonalization.exe"
            | "imeservice.exe"
            | "imewatchdog.exe"
            | "imebroker.exe"
    ) || lower.contains("wetype")
        || lower.contains("sogou")
        || lower.contains("baiduime")
        || lower.contains("qqpinyin")
        || lower.contains("weasel")
        || lower.contains("iflyime")
}

fn build_ready_replacement(
    sliced: &SlicedText,
    full_text: &str,
    translated: &str,
    source_lang: &str,
    target_lang: &str,
    input_rect: Option<ScreenRect>,
) -> ReadyReplacement {
    if !sliced.truncated {
        ReadyReplacement::Direct {
            translation: translated.to_string(),
            source: full_text.to_string(),
        }
    } else {
        ReadyReplacement::TruncatedNeedsFull {
            full_text: full_text.to_string(),
            full_char_count: full_text.chars().count(),
            source_lang: source_lang.to_string(),
            target_lang: target_lang.to_string(),
            input_rect,
        }
    }
}

pub fn validate_selection_length(char_count: usize) -> Result<(), String> {
    if char_count > MAX_FULL_REPLACE_CHARS {
        return Err(format!(
            "选中内容共 {} 字，超过 {} 字符上限",
            char_count, MAX_FULL_REPLACE_CHARS
        ));
    }
    Ok(())
}

pub fn validate_full_replace_length(full_char_count: usize) -> Result<(), String> {
    if full_char_count > MAX_FULL_REPLACE_CHARS {
        if full_char_count >= UIA_READ_CAP_CHARS {
            return Err(format!(
                "内容超过 {} 字符上限，暂不支持替换",
                MAX_FULL_REPLACE_CHARS
            ));
        }
        return Err(format!(
            "内容共 {} 字，超过 {} 字符上限，暂不支持替换",
            full_char_count, MAX_FULL_REPLACE_CHARS
        ));
    }
    Ok(())
}

pub fn compute_debounce_ms(
    config: &AppConfig,
    text: &str,
    force_immediate: bool,
    is_deletion: bool,
) -> u64 {
    if force_immediate {
        return 0;
    }
    let base_ms = config.debounce_ms_override.unwrap_or(match config.active_provider {
        ProviderId::OpenAiCompat => DEFAULT_LLM_DEBOUNCE_MS,
        ProviderId::Deepl | ProviderId::Tencent => DEFAULT_FAST_MT_DEBOUNCE_MS,
    });
    let ime_grace_ms = if !is_deletion && looks_like_standalone_pinyin(text) {
        IME_STANDALONE_PINYIN_GRACE_MS
    } else {
        0
    };
    base_ms + ime_grace_ms
}

fn signal_kind_rank(sig: &InputSignal) -> Option<usize> {
    match sig {
        InputSignal::KeyActivity => Some(0),
        InputSignal::DeleteActivity => Some(1),
        InputSignal::ValueChanged => Some(2),
        InputSignal::TextSelectionChanged => Some(3),
        InputSignal::ImeChanged => Some(4),
        _ => None,
    }
}

fn coalesce_signals(first: InputSignal, rest: Vec<InputSignal>) -> Vec<InputSignal> {
    let mut out = Vec::with_capacity(1 + rest.len());
    let mut burst: Vec<InputSignal> = Vec::new();

    let flush_burst = |burst: &mut Vec<InputSignal>, out: &mut Vec<InputSignal>| {
        if burst.is_empty() {
            return;
        }
        let has_delete = burst.iter().any(|s| matches!(s, InputSignal::DeleteActivity));
        let mut last_idx = [None::<usize>; 5];
        for (idx, s) in burst.iter().enumerate() {
            if let Some(r) = signal_kind_rank(s) {
                last_idx[r] = Some(idx);
            }
        }
        for (idx, sig) in burst.drain(..).enumerate() {
            let Some(r) = signal_kind_rank(&sig) else {
                out.push(sig);
                continue;
            };
            if has_delete && r == 0 {
                continue;
            }
            if last_idx[r] == Some(idx) {
                out.push(sig);
            }
        }
    };

    for sig in std::iter::once(first).chain(rest) {
        if signal_kind_rank(&sig).is_some() {
            burst.push(sig);
        } else {
            flush_burst(&mut burst, &mut out);
            out.push(sig);
        }
    }
    flush_burst(&mut burst, &mut out);
    out
}

pub fn is_same_input_box(
    prev_app: &str,
    prev_rect: Option<ScreenRect>,
    next_app: &str,
    next_rect: Option<ScreenRect>,
) -> bool {
    if prev_app.is_empty() || !prev_app.eq_ignore_ascii_case(next_app) {
        return false;
    }
    match (prev_rect, next_rect) {
        (Some(a), Some(b)) => {
            let top_close = (a.y - b.y).abs() <= 48;
            let bottom_close = ((a.y + a.height) - (b.y + b.height)).abs() <= 48;
            (a.x - b.x).abs() <= 48 && (top_close || bottom_close)
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_preview_waits_for_an_append_or_revision() {
        let previous = OverlayPayload {
            status: OverlayStatus::Translating,
            source_lang: "en".into(),
            target_lang: "zh".into(),
            original_text: "Can we meet this afternoon?".into(),
            translated_text: " 今天下午见 ☕ ".into(),
            provider_name: "AI 兼容".into(),
            error_message: None,
        };
        let mut data = MachineData {
            overlay_visible: true,
            last_payload: Some(previous.clone()),
            ..Default::default()
        };

        assert!(data.has_visible_stream_prefix(&previous, "今天"));
        assert!(data.has_visible_stream_prefix(&previous, "今天下午见 ☕"));
        assert!(!data.has_visible_stream_prefix(&previous, "今天下午见 ☕？"));
        assert!(!data.has_visible_stream_prefix(&previous, "今天晚上见"));
        let other_language = OverlayPayload {
            target_lang: "ja".into(),
            ..previous.clone()
        };
        assert!(!data.has_visible_stream_prefix(&other_language, "今天"));
        let other_request = OverlayPayload {
            original_text: "Can we meet this week?".into(),
            ..previous.clone()
        };
        assert!(!data.has_visible_stream_prefix(&other_request, "今天"));
        data.overlay_visible = false;
        assert!(!data.has_visible_stream_prefix(&previous, "今天"));
    }

    #[test]
    fn cooldown_prevents_self_translation_loop() {
        let now = Instant::now();
        let mut data = MachineData::default();
        assert!(!data.should_skip_for_cooldown("Hello world", now));

        data.replace_lock_until = Some(now + REPLACE_LOCK_DURATION);
        data.last_replaced_text = Some("Hello world".to_string());

        // Within short replace lock: skipped
        assert!(data.should_skip_for_cooldown("Hello world", now + Duration::from_millis(120)));
        // After lock expires: identical replaced text is still skipped so we don't re-translate our own output
        assert!(data.should_skip_for_cooldown("Hello world", now + Duration::from_millis(400)));
        // After lock expires and user undoes/edits text: allowed immediately
        assert!(!data.should_skip_for_cooldown("你好世界", now + Duration::from_millis(400)));
    }

    #[test]
    fn session_cache_retains_latest_50_entries_for_undo_recall() {
        let session = TranslationCache::new(50);
        for i in 1..=51 {
            let k = CacheKey {
                provider: ProviderId::Deepl,
                openai_profile: None,
                source_lang: "zh".into(),
                target_lang: "en".into(),
                text: format!("句子{}", i),
            };
            session.put(k, format!("sentence {}", i));
        }
        let first = CacheKey {
            provider: ProviderId::Deepl,
            openai_profile: None,
            source_lang: "zh".into(),
            target_lang: "en".into(),
            text: "句子1".into(),
        };
        let second = CacheKey {
            text: "句子2".into(),
            ..first.clone()
        };
        let latest = CacheKey {
            text: "句子51".into(),
            ..first.clone()
        };
        assert!(session.get(&first).is_none());
        assert_eq!(session.get(&second).as_deref(), Some("sentence 2"));
        assert_eq!(session.get(&latest).as_deref(), Some("sentence 51"));
    }

    #[test]
    fn focus_baseline_prevents_translating_static_placeholder() {
        let mut data = MachineData::default();
        data.focus_baseline_text = Some("Work with Codex".to_string());
        assert!(data.is_focus_baseline_hint("Work with Codex"));
        assert!(!data.is_focus_baseline_hint("你好"));

        // Short single-line baseline hint must remain recognized even after user types and clears
        let base_trimmed = data.focus_baseline_text.as_deref().unwrap().trim();
        let should_clear = base_trimmed.contains('\n') || base_trimmed.chars().count() > 80;
        assert!(!should_clear);
        assert!(data.is_focus_baseline_hint("Work with Codex"));
    }

    #[test]
    fn same_input_box_and_ime_overlay_detection() {
        assert!(is_ime_overlay_process("TextInputHost.exe"));
        assert!(is_ime_overlay_process("chsime.exe"));
        assert!(is_ime_overlay_process("ImeService.exe"));
        assert!(is_ime_overlay_process("ImeWatchdog.exe"));
        assert!(is_ime_overlay_process("WeType.exe"));
        assert!(is_ime_overlay_process("SogouCloud.exe"));
        assert!(is_ime_overlay_process("WeaselServer.exe"));
        assert!(!is_ime_overlay_process("chrome.exe"));

        let now = Instant::now();
        let mut ime_data = MachineData::default();
        assert!(!ime_data.is_ime_composing_active(now));
        ime_data.ime_composing = true;
        ime_data.ime_last_event_at = Some(now);
        assert!(ime_data.is_ime_composing_active(now + Duration::from_millis(900)));
        assert!(!ime_data.is_ime_composing_active(now + Duration::from_secs(3)));

        let r1 = Some(ScreenRect {
            x: 200,
            y: 400,
            width: 500,
            height: 36,
        });
        let r_grew = Some(ScreenRect {
            x: 200,
            y: 400,
            width: 500,
            height: 72,
        });
        let r_other = Some(ScreenRect {
            x: 200,
            y: 700,
            width: 500,
            height: 36,
        });
        assert!(is_same_input_box("chrome.exe", r1, "chrome.exe", r_grew));
        assert!(!is_same_input_box("chrome.exe", r1, "chrome.exe", r_other));
        assert!(!is_same_input_box("chrome.exe", r1, "notepad.exe", r_grew));
    }

    #[test]
    fn ime_change_without_show_never_sticks_and_aborted_edit_recovers() {
        let now = Instant::now();
        let mut data = MachineData::default();

        // EVENT_OBJECT_IME_CHANGE fired while not composing (e.g. Backspace in TSF) must be a no-op
        data.handle_ime_change_event(now);
        assert!(!data.ime_composing);
        assert!(data.ime_last_event_at.is_none());
        assert!(!data.is_ime_composing_active(now));

        // When composing already started via IME_SHOW, IME_CHANGE extends the deadline
        data.ime_composing = true;
        data.ime_last_event_at = Some(now);
        data.handle_ime_change_event(now + Duration::from_millis(400));
        assert!(data.is_ime_composing_active(now + Duration::from_millis(1500)));

        // Recovery invariant: unchanged observed text without a matching translated text or active task must re-trigger
        data.last_observed_app = "antigravity.exe".to_string();
        data.last_observed_text = "hello".to_string();
        data.last_translated_text = Some("hello world".to_string());
        assert!(!data.is_text_unchanged_and_handled("hello", "antigravity.exe"));

        // Once translated for the same text, subsequent duplicate UIA signals are skipped
        data.last_translated_text = Some("hello".to_string());
        assert!(data.is_text_unchanged_and_handled("hello", "antigravity.exe"));
    }

    #[test]
    fn continued_input_cancels_hold_without_rearming_on_duplicate_notifications() {
        let mut data = MachineData {
            last_observed_app: "test.editor".to_string(),
            empty_dismiss_task: Some(tauri::async_runtime::spawn(std::future::pending::<()>())),
            ..Default::default()
        };
        assert!(!data.cancel_empty_dismiss_for_new_input("", "test.editor"));
        assert!(!data.should_active_watch_dispatch("", "test.editor"));

        assert!(data.cancel_empty_dismiss_for_new_input("新", "test.editor"));
        assert!(data.empty_dismiss_task.is_none());
        assert!(data.should_active_watch_dispatch("新", "test.editor"));

        // Clearing after the one-character grace period starts a fresh two-second hold.
        data.last_observed_text = "新".to_string();
        data.empty_dismiss_task = Some(tauri::async_runtime::spawn(std::future::pending::<()>()));
        assert!(data.cancel_empty_dismiss_for_new_input("", "test.editor"));
        assert!(data.empty_dismiss_task.is_none());
    }

    #[test]
    fn active_watch_detects_deletions_and_skips_redundant_ticks() {
        let mut data = MachineData::default();
        data.last_observed_app = "antigravity.exe".to_string();
        data.last_observed_text = "hello world".to_string();
        data.last_translated_text = Some("hello world".to_string());

        // Same text already translated: watcher stays quiet
        assert!(!data.should_active_watch_dispatch("hello world", "antigravity.exe"));

        // Text changed via deletion in Chromium/Electron without WinEvent: watcher dispatches immediately
        assert!(data.should_active_watch_dispatch("hello", "antigravity.exe"));

        // While empty fade dismiss or IME suppression is active on the same observed text, suppress redundant ticks
        data.ime_suppressed = true;
        assert!(!data.should_active_watch_dispatch("hello world", "antigravity.exe"));
        data.ime_suppressed = false;

        // Even during ime_suppressed or anything else, if user actually deleted more text, watcher fires
        assert!(data.should_active_watch_dispatch("he", "antigravity.exe"));
    }

    #[test]
    fn same_input_box_supports_bottom_anchored_multiline_resize() {
        let tall = Some(ScreenRect {
            x: 320,
            y: 620,
            width: 600,
            height: 160,
        });
        let shrunk_bottom_anchored = Some(ScreenRect {
            x: 320,
            y: 740,
            width: 600,
            height: 40,
        });
        assert!(is_same_input_box(
            "antigravity.exe",
            tall,
            "antigravity.exe",
            shrunk_bottom_anchored
        ));
    }

    #[test]
    fn compute_debounce_ms_respects_provider_defaults_and_deletion_bypass() {
        let mut cfg = AppConfig::default();
        cfg.active_provider = ProviderId::Deepl;
        assert_eq!(compute_debounce_ms(&cfg, "你好", false, false), 300);
        assert_eq!(compute_debounce_ms(&cfg, "nihao", false, false), 750);
        assert_eq!(compute_debounce_ms(&cfg, "nihao", false, true), 300);
        assert_eq!(compute_debounce_ms(&cfg, "你好", true, false), 0);

        cfg.active_provider = ProviderId::OpenAiCompat;
        assert_eq!(compute_debounce_ms(&cfg, "你好", false, false), 420);
    }

    #[test]
    fn coalesce_signals_collapses_bursts_and_preserves_delete_and_control_signals() {
        let coalesced = coalesce_signals(
            InputSignal::KeyActivity,
            vec![
                InputSignal::KeyActivity,
                InputSignal::ValueChanged,
                InputSignal::DeleteActivity,
                InputSignal::ValueChanged,
                InputSignal::EnterPressed,
                InputSignal::CtrlSoloTap(100),
                InputSignal::CtrlTapInterrupted,
                InputSignal::CtrlSoloTap(250),
                InputSignal::AltSoloTap,
                InputSignal::KeyActivity,
                InputSignal::OutsideClick,
                InputSignal::EscapePressed,
            ],
        );
        assert_eq!(coalesced.len(), 10);
        assert!(matches!(coalesced[0], InputSignal::DeleteActivity));
        assert!(matches!(coalesced[1], InputSignal::ValueChanged));
        assert!(matches!(coalesced[2], InputSignal::EnterPressed));
        assert!(matches!(coalesced[3], InputSignal::CtrlSoloTap(_)));
        assert!(matches!(coalesced[4], InputSignal::CtrlTapInterrupted));
        assert!(matches!(coalesced[5], InputSignal::CtrlSoloTap(250)));
        assert!(matches!(coalesced[6], InputSignal::AltSoloTap));
        assert!(matches!(coalesced[7], InputSignal::KeyActivity));
        assert!(matches!(coalesced[8], InputSignal::OutsideClick));
        assert!(matches!(coalesced[9], InputSignal::EscapePressed));
    }

    #[test]
    fn clearing_in_flight_cancel_allows_recovery_on_mismatch() {
        let mut data = MachineData::default();
        let token = CancellationToken::new();
        data.request_seq = 5;
        data.in_flight_cancel = Some(token);
        data.last_observed_app = "antigravity.exe".to_string();
        data.last_observed_text = "hello".to_string();
        data.last_translated_text = Some("hello world".to_string());

        // While request is active, unchanged text is handled
        assert!(data.is_text_unchanged_and_handled("hello", "antigravity.exe"));

        // Once request finishes and clears in_flight_cancel without matching last_translated_text, recovery triggers
        data.in_flight_cancel = None;
        assert!(!data.is_text_unchanged_and_handled("hello", "antigravity.exe"));
    }

    #[test]
    fn build_ready_replacement_requires_full_translation_when_truncated() {
        let not_truncated = slice_for_translation("你好世界", 10, true);
        assert_eq!(
            build_ready_replacement(&not_truncated, "你好世界", "Hello world", "zh", "en", None),
            ReadyReplacement::Direct {
                translation: "Hello world".to_string(),
                source: "你好世界".to_string(),
            }
        );

        let truncated = slice_for_translation("1234567890", 4, true);
        assert_eq!(
            build_ready_replacement(&truncated, "1234567890", "7890-tr", "en", "zh", None),
            ReadyReplacement::TruncatedNeedsFull {
                full_text: "1234567890".to_string(),
                full_char_count: 10,
                source_lang: "en".to_string(),
                target_lang: "zh".to_string(),
                input_rect: None,
            }
        );
    }

    #[test]
    fn validate_full_replace_length_enforces_10000_char_ceiling() {
        assert!(validate_full_replace_length(10_000).is_ok());
        let err_exact = validate_full_replace_length(10_001).unwrap_err();
        assert!(err_exact.contains("10001"));
        assert!(err_exact.contains("10000"));
        let err_capped = validate_full_replace_length(12_000).unwrap_err();
        assert!(!err_capped.contains("12000"));
        assert!(err_capped.contains("10000"));
    }

    #[test]
    fn full_replace_cancellation_detects_input_change_and_wakes_watcher() {
        let mut data = MachineData::default();
        let token = CancellationToken::new();
        data.full_replace_cancel = Some(token.clone());
        data.full_replace_source_text = Some("original long text".to_string());
        data.last_observed_app = "antigravity.exe".to_string();
        data.last_observed_text = "original long text".to_string();

        // Same text: watcher stays quiet and cancellation does not fire
        assert!(!data.should_active_watch_dispatch("original long text", "antigravity.exe"));
        assert!(!data.cancel_full_replace_if_text_changed("original long text"));
        assert!(!token.is_cancelled());

        // Edited text: watcher immediately dispatches and cancellation fires
        assert!(data.should_active_watch_dispatch("original long text edited", "antigravity.exe"));
        assert!(data.cancel_full_replace_if_text_changed("original long text edited"));
        assert!(token.is_cancelled());
        assert!(data.full_replace_cancel.is_none());
        assert!(data.full_replace_source_text.is_none());
    }

    #[test]
    fn double_ctrl_tap_triggers_within_window_and_resets() {
        let mut data = MachineData::default();
        let t0 = 100;
        assert!(!data.register_ctrl_tap(t0));
        assert!(data.register_ctrl_tap(t0 + 260));
        // Third tap starts a fresh pair after reset
        assert!(!data.register_ctrl_tap(t0 + 320));
        // Expired tap does not trigger
        assert!(!data.register_ctrl_tap(t0 + 900));
    }

    #[test]
    fn validate_selection_length_enforces_10000_char_limit() {
        assert!(validate_selection_length(10_000).is_ok());
        let err = validate_selection_length(10_001).unwrap_err();
        assert!(err.contains("10001"));
        assert!(err.contains("10000"));
    }
}
