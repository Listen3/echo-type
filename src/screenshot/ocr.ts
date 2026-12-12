import { createWorker, OEM, PSM, type Page, type Symbol as OcrSymbol, type Worker } from "tesseract.js";
import workerPath from "tesseract.js/dist/worker.min.js?url";
import corePath from "tesseract.js-core/tesseract-core-lstm.wasm.js?url";
import { makeCanvas, type Glyph, type Rect, type TextBlock } from "./render";

type Candidate = TextBlock & { confidence: number };
type OcrWord = Glyph & { confidence: number; glyphs: Glyph[]; inkHeight: number };
const iconSymbol = /[\p{So}\p{Sm}\p{Sk}]/u;
const han = /\p{Script=Han}/u;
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
    void createWorker("eng+chi_sim", OEM.LSTM_ONLY, {
      corePath,
      workerPath,
      langPath: new URL("./ocr/", window.location.href).href,
      cacheMethod: "none",
      errorHandler: (error: unknown) => reject(new Error(String(error))),
    }).then(resolve, reject);
  }).catch((error) => {
    engine = undefined;
    throw error;
  });
}

export function warmOcr() {
  void getWorker().catch(() => {});
  releaseWhenIdle();
}

function isTextWord({ text, confidence }: OcrWord) {
  return confidence >= 35 && !iconSymbol.test(text) && !/^[xXvV|<>]{1,3}$/.test(text) &&
    ((text.match(/\p{L}/gu)?.length ?? 0) >= 2 || han.test(text));
}

function closeTo(left: OcrWord, right: OcrWord) {
  return right.rect.x - left.rect.x - left.rect.width <= Math.max(3, Math.min(left.rect.height, right.rect.height) * 0.85);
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
  return gap <= Math.max(4, smaller * 1.25) &&
    (bigger <= smaller * 1.45 || gap <= Math.max(4, smaller * 0.6));
}

function extractBlocks(data: Page, scale: number, padding: number): Candidate[] {
    function fromBox({ x0, y0, x1, y1 }: OcrSymbol["bbox"]): Rect {
      const x = Math.floor((x0 - padding) / scale);
      const y = Math.floor((y0 - padding) / scale);
      return { x, y, width: Math.ceil((x1 - padding) / scale) - x,
        height: Math.ceil((y1 - padding) / scale) - y };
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
          for (const [index, word] of words.entries()) {
            const previousWord = words[index - 1];
            const nextWord = words[index + 1];
            const tiedToText = (previousWord && isTextWord(previousWord) && closeTo(previousWord, word)) ||
              (nextWord && isTextWord(nextWord) && closeTo(word, nextWord));
            const inHanPhrase = han.test(word.text) && !iconSymbol.test(word.text) &&
              ((previousWord && han.test(previousWord.text) && closeTo(previousWord, word)) ||
                (nextWord && han.test(nextWord.text) && closeTo(word, nextWord)));
            const inPhrase = tiedToText && line.confidence >= 45 && /^\p{L}{4,}$/u.test(word.text);
            const keep = isTextWord(word) || inHanPhrase || inPhrase || (tiedToText && word.confidence >= 55 &&
              /^(?:[AIai][,.!?]?|[\d.,:%/+-]+)$/u.test(word.text));
            if (!keep) {
              // End the group at a rejected token so its bounds never join two labels.
              if (groups[groups.length - 1]?.length) groups.push([]);
              continue;
            }
            const group = groups[groups.length - 1];
            const previous = group?.[group.length - 1];
            if (group && !previous) {
              group.push(word);
            } else if (group && previous && joinsLabel(previous, word)) {
              group.push(word);
            } else {
              groups.push([word]);
            }
          }
          for (const group of groups) {
            if (!group.length) continue;
            const text = group.map((word) => word.text).join(" ")
              .replace(/(\p{Script=Han})\s+(?=\p{Script=Han})/gu, "$1");
            if (!/\p{L}/u.test(text)) continue;
            const rects = group.map((word) => word.rect);
            const x = Math.min(...rects.map((rect) => rect.x));
            const y = Math.min(...rects.map((rect) => rect.y));
            blocks.push({
              text, words: rects, glyphs: group.flatMap((word) => word.glyphs),
              confidence: group.reduce((sum, word) => sum + word.confidence, 0) / group.length,
              rect: {
                x, y,
                width: Math.max(...rects.map((rect) => rect.x + rect.width)) - x,
                height: Math.max(...rects.map((rect) => rect.y + rect.height)) - y,
              },
            });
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
  const dark = new Uint8Array(height);
  const stride = Math.max(1, Math.floor(width / 64));
  for (let y = 0; y < height; y++) {
    let count = 0;
    for (let x = 0; x < width; x += stride) {
      const i = (y * width + x) * 4;
      if (data[i] * 54 + data[i + 1] * 183 + data[i + 2] * 19 < 128 * 256) count++;
    }
    const fraction = count / Math.ceil(width / stride);
    if (fraction >= 0.75) darkRows++;
    if (fraction <= 0.25) lightRows++;
    dark[y] = fraction > 0.5 ? 1 : 0;
  }
  // Keep the original colors on side-by-side panels, where a row has no dominant polarity.
  if (Math.min(lightRows, darkRows) < height * 0.1 || lightRows + darkRows < height * 0.83) return false;
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const i = (y * width + x) * 4;
      const light = (data[i] * 54 + data[i + 1] * 183 + data[i + 2] * 19) >> 8;
      const value = ((dark[y] ? 255 - light : light) - 128) * 1.45 + 128;
      data[i] = data[i + 1] = data[i + 2] = value;
    }
  }
  return true;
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

async function recognize(image: HTMLCanvasElement, signal?: AbortSignal): Promise<TextBlock[]> {
  signal?.throwIfAborted();
  const worker = await getWorker();
  signal?.throwIfAborted();
  const scale = Math.min(image.height < 150 ? 3 : 2, 3200 / Math.max(image.width, image.height));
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
  const mode = image.height < 72 && image.width > image.height * 3 ? PSM.SINGLE_LINE : PSM.SPARSE_TEXT;
  await worker.setParameters({ tessedit_pageseg_mode: mode });
  const read = async () => extractBlocks((await worker.recognize(canvas, {}, { blocks: true })).data, scale, padding);
  let light = context.getImageData(padding, padding, width, height);
  const normalized = normalizeRows(light);
  if (normalized) context.putImageData(light, padding, padding);
  const direct = await read();
  signal?.throwIfAborted();

  // Use a second polarity for light labels, including small white text on colored controls.
  if (normalized) {
    context.drawImage(image, padding, padding, width, height);
    light = context.getImageData(padding, padding, width, height);
  }
  highlightLightText(light, scale);
  context.fillRect(0, 0, canvas.width, canvas.height);
  context.putImageData(light, padding, padding);
  const alternatives = await read();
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
  return direct.sort((a, b) => a.rect.y - b.rect.y || a.rect.x - b.rect.x);
}

export function recognizeScreenshot(image: HTMLCanvasElement, signal?: AbortSignal): Promise<TextBlock[]> {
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
