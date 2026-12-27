import { createWorker, OEM, PSM, type Page, type Symbol as OcrSymbol, type Worker } from "tesseract.js";
import workerPath from "tesseract.js/dist/worker.min.js?url";
import { ipc } from "../shared/ipc";
import { makeCanvas, type Glyph, type Rect, type TextBlock } from "./render";

type Candidate = TextBlock & { confidence: number };
type OcrWord = Glyph & { confidence: number; glyphs: Glyph[]; inkHeight: number };
const iconSymbol = /[\p{So}\p{Sm}\p{Sk}]/u;
const han = /\p{Script=Han}/u;
const punctuation = /^[、，。．！？：；…“”‘’（）《》「」『』【】]+$/u;
let engine: Promise<Worker> | undefined;
let queue: Promise<unknown> = Promise.resolve();
let idleTimer: number | undefined;
let pending = 0;

// The result may stay visible for a long time. It only needs the finished bitmap.
function releaseWhenIdle() {
  window.clearTimeout(idleTimer);
  if (pending || !engine) return;
  idleTimer = window.setTimeout(() => {
    const previous = engine;
    engine = undefined;
    void previous?.then((worker) => worker.terminate()).catch(() => {});
  }, 60_000);
}

function getWorker() {
  return engine ??= new Promise<Worker>((resolve, reject) => {
    const assets = new URL("./ocr/", window.location.href).href;
    void createWorker("eng+chi_sim", OEM.LSTM_ONLY, {
      corePath: assets,
      workerPath,
      langPath: assets,
      cacheMethod: "none",
      errorHandler: (error: unknown) => reject(new Error(String(error))),
    }).then(resolve, reject);
  }).catch((error) => {
    engine = undefined;
    throw error;
  });
}

export function warmOcr() {
  // On Windows the built-in engine may handle the entire crop.
  if (/Windows/.test(navigator.userAgent)) return;
  void getWorker().catch(() => {});
  releaseWhenIdle();
}

function isTextWord({ text, confidence }: OcrWord) {
  if (confidence < 35) return false;
  // '+' and '=' are also common in shortcuts, email addresses and query strings.
  if (/^(?:v\d+(?:\.\d+)+|(?:ctrl|alt|shift|cmd|option|command|control|win)\+\w+|https?:\/\/\S+|\S+@\S+\.\w+)/i.test(text)) return true;
  return !iconSymbol.test(text) && !/^[xXvV|<>]{1,3}$/.test(text) &&
    ((text.match(/\p{L}/gu)?.length ?? 0) >= 2 || han.test(text));
}

function wordSymbols(symbols: OcrSymbol[]) {
  let start = symbols.findIndex(({ text }) => !iconSymbol.test(text));
  if (start < 0) return [];
  let end = symbols.length;
  while (end > start && iconSymbol.test(symbols[end - 1].text)) end--;

  if (end - start >= 3) {
    const left = symbols[start];
    const right = symbols[end - 1];
    const resemblesIcon = (text: string) => /^[xXvV<>|+]$/.test(text);
    if (resemblesIcon(left.text) &&
        symbols[start + 1].bbox.x0 - left.bbox.x1 > (left.bbox.y1 - left.bbox.y0) * 0.4) start++;
    if (resemblesIcon(right.text) &&
        right.bbox.x0 - symbols[end - 2].bbox.x1 > (right.bbox.y1 - right.bbox.y0) * 0.4) end--;
  }
  return symbols.slice(start, end);
}

