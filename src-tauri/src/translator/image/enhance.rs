use image::{imageops, RgbaImage};

#[derive(Clone, Copy, Debug)]
pub(super) struct Line {
    left: u32,
    right: u32,
    top: u32,
    bottom: u32,
}

impl Line {
    fn scaled(self, scale: u32) -> Self {
        Self {
            left: self.left * scale,
            right: self.right * scale,
            top: self.top * scale,
            bottom: self.bottom * scale,
        }
    }
}

fn luma(px: &[u8]) -> i32 {
    (px[0] as i32 + 2 * px[1] as i32 + px[2] as i32) / 4
}

// Repeated short transitions are typical of small glyphs. Long horizontal
// rules and the two sides of a control shouldn't seed a text row.
fn lines(image: &RgbaImage, gap: u32) -> Vec<Line> {
    let mut found: Vec<Line> = Vec::new();
    let mut first = 0;
    for (y, row) in image.rows().enumerate() {
        let y = y as u32;
        while first < found.len() && found[first].bottom < y {
            first += 1;
        }
        let mut left = 0;
        let mut last = 0;
        let mut count = 0;
        let mut prev = 0;
        let mut colored = false;
        for (x, p) in row.enumerate() {
            let x = x as u32;
            let value = luma(&p.0);
            let saturated = p[0].abs_diff(p[1]).max(p[0].abs_diff(p[2])) > 60;
            if x > 0 && !saturated && !colored && (value - prev).abs() >= 26 {
                if count == 0 {
                    left = x;
                }
                last = x;
                count += 1;
            }
            prev = value;
            colored = saturated;
            if count == 0 || (x - last < gap && x + 1 < image.width()) {
                continue;
            }
            if count >= 4 && last - left >= 6 {
                let mut line = Line {
                    left,
                    right: last,
                    top: y,
                    bottom: y + 1,
                };
                let mut i = first;
                while i < found.len() {
                    let other = found[i];
                    if other.bottom >= y
                        && other.right + 4 >= line.left
                        && line.right + 4 >= other.left
                    {
                        line.left = line.left.min(other.left);
                        line.right = line.right.max(other.right);
                        line.top = line.top.min(other.top);
                        found.remove(i);
                    } else {
                        i += 1;
                    }
                }
                found.push(line);
            }
            count = 0;
        }
    }
    found
}

pub(super) fn source_lines(image: &RgbaImage) -> Vec<Line> {
    // Wider CJK glyphs and inline Latin acronyms can leave large gaps between strokes.
    lines(image, 24)
        .into_iter()
        .filter(|s| s.bottom - s.top >= 5)
        .collect()
}

#[derive(Clone, Copy)]
struct Label {
    bounds: Line,
    bg: image::Rgba<u8>,
    peak: i32,
}

fn measure(image: &RgbaImage, line: Line, faint: bool, scale: u32) -> Option<Label> {
    let Line {
        mut left,
        mut right,
        mut top,
        mut bottom,
    } = line;
    let (w, h) = image.dimensions();
    if top < 2
        || bottom + 2 > h
        || left < 2
        || right + 2 > w
        || !(4 * scale..=14 * scale).contains(&(bottom - top))
        || right - left < 18 * scale
    {
        return None;
    }
    let bg = *image.get_pixel(right + 1, top - 1);
    let base = luma(&bg.0);
    let light_ink = base < 128;
    let direction = if light_ink { 1 } else { -1 };
    let threshold = if faint { 15 } else { 32 };
    let stroke = |x, y| {
        let p = image.get_pixel(x, y);
        p[0].abs_diff(p[1]) < 45 && (luma(&p.0) - base) * direction > threshold
    };
    while left < right && !(top..bottom).any(|y| stroke(left, y)) {
        left += 1;
    }
    while right > left && !(top..bottom).any(|y| stroke(right - 1, y)) {
        right -= 1;
    }
    if right - left < 18 * scale {
        return None;
    }
    let blank = |x, y| {
        let p = image.get_pixel(x, y);
        (0..3).all(|c| p[c].abs_diff(bg[c]) <= if faint { 12 } else { 22 })
    };
    // Include punctuation and ascenders that did not have enough edges.
    let ink_row = |y| (left..right).any(|x| !blank(x, y));
    while top > 1 && bottom - top < 14 * scale && ink_row(top - 1) {
        top -= 1;
    }
    while bottom < h - 1 && bottom - top < 14 * scale && ink_row(bottom) {
        bottom += 1;
    }
    let height = bottom - top;
    if !(6 * scale..=14 * scale).contains(&height) {
        return None;
    }
    let ink_col = |x| (top..bottom).any(|y| !blank(x, y));
    while left > 1 && left + 4 > line.left && ink_col(left - 1) {
        left -= 1;
    }
    while right < w - 1 && right < line.right + 4 && ink_col(right) {
        right += 1;
    }
    let width = right - left;
    let mut peak = 0;
    let mut ink = 0;
    for y in top..bottom {
        for x in left..right {
            let p = image.get_pixel(x, y);
            let d = (luma(&p.0) - base) * direction;
            if d < -24 || p[3] != 255 || p[0].abs_diff(p[2]) > 62 || p[1].abs_diff(p[0]) > 62 {
                return None;
            }
            if d > threshold + 4 {
                ink += 1;
            }
            peak = peak.max(d);
        }
    }
    let min_peak = if faint { 40 } else { 65 };
    if peak < min_peak || ink * 10 < width * height || ink * 2 > width * height {
        return None;
    }
    Some(Label {
        bounds: Line {
            left,
            right,
            top,
            bottom,
        },
        bg,
        peak,
    })
}

