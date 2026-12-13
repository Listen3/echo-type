import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import appIcon from "../../src-tauri/icons/64x64.png";
import { ipc, LANG_LABELS, LANG_SHORT, LANG_ZH_HINT } from "../shared/ipc";
import { OverlayText } from "../shared/OverlayText";
import {
  FONT_PRESETS,
  type GuiPalette,
  isGuiThemeDark,
  resolveFontFamily,
  resolveGuiSettingsPalette,
  THEME_LIST,
  THEMES,
} from "../shared/themes";
import type {
  AppConfig,
  GuiTheme,
  ImageTranslateProviderId,
  OpenAiProfileConfig,
  OpenAiProfileId,
  ProviderId,
  ScopeMode,
  ScreenshotTranslateConfig,
  ScreenshotTranslateMode,
  SecretKind,
  SecretStatus,
  SelectionTriggerMode,
  TestConnectionResult,
  UiTheme,
  UpdateInfo,
  UpdateProgressEvent,
} from "../shared/types";
import { TrialCard } from "./TrialCard";

type NavTab = "providers" | "screenshot" | "general" | "appearance" | "privacy";

interface SettingsBootstrap {
  config: AppConfig;
  secrets: SecretStatus;
  autostart: boolean;
  isDark: boolean;
  appVersion?: string;
  cachedUpdate?: UpdateInfo | null;
  openUpdateModal?: boolean;
}

declare global {
  interface Window {
    __ECHOTYPE_BOOTSTRAP__?: SettingsBootstrap;
  }
}

const DEFAULT_OPENAI_SYSTEM_PROMPT =
  "You are a precise real-time translator. Translate the user's input from {source} to {target}. Output ONLY the translated text with natural tone, preserving punctuation and formatting. Do not add explanations or quotes.";

const OPENAI_PROFILES: {
  id: OpenAiProfileId;
  label: string;
  recommended?: boolean;
}[] = [
  { id: "bailian", label: "阿里云百炼", recommended: true },
  { id: "openai", label: "OpenAI" },
  { id: "deepseek", label: "DeepSeek" },
  { id: "siliconflow", label: "硅基流动" },
  { id: "ollama", label: "Ollama" },
  { id: "custom", label: "自定义" },
];

const SAMPLE_PREVIEW: Record<string, string> = {
  "你好，下午方便开个短会吗？": "Hi, are you free for a quick meeting this afternoon?",
  "三端协同开发方案已经确认": "The cross-platform development plan is confirmed",
  "好的，我马上发给你": "Sure, I'll send it to you right away.",
  "这是第一句上下文说明，后面还有一段更长的跨平台技术实现细节和排期同步，用于测试悬浮条在内容过长时的多行换行与尾部优先显示效果。":
    "Here is the initial context overview, followed by a much longer section covering cross-platform architecture details, UIA thread isolation, and milestone schedules so you can test multi-line wrapping and tail-first scrolling right here.",
};

function mockPreviewTranslate(text: string): string {
  const t = text.trim();
  if (!t) return "";
  if (SAMPLE_PREVIEW[t]) return SAMPLE_PREVIEW[t];
  if (/^[\x00-\x7F]+$/.test(t)) return `（中文译文）${t}`;
  return `Translated preview: "${t}"`;
}

function NavIcon({ id }: { id: NavTab }) {
  const props = {
    viewBox: "0 0 16 16",
    className: "w-3.5 h-3.5 shrink-0",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.65,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
  };
  if (id === "providers") {
    return (
      <svg {...props}>
        <path d="M8.5 1.8L4 9h4l-.5 5.2L12 7H8l.5-5.2z" />
      </svg>
    );
  }
  if (id === "screenshot") {
    return (
      <svg {...props}>
        <path d="M2 6V3a1 1 0 0 1 1-1h3m4 0h3a1 1 0 0 1 1 1v3m0 4v3a1 1 0 0 1-1 1h-3m-4 0H3a1 1 0 0 1-1-1v-3M5 6h6M8 6v5" />
      </svg>
    );
  }
  if (id === "general") {
    return (
      <svg {...props}>
        <circle cx="8" cy="8" r="5.5" />
        <path d="M2.5 8h11M8 2.5c1.9 2.1 1.9 8.9 0 11" />
      </svg>
    );
  }
  if (id === "appearance") {
    return (
      <svg {...props}>
        <rect x="2.2" y="2.8" width="11.6" height="10.4" rx="2.2" />
        <path d="M2.2 6.5h11.6" />
      </svg>
    );
  }
  return (
    <svg {...props}>
      <path d="M8 1.8l4.8 1.9v3.9c0 3.1-2 5.3-4.8 6.3-2.8-1-4.8-3.2-4.8-6.3V3.7z" />
    </svg>
  );
}

const isMac = typeof navigator !== "undefined" && /Mac/.test(navigator.platform);

function shortcutLabel(token: string): string {
  const key = token.trim().toLowerCase();
  if (key === "super" || key === "command" || key === "cmd" || key === "win") {
    return isMac ? "Cmd" : "Win";
  }
  return isMac && (key === "alt" || key === "option") ? "Option" : token;
}

