# EchoType

English · [简体中文](./README.zh-CN.md)

Translate drafts, selected text, and screenshots on Windows and macOS.

[Download the latest release](https://github.com/Listen3/echo-type/releases/latest) · [Changelog](./CHANGELOG.md)

## Get started

1. Install the Windows x64 setup or the macOS universal DMG (Apple Silicon and Intel). On macOS, move **EchoType.app** to **Applications** and grant **Accessibility** in **System Settings → Privacy & Security**.
2. Open **Settings → Providers**, choose an engine, enter your API key or local endpoint, and apply the configuration.
3. Choose a target language. Type in a supported editor or select text and tap **Ctrl** by itself.

Under **Providers**, open the practice field to try Echo Mode, selection translation, and the replace shortcut with your current settings.

Supports **DeepL**, **Tencent Cloud TMT**, and **OpenAI-compatible endpoints** including Alibaba Bailian Qwen-MT and local Ollama.

## See it in action

**Translate as you type.** Pause briefly to see the translation above your input without losing focus. Press `⌘ Enter` on macOS or `Alt+Enter` on Windows to apply it.

![EchoType shows a Chinese translation above an English draft](./docs/media/echo-mode.gif)

![The translation stays visible while the draft is extended](./docs/media/continue-typing.gif)

**Translate a screenshot.** For text you can’t select, press `⌘ Shift Y` on macOS or `Ctrl+Shift+Y` on Windows. Drag over the text and release to see the translation in place. Press `Esc` to return to the original.

![Selecting a Kyoto hotel shuttle guide and reading the route and departure interval in Chinese](./docs/media/screenshot-translation.gif)

- **Local OCR (default)** uses the bundled PP-OCRv6 Tiny models and lays out translations by paragraph. The screenshot stays on your device. Only recognized text goes to your current translation engine. The OCR worker loads on demand and shuts down after 30 seconds of inactivity. See [model sources and licenses](./public/ocr/NOTICE.txt).
- **Cloud image translation** sends the selected image to Alibaba Cloud Model Studio or Youdao. Keep sensitive information outside the selection.

On macOS, allow EchoType under **Screen & System Audio Recording** when taking your first screenshot. Reopen the app if prompted, then try again.

**Translate in both directions.** With bidirectional mode enabled, EchoType picks the target based on your input. Here, a Chinese reply becomes English.

![A Chinese draft with an English translation above it](./docs/media/bilingual.gif)

**Translate selected text.** Highlight a passage and tap `Ctrl`. On macOS, you can also choose a single tap of `⌘` in Settings.

![EchoType displays a translation below selected text](./docs/media/selection-translation.gif)

<details>
<summary>Screenshots</summary>

![EchoType settings with three translation engine options](./docs/media/settings.png)
![Translation preview above a sample input field](./docs/media/echo-overlay.png)
![Updated translation after extending a draft](./docs/media/continue-overlay.png)

</details>

## Shortcuts

| Action | Windows | macOS |
| --- | --- | --- |
| Translate or apply the current translation | `Alt+Enter` | `⌘ Enter` |
| Translate selected text | Tap `Ctrl` | Tap `Ctrl` |
| Translate a screenshot | `Ctrl+Shift+Y` | `⌘ Shift Y` |
| Pause or resume EchoType | `Ctrl+Shift+E` | `⌘ Shift T` |

Turn off **Echo Mode** for on-demand translation. The floating bar supports eight themes, and you can click its language badge to switch the target language. App allowlists and blocklists apply to translation while typing. Selection translation works across apps. EchoType skips password fields.

## Build from source

Use Node.js 20+, pnpm, Rust stable, and your platform’s [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

```bash
pnpm install --frozen-lockfile
pnpm tauri build
```

[MIT License](./LICENSE)
