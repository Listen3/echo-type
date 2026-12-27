import { lineUnits, wrapLines } from "./wrap.ts";

export interface Rect { x: number; y: number; width: number; height: number }
export interface Glyph { text: string; rect: Rect }
export interface TextLine {
  text: string;
  rect: Rect;
  words: Rect[];
  glyphs: Glyph[];
  startsList?: boolean;
  icon?: Rect;
  separatorBefore?: boolean;
  nearRightEdge?: boolean;
}
export interface TextBlock extends TextLine { lines?: TextLine[] }
type RGB = [number, number, number];

export function makeCanvas(width: number, height: number) {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (!context) throw new Error("无法创建截图画布");
  return [canvas, context] as const;
}

function detectImageMime(bytes: ArrayBuffer): string {
  const view = new Uint8Array(bytes);
  if (view.length >= 4 && view[0] === 0x89 && view[1] === 0x50 && view[2] === 0x4e && view[3] === 0x47) {
    return "image/png";
  }
  if (view.length >= 3 && view[0] === 0xff && view[1] === 0xd8 && view[2] === 0xff) {
    return "image/jpeg";
  }
  if (
    view.length >= 12 &&
    view[0] === 0x52 && view[1] === 0x49 && view[2] === 0x46 && view[3] === 0x46 &&
    view[8] === 0x57 && view[9] === 0x45 && view[10] === 0x42 && view[11] === 0x50
  ) {
    return "image/webp";
  }
  return "image/png";
}

export async function decodeScreenshot(bytes: ArrayBuffer) {
  const url = URL.createObjectURL(new Blob([bytes], { type: detectImageMime(bytes) }));
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    if (image.naturalWidth * image.naturalHeight > 24_000_000) throw new Error("截图过大，请缩小选区");
    const [canvas, context] = makeCanvas(image.naturalWidth, image.naturalHeight);
    context.drawImage(image, 0, 0);
    return canvas;
  } finally {
    URL.revokeObjectURL(url);
  }
}

function pixel(image: ImageData, x: number, y: number): RGB {
  x = Math.max(0, Math.min(image.width - 1, x));
  y = Math.max(0, Math.min(image.height - 1, y));
  const i = (y * image.width + x) * 4;
  return [image.data[i], image.data[i + 1], image.data[i + 2]];
}

function difference(a: RGB, b: RGB) {
  return Math.max(Math.abs(a[0] - b[0]), Math.abs(a[1] - b[1]), Math.abs(a[2] - b[2]));
}

function median(colors: RGB[]): RGB {
  const channel = (index: number) => percentile(colors.map((color) => color[index]), 0.5);
  return [channel(0), channel(1), channel(2)];
}

function percentile(values: number[], fraction: number) {
  return values.sort((a, b) => a - b)[Math.min(values.length - 1, Math.floor(values.length * fraction))];
}

function styleFor(image: ImageData, block: TextBlock) {
  const word = block.words[0];
  const background = median([
    pixel(image, word.x, word.y - 2),
    pixel(image, word.x + word.width - 1, word.y - 2),
    pixel(image, word.x - 2, word.y + Math.floor(word.height / 2)),
    pixel(image, word.x, word.y + word.height + 1),
    pixel(image, word.x + word.width - 1, word.y + word.height + 1),
  ]);
  let ink: RGB = background[0] + background[1] + background[2] > 382 ? [20, 20, 20] : [245, 245, 245];
  const histogram = new Map<number, { count: number; color: RGB }>();
  let inkPixels = 0;
  let faint = 12;
  let strokes = 0;
  let sampled = 0;
  for (const box of block.words) {
    for (let y = box.y; y < box.y + box.height; y++) {
      let inStroke = false;
      for (let x = box.x; x < box.x + box.width; x++) {
        const color = pixel(image, x, y);
        sampled++;
        const contrast = difference(color, background);
        if (contrast < 45) {
          // Keep a faint stroke sample for muted labels. It must not change
          // the stroke density or color histogram of ordinary text.
          if (!inkPixels && contrast > faint) {
            faint = contrast;
            ink = color;
          }
          inStroke = false;
          continue;
        }
        if (!inStroke) strokes++;
        inStroke = true;
        inkPixels++;
        const key = ((color[0] >> 4) << 8) + ((color[1] >> 4) << 4) + (color[2] >> 4);
        const entry = histogram.get(key);
        if (entry) entry.count++;
        else histogram.set(key, { count: 1, color });
      }
    }
  }
  // A ClearType fringe can outnumber the full strokes. Among the frequent
  // colors choose the one with the strongest contrast across all channels.
  const colors = [...histogram.values()];
  const peak = Math.max(...colors.map(entry => entry.count));
  let score = 0;
  for (const entry of colors) {
    if (entry.count * 3 < peak) continue;
    const contrast = entry.color.reduce((sum, c, i) => sum + Math.abs(c - background[i]), 0);
    if (contrast > score) {
      ink = entry.color;
      score = contrast;
    }
  }
  const letters = block.glyphs.filter(({ text }) => /\p{L}/u.test(text));
  // Density alone confuses large bold headings with small regular text.
  // For Latin text measure the average width of horizontal runs of ink.
  const latin = letters.length >= 4 && letters.every(({ text }) => /[a-z]/i.test(text));
  const typicalHeight = letters.length
    ? percentile(letters.map(({ rect }) => rect.height), latin ? 0.8 : 0.5) : block.rect.height;
  const runWidth = inkPixels / Math.max(1, strokes);
  const bold = latin ? runWidth > typicalHeight * 0.23 + 1.55
    : typicalHeight >= 16 && letters.filter(g => /\p{Script=Han}/u.test(g.text)).length >= 4
      ? runWidth > typicalHeight * 0.21 + 1.5
      : inkPixels / Math.max(1, sampled) > Math.max(0.4, 0.56 - Math.max(0, typicalHeight - 9) * 0.04);
  return { background, ink, weight: bold ? 650 : 400 };
}

