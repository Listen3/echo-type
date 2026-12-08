import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ipc, LANG_SHORT } from "../shared/ipc";
import { OverlayText } from "../shared/OverlayText";
import { resolveFontFamily, THEMES } from "../shared/themes";
import type { AppConfig, OverlayPayload, UiTheme } from "../shared/types";

let measureCtx: CanvasRenderingContext2D | null = null;

function measureDesiredWidth(
  text: string,
  fontSize: number,
  fontCss: string
): number {
  const trimmed = text.trim();
  if (!trimmed) return 260;

  if (!measureCtx && typeof document !== "undefined") {
    const canvas = document.createElement("canvas");
    measureCtx = canvas.getContext("2d");
  }

  let textPx = 0;
  if (measureCtx) {
    measureCtx.font = `${fontSize}px ${fontCss}`;
    textPx = measureCtx.measureText(trimmed).width;
  } else {
    textPx = trimmed.length * (fontSize * 0.78);
  }

  // Grip (~10) + padding (14) + lang tag (~22) + gaps (12) + right buttons (~50) + buffer (10)
  return Math.max(260, Math.min(680, Math.ceil(textPx + 114)));
}

interface LiveStylePayload {
  opacity?: number;
  fontFamily?: string;
  fontSize?: number;
}

export function OverlayApp() {
  const [payload, setPayload] = useState<OverlayPayload | null>(null);
  const [themeId, setThemeId] = useState<UiTheme>("midnightInk");
  const [opacity, setOpacity] = useState<number>(65);
  const [maxLines, setMaxLines] = useState<number>(4);
  const [fontFamily, setFontFamily] = useState<string>("system");
  const [fontSize, setFontSize] = useState<number>(13);
  const cardRef = useRef<HTMLDivElement>(null);
  const lastSentSize = useRef<{ w: number; h: number }>({ w: 0, h: 0 });
  const suppressNextClickRef = useRef<boolean>(false);

  useEffect(() => {
    void ipc.getConfig().then((cfg) => {
      setThemeId(cfg.theme);
      setOpacity(cfg.overlayOpacity ?? 65);
      setMaxLines(cfg.overlayMaxLines ?? 4);
      setFontFamily(cfg.overlayFontFamily ?? "system");
      setFontSize(cfg.overlayFontSize ?? 13);
    });

    const unlistenCfg = listen<AppConfig>("config:updated", (ev) => {
      setThemeId(ev.payload.theme);
      setOpacity(ev.payload.overlayOpacity ?? 65);
      setMaxLines(ev.payload.overlayMaxLines ?? 4);
      setFontFamily(ev.payload.overlayFontFamily ?? "system");
      setFontSize(ev.payload.overlayFontSize ?? 13);
    });
    const unlistenLiveOpacity = listen<number>(
      "overlay:opacity_live",
      (ev) => {
        setOpacity(ev.payload);
      }
    );
    const unlistenLiveStyle = listen<LiveStylePayload>(
      "overlay:style_live",
      (ev) => {
        if (typeof ev.payload.opacity === "number") {
          setOpacity(ev.payload.opacity);
        }
        if (typeof ev.payload.fontFamily === "string") {
          setFontFamily(ev.payload.fontFamily);
        }
        if (typeof ev.payload.fontSize === "number") {
          setFontSize(ev.payload.fontSize);
        }
      }
    );
    const unlistenUpdate = listen<OverlayPayload>("overlay:update", (ev) => {
      setPayload(ev.payload);
    });
    const unlistenHide = listen("overlay:hide", () => {
      setPayload(null);
      lastSentSize.current = { w: 0, h: 0 };
      suppressNextClickRef.current = false;
    });
    return () => {
      unlistenCfg.then((fn) => fn());
      unlistenLiveOpacity.then((fn) => fn());
      unlistenLiveStyle.then((fn) => fn());
      unlistenUpdate.then((fn) => fn());
      unlistenHide.then((fn) => fn());
    };
  }, []);

  const resolvedFont = resolveFontFamily(fontFamily);

  useEffect(() => {
    const el = cardRef.current;
    if (!el || !payload) return;

    const textForMeasure =
      payload.status === "error"
        ? payload.errorMessage ?? "翻译失败"
        : payload.translatedText;
    const desiredW = measureDesiredWidth(textForMeasure, fontSize, resolvedFont);

    const report = () => {
      const h = Math.ceil(el.getBoundingClientRect().height) + 4;
      const desiredH = Math.max(34, Math.min(260, h));
      const prev = lastSentSize.current;
      if (
        Math.abs(desiredW - prev.w) >= 2 ||
        Math.abs(desiredH - prev.h) >= 2
      ) {
        lastSentSize.current = { w: desiredW, h: desiredH };
      }
    };

    report();
    const obs = new ResizeObserver(report);
    obs.observe(el);
    return () => obs.disconnect();
  }, [payload, maxLines, themeId, fontSize, resolvedFont]);

  function handlePointerDown(e: React.PointerEvent<HTMLDivElement>) {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button")) return;

    const startX = e.screenX;
    const startY = e.screenY;
    let dragging = false;
    let rafId: number | null = null;

    const onMove = (ev: PointerEvent) => {
      const dx = Math.abs(ev.screenX - startX);
      const dy = Math.abs(ev.screenY - startY);
      if (!dragging && (dx >= 4 || dy >= 4)) {
        dragging = true;
        suppressNextClickRef.current = true;
      }
      if (dragging && rafId === null) {
        rafId = requestAnimationFrame(() => {
          rafId = null;
        });
      }
    };

    const cleanup = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
      if (rafId !== null) {
        cancelAnimationFrame(rafId);
        rafId = null;
      }
      if (dragging) {
        setTimeout(() => {
          suppressNextClickRef.current = false;
        }, 80);
      }
    };

    const onUp = () => cleanup();

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
  }

  if (
    !payload ||
    (payload.status !== "error" && !payload.translatedText.trim())
  ) {
    return <div className="h-full w-full bg-transparent" />;
  }

  const theme = THEMES[themeId] ?? THEMES.midnightInk;
  const o = theme.overlay;
  const langShort =
    LANG_SHORT[payload.targetLang.toLowerCase()] ??
    payload.targetLang.toUpperCase();
  const isLoading = payload.status === "translating";
  const hasText = payload.translatedText.trim().length > 0;
  const canAccept = payload.status === "ready" && hasText;
  const clampedOpacity = Math.max(0.25, Math.min(1, opacity / 100));
  const isMultiLineMode = maxLines > 1 && hasText && payload.status !== "error";

  return (
    <div
      className="h-full w-full px-0.5 py-0.5 bg-transparent flex items-center"
      onMouseDown={(e) => e.preventDefault()}
    >
      <div
        ref={cardRef}
        onPointerDown={handlePointerDown}
        className={`relative w-full flex justify-between gap-1.5 pl-1.5 pr-1.5 overflow-hidden transition-opacity duration-150 group hover:!opacity-100 select-none ${
          isMultiLineMode ? "items-start py-1.5" : "items-center py-1"
        }`}
        style={{
          minHeight: `${Math.min(o.heightPx, 32)}px`,
          background: o.shellBg,
          border: `1px solid ${o.shellBorder}`,
          borderRadius: o.radius,
          boxShadow: o.shellShadow,
          backdropFilter: o.backdropBlur ? "blur(10px)" : undefined,
          opacity: clampedOpacity,
        }}
      >
        <div
          className={`flex gap-1.5 min-w-0 flex-1 ${
            isMultiLineMode ? "items-start" : "items-center"
          }`}
        >
          <span
            title="拖拽临时移动位置（下次显示自动复位）"
            className="shrink-0 cursor-grab active:cursor-grabbing opacity-30 group-hover:opacity-65 transition-opacity inline-flex items-center h-[19px]"
            style={{ color: o.mutedColor }}
          >
            <svg width="6" height="12" viewBox="0 0 6 12" fill="currentColor">
              <circle cx="1.5" cy="2.5" r="1" />
              <circle cx="4.5" cy="2.5" r="1" />
              <circle cx="1.5" cy="6" r="1" />
              <circle cx="4.5" cy="6" r="1" />
              <circle cx="1.5" cy="9.5" r="1" />
              <circle cx="4.5" cy="9.5" r="1" />
            </svg>
          </span>

          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => void ipc.cycleTargetLang()}
            title="点击切换目标语种"
            className="relative inline-flex items-center text-[10px] font-medium shrink-0 cursor-pointer opacity-70 hover:opacity-100 transition-opacity leading-[19px]"
            style={{ color: o.mutedColor }}
          >
            <span>{langShort}</span>
            {isLoading && (
              <span
                className="absolute top-0.5 -right-1.5 w-[5px] h-[5px] rounded-full echotype-breathe-dot pointer-events-none"
                style={{ background: o.loadingAccent }}
              />
            )}
          </button>

          {payload.status === "error" ? (
            <span
              className="text-xs truncate"
              style={{ color: theme.settings.errorText }}
            >
              {payload.errorMessage ?? "翻译失败"}
            </span>
          ) : (
            <OverlayText
              text={payload.translatedText}
              maxLines={maxLines}
              fontSize={fontSize}
              fontFamily={resolvedFont}
              color={o.textColor}
              opacity={isLoading ? 0.65 : 1}
              canClick={canAccept}
              title={
                canAccept
                  ? "点击填入输入框 (Alt+Enter) · 按住可拖拽位置"
                  : undefined
              }
              onClick={() => {
                if (suppressNextClickRef.current) return;
                void ipc.acceptTranslation();
              }}
            />
          )}
        </div>

        <div className="flex items-center gap-0.5 shrink-0 opacity-60 group-hover:opacity-100 transition-opacity leading-[19px]">
          {hasText && payload.status !== "error" && (
            <button
              type="button"
              disabled={!canAccept}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => {
                if (canAccept) void ipc.acceptTranslation();
              }}
              title="替换输入框内容 (Alt+Enter)"
              className="px-1.5 py-[1px] rounded text-[10px] leading-[16px] cursor-pointer transition-opacity hover:opacity-90 disabled:opacity-45 disabled:cursor-default"
              style={{ background: o.btnBg, color: o.btnText }}
            >
              使用
            </button>
          )}
          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => void ipc.dismissOverlay()}
            title="忽略 (Esc)"
            className="w-4 h-4 inline-flex items-center justify-center rounded text-[11px] leading-none cursor-pointer hover:opacity-100"
            style={{ color: o.mutedColor }}
          >
            ×
          </button>
        </div>
      </div>
    </div>
  );
}