function joinsLabel(previous: OcrWord, word: OcrWord) {
  const smaller = Math.min(previous.inkHeight, word.inkHeight);
  const bigger = Math.max(previous.inkHeight, word.inkHeight);
  const gap = word.rect.x - previous.rect.x - previous.rect.width;
  if (han.test(previous.text) && han.test(word.text)) return gap <= bigger * 0.85;
  if (/\w\+\w/.test(previous.text) || /\w\+\w/.test(word.text)) return gap <= Math.max(bigger, smaller * 1.25);
  // Full-width punctuation may be boxed separately or attached to a number.
  if ((/^[、，。！？：；]$/u.test(previous.text) && /^[\d\p{Script=Han}]/u.test(word.text)) ||
      (han.test(previous.text) && /^[、，：；]\d/u.test(word.text))) return gap <= bigger;
  if (punctuation.test(previous.text) || punctuation.test(word.text)) {
    return gap <= Math.max(4, bigger * 0.75);
  }
  // A word like "we" can be only two-thirds as tall as "will" in the same font.
  const a = previous.rect.height, b = word.rect.height;
  if (bigger > smaller * 1.7 && Math.max(a, b) > Math.min(a, b) * 1.45) {
    return gap <= Math.max(4, smaller * 0.6);
  }
  const spacing = bigger <= smaller * 1.45 ? 1.25 : 1.05;
  // A monospace space spans a full character plus the margins of both glyphs.
  const charWidth = Math.min(previous.rect.width / previous.text.length, word.rect.width / word.text.length);
  return gap <= Math.max(4, smaller * spacing, charWidth * 1.55);
}

function textBlock(group: OcrWord[]): Candidate {
  const text = group.map(word => word.text).join(" ")
    .replace(/(\d)\s+[.．]\s*(?=\d)/gu, "$1.")
    .replace(/([\p{Script=Han}」』】）》”’])\s+(?=[\p{Script=Han}「『【（《“‘])/gu, "$1")
    .replace(/\s+([、，。！？：；…”’）》」』】])/gu, "$1")
    .replace(/([、，。！？：；…“‘（《「『【])\s+/gu, "$1");
  const words = group.map(word => word.rect);
  const x = Math.min(...words.map(r => r.x)), y = Math.min(...words.map(r => r.y));
  return {
    text, words, glyphs: group.flatMap(word => word.glyphs),
    confidence: group.reduce((sum, word) => sum + word.confidence, 0) / group.length,
    rect: { x, y, width: Math.max(...words.map(r => r.x + r.width)) - x,
      height: Math.max(...words.map(r => r.y + r.height)) - y },
  };
}

// Windows may return two numeric words for a version like "5.2". Only reconnect
// them if the narrow gap actually contains a dot at the baseline.
function decimalPoint(image: HTMLCanvasElement, left: Rect, right: Rect) {
  const x = left.x + left.width, gap = right.x - x;
  const height = Math.min(left.height, right.height);
  if (gap < 3 || gap > height * 0.55 || Math.abs(left.y - right.y) > 2) return false;
  const { data } = image.getContext("2d")!.getImageData(x, left.y, gap, height);
  const luma = (i: number) => (data[i] + 2 * data[i + 1] + data[i + 2]) / 4;
  const background = luma(0);
  let ink = 0;
  for (let i = 0; i < data.length; i += 4) {
    if (Math.abs(luma(i) - background) < 60) continue;
    if (i < data.length * 0.7) return false;
    ink++;
  }
  return ink >= 2 && ink <= gap * height * 0.12;
}

