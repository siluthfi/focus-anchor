//! App controller: owns the store, guard, timebox and BB state. Mirrors the Python
//! `FocusAnchorApp`, but every side effect that touches windows is returned as an `Effect`
//! and executed after the state lock is released, so the event loop can never deadlock on it.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use focus_anchor_core::bb::{BBSnapshot, BBThread};
use focus_anchor_core::i18n::{set_language, tr};
use focus_anchor_core::{
    DetourGuard, GuardConfig, GuardState, Store, Subtask, Task, TaskThreadLink,
};
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

use crate::{bb_io, winsys};

pub enum Effect {
    /// Open (or re-open) a window: kind + query params.
    Open(&'static str, Vec<(&'static str, String)>),
    Close(&'static str),
    Activate(i64),
    Pet(Value),
    OpenBb(String),
    Resolve(Vec<String>),
    PetVisible(bool),
    Hotkey(String),
    Autostart(bool),
    LanguageChanged,
}

#[derive(Serialize, Clone)]
pub struct HudView {
    pub task: Option<Task>,
    pub progress_task: Option<Task>,
    pub depth: i64,
    pub subtasks: Vec<Subtask>,
    pub links: Vec<TaskThreadLink>,
    pub timer: String,
    pub focus_timer: String,
    pub guard_status: String,
    /// "running" | "paused" | "chat" | "fun"
    pub tone: String,
    pub progress: f64,
    pub banner: String,
    pub focus_running: bool,
    pub companion_mode: String,
    pub pet_animation: focus_anchor_core::pet_motion::State,
    pub can_return: bool,
    pub compact: bool,
    pub pet_visible: bool,
}

#[derive(Serialize, Clone, PartialEq)]
pub struct PetCard {
    pub key: String,
    /// "running" | "done" | "error" | "info"
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub dismissible: bool,
    pub opens_bb: bool,
    pub thread_id: Option<String>,
}

pub fn fmt_mmss(seconds: i64) -> String {
    let s = seconds.max(0);
    format!("{:02}:{:02}", s / 60, s % 60)
}

