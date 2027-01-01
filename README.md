# Antigravity Codex Quota HUD (`codex-quota`)

**一个超轻量、原生 Rust 编写的 Antigravity MCP App 插件，让你在聊天侧边栏里一眼看清 OpenAI Codex（ChatGPT Plus / Pro / Team）的实时 5 小时与 7 天配额、消耗节奏和重置倒计时。**

An ultra-lightweight native Rust [Antigravity MCP App](https://antigravity.google/blog/mcp-apps-in-antigravity/) plugin that displays live OpenAI Codex (ChatGPT subscription) 5-hour and 7-day rate limits, pace markers, and live reset countdowns right inside Antigravity's side pane, global sidebar, or inline chat cards.

---

## ✨ 特性亮点 / Highlights

- **一眼直觉式侧边栏 HUD**：专为 ~300px 窄侧边栏打磨，免滚动同屏展示 `5 小时窗口` 与 `7 天周期` 剩余百分比、每秒跳动的重置倒计时，以及**双层时间基准进度条**（白线 = 窗口剩余时间比例，彩条在刻度右侧 = 节奏充裕，左侧 = 消耗偏快）。
- **百倍级极速响应 + 极低资源占用**：
  - 原生 Rust 单文件二进制（**660 KB**，含完整内嵌 `@modelcontextprotocol/ext-apps` SDK 与 HTML），无需安装 Node.js 或 Python。
  - **内存 + 原子磁盘 SWR 缓存**：打开面板 **`< 1 ms`** 秒开，缓存超过 60s 时后台单飞静默刷新。
  - **用完即毁的瞬时子进程**：只发 1 个官方 RPC（`account/rateLimits/read`），取完立即结束 `codex app-server` 子进程，空闲常驻内存仅 **~5.6 MB**，空闲 CPU **~0%**。
- **100% 合规、安全、零凭据缓存**：
  - 严格基于 Antigravity 官方 MCP Apps 插件规范 + 本地官方 `codex app-server --stdio` JSON-RPC 接口。
  - 不读取浏览器 Cookie、不触碰/保存任何 Token 或账号邮箱（本地缓存文件仅 ~500 字节纯配额数值）。
  - 内置 20s 手动刷新冷却、单飞请求合并、失败指数退避、隐藏面板自动暂停刷新，绝不高频刷接口。
- **自适应 Antigravity 明暗主题**：实时跟随宿主主题变量切换，窄侧边栏默认精简模式，宽屏全局视图自动展开详情区。

---

## 📊 实测性能对比 / Benchmarks (v1 Python vs v2 Native Rust)

| 指标 / Metric | v1.0 (Python + 常驻子进程) | v2.0 (Rust + SWR + 单 RPC) | 提升 |
| :--- | ---: | ---: | ---: |
| 打开面板响应 (缓存命中) | `9,970 ms` | **`0.06 ms`** (首开非阻塞 `0.12 ms`) | **>100,000×** |
| 实机冷拉后台刷新 | `9,970 ms` (3 串行 RPC) | **`~3.2 s`** (1 精简 RPC) | **~3.1×** |
| 空闲常驻内存 | `~85 MB` (`60 MB` 子进程 + `25 MB` Python) | **`~5.6 MB`** (`codex` 子进程 `0 MB`) | **~15× 更省内存** |
| 产物大小 | Python 环境 + 多文件 | **`660 KB`** 单文件 (含内嵌 UI) | 零运行时依赖 |

---

## 🚀 快速安装 / Quick Install

### 前置条件 / Prerequisites
1. 已安装 **Antigravity**。
2. 已安装官方 **OpenAI Codex CLI** 并通过 `codex` 登录你的 ChatGPT 账号（验证：`codex login status` 显示 `Logged in using ChatGPT`）。

### Windows (PowerShell 一键安装，无需 Rust / Node / Python)
```powershell
irm https://raw.githubusercontent.com/Nolange1996/antigravity-codex-quota/main/install.ps1 | iex
```

### macOS / Linux (一键安装)
```bash
curl -fsSL https://raw.githubusercontent.com/Nolange1996/antigravity-codex-quota/main/install.sh | bash
```

### 从源码编译安装 / Build from Source (Rust 1.75+)
```bash
git clone https://github.com/Nolange1996/antigravity-codex-quota.git
cd antigravity-codex-quota
# Windows:
powershell -ExecutionPolicy Bypass -File .\install.ps1 -BuildFromSource
# macOS / Linux:
./install.sh
```

---

## 🖥️ 使用方式 / Usage

安装到 `~/.gemini/config/plugins/codex-quota/` 后，Antigravity 会自动发现插件（如侧边栏菜单缓存尚未更新，重启一次 Antigravity 即可）：

1. **右侧边栏 HUD（最推荐）**：点击对话右侧边栏的 **`+`** 菜单 → 选择 **`Codex 额度`**。
2. **左侧全局页面**：在左侧导航栏点击 **`Codex 额度`** 打开宽屏视图。
3. **聊天内嵌卡片**：在任意对话里直接问“查看我的 Codex 额度”或“Codex 还剩多少额度”。

---

## 🏗️ 架构设计 / Architecture

```text
Antigravity UI (Side Pane / Sidebar / Chat)
        │  MCP Apps (postMessage JSON-RPC + ui://codex-quota/app.html)
        ▼
codex-quota-mcp (Native Rust, ~660 KB, ~5.6 MB RAM)
  ├── open_codex_quota / get_codex_quota  ──► < 1ms RAM/Disk SWR Cache
  ├── quota_status (app-only)             ──► < 0.2ms RAM poll during sync
  └── single-flight background worker (when stale > 60s or manual refresh)
        │  ephemeral stdio JSON-RPC (terminated immediately after 1 RPC)
        ▼
  codex app-server --stdio  ──► account/rateLimits/read
```

### 目录结构 / Repository Layout
```text
antigravity-codex-quota/
├── Cargo.toml                 # Zero-bloat Rust crate (serde + serde_json only)
├── src/
│   ├── main.rs                # CLI args & data-dir resolution
│   ├── mcp.rs                 # Stdio JSON-RPC 2.0 MCP server + embedded UI
│   ├── cache.rs               # RAM + atomic disk SWR cache, cooldown, backoff
│   └── codex.rs               # Ephemeral 1-RPC official codex app-server client
├── ui/
│   ├── app.template.html      # Glanceable HUD source template
│   └── app.html               # Self-contained HTML with @modelcontextprotocol/ext-apps
├── plugin/                    # Antigravity plugin manifest, icon & SKILL.md
├── scripts/build_ui.py        # Re-bundles ui/app.template.html -> ui/app.html
├── install.ps1 / install.sh   # 1-click cross-platform installers
└── .github/workflows/release.yml
```

---

## 🔒 安全性与合规说明 / Security & Compliance FAQ

- **会导致 Antigravity 或 OpenAI 封号吗？**
  - 插件完全遵守 Antigravity 官方 MCP Apps 插件规范，不修改客户端、不触碰 Antigravity 账号或 Google 配额。
  - 配额数据完全通过你本机官方 `codex` CLI 的标准本地接口（`codex app-server`）读取，且带有 60s 缓存、20s 手动冷却、隐藏面板自动暂停和指数退避，不会产生异常高频请求。
- **会上传或泄露我的账号凭据吗？**
  - 不会。本程序零遥测、零外部直连网络请求，本地磁盘缓存文件（`quota_cache.json`）仅保存配额百分比、重置时间戳与套餐名，不包含任何 Token、账号 ID 或邮箱。

---

## 📄 License

[MIT](./LICENSE)
