export interface Rect { x: number; y: number; width: number; height: number }
export interface Glyph { text: string; rect: Rect }
export interface TextBlock { text: string; rect: Rect; words: Rect[]; glyphs: Glyph[] }
type RGB = [number, number, number];

export function makeCanvas(width: number, height: number) {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (!context) throw new Error("无法创建截图画布");
  return [canvas, context] as const;
}

export async function decodeScreenshot(bytes: ArrayBuffer) {
  const url = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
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
  let sampled = 0;
  for (const box of block.words) {
    for (let y = box.y; y < box.y + box.height; y++) {
      for (let x = box.x; x < box.x + box.width; x++) {
        const color = pixel(image, x, y);
        sampled++;
        if (difference(color, background) < 45) continue;
        inkPixels++;
        const key = ((color[0] >> 4) << 8) + ((color[1] >> 4) << 4) + (color[2] >> 4);
        const entry = histogram.get(key);
        if (entry) entry.count++;
        else histogram.set(key, { count: 1, color });
      }
    }
  }
  let score = 0;
  for (const entry of histogram.values()) {
    const value = entry.count * difference(entry.color, background);
    if (value > score) {
      ink = entry.color;
      score = value;
    }
  }
  const letters = block.glyphs.filter(({ text }) => /\p{L}/u.test(text));
  const typicalHeight = letters.length ? percentile(letters.map(({ rect }) => rect.height), 0.5) : block.rect.height;
  const boldThreshold = typicalHeight < 10 ? 0.56 : 0.43;
  return { background, ink, weight: inkPixels / Math.max(1, sampled) > boldThreshold ? 650 : 400 };
}

function mix(from: RGB, to: RGB, fraction: number): RGB {
  return from.map((value, i) => value + (to[i] - value) * fraction) as RGB;
}

