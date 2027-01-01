---
name: codex-quota
description: >-
  Check live OpenAI Codex (ChatGPT subscription) rate limits, 5-hour and 7-day
  quotas, pace indicators, reset countdowns, official OpenAI/Gemini/Claude
  service health lights, and AI Reset Alert (airesetalert.com) bonus reset
  history via the local official `codex app-server`, or open the interactive
  Codex Quota HUD side panel in Antigravity. Use whenever the user asks about
  Codex quota, remaining usage, rate limits, reset time, bonus resets, or
  provider status.
---

# Codex Quota HUD & AI Reset Radar (`codex-quota`)

This plugin runs an ultra-lightweight native Rust MCP App backed by:
- Local official `codex app-server` (`account/rateLimits/read`) with sub-millisecond SWR cache and zero idle child processes
- Official public Status APIs (OpenAI, Claude, Google Cloud Gemini)
- Public AI Reset Alert (`https://airesetalert.com/`) surprise quota reset & reset-card tracker for Codex, Gemini (Antigravity), and Claude Code

## Tools

- Call **`open_codex_quota`** when the user wants to open or update the persistent side-pane HUD (`aux_pane`) or global sidebar dashboard.
- Call **`get_codex_quota`** when the user asks in chat for a quick inline quota check.

Both tools accept empty arguments `{}` and return immediately from cache while refreshing stale sources asynchronously in the background. Never expose raw credentials or account IDs.