fn clip(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

pub struct Inner {
    pub store: Store,
    pub guard: DetourGuard,
    pub focus_running: bool,
    pub timebox_remaining: f64,
    last_tick: Instant,
    started: Instant,
    banner: String,
    banner_until: Option<Instant>,
    pub bb: BBSnapshot,
    resolving: bool,
    detour: Option<(String, String)>,
    monitor_readable: bool,
    pub compact: bool,
    pub pet_visible: bool,
    pet_state: String,
    running_cards: Vec<PetCard>,
    pending_pos: HashMap<&'static str, (f64, f64, Instant)>,
}

impl Inner {
    fn new(store: Store) -> Self {
        set_language(&store.get_setting("language"));
        let guard = DetourGuard::new(guard_config(&store));
        let compact = store.get_setting("hud_compact") == "1";
        let mut inner = Inner {
            store,
            guard,
            focus_running: false,
            timebox_remaining: 0.0,
            last_tick: Instant::now(),
            started: Instant::now(),
            banner: String::new(),
            banner_until: None,
            bb: BBSnapshot::default(),
            resolving: false,
            detour: None,
            monitor_readable: false,
            compact,
            pet_visible: false,
            pet_state: "idle".into(),
            running_cards: Vec::new(),
            pending_pos: HashMap::new(),
        };
        inner.timebox_remaining = inner.timebox_seconds() as f64;
        inner
    }

    pub fn progress_task(&self) -> Option<Task> {
        let value = self.store.get_setting("task_in_progress");
        let task = value
            .parse::<i64>()
            .ok()
            .and_then(|id| self.store.get_task(id).ok().flatten())
            .filter(|task| task.bucket == "today");
        if task.is_none() && !value.is_empty() {
            let _ = self.store.set_setting("task_in_progress", "");
        }
        task
    }
    pub fn set_progress(&mut self, id: Option<i64>) -> Result<(), String> {
        if self.store.get_setting("companion_mode") != "tasks" {
            return Err("In progress markers belong to Task list mode".into());
        }
        if let Some(id) = id {
            let task = self
                .store
                .get_task(id)
                .map_err(|e| e.to_string())?
                .ok_or("Task not found")?;
            if task.bucket == "done" {
                return Err("Reopen the task first".into());
            }
            if task.bucket != "today" {
                self.store
                    .move_bucket(id, "today", false)
                    .map_err(|e| e.to_string())?;
            }
            self.store
                .set_setting("task_in_progress", &id.to_string())
                .map_err(|e| e.to_string())
        } else {
            self.store
                .set_setting("task_in_progress", "")
                .map_err(|e| e.to_string())
        }
    }

    pub fn now_secs(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub fn timebox_seconds(&self) -> i64 {
        self.store.get_int_setting("timebox_minutes", 25) * 60
    }

    pub fn flash(&mut self, message: String, seconds: f64) {
        self.banner = message;
        self.banner_until = Some(Instant::now() + Duration::from_secs_f64(seconds));
    }

    fn active(&self) -> Option<Task> {
        self.store.get_active_task().ok().flatten()
    }

    pub fn resolve_return_window(&self, active: Option<&Task>) -> Option<i64> {
        active
            .and_then(|t| t.last_work_window_id)
            .filter(|id| *id != 0)
            .or_else(|| self.guard.last_work_window.as_ref().map(|w| w.window_id))
    }

    pub fn hud_view(&mut self) -> HudView {
        let task = self.active();
        let (subtasks, links) = match &task {
            Some(t) => (
                self.store.list_subtasks(t.id).unwrap_or_default(),
                self.store.list_task_threads(t.id).unwrap_or_default(),
            ),
            None => (Vec::new(), Vec::new()),
        };
        let total = (self.timebox_seconds()).max(60) as f64;
        let remaining = self.timebox_remaining.max(0.0);
        let (timer, tone) = match &self.detour {
            Some((label, kind)) => (
                label.clone(),
                if kind == "entertainment" {
                    "fun"
                } else {
                    "chat"
                }
                .to_string(),
            ),
            None => (
                fmt_mmss(remaining.round() as i64),
                if self.focus_running {
                    "running"
                } else {
                    "paused"
                }
                .to_string(),
            ),
        };
        if self
            .banner_until
            .map(|u| Instant::now() >= u)
            .unwrap_or(true)
        {
            self.banner.clear();
            self.banner_until = None;
        }
        HudView {
            focus_timer: fmt_mmss(remaining.round() as i64),
            guard_status: if self.store.get_setting("guard_enabled") != "1" {
                "Guard off".into()
            } else if !self.focus_running {
                "Guard paused".into()
            } else if !self.monitor_readable {
                "Cannot read active window".into()
            } else {
                self.detour
                    .as_ref()
                    .map(|(status, _)| status.clone())
                    .unwrap_or_else(|| "Guard active".into())
            },
            progress_task: self.progress_task(),
            companion_mode: self.store.get_setting("companion_mode"),
            pet_animation: focus_anchor_core::pet_motion::State::Idle,
            can_return: self.resolve_return_window(task.as_ref()).is_some(),
            depth: self.store.interrupt_stack_depth().unwrap_or(0),
            task,
            subtasks,
            links,
            timer,
            tone,
            progress: ((total - remaining) / total).clamp(0.0, 1.0),
            banner: self.banner.clone(),
            focus_running: self.focus_running,
            compact: self.compact,
            pet_visible: self.pet_visible,
        }
    }

    // ------------------------------------------------------------------ pet

    fn sync_pet(&mut self, detour_category: &str, fx: &mut Vec<Effect>) {
        let state = match detour_category {
            "entertainment" => "failed",
            "chat" => "waiting",
            _ if !self.bb.active.is_empty() || self.focus_running => "running",
            _ => "idle",
        };
        if state != self.pet_state {
            self.pet_state = state.to_string();
            fx.push(Effect::Pet(json!({ "type": "state", "state": state })));
        }
    }

    pub fn pet_status_summary(&self) -> String {
        let mut lines = Vec::new();
        if self.bb.active.is_empty() {
            lines.push(tr("pet.bb_none", &[]));
        } else {
            lines.push(tr(
                "pet.bb_running",
                &[("n", &self.bb.active.len().to_string())],
            ));
            lines.extend(self.bb.active.iter().take(3).map(|t| clip(&t.title, 44)));
        }
        if let Some(t) = self.active() {
            lines.push(tr("pet.focus", &[("title", &clip(&t.title, 44))]));
        }
        lines.join("\n")
    }

    fn pet_reaction(
        &self,
        state: &str,
        message: String,
        duration: f64,
        bubble: f64,
        style: &str,
    ) -> Effect {
        Effect::Pet(json!({
            "type": "reaction", "state": state, "message": message,
            "duration": duration, "bubble": bubble, "style": style
        }))
    }

    pub fn pet_init(&self) -> Value {
        json!({ "state": self.pet_state, "running": self.running_cards })
    }

    // ------------------------------------------------------------------ core actions

    pub fn toggle_focus(&mut self, fx: &mut Vec<Effect>) {
        if self.store.get_setting("companion_mode") == "tasks" {
            return;
        }
        if !self.focus_running {
            if self.active().is_none() {
                fx.push(Effect::Open("capture", vec![]));
                return;
            }
            if self.timebox_remaining <= 0.0 {
                self.timebox_remaining = self.timebox_seconds() as f64;
            }
            self.focus_running = true;
            self.last_tick = Instant::now();
        } else {
            self.focus_running = false;
        }
        self.guard.reset_detour();
        self.detour = None;
        self.sync_pet("", fx);
    }

    fn after_complete(
        &mut self,
        done: Option<Task>,
        resumed: Option<Task>,
        title: &str,
        fx: &mut Vec<Effect>,
    ) {
        self.timebox_remaining = self.timebox_seconds() as f64;
        self.guard.reset_detour();
        self.detour = None;
        if let Some(r) = &resumed {
            self.flash(tr("banner.done_resume", &[("title", &r.title)]), 7.0);
            if self.store.get_setting("companion_mode") != "tasks" {
                if let Some(win) = r.last_work_window_id {
                    fx.push(Effect::Activate(win));
                }
            }
        } else if let Some(next) = self.active() {
            self.flash(tr("banner.done_next", &[("title", &next.title)]), 5.0);
        } else {
            self.focus_running = false;
            self.flash(tr("banner.all_done", &[]), 6.0);
        }
        if self.pet_visible {
            fx.push(self.pet_reaction(
                "jumping",
                tr("pet.task_done", &[("title", &clip(title, 42))]),
                4.0,
                6.0,
                "done",
            ));
        }
        self.sync_pet("", fx);
        if let Some(d) = done {
            fx.push(Effect::Open(
                "notes",
                vec![("task_id", d.id.to_string()), ("just", "1".into())],
            ));
        }
    }

    pub fn complete_active(&mut self, fx: &mut Vec<Effect>) {
        let Some(active) = self.active() else { return };
        if let Ok((done, resumed)) = self.store.complete_task(active.id) {
            self.after_complete(done, resumed, &active.title, fx);
        }
    }

    pub fn complete_task(&mut self, id: i64, fx: &mut Vec<Effect>) {
        if self.active().map(|t| t.id) == Some(id) {
            self.complete_active(fx);
            return;
        }
        let task = self.store.get_task(id).ok().flatten();
        if let (Ok((Some(done), _)), Some(task)) = (self.store.complete_task(id), task) {
            if self.pet_visible {
                fx.push(self.pet_reaction(
                    "jumping",
                    tr("pet.task_done", &[("title", &clip(&task.title, 42))]),
                    4.0,
                    6.0,
                    "done",
                ));
            }
            fx.push(Effect::Open(
                "notes",
                vec![("task_id", done.id.to_string()), ("just", "1".into())],
            ));
        }
    }

    pub fn return_to_work(&mut self, fx: &mut Vec<Effect>) {
        let active = self.active();
        let win = self.resolve_return_window(active.as_ref());
        fx.push(Effect::Close("overlay"));
        self.guard.reset_detour();
        self.detour = None;
        match win {
            Some(id) if winsys::activate_window(id) => self.flash(tr("banner.returned", &[]), 3.0),
            _ => self.flash(tr("banner.no_work_window", &[]), 3.0),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn capture_task(
        &mut self,
        title: &str,
        kind: &str,
        next_step: &str,
        due_time: &str,
        description: &str,
        as_sela: bool,
        to_inbox: bool,
        date: &str,
        images: &[focus_anchor_core::attachments::TaskImage],
    ) -> Result<(), String> {
        focus_anchor_core::calendar::validate_date(date).map_err(|e| e.to_string())?;
        focus_anchor_core::attachments::validate(images)?;
        if as_sela && self.store.get_setting("companion_mode") != "tasks" {
            let (new_t, prev) = self
                .store
                .with_images(images, |store| {
                    let pair = store.interrupt_with_new_task_on(
                        title,
                        kind,
                        next_step,
                        due_time,
                        description,
                        date,
                    )?;
                    Ok((pair.0.id, pair))
                })
                .map_err(|e| e.to_string())?;
            self.timebox_remaining = self.timebox_seconds() as f64;
            self.focus_running = true;
            self.last_tick = Instant::now();
            self.guard.reset_detour();
            self.detour = None;
            let msg = match prev {
                Some(p) => tr(
                    "banner.sela_active",
                    &[("new", &new_t.title), ("prev", &p.title)],
                ),
                None => tr("banner.started", &[("title", &new_t.title)]),
            };
            self.flash(msg, 5.0);
        } else {
            let bucket = if to_inbox { "inbox" } else { "today" };
            let t = self
                .store
                .with_images(images, |store| {
                    let task = store.add_task_on(
                        title,
                        kind,
                        next_step,
                        bucket,
                        due_time,
                        false,
                        description,
                        date,
                    )?;
                    Ok((task.id, task))
                })
                .map_err(|e| e.to_string())?;
            let key = if t.bucket == "inbox" {
                "banner.added_inbox"
            } else {
                "banner.added_today"
            };
            self.flash(tr(key, &[("title", &t.title)]), 4.0);
        }
        Ok(())
    }

    pub fn focus_task(&mut self, id: i64) -> Result<(), String> {
        let previous = self.active().map(|task| task.id);
        self.store
            .bring_to_top(id)
            .map_err(|error| error.to_string())?;
        if previous != Some(id) {
            self.focus_running = false;
            self.timebox_remaining = self.timebox_seconds() as f64;
            self.last_tick = Instant::now();
            self.guard.reset_detour();
            self.detour = None;
        }
        Ok(())
    }

    pub fn extend_timebox(&mut self, task_id: i64, breadcrumb: &str) {
        if !breadcrumb.trim().is_empty() {
            let _ = self
                .store
                .update_task(task_id, None, None, Some(breadcrumb), None, None);
        }
        self.timebox_remaining = 15.0 * 60.0;
        self.focus_running = true;
        self.last_tick = Instant::now();
    }

    pub fn rotate_task(&mut self, breadcrumb: &str) {
        let next = self.store.rotate_active_down(breadcrumb).ok().flatten();
        self.timebox_remaining = self.timebox_seconds() as f64;
        self.focus_running = true;
        self.last_tick = Instant::now();
        if let Some(n) = next {
            self.flash(tr("banner.rotated", &[("title", &n.title)]), 4.0);
        }
    }

    pub fn snooze(&mut self) {
        let now = self.now_secs();
        self.guard.snooze(now, 120);
    }

    pub fn queue_position(&mut self, key: &'static str, x: f64, y: f64) {
        self.pending_pos.insert(key, (x, y, Instant::now()));
    }

    // ------------------------------------------------------------------ tick

    pub fn tick(&mut self, fx: &mut Vec<Effect>) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64();
        self.last_tick = now;

        // Flush window positions once the drag has settled.
        let settled: Vec<&'static str> = self
            .pending_pos
            .iter()
            .filter(|(_, (_, _, at))| now.duration_since(*at) > Duration::from_millis(800))
            .map(|(k, _)| *k)
            .collect();
        for key in settled {
            if let Some((x, y, _)) = self.pending_pos.remove(key) {
                let _ = self
                    .store
                    .set_setting(key, &format!("{},{}", x.round() as i64, y.round() as i64));
            }
        }

        if self.focus_running {
            self.timebox_remaining = (self.timebox_remaining - dt).max(0.0);
            if self.timebox_remaining <= 0.0 {
                self.focus_running = false;
                self.guard.reset_detour();
                self.detour = None;
                if self.active().is_some() {
                    fx.push(Effect::Open("timebox", vec![]));
                }
                self.sync_pet("", fx);
                return;
            }
        }

        let window = winsys::get_active_window();
        self.monitor_readable = window.is_some();
        let is_own = window
            .as_ref()
            .map(|w| w.pid == std::process::id())
            .unwrap_or(false);
        let secs = self.now_secs();
        let result = self.guard.tick(secs, window, is_own, self.focus_running);
        match result.state {
            GuardState::Work => {
                if let (Some(task), Some(win)) = (self.active(), result.window.as_ref()) {
                    if task.last_work_window_id != Some(win.window_id) {
                        let _ = self
                            .store
                            .set_task_work_window(task.id, win.window_id, &win.title);
                    }
                }
                self.detour = None;
                fx.push(Effect::Close("overlay"));
                self.sync_pet("", fx);
            }
            GuardState::Detour => {
                let tag = if result.category == "chat" {
                    tr("hud.detour_chat", &[])
                } else {
                    tr("hud.detour_fun", &[])
                };
                self.detour = Some((
                    format!("{tag} {}", fmt_mmss(result.remaining_seconds)),
                    result.category.clone(),
                ));
                self.sync_pet(&result.category, fx);
            }
            GuardState::Snoozed => {
                self.detour = Some((
                    format!("+{}", fmt_mmss(result.remaining_seconds)),
                    "chat".into(),
                ));
                self.sync_pet("chat", fx);
            }
            GuardState::TriggerOverlay => {
                self.detour = Some((tr("hud.back_to_work", &[]), result.category.clone()));
                self.sync_pet(&result.category, fx);
                fx.push(Effect::Open(
                    "overlay",
                    vec![
                        ("category", result.category.clone()),
                        ("keyword", result.matched_keyword.clone()),
                        ("elapsed", result.elapsed_seconds.to_string()),
                    ],
                ));
            }
            GuardState::Idle => {
                self.detour = None;
                self.sync_pet("", fx);
            }
        }
    }

    // ------------------------------------------------------------------ BB

    fn card_subtitle(&self, tid: &str, status: &str) -> String {
        match self.store.find_task_for_thread(tid).ok().flatten() {
            Some(t) => tr(
                "pet.task_prefix",
                &[("title", &clip(&t.title, 26)), ("status", status)],
            ),
            None => tr("pet.click_open", &[("status", status)]),
        }
    }

    fn card(
        &self,
        prefix: &str,
        kind: &str,
        t: &BBThread,
        status_key: &str,
        dismissible: bool,
    ) -> PetCard {
        PetCard {
            key: format!("{prefix}:{}", t.id),
            kind: kind.into(),
            title: t.title.clone(),
            subtitle: self.card_subtitle(&t.id, &tr(status_key, &[])),
            dismissible,
            opens_bb: true,
            thread_id: Some(t.id.clone()),
        }
    }

    /// Returns true when stored data changed (thread titles).
    pub fn on_snapshot(&mut self, snap: BBSnapshot, fx: &mut Vec<Effect>) -> bool {
        self.bb = snap.clone();
        let detour_kind = self
            .detour
            .as_ref()
            .map(|(_, k)| k.clone())
            .unwrap_or_default();
        self.sync_pet(&detour_kind, fx);

        let mut titles = HashMap::new();
        for t in snap
            .recent_threads
            .iter()
            .chain(&snap.recent_finished)
            .chain(&snap.active)
        {
            if !t.id.is_empty() && t.title != t.id {
                titles.insert(t.id.clone(), t.title.clone());
            }
        }
        let changed =
            !titles.is_empty() && self.store.update_thread_titles(&titles).unwrap_or(0) > 0;
        let unresolved = self.store.list_unresolved_thread_ids().unwrap_or_default();
        if !unresolved.is_empty() && !self.resolving {
            self.resolving = true;
            fx.push(Effect::Resolve(unresolved));
        }

        let running: Vec<PetCard> = snap
            .active
            .iter()
            .take(4)
            .map(|t| self.card("run", "running", t, "pet.status_running", false))
            .collect();
        if running != self.running_cards {
            self.running_cards = running.clone();
            fx.push(Effect::Pet(json!({ "type": "running", "items": running })));
        }
        for t in &snap.newly_finished {
            let card = self.card("done", "done", t, "pet.status_done", true);
            fx.push(Effect::Pet(
                json!({ "type": "notice", "item": card, "reaction": "jumping", "seconds": 6.0 }),
            ));
        }
        for t in &snap.newly_errored {
            let card = self.card("err", "error", t, "pet.status_error", true);
            fx.push(Effect::Pet(
                json!({ "type": "notice", "item": card, "reaction": "failed", "seconds": 6.0 }),
            ));
        }
        changed
    }

    pub fn apply_resolved(&mut self, titles: &HashMap<String, String>) -> bool {
        self.resolving = false;
        self.store.update_thread_titles(titles).unwrap_or(0) > 0
    }

    // ------------------------------------------------------------------ pet visibility & settings

    pub fn pet_available(&self) -> bool {
        true
    }

    pub fn toggle_pet(&mut self, fx: &mut Vec<Effect>) {
        if !self.pet_available() {
            let dir = focus_anchor_core::paths::pets_dir().display().to_string();
            self.flash(tr("banner.no_pet", &[("path", &dir)]), 5.0);
            return;
        }
        let show = !self.store.get_bool_setting("pet_enabled");
        let _ = self
            .store
            .set_setting("pet_enabled", if show { "1" } else { "0" });
        fx.push(Effect::Pet(json!({"type":"reload"})));
        if show {
            fx.push(self.pet_reaction("waving", self.pet_status_summary(), 2.5, 6.0, "info"));
        }
    }

    pub fn save_settings(&mut self, values: &HashMap<String, String>, fx: &mut Vec<Effect>) {
        let old_timebox = self.store.get_setting("timebox_minutes");
        let old_lang = self.store.get_setting("language");
        let old_pet = self.store.get_setting("pet_id");
        let old_avatar = self.store.get_bool_setting("pet_enabled");
        let old_size = self.store.get_setting("pet_size");
        let old_hotkey = self.store.get_setting("capture_hotkey");
        let old_autostart = self.store.get_bool_setting("autostart");
        let allowed = [
            "activity_animation",
            "companion_mode",
            "companion_width",
            "timebox_minutes",
            "max_active_today",
            "guard_enabled",
            "chat_detour_seconds",
            "entertainment_detour_seconds",
            "chat_keywords",
            "entertainment_keywords",
            "pet_enabled",
            "pet_size",
            "bb_monitor_enabled",
            "pet_id",
            "language",
            "capture_hotkey",
            "autostart",
        ];
        for (k, v) in values {
            if k == "companion_width" {
                if let Ok(width) = v.parse::<u32>() {
                    let _ = self
                        .store
                        .set_setting(k, &width.clamp(280, 440).to_string());
                }
                continue;
            }
            if k == "pet_size" {
                if let Ok(size) = v.parse::<u32>() {
                    let _ = self.store.set_setting(k, &size.clamp(48, 128).to_string());
                }
                continue;
            }
            if allowed.contains(&k.as_str()) && !(k == "pet_id" && v.is_empty()) {
                let _ = self.store.set_setting(k, v.trim());
            }
        }
        if self.store.get_setting("companion_mode") == "tasks" {
            self.focus_running = false;
            self.detour = None;
            fx.push(Effect::Close("overlay"));
        }
        self.guard.update_config(guard_config(&self.store));
        if !self.focus_running && old_timebox != self.store.get_setting("timebox_minutes") {
            self.timebox_remaining = self.timebox_seconds() as f64;
        }
        if self.store.get_setting("pet_id") != old_pet
            || old_size != self.store.get_setting("pet_size")
            || old_avatar != self.store.get_bool_setting("pet_enabled")
        {
            fx.push(Effect::Pet(json!({ "type": "reload" })));
        }
        let want_pet = self.pet_available();
        if want_pet != self.pet_visible {
            fx.push(Effect::PetVisible(want_pet));
        }
        let hotkey = self.store.get_setting("capture_hotkey");
        if hotkey != old_hotkey {
            fx.push(Effect::Hotkey(hotkey));
        }
        let autostart = self.store.get_bool_setting("autostart");
        if autostart != old_autostart {
            fx.push(Effect::Autostart(autostart));
        }
        if self.store.get_setting("language") != old_lang {
            set_language(&self.store.get_setting("language"));
            fx.push(Effect::LanguageChanged);
        }
    }
}

pub fn guard_config(store: &Store) -> GuardConfig {
    GuardConfig {
        enabled: store.get_bool_setting("guard_enabled"),
        chat_detour_seconds: store.get_int_setting("chat_detour_seconds", 120),
        entertainment_detour_seconds: store.get_int_setting("entertainment_detour_seconds", 20),
        chat_keywords: store.get_keywords("chat_keywords"),
        entertainment_keywords: store.get_keywords("entertainment_keywords"),
    }
}

pub struct Controller {
    inner: Mutex<Inner>,
    motion: Mutex<focus_anchor_core::pet_motion::Animator>,
    pub activity: Mutex<Vec<focus_anchor_core::activity::Session>>,
}

impl Controller {
    pub fn new(store: Store) -> Self {
        Controller {
            inner: Mutex::new(Inner::new(store)),
            motion: Mutex::new(focus_anchor_core::pet_motion::Animator::default()),
            activity: Mutex::new(Vec::new()),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Run `f` under the lock, then execute its effects and refresh every window.
    pub fn act<R>(&self, app: &AppHandle, f: impl FnOnce(&mut Inner, &mut Vec<Effect>) -> R) -> R {
        let mut fx = Vec::new();
        let out = {
            let mut inner = self.lock();
            f(&mut inner, &mut fx)
        };
        let now = self.lock().now_secs();
        for effect in &fx {
            if let Effect::Pet(value) = effect {
                if value["type"] == "reaction" {
                    if let Some(state) = value["state"]
                        .as_str()
                        .and_then(focus_anchor_core::pet_motion::State::from_name)
                    {
                        let mut motion = self.motion.lock().unwrap_or_else(|e| e.into_inner());
                        if state == focus_anchor_core::pet_motion::State::Completed {
                            motion.completed(now);
                        } else {
                            motion.react(state, now, value["duration"].as_f64().unwrap_or(2.0));
                        }
                    }
                }
            }
        }
        crate::run_effects(app, fx);
        self.broadcast(app, true);
        out
    }

    pub fn hud_view(&self) -> HudView {
        let sessions = self
            .activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (mut view, now) = {
            let mut inner = self.lock();
            (inner.hud_view(), inner.now_secs())
        };
        view.pet_animation = self
            .motion
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .update(
                &sessions,
                view.focus_running
                    || (view.companion_mode == "tasks" && view.progress_task.is_some()),
                now,
            );
        view
    }

    /// Push the HUD view to every window (and tell lists to re-fetch when data changed).
    pub fn broadcast(&self, app: &AppHandle, data_changed: bool) {
        let view = self.hud_view();
        let _ = app.emit("fa://hud", &view);
        if data_changed {
            let _ = app.emit("fa://changed", ());
        }
    }

    pub fn tick(&self, app: &AppHandle) {
        let mut fx = Vec::new();
        self.lock().tick(&mut fx);
        crate::run_effects(app, fx);
        self.broadcast(app, false);
    }

    pub fn handle_snapshot(&self, app: &AppHandle, snap: BBSnapshot) {
        let mut fx = Vec::new();
        let changed = self.lock().on_snapshot(snap, &mut fx);
        crate::run_effects(app, fx);
        let _ = app.emit("fa://bb", ());
        if changed {
            self.broadcast(app, true);
        }
    }

    pub fn resolve(&self, app: &AppHandle, ids: Vec<String>) {
        let handle = app.clone();
        bb_io::resolve_titles(ids, move |titles| {
            let ctl = handle.state::<Controller>();
            let changed = ctl.lock().apply_resolved(&titles);
            if changed {
                ctl.broadcast(&handle, true);
            }
        });
    }
}
