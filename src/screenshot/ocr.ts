import { textLines, type Recognition } from "./textLines";
import type { TextLine } from "./render";

let worker: Worker | undefined;
let timer: number | undefined;
let cancel: (() => void) | undefined;

function release() {
  window.clearTimeout(timer);
  worker?.terminate();
  worker = undefined;
}

function start() {
  const instance = new Worker(new URL("./paddle.worker.ts", import.meta.url), { type: "module" });
  instance.onerror = instance.onmessage = () => {
    if (worker === instance) release();
  };
  worker = instance;
  return instance;
}

// Warm up only while selecting a local screenshot. Terminating the worker
// releases the WASM heap, both models, and any scratch canvases.
export function warmOcr() {
  if (cancel) return;
  if (!worker) start();
  window.clearTimeout(timer);
  timer = window.setTimeout(release, 30_000);
}

export async function recognizeScreenshot(image: HTMLCanvasElement, signal?: AbortSignal): Promise<TextLine[]> {
  signal?.throwIfAborted();
  cancel?.();
  window.clearTimeout(timer);
  const engine = worker ?? start();
  const rows = await new Promise<Recognition[]>((resolve, reject) => {
    const finish = (error?: unknown, rows?: Recognition[]) => {
      if (cancel !== abort) return;
      signal?.removeEventListener("abort", abort);
      engine.onmessage = engine.onerror = null;
      cancel = undefined;
      if (!rows) {
        release();
        reject(error instanceof Error ? error : new Error(String(error || "本地文字识别失败")));
      } else {
        timer = window.setTimeout(release, 30_000);
        resolve(rows);
      }
    };
    const abort = () => finish(new DOMException("截图已取消", "AbortError"));
    cancel = abort;
    signal?.addEventListener("abort", abort, { once: true });
    engine.onerror = event => finish(event.message);
    engine.onmessage = ({ data }) => finish(data.error, data.rows);
    createImageBitmap(image).then(bitmap => {
      if (cancel !== abort) return bitmap.close();
      engine.postMessage(bitmap, [bitmap]);
    }).catch(finish);
  });
  return textLines(image, rows);
}
