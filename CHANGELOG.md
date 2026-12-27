# EchoType 更新日志 · Changelog

## v0.1.5

本版包含 v0.1.4 的全部更新。已安装 v0.1.4 的用户也建议升级。

### 输入翻译与划词翻译

- 替换前重新核对输入框和原文。切换窗口、改变焦点或继续输入后，旧译文不会覆盖新内容。通过剪贴板取词时，替换前只核对原选区，避免再次全选。
- 修复按 Esc 取消后仍可能发起翻译、较早的请求覆盖新结果，以及接口报错后反复请求同一段文字的问题。
- 翻译、测试连接和获取模型列表增加超时提示。改进 OpenAI 兼容接口对流式分包和结束标记的处理，响应中断或被截断时会提示错误，避免把半句译文用于替换。

### 本地截图翻译

- 换用内置的 PP-OCRv6 Tiny 识别文字，改善小字、中英文混排和带版本号的句子。模型按需加载，空闲 30 秒后释放。截图留在本机，只有识别出的文字会发给当前翻译引擎。
- 改善窄栏、双栏和段尾短行的断句，衔接跨行的句子，同时区分列表、菜单和相邻栏位。译文利用留白调整字号和换行，减少原文残影和文字重叠。
- 改善浅色文字的可读性，保留菜单和工具栏图标，对齐同组译文并统一字号。减少中英文混排时把首字误当图标的情况。
- 修复开启双向互译时，`File > Open`、`Edit > Copy` 等英文菜单可能无法翻成中文的问题。
- 改善高分辨率屏幕上拖动选框时的流畅度，修复部分显示缩放比例下选框边缘错位的问题。

Windows 请下载 x64 安装包。macOS 通用版支持 Apple Silicon 和 Intel，未经 Apple 公证。升级后若无法截图，请检查「系统设置 → 隐私与安全性 → 录屏与系统录音」中的 EchoType 权限。

This release includes all updates from v0.1.4. We recommend upgrading even if you already have v0.1.4 installed.

### Typing and selection translation

- EchoType checks the input field and original text again before replacing them. Switching windows, changing focus or editing the text invalidates a stale translation. When using clipboard capture, EchoType checks the existing selection without selecting the entire field again.
- Fixed cases where pressing Esc could still trigger a request, an earlier translation could overwrite a newer one, or a failed request could repeat for unchanged text.
- Translation, connection tests and model listing now report timeouts. OpenAI-compatible streaming handles split characters and completion signals more reliably. Interrupted or truncated responses show an error and cannot be used for replacement.

### Local screenshot translation

- The bundled PP-OCRv6 Tiny models improve recognition of small text, mixed Chinese and English, and version numbers. Models load on demand and unload after 30 seconds of inactivity. Screenshots stay on your device. Only recognized text goes to your selected translation engine.
- Improved sentence grouping in narrow columns, two-column layouts and paragraphs with short final lines. Lists, menus and adjacent columns stay separate. Translations use nearby space for larger text and better line breaks, with fewer overlaps and traces of the original text.
- Improved the readability of faint text and the preservation of menu and toolbar icons. Related labels share alignment and font size. Leading Chinese characters in mixed-language labels are less likely to be mistaken for icons.
- Fixed a language detection issue that could leave English menus such as `File > Open` and `Edit > Copy` untranslated when bidirectional translation was enabled.
- Dragging a selection is smoother on high-resolution displays. Selection borders now line up at fractional display scales.

Download the x64 installer for Windows. The universal macOS build supports Apple Silicon and Intel and has not been notarized by Apple. If capture stops working after an update, check EchoType under **System Settings → Privacy & Security → Screen & System Audio Recording**.
