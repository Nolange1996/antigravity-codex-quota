# Antigravity Codex Quota HUD & AI 哨兵 (`codex-quota`)

**一个超轻量、原生 Rust 编写的 Antigravity MCP App 插件，让你在聊天侧边栏里一眼看清 OpenAI Codex（ChatGPT Plus / Pro / Team）的实时 5 小时与 7 天配额、消耗节奏、三大平台官方服务状态灯，以及 [AI 哨兵 (airesetalert.com)](https://airesetalert.com/) 惊喜额度重置与重置卡动态。**

An ultra-lightweight native Rust [Antigravity MCP App](https://antigravity.google/blog/mcp-apps-in-antigravity/) plugin that combines:
- Live **OpenAI Codex** 5-hour & 7-day quota gauges with real-time window pace markers and reset countdowns
- Live **official status health dots** for **Codex (OpenAI)**, **Gemini (Google Cloud)**, and **Claude (Anthropic)**
- Integrated **AI Reset Radar** powered by public [AI Reset Alert (`airesetalert.com`)](https://airesetalert.com/) feeds for Codex, Gemini/Antigravity, and Claude Code surprise resets & reset-card drops, plus opt-in desktop reset notifications.

---

## ✨ 特性亮点 / Highlights

- **一眼直觉式侧边栏 HUD**：专为 ~300px 窄侧边栏打磨，免滚动同屏展示 `5 小时窗口` 与 `7 天周期` 剩余百分比、每秒跳动的重置倒计时，以及**双层时间基准进度条**（白线 = 窗口剩余时间比例，彩条在刻度右侧 = `● 节奏充裕`，左侧 = `▲ 偏快` / `● 消耗过快`）。
- **内置 AI 重置哨兵（Reset Radar）**：
  - 紧贴配额卡片下方提供 **Codex / Gemini / Claude** 三大平台实时状态灯（直连官方公开 Status API，5–10 分钟独立缓存）。
  - 折叠式 **重置哨兵** 面板聚合 [AI 哨兵 (`airesetalert.com`)](https://airesetalert.com/) 的 Codex、Gemini/Antigravity、Claude Code 惊喜重置与重置卡历史，支持按平台筛选并一键跳转原详情页。
  - **智能重置检测 & 可选桌面通知**：首次运行静默建基线不打扰，后续检测到「个人 5h/7d 窗口回血」「新重置卡到账」或「全网新福利重置公告」时在 HUD 顶部展示可关闭提醒横幅，并支持手动开启系统原生桌面弹窗通知（Windows Toast / macOS / Linux）。
- **百倍级极速响应 + 极低资源占用**：
  - 原生 Rust 单文件二进制（**776 KB**，含完整内嵌 `@modelcontextprotocol/ext-apps` SDK 与 HTML），零第三方 HTTP/TLS 依赖，无需 Node.js 或 Python。
  - **内存 + 原子磁盘 SWR 缓存**：打开面板 **`0.09 ms`** 秒开，缓存过期时后台单飞静默刷新。
  - **用完即毁的瞬时子进程**：`codex app-server` 与状态源 `curl` 均按需瞬时运行并立即回收，空闲常驻内存仅 **~5.6 MB**，空闲 CPU **~0%**。
- **100% 合规、安全、零凭据缓存**：
  - 严格基于 Antigravity 官方 MCP Apps 插件规范 + 本地官方 `codex app-server --stdio` + 公开只读状态源。
  - 不读取浏览器 Cookie、不保存任何 Token/邮箱/账号 ID、不探测任何未公开内部接口。

---

## 📊 实测性能对比 / Benchmarks

| 指标 / Metric | v1.0 (Python + 常驻子进程) | v2.1 (Rust + SWR + AI 哨兵) | 提升 |
| :--- | ---: | ---: | ---: |
| 打开面板响应（缓存命中） | `9,970 ms` | **`0.09 ms`**（冷开非阻塞 `0.16 ms`） | **>100,000×** |
| 实机冷拉后台全量刷新 | `9,970 ms`（3 串行 RPC） | **`~3.2 s`**（Codex 1 RPC） / **`~4.5 s`**（含 6 路状态+哨兵并行） | **~3.1×** |
| 空闲常驻内存 | `~85 MB`（`60 MB` 子进程 + `25 MB` Python） | **`~5.6 MB`**（子进程常驻 `0 MB`） | **~15× 更省内存** |
| 产物大小 | Python 环境 + 多文件 | **`776 KB`** 单文件（含内嵌 UI） | 零运行时依赖 |

---

## 🚀 快速安装 / Quick Install

### 前置条件 / Prerequisites
1. 已安装 **Antigravity**。
2. 已安装官方 **OpenAI Codex CLI** 并通过 `codex` 登录 ChatGPT 账号（验证：`codex login status` 显示 `Logged in using ChatGPT`）。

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
3. **聊天内嵌卡片**：在任意对话里直接问“查看我的 Codex 额度”或“看看有没有新的 AI 重置提醒”。

---

## 🏗️ 架构设计 / Architecture

```text
Antigravity UI (Side Pane / Sidebar / Chat)
        │  MCP Apps (postMessage JSON-RPC + ui://codex-quota/app.html)
        ▼
codex-quota-mcp (Native Rust, ~776 KB, ~5.6 MB RAM)
  ├── open_codex_quota / get_codex_quota  ──► < 0.2ms RAM/Disk SWR Cache
  ├── quota_status (app-only)             ──► < 0.1ms RAM poll during sync
  ├── quota worker (TTL 60s, cooldown 20s)
  │     └── ephemeral `codex app-server --stdio` ──► account/rateLimits/read
  └── alerts worker (TTL 5-15m, max 3 concurrent, ephemeral OS curl)
        ├── status.openai.com/api/v2/summary.json
        ├── status.claude.com/api/v2/summary.json
        ├── status.cloud.google.com/incidents.json
        └── airesetalert.com (Codex / Gemini / Claude Code reset feeds)
```

---

## 🙏 鸣谢 / Credits & Attribution
- 惊喜额度重置与重置卡历史情报来源：[AI 哨兵 (airesetalert.com)](https://airesetalert.com/)
- 官方服务状态源：[OpenAI Status](https://status.openai.com/) · [Anthropic Status](https://status.claude.com/) · [Google Cloud Status](https://status.cloud.google.com/)

## 📄 License

[MIT](./LICENSE)