async function chineseDocument(image: HTMLCanvasElement) {
  const lines = await ipc.screenshotChineseLines().catch(() => null);
  if (!lines?.length) return [];
  const blocks: Candidate[] = [];
  for (const line of lines) {
    let group: OcrWord[] = [];
    for (const { text, ...rect } of line) {
      if (!group.length && /^[·•▪●]$/.test(text)) continue;
      const word = {
        text: text.replace(/^A[1I]t(?=\+)/i, "Alt"), rect, inkHeight: rect.height,
        confidence: 100, glyphs: [{ text, rect }],
      };
      const previous = group[group.length - 1];
      if (previous && /^\d+$/.test(previous.text) && /^\d+$/.test(text) &&
          decimalPoint(image, previous.rect, rect)) word.text = "." + text;
      if (previous && !joinsLabel(previous, word)) {
        blocks.push(textBlock(group));
        group = [];
      }
      group.push(word);
    }
    if (group.length) blocks.push(textBlock(group));
  }
  const prose = blocks.filter(b => /\p{L}/u.test(b.text));
  if (prose.some(b => !han.test(b.text) || b.rect.height < 12 ||
      /[\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/u.test(b.text))) return [];
  if (prose.length === 1) {
    const { text, rect } = prose[0];
    if ((text.match(/\p{Script=Han}/gu)?.length ?? 0) < 10) return [];
    // The outermost antialiased pixels can otherwise block wrapping into empty rows.
    if (rect.y > 0 && rect.y + rect.height < image.height) {
      rect.y--;
      rect.height += 2;
    }
  }
  return prose;
}

function extractBlocks(data: Page, scale: number, padding: number, offsetX = 0, offsetY = 0): Candidate[] {
    function fromBox({ x0, y0, x1, y1 }: OcrSymbol["bbox"]): Rect {
      const x = Math.floor((x0 - padding + offsetX) / scale);
      const y = Math.floor((y0 - padding + offsetY) / scale);
      return { x, y, width: Math.ceil((x1 - padding + offsetX) / scale) - x,
        height: Math.ceil((y1 - padding + offsetY) / scale) - y };
    }
    const blocks: Candidate[] = [];
    for (const block of data.blocks ?? []) {
      for (const paragraph of block.paragraphs) {
        for (const line of paragraph.lines) {
          if (line.confidence < 40) continue;
          // Standalone keyboard shortcuts are labels to preserve, including their separators.
          if (/^(?:(?:Ctrl|Alt|Shift|Cmd|Option|Command|Control)\s*\+\s*)+\w+$/i.test(line.text.trim())) continue;
          const words: OcrWord[] = line.words
            .filter(({ text }) => text.trim())
            .map(({ text, bbox, confidence, symbols }) => {
              // OCR sometimes attaches an arrow or another icon to the word next to it.
              const core = wordSymbols(symbols);
              if (core.length && core.length < symbols.length && core.some(({ text }) => /\p{L}/u.test(text))) {
                bbox = {
                  x0: Math.min(...core.map(({ bbox }) => bbox.x0)),
                  y0: Math.min(...core.map(({ bbox }) => bbox.y0)),
                  x1: Math.max(...core.map(({ bbox }) => bbox.x1)),
                  y1: Math.max(...core.map(({ bbox }) => bbox.y1)),
                };
                text = core.map(({ text }) => text).join("");
              }
              const rect = fromBox(bbox);
              const glyphs = core.map(({ text, bbox }) => ({ text, rect: fromBox(bbox) }));
              const heights = glyphs.filter(({ text }) => /[\p{L}\p{N}]/u.test(text))
                .map(({ rect }) => rect.height).sort((a, b) => a - b);
              const inkHeight = heights[Math.floor(heights.length * 0.65)] ?? rect.height;
              return { text: text.trim(), confidence, rect, glyphs, inkHeight };
            });
          // A large gap usually separates controls or table columns.
          const groups: typeof words[] = [];
          const numeric = (word?: OcrWord) => word && /^[、，：；(（]?\d[\d.,:%/]*[、，。);；）,.]?$/.test(word.text);
          for (const [index, word] of words.entries()) {
            const previousWord = words[index - 1];
            const nextWord = words[index + 1];
            const nearPrevious = previousWord && joinsLabel(previousWord, word);
            const nearNext = nextWord && joinsLabel(word, nextWord);
            const tiedToText = (nearPrevious && isTextWord(previousWord)) || (nearNext && isTextWord(nextWord));
            const inHanPhrase = han.test(word.text) && !iconSymbol.test(word.text) &&
              ((nearPrevious && han.test(previousWord.text)) || (nearNext && han.test(nextWord.text)));
            const inPhrase = tiedToText && line.confidence >= 45 && /^\p{L}{4,}$/u.test(word.text);
            // Preserve a numbered suffix, "24 x 7" and inline breadcrumb separators.
            // A standalone arrow or close icon must not start or end a label.
            const product = nearPrevious && nearNext && /^[x×]$/i.test(word.text)
              && numeric(previousWord) && numeric(nextWord);
            const breadcrumb = nearPrevious && nearNext && word.text === ">"
              && isTextWord(previousWord) && isTextWord(nextWord);
            const inline = (tiedToText && punctuation.test(word.text)) || (word.confidence >= 55 && (
              product || breadcrumb || (numeric(word) && (nearPrevious || nearNext)) ||
              (tiedToText && /^(?:[AIai][,.!?]?|[\d.,:%/+$€£¥￥-]+)$/u.test(word.text))
            ));
            const keep = isTextWord(word) || inHanPhrase || inPhrase || inline;
            if (!keep) {
              // End the group at a rejected token so its bounds never join two labels.
              if (groups[groups.length - 1]?.length) groups.push([]);
              continue;
            }
            const group = groups[groups.length - 1];
            if (group && (!group.length || nearPrevious)) {
              group.push(word);
            } else {
              groups.push([word]);
            }
          }
          for (const group of groups) {
            if (!group.length) continue;
            const candidate = textBlock(group);
            if (/\p{L}/u.test(candidate.text)) blocks.push(candidate);
          }
        }
      }
    }
    return blocks;
}

function sameLine(a: Rect, b: Rect) {
  const width = Math.max(0, Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x));
  const height = Math.max(0, Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y));
  return width > Math.min(a.width, b.width) * 0.55 && height > Math.min(a.height, b.height) * 0.55;
}

