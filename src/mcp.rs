use crate::alerts::AlertsManager;
use crate::cache::{build_summary_text, QuotaManager};
use serde_json::{json, Value};
use std::fs;
use std::io::{self, BufRead, BufWriter, Write};
use std::sync::Arc;

pub const APP_URI: &str = "ui://codex-quota/app.html";
pub const APP_MIME: &str = "text/html;profile=mcp-app";
const EMBEDDED_APP_HTML: &str = include_str!("../ui/app.html");

fn load_app_html() -> String {
    if let Ok(override_path) = std::env::var("CODEX_QUOTA_APP_HTML") {
        if !override_path.is_empty() {
            if let Ok(html) = fs::read_to_string(override_path) {
                return html;
            }
        }
    }
    EMBEDDED_APP_HTML.to_string()
}

pub fn tools_list_value() -> Value {
    json!({
        "tools": [
            {
                "name": "open_codex_quota",
                "title": "Codex 额度",
                "description": "Open the Codex Quota HUD & AI Reset Radar in the side pane or sidebar: displays live 5-hour and 7-day ChatGPT Codex rate limits, pace status, official provider health lights (Codex/Gemini/Claude), and AI Reset Alert bonus reset feed.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                },
                "_meta": {
                    "ui": { "resourceUri": APP_URI },
                    "com.google.antigravity/ui": {
                        "entrypoints": [
                            { "type": "aux_pane", "title": "Codex 额度" },
                            { "type": "global", "title": "Codex 额度" }
                        ]
                    }
                }
            },
            {
                "name": "get_codex_quota",
                "title": "查看 Codex 额度",
                "description": "Fetch current OpenAI Codex 5-hour and 7-day quota usage plus AI Reset Alert radar and render a compact inline visual HUD card inside the conversation.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                },
                "_meta": {
                    "ui": { "resourceUri": APP_URI }
                }
            },
            {
                "name": "refresh_codex_quota",
                "title": "Refresh Codex Quota",
                "description": "Trigger a background live refresh of OpenAI Codex quota with cooldown and single-flight protection.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                },
                "_meta": {
                    "ui": { "visibility": ["app"] }
                }
            },
            {
                "name": "quota_status",
                "title": "Codex Quota Status",
                "description": "Fast RAM-only read of the current cached Codex quota & AI Reset Radar snapshot.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                },
                "_meta": {
                    "ui": { "visibility": ["app"] }
                }
            },
            {
                "name": "refresh_alerts",
                "title": "Refresh Reset Radar",
                "description": "Trigger a background refresh of official provider status pages and AI Reset Alert feed.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                },
                "_meta": {
                    "ui": { "visibility": ["app"] }
                }
            },
            {
                "name": "dismiss_alerts",
                "title": "Dismiss Alerts",
                "description": "Dismiss one or all unread reset alert banners.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" }
                    },
                    "additionalProperties": false
                },
                "_meta": {
                    "ui": { "visibility": ["app"] }
                }
            },
            {
                "name": "set_alert_prefs",
                "title": "Set Alert Preferences",
                "description": "Toggle opt-in native OS notifications for reset events.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "osNotifyEnabled": { "type": "boolean" }
                    },
                    "required": ["osNotifyEnabled"],
                    "additionalProperties": false
                },
                "_meta": {
                    "ui": { "visibility": ["app"] }
                }
            }
        ]
    })
}

pub fn resources_list_value() -> Value {
    json!({
        "resources": [
            {
                "uri": APP_URI,
                "name": "Codex Quota HUD & Reset Radar",
                "description": "Ultra-fast interactive Antigravity MCP App HUD for OpenAI Codex rate limits and AI Reset Alert radar.",
                "mimeType": APP_MIME,
                "_meta": {
                    "ui": { "prefersBorder": false },
                    "com.google.antigravity/ui": { "scrollable": false }
                }
            }
        ]
    })
}

