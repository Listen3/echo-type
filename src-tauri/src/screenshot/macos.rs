use std::ffi::c_void;

use anyhow::{ensure, Context, Result};
use tauri::WebviewWindow;

extern "C" {
    fn echo_screenshot_disable_animation(window: *mut c_void);
    fn echo_screenshot_position(window: *mut c_void, x: *mut i32, y: *mut i32) -> bool;
}

pub fn disable_window_animation(window: &WebviewWindow) -> Result<()> {
    unsafe { echo_screenshot_disable_animation(window.ns_window()?) };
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
