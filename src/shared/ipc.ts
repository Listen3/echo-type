import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  AppConfig,
  OpenAiProfileDraft,
  OpenAiProfileId,
  ProviderId,
  RuntimeStatus,
  ScreenshotTranslateConfig,
  SecretKind,
  SecretStatus,
  TestConnectionResult,
  UiTheme,
  UpdateInfo,
} from "./types";

export const ipc = {
  getPermissions: () => invoke<{
    accessibilityGranted: boolean;
    message?: string;
  }>("get_permissions"),
  openMacPermissions: () =>
    invoke<void>("open_macos_permission_settings"),
  screenCapturePermission: (request = false) =>
    invoke<boolean>("screen_capture_permission", { request }),
  getConfig: () => invoke<AppConfig>("get_config"),
  saveConfig: (nextConfig: AppConfig, activateProvider?: ProviderId) =>
    invoke<AppConfig>("save_config", { nextConfig, activateProvider }),
  saveOpenaiProfile: (draft: OpenAiProfileDraft) =>
    invoke<[AppConfig, SecretStatus]>("save_openai_profile", { draft }),
  saveSecret: (kind: SecretKind, value: string) =>
    invoke<SecretStatus>("save_secret", { kind, value }),
  deleteSecret: (kind: SecretKind) =>
    invoke<SecretStatus>("delete_secret", { kind }),
  getSecretStatus: () => invoke<SecretStatus>("get_secret_status"),
  getAutostart: () => invoke<boolean>("get_autostart"),
  setAutostart: (enabled: boolean) =>
    invoke<boolean>("set_autostart", { enabled }),
  getRuntimeStatus: () => invoke<RuntimeStatus>("get_runtime_status"),
  testProviderConnection: (
    providerId: ProviderId,
    draftConfig?: AppConfig,
    openaiDraft?: OpenAiProfileDraft
  ) =>
    invoke<TestConnectionResult>("test_provider_connection", {
      providerId,
      draftConfig,
      openaiDraft,
    }),
  setTrialInputActive: (active: boolean) =>
    invoke<void>("set_trial_input_active", { active }),
  trialInputChanged: () => invoke<void>("trial_input_changed"),
  startScreenshot: () => invoke<void>("start_screenshot"),
  screenshotReady: () => invoke<void>("screenshot_ready"),
  cropScreenshot: (selection: { x: number; y: number; width: number; height: number; viewportWidth: number; viewportHeight: number }) =>
    invoke<ArrayBuffer>("crop_screenshot", { selection }),
  translateScreenshotCloud: (selection: { x: number; y: number; width: number; height: number; viewportWidth: number; viewportHeight: number }) =>
    invoke<ArrayBuffer>("translate_screenshot_cloud", { selection }),
  testImageTranslationConnection: (draft?: { config: ScreenshotTranslateConfig; apiKey?: string; appId?: string }) =>
    invoke<TestConnectionResult>("test_image_translation_connection", { draft }),
  screenshotChineseLines: () =>
    invoke<{ text: string; x: number; y: number; width: number; height: number }[][]>("screenshot_chinese_lines"),
  dismissScreenshot: () => invoke<void>("dismiss_screenshot"),
  translateScreenshot: async (blocks: string[], onBlock: (index: number, text: string) => void) => {
    const progress = new Channel<[number, string]>(([index, text]) => onBlock(index, text));
    try {
      return await invoke<(string | null)[]>("translate_screenshot", { blocks, progress });
    } finally {
      progress.onmessage = () => {};
    }
  },
  listOpenaiModels: (profileId: OpenAiProfileId, baseUrl: string, draftApiKey?: string) =>
    invoke<string[]>("list_openai_models", { profileId, baseUrl, draftApiKey }),
  acceptTranslation: () => invoke<void>("accept_translation"),
  dismissOverlay: () => invoke<void>("dismiss_overlay"),
  cycleTargetLang: () => invoke<string>("cycle_target_lang"),
  toggleEnabled: () => invoke<boolean>("toggle_enabled"),
  openSettings: () => invoke<void>("open_settings"),
  settingsWindowReady: () => invoke<void>("settings_window_ready"),
  checkForUpdates: () => invoke<UpdateInfo>("check_for_updates"),
  downloadAndInstallUpdate: (downloadUrl: string, assetName: string) =>
    invoke<void>("download_and_install_update", { downloadUrl, assetName }),
  openReleasePage: (url?: string) =>
    invoke<void>("open_release_page", { url }),
  previewOverlay: () => invoke<void>("preview_overlay"),
  setShortcutsPaused: (paused: boolean) =>
    invoke<void>("set_shortcuts_paused", { paused }),
  updateOverlayLiveStyle: (patch: {
    opacity?: number;
    fontFamily?: string;
    fontSize?: number;
    theme?: UiTheme;
    maxLines?: number;
  }) => invoke<void>("update_overlay_live_style", patch),
};

export const LANG_LABELS: Record<string, string> = {
  en: "English",
  zh: "中文",
  ja: "日本語",
  ko: "한국어",
  fr: "Français",
  de: "Deutsch",
  es: "Español",
};

export const LANG_SHORT: Record<string, string> = {
  en: "EN",
  zh: "中",
  ja: "JA",
  ko: "KO",
  fr: "FR",
  de: "DE",
  es: "ES",
};

export const LANG_ZH_HINT: Record<string, string> = {
  zh: "中文",
  en: "英语",
  ja: "日语",
  ko: "韩语",
  fr: "法语",
  de: "德语",
  es: "西语",
};
