# EchoType 更新日志 · Changelog

## v0.1.4

### 本地截图翻译

- 换用内置的 PP-OCRv6 Tiny 识别文字，改善小字、中英文混排和带版本号的句子。模型按需加载，空闲 30 秒后释放。截图留在本机，只有识别出的文字会发给当前翻译引擎。
- 自动衔接因换行拆开的句子，区分段落、列表和菜单。译文会利用周围留白调整字号和换行，减少原文残影和文字重叠。
- 保留菜单和工具栏图标，对齐同组译文并统一字号。修复开启双向互译时，`File > Open`、`Edit > Copy` 等英文菜单可能无法翻成中文的问题。
- 改善高分辨率屏幕上拖动选框时的流畅度，修复部分显示缩放比例下选框边缘错位的问题。

Windows 请下载 x64 安装包。macOS 通用版支持 Apple Silicon 和 Intel，未经 Apple 公证。升级后若无法截图，请检查「系统设置 → 隐私与安全性 → 录屏与系统录音」中的 EchoType 权限。

### Local screenshot translation

- The bundled PP-OCRv6 Tiny models improve recognition of small text, mixed Chinese and English, and version numbers. Models load on demand and unload after 30 seconds of inactivity. Screenshots stay on your device. Only recognized text goes to your selected translation engine.
- EchoType joins sentences split across lines and keeps paragraphs, lists, and menus separate. Translations use nearby space for larger text and better line breaks, with fewer overlaps and traces of the original text.
- Menu and toolbar icons stay in place. Related labels share alignment and font size. Fixed a language detection issue that could leave English menus such as `File > Open` and `Edit > Copy` untranslated when bidirectional translation was enabled.
- Dragging a selection is smoother on high-resolution displays. Selection borders now line up at fractional display scales.

Download the x64 installer for Windows. The universal macOS build supports Apple Silicon and Intel and has not been notarized by Apple. If capture stops working after an update, check EchoType under **System Settings → Privacy & Security → Screen & System Audio Recording**.