pub fn handle_request(
    req: &Value,
    manager: &Arc<QuotaManager>,
    alerts: &Arc<AlertsManager>,
) -> Option<Value> {
    let req_id = req.get("id")?.clone();
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = req.get("params").unwrap_or(&Value::Null);

    let resp = match method {
        "initialize" => {
            let client_proto = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("2025-06-18");
            json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": client_proto,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "codex-quota",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            })
        }
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": tools_list_value()
        }),
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").unwrap_or(&Value::Null);
            let env = match name {
                "open_codex_quota" | "get_codex_quota" => manager.open_or_get(),
                "refresh_codex_quota" => manager.request_refresh(true),
                "quota_status" => manager.status_only(),
                "refresh_alerts" => {
                    let a = alerts.request_manual_refresh();
                    manager.build_with_alerts(a)
                }
                "dismiss_alerts" => {
                    let id = args.get("id").and_then(|v| v.as_str());
                    let a = alerts.dismiss_alerts(id);
                    manager.build_with_alerts(a)
                }
                "set_alert_prefs" => {
                    let enabled = args
                        .get("osNotifyEnabled")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let a = alerts.set_os_notify(enabled);
                    manager.build_with_alerts(a)
                }
                _ => {
                    return Some(json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": { "code": -32601, "message": format!("Unknown tool: {name}") }
                    }));
                }
            };
            let summary = build_summary_text(&env);
            let structured = serde_json::to_value(&env).unwrap_or(Value::Null);
            json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": [{ "type": "text", "text": summary }],
                    "structuredContent": structured,
                    "isError": false
                }
            })
        }
        "resources/list" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": resources_list_value()
        }),
        "resources/templates/list" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": { "resourceTemplates": [] }
        }),
        "resources/read" => {
            let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            if uri != APP_URI {
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32002, "message": format!("Resource not found: {uri}") }
                })
            } else {
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "contents": [
                            {
                                "uri": APP_URI,
                                "mimeType": APP_MIME,
                                "text": load_app_html(),
                                "_meta": {
                                    "ui": { "prefersBorder": false },
                                    "com.google.antigravity/ui": { "scrollable": false }
                                }
                            }
                        ]
                    }
                })
            }
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32601, "message": format!("Method not found: {method}") }
        }),
    };

    Some(resp)
}

pub fn run_stdio_loop(manager: Arc<QuotaManager>, alerts: Arc<AlertsManager>) {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut writer = BufWriter::new(stdout.lock());

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if let Some(resp) = handle_request(&req, &manager, &alerts) {
            if serde_json::to_writer(&mut writer, &resp).is_err() {
                break;
            }
            if writer.write_all(b"\n").is_err() || writer.flush().is_err() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_valid_mcp_app_metadata() {
        let tools = tools_list_value();
        let arr = tools["tools"].as_array().unwrap();
        assert_eq!(arr.len(), 7);
        assert_eq!(arr[0]["name"], "open_codex_quota");
        assert_eq!(arr[0]["_meta"]["ui"]["resourceUri"], APP_URI);
        for idx in 2..7 {
            assert_eq!(arr[idx]["_meta"]["ui"]["visibility"][0], "app");
        }
    }

    #[test]
    fn reads_embedded_html_resource() {
        let dir = std::env::temp_dir().join("codex-quota-test-v21");
        let alerts = Arc::new(AlertsManager::new(&dir));
        let mgr = Arc::new(QuotaManager::new(dir, Arc::clone(&alerts)));
        let req = json!({"jsonrpc":"2.0","id":7,"method":"resources/read","params":{"uri": APP_URI}});
        let resp = handle_request(&req, &mgr, &alerts).unwrap();
        let content = &resp["result"]["contents"][0];
        assert_eq!(content["mimeType"], APP_MIME);
        let text = content["text"].as_str().unwrap();
        assert!(text.contains("new App("));
        assert!(text.contains("quota_status"));
        assert!(text.contains("refresh_alerts"));
    }
}
