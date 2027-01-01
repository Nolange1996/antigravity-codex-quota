mod alerts;
mod cache;
mod codex;
mod mcp;

use std::path::PathBuf;
use std::sync::Arc;

fn parse_data_dir() -> PathBuf {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        if let Some(rest) = args[i].strip_prefix("--data-dir=") {
            if !rest.is_empty() {
                return PathBuf::from(rest);
            }
        } else if args[i] == "--data-dir" && i + 1 < args.len() {
            return PathBuf::from(&args[i + 1]);
        }
        i += 1;
    }

    if let Some(env_dir) = std::env::var_os("CODEX_QUOTA_DATA_DIR") {
        if !env_dir.is_empty() {
            return PathBuf::from(env_dir);
        }
    }

    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("codex-quota-mcp");
    }

    #[cfg(not(windows))]
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("codex-quota-mcp");
        }
    }

    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        return PathBuf::from(home).join(".cache").join("codex-quota-mcp");
    }

    std::env::temp_dir().join("codex-quota-mcp")
}

fn main() {
    let data_dir = parse_data_dir();
    let alerts_mgr = Arc::new(alerts::AlertsManager::new(&data_dir));
    let quota_mgr = Arc::new(cache::QuotaManager::new(data_dir, Arc::clone(&alerts_mgr)));
    mcp::run_stdio_loop(quota_mgr, alerts_mgr);
}