export function SettingsApp() {
  const initialBootstrap =
    typeof window !== "undefined" ? window.__ECHOTYPE_BOOTSTRAP__ : undefined;

  const [tab, setTab] = useState<NavTab>("providers");
  const [config, setConfig] = useState<AppConfig | null>(
    () => initialBootstrap?.config ?? null
  );
  const [secrets, setSecrets] = useState<SecretStatus | null>(
    () => initialBootstrap?.secrets ?? null
  );
  const [selectedProvider, setSelectedProvider] = useState<ProviderId>(
    () => initialBootstrap?.config.activeProvider ?? "deepl"
  );
  const [applyingProvider, setApplyingProvider] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  const [permissions, setPermissions] = useState<Awaited<ReturnType<typeof ipc.getPermissions>> | null>(null);

  useEffect(() => {
    if (!isMac) return;
    let active = true;
    const refresh = () => {
      void ipc.getPermissions().then((value) => {
        if (active) setPermissions(value);
      }).catch(() => {});
    };
    refresh();
    window.addEventListener("focus", refresh);
    const timer = window.setInterval(refresh, 1600);
    return () => {
      active = false;
      window.removeEventListener("focus", refresh);
      window.clearInterval(timer);
    };
  }, []);

  const configRef = useRef<AppConfig | null>(initialBootstrap?.config ?? null);
  const shownReadyRef = useRef(false);
  const autoSaveTimerRef = useRef<number | null>(null);
  const processListTimerRef = useRef<number | null>(null);
  const toastTimerRef = useRef<number | null>(null);
  const pendingSelfSavesRef = useRef(0);

  const [deeplKeyInput, setDeeplKeyInput] = useState("");
  const [tencentIdInput, setTencentIdInput] = useState("");
  const [tencentKeyInput, setTencentKeyInput] = useState("");
  const [openaiKeyInput, setOpenaiKeyInput] = useState("");
  const [imageTranslateKeyInput, setImageTranslateKeyInput] = useState("");
  const [workspaceDraft, setWorkspaceDraft] = useState<string | null>(null);
  const [youdaoIdInput, setYoudaoIdInput] = useState("");
  const [youdaoSecretInput, setYoudaoSecretInput] = useState("");
  const imageRevision = useRef(0);
  const [testingImageTranslate, setTestingImageTranslate] = useState(false);
  const [imageTranslateTestResult, setImageTranslateTestResult] =
    useState<TestConnectionResult | null>(null);
  const [selectedOpenaiProfile, setSelectedOpenaiProfile] = useState<OpenAiProfileId>(
    () => initialBootstrap?.config.openaiCompat.activeProfile ?? "openai"
  );
  const [openaiProfileEdits, setOpenaiProfileEdits] = useState<Partial<OpenAiProfileConfig>>({});
  const openaiTabRevision = useRef(0);

  const [testingProvider, setTestingProvider] = useState<ProviderId | null>(null);
  const [testResults, setTestResults] = useState<
    Partial<Record<ProviderId, TestConnectionResult>>
  >({});

  const [processListDraft, setProcessListDraft] = useState(() => {
    const cfg = initialBootstrap?.config;
    if (!cfg) return "";
    return (cfg.scopeMode === "blacklist" ? cfg.blacklist : cfg.whitelist).join(
      "\n"
    );
  });
  const [autostart, setAutostart] = useState(
    () => initialBootstrap?.autostart ?? false
  );
  const [autostartBusy, setAutostartBusy] = useState(false);
  const [langPickerOpen, setLangPickerOpen] = useState(false);
  const langPickerRef = useRef<HTMLDivElement>(null);

  // OpenAI-compatible model list state
  const [openaiModels, setOpenaiModels] = useState<string[]>([]);
  const [fetchingModels, setFetchingModels] = useState(false);
  const [fetchModelsError, setFetchModelsError] = useState<string | null>(null);
  const [modelDropdownOpen, setModelDropdownOpen] = useState(false);
  const [modelFiltering, setModelFiltering] = useState(false);

  // Live theme preview sandbox states
  const [previewBackdrop, setPreviewBackdrop] = useState<"dark" | "light">("dark");
  const [previewInput, setPreviewInput] = useState("你好，下午方便开个短会吗？");
  const [previewApplied, setPreviewApplied] = useState(false);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewBoxWidth, setPreviewBoxWidth] = useState<"narrow" | "wide">("wide");
  const appVersion = initialBootstrap?.appVersion ?? "0.1.0";
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(
    () => initialBootstrap?.cachedUpdate ?? null
  );
  const [updateModalOpen, setUpdateModalOpen] = useState(
    () => Boolean(initialBootstrap?.openUpdateModal)
  );
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [downloadingUpdate, setDownloadingUpdate] = useState(false);
  const [downloadProgress, setDownloadProgress] =
    useState<UpdateProgressEvent | null>(null);
  const checkingUpdateRef = useRef(false);
  const [systemDark, setSystemDark] = useState<boolean>(() => {
    if (typeof initialBootstrap?.isDark === "boolean") {
      return initialBootstrap.isDark;
    }
    return (
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-color-scheme: dark)").matches
    );
  });

  useEffect(() => {
    if (!langPickerOpen) return;
    const onMouseDown = (ev: MouseEvent) => {
      if (
        langPickerRef.current &&
        !langPickerRef.current.contains(ev.target as Node)
      ) {
        setLangPickerOpen(false);
      }
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") {
        setLangPickerOpen(false);
      }
    };
    document.addEventListener("mousedown", onMouseDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onMouseDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [langPickerOpen]);

  useEffect(() => {
    if (typeof window === "undefined") return;
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const onChange = (ev: MediaQueryListEvent) => setSystemDark(ev.matches);
    setSystemDark(mq.matches);
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, []);

  const guiThemeVal: GuiTheme = config?.guiTheme ?? "system";
  const guiIsDark = isGuiThemeDark(guiThemeVal, systemDark);

  useEffect(() => {
    const themeStr = guiIsDark ? "dark" : "light";
    document.documentElement.dataset.theme = themeStr;
    document.documentElement.style.colorScheme = themeStr;
  }, [guiIsDark]);

  useEffect(() => {
    if (!config || !secrets || shownReadyRef.current) return;
    let raf2 = 0;
    const raf1 = window.requestAnimationFrame(() => {
      raf2 = window.requestAnimationFrame(() => {
        if (!shownReadyRef.current) {
          shownReadyRef.current = true;
          void ipc.settingsWindowReady().catch(() => {});
        }
      });
    });
    return () => {
      window.cancelAnimationFrame(raf1);
      if (raf2) window.cancelAnimationFrame(raf2);
    };
  }, [config, secrets]);

  useEffect(() => {
    return () => {
      if (autoSaveTimerRef.current !== null) {
        window.clearTimeout(autoSaveTimerRef.current);
      }
      if (processListTimerRef.current !== null) {
        window.clearTimeout(processListTimerRef.current);
      }
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
      }
    };
  }, []);

  const handleCheckForUpdates = useCallback(async (openModal = true) => {
    if (openModal) {
      setUpdateModalOpen(true);
    }
    if (checkingUpdateRef.current) return;
    checkingUpdateRef.current = true;
    setCheckingUpdate(true);
    setUpdateError(null);
    try {
      const info = await ipc.checkForUpdates();
      setUpdateInfo(info);
    } catch (e) {
      setUpdateError(String(e));
    } finally {
      checkingUpdateRef.current = false;
      setCheckingUpdate(false);
    }
  }, []);

  async function handleStartUpdateDownload() {
    if (
      !updateInfo?.downloadUrl ||
      !updateInfo?.assetName ||
      downloadingUpdate
    ) {
      return;
    }
    setDownloadingUpdate(true);
    setUpdateError(null);
    setDownloadProgress({
      downloadedBytes: 0,
      totalBytes: updateInfo.assetSize,
      percent: 0,
      stage: "downloading",
    });
    try {
      await ipc.downloadAndInstallUpdate(
        updateInfo.downloadUrl,
        updateInfo.assetName
      );
    } catch (e) {
      setUpdateError(String(e));
      setDownloadingUpdate(false);
    }
  }

  useEffect(() => {
    if (!initialBootstrap) {
      void loadInitial();
    }
    if (initialBootstrap?.openUpdateModal) {
      void handleCheckForUpdates(true);
    }
    const unlistenConfig = listen<AppConfig>("config:updated", (ev) => {
      if (pendingSelfSavesRef.current > 0) {
        pendingSelfSavesRef.current -= 1;
        return;
      }
      configRef.current = ev.payload;
      setConfig(ev.payload);
      setProcessListDraft(
        (ev.payload.scopeMode === "blacklist"
          ? ev.payload.blacklist
          : ev.payload.whitelist
        ).join("\n")
      );
    });
    const unlistenUpdateAvailable = listen<UpdateInfo>(
      "update:available",
      (ev) => {
        setUpdateInfo(ev.payload);
      }
    );
    const unlistenOpenUpdate = listen("update:open-check", () => {
      void handleCheckForUpdates(true);
    });
    const unlistenProgress = listen<UpdateProgressEvent>(
      "update:download-progress",
      (ev) => {
        setDownloadProgress(ev.payload);
      }
    );
    return () => {
      unlistenConfig.then((fn) => fn());
      unlistenUpdateAvailable.then((fn) => fn());
      unlistenOpenUpdate.then((fn) => fn());
      unlistenProgress.then((fn) => fn());
    };
  }, [handleCheckForUpdates]);

  async function loadInitial() {
    const [cfg, sec, autoEnabled] = await Promise.all([
      ipc.getConfig(),
      ipc.getSecretStatus(),
      ipc.getAutostart().catch(() => false),
    ]);
    configRef.current = cfg;
    setConfig(cfg);
    setSelectedProvider(cfg.activeProvider);
    setSelectedOpenaiProfile(cfg.openaiCompat.activeProfile);
    setSecrets(sec);
    setAutostart(autoEnabled);
    setProcessListDraft(
      (cfg.scopeMode === "blacklist" ? cfg.blacklist : cfg.whitelist).join("\n")
    );
  }

  async function handleToggleAutostart() {
    if (autostartBusy) return;
    setAutostartBusy(true);
    try {
      const next = await ipc.setAutostart(!autostart);
      setAutostart(next);
    } catch (e) {
      showToast(`设置开机自启失败: ${String(e)}`);
    } finally {
      setAutostartBusy(false);
    }
  }

  function showToast(msg: string) {
    setToast(msg);
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current);
    }
    toastTimerRef.current = window.setTimeout(() => {
      setToast(null);
      toastTimerRef.current = null;
    }, 2400);
  }

  async function persistConfig(
    nextCfg: AppConfig,
    activateProvider?: ProviderId
  ): Promise<boolean> {
    if (autoSaveTimerRef.current !== null) {
      window.clearTimeout(autoSaveTimerRef.current);
      autoSaveTimerRef.current = null;
    }
    const prevCfg = configRef.current;
    configRef.current = nextCfg;
    setConfig(nextCfg);
    pendingSelfSavesRef.current += 1;
    try {
      const saved = await ipc.saveConfig(nextCfg, activateProvider);
      configRef.current = saved;
      setConfig(saved);
      return true;
    } catch (e) {
      pendingSelfSavesRef.current = Math.max(0, pendingSelfSavesRef.current - 1);
      if (prevCfg) {
        configRef.current = prevCfg;
        setConfig(prevCfg);
      }
      showToast(`保存失败: ${String(e)}`);
      return false;
    }
  }

  async function patchAndSaveConfig(patch: Partial<AppConfig>): Promise<boolean> {
    const current = configRef.current;
    if (!current) return false;
    return persistConfig({ ...current, ...patch });
  }

  function updateConfigDraftAndAutoSave(
    updater: (prev: AppConfig) => AppConfig
  ) {
    const current = configRef.current;
    if (!current) return;
    const nextCfg = updater(current);
    configRef.current = nextCfg;
    setConfig(nextCfg);
    if (autoSaveTimerRef.current !== null) {
      window.clearTimeout(autoSaveTimerRef.current);
    }
    autoSaveTimerRef.current = window.setTimeout(() => {
      autoSaveTimerRef.current = null;
      if (configRef.current) {
        void persistConfig(configRef.current);
      }
    }, 450);
  }

  async function flushPendingConfigSave() {
    if (autoSaveTimerRef.current !== null) {
      window.clearTimeout(autoSaveTimerRef.current);
      autoSaveTimerRef.current = null;
      if (configRef.current) {
        await persistConfig(configRef.current);
      }
    }
  }

  function selectPairLang(side: "secondary" | "target", code: string) {
    const current = configRef.current;
    if (!current) return;
    if (side === "secondary") {
      if (code === current.secondaryLang) return;
      const nextTarget =
        code === current.targetLang ? current.secondaryLang : current.targetLang;
      void patchAndSaveConfig({ secondaryLang: code, targetLang: nextTarget });
    } else {
      if (code === current.targetLang) return;
      const nextSecondary =
        code === current.secondaryLang
          ? current.targetLang
          : current.secondaryLang;
      void patchAndSaveConfig({ targetLang: code, secondaryLang: nextSecondary });
    }
  }

  function swapLangPair() {
    const current = configRef.current;
    if (!current) return;
    void patchAndSaveConfig({
      secondaryLang: current.targetLang,
      targetLang: current.secondaryLang,
    });
  }

  async function commitSecret(
    kind: SecretKind,
    rawValue: string,
    clearInput: (v: string) => void
  ) {
    const trimmed = rawValue.trim();
    if (!trimmed) return;
    try {
      const status = await ipc.saveSecret(kind, trimmed);
      setSecrets(status);
      clearInput("");
    } catch (e) {
      showToast(`密钥保存失败: ${String(e)}`);
    }
  }

  async function flushProviderSecrets(providerId: ProviderId) {
    if (providerId === "deepl") {
      await commitSecret("deeplApiKey", deeplKeyInput, setDeeplKeyInput);
    } else if (providerId === "tencent") {
      await commitSecret("tencentSecretId", tencentIdInput, setTencentIdInput);
      await commitSecret("tencentSecretKey", tencentKeyInput, setTencentKeyInput);
    }
  }

  function clearOpenaiProbeResults() {
    openaiTabRevision.current += 1;
    setOpenaiModels([]);
    setFetchingModels(false);
    setFetchModelsError(null);
    setModelDropdownOpen(false);
    setModelFiltering(false);
    setTestingProvider((prev) => prev === "openAiCompat" ? null : prev);
    setTestResults((prev) => ({ ...prev, openAiCompat: undefined }));
  }

  function selectOpenaiProfile(id: OpenAiProfileId) {
    if (id === selectedOpenaiProfile) return;
    setSelectedOpenaiProfile(id);
    setOpenaiProfileEdits({});
    setOpenaiKeyInput("");
    clearOpenaiProbeResults();
  }

  function editOpenaiProfile(patch: Partial<OpenAiProfileConfig>) {
    setOpenaiProfileEdits((prev) => ({ ...prev, ...patch }));
  }

  function openaiDraft(current: AppConfig) {
    return {
      profileId: selectedOpenaiProfile,
      profile: {
        ...current.openaiCompat.profiles[selectedOpenaiProfile],
        ...openaiProfileEdits,
      },
      apiKey: openaiKeyInput.trim() || undefined,
    };
  }

  function parseProcessList(raw: string): string[] {
    return raw
      .split(/\r?\n|,/)
      .map((s) => s.trim().toLowerCase())
      .filter(Boolean);
  }

  async function commitProcessList(raw: string, modeOverride?: ScopeMode) {
    if (processListTimerRef.current !== null) {
      window.clearTimeout(processListTimerRef.current);
      processListTimerRef.current = null;
    }
    const current = configRef.current;
    if (!current) return;
    const mode = modeOverride ?? current.scopeMode;
    const parsedList = parseProcessList(raw);
    await patchAndSaveConfig(
      mode === "blacklist"
        ? { blacklist: parsedList }
        : { whitelist: parsedList }
    );
  }

  function handleProcessListChange(raw: string) {
    setProcessListDraft(raw);
    if (processListTimerRef.current !== null) {
      window.clearTimeout(processListTimerRef.current);
    }
    processListTimerRef.current = window.setTimeout(() => {
      processListTimerRef.current = null;
      void commitProcessList(raw);
    }, 450);
  }

  async function handleApplyProvider(providerId: ProviderId) {
    const current = configRef.current;
    if (!current || applyingProvider) return;
    setApplyingProvider(true);
    try {
      if (providerId === "openAiCompat") {
        await flushPendingConfigSave();
        const draft = openaiDraft(current);
        pendingSelfSavesRef.current += 1;
        try {
          const [saved, status] = await ipc.saveOpenaiProfile(draft);
          configRef.current = saved;
          setConfig(saved);
          setSecrets(status);
          setOpenaiProfileEdits({});
          setOpenaiKeyInput("");
        } catch (e) {
          pendingSelfSavesRef.current = Math.max(0, pendingSelfSavesRef.current - 1);
          showToast(`保存失败：${String(e)}`);
        }
        return;
      }
      await flushProviderSecrets(providerId);
      await flushPendingConfigSave();
      await persistConfig(configRef.current ?? current, providerId);
    } finally {
      setApplyingProvider(false);
    }
  }

  async function handleDeleteSecret(kind: SecretKind) {
    const status = await ipc.deleteSecret(kind);
    setSecrets(status);
  }

  async function handleDeleteOpenaiKey() {
    try {
      await handleDeleteSecret({ openAiApiKey: selectedOpenaiProfile });
    } catch (e) {
      showToast(`删除密钥失败：${String(e)}`);
    }
  }

  async function handleTestConnection(providerId: ProviderId) {
    const current = configRef.current;
    if (!current) return;
    const revision = openaiTabRevision.current;
    const draft = providerId === "openAiCompat" ? openaiDraft(current) : undefined;
    const isCurrent = () => !draft || revision === openaiTabRevision.current;
    setTestingProvider(providerId);
    try {
      if (!draft) {
        await flushProviderSecrets(providerId);
        await flushPendingConfigSave();
      }
      const res = await ipc.testProviderConnection(
        providerId,
        draft ? undefined : configRef.current ?? current,
        draft
      );
      if (isCurrent()) setTestResults((prev) => ({ ...prev, [providerId]: res }));
    } catch (e) {
      if (isCurrent()) {
        setTestResults((prev) => ({
          ...prev,
          [providerId]: { ok: false, latencyMs: 0, sampleOutput: null, error: String(e) },
        }));
      }
    } finally {
      if (isCurrent()) setTestingProvider((prev) => prev === providerId ? null : prev);
    }
  }

  async function handleFetchOpenaiModels() {
    if (!config || fetchingModels) return;
    const revision = openaiTabRevision.current;
    const { profileId, profile, apiKey } = openaiDraft(config);
    setFetchingModels(true);
    setFetchModelsError(null);
    try {
      const models = await ipc.listOpenaiModels(
        profileId, profile.baseUrl, apiKey
      );
      if (revision !== openaiTabRevision.current) return;
      setOpenaiModels(models);
      setModelFiltering(false);
      setModelDropdownOpen(true);
    } catch (e) {
      if (revision === openaiTabRevision.current) setFetchModelsError(String(e));
    } finally {
      if (revision === openaiTabRevision.current) setFetchingModels(false);
    }
  }

  function resetImageTest() {
    imageRevision.current += 1;
    setImageTranslateTestResult(null);
  }

  async function deleteImageSecret(kind: SecretKind) {
    resetImageTest();
    try {
      await handleDeleteSecret(kind);
    } catch (error) {
      showToast(`删除凭据失败：${String(error)}`);
    }
  }

  function updateScreenshotTranslate(
    updater: (prev: ScreenshotTranslateConfig) => ScreenshotTranslateConfig,
    immediate = false
  ) {
    resetImageTest();
    if (immediate) {
      const current = configRef.current;
      if (!current) return;
      void persistConfig({
        ...current,
        screenshotTranslate: updater(current.screenshotTranslate),
      });
      return;
    }
    updateConfigDraftAndAutoSave((prev) => ({
      ...prev,
      screenshotTranslate: updater(prev.screenshotTranslate),
    }));
  }

  async function saveWorkspace() {
    const current = configRef.current;
    if (!current || workspaceDraft === null) return;
    const shot = current.screenshotTranslate;
    const workspaceId = workspaceDraft.trim();
    if (workspaceId === shot.bailian.workspaceId || await persistConfig({
      ...current,
      screenshotTranslate: {
        ...shot,
        bailian: { ...shot.bailian, workspaceId },
      },
    })) {
      setWorkspaceDraft((value) => value === workspaceDraft ? null : value);
    }
  }

  async function handleTestImageTranslate() {
    const current = configRef.current;
    if (!current || testingImageTranslate) return;
    const revision = imageRevision.current;
    const youdao = current.screenshotTranslate.provider === "youdao";
    setTestingImageTranslate(true);
    setImageTranslateTestResult(null);
    try {
      await flushPendingConfigSave();
      if (revision !== imageRevision.current) return;
      // Test the visible draft even if saving it failed. Rust validates before sending.
      const shot = current.screenshotTranslate;
      const res = await ipc.testImageTranslationConnection({
        config: youdao || workspaceDraft === null ? shot : {
          ...shot,
          bailian: { ...shot.bailian, workspaceId: workspaceDraft },
        },
        apiKey: (youdao ? youdaoSecretInput : imageTranslateKeyInput).trim() || undefined,
        appId: youdao ? youdaoIdInput.trim() || undefined : undefined,
      });
      if (revision === imageRevision.current) setImageTranslateTestResult(res);
    } catch (e) {
      if (revision !== imageRevision.current) return;
      setImageTranslateTestResult({
        ok: false,
        latencyMs: 0,
        sampleOutput: null,
        error: String(e),
      });
    } finally {
      setTestingImageTranslate(false);
    }
  }

  if (!config || !secrets) {
    const loadingPalette = resolveGuiSettingsPalette("system", systemDark);
    return (
      <div
        className="h-screen w-screen flex flex-col items-center justify-center gap-2.5 text-xs select-none"
        style={{ background: loadingPalette.railBg, color: loadingPalette.muted }}
      >
        <div
          className="w-[34px] h-[34px] rounded-[9px] inline-flex items-center justify-center text-[14px] font-bold tracking-tight"
          style={{ background: loadingPalette.btnBg, color: loadingPalette.btnText }}
        >
          ET
        </div>
        <div className="flex items-center gap-1.5">
          <span>正在打开 EchoType</span>
          <span className="inline-flex items-center gap-1">
            {[0, 160, 320].map((delayMs) => (
              <span
                key={delayMs}
                className="w-1 h-1 rounded-full echotype-breathe-dot"
                style={{
                  background: loadingPalette.btnBg,
                  animationDelay: `${delayMs}ms`,
                }}
              />
            ))}
          </span>
        </div>
      </div>
    );
  }

  const c = resolveGuiSettingsPalette(guiThemeVal, systemDark);
  const overlayTheme = THEMES[config.theme] ?? THEMES.midnightInk;
  const opacityVal = config.overlayOpacity ?? 85;
  const maxLinesVal = config.overlayMaxLines ?? 4;
  const fontFamilyVal = config.overlayFontFamily ?? "system";
  const fontSizeVal = config.overlayFontSize ?? 13;
  const resolvedPreviewFont = resolveFontFamily(fontFamilyVal);
  const previewTranslated = mockPreviewTranslate(previewInput);
  const previewInputWidth = previewBoxWidth === "narrow" ? 320 : 480;

  const navItems: { id: NavTab; label: string }[] = [
    { id: "providers", label: "翻译引擎" },
    { id: "screenshot", label: "截图翻译" },
    { id: "general", label: "通用与语种" },
    { id: "appearance", label: "外观与主题" },
    { id: "privacy", label: "隐私与范围" },
  ];

  const activeNavMeta = navItems.find((n) => n.id === tab) ?? navItems[0];
  const activeOpenaiProfile = config.openaiCompat.activeProfile;
  const openaiProfile = openaiDraft(config).profile;
  const openaiIsActive =
    config.activeProvider === "openAiCompat" && activeOpenaiProfile === selectedOpenaiProfile;
  const openaiHasEdits = Object.keys(openaiProfileEdits).length > 0 || !!openaiKeyInput.trim();
  const openaiModel = openaiProfile.model.trim().toLowerCase();
  const savedOpenaiProfile = config.openaiCompat.profiles[activeOpenaiProfile];
  const providerMeta: {
    id: ProviderId;
    label: string;
    desc: string;
    configured: boolean;
  }[] = [
    {
      id: "openAiCompat",
      label: "OpenAI 兼容",
      desc: OPENAI_PROFILES.find(({ id }) => id === activeOpenaiProfile)?.label ?? "阿里云百炼",
      configured:
        !!savedOpenaiProfile.baseUrl.trim() && !!savedOpenaiProfile.model.trim() &&
        (secrets.openaiKeyProfiles.includes(activeOpenaiProfile) ||
          savedOpenaiProfile.baseUrl.includes("127.0.0.1") ||
          savedOpenaiProfile.baseUrl.includes("localhost")),
    },
    {
      id: "deepl",
      label: "DeepL",
      desc: "Free / Pro",
      configured: secrets.hasDeeplKey,
    },
    {
      id: "tencent",
      label: "腾讯翻译",
      desc: "腾讯云 TMT",
      configured: secrets.hasTencentId && secrets.hasTencentKey,
    },
  ];
  const activeProvider = providerMeta.find((p) => p.id === config.activeProvider);
  const activeProviderLabel = activeProvider?.label ?? "DeepL";
  const providerReady = activeProvider?.configured ?? false;
  const statusLabel = !config.enabled ? "已暂停"
    : !providerReady ? "待配置"
    : isMac && permissions && !permissions.accessibilityGranted ? "待授权" : "运行中";

  return (
    <div
      className="h-screen w-screen flex p-2.5 pl-0 overflow-hidden text-xs select-none"
      style={{ background: c.railBg, color: c.text }}
    >
      {/* Arc Spatial Recessed Left Sidebar */}
      <aside className="w-[210px] shrink-0 px-3 py-1.5 flex flex-col justify-between">
        <div className="space-y-3">
          {/* Brand Row */}
          <div className="px-1 pt-0.5 flex items-center justify-between">
            <div className="flex items-center gap-2">
              <img
                src={appIcon}
                alt="EchoType"
                draggable={false}
                className="w-6 h-6 shrink-0 object-contain"
              />
              <span className="font-semibold text-[13px] tracking-tight">
                EchoType
              </span>
            </div>
            <button
              type="button"
              onClick={() => void handleCheckForUpdates(true)}
              title={
                updateInfo?.hasUpdate
                  ? `发现新版本 v${updateInfo.latestVersion}，点击查看更新`
                  : "点击检查 GitHub Releases 更新"
              }
              className="relative inline-flex items-center gap-1 text-[10px] font-mono px-1.5 py-0.5 rounded cursor-pointer transition-colors"
              style={{
                background: updateInfo?.hasUpdate ? c.accentSoft : c.subtleBg,
                border: `1px solid ${
                  updateInfo?.hasUpdate ? c.btnBg : c.border
                }`,
                color: updateInfo?.hasUpdate ? c.text : c.muted,
              }}
            >
              <span>v{appVersion}</span>
              {updateInfo?.hasUpdate && (
                <span
                  className="w-1.5 h-1.5 rounded-full"
                  style={{ background: c.btnBg }}
                />
              )}
            </button>
          </div>

          {/* Arc Pinned Quick-Status Tiles */}
          <div ref={langPickerRef} className="relative">
            <div className="grid grid-cols-2 gap-1.5">
              <button
                type="button"
                onClick={() => void ipc.toggleEnabled()}
                title="点击快速启用 / 暂停实时翻译"
                className="text-left p-2 rounded-[9px] cursor-pointer transition-colors"
                style={{
                  background: c.subtleBg,
                  border: `1px solid ${c.border}`,
                  boxShadow: c.tileShadow,
                }}
              >
                <div className="flex items-center justify-between mb-1">
                  <span
                    className="w-2 h-2 rounded-full"
                    style={{
                      background: statusLabel === "运行中" ? c.successText : c.muted,
                    }}
                  />
                  <span
                    className="text-[10px] truncate max-w-[54px]"
                    style={{ color: c.muted }}
                  >
                    {activeProviderLabel}
                  </span>
                </div>
                <div className="text-[11px] font-semibold">
                  {statusLabel}
                </div>
              </button>

              <button
                type="button"
                onClick={() => setLangPickerOpen((prev) => !prev)}
                aria-expanded={langPickerOpen}
                title="点击选择互译语种"
                className="text-left p-2 rounded-[9px] cursor-pointer transition-colors"
                style={{
                  background: langPickerOpen ? c.accentSoft : c.subtleBg,
                  border: `1px solid ${langPickerOpen ? c.btnBg : c.border}`,
                  boxShadow: c.tileShadow,
                }}
              >
                <div
                  className="flex items-center justify-between text-[10px] mb-1"
                  style={{ color: c.muted }}
                >
                  <span>当前互译</span>
                  <span className="text-[9px] leading-none opacity-80">
                    {langPickerOpen ? "▴" : "▾"}
                  </span>
                </div>
                <div className="text-[11px] font-semibold truncate">
                  {LANG_SHORT[config.secondaryLang] ??
                    config.secondaryLang.toUpperCase()}{" "}
                  ⇄{" "}
                  {LANG_SHORT[config.targetLang] ??
                    config.targetLang.toUpperCase()}
                </div>
              </button>
            </div>

            {langPickerOpen && (
              <div
                className="absolute left-0 top-full mt-1.5 z-50 w-[236px] rounded-[11px] p-2.5"
                style={{
                  background: c.winBg,
                  border: `1px solid ${c.border}`,
                  boxShadow:
                    "0 12px 32px rgba(0, 0, 0, 0.36), 0 2px 6px rgba(0, 0, 0, 0.18)",
                }}
              >
                <div
                  className="flex items-center justify-between gap-1.5 pb-2 mb-2"
                  style={{ borderBottom: `1px solid ${c.border}` }}
                >
                  <span
                    className="flex-1 text-center text-[10px] font-medium"
                    style={{ color: c.muted }}
                  >
                    母语 ·{" "}
                    <span style={{ color: c.text }}>
                      {LANG_SHORT[config.secondaryLang] ??
                        config.secondaryLang.toUpperCase()}
                    </span>
                  </span>
                  <button
                    type="button"
                    onClick={swapLangPair}
                    title="对调互译方向"
                    className="px-2 py-0.5 rounded-[6px] text-[11px] font-medium cursor-pointer transition-colors"
                    style={{
                      background: c.subtleBg,
                      border: `1px solid ${c.border}`,
                      color: c.text,
                    }}
                  >
                    ⇄
                  </button>
                  <span
                    className="flex-1 text-center text-[10px] font-medium"
                    style={{ color: c.muted }}
                  >
                    目标 ·{" "}
                    <span style={{ color: c.text }}>
                      {LANG_SHORT[config.targetLang] ??
                        config.targetLang.toUpperCase()}
                    </span>
                  </span>
                </div>

                <div className="grid grid-cols-2 gap-1.5">
                  {(
                    [
                      { side: "secondary", selected: config.secondaryLang },
                      { side: "target", selected: config.targetLang },
                    ] as const
                  ).map((col) => (
                    <div key={col.side} className="space-y-1">
                      {Object.keys(LANG_ZH_HINT).map((code) => {
                        const active = col.selected === code;
                        return (
                          <button
                            key={`${col.side}-${code}`}
                            type="button"
                            onClick={() => selectPairLang(col.side, code)}
                            className="w-full px-2 py-1.5 rounded-[7px] flex items-center justify-between text-left cursor-pointer transition-colors"
                            style={{
                              background: active ? c.accentSoft : c.subtleBg,
                              border: `1px solid ${active ? c.btnBg : "transparent"}`,
                              color: c.text,
                            }}
                          >
                            <span className="text-[11px] font-semibold">
                              {LANG_SHORT[code] ?? code.toUpperCase()}
                            </span>
                            <span
                              className="text-[10px]"
                              style={{ color: active ? c.text : c.muted }}
                            >
                              {LANG_ZH_HINT[code]}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  ))}
                </div>
              </div>
            )}
          </div>

          {/* Left Navigation List */}
          <nav className="space-y-1 pt-0.5">
            {navItems.map((item) => {
              const act = tab === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  onClick={() => setTab(item.id)}
                  className="w-full text-left px-2.5 py-2 rounded-[8px] cursor-pointer transition-all flex items-center gap-2.5"
                  style={{
                    background: act ? c.activeNavBg : "transparent",
                    color: act ? c.activeNavText : c.muted,
                    fontWeight: act ? 500 : 400,
                    border: act
                      ? `1px solid ${c.border}`
                      : "1px solid transparent",
                    boxShadow: act ? c.tileShadow : undefined,
                  }}
                >
                  <NavIcon id={item.id} />
                  <span>{item.label}</span>
                </button>
              );
            })}
          </nav>
        </div>

        {/* Bottom Master Switch */}
        <div
          className="px-2.5 py-2 rounded-[9px] flex items-center justify-between"
          style={{
            background: c.subtleBg,
            border: `1px solid ${c.border}`,
          }}
        >
          <span className="text-[11.5px]" style={{ color: c.text }}>
            实时监听
          </span>
          <FlatSwitch
            checked={config.enabled}
            c={c}
            onToggle={() => void ipc.toggleEnabled()}
          />
        </div>
      </aside>

      {/* Right Elevated Floating Sheet */}
      <main
        className="relative flex-1 flex flex-col min-w-0 rounded-[14px] overflow-hidden"
        style={{
          background: c.winBg,
          border: `1px solid ${c.border}`,
          boxShadow: c.sheetShadow,
        }}
      >
        {toast && (
          <span
            role="alert"
            className="absolute right-5 top-2.5 z-50 max-w-[calc(100%-2.5rem)] wrap-anywhere pointer-events-none text-[11px] px-2.5 py-1 rounded-md"
            style={{
              background: c.cardBg,
              border: `1px solid ${c.errorText}`,
              color: c.errorText,
              boxShadow: c.sheetShadow,
            }}
          >
            {toast}
          </span>
        )}
        <header
          className="px-6 py-3.5 flex items-center justify-between gap-4 shrink-0"
          style={{ borderBottom: `1px solid ${c.border}` }}
        >
          <div className="min-w-0">
            <h1 className="font-semibold text-[15px] leading-tight">
              {activeNavMeta.label}
            </h1>
          </div>
        </header>

        <OverlayScrollArea
          resetKey={`${tab}:${selectedProvider}`}
          isDark={guiIsDark}
          contentClassName={
            tab === "appearance" ? "px-6 py-3 select-text" : "px-6 py-4 select-text"
          }
        >
          <div
            className={
              tab === "appearance"
                ? "max-w-2xl mx-auto space-y-2.5"
                : "max-w-2xl mx-auto space-y-3.5"
            }
          >
            {isMac && permissions && !permissions.accessibilityGranted && (
              <aside
                aria-label="macOS 权限"
                className="p-3 rounded-[9px] flex items-center justify-between gap-3"
                style={{ background: c.subtleBg, color: c.text }}
              >
                <span className="text-xs font-medium">
                  需要授权辅助功能
                </span>
                <button
                  type="button"
                  className="shrink-0 px-2.5 py-1.5 rounded-md text-xs cursor-pointer"
                  style={{ background: c.btnBg, color: c.btnText }}
                  onClick={() => void ipc.openMacPermissions().catch((error) => showToast(String(error)))}
                >
                  打开系统设置
                </button>
              </aside>
            )}
            {tab === "providers" && (
              <>
                <div className="grid grid-cols-3 gap-2.5">
                  {providerMeta.map((p) => {
                    const isViewing = selectedProvider === p.id;
                    const isCurrentActive = config.activeProvider === p.id;
                    return (
                      <button
                        key={p.id}
                        type="button"
                        onClick={() => setSelectedProvider(p.id)}
                        className="text-left p-3 rounded-[10px] cursor-pointer transition-all space-y-1.5"
                        style={{
                          background: isViewing
                            ? c.accentSoft
                            : isCurrentActive
                              ? c.greenSoft
                              : c.cardBg,
                          border: isViewing
                            ? `1.5px solid ${c.btnBg}`
                            : isCurrentActive
                              ? `1.5px solid ${c.successText}`
                              : `1px solid ${c.border}`,
                          boxShadow: isViewing ? c.tileShadow : undefined,
                        }}
                      >
                        <div className="flex items-center justify-between gap-2">
                          <span className="font-semibold text-[12.5px] inline-flex items-center gap-1.5 min-w-0 truncate">
                            {isViewing && !isCurrentActive && (
                              <span
                                className="w-1.5 h-1.5 rounded-full shrink-0"
                                style={{ background: c.btnBg }}
                              />
                            )}
                            <span className="truncate">{p.label}</span>
                          </span>
                          {isCurrentActive && p.configured ? (
                            <span
                              className="inline-flex items-center gap-1 text-[10px] font-medium px-1.5 py-0.5 rounded-full shrink-0"
                              style={{
                                background: c.greenSoft,
                                color: c.successText,
                                border: `1px solid ${c.successText}`,
                              }}
                            >
                              <span
                                className="w-1.5 h-1.5 rounded-full"
                                style={{ background: c.successText }}
                              />
                              使用中
                            </span>
                          ) : (
                            <span
                              className="text-[10px] px-1.5 py-0.5 rounded-full shrink-0"
                              style={{
                                background: p.configured ? c.greenSoft : c.subtleBg,
                                color: p.configured ? c.successText : c.muted,
                              }}
                            >
                              {p.configured ? "已配置" : "待配置"}
                            </span>
                          )}
                        </div>
                        <div
                          className="text-[11px] truncate"
                          style={{ color: c.muted }}
                        >
                          {p.desc}
                        </div>
                      </button>
                    );
                  })}
                </div>

                <TrialCard
                  colors={c}
                  config={config}
                  shortcutLabel={shortcutLabel}
                />
                {selectedProvider === "deepl" && (
                  <SectionCard c={c}>
                    <FlatSecretRow
                      label="Auth Key"
                      hint=":fx 密钥自动使用免费接口"
                      hasSaved={secrets.hasDeeplKey}
                      value={deeplKeyInput}
                      placeholder="输入 DeepL Auth Key"
                      c={c}
                      onChange={setDeeplKeyInput}
                      onCommit={() =>
                        void commitSecret(
                          "deeplApiKey",
                          deeplKeyInput,
                          setDeeplKeyInput
                        )
                      }
                      onDelete={() => void handleDeleteSecret("deeplApiKey")}
                    />
                    <FlatRow
                      label="使用 Free 端点"
                      hint="api-free.deepl.com"
                      c={c}
                    >
                      <FlatSwitch
                        checked={config.deepl.useFreeApi}
                        c={c}
                        onToggle={() =>
                          void patchAndSaveConfig({
                            deepl: {
                              ...config.deepl,
                              useFreeApi: !config.deepl.useFreeApi,
                            },
                          })
                        }
                      />
                    </FlatRow>
                    <FlatRow
                      label="自定义端点"
                      hint="可选，留空走官方地址"
                      last
                      c={c}
                    >
                      <input
                        type="text"
                        value={config.deepl.customEndpoint}
                        onChange={(e) => {
                          const val = e.target.value;
                          updateConfigDraftAndAutoSave((prev) => ({
                            ...prev,
                            deepl: {
                              ...prev.deepl,
                              customEndpoint: val,
                            },
                          }));
                        }}
                        onBlur={() => void flushPendingConfigSave()}
                        placeholder="https://..."
                        className="w-60 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                        style={{
                          background: c.inputBg,
                          border: `1px solid ${c.border}`,
                          color: c.text,
                        }}
                      />
                    </FlatRow>
                  </SectionCard>
                )}

                {selectedProvider === "tencent" && (
                  <SectionCard c={c}>
                    <FlatSecretRow
                      label="SecretId"
                      hasSaved={secrets.hasTencentId}
                      value={tencentIdInput}
                      placeholder="输入腾讯云 SecretId"
                      c={c}
                      onChange={setTencentIdInput}
                      onCommit={() =>
                        void commitSecret(
                          "tencentSecretId",
                          tencentIdInput,
                          setTencentIdInput
                        )
                      }
                      onDelete={() =>
                        void handleDeleteSecret("tencentSecretId")
                      }
                    />
                    <FlatSecretRow
                      label="SecretKey"
                      hasSaved={secrets.hasTencentKey}
                      value={tencentKeyInput}
                      placeholder="输入腾讯云 SecretKey"
                      c={c}
                      onChange={setTencentKeyInput}
                      onCommit={() =>
                        void commitSecret(
                          "tencentSecretKey",
                          tencentKeyInput,
                          setTencentKeyInput
                        )
                      }
                      onDelete={() =>
                        void handleDeleteSecret("tencentSecretKey")
                      }
                    />
                    <FlatRow label="地域 (Region)" c={c}>
                      <select
                        value={config.tencent.region}
                        onChange={(e) =>
                          void patchAndSaveConfig({
                            tencent: {
                              ...config.tencent,
                              region: e.target.value,
                            },
                          })
                        }
                        className="w-60 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                        style={{
                          background: c.inputBg,
                          border: `1px solid ${c.border}`,
                          color: c.text,
                        }}
                      >
                        <option value="ap-guangzhou">
                          华南地区（广州 ap-guangzhou）
                        </option>
                        <option value="ap-shanghai">
                          华东地区（上海 ap-shanghai）
                        </option>
                        <option value="ap-beijing">
                          华北地区（北京 ap-beijing）
                        </option>
                        <option value="ap-hongkong">
                          港澳台（香港 ap-hongkong）
                        </option>
                        <option value="ap-singapore">
                          亚太东南（新加坡 ap-singapore）
                        </option>
                      </select>
                    </FlatRow>
                    <FlatRow label="ProjectId" hint="默认为 0" last c={c}>
                      <input
                        type="number"
                        value={config.tencent.projectId}
                        onChange={(e) => {
                          const val = Number(e.target.value) || 0;
                          updateConfigDraftAndAutoSave((prev) => ({
                            ...prev,
                            tencent: {
                              ...prev.tencent,
                              projectId: val,
                            },
                          }));
                        }}
                        onBlur={() => void flushPendingConfigSave()}
                        className="w-60 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                        style={{
                          background: c.inputBg,
                          border: `1px solid ${c.border}`,
                          color: c.text,
                        }}
                      />
                    </FlatRow>
                  </SectionCard>
                )}

                {selectedProvider === "openAiCompat" && (
                  <SectionCard c={c}>
                    <div
                      role="group"
                      aria-label="OpenAI 兼容预设"
                      className="py-3 flex flex-wrap gap-1.5"
                      style={{ borderBottom: `1px solid ${c.border}` }}
                    >
                      {OPENAI_PROFILES.map(({ id, label, recommended }) => {
                        const selected = id === selectedOpenaiProfile;
                        return (
                          <button
                            key={id}
                            type="button"
                            aria-pressed={selected}
                            disabled={applyingProvider}
                            onClick={() => selectOpenaiProfile(id)}
                            className="px-2.5 py-1 rounded-md text-xs cursor-pointer inline-flex items-center gap-1.5"
                            style={{
                              background: selected ? c.accentSoft : c.subtleBg,
                              border: `1px solid ${selected ? c.btnBg : c.border}`,
                              color: c.text,
                            }}
                          >
                            <span>{label}</span>
                            {recommended && (
                              <span
                                className="px-1.5 py-0.2 rounded text-[10px] font-medium leading-tight"
                                style={{
                                  background: c.greenSoft,
                                  color: c.successText,
                                }}
                              >
                                推荐
                              </span>
                            )}
                          </button>
                        );
                      })}
                    </div>
                    <fieldset key={selectedOpenaiProfile} disabled={applyingProvider}>
                      <FlatRow
                        label="Base URL"
                        hint={selectedOpenaiProfile === "bailian" ? "可使用 Workspace 专属域名" : undefined}
                        c={c}
                      >
                        <input
                          type="text"
                          value={openaiProfile.baseUrl}
                          onChange={(e) => {
                            clearOpenaiProbeResults();
                            editOpenaiProfile({ baseUrl: e.target.value });
                          }}
                          className="w-60 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                          style={{
                            background: c.inputBg,
                            border: `1px solid ${c.border}`,
                            color: c.text,
                          }}
                        />
                      </FlatRow>
                      <FlatSecretRow
                        label="API Key"
                        hint={
                          selectedOpenaiProfile === "ollama"
                            ? "本地 Ollama 可留空"
                            : secrets.openaiKeyProfiles.includes(selectedOpenaiProfile)
                              ? undefined
                              : "待配置"
                        }
                        hasSaved={secrets.openaiKeyProfiles.includes(selectedOpenaiProfile)}
                        value={openaiKeyInput}
                        placeholder="sk-..."
                        c={c}
                        onChange={setOpenaiKeyInput}
                        onDelete={() => void handleDeleteOpenaiKey()}
                      />
                      <FlatRow
                        label="Model"
                        hint={
                          openaiModels.length > 0
                            ? `已加载 ${openaiModels.length} 个模型，输入关键词可实时搜索`
                            : selectedOpenaiProfile === "bailian"
                              ? "推荐 qwen-mt-flash / qwen-mt-plus（千问专用翻译模型），或点击右侧获取列表"
                              : "点击右侧获取模型列表，或直接输入模型 ID"
                        }
                        c={c}
                      >
                        <div className="flex flex-col items-end gap-1">
                          <ModelCombobox
                            value={openaiProfile.model}
                            models={openaiModels}
                            open={modelDropdownOpen}
                            filtering={modelFiltering}
                            fetching={fetchingModels}
                            c={c}
                            onOpenChange={(nextOpen) => {
                              setModelDropdownOpen(nextOpen);
                              if (!nextOpen) setModelFiltering(false);
                            }}
                            onChange={(nextModel) => {
                              setModelFiltering(true);
                              if (openaiModels.length > 0) {
                                setModelDropdownOpen(true);
                              }
                              editOpenaiProfile({ model: nextModel });
                            }}
                            onSelect={(selectedModel) => {
                              setModelDropdownOpen(false);
                              setModelFiltering(false);
                              editOpenaiProfile({ model: selectedModel });
                            }}
                            onFetch={() => void handleFetchOpenaiModels()}
                          />
                          {fetchModelsError && (
                            <div
                              className="text-[11px] max-w-[320px] text-right"
                              style={{ color: c.errorText }}
                            >
                              {fetchModelsError}
                            </div>
                          )}
                        </div>
                      </FlatRow>
                      <FlatRow label="流式输出" hint="边生成边上屏" c={c}>
                        <FlatSwitch
                          checked={openaiProfile.stream}
                          c={c}
                          onToggle={() =>
                            editOpenaiProfile({ stream: !openaiProfile.stream })
                          }
                        />
                      </FlatRow>
                      <FlatRow label="Temperature" c={c}>
                        <input
                          type="number"
                          min={0}
                          max={2}
                          step={0.1}
                          value={openaiProfile.temperature}
                          disabled={openaiModel.startsWith("qwen-mt")}
                          onChange={(e) =>
                            editOpenaiProfile({ temperature: Math.min(2, Math.max(0, Number(e.target.value))) })
                          }
                          className="w-24 px-2.5 py-1.5 rounded-md text-xs focus:outline-none disabled:opacity-50"
                          style={{
                            background: c.inputBg,
                            border: `1px solid ${c.border}`,
                            color: c.text,
                          }}
                        />
                      </FlatRow>
                      <div className="py-3 space-y-1.5">
                        <div className="flex items-center justify-between gap-2">
                          <div className="text-xs font-medium">
                            System Prompt（支持 {"{source}"} / {"{target}"}）
                          </div>
                          <button
                            type="button"
                            disabled={
                              openaiProfile.systemPrompt ===
                              DEFAULT_OPENAI_SYSTEM_PROMPT
                            }
                            onClick={() => editOpenaiProfile({ systemPrompt: DEFAULT_OPENAI_SYSTEM_PROMPT })}
                            className="px-2 py-0.5 rounded text-[11px] font-medium cursor-pointer disabled:opacity-40 disabled:cursor-default transition-opacity"
                            style={{
                              background: c.subtleBg,
                              border: `1px solid ${c.border}`,
                              color: c.text,
                            }}
                          >
                            重置默认
                          </button>
                        </div>
                        {openaiModel.startsWith("qwen-mt") && (
                          <p
                            className="text-[11px] leading-relaxed"
                            style={{
                              color:
                                openaiModel === "qwen-mt-uni" ||
                                openaiModel.startsWith("qwen-mt-image")
                                  ? c.errorText
                                  : c.muted,
                            }}
                          >
                            {openaiModel === "qwen-mt-uni"
                              ? "qwen-mt-uni 用于全模态文档翻译。纯文本请选 qwen-mt-flash 或 qwen-mt-lite。"
                              : openaiModel.startsWith("qwen-mt-image")
                                ? "请在「截图翻译」中配置该图片模型。纯文本请选 qwen-mt-flash 或 qwen-mt-lite。"
                                : "Qwen-MT 通过 translation_options 设置语种，翻译时会忽略 System Prompt。"}
                          </p>
                        )}
                        <textarea
                          rows={2}
                          value={openaiProfile.systemPrompt}
                          onChange={(e) => editOpenaiProfile({ systemPrompt: e.target.value })}
                          className="w-full px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                          style={{
                            background: c.inputBg,
                            border: `1px solid ${c.border}`,
                            color: c.text,
                          }}
                        />
                      </div>
                    </fieldset>
                  </SectionCard>
                )}
              </>
            )}

            {tab === "general" && (
              <>
                <SectionCard title="启动与语种" c={c}>
                  <FlatRow
                    label="开机自启"
                    c={c}
                  >
                    <FlatSwitch
                      checked={autostart}
                      c={c}
                      onToggle={() => void handleToggleAutostart()}
                    />
                  </FlatRow>
                  <FlatRow
                    label="默认目标语种"
                    c={c}
                  >
                    <select
                      value={config.targetLang}
                      onChange={(e) =>
                        void patchAndSaveConfig({ targetLang: e.target.value })
                      }
                      className="w-44 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                      style={{
                        background: c.inputBg,
                        border: `1px solid ${c.border}`,
                        color: c.text,
                      }}
                    >
                      {Object.entries(LANG_LABELS).map(([code, name]) => (
                        <option key={code} value={code}>
                          {name} ({code})
                        </option>
                      ))}
                    </select>
                  </FlatRow>
                  <FlatRow
                    label="双向互译第二语种"
                    hint="通常为你的母语"
                    c={c}
                  >
                    <select
                      value={config.secondaryLang}
                      onChange={(e) =>
                        void patchAndSaveConfig({ secondaryLang: e.target.value })
                      }
                      className="w-44 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                      style={{
                        background: c.inputBg,
                        border: `1px solid ${c.border}`,
                        color: c.text,
                      }}
                    >
                      {Object.entries(LANG_LABELS).map(([code, name]) => (
                        <option key={code} value={code}>
                          {name} ({code})
                        </option>
                      ))}
                    </select>
                  </FlatRow>
                  <FlatRow
                    label="自动双向互译"
                    hint="输入已是目标语种时自动翻回第二语种"
                    last
                    c={c}
                  >
                    <FlatSwitch
                      checked={config.autoBidirectional}
                      c={c}
                      onToggle={() =>
                        void patchAndSaveConfig({
                          autoBidirectional: !config.autoBidirectional,
                        })
                      }
                    />
                  </FlatRow>
                </SectionCard>

                <SectionCard title="触发与字数限制" c={c}>
                  <FlatRow
                    label="回声模式"
                    hint="输入时自动翻译"
                    c={c}
                  >
                    <FlatSwitch
                      checked={config.echoMode}
                      c={c}
                      onToggle={() =>
                        void patchAndSaveConfig({ echoMode: !config.echoMode })
                      }
                    />
                  </FlatRow>
                  <FlatRow
                    label="翻译字数限制"
                    hint="预览最多 1000 字，全文替换最多 10000 字"
                    c={c}
                  >
                    <input
                      type="number"
                      min={50}
                      max={1000}
                      value={config.maxTextLen}
                      onChange={(e) => {
                        const val = Math.min(
                          1000,
                          Number(e.target.value) || 1000
                        );
                        updateConfigDraftAndAutoSave((prev) => ({
                          ...prev,
                          maxTextLen: val,
                        }));
                      }}
                      onBlur={() => void flushPendingConfigSave()}
                      className="w-44 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                      style={{
                        background: c.inputBg,
                        border: `1px solid ${c.border}`,
                        color: c.text,
                      }}
                    />
                  </FlatRow>
                  <FlatRow
                    label="自定义防抖延迟 (ms)"
                    hint="留空走默认（快译 300 / AI 420，拼音自动延长）"
                    last
                    c={c}
                  >
                    <input
                      type="number"
                      min={80}
                      max={2500}
                      value={config.debounceMsOverride ?? ""}
                      onChange={(e) => {
                        const val = e.target.value
                          ? Number(e.target.value)
                          : null;
                        updateConfigDraftAndAutoSave((prev) => ({
                          ...prev,
                          debounceMsOverride: val,
                        }));
                      }}
                      onBlur={() => void flushPendingConfigSave()}
                      placeholder="自动"
                      className="w-44 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                      style={{
                        background: c.inputBg,
                        border: `1px solid ${c.border}`,
                        color: c.text,
                      }}
                    />
                  </FlatRow>
                </SectionCard>

                <SectionCard title="全局快捷键" c={c}>
                  <FlatRow
                    label="翻译 / 替换快捷键"
                    hint="按一次翻译，再按一次替换"
                    c={c}
                  >
                    <ShortcutRecorder
                      value={config.acceptShortcut}
                      conflictValues={[
                        { label: "全局暂停 / 恢复", value: config.toggleShortcut },
                        { label: "截图翻译", value: config.screenshotShortcut },
                        ...(config.selectionTriggerMode === "shortcut"
                          ? [{ label: "划词翻译", value: config.selectionShortcut }]
                          : []),
                      ]}
                      c={c}
                      onCommit={async (nextValue) => {
                        await patchAndSaveConfig({
                          acceptShortcut: nextValue,
                        });
                      }}
                    />
                  </FlatRow>
                  <FlatRow
                    label="全局暂停 / 恢复"
                    c={c}
                  >
                    <ShortcutRecorder
                      value={config.toggleShortcut}
                      conflictValues={[
                        { label: "翻译 / 替换", value: config.acceptShortcut },
                        { label: "截图翻译", value: config.screenshotShortcut },
                        ...(config.selectionTriggerMode === "shortcut"
                          ? [{ label: "划词翻译", value: config.selectionShortcut }]
                          : []),
                      ]}
                      c={c}
                      onCommit={async (nextValue) => {
                        await patchAndSaveConfig({
                          toggleShortcut: nextValue,
                        });
                      }}
                    />
                  </FlatRow>
                  <FlatRow
                    label="划词翻译触发方式"
                    c={c}
                  >
                    <div
                      className="inline-flex rounded-md p-0.5 shrink-0"
                      style={{
                        background: c.subtleBg,
                        border: `1px solid ${c.border}`,
                      }}
                    >
                      {(
                        [
                          { id: "singleCtrl" as SelectionTriggerMode, label: "单按 Ctrl" },
                          { id: "doubleCtrl" as SelectionTriggerMode, label: "双击 Ctrl" },
                          {
                            id: "singleAlt" as SelectionTriggerMode,
                            label: isMac ? "单按 Option" : "单按 Alt",
                          },
                          ...(isMac ? [{ id: "singleCommand" as const, label: "单按 Command" }] : []),
                          { id: "shortcut" as SelectionTriggerMode, label: "组合键" },
                          { id: "off" as SelectionTriggerMode, label: "关闭" },
                        ] as const
                      ).map((opt) => {
                        const act = (config.selectionTriggerMode ?? "singleCtrl") === opt.id;
                        return (
                          <button
                            key={opt.id}
                            type="button"
                            aria-pressed={act}
                            onClick={() =>
                              void patchAndSaveConfig({
                                selectionTriggerMode: opt.id,
                              })
                            }
                            className="px-2 max-[800px]:px-1 py-1 rounded text-[11px] cursor-pointer transition-colors"
                            style={{
                              background: act ? c.activeNavBg : "transparent",
                              color: act ? c.activeNavText : c.muted,
                              fontWeight: act ? 500 : 400,
                            }}
                          >
                            {opt.label}
                          </button>
                        );
                      })}
                    </div>
                  </FlatRow>
                  {config.selectionTriggerMode === "shortcut" && (
                    <FlatRow
                      label="划词翻译快捷键"
                      c={c}
                    >
                      <ShortcutRecorder
                        value={config.selectionShortcut || "Alt+Q"}
                        conflictValues={[
                          { label: "翻译 / 替换", value: config.acceptShortcut },
                          { label: "全局暂停 / 恢复", value: config.toggleShortcut },
                          { label: "截图翻译", value: config.screenshotShortcut },
                        ]}
                        c={c}
                        onCommit={async (nextValue) => {
                          await patchAndSaveConfig({
                            selectionShortcut: nextValue,
                          });
                        }}
                      />
                    </FlatRow>
                  )}
                  <FlatRow
                    label="版本与更新"
                    last
                    c={c}
                  >
                    <div className="flex items-center gap-2">
                      <span
                        className="text-[11px] font-mono"
                        style={{ color: c.muted }}
                      >
                        v{appVersion}
                      </span>
                      {updateInfo?.hasUpdate && (
                        <span
                          className="text-[10.5px] px-1.5 py-0.5 rounded-full font-medium"
                          style={{
                            background: c.accentSoft,
                            color: c.btnBg,
                          }}
                        >
                          有新版本 v{updateInfo.latestVersion}
                        </span>
                      )}
                      <button
                        type="button"
                        onClick={() => void handleCheckForUpdates(true)}
                        className="px-2.5 py-1 rounded-md text-xs cursor-pointer transition-colors"
                        style={{
                          background: updateInfo?.hasUpdate ? c.btnBg : c.subtleBg,
                          border: `1px solid ${
                            updateInfo?.hasUpdate ? c.btnBg : c.border
                          }`,
                          color: updateInfo?.hasUpdate ? c.btnText : c.text,
                        }}
                      >
                        {checkingUpdate
                          ? "检查中…"
                          : updateInfo?.hasUpdate
                            ? "查看更新"
                            : "检查更新"}
                      </button>
                    </div>
                  </FlatRow>
                </SectionCard>

              </>
            )}

            {tab === "screenshot" && (
              <>
                <SectionCard title="快捷键与模式" c={c}>
                  {isMac && <ScreenRecordingPermission c={c} onError={showToast} />}
                  <FlatRow
                    label="截图快捷键"
                    hint="框选区域后松开鼠标，译图原位显示"
                    c={c}
                  >
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        onClick={() =>
                          void ipc
                            .startScreenshot()
                            .catch((error) => showToast(String(error)))
                        }
                        className="px-2 py-1.5 rounded-md text-xs cursor-pointer"
                        style={{
                          background: c.subtleBg,
                          border: `1px solid ${c.border}`,
                        }}
                      >
                        截图
                      </button>
                      <ShortcutRecorder
                        value={config.screenshotShortcut}
                        conflictValues={[
                          { label: "翻译 / 替换", value: config.acceptShortcut },
                          { label: "全局暂停 / 恢复", value: config.toggleShortcut },
                          ...(config.selectionTriggerMode === "shortcut"
                            ? [{ label: "划词翻译", value: config.selectionShortcut }]
                            : []),
                        ]}
                        c={c}
                        onCommit={async (nextValue) => {
                          await patchAndSaveConfig({ screenshotShortcut: nextValue });
                        }}
                      />
                    </div>
                  </FlatRow>

                  <div
                    className="py-3 space-y-2"
                  >
                    <div className="text-xs font-medium">截图翻译模式</div>
                    <div className="grid grid-cols-2 gap-2">
                      {(
                        [
                          {
                            id: "local" as ScreenshotTranslateMode,
                            title: "本地翻译",
                            desc: "在本机识别和排版，仅将识别出的文字发送给翻译引擎",
                          },
                          {
                            id: "cloud" as ScreenshotTranslateMode,
                            title: "云端图片翻译",
                            desc: "将框选区域上传至所选图片翻译服务，原位直接显示译图",
                          },
                        ] as const
                      ).map((opt) => {
                        const selected =
                          config.screenshotTranslate.mode === opt.id;
                        return (
                          <button
                            key={opt.id}
                            type="button"
                            aria-pressed={selected}
                            onClick={() =>
                              updateScreenshotTranslate(
                                (prev) => ({ ...prev, mode: opt.id }),
                                true
                              )
                            }
                            className="text-left p-2.5 rounded-[8px] cursor-pointer transition-colors space-y-1"
                            style={{
                              background: selected ? c.accentSoft : c.subtleBg,
                              border: `1px solid ${selected ? c.btnBg : c.border}`,
                            }}
                          >
                            <div className="flex items-center justify-between gap-2">
                              <span className="text-xs font-medium">
                                {opt.title}
                              </span>
                              <span
                                className="w-3 h-3 rounded-full border inline-flex items-center justify-center shrink-0"
                                style={{
                                  borderColor: selected ? c.btnBg : c.muted,
                                }}
                              >
                                {selected && (
                                  <span
                                    className="w-1.5 h-1.5 rounded-full"
                                    style={{ background: c.btnBg }}
                                  />
                                )}
                              </span>
                            </div>
                            <div
                              className="text-[11px] leading-snug"
                              style={{ color: c.muted }}
                            >
                              {opt.desc}
                            </div>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                </SectionCard>
                {config.screenshotTranslate.mode === "cloud" && (
                  <SectionCard title="云端服务" c={c}>
                    <FlatRow label="图片翻译服务商" c={c}>
                      <select
                        value={config.screenshotTranslate.provider}
                        onChange={(e) =>
                          updateScreenshotTranslate(
                            (prev) => ({
                              ...prev,
                              provider: e.target
                                .value as ImageTranslateProviderId,
                            }),
                            true
                          )
                        }
                        className="w-60 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                        style={{
                          background: c.inputBg,
                          border: `1px solid ${c.border}`,
                          color: c.text,
                        }}
                      >
                        <option value="bailian">阿里云百炼</option>
                        <option value="youdao">有道智云</option>
                      </select>
                    </FlatRow>
                    <FlatRow
                      label="截图翻译方向"
                      hint={
                        config.screenshotTranslate.targetLang !== "auto"
                          ? "已固定目标语种。选择「跟随当前互译」可自动判断方向。"
                          : config.autoBidirectional && config.targetLang !== config.secondaryLang
                            ? `${LANG_ZH_HINT[config.secondaryLang]}与${LANG_ZH_HINT[config.targetLang]}互译，其他语种译为${LANG_ZH_HINT[config.targetLang]}。`
                            : `当前统一译为${LANG_ZH_HINT[config.targetLang]}。启用「自动双向互译」并选择两个不同语种可自动判断方向。`
                      }
                      c={c}
                    >
                      <select
                        value={config.screenshotTranslate.targetLang}
                        onChange={(e) =>
                          updateScreenshotTranslate(
                            (prev) => ({
                              ...prev,
                              targetLang: e.target.value,
                            }),
                            true
                          )
                        }
                        className="w-60 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                        style={{
                          background: c.inputBg,
                          border: `1px solid ${c.border}`,
                          color: c.text,
                        }}
                      >
                        <option value="auto">跟随当前互译</option>
                        {Object.entries(LANG_LABELS).map(([code, name]) => (
                          <option key={code} value={code}>
                            固定译为 {name} ({code})
                          </option>
                        ))}
                      </select>
                    </FlatRow>
                    {config.screenshotTranslate.provider === "youdao" ? (
                      <>
                        <FlatRow label="翻译模型" c={c} hint="上下文增强版会结合相邻句子和段落翻译">
                          <select
                            value={config.screenshotTranslate.youdao.translateOption}
                            onChange={(e) => {
                              const translateOption = Number(e.target.value);
                              updateScreenshotTranslate((prev) => ({
                                ...prev, youdao: { translateOption },
                              }), true);
                            }}
                            className="w-60 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                            style={{ background: c.inputBg, border: `1px solid ${c.border}`, color: c.text }}
                          >
                            <option value={0}>NMT 标准版</option>
                            <option value={2}>Lite 轻量版</option>
                            <option value={4}>Lite 上下文增强版</option>
                            <option value={1}>Pro 基础版</option>
                            <option value={3}>Pro 上下文增强版</option>
                          </select>
                        </FlatRow>
                        <FlatSecretRow
                          label="应用 ID"
                          hint="请在有道智云控制台为应用绑定图片翻译服务"
                          hasSaved={secrets.hasYoudaoAppId}
                          value={youdaoIdInput}
                          placeholder="输入有道应用 ID（appKey）"
                          c={c}
                          onChange={(value) => { resetImageTest(); setYoudaoIdInput(value); }}
                          onCommit={() => void commitSecret("youdaoAppId", youdaoIdInput, setYoudaoIdInput)}
                          onDelete={() => void deleteImageSecret("youdaoAppId")}
                        />
                        <FlatSecretRow
                          label="应用密钥"
                          hasSaved={secrets.imageTranslateKeyProviders.includes("youdao")}
                          value={youdaoSecretInput}
                          placeholder="输入有道应用密钥（appSecret）"
                          c={c}
                          onChange={(value) => { resetImageTest(); setYoudaoSecretInput(value); }}
                          onCommit={() => void commitSecret(
                            { imageTranslateApiKey: "youdao" }, youdaoSecretInput, setYoudaoSecretInput
                          )}
                          onDelete={() => void deleteImageSecret({ imageTranslateApiKey: "youdao" })}
                        />
                      </>
                    ) : (
                      <>
                        <FlatRow
                          label="模型"
                          hint="默认 qwen-mt-image-2.0（支持自动识别源语种）"
                          c={c}
                        >
                          <input
                            type="text"
                            value={config.screenshotTranslate.bailian.model}
                            onChange={(e) => {
                              const model = e.target.value;
                              updateScreenshotTranslate((prev) => ({
                                ...prev,
                                bailian: { ...prev.bailian, model },
                              }));
                            }}
                            onBlur={() => void flushPendingConfigSave()}
                            placeholder="qwen-mt-image-2.0"
                            className="w-60 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                            style={{
                              background: c.inputBg,
                              border: `1px solid ${c.border}`,
                              color: c.text,
                            }}
                          />
                        </FlatRow>
                        <FlatRow
                          label="小字增强"
                          hint="在本机放大纯色背景上的小字，空间不足时只增强对比度"
                          c={c}
                        >
                          <FlatSwitch
                            checked={config.screenshotTranslate.bailian.enhanceSmallText}
                            c={c}
                            onToggle={() => updateScreenshotTranslate((prev) => ({
                              ...prev,
                              bailian: { ...prev.bailian, enhanceSmallText: !prev.bailian.enhanceSmallText },
                            }), true)}
                          />
                        </FlatRow>
                        <FlatRow label="服务地域" c={c}>
                          <select
                            value={config.screenshotTranslate.bailian.region}
                            onChange={(e) =>
                              updateScreenshotTranslate(
                                (prev) => ({
                                  ...prev,
                                  bailian: {
                                    ...prev.bailian,
                                    region: e.target.value,
                                  },
                                }),
                                true
                              )
                            }
                            className="w-60 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                            style={{
                              background: c.inputBg,
                              border: `1px solid ${c.border}`,
                              color: c.text,
                            }}
                          >
                            <option value="cn-beijing">华北2（北京）</option>
                            <option value="ap-southeast-1">新加坡</option>
                          </select>
                        </FlatRow>
                        <FlatRow
                          label="Workspace ID"
                          hint={workspaceDraft === null ? "可填 ID 或百炼官方 HTTPS 地址" : "未保存，支持 ID 或百炼官方 HTTPS 地址"}
                          c={c}
                        >
                          <input
                            type="text"
                            value={workspaceDraft ?? config.screenshotTranslate.bailian.workspaceId}
                            onChange={(e) => {
                              resetImageTest();
                              setWorkspaceDraft(e.target.value);
                            }}
                            onBlur={() => void saveWorkspace()}
                            onKeyDown={(e) => {
                              if (e.key === "Enter" && !e.nativeEvent.isComposing) e.currentTarget.blur();
                            }}
                            placeholder="可选，如 llm-xxxx"
                            className="w-60 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
                            style={{
                              background: c.inputBg,
                              border: `1px solid ${c.border}`,
                              color: c.text,
                            }}
                          />
                        </FlatRow>
                        <FlatSecretRow
                          label="API Key"
                          hint={
                            secrets.imageTranslateKeyProviders.includes("bailian")
                              ? "已独立配置，不影响文本翻译密钥"
                              : secrets.openaiKeyProfiles.includes("bailian")
                                ? "已自动复用「阿里云百炼」API Key，输入新值可单独配置"
                                : "待配置（也可在「翻译引擎 → 阿里云百炼」保存后自动复用）"
                          }
                          hasSaved={secrets.imageTranslateKeyProviders.includes(
                            "bailian"
                          )}
                          value={imageTranslateKeyInput}
                          placeholder="输入百炼图片翻译 API Key"
                          placeholderWhenUnsaved={
                            secrets.openaiKeyProfiles.includes("bailian")
                              ? "已复用百炼 Key（输入新值覆盖）"
                              : undefined
                          }
                          c={c}
                          onChange={(value) => { resetImageTest(); setImageTranslateKeyInput(value); }}
                          onCommit={() =>
                            void commitSecret(
                              { imageTranslateApiKey: "bailian" },
                              imageTranslateKeyInput,
                              setImageTranslateKeyInput
                            )
                          }
                          onDelete={() =>
                            void deleteImageSecret({
                              imageTranslateApiKey: "bailian",
                            })
                          }
                        />
                      </>
                    )}
                    <div className="py-3 space-y-2">
                      <div className="flex items-center justify-between gap-4">
                        <div
                          className="text-[11px] leading-relaxed"
                          style={{ color: c.muted }}
                        >
                          {config.screenshotTranslate.provider === "youdao"
                            ? "仅将选区直接发送至有道智云。中英互译每张 NMT 0.04 元、Lite 0.045 元、Pro 0.05 元。非中文语种之间互译首档每张 0.155 元。"
                            : "选区会上传至百炼临时存储，有效期 48 小时。北京地域 2.0 模型每张 0.004 元。"}
                          测试会发送 1 张合成小图，可能计费。
                        </div>
                        <button
                          type="button"
                          disabled={testingImageTranslate}
                          onClick={() => void handleTestImageTranslate()}
                          className="shrink-0 px-3 py-1.5 rounded-md text-xs cursor-pointer disabled:opacity-50"
                          style={{
                            background: c.subtleBg,
                            border: `1px solid ${c.border}`,
                            color: c.text,
                          }}
                        >
                          {testingImageTranslate ? "测试中…" : "测试翻译"}
                        </button>
                      </div>
                      {imageTranslateTestResult && (
                        <div
                          className="text-[11.5px] leading-snug break-words"
                          style={{
                            color: imageTranslateTestResult.ok
                              ? c.successText
                              : c.errorText,
                          }}
                        >
                          {imageTranslateTestResult.ok
                            ? `图片翻译测试成功 (${imageTranslateTestResult.latencyMs}ms) · ${imageTranslateTestResult.sampleOutput}`
                            : `测试失败：${imageTranslateTestResult.error}`}
                        </div>
                      )}
                    </div>
                  </SectionCard>
                )}
              </>
            )}

            {tab === "appearance" && (
              <>
                <SectionCard c={c}>
                  <div
                    className="py-2 grid grid-cols-2 gap-x-5 items-center"
                    style={{ borderBottom: `1px solid ${c.border}` }}
                  >
                    <div className="flex items-center justify-between gap-2 min-w-0">
                      <span
                        className="text-xs font-medium shrink-0"
                        title="独立于悬浮条配色（经典灰深色 / 清爽浅灰）"
                      >
                        设置窗口主题
                      </span>
                      <div
                        className="inline-flex rounded-md p-0.5 shrink-0"
                        style={{
                          background: c.subtleBg,
                          border: `1px solid ${c.border}`,
                        }}
                      >
                        {(
                          [
                            { id: "system" as GuiTheme, label: "跟随" },
                            { id: "dark" as GuiTheme, label: "深色" },
                            { id: "light" as GuiTheme, label: "浅色" },
                          ] as const
                        ).map((opt) => {
                          const act = guiThemeVal === opt.id;
                          return (
                            <button
                              key={opt.id}
                              type="button"
                              onClick={() =>
                                void patchAndSaveConfig({ guiTheme: opt.id })
                              }
                              className="px-2 py-0.5 rounded text-[11px] cursor-pointer transition-colors"
                              style={{
                                background: act ? c.activeNavBg : "transparent",
                                color: act ? c.activeNavText : c.muted,
                                fontWeight: act ? 500 : 400,
                              }}
                            >
                              {opt.label}
                            </button>
                          );
                        })}
                      </div>
                    </div>

                    <div className="flex items-center justify-between gap-2 min-w-0">
                      <span
                        className="text-xs font-medium shrink-0"
                        title="选择悬浮译文条使用的字体"
                      >
                        悬浮条字体
                      </span>
                      <select
                        value={fontFamilyVal}
                        onChange={(e) => {
                          const nextFont = e.target.value;
                          void ipc.updateOverlayLiveStyle({
                            fontFamily: nextFont,
                          });
                          void patchAndSaveConfig({
                            overlayFontFamily: nextFont,
                          });
                        }}
                        className="w-32 sm:w-36 px-2 py-1 rounded-md text-[11.5px] focus:outline-none"
                        style={{
                          background: c.inputBg,
                          border: `1px solid ${c.border}`,
                          color: c.text,
                        }}
                      >
                        {FONT_PRESETS.map((f) => (
                          <option key={f.id} value={f.id}>
                            {f.label}
                          </option>
                        ))}
                      </select>
                    </div>
                  </div>

                  <div
                    className="py-2 grid grid-cols-2 gap-x-5 items-center"
                    style={{ borderBottom: `1px solid ${c.border}` }}
                  >
                    <div className="flex items-center justify-between gap-2 min-w-0">
                      <span
                        className="text-xs font-medium shrink-0"
                        title="默认 85%，悬停自动清晰；临时遮挡时可直接拖拽悬浮条，下次显示自动复位"
                      >
                        不透明度
                      </span>
                      <div className="flex items-center gap-2 flex-1 max-w-[165px]">
                        <input
                          type="range"
                          min={25}
                          max={100}
                          value={opacityVal}
                          onChange={(e) => {
                            const nextVal = Number(e.target.value);
                            setConfig({
                              ...config,
                              overlayOpacity: nextVal,
                            });
                            void ipc.updateOverlayLiveStyle({
                              opacity: nextVal,
                            });
                          }}
                          onMouseUp={() =>
                            void patchAndSaveConfig({
                              overlayOpacity: opacityVal,
                            })
                          }
                          onKeyUp={() =>
                            void patchAndSaveConfig({
                              overlayOpacity: opacityVal,
                            })
                          }
                          className="flex-1 min-w-0 cursor-pointer"
                        />
                        <span
                          className="w-8 text-right font-mono text-[11px] shrink-0"
                          style={{ color: c.muted }}
                        >
                          {opacityVal}%
                        </span>
                      </div>
                    </div>

                    <div className="flex items-center justify-between gap-2 min-w-0">
                      <span
                        className="text-xs font-medium shrink-0"
                        title="调节悬浮译文大小（11px–20px，默认 13px）"
                      >
                        悬浮条字号
                      </span>
                      <div className="flex items-center gap-2 flex-1 max-w-[165px]">
                        <input
                          type="range"
                          min={11}
                          max={20}
                          value={fontSizeVal}
                          onChange={(e) => {
                            const nextSize = Number(e.target.value);
                            setConfig({
                              ...config,
                              overlayFontSize: nextSize,
                            });
                            void ipc.updateOverlayLiveStyle({
                              fontSize: nextSize,
                            });
                          }}
                          onMouseUp={() =>
                            void patchAndSaveConfig({
                              overlayFontSize: fontSizeVal,
                            })
                          }
                          onKeyUp={() =>
                            void patchAndSaveConfig({
                              overlayFontSize: fontSizeVal,
                            })
                          }
                          className="flex-1 min-w-0 cursor-pointer"
                        />
                        <span
                          className="w-8 text-right font-mono text-[11px] shrink-0"
                          style={{ color: c.muted }}
                        >
                          {fontSizeVal}px
                        </span>
                      </div>
                    </div>
                  </div>

                  <div className="py-2 flex items-center justify-between gap-2 min-w-0">
                    <span
                      className="text-xs font-medium shrink-0"
                      title="默认 4 行，超出后自动滚动展示末尾最新译文"
                    >
                      最多显示行数
                    </span>
                    <div
                      className="inline-flex rounded-md p-0.5 shrink-0"
                      style={{
                        background: c.subtleBg,
                        border: `1px solid ${c.border}`,
                      }}
                    >
                      {[1, 2, 3, 4, 5].map((n) => {
                        const act = maxLinesVal === n;
                        return (
                          <button
                            key={n}
                            type="button"
                            title={`最多显示 ${n} 行`}
                            onClick={() =>
                              void patchAndSaveConfig({ overlayMaxLines: n })
                            }
                            className="px-2 py-0.5 rounded text-[11px] cursor-pointer transition-colors"
                            style={{
                              background: act ? c.activeNavBg : "transparent",
                              color: act ? c.activeNavText : c.muted,
                              fontWeight: act ? 500 : 400,
                            }}
                          >
                            {n}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                </SectionCard>

                {/* Overlay Theme Selector Grid with Mini Real-Bar Previews */}
                <div>
                  <div className="mb-1.5 flex items-center justify-between">
                    <span className="text-xs font-medium">
                      悬浮条配色
                    </span>
                    <span className="text-[11px]" style={{ color: c.muted }}>
                      当前：{overlayTheme.name}
                    </span>
                  </div>
                  <div className="grid grid-cols-4 gap-1.5">
                    {THEME_LIST.map((item) => {
                      const selected = config.theme === item.id;
                      return (
                        <button
                          key={item.id}
                          type="button"
                          onClick={() =>
                            void patchAndSaveConfig({ theme: item.id as UiTheme })
                          }
                          className="text-left p-1.5 rounded-[9px] cursor-pointer transition-colors space-y-1"
                          style={{
                            background: selected ? c.accentSoft : c.cardBg,
                            border: `1.5px solid ${
                              selected ? c.btnBg : c.border
                            }`,
                          }}
                        >
                          <div
                            className="h-5 rounded-[5px] px-1.5 flex items-center justify-between text-[9.5px]"
                            style={{
                              background: item.overlay.shellBg,
                              color: item.overlay.textColor,
                              border: `1px solid ${item.overlay.shellBorder}`,
                            }}
                          >
                            <span className="truncate">
                              <span
                                className="mr-1 font-medium"
                                style={{ color: item.overlay.mutedColor }}
                              >
                                EN
                              </span>
                              Hello
                            </span>
                            <span
                              className="px-1 py-[1px] rounded text-[8.5px] leading-tight shrink-0"
                              style={{
                                background: item.overlay.btnBg,
                                color: item.overlay.btnText,
                              }}
                            >
                              用
                            </span>
                          </div>
                          <div className="flex items-center justify-between gap-1 px-0.5">
                            <span className="text-[11px] font-medium truncate">
                              {item.name}
                            </span>
                            <span
                              className="w-1.5 h-1.5 rounded-full shrink-0"
                              style={{ background: item.overlay.loadingAccent }}
                            />
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>

                {/* Interactive Preview Sandbox */}
                <div className="space-y-1.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-xs font-medium">悬浮条预览</span>
                    <div className="flex flex-wrap items-center gap-2">
                      <button
                        type="button"
                        onClick={() => {
                          setPreviewInput(
                            "这是第一句上下文说明，后面还有一段更长的跨平台技术实现细节和排期同步，用于测试悬浮条在内容过长时的多行换行与尾部优先显示效果。"
                          );
                          setPreviewApplied(false);
                        }}
                        className="px-2 py-0.5 rounded text-[11px] cursor-pointer"
                        style={{
                          background: c.subtleBg,
                          border: `1px solid ${c.border}`,
                          color: c.muted,
                        }}
                      >
                        填入长文本
                      </button>
                      <button
                        type="button"
                        onClick={() => setPreviewLoading((v) => !v)}
                        className="px-2 py-0.5 rounded text-[11px] cursor-pointer"
                        style={{
                          background: previewLoading
                            ? c.accentSoft
                            : c.subtleBg,
                          border: `1px solid ${
                            previewLoading ? c.btnBg : c.border
                          }`,
                          color: previewLoading ? c.text : c.muted,
                        }}
                      >
                        {previewLoading ? "Loading 动画中" : "模拟 Loading 态"}
                      </button>
                      <button
                        type="button"
                        onClick={() =>
                          setPreviewBoxWidth((w) =>
                            w === "wide" ? "narrow" : "wide"
                          )
                        }
                        className="px-2 py-0.5 rounded text-[11px] cursor-pointer"
                        style={{
                          background: c.subtleBg,
                          border: `1px solid ${c.border}`,
                          color: c.muted,
                        }}
                      >
                        {previewBoxWidth === "wide" ? "宽输入框" : "窄输入框"}
                      </button>
                      <div
                        className="inline-flex rounded p-0.5 text-[11px]"
                        style={{
                          background: c.subtleBg,
                          border: `1px solid ${c.border}`,
                        }}
                      >
                        <button
                          type="button"
                          onClick={() => setPreviewBackdrop("dark")}
                          className="px-2 py-0.5 rounded cursor-pointer"
                          style={{
                            background:
                              previewBackdrop === "dark"
                                ? c.activeNavBg
                                : "transparent",
                            color:
                              previewBackdrop === "dark"
                                ? c.activeNavText
                                : c.muted,
                          }}
                        >
                          深色
                        </button>
                        <button
                          type="button"
                          onClick={() => setPreviewBackdrop("light")}
                          className="px-2 py-0.5 rounded cursor-pointer"
                          style={{
                            background:
                              previewBackdrop === "light"
                                ? c.activeNavBg
                                : "transparent",
                            color:
                              previewBackdrop === "light"
                                ? c.activeNavText
                                : c.muted,
                          }}
                        >
                          浅色
                        </button>
                      </div>
                    </div>
                  </div>

                  <div
                    className="rounded-[10px] px-4 py-3 flex flex-col items-center justify-center space-y-2"
                    style={{
                      background:
                        previewBackdrop === "dark" ? "#1c1d20" : "#f1f2f4",
                      border: `1px solid ${c.border}`,
                    }}
                  >
                    <div
                      className="min-h-[34px] flex items-end transition-all duration-150"
                      style={{
                        width: "fit-content",
                        minWidth: "min(100%, 140px)",
                        maxWidth: `min(100%, ${previewInputWidth}px)`,
                      }}
                    >
                      {!previewApplied && previewInput.trim().length >= 2 ? (
                        <div
                          className={`relative flex-1 min-w-0 flex justify-between gap-1.5 pl-2 pr-1.5 overflow-hidden transition-opacity group hover:!opacity-100 ${
                            maxLinesVal > 1
                              ? "items-start py-1.5"
                              : "items-center py-1"
                          }`}
                          style={{
                            minHeight: `${Math.min(
                              overlayTheme.overlay.heightPx,
                              32
                            )}px`,
                            background: overlayTheme.overlay.shellBg,
                            border: `1px solid ${overlayTheme.overlay.shellBorder}`,
                            borderRadius: overlayTheme.overlay.radius,
                            boxShadow: overlayTheme.overlay.shellShadow,
                            backdropFilter: overlayTheme.overlay.backdropBlur
                              ? "blur(10px)"
                              : undefined,
                            opacity: opacityVal / 100,
                          }}
                        >
                          <div
                            className={`flex gap-1.5 min-w-0 flex-1 ${
                              maxLinesVal > 1 ? "items-start" : "items-center"
                            }`}
                          >
                            <span
                              className="relative inline-flex items-center text-[10px] font-medium shrink-0 opacity-70 leading-[19px]"
                              style={{
                                color: overlayTheme.overlay.mutedColor,
                              }}
                            >
                              <span>
                                {LANG_SHORT[config.targetLang] ??
                                  config.targetLang.toUpperCase()}
                              </span>
                              {previewLoading && (
                                <span
                                  className="absolute top-0.5 -right-1.5 w-[5px] h-[5px] rounded-full echotype-breathe-dot pointer-events-none"
                                  style={{
                                    background:
                                      overlayTheme.overlay.loadingAccent,
                                  }}
                                />
                              )}
                            </span>
                            <OverlayText
                              text={previewTranslated}
                              maxLines={maxLinesVal}
                              fontSize={fontSizeVal}
                              fontFamily={resolvedPreviewFont}
                              color={overlayTheme.overlay.textColor}
                              opacity={previewLoading ? 0.65 : 1}
                              canClick={true}
                              title="点击填入"
                              onClick={() => {
                                setPreviewInput(previewTranslated);
                                setPreviewApplied(true);
                              }}
                            />
                          </div>
                          <div className="flex items-center gap-0.5 shrink-0 opacity-60 group-hover:opacity-100 transition-opacity leading-[19px]">
                            <button
                              type="button"
                              onClick={() => {
                                setPreviewInput(previewTranslated);
                                setPreviewApplied(true);
                              }}
                              className="px-1.5 py-[1px] rounded text-[10px] leading-[16px] cursor-pointer"
                              style={{
                                background: overlayTheme.overlay.btnBg,
                                color: overlayTheme.overlay.btnText,
                              }}
                            >
                              使用
                            </button>
                            <button
                              type="button"
                              onClick={() => setPreviewApplied(true)}
                              className="w-4 h-4 inline-flex items-center justify-center rounded text-[11px] leading-none cursor-pointer"
                              style={{
                                color: overlayTheme.overlay.mutedColor,
                              }}
                            >
                              ×
                            </button>
                          </div>
                        </div>
                      ) : (
                        <span className="text-[11px] text-[#71717a]">
                          已替换或忽略，在下方输入框重新打字可再次预览
                        </span>
                      )}
                    </div>

                    <input
                      type="text"
                      value={previewInput}
                      onChange={(e) => {
                        setPreviewInput(e.target.value);
                        setPreviewApplied(false);
                      }}
                      placeholder="在此输入测试实时悬浮条…"
                      className="px-3 py-1.5 rounded-lg text-[12.5px] focus:outline-none transition-all duration-150"
                      style={{
                        width: `${previewInputWidth}px`,
                        maxWidth: "100%",
                        background:
                          previewBackdrop === "dark" ? "#26282e" : "#ffffff",
                        border: `1px solid ${
                          previewBackdrop === "dark" ? "#3b3e46" : "#d4d4d8"
                        }`,
                        color:
                          previewBackdrop === "dark" ? "#e6e8ec" : "#18181b",
                      }}
                    />
                  </div>
                </div>
              </>
            )}

            {tab === "privacy" && (
              <SectionCard c={c}>
                <FlatRow label="边写边译范围" c={c}>
                  <div
                    className="inline-flex rounded-md p-0.5"
                    style={{
                      background: c.subtleBg,
                      border: `1px solid ${c.border}`,
                    }}
                  >
                    <button
                      type="button"
                      onClick={() => {
                        if (config.scopeMode === "blacklist") return;
                        const prevParsed = parseProcessList(processListDraft);
                        void patchAndSaveConfig({
                          scopeMode: "blacklist",
                          whitelist: prevParsed,
                        });
                        setProcessListDraft(config.blacklist.join("\n"));
                      }}
                      className="px-2.5 py-1 rounded text-xs cursor-pointer"
                      style={{
                        background:
                          config.scopeMode === "blacklist"
                            ? c.activeNavBg
                            : "transparent",
                        color:
                          config.scopeMode === "blacklist"
                            ? c.activeNavText
                            : c.muted,
                      }}
                    >
                      黑名单模式
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        if (config.scopeMode === "whitelist") return;
                        const prevParsed = parseProcessList(processListDraft);
                        void patchAndSaveConfig({
                          scopeMode: "whitelist",
                          blacklist: prevParsed,
                        });
                        setProcessListDraft(config.whitelist.join("\n"));
                      }}
                      className="px-2.5 py-1 rounded text-xs cursor-pointer"
                      style={{
                        background:
                          config.scopeMode === "whitelist"
                            ? c.activeNavBg
                            : "transparent",
                        color:
                          config.scopeMode === "whitelist"
                            ? c.activeNavText
                            : c.muted,
                      }}
                    >
                      仅白名单
                    </button>
                  </div>
                </FlatRow>
                <div
                  className="py-3 space-y-2"
                  style={{ borderBottom: `1px solid ${c.border}` }}
                >
                  <div className="text-xs font-medium">
                    {isMac
                      ? `${config.scopeMode === "blacklist" ? "屏蔽" : "允许"}的 App Bundle ID（每行一个，如 com.google.Chrome）`
                      : config.scopeMode === "blacklist"
                        ? "屏蔽进程列表（每行一个，如 windowsterminal.exe）"
                        : "允许生效进程列表（每行一个，如 chrome.exe）"}
                  </div>
                  <textarea
                    rows={8}
                    value={processListDraft}
                    onChange={(e) => handleProcessListChange(e.target.value)}
                    onBlur={() => void commitProcessList(processListDraft)}
                    className="w-full px-3 py-2 rounded-md text-xs font-mono focus:outline-none"
                    style={{
                      background: c.inputBg,
                      border: `1px solid ${c.border}`,
                      color: c.text,
                    }}
                  />
                </div>
                <div className="py-3 text-[11px]" style={{ color: c.muted }}>
                  系统密码框自动硬件级静默 · 仅直连所选翻译服务 · {isMac ? "密钥存于本机私有文件" : "密钥存于系统凭据管理器"}
                </div>
              </SectionCard>
            )}
          </div>
        </OverlayScrollArea>

        {tab === "providers" && (
          <div
            className="shrink-0 px-6"
            style={{
              background: c.winBg,
              borderTop: `1px solid ${c.border}`,
            }}
          >
            <div className="max-w-2xl mx-auto">
              <TestRow
                testing={testingProvider === selectedProvider}
                applying={applyingProvider}
                isCurrentActive={selectedProvider === "openAiCompat"
                  ? openaiIsActive && !openaiHasEdits
                  : config.activeProvider === selectedProvider}
                applyLabel={selectedProvider === "openAiCompat" ? "保存并应用" : undefined}
                result={testResults[selectedProvider]}
                c={c}
                onTest={() => void handleTestConnection(selectedProvider)}
                onApply={() => void handleApplyProvider(selectedProvider)}
              />
            </div>
          </div>
        )}
      </main>

      {updateModalOpen && (
        <UpdateModal
          appVersion={appVersion}
          info={updateInfo}
          checking={checkingUpdate}
          error={updateError}
          downloading={downloadingUpdate}
          progress={downloadProgress}
          c={c}
          onClose={() => {
            if (!downloadingUpdate) setUpdateModalOpen(false);
          }}
          onRecheck={() => void handleCheckForUpdates(true)}
          onDownloadAndInstall={() => void handleStartUpdateDownload()}
          onOpenReleasePage={() =>
            void ipc.openReleasePage(updateInfo?.releaseUrl)
          }
        />
      )}
    </div>
  );
}

const MODIFIER_CODES = new Set([
  "ControlLeft",
  "ControlRight",
  "ShiftLeft",
  "ShiftRight",
  "AltLeft",
  "AltRight",
  "MetaLeft",
  "MetaRight",
  "OSLeft",
  "OSRight",
]);

const CODE_TO_HOTKEY_TOKEN: Record<string, string> = {
  Space: "Space",
  Enter: "Enter",
  Tab: "Tab",
  Backspace: "Backspace",
  Delete: "Delete",
  Insert: "Insert",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  Pause: "Pause",
  PrintScreen: "PrintScreen",
  ScrollLock: "ScrollLock",
  CapsLock: "CapsLock",
  NumLock: "NumLock",
  ArrowUp: "Up",
  ArrowDown: "Down",
  ArrowLeft: "Left",
  ArrowRight: "Right",
  Backquote: "`",
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Comma: ",",
  Period: ".",
  Slash: "/",
  NumpadAdd: "NumpadAdd",
  NumpadSubtract: "NumpadSubtract",
  NumpadMultiply: "NumpadMultiply",
  NumpadDivide: "NumpadDivide",
  NumpadDecimal: "NumpadDecimal",
  NumpadEnter: "NumpadEnter",
};

function mapKeyboardCodeToHotkeyToken(code: string, key: string): string | null {
  const letter = /^Key([A-Z])$/.exec(code);
  if (letter) return letter[1];
  const digit = /^Digit([0-9])$/.exec(code);
  if (digit) return digit[1];
  const fnKey = /^F([1-9]|1[0-9]|2[0-4])$/.exec(code);
  if (fnKey) return code;
  const numDigit = /^Numpad([0-9])$/.exec(code);
  if (numDigit) return code;
  if (CODE_TO_HOTKEY_TOKEN[code]) return CODE_TO_HOTKEY_TOKEN[code];
  if (code === "Unidentified" && /^[a-z0-9]$/i.test(key)) {
    return key.toUpperCase();
  }
  return null;
}

function normalizeHotkeyForCompare(raw: string): string {
  const parts = raw
    .split("+")
    .map((p) => p.trim().toLowerCase())
    .filter(Boolean);
  if (parts.length === 0) return "";
  const mods: string[] = [];
  let main = "";
  for (const p of parts) {
    if (p === "ctrl" || p === "control") mods.push("ctrl");
    else if (p === "alt" || p === "option") mods.push("alt");
    else if (p === "shift") mods.push("shift");
    else if (p === "super" || p === "command" || p === "cmd" || p === "win")
      mods.push("super");
    else main = p;
  }
  mods.sort();
  return [...mods, main].join("+");
}

function ShortcutRecorder({
  value,
  conflictValues,
  c,
  onCommit,
}: {
  value: string;
  conflictValues: { label: string; value: string }[];
  c: GuiPalette;
  onCommit: (nextValue: string) => Promise<void> | void;
}) {
  const [recording, setRecording] = useState(false);
  const [liveMods, setLiveMods] = useState<string[]>([]);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const boxRef = useRef<HTMLDivElement>(null);
  const recordingRef = useRef(false);

  useEffect(() => {
    return () => {
      if (recordingRef.current) {
        recordingRef.current = false;
        void ipc.setShortcutsPaused(false);
      }
    };
  }, []);

  function startRecording() {
    if (recordingRef.current) {
      boxRef.current?.focus();
      return;
    }
    recordingRef.current = true;
    setRecording(true);
    setLiveMods([]);
    setErrorMsg(null);
    void ipc.setShortcutsPaused(true);
    boxRef.current?.focus();
  }

  function stopRecording(clearError = true) {
    const wasRecording = recordingRef.current;
    recordingRef.current = false;
    setRecording(false);
    setLiveMods([]);
    if (clearError) setErrorMsg(null);
    if (wasRecording) {
      void ipc.setShortcutsPaused(false);
    }
  }

  function handleKeyDown(e: React.KeyboardEvent<HTMLDivElement>) {
    if (!recording) {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        startRecording();
      }
      return;
    }

    e.preventDefault();
    e.stopPropagation();

    const mods: string[] = [];
    if (e.ctrlKey) mods.push("Ctrl");
    if (e.altKey) mods.push("Alt");
    if (e.shiftKey) mods.push("Shift");
    if (e.metaKey) mods.push("Super");

    if (MODIFIER_CODES.has(e.code)) {
      setLiveMods(mods);
      setErrorMsg(null);
      return;
    }

    if (e.code === "Escape" && mods.length === 0) {
      stopRecording(true);
      boxRef.current?.blur();
      return;
    }

    if (mods.length === 0) {
      setLiveMods([]);
      setErrorMsg("必须使用组合快捷键（需包含 Ctrl / Alt / Shift / Win）");
      return;
    }

    const mainToken = mapKeyboardCodeToHotkeyToken(e.code, e.key);
    if (!mainToken) {
      setErrorMsg("暂不支持该按键，请尝试字母、数字、方向键或功能键");
      return;
    }

    const combo = [...mods, mainToken].join("+");
    const normCombo = normalizeHotkeyForCompare(combo);
    const conflict = conflictValues.find(
      (item) => normalizeHotkeyForCompare(item.value) === normCombo
    );
    if (conflict) {
      setLiveMods([]);
      setErrorMsg(`与「${conflict.label}」冲突，请改用其他组合键`);
      return;
    }

    stopRecording(true);
    boxRef.current?.blur();
    if (normalizeHotkeyForCompare(combo) !== normalizeHotkeyForCompare(value)) {
      void onCommit(combo);
    }
  }

  function handleKeyUp(e: React.KeyboardEvent<HTMLDivElement>) {
    if (!recording) return;
    e.preventDefault();
    e.stopPropagation();
    const mods: string[] = [];
    if (e.ctrlKey) mods.push("Ctrl");
    if (e.altKey) mods.push("Alt");
    if (e.shiftKey) mods.push("Shift");
    if (e.metaKey) mods.push("Super");
    setLiveMods(mods);
  }

  const tokens = value
    .split("+")
    .map((t) => t.trim())
    .filter(Boolean);

  return (
    <div className="flex flex-col items-end gap-1">
      <div
        ref={boxRef}
        role="button"
        tabIndex={0}
        onClick={startRecording}
        onKeyDown={handleKeyDown}
        onKeyUp={handleKeyUp}
        onBlur={() => stopRecording(true)}
        className="w-56 min-h-[32px] px-2.5 py-1 rounded-[7px] flex items-center justify-between gap-2 cursor-pointer focus:outline-none transition-colors"
        style={{
          background: recording ? c.accentSoft : c.inputBg,
          border: `1px ${recording ? "dashed" : "solid"} ${
            errorMsg ? c.errorText : recording ? c.btnBg : c.border
          }`,
          color: c.text,
        }}
        title={
          recording
            ? "请按下修饰键 + 主键，Esc 取消"
            : "点击后键入组合快捷键（不能为单键）"
        }
      >
        {recording ? (
          <>
            <div className="flex items-center gap-1 min-w-0 truncate">
              {liveMods.length > 0 ? (
                <>
                  {liveMods.map((mod) => (
                    <kbd
                      key={mod}
                      className="px-1.5 py-0.5 rounded text-[10.5px] font-mono leading-none"
                      style={{
                        background: c.winBg,
                        border: `1px solid ${c.border}`,
                        color: c.text,
                      }}
                    >
                      {shortcutLabel(mod)}
                    </kbd>
                  ))}
                  <span className="text-[11px]" style={{ color: c.muted }}>
                    + 按键…
                  </span>
                </>
              ) : (
                <span className="text-[11px] font-medium" style={{ color: c.btnBg }}>
                  请键入组合快捷键…
                </span>
              )}
            </div>
            <span
              className="text-[10px] shrink-0"
              style={{ color: c.muted }}
            >
              Esc 取消
            </span>
          </>
        ) : (
          <>
            <div className="flex items-center gap-1 min-w-0 flex-wrap">
              {tokens.length > 0 ? (
                tokens.map((tok, idx) => (
                  <span key={`${tok}-${idx}`} className="inline-flex items-center gap-1">
                    {idx > 0 && (
                      <span className="text-[10px]" style={{ color: c.muted }}>
                        +
                      </span>
                    )}
                    <kbd
                      className="px-1.5 py-0.5 rounded text-[11px] font-mono leading-none"
                      style={{
                        background: c.subtleBg,
                        border: `1px solid ${c.border}`,
                        color: c.text,
                      }}
                    >
                      {shortcutLabel(tok)}
                    </kbd>
                  </span>
                ))
              ) : (
                <span className="text-[11px]" style={{ color: c.muted }}>
                  未设置
                </span>
              )}
            </div>
            <span className="text-[10px] shrink-0" style={{ color: c.muted }}>
              点击录制
            </span>
          </>
        )}
      </div>
      {errorMsg && (
        <div className="text-[10.5px]" style={{ color: c.errorText }}>
          {errorMsg}
        </div>
      )}
    </div>
  );
}

function isRecommendedModel(model: string): boolean {
  const lower = model.trim().toLowerCase();
  return (
    lower.startsWith("qwen-mt") &&
    lower !== "qwen-mt-uni" &&
    !lower.startsWith("qwen-mt-image")
  );
}

function filterAndRankModels(
  models: string[],
  query: string,
  filtering: boolean
): string[] {
  const q = query.trim().toLowerCase();
  if (!filtering || !q) {
    const rec: string[] = [];
    const rest: string[] = [];
    for (const model of models) {
      if (isRecommendedModel(model)) rec.push(model);
      else rest.push(model);
    }
    return [...rec, ...rest];
  }
  const tokens = q.split(/\s+/).filter(Boolean);
  const scored: { model: string; rank: number; rec: number }[] = [];

  for (const model of models) {
    const lower = model.toLowerCase();
    if (!tokens.every((t) => lower.includes(t))) continue;
    let rank = 3;
    if (lower === q) rank = 0;
    else if (lower.startsWith(q)) rank = 1;
    else if (lower.includes(q)) rank = 2;
    scored.push({ model, rank, rec: isRecommendedModel(model) ? 1 : 0 });
  }

  scored.sort(
    (a, b) => a.rank - b.rank || b.rec - a.rec || a.model.length - b.model.length
  );
  return scored.map((item) => item.model);
}

function ModelCombobox({
  value,
  models,
  open,
  filtering,
  fetching,
  c,
  onOpenChange,
  onChange,
  onSelect,
  onFetch,
}: {
  value: string;
  models: string[];
  open: boolean;
  filtering: boolean;
  fetching: boolean;
  c: GuiPalette;
  onOpenChange: (open: boolean) => void;
  onChange: (value: string) => void;
  onSelect: (value: string) => void;
  onFetch: () => void;
}) {
  const wrapRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const [activeIdx, setActiveIdx] = useState(0);

  const visibleModels = filterAndRankModels(models, value, filtering);

  useEffect(() => {
    if (!open) return;
    const onMouseDown = (ev: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(ev.target as Node)) {
        onOpenChange(false);
      }
    };
    document.addEventListener("mousedown", onMouseDown);
    return () => document.removeEventListener("mousedown", onMouseDown);
  }, [open, onOpenChange]);

  useEffect(() => {
    setActiveIdx(0);
  }, [value, filtering, models]);

  useEffect(() => {
    if (!open || !listRef.current) return;
    const el = listRef.current.children[activeIdx] as HTMLElement | undefined;
    el?.scrollIntoView({ block: "nearest" });
  }, [activeIdx, open]);

  function handleKeyDown(e: React.KeyboardEvent<HTMLInputElement>) {
    if (e.key === "ArrowDown") {
      if (models.length === 0) return;
      e.preventDefault();
      if (!open) {
        onOpenChange(true);
        setActiveIdx(0);
      } else if (visibleModels.length > 0) {
        setActiveIdx((prev) => (prev + 1) % visibleModels.length);
      }
    } else if (e.key === "ArrowUp") {
      if (!open || visibleModels.length === 0) return;
      e.preventDefault();
      setActiveIdx(
        (prev) => (prev - 1 + visibleModels.length) % visibleModels.length
      );
    } else if (e.key === "Enter" && open && visibleModels.length > 0) {
      e.preventDefault();
      const chosen = visibleModels[activeIdx] ?? visibleModels[0];
      if (chosen) onSelect(chosen);
    } else if (e.key === "Escape" && open) {
      e.preventDefault();
      onOpenChange(false);
    }
  }

  return (
    <div className="flex items-center gap-1.5">
      <div ref={wrapRef} className="relative w-60">
        <input
          type="text"
          value={value}
          onFocus={() => {
            if (models.length > 0) {
              onOpenChange(true);
            }
          }}
          onChange={(e) => onChange(e.target.value)}
          onKeyDown={handleKeyDown}
          placeholder="例如 gpt-4o-mini"
          className="w-full px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
          style={{
            paddingRight: models.length > 0 ? "26px" : "10px",
            background: c.inputBg,
            border: `1px solid ${open ? c.btnBg : c.border}`,
            color: c.text,
          }}
        />
        {models.length > 0 && (
          <button
            type="button"
            tabIndex={-1}
            onMouseDown={(e) => {
              e.preventDefault();
              onOpenChange(!open);
            }}
            aria-label="展开模型列表"
            className="absolute right-1 top-1/2 -translate-y-1/2 w-5 h-5 rounded flex items-center justify-center text-[10px] cursor-pointer"
            style={{ color: c.muted }}
          >
            {open ? "▴" : "▾"}
          </button>
        )}

        {open && models.length > 0 && (
          <div
            className="absolute right-0 top-full mt-1 z-50 min-w-full w-[280px] rounded-[9px] overflow-hidden"
            style={{
              background: c.winBg,
              border: `1px solid ${c.border}`,
              boxShadow:
                "0 12px 32px rgba(0, 0, 0, 0.36), 0 2px 6px rgba(0, 0, 0, 0.18)",
            }}
          >
            <div
              ref={listRef}
              className="max-h-52 overflow-y-auto p-1 space-y-0.5"
            >
              {visibleModels.length > 0 ? (
                visibleModels.map((model, idx) => {
                  const selected = model === value;
                  const highlighted = idx === activeIdx;
                  const recommended = isRecommendedModel(model);
                  return (
                    <button
                      key={model}
                      type="button"
                      onMouseDown={(e) => {
                        e.preventDefault();
                        onSelect(model);
                      }}
                      onMouseEnter={() => setActiveIdx(idx)}
                      className="w-full px-2 py-1.5 rounded-[6px] flex items-center justify-between gap-2 text-left text-[11.5px] font-mono cursor-pointer transition-colors"
                      style={{
                        background: highlighted
                          ? c.accentSoft
                          : selected
                            ? c.subtleBg
                            : "transparent",
                        color: c.text,
                      }}
                    >
                      <span className="truncate">{model}</span>
                      <span className="inline-flex items-center gap-1.5 shrink-0">
                        {recommended && (
                          <span
                            className="px-1.5 py-0.2 rounded text-[10px] font-sans font-medium leading-tight"
                            style={{
                              background: c.greenSoft,
                              color: c.successText,
                            }}
                          >
                            推荐
                          </span>
                        )}
                        {selected && (
                          <span
                            className="text-[11px]"
                            style={{ color: c.btnBg }}
                          >
                            ✓
                          </span>
                        )}
                      </span>
                    </button>
                  );
                })
              ) : (
                <div
                  className="px-2.5 py-3 text-[11px] text-center"
                  style={{ color: c.muted }}
                >
                  无匹配模型，将直接使用当前输入值
                </div>
              )}
            </div>
            <div
              className="px-2.5 py-1 text-[10px] flex items-center justify-between"
              style={{
                borderTop: `1px solid ${c.border}`,
                background: c.subtleBg,
                color: c.muted,
              }}
            >
              <span>
                匹配 {visibleModels.length} / {models.length} 个模型
              </span>
              <span>↑↓ 选择 · Enter 确认</span>
            </div>
          </div>
        )}
      </div>

      <button
        type="button"
        disabled={fetching}
        onClick={onFetch}
        className="px-2.5 py-1.5 rounded-md text-xs cursor-pointer shrink-0 disabled:opacity-50"
        style={{
          background: c.subtleBg,
          border: `1px solid ${c.border}`,
          color: c.text,
        }}
        title="从当前 Base URL 的 /models 接口获取可用模型列表"
      >
        {fetching ? "获取中…" : "获取列表"}
      </button>
    </div>
  );
}

function SectionCard({
  title,
  c,
  children,
}: {
  title?: string;
  c: GuiPalette;
  children: React.ReactNode;
}) {
  return (
    <div className="space-y-1.5">
      {title && (
        <div
          className="text-[11px] font-semibold px-1"
          style={{ color: c.muted }}
        >
          {title}
        </div>
      )}
      <div
        className="rounded-[10px] px-4"
        style={{ background: c.cardBg, border: `1px solid ${c.border}` }}
      >
        {children}
      </div>
    </div>
  );
}

function ScreenRecordingPermission({ c, onError }: { c: GuiPalette; onError: (message: string) => void }) {
  const [granted, setGranted] = useState<boolean | "error" | null>(null);

  useEffect(() => {
    const refresh = () => {
      void ipc.screenCapturePermission().then(setGranted).catch(() => setGranted("error"));
    };
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, []);

  return (
    <FlatRow
      label="屏幕录制权限"
      hint={granted === false ? "用于读取并翻译你框选的区域。" : undefined}
      c={c}
    >
      {granted === null ? (
        <span className="text-xs shrink-0" style={{ color: c.muted }}>正在检查…</span>
      ) : granted === true ? (
        <span className="text-xs shrink-0" style={{ color: c.successText }}>已授权</span>
      ) : (
        <button
          type="button"
          className="shrink-0 px-2.5 py-1.5 rounded-md text-xs cursor-pointer"
          style={{ background: c.btnBg, color: c.btnText }}
          onClick={() => void ipc.screenCapturePermission(granted === false).then(setGranted).catch((err) => onError(String(err)))}
        >
          {granted === "error" ? "重新检查" : "前往授权"}
        </button>
      )}
    </FlatRow>
  );
}

function FlatRow({
  label,
  hint,
  last,
  c,
  children,
}: {
  label: string;
  hint?: string;
  last?: boolean;
  c: GuiPalette;
  children: React.ReactNode;
}) {
  return (
    <div
      className="py-3 flex items-center justify-between gap-4"
      style={{ borderBottom: last ? undefined : `1px solid ${c.border}` }}
    >
      <div>
        <div className="text-xs font-medium">{label}</div>
        {hint && (
          <div className="text-[11px]" style={{ color: c.muted }}>
            {hint}
          </div>
        )}
      </div>
      {children}
    </div>
  );
}

function FlatSecretRow({
  label,
  hint,
  hasSaved,
  value,
  placeholder,
  placeholderWhenUnsaved,
  c,
  onChange,
  onCommit,
  onDelete,
}: {
  label: string;
  hint?: string;
  hasSaved: boolean;
  value: string;
  placeholder: string;
  placeholderWhenUnsaved?: string;
  c: GuiPalette;
  onChange: (val: string) => void;
  onCommit?: () => void;
  onDelete: () => void;
}) {
  return (
    <div
      className="py-3 flex items-center justify-between gap-4"
      style={{ borderBottom: `1px solid ${c.border}` }}
    >
      <div>
        <div className="flex items-center gap-2">
          <span className="text-xs font-medium">{label}</span>
          {hasSaved && (
            <span className="text-[11px]" style={{ color: c.successText }}>
              已保存
            </span>
          )}
        </div>
        {hint && (
          <div className="text-[11px]" style={{ color: c.muted }}>
            {hint}
          </div>
        )}
      </div>
      <div className="flex items-center gap-1.5">
        <input
          type="password"
          value={value}
          onChange={(e) => onChange(e.target.value)}
          onBlur={onCommit}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.currentTarget.blur();
            }
          }}
          placeholder={
            hasSaved
              ? "已配置（输入新值覆盖）"
              : placeholderWhenUnsaved ?? placeholder
          }
          className="w-60 px-2.5 py-1.5 rounded-md text-xs focus:outline-none"
          style={{
            background: c.inputBg,
            border: `1px solid ${c.border}`,
            color: c.text,
          }}
        />
        {hasSaved && (
          <button
            type="button"
            onClick={onDelete}
            className="px-2 py-1.5 rounded-md text-xs cursor-pointer"
            style={{
              background: c.subtleBg,
              border: `1px solid ${c.border}`,
              color: c.muted,
            }}
            title="清除密钥"
          >
            清除
          </button>
        )}
      </div>
    </div>
  );
}

