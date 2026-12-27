use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
    immediate_seq: Option<u64>,
    from_key_activity: bool,
    from_delete: bool,
    triggered_at: Instant,
}

impl ScheduleOpts {
    fn normal() -> Self {
        Self {
            immediate_seq: None,
            from_key_activity: false,
            from_delete: false,
            triggered_at: Instant::now(),
        }
    }

    fn immediate(seq: u64) -> Self {
        Self {
            immediate_seq: Some(seq),
            ..Self::normal()
        }
    }
}

#[derive(Debug, Clone)]
struct ReadyReplacement {
    input: FocusedInputContext,
    // A truncated preview needs a full translation before it can be applied.
    translation: Option<String>,
}

impl ReadyReplacement {
    fn new(input: &FocusedInputContext, sliced: &SlicedText, translation: &str) -> Self {
        Self {
            input: input.clone(),
            translation: (!sliced.truncated).then(|| translation.to_owned()),
        }
    }
}

#[derive(Debug, Default)]
struct MachineData {
    request_seq: u64,
    in_flight_cancel: Option<CancellationToken>,
    full_replace_cancel: Option<CancellationToken>,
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
    fn input_changed(&self, ctx: &FocusedInputContext) -> bool {
        ctx.text != self.last_observed_text || ctx.app_id != self.last_observed_app
            || self.pending_ctx.as_ref().is_some_and(|prev| prev.focus_id != ctx.focus_id)
    }

    fn can_accept(&self) -> bool {
        self.overlay_visible && !self.is_preview_mode && !self.is_selection_mode
            && !self.is_ime_composing_active(Instant::now())
            && self.last_payload.as_ref().is_some_and(|p| p.status == OverlayStatus::Ready)
            && self.current_replacement.as_ref().is_some_and(|rep| !self.input_changed(&rep.input))
    }

    // Invalidate before yielding. A provider may still return after cancellation.
    fn invalidate_request(&mut self) {
        self.request_seq += 1;
        self.current_replacement = None;
        if let Some(task) = self.debounce_task.take() {
            task.abort();
        }
        self.debounce_started_at = None;
        if let Some(token) = self.in_flight_cancel.take() {
            token.cancel();
        }
        if let Some(token) = self.full_replace_cancel.take() {
            token.cancel();
        }
    }

    fn apply_overlay(
        &mut self,
        seq: u64,
        payload: OverlayPayload,
        replacement: Option<ReadyReplacement>,
        failed_seq: &AtomicU64,
    ) -> bool {
        // Check and commit under the same lock, including failures from slow requests.
        if self.request_seq != seq {
            return false;
        }
        if payload.status != OverlayStatus::Translating {
            self.in_flight_cancel = None;
            self.full_replace_cancel = None;
        }
        if payload.status == OverlayStatus::Error {
            failed_seq.store(seq, Ordering::Release);
            self.last_translated_text = None;
        }
        if let Some(rep) = &replacement {
            self.last_translated_text = Some(rep.input.text.clone());
        }
        self.cancel_empty_dismiss();
        self.overlay_visible = true;
        self.last_displayed_translation = (payload.status == OverlayStatus::Ready)
            .then(|| payload.translated_text.clone());
        self.current_replacement = replacement;
        self.last_payload = Some(payload);
        true
    }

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

