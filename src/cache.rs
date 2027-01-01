use crate::alerts::{AlertsEnvelope, AlertsManager};
use crate::codex::{self, CreditsInfo, ExtraLimit, QuotaData, WindowQuota};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

pub const FRESH_TTL_SECS: u64 = 60;
pub const DISK_RETENTION_SECS: u64 = 24 * 3600;
pub const MANUAL_COOLDOWN_SECS: u64 = 20;
const BACKOFF_SCHEDULE_SECS: &[u64] = &[30, 60, 180, 600];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaEnvelope {
    pub ok: bool,
    pub pending: bool,
    pub refreshing: bool,
    pub stale: bool,
    pub source: String,
    pub serve_ms: f64,
    pub last_fetch_ms: Option<u64>,
    pub fetched_at: Option<u64>,
    pub codex_version: Option<String>,
    pub plan_type: String,
    pub ordinary_usage_allowed: bool,
    pub spend_control_reached: bool,
    pub rate_limit_reached_type: Option<String>,
    pub primary: Option<WindowQuota>,
    pub secondary: Option<WindowQuota>,
    pub extra_limits: Vec<ExtraLimit>,
    pub credits: CreditsInfo,
    pub reset_credits_count: u64,
    pub cooldown_remaining_secs: u64,
    pub error: Option<String>,
    pub alerts: AlertsEnvelope,
}

struct InnerState {
    cached: Option<QuotaData>,
    cache_source: &'static str,
    in_flight: bool,
    last_attempt_at: u64,
    last_error: Option<String>,
    consecutive_failures: usize,
    backoff_until: u64,
}

pub struct QuotaManager {
    cache_file: PathBuf,
    alerts: Arc<AlertsManager>,
    state: Mutex<InnerState>,
}

impl QuotaManager {
    pub fn new(data_dir: PathBuf, alerts: Arc<AlertsManager>) -> Self {
        let cache_file = data_dir.join("quota_cache.json");
        let loaded = load_disk_cache(&cache_file);
        Self {
            cache_file,
            alerts,
            state: Mutex::new(InnerState {
                cached: loaded,
                cache_source: "disk",
                in_flight: false,
                last_attempt_at: 0,
                last_error: None,
                consecutive_failures: 0,
                backoff_until: 0,
            }),
        }
    }

    /// Instant non-blocking snapshot read (< 1ms).
    /// If cache is missing or stale (> 60s), triggers ONE shared background refresh.
    pub fn open_or_get(self: &Arc<Self>) -> QuotaEnvelope {
        let t0 = Instant::now();
        let now = codex::now_unix();
        let should_refresh = {
            let mut st = self.state.lock().unwrap();
            let needs = match &st.cached {
                None => true,
                Some(d) => now.saturating_sub(d.fetched_at) >= FRESH_TTL_SECS,
            };
            if needs && !st.in_flight && now >= st.backoff_until {
                st.in_flight = true;
                st.last_attempt_at = now;
                true
            } else {
                false
            }
        };

        if should_refresh {
            self.spawn_refresh_worker();
        }

        let alerts_env = self.alerts.snapshot(true);
        self.build_envelope(t0, alerts_env)
    }

    /// Pure RAM status check (< 0.2ms) for frontend polling while `refreshing == true`.
    pub fn status_only(&self) -> QuotaEnvelope {
        let t0 = Instant::now();
        let alerts_env = self.alerts.snapshot(false);
        self.build_envelope(t0, alerts_env)
    }

    /// Manual / scheduled refresh respecting cooldown & single-flight deduplication.
    pub fn request_refresh(self: &Arc<Self>, force_if_errored: bool) -> QuotaEnvelope {
        let t0 = Instant::now();
        let now = codex::now_unix();
        let should_refresh = {
            let mut st = self.state.lock().unwrap();
            let has_error = st.last_error.is_some() || st.cached.is_none();
            let cooldown_ok = match &st.cached {
                None => true,
                Some(d) => now.saturating_sub(d.fetched_at) >= MANUAL_COOLDOWN_SECS,
            };
            let attempt_ok = now.saturating_sub(st.last_attempt_at) >= 5;

            if !st.in_flight && attempt_ok && (cooldown_ok || (force_if_errored && has_error)) {
                st.in_flight = true;
                st.last_attempt_at = now;
                true
            } else {
                false
            }
        };

        if should_refresh {
            self.spawn_refresh_worker();
        }

        let alerts_env = self.alerts.snapshot(true);
        self.build_envelope(t0, alerts_env)
    }

    pub fn build_with_alerts(&self, alerts_env: AlertsEnvelope) -> QuotaEnvelope {
        let t0 = Instant::now();
        self.build_envelope(t0, alerts_env)
    }

    fn spawn_refresh_worker(self: &Arc<Self>) {
        let mgr = Arc::clone(self);
        thread::spawn(move || {
            let res = codex::fetch_live_quota();
            let now = codex::now_unix();
            let mut st = mgr.state.lock().unwrap();
            st.in_flight = false;
            match res {
                Ok(data) => {
                    let _ = save_disk_cache(&mgr.cache_file, &data);
                    mgr.alerts.observe_personal_quota(&data);
                    st.cached = Some(data);
                    st.cache_source = "live";
                    st.last_error = None;
                    st.consecutive_failures = 0;
                    st.backoff_until = 0;
                }
                Err(err) => {
                    let idx = st
                        .consecutive_failures
                        .min(BACKOFF_SCHEDULE_SECS.len() - 1);
                    let wait = BACKOFF_SCHEDULE_SECS[idx];
                    st.consecutive_failures = st.consecutive_failures.saturating_add(1);
                    st.backoff_until = now.saturating_add(wait);
                    st.last_error = Some(err);
                }
            }
        });
    }