function mix(from: RGB, to: RGB, fraction: number): RGB {
  return from.map((value, i) => value + (to[i] - value) * fraction) as RGB;
}

// Lift weak contrast for painting only. Keep the sampled ink for erasure.
function labelInk({ background, ink }: ReturnType<typeof styleFor>): RGB {
  const luma = ([r, g, b]: RGB) => (r + 2 * g + b) / 4;
  const bg = luma(background);
  const light = bg < 128;
  const minimum = light ? 110 : Math.min(bg, 138);
  // Keep saturated links and normal text. Blend toward white or black so
  // muted colored labels never overshoot an individual RGB channel.
  if (difference(ink, background) >= minimum) return ink;
  const end = light ? 255 : 0;
  const target = light ? bg + minimum : bg - minimum;
  const fg = luma(ink);
  return mix(ink, [end, end, end], (target - fg) / (end - fg));
}

function matchesInk(color: RGB, fill: RGB, ink: RGB, delta: number) {
  const opacity = Math.min(1, delta / Math.max(1, difference(ink, fill)));
  return difference(color, mix(fill, ink, opacity)) <= 29;
}

// A colored link's underline is sometimes just below the OCR box. Include it
// in the repair and the layout, but leave longer rules and borders alone.
function includeUnderline(source: ImageData, box: Rect): Rect {
  const { x, y, width, height } = box;
  for (let row = y + height; row < Math.min(source.height, y + height + 5); row++) {
    for (let col = x; col < x + width; col++) {
      const color = pixel(source, col, row);
      if (Math.max(...color) - Math.min(...color) <= 35) continue;
      const start = col;
      while (col + 1 < x + width && difference(pixel(source, col + 1, row), color) < 10) col++;
      if (col - start < height || difference(pixel(source, start - 4, row), color) < 10 ||
          difference(pixel(source, col + 4, row), color) < 10) continue;
      // Inline links can have a different color from the rest of the line.
      // Only erase a rule if the text directly above has matching strokes.
      for (let i = start; i <= col; i++) {
        if (difference(pixel(source, i, y + Math.floor(height / 2)), color) < 30) {
          return { ...box, height: row - y + 1 };
        }
      }
    }
  }
  return box;
}

const maxRepairRadius = 5;