function FlatSwitch({
  checked,
  c,
  onToggle,
}: {
  checked: boolean;
  c: GuiPalette;
  onToggle: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onToggle}
      aria-pressed={checked}
      className="relative inline-flex items-center w-8 h-[18px] rounded-full transition-colors cursor-pointer shrink-0"
      style={{ background: checked ? c.switchOn : c.switchOff }}
    >
      <span
        className="w-3.5 h-3.5 rounded-full transition-transform"
        style={{
          background: c.switchDot,
          transform: checked ? "translateX(15px)" : "translateX(2px)",
        }}
      />
    </button>
  );
}

function OverlayScrollArea({
  resetKey,
  isDark,
  contentClassName,
  children,
}: {
  resetKey: string;
  isDark: boolean;
  contentClassName?: string;
  children: React.ReactNode;
}) {
  const viewportRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const hideTimerRef = useRef<number | null>(null);
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const [scrolling, setScrolling] = useState(false);
  const [hovered, setHovered] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [metrics, setMetrics] = useState({
    canScroll: false,
    thumbHeight: 0,
    thumbTop: 0,
  });

  const recomputeMetrics = useCallback(() => {
    const vp = viewportRef.current;
    if (!vp) return;
    const { scrollHeight, clientHeight, scrollTop } = vp;
    const canScroll = scrollHeight > clientHeight + 1;
    if (!canScroll) {
      setMetrics({ canScroll: false, thumbHeight: 0, thumbTop: 0 });
      return;
    }
    const trackHeight = Math.max(0, clientHeight - 8);
    const thumbHeight = Math.min(
      trackHeight,
      Math.max(28, (clientHeight / scrollHeight) * trackHeight)
    );
    const maxScrollTop = Math.max(1, scrollHeight - clientHeight);
    const maxThumbTop = Math.max(0, trackHeight - thumbHeight);
    const ratio = Math.min(1, Math.max(0, scrollTop / maxScrollTop));
    setMetrics({
      canScroll: true,
      thumbHeight,
      thumbTop: ratio * maxThumbTop,
    });
  }, []);

  useEffect(() => {
    const vp = viewportRef.current;
    const content = contentRef.current;
    recomputeMetrics();
    const ro = new ResizeObserver(() => recomputeMetrics());
    if (vp) ro.observe(vp);
    if (content) ro.observe(content);
    const onResize = () => recomputeMetrics();
    window.addEventListener("resize", onResize);
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", onResize);
    };
  }, [recomputeMetrics]);

  useEffect(() => {
    const vp = viewportRef.current;
    if (vp) vp.scrollTop = 0;
    if (hideTimerRef.current !== null) {
      window.clearTimeout(hideTimerRef.current);
      hideTimerRef.current = null;
    }
    setScrolling(false);
    const rafId = window.requestAnimationFrame(() => recomputeMetrics());
    return () => window.cancelAnimationFrame(rafId);
  }, [resetKey, recomputeMetrics]);

  useEffect(() => {
    return () => {
      if (hideTimerRef.current !== null) {
        window.clearTimeout(hideTimerRef.current);
      }
      dragCleanupRef.current?.();
    };
  }, []);

  function handleScroll() {
    recomputeMetrics();
    setScrolling(true);
    if (hideTimerRef.current !== null) {
      window.clearTimeout(hideTimerRef.current);
    }
    hideTimerRef.current = window.setTimeout(() => {
      hideTimerRef.current = null;
      setScrolling(false);
    }, 850);
  }

  function handleThumbPointerDown(e: React.PointerEvent<HTMLDivElement>) {
    e.preventDefault();
    e.stopPropagation();
    const vp = viewportRef.current;
    if (!vp) return;
    dragCleanupRef.current?.();

    const startY = e.clientY;
    const startScrollTop = vp.scrollTop;
    setDragging(true);

    const onMove = (ev: PointerEvent) => {
      const currentVp = viewportRef.current;
      if (!currentVp) return;
      const { scrollHeight, clientHeight } = currentVp;
      const trackHeight = Math.max(1, clientHeight - 8);
      const thumbHeight = Math.min(
        trackHeight,
        Math.max(28, (clientHeight / Math.max(1, scrollHeight)) * trackHeight)
      );
      const maxThumbTop = Math.max(1, trackHeight - thumbHeight);
      const maxScrollTop = Math.max(0, scrollHeight - clientHeight);
      const deltaY = ev.clientY - startY;
      currentVp.scrollTop = Math.min(
        maxScrollTop,
        Math.max(0, startScrollTop + (deltaY / maxThumbTop) * maxScrollTop)
      );
    };

    const onUp = () => {
      setDragging(false);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
      dragCleanupRef.current = null;
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
    dragCleanupRef.current = onUp;
  }

  const visible = metrics.canScroll && (scrolling || hovered || dragging);
  const thumbColor = isDark
    ? dragging || hovered
      ? "rgba(255, 255, 255, 0.45)"
      : "rgba(255, 255, 255, 0.28)"
    : dragging || hovered
      ? "rgba(15, 23, 42, 0.42)"
      : "rgba(15, 23, 42, 0.24)";

  return (
    <div className="relative flex-1 min-h-0 flex flex-col overflow-hidden">
      <div
        ref={viewportRef}
        onScroll={handleScroll}
        className={`flex-1 min-h-0 overflow-y-auto no-scrollbar ${
          contentClassName ?? ""
        }`}
      >
        <div ref={contentRef}>{children}</div>
      </div>
      {metrics.canScroll && (
        <div
          onMouseEnter={() => setHovered(true)}
          onMouseLeave={() => setHovered(false)}
          onPointerDown={handleThumbPointerDown}
          className={`absolute right-1 z-20 w-[5px] rounded-full transition-opacity duration-200 ${
            visible
              ? "opacity-100 pointer-events-auto cursor-default"
              : "opacity-0 pointer-events-none"
          }`}
          style={{
            top: `${4 + metrics.thumbTop}px`,
            height: `${metrics.thumbHeight}px`,
            background: thumbColor,
          }}
        />
      )}
    </div>
  );
}