fn improve(image: &mut RgbaImage, label: Label, scale: u32) -> bool {
    let Label {
        bounds:
            Line {
                left,
                right,
                top,
                bottom,
            },
        bg,
        peak,
    } = label;
    let (w, h) = image.dimensions();
    let width = right - left;
    let height = bottom - top;
    let blank = |x, y| {
        let p = image.get_pixel(x, y);
        (0..3).all(|c| p[c].abs_diff(bg[c]) <= 22)
    };
    // Keep the original left edge and reserve a gutter before the next control.
    // Allow slightly narrower glyphs on long lines, without stretching whole cards.
    let max_percent = (1400 * scale / height).min(140);
    let dest = (100..=140)
        .rev()
        .step_by(5)
        .filter(|&p| p <= max_percent)
        .find_map(|percent| {
            let vertical = if percent == 100 {
                100
            } else {
                (percent + 10).min(max_percent)
            };
            let new_h = (height * vertical + 50) / 100;
            let new_w = (width * percent + 50) / 100;
            let y0 = top.saturating_sub((new_h - height) / 2);
            let x1 = left + new_w;
            let y1 = y0 + new_h;
            let margin = if new_w > width {
                (14 * scale).min(w - right)
            } else {
                1
            };
            if x1 + margin <= w
                && y0 > 0
                && y1 < h
                && (y0 - 1..=y1).all(|y| {
                    if y >= top && y < bottom {
                        blank(left - 1, y) && (right..x1 + margin).all(|x| blank(x, y))
                    } else {
                        (left - 1..x1 + margin).all(|x| blank(x, y))
                    }
                })
            {
                return Some((new_w, new_h, y0));
            }
            None
        });
    let Some((new_w, new_h, y0)) = dest else {
        return false;
    };
    let patch = imageops::crop_imm(image, left - 1, top - 1, width + 2, height + 2);
    let mut enlarged = imageops::resize(
        &*patch,
        new_w + 2,
        new_h + 2,
        imageops::FilterType::Lanczos3,
    );
    contrast(&mut enlarged, bg, peak, false);
    imageops::replace(image, &enlarged, (left - 1).into(), (y0 - 1).into());
    true
}

fn contrast(patch: &mut RgbaImage, bg: image::Rgba<u8>, peak: i32, reflowed: bool) {
    let base = luma(&bg.0);
    let gain = (if base < 128 { 245 - base } else { base - 12 }) as f32 / peak as f32;
    let (weight, max_gain, noise) = if reflowed && peak < 120 {
        (1.5, 6.0, (peak as f32 * 0.22).max(14.0))
    } else {
        (if reflowed { 1.6 } else { 1.35 }, 2.15, 28.0)
    };
    let gain = (gain * weight).clamp(1.25, max_gain);
    for p in patch.pixels_mut() {
        for c in 0..3 {
            let d = p[c] as f32 - bg[c] as f32;
            let boost = (d.abs() / noise).min(1.0);
            p[c] = (bg[c] as f32 + d * gain * boost).round() as u8;
        }
    }
}

