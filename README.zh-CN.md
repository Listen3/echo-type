# EchoType（回声译）

[English](./README.md) | 简体中文

> **每次输入，都有回声。**

EchoType 是一款开源、隐私优先的桌面端实时「边写边译」工具。无需更换输入法，在任意输入框打字时即可无感悬浮实时译文，一键替换上屏。

基于 Rust 与系统原生图形接口（Direct2D / DirectWrite）构建，悬浮译文条完全脱离 WebView 渲染（设置窗口按需启停）——安装包仅约 4 MB，后台常驻内存与 CPU 占用极低、响应跟手，真正做到轻量无打扰。

---

## 核心特性

- **不抢占焦点的原生悬浮条**：通过 Windows UI Automation（UIA）定位焦点输入框，由 Direct2D / DirectWrite 原生分层窗口贴边渲染，打字过程零打断。
- **低延迟即打即译与删字重译**：默认防抖优化至快译 `300ms` / AI `420ms`，内置 TLS/TCP 连接预热、输入法拼音组词防误触，以及删改文本后的快速重译与会话缓存秒级回溯。
- **一键替换原文**：按 `Alt+Enter` 或点击译文 / **使用** 按钮即可安全替换输入框内容（自动备份并还原原有剪贴板文本）。
- **自绘窗口兜底模式**：针对未暴露完整 UIA 文本接口的自绘或特殊输入框，支持按 `Alt+T` 通过剪贴板主动抓词预览并替换。
- **BYOK 多引擎路由**：支持 DeepL（Free / Pro）、腾讯云翻译 TMT（TC3-HMAC-SHA256 签名）以及 OpenAI 兼容协议（OpenAI、DeepSeek、硅基流动、阿里百炼、本地 Ollama 等，支持 SSE 流式输出）。
- **隐私与作用域控制**：所有 API Key 均存储在系统原生凭据库（Windows Credential Manager / macOS Keychain），不明文落盘；自动跳过密码框，并支持进程黑白名单。

---

## 使用说明

### 1. 首次配置

1. 启动 EchoType（右键系统托盘图标 → **打开设置**）。
2. 在 **翻译引擎** 中选择 `DeepL`、`腾讯翻译` 或 `AI 兼容`，填入密钥或本地 Ollama 地址并点击 **测试连接**。
3. 在 **常规设置** 中选择目标语种（如 `en` / `zh` / `ja` / `ko`）及是否启用中英双向互译。

### 2. 日常输入与操作

- **回声模式开启（默认）**：在浏览器、聊天工具或编辑器等输入框中正常输入，停顿片刻即可在输入栏正上方看到实时译文，增删文字会自动重译。
- **回声模式关闭（手动触发）**：可在 **设置 → 常规** 或系统托盘关闭 **回声模式**，打字时不自动翻译；按 `Alt+Enter` 触发当前输入框翻译，出译文后再次按 `Alt+Enter`（或点击译文条）即可替换。
- **超长文本安全替换**：当预览译文因字数限制被截断时，确认替换会先异步翻译全文完成后再写回（期间若修改输入内容会自动取消）；整体超过 `10,000` 字符时不支持替换并给出提示。
- 需要调整位置时，可直接拖动悬浮条临时固定。

### 快捷键与交互

| 操作 | 默认方式 | 说明 |
| --- | --- | --- |
| 翻译 / 采纳并替换 | `Alt+Enter` / 点击译文或 **使用** | 回声模式下直接替换；关闭回声模式时首次触发翻译、再次按下替换（自动备份还原剪贴板） |
| 兜底抓词预览 | `Alt+T` | 用于不支持 UIA 读值的自绘输入框 |
| 全局暂停 / 恢复 | `Ctrl+Shift+E` | 可在设置中自定义组合键 |
| 关闭本次悬浮条 | `Esc` / 点击 `×` | 忽略当前条目的翻译提示 |
| 切换目标语种 | 点击语种标签 / 托盘菜单 | 在 `en` / `zh` / `ja` / `ko` 间切换并立即重译 |

---

## 支持的翻译引擎

| 引擎 | 类型 | 默认防抖 | 说明 |
| --- | --- | --- | --- |
| **DeepL API** | 传统快译 | `300 ms` | 支持 Free（`:fx`）、Pro 及自定义端点 |
| **腾讯云机器翻译 TMT** | 传统快译 | `300 ms` | 原生 TC3-HMAC-SHA256 签名直连 |
| **OpenAI 兼容协议** | 大模型 / 流式 | `420 ms` | 支持 OpenAI、DeepSeek、硅基流动、Ollama 及自定义 Prompt |

> 可在 **设置 → 常规** 中自定义防抖延迟（`80 ms` – `2500 ms`）；输入纯拼音未上屏时会自动延长等待窗口。

---

## 本地开发与构建

### 前置依赖（Windows）

- Node.js `>= 20` 与 `pnpm`
- Rust（`stable-x86_64-pc-windows-msvc`）与 Visual Studio Build Tools（C++ 桌面开发工作负载 + Windows SDK）
- Microsoft Edge WebView2 Runtime

### 常用命令

```bash
# 安装前端依赖
pnpm install

# 启动本地开发调试
pnpm tauri dev

# 前端检查构建与 Rust 单元测试
pnpm build
cargo test --manifest-path src-tauri/Cargo.toml

# 编译 Release 版本并生成 NSIS 安装包
pnpm tauri build
```

---

## 技术栈

- **桌面框架**：Tauri v2
- **后端与系统层**：Rust（`tokio`、`reqwest`、`windows` UIA / Win32 / Direct2D / DirectWrite、`keyring`、`whatlang`、`lru`、`arboard`）
- **设置窗口 UI**：React 19 + TypeScript + Tailwind CSS v4

## 路线图

- [x] **Phase 1**：Windows UIA 实时监听 + Direct2D 不抢焦点悬浮条 + DeepL / 腾讯翻译 / OpenAI 兼容接入
- [ ] **Phase 2**：复杂富文本与自绘窗口兼容打磨
- [ ] **Phase 3**：macOS（`AXUIElement` + `NSPanel`）适配
- [ ] **Phase 4**：Linux（X11 + AT-SPI2）实验性支持

## License

[MIT](./LICENSE)