function formatBytesMb(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function UpdateModal({
  appVersion,
  info,
  checking,
  error,
  downloading,
  progress,
  c,
  onClose,
  onRecheck,
  onDownloadAndInstall,
  onOpenReleasePage,
}: {
  appVersion: string;
  info: UpdateInfo | null;
  checking: boolean;
  error: string | null;
  downloading: boolean;
  progress: UpdateProgressEvent | null;
  c: GuiPalette;
  onClose: () => void;
  onRecheck: () => void;
  onDownloadAndInstall: () => void;
  onOpenReleasePage: () => void;
}) {
  const canInstallDirectly = Boolean(
    info?.hasUpdate && info?.downloadUrl && info?.assetName
  );
  const pct = progress?.percent ?? null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ background: "rgba(0, 0, 0, 0.45)" }}
      onClick={onClose}
    >
      <div
        className="w-full max-w-[440px] rounded-[12px] p-4 space-y-3 select-text"
        style={{
          background: c.winBg,
          border: `1px solid ${c.border}`,
          boxShadow: "0 18px 44px rgba(0, 0, 0, 0.42)",
          color: c.text,
        }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between gap-3">
          <div>
            <div className="text-[14px] font-semibold">检查版本更新</div>
            <div className="text-[11px]" style={{ color: c.muted }}>
              当前版本：v{info?.currentVersion ?? appVersion}
            </div>
          </div>
          {!downloading && (
            <button
              type="button"
              onClick={onClose}
              aria-label="关闭更新弹窗"
              className="w-6 h-6 rounded-md inline-flex items-center justify-center text-sm cursor-pointer"
              style={{
                background: c.subtleBg,
                border: `1px solid ${c.border}`,
                color: c.muted,
              }}
            >
              ×
            </button>
          )}
        </div>

        {checking ? (
          <div
            className="rounded-[9px] p-4 flex items-center justify-center gap-2 text-xs"
            style={{
              background: c.cardBg,
              border: `1px solid ${c.border}`,
              color: c.muted,
            }}
          >
            <span
              className="w-2 h-2 rounded-full echotype-breathe-dot"
              style={{ background: c.btnBg }}
            />
            <span>正在从 GitHub Releases 检查最新版本…</span>
          </div>
        ) : error ? (
          <div
            className="rounded-[9px] p-3 text-xs space-y-1.5"
            style={{
              background: c.cardBg,
              border: `1px solid ${c.border}`,
            }}
          >
            <div className="font-medium" style={{ color: c.errorText }}>
              无法完成检查或下载
            </div>
            <div
              className="text-[11.5px] leading-relaxed break-words"
              style={{ color: c.muted }}
            >
              {error}
            </div>
          </div>
        ) : info?.hasUpdate ? (
          <div
            className="rounded-[9px] p-3 space-y-2"
            style={{
              background: c.cardBg,
              border: `1px solid ${c.border}`,
            }}
          >
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <span
                  className="px-2 py-0.5 rounded-full text-[11px] font-semibold font-mono"
                  style={{ background: c.accentSoft, color: c.btnBg }}
                >
                  v{info.latestVersion}
                </span>
                <span className="text-xs font-medium">发现新版本</span>
              </div>
              {info.assetSize != null && (
                <span className="text-[11px]" style={{ color: c.muted }}>
                  {formatBytesMb(info.assetSize)}
                </span>
              )}
            </div>
            {info.releaseNotes && (
              <div
                className="max-h-40 overflow-y-auto rounded-[7px] px-2.5 py-2 text-[11.5px] leading-relaxed whitespace-pre-wrap"
                style={{
                  background: c.subtleBg,
                  border: `1px solid ${c.border}`,
                  color: c.text,
                }}
              >
                {info.releaseNotes}
              </div>
            )}
            {!canInstallDirectly && (
              <div className="text-[11px]" style={{ color: c.muted }}>
                当前 Release 暂未附上适用于这台电脑的安装包，请前往 GitHub 页面查看。
              </div>
            )}
          </div>
        ) : info ? (
          <div
            className="rounded-[9px] p-3.5 text-xs space-y-1"
            style={{
              background: c.cardBg,
              border: `1px solid ${c.border}`,
            }}
          >
            <div className="font-medium" style={{ color: c.successText }}>
              当前已是最新版本（v{info.currentVersion}）
            </div>
            <div className="text-[11px]" style={{ color: c.muted }}>
              最新已发布标签：v{info.latestVersion}
            </div>
          </div>
        ) : null}

        {downloading && progress && (
          <div className="space-y-1.5">
            <div
              className="flex items-center justify-between text-[11px]"
              style={{ color: c.muted }}
            >
              <span>
                {progress.stage === "launching"
                  ? "下载完成，正在启动安装程序并退出当前版本…"
                  : "正在下载新版安装包…"}
              </span>
              <span className="font-mono">
                {progress.totalBytes != null
                  ? `${formatBytesMb(progress.downloadedBytes)} / ${formatBytesMb(
                      progress.totalBytes
                    )}${pct != null ? ` (${pct}%)` : ""}`
                  : formatBytesMb(progress.downloadedBytes)}
              </span>
            </div>
            <div
              className="h-1.5 w-full rounded-full overflow-hidden"
              style={{ background: c.subtleBg }}
            >
              <div
                className="h-full rounded-full transition-all duration-150"
                style={{
                  width: `${pct ?? 35}%`,
                  background: c.btnBg,
                }}
              />
            </div>
          </div>
        )}

        <div className="flex items-center justify-between gap-2 pt-1">
          <button
            type="button"
            disabled={downloading}
            onClick={onOpenReleasePage}
            className="px-3 py-1.5 rounded-md text-xs cursor-pointer disabled:opacity-50"
            style={{
              background: c.subtleBg,
              border: `1px solid ${c.border}`,
              color: c.text,
            }}
          >
            GitHub 页面
          </button>

          <div className="flex items-center gap-2">
            {!downloading && (
              <button
                type="button"
                disabled={checking}
                onClick={onRecheck}
                className="px-3 py-1.5 rounded-md text-xs cursor-pointer disabled:opacity-50"
                style={{
                  background: c.subtleBg,
                  border: `1px solid ${c.border}`,
                  color: c.text,
                }}
              >
                重新检查
              </button>
            )}
            {canInstallDirectly && (
              <button
                type="button"
                disabled={downloading || checking}
                onClick={onDownloadAndInstall}
                className="px-3.5 py-1.5 rounded-md text-xs font-medium cursor-pointer disabled:opacity-60"
                style={{
                  background: c.btnBg,
                  color: c.btnText,
                }}
              >
                {downloading ? "正在更新…" : isMac ? "下载并打开 DMG" : "下载并安装"}
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

function TestRow({
  testing,
  applying,
  isCurrentActive,
  applyLabel = "应用",
  result,
  c,
  onTest,
  onApply,
}: {
  testing: boolean;
  applying: boolean;
  isCurrentActive: boolean;
  applyLabel?: string;
  result?: TestConnectionResult;
  c: GuiPalette;
  onTest: () => void;
  onApply: () => void;
}) {
  return (
    <div className="py-2.5 space-y-1.5">
      <div className="flex justify-end">
        <div className="flex items-center gap-2 shrink-0">
          <button
            type="button"
            disabled={testing}
            onClick={onTest}
            className="px-3 py-1 rounded-md text-xs cursor-pointer disabled:opacity-50"
            style={{
              background: c.subtleBg,
              border: `1px solid ${c.border}`,
              color: c.text,
            }}
          >
            {testing ? "测试中…" : "测试连接"}
          </button>
          <button
            type="button"
            disabled={isCurrentActive || applying}
            onClick={onApply}
            className="px-3.5 py-1 rounded-md text-xs font-medium cursor-pointer disabled:cursor-default transition-colors"
            style={
              isCurrentActive
                ? {
                    background: c.subtleBg,
                    border: `1px solid ${c.border}`,
                    color: c.muted,
                  }
                : {
                    background: c.btnBg,
                    color: c.btnText,
                    opacity: applying ? 0.65 : 1,
                  }
            }
          >
            {isCurrentActive ? "使用中" : applying ? "应用中…" : applyLabel}
          </button>
        </div>
      </div>
      {result && (
        <div
          className="text-[11.5px] leading-snug break-words line-clamp-2"
          style={{ color: result.ok ? c.successText : c.errorText }}
          title={
            result.ok
              ? `连接成功 (${result.latencyMs}ms) · 示例：${result.sampleOutput}`
              : `测试失败：${result.error}`
          }
        >
          {result.ok
            ? `连接成功 (${result.latencyMs}ms) · 示例：${result.sampleOutput}`
            : `测试失败：${result.error}`}
        </div>
      )}
    </div>
  );
}