// Normalize broad dark/light bands without turning every letter into a hard binary edge.
function normalizeRows(image: ImageData) {
  const { data, width, height } = image;
  let lightRows = 0, darkRows = 0;
  let lines = 0, lastInk = -10;
  const dark = new Uint8Array(height);
  const stride = Math.max(1, Math.floor(width / 64));
  for (let y = 0; y < height; y++) {
    let count = 0;
    for (let x = 0; x < width; x += stride) {
      const i = (y * width + x) * 4;
      if (data[i] * 54 + data[i + 1] * 183 + data[i + 2] * 19 < 128 * 256) count++;
    }
    const fraction = count / Math.ceil(width / stride);
    // On a plain page, count bands of text separated by blank rows.
    const ink = darkRows > lightRows ? 1 - fraction : fraction;
    if (ink >= 0.05 && ink <= 0.5) {
      if (y - lastInk > 4) lines++;
      lastInk = y;
    }
    if (fraction >= 0.75) darkRows++;
    if (fraction <= 0.25) lightRows++;
    dark[y] = fraction > 0.5 ? 1 : 0;
  }
  // A dark page with light text is much cheaper to recognize as dark ink on paper.
  // A tight crop around bold lettering leaves fewer solid background rows.
  const darkRatio = height < 300 ? 0.4 : 0.65;
  if (darkRows >= height * darkRatio && lightRows <= height * 0.03) {
    for (let i = 0; i < data.length; i += 4) {
      data[i] = 255 - data[i];
      data[i + 1] = 255 - data[i + 1];
      data[i + 2] = 255 - data[i + 2];
    }
    return { mode: "inverted", lines };
  }
  // Keep the original colors on side-by-side panels, where a row has no dominant polarity.
  if (Math.min(lightRows, darkRows) < height * 0.1 || lightRows + darkRows < height * 0.83) {
    return { mode: "original", lines };
  }
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const i = (y * width + x) * 4;
      const light = (data[i] * 54 + data[i + 1] * 183 + data[i + 2] * 19) >> 8;
      const value = ((dark[y] ? 255 - light : light) - 128) * 1.45 + 128;
      data[i] = data[i + 1] = data[i + 2] = value;
    }
  }
  return { mode: "bands", lines };
}

// Look for solid dark/colored backgrounds, not individual dark strokes on paper.
// Restrict the extra light-text pass to their bounding box with some context.
function lightTextRegion(image: ImageData, scale: number, threshold: number) {
  const { width, height, data } = image;
  const step = Math.max(2, Math.round(3 * scale));
  let left = width, right = 0, top = height, bottom = 0;
  const dark = (x: number, y: number) => {
    for (let row = y - step; row <= y + step; row += Math.max(1, step >> 1)) {
      for (let col = x - step; col <= x + step; col += Math.max(1, step >> 1)) {
        const i = (row * width + col) * 4;
        if (data[i] * 54 + data[i + 1] * 183 + data[i + 2] * 19 >= threshold * 256) return false;
      }
    }
    return true;
  };
  for (let y = step; y < height - step; y += step) {
    for (let x = step; x < width - step; x += step) {
      if (!dark(x, y)) continue;
      left = Math.min(left, x);
      right = Math.max(right, x);
      top = Math.min(top, y);
      bottom = Math.max(bottom, y);
    }
  }
  if (!right) return null;
  const margin = Math.ceil(18 * scale);
  const x = Math.max(0, left - margin), y = Math.max(0, top - margin);
  return { x, y, width: Math.min(width, right + margin) - x, height: Math.min(height, bottom + margin) - y };
}

