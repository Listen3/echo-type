import { useEffect, useRef, useState } from "react";
import type { PointerEvent } from "react";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../shared/ipc";
import type { ScreenshotTranslateMode } from "../shared/types";
import { groupWrappedLines } from "./paragraphs";
import { createTranslationRenderer, decodeScreenshot, type Rect } from "./render";

type Point = { x: number; y: number };
type Drag = {
  pointerId: number;
  bounds: DOMRect;
  start: Point;
  end: Point;
  frame: number;
  dpr: number;
  layerSize: number;
};

function formatError(reason: unknown): string {
  if (reason instanceof Error && reason.message) return reason.message;
  return String(reason).replace(/^Error:\s*/i, "");
}

function selection(start: Point, end: Point): Rect {
  return {
    x: Math.min(start.x, end.x), y: Math.min(start.y, end.y),
    width: Math.abs(end.x - start.x), height: Math.abs(end.y - start.y),
  };
}

function point(event: PointerEvent<HTMLElement>, rect: DOMRect): Point {
  return {
    x: Math.max(0, Math.min(rect.width, event.clientX - rect.left)),
    y: Math.max(0, Math.min(rect.height, event.clientY - rect.top)),
  };
}

// Move solid layers instead of repainting a viewport-sized shadow on every frame.
function drawSelection(target: HTMLElement, { bounds, start, end, dpr, layerSize }: Drag) {
  const area = selection(start, end);
  if (!area.width || !area.height) {
    target.style.backgroundColor = "";
    for (const layer of target.children) (layer as HTMLElement).style.transform = "scale(0)";
    return;
  }
  target.style.backgroundColor = "transparent";
  const x = Math.floor(area.x * dpr) / dpr, y = Math.floor(area.y * dpr) / dpr;
  const right = Math.min(bounds.width, Math.ceil((area.x + area.width) * dpr) / dpr);
  const bottom = Math.min(bounds.height, Math.ceil((area.y + area.height) * dpr) / dpr);
  const width = right - x, height = bottom - y;
  const stroke = Math.round(dpr) / dpr;
  const place = (i: number, left: number, top: number, w: number, h: number) => {
    const layer = target.children[i] as HTMLElement;
    layer.style.transform = `translate3d(${left}px,${top}px,0) scale(${w / layerSize},${h / layerSize})`;
  };
  place(0, 0, 0, bounds.width, y);
  place(1, 0, bottom, bounds.width, bounds.height - bottom);
  place(2, 0, y, x, height);
  place(3, right, y, bounds.width - right, height);
  place(4, x, y, width, stroke);
  place(5, x, bottom - stroke, width, stroke);
  place(6, x, y, stroke, height);
  place(7, right - stroke, y, stroke, height);
}

function RegionSelector({ onSelect }: { onSelect: (area: Rect, bounds: DOMRect) => void }) {
  const drag = useRef<Drag | null>(null);

  useEffect(() => {
    return () => {
      if (drag.current) cancelAnimationFrame(drag.current.frame);
    };
  }, []);

  function begin(event: PointerEvent<HTMLElement>) {
    if (event.button !== 0 || drag.current) return;
    const target = event.currentTarget;
    const bounds = target.getBoundingClientRect();
    const start = point(event, bounds);
    target.setPointerCapture(event.pointerId);
    // The compositor snaps each layer to device pixels before scaling. A 1 CSS px
    // layer becomes 2 physical pixels at 150%, stretching its final size by 33%.
    const dpr = window.devicePixelRatio;
    const layerSize = Math.round(96 * dpr) / dpr;
    target.style.setProperty("--layer-size", `${layerSize}px`);
    drag.current = { pointerId: event.pointerId, bounds, start, end: start, frame: 0, dpr, layerSize };
  }

  function move(event: PointerEvent<HTMLElement>) {
    const current = drag.current;
    if (!current || current.pointerId !== event.pointerId) return;
    current.end = point(event, current.bounds);
    if (current.frame) return;
    const target = event.currentTarget;
    current.frame = requestAnimationFrame(() => {
      current.frame = 0;
      drawSelection(target, current);
    });
  }

  function finish(event: PointerEvent<HTMLElement>) {
    const current = drag.current;
    if (!current || current.pointerId !== event.pointerId) return;
    drag.current = null;
    cancelAnimationFrame(current.frame);
    // The final pointer position can be newer than the last frame we painted.
    const area = selection(current.start, point(event, current.bounds));
    if (event.type === "pointerup" && area.width >= 8 && area.height >= 8) {
      onSelect(area, current.bounds);
    } else {
      drawSelection(event.currentTarget, { ...current, end: current.start });
    }
  }

  return (
    <main
      aria-label="框选截图区域"
      className="relative h-full w-full overflow-hidden cursor-crosshair select-none touch-none bg-slate-950/40"
      onPointerDown={begin}
      onPointerMove={move}
      onPointerUp={finish}
      onPointerCancel={finish}
      onLostPointerCapture={finish}
      onContextMenu={(event) => event.preventDefault()}
    >
      {Array.from({ length: 8 }, (_, i) => (
        <div
          key={i}
          className={`pointer-events-none absolute top-0 left-0 size-[var(--layer-size)] origin-top-left will-change-transform ${i < 4 ? "bg-[#02061770]" : "bg-sky-300"}`}
          style={{ transform: "scale(0)" }}
        />
      ))}
    </main>
  );
}

export function ScreenshotApp() {
  const [active, setActive] = useState(false);
  const [rect, setRect] = useState<Rect | null>(null);
  const preview = useRef<HTMLCanvasElement>(null);
  const [partial, setPartial] = useState(false);
  const [overflow, setOverflow] = useState<string[]>([]);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [failed, setFailed] = useState(0);
  const running = useRef(false);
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
      recognition.current?.abort();
      recognition.current = null;
      if (preview.current) {
        preview.current.width = 0;
        preview.current.height = 0;
      }
      setActive(false);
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

  async function finishDrag(area: Rect, { width: viewportWidth, height: viewportHeight }: DOMRect) {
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

  if (!rect) return <RegionSelector onSelect={finishDrag} />;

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
