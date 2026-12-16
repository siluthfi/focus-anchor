//! BB thread state from the bridge file written by `bb-plugin-focus-anchor`
//! (`~/.cache/focus-anchor-bb.json`), plus the diff tracker that spots finished/errored threads.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BBThread {
    pub id: String,
    pub title: String,
    /// "active" | "idle" | "error"
    pub status: String,
    pub updated_at: String,
}

impl BBThread {
    pub fn new(id: &str, title: &str, status: &str) -> Self {
        BBThread { id: id.into(), title: title.into(), status: status.into(), updated_at: String::new() }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct BBSnapshot {
    pub active: Vec<BBThread>,
    pub newly_finished: Vec<BBThread>,
    pub newly_errored: Vec<BBThread>,
    pub recent_finished: Vec<BBThread>,
    pub recent_threads: Vec<BBThread>,
    pub available: bool,
}

fn value_to_string(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

pub fn parse_entry(entry: &Value, fallback_status: &str) -> Option<BBThread> {
    let obj = entry.as_object()?;
    let id = value_to_string(obj.get("id"));
    if id.is_empty() {
        return None;
    }
    let raw_title = value_to_string(obj.get("title"));
    let title = if raw_title.trim().is_empty() {
        format!("Thread {}", id.chars().take(10).collect::<String>())
    } else {
        raw_title.trim().to_string()
    };
    let status = obj
        .get("status")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_status)
        .to_lowercase();
    Some(BBThread { id, title, status, updated_at: value_to_string(obj.get("updatedAt")) })
}

fn parse_list(payload: &Value, key: &str, fallback: &str) -> Vec<BBThread> {
    payload
        .get(key)
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(|e| parse_entry(e, fallback)).collect())
        .unwrap_or_default()
}

/// Pure state-diff tracker for BB thread transitions (active → idle / error).
#[derive(Debug)]
pub struct BBStateTracker {
    initialized: bool,
    prev_statuses: HashMap<String, String>,
    seen_finished: HashSet<(String, String)>,
    seen_errored: HashSet<(String, String)>,
    recent_finished: Vec<BBThread>,
    max_recent: usize,
}

impl Default for BBStateTracker {
    fn default() -> Self {
        BBStateTracker {
            initialized: false,
            prev_statuses: HashMap::new(),
            seen_finished: HashSet::new(),
            seen_errored: HashSet::new(),
            recent_finished: Vec::new(),
            max_recent: 6,
        }
    }
}

impl BBStateTracker {
    /// Diff a full thread list (status per thread) against the previous call.
    pub fn update(&mut self, threads: &[BBThread]) -> BBSnapshot {
        let active: Vec<BBThread> = threads.iter().filter(|t| t.status == "active").cloned().collect();
        let mut newly_finished = Vec::new();
        let mut newly_errored = Vec::new();
        if self.initialized {
            for t in threads {
                if self.prev_statuses.get(&t.id).map(String::as_str) == Some("active") {
                    if t.status == "idle" {
                        newly_finished.push(t.clone());
                        self.push_recent(t.clone());
                    } else if t.status == "error" {
                        newly_errored.push(t.clone());
                    }
                }
            }
        } else {
            self.initialized = true;
        }
        self.prev_statuses = threads.iter().map(|t| (t.id.clone(), t.status.clone())).collect();
        BBSnapshot {
            active,
            newly_finished,
            newly_errored,
            recent_finished: self.recent_finished.clone(),
            recent_threads: Vec::new(),
            available: true,
        }
    }

    /// Diff the bridge payload (`active`, `recentFinished`, `recentErrored`, `recentThreads`).
    pub fn update_from_bridge(&mut self, payload: &Value) -> BBSnapshot {
        let active = parse_list(payload, "active", "active");
        let finished = parse_list(payload, "recentFinished", "idle");
        let errored = parse_list(payload, "recentErrored", "error");
        let recent_threads = parse_list(payload, "recentThreads", "idle");

        let mut newly_finished = Vec::new();
        let mut newly_errored = Vec::new();
        for item in &finished {
            if self.seen_finished.insert((item.id.clone(), item.updated_at.clone())) && self.initialized {
                newly_finished.push(item.clone());
            }
        }
        for item in &errored {
            if self.seen_errored.insert((item.id.clone(), item.updated_at.clone())) && self.initialized {
                newly_errored.push(item.clone());
            }
        }
        self.initialized = true;
        self.recent_finished = finished.into_iter().take(self.max_recent).collect();
        BBSnapshot {
            active,
            newly_finished,
            newly_errored,
            recent_finished: self.recent_finished.clone(),
            recent_threads,
            available: true,
        }
    }

    fn push_recent(&mut self, thread: BBThread) {
        self.recent_finished.retain(|t| t.id != thread.id);
        self.recent_finished.insert(0, thread);
        self.recent_finished.truncate(self.max_recent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_finished_and_errored_transitions() {
        let mut tr = BBStateTracker::default();
        let s0 = tr.update(&[
            BBThread::new("thr_1", "Advance Security 3.4", "active"),
            BBThread::new("thr_2", "Health Check", "active"),
            BBThread::new("thr_3", "Old Thread", "idle"),
        ]);
        assert_eq!(s0.active.len(), 2);
        assert!(s0.newly_finished.is_empty());
        let s1 = tr.update(&[
            BBThread::new("thr_1", "Advance Security 3.4", "idle"),
            BBThread::new("thr_2", "Health Check", "error"),
            BBThread::new("thr_3", "Old Thread", "idle"),
        ]);
        assert!(s1.active.is_empty());
        assert_eq!(s1.newly_finished.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["thr_1"]);
        assert_eq!(s1.newly_errored.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["thr_2"]);
        assert_eq!(s1.recent_finished.len(), 1);
    }

    #[test]
    fn bridge_payload_only_announces_new_finishes() {
        let mut tr = BBStateTracker::default();
        let first = json!({
            "active": [{"id": "thr_a", "title": "Running", "updatedAt": 1}],
            "recentFinished": [{"id": "thr_b", "title": "Old", "updatedAt": 5}],
            "recentThreads": [{"id": "thr_c", "title": "", "status": "idle"}]
        });
        let s0 = tr.update_from_bridge(&first);
        assert!(s0.newly_finished.is_empty(), "baseline must not alert");
        assert_eq!(s0.recent_threads[0].title, "Thread thr_c");
        let second = json!({
            "active": [],
            "recentFinished": [{"id": "thr_a", "title": "Running", "updatedAt": 9}, {"id": "thr_b", "title": "Old", "updatedAt": 5}]
        });
        let s1 = tr.update_from_bridge(&second);
        assert_eq!(s1.newly_finished.len(), 1);
        assert_eq!(s1.newly_finished[0].id, "thr_a");
        assert_eq!(s1.newly_finished[0].updated_at, "9");
    }
}
