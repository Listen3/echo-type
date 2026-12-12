import { useEffect, useRef, useState } from "react";
import type { PointerEvent } from "react";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../shared/ipc";
import type { ScreenshotTranslateMode } from "../shared/types";
import { groupWrappedLines } from "./paragraphs";
import { createTranslationRenderer, decodeScreenshot, type Rect } from "./render";

type Point = { x: number; y: number };
type Drag = { start: Point; end: Point };

function formatError(reason: unknown): string {
  if (reason instanceof Error && reason.message) return reason.message;
  return String(reason).replace(/^Error:\s*/i, "");
}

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
  const preview = useRef<HTMLCanvasElement>(null);
  const [partial, setPartial] = useState(false);
  const [overflow, setOverflow] = useState<string[]>([]);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [failed, setFailed] = useState(0);
  const running = useRef(false);
  const start = useRef<Point | null>(null);
  const selected = useRef(false);
  const canBlur = useRef(false);
  const recognition = useRef<AbortController | null>(null);
  const modeRef = useRef<ScreenshotTranslateMode>("local");
  const sessionSeq = useRef(0);

  useEffect(() => {
    function dismiss() {
      if (!running.current) return;
      sessionSeq.current += 1;
      running.current = selected.current = canBlur.current = false;
      start.current = null;
      recognition.current?.abort();
      recognition.current = null;
      if (preview.current) {
        preview.current.width = 0;
        preview.current.height = 0;
      }
      setActive(false);
      setDrag(null);
      setRect(null);
      setPartial(false);
      setOverflow([]);
      setStatus("");
      setError("");
      setFailed(0);
      void ipc.dismissScreenshot();
    }
    const subscription = listen<{ mode?: ScreenshotTranslateMode } | null>("screenshot:begin", (event) => {
      sessionSeq.current += 1;
      modeRef.current = event.payload?.mode ?? "local";
      running.current = true;
      setActive(true);
      if (modeRef.current === "local") {
        // Initialize the local engine while the user is drawing the selection.
        void import("./ocr").then(({ warmOcr }) => warmOcr()).catch(() => {});
      }
    });
    const capturedSub = listen("screenshot:captured", () => {
      if (running.current && selected.current) {
        canBlur.current = true;
      }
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
      void capturedSub.then((stop) => stop());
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
    const seq = sessionSeq.current;
    recognition.current = controller;
    selected.current = true;
    setRect(area);

    if (modeRef.current === "cloud") {
      setStatus("翻译中");
      try {
        const bytes = await ipc.translateScreenshotCloud({ ...area, viewportWidth, viewportHeight });
        if (controller.signal.aborted || seq !== sessionSeq.current) return;
        canBlur.current = true;
        const translated = await decodeScreenshot(bytes);
        if (controller.signal.aborted || seq !== sessionSeq.current) {
          translated.width = 0;
          translated.height = 0;
          return;
        }
        const canvas = preview.current!;
        canvas.width = translated.width;
        canvas.height = translated.height;
        canvas.getContext("2d")!.drawImage(translated, 0, 0);
        translated.width = 0;
        translated.height = 0;
        setStatus("");
      } catch (reason) {
        if (controller.signal.aborted || seq !== sessionSeq.current) return;
        canBlur.current = true;
        setStatus("");
        setError(formatError(reason));
      }
      return;
    }

    setStatus("识别中");
    try {
      const original = await decodeScreenshot(await ipc.cropScreenshot({ ...area, viewportWidth, viewportHeight }));
      if (controller.signal.aborted || seq !== sessionSeq.current) {
        original.width = 0;
        original.height = 0;
        return;
      }
      canBlur.current = true;
      const canvas = preview.current!;
      canvas.width = original.width;
      canvas.height = original.height;
      canvas.getContext("2d")!.drawImage(original, 0, 0);
      const lines = await (await import("./ocr")).recognizeScreenshot(original, controller.signal);
      if (controller.signal.aborted || seq !== sessionSeq.current) return;
      if (!lines.length) throw new Error("未识别到文字，请框选更清晰的区域");
      const entries = groupWrappedLines(lines);
      setStatus("翻译中");
      const renderer = createTranslationRenderer(original, entries);
      let frame = 0;
      const result = await ipc.translateScreenshot(entries.map(({ text }) => text), (index, text) => {
        if (controller.signal.aborted || seq !== sessionSeq.current || entries.length === 1) return;
        renderer.update(index, text);
        if (!frame) frame = requestAnimationFrame(() => {
          frame = 0;
          if (controller.signal.aborted || seq !== sessionSeq.current) return;
          renderer.draw(canvas);
          setPartial(true);
        });
      }).finally(() => cancelAnimationFrame(frame));
      if (controller.signal.aborted || seq !== sessionSeq.current) return;
      // The final reply also covers messages still in transit on the progress channel.
      result.forEach((text, index) => { if (text) renderer.update(index, text); });
      renderer.draw(canvas);
      setOverflow(renderer.overflow.filter(Boolean));
      setFailed(result.filter((translation) => translation === null).length);
      setStatus("");
    } catch (reason) {
      if (controller.signal.aborted || seq !== sessionSeq.current) return;
      canBlur.current = true;
      setStatus("");
      setError(formatError(reason));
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
        <canvas
          aria-label={status || error ? "截图原图" : "截图原位译图"}
          className="block h-full w-full"
          ref={preview}
        />
        {status && (
          <div role="status" aria-label={status}
            className={partial
              ? "absolute right-0 top-0 grid size-5 place-items-center rounded-full bg-slate-950/65 text-white"
              : "absolute inset-0 grid place-items-center bg-slate-950/35 text-white"}>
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