function restoreBackground(source: ImageData, context: CanvasRenderingContext2D, box: Rect, glyphs: Glyph[],
  { background, ink }: ReturnType<typeof styleFor>) {
  // In tight paragraphs padded samples can fall on neighboring text. A clean
  // perimeter lets us erase just the OCR box without touching nearby controls.
  const clearSides = isBlank(source, background, box.x - 1, box.y, 1, box.height, 1) &&
    isBlank(source, background, box.x + box.width, box.y, 1, box.height, 1);
  const clearAbove = isBlank(source, background, box.x, box.y - 1, box.width, 1, 1);
  const clearBelow = isBlank(source, background, box.x, box.y + box.height, box.width, 1, 1);
  if (clearSides && clearAbove && clearBelow) {
    context.fillStyle = `rgb(${background.join(" ")})`;
    context.fillRect(box.x, box.y, box.width, box.height);
    return;
  }
  const radius = Math.min(maxRepairRadius, Math.max(3, Math.ceil(box.height / 6)));
  const padding = radius + 2;
  const left = Math.max(0, box.x - padding);
  const top = Math.max(0, box.y - padding);
  const width = Math.min(source.width, box.x + box.width + padding) - left;
  const height = Math.min(source.height, box.y + box.height + padding) - top;
  if (width <= 0 || height <= 0) return;

  function cleanEdges(before?: RGB, after?: RGB) {
    // A nearby control can cross one sample edge. Use the other edge when it agrees with the background.
    if (before && after && difference(before, after) > 50) {
      const a = difference(before, background), b = difference(after, background);
      if (b > 50 && b - a > 30) after = before;
      if (a > 50 && a - b > 30) before = after;
    }
    return [before, after] as const;
  }
  const rows = Array.from({ length: height }, (_, y) => cleanEdges(
    left > 0 ? pixel(source, left - 1, top + y) : undefined,
    left + width < source.width ? pixel(source, left + width, top + y) : undefined,
  ));
  const columns = Array.from({ length: width }, (_, x) => cleanEdges(
    top > 0 ? pixel(source, left + x, top - 1) : undefined,
    top + height < source.height ? pixel(source, left + x, top + height) : undefined,
  ));
  // Keep original samples immutable, but only read back the patch we're about to edit.
  const output = context.getImageData(left, top, width, height);
  const uniform = (clearSides && (clearAbove || clearBelow)) || [...rows, ...columns].every(([a, b]) =>
    (!a || difference(a, background) < 2) && (!b || difference(b, background) < 2));
  if (uniform && (width < source.width || height < source.height)) {
    for (let y = 0; y < height; y++) {
      const dy = Math.max(box.y - top - y, top + y - box.y - box.height + 1, 0);
      if (dy > radius) continue;
      for (let x = 0; x < width; x++) {
        const dx = Math.max(box.x - left - x, left + x - box.x - box.width + 1, 0);
        if (dx > radius) continue;
        if (dx || dy) {
          const color = pixel(source, left + x, top + y);
          const delta = difference(color, background);
          if (delta > (dx ? 42 : 68) && (dx > 2 || dy > 1 || !matchesInk(color, background, ink, delta))) continue;
        }
        output.data.set(background, (y * width + x) * 4);
      }
    }
    context.putImageData(output, left, top);
    return;
  }
  const estimate = ([before, after]: readonly [RGB | undefined, RGB | undefined], position: number, length: number) =>
    before && after ? mix(before, after, (position + 1) / (length + 1)) : before ?? after ?? background;
  const rowEstimate = (x: number, y: number) => estimate(rows[y], x, width);
  const columnEstimate = (x: number, y: number) => estimate(columns[x], y, height);
  const edgeDifference = (edges: typeof rows) => percentile(edges.map(([before, after]) =>
    before && after ? difference(before, after) : Infinity), 0.85);
  const across = edgeDifference(rows);
  const down = edgeDifference(columns);
  const edgeVariation = (edges: typeof rows) => Math.max(...edges.map(([a, b]) =>
    difference(a ?? b ?? background, background)));
  const edgeRoughness = (edges: typeof rows) => percentile(edges.slice(1).map(([a, b], i) =>
    difference(a ?? b ?? background, edges[i][0] ?? edges[i][1] ?? background)), 0.85);
  const disagreement: number[] = [];
  for (let y = 0; y < height; y += Math.max(1, Math.floor(height / 5))) {
    for (let x = 0; x < width; x += Math.max(1, Math.floor(width / 5))) {
      disagreement.push(difference(rowEstimate(x, y), columnEstimate(x, y)));
    }
  }
  const textured = edgeRoughness(rows) > 9 && edgeRoughness(columns) > 9;
  const smooth = !textured && percentile(disagreement, 0.85) <= 9;
  const flatAlongAxis = !textured && Math.min(across, down) <= 5;
  const alongRow = across === down ? edgeVariation(rows) > edgeVariation(columns) : across < down;
  const backdrop = smooth && !flatAlongAxis
    ? (x: number, y: number) => mix(rowEstimate(x, y), columnEstimate(x, y), 0.5)
    : alongRow ? rowEstimate : columnEstimate;
  const core = new Uint8Array(width * height);
  for (const area of glyphs.length ? glyphs.map(({ rect }) => rect) : [box]) {
    for (let y = Math.max(0, area.y - top); y < Math.min(height, area.y + area.height - top); y++) {
      for (let x = Math.max(0, area.x - left); x < Math.min(width, area.x + area.width - left); x++) {
        const original = pixel(source, left + x, top + y);
        const fill = backdrop(x, y);
        const delta = difference(original, fill);
        if (delta > 13 && matchesInk(original, fill, ink, delta)) core[y * width + x] = 1;
      }
    }
  }
  // Grow the stroke mask to pick up antialiasing, subpixel color fringes and small shadows.
  const mask = new Uint8Array(core);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      if (!core[y * width + x]) continue;
      for (let dy = Math.max(0, y - radius); dy <= Math.min(height - 1, y + radius); dy++) {
        mask.fill(1, dy * width + Math.max(0, x - radius), dy * width + Math.min(width, x + radius + 1));
      }
    }
  }
  const patch = smooth || flatAlongAxis ? null : findBackgroundPatch(source, mask, left, top, width, height, backdrop);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const inWordWidth = left + x >= box.x && left + x < box.x + box.width;
      const inside = inWordWidth && top + y >= box.y && top + y < box.y + box.height;
      const alongText = left + x >= box.x - 1 && left + x <= box.x + box.width &&
        top + y >= box.y - radius && top + y < box.y + box.height + radius;
      const fill = backdrop(x, y);
      if (!((smooth || flatAlongAxis) && alongText) && !mask[y * width + x]) continue;
      // Outside the OCR word, replace only fringes, leaving nearby solid artwork intact.
      const delta = difference(pixel(source, left + x, top + y), fill);
      const shadow = inWordWidth && mask[y * width + x] && (smooth || flatAlongAxis);
      if (!inside && delta > (shadow ? 68 : 42)) continue;
      const donor = patch && pixel(source, left + x + patch.dx, top + y + patch.dy);
      const value = smooth || flatAlongAxis ? fill
        : donor && difference(donor, fill) <= 45 ? donor
        : textureAt(source, mask, x, y, left, top, width, height, fill);
      const index = (y * width + x) * 4;
      output.data.set(value, index);
    }
  }
  context.putImageData(output, left, top);
}

