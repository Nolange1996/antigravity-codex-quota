use crate::codex::{now_unix, QuotaData};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const STATUS_TTL_SECS: u64 = 5 * 60;
const GOOGLE_TTL_SECS: u64 = 10 * 60;
const RESET_FEED_TTL_SECS: u64 = 15 * 60;
const MAX_HTTP_BYTES: usize = 512 * 1024;
const CURL_TIMEOUT_SECS: &str = "8";
const ALERT_MANUAL_COOLDOWN_SECS: u64 = 30;
const ALERT_BACKOFF_SECS: &[u64] = &[300, 900, 1800];

const URL_OPENAI_STATUS: &str = "https://status.openai.com/api/v2/summary.json";
const URL_CLAUDE_STATUS: &str = "https://status.claude.com/api/v2/summary.json";
const URL_GOOGLE_INCIDENTS: &str = "https://status.cloud.google.com/incidents.json";
const URL_RESET_CODEX: &str = "https://airesetalert.com/";
const URL_RESET_GEMINI: &str = "https://airesetalert.com/gemini/";
const URL_RESET_CLAUDE: &str = "https://airesetalert.com/claude-code/";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHealth {
    pub id: String,
    pub name: String,
    /// "ok" | "degraded" | "outage" | "unknown"
    pub level: String,
    pub description: String,
    pub incident: Option<String>,
    pub status_url: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetEvent {
    pub id: String,
    /// "codex" | "gemini" | "claude"
    pub provider: String,
    pub provider_label: String,
    pub date_time: String,
    pub title: String,
    pub scope: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnreadAlert {
    pub id: String,
    /// "personal_reset" | "reset_credit" | "public_reset"
    pub kind: String,
    pub provider: String,
    pub title: String,
    pub detail: String,
    pub url: Option<String>,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PersistedAlertsCache {
    openai_status: Option<ProviderHealth>,
    claude_status: Option<ProviderHealth>,
    gemini_status: Option<ProviderHealth>,
    codex_events: Vec<ResetEvent>,
    gemini_events: Vec<ResetEvent>,
    claude_events: Vec<ResetEvent>,
    status_fetched_at: u64,
    google_fetched_at: u64,
    resets_fetched_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PersistedAlertState {
    initialized: bool,
    os_notify_enabled: bool,
    seen_event_ids: Vec<String>,
    last_primary_rem: Option<f64>,
    last_primary_resets_at: Option<u64>,
    last_secondary_rem: Option<f64>,
    last_secondary_resets_at: Option<u64>,
    last_reset_credits_count: Option<u64>,
    unread_alerts: Vec<UnreadAlert>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertsEnvelope {
    pub refreshing: bool,
    pub providers: Vec<ProviderHealth>,
    pub latest_reset: Option<ResetEvent>,
    pub events: Vec<ResetEvent>,
    pub unread_alerts: Vec<UnreadAlert>,
    pub os_notify_enabled: bool,
    pub status_updated_at: u64,
    pub resets_updated_at: u64,
    pub source_url: String,
    pub cooldown_remaining_secs: u64,
    pub last_error: Option<String>,
}

struct InnerAlerts {
    cache: PersistedAlertsCache,
    state: PersistedAlertState,
    in_flight: bool,
    last_manual_at: u64,
    consecutive_failures: usize,
    backoff_until: u64,
    last_error: Option<String>,
}

pub struct AlertsManager {
    cache_file: PathBuf,
    state_file: PathBuf,
    inner: Mutex<InnerAlerts>,
}

impl AlertsManager {
    pub fn new(data_dir: &Path) -> Self {
        let cache_file = data_dir.join("alerts_cache.json");
        let state_file = data_dir.join("alerts_state.json");
        let cache: PersistedAlertsCache = read_json(&cache_file).unwrap_or_default();
        let state: PersistedAlertState = read_json(&state_file).unwrap_or_default();
        Self {
            cache_file,
            state_file,
            inner: Mutex::new(InnerAlerts {
                cache,
                state,
                in_flight: false,
                last_manual_at: 0,
                consecutive_failures: 0,
                backoff_until: 0,
                last_error: None,
            }),
        }
    }

    /// Pure RAM read (< 0.1ms). Optionally schedules a non-blocking background refresh if stale.
    pub fn snapshot(self: &Arc<Self>, trigger_if_stale: bool) -> AlertsEnvelope {
        if trigger_if_stale {
            let now = now_unix();
            let to_fetch = {
                let mut g = self.inner.lock().unwrap();
                if g.in_flight || now < g.backoff_until {
                    None
                } else {
                    let need_status = now.saturating_sub(g.cache.status_fetched_at) >= STATUS_TTL_SECS;
                    let need_google = now.saturating_sub(g.cache.google_fetched_at) >= GOOGLE_TTL_SECS;
                    let need_resets = now.saturating_sub(g.cache.resets_fetched_at) >= RESET_FEED_TTL_SECS;
                    if need_status || need_google || need_resets {
                        g.in_flight = true;
                        Some((need_status, need_google, need_resets))
                    } else {
                        None
                    }
                }
            };
            if let Some((ns, ng, nr)) = to_fetch {
                self.spawn_worker(ns, ng, nr);
            }
        }
        self.build_envelope()
    }

    pub fn request_manual_refresh(self: &Arc<Self>) -> AlertsEnvelope {
        let now = now_unix();
        let should = {
            let mut g = self.inner.lock().unwrap();
            if g.in_flight || now.saturating_sub(g.last_manual_at) < ALERT_MANUAL_COOLDOWN_SECS {
                false
            } else {
                g.in_flight = true;
                g.last_manual_at = now;
                true
            }
        };
        if should {
            self.spawn_worker(true, true, true);
        }
        self.build_envelope()
    }

    pub fn dismiss_alerts(&self, alert_id: Option<&str>) -> AlertsEnvelope {
        {
            let mut g = self.inner.lock().unwrap();
            match alert_id {
                Some(id) if !id.is_empty() => {
                    g.state.unread_alerts.retain(|a| a.id != id);
                }
                _ => {
                    g.state.unread_alerts.clear();
                }
            }
            let _ = write_json_atomic(&self.state_file, &g.state);
        }
        self.build_envelope()
    }

    pub fn set_os_notify(&self, enabled: bool) -> AlertsEnvelope {
        {
            let mut g = self.inner.lock().unwrap();
            g.state.os_notify_enabled = enabled;
            let _ = write_json_atomic(&self.state_file, &g.state);
        }
        if enabled {
            send_os_notification(
                "Codex 额度哨兵",
                "已开启桌面重置提醒：窗口满血、重置卡到账或全网新福利重置时会通知你。",
            );
        }
        self.build_envelope()
    }

    /// Compare consecutive live Codex quota snapshots to detect personal window replenishment
    /// or newly dropped reset credits. First run seeds baseline silently.
    pub fn observe_personal_quota(&self, quota: &QuotaData) {
        let mut to_notify: Vec<(String, String)> = Vec::new();
        {
            let mut g = self.inner.lock().unwrap();
            let p_rem = quota.primary.as_ref().map(|w| w.remaining_percent);
            let p_rst = quota.primary.as_ref().and_then(|w| w.resets_at);
            let s_rem = quota.secondary.as_ref().map(|w| w.remaining_percent);
            let s_rst = quota.secondary.as_ref().and_then(|w| w.resets_at);
            let rc = quota.reset_credits_count;
            let now = now_unix();

            let had_baseline = g.state.last_primary_rem.is_some()
                || g.state.last_secondary_rem.is_some()
                || g.state.last_reset_credits_count.is_some();

            if had_baseline {
                if let (Some(prev), Some(curr)) = (g.state.last_primary_rem, p_rem) {
                    let window_rolled = match (g.state.last_primary_resets_at, p_rst) {
                        (Some(old_r), Some(new_r)) => new_r > old_r + 60,
                        _ => false,
                    };
                    if (curr - prev >= 25.0) || (window_rolled && curr > prev + 5.0) {
                        let alert = UnreadAlert {
                            id: format!("personal-5h-{now}"),
                            kind: "personal_reset".to_string(),
                            provider: "codex".to_string(),
                            title: "Codex 5 小时窗口已回血".to_string(),
                            detail: format!("剩余额度从 {}% 恢复至 {}%", prev, curr),
                            url: Some("https://chatgpt.com/codex/settings/usage".to_string()),
                            created_at: now,
                        };
                        if g.state.os_notify_enabled {
                            to_notify.push((alert.title.clone(), alert.detail.clone()));
                        }
                        push_unread(&mut g.state.unread_alerts, alert);
                    }
                }

                if let (Some(prev), Some(curr)) = (g.state.last_secondary_rem, s_rem) {
                    let window_rolled = match (g.state.last_secondary_resets_at, s_rst) {
                        (Some(old_r), Some(new_r)) => new_r > old_r + 3600,
                        _ => false,
                    };
                    if (curr - prev >= 20.0) || (window_rolled && curr > prev + 5.0) {
                        let alert = UnreadAlert {
                            id: format!("personal-7d-{now}"),
                            kind: "personal_reset".to_string(),
                            provider: "codex".to_string(),
                            title: "Codex 7 天周期已重置".to_string(),
                            detail: format!("周剩余额度从 {}% 恢复至 {}%", prev, curr),
                            url: Some("https://chatgpt.com/codex/settings/usage".to_string()),
                            created_at: now,
                        };
                        if g.state.os_notify_enabled {
                            to_notify.push((alert.title.clone(), alert.detail.clone()));
                        }
                        push_unread(&mut g.state.unread_alerts, alert);
                    }
                }

                if let Some(prev_rc) = g.state.last_reset_credits_count {
                    if rc > prev_rc {
                        let added = rc - prev_rc;
                        let alert = UnreadAlert {
                            id: format!("reset-credit-{rc}-{now}"),
                            kind: "reset_credit".to_string(),
                            provider: "codex".to_string(),
                            title: format!("收到 {added} 张 Codex 重置卡"),
                            detail: format!("当前账号可用重置卡共 {rc} 张"),
                            url: Some("https://chatgpt.com/codex/settings/usage".to_string()),
                            created_at: now,
                        };
                        if g.state.os_notify_enabled {
                            to_notify.push((alert.title.clone(), alert.detail.clone()));
                        }
                        push_unread(&mut g.state.unread_alerts, alert);
                    }
                }
            }

            g.state.last_primary_rem = p_rem;
            g.state.last_primary_resets_at = p_rst;
            g.state.last_secondary_rem = s_rem;
            g.state.last_secondary_resets_at = s_rst;
            g.state.last_reset_credits_count = Some(rc);
            let _ = write_json_atomic(&self.state_file, &g.state);
        }

        for (title, body) in to_notify {
            send_os_notification(&title, &body);
        }
    }

    fn spawn_worker(self: &Arc<Self>, need_status: bool, need_google: bool, need_resets: bool) {
        let mgr = Arc::clone(self);
        thread::spawn(move || {
            // Bounded concurrency: at most 3 parallel curl workers at a time.
            let mut status_openai: Option<Result<ProviderHealth, String>> = None;
            let mut status_claude: Option<Result<ProviderHealth, String>> = None;
            let mut status_gemini: Option<Result<ProviderHealth, String>> = None;

            if need_status || need_google {
                let h_oai = if need_status {
                    Some(thread::spawn(|| {
                        let body = http_get(URL_OPENAI_STATUS)?;
                        parse_statuspage_summary(&body, "codex", "Codex", "https://status.openai.com/")
                    }))
                } else {
                    None
                };
                let h_cld = if need_status {
                    Some(thread::spawn(|| {
                        let body = http_get(URL_CLAUDE_STATUS)?;
                        parse_statuspage_summary(&body, "claude", "Claude", "https://status.claude.com/")
                    }))
                } else {
                    None
                };
                let h_gem = if need_google {
                    Some(thread::spawn(|| {
                        let body = http_get(URL_GOOGLE_INCIDENTS)?;
                        parse_google_cloud_incidents(&body)
                    }))
                } else {
                    None
                };

                if let Some(h) = h_oai {
                    status_openai = Some(h.join().unwrap_or_else(|_| Err("OpenAI status panic".into())));
                }
                if let Some(h) = h_cld {
                    status_claude = Some(h.join().unwrap_or_else(|_| Err("Claude status panic".into())));
                }
                if let Some(h) = h_gem {
                    status_gemini = Some(h.join().unwrap_or_else(|_| Err("Google status panic".into())));
                }
            }

            let mut reset_codex: Option<Result<Vec<ResetEvent>, String>> = None;
            let mut reset_gemini: Option<Result<Vec<ResetEvent>, String>> = None;
            let mut reset_claude: Option<Result<Vec<ResetEvent>, String>> = None;

            if need_resets {
                // Polite stagger across 3 pages on airesetalert.com (max 3 concurrent)
                let h_c = thread::spawn(|| {
                    let body = http_get(URL_RESET_CODEX)?;
                    Ok(parse_airesetalert_html(&body, "codex", "Codex"))
                });
                thread::sleep(Duration::from_millis(120));
                let h_g = thread::spawn(|| {
                    let body = http_get(URL_RESET_GEMINI)?;
                    Ok(parse_airesetalert_html(&body, "gemini", "Gemini/AGY"))
                });
                thread::sleep(Duration::from_millis(120));
                let h_cl = thread::spawn(|| {
                    let body = http_get(URL_RESET_CLAUDE)?;
                    Ok(parse_airesetalert_html(&body, "claude", "Claude"))
                });

                reset_codex = Some(h_c.join().unwrap_or_else(|_| Err("Codex reset feed panic".into())));
                reset_gemini = Some(h_g.join().unwrap_or_else(|_| Err("Gemini reset feed panic".into())));
                reset_claude = Some(h_cl.join().unwrap_or_else(|_| Err("Claude reset feed panic".into())));
            }

            let now = now_unix();
            let mut to_notify: Vec<(String, String)> = Vec::new();
            {
                let mut g = mgr.inner.lock().unwrap();
                g.in_flight = false;
                let mut any_ok = false;
                let mut errors: Vec<String> = Vec::new();

                if let Some(res) = status_openai {
                    match res {
                        Ok(h) => {
                            g.cache.openai_status = Some(h);
                            g.cache.status_fetched_at = now;
                            any_ok = true;
                        }
                        Err(e) => errors.push(format!("OpenAI: {e}")),
                    }
                }
                if let Some(res) = status_claude {
                    match res {
                        Ok(h) => {
                            g.cache.claude_status = Some(h);
                            g.cache.status_fetched_at = now;
                            any_ok = true;
                        }
                        Err(e) => errors.push(format!("Claude: {e}")),
                    }
                }
                if let Some(res) = status_gemini {
                    match res {
                        Ok(h) => {
                            g.cache.gemini_status = Some(h);
                            g.cache.google_fetched_at = now;
                            any_ok = true;
                        }
                        Err(e) => errors.push(format!("Google: {e}")),
                    }
                }

                let mut resets_any_ok = false;
                let mut freshly_fetched: Vec<ResetEvent> = Vec::new();
                if let Some(res) = reset_codex {
                    match res {
                        Ok(ev) if !ev.is_empty() => {
                            freshly_fetched.extend(ev.iter().cloned());
                            g.cache.codex_events = ev;
                            resets_any_ok = true;
                        }
                        Ok(_) => {} // Preserve last-known-good if markup changed
                        Err(e) => errors.push(format!("AI哨兵(Codex): {e}")),
                    }
                }
                if let Some(res) = reset_gemini {
                    match res {
                        Ok(ev) if !ev.is_empty() => {
                            freshly_fetched.extend(ev.iter().cloned());
                            g.cache.gemini_events = ev;
                            resets_any_ok = true;
                        }
                        Ok(_) => {}
                        Err(e) => errors.push(format!("AI哨兵(Gemini): {e}")),
                    }
                }
                if let Some(res) = reset_claude {
                    match res {
                        Ok(ev) if !ev.is_empty() => {
                            freshly_fetched.extend(ev.iter().cloned());
                            g.cache.claude_events = ev;
                            resets_any_ok = true;
                        }
                        Ok(_) => {}
                        Err(e) => errors.push(format!("AI哨兵(Claude): {e}")),
                    }
                }

                if resets_any_ok {
                    g.cache.resets_fetched_at = now;
                    any_ok = true;
                    detect_public_reset_alerts(&mut g.state, &freshly_fetched, now, &mut to_notify);
                    let _ = write_json_atomic(&mgr.state_file, &g.state);
                }

                if any_ok {
                    g.consecutive_failures = 0;
                    g.backoff_until = 0;
                    g.last_error = if errors.is_empty() {
                        None
                    } else {
                        Some(errors.join(" | "))
                    };
                    let _ = write_json_atomic(&mgr.cache_file, &g.cache);
                } else if !errors.is_empty() {
                    let idx = g.consecutive_failures.min(ALERT_BACKOFF_SECS.len() - 1);
                    let wait = ALERT_BACKOFF_SECS[idx];
                    g.consecutive_failures = g.consecutive_failures.saturating_add(1);
                    g.backoff_until = now.saturating_add(wait);
                    g.last_error = Some(errors.join(" | "));
                }
            }

            for (title, body) in to_notify {
                send_os_notification(&title, &body);
            }
        });
    }

    fn build_envelope(&self) -> AlertsEnvelope {
        let now = now_unix();
        let g = self.inner.lock().unwrap();

        let providers = vec![
            g.cache.openai_status.clone().unwrap_or_else(|| unknown_provider("codex", "Codex", "https://status.openai.com/")),
            g.cache.gemini_status.clone().unwrap_or_else(|| unknown_provider("gemini", "Gemini", "https://status.cloud.google.com/")),
            g.cache.claude_status.clone().unwrap_or_else(|| unknown_provider("claude", "Claude", "https://status.claude.com/")),
        ];

        // Interleave / merge recent events with Codex first, then Gemini, then Claude, capped cleanly
        let mut events: Vec<ResetEvent> = Vec::new();
        events.extend(g.cache.codex_events.iter().take(6).cloned());
        events.extend(g.cache.gemini_events.iter().take(6).cloned());
        events.extend(g.cache.claude_events.iter().take(6).cloned());

        let latest_reset = g
            .cache
            .codex_events
            .first()
            .or_else(|| g.cache.gemini_events.first())
            .or_else(|| g.cache.claude_events.first())
            .cloned();

        let cooldown = ALERT_MANUAL_COOLDOWN_SECS.saturating_sub(now.saturating_sub(g.last_manual_at));

        AlertsEnvelope {
            refreshing: g.in_flight,
            providers,
            latest_reset,
            events,
            unread_alerts: g.state.unread_alerts.clone(),
            os_notify_enabled: g.state.os_notify_enabled,
            status_updated_at: g.cache.status_fetched_at.max(g.cache.google_fetched_at),
            resets_updated_at: g.cache.resets_fetched_at,
            source_url: "https://airesetalert.com/".to_string(),
            cooldown_remaining_secs: cooldown,
            last_error: g.last_error.clone(),
        }
    }
}

fn unknown_provider(id: &str, name: &str, url: &str) -> ProviderHealth {
    ProviderHealth {
        id: id.to_string(),
        name: name.to_string(),
        level: "unknown".to_string(),
        description: "待同步状态".to_string(),
        incident: None,
        status_url: url.to_string(),
        updated_at: 0,
    }
}

fn push_unread(list: &mut Vec<UnreadAlert>, alert: UnreadAlert) {
    if list.iter().any(|a| a.id == alert.id) {
        return;
    }
    list.insert(0, alert);
    if list.len() > 8 {
        list.truncate(8);
    }
}

fn detect_public_reset_alerts(
    state: &mut PersistedAlertState,
    fetched: &[ResetEvent],
    now: u64,
    to_notify: &mut Vec<(String, String)>,
) {
    let mut seen: HashSet<String> = state.seen_event_ids.iter().cloned().collect();
    if !state.initialized {
        // First run: seed baseline without flooding notifications
        for ev in fetched {
            seen.insert(ev.id.clone());
        }
        state.seen_event_ids = trim_seen(seen);
        state.initialized = true;
        return;
    }

    let mut newly_seen = Vec::new();
    for ev in fetched {
        if seen.insert(ev.id.clone()) {
            newly_seen.push(ev.clone());
        }
    }

    if !newly_seen.is_empty() {
        state.seen_event_ids = trim_seen(seen);
        for ev in newly_seen.into_iter().take(3) {
            let alert = UnreadAlert {
                id: format!("pub-{}", ev.id),
                kind: "public_reset".to_string(),
                provider: ev.provider.clone(),
                title: format!("{} 福利重置动态", ev.provider_label),
                detail: format!("{} · {} {}", ev.date_time, ev.title, ev.scope).trim().to_string(),
                url: Some(ev.url.clone()),
                created_at: now,
            };
            if state.os_notify_enabled {
                to_notify.push((alert.title.clone(), alert.detail.clone()));
            }
            push_unread(&mut state.unread_alerts, alert);
        }
    }
}

fn trim_seen(set: HashSet<String>) -> Vec<String> {
    let mut dq: VecDeque<String> = set.into_iter().collect();
    while dq.len() > 150 {
        dq.pop_front();
    }
    dq.into_iter().collect()
}

/// Ephemeral HTTP GET via OS-provided `curl` (no shell interpolation, TLS verified, bounded body).
fn http_get(url: &str) -> Result<String, String> {
    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    match run_curl(curl_bin, url, None) {
        Ok(body) => Ok(body),
        Err(first_err) => {
            #[cfg(windows)]
            if std::env::var_os("HTTPS_PROXY").is_none() && std::env::var_os("https_proxy").is_none() {
                if let Some(proxy) = detect_windows_system_proxy() {
                    if let Ok(body) = run_curl(curl_bin, url, Some(&proxy)) {
                        return Ok(body);
                    }
                }
            }
            Err(first_err)
        }
    }
}

fn run_curl(curl_bin: &str, url: &str, proxy: Option<&str>) -> Result<String, String> {
    let mut cmd = Command::new(curl_bin);
    cmd.args([
        "-fsSL",
        "--http1.1",
        "--max-time",
        CURL_TIMEOUT_SECS,
        "--connect-timeout",
        "5",
        "-A",
        concat!("antigravity-codex-quota/", env!("CARGO_PKG_VERSION")),
    ]);
    if let Some(p) = proxy {
        cmd.args(["-x", p]);
    }
    cmd.arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动 {curl_bin}: {e}"))?;

    let mut buf = Vec::with_capacity(16 * 1024);
    if let Some(mut out) = child.stdout.take() {
        let mut limited = out.by_ref().take(MAX_HTTP_BYTES as u64);
        let _ = limited.read_to_end(&mut buf);
    }
    let mut err_buf = String::new();
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut err_buf);
    }
    let status = child
        .wait()
        .map_err(|e| format!("等待 {curl_bin} 失败: {e}"))?;
    if !status.success() {
        let brief = err_buf.trim();
        return Err(if brief.is_empty() {
            format!("HTTP 请求失败 (exit {:?})", status.code())
        } else {
            brief.chars().take(120).collect()
        });
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(windows)]
fn detect_windows_system_proxy() -> Option<String> {
    let mut cmd = Command::new("reg.exe");
    cmd.args([
        "query",
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
        "/v",
        "ProxyEnable",
    ])
    .creation_flags(CREATE_NO_WINDOW);
    let enable_out = cmd.output().ok()?;
    let enable_txt = String::from_utf8_lossy(&enable_out.stdout);
    if !enable_txt.contains("0x1") {
        return None;
    }

    let mut cmd2 = Command::new("reg.exe");
    cmd2.args([
        "query",
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
        "/v",
        "ProxyServer",
    ])
    .creation_flags(CREATE_NO_WINDOW);
    let srv_out = cmd2.output().ok()?;
    let srv_txt = String::from_utf8_lossy(&srv_out.stdout);
    for line in srv_txt.lines() {
        if line.contains("ProxyServer") {
            let val = line.split_whitespace().last()?.trim();
            if val.is_empty() {
                return None;
            }
            if val.starts_with("http://") || val.starts_with("https://") {
                return Some(val.to_string());
            }
            return Some(format!("http://{val}"));
        }
    }
    None
}

pub fn parse_statuspage_summary(
    raw: &str,
    id: &str,
    name: &str,
    status_url: &str,
) -> Result<ProviderHealth, String> {
    let val: Value = serde_json::from_str(raw).map_err(|e| format!("JSON 解析失败: {e}"))?;
    let indicator = val
        .get("status")
        .and_then(|s| s.get("indicator"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let desc = val
        .get("status")
        .and_then(|s| s.get("description"))
        .and_then(|v| v.as_str())
        .unwrap_or("状态未知");

    let mut level = match indicator {
        "none" => "ok",
        "minor" => "degraded",
        "major" | "critical" => "outage",
        _ => "unknown",
    };

    // Check relevant coding components (Codex / Responses / Claude Code)
    let mut component_note: Option<String> = None;
    if let Some(comps) = val.get("components").and_then(|c| c.as_array()) {
        for c in comps {
            let cname = c.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let cstatus = c.get("status").and_then(|v| v.as_str()).unwrap_or("operational");
            let lc = cname.to_lowercase();
            let relevant = lc.contains("codex")
                || lc.contains("responses")
                || lc.contains("claude code")
                || lc.contains("chat completions");
            if relevant && cstatus != "operational" {
                component_note = Some(format!("{cname}: {cstatus}"));
                if cstatus.contains("major") {
                    level = "outage";
                } else if level == "ok" {
                    level = "degraded";
                }
            }
        }
    }

    let active_incident = val
        .get("incidents")
        .and_then(|i| i.as_array())
        .and_then(|arr| arr.first())
        .and_then(|inc| inc.get("name"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or(component_note);

    let localized_desc = match level {
        "ok" => "运行正常".to_string(),
        "degraded" => format!("轻微波动 · {desc}"),
        "outage" => format!("服务异常 · {desc}"),
        _ => desc.to_string(),
    };

    Ok(ProviderHealth {
        id: id.to_string(),
        name: name.to_string(),
        level: level.to_string(),
        description: localized_desc,
        incident: active_incident,
        status_url: status_url.to_string(),
        updated_at: now_unix(),
    })
}

pub fn parse_google_cloud_incidents(raw: &str) -> Result<ProviderHealth, String> {
    let arr: Vec<Value> = serde_json::from_str(raw).map_err(|e| format!("JSON 解析失败: {e}"))?;
    let mut active_ai_incident: Option<(String, String)> = None;

    for inc in &arr {
        let ended = inc
            .get("end")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        if ended {
            continue;
        }
        let desc = inc
            .get("external_desc")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let prod = inc
            .get("service_name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let combined = format!("{prod} {desc}").to_lowercase();
        let is_ai = combined.contains("gemini")
            || combined.contains("vertex")
            || combined.contains("generative")
            || combined.contains("antigravity");
        if is_ai {
            let sev = inc
                .get("severity")
                .and_then(|v| v.as_str())
                .unwrap_or("medium")
                .to_lowercase();
            let lvl = if sev == "high" { "outage" } else { "degraded" };
            active_ai_incident = Some((
                lvl.to_string(),
                if desc.is_empty() {
                    prod.to_string()
                } else {
                    desc.chars().take(100).collect()
                },
            ));
            break;
        }
    }

    let (level, description, incident) = match active_ai_incident {
        Some((lvl, note)) => (
            lvl.clone(),
            if lvl == "outage" {
                "Gemini / Vertex AI 服务异常".to_string()
            } else {
                "Gemini / Vertex AI 存在活跃事件".to_string()
            },
            Some(note),
        ),
        None => (
            "ok".to_string(),
            "Gemini / Cloud AI 运行正常".to_string(),
            None,
        ),
    };

    Ok(ProviderHealth {
        id: "gemini".to_string(),
        name: "Gemini".to_string(),
        level,
        description,
        incident,
        status_url: "https://status.cloud.google.com/".to_string(),
        updated_at: now_unix(),
    })
}

/// Class-independent HTML parser for `https://airesetalert.com/` pages.
/// Scans `<a ... href="/reset/<id>/" ...>...</a>` strictly validating `<id>` characters.
pub fn parse_airesetalert_html(html: &str, provider: &str, provider_label: &str) -> Vec<ResetEvent> {
    let mut results: Vec<ResetEvent> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let bytes = html.as_bytes();
    let mut pos = 0usize;

    while let Some(rel_a) = html[pos..].find("<a") {
        let a_start = pos + rel_a;
        let Some(tag_end_rel) = html[a_start..].find('>') else {
            break;
        };
        let tag_end = a_start + tag_end_rel;
        let open_tag = &html[a_start..=tag_end];

        let Some(close_rel) = html[tag_end + 1..].find("</a>") else {
            break;
        };
        let inner_end = tag_end + 1 + close_rel;
        pos = inner_end + 4;

        let Some(href) = extract_href(open_tag) else {
            continue;
        };
        let Some(reset_id) = extract_valid_reset_id(href) else {
            continue;
        };

        let inner_html = &html[tag_end + 1..inner_end];
        let text = normalize_whitespace(&decode_html_entities(&strip_html_tags(inner_html)));

        // Skip generic "查看这一轮详情 →" CTA links; keep structured timeline items
        if text.is_empty() || text.contains("查看这一轮详情") || text.len() < 8 {
            continue;
        }

        if !seen_ids.insert(reset_id.clone()) {
            continue;
        }

        let (date_time, title, scope) = split_reset_item_text(&text);
        results.push(ResetEvent {
            id: reset_id.clone(),
            provider: provider.to_string(),
            provider_label: provider_label.to_string(),
            date_time,
            title,
            scope,
            url: format!("https://airesetalert.com/reset/{reset_id}/"),
        });

        if results.len() >= 10 {
            break;
        }
        if pos >= bytes.len() {
            break;
        }
    }

    results
}

fn extract_href(tag: &str) -> Option<&str> {
    let idx = tag.find("href=")?;
    let rest = &tag[idx + 5..];
    let quote = rest.as_bytes().first().copied()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let after = &rest[1..];
    let end = after.find(quote as char)?;
    Some(&after[..end])
}

fn extract_valid_reset_id(href: &str) -> Option<String> {
    let rest = href.strip_prefix("/reset/")?;
    let trimmed = rest.trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 80 {
        return None;
    }
    if trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => {
                in_tag = false;
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&middot;", "·")
        .replace("&rsaquo;", "›")
        .replace("&#x27;", "'")
}

fn normalize_whitespace(s: &str) -> String {
    let cleaned = s.trim_end_matches(['›', '>', '→', ' ']);
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn split_reset_item_text(text: &str) -> (String, String, String) {
    // Typical formats:
    // "01-01 09:10 新年 额度重置 · 所有付费用户"
    // "2027 01-01 09:10 新年 额度重置 · 所有付费用户"
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut idx = 0usize;
    let mut date_parts: Vec<&str> = Vec::new();

    if idx < tokens.len() && tokens[idx].len() == 4 && tokens[idx].chars().all(|c| c.is_ascii_digit()) {
        date_parts.push(tokens[idx]);
        idx += 1;
    }
    if idx < tokens.len() && tokens[idx].contains('-') && tokens[idx].len() == 5 {
        date_parts.push(tokens[idx]);
        idx += 1;
    }
    if idx < tokens.len() && tokens[idx].contains(':') && tokens[idx].len() == 5 {
        date_parts.push(tokens[idx]);
        idx += 1;
    }

    let date_time = date_parts.join(" ");
    let remainder = tokens[idx..].join(" ");

    if let Some((left, right)) = remainder.split_once('·') {
        (
            date_time,
            left.trim().to_string(),
            right.trim().to_string(),
        )
    } else {
        (date_time, remainder, String::new())
    }
}

/// Optional native OS toast notification (strictly opt-in, zero shell interpolation of untrusted text).
fn send_os_notification(title: &str, body: &str) {
    let safe_title: String = title.chars().filter(|&c| c != '\r' && c != '\n').take(80).collect();
    let safe_body: String = body.chars().filter(|&c| c != '\r' && c != '\n').take(160).collect();

    thread::spawn(move || {
        #[cfg(windows)]
        {
            // Pass title & body via env vars to PowerShell WinRT Toast so zero string interpolation occurs!
            let ps_script = r#"
try {
  [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
  [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
  $xml = New-Object Windows.Data.Xml.Dom.XmlDocument
  $xml.LoadXml('<toast><visual><binding template="ToastGeneric"><text/><text/></binding></visual></toast>')
  $nodes = $xml.GetElementsByTagName('text')
  $nodes.Item(0).AppendChild($xml.CreateTextNode($env:CQ_TOAST_TITLE)) | Out-Null
  $nodes.Item(1).AppendChild($xml.CreateTextNode($env:CQ_TOAST_BODY)) | Out-Null
  $toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
  $notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe')
  $notifier.Show($toast)
} catch {}
"#;
            let mut cmd = Command::new("powershell.exe");
            cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", ps_script])
                .env("CQ_TOAST_TITLE", &safe_title)
                .env("CQ_TOAST_BODY", &safe_body)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW);
            let _ = cmd.status();
        }

        #[cfg(target_os = "macos")]
        {
            let script = "on run argv\ndisplay notification (item 2 of argv) with title (item 1 of argv)\nend run";
            let _ = Command::new("osascript")
                .args(["-e", script, &safe_title, &safe_body])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let _ = Command::new("notify-send")
                .args(["--app-name=Codex Quota HUD", &safe_title, &safe_body])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    });
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn write_json_atomic<T: Serialize>(path: &Path, val: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let raw = serde_json::to_string(val).map_err(std::io::Error::other)?;
    fs::write(&tmp, raw)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(path);
        fs::rename(&tmp, path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_openai_and_claude_statuspage() {
        let sample = r#"{
            "status": {"indicator": "minor", "description": "Minor Service Outage"},
            "components": [{"name": "Claude Code", "status": "degraded_performance"}],
            "incidents": [{"name": "Elevated latency on Claude Code"}]
        }"#;
        let h = parse_statuspage_summary(sample, "claude", "Claude", "https://status.claude.com/").unwrap();
        assert_eq!(h.level, "degraded");
        assert_eq!(h.incident.as_deref(), Some("Elevated latency on Claude Code"));
    }

    #[test]
    fn filters_google_cloud_ai_incidents() {
        let sample = r#"[
            {"service_name": "Compute Engine", "external_desc": "EU outage", "end": null, "severity": "high"},
            {"service_name": "Vertex AI", "external_desc": "Gemini API elevated errors", "end": "2026-12-30T10:00:00Z", "severity": "high"}
        ]"#;
        let h = parse_google_cloud_incidents(sample).unwrap();
        assert_eq!(h.level, "ok");

        let active = r#"[
            {"service_name": "Vertex AI", "external_desc": "Gemini API latency spike", "end": null, "severity": "medium"}
        ]"#;
        let h2 = parse_google_cloud_incidents(active).unwrap();
        assert_eq!(h2.level, "degraded");
        assert!(h2.incident.unwrap().contains("Gemini"));
    }

    #[test]
    fn parses_airesetalert_html_and_rejects_bad_hrefs() {
        let html = r#"
            <a href="/reset/2138488687654748540/">查看这一轮详情 →</a>
            <a href="/reset/2138488687654748540/" class="row"><span>01-01</span><span>09:10</span><strong>新年</strong> 额度重置 &middot; 所有付费用户 &rsaquo;</a>
            <a href="/reset/../../evil">01-01 09:10 XSS &middot; bad</a>
            <a href="/reset/2137657618319728735/"><span>12-29 05:11</span> Neon/Helium 年底冲刺 额度重置 · 所有用户 ›</a>
        "#;
        let events = parse_airesetalert_html(html, "codex", "Codex");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].id, "2138488687654748540");
        assert_eq!(events[0].date_time, "01-01 09:10");
        assert_eq!(events[0].title, "新年 额度重置");
        assert_eq!(events[0].scope, "所有付费用户");
        assert_eq!(events[0].url, "https://airesetalert.com/reset/2138488687654748540/");
    }

    #[test]
    fn suppresses_first_run_and_notifies_on_new_event() {
        let mut st = PersistedAlertState::default();
        let ev1 = vec![ResetEvent {
            id: "100".into(),
            provider: "codex".into(),
            provider_label: "Codex".into(),
            date_time: "01-01 09:10".into(),
            title: "新年重置".into(),
            scope: "所有付费用户".into(),
            url: "https://airesetalert.com/reset/100/".into(),
        }];
        let mut notify = Vec::new();
        detect_public_reset_alerts(&mut st, &ev1, 1000, &mut notify);
        assert!(st.initialized);
        assert!(st.unread_alerts.is_empty());

        let mut ev2 = ev1.clone();
        ev2.insert(0, ResetEvent {
            id: "200".into(),
            provider: "gemini".into(),
            provider_label: "Gemini/AGY".into(),
            date_time: "01-02 08:00".into(),
            title: "假期加赠重置".into(),
            scope: "所有用户".into(),
            url: "https://airesetalert.com/reset/200/".into(),
        });
        detect_public_reset_alerts(&mut st, &ev2, 2000, &mut notify);
        assert_eq!(st.unread_alerts.len(), 1);
        assert_eq!(st.unread_alerts[0].id, "pub-200");
    }
}
