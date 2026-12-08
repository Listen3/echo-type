import type { GuiTheme, UiTheme } from "./types";

export interface ThemeSpec {
  id: UiTheme;
  name: string;
  tone: "light" | "dark";
  desc: string;
  overlay: {
    shellBg: string;
    shellBorder: string;
    shellShadow: string;
    backdropBlur: boolean;
    textColor: string;
    mutedColor: string;
    btnBg: string;
    btnText: string;
    loadingAccent: string;
    radius: string;
    heightPx: number;
  };
  settings: {
    winBg: string;
    railBg: string;
    border: string;
    text: string;
    muted: string;
    inputBg: string;
    activeNavBg: string;
    activeNavText: string;
    btnBg: string;
    btnText: string;
    subtleBg: string;
    switchOn: string;
    switchOff: string;
    switchDot: string;
    successText: string;
    errorText: string;
  };
}

export const THEMES: Record<UiTheme, ThemeSpec> = {
  // Light 1 (kept)
  nativeLight: {
    id: "nativeLight",
    name: "原生浅灰",
    tone: "light",
    desc: "纯白底 + 1px 细灰边",
    overlay: {
      shellBg: "#ffffff",
      shellBorder: "#e4e4e7",
      shellShadow: "0 4px 14px rgba(0,0,0,0.08)",
      backdropBlur: false,
      textColor: "#27272a",
      mutedColor: "#9ca3af",
      btnBg: "#f4f4f5",
      btnText: "#52525b",
      loadingAccent: "#71717a",
      radius: "8px",
      heightPx: 36,
    },
    settings: {
      winBg: "#ffffff",
      railBg: "#f7f7f8",
      border: "#e4e4e7",
      text: "#18181b",
      muted: "#71717a",
      inputBg: "#ffffff",
      activeNavBg: "#e4e4e7",
      activeNavText: "#18181b",
      btnBg: "#18181b",
      btnText: "#ffffff",
      subtleBg: "#f4f4f5",
      switchOn: "#18181b",
      switchOff: "#d4d4d8",
      switchDot: "#ffffff",
      successText: "#15803d",
      errorText: "#dc2626",
    },
  },
  // Light 2 (kept)
  warmPaper: {
    id: "warmPaper",
    name: "温润纸感",
    tone: "light",
    desc: "米白纸色 + 暖墨文字",
    overlay: {
      shellBg: "#faf8f4",
      shellBorder: "#e5e0d5",
      shellShadow: "0 4px 14px rgba(28,25,23,0.08)",
      backdropBlur: false,
      textColor: "#292524",
      mutedColor: "#a8a29e",
      btnBg: "#efece4",
      btnText: "#57534e",
      loadingAccent: "#78716c",
      radius: "7px",
      heightPx: 35,
    },
    settings: {
      winBg: "#faf8f4",
      railBg: "#f3efe7",
      border: "#e5e0d5",
      text: "#1c1917",
      muted: "#78716c",
      inputBg: "#ffffff",
      activeNavBg: "#e7e2d8",
      activeNavText: "#1c1917",
      btnBg: "#292524",
      btnText: "#faf8f4",
      subtleBg: "#f0ece3",
      switchOn: "#292524",
      switchOff: "#d6d3cd",
      switchDot: "#faf8f4",
      successText: "#15803d",
      errorText: "#b91c1c",
    },
  },
  // Light 3 (new: Rosé Pine Dawn)
  roseDawn: {
    id: "roseDawn",
    name: "玫瑰晨雾",
    tone: "light",
    desc: "Rosé Dawn · 暖杏与梅红",
    overlay: {
      shellBg: "#faf4ed",
      shellBorder: "#e2d6cf",
      shellShadow: "0 4px 14px rgba(87,82,121,0.10)",
      backdropBlur: false,
      textColor: "#575279",
      mutedColor: "#9893a5",
      btnBg: "#f2e9e1",
      btnText: "#b4637a",
      loadingAccent: "#b4637a",
      radius: "8px",
      heightPx: 36,
    },
    settings: {
      winBg: "#faf4ed",
      railBg: "#f2e9e1",
      border: "#dfdad9",
      text: "#575279",
      muted: "#797593",
      inputBg: "#fffaf3",
      activeNavBg: "#e8dcd4",
      activeNavText: "#575279",
      btnBg: "#b4637a",
      btnText: "#faf4ed",
      subtleBg: "#f2e9e1",
      switchOn: "#b4637a",
      switchOff: "#d7cec7",
      switchDot: "#fffaf3",
      successText: "#286983",
      errorText: "#b4637a",
    },
  },
  // Light 4 (new: Fresh Matcha / Everforest Light)
  matchaLight: {
    id: "matchaLight",
    name: "清风抹茶",
    tone: "light",
    desc: "Everforest · 浅青绿护眼",
    overlay: {
      shellBg: "#f3f8f4",
      shellBorder: "#cde0d3",
      shellShadow: "0 4px 14px rgba(30,53,43,0.08)",
      backdropBlur: false,
      textColor: "#1e352b",
      mutedColor: "#6d8a7b",
      btnBg: "#e2efe6",
      btnText: "#2d6a4f",
      loadingAccent: "#2d6a4f",
      radius: "8px",
      heightPx: 36,
    },
    settings: {
      winBg: "#f3f8f4",
      railBg: "#e6f0e9",
      border: "#d2e0d6",
      text: "#1e352b",
      muted: "#5c7568",
      inputBg: "#fbfdfb",
      activeNavBg: "#d5e6db",
      activeNavText: "#162a21",
      btnBg: "#2d6a4f",
      btnText: "#f3f8f4",
      subtleBg: "#e7f1ea",
      switchOn: "#2d6a4f",
      switchOff: "#c5d6cb",
      switchDot: "#ffffff",
      successText: "#2d6a4f",
      errorText: "#c0392b",
    },
  },
  // Dark 1 (new: Dracula Flat)
  dracula: {
    id: "dracula",
    name: "暗夜紫罗兰",
    tone: "dark",
    desc: "Dracula · 经典极客紫调",
    overlay: {
      shellBg: "#242632",
      shellBorder: "#3b3f54",
      shellShadow: "0 6px 20px rgba(0,0,0,0.38)",
      backdropBlur: false,
      textColor: "#f8f8f2",
      mutedColor: "#929bc2",
      btnBg: "#343746",
      btnText: "#bd93f9",
      loadingAccent: "#bd93f9",
      radius: "8px",
      heightPx: 36,
    },
    settings: {
      winBg: "#21222c",
      railBg: "#191a21",
      border: "#343746",
      text: "#f8f8f2",
      muted: "#8a94b8",
      inputBg: "#282a36",
      activeNavBg: "#343746",
      activeNavText: "#bd93f9",
      btnBg: "#bd93f9",
      btnText: "#191a21",
      subtleBg: "#282a36",
      switchOn: "#bd93f9",
      switchOff: "#44475a",
      switchDot: "#191a21",
      successText: "#50fa7b",
      errorText: "#ff6e6e",
    },
  },
  // Dark 2 (kept)
  ghost: {
    id: "ghost",
    name: "幽灵磨砂",
    tone: "dark",
    desc: "32px 超薄半透暗条",
    overlay: {
      shellBg: "rgba(26,26,29,0.78)",
      shellBorder: "rgba(255,255,255,0.09)",
      shellShadow: "0 2px 10px rgba(0,0,0,0.22)",
      backdropBlur: true,
      textColor: "rgba(244,244,245,0.86)",
      mutedColor: "rgba(161,161,170,0.68)",
      btnBg: "rgba(255,255,255,0.09)",
      btnText: "rgba(212,212,216,0.84)",
      loadingAccent: "rgba(228,228,231,0.7)",
      radius: "6px",
      heightPx: 32,
    },
    settings: {
      winBg: "#1c1c1e",
      railBg: "#161618",
      border: "#2c2c30",
      text: "#f4f4f5",
      muted: "#8e8e93",
      inputBg: "#141416",
      activeNavBg: "#2c2c30",
      activeNavText: "#ffffff",
      btnBg: "#e4e4e7",
      btnText: "#18181b",
      subtleBg: "#242427",
      switchOn: "#d4d4d8",
      switchOff: "#3a3a3e",
      switchDot: "#18181b",
      successText: "#4ade80",
      errorText: "#f87171",
    },
  },
  // Dark 3 (kept)
  midnightInk: {
    id: "midnightInk",
    name: "深夜墨青",
    tone: "dark",
    desc: "深炭墨蓝，贴合深色 IDE",
    overlay: {
      shellBg: "#1b1f26",
      shellBorder: "#2b323d",
      shellShadow: "0 6px 20px rgba(0,0,0,0.36)",
      backdropBlur: false,
      textColor: "#d8dee9",
      mutedColor: "#6d788a",
      btnBg: "#272d37",
      btnText: "#9aa5b5",
      loadingAccent: "#94a3b8",
      radius: "8px",
      heightPx: 36,
    },
    settings: {
      winBg: "#15181e",
      railBg: "#111419",
      border: "#252b34",
      text: "#e2e8f0",
      muted: "#7c8798",
      inputBg: "#1c2028",
      activeNavBg: "#242a34",
      activeNavText: "#f8fafc",
      btnBg: "#cbd5e1",
      btnText: "#0f172a",
      subtleBg: "#1d222a",
      switchOn: "#cbd5e1",
      switchOff: "#333b48",
      switchDot: "#0f172a",
      successText: "#4ade80",
      errorText: "#f87171",
    },
  },
  // Dark 4 (new: Gruvbox Amber Dark)
  gruvboxDark: {
    id: "gruvboxDark",
    name: "复古琥珀",
    tone: "dark",
    desc: "Gruvbox · 暖炭与金黄",
    overlay: {
      shellBg: "#282828",
      shellBorder: "#504945",
      shellShadow: "0 6px 20px rgba(0,0,0,0.38)",
      backdropBlur: false,
      textColor: "#ebdbb2",
      mutedColor: "#a89984",
      btnBg: "#3c3836",
      btnText: "#fabd2f",
      loadingAccent: "#fabd2f",
      radius: "8px",
      heightPx: 36,
    },
    settings: {
      winBg: "#282828",
      railBg: "#1d2021",
      border: "#3c3836",
      text: "#ebdbb2",
      muted: "#a89984",
      inputBg: "#32302f",
      activeNavBg: "#3c3836",
      activeNavText: "#fabd2f",
      btnBg: "#d79921",
      btnText: "#1d2021",
      subtleBg: "#32302f",
      switchOn: "#d79921",
      switchOff: "#504945",
      switchDot: "#1d2021",
      successText: "#b8bb26",
      errorText: "#fb4934",
    },
  },
};