    fn should_active_watch_dispatch(&self, text: &str, app_id: &str) -> bool {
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
    // The watcher still detects edits. Repeated observations of the same
    // failed request are passive until a manual retry or config change.
    failed_seq: AtomicU64,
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
            failed_seq: AtomicU64::new(u64::MAX),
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
            InputSignal::EscapePressed => self.dismiss().await,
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
                if data.is_selection_mode || data.full_replace_cancel.is_some() {
                    self.dismiss_overlay(&mut data, false);
                } else if data.debounce_task.is_some() || data.in_flight_cancel.is_some() {
                    data.invalidate_request();
                    data.ime_suppressed = true;
                }
                data.ime_composing = true;
                data.ime_last_event_at = Some(Instant::now());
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
                // Enter can confirm an IME candidate or be part of the accept shortcut.
                if data.is_ime_composing_active(now) || data.full_replace_cancel.is_some() {
                    return;
                }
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
                immediate_seq: None,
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

        // Keep the old translation visible but retire its request and replacement.
        data.invalidate_request();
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
                        d.input_changed(&ctx) || (sm.failed_seq.load(Ordering::Acquire) != d.request_seq
                            && d.should_active_watch_dispatch(&ctx.text, &ctx.app_id))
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
        let force_immediate = opts.immediate_seq.is_some();

        // Check cooldown, baseline hint, unchanged text, filters, and IME composition state
        let (text_shrunk, resumed_input, revision) = {
            let now = Instant::now();
            let mut data = self.data.lock().await;
            // Esc, a new selection or another request can supersede a slow focus read.
            if opts.immediate_seq.is_some_and(|seq| seq != data.request_seq) { return; }
            if data.is_selection_mode && !force_immediate {
                if !opts.from_key_activity && !opts.from_delete {
                    return;
                }
                if ctx.is_editable && ctx.text != data.last_observed_text {
                    data.is_selection_mode = false;
                } else {
                    return;
                }
            }
            if ctx.is_password || !config.enabled {
                self.dismiss_overlay(&mut data, false);
                return;
            }
            // Notifications from selecting/pasting in the target must not
            // invalidate the pending write result (including a refusal).
            if data.should_skip_for_cooldown(&ctx.text, now) {
                return;
            }
            data.last_replaced_text = None;
            if ctx.capability == ReadCapability::Unsupported
                && ctx.app_id == data.last_observed_app && !force_immediate
                && (data.overlay_visible || data.in_flight_cancel.is_some() || data.full_replace_cancel.is_some())
            {
                // Passive UIA/AX reads have no value for editors captured through Copy.
                // A subsequent editing key invalidates the clipboard preview.
                if opts.from_key_activity || opts.from_delete {
                    self.dismiss_overlay(&mut data, false);
                }
                return;
            }
            let changed = data.input_changed(&ctx);
            if changed {
                data.invalidate_request();
                data.last_translated_text = None;
            } else if !force_immediate && self.failed_seq.load(Ordering::Acquire) == data.request_seq {
                return;
            }
            if !force_immediate && data.overlay_visible && !data.is_preview_mode
                && !data.is_selection_mode && ctx.is_editable
                && ctx.capability == ReadCapability::FullText && ctx.app_id == data.last_observed_app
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

            if !config.echo_mode && !force_immediate {
                if changed {
                    data.last_observed_app = ctx.app_id;
                    data.last_observed_text = ctx.text;
                    data.last_anchor_rect = ctx.input_rect;
                    if !data.is_preview_mode {
                        self.dismiss_overlay(&mut data, false);
                    }
                }
                return;
            }

            let shrunk = ctx.text.chars().count() < data.last_observed_text.chars().count();
            if !force_immediate && data.is_focus_baseline_hint(&ctx.text) {
                let should_fade = data.overlay_visible && !data.is_preview_mode;
                data.last_observed_app = ctx.app_id.clone();
                data.last_observed_text = ctx.text.clone();
                data.last_translated_text = None;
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
            if !force_immediate && data.is_text_unchanged_and_handled(&ctx.text, &ctx.app_id) {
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
                        let revision = data.request_seq;
                        drop(data);
                        self.start_debounce_task(revision, pending, false, false).await;
                    }
                }
                return;
            }
            (shrunk, resumed_input, data.request_seq)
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
                if data.request_seq != revision { return; }
                data.invalidate_request();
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
            if data.request_seq != revision { return; }
            data.cancel_empty_dismiss();

            if !force_immediate && data.is_ime_composing_active(now) {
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
                    data.invalidate_request();
                    return;
                }
            }