function findBackgroundPatch(source: ImageData, mask: Uint8Array, left: number, top: number,
  width: number, height: number, backdrop: (x: number, y: number) => RGB) {
  const samples: { x: number; y: number; known: boolean; color: RGB }[] = [];
  const record = (x: number, y: number, edge: boolean) => {
    const fill = backdrop(x, y);
    const color = pixel(source, left + x, top + y);
    const known = edge && !mask[y * width + x] && difference(color, fill) < 35;
    samples.push({ x: left + x, y: top + y, known, color: known ? color : fill });
  };
  const edgeStep = Math.max(2, Math.ceil((width + height) / 180));
  for (let x = 0; x < width; x += edgeStep) {
    record(x, 0, true);
    record(x, height - 1, true);
  }
  for (let y = 1; y < height - 1; y += edgeStep) {
    record(0, y, true);
    record(width - 1, y, true);
  }
  const step = Math.max(2, Math.round(Math.sqrt(width * height / 260)));
  for (let y = 0; y < height; y += step) {
    for (let x = 0; x < width; x += step) {
      if (mask[y * width + x]) record(x, y, false);
    }
  }
  const known = samples.filter((sample) => sample.known).length;
  if (known < 16) return null;
  let best: { dx: number; dy: number } | null = null;
  let lowest = 4 * known;
  for (const [sx, sy] of [[1, 0], [-1, 0], [0, 1], [0, -1]]) {
    const offset = sx ? width : height;
    for (let distance = offset; distance <= offset + 32; distance++) {
      const dx = sx * distance, dy = sy * distance;
      if (left + dx < 0 || top + dy < 0 ||
          left + dx + width > source.width || top + dy + height > source.height) break;
      let score = 0;
      for (const { x, y, color, known } of samples) {
        const delta = difference(color, pixel(source, x + dx, y + dy));
        score += known ? delta : Math.max(0, delta - 24) * 2;
        if (score >= lowest) break;
      }
      if (score < lowest) {
        best = { dx, dy };
        lowest = score;
      }
    }
  }
  return best;
}

function textureAt(source: ImageData, mask: Uint8Array, x: number, y: number,
  left: number, top: number, width: number, height: number, fallback: RGB) {
  const marked = (x: number, y: number) =>
    x >= 0 && x < width && y >= 0 && y < height && mask[y * width + x];
  let best = { value: fallback, score: Infinity };
  for (const [dx, dy] of [[1, 0], [0, 1]]) {
    let a = 1, b = 1;
    while (marked(x - a * dx, y - a * dy)) a++;
    while (marked(x + b * dx, y + b * dy)) b++;
    const x1 = left + x - a * dx, x2 = left + x + b * dx;
    const y1 = top + y - a * dy, y2 = top + y + b * dy;
    if (x1 < 0 || y1 < 0 || x2 >= source.width || y2 >= source.height) continue;
    const before = pixel(source, x1, y1), after = pixel(source, x2, y2);
    const score = difference(before, after) + 2 * (a + b);
    if (score < best.score) best = { value: mix(before, after, a / (a + b)), score };
  }
  return best.value;
}

function glyphsOnImage(image: ImageData, glyphs: Glyph[], background: RGB, ink: RGB) {
  const contrast = difference(ink, background);
  const threshold = Math.max(12, contrast * 0.28);
  return glyphs.map(({ text, rect }) => {
    let left = rect.x + rect.width, right = rect.x - 1;
    let top = rect.y + rect.height, bottom = rect.y - 1;
    for (let y = rect.y; y < rect.y + rect.height; y++) {
      for (let x = rect.x; x < rect.x + rect.width; x++) {
        const color = pixel(image, x, y);
        if (difference(color, background) < threshold ||
            difference(color, ink) > contrast) continue;
        left = Math.min(left, x);
        right = Math.max(right, x);
        top = Math.min(top, y);
        bottom = Math.max(bottom, y);
      }
    }
    return { text, rect: bottom - top >= 2 ? { x: left, y: top, width: right - left + 1, height: bottom - top + 1 } : rect };
  });
}

