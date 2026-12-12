use std::{ffi::c_void, ptr};

use anyhow::{ensure, Result};
use image::RgbaImage;
use tauri::WebviewWindow;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, SRCCOPY,
};

pub fn disable_window_animation(window: &WebviewWindow) -> Result<()> {
    let disabled = 1i32;
    unsafe {
        DwmSetWindowAttribute(
            HWND(window.hwnd()?.0),
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&disabled as *const i32).cast(),
            size_of::<i32>() as u32,
        )?;
    }
    Ok(())
}

pub fn capture(x: i32, y: i32, width: u32, height: u32) -> Result<RgbaImage> {
    ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= 48_000_000,
        "屏幕分辨率过高或尺寸无效"
    );
    let pixels = unsafe { capture_bgra(x, y, width, height)? };
    RgbaImage::from_raw(width, height, pixels).ok_or_else(|| anyhow::anyhow!("读取截图失败"))
}

unsafe fn capture_bgra(x: i32, y: i32, width: u32, height: u32) -> Result<Vec<u8>> {
    let desktop = HWND::default();
    let screen = GetDC(desktop);
    ensure!(!screen.is_invalid(), "无法读取 Windows 屏幕");
    let result = (|| -> Result<Vec<u8>> {
        let memory = CreateCompatibleDC(screen);
        ensure!(!memory.is_invalid(), "无法创建截图画布");
        let result = (|| -> Result<Vec<u8>> {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = ptr::null_mut();
            let bitmap = CreateDIBSection(
                screen,
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                HANDLE::default(),
                0,
            )?;
            let previous = SelectObject(memory, bitmap);
            let copied = BitBlt(
                memory,
                0,
                0,
                width as i32,
                height as i32,
                screen,
                x,
                y,
                SRCCOPY | CAPTUREBLT,
            );
            let pixels = copied.map(|_| {
                std::slice::from_raw_parts(bits.cast::<u8>(), width as usize * height as usize * 4)
                    .to_vec()
            });
            SelectObject(memory, previous);
            let _ = DeleteObject(bitmap);
            Ok(pixels?)
        })();
        let _ = DeleteDC(memory);
        result
    })();
    ReleaseDC(desktop, screen);
    result
}
