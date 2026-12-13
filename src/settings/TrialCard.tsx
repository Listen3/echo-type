import { useEffect, useState } from "react";
import { ipc } from "../shared/ipc";
import type { GuiPalette } from "../shared/themes";
import type { AppConfig } from "../shared/types";

interface TrialProps {
  colors: GuiPalette;
  config: AppConfig;
  shortcutLabel: (key: string) => string;
}

export function TrialCard({ colors: c, config, shortcutLabel }: TrialProps) {
  const [open, setOpen] = useState(false);

  useEffect(() => {
    // Cleaning up the closed state would undo the new textarea's autoFocus.
    if (!open) return;
    return () => {
      void ipc.setTrialInputActive(false);
    };
  }, [open]);

  const formatShortcut = (value: string) =>
    value.split("+").map(shortcutLabel).join("+");
  const selectionKeys = {
    off: "",
    singleCtrl: "单按 Ctrl",
    doubleCtrl: "双击 Ctrl",
    singleAlt: `单按 ${shortcutLabel("Alt")}`,
    singleCommand: "单按 Command",
    shortcut: config.selectionShortcut
      ? formatShortcut(config.selectionShortcut)
      : "",
  }[config.selectionTriggerMode];
  const hints = [
    !config.enabled
      ? "实时监听已暂停"
      : config.echoMode
        ? "停顿后自动弹出悬浮译文"
        : "",
    config.acceptShortcut
      ? `${formatShortcut(config.acceptShortcut)} 翻译 / 替换`
      : "",
    selectionKeys ? `${selectionKeys} 翻译选中文字` : "",
  ].filter(Boolean);

  return (
    <section
      className="rounded-[10px] px-3.5 py-2.5"
      style={{
        background: c.cardBg,
        border: `1px solid ${c.border}`,
      }}
    >
      <button
        type="button"
        aria-expanded={open}
        className="cursor-pointer text-xs font-medium"
        onClick={() => setOpen(!open)}
      >
        {open ? "收起试一试" : "展开试一试"}
      </button>
      {open && (
        <div className="mt-2 space-y-1.5">
          <p id="trial-hint" className="text-[11px]" style={{ color: c.muted }}>
            {hints.join(" · ") || "在通用与语种中设置翻译快捷键"}
          </p>
          <textarea
            aria-label="试一试"
            aria-describedby="trial-hint"
            autoFocus
            rows={2}
            placeholder="在这里像日常一样打字、划词或按快捷键替换原文"
            onFocus={() => void ipc.setTrialInputActive(true)}
            onBlur={() => void ipc.setTrialInputActive(false)}
            onInput={(event) => {
              if (/Mac/.test(navigator.platform) && !(event.nativeEvent as InputEvent).isComposing) {
                void ipc.trialInputChanged();
              }
            }}
            className="w-full rounded-md px-2.5 py-1.5 text-xs focus:outline-none"
            style={{
              background: c.inputBg,
              border: `1px solid ${c.border}`,
              color: c.text,
            }}
          />
        </div>
      )}
    </section>
  );
}