function highlightLightText(image: ImageData, scale: number) {
  const { data, width, height } = image;
  const stride = width + 1;
  const sums = new Uint32Array(stride * (height + 1));
  const luma = new Uint8Array(width * height);
  for (let y = 0; y < height; y++) {
    let row = 0;
    for (let x = 0; x < width; x++) {
      const index = y * width + x;
      const i = index * 4;
      const light = (data[i] * 54 + data[i + 1] * 183 + data[i + 2] * 19) >> 8;
      luma[index] = light;
      row += light;
      sums[(y + 1) * stride + x + 1] = sums[y * stride + x + 1] + row;
    }
  }
  // Compare with the immediate surroundings so white and colored labels survive mixed backgrounds.
  const radius = Math.round(12 * scale);
  for (let y = 0; y < height; y++) {
    const top = Math.max(0, y - radius) * stride;
    const lowerY = Math.min(height, y + radius + 1);
    const bottom = lowerY * stride;
    const rows = lowerY - Math.max(0, y - radius);
    for (let x = 0; x < width; x++) {
      const left = Math.max(0, x - radius);
      const right = Math.min(width, x + radius + 1);
      const total = sums[bottom + right] - sums[bottom + left] - sums[top + right] + sums[top + left];
      const index = y * width + x;
      const value = luma[index] > total / (rows * (right - left)) + 22 ? 0 : 255;
      data[index * 4] = data[index * 4 + 1] = data[index * 4 + 2] = value;
    }
  }
  // The contrast pass also highlights long control borders. Remove them before segmentation.
  const visited = new Uint8Array(width * height);
  const queue = new Int32Array(visited.length);
  for (let start = 0; start < visited.length; start++) {
    if (visited[start] || data[start * 4]) continue;
    let count = 1;
    queue[0] = start;
    visited[start] = 1;
    let minX = width, maxX = 0, minY = height, maxY = 0;
    const enqueue = (index: number) => {
      if (!visited[index] && !data[index * 4]) {
        visited[index] = 1;
        queue[count++] = index;
      }
    };
    for (let i = 0; i < count; i++) {
      const index = queue[i];
      const x = index % width;
      const y = Math.floor(index / width);
      minX = Math.min(minX, x);
      maxX = Math.max(maxX, x);
      minY = Math.min(minY, y);
      maxY = Math.max(maxY, y);
      if (x > 0) enqueue(index - 1);
      if (x < width - 1) enqueue(index + 1);
      if (y > 0) enqueue(index - width);
      if (y < height - 1) enqueue(index + width);
    }
    if (maxX - minX > 100 * scale || maxY - minY > 80 * scale || count > 1400 * scale * scale) {
      for (let i = 0; i < count; i++) {
        const index = queue[i] * 4;
        data[index] = data[index + 1] = data[index + 2] = 255;
      }
    }
  }
}

// Use the height of ink bands for short crops: extra blank margins should not
// change the recognition scale. Small type benefits from more enlargement.
function recognitionScale(image: HTMLCanvasElement) {
  const { width, height } = image;
  const limit = 3200 / Math.max(width, height);
  if (height >= 150 || limit <= 1) return Math.min(2, limit);
  const { data } = image.getContext("2d")!.getImageData(0, 0, width, height);
  let rows = 0;
  const luma = (i: number) => data[i] * 54 + data[i + 1] * 183 + data[i + 2] * 19;
  for (let y = 0; y < height; y++) {
    let edges = 0;
    for (let x = 1; x < width; x++) {
      const i = (y * width + x) * 4;
      if (Math.abs(luma(i) - luma(i - 4)) > 36 * 256) edges++;
    }
    rows = edges >= 6 ? rows + 1 : 0;
    // Avoid fractional scaling of already legible wide lines: it can erase decimal points.
    if (rows >= 18) return limit < 2 ? 1 : 2;
  }
  return Math.min(3, limit);
}

