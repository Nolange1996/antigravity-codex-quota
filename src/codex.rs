use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const RPC_TIMEOUT_SECS: u64 = 15;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowQuota {
    pub label: String,
    pub used_percent: f64,
    pub remaining_percent: f64,
    pub window_duration_mins: Option<u64>,
    pub resets_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtraLimit {
    pub limit_id: String,
    pub limit_name: String,
    pub primary: Option<WindowQuota>,
    pub secondary: Option<WindowQuota>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CreditsInfo {
    pub has_credits: bool,
    pub unlimited: bool,
    pub balance: String,
}

/// Persisted quota snapshot containing ONLY public rate-limit metrics & timestamps.
/// Never stores tokens, account IDs, emails, or credentials.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaData {
    pub fetched_at: u64,
    pub fetch_ms: u64,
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
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn find_codex_binary() -> Option<PathBuf> {
    if let Some(env_bin) = std::env::var_os("CODEX_BIN") {
        let p = PathBuf::from(env_bin);
        if p.is_file() {
            return Some(p);
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        let names: &[&str] = if cfg!(windows) {
            &["codex.exe", "codex.cmd", "codex"]
        } else {
            &["codex"]
        };
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    let mut fallbacks: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let base = PathBuf::from(local);
            fallbacks.push(base.join("Programs").join("codex").join("codex.exe"));
        }
        if let Some(home) = std::env::var_os("USERPROFILE") {
            let h = PathBuf::from(home);
            fallbacks.push(h.join(".local").join("bin").join("codex.exe"));
            fallbacks.push(h.join(".cargo").join("bin").join("codex.exe"));
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let h = PathBuf::from(home);
            fallbacks.push(h.join(".local").join("bin").join("codex"));
            fallbacks.push(h.join(".cargo").join("bin").join("codex"));
        }
        fallbacks.push(PathBuf::from("/opt/homebrew/bin/codex"));
        fallbacks.push(PathBuf::from("/usr/local/bin/codex"));
    }

    fallbacks.into_iter().find(|p| p.is_file())
}

pub fn format_window_label(mins: Option<u64>, fallback: &str) -> String {
    match mins {
        Some(m) if m > 0 && m % (24 * 60) == 0 => {
            let days = m / (24 * 60);
            if days == 7 {
                "7 天周期".to_string()
            } else {
                format!("{days} 天周期")
            }
        }
        Some(m) if m > 0 && m % 60 == 0 => {
            let hours = m / 60;
            format!("{hours} 小时窗口")
        }
        Some(m) if m > 0 => format!("{m} 分钟窗口"),
        _ => fallback.to_string(),
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn normalize_window(val: Option<&Value>, fallback: &str) -> Option<WindowQuota> {
    let obj = val?.as_object()?;
    let used = obj.get("usedPercent").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let used_clamped = round1(used.clamp(0.0, 100.0));
    let remaining = round1((100.0 - used_clamped).clamp(0.0, 100.0));
    let mins = obj.get("windowDurationMins").and_then(|v| v.as_u64());
    let resets_at = obj.get("resetsAt").and_then(|v| v.as_u64());
    Some(WindowQuota {
        label: format_window_label(mins, fallback),
        used_percent: used_clamped,
        remaining_percent: remaining,
        window_duration_mins: mins,
        resets_at,
    })
}

pub fn normalize_rate_limits_response(
    rl_resp: &Value,
    codex_version: Option<String>,
    fetch_ms: u64,
) -> Result<QuotaData, String> {
    if let Some(err) = rl_resp.get("error") {
        let msg = err
            .get("message")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| err.to_string());
        return Err(msg);
    }

    let result = rl_resp
        .get("result")
        .ok_or_else(|| "codex app-server returned empty result".to_string())?;

    let by_id = result.get("rateLimitsByLimitId").and_then(|v| v.as_object());
    let fallback_rl = result.get("rateLimits");

    // Prefer rateLimitsByLimitId["codex"], falling back to top-level rateLimits.
    let main_rl = by_id
        .and_then(|m| m.get("codex"))
        .or(fallback_rl)
        .ok_or_else(|| "No rateLimits field in Codex response".to_string())?;

    let main_id = main_rl
        .get("limitId")
        .and_then(|v| v.as_str())
        .unwrap_or("codex");

    let primary = normalize_window(main_rl.get("primary"), "5 小时窗口");
    let secondary = normalize_window(main_rl.get("secondary"), "7 天周期");

    let mut extra_limits = Vec::new();
    if let Some(map) = by_id {
        for (lid, item) in map {
            if lid == main_id {
                continue;
            }
            let name = item
                .get("limitName")
                .and_then(|v| v.as_str())
                .unwrap_or(lid.as_str())
                .to_string();
            extra_limits.push(ExtraLimit {
                limit_id: lid.clone(),
                limit_name: name,
                primary: normalize_window(item.get("primary"), "主窗口"),
                secondary: normalize_window(item.get("secondary"), "周窗口"),
            });
        }
    }

    let credits_val = main_rl.get("credits");
    let credits = CreditsInfo {
        has_credits: credits_val
            .and_then(|c| c.get("hasCredits"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        unlimited: credits_val
            .and_then(|c| c.get("unlimited"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        balance: credits_val
            .and_then(|c| c.get("balance"))
            .and_then(|v| {
                v.as_str()
                    .map(|s| s.to_string())
                    .or_else(|| v.as_f64().map(|n| format!("{n}")))
            })
            .unwrap_or_else(|| "0".to_string()),
    };

    let reset_credits_count = result
        .get("rateLimitResetCredits")
        .and_then(|c| c.get("availableCount"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    let plan_type = main_rl
        .get("planType")
        .and_then(|v| v.as_str())
        .unwrap_or("chatgpt")
        .to_lowercase();

    Ok(QuotaData {
        fetched_at: now_unix(),
        fetch_ms,
        codex_version,
        plan_type,
        ordinary_usage_allowed: result
            .get("ordinaryUsageAllowed")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        spend_control_reached: main_rl
            .get("spendControlReached")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        rate_limit_reached_type: main_rl
            .get("rateLimitReachedType")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        primary,
        secondary,
        extra_limits,
        credits,
        reset_credits_count,
    })
}

/// Ephemeral 1-RPC fetch via official local `codex app-server --stdio`.
/// Immediately terminates child process once data arrives -> 0 MB idle child RAM.
pub fn fetch_live_quota() -> Result<QuotaData, String> {
    let started = Instant::now();
    let codex_bin = find_codex_binary().ok_or_else(|| {
        "未找到本机 codex CLI，请先安装 OpenAI Codex CLI 并执行 codex 登录 ChatGPT 账号。"
            .to_string()
    })?;

    let mut cmd = Command::new(&codex_bin);
    cmd.args(["app-server", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动 codex app-server: {e}"))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "无法打开 codex app-server stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法打开 codex app-server stdout".to_string())?;

    // Pipeline initialize + initialized + account/rateLimits/read cleanly.
    let (tx, rx) = mpsc::channel::<Result<(Option<String>, Value), String>>();

    let reader_handle = thread::spawn(move || {
        let reader = BufReader::new(stdout);
        let mut codex_version: Option<String> = None;
        for line_res in reader.lines() {
            let line = match line_res {
                Ok(l) => l,
                Err(e) => {
                    let _ = tx.send(Err(format!("读取 codex app-server 输出失败: {e}")));
                    return;
                }
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let msg: Value = match serde_json::from_str(trimmed) {
                Ok(v) => v,
                Err(_) => continue,
            };
            match msg.get("id").and_then(|v| v.as_u64()) {
                Some(1) => {
                    if let Some(ua) = msg
                        .get("result")
                        .and_then(|r| r.get("userAgent"))
                        .and_then(|u| u.as_str())
                    {
                        if let Some((_, rest)) = ua.split_once('/') {
                            codex_version =
                                rest.split_whitespace().next().map(|s| s.to_string());
                        }
                    }
                }
                Some(2) => {
                    let _ = tx.send(Ok((codex_version, msg)));
                    return;
                }
                _ => {}
            }
        }
        let _ = tx.send(Err(
            "codex app-server 提前退出（请确认已运行 codex 登录 ChatGPT 且本机网络可访问 OpenAI）"
                .to_string(),
        ));
    });

    let init_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "clientInfo": { "name": "codex-quota-mcp", "version": env!("CARGO_PKG_VERSION") },
            "capabilities": { "experimentalApi": true }
        }
    });
    let init_notif = serde_json::json!({
        "jsonrpc": "2.0",
        "method": "initialized",
        "params": {}
    });
    let rl_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "account/rateLimits/read",
        "params": {}
    });

    let write_res = (|| -> std::io::Result<()> {
        writeln!(stdin, "{init_req}")?;
        writeln!(stdin, "{init_notif}")?;
        writeln!(stdin, "{rl_req}")?;
        stdin.flush()
    })();

    if let Err(e) = write_res {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("写入 codex app-server 请求失败: {e}"));
    }

    let rpc_result = match rx.recv_timeout(Duration::from_secs(RPC_TIMEOUT_SECS)) {
        Ok(res) => res,
        Err(_) => Err(format!(
            "codex app-server 响应超时 ({RPC_TIMEOUT_SECS}s)，请检查代理或网络状态"
        )),
    };

    // Always terminate & reap child immediately so idle child RAM = 0 MB.
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    let _ = reader_handle.join();

    let (codex_version, rl_resp) = rpc_result?;
    let fetch_ms = started.elapsed().as_millis() as u64;
    normalize_rate_limits_response(&rl_resp, codex_version, fetch_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_official_rate_limits_payload() {
        let sample: Value = serde_json::from_str(
            r#"{
              "id": 2,
              "result": {
                "ordinaryUsageAllowed": true,
                "rateLimits": {
                  "limitId": "codex",
                  "primary": { "usedPercent": 38, "windowDurationMins": 300, "resetsAt": 1798842220 },
                  "secondary": { "usedPercent": 6, "windowDurationMins": 10080, "resetsAt": 1799429020 },
                  "credits": { "hasCredits": false, "unlimited": false, "balance": "0" },
                  "spendControlReached": false,
                  "planType": "plus"
                },
                "rateLimitsByLimitId": {
                  "codex": {
                    "limitId": "codex",
                    "primary": { "usedPercent": 39, "windowDurationMins": 300, "resetsAt": 1798842220 },
                    "secondary": { "usedPercent": 6, "windowDurationMins": 10080, "resetsAt": 1799429020 },
                    "credits": { "hasCredits": false, "unlimited": false, "balance": "0" },
                    "spendControlReached": false,
                    "planType": "plus"
                  },
                  "codex_spark": {
                    "limitId": "codex_spark",
                    "limitName": "Codex Spark",
                    "primary": { "usedPercent": 10, "windowDurationMins": 300, "resetsAt": 1798842220 }
                  }
                },
                "rateLimitResetCredits": { "availableCount": 2 }
              }
            }"#,
        )
        .unwrap();

        let data = normalize_rate_limits_response(&sample, Some("0.180.0".into()), 2100).unwrap();
        assert_eq!(data.plan_type, "plus");
        assert_eq!(data.primary.as_ref().unwrap().remaining_percent, 61.0);
        assert_eq!(data.secondary.as_ref().unwrap().remaining_percent, 94.0);
        assert_eq!(data.extra_limits.len(), 1);
        assert_eq!(data.extra_limits[0].limit_name, "Codex Spark");
        assert_eq!(data.reset_credits_count, 2);
    }
}