    fn build_envelope(&self, t0: Instant, alerts: AlertsEnvelope) -> QuotaEnvelope {
        let now = codex::now_unix();
        let st = self.state.lock().unwrap();
        let serve_ms = ((t0.elapsed().as_secs_f64() * 1000.0) * 100.0).round() / 100.0;

        if let Some(d) = &st.cached {
            let age = now.saturating_sub(d.fetched_at);
            let stale = age >= FRESH_TTL_SECS;
            let cooldown_remaining = MANUAL_COOLDOWN_SECS.saturating_sub(age);
            QuotaEnvelope {
                ok: true,
                pending: false,
                refreshing: st.in_flight,
                stale,
                source: if st.cache_source == "live" && age < 3 {
                    "live".to_string()
                } else if st.cache_source == "disk" {
                    "disk".to_string()
                } else {
                    "ram".to_string()
                },
                serve_ms,
                last_fetch_ms: Some(d.fetch_ms),
                fetched_at: Some(d.fetched_at),
                codex_version: d.codex_version.clone(),
                plan_type: d.plan_type.clone(),
                ordinary_usage_allowed: d.ordinary_usage_allowed,
                spend_control_reached: d.spend_control_reached,
                rate_limit_reached_type: d.rate_limit_reached_type.clone(),
                primary: d.primary.clone(),
                secondary: d.secondary.clone(),
                extra_limits: d.extra_limits.clone(),
                credits: d.credits.clone(),
                reset_credits_count: d.reset_credits_count,
                cooldown_remaining_secs: cooldown_remaining,
                error: st.last_error.clone(),
                alerts,
            }
        } else if st.in_flight {
            QuotaEnvelope {
                ok: true,
                pending: true,
                refreshing: true,
                stale: true,
                source: "pending".to_string(),
                serve_ms,
                last_fetch_ms: None,
                fetched_at: None,
                codex_version: None,
                plan_type: "chatgpt".to_string(),
                ordinary_usage_allowed: true,
                spend_control_reached: false,
                rate_limit_reached_type: None,
                primary: None,
                secondary: None,
                extra_limits: Vec::new(),
                credits: CreditsInfo::default(),
                reset_credits_count: 0,
                cooldown_remaining_secs: 0,
                error: None,
                alerts,
            }
        } else {
            QuotaEnvelope {
                ok: false,
                pending: false,
                refreshing: false,
                stale: true,
                source: "error".to_string(),
                serve_ms,
                last_fetch_ms: None,
                fetched_at: None,
                codex_version: None,
                plan_type: "unknown".to_string(),
                ordinary_usage_allowed: false,
                spend_control_reached: false,
                rate_limit_reached_type: None,
                primary: None,
                secondary: None,
                extra_limits: Vec::new(),
                credits: CreditsInfo::default(),
                reset_credits_count: 0,
                cooldown_remaining_secs: 0,
                error: st
                    .last_error
                    .clone()
                    .or_else(|| Some("暂无缓存数据，请点击刷新".to_string())),
                alerts,
            }
        }
    }
}

fn load_disk_cache(path: &Path) -> Option<QuotaData> {
    let raw = fs::read_to_string(path).ok()?;
    let data: QuotaData = serde_json::from_str(&raw).ok()?;
    let age = codex::now_unix().saturating_sub(data.fetched_at);
    if age <= DISK_RETENTION_SECS {
        Some(data)
    } else {
        None
    }
}

fn save_disk_cache(path: &Path, data: &QuotaData) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let serialized = serde_json::to_string(data).map_err(std::io::Error::other)?;
    fs::write(&tmp, serialized)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }

    // On Windows, rename over an existing file can fail if target exists, so handle cleanly.
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(path);
        fs::rename(&tmp, path)?;
    }
    Ok(())
}

pub fn build_summary_text(env: &QuotaEnvelope) -> String {
    if env.pending {
        return "正在后台同步 Codex 实时额度，面板已打开并将在几秒内自动更新。".to_string();
    }
    if !env.ok {
        return format!(
            "获取 Codex 额度失败：{}",
            env.error.as_deref().unwrap_or("未知错误")
        );
    }

    let mut lines = vec![format!("Codex 订阅：ChatGPT {}", env.plan_type.to_uppercase())];
    if let Some(p) = &env.primary {
        lines.push(format!(
            "{}：剩余 {}%（已用 {}%）",
            p.label, p.remaining_percent, p.used_percent
        ));
    }
    if let Some(s) = &env.secondary {
        lines.push(format!(
            "{}：剩余 {}%（已用 {}%）",
            s.label, s.remaining_percent, s.used_percent
        ));
    }
    if !env.ordinary_usage_allowed {
        lines.push("状态：当前已触发限流".to_string());
    }
    if env.refreshing {
        lines.push("（已秒级返回缓存，后台正在静默刷新最新数据）".to_string());
    }
    lines.join("\n")
}