function measureTypography(context: CanvasRenderingContext2D, image: ImageData, lines: TextLine[],
  styles: ReturnType<typeof styleFor>[]) {
  const families = ["system-ui, sans-serif", "serif", "monospace"];
  const weight = styles.filter((style) => style.weight === 650).length > lines.length / 2 ? 650 : 400;
  // Pool glyphs across the paragraph so a short or poorly bounded first line
  // does not determine the size of every subsequent line.
  const glyphs = lines.flatMap((line, index) => {
    const letters = line.glyphs.filter(({ text, rect }) => /[\p{L}\p{N}]/u.test(text) && rect.height > 2);
    // CTC word boundaries include varying amounts of whitespace. Comparing
    // the complete Latin line avoids mistaking a few wide words for monospace.
    if (letters.some(g => g.text.length > 1) && letters.every(g => /^[a-z0-9]+$/i.test(g.text))) return [line];
    return glyphsOnImage(image, letters, styles[index].background, styles[index].ink);
  });
  const samples = glyphs.length ? glyphs : lines;
  const inkHeight = percentile(samples.map(({ rect }) => rect.height), 0.8);
  const first = lines[0].rect;
  const center = lines.length > 1 ? first.y + first.height / 2
    : percentile(samples.map(({ rect }) => rect.y + rect.height / 2), 0.5);
  let best = { family: families[0], size: inkHeight, error: Infinity };
  for (const [index, family] of families.entries()) {
    context.font = `${weight} 32px ${family}`;
    const measurements = samples.map(({ text, rect }) => {
      const metrics = context.measureText(text);
      return { rect, width: metrics.actualBoundingBoxLeft + metrics.actualBoundingBoxRight,
        height: metrics.actualBoundingBoxAscent + metrics.actualBoundingBoxDescent };
    }).filter(({ height, width }) => height > 0 && width > 0);
    if (!measurements.length) continue;
    const scale = percentile(measurements.map(({ rect, height }) => rect.height / height), 0.5);
    const widthError = percentile(measurements.map(({ rect, width }) =>
      Math.abs(width * scale - rect.width) / Math.max(3, rect.width)), 0.5);
    const error = widthError + (index ? (glyphs.length >= 5 ? 0.075 : 0.22) : 0);
    if (error >= best.error) continue;
    best = { family, size: scale * 32, error };
  }
  // On small labels, rounding a five-pixel glyph changes the estimate by a full font size.
  // Stabilize it with the width of the entire string, which is less sensitive to that rounding.
  if (inkHeight <= 14 && glyphs.length >= 4) {
    context.font = `${weight} 32px ${best.family}`;
    const sizes = lines.map(({ rect, text }) =>
      Math.min(32 * rect.width / context.measureText(text).width, rect.height * 1.2));
    best.size = Math.max(best.size, percentile(sizes, 0.5));
  }
  return { family: best.family, size: best.size, center, inkHeight, weight };
}

function centeredControl(image: ImageData, rect: Rect, background: RGB) {
  const { x, y, width, height } = rect;
  const middle = y + Math.floor(height / 2);
  const limit = Math.min(80, height * 4);
  function edge(start: number, direction: number) {
    for (let offset = 2; offset <= limit; offset++) {
      const column = start + offset * direction;
      if (column < 0 || column >= image.width) break;
      if (difference(pixel(image, column, middle), background) > 24) return offset;
    }
    return 0;
  }
  const left = edge(x, -1);
  const right = edge(x + width - 1, 1);
  if (Math.min(left, right) < 4 || Math.abs(left - right) > Math.max(3, height * 0.3)) return false;
  const outer = pixel(image, x - left, middle);
  if (difference(outer, pixel(image, x + width - 1 + right, middle)) > 24) return false;
  const center = x + Math.floor(width / 2);
  for (let offset = 2; offset <= height * 1.6; offset++) {
    if (y - offset < 0 || y + height + offset > image.height) break;
    if (difference(outer, pixel(image, center, y - offset)) <= 24 &&
        difference(outer, pixel(image, center, y + height - 1 + offset)) <= 24) return true;
  }
  return false;
}

const middle = (rect: Rect) => rect.y + rect.height / 2;

function menuRows(blocks: TextBlock[]) {
  const groups: TextBlock[][] = [];
  for (const row of blocks) {
    // Long checklist paragraphs use the normal document layout.
    if (!row.icon || row.lines || row.rect.width > row.rect.height * 18) continue;
    const icon = row.icon;
    const group = groups.find(rows => {
      const last = rows[rows.length - 1], prev = last.icon!;
      const h = Math.max(last.rect.height, row.rect.height);
      const step = middle(icon) - middle(prev);
      if (Math.min(last.rect.height, row.rect.height) < h * 0.68) return false;
      if (Math.abs(step) < h * 0.3) {
        return Math.abs(middle(icon) - middle(rows[0].icon!)) < h * 0.3 &&
          rows.some(r => Math.abs(r.icon!.x - icon.x) < h * 15);
      }
      const prior = rows.length > 1 ? middle(prev) - middle(rows[rows.length - 2].icon!) : step;
      const tolerance = Math.max(3, h * 0.25);
      return Math.abs(icon.x + icon.width / 2 - prev.x - prev.width / 2) <= tolerance &&
        Math.abs(row.rect.x - rows[0].rect.x) <= tolerance &&
        step > h && step < Math.max(h, icon.height, prev.height) * 4 &&
        Math.abs(step - prior) < Math.max(step, prior) * 0.35;
    });
    if (group) group.push(row);
    else groups.push([row]);
  }
  const menus = new Map<TextBlock, { x?: number; pitch: number; size: number; fitted: number; weight: number }>();
  for (const rows of groups) {
    if (rows.length < 2) continue;
    const h = percentile(rows.map(r => r.rect.height), 0.5);
    const horizontal = Math.abs(middle(rows[0].icon!) - middle(rows[1].icon!)) < h;
    const pitch = horizontal ? h * 2 : Math.min(...rows.slice(1).map((r, i) => middle(r.icon!) - middle(rows[i].icon!)));
    const size = Math.round(horizontal ? h * 1.05 : Math.min(h * 1.3, pitch * 0.67));
    const x = horizontal ? undefined : Math.max(...rows.map(r => Math.max(r.rect.x, r.icon!.x + r.icon!.width + 3)));
    const menu = { x, pitch, size, fitted: size, weight: horizontal ? 500 : 600 };
    for (const row of rows) menus.set(row, menu);
  }
  return menus;
}

