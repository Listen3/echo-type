# EchoType（回声译）

[English](./README.md) | 简体中文

> **每次输入，都有回声。**

EchoType 是一款开源、隐私优先的跨平台桌面端实时「边写边译」工具（支持 **Windows 与 macOS**）。无需更换输入法，在任意输入框打字时即可无感悬浮实时译文，一键替换上屏。

基于 Rust 与系统原生图形接口构建（Windows 采用 **Direct2D / DirectWrite**，macOS 采用原生 **AppKit `NSPanel`**），悬浮译文条完全脱离 WebView 渲染（设置窗口按需创建、关闭即销毁释放内存）——安装包仅约 4 MB，后台常驻内存与 CPU 占用极低、响应跟手，真正做到轻量无打扰。

---

## 核心特性

- **不抢占焦点的原生悬浮条**：Windows 端通过 UI Automation（UIA）+ Direct2D/DirectWrite、macOS 端通过 `AXUIElement` + `CGEventTap` + 原生 `NSPanel` 贴边渲染，打字、点击、拖拽全程零抢焦。
- **低延迟即打即译与删字重译**：默认防抖优化至快译 `300ms` / AI `420ms`，内置 TLS/TCP 连接预热、输入法拼音组词防误触，以及删改文本后的快速重译与会话缓存秒级回溯。
- **一键替换与无感兜底**：按 `Alt+Enter`（Windows）/ `Cmd+Enter`（macOS）或点击译文 / **使用** 按钮即可安全替换输入框内容（macOS 替换前额外校验原文与前台应用匹配，并自动备份还原剪贴板）；针对未暴露无障碍接口的自绘输入框，按快捷键自动回退为剪贴板取词翻译。
- **回声模式随时切换**：默认开启实时回声；关闭 **回声模式** 后可切换为按快捷键按需触发翻译、再按一次替换上屏。
- **BYOK 多引擎路由**：支持 **OpenAI 兼容协议**（**阿里云百炼 Qwen-MT**、OpenAI、DeepSeek、硅基流动、本地 Ollama 等，支持 SSE 流式输出）、**DeepL**（Free / Pro）以及 **腾讯云翻译 TMT**（TC3-HMAC-SHA256 签名）。OpenAI 兼容各预设独立保存配置、密钥与缓存，通过 **保存并应用** / **应用** 显式生效。
- **8 套配色与外观微调**：支持设置页深浅色跟随、悬浮条不透明度、字体/字号、1–5 行多行尾部优先显示，并可在设置页实时预览。悬浮条宽度随译文长度变化，以输入框宽度为上限，窄输入框保留最小宽度。
- **隐私与作用域控制**：Windows 使用凭据管理器保存 API Key，macOS 使用仅当前用户可读写的本机文件。自动跳过密码框，支持 Windows 进程名 / macOS App Bundle ID 黑白名单。
- **免服务器自动更新**：直连 [GitHub Releases](https://github.com/Listen3/echo-type/releases)，点击侧栏版本号或托盘「检查更新」即可检测新版本并流式下载安装。

---

## 下载与安装

前往 [**GitHub Releases**](https://github.com/Listen3/echo-type/releases/latest) 下载对应安装包：

- **Windows（`x64`）**：下载 `EchoType_<版本号>_x64-setup.exe` 运行安装即可。
- **macOS（`Apple Silicon + Intel 通用包`）**：下载 `EchoType_<版本号>_universal.dmg`，将 `EchoType.app` 拖入 **Applications**；首次打开请按设置页顶部提示在 **系统设置 → 隐私与安全性** 中开启 **辅助功能**权限。

---

## 使用说明

### 1. 首次配置

1. 启动 EchoType（右键系统托盘 / 菜单栏图标 → **打开设置**）。
2. 在 **翻译引擎** 中选择 `OpenAI 兼容`（推荐切换至第一个标签页 **阿里云百炼**，默认即配好 `qwen-mt-flash`）、`DeepL` 或 `腾讯翻译`，填入密钥或本地 Ollama 地址并测试连通性。OpenAI 兼容的各个预设单独保存配置和密钥，点击 **保存并应用** 启用当前预设；DeepL 和腾讯翻译通过 **应用** 切换。
3. 在左侧栏「当前互译」快捷卡片或 **通用与语种** 中选择目标语种（`en` / `zh` / `ja` / `ko` 等）及双向互译策略。

### 2. 日常输入与操作

- **回声模式开启（默认）**：在浏览器、聊天工具或编辑器等输入框中正常输入，停顿片刻即可在输入栏正上方看到实时译文，增删文字会自动重译。
- **回声模式关闭（手动触发）**：可在 **设置 → 通用与语种** 或托盘菜单关闭 **回声模式**，打字时不自动翻译；按 `Alt+Enter` / `Cmd+Enter` 触发翻译，出译文后再次按一次（或点击译文条）即可替换。
- **超长文本安全替换**：当预览译文因字数限制被截断时，确认替换会先异步翻译全文完成后再写回（期间若修改输入内容会自动取消）；整体超过 `10,000` 字符时不支持替换并给出提示。
- 需要调整位置时，可直接拖动悬浮条临时固定。

### 快捷键与交互

| 操作 | 默认方式 | 说明 |
| --- | --- | --- |
| 翻译 / 采纳并替换 | `Alt+Enter` (Win) / `Cmd+Enter` (Mac) / 点击悬浮条 | 有译文时直接替换；无译文时触发翻译（自绘框自动剪贴板取词并备份还原） |
| 全局暂停 / 恢复 | `Ctrl+Shift+E` (Win) / `Cmd+Shift+T` (Mac) | 可在设置中自定义组合键 |
| 关闭本次悬浮条 | `Esc` / 点击 `×` | 忽略当前条目的翻译提示 |
| 切换目标语种 | 点击语种标签 / 托盘菜单 | 在 `en` / `zh` / `ja` / `ko` 间切换并立即重译 |

---

## 支持的翻译引擎

| 引擎 | 类型 | 默认防抖 | 说明 |
| --- | --- | --- | --- |
| **OpenAI 兼容协议**（推荐 **阿里云百炼 · Qwen-MT**） | 大模型 / 专用翻译流式 | `420 ms` | 支持阿里云百炼（Qwen-MT 原生适配 `translation_options` 与流式输出）、OpenAI、DeepSeek、硅基流动、Ollama 及自定义 Prompt |
| **DeepL API** | 传统快译 | `300 ms` | 支持 Free（`:fx`）、Pro 及自定义端点 |
| **腾讯云机器翻译 TMT** | 传统快译 | `300 ms` | 原生 TC3-HMAC-SHA256 签名直连 |

> **推荐引擎：千问机器翻译（Qwen-MT）**
> 推荐在 **设置 → 翻译引擎 → OpenAI 兼容 → 阿里云百炼** 中选用 `qwen-mt-flash` 或 `qwen-mt-plus`。EchoType 已对其原生适配 `translation_options` 与流式响应——实测延迟低、语感自然、术语与长句贴合度高，且单价极具性价比，兼顾实时回声与划词翻译场景。（`qwen-mt-uni` 为全模态文档模型，纯文本场景请选用 `qwen-mt-flash` / `qwen-mt-lite` / `qwen-mt-plus`。）

> 可在 **设置 → 通用与语种** 中自定义防抖延迟（`80 ms` – `2500 ms`）；输入纯拼音未上屏时会自动延长等待窗口。

---

## 本地开发与构建

### 前置依赖

- **通用**：Node.js `>= 20`、`pnpm` 与 Rust 稳定版工具链（`rustup`）
- **Windows**：`stable-x86_64-pc-windows-msvc`、Visual Studio Build Tools（C++ 桌面开发工作负载 + Windows SDK）与 Microsoft Edge WebView2 Runtime
- **macOS**：Xcode Command Line Tools（`xcode-select --install`）、macOS `11.0+`（如需打 Universal 通用包请补充 `aarch64-apple-darwin` 与 `x86_64-apple-darwin` target）

### 常用命令

```bash
# 安装前端依赖
pnpm install --frozen-lockfile

# 启动本地开发调试
pnpm tauri dev

# 前端检查构建与 Rust 单元测试
pnpm build
cargo test --manifest-path src-tauri/Cargo.toml

# 编译 Release 版本并生成当前系统安装包（Windows .exe / macOS .app + .dmg）
pnpm tauri build
```

---

## 技术栈

- **桌面框架**：Tauri v2
- **后端与系统层**：Rust（`tokio`、`reqwest`、`keyring`、`whatlang`、`lru`），Windows 端（`windows` UIA / Win32 / Direct2D / DirectWrite / `arboard`），macOS 端（`AXUIElement` / `CGEventTap` / AppKit `NSPanel`）
- **设置窗口 UI**：React 19 + TypeScript + Tailwind CSS v4

## 路线图

- [x] **Phase 1**：Windows UIA 实时监听 + Direct2D 不抢焦点悬浮条 + DeepL / 腾讯翻译 / OpenAI 兼容接入
- [x] **Phase 2**：回声模式开关、智能剪贴板兜底、8 套主题、配置即改即存与 GitHub Releases 检查更新
- [x] **Phase 3**：macOS 原生适配（`AXUIElement` + `CGEventTap` + `NSPanel`）与双平台自动发布流水线
- [ ] **Phase 4**：Linux（X11 + AT-SPI2）实验性支持

## License

[MIT](./LICENSE)
