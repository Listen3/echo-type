pub mod bailian;
mod enhance;
pub mod youdao;

use anyhow::{ensure, Context, Result};
use async_trait::async_trait;
use image::{
    codecs::{
        jpeg::JpegEncoder,
        png::{CompressionType, FilterType, PngEncoder},
    },
    imageops, DynamicImage, ExtendedColorType, ImageEncoder, Rgba, RgbaImage,
};
use std::borrow::Cow;
use tokio_util::sync::CancellationToken;

use crate::config::ImageTranslateProviderId;

pub const MIN_IMAGE_DIM: u32 = 15;
pub const MAX_IMAGE_DIM: u32 = 8192;
// Keep a safety margin below Bailian's 10:1 limit to avoid rounding edge rejections.
pub const SAFE_MAX_ASPECT: u32 = 9;
pub const MAX_DOWNLOAD_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_UPLOAD_LONG_SIDE: u32 = 1920;
pub const PNG_PIXEL_THRESHOLD: u64 = 160_000;

#[derive(Debug, Clone)]
pub struct PreparedUpload {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
    pub mime: &'static str,
    pub meta: PaddingMeta,
}

#[derive(Debug, Clone)]
pub struct ImageTranslateRequest {
    pub image: RgbaImage,
    pub source_lang: String,
    pub target_lang: String,
}

#[derive(Debug, Clone)]
pub struct ImageTranslateResponse {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

#[async_trait]
pub trait ImageTranslationProvider: Send + Sync {
    fn id(&self) -> ImageTranslateProviderId;
    fn display_name(&self) -> &'static str;
    async fn translate_image(
        &self,
        req: ImageTranslateRequest,
        cancel: CancellationToken,
    ) -> Result<ImageTranslateResponse>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaddingMeta {
    pub offset_x: u32,
    pub offset_y: u32,
    pub orig_w: u32,
    pub orig_h: u32,
    pub padded_w: u32,
    pub padded_h: u32,
}

impl PaddingMeta {
    pub fn is_unpadded(&self) -> bool {
        self.offset_x == 0
            && self.offset_y == 0
            && self.orig_w == self.padded_w
            && self.orig_h == self.padded_h
    }
}

pub fn compute_padding(orig_w: u32, orig_h: u32) -> Result<PaddingMeta> {
    ensure!(orig_w > 0 && orig_h > 0, "截图区域尺寸无效");
    ensure!(
        orig_w <= MAX_IMAGE_DIM && orig_h <= MAX_IMAGE_DIM,
        "截图尺寸超出云端图片翻译限制（最大 {}px）",
        MAX_IMAGE_DIM
    );

    let mut padded_w = orig_w.max(MIN_IMAGE_DIM);
    let mut padded_h = orig_h.max(MIN_IMAGE_DIM);

    if padded_w > padded_h * SAFE_MAX_ASPECT {
        let min_h = padded_w.div_ceil(SAFE_MAX_ASPECT);
        padded_h = padded_h.max(min_h);
    }
    if padded_h > padded_w * SAFE_MAX_ASPECT {
        let min_w = padded_h.div_ceil(SAFE_MAX_ASPECT);
        padded_w = padded_w.max(min_w);
    }

    ensure!(
        padded_w <= MAX_IMAGE_DIM && padded_h <= MAX_IMAGE_DIM,
        "截图尺寸或比例超出云端图片翻译限制，请调整选区"
    );

    let offset_x = (padded_w - orig_w) / 2;
    let offset_y = (padded_h - orig_h) / 2;

    Ok(PaddingMeta {
        offset_x,
        offset_y,
        orig_w,
        orig_h,
        padded_w,
        padded_h,
    })
}

fn median_rgba(samples: &[[u8; 4]]) -> Rgba<u8> {
    if samples.is_empty() {
        return Rgba([255, 255, 255, 255]);
    }
    let mut r: Vec<u8> = samples.iter().map(|p| p[0]).collect();
    let mut g: Vec<u8> = samples.iter().map(|p| p[1]).collect();
    let mut b: Vec<u8> = samples.iter().map(|p| p[2]).collect();
    r.sort_unstable();
    g.sort_unstable();
    b.sort_unstable();
    let mid = samples.len() / 2;
    Rgba([r[mid], g[mid], b[mid], 255])
}

fn sample_edge_colors(source: &RgbaImage) -> (Rgba<u8>, Rgba<u8>, Rgba<u8>, Rgba<u8>) {
    let w = source.width();
    let h = source.height();
    let top_row: Vec<[u8; 4]> = (0..w).map(|x| source.get_pixel(x, 0).0).collect();
    let bottom_row: Vec<[u8; 4]> = (0..w).map(|x| source.get_pixel(x, h - 1).0).collect();
    let left_col: Vec<[u8; 4]> = (0..h).map(|y| source.get_pixel(0, y).0).collect();
    let right_col: Vec<[u8; 4]> = (0..h).map(|y| source.get_pixel(w - 1, y).0).collect();
    (
        median_rgba(&top_row),
        median_rgba(&bottom_row),
        median_rgba(&left_col),
        median_rgba(&right_col),
    )
}

pub fn encode_png(image: &RgbaImage) -> Result<Vec<u8>> {
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Sub).write_image(
        image.as_raw(),
        image.width(),
        image.height(),
        ExtendedColorType::Rgba8,
    )?;
    Ok(png)
}

fn pad_image<'a>(source: &'a RgbaImage) -> Result<(Cow<'a, RgbaImage>, PaddingMeta)> {
    let meta = compute_padding(source.width(), source.height())?;
    if meta.is_unpadded() {
        return Ok((Cow::Borrowed(source), meta));
    }

    let (top_color, bottom_color, left_color, right_color) = sample_edge_colors(source);
    let mut canvas = RgbaImage::new(meta.padded_w, meta.padded_h);

    let y_end = meta.offset_y + meta.orig_h;
    let x_end = meta.offset_x + meta.orig_w;
    for y in 0..meta.padded_h {
        for x in 0..meta.padded_w {
            let color = if y < meta.offset_y {
                top_color
            } else if y >= y_end {
                bottom_color
            } else if x < meta.offset_x {
                left_color
            } else if x >= x_end {
                right_color
            } else {
                continue;
            };
            canvas.put_pixel(x, y, color);
        }
    }

    imageops::overlay(
        &mut canvas,
        source,
        i64::from(meta.offset_x),
        i64::from(meta.offset_y),
    );

    Ok((Cow::Owned(canvas), meta))
}