// Center share-sheet captions under their icons. Only borrow equal blank
// margins inside a row of evenly spaced short labels.
function captionMargin(source: ImageData, blocks: TextBlock[], block: TextBlock, background: RGB) {
  const { x, y, width, height: h } = block.rect;
  if (block.lines || block.icon || width > 5 * h || y < h * 2) return 0;
  const centers = blocks.filter(b => !b.lines && !b.icon && b.rect.width <= 5 * h &&
    Math.abs(middle(b.rect) - middle(block.rect)) < h * 0.3)
    .map(b => b.rect.x + b.rect.width / 2).sort((a, b) => a - b);
  if (centers.length < 3) return 0;
  const step = (centers[centers.length - 1] - centers[0]) / (centers.length - 1);
  if (step < h * 4 || !centers.every((c, i) =>
    Math.abs(c - centers[0] - i * step) < h * 0.5 &&
    !isBlank(source, background, Math.floor(c - h / 2), y - 2 * h, h, h, 24))) return 0;
  const max = Math.min(x, source.width - x - width, (step - width) / 2 - 3);
  let pad = 0;
  while (pad + 1 <= max && isBlank(source, background, x - pad - 1, y, 1, h) &&
      isBlank(source, background, x + width + pad, y, 1, h)) pad++;
  return pad;
}

