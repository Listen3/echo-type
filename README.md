# EchoType

English | [简体中文](./README.zh-CN.md)

> **Every keystroke, echoed.**

EchoType is an open-source, privacy-first desktop assistant for real-time **type-while-translating** on **Windows and macOS**. It works alongside your existing IME across desktop apps, floating live translations right above your input box with one-step replacement.

Built with Rust and native OS graphics (**Direct2D / DirectWrite** on Windows, **AppKit `NSPanel`** on macOS) rather than a persistent WebView overlay (the Settings WebView loads on demand and destroys cleanly on close)—delivering a ~4 MB installer, ultra-low memory and CPU footprint, and instant responsiveness for always-on daily use.

---

## Key Features

- **Non-Focus-Stealing Native Overlay**: Uses Windows UI Automation (UIA) + Direct2D/DirectWrite on Windows and `AXUIElement` + `CGEventTap` + `NSPanel` on macOS to float a crisp translation bar directly above the active input box without interrupting typing.
- **Responsive Real-Time Editing**: Low-latency debounce (`300ms` fast MT / `420ms` LLM by default), TLS/TCP connection warmup, IME composition awareness, and instant session-cache recall when editing or deleting text.
- **One-Step Replacement & Smart Fallback**: Press `Alt+Enter` (Windows) / `Cmd+Enter` (macOS) or click the translation / **Use** button to replace text safely (verifying source text & active app on macOS, with automatic clipboard backup and restoration). For custom-drawn / non-accessibility input boxes, pressing the shortcut automatically falls back to clipboard capture.
- **Echo Mode & Manual Trigger**: Enabled by default for real-time translation as you type; disable **Echo Mode** for zero-distraction on-demand translation with `Alt+Enter` / `Cmd+Enter`.
- **BYOK Multi-Engine Routing**: Supports **OpenAI-compatible APIs** (**Alibaba Bailian Qwen-MT**, OpenAI, DeepSeek, SiliconFlow, local Ollama with SSE streaming), **DeepL** (Free/Pro), and **Tencent Cloud TMT** (TC3-HMAC-SHA256). Each OpenAI-compatible preset isolates its own settings, API key, and cache, activated explicitly via **Save and Apply** / **Apply**.
- **8 Built-in Themes & Live Preview**: Customize window theme, opacity, font family/size, and max lines (1–5), with a live preview in Settings. The overlay sizes itself to the translation and uses the input width as its upper limit, with a minimum for narrow fields.
- **Privacy & Scope Control**: Windows stores API keys in Credential Manager. macOS stores them in a private local file that only the current user can read or write. EchoType skips password fields and supports allowlists and blocklists by process name or app bundle ID.
- **Zero-Server Auto-Update**: Checks [GitHub Releases](https://github.com/Listen3/echo-type/releases) directly from the sidebar version badge or tray menu and streams installers with live progress.

---

## Download & Install

Grab the latest prebuilt installer from [**GitHub Releases**](https://github.com/Listen3/echo-type/releases/latest):

- **Windows (`x64`)**: Download `EchoType_<version>_x64-setup.exe` and run it.
- **macOS (`Apple Silicon + Intel Universal`)**: Download `EchoType_<version>_universal.dmg`, drag `EchoType.app` into **Applications**, and on first launch grant **Accessibility** via the Settings banner under **System Settings → Privacy & Security**.

---

## Usage

### 1. Configure a Translation Engine

1. Launch EchoType (tray / menu bar icon → **Settings**).
2. Select a provider under **Providers** (`OpenAI Compatible` is recommended—open the first **Alibaba Bailian** tab with `qwen-mt-flash` prefilled, or choose `DeepL` / `Tencent TMT`), enter your credentials or local Ollama endpoint, and test the connection. Each OpenAI-compatible preset stores its own settings and key; click **Save and Apply** to activate the selected preset, or **Apply** for DeepL / Tencent TMT.
3. Choose your primary target language (`en`, `zh`, `ja`, `ko`, etc.) and optional bidirectional auto-switching from the sidebar quick picker or **General**.

### 2. Daily Workflow

- **Echo Mode On (Default)**: Type in any supported text box and the floating translation bar updates automatically after a brief pause, including edits and deletions.
- **Echo Mode Off (Manual)**: Toggle **Echo Mode** off in **Settings → General** (or via the tray menu) to pause automatic translation while typing; press `Alt+Enter` / `Cmd+Enter` to translate on demand, then press it again (or click the bar) to replace.
- **Safe Long-Text Replacement**: If the live preview was truncated by `maxTextLen`, confirming replacement triggers an asynchronous full-text translation first (automatically cancelled if you edit the input), with a `10,000`-character safety limit.
- Drag the floating bar to pin its position when needed.

### Shortcuts & Controls

| Action | Default Control | Notes |
| --- | --- | --- |
| Translate / Accept & replace | `Alt+Enter` (Win) / `Cmd+Enter` (Mac) / Click bar | Replaces when a translation is shown; otherwise triggers translation (auto-falls back to clipboard capture) |
| Global pause / resume | `Ctrl+Shift+E` (Win) / `Cmd+Shift+T` (Mac) | Customizable in Settings |
| Dismiss overlay | `Esc` / Click `×` | Hides the current translation card |
| Switch target language | Click language badge / Tray menu | Cycles `en` / `zh` / `ja` / `ko` and re-translates |

---

## Supported Engines

| Engine | Category | Default Debounce | Notes |
| --- | --- | --- | --- |
| **OpenAI Compatible** *(Recommended: **Alibaba Bailian · Qwen-MT**)* | LLM / Dedicated MT Streaming | `420 ms` | Alibaba Bailian (native `translation_options` + streaming for Qwen-MT), OpenAI, DeepSeek, SiliconFlow, Ollama & custom prompts |
| **DeepL API** | Fast MT | `300 ms` | Supports Free (`:fx`), Pro, and custom endpoints |
| **Tencent Cloud TMT** | Fast MT | `300 ms` | Native TC3-HMAC-SHA256 signing |

> **Recommended Engine: Qwen-MT (Alibaba Bailian)**
> Under **Settings → Providers → OpenAI Compatible → Alibaba Bailian**, we recommend `qwen-mt-flash` or `qwen-mt-plus`. EchoType natively integrates Qwen-MT's `translation_options` and streaming responses—delivering low latency, natural phrasing, strong terminology handling, and low cost for both Echo Mode and Selection Translation. *(Note: `qwen-mt-uni` targets multimodal documents; use `qwen-mt-flash`, `qwen-mt-lite`, or `qwen-mt-plus` for plain text.)*

> Debounce delay can be customized in **Settings → General** (`80 ms` – `2500 ms`); standalone Pinyin composition automatically adds a short grace window.

---

## Development & Build

### Prerequisites

- **Shared**: Node.js `>= 20`, `pnpm`, and stable Rust (`rustup`)
- **Windows**: `stable-x86_64-pc-windows-msvc` + Visual Studio Build Tools (C++ Desktop workload & Windows SDK) + Microsoft Edge WebView2 Runtime
- **macOS**: Xcode Command Line Tools (`xcode-select --install`), macOS `11.0+` (add both `aarch64-apple-darwin` and `x86_64-apple-darwin` targets if building `--target universal-apple-darwin`)

### Commands

```bash
# Install frontend dependencies
pnpm install --frozen-lockfile

# Run in development mode
pnpm tauri dev

# Run frontend typecheck/build and Rust unit tests
pnpm build
cargo test --manifest-path src-tauri/Cargo.toml

# Build production installer for current OS (.exe on Windows, .app/.dmg on macOS)
pnpm tauri build
```

---

## Tech Stack

- **Desktop Shell**: Tauri v2
- **Backend & Native Layer**: Rust (`tokio`, `reqwest`, `keyring`, `whatlang`, `lru`), Windows (`windows` UIA / Win32 / Direct2D / DirectWrite / `arboard`), macOS (`AXUIElement` / `CGEventTap` / AppKit `NSPanel`)
- **Settings UI**: React 19 + TypeScript + Tailwind CSS v4

## Roadmap

- [x] **Phase 1**: Windows UIA tracking + Direct2D non-focus-stealing overlay + DeepL / Tencent TMT / OpenAI-compatible engines
- [x] **Phase 2**: Echo Mode toggle, smart clipboard fallback, 8 themes, auto-save settings & GitHub Releases auto-updater
- [x] **Phase 3**: macOS native support (`AXUIElement` + `CGEventTap` + `NSPanel`) & dual-platform CI release pipeline
- [ ] **Phase 4**: Linux (X11 + AT-SPI2) experimental support

## License

[MIT](./LICENSE)
