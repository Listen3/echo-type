import { env, InferenceSession, Tensor } from "onnxruntime-web/wasm";
import wasm from "onnxruntime-web/ort-wasm-simd-threaded.wasm?url";
import type { Rect } from "./render";
import type { Recognition } from "./textLines";

env.wasm.numThreads = 1;
env.wasm.wasmPaths = { wasm: new URL(wasm, self.location.href).href };

const options = { executionProviders: ["wasm"], enableCpuMemArena: false, enableMemPattern: false };
async function load() {
  const base = new URL("/ocr/", self.location.href);
  const dict = await (await fetch(new URL("dict.txt", base))).text();
  const chars = ["", ...dict.trimEnd().split(/\r?\n/), " "];
  const det = await InferenceSession.create(base + "PP-OCRv6_det_tiny.onnx", options);
  const rec = await InferenceSession.create(base + "PP-OCRv6_rec_tiny.onnx", options);
  return { det, rec, chars };
}

const canvas = new OffscreenCanvas(1, 1);
const ctx = canvas.getContext("2d", { willReadFrequently: true })!;

// Both models take BGR planes in [-1,1]. Only resize the active region of
// the row; the recognizer's unused columns are zero-padding.
function pixels(image: ImageBitmap, rect: Rect, width: number, height: number, stride = width, padding = 0) {
  canvas.width = width;
  canvas.height = height;
  ctx.drawImage(image, rect.x, rect.y, rect.width, rect.height, 0, padding, width, height - 2 * padding);
  const { data } = ctx.getImageData(0, 0, width, height);
  if (padding) {
    const bg = data.slice(4 * width * padding, 4 * width * padding + 4);
    for (let i = 0; i < width * padding; i++) {
      data.set(bg, 4 * i);
      data.set(bg, 4 * (width * height - 1 - i));
    }
  }
  const plane = height * stride;
  const input = new Float32Array(plane * 3);
  for (let y = 0, i = 0; y < height; y++) {
    for (let j = y * stride; j < y * stride + width; j++, i += 4) {
      input[j] = data[i + 2] / 127.5 - 1;
      input[j + plane] = data[i + 1] / 127.5 - 1;
      input[j + 2 * plane] = data[i] / 127.5 - 1;
    }
  }
  return new Tensor("float32", input, [1, 3, height, stride]);
}

// Tight single-line selections can collapse to a 32px tall detector input.
// Use the visible strokes directly, unless there is a gap between controls.
function singleLine(image: ImageBitmap) {
  const { width, height } = image;
  if (height > 200 || width > 3200) return;
  canvas.width = width;
  canvas.height = height;
  ctx.drawImage(image, 0, 0);
  const { data } = ctx.getImageData(0, 0, width, height);
  const columns = new Uint8Array(width);
  let top = height, bottom = -1;
  for (let y = 0; y < height; y++) {
    let edges = 0;
    for (let x = 1; x < width; x++) {
      const i = (y * width + x) * 4;
      if (Math.abs(data[i + 1] - data[i - 3]) > 40) {
        edges++;
        columns[x] = 1;
      }
    }
    if (edges < 5) continue;
    // A single blank scanline can separate two tightly spaced lines.
    if (bottom >= 0 && y > bottom + 1) return;
    top = Math.min(top, y);
    bottom = y;
  }
  const h = bottom - top + 1;
  if (h < 8) return;
  const left = columns.indexOf(1), right = columns.lastIndexOf(1);
  let gap = 0;
  for (let x = left; x <= right; x++) {
    gap = columns[x] ? 0 : gap + 1;
    if (gap > h * 1.35) return;
  }
  const x = Math.max(0, left - 4), y = Math.max(0, top - 2);
  return { x, y, width: Math.min(width, right + 4) - x, height: Math.min(height, bottom + 3) - y };
}

async function run(session: InferenceSession, input: Tensor) {
  const output = await session.run({ [session.inputNames[0]]: input });
  input.dispose();
  return output;
}

// PP-OCR's detection map marks the interior of each text line. Screen
// text is horizontal, so we can expand connected regions as rectangles.
function regions(map: Float32Array, w: number, h: number, image: Rect) {
  const rects: Rect[] = [];
  const queue = new Int32Array(map.length);
  for (let start = 0; start < map.length; start++) {
    if (map[start] < 0.3) continue;
    let left = w, right = 0, top = h, bottom = 0, count = 0, score = 0;
    const visit = (i: number) => {
      if (!(map[i] >= 0.3)) return;
      score += map[i];
      map[i] = 0;
      queue[count++] = i;
    };
    visit(start);
    for (let k = 0; k < count; k++) {
      const i = queue[k], x = i % w, y = Math.floor(i / w);
      left = Math.min(left, x);
      top = Math.min(top, y);
      right = Math.max(right, x + 1);
      bottom = Math.max(bottom, y + 1);
      if (x) visit(i - 1);
      if (x + 1 < w) visit(i + 1);
      visit(i - w);
      visit(i + w);
    }
    const dx = right - left, dy = bottom - top;
    if (dx < 3 || dy < 3 || score < dx * dy * 0.42) continue;
    const pad = 0.8 * dx * dy / (dx + dy);
    const x = Math.max(0, Math.round((left - pad) * image.width / w));
    const y = Math.max(0, Math.round((top - pad) * image.height / h));
    const x2 = Math.min(image.width, Math.round((right + pad) * image.width / w));
    const y2 = Math.min(image.height, Math.round((bottom + pad) * image.height / h));
    rects.push({ x, y: y + image.y, width: x2 - x, height: y2 - y });
  }
  return rects;
}

