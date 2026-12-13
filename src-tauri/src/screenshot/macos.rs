use std::ffi::{c_char, c_void, CStr};

use anyhow::{ensure, Context, Result};
use tauri::WebviewWindow;

extern "C" {
    fn echo_screenshot_access(request: bool) -> bool;
    fn echo_screenshot_explain_permission();
    fn echo_screenshot_set_visible(webview: *mut c_void, visible: bool) -> bool;
    fn echo_screenshot_position(window: *mut c_void, x: *mut i32, y: *mut i32) -> bool;
    fn echo_screenshot_probe_text(png: *const u8, len: usize) -> *mut c_char;
    fn echo_screenshot_free_text(ptr: *mut c_char);
}

pub fn screen_capture_access(request: bool) -> bool {
    unsafe { echo_screenshot_access(request) }
}

pub fn explain_screen_capture_permission() {
    unsafe { echo_screenshot_explain_permission() }
}

pub fn probe_text_png(png_bytes: &[u8]) -> Option<String> {
    if png_bytes.is_empty() {
        return None;
    }
    let ptr = unsafe { echo_screenshot_probe_text(png_bytes.as_ptr(), png_bytes.len()) };
    if ptr.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
    unsafe { echo_screenshot_free_text(ptr) };
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub async fn set_visible(window: &WebviewWindow, visible: bool) -> Result<()> {
    // Wait for AppKit to finish ordering out the panel before screencapture runs.
    let (send, receive) = tokio::sync::oneshot::channel();
    window.with_webview(move |webview| {
        let ok = unsafe { echo_screenshot_set_visible(webview.inner(), visible) };
        let _ = send.send(ok);
    })?;
    ensure!(receive.await?, "无法切换截图窗口");
    Ok(())
}

pub async fn position_window(window: &WebviewWindow) -> Result<(i32, i32)> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let handle = window.clone();
    window.run_on_main_thread(move || {
        let result = (|| -> Result<(i32, i32)> {
            let mut x = 0;
            let mut y = 0;
            let found = unsafe { echo_screenshot_position(handle.ns_window()?, &mut x, &mut y) };
            ensure!(found, "找不到鼠标所在的屏幕");
            Ok((x, y))
        })();
        let _ = send.send(result);
    })?;
    receive.await?
}

pub async fn capture(x: i32, y: i32, width: u32, height: u32) -> Result<Vec<u8>> {
    ensure!(width > 0 && height > 0, "截图区域尺寸无效");
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("selection.png");
    let status = tokio::process::Command::new("/usr/sbin/screencapture")
        .args([
            "-x",
            "-T",
            "0",
            "-t",
            "png",
            &format!("-R{x},{y},{width},{height}"),
        ])
        .arg(&path)
        .kill_on_drop(true)
        .status()
        .await
        .context("无法打开 macOS 截图工具")?;
    ensure!(status.success(), "截图失败，请检查 macOS 的屏幕录制权限");
    tokio::fs::read(path).await.context("无法读取 macOS 截图")
}