async function recognize(image: HTMLCanvasElement, signal?: AbortSignal): Promise<TextBlock[]> {
  signal?.throwIfAborted();
  const worker = await getWorker();
  signal?.throwIfAborted();
  const scale = recognitionScale(image);
  const width = Math.max(1, Math.round(image.width * scale));
  const height = Math.max(1, Math.round(image.height * scale));
  const padding = 12;
  const [canvas, context] = makeCanvas(
    width + padding * 2,
    height + padding * 2,
  );
  context.fillStyle = "#fff";
  context.fillRect(0, 0, canvas.width, canvas.height);
  context.drawImage(image, padding, padding, width, height);
  try {
    return await readBlocks(worker, image, canvas, context, scale, padding, signal);
  } finally {
    canvas.width = 0;
  }
}

async function readBlocks(worker: Worker, image: HTMLCanvasElement, canvas: HTMLCanvasElement,
  context: CanvasRenderingContext2D, scale: number, padding: number, signal?: AbortSignal) {
  const width = canvas.width - padding * 2, height = canvas.height - padding * 2;
  let light = context.getImageData(padding, padding, width, height);
  const { mode, lines } = normalizeRows(light);
  if (mode !== "original") context.putImageData(light, padding, padding);
  let region = mode === "bands" ? null : lightTextRegion(light, scale, mode === "inverted" ? 128 : 205);
  // Sparse mode is better for scattered UI labels but can omit sentence punctuation.
  const single = image.width > image.height * 3 &&
    (image.height < 72 || (image.height < 150 && lines === 1));
  const page = mode !== "bands" && !region && lines >= 4;
  await worker.setParameters({ tessedit_pageseg_mode: single ? PSM.SINGLE_LINE : page ? PSM.AUTO : PSM.SPARSE_TEXT });
  const read = async (x = 0, y = 0) =>
    extractBlocks((await worker.recognize(canvas, {}, { blocks: true })).data, scale, padding, x, y);
  const direct = await read();
  signal?.throwIfAborted();

  const byPosition = (a: Candidate, b: Candidate) => a.rect.y - b.rect.y || a.rect.x - b.rect.x;
  // Mixed bands can contain buttons of either polarity. Check their original pixels.
  const confident = direct.length > 0 && direct.every(block => block.confidence >= 60);
  if (mode === "bands" || (mode === "inverted" && !confident)) {
    context.drawImage(image, padding, padding, width, height);
    light = context.getImageData(padding, padding, width, height);
    region = lightTextRegion(light, scale, 205);
  }
  if (!region && confident) return direct.sort(byPosition);

  const area = region ?? { x: 0, y: 0, width, height };
  const patch = area.width === width && area.height === height
    ? light : context.getImageData(padding + area.x, padding + area.y, area.width, area.height);
  highlightLightText(patch, scale);
  canvas.width = area.width + padding * 2;
  canvas.height = area.height + padding * 2;
  context.fillStyle = "#fff";
  context.fillRect(0, 0, canvas.width, canvas.height);
  context.putImageData(patch, padding, padding);
  const alternatives = await read(area.x, area.y);
  for (const candidate of alternatives) {
    const matching = direct.filter((item) => sameLine(item.rect, candidate.rect));
    if (matching.length === 0) {
      if (candidate.confidence >= 65) direct.push(candidate);
    } else if (matching.length === 1) {
      const first = matching[0];
      const extraQuote = /^['‘’“”"]/.test(first.text) && first.text.slice(1) === candidate.text &&
        candidate.confidence >= first.confidence - 5;
      if (extraQuote || (candidate.confidence > first.confidence + 8 && candidate.rect.width >= first.rect.width * 0.75)) {
        direct[direct.indexOf(first)] = candidate;
      }
    }
  }
  return direct.sort(byPosition);
}

export async function recognizeScreenshot(image: HTMLCanvasElement, signal?: AbortSignal): Promise<TextBlock[]> {
  signal?.throwIfAborted();
  if (/Windows/.test(navigator.userAgent)) {
    const native = await chineseDocument(image);
    signal?.throwIfAborted();
    if (native.length) return native;
  }
  window.clearTimeout(idleTimer);
  pending++;
  const result = queue.then(() => recognize(image, signal)).finally(() => {
    pending--;
    releaseWhenIdle();
  });
  queue = result.catch(() => {});
  return result;
}
/// <reference types="vite/client" />
