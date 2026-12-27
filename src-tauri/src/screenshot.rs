use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use futures_util::{stream, StreamExt};
use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::config::{AppConfig, ImageTranslateProviderId, OpenAiProfileId, ScreenshotTranslateMode, SecretKind};
use crate::core::lang_detect::{detect_image_language, detect_language, langs_equivalent, resolve_lang_pair};
use crate::translator::image::bailian::{resolve_bailian_image_api_key, BailianImageProvider};
use crate::translator::image::{ImageTranslateRequest, ImageTranslationProvider};
use crate::translator::{
    check_translation, needs_translation, TranslateRequest, TranslatorProvider,
};
use crate::{configured_provider, AppState};

const WINDOW: &str = "screenshot";
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[cfg(windows)]
#[path = "screenshot/windows.rs"]
mod windows;

#[cfg(target_os = "macos")]
#[path = "screenshot/macos.rs"]
mod macos;

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BeginPayload {
    mode: ScreenshotTranslateMode,
}

struct CaptureSession {
    cancel: CancellationToken,
    cloud_provider: Option<ImageTranslateProviderId>,
}

#[derive(Default)]
pub struct ScreenshotState {
    lifecycle: tokio::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    ready: watch::Sender<bool>,
    session: Mutex<Option<CaptureSession>>,
    session_seq: AtomicU64,
    #[cfg(windows)]
    screen: Mutex<Option<image::RgbaImage>>,
    #[cfg(target_os = "macos")]
    origin: Mutex<(i32, i32)>,
}

impl ScreenshotState {
    fn session(&self) -> Result<CancellationToken, String> {
        self.session
            .lock()
            .expect("screenshot lock")
            .as_ref()
            .map(|session| session.cancel.clone())
            .ok_or_else(|| "截图已取消".into())
    }

    fn cloud_session(&self, provider: ImageTranslateProviderId) -> Result<(CancellationToken, u64), String> {
        let guard = self.session.lock().expect("screenshot lock");
        let session = guard.as_ref().ok_or("截图已取消")?;
        if session.cloud_provider != Some(provider) {
            return Err("截图翻译模式或服务商已改变，请重新框选".into());
        }
        Ok((session.cancel.clone(), self.current_seq()))
    }

    fn current_seq(&self) -> u64 {
        self.session_seq.load(Ordering::SeqCst)
    }

    fn reset(&self) {
        self.session_seq.fetch_add(1, Ordering::SeqCst);
        if let Some(session) = self.session.lock().expect("screenshot lock").take() {
            session.cancel.cancel();
        }
        #[cfg(windows)]
        self.screen.lock().expect("screenshot lock").take();
    }

    pub fn destroyed(&self) {
        self.reset();
        self.ready.send_replace(false);
    }
}

async fn screenshot_window(app: &AppHandle) -> Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window(WINDOW) {
        return Ok(window);
    }
    let (send, receive) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = send.send(build_window(&handle));
    })?;
    receive.await?
}

fn build_window(app: &AppHandle) -> Result<WebviewWindow> {
    let window = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App("screenshot.html".into()))
        .title("EchoType · 截图翻译")
        .inner_size(320.0, 180.0)
        .decorations(false)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .transparent(true)
        .focused(false)
        .visible(false);
    #[cfg(windows)]
    let window = window.no_redirection_bitmap(true);
    let window = window.build()?;
    #[cfg(windows)]
    windows::disable_window_animation(&window)?;
    Ok(window)
}

async fn set_selection_visible(window: &WebviewWindow, visible: bool) -> Result<()> {
    #[cfg(target_os = "macos")]
    return macos::set_visible(window, visible).await;
    #[cfg(not(target_os = "macos"))]
    {
        if visible {
            window.show()?;
            window.set_focus()?;
        } else {
            window.hide()?;
        }
        Ok(())
    }
}

// Closing the hidden WebView also releases its WASM heap, worker and rendering surfaces.
fn release_after_idle(app: AppHandle) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(IDLE_TIMEOUT).await;
        let state = app.state::<AppState>();
        let shot = &state.screenshot;
        let mut lifecycle = shot.lifecycle.lock().await;
        if lifecycle.take().is_none() || shot.session().is_ok() {
            return;
        }
        if let Some(window) = app.get_webview_window(WINDOW) {
            let mut ready = shot.ready.subscribe();
            if let Err(error) = window.destroy() {
                log::warn!("Failed to release screenshot window: {error}");
                return;
            }
            // Keep a simultaneous shortcut from targeting a window that is still closing.
            let _ = tokio::time::timeout(Duration::from_secs(5), ready.wait_for(|v| !*v)).await;
        }
    })
}

pub fn launch(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Err(error) = open(&app).await {
            log::warn!("Screenshot failed: {error}");
        }
    });
}

#[tauri::command]
pub fn screen_capture_permission(request: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::screen_capture_access(request)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = request;
        true
    }
}

