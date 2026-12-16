use chrono::{Datelike, Duration, Local};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    time::Duration as StdDuration,
};
pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Clone, Debug)]
pub struct Task {
    pub id: i64,
    pub title: String,
    pub kind: String,
    pub next_step: String,
    pub bucket: String,
    pub position: i64,
    pub due_time: String,
    pub scheduled_date: String,
    pub description: String,
    pub completed_at: Option<String>,
    pub done_problem: String,
    pub done_solution: String,
    pub done_action: String,
    pub window_id: Option<i64>,
    pub window_title: String,
}
#[derive(Clone, Debug)]
pub struct Subtask {
    pub id: i64,
    pub title: String,
    pub done: bool,
}
#[derive(Clone, Debug)]
pub struct ThreadLink {
    pub id: String,
    pub title: String,
}
pub struct Store {
    pub conn: Connection,
}
// Tables a deleted task is restored from, parents first.
const TRASH: [&str; 4] = ["tasks", "subtasks", "task_threads", "task_images"];
fn now() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}
pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
        })
        .join("focus-anchor")
}
pub fn db_path() -> PathBuf {
    std::env::var_os("FOCUS_ANCHOR_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir().join("data.db"))
}
fn task(row: &Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        id: row.get("id")?,
        title: row.get("title")?,
        kind: row.get("kind")?,
        next_step: row.get("next_step")?,
        bucket: row.get("bucket")?,
        position: row.get("position")?,
        due_time: row.get("due_time")?,
        scheduled_date: row.get("scheduled_date")?,
        description: row.get("description")?,
        completed_at: row.get("completed_at")?,
        done_problem: row.get("done_problem")?,
        done_solution: row.get("done_solution")?,
        done_action: row.get("done_action")?,
        window_id: row.get("last_work_window_id")?,
        window_title: row.get("last_work_window_title")?,
    })
}
pub fn thread_id(raw: &str) -> Option<String> {
    let start = raw.find("thr_")?;
    let id: String = raw[start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    (id.len() > 4 && id.len() < 200).then_some(id)
}
impl Store {
    pub fn task_images(&self, id: i64) -> Result<Vec<focus_anchor_core::attachments::TaskImage>> {
        focus_anchor_core::attachments::list(&self.conn, id).map_err(Into::into)
    }
    pub fn with_images<T>(
        &mut self,
        images: &[focus_anchor_core::attachments::TaskImage],
        action: impl FnOnce(&mut Self) -> Result<(i64, T)>,
    ) -> Result<T> {
        focus_anchor_core::attachments::validate(images)
            .map_err(rusqlite::Error::InvalidParameterName)?;
        self.conn.execute_batch("SAVEPOINT task_image_edit")?;
        let result = action(self).and_then(|(id, value)| {
            focus_anchor_core::attachments::replace(&self.conn, id, images)?;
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
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn, Some(path))
    }
    #[cfg(test)]
    pub fn memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?, None)
    }
    fn init(conn: Connection, path: Option<&Path>) -> Result<Self> {
        conn.busy_timeout(StdDuration::from_secs(3))?;
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='tasks')",
            [],
            |r| r.get(0),
        )?;
        let columns = if exists {
            conn.prepare("PRAGMA table_info(tasks)")?
                .query_map([], |r| r.get::<_, String>(1))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            vec![]
        };
        let missing: Vec<_> = [
            "description",
            "done_problem",
            "done_solution",
            "done_action",
            "scheduled_date",
        ]
        .into_iter()
        .filter(|c| exists && !columns.iter().any(|x| x == c))
        .collect();
        if !missing.is_empty()
            && let Some(path) = path
        {
            let backup = path.with_extension(format!(
                "before-rust-{}.bak",
                Local::now().timestamp_millis()
            ));
            conn.backup(rusqlite::DatabaseName::Main, &backup, None)?;
        }
        conn.execute_batch(include_str!("schema.sql"))?;
        for col in missing {
            conn.execute(
                &format!("ALTER TABLE tasks ADD COLUMN {col} TEXT NOT NULL DEFAULT ''"),
                [],
            )?;
        }
        for (key, value) in [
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
            ("bb_monitor_enabled", "1"),
            ("max_active_today", "3"),
        ] {
            conn.execute(
                "INSERT OR IGNORE INTO settings(key,value) VALUES(?1,?2)",
                params![key, value],
            )?;
        }
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        focus_anchor_core::attachments::init(&conn)?;
        Ok(Self { conn })
    }
    pub fn schedule_task(&self, id: i64, date: &str) -> Result<()> {
        focus_anchor_core::calendar::set_date(&self.conn, id, date)?;
        Ok(())
    }
    pub fn calendar_tasks(&self, date: &str) -> Result<Vec<Task>> {
        let mut tasks = vec![];
        for id in focus_anchor_core::calendar::task_ids(&self.conn, date)? {
            if let Some(task) = self.get(id)? {
                tasks.push(task);
            }
        }
        Ok(tasks)
    }
    pub fn calendar_counts(&self, month: &str) -> Result<std::collections::BTreeMap<String, u32>> {
        Ok(focus_anchor_core::calendar::month_counts(
            &self.conn, month,
        )?)
    }
    pub fn setting(&self, key: &str) -> String {
        self.conn
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .optional()
            .ok()
            .flatten()
            .unwrap_or_default()
    }
    pub fn number(&self, key: &str, fallback: u64) -> u64 {
        self.setting(key).parse().unwrap_or(fallback)
    }
    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute("INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![key,value])?;
        Ok(())
    }
    pub fn get(&self, id: i64) -> Result<Option<Task>> {
        Ok(self
            .conn
            .query_row("SELECT * FROM tasks WHERE id=?1", [id], task)
            .optional()?)
    }
    pub fn list(&self, bucket: &str) -> Result<Vec<Task>> {
        let sql = if bucket == "done" {
            "SELECT * FROM tasks WHERE bucket=?1 ORDER BY completed_at DESC,id DESC"
        } else {
            "SELECT * FROM tasks WHERE bucket=?1 ORDER BY position,id"
        };
        Ok(self
            .conn
            .prepare(sql)?
            .query_map([bucket], task)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn active(&self) -> Result<Option<Task>> {
        Ok(self
            .conn
            .query_row(
                "SELECT * FROM tasks WHERE bucket='today' ORDER BY position,id LIMIT 1",
                [],
                task,
            )
            .optional()?)
    }
    // Keep capture fields aligned with the existing SQLite task model.
    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &mut self,
        title: &str,
        kind: &str,
        bucket: &str,
        step: &str,
        description: &str,
        due: &str,
        interrupt: bool,
    ) -> Result<i64> {
        self.add_on(title, kind, bucket, step, description, due, interrupt, "")
    }
    #[allow(clippy::too_many_arguments)]
    pub fn add_on(
        &mut self,
        title: &str,
        kind: &str,
        bucket: &str,
        step: &str,
        description: &str,
        due: &str,
        interrupt: bool,
        date: &str,
    ) -> Result<i64> {
        focus_anchor_core::calendar::validate_date(date)?;
        if title.trim().is_empty() {
            return Err("Enter a task title".into());
        }
        let previous = self.active()?;
        let bucket = if !interrupt
            && !date.is_empty()
            && date > focus_anchor_core::calendar::today().as_str()
        {
            "inbox"
        } else if interrupt || bucket != "inbox" {
            "today"
        } else {
            "inbox"
        };
        let kind = if kind == "major" { "major" } else { "support" };
        let tx = self.conn.savepoint()?;
        if interrupt && let Some(previous) = previous {
            tx.execute(
                "INSERT INTO interrupt_stack(task_id,created_at) VALUES(?1,?2)",
                params![previous.id, now()],
            )?;
        }
        let position: i64 = tx.query_row(
            if interrupt {
                "SELECT COALESCE(MIN(position),0)-10 FROM tasks WHERE bucket=?1"
            } else {
                "SELECT COALESCE(MAX(position),0)+10 FROM tasks WHERE bucket=?1"
            },
            [bucket],
            |r| r.get(0),
        )?;
        tx.execute("INSERT INTO tasks(title,kind,bucket,position,next_step,description,due_time,created_at,scheduled_date) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![title.trim(),kind,bucket,position,step.trim(),description.trim(),due.trim(),now(),date])?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }
    pub fn edit(
        &self,
        id: i64,
        title: &str,
        kind: &str,
        step: &str,
        description: &str,
        due: &str,
    ) -> Result<()> {
        if title.trim().is_empty() {
            return Err("Enter a task title".into());
        }
        self.conn.execute(
            "UPDATE tasks SET title=?1,kind=?2,next_step=?3,description=?4,due_time=?5 WHERE id=?6",
            params![
                title.trim(),
                if kind == "major" { "major" } else { "support" },
                step.trim(),
                description.trim(),
                due.trim(),
                id
            ],
        )?;
        Ok(())
    }
    pub fn notes(&self, id: i64, problem: &str, solution: &str, action: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET done_problem=?1,done_solution=?2,done_action=?3 WHERE id=?4",
            params![problem, solution, action, id],
        )?;
        Ok(())
    }
    // Undo a completion: put the task back in its queue at its old position.
    pub fn reopen(&self, id: i64, bucket: &str, position: i64) -> Result<()> {
        if !["today", "inbox"].contains(&bucket) {
            return Err("Invalid queue".into());
        }
        self.conn.execute(
            "UPDATE tasks SET bucket=?1,position=?2,completed_at=NULL WHERE id=?3",
            params![bucket, position, id],
        )?;
        Ok(())
    }
    pub fn focus(&self, id: i64) -> Result<()> {
        let pos: i64 = self.conn.query_row(
            "SELECT COALESCE(MIN(position),0)-10 FROM tasks WHERE bucket='today'",
            [],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "UPDATE tasks SET bucket='today',position=?1,completed_at=NULL WHERE id=?2",
            params![pos, id],
        )?;
        Ok(())
    }
    pub fn move_bucket(&self, id: i64, bucket: &str) -> Result<()> {
        if !["today", "inbox"].contains(&bucket) {
            return Err("Invalid queue".into());
        }
        let pos: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position),0)+10 FROM tasks WHERE bucket=?1",
            [bucket],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "UPDATE tasks SET bucket=?1,position=?2,completed_at=NULL WHERE id=?3",
            params![bucket, pos, id],
        )?;
        Ok(())
    }
    pub fn reorder(&mut self, ids: &[i64]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for (i, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE tasks SET position=?1 WHERE id=?2",
                params![(i as i64 + 1) * 10, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn shift(&mut self, id: i64, direction: i32) -> Result<()> {
        let mut ids: Vec<_> = self.list("today")?.iter().map(|t| t.id).collect();
        if let Some(index) = ids.iter().position(|n| *n == id) {
            let to = index as i64 + direction.signum() as i64;
            if to >= 0 && (to as usize) < ids.len() {
                ids.swap(index, to as usize);
                self.reorder(&ids)?;
            }
        }
        Ok(())
    }
    pub fn rotate(&mut self) -> Result<()> {
        if let Some(t) = self.active()? {
            self.shift(t.id, 1)?;
        }
        Ok(())
    }
    pub fn quick_wins(&mut self) -> Result<()> {
        let mut tasks = self.list("today")?;
        tasks.sort_by_key(|t| {
            (
                t.due_time.is_empty(),
                t.due_time.clone(),
                t.kind != "support",
                t.position,
            )
        });
        self.reorder(&tasks.iter().map(|t| t.id).collect::<Vec<_>>())
    }
    pub fn complete(&mut self, id: i64) -> Result<()> {
        let was_active = self.active()?.is_some_and(|t| t.id == id);
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE tasks SET bucket='done',completed_at=?1 WHERE id=?2",
            params![now(), id],
        )?;
        tx.execute("DELETE FROM interrupt_stack WHERE task_id=?1", [id])?;
        if was_active {
            loop {
                let entry = tx
                    .query_row(
                        "SELECT id,task_id FROM interrupt_stack ORDER BY id DESC LIMIT 1",
                        [],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
                    )
                    .optional()?;
                let Some((entry, task)) = entry else {
                    break;
                };
                tx.execute("DELETE FROM interrupt_stack WHERE id=?1", [entry])?;
                let valid: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND bucket!='done')",
                    [task],
                    |r| r.get(0),
                )?;
                if valid {
                    tx.execute("UPDATE tasks SET bucket='today',position=(SELECT COALESCE(MIN(position),0)-10 FROM tasks WHERE bucket='today') WHERE id=?1",[task])?;
                    break;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }
    pub fn delete(&mut self, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        for table in ["subtasks", "task_threads", "interrupt_stack"] {
            tx.execute(&format!("DELETE FROM {table} WHERE task_id=?1"), [id])?;
        }
        tx.execute("DELETE FROM tasks WHERE id=?1", [id])?;
        tx.commit()?;
        Ok(())
    }
    // Delete, keeping one copy in connection-local temp tables so Undo can restore it.
    pub fn trash(&mut self, id: i64) -> Result<()> {
        for table in TRASH {
            self.conn.execute_batch(&format!(
                "CREATE TEMP TABLE IF NOT EXISTS trash_{table} AS SELECT * FROM main.{table} WHERE 0;
                 DELETE FROM trash_{table};"
            ))?;
            let key = if table == "tasks" { "id" } else { "task_id" };
            self.conn.execute(
                &format!("INSERT INTO trash_{table} SELECT * FROM main.{table} WHERE {key}=?1"),
                [id],
            )?;
        }
        self.delete(id)
    }
    pub fn restore(&mut self, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        for table in TRASH {
            let key = if table == "tasks" { "id" } else { "task_id" };
            let restored = tx.execute(
                &format!("INSERT INTO main.{table} SELECT * FROM trash_{table} WHERE {key}=?1"),
                [id],
            )?;
            if table == "tasks" && restored == 0 {
                return Err("Nothing to restore".into());
            }
            tx.execute(&format!("DELETE FROM trash_{table}"), [])?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn subtasks(&self, id: i64) -> Result<Vec<Subtask>> {
        Ok(self
            .conn
            .prepare("SELECT id,title,is_done FROM subtasks WHERE task_id=?1 ORDER BY id")?
            .query_map([id], |r| {
                Ok(Subtask {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    done: r.get::<_, i64>(2)? != 0,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn add_subtask(&self, id: i64, title: &str) -> Result<()> {
        if title.trim().is_empty() {
            return Err("Enter a subtask title".into());
        }
        self.conn.execute(
            "INSERT INTO subtasks(task_id,title,created_at) VALUES(?1,?2,?3)",
            params![id, title.trim(), now()],
        )?;
        Ok(())
    }
    pub fn toggle_subtask(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE subtasks SET completed_at=CASE WHEN is_done=0 THEN ?1 ELSE NULL END,is_done=1-is_done WHERE id=?2",params![now(),id])?;
        Ok(())
    }
    pub fn delete_subtask(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM subtasks WHERE id=?1", [id])?;
        Ok(())
    }
    pub fn links(&self, id: i64) -> Result<Vec<ThreadLink>> {
        Ok(self
            .conn
            .prepare(
                "SELECT thread_id,thread_title FROM task_threads WHERE task_id=?1 ORDER BY id",
            )?
            .query_map([id], |r| {
                Ok(ThreadLink {
                    id: r.get(0)?,
                    title: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn link(&self, id: i64, raw: &str, title: &str) -> Result<()> {
        let thread = thread_id(raw).ok_or("Invalid BB thread")?;
        self.conn.execute("INSERT INTO task_threads(task_id,thread_id,thread_title,created_at) VALUES(?1,?2,?3,?4) ON CONFLICT(task_id,thread_id) DO UPDATE SET thread_title=CASE WHEN excluded.thread_title!='' THEN excluded.thread_title ELSE task_threads.thread_title END",params![id,thread,title,now()])?;
        Ok(())
    }
    pub fn unlink(&self, id: i64, thread: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM task_threads WHERE task_id=?1 AND thread_id=?2",
            params![id, thread],
        )?;
        Ok(())
    }
    pub fn sync_titles(&self, titles: &[(String, String)]) -> Result<()> {
        for (id, title) in titles {
            self.conn.execute(
                "UPDATE task_threads SET thread_title=?1 WHERE thread_id=?2 AND thread_title!=?1",
                params![title, id],
            )?;
        }
        Ok(())
    }
    pub fn work_window(&self, id: i64, window: u32, title: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET last_work_window_id=?1,last_work_window_title=?2 WHERE id=?3",
            params![window, title, id],
        )?;
        Ok(())
    }
    pub fn report(&self, scope: &str) -> Result<String> {
        let today = Local::now().date_naive();
        let start = match scope {
            "today" => Some(today),
            "week" => Some(today - Duration::days(today.weekday().num_days_from_monday() as i64)),
            _ => None,
        };
        let tasks: Vec<_> = self
            .list("done")?
            .into_iter()
            .filter(|t| {
                start.is_none_or(|start| {
                    t.completed_at
                        .as_deref()
                        .is_some_and(|v| v >= start.to_string().as_str())
                })
            })
            .collect();
        let mut result = format!("# Focus Anchor\n\nCompleted: **{} tasks**\n", tasks.len());
        for t in tasks {
            result += &format!("\n## {}\n", t.title);
            for (key, value) in [
                ("Deskripsi", &t.description),
                ("Next step", &t.next_step),
                ("Problem", &t.done_problem),
                ("Solution", &t.done_solution),
                ("Action", &t.done_action),
            ] {
                if !value.is_empty() {
                    result += &format!("- {key}: {value}\n");
                }
            }
            for s in self.subtasks(t.id)? {
                result += &format!("- [{}] {}\n", if s.done { "x" } else { " " }, s.title);
            }
            for link in self.links(t.id)? {
                result += &format!("- BB: {} {}\n", link.id, link.title);
            }
        }
        Ok(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sela_restore_and_background_completion() {
        let mut s = Store::memory().unwrap();
        let first = s
            .add("Work", "major", "today", "next", "", "", false)
            .unwrap();
        let waiting = s
            .add("Later", "support", "today", "", "", "", false)
            .unwrap();
        let interrupt = s
            .add("Support", "support", "today", "", "", "", true)
            .unwrap();
        s.complete(waiting).unwrap();
        assert_eq!(s.active().unwrap().unwrap().id, interrupt);
        s.complete(interrupt).unwrap();
        assert_eq!(s.active().unwrap().unwrap().id, first);
    }
    #[test]
    fn task_subtasks_links_notes_and_export() {
        let mut s = Store::memory().unwrap();
        let id = s
            .add("Work", "major", "inbox", "Ship", "Description", "", false)
            .unwrap();
        s.focus(id).unwrap();
        s.add_subtask(id, "Check").unwrap();
        let sub = s.subtasks(id).unwrap()[0].id;
        s.toggle_subtask(sub).unwrap();
        s.link(id, "@thread:thr_test", "Task thread").unwrap();
        s.notes(id, "Problem", "Solution", "Action").unwrap();
        s.complete(id).unwrap();
        let md = s.report("all").unwrap();
        for text in [
            "Work",
            "Description",
            "Ship",
            "[x] Check",
            "thr_test",
            "Solution",
        ] {
            assert!(md.contains(text), "{text}");
        }
        s.delete(id).unwrap();
        assert!(s.links(id).unwrap().is_empty());
    }
    #[test]
    fn trash_restores_task_with_children() {
        let mut s = Store::memory().unwrap();
        let first = s
            .add("First", "support", "inbox", "", "", "", false)
            .unwrap();
        let id = s
            .add("Work", "major", "inbox", "", "Notes", "", false)
            .unwrap();
        s.add_subtask(id, "Check").unwrap();
        s.link(id, "@thread:thr_test", "Task thread").unwrap();
        s.reorder(&[id, first]).unwrap();
        s.trash(id).unwrap();
        assert!(s.get(id).unwrap().is_none());
        assert!(s.subtasks(id).unwrap().is_empty());
        s.restore(id).unwrap();
        let task = s.get(id).unwrap().unwrap();
        assert_eq!(
            (task.bucket.as_str(), task.description.as_str()),
            ("inbox", "Notes")
        );
        assert_eq!(s.list("inbox").unwrap()[0].id, id);
        assert_eq!(s.subtasks(id).unwrap().len(), 1);
        assert_eq!(s.links(id).unwrap().len(), 1);
        assert!(s.restore(id).is_err());
    }
    #[test]
    fn ordering_and_settings() {
        let mut s = Store::memory().unwrap();
        let major = s.add("Major", "major", "today", "", "", "", false).unwrap();
        let support = s
            .add("Support", "support", "today", "", "", "", false)
            .unwrap();
        let due = s
            .add("Due", "major", "today", "", "", "09:00", false)
            .unwrap();
        s.quick_wins().unwrap();
        assert_eq!(
            s.list("today")
                .unwrap()
                .iter()
                .map(|t| t.id)
                .collect::<Vec<_>>(),
            vec![due, support, major]
        );
        s.shift(due, 1).unwrap();
        assert_eq!(s.active().unwrap().unwrap().id, support);
        s.set("max_active_today", "4").unwrap();
        assert_eq!(s.number("max_active_today", 3), 4);
        assert!(s.add(" ", "major", "today", "", "", "", true).is_err());
    }
    #[test]
    fn legacy_schema_is_backed_up_before_migration() {
        let root = std::env::temp_dir().join(format!(
            "focus-anchor-legacy-{}-{}",
            std::process::id(),
            Local::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("data.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE tasks(id INTEGER PRIMARY KEY,title TEXT NOT NULL,kind TEXT NOT NULL DEFAULT 'support',next_step TEXT NOT NULL DEFAULT '',bucket TEXT NOT NULL DEFAULT 'today',position INTEGER NOT NULL DEFAULT 0,due_time TEXT NOT NULL DEFAULT '',
                scheduled_date TEXT NOT NULL DEFAULT '',last_work_window_id INTEGER,last_work_window_title TEXT NOT NULL DEFAULT '',created_at TEXT NOT NULL,completed_at TEXT); INSERT INTO tasks(id,title,created_at) VALUES(42,'Existing task','2026-01-01T00:00:00');").unwrap();
        drop(conn);
        let store = Store::open(&path).unwrap();
        let task = store.get(42).unwrap().unwrap();
        assert_eq!(task.title, "Existing task");
        assert_eq!(task.description, "");
        let backups = fs::read_dir(&root)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|s| s == "bak"))
            .collect::<Vec<_>>();
        assert_eq!(backups.len(), 1);
        let backup = Connection::open(backups[0].path()).unwrap();
        assert_eq!(
            backup
                .query_row("SELECT title FROM tasks WHERE id=42", [], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "Existing task"
        );
        drop(backup);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn multiple_links_titles_and_nested_interruptions_are_preserved() {
        let mut s = Store::memory().unwrap();
        let work = s
            .add("Work", "major", "today", "continue", "", "", false)
            .unwrap();
        s.link(work, "https://host/threads/thr_a", "First").unwrap();
        s.link(work, "@thread:thr_b", "").unwrap();
        s.sync_titles(&[("thr_b".into(), "Second".into())]).unwrap();
        assert_eq!(s.links(work).unwrap().len(), 2);
        assert_eq!(s.links(work).unwrap()[1].title, "Second");
        let first = s.add("One", "support", "today", "", "", "", true).unwrap();
        let second = s.add("Two", "support", "today", "", "", "", true).unwrap();
        s.complete(second).unwrap();
        assert_eq!(s.active().unwrap().unwrap().id, first);
        s.complete(first).unwrap();
        assert_eq!(s.active().unwrap().unwrap().id, work);
        s.rotate().unwrap();
        assert!(s.get(work).unwrap().is_some());
    }
    #[test]
    fn task_image_edit_can_create_and_roll_back_interruptions() {
        let mut store = Store::memory().unwrap();
        let first = store
            .with_images(&[], |store| {
                let id = store.add("First", "support", "today", "", "", "", false)?;
                Ok((id, id))
            })
            .unwrap();
        let failed: Result<()> = store.with_images(&[], |store| {
            store.add("Draft interruption", "support", "today", "", "", "", true)?;
            Err("cancelled".into())
        });
        assert!(failed.is_err());
        assert_eq!(store.active().unwrap().unwrap().id, first);
        assert_eq!(store.list("today").unwrap().len(), 1);
    }
}
