import { useCallback, useEffect, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../shared/ipc";
import type { GuiPalette } from "../shared/themes";
import type { AppConfig } from "../shared/types";

interface TrialProps {
  colors: GuiPalette;
  config: AppConfig;
  shortcutLabel: (key: string) => string;
}

type Preview = { source: string; translation: string; selection: boolean };

export function TrialCard(props: TrialProps) {
  const [open, setOpen] = useState(false);
  return (
    <section className="rounded-[10px] px-3.5 py-2.5" style={{
      background: props.colors.cardBg,
      border: `1px solid ${props.colors.border}`,
    }}>
      <button
        type="button"
        aria-expanded={open}
        className="cursor-pointer text-xs font-medium"
        onClick={() => setOpen(!open)}
      >
        {open ? "收起试一试" : "展开试一试"}
      </button>
      {open && <TrialInput {...props} />}
    </section>
  );
}

function TrialInput({ colors: c, config, shortcutLabel }: TrialProps) {
  const input = useRef<HTMLTextAreaElement>(null);
  const timer = useRef<number | undefined>(undefined);
  const sequence = useRef(0);
  const composing = useRef(false);
  const pending = useRef("");
  const preview = useRef<Preview | null>(null);
  const tap = useRef<{ key: string; start: number } | null>(null);
  const lastCtrl = useRef(0);
  const [result, setResult] = useState<Preview | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  function clearPreview() {
    window.clearTimeout(timer.current);
    sequence.current++;
    pending.current = "";
    preview.current = null;
    setResult(null);
    setBusy(false);
    setError("");
  }

  const translate = useCallback(async (source: string, selection = false, echo = false) => {
    window.clearTimeout(timer.current);
    if (!source.trim() || composing.current) return;
    if (pending.current === source && !selection) return;
    const request = ++sequence.current;
    pending.current = source;
    preview.current = null;
    setBusy(true);
    setError("");
    setResult(null);
    try {
      const translation = await ipc.translateTrial(source, echo);
      if (request === sequence.current && translation) {
        const next = { source, translation, selection };
        preview.current = next;
        setResult(next);
      }
    } catch (reason) {
      if (request === sequence.current) setError(String(reason));
    } finally {
      if (request === sequence.current) {
        pending.current = "";
        setBusy(false);
      }
    }
  }, []);

  const selectText = useCallback(() => {
    const field = input.current;
    if (!field || document.activeElement !== field || composing.current) return;
    const selected = field.value.slice(field.selectionStart, field.selectionEnd);
    if (selected.trim()) void translate(selected, true);
  }, [translate]);

  useEffect(() => {
    const accept = listen("settings:accept-trial", () => {
      const field = input.current;
      if (!field || document.activeElement !== field || composing.current) return;
      if (preview.current?.selection) return;
      if (preview.current?.source === field.value) {
        field.value = preview.current.translation;
        clearPreview();
      } else {
        void translate(field.value);
      }
    });
    const select = listen("settings:select-trial", selectText);
    return () => {
      void accept.then((stop) => stop());
      void select.then((stop) => stop());
    };
  }, [selectText, translate]);

  useEffect(() => () => {
    window.clearTimeout(timer.current);
    sequence.current++;
  }, []);

  function scheduleEcho(value: string) {
    clearPreview();
    if (!config.enabled || !config.echoMode || composing.current || !value.trim()) return;
    const delay = config.debounceMsOverride ?? (config.activeProvider === "openAiCompat" ? 420 : 300);
    timer.current = window.setTimeout(() => void translate(value, false, true), delay);
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === "Escape") {
      clearPreview();
    }
    const soloCtrl = event.key === "Control" && !event.altKey && !event.shiftKey && !event.metaKey;
    const soloAlt = event.key === "Alt" && !event.ctrlKey && !event.shiftKey && !event.metaKey;
    if (!event.repeat && (soloCtrl || soloAlt) && !tap.current) {
      tap.current = { key: event.key, start: event.timeStamp };
    } else if (!event.repeat) {
      tap.current = null;
      lastCtrl.current = 0;
    }
  }

  function handleKeyUp(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (!tap.current || tap.current.key !== event.key) return;
    const duration = event.timeStamp - tap.current.start;
    tap.current = null;
    if (duration > 300 || composing.current) {
      lastCtrl.current = 0;
      return;
    }
    const mode = config.selectionTriggerMode;
    if ((mode === "singleCtrl" && event.key === "Control") ||
        (mode === "singleAlt" && event.key === "Alt")) {
      selectText();
    } else if (mode === "doubleCtrl" && event.key === "Control") {
      if (lastCtrl.current && event.timeStamp - lastCtrl.current <= 420) {
        lastCtrl.current = 0;
        selectText();
      } else {
        lastCtrl.current = event.timeStamp;
      }
    }
  }

  const formatShortcut = (value: string) => value.split("+").map(shortcutLabel).join("+");
  const selectionKeys = {
    off: "",
    singleCtrl: "单按 Ctrl",
    doubleCtrl: "双击 Ctrl",
    singleAlt: `单按 ${shortcutLabel("Alt")}`,
    shortcut: config.selectionShortcut ? formatShortcut(config.selectionShortcut) : "",
  }[config.selectionTriggerMode];
  const hints = [
    !config.enabled ? "实时监听已暂停" : config.echoMode ? "停顿后自动翻译" : "",
    config.acceptShortcut ? `${formatShortcut(config.acceptShortcut)} 翻译 / 替换` : "",
    selectionKeys ? `选中文字后用 ${selectionKeys} 翻译` : "",
  ].filter(Boolean);

  return (
    <div className="mt-2 space-y-1.5">
      <p id="trial-hint" className="text-[11px]" style={{ color: c.muted }}>
        {hints.join(" · ") || "在通用与语种中设置翻译快捷键"}
      </p>
      <textarea
        ref={input}
        aria-label="试一试"
        aria-describedby="trial-hint"
        autoFocus
        rows={2}
        maxLength={500}
        placeholder="输入或粘贴一段文字"
        onChange={(event) => scheduleEcho(event.currentTarget.value)}
        onKeyDown={handleKeyDown}
        onKeyUp={handleKeyUp}
        onCompositionStart={() => { composing.current = true; clearPreview(); }}
        onCompositionEnd={(event) => { composing.current = false; scheduleEcho(event.currentTarget.value); }}
        onBlur={() => { tap.current = null; lastCtrl.current = 0; }}
        className="w-full rounded-md px-2.5 py-1.5 text-xs focus:outline-none"
        style={{ background: c.inputBg, border: `1px solid ${c.border}`, color: c.text }}
      />
      {result && (
        <p role="status" className="whitespace-pre-wrap break-words rounded-md px-2.5 py-1.5 text-xs"
          style={{ background: c.accentSoft, color: c.text }}>
          {result.translation}
          {result.selection && <span className="ml-2 text-[10px]" style={{ color: c.muted }}>划词译文 · Esc 收起</span>}
        </p>
      )}
      {busy && <p role="status" className="text-[11px]" style={{ color: c.muted }}>翻译中…</p>}
      {error && <p role="alert" className="text-[11px] break-words" style={{ color: c.errorText }}>{error}</p>}
    </div>
  );
}