#[tauri::command]
pub async fn start_screenshot(app: AppHandle) -> Result<(), String> {
    open(&app).await.map_err(|error| error.to_string())
}

async fn open(app: &AppHandle) -> Result<()> {
    ensure!(
        cfg!(any(windows, target_os = "macos")),
        "截图翻译支持 Windows 和 macOS"
    );
    let state = app.state::<AppState>();
    let shot = &state.screenshot;
    let mut lifecycle = shot.lifecycle.lock().await;
    if shot.session().is_ok() {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if !macos::screen_capture_access(false) {
        // A capture gesture isn't consent to request access. Never resume a stale
        // selection after the user returns from System Settings.
        macos::explain_screen_capture_permission();
        return Ok(());
    }
    if let Some(timer) = lifecycle.take() {
        timer.abort();
    }
    let result = begin_selection(app, &state).await;
    if result.is_err() {
        shot.reset();
        *lifecycle = Some(release_after_idle(app.clone()));
    }
    result
}

fn build_bailian_provider(
    state: &AppState,
    cfg: &AppConfig,
    draft_key: Option<&str>,
) -> Result<BailianImageProvider, String> {
    let (api_key, _) = resolve_bailian_image_api_key(draft_key, &state.secrets)
        .ok_or_else(|| "请先配置阿里云百炼 API Key".to_string())?;
    let bailian_text_url = &cfg.openai_compat.profile(OpenAiProfileId::Bailian).base_url;
    BailianImageProvider::new(
        state.router.http_client(),
        api_key,
        &cfg.screenshot_translate.bailian,
        bailian_text_url,
    )
    .map_err(|error| error.to_string())
}

pub(crate) fn image_provider(
    state: &AppState,
    cfg: &AppConfig,
    draft_key: Option<&str>,
    draft_id: Option<&str>,
) -> Result<Box<dyn ImageTranslationProvider>, String> {
    let settings = &cfg.screenshot_translate;
    match settings.provider {
        ImageTranslateProviderId::Bailian => {
            let provider = build_bailian_provider(state, cfg, draft_key)?;
            Ok(Box::new(provider))
        }
        ImageTranslateProviderId::Youdao => {
            let credential = |draft: Option<&str>, kind| {
                draft.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
                    .or_else(|| state.secrets.get(kind))
                    .ok_or_else(|| "请先配置有道智云应用 ID 和应用密钥".to_string())
            };
            Ok(Box::new(crate::translator::image::youdao::YoudaoImageProvider {
                http: state.router.http_client(),
                app_id: credential(draft_id, SecretKind::YoudaoAppId)?,
                secret: credential(draft_key, SecretKind::ImageTranslateApiKey(settings.provider))?,
                translate_option: settings.youdao.translate_option,
            }))
        }
    }
}

async fn begin_selection(app: &AppHandle, state: &AppState) -> Result<()> {
    let shot = &state.screenshot;
    state.state_machine.dismiss().await;
    let cfg = state.config_store.get();
    let mode = cfg.screenshot_translate.mode;
    if mode == ScreenshotTranslateMode::Cloud
        && cfg.screenshot_translate.provider == ImageTranslateProviderId::Bailian
    {
        // Report configuration errors in the selection UI, not during optional warmup.
        if let Ok(provider) = build_bailian_provider(state, &cfg, None) {
            tauri::async_runtime::spawn(async move {
                let _ = provider.warmup_policy().await;
            });
        }
    }
    #[cfg(windows)]
    let (position, size, capture) = {
        let cursor = app.cursor_position()?;
        let monitor = app
            .monitor_from_point(cursor.x, cursor.y)?
            .context("找不到鼠标所在的屏幕")?;
        let position = *monitor.position();
        let size = *monitor.size();
        let capture = tokio::task::spawn_blocking(move || {
            windows::capture(position.x, position.y, size.width, size.height)
        });
        (position, size, capture)
    };
    let window = screenshot_window(app).await?;
    #[cfg(windows)]
    {
        window.set_position(position)?;
        window.set_size(size)?;
        let image = capture.await??;
        *shot.screen.lock().expect("screenshot lock") = Some(image);
    }
    #[cfg(target_os = "macos")]
    {
        let origin = macos::position_window(&window).await?;
        *shot.origin.lock().expect("screenshot lock") = origin;
    }

    let mut ready = shot.ready.subscribe();
    tokio::time::timeout(Duration::from_secs(5), ready.wait_for(|v| *v))
        .await
        .context("截图选区加载超时")??;
    shot.session_seq.fetch_add(1, Ordering::SeqCst);
    *shot.session.lock().expect("screenshot lock") = Some(CaptureSession {
        cancel: CancellationToken::new(),
        cloud_provider: (mode == ScreenshotTranslateMode::Cloud).then_some(cfg.screenshot_translate.provider),
    });
    window.emit_to(WINDOW, "screenshot:begin", BeginPayload { mode })?;
    if let Err(error) = set_selection_visible(&window, true).await {
        let _ = set_selection_visible(&window, false).await;
        return Err(error);
    }
    Ok(())
}

fn check_window(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == WINDOW {
        Ok(())
    } else {
        Err("截图窗口不可用".into())
    }
}

#[tauri::command]
pub fn screenshot_ready(window: WebviewWindow, state: State<'_, AppState>) -> Result<(), String> {
    check_window(&window)?;
    state.screenshot.ready.send_replace(true);
    Ok(())
}

#[tauri::command]
pub async fn dismiss_screenshot(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), String> {
    check_window(&window)?;
    let mut lifecycle = state.screenshot.lifecycle.lock().await;
    if state.screenshot.session().is_err() {
        return Ok(());
    }
    state.screenshot.reset();
    *lifecycle = Some(release_after_idle(window.app_handle().clone()));
    set_selection_visible(&window, false).await.map_err(|error| error.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    viewport_width: f64,
    viewport_height: f64,
}

impl Selection {
    fn pixels(&self, width: u32, height: u32) -> (u32, u32, u32, u32) {
        let scale_x = f64::from(width) / self.viewport_width;
        let scale_y = f64::from(height) / self.viewport_height;
        let left = (self.x * scale_x).floor() as u32;
        let top = (self.y * scale_y).floor() as u32;
        let right = (((self.x + self.width) * scale_x).ceil() as u32).min(width);
        let bottom = (((self.y + self.height) * scale_y).ceil() as u32).min(height);
        (
            left,
            top,
            right.saturating_sub(left),
            bottom.saturating_sub(top),
        )
    }
}

#[tauri::command]
pub async fn crop_screenshot(
    window: WebviewWindow,
    state: State<'_, AppState>,
    selection: Selection,
) -> Result<tauri::ipc::Response, String> {
    check_window(&window)?;
    let cancel = state.screenshot.session()?;
    if selection.viewport_width <= 0.0 || selection.viewport_height <= 0.0 {
        return Err("截图区域尺寸无效".into());
    }

    #[cfg(windows)]
    let png = {
        use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
        let image = state
            .screenshot
            .screen
            .lock()
            .expect("screenshot lock")
            .take()
            .ok_or_else(|| "截图已取消".to_string())?;
        tokio::task::spawn_blocking(move || -> Result<_> {
            let (x, y, w, h) = selection.pixels(image.width(), image.height());
            ensure!(w > 0 && h > 0, "截图区域尺寸无效");
            let mut pixels = image::imageops::crop_imm(&image, x, y, w, h)
                .to_image()
                .into_raw();
            drop(image);
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.swap(0, 2);
                pixel[3] = 255;
            }
            let mut png = Vec::new();
            PngEncoder::new(&mut png).write_image(&pixels, w, h, ExtendedColorType::Rgba8)?;
            Ok(png)
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?
    };

    #[cfg(target_os = "macos")]
    let png = {
        let origin = *state.screenshot.origin.lock().expect("screenshot lock");
        let (x, y, w, h) = selection.pixels(
            selection.viewport_width.round() as u32,
            selection.viewport_height.round() as u32,
        );
        macos::set_visible(&window, false).await.map_err(|error| error.to_string())?;
        let screenshot = macos::capture(origin.0 + x as i32, origin.1 + y as i32, w, h).await;
        let _lifecycle = state.screenshot.lifecycle.lock().await;
        if cancel.is_cancelled() {
            return Err("截图已取消".into());
        }
        macos::set_visible(&window, true).await.map_err(|error| error.to_string())?;
        screenshot.map_err(|error| error.to_string())?
    };

    #[cfg(not(any(windows, target_os = "macos")))]
    let png: Vec<u8> = return Err("截图翻译支持 Windows 和 macOS".into());

    if cancel.is_cancelled() {
        return Err("截图已取消".into());
    }
    Ok(tauri::ipc::Response::new(png))
}

#[tauri::command]
pub async fn translate_screenshot(
    window: WebviewWindow,
    state: State<'_, AppState>,
    blocks: Vec<String>,
    progress: tauri::ipc::Channel<(usize, String)>,
) -> Result<Vec<Option<String>>, String> {
    check_window(&window)?;
    if blocks.is_empty()
        || blocks.len() > 60
        || blocks.iter().any(|text| text.chars().count() > 1500)
        || blocks
            .iter()
            .map(|text| text.chars().count())
            .sum::<usize>()
            > 6000
    {
        return Err("截图文字过多，请缩小截图范围".into());
    }
    let cfg = state.config_store.get();
    let provider = configured_provider(&state, &cfg)?;
    let requests = screenshot_requests(blocks, &cfg);
    let cancel = state.screenshot.session()?;
    translate_blocks(provider.as_ref(), requests, cancel, |index, text| {
        let _ = progress.send((index, text.to_owned()));
    })
    .await
}

// A path like "Edit > Copy" is too short for reliable language detection.
// Only use menu headings when their rows dominate the selected text.
fn menu_language(rows: &[String]) -> Option<&'static str> {
    let mut total = 0;
    let mut scores = [0; 4];
    for row in rows {
        let letters = row.chars().filter(|c| c.is_alphabetic()).count();
        total += letters;
        let Some((heading, _)) = row.split_once(['>', '›', '»', '→', '＞']) else {
            continue;
        };
        let language = match heading.trim().to_lowercase().as_str() {
            "file" | "edit" | "view" | "tools" | "window" | "help" | "settings" | "run" => 0,
            "fichier" | "édition" | "affichage" | "outils" | "fenêtre" | "aide" | "paramètres" => 1,
            "datei" | "bearbeiten" | "ansicht" | "extras" | "fenster" | "hilfe" | "einstellungen" => 2,
            "archivo" | "editar" | "ver" | "herramientas" | "ventana" | "ayuda" | "ajustes" => 3,
            _ => continue,
        };
        scores[language] += letters;
    }
    ["en", "fr", "de", "es"]
        .into_iter()
        .zip(scores)
        .find_map(|(lang, score)| (score * 2 > total).then_some(lang))
}

fn screenshot_requests(blocks: Vec<String>, cfg: &AppConfig) -> Vec<TranslateRequest> {
    let mut source = cfg.source_lang.as_str();
    if source == "auto" {
        source = menu_language(&blocks).unwrap_or(source);
    }
    let pair = resolve_lang_pair(
        &blocks.join(" "),
        source,
        &cfg.target_lang,
        &cfg.secondary_lang,
        cfg.auto_bidirectional,
    );
    blocks
        .into_iter()
        .map(|text| {
            let mut source_lang = if cfg.source_lang == "auto" {
                menu_language(std::slice::from_ref(&text))
                    .map(str::to_owned)
                    .or_else(|| detect_language(&text))
                    .unwrap_or_else(|| pair.source_lang.clone())
            } else {
                pair.source_lang.clone()
            };
            // A short mixed label may look English in isolation. If the page
            // is Chinese, don't skip its Han text as already translated.
            if cfg.source_lang == "auto"
                && pair.source_lang == "zh"
                && source_lang == "en"
                && langs_equivalent(&source_lang, &pair.target_lang)
                && text.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c))
            {
                source_lang = pair.source_lang.clone();
            }
            TranslateRequest {
                text,
                source_lang,
                target_lang: pair.target_lang.clone(),
            }
        })
        .collect()
}