pub fn prepare_padded_png(source: &RgbaImage) -> Result<(Vec<u8>, PaddingMeta)> {
    let (padded, meta) = pad_image(source)?;
    Ok((encode_png(&padded)?, meta))
}

/// Resize oversized HiDPI captures, pad narrow/tiny dimensions, and choose fast PNG or JPEG.
pub fn prepare_upload_image(source: &RgbaImage) -> Result<PreparedUpload> {
    let long_side = source.width().max(source.height());
    let resized: Option<RgbaImage> = if long_side > MAX_UPLOAD_LONG_SIDE {
        let target_w = ((u64::from(source.width()) * u64::from(MAX_UPLOAD_LONG_SIDE)
            + u64::from(long_side) / 2)
            / u64::from(long_side))
        .max(1) as u32;
        let target_h = ((u64::from(source.height()) * u64::from(MAX_UPLOAD_LONG_SIDE)
            + u64::from(long_side) / 2)
            / u64::from(long_side))
        .max(1) as u32;
        Some(imageops::resize(
            source,
            target_w,
            target_h,
            imageops::FilterType::Triangle,
        ))
    } else {
        None
    };

    let working = resized.as_ref().unwrap_or(source);
    let (padded, meta) = pad_image(working)?;
    let pixel_count = u64::from(meta.padded_w) * u64::from(meta.padded_h);

    if pixel_count <= PNG_PIXEL_THRESHOLD {
        return Ok(PreparedUpload {
            bytes: encode_png(&padded)?,
            ext: "png",
            mime: "image/png",
            meta,
        });
    }

    let rgb = DynamicImage::ImageRgba8(padded.into_owned()).into_rgb8();
    let mut jpg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpg, 92).write_image(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        ExtendedColorType::Rgb8,
    )?;

    Ok(PreparedUpload {
        bytes: jpg,
        ext: "jpg",
        mime: "image/jpeg",
        meta,
    })
}

pub fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn restore_translated_image(
    bytes: Vec<u8>,
    meta: &PaddingMeta,
    enhancement: Option<&[enhance::Line]>,
) -> Result<ImageTranslateResponse> {
    let decoded = image::load_from_memory(&bytes).context("解析云端译图失败")?;
    let mime = detect_image_mime(&bytes).context("不支持的译图格式")?;
    if meta.is_unpadded() && enhancement.is_none() {
        return Ok(ImageTranslateResponse { bytes, mime });
    }
    let mut rgba = decoded.into_rgba8();
    if !meta.is_unpadded() {
        rgba = remove_padding(&rgba, meta)?;
    }
    let changed = enhancement.is_some_and(|source| {
        enhance::for_display(&mut rgba, source, meta.orig_w, meta.orig_h)
    });
    if !changed && meta.is_unpadded() {
        return Ok(ImageTranslateResponse { bytes, mime });
    }
    Ok(ImageTranslateResponse {
        bytes: encode_png(&rgba)?,
        mime: "image/png",
    })
}

