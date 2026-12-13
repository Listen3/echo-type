export type ProviderId = "deepl" | "tencent" | "openAiCompat";

export type ScopeMode = "blacklist" | "whitelist";

export type GuiTheme = "system" | "light" | "dark";

export type SelectionTriggerMode =
  | "singleCtrl"
  | "doubleCtrl"
  | "singleAlt"
  | "singleCommand"
  | "shortcut"
  | "off";

export type UiTheme =
  | "nativeLight"
  | "warmPaper"
  | "roseDawn"
  | "matchaLight"
  | "dracula"
  | "ghost"
  | "midnightInk"
  | "gruvboxDark";

export type SecretKind =
  | "deeplApiKey"
  | "tencentSecretId"
  | "tencentSecretKey"
  | "youdaoAppId"
  | { openAiApiKey: OpenAiProfileId }
  | { imageTranslateApiKey: ImageTranslateProviderId };

export type ScreenshotTranslateMode = "local" | "cloud";

export type ImageTranslateProviderId = "bailian" | "youdao";

export interface BailianImageConfig {
  model: string;
  region: string;
  workspaceId: string;
  enhanceSmallText: boolean;
}

export interface ScreenshotTranslateConfig {
  mode: ScreenshotTranslateMode;
  provider: ImageTranslateProviderId;
  targetLang: string;
  bailian: BailianImageConfig;
  youdao: { translateOption: number };
}

export interface DeepLConfig {
  useFreeApi: boolean;
  customEndpoint: string;
}

export interface TencentConfig {
  region: string;
  projectId: number;
}

export type OpenAiProfileId =
  | "openai"
  | "deepseek"
  | "siliconflow"
  | "bailian"
  | "ollama"
  | "custom";

export interface OpenAiProfileConfig {
  baseUrl: string;
  model: string;
  systemPrompt: string;
  stream: boolean;
  temperature: number;
}

export interface OpenAiCompatConfig {
  activeProfile: OpenAiProfileId;
  profiles: Record<OpenAiProfileId, OpenAiProfileConfig>;
}

export interface OpenAiProfileDraft {
  profileId: OpenAiProfileId;
  profile: OpenAiProfileConfig;
  apiKey?: string;
}

export interface AppConfig {
  enabled: boolean;
  echoMode: boolean;
  guiTheme: GuiTheme;
  theme: UiTheme;
  overlayOpacity: number;
  overlayMaxLines: number;
  overlayFontFamily: string;
  overlayFontSize: number;
  activeProvider: ProviderId;
  sourceLang: string;
  targetLang: string;
  secondaryLang: string;
  autoBidirectional: boolean;
  debounceMsOverride: number | null;
  acceptShortcut: string;
  toggleShortcut: string;
  selectionTriggerMode: SelectionTriggerMode;
  selectionShortcut: string;
  screenshotShortcut: string;
  scopeMode: ScopeMode;
  blacklist: string[];
  blacklistDefaultsVersion?: number;
  whitelist: string[];
  maxTextLen: number;
  deepl: DeepLConfig;
  tencent: TencentConfig;
  openaiCompat: OpenAiCompatConfig;
  screenshotTranslate: ScreenshotTranslateConfig;
}

export interface SecretStatus {
  hasDeeplKey: boolean;
  hasTencentId: boolean;
  hasTencentKey: boolean;
  hasYoudaoAppId: boolean;
  openaiKeyProfiles: OpenAiProfileId[];
  imageTranslateKeyProviders: ImageTranslateProviderId[];
}

export type OverlayStatus = "translating" | "ready" | "error";

export interface OverlayPayload {
  status: OverlayStatus;
  sourceLang: string;
  targetLang: string;
  originalText: string;
  translatedText: string;
  providerName: string;
  errorMessage: string | null;
}

export interface RuntimeStatus {
  enabled: boolean;
  activeProvider: ProviderId;
  targetLang: string;
  overlayVisible: boolean;
  lastAppId: string | null;
}

export interface TestConnectionResult {
  ok: boolean;
  latencyMs: number;
  sampleOutput: string | null;
  error: string | null;
}

export interface UpdateInfo {
  currentVersion: string;
  latestVersion: string;
  hasUpdate: boolean;
  releaseUrl: string;
  releaseNotes: string;
  publishedAt: string | null;
  assetName: string | null;
  downloadUrl: string | null;
  assetSize: number | null;
}

export interface UpdateProgressEvent {
  downloadedBytes: number;
  totalBytes: number | null;
  percent: number | null;
  stage: string;
}