fn cloud_needs_probe(cfg: &AppConfig) -> bool {
    let configured = cfg.screenshot_translate.target_lang.trim();
    (configured.is_empty() || configured.eq_ignore_ascii_case("auto"))
        && cfg.auto_bidirectional
        && !cfg.secondary_lang.trim().is_empty()
        && !langs_equivalent(&cfg.target_lang, &cfg.secondary_lang)
}

fn resolve_cloud_lang_pair(cfg: &AppConfig, probed_text: Option<&str>) -> (String, String) {
    let configured = cfg.screenshot_translate.target_lang.trim();
    if !configured.is_empty() && !configured.eq_ignore_ascii_case("auto") {
        return ("auto".to_string(), configured.to_string());
    }
    // Only reverse a match. Let the cloud identify the actual source, including
    // scripts the local OCR engine cannot read.
    let reverse = cloud_needs_probe(cfg)
        && probed_text.and_then(detect_image_language)
            .is_some_and(|lang| langs_equivalent(&lang, &cfg.target_lang));
    let target = if reverse {
        &cfg.secondary_lang
    } else {
        &cfg.target_lang
    };
    ("auto".into(), target.clone())
}

#[cfg(windows)]
fn crop_windows_rgba_and_probe(
    image: image::RgbaImage,
    selection: &Selection,
    needs_probe: bool,
) -> Result<(image::RgbaImage, Option<String>)> {
    let (x, y, w, h) = selection.pixels(image.width(), image.height());
    ensure!(w > 0 && h > 0, "截图区域尺寸无效");
    let mut cropped = image::imageops::crop_imm(&image, x, y, w, h).to_image();
    drop(image);
    let probed = if needs_probe {
        windows::probe_text_bgra(cropped.as_raw(), w, h)
    } else {
        None
    };
    for pixel in cropped.as_mut().chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    Ok((cropped, probed))
}

