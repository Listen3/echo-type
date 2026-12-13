# EchoType（回声译）

[English](./README.md) · 简体中文

适用于 Windows 和 macOS 的桌面翻译工具。打字时，译文浮在输入框上方，光标留在原处，按快捷键即可替换原文。

[下载最新版](https://github.com/Listen3/echo-type/releases/latest)

## 快速上手

1. Windows 运行 x64 安装包。macOS 下载通用 DMG（支持 Apple Silicon 和 Intel），将 **EchoType.app** 拖入「应用程序」，并在「系统设置 → 隐私与安全性」授予**辅助功能**权限。
2. 打开**设置 → 翻译引擎**，选择引擎，填写 API 密钥或本地接口地址，应用配置。
3. 选好目标语种，在支持的输入框里直接打字，或选中文字后单独按一下 **Ctrl**。

在「翻译引擎」页点击「展开试一试」，即可按当前设置练习回声、划词翻译和快捷键替换。

支持 **DeepL**、**腾讯云翻译**及 **OpenAI 兼容接口**，例如阿里云百炼 Qwen-MT 和本地 Ollama。

## 功能演示

**边写边译。** 在支持的输入框中停顿片刻，浮窗就会显示译文。macOS 按 `⌘ 回车`，Windows 按 `Alt+Enter`，即可替换原文。

![EchoType 在英文草稿上方显示中文译文](./docs/media/echo-mode.gif)

![续写草稿时，已有译文保留在输入框上方](./docs/media/continue-typing.gif)

**中英双向互译。** 开启双向互译后，EchoType 会根据输入语种选择目标语种。这次输入中文，浮窗显示英文。

![中文草稿上方显示英文译文](./docs/media/bilingual.gif)

**划词翻译。** 选中文字后单按 `Ctrl`。

![EchoType 在选中文字下方显示译文](./docs/media/selection-translation.gif)

<details>
<summary>静态截图</summary>

![EchoType 设置中的三种翻译引擎](./docs/media/settings.png)
![示例输入框上方的译文预览](./docs/media/echo-overlay.png)
![续写草稿后更新的译文](./docs/media/continue-overlay.png)

</details>

## 默认快捷键

| 操作 | Windows | macOS |
| --- | --- | --- |
| 触发翻译或应用当前译文 | `Alt+Enter` | `⌘ 回车` |
| 翻译选中文字 | 单按 `Ctrl` | 单按 `Ctrl` |
| 截图翻译 | `Ctrl+Shift+Y` | `⌘ Shift Y` |
| 暂停或恢复服务 | `Ctrl+Shift+E` | `⌘ Shift T` |

关闭**回声模式**可改为按需翻译。悬浮条有 8 套主题，点击语种标签可切换目标语种。边写边译可设置应用黑白名单，划词翻译全局可用。EchoType 会跳过密码框。

**截图翻译。** 在「设置 → 截图翻译」中配置快捷键和翻译模式。框选后，译图会原地显示，按任意键或点击鼠标即可关闭。

- **本地翻译（默认）** 在本机识别文字和排版，只将识别出的文字发送给当前翻译引擎。
- **云端图片翻译** 将框选区域的图片上传至所选服务商（阿里云百炼或有道智云）。请避免框选敏感信息。

macOS 首次使用时，点击「前往授权」，在系统设置的「录屏与系统录音」（旧版为「屏幕录制」）中开启 EchoType。若系统提示重新打开应用，请按提示操作后再截图。

## 本地构建

需要 Node.js 20+、pnpm、Rust stable 和对应系统的 [Tauri 构建依赖](https://v2.tauri.app/start/prerequisites/)。

```bash
pnpm install --frozen-lockfile
pnpm tauri build
```

[MIT 许可证](./LICENSE)