fn remove_padding(rgba: &RgbaImage, meta: &PaddingMeta) -> Result<RgbaImage> {
    let ret_w = rgba.width();
    let ret_h = rgba.height();
    ensure!(ret_w > 0 && ret_h > 0, "云端返回的译图尺寸无效");

    let crop_x = ((f64::from(meta.offset_x) * f64::from(ret_w)) / f64::from(meta.padded_w))
        .round()
        .clamp(0.0, f64::from(ret_w - 1)) as u32;
    let crop_y = ((f64::from(meta.offset_y) * f64::from(ret_h)) / f64::from(meta.padded_h))
        .round()
        .clamp(0.0, f64::from(ret_h - 1)) as u32;
    let max_w = ret_w - crop_x;
    let max_h = ret_h - crop_y;
    let crop_w = ((f64::from(meta.orig_w) * f64::from(ret_w)) / f64::from(meta.padded_w))
        .round()
        .clamp(1.0, f64::from(max_w)) as u32;
    let crop_h = ((f64::from(meta.orig_h) * f64::from(ret_h)) / f64::from(meta.padded_h))
        .round()
        .clamp(1.0, f64::from(max_h)) as u32;

    Ok(imageops::crop_imm(rgba, crop_x, crop_y, crop_w, crop_h).to_image())
}

pub fn build_synthetic_test_image() -> RgbaImage {
    let mut img = RgbaImage::from_pixel(120, 40, Rgba([255, 255, 255, 255]));
    let ink = Rgba([24, 24, 27, 255]);
    // 5x7 bitmap glyphs for "HELLO"
    let glyphs: [[u8; 7]; 5] = [
        [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001], // H
        [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111], // E
        [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111], // L
        [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111], // L
        [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110], // O
    ];
    let scale = 3u32;
    let start_x = 18u32;
    let start_y = 9u32;
    let step_x = 18u32;

    for (idx, glyph) in glyphs.iter().enumerate() {
        let gx = start_x + idx as u32 * step_x;
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..5u32 {
                if (bits >> (4 - col)) & 1 == 1 {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            img.put_pixel(
                                gx + col * scale + dx,
                                start_y + row as u32 * scale + dy,
                                ink,
                            );
                        }
                    }
                }
            }
        }
    }
    img
}