#[tauri::command]
pub async fn translate_screenshot_cloud(
    window: WebviewWindow,
    state: State<'_, AppState>,
    selection: Selection,
) -> Result<tauri::ipc::Response, String> {
    check_window(&window)?;
    if selection.viewport_width <= 0.0 || selection.viewport_height <= 0.0 {
        return Err("截图区域尺寸无效".into());
    }
    let cfg = state.config_store.get();
    if cfg.screenshot_translate.mode != ScreenshotTranslateMode::Cloud {
        return Err("云端截图翻译已关闭".into());
    }
    let (cancel, seq) = state.screenshot.cloud_session(cfg.screenshot_translate.provider)?;
    let needs_probe = cloud_needs_probe(&cfg);

    #[cfg(windows)]
    let (crop, probed) = {
        let image = state
            .screenshot
            .screen
            .lock()
            .expect("screenshot lock")
            .take()
            .ok_or_else(|| "截图已取消".to_string())?;
        let res = tokio::task::spawn_blocking(move || {
            crop_windows_rgba_and_probe(image, &selection, needs_probe)
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
        let _ = window.emit_to(WINDOW, "screenshot:captured", ());
        res
    };

    #[cfg(target_os = "macos")]
    let (crop, probed) = {
        let origin = *state.screenshot.origin.lock().expect("screenshot lock");
        let (x, y, w, h) = selection.pixels(
            selection.viewport_width.round() as u32,
            selection.viewport_height.round() as u32,
        );
        macos::set_visible(&window, false).await.map_err(|error| error.to_string())?;
        let screenshot = macos::capture(origin.0 + x as i32, origin.1 + y as i32, w, h).await;
        let _lifecycle = state.screenshot.lifecycle.lock().await;
        if cancel.is_cancelled() || state.screenshot.current_seq() != seq {
            return Err("截图已取消".into());
        }
        macos::set_visible(&window, true).await.map_err(|error| error.to_string())?;
        let _ = window.emit_to(WINDOW, "screenshot:captured", ());
        let png_bytes = screenshot.map_err(|error| error.to_string())?;
        tokio::task::spawn_blocking(move || -> Result<(image::RgbaImage, Option<String>)> {
            let probed = if needs_probe {
                macos::probe_text_png(&png_bytes)
            } else {
                None
            };
            let rgba = image::load_from_memory(&png_bytes)
                .context("读取截图图片失败")?
                .to_rgba8();
            Ok((rgba, probed))
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?
    };

    #[cfg(not(any(windows, target_os = "macos")))]
    let (crop, probed): (image::RgbaImage, Option<String>) =
        return Err("截图翻译支持 Windows 和 macOS".into());

    if cancel.is_cancelled() || state.screenshot.current_seq() != seq {
        return Err("截图已取消".into());
    }

    let provider = image_provider(&state, &cfg, None, None)?;

    let (source_lang, target_lang) = resolve_cloud_lang_pair(&cfg, probed.as_deref());
    let req = ImageTranslateRequest {
        image: crop,
        source_lang,
        target_lang,
    };
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err("截图翻译已取消".into()),
        res = tokio::time::timeout(Duration::from_secs(45), provider.translate_image(req, cancel.clone())) => {
            res.map_err(|_| "云端图片翻译超时，请重试".to_string())?
               .map_err(|error| error.to_string())?
        }
    };

    if cancel.is_cancelled() || state.screenshot.current_seq() != seq {
        return Err("截图翻译已取消".into());
    }
    Ok(tauri::ipc::Response::new(result.bytes))
}

async fn translate_blocks(
    provider: &dyn TranslatorProvider,
    requests: Vec<TranslateRequest>,
    cancel: CancellationToken,
    mut progress: impl FnMut(usize, &str),
) -> Result<Vec<Option<String>>, String> {
    let mut results = vec![None; requests.len()];
    // Deduplicate only within this screenshot. Keep every location for painting.
    let mut locations = std::collections::HashMap::new();
    let mut batches: Vec<Vec<usize>> = Vec::new();
    for (index, req) in requests.iter().enumerate() {
        if req.source_lang == req.target_lang || !needs_translation(&req.text) {
            results[index] = Some(req.text.clone());
            continue;
        }
        let positions = locations.entry(req).or_insert_with(Vec::new);
        positions.push(index);
        if positions.len() > 1 {
            continue;
        }
        if let Some(batch) = batches.last_mut().filter(|batch| {
            let first = &requests[batch[0]];
            batch.len() < provider.batch_size()
                && first.source_lang == req.source_lang
                && first.target_lang == req.target_lang
        }) {
            batch.push(index);
        } else {
            batches.push(vec![index]);
        }
    }

    let mut pending = stream::iter(batches)
        .map(|indices| {
            let batch = indices.iter().map(|&i| requests[i].clone()).collect();
            let future = provider.translate_batch(batch, cancel.clone());
            async move { (indices, future.await) }
        })
        .buffer_unordered(provider.screenshot_concurrency());
    let deadline = tokio::time::sleep(Duration::from_secs(55));
    tokio::pin!(deadline);
    let mut error = None;
    loop {
        let next = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err("截图翻译已取消".into()),
            _ = &mut deadline => {
                error = Some("截图翻译超时，请重试".into());
                break;
            }
            next = pending.next() => next,
        };
        let Some((indices, batch)) = next else { break };
        let texts = match batch {
            Ok(texts) => texts,
            Err(err) => {
                error.get_or_insert_with(|| err.to_string());
                continue;
            }
        };
        for (i, text) in indices.into_iter().zip(texts) {
            let original = &requests[i];
            match check_translation(&original.text, text) {
                Ok(checked) => {
                    for &index in &locations[original] {
                        progress(index, &checked);
                        results[index] = Some(checked.clone());
                    }
                }
                Err(err) => {
                    error.get_or_insert_with(|| err.to_string());
                }
            }
        }
    }
    if results.iter().all(Option::is_none) {
        return Err(error.unwrap_or_else(|| "翻译服务未返回译文".into()));
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{config::ProviderId, translator::ProviderKind};

    #[test]
    fn mixed_labels_follow_the_chinese_page_but_english_names_stay_english() {
        let mut cfg = AppConfig {
            source_lang: "auto".into(),
            target_lang: "en".into(),
            secondary_lang: "zh".into(),
            auto_bidirectional: true,
            ..AppConfig::default()
        };
        let labels = || vec!["review一下".into(), "试试效果并检查设置。".into(), "Windows".into()];
        let requests = screenshot_requests(labels(), &cfg);
        assert_eq!(requests[0].source_lang, "zh");
        assert_eq!(requests[0].text, "review一下");
        assert_eq!(requests[1].source_lang, "zh");
        assert_eq!(requests[2].source_lang, "en");
        assert!(requests.iter().all(|r| r.target_lang == "en"));
        cfg.source_lang = "fr".into();
        assert!(screenshot_requests(labels(), &cfg).iter().all(|r| r.source_lang == "fr"));
    }

    #[derive(Default)]
    struct MockProvider {
        calls: Mutex<Vec<String>>,
        release: tokio::sync::Notify,
        concurrency: Option<usize>,
    }

    #[async_trait::async_trait]
    impl TranslatorProvider for MockProvider {
        fn id(&self) -> ProviderId {
            ProviderId::OpenAiCompat
        }
        fn display_name(&self) -> &'static str {
            "Mock"
        }
        fn kind(&self) -> ProviderKind {
            ProviderKind::LlmOpenAiCompat
        }
        fn recommended_debounce_ms(&self) -> u64 {
            0
        }
        fn screenshot_concurrency(&self) -> usize {
            self.concurrency.unwrap_or(4)
        }

        async fn translate(&self, req: TranslateRequest, _: CancellationToken) -> Result<String> {
            self.calls.lock().unwrap().push(req.text.clone());
            match req.text.as_str() {
                "slow" => self.release.notified().await,
                text if text.starts_with("paragraph ") => self.release.notified().await,
                "fifth" => self.release.notify_one(),
                "error" => anyhow::bail!("provider unavailable"),
                "empty" => return Ok(" ".into()),
                "Pay $10" => return Ok("支付 11 美元".into()),
                _ => {}
            }
            Ok(format!("译 {}", req.text))
        }
    }

    fn requests(texts: &[&str]) -> Vec<TranslateRequest> {
        texts
            .iter()
            .map(|text| TranslateRequest {
                text: (*text).into(),
                source_lang: "en".into(),
                target_lang: "zh".into(),
            })
            .collect()
    }

    #[tokio::test]
    async fn english_menu_translates_to_chinese_even_with_a_clipped_chinese_heading() {
        let cfg = AppConfig::default();
        let labels = ["窄选区", "File > Open", "File > Save As", "Edit > Copy", "View > Layout"];
        let route = |rows: &[&str]| {
            screenshot_requests(rows.iter().map(|s| s.to_string()).collect(), &cfg)
        };
        let input = route(&labels);
        assert_eq!(input[0].source_lang, "zh");
        assert_eq!(input[0].target_lang, "zh");
        assert_eq!(input[1..], requests(&labels[1..]));
        assert_eq!(route(&labels[1..]), requests(&labels[1..]));
        for label in &labels[1..] {
            assert_eq!(route(&[label]), requests(&[label]));
        }

        let provider = MockProvider::default();
        let output = translate_blocks(&provider, input, CancellationToken::new(), |_, _| {})
            .await
            .unwrap();
        assert_eq!(provider.calls.lock().unwrap().len(), 4);
        assert_eq!(output[0].as_deref(), Some("窄选区"));
        for (line, label) in output[1..].iter().zip(&labels[1..]) {
            assert_eq!(line, &Some(format!("译 {label}")));
        }
    }

    #[test]
    fn menu_direction_respects_other_languages_and_manual_settings() {
        let mut cfg = AppConfig::default();
        for (text, expected) in [
            ("Fichier > Ouvrir", "fr"),
            ("Datei > Öffnen", "de"),
            ("Editar > Copiar", "es"),
            ("文件 > 打开", "zh"),
            ("Bonjour le monde", "fr"),
        ] {
            let req = &screenshot_requests(vec![text.into()], &cfg)[0];
            assert_eq!(req.source_lang, expected, "{text}");
            assert_eq!(req.target_lang, "en", "{text}");
        }
        assert_eq!(menu_language(&["Ver. 2.0".into(), "La file".into()]), None);
        assert_eq!(
            menu_language(&["File > Open".into(), "请在这个菜单中选择要打开的文件。".into()]),
            None
        );
        assert_eq!(menu_language(&["EDIT › Preferences".into()]), Some("en"));
        let menu = || vec!["Edit > Copy".into(), "View > Layout".into()];
        std::mem::swap(&mut cfg.target_lang, &mut cfg.secondary_lang);
        assert!(screenshot_requests(menu(), &cfg).iter().all(|r| r.target_lang == "zh"));
        std::mem::swap(&mut cfg.target_lang, &mut cfg.secondary_lang);
        cfg.auto_bidirectional = false;
        assert!(screenshot_requests(menu(), &cfg).iter().all(|r| r.target_lang == "en"));
        cfg.auto_bidirectional = true;
        cfg.source_lang = "fr".into();
        assert!(screenshot_requests(menu(), &cfg)
            .iter()
            .all(|r| r.source_lang == "fr" && r.target_lang == "en"));
    }

    #[tokio::test]
    async fn twenty_paragraphs_respect_the_providers_parallelism() {
        let texts: Vec<_> = (1..=20).map(|i| format!("paragraph {i}")).collect();
        let input = requests(&texts.iter().map(String::as_str).collect::<Vec<_>>());
        let provider = MockProvider {
            concurrency: Some(8),
            ..Default::default()
        };
        let work = translate_blocks(&provider, input, CancellationToken::new(), |_, _| {});
        tokio::pin!(work);
        for started in [8, 16, 20] {
            assert!(futures_util::poll!(&mut work).is_pending());
            assert_eq!(provider.calls.lock().unwrap().len(), started);
            provider.release.notify_waiters();
        }
        let results = work.await.unwrap();
        for (index, text) in texts.iter().enumerate() {
            assert_eq!(results[index], Some(format!("译 {text}")));
        }
    }

    #[tokio::test]
    async fn screenshot_displays_mismatches_but_rejects_empty_translations() {
        let provider = MockProvider::default();
        let output = translate_blocks(
            &provider,
            requests(&["Pay $10"]),
            CancellationToken::new(),
            |_, text| assert_eq!(text, "支付 11 美元"),
        )
        .await
        .unwrap();
        assert_eq!(output[0].as_deref(), Some("支付 11 美元"));
        let error = translate_blocks(
            &provider,
            requests(&["empty"]),
            CancellationToken::new(),
            |_, _| panic!("empty translations must not overwrite the original"),
        )
        .await
        .unwrap_err();
        assert_eq!(error, "翻译服务未返回译文");
    }

    #[tokio::test]
    async fn slow_first_block_does_not_stall_progress_or_reorder_the_final_image() {
        let provider = MockProvider::default();
        let mut updates = Vec::new();
        let input = requests(&[
            "slow",
            "fast",
            "error",
            "Pay $10",
            "fifth",
            "fast",
            "https://example.org",
        ]);
        let output = tokio::time::timeout(
            Duration::from_secs(2),
            translate_blocks(&provider, input, CancellationToken::new(), |i, _| {
                updates.push(i)
            }),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(provider.calls.lock().unwrap().len(), 5);
        assert_eq!(updates[0], 1);
        assert!(updates.contains(&5));
        assert_eq!(
            output.iter().map(|s| s.as_deref()).collect::<Vec<_>>(),
            [
                Some("译 slow"),
                Some("译 fast"),
                None,
                Some("支付 11 美元"),
                Some("译 fifth"),
                Some("译 fast"),
                Some("https://example.org"),
            ]
        );
    }

    #[tokio::test]
    async fn cancel_stops_queued_work_and_failures_keep_their_message() {
        let provider = MockProvider::default();
        let cancel = CancellationToken::new();
        let result = translate_blocks(
            &provider,
            requests(&["fast", "slow", "fifth"]),
            cancel.clone(),
            |_, _| cancel.cancel(),
        )
        .await;
        assert_eq!(result.unwrap_err(), "截图翻译已取消");
        assert_eq!(provider.calls.lock().unwrap().len(), 1);
        let result = translate_blocks(
            &provider,
            requests(&["error"]),
            CancellationToken::new(),
            |_, _| panic!("failed blocks should not overwrite the original"),
        )
        .await;
        assert_eq!(result.unwrap_err(), "provider unavailable");
    }

    #[test]
    fn selection_maps_to_capture_pixels_and_clamps_to_the_monitor() {
        let selection = Selection {
            x: 75.5,
            y: 24.5,
            width: 25.0,
            height: 25.0,
            viewport_width: 100.0,
            viewport_height: 50.0,
        };
        assert_eq!(selection.pixels(150, 75), (113, 36, 37, 39));
    }

    #[test]
    fn reset_cancels_active_session_and_invalidates_stale_sequence() {
        let state = ScreenshotState::default();
        *state.session.lock().unwrap() = Some(CaptureSession {
            cancel: CancellationToken::new(),
            cloud_provider: Some(ImageTranslateProviderId::Youdao),
        });
        let seq1 = state.session_seq.fetch_add(1, Ordering::SeqCst).wrapping_add(1);

        assert!(state.cloud_session(ImageTranslateProviderId::Bailian).is_err());
        let (active_cancel, active_seq) = state.cloud_session(ImageTranslateProviderId::Youdao).unwrap();
        assert_eq!(active_seq, seq1);
        assert!(!active_cancel.is_cancelled());

        state.reset();
        assert!(active_cancel.is_cancelled());
        assert!(state.cloud_session(ImageTranslateProviderId::Youdao).is_err());
        assert_ne!(state.current_seq(), seq1);
    }

    #[test]
    fn cloud_lang_pair_follows_bidirectional_pair_or_respects_pinned_target() {
        let mut cfg = crate::config::AppConfig::default();
        assert!(cloud_needs_probe(&cfg));
        assert_eq!(
            resolve_cloud_lang_pair(&cfg, Some("中文截图内容")),
            ("auto".into(), "en".into())
        );
        assert_eq!(
            resolve_cloud_lang_pair(&cfg, Some("Hello world, this is a test.")),
            ("auto".into(), "zh".into())
        );
        for text in [None, Some(""), Some(" 123.00 "), Some("npMBeT, Ka K y Te6R aena?")] {
            assert_eq!(resolve_cloud_lang_pair(&cfg, text), ("auto".into(), "en".into()));
        }
        cfg.auto_bidirectional = false;
        cfg.target_lang = "ja".into();
        assert!(!cloud_needs_probe(&cfg));
        assert_eq!(
            resolve_cloud_lang_pair(&cfg, Some("こんにちは")),
            ("auto".into(), "ja".into())
        );

        // Explicit pinned cloud language bypasses bidirectional resolution.
        cfg.auto_bidirectional = true;
        cfg.screenshot_translate.target_lang = "en".into();
        assert!(!cloud_needs_probe(&cfg));
        assert_eq!(
            resolve_cloud_lang_pair(&cfg, Some("Hello world")),
            ("auto".into(), "en".into())
        );
    }

    #[test]
    fn cloud_third_languages_go_to_the_primary_target_in_both_directions() {
        let mut cfg = AppConfig::default();
        let samples = [
            "こんにちは、今日はいい天気ですね。",
            "안녕하세요 오늘 날씨가 좋습니다",
            "Bonjour le monde",
            "Das ist ein kurzer Satz",
            "El precio es de 19.99 al mes.",
            "Buongiorno, questo è un messaggio scritto in italiano per tutti i nostri clienti.",
            "Obrigado pelo seu interesse nos nossos serviços.",
            "Привет, как у тебя дела?",
        ];
        for _ in 0..2 {
            for text in samples {
                assert_eq!(
                    resolve_cloud_lang_pair(&cfg, Some(text)),
                    ("auto".into(), cfg.target_lang.clone()),
                    "{text}"
                );
            }
            std::mem::swap(&mut cfg.target_lang, &mut cfg.secondary_lang);
        }
    }

    #[test]
    fn cloud_uses_screenshot_language_even_with_a_fixed_text_source() {
        let mut cfg = AppConfig::default();
        cfg.source_lang = "zh".into();
        cfg.target_lang = "ja".into();
        assert_eq!(resolve_cloud_lang_pair(&cfg, Some("こんにちは")).1, "zh");
        assert_eq!(resolve_cloud_lang_pair(&cfg, Some("你好世界")).1, "ja");
        assert_eq!(resolve_cloud_lang_pair(&cfg, Some("Hello world")).1, "ja");
    }

    #[cfg(windows)]
    #[test]
    fn windows_probe_text_detects_synthetic_english_bitmap() {
        let mut rgba = crate::translator::image::build_synthetic_test_image();
        for px in rgba.as_mut().chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        let probed = windows::probe_text_bgra(rgba.as_raw(), rgba.width(), rgba.height());
        if let Some(text) = probed {
            let cfg = crate::config::AppConfig::default();
            assert_eq!(resolve_cloud_lang_pair(&cfg, Some(&text)), ("auto".into(), "zh".into()));
        }
    }
}
