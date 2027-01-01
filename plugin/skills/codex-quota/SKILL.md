---
name: codex-quota
description: >-
  Check live OpenAI Codex (ChatGPT subscription) rate limits, 5-hour and 7-day
  quotas, pace indicators, reset countdowns, and credits via the local official
  `codex app-server`, or open the interactive Codex Quota HUD side panel in
  Antigravity. Use whenever the user asks about their Codex quota, remaining
  usage, rate limits, reset time, or wants to open the Codex quota panel.
---

# Codex Quota HUD (`codex-quota`)

This plugin runs an ultra-lightweight native Rust MCP App backed by the local
official `codex app-server` (`account/rateLimits/read`), with sub-millisecond
SWR caching and zero idle child processes.

## Tools

- Call **`open_codex_quota`** when the user wants to open or update the
  persistent Codex Quota HUD in the side pane (`aux_pane`) or global sidebar.
- Call **`get_codex_quota`** when the user asks in chat for a quick inline
  check of their current Codex quota (e.g. "看下我 Codex 额度", "how much Codex
  quota do I have left?").

Both tools accept empty arguments `{}` and return instantly from RAM/disk cache
while triggering a single-flight background refresh if stale. Never expose raw
tokens or credentials; summarize plan, remaining percentages, pace, and reset
times cleanly.
