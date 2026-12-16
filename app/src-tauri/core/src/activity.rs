use serde_json::Value;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Session {
    pub id: String,
    pub source: String,
    pub title: String,
    pub status: String,
    pub action: String,
    pub observed: u64,
}
impl Session {
    pub fn detail(&self) -> String {
        let status = match self.status.as_str() {
            "running" => "Working",
            "waiting" => "Needs input",
            "error" => "Failed",
            "idle" => "Done",
            _ => "Unavailable",
        };
        if self.action.is_empty() {
            status.into()
        } else {
            format!("{status} · {}", self.action)
        }
    }
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn user() -> PathBuf {
    crate::paths::home()
}
pub fn cache_dir() -> PathBuf {
    crate::paths::cache_dir().join("focus-anchor")
}
pub fn short(text: &str, n: usize) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(n)
        .collect()
}
fn tail(path: &Path, limit: u64) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let Ok(meta) = file.metadata() else {
        return String::new();
    };
    let offset = meta.len().saturating_sub(limit);
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return String::new();
    }
    let mut bytes = vec![];
    if file.take(limit).read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if offset > 0 {
        text.split_once('\n')
            .map(|(_, rest)| rest.to_owned())
            .unwrap_or_default()
    } else {
        text
    }
}
fn modified(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}
pub fn bridge_path() -> PathBuf {
    crate::paths::bridge_path()
}
fn read_bb(path: &Path, time: u64) -> Option<Vec<Session>> {
    let Ok(file) = File::open(path) else {
        return None;
    };
    let mut bytes = vec![];
    if file.take(262145).read_to_end(&mut bytes).is_err() || bytes.len() > 262144 {
        return None;
    }
    let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
        return None;
    };
    let observed = v["updatedAt"].as_u64().unwrap_or(0) / 1000;
    let stale = time.saturating_sub(observed) > 90;
    let mut found = HashMap::new();
    let mut changed_at = HashMap::new();
    for (key, fallback) in [
        ("recentThreads", "idle"),
        ("recentFinished", "idle"),
        ("recentErrored", "error"),
        ("active", "active"),
    ] {
        if let Some(entries) = v[key].as_array() {
            for entry in entries.iter().take(100) {
                let Some(id) = entry["id"]
                    .as_str()
                    .filter(|id| id.starts_with("thr_") && id.len() < 200)
                else {
                    continue;
                };
                let status = if stale {
                    "unknown"
                } else {
                    match entry["status"].as_str().unwrap_or(fallback) {
                        "active" | "running" | "working" => "running",
                        "waiting" | "needs_input" => "waiting",
                        "error" => "error",
                        "idle" => "idle",
                        _ => "unknown",
                    }
                };
                changed_at.insert(id.to_owned(), entry["updatedAt"].as_u64().unwrap_or(0));
                found.insert(
                    id.to_owned(),
                    Session {
                        id: id.into(),
                        source: "BB".into(),
                        title: short(entry["title"].as_str().unwrap_or(id), 180),
                        status: status.into(),
                        action: short(entry["lastAction"].as_str().unwrap_or(""), 240),
                        observed,
                    },
                );
            }
        }
    }
    let mut out: Vec<_> = found.into_values().collect();
    out.sort_by(|a, b| {
        changed_at
            .get(&b.id)
            .cmp(&changed_at.get(&a.id))
            .then(a.id.cmp(&b.id))
    });
    Some(out)
}
#[derive(Default)]
pub struct Collector {
    bridge: Vec<Session>,
    codex: HashMap<String, Session>,
}
impl Collector {
    fn bridge(&mut self, path: &Path, time: u64) -> Vec<Session> {
        if let Some(snapshot) = read_bb(path, time) {
            self.bridge = snapshot;
        }
        for session in &mut self.bridge {
            if time.saturating_sub(session.observed) > 90 {
                session.status = "unknown".into();
            }
        }
        self.bridge.clone()
    }
    fn codex(&mut self, mut next: Vec<Session>, time: u64) -> Vec<Session> {
        for session in &mut next {
            if let Some(previous) = self.codex.get(&session.id) {
                if session.status == "unknown" && time.saturating_sub(previous.observed) <= 300 {
                    session.status = previous.status.clone();
                    session.observed = previous.observed;
                    if session.action.is_empty() {
                        session.action = previous.action.clone();
                    }
                }
                if session.title.starts_with("Codex ") {
                    session.title = previous.title.clone();
                }
            }
        }
        self.codex = next.iter().cloned().map(|s| (s.id.clone(), s)).collect();
        next
    }
    pub fn collect(&mut self) -> Vec<Session> {
        collect(self)
    }
}
fn dirs(path: &Path) -> Vec<PathBuf> {
    let mut list = fs::read_dir(path)
        .map(|v| {
            v.flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    list.sort();
    list.reverse();
    list.truncate(2);
    list
}
pub fn codex_status(text: &str) -> (String, String, String) {
    let (mut status, mut title, mut action) = ("unknown".to_owned(), String::new(), String::new());
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v["type"] != "event_msg" {
            continue;
        }
        let p = &v["payload"];
        match p["type"].as_str().unwrap_or("") {
            "task_started" | "turn_started" => {
                status = "running".into();
                action.clear();
            }
            "task_complete" | "task_completed" | "turn_complete" | "turn_completed" => {
                status = "idle".into();
                action = short(p["last_agent_message"].as_str().unwrap_or(""), 240);
            }
            "turn_aborted" => status = "idle".into(),
            "error" => status = "error".into(),
            "user_message" => {
                let message = p["message"].as_str().unwrap_or("");
                if !message.trim_start().starts_with("# AGENTS") {
                    title = short(message, 140);
                }
            }
            "item_started" | "item_completed" if status == "unknown" => status = "running".into(),
            _ => {}
        }
    }
    (status, title, action)
}
pub fn codex(root: &Path, time: u64) -> Vec<Session> {
    let mut paths = vec![];
    for year in dirs(&root.join("sessions")) {
        for month in dirs(&year) {
            for day in dirs(&month) {
                if let Ok(entries) = fs::read_dir(day) {
                    paths.extend(
                        entries
                            .flatten()
                            .map(|e| e.path())
                            .filter(|p| p.extension().is_some_and(|e| e == "jsonl")),
                    );
                }
            }
        }
    }
    paths.sort_by_key(|p| std::cmp::Reverse(modified(p)));
    paths
        .into_iter()
        .take(12)
        .filter_map(|path| {
            let observed = modified(&path);
            if time.saturating_sub(observed) > 86400 {
                return None;
            }
            let id = path.file_stem()?.to_string_lossy();
            let (status, title, action) = codex_status(&tail(&path, 131072));
            let label = id
                .chars()
                .rev()
                .take(8)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>();
            Some(Session {
                id: format!("codex:{id}"),
                source: "Codex".into(),
                title: if title.is_empty() {
                    format!("Codex {label}")
                } else {
                    title
                },
                status: if status == "running" && time.saturating_sub(observed) > 300 {
                    "unknown".into()
                } else {
                    status
                },
                action,
                observed,
            })
        })
        .collect()
}
pub fn claude_events(text: &str, time: u64) -> Vec<Session> {
    let mut found = HashMap::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(id) = v["session_id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() < 200)
        else {
            continue;
        };
        let observed = v["ts"].as_u64().unwrap_or(0) / 1000;
        if time.saturating_sub(observed) > 86400 {
            continue;
        }
        let session = found.entry(id.to_owned()).or_insert_with(|| Session {
            id: format!("claude:{id}"),
            source: "Claude".into(),
            title: format!("Claude {}", short(id, 8)),
            status: "unknown".into(),
            action: String::new(),
            observed,
        });
        session.observed = observed;
        match v["event"].as_str().unwrap_or("") {
            "UserPromptSubmit" => {
                session.title = short(v["prompt"].as_str().unwrap_or("Claude session"), 140);
                session.status = "running".into();
            }
            "SessionStart" => session.status = "idle".into(),
            "PreToolUse" | "PostToolUse" => {
                session.status = "running".into();
                session.action = v["tool_name"].as_str().unwrap_or("").to_owned();
            }
            "Stop" | "SessionEnd" => session.status = "idle".into(),
            "StopFailure" => session.status = "error".into(),
            "Notification" if v["notification_type"] == "permission_prompt" => {
                session.status = "waiting".into();
                session.action = short(v["message"].as_str().unwrap_or("Needs permission"), 240);
            }
            _ => {}
        }
    }
    let mut result: Vec<_> = found.into_values().collect();
    for session in &mut result {
        if session.status == "running" && time.saturating_sub(session.observed) > 300 {
            session.status = "unknown".into();
        }
    }
    result.sort_by(|a, b| b.observed.cmp(&a.observed).then(a.id.cmp(&b.id)));
    result
}
fn collect(collector: &mut Collector) -> Vec<Session> {
    let time = now();
    let mut all = collector.bridge(&bridge_path(), time);
    all.extend(
        collector.codex(
            codex(
                &std::env::var_os("CODEX_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| user().join(".codex")),
                time,
            ),
            time,
        ),
    );
    let log = cache_dir().join("claude-events.jsonl");
    all.extend(claude_events(&tail(&log, 262144), time));
    let external = std::env::var_os("CLAUDE_PET_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| user().join(".claude-pet"))
        .join("events.jsonl");
    let known: std::collections::HashSet<_> = all.iter().map(|s| s.id.clone()).collect();
    all.extend(
        claude_events(&tail(&external, 262144), time)
            .into_iter()
            .filter(|s| !known.contains(&s.id)),
    );
    all.sort_by_key(|session| {
        (
            priority(&session.status),
            match session.source.as_str() {
                "BB" => 0,
                "Codex" => 1,
                "Claude" => 2,
                _ => 3,
            },
        )
    });
    all
}
fn priority(status: &str) -> u8 {
    match status {
        "waiting" => 0,
        "error" => 1,
        "running" => 2,
        "idle" => 3,
        _ => 4,
    }
}
pub fn same_display(left: &[Session], right: &[Session]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(a, b)| {
            a.id == b.id
                && a.source == b.source
                && a.title == b.title
                && a.status == b.status
                && a.action == b.action
        })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codex_does_not_revive_finished_turn_on_token_count() {
        let text=[serde_json::json!({"type":"event_msg","payload":{"type":"task_started"}}),serde_json::json!({"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"Fixed timer"}}),serde_json::json!({"type":"event_msg","payload":{"type":"token_count"}})].iter().map(|v|v.to_string()).collect::<Vec<_>>().join("\n");
        let (status, _, action) = codex_status(&text);
        assert_eq!(status, "idle");
        assert_eq!(action, "Fixed timer");
    }
    #[test]
    fn claude_lifecycle_and_stale_state() {
        let events = [
            serde_json::json!({"session_id":"a","event":"PreToolUse","ts":100000,"tool_name":"Read"}),
            serde_json::json!({"session_id":"a","event":"Stop","ts":101000}),
            serde_json::json!({"session_id":"b","event":"PreToolUse","ts":100000}),
        ]
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");
        let state = claude_events(&events, 500);
        assert_eq!(
            state.iter().find(|s| s.id == "claude:a").unwrap().status,
            "idle"
        );
        assert_eq!(
            state.iter().find(|s| s.id == "claude:b").unwrap().status,
            "unknown"
        );
    }
    #[test]
    fn incomplete_bridge_write_keeps_last_valid_snapshot() {
        let path = std::env::temp_dir().join(format!("achor-bridge-{}.json", std::process::id()));
        fs::write(
            &path,
            r#"{"updatedAt":100000,"active":[{"id":"thr_a","title":"Task"}]}"#,
        )
        .unwrap();
        let mut collector = Collector::default();
        assert_eq!(collector.bridge(&path, 100)[0].status, "running");
        fs::write(&path, "{partial").unwrap();
        assert_eq!(collector.bridge(&path, 101)[0].status, "running");
        assert_eq!(collector.bridge(&path, 200)[0].status, "unknown");
        fs::write(&path, r#"{"updatedAt":201000,"active":[]}"#).unwrap();
        assert!(collector.bridge(&path, 201).is_empty());
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn bridge_accepts_working_and_waiting_statuses() {
        let path = std::env::temp_dir().join(format!("achor-statuses-{}.json", std::process::id()));
        fs::write(&path, r#"{"updatedAt":100000,"active":[{"id":"thr_work","status":"working"},{"id":"thr_input","status":"waiting"}]}"#).unwrap();
        let sessions = read_bb(&path, 100).unwrap();
        assert_eq!(
            sessions.iter().find(|s| s.id == "thr_work").unwrap().status,
            "running"
        );
        assert_eq!(
            sessions
                .iter()
                .find(|s| s.id == "thr_input")
                .unwrap()
                .status,
            "waiting"
        );
        assert!(
            read_bb(&path, 200)
                .unwrap()
                .iter()
                .all(|s| s.status == "unknown")
        );
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn timestamps_do_not_rebuild_identical_cards() {
        let one = Session {
            id: "a".into(),
            source: "Codex".into(),
            title: "Task".into(),
            status: "running".into(),
            action: "Read".into(),
            observed: 1,
        };
        let mut two = one.clone();
        two.observed = 99;
        assert!(same_display(
            std::slice::from_ref(&one),
            std::slice::from_ref(&two)
        ));
        two.status = "idle".into();
        assert!(!same_display(&[one], &[two]));
    }
}