            let allow_inline_pinyin_bypass =
                is_deletion && !data.is_ime_composing_active(now) && !ctx.text.contains('\'');
            if !force_immediate
                && !allow_inline_pinyin_bypass
                && is_unambiguous_pinyin_composition(&ctx.text)
            {
                data.last_observed_app = ctx.app_id.clone();
                data.last_observed_text = ctx.text.clone();
                data.last_anchor_rect = ctx.input_rect;
                data.pending_ctx = Some(ctx.clone());
                data.ime_suppressed = true;
                data.invalidate_request();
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
                let seq = {
                    let mut data = self.data.lock().await;
                    if data.request_seq != revision || data.input_changed(&ctx) { return; }
                    data.invalidate_request();
                    data.is_preview_mode = false;
                    data.request_seq
                };
                let replacement = ReadyReplacement::new(&ctx, &sliced, &cached);
                self.present_overlay(
                    seq,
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
                    Some(replacement),
                )
                .await;
                return;
            }
        }

        self.start_debounce_task(revision, ctx, force_immediate, is_deletion)
            .await;
    }

    async fn start_debounce_task(
        self: &Arc<Self>,
        revision: u64,
        ctx: FocusedInputContext,
        force_immediate: bool,
        is_deletion: bool,
    ) {
        let config = self.config_store.get();
        let debounce_ms = compute_debounce_ms(&config, &ctx.text, force_immediate, is_deletion);

        let (seq, loading_payload) = {
            let mut data = self.data.lock().await;
            if data.request_seq != revision || data.input_changed(&ctx) { return; }
            data.invalidate_request();
            data.debounce_started_at = Some(Instant::now());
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
            self.present_overlay(seq, ctx.input_rect, payload, None).await;
        }

        let mut data = self.data.lock().await;
        if data.request_seq != seq { return; }
        let sm = Arc::clone(self);
        data.debounce_task = Some(tauri::async_runtime::spawn(async move {
            if debounce_ms > 0 {
                tokio::time::sleep(Duration::from_millis(debounce_ms)).await;
            }
            {
                let mut data = sm.data.lock().await;
                if data.request_seq != seq { return; }
                data.debounce_task = None;
                data.debounce_started_at = None;
            }
            sm.run_translation(seq, ctx, force_immediate).await;
        }));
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
            let replacement = ReadyReplacement::new(&ctx, &sliced, &cached);
            self.present_overlay(
                seq,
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
                Some(replacement),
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
                self.present_overlay(
                    seq,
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
            self.present_overlay(seq, ctx.input_rect, loading_payload.clone(), None).await;
        }

        let req = TranslateRequest {
            text: sliced.slice_to_translate.clone(),
            source_lang: pair.source_lang.clone(),
            target_lang: pair.target_lang.clone(),
        };
        loading_payload.translated_text.clear();
        let on_chunk = self.stream_overlay_callback(seq, ctx.input_rect, loading_payload, false);

        let result = translation_timeout(
            PREVIEW_TRANSLATE_TIMEOUT, "翻译请求", provider.translate_stream(req, on_chunk, cancel.clone()),
        ).await;
        if cancel.is_cancelled() || self.data.lock().await.request_seq != seq {
            return;
        }
        match result {
            Ok(translated) => {
                self.session_cache.put(cache_key.clone(), translated.clone());
                self.cache.put(cache_key, translated.clone());
                let replacement = ReadyReplacement::new(&ctx, &sliced, &translated);
                self.present_overlay(
                    seq,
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
                    Some(replacement),
                )
                .await;
            }
            Err(err) => {
                self.present_overlay(
                    seq,
                    ctx.input_rect,
                    OverlayPayload {
                        status: OverlayStatus::Error,
                        source_lang: pair.source_lang,
                        target_lang: pair.target_lang,
                        original_text: sliced.slice_to_translate,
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
            let _ = bridge.render_overlay(render_state);
        })
    }

    async fn present_overlay(
        self: &Arc<Self>,
        seq: u64,
        anchor: Option<ScreenRect>,
        payload: OverlayPayload,
        replacement: Option<ReadyReplacement>,
    ) {
        let cfg = self.config_store.get();
        let mut data = self.data.lock().await;
        if !data.apply_overlay(seq, payload.clone(), replacement, &self.failed_seq) {
            return;
        }
        if !data.is_preview_mode && !data.is_selection_mode && data.active_watch_task.is_none() {
            data.active_watch_task = Some(self.spawn_active_watch_task());
        }
        let render_state = build_render_state(
            &cfg,
            &data.live_style,
            &payload,
            OverlayPlacement::new(data.user_pinned_pos, anchor),
            data.is_selection_mode,
            resolve_menu_app_id(data.is_preview_mode, &data.last_observed_app),
        );
        // Serialize enqueue with dismiss_overlay so Esc cannot race a late frame.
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
        let (can_accept, seq) = {
            let mut data = self.data.lock().await;
            if data.full_replace_cancel.is_some() || data.is_selection_mode
                || data.is_ime_composing_active(Instant::now())
            {
                return Ok(());
            }
            if let Some(settle) = data.key_settle_task.take() {
                settle.abort();
            }
            (data.can_accept(), data.request_seq)
        };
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
                        self.schedule_from_context(ctx, ScheduleOpts::immediate(seq)).await;
                    }
                    return Ok(());
                }
                true
            }
            None => !cfg.echo_mode,
        };

        if should_fallback_clipboard {
            self.capture_for_request(seq).await;
        }
        Ok(())
    }

    pub async fn on_config_updated(&self, cfg: &AppConfig) {
        self.failed_seq.store(u64::MAX, Ordering::Release);
        if !cfg.enabled {
            self.dismiss().await;
        } else if !cfg.echo_mode {
            let mut data = self.data.lock().await;
            if let Some(handle) = data.debounce_task.take() {
                handle.abort();
            }
            data.debounce_started_at = None;
        }
    }

    pub async fn accept_current(self: &Arc<Self>) -> Result<(), String> {
        let (seq, replacement, mut payload) = {
            let mut data = self.data.lock().await;
            if !data.can_accept() {
                return Err("当前没有可替换的译文".into());
            }
            let rep = data.current_replacement.take().unwrap();
            (data.request_seq, rep, data.last_payload.clone().unwrap())
        };
        let input = replacement.input;
        if input.focus_id == 0 {
            let msg = "无法确认原输入框，未替换".to_string();
            payload.status = OverlayStatus::Error;
            payload.error_message = Some(msg.clone());
            self.present_overlay(seq, input.input_rect, payload, None).await;
            return Err(msg);
        }
        if let Some(text) = replacement.translation {
            return self.apply_replacement(seq, input, text).await;
        }

        // Never switch to whatever happens to be focused after the preview.
        let count = input.text.chars().count();
        if let Err(msg) = validate_full_replace_length(count) {
            payload.status = OverlayStatus::Error;
            payload.error_message = Some(msg.clone());
            self.present_overlay(seq, input.input_rect, payload, None).await;
            return Err(msg);
        }
        let cancel = CancellationToken::new();
        let seq = {
            let mut data = self.data.lock().await;
            if data.request_seq != seq || data.input_changed(&input) || data.is_ime_composing_active(Instant::now()) {
                return Err("输入内容或焦点已变化，未替换".into());
            }
            data.invalidate_request();
            data.full_replace_cancel = Some(cancel.clone());
            data.request_seq
        };
        payload.status = OverlayStatus::Translating;
        payload.translated_text = format!("正在翻译全文（{} 字），完成后自动替换…", count);
        self.present_overlay(seq, input.input_rect, payload.clone(), None).await;
        let sm = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            sm.run_full_text_replace(seq, input, payload, cancel).await;
        });
        Ok(())
    }

    async fn run_full_text_replace(
        self: &Arc<Self>,
        seq: u64,
        input: FocusedInputContext,
        mut payload: OverlayPayload,
        cancel: CancellationToken,
    ) {
        let cfg = self.config_store.get();
        if cancel.is_cancelled() { return; }
        let pair = resolve_lang_pair(
            &input.text, &cfg.source_lang, &cfg.target_lang,
            &cfg.secondary_lang, cfg.auto_bidirectional,
        );
        let key = CacheKey::new(&cfg, &pair.source_lang, &pair.target_lang, &input.text);
        let result = if let Some(cached) = self.cache.get(&key) {
            Ok(cached)
        } else {
            match self.router.build_provider(&cfg, &self.config_store, &self.secrets) {
                Ok(provider) => {
                    let req = TranslateRequest {
                        text: input.text.clone(),
                        source_lang: pair.source_lang,
                        target_lang: pair.target_lang,
                    };
                    translation_timeout(
                        FULL_REPLACE_TRANSLATE_TIMEOUT, "全文翻译",
                        provider.translate(req, cancel.clone()),
                    ).await
                }
                Err(err) => Err(err),
            }
        };
        if cancel.is_cancelled() || self.data.lock().await.request_seq != seq { return; }
        match result {
            Ok(translated) => {
                self.cache.put(key, translated.clone());
                let _ = self.apply_replacement(seq, input, translated).await;
            }
            Err(err) => {
                payload.status = OverlayStatus::Error;
                payload.error_message = Some(err.to_string());
                self.present_overlay(seq, input.input_rect, payload, None).await;
            }
        }
    }

    async fn apply_replacement(
        self: &Arc<Self>,
        seq: u64,
        input: FocusedInputContext,
        translated: String,
    ) -> Result<(), String> {
        let (write_seq, mut payload) = {
            let mut data = self.data.lock().await;
            if data.request_seq != seq || data.input_changed(&input)
                || data.is_ime_composing_active(Instant::now()) || !self.config_store.get().enabled
            {
                return Err("输入内容或焦点已变化，未替换".into());
            }
            let payload = data.last_payload.clone().ok_or("当前没有可替换的译文")?;
            self.dismiss_overlay(&mut data, false);
            data.replace_lock_until = Some(Instant::now() + REPLACE_LOCK_DURATION);
            data.last_replaced_text = Some(translated.clone());
            data.last_observed_text = translated.clone();
            (data.request_seq, payload)
        };

        let bridge = Arc::clone(&self.bridge);
        let target = input.clone();
        let result = tokio::task::spawn_blocking(move || {
            bridge.replace_text_checked(&translated, &target.text, &target.app_id, target.focus_id)
        }).await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| e.to_string()));
        if let Err(msg) = &result {
            let mut data = self.data.lock().await;
            if data.request_seq != write_seq { return result; }
            data.replace_lock_until = None;
            data.last_replaced_text = None;
            data.last_observed_text = input.text.clone();
            data.pending_ctx = Some(input.clone());
            drop(data);
            payload.status = OverlayStatus::Error;
            payload.error_message = Some(msg.clone());
            self.present_overlay(write_seq, input.input_rect, payload, None).await;
        }
        result
    }

    pub async fn dismiss(&self) {
        let mut data = self.data.lock().await;
        self.dismiss_overlay(&mut data, false);
    }

    fn dismiss_overlay(&self, data: &mut MachineData, fade: bool) {
        data.invalidate_request();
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
        let seq = self.data.lock().await.request_seq;
        self.capture_for_request(seq).await;
    }

    async fn capture_for_request(self: &Arc<Self>, seq: u64) {
        let cfg = self.config_store.get();
        if !cfg.enabled || self.data.lock().await.request_seq != seq {
            return;
        }
        let bridge = Arc::clone(&self.bridge);
        let capture = tokio::task::spawn_blocking(move || bridge.capture_via_clipboard()).await;
        if self.data.lock().await.request_seq != seq {
            return;
        }
        let ctx = match capture {
            Ok(Ok(Some(ctx))) => ctx,
            Ok(Ok(None)) => return,
            _ => {
                self.present_overlay(seq, None, OverlayPayload {
                    status: OverlayStatus::Error,
                    source_lang: cfg.source_lang.clone(),
                    target_lang: cfg.target_lang.clone(),
                    original_text: String::new(),
                    translated_text: String::new(),
                    provider_name: cfg.active_provider.display_name().to_string(),
                    error_message: Some("无法读取当前输入框，请选中文字后使用划词翻译".into()),
                }, None).await;
                return;
            }
        };
        if is_app_allowed_with_trial(
            &ctx.app_id,
            &cfg,
            self.trial_input_active.load(Ordering::Acquire),
        ) {
            self.schedule_from_context(ctx, ScheduleOpts::immediate(seq)).await;
        }
    }

    pub async fn trigger_selection_translate(self: &Arc<Self>) {
        let cfg = self.config_store.get();
        if !cfg.enabled || cfg.selection_trigger_mode == SelectionTriggerMode::Off {
            return;
        }
        let capture_seq = {
            let mut data = self.data.lock().await;
            if data.selection_capturing { return; }
            data.selection_capturing = true;
            data.request_seq
        };

        let bridge = Arc::clone(&self.bridge);
        let captured = tokio::task::spawn_blocking(move || bridge.capture_selected_text())
            .await
            .ok()
            .and_then(|res| res.ok().flatten());

        {
            let mut data = self.data.lock().await;
            data.selection_capturing = false;
            if data.request_seq != capture_seq { return; }
        }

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
        if !cfg.enabled || trimmed.is_empty() {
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
            data.invalidate_request();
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

            let seq = data.request_seq;
            let cancel = CancellationToken::new();
            data.in_flight_cancel = Some(cancel.clone());
            data.is_preview_mode = false;
            data.is_selection_mode = true;
            data.selection_started_at = Some(Instant::now());
            data.ime_composing = false;
            data.ime_last_event_at = None;
            data.ime_suppressed = false;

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
            self.present_overlay(
                seq,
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
            self.present_overlay(
                seq,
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
            self.present_overlay(
                seq,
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

        self.present_overlay(seq, input_rect, loading_payload, None).await;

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
                self.present_overlay(
                    seq,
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

        let result = translation_timeout(
            FULL_REPLACE_TRANSLATE_TIMEOUT, "划词翻译",
            provider.translate_stream(req, on_chunk, cancel.clone()),
        ).await;
        if cancel.is_cancelled() || self.data.lock().await.request_seq != seq { return; }

        match result {
            Ok(translated) => {
                let cache_key = CacheKey::new(&cfg, &source_lang, &target_lang, &raw_text);
                self.session_cache
                    .put(cache_key.clone(), translated.clone());
                self.cache.put(cache_key, translated.clone());
                self.present_overlay(
                    seq,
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
                self.present_overlay(
                    seq,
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
        let (is_preview, is_selection, text, app_id, rect, ctx, seq) = {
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
                data.pending_ctx.as_ref().filter(|ctx| !data.input_changed(ctx)).cloned(),
                data.request_seq,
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
        if let Some(ctx) = ctx {
            self.schedule_from_context(ctx, ScheduleOpts::immediate(seq)).await;
        }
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
        self.failed_seq.store(u64::MAX, Ordering::Release);
        self.cache.clear();
        self.session_cache.clear();
    }

    pub async fn reset_translation(&self) {
        let mut data = self.data.lock().await;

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

        let seq = {
            let mut data = self.data.lock().await;
            data.invalidate_request();
            data.is_preview_mode = true;
            data.last_anchor_rect = anchor;
            data.request_seq
        };

        self.present_overlay(
            seq,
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

// Dropping a timed-out future stops its work. Reserve the cancellation token
// for caller-initiated cancellation so the timeout reaches the error UI.
async fn translation_timeout<T>(
    limit: Duration,
    operation: &str,
    request: impl std::future::Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    tokio::time::timeout(limit, request).await
        .map_err(|_| anyhow::anyhow!("{}超时（{}s）", operation, limit.as_secs()))?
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

    fn input(text: &str) -> FocusedInputContext {
        FocusedInputContext {
            app_id: "editor".into(),
            focus_id: 42,
            text: text.into(),
            is_password: false,
            is_editable: true,
            placeholder_hint: None,
            input_rect: None,
            capability: ReadCapability::FullText,
        }
    }

    #[test]
    fn replacement_keeps_exact_source_and_original_target() {
        let ctx = input(" 你好世界  ");
        for len in [3, 20] {
            let sliced = slice_for_translation(&ctx.text, len, true);
            let rep = ReadyReplacement::new(&ctx, &sliced, "Hello");
            assert_eq!(rep.translation.as_deref(), (len == 20).then_some("Hello"));
            assert_eq!(rep.input.text, ctx.text);
            assert_eq!(rep.input.app_id, ctx.app_id);
            assert_eq!(rep.input.focus_id, 42);
        }
    }

    #[test]
    fn only_ready_current_input_can_replace() {
        let ctx = input("你好");
        let mut data = MachineData {
            overlay_visible: true,
            last_observed_app: ctx.app_id.clone(),
            last_observed_text: ctx.text.clone(),
            pending_ctx: Some(ctx.clone()),
            current_replacement: Some(ReadyReplacement::new(&ctx, &slice_for_translation(&ctx.text, 10, true), "Hi")),
            last_payload: Some(OverlayPayload {
                status: OverlayStatus::Ready, source_lang: "zh".into(), target_lang: "en".into(),
                original_text: ctx.text, translated_text: "Hi".into(), provider_name: "test".into(),
                error_message: None,
            }),
            ..Default::default()
        };
        assert!(data.can_accept());
        data.ime_composing = true;
        data.ime_last_event_at = Some(Instant::now());
        assert!(!data.can_accept());
        data.ime_last_event_at = Some(Instant::now() - IME_COMPOSING_MAX_AGE);
        assert!(data.can_accept());
        data.last_payload.as_mut().unwrap().status = OverlayStatus::Translating;
        assert!(!data.can_accept());
        data.last_payload.as_mut().unwrap().status = OverlayStatus::Ready;
        data.is_selection_mode = true;
        assert!(!data.can_accept());
        data.is_selection_mode = false;
        data.pending_ctx.as_mut().unwrap().focus_id += 1;
        assert!(!data.can_accept());
        data.pending_ctx.as_mut().unwrap().focus_id -= 1;
        data.last_observed_app = "another".into();
        assert!(!data.can_accept());
        data.last_observed_app = "editor".into();
        data.last_observed_text.push('！');
        assert!(!data.can_accept());
        data.invalidate_request();
        assert!(data.current_replacement.is_none());
    }

    #[test]
    fn errors_release_the_current_request_without_waking_stale_ones() {
        let failed = AtomicU64::new(u64::MAX);
        let mut data = MachineData {
            request_seq: 9,
            full_replace_cancel: Some(CancellationToken::new()),
            ..Default::default()
        };
        let payload = OverlayPayload {
            status: OverlayStatus::Error,
            source_lang: "en".into(),
            target_lang: "zh".into(),
            original_text: "old".into(),
            translated_text: String::new(),
            provider_name: "test".into(),
            error_message: Some("timeout".into()),
        };
        assert!(!data.apply_overlay(8, payload.clone(), None, &failed));
        assert!(data.full_replace_cancel.is_some());
        assert!(!data.overlay_visible);
        assert!(data.apply_overlay(9, payload.clone(), None, &failed));
        assert!(data.full_replace_cancel.is_none());
        assert_eq!(failed.load(Ordering::Acquire), data.request_seq);
        data.invalidate_request();
        assert_ne!(failed.load(Ordering::Acquire), data.request_seq);
        data.in_flight_cancel = Some(CancellationToken::new());
        data.is_selection_mode = true;
        assert!(!data.apply_overlay(9, payload.clone(), None, &failed));
        assert!(data.in_flight_cancel.is_some());
        assert!(data.apply_overlay(10, payload, None, &failed));
        assert!(data.in_flight_cancel.is_none());
        assert!(data.is_selection_mode && !data.can_accept());
    }

    #[tokio::test]
    async fn timeout_is_distinct_from_user_cancellation() {
        let result = translation_timeout(
            Duration::ZERO, "划词翻译", std::future::pending::<anyhow::Result<()>>(),
        ).await;
        assert!(result.unwrap_err().to_string().contains("划词翻译超时"));
        assert!(translation_timeout(Duration::from_secs(1), "翻译", async { Ok(()) }).await.is_ok());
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
        data.last_observed_app = "antigravity.exe".to_string();
        data.last_observed_text = "original long text".to_string();

        // Same text: watcher stays quiet and cancellation does not fire
        assert!(!data.should_active_watch_dispatch("original long text", "antigravity.exe"));
        assert!(!data.input_changed(&FocusedInputContext { app_id: "antigravity.exe".into(), ..input("original long text") }));
        assert!(!token.is_cancelled());

        // Edited text: watcher immediately dispatches and cancellation fires
        assert!(data.should_active_watch_dispatch("original long text edited", "antigravity.exe"));
        data.invalidate_request();
        assert!(token.is_cancelled());
        assert!(data.full_replace_cancel.is_none());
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