export const THEME_LIST: ThemeSpec[] = [
  THEMES.nativeLight,
  THEMES.warmPaper,
  THEMES.roseDawn,
  THEMES.matchaLight,
  THEMES.dracula,
  THEMES.ghost,
  THEMES.midnightInk,
  THEMES.gruvboxDark,
];

export interface FontPreset {
  id: string;
  label: string;
  css: string;
}

export const FONT_PRESETS: FontPreset[] = [
  {
    id: "system",
    label: "系统默认",
    css: 'system-ui, -apple-system, "Segoe UI", "Microsoft YaHei UI", sans-serif',
  },
  {
    id: "yahei",
    label: "微软雅黑",
    css: '"Microsoft YaHei UI", "Microsoft YaHei", sans-serif',
  },
  {
    id: "pingfang",
    label: "苹方 / 思源黑",
    css: '"PingFang SC", "Noto Sans SC", "HarmonyOS Sans SC", "Microsoft YaHei UI", sans-serif',
  },
  {
    id: "serif",
    label: "楷体 / 衬线",
    css: '"LXGW WenKai", "KaiTi", "STKaiti", Georgia, serif',
  },
  {
    id: "mono",
    label: "等宽代码体",
    css: '"Cascadia Mono", "JetBrains Mono", Consolas, monospace',
  },
  {
    id: "segoe",
    label: "Segoe UI / Inter",
    css: '"Inter", "Segoe UI", -apple-system, sans-serif',
  },
];