function restoreBackground(source: ImageData, context: CanvasRenderingContext2D, box: Rect, glyphs: Glyph[],
  { background, ink }: ReturnType<typeof styleFor>) {
  const radius = Math.min(5, Math.max(3, Math.ceil(box.height / 6)));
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
  const uniform = [...rows, ...columns].every(([a, b]) =>
    (!a || difference(a, background) < 2) && (!b || difference(b, background) < 2));
  if (uniform && (width < source.width || height < source.height)) {
    for (let y = 0; y < height; y++) {
      const dy = Math.max(box.y - top - y, top + y - box.y - box.height + 1, 0);
      if (dy > radius) continue;
      for (let x = 0; x < width; x++) {
        const dx = Math.max(box.x - left - x, left + x - box.x - box.width + 1, 0);
        if (dx > radius) continue;
        const color = pixel(source, left + x, top + y);
        const fringe = dx <= 1 && dy <= 1 && difference(color, ink) <= difference(ink, background);
        if ((dx || dy) && !fringe && difference(color, background) > (dx ? 42 : 68)) continue;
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
        const opacity = Math.min(1, delta / Math.max(1, difference(ink, fill)));
        if (delta > 13 && difference(original, mix(fill, ink, opacity)) <= 29) core[y * width + x] = 1;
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

function chooseFont(context: CanvasRenderingContext2D, image: ImageData, block: TextBlock,
  { weight, background, ink }: ReturnType<typeof styleFor>) {
  const families = ["system-ui, sans-serif", "serif", "monospace"];
  const letters = block.glyphs.filter(({ text, rect }) => /[\p{L}\p{N}]/u.test(text) && rect.height > 2);
  const glyphs = glyphsOnImage(image, letters, background, ink);
  const samples = glyphs.length ? glyphs : [{ text: block.text, rect: block.rect }];
  const inkHeight = percentile(samples.map(({ rect }) => rect.height), 0.8);
  let best = { family: families[0], size: inkHeight, center: block.rect.y + block.rect.height / 2, error: Infinity };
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
    const center = percentile(measurements.map(({ rect }) => rect.y + rect.height / 2), 0.5);
    best = { family, size: scale * 32, center, error };
  }
  // On small labels, rounding a five-pixel glyph changes the estimate by a full font size.
  // Stabilize it with the width of the entire string, which is less sensitive to that rounding.
  if (inkHeight <= 14 && glyphs.length >= 4) {
    context.font = `${weight} 32px ${best.family}`;
    const widthSize = 32 * block.rect.width / context.measureText(block.text).width;
    best.size = Math.max(best.size, Math.min(widthSize, block.rect.height * 1.2));
  }
  return { ...best, inkHeight };
}

function centeredControl(image: ImageData, rect: Rect, background: RGB) {
  const { x, y, width, height } = rect;
  const middle = y + Math.floor(height / 2);
  const limit = Math.min(80, height * 4);
  function edge(start: number, direction: number) {
    for (let offset = 2; offset <= limit; offset++) {
      const column = start + offset * direction;
      if (column < 0 || column >= image.width) break;
      if (difference(pixel(image, column, middle), background) > 36) return offset;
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

export function renderTranslation(original: HTMLCanvasElement, blocks: TextBlock[], translations: (string | null)[]) {
  const [canvas, context] = makeCanvas(original.width, original.height);
  context.drawImage(original, 0, 0);
  const source = context.getImageData(0, 0, canvas.width, canvas.height);
  const overflow: string[] = [];
  const layouts = blocks.map((block, index) => {
    const replacement = translations[index]?.trim();
    if (!replacement || replacement === block.text) return null;
    const style = styleFor(source, block);
    const font = chooseFont(context, source, block, style);
    const { x, y, width, height } = block.rect;
    context.font = `${style.weight} ${font.size}px ${font.family}`;
    const measures = context.measureText(replacement);
    const targetWidth = Math.ceil(Math.max(measures.width, measures.actualBoundingBoxRight)) + 2;
    let right = Math.min(source.width, x + targetWidth);
    for (const { rect } of blocks) {
      if (rect.x >= x + width && rect.y < y + height && rect.y + rect.height > y) {
        right = Math.min(right, rect.x - 2);
      }
    }
    // Only extend onto blank pixels, including when an adjacent icon has no OCR box.
    let column = x + width;
    while (column < right && isBlank(source, style.background, column, y, 1, height)) column++;
    const available = column - x;
    let bottom = y + height;
    const singleLine = available >= targetWidth;
    const limit = singleLine
      ? Math.min(source.height, y + Math.ceil(measures.actualBoundingBoxAscent + measures.actualBoundingBoxDescent) + 2)
      : source.height;
    while (bottom < limit && isBlank(source, style.background, x, bottom, available, 1)) bottom++;
    const layout = fitText(context, replacement, font, style.weight, available, bottom - y);
    // Sampling between words can pick up adjacent strokes and smear them across the background.
    restoreBackground(source, context, block.rect, block.glyphs, style);
    if (!layout) {
      overflow.push(replacement);
      return null;
    }
    const centered = layout.lines.length === 1 && centeredControl(source, block.rect, style.background);
    return { ...layout, ink: style.ink, x, y, width: available, center: font.center, bottom, centered, originalWidth: width };
  });
  for (const layout of layouts) {
    if (!layout) continue;
    const { x, y, width, center, bottom, font, lines, lineHeight, ascent, glyphHeight, ink } = layout;
    const top = lines.length === 1 ? Math.max(y, Math.min(bottom - glyphHeight, center - glyphHeight / 2)) : y;
    context.save();
    context.beginPath();
    context.rect(x, y, width, bottom - y);
    context.clip();
    context.font = font;
    context.fillStyle = `rgb(${ink.join(" ")})`;
    lines.forEach((line, index) => {
      const inset = layout.centered ? Math.max(0, (layout.originalWidth - context.measureText(line).width) / 2) : 0;
      context.fillText(line, x + Math.round(inset), Math.round(top + ascent + index * lineHeight));
    });
    context.restore();
  }
  return { canvas, overflow };
}

function isBlank(source: ImageData, background: RGB, x: number, y: number, width: number, height: number) {
  for (let row = y; row < y + height; row++) {
    for (let column = x; column < x + width; column++) {
      if (difference(pixel(source, column, row), background) > 30) return false;
    }
  }
  return true;
}

function fitText(context: CanvasRenderingContext2D, text: string,
  { size, family, inkHeight }: ReturnType<typeof chooseFont>, weight: number, width: number, height: number) {
  const words = text.split(/\s+/u);
  const fontAt = (px: number) => `${weight} ${px.toFixed(2)}px ${family}`;
  context.font = fontAt(size);
  const target = context.measureText(text);
  const targetHeight = target.actualBoundingBoxAscent + target.actualBoundingBoxDescent;
  const preferred = Math.max(1, size * Math.min(1, (inkHeight + (inkHeight <= 12 ? 2 : 1)) / Math.max(1, targetHeight)));
  const minimum = Math.min(preferred, Math.max(7, preferred * 0.75));
  for (let px = preferred; px >= minimum - 0.01; px = px === minimum ? 0 : Math.max(minimum, px - 1)) {
    const font = fontAt(px);
    context.font = font;
    const lines = wrapText(context, words, width);
    if (!lines) continue;
    const metrics = lines.map((line) => context.measureText(line));
    const ascent = Math.max(...metrics.map((metric) => metric.actualBoundingBoxAscent));
    const descent = Math.max(...metrics.map((metric) => metric.actualBoundingBoxDescent));
    const glyphHeight = ascent + descent;
    const lineHeight = Math.max(Math.ceil(px * 1.12), glyphHeight + 1);
    if (glyphHeight + (lines.length - 1) * lineHeight <= height) {
      return { font, lines, lineHeight, ascent, glyphHeight };
    }
  }
  return null;
}

function wrapText(context: CanvasRenderingContext2D, words: string[], width: number) {
  const fits = (text: string) => {
    const measured = context.measureText(text);
    return Math.max(measured.width, measured.actualBoundingBoxRight) <= width;
  };
  const lines: string[] = [];
  let line = "";
  for (const word of words) {
    const next = line ? `${line} ${word}` : word;
    if (fits(next)) {
      line = next;
      continue;
    }
    if (line) lines.push(line);
    line = "";
    for (const char of word) {
      if (!fits(line + char)) {
        if (!line || !fits(char)) return null;
        lines.push(line);
        line = "";
      }
      line += char;
    }
  }
  if (line) lines.push(line);
  return lines;
}