export function createTranslationRenderer(original: HTMLCanvasElement, blocks: TextBlock[]) {
  const context = original.getContext("2d")!;
  const source = context.getImageData(0, 0, original.width, original.height);
  const overflow: string[] = [];
  const menus = menuRows(blocks);
  const icons = blocks.flatMap(b => b.lines ?? [b]).flatMap(line => line.icon ? [line.icon] : []);
  const obstacles = [...blocks.map(b => b.rect), ...icons];
  const layouts = new Map<number, NonNullable<ReturnType<typeof prepare>>>();

  function prepare(index: number, replacement: string) {
    const block = blocks[index];
    const originalLines = block.lines ?? [block];
    const styles = originalLines.map((line) => styleFor(source, line));
    const repairs = originalLines.map(line => includeUnderline(source, line.rect));
    const menu = menus.get(block);
    const font = menu
      ? { family: "system-ui, sans-serif", size: menu.size, inkHeight: menu.size, center: middle(block.icon!), weight: menu.weight }
      : measureTypography(context, source, originalLines, styles);
    const { y, width, height } = block.rect;
    const pad = captionMargin(source, blocks, block, styles[0].background);
    const x = menu?.x ?? block.rect.x - pad;
    const origin = block.lines ? undefined : x;
    context.font = `${font.weight} ${font.size}px ${font.family}`;
    const measures = context.measureText(replacement);
    const targetWidth = Math.ceil(Math.max(measures.width, measures.actualBoundingBoxRight)) + 2;
    const control = !menu && !block.lines && centeredControl(source, block.rect, styles[0].background);
    const isolated = blocks.length === 1 && !block.lines && width >= source.width * 0.65 &&
      source.height <= height * 4 && width >= height * 6;
    const documentText = !control && !isolated;
    // A button beside a short final line must not narrow the rest of the paragraph.
    const widths = originalLines.map(({ rect }, i) => {
      if (pad) return width + 2 * pad;
      const desired = block.lines
        ? Math.max(width, Math.min(width * 1.6, targetWidth * 1.2 / originalLines.length))
        : targetWidth * (documentText ? 1.45 : 1);
      let right = Math.min(source.width - (menu ? 8 : 0), x + Math.ceil(desired));
      for (const neighbor of obstacles) {
        if (neighbor.x >= rect.x + rect.width && neighbor.y < rect.y + rect.height &&
            neighbor.y + neighbor.height > rect.y) {
          right = Math.min(right, neighbor.x - 2);
        }
      }
      let edge = rect.x + rect.width;
      while (edge < right && isBlank(source, styles[i].background, edge, rect.y, 1, rect.height)) edge++;
      if (edge < right && documentText) edge = Math.max(rect.x + rect.width, edge - 3);
      return edge - (menu?.x ?? rect.x);
    });
    let top = y, bottom = y + height;
    const focusLine = isolated && targetWidth < width;
    const canExpand = documentText && (menu || block.lines || widths[0] >= targetWidth);
    // Share vertical gaps at their midpoint, independent of translation arrival order.
    // Scan the full intended line width so icons and rules also stop expansion.
    if (canExpand) {
      const margin = Math.ceil(font.inkHeight * 0.65);
      const last = widths.length - 1;
      const firstX = origin ?? originalLines[0].rect.x;
      const lastX = origin ?? originalLines[last].rect.x;
      const extra = block.lines && targetWidth > width * originalLines.length ? font.inkHeight : 0;
      let start = Math.max(0, top - margin), end = Math.min(source.height, bottom + margin + extra);
      if (menu) {
        start = Math.max(start, Math.ceil(font.center - menu.pitch / 2) + 1);
        end = Math.min(end, Math.floor(font.center + menu.pitch / 2) - 1);
      }
      for (const rect of obstacles) {
        // Allow the first and last row to expand independently of other columns.
        if (rect.y + rect.height <= y && rect.x < firstX + widths[0] && rect.x + rect.width > firstX) {
          start = Math.max(start, Math.ceil((rect.y + rect.height + y) / 2) + 2);
        }
        if (rect.y >= y + height && rect.x < lastX + widths[last] && rect.x + rect.width > lastX) {
          end = Math.min(end, Math.floor((rect.y + y + height) / 2) - 2);
        }
      }
      while (top > start && isBlank(source, styles[0].background, firstX, top - 1, widths[0], 1)) top--;
      bottom = Math.max(bottom, repairs[last].y + repairs[last].height);
      while (bottom < end && isBlank(source, styles[last].background, lastX, bottom, widths[last], 1)) bottom++;
    } else if (isolated) {
      const background = styles[0].background;
      while (top > 0 && isBlank(source, background, x, top - 1, widths[0], 1)) top--;
      while (bottom < source.height && isBlank(source, background, x, bottom, widths[0], 1)) bottom++;
    } else if (!block.lines) {
      const singleLine = widths[0] >= targetWidth;
      let start = singleLine ? y : Math.max(0, y - Math.ceil(height * 0.65));
      let limit = singleLine
        ? Math.min(source.height, y + Math.ceil(measures.actualBoundingBoxAscent + measures.actualBoundingBoxDescent) + 2)
        : source.height;
      // Wrapped labels can use the padding above and below, up to the next row.
      for (const rect of obstacles) {
        if (rect.x >= x + widths[0] || rect.x + rect.width <= x) continue;
        if (rect.y + rect.height <= y) start = Math.max(start, Math.ceil((rect.y + rect.height + y) / 2) + 2);
        if (rect.y >= bottom) {
          const reserve = Math.min((rect.y - bottom) / 2, rect.height * 0.65);
          limit = Math.min(limit, rect.y - Math.ceil(reserve) - 2);
        }
      }
      while (top > start && isBlank(source, styles[0].background, x, top - 1, widths[0], 1)) top--;
      while (bottom < limit && isBlank(source, styles[0].background, x, bottom, widths[0], 1)) bottom++;
    }
    const roomy = !menu && canExpand && (block.startsList || Math.min(y - top, bottom - y - height) >= font.inkHeight * 0.23);
    const layout = fitText(context, replacement, measures, font, widths, bottom - top, block, focusLine, roomy, !!menu);
    if (!layout) {
      overflow[index] = replacement;
      return null;
    }
    originalLines.forEach((line, i) => restoreBackground(source, context, repairs[i], line.glyphs, styles[i]));
    // A dim icon against a gradient can look like a fringe of the adjacent
    // glyph. Restore only icons within reach of this repair, once per block.
    for (const icon of icons) {
      if (repairs.some(r => r.x < icon.x + icon.width + maxRepairRadius && icon.x < r.x + r.width + maxRepairRadius &&
          r.y < icon.y + icon.height + maxRepairRadius && icon.y < r.y + r.height + maxRepairRadius)) {
        context.putImageData(source, 0, 0, icon.x, icon.y, icon.width, icon.height);
      }
    }
    const centered = !!pad || (control && layout.lines.length === 1);
    const ink = median(styles.map(labelInk));
    if (menu && layout.lines.length === 1) menu.fitted = Math.min(menu.fitted, layout.px);
    const center = isolated || menu ? font.center - (layout.lines.length - 1) * layout.lineHeight / 2 : font.center;
    return { ...layout, ink, y: top, origin, originalLines, widths, center, bottom, centered, originalWidth: width + 2 * pad };
  }

  // Restore each patch once. Composite the text in reading order so later repairs
  // cannot erase translated strokes in adjacent blocks.
  return {
    overflow,
    update(index: number, text: string) {
      if (layouts.has(index) || overflow[index] || text.trim() === blocks[index].text) return;
      const layout = prepare(index, text.trim());
      if (layout) layouts.set(index, layout);
    },
    draw(canvas: HTMLCanvasElement) {
      const target = canvas.getContext("2d")!;
      target.drawImage(original, 0, 0);
      for (let i = 0; i < blocks.length; i++) {
        const layout = layouts.get(i);
        if (!layout) continue;
        const { y, center, bottom, lines, lineHeight, ink } = layout;
        let { font, ascent, glyphHeight } = layout;
        const menu = menus.get(blocks[i]);
        // Each item fits independently. A later long label can reduce the
        // shared size without repeating the background repair.
        if (menu && lines.length === 1 && menu.fitted < layout.px) {
          font = `${menu.weight} ${menu.fitted}px system-ui, sans-serif`;
          context.font = font;
          const metrics = context.measureText(lines[0]);
          ascent = metrics.actualBoundingBoxAscent;
          glyphHeight = ascent + metrics.actualBoundingBoxDescent;
        }
        const usedHeight = glyphHeight + (lines.length - 1) * lineHeight;
        const top = Math.max(y, Math.min(bottom - usedHeight, center - glyphHeight / 2));
        target.save();
        target.font = font;
        target.fillStyle = `rgb(${ink.join(" ")})`;
        lines.forEach((line, index) => {
          const row = Math.min(index, layout.originalLines.length - 1);
          const x = layout.origin ?? layout.originalLines[row].rect.x;
          const width = layout.widths[row];
          const inset = layout.centered ? Math.max(0, (layout.originalWidth - target.measureText(line).width) / 2) : 0;
          target.save();
          target.beginPath();
          target.rect(x, y, width, bottom - y);
          target.clip();
          target.fillText(line, x + Math.max(layout.left[index], Math.round(inset)), Math.round(top + ascent + index * lineHeight));
          target.restore();
        });
        target.restore();
      }
    },
  };
}