// Bailian sometimes wraps one line into a full first row and a very short tail.
// Move the existing strokes across a word space, keeping punctuation and digits intact.
fn reflow(
    image: &mut RgbaImage,
    first: &Label,
    second: &Label,
    source: &[Line],
    scale: u32,
) -> bool {
    let (a, b) = (first.bounds, second.bounds);
    let (w1, w2) = (a.right - a.left, b.right - b.left);
    let (h1, h2) = (a.bottom - a.top, b.bottom - b.top);
    let height = h1.max(h2);
    if a.left.abs_diff(b.left) > 2 * scale
        || h1.abs_diff(h2) > 2 * scale
        || b.top < a.bottom + 2 * scale
        || b.top > a.bottom + height
        || w2 * 2 > w1
        || w2 < (3 * height).clamp(24 * scale, 36 * scale)
        || first.peak.abs_diff(second.peak) > 28
        || (0..3).any(|c| first.bg[c].abs_diff(second.bg[c]) > 8)
    {
        log::debug!(target: "echotype_image", "skip=pair_geometry heights={h1}/{h2} gap={}", b.top.saturating_sub(a.bottom));
        return false;
    }
    // A single, larger original text band must span this block. Never combine
    // two source rows (separate list items, table cells or controls).
    let mut bands = source
        .iter()
        .map(|s| s.scaled(scale))
        .filter(|s| s.top < b.bottom && s.bottom > a.top && s.left < a.right && s.right > a.left);
    let Some(src) = bands.next() else {
        log::debug!(target: "echotype_image", "skip=no_source_band");
        return false;
    };
    let source_height = src.bottom - src.top;
    // An input border can be grouped with the source label. Allow that inset
    // on the left, while still requiring both translated rows to align.
    let left_tolerance = if src.left < a.left && height <= 12 * scale {
        (source_height + 2 * scale).min(20 * scale)
    } else {
        height
    };
    if bands.next().is_some()
        || src.left.abs_diff(a.left) > left_tolerance
        || src.right - src.left < w1 / 2
        || source_height * 5 < height * 6
        || src.top + src.bottom < 2 * (a.bottom - 3 * scale)
        || src.top + src.bottom > 2 * (b.top + 3 * scale)
    {
        log::debug!(target: "echotype_image", "skip=source_alignment source_height={source_height} height={height} offset={}", src.left.abs_diff(a.left));
        return false;
    }

    let bg = first.bg;
    let tolerance = (first.peak.min(second.peak) / 4).clamp(12, 22) as u8;
    let blank = |x, y| (0..3).all(|c| image.get_pixel(x, y)[c].abs_diff(bg[c]) <= tolerance);
    let left = a.left.min(b.left);
    // Small placeholders often have only three pixels between words. Require
    // several such gaps and a matching original row before moving any text.
    let min_space = ((height * 3 + 5) / 10).clamp(3.max(2 * scale), 4 * scale);
    // Only split on uninterrupted vertical whitespace. Prefer equal line widths.
    let mut gap = 0;
    let mut best = None;
    let mut longest = w1;
    let mut gaps = 0;
    for x in a.left..a.right {
        if (a.top..a.bottom).all(|y| blank(x, y)) {
            gap += 1;
            continue;
        }
        if gap >= min_space {
            gaps += 1;
            let width = (x - gap - a.left).max(a.right - x + gap + w2);
            if width < longest {
                longest = width;
                best = Some((x - gap, x));
            }
        }
        gap = 0;
    }
    // Uncertain gaps in tiny gray labels must not split a word. We can still
    // enlarge both lines together without moving anything between them.
    let split = best.filter(|_| gaps >= 3 && longest * 5 <= w1 * 4);
    if split.is_none() {
        if height > 11 * scale || first.peak.max(second.peak) > 135 {
            log::debug!(target: "echotype_image", "skip=word_gaps gaps={gaps}");
            return false;
        }
        longest = w1;
    }

    // JPEG ringing next to a stroke can differ from the background by a few
    // levels. Allow sparse noise, but stop at a solid edge or a high contrast pixel.
    let clear_strip = |pixels: std::ops::Range<u32>, fixed: u32, horizontal: bool| {
        let mut budget = pixels.len() / 40;
        for pos in pixels {
            let p = if horizontal {
                image.get_pixel(pos, fixed)
            } else {
                image.get_pixel(fixed, pos)
            };
            let delta = (0..3).map(|c| p[c].abs_diff(bg[c])).max().unwrap();
            if delta > 16 {
                if delta > 28 || budget == 0 {
                    return false;
                }
                budget -= 1;
            }
        }
        true
    };
    let clear = (a.top..b.bottom).all(|y| {
        if (a.top..a.bottom).contains(&y) {
            clear_strip(left..a.left, y, true)
        } else if (b.top..b.bottom).contains(&y) {
            clear_strip(left..b.left, y, true) && clear_strip(b.right..a.right, y, true)
        } else {
            clear_strip(left..a.right, y, true)
        }
    });
    if !clear {
        log::debug!(target: "echotype_image", "skip=occupied");
        return false;
    }
    let clear_row = |y| clear_strip(left..a.right, y, true);
    let above = (a.top.saturating_sub(40)..a.top)
        .rev()
        .take_while(|&y| clear_row(y))
        .count() as u32;
    let below = (b.bottom..image.height().min(b.bottom + 40))
        .take_while(|&y| clear_row(y))
        .count() as u32;
    let inset = 2 * scale;
    if above < inset || below < inset {
        log::debug!(target: "echotype_image", "skip=boundary above={above} below={below}");
        return false;
    }
    let top = a.top - above + inset;
    let bottom = b.bottom + below - inset;
    let leading = (height / 3).max(3 * scale);
    let target = (height * 2).min(source_height.clamp(17 * scale, 20 * scale));
    let fit = (height + inset..=target).rev().find_map(|size| {
        for count in [1, 2] {
            let total = size * count + leading * (count - 1);
            if total > bottom - top {
                continue;
            }
            let y0 = ((a.top + b.bottom).saturating_sub(total) / 2).clamp(top, bottom - total);
            let y_min = a.top.min(y0);
            let y_max = b.bottom.max(y0 + total);
            let clear_col = |x| clear_strip(y_min..y_max, x, false);
            let natural = if count == 1 {
                let Some((end, start)) = split else { continue };
                w1 + (start - end) + w2
            } else {
                longest
            };
            let width = natural * size / height;
            let margin = 5 * scale;
            let extend = width.saturating_sub(a.right - left) + margin;
            let after = (a.right..image.width().min(a.right + extend))
                .take_while(|&x| clear_col(x))
                .count() as u32;
            let before = (left.saturating_sub(extend - after + margin)..left)
                .rev()
                .take_while(|&x| clear_col(x))
                .count() as u32;
            let x_min = left - before.saturating_sub(margin);
            let x_max = a.right + after.saturating_sub(margin);
            if width * 10 > (x_max - x_min) * 11 {
                continue;
            }
            let width = width.min(x_max - x_min);
            let x0 = left.min(x_max - width);
            return Some((count, natural, width, size, x0, y0));
        }
        None
    });
    let Some((count, natural, width, size, x0, y0)) = fit else {
        log::debug!(target: "echotype_image", "skip=no_space");
        return false;
    };
    let mut rows = RgbaImage::from_pixel(natural + 2, count * (height + 2), bg);
    let mut copy = |x, y, w, h, dx, dy| {
        let part = imageops::crop_imm(image, x, y, w, h);
        imageops::replace(&mut rows, &*part, dx, dy);
    };
    if count == 1 {
        copy(a.left, a.top, w1, h1, 1, 1);
        copy(b.left, b.top, w2, h2, (natural - w2 + 1).into(), 1);
    } else if let Some((end, start)) = split {
        copy(a.left, a.top, end - a.left, h1, 1, 1);
        copy(start, a.top, a.right - start, h1, 1, (height + 3).into());
        copy(
            b.left,
            b.top,
            w2,
            h2,
            (1 + a.right - end).into(),
            (height + 3).into(),
        );
    } else {
        copy(a.left, a.top, w1, h1, 1, 1);
        copy(b.left, b.top, w2, h2, 1, (height + 3).into());
    }
    for r in [a, b] {
        for y in r.top..r.bottom {
            for x in r.left..r.right {
                image.put_pixel(x, y, bg);
            }
        }
    }
    for i in 0..count {
        let row = imageops::crop_imm(&rows, 0, i * (height + 2), natural + 2, height + 2);
        let mut scaled =
            imageops::resize(&*row, width + 2, size + 2, imageops::FilterType::Lanczos3);
        contrast(&mut scaled, bg, first.peak.max(second.peak), true);
        let ink = imageops::crop_imm(&scaled, 1, 1, width, size);
        imageops::replace(image, &*ink, x0.into(), (y0 + i * (size + leading)).into());
    }
    log::debug!(target: "echotype_image", "layout rows={count} height={height}->{size} split={}", split.is_some());
    true
}

