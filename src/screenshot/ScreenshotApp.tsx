import { useEffect, useRef, useState } from "react";
import type { PointerEvent } from "react";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../shared/ipc";
import { decodeScreenshot, renderTranslation, type Rect } from "./render";

type Point = { x: number; y: number };
type Drag = { start: Point; end: Point };

function selection({ start, end }: Drag): Rect {
  return {
    x: Math.min(start.x, end.x), y: Math.min(start.y, end.y),
    width: Math.abs(end.x - start.x), height: Math.abs(end.y - start.y),
  };
}

function point(event: PointerEvent<HTMLElement>): Point {
  const rect = event.currentTarget.getBoundingClientRect();
  return {
    x: Math.max(0, Math.min(rect.width, event.clientX - rect.left)),
    y: Math.max(0, Math.min(rect.height, event.clientY - rect.top)),
  };
}

export function ScreenshotApp() {
  const [active, setActive] = useState(false);
  const [drag, setDrag] = useState<Drag | null>(null);
  const [rect, setRect] = useState<Rect | null>(null);
  const [bitmap, setBitmap] = useState<HTMLCanvasElement | null>(null);
  const [overflow, setOverflow] = useState<string[]>([]);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [failed, setFailed] = useState(0);
  const running = useRef(false);
  const start = useRef<Point | null>(null);
  const selected = useRef(false);
  const canBlur = useRef(false);
  const recognition = useRef<AbortController | null>(null);

  useEffect(() => {
    function dismiss() {
      if (!running.current) return;
      running.current = selected.current = canBlur.current = false;
      start.current = null;
      recognition.current?.abort();
      recognition.current = null;
      setActive(false);
      setDrag(null);
      setRect(null);
      setBitmap(null);
      setOverflow([]);
      setStatus("");
      setError("");
      setFailed(0);
      void ipc.dismissScreenshot();
    }
    const subscription = listen("screenshot:begin", () => {
      running.current = true;
      setActive(true);
      // Initialize the local engine while the user is drawing the selection.
      void import("./ocr").then(({ warmOcr }) => warmOcr()).catch(() => {});
    });
    void subscription.then(() => ipc.screenshotReady());
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape" || selected.current) dismiss();
    };
    const click = () => { if (selected.current) dismiss(); };
    const blur = () => { if (canBlur.current) dismiss(); };
    window.addEventListener("keydown", key, true);
    window.addEventListener("pointerdown", click, true);
    window.addEventListener("blur", blur);
    return () => {
      void subscription.then((stop) => stop());
      window.removeEventListener("keydown", key, true);
      window.removeEventListener("pointerdown", click, true);
      window.removeEventListener("blur", blur);
    };
  }, []);

  function beginDrag(event: PointerEvent<HTMLElement>) {
    if (event.button !== 0) return;
    start.current = point(event);
    event.currentTarget.setPointerCapture(event.pointerId);
    setDrag({ start: start.current, end: start.current });
  }

  function moveDrag(event: PointerEvent<HTMLElement>) {
    if (start.current) setDrag({ start: start.current, end: point(event) });
  }

  async function finishDrag(event: PointerEvent<HTMLElement>) {
    if (!start.current) return;
    const area = selection({ start: start.current, end: point(event) });
    start.current = null;
    setDrag(null);
    if (area.width < 8 || area.height < 8) return;

    const { width: viewportWidth, height: viewportHeight } = event.currentTarget.getBoundingClientRect();
    const controller = new AbortController();
    recognition.current = controller;
    selected.current = true;
    setRect(area);
    setStatus("识别中");
    try {
      const original = await decodeScreenshot(await ipc.cropScreenshot({ ...area, viewportWidth, viewportHeight }));
      if (controller.signal.aborted) return;
      canBlur.current = true;
      setBitmap(original);
      const entries = await (await import("./ocr")).recognizeScreenshot(original, controller.signal);
      if (controller.signal.aborted) return;
      if (!entries.length) throw new Error("未识别到文字，请框选更清晰的区域");
      setStatus("翻译中");
      const result = await ipc.translateScreenshot(entries.map(({ text }) => text));
      if (controller.signal.aborted) return;
      const rendered = renderTranslation(original, entries, result);
      setBitmap(rendered.canvas);
      setOverflow(rendered.overflow);
      setFailed(result.filter((translation) => translation === null).length);
      setStatus("");
    } catch (reason) {
      if (controller.signal.aborted) return;
      canBlur.current = true;
      setStatus("");
      setError(String(reason));
    }
  }

  if (!active) return null;

  if (!rect) {
    const outline = drag && selection(drag);
    return (
      <main
        aria-label="框选截图区域"
        className="relative h-full w-full overflow-hidden cursor-crosshair select-none touch-none"
        onPointerDown={beginDrag}
        onPointerMove={moveDrag}
        onPointerUp={(event) => void finishDrag(event)}
        onPointerCancel={() => { start.current = null; setDrag(null); }}
        onContextMenu={(event) => event.preventDefault()}
      >
        {outline ? (
          <div className="pointer-events-none absolute border border-sky-300" style={{
            left: outline.x, top: outline.y, width: outline.width, height: outline.height,
            boxShadow: "0 0 0 100vmax #02061770",
          }} />
        ) : <div className="pointer-events-none absolute inset-0 bg-slate-950/40" />}
      </main>
    );
  }

  const above = rect.y;
  const below = window.innerHeight - rect.y - rect.height;
  const showAbove = below < 120 && above > below;
  const available = showAbove ? above : below;
  const height = Math.min(200, Math.max(72, available - 12));
  const width = Math.min(392, window.innerWidth - 16);
  return (
    <main aria-label="原位截图翻译" className="relative h-full w-full overflow-hidden select-none"
      onContextMenu={(event) => event.preventDefault()}>
      <div className="absolute" style={{ left: rect.x, top: rect.y, width: rect.width, height: rect.height }}>
        {bitmap && <canvas
          aria-label={status || error ? "截图原图" : "截图原位译图"}
          className="block h-full w-full"
          width={bitmap.width}
          height={bitmap.height}
          ref={(canvas) => { canvas?.getContext("2d")?.drawImage(bitmap, 0, 0); }}
        />}
        {status && (
          <div role="status" aria-label={status}
            className="absolute inset-0 grid place-items-center bg-slate-950/35 text-white">
            <span className="size-4 max-h-full max-w-full animate-spin rounded-full border-2 border-white/40 border-t-white" />
          </div>
        )}
      </div>
      {overflow.length > 0 && (
        <div aria-label="完整译文"
          className="absolute space-y-2 overflow-auto overscroll-contain rounded-md bg-slate-950/95 px-3 py-2 text-xs leading-relaxed text-white shadow-lg"
          style={{
            left: Math.max(8, Math.min(rect.x, window.innerWidth - width - 8)),
            width,
            maxHeight: height,
            ...(showAbove
              ? { bottom: Math.min(window.innerHeight - height - 8, window.innerHeight - rect.y + 6) }
              : { top: Math.min(window.innerHeight - height - 8, rect.y + rect.height + 6) }),
          }}>
          {overflow.map((text, index) => (
            <p key={index} className="whitespace-pre-wrap [overflow-wrap:anywhere]">{text}</p>
          ))}
        </div>
      )}
      {error && (
        <p role="alert" className="absolute m-0 max-w-72 break-words rounded-md bg-slate-950 p-2 text-xs text-white"
          style={{
            left: Math.max(8, Math.min(rect.x, window.innerWidth - 296)),
            top: Math.max(8, Math.min(rect.y, window.innerHeight - 76)),
          }}>
          {error}
        </p>
      )}
      {failed > 0 && (
        <p role="status" className="absolute rounded bg-slate-950/90 px-2 py-1 text-xs text-white"
          style={{ left: Math.max(8, rect.x), top: Math.max(8, rect.y - 26) }}>
          {failed} 处翻译失败，已保留原文
        </p>
      )}
    </main>
  );
}
