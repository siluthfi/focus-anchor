//! SQLite persistence: tasks, strict daily queue, interrupt ("Sela") stack, subtasks,
//! linked BB threads and settings. Same schema as the Python app, so an existing
//! `data.db` keeps working after the switch.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{Datelike, Local, NaiveDateTime, NaiveTime};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use crate::i18n::tr_in;

pub type Result<T> = rusqlite::Result<T>;

pub fn default_settings() -> Vec<(&'static str, &'static str)> {
    vec![
        ("timebox_minutes", "25"),
        ("chat_detour_seconds", "120"),
        ("entertainment_detour_seconds", "20"),
        (
            "chat_keywords",
            "discord,whatsapp,web.whatsapp,telegram,slack",
        ),
        (
            "entertainment_keywords",
            "youtube,tiktok,instagram,twitter,x.com,reddit,facebook,netflix,twitch,shorts",
        ),
        ("guard_enabled", "1"),
        ("pet_enabled", "1"),
        ("pet_id", "default"),
        ("bb_monitor_enabled", "1"),
        ("max_active_today", "3"),
        ("language", "en"),
        (
            "capture_hotkey",
            if cfg!(windows) { "Ctrl+Alt+T" } else { "" },
        ),
        ("hud_pos", ""),
        ("hud_compact", "0"),
        ("pet_pos", ""),
        ("autostart", "0"),
    ]
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Task {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub kind: String,
    pub next_step: String,
    pub bucket: String,
    pub position: i64,
    pub due_time: String,
    pub scheduled_date: String,
    pub last_work_window_id: Option<i64>,
    pub last_work_window_title: String,
    pub created_at: String,
    pub completed_at: Option<String>,
    pub done_problem: String,
    pub done_solution: String,
    pub done_action: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TaskThreadLink {
    pub id: i64,
    pub task_id: i64,
    pub thread_id: String,
    pub thread_title: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Subtask {
    pub id: i64,
    pub task_id: i64,
    pub title: String,
    pub is_done: bool,
    pub created_at: String,
    pub completed_at: Option<String>,
}

/// Extract a BB thread id from a raw id, `@thread:thr_…`, or a getbb.app URL.
pub fn extract_thread_id(raw: &str) -> Option<String> {
    let start = raw.find("thr_")?;
    let id: String = raw[start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if id.len() > 4 { Some(id) } else { None }
}

pub fn is_thread_id(raw: &str) -> bool {
    raw.len() > 4
        && raw.starts_with("thr_")
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn now_iso() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

fn iso(dt: &NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M:%S").to_string()
}

pub fn start_of_today(now: NaiveDateTime) -> NaiveDateTime {
    now.date().and_time(NaiveTime::MIN)
}

pub fn start_of_week(now: NaiveDateTime) -> NaiveDateTime {
    let days = now.weekday().num_days_from_monday() as i64;
    (now.date() - chrono::Duration::days(days)).and_time(NaiveTime::MIN)
}

pub fn local_now() -> NaiveDateTime {
    Local::now().naive_local()
}

/// `2026-W50` style ISO week label.
pub fn iso_week_label(now: NaiveDateTime) -> String {
    let w = now.iso_week();
    format!("{}-W{:02}", w.year(), w.week())
}

fn one_line(text: &str) -> String {
    text.lines().collect::<Vec<_>>().join(" ")
}

fn row_to_task(row: &Row) -> Result<Task> {
    Ok(Task {
        id: row.get("id")?,
        title: row.get("title")?,
        description: row.get("description")?,
        kind: row.get("kind")?,
        next_step: row.get("next_step")?,
        bucket: row.get("bucket")?,
        position: row.get("position")?,
        due_time: row.get("due_time")?,
        scheduled_date: row.get("scheduled_date")?,
        last_work_window_id: row.get("last_work_window_id")?,
        last_work_window_title: row.get("last_work_window_title")?,
        created_at: row.get("created_at")?,
        completed_at: row.get("completed_at")?,
        done_problem: row.get("done_problem")?,
        done_solution: row.get("done_solution")?,
        done_action: row.get("done_action")?,
    })
}

fn row_to_subtask(row: &Row) -> Result<Subtask> {
    Ok(Subtask {
        id: row.get("id")?,
        task_id: row.get("task_id")?,
        title: row.get("title")?,
        is_done: row.get::<_, i64>("is_done")? != 0,
        created_at: row.get("created_at")?,
        completed_at: row.get("completed_at")?,
    })
}

fn row_to_link(row: &Row) -> Result<TaskThreadLink> {
    Ok(TaskThreadLink {
        id: row.get("id")?,
        task_id: row.get("task_id")?,
        thread_id: row.get("thread_id")?,
        thread_title: row.get("thread_title")?,
        created_at: row.get("created_at")?,
    })
}

pub struct Store {
    conn: Connection,
    path: PathBuf,
}

impl Store {
    pub fn task_images(&self, id: i64) -> Result<Vec<crate::attachments::TaskImage>> {
        crate::attachments::list(&self.conn, id)
    }
    pub fn with_images<T>(
        &mut self,
        images: &[crate::attachments::TaskImage],
        action: impl FnOnce(&mut Self) -> Result<(i64, T)>,
    ) -> Result<T> {
        crate::attachments::validate(images).map_err(rusqlite::Error::InvalidParameterName)?;
        self.conn.execute_batch("SAVEPOINT task_image_edit")?;
        let result = action(self).and_then(|(id, value)| {
            crate::attachments::replace(&self.conn, id, images)?;
            self.conn.execute_batch("RELEASE task_image_edit")?;
            Ok(value)
        });
        if result.is_err() {
            let _ = self
                .conn
                .execute_batch("ROLLBACK TO task_image_edit; RELEASE task_image_edit");
        }
        result
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        let legacy: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='tasks')",
            [],
            |r| r.get(0),
        )?;
        if legacy {
            let columns = conn
                .prepare("PRAGMA table_info(tasks)")?
                .query_map([], |r| r.get::<_, String>(1))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if [
                "description",
                "done_problem",
                "done_solution",
                "done_action",
            ]
            .iter()
            .any(|column| !columns.iter().any(|existing| existing == column))
            {
                conn.backup(
                    rusqlite::DatabaseName::Main,
                    path.with_extension(format!(
                        "before-rust-{}.bak",
                        Local::now().timestamp_millis()
                    )),
                    None,
                )?;
            }
        }
        // Readers (CLI flags) never block the running app and vice versa.
        let _ = conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()));
        let store = Store {
            conn,
            path: path.to_path_buf(),
        };
        store.init_schema()?;
        crate::attachments::init(&store.conn)?;
        Ok(store)
    }

    pub fn open_default() -> Result<Self> {
        Self::open(&crate::paths::db_path())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS tasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                kind TEXT NOT NULL DEFAULT 'support',
                next_step TEXT NOT NULL DEFAULT '',
                bucket TEXT NOT NULL DEFAULT 'today',
                position INTEGER NOT NULL DEFAULT 0,
                due_time TEXT NOT NULL DEFAULT '',
                scheduled_date TEXT NOT NULL DEFAULT '',
                last_work_window_id INTEGER,
                last_work_window_title TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                completed_at TEXT,
                done_problem TEXT NOT NULL DEFAULT '',
                done_solution TEXT NOT NULL DEFAULT '',
                done_action TEXT NOT NULL DEFAULT ''
            );
            CREATE TABLE IF NOT EXISTS interrupt_stack (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                FOREIGN KEY(task_id) REFERENCES tasks(id) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS task_threads (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id INTEGER NOT NULL,
                thread_id TEXT NOT NULL,
                thread_title TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                UNIQUE(task_id, thread_id),
                FOREIGN KEY(task_id) REFERENCES tasks(id) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS subtasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id INTEGER NOT NULL,
                title TEXT NOT NULL,
                is_done INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                completed_at TEXT,
                FOREIGN KEY(task_id) REFERENCES tasks(id) ON DELETE CASCADE
            );
            ",
        )?;
        // Lightweight migrations for databases created by older versions.
        let cols: Vec<String> = {
            let mut stmt = self.conn.prepare("PRAGMA table_info(tasks)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.collect::<Result<_>>()?
        };
        for col in [
            "description",
            "done_problem",
            "done_solution",
            "done_action",
            "scheduled_date",
        ] {
            if !cols.iter().any(|c| c == col) {
                self.conn.execute(
                    &format!("ALTER TABLE tasks ADD COLUMN {col} TEXT NOT NULL DEFAULT ''"),
                    [],
                )?;
            }
        }
        for (k, v) in default_settings() {
            self.conn.execute(
                "INSERT OR IGNORE INTO settings (key, value) VALUES (?1, ?2)",
                params![k, v],
            )?;
        }
        Ok(())
    }

    // ------------------------------------------------------------------ settings

    pub fn schedule_task(&self, id: i64, date: &str) -> Result<()> {
        crate::calendar::set_date(&self.conn, id, date)?;
        Ok(())
    }
    pub fn calendar_tasks(&self, date: &str) -> Result<Vec<Task>> {
        let mut tasks = vec![];
        for id in crate::calendar::task_ids(&self.conn, date)? {
            if let Some(task) = self.get_task(id)? {
                tasks.push(task);
            }
        }
        Ok(tasks)
    }
    pub fn calendar_counts(&self, month: &str) -> Result<std::collections::BTreeMap<String, u32>> {
        Ok(crate::calendar::month_counts(&self.conn, month)?)
    }
    pub fn get_setting(&self, key: &str) -> String {
        self.conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .ok()
            .flatten()
            .unwrap_or_else(|| {
                default_settings()
                    .into_iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v.to_string())
                    .unwrap_or_default()
            })
    }

    pub fn get_int_setting(&self, key: &str, fallback: i64) -> i64 {
        self.get_setting(key)
            .trim()
            .parse::<i64>()
            .map(|v| v.max(1))
            .unwrap_or(fallback)
    }

    pub fn get_bool_setting(&self, key: &str) -> bool {
        matches!(
            self.get_setting(key).trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    }

    pub fn get_keywords(&self, key: &str) -> Vec<String> {
        self.get_setting(key)
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn all_settings(&self) -> HashMap<String, String> {
        let mut out: HashMap<String, String> = default_settings()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        if let Ok(mut stmt) = self.conn.prepare("SELECT key, value FROM settings") {
            if let Ok(rows) =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            {
                for (k, v) in rows.flatten() {
                    out.insert(k, v);
                }
            }
        }
        out
    }

    // ------------------------------------------------------------------ tasks

    fn next_position(&self, bucket: &str) -> Result<i64> {
        let max: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position), 0) FROM tasks WHERE bucket = ?1",
            [bucket],
            |r| r.get(0),
        )?;
        Ok(max + 10)
    }

    fn min_position(&self, bucket: &str) -> Result<i64> {
        let min: i64 = self.conn.query_row(
            "SELECT COALESCE(MIN(position), 10) FROM tasks WHERE bucket = ?1",
            [bucket],
            |r| r.get(0),
        )?;
        Ok(min - 10)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_task(
        &self,
        title: &str,
        kind: &str,
        next_step: &str,
        bucket: &str,
        due_time: &str,
        at_top: bool,
        description: &str,
    ) -> Result<Task> {
        self.add_task_on(
            title,
            kind,
            next_step,
            bucket,
            due_time,
            at_top,
            description,
            "",
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn add_task_on(
        &self,
        title: &str,
        kind: &str,
        next_step: &str,
        bucket: &str,
        due_time: &str,
        at_top: bool,
        description: &str,
        date: &str,
    ) -> Result<Task> {
        crate::calendar::validate_date(date)?;
        let clean = title.trim();
        if clean.is_empty() {
            return Err(rusqlite::Error::InvalidParameterName(
                "Task title cannot be empty".into(),
            ));
        }
        let kind = if kind == "major" { "major" } else { "support" };
        let bucket = if !at_top && !date.is_empty() && date > crate::calendar::today().as_str() {
            "inbox"
        } else if bucket == "inbox" {
            "inbox"
        } else {
            "today"
        };
        let pos = if at_top {
            self.min_position(bucket)?
        } else {
            self.next_position(bucket)?
        };
        self.conn.execute(
            "INSERT INTO tasks (title, description, kind, next_step, bucket, position, due_time, created_at, scheduled_date) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![clean, description.trim(), kind, next_step.trim(), bucket, pos, due_time.trim(), now_iso(),date],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_task(id)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    pub fn get_task(&self, id: i64) -> Result<Option<Task>> {
        self.conn
            .query_row("SELECT * FROM tasks WHERE id = ?1", [id], row_to_task)
            .optional()
    }

    fn query_tasks(&self, sql: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Task>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(args, row_to_task)?;
        rows.collect()
    }

    pub fn list_tasks(&self, bucket: &str) -> Result<Vec<Task>> {
        let order = if bucket == "done" {
            "completed_at DESC, id DESC"
        } else {
            "position ASC, id ASC"
        };
        self.query_tasks(
            &format!("SELECT * FROM tasks WHERE bucket = ?1 ORDER BY {order}"),
            &[&bucket],
        )
    }

    pub fn list_completed_since(&self, since: Option<NaiveDateTime>) -> Result<Vec<Task>> {
        match since {
            None => self.list_tasks("done"),
            Some(cutoff) => self.query_tasks(
                "SELECT * FROM tasks WHERE bucket = 'done' AND completed_at >= ?1 \
                 ORDER BY completed_at DESC, id DESC",
                &[&iso(&cutoff)],
            ),
        }
    }

    pub fn get_active_task(&self) -> Result<Option<Task>> {
        self.conn
            .query_row(
                "SELECT * FROM tasks WHERE bucket = 'today' ORDER BY position ASC, id ASC LIMIT 1",
                [],
                row_to_task,
            )
            .optional()
    }

    pub fn update_task(
        &self,
        id: i64,
        title: Option<&str>,
        kind: Option<&str>,
        next_step: Option<&str>,
        due_time: Option<&str>,
        description: Option<&str>,
    ) -> Result<Option<Task>> {
        let mut fields: Vec<&str> = Vec::new();
        let mut values: Vec<String> = Vec::new();
        if let Some(t) = title.map(str::trim).filter(|t| !t.is_empty()) {
            fields.push("title = ?");
            values.push(t.to_string());
        }
        if let Some(d) = description {
            fields.push("description = ?");
            values.push(d.trim().to_string());
        }
        if let Some(k) = kind.filter(|k| *k == "support" || *k == "major") {
            fields.push("kind = ?");
            values.push(k.to_string());
        }
        if let Some(s) = next_step {
            fields.push("next_step = ?");
            values.push(s.trim().to_string());
        }
        if let Some(d) = due_time {
            fields.push("due_time = ?");
            values.push(d.trim().to_string());
        }
        if !fields.is_empty() {
            let sql = format!("UPDATE tasks SET {} WHERE id = ?", fields.join(", "));
            let mut args: Vec<&dyn rusqlite::ToSql> =
                values.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
            args.push(&id);
            self.conn.execute(&sql, args.as_slice())?;
        }
        self.get_task(id)
    }

    pub fn update_done_notes(
        &self,
        id: i64,
        problem: &str,
        solution: &str,
        action: &str,
    ) -> Result<Option<Task>> {
        self.conn.execute(
            "UPDATE tasks SET done_problem = ?1, done_solution = ?2, done_action = ?3 WHERE id = ?4",
            params![problem.trim(), solution.trim(), action.trim(), id],
        )?;
        self.get_task(id)
    }

    pub fn set_task_work_window(&self, id: i64, window_id: i64, window_title: &str) -> Result<()> {
        let title: String = window_title.chars().take(160).collect();
        self.conn.execute(
            "UPDATE tasks SET last_work_window_id = ?1, last_work_window_title = ?2 WHERE id = ?3",
            params![window_id, title, id],
        )?;
        Ok(())
    }

    pub fn move_bucket(&self, id: i64, bucket: &str, at_top: bool) -> Result<()> {
        if bucket != "today" && bucket != "inbox" {
            return Ok(());
        }
        let pos = if at_top {
            self.min_position(bucket)?
        } else {
            self.next_position(bucket)?
        };
        self.conn.execute(
            "UPDATE tasks SET bucket = ?1, position = ?2, completed_at = NULL WHERE id = ?3",
            params![bucket, pos, id],
        )?;
        Ok(())
    }

    pub fn delete_task(&self, id: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM subtasks WHERE task_id = ?1", [id])?;
        tx.execute("DELETE FROM task_threads WHERE task_id = ?1", [id])?;
        tx.execute("DELETE FROM interrupt_stack WHERE task_id = ?1", [id])?;
        tx.execute("DELETE FROM tasks WHERE id = ?1", [id])?;
        tx.commit()
    }

    fn write_positions(&self, tasks: &[Task]) -> Result<()> {
        let transaction = if self.conn.is_autocommit() {
            Some(self.conn.unchecked_transaction()?)
        } else {
            None
        };
        for (index, task) in tasks.iter().enumerate() {
            self.conn.execute(
                "UPDATE tasks SET position=?1 WHERE id=?2",
                params![(index as i64 + 1) * 10, task.id],
            )?;
        }
        if let Some(transaction) = transaction {
            transaction.commit()?;
        }
        Ok(())
    }

    pub fn move_position(&self, id: i64, direction: i64) -> Result<()> {
        let mut tasks = self.list_tasks("today")?;
        let Some(idx) = tasks.iter().position(|t| t.id == id) else {
            return Ok(());
        };
        let target = if direction < 0 {
            idx as i64 - 1
        } else {
            idx as i64 + 1
        };
        if target < 0 || target as usize >= tasks.len() {
            return Ok(());
        }
        tasks.swap(idx, target as usize);
        self.write_positions(&tasks)
    }

    pub fn bring_to_top(&self, id: i64) -> Result<()> {
        let pos = self.min_position("today")?;
        self.conn.execute(
            "UPDATE tasks SET bucket = 'today', position = ?1, completed_at = NULL WHERE id = ?2",
            params![pos, id],
        )?;
        self.write_positions(&self.list_tasks("today")?)
    }

    /// Pause #1 (optionally saving its breadcrumb) and swap #2 into #1.
    pub fn rotate_active_down(&self, breadcrumb: &str) -> Result<Option<Task>> {
        let mut tasks = self.list_tasks("today")?;
        if tasks.is_empty() {
            return Ok(None);
        }
        let current_id = tasks[0].id;
        if !breadcrumb.trim().is_empty() {
            self.update_task(current_id, None, None, Some(breadcrumb), None, None)?;
        }
        if tasks.len() < 2 {
            return self.get_task(current_id);
        }
        tasks.swap(0, 1);
        self.write_positions(&tasks)?;
        self.get_active_task()
    }

    /// Due-time tasks first (by time), then Support (quick wins), then Major.
    pub fn sort_quick_wins_first(&self) -> Result<()> {
        let mut tasks = self.list_tasks("today")?;
        tasks.sort_by(|a, b| {
            let key = |t: &Task| {
                (
                    if t.due_time.is_empty() { 1 } else { 0 },
                    if t.due_time.is_empty() {
                        "99:99".to_string()
                    } else {
                        t.due_time.clone()
                    },
                    if t.kind == "support" { 0 } else { 1 },
                    t.position,
                )
            };
            key(a).cmp(&key(b))
        });
        self.write_positions(&tasks)
    }

    // ------------------------------------------------------------------ interrupt stack

    /// Push the current #1 onto the interrupt stack and put the new urgent task at #1.
    pub fn interrupt_with_new_task(
        &self,
        title: &str,
        kind: &str,
        next_step: &str,
        due_time: &str,
        description: &str,
    ) -> Result<(Task, Option<Task>)> {
        self.interrupt_with_new_task_on(title, kind, next_step, due_time, description, "")
    }
    pub fn interrupt_with_new_task_on(
        &self,
        title: &str,
        kind: &str,
        next_step: &str,
        due_time: &str,
        description: &str,
        date: &str,
    ) -> Result<(Task, Option<Task>)> {
        crate::calendar::validate_date(date)?;
        let transaction = if self.conn.is_autocommit() {
            Some(self.conn.unchecked_transaction()?)
        } else {
            None
        };
        let previous = self.get_active_task()?;
        if title.trim().is_empty() {
            return Err(rusqlite::Error::InvalidParameterName(
                "Task title cannot be empty".into(),
            ));
        }
        if let Some(prev) = &previous {
            self.conn.execute(
                "INSERT INTO interrupt_stack (task_id, created_at) VALUES (?1, ?2)",
                params![prev.id, now_iso()],
            )?;
        }
        let new_task = self.add_task_on(
            title,
            kind,
            next_step,
            "today",
            due_time,
            true,
            description,
            date,
        )?;
        self.write_positions(&self.list_tasks("today")?)?;
        let fresh = self.get_task(new_task.id)?.unwrap_or(new_task);
        if let Some(transaction) = transaction {
            transaction.commit()?;
        }
        Ok((fresh, previous))
    }

    pub fn interrupt_stack_depth(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM interrupt_stack", [], |r| r.get(0))
    }

    /// Mark a task done; if an interrupted task is on the stack, restore it to #1.
    pub fn complete_task(&self, id: i64) -> Result<(Option<Task>, Option<Task>)> {
        if self.get_task(id)?.is_none() {
            return Ok((None, None));
        }
        let was_active = self.get_active_task()?.is_some_and(|task| task.id == id);
        let transaction = self.conn.unchecked_transaction()?;
        self.conn.execute(
            "UPDATE tasks SET bucket = 'done', completed_at = ?1 WHERE id = ?2",
            params![now_iso(), id],
        )?;
        self.conn
            .execute("DELETE FROM interrupt_stack WHERE task_id = ?1", [id])?;

        if !was_active {
            let done = self.get_task(id)?;
            transaction.commit()?;
            return Ok((done, None));
        }
        let mut resumed = None;
        loop {
            let top: Option<(i64, i64)> = self
                .conn
                .query_row(
                    "SELECT id, task_id FROM interrupt_stack ORDER BY id DESC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((row_id, task_id)) = top else { break };
            self.conn
                .execute("DELETE FROM interrupt_stack WHERE id = ?1", [row_id])?;
            if let Some(candidate) = self.get_task(task_id)? {
                if candidate.bucket != "done" {
                    self.bring_to_top(candidate.id)?;
                    resumed = self.get_task(candidate.id)?;
                    break;
                }
            }
        }
        let done = self.get_task(id)?;
        transaction.commit()?;
        Ok((done, resumed))
    }

    // ------------------------------------------------------------------ subtasks

    pub fn add_subtask(&self, task_id: i64, title: &str) -> Result<Subtask> {
        let clean = title.trim();
        if clean.is_empty() {
            return Err(rusqlite::Error::InvalidParameterName(
                "Subtask title cannot be empty".into(),
            ));
        }
        self.conn.execute(
            "INSERT INTO subtasks (task_id, title, is_done, created_at) VALUES (?1, ?2, 0, ?3)",
            params![task_id, clean, now_iso()],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn
            .query_row("SELECT * FROM subtasks WHERE id = ?1", [id], row_to_subtask)
    }

    pub fn list_subtasks(&self, task_id: i64) -> Result<Vec<Subtask>> {
        let mut stmt = self
            .conn
            .prepare("SELECT * FROM subtasks WHERE task_id = ?1 ORDER BY is_done ASC, id ASC")?;
        let rows = stmt.query_map([task_id], row_to_subtask)?;
        rows.collect()
    }

    pub fn toggle_subtask(&self, id: i64) -> Result<Option<Subtask>> {
        let Some(current) = self
            .conn
            .query_row("SELECT * FROM subtasks WHERE id = ?1", [id], row_to_subtask)
            .optional()?
        else {
            return Ok(None);
        };
        let done = !current.is_done;
        let done_at = if done { Some(now_iso()) } else { None };
        self.conn.execute(
            "UPDATE subtasks SET is_done = ?1, completed_at = ?2 WHERE id = ?3",
            params![done as i64, done_at, id],
        )?;
        self.conn
            .query_row("SELECT * FROM subtasks WHERE id = ?1", [id], row_to_subtask)
            .optional()
    }

    pub fn delete_subtask(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM subtasks WHERE id = ?1", [id])?;
        Ok(())
    }

    // ------------------------------------------------------------------ linked BB threads

    pub fn link_thread(
        &self,
        task_id: i64,
        raw_ref: &str,
        thread_title: &str,
    ) -> Result<Option<TaskThreadLink>> {
        let Some(tid) = extract_thread_id(raw_ref) else {
            return Ok(None);
        };
        let title = if thread_title.trim().is_empty() {
            tid.clone()
        } else {
            thread_title.trim().to_string()
        };
        self.conn.execute(
            "INSERT INTO task_threads (task_id, thread_id, thread_title, created_at) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(task_id, thread_id) DO UPDATE SET thread_title = CASE \
                WHEN excluded.thread_title != '' AND excluded.thread_title != excluded.thread_id \
                THEN excluded.thread_title ELSE task_threads.thread_title END",
            params![task_id, tid, title, now_iso()],
        )?;
        self.conn
            .query_row(
                "SELECT * FROM task_threads WHERE task_id = ?1 AND thread_id = ?2",
                params![task_id, tid],
                row_to_link,
            )
            .optional()
    }

    pub fn unlink_thread(&self, task_id: i64, thread_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM task_threads WHERE task_id = ?1 AND thread_id = ?2",
            params![task_id, thread_id],
        )?;
        Ok(())
    }

    pub fn list_task_threads(&self, task_id: i64) -> Result<Vec<TaskThreadLink>> {
        let mut stmt = self
            .conn
            .prepare("SELECT * FROM task_threads WHERE task_id = ?1 ORDER BY id ASC")?;
        let rows = stmt.query_map([task_id], row_to_link)?;
        rows.collect()
    }

    pub fn find_task_for_thread(&self, thread_id: &str) -> Result<Option<Task>> {
        self.conn
            .query_row(
                "SELECT t.* FROM tasks t JOIN task_threads tt ON tt.task_id = t.id WHERE tt.thread_id = ?1 \
                 ORDER BY CASE t.bucket WHEN 'today' THEN 0 WHEN 'inbox' THEN 1 ELSE 2 END, t.id DESC LIMIT 1",
                [thread_id],
                row_to_task,
            )
            .optional()
    }

    pub fn list_unresolved_thread_ids(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT thread_id FROM task_threads \
             WHERE thread_title = '' OR thread_title = thread_id OR thread_title LIKE 'Thread thr_%'",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect()
    }

    /// Replace placeholder titles with real BB thread titles. Returns the number of rows changed.
    pub fn update_thread_titles(&self, titles: &HashMap<String, String>) -> Result<usize> {
        let mut changed = 0;
        for (tid, title) in titles {
            let clean = title.trim();
            if clean.is_empty() || clean == tid || clean.starts_with("Thread thr_") {
                continue;
            }
            changed += self.conn.execute(
                "UPDATE task_threads SET thread_title = ?1 WHERE thread_id = ?2 AND thread_title != ?1",
                params![clean, tid],
            )?;
        }
        Ok(changed)
    }

    // ------------------------------------------------------------------ markdown export

    /// Completed tasks as Markdown. `scope` is "today" | "week" | "all"; `lang` None = active.
    pub fn format_completed_markdown(
        &self,
        scope: &str,
        now: NaiveDateTime,
        lang: Option<&str>,
    ) -> Result<String> {
        let (since, heading) = match scope {
            "today" => (
                Some(start_of_today(now)),
                tr_in(
                    "md.heading_today",
                    lang,
                    &[("date", &now.format("%Y-%m-%d").to_string())],
                ),
            ),
            "all" => (None, tr_in("md.heading_all", lang, &[])),
            _ => (
                Some(start_of_week(now)),
                tr_in("md.heading_week", lang, &[("week", &iso_week_label(now))]),
            ),
        };
        let tasks = self.list_completed_since(since)?;
        if tasks.is_empty() {
            return Ok(format!("{heading}\n\n_{}_\n", tr_in("md.empty", lang, &[])));
        }

        // Group by day, keeping first-seen order (tasks are already newest first).
        let mut order: Vec<String> = Vec::new();
        let mut grouped: BTreeMap<String, Vec<&Task>> = BTreeMap::new();
        for t in &tasks {
            let day = t
                .completed_at
                .as_deref()
                .map(|c| c.chars().take(10).collect::<String>())
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| tr_in("md.no_date", lang, &[]));
            if !grouped.contains_key(&day) {
                order.push(day.clone());
            }
            grouped.entry(day).or_default().push(t);
        }

        let n = tasks.len().to_string();
        let mut lines = vec![
            heading,
            format!("\n{}\n", tr_in("md.total", lang, &[("n", &n)])),
        ];
        for day in order {
            let items = &grouped[&day];
            lines.push(format!("## {day} ({})", items.len()));
            for t in items {
                let hhmm: String = t
                    .completed_at
                    .as_deref()
                    .unwrap_or("")
                    .chars()
                    .skip(11)
                    .take(5)
                    .collect();
                let tag = if t.kind == "major" {
                    "Major"
                } else {
                    "Support"
                };
                let note = if t.next_step.is_empty() {
                    String::new()
                } else {
                    format!(" — _{}_", t.next_step)
                };
                let time_part = if hhmm.is_empty() {
                    String::new()
                } else {
                    format!(" `{hhmm}`")
                };
                lines.push(format!("- [x] **[{tag}]** {}{note}{time_part}", t.title));
                for (key, value) in [
                    ("md.description", &t.description),
                    ("notes.problem", &t.done_problem),
                    ("notes.solution", &t.done_solution),
                    ("notes.action", &t.done_action),
                ] {
                    if !value.is_empty() {
                        lines.push(format!(
                            "  - {}: {}",
                            tr_in(key, lang, &[]),
                            one_line(value)
                        ));
                    }
                }
                let links = self.list_task_threads(t.id)?;
                if !links.is_empty() {
                    let refs: Vec<String> = links
                        .iter()
                        .map(|l| format!("{} (`{}`)", l.thread_title, l.thread_id))
                        .collect();
                    lines.push(format!(
                        "  - {}: {}",
                        tr_in("md.threads", lang, &[]),
                        refs.join(", ")
                    ));
                }
                for st in self.list_subtasks(t.id)? {
                    lines.push(format!(
                        "  - [{}] {}",
                        if st.is_done { "x" } else { " " },
                        st.title
                    ));
                }
            }
            lines.push(String::new());
        }
        Ok(lines.join("\n").trim_end().to_string() + "\n")
    }
}

/// Parse a stored "x,y" position.
pub fn parse_pos(raw: &str) -> Option<(i32, i32)> {
    let (x, y) = raw.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("test.db")).unwrap();
        (dir, s)
    }

    fn add(s: &Store, title: &str, kind: &str) -> Task {
        s.add_task(title, kind, "", "today", "", false, "").unwrap()
    }

    #[test]
    fn queue_order_and_quick_wins_sort() {
        let (_d, s) = store();
        let m1 = s
            .add_task(
                "Update plugin advanced",
                "major",
                "Cek hook",
                "today",
                "",
                false,
                "",
            )
            .unwrap();
        let s1 = add(&s, "Balas tiket SSL", "support");
        let d1 = s
            .add_task(
                "Health check server A",
                "major",
                "",
                "today",
                "14:00",
                false,
                "",
            )
            .unwrap();
        assert_eq!(s.get_active_task().unwrap().unwrap().id, m1.id);
        s.sort_quick_wins_first().unwrap();
        let ids: Vec<i64> = s
            .list_tasks("today")
            .unwrap()
            .iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(ids, vec![d1.id, s1.id, m1.id]);
    }

    #[test]
    fn sela_context_stack_restores_previous_task() {
        let (_d, s) = store();
        let major = s
            .add_task(
                "Payment plugin",
                "major",
                "Debug callback",
                "today",
                "",
                false,
                "",
            )
            .unwrap();
        s.set_task_work_window(major.id, 0x12345, "VS Code — payment")
            .unwrap();
        let (urgent, prev) = s
            .interrupt_with_new_task("Support urgent OJS down", "support", "", "", "")
            .unwrap();
        assert_eq!(prev.unwrap().id, major.id);
        assert_eq!(s.get_active_task().unwrap().unwrap().id, urgent.id);
        assert_eq!(s.interrupt_stack_depth().unwrap(), 1);

        let (done, resumed) = s.complete_task(urgent.id).unwrap();
        assert_eq!(done.unwrap().bucket, "done");
        let resumed = resumed.unwrap();
        assert_eq!(resumed.id, major.id);
        assert_eq!(resumed.last_work_window_id, Some(0x12345));
        assert_eq!(s.get_active_task().unwrap().unwrap().id, major.id);
        assert_eq!(s.interrupt_stack_depth().unwrap(), 0);
    }

    #[test]
    fn rotate_active_down_saves_breadcrumb() {
        let (_d, s) = store();
        let t1 = add(&s, "Task 1", "major");
        let t2 = add(&s, "Task 2", "support");
        let nxt = s
            .rotate_active_down("Sampai migration tabel X")
            .unwrap()
            .unwrap();
        assert_eq!(nxt.id, t2.id);
        assert_eq!(
            s.get_task(t1.id).unwrap().unwrap().next_step,
            "Sampai migration tabel X"
        );
    }

    #[test]
    fn weekly_markdown_report() {
        let (_d, s) = store();
        let t1 = add(&s, "Push health monitoring ke staging", "support");
        let t2 = s
            .add_task(
                "Update plugin advanced",
                "major",
                "Rilis v2.1",
                "today",
                "",
                false,
                "",
            )
            .unwrap();
        s.complete_task(t1.id).unwrap();
        s.complete_task(t2.id).unwrap();
        let md = s
            .format_completed_markdown("week", local_now(), Some("id"))
            .unwrap();
        assert!(md.contains("Total selesai: **2 task**"), "{md}");
        assert!(md.contains("Push health monitoring ke staging"));
        assert!(md.contains("Rilis v2.1"));
    }

    #[test]
    fn thread_links_and_title_resolution() {
        let (_d, s) = store();
        let task = add(&s, "Health Monitoring update", "major");
        assert!(
            s.link_thread(task.id, "@thread:thr_aaa111", "Health Monitoring v1")
                .unwrap()
                .is_some()
        );
        assert!(
            s.link_thread(
                task.id,
                "https://example.getbb.app/threads/thr_bbb222",
                "Health Monitoring v2"
            )
            .unwrap()
            .is_some()
        );
        assert!(
            s.link_thread(task.id, "not a thread", "")
                .unwrap()
                .is_none()
        );
        let ids: Vec<String> = s
            .list_task_threads(task.id)
            .unwrap()
            .into_iter()
            .map(|l| l.thread_id)
            .collect();
        assert_eq!(ids, vec!["thr_aaa111", "thr_bbb222"]);
        assert_eq!(
            s.find_task_for_thread("thr_bbb222").unwrap().unwrap().id,
            task.id
        );

        s.complete_task(task.id).unwrap();
        let md = s
            .format_completed_markdown("week", local_now(), Some("id"))
            .unwrap();
        assert!(md.contains("thr_aaa111") && md.contains("thr_bbb222"));

        s.unlink_thread(task.id, "thr_aaa111").unwrap();
        assert_eq!(s.list_task_threads(task.id).unwrap().len(), 1);

        s.link_thread(task.id, "thr_tgg834ynpy", "").unwrap();
        assert!(
            s.list_unresolved_thread_ids()
                .unwrap()
                .contains(&"thr_tgg834ynpy".to_string())
        );
        let mut map = HashMap::new();
        map.insert(
            "thr_tgg834ynpy".to_string(),
            "Dokumentasi API Bangau Mail".to_string(),
        );
        assert_eq!(s.update_thread_titles(&map).unwrap(), 1);
        assert!(s.list_unresolved_thread_ids().unwrap().is_empty());
    }

    #[test]
    fn noop_title_update_does_not_hold_write_lock() {
        let (dir, s) = store();
        let mut map = HashMap::new();
        map.insert("thr_missing".to_string(), "Some title".to_string());
        s.update_thread_titles(&map).unwrap();
        let other = Connection::open(dir.path().join("test.db")).unwrap();
        other.busy_timeout(Duration::from_millis(200)).unwrap();
        other.execute_batch("BEGIN IMMEDIATE; ROLLBACK;").unwrap();
    }

    #[test]
    fn subtasks_crud_and_export() {
        let (_d, s) = store();
        let task = add(&s, "OJT Plus Pop Up", "support");
        let s1 = s.add_subtask(task.id, "Cek z-index modal").unwrap();
        let s2 = s.add_subtask(task.id, "Tes di tema Noble").unwrap();
        assert_eq!(s.list_subtasks(task.id).unwrap().len(), 2);
        assert!(s.toggle_subtask(s1.id).unwrap().unwrap().is_done);
        s.complete_task(task.id).unwrap();
        let md = s
            .format_completed_markdown("week", local_now(), Some("id"))
            .unwrap();
        assert!(md.contains("- [x] Cek z-index modal"));
        assert!(md.contains("- [ ] Tes di tema Noble"));
        s.delete_subtask(s2.id).unwrap();
        assert_eq!(s.list_subtasks(task.id).unwrap().len(), 1);
    }

    #[test]
    fn description_and_done_notes_export() {
        let (_d, s) = store();
        let t = s
            .add_task(
                "Kendala OTP",
                "major",
                "",
                "today",
                "",
                false,
                "Kena spam OTP",
            )
            .unwrap();
        assert_eq!(t.description, "Kena spam OTP");
        let u = s
            .update_task(t.id, None, None, None, None, Some("Sudah cek rate limit"))
            .unwrap()
            .unwrap();
        assert_eq!(u.description, "Sudah cek rate limit");
        s.complete_task(t.id).unwrap();
        s.update_done_notes(t.id, "Cache corrupt", "Atomic rename", "Patch plugin")
            .unwrap();
        let md = s
            .format_completed_markdown("week", local_now(), Some("id"))
            .unwrap();
        assert!(md.contains("Deskripsi: Sudah cek rate limit"));
        assert!(md.contains("Permasalahan: Cache corrupt"));
        assert!(md.contains("Solusi: Atomic rename"));
        assert!(md.contains("Action: Patch plugin"));
    }

    #[test]
    fn settings_defaults_and_update() {
        let (_d, s) = store();
        assert_eq!(s.get_int_setting("max_active_today", 3), 3);
        s.set_setting("max_active_today", "2").unwrap();
        assert_eq!(s.get_int_setting("max_active_today", 3), 2);
        assert!(s.get_bool_setting("guard_enabled"));
    }

    #[test]
    fn opens_a_python_era_database() {
        // A 0.1 database without the description / done_* columns must migrate in place.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE tasks (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL,
                 kind TEXT NOT NULL DEFAULT 'support', next_step TEXT NOT NULL DEFAULT '',
                 bucket TEXT NOT NULL DEFAULT 'today', position INTEGER NOT NULL DEFAULT 0,
                 due_time TEXT NOT NULL DEFAULT '', last_work_window_id INTEGER,
                 last_work_window_title TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL, completed_at TEXT);
                 INSERT INTO tasks (title, created_at) VALUES ('Legacy task', '2026-01-01T09:00:00');",
            )
            .unwrap();
        }
        let s = Store::open(&path).unwrap();
        let backup = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|extension| extension == "bak"))
            .unwrap();
        let legacy = Connection::open(&backup).unwrap();
        let columns = legacy
            .prepare("PRAGMA table_info(tasks)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(!columns.iter().any(|column| column == "scheduled_date"));
        let t = s.get_active_task().unwrap().unwrap();
        assert_eq!(t.title, "Legacy task");
        assert_eq!(t.description, "");
    }

    #[test]
    fn background_completion_preserves_the_interruption_stack() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tasks.db")).unwrap();
        let original = store
            .add_task("Main", "major", "", "today", "", false, "")
            .unwrap();
        let background = store
            .add_task("Background", "support", "", "today", "", false, "")
            .unwrap();
        let (urgent, _) = store
            .interrupt_with_new_task("Urgent", "support", "", "", "")
            .unwrap();
        store.complete_task(background.id).unwrap();
        assert_eq!(store.get_active_task().unwrap().unwrap().id, urgent.id);
        assert_eq!(store.interrupt_stack_depth().unwrap(), 1);
        let (_, resumed) = store.complete_task(urgent.id).unwrap();
        assert_eq!(resumed.unwrap().id, original.id);
    }
    #[test]
    fn extracts_thread_ids() {
        assert_eq!(
            extract_thread_id("@thread:thr_abc123").as_deref(),
            Some("thr_abc123")
        );
        assert_eq!(
            extract_thread_id("https://x.getbb.app/t/thr_a-b_c?x=1").as_deref(),
            Some("thr_a-b_c")
        );
        assert_eq!(extract_thread_id("nothing"), None);
        assert!(is_thread_id("thr_abc"));
        assert!(!is_thread_id("thr_a b"));
    }
}