#[cfg(test)]
async fn read_http_request(
    socket: &mut tokio::net::TcpStream,
) -> (String, String, Vec<u8>) {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    let mut header_end = None;
    let mut content_length = 0usize;
    let mut chunk = [0u8; 4096];
    loop {
        let n = socket.read(&mut chunk).await.unwrap();
        assert!(n > 0);
        buf.extend_from_slice(&chunk[..n]);
        if header_end.is_none() {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                header_end = Some(pos + 4);
                let headers_text = String::from_utf8_lossy(&buf[..pos]);
                for line in headers_text.lines() {
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        content_length = v.trim().parse().unwrap();
                    }
                }
            }
        }
        if let Some(end) = header_end {
            if buf.len() >= end + content_length {
                break;
            }
        }
    }
    let end = header_end.unwrap();
    let header_str = String::from_utf8_lossy(&buf[..end]).into_owned();
    let first_line = header_str.lines().next().unwrap_or("").to_string();
    let body = buf[end..end + content_length].to_vec();
    (first_line, header_str, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_single_line_and_tiny_crops_are_edge_padded_and_restored_cleanly() {
        // Classic narrow single-line capture: 440x21 (aspect ~21:1)
        let mut narrow = RgbaImage::from_pixel(440, 21, Rgba([30, 41, 59, 255]));
        for x in 10..40 {
            for y in 6..14 {
                narrow.put_pixel(x, y, Rgba([248, 250, 252, 255]));
            }
        }
        let (png_bytes, meta) = prepare_padded_png(&narrow).unwrap();
        assert!(!meta.is_unpadded());
        assert_eq!(meta.orig_w, 440);
        assert_eq!(meta.orig_h, 21);
        assert_eq!(meta.padded_w, 440);
        assert!(meta.padded_h >= 49);
        assert!(meta.padded_w <= meta.padded_h * 10);

        let padded_img = image::load_from_memory(&png_bytes).unwrap().to_rgba8();
        assert_eq!((padded_img.width(), padded_img.height()), (meta.padded_w, meta.padded_h));
        // Padding edge uses median border color, and original center block is untouched.
        assert_eq!(padded_img.get_pixel(0, 0).0, [30, 41, 59, 255]);
        assert_eq!(
            padded_img.get_pixel(meta.offset_x + 15, meta.offset_y + 10).0,
            [248, 250, 252, 255]
        );

        let restored = restore_translated_image(png_bytes, &meta, Some(&[])).unwrap();
        assert_eq!(restored.mime, "image/png");
        let restored_img = image::load_from_memory(&restored.bytes).unwrap().to_rgba8();
        assert_eq!((restored_img.width(), restored_img.height()), (440, 21));
        assert_eq!(restored_img.get_pixel(15, 10).0, [248, 250, 252, 255]);

        // Tiny sub-15px width & tall selection (10x300)
        let tall = RgbaImage::from_pixel(10, 300, Rgba([245, 245, 245, 255]));
        let (tall_png, tall_meta) = prepare_padded_png(&tall).unwrap();
        assert!(tall_meta.padded_w >= 34);
        assert!(tall_meta.padded_h >= 300);
        assert!(tall_meta.padded_h <= tall_meta.padded_w * 10);
        let tall_restored = restore_translated_image(tall_png, &tall_meta, Some(&[])).unwrap();
        let tall_out = image::load_from_memory(&tall_restored.bytes).unwrap().to_rgba8();
        assert_eq!((tall_out.width(), tall_out.height()), (10, 300));
    }

    #[test]
    fn normal_ratio_image_skips_padding_and_preserves_jpeg_mime_on_restore() {
        let img = build_synthetic_test_image();
        let (_png_bytes, meta) = prepare_padded_png(&img).unwrap();
        assert!(meta.is_unpadded());

        // Encode as JPEG (just like Bailian qwen-mt-image-2.0 output)
        let rgb = image::DynamicImage::ImageRgba8(img).into_rgb8();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .write_image(rgb.as_raw(), rgb.width(), rgb.height(), ExtendedColorType::Rgb8)
            .unwrap();
        let restored = restore_translated_image(jpeg, &meta, Some(&[])).unwrap();
        assert_eq!(restored.mime, "image/jpeg");
    }

    #[test]
    fn padded_restoration_handles_proportionally_scaled_cloud_output() {
        let small = RgbaImage::from_pixel(200, 10, Rgba([250, 250, 250, 255]));
        let (_, meta) = prepare_padded_png(&small).unwrap();
        // Simulate server returning a 2x upscaled image with same padded aspect ratio
        let upscaled = RgbaImage::from_pixel(meta.padded_w * 2, meta.padded_h * 2, Rgba([250, 250, 250, 255]));
        let upscaled_png = encode_png(&upscaled).unwrap();
        let restored = restore_translated_image(upscaled_png, &meta, Some(&[])).unwrap();
        let out = image::load_from_memory(&restored.bytes).unwrap().to_rgba8();
        assert_eq!((out.width(), out.height()), (400, 20));
    }

    #[test]
    fn prepare_upload_selects_png_for_small_and_jpeg_for_large_crops() {
        let small = build_synthetic_test_image();
        let small_up = prepare_upload_image(&small).unwrap();
        assert_eq!(small_up.ext, "png");
        assert_eq!(small_up.mime, "image/png");
        assert!(detect_image_mime(&small_up.bytes) == Some("image/png"));

        let large = RgbaImage::from_pixel(600, 400, Rgba([245, 248, 250, 255]));
        let large_up = prepare_upload_image(&large).unwrap();
        assert_eq!(large_up.ext, "jpg");
        assert_eq!(large_up.mime, "image/jpeg");
        assert!(detect_image_mime(&large_up.bytes) == Some("image/jpeg"));
    }

    #[test]
    fn prepare_upload_scales_hidpi_captures_preserving_aspect() {
        let hidpi = RgbaImage::from_pixel(2560, 1600, Rgba([255, 255, 255, 255]));
        let up = prepare_upload_image(&hidpi).unwrap();
        assert_eq!(up.ext, "jpg");
        assert_eq!(up.meta.orig_w, 1920);
        assert_eq!(up.meta.orig_h, 1200);
        assert!(up.meta.is_unpadded());
    }
}
