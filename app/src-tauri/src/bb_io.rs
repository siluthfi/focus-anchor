//! BB I/O: watch the bridge file written by `bb-plugin-focus-anchor`, and call the plugin's
//! `/open` and `/resolve` routes (direct HTTP, or curl over SSH when BB runs on another host).

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use focus_anchor_core::bb::{BBSnapshot, BBStateTracker};
use focus_anchor_core::paths;
use focus_anchor_core::store::is_thread_id;
use serde_json::{json, Value};

struct Endpoint {
    url: String,
    token: String,
    ssh_host: String,
}

fn plugin_endpoint(route: &str) -> Option<Endpoint> {
    let cfg: Value = serde_json::from_str(&std::fs::read_to_string(paths::bb_open_config_path()).ok()?).ok()?;
    let field = |k: &str| cfg.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let token = field("token");
    if token.is_empty() {
        return None;
    }
    let mut base = field("baseUrl").trim_end_matches('/').to_string();
    if base.is_empty() {
        let bridge: Value = serde_json::from_str(&std::fs::read_to_string(paths::bridge_path()).ok()?).ok()?;
        base = bridge.get("loopbackBaseUrl").and_then(Value::as_str).unwrap_or("").trim_end_matches('/').to_string();
    }
    if base.is_empty() {
        return None;
    }
    Some(Endpoint {
        url: format!("{base}/api/v1/plugins/focus-anchor/http/{route}"),
        token,
        ssh_host: field("sshHost"),
    })
}

/// POST JSON to the plugin. The token never lands on a command line: it goes in a header,
/// or through `curl -K -` on stdin for the SSH path.
fn post_plugin(ep: &Endpoint, payload: &Value, timeout: Duration) -> String {
    let body = payload.to_string();
    if ep.ssh_host.is_empty() {
        return ureq::post(&ep.url)
            .timeout(timeout)
            .set("Content-Type", "application/json")
            .set("x-bb-plugin-token", &ep.token)
            .send_string(&body)
            .ok()
            .and_then(|r| r.into_string().ok())
            .unwrap_or_default();
    }
    let escaped = body.replace('\\', "\\\\").replace('"', "\\\"");
    let curl_cfg = format!(
        "url = \"{}\"\nrequest = \"POST\"\nheader = \"Content-Type: application/json\"\nheader = \"x-bb-plugin-token: {}\"\ndata = \"{}\"\n",
        ep.url, ep.token, escaped
    );
    let mut cmd = Command::new("ssh");
    let remote = format!("curl -sS -m {} -K -", timeout.as_secs().max(1));
    cmd.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=4", ep.ssh_host.as_str(), remote.as_str()])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let Ok(mut child) = cmd.spawn() else { return String::new() };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(curl_cfg.as_bytes());
    }
    match child.wait_with_output() {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).to_string(),
        _ => String::new(),
    }
}

/// Ask the BB plugin to open a thread in the active BB client (fire and forget).
pub fn open_bb_thread(thread_id: &str) {
    if !is_thread_id(thread_id) {
        return;
    }
    let Some(ep) = plugin_endpoint("open") else { return };
    let tid = thread_id.to_string();
    std::thread::spawn(move || {
        post_plugin(&ep, &json!({ "threadId": tid }), Duration::from_secs(5));
    });
}

/// Resolve real titles for thread ids via the plugin `/resolve` route, on a worker thread.
pub fn resolve_titles(ids: Vec<String>, on_resolved: impl FnOnce(HashMap<String, String>) + Send + 'static) {
    let clean: Vec<String> = ids.into_iter().map(|s| s.trim().to_string()).filter(|s| is_thread_id(s)).take(50).collect();
    let ep = if clean.is_empty() { None } else { plugin_endpoint("resolve") };
    std::thread::spawn(move || {
        let mut resolved = HashMap::new();
        if let Some(ep) = ep {
            let raw = post_plugin(&ep, &json!({ "threadIds": clean }), Duration::from_secs(6));
            if let Ok(resp) = serde_json::from_str::<Value>(&raw) {
                for item in resp.get("threads").and_then(Value::as_array).into_iter().flatten() {
                    let id = item.get("id").and_then(Value::as_str).unwrap_or("");
                    let title = item.get("title").and_then(Value::as_str).unwrap_or("").trim();
                    if !id.is_empty() && !title.is_empty() && title != id {
                        resolved.insert(id.to_string(), title.to_string());
                    }
                }
            }
        }
        on_resolved(resolved);
    });
}

/// Polls the bridge file once a second and reports a snapshot whenever it changes.
pub struct BridgeWatcher {
    path: PathBuf,
    tracker: BBStateTracker,
    last_mtime: Option<SystemTime>,
}

impl BridgeWatcher {
    pub fn new() -> Self {
        BridgeWatcher { path: paths::bridge_path(), tracker: BBStateTracker::default(), last_mtime: None }
    }

    pub fn poll(&mut self) -> Option<BBSnapshot> {
        let mtime = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok()?;
        if Some(mtime) == self.last_mtime {
            return None;
        }
        let payload: Value = serde_json::from_str(&std::fs::read_to_string(&self.path).ok()?).ok()?;
        if !payload.is_object() {
            return None;
        }
        self.last_mtime = Some(mtime);
        Some(self.tracker.update_from_bridge(&payload))
    }
}