// Split high-resolution pages vertically. Each band sees complete lines at
// its boundaries, while only the band owning the line center emits it.
async function detect(det: InferenceSession, image: ImageBitmap) {
  const { width, height } = image;
  const scale = Math.min(height < 110 ? 1.5 : 1, 2240 / width);
  const dim = (n: number) => 32 * Math.max(1, Math.round(n * scale / 32));
  const w = dim(width);
  const bands = Math.ceil(w * height * scale / 1_100_000);
  const boxes: Rect[] = [];
  for (let i = 0; i < bands; i++) {
    const start = Math.round(i * height / bands), end = Math.round((i + 1) * height / bands);
    const y = Math.max(0, start - 64);
    const crop = { x: 0, y, width, height: Math.min(height, end + 64) - y };
    const h = dim(crop.height);
    const map = await run(det, pixels(image, crop, w, h));
    for (const rect of regions(map[det.outputNames[0]].data as Float32Array, w, h, crop)) {
      const middle = rect.y + rect.height / 2;
      if (middle >= start && middle < end) boxes.push(rect);
    }
  }
  // Adjacent lines share detector padding. Descenders from the upper
  // line otherwise appear as accents over the lower one.
  boxes.sort((a, b) => a.y - b.y || a.x - b.x);
  for (const [i, a] of boxes.entries()) {
    for (let j = i + 1; j < boxes.length && boxes[j].y < a.y + a.height; j++) {
      const b = boxes[j];
      const overlap = a.y + a.height - b.y;
      if (overlap > Math.min(a.height, b.height) * 0.45 ||
          Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x) < Math.min(a.width, b.width) / 2) continue;
      const trim = Math.ceil(overlap / 2) + 1;
      a.height -= Math.floor(overlap / 2);
      b.y += trim;
      b.height -= trim;
    }
  }
  return boxes;
}

function decode(output: InferenceSession.OnnxValueMapType, chars: string[], rect: Rect, width: number): Recognition {
  // ArgMax runs in the model, so each step transfers one label and score
  // instead of the distribution over all 6906 classes.
  const scores = output.probs.data as Float32Array;
  const ids = output.ids.data as BigInt64Array;
  let text = "", confidence = 0, last = 0;
  const centers: number[] = [];
  for (let i = 0; i < scores.length; i++) {
    const best = Number(ids[i]);
    // CTC repeats adjacent labels. A blank between them starts a new character.
    if (best && best !== last) {
      text += chars[best];
      centers.push(rect.x + (i + 0.5) * 8 * rect.width / width);
      confidence += scores[i];
    }
    last = best;
  }
  return { rect, text, centers, confidence: confidence / Math.max(1, text.length) };
}

const models = load();
async function recognize(image: ImageBitmap) {
  const { det, rec, chars } = await models;
  const single = singleLine(image);
  const boxes = single ? [single] : await detect(det, image);
  const rows: Recognition[] = [];
  for (const box of boxes) {
    const read = async (padding: number) => {
      const width = Math.max(1, Math.min(3072, Math.ceil(box.width * (48 - padding * 2) / box.height)));
      // Leave blank CTC steps after the last letter, especially for repeated
      // letters and periods. Reuse the same input shape for nearby widths.
      const stride = Math.max(320, single ? width : Math.ceil((width + 12) / 32) * 32);
      const scores = await run(rec, pixels(image, box, width, 48, stride, padding));
      return decode(scores, chars, box, width);
    };
    let row = await read(0);
    if (/[A-Za-z][—-]\p{Script=Han}/u.test(row.text)) {
      const padded = await read(11);
      if (padded.text.replace(/\s/g, "") === row.text.replace(/[—-]/, "一").replace(/\s/g, "")) row = padded;
    }
    if (row.confidence >= 0.55) rows.push(row);
  }
  return rows;
}

function report(error: unknown) {
  self.postMessage({ error: String(error) });
}
models.catch(report);
self.onmessage = ({ data }: MessageEvent<ImageBitmap>) => {
  recognize(data).then(rows => self.postMessage({ rows }), report).finally(() => data.close());
};
