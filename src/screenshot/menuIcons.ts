import type { Rect } from "./render";
import type { Recognition } from "./textLines";

interface IconLabel {
  icon: Rect;
  start: number;
  from: number;
  strong: boolean;
  isolated: boolean;
}

// Group columns with vertical contrast. A control's uniform background and
// the padding between a pictogram and its label have very little contrast.
function inkRuns({ data, width }: ImageData, gap: number) {
  const runs: { left: number; end: number; contrast: number }[] = [];
  for (let i = 0; i < width; i++) {
    let low = 255, high = 0;
    for (let k = i * 4; k < data.length; k += width * 4) {
      const light = (data[k] + 2 * data[k + 1] + data[k + 2]) / 4;
      low = Math.min(low, light);
      high = Math.max(high, light);
    }
    if (high - low < 22) continue;
    const last = runs[runs.length - 1];
    if (!last || i - last.end >= gap) runs.push({ left: i, end: i + 1, contrast: high - low });
    else {
      last.end = i + 1;
      last.contrast = Math.max(last.contrast, high - low);
    }
  }
  return runs;
}

// OCR can include the icon in the label, give it its own box or skip it.
// Look on both sides of the first character for an icon-sized ink run.
function candidate(ctx: CanvasRenderingContext2D, row: Recognition): IconLabel | undefined {
  const { text, rect, centers } = row;
  if (text.trim().length < 2 || !/\p{L}/u.test(text) || /^\d+[.)、]/.test(text)) return;
  const h = rect.height;
  const x = Math.max(0, Math.floor(centers[0] - 2.6 * h));
  const y = rect.y + Math.round(0.07 * h);
  const w = Math.min(ctx.canvas.width - x, 5 * h);
  if (w < 1) return;
  const image = ctx.getImageData(x, y, w, Math.round(0.86 * h));
  // The detector box includes vertical padding. A compact, repeated icon
  // column can have a gap of just one sixth of that padded height.
  const runs = inkRuns(image, Math.max(3, Math.round(h / 6)));
  for (let i = 1; i < runs.length; i++) {
    const { left, end, contrast } = runs[i - 1];
    const label = x + runs[i].left;
    const width = end - left, gap = label - x - end;
    if (width < h * 0.22 || width > h * 1.25 || gap > 1.65 * h) continue;
    const cut = Math.floor(label - gap / 2);
    let from = 0;
    while (from < text.length && (centers[from] < cut || /\s/u.test(text[from]))) from++;
    if (from === text.length || text.slice(0, from).trim().length > 1 ||
        centers[from] < label - 0.12 * h || centers[from] > label + 0.98 * h) continue;

    // A real single-letter prefix such as "C language" or "用 Python"
    // can also precede a wide monospace space. Check the subsequent pitch.
    const advance = (centers[text.length - 1] - centers[from]) / Math.max(1, text.length - from - 1);
    const wideGap = gap > h * 0.45;
    const spaced = wideGap && (from < 2 || gap > 1.4 * advance);
    // A colored word after a single letter and a normal space needs an
    // independently detected icon in the same column.
    const distinct = Math.abs(contrast - runs[i].contrast) > 42 && (from < 2 || wideGap);
    const strong = !from || /^[\s□←→✓✔]/u.test(text) || distinct || spaced;

    const { data, height } = image;
    const bg = data[(runs[i].left - 1) * 4 + 1];
    let top = height, bottom = 0;
    for (let col = left; col < end; col++) {
      for (let j = 0; j < height; j++) {
        if (Math.abs(data[(j * w + col) * 4 + 1] - bg) < 22) continue;
        top = Math.min(top, j);
        bottom = Math.max(bottom, j + 1);
      }
    }
    if (bottom - top < 0.2 * h) continue;
    const icon = { x: x + left, y: y + top, width, height: bottom - top };
    return { icon, start: cut, from, strong, isolated: strong && wideGap && width <= h };
  }
}

// A narrower gap needs a second aligned icon in the same menu or toolbar.
export function menuIcons(ctx: CanvasRenderingContext2D, rows: Recognition[]) {
  const candidates = rows.map(row => {
    const label = candidate(ctx, row);
    if (!label) return;
    // A word at the end of the left column can look like an icon beside
    // the right column. Keep it attached to its own text box.
    const { x, y, width, height } = label.icon;
    const cx = x + width / 2, cy = y + height / 2;
    if (rows.some(other => other !== row && other.text.trim().length > 2 &&
        other.rect.x <= cx && cx < other.rect.x + other.rect.width &&
        other.rect.y <= cy && cy < other.rect.y + other.rect.height)) return;
    return label;
  });
  return candidates.map((a, i) => {
    if (!a || a.isolated) return a;
    const h = rows[i].rect.height;
    const aligned = candidates.some((b, j) => {
      if (!b || i === j || !(a.strong || b.strong)) return false;
      const dy = Math.abs(a.icon.y - b.icon.y);
      if (dy > 4.2 * h || Math.abs(a.icon.height - b.icon.height) > 0.42 * h) return false;
      return (Math.abs(a.start - b.start) < 0.46 * h && Math.abs(a.icon.x - b.icon.x) < 0.32 * h) ||
        (dy < 0.35 * h && Math.abs(a.icon.x - b.icon.x) > 1.5 * h);
    });
    return aligned ? a : undefined;
  });
}
