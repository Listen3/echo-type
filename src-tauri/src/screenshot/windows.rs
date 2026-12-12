use std::{ffi::c_void, ptr};

use anyhow::{ensure, Result};
use image::RgbaImage;
use tauri::WebviewWindow;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, SRCCOPY,
};

pub fn chinese_lines(bgra: &[u8], width: u32, height: u32) -> Result<Vec<Vec<super::Word>>> {
    ensure!(
        width.max(height) <= OcrEngine::MaxImageDimension()?,
        "截图尺寸过大"
    );
    let language = Language::CreateLanguage(&"zh-Hans-CN".into())?;
    let engine = OcrEngine::TryCreateFromLanguage(&language)?;
    let writer = DataWriter::new()?;
    writer.WriteBytes(bgra)?;
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &writer.DetachBuffer()?,
        BitmapPixelFormat::Bgra8,
        width as i32,
        height as i32,
        BitmapAlphaMode::Ignore,
    )?;
    drop(writer);
    let result = engine.RecognizeAsync(&bitmap)?.get()?;
    let mut lines = Vec::new();
    for line in result.Lines()? {
        let mut words = Vec::new();
        for word in line.Words()? {
            let rect = word.BoundingRect()?;
            words.push(super::Word {
                text: word.Text()?.to_string(),
                x: rect.X as u32,
                y: rect.Y as u32,
                width: rect.Width as u32,
                height: rect.Height as u32,
            });
        }
        lines.push(words);
    }
    Ok(lines)
}

pub fn probe_text_bgra(bgra: &[u8], width: u32, height: u32) -> Option<String> {
    if width == 0 || height == 0 || bgra.len() != width as usize * height as usize * 4 {
        return None;
    }
    let max_dim = OcrEngine::MaxImageDimension().ok()?.min(1600);
    let (probe_bytes, pw, ph) = if height < 48 && width.saturating_mul(2) <= max_dim {
        let src = RgbaImage::from_raw(width, height, bgra.to_vec())?;
        let scaled = image::imageops::resize(
            &src,
            width * 2,
            height * 2,
            image::imageops::FilterType::Triangle,
        );
        let (sw, sh) = (scaled.width(), scaled.height());
        (scaled.into_raw(), sw, sh)
    } else if width.max(height) > max_dim {
        let scale = f64::from(max_dim) / f64::from(width.max(height));
        let nw = ((f64::from(width) * scale).round() as u32).max(1);
        let nh = ((f64::from(height) * scale).round() as u32).max(1);
        let src = RgbaImage::from_raw(width, height, bgra.to_vec())?;
        let scaled = image::imageops::resize(&src, nw, nh, image::imageops::FilterType::Triangle);
        let (sw, sh) = (scaled.width(), scaled.height());
        (scaled.into_raw(), sw, sh)
    } else {
        (bgra.to_vec(), width, height)
    };

    let engine = Language::CreateLanguage(&"zh-Hans-CN".into())
        .ok()
        .and_then(|lang| OcrEngine::TryCreateFromLanguage(&lang).ok())
        .or_else(|| OcrEngine::TryCreateFromUserProfileLanguages().ok())?;
    let writer = DataWriter::new().ok()?;
    writer.WriteBytes(&probe_bytes).ok()?;
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &writer.DetachBuffer().ok()?,
        BitmapPixelFormat::Bgra8,
        pw as i32,
        ph as i32,
        BitmapAlphaMode::Ignore,
    )
    .ok()?;
    drop(writer);
    let result = engine.RecognizeAsync(&bitmap).ok()?.get().ok()?;
    let mut joined = String::new();
    for line in result.Lines().ok()? {
        let text = line.Text().ok()?.to_string();
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            if !joined.is_empty() {
                joined.push(' ');
            }
            joined.push_str(trimmed);
        }
    }
    (!joined.trim().is_empty()).then_some(joined)
}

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