function isBlank(source: ImageData, background: RGB, x: number, y: number, width: number, height: number, tolerance = 6) {
  for (let row = y; row < y + height; row++) {
    for (let column = x; column < x + width; column++) {
      if (difference(pixel(source, column, row), background) > tolerance) return false;
    }
  }
  return true;
}

function fitText(context: CanvasRenderingContext2D, text: string, target: TextMetrics,
  { size, family, inkHeight, weight }: ReturnType<typeof measureTypography>, widths: number[], height: number,
  { lines: sourceLines, startsList }: TextBlock, focusLine: boolean, roomy: boolean, menu: boolean) {
  const targetHeight = target.actualBoundingBoxAscent + target.actualBoundingBoxDescent;
  const normal = menu ? size : Math.max(1, size * Math.min(1, (inkHeight + (inkHeight <= 12 ? 2 : 1)) / Math.max(1, targetHeight)));
  // Keep list items aligned with their original numbers, even for Latin-to-CJK text.
  const preferred = roomy && startsList ? Math.round(Math.max(size, inkHeight) * 1.05)
    : roomy ? Math.min(normal * 1.75, size * (sourceLines ? 1.2 : 1.4), inkHeight * 1.85) : focusLine
    ? Math.max(normal, size * Math.min(1.25, (height - 2) / Math.max(1, targetHeight), (widths[0] - 2) / target.width))
    : normal;
  const minimum = Math.min(normal, Math.max(7, normal * (menu ? 0.7 : 0.75)));
  const pitch = sourceLines
    ? (sourceLines[sourceLines.length - 1].rect.y - sourceLines[0].rect.y) / (sourceLines.length - 1)
    : 0;
  // Moving baselines around an indent or a side control could paint over it.
  const fixedRows = sourceLines?.some(({ rect }, i) =>
    Math.abs(rect.x - sourceLines[0].rect.x) > 3 || Math.abs(widths[i] - widths[0]) > 3);

  text = text.replace(/\s+/gu, " ");
  let parts: string[] | undefined;
  for (let px = preferred; px >= minimum - 0.01; px = px === minimum ? 0 : Math.max(minimum, px - 1)) {
    const enlarged = roomy && !startsList && px > normal * 1.15;
    const font = `${enlarged ? Math.max(600, weight) : weight} ${px.toFixed(2)}px ${enlarged ? "system-ui, sans-serif" : family}`;
    context.font = font;
    const single = focusLine || (menu && px > minimum) || (roomy && !sourceLines && px > normal);
    const measured = context.measureText(text);
    let lines: string[] | null = [text];
    const available = widths.slice();
    if (Math.max(measured.width, measured.actualBoundingBoxRight) + Math.max(0, measured.actualBoundingBoxLeft) > widths[0]) {
      if (single) continue;
      if (!fixedRows && (!sourceLines || px <= normal * 1.05)) {
        while (available.length < height / px) available.push(widths[widths.length - 1]);
      }
      if (available.length === 1) continue;
      parts ??= lineUnits(text);
      const measure = (value: string) => context.measureText(value).width;
      lines = wrapLines(parts, available, measure, px === minimum);
      if (!lines) continue;
    }

    const metrics = lines.map((line) => context.measureText(line));
    const left = metrics.map(m => Math.max(0, Math.ceil(m.actualBoundingBoxLeft)));
    if (metrics.some((m, i) => left[i] + Math.max(m.width, m.actualBoundingBoxRight) > available[i])) continue;
    const ascent = Math.max(...metrics.map(m => m.actualBoundingBoxAscent));
    const descent = Math.max(...metrics.map(m => m.actualBoundingBoxDescent));
    const glyphHeight = ascent + descent;
    const leading = Math.max(1, Math.round(px * 0.14));
    const natural = Math.max(glyphHeight + leading, Math.ceil(px * 1.12));
    const lineHeight = pitch && lines.length <= widths.length ? Math.max(pitch, glyphHeight + leading) : natural;
    if (glyphHeight + (lines.length - 1) * lineHeight <= height) {
      return { font, lines, lineHeight, ascent, glyphHeight, left, px };
    }
  }
  return null;
}