export function resolveFontFamily(id?: string): string {
  return (
    FONT_PRESETS.find((f) => f.id === id)?.css ?? FONT_PRESETS[0].css
  );
}

export type GuiPalette = ThemeSpec["settings"] & {
  cardBg: string;
  accentSoft: string;
  greenSoft: string;
  sheetShadow: string;
  tileShadow: string;
};

export const GUI_DARK_PALETTE: GuiPalette = {
  railBg: "#242529",
  winBg: "#2b2d30",
  cardBg: "#313338",
  subtleBg: "#34373e",
  inputBg: "#1f2024",
  border: "#3f424a",
  activeNavBg: "#2b2d30",
  activeNavText: "#eceef2",
  text: "#e6e8ec",
  muted: "#959aa6",
  btnBg: "#3574f0",
  btnText: "#ffffff",
  switchOn: "#3574f0",
  switchOff: "#4d5058",
  switchDot: "#ffffff",
  successText: "#5ec269",
  errorText: "#f75464",
  accentSoft: "rgba(53, 116, 240, 0.16)",
  greenSoft: "rgba(94, 194, 105, 0.15)",
  sheetShadow:
    "0 4px 20px rgba(0, 0, 0, 0.28), inset 0 1px 0 rgba(255, 255, 255, 0.05)",
  tileShadow: "inset 0 1px 0 rgba(255, 255, 255, 0.04)",
};

export const GUI_LIGHT_PALETTE: GuiPalette = {
  railBg: "#eaedf2",
  winBg: "#ffffff",
  cardBg: "#f7f8fa",
  subtleBg: "#eef0f4",
  inputBg: "#ffffff",
  border: "#dde1e8",
  activeNavBg: "#ffffff",
  activeNavText: "#1e1f22",
  text: "#1e1f22",
  muted: "#6c707e",
  btnBg: "#3574f0",
  btnText: "#ffffff",
  switchOn: "#3574f0",
  switchOff: "#cfd4dd",
  switchDot: "#ffffff",
  successText: "#16a34a",
  errorText: "#dc2626",
  accentSoft: "rgba(53, 116, 240, 0.10)",
  greenSoft: "rgba(22, 163, 74, 0.11)",
  sheetShadow:
    "0 4px 20px rgba(15, 23, 42, 0.06), 0 1px 3px rgba(15, 23, 42, 0.04)",
  tileShadow: "0 1px 2px rgba(15, 23, 42, 0.04)",
};

export function isGuiThemeDark(
  guiTheme: GuiTheme,
  systemPrefersDark: boolean
): boolean {
  if (guiTheme === "dark") return true;
  if (guiTheme === "light") return false;
  return systemPrefersDark;
}

export function resolveGuiSettingsPalette(
  guiTheme: GuiTheme,
  systemPrefersDark: boolean
): GuiPalette {
  return isGuiThemeDark(guiTheme, systemPrefersDark)
    ? GUI_DARK_PALETTE
    : GUI_LIGHT_PALETTE;
}