pub(super) fn for_display(image: &mut RgbaImage, source: &[Line], width: u32, height: u32) -> bool {
    // The canvas fits the response back into the selection. Allow for rounding
    // at both edges, including after the padding is cropped off.
    let (w, h) = image.dimensions();
    let scale = (w + width / 2) / width;
    let aligned = (1..=4).contains(&scale)
        && w.abs_diff(width * scale) <= 2
        && h.abs_diff(height * scale) <= 2;
    let changed = if aligned {
        enhance(image, source, scale)
    } else if w > width
        && h > height
        && (w as u64 * height as u64).abs_diff(h as u64 * width as u64) <= w.max(h) as u64
    {
        // A fractional enlargement has no common integer pixel grid.
        let mut display = imageops::resize(image, width, height, imageops::FilterType::CatmullRom);
        let changed = enhance(&mut display, source, 1);
        if changed {
            *image = display;
        }
        changed
    } else {
        enhance(image, &[], 1)
    };
    log::debug!(target: "echotype_image", "selection={width}x{height} response={w}x{h} aligned={aligned} source_rows={} changed={changed}", source.len());
    changed
}

fn enhance(image: &mut RgbaImage, source: &[Line], scale: u32) -> bool {
    if image.width() < 22 || image.height() < 10 {
        return false;
    }
    let mut changed = false;
    let rows = lines(image, 10 * scale);
    log::debug!(target: "echotype_image", "scale={scale} candidates={}", rows.len());
    let mut used = vec![false; rows.len()];
    for (i, &row) in rows.iter().enumerate() {
        if used[i] {
            continue;
        }
        let label = measure(image, row, false, scale);
        if !source.is_empty() && row.right - row.left >= 90 * scale {
            let next = rows
                .iter()
                .enumerate()
                .skip(i + 1)
                .take_while(|(_, r)| r.bottom <= row.bottom + 28 * scale)
                .find(|(j, r)| {
                    !used[*j]
                        && r.top > row.bottom
                        && r.left.abs_diff(row.left) <= 3 * scale
                        && r.bottom - r.top >= 4 * scale
                        && r.right - r.left >= 24 * scale
                });
            if let Some((j, &other)) = next {
                // Lower the contrast threshold only for a source-confirmed pair.
                let first = label.or_else(|| measure(image, row, true, scale));
                let tail = measure(image, other, false, scale)
                    .or_else(|| measure(image, other, true, scale));
                if first
                    .zip(tail)
                    .is_some_and(|(a, b)| reflow(image, &a, &b, source, scale))
                {
                    used[j] = true;
                    changed = true;
                    continue;
                }
                log::debug!(target: "echotype_image", "pair skipped first={}x{} tail={}x{} measured={}/{}",
                    row.right-row.left, row.bottom-row.top, other.right-other.left, other.bottom-other.top,
                    first.is_some(), tail.is_some());
            }
        }
        if let Some(label) = label {
            changed |= improve(image, label, scale);
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::super::{
        build_synthetic_test_image, compute_padding, encode_png, restore_translated_image,
    };
    use super::*;
    use image::Rgba;

    fn strokes(img: &mut RgbaImage, top: u32, height: u32, words: u32, spacing: u32) {
        for word in 0..words {
            let left = 20 + word * spacing;
            for y in top..top + height {
                for x in (left..left + 30).step_by(4) {
                    img.put_pixel(x, y, Rgba([193, 193, 193, 255]));
                    img.put_pixel(x + 1, y, Rgba([193, 193, 193, 255]));
                }
            }
        }
    }

    #[test]
    fn faint_placeholder_uses_available_space_without_touching_controls() {
        let blank = RgbaImage::from_pixel(260, 44, Rgba([32, 32, 32, 255]));
        let mut src = blank.clone();
        strokes(&mut src, 13, 17, 6, 36);
        let source = source_lines(&src);
        assert_eq!(source.len(), 1);
        for level in [82, 132] {
            let mut field = blank.clone();
            // Three-pixel spaces in a small, two-line placeholder.
            strokes(&mut field, 9, 10, 5, 33);
            strokes(&mut field, 24, 10, 2, 36);
            for p in field.pixels_mut().filter(|p| p[0] == 193) {
                *p = Rgba([level, level, level, 255]);
            }
            for y in 0..44 {
                field.put_pixel(195, y, Rgba([50, 170, 235, 255]));
            }
            let mut out = field.clone();
            assert!(enhance(&mut out, &source, 1));
            assert!(out.pixels().any(|p| p[0] > 210));
            let rows = lines(&out, 10);
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|r| r.bottom - r.top >= 14));
            assert!(rows[0].left < 20, "use the free space to the left");
            assert!(out
                .enumerate_pixels()
                .all(|(x, y, p)| ((5..190).contains(&x) && (2..42).contains(&y))
                    || field.get_pixel(x, y) == p));
            if level == 82 {
                assert!(!enhance(&mut field, &[], 1));
            }
        }
    }

    #[test]
    fn balances_a_wrapped_caption_without_touching_its_neighbours() {
        let mut original = RgbaImage::from_pixel(256, 52, Rgba([36, 36, 36, 255]));
        strokes(&mut original, 15, 20, 6, 36);
        let source = source_lines(&original);
        assert_eq!(source.len(), 1);
        for light in [false, true] {
            let mut translated = RgbaImage::from_pixel(256, 52, Rgba([36, 36, 36, 255]));
            strokes(&mut translated, 10, 12, 6, 36);
            strokes(&mut translated, 28, 12, 2, 36);
            if light {
                imageops::invert(&mut translated);
            }
            for y in 0..52 {
                translated.put_pixel(244, y, Rgba([60, 130, 230, 255]));
                translated.put_pixel(14, y, Rgba([45, 196, 102, 255]));
            }
            let bytes = encode_png(&translated).unwrap();
            let meta = compute_padding(256, 52).unwrap();
            let result = restore_translated_image(bytes, &meta, Some(&source)).unwrap();
            let out = image::load_from_memory(&result.bytes).unwrap().into_rgba8();
            let rows = lines(&out, 10);
            assert_eq!(rows.len(), 2);
            assert!(rows[0].bottom - rows[0].top > 14);
            assert_eq!(rows[0].bottom - rows[0].top, rows[1].bottom - rows[1].top);
            assert!(rows[0].right.abs_diff(rows[1].right) <= 2);
            assert!(rows[0].bottom + 2 < rows[1].top);
            assert!(out
                .enumerate_pixels()
                .all(|(x, y, p)| ((20..239).contains(&x) && (2..50).contains(&y))
                    || translated.get_pixel(x, y) == p));
        }
    }

    #[test]
    fn wrapped_label_ignores_isolated_noise_but_stops_at_a_border() {
        let mut original = RgbaImage::from_pixel(300, 77, Rgba([32, 32, 32, 255]));
        strokes(&mut original, 29, 17, 6, 36);
        let mut source = source_lines(&original);
        source[0].left = 4;
        let mut translated = RgbaImage::from_pixel(300, 77, Rgba([32, 32, 32, 255]));
        strokes(&mut translated, 25, 10, 5, 33);
        strokes(&mut translated, 40, 10, 2, 36);
        let mut canvas = imageops::resize(&translated, 600, 154, imageops::FilterType::Nearest);
        // A dot from the edge of a glyph and an input border.
        canvas.put_pixel(110, 49, Rgba([52, 52, 52, 255]));
        for x in 0..600 {
            canvas.put_pixel(x, 32, Rgba([55, 55, 55, 255]));
            canvas.put_pixel(x, 116, Rgba([55, 55, 55, 255]));
        }
        let mut out = canvas.clone();
        assert!(for_display(&mut out, &source, 300, 77));
        let rows = lines(&out, 20);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.bottom - r.top >= 30));
        assert!(out
            .enumerate_pixels()
            .all(|(x, y, p)| (33..116).contains(&y) || canvas.get_pixel(x, y) == p));
        // A divider between the rows rules out moving text across it.
        for x in 0..600 {
            canvas.put_pixel(x, 74, Rgba([55, 55, 55, 255]));
        }
        let mut baseline = canvas.clone();
        enhance(&mut baseline, &[], 2);
        for_display(&mut canvas, &source, 300, 77);
        assert!(canvas == baseline);
    }

    #[test]
    fn doubled_cloud_image_uses_display_height_and_source_coordinates() {
        let mut original = RgbaImage::from_pixel(256, 52, Rgba([36, 36, 36, 255]));
        strokes(&mut original, 16, 17, 6, 36);
        let mut source = source_lines(&original);
        source[0].left = 5;
        let mut translated = RgbaImage::from_pixel(256, 52, Rgba([36, 36, 36, 255]));
        strokes(&mut translated, 12, 10, 5, 33);
        strokes(&mut translated, 27, 10, 2, 36);
        let meta = compute_padding(256, 52).unwrap();
        for (w, h) in [(512, 104), (511, 104), (513, 104), (512, 105), (510, 102)] {
            let doubled = imageops::resize(&translated, w, h, imageops::FilterType::Nearest);
            let bytes = encode_png(&doubled).unwrap();
            let off = restore_translated_image(bytes.clone(), &meta, None).unwrap();
            assert_eq!(off.bytes, bytes);
            let out = restore_translated_image(bytes, &meta, Some(&source)).unwrap();
            let out = image::load_from_memory(&out.bytes).unwrap().into_rgba8();
            assert_eq!(out.dimensions(), doubled.dimensions());
            let rows = lines(&out, 20);
            assert_eq!(rows.len(), 2, "{w}x{h}");
            assert!(
                rows.iter().all(|r| r.bottom - r.top >= 30),
                "{w}x{h}: {rows:?}"
            );
            assert!(
                rows[1].right > 200,
                "move words into the available second row"
            );
        }
    }

    #[test]
    fn scaled_small_field_keeps_its_word_order_when_gaps_are_unclear() {
        let mut src = RgbaImage::from_pixel(280, 46, Rgba([32, 32, 32, 255]));
        strokes(&mut src, 14, 17, 6, 36);
        let mut img = RgbaImage::from_pixel(280, 46, Rgba([32, 32, 32, 255]));
        strokes(&mut img, 10, 10, 5, 32);
        // Thin the stems without introducing any word-sized vertical gaps.
        for x in (20..178).step_by(4) {
            img.put_pixel(x, 13, Rgba([32, 32, 32, 255]));
        }
        strokes(&mut img, 25, 10, 2, 36);
        for p in img.pixels_mut().filter(|p| p[0] == 193) {
            *p = Rgba([125, 125, 125, 255]);
        }
        let source = source_lines(&src);
        for (w, h) in [(280, 46), (420, 69)] {
            let mut out = imageops::resize(&img, w, h, imageops::FilterType::Nearest);
            assert!(for_display(&mut out, &source, 280, 46));
            let rows = lines(&out, 10);
            assert_eq!(rows.len(), 2);
            assert!(rows[0].right > rows[1].right + 65);
            assert!(rows.iter().all(|r| r.bottom - r.top >= 14));
        }
    }

    #[test]
    fn wide_short_selection_joins_both_rows_and_clears_the_old_tail() {
        let blank = RgbaImage::from_pixel(440, 32, Rgba([32, 32, 32, 255]));
        let mut original = blank.clone();
        strokes(&mut original, 7, 17, 6, 36);
        let mut image = blank.clone();
        strokes(&mut image, 3, 10, 5, 33);
        strokes(&mut image, 18, 10, 2, 36);
        assert!(enhance(&mut image, &source_lines(&original), 1));
        let rows = lines(&image, 10);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].right > 380);
        assert!(rows[0].bottom - rows[0].top >= 16);
        assert!((25..32).all(|y| image
            .rows()
            .nth(y)
            .unwrap()
            .eq(blank.rows().nth(y).unwrap())));
    }

    #[test]
    fn unrelated_rows_and_unsafe_breaks_keep_the_existing_renderer() {
        let blank = RgbaImage::from_pixel(256, 52, Rgba([36, 36, 36, 255]));
        let mut original = blank.clone();
        strokes(&mut original, 15, 20, 6, 36);
        for case in [
            "single",
            "list",
            "divider",
            "no spaces",
            "balanced",
            "different size",
        ] {
            let mut img = blank.clone();
            strokes(
                &mut img,
                10,
                12,
                6,
                if case == "no spaces" { 32 } else { 36 },
            );
            if case != "single" {
                strokes(&mut img, 28, 12, if case == "balanced" { 5 } else { 2 }, 36);
            }
            if case == "divider" {
                for x in 20..230 {
                    img.put_pixel(x, 25, Rgba([60, 130, 230, 255]));
                }
            }
            let source = source_lines(if case == "list" { &img } else { &original });
            let mut meta = compute_padding(256, 52).unwrap();
            if case == "different size" {
                meta = compute_padding(512, 104).unwrap();
            }
            let bytes = encode_png(&img).unwrap();
            let old = restore_translated_image(bytes.clone(), &meta, Some(&[])).unwrap();
            let new = restore_translated_image(bytes, &meta, Some(&source)).unwrap();
            assert!(old.bytes == new.bytes, "{case}");
        }
    }

    fn label(dark: bool) -> RgbaImage {
        let small = imageops::resize(
            &build_synthetic_test_image(),
            60,
            20,
            imageops::FilterType::Triangle,
        );
        let mut out = RgbaImage::from_pixel(120, 30, Rgba([255, 255, 255, 255]));
        imageops::replace(&mut out, &small, 14, 5);
        if dark {
            imageops::invert(&mut out);
        }
        for y in 7..23 {
            for x in 2..18 {
                out.put_pixel(x, y, Rgba([45, 196, 102, 255]));
            }
        }
        out
    }

    #[test]
    fn enlarges_small_strokes_on_both_themes_without_moving_icon() {
        for dark in [true, false] {
            let src = label(dark);
            let mut dst = src.clone();
            assert!(enhance(&mut dst, &[], 1));
            assert_eq!(dst.dimensions(), src.dimensions());
            for (x, y, p) in src.enumerate_pixels() {
                if x <= 20 || x >= 95 {
                    assert_eq!(dst.get_pixel(x, y), p);
                }
            }
            assert!((70..90).any(|x| (5..25).any(|y| dst.get_pixel(x, y) != src.get_pixel(x, y))));
        }
    }

    #[test]
    fn respects_adjacent_control_and_preserves_larger_type() {
        let mut bordered = label(true);
        for y in 0..bordered.height() {
            bordered.put_pixel(72, y, Rgba([60, 130, 230, 255]));
        }
        let original = bordered.clone();
        enhance(&mut bordered, &[], 1);
        assert!(bordered
            .enumerate_pixels()
            .all(|(x, y, p)| x < 70 || original.get_pixel(x, y) == p));
        let mut large = build_synthetic_test_image();
        assert!(!enhance(&mut large, &[], 1));
        assert_eq!(large, build_synthetic_test_image());
    }

    #[test]
    fn disabled_returns_exact_bytes_and_padding_is_removed_before_enhancement() {
        let src = label(true);
        let bytes = encode_png(&src).unwrap();
        let meta = compute_padding(src.width(), src.height()).unwrap();
        let original = restore_translated_image(bytes.clone(), &meta, None).unwrap();
        assert_eq!(original.bytes, bytes);
        let mut strip = RgbaImage::from_pixel(420, 30, *src.get_pixel(0, 0));
        imageops::replace(&mut strip, &src, 0, 0);
        let (padded, meta) = super::super::prepare_padded_png(&strip).unwrap();
        let restored = restore_translated_image(padded, &meta, Some(&[])).unwrap();
        let out = image::load_from_memory(&restored.bytes)
            .unwrap()
            .into_rgba8();
        assert_eq!(out.dimensions(), strip.dimensions());
        assert!(out != strip);
    }
}
