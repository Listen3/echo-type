# EchoType

English | [简体中文](./README.zh-CN.md)

> **Type naturally. Express in any language.**

EchoType is an open-source, privacy-first desktop assistant for real-time **type-while-translating**. It works alongside your existing IME across desktop apps, floating live translations right above your input box with one-step replacement.

Built with Rust and native OS graphics (Direct2D / DirectWrite) rather than a persistent WebView overlay (the Settings WebView loads on demand)—delivering a ~4 MB installer, ultra-low memory and CPU footprint, and instant responsiveness for always-on daily use.

---

## Key Features

- **Non-Focus-Stealing Native Overlay**: Uses Windows UI Automation (UIA) to anchor a Direct2D / DirectWrite floating translation bar directly above the active input box without interrupting typing.
- **Responsive Real-Time Editing**: Low-latency debounce (`300ms` fast MT / `420ms` LLM by default), TLS/TCP connection warmup, IME composition awareness, and instant session-cache recall when editing or deleting text.
- **One-Step Replacement**: Press `Alt+Enter` or click the translation / **Use** button to replace the input text cleanly (with automatic clipboard backup and restoration).
- **Custom-Drawn Editor Fallback**: For apps that do not expose full UIA text patterns, press `Alt+T` to capture via clipboard, preview, and replace.
- **BYOK Multi-Engine Routing**: Supports DeepL (Free/Pro), Tencent Cloud TMT (TC3-HMAC-SHA256), and OpenAI-compatible APIs (OpenAI, DeepSeek, SiliconFlow, Alibaba Bailian, local Ollama with SSE streaming).
- **Privacy & Scope Control**: API keys are stored in the OS native credential vault (Windows Credential Manager / macOS Keychain); password fields are skipped automatically, and process blacklist/whitelist rules are configurable.

---

## Usage

### 1. Configure a Translation Engine

1. Launch EchoType (tray icon → **Settings**).
2. Select a provider under **Providers** (`DeepL`, `Tencent TMT`, or `OpenAI Compatible`), enter your API credentials or local Ollama endpoint, and click **Test Connection**.
3. Choose your primary target language (`en`, `zh`, `ja`, `ko`, etc.) and optional bidirectional auto-switching.

### 2. Daily Workflow

Type in any supported text box (browsers, Electron/Chromium apps, chat clients, editors). The floating translation bar appears above the input field as you pause briefly and updates automatically when you edit or delete characters. Drag the bar to pin its position if needed.

### Shortcuts & Controls

| Action | Default Control | Notes |
| --- | --- | --- |
| Accept & replace input | `Alt+Enter` / Click translation or **Use** | Preserves and restores previous clipboard text |
| Fallback clipboard capture | `Alt+T` | For custom-drawn or non-UIA input boxes |
| Global pause / resume | `Ctrl+Shift+E` | Customizable in Settings |
| Dismiss overlay | `Esc` / Click `×` | Hides the current translation card |
| Switch target language | Click language badge / Tray menu | Cycles `en` / `zh` / `ja` / `ko` and re-translates |

---

## Supported Engines

| Engine | Category | Default Debounce | Notes |
| --- | --- | --- | --- |
| **DeepL API** | Fast MT | `300 ms` | Supports Free (`:fx`), Pro, and custom endpoints |
| **Tencent Cloud TMT** | Fast MT | `300 ms` | Native TC3-HMAC-SHA256 signing |
| **OpenAI Compatible** | LLM / Streaming | `420 ms` | OpenAI, DeepSeek, SiliconFlow, Ollama, custom prompts & SSE |

> Debounce delay can be customized in **Settings → General** (`80 ms` – `2500 ms`); standalone Pinyin composition automatically adds a short grace window.

---

## Development & Build

### Prerequisites (Windows)

- Node.js `>= 20` & `pnpm`
- Rust (`stable-x86_64-pc-windows-msvc`) + Visual Studio Build Tools (C++ Desktop workload & Windows SDK)
- Microsoft Edge WebView2 Runtime

### Commands

```bash
# Install frontend dependencies
pnpm install

# Run in development mode
pnpm tauri dev

# Run frontend typecheck/build and Rust unit tests
pnpm build
cargo test --manifest-path src-tauri/Cargo.toml

# Build production executable & NSIS installer
pnpm tauri build
```

---

## Tech Stack

- **Desktop Shell**: Tauri v2
- **Backend & Native Layer**: Rust (`tokio`, `reqwest`, `windows` UIA / Win32 / Direct2D / DirectWrite, `keyring`, `whatlang`, `lru`, `arboard`)
- **Settings UI**: React 19 + TypeScript + Tailwind CSS v4

## Roadmap

- [x] **Phase 1**: Windows UIA tracking + Direct2D non-focus-stealing overlay + DeepL / Tencent TMT / OpenAI-compatible engines
- [ ] **Phase 2**: Edge-case input UX polish & richer custom-drawn app heuristics
- [ ] **Phase 3**: macOS (`AXUIElement` + `NSPanel`) support
- [ ] **Phase 4**: Linux (X11 + AT-SPI2) experimental support

## License

[MIT](./LICENSE)
