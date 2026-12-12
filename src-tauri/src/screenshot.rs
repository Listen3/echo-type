use std::sync::Mutex;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use futures_util::{stream, StreamExt};
use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::core::lang_detect::{detect_language, resolve_lang_pair};
use crate::translator::TranslateRequest;
use crate::{configured_provider, AppState};

const WINDOW: &str = "screenshot";
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[cfg(windows)]
#[path = "screenshot/windows.rs"]
mod windows;

#[cfg(target_os = "macos")]
#[path = "screenshot/macos.rs"]
mod macos;

#[derive(Default)]
pub struct ScreenshotState {
    lifecycle: tokio::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    ready: watch::Sender<bool>,
    session: Mutex<Option<CancellationToken>>,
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
            .clone()
            .ok_or_else(|| "截图已取消".into())
    }

    fn reset(&self) {
        if let Some(cancel) = self.session.lock().expect("screenshot lock").take() {
            cancel.cancel();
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
    #[cfg(target_os = "macos")]
    macos::disable_window_animation(&window)?;
    Ok(window)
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

async fn begin_selection(app: &AppHandle, state: &AppState) -> Result<()> {
    let shot = &state.screenshot;
    state.state_machine.dismiss().await;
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
    *shot.session.lock().expect("screenshot lock") = Some(CancellationToken::new());
    if let Err(error) = window
        .emit_to(WINDOW, "screenshot:begin", ())
        .and_then(|_| window.show())
        .and_then(|_| window.set_focus())
    {
        let _ = window.hide();
        return Err(error.into());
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
    window.hide().map_err(|error| error.to_string())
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
        tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
            let (x, y, w, h) = selection.pixels(image.width(), image.height());
            ensure!(w > 0 && h > 0, "截图区域尺寸无效");
            let mut pixels = image::imageops::crop_imm(&image, x, y, w, h)
                .to_image()
                .into_raw();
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
        window.hide().map_err(|error| error.to_string())?;
        let screenshot = macos::capture(origin.0 + x as i32, origin.1 + y as i32, w, h).await;
        let _lifecycle = state.screenshot.lifecycle.lock().await;
        if cancel.is_cancelled() {
            return Err("截图已取消".into());
        }
        window
            .show()
            .and_then(|_| window.set_focus())
            .map_err(|error| error.to_string())?;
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
    let pair = resolve_lang_pair(
        &blocks.join(" "),
        &cfg.source_lang,
        &cfg.target_lang,
        &cfg.secondary_lang,
        cfg.auto_bidirectional,
    );
    let cancel = state.screenshot.session()?;
    let requests = tokio::time::timeout(Duration::from_secs(55), async {
        stream::iter(blocks)
            .map(|text| {
                let provider = provider.clone();
                let source_lang = if cfg.source_lang == "auto" {
                    detect_language(&text).unwrap_or_else(|| pair.source_lang.clone())
                } else {
                    pair.source_lang.clone()
                };
                let request = TranslateRequest {
                    text,
                    source_lang,
                    target_lang: pair.target_lang.clone(),
                };
                let cancel = cancel.clone();
                async move {
                    if request.source_lang == request.target_lang {
                        return (Some(request.text), None);
                    }
                    match provider.translate(request, cancel).await {
                        Ok(text) => (Some(text), None),
                        Err(err) => (None, Some(err.to_string())),
                    }
                }
            })
            .buffered(4)
            .collect::<Vec<_>>()
            .await
    });
    let translations = tokio::select! {
        _ = cancel.cancelled() => return Err("截图翻译已取消".into()),
        result = requests => result.map_err(|_| "截图翻译超时，请重试".to_string())?,
    };
    if translations.iter().all(|(text, _)| text.is_none()) {
        return Err(translations
            .into_iter()
            .find_map(|(_, err)| err)
            .unwrap_or_else(|| "翻译服务未返回译文".into()));
    }
    Ok(translations.into_iter().map(|(text, _)| text).collect())
}

#[cfg(test)]
mod tests {
    use super::Selection;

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
}
