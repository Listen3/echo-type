import type { Rect, TextLine } from "./render";
import { menuIcons } from "./menuIcons.ts";

export interface Recognition {
  text: string;
  rect: Rect;
  centers: number[];
  confidence: number;
}

// Detector boxes include surrounding whitespace. Find the band of ink that
// crosses the center, so an adjacent line doesn't set the font or get erased.
function inkBounds(ctx: CanvasRenderingContext2D, box: Rect) {
  // Include ascenders and descenders just outside a tight detector box.
  const x = Math.max(0, box.x - 2), y = Math.max(0, box.y - 3);
  const w = Math.min(ctx.canvas.width, box.x + box.width + 2) - x;
  const h = Math.min(ctx.canvas.height, box.y + box.height + 3) - y;
  const { data } = ctx.getImageData(x, y, w, h);
  // Keep background samples inside the original box. The extra rows
  // may already be outside a selected menu item's highlight.
  const first = (box.y - y) * w, last = first + (box.height - 1) * w;
  const sample = [first, first + w - 1, last, last + w - 1, first + (w >> 1)];
  const bg = [0, 1, 2].map(c => sample.map(i => data[4 * i + c]).sort((a, b) => a - b)[2]);
  const start = new Int32Array(h).fill(w), end = new Int32Array(h);
  for (let j = 0, i = 0; j < h; j++) {
    for (let k = 0; k < w; k++, i += 4) {
      if (Math.abs(data[i] - bg[0]) < 3 && Math.abs(data[i + 1] - bg[1]) < 3 &&
          Math.abs(data[i + 2] - bg[2]) < 3) continue;
      start[j] = Math.min(start[j], k);
      end[j] = k + 1;
    }
  }
  let top = box.y - y + (box.height >> 1), bottom = top;
  while (top > 0 && end[top - 1]) top--;
  while (bottom < h && end[bottom]) bottom++;
  if (bottom - top < box.height * 0.35) return box;
  let left = w, right = 0;
  for (let j = top; j < bottom; j++) {
    left = Math.min(left, start[j]);
    right = Math.max(right, end[j]);
  }
  return { x: x + left, y: y + top, width: right - left, height: bottom - top };
}

// A thin horizontal rule between aligned labels is a row boundary. Look
// just beyond both sides of the ink so a glyph stroke won't qualify.
function separatorAbove(ctx: CanvasRenderingContext2D, rect: Rect) {
  const x = Math.max(0, rect.x - 5), y = Math.max(0, rect.y - Math.ceil(rect.height * 1.5) - 2);
  const width = Math.min(ctx.canvas.width - x, rect.width + 10, 128);
  const height = Math.min(ctx.canvas.height, rect.y + 4) - y;
  if (width < 35 || height < 5) return false;
  const { data } = ctx.getImageData(x, y, width, height);
  const stride = width * 4;
  for (let row = 2; row < height - 2; row++) {
    let hits = 0;
    for (let i = row * stride + 1; i < (row + 1) * stride; i += 4) {
      if (Math.abs(data[i] - data[i - 2 * stride]) > 16 && Math.abs(data[i] - data[i + 2 * stride]) > 16) hits++;
    }
    if (hits > width * 0.83) return true;
  }
  return false;
}

const marker = /^(?:[•·●▪◦]|[-–—]\s|[（(]?\d{1,3}[.．、)）](?!\d))\s*(?=\p{L})/u;

function ranges(row: Recognition, iconStart?: number) {
  const { text, centers, rect } = row;
  const item = text.match(marker)?.[0];
  let from = item?.length ?? 0, to = text.length;
  const icon = text.match(/^[□←→✓✔\s]+/u);
  if (iconStart !== undefined) {
    from = iconStart;
    if (text.endsWith(">")) to--;
  } else if (icon) from = icon[0].length;
  const arrow = text.search(/[→←]/u);
  if (arrow > from && to - arrow <= 2 && centers[arrow] - centers[arrow - 1] > rect.height) to = arrow;

  const spans = [];
  // Within a menu item the path is one label, even at large zoom.
  for (let i = from + 1; iconStart === undefined && i < to - 1; i++) {
    if (text[i] === ">" && Math.min(centers[i] - centers[i - 1], centers[i + 1] - centers[i]) > rect.height) {
      spans.push({ from, to: i, item: false });
      from = i + 1;
    }
  }
  spans.push({ from, to, item: !!item || (from > 0 && /^\s/.test(text)) });
  return spans;
}

// Use the model's CTC positions for word boundaries. The first word's
// width also tells the paragraph grouper whether it could have fit above.
export function textLines(image: HTMLCanvasElement, rows: Recognition[]): TextLine[] {
  const ctx = image.getContext("2d")!;
  const lines: TextLine[] = [];
  const menus = menuIcons(ctx, rows);
  // A square toolbar icon can score highly as a single ideograph. Only
  // suppress those outliers on pages otherwise made up of Latin phrases.
  const latinPage = rows.filter(r => /[a-z]{3,}/i.test(r.text)).length >= 3 &&
    !rows.some(r => /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]{2}/u.test(r.text));
  for (const [index, row] of rows.entries()) {
    const { rect: box, text, centers } = row;
    const menu = menus[index];
    if (!menu && text.trim().length <= 2 && menus.some(m => m &&
        Math.abs(m.icon.y + m.icon.height / 2 - box.y - box.height / 2) < box.height * 0.55 &&
        centers[0] >= m.icon.x - box.height * 0.3 && centers[0] < m.start)) continue;
    const edge = (i: number) => Math.round((centers[i - 1] + centers[i]) / 2);
    for (const { from, to, item } of ranges(row, menu?.from)) {
      const content = text.slice(from, to).trim();
      if (!/\p{L}|\d+[)）]/u.test(content) || /^[a-zA-Z]$/.test(content)) continue;
      if (latinPage && /^\p{Script=Han}$/u.test(content) && !rows.some(r =>
          /^\p{Script=Han}$/u.test(r.text) && Math.abs(r.rect.x - box.x) < 0.4 * box.height &&
          Math.abs(r.rect.y - box.y) > box.height && Math.abs(r.rect.y - box.y) < 3 * box.height)) continue;
      // Leading spaces can stand for an icon, with the first glyph far
      // beyond it. Start in the gap, not on the first letter's stem.
      let start = from ? edge(from) : box.x;
      if (menu && from === menu.from) start = menu.start;
      else if (from && !item) start = Math.min(start, Math.floor(centers[from] - box.height * 0.46));
      const end = to < text.length ? edge(to) : box.x + box.width;
      if (end <= start || start >= image.width) continue;
      const rect = inkBounds(ctx, { ...box, x: start, width: end - start });
      const right = rect.x + rect.width;
      let x = rect.x;
      const glyphs = [];
      for (const match of text.slice(from, to).matchAll(/[a-zA-Z0-9]+|\S/gu)) {
        const i = from + match.index! + match[0].length;
        const stop = i < to ? Math.min(edge(i), right) : right;
        if (stop > x) {
          glyphs.push({ text: match[0], rect: { ...rect, x, width: stop - x } });
          x = stop;
        }
      }
      if (glyphs.length) lines.push({ text: content, rect, glyphs, words: glyphs.map(g => g.rect),
        startsList: item, icon: menu?.icon,
        nearRightEdge: image.width - right <= 2.5 * rect.height,
        separatorBefore: lines.length > 0 && !item && !menu && separatorAbove(ctx, rect) });
    }
  }
  return lines;
}
